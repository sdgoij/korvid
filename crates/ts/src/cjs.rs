//! Static CommonJS-to-ESM transform for npm package files (ADR 026, phase 2).
//!
//! CommonJS package files run inside a Node wrapper function that provides
//! `module`, `exports`, `require`, `__filename` and `__dirname`; the wrapper's
//! final `module.exports` becomes the ESM default export. The transform is
//! static: parsing and validation use OXC, literal `require("...")` calls become
//! generated ESM imports, and unsupported `require` patterns fail with
//! positioned [`TsError`]s instead of being evaluated at runtime. The source
//! body is preserved verbatim aside from the `require` call replacements.
//!
//! ## `NodeEnv` dead-branch pruning
//!
//! Korvid selects the `process.env.NODE_ENV` value for a build or run mode
//! with [`NodeEnv`]. The static analysis models `process.env.NODE_ENV` as that
//! defined string (`env.as_str()`): the previous development-policy assumption
//! that `process.env.NODE_ENV` was always unset (`undefined`) is now
//! parameterized, and the default [`scan_common_js`]/[`transform_common_js`]
//! wrappers keep the development behavior. Packages such as React and
//! `react-refresh` choose a development or production file with a top-level
//! `if (process.env.NODE_ENV === "production")` and the production files may
//! guard themselves or even throw if included. To keep dead branches out of
//! the import graph, analysis evaluates conditions against the selected
//! environment:
//!
//! - `process.env.NODE_ENV` is only recognized when `process` is the
//!   unshadowed global (or remains unresolved by OXC semantic scoping).
//! - Equality/inequality comparisons (`===`, `!==`, `==`, `!=`) against string
//!   literals, no-substitution template literals and the global `undefined` are
//!   evaluated in either operand order, as are `!`, `typeof ...` and simple
//!   `&&`/`||` combinations of known boolean conditions. `typeof
//!   process.env.NODE_ENV` is `"string"`, comparisons against `"development"` or
//!   `"production"` depend on the selected [`NodeEnv`], comparisons against any
//!   other string literal are unequal, and comparisons against `undefined` are
//!   false for equality and true for inequality.
//! - `if` statements (with or without `else`) and conditional expressions whose
//!   test is statically known exclude their dead branch from [`CjsScan`] and
//!   from `require` rewriting; live branches are analyzed recursively.
//! - Unknown conditions leave both branches live.
//!
//! Dead branch source text is preserved verbatim in the emitted module: its
//! `require` calls are not imported or replaced, dynamic imports and
//! unsupported-`require` errors inside it are ignored, and the wrapper's
//! `require` stub remains as a backstop if the branch were ever reached. This
//! is compile-time reachability reasoning under the passed [`NodeEnv`]; Korvid
//! also installs the selected value into `process.env.NODE_ENV` at build and
//! runtime, but the transform itself does not rewrite conditions into a
//! generated `NODE_ENV` switch.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use oxc_allocator::Allocator;
use oxc_ast::AstKind;
use oxc_ast::ast::{
    Argument, BinaryExpression, BinaryOperator, Expression, IdentifierReference, LogicalOperator, StringLiteral,
    TemplateLiteral, UnaryOperator,
};
use oxc_parser::{ParseOptions, Parser};
use oxc_semantic::{Scoping, Semantic, SemanticBuilder};
use oxc_span::{GetSpan, SourceType};

use crate::{TsError, diagnostic_error, position_at_byte};

const GENERATED_PREFIX: &str = "__korvid_cjs_";
const DYNAMIC_REQUIRE_STUB_MESSAGE: &str = "dynamic require is not supported in CommonJS modules";
const NON_LITERAL_REQUIRE_MESSAGE: &str = "non-literal `require(...)` is not supported in CommonJS modules";
const ARITY_REQUIRE_MESSAGE: &str =
    "unsupported `require(...)` call in CommonJS modules: expected a single string literal argument";
const UNSUPPORTED_REQUIRE_USE_MESSAGE: &str =
    "unsupported use of `require` in CommonJS modules; only literal require(\"...\") calls are supported";

/// The `process.env.NODE_ENV` value selected by Korvid for a build or run mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeEnv {
    Development,
    Production,
}

impl NodeEnv {
    /// The string installed in `process.env.NODE_ENV`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Development => "development",
            Self::Production => "production",
        }
    }
}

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
    /// Specifiers required from inside a `try` block (a subset of `requires`).
    /// A guarded require of an unresolvable module may compile to a runtime
    /// "Cannot find module" throw, as on Node, instead of failing the build.
    pub guarded_requires: Vec<String>,
    /// Literal `import("...")` specifiers in source order (duplicates preserved).
    pub dynamic_imports: Vec<String>,
    /// Whether a non-literal `import(expr)` appears (package whole-file fallback).
    pub has_non_literal_dynamic_import: bool,
}

/// Optional inputs for [`transform_common_js_with_options`].
pub struct CjsTransformOptions<'a> {
    /// Reports whether a specifier resolves in the module's import graph.
    /// Guarded `require` calls whose specifier does not resolve compile to a
    /// catchable runtime throw instead of an import; every other require is
    /// still emitted as an import regardless of this answer.
    pub resolves: &'a dyn Fn(&str) -> bool,
}

/// Result of transforming a CommonJS file into an ESM module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CjsTransformed {
    pub code: String,
    pub scan: CjsScan,
}

/// Analyze and validate a CommonJS source without emitting code, using the
/// development `NODE_ENV` policy. Returns positioned `TsError`s for unsupported
/// require patterns and parse errors.
pub fn scan_common_js(path: &str, source: &str) -> Result<CjsScan, TsError> {
    scan_common_js_with_env(path, source, NodeEnv::Development)
}

/// Analyze and validate a CommonJS source without emitting code under `env`.
/// Returns positioned `TsError`s for unsupported require patterns and parse
/// errors.
pub fn scan_common_js_with_env(path: &str, source: &str, env: NodeEnv) -> Result<CjsScan, TsError> {
    Ok(analyze(path, source, env)?.scan)
}

/// Transform a CommonJS source into an ESM module for Slag, using the
/// development `NODE_ENV` policy.
///
/// Literal `require("...")` calls become generated default imports and the
/// original body runs inside an emulated Node wrapper whose final
/// `module.exports` is the default export. Unsupported `require` patterns are
/// rejected with positioned [`TsError`]s.
pub fn transform_common_js(path: &str, source: &str) -> Result<CjsTransformed, TsError> {
    transform_common_js_with_env(path, source, NodeEnv::Development)
}

/// Transform a CommonJS source into an ESM module for Slag under `env`.
///
/// Literal `require("...")` calls become generated default imports and the
/// original body runs inside an emulated Node wrapper whose final
/// `module.exports` is the default export. Unsupported `require` patterns are
/// rejected with positioned [`TsError`]s.
pub fn transform_common_js_with_env(path: &str, source: &str, env: NodeEnv) -> Result<CjsTransformed, TsError> {
    transform_common_js_with_options(path, source, env, &CjsTransformOptions { resolves: &|_| true })
}

/// Transform a CommonJS source into an ESM module for Slag under `env`, using
/// `options` to decide whether a guarded `require` becomes a runtime throw.
pub fn transform_common_js_with_options(
    path: &str,
    source: &str,
    env: NodeEnv,
    options: &CjsTransformOptions<'_>,
) -> Result<CjsTransformed, TsError> {
    let analysis = analyze(path, source, env)?;
    let code = emit(path, source, &analysis, options)?;
    Ok(CjsTransformed {
        code,
        scan: analysis.scan,
    })
}

struct RequireCall {
    start: u32,
    end: u32,
    specifier: String,
    /// Whether the call sits inside a `try` block, so a runtime throw is
    /// catchable by the module's own code.
    guarded: bool,
}

struct Analysis {
    scan: CjsScan,
    replacements: Vec<RequireCall>,
}

struct AnalysisError {
    offset: u32,
    message: String,
}

fn analyze(path: &str, source: &str, env: NodeEnv) -> Result<Analysis, TsError> {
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
    let dead_ranges = collect_dead_ranges(&semantic, scoping, env);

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
        guarded_requires: Vec::new(),
        dynamic_imports: Vec::new(),
        has_non_literal_dynamic_import: false,
    };
    let mut try_ranges: Vec<(u32, u32)> = Vec::new();
    for node in semantic.nodes().iter() {
        if let AstKind::TryStatement(statement) = node.kind() {
            try_ranges.push((statement.block.span.start, statement.block.span.end));
        }
    }
    let mut replacements: Vec<RequireCall> = Vec::new();
    let mut handled_require_callees: HashSet<u32> = HashSet::new();

    for node in semantic.nodes().iter() {
        if is_dead_range(node.span().start, node.span().end, &dead_ranges) {
            continue;
        }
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
                            let guarded = try_ranges
                                .iter()
                                .any(|&(start, end)| start <= call.span.start && call.span.end <= end);
                            scan.requires.push(specifier.clone());
                            if guarded && !scan.guarded_requires.contains(&specifier) {
                                scan.guarded_requires.push(specifier.clone());
                            }
                            replacements.push(RequireCall {
                                start: call.span.start,
                                end: call.span.end,
                                specifier,
                                guarded,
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
        if is_dead_range(node.span().start, node.span().end, &dead_ranges) {
            continue;
        }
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
    is_unbound_reference(scoping, identifier)
}

/// Whether `identifier` is an unresolved (global/wrapper) reference rather than
/// a reference to a local binding.
fn is_unbound_reference(scoping: &Scoping, identifier: &IdentifierReference<'_>) -> bool {
    let Some(reference_id) = identifier.reference_id.get() else {
        return true;
    };
    scoping.get_reference(reference_id).symbol_id().is_none()
}

/// A primitive value known at transform time for the tiny `process.env` subset.
#[derive(Debug, Clone, PartialEq, Eq)]
enum StaticValue {
    Undefined,
    Boolean(bool),
    String(String),
}

fn collect_dead_ranges(semantic: &Semantic<'_>, scoping: &Scoping, env: NodeEnv) -> Vec<(u32, u32)> {
    let mut ranges = Vec::new();
    for node in semantic.nodes().iter() {
        match node.kind() {
            AstKind::IfStatement(statement) => {
                let Some(condition) = eval_condition(&statement.test, scoping, env) else {
                    continue;
                };
                if condition {
                    if let Some(alternate) = &statement.alternate {
                        let span = alternate.span();
                        ranges.push((span.start, span.end));
                    }
                } else {
                    let span = statement.consequent.span();
                    ranges.push((span.start, span.end));
                }
            }
            AstKind::ConditionalExpression(expression) => {
                let Some(condition) = eval_condition(&expression.test, scoping, env) else {
                    continue;
                };
                let dead = if condition {
                    &expression.alternate
                } else {
                    &expression.consequent
                };
                let span = dead.span();
                ranges.push((span.start, span.end));
            }
            _ => {}
        }
    }
    ranges
}

fn is_dead_range(start: u32, end: u32, dead_ranges: &[(u32, u32)]) -> bool {
    dead_ranges
        .iter()
        .any(|&(range_start, range_end)| range_start <= start && end <= range_end)
}

fn eval_condition<'a>(expression: &'a Expression<'a>, scoping: &Scoping, env: NodeEnv) -> Option<bool> {
    let expression = unwrap_parentheses(expression);
    match expression {
        Expression::UnaryExpression(unary) if unary.operator == UnaryOperator::LogicalNot => {
            Some(!eval_condition(&unary.argument, scoping, env)?)
        }
        Expression::LogicalExpression(logical) => match logical.operator {
            LogicalOperator::And => {
                let left = eval_condition(&logical.left, scoping, env)?;
                if left {
                    eval_condition(&logical.right, scoping, env)
                } else {
                    Some(false)
                }
            }
            LogicalOperator::Or => {
                let left = eval_condition(&logical.left, scoping, env)?;
                if left {
                    Some(true)
                } else {
                    eval_condition(&logical.right, scoping, env)
                }
            }
            LogicalOperator::Coalesce => None,
        },
        Expression::BinaryExpression(binary) => eval_equality(binary, scoping, env),
        _ => eval_static_value(expression, scoping, env).map(|value| to_boolean(&value)),
    }
}

fn eval_equality<'a>(binary: &'a BinaryExpression<'a>, scoping: &Scoping, env: NodeEnv) -> Option<bool> {
    let strict = match binary.operator {
        BinaryOperator::StrictEquality | BinaryOperator::StrictInequality => true,
        BinaryOperator::Equality | BinaryOperator::Inequality => false,
        _ => return None,
    };
    let left = eval_static_value(&binary.left, scoping, env)?;
    let right = eval_static_value(&binary.right, scoping, env)?;
    let equal = static_equality(&left, &right, strict)?;
    Some(match binary.operator {
        BinaryOperator::StrictInequality | BinaryOperator::Inequality => !equal,
        _ => equal,
    })
}

fn eval_static_value<'a>(expression: &'a Expression<'a>, scoping: &Scoping, env: NodeEnv) -> Option<StaticValue> {
    let expression = unwrap_parentheses(expression);
    if is_process_env_node_env(expression, scoping) {
        return Some(StaticValue::String(env.as_str().to_owned()));
    }
    match expression {
        Expression::StringLiteral(literal) => Some(StaticValue::String(string_literal_value(literal))),
        Expression::TemplateLiteral(template) => template_literal_value(template).map(StaticValue::String),
        Expression::BooleanLiteral(literal) => Some(StaticValue::Boolean(literal.value)),
        Expression::Identifier(identifier)
            if identifier.name.as_str() == "undefined" && is_unbound_reference(scoping, identifier) =>
        {
            Some(StaticValue::Undefined)
        }
        Expression::UnaryExpression(unary) if unary.operator == UnaryOperator::Typeof => {
            eval_static_value(&unary.argument, scoping, env)
                .map(|value| StaticValue::String(type_name(&value).to_owned()))
        }
        _ => None,
    }
}

fn is_process_env_node_env<'a>(expression: &'a Expression<'a>, scoping: &Scoping) -> bool {
    let expression = unwrap_parentheses(expression);
    let Expression::StaticMemberExpression(node_env) = expression else {
        return false;
    };
    if node_env.optional || node_env.property.name.as_str() != "NODE_ENV" {
        return false;
    }
    let Expression::StaticMemberExpression(env) = unwrap_parentheses(&node_env.object) else {
        return false;
    };
    if env.optional || env.property.name.as_str() != "env" {
        return false;
    }
    let Expression::Identifier(process) = unwrap_parentheses(&env.object) else {
        return false;
    };
    process.name.as_str() == "process" && is_unbound_reference(scoping, process)
}

fn unwrap_parentheses<'a>(mut expression: &'a Expression<'a>) -> &'a Expression<'a> {
    while let Expression::ParenthesizedExpression(parenthesized) = expression {
        expression = &parenthesized.expression;
    }
    expression
}

fn static_equality(left: &StaticValue, right: &StaticValue, strict: bool) -> Option<bool> {
    match (left, right) {
        (StaticValue::Undefined, StaticValue::Undefined) => Some(true),
        (StaticValue::Boolean(left), StaticValue::Boolean(right)) => Some(left == right),
        (StaticValue::String(left), StaticValue::String(right)) => Some(left == right),
        (StaticValue::Undefined, _) | (_, StaticValue::Undefined) => Some(false),
        _ if strict => Some(false),
        _ => None,
    }
}

fn to_boolean(value: &StaticValue) -> bool {
    match value {
        StaticValue::Undefined => false,
        StaticValue::Boolean(value) => *value,
        StaticValue::String(text) => !text.is_empty(),
    }
}

fn type_name(value: &StaticValue) -> &'static str {
    match value {
        StaticValue::Undefined => "undefined",
        StaticValue::Boolean(_) => "boolean",
        StaticValue::String(_) => "string",
    }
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

fn emit(path: &str, source: &str, analysis: &Analysis, options: &CjsTransformOptions<'_>) -> Result<String, TsError> {
    let prefix = generated_prefix(source);
    let module_binding = format!("{prefix}module");

    let mut unique_specifiers: Vec<&str> = Vec::new();
    for call in &analysis.replacements {
        if call.guarded && !(options.resolves)(&call.specifier) {
            continue;
        }
        if !unique_specifiers.contains(&call.specifier.as_str()) {
            unique_specifiers.push(call.specifier.as_str());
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
        if call.guarded && !(options.resolves)(&call.specifier) {
            let message = quote_js_string(&format!("Cannot find module '{}'", call.specifier));
            let stub = format!(
                "(function () {{ const error = new Error({message}); error.code = \"MODULE_NOT_FOUND\"; throw error; }})()"
            );
            body.replace_range(start..end, &stub);
            continue;
        }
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

    fn transform_with_env(path: &str, source: &str, env: NodeEnv) -> CjsTransformed {
        match transform_common_js_with_env(path, source, env) {
            Ok(transformed) => transformed,
            Err(error) => panic!("transform failed: {error}"),
        }
    }

    fn scan_with_env(path: &str, source: &str, env: NodeEnv) -> CjsScan {
        match scan_common_js_with_env(path, source, env) {
            Ok(scan) => scan,
            Err(error) => panic!("scan failed: {error}"),
        }
    }

    fn error_with_env(path: &str, source: &str, env: NodeEnv) -> TsError {
        match transform_common_js_with_env(path, source, env) {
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
                guarded_requires: Vec::new(),
                dynamic_imports: Vec::new(),
                has_non_literal_dynamic_import: false,
            }
        );
    }

    #[test]
    fn prunes_statically_dead_node_env_branches() {
        let source = concat!(
            "if (process.env.NODE_ENV === 'production') {\n",
            "  module.exports = require('./cjs/x.production.js');\n",
            "} else {\n",
            "  module.exports = require('./cjs/x.development.js');\n",
            "}\n",
        );
        let scanned = scan("pkg/index.js", source);
        assert_eq!(scanned.requires, vec!["./cjs/x.development.js"]);
        let output = transform("pkg/index.js", source);
        assert_eq!(output.scan, scanned);
        assert!(
            output
                .code
                .contains("import __korvid_cjs_import_0 from \"./cjs/x.development.js\";"),
            "{}",
            output.code
        );
        assert!(
            !output.code.contains("from \"./cjs/x.production.js\""),
            "{}",
            output.code
        );
        assert_eq!(output.code.matches("from \"./cjs/").count(), 1, "{}", output.code);
        assert!(
            output
                .code
                .contains("module.exports = require('./cjs/x.production.js');"),
            "{}",
            output.code
        );
        assert!(
            output.code.contains("module.exports = __korvid_cjs_import_0;"),
            "{}",
            output.code
        );
        assert_esm_parses(&output.code);
    }

    #[test]
    fn prunes_reversed_inequality_and_missing_else_node_env_branches() {
        let reversed = concat!(
            "if ('production' !== process.env.NODE_ENV) {\n",
            "  require('./dev.js');\n",
            "} else {\n",
            "  require('./prod.js');\n",
            "}\n",
        );
        assert_eq!(scan("pkg/index.js", reversed).requires, vec!["./dev.js"]);
        let output = transform("pkg/index.js", reversed);
        assert!(output.code.contains("from \"./dev.js\";"), "{}", output.code);
        assert!(!output.code.contains("from \"./prod.js\";"), "{}", output.code);
        assert!(output.code.contains("require('./prod.js');"), "{}", output.code);
        assert_esm_parses(&output.code);

        let no_else = "if (process.env.NODE_ENV !== 'production') {\n  require('./dev.js');\n}\n";
        assert_eq!(scan("pkg/index.js", no_else).requires, vec!["./dev.js"]);

        let production_only = "if (process.env.NODE_ENV === 'production') {\n  require('./prod.js');\n}\n";
        assert!(scan("pkg/index.js", production_only).requires.is_empty());
        let output = transform("pkg/index.js", production_only);
        assert!(!output.code.contains("import "), "{}", output.code);
        assert!(output.code.contains("require('./prod.js');"), "{}", output.code);
        assert_esm_parses(&output.code);
    }

    #[test]
    fn prunes_node_env_conditional_expressions() {
        let source = "const mod = process.env.NODE_ENV === 'production' ? require('./prod.js') : require('./dev.js');\nmodule.exports = mod;\n";
        let scanned = scan("pkg/index.js", source);
        assert_eq!(scanned.requires, vec!["./dev.js"]);
        let output = transform("pkg/index.js", source);
        assert_eq!(output.scan, scanned);
        assert!(output.code.contains("from \"./dev.js\";"), "{}", output.code);
        assert!(!output.code.contains("from \"./prod.js\";"), "{}", output.code);
        assert!(output.code.contains("require('./prod.js')"), "{}", output.code);
        assert!(
            output.code.contains(
                "const mod = process.env.NODE_ENV === 'production' ? require('./prod.js') : __korvid_cjs_import_0;"
            ),
            "{}",
            output.code
        );
        assert_esm_parses(&output.code);
    }

    #[test]
    fn evaluates_negation_typeof_and_undefined_node_env_conditions() {
        let negated = concat!(
            "if (!(process.env.NODE_ENV === 'production')) {\n",
            "  require('./dev.js');\n",
            "} else {\n",
            "  require('./prod.js');\n",
            "}\n",
        );
        assert_eq!(scan("pkg/index.js", negated).requires, vec!["./dev.js"]);

        let typeof_undefined = concat!(
            "if (typeof process.env.NODE_ENV === 'undefined') {\n",
            "  require('./dev.js');\n",
            "} else {\n",
            "  require('./prod.js');\n",
            "}\n",
        );
        assert_eq!(scan("pkg/index.js", typeof_undefined).requires, vec!["./prod.js"]);

        let not_undefined = concat!(
            "if (typeof process.env.NODE_ENV !== 'undefined') {\n",
            "  require('./prod.js');\n",
            "} else {\n",
            "  require('./dev.js');\n",
            "}\n",
        );
        assert_eq!(scan("pkg/index.js", not_undefined).requires, vec!["./prod.js"]);

        let equals_undefined = "if (process.env.NODE_ENV === undefined) {\n  require('./dev.js');\n}\n";
        assert!(scan("pkg/index.js", equals_undefined).requires.is_empty());

        let not_equals_undefined = "if (process.env.NODE_ENV !== undefined) {\n  require('./prod.js');\n}\n";
        assert_eq!(scan("pkg/index.js", not_equals_undefined).requires, vec!["./prod.js"]);
    }

    #[test]
    fn ignores_dead_branch_dynamic_imports_and_unsupported_requires() {
        let source = concat!(
            "if (process.env.NODE_ENV === 'production') {\n",
            "  require.resolve('x');\n",
            "  require(dynamicName);\n",
            "  const r = require;\n",
            "  import('./prod.js');\n",
            "  import(dynamicImport);\n",
            "} else {\n",
            "  module.exports = require('./dev.js');\n",
            "}\n",
        );
        let scanned = scan("pkg/index.js", source);
        assert_eq!(scanned.requires, vec!["./dev.js"]);
        assert!(scanned.dynamic_imports.is_empty());
        assert!(!scanned.has_non_literal_dynamic_import);
        let output = transform("pkg/index.js", source);
        assert_eq!(output.scan, scanned);
        assert_esm_parses(&output.code);

        let live_resolve = error(
            "pkg/index.js",
            "if (process.env.NODE_ENV !== 'production') {\n  require.resolve('x');\n}\n",
        );
        assert_eq!(live_resolve.line, 2);
        assert_eq!(live_resolve.message, UNSUPPORTED_REQUIRE_USE_MESSAGE);

        let live_non_literal = error(
            "pkg/index.js",
            "if (process.env.NODE_ENV !== 'production') {\n  require(dynamicName);\n}\n",
        );
        assert_eq!(live_non_literal.line, 2);
        assert_eq!(live_non_literal.message, NON_LITERAL_REQUIRE_MESSAGE);
    }

    #[test]
    fn keeps_branches_when_condition_is_unknown() {
        let source = concat!(
            "if (globalThis.flag) {\n",
            "  require('./a.js');\n",
            "} else {\n",
            "  require('./b.js');\n",
            "}\n",
            "module.exports = 1;\n",
        );
        let scanned = scan("pkg/index.js", source);
        assert_eq!(scanned.requires, vec!["./a.js", "./b.js"]);
        let output = transform("pkg/index.js", source);
        assert_eq!(output.scan, scanned);
        assert_eq!(
            output.code.lines().filter(|line| line.starts_with("import ")).count(),
            2,
            "{}",
            output.code
        );
        assert_esm_parses(&output.code);
    }

    #[test]
    fn shadowed_process_disables_node_env_pruning() {
        let source = concat!(
            "function f(process) {\n",
            "  if (process.env.NODE_ENV === 'production') {\n",
            "    require('./prod.js');\n",
            "  } else {\n",
            "    require('./dev.js');\n",
            "  }\n",
            "}\n",
            "module.exports = f;\n",
        );
        let scanned = scan("pkg/index.js", source);
        assert_eq!(scanned.requires, vec!["./prod.js", "./dev.js"]);
        let output = transform("pkg/index.js", source);
        assert_eq!(output.scan, scanned);
        assert_eq!(
            output.code.lines().filter(|line| line.starts_with("import ")).count(),
            2,
            "{}",
            output.code
        );
        assert_esm_parses(&output.code);
    }

    #[test]
    fn prunes_nested_static_conditions_inside_live_branches() {
        let source = concat!(
            "if (process.env.NODE_ENV !== 'production') {\n",
            "  if (process.env.NODE_ENV === 'production') {\n",
            "    require('./prod.js');\n",
            "  } else {\n",
            "    require('./dev.js');\n",
            "  }\n",
            "} else {\n",
            "  if (process.env.NODE_ENV === 'test') {\n",
            "    require('./test.js');\n",
            "  }\n",
            "  require('./dead-prod.js');\n",
            "}\n",
        );
        let scanned = scan("pkg/index.js", source);
        assert_eq!(scanned.requires, vec!["./dev.js"]);
        let output = transform("pkg/index.js", source);
        assert_eq!(output.scan, scanned);
        assert!(output.code.contains("from \"./dev.js\";"), "{}", output.code);
        assert!(!output.code.contains("from \"./prod.js\";"), "{}", output.code);
        assert!(!output.code.contains("from \"./test.js\";"), "{}", output.code);
        assert!(!output.code.contains("from \"./dead-prod.js\";"), "{}", output.code);
        assert!(output.code.contains("require('./dead-prod.js');"), "{}", output.code);
        assert_esm_parses(&output.code);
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

    #[test]
    fn selects_development_or_production_requires_for_node_env() {
        let source = concat!(
            "if (process.env.NODE_ENV === 'production') {\n",
            "  module.exports = require('./cjs/x.production.js');\n",
            "} else {\n",
            "  module.exports = require('./cjs/x.development.js');\n",
            "}\n",
        );

        let development_scan = scan_with_env("pkg/index.js", source, NodeEnv::Development);
        assert_eq!(development_scan.requires, vec!["./cjs/x.development.js"]);
        let development = transform_with_env("pkg/index.js", source, NodeEnv::Development);
        assert_eq!(development.scan, development_scan);
        assert!(
            development
                .code
                .contains("import __korvid_cjs_import_0 from \"./cjs/x.development.js\";"),
            "{}",
            development.code
        );
        assert!(
            !development.code.contains("from \"./cjs/x.production.js\""),
            "{}",
            development.code
        );
        assert!(
            development
                .code
                .contains("module.exports = require('./cjs/x.production.js');"),
            "{}",
            development.code
        );
        assert!(
            development.code.contains("module.exports = __korvid_cjs_import_0;"),
            "{}",
            development.code
        );
        assert_esm_parses(&development.code);

        let production_scan = scan_with_env("pkg/index.js", source, NodeEnv::Production);
        assert_eq!(production_scan.requires, vec!["./cjs/x.production.js"]);
        let production = transform_with_env("pkg/index.js", source, NodeEnv::Production);
        assert_eq!(production.scan, production_scan);
        assert!(
            production
                .code
                .contains("import __korvid_cjs_import_0 from \"./cjs/x.production.js\";"),
            "{}",
            production.code
        );
        assert!(
            !production.code.contains("from \"./cjs/x.development.js\""),
            "{}",
            production.code
        );
        assert!(
            production
                .code
                .contains("module.exports = require('./cjs/x.development.js');"),
            "{}",
            production.code
        );
        assert!(
            production.code.contains("module.exports = __korvid_cjs_import_0;"),
            "{}",
            production.code
        );
        assert_esm_parses(&production.code);
    }

    #[test]
    fn prunes_reversed_inequality_forms_in_production() {
        let source = concat!(
            "if ('production' !== process.env.NODE_ENV) {\n",
            "  require('./dev.js');\n",
            "} else {\n",
            "  require('./prod.js');\n",
            "}\n",
            "if (process.env.NODE_ENV !== 'production') {\n",
            "  require('./dev-only.js');\n",
            "}\n",
            "if (process.env.NODE_ENV === 'production') {\n",
            "  require('./prod-only.js');\n",
            "}\n",
        );

        let production_scan = scan_with_env("pkg/index.js", source, NodeEnv::Production);
        assert_eq!(production_scan.requires, vec!["./prod.js", "./prod-only.js"]);
        let production = transform_with_env("pkg/index.js", source, NodeEnv::Production);
        assert_eq!(production.scan, production_scan);
        assert!(production.code.contains("from \"./prod.js\";"), "{}", production.code);
        assert!(
            production.code.contains("from \"./prod-only.js\";"),
            "{}",
            production.code
        );
        assert!(!production.code.contains("from \"./dev.js\";"), "{}", production.code);
        assert!(
            !production.code.contains("from \"./dev-only.js\";"),
            "{}",
            production.code
        );
        assert!(production.code.contains("require('./dev.js');"), "{}", production.code);
        assert!(
            production.code.contains("require('./dev-only.js');"),
            "{}",
            production.code
        );
        assert!(
            !production.code.contains("require('./prod.js');"),
            "{}",
            production.code
        );
        assert_esm_parses(&production.code);

        let development_scan = scan_with_env("pkg/index.js", source, NodeEnv::Development);
        assert_eq!(development_scan.requires, vec!["./dev.js", "./dev-only.js"]);
        let development = transform_with_env("pkg/index.js", source, NodeEnv::Development);
        assert_eq!(development.scan, development_scan);
        assert!(development.code.contains("from \"./dev.js\";"), "{}", development.code);
        assert!(
            development.code.contains("from \"./dev-only.js\";"),
            "{}",
            development.code
        );
        assert!(
            !development.code.contains("from \"./prod.js\";"),
            "{}",
            development.code
        );
        assert!(
            !development.code.contains("from \"./prod-only.js\";"),
            "{}",
            development.code
        );
        assert!(
            development.code.contains("require('./prod.js');"),
            "{}",
            development.code
        );
        assert_esm_parses(&development.code);
    }

    #[test]
    fn prunes_conditional_expressions_and_nested_branches_in_both_envs() {
        let source = concat!(
            "const mod = process.env.NODE_ENV === 'production'\n",
            "  ? require('./prod.js')\n",
            "  : require('./dev.js');\n",
            "if (process.env.NODE_ENV === 'production') {\n",
            "  if (process.env.NODE_ENV !== 'development') {\n",
            "    require('./prod-inner.js');\n",
            "  }\n",
            "} else {\n",
            "  if (process.env.NODE_ENV === 'development') {\n",
            "    require('./dev-inner.js');\n",
            "  }\n",
            "}\n",
            "module.exports = mod;\n",
        );

        let development_scan = scan_with_env("pkg/index.js", source, NodeEnv::Development);
        assert_eq!(development_scan.requires, vec!["./dev.js", "./dev-inner.js"]);
        let development = transform_with_env("pkg/index.js", source, NodeEnv::Development);
        assert_eq!(development.scan, development_scan);
        assert!(development.code.contains("from \"./dev.js\";"), "{}", development.code);
        assert!(
            development.code.contains("from \"./dev-inner.js\";"),
            "{}",
            development.code
        );
        assert!(
            !development.code.contains("from \"./prod.js\";"),
            "{}",
            development.code
        );
        assert!(
            !development.code.contains("from \"./prod-inner.js\";"),
            "{}",
            development.code
        );
        assert!(
            development.code.contains("require('./prod.js')"),
            "{}",
            development.code
        );
        assert!(
            development.code.contains("require('./prod-inner.js');"),
            "{}",
            development.code
        );
        assert!(
            development.code.contains(": __korvid_cjs_import_0;"),
            "{}",
            development.code
        );
        assert_esm_parses(&development.code);

        let production_scan = scan_with_env("pkg/index.js", source, NodeEnv::Production);
        assert_eq!(production_scan.requires, vec!["./prod.js", "./prod-inner.js"]);
        let production = transform_with_env("pkg/index.js", source, NodeEnv::Production);
        assert_eq!(production.scan, production_scan);
        assert!(production.code.contains("from \"./prod.js\";"), "{}", production.code);
        assert!(
            production.code.contains("from \"./prod-inner.js\";"),
            "{}",
            production.code
        );
        assert!(!production.code.contains("from \"./dev.js\";"), "{}", production.code);
        assert!(
            !production.code.contains("from \"./dev-inner.js\";"),
            "{}",
            production.code
        );
        assert!(production.code.contains("require('./dev.js')"), "{}", production.code);
        assert!(
            production.code.contains("require('./dev-inner.js');"),
            "{}",
            production.code
        );
        assert_esm_parses(&production.code);
    }

    #[test]
    fn keeps_branches_when_condition_is_unknown_in_both_envs() {
        let source = concat!(
            "if (globalThis.flag) {\n",
            "  require('./a.js');\n",
            "} else {\n",
            "  require('./b.js');\n",
            "}\n",
            "module.exports = 1;\n",
        );
        for env in [NodeEnv::Development, NodeEnv::Production] {
            let scanned = scan_with_env("pkg/index.js", source, env);
            assert_eq!(scanned.requires, vec!["./a.js", "./b.js"]);
            let output = transform_with_env("pkg/index.js", source, env);
            assert_eq!(output.scan, scanned);
            assert_eq!(
                output.code.lines().filter(|line| line.starts_with("import ")).count(),
                2,
                "{}",
                output.code
            );
            assert_esm_parses(&output.code);
        }
    }

    #[test]
    fn compares_node_env_to_development_strings_and_undefined_in_both_envs() {
        let source = concat!(
            "if (process.env.NODE_ENV === 'development') {\n",
            "  require('./is-dev.js');\n",
            "} else {\n",
            "  require('./not-dev.js');\n",
            "}\n",
            "if (process.env.NODE_ENV === undefined) {\n",
            "  require('./equals-undefined.js');\n",
            "}\n",
            "if (process.env.NODE_ENV !== undefined) {\n",
            "  require('./not-equals-undefined.js');\n",
            "}\n",
            "if (process.env.NODE_ENV == undefined) {\n",
            "  require('./loose-equals-undefined.js');\n",
            "}\n",
            "if (process.env.NODE_ENV != undefined) {\n",
            "  require('./loose-not-equals-undefined.js');\n",
            "}\n",
            "if (typeof process.env.NODE_ENV === 'string') {\n",
            "  require('./typeof-string.js');\n",
            "}\n",
            "if (process.env.NODE_ENV === 'staging') {\n",
            "  require('./staging.js');\n",
            "} else {\n",
            "  require('./not-staging.js');\n",
            "}\n",
            "if (process.env.NODE_ENV !== 'staging') {\n",
            "  require('./not-equal-staging.js');\n",
            "}\n",
            "module.exports = 1;\n",
        );

        let development_scan = scan_with_env("pkg/index.js", source, NodeEnv::Development);
        assert_eq!(
            development_scan.requires,
            vec![
                "./is-dev.js",
                "./not-equals-undefined.js",
                "./loose-not-equals-undefined.js",
                "./typeof-string.js",
                "./not-staging.js",
                "./not-equal-staging.js",
            ]
        );
        let development = transform_with_env("pkg/index.js", source, NodeEnv::Development);
        assert_eq!(development.scan, development_scan);
        for dead in [
            "require('./not-dev.js');",
            "require('./equals-undefined.js');",
            "require('./loose-equals-undefined.js');",
            "require('./staging.js');",
        ] {
            assert!(
                development.code.contains(dead),
                "{dead} missing in {}",
                development.code
            );
        }
        for dead in [
            "from \"./not-dev.js\"",
            "from \"./equals-undefined.js\"",
            "from \"./loose-equals-undefined.js\"",
            "from \"./staging.js\"",
        ] {
            assert!(
                !development.code.contains(dead),
                "{dead} imported in {}",
                development.code
            );
        }
        assert_esm_parses(&development.code);

        let production_scan = scan_with_env("pkg/index.js", source, NodeEnv::Production);
        assert_eq!(
            production_scan.requires,
            vec![
                "./not-dev.js",
                "./not-equals-undefined.js",
                "./loose-not-equals-undefined.js",
                "./typeof-string.js",
                "./not-staging.js",
                "./not-equal-staging.js",
            ]
        );
        let production = transform_with_env("pkg/index.js", source, NodeEnv::Production);
        assert_eq!(production.scan, production_scan);
        for dead in [
            "require('./is-dev.js');",
            "require('./equals-undefined.js');",
            "require('./loose-equals-undefined.js');",
            "require('./staging.js');",
        ] {
            assert!(production.code.contains(dead), "{dead} missing in {}", production.code);
        }
        for dead in [
            "from \"./is-dev.js\"",
            "from \"./equals-undefined.js\"",
            "from \"./loose-equals-undefined.js\"",
            "from \"./staging.js\"",
        ] {
            assert!(
                !production.code.contains(dead),
                "{dead} imported in {}",
                production.code
            );
        }
        assert_esm_parses(&production.code);
    }

    #[test]
    fn default_wrappers_match_development_variant() {
        let source = concat!(
            "if (process.env.NODE_ENV === 'production') {\n",
            "  require('./cjs/x.production.js');\n",
            "} else {\n",
            "  require('./cjs/x.development.js');\n",
            "}\n",
            "if (process.env.NODE_ENV !== undefined) {\n",
            "  require('./defined.js');\n",
            "}\n",
        );
        assert_eq!(NodeEnv::Development.as_str(), "development");
        assert_eq!(NodeEnv::Production.as_str(), "production");
        assert_eq!(
            scan("pkg/index.js", source),
            scan_with_env("pkg/index.js", source, NodeEnv::Development)
        );
        assert_eq!(
            transform("pkg/index.js", source),
            transform_with_env("pkg/index.js", source, NodeEnv::Development)
        );
    }

    #[test]
    fn ignores_dead_branch_errors_and_positions_live_errors_in_both_envs() {
        let dead_production = concat!(
            "if (process.env.NODE_ENV === 'production') {\n",
            "  require.resolve('x');\n",
            "  require(dynamicName);\n",
            "  const r = require;\n",
            "  import('./prod.js');\n",
            "  import(dynamicImport);\n",
            "} else {\n",
            "  module.exports = require('./dev.js');\n",
            "}\n",
        );
        let development_scan = scan_with_env("pkg/index.js", dead_production, NodeEnv::Development);
        assert_eq!(development_scan.requires, vec!["./dev.js"]);
        assert!(development_scan.dynamic_imports.is_empty());
        assert!(!development_scan.has_non_literal_dynamic_import);
        let development = transform_with_env("pkg/index.js", dead_production, NodeEnv::Development);
        assert_eq!(development.scan, development_scan);
        assert_esm_parses(&development.code);

        let production_error = error_with_env("pkg/index.js", dead_production, NodeEnv::Production);
        assert_eq!(production_error.path, "pkg/index.js");
        assert_eq!(production_error.line, 2);
        assert_eq!(production_error.column, 3);
        assert_eq!(production_error.message, UNSUPPORTED_REQUIRE_USE_MESSAGE);

        let dead_development = concat!(
            "if (process.env.NODE_ENV === 'production') {\n",
            "  module.exports = require('./prod.js');\n",
            "} else {\n",
            "  require.resolve('x');\n",
            "  require(dynamicName);\n",
            "  const r = require;\n",
            "  import('./dev.js');\n",
            "  import(dynamicImport);\n",
            "}\n",
        );
        let production_scan = scan_with_env("pkg/index.js", dead_development, NodeEnv::Production);
        assert_eq!(production_scan.requires, vec!["./prod.js"]);
        assert!(production_scan.dynamic_imports.is_empty());
        assert!(!production_scan.has_non_literal_dynamic_import);
        let production = transform_with_env("pkg/index.js", dead_development, NodeEnv::Production);
        assert_eq!(production.scan, production_scan);
        assert_esm_parses(&production.code);

        let development_error = error_with_env("pkg/index.js", dead_development, NodeEnv::Development);
        assert_eq!(development_error.path, "pkg/index.js");
        assert_eq!(development_error.line, 4);
        assert_eq!(development_error.column, 3);
        assert_eq!(development_error.message, UNSUPPORTED_REQUIRE_USE_MESSAGE);

        let production_dynamic = concat!(
            "if (process.env.NODE_ENV === 'production') {\n",
            "  require(dynamicName);\n",
            "} else {\n",
            "  module.exports = require('./dev.js');\n",
            "}\n",
        );
        let production_dynamic_error = error_with_env("pkg/index.js", production_dynamic, NodeEnv::Production);
        assert_eq!(production_dynamic_error.line, 2);
        assert_eq!(production_dynamic_error.message, NON_LITERAL_REQUIRE_MESSAGE);
        let development_clean = scan_with_env("pkg/index.js", production_dynamic, NodeEnv::Development);
        assert_eq!(development_clean.requires, vec!["./dev.js"]);

        let development_dynamic = concat!(
            "if (process.env.NODE_ENV === 'production') {\n",
            "  module.exports = require('./prod.js');\n",
            "} else {\n",
            "  require(dynamicName);\n",
            "}\n",
        );
        let development_dynamic_error = error_with_env("pkg/index.js", development_dynamic, NodeEnv::Development);
        assert_eq!(development_dynamic_error.line, 4);
        assert_eq!(development_dynamic_error.message, NON_LITERAL_REQUIRE_MESSAGE);
        let production_clean = scan_with_env("pkg/index.js", development_dynamic, NodeEnv::Production);
        assert_eq!(production_clean.requires, vec!["./prod.js"]);
    }

    #[test]
    fn guarded_requires_of_unresolved_modules_become_runtime_throws() {
        let source = concat!(
            "try {\n",
            "  const optional = require('optional-pkg');\n",
            "} catch (error) {\n",
            "  const fallback = null;\n",
            "}\n",
            "const core = require('./core.js');\n",
            "module.exports = { optional: typeof optional !== 'undefined', core };\n",
        );
        let scanned = scan("pkg/index.js", source);
        assert_eq!(scanned.requires, vec!["optional-pkg", "./core.js"]);
        assert_eq!(scanned.guarded_requires, vec!["optional-pkg"]);

        let resolves = |specifier: &str| specifier != "optional-pkg";
        let output = match transform_common_js_with_options(
            "pkg/index.js",
            source,
            NodeEnv::Development,
            &CjsTransformOptions { resolves: &resolves },
        ) {
            Ok(output) => output,
            Err(error) => panic!("transform failed: {error}"),
        };
        assert!(
            !output
                .code
                .contains("import __korvid_cjs_import_0 from \"optional-pkg\""),
            "an unresolved guarded require must not emit an import: {}",
            output.code
        );
        assert!(
            output.code.contains("import __korvid_cjs_import_0 from \"./core.js\""),
            "resolved requires still import: {}",
            output.code
        );
        assert!(
            output.code.contains("error.code = \"MODULE_NOT_FOUND\""),
            "the guarded require must throw MODULE_NOT_FOUND at runtime: {}",
            output.code
        );
        assert_esm_parses(&output.code);

        // A resolved guarded require stays an ordinary import.
        let all = |_: &str| true;
        let resolved_output = match transform_common_js_with_options(
            "pkg/index.js",
            source,
            NodeEnv::Development,
            &CjsTransformOptions { resolves: &all },
        ) {
            Ok(output) => output,
            Err(error) => panic!("transform failed: {error}"),
        };
        assert!(
            resolved_output.code.contains("from \"optional-pkg\""),
            "a resolved guarded require still imports: {}",
            resolved_output.code
        );
    }
}
