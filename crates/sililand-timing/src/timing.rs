//! Synopsys PrimeTime / DC / ICC2 `report_timing` and OpenSTA
//! `report_checks -format full` timing path parser.

use std::path::Path;

use anyhow::{Context, Result, bail};
use smol_str::SmolStr;

use super::cts::{CtsBuilder, CtsReport};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PathType {
    Max,
    Min,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SlackStatus {
    Met,
    Violated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EdgeDir {
    Rise,
    Fall,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TimingPoint {
    pub point: SmolStr,
    pub cell_type: Option<SmolStr>,
    pub is_net: bool,
    pub incr_ns: Option<f64>,
    pub path_ns: Option<f64>,
    pub edge: Option<EdgeDir>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TimingPath {
    pub index: usize,
    pub startpoint: SmolStr,
    pub endpoint: SmolStr,
    pub path_group: Option<SmolStr>,
    pub path_type: PathType,
    /// Check label preserved verbatim when non-setup/hold (e.g. `setup`, `hold`, `recovery`, `removal`).
    pub check_kind: SmolStr,
    pub launch_clock_points: Vec<TimingPoint>,
    pub data_points: Vec<TimingPoint>,
    pub data_arrival_ns: f64,
    pub data_required_ns: f64,
    pub slack_ns: f64,
    pub status: SlackStatus,
}

impl TimingPath {
    pub fn is_violated(&self) -> bool {
        self.status == SlackStatus::Violated
    }

    pub fn data_path_points(&self) -> &[TimingPoint] {
        &self.data_points
    }

    /// Data-path stage with the largest incremental delay (`max(Incr)`).
    pub fn max_incr_stage(&self) -> Option<(usize, &TimingPoint)> {
        let mut best: Option<(usize, f64, &TimingPoint)> = None;
        for (i, pt) in self.data_points.iter().enumerate() {
            let Some(incr) = pt.incr_ns.filter(|v| v.is_finite()) else {
                continue;
            };
            if best.is_none_or(|(_, b, _)| incr > b) {
                best = Some((i, incr, pt));
            }
        }
        best.map(|(i, _, pt)| (i, pt))
    }

    /// Separates data-path cell vs net delay totals (stages after the
    /// startpoint row) when the report contains separable net arcs: explicit
    /// `(net)` rows with numeric `incr_ns`, or input-to-output pin pairs on
    /// the same instance. Returns `None` when cell and net delays are combined
    /// into output-only rows.
    pub fn cell_vs_net_totals(&self) -> Option<(f64, f64)> {
        let stages = self.data_points.get(1..)?;
        if stages.iter().any(|p| p.is_net && p.incr_ns.is_some()) {
            let (mut cell, mut net) = (0.0, 0.0);
            for pt in stages {
                let d = pt.incr_ns.unwrap_or(0.0);
                if pt.is_net {
                    net += d;
                } else {
                    cell += d;
                }
            }
            return Some((cell, net));
        }

        // Input-pin reporting: a pin on the same instance as the previous pin
        // closes a cell arc, any other pin or port is reached over a net. Only a
        // same-instance pair past the launch `CK -> Q` arc (which output-only
        // tables print too) shows that input pins are reported.
        fn inst_of(pt: &TimingPoint) -> Option<&str> {
            pt.cell_type.as_ref()?;
            pt.point.rsplit_once('/').map(|(inst, _)| inst)
        }
        let pins: Vec<&TimingPoint> = self.data_points.iter().filter(|p| !p.is_net).collect();
        let (mut cell, mut net, mut separated) = (0.0, 0.0, false);
        for (i, w) in pins.windows(2).enumerate() {
            let same = inst_of(w[1]).is_some() && inst_of(w[0]) == inst_of(w[1]);
            separated |= same && i > 0;
            let d = w[1].incr_ns.unwrap_or(0.0);
            if same {
                cell += d;
            } else {
                net += d;
            }
        }
        separated.then_some((cell, net))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TimingReport {
    pub source: SmolStr,
    pub paths: Vec<TimingPath>,
}

/// Parses a PrimeTime/DC/ICC2 `report_timing` or OpenSTA `report_checks -format full` string.
///
/// Each `Startpoint:` opens a path. Table rows before the startpoint pin are
/// the launch clock, rows up to the first `data arrival time` are the data
/// path, and later rows only supply the check name, required time and slack.
/// Fragments without a slack row are not paths.
pub fn parse_timing(src: &str, name: &str) -> Result<TimingReport> {
    parse_timing_with_cts(src, name).map(|(report, _)| report)
}

/// [`parse_timing`] plus the clock latencies of each accepted path:
/// `CtsReport::path_skews[i]` belongs to `TimingReport::paths[i]`.
pub fn parse_timing_with_cts(src: &str, name: &str) -> Result<(TimingReport, CtsReport)> {
    let mut paths = Vec::new();
    let mut cts = CtsBuilder::default();
    let mut keep = |draft: Option<Draft>, paths: &mut Vec<TimingPath>| {
        if let Some((p, capture)) = draft.and_then(|d| d.finish(paths.len())) {
            cts.record(&p, &capture);
            paths.push(p);
        }
    };
    let mut draft: Option<Draft> = None;
    for line in src.lines() {
        let t = line.trim();
        if let Some(v) = t.strip_prefix("Startpoint:") {
            keep(draft.take(), &mut paths);
            draft = Some(Draft::new(first_word(v)));
        } else if let Some(d) = draft.as_mut() {
            if let Some(v) = t.strip_prefix("Endpoint:") {
                d.end = first_word(v);
            } else if let Some(v) = t.strip_prefix("Path Group:") {
                d.group = Some(first_word(v));
            } else if let Some(v) = t.strip_prefix("Path Type:") {
                d.path_type = if v.contains("min") {
                    PathType::Min
                } else {
                    PathType::Max
                };
            } else if d.header.is_none() {
                d.header = Header::parse(line);
            } else {
                d.line(line);
            }
        }
    }
    keep(draft, &mut paths);
    if paths.is_empty() {
        bail!(
            "{name}: no complete timing paths found (expected PrimeTime/DC/ICC2 report_timing or OpenSTA report_checks -format full)"
        );
    }
    let report = TimingReport {
        source: name.into(),
        paths,
    };
    Ok((report, cts.finish()))
}

/// Labels of the incremental-delay and cumulative-time columns
/// (PrimeTime/DC/ICC2 `Incr`/`Path`, OpenSTA `Delay`/`Time`).
const INCR_COLS: [&str; 2] = ["Incr", "Delay"];
const PATH_COLS: [&str; 2] = ["Path", "Time"];

/// A table header: every numeric column label with the byte offset where it
/// ends (values are right-aligned under their label), and whether the point
/// text trails the numbers (OpenSTA `Description`) or leads them (`Point`).
struct Header<'a> {
    cols: Vec<(&'a str, usize)>,
    desc_last: bool,
}

/// One table line: point text, numbers with their right edges, and edge mark.
struct Row {
    text: String,
    nums: Vec<(usize, f64)>,
    edge: Option<EdgeDir>,
}

impl Header<'_> {
    fn parse(line: &str) -> Option<Header<'_>> {
        let t = line.trim();
        let desc_last = t.ends_with("Description");
        (desc_last || t.starts_with("Point")).then(|| Header {
            cols: tokens(line)
                .into_iter()
                .filter(|(_, w)| !matches!(*w, "Point" | "Description"))
                .map(|(end, w)| (w, end))
                .collect(),
            desc_last,
        })
    }

    /// The number whose right edge is nearest one of the `labels` columns.
    fn value(&self, nums: &[(usize, f64)], labels: [&str; 2]) -> Option<f64> {
        nums.iter()
            .find(|(end, _)| {
                self.cols
                    .iter()
                    .min_by_key(|(_, col)| col.abs_diff(*end))
                    .is_some_and(|(label, _)| labels.contains(label))
            })
            .map(|&(_, v)| v)
    }

    fn row(&self, line: &str) -> Row {
        let toks = tokens(line);
        let is_num = |w: &str| number(w).is_some();
        let first = toks
            .iter()
            .position(|(_, w)| is_num(w))
            .unwrap_or(toks.len());
        let last = toks
            .iter()
            .rposition(|(_, w)| is_num(w))
            .map_or(0, |j| j + 1);
        let (mut text, rest) = if self.desc_last {
            (&toks[last..], &toks[..last])
        } else {
            (&toks[..first], &toks[first..])
        };
        let mut edge = rest.iter().find_map(|&(_, w)| edge_of(w));
        if self.desc_last
            && let [(_, w), tail @ ..] = text
            && !tail.is_empty()
            && let Some(e) = edge_of(w)
        {
            (edge, text) = (Some(e), tail);
        }
        Row {
            text: text.iter().map(|&(_, w)| w).collect::<Vec<_>>().join(" "),
            nums: toks
                .iter()
                .filter_map(|&(e, w)| number(w).map(|v| (e, v)))
                .collect(),
            edge,
        }
    }
}

/// A path being read, between its `Startpoint:` and the next one.
struct Draft<'a> {
    start: &'a str,
    end: &'a str,
    group: Option<&'a str>,
    path_type: PathType,
    header: Option<Header<'a>>,
    pending: Option<Row>,
    rows: Vec<TimingPoint>,
    /// Capture clock rows, from the first `data arrival time` to the first
    /// `data required time`.
    capture: Vec<TimingPoint>,
    check: Option<SmolStr>,
    arrival: Option<f64>,
    required: Option<f64>,
    slack: Option<(f64, SlackStatus)>,
}

impl<'a> Draft<'a> {
    fn new(start: &'a str) -> Self {
        Self {
            start,
            end: "",
            group: None,
            path_type: PathType::Max,
            header: None,
            pending: None,
            rows: Vec::new(),
            capture: Vec::new(),
            check: None,
            arrival: None,
            required: None,
            slack: None,
        }
    }

    fn line(&mut self, line: &str) {
        let Some(header) = &self.header else { return };
        let t = line.trim();
        if t.is_empty() || t.starts_with("---") {
            if let Some(p) = self.pending.take() {
                self.accept(p);
            }
            return;
        }
        let row = header.row(line);
        match self.pending.take() {
            // A wrapped point: its name alone, then its numbers on the next line.
            Some(p) if row.text.is_empty() && !row.nums.is_empty() => {
                return self.accept(Row {
                    text: p.text,
                    ..row
                });
            }
            Some(p) => self.accept(p),
            None => {}
        }
        if row.nums.is_empty() {
            self.pending = Some(row).filter(|r| !r.text.is_empty());
        } else {
            self.accept(row);
        }
    }

    fn accept(&mut self, row: Row) {
        let Some(header) = &self.header else { return };
        if self.slack.is_some() {
            return;
        }
        let incr = header.value(&row.nums, INCR_COLS);
        let path = header.value(&row.nums, PATH_COLS);
        let value = path.or(incr);
        let text = row.text.as_str();
        match text {
            // Summaries repeat both times later, one of them negated: keep the first.
            "data arrival time" => self.arrival = self.arrival.or(value),
            "data required time" => self.required = self.required.or(value),
            _ if text.split(' ').next() == Some("slack") => {
                let status = if text.contains("VIOLATED") {
                    SlackStatus::Violated
                } else {
                    SlackStatus::Met
                };
                self.slack = value.map(|v| (v, status));
            }
            _ if self.arrival.is_none() => self.rows.push(point(text, incr, path, row.edge)),
            _ => {
                if let Some(kind) = text
                    .strip_prefix("library ")
                    .and_then(|k| k.strip_suffix(" time"))
                {
                    self.check = Some(kind.into());
                }
                if self.required.is_none() {
                    self.capture.push(point(text, incr, path, row.edge));
                }
            }
        }
    }

    /// The path, with its capture clock rows.
    fn finish(mut self, index: usize) -> Option<(TimingPath, Vec<TimingPoint>)> {
        if let Some(p) = self.pending.take() {
            self.accept(p);
        }
        let (slack_ns, status) = self.slack?;
        let start = self.start;
        let at = self
            .rows
            .iter()
            .position(|p| {
                p.point
                    .strip_prefix(start)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            })
            .unwrap_or(0);
        let data_points = self.rows.split_off(at);
        self.rows.shrink_to_fit();
        let check_kind = self.check.unwrap_or_else(|| match self.path_type {
            PathType::Max => SmolStr::new_static("setup"),
            PathType::Min => SmolStr::new_static("hold"),
        });
        let path = TimingPath {
            index,
            startpoint: start.into(),
            endpoint: self.end.into(),
            path_group: self.group.map(SmolStr::from),
            path_type: self.path_type,
            check_kind,
            launch_clock_points: self.rows,
            data_points,
            data_arrival_ns: self.arrival?,
            data_required_ns: self.required?,
            slack_ns,
            status,
        };
        Some((path, self.capture))
    }
}

/// `inst/pin (CELL)`, `net (net)`, `port (in)`, or free text such as
/// `clock network delay (ideal)`.
fn point(
    text: &str,
    incr_ns: Option<f64>,
    path_ns: Option<f64>,
    edge: Option<EdgeDir>,
) -> TimingPoint {
    let (name, kind) = match text.split_once(' ') {
        Some((n, k)) if k.starts_with('(') && k.ends_with(')') && !k.contains(' ') => {
            (n, Some(&k[1..k.len() - 1]))
        }
        _ => (text, None),
    };
    TimingPoint {
        point: name.into(),
        cell_type: kind
            .filter(|k| !matches!(*k, "net" | "in" | "out" | "inout"))
            .map(SmolStr::from),
        is_net: kind == Some("net"),
        incr_ns,
        path_ns,
        edge,
    }
}

/// Whitespace-separated words with the byte offset where each ends.
fn tokens(line: &str) -> Vec<(usize, &str)> {
    let base = line.as_ptr() as usize;
    line.split_whitespace()
        .map(|w| (w.as_ptr() as usize - base + w.len(), w))
        .collect()
}

/// A report number; a trailing `*` (SDF) or `&` (RC) annotation is dropped.
fn number(word: &str) -> Option<f64> {
    let w = word.trim_end_matches(['*', '&']);
    w.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '-' | '+' | '.'))
        .then(|| w.parse().ok())
        .flatten()
}

fn edge_of(word: &str) -> Option<EdgeDir> {
    match word {
        "r" | "^" => Some(EdgeDir::Rise),
        "f" | "v" => Some(EdgeDir::Fall),
        _ => None,
    }
}

fn first_word(s: &str) -> &str {
    s.split_whitespace().next().unwrap_or_default()
}

/// Reads and parses a timing report file from disk.
pub fn load_timing(path: &Path) -> Result<TimingReport> {
    let src = sililand_core::io::read_to_string_maybe_gz(path)
        .with_context(|| format!("cannot read timing report {}", path.display()))?;
    parse_timing(&src, &path.display().to_string())
}
