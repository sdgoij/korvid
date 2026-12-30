//! Completion and hover index built from the Rust-owned JS API contract
//! (`contract::korvid::CONTRACT`), never by running `tsc`.

use std::collections::HashSet;

use contract::korvid::CONTRACT;
use contract::{Decl, Member, Module, Param};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SymbolKind {
    Function,
    Constant,
    Interface,
    TypeAlias,
    StringUnion,
}

impl SymbolKind {
    pub(crate) fn completion_kind(self) -> lsp_types::CompletionItemKind {
        match self {
            SymbolKind::Function => lsp_types::CompletionItemKind::FUNCTION,
            SymbolKind::Constant => lsp_types::CompletionItemKind::CONSTANT,
            SymbolKind::Interface => lsp_types::CompletionItemKind::INTERFACE,
            SymbolKind::TypeAlias | SymbolKind::StringUnion => lsp_types::CompletionItemKind::TYPE_PARAMETER,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SymbolInfo {
    pub module: &'static str,
    pub name: &'static str,
    pub kind: SymbolKind,
    pub detail: String,
    pub docs: &'static str,
    pub returns: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MemberKind {
    Method,
    Property,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MemberInfo {
    pub name: &'static str,
    pub kind: MemberKind,
    pub detail: String,
    pub docs: &'static str,
    pub returns: Option<&'static str>,
}

impl MemberKind {
    pub(crate) fn completion_kind(self) -> lsp_types::CompletionItemKind {
        match self {
            MemberKind::Method => lsp_types::CompletionItemKind::METHOD,
            MemberKind::Property => lsp_types::CompletionItemKind::FIELD,
        }
    }
}

/// Module names declared by Korvid's contract.
pub(crate) fn modules() -> Vec<&'static str> {
    CONTRACT.modules.iter().map(|module| module.name).collect()
}

fn module(name: &str) -> Option<&'static Module> {
    CONTRACT.modules.iter().find(|module| module.name == name)
}

/// Every exported symbol of a contract module, in declaration order.
pub(crate) fn symbols(module_name: &str) -> Vec<SymbolInfo> {
    let Some(module) = module(module_name) else {
        return Vec::new();
    };
    let mut symbols = Vec::new();
    for decl in module.decls {
        if let Some(symbol) = symbol_from_decl(module.name, decl) {
            symbols.push(symbol);
        }
    }
    symbols
}

/// Look up a symbol by name, following `import { ... } from "..."` inside the
/// contract module definition.
pub(crate) fn lookup_symbol(module_name: &str, name: &str) -> Option<SymbolInfo> {
    lookup_symbol_depth(module_name, name, 0)
}

fn lookup_symbol_depth(module_name: &str, name: &str, depth: u8) -> Option<SymbolInfo> {
    if depth > 8 {
        return None;
    }
    let module = module(module_name)?;
    for decl in module.decls {
        if let Some(symbol) = symbol_from_decl(module.name, decl)
            && symbol.name == name
        {
            return Some(symbol);
        }
    }
    for decl in module.decls {
        if let Decl::Import { items, from } = decl
            && items.contains(&name)
        {
            return lookup_symbol_depth(from, name, depth + 1);
        }
    }
    None
}

fn symbol_from_decl(module: &'static str, decl: &'static Decl) -> Option<SymbolInfo> {
    match decl {
        Decl::Import { .. } => None,
        Decl::TypeAlias {
            name,
            generics,
            ty,
            docs,
        } => Some(SymbolInfo {
            module,
            name,
            kind: SymbolKind::TypeAlias,
            detail: format!("type {name}{generics} = {ty}"),
            docs,
            returns: None,
        }),
        Decl::StringUnion { name, variants, docs } => Some(SymbolInfo {
            module,
            name,
            kind: SymbolKind::StringUnion,
            detail: format!(
                "type {name} = {}",
                variants
                    .iter()
                    .map(|variant| format!("\"{variant}\""))
                    .collect::<Vec<_>>()
                    .join(" | ")
            ),
            docs,
            returns: None,
        }),
        Decl::Interface {
            name,
            generics,
            extends,
            docs,
            ..
        } => {
            let extends = if extends.is_empty() {
                String::new()
            } else {
                format!(" extends {}", extends.join(", "))
            };
            Some(SymbolInfo {
                module,
                name,
                kind: SymbolKind::Interface,
                detail: format!("interface {name}{generics}{extends}"),
                docs,
                returns: None,
            })
        }
        Decl::Function {
            name,
            generics,
            params,
            returns,
            docs,
        } => Some(SymbolInfo {
            module,
            name,
            kind: SymbolKind::Function,
            detail: format!("function {name}{generics}({}): {returns}", params_text(params)),
            docs,
            returns: Some(returns),
        }),
        Decl::Const { name, ty, docs } => Some(SymbolInfo {
            module,
            name,
            kind: SymbolKind::Constant,
            detail: format!("const {name}: {ty}"),
            docs,
            returns: None,
        }),
    }
}

fn params_text(params: &[Param]) -> String {
    params.iter().map(param_text).collect::<Vec<_>>().join(", ")
}

fn param_text(parameter: &Param) -> String {
    let rest = if parameter.rest { "..." } else { "" };
    let optional = if parameter.optional { "?" } else { "" };
    format!("{rest}{}{optional}: {}", parameter.name, parameter.ty)
}

/// All members of an interface, including inherited ones from `extends`.
pub(crate) fn members(module_name: &str, type_name: &str) -> Vec<MemberInfo> {
    let mut out = Vec::new();
    let mut seen_types: HashSet<String> = HashSet::new();
    let mut seen_members: HashSet<&'static str> = HashSet::new();
    collect_members(module_name, type_name, &mut out, &mut seen_types, &mut seen_members, 0);
    out
}

fn collect_members(
    module_name: &str,
    type_name: &str,
    out: &mut Vec<MemberInfo>,
    seen_types: &mut HashSet<String>,
    seen_members: &mut HashSet<&'static str>,
    depth: u8,
) {
    if depth > 16 {
        return;
    }
    let Some((decl_module, members_decl, extends)) = locate_interface(module_name, type_name, 0) else {
        return;
    };
    if !seen_types.insert(type_name.to_owned()) {
        return;
    }
    for base in extends {
        collect_members(decl_module, base, out, seen_types, seen_members, depth + 1);
    }
    for member in members_decl {
        let info = member_info(member);
        if seen_members.insert(info.name) {
            out.push(info);
        }
    }
}

/// The contract module that declares an interface (following imports and a
/// cross-module fallback).
pub(crate) fn type_module(module_name: &str, type_name: &str) -> Option<&'static str> {
    locate_interface(module_name, type_name, 0).map(|(module, _, _)| module)
}

fn locate_interface(
    module_name: &str,
    type_name: &str,
    depth: u8,
) -> Option<(&'static str, &'static [Member], &'static [&'static str])> {
    if depth > 8 {
        return None;
    }
    let module = module(module_name)?;
    for decl in module.decls {
        if let Decl::Interface {
            name, members, extends, ..
        } = decl
            && *name == type_name
        {
            return Some((module.name, *members, *extends));
        }
    }
    for decl in module.decls {
        if let Decl::Import { items, from } = decl
            && items.contains(&type_name)
        {
            return locate_interface(from, type_name, depth + 1);
        }
    }
    if depth == 0 {
        for candidate in CONTRACT.modules {
            if candidate.name == module.name {
                continue;
            }
            for decl in candidate.decls {
                if let Decl::Interface {
                    name, members, extends, ..
                } = decl
                    && *name == type_name
                {
                    return Some((candidate.name, *members, *extends));
                }
            }
        }
    }
    None
}

fn member_info(member: &'static Member) -> MemberInfo {
    match member {
        Member::Property {
            name,
            ty,
            optional,
            readonly,
            docs,
        } => {
            let readonly = if *readonly { "readonly " } else { "" };
            let optional = if *optional { "?" } else { "" };
            MemberInfo {
                name,
                kind: MemberKind::Property,
                detail: format!("{readonly}{name}{optional}: {ty}"),
                docs,
                returns: Some(ty),
            }
        }
        Member::Method {
            name,
            generics,
            params,
            returns,
            docs,
        } => MemberInfo {
            name,
            kind: MemberKind::Method,
            detail: format!("{name}{generics}({}): {returns}", params_text(params)),
            docs,
            returns: Some(returns),
        },
    }
}

/// Look up one member of an interface (including inherited members).
pub(crate) fn lookup_member(module_name: &str, type_name: &str, member_name: &str) -> Option<MemberInfo> {
    members(module_name, type_name)
        .into_iter()
        .find(|member| member.name == member_name)
}

/// The leading type name of a return annotation, e.g. `Div` from `Div<T>`.
pub(crate) fn base_type_name(ty: &str) -> Option<&str> {
    let trimmed = ty.trim().trim_start_matches('?');
    if trimmed.starts_with('(') || trimmed.starts_with('{') || trimmed.starts_with('[') {
        return None;
    }
    let end = trimmed
        .char_indices()
        .find(|(_, character)| !(character.is_ascii_alphanumeric() || *character == '_' || *character == '$'))
        .map(|(index, _)| index)
        .unwrap_or(trimmed.len());
    if end == 0 {
        return None;
    }
    Some(&trimmed[..end])
}

/// Markdown hover text: a TypeScript code fence plus the contract doc comment.
pub(crate) fn markdown(detail: &str, docs: &str) -> String {
    let mut out = format!("```ts\n{detail}\n```");
    let docs = docs.trim();
    if !docs.is_empty() {
        out.push_str("\n\n");
        out.push_str(docs);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_exports_have_signatures_and_docs() {
        let symbols = symbols("korvid");
        let div = match symbols.iter().find(|symbol| symbol.name == "div") {
            Some(symbol) => symbol,
            None => panic!("korvid must export div"),
        };
        assert_eq!(div.kind, SymbolKind::Function);
        assert_eq!(div.detail, "function div(): Div");
        assert!(!div.docs.is_empty());
        assert_eq!(div.returns, Some("Div"));
        assert_eq!(module("korvid/kit").map(|module| module.name), Some("korvid/kit"));
    }

    #[test]
    fn member_lookup_walks_extends_and_local_imports() {
        let members = members("korvid", "Div");
        let names: Vec<&str> = members.iter().map(|member| member.name).collect();
        assert!(names.contains(&"flex"), "{names:?}");
        assert!(names.contains(&"id"), "{names:?}");
        assert!(names.contains(&"child"), "{names:?}");
        assert!(names.contains(&"onClick"), "{names:?}");

        let inherited = match lookup_member("korvid", "Div", "flex") {
            Some(member) => member,
            None => panic!("flex from Style"),
        };
        assert_eq!(inherited.kind, MemberKind::Method);
        assert_eq!(inherited.detail, "flex(): this");

        let imported = match lookup_symbol("korvid/test", "AccessibilityProps") {
            Some(symbol) => symbol,
            None => panic!("imported from korvid"),
        };
        assert_eq!(imported.kind, SymbolKind::Interface);
        assert_eq!(imported.module, "korvid");
    }

    #[test]
    fn base_type_names_and_markdown_formatting() {
        assert_eq!(base_type_name("Div"), Some("Div"));
        assert_eq!(base_type_name("Thing<T>"), Some("Thing"));
        assert_eq!(base_type_name("this"), Some("this"));
        assert_eq!(base_type_name("string | number"), Some("string"));
        assert_eq!(base_type_name("{ x: number }"), None);
        let text = markdown("function px(value: number): Pixels", "Identity helper.");
        assert_eq!(
            text,
            "```ts\nfunction px(value: number): Pixels\n```\n\nIdentity helper."
        );
    }
}
