//! Source-level helpers for completion, hover and definition: import bindings,
//! import-specifier context at the cursor, and a lightweight receiver-type
//! model for builder chains.

use std::collections::BTreeMap;

use crate::analysis::{Position, Range};

use super::api;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Binding {
    Named { module: String, name: String },
    Namespace { module: String },
}

/// Imported identifiers of one document, enough to resolve contract symbols
/// without a type checker.
#[derive(Debug, Default)]
pub(crate) struct ImportScope {
    bindings: BTreeMap<String, Binding>,
    modules: Vec<String>,
}

impl ImportScope {
    pub(crate) fn from_source(source: &str) -> Self {
        let mut scope = Self::default();
        let bytes = source.as_bytes();
        let mut index = 0;
        while index < bytes.len() {
            if starts_with_keyword(source, index, "import") {
                let mut cursor = index + "import".len();
                skip_ws(bytes, &mut cursor);
                if cursor < bytes.len() && (bytes[cursor] == b'(' || bytes[cursor] == b'.') {
                    index = cursor;
                    continue;
                }
                if cursor < bytes.len() && (bytes[cursor] == b'"' || bytes[cursor] == b'\'') {
                    let (module, end) = parse_string(source, cursor);
                    scope.record_module(&module);
                    index = end;
                    continue;
                }
                let binding_start = cursor;
                let mut scan = cursor;
                let mut found = None;
                while scan < bytes.len() {
                    if starts_with_keyword(source, scan, "from") {
                        let mut after = scan + "from".len();
                        skip_ws(bytes, &mut after);
                        if after < bytes.len() && (bytes[after] == b'"' || bytes[after] == b'\'') {
                            let (module, end) = parse_string(source, after);
                            found = Some((scan, module, end));
                            break;
                        }
                    }
                    if bytes[scan] == b';' {
                        break;
                    }
                    scan += 1;
                }
                if let Some((from_start, module, end)) = found {
                    let bindings = &source[binding_start..from_start];
                    scope.add_import(&module, bindings);
                    index = end;
                    continue;
                }
                index = cursor;
                continue;
            }
            index += 1;
        }
        scope
    }

    pub(crate) fn binding(&self, name: &str) -> Option<&Binding> {
        self.bindings.get(name)
    }

    pub(crate) fn modules(&self) -> &[String] {
        &self.modules
    }

    fn record_module(&mut self, module: &str) {
        if !module.starts_with("korvid") {
            return;
        }
        if !self.modules.iter().any(|existing| existing == module) {
            self.modules.push(module.to_owned());
        }
    }

    fn bind(&mut self, local: &str, binding: Binding, module: &str) {
        self.record_module(module);
        self.bindings.insert(local.to_owned(), binding);
    }

    fn add_import(&mut self, module: &str, bindings_text: &str) {
        if !module.starts_with("korvid") {
            return;
        }
        let mut rest = bindings_text.trim();
        if let Some(stripped) = rest.strip_prefix("type")
            && stripped.starts_with(|character: char| character.is_whitespace())
        {
            rest = stripped.trim_start();
        }
        let (before, braces) = match rest.find('{') {
            Some(open) => {
                let after = &rest[open + 1..];
                let end = after.find('}').unwrap_or(after.len());
                (&rest[..open], Some(&after[..end]))
            }
            None => (rest, None),
        };
        let before = before.trim().trim_end_matches(',').trim();
        if let Some(star) = before.find('*') {
            let after = before[star + 1..].trim();
            if let Some(alias) = after.strip_prefix("as").map(str::trim)
                && is_identifier(alias)
            {
                self.bind(
                    alias,
                    Binding::Namespace {
                        module: module.to_owned(),
                    },
                    module,
                );
            }
        } else if !before.is_empty() {
            let default = before.split(',').next().unwrap_or("").trim();
            if is_identifier(default) {
                self.bind(
                    default,
                    Binding::Named {
                        module: module.to_owned(),
                        name: "default".to_owned(),
                    },
                    module,
                );
            }
        }
        if let Some(braces) = braces {
            for item in braces.split(',') {
                let item = item.trim();
                if item.is_empty() {
                    continue;
                }
                let item = if let Some(stripped) = item.strip_prefix("type")
                    && stripped.starts_with(|character: char| character.is_whitespace())
                {
                    stripped.trim_start()
                } else {
                    item
                };
                let parts: Vec<&str> = item.split_whitespace().collect();
                let (imported, local) = match parts.as_slice() {
                    [name] => (*name, *name),
                    [name, "as", alias] => (*name, *alias),
                    _ => continue,
                };
                if is_identifier(imported) && is_identifier(local) {
                    self.bind(
                        local,
                        Binding::Named {
                            module: module.to_owned(),
                            name: imported.to_owned(),
                        },
                        module,
                    );
                }
            }
        }
    }
}

fn is_identifier(text: &str) -> bool {
    let mut characters = text.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_' || first == '$')
        && characters.all(|character| character.is_ascii_alphanumeric() || character == '_' || character == '$')
}

fn starts_with_keyword(source: &str, index: usize, keyword: &str) -> bool {
    if !source[index..].starts_with(keyword) {
        return false;
    }
    let before_ok = source[..index]
        .chars()
        .next_back()
        .is_none_or(|character| !(character.is_ascii_alphanumeric() || character == '_' || character == '$'));
    let after_index = index + keyword.len();
    let after_ok = source[after_index..]
        .chars()
        .next()
        .is_none_or(|character| !(character.is_ascii_alphanumeric() || character == '_' || character == '$'));
    before_ok && after_ok
}

fn skip_ws(bytes: &[u8], index: &mut usize) {
    while *index < bytes.len() && bytes[*index].is_ascii_whitespace() {
        *index += 1;
    }
}

fn parse_string(source: &str, start: usize) -> (String, usize) {
    let Some(quote) = source[start..].chars().next() else {
        return (String::new(), source.len());
    };
    let mut out = String::new();
    let mut characters = source[start + quote.len_utf8()..].char_indices();
    while let Some((offset, character)) = characters.next() {
        if character == '\\' {
            if let Some((_, escaped)) = characters.next() {
                out.push(escaped);
            }
            continue;
        }
        if character == quote {
            let end = start + quote.len_utf8() + offset + character.len_utf8();
            return (out, end);
        }
        if character == '\n' {
            let end = start + quote.len_utf8() + offset;
            return (out, end);
        }
        out.push(character);
    }
    (out, source.len())
}

// ---------------------------------------------------------------------------
// Positions and words

/// Zero-based line / UTF-16 column for a byte offset.
pub(crate) fn position_at_offset(source: &str, offset: usize) -> Position {
    let mut position = Position::START;
    let mut seen = 0usize;
    for (byte_index, character) in source.char_indices() {
        if byte_index >= offset {
            break;
        }
        seen = byte_index + character.len_utf8();
        if character == '\n' {
            position.line += 1;
            position.character = 0;
        } else {
            position.character += character.len_utf16() as u32;
        }
    }
    let _ = seen;
    position
}

fn identifier_char(character: char) -> bool {
    character.is_ascii_alphanumeric() || character == '_' || character == '$'
}

/// The identifier under `offset` plus its LSP range.
pub(crate) fn word_at(source: &str, offset: usize) -> Option<(String, Range)> {
    let offset = offset.min(source.len());
    let mut start = offset;
    while start > 0 {
        let Some(character) = source[..start].chars().next_back() else {
            break;
        };
        if identifier_char(character) {
            start -= character.len_utf8();
        } else {
            break;
        }
    }
    let mut end = offset;
    while end < source.len() {
        let Some(character) = source[end..].chars().next() else {
            break;
        };
        if identifier_char(character) {
            end += character.len_utf8();
        } else {
            break;
        }
    }
    if start == end {
        return None;
    }
    Some((
        source[start..end].to_owned(),
        Range::new(position_at_offset(source, start), position_at_offset(source, end)),
    ))
}

// ---------------------------------------------------------------------------
// Import specifier strings

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SpecifierContext {
    pub content: String,
    pub range: Range,
}

/// If the cursor is inside an import specifier string (`import ... from "..."`
/// or literal `import("...")`), return the string contents and its range.
pub(crate) fn specifier_context(source: &str, offset: usize) -> Option<SpecifierContext> {
    let offset = offset.min(source.len());
    let line_start = source[..offset].rfind('\n').map(|index| index + 1).unwrap_or(0);
    let line_end = source[offset..]
        .find('\n')
        .map(|index| offset + index)
        .unwrap_or(source.len());
    let line = &source[line_start..line_end];
    let cursor = offset - line_start;
    let bytes = line.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'"' || byte == b'\'' || byte == b'`' {
            let quote = byte;
            let quote_start = index;
            index += 1;
            while index < bytes.len() {
                if bytes[index] == b'\\' {
                    index += 2;
                    continue;
                }
                if bytes[index] == quote {
                    break;
                }
                index += 1;
            }
            let content_start = quote_start + 1;
            let content_end = index.min(bytes.len());
            if cursor >= content_start && cursor <= content_end {
                let prefix = &line[..quote_start];
                if !is_import_specifier_prefix(prefix) {
                    return None;
                }
                let content = line[content_start..content_end.min(line.len())].to_owned();
                let absolute_start = line_start + content_start;
                let absolute_end = line_start + content_end;
                return Some(SpecifierContext {
                    content,
                    range: Range::new(
                        position_at_offset(source, absolute_start),
                        position_at_offset(source, absolute_end),
                    ),
                });
            }
            if index < bytes.len() && bytes[index] == quote {
                index += 1;
            }
            continue;
        }
        index += 1;
    }
    None
}

fn is_import_specifier_prefix(prefix: &str) -> bool {
    let trimmed = prefix.trim_end();
    if let Some(before) = trimmed.strip_suffix("from")
        && (before.is_empty() || !identifier_char(before.chars().next_back().unwrap_or(' ')))
    {
        return true;
    }
    if let Some(before_paren) = trimmed.strip_suffix('(') {
        let before = before_paren.trim_end();
        if let Some(before_import) = before.strip_suffix("import")
            && (before_import.is_empty() || !identifier_char(before_import.chars().next_back().unwrap_or(' ')))
        {
            return true;
        }
    }
    false
}

/// If the cursor is inside `import { ... } from "module"` on one line, return
/// the module name so the server can complete its exports.
pub(crate) fn import_braces_module(source: &str, offset: usize) -> Option<String> {
    let offset = offset.min(source.len());
    let line_start = source[..offset].rfind('\n').map(|index| index + 1).unwrap_or(0);
    let line_end = source[offset..]
        .find('\n')
        .map(|index| offset + index)
        .unwrap_or(source.len());
    let line = &source[line_start..line_end];
    let cursor = offset - line_start;
    let before = &line[..cursor];
    let after = &line[cursor..];
    let open = before.rfind('{')?;
    if before[open..].contains('}') {
        return None;
    }
    if !before[..open].contains("import") {
        return None;
    }
    let close = after.find('}')?;
    let rest = after[close + 1..].trim_start();
    let rest = rest.strip_prefix("from")?.trim_start();
    let quote = rest.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let inner = &rest[quote.len_utf8()..];
    let end = inner.find(quote)?;
    Some(inner[..end].to_owned())
}

// ---------------------------------------------------------------------------
// Lightweight receiver model for builder chains

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Receiver {
    Namespace(String),
    Type { module: String, type_name: String },
}

/// Resolve the receiver expression immediately before `.` to a contract module
/// namespace or interface type. Returns `None` when the receiver cannot be
/// identified confidently.
pub(crate) fn resolve_receiver(source: &str, dot: usize, scope: &ImportScope) -> Option<Receiver> {
    resolve_receiver_text(&source[..dot.min(source.len())], scope)
}

fn resolve_receiver_text(text: &str, scope: &ImportScope) -> Option<Receiver> {
    let trimmed = text.trim_end();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.ends_with(')') {
        let open = matching_open_paren(trimmed, trimmed.len() - 1)?;
        let callee = trimmed[..open].trim_end();
        let (name, before) = split_trailing_identifier(callee)?;
        let before_trimmed = before.trim_end();
        if let Some(stripped) = before_trimmed.strip_suffix('.') {
            let receiver = resolve_receiver_text(stripped, scope)?;
            return resolve_member_result(receiver, name);
        }
        let Binding::Named { module, name: original } = scope.binding(name)? else {
            return None;
        };
        let symbol = api::lookup_symbol(module, original)?;
        if symbol.kind != api::SymbolKind::Function {
            return None;
        }
        let returns = symbol.returns?;
        if is_self_type(returns) {
            return None;
        }
        let base = api::base_type_name(returns)?;
        let type_module = api::type_module(symbol.module, base).unwrap_or(symbol.module);
        return Some(Receiver::Type {
            module: type_module.to_owned(),
            type_name: base.to_owned(),
        });
    }
    let (name, before) = split_trailing_identifier(trimmed)?;
    let before_trimmed = before.trim_end();
    if let Some(stripped) = before_trimmed.strip_suffix('.') {
        let receiver = resolve_receiver_text(stripped, scope)?;
        return match receiver {
            Receiver::Namespace(_) => None,
            Receiver::Type { module, type_name } => {
                let member = api::lookup_member(&module, &type_name, name)?;
                let returns = member.returns?;
                if is_self_type(returns) {
                    return Some(Receiver::Type { module, type_name });
                }
                let base = api::base_type_name(returns)?;
                let type_module = api::type_module(&module, base).unwrap_or(module.as_str());
                Some(Receiver::Type {
                    module: type_module.to_owned(),
                    type_name: base.to_owned(),
                })
            }
        };
    }
    match scope.binding(name)? {
        Binding::Namespace { module } => Some(Receiver::Namespace(module.clone())),
        Binding::Named { .. } => None,
    }
}

fn resolve_member_result(receiver: Receiver, member_name: &str) -> Option<Receiver> {
    match receiver {
        Receiver::Namespace(module) => {
            let symbol = api::lookup_symbol(&module, member_name)?;
            if symbol.kind != api::SymbolKind::Function {
                return None;
            }
            let returns = symbol.returns?;
            if is_self_type(returns) {
                return None;
            }
            let base = api::base_type_name(returns)?;
            let type_module = api::type_module(symbol.module, base).unwrap_or(symbol.module);
            Some(Receiver::Type {
                module: type_module.to_owned(),
                type_name: base.to_owned(),
            })
        }
        Receiver::Type { module, type_name } => {
            let member = api::lookup_member(&module, &type_name, member_name)?;
            let returns = member.returns?;
            if is_self_type(returns) {
                return Some(Receiver::Type { module, type_name });
            }
            let base = api::base_type_name(returns)?;
            let type_module = api::type_module(&module, base).unwrap_or(module.as_str());
            Some(Receiver::Type {
                module: type_module.to_owned(),
                type_name: base.to_owned(),
            })
        }
    }
}

fn is_self_type(ty: &str) -> bool {
    matches!(ty.trim(), "this" | "Self")
}

fn matching_open_paren(text: &str, close: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut index = close;
    loop {
        match bytes.get(index)? {
            b')' => depth += 1,
            b'(' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
        if index == 0 {
            return None;
        }
        index -= 1;
    }
}

fn split_trailing_identifier(text: &str) -> Option<(&str, &str)> {
    let trimmed = text.trim_end();
    let end = trimmed.len();
    let mut start = end;
    while start > 0 {
        let character = trimmed[..start].chars().next_back()?;
        if identifier_char(character) {
            start -= character.len_utf8();
        } else {
            break;
        }
    }
    if start == end {
        return None;
    }
    Some((&trimmed[start..end], &trimmed[..start]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_named_namespace_alias_and_type_only_imports() {
        let source = r#"import { div as box, rgb, type Color } from "korvid";
import * as kit from "korvid/kit";
import type { Props } from "./props";
import { expect } from "korvid/test";
import "./side-effect.js";
"#;
        let scope = ImportScope::from_source(source);
        assert_eq!(
            scope.binding("box"),
            Some(&Binding::Named {
                module: "korvid".to_owned(),
                name: "div".to_owned()
            })
        );
        assert_eq!(
            scope.binding("kit"),
            Some(&Binding::Namespace {
                module: "korvid/kit".to_owned()
            })
        );
        assert_eq!(
            scope.binding("Color"),
            Some(&Binding::Named {
                module: "korvid".to_owned(),
                name: "Color".to_owned()
            })
        );
        assert!(scope.binding("Props").is_none());
        assert_eq!(
            scope.binding("expect"),
            Some(&Binding::Named {
                module: "korvid/test".to_owned(),
                name: "expect".to_owned()
            })
        );
        assert_eq!(scope.modules(), ["korvid", "korvid/kit", "korvid/test"]);
    }

    #[test]
    fn finds_import_specifier_context_and_replacement_range() {
        let source = "const x = 1;\nimport { div } from \"./ut\";\n";
        let offset = source.find("./ut").unwrap_or_default() + 3;
        let context = match specifier_context(source, offset) {
            Some(context) => context,
            None => panic!("expected a specifier context"),
        };
        assert_eq!(context.content, "./ut");
        assert_eq!(context.range.start.line, 1);
        assert_eq!(context.range.start.character, 21);
        assert_eq!(context.range.end.character, 25);

        let dynamic = "const m = import(\"./ut\");\n";
        let offset = dynamic.find("./ut").unwrap_or_default() + 2;
        assert_eq!(
            specifier_context(dynamic, offset).map(|context| context.content),
            Some("./ut".to_owned())
        );
        assert!(specifier_context("const s = \"./ut\";", 12).is_none());
    }

    #[test]
    fn detects_import_braces_for_export_completion() {
        let source = "import { div } from \"korvid\";\n";
        let offset = source.find("div").unwrap_or_default();
        assert_eq!(import_braces_module(source, offset).as_deref(), Some("korvid"));
        assert_eq!(import_braces_module(source, 0), None);
    }

    #[test]
    fn resolves_builder_chains_and_namespace_members() {
        let source = r#"import { div, uniformList } from "korvid";
import * as k from "korvid";
const a = div().flex().
"#;
        let scope = ImportScope::from_source(source);
        let dot = source.rfind('.').unwrap_or_default();
        assert_eq!(
            resolve_receiver(source, dot, &scope),
            Some(Receiver::Type {
                module: "korvid".to_owned(),
                type_name: "Div".to_owned()
            })
        );

        let prefix = "import { div } from \"korvid\";\nconst a = div().flex().";
        let scope = ImportScope::from_source(prefix);
        let dot = prefix.len() - 1;
        assert_eq!(
            resolve_receiver(prefix, dot, &scope),
            Some(Receiver::Type {
                module: "korvid".to_owned(),
                type_name: "Div".to_owned()
            })
        );

        let prefix = "import { uniformList } from \"korvid\";\nconst a = uniformList().";
        let scope = ImportScope::from_source(prefix);
        let dot = prefix.len() - 1;
        assert_eq!(
            resolve_receiver(prefix, dot, &scope),
            Some(Receiver::Type {
                module: "korvid".to_owned(),
                type_name: "UniformList".to_owned()
            })
        );

        let prefix = "import * as k from \"korvid\";\nconst a = k.";
        let scope = ImportScope::from_source(prefix);
        let dot = prefix.len() - 1;
        assert_eq!(
            resolve_receiver(prefix, dot, &scope),
            Some(Receiver::Namespace("korvid".to_owned()))
        );

        let prefix = "import * as k from \"korvid\";\nconst a = k.div().";
        let scope = ImportScope::from_source(prefix);
        let dot = prefix.len() - 1;
        assert_eq!(
            resolve_receiver(prefix, dot, &scope),
            Some(Receiver::Type {
                module: "korvid".to_owned(),
                type_name: "Div".to_owned()
            })
        );
    }

    #[test]
    fn word_ranges_use_utf16_columns() {
        let source = "const face = \"😀\"; div().flex";
        let offset = source.len();
        let (word, range) = match word_at(source, offset) {
            Some(found) => found,
            None => panic!("expected a word"),
        };
        assert_eq!(word, "flex");
        assert_eq!(
            range.start.character,
            source[..source.len() - 4].encode_utf16().count() as u32
        );
    }
}
