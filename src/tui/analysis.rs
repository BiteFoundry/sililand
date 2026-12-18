//! Analysis overlays drawn beside STA, each on its own layer whether or not
//! a timing report is loaded: the GCell routing congestion map (`C`),
//! switching activity and power (`A`), and CTS clock skew (`Y`).

use std::collections::HashMap;

use ratatui::style::Stylize;
use ratatui::text::Line;
use smol_str::SmolStr;

use super::app::App;
use super::view::{MUTED, field, heading};
use crate::ir::{DesignRef, HierarchyPath};
use crate::phys::congestion::CONGESTION_SCOPE;
use crate::phys::{CongestionMap, apply_congestion_overlay_clean};
use crate::power::overlay::{
    apply_layout_activity_overlay_clean, apply_schematic_activity_overlay_clean,
};
use crate::power::{ActivityMap, ActivitySource};
use crate::scene::{Layer, LayerId, Scene};
use crate::sta::{CtsReport, apply_cts_to_schematic_clean};

/// The activity source `A` draws; it cycles Off, Power, SAIF, VCD past the
/// sources not loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ActivityMode {
    #[default]
    Off,
    Power,
    Saif,
    Vcd,
}

impl ActivityMode {
    const CYCLE: [Self; 4] = [Self::Off, Self::Power, Self::Saif, Self::Vcd];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::Power => "Power",
            Self::Saif => "SAIF",
            Self::Vcd => "VCD",
        }
    }
}

/// What the viewer draws beside [`super::ViewerOptions`]: `--power` and
/// `--saif` activity, and the clock latencies of `--timing`.
#[derive(Debug, Default)]
pub struct ViewerAnalysis {
    pub saif: Option<ActivityMap>,
    pub power: Option<ActivityMap>,
    pub cts: Option<CtsReport>,
}

/// What VCD activity was counted over: the dump's generation, the links'
/// generation, the waveform window, and the dump's timestamps and series.
pub(super) type VcdActivityKey = (u64, u64, u64, u64, usize, usize);

impl App {
    /// Attaches SAIF or `report_power` activity, replacing only the slot of
    /// its source; `A` draws it, at once while it shows that source.
    pub fn set_activity(&mut self, map: ActivityMap) {
        let mode = match map.source {
            Some(ActivitySource::ReportPower) => {
                self.activity_power = Some(map);
                ActivityMode::Power
            }
            Some(ActivitySource::Saif) => {
                self.activity_saif = Some(map);
                ActivityMode::Saif
            }
            Some(ActivitySource::Vcd) | None => return,
        };
        if self.activity_mode == mode {
            self.refresh_slot(LayerId::ACTIVITY_POWER);
        }
    }

    /// Attaches the clock latencies of a timing report; `Y` draws their skew.
    /// Hidden, only the skew layer is listed again. The skew of each path
    /// follows it to its place among the STA paths sorted worst first.
    pub fn set_cts_report(&mut self, mut cts: CtsReport) {
        if let Some(sta) = &self.sta
            && sta.path_order.len() == cts.path_skews.len()
        {
            let mut raw = std::mem::take(&mut cts.path_skews);
            cts.path_skews = (sta.path_order.iter()).map(|&i| raw[i].take()).collect();
        }
        self.cts = Some(cts);
        if self.show_cts_skew {
            self.refresh_slot(LayerId::CLOCK_SKEW);
        } else {
            self.redraw_slot(LayerId::CLOCK_SKEW);
        }
    }

    /// Attaches each part of `analysis` given.
    pub fn apply_analysis(&mut self, analysis: ViewerAnalysis) {
        let ViewerAnalysis { saif, power, cts } = analysis;
        for map in [saif, power].into_iter().flatten() {
            self.set_activity(map);
        }
        if let Some(cts) = cts {
            self.set_cts_report(cts);
        }
    }

    pub fn activity_mode(&self) -> ActivityMode {
        self.activity_mode
    }

    pub fn show_congestion(&self) -> bool {
        self.show_congestion
    }

    pub fn show_cts_skew(&self) -> bool {
        self.show_cts_skew
    }

    pub fn cts_report(&self) -> Option<&CtsReport> {
        self.cts.as_ref()
    }

    /// The activity drawn; `None` while `A` is off.
    pub fn activity(&self) -> Option<&ActivityMap> {
        match self.activity_mode {
            ActivityMode::Off => None,
            ActivityMode::Power => self.activity_power.as_ref(),
            ActivityMode::Saif => self.activity_saif.as_ref(),
            ActivityMode::Vcd => self.activity_vcd_cache.as_ref().map(|(_, m)| m),
        }
    }

    /// The congestion map of the layers shown, while `C` shows it.
    pub fn congestion(&self) -> Option<&CongestionMap> {
        let (built, map) = self.congestion.as_ref().filter(|_| self.show_congestion)?;
        map.as_ref().filter(|_| *built == self.layout.overview_gen)
    }

    fn activity_loaded(&self, mode: ActivityMode) -> bool {
        match mode {
            ActivityMode::Off => true,
            ActivityMode::Power => self.activity_power.is_some(),
            ActivityMode::Saif => self.activity_saif.is_some(),
            ActivityMode::Vcd => self.vcd.is_some(),
        }
    }

    fn active_path(&self) -> usize {
        self.sta.as_ref().map_or(0, |s| s.active_path)
    }

    /// `C`: shows or hides the GCell congestion map of the visible metal.
    pub(super) fn toggle_congestion(&mut self) {
        self.show_congestion = !self.show_congestion;
        self.ensure_congestion();
        // Only a layout draws the map.
        self.bump_overlay();
        self.requery();
        self.status = match (self.show_congestion, self.congestion()) {
            (false, _) => "Congestion: OFF".into(),
            (true, Some(m)) => format!(
                "Congestion: ON (max {}% rel. density, {} GCells above median)",
                m.max_util_pct, m.above_median_cells
            ),
            (true, None) => "Congestion: ON (no visible routing metal)".into(),
        };
    }

    /// `A`: the next activity source loaded after the one drawn.
    pub(super) fn cycle_activity(&mut self) {
        let cycle = ActivityMode::CYCLE;
        let at = cycle.iter().position(|m| *m == self.activity_mode);
        let next = (1..=cycle.len())
            .map(|i| cycle[(at.unwrap_or(0) + i) % cycle.len()])
            .find(|m| self.activity_loaded(*m))
            .unwrap_or_default();
        if next == ActivityMode::Off && self.activity_mode == ActivityMode::Off {
            self.status = "Activity: nothing loaded (--power, --saif or --vcd)".into();
            return;
        }
        self.activity_mode = next;
        self.ensure_vcd_activity();
        self.refresh_slot(LayerId::ACTIVITY_POWER);
        let label = match next {
            ActivityMode::Vcd if self.sandbox.is_some() => "Sim",
            _ => next.label(),
        };
        self.status = match self.activity() {
            None => format!("Activity: {label}"),
            Some(map) if next == ActivityMode::Power => match map.summary.total_w {
                Some(w) if map.summary.total_derived => {
                    format!("Activity: {label} ({} derived)", watts(w))
                }
                Some(w) => format!("Activity: {label} ({})", watts(w)),
                None => format!("Activity: {label} (no total in the report)"),
            },
            Some(map) => format!("Activity: {label} (max {} toggles)", map.max_toggles),
        };
    }

    /// `Y`: shows or hides the clock skew of the timing report's latencies.
    pub(super) fn toggle_cts_skew(&mut self) {
        if self.cts.is_none() {
            self.status = "CTS skew: needs clock latencies from --timing".into();
            return;
        }
        self.show_cts_skew = !self.show_cts_skew;
        self.refresh_slot(LayerId::CLOCK_SKEW);
        let domain = (self.cts.as_ref()).and_then(|c| c.domain_for(self.active_path()));
        self.status = match (self.show_cts_skew, domain) {
            (false, _) => "CTS skew: OFF".into(),
            (true, None) => "CTS skew: ON (no clock in the report)".into(),
            (true, Some(d)) if d.is_ideal => format!("CTS skew: ON ({} ideal clock)", d.clock),
            (true, Some(d)) => match d.observed_skew_ns {
                Some(s) => format!("CTS skew: ON ({} skew {s:.3} ns observed)", d.clock),
                None => format!("CTS skew: ON ({})", d.clock),
            },
        };
    }

    /// Builds the congestion map once per set of visible layers
    /// (`overview_gen`), only while it shows.
    pub(super) fn ensure_congestion(&mut self) {
        let generation = self.layout.overview_gen;
        if self.show_congestion
            && self
                .congestion
                .as_ref()
                .is_none_or(|(g, _)| *g != generation)
        {
            let map = self.layout.phys.as_ref().and_then(CongestionMap::build);
            self.congestion = Some((generation, map));
        }
    }

    /// The VCD's values changed (a new dump, a sandbox step): its activity is
    /// counted again when next drawn.
    pub(super) fn bump_vcd_gen(&mut self) {
        self.vcd_gen = self.vcd_gen.wrapping_add(1);
    }

    fn vcd_activity_key(&self) -> Option<VcdActivityKey> {
        let vcd = self.vcd.as_ref()?;
        let data = &vcd.data;
        Some((
            self.vcd_gen,
            vcd.link_gen,
            vcd.view_start,
            vcd.view_end,
            data.timestamps().len(),
            data.series_count(),
        ))
    }

    /// Whether `A` shows VCD activity counted over other data or another
    /// window than the waveform's.
    pub(super) fn vcd_activity_stale(&self) -> bool {
        self.activity_mode == ActivityMode::Vcd
            && self.activity_vcd_cache.as_ref().map(|(k, _)| *k) != self.vcd_activity_key()
    }

    /// Counts the toggles of the series the RTL and Gate links match over
    /// the waveform window when `A` shows VCD and the count is stale.
    pub(super) fn ensure_vcd_activity(&mut self) {
        if !self.vcd_activity_stale() {
            return;
        }
        let key = self.vcd_activity_key();
        self.activity_vcd_cache = (self.vcd.as_ref()).zip(key).map(|(vcd, key)| {
            let window = Some((vcd.view_start, vcd.view_end));
            let linked = (vcd.rtl_link.matched.iter()).chain(&vcd.gate_link.matched);
            let series = linked.map(|m| m.series);
            (
                key,
                ActivityMap::from_vcd_filtered(&vcd.data, window, series),
            )
        });
    }

    /// The activity of `A` on a pane's schematic.
    pub(super) fn schematic_activity(&self, scene: &mut Scene, right: bool) {
        if self.design.is_none() {
            return;
        }
        let gate = self.is_gate_pane(right);
        let (design, module) = self.design_of(gate);
        let scope = if gate {
            String::new()
        } else {
            self.path_names('/')
        };
        let link = self.vcd.as_ref().map(|v| v.link(gate));
        apply_schematic_activity_overlay_clean(
            scene,
            self.activity(),
            design,
            module,
            &scope,
            link,
        );
    }

    /// The clock skew of `Y` on a pane's schematic. Hidden, only its layer
    /// is there, for its number key: `Y` draws it when it shows.
    pub(super) fn schematic_cts(&self, scene: &mut Scene, right: bool) {
        let Some(cts) = self.cts.as_ref().filter(|_| self.design.is_some()) else {
            return;
        };
        if !self.show_cts_skew {
            scene.layers.push(Layer::clock_skew(false));
            return;
        }
        let gate = self.is_gate_pane(right);
        let (design, module) = self.design_of(gate);
        let top = HierarchyPath::default();
        let path = if gate { &top } else { &self.path };
        apply_cts_to_schematic_clean(
            scene,
            design,
            module,
            path,
            Some(cts),
            self.active_path(),
            true,
        );
    }

    /// The congestion map of `C` and the activity of `A` on a layout scene,
    /// under its DRC markers; the clock skew of `Y` is drawn with the STA
    /// overlays.
    pub(super) fn layout_analysis(&self, scene: &mut Scene) {
        if let Some(map) = self.congestion() {
            apply_congestion_overlay_clean(scene, map);
        }
        let Some(phys) = &self.layout.phys else {
            return;
        };
        let xprobe = self.layout.xprobe.as_ref();
        let link = self.vcd.as_ref().map(|v| &v.rtl_link);
        apply_layout_activity_overlay_clean(scene, self.activity(), phys, xprobe, link);
    }

    /// The Inspector's congestion, activity and clock skew readouts, each
    /// while its overlay shows.
    pub(super) fn analysis_lines(&self) -> Vec<Line<'static>> {
        let mut out = Vec::new();
        if self.show_congestion && self.layout.phys.is_some() {
            out.extend([Line::default(), heading("Congestion", "GCell metal")]);
            match self.congestion() {
                Some(m) => {
                    out.push(field("Max", format!("{}%", m.max_util_pct)));
                    out.push(field(
                        "Hot",
                        format!("{} GCells above median", m.above_median_cells),
                    ));
                    let hot: Vec<String> = (m.hotspots.iter().take(3))
                        .map(|&(x, y, p)| format!("({x}, {y}) {p}%"))
                        .collect();
                    if !hot.is_empty() {
                        out.push(field("Hotspots", hot.join(", ")));
                    }
                }
                None => out.push(Line::from("No visible routing metal").fg(MUTED)),
            }
            out.push(Line::from(CONGESTION_SCOPE).fg(MUTED));
        }
        if let Some(map) = self.activity() {
            out.extend(self.activity_lines(map));
        }
        if let Some(cts) = self.cts.as_ref().filter(|_| self.show_cts_skew) {
            out.extend(self.cts_lines(cts));
        }
        out
    }

    fn activity_lines(&self, map: &ActivityMap) -> Vec<Line<'static>> {
        let power = map.source == Some(ActivitySource::ReportPower);
        let source = match map.source {
            Some(ActivitySource::ReportPower) => "report_power",
            Some(ActivitySource::Saif) => "SAIF",
            Some(ActivitySource::Vcd) | None if self.sandbox.is_some() => "Sandbox VCD (ideal)",
            Some(ActivitySource::Vcd) | None => "VCD",
        };
        let mut out = vec![Line::default(), heading("Activity", source)];
        if let Some(span) = &map.duration_label {
            out.push(field("Span", span.to_string()));
        }
        if power {
            let s = &map.summary;
            let parts = [
                ("Internal", s.internal_w),
                ("Switching", s.switching_w),
                ("Leakage", s.leakage_w),
                ("Total", s.total_w),
            ];
            for (name, w) in parts {
                let derived = name == "Total" && s.total_derived;
                let note = if derived { " (derived)" } else { "" };
                out.extend(w.map(|w| field(name, format!("{}{note}", watts(w)))));
            }
            if map.derived_cell_totals {
                out.push(Line::from("Cell totals: Int+Sw+Leak sums").fg(MUTED));
            }
        } else {
            out.push(field("Max TC", map.max_toggles.to_string()));
        }
        out.extend(self.selected_activity(map));
        out
    }

    /// The selected net's toggles and duty, or the selected cell's power.
    fn selected_activity(&self, map: &ActivityMap) -> Vec<Line<'static>> {
        let Some(sel) = self.selected else {
            return Vec::new();
        };
        let gate = self.inspect_gate();
        let Some(name) = self.activity_name(sel, gate) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if matches!(sel, DesignRef::Instance(..)) {
            match lookup(&map.cell_power_w, &name) {
                Some(w) => out.push(field("Power", watts(*w))),
                None if map.source == Some(ActivitySource::ReportPower) => {
                    out.push(Line::from(format!("{name}: not in the report")).fg(MUTED));
                }
                None => {}
            }
            return out;
        }
        let series = (self.vcd.as_ref()).and_then(|v| {
            let link = v.link(gate);
            let at = *link.by_ref.get(&sel)?;
            Some(link.matched.get(at)?.series.index())
        });
        let toggles = match map.source {
            Some(ActivitySource::Vcd) => series.and_then(|i| map.series_toggles.get(i)),
            _ => lookup(&map.net_toggles, &name),
        };
        match toggles {
            Some(tc) => out.push(field("TC", format!("{tc} ({name})"))),
            None => out.push(Line::from(format!("{name}: no toggles recorded")).fg(MUTED)),
        }
        if let Some(duty) = lookup(&map.net_duty, &name) {
            let of = if map.source == Some(ActivitySource::Saif) {
                " (T0+T1+TX)"
            } else {
                ""
            };
            out.push(field("Duty", format!("{:.1}% high{of}", duty * 100.0)));
        }
        if let Some(ig) = lookup(&map.net_ig, &name) {
            out.push(field("IG", ig.to_string()));
        }
        out
    }

    /// The hierarchical name activity tables key `sel` by.
    fn activity_name(&self, sel: DesignRef, gate: bool) -> Option<String> {
        if let DesignRef::PhysicalNet(id) = sel {
            return Some(self.layout.phys.as_ref()?.net(id)?.net_name.to_string());
        }
        self.design.as_ref()?;
        let (design, shown) = self.design_of(gate);
        let (m, local) = match sel {
            DesignRef::Net(m, id) => (m, &design.module(m).net(id).name),
            DesignRef::Port(m, id) => (m, &design.module(m).port(id).name),
            DesignRef::Instance(m, id) => (m, &design.module(m).instance(id).name),
            _ => return None,
        };
        Some(if gate || m != shown || self.path.0.is_empty() {
            local.to_string()
        } else {
            format!("{}/{local}", self.path_names('/'))
        })
    }

    fn cts_lines(&self, cts: &CtsReport) -> Vec<Line<'static>> {
        let active = self.active_path();
        let Some(d) = cts.domain_for(active) else {
            return vec![
                Line::default(),
                heading("CTS", "skew"),
                Line::from("No clock latencies in the report").fg(MUTED),
            ];
        };
        let mut out = vec![Line::default(), heading("CTS", &d.clock)];
        if d.is_ideal {
            out.push(
                Line::from(
                    "ideal clock (PrimeTime -path_type / OpenSTA -format full_clock_expanded)",
                )
                .fg(MUTED),
            );
            return out;
        }
        if d.sinks.len() >= 2 {
            let (lo, hi) = d.span();
            out.push(field(
                "Latency",
                format!("{lo:.3}..{hi:.3} ns, {} sinks", d.sinks.len()),
            ));
            if let Some(s) = d.observed_skew_ns {
                out.push(field("Skew", format!("{s:.3} ns observed")));
            }
        }
        if let Some(p) = cts.path_skews.get(active).and_then(Option::as_ref) {
            out.push(field(
                "Launch",
                format!("{} {:.3} ns", p.launch_pin, p.launch_latency_ns),
            ));
            out.push(field(
                "Capture",
                format!("{} {:.3} ns", p.capture_pin, p.capture_latency_ns),
            ));
            let hint = p.hint.map(|h| format!(" ({h})")).unwrap_or_default();
            out.push(field(
                "Path skew",
                format!("{:+.3} ns{hint}", p.signed_skew_ns),
            ));
        }
        out
    }
}

/// The overlays of a schematic in the order it draws them, after its own
/// layers; activity, clock skew and the SPICE cut come last, so a redrawn
/// cone keeps its number key.
pub(super) const OVERLAY_SLOTS: [LayerId; 8] = [
    LayerId::PARASITIC_RC,
    LayerId::CLOCK_TREE,
    LayerId::WAVEFORM,
    LayerId::TIMING_PATH,
    LayerId::LOGIC_CONE,
    LayerId::ACTIVITY_POWER,
    LayerId::CLOCK_SKEW,
    LayerId::SPICE_CUT,
];

/// Puts the layers and items of a scene with a redrawn overlay back in the
/// order a whole redraw gives: its own first, as they were, then each
/// overlay in [`OVERLAY_SLOTS`] order, DRC markers last; ties keep their order.
pub(super) fn order_overlays(scene: &mut Scene) {
    scene.layers.sort_by_key(|l| overlay_rank(l.id));
    scene.items.sort_by_key(|it| overlay_rank(it.layer));
}

/// Where layer `id` comes in [`order_overlays`]' order: 0 for a scene's own.
pub(super) fn overlay_rank(id: LayerId) -> usize {
    match OVERLAY_SLOTS.iter().position(|s| *s == id) {
        Some(at) => at + 1,
        None if id == LayerId::DRC_MARKERS => OVERLAY_SLOTS.len() + 1,
        None => 0,
    }
}

/// `name` in `table`, else the first key in order naming it below a scope.
fn lookup<'a, V>(table: &'a HashMap<SmolStr, V>, name: &str) -> Option<&'a V> {
    table.get(name).or_else(|| {
        let tail = format!("/{name}");
        (table.iter())
            .filter(|(k, _)| k.ends_with(&tail))
            .min_by(|a, b| a.0.cmp(b.0))
            .map(|(_, v)| v)
    })
}

/// Watts in W, mW, uW or nW.
fn watts(w: f64) -> String {
    let a = w.abs();
    let (v, unit) = if a >= 1.0 {
        (w, "W")
    } else if a >= 1e-3 {
        (w * 1e3, "mW")
    } else if a >= 1e-6 {
        (w * 1e6, "uW")
    } else {
        (w * 1e9, "nW")
    };
    format!("{v:.3} {unit}")
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::ir::Design;
    use crate::vcd::{LogicVal, VcdData, VcdDesignLink};
    use crate::verilog::{ParseOptions, parse_verilog};

    fn counter() -> Design {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/verilog/01_counter.v");
        let opts = ParseOptions {
            paths: vec![path],
            ..Default::default()
        };
        parse_verilog(&opts).unwrap()
    }

    /// `clk` of `counter` toggling every 10 ns and `noise` outside it every 1 ns.
    fn dump() -> VcdData {
        let mut data = VcdData::default();
        let counter = data.add_scope_path(&["counter"]);
        let clk = data.add_signal(counter, "clk".into(), None, 1, None);
        let other = data.add_scope_path(&["tb_noise"]);
        let noise = data.add_signal(other, "noise".into(), None, 1, None);
        for t in 0..=100u64 {
            data.push_time(t);
            let bit = |b: bool| LogicVal::scalar(if b { '1' } else { '0' });
            data.push_change(noise, bit(t % 2 == 1));
            if t % 10 == 0 {
                data.push_change(clk, bit(t % 20 == 10));
            }
        }
        data
    }

    #[test]
    fn vcd_activity_counts_linked_series_and_keys_on_links_not_the_cursor() {
        let mut app = App::new(counter());
        app.set_vcd(dump());
        app.activity_mode = ActivityMode::Vcd;
        app.ensure_vcd_activity();
        let map = app.activity().unwrap();
        assert_eq!(
            map.series_toggles,
            [10, 0],
            "the unlinked series is not counted"
        );
        assert_eq!(map.max_toggles, 10);
        let key = app.vcd_activity_key();

        // Moving the cursor or matching the same links again keeps the count.
        app.vcd.as_mut().unwrap().step(3);
        app.relink_vcd();
        assert_eq!(app.vcd_activity_key(), key);
        assert!(!app.vcd_activity_stale());

        // Other links are another generation.
        app.vcd.as_mut().unwrap().rtl_link = VcdDesignLink::default();
        app.relink_vcd();
        assert_ne!(app.vcd_activity_key(), key);
        assert!(app.vcd_activity_stale());
    }

    #[test]
    fn analysis_read_while_hidden_draws_nothing_shown() {
        let mut app = App::new(counter());
        let shown = app.overlay_gen;
        let saif = ActivityMap {
            source: Some(ActivitySource::Saif),
            ..ActivityMap::default()
        };
        app.set_activity(saif.clone());
        app.set_cts_report(CtsReport::default());
        assert_eq!(app.overlay_gen, shown, "A is off and the skew hidden");
        assert!(app.activity_saif.is_some() && app.cts.is_some());

        // Showing them, the same files draw again.
        app.activity_mode = ActivityMode::Saif;
        app.set_activity(saif);
        assert_ne!(app.overlay_gen, shown);
        let shown = app.overlay_gen;
        app.show_cts_skew = true;
        app.set_cts_report(CtsReport::default());
        assert_ne!(app.overlay_gen, shown);
    }
}
