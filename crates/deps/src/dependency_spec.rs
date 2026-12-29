//! One `[dependencies]` entry in `korvid.toml` (ADR 026).

use serde::{Deserialize, Deserializer, Serialize};

/// A runtime dependency declaration: an npm range/tag string, or an inline
/// table `{ version = "...", optional = true }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DependencySpec {
    pub version: String,
    pub optional: bool,
}

impl<'de> Deserialize<'de> for DependencySpec {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            Range(String),
            Table(TableSpec),
        }

        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct TableSpec {
            version: String,
            #[serde(default)]
            optional: bool,
        }

        Ok(match Repr::deserialize(deserializer)? {
            Repr::Range(version) => Self {
                version,
                optional: false,
            },
            Repr::Table(table) => Self {
                version: table.version,
                optional: table.optional,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<DependencySpec, serde_json::Error> {
        serde_json::from_str(text)
    }

    #[test]
    fn parses_a_range_string() {
        let spec = match parse(r#""^5.0.0""#) {
            Ok(spec) => spec,
            Err(error) => panic!("string spec should parse: {error}"),
        };
        assert_eq!(
            spec,
            DependencySpec {
                version: "^5.0.0".to_owned(),
                optional: false,
            }
        );
    }

    #[test]
    fn parses_an_inline_table_and_the_optional_flag() {
        let plain = match parse(r#"{"version":"^0.33"}"#) {
            Ok(spec) => spec,
            Err(error) => panic!("table without optional should parse: {error}"),
        };
        assert_eq!(
            plain,
            DependencySpec {
                version: "^0.33".to_owned(),
                optional: false,
            }
        );
        let optional = match parse(r#"{"version":"^0.33","optional":true}"#) {
            Ok(spec) => spec,
            Err(error) => panic!("optional table should parse: {error}"),
        };
        assert_eq!(
            optional,
            DependencySpec {
                version: "^0.33".to_owned(),
                optional: true,
            }
        );
    }

    #[test]
    fn rejects_unknown_inline_table_keys() {
        assert!(parse(r#"{"version":"^1.0.0","optional":true,"extra":true}"#).is_err());
    }

    #[test]
    fn rejects_inline_tables_without_a_version() {
        assert!(parse(r#"{"optional":true}"#).is_err());
        assert!(parse(r#"{}"#).is_err());
    }

    #[test]
    fn serialization_roundtrips() {
        let spec = DependencySpec {
            version: "^0.33".to_owned(),
            optional: true,
        };
        let json = match serde_json::to_string(&spec) {
            Ok(json) => json,
            Err(error) => panic!("serialization failed: {error}"),
        };
        assert_eq!(parse(&json).ok(), Some(spec));
    }
}
