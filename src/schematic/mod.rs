//! Structural schematic layout for one module.
//!
//! Ports, instances and `assign` statements become boxes placed in columns
//! (Sugiyama: cycle breaking, longest-path layering, barycenter ordering).
//! Nets are routed by [`route`] through the channels between columns.
//! Coordinates are integer grid cells; pins on the right side of a box sit on
//! even rows and pins on the left side on odd rows, so horizontal stubs that
//! enter a channel from opposite sides never share a row. A pin connected to
//! several nets takes one row per net.

pub mod cluster;
pub mod compact;
pub mod compare;
pub mod cone;
mod route;

pub use compare::{CompareMap, CompareSummary, append_compare_highlights};
pub use cone::{
    ConeDir, ConeExcluded, ConeOptions, ConeResult, apply_cone_overlay, compute_cone,
    compute_cone_with_options, compute_cone_with_options_bit, strip_cone_overlay,
};

use std::collections::HashMap;
use std::iter;
use std::ops::Range;

use sililand_core::bit::{BitKey, bit_keys};
use smol_str::{SmolStr, format_smolstr};

use crate::ir::{
    AssignEdge, Design, DesignRef, Instance, InstanceId, Module, ModuleId, ModuleKind, NetId,
    NetKind, Port, PortDir, PortId,
};
use crate::scene::{
    Anchor, LayerId, MarkerKind, Point, Primitive, Rgba, Scene, SceneItem, SymbolData,
};

const V_GAP: i64 = 4;
const SWEEPS: usize = 4;
/// Row offset of the first pin below a box top; later pins follow every 2 rows.
const LEFT_PIN_ROW: i64 = 3;
const RIGHT_PIN_ROW: i64 = 2;
/// Longest `assign` title and constant pin label, `...` included.
const TITLE_MAX: usize = 32;

const BLOCK_COLOR: Rgba = Rgba::rgb(120, 190, 255);
const BLACKBOX_COLOR: Rgba = Rgba::rgb(150, 155, 170);
const GATE_COLOR: Rgba = Rgba::rgb(110, 220, 210);
const ASSIGN_COLOR: Rgba = Rgba::rgb(180, 170, 230);
const PORT_COLOR: Rgba = Rgba::rgb(240, 140, 210);
const LABEL_COLOR: Rgba = Rgba::rgb(230, 235, 245);

/// A pin and the rows of its nets: net `k` sits on row `y + 2 * k`.
struct Pin {
    label: SmolStr,
    nets: Vec<NetId>,
    /// The bits of `nets` it carries, by net; empty when it carries them whole.
    keys: Vec<BitKey>,
    y: i64,
}

impl Pin {
    /// One row per net, or a single row for a pin without nets.
    fn rows(&self) -> i64 {
        self.nets.len().max(1) as i64
    }

    fn row_ys(&self) -> impl Iterator<Item = i64> + '_ {
        (0..self.rows()).map(|k| self.y + 2 * k)
    }

    fn bit_keys(&self) -> impl Iterator<Item = BitKey> + '_ {
        let whole: &[NetId] = if self.keys.is_empty() {
            &self.nets
        } else {
            &[]
        };
        (whole.iter().map(|&n| BitKey::Whole(n))).chain(self.keys.iter().copied())
    }
}

#[derive(Clone, Copy)]
enum NodeKind {
    Port(PortId, PortDir),
    Instance(InstanceId, ModuleKind),
    Assign,
    /// A card without pins standing for what a compact layout left out.
    Stub,
}

/// A box in the schematic. Left pins are loads, right pins are drivers.
struct Node {
    kind: NodeKind,
    /// An instance holding state (a register or latch): a loop's boundary.
    seq: bool,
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
        let rows = |pins: &[Pin]| pins.iter().map(Pin::rows).sum::<i64>();
        let (w, h) = match kind {
            NodeKind::Port(..) => (text_len(&title) + 3, 4),
            _ => {
                let (wl, wr) = (widest(&left), widest(&right));
                let pins = match kind {
                    // The gate text is centred on a row pin labels may share.
                    NodeKind::Instance(_, ModuleKind::PrimitiveGate(gate)) => {
                        2 * wl.max(wr) + text_len(gate.symbol_text()) + 6
                    }
                    _ => wl + wr + 5,
                };
                let w = (text_len(&title) + 4).max(pins).max(8);
                (w, (2 * rows(&left).max(rows(&right)) + 2).max(4))
            }
        };
        Self {
            kind,
            seq: false,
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

    /// A port that drives its net into the module: inputs, and inouts whose
    /// net has loads but no other driver.
    fn is_input_port(&self) -> bool {
        matches!(self.kind, NodeKind::Port(..)) && self.left.is_empty()
    }
}

fn text_len(s: &str) -> i64 {
    s.chars().count() as i64
}

/// `text` cut to [`TITLE_MAX`] characters, ending in ASCII `...` when cut.
fn shorten(text: SmolStr) -> SmolStr {
    if text.chars().count() <= TITLE_MAX {
        return text;
    }
    text.chars()
        .take(TITLE_MAX - 3)
        .chain("...".chars())
        .collect()
}

fn pin(label: SmolStr, nets: Vec<NetId>) -> Pin {
    Pin {
        label,
        nets,
        keys: Vec::new(),
        y: 0,
    }
}

pub fn layout_module(design: &Design, module_id: ModuleId) -> Scene {
    layout_module_with_pg(design, module_id, false)
}

/// Lays out `module_id`; when `show_pg` is `false`, Liberty `pg_pin`
/// connections are hidden for readability.
pub fn layout_module_with_pg(design: &Design, module_id: ModuleId, show_pg: bool) -> Scene {
    let module = design.module(module_id);
    let (mut nodes, groups) = build_nodes(design, module, show_pg, None);
    let (mut edges, hubs) = signal_edges(&nodes, &groups);
    drop(groups);
    let columns = order_columns(&mut nodes, &mut edges, hubs);
    drop(edges);
    place_rows(&mut nodes, &columns);
    order_pins(&mut nodes);

    let mut scene = Scene::new(module_id, module.name.clone());
    // Each pin's net draws at most a stub, a marker and two junctions (one at
    // the pin, one where its track meets a row); each box its outline, title
    // and pin labels.
    let wires: usize = nodes.iter().map(|n| pin_nets(n).count()).sum();
    let boxes: usize = nodes.iter().map(|n| 2 + n.left.len() + n.right.len()).sum();
    if let Some(items) = wires.checked_mul(4).and_then(|w| w.checked_add(boxes)) {
        scene.items.reserve(items);
    }
    route::route(module_id, module, &mut nodes, &columns, &mut scene);
    drop(columns);
    emit_nodes(module_id, &nodes, &mut scene);
    scene.items.shrink_to_fit();
    scene
}

/// The boxes of `module`, or of what `keep` keeps of it in its local nets,
/// and the bit groups their pins connect through.
fn build_nodes(
    design: &Design,
    module: &Module,
    show_pg: bool,
    keep: Option<&Keep>,
) -> (Vec<Node>, BitGroups) {
    let local = |n: NetId| keep.map_or(Some(n), |k| k.local(n));
    let port_net = |port: &Port| port.net_id.or_else(|| module.find_net(&port.name));
    let (insts, assigns): (Vec<&Instance>, Vec<&AssignEdge>) = match keep {
        Some(k) => (
            k.insts.iter().map(|&i| module.instance(i)).collect(),
            k.assigns.iter().map(|&a| &module.assigns[a]).collect(),
        ),
        None => (
            module.instances.iter().collect(),
            module.assigns.iter().collect(),
        ),
    };
    let is_supply = |n: &NetId| {
        let net = module.net(*n);
        !net.is_port && matches!(net.kind, NetKind::Supply0 | NetKind::Supply1)
    };
    // Direction and Liberty power-pin flag of each child port by name; the
    // first of a repeated name wins.
    let mut child_ports: Vec<Option<HashMap<&str, (PortDir, bool)>>> = iter::repeat_with(|| None)
        .take(design.modules.len())
        .collect();
    // Every instance's shown pins in connection order, instance `i` owning
    // `starts[i]..starts[i + 1]`, and whether each is a load where the child
    // port says so (inouts and unknown ports are sided below).
    let count = insts.iter().map(|i| i.connections.len()).sum();
    let (mut pins, mut loads) = (Vec::with_capacity(count), Vec::with_capacity(count));
    let mut starts = Vec::with_capacity(insts.len() + 1);
    starts.push(0);
    for inst in &insts {
        let child = design.module(inst.module_id);
        let id = inst.module_id;
        // Directions and power pins as the design's pin hints read them.
        let pin = |name: &str, dir| {
            let dir = design.effective_pin_dir(id, name, dir).0;
            (dir, design.is_effective_pg_pin(id, name).is_some())
        };
        let ports = child_ports[id.index()].get_or_insert_with(|| {
            let mut by_name = HashMap::with_capacity(child.ports.len());
            for p in &child.ports {
                (by_name.entry(p.name.as_str())).or_insert_with(|| pin(&p.name, p.dir));
            }
            by_name
        });
        for conn in &inst.connections {
            let (name, dir, is_pg) = match &conn.port_name {
                Some(name) => {
                    let (dir, is_pg) = (ports.get(name.as_str()).copied())
                        .unwrap_or_else(|| pin(name, PortDir::InOut));
                    (Some(name), Some(dir), is_pg)
                }
                None => match child.ports.get(conn.port_index) {
                    Some(p) => {
                        let (dir, is_pg) = ports[p.name.as_str()];
                        (Some(&p.name), Some(dir), is_pg)
                    }
                    None => (None, None, false),
                },
            };
            // Liberty power pins show only when asked for, then wired like signals.
            if is_pg && !show_pg {
                continue;
            }
            let label = name
                .cloned()
                .unwrap_or_else(|| SmolStr::from(format!("#{}", conn.port_index)));
            let mut nets = sorted_unique(&conn.net_ids);
            // A signal pin on internal supply nets is tied off like a constant.
            if !is_pg && !nets.is_empty() && nets.iter().all(is_supply) {
                nets.clear();
            }
            // A pin tied to a constant shows it, gets no wire and reads it on the left.
            let tied = nets.is_empty() && !conn.expr.is_empty();
            let label = if tied {
                shorten(format_smolstr!("{label}={}", conn.expr))
            } else {
                label
            };
            let dir = dir.filter(|d| *d != PortDir::InOut);
            loads.push(if tied {
                Some(true)
            } else {
                dir.map(|d| d == PortDir::Input)
            });
            let keys = bit_keys(module, &nets, &conn.expr);
            let mut pin = Pin {
                label,
                nets,
                keys,
                y: 0,
            };
            if let Some(k) = keep {
                k.narrow(&mut pin);
            }
            pins.push(pin);
        }
        starts.push(pins.len());
    }
    // Each assign reads the nets of its right side and drives those of its
    // left, one pin per net.
    let assign_pins = |nets: &[NetId], expr: &str| -> Vec<Pin> {
        let nets = sorted_unique(nets);
        let keys = bit_keys(module, &nets, expr);
        let mut rest = &keys[..];
        (nets.into_iter())
            .filter_map(|n| {
                let (own, tail) = rest.split_at(rest.partition_point(|k| k.net() == n));
                rest = tail;
                let whole = own.iter().all(|k| matches!(k, BitKey::Whole(_)));
                let mut pin = Pin {
                    label: module.net(n).name.clone(),
                    nets: vec![n],
                    keys: if whole { Vec::new() } else { own.to_vec() },
                    y: 0,
                };
                if let Some(k) = keep {
                    k.narrow(&mut pin);
                }
                (!pin.nets.is_empty()).then_some(pin)
            })
            .collect()
    };
    let assign_nodes: Vec<(Vec<Pin>, Vec<Pin>)> = (assigns.iter())
        .map(|a| {
            let rhs = assign_pins(&a.rhs_nets, &a.rhs_expr);
            (rhs, assign_pins(&a.lhs_nets, &a.lhs_expr))
        })
        .collect();
    let split = (pins.iter())
        .chain(
            assign_nodes
                .iter()
                .flat_map(|(rhs, lhs)| rhs.iter().chain(lhs)),
        )
        .flat_map(|p| &p.keys);
    let nets = keep.map_or(module.nets.len(), |k| k.nets.len());
    let groups = BitGroups::new(nets, split.copied());

    // Bit groups with a known driver or load.
    let (mut driven, mut loaded) = (vec![false; groups.len()], vec![false; groups.len()]);
    let mark = |known: &mut [bool], p: &Pin, drive: bool| {
        for key in p.bit_keys() {
            groups.each(key, drive, |g| known[g] = true);
        }
    };
    let inputs = module.ports.iter().filter(|p| p.dir == PortDir::Input);
    for net in inputs.filter_map(port_net).filter_map(local) {
        groups.each(BitKey::Whole(net), true, |g| driven[g] = true);
    }
    for (rhs, lhs) in &assign_nodes {
        lhs.iter().for_each(|p| mark(&mut driven, p, true));
        rhs.iter().for_each(|p| mark(&mut loaded, p, false));
    }
    // A pin of unknown direction may read its nets.
    for (load, p) in loads.iter().zip(&pins) {
        if *load == Some(false) {
            mark(&mut driven, p, true);
        } else {
            mark(&mut loaded, p, false);
        }
    }
    // An inout port drives a net that may have loads and has no other driver
    // (the first group of a net takes a driver of any bit).
    let mut nodes = Vec::new();
    let kept_port = |p: &&Port| keep.is_none_or(|k| k.ports.binary_search(&p.id).is_ok());
    for port in module.ports.iter().filter(kept_port) {
        let mut p = pin(port.name.clone(), port_net(port).into_iter().collect());
        if let Some(k) = keep {
            k.narrow(&mut p);
        }
        let net = p.nets.first().copied();
        let drives = match (port.dir, net) {
            (PortDir::Input, _) => true,
            (PortDir::InOut, Some(n))
                if groups.of_net(n).any(|g| loaded[g]) && !driven[groups.of_net(n).start] =>
            {
                groups.each(BitKey::Whole(n), true, |g| driven[g] = true);
                true
            }
            _ => false,
        };
        let title = p.label.clone();
        let (left, right) = if drives {
            (vec![], vec![p])
        } else {
            (vec![p], vec![])
        };
        let kind = NodeKind::Port(port.id, port.dir);
        nodes.push(Node::new(kind, title, left, right));
    }
    side_unknown_pins(&groups, &pins, &starts, &mut loads, &mut driven);

    let mut pins = pins.into_iter().zip(loads);
    for (i, inst) in insts.iter().enumerate() {
        let kind = design.module(inst.module_id).kind;
        let (mut left, mut right) = (Vec::new(), Vec::new());
        for (p, load) in pins.by_ref().take(starts[i + 1] - starts[i]) {
            if load == Some(true) {
                left.push(p)
            } else {
                right.push(p)
            }
        }
        // Yosys names its own cells `$type$file:line$n`; the cell type is enough.
        let title = match kind {
            ModuleKind::PrimitiveGate(_) if inst.name.starts_with('$') => inst.module_name.clone(),
            _ => [&inst.name, " : ", &inst.module_name].into_iter().collect(),
        };
        let mut node = Node::new(NodeKind::Instance(inst.id, kind), title, left, right);
        node.seq = design.effective_seq(inst.module_id).is_some();
        nodes.push(node);
    }

    for (a, (rhs, lhs)) in assigns.iter().zip(assign_nodes) {
        // The full expression stays on the AssignEdge.
        let title = shorten([&a.lhs_expr, " = ", &a.rhs_expr].into_iter().collect());
        nodes.push(Node::new(NodeKind::Assign, title, rhs, lhs));
    }
    (nodes, groups)
}

/// Sides the instance pins of unknown direction (black boxes, positional
/// pins past the port list, inouts) from the known drivers: a pin each of
/// whose bit keys reads a driven group is a load, and an instance with a
/// load drives the groups of its other such pins, which may give the next
/// instance of a chain its driver. Pins still unknown once nothing changes
/// are drivers. Instance `i` owns `pins[starts[i]..starts[i + 1]]`.
fn side_unknown_pins(
    groups: &BitGroups,
    pins: &[Pin],
    starts: &[usize],
    loads: &mut [Option<bool>],
    driven: &mut [bool],
) {
    if !loads.contains(&None) {
        return;
    }
    let owner = |k: usize| starts.partition_point(|&s| s <= k) - 1;
    // Per unknown pin, its keys reading no driven group yet; per such key
    // (an entry), its pin and a (group, entry) pair for each group it reads.
    let mut waiting = vec![0u32; pins.len()];
    let (mut entry_pin, mut waits) = (Vec::new(), Vec::new());
    for (k, p) in pins.iter().enumerate().filter(|(k, _)| loads[*k].is_none()) {
        for key in p.bit_keys() {
            let mut ready = false;
            groups.each(key, false, |g| ready |= driven[g]);
            if !ready {
                groups.each(key, false, |g| waits.push((g, entry_pin.len())));
                entry_pin.push(k);
                waiting[k] += 1;
            }
        }
    }
    waits.sort_unstable();
    let mut done = vec![false; entry_pin.len()];
    let mut newly = Vec::new();
    let mut drive = |i: usize, loads: &mut [Option<bool>], newly: &mut Vec<usize>| {
        for k in starts[i]..starts[i + 1] {
            if loads[k].is_none() {
                loads[k] = Some(false);
                for key in pins[k].bit_keys() {
                    groups.each(key, true, |g| {
                        if !std::mem::replace(&mut driven[g], true) {
                            newly.push(g);
                        }
                    });
                }
            }
        }
    };
    for (k, p) in pins.iter().enumerate() {
        if loads[k].is_none() && !p.nets.is_empty() && waiting[k] == 0 {
            loads[k] = Some(true);
        }
    }
    for i in 0..starts.len() - 1 {
        if loads[starts[i]..starts[i + 1]].contains(&Some(true)) {
            drive(i, loads, &mut newly);
        }
    }
    while let Some(g) = newly.pop() {
        let first = waits.partition_point(|w| w.0 < g);
        for &(_, e) in waits[first..].iter().take_while(|w| w.0 == g) {
            if std::mem::replace(&mut done[e], true) {
                continue;
            }
            let k = entry_pin[e];
            waiting[k] -= 1;
            if waiting[k] == 0 && loads[k].is_none() {
                loads[k] = Some(true);
                drive(owner(k), loads, &mut newly);
            }
        }
    }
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

/// A bit group with at least two drivers and two loads and more driver-load
/// pairs than this links them through a hub node.
const HUB_PAIRS: usize = 64;

/// Directed driver -> load node pairs in ascending order, one per pair
/// regardless of net count, and the number of hub nodes (numbered from
/// `nodes.len()`) that stand in for the pairs of crowded bit groups.
fn signal_edges(nodes: &[Node], groups: &BitGroups) -> (Vec<(u32, u32)>, usize) {
    let id = |i: usize| {
        (u32::try_from(i).ok())
            .filter(|&i| i < u32::MAX)
            .expect("fewer than u32::MAX schematic nodes and bit groups")
    };
    // (group, is load, node), so each group lists its drivers before its loads.
    let mut pins: Vec<(u32, bool, u32)> = Vec::new();
    for (i, node) in nodes.iter().enumerate() {
        for (side, load) in [(&node.right, false), (&node.left, true)] {
            for key in side.iter().flat_map(Pin::bit_keys) {
                groups.each(key, !load, |g| pins.push((id(g), load, id(i))));
            }
        }
    }
    pins.sort_unstable();
    pins.dedup();
    // Counted first, then filled.
    let (mut edges, mut hubs) = (Vec::new(), 0);
    let (mut drivers, mut loads) = (Vec::new(), Vec::new());
    for fill in [false, true] {
        let (mut count, mut used) = (0usize, 0usize);
        for group in pins.chunk_by(|a, b| a.0 == b.0) {
            let (d, l) = group.split_at(group.partition_point(|p| !p.1));
            drivers.clear();
            drivers.extend(d.iter().map(|p| p.2));
            loads.clear();
            loads.extend(l.iter().map(|p| p.2));
            let (dn, ln) = (drivers.len(), loads.len());
            let hub = (dn >= 2 && ln >= 2 && dn.checked_mul(ln).is_none_or(|p| p > HUB_PAIRS))
                .then(|| {
                    used += 1;
                    id(nodes
                        .len()
                        .checked_add(used - 1)
                        .expect("hub count fits usize"))
                });
            group_edges(&drivers, &loads, hub, |a, b| {
                if fill {
                    edges.push((a, b));
                } else {
                    count += 1;
                }
            });
        }
        if fill {
            hubs = used;
        } else {
            edges.reserve_exact(count);
        }
    }
    drop(pins);
    edges.sort_unstable();
    edges.dedup();
    edges.shrink_to_fit();
    (edges, hubs)
}

/// Pushes the edges between the (ascending) drivers and loads of one bit
/// group: every pair but a node with itself, or through `hub`. A node alone
/// in both lists keeps its direct edges, so the hub adds no loop through it.
fn group_edges(drivers: &[u32], loads: &[u32], hub: Option<u32>, mut push: impl FnMut(u32, u32)) {
    let is_load = |d: &u32| loads.binary_search(d).is_ok();
    let lone = hub.is_none() || drivers.iter().filter(|d| is_load(d)).count() == 1;
    for &d in drivers {
        match hub {
            Some(h) if !(lone && is_load(&d)) => push(d, h),
            _ => loads.iter().filter(|&&l| l != d).for_each(|&l| push(d, l)),
        }
    }
    if let Some(h) = hub {
        loads.iter().for_each(|&l| push(h, l));
    }
}

/// Assigns `Node::col` and returns the node order inside each column.
/// `edges` (sorted, distinct) may run through `hubs` hub nodes numbered from
/// `nodes.len()`: a hub takes no column, and an edge into one adds none.
fn order_columns(nodes: &mut [Node], edges: &mut Vec<(u32, u32)>, hubs: usize) -> Vec<Vec<usize>> {
    let real = nodes.len();
    let total = real.checked_add(hubs).expect("node count fits usize");
    let csr_len = total.checked_add(1).expect("node count fits usize");
    // `edges` is sorted, so each node's targets are one ascending run of it.
    let out_starts = |edges: &[(u32, u32)]| {
        let mut out_start = vec![0; csr_len];
        for &(a, _) in edges {
            out_start[a as usize + 1] += 1;
        }
        for i in 0..total {
            out_start[i + 1] += out_start[i];
        }
        out_start
    };
    let mut out_start = out_starts(edges);
    // A register's outputs inside a loop are its feedback: they leave the
    // column order, so the loop reads from its inputs through the register.
    let component = components(&out_start, edges);
    let is_dff = |u: usize| u < real && nodes[u].seq;
    let feedback =
        |u: u32, v: u32| is_dff(u as usize) && component[u as usize] == component[v as usize];
    // Cutting a register's edge into a hub of its loop would cut its loads
    // outside the loop too, so those get direct edges.
    let mut outside = Vec::new();
    for &(u, h) in edges.iter() {
        if h as usize >= real && feedback(u, h) {
            let targets = &edges[out_start[h as usize]..out_start[h as usize + 1]];
            outside.extend(
                (targets.iter())
                    .filter(|&&(_, l)| component[l as usize] != component[u as usize])
                    .map(|&(_, l)| (u, l)),
            );
        }
    }
    if !outside.is_empty() {
        edges.extend(outside);
        edges.sort_unstable();
        edges.dedup();
        out_start = out_starts(edges);
    }
    let mut cut: Vec<bool> = edges.iter().map(|&(u, v)| feedback(u, v)).collect();
    drop(component);

    // DFS from ports first (declaration order), then instances: edges back to
    // a node still on the stack close a feedback loop the registers left, and
    // are cut too. Each node's targets are visited from the highest index down.
    let mut finished: Vec<u32> = Vec::with_capacity(total);
    let mut state = vec![0u8; total]; // 0 new, 1 on the stack, 2 finished
    // (node, end of its targets not yet visited)
    let mut stack: Vec<(u32, usize)> = Vec::new();
    for start in 0..total {
        if state[start] != 0 {
            continue;
        }
        state[start] = 1;
        stack.push((start as u32, out_start[start + 1]));
        while let Some(top) = stack.last_mut() {
            let u = top.0 as usize;
            if top.1 == out_start[u] {
                state[u] = 2;
                finished.push(top.0);
                stack.pop();
                continue;
            }
            top.1 -= 1;
            let e = top.1;
            if cut[e] {
                continue;
            }
            let v = edges[e].1;
            match state[v as usize] {
                0 => {
                    state[v as usize] = 1;
                    stack.push((v, out_start[v as usize + 1]));
                }
                1 => cut[e] = true,
                _ => {}
            }
        }
    }
    drop(state);

    // Longest path over reverse postorder with cut edges left out. Reversing
    // a back edge (u, v) would only require col(v) < col(u), which the DFS
    // tree path v -> .. -> u already enforces.
    let mut col: Vec<usize> = (0..total)
        .map(|u| usize::from(u < real && !nodes[u].is_input_port()))
        .collect();
    for &u in finished.iter().rev() {
        let u = u as usize;
        for e in out_start[u]..out_start[u + 1] {
            if !cut[e] {
                let v = edges[e].1 as usize;
                col[v] = col[v].max(col[u] + usize::from(v < real));
            }
        }
    }
    drop(cut);
    drop(finished);
    for (node, &c) in nodes.iter_mut().zip(&col) {
        node.col = c;
    }
    drop(col);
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
    // node's neighbours are listed in edge order; a hub stands for its own.
    let mut adj_start = vec![0; csr_len];
    for &(a, b) in edges.iter() {
        adj_start[a as usize + 1] += 1;
        adj_start[b as usize + 1] += 1;
    }
    for i in 0..total {
        adj_start[i + 1] += adj_start[i];
    }
    let mut adj = vec![0u32; edges.len().checked_mul(2).expect("edge count fits usize")];
    let mut fill = adj_start.clone();
    for &(a, b) in edges.iter() {
        for (from, to) in [(a, b), (b, a)] {
            adj[fill[from as usize]] = to;
            fill[from as usize] += 1;
        }
    }
    drop(fill);
    let adj = |n: usize| &adj[adj_start[n]..adj_start[n + 1]];
    let mut pos = fractional_positions(&columns, real);
    // Per hub: (position sum, count) of its neighbours on the swept side, and
    // the sweep step it was taken at.
    let mut hub_sums = vec![(0.0, 0usize, usize::MAX); hubs];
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
            let step = sweep * columns.len() + c;
            let side = |m: usize| {
                if forward {
                    nodes[m].col < c
                } else {
                    nodes[m].col > c
                }
            };
            keyed.clear();
            keyed.extend(columns[c].iter().map(|&n| {
                let (mut sum, mut count) = (0.0, 0);
                for &m in adj(n) {
                    let m = m as usize;
                    if m < real {
                        if side(m) {
                            sum += pos[m];
                            count += 1;
                        }
                        continue;
                    }
                    let hub = &mut hub_sums[m - real];
                    if hub.2 != step {
                        let (s, k) = (adj(m).iter().map(|&x| x as usize))
                            .filter(|&x| side(x))
                            .fold((0.0, 0), |(s, k), x| (s + pos[x], k + 1));
                        *hub = (s, k, step);
                    }
                    sum += hub.0;
                    count += hub.1;
                }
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

/// The strongly connected component of each node (iterative Tarjan) over
/// `edges`, sorted by source, whose targets of node `u` are
/// `edges[out_start[u]..out_start[u + 1]]`.
fn components(out_start: &[usize], edges: &[(u32, u32)]) -> Vec<usize> {
    const NONE: usize = usize::MAX;
    let n = out_start.len() - 1;
    let (mut index, mut low, mut component) = (vec![NONE; n], vec![0; n], vec![NONE; n]);
    let (mut next, mut found) = (0, 0);
    // Nodes not yet in a component, and the DFS path with each node's next edge.
    let (mut open, mut path) = (Vec::new(), Vec::new());
    for root in 0..n {
        if index[root] != NONE {
            continue;
        }
        index[root] = next;
        low[root] = next;
        next += 1;
        open.push(root);
        path.push((root, out_start[root]));
        while let Some((u, e)) = path.last_mut() {
            let u = *u;
            if *e < out_start[u + 1] {
                let v = edges[*e].1 as usize;
                *e += 1;
                if index[v] == NONE {
                    index[v] = next;
                    low[v] = next;
                    next += 1;
                    open.push(v);
                    path.push((v, out_start[v]));
                } else if component[v] == NONE {
                    low[u] = low[u].min(index[v]);
                }
                continue;
            }
            path.pop();
            if let Some(&(parent, _)) = path.last() {
                low[parent] = low[parent].min(low[u]);
            }
            if low[u] == index[u] {
                while let Some(w) = open.pop() {
                    component[w] = found;
                    if w == u {
                        break;
                    }
                }
                found += 1;
            }
        }
    }
    component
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
    let centers: Vec<i128> = nodes.iter().map(|n| i128::from(n.y + n.h / 2)).collect();
    // Per net: (sum of centres, count) over every pin occurrence on it.
    let net_count = nodes.iter().flat_map(pin_nets).max().map_or(0, |n| n + 1);
    let mut per_net = vec![(0i128, 0i128); net_count];
    for (node, &center) in nodes.iter().zip(&centers) {
        for n in pin_nets(node) {
            per_net[n].0 += center;
            per_net[n].1 += 1;
        }
    }
    let mut keyed: Vec<(f64, Pin)> = Vec::new();
    for (i, node) in nodes.iter_mut().enumerate() {
        // Node i is left out of its own keys. The sums stay exact integers
        // and equal the mean over the peers.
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
                    let (sum, count) = p.nets.iter().fold((0i128, 0i128), |(sum, count), n| {
                        let (s, c) = per_net[n.index()];
                        (sum + s, count + c)
                    });
                    let key = if count > 0 {
                        sum as f64 / count as f64
                    } else {
                        (node.y + first_row) as f64 + k as f64
                    };
                    (key, p)
                }));
                keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
                pins.extend(keyed.drain(..).map(|(_, p)| p));
            }
            let mut y = node.y + first_row;
            for p in pins.iter_mut() {
                p.y = y;
                y += 2 * p.rows();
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
            // The marker sits on the side away from the module's wires.
            let (y, marker_x) = if node.is_input_port() {
                (y0 + RIGHT_PIN_ROW, x0)
            } else {
                (y0 + LEFT_PIN_ROW, x1)
            };
            let kind = match dir {
                PortDir::Input => MarkerKind::PortIn,
                PortDir::Output => MarkerKind::PortOut,
                PortDir::InOut => MarkerKind::PortInOut,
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
                    primitive: Primitive::Symbol(Box::new(SymbolData {
                        min: pt(x0, y0),
                        max: pt(x1, y0 + node.h),
                        kind: gate,
                        pin_ys_left: row_ys(&node.left),
                        pin_ys_right: row_ys(&node.right),
                        stroke: GATE_COLOR,
                        fill: None,
                    })),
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
                    NodeKind::Stub => (None, BLACKBOX_COLOR, false),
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

/// Every row of every pin on one side.
fn row_ys(pins: &[Pin]) -> Vec<f64> {
    pins.iter()
        .flat_map(Pin::row_ys)
        .map(|y| y as f64)
        .collect()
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

/// What a compact layout draws of a module: instances, ports and assigns
/// (by index), ascending, and the bits of the nets wired between them, which
/// it numbers `0..nets.len()` while it places the boxes.
struct Keep {
    insts: Vec<InstanceId>,
    ports: Vec<PortId>,
    assigns: Vec<usize>,
    /// By net: a whole net alone, else its disjoint bit ranges.
    bits: Vec<BitKey>,
    /// The nets of `bits`, ascending: local net `i` is `nets[i]`.
    nets: Vec<NetId>,
}

impl Keep {
    fn new(
        mut insts: Vec<InstanceId>,
        mut ports: Vec<PortId>,
        mut assigns: Vec<usize>,
        bits: &[BitKey],
    ) -> Self {
        insts.sort_unstable();
        insts.dedup();
        ports.sort_unstable();
        ports.dedup();
        assigns.sort_unstable();
        assigns.dedup();
        let mut sorted = bits.to_vec();
        sort_keys(&mut sorted);
        let mut bits: Vec<BitKey> = Vec::with_capacity(sorted.len());
        for k in sorted {
            match (bits.last_mut(), k) {
                (Some(BitKey::Whole(n)), _) if *n == k.net() => {}
                (Some(BitKey::Bits(n, _, hi)), BitKey::Bits(m, lo, top))
                    if *n == m && lo <= *hi =>
                {
                    *hi = (*hi).max(top);
                }
                _ => bits.push(k),
            }
        }
        let mut nets: Vec<NetId> = bits.iter().map(|k| k.net()).collect();
        nets.dedup();
        Self {
            insts,
            ports,
            assigns,
            bits,
            nets,
        }
    }

    /// Boxes, as [`build_nodes`] makes them.
    fn len(&self) -> usize {
        self.insts.len() + self.ports.len() + self.assigns.len()
    }

    fn local(&self, n: NetId) -> Option<NetId> {
        let i = self.nets.binary_search(&n).ok()?;
        Some(NetId(i as u32))
    }

    /// Narrows `pin` to the kept bits of its nets, in local nets; a pin that
    /// loses bits of a bus it keeps names the bits it keeps.
    fn narrow(&self, pin: &mut Pin) {
        let mut kept: Vec<BitKey> = Vec::new();
        let mut lost = false;
        for k in pin.bit_keys() {
            let at = self.bits.partition_point(|b| b.net() < k.net());
            for &b in self.bits[at..].iter().take_while(|b| b.net() == k.net()) {
                if let Some(m) = meet(k, b) {
                    lost |= m != k;
                    kept.push(m);
                }
            }
        }
        if lost {
            let mut label = String::from(pin.label.as_str()) + " ";
            for k in &kept {
                match *k {
                    BitKey::Bits(_, lo, hi) if lo == hi => label += &format!("[{lo}]"),
                    BitKey::Bits(_, lo, hi) => label += &format!("[{hi}:{lo}]"),
                    BitKey::Whole(_) => {}
                }
            }
            pin.label = shorten(label.into());
        }
        let to_local = |n: NetId| self.local(n).expect("a kept net");
        pin.nets = kept.iter().map(|k| to_local(k.net())).collect();
        pin.nets.dedup();
        pin.keys = if kept.iter().all(|k| matches!(k, BitKey::Whole(_))) {
            Vec::new()
        } else {
            kept.iter().map(|&k| rekey(k, to_local(k.net()))).collect()
        };
    }

    /// Puts the module's own nets back on the pins of `nodes`.
    fn restore(&self, nodes: &mut [Node]) {
        for p in nodes
            .iter_mut()
            .flat_map(|n| n.left.iter_mut().chain(&mut n.right))
        {
            for n in &mut p.nets {
                *n = self.nets[n.index()];
            }
            for k in &mut p.keys {
                *k = rekey(*k, self.nets[k.net().index()]);
            }
        }
    }
}

/// The bits `a` and `b` share.
fn meet(a: BitKey, b: BitKey) -> Option<BitKey> {
    match (a, b) {
        _ if !a.overlaps(b) => None,
        (BitKey::Whole(_), k) | (k, BitKey::Whole(_)) => Some(k),
        (BitKey::Bits(n, a0, a1), BitKey::Bits(_, b0, b1)) => {
            Some(BitKey::Bits(n, a0.max(b0), a1.min(b1)))
        }
    }
}

/// `k` on net `n`.
fn rekey(k: BitKey, n: NetId) -> BitKey {
    match k {
        BitKey::Whole(_) => BitKey::Whole(n),
        BitKey::Bits(_, lo, hi) => BitKey::Bits(n, lo, hi),
    }
}

/// By net, a whole key first, then by range; duplicates dropped.
fn sort_keys(keys: &mut Vec<BitKey>) {
    keys.sort_unstable_by_key(|&k| match k {
        BitKey::Whole(n) => (n, false, 0, 0),
        BitKey::Bits(n, lo, hi) => (n, true, lo, hi),
    });
    keys.dedup();
}

/// Bit groups of a module's nets, numbered so that a driver key and a load
/// key share a group exactly when their bits overlap. A net no `Bits` key
/// splits is one group. A split net has a group for drivers of any of its
/// bits and whole loads, one for whole drivers and split loads, then one per
/// segment between consecutive key boundaries.
struct BitGroups {
    /// Nets; when no key splits one, `start` is empty and net `n` is group `n`.
    nets: usize,
    /// Net `n` owns groups `start[n]..start[n + 1]`.
    start: Vec<usize>,
    /// Net `n` owns boundaries `bounds[bound_start[n]..bound_start[n + 1]]`.
    bound_start: Vec<usize>,
    bounds: Vec<i64>,
}

impl BitGroups {
    /// Groups for `nets` nets split by every `Bits` key of `keys`.
    fn new(nets: usize, keys: impl Iterator<Item = BitKey>) -> Self {
        let mut cuts: Vec<(NetId, i64)> = Vec::new();
        for key in keys {
            if let BitKey::Bits(n, lo, hi) = key {
                cuts.extend([(n, i64::from(lo)), (n, i64::from(hi) + 1)]);
            }
        }
        cuts.sort_unstable();
        cuts.dedup();
        if cuts.is_empty() {
            return Self {
                nets,
                start: Vec::new(),
                bound_start: Vec::new(),
                bounds: Vec::new(),
            };
        }
        let mut start = Vec::with_capacity(nets + 1);
        let mut bound_start = Vec::with_capacity(nets + 1);
        let (mut groups, mut c) = (0, 0);
        for n in 0..nets {
            start.push(groups);
            bound_start.push(c);
            let first = c;
            while cuts.get(c).is_some_and(|cut| cut.0.index() == n) {
                c += 1;
            }
            // b boundaries make b - 1 segments after the two whole groups.
            groups += if c == first { 1 } else { 1 + c - first };
        }
        start.push(groups);
        bound_start.push(c);
        let bounds = cuts.into_iter().map(|cut| cut.1).collect();
        Self {
            nets,
            start,
            bound_start,
            bounds,
        }
    }

    fn len(&self) -> usize {
        self.start.last().copied().unwrap_or(self.nets)
    }

    /// The groups of net `n`; the first takes a driver of any of its bits.
    fn of_net(&self, n: NetId) -> Range<usize> {
        if self.start.is_empty() {
            return n.index()..n.index() + 1;
        }
        self.start[n.index()]..self.start[n.index() + 1]
    }

    /// The net of group `g`.
    fn net(&self, g: usize) -> NetId {
        if self.start.is_empty() {
            return NetId(g as u32);
        }
        NetId((self.start.partition_point(|&s| s <= g) - 1) as u32)
    }

    /// Calls `f` with each group a driver (`drive`) or a load of `key` uses.
    fn each(&self, key: BitKey, drive: bool, mut f: impl FnMut(usize)) {
        let n = key.net().index();
        if self.start.is_empty() {
            return f(n);
        }
        let base = self.start[n];
        if self.start[n + 1] - base == 1 {
            return f(base);
        }
        match key {
            BitKey::Whole(_) => {
                f(base);
                if drive {
                    f(base + 1);
                }
            }
            BitKey::Bits(_, lo, hi) => {
                f(if drive { base } else { base + 1 });
                let bounds = &self.bounds[self.bound_start[n]..self.bound_start[n + 1]];
                let first = bounds.partition_point(|&b| b < i64::from(lo));
                let last = bounds.partition_point(|&b| b <= i64::from(hi));
                (first..last).for_each(|s| f(base + 2 + s));
            }
        }
    }
}

/// Instances, assigns and ports past which a module shows [`summary_scene`]
/// instead of its schematic.
pub(crate) const MAX_SCHEMATIC_NODES: usize = 50_000;

/// A card summing up `module_id` without laying it out: its instance,
/// assign, port and pin counts, its most used child modules, and the keys
/// that reach its parts.
pub(crate) fn summary_scene(design: &Design, module_id: ModuleId) -> Scene {
    const CHILD_ROWS: usize = 24;
    let module = design.module(module_id);
    // One pass: instances of each child module and the pin total.
    let mut per_child = vec![0u64; design.modules.len()];
    let mut pins = 0u64;
    for inst in &module.instances {
        per_child[inst.module_id.index()] += 1;
        pins += inst.connections.len() as u64;
    }
    let (instances, assigns, ports) = (
        module.instances.len() as u64,
        module.assigns.len() as u64,
        module.ports.len() as u64,
    );
    let mut children: Vec<(u64, usize)> = (per_child.iter().enumerate())
        .filter(|&(_, &n)| n > 0)
        .map(|(m, &n)| (n, m))
        .collect();
    children.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut lines = vec![
        format_smolstr!(
            "{}: {} boxes and {pins} pins, summarised",
            module.name,
            instances + assigns + ports
        ),
        format_smolstr!("{instances} instances, {assigns} assigns, {ports} ports"),
    ];
    lines.extend(
        (children.iter().take(CHILD_ROWS))
            .map(|&(n, m)| format_smolstr!("{n:>9} x {}", design.modules[m].name)),
    );
    if children.len() > CHILD_ROWS {
        let more = children.len() - CHILD_ROWS;
        lines.push(format_smolstr!("... and {more} more child modules"));
    }
    lines.push(SmolStr::new_static(
        "Tab: module tree   /: search   Enter: open the selection",
    ));
    let mut scene = Scene::new(module_id, module.name.clone());
    let w = lines.iter().map(|l| text_len(l)).max().unwrap_or(0) + 4;
    let h = 2 * lines.len() as i64 + 2;
    scene.push(SceneItem {
        layer: LayerId::BLOCKS,
        design_ref: None,
        primitive: rect(0, 0, w, h, BLOCK_COLOR, false),
    });
    for (k, text) in lines.into_iter().enumerate() {
        scene.push(SceneItem {
            layer: LayerId::LABELS,
            design_ref: None,
            primitive: Primitive::Label {
                pos: pt(2, 2 + 2 * k as i64),
                text,
                anchor: Anchor::Left,
                color: LABEL_COLOR,
            },
        });
    }
    scene
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{BitRange, Instance, Net, PortConn};

    fn module(id: u32, name: &str) -> Module {
        Module {
            id: ModuleId(id),
            name: name.into(),
            kind: ModuleKind::UserModule,
            params: vec![],
            ports: vec![],
            instances: vec![],
            nets: vec![],
            assigns: vec![],
            source_span: None,
        }
    }

    fn net(m: &mut Module, name: &str, range: Option<(i32, i32)>) -> NetId {
        let id = NetId(m.nets.len() as u32);
        m.nets.push(Net {
            id,
            name: name.into(),
            range: range.map(|(msb, lsb)| BitRange::numeric(msb, lsb)),
            is_port: false,
            kind: NetKind::Wire,
        });
        id
    }

    #[test]
    fn bit_keys_keep_declared_bits() {
        let mut m = module(0, "m");
        let b = net(&mut m, "b", Some((7, 0)));
        let y = net(&mut m, "y", Some((0, 3)));
        let s = net(&mut m, "s", None);
        let r = net(&mut m, "r[1]", Some((3, 0)));
        let bits = |n, lo, hi| BitKey::Bits(n, lo, hi);
        for (nets, expr, keys) in [
            (vec![b], "b[3]", vec![bits(b, 3, 3)]),
            (vec![b], "b[3:3]", vec![bits(b, 3, 3)]),
            (vec![b], "{b[3], b[0]}", vec![bits(b, 0, 0), bits(b, 3, 3)]),
            (vec![b], "{b[7:4], b[3:0]}", vec![]),
            (vec![b], "b[7:0]", vec![]),
            (vec![b], "b", vec![]),
            (vec![b], "b[2+:3]", vec![bits(b, 2, 4)]),
            (vec![b], "b[6-:2]", vec![bits(b, 5, 6)]),
            (vec![b], "{4{b[7]}}", vec![bits(b, 7, 7)]),
            (vec![y], "y[1:2]", vec![bits(y, 1, 2)]),
            (vec![y], "y[0:1]", vec![bits(y, 0, 1)]),
            (
                vec![b, s],
                "{s, b[1], 2'b00}",
                vec![bits(b, 1, 1), BitKey::Whole(s)],
            ),
            (vec![b, s], "b[1] & s", vec![]),
            (vec![b, s], "b[1]", vec![]),
            (vec![r], "r[1]", vec![]),
            (vec![r], "r[1][2]", vec![bits(r, 2, 2)]),
        ] {
            assert_eq!(bit_keys(&m, &nets, expr), keys, "{expr}");
        }
    }

    #[test]
    fn bit_groups_meet_where_bits_overlap() {
        let mut m = module(0, "m");
        let b = net(&mut m, "b", Some((7, 0)));
        let keys = [
            BitKey::Whole(b),
            BitKey::Bits(b, 0, 0),
            BitKey::Bits(b, 1, 1),
            BitKey::Bits(b, 0, 3),
        ];
        let groups = BitGroups::new(1, keys.into_iter());
        let of = |key, drive| {
            let mut out = Vec::new();
            groups.each(key, drive, |g| out.push(g));
            out
        };
        let bit = |lo, hi| match (lo, hi) {
            (0, 7) => vec![0, 1, 2, 3, 4, 5, 6, 7],
            (lo, hi) => (lo..=hi).collect(),
        };
        for d in keys {
            for l in keys {
                let range = |k| match k {
                    BitKey::Whole(_) => bit(0, 7),
                    BitKey::Bits(_, lo, hi) => bit(lo, hi),
                };
                let overlap = range(d).iter().any(|i| range(l).contains(i));
                let meet = of(d, true).iter().any(|g| of(l, false).contains(g));
                assert_eq!(meet, overlap, "{d:?} -> {l:?}");
            }
        }
    }

    /// `drivers` instances driving net `w` and `loads` reading it.
    fn fan(drivers: usize, loads: usize) -> Design {
        let mut child = module(1, "c");
        for (name, dir) in [("a", PortDir::Input), ("y", PortDir::Output)] {
            child.ports.push(Port {
                id: PortId(child.ports.len() as u32),
                name: name.into(),
                dir,
                range: None,
                net_id: None,
            });
        }
        let mut top = module(0, "top");
        let w = net(&mut top, "w", None);
        for k in 0..drivers + loads {
            let port = if k < drivers { "y" } else { "a" };
            top.instances.push(Instance {
                id: InstanceId(k as u32),
                name: format_smolstr!("u{k}"),
                module_name: "c".into(),
                module_id: ModuleId(1),
                connections: vec![PortConn {
                    port_name: Some(port.into()),
                    port_index: 0,
                    expr: "w".into(),
                    net_ids: vec![w],
                }],
                source_span: None,
            });
        }
        Design {
            top_modules: vec![ModuleId(0)],
            modules: vec![top, child],
            diagnostics: vec![],
            cell_lib: None,
            pin_hints: None,
        }
    }

    #[test]
    fn repeated_empty_cells_sum_up_as_the_plain_summary() {
        let design = fan(50_001, 0);
        let top = ModuleId(0);
        let here = crate::ir::HierarchyPath(Vec::new());
        let s = cluster::cluster_summary_scene(&design, top, &here, None, 0, None, None);
        assert!(s.cards.is_empty());
        assert_eq!(s.scene, summary_scene(&design, top));
    }

    #[test]
    fn crowded_groups_go_through_a_hub() {
        for (d, l, hubs) in [(8, 8, 0), (5, 13, 1), (1, 100, 0), (100, 1, 0)] {
            let design = fan(d, l);
            let (nodes, groups) = build_nodes(&design, design.module(ModuleId(0)), false, None);
            let (edges, h) = signal_edges(&nodes, &groups);
            assert_eq!(h, hubs, "{d} x {l}");
            assert_eq!(edges.len(), if h == 0 { d * l } else { d + l }, "{d} x {l}");
        }
    }

    #[test]
    fn summary_scene_sums_up_a_module_past_the_limit() {
        let design = fan(MAX_SCHEMATIC_NODES + 1, 0);
        let scene = summary_scene(&design, ModuleId(0));
        assert!(scene.items.len() <= 30);
        assert!(scene.items.iter().all(|it| it.design_ref.is_none()));
        let text: Vec<&str> = (scene.items.iter())
            .filter_map(|it| match &it.primitive {
                Primitive::Label { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(text[0], "top: 50001 boxes and 50001 pins, summarised");
        assert!(text.contains(&"    50001 x c"), "{text:?}");
        assert!(text[text.len() - 1].starts_with("Tab: module tree"));
    }
}
