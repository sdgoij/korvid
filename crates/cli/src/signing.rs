//! Platform code signing for built executables (ADR 028).
//!
//! Signing happens after `[runner][payload][footer]` is written because
//! appending the snapshot invalidates any existing macOS signature. Credentials
//! and identities come from the environment or non-secret CLI flags; the
//! manifest never carries keys, certificates or passwords.

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use thiserror::Error;

pub const ENV_MACOS_IDENTITY: &str = "KORVID_MACOS_SIGN_IDENTITY";
pub const ENV_MACOS_ENTITLEMENTS: &str = "KORVID_MACOS_ENTITLEMENTS";
pub const ENV_MACOS_CODESIGN: &str = "KORVID_MACOS_CODESIGN";
pub const ENV_WINDOWS_CERTIFICATE: &str = "KORVID_WINDOWS_SIGN_CERTIFICATE";
pub const ENV_WINDOWS_PASSWORD: &str = "KORVID_WINDOWS_SIGN_PASSWORD";
pub const ENV_WINDOWS_TIMESTAMP_URL: &str = "KORVID_WINDOWS_SIGN_TIMESTAMP_URL";
pub const ENV_WINDOWS_SIGNTOOL: &str = "KORVID_WINDOWS_SIGNTOOL";

const DEFAULT_WINDOWS_TIMESTAMP_URL: &str = "http://timestamp.digicert.com";

const DEFAULT_ENTITLEMENTS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>com.apple.security.cs.allow-jit</key>
  <true/>
  <key>com.apple.security.cs.allow-unsigned-executable-memory</key>
  <true/>
  <key>com.apple.security.cs.disable-library-validation</key>
  <true/>
</dict>
</plist>
"#;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// The platform a target triple belongs to (signing only runs on the host
/// platform; cross-target outputs cannot use the host's signing tools).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Windows,
    Macos,
    Linux,
    Other,
}

impl Platform {
    pub fn of(target: &str) -> Self {
        if target.contains("windows") {
            Self::Windows
        } else if target.contains("apple") || target.contains("darwin") {
            Self::Macos
        } else if target.contains("linux") {
            Self::Linux
        } else {
            Self::Other
        }
    }

    pub fn host() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::Macos
        } else if cfg!(target_os = "linux") {
            Self::Linux
        } else {
            Self::Other
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Macos => "macos",
            Self::Linux => "linux",
            Self::Other => "other",
        }
    }
}

/// Signing configuration from flags and environment. `Debug` redacts the
/// Windows certificate password.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct SigningConfig {
    /// macOS signing identity; `-` is ad-hoc and `none`/`off` skips signing.
    /// When unset on a macOS host, the default is ad-hoc signing.
    pub macos_identity: Option<String>,
    pub macos_entitlements: Option<PathBuf>,
    /// Windows Authenticode certificate (`.pfx`). Signing is opt-in; an unset
    /// certificate leaves a Windows build unsigned.
    pub windows_certificate: Option<PathBuf>,
    pub windows_password: Option<String>,
    pub windows_timestamp_url: Option<String>,
    /// Tool overrides for tests or custom SDK paths.
    pub macos_codesign: Option<PathBuf>,
    pub windows_signtool: Option<PathBuf>,
}

impl fmt::Debug for SigningConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SigningConfig")
            .field("macos_identity", &self.macos_identity)
            .field("macos_entitlements", &self.macos_entitlements)
            .field("windows_certificate", &self.windows_certificate)
            .field(
                "windows_password",
                &self.windows_password.as_ref().map(|_| "<redacted>"),
            )
            .field("windows_timestamp_url", &self.windows_timestamp_url)
            .field("macos_codesign", &self.macos_codesign)
            .field("windows_signtool", &self.windows_signtool)
            .finish()
    }
}

impl SigningConfig {
    /// Read signing configuration from the documented environment variables.
    pub fn from_env() -> Self {
        Self {
            macos_identity: env_value(ENV_MACOS_IDENTITY),
            macos_entitlements: env_value(ENV_MACOS_ENTITLEMENTS).map(PathBuf::from),
            windows_certificate: env_value(ENV_WINDOWS_CERTIFICATE).map(PathBuf::from),
            windows_password: std::env::var(ENV_WINDOWS_PASSWORD)
                .ok()
                .filter(|value| !value.is_empty()),
            windows_timestamp_url: env_value(ENV_WINDOWS_TIMESTAMP_URL),
            macos_codesign: env_value(ENV_MACOS_CODESIGN).map(PathBuf::from),
            windows_signtool: env_value(ENV_WINDOWS_SIGNTOOL).map(PathBuf::from),
        }
    }

    /// Resolve relative path fields against `root` (the project directory).
    pub fn resolve_paths(mut self, root: &Path) -> Self {
        self.macos_entitlements = resolve_path(root, self.macos_entitlements);
        self.windows_certificate = resolve_path(root, self.windows_certificate);
        self.macos_codesign = resolve_path(root, self.macos_codesign);
        self.windows_signtool = resolve_path(root, self.windows_signtool);
        self
    }
}

fn env_value(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.trim().is_empty())
}

fn resolve_path(root: &Path, path: Option<PathBuf>) -> Option<PathBuf> {
    path.map(|path| if path.is_absolute() { path } else { root.join(path) })
}

/// A file written for the signing tool and removed afterwards (the generated
/// macOS entitlements plist).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SigningArtifact {
    pub path: PathBuf,
    pub bytes: Vec<u8>,
}

/// A prepared signing invocation. Keeping planning separate from execution
/// makes the platform argument construction testable without certificates or
/// signing tools.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SigningPlan {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub description: String,
    pub artifacts: Vec<SigningArtifact>,
}

#[derive(Debug, Error)]
pub enum SignError {
    #[error("macOS entitlements file `{path}` does not exist")]
    MissingEntitlements { path: PathBuf },
    #[error("Windows signing certificate `{path}` does not exist")]
    MissingCertificate { path: PathBuf },
    #[error("invalid Windows timestamp URL `{url}`; expected an http:// or https:// URL")]
    InvalidTimestampUrl { url: String },
    #[error(
        "cannot sign `{target}` output from a `{host}` host; run signing on a `{platform}` host or remove the explicit signing configuration"
    )]
    CrossTargetSigning {
        target: String,
        host: String,
        platform: String,
    },
    #[error("cannot write signing file `{path}`: {source}")]
    ArtifactWrite {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot read `{path}`: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot write `{path}`: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot prepare `{path}` for macOS signing: {message}")]
    Prepare { path: PathBuf, message: String },
    #[error("cannot run signing tool `{program}`: {source}")]
    Spawn {
        program: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("`{program}` failed signing `{target}` ({status}): {stderr}")]
    Failed {
        program: PathBuf,
        target: PathBuf,
        status: String,
        stderr: String,
    },
}

/// Plan signing for `path` on the current host's platform.
pub fn plan_signing(path: &Path, target: &str, config: &SigningConfig) -> Result<Option<SigningPlan>, SignError> {
    plan_signing_for_host(path, target, config, Platform::host())
}

pub(crate) fn plan_signing_for_host(
    path: &Path,
    target: &str,
    config: &SigningConfig,
    host: Platform,
) -> Result<Option<SigningPlan>, SignError> {
    let platform = Platform::of(target);
    match platform {
        Platform::Macos => {
            let identity = config.macos_identity.as_deref().map(str::trim);
            if identity.is_some_and(|value| value.eq_ignore_ascii_case("none") || value.eq_ignore_ascii_case("off")) {
                return Ok(None);
            }
            if host != Platform::Macos {
                if config.macos_identity.is_some() {
                    return Err(SignError::CrossTargetSigning {
                        target: target.to_owned(),
                        host: host.name().to_owned(),
                        platform: platform.name().to_owned(),
                    });
                }
                return Ok(None);
            }
            plan_macos(path, config, identity.filter(|value| !value.is_empty()).unwrap_or("-"))
        }
        Platform::Windows => {
            if host != Platform::Windows {
                if config.windows_certificate.is_some() {
                    return Err(SignError::CrossTargetSigning {
                        target: target.to_owned(),
                        host: host.name().to_owned(),
                        platform: platform.name().to_owned(),
                    });
                }
                return Ok(None);
            }
            plan_windows(path, config)
        }
        Platform::Linux | Platform::Other => Ok(None),
    }
}

fn plan_macos(path: &Path, config: &SigningConfig, identity: &str) -> Result<Option<SigningPlan>, SignError> {
    let mut args: Vec<OsString> = vec!["--force".into(), "--sign".into(), identity.into()];
    args.push("--options".into());
    args.push("runtime".into());
    let mut artifacts = Vec::new();
    let entitlements = if let Some(path) = &config.macos_entitlements {
        if !path.is_file() {
            return Err(SignError::MissingEntitlements { path: path.clone() });
        }
        path.clone()
    } else {
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("korvid-entitlements-{}-{counter}.plist", std::process::id()));
        artifacts.push(SigningArtifact {
            path: path.clone(),
            bytes: DEFAULT_ENTITLEMENTS.as_bytes().to_vec(),
        });
        path
    };
    args.push("--entitlements".into());
    args.push(entitlements.into_os_string());
    if identity != "-" {
        args.push("--timestamp".into());
    }
    args.push(path.as_os_str().to_owned());
    let description = if identity == "-" {
        "ad-hoc (macOS)".to_owned()
    } else {
        format!("macOS identity `{identity}`")
    };
    Ok(Some(SigningPlan {
        program: config
            .macos_codesign
            .clone()
            .unwrap_or_else(|| PathBuf::from("codesign")),
        args,
        description,
        artifacts,
    }))
}

fn plan_windows(path: &Path, config: &SigningConfig) -> Result<Option<SigningPlan>, SignError> {
    let Some(certificate) = &config.windows_certificate else {
        return Ok(None);
    };
    if !certificate.is_file() {
        return Err(SignError::MissingCertificate {
            path: certificate.clone(),
        });
    }
    let timestamp_url = config
        .windows_timestamp_url
        .clone()
        .unwrap_or_else(|| DEFAULT_WINDOWS_TIMESTAMP_URL.to_owned());
    if !(timestamp_url.starts_with("http://") || timestamp_url.starts_with("https://")) {
        return Err(SignError::InvalidTimestampUrl { url: timestamp_url });
    }
    let mut args: Vec<OsString> = vec![
        "sign".into(),
        "/fd".into(),
        "SHA256".into(),
        "/f".into(),
        certificate.as_os_str().to_owned(),
    ];
    if let Some(password) = &config.windows_password {
        args.push("/p".into());
        args.push(password.into());
    }
    args.extend([
        "/tr".into(),
        timestamp_url.into(),
        "/td".into(),
        "SHA256".into(),
        path.as_os_str().to_owned(),
    ]);
    Ok(Some(SigningPlan {
        program: config
            .windows_signtool
            .clone()
            .unwrap_or_else(|| PathBuf::from("signtool")),
        args,
        description: format!("Windows certificate `{}`", certificate.display()),
        artifacts: Vec::new(),
    }))
}

/// Fold the appended payload into `__LINKEDIT` and remove any old linker
/// signature before codesigning a macOS output. macOS `codesign` strict
/// validation rejects trailing bytes outside the Mach-O segments.
pub(crate) fn prepare_macos_output(path: &Path, appended_len: usize) -> Result<(), SignError> {
    let bytes = std::fs::read(path).map_err(|source| SignError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    let prepared = crate::macho::embed_appended_payload(bytes, appended_len).map_err(|error| SignError::Prepare {
        path: path.to_path_buf(),
        message: error.to_string(),
    })?;
    std::fs::write(path, &prepared).map_err(|source| SignError::Write {
        path: path.to_path_buf(),
        source,
    })
}

/// Execute a planned signing invocation, writing and cleaning up temporary
/// files such as the macOS entitlements plist.
pub fn execute(plan: &SigningPlan, target: &Path) -> Result<(), SignError> {
    for artifact in &plan.artifacts {
        if let Some(parent) = artifact.path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| SignError::ArtifactWrite {
                path: artifact.path.clone(),
                source,
            })?;
        }
        std::fs::write(&artifact.path, &artifact.bytes).map_err(|source| SignError::ArtifactWrite {
            path: artifact.path.clone(),
            source,
        })?;
    }
    let output = Command::new(&plan.program).args(&plan.args).output();
    for artifact in &plan.artifacts {
        let _ = std::fs::remove_file(&artifact.path);
    }
    let output = output.map_err(|source| SignError::Spawn {
        program: plan.program.clone(),
        source,
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(SignError::Failed {
            program: plan.program.clone(),
            target: target.to_path_buf(),
            status: output.status.to_string(),
            stderr,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args_text(plan: &SigningPlan) -> Vec<String> {
        plan.args
            .iter()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn macos_defaults_to_ad_hoc_signing_with_hardened_runtime_entitlements() -> Result<(), String> {
        let config = SigningConfig {
            macos_codesign: Some(PathBuf::from("/usr/bin/codesign")),
            ..SigningConfig::default()
        };
        let plan = plan_signing_for_host(Path::new("/tmp/demo"), "aarch64-apple-darwin", &config, Platform::Macos)
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "macOS signing should produce a plan".to_owned())?;
        assert_eq!(plan.program, PathBuf::from("/usr/bin/codesign"));
        assert_eq!(plan.description, "ad-hoc (macOS)");
        let args = args_text(&plan);
        assert_eq!(args[0..4], ["--force", "--sign", "-", "--options"]);
        assert_eq!(args[4], "runtime");
        assert!(args.contains(&"--entitlements".to_owned()), "{args:?}");
        assert!(!args.contains(&"--timestamp".to_owned()), "{args:?}");
        assert_eq!(args.last().map(String::as_str), Some("/tmp/demo"));
        assert_eq!(plan.artifacts.len(), 1);
        let contents = String::from_utf8_lossy(&plan.artifacts[0].bytes);
        assert!(contents.contains("com.apple.security.cs.allow-jit"), "{contents}");
        assert!(
            contents.contains("com.apple.security.cs.disable-library-validation"),
            "{contents}"
        );
        Ok(())
    }

    #[test]
    fn macos_identity_and_entitlements_override_the_defaults() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let entitlements = dir.path().join("custom.plist");
        std::fs::write(&entitlements, b"<plist/>").map_err(|error| error.to_string())?;
        let config = SigningConfig {
            macos_identity: Some("Developer ID Application: Korvid".to_owned()),
            macos_entitlements: Some(entitlements.clone()),
            macos_codesign: Some(PathBuf::from("codesign")),
            ..SigningConfig::default()
        };
        let plan = plan_signing_for_host(Path::new("/tmp/demo"), "x86_64-apple-darwin", &config, Platform::Macos)
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "macOS signing should produce a plan".to_owned())?;
        let args = args_text(&plan);
        assert!(args.contains(&"--timestamp".to_owned()), "{args:?}");
        assert!(plan.artifacts.is_empty());
        assert!(
            args.iter().any(|arg| arg == &entitlements.to_string_lossy()),
            "{args:?}"
        );

        let skipped = SigningConfig {
            macos_identity: Some("none".to_owned()),
            ..SigningConfig::default()
        };
        assert!(
            plan_signing_for_host(Path::new("/tmp/demo"), "x86_64-apple-darwin", &skipped, Platform::Macos)
                .map_err(|error| error.to_string())?
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn windows_signing_is_opt_in_and_builds_signtool_arguments() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let certificate = dir.path().join("demo.pfx");
        std::fs::write(&certificate, b"fake").map_err(|error| error.to_string())?;
        let unsigned = SigningConfig::default();
        assert!(
            plan_signing_for_host(
                Path::new("C:/out/demo.exe"),
                "x86_64-pc-windows-msvc",
                &unsigned,
                Platform::Windows
            )
            .map_err(|error| error.to_string())?
            .is_none()
        );
        let config = SigningConfig {
            windows_certificate: Some(certificate.clone()),
            windows_password: Some("secret".to_owned()),
            windows_timestamp_url: Some("https://timestamp.example.test".to_owned()),
            windows_signtool: Some(PathBuf::from("signtool.exe")),
            ..SigningConfig::default()
        };
        let plan = plan_signing_for_host(
            Path::new("C:/out/demo.exe"),
            "x86_64-pc-windows-msvc",
            &config,
            Platform::Windows,
        )
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "Windows signing should produce a plan".to_owned())?;
        let args = args_text(&plan);
        assert_eq!(args[0], "sign");
        assert!(args.windows(2).any(|pair| pair == ["/fd", "SHA256"]), "{args:?}");
        assert!(args.contains(&certificate.to_string_lossy().into_owned()), "{args:?}");
        assert!(args.windows(2).any(|pair| pair == ["/p", "secret"]), "{args:?}");
        assert!(
            args.windows(2)
                .any(|pair| pair == ["/tr", "https://timestamp.example.test"]),
            "{args:?}"
        );
        assert!(args.windows(2).any(|pair| pair == ["/td", "SHA256"]), "{args:?}");
        assert_eq!(args.last().map(String::as_str), Some("C:/out/demo.exe"));
        assert!(!format!("{config:?}").contains("secret"), "{config:?}");
        Ok(())
    }

    #[test]
    fn cross_target_and_invalid_signing_configuration_is_rejected() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let certificate = dir.path().join("demo.pfx");
        std::fs::write(&certificate, b"fake").map_err(|error| error.to_string())?;
        let explicit = SigningConfig {
            macos_identity: Some("Developer ID".to_owned()),
            windows_certificate: Some(certificate.clone()),
            windows_timestamp_url: Some("ftp://wrong".to_owned()),
            ..SigningConfig::default()
        };
        let error = match plan_signing_for_host(
            Path::new("/tmp/demo"),
            "aarch64-apple-darwin",
            &explicit,
            Platform::Linux,
        ) {
            Ok(_) => panic!("explicit macOS signing on a non-macOS host must fail"),
            Err(error) => error,
        };
        assert!(matches!(error, SignError::CrossTargetSigning { .. }), "{error}");

        let error = match plan_signing_for_host(
            Path::new("C:/out/demo.exe"),
            "x86_64-pc-windows-msvc",
            &explicit,
            Platform::Windows,
        ) {
            Ok(_) => panic!("an invalid timestamp URL must fail"),
            Err(error) => error,
        };
        assert!(matches!(error, SignError::InvalidTimestampUrl { .. }), "{error}");

        let missing = SigningConfig {
            macos_identity: Some("Developer ID".to_owned()),
            macos_entitlements: Some(dir.path().join("missing.plist")),
            ..SigningConfig::default()
        };
        let error = match plan_signing_for_host(
            Path::new("/tmp/demo"),
            "aarch64-apple-darwin",
            &missing,
            Platform::Macos,
        ) {
            Ok(_) => panic!("missing entitlements must fail"),
            Err(error) => error,
        };
        assert!(matches!(error, SignError::MissingEntitlements { .. }), "{error}");
        Ok(())
    }

    #[test]
    fn macos_output_preparation_rejects_missing_and_non_macho_files() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let missing = dir.path().join("missing");
        let error = match prepare_macos_output(&missing, 4) {
            Ok(()) => panic!("a missing output must fail"),
            Err(error) => error,
        };
        assert!(matches!(error, SignError::Read { .. }), "{error}");
        let bad = dir.path().join("bad");
        std::fs::write(&bad, b"not a mach-o").map_err(|error| error.to_string())?;
        let error = match prepare_macos_output(&bad, 4) {
            Ok(()) => panic!("a non-Mach-O output must fail"),
            Err(error) => error,
        };
        assert!(matches!(error, SignError::Prepare { .. }), "{error}");
        assert!(error.to_string().contains("cannot prepare"), "{error}");
        Ok(())
    }

    #[test]
    fn linux_and_cross_target_defaults_are_unsigned() -> Result<(), String> {
        assert!(
            plan_signing_for_host(
                Path::new("/tmp/demo"),
                "x86_64-unknown-linux-gnu",
                &SigningConfig::default(),
                Platform::Linux,
            )
            .map_err(|error| error.to_string())?
            .is_none()
        );
        assert!(
            plan_signing_for_host(
                Path::new("/tmp/demo"),
                "aarch64-apple-darwin",
                &SigningConfig::default(),
                Platform::Linux,
            )
            .map_err(|error| error.to_string())?
            .is_none()
        );
        assert!(
            plan_signing_for_host(
                Path::new("C:/out/demo.exe"),
                "x86_64-pc-windows-msvc",
                &SigningConfig::default(),
                Platform::Linux,
            )
            .map_err(|error| error.to_string())?
            .is_none()
        );
        Ok(())
    }
}
