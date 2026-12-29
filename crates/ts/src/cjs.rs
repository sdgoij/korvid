//! Static CommonJS-to-ESM transform for npm package files (ADR 026, phase 2).
//!
//! CommonJS package files run inside a Node wrapper function that provides
//! `module`, `exports`, `require`, `__filename` and `__dirname`; the wrapper's
//! final `module.exports` becomes the ESM default export. The transform is
//! static: parsing and validation use OXC, literal `require("...")` calls become
//! generated ESM imports, and unsupported `require` patterns fail with
//! positioned [`TsError`]s instead of being evaluated at runtime. The source
//! body is preserved verbatim aside from the `require` call replacements.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use oxc_allocator::Allocator;
use oxc_ast::AstKind;
use oxc_ast::ast::{Argument, Expression, IdentifierReference, StringLiteral, TemplateLiteral};
use oxc_parser::{ParseOptions, Parser};
use oxc_semantic::{Scoping, SemanticBuilder};
use oxc_span::{GetSpan, SourceType};

use crate::{TsError, diagnostic_error, position_at_byte};

const GENERATED_PREFIX: &str = "__korvid_cjs_";
const DYNAMIC_REQUIRE_STUB_MESSAGE: &str = "dynamic require is not supported in CommonJS modules";
const NON_LITERAL_REQUIRE_MESSAGE: &str = "non-literal `require(...)` is not supported in CommonJS modules";
const ARITY_REQUIRE_MESSAGE: &str =
    "unsupported `require(...)` call in CommonJS modules: expected a single string literal argument";
const UNSUPPORTED_REQUIRE_USE_MESSAGE: &str =
    "unsupported use of `require` in CommonJS modules; only literal require(\"...\") calls are supported";

/// Whether `path` is a CommonJS module by extension (`.cjs`).
pub fn is_cjs_path(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".cjs")
}

/// Node-style CommonJS classification for a package file given the owning
/// package's `package.json` `type` field: `.cjs` is always CommonJS, `.mjs` is
/// always ESM, `.js` is CommonJS unless `package_type == Some("module")`.
/// Other extensions are not JavaScript CommonJS modules.
pub fn is_common_js_file(path: &str, package_type: Option<&str>) -> bool {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".cjs") {
        true
    } else if lower.ends_with(".mjs") {
        false
    } else if lower.ends_with(".js") {
        package_type != Some("module")
    } else {
        false
    }
}

/// Literal module specifiers found while analyzing a CommonJS file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CjsScan {
    /// Literal `require("...")` specifiers in source order (duplicates preserved).
    pub requires: Vec<String>,
    /// Literal `import("...")` specifiers in source order (duplicates preserved).
    pub dynamic_imports: Vec<String>,
    /// Whether a non-literal `import(expr)` appears (package whole-file fallback).
    pub has_non_literal_dynamic_import: bool,
}

/// Result of transforming a CommonJS file into an ESM module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CjsTransformed {
    pub code: String,
    pub scan: CjsScan,
}

/// Analyze and validate a CommonJS source without emitting code. Returns
/// positioned `TsError`s for unsupported require patterns and parse errors.
pub fn scan_common_js(path: &str, source: &str) -> Result<CjsScan, TsError> {
    Ok(analyze(path, source)?.scan)
}

/// Transform a CommonJS source into an ESM module for Slag.
///
/// Literal `require("...")` calls become generated default imports and the
/// original body runs inside an emulated Node wrapper whose final
/// `module.exports` is the default export. Unsupported `require` patterns are
/// rejected with positioned [`TsError`]s.
pub fn transform_common_js(path: &str, source: &str) -> Result<CjsTransformed, TsError> {
    let analysis = analyze(path, source)?;
    let code = emit(path, source, &analysis)?;
    Ok(CjsTransformed {
        code,
        scan: analysis.scan,
    })
}

struct RequireCall {
    start: u32,
    end: u32,
    specifier: String,
}

struct Analysis {
    scan: CjsScan,
    replacements: Vec<RequireCall>,
}

struct AnalysisError {
    offset: u32,
    message: String,
}

fn analyze(path: &str, source: &str) -> Result<Analysis, TsError> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, SourceType::cjs())
        .with_options(ParseOptions {
            allow_return_outside_function: true,
            ..ParseOptions::default()
        })
        .parse();
    if parsed.fatal_error || !parsed.diagnostics.is_empty() {
        let Some(diagnostic) = parsed.diagnostics.first() else {
            return Err(TsError {
                path: path.to_owned(),
                line: 1,
                column: 1,
                message: "CommonJS parse failed".to_owned(),
            });
        };
        return Err(diagnostic_error(path, source, diagnostic));
    }

    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&parsed.program)
        .semantic;
    let scoping = semantic.scoping();
    let mut errors: Vec<AnalysisError> = Vec::new();

    let root_scope_id = scoping.root_scope_id();
    for symbol_id in scoping.iter_bindings_in(root_scope_id) {
        let name = scoping.symbol_name(symbol_id);
        if matches!(name, "require" | "module" | "exports") {
            let span = scoping.symbol_span(symbol_id);
            errors.push(AnalysisError {
                offset: span.start,
                message: format!("top-level binding `{name}` conflicts with the CommonJS wrapper parameter"),
            });
        }
    }

    let mut scan = CjsScan {
        requires: Vec::new(),
        dynamic_imports: Vec::new(),
        has_non_literal_dynamic_import: false,
    };
    let mut replacements: Vec<RequireCall> = Vec::new();
    let mut handled_require_callees: HashSet<u32> = HashSet::new();

    for node in semantic.nodes().iter() {
        match node.kind() {
            AstKind::CallExpression(call) => {
                let Expression::Identifier(identifier) = &call.callee else {
                    continue;
                };
                if identifier.name.as_str() != "require" || !is_wrapper_reference(scoping, identifier) {
                    continue;
                }
                handled_require_callees.insert(identifier.span.start);
                match call.arguments.as_slice() {
                    [argument] => {
                        if let Some(specifier) = literal_argument(argument) {
                            scan.requires.push(specifier.clone());
                            replacements.push(RequireCall {
                                start: call.span.start,
                                end: call.span.end,
                                specifier,
                            });
                        } else {
                            errors.push(AnalysisError {
                                offset: argument.span().start,
                                message: NON_LITERAL_REQUIRE_MESSAGE.to_owned(),
                            });
                        }
                    }
                    _ => errors.push(AnalysisError {
                        offset: call.span.start,
                        message: ARITY_REQUIRE_MESSAGE.to_owned(),
                    }),
                }
            }
            AstKind::ImportExpression(expression) => match literal_expression(&expression.source) {
                Some(specifier) => scan.dynamic_imports.push(specifier),
                None => scan.has_non_literal_dynamic_import = true,
            },
            _ => {}
        }
    }

    for node in semantic.nodes().iter() {
        let AstKind::IdentifierReference(identifier) = node.kind() else {
            continue;
        };
        if identifier.name.as_str() != "require"
            || !is_wrapper_reference(scoping, identifier)
            || handled_require_callees.contains(&identifier.span.start)
        {
            continue;
        }
        errors.push(AnalysisError {
            offset: identifier.span.start,
            message: UNSUPPORTED_REQUIRE_USE_MESSAGE.to_owned(),
        });
    }

    if let Some(error) = first_error(path, source, errors) {
        return Err(error);
    }
    Ok(Analysis { scan, replacements })
}

/// Whether `identifier` resolves to the wrapper's `require` parameter rather
/// than a local shadowing declaration.
fn is_wrapper_reference(scoping: &Scoping, identifier: &IdentifierReference<'_>) -> bool {
    let Some(reference_id) = identifier.reference_id.get() else {
        return true;
    };
    scoping.get_reference(reference_id).symbol_id().is_none()
}

fn literal_argument(argument: &Argument<'_>) -> Option<String> {
    match argument {
        Argument::StringLiteral(literal) => Some(string_literal_value(literal)),
        Argument::TemplateLiteral(template) => template_literal_value(template),
        _ => None,
    }
}

fn literal_expression(expression: &Expression<'_>) -> Option<String> {
    match expression {
        Expression::StringLiteral(literal) => Some(string_literal_value(literal)),
        Expression::TemplateLiteral(template) => template_literal_value(template),
        _ => None,
    }
}

fn template_literal_value(template: &TemplateLiteral<'_>) -> Option<String> {
    if !template.expressions.is_empty() {
        return None;
    }
    let cooked = template.quasis.first()?.value.cooked?;
    Some(match cooked.as_str() {
        Some(text) => text.to_owned(),
        None => lossy_utf16(cooked.encode_utf16()),
    })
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

fn first_error(path: &str, source: &str, mut errors: Vec<AnalysisError>) -> Option<TsError> {
    errors.sort_by_key(|error| error.offset);
    let AnalysisError { offset, message } = errors.into_iter().next()?;
    let position = position_at_byte(source, offset);
    Some(TsError {
        path: path.to_owned(),
        line: position.line,
        column: position.column,
        message,
    })
}

fn emit(path: &str, source: &str, analysis: &Analysis) -> Result<String, TsError> {
    let prefix = generated_prefix(source);
    let module_binding = format!("{prefix}module");

    let mut unique_specifiers: Vec<&str> = Vec::new();
    for specifier in &analysis.scan.requires {
        if !unique_specifiers.contains(&specifier.as_str()) {
            unique_specifiers.push(specifier.as_str());
        }
    }

    let mut code = String::new();
    let mut bindings_by_specifier: HashMap<&str, String> = HashMap::new();
    for (index, specifier) in unique_specifiers.iter().enumerate() {
        let binding = format!("{prefix}import_{index}");
        let quoted = quote_js_string(specifier);
        code.push_str(&format!("import {binding} from {quoted};\n"));
        bindings_by_specifier.insert(specifier, binding);
    }

    let mut ordered: Vec<&RequireCall> = analysis.replacements.iter().collect();
    ordered.sort_by_key(|call| (Reverse(call.start), Reverse(call.end)));
    let mut body = source.to_owned();
    let mut previous_start: Option<usize> = None;
    for call in ordered {
        let start = usize::try_from(call.start).unwrap_or(usize::MAX);
        let end = usize::try_from(call.end).unwrap_or(usize::MAX);
        let valid =
            start <= end && end <= source.len() && source.is_char_boundary(start) && source.is_char_boundary(end);
        if !valid {
            return Err(internal_error(
                path,
                source,
                call.start,
                "invalid CommonJS `require` replacement span",
            ));
        }
        if previous_start.is_some_and(|previous| end > previous) {
            return Err(internal_error(
                path,
                source,
                call.start,
                "overlapping CommonJS `require` replacements",
            ));
        }
        previous_start = Some(start);
        let Some(binding) = bindings_by_specifier.get(call.specifier.as_str()) else {
            return Err(internal_error(
                path,
                source,
                call.start,
                "missing CommonJS import binding",
            ));
        };
        body.replace_range(start..end, binding);
    }

    let filename = quote_js_string(path);
    let dirname = quote_js_string(posix_dirname(path));
    let stub_message = quote_js_string(DYNAMIC_REQUIRE_STUB_MESSAGE);
    code.push_str(&format!("const {module_binding} = {{ exports: {{}} }};\n"));
    code.push_str("(function (module, exports, require, __filename, __dirname) {\n");
    code.push_str(&body);
    if !body.is_empty() && !body.ends_with('\n') {
        code.push('\n');
    }
    code.push_str(&format!(
        "}}).call({module_binding}.exports, {module_binding}, {module_binding}.exports, function () {{\n    throw new Error({stub_message});\n}}, {filename}, {dirname});\n"
    ));
    code.push_str(&format!("export default {module_binding}.exports;\n"));
    Ok(code)
}

fn internal_error(path: &str, source: &str, offset: u32, message: &str) -> TsError {
    let position = position_at_byte(source, offset);
    TsError {
        path: path.to_owned(),
        line: position.line,
        column: position.column,
        message: message.to_owned(),
    }
}

fn generated_prefix(source: &str) -> String {
    if !source.contains(GENERATED_PREFIX) {
        return GENERATED_PREFIX.to_owned();
    }
    let mut suffix = 1u32;
    loop {
        let candidate = format!("__korvid_cjs_{suffix}_");
        if !source.contains(&candidate) {
            return candidate;
        }
        suffix += 1;
    }
}

fn posix_dirname(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some(("", _)) => "/",
        Some((directory, _)) => directory,
        None => ".",
    }
}

fn quote_js_string(value: &str) -> String {
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('"');
    for character in value.chars() {
        match character {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\t' => quoted.push_str("\\t"),
            '\u{08}' => quoted.push_str("\\b"),
            '\u{0C}' => quoted.push_str("\\f"),
            '\u{2028}' => quoted.push_str("\\u2028"),
            '\u{2029}' => quoted.push_str("\\u2029"),
            c if c.is_control() => quoted.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transform(path: &str, source: &str) -> CjsTransformed {
        match transform_common_js(path, source) {
            Ok(transformed) => transformed,
            Err(error) => panic!("transform failed: {error}"),
        }
    }

    fn scan(path: &str, source: &str) -> CjsScan {
        match scan_common_js(path, source) {
            Ok(scan) => scan,
            Err(error) => panic!("scan failed: {error}"),
        }
    }

    fn error(path: &str, source: &str) -> TsError {
        match transform_common_js(path, source) {
            Ok(_) => panic!("transform should fail"),
            Err(error) => error,
        }
    }

    fn assert_esm_parses(code: &str) {
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, code, SourceType::mjs()).parse();
        assert!(!parsed.fatal_error, "generated module failed to parse: {code}");
        assert!(
            parsed.diagnostics.is_empty(),
            "generated module has diagnostics: {code}"
        );
    }

    #[test]
    fn classifies_commonjs_paths_and_package_files() {
        assert!(is_cjs_path("pkg/index.cjs"));
        assert!(!is_cjs_path("pkg/index.js"));
        assert!(!is_cjs_path("pkg/index.mjs"));

        assert!(is_common_js_file("pkg/index.cjs", Some("module")));
        assert!(is_common_js_file("pkg/index.cjs", None));
        assert!(!is_common_js_file("pkg/index.mjs", None));
        assert!(!is_common_js_file("pkg/index.mjs", Some("commonjs")));
        assert!(is_common_js_file("pkg/index.js", None));
        assert!(is_common_js_file("pkg/index.js", Some("commonjs")));
        assert!(!is_common_js_file("pkg/index.js", Some("module")));
        assert!(!is_common_js_file("pkg/index.jsx", None));
        assert!(!is_common_js_file("pkg/package.json", None));
    }

    #[test]
    fn transforms_simple_module_exports_to_default_export() {
        let output = transform(
            "node_modules/.korvid/pkg/node_modules/pkg/index.js",
            "module.exports = 42;\n",
        );
        assert!(output.scan.requires.is_empty());
        assert!(output.scan.dynamic_imports.is_empty());
        assert!(!output.scan.has_non_literal_dynamic_import);
        assert!(!output.code.contains("require("), "{}", output.code);
        assert!(output.code.contains("module.exports = 42;"), "{}", output.code);
        let call_index = match output.code.find(".call(") {
            Some(index) => index,
            None => panic!("expected wrapper call in {}", output.code),
        };
        let export_index = match output.code.find("export default ") {
            Some(index) => index,
            None => panic!("expected default export in {}", output.code),
        };
        assert!(export_index > call_index, "{}", output.code);
        assert_esm_parses(&output.code);
    }

    #[test]
    fn rewrites_literal_requires_in_first_occurrence_order_and_dedupes_imports() {
        let path = "node_modules/.korvid/pkg@1.0.0/node_modules/pkg/index.js";
        let source = "const x = require('./dep.js');\nconst y = require(\"pkg\");\nconst again = require(\"./dep.js\");\nmodule.exports = { x, y, again };\n";
        let output = transform(path, source);
        assert_eq!(output.scan.requires, vec!["./dep.js", "pkg", "./dep.js"]);

        let first_import = output.code.find("import __korvid_cjs_import_0 from \"./dep.js\";");
        let second_import = output.code.find("import __korvid_cjs_import_1 from \"pkg\";");
        match (first_import, second_import) {
            (Some(first), Some(second)) => assert!(first < second, "{}", output.code),
            _ => panic!("expected ordered imports in {}", output.code),
        }
        assert_eq!(output.code.matches("from \"./dep.js\"").count(), 1);
        assert_eq!(
            output.code.lines().filter(|line| line.starts_with("import ")).count(),
            2
        );
        assert!(
            output
                .code
                .contains("(function (module, exports, require, __filename, __dirname) {")
        );
        assert!(output.code.contains(&format!("\"{path}\"")), "{}", output.code);
        assert!(
            output
                .code
                .contains("\"node_modules/.korvid/pkg@1.0.0/node_modules/pkg\""),
            "{}",
            output.code
        );
        assert!(
            output
                .code
                .contains("}).call(__korvid_cjs_module.exports, __korvid_cjs_module, __korvid_cjs_module.exports,"),
            "{}",
            output.code
        );
        assert!(
            output.code.contains("const x = __korvid_cjs_import_0;"),
            "{}",
            output.code
        );
        assert!(
            output.code.contains("const y = __korvid_cjs_import_1;"),
            "{}",
            output.code
        );
        assert!(
            output.code.contains("const again = __korvid_cjs_import_0;"),
            "{}",
            output.code
        );
        assert!(!output.code.contains("require("), "{}", output.code);
        assert_esm_parses(&output.code);
    }

    #[test]
    fn preserves_exports_assignments_and_exports_default_after_wrapper() {
        let source = "exports.a = 1;\nexports.b = 2;\n";
        let output = transform("pkg/index.js", source);
        assert!(output.scan.requires.is_empty());
        assert!(
            output.code.contains("exports.a = 1;\nexports.b = 2;\n"),
            "{}",
            output.code
        );
        let call_index = match output.code.find(".call(") {
            Some(index) => index,
            None => panic!("expected wrapper call in {}", output.code),
        };
        let export_index = match output.code.find("export default ") {
            Some(index) => index,
            None => panic!("expected default export in {}", output.code),
        };
        assert!(export_index > call_index, "{}", output.code);
        assert_esm_parses(&output.code);
    }

    #[test]
    fn allows_nested_shadowing_and_only_rewrites_outer_requires() {
        let source = "function f(require) {\n    return require(\"x\");\n}\nconst dep = require(\"./dep.js\");\nmodule.exports = { f, dep };\n";
        let output = transform("pkg/index.js", source);
        assert_eq!(output.scan.requires, vec!["./dep.js"]);
        assert!(output.code.contains("return require(\"x\");"), "{}", output.code);
        assert!(
            output.code.contains("const dep = __korvid_cjs_import_0;"),
            "{}",
            output.code
        );
        assert_eq!(
            output.code.lines().filter(|line| line.starts_with("import ")).count(),
            1
        );
        assert_esm_parses(&output.code);
    }

    #[test]
    fn accepts_no_substitution_template_require() {
        let source = "const dep = require(`./dep.js`);\nmodule.exports = dep;\n";
        let output = transform("pkg/index.js", source);
        assert_eq!(output.scan.requires, vec!["./dep.js"]);
        assert!(
            output.code.contains("const dep = __korvid_cjs_import_0;"),
            "{}",
            output.code
        );
        assert_esm_parses(&output.code);
    }

    #[test]
    fn allows_top_level_return_like_the_commonjs_wrapper() {
        let output = transform("pkg/index.js", "return 42;\n");
        assert!(output.code.contains("return 42;"), "{}", output.code);
        assert_esm_parses(&output.code);
    }

    #[test]
    fn rejects_non_literal_requires_with_positions() {
        let dynamic = error("pkg/index.js", "const name = \"./x.js\";\nconst mod = require(name);\n");
        assert_eq!(dynamic.path, "pkg/index.js");
        assert_eq!(dynamic.line, 2);
        assert_eq!(dynamic.column, 21);
        assert_eq!(dynamic.message, NON_LITERAL_REQUIRE_MESSAGE);

        let template = error("pkg/index.js", "const mod = require(`./${name}.js`);\n");
        assert_eq!(template.path, "pkg/index.js");
        assert_eq!(template.line, 1);
        assert_eq!(template.column, 21);
        assert_eq!(template.message, NON_LITERAL_REQUIRE_MESSAGE);
    }

    #[test]
    fn rejects_other_require_uses_with_positions() {
        let resolve = error("pkg/index.js", "const path = require.resolve(\"x\");\n");
        assert_eq!(resolve.path, "pkg/index.js");
        assert_eq!(resolve.line, 1);
        assert_eq!(resolve.column, 14);
        assert_eq!(resolve.message, UNSUPPORTED_REQUIRE_USE_MESSAGE);

        let alias = error("pkg/index.js", "const r = require;\n");
        assert_eq!(alias.path, "pkg/index.js");
        assert_eq!(alias.line, 1);
        assert_eq!(alias.column, 11);
        assert_eq!(alias.message, UNSUPPORTED_REQUIRE_USE_MESSAGE);
    }

    #[test]
    fn rejects_top_level_wrapper_binding_conflicts() {
        let require_error = error("pkg/index.js", "const require = () => {};\n");
        assert_eq!(require_error.path, "pkg/index.js");
        assert_eq!(require_error.line, 1);
        assert_eq!(require_error.column, 7);
        assert!(
            require_error.message.contains("top-level binding `require`"),
            "{}",
            require_error.message
        );

        let module_error = error("pkg/index.js", "let module = {};\n");
        assert_eq!(module_error.line, 1);
        assert_eq!(module_error.column, 5);
        assert!(
            module_error.message.contains("top-level binding `module`"),
            "{}",
            module_error.message
        );

        let exports_error = error("pkg/index.js", "\nfunction exports() {}\n");
        assert_eq!(exports_error.line, 2);
        assert_eq!(exports_error.column, 10);
        assert!(
            exports_error.message.contains("top-level binding `exports`"),
            "{}",
            exports_error.message
        );
    }

    #[test]
    fn scans_dynamic_imports_and_flags_non_literal_forms() {
        let source = "const a = import(\"./x.js\");\nconst b = import(name);\nconst c = import(`./${name}.js`);\n";
        let scanned = scan("pkg/index.js", source);
        assert!(scanned.requires.is_empty());
        assert_eq!(scanned.dynamic_imports, vec!["./x.js"]);
        assert!(scanned.has_non_literal_dynamic_import);

        let output = transform("pkg/index.js", source);
        assert_eq!(output.scan, scanned);
        assert!(output.code.contains("import(\"./x.js\")"), "{}", output.code);
        assert!(output.code.contains("import(name)"), "{}", output.code);
        assert_esm_parses(&output.code);
    }

    #[test]
    fn generated_identifiers_avoid_existing_prefixes() {
        let source = "const __korvid_cjs_0 = 1;\nconst __korvid_cjs_import_0 = 2;\nconst dep = require(\"./dep.js\");\nmodule.exports = { __korvid_cjs_0, __korvid_cjs_import_0, dep };\n";
        let output = transform("pkg/index.js", source);
        assert!(
            output
                .code
                .contains("import __korvid_cjs_1_import_0 from \"./dep.js\";"),
            "{}",
            output.code
        );
        assert!(
            output.code.contains("const __korvid_cjs_1_module = { exports: {} };"),
            "{}",
            output.code
        );
        assert!(
            output.code.contains("const dep = __korvid_cjs_1_import_0;"),
            "{}",
            output.code
        );
        assert!(
            output.code.contains("const __korvid_cjs_import_0 = 2;"),
            "{}",
            output.code
        );
        assert!(!output.code.contains("const __korvid_cjs_module"), "{}", output.code);
        assert_esm_parses(&output.code);

        let source = "const __korvid_cjs_ = 1;\nconst __korvid_cjs_1_ = 2;\nconst dep = require(\"./dep.js\");\nmodule.exports = dep;\n";
        let output = transform("pkg/index.js", source);
        assert!(
            output
                .code
                .contains("import __korvid_cjs_2_import_0 from \"./dep.js\";"),
            "{}",
            output.code
        );
        assert_esm_parses(&output.code);
    }

    #[test]
    fn escapes_specifiers_and_virtual_paths_in_generated_strings() {
        let source = "const dep = require(\"a\\\"b\\\\c\");\nmodule.exports = dep;\n";
        let output = transform("pkg/index.js", source);
        assert_eq!(output.scan.requires, vec!["a\"b\\c"]);
        assert!(output.code.contains("from \"a\\\"b\\\\c\";"), "{}", output.code);
        assert_esm_parses(&output.code);

        let path = "node_modules/.korvid/pkg/node_modules/\"weird\\pkg\"/index.js";
        let output = transform(path, "module.exports = 1;\n");
        assert!(
            output
                .code
                .contains("\"node_modules/.korvid/pkg/node_modules/\\\"weird\\\\pkg\\\"/index.js\""),
            "{}",
            output.code
        );
        assert!(
            output
                .code
                .contains("\"node_modules/.korvid/pkg/node_modules/\\\"weird\\\\pkg\\\"\""),
            "{}",
            output.code
        );
        assert_esm_parses(&output.code);
    }

    #[test]
    fn scan_and_transform_agree_on_requires() {
        let source = "const a = require(\"./a.js\");\nconst b = require(`./b.js`);\nconst again = require(\"./a.js\");\nmodule.exports = [a, b, again];\n";
        let scanned = scan("pkg/index.js", source);
        let output = transform("pkg/index.js", source);
        assert_eq!(output.scan, scanned);
        assert_eq!(scanned.requires, vec!["./a.js", "./b.js", "./a.js"]);
        assert_eq!(
            scan("pkg/index.js", "module.exports = 1;\n"),
            CjsScan {
                requires: Vec::new(),
                dynamic_imports: Vec::new(),
                has_non_literal_dynamic_import: false,
            }
        );
    }

    #[test]
    fn reports_syntax_errors_and_esm_declarations_at_original_positions() {
        let source = "const ok = 1;\nconst broken = ;\n";
        let scan_error = match scan_common_js("pkg/broken.js", source) {
            Ok(_) => panic!("invalid source should fail"),
            Err(error) => error,
        };
        assert_eq!(scan_error.path, "pkg/broken.js");
        assert_eq!(scan_error.line, 2);
        assert!(scan_error.column > 1);
        assert!(!scan_error.message.is_empty());
        let transform_error = error("pkg/broken.js", source);
        assert_eq!(transform_error, scan_error);

        let esm = error("pkg/esm.js", "import x from \"y\";\n");
        assert_eq!(esm.path, "pkg/esm.js");
        assert_eq!(esm.line, 1);
        assert!(!esm.message.is_empty());
    }
}
