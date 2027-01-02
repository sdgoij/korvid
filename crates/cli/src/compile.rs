//! Build-time compilation of a project's module graph into a Slag realm
//! snapshot (ADR 017). `build` embeds the snapshot; `check` runs this step so a
//! refusal fails before a build writes anything.

use std::collections::{BTreeMap, BTreeSet};

use slag::api::ModuleStatus;
use slag::{Context as JsContext, HostHooks, JsError, JsModule, JsString, JsValue, ModuleSourceKind};
use thiserror::Error;

use crate::module::{self, SourceError};
use crate::packages;
use crate::paths;
use crate::project::{FileKind, Project, ProjectError};

const TEST_MODULE_SOURCE: &str = include_str!("../../korvid/src/test_module.js");
const REACT_MODULE_SOURCE: &str = include_str!("../../korvid/src/react_module.js");
const KIT_MODULE_SOURCE: &str = include_str!("../../korvid/src/kit_module.js");
const DOM_MODULE_SOURCE: &str = include_str!("../../korvid/src/dom_module.js");
const LOADER_MODULE_SOURCES: &[(&str, &str)] =
    &[("korvid/napi-loader", include_str!("../../korvid/src/napi_loader.js"))];
const NODE_MODULE_SOURCES: &[(&str, &str)] = &[
    ("node:assert", include_str!("../../korvid/src/node/assert.js")),
    ("node:async_hooks", include_str!("../../korvid/src/node/async_hooks.js")),
    ("node:buffer", include_str!("../../korvid/src/node/buffer.js")),
    (
        "node:child_process",
        include_str!("../../korvid/src/node/child_process.js"),
    ),
    ("node:crypto", include_str!("../../korvid/src/node/crypto.js")),
    ("node:dgram", include_str!("../../korvid/src/node/dgram.js")),
    (
        "node:diagnostics_channel",
        include_str!("../../korvid/src/node/diagnostics_channel.js"),
    ),
    ("node:dns", include_str!("../../korvid/src/node/dns.js")),
    ("node:events", include_str!("../../korvid/src/node/events.js")),
    ("node:fs", include_str!("../../korvid/src/node/fs.js")),
    ("node:http", include_str!("../../korvid/src/node/http.js")),
    ("node:https", include_str!("../../korvid/src/node/https.js")),
    ("node:module", include_str!("../../korvid/src/node/module.js")),
    ("node:net", include_str!("../../korvid/src/node/net.js")),
    ("node:os", include_str!("../../korvid/src/node/os.js")),
    ("node:fs/promises", include_str!("../../korvid/src/node/fs_promises.js")),
    ("node:path", include_str!("../../korvid/src/node/path.js")),
    ("node:perf_hooks", include_str!("../../korvid/src/node/perf_hooks.js")),
    ("node:process", include_str!("../../korvid/src/node/process.js")),
    ("node:querystring", include_str!("../../korvid/src/node/querystring.js")),
    ("node:readline", include_str!("../../korvid/src/node/readline.js")),
    (
        "node:readline/promises",
        include_str!("../../korvid/src/node/readline_promises.js"),
    ),
    ("node:stream", include_str!("../../korvid/src/node/stream.js")),
    (
        "node:string_decoder",
        include_str!("../../korvid/src/node/string_decoder.js"),
    ),
    ("node:timers", include_str!("../../korvid/src/node/timers.js")),
    ("node:tls", include_str!("../../korvid/src/node/tls.js")),
    ("node:tty", include_str!("../../korvid/src/node/tty.js")),
    ("node:url", include_str!("../../korvid/src/node/url.js")),
    ("node:util", include_str!("../../korvid/src/node/util.js")),
    ("node:v8", include_str!("../../korvid/src/node/v8.js")),
    ("node:vm", include_str!("../../korvid/src/node/vm.js")),
    (
        "node:worker_threads",
        include_str!("../../korvid/src/node/worker_threads.js"),
    ),
    ("node:zlib", include_str!("../../korvid/src/node/zlib.js")),
];
/// First line of every host-module placeholder module; the runtime reads it to
/// check that each bare specifier a compiled app imported is registered by the
/// host plugin (ADR 015).
pub(crate) const HOST_MODULE_MARKER: &str = "// korvid host module placeholder: ";

/// The bridge names the prelude calls, with the public API each stands for so
/// a host call during module evaluation names what the author wrote.
const BRIDGE_STUB_SOURCE: &str = r#"(() => {
  const labels = {
    asyncContextCurrent: "async context",
    asyncContextSet: "async context",
    openWindow: "app.openWindow",
    notify: "window updates",
    stopPropagation: "Event.stopPropagation",
    requestFrame: "requestAnimationFrame",
    windowAction: "Window actions",
    appAction: "app actions",
    windowInfo: "Window info",
    elementBounds: "window.elementBounds",
    requestMeasure: "window.measure",
    clipboardRead: "clipboard.readText",
    clipboardWrite: "clipboard.writeText",
    activeWindow: "app.activeWindow",
    monotonicNow: "performance.now",
    processArgv: "process.argv",
    processCwd: "process.cwd",
    processChdir: "process.chdir",
    osSystemInfo: "node:os",
    osHomedir: "node:os",
    osTmpdir: "node:os",
    osUserInfo: "node:os",
    osConstants: "node:os",
    ttyIsatty: "node:tty",
    dnsLookup: "node:dns",
    dnsGetServers: "node:dns",
    processPlatform: "process.platform",
    processArch: "process.arch",
    processVersion: "process.versions",
    processNapiVersion: "process.versions.napi",
    napiLoad: "native addon loading",
    napiLoadAddon: "native addon loading",
    napiLoadPackage: "native addon loading",
    processPid: "process.pid",
    assetList: "assets.list",
    assetHas: "assets.has",
    assetReadBase64: "assets.read",
    assetReadText: "assets.readText",
    storageGet: "Web Storage",
    storageSet: "Web Storage",
    storageRemove: "Web Storage",
    storageClear: "Web Storage",
    storageKeys: "Web Storage",
    fetchStart: "fetch",
    fetchAbort: "fetch",
    utf8IsValid: "builtin:utf8-validate adapter",
    zlibSync: "zlib",
    zlibCreate: "zlib",
    zlibProcess: "zlib",
    zlibReset: "zlib",
    zlibClose: "zlib",
    cryptoRandomBytes: "crypto randomness",
    cryptoHash: "crypto hashing",
    tlsSystemRoots: "tls system certificate store",
    netConnect: "node:net sockets",
    netListen: "node:net server",
    netServerClose: "node:net server",
    netWrite: "node:net sockets",
    netEnd: "node:net sockets",
    netDestroy: "node:net sockets",
    pollSocketEvents: "node:net sockets",
    fsWriteFile: "node:fs",
    fsMkdir: "node:fs",
    fsRemove: "node:fs",
    fsRename: "node:fs",
    fsCopyFile: "node:fs",
    fsRealpath: "node:fs",
    fsStat: "node:fs",
    fsChmod: "node:fs",
    fsSymlink: "node:fs",
    fsReadlink: "node:fs",
    fsLink: "node:fs",
    fsOpen: "node:fs",
    fsReadFd: "node:fs",
    fsWriteFd: "node:fs",
    fsCloseFd: "node:fs",
    fsStatFd: "node:fs",
    fsFtruncate: "node:fs",
    v8HeapStatistics: "node:v8",
    fsWatchStart: "node:fs",
    fsWatchClose: "node:fs",
    dgramCreate: "node:dgram",
    dgramBind: "node:dgram",
    dgramConnect: "node:dgram",
    dgramSend: "node:dgram",
    dgramClose: "node:dgram",
    workerSpawn: "node:worker_threads",
    workerTerminate: "node:worker_threads",
    workerRef: "node:worker_threads",
    portCreate: "MessageChannel",
    portPost: "MessagePort",
    portClose: "MessagePort",
    portRef: "MessagePort",
    processSpawn: "node:child_process",
    processSpawnSync: "node:child_process",
    processWrite: "node:child_process",
    processEnd: "node:child_process",
    processKill: "node:child_process",
    processRef: "node:child_process",
    pollProcessEvents: "node:child_process",
    processSend: "child_process IPC",
    processDisconnect: "child_process IPC",
    processFork: "node:child_process",
    processExecPath: "process.execPath",
    processPpid: "process.ppid",
    processStdout: "process.stdout",
    processStderr: "process.stderr",
    processStdinStart: "process.stdin",
    processSignalSubscribe: "process signal listeners",
    processSignalUnsubscribe: "process signal listeners",
    processExit: "process.exit",
    processKillPid: "process.kill",
    ipcSend: "process.send",
    ipcDisconnect: "process.disconnect",
    ipcConnected: "process.connected",
    ipcRef: "process.channel",
    domDocument: "the DOM layer (korvid/dom)",
    domCreateElement: "the DOM layer (korvid/dom)",
    domCreateElementNS: "the DOM layer (korvid/dom)",
    domCreateDocumentFragment: "the DOM layer (korvid/dom)",
    domCreateText: "the DOM layer (korvid/dom)",
    domCreateComment: "the DOM layer (korvid/dom)",
    domAppendChild: "the DOM layer (korvid/dom)",
    domInsertBefore: "the DOM layer (korvid/dom)",
    domRemoveChild: "the DOM layer (korvid/dom)",
    domReplaceChild: "the DOM layer (korvid/dom)",
    domRemove: "the DOM layer (korvid/dom)",
    domSetAttribute: "the DOM layer (korvid/dom)",
    domRemoveAttribute: "the DOM layer (korvid/dom)",
    domGetAttribute: "the DOM layer (korvid/dom)",
    domAttributeNames: "the DOM layer (korvid/dom)",
    domSetTextData: "the DOM layer (korvid/dom)",
    domGetTextContent: "the DOM layer (korvid/dom)",
    domSetTextContent: "the DOM layer (korvid/dom)",
    domParent: "the DOM layer (korvid/dom)",
    domChildren: "the DOM layer (korvid/dom)",
    domChildNodes: "the DOM layer (korvid/dom)",
    domKind: "the DOM layer (korvid/dom)",
    domIsConnected: "the DOM layer (korvid/dom)",
    domFindById: "the DOM layer (korvid/dom)",
    domFindByIdIn: "the DOM layer (korvid/dom)",
    domHasFocus: "the DOM layer (korvid/dom)",
    domQuerySelector: "the DOM layer (korvid/dom)",
    domQuerySelectorAll: "the DOM layer (korvid/dom)",
    domMatches: "the DOM layer (korvid/dom)",
    domElementsByTag: "the DOM layer (korvid/dom)",
    domSetViewport: "the DOM layer (korvid/dom)",
    domViewport: "the DOM layer (korvid/dom)",
    domMediaQueryWatch: "the DOM layer (korvid/dom)",
    domFlushLayout: "the DOM layer (korvid/dom)",
    domBounds: "the DOM layer (korvid/dom)",
    domComputedStyle: "the DOM layer (korvid/dom)",
    domLayoutPasses: "the DOM layer (korvid/dom)",
    domPaintList: "the DOM layer (korvid/dom)",
  };
  const stub = {};
  for (const name of Object.keys(labels)) {
    stub[name] = () => {
      const error = new Error(
        "korvid: " + labels[name] + " is not available while modules evaluate at build time; move host calls into a component, effect or event handler",
      );
      error.korvidBuildTime = true;
      throw error;
    };
  }
  globalThis.__korvid = stub;
})();"#;

/// The host-callback globals `Context::new` installs. A compiled realm must be
/// free of host callbacks for the snapshot write to succeed, and module
/// top-level code is host-free by contract (ADR 017).
const STRIP_HOST_GLOBALS: &str = "delete globalThis.console; delete globalThis.setTimeout; delete globalThis.setInterval; delete globalThis.clearTimeout; delete globalThis.clearInterval;";

/// Install `process.env.NODE_ENV` before the prelude runs so library module
/// evaluation observable at build time (and preserved in the snapshot) sees the
/// selected mode; the prelude's `installProcessBasics` keeps an existing `env`.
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

/// Plain-JS console/timer stubs for module evaluation. Development libraries
/// (React's development build reads `console.createTask` while it initializes,
/// and the development scheduler captures `setTimeout`) probe host globals even
/// when they never call them at top level. Calling a stub during evaluation fails
/// as a named build-time host call; a stub captured into a module environment is
/// restored as a function that delegates to the running realm's real global.
/// The stubs (and the flag that arms them) are removed before the snapshot write.
const BUILD_HOST_STUBS: &str = r#"(() => {
  globalThis.__korvid_build_stubs_active = true;
  globalThis.console = {
    log: function () {
      if (globalThis.__korvid_build_stubs_active) {
        const error = new Error("korvid: console.log is not available while modules evaluate at build time; move logging into main, a component, effect or handler");
        error.korvidBuildTime = true;
        throw error;
      }
      return globalThis.console.log(...arguments);
    },
    info: function () {
      if (globalThis.__korvid_build_stubs_active) {
        const error = new Error("korvid: console.info is not available while modules evaluate at build time; move logging into main, a component, effect or handler");
        error.korvidBuildTime = true;
        throw error;
      }
      return globalThis.console.info(...arguments);
    },
    debug: function () {
      if (globalThis.__korvid_build_stubs_active) {
        const error = new Error("korvid: console.debug is not available while modules evaluate at build time; move logging into main, a component, effect or handler");
        error.korvidBuildTime = true;
        throw error;
      }
      return globalThis.console.debug(...arguments);
    },
    warn: function () {
      if (globalThis.__korvid_build_stubs_active) {
        const error = new Error("korvid: console.warn is not available while modules evaluate at build time; move logging into main, a component, effect or handler");
        error.korvidBuildTime = true;
        throw error;
      }
      return globalThis.console.warn(...arguments);
    },
    error: function () {
      if (globalThis.__korvid_build_stubs_active) {
        const error = new Error("korvid: console.error is not available while modules evaluate at build time; move logging into main, a component, effect or handler");
        error.korvidBuildTime = true;
        throw error;
      }
      return globalThis.console.error(...arguments);
    },
  };
  globalThis.setTimeout = function () {
    if (globalThis.__korvid_build_stubs_active) {
      const error = new Error("korvid: setTimeout is not available while modules evaluate at build time; move timers into main, a component, effect or handler");
      error.korvidBuildTime = true;
      throw error;
    }
    return globalThis.setTimeout(...arguments);
  };
  globalThis.clearTimeout = function () {
    if (globalThis.__korvid_build_stubs_active) {
      const error = new Error("korvid: clearTimeout is not available while modules evaluate at build time; move timers into main, a component, effect or handler");
      error.korvidBuildTime = true;
      throw error;
    }
    return globalThis.clearTimeout(...arguments);
  };
  globalThis.setInterval = function () {
    if (globalThis.__korvid_build_stubs_active) {
      const error = new Error("korvid: setInterval is not available while modules evaluate at build time; move timers into main, a component, effect or handler");
      error.korvidBuildTime = true;
      throw error;
    }
    return globalThis.setInterval(...arguments);
  };
  globalThis.clearInterval = function () {
    if (globalThis.__korvid_build_stubs_active) {
      const error = new Error("korvid: clearInterval is not available while modules evaluate at build time; move timers into main, a component, effect or handler");
      error.korvidBuildTime = true;
      throw error;
    }
    return globalThis.clearInterval(...arguments);
  };
})();"#;

#[derive(Debug, Error)]
pub enum CompileError {
    #[error(transparent)]
    Project(#[from] ProjectError),
    #[error("cannot create the Slag context for compiling: {0}")]
    Context(String),
    #[error("compiling `{path}`: {message}")]
    Module { path: String, message: String },
    #[error("in `{importer}`: {message}")]
    Import { importer: String, message: String },
    #[error("evaluating `{path}`: {message}")]
    Evaluation { path: String, message: String },
    #[error("cannot compile the project into a snapshot: {0}")]
    Snapshot(String),
}

#[derive(Debug)]
struct CompileResolver {
    modules: BTreeMap<String, String>,
    files: BTreeSet<String>,
    resolved_imports: korvid::ResolvedImports,
}

impl HostHooks for CompileResolver {
    fn resolve_imported_specifier(&self, specifier: &JsString, referrer: Option<&JsString>) -> Option<JsString> {
        let specifier = specifier.to_string_lossy();
        if specifier == "korvid"
            || specifier == "korvid/react"
            || specifier == "korvid/kit"
            || specifier == "korvid/dom"
            || specifier == "korvid/test"
            || korvid::adapters::is_adapter_module(&specifier)
            || korvid::adapters::is_loader_module(&specifier)
            || paths::is_node_builtin(&specifier)
        {
            return Some(JsString::from_utf8(&specifier));
        }
        if let Some(target) = self.modules.get(&specifier) {
            return Some(JsString::from_utf8(target));
        }
        let referrer = referrer.map(JsString::to_string_lossy);
        if !(specifier.starts_with("./") || specifier.starts_with("../"))
            && let Some(target) = self.resolved_imports.resolve(referrer.as_deref(), &specifier)
        {
            return Some(JsString::from_utf8(target));
        }
        let referrer = referrer?;
        let resolved = paths::resolve_existing(&specifier, &referrer, |candidate| self.files.contains(candidate))?;
        Some(JsString::from_utf8(&resolved))
    }
}

/// Compile a project into a Slag realm snapshot blob (ADR 017). A host plugin
/// project may import bare host-module specifiers; the plugin is the authority
/// for which ones exist (ADR 015), so build-time placeholders are generated for
/// every bare specifier the graph requests.
pub fn compile_project(project: &Project) -> Result<Vec<u8>, CompileError> {
    let has_plugin = project.plugin()?.is_some();
    let aliases = project.manifest.module_aliases(false);
    let mut files: BTreeSet<String> = project.files.iter().map(|file| file.path.clone()).collect();
    let addon_paths: Vec<String> = project
        .native_assets
        .iter()
        .filter(|native| native.asset.kind == korvid::NativeAssetKind::NodeAddon)
        .map(|native| native.asset.path.clone())
        .collect();
    files.extend(addon_paths.iter().cloned());
    let mut context = JsContext::new().map_err(|error| CompileError::Context(error.message.clone()))?;
    context.set_host_hooks(Box::new(CompileResolver {
        modules: aliases.clone(),
        files: files.clone(),
        resolved_imports: project.resolved_imports.clone(),
    }));
    context
        .eval(STRIP_HOST_GLOBALS)
        .map_err(|error| CompileError::Context(describe_js_error(&mut context, &error, None, None)))?;
    context
        .eval(BRIDGE_STUB_SOURCE)
        .map_err(|error| CompileError::Context(describe_js_error(&mut context, &error, None, None)))?;
    context
        .eval(BUILD_HOST_STUBS)
        .map_err(|error| CompileError::Context(describe_js_error(&mut context, &error, None, None)))?;
    let all_native_assets: Vec<korvid::NativeAsset> = project
        .native_assets
        .iter()
        .map(|native| native.asset.clone())
        .collect();
    let mut addon_directories = BTreeSet::new();
    for asset in &all_native_assets {
        if asset.kind == korvid::NativeAssetKind::NodeAddon
            && let Some(root) = asset.package_root()
        {
            addon_directories.insert(root.trim_end_matches('/').to_owned());
        }
    }
    let mut build_addons = BTreeMap::new();
    for directory in addon_directories {
        let selected =
            korvid::select_addon_for_directory(&all_native_assets, &directory).map_err(CompileError::Context)?;
        build_addons.insert(directory, selected.path);
    }
    let mut addon_packages = BTreeSet::new();
    for asset in &all_native_assets {
        if asset.kind == korvid::NativeAssetKind::NodeAddon
            && let Some((name, _version)) = asset.package.rsplit_once('@')
        {
            addon_packages.insert(name.to_owned());
        }
    }
    for package in addon_packages {
        let selected = korvid::select_addon_for_package(&all_native_assets, &package).map_err(CompileError::Context)?;
        build_addons.insert(format!("package:{package}"), selected.path);
    }
    let build_addon_map = serde_json::to_string(&build_addons)
        .map_err(|error| CompileError::Context(format!("cannot encode native addon map: {error}")))?;
    context
        .eval(&format!("globalThis.__korvid_build_addons = {build_addon_map};"))
        .map_err(|error| CompileError::Context(describe_js_error(&mut context, &error, None, None)))?;
    let node_env = node_env_source(project.node_env);
    context
        .eval(&node_env)
        .map_err(|error| CompileError::Context(describe_js_error(&mut context, &error, None, None)))?;

    // Register the built-in node modules before the prelude is compiled: the
    // prelude imports node:http/node:https for the WebSocket client, and
    // compiled snapshots restore whatever its module graph loaded.
    for (specifier, source) in NODE_MODULE_SOURCES {
        context.add_module_source(specifier, source.as_bytes(), ModuleSourceKind::Js);
    }
    let prelude_source = korvid::prelude_source();
    let prelude = context
        .compile_module("korvid", Some("korvid"), prelude_source)
        .map_err(|error| CompileError::Module {
            path: "korvid".to_owned(),
            message: describe_js_error(&mut context, &error, Some(prelude_source), None),
        })?;
    context
        .register_module("korvid", &prelude)
        .map_err(|error| CompileError::Module {
            path: "korvid".to_owned(),
            message: describe_js_error(&mut context, &error, Some(prelude_source), None),
        })?;
    context
        .instantiate_module(&prelude)
        .map_err(|error| CompileError::Module {
            path: "korvid".to_owned(),
            message: describe_js_error(&mut context, &error, Some(prelude_source), None),
        })?;
    evaluate_module(&mut context, &prelude, "korvid")?;
    context.add_module_source("korvid/test", TEST_MODULE_SOURCE.as_bytes(), ModuleSourceKind::Js);
    context.add_module_source("korvid/react", REACT_MODULE_SOURCE.as_bytes(), ModuleSourceKind::Js);
    context.add_module_source("korvid/kit", KIT_MODULE_SOURCE.as_bytes(), ModuleSourceKind::Js);
    context.add_module_source("korvid/dom", DOM_MODULE_SOURCE.as_bytes(), ModuleSourceKind::Js);
    for (specifier, source) in korvid::adapters::ADAPTER_MODULE_SOURCES {
        context.add_module_source(specifier, source.as_bytes(), ModuleSourceKind::Js);
    }
    for (specifier, source) in LOADER_MODULE_SOURCES {
        context.add_module_source(specifier, source.as_bytes(), ModuleSourceKind::Js);
    }
    for (specifier, source) in korvid::adapters::bindings_shim_sources(&project.resolved_imports) {
        context.add_module_source(&specifier, source.as_bytes(), ModuleSourceKind::Js);
    }

    for path in &addon_paths {
        let source = addon_module_source(path);
        context.add_module_source(path, source.as_bytes(), ModuleSourceKind::Js);
    }

    let mut modules: Vec<JsModule> = Vec::new();
    let mut requested_host: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for file in &project.files {
        match file.kind {
            FileKind::Js => {
                let loaded = match module::load(
                    &file.path,
                    &file.bytes,
                    project.file_is_common_js(&file.path),
                    project.node_env,
                    &|specifier| module::resolves(project, &file.path, specifier),
                ) {
                    Ok(loaded) => loaded,
                    Err(SourceError::Utf8(message)) => {
                        return Err(CompileError::Module {
                            path: file.path.clone(),
                            message: format!("not valid UTF-8: {message}"),
                        });
                    }
                    Err(SourceError::Ts(error)) => {
                        return Err(CompileError::Module {
                            path: file.path.clone(),
                            message: format!("{}:{}: {}", error.line, error.column, error.message),
                        });
                    }
                };
                let source = loaded.code.as_ref();
                let map = loaded.map.as_ref();
                context.set_jsx_config(crate::project::jsx_config_for_path(&file.path));
                let module = context
                    .compile_module(&file.path, Some(&file.path), source)
                    .map_err(|error| CompileError::Module {
                        path: file.path.clone(),
                        message: describe_js_error(&mut context, &error, Some(source), map),
                    });
                context.set_jsx_config(None);
                let module = module?;
                context
                    .register_module(&file.path, &module)
                    .map_err(|error| CompileError::Module {
                        path: file.path.clone(),
                        message: describe_js_error(&mut context, &error, Some(source), map),
                    })?;
                for index in 0..module.request_count() {
                    let Some(specifier) = module.request_specifier(index) else {
                        continue;
                    };
                    let specifier = specifier.to_string_lossy();
                    if specifier == "korvid"
                        || specifier == "korvid/react"
                        || specifier == "korvid/kit"
                        || specifier == "korvid/dom"
                        || specifier == "korvid/test"
                        || korvid::adapters::is_adapter_module(&specifier)
                        || korvid::adapters::is_loader_module(&specifier)
                        || paths::is_node_builtin(&specifier)
                        || specifier.starts_with("./")
                        || specifier.starts_with("../")
                        || aliases.contains_key(&specifier)
                    {
                        continue;
                    }
                    if let Some(target) = project.resolved_imports.resolve(Some(&file.path), &specifier) {
                        if !paths::is_builtin_specifier(target) && !files.contains(target) {
                            return Err(CompileError::Import {
                                importer: file.path.clone(),
                                message: format!(
                                    "package import `{specifier}` resolves to `{target}`, which is not in the project"
                                ),
                            });
                        }
                        continue;
                    }
                    if file.path.starts_with(packages::VIRTUAL_ROOT) {
                        return Err(CompileError::Import {
                            importer: file.path.clone(),
                            message: format!(
                                "package file `{}` imports unresolved bare specifier `{specifier}` (packages cannot fall back to host modules)",
                                file.path
                            ),
                        });
                    }
                    if !has_plugin {
                        return Err(CompileError::Import {
                            importer: file.path.clone(),
                            message: format!(
                                "bare import `{specifier}` is not allowed; bundle it into src/ or import \"korvid\""
                            ),
                        });
                    }
                    let requested = module.requested_exports(&specifier);
                    if requested.whole_module {
                        return Err(CompileError::Import {
                            importer: file.path.clone(),
                            message: format!(
                                "host module `{specifier}` is imported or re-exported with a namespace or star form, which a compiled build cannot carry"
                            ),
                        });
                    }
                    let exports = requested_host.entry(specifier.clone()).or_default();
                    for name in requested.names {
                        if !is_valid_identifier(&name) {
                            return Err(CompileError::Import {
                                importer: file.path.clone(),
                                message: format!(
                                    "host module `{specifier}` export `{name}` is not a valid JavaScript identifier"
                                ),
                            });
                        }
                        exports.insert(name);
                    }
                }
                modules.push(module);
            }
            FileKind::Json | FileKind::Text | FileKind::Bytes => {
                context.add_module_source(&file.path, &file.bytes, module_source_kind(file.kind));
            }
        }
    }

    for (specifier, names) in &requested_host {
        let literal = serde_json::to_string(specifier)
            .map_err(|error| CompileError::Snapshot(format!("cannot encode host module specifier: {error}")))?;
        let mut source = format!("{HOST_MODULE_MARKER}{specifier}\n");
        for name in names {
            let export = if name == "default" {
                "default function".to_owned()
            } else {
                format!("function {name}")
            };
            source.push_str(&format!(
                "export {export}(...args) {{\n  const ns = globalThis.__korvid_host_modules[{literal}];\n  if (!ns) {{ throw new Error(\"korvid: host module \" + {literal} + \" is not registered by the host plugin\"); }}\n  return ns.{name}(...args);\n}}\n"
            ));
        }
        if names.is_empty() {
            source.push_str("export {};\n");
        }
        context.add_module_source(specifier, source.as_bytes(), ModuleSourceKind::Js);
    }

    let entry_index = modules
        .iter()
        .position(|module| module.name().as_deref() == Some(project.entry()))
        .ok_or_else(|| CompileError::Module {
            path: project.entry().to_owned(),
            message: "the entry module is not in the project".to_owned(),
        })?;
    let entry = &modules[entry_index];
    context
        .instantiate_module(entry)
        .map_err(|error| CompileError::Module {
            path: project.entry().to_owned(),
            message: describe_js_error(&mut context, &error, None, None),
        })?;
    evaluate_module(&mut context, entry, project.entry())?;

    context
        .eval(
            "delete globalThis.__korvid; delete globalThis.console; delete globalThis.__korvid_build_stubs_active; delete globalThis.setTimeout; delete globalThis.clearTimeout; delete globalThis.setInterval; delete globalThis.clearInterval;",
        )
        .map_err(|error| CompileError::Snapshot(describe_js_error(&mut context, &error, None, None)))?;
    let loaded = context.loaded_modules().map_err(CompileError::Snapshot)?;
    context
        .write_snapshot_with_modules(&loaded)
        .map_err(CompileError::Snapshot)
}

fn addon_module_source(path: &str) -> String {
    let literal = serde_json::to_string(path).unwrap_or_else(|_| "\"\"".to_owned());
    format!(
        "const __korvid_addon_path = {literal};\nlet __korvid_addon;\nif (globalThis.__korvid_build_stubs_active === true) {{\n  __korvid_addon = {{}};\n  const __korvid_addon_holders = (globalThis.__korvid_addon_holders ??= Object.create(null));\n  __korvid_addon_holders[__korvid_addon_path] = __korvid_addon;\n}} else {{\n  __korvid_addon = globalThis.__korvid.napiLoad(__korvid_addon_path);\n}}\nexport default __korvid_addon;\n"
    )
}

fn evaluate_module(context: &mut JsContext, module: &JsModule, path: &str) -> Result<(), CompileError> {
    if let Err(error) = context.evaluate_module(module) {
        return Err(CompileError::Evaluation {
            path: path.to_owned(),
            message: describe_js_error(context, &error, None, None),
        });
    }
    match module.status() {
        ModuleStatus::Evaluated => Ok(()),
        ModuleStatus::Errored => {
            let message = match module.exception() {
                Some(value) => context.describe_thrown(&JsValue::from(value)),
                None => "module evaluation failed".to_owned(),
            };
            Err(CompileError::Evaluation {
                path: path.to_owned(),
                message,
            })
        }
        status => Err(CompileError::Evaluation {
            path: path.to_owned(),
            message: format!("module did not finish evaluating ({status:?})"),
        }),
    }
}

fn module_source_kind(kind: FileKind) -> ModuleSourceKind {
    match kind {
        FileKind::Js => ModuleSourceKind::Js,
        FileKind::Json => ModuleSourceKind::Json,
        FileKind::Text => ModuleSourceKind::Text,
        FileKind::Bytes => ModuleSourceKind::Bytes,
    }
}

fn describe_js_error(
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
        let position = module::map_position(source, span.start, map);
        return format!("{}:{}: {}", position.line, position.column, error.message);
    }
    error.message.clone()
}

fn is_valid_identifier(name: &str) -> bool {
    let mut characters = name.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_' || first == '$') {
        return false;
    }
    characters.all(|character| character.is_ascii_alphanumeric() || character == '_' || character == '$')
}
