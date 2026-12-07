use std::collections::HashMap;

use crate::ir::{Design, DesignRef, InstanceId, ModuleId};
use crate::phys::{PhysRef, PhysicalLayout};

#[derive(Debug, Clone, Default)]
pub struct CrossProbeMap {
    pub module_id: Option<ModuleId>,
    pub phys_to_rtl: HashMap<PhysRef, DesignRef>,
    pub rtl_to_phys: HashMap<DesignRef, Vec<PhysRef>>,
}

impl CrossProbeMap {
    /// Matches the components and nets of `layout` to the instances and nets of
    /// `module_id` by name, without touching the layout.
    ///
    /// Exact names win. A hierarchical component name (`blk/u_alu`) maps to
    /// `u_alu` only when it is the one component claiming that instance, and a bit
    /// net (`alu_result[0]`) maps to its RTL bus (`alu_result`).
    pub fn build(design: &Design, module_id: ModuleId, layout: &PhysicalLayout) -> Self {
        let module = design.module(module_id);
        let mut map = Self {
            module_id: Some(module_id),
            ..Self::default()
        };

        let insts: HashMap<String, InstanceId> = module
            .instances
            .iter()
            .map(|i| (plain(&i.name), i.id))
            .collect();
        let mut by_suffix: HashMap<InstanceId, Vec<u32>> = HashMap::new();
        for comp in &layout.components {
            let name = plain(&comp.inst_name);
            if let Some(&id) = insts.get(&name) {
                map.link(PhysRef::Component(comp.id), DesignRef::Instance(id));
                continue;
            }
            let mut hits = name
                .match_indices('/')
                .filter_map(|(i, _)| insts.get(&name[i + 1..]));
            if let (Some(&id), None) = (hits.next(), hits.next()) {
                by_suffix.entry(id).or_default().push(comp.id);
            }
        }
        for (id, comps) in by_suffix {
            let rtl = DesignRef::Instance(id);
            if let [comp] = comps[..]
                && !map.rtl_to_phys.contains_key(&rtl)
            {
                map.link(PhysRef::Component(comp), rtl);
            }
        }

        // Ports go in first so a net of the same name replaces them.
        let nets: HashMap<String, DesignRef> = module
            .ports
            .iter()
            .map(|p| (plain(&p.name), DesignRef::Port(module_id, p.id)))
            .chain(
                module
                    .nets
                    .iter()
                    .map(|n| (plain(&n.name), DesignRef::Net(module_id, n.id))),
            )
            .collect();
        for net in &layout.nets {
            let name = plain(&net.net_name);
            let bus = name
                .strip_suffix(']')
                .and_then(|n| n.rsplit_once('['))
                .map(|(base, _)| base);
            let Some(&rtl) = nets.get(&name).or_else(|| bus.and_then(|b| nets.get(b))) else {
                continue;
            };
            let phys = PhysRef::Net(net.id);
            map.link(phys, rtl);
            // Schematic port pins select the port, so it finds the routed net too.
            if let DesignRef::Net(_, id) = rtl
                && let Some(port) = module.find_port(&module.net(id).name)
            {
                map.rtl_to_phys
                    .entry(DesignRef::Port(module_id, port))
                    .or_default()
                    .push(phys);
            }
        }
        map
    }

    pub fn resolve(&self, r: PhysRef) -> DesignRef {
        if let Some(&rtl) = self.phys_to_rtl.get(&r) {
            return rtl;
        }
        match r {
            PhysRef::Component(id) => DesignRef::PhysicalCell(id),
            PhysRef::Net(id) => DesignRef::PhysicalNet(id),
        }
    }

    fn link(&mut self, phys: PhysRef, rtl: DesignRef) {
        self.phys_to_rtl.insert(phys, rtl);
        self.rtl_to_phys.entry(rtl).or_default().push(phys);
    }
}

/// Name with DEF/Verilog escapes removed (`\\u_alu`, `alu_result\\[0\\]`).
fn plain(name: &str) -> String {
    name.trim().replace('\\', "")
}
