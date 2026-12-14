use std::borrow::Cow;
use std::collections::HashMap;

use crate::ir::{Design, DesignRef, InstanceId, ModuleId};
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
    /// The port of each matched port net: a schematic port pin selects the
    /// port, so the port lists the net's physical matches too.
    port_of: HashMap<DesignRef, DesignRef>,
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
        let mut map = Self {
            module_id: Some(module_id),
            comp_to_rtl: Vec::with_capacity(layout.components.len()),
            net_to_rtl: Vec::with_capacity(layout.nets.len()),
            rtl_to_phys: HashMap::with_capacity(layout.components.len() + layout.nets.len()),
            ..Self::default()
        };
        let divider = layout.divider_char;
        let step = divider.len_utf8();
        let mut scopes = HashMap::from([(module_id, Scope::new(design, module_id))]);

        let top = &scopes[&module_id];
        let mut by_suffix: HashMap<InstanceId, Vec<u32>> = HashMap::new();
        for comp in &layout.components {
            let name = comp.inst_name.trim();
            let owner = top.insts.get(&*unescape_def(name)).or_else(|| {
                let cut = cuts(name, divider).next()?;
                top.insts.get(&*unescape_def(&name[..cut]))
            });
            if let Some(&id) = owner {
                map.insert_phys(
                    PhysRef::Component(comp.id),
                    DesignRef::Instance(module_id, id),
                );
                continue;
            }
            let mut hits = cuts(name, divider)
                .filter_map(|i| top.insts.get(&*unescape_def(&name[i + step..])));
            if let (Some(&id), None) = (hits.next(), hits.next()) {
                by_suffix.entry(id).or_default().push(comp.id);
            }
        }
        for (id, comps) in by_suffix {
            let rtl = DesignRef::Instance(module_id, id);
            if let [comp] = comps[..]
                && !map.rtl_to_phys.contains_key(&rtl)
            {
                map.insert_phys(PhysRef::Component(comp), rtl);
            }
        }

        // Modules a path may pass through: those instantiated exactly once.
        let mut uses = vec![0u32; design.modules.len()];
        for inst in design.modules.iter().flat_map(|m| &m.instances) {
            uses[inst.module_id.index()] += 1;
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
            map.insert_phys(PhysRef::Net(net.id), rtl);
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

    /// Sets the RTL match of `phys` in both directions: a replaced match, and
    /// the port of a replaced port net, no longer list `phys`.
    pub fn insert_phys(&mut self, phys: PhysRef, rtl: DesignRef) {
        let (table, id) = match phys {
            PhysRef::Component(id) => (&mut self.comp_to_rtl, id),
            PhysRef::Net(id) => (&mut self.net_to_rtl, id),
        };
        let i = id as usize;
        if table.len() <= i {
            table.resize(i + 1, None);
        }
        match table[i].replace(rtl) {
            Some(old) if old == rtl => return,
            Some(old) => {
                for key in [Some(old), self.port_of.get(&old).copied()]
                    .into_iter()
                    .flatten()
                {
                    if let Some(list) = self.rtl_to_phys.get_mut(&key) {
                        list.retain(|&p| p != phys);
                        if list.is_empty() {
                            self.rtl_to_phys.remove(&key);
                        }
                    }
                }
            }
            None => self.phys_count += 1,
        }
        for key in [Some(rtl), self.port_of.get(&rtl).copied()]
            .into_iter()
            .flatten()
        {
            self.rtl_to_phys.entry(key).or_default().push(phys);
        }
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

/// Names of one module's instances and nets, as the RTL reader wrote them.
struct Scope<'d> {
    insts: HashMap<&'d str, InstanceId>,
    /// Each net, or port without a net of its name, with the port of a port net.
    nets: HashMap<&'d str, (DesignRef, Option<DesignRef>)>,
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
        let mut nets = HashMap::with_capacity(module.ports.len() + module.nets.len());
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

/// Drops one trailing numeric bus index (`name[0]` -> `name`) using `(open, close)`.
pub(crate) fn strip_bus_bit(name: &str, (open, close): (char, char)) -> Option<&str> {
    let (base, bit) = name.strip_suffix(close)?.rsplit_once(open)?;
    if bit.is_empty() || !bit.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(base)
}

/// Byte offsets of the dividers in `name` that no backslash escapes.
pub(crate) fn cuts(name: &str, divider: char) -> impl Iterator<Item = usize> + '_ {
    let mut escaped = false;
    name.char_indices().filter_map(move |(i, c)| {
        let cut = c == divider && !escaped;
        escaped = c == '\\' && !escaped;
        cut.then_some(i)
    })
}

/// DEF name with each `\c` escape read once as `c`, so `\\` stays one `\`
/// (`u_dec\/x` is `u_dec/x`, `y\[0\]` is `y[0]`).
pub(crate) fn unescape_def(s: &str) -> Cow<'_, str> {
    if !s.contains('\\') {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        out.extend(if c == '\\' { chars.next() } else { Some(c) });
    }
    Cow::Owned(out)
}

/// Name with DEF/Verilog escapes removed (`\\u_alu`, `alu_result\\[0\\]`).
pub(crate) fn plain(name: &str) -> Cow<'_, str> {
    let trimmed = name.trim();
    if trimmed.contains('\\') {
        Cow::Owned(trimmed.replace('\\', ""))
    } else {
        Cow::Borrowed(trimmed)
    }
}
