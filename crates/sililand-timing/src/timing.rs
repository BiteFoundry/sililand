//! Synopsys PrimeTime / DC / ICC2 `report_timing` and OpenSTA
//! `report_checks -format full` timing path parser.

use std::collections::HashSet;
use std::io::BufRead;
use std::path::Path;
use std::sync::Arc;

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

#[derive(Debug, Clone)]
pub struct TimingPoint {
    pub point: SmolStr,
    pub cell_type: Option<SmolStr>,
    pub is_net: bool,
    pub incr_ns: Option<f64>,
    pub path_ns: Option<f64>,
    pub edge: Option<EdgeDir>,
    /// 1-based report line the point starts on; 0 when unknown.
    pub line: u32,
}

eq_ignoring!(TimingPoint { point, cell_type, is_net, incr_ns, path_ns, edge } ignoring { line });

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<TimingPoint>() == 88);

#[derive(Debug, Clone)]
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
    /// 1-based lines of `Startpoint:` and of the first arrival, required and
    /// slack rows; 0 when unknown.
    pub line: u32,
    pub arrival_line: u32,
    pub required_line: u32,
    pub slack_line: u32,
}

eq_ignoring!(TimingPath {
    index, startpoint, endpoint, path_group, path_type, check_kind, launch_clock_points,
    data_points, data_arrival_ns, data_required_ns, slack_ns, status
} ignoring { line, arrival_line, required_line, slack_line });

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

#[derive(Debug, Clone, Default)]
pub struct TimingReport {
    pub source: SmolStr,
    /// The file `load_timing*` read; `None` for a parsed string.
    pub source_path: Option<Arc<Path>>,
    /// `Design :` of the report banner.
    pub design: Option<SmolStr>,
    /// `Time_unit` / `Time Units` of the banner as written. Every `*_ns` is
    /// already in ns when the unit is known.
    pub time_unit: Option<SmolStr>,
    pub paths: Vec<TimingPath>,
}

eq_ignoring!(TimingReport { source, design, time_unit, paths } ignoring { source_path });

/// What the parser saw beyond the [`TimingReport`]: row details of each path
/// and every place where it had to guess.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TimingAudit {
    /// `paths[i]` belongs to `TimingReport::paths[i]`.
    pub paths: Vec<PathAudit>,
    pub anomalies: Vec<ParseAnomaly>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PathAudit {
    /// 0-based `Startpoint:` block, counting the dropped ones.
    pub source_block_index: usize,
    /// Rows from the first `data arrival time` up to the first `data required time`.
    pub capture_clock_points: Vec<TimingPoint>,
    /// One per point of `launch_clock_points`, `data_points` and `capture_clock_points`.
    pub launch_points: Vec<PointAudit>,
    pub data_points: Vec<PointAudit>,
    pub capture_points: Vec<PointAudit>,
    /// One unit of the last printed decimal of each summary value, in ns.
    pub arrival_q_ns: Option<f64>,
    pub required_q_ns: Option<f64>,
    pub slack_q_ns: Option<f64>,
    /// The repeated summary rows as printed (often negated), with their `q_ns`.
    pub repeat_required_ns: Option<(f64, f64)>,
    pub repeat_arrival_ns: Option<(f64, f64)>,
    /// `check_kind` came from a `library <kind> time` row, not the path type.
    pub explicit_check_kind: bool,
    /// The slack label when it is neither `MET` nor `VIOLATED`.
    pub raw_slack_label: Option<SmolStr>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PointAudit {
    /// 1-based line of the numbers, below the name when the row wraps.
    pub value_line: u32,
    pub port_dir: Option<PortTag>,
    pub markers: DelayMarkers,
    /// One unit of the last printed decimal of `incr_ns` / `path_ns`, in ns.
    pub incr_q_ns: Option<f64>,
    pub path_q_ns: Option<f64>,
}

/// The `(in)`, `(out)` or `(inout)` of a port row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PortTag {
    In,
    Out,
    InOut,
}

/// Marks beside a delay: `*` (SDF back-annotated) and `&` (RC network).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct DelayMarkers {
    pub sdf_star: bool,
    pub rc_amp: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ParseAnomaly {
    /// 1-based report line; 0 when unknown.
    pub line: u32,
    /// The `Startpoint:` block it is in, as `PathAudit::source_block_index`.
    pub source_block_index: Option<usize>,
    pub kind: AnomalyKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnomalyKind {
    /// A `Startpoint:` block without its slack, arrival or required row.
    DroppedBlock,
    MissingEndpoint,
    /// Several numbers nearest one `Incr`/`Path` column, or a header without one.
    Column,
    /// A summary value read from the `Incr` column for want of a `Path` one.
    SummaryFallback,
    /// No row names the startpoint pin: every row counts as data path.
    SplitFallback,
    UnknownTimeUnit,
    UnknownSlackLabel,
    /// `MET` on a negative slack or `VIOLATED` on a positive one.
    SlackSignMismatch,
}

/// Nanoseconds in one `unit` such as `ns`, `1ps` or `10 ps`; `None` for
/// anything but a positive multiple of `fs`, `ps`, `ns`, `us`, `ms` or `s`.
pub fn time_unit_scale_ns(unit: &str) -> Option<f64> {
    const UNITS: [(&str, f64); 6] = [
        ("fs", 1e-6),
        ("ps", 1e-3),
        ("ns", 1.0),
        ("us", 1e3),
        ("ms", 1e6),
        ("s", 1e9),
    ];
    let u = unit.trim();
    let (k, ns) = UNITS.into_iter().find_map(|(suffix, ns)| {
        let cut = u.len().checked_sub(suffix.len())?;
        (u.get(cut..)?.eq_ignore_ascii_case(suffix)).then(|| (u[..cut].trim(), ns))
    })?;
    let k = if k.is_empty() {
        1.0
    } else {
        k.parse::<f64>().ok()?
    };
    (k.is_finite() && k > 0.0).then_some(k * ns)
}

/// Parses a PrimeTime/DC/ICC2 `report_timing` or OpenSTA `report_checks -format full` string.
///
/// Each `Startpoint:` opens a path. Table rows before the startpoint pin are
/// the launch clock, rows up to the first `data arrival time` are the data
/// path, and later rows only supply the check name, required time and slack.
/// Fragments without a slack row are not paths.
pub fn parse_timing(src: &str, name: &str) -> Result<TimingReport> {
    read_timing(src.as_bytes(), name, None, None)
}

/// [`parse_timing`] plus the clock latencies of each accepted path:
/// `CtsReport::path_skews[i]` belongs to `TimingReport::paths[i]`.
pub fn parse_timing_with_cts(src: &str, name: &str) -> Result<(TimingReport, CtsReport)> {
    with_cts(src.as_bytes(), name, None, None)
}

/// [`parse_timing_with_cts`] plus what the parser saw and guessed, in one pass.
pub fn parse_timing_with_audit(
    src: &str,
    name: &str,
) -> Result<(TimingReport, CtsReport, TimingAudit)> {
    let mut audit = TimingAudit::default();
    let (report, cts) = with_cts(src.as_bytes(), name, None, Some(&mut audit))?;
    Ok((report, cts, audit))
}

/// Reads and parses a timing report file from disk.
pub fn load_timing(path: &Path) -> Result<TimingReport> {
    let name = path.display().to_string();
    let mut report = read_timing(open_timing(path, &name)?, &name, None, None)?;
    report.source_path = Some(Arc::from(path));
    Ok(report)
}

/// [`load_timing`] plus the clock latencies of [`parse_timing_with_cts`].
pub fn load_timing_with_cts(path: &Path) -> Result<(TimingReport, CtsReport)> {
    let name = path.display().to_string();
    with_cts(open_timing(path, &name)?, &name, Some(path), None)
}

/// [`load_timing_with_cts`] plus the audit of [`parse_timing_with_audit`].
pub fn load_timing_with_audit(path: &Path) -> Result<(TimingReport, CtsReport, TimingAudit)> {
    let name = path.display().to_string();
    let mut audit = TimingAudit::default();
    let (report, cts) = with_cts(
        open_timing(path, &name)?,
        &name,
        Some(path),
        Some(&mut audit),
    )?;
    Ok((report, cts, audit))
}

fn open_timing(path: &Path, name: &str) -> Result<impl BufRead> {
    open_buf_tracked(path).with_context(|| format!("cannot read timing report {name}"))
}

fn with_cts(
    r: impl BufRead,
    name: &str,
    path: Option<&Path>,
    audit: Option<&mut TimingAudit>,
) -> Result<(TimingReport, CtsReport)> {
    let mut cts = CtsBuilder::default();
    let mut report = read_timing(r, name, Some(&mut cts), audit)?;
    report.source_path = path.map(Arc::from);
    let mut cts = cts.finish();
    cts.source_path.clone_from(&report.source_path);
    Ok((report, cts))
}

/// The paths read a line at a time, each accepted one with its capture clock
/// rows given to `cts` and its audit to `audit` when there are.
fn read_timing(
    mut r: impl BufRead,
    name: &str,
    mut cts: Option<&mut CtsBuilder>,
    mut audit: Option<&mut TimingAudit>,
) -> Result<TimingReport> {
    let mut report = TimingReport {
        source: name.into(),
        ..TimingReport::default()
    };
    let mut seen = Seen::default();
    let (mut line_no, mut blocks, mut scale) = (0usize, 0usize, 1.0);
    let mut draft: Option<Draft> = None;
    let mut buf = String::new();
    loop {
        buf.clear();
        let n =
            (r.read_line(&mut buf)).with_context(|| format!("cannot read timing report {name}"))?;
        if n == 0 {
            break;
        }
        line_no += 1;
        let ln = u32::try_from(line_no).unwrap_or(0);
        // Without its `\n` or `\r\n`, as `str::lines` gives it.
        let line = (buf.strip_suffix('\n')).map_or(&*buf, |l| l.strip_suffix('\r').unwrap_or(l));
        let t = line.trim();
        if let Some(v) = t.strip_prefix("Startpoint:") {
            if let Some(d) = draft.take() {
                keep(
                    d,
                    &mut report.paths,
                    &mut seen,
                    cts.as_deref_mut(),
                    audit.as_deref_mut(),
                );
            }
            draft = Some(Draft::new(first_word(v), ln, blocks, scale));
            blocks += 1;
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
                let has = |want| {
                    d.header
                        .as_ref()
                        .is_some_and(|h| h.cols.iter().any(|c| c.0 == want))
                };
                if d.header.is_some() && !(has(Col::Incr) && has(Col::Path)) {
                    seen.flag(ln, Some(d.block), AnomalyKind::Column);
                }
            } else if d.slack.is_none() {
                // Rows past the slack add nothing to the path.
                d.line(line, ln, &mut seen);
            }
        } else if let Some(v) = banner(t, &["Design"]) {
            report.design.get_or_insert_with(|| first_word(v).into());
        } else if report.time_unit.is_none()
            && let Some(v) = banner(t, &["Time_unit", "Time_units", "Time Units", "Time unit"])
        {
            match time_unit_scale_ns(v) {
                Some(s) => scale = s,
                None => seen.flag(ln, None, AnomalyKind::UnknownTimeUnit),
            }
            report.time_unit = Some(v.into());
        }
    }
    if let Some(d) = draft {
        keep(d, &mut report.paths, &mut seen, cts, audit.as_deref_mut());
    }
    if report.paths.is_empty() {
        bail!(
            "{name}: no complete timing paths found (expected PrimeTime/DC/ICC2 report_timing or OpenSTA report_checks -format full)"
        );
    }
    if let Some(audit) = audit {
        audit.anomalies = seen.anomalies;
    }
    Ok(report)
}

/// Adds the path of `d` when it is complete, else notes the dropped block.
fn keep(
    d: Draft,
    paths: &mut Vec<TimingPath>,
    seen: &mut Seen,
    cts: Option<&mut CtsBuilder>,
    audit: Option<&mut TimingAudit>,
) {
    let (line, block) = (d.line, d.block);
    let Some((p, a)) = d.finish(paths.len(), seen) else {
        return seen.flag(line, Some(block), AnomalyKind::DroppedBlock);
    };
    if let Some(cts) = cts {
        cts.record(&p, &a.capture_clock_points);
    }
    if let Some(audit) = audit {
        audit.paths.push(a);
    }
    paths.push(p);
}

/// The value of a `key : value` or `key = value` banner line.
fn banner<'a>(t: &'a str, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| {
        let rest = t.strip_prefix(k)?.trim_start();
        rest.strip_prefix([':', '=']).map(str::trim)
    })
}

/// What every path of one report shares: cell type names and anomalies.
#[derive(Default)]
struct Seen {
    cells: CellTypes,
    anomalies: Vec<ParseAnomaly>,
}

impl Seen {
    fn flag(&mut self, line: u32, source_block_index: Option<usize>, kind: AnomalyKind) {
        self.anomalies.push(ParseAnomaly {
            line,
            source_block_index,
            kind,
        });
    }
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

/// A number with its right edge and one unit of its last decimal, in ns.
#[derive(Clone, Copy)]
struct Num {
    end: usize,
    ns: f64,
    q_ns: f64,
}

/// One table line, or a wrapped point joined from several: point text,
/// numbers, edge and delay marks, and the lines of its text and numbers.
struct Row {
    text: String,
    nums: Vec<Num>,
    edge: Option<EdgeDir>,
    markers: DelayMarkers,
    line: u32,
    value_line: u32,
}

impl Header {
    fn parse(line: &str) -> Option<Header> {
        let t = line.trim();
        let desc_last = t.ends_with("Description");
        if !desc_last && !t.starts_with("Point") {
            return None;
        }
        let toks = tokens(line);
        let mut cols = Vec::new();
        let mut i = 0;
        while let Some(&(end, w)) = toks.get(i) {
            i += 1;
            // Two-word labels are one column ending at the second word.
            if let Some(&(end2, w2)) = toks.get(i)
                && matches!((w, w2), ("Delta", "Delay") | ("Arrival", "Time"))
            {
                cols.push((Col::Other, end2));
                i += 1;
                continue;
            }
            // PrimeTime/DC/ICC2 `Incr`/`Path`, OpenSTA `Delay`/`Time`.
            let col = match (w, desc_last) {
                ("Point" | "Description", _) => continue,
                ("Incr", false) | ("Delay", true) => Col::Incr,
                ("Path", false) | ("Time", true) => Col::Path,
                _ => Col::Other,
            };
            cols.push((col, end));
        }
        Some(Header { cols, desc_last })
    }

    /// The first number whose right edge is nearest a `want` column, and
    /// whether another one is nearest it too.
    fn value(&self, nums: &[Num], want: Col) -> (Option<Num>, bool) {
        let nearest = |end: usize| {
            (self.cols.iter())
                .min_by_key(|(_, col)| col.abs_diff(end))
                .is_some_and(|&(col, _)| col == want)
        };
        let mut hits = nums.iter().filter(|n| nearest(n.end));
        (hits.next().copied(), hits.next().is_some())
    }

    fn row(&self, line: &str, ln: u32, scale: f64) -> Row {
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
        let mut markers = DelayMarkers::default();
        for &(_, w) in rest {
            markers.sdf_star |= w.ends_with('*');
            markers.rc_amp |= w.ends_with('&');
        }
        Row {
            text: text.iter().map(|&(_, w)| w).collect::<Vec<_>>().join(" "),
            nums: (toks.iter())
                .filter_map(|&(end, w)| {
                    let (v, exp) = number(w)?;
                    let q_ns = 10f64.powi(exp) * scale;
                    Some(Num {
                        end,
                        ns: v * scale,
                        q_ns,
                    })
                })
                .collect(),
            edge,
            markers,
            line: ln,
            value_line: ln,
        }
    }
}

/// The first and later summary rows of one kind, and the slack.
#[derive(Clone, Copy)]
struct Summary {
    ns: f64,
    q_ns: f64,
    line: u32,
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
    /// One per `rows` and `capture` entry.
    audits: Vec<PointAudit>,
    capture_audits: Vec<PointAudit>,
    check: Option<SmolStr>,
    arrival: Option<Summary>,
    required: Option<Summary>,
    repeat_arrival: Option<(f64, f64)>,
    repeat_required: Option<(f64, f64)>,
    slack: Option<(Summary, SlackStatus)>,
    raw_slack_label: Option<SmolStr>,
    /// `Startpoint:` line, block index and nanoseconds per report unit.
    line: u32,
    block: usize,
    scale: f64,
}

impl Draft {
    fn new(start: &str, line: u32, block: usize, scale: f64) -> Self {
        Self {
            start: start.into(),
            end: SmolStr::default(),
            group: None,
            path_type: PathType::Max,
            header: None,
            pending: None,
            rows: Vec::new(),
            capture: Vec::new(),
            audits: Vec::new(),
            capture_audits: Vec::new(),
            check: None,
            arrival: None,
            required: None,
            repeat_arrival: None,
            repeat_required: None,
            slack: None,
            raw_slack_label: None,
            line,
            block,
            scale,
        }
    }

    fn line(&mut self, line: &str, ln: u32, seen: &mut Seen) {
        let Some(header) = &self.header else { return };
        let t = line.trim();
        if t.is_empty() || t.starts_with("---") {
            if let Some(p) = self.pending.take() {
                self.accept(p, seen);
            }
            return;
        }
        let desc_last = header.desc_last;
        let mut row = header.row(line, ln, self.scale);
        if let Some(p) = self.pending.take() {
            row = match join(p, row, desc_last) {
                (joined, None) => joined,
                (p, Some(row)) => {
                    self.accept(p, seen);
                    row
                }
            };
        }
        // Held while more of it may follow: a name without its numbers, or an
        // OpenSTA pin without its `(CELL)`.
        let hold = if row.nums.is_empty() {
            !row.text.is_empty()
        } else {
            desc_last && row.edge.is_some() && split_point(&row.text).1.is_none()
        };
        if hold {
            self.pending = Some(row);
        } else if !row.nums.is_empty() {
            self.accept(row, seen);
        }
    }

    fn accept(&mut self, row: Row, seen: &mut Seen) {
        let Some(header) = &self.header else { return };
        if self.slack.is_some() {
            return;
        }
        let block = Some(self.block);
        let (incr, more_incr) = header.value(&row.nums, Col::Incr);
        let (path, more_path) = header.value(&row.nums, Col::Path);
        if more_incr || more_path {
            seen.flag(row.value_line, block, AnomalyKind::Column);
        }
        let text = row.text.as_str();
        let is_slack = text.split(' ').next() == Some("slack");
        let summary = is_slack || matches!(text, "data arrival time" | "data required time");
        if summary && path.is_none() && incr.is_some() {
            seen.flag(row.value_line, block, AnomalyKind::SummaryFallback);
        }
        let value = (path.or(incr)).map(|n| Summary {
            ns: n.ns,
            q_ns: n.q_ns,
            line: row.line,
        });
        match text {
            // Summaries repeat both times later, one of them negated: keep the first.
            "data arrival time" => {
                first_or_repeat(&mut self.arrival, &mut self.repeat_arrival, value)
            }
            "data required time" => {
                first_or_repeat(&mut self.required, &mut self.repeat_required, value)
            }
            _ if is_slack => {
                let Some(v) = value else { return };
                let status = self.slack_status(text, v, seen);
                self.slack = Some((v, status));
            }
            _ if self.arrival.is_none() => {
                let (p, a) = point(row, incr, path, &mut seen.cells);
                self.rows.push(p);
                self.audits.push(a);
            }
            _ => {
                if let Some(kind) = text
                    .strip_prefix("library ")
                    .and_then(|k| k.strip_suffix(" time"))
                {
                    self.check = Some(kind.into());
                }
                if self.required.is_none() {
                    let (p, a) = point(row, incr, path, &mut seen.cells);
                    self.capture.push(p);
                    self.capture_audits.push(a);
                }
            }
        }
    }

    /// `VIOLATED` or `MET` in any case; any other label is kept and the
    /// status taken from the sign.
    fn slack_status(&mut self, text: &str, v: Summary, seen: &mut Seen) -> SlackStatus {
        let block = Some(self.block);
        let by_sign = if v.ns < 0.0 {
            SlackStatus::Violated
        } else {
            SlackStatus::Met
        };
        let label = text["slack".len()..].trim();
        let words = label.split(|c: char| !c.is_ascii_alphanumeric());
        let known = words.into_iter().find_map(|w| {
            if w.eq_ignore_ascii_case("VIOLATED") {
                Some(SlackStatus::Violated)
            } else if w.eq_ignore_ascii_case("MET") {
                Some(SlackStatus::Met)
            } else {
                None
            }
        });
        match known {
            Some(status) => {
                if v.ns != 0.0 && status != by_sign {
                    seen.flag(v.line, block, AnomalyKind::SlackSignMismatch);
                }
                status
            }
            None => {
                let raw = label.trim_start_matches('(').trim_end_matches(')');
                self.raw_slack_label = Some(raw.into());
                seen.flag(v.line, block, AnomalyKind::UnknownSlackLabel);
                by_sign
            }
        }
    }

    /// The path, with its audit.
    fn finish(mut self, index: usize, seen: &mut Seen) -> Option<(TimingPath, PathAudit)> {
        if let Some(p) = self.pending.take() {
            self.accept(p, seen);
        }
        let (slack, status) = self.slack?;
        let (arrival, required) = (self.arrival?, self.required?);
        let block = Some(self.block);
        if self.end.is_empty() {
            seen.flag(self.line, block, AnomalyKind::MissingEndpoint);
        }
        let start = self.start;
        let at = self.rows.iter().position(|p| {
            p.point
                .strip_prefix(start.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        });
        if at.is_none() {
            seen.flag(self.line, block, AnomalyKind::SplitFallback);
        }
        let at = at.unwrap_or(0);
        let data_points = self.rows.split_off(at);
        let data_audits = self.audits.split_off(at);
        self.rows.shrink_to_fit();
        let explicit_check_kind = self.check.is_some();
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
            data_arrival_ns: arrival.ns,
            data_required_ns: required.ns,
            slack_ns: slack.ns,
            status,
            line: self.line,
            arrival_line: arrival.line,
            required_line: required.line,
            slack_line: slack.line,
        };
        let audit = PathAudit {
            source_block_index: self.block,
            capture_clock_points: self.capture,
            launch_points: self.audits,
            data_points: data_audits,
            capture_points: self.capture_audits,
            arrival_q_ns: Some(arrival.q_ns),
            required_q_ns: Some(required.q_ns),
            slack_q_ns: Some(slack.q_ns),
            repeat_required_ns: self.repeat_required,
            repeat_arrival_ns: self.repeat_arrival,
            explicit_check_kind,
            raw_slack_label: self.raw_slack_label,
        };
        Some((path, audit))
    }
}

/// The first value of a summary row, then the first repeat as printed.
fn first_or_repeat(
    first: &mut Option<Summary>,
    repeat: &mut Option<(f64, f64)>,
    v: Option<Summary>,
) {
    match (first.is_some(), v) {
        (false, v) => *first = v,
        (true, Some(v)) => {
            repeat.get_or_insert((v.ns, v.q_ns));
        }
        (true, None) => {}
    }
}

/// `p` and the row below it as one wrapped point, else both back.
fn join(p: Row, row: Row, desc_last: bool) -> (Row, Option<Row>) {
    let typed = |text: &str| split_point(text).1.is_some();
    // Its numbers, alone on the line below a name.
    if p.nums.is_empty() && row.text.is_empty() && !row.nums.is_empty() {
        let joined = Row {
            text: p.text,
            line: p.line,
            ..row
        };
        return (joined, None);
    }
    // PrimeTime/DC/ICC2: the `(CELL)` below a long name, with or without numbers.
    let kind = first_word(&row.text);
    if !desc_last
        && p.nums.is_empty()
        && !typed(&p.text)
        && kind.len() > 2
        && kind.starts_with('(')
        && kind.ends_with(')')
    {
        let joined = Row {
            text: format!("{} {}", p.text, row.text),
            line: p.line,
            ..row
        };
        return (joined, None);
    }
    // OpenSTA: the rest of a pin's description below its numbers.
    if desc_last && !p.nums.is_empty() && row.nums.is_empty() && !row.text.is_empty() {
        let sep = if row.text.starts_with('(') { " " } else { "" };
        let joined = Row {
            text: format!("{}{sep}{}", p.text, row.text),
            ..p
        };
        return (joined, None);
    }
    (p, Some(row))
}

/// `inst/pin (CELL)`, `net (net)`, `port (in)`, or free text such as
/// `clock network delay (ideal)`.
fn point(
    row: Row,
    incr: Option<Num>,
    path: Option<Num>,
    cells: &mut CellTypes,
) -> (TimingPoint, PointAudit) {
    let (name, kind, marks) = split_point(&row.text);
    let port_dir = match kind {
        Some("in") => Some(PortTag::In),
        Some("out") => Some(PortTag::Out),
        Some("inout") => Some(PortTag::InOut),
        _ => None,
    };
    let point = TimingPoint {
        point: name.into(),
        cell_type: kind
            .filter(|k| !matches!(*k, "net" | "in" | "out" | "inout"))
            .map(|k| cells.get(k)),
        is_net: kind == Some("net"),
        incr_ns: incr.map(|n| n.ns),
        path_ns: path.map(|n| n.ns),
        edge: row.edge,
        line: row.line,
    };
    let audit = PointAudit {
        value_line: row.value_line,
        port_dir,
        markers: DelayMarkers {
            sdf_star: row.markers.sdf_star || marks.sdf_star,
            rc_amp: row.markers.rc_amp || marks.rc_amp,
        },
        incr_q_ns: incr.map(|n| n.q_ns),
        path_q_ns: path.map(|n| n.q_ns),
    };
    (point, audit)
}

/// A point's name and `(kind)`, without the `<-`, `H`, `(opt)`, `*` or
/// `&` marks after the kind, which come back as delay marks.
fn split_point(text: &str) -> (&str, Option<&str>, DelayMarkers) {
    let mut marks = DelayMarkers::default();
    let whole = (text, None, marks);
    let Some((name, rest)) = text.split_once(' ') else {
        return whole;
    };
    let mut words = rest.split(' ');
    let Some(kind) = (words.next()).and_then(|k| k.strip_prefix('(')?.strip_suffix(')')) else {
        return whole;
    };
    for w in words {
        match w {
            "<-" | "H" | "(opt)" => {}
            _ if w.trim_end_matches(['*', '&']).is_empty() => {
                marks.sdf_star |= w.contains('*');
                marks.rc_amp |= w.contains('&');
            }
            _ => return whole,
        }
    }
    (name, Some(kind), marks)
}

/// Whitespace-separated words with the byte offset where each ends.
fn tokens(line: &str) -> Vec<(usize, &str)> {
    let base = line.as_ptr() as usize;
    line.split_whitespace()
        .map(|w| (w.as_ptr() as usize - base + w.len(), w))
        .collect()
}

/// A report number and the power of ten of its last printed digit; a
/// trailing `*` (SDF) or `&` (RC) annotation is dropped.
fn number(word: &str) -> Option<(f64, i32)> {
    let w = word.trim_end_matches(['*', '&']);
    if !w.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '-' | '+' | '.')) {
        return None;
    }
    let v = w.parse().ok()?;
    let (mantissa, exp) = match w.split_once(['e', 'E']) {
        Some((m, e)) => (m, e.parse::<i32>().unwrap_or(0)),
        None => (w, 0),
    };
    let decimals = mantissa.split_once('.').map_or(0, |(_, f)| f.len());
    Some((v, exp - i32::try_from(decimals).unwrap_or(0)))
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

#[cfg(test)]
mod tests {
    use std::io::BufReader;

    use super::*;

    const CTS: &str = include_str!("../../../fixtures/synopsys/alu_cts_timing.rpt");

    #[test]
    fn any_chunk_size_reads_the_same_paths_with_or_without_cts() {
        let (whole, cts) = parse_timing_with_cts(CTS, "t").unwrap();
        for chunk in [1, 2, 3, 7, 64] {
            let r = || BufReader::with_capacity(chunk, CTS.as_bytes());
            assert_eq!(
                read_timing(r(), "t", None, None).unwrap(),
                whole,
                "by {chunk}"
            );
            let mut b = CtsBuilder::default();
            let read = read_timing(r(), "t", Some(&mut b), None).unwrap();
            assert_eq!(read, whole, "by {chunk}");
            assert_eq!(b.finish(), cts, "by {chunk}");
            let mut a = TimingAudit::default();
            let read = read_timing(r(), "t", None, Some(&mut a)).unwrap();
            assert_eq!(read, whole, "by {chunk}");
            assert_eq!((a.paths.len(), a.anomalies), (whole.paths.len(), vec![]));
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
