//! A large module, or some of its instances, summed up in at most 24 cards:
//! submodule instances, name prefixes (`u_alu/`) and cell types, with the
//! bundles of nets between them. Each instance and net is read once, so the
//! summary stays quick past [`MAX_SCHEMATIC_NODES`](super::MAX_SCHEMATIC_NODES).

use std::collections::{HashMap, HashSet};

use smol_str::{SmolStr, format_smolstr};

use crate::ir::{
    Design, DesignRef, HierarchyPath, Instance, InstanceId, Module, ModuleId, ModuleKind, NetKind,
    PinSource, PortDir,
};
use crate::name::{cuts, hier_name, plain};
use crate::phys::SpefSummary;
use crate::scene::{Aabb, Anchor, LayerId, Primitive, Rgba, Scene, SceneItem};
use crate::sta::TimingReport;
use crate::sta::overlay::{RowRef, Sch};

use super::compact::{conn_name, pin_dir};
use super::{
    BLOCK_COLOR, LABEL_COLOR, Node, NodeKind, order_columns, place_rows, pt, rect, summary_scene,
    text_len,
};

/// Cards at most; past them the smallest clusters share an `(other)` card.
const MAX_CARDS: usize = 24;
const EDGE_COLOR: Rgba = Rgba::rgb(250, 200, 90);
/// Between columns, room for the bundle counts.
const COL_GAP: i64 = 10;

/// What a card gathers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClusterKey {
    /// A submodule instance with contents, opened as itself.
    Instance(InstanceId),
    /// The cells named under this prefix (`u_alu` for `u_alu/...`).
    Prefix(SmolStr),
    /// The cells of this type outside any prefix.
    CellType(SmolStr),
    /// The smallest clusters past the first 23.
    Other(Vec<ClusterKey>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClusterCard {
    pub bounds: Aabb,
    pub label: SmolStr,
    pub key: ClusterKey,
    /// Member instances, a submodule instance counting the instances and
    /// assigns inside it.
    pub cell_count: usize,
    /// Sequential member instances.
    pub seq_count: usize,
    /// The slack of the first (worst) report path through a member.
    pub worst_slack_ns: Option<f64>,
    /// That path's index in the report.
    pub worst_path_rank: Option<usize>,
    /// The Elmore delay of the worst SPEF net named under the card.
    pub hottest_rc_ps: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct ClusterSummary {
    pub scene: Scene,
    pub cards: Vec<ClusterCard>,
    /// The prefix depth the cards are cut at, past wrappers holding everything.
    pub depth: usize,
}

/// One cluster, borrowing its names from the design.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Key<'a> {
    Inst(InstanceId),
    Prefix(&'a str),
    Cell(&'a str),
}

/// Pass 1: the instances in scope and the cluster of each.
struct Clusters<'a> {
    scope: Vec<&'a Instance>,
    /// Per scope instance, its index in `keys`.
    of: Vec<u32>,
    /// Each cluster in first-seen order, with its member count.
    keys: Vec<(Key<'a>, usize)>,
    depth: usize,
}

/// Clusters at prefix `depth` (`0`: the first name segment): a wrapper
/// prefix holding every instance is skipped, and one holding over 80% of
/// them is split one level deeper while the prefixes beside it stay.
fn clusters<'a>(
    design: &'a Design,
    module: &'a Module,
    subset: Option<&[InstanceId]>,
    mut depth: usize,
) -> Clusters<'a> {
    let scope: Vec<&Instance> = match subset {
        Some(ids) => ids.iter().map(|&i| module.instance(i)).collect(),
        None => module.instances.iter().collect(),
    };
    let filled = |inst: &Instance| {
        let child = design.module(inst.module_id);
        child.kind == ModuleKind::UserModule
            && !(child.instances.is_empty() && child.assigns.is_empty())
    };
    let mut split: Vec<&str> = Vec::new();
    loop {
        let key = |inst: &'a Instance, deeper: usize| {
            if filled(inst) {
                return Key::Inst(inst.id);
            }
            let name = inst.name.as_str();
            let under = |p: &&&str| name.strip_prefix(**p).is_some_and(|r| r.starts_with('/'));
            let level = depth + split.iter().take_while(under).count() + deeper;
            match cuts(name, '/').nth(level) {
                Some(cut) => Key::Prefix(&name[..cut]),
                None => Key::Cell(&inst.module_name),
            }
        };
        let mut index: HashMap<Key, u32> = HashMap::new();
        let (mut keys, mut of) = (Vec::new(), Vec::with_capacity(scope.len()));
        for &inst in &scope {
            let k = key(inst, 0);
            let i = *index.entry(k).or_insert_with(|| {
                keys.push((k, 0));
                (keys.len() - 1) as u32
            });
            keys[i as usize].1 += 1;
            of.push(i);
        }
        let prefixes = keys
            .iter()
            .enumerate()
            .filter(|k| matches!(k.1.0, Key::Prefix(_)));
        if let Some((i, &(Key::Prefix(p), n))) = prefixes.max_by_key(|k| k.1.1)
            && n * 5 > scope.len() * 4
            && (scope.iter().zip(&of))
                .any(|(inst, &k)| k as usize == i && matches!(key(inst, 1), Key::Prefix(_)))
        {
            if n == scope.len() && split.is_empty() {
                depth += 1;
            } else {
                split.push(p);
            }
            continue;
        }
        return Clusters {
            scope,
            of,
            keys,
            depth,
        };
    }
}

impl Key<'_> {
    fn key(self) -> ClusterKey {
        match self {
            Key::Inst(i) => ClusterKey::Instance(i),
            Key::Prefix(p) => ClusterKey::Prefix(p.into()),
            Key::Cell(t) => ClusterKey::CellType(t.into()),
        }
    }
}

/// The cards, largest first (name, then id, on ties), the clusters past the
/// first 23 of more than 24 as one `(other)` card; and each cluster's card.
fn pick(design: &Design, module: &Module, c: &Clusters) -> (Vec<ClusterKey>, Vec<u8>) {
    let size = |k: usize| size(design, module, c.keys[k]);
    let name = |k: usize| match c.keys[k].0 {
        Key::Inst(i) => (module.instance(i).name.as_str(), i.0),
        Key::Prefix(s) | Key::Cell(s) => (s, 0),
    };
    let mut order: Vec<usize> = (0..c.keys.len()).collect();
    order.sort_by(|&a, &b| size(b).cmp(&size(a)).then_with(|| name(a).cmp(&name(b))));
    let shown = match order.len() {
        n if n > MAX_CARDS => MAX_CARDS - 1,
        n => n,
    };
    let mut card = vec![0; c.keys.len()];
    for (i, &k) in order.iter().enumerate() {
        card[k] = i.min(shown) as u8;
    }
    let mut keys: Vec<ClusterKey> = order[..shown].iter().map(|&k| c.keys[k].0.key()).collect();
    if shown < order.len() {
        keys.push(ClusterKey::Other(
            order[shown..].iter().map(|&k| c.keys[k].0.key()).collect(),
        ));
    }
    (keys, card)
}

/// A cluster's cells: its members, or the boxes inside a submodule.
fn size(design: &Design, module: &Module, (key, members): (Key, usize)) -> usize {
    match key {
        Key::Inst(i) => {
            let child = design.module(module.instance(i).module_id);
            child.instances.len() + child.assigns.len()
        }
        _ => members,
    }
}

/// The instances, in design order, of the card `key` that
/// [`cluster_summary_scene`] draws for the same `subset` and `depth`.
pub fn cluster_members(
    design: &Design,
    module_id: ModuleId,
    subset: Option<&[InstanceId]>,
    depth: usize,
    key: &ClusterKey,
) -> Vec<InstanceId> {
    fn want<'k>(key: &'k ClusterKey, out: &mut HashSet<Key<'k>>) {
        match key {
            ClusterKey::Instance(i) => out.insert(Key::Inst(*i)),
            ClusterKey::Prefix(p) => out.insert(Key::Prefix(p)),
            ClusterKey::CellType(t) => out.insert(Key::Cell(t)),
            ClusterKey::Other(keys) => {
                keys.iter().for_each(|k| want(k, out));
                true
            }
        };
    }
    let mut wanted = HashSet::new();
    want(key, &mut wanted);
    let c = clusters(design, design.module(module_id), subset, depth);
    let hit: Vec<bool> = c.keys.iter().map(|k| wanted.contains(&k.0)).collect();
    (c.scope.iter().zip(&c.of))
        .filter(|(_, k)| hit[**k as usize])
        .map(|(inst, _)| inst.id)
        .collect()
}

/// `module_id` (reached through `hier_path`), or `subset` of its
/// instances, as cluster cards with the net bundles between them. Cards
/// show the worst `timing` path and the hottest `spef` net through them.
/// A whole module that makes no more than one cluster and has no name
/// prefixes is [`summary_scene`], without cards.
pub fn cluster_summary_scene(
    design: &Design,
    module_id: ModuleId,
    hier_path: &HierarchyPath,
    subset: Option<&[InstanceId]>,
    depth: usize,
    timing: Option<&TimingReport>,
    spef: Option<&SpefSummary>,
) -> ClusterSummary {
    let module = design.module(module_id);
    let c = clusters(design, module, subset, depth);
    let prefixed = c.keys.iter().any(|k| matches!(k.0, Key::Prefix(_)));
    if subset.is_none() && c.keys.len() <= 1 && !prefixed {
        let scene = summary_scene(design, module_id);
        let (cards, depth) = (Vec::new(), c.depth);
        return ClusterSummary {
            scene,
            cards,
            depth,
        };
    }
    let (keys, card_of) = pick(design, module, &c);
    let n = keys.len();
    let mut card = vec![u8::MAX; module.instances.len()];
    let (mut cells, mut seq) = (vec![0; n], vec![0; n]);
    for (&k, &(key, members)) in card_of.iter().zip(&c.keys) {
        cells[usize::from(k)] += size(design, module, (key, members));
    }
    for (inst, &k) in c.scope.iter().zip(&c.of) {
        let k = card_of[k as usize];
        card[inst.id.index()] = k;
        seq[usize::from(k)] += usize::from(design.effective_seq(inst.module_id).is_some());
    }
    let bundles = bundles(design, module, &c.scope, &card);
    let worst = timing.map_or(vec![None; n], |t| {
        worst_paths(design, module_id, hier_path, t, &card, n)
    });
    let hot = spef.map_or(vec![None; n], |s| {
        hottest_nets(design, module_id, hier_path, s, &keys)
    });

    let mut nodes = Vec::with_capacity(n);
    let mut texts = Vec::with_capacity(n);
    for (i, key) in keys.iter().enumerate() {
        let label = match key {
            ClusterKey::Instance(id) => {
                let inst = module.instance(*id);
                format_smolstr!("{} : {}", inst.name, inst.module_name)
            }
            ClusterKey::Prefix(p) => format_smolstr!("{}/", plain(p)),
            ClusterKey::CellType(t) => t.clone(),
            ClusterKey::Other(keys) => format_smolstr!("(other) {} clusters", keys.len()),
        };
        let mut lines = vec![label, format_smolstr!("{} cells, {} seq", cells[i], seq[i])];
        if let Some((slack, rank)) = worst[i] {
            lines.push(format_smolstr!("slack {slack:.3} ns #{}", rank + 1));
        }
        if let Some(rc) = hot[i] {
            lines.push(format_smolstr!("RC {rc:.1} ps"));
        }
        let mut node = Node::new(NodeKind::Stub, lines[0].clone(), Vec::new(), Vec::new());
        node.w = lines.iter().map(|l| text_len(l)).max().unwrap_or(0) + 4;
        node.h = 2 * lines.len() as i64 + 2;
        nodes.push(node);
        texts.push(lines);
    }
    let mut edges: Vec<(u32, u32)> = bundles.iter().map(|b| (b.0 as u32, b.1 as u32)).collect();
    let columns = order_columns(&mut nodes, &mut edges, 0);
    place_rows(&mut nodes, &columns);
    let mut x = 0;
    for col in &columns {
        col.iter().for_each(|&k| nodes[k].x = x);
        x += col.iter().map(|&k| nodes[k].w).max().unwrap_or(0) + COL_GAP;
    }

    let mut scene = Scene::new(module_id, format_smolstr!("{}: {n} clusters", module.name));
    let mut cards = Vec::with_capacity(n);
    for (i, (key, lines)) in keys.into_iter().zip(texts).enumerate() {
        let node = &nodes[i];
        let (x0, y0, x1, y1) = (node.x, node.y, node.x + node.w, node.y + node.h);
        let real = match key {
            ClusterKey::Instance(id) => Some(DesignRef::Instance(module_id, id)),
            _ => None,
        };
        scene.push(SceneItem {
            layer: LayerId::BLOCKS,
            design_ref: real,
            primitive: rect(x0, y0, x1, y1, BLOCK_COLOR, real.is_some()),
        });
        for (k, text) in lines.iter().enumerate() {
            scene.push(label(pt(x0 + 2, y0 + 2 + 2 * k as i64), text.clone()));
        }
        cards.push(ClusterCard {
            bounds: Aabb::new(x0 as f64, y0 as f64, x1 as f64, y1 as f64),
            label: lines[0].clone(),
            key,
            cell_count: cells[i],
            seq_count: seq[i],
            worst_slack_ns: worst[i].map(|w| w.0),
            worst_path_rank: worst[i].map(|w| w.1),
            hottest_rc_ps: hot[i],
        });
    }
    // Each bundle leaves and enters its cards on a row of its own.
    let (mut outs, mut ins) = (vec![0; n], vec![0; n]);
    let row = |node: &Node, k: &mut i64| {
        let y = node.y + 1 + (2 * *k) % (node.h - 1).max(1);
        *k += 1;
        y
    };
    for &(s, d, count) in &bundles {
        let (a, b) = (&nodes[s], &nodes[d]);
        let (x1, y1, x2, y2) = (a.x + a.w, row(a, &mut outs[s]), b.x, row(b, &mut ins[d]));
        let points = if b.col > a.col {
            let xm = x1 + COL_GAP / 2;
            vec![pt(x1, y1), pt(xm, y1), pt(xm, y2), pt(x2, y2)]
        } else {
            let top = a.y.min(b.y) - 2;
            let (out, back) = (x1 + 2, x2 - 2);
            let around = [pt(out, y1), pt(out, top), pt(back, top), pt(back, y2)];
            [vec![pt(x1, y1)], around.to_vec(), vec![pt(x2, y2)]].concat()
        };
        scene.push(SceneItem {
            layer: LayerId::BUSES,
            design_ref: None,
            primitive: Primitive::Polyline {
                points,
                is_bus: true,
                stroke: EDGE_COLOR,
            },
        });
        scene.push(label(pt(x1 + 1, y1 - 1), format_smolstr!("{count}")));
    }
    ClusterSummary {
        scene,
        cards,
        depth: c.depth,
    }
}

fn label(pos: crate::scene::Point, text: SmolStr) -> SceneItem {
    SceneItem {
        layer: LayerId::LABELS,
        design_ref: None,
        primitive: Primitive::Label {
            pos,
            text,
            anchor: Anchor::Left,
            color: LABEL_COLOR,
        },
    }
}

/// Pass 2: `(driving card, reading card, nets)` for each pair of cards a
/// net runs between, leaving out power pins, supplies and the nets of
/// clock and reset pins.
fn bundles(
    design: &Design,
    module: &Module,
    scope: &[&Instance],
    card: &[u8],
) -> Vec<(usize, usize, u32)> {
    // Per net, the cards driving and reading it as bit masks.
    const GLOBAL: u32 = 1 << 31;
    let (mut drv, mut rcv) = (vec![0u32; module.nets.len()], vec![0u32; module.nets.len()]);
    for inst in scope {
        let bit = 1u32 << card[inst.id.index()];
        let child = inst.module_id;
        for c in &inst.connections {
            let Some(name) = conn_name(design, inst, c) else {
                continue;
            };
            if design.is_effective_pg_pin(child, name).is_some() {
                continue;
            }
            let dir = pin_dir(design, child, name);
            let roles = design.effective_pin_roles(child, name);
            let confirmed = |r: Option<PinSource>| r.is_some_and(|s| s != PinSource::Inferred);
            let global = confirmed(roles.clock) || confirmed(roles.reset);
            for &n in &c.net_ids {
                if matches!(module.net(n).kind, NetKind::Supply0 | NetKind::Supply1) {
                    continue;
                }
                let i = n.index();
                if dir != PortDir::Input {
                    drv[i] |= bit;
                }
                if dir != PortDir::Output {
                    rcv[i] |= bit | if global { GLOBAL } else { 0 };
                }
            }
        }
    }
    let mut count = [[0u32; 32]; 32];
    let bits = |m: u32| (0..31).filter(move |b| m >> b & 1 == 1);
    for (&d, &r) in drv.iter().zip(&rcv).filter(|(_, r)| *r & GLOBAL == 0) {
        for s in bits(d) {
            for t in bits(r).filter(|&t| t != s) {
                count[s][t] += 1;
            }
        }
    }
    let pairs = (0..32).flat_map(|s| (0..32).map(move |t| (s, t)));
    pairs
        .filter(|&(s, t)| count[s][t] > 0)
        .map(|(s, t)| (s, t, count[s][t]))
        .collect()
}

/// Per card, the slack and index of the first `report` path (worst first)
/// through one of its members.
fn worst_paths(
    design: &Design,
    module_id: ModuleId,
    hier_path: &HierarchyPath,
    report: &TimingReport,
    card: &[u8],
    n: usize,
) -> Vec<Option<(f64, usize)>> {
    let sch = Sch::new(design, module_id, &hier_path.0);
    let (mut worst, mut left) = (vec![None; n], n);
    for (rank, p) in report.paths.iter().enumerate() {
        for row in p.data_points.iter().filter(|r| !r.is_net) {
            if let Some(DesignRef::Instance(_, i)) = sch.resolve(RowRef::of(row)).obj
                && let Some(&k) = card.get(i.index()).filter(|&&k| k != u8::MAX)
                && worst[usize::from(k)].is_none()
            {
                worst[usize::from(k)] = Some((p.slack_ns, rank));
                left -= 1;
            }
        }
        if left == 0 {
            break;
        }
    }
    worst
}

/// Per card, the Elmore delay of the first `spef` net (worst first) with
/// resistance named under its instance or prefix.
fn hottest_nets(
    design: &Design,
    module_id: ModuleId,
    hier_path: &HierarchyPath,
    spef: &SpefSummary,
    keys: &[ClusterKey],
) -> Vec<Option<f64>> {
    let mut hot = vec![None; keys.len()];
    let Some(prefix) = hier_prefix(design, module_id, &hier_path.0) else {
        return hot;
    };
    let module = design.module(module_id);
    let mut names: HashMap<String, usize> = HashMap::new();
    for (k, key) in keys.iter().enumerate() {
        let inner = match key {
            ClusterKey::Other(keys) => &keys[..],
            _ => std::slice::from_ref(key),
        };
        for key in inner {
            let name = match key {
                ClusterKey::Instance(i) => plain(&module.instance(*i).name),
                ClusterKey::Prefix(p) => plain(p),
                _ => continue,
            };
            names.insert(name.into_owned(), k);
        }
    }
    let mut left = names.values().collect::<HashSet<_>>().len();
    for (i, net) in spef.nets.iter().enumerate() {
        if left == 0 {
            break;
        }
        let name = hier_name(&net.net_name, spef.divider);
        let Some(rest) = name.strip_prefix(prefix.as_str()) else {
            continue;
        };
        if let Some(&k) = cuts(rest, '/').find_map(|cut| names.get(&rest[..cut]))
            && hot[k].is_none()
            && spef.net_has_res(i)
        {
            hot[k] = Some(net.elmore_ps);
            left -= 1;
        }
    }
    hot
}

/// The instance names from a top module down to `id` along `path`, each
/// followed by `/`, as the timing overlay reads them.
fn hier_prefix(design: &Design, id: ModuleId, path: &[InstanceId]) -> Option<String> {
    let tops = design.top_modules.iter().copied();
    tops.chain(design.modules.iter().map(|m| m.id))
        .find_map(|top| {
            let mut prefix = String::new();
            let end = path.iter().try_fold(top, |m, i| {
                let inst = design.module(m).instances.get(i.index())?;
                prefix.push_str(&plain(&inst.name));
                prefix.push('/');
                Some(inst.module_id)
            })?;
            (end == id).then_some(prefix)
        })
}
