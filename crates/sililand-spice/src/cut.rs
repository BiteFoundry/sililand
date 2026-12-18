//! Where a deck cuts a design, and how its parasitics compare to SPEF: deck
//! `X` lines matched to instances, top-level nodes joined through `R`s into
//! RC components and resolved to design nets and bits, and each design net a
//! bound pin is on split into the pins the deck holds and the ones it leaves.

use std::borrow::Cow;
use std::cmp::Reverse;

use foldhash::{HashMap, HashSet};
use smol_str::{SmolStr, format_smolstr};

use sililand_core::bit::{BitKey, expand_bit_keys, resolve_net_bit};
use sililand_core::ir::{
    CellPinMeta, Design, Instance, InstanceId, Module, ModuleId, NetId, NetKind, PortConn, PortDir,
    PortId,
};
use sililand_core::name::{plain, strip_bus_bit};

use crate::SpiceDeck;

/// SPEF capacitance below which a net's capacitance is not judged, in fF.
const MIN_CAP_FF: f64 = 0.5;

/// The SPEF values of one net or bit that [`analyze_cut`] compares against.
#[derive(Debug, Clone, PartialEq)]
pub struct RefNetCap {
    pub net_name: SmolStr,
    pub total_cap_ff: f64,
    /// `None` when the net has no `*RES` record.
    pub total_res_ohm: Option<f64>,
    pub line: u32,
    pub file_name: SmolStr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapStatus {
    /// The deck has no capacitance on the net.
    MissingCap,
    UnderExtracted,
    OverExtracted,
    /// Within the tolerance.
    Ok,
}

/// The deck line a cap row starts at: its first `R`/`C`, else the `X` line
/// binding a pin on the net.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeckLine {
    Device(u32),
    Instance(u32),
}

impl DeckLine {
    pub fn line(self) -> u32 {
        match self {
            Self::Device(line) | Self::Instance(line) => line,
        }
    }
}

/// A deck `X` line and the design instance it stands for.
#[derive(Debug, Clone, PartialEq)]
pub struct InstanceMatch {
    pub name: SmolStr,
    pub subckt: SmolStr,
    pub inst: InstanceId,
    /// The instance's cell is not `subckt`.
    pub cell_mismatch: bool,
    pub line: u32,
}

/// A deck `X` line no single instance answers to.
#[derive(Debug, Clone, PartialEq)]
pub struct UnmatchedInstance {
    pub name: SmolStr,
    pub subckt: SmolStr,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinRef {
    pub inst: InstanceId,
    pub pin: SmolStr,
}

/// A design net or bit with a pin the deck holds.
#[derive(Debug, Clone, PartialEq)]
pub struct CutNet {
    pub key: BitKey,
    pub name: SmolStr,
    pub included_pins: Vec<PinRef>,
    pub excluded_drivers: Vec<PinRef>,
    pub excluded_loads: Vec<PinRef>,
    pub excluded_ports: Vec<PortId>,
    /// A deck `V`/`I` stands for what drives it from outside: its ports.
    pub has_source: bool,
    /// Some driver, load or (without a source) port of it is not in the deck.
    pub cut: bool,
    /// Liberty input capacitance of `excluded_loads` in fF; `None` when one
    /// of them has none.
    pub missing_pin_cap_ff: Option<f64>,
}

/// SPEF against deck parasitics on one net or bit.
#[derive(Debug, Clone, PartialEq)]
pub struct CapDelta {
    pub key: BitKey,
    pub net: SmolStr,
    pub spef_cap_ff: f64,
    /// Grounded plus coupling deck `C`; `None` on an unjudged row.
    pub deck_cap_ff: Option<f64>,
    /// `spef_cap_ff - deck_cap_ff`.
    pub delta_ff: Option<f64>,
    /// `None` when a deck `C` has no value, or for an `R`-only row below
    /// 0.5 fF of SPEF capacitance.
    pub status: Option<CapStatus>,
    pub spef_res_ohm: Option<f64>,
    /// `None` when a deck `R` on the net has no value.
    pub deck_res_ohm: Option<f64>,
    /// SPEF has resistance on the net and the deck none.
    pub missing_res: bool,
    pub spef_file: SmolStr,
    pub spef_line: u32,
    /// The deck's file name, when it was loaded from a file.
    pub deck_file: Option<SmolStr>,
    pub deck_line: Option<DeckLine>,
}

/// What [`analyze_cut`] finds; every list is in a fixed order.
#[derive(Debug, Clone, PartialEq)]
pub struct SpiceCutReport {
    pub module: ModuleId,
    /// In deck order.
    pub instances: Vec<InstanceMatch>,
    pub unmatched_instances: Vec<UnmatchedInstance>,
    /// Top-level nodes no design net, bit or pin answers to, by name.
    pub unmatched_nodes: Vec<SmolStr>,
    /// By name.
    pub nets: Vec<CutNet>,
    /// Judged rows by missing capacitance, name and line, then the others.
    pub caps: Vec<CapDelta>,
}

/// One RC-connected group of top-level deck nodes.
#[derive(Debug, Clone, Default)]
struct Rc {
    keys: Vec<BitKey>,
    res_ohm: f64,
    unvalued_res: bool,
    grounded_ff: f64,
    coupling_ff: f64,
    unvalued_cap: bool,
    first_line: Option<u32>,
    has_source: bool,
}

impl Rc {
    fn saw(&mut self, line: u32) {
        self.first_line = Some(self.first_line.map_or(line, |l| l.min(line)));
    }

    fn cap(&mut self, cap_ff: Option<f64>, line: u32, coupling: bool) {
        match (cap_ff, coupling) {
            (Some(c), false) => self.grounded_ff += c,
            (Some(c), true) => self.coupling_ff += c,
            (None, _) => self.unvalued_cap = true,
        }
        self.saw(line);
    }
}

/// The pins the deck binds on one design net or bit.
struct Bound {
    key: BitKey,
    pins: Vec<PinRef>,
    x_line: u32,
}

/// Compares the top level of `deck` with module `top` of `design`.
/// `cap_lookup(net, bit)` gives the reference of a net (`bit` `None`) or of
/// one bit of a bus; `cap_tol` is the relative capacitance tolerance.
pub fn analyze_cut(
    deck: &SpiceDeck,
    design: &Design,
    top: ModuleId,
    cap_lookup: impl Fn(&str, Option<i32>) -> Option<RefNetCap>,
    cap_tol: f64,
) -> SpiceCutReport {
    let module = design.module(top);
    let index = InstIndex::new(module);
    let body = &deck.top;

    let (mut instances, mut unmatched_instances) = (Vec::new(), Vec::new());
    let mut matched = Vec::new();
    for x in &body.instances {
        let Some(inst) = index.find(design, module, &x.name, Some(&x.subckt)) else {
            unmatched_instances.push(UnmatchedInstance {
                name: x.name.clone(),
                subckt: x.subckt.clone(),
                line: x.line,
            });
            continue;
        };
        let cell = &design.module(module.instance(inst).module_id).name;
        matched.push((x, inst));
        instances.push(InstanceMatch {
            name: x.name.clone(),
            subckt: x.subckt.clone(),
            inst,
            cell_mismatch: !cell.eq_ignore_ascii_case(&x.subckt),
            line: x.line,
        });
    }

    // RC components: every non-rail node, joined across each `R`.
    let nodes = (body.instances.iter().flat_map(|x| &x.nodes))
        .chain(body.resistors.iter().flat_map(|r| [&r.a, &r.b]))
        .chain(body.capacitors.iter().flat_map(|c| [&c.a, &c.b]))
        .chain(body.sources.iter().flat_map(|s| [&s.pos, &s.neg]));
    let mut ids: HashMap<&str, usize> = HashMap::default();
    let mut names: Vec<&SmolStr> = Vec::new();
    for n in nodes.filter(|n| !deck.is_rail(n)) {
        ids.entry(n.as_str()).or_insert_with(|| {
            names.push(n);
            names.len() - 1
        });
    }
    let mut parent: Vec<usize> = (0..names.len()).collect();
    let find = |parent: &mut Vec<usize>, mut x: usize| {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    };
    for r in &body.resistors {
        let (Some(&a), Some(&b)) = (ids.get(r.a.as_str()), ids.get(r.b.as_str())) else {
            continue;
        };
        let (a, b) = (find(&mut parent, a), find(&mut parent, b));
        parent[a.max(b)] = a.min(b);
    }
    let roots: Vec<usize> = (0..parent.len()).map(|i| find(&mut parent, i)).collect();
    let comp = |n: &str| ids.get(n).map(|&i| roots[i]);

    let mut rc = vec![Rc::default(); roots.len()];
    for r in &body.resistors {
        if let (Some(a), Some(_)) = (comp(&r.a), comp(&r.b)) {
            match r.ohm {
                Some(ohm) => rc[a].res_ohm += ohm,
                None => rc[a].unvalued_res = true,
            }
            rc[a].saw(r.line);
        }
    }
    for c in &body.capacitors {
        match (comp(&c.a), comp(&c.b)) {
            (Some(x), None) | (None, Some(x)) => rc[x].cap(c.cap_ff, c.line, false),
            (Some(x), Some(y)) if x != y => {
                rc[x].cap(c.cap_ff, c.line, true);
                rc[y].cap(c.cap_ff, c.line, true);
            }
            // Within one component, or rail to rail.
            _ => {}
        }
    }
    for s in &body.sources {
        for x in [comp(&s.pos), comp(&s.neg)].into_iter().flatten() {
            rc[x].has_source = true;
        }
    }
    let mut unmatched_nodes = Vec::new();
    for (i, name) in names.iter().enumerate() {
        match resolve_node(design, module, &index, name) {
            Some(k) if !rc[roots[i]].keys.contains(&k) => rc[roots[i]].keys.push(k),
            Some(_) => {}
            None => unmatched_nodes.push((*name).clone()),
        }
    }
    unmatched_nodes.sort();
    let mut comps_by_net: HashMap<NetId, Vec<usize>> = HashMap::default();
    for (x, c) in rc.iter().enumerate() {
        for k in &c.keys {
            let list = comps_by_net.entry(k.net()).or_default();
            if list.last() != Some(&x) {
                list.push(x);
            }
        }
    }
    let comps_on = |k: BitKey| {
        let list = comps_by_net.get(&k.net()).map_or(&[][..], Vec::as_slice);
        list.iter()
            .map(|&x| &rc[x])
            .filter(move |c| c.keys.iter().any(|d| d.overlaps(k)))
    };
    let node_keys = |n: &str| comp(n).map_or(&[][..], |x| rc[x].keys.as_slice());

    // The pins each matched `X` binds: by formal pin order for a subcircuit
    // the deck defines, by net for any other; either way only where the
    // node's component is the net on that pin.
    let mut bound: Vec<Bound> = Vec::new();
    let mut bound_at: HashMap<BitKey, usize> = HashMap::default();
    for (x, id) in matched {
        let inst = module.instance(id);
        let child = design.module(inst.module_id);
        let pins: Vec<(&str, Vec<BitKey>)> = (inst.connections.iter())
            .filter_map(|c| {
                let pin = pin_name(child, c)?;
                let keys = expand_bit_keys(module, &c.net_ids, &c.expr);
                signal_pin(design, module, inst.module_id, pin, c).then_some((pin, keys))
            })
            .collect();
        let mut bind = |pin: &str, keys: &[BitKey], deck_keys: &[BitKey]| {
            let touched = keys
                .iter()
                .flat_map(|&k| deck_keys.iter().filter_map(move |&d| intersect(k, d)));
            for k in touched {
                let at = *bound_at.entry(k).or_insert_with(|| {
                    bound.push(Bound {
                        key: k,
                        pins: Vec::new(),
                        x_line: x.line,
                    });
                    bound.len() - 1
                });
                let pin = PinRef {
                    inst: id,
                    pin: pin.into(),
                };
                if !bound[at].pins.contains(&pin) {
                    bound[at].pins.push(pin);
                }
            }
        };
        match deck
            .subckts
            .iter()
            .find(|d| d.name.eq_ignore_ascii_case(&x.subckt))
        {
            Some(def) => {
                for (formal, node) in def.pins.iter().zip(&x.nodes) {
                    let pin = (pins.iter().find(|p| p.0 == formal))
                        .or_else(|| pins.iter().find(|p| p.0.eq_ignore_ascii_case(formal)));
                    if let Some((pin, keys)) = pin {
                        bind(pin, keys, node_keys(node));
                    }
                }
            }
            None => {
                let deck_keys: Vec<BitKey> =
                    x.nodes.iter().flat_map(|n| node_keys(n)).copied().collect();
                for (pin, keys) in &pins {
                    bind(pin, keys, &deck_keys);
                }
            }
        }
    }

    // Every other pin and port on those nets.
    let mut nets: Vec<CutNet> = (bound.iter())
        .map(|b| CutNet {
            key: b.key,
            name: bit_name(module, b.key),
            included_pins: b.pins.clone(),
            excluded_drivers: Vec::new(),
            excluded_loads: Vec::new(),
            excluded_ports: Vec::new(),
            has_source: comps_on(b.key).any(|c| c.has_source),
            cut: false,
            missing_pin_cap_ff: Some(0.0),
        })
        .collect();
    let mut nets_by_id: HashMap<NetId, Vec<usize>> = HashMap::default();
    for (i, n) in nets.iter().enumerate() {
        nets_by_id.entry(n.key.net()).or_default().push(i);
    }
    let net_keys: &Vec<BitKey> = &nets.iter().map(|n| n.key).collect();
    for inst in &module.instances {
        let child = design.module(inst.module_id);
        for conn in &inst.connections {
            if !conn.net_ids.iter().any(|n| nets_by_id.contains_key(n)) {
                continue;
            }
            let Some(pin) = pin_name(child, conn) else {
                continue;
            };
            if !signal_pin(design, module, inst.module_id, pin, conn) {
                continue;
            }
            let mut hits: Vec<usize> = expand_bit_keys(module, &conn.net_ids, &conn.expr)
                .into_iter()
                .flat_map(|k| {
                    let on = nets_by_id.get(&k.net()).map_or(&[][..], Vec::as_slice);
                    on.iter().copied().filter(move |&i| net_keys[i].overlaps(k))
                })
                .collect();
            hits.sort_unstable();
            hits.dedup();
            for i in hits {
                let net = &mut nets[i];
                let pin_ref = PinRef {
                    inst: inst.id,
                    pin: pin.into(),
                };
                if net.included_pins.contains(&pin_ref) {
                    continue;
                }
                match pin_dir(design, inst.module_id, pin) {
                    Some(PortDir::Output) => net.excluded_drivers.push(pin_ref),
                    Some(_) => {
                        let cap = pin_cap_ff(design, module, inst.module_id, pin, conn, net.key);
                        net.missing_pin_cap_ff =
                            net.missing_pin_cap_ff.zip(cap).map(|(a, b)| a + b);
                        net.excluded_loads.push(pin_ref);
                    }
                    // A cell pin nothing gives a direction is no confirmed load.
                    None => {}
                }
            }
        }
    }
    for port in &module.ports {
        for &i in port
            .net_id
            .and_then(|n| nets_by_id.get(&n))
            .into_iter()
            .flatten()
        {
            nets[i].excluded_ports.push(port.id);
        }
    }
    for n in &mut nets {
        n.cut = !n.included_pins.is_empty()
            && (!n.excluded_drivers.is_empty()
                || !n.excluded_loads.is_empty()
                || (!n.excluded_ports.is_empty() && !n.has_source));
    }
    nets.sort_by(|a, b| a.name.cmp(&b.name));

    // Capacitance and resistance of every bound net and every design net
    // the deck names, against SPEF.
    let mut keys: Vec<BitKey> = bound.iter().map(|b| b.key).collect();
    let mut seen: HashSet<BitKey> = keys.iter().copied().collect();
    for &k in rc.iter().flat_map(|c| &c.keys) {
        if seen.insert(k) {
            keys.push(k);
        }
    }
    let deck_file = (deck.source_path.as_deref())
        .and_then(|p| p.file_name())
        .map(|n| SmolStr::new(n.to_string_lossy()));
    let mut caps = Vec::new();
    for k in keys {
        let Some(r) = cap_lookup(&module.net(k.net()).name, k.single_bit()) else {
            continue;
        };
        let (s, mut d, mut deck_r) = (r.total_cap_ff, 0.0, 0.0);
        let (mut unvalued_cap, mut unvalued_res, mut first) = (false, false, None::<u32>);
        for c in comps_on(k) {
            d += c.grounded_ff + c.coupling_ff;
            deck_r += c.res_ohm;
            unvalued_cap |= c.unvalued_cap;
            unvalued_res |= c.unvalued_res;
            first = match (first, c.first_line) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
        }
        let missing_res =
            r.total_res_ohm.is_some_and(|r| r > 0.0) && !unvalued_res && deck_r == 0.0;
        let judged = s >= MIN_CAP_FF && !unvalued_cap;
        if !judged && !unvalued_cap && !missing_res {
            continue;
        }
        let status = judged.then(|| {
            if d == 0.0 {
                CapStatus::MissingCap
            } else if (s - d).abs() <= cap_tol * s {
                CapStatus::Ok
            } else if d < s {
                CapStatus::UnderExtracted
            } else {
                CapStatus::OverExtracted
            }
        });
        let x_line = bound_at
            .get(&k)
            .map(|&i| DeckLine::Instance(bound[i].x_line));
        caps.push(CapDelta {
            key: k,
            net: bit_name(module, k),
            spef_cap_ff: s,
            deck_cap_ff: judged.then_some(d),
            delta_ff: judged.then_some(s - d),
            status,
            spef_res_ohm: r.total_res_ohm,
            deck_res_ohm: (!unvalued_res).then_some(deck_r),
            missing_res,
            spef_file: r.file_name,
            spef_line: r.line,
            deck_file: deck_file.clone(),
            deck_line: first.map(DeckLine::Device).or(x_line),
        });
    }
    let missing = |c: &CapDelta| c.delta_ff.map_or(0.0, |d| d.max(0.0));
    caps.sort_by(|a, b| {
        (b.status.is_some().cmp(&a.status.is_some()))
            .then_with(|| missing(b).total_cmp(&missing(a)))
            .then_with(|| a.net.cmp(&b.net))
            .then_with(|| (a.deck_line.map(DeckLine::line)).cmp(&b.deck_line.map(DeckLine::line)))
    });

    SpiceCutReport {
        module: top,
        instances,
        unmatched_instances,
        unmatched_nodes,
        nets,
        caps,
    }
}

/// The instances of a module by plain name, and by that name in lower case.
struct InstIndex<'m> {
    exact: HashMap<Cow<'m, str>, Vec<InstanceId>>,
    lower: HashMap<String, Vec<InstanceId>>,
}

impl<'m> InstIndex<'m> {
    fn new(module: &'m Module) -> Self {
        let (mut exact, mut lower) = (HashMap::default(), HashMap::default());
        for inst in &module.instances {
            let name = plain(&inst.name);
            let ids: &mut Vec<_> = lower.entry(name.to_lowercase()).or_default();
            ids.push(inst.id);
            let ids: &mut Vec<_> = exact.entry(name).or_default();
            ids.push(inst.id);
        }
        Self { exact, lower }
    }

    /// The instance deck name `raw` stands for: as written, without a
    /// leading `X`, without `X_` or `X/`, then those three in any case. At
    /// the first step with any, several settle on the one whose cell is
    /// `subckt`, or on none.
    fn find(
        &self,
        design: &Design,
        module: &Module,
        raw: &str,
        subckt: Option<&str>,
    ) -> Option<InstanceId> {
        let name = plain(raw);
        let x = name.strip_prefix(['X', 'x']);
        let x_ = x.and_then(|r| r.strip_prefix(['_', '/']));
        let names = [Some(&*name), x, x_];
        let exact = names.iter().flatten().map(|n| self.exact.get(*n));
        let lower = names
            .iter()
            .flatten()
            .map(|n| self.lower.get(&n.to_lowercase()));
        let ids = exact.chain(lower).flatten().next()?;
        if let [id] = ids[..] {
            return Some(id);
        }
        let subckt = subckt?;
        let cell_of = |id: InstanceId| &design.module(module.instance(id).module_id).name;
        let mut same = (ids.iter().copied()).filter(|&id| cell_of(id).eq_ignore_ascii_case(subckt));
        let id = same.next()?;
        same.next().is_none().then_some(id)
    }
}

/// The design net or bit a deck node is: its full name, else the net of a
/// `net:<n>` tap, else the net on pin `pin` of an `instance:pin`.
fn resolve_node(design: &Design, module: &Module, index: &InstIndex, node: &str) -> Option<BitKey> {
    let node = plain(node);
    if let Some(k) = resolve_net_bit(module, &node) {
        return Some(k);
    }
    let (prefix, tail) = node.rsplit_once(':')?;
    if tail.bytes().all(|b| b.is_ascii_digit()) {
        return resolve_net_bit(module, prefix);
    }
    let inst = module.instance(index.find(design, module, prefix, None)?);
    let conn = pin_conn(design, inst, tail)?;
    match expand_bit_keys(module, &conn.net_ids, &conn.expr)[..] {
        [k] => Some(k),
        _ => None,
    }
}

fn pin_name<'a>(child: &'a Module, conn: &'a PortConn) -> Option<&'a str> {
    (conn.port_name.as_deref())
        .or_else(|| child.ports.get(conn.port_index).map(|p| p.name.as_str()))
}

/// The connection of pin `pin` of `inst`, by exact name, else in any case.
fn pin_conn<'i>(design: &Design, inst: &'i Instance, pin: &str) -> Option<&'i PortConn> {
    let child = design.module(inst.module_id);
    let named = |p: &str| (inst.connections.iter()).find(|c| pin_name(child, c) == Some(p));
    named(pin).or_else(|| {
        (inst.connections.iter())
            .find(|c| pin_name(child, c).is_some_and(|p| p.eq_ignore_ascii_case(pin)))
    })
}

/// A pin that carries a signal: no power pin, and on some net not a supply.
fn signal_pin(
    design: &Design,
    module: &Module,
    child: ModuleId,
    pin: &str,
    conn: &PortConn,
) -> bool {
    let supply = |n: &NetId| matches!(module.net(*n).kind, NetKind::Supply0 | NetKind::Supply1);
    design.is_effective_pg_pin(child, pin).is_none() && !conn.net_ids.iter().all(supply)
}

/// The direction pin `pin` of `child` works in; for a Liberty bus whose
/// member pins share one, theirs. `None` when nothing says.
fn pin_dir(design: &Design, child: ModuleId, pin: &str) -> Option<PortDir> {
    let m = design.module(child);
    let declared = m.find_port(pin).map_or(PortDir::InOut, |p| m.port(p).dir);
    match design.effective_pin_dir(child, pin, declared) {
        (PortDir::InOut, None) => {
            let members = bus_members(design, child, pin);
            let (_, first) = members.first()?;
            members
                .iter()
                .all(|(_, p)| p.dir == first.dir)
                .then_some(first.dir)
        }
        (dir, _) => Some(dir),
    }
}

/// The Liberty member pins `pin[i]` of bus `pin` of `child`, highest
/// index first.
fn bus_members<'d>(design: &'d Design, child: ModuleId, pin: &str) -> Vec<(i32, &'d CellPinMeta)> {
    let Some(cell) = design.cell_meta(child) else {
        return Vec::new();
    };
    let mut members: Vec<_> = (cell.pins.iter())
        .filter_map(|p| {
            let base = strip_bus_bit(&p.name, ('[', ']')).filter(|b| *b == pin)?;
            Some((p.name[base.len() + 1..p.name.len() - 1].parse().ok()?, p))
        })
        .collect();
    members.sort_by_key(|&(i, _)| Reverse(i));
    members
}

/// The Liberty input capacitance in fF `pin` of `child` puts on the bits
/// of `key` it reads through `conn`: a scalar pin's own, a bus pin's
/// members at the positions those bits take in the connection. `None`
/// without a value, or when the connection does not line up with the members.
fn pin_cap_ff(
    design: &Design,
    module: &Module,
    child: ModuleId,
    pin: &str,
    conn: &PortConn,
    key: BitKey,
) -> Option<f64> {
    let cell = design.cell_meta(child)?;
    if let Some(p) = cell.find_pin(pin) {
        return p.capacitance_pf.map(|c| c * 1e3);
    }
    let members = bus_members(design, child, pin);
    let bits = expr_bits(module, &conn.expr)?;
    if bits.len() != members.len() {
        return None;
    }
    let mut sum = None;
    for (&(net, bit), (_, member)) in bits.iter().zip(&members) {
        let b = bit.map_or(BitKey::Whole(net), |i| BitKey::Bits(net, i, i));
        if b.overlaps(key) {
            sum = Some(sum.unwrap_or(0.0) + member.capacitance_pf? * 1e3);
        }
    }
    sum
}

/// The bits of a connection, most significant first (`None` for a scalar
/// net); `None` for anything but names, constant selects and one
/// concatenation of them.
fn expr_bits(module: &Module, expr: &str) -> Option<Vec<(NetId, Option<i32>)>> {
    let e = expr.trim();
    let e = e
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .unwrap_or(e);
    let mut bits = Vec::new();
    for term in e.split(',').map(str::trim) {
        let (net, sel) = match module.find_net(term) {
            Some(n) => (n, None),
            None => {
                let (base, sel) = term.strip_suffix(']')?.rsplit_once('[')?;
                (module.find_net(base.trim_end())?, Some(sel))
            }
        };
        let declared = (module.net(net).range.as_ref()).and_then(|r| Some((r.msb?, r.lsb?)));
        let int = |s: &str| s.trim().parse::<i32>().ok();
        let (from, to) = match (sel, declared) {
            (None, None) => {
                bits.push((net, None));
                continue;
            }
            (None, Some(range)) => range,
            (Some(s), _) => match s.split_once(':') {
                Some((m, l)) => (int(m)?, int(l)?),
                None => (int(s)?, int(s)?),
            },
        };
        let step = if from >= to { -1 } else { 1 };
        let mut i = from;
        loop {
            bits.push((net, Some(i)));
            if i == to {
                break;
            }
            i += step;
        }
    }
    Some(bits)
}

/// The bits two keys share.
fn intersect(a: BitKey, b: BitKey) -> Option<BitKey> {
    match (a, b) {
        _ if !a.overlaps(b) => None,
        (BitKey::Whole(_), k) | (k, BitKey::Whole(_)) => Some(k),
        (BitKey::Bits(n, a_lo, a_hi), BitKey::Bits(_, b_lo, b_hi)) => {
            Some(BitKey::Bits(n, a_lo.max(b_lo), a_hi.min(b_hi)))
        }
    }
}

/// `name`, `name[i]` or `name[hi:lo]` of a design net or bit.
fn bit_name(module: &Module, k: BitKey) -> SmolStr {
    let name = &module.net(k.net()).name;
    match k {
        BitKey::Whole(_) => name.clone(),
        BitKey::Bits(_, lo, hi) if lo == hi => format_smolstr!("{name}[{lo}]"),
        BitKey::Bits(_, lo, hi) => format_smolstr!("{name}[{hi}:{lo}]"),
    }
}
