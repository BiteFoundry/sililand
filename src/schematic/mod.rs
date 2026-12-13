//! Structural schematic layout for one module.
//!
//! Ports, instances and `assign` statements become boxes placed in columns
//! (Sugiyama: cycle breaking, longest-path layering, barycenter ordering).
//! Nets are routed by [`route`] through the channels between columns.
//! Coordinates are integer grid cells; pins on the right side of a box sit on
//! even rows and pins on the left side on odd rows, so horizontal stubs that
//! enter a channel from opposite sides never share a row.

mod route;

use std::collections::{BTreeSet, HashMap};
use std::iter;

use smol_str::SmolStr;

use crate::ir::{
    Design, DesignRef, InstanceId, Module, ModuleId, ModuleKind, NetId, Port, PortDir, PortId,
};
use crate::scene::{Anchor, LayerId, MarkerKind, Point, Primitive, Rgba, Scene, SceneItem};

const V_GAP: i64 = 4;
const SWEEPS: usize = 4;
/// Row offset of the first pin below a box top; later pins follow every 2 rows.
const LEFT_PIN_ROW: i64 = 3;
const RIGHT_PIN_ROW: i64 = 2;

const BLOCK_COLOR: Rgba = Rgba::rgb(120, 190, 255);
const BLACKBOX_COLOR: Rgba = Rgba::rgb(150, 155, 170);
const GATE_COLOR: Rgba = Rgba::rgb(110, 220, 210);
const ASSIGN_COLOR: Rgba = Rgba::rgb(180, 170, 230);
const PORT_COLOR: Rgba = Rgba::rgb(240, 140, 210);
const LABEL_COLOR: Rgba = Rgba::rgb(230, 235, 245);

struct Pin {
    label: SmolStr,
    nets: Vec<NetId>,
    y: i64,
}

#[derive(Clone, Copy)]
enum NodeKind {
    Port(PortId, PortDir),
    Instance(InstanceId, ModuleKind),
    Assign,
}

/// A box in the schematic. Left pins are loads, right pins are drivers.
struct Node {
    kind: NodeKind,
    title: SmolStr,
    left: Vec<Pin>,
    right: Vec<Pin>,
    w: i64,
    h: i64,
    col: usize,
    x: i64,
    y: i64,
}

impl Node {
    fn new(kind: NodeKind, title: SmolStr, left: Vec<Pin>, right: Vec<Pin>) -> Self {
        let widest = |pins: &[Pin]| pins.iter().map(|p| text_len(&p.label)).max().unwrap_or(0);
        let (w, h) = match kind {
            NodeKind::Port(..) => (text_len(&title) + 3, 4),
            _ => {
                let rows = left.len().max(right.len()) as i64;
                let w = (text_len(&title) + 4)
                    .max(widest(&left) + widest(&right) + 5)
                    .max(8);
                (w, (2 * rows + 2).max(4))
            }
        };
        Self {
            kind,
            title,
            left,
            right,
            w,
            h,
            col: 0,
            x: 0,
            y: 0,
        }
    }

    fn is_input_port(&self) -> bool {
        matches!(self.kind, NodeKind::Port(_, PortDir::Input))
    }
}

fn text_len(s: &str) -> i64 {
    s.chars().count() as i64
}

fn pin(label: SmolStr, nets: Vec<NetId>) -> Pin {
    Pin { label, nets, y: 0 }
}

pub fn layout_module(design: &Design, module_id: ModuleId) -> Scene {
    let module = design.module(module_id);
    let mut nodes = build_nodes(design, module);
    let edges = signal_edges(&nodes);
    let columns = order_columns(&mut nodes, &edges);
    place_rows(&mut nodes, &columns);
    order_pins(&mut nodes);

    let mut scene = Scene::new(module_id, module.name.clone());
    // Each pin's net draws at most a stub, a marker and two junctions (one at
    // the pin, one where its track meets a row); each box its outline, title
    // and pin labels.
    let wires: usize = nodes.iter().map(|n| pin_nets(n).count()).sum();
    let boxes: usize = nodes.iter().map(|n| 2 + n.left.len() + n.right.len()).sum();
    scene.items.reserve(4 * wires + boxes);
    route::route(module_id, module, &mut nodes, &columns, &mut scene);
    emit_nodes(module_id, &nodes, &mut scene);
    scene.items.shrink_to_fit();
    scene
}

fn build_nodes(design: &Design, module: &Module) -> Vec<Node> {
    let port_net = |port: &Port| port.net_id.or_else(|| module.find_net(&port.name));
    let mut nodes = Vec::new();
    for port in &module.ports {
        let p = pin(port.name.clone(), port_net(port).into_iter().collect());
        let (left, right) = match port.dir {
            PortDir::Input => (vec![], vec![p]),
            _ => (vec![p], vec![]),
        };
        let kind = NodeKind::Port(port.id, port.dir);
        nodes.push(Node::new(kind, port.name.clone(), left, right));
    }

    // Nets with a known driver decide the side of pins whose direction is
    // unknown (BlackBox, positional past the port list) or inout.
    let mut driven = vec![false; module.nets.len()];
    let inputs = module.ports.iter().filter(|p| p.dir == PortDir::Input);
    let assigned = module.assigns.iter().flat_map(|a| &a.lhs_nets).copied();
    for net in inputs.filter_map(port_net).chain(assigned) {
        driven[net.index()] = true;
    }
    // Ports of each child by name; the first of a repeated name wins.
    let mut child_ports: Vec<Option<HashMap<&str, &Port>>> = iter::repeat_with(|| None)
        .take(design.modules.len())
        .collect();
    // Every instance's pins in connection order, sided once `driven` is known.
    let mut pins = Vec::with_capacity(module.instances.iter().map(|i| i.connections.len()).sum());
    for inst in &module.instances {
        let child = design.module(inst.module_id);
        for conn in &inst.connections {
            let port = match &conn.port_name {
                Some(name) => child_ports[inst.module_id.index()]
                    .get_or_insert_with(|| {
                        let mut by_name = HashMap::with_capacity(child.ports.len());
                        for p in &child.ports {
                            by_name.entry(p.name.as_str()).or_insert(p);
                        }
                        by_name
                    })
                    .get(name.as_str())
                    .copied(),
                None => child.ports.get(conn.port_index),
            };
            let label = conn
                .port_name
                .clone()
                .or_else(|| port.map(|p| p.name.clone()))
                .unwrap_or_else(|| SmolStr::from(format!("#{}", conn.port_index)));
            let nets = sorted_unique(&conn.net_ids);
            let dir = port.map(|p| p.dir).filter(|d| *d != PortDir::InOut);
            if dir == Some(PortDir::Output) {
                for n in &nets {
                    driven[n.index()] = true;
                }
            }
            pins.push((dir, pin(label, nets)));
        }
    }

    let mut pins = pins.into_iter();
    for inst in &module.instances {
        let kind = design.module(inst.module_id).kind;
        let (mut left, mut right) = (Vec::new(), Vec::new());
        for (dir, p) in pins.by_ref().take(inst.connections.len()) {
            let is_load = match dir {
                Some(d) => d == PortDir::Input,
                None => !p.nets.is_empty() && p.nets.iter().all(|n| driven[n.index()]),
            };
            if is_load { left.push(p) } else { right.push(p) }
        }
        // Yosys names its own cells `$type$file:line$n`; the cell type is enough.
        let title = match kind {
            ModuleKind::PrimitiveGate(_) if inst.name.starts_with('$') => inst.module_name.clone(),
            _ => [&inst.name, " : ", &inst.module_name].into_iter().collect(),
        };
        nodes.push(Node::new(
            NodeKind::Instance(inst.id, kind),
            title,
            left,
            right,
        ));
    }

    for a in &module.assigns {
        let pins = |nets: &[NetId]| -> Vec<Pin> {
            sorted_unique(nets)
                .into_iter()
                .map(|n| pin(module.net(n).name.clone(), vec![n]))
                .collect()
        };
        let title = [&a.lhs_expr, " = ", &a.rhs_expr].into_iter().collect();
        nodes.push(Node::new(
            NodeKind::Assign,
            title,
            pins(&a.rhs_nets),
            pins(&a.lhs_nets),
        ));
    }
    nodes
}

/// The distinct nets in ascending order.
fn sorted_unique(nets: &[NetId]) -> Vec<NetId> {
    let mut nets = nets.to_vec();
    if nets.len() > 1 {
        nets.sort_unstable();
        nets.dedup();
    }
    nets
}

/// Directed driver -> load node pairs in ascending order, one per pair
/// regardless of net count.
fn signal_edges(nodes: &[Node]) -> Vec<(usize, usize)> {
    // (net, is load, node), so each net lists its drivers before its loads.
    let mut pins: Vec<(NetId, bool, usize)> = Vec::new();
    for (i, node) in nodes.iter().enumerate() {
        for (side, load) in [(&node.right, false), (&node.left, true)] {
            pins.extend(side.iter().flat_map(|p| &p.nets).map(|&n| (n, load, i)));
        }
    }
    pins.sort_unstable();
    let mut edges = Vec::new();
    for net in pins.chunk_by(|a, b| a.0 == b.0) {
        let (drivers, loads) = net.split_at(net.partition_point(|p| !p.1));
        for &(_, _, d) in drivers {
            edges.extend(loads.iter().filter(|l| l.2 != d).map(|l| (d, l.2)));
        }
    }
    edges.sort_unstable();
    edges.dedup();
    edges
}

/// Assigns `Node::col` and returns the node order inside each column.
fn order_columns(nodes: &mut [Node], edges: &[(usize, usize)]) -> Vec<Vec<usize>> {
    // `edges` is sorted, so each node's targets are one ascending run of it.
    let mut out_start = vec![0; nodes.len() + 1];
    for &(a, _) in edges {
        out_start[a + 1] += 1;
    }
    for i in 0..nodes.len() {
        out_start[i + 1] += out_start[i];
    }
    let targets = |u: usize| edges[out_start[u]..out_start[u + 1]].iter().map(|e| e.1);

    // DFS from ports first (declaration order), then instances: edges back to
    // a node still on the stack close a feedback loop. Each node's targets
    // are visited from the highest index down.
    let mut back = BTreeSet::new();
    let mut finished = Vec::new();
    let mut state = vec![0u8; nodes.len()]; // 0 new, 1 on the stack, 2 finished
    let mut stack = Vec::new();
    for start in 0..nodes.len() {
        if state[start] != 0 {
            continue;
        }
        state[start] = 1;
        stack.push((start, targets(start).rev()));
        while let Some((u, next)) = stack.last_mut() {
            let u = *u;
            match next.next().map(|v| (v, state[v])) {
                Some((v, 0)) => {
                    state[v] = 1;
                    stack.push((v, targets(v).rev()));
                }
                Some((v, 1)) => {
                    back.insert((u, v));
                }
                Some(_) => {}
                None => {
                    state[u] = 2;
                    finished.push(u);
                    stack.pop();
                }
            }
        }
    }

    // Longest path over reverse postorder with back edges left out. Reversing
    // a back edge (u, v) would only require col(v) < col(u), which the DFS
    // tree path v -> .. -> u already enforces.
    for node in nodes.iter_mut() {
        node.col = usize::from(!node.is_input_port());
    }
    for &u in finished.iter().rev() {
        let next = nodes[u].col + 1;
        for v in targets(u) {
            if !back.contains(&(u, v)) {
                nodes[v].col = nodes[v].col.max(next);
            }
        }
    }
    let inner = nodes
        .iter()
        .filter(|n| !matches!(n.kind, NodeKind::Port(..)))
        .map(|n| n.col)
        .max()
        .unwrap_or(0);
    for node in nodes.iter_mut() {
        if matches!(node.kind, NodeKind::Port(..)) && !node.is_input_port() {
            node.col = inner + 1;
        }
    }
    let mut columns = vec![Vec::new(); inner + 2];
    for (i, node) in nodes.iter().enumerate() {
        columns[node.col].push(i);
    }

    // Barycenter sweeps, alternating left-to-right and right-to-left. Each
    // node's neighbours are listed in edge order.
    let mut adj_start = vec![0; nodes.len() + 1];
    for &(a, b) in edges {
        adj_start[a + 1] += 1;
        adj_start[b + 1] += 1;
    }
    for i in 0..nodes.len() {
        adj_start[i + 1] += adj_start[i];
    }
    let mut adj = vec![0; 2 * edges.len()];
    let mut fill = adj_start.clone();
    for &(a, b) in edges {
        for (from, to) in [(a, b), (b, a)] {
            adj[fill[from]] = to;
            fill[from] += 1;
        }
    }
    let adj = |n: usize| &adj[adj_start[n]..adj_start[n + 1]];
    let mut pos = fractional_positions(&columns, nodes.len());
    let mut keyed: Vec<(f64, usize)> = Vec::new();
    for sweep in 0..SWEEPS {
        let forward = sweep % 2 == 0;
        let order: Vec<usize> = if forward {
            (1..columns.len()).collect()
        } else {
            (0..columns.len() - 1).rev().collect()
        };
        for c in order {
            // A lone node keeps its place and its position 0.5.
            if columns[c].len() <= 1 {
                continue;
            }
            keyed.clear();
            keyed.extend(columns[c].iter().map(|&n| {
                let (sum, count) = adj(n)
                    .iter()
                    .filter(|&&m| {
                        if forward {
                            nodes[m].col < c
                        } else {
                            nodes[m].col > c
                        }
                    })
                    .fold((0.0, 0), |(sum, count), &m| (sum + pos[m], count + 1));
                let key = if count > 0 {
                    sum / count as f64
                } else {
                    pos[n]
                };
                (key, n)
            }));
            keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
            columns[c].clear();
            columns[c].extend(keyed.iter().map(|&(_, n)| n));
            let len = columns[c].len() as f64;
            for (i, &n) in columns[c].iter().enumerate() {
                pos[n] = (i as f64 + 0.5) / len;
            }
        }
    }
    columns
}

fn fractional_positions(columns: &[Vec<usize>], count: usize) -> Vec<f64> {
    let mut pos = vec![0.0; count];
    for col in columns {
        for (i, &n) in col.iter().enumerate() {
            pos[n] = (i as f64 + 0.5) / col.len() as f64;
        }
    }
    pos
}

/// Stacks each column top to bottom and centres it against the tallest one.
fn place_rows(nodes: &mut [Node], columns: &[Vec<usize>]) {
    let heights: Vec<i64> = columns
        .iter()
        .map(|col| col.iter().map(|&n| nodes[n].h + V_GAP).sum::<i64>() - V_GAP)
        .collect();
    let tallest = heights.iter().copied().max().unwrap_or(0);
    for (col, height) in columns.iter().zip(heights) {
        // Box tops stay on even rows to keep the pin row parity.
        let mut y = ((tallest - height) / 2) & !1;
        for &n in col {
            nodes[n].y = y;
            y += nodes[n].h + V_GAP;
        }
    }
}

/// Orders pins on each side by the mean centre of the boxes they connect to,
/// then fixes their rows.
fn order_pins(nodes: &mut [Node]) {
    let centers: Vec<f64> = nodes.iter().map(|n| (n.y + n.h / 2) as f64).collect();
    // Per net: (sum of centres, count) over every pin occurrence on it.
    let net_count = nodes.iter().flat_map(pin_nets).max().map_or(0, |n| n + 1);
    let mut per_net = vec![(0.0, 0usize); net_count];
    for (node, &center) in nodes.iter().zip(&centers) {
        for n in pin_nets(node) {
            per_net[n].0 += center;
            per_net[n].1 += 1;
        }
    }
    let mut keyed: Vec<(f64, Pin)> = Vec::new();
    for (i, node) in nodes.iter_mut().enumerate() {
        // Node i is left out of its own keys. Centres are integers, so the
        // sums stay exact and equal the mean over the peers.
        for n in pin_nets(node) {
            per_net[n].0 -= centers[i];
            per_net[n].1 -= 1;
        }
        for (pins, first_row) in [
            (&mut node.left, LEFT_PIN_ROW),
            (&mut node.right, RIGHT_PIN_ROW),
        ] {
            if pins.len() > 1 {
                keyed.extend(pins.drain(..).enumerate().map(|(k, p)| {
                    let (sum, count) = p.nets.iter().fold((0.0, 0), |(sum, count), n| {
                        let (s, c) = per_net[n.index()];
                        (sum + s, count + c)
                    });
                    let key = if count > 0 {
                        sum / count as f64
                    } else {
                        (node.y + first_row) as f64 + k as f64
                    };
                    (key, p)
                }));
                keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
                pins.extend(keyed.drain(..).map(|(_, p)| p));
            }
            for (k, p) in pins.iter_mut().enumerate() {
                p.y = node.y + first_row + 2 * k as i64;
            }
        }
        for n in pin_nets(node) {
            per_net[n].0 += centers[i];
            per_net[n].1 += 1;
        }
    }
}

fn pin_nets(node: &Node) -> impl Iterator<Item = usize> + '_ {
    node.left
        .iter()
        .chain(&node.right)
        .flat_map(|p| &p.nets)
        .map(|n| n.index())
}

fn emit_nodes(module_id: ModuleId, nodes: &[Node], scene: &mut Scene) {
    let label = |pos: Point, text: &SmolStr, anchor: Anchor| SceneItem {
        layer: LayerId::LABELS,
        design_ref: None,
        primitive: Primitive::Label {
            pos,
            text: text.clone(),
            anchor,
            color: LABEL_COLOR,
        },
    };
    for node in nodes {
        let (x0, y0, x1) = (node.x, node.y, node.x + node.w);
        if let NodeKind::Port(id, dir) = node.kind {
            let (y, marker_x, kind) = match dir {
                PortDir::Input => (y0 + RIGHT_PIN_ROW, x0, MarkerKind::PortIn),
                PortDir::Output => (y0 + LEFT_PIN_ROW, x1, MarkerKind::PortOut),
                PortDir::InOut => (y0 + LEFT_PIN_ROW, x1, MarkerKind::PortInOut),
            };
            scene.push(SceneItem {
                layer: LayerId::PORTS,
                design_ref: Some(DesignRef::Port(module_id, id)),
                primitive: rect(x0, y - 1, x1, y + 1, PORT_COLOR, false),
            });
            scene.push(SceneItem {
                layer: LayerId::PORTS,
                design_ref: None,
                primitive: Primitive::Marker {
                    pos: pt(marker_x, y),
                    kind,
                    color: PORT_COLOR,
                },
            });
            scene.push(label(pt(x0 + 2, y), &node.title, Anchor::Left));
            continue;
        }

        match node.kind {
            NodeKind::Instance(id, ModuleKind::PrimitiveGate(gate)) => {
                scene.push(SceneItem {
                    layer: LayerId::BLOCKS,
                    design_ref: Some(DesignRef::Instance(module_id, id)),
                    primitive: Primitive::Symbol {
                        min: pt(x0, y0),
                        max: pt(x1, y0 + node.h),
                        kind: gate,
                        pin_ys_left: node.left.iter().map(|p| p.y as f64).collect(),
                        pin_ys_right: node.right.iter().map(|p| p.y as f64).collect(),
                        stroke: GATE_COLOR,
                        fill: None,
                    },
                });
            }
            _ => {
                let (design_ref, stroke, double) = match node.kind {
                    NodeKind::Instance(id, kind) => (
                        Some(DesignRef::Instance(module_id, id)),
                        if kind == ModuleKind::UserModule {
                            BLOCK_COLOR
                        } else {
                            BLACKBOX_COLOR
                        },
                        kind == ModuleKind::UserModule,
                    ),
                    _ => {
                        let driven = node.right.first().and_then(|p| p.nets.first());
                        (
                            driven.map(|&n| DesignRef::Net(module_id, n)),
                            ASSIGN_COLOR,
                            false,
                        )
                    }
                };
                scene.push(SceneItem {
                    layer: LayerId::BLOCKS,
                    design_ref,
                    primitive: rect(x0, y0, x1, y0 + node.h, stroke, double),
                });
            }
        }
        let center = Point::new((x0 + x1) as f64 / 2.0, (y0 + 1) as f64);
        scene.push(label(center, &node.title, Anchor::Center));
        for p in &node.left {
            scene.push(label(pt(x0 + 2, p.y), &p.label, Anchor::Left));
        }
        for p in &node.right {
            scene.push(label(pt(x1 - 1, p.y), &p.label, Anchor::Right));
        }
    }
}

fn pt(x: i64, y: i64) -> Point {
    Point::new(x as f64, y as f64)
}

fn rect(x0: i64, y0: i64, x1: i64, y1: i64, stroke: Rgba, double_border: bool) -> Primitive {
    Primitive::Rect {
        min: pt(x0, y0),
        max: pt(x1, y1),
        fill: None,
        stroke,
        double_border,
    }
}
