//! Dual-domain STA timing-path, SDF, and SDC clock overlays on schematic and
//! physical layout [`Scene`]s.
//!
//! Every overlay item has `design_ref: None`: highlights sit above the shapes
//! they mark, so clicks and `n`/`N` keep selecting those shapes.

use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use foldhash::fast::RandomState;
use smol_str::SmolStr;

use crate::ir::{
    Design, DesignRef, HierarchyPath, Instance, InstanceId, ModuleId, NetId, PortConn, PortDir,
    PortId,
};
use crate::name::{cuts, plain, plain_into, strip_bus_bit};
use crate::phys::{
    CrossProbeMap, PhysGeom, PhysRef, PhysicalLayout, chip_aabb_to_world, chip_to_world,
};
use crate::scene::{
    Aabb, Anchor, Layer, LayerId, MarkerKind, Point, Primitive, Rgba, Scene, SceneItem,
};

use super::cts::CtsReport;
use super::cts_overlay;
use super::sdc::{IoDelay, IoDelayKind, SdcConstraints, SdcTarget};
use super::sdf::{SdfData, SdfIndex, SdfInterconnect, SdfIoPath};
use super::timing::{TimingPath, TimingPoint, TimingReport, time_unit_scale_ns};

const VIOLATED: Rgba = Rgba::rgb(255, 85, 85);
const MET: Rgba = Rgba::rgb(80, 220, 120);
/// The `max(Incr)` stage, apart from both statuses.
const MAX_INCR: Rgba = Rgba::rgb(255, 165, 0);
const SDF_INK: Rgba = Rgba::rgb(190, 150, 255);
const NOTE_INK: Rgba = Rgba::rgb(150, 150, 150);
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

/// How one report row resolved: the detail behind [`MatchKind`], the same
/// for the overlays, `sililand verify` and the Inspector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
pub enum ResolveDetail {
    /// A pin of an instance or component, or the instance itself.
    ExactPin,
    ExactNet,
    ExactPort,
    /// A bus net or port, found only without the row's bit.
    BusStripped,
    /// Only an instance or component above the row's object.
    ProjectedOwner,
    /// In Split, an exact component the RTL shows as an owning instance.
    CrossProbedOwner,
    /// A DEF port found through its `( PIN name )` in `NETS`.
    DefPinAlias,
    /// As `DefPinAlias`, while a net of the port's name is another net.
    DefPinAliasConflict,
    /// A `(net)` row only the instance or component owning it matches.
    WrongKindNetToCell,
    /// A leaf instance whose Liberty cell has no such pin.
    MissingPin,
    /// The first of several objects of one kind that share the plain name.
    Ambiguous,
    Unmatched,
    /// Text such as `clock network delay (ideal)`, not a design object.
    NonDesignRow,
}

impl ResolveDetail {
    /// The coarse kind earlier callers read: owners and missing pins project.
    pub fn match_kind(self) -> Option<MatchKind> {
        use ResolveDetail::*;
        match self {
            ExactPin | ExactNet | ExactPort | BusStripped | DefPinAlias | DefPinAliasConflict
            | Ambiguous => Some(MatchKind::ExactLeaf),
            ProjectedOwner | CrossProbedOwner | WrongKindNetToCell | MissingPin => {
                Some(MatchKind::ProjectedOwner)
            }
            Unmatched | NonDesignRow => None,
        }
    }

    /// The detail a coarse kind stands for, where only the kind is kept.
    pub(crate) fn of_kind(kind: Option<MatchKind>) -> Self {
        match kind {
            Some(MatchKind::ExactLeaf) => Self::ExactPin,
            Some(MatchKind::ProjectedOwner) => Self::ProjectedOwner,
            None => Self::Unmatched,
        }
    }

    /// `[exact, projected, missing]` as counted; text rows count nowhere.
    pub(crate) fn tally(self) -> [usize; 3] {
        use ResolveDetail::*;
        match self {
            ExactPin | ExactNet | ExactPort | DefPinAlias | DefPinAliasConflict => [1, 0, 0],
            BusStripped | ProjectedOwner | CrossProbedOwner | WrongKindNetToCell | Ambiguous => {
                [0, 1, 0]
            }
            MissingPin | Unmatched => [0, 0, 1],
            NonDesignRow => [0, 0, 0],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedPoint {
    pub stage_index: usize,
    pub raw_point: SmolStr,
    pub design_ref: Option<DesignRef>,
    pub match_kind: Option<MatchKind>,
    pub detail: ResolveDetail,
    /// Resolved, with nothing on the scene to mark.
    pub undrawn: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OverlaySummary {
    /// Stages that name an object, exact or not.
    pub matched_stages: usize,
    pub total_stages: usize,
    /// Every design row as exact, projected (owner, bus, ambiguous) or
    /// missing (no object, or no such pin).
    pub exact: usize,
    pub projected: usize,
    pub missing: usize,
    /// Resolved stages with nothing on the scene to mark.
    pub undrawn: usize,
    pub resolved: Vec<ResolvedPoint>,
    pub max_incr_stage: Option<usize>,
}

/// A report row as name resolution reads it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RowRef<'r> {
    pub(crate) name: &'r str,
    pub(crate) is_net: bool,
    /// Tagged `(in)`, `(out)` or `(inout)`: ports before instances.
    pub(crate) port: bool,
}

impl<'r> RowRef<'r> {
    /// A row without its port tag: instances first, then ports, then nets.
    pub(crate) fn of(p: &'r TimingPoint) -> Self {
        Self {
            name: &p.point,
            is_net: p.is_net,
            port: false,
        }
    }

    /// A pin, cell or port name read without a report row.
    pub(crate) fn pin(name: &'r str) -> Self {
        Self {
            name,
            is_net: false,
            port: false,
        }
    }

    fn is_text(self) -> bool {
        self.name.contains(char::is_whitespace)
    }
}

/// What a row resolved to.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Found<'r, R> {
    pub(crate) obj: Option<R>,
    pub(crate) detail: ResolveDetail,
    /// The pin after an instance or component the row names exactly.
    pub(crate) pin: Option<&'r str>,
}

impl<R> Found<'_, R> {
    fn at(obj: R, detail: ResolveDetail) -> Self {
        Self {
            obj: Some(obj),
            detail,
            pin: None,
        }
    }

    fn none(detail: ResolveDetail) -> Self {
        Self {
            obj: None,
            detail,
            pin: None,
        }
    }
}

/// The names one view resolves report rows against: a schematic module's
/// instances, nets and ports, or a layout's components, nets and DEF pins.
trait Lookup {
    type R: Copy;
    fn divider(&self) -> char;
    fn bus(&self) -> (char, char);
    /// The instance or component of that plain name; `true` when several share it.
    fn cell_named(&self, name: &str) -> Option<(Self::R, bool)>;
    fn net_named(&self, name: &str) -> Option<(Self::R, bool)>;
    fn port_named(&self, name: &str) -> Option<(Self::R, ResolveDetail)>;
    /// Whether `cell` has `pin`; `None` when nothing lists its pins.
    fn has_pin(&self, cell: Self::R, pin: &str) -> Option<bool>;
    /// Whether the bus `r` declares `bits` (`[3]`).
    fn holds(&self, r: Self::R, bits: &str) -> bool;
}

/// `name` (below the view) by the row's kind: a `(net)` row a net, a port
/// row a port, a pin its instance; else the instance owning it. Dividers are
/// cut before escapes are dropped.
fn resolve_row<'r, L: Lookup>(l: &L, name: &'r str, row: RowRef<'_>) -> Found<'r, L::R> {
    use ResolveDetail::*;
    let d = l.divider();
    if (row.is_net || row.port)
        && let Some(f) = signal(l, name, !row.is_net)
    {
        return f;
    }
    if !row.is_net {
        if let Some((c, dup)) = l.cell_named(name) {
            return Found::at(c, if dup { Ambiguous } else { ExactPin });
        }
        if let Some(cut) = cuts(name, d).last()
            && let Some((c, dup)) = l.cell_named(&name[..cut])
        {
            let pin = &name[cut + d.len_utf8()..];
            let detail = match (dup, l.has_pin(c, pin)) {
                (true, _) => Ambiguous,
                (false, Some(false)) => MissingPin,
                _ => ExactPin,
            };
            let pin = Some(pin);
            return Found {
                obj: Some(c),
                detail,
                pin,
            };
        }
        if !row.port
            && let Some(f) = signal(l, name, true)
        {
            return f;
        }
    }
    let owner = cuts(name, d)
        .next()
        .and_then(|cut| l.cell_named(&name[..cut]));
    match owner {
        Some((c, _)) if row.is_net => Found::at(c, WrongKindNetToCell),
        Some((c, _)) => Found::at(c, ProjectedOwner),
        None => Found::none(Unmatched),
    }
}

/// The net or port named `name`, else the bus it is a bit of.
fn signal<'r, L: Lookup>(l: &L, name: &str, port_first: bool) -> Option<Found<'r, L::R>> {
    use ResolveDetail::*;
    let exact = |n: &str| {
        let port = || l.port_named(n);
        let net = || {
            let (r, dup) = l.net_named(n)?;
            Some((r, if dup { Ambiguous } else { ExactNet }))
        };
        if port_first {
            port().or_else(net)
        } else {
            net().or_else(port)
        }
    };
    let full = plain(name);
    let mut base: &str = &full;
    loop {
        if let Some((r, detail)) = exact(base) {
            let bits = &full[base.len()..];
            let stripped = !bits.is_empty() && !l.holds(r, bits);
            let detail = match detail {
                ExactNet | ExactPort if stripped => BusStripped,
                d => d,
            };
            return Some(Found::at(r, detail));
        }
        base = strip_bus_bit(base, l.bus())?;
    }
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
    let (r, i) = (report, active_path);
    schematic_timing(scene, design, module_id, path, r, i, sdf, visible, false)
}

/// [`apply_timing_to_schematic`] of the top module on a scene an export
/// filtered: a flightline breaks at a stage the filter took out instead of
/// jumping over it.
pub(crate) fn apply_timing_to_filtered_schematic(
    scene: &mut Scene,
    design: &Design,
    module_id: ModuleId,
    report: Option<&TimingReport>,
    active_path: usize,
    sdf: Option<&SdfData>,
) -> OverlaySummary {
    strip_layer(scene, LayerId::TIMING_PATH);
    let index = sdf.map(SdfIndex::new);
    let (root, sdf) = (HierarchyPath::default(), sdf.zip(index.as_ref()));
    let (r, i) = (report, active_path);
    schematic_timing(scene, design, module_id, &root, r, i, sdf, true, true)
}

/// The timing overlay on a schematic; `cut` breaks flightlines at stages
/// that resolve but have nothing drawn.
#[allow(clippy::too_many_arguments)]
pub(crate) fn schematic_timing(
    scene: &mut Scene,
    design: &Design,
    module_id: ModuleId,
    path: &HierarchyPath,
    report: Option<&TimingReport>,
    active_path: usize,
    sdf: Option<(&SdfData, &SdfIndex)>,
    visible: bool,
    cut: bool,
) -> OverlaySummary {
    if report.is_none() && sdf.is_none() {
        return OverlaySummary::default();
    }
    let sch = Sch::new(design, module_id, &path.0);
    let corner = Point::new(scene.bounds.min_x, scene.bounds.min_y - 1.0);
    let (mut prims, mut summary) = (Vec::new(), OverlaySummary::default());
    if let Some(r) = report
        && let Some(tp) = r.paths.get(active_path)
    {
        let found: Vec<_> = tp
            .data_points
            .iter()
            .map(|p| sch.resolve(RowRef::of(p)))
            .collect();
        let marks = sch_marks(scene, found.iter().filter_map(|f| f.obj));
        let mark = |f: &Found<'_, DesignRef>| Some(Cow::Borrowed(marks.get(&f.obj?)?));
        let shown: Vec<_> = found.iter().map(|f| (f.obj, f.detail, mark(f))).collect();
        prims = path_prims(tp, &shown, sdf, TimeFmt::of(r), 1.0, corner, cut);
        summary = summary_of(tp, &shown);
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
    let sta = Sta {
        report,
        sdf,
        active_path,
        visible: [false, visible, false],
        ..Sta::default()
    };
    layout_sta(scene, phys, rtl_ctx, sta).0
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
        let clocks = clocks(sdc);
        for (ci, &(name, period, targets)) in clocks.iter().enumerate() {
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
            let ink = clock_ink(&clocks, &d.clock);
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
    let sta = Sta {
        sdc: Some(sdc),
        visible: [visible, false, false],
        ..Sta::default()
    };
    layout_sta(scene, phys, rtl_ctx, sta);
}

/// Applies the SDC clocks, the active timing path or standalone SDF delays,
/// and the CTS cohort of `active_path` onto a physical layout `Scene` already
/// without those layers, each as its own `apply_*` function draws it, from one
/// name resolution and one wire scan. The SDF index is built here when not
/// given; the CTS layer shows whenever `cts` is given.
#[allow(clippy::too_many_arguments)]
pub fn apply_sta_to_layout_clean(
    scene: &mut Scene,
    phys: &PhysicalLayout,
    rtl_ctx: Option<(&Design, ModuleId, &CrossProbeMap)>,
    sdc: Option<&SdcConstraints>,
    report: Option<&TimingReport>,
    active_path: usize,
    sdf: Option<(&SdfData, Option<&SdfIndex>)>,
    cts: Option<&CtsReport>,
    show_clocks: bool,
    show_timing: bool,
) -> OverlaySummary {
    let built = sdf.filter(|s| s.1.is_none()).map(|s| SdfIndex::new(s.0));
    let sdf = sdf.and_then(|(f, index)| Some((f, index.or(built.as_ref())?)));
    let visible = [show_clocks, show_timing, true];
    let sta = Sta {
        sdc,
        report,
        sdf,
        cts,
        active_path,
        visible,
    };
    layout_sta(scene, phys, rtl_ctx, sta).0
}

/// The STA layers one layout pass draws, each left out when `None`.
#[derive(Default)]
pub(super) struct Sta<'s> {
    pub(super) sdc: Option<&'s SdcConstraints>,
    pub(super) report: Option<&'s TimingReport>,
    pub(super) sdf: Option<(&'s SdfData, &'s SdfIndex)>,
    pub(super) cts: Option<&'s CtsReport>,
    pub(super) active_path: usize,
    /// Whether the clock, timing and CTS layers show.
    pub(super) visible: [bool; 3],
}

/// Draws `sta` onto a layout `scene` without its layers, every name it needs
/// resolved together; returns the timing summary and the CTS sinks.
pub(super) fn layout_sta(
    scene: &mut Scene,
    phys: &PhysicalLayout,
    rtl_ctx: Option<(&Design, ModuleId, &CrossProbeMap)>,
    sta: Sta<'_>,
) -> (OverlaySummary, Vec<ResolvedPoint>) {
    let sdc = sta.sdc.filter(|s| s.has_clock_overlay());
    let clocks = sdc.map(clocks).unwrap_or_default();
    let io_delays = sdc.map_or(&[][..], |s| &s.io_delays[..]);
    let path = sta.report.and_then(|r| r.paths.get(sta.active_path));
    let points = path.map_or(&[][..], |p| &p.data_points[..]);
    let lone_sdf = sta.sdf.filter(|_| sta.report.is_none());
    let sinks = (sta.cts)
        .map(|c| cts_overlay::pins(c, sta.active_path))
        .unwrap_or_default();
    let ask = Ask {
        finds: (points.iter().map(|p| p.point.as_str()))
            .chain(sinks.iter().copied())
            .collect(),
        clocks: clocks.iter().flat_map(|c| c.2).collect(),
        ports: io_delays.iter().flat_map(|d| &d.targets).collect(),
        comps: (lone_sdf.iter().flat_map(|(f, _)| &f.cells))
            .map(|c| c.instance.as_str())
            .collect(),
    };
    let ph = Phys::resolve(phys, rtl_ctx, &ask);
    let roots: Vec<Vec<PhysRef>> = clocks
        .iter()
        .map(|c| c.2.iter().flat_map(|t| ph.roots(t)).collect())
        .collect();
    let io: Vec<Vec<PhysRef>> = io_delays
        .iter()
        .map(|d| d.targets.iter().flat_map(|t| ph.port_nets(t)).collect())
        .collect();
    let found: Vec<_> = (points.iter())
        .map(|p| ph.resolve_point(RowRef::of(p)))
        .collect();
    let nets = roots.iter().chain(&io).flatten().copied();
    let wires = ph.wires(nets.chain(found.iter().filter_map(|f| f.obj)));

    if sdc.is_some() {
        let mut badges = Badges::default();
        let mut add = |r: PhysRef, ink: Rgba, text: Option<String>| {
            if let Some(mark) = ph.mark(r, &wires) {
                badges.add(ph.key(r), mark, ink, text);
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
        for (d, refs) in io_delays.iter().zip(&io) {
            let ink = clock_ink(&clocks, &d.clock);
            for &r in refs {
                add(r, ink, Some(io_text(d)));
            }
        }
        let z = 900i32.max(scene.max_base_z().saturating_add(20));
        push_layer(
            scene,
            Layer::clock_tree(sta.visible[0]),
            z,
            badges.draw(ph.unit),
        );
    }

    let mut summary = OverlaySummary::default();
    if sta.report.is_some() || sta.sdf.is_some() {
        let corner = Point::new(phys.bounds.min_x, phys.bounds.min_y - ph.unit);
        let mut prims = Vec::new();
        if let (Some(tp), Some(r)) = (path, sta.report) {
            let shown: Vec<_> = (found.iter())
                .map(|f| {
                    let mark = f.obj.and_then(|r| ph.mark(r, &wires));
                    (f.obj.map(|r| ph.key(r)), ph.split_detail(f), mark)
                })
                .collect();
            let fmt = TimeFmt::of(r);
            prims = path_prims(tp, &shown, sta.sdf, fmt, ph.unit, corner, false);
            summary = summary_of(tp, &shown);
        } else if let Some((sdf, index)) = lone_sdf {
            prims = ph.sdf_prims(sdf, index);
        }
        let z = 950i32.max(scene.max_base_z().saturating_add(30));
        push_layer(scene, Layer::timing_path(sta.visible[1]), z, prims);
    }

    let resolved = match sta.cts {
        Some(cts) => cts_overlay::layout(scene, &ph, cts, sta.active_path, sinks, sta.visible[2]),
        None => Vec::new(),
    };
    (summary, resolved)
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

/// Each data stage as the scene shows it: its key, how it resolved and its mark.
type Shown<'m> = (Option<DesignRef>, ResolveDetail, Option<Cow<'m, Mark>>);

/// How report times read on the canvas: in the unit the report names, else
/// in ns with one note that the unit was assumed.
#[derive(Clone, Copy)]
struct TimeFmt<'s> {
    scale: f64,
    unit: &'s str,
    assumed: bool,
}

impl<'s> TimeFmt<'s> {
    fn of(report: &'s TimingReport) -> Self {
        let digits = |c: char| c.is_ascii_digit() || c == '.' || c.is_whitespace();
        let unit = report
            .time_unit
            .as_deref()
            .map(|u| u.trim_start_matches(digits));
        match unit.and_then(|u| Some((time_unit_scale_ns(u)?, u))) {
            Some((scale, unit)) if scale > 0.0 => Self {
                scale,
                unit,
                assumed: false,
            },
            _ => Self {
                scale: 1.0,
                unit: "ns",
                assumed: report.time_unit.is_none(),
            },
        }
    }

    fn t(self, ns: f64) -> String {
        format!("{:.2}{}", ns / self.scale, self.unit)
    }
}

/// Status and slack, one outline and label per object however often the path
/// visits it, and flightlines through the stages in order, broken where a
/// stage names nothing in the design or, with `cut`, nothing drawn.
/// `shown` has one entry per data stage.
fn path_prims(
    path: &TimingPath,
    shown: &[Shown<'_>],
    sdf: Option<(&SdfData, &SdfIndex)>,
    fmt: TimeFmt<'_>,
    unit: f64,
    corner: Point,
    cut: bool,
) -> Vec<Primitive> {
    let (ink, status) = if path.is_violated() {
        (VIOLATED, "VIOLATED")
    } else {
        (MET, "MET")
    };
    let max = path.max_incr_stage().map(|(i, _)| i);
    let text = format!(
        "{status} slack {} {}",
        fmt.t(path.slack_ns),
        path.check_kind
    );
    let mut out = vec![label(corner, text, ink)];
    if fmt.assumed {
        let at = Point::new(corner.x, corner.y - unit);
        out.push(label(at, "(unit assumed ns)", NOTE_INK));
    }
    let hits: Vec<_> = (shown.iter().enumerate())
        .filter_map(|(i, (key, _, mark))| Some((i, (*key)?, mark.clone()?)))
        .collect();
    let mut done = Vec::new();
    for (_, key, _) in &hits {
        if done.contains(key) {
            continue;
        }
        done.push(*key);
        let visits: Vec<_> = hits.iter().filter(|h| h.1 == *key).collect();
        let starred = visits.iter().any(|h| Some(h.0) == max);
        let ink = if starred { MAX_INCR } else { ink };
        let mark = visits[1..].iter().fold(visits[0].2.clone(), |m, h| {
            Cow::Owned(m.into_owned().merge(&h.2))
        });
        let text: Vec<_> = visits
            .iter()
            .map(|h| stage_text(path, h.0, max, sdf, fmt))
            .collect();
        if let Some(at) = draw_mark(&mark, ink, starred, unit, &mut out) {
            out.push(label(at, text.join(" | "), ink));
        }
    }
    // A net's wires have no anchor: the line passes over them.
    let mut stop: Option<(DesignRef, Point)> = None;
    for (key, detail, mark) in shown {
        let undrawn = cut && key.is_some() && mark.is_none();
        if undrawn || (key.is_none() && *detail != ResolveDetail::NonDesignRow) {
            stop = None;
        }
        let (Some(key), Some(at)) = (*key, mark.as_ref().and_then(|m| m.anchor())) else {
            continue;
        };
        if let Some((from, a)) = stop
            && from != key
        {
            flight(a, at, ink, unit, &mut out);
        }
        stop = Some((key, at));
    }
    out
}

/// `#n 0.12ns`, the `max(Incr)` stage starred, with the SDF delay of the same arc.
fn stage_text(
    path: &TimingPath,
    i: usize,
    max: Option<usize>,
    sdf: Option<(&SdfData, &SdfIndex)>,
    fmt: TimeFmt<'_>,
) -> String {
    let pt = &path.data_points[i];
    let mut s = String::new();
    if Some(i) == max {
        s.push_str("★ max Incr ");
    }
    let _ = write!(s, "#{}", i + 1);
    if let Some(d) = pt.incr_ns {
        let _ = write!(s, " {}", fmt.t(d));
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

fn summary_of(path: &TimingPath, shown: &[Shown<'_>]) -> OverlaySummary {
    let mut s = OverlaySummary {
        total_stages: path.data_points.len(),
        max_incr_stage: path.max_incr_stage().map(|(i, _)| i),
        ..OverlaySummary::default()
    };
    for (i, (pt, (key, detail, mark))) in path.data_points.iter().zip(shown).enumerate() {
        let undrawn = key.is_some() && mark.is_none();
        s.matched_stages += usize::from(key.is_some());
        s.undrawn += usize::from(undrawn);
        let [exact, projected, missing] = detail.tally();
        (s.exact, s.projected, s.missing) = (
            s.exact + exact,
            s.projected + projected,
            s.missing + missing,
        );
        s.resolved.push(ResolvedPoint {
            stage_index: i,
            raw_point: pt.point.clone(),
            design_ref: *key,
            match_kind: detail.match_kind(),
            detail: *detail,
            undrawn,
        });
    }
    s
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

fn clock_ink(clocks: &[Clock<'_>], name: &str) -> Rgba {
    let i = clocks.iter().position(|c| c.0 == name).unwrap_or(0);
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

/// Names to the first of equal names, read plainly (`\` escapes dropped),
/// and whether another object shares that plain name.
type Index<'a, T> = HashMap<Cow<'a, str>, (T, bool), RandomState>;

fn index<'a, T>(items: impl Iterator<Item = (&'a str, T)>) -> Index<'a, T> {
    let mut map = Index::default();
    for (name, v) in items {
        (map.entry(plain(name)))
            .and_modify(|e: &mut (T, bool)| e.1 = true)
            .or_insert((v, false));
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
    ports: OnceCell<Index<'a, PortId>>,
    nets: OnceCell<Index<'a, NetId>>,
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
            ports: OnceCell::new(),
            nets: OnceCell::new(),
            clock_pins: OnceCell::new(),
        }
    }

    pub(crate) fn design(&self) -> &'a Design {
        self.design
    }

    fn inst(&self, name: &str) -> Option<DesignRef> {
        self.cell_named(name).map(|c| c.0)
    }

    /// The port, else the net, named `name` or the bus above it.
    fn net(&self, name: &str) -> Option<DesignRef> {
        let full = plain(name);
        bus_prefixes(&full, ('[', ']')).find_map(|n| {
            let port = self.port_named(n).map(|p| p.0);
            port.or_else(|| self.net_named(n).map(|n| n.0))
        })
    }

    /// A report row below this module, as [`resolve_row`] reads it.
    pub(crate) fn resolve<'r>(&self, row: RowRef<'r>) -> Found<'r, DesignRef> {
        if row.is_text() {
            return Found::none(ResolveDetail::NonDesignRow);
        }
        match self.prefix.as_deref().and_then(|p| scoped(row.name, p)) {
            Some(rest) => resolve_row(self, rest, row),
            None => Found::none(ResolveDetail::Unmatched),
        }
    }

    /// A pin, cell or net name of an SDC or CTS report, as a pin row.
    pub(crate) fn find(&self, name: &str) -> (Option<DesignRef>, Option<MatchKind>) {
        let f = self.resolve(RowRef::pin(name));
        (f.obj, f.detail.match_kind())
    }

    pub(crate) fn pin_name(&self, inst: &Instance, c: &PortConn) -> Option<SmolStr> {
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

impl Lookup for Sch<'_> {
    type R = DesignRef;

    fn divider(&self) -> char {
        '/'
    }

    fn bus(&self) -> (char, char) {
        ('[', ']')
    }

    fn cell_named(&self, name: &str) -> Option<(DesignRef, bool)> {
        let insts = self.insts.get_or_init(|| {
            let m = self.design.module(self.id);
            index(m.instances.iter().map(|i| (i.name.as_str(), i.id)))
        });
        let &(i, dup) = insts.get(&*plain(name))?;
        Some((DesignRef::Instance(self.id, i), dup))
    }

    fn net_named(&self, name: &str) -> Option<(DesignRef, bool)> {
        let nets = self.nets.get_or_init(|| {
            let m = self.design.module(self.id);
            index(m.nets.iter().map(|n| (n.name.as_str(), n.id)))
        });
        let &(n, dup) = nets.get(&*plain(name))?;
        Some((DesignRef::Net(self.id, n), dup))
    }

    fn port_named(&self, name: &str) -> Option<(DesignRef, ResolveDetail)> {
        let ports = self.ports.get_or_init(|| {
            let m = self.design.module(self.id);
            index(m.ports.iter().map(|p| (p.name.as_str(), p.id)))
        });
        let &(p, dup) = ports.get(&*plain(name))?;
        let detail = if dup {
            ResolveDetail::Ambiguous
        } else {
            ResolveDetail::ExactPort
        };
        Some((DesignRef::Port(self.id, p), detail))
    }

    /// By the Liberty cell, the child module's ports and the connections.
    fn has_pin(&self, cell: DesignRef, pin: &str) -> Option<bool> {
        let DesignRef::Instance(m, i) = cell else {
            return None;
        };
        let inst = self.design.module(m).instance(i);
        let child = self.design.module(inst.module_id);
        let lib = self.design.cell_meta(inst.module_id);
        let base = pin.split('[').next().unwrap_or(pin);
        let found = lib.is_some_and(|c| c.find_pin(base).is_some())
            || child.ports.iter().any(|p| p.name == base)
            || (inst.connections.iter()).any(|c| c.port_name.as_deref() == Some(base));
        (found || lib.is_some() || !child.ports.is_empty()).then_some(found)
    }

    fn holds(&self, r: DesignRef, bits: &str) -> bool {
        let m = self.design.module(self.id);
        let range = match r {
            DesignRef::Net(_, n) => m.net(n).range.as_ref(),
            DesignRef::Port(_, p) => m.port(p).range.as_ref(),
            _ => None,
        };
        let bit = (bits.strip_prefix('[').and_then(|b| b.strip_suffix(']')))
            .and_then(|b| b.parse::<i32>().ok());
        match (range.and_then(|r| r.msb.zip(r.lsb)), bit) {
            (Some((a, b)), Some(bit)) => (a.min(b)..=a.max(b)).contains(&bit),
            _ => false,
        }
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
/// [`crate::phys::cross_probe`], and the RTL context of a Split view. Only the
/// names [`Phys::resolve`] was asked for are found.
pub(crate) struct Phys<'a> {
    pub(crate) phys: &'a PhysicalLayout,
    rtl: Option<(&'a Design, ModuleId, &'a CrossProbeMap)>,
    /// Outline margin and label height: a hundredth of the chip.
    pub(crate) unit: f64,
    /// Component and net ids by the plain names asked for, each the first in
    /// layout order.
    comps: Index<'a, Option<u32>>,
    nets: Index<'a, Option<u32>>,
    /// By the port names asked for.
    ports: HashMap<&'a str, PortNets, RandomState>,
    /// The RTL ports' directions, the first of equal names.
    dirs: HashMap<&'a str, PortDir, RandomState>,
    /// By pin, then component read plainly: every net, in layout order, with
    /// that `(component, pin)` connection.
    pins: HashMap<&'a str, Wired<'a>, RandomState>,
}

/// Components read plainly, each with its nets on one pin.
type Wired<'a> = Vec<(Cow<'a, str>, Vec<u32>)>;

/// A port name's nets, each the first in layout order: the net of that name,
/// the one wired to `( PIN port )`, the one cross-probing pairs with the RTL
/// port.
#[derive(Default)]
struct PortNets {
    exact: Option<u32>,
    pin: Option<u32>,
    paired: Option<u32>,
}

/// What a set of layout overlays looks up.
#[derive(Default)]
struct Ask<'a> {
    /// Report names, matched as [`Phys::find`] does.
    finds: Vec<&'a str>,
    /// SDC clock targets: their roots and the cells they clock.
    clocks: Vec<&'a SdcTarget>,
    /// SDC I/O delay targets: their port nets.
    ports: Vec<&'a SdcTarget>,
    /// Component names.
    comps: Vec<&'a str>,
}

/// Each listed net's outlines, by net id; none for a net without any.
pub(crate) type WireMap = HashMap<u32, Mark, RandomState>;

/// `name`, then `name` without each trailing numeric bus bit in turn.
fn bus_prefixes(name: &str, bus: (char, char)) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(name), move |n| strip_bus_bit(n, bus))
}

/// The port names an SDC `Port` or `Bare` target `s` can match.
fn port_names(s: &str) -> impl Iterator<Item = &str> {
    let base = s.split_once('[').map(|(b, _)| b);
    let inst = s.rsplit_once('/').map(|(i, _)| i);
    [Some(s), base, inst].into_iter().flatten()
}

impl<'a> Phys<'a> {
    /// Resolves the names `ask` lists in one pass over the nets, then, with
    /// the clock nets known, one pass over the components.
    fn resolve(
        phys: &'a PhysicalLayout,
        rtl: Option<(&'a Design, ModuleId, &'a CrossProbeMap)>,
        ask: &Ask<'a>,
    ) -> Self {
        let span = phys.bounds.width().max(phys.bounds.height());
        let unit = if span > 0.0 { span / 100.0 } else { 1.0 };
        let mut ph = Self {
            phys,
            rtl,
            unit,
            comps: Index::default(),
            nets: Index::default(),
            ports: HashMap::default(),
            dirs: HashMap::default(),
            pins: HashMap::default(),
        };
        if let Some((design, m, _)) = rtl {
            for p in &design.module(m).ports {
                ph.dirs.entry(p.name.as_str()).or_insert(p.dir);
            }
        }
        for &name in &ask.finds {
            ph.ask_find(name);
            ph.ask_row(name);
        }
        for &t in ask.clocks.iter().chain(&ask.ports) {
            ph.ask_target(t);
        }
        for &name in &ask.comps {
            ph.ask_comp(name);
        }
        ph.scan_nets();
        if rtl.is_some_and(|(d, _, _)| d.cell_lib.is_some()) {
            // `clocked` reads the components on each clock net.
            let roots: Vec<_> = ask.clocks.iter().flat_map(|t| ph.roots(t)).collect();
            for r in roots {
                let PhysRef::Net(id) = r else { continue };
                for (c, _) in phys.net(id).into_iter().flat_map(|n| &n.pins) {
                    ph.ask_comp(c);
                }
            }
        }
        ph.scan_comps();
        ph
    }

    /// A layout resolving report rows alone, with no scene or RTL.
    pub(crate) fn for_rows(phys: &'a PhysicalLayout, finds: Vec<&'a str>) -> Self {
        let ask = Ask {
            finds,
            ..Ask::default()
        };
        Self::resolve(phys, None, &ask)
    }

    fn ask_comp(&mut self, name: &'a str) {
        self.comps.entry(plain(name)).or_default();
    }

    fn ask_net(&mut self, name: &'a str) {
        let bus = self.phys.bus_bit_chars;
        match plain(name) {
            Cow::Borrowed(s) => {
                for n in bus_prefixes(s, bus) {
                    self.nets.entry(Cow::Borrowed(n)).or_default();
                }
            }
            Cow::Owned(s) => {
                for n in bus_prefixes(&s, bus) {
                    self.nets.entry(Cow::Owned(n.to_owned())).or_default();
                }
            }
        }
    }

    fn ask_find(&mut self, name: &'a str) {
        let d = self.phys.divider_char;
        self.ask_comp(name);
        self.ask_net(name);
        for cut in [cuts(name, d).next(), cuts(name, d).last()]
            .into_iter()
            .flatten()
        {
            self.ask_comp(&name[..cut]);
        }
    }

    /// A report row's DEF pin binding or its `(component, pin)`: for timing alone.
    fn ask_row(&mut self, name: &'a str) {
        let d = self.phys.divider_char;
        match cuts(name, d).last() {
            Some(cut) => self.ask_pin(&name[..cut], &name[cut + d.len_utf8()..]),
            None => {
                for n in bus_prefixes(name, self.phys.bus_bit_chars) {
                    self.ports.entry(n).or_default();
                }
            }
        }
    }

    fn ask_pin(&mut self, comp: &'a str, pin: &'a str) {
        let comp = plain(comp);
        let on = self.pins.entry(pin).or_default();
        if !on.iter().any(|(c, _)| *c == comp) {
            on.push((comp, Vec::new()));
        }
    }

    fn ask_target(&mut self, t: &'a SdcTarget) {
        match t {
            SdcTarget::Pin(s) => {
                self.ask_find(s);
                if let Some((comp, pin)) = s.rsplit_once(self.phys.divider_char) {
                    self.ask_pin(comp, pin);
                }
            }
            SdcTarget::Net(s) => self.ask_net(s),
            SdcTarget::Cell(s) => self.ask_comp(s),
            SdcTarget::Port(s) | SdcTarget::Bare(s) => {
                for n in port_names(s) {
                    self.ports.entry(n).or_default();
                }
            }
            SdcTarget::AllInputs | SdcTarget::AllOutputs => {
                for (&n, &dir) in &self.dirs {
                    if t.matches_port(n, Some(dir)) {
                        self.ports.entry(n).or_default();
                    }
                }
            }
            SdcTarget::Clock(_) => {}
        }
    }

    /// Finds the asked net names and, when ports or pins are asked, their
    /// nets, in one pass over the nets.
    fn scan_nets(&mut self) {
        let (phys, ports) = (self.phys, !self.ports.is_empty());
        let wired = ports || !self.pins.is_empty();
        if self.nets.is_empty() && !wired {
            return;
        }
        let paired = self.rtl.filter(|_| ports);
        let mut buf = String::new();
        for n in &phys.nets {
            if let Some(slot) = self.nets.get_mut(plain_into(&n.net_name, &mut buf)) {
                first_of(slot, n.id);
            }
            if !wired {
                continue;
            }
            if let Some(port) = self.ports.get_mut(n.net_name.as_str()) {
                port.exact.get_or_insert(n.id);
            }
            if let Some((design, m, xprobe)) = paired
                && let Some(DesignRef::Port(pm, p)) =
                    xprobe.port_for(xprobe.resolve(PhysRef::Net(n.id)))
                && pm == m
                && let Some(port) = self.ports.get_mut(design.module(m).port(p).name.as_str())
            {
                port.paired.get_or_insert(n.id);
            }
            for (c, pin) in &n.pins {
                if c == "PIN"
                    && let Some(port) = self.ports.get_mut(pin.as_str())
                {
                    port.pin.get_or_insert(n.id);
                }
                if let Some(on) = self.pins.get_mut(pin.as_str()) {
                    let c = plain_into(c, &mut buf);
                    if let Some((_, ids)) = on.iter_mut().find(|(k, _)| k == c)
                        && ids.last() != Some(&n.id)
                    {
                        ids.push(n.id);
                    }
                }
            }
        }
    }

    /// Finds the asked component names in one pass over the components.
    fn scan_comps(&mut self) {
        if self.comps.is_empty() {
            return;
        }
        let mut buf = String::new();
        for c in self.phys.iter_components() {
            if let Some(slot) = self.comps.get_mut(plain_into(&c.inst_name, &mut buf)) {
                first_of(slot, c.id);
            }
        }
    }

    fn comp(&self, name: &str) -> Option<PhysRef> {
        self.cell_named(name).map(|c| c.0)
    }

    /// The net named `name`, or `name` without its trailing numeric bits; never
    /// another bit of the bus (`alu_result[31]` is not `alu_result[0]`).
    fn net(&self, name: &str) -> Option<PhysRef> {
        let full = plain(name);
        let mut names = bus_prefixes(&full, self.phys.bus_bit_chars);
        names.find_map(|n| self.net_named(n).map(|n| n.0))
    }

    /// A report row, as [`resolve_row`] reads it over components, nets and
    /// DEF pins; resolved only when [`Phys::resolve`] was asked for it.
    pub(crate) fn resolve_point<'r>(&self, row: RowRef<'r>) -> Found<'r, PhysRef> {
        if row.is_text() {
            return Found::none(ResolveDetail::NonDesignRow);
        }
        resolve_row(self, row.name, row)
    }

    /// As [`Sch::find`], over DEF components and nets.
    pub(crate) fn find(&self, name: &str) -> (Option<PhysRef>, Option<MatchKind>) {
        let f = self.resolve_point(RowRef::pin(name));
        (f.obj, f.detail.match_kind())
    }

    /// The nets DEF wires to `(comp, pin)` of an asked row.
    pub(crate) fn pin_nets(&self, comp: &str, pin: &str) -> &[u32] {
        let comp = plain(comp);
        let mut on = self.pins.get(pin).into_iter().flatten();
        on.find(|(c, _)| *c == comp).map_or(&[], |(_, ids)| ids)
    }

    /// In Split, an exact component the RTL shows as an instance of another
    /// name is `CrossProbedOwner`.
    fn split_detail(&self, f: &Found<'_, PhysRef>) -> ResolveDetail {
        let (Some((design, _, xprobe)), Some(r @ PhysRef::Component(id)), ResolveDetail::ExactPin) =
            (self.rtl, f.obj, f.detail)
        else {
            return f.detail;
        };
        let comp = self.phys.component(id);
        let other = |n: &str| comp.is_some_and(|c| plain(&c.inst_name) != plain(n));
        match xprobe.resolve(r) {
            DesignRef::Instance(m, i) if other(&design.module(m).instance(i).name) => {
                ResolveDetail::CrossProbedOwner
            }
            _ => f.detail,
        }
    }

    /// The key the active scene selects `r` by: its RTL match in Split, else itself.
    pub(crate) fn key(&self, r: PhysRef) -> DesignRef {
        match (self.rtl, r) {
            (Some((_, _, xprobe)), r) => xprobe.resolve(r),
            (None, PhysRef::Component(id)) => DesignRef::PhysicalCell(id),
            (None, PhysRef::Net(id)) => DesignRef::PhysicalNet(id),
        }
    }

    /// A component's outline or placement point, or a net's outlines borrowed
    /// from `wires`.
    pub(crate) fn mark<'w>(&self, r: PhysRef, wires: &'w WireMap) -> Option<Cow<'w, Mark>> {
        match r {
            PhysRef::Component(id) => {
                let c = self.phys.component(id)?;
                Some(Cow::Owned(if c.has_lef_size {
                    Mark::Area(c.bbox)
                } else {
                    Mark::Origin(chip_to_world(c.origin_um))
                }))
            }
            PhysRef::Net(id) => wires.get(&id).map(Cow::Borrowed),
        }
    }

    /// Unfilled outlines of the listed nets' wires and pins, in one pass over
    /// the top cell, whatever part of the chip the scene shows.
    fn wires(&self, refs: impl Iterator<Item = PhysRef>) -> WireMap {
        let net = |r: PhysRef| match r {
            PhysRef::Net(id) => Some(id),
            PhysRef::Component(_) => None,
        };
        let mut out: HashMap<u32, Vec<Primitive>, RandomState> =
            refs.filter_map(net).map(|id| (id, Vec::new())).collect();
        if out.is_empty() {
            return WireMap::default();
        }
        // Only the listed nets' shapes are unpacked.
        let wanted: HashSet<u32, RandomState> = out.keys().copied().collect();
        if let Some(top) = self.phys.cells.get(self.phys.top_cell) {
            top.for_each_net_shape(
                |id| wanted.contains(&id),
                |id, s| {
                    let Some(lines) = out.get_mut(&id) else {
                        return;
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
                        PhysGeom::Via(_) | PhysGeom::Label(_) | PhysGeom::Repeated(_) => return,
                    });
                },
            );
        }
        let drawn = out.into_iter().filter(|(_, w)| !w.is_empty());
        drawn.map(|(id, w)| (id, Mark::Wires(w))).collect()
    }

    /// What an SDC target names; a pin brings the nets wired to it.
    fn roots(&self, t: &SdcTarget) -> Vec<PhysRef> {
        match t {
            SdcTarget::Pin(s) => {
                let mut out: Vec<_> = self.find(s).0.into_iter().collect();
                if let Some((comp, pin)) = s.rsplit_once(self.phys.divider_char) {
                    let comp = plain(comp);
                    let on = self.pins.get(pin).into_iter().flatten();
                    let wired = on.filter(|(c, _)| *c == comp).flat_map(|(_, ids)| ids);
                    out.extend(wired.map(|&id| PhysRef::Net(id)));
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
    /// view and the DEF pins, never a net that only shares a port's name.
    /// `AllInputs`/`AllOutputs` need the RTL directions.
    fn port_nets(&self, t: &SdcTarget) -> Vec<PhysRef> {
        let mut names: Vec<&str> = match t {
            SdcTarget::Port(s) | SdcTarget::Bare(s) => port_names(s).collect(),
            _ => self.dirs.keys().copied().collect(),
        };
        let is_port = |n: &&str| {
            self.dirs.contains_key(n) || self.ports.get(n).is_some_and(|p| p.pin.is_some())
        };
        names.retain(is_port);
        names.sort_unstable();
        names.dedup();
        let dir = |name: &str| self.dirs.get(name).copied();
        let hit = names.into_iter().filter(|n| t.matches_port(n, dir(n)));
        hit.filter_map(|n| self.port_net(n)).collect()
    }

    /// The DEF net named `port`, else the one wired to `( PIN port )`, else
    /// in Split the net cross-probing pairs with that RTL port.
    fn port_net(&self, port: &str) -> Option<PhysRef> {
        let p = self.ports.get(port)?;
        Some(PhysRef::Net(p.exact.or(p.pin).or(p.paired)?))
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

/// Keeps the first id of a name; a second object of that plain name marks it shared.
fn first_of(slot: &mut (Option<u32>, bool), id: u32) {
    match slot.0 {
        None => slot.0 = Some(id),
        Some(first) => slot.1 |= first != id,
    }
}

impl Lookup for Phys<'_> {
    type R = PhysRef;

    fn divider(&self) -> char {
        self.phys.divider_char
    }

    fn bus(&self) -> (char, char) {
        self.phys.bus_bit_chars
    }

    fn cell_named(&self, name: &str) -> Option<(PhysRef, bool)> {
        let &(id, dup) = self.comps.get(&*plain(name))?;
        Some((PhysRef::Component(id?), dup))
    }

    fn net_named(&self, name: &str) -> Option<(PhysRef, bool)> {
        let &(id, dup) = self.nets.get(&*plain(name))?;
        Some((PhysRef::Net(id?), dup))
    }

    /// The net wired to `( PIN name )` in `NETS`; a net of the port's own
    /// name that is another net is a conflict, never the answer.
    fn port_named(&self, name: &str) -> Option<(PhysRef, ResolveDetail)> {
        let p = self.ports.get(name)?;
        let pin = p.pin?;
        let named = self
            .phys
            .net(pin)
            .is_some_and(|n| plain(&n.net_name) == name);
        let detail = match p.exact {
            Some(exact) if exact != pin => ResolveDetail::DefPinAliasConflict,
            _ if named => ResolveDetail::ExactPort,
            _ => ResolveDetail::DefPinAlias,
        };
        Some((PhysRef::Net(pin), detail))
    }

    /// DEF lists the pins it wires; a pin it leaves out may still exist.
    fn has_pin(&self, cell: PhysRef, pin: &str) -> Option<bool> {
        let PhysRef::Component(id) = cell else {
            return None;
        };
        let comp = self.phys.component(id)?;
        (!self.pin_nets(&comp.inst_name, pin).is_empty()).then_some(true)
    }

    fn holds(&self, _: PhysRef, _: &str) -> bool {
        false
    }
}
