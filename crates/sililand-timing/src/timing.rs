//! Synopsys PrimeTime / DC / ICC2 `report_timing` and OpenSTA
//! `report_checks -format full` timing path parser.

use std::collections::HashSet;
use std::io::BufRead;
use std::path::Path;

use anyhow::{Context, Result, bail};
use foldhash::fast::RandomState;
use smol_str::SmolStr;

use super::cts::{CtsBuilder, CtsReport};
use sililand_core::io::open_buf_tracked;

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
    read_timing(src.as_bytes(), name, None)
}

/// [`parse_timing`] plus the clock latencies of each accepted path:
/// `CtsReport::path_skews[i]` belongs to `TimingReport::paths[i]`.
pub fn parse_timing_with_cts(src: &str, name: &str) -> Result<(TimingReport, CtsReport)> {
    let mut cts = CtsBuilder::default();
    let report = read_timing(src.as_bytes(), name, Some(&mut cts))?;
    Ok((report, cts.finish()))
}

/// The paths read a line at a time, each accepted one with its capture clock
/// rows given to `cts` when there is one.
fn read_timing(
    mut r: impl BufRead,
    name: &str,
    mut cts: Option<&mut CtsBuilder>,
) -> Result<TimingReport> {
    let mut paths = Vec::new();
    let mut cells = CellTypes::default();
    let mut keep = |draft: Option<Draft>, paths: &mut Vec<TimingPath>, cells: &mut CellTypes| {
        if let Some((p, capture)) = draft.and_then(|d| d.finish(paths.len(), cells)) {
            if let Some(cts) = cts.as_deref_mut() {
                cts.record(&p, &capture);
            }
            paths.push(p);
        }
    };
    let mut draft: Option<Draft> = None;
    let mut buf = String::new();
    loop {
        buf.clear();
        let n =
            (r.read_line(&mut buf)).with_context(|| format!("cannot read timing report {name}"))?;
        if n == 0 {
            break;
        }
        // Without its `\n` or `\r\n`, as `str::lines` gives it.
        let line = (buf.strip_suffix('\n')).map_or(&*buf, |l| l.strip_suffix('\r').unwrap_or(l));
        let t = line.trim();
        if let Some(v) = t.strip_prefix("Startpoint:") {
            keep(draft.take(), &mut paths, &mut cells);
            draft = Some(Draft::new(first_word(v)));
        } else if let Some(d) = draft.as_mut() {
            if let Some(v) = t.strip_prefix("Endpoint:") {
                d.end = first_word(v).into();
            } else if let Some(v) = t.strip_prefix("Path Group:") {
                d.group = Some(first_word(v).into());
            } else if let Some(v) = t.strip_prefix("Path Type:") {
                d.path_type = if v.contains("min") {
                    PathType::Min
                } else {
                    PathType::Max
                };
            } else if d.header.is_none() {
                d.header = Header::parse(line);
            } else if d.slack.is_none() {
                // Rows past the slack add nothing to the path.
                d.line(line, &mut cells);
            }
        }
    }
    keep(draft, &mut paths, &mut cells);
    if paths.is_empty() {
        bail!(
            "{name}: no complete timing paths found (expected PrimeTime/DC/ICC2 report_timing or OpenSTA report_checks -format full)"
        );
    }
    Ok(TimingReport {
        source: name.into(),
        paths,
    })
}

/// The cell types of one report: one shared copy of each name too long to
/// sit inline in a `SmolStr`.
#[derive(Default)]
struct CellTypes(HashSet<SmolStr, RandomState>);

impl CellTypes {
    fn get(&mut self, name: &str) -> SmolStr {
        if name.len() <= 23 {
            return name.into();
        }
        if let Some(s) = self.0.get(name) {
            return s.clone();
        }
        let s = SmolStr::from(name);
        self.0.insert(s.clone());
        s
    }
}

/// A table header: every numeric column with the byte offset where its label
/// ends (values are right-aligned under their label), and whether the point
/// text trails the numbers (OpenSTA `Description`) or leads them (`Point`).
struct Header {
    cols: Vec<(Col, usize)>,
    desc_last: bool,
}

/// What a header column holds; any other column still counts as the nearest.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Col {
    Incr,
    Path,
    Other,
}

/// One table line: point text, numbers with their right edges, and edge mark.
struct Row {
    text: String,
    nums: Vec<(usize, f64)>,
    edge: Option<EdgeDir>,
}

impl Header {
    fn parse(line: &str) -> Option<Header> {
        let t = line.trim();
        let desc_last = t.ends_with("Description");
        (desc_last || t.starts_with("Point")).then(|| Header {
            cols: tokens(line)
                .into_iter()
                .filter(|(_, w)| !matches!(*w, "Point" | "Description"))
                .map(|(end, w)| {
                    // PrimeTime/DC/ICC2 `Incr`/`Path`, OpenSTA `Delay`/`Time`.
                    let col = match w {
                        "Incr" | "Delay" => Col::Incr,
                        "Path" | "Time" => Col::Path,
                        _ => Col::Other,
                    };
                    (col, end)
                })
                .collect(),
            desc_last,
        })
    }

    /// The number whose right edge is nearest a `want` column.
    fn value(&self, nums: &[(usize, f64)], want: Col) -> Option<f64> {
        nums.iter()
            .find(|(end, _)| {
                self.cols
                    .iter()
                    .min_by_key(|(_, col)| col.abs_diff(*end))
                    .is_some_and(|&(col, _)| col == want)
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
struct Draft {
    start: SmolStr,
    end: SmolStr,
    group: Option<SmolStr>,
    path_type: PathType,
    header: Option<Header>,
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

impl Draft {
    fn new(start: &str) -> Self {
        Self {
            start: start.into(),
            end: SmolStr::default(),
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

    fn line(&mut self, line: &str, cells: &mut CellTypes) {
        let Some(header) = &self.header else { return };
        let t = line.trim();
        if t.is_empty() || t.starts_with("---") {
            if let Some(p) = self.pending.take() {
                self.accept(p, cells);
            }
            return;
        }
        let row = header.row(line);
        match self.pending.take() {
            // A wrapped point: its name alone, then its numbers on the next line.
            Some(p) if row.text.is_empty() && !row.nums.is_empty() => {
                return self.accept(
                    Row {
                        text: p.text,
                        ..row
                    },
                    cells,
                );
            }
            Some(p) => self.accept(p, cells),
            None => {}
        }
        if row.nums.is_empty() {
            self.pending = Some(row).filter(|r| !r.text.is_empty());
        } else {
            self.accept(row, cells);
        }
    }

    fn accept(&mut self, row: Row, cells: &mut CellTypes) {
        let Some(header) = &self.header else { return };
        if self.slack.is_some() {
            return;
        }
        let incr = header.value(&row.nums, Col::Incr);
        let path = header.value(&row.nums, Col::Path);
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
            _ if self.arrival.is_none() => {
                self.rows.push(point(text, incr, path, row.edge, cells));
            }
            _ => {
                if let Some(kind) = text
                    .strip_prefix("library ")
                    .and_then(|k| k.strip_suffix(" time"))
                {
                    self.check = Some(kind.into());
                }
                if self.required.is_none() {
                    self.capture.push(point(text, incr, path, row.edge, cells));
                }
            }
        }
    }

    /// The path, with its capture clock rows.
    fn finish(
        mut self,
        index: usize,
        cells: &mut CellTypes,
    ) -> Option<(TimingPath, Vec<TimingPoint>)> {
        if let Some(p) = self.pending.take() {
            self.accept(p, cells);
        }
        let (slack_ns, status) = self.slack?;
        let start = self.start;
        let at = self
            .rows
            .iter()
            .position(|p| {
                p.point
                    .strip_prefix(start.as_str())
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
            startpoint: start,
            endpoint: self.end,
            path_group: self.group,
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
    cells: &mut CellTypes,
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
            .map(|k| cells.get(k)),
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
    let name = path.display().to_string();
    read_timing(open_timing(path, &name)?, &name, None)
}

/// [`load_timing`] plus the clock latencies of [`parse_timing_with_cts`].
pub fn load_timing_with_cts(path: &Path) -> Result<(TimingReport, CtsReport)> {
    let name = path.display().to_string();
    let mut cts = CtsBuilder::default();
    let report = read_timing(open_timing(path, &name)?, &name, Some(&mut cts))?;
    Ok((report, cts.finish()))
}

fn open_timing(path: &Path, name: &str) -> Result<impl BufRead> {
    open_buf_tracked(path).with_context(|| format!("cannot read timing report {name}"))
}

#[cfg(test)]
mod tests {
    use std::io::BufReader;

    use super::*;

    const CTS: &str = include_str!("../../../fixtures/synopsys/alu_cts_timing.rpt");

    #[test]
    fn any_chunk_size_reads_the_same_paths_with_or_without_cts() {
        let (whole, cts) = parse_timing_with_cts(CTS, "t").unwrap();
        for chunk in [1, 2, 3, 7, 64] {
            let read = |cts| read_timing(BufReader::with_capacity(chunk, CTS.as_bytes()), "t", cts);
            assert_eq!(read(None).unwrap(), whole, "by {chunk}");
            let mut b = CtsBuilder::default();
            assert_eq!(read(Some(&mut b)).unwrap(), whole, "by {chunk}");
            assert_eq!(b.finish(), cts, "by {chunk}");
        }
    }

    #[test]
    fn a_long_cell_type_is_kept_once() {
        let mut cells = CellTypes::default();
        assert!(!cells.get(&"X".repeat(23)).is_heap_allocated());
        let long = "SDFFRNQ_X1_A_VERY_LONG_LIBRARY_CELL";
        let (a, b) = (cells.get(long), cells.get(long));
        assert_eq!(
            (a.as_str(), a.as_str().as_ptr()),
            (long, b.as_str().as_ptr())
        );
        assert_eq!(cells.0.len(), 1);
    }
}
