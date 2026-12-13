//! Structural schematic layout for one module.
//!
//! Ports, instances and `assign` statements become boxes placed in columns
//! (Sugiyama: cycle breaking, longest-path layering, barycenter ordering).
//! Nets are routed by [`route`] through the channels between columns.
//! Coordinates are integer grid cells; pins on the right side of a box sit on
//! even rows and pins on the left side on odd rows, so horizontal stubs that
//! enter a channel from opposite sides never share a row.

mod route;

use std::collections::{BTreeMap, BTreeSet};

use petgraph::graph::{DiGraph, NodeIndex};
use smol_str::SmolStr;

use crate::ir::{
    Design, DesignRef, InstanceId, Module, ModuleId, ModuleKind, NetId, PortDir, PortId,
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
    title: String,
    left: Vec<Pin>,
    right: Vec<Pin>,
    w: i64,
    h: i64,
    col: usize,
    x: i64,
    y: i64,
}

impl Node {
    fn new(kind: NodeKind, title: String, left: Vec<Pin>, right: Vec<Pin>) -> Self {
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
    route::route(module_id, module, &mut nodes, &columns, &mut scene);
    emit_nodes(module_id, &nodes, &mut scene);
    scene.items.shrink_to_fit();
    scene
}

fn build_nodes(design: &Design, module: &Module) -> Vec<Node> {
    let port_nets = |name: &str| module.find_net(name).into_iter().collect::<Vec<_>>();
    let mut nodes = Vec::new();
    for port in &module.ports {
        let p = pin(port.name.clone(), port_nets(&port.name));
        let (left, right) = match port.dir {
            PortDir::Input => (vec![], vec![p]),
            _ => (vec![p], vec![]),
        };
        let kind = NodeKind::Port(port.id, port.dir);
        nodes.push(Node::new(kind, port.name.to_string(), left, right));
    }

    // Nets with a known driver decide the side of pins whose direction is
    // unknown (BlackBox, positional past the port list) or inout.
    let mut driven: BTreeSet<NetId> = module
        .ports
        .iter()
        .filter(|p| p.dir == PortDir::Input)
        .flat_map(|p| port_nets(&p.name))
        .chain(
            module
                .assigns
                .iter()
                .flat_map(|a| a.lhs_nets.iter().copied()),
        )
        .collect();
    let mut resolved = Vec::new();
    for inst in &module.instances {
        let child = design.module(inst.module_id);
        let mut pins = Vec::new();
        for conn in &inst.connections {
            let port = match &conn.port_name {
                Some(name) => child.ports.iter().find(|p| p.name == *name),
                None => child.ports.get(conn.port_index),
            };
            let label = conn
                .port_name
                .clone()
                .or_else(|| port.map(|p| p.name.clone()))
                .unwrap_or_else(|| SmolStr::from(format!("#{}", conn.port_index)));
            let nets: Vec<NetId> = conn
                .net_ids
                .iter()
                .copied()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            let dir = port.map(|p| p.dir).filter(|d| *d != PortDir::InOut);
            if dir == Some(PortDir::Output) {
                driven.extend(nets.iter().copied());
            }
            pins.push((dir, pin(label, nets)));
        }
        resolved.push((inst, child.kind, pins));
    }

    for (inst, kind, pins) in resolved {
        let (mut left, mut right) = (Vec::new(), Vec::new());
        for (dir, p) in pins {
            let is_load = match dir {
                Some(d) => d == PortDir::Input,
                None => !p.nets.is_empty() && p.nets.iter().all(|n| driven.contains(n)),
            };
            if is_load { left.push(p) } else { right.push(p) }
        }
        // Yosys names its own cells `$type$file:line$n`; the cell type is enough.
        let title = match kind {
            ModuleKind::PrimitiveGate(_) if inst.name.starts_with('$') => {
                inst.module_name.to_string()
            }
            _ => format!("{} : {}", inst.name, inst.module_name),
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
            let unique: BTreeSet<NetId> = nets.iter().copied().collect();
            unique
                .into_iter()
                .map(|n| pin(module.net(n).name.clone(), vec![n]))
                .collect()
        };
        let title = format!("{} = {}", a.lhs_expr, a.rhs_expr);
        nodes.push(Node::new(
            NodeKind::Assign,
            title,
            pins(&a.rhs_nets),
            pins(&a.lhs_nets),
        ));
    }
    nodes
}

/// Directed driver -> load node pairs, one per pair regardless of net count.
fn signal_edges(nodes: &[Node]) -> BTreeSet<(usize, usize)> {
    let mut by_net: BTreeMap<NetId, (Vec<usize>, Vec<usize>)> = BTreeMap::new();
    for (i, node) in nodes.iter().enumerate() {
        for net in node.right.iter().flat_map(|p| &p.nets) {
            by_net.entry(*net).or_default().0.push(i);
        }
        for net in node.left.iter().flat_map(|p| &p.nets) {
            by_net.entry(*net).or_default().1.push(i);
        }
    }
    let mut edges = BTreeSet::new();
    for (drivers, loads) in by_net.values() {
        for &d in drivers {
            edges.extend(loads.iter().filter(|&&l| l != d).map(|&l| (d, l)));
        }
    }
    edges
}

/// Assigns `Node::col` and returns the node order inside each column.
fn order_columns(nodes: &mut [Node], edges: &BTreeSet<(usize, usize)>) -> Vec<Vec<usize>> {
    let mut graph = DiGraph::<(), ()>::new();
    for _ in nodes.iter() {
        graph.add_node(());
    }
    for &(a, b) in edges {
        graph.add_edge(NodeIndex::new(a), NodeIndex::new(b), ());
    }

    // DFS from ports first (declaration order), then instances: edges back to
    // a node still on the stack close a feedback loop. The explicit stack
    // visits neighbours in petgraph's `depth_first_search` order.
    let mut back = BTreeSet::new();
    let mut finished = Vec::new();
    let mut state = vec![0u8; nodes.len()]; // 0 new, 1 on the stack, 2 finished
    let mut stack = Vec::new();
    for start in graph.node_indices() {
        if state[start.index()] != 0 {
            continue;
        }
        state[start.index()] = 1;
        stack.push((start, graph.neighbors(start)));
        while let Some((u, neighbors)) = stack.last_mut() {
            let u = *u;
            match neighbors.next().map(|v| (v, state[v.index()])) {
                Some((v, 0)) => {
                    state[v.index()] = 1;
                    stack.push((v, graph.neighbors(v)));
                }
                Some((v, 1)) => {
                    back.insert((u.index(), v.index()));
                }
                Some(_) => {}
                None => {
                    state[u.index()] = 2;
                    finished.push(u.index());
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
        for v in graph.neighbors(NodeIndex::new(u)) {
            if !back.contains(&(u, v.index())) {
                nodes[v.index()].col = nodes[v.index()].col.max(next);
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

    // Barycenter sweeps, alternating left-to-right and right-to-left.
    let mut adj = vec![Vec::new(); nodes.len()];
    for &(a, b) in edges {
        adj[a].push(b);
        adj[b].push(a);
    }
    let mut pos = fractional_positions(&columns, nodes.len());
    for sweep in 0..SWEEPS {
        let forward = sweep % 2 == 0;
        let order: Vec<usize> = if forward {
            (1..columns.len()).collect()
        } else {
            (0..columns.len() - 1).rev().collect()
        };
        for c in order {
            let mut keyed: Vec<(f64, usize)> = columns[c]
                .iter()
                .map(|&n| {
                    let (sum, count) = adj[n]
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
                })
                .collect();
            keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
            columns[c] = keyed.into_iter().map(|(_, n)| n).collect();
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
            let mut keyed: Vec<(f64, Pin)> = pins
                .drain(..)
                .enumerate()
                .map(|(k, p)| {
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
                })
                .collect();
            keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
            for (k, (_, mut p)) in keyed.into_iter().enumerate() {
                p.y = node.y + first_row + 2 * k as i64;
                pins.push(p);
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
    let label = |pos: Point, text: &str, anchor: Anchor| SceneItem {
        layer: LayerId::LABELS,
        design_ref: None,
        primitive: Primitive::Label {
            pos,
            text: SmolStr::from(text),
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
