//! The viewer's STA state: the loaded report, constraints and delays, the
//! timing path on screen, and which overlays show. It keeps names only, so
//! a `--watch` reload binds the overlays to the new design.

use super::app::App;
use crate::lab::MissionGoal;
use crate::scene::LayerId;
use crate::sta::sdc::SdcIndex;
use crate::sta::sdf::SdfIndex;
use crate::sta::{
    CtsReport, OverlaySummary, SdcConstraints, SdfData, StaBundle, TimingPath, TimingReport,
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

    /// Steps `delta` paths, wrapping at either end.
    pub fn cycle_path(&mut self, delta: isize) {
        let n = self.path_count() as isize;
        if n > 0 {
            self.active_path = (self.active_path as isize + delta).rem_euclid(n) as usize;
        }
    }
}

impl App {
    /// Attaches a timing report read after the viewer showed, with the clock
    /// latencies read with it, keeping the SDC and SDF here: the paths and
    /// their skew are drawn in one generation. The paths show unless `t`
    /// hid the SDF delays here.
    pub fn merge_timing_with_cts(&mut self, mut timing: TimingReport, cts: CtsReport) {
        let sta = self.sta_entry();
        if !sta.has_timing() {
            sta.show_timing = true;
        }
        sta.path_order = worst_first(&mut timing);
        sta.active_path = 0;
        sta.bundle.timing = Some(timing);
        self.redraw_slot(LayerId::TIMING_PATH);
        self.set_cts_report(cts);
        if !self.show_cts_skew {
            self.bump_overlay();
            self.requery();
        }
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
        sta.show_timing = true;
        if let Some(p) = sta.active_timing_path() {
            self.status = format!(
                "Timing path {}/{}: {} → {}, slack {:.3} ns {}",
                sta.active_path + 1,
                sta.path_count(),
                p.startpoint,
                p.endpoint,
                p.slack_ns,
                verdict(p)
            );
            self.mark_mission(MissionGoal::StepStaPath);
        }
        // The path drawn and the skew along it.
        self.bump_overlay();
        self.redraw_slot(LayerId::TIMING_PATH);
        self.redraw_slot(LayerId::CLOCK_SKEW);
        self.requery();
    }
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

pub(super) fn verdict(path: &TimingPath) -> &'static str {
    if path.is_violated() {
        "VIOLATED"
    } else {
        "MET"
    }
}

fn shown(on: bool) -> &'static str {
    if on { "shown" } else { "hidden" }
}
