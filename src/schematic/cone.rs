//! Fanin / Fanout combinational logic cone traversal and `LayerId::LOGIC_CONE`
//! schematic overlay.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::ops::Range;

use sililand_core::pin_infer::{self, CellContext};

use crate::ir::{
    Design, DesignRef, InstanceId, Module, ModuleId, NetId, NetKind, PinSource, PortDir, PortId,
};
use crate::scene::{Anchor, Layer, LayerId, Point, Primitive, Rgba, Scene, SceneItem};

use super::{BitGroups, BitKey, bit_keys};

const CONE_FANIN: Rgba = Rgba::rgb(77, 208, 255);
const CONE_FANOUT: Rgba = Rgba::rgb(255, 170, 51);
const CONE_BOTH: Rgba = Rgba::rgb(208, 112, 255);
const CONE_SEQ_STOP: Rgba = Rgba::rgb(255, 96, 168);

/// Active logic-cone direction on a schematic pane (`B` / `F`).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConeDir {
    #[default]
    Off,
    Fanin,
    Fanout,
    Both,
}

impl ConeDir {
    pub fn toggle_fanin(self) -> Self {
        match self {
            Self::Off => Self::Fanin,
            Self::Fanin => Self::Off,
            Self::Fanout => Self::Both,
            Self::Both => Self::Fanout,
        }
    }

    pub fn toggle_fanout(self) -> Self {
        match self {
            Self::Off => Self::Fanout,
            Self::Fanout => Self::Off,
            Self::Fanin => Self::Both,
            Self::Both => Self::Fanin,
        }
    }

    pub fn has_fanin(self) -> bool {
        matches!(self, Self::Fanin | Self::Both)
    }

    pub fn has_fanout(self) -> bool {
        matches!(self, Self::Fanout | Self::Both)
    }

    pub fn is_active(self) -> bool {
        self != Self::Off
    }

    pub fn badge(self) -> Option<&'static str> {
        match self {
            Self::Off => None,
            Self::Fanin => Some("[Cone: In]"),
            Self::Fanout => Some("[Cone: Out]"),
            Self::Both => Some("[Cone: In+Out]"),
        }
    }
}

/// What a cone leaves out and how far it reaches. The default is the plain
/// combinational cone: every pin, any depth, ending at registers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ConeOptions {
    /// Skips scan pins: Liberty `signal_type : test_scan_*` or a scan name.
    pub exclude_scan: bool,
    /// Skips clock pins, so fanout no longer ends at the cells they clock.
    pub exclude_clock: bool,
    /// Skips reset and set pins: Liberty `clear`/`preset` or a reset name.
    pub exclude_reset: bool,
    /// Cells this many cells from the seed end the cone as `*_depth_stops`.
    pub max_depth: Option<usize>,
    /// Registers end the cone; else data passes through them like a gate.
    pub stop_at_flop: bool,
}

impl Default for ConeOptions {
    fn default() -> Self {
        Self {
            exclude_scan: false,
            exclude_clock: false,
            exclude_reset: false,
            max_depth: None,
            stop_at_flop: true,
        }
    }
}

/// Connections one direction of a cone skipped for its [`ConeOptions`]; a
/// pin with two skipped roles counts once, as a clock, else as a reset.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ConeExcluded {
    pub clock: usize,
    pub reset: usize,
    pub scan: usize,
}

/// Combinational logic cone reached from `seed` inside `module_id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConeResult {
    pub module_id: ModuleId,
    pub seed: DesignRef,
    pub dir: ConeDir,
    pub fanin_instances: HashSet<InstanceId>,
    pub fanin_ports: HashSet<PortId>,
    pub fanin_nets: HashSet<NetId>,
    pub fanin_seq_stops: HashSet<InstanceId>,
    pub fanin_depth: usize,
    pub fanout_instances: HashSet<InstanceId>,
    pub fanout_ports: HashSet<PortId>,
    pub fanout_nets: HashSet<NetId>,
    pub fanout_seq_stops: HashSet<InstanceId>,
    pub fanout_depth: usize,
    pub options: ConeOptions,
    /// Cells [`ConeOptions::max_depth`] kept out, never in `*_instances`.
    pub fanin_depth_stops: HashSet<InstanceId>,
    pub fanout_depth_stops: HashSet<InstanceId>,
    pub fanin_excluded: ConeExcluded,
    pub fanout_excluded: ConeExcluded,
    /// A connection was skipped for its pin name alone, not a Liberty role.
    pub used_name_filter: bool,
    /// An inferred direction, clock or register shaped the cone.
    pub used_inferred_hints: bool,
}

impl ConeResult {
    pub fn empty(module_id: ModuleId, seed: DesignRef, dir: ConeDir) -> Self {
        Self::empty_with_options(module_id, seed, dir, ConeOptions::default())
    }

    pub fn empty_with_options(
        module_id: ModuleId,
        seed: DesignRef,
        dir: ConeDir,
        options: ConeOptions,
    ) -> Self {
        Self {
            module_id,
            seed,
            dir,
            fanin_instances: HashSet::new(),
            fanin_ports: HashSet::new(),
            fanin_nets: HashSet::new(),
            fanin_seq_stops: HashSet::new(),
            fanin_depth: 0,
            fanout_instances: HashSet::new(),
            fanout_ports: HashSet::new(),
            fanout_nets: HashSet::new(),
            fanout_seq_stops: HashSet::new(),
            fanout_depth: 0,
            options,
            fanin_depth_stops: HashSet::new(),
            fanout_depth_stops: HashSet::new(),
            fanin_excluded: ConeExcluded::default(),
            fanout_excluded: ConeExcluded::default(),
            used_name_filter: false,
            used_inferred_hints: false,
        }
    }
}

/// What reaches a bit group through one key.
#[derive(Clone, Copy, PartialEq)]
enum Role {
    /// A signal pin of an instance.
    Cell,
    /// A clock pin of an instance; it only reads.
    Clock,
    Assign,
    Port,
}

// Lists of [`Graph::lists`]: by bit group, then by instance or assign.
const DRIVERS: usize = 0;
const LOADS: usize = 1;
const CLOCKS: usize = 2;
const WRITERS: usize = 3;
const READERS: usize = 4;
const SOURCES: usize = 5;
const SINKS: usize = 6;
const CELL_OUT: usize = 7;
const CELL_IN: usize = 8;
const ASSIGN_OUT: usize = 9;
const ASSIGN_IN: usize = 10;

// Flags of each link of DRIVERS, LOADS, CLOCKS, CELL_OUT and CELL_IN: the
// pin's Liberty (or LEF) roles, the roles only its name gives, and whether
// its direction or clock is inferred.
const ROLE_RESET: u8 = 1;
const ROLE_SCAN: u8 = 1 << 1;
const ROLE_CLOCK: u8 = 1 << 2;
const NAME_RESET: u8 = 1 << 3;
const NAME_SCAN: u8 = 1 << 4;
const INFERRED_DIR: u8 = 1 << 5;
const INFERRED_CLK: u8 = 1 << 6;

/// Item offsets of a [`Csr`]: `u32` below 2^32 links, else `usize`.
enum Offsets {
    U32(Vec<u32>),
    Usize(Vec<usize>),
}

/// Lists by index `i`: `items[start[i]..start[i + 1]]`. Without items it
/// keeps no offsets and every list is empty.
struct Csr {
    start: Offsets,
    items: Vec<u32>,
    /// Each item's flags where the lists keep them, else empty.
    flags: Vec<u8>,
}

impl Csr {
    /// Lists of `counts[i + 1]` slots each (`counts[0]` is 0) for
    /// [`Self::push`] to fill, then [`Self::restore`].
    fn sized(counts: Vec<usize>, flagged: bool) -> Self {
        let wide = u32::try_from(counts.iter().sum::<usize>()).is_err();
        Self::sized_as(counts, wide, flagged)
    }

    fn sized_as(mut start: Vec<usize>, wide: bool, flagged: bool) -> Self {
        let mut total = 0;
        for s in &mut start {
            total += *s;
            *s = total;
        }
        let start = match () {
            _ if total == 0 => Offsets::U32(Vec::new()),
            _ if wide => Offsets::Usize(start),
            _ => Offsets::U32(start.into_iter().map(|s| s as u32).collect()),
        };
        Self {
            start,
            items: vec![0; total],
            flags: if flagged { vec![0; total] } else { Vec::new() },
        }
    }

    /// Writes `x` into the next free slot of list `i`; its offset moves on.
    fn push(&mut self, i: usize, x: u32, flags: u8) {
        let at = match &mut self.start {
            Offsets::U32(s) => {
                let at = s[i] as usize;
                s[i] += 1;
                at
            }
            Offsets::Usize(s) => {
                let at = s[i];
                s[i] += 1;
                at
            }
        };
        self.items[at] = x;
        if let Some(f) = self.flags.get_mut(at) {
            *f = flags;
        }
    }

    /// After every push list `i`'s offset is where list `i + 1` starts:
    /// moves the offsets back one slot.
    fn restore(&mut self) {
        fn shift<T: Copy + Default>(s: &mut [T]) {
            if let Some(last) = s.len().checked_sub(1) {
                s.copy_within(..last, 1);
                s[0] = T::default();
            }
        }
        match &mut self.start {
            Offsets::U32(s) => shift(s),
            Offsets::Usize(s) => shift(s),
        }
    }

    fn range(&self, i: usize) -> Range<usize> {
        match &self.start {
            _ if self.items.is_empty() => 0..0,
            Offsets::U32(s) => s[i] as usize..s[i + 1] as usize,
            Offsets::Usize(s) => s[i]..s[i + 1],
        }
    }

    fn get(&self, i: usize) -> &[u32] {
        &self.items[self.range(i)]
    }

    /// List `i` with each item's flags, of a list that keeps them.
    fn flagged(&self, i: usize) -> impl Iterator<Item = (u32, u8)> + '_ {
        let range = self.range(i);
        let flags = &self.flags[range.clone()];
        self.items[range].iter().copied().zip(flags.iter().copied())
    }
}

/// `(role, owner, drives, reads, key, flags)` of one signal connection.
type End = (Role, u32, bool, bool, BitKey, u8);

/// Calls `f(list, index, item, flags)` for each link of `ends`, in their
/// order: the group to its owner and, for a cell or assign, the owner to the
/// group.
fn each_link(ends: &[End], groups: &BitGroups, mut f: impl FnMut(usize, usize, u32, u8)) {
    for &(role, owner, drives, reads, key, flags) in ends {
        for (on, drive) in [(drives, true), (reads, false)] {
            if !on {
                continue;
            }
            let (by_group, by_owner) = match (role, drive) {
                (Role::Cell, true) => (DRIVERS, Some(CELL_OUT)),
                (Role::Cell, false) => (LOADS, Some(CELL_IN)),
                (Role::Clock, _) => (CLOCKS, None),
                (Role::Assign, true) => (WRITERS, Some(ASSIGN_OUT)),
                (Role::Assign, false) => (READERS, Some(ASSIGN_IN)),
                (Role::Port, true) => (SOURCES, None),
                (Role::Port, false) => (SINKS, None),
            };
            groups.each(key, drive, |g| {
                f(by_group, g, owner, flags);
                if let Some(list) = by_owner {
                    f(list, owner as usize, gid(g), flags);
                }
            });
        }
    }
}

/// Bit group `g` as a list item.
fn gid(g: usize) -> u32 {
    u32::try_from(g).expect("fewer than 2^32 bit groups")
}

/// Connectivity of one module by bit group, so a cone follows only the bits
/// a connection carries. It holds no borrow of the module: build it once
/// and walk it from any seed with the same module; the walk scratch is kept.
pub(crate) struct Graph {
    groups: BitGroups,
    /// Each instance's state: 0 none, 1 declared or Liberty, 2 inferred.
    seq_state: Vec<u8>,
    lists: [Csr; 11],
    /// The clock links of each instance that has any, by instance.
    clocked: Vec<Clocked>,
    /// A walk's mark on each group, instance and assign; distances count
    /// only where the mark is `epoch`.
    epoch: u32,
    group_mark: Vec<u32>,
    dist: Vec<u32>,
    cell_mark: Vec<u32>,
    assign_mark: Vec<u32>,
    /// Scratch of a walk: its start groups and its queue.
    starts: Vec<u32>,
    queue: VecDeque<(usize, u32)>,
}

impl Graph {
    pub(crate) fn new(design: &Design, module: &Module) -> Self {
        let id = |i: usize| u32::try_from(i).expect("fewer than 2^32 instances");
        let mut ends: Vec<End> = Vec::new();
        let mut nets_of: Vec<NetId> = Vec::new();
        let mut push = |role, owner: usize, drives, reads, flags, nets: &[NetId], expr: &str| {
            let owner = id(owner);
            // One scalar net is carried whole: there is no select to read.
            if let [n] = *nets
                && !module.net(n).is_bus()
            {
                if is_signal(module, n) {
                    ends.push((role, owner, drives, reads, BitKey::Whole(n), flags));
                }
                return;
            }
            nets_of.clear();
            nets_of.extend(nets.iter().copied().filter(|&n| is_signal(module, n)));
            nets_of.sort_unstable();
            nets_of.dedup();
            let keys = bit_keys(module, &nets_of, expr);
            let whole = if keys.is_empty() { &nets_of[..] } else { &[] };
            let keys = whole.iter().map(|&n| BitKey::Whole(n)).chain(keys);
            ends.extend(keys.map(|k| (role, owner, drives, reads, k, flags)));
        };
        // Each child's pins, worked out once; pin names read in the context
        // of their cell, also without `--infer-pins`.
        let cells = pin_infer::leaf_cells(design);
        let mut contexts = BTreeMap::new();
        let mut children: Vec<Option<Child>> = vec![None; design.modules.len()];
        let mut seq_state = Vec::with_capacity(module.instances.len());
        for (i, inst) in module.instances.iter().enumerate() {
            let child = children[inst.module_id.index()].get_or_insert_with(|| {
                let name = &design.module(inst.module_id).name;
                let ctx = cells.get(name).map(|modules| {
                    *(contexts.entry(name))
                        .or_insert_with(|| pin_infer::cell_context(design, modules))
                });
                Child::new(design, inst.module_id, ctx)
            });
            seq_state.push(child.seq_state);
            for conn in &inst.connections {
                let port = match &conn.port_name {
                    Some(name) => child.by_name.get(name.as_str()).copied(),
                    None => (conn.port_index < child.pins.len()).then_some(conn.port_index),
                };
                let pin = match (port, &conn.port_name) {
                    (Some(k), _) => child.pins[k],
                    (None, Some(name)) => child.pin(design, inst.module_id, name, PortDir::InOut),
                    (None, None) => PinRole::default(),
                };
                // Power pins never carry logic, whether or not they are drawn.
                if pin.pg {
                    continue;
                }
                let (nets, expr) = (&conn.net_ids, &conn.expr);
                if pin.flags & ROLE_CLOCK != 0 {
                    push(Role::Clock, i, false, true, pin.flags, nets, expr);
                    continue;
                }
                let (drives, reads) = (pin.dir != PortDir::Input, pin.dir != PortDir::Output);
                push(Role::Cell, i, drives, reads, pin.flags, nets, expr);
            }
        }
        for (k, a) in module.assigns.iter().enumerate() {
            push(Role::Assign, k, true, false, 0, &a.lhs_nets, &a.lhs_expr);
            push(Role::Assign, k, false, true, 0, &a.rhs_nets, &a.rhs_expr);
        }
        for port in &module.ports {
            if let Some(net) = port_net(module, port.id) {
                let (drives, reads) = (port.dir != PortDir::Output, port.dir != PortDir::Input);
                push(
                    Role::Port,
                    port.id.index(),
                    drives,
                    reads,
                    0,
                    &[net],
                    &port.name,
                );
            }
        }
        let groups = BitGroups::new(module.nets.len(), ends.iter().map(|e| e.4));
        let len = |list: usize| match list {
            CELL_OUT | CELL_IN => module.instances.len(),
            ASSIGN_OUT | ASSIGN_IN => module.assigns.len(),
            _ => groups.len(),
        };
        // Two passes over `ends`: count each list's links, then write them.
        let mut counts: [Vec<usize>; 11] = std::array::from_fn(|list| vec![0; len(list) + 1]);
        each_link(&ends, &groups, |list, i, _, _| counts[list][i + 1] += 1);
        let mut lists: [Csr; 11] = std::array::from_fn(|list| {
            let flagged = matches!(list, DRIVERS | LOADS | CLOCKS | CELL_OUT | CELL_IN);
            Csr::sized(std::mem::take(&mut counts[list]), flagged)
        });
        // Cells are pushed in instance order, so `clocked` comes out sorted.
        let mut clocked: Vec<Clocked> = Vec::new();
        each_link(&ends, &groups, |list, i, x, flags| {
            lists[list].push(i, x, flags);
            if list != CLOCKS {
                return;
            }
            if clocked.last().is_none_or(|c| c.inst != x) {
                clocked.push(Clocked {
                    inst: x,
                    ..Clocked::default()
                });
            }
            if let Some(c) = clocked.last_mut() {
                c.clocks += 1;
                c.scan_clocks += usize::from(flags & (ROLE_SCAN | NAME_SCAN) != 0);
                c.inferred |= flags & INFERRED_CLK != 0;
                c.name_scan |= flags & NAME_SCAN != 0;
            }
        });
        drop(ends);
        lists.iter_mut().for_each(Csr::restore);
        Self {
            group_mark: vec![0; groups.len()],
            dist: vec![0; groups.len()],
            cell_mark: vec![0; module.instances.len()],
            assign_mark: vec![0; module.assigns.len()],
            epoch: 0,
            groups,
            seq_state,
            lists,
            clocked,
            starts: Vec::new(),
            queue: VecDeque::new(),
        }
    }

    /// The cone of `seed`, an instance, port or net of `module` (the module
    /// the graph was built from), in `dir` without the pins and depths
    /// `options` name; no walk before it changes this one.
    pub(crate) fn cone_with_options(
        &mut self,
        module: &Module,
        module_id: ModuleId,
        seed: DesignRef,
        dir: ConeDir,
        options: ConeOptions,
    ) -> ConeResult {
        self.cone_with_options_bit(module, module_id, seed, None, dir, options)
    }

    /// [`Self::cone_with_options`] starting a port or net `seed` only from
    /// the groups of `seed_bit`, a key of its net.
    pub(crate) fn cone_with_options_bit(
        &mut self,
        module: &Module,
        module_id: ModuleId,
        seed: DesignRef,
        seed_bit: Option<BitKey>,
        dir: ConeDir,
        options: ConeOptions,
    ) -> ConeResult {
        let mut res = ConeResult::empty_with_options(module_id, seed, dir, options);
        if dir.has_fanin() {
            let w = self.walk(module, (seed, seed_bit), false, &options);
            res.used_name_filter |= w.name_filter;
            res.used_inferred_hints |= w.inferred;
            res.fanin_instances = w.instances;
            res.fanin_ports = w.ports;
            res.fanin_nets = w.nets;
            res.fanin_seq_stops = w.seq_stops;
            res.fanin_depth = w.depth;
            res.fanin_depth_stops = w.depth_stops;
            res.fanin_excluded = w.excluded;
        }
        if dir.has_fanout() {
            let w = self.walk(module, (seed, seed_bit), true, &options);
            res.used_name_filter |= w.name_filter;
            res.used_inferred_hints |= w.inferred;
            res.fanout_instances = w.instances;
            res.fanout_ports = w.ports;
            res.fanout_nets = w.nets;
            res.fanout_seq_stops = w.seq_stops;
            res.fanout_depth = w.depth;
            res.fanout_depth_stops = w.depth_stops;
            res.fanout_excluded = w.excluded;
        }
        res
    }

    /// Sets `starts` to the groups a cone in direction `fanout` starts
    /// from, at depth 0, and returns its walk with what the seed skipped.
    fn seed_groups(
        &mut self,
        module: &Module,
        (seed, bit): (DesignRef, Option<BitKey>),
        fanout: bool,
        opts: &ConeOptions,
    ) -> Walk {
        let mut w = Walk::default();
        let out = &mut self.starts;
        out.clear();
        let groups = &self.groups;
        let key = |net: NetId| bit.filter(|b| b.net() == net).unwrap_or(BitKey::Whole(net));
        match seed {
            DesignRef::Instance(_, id) => {
                let list = if fanout { CELL_OUT } else { CELL_IN };
                for (g, flags) in self.lists[list].flagged(id.index()) {
                    if !w.skips(flags, opts) {
                        w.inferred |= flags & INFERRED_DIR != 0;
                        out.push(g);
                    }
                }
                // Its clock inputs never start a fanin; they count as skipped.
                let at = self.clocked.binary_search_by_key(&id.0, |c| c.inst);
                if let Ok(at) = at {
                    let c = &self.clocked[at];
                    w.inferred |= c.inferred;
                    if !fanout && opts.exclude_clock {
                        w.excluded.clock += c.clocks;
                    } else if !fanout && opts.exclude_scan && c.scan_clocks > 0 {
                        w.excluded.scan += c.scan_clocks;
                        w.name_filter |= c.name_scan;
                    }
                }
            }
            DesignRef::Port(_, id) => {
                let dir = module.port(id).dir;
                let starts = dir == PortDir::InOut || (dir == PortDir::Input) == fanout;
                if let Some(net) = port_net(module, id).filter(|_| starts) {
                    groups.each(key(net), fanout, |g| out.push(gid(g)));
                }
            }
            DesignRef::Net(_, id) if is_signal(module, id) => match key(id) {
                BitKey::Whole(_) => out.extend(groups.of_net(id).map(gid)),
                bits => groups.each(bits, fanout, |g| out.push(gid(g))),
            },
            _ => {}
        }
        w
    }

    /// 0-1 BFS from `seed`: assigns cost 0, combinational cells 1, and
    /// sequential cells stop the cone without adding depth (or, unless
    /// `stop_at_flop`, cost 1 like the rest). Skipped pins are not followed.
    fn walk(
        &mut self,
        module: &Module,
        seed: (DesignRef, Option<BitKey>),
        fanout: bool,
        opts: &ConeOptions,
    ) -> Walk {
        let mut w = self.seed_groups(module, seed, fanout, opts);
        self.epoch = self.epoch.wrapping_add(1);
        if self.epoch == 0 {
            for marks in [
                &mut self.group_mark,
                &mut self.cell_mark,
                &mut self.assign_mark,
            ] {
                marks.fill(0);
            }
            self.epoch = 1;
        }
        let Self {
            groups,
            seq_state,
            lists,
            clocked: _,
            epoch,
            group_mark,
            dist,
            cell_mark,
            assign_mark,
            starts,
            queue,
        } = self;
        let epoch = *epoch;
        // Sets group `g` to depth `d` when that is nearer than before.
        let mut nearer = |g: usize, d: u32, dist: &mut [u32]| {
            let near = group_mark[g] != epoch || d < dist[g];
            if near {
                group_mark[g] = epoch;
                dist[g] = d;
            }
            near
        };
        queue.clear();
        for &g in starts.iter() {
            if nearer(g as usize, 0, dist) {
                queue.push_back((g as usize, 0));
            }
        }
        let (ports, assigns, cells, assign_next, cell_next) = if fanout {
            (SINKS, READERS, LOADS, ASSIGN_OUT, CELL_OUT)
        } else {
            (SOURCES, WRITERS, DRIVERS, ASSIGN_IN, CELL_IN)
        };
        while let Some((g, d)) = queue.pop_front() {
            if d != dist[g] {
                continue;
            }
            w.nets.insert(groups.net(g));
            w.ports
                .extend(lists[ports].get(g).iter().map(|&p| PortId(p)));
            for &k in lists[assigns].get(g) {
                if std::mem::replace(&mut assign_mark[k as usize], epoch) == epoch {
                    continue;
                }
                for &m in lists[assign_next].get(k as usize) {
                    if nearer(m as usize, d, dist) {
                        queue.push_front((m as usize, d));
                    }
                }
            }
            // A clock pin ends the cone at its cell, sequential or not.
            if fanout {
                for (u, flags) in lists[CLOCKS].flagged(g) {
                    if w.skips(flags, opts) || w.past_depth(u, d, opts) {
                        continue;
                    }
                    w.inferred |= flags & INFERRED_CLK != 0;
                    let state = seq_state[u as usize];
                    w.reach(u, state != 0, state);
                }
            }
            for (u, flags) in lists[cells].flagged(g) {
                if w.skips(flags, opts) {
                    continue;
                }
                w.inferred |= flags & INFERRED_DIR != 0;
                if w.past_depth(u, d, opts) {
                    continue;
                }
                let state = seq_state[u as usize];
                let stops = state != 0 && opts.stop_at_flop;
                w.reach(u, stops, state);
                if stops || std::mem::replace(&mut cell_mark[u as usize], epoch) == epoch {
                    continue;
                }
                let nd = d.checked_add(1).expect("cone depth below 2^32");
                w.depth = w.depth.max(nd as usize);
                for (m, flags) in lists[cell_next].flagged(u as usize) {
                    if w.skips(flags, opts) {
                        continue;
                    }
                    w.inferred |= flags & INFERRED_DIR != 0;
                    if nearer(m as usize, nd, dist) {
                        queue.push_back((m as usize, nd));
                    }
                }
            }
        }
        w
    }
}

/// How one pin of a child joins a cone.
#[derive(Clone, Copy)]
struct PinRole {
    dir: PortDir,
    pg: bool,
    flags: u8,
}

impl Default for PinRole {
    fn default() -> Self {
        Self {
            dir: PortDir::InOut,
            pg: false,
            flags: 0,
        }
    }
}

/// A child module's pins as a cone reads them.
#[derive(Clone)]
struct Child<'a> {
    /// Port by name; the first of a repeated name wins.
    by_name: foldhash::HashMap<&'a str, usize>,
    /// By port.
    pins: Vec<PinRole>,
    seq_state: u8,
    /// What its cell name and pins say, for a leaf that is no built-in gate.
    ctx: Option<CellContext>,
}

impl<'a> Child<'a> {
    fn new(design: &'a Design, id: ModuleId, ctx: Option<CellContext>) -> Self {
        let child = design.module(id);
        let mut by_name =
            foldhash::HashMap::with_capacity_and_hasher(child.ports.len(), Default::default());
        for (k, p) in child.ports.iter().enumerate() {
            by_name.entry(p.name.as_str()).or_insert(k);
        }
        let mut this = Self {
            by_name,
            pins: Vec::with_capacity(child.ports.len()),
            seq_state: match design.effective_seq(id) {
                None => 0,
                Some((_, PinSource::Inferred)) => 2,
                Some(_) => 1,
            },
            ctx,
        };
        for p in &child.ports {
            let pin = this.pin(design, id, &p.name, p.dir);
            this.pins.push(pin);
        }
        this
    }

    /// Pin `name` (declared `dir`) of this child `id`: its direction and
    /// power, clock and inferred flags as [`Design`]'s `effective_*` give
    /// them, and the reset and scan roles Liberty or else its name gives.
    fn pin(&self, design: &Design, id: ModuleId, name: &str, dir: PortDir) -> PinRole {
        let (dir, from) = design.effective_pin_dir(id, name, dir);
        let roles = design.effective_pin_roles(id, name);
        let named = self.ctx.and_then(|c| c.classify_pin(name));
        let liberty = Some(PinSource::Liberty);
        let name_reset = roles.reset.is_some() || named.as_ref().is_some_and(|h| h.is_reset);
        let name_scan = roles.scan.is_some() || named.as_ref().is_some_and(|h| h.is_scan);
        let flags = [
            (from == Some(PinSource::Inferred), INFERRED_DIR),
            (roles.clock.is_some(), ROLE_CLOCK),
            (roles.clock == Some(PinSource::Inferred), INFERRED_CLK),
            (roles.reset == liberty, ROLE_RESET),
            (roles.scan == liberty, ROLE_SCAN),
            (roles.reset != liberty && name_reset, NAME_RESET),
            (roles.scan != liberty && name_scan, NAME_SCAN),
        ];
        PinRole {
            dir,
            pg: roles.pg.is_some(),
            flags: (flags.iter()).fold(0, |all, &(on, flag)| if on { all | flag } else { all }),
        }
    }
}

/// The clock links of one instance, for a cone seeded on it.
#[derive(Default)]
struct Clocked {
    inst: u32,
    clocks: usize,
    /// Of `clocks`, those also scan pins.
    scan_clocks: usize,
    /// Some clock is inferred; some is a scan pin only by its name.
    inferred: bool,
    name_scan: bool,
}

fn port_net(module: &Module, id: PortId) -> Option<NetId> {
    let port = module.port(id);
    port.net_id.or_else(|| module.find_net(&port.name))
}

/// False for an internal `supply0` / `supply1` net (a tie-off, not logic).
fn is_signal(module: &Module, id: NetId) -> bool {
    let net = module.net(id);
    net.is_port || !matches!(net.kind, NetKind::Supply0 | NetKind::Supply1)
}

/// One direction of a cone.
#[derive(Default)]
struct Walk {
    instances: HashSet<InstanceId>,
    ports: HashSet<PortId>,
    nets: HashSet<NetId>,
    seq_stops: HashSet<InstanceId>,
    depth: usize,
    depth_stops: HashSet<InstanceId>,
    excluded: ConeExcluded,
    name_filter: bool,
    inferred: bool,
}

impl Walk {
    /// Adds cell `u`, a sequential stop when `stops` (an inferred one when
    /// its `state` is 2).
    fn reach(&mut self, u: u32, stops: bool, state: u8) {
        let id = InstanceId(u);
        self.instances.insert(id);
        if stops {
            self.seq_stops.insert(id);
            self.inferred |= state == 2;
        }
    }

    /// Whether cell `u` at depth `d` lies past `max_depth`; it is kept as
    /// a depth stop unless the cone already holds it.
    fn past_depth(&mut self, u: u32, d: u32, opts: &ConeOptions) -> bool {
        let past = opts.max_depth.is_some_and(|m| d as usize >= m);
        if past && !self.instances.contains(&InstanceId(u)) {
            self.depth_stops.insert(InstanceId(u));
        }
        past
    }

    /// Whether `opts` skip a link with `flags`; counts it once, as a clock,
    /// else a reset, else a scan pin, and notes a skip by name alone.
    fn skips(&mut self, flags: u8, opts: &ConeOptions) -> bool {
        let (count, by_name) = if opts.exclude_clock && flags & ROLE_CLOCK != 0 {
            (&mut self.excluded.clock, false)
        } else if opts.exclude_reset && flags & (ROLE_RESET | NAME_RESET) != 0 {
            (&mut self.excluded.reset, flags & ROLE_RESET == 0)
        } else if opts.exclude_scan && flags & (ROLE_SCAN | NAME_SCAN) != 0 {
            (&mut self.excluded.scan, flags & ROLE_SCAN == 0)
        } else {
            return false;
        };
        *count += 1;
        self.name_filter |= by_name;
        true
    }
}

/// Computes the combinational fanin and/or fanout cone of `seed` inside
/// `module_id`. Power pins and internal supply nets never join a cone, and
/// a connection carrying some bits of a bus reaches only those bits.
pub fn compute_cone(
    design: &Design,
    module_id: ModuleId,
    seed: DesignRef,
    dir: ConeDir,
    show_pg: bool,
) -> ConeResult {
    let options = ConeOptions::default();
    compute_cone_with_options(design, module_id, seed, dir, show_pg, options)
}

/// [`compute_cone`] leaving out the pins and depths `options` name.
pub fn compute_cone_with_options(
    design: &Design,
    module_id: ModuleId,
    seed: DesignRef,
    dir: ConeDir,
    _show_pg: bool,
    options: ConeOptions,
) -> ConeResult {
    compute_cone_with_options_bit(design, module_id, seed, None, dir, options)
}

/// [`compute_cone_with_options`] starting a port or net `seed` only from the
/// bits of `seed_bit` (`instr[28]` of `instr`) when it keys the seed's net.
pub fn compute_cone_with_options_bit(
    design: &Design,
    module_id: ModuleId,
    seed: DesignRef,
    seed_bit: Option<BitKey>,
    dir: ConeDir,
    options: ConeOptions,
) -> ConeResult {
    let in_module = match seed {
        DesignRef::Instance(m, _) | DesignRef::Port(m, _) | DesignRef::Net(m, _) => m == module_id,
        _ => false,
    };
    if !dir.is_active() || !in_module {
        return ConeResult::empty_with_options(module_id, seed, dir, options);
    }
    let module = design.module(module_id);
    Graph::new(design, module)
        .cone_with_options_bit(module, module_id, seed, seed_bit, dir, options)
}

/// Removes any `LayerId::LOGIC_CONE` overlay layer and its items from `scene`.
pub fn strip_cone_overlay(scene: &mut Scene) {
    scene.items.retain(|it| it.layer != LayerId::LOGIC_CONE);
    scene.layers.retain(|l| l.id != LayerId::LOGIC_CONE);
}

/// Draws `cone` onto `LayerId::LOGIC_CONE`: a frame around each visible block
/// or port in the cone (doubled and tagged `[FF]` at a sequential stop) and a
/// bold copy of each visible wire. None of it is selectable, and the scene
/// bounds stay as they are.
pub fn apply_cone_overlay(scene: &mut Scene, cone: &ConeResult) {
    strip_cone_overlay(scene);
    apply_cone_overlay_clean(scene, cone);
}

/// [`apply_cone_overlay`] on a scene that has no cone layer.
pub(crate) fn apply_cone_overlay_clean(scene: &mut Scene, cone: &ConeResult) {
    if !cone.dir.is_active() || scene.module_id != cone.module_id {
        return;
    }
    let color = match cone.dir {
        ConeDir::Fanin => CONE_FANIN,
        ConeDir::Fanout => CONE_FANOUT,
        ConeDir::Both | ConeDir::Off => CONE_BOTH,
    };
    let tint = |fanin: bool, fanout: bool| match (fanin, fanout) {
        (true, true) => Some(CONE_BOTH),
        (true, false) => Some(CONE_FANIN),
        (false, true) => Some(CONE_FANOUT),
        (false, false) => None,
    };
    let mut prims = Vec::new();
    let layers = scene.layer_lookup();
    for it in scene.items.iter().filter(|it| layers.visible(it.layer)) {
        match (it.layer, it.design_ref, &it.primitive) {
            (
                LayerId::WIRES | LayerId::BUSES,
                Some(DesignRef::Net(_, n)),
                Primitive::Polyline { points, .. },
            ) => {
                if let Some(stroke) =
                    tint(cone.fanin_nets.contains(&n), cone.fanout_nets.contains(&n))
                {
                    prims.push(Primitive::Polyline {
                        points: points.clone(),
                        is_bus: true,
                        stroke,
                    });
                }
            }
            (LayerId::BLOCKS | LayerId::PORTS, Some(r), _) => {
                let (fanin, fanout, seq) = match r {
                    DesignRef::Instance(_, id) => (
                        cone.fanin_instances.contains(&id),
                        cone.fanout_instances.contains(&id),
                        cone.fanin_seq_stops.contains(&id) || cone.fanout_seq_stops.contains(&id),
                    ),
                    DesignRef::Port(_, id) => (
                        cone.fanin_ports.contains(&id),
                        cone.fanout_ports.contains(&id),
                        false,
                    ),
                    DesignRef::Net(_, id) => (
                        cone.fanin_nets.contains(&id),
                        cone.fanout_nets.contains(&id),
                        false,
                    ),
                    _ => continue,
                };
                let (Some(stroke), Some(b)) = (tint(fanin, fanout), it.try_bounds()) else {
                    continue;
                };
                prims.push(Primitive::Rect {
                    min: Point::new(b.min_x, b.min_y),
                    max: Point::new(b.max_x, b.max_y),
                    fill: None,
                    stroke,
                    double_border: seq,
                });
                if seq {
                    prims.push(Primitive::Label {
                        pos: Point::new(b.max_x, b.min_y),
                        text: "[FF]".into(),
                        anchor: Anchor::Right,
                        color: CONE_SEQ_STOP,
                    });
                }
            }
            _ => {}
        }
    }
    let z_order = 910i32.max(scene.max_base_z().saturating_add(15));
    scene.layers.push(Layer {
        id: LayerId::LOGIC_CONE,
        name: "LogicCone".into(),
        z_order,
        visible: true,
        color,
        opacity: 255,
    });
    scene
        .items
        .extend(prims.into_iter().map(|primitive| SceneItem {
            layer: LayerId::LOGIC_CONE,
            design_ref: None,
            primitive,
        }));
}

#[cfg(test)]
mod tests {
    use crate::verilog::parse_verilog_str;

    use super::*;

    /// `len` lists of `pairs` `(index, item)`, pushed in order.
    fn csr(len: usize, pairs: &[(usize, u32)], wide: bool) -> Csr {
        let mut counts = vec![0; len + 1];
        for &(i, _) in pairs {
            counts[i + 1] += 1;
        }
        let mut csr = Csr::sized_as(counts, wide, false);
        for &(i, x) in pairs {
            csr.push(i, x, 0);
        }
        csr.restore();
        csr
    }

    fn widen(csr: &mut Csr) {
        if let Offsets::U32(s) = &csr.start {
            csr.start = Offsets::Usize(s.iter().map(|&x| x as usize).collect());
        }
    }

    #[test]
    fn csr_lists_read_the_same_through_narrow_and_wide_offsets() {
        let pairs = [(2, 7), (0, 1), (2, 5), (3, 9), (0, 4), (2, 6)];
        let want: [&[u32]; 5] = [&[1, 4], &[], &[7, 5, 6], &[9], &[]];
        for wide in [false, true] {
            let c = csr(5, &pairs, wide);
            assert_eq!(matches!(c.start, Offsets::Usize(_)), wide);
            for (i, list) in want.iter().enumerate() {
                assert_eq!(c.get(i), *list, "list {i}, wide {wide}");
            }
        }
        // The automatic choice stays narrow below 2^32 links.
        assert!(matches!(
            Csr::sized(vec![0, 2, 1], false).start,
            Offsets::U32(_)
        ));
    }

    #[test]
    fn csr_without_items_keeps_no_offsets() {
        for wide in [false, true] {
            let c = csr(4, &[], wide);
            assert!(matches!(&c.start, Offsets::U32(s) if s.is_empty()));
            assert!((0..4).all(|i| c.get(i).is_empty()));
        }
    }

    #[test]
    fn unsplit_bit_groups_answer_every_accessor() {
        let keys = [BitKey::Whole(NetId(0)), BitKey::Whole(NetId(2))];
        let groups = BitGroups::new(3, keys.into_iter());
        assert!(groups.start.is_empty() && groups.bound_start.is_empty());
        assert_eq!(groups.len(), 3);
        for n in 0..3 {
            assert_eq!(groups.of_net(NetId(n)), n as usize..n as usize + 1);
            assert_eq!(groups.net(n as usize), NetId(n));
            for drive in [true, false] {
                let mut out = Vec::new();
                groups.each(BitKey::Whole(NetId(n)), drive, |g| out.push(g));
                assert_eq!(out, [n as usize]);
            }
        }
        assert_eq!(BitGroups::new(0, std::iter::empty()).len(), 0);
    }

    const SRC: &str = "
        module s(input a, input b, output y);
          wire n;
          and g1(n, a, b);
          not g2(y, n);
        endmodule
        module top(input a, input b, input [3:0] d, output y, output [1:0] q);
          wire n1, n2;
          and g1(n1, a, b);
          or g2(n2, n1, d[0]);
          not g3(y, n2);
          assign q = d[2:1];
        endmodule
    ";

    /// Every cone of every seed of `module`, through `graph`.
    fn all_cones(graph: &mut Graph, module: &Module, m: ModuleId) -> Vec<ConeResult> {
        let seeds = (module
            .instances
            .iter()
            .map(|i| DesignRef::Instance(m, i.id)))
        .chain(module.ports.iter().map(|p| DesignRef::Port(m, p.id)))
        .chain(module.nets.iter().map(|n| DesignRef::Net(m, n.id)));
        seeds
            .map(|seed| {
                graph.cone_with_options(module, m, seed, ConeDir::Both, ConeOptions::default())
            })
            .collect()
    }

    #[test]
    fn graph_cones_are_the_same_through_wide_offsets() {
        let design = parse_verilog_str(SRC, "g3a.v", None).unwrap();
        for (name, unsplit) in [("s", true), ("top", false)] {
            let m = design.find_module(name).unwrap();
            let module = design.module(m);
            let mut graph = Graph::new(&design, module);
            assert_eq!(graph.groups.start.is_empty(), unsplit, "{name}");
            if unsplit {
                // No assign in `s`: those lists keep no offsets.
                assert!(graph.lists[ASSIGN_IN].items.is_empty());
                assert!(matches!(&graph.lists[ASSIGN_IN].start, Offsets::U32(s) if s.is_empty()));
            }
            let narrow = all_cones(&mut graph, module, m);
            graph.lists.iter_mut().for_each(widen);
            assert_eq!(all_cones(&mut graph, module, m), narrow, "{name}");
            let fresh: Vec<ConeResult> = (narrow.iter())
                .map(|c| compute_cone(&design, m, c.seed, ConeDir::Both, false))
                .collect();
            assert_eq!(fresh, narrow, "{name}: a reused graph walks as a new one");
        }
        let m = design.find_module("s").unwrap();
        let module = design.module(m);
        let a = DesignRef::Port(m, module.find_port("a").unwrap());
        let out = compute_cone(&design, m, a, ConeDir::Fanout, false);
        let g = |name| module.instances.iter().find(|i| i.name == name).unwrap().id;
        assert_eq!(out.fanout_instances, HashSet::from([g("g1"), g("g2")]));
        assert_eq!(out.fanout_depth, 2);
        let n = |name| module.find_net(name).unwrap();
        assert_eq!(out.fanout_nets, HashSet::from([n("a"), n("n"), n("y")]));
    }

    const SEQ_LIB: &str = r#"library (t) {
      cell (DFFR) {
        ff (IQ, IQN) { clocked_on : "CK" ; next_state : "D" ; clear : "!RN" ; }
        pin (CK) { direction : input ; clock : true ; }
        pin (D) { direction : input ; }
        pin (RN) { direction : input ; }
        pin (SE) { direction : input ; }
        pin (Q) { direction : output ; function : "IQ" ; }
      }
      cell (INV) {
        pin (A) { direction : input ; }
        pin (Y) { direction : output ; function : "!A" ; }
      }
    }"#;

    const SEQ_SRC: &str = "module r(input a, input ck, input rn, output y);
      wire q, n1, n2;
      INV g1 (.A(a), .Y(n1));
      DFFR f (.CK(ck), .D(n1), .RN(rn), .SE(q), .Q(q));
      INV g2 (.A(q), .Y(n2));
      assign y = n2;
    endmodule";

    #[test]
    fn options_walk_a_reused_graph_as_a_fresh_one() {
        let lib = crate::liberty::parse_liberty_str(SEQ_LIB, "t").unwrap();
        let design = parse_verilog_str(SEQ_SRC, "r.v", Some(std::sync::Arc::new(lib))).unwrap();
        let m = design.find_module("r").unwrap();
        let module = design.module(m);
        let base = ConeOptions::default();
        let all = [
            base,
            ConeOptions {
                exclude_clock: true,
                ..base
            },
            ConeOptions {
                exclude_reset: true,
                ..base
            },
            ConeOptions {
                exclude_scan: true,
                ..base
            },
            ConeOptions {
                max_depth: Some(0),
                ..base
            },
            ConeOptions {
                max_depth: Some(1),
                stop_at_flop: false,
                ..base
            },
            ConeOptions {
                stop_at_flop: false,
                ..base
            },
            ConeOptions {
                exclude_clock: true,
                exclude_reset: true,
                exclude_scan: true,
                ..base
            },
        ];
        let seeds: Vec<DesignRef> = (module.instances.iter())
            .map(|i| DesignRef::Instance(m, i.id))
            .chain(module.ports.iter().map(|p| DesignRef::Port(m, p.id)))
            .chain(module.nets.iter().map(|n| DesignRef::Net(m, n.id)))
            .collect();
        let walk = |graph: &mut Graph, order: &mut dyn Iterator<Item = &ConeOptions>| {
            let mut out = Vec::new();
            for &o in order {
                for &seed in &seeds {
                    out.push(graph.cone_with_options(module, m, seed, ConeDir::Both, o));
                }
            }
            out
        };
        let design = &design;
        let fresh: Vec<ConeResult> = (all.iter())
            .flat_map(|&o| {
                (seeds.iter())
                    .map(move |&s| compute_cone_with_options(design, m, s, ConeDir::Both, false, o))
            })
            .collect();
        let mut graph = Graph::new(design, module);
        assert_eq!(walk(&mut graph, &mut all.iter()), fresh);
        let back = walk(&mut graph, &mut all.iter().rev());
        let back: Vec<ConeResult> = back.chunks(seeds.len()).rev().flatten().cloned().collect();
        assert_eq!(back, fresh, "a walk does not depend on the walks before it");
        graph.lists.iter_mut().for_each(widen);
        assert_eq!(walk(&mut graph, &mut all.iter()), fresh, "wide offsets");
        // The name-only scan pin `SE` and the Liberty reset `RN` drop.
        let f = DesignRef::Instance(m, module.instances[1].id);
        let scan = compute_cone_with_options(design, m, f, ConeDir::Fanin, false, all[3]);
        assert_eq!((scan.fanin_excluded.scan, scan.used_name_filter), (1, true));
        let reset = compute_cone_with_options(design, m, f, ConeDir::Fanin, false, all[2]);
        assert_eq!(
            (reset.fanin_excluded.reset, reset.used_name_filter),
            (1, false)
        );
    }
}
