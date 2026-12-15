//! Switching activity and power (the `A` overlay): VCD toggle counts per
//! series, SAIF toggle/duty records per hierarchical net, and
//! `report_power` totals per hierarchical instance, all in one [`ActivityMap`].
//!
//! Hierarchical names are stored with `/` between unescaped segments
//! (`tb/dut/alu_result[0]`), whatever divider and escapes the source used.

pub mod activity;
pub mod overlay;
pub mod report_power;
pub mod saif;

use std::collections::HashMap;

use smol_str::SmolStr;

use crate::phys::cross_probe::{cuts, unescape_def};

pub use overlay::{
    apply_layout_activity_overlay, apply_schematic_activity_overlay, strip_activity_overlay,
};
pub use report_power::{load_report_power, parse_report_power};
pub use saif::{load_saif, parse_saif};

/// Where an [`ActivityMap`] came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivitySource {
    ReportPower,
    Saif,
    Vcd,
}

/// Design power summary, each field only when the report gave it (watts).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PowerSummary {
    pub internal_w: Option<f64>,
    pub switching_w: Option<f64>,
    pub leakage_w: Option<f64>,
    pub total_w: Option<f64>,
}

#[derive(Debug, Clone, Default)]
pub struct ActivityMap {
    pub source: Option<ActivitySource>,
    /// VCD: toggles per `VcdData.series` index, so aliases count once.
    pub series_toggles: Vec<u64>,
    /// SAIF: explicit `TC` per hierarchical net (a net without `TC` is absent).
    pub net_toggles: HashMap<SmolStr, u64>,
    /// SAIF: `T1 / (T0 + T1 + TX)` where that sum is positive (`TZ` not counted).
    pub net_duty: HashMap<SmolStr, f32>,
    /// SAIF: `IG` glitch transitions, kept apart from `TC`.
    pub net_ig: HashMap<SmolStr, u64>,
    /// `report_power`: total power per hierarchical instance, in watts.
    pub cell_power_w: HashMap<SmolStr, f64>,
    pub summary: PowerSummary,
    /// The span the activity covers (`160 ns`, `10..20 ns`).
    pub duration_label: Option<SmolStr>,
    pub max_toggles: u64,
    pub max_cell_power_w: f64,
}

/// `name` split at the dividers no backslash escapes, each segment unescaped
/// once, joined with `/`.
pub(crate) fn hier_name(name: &str, divider: char) -> String {
    let name = name.trim();
    let mut out = String::with_capacity(name.len());
    let mut start = 0;
    for cut in cuts(name, divider).chain([name.len()]) {
        if start > 0 {
            out.push('/');
        }
        out.push_str(&unescape_def(&name[start..cut]));
        start = cut + divider.len_utf8();
    }
    out
}
