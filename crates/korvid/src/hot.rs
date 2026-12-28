//! Development hot-update planning (ADR 022): decide which loaded modules a
//! batch of changed files must re-evaluate, propagating through static importers
//! until every path reaches a refresh boundary. Anything that cannot reach a
//! boundary safely returns `Err(reason)` and the caller falls back to ADR 019's
//! realm swap.

use std::collections::{HashMap, HashSet, VecDeque};

use slag::Context;

/// The modules a hot-eligible change batch must replace. The set includes the
/// changed modules, the non-boundary modules on the paths upward to refresh
/// boundaries, and those boundary modules themselves.
pub(crate) struct HotPlan {
    pub(crate) modules: Vec<String>,
}

/// Plan a hot update for `changed` project-relative module ids. `boundaries`
/// are the refresh boundary module ids registered by the app's preamble;
/// `stable` modules (the vendor runtime) are never hot-replaced.
pub(crate) fn plan_hot_update(
    engine: &mut Context,
    entry: &str,
    changed: &[String],
    boundaries: &HashSet<String>,
    stable: &HashSet<String>,
) -> Result<HotPlan, String> {
    if changed.is_empty() {
        return Err("no changed files".to_owned());
    }
    let mut seen: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<String> = VecDeque::new();
    for module in changed {
        if module.is_empty() {
            return Err("the project directory changed".to_owned());
        }
        if module == entry {
            return Err("the entry module changed".to_owned());
        }
        if stable.contains(module) {
            return Err(format!("stable module `{module}` changed"));
        }
        ensure_loaded(engine, module)?;
        if seen.insert(module.clone()) {
            queue.push_back(module.clone());
        }
    }

    let mut processed: Vec<String> = Vec::new();
    let mut importers_by_module: HashMap<String, Vec<String>> = HashMap::new();
    while let Some(module) = queue.pop_front() {
        if !processed.contains(&module) {
            processed.push(module.clone());
        }
        if stable.contains(&module) {
            return Err(format!("stable module `{module}` is on the propagation path"));
        }
        if boundaries.contains(&module) {
            continue;
        }
        let importers = engine
            .module_importers(&module)
            .map_err(|error| format!("module `{module}` is not loaded: {}", error.message))?;
        if importers.is_empty() {
            return Err(format!("propagation from `{module}` reaches a non-boundary root"));
        }
        for importer in &importers {
            if importer == entry {
                return Err(format!("propagation from `{module}` reaches the entry module"));
            }
            if stable.contains(importer) {
                return Err(format!(
                    "propagation from `{module}` reaches stable module `{importer}`"
                ));
            }
            if seen.insert(importer.clone()) {
                queue.push_back(importer.clone());
            }
        }
        importers_by_module.insert(module, importers);
    }

    // Every path upward from a non-boundary module must eventually reach a
    // refresh boundary; a cycle of non-boundary modules with no boundary exit
    // would leave imported code without a component re-registration.
    let mut reaches_boundary: HashSet<String> = processed
        .iter()
        .filter(|module| boundaries.contains(*module))
        .cloned()
        .collect();
    loop {
        let mut changed_set = false;
        for (module, importers) in &importers_by_module {
            if reaches_boundary.contains(module) {
                continue;
            }
            if importers.iter().any(|importer| reaches_boundary.contains(importer)) {
                reaches_boundary.insert(module.clone());
                changed_set = true;
            }
        }
        if !changed_set {
            break;
        }
    }
    for module in &processed {
        if !boundaries.contains(module) && !reaches_boundary.contains(module) {
            return Err(format!("propagation from `{module}` never reaches a refresh boundary"));
        }
    }

    processed.sort();
    processed.dedup();
    Ok(HotPlan { modules: processed })
}

fn ensure_loaded(engine: &mut Context, module: &str) -> Result<(), String> {
    engine
        .module_dependencies(module)
        .map(|_| ())
        .map_err(|error| format!("module `{module}` is not loaded: {}", error.message))
}
