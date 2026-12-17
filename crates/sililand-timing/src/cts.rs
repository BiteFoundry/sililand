//! Clock tree latency and skew read from the clock rows of a timing report.
//!
//! Each side of a path pairs its clock pin with its own `clock <name> (rise|fall
//! edge)` row: latency is the pin's cumulative time minus that edge's time, so a
//! fall edge, a multicycle edge or a generated clock is measured from its own
//! edge and the source latency is counted once. Clock reconvergence pessimism
//! and uncertainty already summed before the pin are taken back out; anything
//! after the pin never reached it. `clock network delay (ideal)` marks an
//! explicitly ideal side; only expanded reports
//! (`-path_type full_clock_expanded`) name the buffers between root and pin.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use foldhash::fast::RandomState;
use smol_str::SmolStr;

use super::timing::{EdgeDir, PathType, TimingPath, TimingPoint};

/// One clock-tree arc between consecutive expanded pins.
#[derive(Debug, Clone)]
pub struct ClockEdge {
    pub from: SmolStr,
    pub to: SmolStr,
    pub delay_ns: f64,
    /// 1-based report line of the `to` row; 0 when unknown.
    pub line: u32,
}

eq_ignoring!(ClockEdge { from, to, delay_ns } ignoring { line });

/// A clock pin and the range of latencies the report shows at it.
#[derive(Debug, Clone)]
pub struct ClockSink {
    pub pin: SmolStr,
    pub min_latency_ns: f64,
    pub max_latency_ns: f64,
    /// Clock source latency included in both; subtract it for the network delay alone.
    pub source_ns: f64,
    /// 1-based report lines of the pin rows showing the min and max latency.
    pub min_line: u32,
    pub max_line: u32,
}

eq_ignoring!(ClockSink { pin, min_latency_ns, max_latency_ns, source_ns } ignoring { min_line, max_line });

/// One comparison cohort: the sinks of one clock, path type and edge.
#[derive(Debug, Clone)]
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
    /// 1-based report line of the clock edge row that opened the cohort.
    pub line: u32,
}

eq_ignoring!(ClockDomainSkew {
    clock, path_type, edge, sinks, edges, observed_skew_ns, is_ideal
} ignoring { line });

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<ClockDomainSkew>() == 96);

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
#[derive(Debug, Clone)]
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
    /// 1-based report lines of the launch and capture clock pin rows.
    pub launch_line: u32,
    pub capture_line: u32,
}

eq_ignoring!(PathSkew {
    clock, path_type, launch_pin, launch_edge, launch_latency_ns, capture_pin, capture_edge,
    capture_latency_ns, signed_skew_ns, hint
} ignoring { launch_line, capture_line });

#[derive(Debug, Clone, Default)]
pub struct CtsReport {
    /// One slot per `TimingReport::paths` entry; `None` where the path has no
    /// launch and capture sink of one clock.
    pub path_skews: Vec<Option<PathSkew>>,
    pub domains: Vec<ClockDomainSkew>,
    /// `TimingReport::source_path` of the report read.
    pub source_path: Option<Arc<Path>>,
}

eq_ignoring!(CtsReport { path_skews, domains } ignoring { source_path });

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
    /// The pin row's line.
    line: u32,
}

/// A side's clock, cohort edge (the pin's own transition, else the clock
/// row's) and the clock row's line.
type Clocked = (SmolStr, EdgeDir, Side, u32);

/// A [`CtsReport`] being read, with each cohort's sinks, arcs and latency
/// range indexed until `finish`.
#[derive(Default)]
pub(crate) struct CtsBuilder {
    report: CtsReport,
    domains: HashMap<(SmolStr, PathType, EdgeDir), usize, RandomState>,
    /// Per `report.domains` entry.
    seen: Vec<Seen>,
}

/// What one cohort holds so far.
struct Seen {
    sinks: HashMap<SmolStr, usize, RandomState>,
    edges: HashSet<(SmolStr, SmolStr), RandomState>,
    /// Earliest and latest latency of any sink, as `ClockDomainSkew::span`.
    lo: f64,
    hi: f64,
}

impl CtsBuilder {
    pub(crate) fn finish(self) -> CtsReport {
        self.report
    }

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
            (Some((lc, le, Side::ValidSink(l), _)), Some((cc, ce, Side::ValidSink(c), _)))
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
                    launch_line: l.line,
                    capture_line: c.line,
                })
            }
            _ => None,
        };
        for s in [launch, capture].into_iter().flatten() {
            self.add(path.path_type, s);
        }
        self.report.path_skews.push(skew);
    }

    fn add(&mut self, path_type: PathType, (clock, edge, side, line): Clocked) {
        let (domains, seen) = (&mut self.report.domains, &mut self.seen);
        let i =
            *(self.domains.entry((clock, path_type, edge))).or_insert_with_key(|(clock, ..)| {
                domains.push(ClockDomainSkew {
                    clock: clock.clone(),
                    path_type,
                    edge,
                    sinks: Vec::new(),
                    edges: Vec::new(),
                    observed_skew_ns: None,
                    is_ideal: true,
                    line,
                });
                seen.push(Seen {
                    sinks: HashMap::default(),
                    edges: HashSet::default(),
                    lo: f64::INFINITY,
                    hi: f64::NEG_INFINITY,
                });
                domains.len() - 1
            });
        let (d, seen) = (&mut domains[i], &mut seen[i]);
        d.is_ideal &= matches!(side, Side::ExplicitIdeal);
        let Side::ValidSink(s) = side else { return };
        match seen.sinks.get(&s.pin) {
            Some(&k) => {
                let k = &mut d.sinks[k];
                if s.latency < k.min_latency_ns {
                    (k.min_latency_ns, k.min_line) = (s.latency, s.line);
                }
                if s.latency > k.max_latency_ns {
                    (k.max_latency_ns, k.max_line) = (s.latency, s.line);
                }
            }
            None => {
                seen.sinks.insert(s.pin.clone(), d.sinks.len());
                d.sinks.push(ClockSink {
                    pin: s.pin,
                    min_latency_ns: s.latency,
                    max_latency_ns: s.latency,
                    source_ns: s.source,
                    min_line: s.line,
                    max_line: s.line,
                });
            }
        }
        for e in s.tree {
            if seen.edges.insert((e.from.clone(), e.to.clone())) {
                d.edges.push(e);
            }
        }
        (seen.lo, seen.hi) = (seen.lo.min(s.latency), seen.hi.max(s.latency));
        d.observed_skew_ns = (d.sinks.len() >= 2).then(|| tidy(seen.hi - seen.lo));
    }
}

impl CtsReport {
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
                line: w[1].line,
            });
            Side::ValidSink(Sample {
                pin: p.point.clone(),
                latency: tidy(at(p) - edge_time - adjust),
                source: tidy(source),
                tree: tree.collect(),
                line: p.line,
            })
        }
        None => Side::Insufficient,
    };
    let edge = match (&side, pin.and_then(|p| p.edge)) {
        (Side::ValidSink(_), Some(e)) => e,
        _ => row_edge,
    };
    Some((name.into(), edge, side, rows[start].line))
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
