//! Fanin / Fanout combinational logic cone traversal and `LayerId::LOGIC_CONE`
//! schematic overlay.

use std::collections::{HashMap, HashSet, VecDeque};

use crate::ir::{
    Design, DesignRef, GateKind, InstanceId, Module, ModuleId, ModuleKind, NetId, NetKind, PortDir,
    PortId,
};
use crate::scene::{Anchor, Layer, LayerId, Point, Primitive, Rgba, Scene, SceneItem};

use super::{BitGroups, BitKey, bit_keys, sorted_unique};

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
}

impl ConeResult {
    pub fn empty(module_id: ModuleId, seed: DesignRef, dir: ConeDir) -> Self {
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

/// Lists by index `i`: `items[start[i]..start[i + 1]]`.
struct Csr {
    start: Vec<u32>,
    items: Vec<u32>,
}

impl Csr {
    /// `len` lists from `(index, item)` pairs, each list in pair order.
    fn new(len: usize, pairs: &[(u32, u32)]) -> Self {
        let total = u32::try_from(pairs.len()).expect("fewer than 2^32 cone links");
        let mut start = vec![0u32; len + 1];
        for &(i, _) in pairs {
            start[i as usize + 1] += 1;
        }
        for i in 0..len {
            start[i + 1] += start[i];
        }
        debug_assert_eq!(start[len], total);
        let mut fill = start.clone();
        let mut items = vec![0; pairs.len()];
        for &(i, x) in pairs {
            items[fill[i as usize] as usize] = x;
            fill[i as usize] += 1;
        }
        Self { start, items }
    }

    fn get(&self, i: usize) -> &[u32] {
        &self.items[self.start[i] as usize..self.start[i + 1] as usize]
    }
}

/// Connectivity of one module by bit group, so a cone follows only the bits
/// a connection carries. It holds no borrow of the module: build it once
/// and walk it from any seed with the same module; the walk scratch is kept.
pub(crate) struct Graph {
    groups: BitGroups,
    seq: Vec<bool>,
    lists: [Csr; 11],
    /// A walk's mark on each group, instance and assign; distances count
    /// only where the mark is `epoch`.
    epoch: u32,
    group_mark: Vec<u32>,
    dist: Vec<u32>,
    cell_mark: Vec<u32>,
    assign_mark: Vec<u32>,
}

impl Graph {
    pub(crate) fn new(design: &Design, module: &Module) -> Self {
        let id = |i: usize| u32::try_from(i).expect("fewer than 2^32 instances and groups");
        // (role, owner, drives, reads, key) for every signal connection.
        let mut ends: Vec<(Role, u32, bool, bool, BitKey)> = Vec::new();
        let mut push = |role, owner: usize, drives, reads, nets: &[NetId], expr: &str| {
            let nets: Vec<NetId> = nets
                .iter()
                .copied()
                .filter(|&n| is_signal(module, n))
                .collect();
            let nets = sorted_unique(&nets);
            let keys = bit_keys(module, &nets, expr);
            let whole = if keys.is_empty() { &nets[..] } else { &[] };
            let keys = whole.iter().map(|&n| BitKey::Whole(n)).chain(keys);
            ends.extend(keys.map(|k| (role, id(owner), drives, reads, k)));
        };
        // Ports by name and the Liberty cell of each child, looked up once.
        let mut children: Vec<Option<HashMap<&str, usize>>> = vec![None; design.modules.len()];
        let mut seq = Vec::with_capacity(module.instances.len());
        for (i, inst) in module.instances.iter().enumerate() {
            let child = design.module(inst.module_id);
            let meta = design.cell_meta(inst.module_id);
            let ports = children[inst.module_id.index()].get_or_insert_with(|| {
                let mut by_name = HashMap::with_capacity(child.ports.len());
                for (k, p) in child.ports.iter().enumerate() {
                    by_name.entry(p.name.as_str()).or_insert(k);
                }
                by_name
            });
            let dff = matches!(child.kind, ModuleKind::PrimitiveGate(GateKind::Dff));
            seq.push(dff || meta.is_some_and(|c| c.seq.is_some()));
            for conn in &inst.connections {
                let port = match &conn.port_name {
                    Some(name) => ports.get(name.as_str()).map(|&k| &child.ports[k]),
                    None => child.ports.get(conn.port_index),
                };
                let name = conn.port_name.as_deref().or(port.map(|p| p.name.as_str()));
                let pin = name.and_then(|n| meta.and_then(|c| c.find_pin(n)));
                // Power pins never carry logic, whether or not they are drawn.
                if pin.is_some_and(|p| p.is_pg) {
                    continue;
                }
                let is_clock = name.is_some_and(|n| match meta {
                    Some(_) => pin.is_some_and(|p| p.is_clock),
                    None => dff && ["C", "CK", "CLK"].iter().any(|c| n.eq_ignore_ascii_case(c)),
                });
                let (nets, expr) = (&conn.net_ids, &conn.expr);
                if is_clock {
                    push(Role::Clock, i, false, true, nets, expr);
                    continue;
                }
                let dir = port.map_or(PortDir::InOut, |p| p.dir);
                let (drives, reads) = (dir != PortDir::Input, dir != PortDir::Output);
                push(Role::Cell, i, drives, reads, nets, expr);
            }
        }
        for (k, a) in module.assigns.iter().enumerate() {
            push(Role::Assign, k, true, false, &a.lhs_nets, &a.lhs_expr);
            push(Role::Assign, k, false, true, &a.rhs_nets, &a.rhs_expr);
        }
        for port in &module.ports {
            if let Some(net) = port_net(module, port.id) {
                let (drives, reads) = (port.dir != PortDir::Output, port.dir != PortDir::Input);
                push(
                    Role::Port,
                    port.id.index(),
                    drives,
                    reads,
                    &[net],
                    &port.name,
                );
            }
        }
        let groups = BitGroups::new(module.nets.len(), ends.iter().map(|e| e.4));
        let mut pairs: [Vec<(u32, u32)>; 11] = Default::default();
        for &(role, owner, drives, reads, key) in &ends {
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
                    pairs[by_group].push((id(g), owner));
                    if let Some(list) = by_owner {
                        pairs[list].push((owner, id(g)));
                    }
                });
            }
        }
        drop(ends);
        let lens = |list: usize| match list {
            CELL_OUT | CELL_IN => module.instances.len(),
            ASSIGN_OUT | ASSIGN_IN => module.assigns.len(),
            _ => groups.len(),
        };
        let mut list = 0;
        let lists = pairs.map(|pairs| {
            list += 1;
            Csr::new(lens(list - 1), &pairs)
        });
        Self {
            group_mark: vec![0; groups.len()],
            dist: vec![0; groups.len()],
            cell_mark: vec![0; module.instances.len()],
            assign_mark: vec![0; module.assigns.len()],
            epoch: 0,
            groups,
            seq,
            lists,
        }
    }

    /// The cone of `seed`, an instance, port or net of `module` (the module
    /// the graph was built from), in `dir`.
    pub(crate) fn cone(
        &mut self,
        module: &Module,
        module_id: ModuleId,
        seed: DesignRef,
        dir: ConeDir,
    ) -> ConeResult {
        let mut res = ConeResult::empty(module_id, seed, dir);
        if dir.has_fanin() {
            let starts = self.seed_groups(module, seed, false);
            let w = self.walk(starts, false);
            res.fanin_instances = w.instances;
            res.fanin_ports = w.ports;
            res.fanin_nets = w.nets;
            res.fanin_seq_stops = w.seq_stops;
            res.fanin_depth = w.depth;
        }
        if dir.has_fanout() {
            let starts = self.seed_groups(module, seed, true);
            let w = self.walk(starts, true);
            res.fanout_instances = w.instances;
            res.fanout_ports = w.ports;
            res.fanout_nets = w.nets;
            res.fanout_seq_stops = w.seq_stops;
            res.fanout_depth = w.depth;
        }
        res
    }

    /// Groups a cone in direction `fanout` starts from, at depth 0.
    fn seed_groups(&self, module: &Module, seed: DesignRef, fanout: bool) -> Vec<u32> {
        let mut out = Vec::new();
        match seed {
            DesignRef::Instance(_, id) => {
                let list = if fanout { CELL_OUT } else { CELL_IN };
                out.extend_from_slice(self.lists[list].get(id.index()));
            }
            DesignRef::Port(_, id) => {
                let dir = module.port(id).dir;
                let starts = dir == PortDir::InOut || (dir == PortDir::Input) == fanout;
                if let Some(net) = port_net(module, id).filter(|_| starts) {
                    self.groups
                        .each(BitKey::Whole(net), fanout, |g| out.push(g as u32));
                }
            }
            DesignRef::Net(_, id) if is_signal(module, id) => {
                out.extend(self.groups.of_net(id).map(|g| g as u32));
            }
            _ => {}
        }
        out
    }

    /// 0-1 BFS from `starts`: assigns cost 0, combinational cells 1, and
    /// sequential cells stop the cone without adding depth.
    fn walk(&mut self, starts: Vec<u32>, fanout: bool) -> Walk {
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
            seq,
            lists,
            epoch,
            group_mark,
            dist,
            cell_mark,
            assign_mark,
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
        let mut queue = VecDeque::new();
        let mut w = Walk::default();
        for g in starts {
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
                for &u in lists[CLOCKS].get(g) {
                    w.reach(u, seq[u as usize]);
                }
            }
            for &u in lists[cells].get(g) {
                w.reach(u, seq[u as usize]);
                if seq[u as usize] || std::mem::replace(&mut cell_mark[u as usize], epoch) == epoch
                {
                    continue;
                }
                let nd = d + 1;
                w.depth = w.depth.max(nd as usize);
                for &m in lists[cell_next].get(u as usize) {
                    if nearer(m as usize, nd, dist) {
                        queue.push_back((m as usize, nd));
                    }
                }
            }
        }
        w
    }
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
}

impl Walk {
    fn reach(&mut self, u: u32, seq: bool) {
        let id = InstanceId(u);
        self.instances.insert(id);
        if seq {
            self.seq_stops.insert(id);
        }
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
    _show_pg: bool,
) -> ConeResult {
    let in_module = match seed {
        DesignRef::Instance(m, _) | DesignRef::Port(m, _) | DesignRef::Net(m, _) => m == module_id,
        _ => false,
    };
    if !dir.is_active() || !in_module {
        return ConeResult::empty(module_id, seed, dir);
    }
    let module = design.module(module_id);
    Graph::new(design, module).cone(module, module_id, seed, dir)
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
