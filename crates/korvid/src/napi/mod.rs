//! Node-API bridge (ADR 027, docs/native-packages.md, docs/napi-9-10.md).
//!
//! The exported symbols are defined by the generated surface in
//! `build.rs` plus the implemented entry points in [`bridge`]. The bridge is
//! compiled only with the versioned `napi8` feature ladder; `napi9` and
//! `napi10` extend the exported surface and the reported version.

#![allow(unsafe_code)]
#![allow(clippy::missing_safety_doc)]

pub(crate) mod abi;
pub(crate) mod bridge;
pub(crate) mod loader;

pub(crate) use bridge::{destroy_env, load_addon_module, supported_version};

include!(concat!(env!("OUT_DIR"), "/napi_stubs.rs"));

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    const EXPORTS: &str = include_str!("../../napi_exports.txt");
    const IMPLEMENTED: &str = include_str!("../../napi_implemented.txt");

    fn names(source: &str) -> Vec<String> {
        source
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(str::to_owned)
            .collect()
    }

    /// Symbols in the `[napiN]` sections up to and including `active`.
    fn exports_up_to(source: &str, active: u32) -> Vec<String> {
        let mut version = None;
        let mut found = Vec::new();
        for line in source.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(section) = line.strip_prefix('[').and_then(|line| line.strip_suffix(']')) {
                let parsed = section
                    .strip_prefix("napi")
                    .and_then(|version| version.parse::<u32>().ok())
                    .unwrap_or_else(|| panic!("unknown Node-API export section `{line}`"));
                version = Some(parsed);
                continue;
            }
            let section = version.unwrap_or_else(|| panic!("Node-API export `{line}` has no [napiN] section"));
            if section <= active {
                found.push(line.to_owned());
            }
        }
        found
    }

    fn added_at(source: &str, version: u32) -> Vec<String> {
        let previous = exports_up_to(source, version - 1);
        let mut added: Vec<String> = exports_up_to(source, version)
            .into_iter()
            .filter(|name| !previous.contains(name))
            .collect();
        added.sort();
        added
    }

    #[test]
    fn implemented_symbols_are_a_unique_subset_of_the_exported_surface() {
        let active = super::supported_version().unwrap_or(0);
        let exports = exports_up_to(EXPORTS, active);
        let all_exports = exports_up_to(EXPORTS, u32::MAX);
        let implemented = names(IMPLEMENTED);
        let expected = match active {
            8 => 145,
            9 => 149,
            10 => 155,
            _ => 0,
        };
        assert_eq!(
            exports.len(),
            expected,
            "the Node-API {active} surface is {expected} functions"
        );
        let unique: HashSet<&str> = all_exports.iter().map(String::as_str).collect();
        assert_eq!(unique.len(), all_exports.len(), "the export list has no duplicates");
        let active_names: HashSet<&str> = exports.iter().map(String::as_str).collect();
        for name in added_at(EXPORTS, 9) {
            assert_eq!(
                active_names.contains(name.as_str()),
                active >= 9,
                "`{name}` presence matches Node-API {active}"
            );
        }
        for name in added_at(EXPORTS, 10) {
            assert_eq!(
                active_names.contains(name.as_str()),
                active >= 10,
                "`{name}` presence matches Node-API {active}"
            );
        }
        let implemented_unique: HashSet<&str> = implemented.iter().map(String::as_str).collect();
        assert_eq!(
            implemented_unique.len(),
            implemented.len(),
            "the implemented list has no duplicates"
        );
        for name in &implemented {
            assert!(
                unique.contains(name.as_str()),
                "implemented symbol `{name}` is missing from napi_exports.txt"
            );
        }
        assert!(!implemented.is_empty());
    }

    #[test]
    fn version_sections_match_the_node_api_9_and_10_headers() {
        let added9 = added_at(EXPORTS, 9);
        assert_eq!(
            added9,
            [
                "node_api_create_syntax_error",
                "node_api_get_module_file_name",
                "node_api_symbol_for",
                "node_api_throw_syntax_error",
            ]
        );
        let added10 = added_at(EXPORTS, 10);
        assert_eq!(
            added10,
            [
                "node_api_create_buffer_from_arraybuffer",
                "node_api_create_external_string_latin1",
                "node_api_create_external_string_utf16",
                "node_api_create_property_key_latin1",
                "node_api_create_property_key_utf16",
                "node_api_create_property_key_utf8",
            ]
        );
    }

    #[test]
    fn bridge_reports_the_highest_enabled_node_api_version() {
        let expected = if cfg!(feature = "napi10") {
            10
        } else if cfg!(feature = "napi9") {
            9
        } else {
            8
        };
        assert_eq!(super::supported_version(), Some(expected));
    }
}
