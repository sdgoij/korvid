//! Fast Refresh instrumentation for `.jsx` modules (ADR 022).
//!
//! Slag parses and lowers JSX itself; Korvid adds the React Refresh component
//! registrations and refresh-boundary marker to disk-loaded `.jsx` sources.
//! Components are identified by top-level exported PascalCase bindings. The
//! transform is conservative: anything it cannot classify is left untouched
//! and simply falls back to realm reload on change.

fn skip_string(chars: &[char], start: usize, quote: char) -> usize {
    let mut index = start + 1;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 2,
            character if character == quote => return index + 1,
            _ => index += 1,
        }
    }
    chars.len()
}

fn skip_template(chars: &[char], start: usize) -> usize {
    let mut index = start + 1;
    let mut depth = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 2,
            '`' if depth == 0 => return index + 1,
            '$' if chars.get(index + 1) == Some(&'{') => {
                depth += 1;
                index += 2;
            }
            '}' if depth > 0 => {
                depth -= 1;
                index += 1;
            }
            _ => index += 1,
        }
    }
    chars.len()
}

fn tokenize(source: &str) -> Vec<String> {
    let chars: Vec<char> = source.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0;
    let mut previous_allows_regex = true;
    while index < chars.len() {
        let character = chars[index];
        if character.is_whitespace() {
            index += 1;
            continue;
        }
        if character == '/' && chars.get(index + 1) == Some(&'/') {
            index += 2;
            while index < chars.len() && chars[index] != '\n' {
                index += 1;
            }
            continue;
        }
        if character == '/' && chars.get(index + 1) == Some(&'*') {
            index += 2;
            while index + 1 < chars.len() && !(chars[index] == '*' && chars[index + 1] == '/') {
                index += 1;
            }
            index = (index + 2).min(chars.len());
            continue;
        }
        if character == '"' || character == '\'' {
            index = skip_string(&chars, index, character);
            tokens.push("__str__".to_owned());
            previous_allows_regex = false;
            continue;
        }
        if character == '`' {
            index = skip_template(&chars, index);
            tokens.push("__str__".to_owned());
            previous_allows_regex = false;
            continue;
        }
        if character == '/' && previous_allows_regex {
            let mut in_class = false;
            index += 1;
            while index < chars.len() {
                match chars[index] {
                    '\\' => index += 2,
                    '[' => {
                        in_class = true;
                        index += 1;
                    }
                    ']' => {
                        in_class = false;
                        index += 1;
                    }
                    '/' if !in_class => {
                        index += 1;
                        break;
                    }
                    _ => index += 1,
                }
            }
            tokens.push("__regex__".to_owned());
            previous_allows_regex = false;
            continue;
        }
        if character.is_ascii_alphabetic() || character == '_' || character == '$' {
            let start = index;
            index += 1;
            while index < chars.len()
                && (chars[index].is_ascii_alphanumeric() || chars[index] == '_' || chars[index] == '$')
            {
                index += 1;
            }
            let token: String = chars[start..index].iter().collect();
            previous_allows_regex = matches!(
                token.as_str(),
                "return"
                    | "typeof"
                    | "instanceof"
                    | "in"
                    | "of"
                    | "new"
                    | "delete"
                    | "void"
                    | "throw"
                    | "case"
                    | "else"
                    | "do"
                    | "yield"
                    | "await"
            );
            tokens.push(token);
            continue;
        }
        if character.is_ascii_digit() {
            index += 1;
            while index < chars.len() && (chars[index].is_ascii_alphanumeric() || chars[index] == '.') {
                index += 1;
            }
            tokens.push("__num__".to_owned());
            previous_allows_regex = false;
            continue;
        }
        tokens.push(character.to_string());
        previous_allows_regex = matches!(
            character,
            '=' | '(' | ',' | ':' | '[' | '!' | '&' | '|' | '?' | '{' | '}' | ';'
        );
        index += 1;
    }
    tokens
}

fn is_identifier(token: &str) -> bool {
    let mut characters = token.chars();
    match characters.next() {
        Some(first) => {
            (first.is_ascii_alphabetic() || first == '_' || first == '$')
                && characters.all(|character| character.is_ascii_alphanumeric() || character == '_' || character == '$')
        }
        None => false,
    }
}

fn is_component_name(name: &str) -> bool {
    name.chars()
        .next()
        .is_some_and(|character| character.is_ascii_uppercase())
}

pub(crate) fn instrument_source(module_id: &str, source: &str) -> String {
    let tokens = tokenize(source);
    let mut exported: Vec<String> = Vec::new();
    let mut non_component_export = false;
    let mut boundary_possible = true;
    let mut depth = 0usize;
    let mut index = 0;
    while index < tokens.len() {
        let token = tokens[index].as_str();
        if token == "{" {
            depth += 1;
            index += 1;
            continue;
        }
        if token == "}" {
            depth = depth.saturating_sub(1);
            index += 1;
            continue;
        }
        if depth != 0 || token != "export" {
            index += 1;
            continue;
        }
        let next = tokens.get(index + 1).map(String::as_str).unwrap_or("");
        match next {
            "default" => {
                let mut cursor = index + 2;
                if tokens.get(cursor).map(String::as_str) == Some("async") {
                    cursor += 1;
                }
                if matches!(tokens.get(cursor).map(String::as_str), Some("function" | "class")) {
                    cursor += 1;
                    if tokens.get(cursor).map(String::as_str) == Some("*") {
                        cursor += 1;
                    }
                    if let Some(name) = tokens.get(cursor).filter(|name| is_identifier(name)) {
                        exported.push(name.clone());
                    }
                } else {
                    non_component_export = true;
                }
                index += 2;
            }
            "{" => {
                let mut end = index + 2;
                while end < tokens.len() && tokens[end] != "}" {
                    end += 1;
                }
                let reexport = tokens.get(end + 1).map(String::as_str) == Some("from");
                if reexport {
                    boundary_possible = false;
                } else {
                    let mut cursor = index + 2;
                    while cursor < end {
                        let name = tokens[cursor].as_str();
                        if name == "as" {
                            cursor += 2;
                            continue;
                        }
                        if is_identifier(name) && name != "__str__" && name != "__num__" {
                            if name == "default" {
                                non_component_export = true;
                            } else {
                                exported.push(name.to_owned());
                            }
                        }
                        cursor += 1;
                    }
                }
                index = end.saturating_add(1);
            }
            "*" => {
                boundary_possible = false;
                index += 1;
            }
            "function" | "class" => {
                let mut cursor = index + 2;
                if tokens.get(cursor).map(String::as_str) == Some("*") {
                    cursor += 1;
                }
                if let Some(name) = tokens.get(cursor).filter(|name| is_identifier(name)) {
                    exported.push(name.clone());
                }
                index += 2;
            }
            "async" => {
                let mut cursor = index + 2;
                if tokens.get(cursor).map(String::as_str) == Some("function") {
                    cursor += 1;
                    if tokens.get(cursor).map(String::as_str) == Some("*") {
                        cursor += 1;
                    }
                    if let Some(name) = tokens.get(cursor).filter(|name| is_identifier(name)) {
                        exported.push(name.clone());
                    }
                } else {
                    non_component_export = true;
                }
                index += 2;
            }
            "const" | "let" | "var" => {
                if let Some(name) = tokens
                    .get(index + 2)
                    .filter(|name| is_identifier(name) && *name != "__str__" && *name != "__num__")
                {
                    exported.push(name.clone());
                } else {
                    non_component_export = true;
                }
                index += 2;
            }
            _ => index += 1,
        }
    }
    let components: Vec<&String> = exported.iter().filter(|name| is_component_name(name)).collect();
    let all_components =
        boundary_possible && !non_component_export && !components.is_empty() && components.len() == exported.len();
    if components.is_empty() && !all_components {
        return source.to_owned();
    }
    let module_literal = serde_json::to_string(module_id).unwrap_or_else(|_| "\"\"".to_owned());
    let mut out = String::with_capacity(source.len() + 512);
    out.push_str(source);
    if !source.ends_with('\n') {
        out.push('\n');
    }
    out.push_str("// korvid refresh instrumentation\n");
    if !components.is_empty() {
        out.push_str(
            "if (typeof globalThis.__korvid_fast_refresh === \"object\" && globalThis.__korvid_fast_refresh !== null && typeof globalThis.__korvid_fast_refresh.register === \"function\") {\n",
        );
        for name in &components {
            out.push_str("  globalThis.__korvid_fast_refresh.register(");
            out.push_str(name);
            out.push_str(", ");
            out.push_str(&module_literal);
            out.push_str(" + \" ");
            out.push_str(name);
            out.push_str("\");\n");
        }
        out.push_str("}\n");
    }
    if all_components {
        out.push_str(
            "if (typeof globalThis.__korvid_hot_boundary === \"function\") {\n  globalThis.__korvid_hot_boundary(",
        );
        out.push_str(&module_literal);
        out.push_str(");\n}\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn component_modules_register_and_mark_a_boundary() {
        let source = "import React from \"react\";\nexport function App() { return <div />; }\nexport const Panel = () => <text />;\n";
        let output = instrument_source("src/App.jsx", source);
        assert!(
            output.contains("__korvid_fast_refresh.register(App, \"src/App.jsx\" + \" App\")"),
            "{output}"
        );
        assert!(output.contains("register(Panel"), "{output}");
        assert!(output.contains("__korvid_hot_boundary(\"src/App.jsx\")"), "{output}");
    }

    #[test]
    fn mixed_and_reexport_modules_do_not_become_boundaries() {
        let mixed = instrument_source(
            "src/state.jsx",
            "export const App = () => <div />;\nexport const appElement = <App />;\n",
        );
        assert!(mixed.contains("register(App"), "{mixed}");
        assert!(!mixed.contains("__korvid_hot_boundary"), "{mixed}");
        let reexport = instrument_source("src/app.jsx", "export { App } from \"./App.jsx\";\n");
        assert_eq!(reexport, "export { App } from \"./App.jsx\";\n");
        let helper = instrument_source("src/state.js", "export function bump() {}\n");
        assert_eq!(helper, "export function bump() {}\n");
    }
}
