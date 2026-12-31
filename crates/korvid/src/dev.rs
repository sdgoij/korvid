//! The in-process dev/run session (ADR 023): the CLI calls these functions
//! directly for stock projects, and the generated `host-dev` plugin host calls
//! them for plugin projects.

use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};

use crate::disk::DiskConfig;
use crate::host::Shared;
use crate::host_builder::{HostBuilder, HostFactory, HostPlugin};
use crate::runner::RunnerError;
use crate::testing::{self, TestReport};

/// Everything a dev/run session needs to load a project from disk and launch
/// it. The CLI builds this from its `Project` model instead of serializing JSON
/// into `KORVID_DISK_CONFIG`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevSession {
    pub disk: DiskConfig,
    pub watch: bool,
    pub argv: Vec<String>,
}

/// A control message sent into a live GPUI dev session by the CLI's manifest
/// watcher thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DevCommand {
    /// Apply a new project configuration: restart the runtime file watcher
    /// with the new include globs and reload the realm in place.
    Reload(DiskConfig),
}

/// The sending half of the dev-session control channel.
#[derive(Debug, Clone)]
pub struct DevControlSender {
    sender: Sender<DevCommand>,
}

impl DevControlSender {
    /// Ask the live session to reload with `config`. Returns `false` when the
    /// session has ended and the message could not be delivered.
    pub fn reload(&self, config: DiskConfig) -> bool {
        self.sender.send(DevCommand::Reload(config)).is_ok()
    }
}

/// The receiving half of the dev-session control channel, polled by the GPUI
/// async task spawned by [`run_app`].
#[derive(Debug)]
pub struct DevControlReceiver {
    receiver: Receiver<DevCommand>,
}

impl DevControlReceiver {
    /// Take the next pending command, if one is waiting.
    pub fn try_recv(&self) -> Option<DevCommand> {
        self.receiver.try_recv().ok()
    }
}

/// Create a control channel between the CLI's manifest watcher thread and a
/// running [`run_app`] session.
pub fn control_channel() -> (DevControlSender, DevControlReceiver) {
    let (sender, receiver) = mpsc::channel();
    (DevControlSender { sender }, DevControlReceiver { receiver })
}

pub(crate) fn plugin_factory<P: HostPlugin + 'static>(plugin: P) -> HostFactory {
    Rc::new(move || {
        let mut host = HostBuilder::new();
        plugin.register(&mut host).map(|()| host)
    })
}

/// Load the project from disk and run it on a new GPUI application in the
/// calling process (ADR 023). When `session.watch` is true the runtime disk
/// watcher is started and `control` is polled so the CLI can push updated
/// manifest configuration into the live session.
pub fn run_app<P: HostPlugin + 'static>(
    session: DevSession,
    plugin: P,
    control: Option<DevControlReceiver>,
) -> Result<(), RunnerError> {
    run_app_with_factory(session, plugin_factory(plugin), control)
}

/// Like [`run_app`], but with a prepared [`HostFactory`] instead of a linked
/// plugin (ADR 024: the CLI's dynamic-plugin dev path reloads a dylib-backed
/// factory).
pub fn run_app_with_factory(
    session: DevSession,
    factory: HostFactory,
    control: Option<DevControlReceiver>,
) -> Result<(), RunnerError> {
    let mut config = session.disk;
    config.watch = session.watch;
    let bundle = config.load_bundle(session.argv)?;
    bundle.validate()?;
    let host = factory().map_err(|message| RunnerError::Startup(format!("plugin registration failed: {message}")))?;
    let (shared, entry_module) = Shared::prepare(&bundle, host)?;
    let application = gpui::Application::with_platform(crate::runner::platform(false)?).with_assets(shared.assets());
    let shared_for_run = shared.clone();
    application.run(move |cx| {
        shared_for_run.launch(cx, entry_module);
        if config.watch {
            shared_for_run.spawn_watcher(cx, config, factory, control);
        }
    });
    let code = shared.exit_code().unwrap_or(0);
    shared.run_exit_hooks(code);
    shared.teardown_native();
    match shared.take_fatal() {
        Some(message) => Err(RunnerError::Startup(message)),
        None => Ok(()),
    }
}

/// Run a disk project's test modules headlessly on the real host and prelude.
/// No GPUI platform is created (ADR 023).
pub fn run_tests<P: HostPlugin + 'static>(
    config: DiskConfig,
    argv: Vec<String>,
    plugin: P,
) -> Result<TestReport, RunnerError> {
    run_tests_with_filter(config, argv, plugin, None)
}

/// Like [`run_tests`], optionally selecting tests whose name or module path
/// contains `filter` (case-insensitive substring).
pub fn run_tests_with_filter<P: HostPlugin + 'static>(
    config: DiskConfig,
    argv: Vec<String>,
    plugin: P,
    filter: Option<&str>,
) -> Result<TestReport, RunnerError> {
    let bundle = config.load_bundle(argv)?;
    let host = plugin_factory(plugin)()
        .map_err(|message| RunnerError::Startup(format!("plugin registration failed: {message}")))?;
    testing::run_tests_with_filter(&bundle, host, filter)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    fn config() -> DiskConfig {
        DiskConfig {
            root: PathBuf::from("project"),
            name: "demo".to_owned(),
            entry: "src/main.js".to_owned(),
            includes: vec!["src/**".to_owned()],
            fs: None,
            storage: None,
            net: None,
            net_listen: None,
            process: None,
            modules: BTreeMap::new(),
            resolved_imports: Default::default(),
            package_roots: Vec::new(),
            node_env: crate::disk::DiskNodeEnv::Development,
            watch: true,
            native_assets: Vec::new(),
        }
    }

    #[test]
    fn control_channel_delivers_config_reloads() {
        let (sender, receiver) = control_channel();
        assert!(receiver.try_recv().is_none());
        let next = config();
        assert!(sender.reload(next.clone()));
        assert_eq!(receiver.try_recv(), Some(DevCommand::Reload(next)));
        assert!(receiver.try_recv().is_none());
    }

    #[test]
    fn control_sender_reports_a_closed_session() {
        let (sender, receiver) = control_channel();
        drop(receiver);
        assert!(!sender.reload(config()));
    }
}
