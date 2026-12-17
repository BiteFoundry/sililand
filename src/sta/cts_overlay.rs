//! Dual-domain overlay of a [`CtsReport`] cohort on [`LayerId::CLOCK_SKEW`]:
//! sink latency dots and range labels, plus tree arcs between resolved pins.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use foldhash::fast::RandomState;

use crate::ir::{Design, DesignRef, HierarchyPath, ModuleId};
use crate::phys::{CrossProbeMap, PhysicalLayout};
use crate::scene::{Anchor, Layer, LayerId, MarkerKind, Point, Primitive, Rgba, Scene, SceneItem};

use super::cts::{ClockDomainSkew, ClockSink, CtsReport};
use super::overlay::{
    Mark, MatchKind, Phys, ResolvedPoint, Sch, Sta, WireMap, layout_sta, sch_marks,
};
use super::timing::{EdgeDir, PathType};

/// Early, middle and late ends of the latency ramp.
const EARLY: Rgba = Rgba::rgb(40, 170, 255);
const MID: Rgba = Rgba::rgb(220, 255, 220);
const LATE: Rgba = Rgba::rgb(255, 80, 40);
/// Tree arcs that end on a buffer rather than a sink.
const TREE: Rgba = Rgba::rgb(150, 160, 180);

/// Draws the clock latency of the cohort [`CtsReport::domain_for`] picks onto a
/// schematic `Scene`. Returns each sink of that cohort as it resolved, its
/// index in `stage_index`.
pub fn apply_cts_to_schematic(
    scene: &mut Scene,
    design: &Design,
    module_id: ModuleId,
    path: &HierarchyPath,
    cts: Option<&CtsReport>,
    active_path: usize,
    visible: bool,
) -> Vec<ResolvedPoint> {
    strip(scene);
    apply_cts_to_schematic_clean(scene, design, module_id, path, cts, active_path, visible)
}

/// [`apply_cts_to_schematic`] on a `scene` already without a CTS layer.
pub(crate) fn apply_cts_to_schematic_clean(
    scene: &mut Scene,
    design: &Design,
    module_id: ModuleId,
    path: &HierarchyPath,
    cts: Option<&CtsReport>,
    active_path: usize,
    visible: bool,
) -> Vec<ResolvedPoint> {
    let Some(cts) = cts else { return Vec::new() };
    let sch = Sch::new(design, module_id, &path.0);
    let corner = Point::new(scene.bounds.min_x, scene.bounds.max_y + 2.0);
    let refs: Vec<_> = (pins(cts, active_path).into_iter())
        .map(|name| (name, sch.find(name)))
        .collect();
    let marks = sch_marks(scene, refs.iter().filter_map(|(_, (r, _))| *r));
    let table = (refs.into_iter())
        .map(|(name, (r, kind))| (name, (r, kind, r.and_then(|r| marks.get(&r).cloned()))))
        .collect();
    let (prims, resolved) = draw(cts, active_path, &table, 1.0, corner);
    push(scene, 915, visible, prims);
    resolved
}

/// Draws the clock latency of the cohort [`CtsReport::domain_for`] picks onto a
/// physical layout `Scene`, keyed by components or, in Split, their RTL matches.
pub fn apply_cts_to_layout(
    scene: &mut Scene,
    phys: &PhysicalLayout,
    rtl_ctx: Option<(&Design, ModuleId, &CrossProbeMap)>,
    cts: Option<&CtsReport>,
    active_path: usize,
    visible: bool,
) -> Vec<ResolvedPoint> {
    strip(scene);
    apply_cts_to_layout_clean(scene, phys, rtl_ctx, cts, active_path, visible)
}

/// [`apply_cts_to_layout`] on a `scene` already without a CTS layer.
pub(crate) fn apply_cts_to_layout_clean(
    scene: &mut Scene,
    phys: &PhysicalLayout,
    rtl_ctx: Option<(&Design, ModuleId, &CrossProbeMap)>,
    cts: Option<&CtsReport>,
    active_path: usize,
    visible: bool,
) -> Vec<ResolvedPoint> {
    let sta = Sta {
        cts,
        active_path,
        visible: [false, false, visible],
        ..Sta::default()
    };
    layout_sta(scene, phys, rtl_ctx, sta).1
}

/// The CTS layer of [`apply_cts_to_layout_clean`], its `sinks` (as [`pins`]
/// lists them) resolved in `ph`. A sink that resolves to a net marks nothing.
pub(super) fn layout(
    scene: &mut Scene,
    ph: &Phys<'_>,
    cts: &CtsReport,
    active_path: usize,
    sinks: HashSet<&str, RandomState>,
    visible: bool,
) -> Vec<ResolvedPoint> {
    let no_wires = WireMap::default();
    let table = (sinks.into_iter())
        .map(|name| {
            let (r, kind) = ph.find(name);
            let mark = r.and_then(|r| ph.mark(r, &no_wires)).map(Cow::into_owned);
            (name, (r.map(|r| ph.key(r)), kind, mark))
        })
        .collect();
    let bounds = ph.phys.bounds;
    let corner = Point::new(bounds.min_x, bounds.max_y + 2.0 * ph.unit);
    let (prims, resolved) = draw(cts, active_path, &table, ph.unit, corner);
    let z = scene.max_base_z().saturating_add(25);
    push(scene, z, visible, prims);
    resolved
}

fn strip(scene: &mut Scene) {
    scene.items.retain(|i| i.layer != LayerId::CLOCK_SKEW);
    scene.layers.retain(|l| l.id != LayerId::CLOCK_SKEW);
}

fn push(scene: &mut Scene, z_order: i32, visible: bool, prims: Vec<Primitive>) {
    scene.layers.push(Layer {
        z_order,
        ..Layer::clock_skew(visible)
    });
    let items = prims.into_iter().map(|primitive| SceneItem {
        layer: LayerId::CLOCK_SKEW,
        design_ref: None,
        primitive,
    });
    scene.items.extend(items);
}

type Found = (Option<DesignRef>, Option<MatchKind>, Option<Mark>);
/// How each sink and tree pin of the drawn cohort resolves.
type Table<'c> = HashMap<&'c str, Found, RandomState>;

/// Every sink and tree pin name of the cohort `draw` shows, once.
pub(super) fn pins(cts: &CtsReport, active: usize) -> HashSet<&str, RandomState> {
    let dom = cts.domain_for(active).into_iter();
    dom.flat_map(|d| {
        let ends = d
            .edges
            .iter()
            .flat_map(|e| [e.from.as_str(), e.to.as_str()]);
        d.sinks.iter().map(|s| s.pin.as_str()).chain(ends)
    })
    .collect()
}

/// Summary lines, one dot and label per object the sinks land on (sinks
/// projected onto one block share a range label), and tree arcs between
/// objects that both resolve, never across an unresolved pin.
fn draw(
    cts: &CtsReport,
    active: usize,
    table: &Table<'_>,
    unit: f64,
    corner: Point,
) -> (Vec<Primitive>, Vec<ResolvedPoint>) {
    let Some(dom) = cts.domain_for(active) else {
        return Default::default();
    };
    let none: Found = (None, None, None);
    let find = |name: &str| table.get(name).unwrap_or(&none);
    let mut lines = vec![domain_text(dom)];
    if let Some(s) = cts.path_skews.get(active).and_then(Option::as_ref) {
        let mut text = format!(
            "path skew {:+.2}ns = capture {:.2} - launch {:.2}",
            s.signed_skew_ns, s.capture_latency_ns, s.launch_latency_ns
        );
        if let Some(h) = s.hint {
            let _ = write!(text, " ({h})");
        }
        lines.push(text);
    }
    let mut out: Vec<_> = (lines.into_iter().enumerate())
        .map(|(k, text)| label(Point::new(corner.x, corner.y + k as f64 * unit), text, MID))
        .collect();

    let found: Vec<&Found> = dom.sinks.iter().map(|s| find(&s.pin)).collect();
    let mut groups: Vec<(DesignRef, Mark, Vec<&ClockSink>)> = Vec::new();
    let mut group_of = HashMap::<DesignRef, usize, RandomState>::default();
    for (s, (key, _, mark)) in dom.sinks.iter().zip(&found) {
        let (Some(key), Some(mark)) = (*key, mark) else {
            continue;
        };
        match group_of.get(&key) {
            Some(&i) => {
                let g = &mut groups[i];
                g.1 = std::mem::replace(&mut g.1, Mark::Wires(Vec::new())).merge(mark);
                g.2.push(s);
            }
            None => {
                group_of.insert(key, groups.len());
                groups.push((key, mark.clone(), vec![s]));
            }
        }
    }
    let (lo, hi) = dom.span();
    let measured = dom.observed_skew_ns.is_some();
    let holds = |ns: f64, pick: fn(&ClockSink) -> f64| {
        let at = groups
            .iter()
            .position(|g| g.2.iter().any(|s| pick(s) == ns));
        at.filter(|_| measured)
    };
    let (min_at, max_at) = (
        holds(lo, |s| s.min_latency_ns),
        holds(hi, |s| s.max_latency_ns),
    );
    let mut placed = HashMap::<DesignRef, (Point, Rgba), RandomState>::default();
    for (i, (key, mark, sinks)) in groups.iter().enumerate() {
        let Some(at) = mark.anchor() else { continue };
        let (g_lo, g_hi) = sinks.iter().fold((hi, lo), |(a, b), s| {
            (a.min(s.min_latency_ns), b.max(s.max_latency_ns))
        });
        let t = if hi > lo {
            ((g_lo + g_hi) / 2.0 - lo) / (hi - lo)
        } else {
            0.5
        };
        let ink = ramp(t);
        placed.entry(*key).or_insert((at, ink));
        out.push(Primitive::Marker {
            pos: at,
            kind: MarkerKind::Junction,
            color: ink,
        });
        let mut text = match (Some(i) == min_at, Some(i) == max_at) {
            (true, true) => "MIN/MAX ".to_string(),
            (true, false) => "MIN ".to_string(),
            (false, true) => "MAX ".to_string(),
            (false, false) => String::new(),
        };
        if sinks.len() > 1 {
            let _ = write!(text, "{} sinks ", sinks.len());
        }
        let _ = if g_lo == g_hi {
            write!(text, "{g_lo:.2}ns")
        } else {
            write!(text, "{g_lo:.2}-{g_hi:.2}ns")
        };
        out.push(label(Point::new(at.x + unit, at.y - unit), text, ink));
    }

    let point = |name: &str| {
        let (key, _, mark) = find(name);
        let key = (*key)?;
        let own = placed.get(&key);
        let at = own.map(|p| p.0).or_else(|| mark.as_ref()?.anchor())?;
        Some((key, at, own.map_or(TREE, |p| p.1)))
    };
    let mut drawn = HashSet::<_, RandomState>::default();
    for e in &dom.edges {
        let (Some((ka, a, _)), Some((kb, b, ink))) = (point(&e.from), point(&e.to)) else {
            continue;
        };
        if ka == kb || a == b || !drawn.insert((ka, kb)) {
            continue;
        }
        out.push(Primitive::Polyline {
            points: vec![a, b],
            is_bus: false,
            stroke: ink,
        });
    }

    let resolved = (dom.sinks.iter().zip(found).enumerate())
        .map(|(i, (s, (key, kind, mark)))| ResolvedPoint {
            stage_index: i,
            raw_point: s.pin.clone(),
            design_ref: *key,
            match_kind: *kind,
            detail: super::overlay::ResolveDetail::of_kind(*kind),
            undrawn: key.is_some() && mark.is_none(),
        })
        .collect();
    (out, resolved)
}

fn domain_text(d: &ClockDomainSkew) -> String {
    let kind = match d.path_type {
        PathType::Max => "max",
        PathType::Min => "min",
    };
    let edge = match d.edge {
        EdgeDir::Rise => "rise",
        EdgeDir::Fall => "fall",
    };
    let mut s = format!("CTS {} {kind} {edge}: ", d.clock);
    let (lo, hi) = d.span();
    let _ = match d.observed_skew_ns {
        _ if d.is_ideal => write!(
            s,
            "ideal clock, no sink latency (PrimeTime report_timing -path_type full_clock_expanded / OpenSTA report_checks -format full_clock_expanded)"
        ),
        Some(k) => write!(
            s,
            "{} sinks {lo:.2}-{hi:.2}ns, skew {k:.2}ns observed",
            d.sinks.len()
        ),
        None => write!(s, "{} sink(s), no skew range", d.sinks.len()),
    };
    s
}

/// Cyan-blue (early) through green-white to orange-red (late), `t` in 0..=1.
fn ramp(t: f64) -> Rgba {
    let (a, b, u) = if t < 0.5 {
        (EARLY, MID, t * 2.0)
    } else {
        (MID, LATE, t * 2.0 - 1.0)
    };
    let mix = |x: u8, y: u8| (f64::from(x) + (f64::from(y) - f64::from(x)) * u).round() as u8;
    Rgba::rgb(mix(a.r, b.r), mix(a.g, b.g), mix(a.b, b.b))
}

fn label(pos: Point, text: String, color: Rgba) -> Primitive {
    Primitive::Label {
        pos,
        text: text.into(),
        anchor: Anchor::Left,
        color,
    }
}
