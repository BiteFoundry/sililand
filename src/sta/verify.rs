//! Parity of a timing report with itself, its design and a reference report:
//! every printed sum and slack within half a printed digit per value, every
//! row resolved by its kind, and every row against the reference's.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;

use serde::Serialize;

use crate::ir::{Design, DesignRef, ModuleId, PortDir};
use crate::name::{plain, strip_bus_bit};
use crate::phys::{PhysRef, PhysicalLayout};

use super::overlay::{Found, Phys, ResolveDetail, RowRef, Sch};
use super::timing::{
    AnomalyKind, EdgeDir, PathAudit, PathType, PointAudit, SlackStatus, TimingAudit, TimingPath,
    TimingPoint, TimingReport,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Severity {
    Error,
    Info,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Category {
    Parse,
    Math,
    Status,
    Projection,
    Connectivity,
    Reference,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Finding {
    pub severity: Severity,
    pub category: Category,
    /// 1-based path in report order; `None` for the whole report.
    pub path: Option<usize>,
    /// 1-based report line; 0 when unknown.
    pub line: u32,
    /// `report`, `reference`, or the design or layout checked against.
    pub target: String,
    pub point: Option<String>,
    pub detail: Option<ResolveDetail>,
    pub message: String,
}

impl Finding {
    fn new(severity: Severity, category: Category, target: &str, message: String) -> Self {
        Self {
            severity,
            category,
            path: None,
            line: 0,
            target: target.to_string(),
            point: None,
            detail: None,
            message,
        }
    }

    fn error(category: Category, target: &str, message: String) -> Self {
        Self::new(Severity::Error, category, target, message)
    }

    fn info(category: Category, target: &str, message: String) -> Self {
        Self::new(Severity::Info, category, target, message)
    }

    fn line(mut self, line: u32) -> Self {
        self.line = line;
        self
    }

    fn at(mut self, pt: &TimingPoint) -> Self {
        self.point = Some(pt.point.to_string());
        self.line = pt.line;
        self
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct VerifyOptions {
    /// Every equation's tolerance in ns, instead of half a printed digit per value.
    pub tol_ns: Option<f64>,
    /// Projections, unmatched rows and library or banner differences are errors.
    pub strict: bool,
    /// Also resolve the launch and capture clock rows, counted apart.
    pub include_clock: bool,
}

/// A design or layout the report's names resolve in, named for the findings.
#[derive(Clone, Copy)]
pub enum Target<'a> {
    Design {
        name: &'a str,
        design: &'a Design,
        top: ModuleId,
    },
    Layout {
        name: &'a str,
        phys: &'a PhysicalLayout,
    },
}

/// How one row resolved in one target.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RowMatch {
    pub point: String,
    pub line: u32,
    pub clock: bool,
    pub detail: ResolveDetail,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Projection {
    pub target: String,
    /// Data rows by [`ResolveDetail`] tally.
    pub exact: usize,
    pub projected: usize,
    pub missing: usize,
    /// `[exact, projected, missing]` of the clock rows, with `include_clock`.
    pub clock: Option<[usize; 3]>,
    pub rows: Vec<RowMatch>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PathParity {
    /// 1-based, in report order.
    pub path: usize,
    pub startpoint: String,
    pub endpoint: String,
    pub path_type: String,
    pub check_kind: String,
    pub status: String,
    pub slack_ns: f64,
    /// Sums and slack equations checked, and those a missing value left out.
    pub checked: usize,
    pub unchecked: usize,
    pub projections: Vec<Projection>,
    pub findings: Vec<Finding>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct RefDiff {
    pub reference: String,
    /// `(path, reference path)`, 1-based, paired by startpoint, endpoint,
    /// group, type and check, in order among equal keys.
    pub paired: Vec<(usize, usize)>,
    pub added: Vec<usize>,
    pub removed: Vec<usize>,
    pub findings: Vec<Finding>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReportParity {
    pub source: String,
    pub design: Option<String>,
    pub time_unit: Option<String>,
    pub options: VerifyOptions,
    pub paths: Vec<PathParity>,
    /// Findings of the report as a whole: parse anomalies outside a path, banners.
    pub findings: Vec<Finding>,
    pub reference: Option<RefDiff>,
    pub notes: Vec<String>,
    /// Confirmed mismatches, each counted once.
    pub errors: usize,
    pub infos: usize,
}

impl ReportParity {
    fn all(&mut self) -> impl Iterator<Item = &mut Finding> {
        let paths = self.paths.iter_mut().flat_map(|p| &mut p.findings);
        let reference = self.reference.iter_mut().flat_map(|r| &mut r.findings);
        self.findings.iter_mut().chain(paths).chain(reference)
    }

    fn count(&mut self) {
        let strict = self.options.strict;
        let (mut errors, mut infos) = (0, 0);
        for f in self.all() {
            if strict {
                f.severity = Severity::Error;
            }
            match f.severity {
                Severity::Error => errors += 1,
                Severity::Info => infos += 1,
            }
        }
        (self.errors, self.infos) = (errors, infos);
    }
}

/// Checks the report's paths (only path `only`, 1-based, when given) against
/// themselves, each target and the reference.
pub fn verify_report_parity<'a>(
    report: &'a TimingReport,
    audit: Option<&'a TimingAudit>,
    targets: &[Target<'a>],
    reference: Option<(&TimingReport, Option<&TimingAudit>)>,
    opts: VerifyOptions,
    only: Option<usize>,
) -> ReportParity {
    let picked: Vec<usize> = match only {
        Some(n) => (n.checked_sub(1).filter(|&i| i < report.paths.len()))
            .into_iter()
            .collect(),
        None => (0..report.paths.len()).collect(),
    };
    let path_audit = |i: usize| audit.and_then(|a| a.paths.get(i));
    let rows = (picked.iter()).flat_map(|&i| row_names(&report.paths[i], path_audit(i)));
    let views: Vec<View<'a>> = targets
        .iter()
        .map(|t| View::new(*t, rows.clone()))
        .collect();
    let mut paths: Vec<PathParity> = (picked.iter())
        .map(|&i| path_parity(&report.paths[i], i + 1, path_audit(i), &views, opts))
        .collect();

    let mut findings = Vec::new();
    for a in audit.iter().flat_map(|a| &a.anomalies) {
        let Some(f) = anomaly(a.kind) else { continue };
        let block = a.source_block_index;
        let at = (audit.into_iter().flat_map(|au| au.paths.iter().enumerate()))
            .find(|(_, p)| Some(p.source_block_index) == block)
            .map(|(i, _)| i);
        let f = f.line(a.line);
        match at {
            Some(i) => {
                if let Some(p) = paths.iter_mut().find(|p| p.path == i + 1) {
                    p.findings.push(Finding {
                        path: Some(i + 1),
                        ..f
                    });
                }
            }
            None => findings.push(f),
        }
    }
    if let Some(design) = &report.design {
        for v in &views {
            if plain(v.top_name()) != plain(design) {
                findings.push(Finding::info(
                    Category::Projection,
                    v.name(),
                    format!(
                        "the report's design is {design}, {} is {}",
                        v.name(),
                        v.top_name()
                    ),
                ));
            }
        }
    }
    let reference = reference.map(|(b, b_audit)| {
        let mut d = diff_timing_reports(report, audit, b, b_audit, opts.tol_ns);
        if let Some(n) = only {
            d.paired.retain(|p| p.0 == n);
            d.added.retain(|&p| p == n);
            d.removed.clear();
            d.findings.retain(|f| f.path == Some(n));
        }
        d
    });
    let mut notes = Vec::new();
    if audit.is_none() {
        notes.push(format!(
            "parse-audit unavailable: each equation's tolerance is {} ns, and the parse is not verified",
            opts.tol_ns.unwrap_or(1e-6)
        ));
    }
    if report.time_unit.is_none() {
        notes.push("the report names no time unit: ns assumed".to_string());
    }
    for p in &mut paths {
        p.findings.iter_mut().for_each(|f| f.path = Some(p.path));
    }
    let mut out = ReportParity {
        source: report.source.to_string(),
        design: report.design.as_ref().map(|d| d.to_string()),
        time_unit: report.time_unit.as_ref().map(|u| u.to_string()),
        options: opts,
        paths,
        findings,
        reference,
        notes,
        errors: 0,
        infos: 0,
    };
    out.count();
    out
}

/// Checks one path against itself and each target.
pub fn verify_path_parity(
    path: &TimingPath,
    path_audit: Option<&PathAudit>,
    targets: &[Target<'_>],
    opts: VerifyOptions,
) -> PathParity {
    let rows = row_names(path, path_audit);
    let views: Vec<View<'_>> = (targets.iter())
        .map(|t| View::new(*t, rows.iter().copied()))
        .collect();
    let mut p = path_parity(path, path.index + 1, path_audit, &views, opts);
    for f in &mut p.findings {
        f.path = Some(p.path);
        if opts.strict {
            f.severity = Severity::Error;
        }
    }
    p
}

/// What a parse anomaly is worth; slack labels are checked per path.
fn anomaly(kind: AnomalyKind) -> Option<Finding> {
    let (severity, text) = match kind {
        AnomalyKind::DroppedBlock => (
            Severity::Error,
            "a Startpoint block without its slack, arrival or required row was dropped",
        ),
        AnomalyKind::MissingEndpoint => (Severity::Error, "a path without its Endpoint"),
        AnomalyKind::UnknownTimeUnit => (Severity::Error, "the report's time unit is unknown"),
        AnomalyKind::Column => (Severity::Info, "a number read from the nearest column"),
        AnomalyKind::SummaryFallback => (Severity::Info, "a summary value read from Incr"),
        AnomalyKind::SplitFallback => (
            Severity::Info,
            "no row names the startpoint pin: every row is data path",
        ),
        AnomalyKind::UnknownSlackLabel | AnomalyKind::SlackSignMismatch => return None,
    };
    Some(Finding::new(
        severity,
        Category::Parse,
        "report",
        text.to_string(),
    ))
}

/// One report row with its audit.
#[derive(Clone, Copy)]
struct Row<'a> {
    pt: &'a TimingPoint,
    q: PointAudit,
}

impl<'a> Row<'a> {
    fn is_text(&self) -> bool {
        self.pt.point.contains(char::is_whitespace)
    }

    fn row_ref(&self) -> RowRef<'a> {
        RowRef {
            name: &self.pt.point,
            is_net: self.pt.is_net,
            port: self.q.port_dir.is_some(),
        }
    }
}

/// Launch clock, data and capture clock rows; capture rows need the audit.
fn sections<'a>(p: &'a TimingPath, a: Option<&'a PathAudit>) -> [Vec<Row<'a>>; 3] {
    let rows = |pts: &'a [TimingPoint], qs: Option<&'a [PointAudit]>| {
        let q = |i: usize| qs.and_then(|q| q.get(i)).copied().unwrap_or_default();
        (pts.iter().enumerate())
            .map(|(i, pt)| Row { pt, q: q(i) })
            .collect()
    };
    let capture = a.map_or(&[][..], |a| &a.capture_clock_points[..]);
    [
        rows(&p.launch_clock_points, a.map(|a| &a.launch_points[..])),
        rows(&p.data_points, a.map(|a| &a.data_points[..])),
        rows(capture, a.map(|a| &a.capture_points[..])),
    ]
}

fn row_names<'a>(p: &'a TimingPath, a: Option<&'a PathAudit>) -> Vec<&'a str> {
    let capture = a.into_iter().flat_map(|a| &a.capture_clock_points);
    (p.launch_clock_points
        .iter()
        .chain(&p.data_points)
        .chain(capture))
    .map(|pt| pt.point.as_str())
    .filter(|n| !n.contains(char::is_whitespace))
    .collect()
}

fn path_parity(
    p: &TimingPath,
    n: usize,
    a: Option<&PathAudit>,
    views: &[View<'_>],
    opts: VerifyOptions,
) -> PathParity {
    let secs = sections(p, a);
    let mut findings = Vec::new();
    let tol = Tol {
        audited: a.is_some(),
        over: opts.tol_ns,
    };
    let (checked, unchecked) = arithmetic(p, a, &secs, tol, &mut findings);
    status(p, a, &mut findings);
    edges(&secs, opts, &mut findings);
    let projections = (views.iter())
        .map(|v| project(v, &secs, opts, &mut findings))
        .collect();
    PathParity {
        path: n,
        startpoint: p.startpoint.to_string(),
        endpoint: p.endpoint.to_string(),
        path_type: kind_name(p.path_type).to_string(),
        check_kind: p.check_kind.to_string(),
        status: status_name(p.status).to_string(),
        slack_ns: p.slack_ns,
        checked,
        unchecked,
        projections,
        findings,
    }
}

fn kind_name(t: PathType) -> &'static str {
    match t {
        PathType::Max => "max",
        PathType::Min => "min",
    }
}

fn status_name(s: SlackStatus) -> &'static str {
    match s {
        SlackStatus::Met => "MET",
        SlackStatus::Violated => "VIOLATED",
    }
}

fn edge_name(e: EdgeDir) -> &'static str {
    match e {
        EdgeDir::Rise => "r",
        EdgeDir::Fall => "f",
    }
}

/// Each equation's tolerance: half a printed digit of every value in it,
/// else `--tol`, else 1e-6 ns without the audit's digits.
#[derive(Clone, Copy)]
struct Tol {
    audited: bool,
    over: Option<f64>,
}

impl Tol {
    fn of(self, digits: f64) -> f64 {
        match self.over {
            Some(t) => t + 1e-12,
            None if self.audited => digits / 2.0 + 1e-12,
            None => 1e-6,
        }
    }
}

/// A `Math` error when `got` is not `want` within `tol`.
fn math(want: f64, got: f64, tol: f64, what: &str) -> Option<Finding> {
    ((want - got).abs() > tol).then(|| {
        let message =
            format!("{what} = {want:.4} expected, {got:.4} printed (tolerance {tol:.4} ns)");
        Finding::error(Category::Math, "report", message)
    })
}

/// A section's running sum: the last printed path value with its digit,
/// and the increments since.
struct Run {
    anchor: Option<(f64, f64)>,
    sum: f64,
    q: f64,
}

impl Run {
    fn new(anchored: bool) -> Self {
        Self {
            anchor: anchored.then_some((0.0, 0.0)),
            sum: 0.0,
            q: 0.0,
        }
    }

    fn reset(&mut self, anchor: Option<(f64, f64)>) {
        (self.anchor, self.sum, self.q) = (anchor, 0.0, 0.0);
    }

    /// `prev + Σ incr = path` at each printed path value; a row without its
    /// increment pauses the sum until the next path value.
    fn row(&mut self, r: &Row<'_>, tol: Tol, out: &mut Vec<Finding>, n: &mut (usize, usize)) {
        let (pt, q) = (r.pt, r.q);
        let path = pt.path_ns.map(|v| (v, q.path_q_ns.unwrap_or(0.0)));
        let Some(incr) = pt.incr_ns else {
            if !pt.is_net {
                n.1 += 1;
                self.reset(path);
            }
            return;
        };
        self.sum += incr;
        self.q += q.incr_q_ns.unwrap_or(0.0);
        let Some((v, vq)) = path else { return };
        out.extend(self.check(v, vq, tol, n, "path").map(|f| f.at(pt)));
        self.reset(Some((v, vq)));
    }

    /// The running value against the printed `v`, when the sum is unbroken.
    fn check(
        &self,
        v: f64,
        vq: f64,
        tol: Tol,
        n: &mut (usize, usize),
        what: &str,
    ) -> Option<Finding> {
        let Some((a, aq)) = self.anchor else {
            n.1 += 1;
            return None;
        };
        n.0 += 1;
        let what = format!("{what}: {a:.4} + {:.4}", self.sum);
        math(a + self.sum, v, tol.of(aq + self.q + vq), &what)
    }
}

/// Launch and data rows sum to the arrival, capture rows to the required
/// time, and both to the slack; the repeated summary rows match, negated
/// where PrimeTime negates them. Returns the equations checked and skipped.
/// The printed digits of the arrival, required and slack summary values.
fn digits(a: Option<&PathAudit>) -> [f64; 3] {
    let q = a.map(|a| [a.arrival_q_ns, a.required_q_ns, a.slack_q_ns]);
    q.unwrap_or_default().map(|v| v.unwrap_or(0.0))
}

fn arithmetic(
    p: &TimingPath,
    a: Option<&PathAudit>,
    secs: &[Vec<Row<'_>>; 3],
    tol: Tol,
    out: &mut Vec<Finding>,
) -> (usize, usize) {
    let mut n = (0, 0);
    let [arr_q, req_q, slack_q] = digits(a);

    let mut run = Run::new(!secs[0].is_empty());
    for r in secs[0].iter().chain(&secs[1]) {
        run.row(r, tol, out, &mut n);
    }
    let arrival = run.check(p.data_arrival_ns, arr_q, tol, &mut n, "data arrival time");
    out.extend(arrival.map(|f| f.line(p.arrival_line)));
    if secs[2].is_empty() {
        n.1 += 1;
    } else {
        let mut run = Run::new(true);
        for r in &secs[2] {
            run.row(r, tol, out, &mut n);
        }
        let required = run.check(p.data_required_ns, req_q, tol, &mut n, "data required time");
        out.extend(required.map(|f| f.line(p.required_line)));
    }

    let (arr, req) = (p.data_arrival_ns, p.data_required_ns);
    let (want, what, signs) = match p.path_type {
        PathType::Max => (
            req - arr,
            format!("slack: {req:.4} - {arr:.4}"),
            (-1.0, 1.0),
        ),
        PathType::Min => (
            arr - req,
            format!("slack: {arr:.4} - {req:.4}"),
            (1.0, -1.0),
        ),
    };
    n.0 += 1;
    let slack = math(want, p.slack_ns, tol.of(arr_q + req_q + slack_q), &what);
    out.extend(slack.map(|f| f.line(p.slack_line)));
    let repeats = [
        (
            a.and_then(|a| a.repeat_arrival_ns),
            signs.0 * arr,
            arr_q,
            "arrival",
        ),
        (
            a.and_then(|a| a.repeat_required_ns),
            signs.1 * req,
            req_q,
            "required",
        ),
    ];
    for (printed, want, q, what) in repeats {
        let Some((v, vq)) = printed else { continue };
        n.0 += 1;
        let what = format!("repeated data {what} time");
        out.extend(math(want, v, tol.of(q + vq), &what).map(|f| f.line(p.slack_line)));
    }
    n
}

/// A slack label neither MET nor VIOLATED, or one its sign contradicts;
/// `-0.00` is neither sign.
fn status(p: &TimingPath, a: Option<&PathAudit>, out: &mut Vec<Finding>) {
    let message = match a.and_then(|a| a.raw_slack_label.as_ref()) {
        Some(label) => format!("slack ({label}) is neither MET nor VIOLATED"),
        None if (p.status == SlackStatus::Violated && p.slack_ns > 0.0)
            || (p.status == SlackStatus::Met && p.slack_ns < 0.0) =>
        {
            format!("slack ({}) on {:.4}", status_name(p.status), p.slack_ns)
        }
        None => return,
    };
    out.push(Finding::error(Category::Status, "report", message).line(p.slack_line));
}

/// No edge flips along a wire: across a `(net)` row or into or out of a port.
fn edges(secs: &[Vec<Row<'_>>; 3], opts: VerifyOptions, out: &mut Vec<Finding>) {
    for (k, sec) in secs.iter().enumerate() {
        if k != 1 && !opts.include_clock {
            continue;
        }
        let (mut prev, mut net): (Option<&Row<'_>>, bool) = (None, false);
        for r in sec {
            if r.is_text() {
                (prev, net) = (None, false);
                continue;
            }
            if r.pt.is_net {
                net = true;
                continue;
            }
            if let Some(a) = prev
                && (net || a.q.port_dir.is_some() || r.q.port_dir.is_some())
                && let (Some(x), Some(y)) = (a.pt.edge, r.pt.edge)
                && x != y
            {
                let message = format!(
                    "the edge flips {} -> {} along the wire from {}",
                    edge_name(x),
                    edge_name(y),
                    a.pt.point
                );
                out.push(Finding::error(Category::Connectivity, "report", message).at(r.pt));
            }
            (prev, net) = (Some(r), false);
        }
    }
}

/// A design object a row resolved to.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Obj {
    Sch(DesignRef),
    Phys(PhysRef),
}

#[derive(Clone, Copy)]
struct Hit<'r> {
    obj: Option<Obj>,
    detail: ResolveDetail,
    pin: Option<&'r str>,
}

impl<'r, R: Copy> From<(Found<'r, R>, fn(R) -> Obj)> for Hit<'r> {
    fn from((f, obj): (Found<'r, R>, fn(R) -> Obj)) -> Self {
        Self {
            obj: f.obj.map(obj),
            detail: f.detail,
            pin: f.pin,
        }
    }
}

/// A target with its names resolved, scene-free.
enum View<'a> {
    Sch {
        name: &'a str,
        sch: Sch<'a>,
        top: &'a str,
    },
    Phys {
        name: &'a str,
        ph: Phys<'a>,
        macros: HashSet<&'a str>,
    },
}

/// The module (0 in a layout), net and bit a row is on, as far as the target says.
type Signal = (usize, u64, Option<i32>);

impl<'a> View<'a> {
    fn new(t: Target<'a>, rows: impl Iterator<Item = &'a str>) -> Self {
        match t {
            Target::Design { name, design, top } => View::Sch {
                name,
                sch: Sch::new(design, top, &[]),
                top: &design.module(top).name,
            },
            Target::Layout { name, phys } => View::Phys {
                name,
                ph: Phys::for_rows(phys, rows.collect()),
                macros: (phys.components.iter())
                    .map(|c| c.macro_name.as_str())
                    .collect(),
            },
        }
    }

    fn name(&self) -> &'a str {
        match self {
            View::Sch { name, .. } | View::Phys { name, .. } => name,
        }
    }

    fn top_name(&self) -> &str {
        match self {
            View::Sch { top, .. } => top,
            View::Phys { ph, .. } => &ph.phys.title,
        }
    }

    fn resolve<'r>(&self, r: &Row<'r>) -> Hit<'r> {
        match self {
            View::Sch { sch, .. } => (sch.resolve(r.row_ref()), Obj::Sch as fn(_) -> _).into(),
            View::Phys { ph, .. } => {
                (ph.resolve_point(r.row_ref()), Obj::Phys as fn(_) -> _).into()
            }
        }
    }

    /// The object's name in the target.
    fn object(&self, obj: Option<Obj>) -> String {
        match (self, obj) {
            (View::Sch { sch, .. }, Some(Obj::Sch(r))) => {
                let d = sch.design();
                match r {
                    DesignRef::Instance(m, i) => d.module(m).instance(i).name.to_string(),
                    DesignRef::Net(m, n) => d.module(m).net(n).name.to_string(),
                    DesignRef::Port(m, p) => d.module(m).port(p).name.to_string(),
                    r => format!("{r:?}"),
                }
            }
            (View::Phys { ph, .. }, Some(Obj::Phys(PhysRef::Component(id)))) => {
                (ph.phys.component(id)).map_or_else(String::new, |c| c.inst_name.to_string())
            }
            (View::Phys { ph, .. }, Some(Obj::Phys(PhysRef::Net(id)))) => {
                (ph.phys.net(id)).map_or_else(String::new, |n| n.net_name.to_string())
            }
            _ => String::new(),
        }
    }

    /// The cell or macro of an instance or component.
    fn cell_type(&self, obj: Option<Obj>) -> Option<String> {
        match (self, obj?) {
            (View::Sch { sch, .. }, Obj::Sch(DesignRef::Instance(m, i))) => {
                Some(sch.design().module(m).instance(i).module_name.to_string())
            }
            (View::Phys { ph, .. }, Obj::Phys(PhysRef::Component(id))) => {
                Some(ph.phys.component(id)?.macro_name.to_string())
            }
            _ => None,
        }
    }

    /// Whether the report's cell is in the target's own library.
    fn knows_cell(&self, cell: &str) -> bool {
        match self {
            View::Sch { sch, .. } => sch.design().find_module(cell).is_some(),
            View::Phys { macros, .. } => macros.contains(cell),
        }
    }

    /// An exact pin's direction by its Liberty cell or module port.
    fn dir(&self, h: &Hit<'_>) -> Option<PortDir> {
        let (View::Sch { sch, .. }, Some(Obj::Sch(DesignRef::Instance(m, i))), Some(pin)) =
            (self, h.obj, h.pin)
        else {
            return None;
        };
        let d = sch.design();
        let inst = d.module(m).instance(i);
        if let Some(p) = d.cell_meta(inst.module_id).and_then(|c| c.find_pin(pin)) {
            return Some(p.dir);
        }
        let port = d
            .module(inst.module_id)
            .ports
            .iter()
            .find(|p| p.name == pin);
        port.map(|p| p.dir).filter(|&d| d != PortDir::InOut)
    }

    /// The one net and bit an exactly resolved row is on.
    fn signal(&self, r: &Row<'_>, h: &Hit<'_>) -> Option<Signal> {
        use ResolveDetail::*;
        let bit = || {
            let name = plain(&r.pt.point);
            let base = strip_bus_bit(&name, ('[', ']'))?;
            name[base.len() + 1..name.len() - 1].parse::<i32>().ok()
        };
        match (self, h.obj?, h.detail) {
            (
                View::Phys { .. },
                Obj::Phys(PhysRef::Net(id)),
                ExactNet | ExactPort | DefPinAlias,
            ) => Some((0, u64::from(id), None)),
            (View::Phys { ph, .. }, Obj::Phys(c @ PhysRef::Component(_)), ExactPin) => {
                let comp = self.object(Some(Obj::Phys(c)));
                match ph.pin_nets(&comp, h.pin?) {
                    [id] => Some((0, u64::from(*id), None)),
                    _ => None,
                }
            }
            (View::Sch { sch, .. }, Obj::Sch(r), detail) => {
                let d = sch.design();
                let (m, net) = match (r, detail) {
                    (DesignRef::Net(m, n), ExactNet) => (m, n),
                    (DesignRef::Port(m, p), ExactPort) => {
                        let port = d.module(m).port(p);
                        (m, port.net_id.or_else(|| d.module(m).find_net(&port.name))?)
                    }
                    (DesignRef::Instance(m, i), ExactPin) => {
                        return sch_pin_signal(sch, m, i, h.pin?);
                    }
                    _ => return None,
                };
                let bus = d
                    .module(m)
                    .net(net)
                    .range
                    .as_ref()
                    .is_some_and(|r| r.is_bus());
                let at = (m.index() + 1, net.index() as u64);
                match (bus, bit()) {
                    (true, Some(b)) => Some((at.0, at.1, Some(b))),
                    (false, _) => Some((at.0, at.1, None)),
                    (true, None) => None,
                }
            }
            _ => None,
        }
    }
}

/// The net and bit of a scalar pin, from its connection's expression.
fn sch_pin_signal(
    sch: &Sch<'_>,
    m: ModuleId,
    i: crate::ir::InstanceId,
    pin: &str,
) -> Option<Signal> {
    let module = sch.design().module(m);
    let inst = module.instance(i);
    let conn =
        (inst.connections.iter()).find(|c| sch.pin_name(inst, c).is_some_and(|n| n == pin))?;
    let [net] = conn.net_ids[..] else {
        return None;
    };
    let (expr, name) = (plain(conn.expr.trim()), plain(&module.net(net).name));
    let at = (m.index() + 1, net.index() as u64);
    if expr == name {
        let bus = module.net(net).range.as_ref().is_some_and(|r| r.is_bus());
        return (!bus).then_some((at.0, at.1, None));
    }
    let base = strip_bus_bit(&expr, ('[', ']')).filter(|b| plain(b) == name)?;
    let bit = expr[base.len() + 1..expr.len() - 1].parse::<i32>().ok()?;
    Some((at.0, at.1, Some(bit)))
}

/// Resolves the rows in one target: projection notes, missing pins, cell
/// differences and, between exactly resolved rows on one wire, their nets.
fn project(
    v: &View<'_>,
    secs: &[Vec<Row<'_>>; 3],
    opts: VerifyOptions,
    out: &mut Vec<Finding>,
) -> Projection {
    let mut p = Projection {
        target: v.name().to_string(),
        exact: 0,
        projected: 0,
        missing: 0,
        clock: opts.include_clock.then_some([0; 3]),
        rows: Vec::new(),
    };
    for (k, sec) in secs.iter().enumerate() {
        let clock = k != 1;
        if clock && !opts.include_clock {
            continue;
        }
        let hits: Vec<Option<Hit<'_>>> = (sec.iter())
            .map(|r| (!r.is_text()).then(|| v.resolve(r)))
            .collect();
        for (r, h) in sec.iter().zip(&hits) {
            let Some(h) = h else { continue };
            let [e, pr, mi] = h.detail.tally();
            match &mut p.clock {
                Some(c) if clock => (c[0], c[1], c[2]) = (c[0] + e, c[1] + pr, c[2] + mi),
                _ => {
                    (p.exact, p.projected, p.missing) =
                        (p.exact + e, p.projected + pr, p.missing + mi)
                }
            }
            p.rows.push(RowMatch {
                point: r.pt.point.to_string(),
                line: r.pt.line,
                clock,
                detail: h.detail,
            });
            out.extend(row_finding(v, r, h).map(|f| f.at(r.pt)));
        }
        wires(v, sec, &hits, out);
    }
    p
}

fn row_finding(v: &View<'_>, r: &Row<'_>, h: &Hit<'_>) -> Option<Finding> {
    use ResolveDetail::*;
    let (name, obj) = (v.name(), v.object(h.obj));
    let info = |message: String| Some(Finding::info(Category::Projection, name, message));
    let mut f = match h.detail {
        ExactPin => {
            let have = v.cell_type(h.obj);
            match (have, &r.pt.cell_type) {
                (Some(have), Some(want)) if plain(&have) != plain(want) => {
                    if v.knows_cell(want) {
                        let message = format!("{obj} is {have} in {name}, {want} in the report");
                        Some(Finding::error(Category::Projection, name, message))
                    } else {
                        info(format!(
                            "macro differs: {obj} is {have} in {name}, {want} in the report"
                        ))
                    }
                }
                _ => match (v, h.obj, h.pin) {
                    (View::Phys { ph, .. }, Some(Obj::Phys(PhysRef::Component(_))), Some(pin))
                        if ph.pin_nets(&obj, pin).is_empty() =>
                    {
                        info(format!("{name} wires no net to pin {pin} of {obj}"))
                    }
                    _ => None,
                },
            }
        }
        ExactNet | ExactPort | DefPinAlias | NonDesignRow => None,
        MissingPin => {
            let cell = v.cell_type(h.obj).unwrap_or_default();
            let message = format!("{obj} ({cell}) has no pin {}", h.pin.unwrap_or_default());
            Some(Finding::error(Category::Projection, name, message))
        }
        BusStripped => info(format!("only the bus {obj} matches, without the bit")),
        ProjectedOwner => info(format!("only its owner {obj} matches")),
        CrossProbedOwner => info(format!("cross-probes to its owner {obj}")),
        WrongKindNetToCell => info(format!("a (net) row only the cell {obj} owning it matches")),
        Ambiguous => info(format!("several objects are named like {obj}")),
        Unmatched => info(format!("nothing in {name} has this name")),
        DefPinAliasConflict => info(format!(
            "the DEF pin is wired to {obj} in NETS, while a net of the port's name is another net"
        )),
    }?;
    f.detail = Some(h.detail);
    Some(f)
}

/// Rows on one wire are on one net: a pin and the `(net)` rows beside it, a
/// port and the pin beside it, an output pin and the input pin after it.
/// One finding per wire, at its first row off the wire's first known net;
/// rows whose net is not known exactly, or is in another module, are skipped.
fn wires(v: &View<'_>, sec: &[Row<'_>], hits: &[Option<Hit<'_>>], out: &mut Vec<Finding>) {
    use ResolveDetail::*;
    let rows: Vec<_> = (sec.iter().zip(hits))
        .filter_map(|(r, h)| Some((r, (*h)?)))
        .collect();
    let port = |r: &Row<'_>, h: &Hit<'_>| {
        r.q.port_dir.is_some() || matches!(h.detail, ExactPort | DefPinAlias)
    };
    let wire = |(a, ha): (&Row<'_>, Hit<'_>), (b, hb): (&Row<'_>, Hit<'_>)| match (
        a.pt.is_net,
        b.pt.is_net,
    ) {
        (true, _) | (_, true) => true,
        (false, false) if ha.obj == hb.obj && ha.detail == ExactPin => false,
        (false, false) => {
            port(a, &ha)
                || port(b, &hb)
                || (v.dir(&ha) == Some(PortDir::Output) && v.dir(&hb) == Some(PortDir::Input))
        }
    };
    let mut start = 0;
    for end in 1..=rows.len() {
        if end < rows.len() && wire(rows[end - 1], rows[end]) {
            continue;
        }
        let on: Vec<_> = (rows[start..end].iter())
            .filter_map(|&(r, h)| Some((r, v.signal(r, &h)?)))
            .collect();
        let off = on.first().and_then(|&(first, s)| {
            let (r, _) = on.iter().find(|(_, t)| t.0 == s.0 && *t != s)?;
            Some((first, *r))
        });
        if let Some((a, b)) = off {
            let message = format!(
                "{} and {} are on different nets in {}",
                a.pt.point,
                b.pt.point,
                v.name()
            );
            out.push(Finding::error(Category::Connectivity, v.name(), message).at(b.pt));
        }
        start = end;
    }
}

/// Compares `a` with the reference `b`, path by path and row by row; file
/// names and line numbers are not compared.
pub fn diff_timing_reports(
    a: &TimingReport,
    a_audit: Option<&TimingAudit>,
    b: &TimingReport,
    b_audit: Option<&TimingAudit>,
    tol_override: Option<f64>,
) -> RefDiff {
    let key = |p: &TimingPath| {
        let (group, check) = (p.path_group.clone(), p.check_kind.clone());
        (
            p.startpoint.clone(),
            p.endpoint.clone(),
            group,
            p.path_type,
            check,
        )
    };
    let mut queue: HashMap<_, VecDeque<usize>> = HashMap::new();
    for (j, p) in b.paths.iter().enumerate() {
        queue.entry(key(p)).or_default().push_back(j);
    }
    let mut d = RefDiff {
        reference: b.source.to_string(),
        ..RefDiff::default()
    };
    let mut taken = vec![false; b.paths.len()];
    let err = |message: String| Finding::error(Category::Reference, "reference", message);
    for (i, p) in a.paths.iter().enumerate() {
        let n = i + 1;
        let Some(j) = queue.get_mut(&key(p)).and_then(VecDeque::pop_front) else {
            d.added.push(n);
            let message = format!("{} -> {} is not in the reference", p.startpoint, p.endpoint);
            d.findings.push(Finding {
                path: Some(n),
                ..err(message).line(p.line)
            });
            continue;
        };
        taken[j] = true;
        d.paired.push((n, j + 1));
        let (aa, ab) = (
            a_audit.and_then(|x| x.paths.get(i)),
            b_audit.and_then(|x| x.paths.get(j)),
        );
        let tol = Tol {
            audited: aa.is_some() && ab.is_some(),
            over: tol_override,
        };
        let mut found = Vec::new();
        compare_paths((p, aa), (&b.paths[j], ab), tol, &mut found, &mut d.notes, n);
        d.findings
            .extend(found.into_iter().map(|f| Finding { path: Some(n), ..f }));
    }
    for (j, p) in b.paths.iter().enumerate().filter(|(j, _)| !taken[*j]) {
        d.removed.push(j + 1);
        d.findings.push(err(format!(
            "reference path {} ({} -> {}, line {}) is missing",
            j + 1,
            p.startpoint,
            p.endpoint,
            p.line
        )));
    }
    d
}

type Side<'a> = (&'a TimingPath, Option<&'a PathAudit>);

fn compare_paths(
    (pa, aa): Side<'_>,
    (pb, ab): Side<'_>,
    tol: Tol,
    out: &mut Vec<Finding>,
    notes: &mut Vec<String>,
    n: usize,
) {
    let err = |message: String| Finding::error(Category::Reference, "reference", message);
    let (qa, qb) = (digits(aa), digits(ab));
    let sums = [
        (
            "data arrival time",
            pa.data_arrival_ns,
            pb.data_arrival_ns,
            pa.arrival_line,
        ),
        (
            "data required time",
            pa.data_required_ns,
            pb.data_required_ns,
            pa.required_line,
        ),
        ("slack", pa.slack_ns, pb.slack_ns, pa.slack_line),
    ];
    for (k, (what, x, y, line)) in sums.into_iter().enumerate() {
        if (x - y).abs() > tol.of(qa[k] + qb[k]) {
            out.push(err(format!("{what} {x:.4}, reference {y:.4}")).line(line));
        }
    }
    if pa.status != pb.status {
        let (x, y) = (status_name(pa.status), status_name(pb.status));
        out.push(err(format!("slack ({x}), reference ({y})")).line(pa.slack_line));
    }
    let (sa, sb) = (sections(pa, aa), sections(pb, ab));
    for (ra, rb) in sa.iter().zip(&sb) {
        let (steps, by_position) = align(&keys(ra), &keys(rb));
        if by_position {
            notes.push(format!(
                "path {n}: rows compared by position, too many to align"
            ));
        }
        for s in steps {
            match s {
                Step::Both(i, j) => out.extend(compare_rows(&ra[i], &rb[j], tol)),
                Step::A(i) => {
                    let message = format!("row {} is not in the reference", ra[i].pt.point);
                    out.push(err(message).at(ra[i].pt));
                }
                Step::B(j) => {
                    let r = rb[j].pt;
                    let message = format!("reference row {} (line {}) is missing", r.point, r.line);
                    out.push(Finding {
                        point: Some(r.point.to_string()),
                        ..err(message)
                    });
                }
            }
        }
    }
}

fn compare_rows(a: &Row<'_>, b: &Row<'_>, tol: Tol) -> Option<Finding> {
    let text = |v: Option<f64>| v.map_or_else(|| "none".to_string(), |v| format!("{v:.4}"));
    let num = |what: &str, x: Option<f64>, y: Option<f64>, qx: Option<f64>, qy: Option<f64>| {
        let tol = tol.of(qx.unwrap_or(0.0) + qy.unwrap_or(0.0));
        let same = match (x, y) {
            (Some(x), Some(y)) => (x - y).abs() <= tol,
            (x, y) => x.is_none() && y.is_none(),
        };
        (!same).then(|| format!("{what} {}, reference {}", text(x), text(y)))
    };
    let (pa, pb) = (a.pt, b.pt);
    let mut diffs = Vec::new();
    if pa.cell_type != pb.cell_type {
        let cell = |c: &Option<smol_str::SmolStr>| c.as_deref().unwrap_or("none").to_string();
        diffs.push(format!(
            "cell {}, reference {}",
            cell(&pa.cell_type),
            cell(&pb.cell_type)
        ));
    }
    if pa.edge != pb.edge {
        let edge = |e: Option<EdgeDir>| e.map_or("none", edge_name);
        diffs.push(format!(
            "edge {}, reference {}",
            edge(pa.edge),
            edge(pb.edge)
        ));
    }
    diffs.extend(num(
        "incr",
        pa.incr_ns,
        pb.incr_ns,
        a.q.incr_q_ns,
        b.q.incr_q_ns,
    ));
    diffs.extend(num(
        "path",
        pa.path_ns,
        pb.path_ns,
        a.q.path_q_ns,
        b.q.path_q_ns,
    ));
    (!diffs.is_empty())
        .then(|| Finding::error(Category::Reference, "reference", diffs.join("; ")).at(pa))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Both(usize, usize),
    A(usize),
    B(usize),
}

/// What aligns rows of two reports: the point read plainly, and whether it is a net.
fn keys<'a>(rows: &[Row<'a>]) -> Vec<(std::borrow::Cow<'a, str>, bool)> {
    rows.iter()
        .map(|r| (plain(&r.pt.point), r.pt.is_net))
        .collect()
}

/// Rows past this many pairs of the unequal middle are paired by position.
const ALIGN_CELLS: usize = 2_000 * 2_000;

/// Pairs equal keys of `a` and `b` in order: the common ends, then a longest
/// common subsequence of the middle, or its rows by position when the middle
/// is larger than [`ALIGN_CELLS`] (then `true`).
fn align<K: PartialEq>(a: &[K], b: &[K]) -> (Vec<Step>, bool) {
    let pre = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let suf = (a[pre..].iter().rev().zip(b[pre..].iter().rev()))
        .take_while(|(x, y)| x == y)
        .count();
    let (ma, mb) = (&a[pre..a.len() - suf], &b[pre..b.len() - suf]);
    let (n, m) = (ma.len(), mb.len());
    let mut steps: Vec<Step> = (0..pre).map(|i| Step::Both(i, i)).collect();
    let by_position = n.saturating_mul(m) > ALIGN_CELLS;
    if by_position {
        for k in 0..n.max(m) {
            steps.push(match (k < n, k < m) {
                (true, true) => Step::Both(pre + k, pre + k),
                (true, false) => Step::A(pre + k),
                _ => Step::B(pre + k),
            });
        }
    } else {
        // Longest common subsequence lengths of every pair of suffixes.
        let w = m + 1;
        let mut t = vec![0u32; (n + 1) * w];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                t[i * w + j] = if ma[i] == mb[j] {
                    t[(i + 1) * w + j + 1] + 1
                } else {
                    t[(i + 1) * w + j].max(t[i * w + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n || j < m {
            if i < n && j < m && ma[i] == mb[j] {
                steps.push(Step::Both(pre + i, pre + j));
                (i, j) = (i + 1, j + 1);
            } else if j == m || (i < n && t[(i + 1) * w + j] >= t[i * w + j + 1]) {
                steps.push(Step::A(pre + i));
                i += 1;
            } else {
                steps.push(Step::B(pre + j));
                j += 1;
            }
        }
    }
    let (ea, eb) = (a.len() - suf, b.len() - suf);
    steps.extend((0..suf).map(|k| Step::Both(ea + k, eb + k)));
    (steps, by_position)
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let severity = match self.severity {
            Severity::Error => "error",
            Severity::Info => "info",
        };
        write!(f, "{severity} {:?}", self.category)?;
        if self.line > 0 {
            write!(f, " line {}", self.line)?;
        }
        if self.target != "report" {
            write!(f, " [{}]", self.target)?;
        }
        if let Some(p) = &self.point {
            write!(f, " {p}")?;
        }
        write!(f, ": {}", self.message)
    }
}

impl fmt::Display for ReportParity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let unit = self.time_unit.as_deref().unwrap_or("ns (assumed)");
        let design = self.design.as_deref().unwrap_or("-");
        let n = self.paths.len();
        writeln!(
            f,
            "{}: {n} path(s), design {design}, time unit {unit}",
            self.source
        )?;
        for p in &self.paths {
            writeln!(
                f,
                "path {} {} -> {} ({} {}): slack ({}) {:.4} ns; {} equations checked, {} skipped",
                p.path,
                p.startpoint,
                p.endpoint,
                p.path_type,
                p.check_kind,
                p.status,
                p.slack_ns,
                p.checked,
                p.unchecked
            )?;
            for r in &p.projections {
                write!(
                    f,
                    "  {}: {} exact, {} projected, {} missing",
                    r.target, r.exact, r.projected, r.missing
                )?;
                if let Some([e, pr, m]) = r.clock {
                    write!(f, "; clock rows {e} exact, {pr} projected, {m} missing")?;
                }
                writeln!(f)?;
            }
            for x in &p.findings {
                writeln!(f, "  {x}")?;
            }
        }
        for x in &self.findings {
            writeln!(f, "{x}")?;
        }
        if let Some(r) = &self.reference {
            let (p, a, d) = (r.paired.len(), r.added.len(), r.removed.len());
            writeln!(
                f,
                "reference {}: {p} paired, {a} added, {d} removed",
                r.reference
            )?;
            for x in &r.findings {
                writeln!(f, "  {x}")?;
            }
            for note in &r.notes {
                writeln!(f, "  note: {note}")?;
            }
        }
        for note in &self.notes {
            writeln!(f, "note: {note}")?;
        }
        writeln!(f, "{} error(s), {} info", self.errors, self.infos)
    }
}
