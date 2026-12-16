//! Hierarchy-aware VCD scope-to-`Design` matcher: finds the VCD scope that stands
//! for the design top (testbench wrappers included), then matches the ports and
//! nets of the drilled-down module by name, escaped flattened names included.

use std::borrow::Cow;
use std::collections::HashMap;

use foldhash::{HashMap as FastMap, HashSet as FastSet};
use smol_str::SmolStr;

use sililand_core::ir::{Design, DesignRef, HierarchyPath, ModuleId};

use super::{MatchedSignal, ScopeId, SignalSeriesId, VcdData, VcdDesignLink, VcdSignal};

/// Instance names testbenches commonly give the design under test.
const DUT_NAMES: [&str; 4] = ["dut", "uut", "u_dut", "top"];

/// Matches `vcd` signals to ports and nets of the module reached by `path`
/// starting from `root_top`.
pub fn match_module(
    vcd: &VcdData,
    design: &Design,
    root_top: ModuleId,
    path: &HierarchyPath,
) -> VcdDesignLink {
    let root_scope = best_root_scope(vcd, design, root_top);
    match_module_with_root(vcd, design, root_top, path, root_scope)
}

/// [`match_module`] under a `root_scope` already found for `root_top` (the
/// `root_scope` of an earlier link to it), so matching many modules of one
/// top ranks the VCD scopes once.
pub fn match_module_with_root(
    vcd: &VcdData,
    design: &Design,
    root_top: ModuleId,
    path: &HierarchyPath,
    root_scope: Vec<SmolStr>,
) -> VcdDesignLink {
    let mut mod_id = root_top;
    let mut inst_names = Vec::with_capacity(path.0.len());
    for &inst_id in &path.0 {
        let inst = design.module(mod_id).instance(inst_id);
        inst_names.push(inst.name.clone());
        mod_id = inst.module_id;
    }
    let mut target_scope = root_scope.clone();
    target_scope.extend(inst_names);
    let module = design.module(mod_id);
    // Only a port or net named with `/` can match a signal below the target scope.
    let flattened = (module.ports.iter().map(|p| &p.name))
        .chain(module.nets.iter().map(|n| &n.name))
        .any(|name| name.contains('/'));

    // Signals directly in the target scope win over ones below it, which are
    // keyed by their relative path (`u_rf/regs[0][0]`) as flattened netlists name them.
    let mut direct: FastMap<Cow<str>, SignalSeriesId> = FastMap::default();
    let mut relative: FastMap<String, SignalSeriesId> = FastMap::default();
    // The path below the target of each scope under it.
    let mut below: FastMap<ScopeId, Option<String>> = FastMap::default();
    let target = vcd.find_scope(&target_scope);
    for sig in vcd.signals().iter().filter(|_| target.is_some()) {
        if Some(sig.scope()) == target {
            direct.entry(norm_signal_name(sig)).or_insert(sig.series);
        } else if flattened
            && let Some(path) =
                (below.entry(sig.scope())).or_insert_with(|| path_below(vcd, sig.scope(), target))
        {
            let key = format!("{path}/{}", norm_signal_name(sig));
            relative.entry(key).or_insert(sig.series);
        }
    }
    let lookup = |name: &str| direct.get(name).or_else(|| relative.get(name)).copied();

    let mut matched = Vec::new();
    let mut port_nets = FastSet::default();
    for port in &module.ports {
        let Some(series) = lookup(&port.name) else {
            continue;
        };
        let net = port.net_id.or_else(|| module.find_net(&port.name));
        port_nets.extend(net);
        matched.push(MatchedSignal {
            design_ref: DesignRef::Port(mod_id, port.id),
            net_ref: net.map(|n| DesignRef::Net(mod_id, n)),
            display_name: port.name.clone(),
            series,
        });
    }
    for net in &module.nets {
        if port_nets.contains(&net.id) {
            continue;
        }
        if let Some(series) = lookup(&net.name) {
            matched.push(MatchedSignal {
                design_ref: DesignRef::Net(mod_id, net.id),
                net_ref: None,
                display_name: net.name.clone(),
                series,
            });
        }
    }

    let mut link = VcdDesignLink {
        matched,
        root_scope,
        target_scope,
        by_ref: HashMap::new(),
    };
    link.rebuild_index();
    link
}

/// The names from below `target` down to `scope`, `/`-joined, when `scope`
/// is under `target`.
fn path_below(vcd: &VcdData, mut scope: ScopeId, target: Option<ScopeId>) -> Option<String> {
    let mut names = Vec::new();
    while Some(scope) != target {
        names.push(vcd.scope_name(scope).as_str());
        scope = vcd.scope_parent(scope)?;
    }
    names.reverse();
    Some(names.join("/"))
}

/// The VCD scope standing for `root_top`, ranked by: distinct direct signal names
/// shared with the top module, scope named like the top module, child scopes
/// named like its instances, DUT-like scope name, then first declaration.
fn best_root_scope(vcd: &VcdData, design: &Design, root_top: ModuleId) -> Vec<SmolStr> {
    struct Candidate<'a> {
        scope: ScopeId,
        hits: FastSet<Cow<'a, str>>,
        kids: FastSet<&'a str>,
    }

    let top = design.module(root_top);
    let names: FastSet<&str> = (top.ports.iter().map(|p| p.name.as_str()))
        .chain(top.nets.iter().map(|n| n.name.as_str()))
        .collect();
    let insts: FastSet<&str> = top.instances.iter().map(|i| i.name.as_str()).collect();

    let mut candidates: Vec<Candidate> = Vec::new();
    let mut index: FastMap<ScopeId, usize> = FastMap::default();
    // Each signal's scope and its ancestors, root first.
    let mut chain = Vec::new();
    for sig in vcd.signals() {
        chain.clear();
        chain.push(sig.scope());
        while let Some(parent) = vcd.scope_parent(chain[chain.len() - 1]) {
            chain.push(parent);
        }
        chain.reverse();
        for (depth, &scope) in chain.iter().enumerate() {
            let i = *index.entry(scope).or_insert_with(|| {
                candidates.push(Candidate {
                    scope,
                    hits: FastSet::default(),
                    kids: FastSet::default(),
                });
                candidates.len() - 1
            });
            match chain
                .get(depth + 1)
                .map(|&kid| vcd.scope_name(kid).as_str())
            {
                None => {
                    let name = norm_signal_name(sig);
                    if names.contains(name.as_ref()) {
                        candidates[i].hits.insert(name);
                    }
                }
                Some(kid) if insts.contains(kid) => {
                    candidates[i].kids.insert(kid);
                }
                Some(_) => {}
            }
        }
    }

    // `max_by_key` keeps the last maximum, so walk backwards to keep the first declared.
    (candidates.iter().rev())
        .max_by_key(|c| {
            let last = (c.scope != ScopeId::ROOT).then(|| vcd.scope_name(c.scope).as_str());
            let is_dut = last.is_some_and(|n| DUT_NAMES.iter().any(|d| n.eq_ignore_ascii_case(d)));
            (
                c.hits.len(),
                last == Some(top.name.as_str()),
                c.kids.len(),
                is_dut,
            )
        })
        .map(|c| vcd.scope_path(c.scope))
        .unwrap_or_default()
}

/// Design-side spelling of a VCD signal: leading `` dropped (the rest of an
/// escaped name, brackets included, kept) and a single-bit index kept (`sig[0]`).
fn norm_signal_name(sig: &VcdSignal) -> Cow<'_, str> {
    let name = sig.name.strip_prefix('\\').unwrap_or(&sig.name);
    match &sig.bit_range {
        Some(range) if !range.contains(':') => Cow::Owned(format!("{name}{range}")),
        _ => Cow::Borrowed(name),
    }
}
