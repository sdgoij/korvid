//! In-process TypeScript erasure (ADR 025).
//!
//! Both the CLI (`check`/`compile`) and the runtime disk source (`run`/`dev`/
//! `test`) call [`transpile`] so TypeScript sources behave the same in every
//! path. Only type syntax is erased and runtime-bearing TypeScript constructs
//! are lowered; there is no type checker and no Node/`tsc` dependency. JSX is
//! preserved in the emitted JavaScript so Slag's existing JSX pipeline lowers
//! it, and the module key remains the original source path.

mod cjs;
mod resolve;
mod scan;

use std::fmt;
use std::path::{Path, PathBuf};

use oxc_allocator::Allocator;
use oxc_codegen::{Codegen, CodegenOptions};
use oxc_diagnostics::OxcDiagnostic;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use oxc_transformer::{EnvOptions, JsxOptions, Module, TransformOptions, Transformer, TypeScriptOptions};
use thiserror::Error;

pub use crate::cjs::{
    CjsScan, CjsTransformOptions, CjsTransformed, NodeEnv, is_cjs_path, is_common_js_file, scan_common_js,
    scan_common_js_with_env, transform_common_js, transform_common_js_with_env, transform_common_js_with_options,
};
pub use crate::resolve::resolution_candidates;
pub use crate::scan::{ImportScan, ImportSpecifier, scan_imports};

/// A 1-based line and 1-based UTF-16 column, matching Slag's source offsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    pub line: u32,
    pub column: u32,
}

/// Generated JavaScript plus the map back to the original TypeScript source.
#[derive(Debug, Clone)]
pub struct Transpiled {
    pub code: String,
    pub map: Option<SourceMap>,
}

/// A TypeScript parse/transform error, positioned in the original source.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[error("{path}:{line}:{column}: {message}")]
pub struct TsError {
    pub path: String,
    pub line: u32,
    pub column: u32,
    pub message: String,
}

/// Wrapper over the generated source map so OXC types do not leak to callers.
#[derive(Clone)]
pub struct SourceMap {
    inner: oxc_sourcemap::SourceMap<'static>,
}

impl fmt::Debug for SourceMap {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SourceMap")
    }
}

impl PartialEq for SourceMap {
    fn eq(&self, other: &Self) -> bool {
        self.inner.to_json_string() == other.inner.to_json_string()
    }
}

impl Eq for SourceMap {}

impl SourceMap {
    /// Map a generated JavaScript position back to the original TypeScript
    /// position. Positions are 1-based line / 1-based UTF-16 column.
    pub fn original_position(&self, generated: Position) -> Option<Position> {
        let line = generated.line.checked_sub(1)?;
        let column = generated.column.checked_sub(1)?;
        let lookup = self.inner.generate_lookup_table();
        let token = self.inner.lookup_token_approx(&lookup, line, column)?;
        token.get_source_id()?;
        Some(Position {
            line: token.get_src_line().checked_add(1)?,
            column: token.get_src_col().checked_add(1)?,
        })
    }
}

/// Whether `path` is a TypeScript declaration file that stays an asset.
pub fn is_dts_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".d.ts") || lower.ends_with(".d.mts") || lower.ends_with(".d.cts")
}

/// Whether `path` is a TypeScript module (`.ts`, `.tsx`, `.mts`).
///
/// Declaration files are not modules. `.cts` is not supported because Korvid's
/// module model is ESM-only.
pub fn is_ts_path(path: &str) -> bool {
    if is_dts_path(path) {
        return false;
    }
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".ts") || lower.ends_with(".tsx") || lower.ends_with(".mts")
}

/// Whether `path` is a TSX source whose JSX is preserved in the emitted JS.
pub fn is_tsx_path(path: &str) -> bool {
    !is_dts_path(path) && path.to_ascii_lowercase().ends_with(".tsx")
}

/// Erase TypeScript syntax from `source` and emit JavaScript under `path`.
///
/// JSX is preserved (never lowered to `React.createElement` here) so Slag's
/// existing classic JSX configuration handles `.tsx`. Import specifiers are
/// kept as written; resolution is the caller's job via
/// [`resolution_candidates`].
pub fn transpile(path: &str, source: &str) -> Result<Transpiled, TsError> {
    if !is_ts_path(path) {
        return Err(TsError {
            path: path.to_owned(),
            line: 1,
            column: 1,
            message: format!("`{path}` is not a TypeScript module path"),
        });
    }
    let source_type = if is_tsx_path(path) {
        SourceType::tsx()
    } else {
        SourceType::ts()
    }
    .with_module(true);
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, source_type).parse();
    if parsed.fatal_error || !parsed.diagnostics.is_empty() {
        let Some(diagnostic) = parsed.diagnostics.first() else {
            return Err(TsError {
                path: path.to_owned(),
                line: 1,
                column: 1,
                message: "TypeScript parse failed".to_owned(),
            });
        };
        return Err(diagnostic_error(path, source, diagnostic));
    }

    let semantic = SemanticBuilder::new_compiler()
        .with_enum_eval(true)
        .build(&parsed.program);
    if semantic.diagnostics.has_errors()
        && let Some(diagnostic) = semantic.diagnostics.errors().next()
    {
        return Err(diagnostic_error(path, source, diagnostic));
    }
    let scoping = semantic.semantic.into_scoping();
    let mut program = parsed.program;
    let options = TransformOptions {
        typescript: TypeScriptOptions::default(),
        jsx: JsxOptions::disable(),
        // Korvid's module loader is ESM-only; the TS transform diagnoses the
        // CommonJS interop forms (`import = require`, `export =`) instead of
        // emitting calls the runtime cannot resolve.
        env: EnvOptions {
            module: Module::Esm,
            ..EnvOptions::default()
        },
        ..TransformOptions::default()
    };
    let transformer = Transformer::new(&allocator, Path::new(path), &options);
    let transformed = transformer.build_with_scoping(scoping, &mut program);
    if let Some(diagnostic) = transformed.diagnostics.first() {
        return Err(diagnostic_error(path, source, diagnostic));
    }

    let generated = Codegen::new()
        .with_options(CodegenOptions {
            source_map_path: Some(PathBuf::from(path)),
            ..CodegenOptions::default()
        })
        .with_scoping(Some(transformed.scoping))
        .build(&program);
    let map = generated.map.map(|map| SourceMap {
        inner: map.into_owned(),
    });
    Ok(Transpiled {
        code: generated.code,
        map,
    })
}

fn diagnostic_error(path: &str, source: &str, diagnostic: &OxcDiagnostic) -> TsError {
    let position = diagnostic
        .labels
        .first()
        .map(|label| position_at_byte(source, label.offset()))
        .unwrap_or(Position { line: 1, column: 1 });
    let mut message = diagnostic.message.to_string();
    if let Some(label) = diagnostic.labels.first().and_then(|label| label.label())
        && !label.is_empty()
        && !message.contains(label)
    {
        message.push_str(": ");
        message.push_str(label);
    }
    TsError {
        path: path.to_owned(),
        line: position.line,
        column: position.column,
        message,
    }
}

pub(crate) fn position_at_byte(source: &str, offset: u32) -> Position {
    let mut limit = usize::try_from(offset).unwrap_or(source.len()).min(source.len());
    while limit > 0 && !source.is_char_boundary(limit) {
        limit -= 1;
    }
    let before = &source[..limit];
    let line = before.bytes().filter(|&byte| byte == b'\n').count() as u32 + 1;
    let line_start = before.rfind('\n').map_or(0, |index| index + 1);
    let column = before[line_start..].encode_utf16().count() as u32 + 1;
    Position { line, column }
}

/// Convert a Slag-style UTF-16 offset into a 1-based line and column.
pub fn position_at_utf16(source: &str, offset: u32) -> Position {
    let mut line = 1u32;
    let mut column = 1u32;
    let limit = usize::try_from(offset).unwrap_or(usize::MAX);
    for (seen, unit) in source.encode_utf16().enumerate() {
        if seen >= limit {
            break;
        }
        if unit == u16::from(b'\n') {
            line += 1;
            column = 1;
        } else {
            column += 1;
        }
    }
    Position { line, column }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transpiled(path: &str, source: &str) -> Transpiled {
        match transpile(path, source) {
            Ok(output) => output,
            Err(error) => panic!("transpile failed: {error}"),
        }
    }

    #[test]
    fn classifies_typescript_module_and_declaration_paths() {
        assert!(is_ts_path("src/app.ts"));
        assert!(is_ts_path("src/app.tsx"));
        assert!(is_ts_path("src/app.mts"));
        assert!(!is_ts_path("src/app.cts"));
        assert!(!is_ts_path("src/app.js"));
        assert!(is_dts_path("src/korvid.d.ts"));
        assert!(is_dts_path("src/types.d.mts"));
        assert!(!is_ts_path("src/korvid.d.ts"));
        assert!(is_tsx_path("src/App.tsx"));
        assert!(!is_tsx_path("src/App.ts"));
    }

    #[test]
    fn erases_types_and_keeps_value_imports() {
        let source = r#"import type { Model } from "./model";
import { createThing } from "./thing";

interface Props {
    model: Model;
}

type Alias = string;

export function App(props: Props): Alias {
    const value = props.model as unknown as Alias;
    return createThing<string>(value);
}
"#;
        let output = transpiled("src/App.ts", source);
        assert!(!output.code.contains("interface"), "{}", output.code);
        assert!(!output.code.contains("type Alias"), "{}", output.code);
        assert!(!output.code.contains(": Props"), "{}", output.code);
        assert!(!output.code.contains(" as "), "{}", output.code);
        assert!(!output.code.contains("Model"), "{}", output.code);
        assert!(output.code.contains("createThing"), "{}", output.code);
        assert!(output.code.contains("export function App"), "{}", output.code);
        assert!(output.map.is_some());
    }

    #[test]
    fn lowers_enums_namespaces_and_parameter_properties() {
        let source = r#"export enum Color {
    Red,
    Blue,
}

export namespace Numbers {
    export const two = 2;
}

export class Box {
    constructor(private value: number) {}
    read(): number {
        return this.value;
    }
}
"#;
        let output = transpiled("src/runtime.ts", source);
        assert!(!output.code.contains("enum Color"), "{}", output.code);
        assert!(!output.code.contains("namespace Numbers"), "{}", output.code);
        assert!(output.code.contains("Color"), "{}", output.code);
        assert!(output.code.contains("Numbers"), "{}", output.code);
        assert!(output.code.contains("this.value"), "{}", output.code);
        assert!(!output.code.contains("private value"), "{}", output.code);
    }

    #[test]
    fn preserves_tsx_syntax_for_slag() {
        let source = "export function App({ name }: { name: string }) {\n    return <div className=\"greeting\">Hello {name}</div>;\n}\n";
        let output = transpiled("src/App.tsx", source);
        assert!(output.code.contains("<div className=\"greeting\">"), "{}", output.code);
        assert!(!output.code.contains("React.createElement"), "{}", output.code);
        assert!(!output.code.contains(": { name: string }"), "{}", output.code);
    }

    #[test]
    fn reports_syntax_errors_at_original_positions() {
        let source = "const ok = 1;\nconst broken: = 2;\n";
        let error = match transpile("src/broken.ts", source) {
            Ok(_) => panic!("invalid TypeScript should fail"),
            Err(error) => error,
        };
        assert_eq!(error.path, "src/broken.ts");
        assert_eq!(error.line, 2);
        assert!(error.column > 1);
        assert!(!error.message.is_empty());
    }

    #[test]
    fn rejects_commonjs_typescript_interop() {
        let source = "import x = require(\"./x\");\nexport = x;\n";
        let error = match transpile("src/cjs.ts", source) {
            Ok(_) => panic!("CommonJS interop should be rejected"),
            Err(error) => error,
        };
        assert_eq!(error.path, "src/cjs.ts");
        assert!(!error.message.is_empty());
    }

    #[test]
    fn source_map_maps_generated_tokens_back_to_typescript_lines() {
        let source = "export const answer: number = 42;\n";
        let output = transpiled("src/answer.ts", source);
        let Some(map) = output.map.as_ref() else {
            panic!("expected a source map");
        };
        let generated_offset = output.code.find("42").and_then(|index| u32::try_from(index).ok());
        let Some(generated_offset) = generated_offset else {
            panic!("expected the literal in {}", output.code);
        };
        let generated = position_at_utf16(&output.code, generated_offset);
        let original = match map.original_position(generated) {
            Some(position) => position,
            None => panic!("position {generated:?} should map"),
        };
        assert_eq!(original.line, 1);
        let source_offset = source.find("42").and_then(|index| u32::try_from(index).ok());
        let expected = match source_offset {
            Some(offset) => position_at_utf16(source, offset),
            None => panic!("test source has 42"),
        };
        assert_eq!(original.column, expected.column);
    }

    #[test]
    fn utf16_positions_count_surrogate_pairs_as_two_units() {
        let position = position_at_utf16("a😀b\nnext", 4);
        assert_eq!(position, Position { line: 1, column: 5 });
        let position = position_at_utf16("a😀b\nnext", 5);
        assert_eq!(position, Position { line: 2, column: 1 });
    }
}
