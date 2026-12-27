//! The Rust-owned JS API contract and its TypeScript declaration generator.
//!
//! `types/korvid.d.ts` is generated from [`korvid::CONTRACT`]; never edit the
//! declaration file by hand. Run `just types-fix` (or `cargo run -p contract`)
//! after changing the schema, and `just types` verifies the file is current.

pub mod korvid;

/// A complete JS API contract: the file header and its declared modules.
#[derive(Debug, Clone, Copy)]
pub struct Contract {
    pub header: &'static str,
    pub modules: &'static [Module],
}

/// One `declare module "name" { ... }` block.
#[derive(Debug, Clone, Copy)]
pub struct Module {
    pub name: &'static str,
    pub decls: &'static [Decl],
}

/// A top-level declaration inside a module.
#[derive(Debug, Clone, Copy)]
pub enum Decl {
    Import {
        items: &'static [&'static str],
        from: &'static str,
    },
    TypeAlias {
        name: &'static str,
        generics: &'static str,
        ty: &'static str,
        docs: &'static str,
    },
    StringUnion {
        name: &'static str,
        variants: &'static [&'static str],
        docs: &'static str,
    },
    Interface {
        name: &'static str,
        generics: &'static str,
        extends: &'static [&'static str],
        members: &'static [Member],
        docs: &'static str,
    },
    Function {
        name: &'static str,
        generics: &'static str,
        params: &'static [Param],
        returns: &'static str,
        docs: &'static str,
    },
    Const {
        name: &'static str,
        ty: &'static str,
        docs: &'static str,
    },
}

/// One function or method parameter.
#[derive(Debug, Clone, Copy)]
pub struct Param {
    pub name: &'static str,
    pub ty: &'static str,
    pub rest: bool,
    pub optional: bool,
}

/// One member of an interface.
#[derive(Debug, Clone, Copy)]
pub enum Member {
    Property {
        name: &'static str,
        ty: &'static str,
        optional: bool,
        readonly: bool,
        docs: &'static str,
    },
    Method {
        name: &'static str,
        generics: &'static str,
        params: &'static [Param],
        returns: &'static str,
        docs: &'static str,
    },
}

pub const fn module(name: &'static str, decls: &'static [Decl]) -> Module {
    Module { name, decls }
}

pub const fn import(items: &'static [&'static str], from: &'static str) -> Decl {
    Decl::Import { items, from }
}

pub const fn type_alias(name: &'static str, generics: &'static str, ty: &'static str, docs: &'static str) -> Decl {
    Decl::TypeAlias {
        name,
        generics,
        ty,
        docs,
    }
}

pub const fn string_union(name: &'static str, variants: &'static [&'static str], docs: &'static str) -> Decl {
    Decl::StringUnion { name, variants, docs }
}

pub const fn interface(
    name: &'static str,
    generics: &'static str,
    extends: &'static [&'static str],
    members: &'static [Member],
    docs: &'static str,
) -> Decl {
    Decl::Interface {
        name,
        generics,
        extends,
        members,
        docs,
    }
}

pub const fn function(
    name: &'static str,
    generics: &'static str,
    params: &'static [Param],
    returns: &'static str,
    docs: &'static str,
) -> Decl {
    Decl::Function {
        name,
        generics,
        params,
        returns,
        docs,
    }
}

pub const fn constant(name: &'static str, ty: &'static str, docs: &'static str) -> Decl {
    Decl::Const { name, ty, docs }
}

pub const fn param(name: &'static str, ty: &'static str) -> Param {
    Param {
        name,
        ty,
        rest: false,
        optional: false,
    }
}

pub const fn opt_param(name: &'static str, ty: &'static str) -> Param {
    Param {
        name,
        ty,
        rest: false,
        optional: true,
    }
}

pub const fn rest_param(name: &'static str, ty: &'static str) -> Param {
    Param {
        name,
        ty,
        rest: true,
        optional: false,
    }
}

pub const fn prop(name: &'static str, ty: &'static str, docs: &'static str) -> Member {
    Member::Property {
        name,
        ty,
        optional: false,
        readonly: false,
        docs,
    }
}

pub const fn opt_prop(name: &'static str, ty: &'static str, docs: &'static str) -> Member {
    Member::Property {
        name,
        ty,
        optional: true,
        readonly: false,
        docs,
    }
}

pub const fn ro_prop(name: &'static str, ty: &'static str, docs: &'static str) -> Member {
    Member::Property {
        name,
        ty,
        optional: false,
        readonly: true,
        docs,
    }
}

pub const fn method(
    name: &'static str,
    generics: &'static str,
    params: &'static [Param],
    returns: &'static str,
    docs: &'static str,
) -> Member {
    Member::Method {
        name,
        generics,
        params,
        returns,
        docs,
    }
}

impl Member {
    fn docs(&self) -> &'static str {
        match self {
            Member::Property { docs, .. } | Member::Method { docs, .. } => docs,
        }
    }
}

impl Decl {
    fn docs(&self) -> Option<&'static str> {
        match self {
            Decl::Import { .. } => None,
            Decl::TypeAlias { docs, .. }
            | Decl::StringUnion { docs, .. }
            | Decl::Interface { docs, .. }
            | Decl::Function { docs, .. }
            | Decl::Const { docs, .. } => Some(docs),
        }
    }
}

/// Render a contract as the `types/korvid.d.ts` declaration file.
pub fn generate(contract: &Contract) -> String {
    let mut out = String::new();
    emit_doc(&mut out, "", contract.header);
    for (index, module) in contract.modules.iter().enumerate() {
        if index > 0 || !contract.header.is_empty() {
            out.push('\n');
        }
        out.push_str(&format!("declare module \"{}\" {{\n", module.name));
        for (decl_index, decl) in module.decls.iter().enumerate() {
            if decl_index > 0 {
                out.push('\n');
            }
            emit_decl(&mut out, decl);
        }
        out.push_str("}\n");
    }
    out
}

fn emit_decl(out: &mut String, decl: &Decl) {
    if let Some(docs) = decl.docs() {
        emit_doc(out, "  ", docs);
    }
    match decl {
        Decl::Import { items, from } => {
            out.push_str(&format!("  import {{ {} }} from \"{from}\";\n", items.join(", ")));
        }
        Decl::TypeAlias { name, generics, ty, .. } => {
            out.push_str(&format!("  export type {name}{generics} = {ty};\n"));
        }
        Decl::StringUnion { name, variants, .. } => {
            emit_string_union(out, "  ", name, variants);
        }
        Decl::Interface {
            name,
            generics,
            extends,
            members,
            ..
        } => {
            let extends = if extends.is_empty() {
                String::new()
            } else {
                format!(" extends {}", extends.join(", "))
            };
            if members.is_empty() {
                out.push_str(&format!("  export interface {name}{generics}{extends} {{}}\n"));
                return;
            }
            out.push_str(&format!("  export interface {name}{generics}{extends} {{\n"));
            for (index, member) in members.iter().enumerate() {
                if index > 0 && !member.docs().is_empty() {
                    out.push('\n');
                }
                emit_member(out, member);
            }
            out.push_str("  }\n");
        }
        Decl::Function {
            name,
            generics,
            params,
            returns,
            ..
        } => {
            emit_function(out, "  ", "export function ", name, generics, params, returns);
        }
        Decl::Const { name, ty, .. } => {
            out.push_str(&format!("  export const {name}: {ty};\n"));
        }
    }
}

fn emit_member(out: &mut String, member: &Member) {
    emit_doc(out, "    ", member.docs());
    match member {
        Member::Property {
            name,
            ty,
            optional,
            readonly,
            ..
        } => {
            let readonly = if *readonly { "readonly " } else { "" };
            let optional = if *optional { "?" } else { "" };
            out.push_str(&format!("    {readonly}{name}{optional}: {ty};\n"));
        }
        Member::Method {
            name,
            generics,
            params,
            returns,
            ..
        } => {
            emit_function(out, "    ", "", name, generics, params, returns);
        }
    }
}

fn emit_function(
    out: &mut String,
    indent: &str,
    prefix: &str,
    name: &str,
    generics: &str,
    params: &[Param],
    returns: &str,
) {
    let params_text = params.iter().map(format_param).collect::<Vec<_>>().join(", ");
    let single = format!("{indent}{prefix}{name}{generics}({params_text}): {returns};");
    if params.len() <= 2 && single.chars().count() <= 100 {
        out.push_str(&single);
        out.push('\n');
        return;
    }
    out.push_str(&format!("{indent}{prefix}{name}{generics}(\n"));
    for parameter in params {
        out.push_str(&format!("{indent}  {},\n", format_param(parameter)));
    }
    out.push_str(&format!("{indent}): {returns};\n"));
}

fn format_param(parameter: &Param) -> String {
    let rest = if parameter.rest { "..." } else { "" };
    let optional = if parameter.optional { "?" } else { "" };
    format!("{rest}{}{optional}: {}", parameter.name, parameter.ty)
}

fn emit_string_union(out: &mut String, indent: &str, name: &str, variants: &[&str]) {
    let quoted: Vec<String> = variants.iter().map(|variant| format!("\"{variant}\"")).collect();
    let one_line = format!("{indent}export type {name} = {};", quoted.join(" | "));
    if one_line.chars().count() <= 100 {
        out.push_str(&one_line);
        out.push('\n');
        return;
    }
    out.push_str(&format!("{indent}export type {name} =\n"));
    for (index, variant) in quoted.iter().enumerate() {
        let suffix = if index + 1 == quoted.len() { ";" } else { "" };
        out.push_str(&format!("{indent}  | {variant}{suffix}\n"));
    }
}

fn emit_doc(out: &mut String, indent: &str, docs: &str) {
    if docs.is_empty() {
        return;
    }
    out.push_str(indent);
    out.push_str("/**\n");
    for line in docs.lines() {
        if line.is_empty() {
            out.push_str(indent);
            out.push_str(" *\n");
        } else {
            out.push_str(indent);
            out.push_str(" * ");
            out.push_str(line);
            out.push('\n');
        }
    }
    out.push_str(indent);
    out.push_str(" */\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: Contract = Contract {
        header: "Sample contract.",
        modules: &[module(
            "sample",
            &[
                type_alias("Length", "", "number | \"auto\"", "A length."),
                string_union("Mode", &["on", "off"], ""),
                interface(
                    "Thing",
                    "<T>",
                    &["Base"],
                    &[
                        ro_prop("value", "T", "The value."),
                        method("set", "", &[param("next", "T")], "this", ""),
                    ],
                    "A thing.",
                ),
                function(
                    "make",
                    "<T>",
                    &[param("value", "T"), opt_param("extra", "number")],
                    "Thing<T>",
                    "Create one.",
                ),
                constant("default", "Thing<number>", ""),
                import(&["Base"], "other"),
            ],
        )],
    };

    #[test]
    fn renders_docs_unions_interfaces_functions_and_imports() {
        let text = generate(&SAMPLE);
        assert!(text.starts_with("/**\n * Sample contract.\n */\n"), "{text}");
        assert!(text.contains("declare module \"sample\" {"), "{text}");
        assert!(text.contains("  import { Base } from \"other\";"), "{text}");
        assert!(
            text.contains("  /**\n   * A length.\n   */\n  export type Length = number | \"auto\";"),
            "{text}"
        );
        assert!(text.contains("  export type Mode = \"on\" | \"off\";"), "{text}");
        assert!(text.contains("  export interface Thing<T> extends Base {"), "{text}");
        assert!(text.contains("    readonly value: T;"), "{text}");
        assert!(text.contains("    set(next: T): this;"), "{text}");
        assert!(
            text.contains("  export function make<T>(value: T, extra?: number): Thing<T>;"),
            "{text}"
        );
        assert!(text.contains("  export const default: Thing<number>;"), "{text}");
    }

    const LONG_UNION: Contract = Contract {
        header: "",
        modules: &[module(
            "sample",
            &[string_union(
                "Mode",
                &[
                    "alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel", "india", "juliet",
                ],
                "",
            )],
        )],
    };

    #[test]
    fn long_string_unions_wrap_with_only_the_last_semicolon() {
        let text = generate(&LONG_UNION);
        assert!(text.contains("    | \"alpha\"\n"), "{text}");
        assert!(text.contains("    | \"juliet\";\n"), "{text}");
        assert_eq!(text.matches(';').count(), 1, "{text}");
    }
}
