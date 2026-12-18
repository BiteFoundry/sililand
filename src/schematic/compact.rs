//! Compact sub-schematics: one timing path, or any instances, ports and bits
//! of a module, laid out on their own. They never lay out the whole module,
//! so they show in a module past [`MAX_SCHEMATIC_NODES`] too.

use std::collections::VecDeque;

use smol_str::{SmolStr, format_smolstr};

use sililand_core::bit::{BitKey, expand_bit_keys, resolve_net_bit};

use crate::ir::{
    Design, DesignRef, HierarchyPath, Instance, InstanceId, Module, ModuleId, NetId, Port,
    PortConn, PortDir, PortId,
};
use crate::name::{plain, strip_bus_bit};
use crate::scene::{Anchor, LayerId, Primitive, Rgba, Scene, SceneItem};
use crate::sta::TimingPath;
use crate::sta::overlay::{ResolveDetail, RowRef, Sch};

use super::{
    Keep, LABEL_COLOR, MAX_SCHEMATIC_NODES, Node, NodeKind, V_GAP, build_nodes, emit_nodes, meet,
    order_columns, order_pins, place_rows, pt, route, signal_edges, sort_keys,
};

const BUS_COLOR: Rgba = Rgba::rgb(250, 200, 90);
const WIRE_COLOR: Rgba = Rgba::rgb(140, 220, 160);

/// Why there is no compact layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactError {
    /// Nothing to draw.
    Empty,
    /// More boxes than `limit` ([`MAX_SCHEMATIC_NODES`]).
    TooLarge { nodes: usize, limit: usize },
}

#[derive(Debug, Clone)]
pub struct CompactLayout {
    pub scene: Scene,
    pub meta: CompactMeta,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CompactMeta {
    /// Boxes drawn, `"+N more"` cards included.
    pub nodes: usize,
    /// Loads of the path the side-load cap left out.
    pub omitted_loads: usize,
}

/// The cells beside a timing path: those reading its nets, at most
/// `max_side_loads_per_net` per bit range, the rest counted on a card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompactPathOptions {
    pub show_side_loads: bool,
    pub max_side_loads_per_net: usize,
}

impl Default for CompactPathOptions {
    fn default() -> Self {
        Self {
            show_side_loads: true,
            max_side_loads_per_net: 3,
        }
    }
}

/// An object a timing path runs through in one module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PathStage {
    Instance(InstanceId),
    Port(PortId),
    /// An `assign`, by its index in [`Module::assigns`].
    Assign(usize),
}

/// What a timing path names in one module.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PathElements {
    /// What each data row resolved to, in report order: a loop's register twice.
    pub visits: Vec<Option<DesignRef>>,
    /// Each object once, in path order: the cells and ports the rows name,
    /// the ports where the path crosses the module's boundary and the
    /// `assign`s joining two stages.
    pub stages: Vec<PathStage>,
    /// The bits wired from stage to stage, by net.
    pub bits: Vec<BitKey>,
}

/// The stages of `path` in `module_id`, reached from the top through
/// `hier_path`, and the bits between them: from its `(net)` rows, else
/// the bits an output pin and the next input pin share, else through a
/// chain of `assign`s, else through the module's ports.
pub fn resolve_path_elements(
    design: &Design,
    module_id: ModuleId,
    hier_path: &HierarchyPath,
    path: &TimingPath,
) -> PathElements {
    let module = design.module(module_id);
    let sch = Sch::new(design, module_id, &hier_path.0);
    let mut w = Walk {
        design,
        module,
        sch: &sch,
        el: PathElements::default(),
        assigns: None,
    };
    // The stage last visited and the bits it leaves by; the `(net)` rows
    // since, and whether a design row since resolved to nothing.
    let mut last: Option<(DesignRef, Vec<BitKey>)> = None;
    let (mut between, mut gap) = (Vec::new(), false);
    for p in &path.data_points {
        let f = sch.resolve(RowRef::of(p));
        w.el.visits.push(f.obj);
        match (f.obj, p.is_net) {
            (None, _) => gap |= f.detail != ResolveDetail::NonDesignRow,
            (Some(r @ DesignRef::Net(..)), _) | (Some(r @ DesignRef::Port(..)), true) => {
                between.extend(w.row_key(r, &p.point));
            }
            (Some(r @ (DesignRef::Instance(..) | DesignRef::Port(..))), false) => {
                let (entry, exit) = w.stage_keys(r, f.pin, &p.point);
                let same = last.as_ref().is_some_and(|l| l.0 == r);
                if !same || !between.is_empty() || gap {
                    let from = last.as_ref().map(|l| &l.1[..]);
                    w.hop(from, &between, Some(&entry), gap);
                }
                w.stage(r);
                last = Some((r, exit));
                between.clear();
                gap = false;
            }
            _ => {}
        }
    }
    if let Some((_, exit)) = &last
        && (gap || !between.is_empty())
    {
        w.hop(Some(exit), &between, None, gap);
    }
    sort_keys(&mut w.el.bits);
    w.el
}

/// [`resolve_path_elements`] as it goes.
struct Walk<'a> {
    design: &'a Design,
    module: &'a Module,
    sch: &'a Sch<'a>,
    el: PathElements,
    /// Built at the first bridge.
    assigns: Option<Assigns>,
}

/// Each `assign`'s right and left keys, and `(net, assign)` for every net
/// an `assign` reads, sorted.
struct Assigns {
    keys: Vec<[Vec<BitKey>; 2]>,
    readers: Vec<(NetId, usize)>,
}

impl Walk<'_> {
    fn stage(&mut self, r: DesignRef) {
        let stage = match r {
            DesignRef::Instance(_, i) => PathStage::Instance(i),
            DesignRef::Port(_, p) => PathStage::Port(p),
            _ => return,
        };
        if !self.el.stages.contains(&stage) {
            self.el.stages.push(stage);
        }
    }

    /// The bits of a net or port row: those it names of a bus, else all.
    fn row_key(&self, r: DesignRef, name: &str) -> Option<BitKey> {
        let net = match r {
            DesignRef::Net(_, n) => n,
            DesignRef::Port(_, p) => port_net(self.module, self.module.port(p))?,
            _ => return None,
        };
        let whole = BitKey::Whole(net);
        let name = plain(name);
        let Some(base) = strip_bus_bit(&name, ('[', ']')).filter(|_| self.module.net(net).is_bus())
        else {
            return Some(whole);
        };
        let bit = format!("{}{}", self.module.net(net).name, &name[base.len()..]);
        let key = resolve_net_bit(self.module, &bit).filter(|k| k.net() == net);
        Some(key.unwrap_or(whole))
    }

    /// The bits a stage row enters and leaves by: its pin's, a port's, or
    /// those of the inputs and outputs of a cell the row is below.
    fn stage_keys(
        &self,
        r: DesignRef,
        pin: Option<&str>,
        name: &str,
    ) -> (Vec<BitKey>, Vec<BitKey>) {
        let DesignRef::Instance(_, i) = r else {
            let key: Vec<BitKey> = self.row_key(r, name).into_iter().collect();
            return (key.clone(), key);
        };
        let inst = self.module.instance(i);
        let conn = pin.and_then(|pin| {
            let base = strip_bus_bit(pin, ('[', ']'));
            (inst.connections.iter()).find(|c| {
                (self.sch.pin_name(inst, c)).is_some_and(|n| n == pin || Some(n.as_str()) == base)
            })
        });
        match conn {
            Some(c) => {
                let keys = expand_bit_keys(self.module, &c.net_ids, &c.expr);
                (keys.clone(), keys)
            }
            None => (
                self.side(inst, PortDir::Output),
                self.side(inst, PortDir::Input),
            ),
        }
    }

    /// The bits of `inst`'s signal pins whose direction is not `not`,
    /// leaving out power, clock and reset pins.
    fn side(&self, inst: &Instance, not: PortDir) -> Vec<BitKey> {
        let child = inst.module_id;
        let mut keys = Vec::new();
        for c in &inst.connections {
            let Some(name) = self.sch.pin_name(inst, c) else {
                continue;
            };
            let roles = self.design.effective_pin_roles(child, &name);
            if pin_dir(self.design, child, &name) == not
                || roles.pg.is_some()
                || roles.clock.is_some()
                || roles.reset.is_some()
            {
                continue;
            }
            keys.extend(expand_bit_keys(self.module, &c.net_ids, &c.expr));
        }
        keys
    }

    /// Joins the stage left by `from` through the `(net)` rows `between`
    /// to the one entered by `to`. Where two of them share no bits and no
    /// `assign` chain joins them, or rows between resolved to nothing at
    /// either end, the path crosses the module's ports.
    fn hop(
        &mut self,
        from: Option<&[BitKey]>,
        between: &[BitKey],
        to: Option<&[BitKey]>,
        gap: bool,
    ) {
        self.el.bits.extend_from_slice(between);
        let rows = between.iter().map(std::slice::from_ref);
        let points: Vec<&[BitKey]> = from.into_iter().chain(rows).chain(to).collect();
        let mut broken = gap && (from.is_none() || to.is_none());
        for pair in points.windows(2) {
            if !meets(pair[0], pair[1], &mut self.el.bits) && !self.bridge(pair[0], pair[1]) {
                broken = true;
            }
        }
        if broken {
            self.boundary(from, PortDir::Input);
            self.boundary(to, PortDir::Output);
        }
    }

    /// The ports, of any direction but `not`, on the bits of `keys`.
    fn boundary(&mut self, keys: Option<&[BitKey]>, not: PortDir) {
        let Some(keys) = keys else {
            return;
        };
        for port in self.module.ports.iter().filter(|p| p.dir != not) {
            let Some(net) = port_net(self.module, port) else {
                continue;
            };
            if meets(&[BitKey::Whole(net)], keys, &mut self.el.bits) {
                self.stage(DesignRef::Port(self.module.id, port.id));
            }
        }
    }

    /// The shortest chain of `assign`s reading bits of `from` and writing
    /// bits of `to`, each reading the one before; its bits and stages join
    /// the path's.
    fn bridge(&mut self, from: &[BitKey], to: &[BitKey]) -> bool {
        let module = self.module;
        let Assigns { keys, readers } = self.assigns.get_or_insert_with(|| {
            let keys: Vec<[Vec<BitKey>; 2]> = (module.assigns.iter())
                .map(|a| {
                    [
                        expand_bit_keys(module, &a.rhs_nets, &a.rhs_expr),
                        expand_bit_keys(module, &a.lhs_nets, &a.lhs_expr),
                    ]
                })
                .collect();
            let mut readers: Vec<(NetId, usize)> = (keys.iter().enumerate())
                .flat_map(|(a, k)| k[0].iter().map(move |r| (r.net(), a)))
                .collect();
            readers.sort_unstable();
            readers.dedup();
            Assigns { keys, readers }
        });
        // The assigns reading `bits`.
        let read = |bits: &[BitKey], f: &mut dyn FnMut(usize)| {
            for &b in bits {
                let at = readers.partition_point(|r| r.0 < b.net());
                for &(_, a) in readers[at..].iter().take_while(|r| r.0 == b.net()) {
                    if keys[a][0].iter().any(|&k| k.overlaps(b)) {
                        f(a);
                    }
                }
            }
        };
        const START: usize = usize::MAX;
        let mut before: Vec<Option<usize>> = vec![None; keys.len()];
        let mut queue = VecDeque::new();
        read(from, &mut |a| {
            if before[a].is_none() {
                before[a] = Some(START);
                queue.push_back(a);
            }
        });
        while let Some(a) = queue.pop_front() {
            if !keys[a][1]
                .iter()
                .any(|&l| to.iter().any(|&t| l.overlaps(t)))
            {
                read(&keys[a][1], &mut |b| {
                    if before[b].is_none() {
                        before[b] = Some(a);
                        queue.push_back(b);
                    }
                });
                continue;
            }
            let mut chain = vec![a];
            while let Some(b) = before[chain[chain.len() - 1]].filter(|&b| b != START) {
                chain.push(b);
            }
            let mut last = from;
            for &c in chain.iter().rev() {
                meets(last, &keys[c][0], &mut self.el.bits);
                last = &keys[c][1];
                let stage = PathStage::Assign(c);
                if !self.el.stages.contains(&stage) {
                    self.el.stages.push(stage);
                }
            }
            meets(last, to, &mut self.el.bits);
            return true;
        }
        false
    }
}

/// Adds the bits `a` and `b` share to `out`; whether there are any.
fn meets(a: &[BitKey], b: &[BitKey], out: &mut Vec<BitKey>) -> bool {
    let before = out.len();
    for &x in a {
        out.extend(b.iter().filter_map(|&y| meet(x, y)));
    }
    out.len() > before
}

fn port_net(module: &Module, port: &Port) -> Option<NetId> {
    port.net_id.or_else(|| module.find_net(&port.name))
}

/// The child port `c` connects to, by name.
pub(super) fn conn_name<'a>(
    design: &'a Design,
    inst: &'a Instance,
    c: &'a PortConn,
) -> Option<&'a str> {
    let child = design.module(inst.module_id);
    let port = c
        .port_name
        .as_ref()
        .or_else(|| Some(&child.ports.get(c.port_index)?.name));
    port.map(SmolStr::as_str)
}

/// The direction pin `name` of `child` works in.
pub(super) fn pin_dir(design: &Design, child: ModuleId, name: &str) -> PortDir {
    let m = design.module(child);
    let declared = m.find_port(name).map_or(PortDir::InOut, |p| m.port(p).dir);
    design.effective_pin_dir(child, name, declared).0
}

/// `path` left to right in `module_id`: its input ports, its cells and
/// `assign`s in path order along the top (a loop's register once), the
/// other ports, and below each stage the cells reading the bits it drives.
pub fn layout_timing_path(
    design: &Design,
    module_id: ModuleId,
    hier_path: &HierarchyPath,
    path: &TimingPath,
    show_pg: bool,
    opts: CompactPathOptions,
) -> Result<CompactLayout, CompactError> {
    let module = design.module(module_id);
    let el = resolve_path_elements(design, module_id, hier_path, path);
    let (mut insts, mut ports, mut assigns) = (Vec::new(), Vec::new(), Vec::new());
    for &s in &el.stages {
        match s {
            PathStage::Instance(i) => insts.push(i),
            PathStage::Port(p) => ports.push(p),
            PathStage::Assign(a) => assigns.push(a),
        }
    }
    let loads = match opts.show_side_loads {
        true => side_loads(design, module, &el, opts.max_side_loads_per_net),
        false => SideLoads::default(),
    };
    insts.extend(loads.cells.iter().map(|l| l.0));
    let keep = Keep::new(insts, ports, assigns, &el.bits);
    check(keep.len() + loads.more.len())?;
    let (mut nodes, _) = build_nodes(design, module, show_pg, Some(&keep));

    // Stages in columns 1..=k, ports in 0 and k + 1; the column of the
    // first stage driving each local net.
    let mut placed = Vec::with_capacity(nodes.len() + loads.more.len());
    let mut driver = vec![0; keep.nets.len()];
    let mut k = 0;
    for &s in &el.stages {
        let n = node_of(&keep, s);
        placed.push(n);
        if !matches!(s, PathStage::Port(_)) {
            k += 1;
            nodes[n].col = k;
        }
    }
    for &n in &placed {
        let node = &mut nodes[n];
        if matches!(node.kind, NodeKind::Port(..)) {
            node.col = if node.is_input_port() { 0 } else { k + 1 };
        }
        for net in node.right.iter().flat_map(|p| &p.nets) {
            if driver[net.index()] == 0 {
                driver[net.index()] = node.col + 1;
            }
        }
    }
    // A load after the stage driving the first path bit it reads.
    let after = |bit: usize| {
        let net = keep.local(el.bits[bit].net()).expect("a kept net");
        driver[net.index()].max(1)
    };
    for &(i, bit) in &loads.cells {
        let n = node_of(&keep, PathStage::Instance(i));
        nodes[n].col = after(bit);
        placed.push(n);
    }
    for &(bit, more) in &loads.more {
        let mut card = Node::new(
            NodeKind::Stub,
            format_smolstr!("+{more} more"),
            Vec::new(),
            Vec::new(),
        );
        card.col = after(bit);
        placed.push(nodes.len());
        nodes.push(card);
    }
    let mut columns = vec![Vec::new(); nodes.iter().map(|n| n.col).max().unwrap_or(0) + 2];
    let mut tops = vec![0; columns.len()];
    for n in placed {
        let node = &mut nodes[n];
        node.y = tops[node.col];
        tops[node.col] += node.h + V_GAP;
        columns[node.col].push(n);
    }
    let title = format_smolstr!("{}: {} -> {}", module.name, path.startpoint, path.endpoint);
    let omitted = loads.more.iter().map(|m| m.1).sum();
    Ok(finish(
        module_id, module, nodes, &columns, &keep, title, omitted,
    ))
}

/// The cells reading a path's bits off the path.
#[derive(Default)]
struct SideLoads {
    /// In design order, each with the index of the first path bit it reads.
    cells: Vec<(InstanceId, usize)>,
    /// `(path bit, loads left out)` for each bit with any left out.
    more: Vec<(usize, usize)>,
}

/// The cells off the path reading its bits, in design order, up to `cap`
/// per bit; a cell reading several of them counts for each.
fn side_loads(design: &Design, module: &Module, el: &PathElements, cap: usize) -> SideLoads {
    let mut on_path = vec![false; module.instances.len()];
    for s in &el.stages {
        if let PathStage::Instance(i) = s {
            on_path[i.index()] = true;
        }
    }
    let (mut shown, mut left) = (vec![0; el.bits.len()], vec![0; el.bits.len()]);
    let mut out = SideLoads::default();
    let mut hits = Vec::new();
    for inst in module.instances.iter().filter(|i| !on_path[i.id.index()]) {
        hits.clear();
        for c in &inst.connections {
            let Some(name) = conn_name(design, inst, c) else {
                continue;
            };
            if pin_dir(design, inst.module_id, name) == PortDir::Output
                || design.is_effective_pg_pin(inst.module_id, name).is_some()
            {
                continue;
            }
            for k in expand_bit_keys(module, &c.net_ids, &c.expr) {
                let at = el.bits.partition_point(|b| b.net() < k.net());
                let same = el.bits[at..].iter().take_while(|b| b.net() == k.net());
                hits.extend(
                    (at..)
                        .zip(same)
                        .filter(|(_, b)| b.overlaps(k))
                        .map(|(j, _)| j),
                );
            }
        }
        hits.sort_unstable();
        hits.dedup();
        let Some(&first) = hits.first() else {
            continue;
        };
        if hits.iter().any(|&b| shown[b] < cap) {
            out.cells.push((inst.id, first));
            hits.iter().for_each(|&b| shown[b] += 1);
        } else {
            hits.iter().for_each(|&b| left[b] += 1);
        }
    }
    out.more = (left.into_iter().enumerate()).filter(|l| l.1 > 0).collect();
    out
}

/// `insts` and `ports` of `module_id`, wired by the bits `bits` keeps
/// and the `assign`s joining them, laid out like a module of their own.
pub fn layout_subset(
    design: &Design,
    module_id: ModuleId,
    insts: &[InstanceId],
    ports: &[PortId],
    bits: &[BitKey],
    show_pg: bool,
    title: &str,
) -> Result<CompactLayout, CompactError> {
    let module = design.module(module_id);
    let mut keep = Keep::new(insts.to_vec(), ports.to_vec(), Vec::new(), bits);
    let kept = |nets: &[NetId], expr: &str| {
        (expand_bit_keys(module, nets, expr).into_iter()).any(|k| {
            let at = keep.bits.partition_point(|b| b.net() < k.net());
            (keep.bits[at..].iter().take_while(|b| b.net() == k.net())).any(|b| b.overlaps(k))
        })
    };
    let assigns = (module.assigns.iter().enumerate())
        .filter(|(_, a)| kept(&a.rhs_nets, &a.rhs_expr) && kept(&a.lhs_nets, &a.lhs_expr))
        .map(|(i, _)| i)
        .collect();
    keep.assigns = assigns;
    check(keep.len())?;
    let (mut nodes, groups) = build_nodes(design, module, show_pg, Some(&keep));
    let (mut edges, hubs) = signal_edges(&nodes, &groups);
    drop(groups);
    let columns = order_columns(&mut nodes, &mut edges, hubs);
    place_rows(&mut nodes, &columns);
    Ok(finish(
        module_id,
        module,
        nodes,
        &columns,
        &keep,
        title.into(),
        0,
    ))
}

fn check(nodes: usize) -> Result<(), CompactError> {
    match nodes {
        0 => Err(CompactError::Empty),
        n if n > MAX_SCHEMATIC_NODES => Err(CompactError::TooLarge {
            nodes: n,
            limit: MAX_SCHEMATIC_NODES,
        }),
        _ => Ok(()),
    }
}

/// The box [`build_nodes`] makes for stage `s` of `keep`: ports, then
/// instances, then assigns, each ascending.
fn node_of(keep: &Keep, s: PathStage) -> usize {
    let at = |found: Result<usize, usize>| found.expect("a kept stage");
    match s {
        PathStage::Port(p) => at(keep.ports.binary_search(&p)),
        PathStage::Instance(i) => keep.ports.len() + at(keep.insts.binary_search(&i)),
        PathStage::Assign(a) => {
            keep.ports.len() + keep.insts.len() + at(keep.assigns.binary_search(&a))
        }
    }
}

/// Fixes the pin rows of placed `nodes`, routes them on the module's nets
/// and draws them, with a stub on each net only one pin touches.
fn finish(
    module_id: ModuleId,
    module: &Module,
    mut nodes: Vec<Node>,
    columns: &[Vec<usize>],
    keep: &Keep,
    title: SmolStr,
    omitted_loads: usize,
) -> CompactLayout {
    order_pins(&mut nodes);
    keep.restore(&mut nodes);
    let mut scene = Scene::new(module_id, title);
    route::route(module_id, module, &mut nodes, columns, &mut scene);
    emit_nodes(module_id, &nodes, &mut scene);
    single_ends(module_id, module, &nodes, &mut scene);
    let meta = CompactMeta {
        nodes: nodes.len(),
        omitted_loads,
    };
    CompactLayout { scene, meta }
}

/// A short wire and the net's name on each pin of a net no other box
/// touches, which [`route::route`] leaves undrawn.
fn single_ends(module_id: ModuleId, module: &Module, nodes: &[Node], scene: &mut Scene) {
    let mut ends = Vec::new();
    for node in nodes {
        for (pins, right) in [(&node.left, false), (&node.right, true)] {
            for p in pins {
                ends.extend((p.nets.iter().zip(p.row_ys())).map(|(&n, y)| (n, node, right, y, p)));
            }
        }
    }
    ends.sort_unstable_by_key(|e| e.0);
    for run in ends
        .chunk_by(|a, b| a.0 == b.0)
        .filter(|run| run.len() == 1)
    {
        let (n, node, right, y, pin) = run[0];
        let (x, dx, anchor) = match right {
            true => (node.x + node.w, 2, Anchor::Left),
            false => (node.x, -2, Anchor::Right),
        };
        let net = module.net(n);
        let (layer, stroke) = match net.is_bus() {
            true => (LayerId::BUSES, BUS_COLOR),
            false => (LayerId::WIRES, WIRE_COLOR),
        };
        scene.push(SceneItem {
            layer,
            design_ref: Some(DesignRef::Net(module_id, n)),
            primitive: Primitive::Polyline {
                points: vec![pt(x, y), pt(x + dx, y)],
                is_bus: net.is_bus(),
                stroke,
            },
        });
        let text = match pin.keys.iter().find(|k| k.net() == n) {
            Some(BitKey::Bits(_, lo, hi)) if lo == hi => format_smolstr!("{}[{lo}]", net.name),
            Some(BitKey::Bits(_, lo, hi)) => format_smolstr!("{}[{hi}:{lo}]", net.name),
            _ => net.name.clone(),
        };
        scene.push(SceneItem {
            layer: LayerId::LABELS,
            design_ref: None,
            primitive: Primitive::Label {
                pos: pt(x + dx + dx.signum(), y),
                text,
                anchor,
                color: LABEL_COLOR,
            },
        });
    }
}
