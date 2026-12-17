use std::sync::OnceLock;

use foldhash::{HashMap as FastMap, HashMapExt};

use crate::{PhysRef, PhysicalLayout};
use sililand_core::ir::{Design, DesignRef, InstanceId, ModuleId};
use sililand_core::name::{cuts, strip_bus_bit, unescape_def};

#[derive(Debug, Clone, Default)]
pub struct CrossProbeMap {
    pub module_id: Option<ModuleId>,
    /// RTL match per component / net id; `None` where there is none.
    comp_to_rtl: Vec<Option<DesignRef>>,
    net_to_rtl: Vec<Option<DesignRef>>,
    /// Populated slots of `comp_to_rtl` and `net_to_rtl`.
    phys_count: usize,
    /// The physical matches of each RTL reference, formed from the tables on
    /// the first reverse lookup (components, then nets, each by id).
    reverse: OnceLock<FastMap<DesignRef, PhysRefs>>,
    /// The port of each matched port net: a schematic port pin selects the
    /// port, so the port lists the net's physical matches too.
    port_of: FastMap<DesignRef, DesignRef>,
}

/// The physical matches of one RTL reference; most have exactly one.
#[derive(Debug, Clone)]
enum PhysRefs {
    One(PhysRef),
    Many(Vec<PhysRef>),
}

impl PhysRefs {
    fn as_slice(&self) -> &[PhysRef] {
        match self {
            PhysRefs::One(p) => std::slice::from_ref(p),
            PhysRefs::Many(v) => v,
        }
    }

    fn push(&mut self, p: PhysRef) {
        match self {
            PhysRefs::One(q) => *self = PhysRefs::Many(vec![*q, p]),
            PhysRefs::Many(v) => v.push(p),
        }
    }
}

/// Components claiming an instance by suffix: one is linked, several are not.
#[derive(Clone, Copy)]
enum Slot {
    One(u32),
    Many,
}

impl CrossProbeMap {
    /// Matches the components and nets of `layout` to the instances and nets of
    /// `module_id` by name, without touching the layout. DEF names split at the
    /// layout's unescaped `divider_char` first, then each segment's escapes are
    /// read once ([`unescape_def`]); RTL names are matched as the reader wrote them.
    ///
    /// A component matches its exact name, else the instance owning its first
    /// segment (`u_alu/_0042_` -> `u_alu`), else an instance no component
    /// claimed by then when that instance is its only suffix and no other
    /// component claims it (`blk/u_alu`).
    ///
    /// A net matches its exact name, else follows its parent segments down to
    /// the net of that module (`u_core/u_ex/alu_y[3]`) and takes the most
    /// specific existing name, dropping numeric bus bits from the end
    /// (`mem[3][0]`, `mem[3]`, `mem`). A path through a module that is
    /// instantiated more than once stays physical: its nets name no one instance.
    pub fn build(design: &Design, module_id: ModuleId, layout: &PhysicalLayout) -> Self {
        // The tables grow from the first match: a layout matching nothing allocates nothing.
        let mut map = Self {
            module_id: Some(module_id),
            ..Self::default()
        };
        // Forward only: the reverse map forms from the tables when first asked.
        let link = |map: &mut Self, phys: PhysRef, rtl: DesignRef| {
            let (table, len, id) = match phys {
                PhysRef::Component(id) => (&mut map.comp_to_rtl, layout.component_count(), id),
                PhysRef::Net(id) => (&mut map.net_to_rtl, layout.nets.len(), id),
            };
            if table.capacity() == 0 {
                table.reserve_exact(len);
            }
            let i = id as usize;
            if table.len() <= i {
                table.resize(i + 1, None);
            }
            if table[i].replace(rtl).is_none() {
                map.phys_count += 1;
            }
        };
        let divider = layout.divider_char;
        let step = divider.len_utf8();
        let mut scopes = FastMap::from_iter([(module_id, Scope::new(design, module_id))]);

        let top = &scopes[&module_id];
        let mut by_suffix: FastMap<InstanceId, Slot> = FastMap::new();
        // Instances some component matched exactly, sized on the first such match.
        let mut claimed: Vec<bool> = Vec::new();
        for comp in layout.iter_components() {
            let name = comp.inst_name.trim();
            let owner = top.insts.get(&*unescape_def(name)).or_else(|| {
                let cut = cuts(name, divider).next()?;
                top.insts.get(&*unescape_def(&name[..cut]))
            });
            if let Some(&id) = owner {
                if claimed.len() <= id.index() {
                    claimed.resize(
                        design.module(module_id).instances.len().max(id.index() + 1),
                        false,
                    );
                }
                claimed[id.index()] = true;
                by_suffix.remove(&id);
                link(
                    &mut map,
                    PhysRef::Component(comp.id),
                    DesignRef::Instance(module_id, id),
                );
                continue;
            }
            let mut hits = cuts(name, divider)
                .filter_map(|i| top.insts.get(&*unescape_def(&name[i + step..])));
            if let (Some(&id), None) = (hits.next(), hits.next())
                && !claimed.get(id.index()).copied().unwrap_or(false)
            {
                by_suffix
                    .entry(id)
                    .and_modify(|s| *s = Slot::Many)
                    .or_insert(Slot::One(comp.id));
            }
        }
        for (id, slot) in by_suffix {
            if let Slot::One(comp) = slot {
                link(
                    &mut map,
                    PhysRef::Component(comp),
                    DesignRef::Instance(module_id, id),
                );
            }
        }

        // Modules a path may pass through: those instantiated exactly once.
        let mut uses = vec![0u32; design.modules.len()];
        for inst in design.modules.iter().flat_map(|m| &m.instances) {
            let n = &mut uses[inst.module_id.index()];
            *n = n.saturating_add(1);
        }
        for net in &layout.nets {
            let name = net.net_name.trim();
            let found = scopes[&module_id]
                .nets
                .get(&*unescape_def(name))
                .copied()
                .or_else(|| {
                    let (mut module, mut start) = (module_id, 0);
                    for cut in cuts(name, divider) {
                        let inst = *scopes[&module]
                            .insts
                            .get(&*unescape_def(&name[start..cut]))?;
                        module = design.module(module).instance(inst).module_id;
                        if uses[module.index()] != 1 {
                            return None;
                        }
                        scopes
                            .entry(module)
                            .or_insert_with(|| Scope::new(design, module));
                        start = cut + step;
                    }
                    scopes[&module].bus(&unescape_def(&name[start..]), layout.bus_bit_chars)
                });
            let Some((rtl, port)) = found else {
                continue;
            };
            if let Some(port) = port {
                map.port_of.insert(rtl, port);
            }
            link(&mut map, PhysRef::Net(net.id), rtl);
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

    /// The physical matches of `rtl` (a port lists its net's), empty when none.
    pub fn phys_matches(&self, rtl: DesignRef) -> &[PhysRef] {
        let reverse = self.reverse.get_or_init(|| self.build_reverse());
        reverse.get(&rtl).map_or(&[], PhysRefs::as_slice)
    }

    /// `rtl` and the port of a port net: the keys listing a match of `rtl`.
    fn keys(&self, rtl: DesignRef) -> impl Iterator<Item = DesignRef> {
        [Some(rtl), self.port_of.get(&rtl).copied()]
            .into_iter()
            .flatten()
    }

    fn build_reverse(&self) -> FastMap<DesignRef, PhysRefs> {
        let comps = (self.comp_to_rtl.iter().enumerate())
            .filter_map(|(i, r)| Some((PhysRef::Component(i as u32), (*r)?)));
        let nets = (self.net_to_rtl.iter().enumerate())
            .filter_map(|(i, r)| Some((PhysRef::Net(i as u32), (*r)?)));
        let mut reverse: FastMap<DesignRef, PhysRefs> = FastMap::new();
        for (phys, rtl) in comps.chain(nets) {
            for key in self.keys(rtl) {
                reverse
                    .entry(key)
                    .and_modify(|refs| refs.push(phys))
                    .or_insert(PhysRefs::One(phys));
            }
        }
        reverse
    }

    /// Sets the RTL match of `phys` in both directions: a replaced match, and
    /// the port of a replaced port net, no longer list `phys`; the new ones
    /// list it last.
    pub fn insert_phys(&mut self, phys: PhysRef, rtl: DesignRef) {
        // Formed from the tables as they are, before this change.
        let mut reverse = self.reverse.take().unwrap_or_else(|| self.build_reverse());
        let (table, id) = match phys {
            PhysRef::Component(id) => (&mut self.comp_to_rtl, id),
            PhysRef::Net(id) => (&mut self.net_to_rtl, id),
        };
        let i = id as usize;
        if table.len() <= i {
            table.resize(i + 1, None);
        }
        let old = table[i].replace(rtl);
        if old != Some(rtl) {
            match old {
                Some(old) => {
                    for key in self.keys(old) {
                        let emptied = match reverse.get_mut(&key) {
                            Some(PhysRefs::One(p)) => *p == phys,
                            Some(PhysRefs::Many(list)) => {
                                list.retain(|&p| p != phys);
                                list.is_empty()
                            }
                            None => false,
                        };
                        if emptied {
                            reverse.remove(&key);
                        }
                    }
                }
                None => self.phys_count += 1,
            }
            for key in self.keys(rtl) {
                reverse
                    .entry(key)
                    .and_modify(|refs| refs.push(phys))
                    .or_insert(PhysRefs::One(phys));
            }
        }
        self.reverse = OnceLock::from(reverse);
    }

    /// Whether a reverse lookup has formed the reverse map yet.
    #[cfg(test)]
    fn reverse_initialized(&self) -> bool {
        self.reverse.get().is_some()
    }

    /// Number of components and nets with an RTL match.
    pub fn phys_len(&self) -> usize {
        self.phys_count
    }

    /// The schematic port paired with a matched port net, if any.
    pub fn port_for(&self, net_ref: DesignRef) -> Option<DesignRef> {
        self.port_of.get(&net_ref).copied()
    }
}

/// Equal tables and the same matches in the same order; whether either has
/// formed its reverse map yet does not matter.
impl PartialEq for CrossProbeMap {
    fn eq(&self, other: &Self) -> bool {
        let same = |a: &FastMap<DesignRef, PhysRefs>, b: &FastMap<DesignRef, PhysRefs>| {
            a.len() == b.len()
                && (a.iter()).all(|(k, v)| b.get(k).is_some_and(|w| w.as_slice() == v.as_slice()))
        };
        self.module_id == other.module_id
            && self.comp_to_rtl == other.comp_to_rtl
            && self.net_to_rtl == other.net_to_rtl
            && self.phys_count == other.phys_count
            && self.port_of == other.port_of
            && match (self.reverse.get(), other.reverse.get()) {
                (Some(a), Some(b)) => same(a, b),
                (Some(a), None) => same(a, &other.build_reverse()),
                (None, Some(b)) => same(&self.build_reverse(), b),
                // Equal tables form equal maps.
                (None, None) => true,
            }
    }
}

/// Names of one module's instances and nets, as the RTL reader wrote them.
struct Scope<'d> {
    insts: FastMap<&'d str, InstanceId>,
    /// Each net, or port without a net of its name, with the port of a port net.
    nets: FastMap<&'d str, (DesignRef, Option<DesignRef>)>,
}

impl<'d> Scope<'d> {
    fn new(design: &'d Design, id: ModuleId) -> Self {
        let module = design.module(id);
        let insts = module
            .instances
            .iter()
            .map(|i| (i.name.as_str(), i.id))
            .collect();
        // Ports go in first so a net of the same name replaces them; a port's
        // net keeps the port it replaced.
        let mut nets = FastMap::with_capacity(module.ports.len() + module.nets.len());
        for p in &module.ports {
            nets.insert(p.name.as_str(), (DesignRef::Port(id, p.id), None));
        }
        for n in &module.nets {
            let name = n.name.as_str();
            let port = match nets.get(name) {
                Some(&(port @ DesignRef::Port(..), _)) if n.is_port => Some(port),
                _ => None,
            };
            nets.insert(name, (DesignRef::Net(id, n.id), port));
        }
        Self { insts, nets }
    }

    /// The net named `name`, or the nearest bus above it: each numeric bit
    /// dropped from the end (`mem[3][0]`, then `mem[3]`, then `mem`).
    fn bus(
        &self,
        mut name: &str,
        (open, close): (char, char),
    ) -> Option<(DesignRef, Option<DesignRef>)> {
        loop {
            if let Some(&hit) = self.nets.get(name) {
                return Some(hit);
            }
            name = strip_bus_bit(name, (open, close))?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reverse_map_forms_on_the_first_lookup_and_survives_clone_and_moves() {
        let (a, b) = (
            DesignRef::Instance(ModuleId(0), InstanceId(1)),
            DesignRef::Instance(ModuleId(0), InstanceId(2)),
        );
        let map = CrossProbeMap {
            comp_to_rtl: vec![Some(a), None, Some(a)],
            phys_count: 2,
            ..CrossProbeMap::default()
        };
        let fresh = map.clone();
        assert!(!map.reverse_initialized());
        assert_eq!(
            map.phys_matches(a),
            [PhysRef::Component(0), PhysRef::Component(2)]
        );
        assert!(map.reverse_initialized() && !fresh.reverse_initialized());
        assert_eq!(map, fresh);
        assert_eq!(fresh, map);

        // An insert forms the map from the tables before changing them.
        let mut moved = fresh.clone();
        moved.insert_phys(PhysRef::Component(0), b);
        assert!(moved.reverse_initialized());
        assert_eq!(moved.phys_matches(a), [PhysRef::Component(2)]);
        assert_eq!(moved.phys_matches(b), [PhysRef::Component(0)]);
        // Moving back appends: the observed order differs from a fresh build.
        moved.insert_phys(PhysRef::Component(0), a);
        assert_eq!(
            moved.phys_matches(a),
            [PhysRef::Component(2), PhysRef::Component(0)]
        );
        assert!(moved.phys_matches(b).is_empty());
        let copy = moved.clone();
        assert!(copy.reverse_initialized());
        assert_eq!(copy.phys_matches(a), moved.phys_matches(a));
        assert_ne!(moved, fresh);
        assert_ne!(fresh, moved);
    }
}
