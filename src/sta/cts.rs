//! Clock tree latency and skew read from the clock rows of a timing report,
//! and their dual-domain overlay on [`LayerId::CLOCK_SKEW`].
//!
//! Each side of a path pairs its clock pin with its own `clock <name> (rise|fall
//! edge)` row: latency is the pin's cumulative time minus that edge's time, so a
//! fall edge, a multicycle edge or a generated clock is measured from its own
//! edge and the source latency is counted once. Clock reconvergence pessimism
//! and uncertainty already summed before the pin are taken back out; anything
//! after the pin never reached it. `clock network delay (ideal)` marks an
//! explicitly ideal side; only expanded reports
//! (`-path_type full_clock_expanded`) name the buffers between root and pin.

use std::collections::HashMap;
use std::fmt::Write;

use smol_str::SmolStr;

use crate::ir::{Design, DesignRef, HierarchyPath, ModuleId};
use crate::phys::{CrossProbeMap, PhysicalLayout};
use crate::scene::{Anchor, Layer, LayerId, MarkerKind, Point, Primitive, Rgba, Scene, SceneItem};

use super::overlay::{Mark, MatchKind, Phys, ResolvedPoint, Sch, sch_mark};
use super::timing::{EdgeDir, PathType, TimingPath, TimingPoint};

/// Early, middle and late ends of the latency ramp.
const EARLY: Rgba = Rgba::rgb(40, 170, 255);
const MID: Rgba = Rgba::rgb(220, 255, 220);
const LATE: Rgba = Rgba::rgb(255, 80, 40);
/// Tree arcs that end on a buffer rather than a sink.
const TREE: Rgba = Rgba::rgb(150, 160, 180);

/// One clock-tree arc between consecutive expanded pins.
#[derive(Debug, Clone, PartialEq)]
pub struct ClockEdge {
    pub from: SmolStr,
    pub to: SmolStr,
    pub delay_ns: f64,
}

/// A clock pin and the range of latencies the report shows at it.
#[derive(Debug, Clone, PartialEq)]
pub struct ClockSink {
    pub pin: SmolStr,
    pub min_latency_ns: f64,
    pub max_latency_ns: f64,
    /// Clock source latency included in both; subtract it for the network delay alone.
    pub source_ns: f64,
}

/// One comparison cohort: the sinks of one clock, path type and edge.
#[derive(Debug, Clone, PartialEq)]
pub struct ClockDomainSkew {
    pub clock: SmolStr,
    pub path_type: PathType,
    pub edge: EdgeDir,
    pub sinks: Vec<ClockSink>,
    pub edges: Vec<ClockEdge>,
    /// Latest minus earliest sink latency, once two distinct sinks are seen.
    pub observed_skew_ns: Option<f64>,
    /// Every side in the cohort is `clock network delay (ideal)`.
    pub is_ideal: bool,
}

impl ClockDomainSkew {
    /// Earliest and latest latency over every sink.
    pub fn span(&self) -> (f64, f64) {
        let ends = (f64::INFINITY, f64::NEG_INFINITY);
        self.sinks.iter().fold(ends, |(lo, hi), s| {
            (lo.min(s.min_latency_ns), hi.max(s.max_latency_ns))
        })
    }
}

/// Launch and capture latency of one path whose two clock pins share a clock.
#[derive(Debug, Clone, PartialEq)]
pub struct PathSkew {
    pub clock: SmolStr,
    pub path_type: PathType,
    pub launch_pin: SmolStr,
    pub launch_edge: EdgeDir,
    pub launch_latency_ns: f64,
    pub capture_pin: SmolStr,
    pub capture_edge: EdgeDir,
    pub capture_latency_ns: f64,
    /// `capture − launch`: positive adds setup margin and takes hold margin.
    pub signed_skew_ns: f64,
    /// What the sign does to setup and hold; none at zero or on recovery/removal.
    pub hint: Option<&'static str>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CtsReport {
    /// One slot per `TimingReport::paths` entry; `None` where the path has no
    /// launch and capture sink of one clock.
    pub path_skews: Vec<Option<PathSkew>>,
    pub domains: Vec<ClockDomainSkew>,
}

/// What one side of a path shows of its clock.
enum Side {
    ExplicitIdeal,
    ValidSink(Sample),
    Insufficient,
}

struct Sample {
    pin: SmolStr,
    latency: f64,
    source: f64,
    tree: Vec<ClockEdge>,
}

/// A side's clock and cohort edge (the pin's own transition, else the clock row's).
type Clocked = (SmolStr, EdgeDir, Side);

impl CtsReport {
    /// Adds the slot of accepted `path`, whose capture clock rows are `capture`.
    pub(crate) fn record(&mut self, path: &TimingPath, capture: &[TimingPoint]) {
        let pin_of = |p: &TimingPoint, owner: &str| {
            let rest = p.point.strip_prefix(owner);
            rest.is_some_and(|r| r.starts_with('/'))
        };
        // The launch clock pin opens the data points (`Draft::finish` splits there).
        let ck = (path.data_points.first()).filter(|p| pin_of(p, &path.startpoint));
        let launch = side(&path.launch_clock_points, ck);
        let at = capture.iter().position(|p| pin_of(p, &path.endpoint));
        let at = at.unwrap_or(capture.len());
        let capture = side(&capture[..at], capture.get(at));
        let skew = match (&launch, &capture) {
            (Some((lc, le, Side::ValidSink(l))), Some((cc, ce, Side::ValidSink(c))))
                if lc == cc =>
            {
                let signed = tidy(c.latency - l.latency);
                let hint = match signed {
                    _ if matches!(path.check_kind.as_str(), "recovery" | "removal") => None,
                    s if s > 0.0 => Some("helps setup, hurts hold"),
                    s if s < 0.0 => Some("hurts setup, helps hold"),
                    _ => None,
                };
                Some(PathSkew {
                    clock: lc.clone(),
                    path_type: path.path_type,
                    launch_pin: l.pin.clone(),
                    launch_edge: *le,
                    launch_latency_ns: l.latency,
                    capture_pin: c.pin.clone(),
                    capture_edge: *ce,
                    capture_latency_ns: c.latency,
                    signed_skew_ns: signed,
                    hint,
                })
            }
            _ => None,
        };
        for s in [launch, capture].into_iter().flatten() {
            self.add(path.path_type, s);
        }
        self.path_skews.push(skew);
    }

    fn add(&mut self, path_type: PathType, (clock, edge, side): Clocked) {
        let same =
            |d: &ClockDomainSkew| d.clock == clock && d.path_type == path_type && d.edge == edge;
        let i = match self.domains.iter().position(same) {
            Some(i) => i,
            None => {
                self.domains.push(ClockDomainSkew {
                    clock,
                    path_type,
                    edge,
                    sinks: Vec::new(),
                    edges: Vec::new(),
                    observed_skew_ns: None,
                    is_ideal: true,
                });
                self.domains.len() - 1
            }
        };
        let d = &mut self.domains[i];
        d.is_ideal &= matches!(side, Side::ExplicitIdeal);
        let Side::ValidSink(s) = side else { return };
        match d.sinks.iter_mut().find(|k| k.pin == s.pin) {
            Some(k) => {
                k.min_latency_ns = k.min_latency_ns.min(s.latency);
                k.max_latency_ns = k.max_latency_ns.max(s.latency);
            }
            None => d.sinks.push(ClockSink {
                pin: s.pin,
                min_latency_ns: s.latency,
                max_latency_ns: s.latency,
                source_ns: s.source,
            }),
        }
        for e in s.tree {
            if !d.edges.iter().any(|x| x.from == e.from && x.to == e.to) {
                d.edges.push(e);
            }
        }
        let (lo, hi) = d.span();
        d.observed_skew_ns = (d.sinks.len() >= 2).then(|| tidy(hi - lo));
    }

    /// The cohort the overlay shows for `paths[active]`: its capture sink's, else
    /// the first with sinks, else the first.
    pub fn domain_for(&self, active: usize) -> Option<&ClockDomainSkew> {
        let skew = self.path_skews.get(active).and_then(Option::as_ref);
        let own = skew.and_then(|s| {
            self.domains.iter().find(|d| {
                d.clock == s.clock && d.path_type == s.path_type && d.edge == s.capture_edge
            })
        });
        own.or_else(|| self.domains.iter().find(|d| !d.sinks.is_empty()))
            .or(self.domains.first())
    }
}

/// One side: `rows` from its clock edge row up to its clock pin `pin`; `None`
/// without a clock edge row.
fn side(rows: &[TimingPoint], pin: Option<&TimingPoint>) -> Option<Clocked> {
    let start = rows.iter().position(|r| clock_row(&r.point).is_some())?;
    let (name, row_edge) = clock_row(&rows[start].point)?;
    let edge_time = rows[start].path_ns?;
    let (mut ideal, mut adjust, mut source, mut pins) = (false, 0.0, 0.0, Vec::new());
    for r in &rows[start + 1..] {
        let d = r.incr_ns.unwrap_or(0.0);
        match r.point.as_str() {
            "clock network delay (ideal)" => ideal = true,
            "clock source latency" => source += d,
            "clock reconvergence pessimism" | "clock uncertainty" => adjust += d,
            p if !p.contains(' ') && !r.is_net && r.path_ns.is_some() => pins.push(r),
            _ => {}
        }
    }
    let at = |r: &TimingPoint| r.path_ns.unwrap_or(0.0);
    let side = match pin.filter(|p| p.path_ns.is_some()) {
        _ if ideal => Side::ExplicitIdeal,
        Some(p) => {
            pins.push(p);
            let tree = pins.windows(2).map(|w| ClockEdge {
                from: w[0].point.clone(),
                to: w[1].point.clone(),
                delay_ns: tidy(w[1].incr_ns.unwrap_or(at(w[1]) - at(w[0]))),
            });
            Side::ValidSink(Sample {
                pin: p.point.clone(),
                latency: tidy(at(p) - edge_time - adjust),
                source: tidy(source),
                tree: tree.collect(),
            })
        }
        None => Side::Insufficient,
    };
    let edge = match (&side, pin.and_then(|p| p.edge)) {
        (Side::ValidSink(_), Some(e)) => e,
        _ => row_edge,
    };
    Some((name.into(), edge, side))
}

/// `clock <name> (rise edge)` or `(fall edge)`.
fn clock_row(text: &str) -> Option<(&str, EdgeDir)> {
    let (name, edge) = text.strip_prefix("clock ")?.rsplit_once(" (")?;
    match edge {
        "rise edge)" => Some((name, EdgeDir::Rise)),
        "fall edge)" => Some((name, EdgeDir::Fall)),
        _ => None,
    }
}

/// Drops the float noise of report sums (`2.06 − 2.00`) below a femtosecond.
fn tidy(ns: f64) -> f64 {
    (ns * 1e6).round() / 1e6
}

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
    let Some(cts) = cts else { return Vec::new() };
    let sch = Sch::new(design, module_id, &path.0);
    let corner = Point::new(scene.bounds.min_x, scene.bounds.max_y + 2.0);
    let find = |name: &str| {
        let (r, kind) = sch.find(name);
        (r, kind, r.and_then(|r| sch_mark(scene, r)))
    };
    let (prims, resolved) = draw(cts, active_path, find, 1.0, corner);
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
    let Some(cts) = cts else { return Vec::new() };
    let ph = Phys::new(phys, rtl_ctx);
    let no_wires = HashMap::new();
    let find = |name: &str| {
        let (r, kind) = ph.find(name);
        (
            r.map(|r| ph.key(r)),
            kind,
            r.and_then(|r| ph.mark(r, &no_wires)),
        )
    };
    let corner = Point::new(phys.bounds.min_x, phys.bounds.max_y + 2.0 * ph.unit);
    let (prims, resolved) = draw(cts, active_path, find, ph.unit, corner);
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

/// Summary lines, one dot and label per object the sinks land on (sinks
/// projected onto one block share a range label), and tree arcs between
/// objects that both resolve, never across an unresolved pin.
fn draw(
    cts: &CtsReport,
    active: usize,
    find: impl Fn(&str) -> Found,
    unit: f64,
    corner: Point,
) -> (Vec<Primitive>, Vec<ResolvedPoint>) {
    let Some(dom) = cts.domain_for(active) else {
        return Default::default();
    };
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

    let found: Vec<Found> = dom.sinks.iter().map(|s| find(&s.pin)).collect();
    let mut groups: Vec<(DesignRef, Mark, Vec<&ClockSink>)> = Vec::new();
    for (s, (key, _, mark)) in dom.sinks.iter().zip(&found) {
        let (Some(key), Some(mark)) = (*key, mark) else {
            continue;
        };
        match groups.iter_mut().find(|g| g.0 == key) {
            Some(g) => {
                g.1 = g.1.clone().merge(mark);
                g.2.push(s);
            }
            None => groups.push((key, mark.clone(), vec![s])),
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
    let mut placed: Vec<(DesignRef, Point, Rgba)> = Vec::new();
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
        placed.push((*key, at, ink));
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
        let key = key?;
        let own = placed.iter().find(|p| p.0 == key);
        let at = own.map(|p| p.1).or_else(|| mark?.anchor())?;
        Some((key, at, own.map_or(TREE, |p| p.2)))
    };
    let mut drawn = Vec::new();
    for e in &dom.edges {
        let (Some((ka, a, _)), Some((kb, b, ink))) = (point(&e.from), point(&e.to)) else {
            continue;
        };
        if ka == kb || a == b || drawn.contains(&(ka, kb)) {
            continue;
        }
        drawn.push((ka, kb));
        out.push(Primitive::Polyline {
            points: vec![a, b],
            is_bus: false,
            stroke: ink,
        });
    }

    let resolved = (dom.sinks.iter().zip(found).enumerate())
        .map(|(i, (s, (key, kind, _)))| ResolvedPoint {
            stage_index: i,
            raw_point: s.pin.clone(),
            design_ref: key,
            match_kind: kind,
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
            "ideal clock, no sink latency (report_timing -path_type full_clock_expanded)"
        ),
        Some(k) => write!(
            s,
            "{} sinks {lo:.2}-{hi:.2}ns, skew {k:.2}ns",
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
