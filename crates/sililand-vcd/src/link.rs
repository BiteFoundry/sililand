//! Hierarchy-aware VCD scope-to-`Design` matcher: finds the VCD scope that stands
//! for the design top (testbench wrappers included), then matches the ports and
//! nets of the drilled-down module by name, escaped flattened names included.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use smol_str::SmolStr;

use sililand_core::ir::{Design, DesignRef, HierarchyPath, ModuleId};

use super::{MatchedSignal, SignalSeriesId, VcdData, VcdDesignLink, VcdSignal};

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
    let mut direct: HashMap<Cow<str>, SignalSeriesId> = HashMap::new();
    let mut relative: HashMap<String, SignalSeriesId> = HashMap::new();
    for sig in &vcd.signals {
        let Some(below) = sig.scope.strip_prefix(target_scope.as_slice()) else {
            continue;
        };
        let name = norm_signal_name(sig);
        if below.is_empty() {
            direct.entry(name).or_insert(sig.series);
        } else if flattened {
            let key = format!("{}/{name}", below.join("/"));
            relative.entry(key).or_insert(sig.series);
        }
    }
    let lookup = |name: &str| direct.get(name).or_else(|| relative.get(name)).copied();

    let mut matched = Vec::new();
    let mut port_nets = HashSet::new();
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

/// The VCD scope standing for `root_top`, ranked by: distinct direct signal names
/// shared with the top module, scope named like the top module, child scopes
/// named like its instances, DUT-like scope name, then first declaration.
fn best_root_scope(vcd: &VcdData, design: &Design, root_top: ModuleId) -> Vec<SmolStr> {
    struct Candidate<'a> {
        scope: &'a [SmolStr],
        hits: HashSet<Cow<'a, str>>,
        kids: HashSet<&'a str>,
    }

    let top = design.module(root_top);
    let names: HashSet<&str> = (top.ports.iter().map(|p| p.name.as_str()))
        .chain(top.nets.iter().map(|n| n.name.as_str()))
        .collect();
    let insts: HashSet<&str> = top.instances.iter().map(|i| i.name.as_str()).collect();

    let mut candidates: Vec<Candidate> = Vec::new();
    let mut index: HashMap<&[SmolStr], usize> = HashMap::new();
    for sig in &vcd.signals {
        for depth in 0..=sig.scope.len() {
            let scope = &sig.scope[..depth];
            let i = *index.entry(scope).or_insert_with(|| {
                candidates.push(Candidate {
                    scope,
                    hits: HashSet::new(),
                    kids: HashSet::new(),
                });
                candidates.len() - 1
            });
            match sig.scope.get(depth) {
                None => {
                    let name = norm_signal_name(sig);
                    if names.contains(name.as_ref()) {
                        candidates[i].hits.insert(name);
                    }
                }
                Some(kid) if insts.contains(kid.as_str()) => {
                    candidates[i].kids.insert(kid.as_str());
                }
                Some(_) => {}
            }
        }
    }

    // `max_by_key` keeps the last maximum, so walk backwards to keep the first declared.
    (candidates.iter().rev())
        .max_by_key(|c| {
            let last = c.scope.last().map(SmolStr::as_str);
            let is_dut = last.is_some_and(|n| DUT_NAMES.iter().any(|d| n.eq_ignore_ascii_case(d)));
            (
                c.hits.len(),
                last == Some(top.name.as_str()),
                c.kids.len(),
                is_dut,
            )
        })
        .map(|c| c.scope.to_vec())
        .unwrap_or_default()
}

/// Design-side spelling of a VCD signal: leading `\` dropped (the rest of an
/// escaped name, brackets included, kept) and a single-bit index kept (`sig[0]`).
fn norm_signal_name(sig: &VcdSignal) -> Cow<'_, str> {
    let name = sig.name.strip_prefix('\\').unwrap_or(&sig.name);
    match &sig.bit_range {
        Some(range) if !range.contains(':') => Cow::Owned(format!("{name}{range}")),
        _ => Cow::Borrowed(name),
    }
}
