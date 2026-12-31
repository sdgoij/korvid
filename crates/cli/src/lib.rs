//! The `korvid` CLI library: project manifests and collection, snapshot
//! encoding, stock and plugin builds, and the command dispatcher.

pub mod analysis;
pub mod build;
pub mod check;
pub mod commands;
pub mod compile;
pub mod completions;
pub mod dynamic;
pub mod glob;
pub mod host;
pub mod import;
pub mod install;
pub mod lsp;
mod macho;
pub mod manifest;
mod module;
pub mod native;
pub mod packages;
pub mod paths;
pub mod plugin;
pub mod project;
pub mod runners;
pub mod signing;
pub mod snapshot;
pub mod test;
pub mod watch;

use std::fmt;
use std::path::PathBuf;

use crate::build::BuildOptions;
use crate::host::Profile;
use crate::project::Project;

pub use ts::NodeEnv;

/// A CLI failure: usage errors exit 2, command failures exit 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Usage(String),
    Failure(String),
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Usage(message) | Error::Failure(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for Error {}

impl Error {
    pub fn exit_code(&self) -> u8 {
        match self {
            Error::Usage(_) => 2,
            Error::Failure(_) => 1,
        }
    }

    fn failure(error: impl fmt::Display) -> Self {
        Error::Failure(error.to_string())
    }
}

const HELP: &str = "\
korvid — package GPUI + Slag JavaScript apps into a single executable

Usage:
  korvid <command> [options]

Commands:
  init [--template name] [dir]
                        Scaffold a project (templates: counter, typescript, react)
  check [--target <triple>]
                        Validate the project and report the snapshot size
  build [options]       Build the app into dist/<name>[.exe]
  run [--quiet] [--dynamic-plugin] [-- app-args...]
                        Run once from source (alias for `dev --no-watch`), forwarding app arguments
  dev [--no-watch] [--quiet] [--dynamic-plugin]
                        Run from source and reload on JS/asset changes
  test [--quiet] [--filter text]
                        Run headless *.test.js/*.test.ts tests on the host runner
  import package.json [--dry-run] [--overwrite]
                        Merge the root package.json dependency maps into korvid.toml
  install [--offline] [--target <triple>] [--all-targets]
                        Resolve dependencies, populate the store and write korvid.lock
  completions [bash|zsh|powershell] [--print]
                        Install shell completions (default: detect from $SHELL; --print prints the script)
  lsp [--stdio]         Run the read-only Language Server Protocol server over stdio
  doctor                Show versions, host target, embedded runners and Cargo
  clean [--yes]         Remove the target/korvid cache
  help, version

Init options:
  --template counter|typescript|react  Project template (default: counter)

Build options:
  --target <triple>       Target for the runner (default: host target; passed to Cargo for host plugins)
  --out <path>            Output path (default: dist/<name>[.exe], project-relative)
  --profile dev|release   Host plugin projects only
  --macos-identity <id>   macOS signing identity, `-` ad-hoc, or `none` to skip
                          (default: ad-hoc on macOS; env KORVID_MACOS_SIGN_IDENTITY)
  --macos-entitlements <path>
                          macOS entitlements plist (env KORVID_MACOS_ENTITLEMENTS)
  --windows-certificate <path>
                          Windows Authenticode certificate .pfx (env KORVID_WINDOWS_SIGN_CERTIFICATE)
  --windows-timestamp-url <url>
                          Windows timestamp URL (env KORVID_WINDOWS_SIGN_TIMESTAMP_URL)
  --quiet                 Suppress the build summary

Check options:
  --target <triple>       Validate packages and native assets for a build target (default: host target)

Install options:
  --offline               Use only cached registry metadata and the local store
  --target <triple>       Select packages for a build target (default: host target)
  --all-targets           Select every platform branch in korvid.lock

Completions options:
  --print                 Print the completion script instead of installing it
  --shell <shell>         Shell to target (bash, zsh or powershell); same as the positional shell
                          (default: detected from $SHELL, or powershell on Windows)
";

pub fn help_text() -> &'static str {
    HELP
}

/// Dispatch a CLI invocation (arguments after the program name) and return the
/// process exit code. Errors carry an exit code and a message for stderr.
pub fn run(args: &[String]) -> Result<u8, Error> {
    if korvid::runner::fork_child_requested() {
        return Ok(korvid::runner::run_fork_child_default());
    }
    let Some((command, rest)) = args.split_first() else {
        return Err(Error::Usage("missing command; run `korvid --help`".to_owned()));
    };
    match command.as_str() {
        "help" | "--help" | "-h" => {
            print!("{}", help_text());
            Ok(0)
        }
        "version" | "--version" | "-V" => {
            println!("korvid {}", snapshot::CLI_VERSION);
            Ok(0)
        }
        "init" => command_init(rest),
        "check" => command_check(rest),
        "build" => command_build(rest),
        "run" => command_run(rest),
        "dev" => command_dev(rest),
        "test" => command_test(rest),
        "import" => command_import(rest),
        "install" => command_install(rest),
        "completions" => command_completions(rest),
        "lsp" => command_lsp(rest),
        "doctor" => command_doctor(rest),
        "clean" => command_clean(rest),
        other => Err(Error::Usage(format!("unknown command `{other}`; run `korvid --help`"))),
    }
}

fn current_dir() -> Result<PathBuf, Error> {
    std::env::current_dir().map_err(|error| Error::Failure(format!("cannot determine the current directory: {error}")))
}

fn take_value(args: &[String], index: &mut usize, flag: &str) -> Result<String, Error> {
    if *index + 1 >= args.len() {
        return Err(Error::Usage(format!("`{flag}` needs a value")));
    }
    *index += 1;
    Ok(args[*index].clone())
}

fn command_init(args: &[String]) -> Result<u8, Error> {
    let mut template = commands::InitTemplate::Counter;
    let mut directory: Option<&str> = None;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--template" {
            let value = take_value(args, &mut index, "--template")?;
            template = commands::InitTemplate::parse(&value).ok_or_else(|| {
                Error::Usage(format!(
                    "unknown template `{value}`; expected counter, typescript or react"
                ))
            })?;
        } else if arg.starts_with('-') {
            return Err(Error::Usage(format!("unknown option `{arg}` for `init`")));
        } else if directory.is_some() {
            return Err(Error::Usage("`init` takes at most one directory".to_owned()));
        } else {
            directory = Some(arg.as_str());
        }
        index += 1;
    }
    let target = match directory {
        Some(directory) => PathBuf::from(directory),
        None => PathBuf::from("."),
    };
    let created = commands::init_with_template(&target, template).map_err(Error::failure)?;
    for path in created {
        println!("created {}", path.display());
    }
    if template == commands::InitTemplate::React {
        println!("note: run `korvid install` to fetch React dependencies, then edit src/*.jsx and run `korvid dev`");
    } else if template == commands::InitTemplate::TypeScript {
        println!(
            "note: edit src/*.ts and run `korvid dev`; TypeScript is erased in process and `tsc` can check it through tsconfig.json"
        );
    }
    Ok(0)
}

fn command_check(args: &[String]) -> Result<u8, Error> {
    let mut target: Option<deps::Target> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--target" => {
                let triple = take_value(args, &mut index, "--target")?;
                let parsed = deps::Target::parse(&triple).map_err(|error| Error::Usage(error.to_string()))?;
                if target.is_some() {
                    return Err(Error::Usage("`--target` may be given only once".to_owned()));
                }
                target = Some(parsed);
            }
            other => return Err(Error::Usage(format!("unknown argument `{other}` for `check`"))),
        }
        index += 1;
    }
    let dir = current_dir()?;
    let report = match &target {
        Some(target) => check::check_for_target(&dir, target),
        None => check::check(&dir),
    }
    .map_err(Error::failure)?;
    let tests = if report.tests == 0 {
        String::new()
    } else if report.tests == 1 {
        ", 1 test file".to_owned()
    } else {
        format!(", {} test files", report.tests)
    };
    let native_summary = if report.native_assets == 0 {
        String::new()
    } else {
        format!(
            ", {} native assets ({} bytes)",
            report.native_assets, report.native_bytes
        )
    };
    println!(
        "ok: {} ({} files, snapshot payload {} bytes{tests}{native_summary})",
        report.name, report.files, report.payload_len
    );
    if !report.native_packages.is_empty() {
        println!(
            "native: {} (native code runs outside the JS capability policy)",
            report.native_packages.join(", ")
        );
    }
    Ok(0)
}

#[derive(Debug, Default)]
struct BuildFlags {
    target: Option<String>,
    out: Option<PathBuf>,
    profile: Option<Profile>,
    quiet: bool,
    macos_identity: Option<String>,
    macos_entitlements: Option<PathBuf>,
    windows_certificate: Option<PathBuf>,
    windows_timestamp_url: Option<String>,
    app_args: Vec<String>,
}

fn parse_build_flags(args: &[String], command: &str, allow_app_args: bool) -> Result<BuildFlags, Error> {
    let mut flags = BuildFlags::default();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        match arg.as_str() {
            "--target" => flags.target = Some(take_value(args, &mut index, "--target")?),
            "--out" => flags.out = Some(PathBuf::from(take_value(args, &mut index, "--out")?)),
            "--profile" => {
                let value = take_value(args, &mut index, "--profile")?;
                flags.profile = Some(
                    Profile::parse(&value)
                        .ok_or_else(|| Error::Usage(format!("unknown profile `{value}`; expected dev or release")))?,
                );
            }
            "--quiet" => flags.quiet = true,
            "--macos-identity" => flags.macos_identity = Some(take_value(args, &mut index, "--macos-identity")?),
            "--macos-entitlements" => {
                flags.macos_entitlements = Some(PathBuf::from(take_value(args, &mut index, "--macos-entitlements")?));
            }
            "--windows-certificate" => {
                flags.windows_certificate = Some(PathBuf::from(take_value(args, &mut index, "--windows-certificate")?));
            }
            "--windows-timestamp-url" => {
                flags.windows_timestamp_url = Some(take_value(args, &mut index, "--windows-timestamp-url")?);
            }
            "--" if allow_app_args => {
                flags.app_args.extend_from_slice(&args[index + 1..]);
                break;
            }
            other if other.starts_with('-') => {
                return Err(Error::Usage(format!("unknown option `{other}` for `{command}`")));
            }
            other => {
                return Err(Error::Usage(format!("unexpected argument `{other}` for `{command}`")));
            }
        }
        index += 1;
    }
    Ok(flags)
}

fn command_build(args: &[String]) -> Result<u8, Error> {
    let flags = parse_build_flags(args, "build", false)?;
    let target = match &flags.target {
        Some(triple) => Some(deps::Target::parse(triple).map_err(|error| Error::Usage(error.to_string()))?),
        None => None,
    };
    let dir = current_dir()?;
    let project = match &target {
        Some(target) => Project::load_with_target(&dir, ts::NodeEnv::Production, target),
        None => Project::load_with_env(&dir, ts::NodeEnv::Production),
    }
    .map_err(Error::failure)?;
    check::verify_project(&project).map_err(Error::failure)?;
    let mut signing = signing::SigningConfig::from_env().resolve_paths(&dir);
    if let Some(identity) = flags.macos_identity {
        signing.macos_identity = Some(identity);
    }
    if let Some(path) = flags.macos_entitlements {
        signing.macos_entitlements = Some(path);
    }
    if let Some(path) = flags.windows_certificate {
        signing.windows_certificate = Some(path);
    }
    if let Some(url) = flags.windows_timestamp_url {
        signing.windows_timestamp_url = Some(url);
    }
    let signing = signing.resolve_paths(&dir);
    let options = BuildOptions {
        target: target.as_ref().map(|target| target.triple.clone()),
        out: flags.out,
        quiet: flags.quiet,
        signing,
    };
    let built = build::build_project(&project, &options, flags.profile).map_err(Error::failure)?;
    if !flags.quiet {
        println!("{}", build::summary(&built));
    }
    Ok(0)
}

fn command_run(args: &[String]) -> Result<u8, Error> {
    let mut quiet = false;
    let mut dynamic_plugin = false;
    let mut app_args = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        match arg.as_str() {
            "--quiet" => quiet = true,
            "--dynamic-plugin" => dynamic_plugin = true,
            "--" => {
                app_args.extend_from_slice(&args[index + 1..]);
                break;
            }
            other if other.starts_with('-') => {
                return Err(Error::Usage(format!("unknown option `{other}` for `run`")));
            }
            other => {
                return Err(Error::Usage(format!("unexpected argument `{other}` for `run`")));
            }
        }
        index += 1;
    }
    let dir = current_dir()?;
    commands::dev(&dir, true, quiet, dynamic_plugin, &app_args).map_err(Error::failure)
}

fn command_dev(args: &[String]) -> Result<u8, Error> {
    let mut no_watch = false;
    let mut quiet = false;
    let mut dynamic_plugin = false;
    for arg in args {
        match arg.as_str() {
            "--no-watch" => no_watch = true,
            "--quiet" => quiet = true,
            "--dynamic-plugin" => dynamic_plugin = true,
            other => {
                return Err(Error::Usage(format!("unknown option or argument `{other}` for `dev`")));
            }
        }
    }
    let dir = current_dir()?;
    commands::dev(&dir, no_watch, quiet, dynamic_plugin, &[]).map_err(Error::failure)
}

fn command_test(args: &[String]) -> Result<u8, Error> {
    let mut quiet = false;
    let mut filter: Option<String> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--quiet" => quiet = true,
            "--filter" => {
                let value = take_value(args, &mut index, "--filter")?;
                if value.is_empty() {
                    return Err(Error::Usage("`--filter` must not be empty".to_owned()));
                }
                filter = Some(value);
            }
            other => {
                return Err(Error::Usage(format!("unknown option or argument `{other}` for `test`")));
            }
        }
        index += 1;
    }
    let dir = current_dir()?;
    match test::run_tests(&dir, quiet, filter.as_deref()).map_err(Error::failure)? {
        test::TestOutcome::NoTests => {
            println!("no test files found (`*.test.js`, `*.test.mjs`, `*.test.ts`, `*.test.tsx` or `*.test.mts`)");
            Ok(0)
        }
        test::TestOutcome::Ran(code) => Ok(code),
    }
}

fn command_import(args: &[String]) -> Result<u8, Error> {
    let mut options = import::ImportOptions::default();
    let mut target: Option<&str> = None;
    for arg in args {
        match arg.as_str() {
            "--dry-run" => options.dry_run = true,
            "--overwrite" => options.overwrite = true,
            other if other.starts_with('-') => {
                return Err(Error::Usage(format!("unknown option `{other}` for `import`")));
            }
            other => {
                if target.is_some() {
                    return Err(Error::Usage(
                        "`import` takes exactly one target: `package.json`".to_owned(),
                    ));
                }
                target = Some(other);
            }
        }
    }
    let Some(target) = target else {
        return Err(Error::Usage(
            "`import` needs a target: run `korvid import package.json [--dry-run] [--overwrite]`".to_owned(),
        ));
    };
    if target != import::PACKAGE_JSON_FILE {
        return Err(Error::Usage(format!(
            "`korvid import` only supports a root `package.json` (got `{target}`); run `korvid import package.json`"
        )));
    }
    let dir = current_dir()?;
    let outcome = import::import_package_json(&dir, options).map_err(Error::failure)?;
    if options.dry_run {
        print!("{}", outcome.merged);
    } else if outcome.changed {
        println!(
            "imported {} dependencies into korvid.toml ({} added, {} updated, {} unchanged); run `korvid install`",
            outcome.added + outcome.updated + outcome.unchanged,
            outcome.added,
            outcome.updated,
            outcome.unchanged
        );
    } else {
        println!("korvid.toml is already up to date");
    }
    Ok(0)
}

fn command_install(args: &[String]) -> Result<u8, Error> {
    let mut options = install::InstallOptions::default();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--offline" => options.offline = true,
            "--all-targets" => options.all_targets = true,
            "--target" => {
                let triple = take_value(args, &mut index, "--target")?;
                let target = deps::Target::parse(&triple).map_err(|error| Error::Usage(error.to_string()))?;
                if options.target.is_some() {
                    return Err(Error::Usage("`--target` may be given only once".to_owned()));
                }
                options.target = Some(target);
            }
            other => {
                return Err(Error::Usage(format!(
                    "unknown option or argument `{other}` for `install`"
                )));
            }
        }
        index += 1;
    }
    if options.target.is_some() && options.all_targets {
        return Err(Error::Usage(
            "`--target` and `--all-targets` cannot be combined".to_owned(),
        ));
    }
    let dir = current_dir()?;
    let outcome = install::install_project(&dir, options).map_err(Error::failure)?;
    for warning in &outcome.warnings {
        eprintln!("warning: {warning}");
    }
    let Some(_) = &outcome.lockfile else {
        println!("no dependencies declared; nothing to install");
        return Ok(0);
    };
    let installed = outcome.downloaded + outcome.cached + outcome.imported_from_pnpm;
    let mut detail = format!("{} downloaded, {} cached", outcome.downloaded, outcome.cached);
    if outcome.imported_from_pnpm > 0 {
        detail.push_str(&format!(", {} imported from pnpm", outcome.imported_from_pnpm));
    }
    if outcome.optional_skipped > 0 {
        detail.push_str(&format!(", {} optional skipped", outcome.optional_skipped));
    }
    let lock_state = if outcome.lock_written {
        "wrote korvid.lock"
    } else {
        "korvid.lock is already up to date"
    };
    println!("installed {installed} packages ({detail}); {lock_state}");
    Ok(0)
}

fn parse_completion_shell(value: &str) -> Result<completions::Shell, Error> {
    completions::Shell::parse(value)
        .ok_or_else(|| Error::Usage(format!("unknown shell `{value}`; expected bash, zsh or powershell")))
}

fn command_completions(args: &[String]) -> Result<u8, Error> {
    let mut print = false;
    let mut shell: Option<completions::Shell> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--print" => print = true,
            "--shell" => {
                let value = take_value(args, &mut index, "--shell")?;
                if shell.is_some() {
                    return Err(Error::Usage("`completions` takes one shell".to_owned()));
                }
                shell = Some(parse_completion_shell(&value)?);
            }
            other if other.starts_with('-') => {
                return Err(Error::Usage(format!("unknown option `{other}` for `completions`")));
            }
            other => {
                if shell.is_some() {
                    return Err(Error::Usage(format!("unexpected argument `{other}` for `completions`")));
                }
                shell = Some(parse_completion_shell(other)?);
            }
        }
        index += 1;
    }
    let shell = match shell {
        Some(shell) => shell,
        None => completions::detect_shell().map_err(Error::failure)?,
    };
    if print {
        print!("{}", shell.script());
        return Ok(0);
    }
    let outcome = completions::install(shell).map_err(Error::failure)?;
    println!("installed {} completions in {}", shell.name(), outcome.script.display());
    if outcome.profile_changed {
        println!("updated {}", outcome.profile.display());
    } else {
        println!("{} already includes the completions", outcome.profile.display());
    }
    println!("restart your shell or source {}", outcome.profile.display());
    Ok(0)
}

fn command_lsp(args: &[String]) -> Result<u8, Error> {
    for argument in args {
        match argument.as_str() {
            "--stdio" => {}
            other => return Err(Error::Usage(format!("unknown argument `{other}` for `lsp`"))),
        }
    }
    lsp::serve()
}

fn command_doctor(args: &[String]) -> Result<u8, Error> {
    if let Some(arg) = args.first() {
        return Err(Error::Usage(format!("unknown argument `{arg}` for `doctor`")));
    }
    print!("{}", commands::doctor_report());
    Ok(0)
}

fn command_clean(args: &[String]) -> Result<u8, Error> {
    let mut yes = false;
    for arg in args {
        match arg.as_str() {
            "--yes" | "-y" => yes = true,
            other => return Err(Error::Usage(format!("unknown option `{other}` for `clean`"))),
        }
    }
    let dir = current_dir()?;
    match commands::clean(&dir, yes).map_err(Error::failure)? {
        commands::CleanOutcome::Removed(path) => println!("removed {}", path.display()),
        commands::CleanOutcome::Nothing(path) => println!("nothing to clean ({})", path.display()),
        commands::CleanOutcome::Aborted(_) => println!("aborted"),
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn help_and_version_succeed() {
        assert_eq!(run(&args(&["help"])), Ok(0));
        assert_eq!(run(&args(&["--help"])), Ok(0));
        assert_eq!(run(&args(&["version"])), Ok(0));
        assert_eq!(run(&args(&["--version"])), Ok(0));
    }

    #[test]
    fn usage_errors_carry_exit_code_two() {
        for invocation in [
            vec![],
            vec!["bogus"],
            vec!["build", "--bogus"],
            vec!["build", "--mode"],
            vec!["build", "--mode", "turbo"],
            vec!["build", "--profile", "fast"],
            vec!["build", "--windows-password", "secret"],
            vec!["build", "--target", "not-a-target"],
            vec!["check", "extra"],
            vec!["check", "--target"],
            vec!["check", "--target", "not-a-target"],
            vec![
                "check",
                "--target",
                "x86_64-pc-windows-msvc",
                "--target",
                "x86_64-pc-windows-msvc",
            ],
            vec!["init", "--yes"],
            vec!["init", "--template"],
            vec!["init", "--template", "ember"],
            vec!["init", "one", "two"],
            vec!["dev", "extra"],
            vec!["test", "--bogus"],
            vec!["test", "--filter"],
            vec!["test", "--filter", ""],
            vec!["test", "--mode", "turbo"],
            vec!["import"],
            vec!["import", "other.json"],
            vec!["import", "package.json", "--bogus"],
            vec!["import", "package.json", "extra"],
            vec!["install", "--bogus"],
            vec!["install", "extra"],
            vec!["install", "--target"],
            vec!["install", "--target", "not-a-target"],
            vec!["install", "--target", "x86_64-pc-windows-msvc", "--all-targets"],
            vec!["completions", "fish"],
            vec!["completions", "bash", "zsh"],
            vec!["completions", "--bogus"],
            vec!["completions", "--shell"],
            vec!["completions", "--shell", "fish"],
            vec!["completions", "--shell", "bash", "zsh"],
            vec!["lsp", "--bogus"],
            vec!["lsp", "extra"],
            vec!["doctor", "extra"],
            vec!["clean", "--bogus"],
            vec!["run", "stray"],
        ] {
            let error = match run(&args(&invocation)) {
                Ok(code) => panic!("{invocation:?} should fail, got exit code {code}"),
                Err(error) => error,
            };
            assert_eq!(error.exit_code(), 2, "{invocation:?}: {error}");
            assert!(matches!(error, Error::Usage(_)), "{invocation:?}: {error:?}");
        }
    }

    #[test]
    fn build_signing_flags_parse_and_passwords_stay_in_the_environment() {
        let flags = match parse_build_flags(
            &args(&[
                "--macos-identity",
                "Developer ID Application: Demo",
                "--macos-entitlements",
                "signing/ent.plist",
                "--windows-certificate",
                "signing/demo.pfx",
                "--windows-timestamp-url",
                "https://timestamp.example.test",
            ]),
            "build",
            false,
        ) {
            Ok(flags) => flags,
            Err(error) => panic!("parse failed: {error}"),
        };
        assert_eq!(flags.macos_identity.as_deref(), Some("Developer ID Application: Demo"));
        assert_eq!(flags.macos_entitlements, Some(PathBuf::from("signing/ent.plist")));
        assert_eq!(flags.windows_certificate, Some(PathBuf::from("signing/demo.pfx")));
        assert_eq!(
            flags.windows_timestamp_url.as_deref(),
            Some("https://timestamp.example.test")
        );
    }

    #[test]
    fn build_flags_split_app_arguments_after_double_dash() {
        let flags = match parse_build_flags(&args(&["--quiet", "--", "--flag", "value"]), "run", true) {
            Ok(flags) => flags,
            Err(error) => panic!("parse failed: {error}"),
        };
        assert!(flags.quiet);
        assert_eq!(flags.app_args, ["--flag", "value"]);
        let error = match parse_build_flags(&args(&["--", "--flag"]), "build", false) {
            Ok(_) => panic!("build must not accept app arguments"),
            Err(error) => error,
        };
        assert!(matches!(error, Error::Usage(_)));
    }

    #[test]
    fn profile_flag_accepts_dev_and_release_only() {
        let flags = match parse_build_flags(&args(&["--profile", "release"]), "build", false) {
            Ok(flags) => flags,
            Err(error) => panic!("parse failed: {error}"),
        };
        assert_eq!(flags.profile, Some(Profile::Release));
        let flags = match parse_build_flags(&args(&["--profile", "dev"]), "build", false) {
            Ok(flags) => flags,
            Err(error) => panic!("parse failed: {error}"),
        };
        assert_eq!(flags.profile, Some(Profile::Dev));
        assert!(matches!(
            parse_build_flags(&args(&["--profile", "turbo"]), "build", false),
            Err(Error::Usage(_))
        ));
    }
}
