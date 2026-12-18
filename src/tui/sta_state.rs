//! The viewer's STA state: the loaded report, constraints and delays, the
//! timing path on screen, and which overlays show. It keeps names only, so
//! a `--watch` reload binds the overlays to the new design.

use super::app::{App, SchematicFocus};
use super::modals::Modal;
use super::search::contains_folded;
use crate::lab::MissionGoal;
use crate::scene::LayerId;
use crate::sta::sdc::SdcIndex;
use crate::sta::sdf::SdfIndex;
use crate::sta::{
    AnomalyKind, Category, CtsReport, Finding, OverlaySummary, PathAudit, Projection,
    SdcConstraints, SdfData, Severity, StaBundle, Target, TimingAudit, TimingPath, TimingReport,
    VerifyOptions, verify_path_parity,
};

#[derive(Debug, Clone)]
pub struct StaState {
    /// The paths of its timing report sorted worst slack first.
    pub bundle: StaBundle,
    /// The file index of each path of `bundle`'s report, in its sorted order.
    pub path_order: Vec<usize>,
    /// Index of the timing path drawn and inspected (`{` / `}`).
    pub active_path: usize,
    /// Timing path / SDF overlay shown (`t`).
    pub show_timing: bool,
    /// SDC clock and I/O delay overlay shown (`x`).
    pub show_clocks: bool,
    /// What the overlays matched on the last schematic and layout scenes.
    pub schematic_summary: Option<OverlaySummary>,
    pub layout_summary: Option<OverlaySummary>,
    /// What the timing overlay matched on Compare's Gate pane.
    pub right_summary: Option<OverlaySummary>,
    /// The report's parse audit, its paths in `path_order`; `None` for a
    /// report read without one.
    pub audit: Option<TimingAudit>,
    /// The active path checked against the designs on screen, until either
    /// changes.
    pub parity: Option<Parity>,
    /// The parity errors of each path by rank once it was checked, kept
    /// across path steps until the design or the views checked change.
    pub parity_errors: Vec<Option<usize>>,
    /// The SDC exceptions by the names they target, for the Inspector.
    pub(in crate::tui) sdc_index: Option<SdcIndex>,
    /// The SDF delays by instance and pin, for the overlays and the Inspector.
    sdf_index: Option<SdfIndex>,
}

impl StaState {
    /// Both overlays start shown when there is something to draw; the worst
    /// path comes first.
    pub fn from_bundle(mut bundle: StaBundle) -> Self {
        let path_order = bundle.timing.as_mut().map(worst_first).unwrap_or_default();
        Self {
            parity_errors: vec![None; path_order.len()],
            path_order,
            show_timing: bundle.timing.is_some() || bundle.sdf.is_some(),
            show_clocks: bundle
                .sdc
                .as_ref()
                .is_some_and(SdcConstraints::has_clock_overlay),
            sdc_index: bundle.sdc.as_ref().map(SdcIndex::new),
            sdf_index: bundle.sdf.as_ref().map(SdfIndex::new),
            bundle,
            active_path: 0,
            schematic_summary: None,
            layout_summary: None,
            right_summary: None,
            audit: None,
            parity: None,
        }
    }

    /// What the timing overlay matched on a pane's schematic.
    pub(in crate::tui) fn summary_mut(&mut self, right: bool) -> &mut Option<OverlaySummary> {
        if right {
            &mut self.right_summary
        } else {
            &mut self.schematic_summary
        }
    }

    /// The audit of the active path.
    pub fn active_audit(&self) -> Option<&PathAudit> {
        self.audit.as_ref()?.paths.get(self.active_path)
    }

    /// The active path's verdict and its colour.
    pub fn verdict(&self, p: &TimingPath) -> (String, ratatui::style::Color) {
        self.verdict_at(self.active_path, p)
    }

    /// The verdict of the path at `rank` and its colour: a slack label the
    /// parser did not know shows as printed, in yellow.
    pub fn verdict_at(&self, rank: usize, p: &TimingPath) -> (String, ratatui::style::Color) {
        use ratatui::style::Color;
        let audit = self.audit.as_ref().and_then(|a| a.paths.get(rank));
        match audit.and_then(|a| a.raw_slack_label.as_ref()) {
            Some(label) => (label.to_string(), Color::Yellow),
            None if p.is_violated() => (verdict(p).to_string(), Color::Red),
            None => (verdict(p).to_string(), Color::Green),
        }
    }

    /// The SDF delays with their index.
    pub(in crate::tui) fn sdf(&self) -> Option<(&SdfData, &SdfIndex)> {
        self.bundle.sdf.as_ref().zip(self.sdf_index.as_ref())
    }

    /// A timing report or SDF delays, which `t` shows.
    pub fn has_timing(&self) -> bool {
        self.bundle.timing.is_some() || self.bundle.sdf.is_some()
    }

    /// Clocks or I/O delays, which `x` shows.
    pub fn has_clocks(&self) -> bool {
        self.bundle
            .sdc
            .as_ref()
            .is_some_and(SdcConstraints::has_clock_overlay)
    }

    pub fn path_count(&self) -> usize {
        self.bundle.timing.as_ref().map_or(0, |t| t.paths.len())
    }

    pub fn active_timing_path(&self) -> Option<&TimingPath> {
        self.bundle.timing.as_ref()?.paths.get(self.active_path)
    }

    /// The ranks of the paths with every word of `query` in their start or
    /// end point, group, check, verdict, `#` report number or rank, ASCII
    /// case ignored; `None`, for all of them, when `query` has no words.
    pub(in crate::tui) fn path_filter(&self, query: &str) -> Option<Vec<usize>> {
        let words: Vec<String> = query
            .split_whitespace()
            .map(str::to_ascii_lowercase)
            .collect();
        if words.is_empty() {
            return None;
        }
        let paths = self.bundle.timing.as_ref().map_or(&[][..], |t| &t.paths);
        let found = (paths.iter().enumerate()).filter(|&(rank, p)| {
            let (verdict, _) = self.verdict_at(rank, p);
            let (number, place) = (format!("#{}", p.index + 1), (rank + 1).to_string());
            let fields = [
                p.startpoint.as_str(),
                p.endpoint.as_str(),
                p.path_group.as_deref().unwrap_or(""),
                p.check_kind.as_str(),
                &verdict,
                &number,
                &place,
            ];
            words
                .iter()
                .all(|w| fields.iter().any(|f| contains_folded(f, w)))
        });
        Some(found.map(|(rank, _)| rank).collect())
    }

    /// Steps `delta` paths, wrapping at either end.
    pub fn cycle_path(&mut self, delta: isize) {
        let n = self.path_count() as isize;
        if n > 0 {
            self.active_path = (self.active_path as isize + delta).rem_euclid(n) as usize;
        }
    }
}

/// The active path checked against itself and the designs on screen.
#[derive(Debug, Clone)]
pub struct Parity {
    /// How its rows resolved in each design.
    pub projections: Vec<Projection>,
    /// Its confirmed errors, each once, then the report's own parse losses.
    pub errors: Vec<Finding>,
}

impl Parity {
    /// The errors of each category: parse, math, projection, connectivity
    /// and status.
    pub fn by_category(&self) -> [usize; 5] {
        let mut n = [0; 5];
        for f in &self.errors {
            let k = match f.category {
                Category::Parse => 0,
                Category::Math => 1,
                Category::Projection | Category::Reference => 2,
                Category::Connectivity => 3,
                Category::Status => 4,
            };
            n[k] += 1;
        }
        n
    }
}

impl App {
    /// Attaches a timing report read after the viewer showed, with the clock
    /// latencies read with it, keeping the SDC and SDF here: the paths and
    /// their skew are drawn in one generation. The paths show unless `t`
    /// hid the SDF delays here.
    pub fn merge_timing_with_cts(&mut self, timing: TimingReport, cts: CtsReport) {
        self.merge_timing(timing, cts, None);
    }

    /// [`Self::merge_timing_with_cts`] with the parse audit read with them.
    pub fn merge_timing_with_audit(
        &mut self,
        timing: TimingReport,
        cts: CtsReport,
        audit: TimingAudit,
    ) {
        self.merge_timing(timing, cts, Some(audit));
    }

    fn merge_timing(
        &mut self,
        mut timing: TimingReport,
        cts: CtsReport,
        audit: Option<TimingAudit>,
    ) {
        let sta = self.sta_entry();
        if !sta.has_timing() {
            sta.show_timing = true;
        }
        sta.path_order = worst_first(&mut timing);
        sta.active_path = 0;
        sta.parity_errors = vec![None; sta.path_order.len()];
        sta.bundle.timing = Some(timing);
        sta.audit = audit.map(|a| sorted_audit(a, &sta.path_order));
        self.close_path_picker();
        self.invalidate_timing_views();
        self.redraw_slot(LayerId::TIMING_PATH);
        self.set_cts_report(cts);
        if !self.show_cts_skew {
            self.bump_overlay();
            self.requery();
        }
        self.refresh_focus(true);
    }

    /// Attaches SDC constraints read after the viewer showed, keeping the
    /// timing and SDF here; their clocks show when they have any.
    pub fn merge_sdc(&mut self, sdc: SdcConstraints) {
        let sta = self.sta_entry();
        if sta.bundle.sdc.is_none() {
            sta.show_clocks = sdc.has_clock_overlay();
        }
        sta.sdc_index = Some(SdcIndex::new(&sdc));
        sta.bundle.sdc = Some(sdc);
        self.refresh_slot(LayerId::CLOCK_TREE);
    }

    /// Attaches SDF delays read after the viewer showed, keeping the timing
    /// and SDC here. They show unless `t` hid the timing paths here.
    pub fn merge_sdf(&mut self, sdf: SdfData) {
        let sta = self.sta_entry();
        if !sta.has_timing() {
            sta.show_timing = true;
        }
        sta.sdf_index = Some(SdfIndex::new(&sdf));
        sta.bundle.sdf = Some(sdf);
        self.refresh_slot(LayerId::TIMING_PATH);
    }

    /// The parse audit of the report loaded, its paths in report order.
    pub fn set_timing_audit(&mut self, audit: TimingAudit) {
        if let Some(sta) = &mut self.sta {
            sta.audit = Some(sorted_audit(audit, &sta.path_order));
        }
        self.forget_parity();
        self.invalidate_timing_views();
    }

    /// The design, the views checked or the layout changed: no path's
    /// parity is known any more.
    pub(in crate::tui) fn forget_parity(&mut self) {
        if let Some(sta) = &mut self.sta {
            sta.parity_errors.fill(None);
        }
    }

    /// Another report: a path list of the old one closes, with the old
    /// path's raw lines.
    pub(in crate::tui) fn close_path_picker(&mut self) {
        if matches!(self.modal, Some(Modal::PathPicker { .. })) {
            self.modal = None;
        }
        self.preview = None;
    }

    /// After the view, path, level or report changed: what the timing
    /// overlay matched on panes no longer shown, and the parity, are stale.
    pub(in crate::tui) fn invalidate_timing_views(&mut self) {
        let shown = [
            self.schematic_shown(false),
            self.layout_shown(),
            self.schematic_shown(true) && self.is_gate_pane(true),
        ];
        let Some(sta) = &mut self.sta else { return };
        for (on, summary) in shown.into_iter().zip([
            &mut sta.schematic_summary,
            &mut sta.layout_summary,
            &mut sta.right_summary,
        ]) {
            if !on {
                *summary = None;
            }
        }
        sta.parity = None;
        self.preview = None;
        self.bump_inspector_overlay();
    }

    /// The active path's [`Parity`], checked now when the cache is empty.
    pub(in crate::tui) fn ensure_parity(&mut self) {
        let Some(sta) = self.sta.as_ref().filter(|s| s.parity.is_none()) else {
            return;
        };
        let Some(path) = sta.active_timing_path() else {
            return;
        };
        let mut targets = Vec::new();
        for right in [false, true] {
            if self.schematic_shown(right) {
                let (design, top) = match &self.compare {
                    Some(c) if self.is_gate_pane(right) => (&c.design, c.top),
                    _ => (self.rtl(), self.top),
                };
                // Named for the pane, as the Inspector's `Matched` rows are.
                let name = if right { "gate" } else { "schematic" };
                targets.push(Target::Design { name, design, top });
            }
        }
        if let Some(phys) = self.layout.phys.as_ref().filter(|_| self.layout_shown()) {
            targets.push(Target::Layout {
                name: "layout",
                phys,
            });
        }
        let audit = sta.active_audit();
        let checked = verify_path_parity(path, audit, &targets, VerifyOptions::default());
        let mut errors: Vec<Finding> = Vec::new();
        let same = |a: &Finding, b: &Finding| {
            (a.category, a.line, &a.point, &a.message) == (b.category, b.line, &b.point, &b.message)
        };
        for f in checked.findings {
            if f.severity == Severity::Error && !errors.iter().any(|e| same(e, &f)) {
                errors.push(f);
            }
        }
        // Parse losses of this path's block or of none, once each.
        let block = audit.map(|a| a.source_block_index);
        for a in sta.audit.iter().flat_map(|a| &a.anomalies) {
            let message = match a.kind {
                AnomalyKind::DroppedBlock => {
                    "a Startpoint block without its slack, arrival or required row was dropped"
                }
                AnomalyKind::MissingEndpoint => "a path without its Endpoint",
                AnomalyKind::UnknownTimeUnit => "the report's time unit is unknown",
                _ => continue,
            };
            if a.source_block_index.is_none() || a.source_block_index == block {
                errors.push(Finding {
                    severity: Severity::Error,
                    category: Category::Parse,
                    path: None,
                    line: a.line,
                    target: "report".to_string(),
                    point: None,
                    detail: None,
                    message: message.to_string(),
                });
            }
        }
        let parity = Parity {
            projections: checked.projections,
            errors,
        };
        if let Some(sta) = &mut self.sta {
            if let Some(n) = sta.parity_errors.get_mut(sta.active_path) {
                *n = Some(parity.errors.len());
            }
            sta.parity = Some(parity);
        }
    }

    /// The STA state, empty until its first file comes in.
    fn sta_entry(&mut self) -> &mut StaState {
        (self.sta).get_or_insert_with(|| StaState::from_bundle(StaBundle::default()))
    }

    /// `t` and the TimingPath layer key: shows or hides the timing overlay.
    pub(super) fn toggle_timing_overlay(&mut self) {
        if let Some(sta) = &mut self.sta {
            sta.show_timing = !sta.show_timing;
            let show = sta.show_timing;
            self.status = format!("Timing overlay: {}", shown(show));
            self.mark_mission(MissionGoal::ToggleTiming);
            self.show_overlay(LayerId::TIMING_PATH, show);
        }
    }

    /// `x` and the ClockTree layer key: shows or hides the SDC clock overlay.
    pub(super) fn toggle_clock_overlay(&mut self) {
        if let Some(sta) = &mut self.sta {
            sta.show_clocks = !sta.show_clocks;
            let show = sta.show_clocks;
            self.status = format!("Clock overlay: {}", shown(show));
            self.mark_mission(MissionGoal::ToggleClock);
            self.show_overlay(LayerId::CLOCK_TREE, show);
        }
    }

    /// `{` / `}`: the previous or next timing path, shown.
    pub(super) fn cycle_timing_path(&mut self, delta: isize) {
        let Some(sta) = &mut self.sta else { return };
        sta.cycle_path(delta);
        let rank = sta.active_path;
        self.select_timing_path(rank);
    }

    /// The timing path at `rank`, worst first, shown.
    pub(super) fn select_timing_path(&mut self, rank: usize) {
        let Some(sta) = &mut self.sta else { return };
        sta.active_path = rank;
        sta.show_timing = true;
        if let Some(p) = sta.active_timing_path() {
            self.status = format!(
                "Timing path {}/{}: {} → {}, slack {:.3} ns {}",
                sta.active_path + 1,
                sta.path_count(),
                p.startpoint,
                p.endpoint,
                p.slack_ns,
                sta.verdict(p).0
            );
            self.mark_mission(MissionGoal::StepStaPath);
        }
        // The path drawn and the skew along it.
        self.invalidate_timing_views();
        self.bump_overlay();
        // A Path focus lays the new path out, on the schematic panes alone.
        if matches!(self.schematic_focus, SchematicFocus::Path { .. }) {
            self.refocus();
        } else {
            self.redraw_slot(LayerId::TIMING_PATH);
            self.redraw_slot(LayerId::CLOCK_SKEW);
        }
        self.requery();
    }
}

/// `audit` with its paths in `order`, as [`worst_first`] sorted the report's.
fn sorted_audit(mut audit: TimingAudit, order: &[usize]) -> TimingAudit {
    let mut paths: Vec<Option<PathAudit>> = std::mem::take(&mut audit.paths)
        .into_iter()
        .map(Some)
        .collect();
    audit.paths = (order.iter())
        .map(|&i| paths.get_mut(i).and_then(Option::take).unwrap_or_default())
        .collect();
    audit
}

/// Sorts `timing`'s paths by slack, the worst first and ties in file order;
/// returns the file index of each.
fn worst_first(timing: &mut TimingReport) -> Vec<usize> {
    let mut paths: Vec<(usize, TimingPath)> = std::mem::take(&mut timing.paths)
        .into_iter()
        .enumerate()
        .collect();
    paths.sort_by(|a, b| a.1.slack_ns.total_cmp(&b.1.slack_ns));
    let order;
    (order, timing.paths) = paths.into_iter().unzip();
    order
}

fn verdict(path: &TimingPath) -> &'static str {
    if path.is_violated() {
        "VIOLATED"
    } else {
        "MET"
    }
}

fn shown(on: bool) -> &'static str {
    if on { "shown" } else { "hidden" }
}
