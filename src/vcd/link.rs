//! Hierarchy-aware VCD scope-to-`Design` matcher (exact-name stub in L2.0;
//! full scoring, wrapper detection, and escaped-net matching in Track L2-A).

use std::collections::{HashMap, HashSet};

use smol_str::SmolStr;

use crate::ir::{Design, DesignRef, HierarchyPath, ModuleId};

use super::{MatchedSignal, VcdData, VcdDesignLink};

/// Matches `vcd` signals to ports and nets of the module reached by `path`
/// starting from `root_top`.
pub fn match_module(
    vcd: &VcdData,
    design: &Design,
    root_top: ModuleId,
    path: &HierarchyPath,
) -> VcdDesignLink {
    let mut mod_id = root_top;
    let mut inst_names = Vec::with_capacity(path.0.len());
    for &inst_id in &path.0 {
        let inst = design.module(mod_id).instance(inst_id);
        inst_names.push(inst.name.clone());
        mod_id = inst.module_id;
    }
    let module = design.module(mod_id);
    let mut by_name: HashMap<&str, super::SignalSeriesId> = HashMap::new();
    for sig in &vcd.signals {
        by_name.entry(sig.name.as_str()).or_insert(sig.series);
    }

    let mut matched = Vec::new();
    let mut seen_nets = HashSet::new();
    for port in &module.ports {
        if let Some(&series) = by_name.get(port.name.as_str()) {
            let net_ref = port.net_id.map(|nid| {
                seen_nets.insert(nid);
                DesignRef::Net(mod_id, nid)
            });
            matched.push(MatchedSignal {
                design_ref: DesignRef::Port(mod_id, port.id),
                net_ref,
                display_name: port.name.clone(),
                series,
            });
        }
    }
    for net in &module.nets {
        if seen_nets.contains(&net.id) {
            continue;
        }
        if let Some(&series) = by_name.get(net.name.as_str()) {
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
        root_scope: Vec::new(),
        target_scope: inst_names.into_iter().collect::<Vec<SmolStr>>(),
        by_ref: HashMap::new(),
    };
    link.rebuild_index();
    link
}
