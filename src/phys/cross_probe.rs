use std::borrow::Cow;
use std::collections::HashMap;

use crate::ir::{Design, DesignRef, InstanceId, ModuleId, PortId};
use crate::phys::{PhysRef, PhysicalLayout};

#[derive(Debug, Clone, Default)]
pub struct CrossProbeMap {
    pub module_id: Option<ModuleId>,
    /// RTL match per component / net id; `None` where there is none.
    comp_to_rtl: Vec<Option<DesignRef>>,
    net_to_rtl: Vec<Option<DesignRef>>,
    /// Populated slots of `comp_to_rtl` and `net_to_rtl`.
    phys_count: usize,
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
            comp_to_rtl: Vec::with_capacity(layout.components.len()),
            net_to_rtl: Vec::with_capacity(layout.nets.len()),
            rtl_to_phys: HashMap::with_capacity(layout.components.len() + layout.nets.len()),
            ..Self::default()
        };

        let insts: HashMap<Cow<'_, str>, InstanceId> = module
            .instances
            .iter()
            .map(|i| (plain(&i.name), i.id))
            .collect();
        let mut by_suffix: HashMap<InstanceId, Vec<u32>> = HashMap::new();
        for comp in &layout.components {
            let name = plain(&comp.inst_name);
            if let Some(&id) = insts.get(&name) {
                map.link(
                    PhysRef::Component(comp.id),
                    DesignRef::Instance(module_id, id),
                );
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
            let rtl = DesignRef::Instance(module_id, id);
            if let [comp] = comps[..]
                && !map.rtl_to_phys.contains_key(&rtl)
            {
                map.link(PhysRef::Component(comp), rtl);
            }
        }

        // Ports go in first so a net of the same name replaces them; a port's
        // net keeps the port it replaced.
        let mut nets: HashMap<Cow<'_, str>, (DesignRef, Option<PortId>)> =
            HashMap::with_capacity(module.ports.len() + module.nets.len());
        for p in &module.ports {
            nets.insert(plain(&p.name), (DesignRef::Port(module_id, p.id), None));
        }
        for n in &module.nets {
            let name = plain(&n.name);
            let port = match nets.get(&name) {
                Some(&(DesignRef::Port(_, p), _)) if n.is_port => Some(p),
                _ => None,
            };
            nets.insert(name, (DesignRef::Net(module_id, n.id), port));
        }
        for net in &layout.nets {
            let name = plain(&net.net_name);
            let bus = name
                .strip_suffix(']')
                .and_then(|n| n.rsplit_once('['))
                .map(|(base, _)| base);
            let Some(&(rtl, port)) = nets.get(&name).or_else(|| bus.and_then(|b| nets.get(b)))
            else {
                continue;
            };
            let phys = PhysRef::Net(net.id);
            map.link(phys, rtl);
            // Schematic port pins select the port, so it finds the routed net too.
            if let Some(port) = port {
                map.rtl_to_phys
                    .entry(DesignRef::Port(module_id, port))
                    .or_default()
                    .push(phys);
            }
        }
        map
    }

    pub fn resolve(&self, r: PhysRef) -> DesignRef {
        let (table, id, own) = match r {
            PhysRef::Component(id) => (&self.comp_to_rtl, id, DesignRef::PhysicalCell(id)),
            PhysRef::Net(id) => (&self.net_to_rtl, id, DesignRef::PhysicalNet(id)),
        };
        table.get(id as usize).copied().flatten().unwrap_or(own)
    }

    /// Sets the RTL match of `phys`, replacing an earlier one.
    pub fn insert_phys(&mut self, phys: PhysRef, rtl: DesignRef) {
        let (table, id) = match phys {
            PhysRef::Component(id) => (&mut self.comp_to_rtl, id),
            PhysRef::Net(id) => (&mut self.net_to_rtl, id),
        };
        let i = id as usize;
        if table.len() <= i {
            table.resize(i + 1, None);
        }
        if table[i].replace(rtl).is_none() {
            self.phys_count += 1;
        }
    }

    /// Number of components and nets with an RTL match.
    pub fn phys_len(&self) -> usize {
        self.phys_count
    }

    fn link(&mut self, phys: PhysRef, rtl: DesignRef) {
        self.insert_phys(phys, rtl);
        self.rtl_to_phys.entry(rtl).or_default().push(phys);
    }
}

/// Name with DEF/Verilog escapes removed (`\\u_alu`, `alu_result\\[0\\]`).
fn plain(name: &str) -> Cow<'_, str> {
    let trimmed = name.trim();
    if trimmed.contains('\\') {
        Cow::Owned(trimmed.replace('\\', ""))
    } else {
        Cow::Borrowed(trimmed)
    }
}
