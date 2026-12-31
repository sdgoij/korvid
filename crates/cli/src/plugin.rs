//! Host plugin discovery (ADR 015): a project carries Rust when its root holds
//! a `Cargo.toml`; the plugin crate is the root package or the first
//! `[workspace]` `default-members`/`members` entry, and its `korvid` dependency
//! is mirrored into the generated host crate.

use std::path::{Component, Path, PathBuf};

use toml::Value;

/// The discovered plugin crate a project carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginCrate {
    /// The plugin crate's directory, absolute and normalized.
    pub dir: PathBuf,
    /// The crate directory relative to the project root, `""` at the root.
    pub relative_dir: String,
    /// `[package].name` from the plugin crate's `Cargo.toml`.
    pub package_name: String,
    /// The crate's Rust extern name (`[lib].name`, else the package name with
    /// `-` replaced by `_`).
    pub extern_name: String,
    /// The `korvid` dependency value mirrored into the generated host, as an
    /// inline TOML value (a string or a table).
    pub korvid_dependency: String,
    /// Whether the plugin crate declares `korvid` as an optional dependency
    /// (ADR 024): guarded static registration behind a default feature lets
    /// the dynamic wrapper disable it with `default-features = false`.
    pub korvid_optional: bool,
    /// The optional `korvid-plugin` dependency (ADR 024) enabling a dynamic
    /// dev cdylib, mirrored into the generated dynamic wrapper.
    pub dynamic_dependency: Option<String>,
}

impl PluginCrate {
    /// The Rust path the generated host calls, `<extern_name>::korvid_plugin`.
    pub fn plugin_path(&self) -> String {
        format!("{}::korvid_plugin", self.extern_name)
    }

    /// The dependency line for the generated host's `Cargo.toml`. The host
    /// itself calls `korvid`, so an optional plugin dependency loses its
    /// `optional = true` flag here while keeping its source and features.
    pub fn dependency_line(&self) -> String {
        format!("korvid = {}", without_optional(&self.korvid_dependency))
    }

    /// The highest `napiN` feature the plugin's `korvid` dependency enables
    /// (ADR 027), or `0` when the bridge is off. The generated host mirrors
    /// those features, so its export list must match this version.
    pub fn napi_version(&self) -> u32 {
        for version in [10u32, 9, 8] {
            if dependency_has_feature(&self.korvid_dependency, &format!("napi{version}")).unwrap_or(false) {
                return version;
            }
        }
        0
    }

    /// Whether the plugin's `korvid` dependency enables any `napiN` feature
    /// (ADR 027). The generated host mirrors those features, so a plugin built
    /// without one produces a runner with no Node-API bridge.
    pub fn napi_enabled(&self) -> bool {
        self.napi_version() != 0
    }
}

/// Discover the host plugin crate a project carries, or `None` when the project
/// has no root `Cargo.toml`.
pub fn discover(project_root: &Path) -> Result<Option<PluginCrate>, String> {
    let root = absolute(project_root)?;
    let root_manifest_path = root.join("Cargo.toml");
    let Some(root_value) = read_toml(&root_manifest_path)? else {
        return Ok(None);
    };
    let (crate_dir, relative_dir) = if root_value.get("package").is_some() {
        (root.clone(), String::new())
    } else {
        let workspace = root_value.get("workspace").ok_or_else(|| {
            format!(
                "`{}` has neither [package] nor [workspace]",
                root_manifest_path.display()
            )
        })?;
        let member = workspace
            .get("default-members")
            .or_else(|| workspace.get("members"))
            .and_then(Value::as_array)
            .and_then(|members| members.first())
            .and_then(Value::as_str)
            .ok_or_else(|| {
                format!(
                    "`{}`: a workspace project must name its plugin crate in [workspace] default-members",
                    root_manifest_path.display()
                )
            })?;
        if member.contains(['*', '?', '[', ']']) {
            return Err(format!(
                "`{}`: the plugin crate {member:?} must be a path, not a glob",
                root_manifest_path.display()
            ));
        }
        let relative = member.trim_matches('/').replace('\\', "/");
        if relative.is_empty() || Path::new(&relative).is_absolute() || relative.split('/').any(|part| part == "..") {
            return Err(format!(
                "`{}`: the plugin crate {member:?} must be a project-relative path",
                root_manifest_path.display()
            ));
        }
        (normalize_path(&root.join(&relative)), relative)
    };
    let crate_manifest_path = crate_dir.join("Cargo.toml");
    let Some(crate_value) = read_toml(&crate_manifest_path)? else {
        return Err(format!("plugin crate `{}` has no Cargo.toml", crate_dir.display()));
    };
    let package_name = crate_value
        .get("package")
        .and_then(|package| package.get("name"))
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| format!("`{}`: missing [package].name", crate_manifest_path.display()))?
        .to_owned();
    if !is_valid_cargo_name(&package_name) {
        return Err(format!(
            "`{}`: package.name `{package_name}` is not a valid Cargo package name",
            crate_manifest_path.display()
        ));
    }
    let extern_name = crate_value
        .get("lib")
        .and_then(|lib| lib.get("name"))
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| package_name.replace('-', "_"));
    if !is_valid_cargo_name(&extern_name) {
        return Err(format!(
            "`{}`: lib.name `{extern_name}` is not a valid Rust crate name",
            crate_manifest_path.display()
        ));
    }
    let dependencies = crate_value
        .get("dependencies")
        .and_then(Value::as_table)
        .ok_or_else(|| {
            format!(
                "`{}`: a host plugin crate must depend on `korvid` (its `HostPlugin` trait and `#[korvid::plugin]`)",
                crate_manifest_path.display()
            )
        })?;
    let dependency = dependencies.get("korvid").ok_or_else(|| {
        format!(
            "`{}`: a host plugin crate must depend on `korvid` (its `HostPlugin` trait and `#[korvid::plugin]`)",
            crate_manifest_path.display()
        )
    })?;
    let korvid_dependency = resolve_dependency_named(
        "korvid",
        dependency,
        &crate_dir,
        &root,
        &root_value,
        &crate_manifest_path,
    )?;
    if dependency_has_feature(&korvid_dependency, "dynamic-plugin")? {
        return Err(format!(
            "`{}`: the plugin crate must not enable `korvid`'s `dynamic-plugin` feature (ADR 024: it is CLI-only; depend on `korvid-plugin` and use `export_plugin!` for dynamic dev)",
            crate_manifest_path.display()
        ));
    }
    let korvid_optional = dependency_is_optional(&korvid_dependency)?;
    let dynamic_dependency = match dependencies.get("korvid-plugin") {
        Some(dependency) => Some(resolve_dependency_named(
            "korvid-plugin",
            dependency,
            &crate_dir,
            &root,
            &root_value,
            &crate_manifest_path,
        )?),
        None => None,
    };
    Ok(Some(PluginCrate {
        dir: crate_dir,
        relative_dir,
        package_name,
        extern_name,
        korvid_dependency,
        korvid_optional,
        dynamic_dependency,
    }))
}

fn resolve_dependency_named(
    name: &str,
    dependency: &Value,
    crate_dir: &Path,
    workspace_root: &Path,
    workspace_value: &Value,
    crate_manifest_path: &Path,
) -> Result<String, String> {
    let mut value = dependency.clone();
    let mut base_dir = crate_dir.to_path_buf();
    if let Some(table) = value.as_table_mut() {
        let inherits_workspace = table.get("workspace").and_then(Value::as_bool).unwrap_or(false);
        if inherits_workspace {
            let workspace = workspace_value.get("workspace").ok_or_else(|| {
                format!(
                    "`{}`: `{name}` uses `workspace = true` but the project root Cargo.toml is not a workspace",
                    crate_manifest_path.display()
                )
            })?;
            let base = workspace
                .get("dependencies")
                .and_then(|dependencies| dependencies.get(name))
                .ok_or_else(|| {
                    format!(
                        "`{}`: `{name}` uses `workspace = true` but [workspace.dependencies] has no `{name}` entry",
                        crate_manifest_path.display()
                    )
                })?;
            let mut resolved = match base {
                Value::String(version) => {
                    let mut map = toml::map::Map::new();
                    map.insert("version".to_owned(), Value::String(version.clone()));
                    Value::Table(map)
                }
                Value::Table(table) => Value::Table(table.clone()),
                other => {
                    return Err(format!(
                        "`{}`: [workspace.dependencies].{name} must be a version string or a table, got {other}",
                        crate_manifest_path.display()
                    ));
                }
            };
            if let Value::Table(resolved_table) = &mut resolved {
                if let Some(features) = table.get("features").and_then(Value::as_array) {
                    let entry = resolved_table
                        .entry("features".to_owned())
                        .or_insert_with(|| Value::Array(Vec::new()));
                    if let Value::Array(list) = entry {
                        for feature in features {
                            if let Some(name) = feature.as_str()
                                && !list.iter().any(|existing| existing.as_str() == Some(name))
                            {
                                list.push(Value::String(name.to_owned()));
                            }
                        }
                    }
                }
                for key in ["default-features", "optional"] {
                    if let Some(overridden) = table.get(key) {
                        resolved_table.insert(key.to_owned(), overridden.clone());
                    }
                }
                resolved_table.remove("workspace");
            }
            *table = match resolved {
                Value::Table(map) => map,
                other => return Err(format!("`{name}` dependency resolved to {other}, expected a table")),
            };
            base_dir = workspace_root.to_path_buf();
        }
    }
    if let Some(table) = value.as_table_mut() {
        table.remove("workspace");
        if let Some(path) = table.get_mut("path") {
            let Some(path_text) = path.as_str() else {
                return Err(format!(
                    "`{}`: `{name}` dependency `path` must be a string",
                    crate_manifest_path.display()
                ));
            };
            if path_text.trim().is_empty() {
                return Err(format!(
                    "`{}`: `{name}` dependency `path` must not be empty",
                    crate_manifest_path.display()
                ));
            }
            let resolved = normalize_path(&base_dir.join(path_text));
            let manifest = resolved.join("Cargo.toml");
            let dependency_value = read_toml(&manifest)?.ok_or_else(|| {
                format!(
                    "`{}`: `{name}` path dependency `{}` has no Cargo.toml",
                    crate_manifest_path.display(),
                    resolved.display()
                )
            })?;
            let package = dependency_value
                .get("package")
                .and_then(|package| package.get("name"))
                .and_then(Value::as_str);
            if package != Some(name) {
                return Err(format!(
                    "`{}`: `{name}` path dependency `{}` is package `{}`, expected `{name}`",
                    crate_manifest_path.display(),
                    resolved.display(),
                    package.unwrap_or("<missing>")
                ));
            }
            *path = Value::String(path_string(&resolved));
        }
        for key in ["git", "rev", "branch", "tag", "version"] {
            if let Some(value) = table.get(key) {
                let Some(text) = value.as_str() else {
                    return Err(format!(
                        "`{}`: `{name}` dependency `{key}` must be a string",
                        crate_manifest_path.display()
                    ));
                };
                if text.trim().is_empty() {
                    return Err(format!(
                        "`{}`: `{name}` dependency `{key}` must not be empty",
                        crate_manifest_path.display()
                    ));
                }
            }
        }
    }
    inline_toml(&value)
}

fn mirrored_dependency(inline: &str) -> Result<Option<Value>, String> {
    let text = format!("dependency = {inline}\n");
    let parsed: toml::Table =
        toml::from_str(&text).map_err(|error| format!("invalid mirrored dependency `{inline}`: {error}"))?;
    Ok(parsed.get("dependency").cloned())
}

fn dependency_has_feature(inline: &str, feature: &str) -> Result<bool, String> {
    let Some(dependency) = mirrored_dependency(inline)? else {
        return Ok(false);
    };
    Ok(dependency
        .get("features")
        .and_then(Value::as_array)
        .is_some_and(|features| features.iter().any(|item| item.as_str() == Some(feature))))
}

fn dependency_is_optional(inline: &str) -> Result<bool, String> {
    let Some(dependency) = mirrored_dependency(inline)? else {
        return Ok(false);
    };
    Ok(dependency.get("optional").and_then(Value::as_bool).unwrap_or(false))
}

fn without_optional(inline: &str) -> String {
    match mirrored_dependency(inline) {
        Ok(Some(Value::Table(mut table))) => {
            if table.remove("optional").is_some() {
                match inline_toml(&Value::Table(table)) {
                    Ok(stripped) => stripped,
                    Err(_) => inline.to_owned(),
                }
            } else {
                inline.to_owned()
            }
        }
        _ => inline.to_owned(),
    }
}

fn read_toml(path: &Path) -> Result<Option<Value>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => toml::from_str(&text)
            .map(Some)
            .map_err(|error| format!("`{}`: {error}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("cannot read `{}`: {error}", path.display())),
    }
}

fn is_valid_cargo_name(name: &str) -> bool {
    let mut characters = name.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && characters.all(|character| character.is_ascii_alphanumeric() || character == '_' || character == '-')
}

pub(crate) fn absolute(path: &Path) -> Result<PathBuf, String> {
    if path.is_absolute() {
        return Ok(normalize_path(path));
    }
    let cwd = std::env::current_dir().map_err(|error| format!("cannot determine the current directory: {error}"))?;
    Ok(normalize_path(&cwd.join(path)))
}

/// Remove `.` and `..` components lexically (the path may not exist yet, so
/// `canonicalize` cannot be used for the generated target directory).
pub(crate) fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub(crate) fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

pub(crate) fn toml_literal(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for character in value.chars() {
        match character {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn inline_toml(value: &Value) -> Result<String, String> {
    match value {
        Value::String(text) => Ok(toml_literal(text)),
        Value::Integer(number) => Ok(number.to_string()),
        Value::Float(number) => Ok(number.to_string()),
        Value::Boolean(flag) => Ok(flag.to_string()),
        Value::Array(items) => {
            let parts = items.iter().map(inline_toml).collect::<Result<Vec<_>, _>>()?;
            Ok(format!("[{}]", parts.join(", ")))
        }
        Value::Table(table) => {
            let mut keys: Vec<&String> = table.keys().collect();
            keys.sort();
            let mut parts = Vec::with_capacity(keys.len());
            for key in keys {
                let Some(entry) = table.get(key) else {
                    continue;
                };
                let key = if key
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || character == '_' || character == '-')
                    && !key.is_empty()
                {
                    key.clone()
                } else {
                    toml_literal(key)
                };
                parts.push(format!("{key} = {}", inline_toml(entry)?));
            }
            Ok(format!("{{ {} }}", parts.join(", ")))
        }
        Value::Datetime(_) => Err("a `korvid` dependency value cannot be a datetime".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, content: &str) {
        if let Some(parent) = path.parent()
            && let Err(error) = std::fs::create_dir_all(parent)
        {
            panic!("create {}: {error}", parent.display());
        }
        if let Err(error) = std::fs::write(path, content) {
            panic!("write {}: {error}", path.display());
        }
    }

    fn seed_korvid(root: &Path) {
        write(
            &root.join("korvid").join("Cargo.toml"),
            "[package]\nname = \"korvid\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        );
    }

    fn parse_dependency(value: &str) -> Value {
        let text = format!("dependency = {value}\n");
        let mut parsed: toml::Table = match toml::from_str(&text) {
            Ok(parsed) => parsed,
            Err(error) => panic!("invalid inline dependency `{value}`: {error}"),
        };
        match parsed.remove("dependency") {
            Some(value) => value,
            None => panic!("dependency key disappeared"),
        }
    }

    #[test]
    fn discovers_a_root_package_plugin_and_mirrors_its_dependency() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        seed_korvid(root);
        write(
            &root.join("Cargo.toml"),
            "[package]\nname = \"demo-plugin\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\nkorvid = { path = \"korvid\" }\n",
        );
        let plugin = discover(root)?.ok_or("expected a plugin")?;
        assert_eq!(plugin.dir, absolute(root)?);
        assert_eq!(plugin.relative_dir, "");
        assert_eq!(plugin.package_name, "demo-plugin");
        assert_eq!(plugin.extern_name, "demo_plugin");
        assert_eq!(plugin.plugin_path(), "demo_plugin::korvid_plugin");
        assert_eq!(
            plugin.korvid_dependency,
            format!(
                "{{ path = {} }}",
                toml_literal(&path_string(&normalize_path(&root.join("korvid"))))
            )
        );
        assert!(
            plugin.dependency_line().starts_with("korvid = { path = "),
            "{}",
            plugin.dependency_line()
        );
        Ok(())
    }

    #[test]
    fn napi_version_selects_the_highest_enabled_feature() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        seed_korvid(root);
        write(
            &root.join("Cargo.toml"),
            "[package]\nname = \"demo-plugin\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\nkorvid = { path = \"korvid\", features = [\"napi8\", \"napi10\"] }\n",
        );
        let plugin = discover(root)?.ok_or("expected a plugin")?;
        assert_eq!(plugin.napi_version(), 10);
        assert!(plugin.napi_enabled());
        write(
            &root.join("Cargo.toml"),
            "[package]\nname = \"demo-plugin\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\nkorvid = { path = \"korvid\" }\n",
        );
        let plugin = discover(root)?.ok_or("expected a plugin")?;
        assert_eq!(plugin.napi_version(), 0);
        assert!(!plugin.napi_enabled());
        Ok(())
    }

    #[test]
    fn virtual_workspace_uses_default_members_and_inherits_korvid() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        seed_korvid(root);
        write(
            &root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"other\", \"rust\"]\ndefault-members = [\"rust\"]\n\n[workspace.dependencies]\nkorvid = { path = \"korvid\" }\n",
        );
        write(
            &root.join("rust").join("Cargo.toml"),
            "[package]\nname = \"demo-host\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[lib]\nname = \"demo_lib\"\n\n[dependencies]\nkorvid = { workspace = true, features = [\"extra\"] }\n",
        );
        let plugin = discover(root)?.ok_or("expected a plugin")?;
        assert_eq!(plugin.relative_dir, "rust");
        assert_eq!(plugin.package_name, "demo-host");
        assert_eq!(plugin.extern_name, "demo_lib");
        let dependency = parse_dependency(&plugin.korvid_dependency);
        let table = match dependency {
            Value::Table(table) => table,
            other => panic!("expected a table, got {other}"),
        };
        assert!(!table.contains_key("workspace"));
        let expected_path = path_string(&normalize_path(&root.join("korvid")));
        assert_eq!(table.get("path").and_then(Value::as_str), Some(expected_path.as_str()));
        let features = table.get("features").and_then(Value::as_array);
        assert_eq!(features.map(|list| list.len()), Some(1));
        Ok(())
    }

    #[test]
    fn reports_missing_korvid_dependency_and_broken_workspace_entries() {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        let root = dir.path();
        write(
            &root.join("Cargo.toml"),
            "[package]\nname = \"demo-plugin\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        );
        let error = match discover(root) {
            Ok(_) => panic!("a plugin without a korvid dependency must fail"),
            Err(error) => error,
        };
        assert!(error.contains("must depend on `korvid`"), "{error}");

        write(&root.join("Cargo.toml"), "[workspace]\nmembers = [\"crates/*\"]\n");
        let error = match discover(root) {
            Ok(_) => panic!("a glob member must fail"),
            Err(error) => error,
        };
        assert!(error.contains("must be a path, not a glob"), "{error}");

        write(&root.join("Cargo.toml"), "[workspace]\n");
        let error = match discover(root) {
            Ok(_) => panic!("a workspace without members must fail"),
            Err(error) => error,
        };
        assert!(error.contains("default-members"), "{error}");
    }

    #[test]
    fn validates_the_plugin_crate_manifest_and_korvid_path() {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        let root = dir.path();
        write(
            &root.join("Cargo.toml"),
            "[package]\nname = \"demo-plugin\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\nkorvid = { path = \"missing\" }\n",
        );
        let error = match discover(root) {
            Ok(_) => panic!("a missing korvid path must fail"),
            Err(error) => error,
        };
        assert!(error.contains("has no Cargo.toml"), "{error}");

        write(
            &root.join("missing").join("Cargo.toml"),
            "[package]\nname = \"not-korvid\"\nversion = \"0.1.0\"\n",
        );
        let error = match discover(root) {
            Ok(_) => panic!("a mismatched korvid package must fail"),
            Err(error) => error,
        };
        assert!(error.contains("expected `korvid`"), "{error}");

        seed_korvid(root);
        write(
            &root.join("Cargo.toml"),
            "[package]\nname = \"demo-plugin\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\nkorvid = { workspace = true }\n",
        );
        let error = match discover(root) {
            Ok(_) => panic!("workspace = true outside a workspace must fail"),
            Err(error) => error,
        };
        assert!(error.contains("not a workspace"), "{error}");
    }

    #[test]
    fn discovers_the_optional_dynamic_dependency() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        seed_korvid(root);
        write(
            &root.join("korvid-plugin").join("Cargo.toml"),
            "[package]\nname = \"korvid-plugin\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        );
        write(
            &root.join("Cargo.toml"),
            "[package]\nname = \"demo-plugin\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\nkorvid = { path = \"korvid\" }\nkorvid-plugin = { path = \"korvid-plugin\" }\n",
        );
        let plugin = discover(root)?.ok_or("expected a plugin")?;
        let dynamic = plugin.dynamic_dependency.ok_or("expected a dynamic dependency")?;
        assert_eq!(
            dynamic,
            format!(
                "{{ path = {} }}",
                toml_literal(&path_string(&normalize_path(&root.join("korvid-plugin"))))
            )
        );
        Ok(())
    }

    #[test]
    fn rejects_enabling_the_dev_only_dynamic_loader_feature() {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        let root = dir.path();
        seed_korvid(root);
        write(
            &root.join("Cargo.toml"),
            "[package]\nname = \"demo-plugin\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\nkorvid = { path = \"korvid\", features = [\"dynamic-plugin\"] }\n",
        );
        let error = match discover(root) {
            Ok(_) => panic!("a plugin enabling the dynamic loader feature must fail"),
            Err(error) => error,
        };
        assert!(error.contains("dynamic-plugin"), "{error}");
        assert!(error.contains("korvid-plugin"), "{error}");
    }

    #[test]
    fn optional_korvid_dependency_is_reported_and_stripped_for_the_host() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        seed_korvid(root);
        write(
            &root.join("Cargo.toml"),
            "[package]\nname = \"demo-plugin\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[features]\ndefault = [\"static-host\"]\nstatic-host = [\"dep:korvid\"]\n\n[dependencies]\nkorvid = { path = \"korvid\", optional = true }\n",
        );
        let plugin = discover(root)?.ok_or("expected a plugin")?;
        assert!(plugin.korvid_optional, "optional korvid must be reported");
        assert!(
            plugin.korvid_dependency.contains("optional = true"),
            "{}",
            plugin.korvid_dependency
        );
        let line = plugin.dependency_line();
        assert!(line.starts_with("korvid = { path = "), "{line}");
        assert!(!line.contains("optional"), "{line}");
        Ok(())
    }

    #[test]
    fn a_project_without_cargo_toml_has_no_plugin() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        assert_eq!(discover(dir.path())?, None);
        Ok(())
    }
}
