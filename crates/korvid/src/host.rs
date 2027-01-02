//! The host: one Slag context, the native bridge installed on
//! `globalThis.__korvid`, module resolution, event dispatch, the job pump and
//! the GPUI window registry. Slag and GPUI work runs on GPUI's UI thread; only
//! the network transport runs on a background worker (ADR 021).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress, Status};
use gpui::{
    AnyWindowHandle, App, AppContext, AsyncApp, Bounds, ClipboardItem, Context, Entity, FocusHandle, Pixels,
    Subscription, Window, WindowHandle, WindowOptions,
};
use slag::api::ModuleStatus;
use slag::{
    Context as JsContext, ErrorKind, FunctionCall, HostCallbacks, HostHooks, JsError, JsModule, JsObject, JsString,
    JsValue, JsxConfig, ModuleNamespacePhase, ModuleReplaceError, ModuleSourceKind, ModuleUpdate,
};

use crate::assets::Assets;
use crate::dgram::DgramManager;
use crate::disk::{self, DiskConfig};
use crate::dom_editor::DomEditorInput;
use crate::fs_watch::WatchManager;
use crate::host_builder::{HostBuilder, HostFactory, LaunchHook, NativeAssetsHook};
use crate::hot;
use crate::input::{InputSpec, TextInputState};
use crate::native::{NativeAssetKind, NativeAssets};
use crate::net::{self, FetchJob, FetchOutcome, NetTransport};
use crate::node_modules::NODE_MODULE_SOURCES;
use crate::options::{
    AppAction, BackgroundSpec, DEFAULT_HEIGHT, DEFAULT_WIDTH, ListScrollSpec, ListScrollStrategy, WindowAction,
    WindowOptionsSpec,
};
use crate::paths;
use crate::process::{
    FORK_ARGS_ENV, FORK_ENTRY_ENV, ForkInbound, ForkIpc, ProcessManager, SpawnRequest, authorize_spawn,
};
use crate::resolved::ResolvedImports;
use crate::runner::{Bundle, FileKind, FsCapability, NetCapability, ProcessCapability, RunnerError};
use crate::signals::SignalSubscription;
use crate::sockets::{SocketManager, TlsClientOptions};
use crate::stdin::StdinReader;
use crate::storage::{StorageArea, StorageState};
use crate::view::JsView;
use crate::workers::{SharedAttachment, WorkerManager};

/// The entity GPUI opens as a window root. With gpui-kit (ADR 029) the
/// `JsView` sits inside `gpui_base::Root`, which supplies the text selection
/// layer and overlay host.
#[cfg(feature = "kit")]
type WindowRoot = gpui_base::Root;
#[cfg(not(feature = "kit"))]
type WindowRoot = JsView;

/// Find the `JsView` inside a window handle, whether the root is a bare
/// `JsView` or a gpui-kit `Root` wrapping one. Fails while GPUI has the window
/// taken out of the app map during an update; callers that may run inside an
/// event handler use the view entity stored in [`WindowSlot`] instead.
fn window_js_view(handle: AnyWindowHandle, cx: &App) -> Option<Entity<JsView>> {
    if let Some(view) = handle.downcast::<JsView>() {
        return view.entity(cx).ok();
    }
    #[cfg(feature = "kit")]
    if let Some(root) = handle.downcast::<gpui_base::Root>() {
        let root = root.read(cx).ok()?;
        return root.view().clone().downcast::<JsView>().ok();
    }
    #[cfg(not(feature = "kit"))]
    let _ = cx;
    None
}

/// The `JsView` entity of a freshly opened window root.
fn root_js_view(handle: WindowHandle<WindowRoot>, cx: &App) -> Option<Entity<JsView>> {
    #[cfg(feature = "kit")]
    {
        handle
            .read(cx)
            .ok()
            .and_then(|root| root.view().clone().downcast::<JsView>().ok())
    }
    #[cfg(not(feature = "kit"))]
    {
        handle.entity(cx).ok()
    }
}

/// The first line of a compiled host-module placeholder module (ADR 015); the
/// runtime checks that each placeholder's specifier is registered by the host
/// plugin before launching.
const HOST_MODULE_MARKER: &str = "// korvid host module placeholder: ";

/// The `"korvid/test"` module: the test API installed by the prelude under a
/// hidden global, exposed as named ES module exports.
pub(crate) const TEST_MODULE_SOURCE: &str = include_str!("test_module.js");

/// The `"korvid/react"` module: the react-reconciler host config and window
/// bridge, with no React dependency of its own.
pub(crate) const REACT_MODULE_SOURCE: &str = include_str!("react_module.js");

/// The `"korvid/kit"` module: theme configuration for the gpui-kit layers
/// (ADR 029). Registered only when the `kit` feature is enabled.
#[cfg(feature = "kit")]
pub(crate) const KIT_MODULE_SOURCE: &str = include_str!("kit_module.js");

/// The `"korvid/dom"` module: the browser-facing DOM/CSS wrappers and globals
/// of the ADR 030 compatibility layer. Importing it is the opt-in boundary;
/// the host-side tree lives in [`crate::dom_host::DomHost`].
pub(crate) const DOM_MODULE_SOURCE: &str = include_str!("dom_module.js");

/// A headless app whose effects and jobs keep re-queueing without settling is a
/// runaway loop: fail the call instead of hanging the test process.
const MAX_HEADLESS_SETTLE_ROUNDS: usize = 100;

/// How long the animation-frame timer fallback waits when no GPUI frame is
/// available (about one frame at 60 Hz).
const ANIMATION_FRAME_FALLBACK: Duration = Duration::from_millis(16);

/// The origin of `performance.now()`: a monotonic host clock, started on the
/// first read so the value is independent of wall-clock changes.
static MONOTONIC_ORIGIN: OnceLock<Instant> = OnceLock::new();

fn monotonic_millis() -> f64 {
    MONOTONIC_ORIGIN.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0
}

fn merge_pump_delay(into: &mut Option<Duration>, candidate: Duration) {
    *into = Some(match *into {
        Some(current) => current.min(candidate),
        None => candidate,
    });
}

#[derive(Clone)]
pub(crate) struct Shared {
    inner: Rc<RefCell<SharedInner>>,
}

/// The realm behind a [`Shared`] handle. Dev reload replaces this value in
/// place so every `JsView` and host callback keeps one stable `Shared` while
/// the engine, host state and asset contents reset (ADR 016).
#[derive(Clone)]
struct SharedInner {
    engine: Rc<RefCell<JsContext>>,
    state: Rc<RefCell<HostState>>,
    assets: Assets,
    source_maps: BTreeMap<String, ts::SourceMap>,
    name: String,
    native_assets: NativeAssets,
}

/// The entry module a prepared host will run: source that must be evaluated,
/// or a module restored from a compiled program that is already evaluated.
pub(crate) enum PreparedEntry {
    Source(JsModule),
    Compiled(JsModule),
}

/// What a settled file change did: a Slag hot module update in place, or the
/// ADR 019 realm swap fallback.
pub(crate) enum ChangeOutcome {
    Hot,
    Reload,
}

enum HotAttempt {
    /// Modules were replaced and the prelude hot-apply handlers ran.
    Applied,
    /// The change is not hot-safe (or no handler is registered): the caller
    /// must run the full realm reload.
    Fallback(String),
    /// The hot-eligible batch failed while parsing, linking or evaluating new
    /// code; the live graph is unchanged and the error goes to the dev overlay.
    Error(String),
}

#[derive(Default)]
struct HostState {
    windows: HashMap<u64, WindowSlot>,
    pending_opens: Vec<PendingOpen>,
    actions: Vec<Action>,
    dirty: HashSet<u64>,
    next_ticket: u64,
    frame_requested: bool,
    frame_scheduled: bool,
    frame_epoch: u64,
    stop_propagation: bool,
    element_bounds: HashMap<u64, HashMap<String, ElementBounds>>,
    element_bounds_used: HashMap<u64, HashSet<String>>,
    measure_pending: HashSet<u64>,
    in_frame_window: Option<u64>,
    fatal: Option<String>,
    /// The last failed development reload, shown as an overlay while the old
    /// realm keeps running; cleared by the next successful reload.
    reload_error: Option<String>,
    quitting: bool,
    /// `process.exit` was called in this realm (ADR 032).
    exit_requested: bool,
    /// `process.exitCode` / `process.exit` exit status for this realm.
    exit_code: Option<i32>,
    /// `process.on('exit')` listeners have run for this realm.
    exit_hooks_ran: bool,
    /// Module names restored from a compiled program snapshot (fork resolution).
    compiled_modules: BTreeSet<String>,
    entry_path: String,
    argv: Vec<String>,
    clipboard: Option<String>,
    storage: StorageState,
    net: NetCapability,
    /// The effective listen policy; inherits `net` unless set explicitly.
    net_listen: NetCapability,
    /// Child-process spawning policy for `node:child_process` (ADR 032).
    process: ProcessCapability,
    /// Filesystem capability policy; gates `process.chdir`.
    fs: FsCapability,
    net_transport: Option<Arc<dyn NetTransport>>,
    next_fetch_id: u64,
    fetch_jobs: Vec<FetchJob>,
    active_fetches: HashSet<u64>,
    focus: HashMap<u64, HashMap<String, FocusEntry>>,
    focus_used: HashSet<String>,
    inputs: HashMap<u64, HashMap<String, Entity<TextInputState>>>,
    inputs_used: HashSet<String>,
    /// Stateful gpui-kit text fields (`Input`, `Textarea`), keyed by window
    /// and element id and carried across realm reloads like `inputs`.
    #[cfg(feature = "kit")]
    kit_fields: HashMap<u64, HashMap<String, crate::kit::fields::KitFieldSlot>>,
    /// Stateful gpui-kit selectors (`Select`, `Combobox`), carried across
    /// realm reloads like `kit_fields`.
    #[cfg(feature = "kit")]
    kit_selects: HashMap<u64, HashMap<String, crate::kit::select::KitSelectSlot>>,
    /// Stateful gpui-kit grids, carried across realm reloads like `kit_fields`.
    #[cfg(feature = "kit")]
    kit_grids: HashMap<u64, HashMap<String, crate::kit::grid::KitGridSlot>>,
    /// Stateful gpui-kit trees, carried across realm reloads like `kit_fields`.
    #[cfg(feature = "kit")]
    kit_trees: HashMap<u64, HashMap<String, crate::kit::tree::KitTreeSlot>>,
    /// Stateful gpui-kit docks, carried across realm reloads like `kit_fields`.
    #[cfg(feature = "kit")]
    kit_docks: HashMap<u64, HashMap<String, crate::kit::dock::KitDockSlot>>,
    #[cfg(feature = "kit")]
    kit_fields_used: HashSet<String>,
    list_scroll: HashMap<u64, HashMap<String, gpui::UniformListScrollHandle>>,
    scroll: HashMap<u64, HashMap<String, gpui::ScrollHandle>>,
    scroll_used: HashSet<String>,
    window_closed_subscription: Option<Subscription>,
    /// Windows from the previous realm waiting to be claimed by the new
    /// `main`'s `openWindow` calls in open order (ADR 016).
    reusable: Vec<AnyWindowHandle>,
    /// Host module specifiers, kept so hot updates can refresh the resolver
    /// with the new bundle's file set.
    host_modules: HashSet<String>,
    /// The realm's Node-API environment pointer once an addon is loaded.
    #[cfg_attr(not(feature = "napi8"), allow(dead_code))]
    napi_env: Option<usize>,
    /// The `korvid/kit` theme configuration, carried across realm reloads.
    #[cfg(feature = "kit")]
    kit_theme: crate::kit::KitThemeState,
    /// Open native zlib streams for `node:zlib` (deflate/inflate state kept
    /// across writes); realm-scoped, so a reload drops them.
    zlib_streams: HashMap<u64, ZlibState>,
    next_zlib_id: u64,
    /// Outbound TCP sockets for `node:net`; realm-scoped like the zlib
    /// streams, so dropping a reload closes every worker.
    sockets: SocketManager,
    /// UDP sockets for `node:dgram`; realm-scoped like TCP sockets.
    dgram: DgramManager,
    /// Filesystem watchers for `node:fs` `watch`; realm-scoped like sockets.
    fs_watch: WatchManager,
    /// Open file handles for `node:fs` descriptors and streams.
    fs_files: HashMap<u64, std::fs::File>,
    next_fs_fd: u64,
    /// The latest heap-statistics JSON snapshot for `node:v8`, refreshed
    /// outside JS callbacks because the engine is borrowed while JS runs.
    heap_stats_json: Option<String>,
    /// Worker threads for `node:worker_threads`; realm-scoped like sockets, so
    /// dropping a reload terminates every worker of the old realm.
    workers: WorkerManager,
    /// The files and capabilities worker realms are built from.
    worker_bundle: Option<Bundle>,
    /// Child processes for `node:child_process`; realm-scoped like sockets,
    /// so dropping a reload terminates non-detached children.
    processes: ProcessManager,
    /// Shared process-stdin delivery for `process.stdin` (ADR 032).
    stdin: StdinReader,
    /// OS signal listeners for `process.on('SIGINT')` and friends (ADR 032).
    signals: SignalSubscription,
    /// The parent IPC channel of a `fork` child process (ADR 032).
    fork_ipc: Option<ForkIpc>,
    /// The `"korvid/dom"` layer's retained tree (ADR 030): created by the
    /// first `dom*` bridge call, `None` for apps that never opt in.
    dom: Option<crate::dom_host::DomHost>,
    /// The GPUI input-handler entity of each window's DOM root, created
    /// lazily by `domView()` and reused across frames.
    dom_editor_inputs: HashMap<u64, Entity<DomEditorInput>>,
    /// The window-space origin of each window's DOM root (viewport coordinates
    /// are relative to it), updated on every prepaint.
    dom_view_origins: HashMap<u64, (f32, f32)>,
}

struct WindowSlot {
    handle: Option<AnyWindowHandle>,
    /// The window's `JsView` entity, created before the window opens so
    /// actions and notifications can reach it while GPUI has the window out of
    /// its map during event dispatch.
    view: Option<Entity<JsView>>,
    info: WindowInfo,
}

/// Laid-out element bounds in window coordinates, recorded during prepaint.
#[derive(Clone, Copy, Default)]
pub(crate) struct ElementBounds {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

impl ElementBounds {
    fn capture(bounds: Bounds<Pixels>) -> Self {
        Self {
            x: f32::from(bounds.origin.x),
            y: f32::from(bounds.origin.y),
            width: f32::from(bounds.size.width),
            height: f32::from(bounds.size.height),
        }
    }

    fn to_json(self) -> String {
        serde_json::json!({
            "origin": { "x": self.x, "y": self.y },
            "size": { "width": self.width, "height": self.height },
        })
        .to_string()
    }
}

/// Window state cached from the last look at the live `Window`, because the
/// JS handle getters run inside Slag callbacks without a `&mut App`.
#[derive(Clone, Default)]
pub(crate) struct WindowInfo {
    title: String,
    origin_x: f32,
    origin_y: f32,
    width: f32,
    height: f32,
    viewport_width: f32,
    viewport_height: f32,
    is_active: bool,
}

impl WindowInfo {
    fn capture(window: &Window) -> Self {
        let bounds = window.bounds();
        let viewport = window.viewport_size();
        Self {
            title: String::new(),
            origin_x: f32::from(bounds.origin.x),
            origin_y: f32::from(bounds.origin.y),
            width: f32::from(bounds.size.width),
            height: f32::from(bounds.size.height),
            viewport_width: f32::from(viewport.width),
            viewport_height: f32::from(viewport.height),
            is_active: window.is_window_active(),
        }
    }

    fn to_json(&self) -> String {
        serde_json::json!({
            "title": self.title.as_str(),
            "bounds": {
                "origin": { "x": self.origin_x, "y": self.origin_y },
                "size": { "width": self.width, "height": self.height },
            },
            "viewportSize": { "width": self.viewport_width, "height": self.viewport_height },
            "isActive": self.is_active,
        })
        .to_string()
    }
}

struct FocusEntry {
    handle: FocusHandle,
    subscriptions: Vec<Subscription>,
    focus_handler: Option<u64>,
    blur_handler: Option<u64>,
}

struct PendingOpen {
    window_id: u64,
    options: WindowOptionsSpec,
}

enum Action {
    Window {
        window_id: u64,
        action: WindowAction,
    },
    App(AppAction),
    #[cfg(feature = "kit")]
    KitTheme,
}

#[derive(Debug)]
pub(crate) struct ModuleResolver {
    pub(crate) host_modules: HashSet<String>,
    pub(crate) modules: BTreeMap<String, String>,
    pub(crate) resolved_imports: ResolvedImports,
    pub(crate) files: HashSet<String>,
}

impl HostHooks for ModuleResolver {
    fn resolve_imported_specifier(&self, specifier: &JsString, referrer: Option<&JsString>) -> Option<JsString> {
        let specifier = specifier.to_string_lossy();
        if paths::is_builtin_specifier(&specifier) {
            return Some(JsString::from_utf8(&specifier));
        }
        if let Some(target) = self.modules.get(&specifier) {
            return Some(JsString::from_utf8(target));
        }
        let referrer = referrer.map(JsString::to_string_lossy);
        if !specifier.starts_with('.')
            && !specifier.starts_with('/')
            && let Some(target) = self.resolved_imports.resolve(referrer.as_deref(), &specifier)
        {
            return Some(JsString::from_utf8(target));
        }
        if self.host_modules.contains(&specifier) {
            return Some(JsString::from_utf8(&specifier));
        }
        let resolved = paths::resolve_specifier(&specifier, referrer.as_deref(), |candidate| {
            self.files.contains(candidate)
        })?;
        Some(JsString::from_utf8(&resolved))
    }

    fn initialize_import_meta_object(&self, module: &JsModule, meta: &JsObject) -> Result<(), JsError> {
        let Some(name) = module.name() else {
            return Ok(());
        };
        if name.starts_with("node:") || name == "korvid" {
            meta.set("url", JsValue::string(name))?;
            return Ok(());
        }
        let url = std::env::current_dir()
            .ok()
            .and_then(|dir| url::Url::from_file_path(dir.join(name.as_str())).ok())
            .map_or_else(
                || format!("file:///{}", name.trim_start_matches('/')),
                |url| url.to_string(),
            );
        meta.set("url", JsValue::string(url))?;
        Ok(())
    }
}

/// `.jsx` and `.tsx` modules are parsed with Slag's classic React factory.
fn node_env_source(env: ts::NodeEnv) -> String {
    format!(
        r#"(() => {{
  let processObject = globalThis.process;
  if (processObject === undefined || processObject === null || (typeof processObject !== "object" && typeof processObject !== "function")) {{
    processObject = {{}};
    Object.defineProperty(globalThis, "process", {{ value: processObject, writable: true, enumerable: true, configurable: true }});
  }}
  let env = processObject.env;
  if (env === undefined || env === null || typeof env !== "object") {{
    env = {{}};
    Object.defineProperty(processObject, "env", {{ value: env, writable: true, enumerable: true, configurable: true }});
  }}
  Object.defineProperty(env, "NODE_ENV", {{ value: "{}", writable: true, enumerable: true, configurable: true }});
}})();"#,
        env.as_str()
    )
}

fn install_node_env(context: &mut JsContext, env: ts::NodeEnv) -> Result<(), RunnerError> {
    let source = node_env_source(env);
    context.eval(&source).map_err(|error| {
        RunnerError::Engine(format!(
            "cannot install process.env.NODE_ENV: {}",
            describe_js_error(context, &error)
        ))
    })?;
    Ok(())
}

fn jsx_config_for(path: &str) -> Option<slag::JsxConfig> {
    if path.to_ascii_lowercase().ends_with(".jsx") || ts::is_tsx_path(path) {
        JsxConfig::classic("React.createElement", "React.Fragment").ok()
    } else {
        None
    }
}

fn resolver_paths(bundle: &Bundle) -> HashSet<String> {
    let mut paths: HashSet<String> = bundle.files().iter().map(|file| file.path.clone()).collect();
    for native in bundle.native_assets() {
        if native.asset.kind == NativeAssetKind::NodeAddon {
            paths.insert(native.asset.path.clone());
        }
    }
    paths
}

/// The synthetic module a literal `.node` require resolves to. During a build
/// (when host stubs are active) it creates a holder object that the runtime
/// hydrates after restoring the snapshot; otherwise it loads the addon
/// directly through the host bridge.
fn addon_module_source(path: &str) -> String {
    let literal = serde_json::to_string(path).unwrap_or_else(|_| "\"\"".to_owned());
    format!(
        "const __korvid_addon_path = {literal};\nlet __korvid_addon;\nif (globalThis.__korvid_build_stubs_active === true) {{\n  __korvid_addon = {{}};\n  const __korvid_addon_holders = (globalThis.__korvid_addon_holders ??= Object.create(null));\n  __korvid_addon_holders[__korvid_addon_path] = __korvid_addon;\n}} else {{\n  __korvid_addon = globalThis.__korvid.napiLoad(__korvid_addon_path);\n}}\nexport default __korvid_addon;\n"
    )
}

fn add_module_source(context: &mut JsContext, path: &str, bytes: &[u8], kind: ModuleSourceKind) {
    match jsx_config_for(path) {
        Some(config) if kind == ModuleSourceKind::Js => {
            context.add_module_source_with_jsx(path, bytes, kind, &config);
        }
        _ => context.add_module_source(path, bytes, kind),
    }
}

impl Shared {
    /// Create the engine, install the bridge, the host extensions and the
    /// prelude, register the bundle's files and compile/link the entry module.
    /// Evaluation and `main(app)` happen inside GPUI's launch callback
    /// (`launch`). A compiled bundle restores its program snapshot instead of
    /// compiling the module graph (ADR 017).
    pub(crate) fn prepare(bundle: &Bundle, host: HostBuilder) -> Result<(Self, PreparedEntry), RunnerError> {
        Self::prepare_inner(bundle, host, false)
    }

    /// Like [`Shared::prepare`], but the entry is an explicit worker or fork
    /// module that may be un-evaluated inside a compiled program snapshot
    /// (ADR 032).
    pub(crate) fn prepare_entry(bundle: &Bundle, host: HostBuilder) -> Result<(Self, PreparedEntry), RunnerError> {
        Self::prepare_inner(bundle, host, true)
    }

    fn prepare_inner(bundle: &Bundle, host: HostBuilder, fork: bool) -> Result<(Self, PreparedEntry), RunnerError> {
        let injected_transport = host.net_transport.clone();
        let host_modules = host.module_specifiers();
        let file_paths = resolver_paths(bundle);
        let mut context = JsContext::new()
            .map_err(|error| RunnerError::Engine(format!("Slag context creation failed: {}", error.message)))?;
        // The Cranelift JIT hook: docs/cli.md's runner enables Slag's compiled
        // JS path, so hot certified bodies run as machine code instead of on
        // the bytecode interpreter (the JIT is a no-op for bodies it does not
        // certify).
        if let Err(error) = slag::install_jit(&mut context) {
            return Err(RunnerError::Engine(format!("Slag JIT install failed: {error}")));
        }
        context.set_host_callbacks(host_callbacks());
        context.set_host_hooks(Box::new(ModuleResolver {
            host_modules: host_modules.clone(),
            modules: bundle.modules().clone(),
            resolved_imports: bundle.resolved_imports().clone(),
            files: file_paths,
        }));
        match bundle.fs() {
            FsCapability::Full => context
                .install_fs()
                .map_err(|error| RunnerError::Capability(format!("fs: {}", error.message)))?,
            FsCapability::Disabled => {}
            FsCapability::Rooted(root) => context.install_fs_in(Some(root)).map_err(|error| {
                RunnerError::Capability(format!("fs rooted at `{}`: {}", root.display(), error.message))
            })?,
        }
        let engine = Rc::new(RefCell::new(context));
        let net_capability = bundle.net().clone();
        let net_listen_capability = bundle.net_listen().cloned().unwrap_or_else(|| net_capability.clone());
        let process_capability = bundle.process().clone();
        let net_transport = match (&injected_transport, &net_capability) {
            (Some(transport), _) => Some(transport.clone()),
            (None, NetCapability::Disabled) => None,
            (None, _) => Some(net::default_transport()),
        };
        let state = Rc::new(RefCell::new(HostState {
            entry_path: bundle.entry().to_owned(),
            argv: bundle.argv().to_vec(),
            storage: StorageState::load(bundle.storage().clone()),
            net: net_capability,
            net_listen: net_listen_capability,
            process: process_capability,
            fs: bundle.fs().clone(),
            net_transport,
            host_modules: host_modules.clone(),
            worker_bundle: Some(bundle.clone()),
            ..HostState::default()
        }));
        let source_maps = bundle.source_maps().clone();
        let shared = Self {
            inner: Rc::new(RefCell::new(SharedInner {
                engine: engine.clone(),
                state,
                assets: Assets::from_bundle(bundle),
                source_maps,
                name: bundle.name().to_owned(),
                native_assets: NativeAssets::new(bundle.name(), bundle.native_assets().to_vec()),
            })),
        };

        let mut context = engine.borrow_mut();
        if let Err(error) = install_bridge(&mut context, &shared) {
            return Err(RunnerError::Engine(format!(
                "native bridge installation failed: {}",
                error.message
            )));
        }
        for file in bundle.files() {
            add_module_source(&mut context, &file.path, &file.bytes, module_kind(file.kind));
        }
        if bundle.program().is_none() {
            for native in bundle.native_assets() {
                if native.asset.kind == NativeAssetKind::NodeAddon {
                    let source = addon_module_source(&native.asset.path);
                    context.add_module_source(&native.asset.path, source.as_bytes(), ModuleSourceKind::Js);
                }
            }
        }
        for (specifier, source) in NODE_MODULE_SOURCES {
            context.add_module_source(specifier, source.as_bytes(), ModuleSourceKind::Js);
        }
        for (specifier, source) in crate::adapters::ADAPTER_MODULE_SOURCES {
            context.add_module_source(specifier, source.as_bytes(), ModuleSourceKind::Js);
        }
        for (specifier, source) in crate::adapters::LOADER_MODULE_SOURCES {
            context.add_module_source(specifier, source.as_bytes(), ModuleSourceKind::Js);
        }
        for (specifier, source) in crate::adapters::bindings_shim_sources(bundle.resolved_imports()) {
            context.add_module_source(&specifier, source.as_bytes(), ModuleSourceKind::Js);
        }
        let registered_host_modules = host_modules;
        let (launch_hooks, native_assets_hooks) = install_host(&mut context, host)?;
        for hook in native_assets_hooks {
            hook(shared.native_assets())
                .map_err(|message| RunnerError::Host(format!("native assets hook failed: {message}")))?;
        }
        install_node_env(&mut context, bundle.node_env())?;
        if let Some(program) = bundle.program() {
            let restored = context
                .read_snapshot_with_modules(program)
                .map_err(|message| RunnerError::Engine(format!("compiled program restore failed: {message}")))?;
            let compiled_modules: BTreeSet<String> = restored.iter().filter_map(|module| module.name()).collect();
            for module in &restored {
                let is_host_placeholder = module
                    .as_api_module()
                    .source_text()
                    .is_some_and(|source| source.starts_with(HOST_MODULE_MARKER));
                if is_host_placeholder
                    && let Some(name) = module.name()
                    && !registered_host_modules.contains(&name)
                {
                    return Err(RunnerError::Host(format!(
                        "host module `{name}` is not registered by the host plugin"
                    )));
                }
            }
            for module in &restored {
                if let Some(name) = module.name() {
                    context.register_module(&name, module).map_err(|error| {
                        RunnerError::Engine(format!(
                            "compiled module `{name}` registration failed: {}",
                            describe_js_error(&mut context, &error)
                        ))
                    })?;
                }
            }
            for hook in launch_hooks {
                hook(&mut context).map_err(|message| RunnerError::Host(format!("launch hook failed: {message}")))?;
            }
            for native in bundle.native_assets() {
                if native.asset.kind != NativeAssetKind::NodeAddon {
                    continue;
                }
                let literal = serde_json::to_string(&native.asset.path)
                    .map_err(|error| RunnerError::Engine(format!("cannot encode addon path: {error}")))?;
                let script = format!(
                    "(() => {{ const holders = globalThis.__korvid_addon_holders; if (!holders) return; const holder = holders[{literal}]; if (!holder) return; const real = globalThis.__korvid.napiLoad({literal}); Object.defineProperties(holder, Object.getOwnPropertyDescriptors(real)); const proto = Object.getPrototypeOf(real); if (proto !== null && Object.getPrototypeOf(holder) !== proto) Object.setPrototypeOf(holder, proto); }})()"
                );
                context.eval(&script).map_err(|error| {
                    RunnerError::Engine(format!(
                        "native addon `{}` failed to load: {}",
                        native.asset.path,
                        describe_js_error(&mut context, &error)
                    ))
                })?;
            }
            // Listeners registered while modules evaluated at build time are
            // captured in the snapshot; bind them to this realm's signal thread.
            if let Err(error) = context.eval(
                "if (typeof globalThis.__korvid_process_signal_sync === \"function\") globalThis.__korvid_process_signal_sync();",
            ) {
                return Err(RunnerError::Engine(format!(
                    "compiled signal listeners failed to restore: {}",
                    describe_js_error(&mut context, &error)
                )));
            }
            shared.state().borrow_mut().compiled_modules = compiled_modules;
            if let Some(entry) = restored
                .into_iter()
                .find(|module| module.name().as_deref() == Some(bundle.entry()))
            {
                if !fork && entry.status() != ModuleStatus::Evaluated {
                    return Err(RunnerError::Entry(format!(
                        "compiled entry module `{}` is not evaluated ({:?})",
                        bundle.entry(),
                        entry.status()
                    )));
                }
                return Ok((shared, PreparedEntry::Compiled(entry)));
            }
            // An eval/data-URL worker entry is compiled at runtime and is not
            // part of the compiled program snapshot; compile it into the
            // restored realm instead.
            if let Some(file) = bundle
                .files()
                .iter()
                .find(|file| file.path == bundle.entry() && file.kind == FileKind::Js)
            {
                let source = std::str::from_utf8(&file.bytes).map_err(|error| {
                    RunnerError::Entry(format!("worker entry `{}` is not UTF-8: {error}", bundle.entry()))
                })?;
                let compiled = context.compile_module(bundle.entry(), Some(bundle.entry()), source);
                let module = match compiled {
                    Ok(module) => module,
                    Err(error) => {
                        return Err(RunnerError::Entry(format!(
                            "entry module `{}`: {}",
                            bundle.entry(),
                            describe_module_error(&mut context, &error, Some(source), None)
                        )));
                    }
                };
                if let Err(error) = context.register_module(bundle.entry(), &module) {
                    return Err(RunnerError::Entry(format!(
                        "entry module `{}`: {}",
                        bundle.entry(),
                        describe_module_error(&mut context, &error, Some(source), None)
                    )));
                }
                if let Err(error) = context.instantiate_module(&module) {
                    return Err(RunnerError::Entry(format!(
                        "entry module `{}` failed to link: {}",
                        bundle.entry(),
                        describe_module_error(&mut context, &error, Some(source), None)
                    )));
                }
                return Ok((shared, PreparedEntry::Source(module)));
            }
            return Err(RunnerError::Entry(format!(
                "compiled program does not contain entry module `{}`",
                bundle.entry()
            )));
        }
        let prelude_source = crate::prelude_source::prelude_source();
        let compiled = context.compile_module("korvid", Some("korvid"), prelude_source);
        let prelude = match compiled {
            Ok(module) => module,
            Err(error) => {
                return Err(RunnerError::Engine(format!(
                    "prelude compile failed: {}",
                    describe_js_error(&mut context, &error)
                )));
            }
        };
        if let Err(error) = context.register_module("korvid", &prelude) {
            return Err(RunnerError::Engine(format!(
                "prelude registration failed: {}",
                describe_js_error(&mut context, &error)
            )));
        }
        if let Err(error) = context.instantiate_module(&prelude) {
            return Err(RunnerError::Engine(format!(
                "prelude linking failed: {}",
                describe_js_error(&mut context, &error)
            )));
        }
        if let Err(error) = context.evaluate_module(&prelude) {
            return Err(RunnerError::Engine(format!(
                "prelude evaluation failed: {}",
                describe_js_error(&mut context, &error)
            )));
        }
        context.add_module_source("korvid/test", TEST_MODULE_SOURCE.as_bytes(), ModuleSourceKind::Js);
        context.add_module_source("korvid/react", REACT_MODULE_SOURCE.as_bytes(), ModuleSourceKind::Js);
        context.add_module_source("korvid/dom", DOM_MODULE_SOURCE.as_bytes(), ModuleSourceKind::Js);
        #[cfg(feature = "kit")]
        context.add_module_source("korvid/kit", KIT_MODULE_SOURCE.as_bytes(), ModuleSourceKind::Js);
        for hook in launch_hooks {
            hook(&mut context).map_err(|message| RunnerError::Host(format!("launch hook failed: {message}")))?;
        }

        let entry = bundle
            .files()
            .iter()
            .find(|file| file.path == bundle.entry())
            .ok_or_else(|| RunnerError::InvalidBundle(format!("entry `{}` is not in the bundle", bundle.entry())))?;
        let entry_source = std::str::from_utf8(&entry.bytes)
            .map_err(|error| RunnerError::Entry(format!("entry module `{}` is not UTF-8: {error}", bundle.entry())))?;

        let entry_map = bundle.source_map(bundle.entry());
        let compiled = context.compile_module(bundle.entry(), Some(bundle.entry()), entry_source);
        let module = match compiled {
            Ok(module) => module,
            Err(error) => {
                return Err(RunnerError::Entry(format!(
                    "entry module `{}`: {}",
                    bundle.entry(),
                    describe_module_error(&mut context, &error, Some(entry_source), entry_map)
                )));
            }
        };
        if let Err(error) = context.register_module(bundle.entry(), &module) {
            return Err(RunnerError::Entry(format!(
                "entry module `{}`: {}",
                bundle.entry(),
                describe_module_error(&mut context, &error, Some(entry_source), entry_map)
            )));
        }
        if let Err(error) = context.instantiate_module(&module) {
            return Err(RunnerError::Entry(format!(
                "entry module `{}` failed to link: {}",
                bundle.entry(),
                describe_module_error(&mut context, &error, Some(entry_source), entry_map)
            )));
        }
        Ok((shared, PreparedEntry::Source(module)))
    }

    /// Compile, link and evaluate a snapshot module by path. Used by the
    /// headless test runner for `*.test.js` modules (the app entry's `main` is
    /// never called in test mode).
    pub(crate) fn evaluate_module_source(&self, path: &str, source: &str) -> Result<(), String> {
        let map = self.inner.borrow().source_maps.get(path).cloned();
        let engine_rc = self.engine();
        let mut engine = engine_rc.borrow_mut();
        engine.set_jsx_config(jsx_config_for(path));
        let compiled = engine.compile_module(path, Some(path), source);
        engine.set_jsx_config(None);
        let module = match compiled {
            Ok(module) => module,
            Err(error) => {
                return Err(format!(
                    "test module `{path}`: {}",
                    describe_module_error(&mut engine, &error, Some(source), map.as_ref())
                ));
            }
        };
        if let Err(error) = engine.register_module(path, &module) {
            return Err(format!(
                "test module `{path}`: {}",
                describe_module_error(&mut engine, &error, Some(source), map.as_ref())
            ));
        }
        if let Err(error) = engine.instantiate_module(&module) {
            return Err(format!(
                "test module `{path}` failed to link: {}",
                describe_module_error(&mut engine, &error, Some(source), map.as_ref())
            ));
        }
        if let Err(error) = engine.evaluate_module(&module) {
            return Err(format!(
                "test module `{path}` failed to evaluate: {}",
                describe_module_error(&mut engine, &error, Some(source), map.as_ref())
            ));
        }
        match module.status() {
            ModuleStatus::Evaluated => Ok(()),
            ModuleStatus::Errored => {
                let message = match module.exception() {
                    Some(value) => engine.describe_thrown(&JsValue::from(value)),
                    None => "module evaluation failed".to_owned(),
                };
                Err(format!("test module `{path}` failed to evaluate: {message}"))
            }
            status => Err(format!("test module `{path}` did not finish evaluating ({status:?})")),
        }
    }

    /// Evaluate the entry module, fetch its default export and call
    /// `main(app)` inside GPUI's launch callback. Startup failures are logged,
    /// stored and quit the application; `runner::run` returns them afterwards.
    pub(crate) fn launch(&self, cx: &mut App, entry: PreparedEntry) {
        #[cfg(feature = "kit")]
        {
            crate::kit::ensure_init(cx);
            self.kit_seed_system_appearance(cx);
        }
        self.install_window_closed_observer(cx);
        self.sync_app_state(cx);
        if let Err(message) = self.run_main(entry) {
            self.fail_startup(cx, message);
            return;
        }
        self.process_effects_app(cx);
        self.close_unused_reusable(cx);
    }

    fn run_main(&self, entry: PreparedEntry) -> Result<(), String> {
        let main = self.entry_main(entry)?;
        if let Err(error) = self.call_global("__korvid_run_main", &[main]) {
            return Err(format!("main(app) failed: {error}"));
        }
        Ok(())
    }

    /// Replace the live realm with a fresh disk-backed realm (ADR 016). A
    /// failed load, compile, evaluation or `main(app)` leaves the previous
    /// realm untouched and records the error for the dev overlay; on success
    /// windows are reused by open order, any window the new `main` did not
    /// open is closed, and the overlay is cleared.
    pub(crate) fn reload(&self, cx: &mut App, config: &DiskConfig, factory: &HostFactory) -> Result<(), String> {
        let outcome = self.reload_realm(cx, config, factory);
        match &outcome {
            Ok(()) => self.set_reload_error(cx, None),
            Err(message) => self.set_reload_error(cx, Some(message.clone())),
        }
        outcome
    }

    /// Apply one settled batch of file changes from the dev watcher: try a
    /// Slag module hot update when the realm registered a hot-apply handler
    /// (ADR 022), and fall back to the ADR 019 realm swap for everything that
    /// is not hot-safe.
    pub(crate) fn apply_changes(
        &self,
        cx: &mut App,
        config: &DiskConfig,
        factory: &HostFactory,
        changed: &[String],
    ) -> Result<ChangeOutcome, String> {
        match self.try_hot_update(changed, config) {
            HotAttempt::Applied => {
                self.set_reload_error(cx, None);
                self.timer_tick(cx);
                Ok(ChangeOutcome::Hot)
            }
            HotAttempt::Error(message) => {
                self.set_reload_error(cx, Some(message.clone()));
                Err(message)
            }
            HotAttempt::Fallback(_reason) => {
                self.reload(cx, config, factory)?;
                Ok(ChangeOutcome::Reload)
            }
        }
    }

    fn hot_module_ids(&self, entry_point: &str) -> Result<HashSet<String>, String> {
        let value = self.call_global(entry_point, &[])?;
        let text = value
            .as_string()
            .ok_or_else(|| format!("{entry_point}: returned a non-string"))?;
        let ids: Vec<String> =
            serde_json::from_str(&text).map_err(|error| format!("{entry_point}: invalid module id list: {error}"))?;
        Ok(ids.into_iter().collect())
    }

    /// Attempt a development module hot replacement for `changed` paths.
    /// Returns `Applied` only after the Slag batch commits and the prelude
    /// hot-apply entry point succeeds.
    fn try_hot_update(&self, changed: &[String], config: &DiskConfig) -> HotAttempt {
        let active = match self.call_global("__korvid_hot_active", &[]) {
            Ok(value) => value.as_boolean().unwrap_or(false),
            Err(_) => return HotAttempt::Fallback("hot hooks are not installed".to_owned()),
        };
        if !active {
            return HotAttempt::Fallback("no hot-apply handler is registered".to_owned());
        }
        let boundaries = match self.hot_module_ids("__korvid_hot_boundaries") {
            Ok(ids) => ids,
            Err(reason) => return HotAttempt::Fallback(reason),
        };
        let stable = match self.hot_module_ids("__korvid_hot_stable_modules") {
            Ok(ids) => ids,
            Err(reason) => return HotAttempt::Fallback(reason),
        };
        let argv = self.state().borrow().argv.clone();
        let bundle = match config.load_bundle(argv) {
            Ok(bundle) => bundle,
            Err(_) => return HotAttempt::Fallback("the project bundle could not be read".to_owned()),
        };
        let files: HashMap<&str, _> = bundle.files().iter().map(|file| (file.path.as_str(), file)).collect();
        for path in changed {
            let Some(file) = files.get(path.as_str()) else {
                return HotAttempt::Fallback(format!("changed path `{path}` is not in the project bundle"));
            };
            if file.kind != FileKind::Js {
                return HotAttempt::Fallback(format!("changed path `{path}` is not a JavaScript module"));
            }
        }
        let entry = config.entry.clone();
        let host_modules = self.state().borrow().host_modules.clone();
        let staging = {
            let engine_rc = self.engine();
            let mut engine = engine_rc.borrow_mut();
            (|| -> Result<(), HotAttempt> {
                let plan = hot::plan_hot_update(&mut engine, &entry, changed, &boundaries, &stable)
                    .map_err(HotAttempt::Fallback)?;
                let mut updates = Vec::with_capacity(plan.modules.len());
                for module in &plan.modules {
                    let Some(file) = files.get(module.as_str()) else {
                        return Err(HotAttempt::Fallback(format!(
                            "hot module `{module}` is not in the project bundle"
                        )));
                    };
                    if file.kind != FileKind::Js {
                        return Err(HotAttempt::Fallback(format!(
                            "hot module `{module}` is not a JavaScript module"
                        )));
                    }
                    let source = std::str::from_utf8(&file.bytes)
                        .map_err(|_| HotAttempt::Fallback(format!("hot module `{module}` is not UTF-8")))?;
                    updates.push(ModuleUpdate::new(module.clone(), source));
                }

                // Keep the old source of every loaded module in the batch so a
                // failed staged evaluation can restore the host source table
                // the live graph's future imports resolve through.
                let loaded = engine.loaded_modules().map_err(HotAttempt::Fallback)?;
                let mut old_sources = Vec::new();
                for module in loaded {
                    let Some(name) = module.name() else {
                        continue;
                    };
                    if !plan.modules.contains(&name) {
                        continue;
                    }
                    if let Some(source) = module.as_api_module().source_text() {
                        old_sources.push((name, source));
                    }
                }

                let file_paths = resolver_paths(&bundle);
                engine.set_host_hooks(Box::new(ModuleResolver {
                    host_modules: host_modules.clone(),
                    modules: bundle.modules().clone(),
                    resolved_imports: bundle.resolved_imports().clone(),
                    files: file_paths,
                }));
                for file in bundle.files() {
                    add_module_source(&mut engine, &file.path, &file.bytes, module_kind(file.kind));
                }

                match engine.replace_modules(&updates) {
                    Ok(()) => Ok(()),
                    Err(ModuleReplaceError::Js { specifier, error }) => {
                        let source = files
                            .get(specifier.as_str())
                            .and_then(|file| std::str::from_utf8(&file.bytes).ok());
                        let map = bundle.source_map(&specifier);
                        let message = format!(
                            "{specifier}: {}",
                            describe_module_error(&mut engine, &error, source, map)
                        );
                        for (name, source) in &old_sources {
                            add_module_source(&mut engine, name, source.as_bytes(), ModuleSourceKind::Js);
                        }
                        Err(HotAttempt::Error(message))
                    }
                    Err(ModuleReplaceError::IncompatibleExports { specifier, reason }) => Err(HotAttempt::Fallback(
                        format!("incompatible exports in `{specifier}`: {reason}"),
                    )),
                    Err(ModuleReplaceError::UnsupportedModule { specifier, reason }) => Err(HotAttempt::Fallback(
                        format!("module `{specifier}` cannot be hot-replaced: {reason}"),
                    )),
                    Err(ModuleReplaceError::UnknownModule { specifier }) => {
                        Err(HotAttempt::Fallback(format!("module `{specifier}` is not loaded")))
                    }
                }
            })()
        };
        if let Err(attempt) = staging {
            return attempt;
        }
        match self.call_global("__korvid_hot_apply", &[]) {
            Ok(_) => HotAttempt::Applied,
            Err(error) => HotAttempt::Error(error),
        }
    }

    fn reload_realm(&self, cx: &mut App, config: &DiskConfig, factory: &HostFactory) -> Result<(), String> {
        let argv: Vec<String> = std::env::args_os()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect();
        let bundle = config.load_bundle(argv).map_err(|error| error.to_string())?;
        bundle.validate().map_err(|error| error.to_string())?;
        let host = factory().map_err(|message| format!("host plugin registration failed: {message}"))?;
        let snapshot = match self.call_global("__korvid_hot_export", &[]) {
            Ok(value) => match value.as_string() {
                Some(text) => Some(text),
                None => {
                    eprintln!("korvid: hot state export returned a non-string");
                    None
                }
            },
            Err(error) => {
                eprintln!("korvid: hot state export failed: {error}");
                None
            }
        };
        let (new_shared, entry) = Shared::prepare(&bundle, host).map_err(|error| error.to_string())?;
        #[cfg(feature = "kit")]
        self.copy_kit_theme(&new_shared);
        if let Some(snapshot) = snapshot {
            new_shared
                .call_global("__korvid_hot_import", &[JsValue::string(snapshot)])
                .map_err(|error| format!("hot state restore failed: {error}"))?;
        }
        new_shared.run_main(entry)?;
        let opened_windows: Vec<u64> = {
            let state = new_shared.state();
            let state = state.borrow();
            state.pending_opens.iter().map(|open| open.window_id).collect()
        };
        if let Err(error) = new_shared.call_global(
            "__korvid_hot_prune_windows",
            &[JsValue::string(serde_json::json!(opened_windows).to_string())],
        ) {
            eprintln!("korvid: hot window pruning failed: {error}");
        }
        if let Err(error) = self.call_global("__korvid_hot_teardown", &[]) {
            eprintln!("korvid: hot teardown failed: {error}");
        }
        self.commit_reload(cx, &new_shared);
        Ok(())
    }

    pub(crate) fn teardown_native(&self) {
        let state_rc = self.state();
        let pointer = state_rc.borrow_mut().napi_env.take();
        #[cfg(feature = "napi8")]
        if let Some(pointer) = pointer {
            crate::napi::destroy_env(pointer);
        }
        #[cfg(not(feature = "napi8"))]
        let _ = pointer;
        // The bridge closures hold `Shared` inside the engine, so the realm is
        // not reclaimed by refcounting; release realm-scoped resources here.
        let (fork_ipc, processes, workers, sockets, dgram, fs_watch, fs_files, stdin, signals, dom) = {
            let mut state = state_rc.borrow_mut();
            (
                state.fork_ipc.take(),
                std::mem::take(&mut state.processes),
                std::mem::take(&mut state.workers),
                std::mem::take(&mut state.sockets),
                std::mem::take(&mut state.dgram),
                std::mem::take(&mut state.fs_watch),
                std::mem::take(&mut state.fs_files),
                std::mem::take(&mut state.stdin),
                std::mem::take(&mut state.signals),
                state.dom.take(),
            )
        };
        drop(fork_ipc);
        drop(stdin);
        drop(signals);
        drop(dom);
        drop(processes);
        drop(workers);
        drop(sockets);
        drop(dgram);
        drop(fs_watch);
        drop(fs_files);
    }

    /// Bound this realm's accounted heap; a collection that cannot get under
    /// the ceiling terminates execution (the engine's out-of-memory).
    pub(crate) fn set_heap_limit(&self, bytes: usize) {
        let engine_rc = self.engine();
        let mut engine = engine_rc.borrow_mut();
        engine.set_max_old_space(bytes);
    }

    /// Set this realm's young generation byte ceiling: minor collections pace
    /// from `bytes` instead of the default 16 MiB (`resourceLimits`'
    /// `maxYoungGenerationSizeMb`). Exceeding it paces a minor collection, not
    /// an out-of-memory.
    pub(crate) fn set_young_generation_limit(&self, bytes: usize) {
        let engine_rc = self.engine();
        let mut engine = engine_rc.borrow_mut();
        engine.set_max_young_space(bytes);
    }

    /// Set this realm's `[[CanBlock]]`: whether `Atomics.wait` may suspend it
    /// on a shared buffer. Worker realms run on their own OS thread and may
    /// block; the main realm may not (ADR 032).
    pub(crate) fn set_can_block(&self, can_block: bool) {
        let engine_rc = self.engine();
        let mut engine = engine_rc.borrow_mut();
        engine.set_can_block(can_block);
    }

    /// Give a worker realm its own manager over the process-wide port hub.
    pub(crate) fn set_worker_manager(&self, manager: WorkerManager) {
        self.state().borrow_mut().workers = manager;
    }

    /// The code a fork child or worker realm should exit with when
    /// `process.exit()` was called.
    pub(crate) fn requested_exit(&self) -> Option<i32> {
        let state_rc = self.state();
        let state = state_rc.borrow();
        state.exit_requested.then_some(state.exit_code.unwrap_or(0))
    }

    /// The current `process.exitCode` value, if any: a code passed to
    /// `process.exit` or the value assigned to `process.exitCode` in JS.
    pub(crate) fn exit_code(&self) -> Option<i32> {
        let stored = self.state().borrow().exit_code;
        if stored.is_some() {
            return stored;
        }
        let value = self.call_global("__korvid_process_exit_code", &[]).ok()?;
        value
            .as_number()
            .filter(|number| number.is_finite())
            .map(|number| number.trunc() as i32)
    }

    /// Run `process.on('exit')` listeners once with `code` when a realm
    /// finishes (ADR 032). Listener errors are reported, not fatal.
    pub(crate) fn run_exit_hooks(&self, code: i32) {
        let should_run = {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            if state.exit_hooks_ran {
                false
            } else {
                state.exit_hooks_ran = true;
                true
            }
        };
        if !should_run {
            return;
        }
        if let Err(error) = self.call_global("__korvid_process_exit_event", &[JsValue::number(f64::from(code))]) {
            eprintln!("korvid: process exit hook error: {error}");
        }
    }

    pub(crate) fn set_fork_ipc(&self, ipc: ForkIpc) {
        self.state().borrow_mut().fork_ipc = Some(ipc);
    }

    /// Install `process.send`/`connected`/`channel`/`disconnect` on a fork
    /// child's `process` object. Called after the prelude and before the fork
    /// entry module evaluates.
    pub(crate) fn install_fork_globals(&self) -> Result<(), String> {
        let script = r#"(() => {
  const processObject = globalThis.process;
  const native = globalThis.__korvid;
  if (!processObject || !native) return;
  Object.defineProperty(processObject, "connected", {
    get: function () { return native.ipcConnected() === true; },
    enumerable: true,
    configurable: true,
  });
  Object.defineProperty(processObject, "channel", {
    value: {
      ref: function () { native.ipcRef(true); return this; },
      unref: function () { native.ipcRef(false); return this; },
    },
    enumerable: true,
    configurable: true,
  });
  Object.defineProperty(processObject, "send", {
    value: function send(message, sendHandle, options, callback) {
      const cb = typeof sendHandle === "function" ? sendHandle : typeof options === "function" ? options : typeof callback === "function" ? callback : null;
      if (sendHandle !== undefined && sendHandle !== null) {
        const error = new Error("Sending handles (net.Socket/net.Server) over fork IPC is not supported");
        error.code = "ERR_INVALID_HANDLE_TYPE";
        if (cb !== null) {
          Promise.resolve().then(function () { cb(error); });
          return false;
        }
        throw error;
      }
      let encoded;
      try {
        encoded = JSON.stringify(globalThis.__korvid_clone_encode(message, []));
      } catch (error) {
        if (cb !== null) {
          Promise.resolve().then(function () { cb(error); });
          return false;
        }
        throw error;
      }
      const accepted = native.ipcSend(encoded) === true;
      if (cb !== null) {
        const error = accepted ? null : new Error("process.send: channel closed");
        Promise.resolve().then(function () { cb(error); });
      }
      return accepted;
    },
    writable: true,
    enumerable: true,
    configurable: true,
  });
  Object.defineProperty(processObject, "disconnect", {
    value: function disconnect() { native.ipcDisconnect(); },
    writable: true,
    enumerable: true,
    configurable: true,
  });
})();"#;
        let engine_rc = self.engine();
        let mut engine = engine_rc.borrow_mut();
        engine
            .eval(script)
            .map(|_| ())
            .map_err(|error| format!("fork globals: {}", describe_js_error(&mut engine, &error)))
    }

    /// One fork-child pump turn: IPC messages/disconnect, queued process/socket
    /// events, fetches and promise/timer jobs.
    pub(crate) fn pump_fork_realm(&self) -> Result<(), String> {
        let inbound = {
            let state_rc = self.state();
            let state = state_rc.borrow();
            state.fork_ipc.as_ref().map(ForkIpc::take_inbound).unwrap_or_default()
        };
        for event in inbound {
            match event {
                ForkInbound::Message(data) => {
                    self.call_global("__korvid_process_message", &[JsValue::string(data)])?;
                }
                ForkInbound::Disconnect => {
                    self.call_global("__korvid_process_disconnect", &[])?;
                }
            }
        }
        self.process_effects_headless()
    }

    /// Whether a fork child still has work, and the delay until the next timer
    /// or socket/process poll drain.
    pub(crate) fn fork_realm_status(&self) -> (bool, Option<Duration>) {
        let mut active = false;
        let mut delay: Option<Duration> = None;
        {
            let engine_rc = self.engine();
            let engine = engine_rc.borrow();
            if let Some(milliseconds) = engine.next_timeout_ms() {
                active = true;
                let milliseconds = if milliseconds.is_finite() {
                    milliseconds.clamp(0.0, 86_400_000.0)
                } else {
                    0.0
                };
                merge_pump_delay(&mut delay, Duration::from_secs_f64(milliseconds / 1000.0));
            }
        }
        {
            let state_rc = self.state();
            let state = state_rc.borrow();
            if state.sockets.has_active() {
                active = true;
                merge_pump_delay(&mut delay, Duration::from_millis(10));
            }
            if state.dgram.has_active() {
                active = true;
                merge_pump_delay(&mut delay, Duration::from_millis(10));
            }
            if state.fs_watch.has_active() {
                active = true;
                merge_pump_delay(&mut delay, Duration::from_millis(10));
            }
            if state.processes.has_active() {
                active = true;
                merge_pump_delay(&mut delay, Duration::from_millis(10));
            }
            if state.workers.has_active() {
                active = true;
            }
            if state.stdin.has_pending() {
                active = true;
                merge_pump_delay(&mut delay, Duration::from_millis(10));
            }
            if state.signals.has_listeners() {
                active = true;
                merge_pump_delay(&mut delay, Duration::from_millis(10));
            }
            if !state.pending_opens.is_empty() || !state.actions.is_empty() || !state.fetch_jobs.is_empty() {
                active = true;
                merge_pump_delay(&mut delay, Duration::from_millis(10));
            }
            if let Some(ipc) = state.fork_ipc.as_ref() {
                if ipc.has_inbound() {
                    active = true;
                    merge_pump_delay(&mut delay, Duration::ZERO);
                }
                if ipc.connected() && ipc.is_refed() {
                    active = true;
                }
            }
        }
        (active, delay)
    }

    pub(crate) fn wait_fork_inbound(&self, timeout: Duration) {
        let state_rc = self.state();
        let state = state_rc.borrow();
        if let Some(ipc) = state.fork_ipc.as_ref() {
            ipc.wait_timeout(timeout);
        }
    }

    /// Expose the worker identity and `workerData` clone to the worker's
    /// prelude and `node:worker_threads` module before the entry evaluates.
    pub(crate) fn install_worker_globals(
        &self,
        worker_id: u64,
        parent_port_id: u64,
        worker_data_json: &str,
        shared_attachments: &[SharedAttachment],
    ) -> Result<(), String> {
        let data_literal = serde_json::to_string(worker_data_json)
            .map_err(|error| format!("workerData: cannot encode value: {error}"))?;
        let script = format!(
            "globalThis.__korvid_worker_id = {worker_id};\nglobalThis.__korvid_worker_parent_port = {parent_port_id};\nglobalThis.__korvid_worker_data_json = {data_literal};\nif (typeof globalThis.__korvid_worker_threads_refresh === \"function\") globalThis.__korvid_worker_threads_refresh();"
        );
        let engine_rc = self.engine();
        let mut engine = engine_rc.borrow_mut();
        // The shared buffers must be installed before the script runs: the
        // refresh it calls decodes `workerData` right away, resolving its
        // `["S", i]` tags against this array. Always set it (empty when there
        // are no attachments) so JS can rely on its presence.
        let mut values = Vec::with_capacity(shared_attachments.len());
        for attachment in shared_attachments {
            let value = engine
                .shared_array_buffer_from_shared(attachment.block.clone(), attachment.byte_length)
                .map_err(|error| format!("workerData: {}", describe_js_error(&mut engine, &error)))?;
            values.push(value);
        }
        let shared_array = engine
            .create_array(&values)
            .map_err(|error| format!("workerData: {}", describe_js_error(&mut engine, &error)))?;
        engine
            .set_global("__korvid_worker_data_shared", shared_array)
            .map_err(|error| format!("workerData: {}", describe_js_error(&mut engine, &error)))?;
        engine
            .eval(&script)
            .map(|_| ())
            .map_err(|error| format!("worker globals: {}", describe_js_error(&mut engine, &error)))
    }

    /// Evaluate a prepared worker entry module (the main app calls its default
    /// export instead).
    pub(crate) fn evaluate_prepared(&self, entry: PreparedEntry) -> Result<(), String> {
        let engine_rc = self.engine();
        let mut engine = engine_rc.borrow_mut();
        self.state().borrow_mut().heap_stats_json = Some(v8_heap_statistics_json(&engine));
        match entry {
            PreparedEntry::Source(module) => {
                if let Err(error) = engine.evaluate_module(&module) {
                    return Err(format!(
                        "entry module failed to evaluate: {}",
                        describe_js_error(&mut engine, &error)
                    ));
                }
                match module.status() {
                    ModuleStatus::Evaluated => Ok(()),
                    ModuleStatus::Errored => {
                        let message = match module.exception() {
                            Some(value) => engine.describe_thrown(&JsValue::from(value)),
                            None => "module evaluation failed".to_owned(),
                        };
                        Err(format!("entry module failed to evaluate: {message}"))
                    }
                    status => Err(format!("entry module did not finish evaluating ({status:?})")),
                }
            }
            PreparedEntry::Compiled(module) => {
                if module.status() == ModuleStatus::Uninstantiated
                    && let Err(error) = engine.instantiate_module(&module)
                {
                    return Err(format!(
                        "compiled entry module failed to link: {}",
                        describe_js_error(&mut engine, &error)
                    ));
                }
                if module.status() != ModuleStatus::Evaluated
                    && let Err(error) = engine.evaluate_module(&module)
                {
                    return Err(format!(
                        "compiled entry module failed to evaluate: {}",
                        describe_js_error(&mut engine, &error)
                    ));
                }
                match module.status() {
                    ModuleStatus::Evaluated => Ok(()),
                    ModuleStatus::Errored => {
                        let message = match module.exception() {
                            Some(value) => engine.describe_thrown(&JsValue::from(value)),
                            None => "module evaluation failed".to_owned(),
                        };
                        Err(format!("compiled entry module failed to evaluate: {message}"))
                    }
                    status => Err(format!("compiled entry module is not evaluated ({status:?})")),
                }
            }
        }
    }

    /// One worker-realm pump turn: animation callbacks, queued worker and
    /// socket events, fetches and promise/timer jobs.
    pub(crate) fn pump_worker_realm(&self) -> Result<(), String> {
        self.run_animation_frame_headless()?;
        self.process_effects_headless()
    }

    /// Whether the worker realm still has work, and the delay until the next
    /// timer or socket poll drain.
    pub(crate) fn worker_realm_status(&self) -> (bool, Option<Duration>) {
        let mut active = false;
        let mut delay: Option<Duration> = None;
        {
            let engine_rc = self.engine();
            let engine = engine_rc.borrow();
            if let Some(milliseconds) = engine.next_timeout_ms() {
                active = true;
                let milliseconds = if milliseconds.is_finite() {
                    milliseconds.clamp(0.0, 86_400_000.0)
                } else {
                    0.0
                };
                merge_pump_delay(&mut delay, Duration::from_secs_f64(milliseconds / 1000.0));
            }
        }
        {
            let state_rc = self.state();
            let state = state_rc.borrow();
            if state.sockets.has_active() {
                active = true;
                merge_pump_delay(&mut delay, Duration::from_millis(10));
            }
            if state.dgram.has_active() {
                active = true;
                merge_pump_delay(&mut delay, Duration::from_millis(10));
            }
            if state.fs_watch.has_active() {
                active = true;
                merge_pump_delay(&mut delay, Duration::from_millis(10));
            }
            if state.processes.has_active() {
                active = true;
                merge_pump_delay(&mut delay, Duration::from_millis(10));
            }
            if state.workers.has_active() {
                active = true;
            }
            if state.stdin.has_pending() {
                active = true;
                merge_pump_delay(&mut delay, Duration::from_millis(10));
            }
            if state.signals.has_listeners() {
                active = true;
                merge_pump_delay(&mut delay, Duration::from_millis(10));
            }
            if !state.pending_opens.is_empty() || !state.actions.is_empty() || !state.fetch_jobs.is_empty() {
                active = true;
                merge_pump_delay(&mut delay, Duration::from_millis(10));
            }
        }
        (active, delay)
    }

    fn commit_reload(&self, cx: &mut App, new_shared: &Shared) {
        let new_inner = new_shared.inner.borrow().clone();
        let (old_state, old_assets) = {
            let inner = self.inner.borrow();
            (inner.state.clone(), inner.assets.clone())
        };
        let handles: Vec<AnyWindowHandle> = {
            let state_rc = old_state.clone();
            let state = state_rc.borrow();
            let mut slots: Vec<(u64, AnyWindowHandle)> = state
                .windows
                .iter()
                .filter_map(|(id, slot)| slot.handle.map(|handle| (*id, handle)))
                .collect();
            slots.sort_by_key(|(id, _)| *id);
            slots.into_iter().map(|(_, handle)| handle).collect()
        };
        let subscription = {
            let state_rc = old_state.clone();
            let mut state = state_rc.borrow_mut();
            state.window_closed_subscription.take()
        };
        let new_window_ids: HashSet<u64> = {
            let state = new_inner.state.borrow();
            state.pending_opens.iter().map(|open| open.window_id).collect()
        };
        let (carried_focus, carried_inputs, carried_list_scroll, carried_scroll, carried_storage, next_fetch_id) = {
            let mut state = old_state.borrow_mut();
            let mut focus = HashMap::new();
            let mut inputs = HashMap::new();
            let mut list_scroll = HashMap::new();
            let mut scroll = HashMap::new();
            for window_id in &new_window_ids {
                if let Some(entries) = state.focus.remove(window_id) {
                    focus.insert(*window_id, entries);
                }
                if let Some(entries) = state.inputs.remove(window_id) {
                    inputs.insert(*window_id, entries);
                }
                if let Some(entries) = state.list_scroll.remove(window_id) {
                    list_scroll.insert(*window_id, entries);
                }
                if let Some(entries) = state.scroll.remove(window_id) {
                    scroll.insert(*window_id, entries);
                }
            }
            let storage = std::mem::take(&mut state.storage);
            let next_fetch_id = state.next_fetch_id;
            (focus, inputs, list_scroll, scroll, storage, next_fetch_id)
        };
        #[cfg(feature = "kit")]
        let carried_kit_theme = old_state.borrow().kit_theme.clone();
        #[cfg(feature = "kit")]
        let carried_kit_fields = {
            let mut state = old_state.borrow_mut();
            let mut fields = HashMap::new();
            let mut selects = HashMap::new();
            let mut grids = HashMap::new();
            let mut trees = HashMap::new();
            let mut docks = HashMap::new();
            for window_id in &new_window_ids {
                if let Some(entries) = state.kit_fields.remove(window_id) {
                    fields.insert(*window_id, entries);
                }
                if let Some(entries) = state.kit_selects.remove(window_id) {
                    selects.insert(*window_id, entries);
                }
                if let Some(entries) = state.kit_grids.remove(window_id) {
                    grids.insert(*window_id, entries);
                }
                if let Some(entries) = state.kit_trees.remove(window_id) {
                    trees.insert(*window_id, entries);
                }
                if let Some(entries) = state.kit_docks.remove(window_id) {
                    docks.insert(*window_id, entries);
                }
            }
            (fields, selects, grids, trees, docks)
        };
        old_assets.replace_from(&new_inner.assets);
        {
            let old_epoch = old_state.borrow().frame_epoch;
            let state_rc = new_inner.state.clone();
            let mut state = state_rc.borrow_mut();
            state.window_closed_subscription = subscription;
            state.reusable = handles;
            state.frame_epoch = old_epoch;
            state.focus = carried_focus;
            state.inputs = carried_inputs;
            state.list_scroll = carried_list_scroll;
            state.scroll = carried_scroll;
            state.storage = carried_storage;
            // Keep fetch ids unique across the realm swap so a late completion
            // from the old realm cannot settle a new request with the same id.
            state.next_fetch_id = next_fetch_id;
            #[cfg(feature = "kit")]
            {
                state.kit_theme = carried_kit_theme;
                state.kit_fields = carried_kit_fields.0;
                state.kit_selects = carried_kit_fields.1;
                state.kit_grids = carried_kit_fields.2;
                state.kit_trees = carried_kit_fields.3;
                state.kit_docks = carried_kit_fields.4;
            }
        }
        {
            let pointer = old_state.borrow_mut().napi_env.take();
            #[cfg(feature = "napi8")]
            if let Some(pointer) = pointer {
                crate::napi::destroy_env(pointer);
            }
            #[cfg(not(feature = "napi8"))]
            let _ = pointer;
        }
        *self.inner.borrow_mut() = SharedInner {
            engine: new_inner.engine.clone(),
            state: new_inner.state.clone(),
            assets: old_assets,
            source_maps: new_inner.source_maps.clone(),
            name: new_inner.name.clone(),
            native_assets: new_inner.native_assets.clone(),
        };
        {
            let engine_rc = new_inner.engine.clone();
            let mut engine = engine_rc.borrow_mut();
            if let Err(error) = install_bridge(&mut engine, self) {
                eprintln!("korvid: bridge reinstallation failed after reload: {}", error.message);
            }
        }
        self.install_window_closed_observer(cx);
        self.sync_app_state(cx);
        self.process_effects_app(cx);
        self.close_unused_reusable(cx);
        let views: Vec<Entity<JsView>> = {
            let state_rc = self.state();
            let state = state_rc.borrow();
            state.windows.values().filter_map(|slot| slot.view.clone()).collect()
        };
        for view in views {
            view.update(cx, |_view, cx| cx.notify());
        }
        for handle in cx.windows() {
            let Some(view) = window_js_view(handle, cx) else {
                continue;
            };
            view.update(cx, |_view, cx| cx.notify());
        }
    }

    /// Start the debounced disk watcher for a dev/run session; each settled
    /// change runs a Slag hot update when the realm opted in, or reloads the
    /// realm on the UI thread (ADR 016/022). CLI-pushed manifest/config updates
    /// reload the realm and restart the watcher with the new include globs
    /// (ADR 023).
    pub(crate) fn spawn_watcher(
        &self,
        cx: &mut App,
        config: DiskConfig,
        factory: HostFactory,
        control: Option<crate::dev::DevControlReceiver>,
    ) {
        let (event_sender, event_receiver) = std::sync::mpsc::channel::<Vec<String>>();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        if let Err(error) = disk::spawn_watch(config.clone(), event_sender, stop.clone()) {
            eprintln!("korvid: cannot watch project files: {error}");
        }
        let shared = self.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            let mut config = config;
            let mut event_receiver = event_receiver;
            let mut stop = Some(stop);
            loop {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                if let Some(control) = &control {
                    while let Some(command) = control.try_recv() {
                        match command {
                            crate::dev::DevCommand::Reload(next) => {
                                let outcome = cx.update(|cx| shared.reload(cx, &next, &factory));
                                match outcome {
                                    Ok(()) => {
                                        if let Some(old_stop) = stop.take() {
                                            old_stop.store(true, std::sync::atomic::Ordering::Relaxed);
                                        }
                                        let (sender, receiver) = std::sync::mpsc::channel::<Vec<String>>();
                                        let next_stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                                        if let Err(error) = disk::spawn_watch(next.clone(), sender, next_stop.clone()) {
                                            eprintln!("korvid: cannot watch project files: {error}");
                                        } else {
                                            stop = Some(next_stop);
                                            event_receiver = receiver;
                                            config = next;
                                        }
                                        eprintln!("korvid: reloaded");
                                    }
                                    Err(message) => eprintln!("korvid: reload failed: {message}"),
                                }
                            }
                        }
                    }
                }
                let mut changed_paths: Vec<String> = Vec::new();
                while let Ok(paths) = event_receiver.try_recv() {
                    for path in paths {
                        if !changed_paths.contains(&path) {
                            changed_paths.push(path);
                        }
                    }
                }
                if !changed_paths.is_empty() {
                    let outcome = cx.update(|cx| shared.apply_changes(cx, &config, &factory, &changed_paths));
                    match outcome {
                        Ok(ChangeOutcome::Hot) => eprintln!("korvid: hot updated"),
                        Ok(ChangeOutcome::Reload) => eprintln!("korvid: reloaded"),
                        Err(message) => eprintln!("korvid: reload failed: {message}"),
                    }
                }
                if shared.state().borrow().quitting {
                    if let Some(stop) = stop.take() {
                        stop.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    break;
                }
            }
        })
        .detach();
    }

    fn fail_startup(&self, cx: &mut App, message: String) {
        eprintln!("korvid: {message}");
        {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            state.quitting = true;
            if state.fatal.is_none() {
                state.fatal = Some(message);
            }
        }
        cx.quit();
    }

    fn refresh_heap_statistics(&self) {
        let engine_rc = self.engine();
        let engine = engine_rc.borrow();
        let json = v8_heap_statistics_json(&engine);
        self.state().borrow_mut().heap_stats_json = Some(json);
    }

    fn entry_main(&self, entry: PreparedEntry) -> Result<JsValue, String> {
        self.refresh_heap_statistics();
        match entry {
            PreparedEntry::Source(module) => self.evaluate_entry(&module),
            PreparedEntry::Compiled(module) => self.compiled_entry(&module),
        }
    }

    fn evaluate_entry(&self, entry: &JsModule) -> Result<JsValue, String> {
        let entry_path = self.state().borrow().entry_path.clone();
        {
            let engine_rc = self.engine();
            let mut engine = engine_rc.borrow_mut();
            if let Err(error) = engine.evaluate_module(entry) {
                return Err(format!(
                    "entry module `{entry_path}` failed to evaluate: {}",
                    describe_js_error(&mut engine, &error)
                ));
            }
            if entry.status() != ModuleStatus::Evaluated {
                return Err(entry_failure(&mut engine, &entry_path, entry));
            }
        }
        self.default_export(&entry_path, entry)
    }

    fn compiled_entry(&self, entry: &JsModule) -> Result<JsValue, String> {
        let entry_path = self.state().borrow().entry_path.clone();
        if entry.status() != ModuleStatus::Evaluated {
            let engine_rc = self.engine();
            let mut engine = engine_rc.borrow_mut();
            return Err(entry_failure(&mut engine, &entry_path, entry));
        }
        self.default_export(&entry_path, entry)
    }

    fn default_export(&self, entry_path: &str, entry: &JsModule) -> Result<JsValue, String> {
        let engine_rc = self.engine();
        let mut engine = engine_rc.borrow_mut();
        let namespace = match engine.module_namespace(entry, ModuleNamespacePhase::Evaluation) {
            Ok(namespace) => namespace,
            Err(error) => {
                return Err(format!(
                    "entry module `{entry_path}`: {}",
                    describe_js_error(&mut engine, &error)
                ));
            }
        };
        let default = match engine.get_property(namespace, JsValue::string("default")) {
            Ok(value) => value,
            Err(error) => {
                return Err(format!(
                    "entry module `{entry_path}`: {}",
                    describe_js_error(&mut engine, &error)
                ));
            }
        };
        if !default.is_callable() {
            return Err(format!(
                "entry module `{entry_path}` must default-export a function like `export default function main(app)`, got {}",
                default.type_name()
            ));
        }
        Ok(default)
    }

    /// Call a global prelude entry point on the UI thread. The engine is
    /// borrowed only for the call, never across a callback into GPUI.
    pub(crate) fn call_global(&self, name: &str, args: &[JsValue]) -> Result<JsValue, String> {
        let function = {
            let engine_rc = self.engine();
            let mut engine = engine_rc.borrow_mut();
            let global = match engine.global() {
                Ok(global) => global,
                Err(error) => {
                    return Err(format!(
                        "{name}: global object unavailable: {}",
                        describe_js_error(&mut engine, &error)
                    ));
                }
            };
            let global_value = global.as_value();
            match engine.get_property(global_value, JsValue::string(name)) {
                Ok(function) => function,
                Err(error) => {
                    return Err(format!(
                        "{name}: not installed: {}",
                        describe_js_error(&mut engine, &error)
                    ));
                }
            }
        };
        let engine_rc = self.engine();
        let mut engine = engine_rc.borrow_mut();
        match engine.call(&function, &JsValue::undefined(), args) {
            Ok(value) => Ok(value),
            Err(error) => Err(describe_js_error(&mut engine, &error)),
        }
    }

    pub(crate) fn render_json(&self, window_id: u64) -> Result<String, String> {
        let value = self.call_global("__korvid_render", &[JsValue::number(window_id as f64)])?;
        value
            .as_string()
            .ok_or_else(|| "prelude render returned a non-string".to_owned())
    }

    /// Render the items of a uniform list for one visible range. Called from
    /// GPUI's layout pass, so the root render for this window already ran and
    /// its frames and handlers are kept alive until the next root render.
    pub(crate) fn render_items(
        &self,
        window_id: u64,
        handler_id: u64,
        start: usize,
        end: usize,
    ) -> Result<String, String> {
        let value = self.call_global(
            "__korvid_render_item",
            &[
                JsValue::number(window_id as f64),
                JsValue::number(handler_id as f64),
                JsValue::number(start as f64),
                JsValue::number(end as f64),
            ],
        )?;
        value
            .as_string()
            .ok_or_else(|| "prelude renderItem returned a non-string".to_owned())
    }

    pub(crate) fn render_decoration(&self, window_id: u64, handler_id: u64, info_json: &str) -> Result<String, String> {
        let value = self.call_global(
            "__korvid_render_decoration",
            &[
                JsValue::number(window_id as f64),
                JsValue::number(handler_id as f64),
                JsValue::string(info_json),
            ],
        )?;
        value
            .as_string()
            .ok_or_else(|| "prelude decoration returned a non-string".to_owned())
    }

    pub(crate) fn assets(&self) -> Assets {
        self.inner.borrow().assets.clone()
    }

    fn native_assets(&self) -> NativeAssets {
        self.inner.borrow().native_assets.clone()
    }

    fn engine(&self) -> Rc<RefCell<JsContext>> {
        self.inner.borrow().engine.clone()
    }

    fn state(&self) -> Rc<RefCell<HostState>> {
        self.inner.borrow().state.clone()
    }

    /// Run a canvas paint callback in JS and return the drawing operations it
    /// recorded as JSON. Called from GPUI's paint phase, so the JS side only
    /// records commands; the caller applies them to the window.
    pub(crate) fn paint_canvas(&self, handler_id: u64, bounds_json: &str) -> Result<String, String> {
        let value = self.call_global(
            "__korvid_paint_canvas",
            &[JsValue::number(handler_id as f64), JsValue::string(bounds_json)],
        )?;
        value
            .as_string()
            .ok_or_else(|| "canvas paint returned a non-string".to_owned())
    }

    pub(crate) fn clear_dirty(&self, window_id: u64) {
        self.state().borrow_mut().dirty.remove(&window_id);
    }

    pub(crate) fn take_dirty(&self, window_id: u64) -> bool {
        self.state().borrow_mut().dirty.remove(&window_id)
    }

    /// Enter JS from a GPUI event handler, then apply whatever the handler
    /// changed (opens, window actions, re-render requests).
    pub(crate) fn dispatch(&self, window_id: u64, handler_id: u64, event_json: &str, cx: &mut App) {
        self.sync_app_state(cx);
        self.state().borrow_mut().stop_propagation = false;
        let result = self.call_global(
            "__korvid_dispatch",
            &[
                JsValue::number(window_id as f64),
                JsValue::number(handler_id as f64),
                JsValue::string(event_json),
            ],
        );
        if let Err(error) = result {
            eprintln!("korvid: error in event handler: {error}");
        }
        if self.state().borrow_mut().stop_propagation {
            cx.stop_propagation();
        }
        self.process_effects_app(cx);
    }

    /// Whether the `"korvid/dom"` module was evaluated in this realm: its
    /// host dispatch entry point is a global function installed at module
    /// evaluation (which stays host-free, ADR 017).
    pub(crate) fn dom_module_installed(&self) -> bool {
        let engine_rc = self.engine();
        let mut engine = engine_rc.borrow_mut();
        let Ok(global) = engine.global() else {
            return false;
        };
        match engine.get_property(global.as_value(), JsValue::string("__korvid_dom_dispatch")) {
            Ok(value) => value.is_callable(),
            Err(_) => false,
        }
    }

    /// The GPUI windows that have rendered a DOM root element, for tests.
    #[cfg(test)]
    pub(crate) fn dom_window_ids(&self) -> Vec<u64> {
        self.state()
            .borrow()
            .dom
            .as_ref()
            .map(|host| host.window_ids())
            .unwrap_or_default()
    }

    /// The DOM host's dirty generation, for tests asserting that a bridge call
    /// or host event marked DOM windows dirty.
    #[cfg(test)]
    pub(crate) fn dom_dirty_generation(&self) -> u64 {
        self.state()
            .borrow()
            .dom
            .as_ref()
            .map(|host| host.dirty_generation())
            .unwrap_or(0)
    }

    /// The number of DOM display lists rendered, for tests asserting that a
    /// DOM window repainted.
    #[cfg(test)]
    pub(crate) fn dom_paint_count(&self) -> u64 {
        self.state()
            .borrow()
            .dom
            .as_ref()
            .map(|host| host.paint_count())
            .unwrap_or(0)
    }

    /// Builds the document's initial `<html>`/`<head>`/`<body>` tree when no DOM
    /// host exists yet (the JS module creates it lazily on first document use).
    pub(crate) fn ensure_dom_document(&self) -> Result<(), String> {
        if self.state().borrow().dom.is_some() {
            return Ok(());
        }
        self.call_global("__korvid_dom_ensure_document", &[])?;
        if self.state().borrow().dom.is_some() {
            Ok(())
        } else {
            Err("the DOM module did not create a document".to_owned())
        }
    }

    /// Installs the GPUI text system's measure into the DOM host the first
    /// time a window renders. Headless hosts keep the fixed-width measure.
    pub(crate) fn install_dom_text_system(&self, cx: &mut App) {
        let needs_text_system = self
            .state()
            .borrow()
            .dom
            .as_ref()
            .is_some_and(|host| !host.has_gpui_measure());
        if !needs_text_system {
            return;
        }
        let text_system = cx.text_system().clone();
        if let Some(host) = self.state().borrow_mut().dom.as_mut() {
            host.use_gpui_text_system(text_system);
        }
    }

    /// Prepaint work for a DOM root element: register the window for repaint,
    /// feed the element's bounds into the DOM viewport, flush styles/layout and
    /// return the display list plus the editor overlay to paint. Pending
    /// `ResizeObserver` entries are delivered right after the flush and
    /// `MediaQueryList` `matches` are re-evaluated before painting, so
    /// listeners that mutate the DOM schedule the next frame.
    pub(crate) fn dom_prepaint(
        &self,
        window_id: u64,
        bounds: gpui::Bounds<gpui::Pixels>,
        cx: &mut App,
    ) -> Option<crate::dom_host::DomFrame> {
        self.install_dom_text_system(cx);
        {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            state
                .dom_view_origins
                .insert(window_id, (f32::from(bounds.origin.x), f32::from(bounds.origin.y)));
        }
        let frame = {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            let host = state.dom.as_mut()?;
            host.register_window(window_id);
            host.set_window_viewport(f32::from(bounds.size.width), f32::from(bounds.size.height));
            host.prepare_paint()
        };
        self.deliver_dom_resize_observers(cx);
        self.sync_dom_media_queries(cx);
        Some(frame)
    }

    /// The cached GPUI input entity for a window's DOM root, created on first
    /// use so re-renders reuse it.
    pub(crate) fn dom_editor_input_entity(&self, window_id: u64, cx: &mut App) -> Entity<DomEditorInput> {
        {
            let state_rc = self.state();
            let state = state_rc.borrow();
            if let Some(entity) = state.dom_editor_inputs.get(&window_id) {
                return entity.clone();
            }
        }
        let shared = self.clone();
        let entity = cx.new(|_cx| DomEditorInput::new(shared, window_id));
        self.state()
            .borrow_mut()
            .dom_editor_inputs
            .insert(window_id, entity.clone());
        entity
    }

    /// The window-space origin of a window's DOM root element.
    pub(crate) fn dom_window_origin(&self, window_id: u64) -> Option<(f32, f32)> {
        self.state().borrow().dom_view_origins.get(&window_id).copied()
    }

    /// Runs `action` against the DOM host and marks every window painting it
    /// dirty when the host's dirty generation changed.
    fn dom_host_action<T>(&self, action: impl FnOnce(&mut crate::dom_host::DomHost) -> T) -> Option<T> {
        let state_rc = self.state();
        let mut state = state_rc.borrow_mut();
        let host = state.dom.as_mut()?;
        let before = host.dirty_generation();
        let value = action(host);
        let windows = if host.dirty_generation() != before {
            host.window_ids()
        } else {
            Vec::new()
        };
        state.dirty.extend(windows);
        Some(value)
    }

    pub(crate) fn dom_editor_state(&self) -> Option<crate::dom_host::DomEditorState> {
        self.dom_host_action(|host| host.editor_state()).flatten()
    }

    pub(crate) fn dom_editor_geometry(&self) -> Option<crate::dom_host::DomEditorGeometry> {
        self.dom_host_action(|host| host.editor_geometry()).flatten()
    }

    /// Applies an edit to the attached DOM editor: mutates the host model,
    /// calls the JS global `__korvid_dom_editor_apply` (which dispatches
    /// `beforeinput`, sets the DOM text and dispatches `input`) and resyncs the
    /// model from what the DOM then holds. No `HostState` borrow is held while
    /// JS runs. Returns whether the model operation changed something.
    pub(crate) fn dom_editor_edit(
        &self,
        input_type: &str,
        data: Option<&str>,
        cx: &mut App,
        edit: impl FnOnce(&mut web::TextEditModel) -> bool,
    ) -> bool {
        let Some(snapshot) = self
            .dom_host_action(|host| host.editor_apply(input_type, data, edit))
            .flatten()
        else {
            return false;
        };
        let payload = serde_json::json!({
            "handle": snapshot.handle,
            "text": snapshot.text,
            "inputType": snapshot.input_type,
            "data": snapshot.data,
            "selectionStart": snapshot.selection.0,
            "selectionEnd": snapshot.selection.1,
        })
        .to_string();
        let reply = match self.call_global("__korvid_dom_editor_apply", &[JsValue::string(payload)]) {
            Ok(value) => value,
            Err(error) => {
                eprintln!("korvid: error applying DOM edit: {error}");
                // The DOM was not updated; restore the model so it does not
                // drift away from the element's text.
                let previous = snapshot.previous.clone();
                self.dom_host_action(|host| host.editor_revert(&previous));
                self.process_effects_app(cx);
                return false;
            }
        };
        let reply = reply
            .as_string()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok());
        let (applied, dom_text, selection) = match reply {
            Some(reply) => (
                reply
                    .get("applied")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false),
                reply
                    .get("text")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or(snapshot.text.as_str())
                    .to_owned(),
                (
                    reply
                        .get("selectionStart")
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(snapshot.selection.0 as u64) as usize,
                    reply
                        .get("selectionEnd")
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(snapshot.selection.1 as u64) as usize,
                ),
            ),
            None => (false, snapshot.text.clone(), snapshot.selection),
        };
        let previous = snapshot.previous.clone();
        self.dom_host_action(|host| host.editor_finish_apply(applied, &dom_text, selection, &previous));
        self.process_effects_app(cx);
        true
    }

    pub(crate) fn dom_editor_replace_text(
        &self,
        range: Option<std::ops::Range<usize>>,
        text: &str,
        cx: &mut App,
    ) -> bool {
        self.dom_editor_edit("insertText", Some(text), cx, |model| {
            model.replace_utf16_range(range, text).1
        })
    }

    pub(crate) fn dom_editor_replace_and_mark(
        &self,
        range: Option<std::ops::Range<usize>>,
        new_text: &str,
        new_selected_range: Option<std::ops::Range<usize>>,
        cx: &mut App,
    ) -> bool {
        self.dom_editor_edit("insertCompositionText", Some(new_text), cx, |model| {
            model.replace_and_mark_utf16(range, new_text, new_selected_range)
        })
    }

    pub(crate) fn dom_editor_unmark(&self, cx: &mut App) -> bool {
        let changed = self.dom_host_action(|host| host.editor_unmark()).unwrap_or(false);
        if changed {
            self.process_effects_app(cx);
        }
        changed
    }

    pub(crate) fn dom_editor_move(&self, movement: web::TextMovement, extend: bool, cx: &mut App) -> bool {
        let changed = self
            .dom_host_action(|host| host.editor_move(movement, extend))
            .unwrap_or(false);
        if changed {
            self.process_effects_app(cx);
        }
        changed
    }

    pub(crate) fn dom_editor_select_all(&self, cx: &mut App) -> bool {
        let changed = self.dom_host_action(|host| host.editor_select_all()).unwrap_or(false);
        if changed {
            self.process_effects_app(cx);
        }
        changed
    }

    pub(crate) fn dom_editor_select(&self, range: std::ops::Range<usize>, cx: &mut App) -> bool {
        let changed = self
            .dom_host_action(|host| host.editor_set_selection_utf16(range, false))
            .unwrap_or(false);
        if changed {
            self.process_effects_app(cx);
        }
        changed
    }

    fn dom_editor_copy(&self, cx: &mut App) -> bool {
        let Some(text) = self.dom_host_action(|host| host.editor_selection_text()).flatten() else {
            return false;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        true
    }

    fn dom_editor_cut(&self, cx: &mut App) -> bool {
        let copied = self.dom_editor_copy(cx);
        self.dom_editor_edit("deleteByCut", None, cx, |model| model.delete_selection());
        copied
    }

    fn dom_editor_paste(&self, cx: &mut App) -> bool {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.dom_editor_edit("insertFromPaste", Some(&text), cx, |model| model.insert_text(&text));
        }
        true
    }

    /// Whether a non-prevented keydown should be applied as an editing default
    /// action on the attached DOM editor. Returns whether the key was consumed
    /// (the GPUI key handler then stops propagation so the key is not also fed
    /// to the input handler or key bindings).
    fn apply_dom_editor_key(&self, payload: &serde_json::Value, cx: &mut App) -> bool {
        if self.dom_editor_state().is_none() {
            return false;
        }
        let modifiers = payload.get("modifiers");
        let flag = |name: &str| {
            modifiers
                .and_then(|value| value.get(name))
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false)
        };
        let gpui_modifiers = gpui::Modifiers {
            control: flag("control"),
            alt: flag("alt"),
            shift: flag("shift"),
            platform: flag("platform"),
            function: flag("function"),
        };
        let secondary = gpui_modifiers.secondary(cx);
        let alt = gpui_modifiers.alt;
        let extend = gpui_modifiers.shift;
        let key = payload
            .get("key")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        if secondary && !alt {
            match key.as_str() {
                "a" => {
                    self.dom_editor_select_all(cx);
                    return true;
                }
                "c" => {
                    self.dom_editor_copy(cx);
                    return true;
                }
                "x" => {
                    self.dom_editor_cut(cx);
                    return true;
                }
                "v" => {
                    self.dom_editor_paste(cx);
                    return true;
                }
                _ => {}
            }
        }
        match key.as_str() {
            "backspace" => {
                if secondary {
                    self.dom_editor_edit("deleteWordBackward", None, cx, |model| model.delete_word_backward());
                } else {
                    self.dom_editor_edit("deleteContentBackward", None, cx, |model| model.delete_backward());
                }
                true
            }
            "delete" => {
                self.dom_editor_edit("deleteContentForward", None, cx, |model| model.delete_forward());
                true
            }
            "enter" => {
                self.dom_editor_edit("insertLineBreak", Some("\n"), cx, |model| model.insert_line_break());
                true
            }
            "left" | "right" | "up" | "down" | "home" | "end" => {
                let movement = match key.as_str() {
                    "left" => {
                        if secondary || alt {
                            web::TextMovement::WordLeft
                        } else {
                            web::TextMovement::Left
                        }
                    }
                    "right" => {
                        if secondary || alt {
                            web::TextMovement::WordRight
                        } else {
                            web::TextMovement::Right
                        }
                    }
                    "up" => web::TextMovement::Up,
                    "down" => web::TextMovement::Down,
                    "home" => {
                        if secondary {
                            web::TextMovement::DocStart
                        } else {
                            web::TextMovement::LineStart
                        }
                    }
                    _ => {
                        if secondary {
                            web::TextMovement::DocEnd
                        } else {
                            web::TextMovement::LineEnd
                        }
                    }
                };
                self.dom_editor_move(movement, extend, cx);
                true
            }
            _ => false,
        }
    }

    /// Routes a GPUI keydown to the DOM `activeElement`, then applies the DOM
    /// editor's default editing action when JS did not call `preventDefault`.
    /// Returns whether GPUI should stop propagation of the key (so character
    /// input is not delivered twice and a cancelled default action stays
    /// cancelled).
    pub(crate) fn dispatch_dom_key_down(&self, _window_id: u64, payload_json: &str, cx: &mut App) -> bool {
        let prevented = match self.resolve_dom_target("keydown", payload_json) {
            Some(json) => match self.call_global("__korvid_dom_dispatch", &[JsValue::string(json)]) {
                Ok(value) => value
                    .as_string()
                    .and_then(|reply| serde_json::from_str::<serde_json::Value>(&reply).ok())
                    .and_then(|reply| reply.get("prevented").and_then(serde_json::Value::as_bool))
                    .unwrap_or(false),
                Err(error) => {
                    eprintln!("korvid: error in DOM event handler: {error}");
                    false
                }
            },
            None => false,
        };
        let mut stop = prevented;
        if !prevented && let Ok(payload) = serde_json::from_str::<serde_json::Value>(payload_json) {
            stop |= self.apply_dom_editor_key(&payload, cx);
        }
        self.process_effects_app(cx);
        stop
    }

    /// Delivers pending `ResizeObserver` entries after the prepaint flush. The
    /// JS module's `__korvid_dom_deliver_resize` takes the pending entries and
    /// runs the callbacks; [`Shared::process_effects_app`] then schedules a
    /// repaint for any DOM mutation a callback made (the rest of this frame is
    /// already laid out, so the new size is painted and reported next frame).
    /// At most
    /// [`MAX_RESIZE_DELIVERY_ROUNDS`](crate::dom_host::MAX_RESIZE_DELIVERY_ROUNDS)
    /// rounds run per frame: a callback that forces layout (a read) after
    /// resizing queues entries the same frame's loop would take, and the cap
    /// bounds that feedback loop, logging a warning and leaving the remaining
    /// entries for the next frame. `HostState` is never borrowed while calling
    /// into JS.
    fn deliver_dom_resize_observers(&self, cx: &mut App) {
        let mut rounds = 0usize;
        loop {
            let pending = {
                let state_rc = self.state();
                let state = state_rc.borrow();
                state
                    .dom
                    .as_ref()
                    .is_some_and(crate::dom_host::DomHost::has_pending_resize_entries)
            };
            if !pending {
                return;
            }
            if rounds >= crate::dom_host::MAX_RESIZE_DELIVERY_ROUNDS {
                eprintln!(
                    "korvid: ResizeObserver delivery hit the per-frame cap ({} rounds); remaining entries will be delivered on the next frame",
                    crate::dom_host::MAX_RESIZE_DELIVERY_ROUNDS
                );
                return;
            }
            if let Err(error) = self.call_global("__korvid_dom_deliver_resize", &[]) {
                eprintln!("korvid: error delivering ResizeObserver entries: {error}");
                return;
            }
            rounds += 1;
            self.process_effects_app(cx);
        }
    }

    /// Re-evaluates the JS `MediaQueryList`s when the window viewport changed
    /// since they were last evaluated, dispatching `change` for the flipped
    /// ones. `__korvid_dom_sync_media_queries` is only called once
    /// `domMediaQueryWatch` was raised (the first `window.matchMedia`), and
    /// only for a viewport change, so a window without media queries never
    /// calls into JS here. [`Shared::process_effects_app`] then schedules a
    /// repaint for a listener that mutated the DOM (the rest of this frame is
    /// already laid out, so the change is painted next frame). `HostState` is
    /// never borrowed while calling into JS.
    fn sync_dom_media_queries(&self, cx: &mut App) {
        let change = {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            state
                .dom
                .as_mut()
                .and_then(crate::dom_host::DomHost::take_media_query_change)
        };
        let Some((width, height)) = change else {
            return;
        };
        if let Err(error) = self.call_global(
            "__korvid_dom_sync_media_queries",
            &[JsValue::number(f64::from(width)), JsValue::number(f64::from(height))],
        ) {
            eprintln!("korvid: error in matchMedia change listener: {error}");
            return;
        }
        self.process_effects_app(cx);
    }

    /// Dispatch a host-routed DOM input event (`mousedown`/`mouseup`/`mousemove`
    /// hit-tested against the document, `keydown`/`keyup` targeted at
    /// `document.activeElement`, `wheel` hit-tested with the default scroll
    /// action). One document exists per realm, so the window id only names the
    /// source of the event. JS sees the payload with the resolved `target`
    /// handle; mutations made by listeners schedule a repaint through
    /// [`Shared::process_effects_app`].
    pub(crate) fn dispatch_dom_event(&self, _window_id: u64, kind: &str, payload_json: &str, cx: &mut App) {
        if kind == "wheel" {
            self.dispatch_dom_wheel(payload_json);
        } else if let Some(json) = self.resolve_dom_target(kind, payload_json)
            && let Err(error) = self.call_global("__korvid_dom_dispatch", &[JsValue::string(json)])
        {
            eprintln!("korvid: error in DOM event handler: {error}");
        }
        self.process_effects_app(cx);
    }

    /// Wheel routing: dispatch a bubbling, cancelable `wheel` event to the hit
    /// node; when JS did not call `preventDefault()`, apply the default scroll
    /// to the nearest wheel-scrollable (`overflow: auto|scroll`)
    /// ancestor-or-self by `(deltaX, deltaY)`, mark every DOM window dirty and
    /// dispatch `scroll` on the scrolled node.
    fn dispatch_dom_wheel(&self, payload_json: &str) {
        let Ok(payload) = serde_json::from_str::<serde_json::Value>(payload_json) else {
            return;
        };
        let (Some(x), Some(y), Some(delta_x), Some(delta_y)) = (
            payload.get("x").and_then(serde_json::Value::as_f64),
            payload.get("y").and_then(serde_json::Value::as_f64),
            payload.get("deltaX").and_then(serde_json::Value::as_f64),
            payload.get("deltaY").and_then(serde_json::Value::as_f64),
        ) else {
            return;
        };
        let (target_id, target_handle) = {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            let Some(host) = state.dom.as_mut() else {
                return;
            };
            let Some(id) = host.hit_element(x as f32, y as f32) else {
                return;
            };
            let handle = host.handle_for(id);
            (id, handle)
        };
        let Some(target_handle) = target_handle else {
            return;
        };
        let mut dispatch_payload = payload;
        if let Some(object) = dispatch_payload.as_object_mut() {
            object.insert("kind".to_owned(), serde_json::Value::String("wheel".to_owned()));
            object.insert("target".to_owned(), serde_json::Value::String(target_handle));
        }
        let prevented = match self.call_global(
            "__korvid_dom_dispatch",
            &[JsValue::string(dispatch_payload.to_string())],
        ) {
            Ok(value) => value
                .as_string()
                .and_then(|reply| serde_json::from_str::<serde_json::Value>(&reply).ok())
                .and_then(|reply| reply.get("prevented").and_then(serde_json::Value::as_bool))
                .unwrap_or(false),
            Err(error) => {
                eprintln!("korvid: error in DOM wheel handler: {error}");
                false
            }
        };
        if prevented {
            return;
        }
        let (scrolled_handle, windows) = {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            let Some(host) = state.dom.as_mut() else {
                return;
            };
            let Some(node) = host.wheel_scroll_at(target_id, delta_x as f32, delta_y as f32) else {
                return;
            };
            let handle = host.handle_for(node);
            let windows = host.window_ids();
            (handle, windows)
        };
        {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            state.dirty.extend(windows);
        }
        if let Some(handle) = scrolled_handle {
            let scroll_payload = serde_json::json!({ "kind": "scroll", "target": handle }).to_string();
            if let Err(error) = self.call_global("__korvid_dom_dispatch", &[JsValue::string(scroll_payload)]) {
                eprintln!("korvid: error in DOM scroll handler: {error}");
            }
        }
    }

    fn resolve_dom_target(&self, kind: &str, payload_json: &str) -> Option<String> {
        let mut payload: serde_json::Value = serde_json::from_str(payload_json).ok()?;
        let target = {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            let host = state.dom.as_mut()?;
            let id = if matches!(kind, "keydown" | "keyup") {
                host.active_element_id()
            } else {
                let x = payload.get("x")?.as_f64()? as f32;
                let y = payload.get("y")?.as_f64()? as f32;
                host.hit_element(x, y)
            };
            id.and_then(|id| host.handle_for(id))
        };
        let object = payload.as_object_mut()?;
        object.insert("kind".to_owned(), serde_json::Value::String(kind.to_owned()));
        object.insert(
            "target".to_owned(),
            match target {
                Some(handle) => serde_json::Value::String(handle),
                None => serde_json::Value::Null,
            },
        );
        Some(payload.to_string())
    }

    /// Called at the end of `JsView::render`, where only `Context<JsView>` is
    /// available. Anything needing `&mut App` is deferred to a foreground task.
    pub(crate) fn after_render<T: 'static>(&self, window_id: u64, cx: &mut Context<T>) {
        self.state().borrow_mut().in_frame_window = None;
        let has_measures = self.state().borrow().measure_pending.contains(&window_id);
        if has_measures {
            let shared = self.clone();
            cx.spawn(async move |_weak, cx: &mut AsyncApp| {
                cx.update(|cx| shared.process_measures_app(cx));
            })
            .detach();
        }
        if self.has_pending_effects() {
            let shared = self.clone();
            cx.spawn(async move |_weak, cx: &mut AsyncApp| {
                cx.update(|cx| shared.process_effects_app(cx));
            })
            .detach();
        }
        if let Some(delay) = self.next_pump_delay() {
            let ticket = self.next_ticket();
            let shared = self.clone();
            cx.spawn(async move |_weak, cx: &mut AsyncApp| {
                cx.background_executor().timer(delay).await;
                if !shared.ticket_is_current(ticket) {
                    return;
                }
                cx.update(|cx| shared.timer_tick(cx));
            })
            .detach();
        }
    }

    pub(crate) fn take_fatal(&self) -> Option<String> {
        self.state().borrow_mut().fatal.take()
    }

    pub(crate) fn reload_error(&self) -> Option<String> {
        self.state().borrow().reload_error.clone()
    }

    /// Record or clear the development reload error overlay and repaint every
    /// window when the message changed.
    pub(crate) fn set_reload_error(&self, cx: &mut App, message: Option<String>) {
        let changed = {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            if state.reload_error == message {
                false
            } else {
                state.reload_error = message;
                true
            }
        };
        if !changed {
            return;
        }
        let windows: Vec<u64> = self.state().borrow().windows.keys().copied().collect();
        for window_id in windows {
            self.notify_window(cx, window_id);
        }
    }

    fn has_pending_effects(&self) -> bool {
        let state_rc = self.state();
        let state = state_rc.borrow();
        !state.pending_opens.is_empty()
            || !state.actions.is_empty()
            || !state.dirty.is_empty()
            || !state.fetch_jobs.is_empty()
            || state.sockets.has_active()
            || state.dgram.has_active()
            || state.fs_watch.has_active()
            || state.processes.has_active()
            || state.workers.has_active()
            || state.stdin.has_pending()
            || state.signals.has_pending()
            || (state.frame_requested && !state.frame_scheduled)
    }

    /// Deliver queued child-process events to JS. Returns `Ok(false)` when
    /// there was nothing to deliver.
    fn deliver_process_events(&self) -> Result<bool, String> {
        let payload = {
            let state_rc = self.state();
            let state = state_rc.borrow();
            state.processes.take_events_json()
        };
        if payload.is_empty() {
            return Ok(false);
        }
        self.call_global("__korvid_process_event", &[JsValue::string(payload)])
            .map_err(|error| format!("process event: {error}"))?;
        Ok(true)
    }

    fn deliver_process_events_logged(&self) {
        if let Err(error) = self.deliver_process_events() {
            eprintln!("korvid: {error}");
        }
    }

    /// Deliver queued process-stdin events to JS. Returns `Ok(false)` when
    /// there was nothing to deliver.
    fn deliver_stdin_events(&self) -> Result<bool, String> {
        let payload = {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            state.stdin.take_events_json()
        };
        if payload.is_empty() {
            return Ok(false);
        }
        self.call_global("__korvid_process_stdin_event", &[JsValue::string(payload)])
            .map_err(|error| format!("stdin event: {error}"))?;
        Ok(true)
    }

    fn deliver_stdin_events_logged(&self) {
        if let Err(error) = self.deliver_stdin_events() {
            eprintln!("korvid: {error}");
        }
    }

    /// Deliver queued OS signal events to JS. Returns `Ok(false)` when there
    /// was nothing to deliver.
    fn deliver_signal_events(&self) -> Result<bool, String> {
        let payload = {
            let state_rc = self.state();
            let state = state_rc.borrow();
            state.signals.take_events_json()
        };
        if payload.is_empty() {
            return Ok(false);
        }
        self.call_global("__korvid_process_signal_event", &[JsValue::string(payload)])
            .map_err(|error| format!("signal event: {error}"))?;
        Ok(true)
    }

    fn deliver_signal_events_logged(&self) {
        if let Err(error) = self.deliver_signal_events() {
            eprintln!("korvid: {error}");
        }
    }

    /// Deliver queued worker-thread events to JS. Returns `Ok(false)` when
    /// there was nothing to deliver.
    fn deliver_worker_events(&self) -> Result<bool, String> {
        let (payload, attachments) = {
            let state_rc = self.state();
            let state = state_rc.borrow();
            state.workers.take_events()
        };
        if payload.is_empty() {
            return Ok(false);
        }
        // Build the JS attachment array in a scoped borrow: `call_global`
        // borrows the engine itself. No JS runs between creation and the call,
        // so the array cannot be collected before it is passed.
        let shared = {
            let engine_rc = self.engine();
            let mut engine = engine_rc.borrow_mut();
            let mut values = Vec::with_capacity(attachments.len());
            for attachment in &attachments {
                let value = engine
                    .shared_array_buffer_from_shared(attachment.block.clone(), attachment.byte_length)
                    .map_err(|error| format!("worker event: {}", describe_js_error(&mut engine, &error)))?;
                values.push(value);
            }
            engine
                .create_array(&values)
                .map_err(|error| format!("worker event: {}", describe_js_error(&mut engine, &error)))?
        };
        self.call_global("__korvid_worker_event", &[JsValue::string(payload), shared])
            .map_err(|error| format!("worker event: {error}"))?;
        Ok(true)
    }

    fn deliver_worker_events_logged(&self) {
        if let Err(error) = self.deliver_worker_events() {
            eprintln!("korvid: {error}");
        }
    }

    /// Deliver queued socket worker events to JS. Returns `Ok(false)` when
    /// there was nothing to deliver.
    fn deliver_socket_events(&self) -> Result<bool, String> {
        let (socket_payload, dgram_payload, watch_payload) = {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            (
                state.sockets.take_events_json(),
                state.dgram.take_events_json(),
                state.fs_watch.take_events_json(),
            )
        };
        let mut delivered = false;
        if !socket_payload.is_empty() {
            self.call_global("__korvid_socket_event", &[JsValue::string(socket_payload)])
                .map_err(|error| format!("socket event: {error}"))?;
            delivered = true;
        }
        if !dgram_payload.is_empty() {
            self.call_global("__korvid_dgram_event", &[JsValue::string(dgram_payload)])
                .map_err(|error| format!("dgram event: {error}"))?;
            delivered = true;
        }
        if !watch_payload.is_empty() {
            self.call_global("__korvid_fs_watch_event", &[JsValue::string(watch_payload)])
                .map_err(|error| format!("fs watch event: {error}"))?;
            delivered = true;
        }
        Ok(delivered)
    }

    fn deliver_socket_events_logged(&self) {
        if let Err(error) = self.deliver_socket_events() {
            eprintln!("korvid: {error}");
        }
    }

    fn drain_fetch_jobs(&self) -> Vec<FetchJob> {
        let state_rc = self.state();
        let mut state = state_rc.borrow_mut();
        let pending = std::mem::take(&mut state.fetch_jobs);
        let active = state.active_fetches.clone();
        pending.into_iter().filter(|job| active.contains(&job.id)).collect()
    }

    fn fetch_transport(&self) -> (Option<Arc<dyn NetTransport>>, NetCapability) {
        let state_rc = self.state();
        let state = state_rc.borrow();
        (state.net_transport.clone(), state.net.clone())
    }

    fn process_effects_app(&self, cx: &mut App) {
        self.sync_app_state(cx);
        self.deliver_process_events_logged();
        self.deliver_stdin_events_logged();
        self.deliver_signal_events_logged();
        self.deliver_worker_events_logged();
        self.deliver_socket_events_logged();
        let (actions, opens, dirty) = {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            (
                std::mem::take(&mut state.actions),
                std::mem::take(&mut state.pending_opens),
                std::mem::take(&mut state.dirty),
            )
        };
        for open in opens {
            self.begin_open(cx, open);
        }
        for action in actions {
            match action {
                Action::Window { window_id, action } => {
                    self.apply_window_action(cx, window_id, action);
                }
                Action::App(AppAction::Activate(flag)) => cx.activate(flag),
                Action::App(AppAction::Quit) => {
                    self.state().borrow_mut().quitting = true;
                    cx.quit();
                }
                Action::App(AppAction::ClipboardWrite(text)) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    self.state().borrow_mut().clipboard = Some(text);
                }
                #[cfg(feature = "kit")]
                Action::KitTheme => self.apply_kit_theme(cx),
            }
        }
        for window_id in dirty {
            self.notify_window(cx, window_id);
        }
        self.dispatch_fetches_app(cx);
        let quitting = self.state().borrow().quitting;
        if !quitting {
            self.schedule_pump_app(cx);
            self.schedule_animation_frame(cx);
        }
    }

    fn dispatch_fetches_app(&self, cx: &mut App) {
        let jobs = self.drain_fetch_jobs();
        if jobs.is_empty() {
            return;
        }
        let (transport, capability) = self.fetch_transport();
        for job in jobs {
            let Some(transport) = transport.clone() else {
                self.deliver_fetch_app(
                    cx,
                    net::failure_outcome(job.id, "fetch failed: network transport is unavailable"),
                );
                continue;
            };
            let capability = capability.clone();
            let shared = self.clone();
            cx.spawn(async move |cx: &mut AsyncApp| {
                let outcome = cx
                    .background_executor()
                    .spawn(async move { net::execute_fetch(&transport, &capability, job.id, job.request) })
                    .await;
                cx.update(|cx| shared.deliver_fetch_app(cx, outcome));
            })
            .detach();
        }
    }

    fn deliver_fetch_app(&self, cx: &mut App, outcome: FetchOutcome) {
        let active = {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            state.active_fetches.remove(&outcome.id)
        };
        if !active {
            return;
        }
        if let Err(error) = self.call_global(
            "__korvid_fetch_settle",
            &[JsValue::number(outcome.id as f64), JsValue::string(outcome.result_json)],
        ) {
            eprintln!("korvid: fetch settle failed: {error}");
        }
        self.process_effects_app(cx);
    }

    fn deliver_fetch_headless(&self, outcome: FetchOutcome) -> Result<(), String> {
        let active = {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            state.active_fetches.remove(&outcome.id)
        };
        if !active {
            return Ok(());
        }
        self.call_global(
            "__korvid_fetch_settle",
            &[JsValue::number(outcome.id as f64), JsValue::string(outcome.result_json)],
        )?;
        Ok(())
    }

    fn run_fetches_headless(&self) -> Result<(), String> {
        let jobs = self.drain_fetch_jobs();
        if jobs.is_empty() {
            return Ok(());
        }
        let (transport, capability) = self.fetch_transport();
        for job in jobs {
            let outcome = match &transport {
                Some(transport) => net::execute_fetch(transport, &capability, job.id, job.request),
                None => net::failure_outcome(job.id, "fetch failed: network transport is unavailable"),
            };
            self.deliver_fetch_headless(outcome)?;
        }
        Ok(())
    }

    fn begin_open(&self, cx: &mut App, open: PendingOpen) {
        let PendingOpen { window_id, options } = open;
        if self.try_reuse_window(cx, window_id, &options) {
            return;
        }
        let opaque_background = options.background.unwrap_or_default() == BackgroundSpec::Opaque;
        let view = cx.new(|_cx| JsView::new(self.clone(), window_id, opaque_background));
        {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            state.windows.insert(
                window_id,
                WindowSlot {
                    handle: None,
                    view: Some(view.clone()),
                    info: WindowInfo {
                        title: options.title.clone().unwrap_or_default(),
                        ..WindowInfo::default()
                    },
                },
            );
        }
        let window_options: WindowOptions = options.to_gpui(cx);
        let appearance_shared = self.clone();
        let task = cx.open_window(window_options, move |window, cx| {
            #[cfg(feature = "kit")]
            let root = {
                use gpui::Styled as _;
                cx.new(|cx| {
                    let root = gpui_base::Root::new(view, window, cx);
                    if opaque_background {
                        root
                    } else {
                        // gpui-component's root plugin paints the theme background;
                        // a transparent Korvid window must override it.
                        root.bg(gpui::transparent_black())
                    }
                })
            };
            #[cfg(not(feature = "kit"))]
            let root = {
                let _ = (window, cx, opaque_background, appearance_shared);
                view
            };
            #[cfg(feature = "kit")]
            {
                window
                    .observe_window_appearance(move |window, cx| {
                        appearance_shared.kit_appearance_changed(window.appearance(), cx);
                    })
                    .detach();
            }
            root
        });
        let shared = self.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            let outcome = task.await;
            cx.update(|cx| match outcome {
                Ok(handle) => shared.finish_open(cx, window_id, handle),
                Err(error) => shared.fail_open(cx, window_id, &format!("{error:#}")),
            });
        })
        .detach();
    }

    fn try_reuse_window(&self, cx: &mut App, window_id: u64, options: &WindowOptionsSpec) -> bool {
        loop {
            let handle = {
                let state_rc = self.state();
                let mut state = state_rc.borrow_mut();
                let Some(handle) = state.reusable.first().copied() else {
                    return false;
                };
                state.reusable.remove(0);
                handle
            };
            if !cx.windows().contains(&handle) {
                continue;
            }
            let Some(view) = window_js_view(handle, cx) else {
                continue;
            };
            let title = options.title.clone().unwrap_or_default();
            let opaque_background = options.background.unwrap_or_default() == BackgroundSpec::Opaque;
            let mut captured = None;
            view.update(cx, |view, cx| {
                view.set_window_id(window_id);
                view.set_opaque_background(opaque_background);
                cx.notify();
            });
            let updated = handle.update(cx, |_root, window, _cx| {
                window.set_window_title(&title);
                captured = Some(WindowInfo::capture(window));
            });
            if updated.is_err() {
                continue;
            }
            let info = match captured {
                Some(captured) => WindowInfo { title, ..captured },
                None => WindowInfo {
                    title,
                    ..WindowInfo::default()
                },
            };
            {
                let state_rc = self.state();
                let mut state = state_rc.borrow_mut();
                state.windows.insert(
                    window_id,
                    WindowSlot {
                        handle: Some(handle),
                        view: Some(view.clone()),
                        info,
                    },
                );
            }
            let shared = self.clone();
            cx.defer(move |cx| shared.finish_reused_open(cx, window_id));
            return true;
        }
    }

    fn finish_reused_open(&self, cx: &mut App, window_id: u64) {
        self.sync_app_state(cx);
        if let Err(error) = self.call_global("__korvid_resolve_open", &[JsValue::number(window_id as f64)]) {
            eprintln!("korvid: openWindow resolution failed: {error}");
        }
        self.process_effects_app(cx);
    }

    fn close_unused_reusable(&self, cx: &mut App) {
        let handles = {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            std::mem::take(&mut state.reusable)
        };
        for handle in handles {
            if !cx.windows().contains(&handle) {
                continue;
            }
            let _ = handle.update(cx, |_root, window, _cx| window.remove_window());
        }
    }

    fn finish_open(&self, cx: &mut App, window_id: u64, handle: WindowHandle<WindowRoot>) {
        let captured = handle.update(cx, |_view, window, _cx| WindowInfo::capture(window)).ok();
        let view = root_js_view(handle, cx);
        {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            if let Some(slot) = state.windows.get_mut(&window_id) {
                slot.handle = Some(handle.into());
                if slot.view.is_none() {
                    slot.view = view;
                }
                if let Some(captured) = captured {
                    slot.info = WindowInfo {
                        title: std::mem::take(&mut slot.info.title),
                        ..captured
                    };
                }
            } else {
                let mut info = captured.unwrap_or_default();
                info.title = String::new();
                state.windows.insert(
                    window_id,
                    WindowSlot {
                        handle: Some(handle.into()),
                        view,
                        info,
                    },
                );
            }
        }
        self.sync_app_state(cx);
        if let Err(error) = self.call_global("__korvid_resolve_open", &[JsValue::number(window_id as f64)]) {
            eprintln!("korvid: openWindow resolution failed: {error}");
        }
        self.process_effects_app(cx);
    }

    fn fail_open(&self, cx: &mut App, window_id: u64, message: &str) {
        {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            state.windows.remove(&window_id);
            state.focus.remove(&window_id);
            state.inputs.remove(&window_id);
            #[cfg(feature = "kit")]
            {
                state.kit_fields.remove(&window_id);
                state.kit_selects.remove(&window_id);
                state.kit_grids.remove(&window_id);
                state.kit_trees.remove(&window_id);
                state.kit_docks.remove(&window_id);
            }
            state.list_scroll.remove(&window_id);
            state.scroll.remove(&window_id);
            state.element_bounds.remove(&window_id);
            state.element_bounds_used.remove(&window_id);
            state.measure_pending.remove(&window_id);
            state.dom_editor_inputs.remove(&window_id);
            state.dom_view_origins.remove(&window_id);
        }
        self.sync_app_state(cx);
        if let Err(error) = self.call_global(
            "__korvid_reject_open",
            &[JsValue::number(window_id as f64), JsValue::string(message)],
        ) {
            eprintln!("korvid: openWindow rejection failed: {error}");
        }
        self.process_effects_app(cx);
    }

    fn js_view_for_window(&self, window_id: u64, handle: AnyWindowHandle, cx: &App) -> Option<Entity<JsView>> {
        if let Some(view) = self
            .state()
            .borrow()
            .windows
            .get(&window_id)
            .and_then(|slot| slot.view.clone())
        {
            return Some(view);
        }
        window_js_view(handle, cx)
    }

    fn apply_window_action(&self, cx: &mut App, window_id: u64, action: WindowAction) {
        let handle = self
            .state()
            .borrow()
            .windows
            .get(&window_id)
            .and_then(|slot| slot.handle);
        let Some(any_handle) = handle else {
            return;
        };
        if !cx.windows().contains(&any_handle) {
            // GPUI takes a window out of the app's window map while it is
            // being updated, which is where event handlers run. Retry once
            // the update finishes; a closed window has been forgotten by the
            // close observer before deferred callbacks run, so the retry is a
            // no-op for it.
            let shared = self.clone();
            cx.defer(move |cx| shared.apply_window_action(cx, window_id, action));
            return;
        }
        let Some(view) = self.js_view_for_window(window_id, any_handle, cx) else {
            return;
        };
        match action {
            WindowAction::SetTitle(title) => {
                {
                    let state_rc = self.state();
                    let mut state = state_rc.borrow_mut();
                    if let Some(slot) = state.windows.get_mut(&window_id) {
                        slot.info.title = title.clone();
                    }
                }
                let _ = any_handle.update(cx, |_root, window, _cx| {
                    window.set_window_title(&title);
                });
            }
            WindowAction::Close => {
                // Closing a window GPUI has already dropped is not an error.
                let _ = any_handle.update(cx, |_root, window, _cx| window.remove_window());
                self.forget_window(window_id);
            }
            WindowAction::Refresh => {
                view.update(cx, |_view, cx| cx.notify());
            }
            WindowAction::Activate => {
                let _ = any_handle.update(cx, |_root, window, _cx| window.activate_window());
            }
            WindowAction::Focus(element_id) => {
                let target = self.focus_target(window_id, &element_id);
                let Some(focus_handle) = target else {
                    eprintln!("korvid: focus target `{element_id}` is not focusable in window {window_id}");
                    return;
                };
                let _ = any_handle.update(cx, |_root, window, cx| {
                    window.focus(&focus_handle, cx);
                });
            }
            WindowAction::ScrollListToItem(spec) => {
                let handle = self
                    .state()
                    .borrow()
                    .list_scroll
                    .get(&window_id)
                    .and_then(|entries| entries.get(&spec.element_id))
                    .cloned();
                let Some(handle) = handle else {
                    eprintln!(
                        "korvid: scroll target `{}` is not a uniformList in window {window_id}",
                        spec.element_id
                    );
                    return;
                };
                apply_list_scroll(&handle, &spec);
                view.update(cx, |_view, cx| cx.notify());
            }
        }
    }

    fn notify_window(&self, cx: &mut App, window_id: u64) {
        let handle = self
            .state()
            .borrow()
            .windows
            .get(&window_id)
            .and_then(|slot| slot.handle);
        let Some(any_handle) = handle else {
            return;
        };
        if !cx.windows().contains(&any_handle) {
            let shared = self.clone();
            cx.defer(move |cx| shared.notify_window(cx, window_id));
            return;
        }
        let Some(view) = self.js_view_for_window(window_id, any_handle, cx) else {
            return;
        };
        view.update(cx, |_view, cx| cx.notify());
    }

    /// Drop every host-side trace of a window and tell JS to forget it. The JS
    /// call is idempotent; a window closed by `window.close()` was already
    /// forgotten on the JS side.
    fn forget_window(&self, window_id: u64) {
        {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            state.windows.remove(&window_id);
            state.focus.remove(&window_id);
            state.inputs.remove(&window_id);
            #[cfg(feature = "kit")]
            {
                state.kit_fields.remove(&window_id);
                state.kit_selects.remove(&window_id);
                state.kit_grids.remove(&window_id);
                state.kit_trees.remove(&window_id);
                state.kit_docks.remove(&window_id);
            }
            state.list_scroll.remove(&window_id);
            state.scroll.remove(&window_id);
            state.element_bounds.remove(&window_id);
            state.element_bounds_used.remove(&window_id);
            state.measure_pending.remove(&window_id);
            state.dom_editor_inputs.remove(&window_id);
            state.dom_view_origins.remove(&window_id);
            if let Some(host) = state.dom.as_mut() {
                host.unregister_window(window_id);
            }
        }
        if let Err(error) = self.call_global("__korvid_window_gone", &[JsValue::number(window_id as f64)]) {
            eprintln!("korvid: window close notification failed: {error}");
        }
    }

    /// Register the GPUI close observer once so externally closed windows are
    /// forgotten on the JS side too.
    fn install_window_closed_observer(&self, cx: &mut App) {
        if self.state().borrow().window_closed_subscription.is_some() {
            return;
        }
        let shared = self.clone();
        let subscription = cx.on_window_closed(move |_cx, window_id| {
            shared.handle_window_closed(window_id);
        });
        self.state().borrow_mut().window_closed_subscription = Some(subscription);
    }

    fn handle_window_closed(&self, window_id: gpui::WindowId) {
        let closed = {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            let found = state.windows.iter().find_map(|(id, slot)| {
                slot.handle
                    .filter(|handle| handle.window_id() == window_id)
                    .map(|_| *id)
            });
            if let Some(id) = found {
                state.windows.remove(&id);
                state.focus.remove(&id);
                state.inputs.remove(&id);
                #[cfg(feature = "kit")]
                {
                    state.kit_fields.remove(&id);
                    state.kit_selects.remove(&id);
                    state.kit_grids.remove(&id);
                    state.kit_trees.remove(&id);
                    state.kit_docks.remove(&id);
                }
                state.list_scroll.remove(&id);
                state.scroll.remove(&id);
                state.dom_editor_inputs.remove(&id);
                state.dom_view_origins.remove(&id);
                if let Some(host) = state.dom.as_mut() {
                    host.unregister_window(id);
                }
            }
            found
        };
        if let Some(id) = closed
            && let Err(error) = self.call_global("__korvid_window_gone", &[JsValue::number(id as f64)])
        {
            eprintln!("korvid: window close notification failed: {error}");
        }
    }

    /// Refresh the cached app-level facts (active window, clipboard snapshot)
    /// before any entry into JS, from a place that holds a `&mut App`.
    pub(crate) fn sync_app_state(&self, cx: &mut App) {
        let active = cx.active_window();
        let clipboard = cx.read_from_clipboard().and_then(|item| item.text());
        let state_rc = self.state();
        let mut state = state_rc.borrow_mut();
        state.clipboard = clipboard;
        for slot in state.windows.values_mut() {
            slot.info.is_active = slot.handle.is_some() && slot.handle == active;
        }
    }

    /// Record the live window geometry for the handle getters. The title is
    /// tracked separately (GPUI only reports it on macOS).
    pub(crate) fn update_window_info(&self, window_id: u64, window: &Window) {
        let captured = WindowInfo::capture(window);
        let state_rc = self.state();
        let mut state = state_rc.borrow_mut();
        if let Some(slot) = state.windows.get_mut(&window_id) {
            slot.info = WindowInfo {
                title: std::mem::take(&mut slot.info.title),
                ..captured
            };
        }
    }

    /// Run the effects queued by the last render of `window_id`.
    pub(crate) fn flush_effects(&self, window_id: u64) -> Result<(), String> {
        self.call_global("__korvid_flush_effects", &[JsValue::number(window_id as f64)])
            .map(|_| ())
    }

    /// Apply actions queued while rendering list items (notifications, opens,
    /// clipboard writes) after the current GPUI update finishes.
    pub(crate) fn schedule_effects_if_pending(&self, cx: &mut App) {
        if !self.has_pending_effects() {
            return;
        }
        let shared = self.clone();
        cx.defer(move |cx| shared.process_effects_app(cx));
    }

    /// Start collecting the focusable elements of one render. Handler ids are
    /// reset so a stale handler from the previous frame is never dispatched.
    pub(crate) fn begin_frame(&self, window_id: u64) {
        let state_rc = self.state();
        let mut state = state_rc.borrow_mut();
        state.in_frame_window = Some(window_id);
        state.focus_used.clear();
        state.inputs_used.clear();
        #[cfg(feature = "kit")]
        state.kit_fields_used.clear();
        state.scroll_used.clear();
        if let Some(used) = state.element_bounds_used.remove(&window_id) {
            let mut remove_map = false;
            if let Some(bounds) = state.element_bounds.get_mut(&window_id) {
                bounds.retain(|element_id, _| used.contains(element_id));
                remove_map = bounds.is_empty();
            }
            if remove_map {
                state.element_bounds.remove(&window_id);
            }
        }
        if let Some(entries) = state.focus.get_mut(&window_id) {
            for entry in entries.values_mut() {
                entry.focus_handler = None;
                entry.blur_handler = None;
            }
        }
    }

    /// Record the laid-out bounds of one element (called during prepaint).
    pub(crate) fn record_element_bounds(&self, window_id: u64, element_id: &str, bounds: Bounds<Pixels>) {
        let record = ElementBounds::capture(bounds);
        let state_rc = self.state();
        let mut state = state_rc.borrow_mut();
        state
            .element_bounds
            .entry(window_id)
            .or_default()
            .insert(element_id.to_owned(), record);
        state
            .element_bounds_used
            .entry(window_id)
            .or_default()
            .insert(element_id.to_owned());
    }

    /// Keep recorded bounds alive for elements inside a persistent child view
    /// (dock panels) that may not re-prepaint on every window frame.
    #[cfg(feature = "kit")]
    pub(crate) fn mark_element_bounds_used(&self, window_id: u64, element_ids: &[String]) {
        if element_ids.is_empty() {
            return;
        }
        let state_rc = self.state();
        let mut state = state_rc.borrow_mut();
        let used = state.element_bounds_used.entry(window_id).or_default();
        for element_id in element_ids {
            used.insert(element_id.clone());
        }
    }

    pub(crate) fn element_bounds_json(&self, window_id: u64, element_id: &str) -> Option<String> {
        self.state()
            .borrow()
            .element_bounds
            .get(&window_id)
            .and_then(|bounds| bounds.get(element_id))
            .map(|bounds| bounds.to_json())
    }

    /// Run the measure callbacks queued for the next layout pass. Called from a
    /// foreground task spawned at the end of `JsView::render`, after prepaint
    /// has recorded the frame's bounds.
    fn process_measures_app(&self, cx: &mut App) {
        self.sync_app_state(cx);
        let mut windows: Vec<u64> = {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            std::mem::take(&mut state.measure_pending).into_iter().collect()
        };
        windows.sort_unstable();
        for window_id in windows {
            if let Err(error) = self.call_global("__korvid_measurements", &[JsValue::number(window_id as f64)]) {
                eprintln!("korvid: measure callback error: {error}");
            }
        }
        self.process_effects_app(cx);
    }

    /// Drop focus handles and subscriptions for elements that left the tree.
    pub(crate) fn end_frame(&self, window_id: u64) {
        let state_rc = self.state();
        let mut state = state_rc.borrow_mut();
        let used = std::mem::take(&mut state.focus_used);
        if let Some(entries) = state.focus.get_mut(&window_id) {
            entries.retain(|element_id, _| used.contains(element_id));
        }
        let used_inputs = std::mem::take(&mut state.inputs_used);
        if let Some(entries) = state.inputs.get_mut(&window_id) {
            entries.retain(|element_id, _| used_inputs.contains(element_id));
        }
        #[cfg(feature = "kit")]
        {
            let used_fields = std::mem::take(&mut state.kit_fields_used);
            if let Some(entries) = state.kit_fields.get_mut(&window_id) {
                entries.retain(|element_id, _| used_fields.contains(element_id));
            }
            if let Some(entries) = state.kit_selects.get_mut(&window_id) {
                entries.retain(|element_id, _| used_fields.contains(element_id));
            }
            if let Some(entries) = state.kit_grids.get_mut(&window_id) {
                entries.retain(|element_id, _| used_fields.contains(element_id));
            }
            if let Some(entries) = state.kit_trees.get_mut(&window_id) {
                entries.retain(|element_id, _| used_fields.contains(element_id));
            }
            if let Some(entries) = state.kit_docks.get_mut(&window_id) {
                entries.retain(|element_id, _| used_fields.contains(element_id));
            }
        }
        let used_scroll = std::mem::take(&mut state.scroll_used);
        if let Some(entries) = state.scroll.get_mut(&window_id) {
            entries.retain(|element_id, _| used_scroll.contains(element_id));
        }
    }

    /// The text input entity for an element of a window, created on first
    /// render and retained across frames so text, selection and IME state
    /// survive JS re-renders. The latest descriptor props are synced in.
    pub(crate) fn input_entity_for(
        &self,
        window_id: u64,
        element_id: &str,
        focus_handle: FocusHandle,
        spec: InputSpec,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<TextInputState> {
        {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            state.inputs_used.insert(element_id.to_owned());
            if let Some(entity) = state
                .inputs
                .get(&window_id)
                .and_then(|entries| entries.get(element_id))
                .cloned()
            {
                drop(state);
                entity.update(cx, |input, _cx| input.sync(spec, window));
                return entity;
            }
        }
        let shared = self.clone();
        let entity = cx.new(|_cx| TextInputState::new(shared, window_id, focus_handle, spec.clone()));
        entity.update(cx, |input, _cx| input.sync(spec, window));
        self.state()
            .borrow_mut()
            .inputs
            .entry(window_id)
            .or_default()
            .insert(element_id.to_owned(), entity.clone());
        entity
    }

    /// The gpui-kit field state for a window element, created on first render
    /// and retained across frames and realm reloads so text, selection and
    /// focus survive. A component change for the same id replaces the slot.
    #[cfg(feature = "kit")]
    pub(crate) fn kit_field_for(
        &self,
        window_id: u64,
        element_id: &str,
        spec: crate::kit::fields::KitFieldSpec,
        window: &mut Window,
        cx: &mut App,
    ) -> crate::kit::fields::KitFieldHandle {
        let existing = {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            state.kit_fields_used.insert(element_id.to_owned());
            let fields = state.kit_fields.entry(window_id).or_default();
            match fields.get(element_id) {
                Some(slot) if slot.kind() == spec.kind && slot.language() == spec.language.as_deref() => {
                    Some((slot.handle(), slot.events()))
                }
                Some(_) => {
                    fields.remove(element_id);
                    None
                }
                None => None,
            }
        };
        if let Some((handle, events)) = existing {
            let input = spec.input_handler;
            let submit = spec.submit_handler;
            events.update(cx, |this, _cx| this.set_handlers(input, submit));
            crate::kit::fields::sync_field(&handle, &spec, window, cx);
            return handle;
        }
        let slot = crate::kit::fields::create_slot(self.clone(), window_id, &spec, window, cx);
        let handle = slot.handle();
        self.state()
            .borrow_mut()
            .kit_fields
            .entry(window_id)
            .or_default()
            .insert(element_id.to_owned(), slot);
        handle
    }

    /// The gpui-kit selector state for a window element, created on first
    /// render and retained across frames and realm reloads. Options are synced
    /// in place; a component or `searchable` change replaces the slot.
    #[cfg(feature = "kit")]
    pub(crate) fn kit_select_for(
        &self,
        window_id: u64,
        element_id: &str,
        spec: crate::kit::select::KitSelectSpec,
        window: &mut Window,
        cx: &mut App,
    ) -> crate::kit::select::KitSelectHandle {
        let existing = {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            state.kit_fields_used.insert(element_id.to_owned());
            let selects = state.kit_selects.entry(window_id).or_default();
            match selects.get(element_id) {
                Some(slot) if slot.kind() == spec.kind && slot.searchable() == spec.searchable => {
                    Some((slot.handle(), slot.events(), slot.options().to_vec()))
                }
                Some(_) => {
                    selects.remove(element_id);
                    None
                }
                None => None,
            }
        };
        if let Some((handle, events, options)) = existing {
            let change = spec.change_handler;
            events.update(cx, |this, _cx| this.set_change_handler(change));
            if options != spec.options {
                crate::kit::select::sync_options(&handle, &spec.options, window, cx);
                let state_rc = self.state();
                let mut state = state_rc.borrow_mut();
                if let Some(slot) = state
                    .kit_selects
                    .get_mut(&window_id)
                    .and_then(|entries| entries.get_mut(element_id))
                {
                    slot.set_options(spec.options.clone());
                }
            }
            crate::kit::select::sync_value(&handle, spec.value.as_deref(), window, cx);
            return handle;
        }
        let slot = crate::kit::select::create_slot(self.clone(), window_id, &spec, window, cx);
        let handle = slot.handle();
        self.state()
            .borrow_mut()
            .kit_selects
            .entry(window_id)
            .or_default()
            .insert(element_id.to_owned(), slot);
        handle
    }

    /// The gpui-kit grid state for a window element, created on first render
    /// and retained across frames and realm reloads. Rules and areas are synced
    /// only when the descriptor changes them, so user drags/resizes survive.
    #[cfg(feature = "kit")]
    pub(crate) fn kit_grid_for(
        &self,
        window_id: u64,
        element_id: &str,
        spec: crate::kit::grid::KitGridSpec,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<gpui_base::grid_layout::GridLayoutState> {
        let existing = {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            state.kit_fields_used.insert(element_id.to_owned());
            state
                .kit_grids
                .entry(window_id)
                .or_default()
                .get(element_id)
                .map(|slot| {
                    (
                        slot.state(),
                        slot.events(),
                        slot.columns(),
                        slot.draggable(),
                        slot.resizable(),
                        slot.applied_areas().to_vec(),
                    )
                })
        };
        if let Some((grid_state, events, columns, draggable, resizable, applied)) = existing {
            let change = spec.change_handler;
            events.update(cx, |this, _cx| this.set_change_handler(change));
            if columns != spec.columns {
                grid_state.update(cx, |state, cx| state.set_cols(spec.columns, cx));
            }
            if draggable != spec.draggable {
                grid_state.update(cx, |state, cx| state.set_draggable(spec.draggable, cx));
            }
            if resizable != spec.resizable {
                grid_state.update(cx, |state, cx| state.set_resizable(spec.resizable, cx));
            }
            if applied != spec.areas {
                let areas: Vec<gpui_base::grid_layout::GridArea> =
                    spec.areas.iter().map(crate::kit::grid::KitGridArea::to_area).collect();
                grid_state.update(cx, |state, cx| state.set_areas(areas, cx));
            }
            {
                let state_rc = self.state();
                let mut state = state_rc.borrow_mut();
                if let Some(slot) = state
                    .kit_grids
                    .get_mut(&window_id)
                    .and_then(|entries| entries.get_mut(element_id))
                {
                    slot.update_meta(&spec);
                }
            }
            return grid_state;
        }
        let slot = crate::kit::grid::create_slot(self.clone(), window_id, &spec, window, cx);
        let grid_state = slot.state();
        self.state()
            .borrow_mut()
            .kit_grids
            .entry(window_id)
            .or_default()
            .insert(element_id.to_owned(), slot);
        grid_state
    }

    /// The gpui-kit tree state for a window element, created on first render
    /// and retained across frames and realm reloads. Items and the controlled
    /// selection are synced in place; a `multiple` change replaces the slot.
    #[cfg(feature = "kit")]
    pub(crate) fn kit_tree_for(
        &self,
        window_id: u64,
        element_id: &str,
        spec: crate::kit::tree::KitTreeSpec,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<gpui_component::tree::TreeState> {
        let existing = {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            state.kit_fields_used.insert(element_id.to_owned());
            state
                .kit_trees
                .entry(window_id)
                .or_default()
                .get(element_id)
                .map(|slot| {
                    (
                        slot.state(),
                        slot.events(),
                        slot.multiple(),
                        slot.items().to_vec(),
                        slot.tree_items(),
                    )
                })
        };
        if let Some((tree_state, events, multiple, items, mut tree_items)) = existing {
            if multiple == spec.multiple {
                let select = spec.select_handler;
                let toggle = spec.toggle_handler;
                events.update(cx, |this, _cx| this.set_handlers(select, toggle));
                if items != spec.items {
                    let preserved = tree_state.read(cx).selected_item().map(|item| item.id.to_string());
                    let new_items = spec.items.clone();
                    let new_tree_items = crate::kit::tree::tree_items(&new_items);
                    crate::kit::tree::replace_items(&tree_state, &new_tree_items, cx);
                    if let Some(id) = preserved.as_deref()
                        && let Some(item) = crate::kit::tree::find_item(&new_tree_items, id)
                    {
                        crate::kit::tree::select_item(&tree_state, Some(item), cx);
                    }
                    tree_items = new_tree_items;
                    {
                        let state_rc = self.state();
                        let mut state = state_rc.borrow_mut();
                        if let Some(slot) = state
                            .kit_trees
                            .get_mut(&window_id)
                            .and_then(|entries| entries.get_mut(element_id))
                        {
                            slot.set_items(new_items, tree_items.clone());
                        }
                    }
                }
                match &spec.selection {
                    crate::kit::tree::KitTreeSelection::Absent => {}
                    crate::kit::tree::KitTreeSelection::Clear => {
                        let current = tree_state.read(cx).selected_item().map(|item| item.id.to_string());
                        if current.is_some() {
                            events.update(cx, |this, _cx| this.set_last(None, Vec::new()));
                            crate::kit::tree::select_item(&tree_state, None, cx);
                        }
                    }
                    crate::kit::tree::KitTreeSelection::Item(id) => {
                        let current = tree_state.read(cx).selected_item().map(|item| item.id.to_string());
                        if current.as_deref() != Some(id.as_str())
                            && let Some(item) = crate::kit::tree::find_item(&tree_items, id)
                        {
                            events.update(cx, |this, _cx| {
                                this.set_last(Some(id.clone()), vec![id.clone()]);
                            });
                            crate::kit::tree::select_item(&tree_state, Some(item), cx);
                        }
                    }
                }
                return tree_state;
            }
            let state_rc = self.state();
            state_rc
                .borrow_mut()
                .kit_trees
                .entry(window_id)
                .or_default()
                .remove(element_id);
        }
        let slot = crate::kit::tree::create_slot(self.clone(), window_id, &spec, window, cx);
        let tree_state = slot.state();
        self.state()
            .borrow_mut()
            .kit_trees
            .entry(window_id)
            .or_default()
            .insert(element_id.to_owned(), slot);
        tree_state
    }

    /// Remove a gpui-kit dock slot from the map for this render, marking it
    /// used so pruning keeps it when the descriptor still names it.
    #[cfg(feature = "kit")]
    pub(crate) fn take_kit_dock(&self, window_id: u64, element_id: &str) -> Option<crate::kit::dock::KitDockSlot> {
        let state_rc = self.state();
        let mut state = state_rc.borrow_mut();
        state.kit_fields_used.insert(element_id.to_owned());
        state.kit_docks.entry(window_id).or_default().remove(element_id)
    }

    /// Put a synced gpui-kit dock slot back into the map.
    #[cfg(feature = "kit")]
    pub(crate) fn put_kit_dock(&self, window_id: u64, element_id: &str, slot: crate::kit::dock::KitDockSlot) {
        self.state()
            .borrow_mut()
            .kit_docks
            .entry(window_id)
            .or_default()
            .insert(element_id.to_owned(), slot);
    }

    /// Test-only access to a rendered dock area for driving DockArea edits.
    #[cfg(all(test, feature = "kit"))]
    pub(crate) fn test_dock_area(
        &self,
        window_id: u64,
        element_id: &str,
    ) -> Option<gpui::Entity<gpui_component::dock::DockArea>> {
        self.state()
            .borrow()
            .kit_docks
            .get(&window_id)
            .and_then(|entries| entries.get(element_id))
            .map(crate::kit::dock::KitDockSlot::area)
    }

    /// The reusable focus handle for a focusable element of a window.
    pub(crate) fn list_scroll_handle(&self, window_id: u64, element_id: &str) -> gpui::UniformListScrollHandle {
        let state_rc = self.state();
        let mut state = state_rc.borrow_mut();
        state
            .list_scroll
            .entry(window_id)
            .or_default()
            .entry(element_id.to_owned())
            .or_default()
            .clone()
    }

    /// The scroll handle for an overflow container, created on first render and
    /// retained across frames and realm reloads so the scroll position survives.
    #[cfg_attr(not(feature = "kit"), allow(dead_code))]
    pub(crate) fn scroll_handle_for(&self, window_id: u64, element_id: &str) -> gpui::ScrollHandle {
        let state_rc = self.state();
        let mut state = state_rc.borrow_mut();
        state.scroll_used.insert(element_id.to_owned());
        state
            .scroll
            .entry(window_id)
            .or_default()
            .entry(element_id.to_owned())
            .or_default()
            .clone()
    }

    /// Make the carried theme visible to the new realm before its `main` runs,
    /// so modules that read `getTheme()` during startup see the live theme.
    #[cfg(feature = "kit")]
    fn copy_kit_theme(&self, target: &Shared) {
        let theme = self.state().borrow().kit_theme.clone();
        target.state().borrow_mut().kit_theme = theme;
    }

    #[cfg(feature = "kit")]
    fn kit_seed_system_appearance(&self, cx: &App) {
        let dark = crate::kit::appearance_is_dark(cx.window_appearance());
        self.state().borrow_mut().kit_theme.set_system_dark(dark);
    }

    #[cfg(feature = "kit")]
    fn apply_kit_theme(&self, cx: &mut App) {
        let spec = self.state().borrow().kit_theme.spec();
        let (snapshot, system_dark) = crate::kit::apply_theme(cx, &spec);
        let state_rc = self.state();
        let mut state = state_rc.borrow_mut();
        state.kit_theme.set_applied(snapshot, system_dark);
    }

    #[cfg(feature = "kit")]
    fn kit_appearance_changed(&self, appearance: gpui::WindowAppearance, cx: &mut App) {
        let dark = crate::kit::appearance_is_dark(appearance);
        let (changed, system_requested) = {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            let changed = state.kit_theme.system_dark() != dark;
            state.kit_theme.set_system_dark(dark);
            (changed, state.kit_theme.system_requested())
        };
        if !changed || !system_requested {
            return;
        }
        let spec = self.state().borrow().kit_theme.spec();
        let (snapshot, system_dark) = crate::kit::apply_theme_with_appearance(cx, &spec, appearance);
        let json = {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            state.kit_theme.set_applied(snapshot, system_dark);
            state.kit_theme.effective_json()
        };
        let _ = self.call_global("__korvid_kit_notify", &[JsValue::string(json)]);
    }

    pub(crate) fn focus_handle_for(&self, window_id: u64, element_id: &str, cx: &mut App) -> FocusHandle {
        let state_rc = self.state();
        let mut state = state_rc.borrow_mut();
        state.focus_used.insert(element_id.to_owned());
        let entries = state.focus.entry(window_id).or_default();
        match entries.get(element_id) {
            Some(entry) => entry.handle.clone(),
            None => {
                let handle = cx.focus_handle();
                entries.insert(
                    element_id.to_owned(),
                    FocusEntry {
                        handle: handle.clone(),
                        subscriptions: Vec::new(),
                        focus_handler: None,
                        blur_handler: None,
                    },
                );
                handle
            }
        }
    }

    /// Point an element's `onFocus`/`onBlur` handlers at this frame's handler
    /// ids, subscribing to the focus handle once per element lifetime.
    pub(crate) fn set_focus_handlers(
        &self,
        window_id: u64,
        element_id: &str,
        focus: Option<u64>,
        blur: Option<u64>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let handle = self.focus_handle_for(window_id, element_id, cx);
        let subscribe = {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            let mut subscribe = false;
            if let Some(entry) = state
                .focus
                .get_mut(&window_id)
                .and_then(|entries| entries.get_mut(element_id))
            {
                entry.focus_handler = focus;
                entry.blur_handler = blur;
                subscribe = entry.subscriptions.is_empty();
            }
            subscribe
        };
        if !subscribe {
            return;
        }
        let shared = self.clone();
        let id = element_id.to_owned();
        let focus_subscription = window.on_focus_in(&handle, cx, move |_window, cx| {
            shared.dispatch_focus_event(window_id, &id, true, cx);
        });
        let shared = self.clone();
        let id = element_id.to_owned();
        let blur_subscription = window.on_focus_out(&handle, cx, move |_event, _window, cx| {
            shared.dispatch_focus_event(window_id, &id, false, cx);
        });
        let state_rc = self.state();
        let mut state = state_rc.borrow_mut();
        if let Some(entry) = state
            .focus
            .get_mut(&window_id)
            .and_then(|entries| entries.get_mut(element_id))
        {
            entry.subscriptions.push(focus_subscription);
            entry.subscriptions.push(blur_subscription);
        }
    }

    fn dispatch_focus_event(&self, window_id: u64, element_id: &str, focused: bool, cx: &mut App) {
        let handler = {
            let state_rc = self.state();
            let state = state_rc.borrow();
            state
                .focus
                .get(&window_id)
                .and_then(|entries| entries.get(element_id))
                .and_then(|entry| {
                    if focused {
                        entry.focus_handler
                    } else {
                        entry.blur_handler
                    }
                })
        };
        if let Some(handler_id) = handler {
            self.dispatch(window_id, handler_id, "{}", cx);
        }
    }

    fn focus_target(&self, window_id: u64, element_id: &str) -> Option<FocusHandle> {
        let state_rc = self.state();
        let state = state_rc.borrow();
        state
            .focus
            .get(&window_id)
            .and_then(|entries| entries.get(element_id))
            .map(|entry| entry.handle.clone())
    }

    fn next_pump_delay(&self) -> Option<Duration> {
        let worker_delay = if self.state().borrow().workers.has_active() {
            Some(Duration::from_millis(16))
        } else {
            None
        };
        let process_delay = if self.state().borrow().processes.has_active() {
            Some(Duration::from_millis(16))
        } else {
            None
        };
        let socket_delay = if self.state().borrow().sockets.has_active() {
            Some(Duration::from_millis(16))
        } else {
            None
        };
        let dgram_delay = if self.state().borrow().dgram.has_active() {
            Some(Duration::from_millis(16))
        } else {
            None
        };
        let watch_delay = if self.state().borrow().fs_watch.has_active() {
            Some(Duration::from_millis(16))
        } else {
            None
        };
        let engine_rc = self.engine();
        let engine = engine_rc.borrow();
        let engine_delay = engine.next_timeout_ms().map(|milliseconds| {
            let milliseconds = if milliseconds.is_finite() {
                milliseconds.clamp(0.0, 86_400_000.0)
            } else {
                0.0
            };
            Duration::from_secs_f64(milliseconds / 1000.0)
        });
        let signal_delay = if self.state().borrow().signals.has_listeners() {
            Some(Duration::from_millis(16))
        } else {
            None
        };
        let mut delay: Option<Duration> = None;
        for candidate in [
            engine_delay,
            socket_delay,
            dgram_delay,
            watch_delay,
            worker_delay,
            process_delay,
            signal_delay,
        ]
        .into_iter()
        .flatten()
        {
            merge_pump_delay(&mut delay, candidate);
        }
        delay
    }

    fn next_ticket(&self) -> u64 {
        let state_rc = self.state();
        let mut state = state_rc.borrow_mut();
        state.next_ticket += 1;
        state.next_ticket
    }

    fn ticket_is_current(&self, ticket: u64) -> bool {
        self.state().borrow().next_ticket == ticket
    }

    fn timer_tick(&self, cx: &mut App) {
        self.sync_app_state(cx);
        self.run_jobs_logged();
        self.process_effects_app(cx);
    }

    fn run_jobs_logged(&self) {
        let error = {
            let engine_rc = self.engine();
            let mut engine = engine_rc.borrow_mut();
            let outcome = match engine.run_jobs() {
                Ok(()) => None,
                Err(error) => Some(describe_js_error(&mut engine, &error)),
            };
            self.state().borrow_mut().heap_stats_json = Some(v8_heap_statistics_json(&engine));
            outcome
        };
        if let Some(error) = error {
            eprintln!("korvid: unhandled error in a job: {error}");
        }
    }

    fn schedule_pump_app(&self, cx: &mut App) {
        let Some(delay) = self.next_pump_delay() else {
            return;
        };
        let ticket = self.next_ticket();
        let shared = self.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            cx.background_executor().timer(delay).await;
            if !shared.ticket_is_current(ticket) {
                return;
            }
            cx.update(|cx| shared.timer_tick(cx));
        })
        .detach();
    }

    /// Schedule the next animation frame requested from JS. A live window's
    /// next GPUI frame runs the callbacks before drawing; a 16 ms timer is
    /// armed as well so a closing or idle window never stalls the loop.
    fn schedule_animation_frame(&self, cx: &mut App) {
        let token = {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            if state.frame_scheduled || !state.frame_requested {
                return;
            }
            state.frame_scheduled = true;
            state.frame_epoch = state.frame_epoch.wrapping_add(1);
            state.frame_epoch
        };
        let handle = {
            let state_rc = self.state();
            let state = state_rc.borrow();
            let mut entries: Vec<(u64, AnyWindowHandle)> = state
                .windows
                .iter()
                .filter_map(|(id, slot)| slot.handle.map(|handle| (*id, handle)))
                .collect();
            entries.sort_by_key(|(id, _)| *id);
            entries.into_iter().next().map(|(_, handle)| handle)
        };
        if let Some(any_handle) = handle {
            let shared = self.clone();
            let _ = any_handle.update(cx, |_root, window, _cx| {
                window.on_next_frame(move |_window, cx| {
                    shared.run_animation_frame(cx, token);
                });
            });
        }
        let shared = self.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            cx.background_executor().timer(ANIMATION_FRAME_FALLBACK).await;
            cx.update(|cx| shared.run_animation_frame(cx, token));
        })
        .detach();
    }

    fn run_animation_frame(&self, cx: &mut App, token: u64) {
        {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            if !state.frame_scheduled || state.frame_epoch != token {
                return;
            }
            state.frame_scheduled = false;
            state.frame_requested = false;
        }
        self.sync_app_state(cx);
        let timestamp = monotonic_millis();
        if let Err(error) = self.call_global("__korvid_animation_frame", &[JsValue::number(timestamp)]) {
            eprintln!("korvid: animation frame error: {error}");
        }
        self.process_effects_app(cx);
    }

    /// Run `main(app)` and settle its effects without GPUI (the headless test
    /// renderer). Window opens resolve immediately with a synthesized window
    /// whose geometry comes from the options.
    pub(crate) fn launch_headless(&self, entry: PreparedEntry) -> Result<(), String> {
        let main = self.entry_main(entry)?;
        self.call_global("__korvid_run_main", &[main])
            .map_err(|error| format!("main(app) failed: {error}"))?;
        self.process_effects_headless()
    }

    pub(crate) fn headless_window_ids(&self) -> Vec<u64> {
        let mut ids: Vec<u64> = self.state().borrow().windows.keys().copied().collect();
        ids.sort_unstable();
        ids
    }

    /// Render a window's element description, then run the effects that render
    /// queued and pump jobs, matching the order of a GPUI frame.
    pub(crate) fn render_headless(&self, window_id: u64) -> Result<String, String> {
        self.deliver_process_events()?;
        self.deliver_stdin_events()?;
        self.deliver_signal_events()?;
        self.deliver_worker_events()?;
        self.deliver_socket_events()?;
        self.run_animation_frame_headless()?;
        let tree = self.render_json(window_id)?;
        self.flush_effects(window_id)?;
        self.process_effects_headless()?;
        Ok(tree)
    }

    pub(crate) fn dispatch_headless(&self, window_id: u64, handler_id: u64, event_json: &str) -> Result<(), String> {
        self.state().borrow_mut().stop_propagation = false;
        let result = self.call_global(
            "__korvid_dispatch",
            &[
                JsValue::number(window_id as f64),
                JsValue::number(handler_id as f64),
                JsValue::string(event_json),
            ],
        );
        self.state().borrow_mut().stop_propagation = false;
        result?;
        self.process_effects_headless()
    }

    fn process_effects_headless(&self) -> Result<(), String> {
        for _ in 0..MAX_HEADLESS_SETTLE_ROUNDS {
            self.deliver_process_events()?;
            self.deliver_stdin_events()?;
            self.deliver_signal_events()?;
            self.deliver_worker_events()?;
            self.deliver_socket_events()?;
            let (actions, opens) = {
                let state_rc = self.state();
                let mut state = state_rc.borrow_mut();
                // Nothing renders implicitly in headless mode; dirty marks are
                // consumed by the next explicit `render`.
                state.dirty.clear();
                (
                    std::mem::take(&mut state.actions),
                    std::mem::take(&mut state.pending_opens),
                )
            };
            for open in opens {
                self.open_window_headless(open)?;
            }
            for action in actions {
                self.apply_action_headless(action)?;
            }
            self.run_fetches_headless()?;
            self.run_jobs_headless()?;
            let pending = {
                let state_rc = self.state();
                let state = state_rc.borrow();
                !state.actions.is_empty() || !state.pending_opens.is_empty() || !state.fetch_jobs.is_empty()
            };
            if !pending {
                return Ok(());
            }
        }
        Err(format!(
            "headless host did not settle after {MAX_HEADLESS_SETTLE_ROUNDS} rounds of queued actions or windows"
        ))
    }

    fn open_window_headless(&self, open: PendingOpen) -> Result<(), String> {
        let PendingOpen { window_id, options } = open;
        let width = options.width.unwrap_or(DEFAULT_WIDTH) as f32;
        let height = options.height.unwrap_or(DEFAULT_HEIGHT) as f32;
        {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            for slot in state.windows.values_mut() {
                slot.info.is_active = false;
            }
            state.windows.insert(
                window_id,
                WindowSlot {
                    handle: None,
                    view: None,
                    info: WindowInfo {
                        title: options.title.clone().unwrap_or_default(),
                        origin_x: options.x.unwrap_or(0.0) as f32,
                        origin_y: options.y.unwrap_or(0.0) as f32,
                        width,
                        height,
                        viewport_width: width,
                        viewport_height: height,
                        is_active: true,
                    },
                },
            );
        }
        self.call_global("__korvid_resolve_open", &[JsValue::number(window_id as f64)])
            .map(|_| ())
    }

    fn apply_action_headless(&self, action: Action) -> Result<(), String> {
        match action {
            Action::Window { window_id, action } => {
                if !self.state().borrow().windows.contains_key(&window_id) {
                    return Ok(());
                }
                match action {
                    WindowAction::SetTitle(title) => {
                        if let Some(slot) = self.state().borrow_mut().windows.get_mut(&window_id) {
                            slot.info.title = title;
                        }
                    }
                    WindowAction::Close => self.forget_window_headless(window_id)?,
                    // There is no frame loop to invalidate and no focus system
                    // to move; the next explicit render sees the latest state.
                    WindowAction::Refresh | WindowAction::Focus(_) | WindowAction::ScrollListToItem(_) => {}
                    WindowAction::Activate => {
                        let state_rc = self.state();
                        let mut state = state_rc.borrow_mut();
                        for (id, slot) in state.windows.iter_mut() {
                            slot.info.is_active = *id == window_id;
                        }
                    }
                }
            }
            Action::App(AppAction::Quit) => {
                self.state().borrow_mut().quitting = true;
            }
            Action::App(AppAction::Activate(_)) => {}
            Action::App(AppAction::ClipboardWrite(text)) => {
                self.state().borrow_mut().clipboard = Some(text);
            }
            #[cfg(feature = "kit")]
            Action::KitTheme => {}
        }
        Ok(())
    }

    fn forget_window_headless(&self, window_id: u64) -> Result<(), String> {
        {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            let was_active = state.windows.remove(&window_id).is_some_and(|slot| slot.info.is_active);
            state.windows.remove(&window_id);
            state.focus.remove(&window_id);
            state.inputs.remove(&window_id);
            #[cfg(feature = "kit")]
            {
                state.kit_fields.remove(&window_id);
                state.kit_selects.remove(&window_id);
                state.kit_grids.remove(&window_id);
                state.kit_trees.remove(&window_id);
                state.kit_docks.remove(&window_id);
            }
            state.list_scroll.remove(&window_id);
            state.scroll.remove(&window_id);
            state.element_bounds.remove(&window_id);
            state.element_bounds_used.remove(&window_id);
            state.measure_pending.remove(&window_id);
            state.dom_editor_inputs.remove(&window_id);
            state.dom_view_origins.remove(&window_id);
            if was_active {
                let next = state.windows.keys().min().copied();
                if let Some(next) = next
                    && let Some(slot) = state.windows.get_mut(&next)
                {
                    slot.info.is_active = true;
                }
            }
        }
        self.call_global("__korvid_window_gone", &[JsValue::number(window_id as f64)])
            .map(|_| ())
    }

    /// One headless test pump turn: deliver queued process, worker and socket
    /// events, then run due timers and promise/timer jobs.
    pub(crate) fn pump_test_events(&self) -> Result<(), String> {
        self.deliver_process_events()?;
        self.deliver_stdin_events()?;
        self.deliver_signal_events()?;
        self.deliver_worker_events()?;
        self.deliver_socket_events()?;
        self.run_jobs_headless()
    }

    pub(crate) fn run_jobs_headless(&self) -> Result<(), String> {
        let error = {
            let engine_rc = self.engine();
            let mut engine = engine_rc.borrow_mut();
            let outcome = match engine.run_jobs() {
                Ok(()) => None,
                Err(error) => Some(describe_js_error(&mut engine, &error)),
            };
            self.state().borrow_mut().heap_stats_json = Some(v8_heap_statistics_json(&engine));
            outcome
        };
        match error {
            None => Ok(()),
            Some(error) => Err(format!("unhandled error in a job: {error}")),
        }
    }

    /// Run one pending animation frame before a headless render, so each
    /// explicit `render` advances the same callbacks a GPUI frame would.
    fn run_animation_frame_headless(&self) -> Result<(), String> {
        {
            let state_rc = self.state();
            let mut state = state_rc.borrow_mut();
            if state.frame_scheduled || !state.frame_requested {
                return Ok(());
            }
            state.frame_requested = false;
        }
        let timestamp = monotonic_millis();
        self.call_global("__korvid_animation_frame", &[JsValue::number(timestamp)])?;
        self.process_effects_headless()
    }
}

fn host_callbacks() -> HostCallbacks {
    HostCallbacks {
        console_log: Some(Box::new(|text| println!("{text}"))),
        console_info: Some(Box::new(|text| println!("{text}"))),
        console_debug: Some(Box::new(|text| println!("{text}"))),
        console_warn: Some(Box::new(|text| eprintln!("{text}"))),
        console_error: Some(Box::new(|text| eprintln!("{text}"))),
        // Slag calls this for a rejection and for the first handler attached
        // to a promise; a handler attached to a pending promise has no reason
        // text and is not a rejection to report.
        promise_rejection: Some(Box::new(|text| {
            if !text.is_empty() {
                eprintln!("korvid: unhandled promise rejection: {text}");
            }
        })),
        ..HostCallbacks::default()
    }
}

fn module_kind(kind: FileKind) -> ModuleSourceKind {
    match kind {
        FileKind::Js => ModuleSourceKind::Js,
        FileKind::Json => ModuleSourceKind::Json,
        FileKind::Text => ModuleSourceKind::Text,
        FileKind::Bytes => ModuleSourceKind::Bytes,
    }
}

pub(crate) fn describe_js_error(context: &mut JsContext, error: &JsError) -> String {
    if let Some(value) = error.value {
        let rendered = context.describe_thrown(&JsValue::from(value));
        if !rendered.is_empty() {
            return rendered;
        }
    }
    error.message.clone()
}

/// Like [`describe_js_error`], but positions a span in `source` and maps it
/// back to the original TypeScript coordinates when a transpile map exists.
fn describe_module_error(
    context: &mut JsContext,
    error: &JsError,
    source: Option<&str>,
    map: Option<&ts::SourceMap>,
) -> String {
    if let Some(value) = error.value {
        let rendered = context.describe_thrown(&JsValue::from(value));
        if !rendered.is_empty() {
            return rendered;
        }
    }
    if let (Some(span), Some(source)) = (error.span, source) {
        let generated = ts::position_at_utf16(source, span.start);
        let position = map
            .and_then(|map| map.original_position(generated))
            .unwrap_or(generated);
        return format!("{}:{}: {}", position.line, position.column, error.message);
    }
    error.message.clone()
}

/// The diagnostic for a module that did not finish evaluating: an errored
/// module's thrown value, or the status it stopped in.
fn entry_failure(engine: &mut JsContext, entry_path: &str, entry: &JsModule) -> String {
    match entry.status() {
        ModuleStatus::Errored => {
            let message = match entry.exception() {
                Some(value) => engine.describe_thrown(&JsValue::from(value)),
                None => "module evaluation failed".to_owned(),
            };
            format!("entry module `{entry_path}` failed to evaluate: {message}")
        }
        status => format!("entry module `{entry_path}` did not finish evaluating ({status:?})"),
    }
}

fn install_bridge(context: &mut JsContext, shared: &Shared) -> Result<(), JsError> {
    let bridge = context.create_object()?;

    let async_current = context.create_function(
        "asyncContextCurrent",
        0,
        Box::new(|call| {
            let id = call.current_async_context()?;
            Ok(JsValue::number(id as f64))
        }),
    )?;
    bridge.set("asyncContextCurrent", async_current)?;

    let async_set = context.create_function(
        "asyncContextSet",
        1,
        Box::new(|call| {
            let id = arg_u64(call, 0, "asyncContextSet id")?;
            let previous = call.set_async_context(id as usize)?;
            Ok(JsValue::number(previous as f64))
        }),
    )?;
    bridge.set("asyncContextSet", async_set)?;

    let open_shared = shared.clone();
    let open = context.create_function(
        "openWindow",
        2,
        Box::new(move |call| native_open_window(call, &open_shared)),
    )?;
    bridge.set("openWindow", open)?;

    let notify_shared = shared.clone();
    let notify = context.create_function("notify", 1, Box::new(move |call| native_notify(call, &notify_shared)))?;
    bridge.set("notify", notify)?;

    let shared_buffer_rewrap = context.create_function(
        "sharedBufferRewrap",
        1,
        Box::new(|call| {
            let message = "sharedBufferRewrap: expected a SharedArrayBuffer";
            let value = call.arg(0).ok_or_else(|| type_error(message))?;
            let Some(info) = slag::buffer_info(&value) else {
                return Err(type_error(message));
            };
            if !info.is_shared {
                return Err(type_error(message));
            }
            call.shared_array_buffer_from_shared(info.block, info.byte_length)
        }),
    )?;
    bridge.set("sharedBufferRewrap", shared_buffer_rewrap)?;

    let stop_shared = shared.clone();
    let stop_propagation = context.create_function(
        "stopPropagation",
        0,
        Box::new(move |call| native_stop_propagation(call, &stop_shared)),
    )?;
    bridge.set("stopPropagation", stop_propagation)?;

    let request_frame_shared = shared.clone();
    let request_frame = context.create_function(
        "requestFrame",
        0,
        Box::new(move |call| native_request_frame(call, &request_frame_shared)),
    )?;
    bridge.set("requestFrame", request_frame)?;

    let window_shared = shared.clone();
    let window_action = context.create_function(
        "windowAction",
        3,
        Box::new(move |call| native_window_action(call, &window_shared)),
    )?;
    bridge.set("windowAction", window_action)?;

    let app_shared = shared.clone();
    let app_action = context.create_function(
        "appAction",
        2,
        Box::new(move |call| native_app_action(call, &app_shared)),
    )?;
    bridge.set("appAction", app_action)?;

    let info_shared = shared.clone();
    let window_info = context.create_function(
        "windowInfo",
        1,
        Box::new(move |call| native_window_info(call, &info_shared)),
    )?;
    bridge.set("windowInfo", window_info)?;

    let bounds_shared = shared.clone();
    let element_bounds = context.create_function(
        "elementBounds",
        2,
        Box::new(move |call| native_element_bounds(call, &bounds_shared)),
    )?;
    bridge.set("elementBounds", element_bounds)?;

    let measure_shared = shared.clone();
    let request_measure = context.create_function(
        "requestMeasure",
        1,
        Box::new(move |call| native_request_measure(call, &measure_shared)),
    )?;
    bridge.set("requestMeasure", request_measure)?;

    let read_shared = shared.clone();
    let clipboard_read = context.create_function(
        "clipboardRead",
        0,
        Box::new(move |call| native_clipboard_read(call, &read_shared)),
    )?;
    bridge.set("clipboardRead", clipboard_read)?;

    let write_shared = shared.clone();
    let clipboard_write = context.create_function(
        "clipboardWrite",
        1,
        Box::new(move |call| native_clipboard_write(call, &write_shared)),
    )?;
    bridge.set("clipboardWrite", clipboard_write)?;

    let active_shared = shared.clone();
    let active_window = context.create_function(
        "activeWindow",
        0,
        Box::new(move |call| native_active_window(call, &active_shared)),
    )?;
    bridge.set("activeWindow", active_window)?;

    let monotonic_now = context.create_function(
        "monotonicNow",
        0,
        Box::new(|_call| Ok(JsValue::number(monotonic_millis()))),
    )?;
    bridge.set("monotonicNow", monotonic_now)?;

    let argv_shared = shared.clone();
    let process_argv = context.create_function(
        "processArgv",
        0,
        Box::new(move |call| native_process_argv(call, &argv_shared)),
    )?;
    bridge.set("processArgv", process_argv)?;

    let process_cwd = context.create_function(
        "processCwd",
        0,
        Box::new(|_call| {
            let cwd = std::env::current_dir()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default();
            Ok(JsValue::string(cwd))
        }),
    )?;
    bridge.set("processCwd", process_cwd)?;

    let process_chdir_shared = shared.clone();
    let process_chdir = context.create_function(
        "processChdir",
        1,
        Box::new(move |call| native_process_chdir(call, &process_chdir_shared)),
    )?;
    bridge.set("processChdir", process_chdir)?;

    let process_platform = context.create_function(
        "processPlatform",
        0,
        Box::new(|_call| Ok(JsValue::string(node_platform()))),
    )?;
    bridge.set("processPlatform", process_platform)?;

    let process_arch = context.create_function("processArch", 0, Box::new(|_call| Ok(JsValue::string(node_arch()))))?;
    bridge.set("processArch", process_arch)?;

    let process_version = context.create_function(
        "processVersion",
        0,
        Box::new(|_call| Ok(JsValue::string(env!("CARGO_PKG_VERSION")))),
    )?;
    bridge.set("processVersion", process_version)?;

    let process_napi_version = context.create_function(
        "processNapiVersion",
        0,
        Box::new(|_call| {
            Ok(match crate::napi_version() {
                Some(version) => JsValue::string(version.to_string()),
                None => JsValue::null(),
            })
        }),
    )?;
    bridge.set("processNapiVersion", process_napi_version)?;

    let napi_load_shared = shared.clone();
    let napi_load = context.create_function(
        "napiLoad",
        1,
        Box::new(move |call| native_napi_load(call, &napi_load_shared)),
    )?;
    bridge.set("napiLoad", napi_load)?;

    let napi_load_addon_shared = shared.clone();
    let napi_load_addon = context.create_function(
        "napiLoadAddon",
        1,
        Box::new(move |call| native_napi_load_addon(call, &napi_load_addon_shared)),
    )?;
    bridge.set("napiLoadAddon", napi_load_addon)?;

    let napi_load_package_shared = shared.clone();
    let napi_load_package = context.create_function(
        "napiLoadPackage",
        1,
        Box::new(move |call| native_napi_load_package(call, &napi_load_package_shared)),
    )?;
    bridge.set("napiLoadPackage", napi_load_package)?;

    let process_pid = context.create_function(
        "processPid",
        0,
        Box::new(|_call| Ok(JsValue::number(f64::from(std::process::id())))),
    )?;
    bridge.set("processPid", process_pid)?;

    let process_ppid = context.create_function(
        "processPpid",
        0,
        Box::new(|_call| Ok(JsValue::number(f64::from(crate::process::current_ppid())))),
    )?;
    bridge.set("processPpid", process_ppid)?;

    let os_system_info = context.create_function(
        "osSystemInfo",
        0,
        Box::new(|_call| Ok(JsValue::string(os_system_info_json()))),
    )?;
    bridge.set("osSystemInfo", os_system_info)?;

    let os_homedir = context.create_function("osHomedir", 0, Box::new(|_call| Ok(JsValue::string(os_homedir()))))?;
    bridge.set("osHomedir", os_homedir)?;

    let os_tmpdir = context.create_function("osTmpdir", 0, Box::new(|_call| Ok(JsValue::string(os_tmpdir()))))?;
    bridge.set("osTmpdir", os_tmpdir)?;

    let os_user_info = context.create_function(
        "osUserInfo",
        0,
        Box::new(|_call| Ok(JsValue::string(os_user_info_json()))),
    )?;
    bridge.set("osUserInfo", os_user_info)?;

    let os_constants = context.create_function(
        "osConstants",
        0,
        Box::new(|_call| Ok(JsValue::string(os_constants_json()))),
    )?;
    bridge.set("osConstants", os_constants)?;

    let tty_isatty = context.create_function(
        "ttyIsatty",
        1,
        Box::new(|call| {
            use std::io::IsTerminal;
            let fd = call.arg(0).and_then(|value| value.as_number());
            let is_tty = match fd {
                Some(value) if value.is_finite() && value.fract() == 0.0 => match value as i64 {
                    0 => std::io::stdin().is_terminal(),
                    1 => std::io::stdout().is_terminal(),
                    2 => std::io::stderr().is_terminal(),
                    _ => false,
                },
                _ => false,
            };
            Ok(JsValue::boolean(is_tty))
        }),
    )?;
    bridge.set("ttyIsatty", tty_isatty)?;

    let dns_lookup_shared = shared.clone();
    let dns_lookup = context.create_function(
        "dnsLookup",
        1,
        Box::new(move |call| native_dns_lookup(call, &dns_lookup_shared)),
    )?;
    bridge.set("dnsLookup", dns_lookup)?;

    let dns_get_servers = context.create_function(
        "dnsGetServers",
        0,
        Box::new(|_call| Ok(JsValue::string(dns_servers_json()))),
    )?;
    bridge.set("dnsGetServers", dns_get_servers)?;

    let process_exit_shared = shared.clone();
    let process_exit = context.create_function(
        "processExit",
        1,
        Box::new(move |call| native_process_exit(call, &process_exit_shared)),
    )?;
    bridge.set("processExit", process_exit)?;

    let process_kill_pid_shared = shared.clone();
    let process_kill_pid = context.create_function(
        "processKillPid",
        2,
        Box::new(move |call| native_process_kill_pid(call, &process_kill_pid_shared)),
    )?;
    bridge.set("processKillPid", process_kill_pid)?;

    let list_shared = shared.clone();
    let asset_list = context.create_function(
        "assetList",
        0,
        Box::new(move |call| native_asset_list(call, &list_shared)),
    )?;
    bridge.set("assetList", asset_list)?;

    let has_shared = shared.clone();
    let asset_has =
        context.create_function("assetHas", 1, Box::new(move |call| native_asset_has(call, &has_shared)))?;
    bridge.set("assetHas", asset_has)?;

    let read_shared = shared.clone();
    let asset_read = context.create_function(
        "assetReadBase64",
        1,
        Box::new(move |call| native_asset_read_base64(call, &read_shared)),
    )?;
    bridge.set("assetReadBase64", asset_read)?;

    let text_shared = shared.clone();
    let asset_read_text = context.create_function(
        "assetReadText",
        1,
        Box::new(move |call| native_asset_read_text(call, &text_shared)),
    )?;
    bridge.set("assetReadText", asset_read_text)?;

    let storage_get_shared = shared.clone();
    let storage_get = context.create_function(
        "storageGet",
        2,
        Box::new(move |call| native_storage_get(call, &storage_get_shared)),
    )?;
    bridge.set("storageGet", storage_get)?;

    let storage_set_shared = shared.clone();
    let storage_set = context.create_function(
        "storageSet",
        3,
        Box::new(move |call| native_storage_set(call, &storage_set_shared)),
    )?;
    bridge.set("storageSet", storage_set)?;

    let storage_remove_shared = shared.clone();
    let storage_remove = context.create_function(
        "storageRemove",
        2,
        Box::new(move |call| native_storage_remove(call, &storage_remove_shared)),
    )?;
    bridge.set("storageRemove", storage_remove)?;

    let storage_clear_shared = shared.clone();
    let storage_clear = context.create_function(
        "storageClear",
        1,
        Box::new(move |call| native_storage_clear(call, &storage_clear_shared)),
    )?;
    bridge.set("storageClear", storage_clear)?;

    let storage_keys_shared = shared.clone();
    let storage_keys = context.create_function(
        "storageKeys",
        1,
        Box::new(move |call| native_storage_keys(call, &storage_keys_shared)),
    )?;
    bridge.set("storageKeys", storage_keys)?;

    let fetch_start_shared = shared.clone();
    let fetch_start = context.create_function(
        "fetchStart",
        1,
        Box::new(move |call| native_fetch_start(call, &fetch_start_shared)),
    )?;
    bridge.set("fetchStart", fetch_start)?;

    let fetch_abort_shared = shared.clone();
    let fetch_abort = context.create_function(
        "fetchAbort",
        1,
        Box::new(move |call| native_fetch_abort(call, &fetch_abort_shared)),
    )?;
    bridge.set("fetchAbort", fetch_abort)?;

    let utf8_is_valid = context.create_function("utf8IsValid", 1, Box::new(native_utf8_is_valid))?;
    bridge.set("utf8IsValid", utf8_is_valid)?;

    let zlib_sync = context.create_function("zlibSync", 3, Box::new(native_zlib_sync))?;
    bridge.set("zlibSync", zlib_sync)?;

    let zlib_create_shared = shared.clone();
    let zlib_create = context.create_function(
        "zlibCreate",
        2,
        Box::new(move |call| native_zlib_create(call, &zlib_create_shared)),
    )?;
    bridge.set("zlibCreate", zlib_create)?;

    let zlib_process_shared = shared.clone();
    let zlib_process = context.create_function(
        "zlibProcess",
        3,
        Box::new(move |call| native_zlib_process(call, &zlib_process_shared)),
    )?;
    bridge.set("zlibProcess", zlib_process)?;

    let zlib_reset_shared = shared.clone();
    let zlib_reset = context.create_function(
        "zlibReset",
        1,
        Box::new(move |call| native_zlib_reset(call, &zlib_reset_shared)),
    )?;
    bridge.set("zlibReset", zlib_reset)?;

    let zlib_close_shared = shared.clone();
    let zlib_close = context.create_function(
        "zlibClose",
        1,
        Box::new(move |call| native_zlib_close(call, &zlib_close_shared)),
    )?;
    bridge.set("zlibClose", zlib_close)?;

    let crypto_random = context.create_function("cryptoRandomBytes", 1, Box::new(native_crypto_random_bytes))?;
    bridge.set("cryptoRandomBytes", crypto_random)?;

    let crypto_hash_fn = context.create_function("cryptoHash", 2, Box::new(native_crypto_hash))?;
    bridge.set("cryptoHash", crypto_hash_fn)?;

    let tls_system_roots_fn = context.create_function("tlsSystemRoots", 0, Box::new(native_tls_system_roots))?;
    bridge.set("tlsSystemRoots", tls_system_roots_fn)?;

    let net_connect_shared = shared.clone();
    let net_connect = context.create_function(
        "netConnect",
        3,
        Box::new(move |call| native_net_connect(call, &net_connect_shared)),
    )?;
    bridge.set("netConnect", net_connect)?;

    let net_start_tls_shared = shared.clone();
    let net_start_tls = context.create_function(
        "netStartTls",
        2,
        Box::new(move |call| native_net_start_tls(call, &net_start_tls_shared)),
    )?;
    bridge.set("netStartTls", net_start_tls)?;

    let net_listen_shared = shared.clone();
    let net_listen = context.create_function(
        "netListen",
        3,
        Box::new(move |call| native_net_listen(call, &net_listen_shared)),
    )?;
    bridge.set("netListen", net_listen)?;

    let net_server_close_shared = shared.clone();
    let net_server_close = context.create_function(
        "netServerClose",
        1,
        Box::new(move |call| native_net_server_close(call, &net_server_close_shared)),
    )?;
    bridge.set("netServerClose", net_server_close)?;

    let net_write_shared = shared.clone();
    let net_write = context.create_function(
        "netWrite",
        2,
        Box::new(move |call| native_net_write(call, &net_write_shared)),
    )?;
    bridge.set("netWrite", net_write)?;

    let net_end_shared = shared.clone();
    let net_end = context.create_function("netEnd", 1, Box::new(move |call| native_net_end(call, &net_end_shared)))?;
    bridge.set("netEnd", net_end)?;

    let net_destroy_shared = shared.clone();
    let net_destroy = context.create_function(
        "netDestroy",
        1,
        Box::new(move |call| native_net_destroy(call, &net_destroy_shared)),
    )?;
    bridge.set("netDestroy", net_destroy)?;

    let poll_sockets_shared = shared.clone();
    let poll_sockets = context.create_function(
        "pollSocketEvents",
        0,
        Box::new(move |call| native_poll_socket_events(call, &poll_sockets_shared)),
    )?;
    bridge.set("pollSocketEvents", poll_sockets)?;

    let fs_write_file_shared = shared.clone();
    let fs_write_file = context.create_function(
        "fsWriteFile",
        3,
        Box::new(move |call| native_fs_write_file(call, &fs_write_file_shared)),
    )?;
    bridge.set("fsWriteFile", fs_write_file)?;

    let fs_mkdir_shared = shared.clone();
    let fs_mkdir = context.create_function(
        "fsMkdir",
        2,
        Box::new(move |call| native_fs_mkdir(call, &fs_mkdir_shared)),
    )?;
    bridge.set("fsMkdir", fs_mkdir)?;

    let fs_remove_shared = shared.clone();
    let fs_remove = context.create_function(
        "fsRemove",
        3,
        Box::new(move |call| native_fs_remove(call, &fs_remove_shared)),
    )?;
    bridge.set("fsRemove", fs_remove)?;

    let fs_rename_shared = shared.clone();
    let fs_rename = context.create_function(
        "fsRename",
        2,
        Box::new(move |call| native_fs_rename(call, &fs_rename_shared)),
    )?;
    bridge.set("fsRename", fs_rename)?;

    let fs_copy_file_shared = shared.clone();
    let fs_copy_file = context.create_function(
        "fsCopyFile",
        2,
        Box::new(move |call| native_fs_copy_file(call, &fs_copy_file_shared)),
    )?;
    bridge.set("fsCopyFile", fs_copy_file)?;

    let fs_realpath_shared = shared.clone();
    let fs_realpath = context.create_function(
        "fsRealpath",
        1,
        Box::new(move |call| native_fs_realpath(call, &fs_realpath_shared)),
    )?;
    bridge.set("fsRealpath", fs_realpath)?;

    let fs_stat_shared = shared.clone();
    let fs_stat = context.create_function("fsStat", 2, Box::new(move |call| native_fs_stat(call, &fs_stat_shared)))?;
    bridge.set("fsStat", fs_stat)?;

    let fs_chmod_shared = shared.clone();
    let fs_chmod = context.create_function(
        "fsChmod",
        2,
        Box::new(move |call| native_fs_chmod(call, &fs_chmod_shared)),
    )?;
    bridge.set("fsChmod", fs_chmod)?;

    let fs_symlink_shared = shared.clone();
    let fs_symlink = context.create_function(
        "fsSymlink",
        2,
        Box::new(move |call| native_fs_symlink(call, &fs_symlink_shared)),
    )?;
    bridge.set("fsSymlink", fs_symlink)?;

    let fs_readlink_shared = shared.clone();
    let fs_readlink = context.create_function(
        "fsReadlink",
        1,
        Box::new(move |call| native_fs_readlink(call, &fs_readlink_shared)),
    )?;
    bridge.set("fsReadlink", fs_readlink)?;

    let fs_link_shared = shared.clone();
    let fs_link = context.create_function("fsLink", 2, Box::new(move |call| native_fs_link(call, &fs_link_shared)))?;
    bridge.set("fsLink", fs_link)?;

    let v8_heap_statistics_shared = shared.clone();
    let v8_heap_statistics = context.create_function(
        "v8HeapStatistics",
        0,
        Box::new(move |call| native_v8_heap_statistics(call, &v8_heap_statistics_shared)),
    )?;
    bridge.set("v8HeapStatistics", v8_heap_statistics)?;

    let fs_open_shared = shared.clone();
    let fs_open = context.create_function("fsOpen", 2, Box::new(move |call| native_fs_open(call, &fs_open_shared)))?;
    bridge.set("fsOpen", fs_open)?;

    let fs_read_fd_shared = shared.clone();
    let fs_read_fd = context.create_function(
        "fsReadFd",
        3,
        Box::new(move |call| native_fs_read_fd(call, &fs_read_fd_shared)),
    )?;
    bridge.set("fsReadFd", fs_read_fd)?;

    let fs_write_fd_shared = shared.clone();
    let fs_write_fd = context.create_function(
        "fsWriteFd",
        3,
        Box::new(move |call| native_fs_write_fd(call, &fs_write_fd_shared)),
    )?;
    bridge.set("fsWriteFd", fs_write_fd)?;

    let fs_close_fd_shared = shared.clone();
    let fs_close_fd = context.create_function(
        "fsCloseFd",
        1,
        Box::new(move |call| native_fs_close_fd(call, &fs_close_fd_shared)),
    )?;
    bridge.set("fsCloseFd", fs_close_fd)?;

    let fs_stat_fd_shared = shared.clone();
    let fs_stat_fd = context.create_function(
        "fsStatFd",
        1,
        Box::new(move |call| native_fs_stat_fd(call, &fs_stat_fd_shared)),
    )?;
    bridge.set("fsStatFd", fs_stat_fd)?;

    let fs_ftruncate_shared = shared.clone();
    let fs_ftruncate = context.create_function(
        "fsFtruncate",
        2,
        Box::new(move |call| native_fs_ftruncate(call, &fs_ftruncate_shared)),
    )?;
    bridge.set("fsFtruncate", fs_ftruncate)?;

    let fs_watch_start_shared = shared.clone();
    let fs_watch_start = context.create_function(
        "fsWatchStart",
        2,
        Box::new(move |call| native_fs_watch_start(call, &fs_watch_start_shared)),
    )?;
    bridge.set("fsWatchStart", fs_watch_start)?;

    let fs_watch_close_shared = shared.clone();
    let fs_watch_close = context.create_function(
        "fsWatchClose",
        1,
        Box::new(move |call| native_fs_watch_close(call, &fs_watch_close_shared)),
    )?;
    bridge.set("fsWatchClose", fs_watch_close)?;

    let dgram_create_shared = shared.clone();
    let dgram_create = context.create_function(
        "dgramCreate",
        0,
        Box::new(move |call| native_dgram_create(call, &dgram_create_shared)),
    )?;
    bridge.set("dgramCreate", dgram_create)?;

    let dgram_bind_shared = shared.clone();
    let dgram_bind = context.create_function(
        "dgramBind",
        3,
        Box::new(move |call| native_dgram_bind(call, &dgram_bind_shared)),
    )?;
    bridge.set("dgramBind", dgram_bind)?;

    let dgram_connect_shared = shared.clone();
    let dgram_connect = context.create_function(
        "dgramConnect",
        3,
        Box::new(move |call| native_dgram_connect(call, &dgram_connect_shared)),
    )?;
    bridge.set("dgramConnect", dgram_connect)?;

    let dgram_send_shared = shared.clone();
    let dgram_send = context.create_function(
        "dgramSend",
        4,
        Box::new(move |call| native_dgram_send(call, &dgram_send_shared)),
    )?;
    bridge.set("dgramSend", dgram_send)?;

    let dgram_close_shared = shared.clone();
    let dgram_close = context.create_function(
        "dgramClose",
        1,
        Box::new(move |call| native_dgram_close(call, &dgram_close_shared)),
    )?;
    bridge.set("dgramClose", dgram_close)?;

    let worker_spawn_shared = shared.clone();
    let worker_spawn = context.create_function(
        "workerSpawn",
        2,
        Box::new(move |call| native_worker_spawn(call, &worker_spawn_shared)),
    )?;
    bridge.set("workerSpawn", worker_spawn)?;

    let worker_terminate_shared = shared.clone();
    let worker_terminate = context.create_function(
        "workerTerminate",
        1,
        Box::new(move |call| native_worker_terminate(call, &worker_terminate_shared)),
    )?;
    bridge.set("workerTerminate", worker_terminate)?;

    let worker_ref_shared = shared.clone();
    let worker_ref = context.create_function(
        "workerRef",
        2,
        Box::new(move |call| native_worker_ref(call, &worker_ref_shared)),
    )?;
    bridge.set("workerRef", worker_ref)?;

    let port_create_shared = shared.clone();
    let port_create = context.create_function(
        "portCreate",
        0,
        Box::new(move |call| native_port_create(call, &port_create_shared)),
    )?;
    bridge.set("portCreate", port_create)?;

    let port_post_shared = shared.clone();
    let port_post = context.create_function(
        "portPost",
        3,
        Box::new(move |call| native_port_post(call, &port_post_shared)),
    )?;
    bridge.set("portPost", port_post)?;

    let port_close_shared = shared.clone();
    let port_close = context.create_function(
        "portClose",
        1,
        Box::new(move |call| native_port_close(call, &port_close_shared)),
    )?;
    bridge.set("portClose", port_close)?;

    let port_ref_shared = shared.clone();
    let port_ref = context.create_function(
        "portRef",
        2,
        Box::new(move |call| native_port_ref(call, &port_ref_shared)),
    )?;
    bridge.set("portRef", port_ref)?;

    let process_spawn_shared = shared.clone();
    let process_spawn = context.create_function(
        "processSpawn",
        3,
        Box::new(move |call| native_process_spawn(call, &process_spawn_shared)),
    )?;
    bridge.set("processSpawn", process_spawn)?;

    let process_spawn_sync_shared = shared.clone();
    let process_spawn_sync = context.create_function(
        "processSpawnSync",
        3,
        Box::new(move |call| native_process_spawn_sync(call, &process_spawn_sync_shared)),
    )?;
    bridge.set("processSpawnSync", process_spawn_sync)?;

    let process_write_shared = shared.clone();
    let process_write = context.create_function(
        "processWrite",
        2,
        Box::new(move |call| native_process_write(call, &process_write_shared)),
    )?;
    bridge.set("processWrite", process_write)?;

    let process_end_shared = shared.clone();
    let process_end = context.create_function(
        "processEnd",
        1,
        Box::new(move |call| native_process_end(call, &process_end_shared)),
    )?;
    bridge.set("processEnd", process_end)?;

    let process_kill_shared = shared.clone();
    let process_kill = context.create_function(
        "processKill",
        3,
        Box::new(move |call| native_process_kill(call, &process_kill_shared)),
    )?;
    bridge.set("processKill", process_kill)?;

    let process_ref_shared = shared.clone();
    let process_ref = context.create_function(
        "processRef",
        2,
        Box::new(move |call| native_process_ref(call, &process_ref_shared)),
    )?;
    bridge.set("processRef", process_ref)?;

    let poll_processes_shared = shared.clone();
    let poll_processes = context.create_function(
        "pollProcessEvents",
        0,
        Box::new(move |call| native_poll_process_events(call, &poll_processes_shared)),
    )?;
    bridge.set("pollProcessEvents", poll_processes)?;

    let process_send_shared = shared.clone();
    let process_send = context.create_function(
        "processSend",
        2,
        Box::new(move |call| native_process_send(call, &process_send_shared)),
    )?;
    bridge.set("processSend", process_send)?;

    let process_disconnect_shared = shared.clone();
    let process_disconnect = context.create_function(
        "processDisconnect",
        1,
        Box::new(move |call| native_process_disconnect(call, &process_disconnect_shared)),
    )?;
    bridge.set("processDisconnect", process_disconnect)?;

    let ipc_send_shared = shared.clone();
    let ipc_send = context.create_function(
        "ipcSend",
        1,
        Box::new(move |call| native_ipc_send(call, &ipc_send_shared)),
    )?;
    bridge.set("ipcSend", ipc_send)?;

    let ipc_disconnect_shared = shared.clone();
    let ipc_disconnect = context.create_function(
        "ipcDisconnect",
        0,
        Box::new(move |call| native_ipc_disconnect(call, &ipc_disconnect_shared)),
    )?;
    bridge.set("ipcDisconnect", ipc_disconnect)?;

    let ipc_connected_shared = shared.clone();
    let ipc_connected = context.create_function(
        "ipcConnected",
        0,
        Box::new(move |call| native_ipc_connected(call, &ipc_connected_shared)),
    )?;
    bridge.set("ipcConnected", ipc_connected)?;

    let ipc_ref_shared = shared.clone();
    let ipc_ref = context.create_function("ipcRef", 1, Box::new(move |call| native_ipc_ref(call, &ipc_ref_shared)))?;
    bridge.set("ipcRef", ipc_ref)?;

    let process_exec_path = context.create_function(
        "processExecPath",
        0,
        Box::new(|_call| {
            let path = std::env::current_exe()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default();
            Ok(JsValue::string(path))
        }),
    )?;
    bridge.set("processExecPath", process_exec_path)?;

    let process_stdout = context.create_function(
        "processStdout",
        1,
        Box::new(|call| write_process_stream(call, false, "processStdout")),
    )?;
    bridge.set("processStdout", process_stdout)?;

    let process_stderr = context.create_function(
        "processStderr",
        1,
        Box::new(|call| write_process_stream(call, true, "processStderr")),
    )?;
    bridge.set("processStderr", process_stderr)?;

    let process_stdin_start_shared = shared.clone();
    let process_stdin_start = context.create_function(
        "processStdinStart",
        0,
        Box::new(move |call| native_process_stdin_start(call, &process_stdin_start_shared)),
    )?;
    bridge.set("processStdinStart", process_stdin_start)?;

    let process_signal_subscribe_shared = shared.clone();
    let process_signal_subscribe = context.create_function(
        "processSignalSubscribe",
        1,
        Box::new(move |call| native_process_signal_subscribe(call, &process_signal_subscribe_shared)),
    )?;
    bridge.set("processSignalSubscribe", process_signal_subscribe)?;

    let process_signal_unsubscribe_shared = shared.clone();
    let process_signal_unsubscribe = context.create_function(
        "processSignalUnsubscribe",
        1,
        Box::new(move |call| native_process_signal_unsubscribe(call, &process_signal_unsubscribe_shared)),
    )?;
    bridge.set("processSignalUnsubscribe", process_signal_unsubscribe)?;

    let process_fork_shared = shared.clone();
    let process_fork = context.create_function(
        "processFork",
        3,
        Box::new(move |call| native_process_fork(call, &process_fork_shared)),
    )?;
    bridge.set("processFork", process_fork)?;

    #[cfg(feature = "kit")]
    {
        let kit_get_shared = shared.clone();
        let kit_get_theme = context.create_function(
            "kitGetTheme",
            0,
            Box::new(move |call| native_kit_get_theme(call, &kit_get_shared)),
        )?;
        bridge.set("kitGetTheme", kit_get_theme)?;

        let kit_set_shared = shared.clone();
        let kit_set_theme = context.create_function(
            "kitSetTheme",
            1,
            Box::new(move |call| native_kit_set_theme(call, &kit_set_shared)),
        )?;
        bridge.set("kitSetTheme", kit_set_theme)?;
    }

    install_dom_bridge(context, &bridge, shared)?;

    context.set_global("__korvid", bridge.as_value())?;
    Ok(())
}

/// Install the host crate's globals, built-in ES modules and return its launch
/// hooks (run after the prelude, before the entry module is compiled).
fn install_host(
    context: &mut JsContext,
    host: HostBuilder,
) -> Result<(Vec<LaunchHook>, Vec<NativeAssetsHook>), RunnerError> {
    let HostBuilder {
        globals,
        modules,
        launch_hooks,
        native_assets_hooks,
        net_transport: _,
    } = host;
    for global in globals {
        let name = global.name.clone();
        context
            .register_fn(&name, global.arity, global.callback)
            .map_err(|error| {
                RunnerError::Host(format!("cannot register global function `{name}`: {}", error.message))
            })?;
    }
    if !modules.is_empty() {
        let modules_object = context
            .create_object()
            .map_err(|error| RunnerError::Host(format!("cannot create the host module table: {}", error.message)))?;
        for module in modules {
            let namespace = context.create_object().map_err(|error| {
                RunnerError::Host(format!(
                    "cannot create host module `{}`: {}",
                    module.specifier, error.message
                ))
            })?;
            let has_exports = !module.exports.is_empty();
            let literal = serde_json::to_string(&module.specifier)
                .map_err(|error| RunnerError::Host(format!("cannot encode host module specifier: {error}")))?;
            let mut source = format!("const ns = globalThis.__korvid_host_modules[{literal}];\n");
            for export in module.exports {
                let name = export.name.clone();
                let function = context
                    .create_function(&name, export.arity, export.callback)
                    .map_err(|error| {
                        RunnerError::Host(format!(
                            "cannot create `{}` export `{name}`: {}",
                            module.specifier, error.message
                        ))
                    })?;
                namespace.set(&name, function).map_err(|error| {
                    RunnerError::Host(format!(
                        "cannot define `{}` export `{name}`: {}",
                        module.specifier, error.message
                    ))
                })?;
                source.push_str(&format!("export const {name} = ns.{name};\n"));
            }
            if !has_exports {
                source.push_str("export {};\n");
            }
            modules_object
                .set(&module.specifier, namespace.as_value())
                .map_err(|error| {
                    RunnerError::Host(format!(
                        "cannot install host module `{}`: {}",
                        module.specifier, error.message
                    ))
                })?;
            context.add_module_source(&module.specifier, source.as_bytes(), ModuleSourceKind::Js);
        }
        context
            .set_global("__korvid_host_modules", modules_object.as_value())
            .map_err(|error| RunnerError::Host(format!("cannot install the host module table: {}", error.message)))?;
    }
    Ok((launch_hooks, native_assets_hooks))
}

/// Register the DOM/CSS layer's bridge functions (ADR 030). Each returns the
/// JSON envelope documented in `dom_host.rs`; the `DomHost` behind them is
/// created by the first call, so importing `"korvid/dom"` is what pays for it.
fn install_dom_bridge(context: &mut JsContext, bridge: &JsObject, shared: &Shared) -> Result<(), JsError> {
    register_dom_fn(context, bridge, "domDocument", 0, shared, native_dom_document)?;
    register_dom_fn(
        context,
        bridge,
        "domCreateElement",
        1,
        shared,
        native_dom_create_element,
    )?;
    register_dom_fn(
        context,
        bridge,
        "domCreateElement",
        1,
        shared,
        native_dom_create_element,
    )?;
    register_dom_fn(
        context,
        bridge,
        "domCreateElementNS",
        2,
        shared,
        native_dom_create_element_ns,
    )?;
    register_dom_fn(context, bridge, "domCreateText", 1, shared, native_dom_create_text)?;
    register_dom_fn(
        context,
        bridge,
        "domCreateComment",
        1,
        shared,
        native_dom_create_comment,
    )?;
    register_dom_fn(
        context,
        bridge,
        "domCreateDocumentFragment",
        0,
        shared,
        native_dom_create_document_fragment,
    )?;
    register_dom_fn(context, bridge, "domAppendChild", 2, shared, native_dom_append_child)?;
    register_dom_fn(context, bridge, "domInsertBefore", 3, shared, native_dom_insert_before)?;
    register_dom_fn(context, bridge, "domRemoveChild", 2, shared, native_dom_remove_child)?;
    register_dom_fn(context, bridge, "domReplaceChild", 3, shared, native_dom_replace_child)?;
    register_dom_fn(context, bridge, "domRemove", 1, shared, native_dom_remove)?;
    register_dom_fn(context, bridge, "domSetAttribute", 3, shared, native_dom_set_attribute)?;
    register_dom_fn(
        context,
        bridge,
        "domRemoveAttribute",
        2,
        shared,
        native_dom_remove_attribute,
    )?;
    register_dom_fn(context, bridge, "domGetAttribute", 2, shared, native_dom_get_attribute)?;
    register_dom_fn(
        context,
        bridge,
        "domAttributeNames",
        1,
        shared,
        native_dom_attribute_names,
    )?;
    register_dom_fn(context, bridge, "domSetTextData", 2, shared, native_dom_set_text_data)?;
    register_dom_fn(
        context,
        bridge,
        "domGetTextContent",
        1,
        shared,
        native_dom_get_text_content,
    )?;
    register_dom_fn(
        context,
        bridge,
        "domSetTextContent",
        2,
        shared,
        native_dom_set_text_content,
    )?;
    register_dom_fn(context, bridge, "domParent", 1, shared, native_dom_parent)?;
    register_dom_fn(context, bridge, "domChildren", 1, shared, native_dom_children)?;
    register_dom_fn(context, bridge, "domChildNodes", 1, shared, native_dom_child_nodes)?;
    register_dom_fn(context, bridge, "domKind", 1, shared, native_dom_kind)?;
    register_dom_fn(context, bridge, "domIsConnected", 1, shared, native_dom_is_connected)?;
    register_dom_fn(context, bridge, "domFindById", 1, shared, native_dom_find_by_id)?;
    register_dom_fn(context, bridge, "domFindByIdIn", 2, shared, native_dom_find_by_id_in)?;
    register_dom_fn(context, bridge, "domHasFocus", 0, shared, native_dom_has_focus)?;
    register_dom_fn(
        context,
        bridge,
        "domQuerySelector",
        2,
        shared,
        native_dom_query_selector,
    )?;
    register_dom_fn(
        context,
        bridge,
        "domQuerySelectorAll",
        2,
        shared,
        native_dom_query_selector_all,
    )?;
    register_dom_fn(context, bridge, "domMatches", 2, shared, native_dom_matches)?;
    register_dom_fn(
        context,
        bridge,
        "domElementsByTag",
        2,
        shared,
        native_dom_elements_by_tag,
    )?;
    register_dom_fn(context, bridge, "domSetViewport", 2, shared, native_dom_set_viewport)?;
    register_dom_fn(context, bridge, "domViewport", 0, shared, native_dom_viewport)?;
    register_dom_fn(
        context,
        bridge,
        "domMediaQueryWatch",
        0,
        shared,
        native_dom_media_query_watch,
    )?;
    register_dom_fn(context, bridge, "domFlushLayout", 0, shared, native_dom_flush_layout)?;
    register_dom_fn(context, bridge, "domBounds", 1, shared, native_dom_bounds)?;
    register_dom_fn(context, bridge, "domLayoutBounds", 1, shared, native_dom_layout_bounds)?;
    register_dom_fn(context, bridge, "domScrollTo", 3, shared, native_dom_scroll_to)?;
    register_dom_fn(
        context,
        bridge,
        "domScrollMetrics",
        1,
        shared,
        native_dom_scroll_metrics,
    )?;
    register_dom_fn(
        context,
        bridge,
        "domScrollIntoView",
        1,
        shared,
        native_dom_scroll_into_view,
    )?;
    register_dom_fn(
        context,
        bridge,
        "domComputedStyle",
        1,
        shared,
        native_dom_computed_style,
    )?;
    register_dom_fn(context, bridge, "domLayoutPasses", 0, shared, native_dom_layout_passes)?;
    register_dom_fn(context, bridge, "domPaintList", 0, shared, native_dom_paint_list)?;
    register_dom_fn(
        context,
        bridge,
        "domElementFromPoint",
        2,
        shared,
        native_dom_element_from_point,
    )?;
    register_dom_fn(context, bridge, "domSetFocus", 1, shared, native_dom_set_focus)?;
    register_dom_fn(
        context,
        bridge,
        "domActiveElement",
        0,
        shared,
        native_dom_active_element,
    )?;
    register_dom_fn(
        context,
        bridge,
        "domResizeObserve",
        3,
        shared,
        native_dom_resize_observe,
    )?;
    register_dom_fn(
        context,
        bridge,
        "domResizeUnobserve",
        2,
        shared,
        native_dom_resize_unobserve,
    )?;
    register_dom_fn(context, bridge, "domResizeClear", 1, shared, native_dom_resize_clear)?;
    register_dom_fn(context, bridge, "domResizeTake", 0, shared, native_dom_resize_take)?;
    register_dom_fn(context, bridge, "domCanvasOp", 2, shared, native_dom_canvas_op)?;
    register_dom_fn(context, bridge, "domCanvasReset", 1, shared, native_dom_canvas_reset)?;
    register_dom_fn(
        context,
        bridge,
        "domCanvasMeasureText",
        3,
        shared,
        native_dom_canvas_measure_text,
    )?;
    register_dom_fn(context, bridge, "domCanvasColor", 2, shared, native_dom_canvas_color)?;
    register_dom_fn(
        context,
        bridge,
        "domEditorSelection",
        1,
        shared,
        native_dom_editor_selection,
    )?;
    register_dom_fn(
        context,
        bridge,
        "domEditorSetSelection",
        4,
        shared,
        native_dom_editor_set_selection,
    )?;
    register_dom_fn(
        context,
        bridge,
        "domEditorTextChanged",
        1,
        shared,
        native_dom_editor_text_changed,
    )?;
    Ok(())
}

fn register_dom_fn(
    context: &mut JsContext,
    bridge: &JsObject,
    name: &'static str,
    arity: u32,
    shared: &Shared,
    handler: fn(&FunctionCall<'_>, &Shared) -> Result<JsValue, JsError>,
) -> Result<(), JsError> {
    let shared = shared.clone();
    let function = context.create_function(name, arity, Box::new(move |call| handler(call, &shared)))?;
    bridge.set(name, function)
}

fn dom_envelope(result: crate::dom_host::DomHostResult) -> JsValue {
    let json = match result {
        Ok(serde_json::Value::Object(mut map)) => {
            map.insert("ok".to_owned(), serde_json::Value::Bool(true));
            serde_json::Value::Object(map)
        }
        Ok(other) => serde_json::json!({ "ok": true, "value": other }),
        Err(error) => serde_json::json!({
            "ok": false,
            "error": { "name": error.name, "message": error.message }
        }),
    };
    JsValue::string(json.to_string())
}

fn with_dom_host<F>(shared: &Shared, action: F) -> Result<JsValue, JsError>
where
    F: FnOnce(&mut crate::dom_host::DomHost) -> crate::dom_host::DomHostResult,
{
    let state_rc = shared.state();
    let mut state = state_rc.borrow_mut();
    let (result, windows) = {
        let host = state.dom.get_or_insert_with(crate::dom_host::DomHost::new);
        let before = host.dirty_generation();
        let result = action(host);
        // Reads never bump the generation; a mutation that changed the
        // connected tree or its styles marks every window painting the DOM
        // root dirty, the same set `process_effects_app` drains into
        // `notify_window`.
        let windows = if host.dirty_generation() != before {
            host.window_ids()
        } else {
            Vec::new()
        };
        (result, windows)
    };
    state.dirty.extend(windows);
    Ok(dom_envelope(result))
}

fn dom_arg(call: &FunctionCall<'_>, index: usize, what: &str) -> Result<String, JsError> {
    call.arg(index)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error(format!("{what}: expected a string")))
}

fn dom_arg_optional(call: &FunctionCall<'_>, index: usize, what: &str) -> Result<Option<String>, JsError> {
    match call.arg(index) {
        None => Ok(None),
        Some(value) if value.is_null() || value.is_undefined() => Ok(None),
        Some(value) => value
            .as_string()
            .map(Some)
            .ok_or_else(|| type_error(format!("{what}: expected a string or null"))),
    }
}

fn dom_arg_number(call: &FunctionCall<'_>, index: usize, what: &str) -> Result<f32, JsError> {
    call.arg(index)
        .and_then(|value| value.as_number())
        .map(|value| value as f32)
        .ok_or_else(|| type_error(format!("{what}: expected a number")))
}

fn dom_arg_u64(call: &FunctionCall<'_>, index: usize, what: &str) -> Result<u64, JsError> {
    match call.arg(index).and_then(|value| value.as_number()) {
        Some(value) if value.is_finite() && value >= 0.0 && value.fract() == 0.0 && value <= u64::MAX as f64 => {
            Ok(value as u64)
        }
        _ => Err(type_error(format!("{what}: expected a non-negative integer"))),
    }
}

fn native_dom_document(_call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    with_dom_host(shared, |host| host.document())
}

fn native_dom_create_element(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let tag = dom_arg(call, 0, "domCreateElement")?;
    with_dom_host(shared, |host| host.create_element(&tag))
}

fn native_dom_create_element_ns(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let tag = dom_arg(call, 0, "domCreateElementNS")?;
    let namespace = dom_arg_optional(call, 1, "domCreateElementNS")?;
    with_dom_host(shared, |host| host.create_element_ns(&tag, namespace.as_deref()))
}

fn native_dom_create_document_fragment(_call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    with_dom_host(shared, |host| host.create_document_fragment())
}

fn native_dom_create_text(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let data = dom_arg(call, 0, "domCreateText")?;
    with_dom_host(shared, |host| host.create_text(&data))
}

fn native_dom_create_comment(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let data = dom_arg(call, 0, "domCreateComment")?;
    with_dom_host(shared, |host| host.create_comment(&data))
}

fn native_dom_append_child(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let parent = dom_arg(call, 0, "domAppendChild")?;
    let child = dom_arg(call, 1, "domAppendChild")?;
    with_dom_host(shared, |host| host.append_child(&parent, &child))
}

fn native_dom_insert_before(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let parent = dom_arg(call, 0, "domInsertBefore")?;
    let node = dom_arg(call, 1, "domInsertBefore")?;
    let reference = dom_arg_optional(call, 2, "domInsertBefore")?;
    with_dom_host(shared, |host| host.insert_before(&parent, &node, reference.as_deref()))
}

fn native_dom_remove_child(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let parent = dom_arg(call, 0, "domRemoveChild")?;
    let child = dom_arg(call, 1, "domRemoveChild")?;
    with_dom_host(shared, |host| host.remove_child(&parent, &child))
}

fn native_dom_replace_child(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let parent = dom_arg(call, 0, "domReplaceChild")?;
    let new_child = dom_arg(call, 1, "domReplaceChild")?;
    let old_child = dom_arg(call, 2, "domReplaceChild")?;
    with_dom_host(shared, |host| host.replace_child(&parent, &new_child, &old_child))
}

fn native_dom_remove(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let node = dom_arg(call, 0, "domRemove")?;
    with_dom_host(shared, |host| host.remove(&node))
}

fn native_dom_set_attribute(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let node = dom_arg(call, 0, "domSetAttribute")?;
    let name = dom_arg(call, 1, "domSetAttribute")?;
    let value = dom_arg(call, 2, "domSetAttribute")?;
    with_dom_host(shared, |host| host.set_attribute(&node, &name, &value))
}

fn native_dom_remove_attribute(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let node = dom_arg(call, 0, "domRemoveAttribute")?;
    let name = dom_arg(call, 1, "domRemoveAttribute")?;
    with_dom_host(shared, |host| host.remove_attribute(&node, &name))
}

fn native_dom_get_attribute(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let node = dom_arg(call, 0, "domGetAttribute")?;
    let name = dom_arg(call, 1, "domGetAttribute")?;
    with_dom_host(shared, |host| host.get_attribute(&node, &name))
}

fn native_dom_attribute_names(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let node = dom_arg(call, 0, "domAttributeNames")?;
    with_dom_host(shared, |host| host.attribute_names(&node))
}

fn native_dom_set_text_data(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let node = dom_arg(call, 0, "domSetTextData")?;
    let data = dom_arg(call, 1, "domSetTextData")?;
    with_dom_host(shared, |host| host.set_text_data(&node, &data))
}

fn native_dom_get_text_content(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let node = dom_arg(call, 0, "domGetTextContent")?;
    with_dom_host(shared, |host| host.get_text_content(&node))
}

fn native_dom_set_text_content(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let node = dom_arg(call, 0, "domSetTextContent")?;
    let text = dom_arg(call, 1, "domSetTextContent")?;
    with_dom_host(shared, |host| host.set_text_content(&node, &text))
}

fn native_dom_parent(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let node = dom_arg(call, 0, "domParent")?;
    with_dom_host(shared, |host| host.parent(&node))
}

fn native_dom_children(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let node = dom_arg(call, 0, "domChildren")?;
    with_dom_host(shared, |host| host.children(&node))
}

fn native_dom_child_nodes(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let node = dom_arg(call, 0, "domChildNodes")?;
    with_dom_host(shared, |host| host.child_nodes(&node))
}

fn native_dom_kind(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let node = dom_arg(call, 0, "domKind")?;
    with_dom_host(shared, |host| host.kind(&node))
}

fn native_dom_is_connected(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let node = dom_arg(call, 0, "domIsConnected")?;
    with_dom_host(shared, |host| host.is_connected(&node))
}

fn native_dom_find_by_id(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let id = dom_arg(call, 0, "domFindById")?;
    with_dom_host(shared, |host| host.find_by_id(&id))
}

fn native_dom_find_by_id_in(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let root = dom_arg(call, 0, "domFindByIdIn")?;
    let id = dom_arg(call, 1, "domFindByIdIn")?;
    with_dom_host(shared, |host| host.find_by_id_in(&root, &id))
}

/// `domHasFocus()`: whether the document's window is focused. A DOM window is
/// one that has painted this document's `domView()` root; the answer is true
/// when at least one of them is the app's active window
/// (`WindowSlot::info.is_active`, refreshed by `sync_app_state`). A headless
/// host registers no DOM window, so `document.hasFocus()` is `false` there.
fn native_dom_has_focus(_call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let state_rc = shared.state();
    let state = state_rc.borrow();
    let focused = state.dom.as_ref().is_some_and(|host| {
        host.window_ids()
            .into_iter()
            .any(|id| state.windows.get(&id).is_some_and(|slot| slot.info.is_active))
    });
    Ok(JsValue::string(
        serde_json::json!({ "ok": true, "focused": focused }).to_string(),
    ))
}

fn native_dom_query_selector(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let root = dom_arg(call, 0, "domQuerySelector")?;
    let selector = dom_arg(call, 1, "domQuerySelector")?;
    with_dom_host(shared, |host| host.query_selector(&root, &selector))
}

fn native_dom_query_selector_all(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let root = dom_arg(call, 0, "domQuerySelectorAll")?;
    let selector = dom_arg(call, 1, "domQuerySelectorAll")?;
    with_dom_host(shared, |host| host.query_selector_all(&root, &selector))
}

fn native_dom_matches(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let node = dom_arg(call, 0, "domMatches")?;
    let selector = dom_arg(call, 1, "domMatches")?;
    with_dom_host(shared, |host| host.matches(&node, &selector))
}

fn native_dom_elements_by_tag(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let root = dom_arg(call, 0, "domElementsByTag")?;
    let tag = dom_arg(call, 1, "domElementsByTag")?;
    with_dom_host(shared, |host| host.elements_by_tag(&root, &tag))
}

fn native_dom_set_viewport(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let width = dom_arg_number(call, 0, "domSetViewport")?;
    let height = dom_arg_number(call, 1, "domSetViewport")?;
    with_dom_host(shared, |host| host.set_viewport(width, height))
}

fn native_dom_viewport(_call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    with_dom_host(shared, |host| host.viewport())
}

fn native_dom_media_query_watch(_call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    with_dom_host(shared, |host| host.watch_media_queries())
}

fn native_dom_flush_layout(_call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    with_dom_host(shared, |host| host.flush_layout())
}

fn native_dom_bounds(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let node = dom_arg(call, 0, "domBounds")?;
    with_dom_host(shared, |host| host.bounds(&node))
}

fn native_dom_layout_bounds(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let node = dom_arg(call, 0, "domLayoutBounds")?;
    with_dom_host(shared, |host| host.layout_bounds(&node))
}

fn native_dom_scroll_to(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let node = dom_arg(call, 0, "domScrollTo")?;
    let left = dom_arg_number(call, 1, "domScrollTo")?;
    let top = dom_arg_number(call, 2, "domScrollTo")?;
    with_dom_host(shared, |host| host.scroll_to(&node, left, top))
}

fn native_dom_scroll_metrics(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let node = dom_arg(call, 0, "domScrollMetrics")?;
    with_dom_host(shared, |host| host.scroll_metrics(&node))
}

fn native_dom_scroll_into_view(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let node = dom_arg(call, 0, "domScrollIntoView")?;
    with_dom_host(shared, |host| host.scroll_into_view(&node))
}

fn native_dom_computed_style(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let node = dom_arg(call, 0, "domComputedStyle")?;
    with_dom_host(shared, |host| host.computed_style(&node))
}

fn native_dom_layout_passes(_call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    with_dom_host(shared, |host| host.layout_passes())
}

fn native_dom_paint_list(_call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    with_dom_host(shared, |host| host.paint_list())
}

fn native_dom_element_from_point(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let x = dom_arg_number(call, 0, "domElementFromPoint")?;
    let y = dom_arg_number(call, 1, "domElementFromPoint")?;
    with_dom_host(shared, |host| host.element_from_point(x, y))
}

fn native_dom_set_focus(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let node = dom_arg_optional(call, 0, "domSetFocus")?;
    with_dom_host(shared, |host| host.set_focus(node.as_deref()))
}

fn native_dom_active_element(_call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    with_dom_host(shared, |host| host.active_element())
}

fn native_dom_resize_observe(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let node = dom_arg(call, 0, "domResizeObserve")?;
    let observer = dom_arg_u64(call, 1, "domResizeObserve")?;
    let box_kind = dom_arg(call, 2, "domResizeObserve")?;
    with_dom_host(shared, |host| host.resize_observe(&node, observer, &box_kind))
}

fn native_dom_resize_unobserve(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let node = dom_arg(call, 0, "domResizeUnobserve")?;
    let observer = dom_arg_u64(call, 1, "domResizeUnobserve")?;
    with_dom_host(shared, |host| host.resize_unobserve(&node, observer))
}

fn native_dom_resize_clear(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let observer = dom_arg_u64(call, 0, "domResizeClear")?;
    with_dom_host(shared, |host| host.resize_clear(observer))
}

fn native_dom_resize_take(_call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    with_dom_host(shared, |host| host.resize_take())
}

fn native_dom_canvas_op(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let canvas = dom_arg(call, 0, "domCanvasOp")?;
    let op = dom_arg(call, 1, "domCanvasOp")?;
    with_dom_host(shared, |host| host.canvas_op(&canvas, &op))
}

fn native_dom_canvas_reset(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let canvas = dom_arg(call, 0, "domCanvasReset")?;
    with_dom_host(shared, |host| host.canvas_reset(&canvas))
}

fn native_dom_canvas_measure_text(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let canvas = dom_arg(call, 0, "domCanvasMeasureText")?;
    let text = dom_arg(call, 1, "domCanvasMeasureText")?;
    let font = dom_arg(call, 2, "domCanvasMeasureText")?;
    with_dom_host(shared, |host| host.canvas_measure_text(&canvas, &text, &font))
}

fn native_dom_canvas_color(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let canvas = dom_arg(call, 0, "domCanvasColor")?;
    let text = dom_arg(call, 1, "domCanvasColor")?;
    with_dom_host(shared, |host| host.canvas_color(&canvas, &text))
}

fn native_dom_editor_selection(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let node = dom_arg(call, 0, "domEditorSelection")?;
    with_dom_host(shared, |host| host.editor_selection(&node))
}

fn native_dom_editor_set_selection(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let node = dom_arg(call, 0, "domEditorSetSelection")?;
    let start = dom_arg_u64(call, 1, "domEditorSetSelection")?;
    let end = dom_arg_u64(call, 2, "domEditorSetSelection")?;
    let backward = call.arg(3).and_then(|value| value.as_boolean()).unwrap_or(false);
    with_dom_host(shared, |host| host.editor_set_selection(&node, start, end, backward))
}

fn native_dom_editor_text_changed(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let node = dom_arg(call, 0, "domEditorTextChanged")?;
    with_dom_host(shared, |host| host.editor_text_changed(&node))
}

fn type_error(message: impl Into<String>) -> JsError {
    JsError::new(ErrorKind::TypeError, message.into())
}

/// The built-in `builtin:utf8-validate` adapter's UTF-8 check.
fn native_utf8_is_valid(call: &FunctionCall<'_>) -> Result<JsValue, JsError> {
    let message = "builtin:utf8-validate: isValidUTF8 expects a Uint8Array or Buffer";
    let value = call.arg(0).ok_or_else(|| type_error(message))?;
    let bytes = buffer_bytes(&value).ok_or_else(|| type_error(message))?;
    Ok(JsValue::boolean(std::str::from_utf8(&bytes).is_ok()))
}

fn buffer_bytes(value: &JsValue) -> Option<Vec<u8>> {
    if let Some(view) = slag::typed_array_info(value) {
        let buffer = JsValue::from(view.buffer);
        let info = slag::buffer_info(&buffer)?;
        if info.detached {
            return None;
        }
        return info.block.read(view.byte_offset, view.byte_length).ok();
    }
    let info = slag::buffer_info(value)?;
    if info.detached {
        return None;
    }
    info.block.read(0, info.byte_length).ok()
}

/// A stateful zlib stream kept for `node:zlib` (deflate/inflate with
/// `Z_SYNC_FLUSH` and context takeover across writes).
enum ZlibState {
    Deflate { compress: Compress },
    Inflate { decompress: Decompress, zlib_header: bool },
}

impl ZlibState {
    fn create(kind: u32, level: i32) -> Result<Self, String> {
        let compression = compression_level(level);
        match kind {
            0 => Ok(Self::Deflate {
                compress: Compress::new(compression, true),
            }),
            1 => Ok(Self::Inflate {
                decompress: Decompress::new(true),
                zlib_header: true,
            }),
            2 => Ok(Self::Deflate {
                compress: Compress::new(compression, false),
            }),
            3 => Ok(Self::Inflate {
                decompress: Decompress::new(false),
                zlib_header: false,
            }),
            _ => Err(format!("zlib: unsupported stream kind {kind}")),
        }
    }

    fn reset(&mut self) {
        match self {
            Self::Deflate { compress } => compress.reset(),
            Self::Inflate {
                decompress,
                zlib_header,
            } => decompress.reset(*zlib_header),
        }
    }

    fn process(&mut self, input: &[u8], flush_kind: u32) -> Result<Vec<u8>, String> {
        match self {
            Self::Deflate { compress } => {
                let (flush, finish) = match flush_kind {
                    0 => (FlushCompress::None, false),
                    3 => (FlushCompress::Full, false),
                    4 => (FlushCompress::Finish, true),
                    _ => (FlushCompress::Sync, false),
                };
                compress_stream(compress, input, flush, finish)
            }
            Self::Inflate { decompress, .. } => {
                let flush = match flush_kind {
                    0 => FlushDecompress::None,
                    4 => FlushDecompress::Finish,
                    _ => FlushDecompress::Sync,
                };
                decompress_stream(decompress, input, flush)
            }
        }
    }
}

fn compression_level(level: i32) -> Compression {
    if (0..=9).contains(&level) {
        Compression::new(level as u32)
    } else {
        Compression::new(6)
    }
}

fn compress_stream(
    compress: &mut Compress,
    input: &[u8],
    flush: FlushCompress,
    finish: bool,
) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(input.len().saturating_mul(2).saturating_add(64));
    let mut consumed = 0usize;
    loop {
        if out.len() == out.capacity() {
            out.reserve(out.capacity().max(64));
        }
        let before_in = compress.total_in() as usize;
        let before_out = compress.total_out() as usize;
        let status = compress
            .compress_vec(&input[consumed..], &mut out, flush)
            .map_err(|error| format!("zlib: {error}"))?;
        let used_in = compress.total_in() as usize - before_in;
        let produced = compress.total_out() as usize - before_out;
        consumed += used_in;
        let filled = out.len() == out.capacity();
        if matches!(status, Status::StreamEnd) {
            break;
        }
        if finish {
            if filled {
                out.reserve(out.capacity().max(64));
            } else if used_in == 0 && produced == 0 && consumed >= input.len() {
                return Err("zlib: compressed stream did not finish".to_owned());
            }
        } else if consumed >= input.len() && !filled {
            break;
        } else if filled {
            out.reserve(out.capacity().max(64));
        } else if used_in == 0 && produced == 0 {
            break;
        }
    }
    Ok(out)
}

fn decompress_stream(decompress: &mut Decompress, input: &[u8], flush: FlushDecompress) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(input.len().saturating_mul(4).saturating_add(64));
    let mut consumed = 0usize;
    loop {
        if out.len() == out.capacity() {
            out.reserve(out.capacity().max(64));
        }
        let before_in = decompress.total_in() as usize;
        let before_out = decompress.total_out() as usize;
        let status = decompress
            .decompress_vec(&input[consumed..], &mut out, flush)
            .map_err(|error| format!("zlib: {error}"))?;
        let used_in = decompress.total_in() as usize - before_in;
        let produced = decompress.total_out() as usize - before_out;
        consumed += used_in;
        let filled = out.len() == out.capacity();
        if matches!(status, Status::StreamEnd) {
            break;
        }
        if filled {
            out.reserve(out.capacity().max(64));
        } else if consumed >= input.len() || (used_in == 0 && produced == 0) {
            break;
        }
    }
    Ok(out)
}

fn deflate_sync(input: &[u8], header: bool, level: i32) -> Result<Vec<u8>, String> {
    let mut compress = Compress::new(compression_level(level), header);
    compress_stream(&mut compress, input, FlushCompress::Finish, true)
}

fn inflate_sync(input: &[u8], header: bool) -> Result<Vec<u8>, String> {
    let mut decompress = Decompress::new(header);
    decompress_stream(&mut decompress, input, FlushDecompress::Finish)
}

fn gzip_sync(input: &[u8], level: i32) -> Result<Vec<u8>, String> {
    use std::io::Write;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), compression_level(level));
    encoder.write_all(input).map_err(|error| format!("zlib: {error}"))?;
    encoder.finish().map_err(|error| format!("zlib: {error}"))
}

fn gunzip_sync(input: &[u8]) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut decoder = flate2::read::GzDecoder::new(input);
    let mut out = Vec::new();
    decoder
        .read_to_end(&mut out)
        .map_err(|error| format!("zlib: {error}"))?;
    Ok(out)
}

fn zlib_sync(kind: u32, level: i32, input: &[u8]) -> Result<Vec<u8>, String> {
    match kind {
        0 => deflate_sync(input, true, level),
        1 => inflate_sync(input, true),
        2 => deflate_sync(input, false, level),
        3 => inflate_sync(input, false),
        4 => gzip_sync(input, level),
        5 => gunzip_sync(input),
        _ => Err(format!("zlib: unsupported transform kind {kind}")),
    }
}

fn arg_base64(call: &FunctionCall<'_>, index: usize, what: &str) -> Result<Vec<u8>, JsError> {
    let encoded = call
        .arg(index)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error(format!("{what}: expected a base64 string")))?;
    crate::base64::decode(&encoded).map_err(|message| type_error(format!("{what}: {message}")))
}

fn arg_level(call: &FunctionCall<'_>, index: usize) -> i32 {
    call.arg(index)
        .and_then(|value| value.as_number())
        .filter(|value| value.is_finite())
        .map_or(-1, |value| value.trunc() as i32)
}

fn native_zlib_sync(call: &FunctionCall<'_>) -> Result<JsValue, JsError> {
    let kind = arg_u64(call, 0, "zlibSync kind")? as u32;
    let level = arg_level(call, 1);
    let input = arg_base64(call, 2, "zlibSync input")?;
    let output = zlib_sync(kind, level, &input).map_err(|message| JsError::new(ErrorKind::Error, message))?;
    Ok(JsValue::string(crate::base64::encode(&output)))
}

fn native_zlib_create(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let kind = arg_u64(call, 0, "zlibCreate kind")? as u32;
    let level = arg_level(call, 1);
    let stream = ZlibState::create(kind, level).map_err(|message| JsError::new(ErrorKind::Error, message))?;
    let state_rc = shared.state();
    let mut state = state_rc.borrow_mut();
    let handle = state.next_zlib_id;
    state.next_zlib_id += 1;
    state.zlib_streams.insert(handle, stream);
    Ok(JsValue::number(handle as f64))
}

fn native_zlib_process(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let handle = arg_u64(call, 0, "zlibProcess handle")?;
    let input = arg_base64(call, 1, "zlibProcess input")?;
    let flush_kind = arg_u64(call, 2, "zlibProcess flush kind")? as u32;
    let state_rc = shared.state();
    let mut state = state_rc.borrow_mut();
    let stream = state
        .zlib_streams
        .get_mut(&handle)
        .ok_or_else(|| JsError::new(ErrorKind::Error, "zlibProcess: the stream is closed".into()))?;
    let output = stream
        .process(&input, flush_kind)
        .map_err(|message| JsError::new(ErrorKind::Error, message))?;
    Ok(JsValue::string(crate::base64::encode(&output)))
}

fn native_zlib_reset(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let handle = arg_u64(call, 0, "zlibReset handle")?;
    let state_rc = shared.state();
    let mut state = state_rc.borrow_mut();
    let stream = state
        .zlib_streams
        .get_mut(&handle)
        .ok_or_else(|| JsError::new(ErrorKind::Error, "zlibReset: the stream is closed".into()))?;
    stream.reset();
    Ok(JsValue::undefined())
}

fn native_zlib_close(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let handle = arg_u64(call, 0, "zlibClose handle")?;
    let state_rc = shared.state();
    let mut state = state_rc.borrow_mut();
    state.zlib_streams.remove(&handle);
    Ok(JsValue::undefined())
}

fn native_crypto_random_bytes(call: &FunctionCall<'_>) -> Result<JsValue, JsError> {
    let size = arg_u64(call, 0, "cryptoRandomBytes size")?;
    if size > 1 << 30 {
        return Err(type_error("cryptoRandomBytes: size is too large"));
    }
    let mut bytes = vec![0u8; size as usize];
    getrandom::getrandom(&mut bytes)
        .map_err(|error| JsError::new(ErrorKind::Error, format!("cryptoRandomBytes: {error}")))?;
    Ok(JsValue::string(crate::base64::encode(&bytes)))
}

fn native_crypto_hash(call: &FunctionCall<'_>) -> Result<JsValue, JsError> {
    let algorithm = call
        .arg(0)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error("cryptoHash: expected an algorithm name"))?;
    let input = arg_base64(call, 1, "cryptoHash input")?;
    let digest = crypto_hash(&algorithm, &input).map_err(|message| JsError::new(ErrorKind::Error, message))?;
    Ok(JsValue::string(crate::base64::encode(&digest)))
}

fn crypto_hash(algorithm: &str, input: &[u8]) -> Result<Vec<u8>, String> {
    use sha2::{Digest, Sha224, Sha256, Sha384, Sha512};
    let name = algorithm
        .chars()
        .filter(|character| !matches!(character, '-' | '_'))
        .flat_map(char::to_lowercase)
        .collect::<String>();
    match name.as_str() {
        "sha1" => Ok(sha1_digest(input)),
        "sha224" => Ok(Sha224::digest(input).to_vec()),
        "sha256" => Ok(Sha256::digest(input).to_vec()),
        "sha384" => Ok(Sha384::digest(input).to_vec()),
        "sha512" => Ok(Sha512::digest(input).to_vec()),
        _ => Err(format!("crypto: unsupported hash algorithm `{algorithm}`")),
    }
}

/// Legacy SHA-1 for `node:crypto` (WebSocket handshakes and older packages).
/// The npm integrity verifier carries the same in-crate implementation so
/// neither path pulls another hash dependency.
fn sha1_digest(data: &[u8]) -> Vec<u8> {
    let mut state: [u32; 5] = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476, 0xc3d2_e1f0];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut buffer = Vec::with_capacity(data.len() + 72);
    buffer.extend_from_slice(data);
    buffer.push(0x80);
    while buffer.len() % 64 != 56 {
        buffer.push(0);
    }
    buffer.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in buffer.as_chunks::<64>().0 {
        let mut schedule = [0u32; 80];
        for (index, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            schedule[index] = u32::from_be_bytes(*word);
        }
        for index in 16..80 {
            schedule[index] = (schedule[index - 3] ^ schedule[index - 8] ^ schedule[index - 14] ^ schedule[index - 16])
                .rotate_left(1);
        }

        let mut a = state[0];
        let mut b = state[1];
        let mut c = state[2];
        let mut d = state[3];
        let mut e = state[4];
        for (index, &word) in schedule.iter().enumerate() {
            let (mixed, constant) = match index {
                0..=19 => ((b & c) | ((!b) & d), 0x5a82_7999),
                20..=39 => (b ^ c ^ d, 0x6ed9_eba1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1b_bcdc),
                _ => (b ^ c ^ d, 0xca62_c1d6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(mixed)
                .wrapping_add(e)
                .wrapping_add(constant)
                .wrapping_add(word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
    }

    let mut output = Vec::with_capacity(20);
    for word in state {
        output.extend_from_slice(&word.to_be_bytes());
    }
    output
}

#[derive(Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct NetConnectOptions {
    tls: bool,
    servername: Option<String>,
    reject_unauthorized: Option<bool>,
    ca_pem: Option<String>,
    cert_pem: Option<String>,
    key_pem: Option<String>,
    pfx_base64: Option<String>,
    passphrase: Option<String>,
}

#[derive(Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct NetListenOptions {
    cert_pem: Option<String>,
    key_pem: Option<String>,
    ca_pem: Option<String>,
    pfx_base64: Option<String>,
    passphrase: Option<String>,
    request_cert: bool,
}

fn authorize_net_host(shared: &Shared, host: &str) -> Result<(), JsError> {
    let capability = shared.state().borrow().net.clone();
    if matches!(capability, NetCapability::Disabled) {
        return Err(type_error(
            "korvid: network access is disabled: set `[capabilities] net` in korvid.toml",
        ));
    }
    if !net::host_allowed(&capability, host) {
        return Err(type_error(format!(
            "korvid: network access to `{host}` is not allowed by [capabilities] net"
        )));
    }
    Ok(())
}

fn authorize_net_listen_host(shared: &Shared, host: &str) -> Result<(), JsError> {
    let capability = shared.state().borrow().net_listen.clone();
    if matches!(capability, NetCapability::Disabled) {
        return Err(type_error(
            "korvid: network listening is disabled: set `[capabilities] net_listen` in korvid.toml",
        ));
    }
    if !net::host_allowed(&capability, host) {
        return Err(type_error(format!(
            "korvid: listening on `{host}` is not allowed by [capabilities] net_listen"
        )));
    }
    Ok(())
}

fn native_dns_lookup(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    use std::net::{IpAddr, ToSocketAddrs};

    let host = call
        .arg(0)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error("dnsLookup: expected a hostname string"))?;
    if host.is_empty() {
        return Err(type_error("dnsLookup: hostname must not be empty"));
    }
    authorize_net_host(shared, &host)?;
    let mut addresses: Vec<(String, u8)> = Vec::new();
    let mut failure: Option<String> = None;
    match (host.as_str(), 0u16).to_socket_addrs() {
        Ok(resolved) => {
            for address in resolved {
                let ip = address.ip();
                let family = match ip {
                    IpAddr::V4(_) => 4,
                    IpAddr::V6(_) => 6,
                };
                let text = ip.to_string();
                if addresses.iter().any(|(existing, _)| existing == &text) {
                    continue;
                }
                addresses.push((text, family));
            }
        }
        Err(error) => failure = Some(error.to_string()),
    }
    let payload = serde_json::json!({
        "addresses": addresses
            .iter()
            .map(|(address, family)| serde_json::json!({ "address": address, "family": family }))
            .collect::<Vec<_>>(),
        "error": failure,
    });
    Ok(JsValue::string(payload.to_string()))
}

/// The host's configured nameserver list, parsed from `/etc/resolv.conf` on
/// Unix. Platforms without that file report an empty list.
fn dns_servers() -> Vec<String> {
    #[cfg(unix)]
    {
        let Ok(text) = std::fs::read_to_string("/etc/resolv.conf") else {
            return Vec::new();
        };
        text.lines()
            .filter_map(|line| {
                let line = match line.split_once('#') {
                    Some((before, _)) => before,
                    None => line,
                };
                let mut parts = line.split_whitespace();
                match (parts.next(), parts.next()) {
                    (Some("nameserver"), Some(server)) => Some(server.to_owned()),
                    _ => None,
                }
            })
            .collect()
    }
    #[cfg(not(unix))]
    {
        Vec::new()
    }
}

fn dns_servers_json() -> String {
    serde_json::to_string(&dns_servers()).unwrap_or_else(|_| "[]".to_owned())
}

struct FsFailure {
    code: &'static str,
    message: String,
}

fn fs_error_code(error: &std::io::Error) -> &'static str {
    match error.kind() {
        std::io::ErrorKind::NotFound => "ENOENT",
        std::io::ErrorKind::PermissionDenied => "EACCES",
        std::io::ErrorKind::AlreadyExists => "EEXIST",
        std::io::ErrorKind::InvalidInput => "EINVAL",
        std::io::ErrorKind::NotADirectory => "ENOTDIR",
        std::io::ErrorKind::IsADirectory => "EISDIR",
        std::io::ErrorKind::DirectoryNotEmpty => "ENOTEMPTY",
        std::io::ErrorKind::CrossesDevices => "EXDEV",
        std::io::ErrorKind::Unsupported => "ENOTSUP",
        _ => "EIO",
    }
}

fn fs_failure(error: &std::io::Error) -> FsFailure {
    FsFailure {
        code: fs_error_code(error),
        message: error.to_string(),
    }
}

fn fs_failure_value(failure: FsFailure) -> JsValue {
    JsValue::string(
        serde_json::json!({
            "ok": false,
            "code": failure.code,
            "message": failure.message,
        })
        .to_string(),
    )
}

fn fs_ok_value() -> JsValue {
    JsValue::string(r#"{"ok":true}"#.to_owned())
}

fn fs_path_value(path: &std::path::Path) -> JsValue {
    JsValue::string(serde_json::json!({ "ok": true, "path": path.to_string_lossy() }).to_string())
}

/// The canonical root of a rooted fs capability, `None` for full access, or a
/// thrown error when the capability is disabled.
fn fs_root(shared: &Shared) -> Result<Option<std::path::PathBuf>, JsError> {
    let capability = shared.state().borrow().fs.clone();
    match capability {
        FsCapability::Disabled => Err(type_error("korvid: fs is not available (capabilities.fs is disabled)")),
        FsCapability::Full => Ok(None),
        FsCapability::Rooted(root) => std::fs::canonicalize(&root)
            .map(Some)
            .map_err(|error| type_error(format!("fs root: {error}"))),
    }
}

fn fs_outside_root() -> FsFailure {
    FsFailure {
        code: "EACCES",
        message: "outside the allowed root".to_owned(),
    }
}

fn fs_resolve_read(root: Option<&std::path::Path>, raw: &str) -> Result<std::path::PathBuf, FsFailure> {
    let Some(root) = root else {
        return Ok(std::path::PathBuf::from(raw));
    };
    let candidate = if std::path::Path::new(raw).is_absolute() {
        std::path::PathBuf::from(raw)
    } else {
        root.join(raw)
    };
    let canonical = candidate.canonicalize().map_err(|error| fs_failure(&error))?;
    if !canonical.starts_with(root) {
        return Err(fs_outside_root());
    }
    Ok(canonical)
}

fn fs_resolve_write(root: Option<&std::path::Path>, raw: &str) -> Result<std::path::PathBuf, FsFailure> {
    let Some(root) = root else {
        return Ok(std::path::PathBuf::from(raw));
    };
    let candidate = if std::path::Path::new(raw).is_absolute() {
        std::path::PathBuf::from(raw)
    } else {
        root.join(raw)
    };
    if let Ok(existing) = candidate.canonicalize() {
        if !existing.starts_with(root) {
            return Err(fs_outside_root());
        }
        return Ok(existing);
    }
    let Some(name) = candidate.file_name() else {
        return Err(FsFailure {
            code: "EINVAL",
            message: "not a file path".to_owned(),
        });
    };
    let parent_raw = candidate.parent().unwrap_or(root);
    let parent = parent_raw.canonicalize().map_err(|error| fs_failure(&error))?;
    if !parent.starts_with(root) {
        return Err(fs_outside_root());
    }
    Ok(parent.join(name))
}

/// Resolve a path whose missing tail will be created (recursive `mkdir`).
/// The deepest existing ancestor must canonicalize inside the root; the
/// unresolved components are appended to it.
fn fs_resolve_create(root: Option<&std::path::Path>, raw: &str) -> Result<std::path::PathBuf, FsFailure> {
    let Some(root) = root else {
        return Ok(std::path::PathBuf::from(raw));
    };
    let candidate = if std::path::Path::new(raw).is_absolute() {
        std::path::PathBuf::from(raw)
    } else {
        root.join(raw)
    };
    let mut existing = candidate.clone();
    let mut suffix: Vec<std::ffi::OsString> = Vec::new();
    loop {
        if let Ok(canonical) = existing.canonicalize() {
            if !canonical.starts_with(root) {
                return Err(fs_outside_root());
            }
            let mut resolved = canonical;
            for part in suffix.iter().rev() {
                resolved.push(part);
            }
            return Ok(resolved);
        }
        let Some(name) = existing.file_name() else {
            return Err(fs_outside_root());
        };
        suffix.push(name.to_os_string());
        let Some(parent) = existing.parent() else {
            return Err(fs_outside_root());
        };
        existing = parent.to_path_buf();
    }
}

fn fs_resolve_lstat(root: Option<&std::path::Path>, raw: &str) -> Result<std::path::PathBuf, FsFailure> {
    let Some(root) = root else {
        return Ok(std::path::PathBuf::from(raw));
    };
    let candidate = if std::path::Path::new(raw).is_absolute() {
        std::path::PathBuf::from(raw)
    } else {
        root.join(raw)
    };
    let Some(name) = candidate.file_name() else {
        let canonical = candidate.canonicalize().map_err(|error| fs_failure(&error))?;
        if !canonical.starts_with(root) {
            return Err(fs_outside_root());
        }
        return Ok(canonical);
    };
    let parent_raw = candidate.parent().unwrap_or(root);
    let parent = parent_raw.canonicalize().map_err(|error| fs_failure(&error))?;
    if !parent.starts_with(root) {
        return Err(fs_outside_root());
    }
    Ok(parent.join(name))
}

fn fs_string_arg(call: &FunctionCall<'_>, index: usize, label: &str) -> Result<String, JsError> {
    call.arg(index)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error(format!("fs: expected a path string for {label}")))
}

fn fs_io_result(result: std::io::Result<()>) -> JsValue {
    match result {
        Ok(()) => fs_ok_value(),
        Err(error) => fs_failure_value(fs_failure(&error)),
    }
}

fn native_fs_write_file(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    use std::io::Write;
    let raw = fs_string_arg(call, 0, "writeFile")?;
    let data = arg_base64(call, 1, "fsWriteFile data")?;
    let append = call.arg(2).and_then(|value| value.as_boolean()).unwrap_or(false);
    let root = fs_root(shared)?;
    let path = match fs_resolve_write(root.as_deref(), &raw) {
        Ok(path) => path,
        Err(failure) => return Ok(fs_failure_value(failure)),
    };
    let result = if append {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .and_then(|mut file| file.write_all(&data))
    } else {
        std::fs::write(&path, &data)
    };
    Ok(fs_io_result(result))
}

fn native_fs_mkdir(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let raw = fs_string_arg(call, 0, "mkdir")?;
    let recursive = call.arg(1).and_then(|value| value.as_boolean()).unwrap_or(false);
    let root = fs_root(shared)?;
    let resolved = if recursive {
        fs_resolve_create(root.as_deref(), &raw)
    } else {
        fs_resolve_write(root.as_deref(), &raw)
    };
    let path = match resolved {
        Ok(path) => path,
        Err(failure) => return Ok(fs_failure_value(failure)),
    };
    let result = if recursive {
        std::fs::create_dir_all(&path)
    } else {
        std::fs::create_dir(&path)
    };
    Ok(fs_io_result(result))
}

fn native_fs_remove(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let raw = fs_string_arg(call, 0, "remove")?;
    let recursive = call.arg(1).and_then(|value| value.as_boolean()).unwrap_or(false);
    let force = call.arg(2).and_then(|value| value.as_boolean()).unwrap_or(false);
    let root = fs_root(shared)?;
    let path = match fs_resolve_lstat(root.as_deref(), &raw) {
        Ok(path) => path,
        Err(failure) => {
            if force && failure.code == "ENOENT" {
                return Ok(fs_ok_value());
            }
            return Ok(fs_failure_value(failure));
        }
    };
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && force => {
            return Ok(fs_ok_value());
        }
        Err(error) => return Ok(fs_failure_value(fs_failure(&error))),
    };
    let result = if metadata.is_dir() {
        if recursive {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_dir(&path)
        }
    } else {
        std::fs::remove_file(&path)
    };
    if force
        && result
            .as_ref()
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    {
        return Ok(fs_ok_value());
    }
    Ok(fs_io_result(result))
}

fn native_fs_rename(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let from = fs_string_arg(call, 0, "rename")?;
    let to = fs_string_arg(call, 1, "rename")?;
    let root = fs_root(shared)?;
    let from_path = match fs_resolve_read(root.as_deref(), &from) {
        Ok(path) => path,
        Err(failure) => return Ok(fs_failure_value(failure)),
    };
    let to_path = match fs_resolve_write(root.as_deref(), &to) {
        Ok(path) => path,
        Err(failure) => return Ok(fs_failure_value(failure)),
    };
    Ok(fs_io_result(std::fs::rename(from_path, to_path)))
}

fn native_fs_copy_file(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let from = fs_string_arg(call, 0, "copyFile")?;
    let to = fs_string_arg(call, 1, "copyFile")?;
    let root = fs_root(shared)?;
    let from_path = match fs_resolve_read(root.as_deref(), &from) {
        Ok(path) => path,
        Err(failure) => return Ok(fs_failure_value(failure)),
    };
    let to_path = match fs_resolve_write(root.as_deref(), &to) {
        Ok(path) => path,
        Err(failure) => return Ok(fs_failure_value(failure)),
    };
    Ok(fs_io_result(std::fs::copy(from_path, to_path).map(|_| ())))
}

fn native_fs_realpath(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let raw = fs_string_arg(call, 0, "realpath")?;
    let root = fs_root(shared)?;
    let path = match fs_resolve_read(root.as_deref(), &raw) {
        Ok(path) => path,
        Err(failure) => return Ok(fs_failure_value(failure)),
    };
    let canonical = if root.is_some() {
        path
    } else {
        match std::fs::canonicalize(&path) {
            Ok(canonical) => canonical,
            Err(error) => return Ok(fs_failure_value(fs_failure(&error))),
        }
    };
    Ok(fs_path_value(&canonical))
}

#[cfg(not(unix))]
fn fs_time_ms(time: std::io::Result<std::time::SystemTime>) -> f64 {
    time.ok()
        .and_then(|time| {
            time.duration_since(std::time::UNIX_EPOCH)
                .ok()
                .map(|duration| duration.as_secs_f64() * 1000.0)
        })
        .unwrap_or(0.0)
}

fn fs_metadata_value(metadata: &std::fs::Metadata) -> JsValue {
    let file_type = metadata.file_type();
    #[cfg(unix)]
    let (mode, ino, dev, nlink, uid, gid, atime_ms, mtime_ms, ctime_ms) = {
        use std::os::unix::fs::MetadataExt;
        (
            metadata.mode(),
            metadata.ino(),
            metadata.dev(),
            metadata.nlink(),
            metadata.uid(),
            metadata.gid(),
            metadata.atime() as f64 * 1000.0 + metadata.atime_nsec() as f64 / 1_000_000.0,
            metadata.mtime() as f64 * 1000.0 + metadata.mtime_nsec() as f64 / 1_000_000.0,
            metadata.ctime() as f64 * 1000.0 + metadata.ctime_nsec() as f64 / 1_000_000.0,
        )
    };
    #[cfg(not(unix))]
    let (mode, ino, dev, nlink, uid, gid, atime_ms, mtime_ms, ctime_ms) = (
        0u32,
        0u64,
        0u64,
        0u64,
        0u32,
        0u32,
        fs_time_ms(metadata.accessed()),
        fs_time_ms(metadata.modified()),
        fs_time_ms(metadata.modified()),
    );
    let birthtime_ms = metadata.created().map_or(mtime_ms, |time| {
        time.duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_secs_f64() * 1000.0)
            .unwrap_or(mtime_ms)
    });
    JsValue::string(
        serde_json::json!({
            "ok": true,
            "size": metadata.len(),
            "mode": mode,
            "ino": ino,
            "dev": dev,
            "nlink": nlink,
            "uid": uid,
            "gid": gid,
            "isFile": file_type.is_file(),
            "isDirectory": file_type.is_dir(),
            "isSymbolicLink": file_type.is_symlink(),
            "atimeMs": atime_ms,
            "mtimeMs": mtime_ms,
            "ctimeMs": ctime_ms,
            "birthtimeMs": birthtime_ms,
        })
        .to_string(),
    )
}

fn native_fs_stat(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let raw = fs_string_arg(call, 0, "stat")?;
    let follow = call.arg(1).and_then(|value| value.as_boolean()).unwrap_or(true);
    let root = fs_root(shared)?;
    let path = if follow {
        fs_resolve_read(root.as_deref(), &raw)
    } else {
        fs_resolve_lstat(root.as_deref(), &raw)
    };
    let path = match path {
        Ok(path) => path,
        Err(failure) => return Ok(fs_failure_value(failure)),
    };
    let metadata = if follow {
        std::fs::metadata(&path)
    } else {
        std::fs::symlink_metadata(&path)
    };
    match metadata {
        Ok(metadata) => Ok(fs_metadata_value(&metadata)),
        Err(error) => Ok(fs_failure_value(fs_failure(&error))),
    }
}

#[cfg(unix)]
fn fs_set_mode(path: &std::path::Path, mode: u64) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode as u32))
}

#[cfg(not(unix))]
fn fs_set_mode(path: &std::path::Path, mode: u64) -> std::io::Result<()> {
    let mut permissions = std::fs::metadata(path)?.permissions();
    permissions.set_readonly(mode & 0o200 == 0);
    std::fs::set_permissions(path, permissions)
}

fn native_fs_chmod(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let raw = fs_string_arg(call, 0, "chmod")?;
    let mode = arg_u64(call, 1, "fsChmod mode")?;
    let root = fs_root(shared)?;
    let path = match fs_resolve_read(root.as_deref(), &raw) {
        Ok(path) => path,
        Err(failure) => return Ok(fs_failure_value(failure)),
    };
    Ok(fs_io_result(fs_set_mode(&path, mode)))
}

#[cfg(unix)]
fn fs_make_symlink(target: &str, link: &std::path::Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn fs_make_symlink(target: &str, link: &std::path::Path) -> std::io::Result<()> {
    if std::fs::metadata(target).is_ok_and(|metadata| metadata.is_dir()) {
        std::os::windows::fs::symlink_dir(target, link)
    } else {
        std::os::windows::fs::symlink_file(target, link)
    }
}

#[cfg(not(any(unix, windows)))]
fn fs_make_symlink(_target: &str, _link: &std::path::Path) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "symlinks are not supported on this platform",
    ))
}

fn native_fs_symlink(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let target = fs_string_arg(call, 0, "symlink")?;
    let link = fs_string_arg(call, 1, "symlink")?;
    let root = fs_root(shared)?;
    let link_path = match fs_resolve_write(root.as_deref(), &link) {
        Ok(path) => path,
        Err(failure) => return Ok(fs_failure_value(failure)),
    };
    Ok(fs_io_result(fs_make_symlink(&target, &link_path)))
}

fn native_fs_readlink(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let raw = fs_string_arg(call, 0, "readlink")?;
    let root = fs_root(shared)?;
    let path = match fs_resolve_lstat(root.as_deref(), &raw) {
        Ok(path) => path,
        Err(failure) => return Ok(fs_failure_value(failure)),
    };
    match std::fs::read_link(&path) {
        Ok(target) => Ok(fs_path_value(&target)),
        Err(error) => Ok(fs_failure_value(fs_failure(&error))),
    }
}

fn native_fs_link(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let existing = fs_string_arg(call, 0, "link")?;
    let link = fs_string_arg(call, 1, "link")?;
    let root = fs_root(shared)?;
    let existing_path = match fs_resolve_read(root.as_deref(), &existing) {
        Ok(path) => path,
        Err(failure) => return Ok(fs_failure_value(failure)),
    };
    let link_path = match fs_resolve_write(root.as_deref(), &link) {
        Ok(path) => path,
        Err(failure) => return Ok(fs_failure_value(failure)),
    };
    Ok(fs_io_result(std::fs::hard_link(existing_path, link_path)))
}

fn fs_bad_fd(message: &str) -> JsValue {
    fs_failure_value(FsFailure {
        code: "EBADF",
        message: message.to_owned(),
    })
}

fn fs_position_arg(call: &FunctionCall<'_>, index: usize) -> Result<Option<u64>, JsError> {
    let value = call.arg(index).and_then(|arg| arg.as_number()).unwrap_or(-1.0);
    if !value.is_finite() || value.fract() != 0.0 {
        return Err(type_error("fs: position must be an integer"));
    }
    if value < 0.0 { Ok(None) } else { Ok(Some(value as u64)) }
}

#[cfg(unix)]
fn fs_read_at(file: &std::fs::File, buffer: &mut [u8], position: u64) -> std::io::Result<usize> {
    use std::os::unix::fs::FileExt;
    file.read_at(buffer, position)
}

#[cfg(windows)]
fn fs_read_at(file: &std::fs::File, buffer: &mut [u8], position: u64) -> std::io::Result<usize> {
    use std::os::windows::fs::FileExt;
    file.seek_read(buffer, position)
}

#[cfg(not(any(unix, windows)))]
fn fs_read_at(_file: &std::fs::File, _buffer: &mut [u8], _position: u64) -> std::io::Result<usize> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "positioned reads are not supported on this platform",
    ))
}

#[cfg(unix)]
fn fs_write_at(file: &std::fs::File, data: &[u8], position: u64) -> std::io::Result<usize> {
    use std::os::unix::fs::FileExt;
    file.write_at(data, position)
}

#[cfg(windows)]
fn fs_write_at(file: &std::fs::File, data: &[u8], position: u64) -> std::io::Result<usize> {
    use std::os::windows::fs::FileExt;
    file.seek_write(data, position)
}

#[cfg(not(any(unix, windows)))]
fn fs_write_at(_file: &std::fs::File, _data: &[u8], _position: u64) -> std::io::Result<usize> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "positioned writes are not supported on this platform",
    ))
}

fn fs_open_options(flags: &str) -> Result<std::fs::OpenOptions, &'static str> {
    let mut options = std::fs::OpenOptions::new();
    match flags {
        "r" | "rs" | "sr" => {
            options.read(true);
        }
        "r+" | "rs+" | "sr+" => {
            options.read(true).write(true);
        }
        "w" => {
            options.write(true).create(true).truncate(true);
        }
        "wx" | "xw" => {
            options.write(true).create_new(true);
        }
        "w+" => {
            options.read(true).write(true).create(true).truncate(true);
        }
        "wx+" | "xw+" => {
            options.read(true).write(true).create_new(true);
        }
        "a" => {
            options.write(true).create(true).append(true);
        }
        "ax" | "xa" => {
            options.write(true).create_new(true).append(true);
        }
        "a+" => {
            options.read(true).write(true).create(true).append(true);
        }
        "ax+" | "xa+" => {
            options.read(true).write(true).create_new(true).append(true);
        }
        _ => return Err("EINVAL"),
    }
    Ok(options)
}

fn v8_heap_statistics_json(engine: &JsContext) -> String {
    let stats = engine.heap_statistics(0);
    serde_json::json!({
        "total_heap_size": stats.total_heap_size,
        "total_heap_size_executable": stats.total_heap_size_executable,
        "total_physical_size": stats.total_physical_size,
        "total_available_size": stats.total_available_size,
        "used_heap_size": stats.used_heap_size,
        "heap_size_limit": stats.heap_size_limit,
        "malloced_memory": stats.malloced_memory,
        "peak_malloced_memory": stats.peak_malloced_memory,
        "does_zap_garbage": stats.does_zap_garbage,
        "number_of_native_contexts": stats.number_of_native_contexts,
        "number_of_detached_contexts": stats.number_of_detached_contexts,
        "total_global_handles_size": stats.total_global_handles_size,
        "used_global_handles_size": stats.used_global_handles_size,
        "external_memory": stats.external_memory,
    })
    .to_string()
}

fn native_v8_heap_statistics(_call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let payload = shared.state().borrow().heap_stats_json.clone();
    match payload {
        Some(json) => Ok(JsValue::string(json)),
        None => Err(type_error("v8HeapStatistics: heap statistics are not available yet")),
    }
}

fn native_fs_open(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let raw = fs_string_arg(call, 0, "open")?;
    let flags = call
        .arg(1)
        .and_then(|value| value.as_string())
        .unwrap_or_else(|| "r".to_owned());
    let options = match fs_open_options(&flags) {
        Ok(options) => options,
        Err(code) => {
            return Ok(fs_failure_value(FsFailure {
                code,
                message: format!("invalid open flags `{flags}`"),
            }));
        }
    };
    let root = fs_root(shared)?;
    let writing = flags.starts_with('w') || flags.starts_with('a') || flags.contains('+') || flags.contains('x');
    let resolved = if writing {
        fs_resolve_write(root.as_deref(), &raw)
    } else {
        fs_resolve_read(root.as_deref(), &raw)
    };
    let path = match resolved {
        Ok(path) => path,
        Err(failure) => return Ok(fs_failure_value(failure)),
    };
    match options.open(&path) {
        Ok(file) => {
            let state_rc = shared.state();
            let mut state = state_rc.borrow_mut();
            let id = state.next_fs_fd;
            state.next_fs_fd += 1;
            state.fs_files.insert(id, file);
            Ok(JsValue::string(serde_json::json!({ "ok": true, "fd": id }).to_string()))
        }
        Err(error) => Ok(fs_failure_value(fs_failure(&error))),
    }
}

fn native_fs_read_fd(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    use std::io::Read;
    let fd = arg_u64(call, 0, "fsReadFd handle")?;
    let length = arg_u64(call, 1, "fsReadFd length")? as usize;
    let length = length.min(64 * 1024 * 1024);
    let position = fs_position_arg(call, 2)?;
    if length == 0 {
        return Ok(JsValue::string(
            serde_json::json!({ "ok": true, "bytesRead": 0, "data": "" }).to_string(),
        ));
    }
    let state_rc = shared.state();
    let mut state = state_rc.borrow_mut();
    let Some(file) = state.fs_files.get_mut(&fd) else {
        return Ok(fs_bad_fd("bad file descriptor"));
    };
    let mut buffer = vec![0u8; length];
    let result = match position {
        Some(position) => fs_read_at(file, &mut buffer, position),
        None => file.read(&mut buffer),
    };
    match result {
        Ok(bytes_read) => {
            buffer.truncate(bytes_read);
            Ok(JsValue::string(
                serde_json::json!({
                    "ok": true,
                    "bytesRead": bytes_read,
                    "data": crate::base64::encode(&buffer),
                })
                .to_string(),
            ))
        }
        Err(error) => Ok(fs_failure_value(fs_failure(&error))),
    }
}

fn native_fs_write_fd(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    use std::io::Write;
    let fd = arg_u64(call, 0, "fsWriteFd handle")?;
    let data = arg_base64(call, 1, "fsWriteFd data")?;
    let position = fs_position_arg(call, 2)?;
    let state_rc = shared.state();
    let mut state = state_rc.borrow_mut();
    let Some(file) = state.fs_files.get_mut(&fd) else {
        return Ok(fs_bad_fd("bad file descriptor"));
    };
    let result = match position {
        Some(position) => fs_write_at(file, &data, position),
        None => file.write(&data),
    };
    match result {
        Ok(bytes_written) => Ok(JsValue::string(
            serde_json::json!({ "ok": true, "bytesWritten": bytes_written }).to_string(),
        )),
        Err(error) => Ok(fs_failure_value(fs_failure(&error))),
    }
}

fn native_fs_close_fd(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let fd = arg_u64(call, 0, "fsCloseFd handle")?;
    let state_rc = shared.state();
    let removed = state_rc.borrow_mut().fs_files.remove(&fd);
    if removed.is_none() {
        return Ok(fs_bad_fd("bad file descriptor"));
    }
    Ok(fs_ok_value())
}

fn native_fs_stat_fd(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let fd = arg_u64(call, 0, "fsStatFd handle")?;
    let state_rc = shared.state();
    let state = state_rc.borrow();
    let Some(file) = state.fs_files.get(&fd) else {
        return Ok(fs_bad_fd("bad file descriptor"));
    };
    match file.metadata() {
        Ok(metadata) => Ok(fs_metadata_value(&metadata)),
        Err(error) => Ok(fs_failure_value(fs_failure(&error))),
    }
}

fn native_fs_ftruncate(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let fd = arg_u64(call, 0, "fsFtruncate handle")?;
    let length = arg_u64(call, 1, "fsFtruncate length")?;
    let state_rc = shared.state();
    let mut state = state_rc.borrow_mut();
    let Some(file) = state.fs_files.get_mut(&fd) else {
        return Ok(fs_bad_fd("bad file descriptor"));
    };
    Ok(fs_io_result(file.set_len(length)))
}

fn native_fs_watch_start(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let raw = fs_string_arg(call, 0, "watch")?;
    let recursive = call.arg(1).and_then(|value| value.as_boolean()).unwrap_or(false);
    let root = fs_root(shared)?;
    let path = match fs_resolve_read(root.as_deref(), &raw) {
        Ok(path) => path,
        Err(failure) => return Ok(fs_failure_value(failure)),
    };
    let state_rc = shared.state();
    let result = state_rc.borrow_mut().fs_watch.watch(&path, recursive);
    match result {
        Ok(id) => Ok(JsValue::string(serde_json::json!({ "ok": true, "id": id }).to_string())),
        Err(message) => Ok(fs_failure_value(FsFailure { code: "EIO", message })),
    }
}

fn native_fs_watch_close(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let id = arg_u64(call, 0, "fsWatchClose handle")?;
    let state_rc = shared.state();
    state_rc.borrow_mut().fs_watch.close(id);
    Ok(fs_ok_value())
}

fn native_tls_system_roots(_call: &FunctionCall<'_>) -> Result<JsValue, JsError> {
    let pems = crate::sockets::system_root_pem_blocks();
    let encoded = serde_json::to_string(&pems)
        .map_err(|error| JsError::new(ErrorKind::Error, format!("tlsSystemRoots: {error}")))?;
    Ok(JsValue::string(encoded))
}

fn resolve_tls_pfx(pfx_base64: &str, passphrase: Option<&str>, label: &str) -> Result<(String, String), JsError> {
    let bytes = crate::base64::decode(pfx_base64)
        .map_err(|message| type_error(format!("{label}: invalid base64 PKCS#12 data: {message}")))?;
    crate::sockets::pkcs12_to_pem(&bytes, passphrase.unwrap_or(""))
        .map_err(|message| type_error(format!("{label}: {message}")))
}

fn native_net_connect(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let host = call
        .arg(0)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error("netConnect: expected a host string"))?;
    let port = arg_u64(call, 1, "netConnect port")?;
    if port == 0 || port > 65535 {
        return Err(type_error("netConnect: port must be between 1 and 65535"));
    }
    let options_json = call.arg(2).and_then(|value| value.as_string()).unwrap_or_default();
    let options: NetConnectOptions = if options_json.trim().is_empty() {
        NetConnectOptions::default()
    } else {
        serde_json::from_str(&options_json)
            .map_err(|error| type_error(format!("netConnect: invalid options: {error}")))?
    };
    authorize_net_host(shared, &host)?;
    let (pfx_cert_pem, pfx_key_pem) = match options.pfx_base64.as_deref() {
        Some(pfx_base64) => {
            let (cert_pem, key_pem) = resolve_tls_pfx(pfx_base64, options.passphrase.as_deref(), "netConnect")?;
            (Some(cert_pem), Some(key_pem))
        }
        None => (None, None),
    };
    let tls = options.tls.then(|| TlsClientOptions {
        servername: options
            .servername
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| host.clone()),
        reject_unauthorized: options.reject_unauthorized.unwrap_or(true),
        ca_pem: options.ca_pem,
        cert_pem: pfx_cert_pem.or(options.cert_pem),
        key_pem: pfx_key_pem.or(options.key_pem),
    });
    let state_rc = shared.state();
    let mut state = state_rc.borrow_mut();
    let id = state.sockets.connect(&host, port as u16, tls);
    Ok(JsValue::number(id as f64))
}

fn native_net_start_tls(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let id = arg_u64(call, 0, "netStartTls socket id")?;
    let options_json = call.arg(1).and_then(|value| value.as_string()).unwrap_or_default();
    let options: NetConnectOptions = if options_json.trim().is_empty() {
        NetConnectOptions::default()
    } else {
        serde_json::from_str(&options_json)
            .map_err(|error| type_error(format!("netStartTls: invalid options: {error}")))?
    };
    let (pfx_cert_pem, pfx_key_pem) = match options.pfx_base64.as_deref() {
        Some(pfx_base64) => {
            let (cert_pem, key_pem) = resolve_tls_pfx(pfx_base64, options.passphrase.as_deref(), "netStartTls")?;
            (Some(cert_pem), Some(key_pem))
        }
        None => (None, None),
    };
    let tls = TlsClientOptions {
        servername: options
            .servername
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "localhost".to_owned()),
        reject_unauthorized: options.reject_unauthorized.unwrap_or(true),
        ca_pem: options.ca_pem,
        cert_pem: pfx_cert_pem.or(options.cert_pem),
        key_pem: pfx_key_pem.or(options.key_pem),
    };
    let state_rc = shared.state();
    let mut state = state_rc.borrow_mut();
    if !state.sockets.start_tls(id, tls) {
        return Err(type_error(format!("netStartTls: socket {id} is not connected")));
    }
    Ok(JsValue::boolean(true))
}

fn native_net_listen(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let host = call
        .arg(0)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error("netListen: expected a host string"))?;
    let port = arg_u64(call, 1, "netListen port")?;
    if port > 65535 {
        return Err(type_error("netListen: port must be between 0 and 65535"));
    }
    let _backlog = call.arg(2).and_then(|value| value.as_number());
    let options_json = call.arg(3).and_then(|value| value.as_string()).unwrap_or_default();
    let options: NetListenOptions = if options_json.trim().is_empty() {
        NetListenOptions::default()
    } else {
        serde_json::from_str(&options_json)
            .map_err(|error| type_error(format!("netListen: invalid options: {error}")))?
    };
    authorize_net_listen_host(shared, &host)?;
    let (cert_pem, key_pem) = match options.pfx_base64.as_deref() {
        Some(pfx_base64) => {
            let (cert_pem, key_pem) = resolve_tls_pfx(pfx_base64, options.passphrase.as_deref(), "netListen")?;
            (Some(cert_pem), Some(key_pem))
        }
        None => (options.cert_pem, options.key_pem),
    };
    let tls = match (cert_pem, key_pem) {
        (None, None) => None,
        (Some(cert_pem), Some(key_pem)) => Some(
            crate::sockets::server_tls_config(&cert_pem, &key_pem, options.ca_pem.as_deref(), options.request_cert)
                .map_err(|message| type_error(format!("netListen: {message}")))?,
        ),
        _ => {
            return Err(type_error(
                "netListen: TLS servers require both a certificate and a private key",
            ));
        }
    };
    let state_rc = shared.state();
    let mut state = state_rc.borrow_mut();
    let id = state.sockets.listen(&host, port as u16, tls);
    Ok(JsValue::number(id as f64))
}

fn native_net_server_close(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let id = arg_u64(call, 0, "netServerClose handle")?;
    let state_rc = shared.state();
    state_rc.borrow_mut().sockets.close_server(id);
    Ok(JsValue::undefined())
}

fn native_net_write(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let id = arg_u64(call, 0, "netWrite handle")?;
    let bytes = arg_base64(call, 1, "netWrite input")?;
    let state_rc = shared.state();
    let accepted = state_rc.borrow_mut().sockets.write(id, bytes);
    Ok(JsValue::boolean(accepted))
}

fn native_net_end(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let id = arg_u64(call, 0, "netEnd handle")?;
    let state_rc = shared.state();
    let accepted = state_rc.borrow_mut().sockets.end(id);
    Ok(JsValue::boolean(accepted))
}

fn native_net_destroy(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let id = arg_u64(call, 0, "netDestroy handle")?;
    let state_rc = shared.state();
    state_rc.borrow_mut().sockets.destroy(id);
    Ok(JsValue::undefined())
}

fn native_poll_socket_events(_call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let state_rc = shared.state();
    let payload = state_rc.borrow_mut().sockets.take_events_json();
    Ok(JsValue::string(payload))
}

fn native_dgram_create(_call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let state_rc = shared.state();
    let id = state_rc.borrow_mut().dgram.create();
    Ok(JsValue::number(id as f64))
}

fn dgram_host_arg(call: &FunctionCall<'_>, index: usize, label: &str) -> Result<String, JsError> {
    call.arg(index)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error(format!("dgram: expected a host string for {label}")))
}

fn dgram_port_arg(call: &FunctionCall<'_>, index: usize, allow_zero: bool) -> Result<u16, JsError> {
    let port = arg_u64(call, index, "dgram port")?;
    let minimum = if allow_zero { 0 } else { 1 };
    if port < minimum || port > 65535 {
        return Err(type_error(format!("dgram: port must be between {minimum} and 65535")));
    }
    Ok(port as u16)
}

fn native_dgram_bind(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let id = arg_u64(call, 0, "dgramBind handle")?;
    let host = dgram_host_arg(call, 1, "bind")?;
    let port = dgram_port_arg(call, 2, true)?;
    authorize_net_listen_host(shared, &host)?;
    let state_rc = shared.state();
    state_rc.borrow_mut().dgram.bind(id, &host, port);
    Ok(JsValue::undefined())
}

fn native_dgram_connect(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let id = arg_u64(call, 0, "dgramConnect handle")?;
    let host = dgram_host_arg(call, 1, "connect")?;
    let port = dgram_port_arg(call, 2, false)?;
    authorize_net_host(shared, &host)?;
    let state_rc = shared.state();
    state_rc.borrow_mut().dgram.connect(id, &host, port);
    Ok(JsValue::undefined())
}

fn native_dgram_send(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let id = arg_u64(call, 0, "dgramSend handle")?;
    let data = arg_base64(call, 1, "dgramSend data")?;
    let host = dgram_host_arg(call, 2, "send")?;
    let port = dgram_port_arg(call, 3, true)?;
    let target = if host.is_empty() && port == 0 {
        None
    } else {
        if host.is_empty() {
            return Err(type_error("dgramSend: a destination address is required"));
        }
        authorize_net_host(shared, &host)?;
        Some((host, port))
    };
    let state_rc = shared.state();
    let accepted = state_rc.borrow_mut().dgram.send(id, data, target);
    Ok(JsValue::boolean(accepted))
}

fn native_dgram_close(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let id = arg_u64(call, 0, "dgramClose handle")?;
    let state_rc = shared.state();
    state_rc.borrow_mut().dgram.close(id);
    Ok(JsValue::undefined())
}

#[derive(Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkerSpawnOptions {
    #[serde(default)]
    worker_data: Option<String>,
    #[serde(default)]
    _name: Option<String>,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    stack_size_mb: Option<f64>,
    #[serde(default)]
    max_old_generation_size_mb: Option<f64>,
    #[serde(default)]
    max_young_generation_size_mb: Option<f64>,
}

fn worker_stack_size(stack_size_mb: Option<f64>) -> Result<usize, String> {
    let Some(mb) = stack_size_mb else {
        return Ok(crate::workers::WORKER_STACK_SIZE);
    };
    if !mb.is_finite() || mb <= 0.0 || mb > 1024.0 {
        return Err("Worker: resourceLimits.stackSizeMb must be between 0 and 1024".to_owned());
    }
    Ok(((mb * 1024.0 * 1024.0) as usize).max(64 * 1024))
}

fn worker_max_old_generation_bytes(mb: Option<f64>) -> Result<Option<usize>, String> {
    worker_generation_bytes(mb, "maxOldGenerationSizeMb")
}

fn worker_max_young_generation_bytes(mb: Option<f64>) -> Result<Option<usize>, String> {
    worker_generation_bytes(mb, "maxYoungGenerationSizeMb")
}

fn worker_generation_bytes(mb: Option<f64>, field: &str) -> Result<Option<usize>, String> {
    let Some(mb) = mb else {
        return Ok(None);
    };
    if !mb.is_finite() || mb <= 0.0 || mb > 1_048_576.0 {
        return Err(format!("Worker: resourceLimits.{field} must be a positive number"));
    }
    Ok(Some((mb * 1024.0 * 1024.0) as usize))
}

fn synthetic_worker_entry(bundle: &Bundle) -> String {
    let mut index = 0u64;
    loop {
        let candidate = if index == 0 {
            "__korvid_worker_eval__.js".to_owned()
        } else {
            format!("__korvid_worker_eval_{index}__.js")
        };
        if !bundle.files().iter().any(|file| file.path == candidate) {
            return candidate;
        }
        index += 1;
    }
}

fn normalize_bundle_path(path: &str) -> Option<String> {
    let path = path.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() { None } else { Some(parts.join("/")) }
}

fn resolve_bundle_module(
    bundle: &Bundle,
    requested: &str,
    label: &str,
    compiled_modules: &BTreeSet<String>,
) -> Result<String, String> {
    if requested.trim().is_empty() {
        return Err(format!("{label}: script path must be a non-empty string"));
    }
    let requested = if let Some(rest) = requested.strip_prefix("file://") {
        rest.strip_prefix("localhost").unwrap_or(rest).trim_start_matches('/')
    } else {
        requested
    };
    let mut candidates = Vec::new();
    if let Some(candidate) = normalize_bundle_path(requested) {
        candidates.push(candidate);
    }
    let parent = bundle.entry().rsplit_once('/').map_or("", |(directory, _)| directory);
    let joined = if parent.is_empty() {
        requested.to_owned()
    } else {
        format!("{parent}/{requested}")
    };
    if let Some(candidate) = normalize_bundle_path(&joined)
        && !candidates.contains(&candidate)
    {
        candidates.push(candidate);
    }
    for candidate in &candidates {
        if compiled_modules.contains(candidate) {
            return Ok(candidate.clone());
        }
        if bundle
            .files()
            .iter()
            .any(|file| file.path == *candidate && file.kind == FileKind::Js)
        {
            return Ok(candidate.clone());
        }
    }
    if let Some(file) = bundle.files().iter().find(|file| candidates.contains(&file.path)) {
        return Err(format!(
            "{label}: script `{requested}` (`{}`) is not a JavaScript module",
            file.path
        ));
    }
    Err(format!("{label}: Cannot find module '{requested}' in the bundle"))
}

fn resolve_worker_entry(
    bundle: &Bundle,
    requested: &str,
    compiled_modules: &BTreeSet<String>,
) -> Result<String, String> {
    resolve_bundle_module(bundle, requested, "Worker", compiled_modules)
}

/// The shared-buffer attachments passed as extra positional arguments after the
/// bridge function's fixed arguments (ADR 032): each must be a
/// `SharedArrayBuffer`, and its block travels out-of-band with the message.
fn shared_attachments(call: &FunctionCall<'_>, from: usize) -> Result<Vec<SharedAttachment>, JsError> {
    let message = "Worker: shared buffer attachments must be SharedArrayBuffers";
    let mut attachments = Vec::new();
    for value in call.args().iter().skip(from) {
        let Some(info) = slag::buffer_info(value) else {
            return Err(type_error(message));
        };
        if !info.is_shared {
            return Err(type_error(message));
        }
        attachments.push(SharedAttachment {
            block: info.block,
            byte_length: info.byte_length,
        });
    }
    Ok(attachments)
}

fn native_worker_spawn(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let requested = call
        .arg(0)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error("Worker: script path must be a string"))?;
    let options_json = call.arg(1).and_then(|value| value.as_string()).unwrap_or_default();
    let options: WorkerSpawnOptions = if options_json.trim().is_empty() {
        WorkerSpawnOptions::default()
    } else {
        serde_json::from_str(&options_json).map_err(|error| type_error(format!("Worker: invalid options: {error}")))?
    };
    let attachments = shared_attachments(call, 2)?;
    let WorkerSpawnOptions {
        worker_data,
        code,
        stack_size_mb,
        max_old_generation_size_mb,
        max_young_generation_size_mb,
        ..
    } = options;
    let stack_size = worker_stack_size(stack_size_mb).map_err(type_error)?;
    let max_old_generation = worker_max_old_generation_bytes(max_old_generation_size_mb).map_err(type_error)?;
    let max_young_generation = worker_max_young_generation_bytes(max_young_generation_size_mb).map_err(type_error)?;
    let (manager, bundle) = {
        let state_rc = shared.state();
        let state = state_rc.borrow();
        let Some(bundle) = state.worker_bundle.clone() else {
            return Err(type_error("Worker: this realm has no worker template"));
        };
        let bundle = if let Some(code) = code {
            let entry = synthetic_worker_entry(&bundle);
            bundle.with_entry(entry.clone()).add_source(entry, code)
        } else {
            let entry = resolve_worker_entry(&bundle, &requested, &state.compiled_modules).map_err(type_error)?;
            bundle.with_entry(entry)
        };
        (state.workers.clone(), bundle)
    };
    let worker_data_json = worker_data.unwrap_or_else(|| "[\"u\"]".to_owned());
    let spawned = manager
        .spawn(
            bundle,
            worker_data_json,
            attachments,
            stack_size,
            max_old_generation,
            max_young_generation,
        )
        .map_err(|message| type_error(format!("Worker: {message}")))?;
    Ok(JsValue::string(
        serde_json::json!({
            "id": spawned.worker_id,
            "threadId": spawned.worker_id,
            "portId": spawned.port_id,
        })
        .to_string(),
    ))
}

fn native_worker_terminate(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let id = arg_u64(call, 0, "workerTerminate worker")?;
    let state_rc = shared.state();
    let found = state_rc.borrow().workers.terminate(id);
    Ok(JsValue::boolean(found))
}

fn native_worker_ref(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let id = arg_u64(call, 0, "workerRef worker")?;
    let refed = call
        .arg(1)
        .and_then(|value| value.as_boolean())
        .ok_or_else(|| type_error("workerRef: expected a boolean"))?;
    let state_rc = shared.state();
    let found = state_rc.borrow().workers.set_ref(id, refed);
    Ok(JsValue::boolean(found))
}

fn native_port_create(_call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let state_rc = shared.state();
    let (first, second) = state_rc.borrow().workers.create_channel();
    if first == 0 || second == 0 {
        return Err(type_error("MessageChannel: cannot allocate a message port"));
    }
    Ok(JsValue::string(serde_json::json!([first, second]).to_string()))
}

fn native_port_post(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let id = arg_u64(call, 0, "portPost port")?;
    let data = call
        .arg(1)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error("portPost: expected a JSON payload"))?;
    let transfers_json = call.arg(2).and_then(|value| value.as_string()).unwrap_or_default();
    let transfers: Vec<u64> = if transfers_json.trim().is_empty() {
        Vec::new()
    } else {
        serde_json::from_str(&transfers_json)
            .map_err(|error| type_error(format!("portPost: invalid transfer list: {error}")))?
    };
    let shared_attachments = shared_attachments(call, 3)?;
    let state_rc = shared.state();
    state_rc
        .borrow()
        .workers
        .post(id, data, &transfers, shared_attachments)
        .map_err(type_error)?;
    Ok(JsValue::boolean(true))
}

fn native_port_close(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let id = arg_u64(call, 0, "portClose port")?;
    let state_rc = shared.state();
    state_rc.borrow().workers.close_port(id);
    Ok(JsValue::undefined())
}

fn native_port_ref(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let id = arg_u64(call, 0, "portRef port")?;
    let refed = call
        .arg(1)
        .and_then(|value| value.as_boolean())
        .ok_or_else(|| type_error("portRef: expected a boolean"))?;
    let state_rc = shared.state();
    let found = state_rc.borrow().workers.set_port_ref(id, refed);
    Ok(JsValue::boolean(found))
}

fn native_process_spawn(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let program = call
        .arg(0)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error("processSpawn: command must be a string"))?;
    let args_json = call.arg(1).and_then(|value| value.as_string()).unwrap_or_default();
    let options_json = call.arg(2).and_then(|value| value.as_string()).unwrap_or_default();
    let request = SpawnRequest::parse(program, &args_json, &options_json).map_err(type_error)?;
    let (capability, manager) = {
        let state_rc = shared.state();
        let state = state_rc.borrow();
        (state.process.clone(), state.processes.clone())
    };
    authorize_spawn(&capability, &request.program).map_err(type_error)?;
    let spawned = match manager.spawn(request) {
        Ok(spawned) => spawned,
        Err(message) => {
            return Ok(JsValue::string(serde_json::json!({ "error": message }).to_string()));
        }
    };
    Ok(JsValue::string(
        serde_json::json!({ "id": spawned.id, "pid": spawned.pid }).to_string(),
    ))
}

fn native_process_spawn_sync(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let program = call
        .arg(0)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error("processSpawnSync: command must be a string"))?;
    let args_json = call.arg(1).and_then(|value| value.as_string()).unwrap_or_default();
    let options_json = call.arg(2).and_then(|value| value.as_string()).unwrap_or_default();
    let capability = shared.state().borrow().process.clone();
    let result = crate::process::spawn_sync(program, &args_json, &options_json, &capability).map_err(type_error)?;
    Ok(JsValue::string(
        serde_json::json!({
            "pid": result.pid,
            "status": result.exit_code,
            "signal": result.signal,
            "stdout": crate::base64::encode(&result.stdout),
            "stderr": crate::base64::encode(&result.stderr),
            "error": result.error,
            "timedOut": result.timed_out,
        })
        .to_string(),
    ))
}

fn native_process_write(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let id = arg_u64(call, 0, "processWrite process")?;
    let bytes = arg_base64(call, 1, "processWrite input")?;
    let state_rc = shared.state();
    let accepted = state_rc.borrow().processes.write(id, bytes);
    Ok(JsValue::boolean(accepted))
}

fn native_process_end(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let id = arg_u64(call, 0, "processEnd process")?;
    let state_rc = shared.state();
    let accepted = state_rc.borrow().processes.end(id);
    Ok(JsValue::boolean(accepted))
}

fn native_process_kill(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let id = arg_u64(call, 0, "processKill process")?;
    let signal = call
        .arg(1)
        .and_then(|value| value.as_string())
        .unwrap_or_else(|| "SIGTERM".to_owned());
    let tree = call.arg(2).and_then(|value| value.as_boolean()).unwrap_or(false);
    let (capability, manager) = {
        let state_rc = shared.state();
        let state = state_rc.borrow();
        (state.process.clone(), state.processes.clone())
    };
    let killed = manager.kill(id, &signal, &capability, tree).map_err(type_error)?;
    Ok(JsValue::boolean(killed))
}

fn native_process_ref(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let id = arg_u64(call, 0, "processRef process")?;
    let refed = call
        .arg(1)
        .and_then(|value| value.as_boolean())
        .ok_or_else(|| type_error("processRef: expected a boolean"))?;
    let state_rc = shared.state();
    let found = state_rc.borrow().processes.set_ref(id, refed);
    Ok(JsValue::boolean(found))
}

fn native_poll_process_events(_call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let state_rc = shared.state();
    let payload = state_rc.borrow().processes.take_events_json();
    Ok(JsValue::string(payload))
}

fn native_process_send(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let id = arg_u64(call, 0, "processSend process")?;
    let data = call
        .arg(1)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error("processSend: expected a JSON payload"))?;
    let state_rc = shared.state();
    let accepted = state_rc.borrow().processes.send(id, data);
    Ok(JsValue::boolean(accepted))
}

fn native_process_disconnect(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let id = arg_u64(call, 0, "processDisconnect process")?;
    let state_rc = shared.state();
    let accepted = state_rc.borrow().processes.disconnect(id);
    Ok(JsValue::boolean(accepted))
}

fn native_process_fork(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let requested = call
        .arg(0)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error("fork: module path must be a string"))?;
    let args_json = call.arg(1).and_then(|value| value.as_string()).unwrap_or_default();
    let options_json = call.arg(2).and_then(|value| value.as_string()).unwrap_or_default();
    let args: Vec<String> = if args_json.trim().is_empty() {
        Vec::new()
    } else {
        serde_json::from_str(&args_json).map_err(|error| type_error(format!("fork: invalid args: {error}")))?
    };
    let exec_path = if options_json.trim().is_empty() {
        None
    } else {
        let value: serde_json::Value = serde_json::from_str(&options_json)
            .map_err(|error| type_error(format!("fork: invalid options: {error}")))?;
        value
            .get("execPath")
            .and_then(|value| value.as_str())
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    let explicit_exec = exec_path.is_some();
    let current_exe = std::env::current_exe().ok();
    let program = match exec_path {
        Some(path) => path,
        None => current_exe
            .as_ref()
            .ok_or_else(|| type_error("fork: cannot locate the running executable"))?
            .to_string_lossy()
            .into_owned(),
    };
    let same_executable = match &current_exe {
        Some(current) => {
            let program_path = std::path::PathBuf::from(&program);
            *current == program_path
                || std::fs::canonicalize(current).ok().is_some_and(|current| {
                    std::fs::canonicalize(&program_path)
                        .ok()
                        .is_some_and(|other| current == other)
                })
        }
        None => !explicit_exec,
    };
    let (manager, bundle, capability, entry) = {
        let state_rc = shared.state();
        let state = state_rc.borrow();
        let Some(bundle) = state.worker_bundle.clone() else {
            return Err(type_error("fork: this realm has no bundle template"));
        };
        let entry = resolve_bundle_module(&bundle, &requested, "fork", &state.compiled_modules).map_err(type_error)?;
        (state.processes.clone(), bundle, state.process.clone(), entry)
    };
    let request = SpawnRequest::parse(program, "[]", &options_json).map_err(type_error)?;
    authorize_spawn(&capability, &request.program).map_err(type_error)?;
    let args_json =
        serde_json::to_string(&args).map_err(|error| type_error(format!("fork: cannot encode args: {error}")))?;
    let mut request = request
        .with_extra_env(FORK_ENTRY_ENV, entry)
        .with_extra_env(FORK_ARGS_ENV, args_json)
        .remove_env("KORVID_TEST")
        .remove_env("KORVID_TEST_FILTER")
        .with_ipc();
    if same_executable && bundle.program().is_none() {
        if let Some(config) = bundle.disk_config() {
            request = request.with_extra_env(crate::disk::DISK_CONFIG_ENV, config.to_owned());
        } else if let Ok(config) = std::env::var(crate::disk::DISK_CONFIG_ENV)
            && !config.is_empty()
        {
            request = request.with_extra_env(crate::disk::DISK_CONFIG_ENV, config);
        }
    }
    let spawned = match manager.spawn(request) {
        Ok(spawned) => spawned,
        Err(message) => {
            return Ok(JsValue::string(serde_json::json!({ "error": message }).to_string()));
        }
    };
    Ok(JsValue::string(
        serde_json::json!({ "id": spawned.id, "pid": spawned.pid }).to_string(),
    ))
}

fn native_ipc_send(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let data = call
        .arg(0)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error("ipcSend: expected a JSON payload"))?;
    let state_rc = shared.state();
    let state = state_rc.borrow();
    let accepted = state.fork_ipc.as_ref().is_some_and(|ipc| ipc.send(data));
    Ok(JsValue::boolean(accepted))
}

fn native_ipc_disconnect(_call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let state_rc = shared.state();
    let state = state_rc.borrow();
    if let Some(ipc) = state.fork_ipc.as_ref() {
        ipc.disconnect();
    }
    Ok(JsValue::undefined())
}

fn native_ipc_connected(_call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let state_rc = shared.state();
    let state = state_rc.borrow();
    let connected = state.fork_ipc.as_ref().is_some_and(ForkIpc::connected);
    Ok(JsValue::boolean(connected))
}

fn native_ipc_ref(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let refed = call
        .arg(0)
        .and_then(|value| value.as_boolean())
        .ok_or_else(|| type_error("ipcRef: expected a boolean"))?;
    let state_rc = shared.state();
    let state = state_rc.borrow();
    if let Some(ipc) = state.fork_ipc.as_ref() {
        ipc.set_ref(refed);
        Ok(JsValue::boolean(true))
    } else {
        Ok(JsValue::boolean(false))
    }
}

fn arg_u64(call: &FunctionCall<'_>, index: usize, what: &str) -> Result<u64, JsError> {
    let number = call
        .arg(index)
        .and_then(|value| value.as_number())
        .ok_or_else(|| type_error(format!("{what}: expected a number")))?;
    if !number.is_finite() || number < 0.0 || number.fract() != 0.0 || number > u64::MAX as f64 {
        return Err(type_error(format!("{what}: expected a non-negative integer")));
    }
    Ok(number as u64)
}

fn native_open_window(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let window_id = arg_u64(call, 0, "openWindow window id")?;
    let options_json = call
        .arg(1)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error("openWindow: expected options JSON"))?;
    let options: WindowOptionsSpec = serde_json::from_str(&options_json)
        .map_err(|error| type_error(format!("openWindow: invalid options: {error}")))?;
    options
        .validate()
        .map_err(|message| type_error(format!("openWindow: {message}")))?;
    let state_rc = shared.state();
    let mut state = state_rc.borrow_mut();
    if state.windows.contains_key(&window_id)
        || state.pending_opens.iter().any(|pending| pending.window_id == window_id)
    {
        return Err(type_error(format!("openWindow: window {window_id} already exists")));
    }
    state.pending_opens.push(PendingOpen { window_id, options });
    Ok(JsValue::undefined())
}

fn native_notify(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let window_id = arg_u64(call, 0, "notify window id")?;
    let state_rc = shared.state();
    let mut state = state_rc.borrow_mut();
    if state.windows.contains_key(&window_id) {
        state.dirty.insert(window_id);
    }
    Ok(JsValue::undefined())
}

fn native_stop_propagation(_call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    shared.state().borrow_mut().stop_propagation = true;
    Ok(JsValue::undefined())
}

fn native_request_frame(_call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    shared.state().borrow_mut().frame_requested = true;
    Ok(JsValue::undefined())
}

fn native_window_action(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let window_id = arg_u64(call, 0, "windowAction window id")?;
    let action = call
        .arg(1)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error("windowAction: expected an action name"))?;
    let value = call.arg(2).and_then(|value| value.as_string()).unwrap_or_default();
    let action = match action.as_str() {
        "setTitle" => WindowAction::SetTitle(value),
        "close" => WindowAction::Close,
        "refresh" => WindowAction::Refresh,
        "activate" => WindowAction::Activate,
        "focus" => WindowAction::Focus(value),
        "scrollListToItem" => {
            let spec: ListScrollSpec = serde_json::from_str(&value)
                .map_err(|error| type_error(format!("windowAction: invalid scrollListToItem payload: {error}")))?;
            WindowAction::ScrollListToItem(spec)
        }
        other => {
            return Err(type_error(format!("windowAction: unknown action `{other}`")));
        }
    };
    let state_rc = shared.state();
    let mut state = state_rc.borrow_mut();
    if !state.windows.contains_key(&window_id) {
        return Err(type_error(format!("windowAction: unknown window {window_id}")));
    }
    state.actions.push(Action::Window { window_id, action });
    Ok(JsValue::undefined())
}

fn apply_list_scroll(handle: &gpui::UniformListScrollHandle, spec: &ListScrollSpec) {
    let strategy = match spec.strategy {
        ListScrollStrategy::Top => gpui::ScrollStrategy::Top,
        ListScrollStrategy::Center => gpui::ScrollStrategy::Center,
        ListScrollStrategy::Bottom => gpui::ScrollStrategy::Bottom,
        ListScrollStrategy::Nearest => gpui::ScrollStrategy::Nearest,
    };
    match (spec.strict, spec.offset) {
        (false, 0) => handle.scroll_to_item(spec.index, strategy),
        (false, offset) => handle.scroll_to_item_with_offset(spec.index, strategy, offset),
        (true, 0) => handle.scroll_to_item_strict(spec.index, strategy),
        (true, offset) => handle.scroll_to_item_strict_with_offset(spec.index, strategy, offset),
    }
}

fn native_app_action(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let action = call
        .arg(0)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error("appAction: expected an action name"))?;
    let flag = call.arg(1).and_then(|value| value.as_boolean()).unwrap_or(false);
    let action = match action.as_str() {
        "quit" => AppAction::Quit,
        "activate" => AppAction::Activate(flag),
        other => {
            return Err(type_error(format!("appAction: unknown action `{other}`")));
        }
    };
    shared.state().borrow_mut().actions.push(Action::App(action));
    Ok(JsValue::undefined())
}

fn native_window_info(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let window_id = arg_u64(call, 0, "windowInfo window id")?;
    let state_rc = shared.state();
    let state = state_rc.borrow();
    match state.windows.get(&window_id) {
        Some(slot) => Ok(JsValue::string(slot.info.to_json())),
        None => Ok(JsValue::null()),
    }
}

fn native_element_bounds(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let window_id = arg_u64(call, 0, "elementBounds window id")?;
    let element_id = call
        .arg(1)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error("elementBounds: expected an element id string"))?;
    match shared.element_bounds_json(window_id, &element_id) {
        Some(json) => Ok(JsValue::string(json)),
        None => Ok(JsValue::null()),
    }
}

fn native_request_measure(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let window_id = arg_u64(call, 0, "requestMeasure window id")?;
    let state_rc = shared.state();
    let mut state = state_rc.borrow_mut();
    let in_frame = state.in_frame_window == Some(window_id);
    let live = in_frame || state.windows.get(&window_id).is_some_and(|slot| slot.handle.is_some());
    if !live {
        return Ok(JsValue::boolean(false));
    }
    state.measure_pending.insert(window_id);
    if state.in_frame_window != Some(window_id) {
        state.dirty.insert(window_id);
    }
    Ok(JsValue::boolean(true))
}

#[cfg(feature = "kit")]
fn native_kit_get_theme(_call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let json = shared.state().borrow().kit_theme.effective_json();
    Ok(JsValue::string(json))
}

#[cfg(feature = "kit")]
fn native_kit_set_theme(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let json = call
        .arg(0)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error("kitSetTheme: expected a JSON string"))?;
    let input = crate::kit::parse_theme_input(&json).map_err(type_error)?;
    let state_rc = shared.state();
    let mut state = state_rc.borrow_mut();
    state.kit_theme.apply_input(input);
    state.actions.push(Action::KitTheme);
    let effective = state.kit_theme.effective_json();
    Ok(JsValue::string(effective))
}

fn native_clipboard_read(_call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let state_rc = shared.state();
    let state = state_rc.borrow();
    match state.clipboard.as_deref() {
        Some(text) => Ok(JsValue::string(text)),
        None => Ok(JsValue::null()),
    }
}

fn native_clipboard_write(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let text = call
        .arg(0)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error("clipboardWrite: expected a string"))?;
    let state_rc = shared.state();
    let mut state = state_rc.borrow_mut();
    state.clipboard = Some(text.clone());
    state.actions.push(Action::App(AppAction::ClipboardWrite(text)));
    Ok(JsValue::undefined())
}

fn native_active_window(_call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let state_rc = shared.state();
    let state = state_rc.borrow();
    let active = state
        .windows
        .iter()
        .find(|(_, slot)| slot.info.is_active)
        .map(|(window_id, _)| *window_id);
    match active {
        Some(window_id) => Ok(JsValue::number(window_id as f64)),
        None => Ok(JsValue::null()),
    }
}

fn asset_path(call: &FunctionCall<'_>, what: &str) -> Result<String, JsError> {
    call.arg(0)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error(format!("{what}: expected a path string")))
}

fn native_asset_list(_call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let paths = shared.assets().list();
    let json = serde_json::to_string(&paths).map_err(|error| type_error(format!("assetList: {error}")))?;
    Ok(JsValue::string(json))
}

fn native_asset_has(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let path = asset_path(call, "assetHas")?;
    Ok(JsValue::boolean(shared.assets().has(&path)))
}

fn native_asset_read_base64(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let path = asset_path(call, "assetReadBase64")?;
    match shared.assets().base64(&path) {
        Some(encoded) => Ok(JsValue::string(encoded)),
        None => Ok(JsValue::null()),
    }
}

fn native_asset_read_text(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let path = asset_path(call, "assetReadText")?;
    match shared.assets().read_text(&path) {
        Ok(Some(text)) => Ok(JsValue::string(text)),
        Ok(None) => Ok(JsValue::null()),
        Err(message) => Err(JsError::new(ErrorKind::Error, format!("assetReadText: {message}"))),
    }
}

fn native_napi_load(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let path = asset_path(call, "napiLoad")?;
    load_native_addon(call, shared, &path)
}

fn native_napi_load_addon(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let directory = asset_path(call, "napiLoadAddon")?;
    let assets = shared.native_assets().list();
    let selected = crate::native::select_addon_for_directory(&assets, &directory)
        .map_err(|message| JsError::new(ErrorKind::Error, format!("napiLoadAddon: {message}")))?;
    load_native_addon(call, shared, &selected.path)
}

fn native_napi_load_package(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let package = asset_path(call, "napiLoadPackage")?;
    let assets = shared.native_assets().list();
    let selected = crate::native::select_addon_for_package(&assets, &package)
        .map_err(|message| JsError::new(ErrorKind::Error, format!("napiLoadPackage: {message}")))?;
    load_native_addon(call, shared, &selected.path)
}

fn load_native_addon(call: &FunctionCall<'_>, shared: &Shared, path: &str) -> Result<JsValue, JsError> {
    let path = path.to_owned();
    let assets = shared.native_assets();
    let asset = assets
        .list()
        .into_iter()
        .find(|asset| asset.path == path)
        .ok_or_else(|| JsError::new(ErrorKind::Error, format!("native addon `{path}` is not in this bundle")))?;
    if asset.kind != NativeAssetKind::NodeAddon {
        return Err(JsError::new(
            ErrorKind::Error,
            format!("native asset `{path}` is not a Node-API addon"),
        ));
    }
    if let Some(target) = &asset.target
        && !target.matches_current()
    {
        return Err(JsError::new(
            ErrorKind::Error,
            format!(
                "native addon `{path}` targets `{}`, but this runner is `{}`",
                target.triple,
                crate::native::NativeTarget::current().triple
            ),
        ));
    }
    #[cfg(not(feature = "napi8"))]
    {
        let _ = (call, asset);
        Err(JsError::new(
            ErrorKind::Error,
            format!("native addon `{path}` cannot be loaded: this runner was built without the `napi8` feature"),
        ))
    }
    #[cfg(feature = "napi8")]
    {
        let materialized = assets
            .materialize(&path)
            .map_err(|message| JsError::new(ErrorKind::Error, format!("native addon `{path}`: {message}")))?
            .ok_or_else(|| JsError::new(ErrorKind::Error, format!("native addon `{path}` is not in this bundle")))?;
        let state_rc = shared.state();
        let mut env_slot = state_rc.borrow_mut().napi_env.take();
        let result = crate::napi::load_addon_module(call, &mut env_slot, &materialized);
        state_rc.borrow_mut().napi_env = env_slot;
        result.map_err(|error| JsError::new(ErrorKind::Error, format!("native addon `{path}`: {}", error.message)))
    }
}

fn fetch_error(message: String) -> JsError {
    JsError::new(ErrorKind::TypeError, message)
}

fn native_fetch_start(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let payload = call
        .arg(0)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error("fetchStart: expected a request JSON string"))?;
    let request = net::parse_request(&payload).map_err(fetch_error)?;
    let state_rc = shared.state();
    let mut state = state_rc.borrow_mut();
    net::authorize_url(&state.net, &request.url).map_err(fetch_error)?;
    state.next_fetch_id += 1;
    let id = state.next_fetch_id;
    state.active_fetches.insert(id);
    state.fetch_jobs.push(FetchJob { id, request });
    Ok(JsValue::number(id as f64))
}

fn native_fetch_abort(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let id = arg_u64(call, 0, "fetchAbort")?;
    let state_rc = shared.state();
    let mut state = state_rc.borrow_mut();
    state.active_fetches.remove(&id);
    Ok(JsValue::undefined())
}

fn storage_area(call: &FunctionCall<'_>, what: &str) -> Result<StorageArea, JsError> {
    let area = call
        .arg(0)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error(format!("{what}: expected a storage area string")))?;
    StorageArea::parse(&area).ok_or_else(|| type_error(format!("{what}: unknown storage area `{area}`")))
}

fn storage_string(call: &FunctionCall<'_>, index: usize, what: &str) -> Result<String, JsError> {
    call.arg(index)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error(format!("{what}: expected a string")))
}

fn storage_failure(message: String) -> JsError {
    JsError::new(ErrorKind::Error, format!("korvid: {message}"))
}

fn native_storage_get(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let area = storage_area(call, "storageGet")?;
    let key = storage_string(call, 1, "storageGet")?;
    let state_rc = shared.state();
    let state = state_rc.borrow();
    match state.storage.get(area, &key).map_err(storage_failure)? {
        Some(value) => Ok(JsValue::string(value)),
        None => Ok(JsValue::null()),
    }
}

fn native_storage_set(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let area = storage_area(call, "storageSet")?;
    let key = storage_string(call, 1, "storageSet")?;
    let value = storage_string(call, 2, "storageSet")?;
    let state_rc = shared.state();
    let mut state = state_rc.borrow_mut();
    state.storage.set(area, key, value).map_err(storage_failure)?;
    Ok(JsValue::undefined())
}

fn native_storage_remove(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let area = storage_area(call, "storageRemove")?;
    let key = storage_string(call, 1, "storageRemove")?;
    let state_rc = shared.state();
    let mut state = state_rc.borrow_mut();
    state.storage.remove(area, &key).map_err(storage_failure)?;
    Ok(JsValue::undefined())
}

fn native_storage_clear(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let area = storage_area(call, "storageClear")?;
    let state_rc = shared.state();
    let mut state = state_rc.borrow_mut();
    state.storage.clear(area).map_err(storage_failure)?;
    Ok(JsValue::undefined())
}

fn native_storage_keys(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let area = storage_area(call, "storageKeys")?;
    let state_rc = shared.state();
    let state = state_rc.borrow();
    let keys = state.storage.keys(area).map_err(storage_failure)?;
    let json = serde_json::to_string(&keys).map_err(|error| type_error(format!("storageKeys: {error}")))?;
    Ok(JsValue::string(json))
}

fn write_process_stream(call: &FunctionCall<'_>, stderr: bool, what: &str) -> Result<JsValue, JsError> {
    use std::io::Write;
    let encoded = call
        .arg(0)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error(format!("{what}: expected base64 data")))?;
    let bytes = crate::base64::decode(&encoded).map_err(|message| type_error(format!("{what}: {message}")))?;
    let result = if stderr {
        let mut stream = std::io::stderr().lock();
        stream.write_all(&bytes).and_then(|()| stream.flush())
    } else {
        let mut stream = std::io::stdout().lock();
        stream.write_all(&bytes).and_then(|()| stream.flush())
    };
    Ok(JsValue::boolean(result.is_ok()))
}

fn native_process_stdin_start(_call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let accepted = shared.state().borrow_mut().stdin.start();
    Ok(JsValue::boolean(accepted))
}

fn native_process_signal_subscribe(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let name = call.arg(0).and_then(|value| value.as_string()).unwrap_or_default();
    let accepted = shared.state().borrow_mut().signals.subscribe(&name);
    Ok(JsValue::boolean(accepted))
}

fn native_process_signal_unsubscribe(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let name = call.arg(0).and_then(|value| value.as_string()).unwrap_or_default();
    let removed = shared.state().borrow_mut().signals.unsubscribe(&name);
    Ok(JsValue::boolean(removed))
}

fn native_process_exit(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let code = call
        .arg(0)
        .and_then(|value| value.as_number())
        .filter(|value| value.is_finite())
        .map_or(0, |value| value.trunc() as i32);
    let state_rc = shared.state();
    let mut state = state_rc.borrow_mut();
    state.exit_code = Some(code);
    state.exit_requested = true;
    state.quitting = true;
    state.actions.push(Action::App(AppAction::Quit));
    Ok(JsValue::undefined())
}

fn native_process_chdir(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let directory = call
        .arg(0)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error("process.chdir: directory must be a string"))?;
    let capability = shared.state().borrow().fs.clone();
    let payload = match change_directory(&capability, &directory) {
        Ok(()) => serde_json::json!({ "ok": true }),
        Err((code, message)) => serde_json::json!({ "error": code, "message": message }),
    };
    Ok(JsValue::string(payload.to_string()))
}

fn change_directory(capability: &FsCapability, directory: &str) -> Result<(), (String, String)> {
    if directory.trim().is_empty() {
        return Err((
            "EINVAL".to_owned(),
            "process.chdir: directory must be a non-empty string".to_owned(),
        ));
    }
    let target = std::path::Path::new(directory);
    match capability {
        FsCapability::Disabled => Err((
            "EPERM".to_owned(),
            "korvid: process.chdir is not available (capabilities.fs is disabled)".to_owned(),
        )),
        FsCapability::Full => std::env::set_current_dir(target).map_err(chdir_io_error),
        FsCapability::Rooted(root) => {
            let resolved = if target.is_absolute() {
                target.to_path_buf()
            } else {
                std::env::current_dir().map_err(chdir_io_error)?.join(target)
            };
            let canonical_target = std::fs::canonicalize(&resolved).map_err(chdir_io_error)?;
            let canonical_root = std::fs::canonicalize(root).map_err(chdir_io_error)?;
            if !canonical_target.starts_with(&canonical_root) {
                return Err((
                    "EACCES".to_owned(),
                    "process.chdir: directory is outside the fs root".to_owned(),
                ));
            }
            std::env::set_current_dir(&canonical_target).map_err(chdir_io_error)
        }
    }
}

fn chdir_io_error(error: std::io::Error) -> (String, String) {
    let code = match error.kind() {
        std::io::ErrorKind::NotFound => "ENOENT",
        std::io::ErrorKind::PermissionDenied => "EACCES",
        std::io::ErrorKind::AlreadyExists => "EEXIST",
        _ => "EINVAL",
    };
    (code.to_owned(), error.to_string())
}

fn native_process_kill_pid(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let number = call
        .arg(0)
        .and_then(|value| value.as_number())
        .ok_or_else(|| type_error("process.kill: pid must be a non-zero integer"))?;
    if !number.is_finite() || number == 0.0 || number.fract() != 0.0 || number.abs() > f64::from(i32::MAX) {
        return Err(type_error("process.kill: pid must be a non-zero integer"));
    }
    let pid = number as i32;
    let signal = call
        .arg(1)
        .and_then(|value| value.as_string())
        .unwrap_or_else(|| "SIGTERM".to_owned());
    let (capability, manager) = {
        let state_rc = shared.state();
        let state = state_rc.borrow();
        (state.process.clone(), state.processes.clone())
    };
    let result = manager.kill_pid(pid, &signal, &capability).map_err(type_error)?;
    Ok(JsValue::string(result))
}

fn native_process_argv(_call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let argv = shared.state().borrow().argv.clone();
    let json = serde_json::to_string(&argv)
        .map_err(|error| JsError::new(ErrorKind::Error, format!("processArgv: {error}")))?;
    Ok(JsValue::string(json))
}

fn node_platform() -> &'static str {
    match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        other => other,
    }
}

fn node_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        other => other,
    }
}

fn env_value(keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|key| std::env::var(key).ok().filter(|value| !value.is_empty()))
}

#[cfg(windows)]
const HOME_KEYS: &[&str] = &["USERPROFILE", "HOME"];
#[cfg(not(windows))]
const HOME_KEYS: &[&str] = &["HOME", "USERPROFILE"];

fn os_homedir() -> String {
    env_value(HOME_KEYS).unwrap_or_default()
}

fn os_tmpdir() -> String {
    std::env::temp_dir().to_string_lossy().into_owned()
}

fn os_type() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "Windows_NT"
    }
    #[cfg(target_os = "macos")]
    {
        "Darwin"
    }
    #[cfg(target_os = "linux")]
    {
        "Linux"
    }
    #[cfg(target_os = "freebsd")]
    {
        "FreeBSD"
    }
    #[cfg(not(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux",
        target_os = "freebsd"
    )))]
    {
        std::env::consts::OS
    }
}

fn os_machine() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        match std::env::consts::ARCH {
            "aarch64" => "arm64",
            other => other,
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::env::consts::ARCH
    }
}

fn os_system_info_json() -> String {
    use serde_json::json;
    use sysinfo::{CpuRefreshKind, MemoryRefreshKind, RefreshKind, System};
    let system = System::new_with_specifics(
        RefreshKind::new()
            .with_cpu(CpuRefreshKind::everything())
            .with_memory(MemoryRefreshKind::everything()),
    );
    let cpus: Vec<serde_json::Value> = system
        .cpus()
        .iter()
        .map(|cpu| {
            json!({
                "model": cpu.brand(),
                "speed": cpu.frequency(),
                "times": { "user": 0, "nice": 0, "sys": 0, "idle": 0, "irq": 0 },
            })
        })
        .collect();
    let load = System::load_average();
    json!({
        "type": os_type(),
        "release": System::kernel_version().unwrap_or_default(),
        "version": System::os_version().unwrap_or_default(),
        "hostname": System::host_name().unwrap_or_default(),
        "totalmem": system.total_memory(),
        "freemem": system.free_memory(),
        "uptime": System::uptime(),
        "loadavg": [load.one, load.five, load.fifteen],
        "cpus": cpus,
        "endianness": if cfg!(target_endian = "big") { "BE" } else { "LE" },
        "machine": os_machine(),
        "availableParallelism": std::thread::available_parallelism()
            .map(|value| value.get())
            .unwrap_or(1),
    })
    .to_string()
}

fn os_user_info_json() -> String {
    let username = env_value(&["USER", "USERNAME", "LOGNAME"]).unwrap_or_default();
    let shell = env_value(&["SHELL"]).map_or(serde_json::Value::Null, serde_json::Value::from);
    #[cfg(unix)]
    let (uid, gid) = {
        use rustix::process::{getgid, getuid};
        (i64::from(getuid().as_raw()), i64::from(getgid().as_raw()))
    };
    #[cfg(not(unix))]
    let (uid, gid) = (-1i64, -1i64);
    serde_json::json!({
        "uid": uid,
        "gid": gid,
        "username": username,
        "homedir": os_homedir(),
        "shell": shell,
    })
    .to_string()
}

#[cfg(unix)]
fn os_constants_json() -> String {
    use rustix::process::Signal;
    serde_json::json!({
        "signals": {
            "SIGHUP": Signal::HUP.as_raw(),
            "SIGINT": Signal::INT.as_raw(),
            "SIGQUIT": Signal::QUIT.as_raw(),
            "SIGILL": Signal::ILL.as_raw(),
            "SIGTRAP": Signal::TRAP.as_raw(),
            "SIGABRT": Signal::ABORT.as_raw(),
            "SIGBUS": Signal::BUS.as_raw(),
            "SIGFPE": Signal::FPE.as_raw(),
            "SIGKILL": Signal::KILL.as_raw(),
            "SIGUSR1": Signal::USR1.as_raw(),
            "SIGSEGV": Signal::SEGV.as_raw(),
            "SIGUSR2": Signal::USR2.as_raw(),
            "SIGPIPE": Signal::PIPE.as_raw(),
            "SIGALRM": Signal::ALARM.as_raw(),
            "SIGTERM": Signal::TERM.as_raw(),
            "SIGCHLD": Signal::CHILD.as_raw(),
            "SIGCONT": Signal::CONT.as_raw(),
            "SIGSTOP": Signal::STOP.as_raw(),
            "SIGTSTP": Signal::TSTP.as_raw(),
            "SIGTTIN": Signal::TTIN.as_raw(),
            "SIGTTOU": Signal::TTOU.as_raw(),
            "SIGURG": Signal::URG.as_raw(),
            "SIGWINCH": Signal::WINCH.as_raw(),
            "SIGSYS": Signal::SYS.as_raw(),
        }
    })
    .to_string()
}

#[cfg(not(unix))]
fn os_constants_json() -> String {
    serde_json::json!({
        "signals": {
            "SIGHUP": 1,
            "SIGINT": 2,
            "SIGILL": 4,
            "SIGFPE": 8,
            "SIGKILL": 9,
            "SIGSEGV": 11,
            "SIGTERM": 15,
            "SIGBREAK": 21,
            "SIGABRT": 22,
        }
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resolved::ResolvedPackageImports;

    fn prepared() -> Result<(Shared, PreparedEntry), RunnerError> {
        let bundle = Bundle::new("src/main.js").add_source("src/main.js", "export default function main() {}");
        Shared::prepare(&bundle, HostBuilder::new())
    }

    fn eval_error(shared: &Shared, source: &str) -> String {
        let engine_rc = shared.engine();
        let mut engine = engine_rc.borrow_mut();
        match engine.eval(source) {
            Ok(value) => panic!("expected an error, got {}", value.type_name()),
            Err(error) => describe_js_error(&mut engine, &error),
        }
    }

    fn eval_value(shared: &Shared, source: &str) -> Result<JsValue, RunnerError> {
        let engine_rc = shared.engine();
        let mut engine = engine_rc.borrow_mut();
        engine
            .eval(source)
            .map_err(|error| RunnerError::Engine(describe_js_error(&mut engine, &error)))
    }

    #[test]
    fn builtin_utf8_validate_adapter_runs_from_a_resolved_package_import() -> Result<(), RunnerError> {
        let bundle = Bundle::new("src/main.js")
            .with_resolved_imports(ResolvedImports {
                root: BTreeMap::from([("utf-8-validate".to_owned(), "korvid/adapter/utf-8-validate".to_owned())]),
                packages: Vec::new(),
            })
            .add_source(
                "src/main.js",
                "import isValidUTF8 from 'utf-8-validate';\n\
                 globalThis.__utf8_valid = isValidUTF8(new Uint8Array([0xce, 0xba]));\n\
                 globalThis.__utf8_invalid = isValidUTF8(new Uint8Array([0xff]));\n\
                 export default function main() {}",
            );
        let (shared, entry) = Shared::prepare(&bundle, HostBuilder::new())?;
        shared.launch_headless(entry).map_err(RunnerError::Startup)?;
        assert_eq!(eval_value(&shared, "globalThis.__utf8_valid")?.as_boolean(), Some(true));
        assert_eq!(
            eval_value(&shared, "globalThis.__utf8_invalid")?.as_boolean(),
            Some(false)
        );
        Ok(())
    }

    #[test]
    fn module_resolver_prefers_builtins_aliases_resolved_imports_then_host_modules() {
        let resolver = ModuleResolver {
            host_modules: HashSet::from(["native".to_owned(), "host_only".to_owned()]),
            modules: BTreeMap::from([("alias".to_owned(), "src/alias.js".to_owned())]),
            resolved_imports: ResolvedImports {
                root: BTreeMap::from([
                    ("korvid".to_owned(), "src/fake-korvid.js".to_owned()),
                    ("alias".to_owned(), "src/resolved-alias.js".to_owned()),
                    (
                        "pkg".to_owned(),
                        "node_modules/.korvid/pkg@1.0.0/node_modules/pkg/index.js".to_owned(),
                    ),
                    ("native".to_owned(), "src/shadow-native.js".to_owned()),
                    ("only-root".to_owned(), "src/only-root.js".to_owned()),
                ]),
                packages: vec![ResolvedPackageImports {
                    prefix: "node_modules/.korvid/pkg@1.0.0/node_modules/pkg/".to_owned(),
                    imports: BTreeMap::from([
                        ("pkg".to_owned(), "src/pkg-self.js".to_owned()),
                        ("native".to_owned(), "src/pkg-native.js".to_owned()),
                    ]),
                }],
            },
            files: HashSet::from(["src/alias.js".to_owned(), "src/dep.js".to_owned()]),
        };
        let resolve = |specifier: &str, referrer: Option<&str>| -> Option<String> {
            let specifier = JsString::from_utf8(specifier);
            let referrer = referrer.map(JsString::from_utf8);
            resolver
                .resolve_imported_specifier(&specifier, referrer.as_ref())
                .map(|value| value.to_string_lossy())
        };

        assert_eq!(resolve("korvid", Some("src/main.js")).as_deref(), Some("korvid"));
        assert_eq!(resolve("node:path", Some("src/main.js")).as_deref(), Some("node:path"));
        assert_eq!(resolve("alias", Some("src/main.js")).as_deref(), Some("src/alias.js"));
        assert_eq!(
            resolve("pkg", Some("src/main.js")).as_deref(),
            Some("node_modules/.korvid/pkg@1.0.0/node_modules/pkg/index.js")
        );
        assert_eq!(
            resolve("native", Some("src/main.js")).as_deref(),
            Some("src/shadow-native.js")
        );
        assert_eq!(resolve("host_only", Some("src/main.js")).as_deref(), Some("host_only"));
        assert_eq!(resolve("./dep.js", Some("src/main.js")).as_deref(), Some("src/dep.js"));

        let package_referrer = "node_modules/.korvid/pkg@1.0.0/node_modules/pkg/index.js";
        assert_eq!(
            resolve("pkg", Some(package_referrer)).as_deref(),
            Some("src/pkg-self.js")
        );
        assert_eq!(
            resolve("native", Some(package_referrer)).as_deref(),
            Some("src/pkg-native.js")
        );
        assert_eq!(resolve("only-root", Some(package_referrer)), None);
        assert_eq!(resolve("unknown", Some("src/main.js")), None);
    }

    #[test]
    fn resolved_imports_link_root_and_package_bare_specifiers() -> Result<(), RunnerError> {
        let bundle = Bundle::new("src/main.js")
            .with_resolved_imports(ResolvedImports {
                root: BTreeMap::from([
                    (
                        "pkg/sub".to_owned(),
                        "node_modules/.korvid/pkg@1.0.0/node_modules/pkg/sub.js".to_owned(),
                    ),
                    ("pkg2".to_owned(), "src/root-pkg2.js".to_owned()),
                ]),
                packages: vec![ResolvedPackageImports {
                    prefix: "node_modules/.korvid/pkg@1.0.0/node_modules/pkg/".to_owned(),
                    imports: BTreeMap::from([(
                        "pkg2".to_owned(),
                        "node_modules/.korvid/pkg2@1.0.0/node_modules/pkg2/index.js".to_owned(),
                    )]),
                }],
            })
            .add_source(
                "src/main.js",
                "import { value } from 'pkg/sub';\nglobalThis.__resolved = value;\nexport default function main() {}",
            )
            .add_source(
                "node_modules/.korvid/pkg@1.0.0/node_modules/pkg/sub.js",
                "import { dep } from 'pkg2';\nimport { leaf } from './leaf.js';\nexport const value = `sub+${dep}+${leaf}`;",
            )
            .add_source(
                "node_modules/.korvid/pkg@1.0.0/node_modules/pkg/leaf.js",
                "export const leaf = 'leaf';",
            )
            .add_source(
                "node_modules/.korvid/pkg2@1.0.0/node_modules/pkg2/index.js",
                "export const dep = 'package';",
            )
            .add_source("src/root-pkg2.js", "export const dep = 'root';");
        let (shared, entry) = Shared::prepare(&bundle, HostBuilder::new())?;
        shared.launch_headless(entry).map_err(RunnerError::Startup)?;
        assert_eq!(
            eval_value(&shared, "globalThis.__resolved")?.as_string().as_deref(),
            Some("sub+package+leaf")
        );
        Ok(())
    }

    #[test]
    fn native_open_window_validates_and_queues() -> Result<(), RunnerError> {
        let (shared, _entry) = prepared()?;
        let message = eval_error(&shared, r#"__korvid.openWindow(1, '{"bogus":true}')"#);
        assert!(message.contains("invalid options"), "{message}");
        let message = eval_error(&shared, r#"__korvid.openWindow(1, '{"width":0}')"#);
        assert!(message.contains("width must be a positive number"), "{message}");
        let message = eval_error(&shared, r#"__korvid.openWindow(1, 'nope')"#);
        assert!(message.contains("invalid options"), "{message}");

        {
            let engine_rc = shared.engine();
            let mut engine = engine_rc.borrow_mut();
            engine
                .eval(r#"__korvid.openWindow(1, '{"title":"One"}')"#)
                .map_err(|error| RunnerError::Engine(describe_js_error(&mut engine, &error)))?;
        }
        let message = eval_error(&shared, r#"__korvid.openWindow(1, '{}')"#);
        assert!(message.contains("window 1 already exists"), "{message}");

        let state_rc = shared.state();

        let state = state_rc.borrow();
        assert_eq!(state.pending_opens.len(), 1);
        assert_eq!(state.pending_opens[0].window_id, 1);
        assert_eq!(state.pending_opens[0].options.title.as_deref(), Some("One"));
        Ok(())
    }

    #[test]
    fn native_window_and_app_actions_validate_names_and_ids() -> Result<(), RunnerError> {
        let (shared, _entry) = prepared()?;
        let message = eval_error(&shared, r#"__korvid.windowAction(7, "bounce", "")"#);
        assert!(message.contains("unknown action `bounce`"), "{message}");
        let message = eval_error(&shared, r#"__korvid.windowAction(7, "close", "")"#);
        assert!(message.contains("unknown window 7"), "{message}");
        let message = eval_error(&shared, r#"__korvid.windowAction("x", "close", "")"#);
        assert!(message.contains("expected a number"), "{message}");
        let message = eval_error(&shared, r#"__korvid.windowAction(-1, "close", "")"#);
        assert!(message.contains("non-negative integer"), "{message}");
        let message = eval_error(&shared, r#"__korvid.appAction("explode", false)"#);
        assert!(message.contains("unknown action `explode`"), "{message}");

        {
            let engine_rc = shared.engine();
            let mut engine = engine_rc.borrow_mut();
            engine
                .eval(r#"__korvid.appAction("activate", true)"#)
                .map_err(|error| RunnerError::Engine(describe_js_error(&mut engine, &error)))?;
        }
        let state_rc = shared.state();
        let state = state_rc.borrow();
        assert_eq!(state.actions.len(), 1);
        assert!(matches!(state.actions[0], Action::App(AppAction::Activate(true))));
        Ok(())
    }

    #[test]
    fn element_bounds_bridge_serializes_last_layout() -> Result<(), RunnerError> {
        let (shared, _entry) = prepared()?;
        shared.record_element_bounds(
            1,
            "box",
            Bounds {
                origin: gpui::point(gpui::px(12.0), gpui::px(34.0)),
                size: gpui::size(gpui::px(56.0), gpui::px(78.0)),
            },
        );
        let text = eval_value(&shared, "__korvid.elementBounds(1, 'box')")?
            .as_string()
            .ok_or_else(|| RunnerError::Engine("elementBounds did not return a string".to_owned()))?;
        let bounds: serde_json::Value =
            serde_json::from_str(&text).map_err(|error| RunnerError::Engine(error.to_string()))?;
        assert_eq!(bounds["origin"]["x"], 12.0);
        assert_eq!(bounds["origin"]["y"], 34.0);
        assert_eq!(bounds["size"]["width"], 56.0);
        assert_eq!(bounds["size"]["height"], 78.0);
        assert_eq!(
            eval_value(&shared, "__korvid.elementBounds(1, 'missing') === null")?.as_boolean(),
            Some(true)
        );
        assert_eq!(
            eval_value(&shared, "__korvid.requestMeasure(1) === false")?.as_boolean(),
            Some(true)
        );
        Ok(())
    }

    #[test]
    fn native_notify_ignores_unknown_windows() -> Result<(), RunnerError> {
        let (shared, _entry) = prepared()?;
        {
            let engine_rc = shared.engine();
            let mut engine = engine_rc.borrow_mut();
            engine
                .eval("__korvid.notify(99)")
                .map_err(|error| RunnerError::Engine(describe_js_error(&mut engine, &error)))?;
        }
        assert!(shared.state().borrow().dirty.is_empty());
        Ok(())
    }

    #[test]
    fn prelude_wraps_host_console_methods_with_normal_functions() -> Result<(), RunnerError> {
        let (shared, _entry) = prepared()?;
        let has_bind = eval_value(
            &shared,
            "typeof console.log.bind === 'function' && typeof console.info.bind === 'function' && typeof console.debug.bind === 'function' && typeof console.warn.bind === 'function' && typeof console.error.bind === 'function'",
        )?
        .as_boolean();
        assert_eq!(has_bind, Some(true));
        let called = eval_value(&shared, "console.log.bind(console)('console bind probe'); true")?.as_boolean();
        assert_eq!(called, Some(true));
        Ok(())
    }

    #[test]
    fn web_basics_use_the_host_clock_and_bridge() -> Result<(), RunnerError> {
        let (shared, _entry) = prepared()?;
        let first = eval_value(&shared, "performance.now()")?
            .as_number()
            .ok_or_else(|| RunnerError::Engine("performance.now did not answer a number".to_owned()))?;
        assert!(first.is_finite() && first >= 0.0, "{first}");
        std::thread::sleep(Duration::from_millis(5));
        let second = eval_value(&shared, "performance.now()")?
            .as_number()
            .ok_or_else(|| RunnerError::Engine("performance.now did not answer a number".to_owned()))?;
        assert!(second >= first, "{second} < {first}");
        let decoded = eval_value(&shared, "new TextDecoder().decode(new TextEncoder().encode('ok'))")?;
        assert_eq!(decoded.as_string().as_deref(), Some("ok"));
        let utf16 = eval_value(
            &shared,
            "new TextDecoder('utf-16le').decode(new Uint8Array([0xff, 0xfe, 0x68, 0x00, 0x69, 0x00]))",
        )?;
        assert_eq!(utf16.as_string().as_deref(), Some("hi"));
        let utf16_ignore_bom = eval_value(
            &shared,
            "new TextDecoder('utf-16le', { ignoreBOM: true }).decode(new Uint8Array([0xff, 0xfe, 0x68, 0x00])).length",
        )?;
        assert_eq!(utf16_ignore_bom.as_number(), Some(2.0));
        let utf16_stream = eval_value(
            &shared,
            "(() => { const d = new TextDecoder('utf-16le'); return d.decode(new Uint8Array([0x68]), { stream: true }) + d.decode(new Uint8Array([0x00, 0x69, 0x00]), { stream: true }) + d.decode(); })()",
        )?;
        assert_eq!(utf16_stream.as_string().as_deref(), Some("hi"));
        let navigator = eval_value(
            &shared,
            "navigator.userAgent.startsWith('Korvid/') && typeof navigator.platform === 'string'",
        )?;
        assert_eq!(navigator.as_boolean(), Some(true));
        Ok(())
    }

    #[test]
    fn prelude_is_a_module_with_the_expected_helpers() -> Result<(), RunnerError> {
        let (shared, _entry) = prepared()?;
        let engine_rc = shared.engine();
        let mut engine = engine_rc.borrow_mut();
        let value = engine
            .eval(
                "typeof __korvid_render === 'function' && typeof __korvid_render_item === 'function' && typeof __korvid_dispatch === 'function' && typeof __korvid_flush_effects === 'function' && typeof __korvid_window_gone === 'function'",
            )
            .map_err(|error| RunnerError::Engine(describe_js_error(&mut engine, &error)))?;
        assert_eq!(value.as_boolean(), Some(true));
        Ok(())
    }

    #[test]
    fn prepare_installs_the_bundle_node_env_before_the_prelude() -> Result<(), RunnerError> {
        let development = Bundle::new("src/main.js").add_source("src/main.js", "export default function main() {}");
        assert_eq!(development.node_env(), ts::NodeEnv::Development);
        let (shared, _entry) = Shared::prepare(&development, HostBuilder::new())?;
        assert_eq!(
            eval_value(&shared, "process.env.NODE_ENV")?.as_string().as_deref(),
            Some("development")
        );
        assert_eq!(
            eval_value(
                &shared,
                "Object.getOwnPropertyDescriptor(process.env, 'NODE_ENV').writable"
            )?
            .as_boolean(),
            Some(true)
        );
        assert_eq!(
            eval_value(
                &shared,
                "Object.getOwnPropertyDescriptor(process.env, 'NODE_ENV').enumerable"
            )?
            .as_boolean(),
            Some(true)
        );
        assert_eq!(
            eval_value(
                &shared,
                "Object.getOwnPropertyDescriptor(process.env, 'NODE_ENV').configurable"
            )?
            .as_boolean(),
            Some(true)
        );
        let production = Bundle::new("src/main.js")
            .with_node_env(ts::NodeEnv::Production)
            .add_source("src/main.js", "export default function main() {}");
        let (shared, _entry) = Shared::prepare(&production, HostBuilder::new())?;
        assert_eq!(
            eval_value(&shared, "process.env.NODE_ENV")?.as_string().as_deref(),
            Some("production")
        );
        Ok(())
    }

    #[test]
    fn disk_commonjs_node_env_selects_branch_and_runtime_env() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        write_hot_file(
            root,
            "src/main.cjs",
            "if (process.env.NODE_ENV === \"production\") {\n  module.exports = function main() { globalThis.__korvid_branch = \"production\"; };\n} else {\n  module.exports = function main() { globalThis.__korvid_branch = \"development\"; };\n}\n",
        );
        let mut config = hot_config(root);
        config.entry = "src/main.cjs".to_owned();
        let development = launch_hot(&config)?;
        assert_eq!(eval_string(&development, "process.env.NODE_ENV")?, "development");
        assert_eq!(eval_string(&development, "globalThis.__korvid_branch")?, "development");
        config.node_env = disk::DiskNodeEnv::Production;
        let production = launch_hot(&config)?;
        assert_eq!(eval_string(&production, "process.env.NODE_ENV")?, "production");
        assert_eq!(eval_string(&production, "globalThis.__korvid_branch")?, "production");
        Ok(())
    }

    #[test]
    fn native_window_info_clipboard_and_active_window() -> Result<(), RunnerError> {
        let (shared, _entry) = prepared()?;
        {
            let state_rc = shared.state();
            let mut state = state_rc.borrow_mut();
            state.windows.insert(
                1,
                WindowSlot {
                    handle: None,
                    view: None,
                    info: WindowInfo {
                        title: "One".to_owned(),
                        origin_x: 10.0,
                        origin_y: 20.0,
                        width: 400.0,
                        height: 300.0,
                        viewport_width: 400.0,
                        viewport_height: 300.0,
                        is_active: true,
                    },
                },
            );
        }

        let text = eval_value(&shared, "__korvid.windowInfo(1)")?
            .as_string()
            .ok_or_else(|| RunnerError::Engine("windowInfo did not return a string".to_owned()))?;
        let info: serde_json::Value =
            serde_json::from_str(&text).map_err(|error| RunnerError::Engine(error.to_string()))?;
        assert_eq!(info["title"], "One");
        assert_eq!(info["bounds"]["origin"]["x"], 10.0);
        assert_eq!(info["bounds"]["origin"]["y"], 20.0);
        assert_eq!(info["bounds"]["size"]["width"], 400.0);
        assert_eq!(info["bounds"]["size"]["height"], 300.0);
        assert_eq!(info["viewportSize"]["width"], 400.0);
        assert_eq!(info["viewportSize"]["height"], 300.0);
        assert_eq!(info["isActive"], true);
        assert_eq!(
            eval_value(&shared, "__korvid.windowInfo(99) === null")?.as_boolean(),
            Some(true)
        );
        assert_eq!(eval_value(&shared, "__korvid.activeWindow()")?.as_number(), Some(1.0));

        assert_eq!(
            eval_value(&shared, "__korvid.clipboardRead() === null")?.as_boolean(),
            Some(true)
        );
        assert_eq!(
            eval_value(&shared, "__korvid.clipboardWrite('copied'); __korvid.clipboardRead()")?.as_string(),
            Some("copied".to_owned())
        );
        let message = eval_error(&shared, "__korvid.clipboardWrite(5)");
        assert!(message.contains("expected a string"), "{message}");
        {
            let state_rc = shared.state();
            let state = state_rc.borrow();
            assert_eq!(state.clipboard.as_deref(), Some("copied"));
            assert!(matches!(
                state.actions.last(),
                Some(Action::App(AppAction::ClipboardWrite(text))) if text == "copied"
            ));
        }

        eval_value(&shared, "__korvid.windowAction(1, 'activate', '')")?;
        eval_value(&shared, "__korvid.windowAction(1, 'focus', 'box')")?;
        let message = eval_error(&shared, "__korvid.windowAction(2, 'activate', '')");
        assert!(message.contains("unknown window 2"), "{message}");
        let state_rc = shared.state();
        let state = state_rc.borrow();
        assert!(matches!(
            state.actions.get(state.actions.len() - 2),
            Some(Action::Window {
                window_id: 1,
                action: WindowAction::Activate
            })
        ));
        assert!(matches!(
            state.actions.last(),
            Some(Action::Window { window_id: 1, action: WindowAction::Focus(element) }) if element == "box"
        ));
        drop(state);
        let message = eval_error(&shared, r#"__korvid.windowAction(1, 'scrollListToItem', '{}')"#);
        assert!(message.contains("invalid scrollListToItem payload"), "{message}");
        eval_value(
            &shared,
            r#"__korvid.windowAction(1, 'scrollListToItem', '{"elementId":"rows","index":5,"strategy":"top","offset":1,"strict":true}')"#,
        )?;
        let state_rc = shared.state();
        let state = state_rc.borrow();
        assert!(matches!(
            state.actions.last(),
            Some(Action::Window {
                window_id: 1,
                action: WindowAction::ScrollListToItem(spec)
            }) if *spec
                == ListScrollSpec {
                    element_id: "rows".to_owned(),
                    index: 5,
                    strategy: ListScrollStrategy::Top,
                    offset: 1,
                    strict: true,
                }
        ));
        Ok(())
    }

    fn write_hot_file(root: &std::path::Path, relative: &str, source: &str) {
        let path = root.join(relative.replace('/', std::path::MAIN_SEPARATOR_STR));
        if let Some(parent) = path.parent()
            && let Err(error) = std::fs::create_dir_all(parent)
        {
            panic!("create {}: {error}", parent.display());
        }
        if let Err(error) = std::fs::write(&path, source) {
            panic!("write {}: {error}", path.display());
        }
    }

    fn hot_config(root: &std::path::Path) -> DiskConfig {
        DiskConfig {
            root: root.to_path_buf(),
            name: "hot-demo".to_owned(),
            entry: "src/main.js".to_owned(),
            includes: vec!["src/**".to_owned()],
            fs: None,
            storage: None,
            net: None,
            net_listen: None,
            process: None,
            modules: Default::default(),
            resolved_imports: Default::default(),
            package_roots: Vec::new(),
            node_env: crate::disk::DiskNodeEnv::Development,
            watch: false,
            native_assets: Vec::new(),
        }
    }

    fn launch_hot(config: &DiskConfig) -> Result<Shared, String> {
        let bundle = config.load_bundle(Vec::new()).map_err(|error| error.to_string())?;
        let (shared, entry) = Shared::prepare(&bundle, HostBuilder::new()).map_err(|error| error.to_string())?;
        shared.launch_headless(entry)?;
        Ok(shared)
    }

    fn eval_string(shared: &Shared, source: &str) -> Result<String, String> {
        eval_value(shared, source)
            .map(|value| value.as_string().unwrap_or_default())
            .map_err(|error| error.to_string())
    }

    fn eval_number(shared: &Shared, source: &str) -> Result<Option<f64>, String> {
        eval_value(shared, source)
            .map(|value| value.as_number())
            .map_err(|error| error.to_string())
    }

    const HOT_MAIN: &str = r#"
import { div } from "korvid";
import { label } from "./app.js";

function App() {
  return div().size(300, 200).child("label=" + label);
}

export default function main(app) {
  globalThis.__korvid_hot_register_handler(() => {
    globalThis.__hotApplied = (globalThis.__hotApplied || 0) + 1;
  });
  globalThis.__readLabel = () => label;
  app.openWindow({ title: "Hot", width: 300, height: 200 }, App);
}
"#;

    #[test]
    fn hot_update_replaces_a_boundary_and_runs_the_handler() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        write_hot_file(root, "src/main.js", HOT_MAIN);
        write_hot_file(
            root,
            "src/app.js",
            "globalThis.__korvid_hot_boundary('src/app.js');\n\
             globalThis.__appTop = (globalThis.__appTop || 0) + 1;\n\
             export const label = 'one';",
        );
        let config = hot_config(root);
        let shared = launch_hot(&config)?;
        assert!(shared.render_headless(1)?.contains("label=one"));

        write_hot_file(
            root,
            "src/app.js",
            "globalThis.__korvid_hot_boundary('src/app.js');\n\
             globalThis.__appTop = (globalThis.__appTop || 0) + 1;\n\
             export const label = 'two';",
        );
        match shared.try_hot_update(&["src/app.js".to_owned()], &config) {
            HotAttempt::Applied => {}
            HotAttempt::Fallback(reason) => return Err(format!("unexpected fallback: {reason}")),
            HotAttempt::Error(message) => return Err(format!("unexpected hot error: {message}")),
        }
        assert_eq!(eval_string(&shared, "globalThis.__readLabel()")?, "two");
        assert_eq!(eval_number(&shared, "globalThis.__hotApplied")?, Some(1.0));
        assert_eq!(
            eval_number(&shared, "globalThis.__appTop")?,
            Some(2.0),
            "the changed boundary module re-evaluated"
        );
        assert!(
            shared.state().borrow().dirty.contains(&1),
            "hot apply notified the window"
        );
        assert!(shared.render_headless(1)?.contains("label=two"));
        Ok(())
    }

    const TYPESCRIPT_HOT_MAIN: &str = r#"
import type { App as KorvidApp } from "korvid";
import { div } from "korvid";
import { label } from "./app";
import { suffix } from "./helper";

function App() {
  return div().size(300, 200).child("label=" + label + suffix(""));
}

export default function main(app: KorvidApp): void {
  globalThis.__korvid_hot_register_handler(() => {
    globalThis.__hotApplied = (globalThis.__hotApplied || 0) + 1;
  });
  globalThis.__readLabel = () => label + suffix("");
  app.openWindow({ title: "Hot TS", width: 300, height: 200 }, App);
}
"#;

    const TYPESCRIPT_HOT_APP_ONE: &str = r#"
globalThis.__korvid_hot_boundary("src/app.tsx");
globalThis.__appTop = (globalThis.__appTop || 0) + 1;
export const label: string = "one";

export function Badge({ name }: { readonly name: string }) {
  return <div className="badge">{name}</div>;
}
"#;

    const TYPESCRIPT_HOT_APP_TWO: &str = r#"
globalThis.__korvid_hot_boundary("src/app.tsx");
globalThis.__appTop = (globalThis.__appTop || 0) + 1;
export const label: string = "two";

export function Badge({ name }: { readonly name: string }) {
  return <div className="badge">{name}</div>;
}
"#;

    #[test]
    fn hot_update_transpiles_typescript_and_tsx_modules_under_source_paths() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        write_hot_file(root, "src/main.ts", TYPESCRIPT_HOT_MAIN);
        write_hot_file(
            root,
            "src/helper.ts",
            "export function suffix(value: string): string { return value + '!'; }",
        );
        write_hot_file(root, "src/app.tsx", TYPESCRIPT_HOT_APP_ONE);
        let mut config = hot_config(root);
        config.entry = "src/main.ts".to_owned();
        let shared = launch_hot(&config)?;
        assert!(shared.render_headless(1)?.contains("label=one!"));

        write_hot_file(root, "src/app.tsx", TYPESCRIPT_HOT_APP_TWO);
        match shared.try_hot_update(&["src/app.tsx".to_owned()], &config) {
            HotAttempt::Applied => {}
            HotAttempt::Fallback(reason) => return Err(format!("unexpected fallback: {reason}")),
            HotAttempt::Error(message) => return Err(format!("unexpected hot error: {message}")),
        }
        assert_eq!(eval_string(&shared, "globalThis.__readLabel()")?, "two!");
        assert_eq!(eval_number(&shared, "globalThis.__hotApplied")?, Some(1.0));
        assert_eq!(
            eval_number(&shared, "globalThis.__appTop")?,
            Some(2.0),
            "the changed .tsx boundary module re-evaluated"
        );
        assert!(shared.render_headless(1)?.contains("label=two!"));
        Ok(())
    }

    #[test]
    fn hot_update_propagates_a_helper_to_its_boundary() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        write_hot_file(root, "src/main.js", HOT_MAIN);
        write_hot_file(
            root,
            "src/app.js",
            "globalThis.__korvid_hot_boundary('src/app.js');\n\
             import { label as utilLabel } from './util.js';\n\
             globalThis.__appTop = (globalThis.__appTop || 0) + 1;\n\
             export const label = '[' + utilLabel + ']';",
        );
        write_hot_file(
            root,
            "src/util.js",
            "globalThis.__utilTop = (globalThis.__utilTop || 0) + 1;\nexport const label = 'one';",
        );
        let config = hot_config(root);
        let shared = launch_hot(&config)?;
        assert!(shared.render_headless(1)?.contains("label=[one]"));

        write_hot_file(
            root,
            "src/util.js",
            "globalThis.__utilTop = (globalThis.__utilTop || 0) + 1;\nexport const label = 'two';",
        );
        match shared.try_hot_update(&["src/util.js".to_owned()], &config) {
            HotAttempt::Applied => {}
            HotAttempt::Fallback(reason) => return Err(format!("unexpected fallback: {reason}")),
            HotAttempt::Error(message) => return Err(format!("unexpected hot error: {message}")),
        }
        assert_eq!(eval_string(&shared, "globalThis.__readLabel()")?, "[two]");
        assert_eq!(
            eval_number(&shared, "globalThis.__appTop")?,
            Some(2.0),
            "the importing boundary re-evaluated with the changed helper"
        );
        assert_eq!(
            eval_number(&shared, "globalThis.__utilTop")?,
            Some(2.0),
            "the changed helper re-evaluated"
        );
        assert!(shared.render_headless(1)?.contains("label=[two]"));
        Ok(())
    }

    #[test]
    fn hot_update_errors_keep_the_old_graph_and_fallbacks_reject_unsafe_changes() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        write_hot_file(root, "src/main.js", HOT_MAIN);
        write_hot_file(
            root,
            "src/app.js",
            "globalThis.__korvid_hot_boundary('src/app.js');\nexport const label = 'one';",
        );
        write_hot_file(root, "src/unused.js", "export const unused = 1;");
        write_hot_file(root, "src/data.json", r#"{"n":1}"#);
        let config = hot_config(root);
        let shared = launch_hot(&config)?;
        assert!(shared.render_headless(1)?.contains("label=one"));

        // A syntax error is a hot-eligible failure: old graph live, no reload.
        write_hot_file(
            root,
            "src/app.js",
            "globalThis.__korvid_hot_boundary('src/app.js');\nexport const label = ;",
        );
        match shared.try_hot_update(&["src/app.js".to_owned()], &config) {
            HotAttempt::Error(message) => assert!(message.contains("src/app.js"), "{message}"),
            HotAttempt::Applied => return Err("a syntax error must not apply".to_owned()),
            HotAttempt::Fallback(reason) => return Err(format!("a syntax error must not fall back: {reason}")),
        }
        assert_eq!(eval_string(&shared, "globalThis.__readLabel()")?, "one");
        assert_eq!(eval_number(&shared, "globalThis.__hotApplied")?, None);

        // The next valid change recovers.
        write_hot_file(
            root,
            "src/app.js",
            "globalThis.__korvid_hot_boundary('src/app.js');\nexport const label = 'two';",
        );
        match shared.try_hot_update(&["src/app.js".to_owned()], &config) {
            HotAttempt::Applied => {}
            other => return Err(format!("recovery should apply: {}", hot_attempt_label(&other))),
        }
        assert_eq!(eval_string(&shared, "globalThis.__readLabel()")?, "two");

        // Interface changes, non-JS changes, entry changes and unloaded modules
        // all ask for the realm swap.
        write_hot_file(
            root,
            "src/app.js",
            "globalThis.__korvid_hot_boundary('src/app.js');\nexport const label = 'two';\nexport const extra = 1;",
        );
        match shared.try_hot_update(&["src/app.js".to_owned()], &config) {
            HotAttempt::Fallback(_) => {}
            other => {
                return Err(format!(
                    "interface change must fall back: {}",
                    hot_attempt_label(&other)
                ));
            }
        }
        match shared.try_hot_update(&["src/data.json".to_owned()], &config) {
            HotAttempt::Fallback(_) => {}
            other => return Err(format!("non-JS change must fall back: {}", hot_attempt_label(&other))),
        }
        match shared.try_hot_update(&["src/unused.js".to_owned()], &config) {
            HotAttempt::Fallback(_) => {}
            other => return Err(format!("unloaded module must fall back: {}", hot_attempt_label(&other))),
        }
        match shared.try_hot_update(&["src/main.js".to_owned()], &config) {
            HotAttempt::Fallback(_) => {}
            other => return Err(format!("entry change must fall back: {}", hot_attempt_label(&other))),
        }
        Ok(())
    }

    fn hot_attempt_label(attempt: &HotAttempt) -> &'static str {
        match attempt {
            HotAttempt::Applied => "applied",
            HotAttempt::Fallback(_) => "fallback",
            HotAttempt::Error(_) => "error",
        }
    }

    #[test]
    fn hot_update_falls_back_without_a_handler_and_for_stable_modules() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        write_hot_file(
            root,
            "src/main.js",
            "import { div } from 'korvid';\nexport default function main(app) { app.openWindow({ title: 'Plain', width: 200, height: 100 }, div()); }",
        );
        write_hot_file(root, "src/app.js", "export const label = 'one';");
        let config = hot_config(root);
        let shared = launch_hot(&config)?;
        match shared.try_hot_update(&["src/app.js".to_owned()], &config) {
            HotAttempt::Fallback(_) => {}
            other => return Err(format!("no handler must fall back: {}", hot_attempt_label(&other))),
        }
        drop(shared);

        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        write_hot_file(
            root,
            "src/main.js",
            "import { div } from 'korvid';\nimport { tag } from './vendor.js';\n\
             function App() { return div().size(200, 100).child(tag); }\n\
             export default function main(app) {\n\
               globalThis.__korvid_hot_register_handler(() => {});\n\
               globalThis.__korvid_hot_boundary('src/app.js');\n\
               app.openWindow({ title: 'Vendor', width: 200, height: 100 }, App);\n\
             }",
        );
        write_hot_file(
            root,
            "src/vendor.js",
            "globalThis.__korvid_hot_stable('src/vendor.js');\nexport const tag = 'v1';",
        );
        write_hot_file(root, "src/app.js", "export const label = 'one';");
        let config = hot_config(root);
        let shared = launch_hot(&config)?;
        write_hot_file(
            root,
            "src/vendor.js",
            "globalThis.__korvid_hot_stable('src/vendor.js');\nexport const tag = 'v2';",
        );
        match shared.try_hot_update(&["src/vendor.js".to_owned()], &config) {
            HotAttempt::Fallback(_) => {}
            other => {
                return Err(format!(
                    "stable module change must fall back: {}",
                    hot_attempt_label(&other)
                ));
            }
        }
        drop(shared);

        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        write_hot_file(
            root,
            "src/main.js",
            "import { div } from 'korvid';\nimport { label } from './helper.js';\n\
             function App() { return div().size(200, 100).child(label); }\n\
             export default function main(app) {\n\
               globalThis.__korvid_hot_register_handler(() => {});\n\
               app.openWindow({ title: 'Entry Path', width: 200, height: 100 }, App);\n\
             }",
        );
        write_hot_file(root, "src/helper.js", "export const label = 'one';");
        let config = hot_config(root);
        let shared = launch_hot(&config)?;
        write_hot_file(root, "src/helper.js", "export const label = 'two';");
        match shared.try_hot_update(&["src/helper.js".to_owned()], &config) {
            HotAttempt::Fallback(_) => {}
            other => {
                return Err(format!(
                    "entry propagation must fall back: {}",
                    hot_attempt_label(&other)
                ));
            }
        }
        assert!(
            shared.render_headless(1)?.contains("one"),
            "the fallback decision leaves the old graph live"
        );
        Ok(())
    }
}
