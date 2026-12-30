//! Node-API 8 bridge (ADR 027, docs/native-packages.md).
//!
//! The exported symbols are defined by the generated surface in
//! `build.rs` plus the implemented entry points in [`bridge`]. The bridge is
//! compiled only with the versioned `napi8` feature ladder.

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

    fn names(source: &str) -> Vec<String> {
        source
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn implemented_symbols_are_a_unique_subset_of_the_exported_surface() {
        let exports = names(include_str!("../../napi_exports.txt"));
        let implemented = names(include_str!("../../napi_implemented.txt"));
        assert_eq!(exports.len(), 145, "the Node-API 8 surface is 145 functions");
        let unique: HashSet<&str> = exports.iter().map(String::as_str).collect();
        assert_eq!(unique.len(), exports.len(), "the export list has no duplicates");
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
    fn bridge_reports_node_api_8_as_the_baseline() {
        assert!(super::supported_version().is_some_and(|version| version >= 8));
    }
}
