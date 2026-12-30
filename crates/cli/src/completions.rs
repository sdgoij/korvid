//! Shell completion scripts and installation for Bash, Zsh and PowerShell.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use thiserror::Error;

const BASH_SCRIPT: &str = include_str!("completions/korvid.bash");
const ZSH_SCRIPT: &str = include_str!("completions/korvid.zsh");
const POWERSHELL_SCRIPT: &str = include_str!("completions/korvid.ps1");

const BLOCK_START: &str = "# >>> korvid completions >>>";
const BLOCK_END: &str = "# <<< korvid completions <<<";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    Bash,
    Zsh,
    PowerShell,
}

impl Shell {
    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "bash" => Some(Self::Bash),
            "zsh" => Some(Self::Zsh),
            "powershell" | "pwsh" => Some(Self::PowerShell),
            _ => None,
        }
    }

    fn from_program(value: &str) -> Option<Self> {
        let name = value.rsplit(['/', '\\']).next().unwrap_or(value);
        let name = name.strip_prefix('-').unwrap_or(name);
        let name = name.strip_suffix(".exe").unwrap_or(name);
        Self::parse(name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::Zsh => "zsh",
            Self::PowerShell => "powershell",
        }
    }

    pub fn script(self) -> &'static str {
        match self {
            Self::Bash => BASH_SCRIPT,
            Self::Zsh => ZSH_SCRIPT,
            Self::PowerShell => POWERSHELL_SCRIPT,
        }
    }

    fn script_file_name(self) -> &'static str {
        match self {
            Self::Bash => "korvid.bash",
            Self::Zsh => "korvid.zsh",
            Self::PowerShell => "korvid.ps1",
        }
    }
}

#[derive(Debug, Error)]
pub enum ShellDetectionError {
    #[error("cannot detect the shell (SHELL is not set); pass bash, zsh or powershell")]
    NotSet,
    #[error("cannot detect the shell from SHELL=`{0}`; pass bash, zsh or powershell")]
    Unsupported(String),
}

/// Detect the current shell from `SHELL`, falling back to PowerShell on
/// Windows when the variable is unset.
pub fn detect_shell() -> Result<Shell, ShellDetectionError> {
    detect_shell_from(std::env::var_os("SHELL").as_deref(), cfg!(windows))
}

fn detect_shell_from(shell: Option<&OsStr>, windows: bool) -> Result<Shell, ShellDetectionError> {
    if let Some(value) = shell
        && !value.is_empty()
    {
        let text = value.to_string_lossy();
        return Shell::from_program(&text).ok_or_else(|| ShellDetectionError::Unsupported(text.into_owned()));
    }
    if windows {
        return Ok(Shell::PowerShell);
    }
    Err(ShellDetectionError::NotSet)
}

#[derive(Debug, Error)]
pub enum CompletionError {
    #[error("cannot determine the home directory; set HOME or USERPROFILE")]
    NoHome,
    #[error("cannot create `{path}`: {source}")]
    CreateDir {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot read `{path}`: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot write `{path}`: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot update `{path}`: incomplete korvid completions marker block")]
    Markers { path: PathBuf },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallOutcome {
    pub script: PathBuf,
    pub profile: PathBuf,
    pub script_changed: bool,
    pub profile_changed: bool,
}

/// Install the completion script in the user data directory and add an
/// idempotent source block to the shell profile.
pub fn install(shell: Shell) -> Result<InstallOutcome, CompletionError> {
    let home = home_dir().ok_or(CompletionError::NoHome)?;
    let script = data_dir(&home).join(shell.script_file_name());
    let profile = profile_file(shell, &home);
    install_to(shell, &script, &profile)
}

fn install_to(shell: Shell, script: &Path, profile: &Path) -> Result<InstallOutcome, CompletionError> {
    let script_text = shell.script();
    let existing_script = read_optional(script)?;
    let script_changed = existing_script.as_deref() != Some(script_text);
    if script_changed {
        write_file(script, script_text)?;
    }

    let existing_profile = read_optional(profile)?.unwrap_or_default();
    let block = source_block(shell, script);
    let updated_profile = merge_block(&existing_profile, &block, profile)?;
    let profile_changed = updated_profile != existing_profile;
    if profile_changed {
        write_file(profile, &updated_profile)?;
    }

    Ok(InstallOutcome {
        script: script.to_path_buf(),
        profile: profile.to_path_buf(),
        script_changed,
        profile_changed,
    })
}

fn source_block(shell: Shell, script: &Path) -> String {
    match shell {
        Shell::Bash | Shell::Zsh => {
            let path = script.display().to_string().replace('\\', "/");
            let quoted = format!("'{}'", path.replace('\'', "'\\''"));
            format!("{BLOCK_START}\nif [ -r {quoted} ]; then . {quoted}; fi\n{BLOCK_END}\n")
        }
        Shell::PowerShell => {
            let path = script.display().to_string();
            let quoted = format!("'{}'", path.replace('\'', "''"));
            format!("{BLOCK_START}\nif (Test-Path -LiteralPath {quoted}) {{ . {quoted} }}\n{BLOCK_END}\n")
        }
    }
}

fn merge_block(existing: &str, block: &str, path: &Path) -> Result<String, CompletionError> {
    let starts: Vec<usize> = existing.match_indices(BLOCK_START).map(|(index, _)| index).collect();
    let ends: Vec<usize> = existing.match_indices(BLOCK_END).map(|(index, _)| index).collect();
    if starts.is_empty() && ends.is_empty() {
        let mut out = existing.to_owned();
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(block);
        return Ok(out);
    }
    if starts.len() != 1 || ends.len() != 1 || ends[0] < starts[0] {
        return Err(CompletionError::Markers {
            path: path.to_path_buf(),
        });
    }
    let start = starts[0];
    let end = ends[0];
    let end_of_line = existing[end..]
        .find('\n')
        .map(|offset| end + offset + 1)
        .unwrap_or(existing.len());
    let mut out = String::with_capacity(existing.len() + block.len());
    out.push_str(&existing[..start]);
    out.push_str(block);
    out.push_str(&existing[end_of_line..]);
    Ok(out)
}

fn read_optional(path: &Path) -> Result<Option<String>, CompletionError> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(CompletionError::Read {
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn write_file(path: &Path, text: &str) -> Result<(), CompletionError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| CompletionError::CreateDir {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    fs::write(path, text).map_err(|source| CompletionError::Write {
        path: path.to_path_buf(),
        source,
    })
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

fn home_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        env_path("USERPROFILE").or_else(|| env_path("HOME"))
    } else {
        env_path("HOME")
    }
}

fn data_dir(home: &Path) -> PathBuf {
    if let Some(xdg) = env_path("XDG_DATA_HOME") {
        return xdg.join("korvid").join("completions");
    }
    if cfg!(windows)
        && let Some(local) = env_path("LOCALAPPDATA")
    {
        return local.join("korvid").join("completions");
    }
    home.join(".local").join("share").join("korvid").join("completions")
}

fn profile_file(shell: Shell, home: &Path) -> PathBuf {
    match shell {
        Shell::Bash => home.join(".bashrc"),
        Shell::Zsh => env_path("ZDOTDIR").unwrap_or_else(|| home.to_path_buf()).join(".zshrc"),
        Shell::PowerShell => {
            if let Some(profile) = env_path("KORVID_POWERSHELL_PROFILE") {
                return profile;
            }
            if cfg!(windows) {
                home.join("Documents")
                    .join("PowerShell")
                    .join("Microsoft.PowerShell_profile.ps1")
            } else {
                env_path("XDG_CONFIG_HOME")
                    .unwrap_or_else(|| home.join(".config"))
                    .join("powershell")
                    .join("Microsoft.PowerShell_profile.ps1")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_supported_shells_and_scripts_cover_the_cli() {
        assert_eq!(Shell::parse("bash"), Some(Shell::Bash));
        assert_eq!(Shell::parse("zsh"), Some(Shell::Zsh));
        assert_eq!(Shell::parse("powershell"), Some(Shell::PowerShell));
        assert_eq!(Shell::parse("pwsh"), Some(Shell::PowerShell));
        assert_eq!(Shell::parse("fish"), None);
        assert_eq!(Shell::from_program("/bin/bash"), Some(Shell::Bash));
        assert_eq!(Shell::from_program("-zsh"), Some(Shell::Zsh));
        assert_eq!(
            Shell::from_program("C:\\Program Files\\PowerShell\\7\\pwsh.exe"),
            Some(Shell::PowerShell)
        );
        assert_eq!(
            detect_shell_from(Some(OsStr::new("/bin/bash")), false).ok(),
            Some(Shell::Bash)
        );
        assert_eq!(detect_shell_from(None, true).ok(), Some(Shell::PowerShell));
        let missing = match detect_shell_from(None, false) {
            Ok(_) => panic!("an unset SHELL off Windows must fail"),
            Err(error) => error,
        };
        assert!(missing.to_string().contains("SHELL is not set"), "{missing}");
        let unsupported = match detect_shell_from(Some(OsStr::new("/usr/bin/fish")), false) {
            Ok(_) => panic!("an unsupported SHELL must fail"),
            Err(error) => error,
        };
        assert!(unsupported.to_string().contains("/usr/bin/fish"), "{unsupported}");

        let commands = [
            "init",
            "check",
            "build",
            "run",
            "dev",
            "test",
            "import",
            "install",
            "doctor",
            "clean",
            "completions",
            "lsp",
            "help",
            "version",
        ];
        for shell in [Shell::Bash, Shell::Zsh, Shell::PowerShell] {
            let script = shell.script();
            for command in commands {
                assert!(script.contains(command), "{} script misses `{command}`", shell.name());
            }
            assert!(
                script.contains(shell.name()),
                "{} script does not name its shell",
                shell.name()
            );
        }
        assert!(BASH_SCRIPT.contains("complete -F _korvid korvid"));
        assert!(ZSH_SCRIPT.contains("compdef _korvid korvid"));
        assert!(POWERSHELL_SCRIPT.contains("Register-ArgumentCompleter -Native -CommandName korvid"));
        assert!(BASH_SCRIPT.contains("--print"));
        assert!(ZSH_SCRIPT.contains("--print"));
        assert!(POWERSHELL_SCRIPT.contains("--print"));
    }

    #[test]
    fn detection_handles_empty_and_missing_shell_values() {
        let empty = match detect_shell_from(Some(OsStr::new("")), false) {
            Ok(_) => panic!("an empty SHELL must be treated as unset"),
            Err(error) => error,
        };
        assert!(empty.to_string().contains("SHELL is not set"), "{empty}");
        assert_eq!(
            detect_shell_from(Some(OsStr::new("")), true).ok(),
            Some(Shell::PowerShell)
        );
    }

    #[test]
    fn merge_block_appends_replaces_and_rejects_broken_markers() -> Result<(), String> {
        let path = Path::new("/tmp/profile");
        let first = "# >>> korvid completions >>>\nold\n# <<< korvid completions <<<\n";
        let block = "# >>> korvid completions >>>\nnew\n# <<< korvid completions <<<\n";
        let existing = "# existing\n";
        let merged = merge_block(existing, first, path).map_err(|error| error.to_string())?;
        assert_eq!(merged, format!("{existing}{first}"));
        assert_eq!(
            merge_block(&merged, first, path).map_err(|error| error.to_string())?,
            merged
        );
        let replaced = merge_block(&merged, block, path).map_err(|error| error.to_string())?;
        assert_eq!(replaced, format!("{existing}{block}"));
        let trailing = merge_block(&format!("{merged}tail\n"), block, path).map_err(|error| error.to_string())?;
        assert_eq!(trailing, format!("{existing}{block}tail\n"));
        let error = match merge_block("# >>> korvid completions >>>\n", block, path) {
            Ok(_) => return Err("incomplete markers must fail".to_owned()),
            Err(error) => error,
        };
        assert!(error.to_string().contains("incomplete korvid completions marker block"));
        Ok(())
    }

    #[test]
    fn install_writes_script_and_profile_idempotently() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let script = dir.path().join("share").join("korvid.bash");
        let profile = dir.path().join("home").join(".bashrc");
        let profile_dir = match profile.parent() {
            Some(parent) => parent,
            None => return Err("profile has no parent directory".to_owned()),
        };
        fs::create_dir_all(profile_dir).map_err(|error| error.to_string())?;
        fs::write(&profile, "export DEMO=1").map_err(|error| error.to_string())?;

        let first = install_to(Shell::Bash, &script, &profile).map_err(|error| error.to_string())?;
        assert!(first.script_changed);
        assert!(first.profile_changed);
        let script_text = fs::read_to_string(&script).map_err(|error| error.to_string())?;
        assert!(script_text.contains("complete -F _korvid korvid"));
        let profile_text = fs::read_to_string(&profile).map_err(|error| error.to_string())?;
        assert!(profile_text.starts_with("export DEMO=1\n# >>> korvid completions >>>"));
        assert!(profile_text.contains("korvid.bash"));

        let second = install_to(Shell::Bash, &script, &profile).map_err(|error| error.to_string())?;
        assert!(!second.script_changed);
        assert!(!second.profile_changed);
        assert_eq!(
            fs::read_to_string(&profile).map_err(|error| error.to_string())?,
            profile_text
        );
        Ok(())
    }
}
