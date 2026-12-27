//! The `korvid` CLI library: project manifests and collection, snapshot
//! encoding, basic-mode builds, and the command dispatcher.

pub mod build;
pub mod check;
pub mod commands;
pub mod compile;
pub mod full;
pub mod glob;
pub mod manifest;
pub mod paths;
pub mod project;
pub mod runners;
pub mod snapshot;
pub mod test;

use std::fmt;
use std::path::PathBuf;

use crate::build::BuildOptions;
use crate::full::Profile;
use crate::manifest::Mode;
use crate::project::Project;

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
  init [dir]            Scaffold korvid.toml, src/main.js, korvid.d.ts and tsconfig.json
  check                 Validate the project and report the snapshot size
  build [options]       Build the app into dist/<name>[.exe]
  run [options] [-- app-args...]
                        Build the app and run it once, forwarding app arguments
  dev [--no-watch]      Run from the cache and restart on project changes
  test [options]        Run headless *.test.js tests on the host runner
  doctor                Show versions, host target and embedded runners
  clean [--yes]         Remove the target/korvid cache
  help, version

Build options:
  --mode auto|basic|full  Override build.mode (auto picks full when [full] host is set)
  --target <triple>       Target for the runner (default: host target; passed to Cargo in full mode)
  --out <path>            Output path (default: dist/<name>[.exe], project-relative)
  --profile dev|release   Full mode only
  --quiet                 Suppress the build summary
";

pub fn help_text() -> &'static str {
    HELP
}

/// Dispatch a CLI invocation (arguments after the program name) and return the
/// process exit code. Errors carry an exit code and a message for stderr.
pub fn run(args: &[String]) -> Result<u8, Error> {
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
        "doctor" => command_doctor(rest),
        "clean" => command_clean(rest),
        other => Err(Error::Usage(format!("unknown command `{other}`; run `korvid --help`"))),
    }
}

fn current_dir() -> Result<PathBuf, Error> {
    std::env::current_dir().map_err(|error| Error::Failure(format!("cannot determine the current directory: {error}")))
}

fn parse_mode(value: &str) -> Result<Mode, Error> {
    match value {
        "auto" => Ok(Mode::Auto),
        "basic" => Ok(Mode::Basic),
        "full" => Ok(Mode::Full),
        other => Err(Error::Usage(format!(
            "unknown mode `{other}`; expected auto, basic or full"
        ))),
    }
}

fn take_value(args: &[String], index: &mut usize, flag: &str) -> Result<String, Error> {
    if *index + 1 >= args.len() {
        return Err(Error::Usage(format!("`{flag}` needs a value")));
    }
    *index += 1;
    Ok(args[*index].clone())
}

fn command_init(args: &[String]) -> Result<u8, Error> {
    let mut directory: Option<&String> = None;
    for arg in args {
        if arg.starts_with('-') {
            return Err(Error::Usage(format!("unknown option `{arg}` for `init`")));
        }
        if directory.is_some() {
            return Err(Error::Usage("`init` takes at most one directory".to_owned()));
        }
        directory = Some(arg);
    }
    let target = match directory {
        Some(directory) => PathBuf::from(directory),
        None => PathBuf::from("."),
    };
    let created = commands::init(&target).map_err(Error::failure)?;
    for path in created {
        println!("created {}", path.display());
    }
    Ok(0)
}

fn command_check(args: &[String]) -> Result<u8, Error> {
    if let Some(arg) = args.first() {
        return Err(Error::Usage(format!("unknown argument `{arg}` for `check`")));
    }
    let dir = current_dir()?;
    let report = check::check(&dir).map_err(Error::failure)?;
    let tests = if report.tests == 0 {
        String::new()
    } else if report.tests == 1 {
        ", 1 test file".to_owned()
    } else {
        format!(", {} test files", report.tests)
    };
    println!(
        "ok: {} ({} files, snapshot payload {} bytes{tests})",
        report.name, report.files, report.payload_len
    );
    Ok(0)
}

#[derive(Debug, Default)]
struct BuildFlags {
    mode: Option<Mode>,
    target: Option<String>,
    out: Option<PathBuf>,
    profile: Option<Profile>,
    quiet: bool,
    app_args: Vec<String>,
}

fn parse_build_flags(args: &[String], command: &str, allow_app_args: bool) -> Result<BuildFlags, Error> {
    let mut flags = BuildFlags::default();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        match arg.as_str() {
            "--mode" => flags.mode = Some(parse_mode(&take_value(args, &mut index, "--mode")?)?),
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
    let dir = current_dir()?;
    let project = Project::load(&dir).map_err(Error::failure)?;
    let resolved = project.manifest.resolved_mode(flags.mode);
    check::verify_project(&project, resolved == Mode::Full).map_err(Error::failure)?;
    let options = BuildOptions {
        target: flags.target,
        out: flags.out,
        quiet: flags.quiet,
    };
    let built = build::build_project(&project, &options, flags.mode, flags.profile).map_err(Error::failure)?;
    if !flags.quiet {
        println!("{}", build::summary(&built));
    }
    Ok(0)
}

fn command_run(args: &[String]) -> Result<u8, Error> {
    let flags = parse_build_flags(args, "run", true)?;
    let dir = current_dir()?;
    let project = Project::load(&dir).map_err(Error::failure)?;
    let resolved = project.manifest.resolved_mode(flags.mode);
    check::verify_project(&project, resolved == Mode::Full).map_err(Error::failure)?;
    let options = BuildOptions {
        target: flags.target,
        out: flags.out,
        quiet: flags.quiet,
    };
    let built = build::build_project(&project, &options, flags.mode, flags.profile).map_err(Error::failure)?;
    if !flags.quiet {
        println!("{}", build::summary(&built));
    }
    commands::run_built(&built, &flags.app_args).map_err(Error::failure)
}

fn command_dev(args: &[String]) -> Result<u8, Error> {
    let mut no_watch = false;
    let mut quiet = false;
    for arg in args {
        match arg.as_str() {
            "--no-watch" => no_watch = true,
            "--quiet" => quiet = true,
            other => {
                return Err(Error::Usage(format!("unknown option or argument `{other}` for `dev`")));
            }
        }
    }
    let dir = current_dir()?;
    commands::dev(&dir, no_watch, quiet).map_err(Error::failure)
}

fn command_test(args: &[String]) -> Result<u8, Error> {
    let mut mode = None;
    let mut quiet = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--mode" => mode = Some(parse_mode(&take_value(args, &mut index, "--mode")?)?),
            "--quiet" => quiet = true,
            other => {
                return Err(Error::Usage(format!("unknown option or argument `{other}` for `test`")));
            }
        }
        index += 1;
    }
    let dir = current_dir()?;
    match test::run_tests(&dir, mode, quiet).map_err(Error::failure)? {
        test::TestOutcome::NoTests => {
            println!("no test files found (`*.test.js` or `*.test.mjs`)");
            Ok(0)
        }
        test::TestOutcome::Ran(code) => Ok(code),
    }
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
            vec!["check", "extra"],
            vec!["init", "--yes"],
            vec!["init", "one", "two"],
            vec!["dev", "extra"],
            vec!["test", "--bogus"],
            vec!["test", "--mode", "turbo"],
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
