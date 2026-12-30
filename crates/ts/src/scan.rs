//! Import-specifier scanning for dependency reachable-file graphs (ADR 026).
//!
//! [`scan_imports`] parses an ESM source file with the same OXC pipeline as
//! [`crate::transpile`] and reports the module specifiers a runtime file graph
//! must follow: static `import` declarations, `export ... from` re-exports, and
//! string-literal dynamic `import()` calls. Type-only TypeScript declarations
//! are erased before execution and are not reported.
//!
//! A no-substitution template literal (``import(`./x.js`)``) is treated as a
//! literal specifier because it evaluates to a plain string. Any other
//! non-string dynamic import sets [`ImportScan::has_non_literal_dynamic_import`].
//! TypeScript `import x = require("y")` is CommonJS interop, not an ESM import,
//! and is ignored here; the CJS phase owns it.

use oxc_allocator::Allocator;
use oxc_ast::AstKind;
use oxc_ast::ast::{
    ExportFromDeclaration, Expression, ImportDeclaration, ImportDeclarationSpecifier, ImportExpression,
    ImportOrExportKind, StringLiteral,
};
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::{SourceType, Span};

use crate::{Position, TsError, diagnostic_error, is_dts_path, position_at_byte};

/// One module specifier found in a source file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportSpecifier {
    /// The specifier as written in the source, with escapes decoded.
    pub specifier: String,
    /// `false` for static `import`/`export ... from`; `true` for string-literal
    /// dynamic `import("...")`.
    pub dynamic: bool,
    /// 1-based line and UTF-16 column of the specifier's opening quote.
    pub start: Position,
    /// 1-based line and UTF-16 column just after the specifier's closing quote.
    pub end: Position,
}

/// The module specifiers found in a source file, in source order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportScan {
    /// Specifiers in source order with duplicates preserved; the caller dedupes.
    pub imports: Vec<ImportSpecifier>,
    /// Whether the file contains a dynamic `import(expr)` whose argument is not
    /// a plain string literal or no-substitution template literal.
    pub has_non_literal_dynamic_import: bool,
}

/// Scan `source` at `path` for ESM import specifiers.
///
/// `path` selects the source type: `.js`/`.mjs` are JavaScript modules,
/// `.jsx` enables JSX, `.ts`/`.mts` are TypeScript modules and `.tsx` enables
/// both TypeScript and JSX. Declaration files and other extensions are
/// rejected. Syntax errors are reported as [`TsError`] with a 1-based line and
/// UTF-16 column in `source`.
pub fn scan_imports(path: &str, source: &str) -> Result<ImportScan, TsError> {
    let Some(source_type) = source_type_for(path) else {
        return Err(TsError {
            path: path.to_owned(),
            line: 1,
            column: 1,
            message: format!("`{path}` is not a JavaScript/TypeScript module path"),
        });
    };
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, source_type).parse();
    if parsed.fatal_error || !parsed.diagnostics.is_empty() {
        let Some(diagnostic) = parsed.diagnostics.first() else {
            return Err(TsError {
                path: path.to_owned(),
                line: 1,
                column: 1,
                message: "JavaScript parse failed".to_owned(),
            });
        };
        return Err(diagnostic_error(path, source, diagnostic));
    }

    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&parsed.program)
        .semantic;
    let mut imports = Vec::new();
    let mut has_non_literal_dynamic_import = false;
    for node in semantic.nodes().iter() {
        match node.kind() {
            AstKind::ImportDeclaration(declaration) => {
                if !import_is_type_only(declaration) {
                    imports.push(import_specifier(
                        source,
                        &declaration.source,
                        string_literal_value(&declaration.source),
                        false,
                    ));
                }
            }
            AstKind::ExportFromDeclaration(declaration) => {
                if !export_from_is_type_only(declaration) {
                    imports.push(import_specifier(
                        source,
                        &declaration.source,
                        string_literal_value(&declaration.source),
                        false,
                    ));
                }
            }
            AstKind::ExportAllDeclaration(declaration) => {
                if declaration.export_kind != ImportOrExportKind::Type {
                    imports.push(import_specifier(
                        source,
                        &declaration.source,
                        string_literal_value(&declaration.source),
                        false,
                    ));
                }
            }
            AstKind::ImportExpression(expression) => match dynamic_specifier(source, expression) {
                Some(specifier) => imports.push(specifier),
                None => has_non_literal_dynamic_import = true,
            },
            _ => {}
        }
    }
    Ok(ImportScan {
        imports,
        has_non_literal_dynamic_import,
    })
}

fn source_type_for(path: &str) -> Option<SourceType> {
    if is_dts_path(path) {
        return None;
    }
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".tsx") {
        Some(SourceType::tsx().with_module(true))
    } else if lower.ends_with(".ts") || lower.ends_with(".mts") {
        Some(SourceType::ts().with_module(true))
    } else if lower.ends_with(".jsx") {
        Some(SourceType::jsx())
    } else if lower.ends_with(".js") || lower.ends_with(".mjs") {
        Some(SourceType::mjs())
    } else {
        None
    }
}

fn import_is_type_only(declaration: &ImportDeclaration<'_>) -> bool {
    if declaration.import_kind == ImportOrExportKind::Type {
        return true;
    }
    match &declaration.specifiers {
        Some(specifiers) if !specifiers.is_empty() => specifiers.iter().all(|specifier| {
            matches!(
                specifier,
                ImportDeclarationSpecifier::ImportSpecifier(specifier)
                    if specifier.import_kind == ImportOrExportKind::Type
            )
        }),
        _ => false,
    }
}

fn export_from_is_type_only(declaration: &ExportFromDeclaration<'_>) -> bool {
    if declaration.export_kind == ImportOrExportKind::Type {
        return true;
    }
    !declaration.specifiers.is_empty()
        && declaration
            .specifiers
            .iter()
            .all(|specifier| specifier.export_kind == ImportOrExportKind::Type)
}

fn import_specifier(source: &str, literal: &StringLiteral<'_>, specifier: String, dynamic: bool) -> ImportSpecifier {
    ImportSpecifier {
        specifier,
        dynamic,
        start: position_at_byte(source, literal.span.start),
        end: position_at_byte(source, literal.span.end),
    }
}

fn dynamic_specifier(source: &str, expression: &ImportExpression<'_>) -> Option<ImportSpecifier> {
    match &expression.source {
        Expression::StringLiteral(literal) => {
            Some(import_specifier(source, literal, string_literal_value(literal), true))
        }
        Expression::TemplateLiteral(template) if template.expressions.is_empty() => {
            let cooked = template.quasis.first()?.value.cooked?;
            let specifier = match cooked.as_str() {
                Some(text) => text.to_owned(),
                None => lossy_utf16(cooked.encode_utf16()),
            };
            let span = Span::new(template.span.start, template.span.end);
            Some(ImportSpecifier {
                specifier,
                dynamic: true,
                start: position_at_byte(source, span.start),
                end: position_at_byte(source, span.end),
            })
        }
        _ => None,
    }
}

fn string_literal_value(literal: &StringLiteral<'_>) -> String {
    let value = literal.value;
    match value.as_str() {
        Some(text) => text.to_owned(),
        None => lossy_utf16(value.encode_utf16()),
    }
}

fn lossy_utf16(units: impl Iterator<Item = u16>) -> String {
    let units: Vec<u16> = units.collect();
    String::from_utf16_lossy(&units)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(path: &str, source: &str) -> ImportScan {
        match scan_imports(path, source) {
            Ok(scan) => scan,
            Err(error) => panic!("scan failed: {error}"),
        }
    }

    fn specifiers(scan: &ImportScan) -> Vec<(&str, bool)> {
        scan.imports
            .iter()
            .map(|import| (import.specifier.as_str(), import.dynamic))
            .collect()
    }

    #[test]
    fn collects_static_import_forms_in_source_order() {
        let source = r#"import "./side-effect.js";
import def from "./default.js";
import { named, other as alias } from "./named.js";
import * as ns from "./namespace.js";
import def2, { named2 } from "./mixed.js";
import {} from "./empty.js";
"#;
        let scan = scan("src/main.js", source);
        assert_eq!(
            specifiers(&scan),
            vec![
                ("./side-effect.js", false),
                ("./default.js", false),
                ("./named.js", false),
                ("./namespace.js", false),
                ("./mixed.js", false),
                ("./empty.js", false),
            ]
        );
        assert!(!scan.has_non_literal_dynamic_import);
    }

    #[test]
    fn collects_export_from_forms_and_preserves_duplicates() {
        let source = r#"export * from "./star.js";
export * as ns from "./star-ns.js";
export { a, b as c } from "./named.js";
export { default } from "./default.js";
export {} from "./empty.js";
import "./dup.js";
import "./dup.js";
"#;
        let scan = scan("src/index.js", source);
        assert_eq!(
            specifiers(&scan),
            vec![
                ("./star.js", false),
                ("./star-ns.js", false),
                ("./named.js", false),
                ("./default.js", false),
                ("./empty.js", false),
                ("./dup.js", false),
                ("./dup.js", false),
            ]
        );
        assert!(!scan.has_non_literal_dynamic_import);
    }

    #[test]
    fn collects_dynamic_literal_imports_nested_in_functions_and_classes() {
        let source = r#"import "./first.js";
export function load() {
    const direct = import("./in-function.js");
    return direct;
}
class Loader {
    field = import("./in-class-field.js");
    method() {
        return import("./in-method.js");
    }
}
const arrow = () => import("./in-arrow.js");
"#;
        let scan = scan("src/loader.mjs", source);
        assert_eq!(
            specifiers(&scan),
            vec![
                ("./first.js", false),
                ("./in-function.js", true),
                ("./in-class-field.js", true),
                ("./in-method.js", true),
                ("./in-arrow.js", true),
            ]
        );
        assert!(!scan.has_non_literal_dynamic_import);
    }

    #[test]
    fn template_literals_are_literal_only_without_expressions() {
        let source = r#"const plain = import(`./no-expression.js`);
const computed = import(`./${name}.js`);
"#;
        let scan = scan("src/template.js", source);
        assert_eq!(specifiers(&scan), vec![("./no-expression.js", true)]);
        assert!(scan.has_non_literal_dynamic_import);
    }

    #[test]
    fn flags_non_literal_dynamic_imports_without_recording_them() {
        let source = r#"const name = "./x.js";
import(name);
import("./literal.js");
import(getSpecifier());
import(`./${name}.js`);
"#;
        let scan = scan("src/dynamic.js", source);
        assert_eq!(specifiers(&scan), vec![("./literal.js", true)]);
        assert!(scan.has_non_literal_dynamic_import);
    }

    #[test]
    fn detects_non_literal_dynamic_imports_nested_in_jsx() {
        let source = r#"import { h } from "./h.js";
export function Panel({ name }) {
    const load = () => import(name);
    return <div onClick={() => import(`./${name}.js`)}>{load}</div>;
}
"#;
        let scan = scan("src/Panel.jsx", source);
        assert_eq!(specifiers(&scan), vec![("./h.js", false)]);
        assert!(scan.has_non_literal_dynamic_import);
    }

    #[test]
    fn collects_imports_inside_jsx_component_bodies_in_source_order() {
        let source = r#"import { h } from "./h.js";
export function Button() {
    const later = () => import("./later.js");
    return <button onClick={() => import("./click.js")}>{later}</button>;
}
"#;
        let scan = scan("src/Button.jsx", source);
        assert_eq!(
            specifiers(&scan),
            vec![("./h.js", false), ("./later.js", true), ("./click.js", true),]
        );
        assert!(!scan.has_non_literal_dynamic_import);
    }

    #[test]
    fn ignores_type_only_typescript_imports_and_exports() {
        let source = r#"import type { Model } from "./model";
import type Def from "./def";
import type * as NS from "./ns";
import { type OnlyType } from "./only-inline-import-type";
export type { Shape } from "./retype";
export type * from "./retype-star";
export type * as StarNs from "./retype-star-ns";
export { type OnlyExportType } from "./only-inline-export-type";
import { type T, value } from "./mixed-import";
export { type U, other } from "./mixed-export";
import "./side-effect";
"#;
        let scan = scan("src/types.ts", source);
        assert_eq!(
            specifiers(&scan),
            vec![
                ("./mixed-import", false),
                ("./mixed-export", false),
                ("./side-effect", false),
            ]
        );
        assert!(!scan.has_non_literal_dynamic_import);
    }

    #[test]
    fn ignores_commonjs_import_equals_in_typescript() {
        let source = r#"import fs = require("fs");
import path = require("./path");
import "./esm.js";
"#;
        let scan = scan("src/cjs-interop.ts", source);
        assert_eq!(specifiers(&scan), vec![("./esm.js", false)]);
        assert!(!scan.has_non_literal_dynamic_import);
    }

    #[test]
    fn scans_tsx_components_with_type_only_and_value_imports() {
        let source = r#"import type { Props } from "./props";
import { h } from "./h";
export function App(props: Props) {
    const load = () => import("./lazy");
    return <div onClick={() => import("./click")}>{props.name}</div>;
}
"#;
        let scan = scan("src/App.tsx", source);
        assert_eq!(
            specifiers(&scan),
            vec![("./h", false), ("./lazy", true), ("./click", true),]
        );
        assert!(!scan.has_non_literal_dynamic_import);
    }

    #[test]
    fn import_specifiers_carry_one_based_utf16_ranges() {
        let source = "import x from \"./a.js\";\nconst y = import(\"./b.js\");\nconst z = import(`./c.js`);\n";
        let scan = scan("src/main.js", source);
        assert_eq!(scan.imports.len(), 3);
        assert_eq!(scan.imports[0].start, Position { line: 1, column: 15 });
        assert_eq!(scan.imports[0].end, Position { line: 1, column: 23 });
        assert_eq!(scan.imports[1].start, Position { line: 2, column: 18 });
        assert_eq!(scan.imports[1].end, Position { line: 2, column: 26 });
        assert_eq!(scan.imports[2].start, Position { line: 3, column: 18 });
        assert_eq!(scan.imports[2].end, Position { line: 3, column: 26 });
    }

    #[test]
    fn returns_empty_scan_for_plain_javascript_without_imports() {
        let scan = scan("src/plain.js", "export const answer = 42;\n");
        assert!(scan.imports.is_empty());
        assert!(!scan.has_non_literal_dynamic_import);
    }

    #[test]
    fn reports_syntax_errors_at_original_positions() {
        let source = "const ok = 1;\nconst broken: = 2;\n";
        let error = match scan_imports("src/broken.ts", source) {
            Ok(_) => panic!("invalid TypeScript should fail"),
            Err(error) => error,
        };
        assert_eq!(error.path, "src/broken.ts");
        assert_eq!(error.line, 2);
        assert!(error.column > 1);
        assert!(!error.message.is_empty());
    }

    #[test]
    fn rejects_declaration_and_unsupported_paths() {
        for path in ["src/types.d.ts", "src/module.cjs", "README.md"] {
            let error = match scan_imports(path, "") {
                Ok(_) => panic!("{path} should be rejected"),
                Err(error) => error,
            };
            assert_eq!(error.path, path);
            assert_eq!(error.line, 1);
            assert_eq!(error.column, 1);
            assert!(!error.message.is_empty());
        }
    }
}
