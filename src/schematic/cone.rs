//! Fanin / Fanout combinational logic cone traversal and `LayerId::LOGIC_CONE`
//! schematic overlay.

use std::collections::{HashSet, VecDeque};

use crate::ir::{
    Design, DesignRef, GateKind, InstanceId, Module, ModuleId, ModuleKind, NetId, NetKind, PortDir,
    PortId,
};
use crate::scene::{Anchor, Layer, LayerId, Point, Primitive, Rgba, Scene, SceneItem};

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

/// Signal pins of one instance, classified once per [`compute_cone`] call.
#[derive(Default)]
struct Cell {
    in_nets: Vec<usize>,
    out_nets: Vec<usize>,
    clk_nets: Vec<usize>,
    seq: bool,
}

/// Connectivity of one module, indexed by net.
struct Graph<'a> {
    module: &'a Module,
    cells: Vec<Cell>,
    drivers: Vec<Vec<usize>>,
    signal_loads: Vec<Vec<usize>>,
    clk_loads: Vec<Vec<usize>>,
    assign_lhs: Vec<Vec<usize>>,
    assign_rhs: Vec<Vec<usize>>,
    driver_ports: Vec<Vec<PortId>>,
    load_ports: Vec<Vec<PortId>>,
}

impl<'a> Graph<'a> {
    fn new(design: &Design, module: &'a Module) -> Self {
        let n = module.nets.len();
        let mut g = Self {
            module,
            cells: Vec::with_capacity(module.instances.len()),
            drivers: vec![Vec::new(); n],
            signal_loads: vec![Vec::new(); n],
            clk_loads: vec![Vec::new(); n],
            assign_lhs: vec![Vec::new(); n],
            assign_rhs: vec![Vec::new(); n],
            driver_ports: vec![Vec::new(); n],
            load_ports: vec![Vec::new(); n],
        };
        for (i, inst) in module.instances.iter().enumerate() {
            let child = design.module(inst.module_id);
            let meta = design.cell_meta(inst.module_id);
            let dff = matches!(child.kind, ModuleKind::PrimitiveGate(GateKind::Dff));
            let mut cell = Cell {
                seq: dff || meta.is_some_and(|c| c.seq.is_some()),
                ..Cell::default()
            };
            for conn in &inst.connections {
                let port = match &conn.port_name {
                    Some(name) => child.find_port(name).map(|id| child.port(id)),
                    None => child.ports.get(conn.port_index),
                };
                let name = conn.port_name.as_deref().or(port.map(|p| p.name.as_str()));
                // Power pins never carry logic, whether or not they are drawn.
                if name.is_some_and(|n| design.is_pg_pin(inst.module_id, n)) {
                    continue;
                }
                let is_clock = name.is_some_and(|n| match meta {
                    Some(c) => c.find_pin(n).is_some_and(|p| p.is_clock),
                    None => dff && ["C", "CK", "CLK"].iter().any(|c| n.eq_ignore_ascii_case(c)),
                });
                let nets = conn.net_ids.iter().filter(|&&id| is_signal(module, id));
                let nets = nets.map(|id| id.index());
                if is_clock {
                    cell.clk_nets.extend(nets);
                    continue;
                }
                let dir = port.map_or(PortDir::InOut, |p| p.dir);
                for net in nets {
                    if dir != PortDir::Output {
                        cell.in_nets.push(net);
                    }
                    if dir != PortDir::Input {
                        cell.out_nets.push(net);
                    }
                }
            }
            for &net in &cell.in_nets {
                g.signal_loads[net].push(i);
            }
            for &net in &cell.clk_nets {
                g.clk_loads[net].push(i);
            }
            for &net in &cell.out_nets {
                g.drivers[net].push(i);
            }
            g.cells.push(cell);
        }
        for (k, a) in module.assigns.iter().enumerate() {
            for net in a.lhs_nets.iter().filter(|&&id| is_signal(module, id)) {
                g.assign_lhs[net.index()].push(k);
            }
            for net in a.rhs_nets.iter().filter(|&&id| is_signal(module, id)) {
                g.assign_rhs[net.index()].push(k);
            }
        }
        for port in &module.ports {
            let Some(net) = g.port_net(port.id) else {
                continue;
            };
            if port.dir != PortDir::Output {
                g.driver_ports[net].push(port.id);
            }
            if port.dir != PortDir::Input {
                g.load_ports[net].push(port.id);
            }
        }
        g
    }

    fn port_net(&self, id: PortId) -> Option<usize> {
        let port = self.module.port(id);
        let net = port.net_id.or_else(|| self.module.find_net(&port.name))?;
        Some(net.index())
    }

    /// Nets a cone in direction `fanout` starts from, at depth 0.
    fn seed_nets(&self, seed: DesignRef, fanout: bool) -> Vec<usize> {
        match seed {
            DesignRef::Instance(_, id) => {
                let cell = &self.cells[id.index()];
                if fanout {
                    cell.out_nets.clone()
                } else {
                    cell.in_nets.clone()
                }
            }
            DesignRef::Port(_, id) => {
                let dir = self.module.port(id).dir;
                let starts = dir == PortDir::InOut || (dir == PortDir::Input) == fanout;
                self.port_net(id).filter(|_| starts).into_iter().collect()
            }
            DesignRef::Net(_, id) => is_signal(self.module, id)
                .then_some(id.index())
                .into_iter()
                .collect(),
            _ => Vec::new(),
        }
    }

    /// 0-1 BFS from `starts`: assigns cost 0, combinational cells 1, and
    /// sequential cells stop the cone without adding depth.
    fn walk(&self, starts: Vec<usize>, fanout: bool) -> Walk {
        let mut dist = vec![usize::MAX; self.module.nets.len()];
        let mut cell_done = vec![false; self.cells.len()];
        let mut assign_done = vec![false; self.module.assigns.len()];
        let mut queue = VecDeque::new();
        let mut w = Walk::default();
        for net in starts {
            if dist[net] != 0 {
                dist[net] = 0;
                queue.push_back((net, 0));
            }
        }
        while let Some((net, d)) = queue.pop_front() {
            if d != dist[net] {
                continue;
            }
            w.nets.insert(NetId(net as u32));
            let (ports, assigns, cells) = if fanout {
                (&self.load_ports, &self.assign_rhs, &self.signal_loads)
            } else {
                (&self.driver_ports, &self.assign_lhs, &self.drivers)
            };
            w.ports.extend(&ports[net]);
            for &k in &assigns[net] {
                if std::mem::replace(&mut assign_done[k], true) {
                    continue;
                }
                let a = &self.module.assigns[k];
                let next = if fanout { &a.lhs_nets } else { &a.rhs_nets };
                for &m in next.iter().filter(|&&id| is_signal(self.module, id)) {
                    if d < dist[m.index()] {
                        dist[m.index()] = d;
                        queue.push_front((m.index(), d));
                    }
                }
            }
            // A clock pin ends the cone at its cell, sequential or not.
            if fanout {
                for &u in &self.clk_loads[net] {
                    w.reach(u, self.cells[u].seq);
                }
            }
            for &u in &cells[net] {
                let cell = &self.cells[u];
                w.reach(u, cell.seq);
                if cell.seq || std::mem::replace(&mut cell_done[u], true) {
                    continue;
                }
                let nd = d + 1;
                w.depth = w.depth.max(nd);
                let next = if fanout {
                    &cell.out_nets
                } else {
                    &cell.in_nets
                };
                for &m in next {
                    if nd < dist[m] {
                        dist[m] = nd;
                        queue.push_back((m, nd));
                    }
                }
            }
        }
        w
    }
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
    fn reach(&mut self, u: usize, seq: bool) {
        let id = InstanceId(u as u32);
        self.instances.insert(id);
        if seq {
            self.seq_stops.insert(id);
        }
    }
}

/// Computes the combinational fanin and/or fanout cone of `seed` inside
/// `module_id`. Power pins and internal supply nets never join a cone.
pub fn compute_cone(
    design: &Design,
    module_id: ModuleId,
    seed: DesignRef,
    dir: ConeDir,
    _show_pg: bool,
) -> ConeResult {
    let mut res = ConeResult::empty(module_id, seed, dir);
    let in_module = match seed {
        DesignRef::Instance(m, _) | DesignRef::Port(m, _) | DesignRef::Net(m, _) => m == module_id,
        _ => false,
    };
    if !dir.is_active() || !in_module {
        return res;
    }
    let g = Graph::new(design, design.module(module_id));
    if dir.has_fanin() {
        let w = g.walk(g.seed_nets(seed, false), false);
        res.fanin_instances = w.instances;
        res.fanin_ports = w.ports;
        res.fanin_nets = w.nets;
        res.fanin_seq_stops = w.seq_stops;
        res.fanin_depth = w.depth;
    }
    if dir.has_fanout() {
        let w = g.walk(g.seed_nets(seed, true), true);
        res.fanout_instances = w.instances;
        res.fanout_ports = w.ports;
        res.fanout_nets = w.nets;
        res.fanout_seq_stops = w.seq_stops;
        res.fanout_depth = w.depth;
    }
    res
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
    for it in scene
        .items
        .iter()
        .filter(|it| scene.layer_visible(it.layer))
    {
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
