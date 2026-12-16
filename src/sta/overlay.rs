//! Dual-domain STA timing-path, SDF, and SDC clock overlays on schematic and
//! physical layout [`Scene`]s.
//!
//! Every overlay item has `design_ref: None`: highlights sit above the shapes
//! they mark, so clicks and `n`/`N` keep selecting those shapes.

use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::HashMap;
use std::fmt::Write;

use foldhash::fast::RandomState;
use smol_str::SmolStr;

use crate::ir::{
    Design, DesignRef, HierarchyPath, Instance, InstanceId, ModuleId, NetId, PortConn,
};
use crate::name::{cuts, plain, strip_bus_bit};
use crate::phys::{
    CrossProbeMap, PhysGeom, PhysNetMeta, PhysRef, PhysicalLayout, chip_aabb_to_world,
    chip_to_world,
};
use crate::scene::{
    Aabb, Anchor, Layer, LayerId, MarkerKind, Point, Primitive, Rgba, Scene, SceneItem,
};

use super::sdc::{IoDelay, IoDelayKind, SdcConstraints, SdcTarget};
use super::sdf::{SdfData, SdfIndex, SdfInterconnect, SdfIoPath};
use super::timing::{TimingPath, TimingReport};

const VIOLATED: Rgba = Rgba::rgb(255, 85, 85);
const MET: Rgba = Rgba::rgb(80, 220, 120);
/// The `max(Incr)` stage, apart from both statuses.
const MAX_INCR: Rgba = Rgba::rgb(255, 165, 0);
const SDF_INK: Rgba = Rgba::rgb(190, 150, 255);
/// One colour per clock, in SDC order (primary clocks, then generated ones).
const CLOCK_INKS: [Rgba; 4] = [
    Rgba::rgb(80, 210, 255),
    Rgba::rgb(255, 120, 220),
    Rgba::rgb(170, 240, 90),
    Rgba::rgb(255, 230, 120),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MatchKind {
    ExactLeaf,
    ProjectedOwner,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedPoint {
    pub stage_index: usize,
    pub raw_point: SmolStr,
    pub design_ref: Option<DesignRef>,
    pub match_kind: Option<MatchKind>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OverlaySummary {
    pub matched_stages: usize,
    pub total_stages: usize,
    pub resolved: Vec<ResolvedPoint>,
    pub max_incr_stage: Option<usize>,
}

/// Removes any existing STA overlay layers (`TIMING_PATH`, `CLOCK_TREE`) and
/// their decorative items from `scene`.
pub fn strip_sta_overlays(scene: &mut Scene) {
    strip_layer(scene, LayerId::TIMING_PATH);
    strip_layer(scene, LayerId::CLOCK_TREE);
}

fn strip_layer(scene: &mut Scene, id: LayerId) {
    scene.items.retain(|it| it.layer != id);
    scene.layers.retain(|l| l.id != id);
}

/// Adds `layer` at `z` with `prims`, none of them selectable. Scene bounds stay
/// as they are, so toggling an overlay never moves the camera fit.
fn push_layer(scene: &mut Scene, mut layer: Layer, z: i32, prims: Vec<Primitive>) {
    layer.z_order = z;
    let id = layer.id;
    scene.layers.push(layer);
    scene
        .items
        .extend(prims.into_iter().map(|primitive| SceneItem {
            layer: id,
            design_ref: None,
            primitive,
        }));
}

/// Applies the active timing path and/or SDF delay overlay onto a schematic `Scene`.
#[allow(clippy::too_many_arguments)]
pub fn apply_timing_to_schematic(
    scene: &mut Scene,
    design: &Design,
    module_id: ModuleId,
    path: &HierarchyPath,
    report: Option<&TimingReport>,
    active_path: usize,
    sdf: Option<&SdfData>,
    visible: bool,
) -> OverlaySummary {
    strip_layer(scene, LayerId::TIMING_PATH);
    let index = sdf.map(SdfIndex::new);
    apply_timing_to_schematic_clean(
        scene,
        design,
        module_id,
        path,
        report,
        active_path,
        sdf.zip(index.as_ref()),
        visible,
    )
}

/// [`apply_timing_to_schematic`] on a `scene` already without a timing layer,
/// the SDF delays with their index.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_timing_to_schematic_clean(
    scene: &mut Scene,
    design: &Design,
    module_id: ModuleId,
    path: &HierarchyPath,
    report: Option<&TimingReport>,
    active_path: usize,
    sdf: Option<(&SdfData, &SdfIndex)>,
    visible: bool,
) -> OverlaySummary {
    if report.is_none() && sdf.is_none() {
        return OverlaySummary::default();
    }
    let sch = Sch::new(design, module_id, &path.0);
    let corner = Point::new(scene.bounds.min_x, scene.bounds.min_y - 1.0);
    let (mut prims, mut summary) = (Vec::new(), OverlaySummary::default());
    if let Some(tp) = report.and_then(|r| r.paths.get(active_path)) {
        let found: Vec<_> = tp.data_points.iter().map(|p| sch.find(&p.point)).collect();
        let marks = sch_marks(scene, found.iter().filter_map(|f| f.0));
        let hits: Vec<_> = found
            .iter()
            .enumerate()
            .filter_map(|(i, f)| Some((i, f.0?, marks.get(&f.0?)?.clone())))
            .collect();
        prims = path_prims(tp, &hits, sdf, 1.0, corner);
        summary = summary_of(tp, &found);
    } else if let Some((sdf, index)) = sdf
        && report.is_none()
    {
        prims = sch.sdf_prims(scene, sdf, index);
    }
    let z = 950i32.max(scene.max_base_z().saturating_add(30));
    push_layer(scene, Layer::timing_path(visible), z, prims);
    summary
}

/// Applies the active timing path and/or SDF delay overlay onto a physical layout `Scene`.
pub fn apply_timing_to_layout(
    scene: &mut Scene,
    phys: &PhysicalLayout,
    rtl_ctx: Option<(&Design, ModuleId, &CrossProbeMap)>,
    report: Option<&TimingReport>,
    active_path: usize,
    sdf: Option<&SdfData>,
    visible: bool,
) -> OverlaySummary {
    strip_layer(scene, LayerId::TIMING_PATH);
    let index = sdf.map(SdfIndex::new);
    let sdf = sdf.zip(index.as_ref());
    apply_timing_to_layout_clean(scene, phys, rtl_ctx, report, active_path, sdf, visible)
}

/// [`apply_timing_to_layout`] on a `scene` already without a timing layer,
/// the SDF delays with their index.
pub(crate) fn apply_timing_to_layout_clean(
    scene: &mut Scene,
    phys: &PhysicalLayout,
    rtl_ctx: Option<(&Design, ModuleId, &CrossProbeMap)>,
    report: Option<&TimingReport>,
    active_path: usize,
    sdf: Option<(&SdfData, &SdfIndex)>,
    visible: bool,
) -> OverlaySummary {
    if report.is_none() && sdf.is_none() {
        return OverlaySummary::default();
    }
    let ph = Phys::new(phys, rtl_ctx);
    let corner = Point::new(phys.bounds.min_x, phys.bounds.min_y - ph.unit);
    let (mut prims, mut summary) = (Vec::new(), OverlaySummary::default());
    if let Some(tp) = report.and_then(|r| r.paths.get(active_path)) {
        let found: Vec<_> = tp.data_points.iter().map(|p| ph.find(&p.point)).collect();
        let wires = ph.wires(found.iter().filter_map(|f| f.0));
        let hits: Vec<_> = found
            .iter()
            .enumerate()
            .filter_map(|(i, f)| Some((i, ph.key(f.0?), ph.mark(f.0?, &wires)?)))
            .collect();
        prims = path_prims(tp, &hits, sdf, ph.unit, corner);
        let keyed: Vec<_> = found
            .iter()
            .map(|f| (f.0.map(|r| ph.key(r)), f.1))
            .collect();
        summary = summary_of(tp, &keyed);
    } else if let Some((sdf, index)) = sdf
        && report.is_none()
    {
        prims = ph.sdf_prims(sdf, index);
    }
    let z = 950i32.max(scene.max_base_z().saturating_add(30));
    push_layer(scene, Layer::timing_path(visible), z, prims);
    summary
}

/// Applies SDC clock domain and I/O delay annotations onto a schematic `Scene`.
/// SDC names start at the top module, so a module below it shows no clocks.
pub fn apply_clocks_to_schematic(
    scene: &mut Scene,
    design: &Design,
    module_id: ModuleId,
    sdc: &SdcConstraints,
    visible: bool,
) {
    strip_layer(scene, LayerId::CLOCK_TREE);
    apply_clocks_to_schematic_clean(scene, design, module_id, sdc, visible);
}

/// [`apply_clocks_to_schematic`] on a `scene` already without a clock layer.
pub(crate) fn apply_clocks_to_schematic_clean(
    scene: &mut Scene,
    design: &Design,
    module_id: ModuleId,
    sdc: &SdcConstraints,
    visible: bool,
) {
    if !sdc.has_clock_overlay() {
        return;
    }
    let mut badges = Badges::default();
    let is_top = design.top_modules.contains(&module_id) || design.primary_top() == Some(module_id);
    if is_top {
        let sch = Sch::new(design, module_id, &[]);
        // Every badge in order first, then each object's outline from one pass.
        let mut adds = Vec::new();
        let mut add = |key: DesignRef, ink: Rgba, text: Option<String>| adds.push((key, ink, text));
        for (ci, (name, period, targets)) in clocks(sdc).into_iter().enumerate() {
            let ink = CLOCK_INKS[ci % CLOCK_INKS.len()];
            for (key, net) in targets.iter().flat_map(|t| sch.roots(t)) {
                add(key, ink, Some(clock_text(name, period)));
                if let Some(net) = net {
                    add(DesignRef::Net(module_id, net), ink, None);
                    for cell in sch.clocked(net) {
                        add(cell, ink, None);
                    }
                }
            }
        }
        let m = design.module(module_id);
        for d in &sdc.io_delays {
            let ink = clock_ink(sdc, &d.clock);
            for p in m.ports.iter().filter(|p| {
                d.targets
                    .iter()
                    .any(|t| t.matches_port(&p.name, Some(p.dir)))
            }) {
                add(DesignRef::Port(module_id, p.id), ink, Some(io_text(d)));
            }
        }
        let marks = sch_marks(scene, adds.iter().map(|a| a.0));
        for (key, ink, text) in adds {
            if let Some(mark) = marks.get(&key) {
                badges.add(key, Cow::Borrowed(mark), ink, text);
            }
        }
    }
    let z = 900i32.max(scene.max_base_z().saturating_add(20));
    push_layer(scene, Layer::clock_tree(visible), z, badges.draw(1.0));
}

/// Applies SDC clock domain and I/O delay annotations onto a physical layout `Scene`.
pub fn apply_clocks_to_layout(
    scene: &mut Scene,
    phys: &PhysicalLayout,
    rtl_ctx: Option<(&Design, ModuleId, &CrossProbeMap)>,
    sdc: &SdcConstraints,
    visible: bool,
) {
    strip_layer(scene, LayerId::CLOCK_TREE);
    apply_clocks_to_layout_clean(scene, phys, rtl_ctx, sdc, visible);
}

/// [`apply_clocks_to_layout`] on a `scene` already without a clock layer.
pub(crate) fn apply_clocks_to_layout_clean(
    scene: &mut Scene,
    phys: &PhysicalLayout,
    rtl_ctx: Option<(&Design, ModuleId, &CrossProbeMap)>,
    sdc: &SdcConstraints,
    visible: bool,
) {
    if !sdc.has_clock_overlay() {
        return;
    }
    let ph = Phys::new(phys, rtl_ctx);
    let clocks = clocks(sdc);
    let roots: Vec<Vec<PhysRef>> = clocks
        .iter()
        .map(|c| c.2.iter().flat_map(|t| ph.roots(t)).collect())
        .collect();
    let io: Vec<Vec<PhysRef>> = sdc
        .io_delays
        .iter()
        .map(|d| d.targets.iter().flat_map(|t| ph.port_nets(t)).collect())
        .collect();
    let wires = ph.wires(roots.iter().chain(&io).flatten().copied());
    let mut badges = Badges::default();
    let mut add = |r: PhysRef, ink: Rgba, text: Option<String>| {
        if let Some(mark) = ph.mark(r, &wires) {
            badges.add(ph.key(r), Cow::Owned(mark), ink, text);
        }
    };
    for (ci, ((name, period, _), refs)) in clocks.iter().zip(&roots).enumerate() {
        let ink = CLOCK_INKS[ci % CLOCK_INKS.len()];
        for &r in refs {
            add(r, ink, Some(clock_text(name, *period)));
            if let PhysRef::Net(id) = r {
                for cell in ph.clocked(id) {
                    add(cell, ink, None);
                }
            }
        }
    }
    for (d, refs) in sdc.io_delays.iter().zip(&io) {
        let ink = clock_ink(sdc, &d.clock);
        for &r in refs {
            add(r, ink, Some(io_text(d)));
        }
    }
    let z = 900i32.max(scene.max_base_z().saturating_add(20));
    push_layer(scene, Layer::clock_tree(visible), z, badges.draw(ph.unit));
}

/// How a resolved name shows on the scene.
#[derive(Debug, Clone)]
pub(crate) enum Mark {
    /// An instance, port or component outline.
    Area(Aabb),
    /// A component without a LEF size: its placement point.
    Origin(Point),
    /// A net's own lines or shapes, as unfilled outlines.
    Wires(Vec<Primitive>),
}

impl Mark {
    /// Where flightlines start and end; nets have no single point.
    pub(crate) fn anchor(&self) -> Option<Point> {
        match self {
            Mark::Area(b) => Some(b.center()),
            Mark::Origin(p) => Some(*p),
            Mark::Wires(_) => None,
        }
    }

    /// One line above the mark's top-left corner.
    fn label_at(&self, unit: f64) -> Option<Point> {
        let p = match self {
            Mark::Area(b) => Point::new(b.min_x, b.min_y),
            Mark::Origin(p) => *p,
            Mark::Wires(lines) => match lines.first()? {
                Primitive::Polyline { points, .. } | Primitive::Polygon { points, .. } => {
                    *points.first()?
                }
                Primitive::Rect { min, max, .. } => Point::new(min.x.min(max.x), min.y.min(max.y)),
                _ => return None,
            },
        };
        Some(Point::new(p.x, p.y - unit))
    }

    /// Two visits to one object: outlines grow to cover both.
    pub(crate) fn merge(self, other: &Mark) -> Mark {
        match (self, other) {
            (Mark::Area(a), Mark::Area(b)) => Mark::Area(a.union(*b)),
            (m, _) => m,
        }
    }
}

/// Draws `mark` in `ink` into `out`; returns where its label goes.
fn draw_mark(
    mark: &Mark,
    ink: Rgba,
    double: bool,
    unit: f64,
    out: &mut Vec<Primitive>,
) -> Option<Point> {
    let b = match mark {
        Mark::Area(b) => *b,
        Mark::Origin(p) => {
            out.push(Primitive::Marker {
                pos: *p,
                kind: MarkerKind::Junction,
                color: ink,
            });
            Aabb::from_point(*p)
        }
        Mark::Wires(lines) => {
            out.extend(lines.iter().map(|l| tint(l, ink)));
            return mark.label_at(unit);
        }
    }
    .expand(unit);
    out.push(outline(b, ink, double));
    Mark::Area(b).label_at(unit)
}

/// An unfilled box over `b`.
fn outline(b: Aabb, stroke: Rgba, double_border: bool) -> Primitive {
    let (min, max) = (Point::new(b.min_x, b.min_y), Point::new(b.max_x, b.max_y));
    Primitive::Rect {
        min,
        max,
        fill: None,
        stroke,
        double_border,
    }
}

/// The worst of some SDF arcs' delays.
fn worst(ns: impl Iterator<Item = Option<f64>>) -> Option<f64> {
    ns.flatten().reduce(f64::max)
}

fn tint(p: &Primitive, ink: Rgba) -> Primitive {
    let mut p = p.clone();
    if let Primitive::Polyline { stroke, .. }
    | Primitive::Polygon { stroke, .. }
    | Primitive::Rect { stroke, .. } = &mut p
    {
        *stroke = ink;
    }
    p
}

fn label(pos: Point, text: impl Into<SmolStr>, color: Rgba) -> Primitive {
    Primitive::Label {
        pos,
        text: text.into(),
        anchor: Anchor::Left,
        color,
    }
}

/// A straight line from `a` to `b`, shifted to its right so a return trip runs
/// beside it, with an arrowhead of two short strokes at its middle: plain
/// lines, so every surface shows the direction alike.
fn flight(a: Point, b: Point, ink: Rgba, unit: f64, out: &mut Vec<Primitive>) {
    let len = (b.x - a.x).hypot(b.y - a.y);
    if len == 0.0 {
        return;
    }
    let (ux, uy) = ((b.x - a.x) / len, (b.y - a.y) / len);
    let at = |p: Point, along: f64, across: f64| {
        Point::new(
            p.x + ux * along - uy * across,
            p.y + uy * along + ux * across,
        )
    };
    let (shift, wing) = (unit * 0.5, unit * 1.5);
    let mid = Point::new((a.x + b.x) * 0.5, (a.y + b.y) * 0.5);
    let line = |points| Primitive::Polyline {
        points,
        is_bus: false,
        stroke: ink,
    };
    out.push(line(vec![at(a, 0.0, shift), at(b, 0.0, shift)]));
    out.push(line(vec![
        at(mid, -wing * 0.5, shift + wing * 0.5),
        at(mid, wing * 0.5, shift),
        at(mid, -wing * 0.5, shift - wing * 0.5),
    ]));
}

/// Status and slack, one outline and label per object however often the path
/// visits it, and flightlines through the stages in order. `hits` are the
/// drawable stages, in order.
fn path_prims(
    path: &TimingPath,
    hits: &[(usize, DesignRef, Mark)],
    sdf: Option<(&SdfData, &SdfIndex)>,
    unit: f64,
    corner: Point,
) -> Vec<Primitive> {
    let (ink, status) = if path.is_violated() {
        (VIOLATED, "VIOLATED")
    } else {
        (MET, "MET")
    };
    let max = path.max_incr_stage().map(|(i, _)| i);
    let text = format!("{status} slack {:.2}ns {}", path.slack_ns, path.check_kind);
    let mut out = vec![label(corner, text, ink)];
    let mut done = Vec::new();
    for (_, key, _) in hits {
        if done.contains(key) {
            continue;
        }
        done.push(*key);
        let visits: Vec<_> = hits.iter().filter(|h| h.1 == *key).collect();
        let starred = visits.iter().any(|h| Some(h.0) == max);
        let ink = if starred { MAX_INCR } else { ink };
        let mark = visits[1..]
            .iter()
            .fold(visits[0].2.clone(), |m, h| m.merge(&h.2));
        let text: Vec<_> = visits
            .iter()
            .map(|h| stage_text(path, h.0, max, sdf))
            .collect();
        if let Some(at) = draw_mark(&mark, ink, starred, unit, &mut out) {
            out.push(label(at, text.join(" | "), ink));
        }
    }
    let mut stops: Vec<_> = hits
        .iter()
        .filter_map(|(_, key, mark)| Some((*key, mark.anchor()?)))
        .collect();
    stops.dedup_by_key(|s| s.0);
    for w in stops.windows(2) {
        flight(w[0].1, w[1].1, ink, unit, &mut out);
    }
    out
}

/// `#n 0.12ns`, the `max(Incr)` stage starred, with the SDF delay of the same arc.
fn stage_text(
    path: &TimingPath,
    i: usize,
    max: Option<usize>,
    sdf: Option<(&SdfData, &SdfIndex)>,
) -> String {
    let pt = &path.data_points[i];
    let mut s = String::new();
    if Some(i) == max {
        s.push_str("★ max Incr ");
    }
    let _ = write!(s, "#{}", i + 1);
    if let Some(d) = pt.incr_ns {
        let _ = write!(s, " {d:.2}ns");
    }
    if let Some(d) = sdf.and_then(|(f, index)| sdf_ns(f, index, &pt.point)) {
        let _ = write!(s, " SDF {d:.2}ns");
    }
    s
}

/// The SDF delay arriving at report pin `point`: its cell's `IOPATH` to that pin,
/// else the `INTERCONNECT` ending there.
fn sdf_ns(sdf: &SdfData, index: &SdfIndex, point: &str) -> Option<f64> {
    let cell = point.rsplit_once('/').and_then(|(inst, pin)| {
        let arcs = index
            .cell_delays_for(sdf, inst)
            .into_iter()
            .filter(|p| p.to_pin == pin);
        worst(arcs.map(SdfIoPath::worst_ns))
    });
    let wires = index.interconnects_to(sdf, point);
    cell.or_else(|| worst(wires.map(SdfInterconnect::worst_ns)))
}

fn summary_of(
    path: &TimingPath,
    found: &[(Option<DesignRef>, Option<MatchKind>)],
) -> OverlaySummary {
    let resolved = path.data_points.iter().zip(found).enumerate();
    OverlaySummary {
        matched_stages: found.iter().filter(|f| f.0.is_some()).count(),
        total_stages: path.data_points.len(),
        resolved: resolved
            .map(|(i, (pt, f))| ResolvedPoint {
                stage_index: i,
                raw_point: pt.point.clone(),
                design_ref: f.0,
                match_kind: f.1,
            })
            .collect(),
        max_incr_stage: path.max_incr_stage().map(|(i, _)| i),
    }
}

type Clock<'s> = (&'s str, Option<f64>, &'s [SdcTarget]);

/// Every clock, primary clocks first: the position picks its colour.
fn clocks(sdc: &SdcConstraints) -> Vec<Clock<'_>> {
    let primary = sdc
        .clocks
        .iter()
        .map(|c| (c.name.as_str(), Some(c.period_ns), &c.targets[..]));
    let generated = sdc.generated_clocks.iter();
    primary
        .chain(generated.map(|g| (g.name.as_str(), g.derived_period_ns, &g.targets[..])))
        .collect()
}

fn clock_ink(sdc: &SdcConstraints, name: &str) -> Rgba {
    let i = clocks(sdc).iter().position(|c| c.0 == name).unwrap_or(0);
    CLOCK_INKS[i % CLOCK_INKS.len()]
}

fn clock_text(name: &str, period: Option<f64>) -> String {
    match period {
        Some(p) => format!("{name} {p:.2}ns"),
        None => name.to_string(),
    }
}

fn io_text(d: &IoDelay) -> String {
    let dir = match d.kind {
        IoDelayKind::Input => "in",
        IoDelayKind::Output => "out",
    };
    let bound = match (d.is_min, d.is_max) {
        (true, false) => " min",
        (false, true) => " max",
        _ => "",
    };
    format!("{dir}{bound} {:.2}ns @{}", d.delay_ns, d.clock)
}

/// Clock-tree outlines, one per object in the first clock's ink, with every
/// badge for that object stacked above it.
#[derive(Default)]
struct Badges {
    list: Vec<Badge>,
    at: HashMap<DesignRef, usize, RandomState>,
}

struct Badge {
    mark: Mark,
    ink: Rgba,
    texts: Vec<(String, Rgba)>,
}

impl Badges {
    fn add(&mut self, key: DesignRef, mark: Cow<'_, Mark>, ink: Rgba, text: Option<String>) {
        let b = match self.at.get(&key) {
            Some(&i) => {
                let b = &mut self.list[i];
                b.mark = std::mem::replace(&mut b.mark, Mark::Wires(Vec::new())).merge(&mark);
                b
            }
            None => {
                self.at.insert(key, self.list.len());
                self.list.push(Badge {
                    mark: mark.into_owned(),
                    ink,
                    texts: Vec::new(),
                });
                let Some(b) = self.list.last_mut() else {
                    return;
                };
                b
            }
        };
        if let Some(t) = text.filter(|t| !b.texts.iter().any(|(s, _)| s == t)) {
            b.texts.push((t, ink));
        }
    }

    fn draw(self, unit: f64) -> Vec<Primitive> {
        let mut out = Vec::new();
        for b in self.list {
            if let Some(at) = draw_mark(&b.mark, b.ink, false, unit, &mut out) {
                for (k, (text, ink)) in b.texts.into_iter().enumerate() {
                    out.push(label(Point::new(at.x, at.y - k as f64 * unit), text, ink));
                }
            }
        }
        out
    }
}

/// Outlines of every item of each of `keys` on the schematic, in one pass: a
/// net's own lines, or the box of an instance or port; none for a key without.
pub(crate) fn sch_marks(
    scene: &Scene,
    keys: impl IntoIterator<Item = DesignRef>,
) -> HashMap<DesignRef, Mark, RandomState> {
    let mut marks: HashMap<DesignRef, Option<Mark>, RandomState> =
        keys.into_iter().map(|k| (k, None)).collect();
    for it in scene.items.iter().filter(|i| !i.layer.is_overlay()) {
        let Some((key, mark)) = it.design_ref.and_then(|r| Some((r, marks.get_mut(&r)?))) else {
            continue;
        };
        match (key, mark) {
            (DesignRef::Net(..), mark) => {
                if !matches!(it.primitive, Primitive::Polyline { .. }) {
                    continue;
                }
                match mark {
                    Some(Mark::Wires(lines)) => lines.push(it.primitive.clone()),
                    mark => *mark = Some(Mark::Wires(vec![it.primitive.clone()])),
                }
            }
            (_, Some(Mark::Area(b))) => *b = b.union(it.bounds()),
            (_, mark) => *mark = Some(Mark::Area(it.bounds())),
        }
    }
    marks
        .into_iter()
        .filter_map(|(k, m)| Some((k, m?)))
        .collect()
}

/// Names to the first of equal names, read plainly (`\` escapes dropped).
type Index<'a, T> = HashMap<Cow<'a, str>, T, RandomState>;

fn index<'a, T>(items: impl Iterator<Item = (&'a str, T)>) -> Index<'a, T> {
    let mut map = Index::default();
    for (name, v) in items {
        map.entry(plain(name)).or_insert(v);
    }
    map
}

/// One schematic module and the instance names that lead to it from the top.
pub(crate) struct Sch<'a> {
    design: &'a Design,
    id: ModuleId,
    /// `u_alu/` inside `u_alu`; `None` when the hierarchy path does not lead to `id`.
    prefix: Option<String>,
    insts: OnceCell<Index<'a, InstanceId>>,
    /// Ports, then nets: a port wins over a net of its name.
    nets: OnceCell<Index<'a, DesignRef>>,
    /// Instances, in module order, with a Liberty clock pin on each net.
    clock_pins: OnceCell<HashMap<NetId, Vec<InstanceId>, RandomState>>,
}

impl<'a> Sch<'a> {
    pub(crate) fn new(design: &'a Design, id: ModuleId, path: &[InstanceId]) -> Self {
        let starts = design.top_modules.iter().copied();
        let prefix = starts
            .chain(design.modules.iter().map(|m| m.id))
            .find_map(|top| {
                let mut prefix = String::new();
                let end = path.iter().try_fold(top, |m, i| {
                    let inst = design.module(m).instances.get(i.index())?;
                    prefix.push_str(&plain(&inst.name));
                    prefix.push('/');
                    Some(inst.module_id)
                })?;
                (end == id).then_some(prefix)
            });
        Self {
            design,
            id,
            prefix,
            insts: OnceCell::new(),
            nets: OnceCell::new(),
            clock_pins: OnceCell::new(),
        }
    }

    fn inst(&self, name: &str) -> Option<DesignRef> {
        let insts = self.insts.get_or_init(|| {
            let m = self.design.module(self.id);
            index(m.instances.iter().map(|i| (i.name.as_str(), i.id)))
        });
        Some(DesignRef::Instance(self.id, *insts.get(&*plain(name))?))
    }

    /// The port, else the net, named `name` or the bus above it.
    fn net(&self, name: &str) -> Option<DesignRef> {
        let names = self.nets.get_or_init(|| {
            let (m, id) = (self.design.module(self.id), self.id);
            let ports = m
                .ports
                .iter()
                .map(|p| (p.name.as_str(), DesignRef::Port(id, p.id)));
            index(
                ports.chain(
                    m.nets
                        .iter()
                        .map(|n| (n.name.as_str(), DesignRef::Net(id, n.id))),
                ),
            )
        });
        let full = plain(name);
        let mut name: &str = &full;
        loop {
            if let Some(&r) = names.get(name) {
                return Some(r);
            }
            name = strip_bus_bit(name, ('[', ']'))?;
        }
    }

    /// A report name below this module: the whole name, then the instance of
    /// its last pin, both exact; else the instance of its first segment.
    pub(crate) fn find(&self, name: &str) -> (Option<DesignRef>, Option<MatchKind>) {
        let found = self.prefix.as_deref().and_then(|prefix| {
            let rest = scoped(name, prefix)?;
            let (first, last) = (cuts(rest, '/').next(), cuts(rest, '/').last());
            let exact = self.inst(rest).or_else(|| self.net(rest));
            exact
                .or_else(|| self.inst(&rest[..last?]))
                .map(|r| (r, MatchKind::ExactLeaf))
                .or_else(|| Some((self.inst(&rest[..first?])?, MatchKind::ProjectedOwner)))
        });
        (found.map(|f| f.0), found.map(|f| f.1))
    }

    fn pin_name(&self, inst: &Instance, c: &PortConn) -> Option<SmolStr> {
        let child = self.design.module(inst.module_id);
        c.port_name
            .clone()
            .or_else(|| Some(child.ports.get(c.port_index)?.name.clone()))
    }

    /// Objects an SDC target names, each with the net it drives the clock on.
    fn roots(&self, t: &SdcTarget) -> Vec<(DesignRef, Option<NetId>)> {
        let m = self.design.module(self.id);
        match t {
            SdcTarget::Pin(s) => {
                let (Some(key @ DesignRef::Instance(_, i)), Some(MatchKind::ExactLeaf)) =
                    self.find(s)
                else {
                    return Vec::new();
                };
                let pin = s.rsplit_once('/').map_or(s.as_str(), |(_, p)| p);
                let inst = m.instance(i);
                let conn = inst
                    .connections
                    .iter()
                    .find(|c| self.pin_name(inst, c).is_some_and(|n| n == pin));
                vec![(key, conn.and_then(|c| c.net_ids.first().copied()))]
            }
            SdcTarget::Net(s) => match self.net(s) {
                Some(key @ DesignRef::Net(_, n)) => vec![(key, Some(n))],
                Some(key) => vec![(key, None)],
                None => Vec::new(),
            },
            SdcTarget::Cell(s) => self.inst(s).map(|k| (k, None)).into_iter().collect(),
            SdcTarget::Clock(_) => Vec::new(),
            _ => m
                .ports
                .iter()
                .filter(|p| t.matches_port(&p.name, Some(p.dir)))
                .map(|p| {
                    (
                        DesignRef::Port(self.id, p.id),
                        p.net_id.or_else(|| m.find_net(&p.name)),
                    )
                })
                .collect(),
        }
    }

    /// Instances whose Liberty clock pin is on `net`; never a guess from fanout.
    fn clocked(&self, net: NetId) -> Vec<DesignRef> {
        let by_net = self.clock_pins.get_or_init(|| {
            let mut by_net = HashMap::<_, Vec<_>, RandomState>::default();
            for inst in &self.design.module(self.id).instances {
                let Some(cell) = self.design.cell_meta(inst.module_id) else {
                    continue;
                };
                for c in &inst.connections {
                    let pin = self.pin_name(inst, c).and_then(|p| cell.find_pin(&p));
                    if !pin.is_some_and(|p| p.is_clock) {
                        continue;
                    }
                    for &n in &c.net_ids {
                        let insts = by_net.entry(n).or_default();
                        if insts.last() != Some(&inst.id) {
                            insts.push(inst.id);
                        }
                    }
                }
            }
            by_net
        });
        let insts = by_net.get(&net).into_iter().flatten();
        insts.map(|&i| DesignRef::Instance(self.id, i)).collect()
    }

    /// `(instance or PIN, pin)` ends of every net, named from the top as SDF names them.
    fn net_pins(&self, prefix: &str) -> HashMap<NetId, Vec<(SmolStr, SmolStr)>, RandomState> {
        let m = self.design.module(self.id);
        let mut pins = HashMap::<_, Vec<_>, RandomState>::default();
        for inst in &m.instances {
            let owner: SmolStr = format!("{prefix}{}", plain(&inst.name)).into();
            for c in &inst.connections {
                let Some(pin) = self.pin_name(inst, c) else {
                    continue;
                };
                for (k, &net) in c.net_ids.iter().enumerate() {
                    if !c.net_ids[..k].contains(&net) {
                        pins.entry(net)
                            .or_default()
                            .push((owner.clone(), pin.clone()));
                    }
                }
            }
        }
        let owner = prefix.strip_suffix('/').unwrap_or("PIN");
        for p in &m.ports {
            if let Some(net) = p.net_id.or_else(|| m.find_net(&p.name)) {
                pins.entry(net)
                    .or_default()
                    .push((owner.into(), p.name.clone()));
            }
        }
        pins
    }

    /// Standalone SDF: each cell's worst `IOPATH` and each net's worst
    /// `INTERCONNECT` between its own pins; no path, no slack.
    fn sdf_prims(&self, scene: &Scene, sdf: &SdfData, index: &SdfIndex) -> Vec<Primitive> {
        let mut out = Vec::new();
        let Some(prefix) = self.prefix.as_deref() else {
            return out;
        };
        let mut notes = Vec::new();
        for cell in &sdf.cells {
            let ns = worst(cell.iopaths.iter().map(SdfIoPath::worst_ns));
            let key = scoped(&cell.instance, prefix).and_then(|n| self.inst(n));
            if let (Some(ns), Some(key)) = (ns, key) {
                notes.push((key, format!("SDF {} {ns:.2}ns", cell.celltype)));
            }
        }
        let pins = self.net_pins(prefix);
        for net in &self.design.module(self.id).nets {
            let ends = pins.get(&net.id).map_or(&[][..], Vec::as_slice);
            let arcs = index.interconnects_matching_pins(sdf, ends);
            if let Some(ns) = worst(arcs.into_iter().map(SdfInterconnect::worst_ns)) {
                let key = DesignRef::Net(self.id, net.id);
                notes.push((key, format!("SDF wire {ns:.2}ns")));
            }
        }
        let marks = sch_marks(scene, notes.iter().map(|n| n.0));
        for (key, text) in notes {
            if let Some(at) = marks.get(&key).and_then(|m| m.label_at(1.0)) {
                out.push(label(at, text, SDF_INK));
            }
        }
        out
    }
}

/// `name` below the instance path `prefix` (`u_alu/`), split only at unescaped
/// dividers: a name in another branch is not below it.
fn scoped<'n>(name: &'n str, prefix: &str) -> Option<&'n str> {
    let Some(head) = prefix.strip_suffix('/') else {
        return Some(name);
    };
    let cut = cuts(name, '/').find(|&c| plain(&name[..c]) == head)?;
    Some(&name[cut + 1..])
}

/// A physical layout, its names matched by the cross-probe rules of
/// [`crate::phys::cross_probe`], and the RTL context of a Split view.
pub(crate) struct Phys<'a> {
    phys: &'a PhysicalLayout,
    rtl: Option<(&'a Design, ModuleId, &'a CrossProbeMap)>,
    /// Outline margin and label height: a hundredth of the chip.
    pub(crate) unit: f64,
    comps: OnceCell<Index<'a, u32>>,
    nets: OnceCell<PhysNames<'a>>,
}

/// Net ids by name, each the first net in layout order.
#[derive(Default)]
struct PhysNames<'a> {
    plain: Index<'a, u32>,
    exact: HashMap<&'a str, u32, RandomState>,
    /// By the port of a `( PIN port )` connection.
    ports: HashMap<&'a str, u32, RandomState>,
    /// Every net, in layout order, with a `(component, pin)` connection, the
    /// component read plainly.
    pins: HashMap<(Cow<'a, str>, &'a str), Vec<u32>, RandomState>,
}

/// Each listed net's outlines, by net id.
pub(crate) type WireMap = HashMap<u32, Vec<Primitive>, RandomState>;

impl<'a> Phys<'a> {
    pub(crate) fn new(
        phys: &'a PhysicalLayout,
        rtl: Option<(&'a Design, ModuleId, &'a CrossProbeMap)>,
    ) -> Self {
        let span = phys.bounds.width().max(phys.bounds.height());
        let unit = if span > 0.0 { span / 100.0 } else { 1.0 };
        Self {
            phys,
            rtl,
            unit,
            comps: OnceCell::new(),
            nets: OnceCell::new(),
        }
    }

    fn comp(&self, name: &str) -> Option<PhysRef> {
        let comps = self.comps.get_or_init(|| {
            index(
                self.phys
                    .components
                    .iter()
                    .map(|c| (c.inst_name.as_str(), c.id)),
            )
        });
        Some(PhysRef::Component(*comps.get(&*plain(name))?))
    }

    fn names(&self) -> &PhysNames<'a> {
        self.nets.get_or_init(|| {
            let nets = &self.phys.nets;
            let mut names = PhysNames {
                plain: index(nets.iter().map(|n| (n.net_name.as_str(), n.id))),
                ..PhysNames::default()
            };
            for n in nets {
                names.exact.entry(&n.net_name).or_insert(n.id);
                for (c, p) in &n.pins {
                    if c == "PIN" {
                        names.ports.entry(p).or_insert(n.id);
                    }
                    let on = names.pins.entry((plain(c), p)).or_default();
                    if on.last() != Some(&n.id) {
                        on.push(n.id);
                    }
                }
            }
            names
        })
    }

    /// The net named `name`, or `name` without its trailing numeric bits; never
    /// another bit of the bus (`alu_result[31]` is not `alu_result[0]`).
    fn net(&self, name: &str) -> Option<PhysRef> {
        let nets = &self.names().plain;
        let full = plain(name);
        let mut name: &str = &full;
        loop {
            if let Some(&id) = nets.get(name) {
                return Some(PhysRef::Net(id));
            }
            name = strip_bus_bit(name, self.phys.bus_bit_chars)?;
        }
    }

    /// As [`Sch::find`], over DEF components and nets.
    pub(crate) fn find(&self, name: &str) -> (Option<PhysRef>, Option<MatchKind>) {
        let d = self.phys.divider_char;
        let (first, last) = (cuts(name, d).next(), cuts(name, d).last());
        let found = (self.comp(name).or_else(|| self.net(name)))
            .or_else(|| self.comp(&name[..last?]))
            .map(|r| (r, MatchKind::ExactLeaf))
            .or_else(|| Some((self.comp(&name[..first?])?, MatchKind::ProjectedOwner)));
        (found.map(|f| f.0), found.map(|f| f.1))
    }

    /// The key the active scene selects `r` by: its RTL match in Split, else itself.
    pub(crate) fn key(&self, r: PhysRef) -> DesignRef {
        match (self.rtl, r) {
            (Some((_, _, xprobe)), r) => xprobe.resolve(r),
            (None, PhysRef::Component(id)) => DesignRef::PhysicalCell(id),
            (None, PhysRef::Net(id)) => DesignRef::PhysicalNet(id),
        }
    }

    pub(crate) fn mark(&self, r: PhysRef, wires: &WireMap) -> Option<Mark> {
        match r {
            PhysRef::Component(id) => {
                let c = self.phys.component(id)?;
                Some(if c.has_lef_size {
                    Mark::Area(c.bbox)
                } else {
                    Mark::Origin(chip_to_world(c.origin_um))
                })
            }
            PhysRef::Net(id) => Some(Mark::Wires(
                wires.get(&id).filter(|w| !w.is_empty())?.clone(),
            )),
        }
    }

    /// Unfilled outlines of the listed nets' wires and pins, in one pass over
    /// the top cell, whatever part of the chip the scene shows.
    fn wires(&self, refs: impl Iterator<Item = PhysRef>) -> WireMap {
        let net = |r: PhysRef| match r {
            PhysRef::Net(id) => Some(id),
            PhysRef::Component(_) => None,
        };
        let mut out: WireMap = refs.filter_map(net).map(|id| (id, Vec::new())).collect();
        if out.is_empty() {
            return out;
        }
        let top = self.phys.cells.get(self.phys.top_cell);
        for s in top.iter().flat_map(|c| &c.shapes) {
            let Some(lines) = s.ref_id.and_then(net).and_then(|id| out.get_mut(&id)) else {
                continue;
            };
            lines.push(match &s.geom {
                PhysGeom::Rect(b) => outline(chip_aabb_to_world(*b), VIOLATED, false),
                PhysGeom::Polygon(pts) => {
                    let points = pts.iter().map(|&p| chip_to_world(p)).collect();
                    Primitive::Polygon {
                        points,
                        fill: None,
                        stroke: VIOLATED,
                    }
                }
                // A repetition is OASIS geometry, which names no net.
                PhysGeom::Via(_) | PhysGeom::Label(_) | PhysGeom::Repeated(_) => continue,
            });
        }
        out
    }

    /// What an SDC target names; a pin brings the nets wired to it.
    fn roots(&self, t: &SdcTarget) -> Vec<PhysRef> {
        match t {
            SdcTarget::Pin(s) => {
                let mut out: Vec<_> = self.find(s).0.into_iter().collect();
                if let Some((comp, pin)) = s.rsplit_once(self.phys.divider_char) {
                    let wired = self.names().pins.get(&(plain(comp), pin));
                    out.extend(wired.into_iter().flatten().map(|&id| PhysRef::Net(id)));
                }
                out
            }
            SdcTarget::Net(s) => self.net(s).into_iter().collect(),
            SdcTarget::Cell(s) => self.comp(s).into_iter().collect(),
            SdcTarget::Clock(_) => Vec::new(),
            _ => self.port_nets(t),
        }
    }

    /// One net per top-level port `t` names, over the RTL ports of a Split
    /// view and the DEF pins. `AllInputs`/`AllOutputs` need the RTL directions.
    fn port_nets(&self, t: &SdcTarget) -> Vec<PhysRef> {
        let rtl = self.rtl.map_or(&[][..], |(d, m, _)| &d.module(m).ports[..]);
        let mut dirs = HashMap::<&str, _, RandomState>::default();
        for p in rtl {
            dirs.entry(p.name.as_str()).or_insert(p.dir);
        }
        let dir = |name: &str| dirs.get(name).copied();
        let pins = self
            .phys
            .nets
            .iter()
            .flat_map(|n| &n.pins)
            .filter(|(c, _)| c == "PIN");
        let mut names: Vec<&str> = rtl.iter().map(|p| p.name.as_str()).collect();
        names.extend(pins.map(|(_, p)| p.as_str()));
        names.sort_unstable();
        names.dedup();
        let hit = names.into_iter().filter(|n| t.matches_port(n, dir(n)));
        hit.filter_map(|n| self.port_net(n)).collect()
    }

    /// The DEF net named `port`, else the one wired to `( PIN port )`, else
    /// in Split the net cross-probing pairs with that RTL port.
    fn port_net(&self, port: &str) -> Option<PhysRef> {
        let nets = &self.phys.nets;
        let names = self.names();
        let paired = |n: &&PhysNetMeta| {
            self.rtl.is_some_and(|(design, m, xprobe)| {
                matches!(xprobe.port_for(xprobe.resolve(PhysRef::Net(n.id))),
                    Some(DesignRef::Port(pm, p)) if pm == m && design.module(m).port(p).name == port)
            })
        };
        let id = (names
            .exact
            .get(port)
            .or_else(|| names.ports.get(port))
            .copied())
        .or_else(|| Some(nets.iter().find(paired)?.id))?;
        Some(PhysRef::Net(id))
    }

    /// Components whose Liberty clock pin is on net `id`, by the DEF pins of the
    /// net and the RTL design's library; never a guess from fanout.
    fn clocked(&self, id: u32) -> Vec<PhysRef> {
        let lib = self.rtl.and_then(|(d, _, _)| d.cell_lib.as_deref());
        let (Some(lib), Some(net)) = (lib, self.phys.net(id)) else {
            return Vec::new();
        };
        let clock_pin = |(c, pin): &(SmolStr, SmolStr)| {
            let PhysRef::Component(id) = self.comp(c)? else {
                return None;
            };
            let comp = self.phys.component(id)?;
            let is_clock = lib.get(&comp.macro_name)?.find_pin(pin)?.is_clock;
            is_clock.then_some(PhysRef::Component(comp.id))
        };
        net.pins.iter().filter_map(clock_pin).collect()
    }

    /// Standalone SDF on the layout: each component's worst `IOPATH` and each
    /// net's worst `INTERCONNECT` between its DEF pins; no path, no slack.
    fn sdf_prims(&self, sdf: &SdfData, index: &SdfIndex) -> Vec<Primitive> {
        let mut out = Vec::new();
        let none = WireMap::default();
        for cell in &sdf.cells {
            let ns = worst(cell.iopaths.iter().map(SdfIoPath::worst_ns));
            let mark = self.comp(&cell.instance).and_then(|r| self.mark(r, &none));
            if let (Some(ns), Some(at)) = (ns, mark.and_then(|m| m.label_at(self.unit))) {
                out.push(label(
                    at,
                    format!("SDF {} {ns:.2}ns", cell.celltype),
                    SDF_INK,
                ));
            }
        }
        for net in &self.phys.nets {
            let arcs = index.interconnects_matching_pins(sdf, &net.pins);
            let ns = worst(arcs.into_iter().map(SdfInterconnect::worst_ns));
            let at = net.bbox.and_then(|b| Mark::Area(b).label_at(self.unit));
            if let (Some(ns), Some(at)) = (ns, at) {
                out.push(label(at, format!("SDF wire {ns:.2}ns"), SDF_INK));
            }
        }
        out
    }
}
