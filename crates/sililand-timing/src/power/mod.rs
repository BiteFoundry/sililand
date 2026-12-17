//! Switching activity and power (the `A` overlay): VCD toggle counts per
//! series, SAIF toggle/duty records per hierarchical net, and
//! `report_power` totals per hierarchical instance, all in one [`ActivityMap`].
//!
//! Hierarchical names are stored with `/` between unescaped segments
//! (`tb/dut/alu_result[0]`), whatever divider and escapes the source used.

#[cfg(feature = "vcd")]
pub mod activity;
pub mod report_power;
pub mod saif;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use smol_str::SmolStr;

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
    /// `total_w` is dynamic plus leakage, not a reported total.
    pub total_derived: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ActivityMap {
    pub source: Option<ActivitySource>,
    /// The file `load_saif` / `load_report_power` read; `None` for parsed text.
    pub source_path: Option<Arc<Path>>,
    /// VCD: toggles per `VcdData.series` index, so aliases count once.
    pub series_toggles: Vec<u64>,
    /// SAIF: explicit `TC` per hierarchical net (a net without `TC` is absent).
    pub net_toggles: HashMap<SmolStr, u64>,
    /// SAIF: `T1 / (T0 + T1 + TX)` where `T0` and `T1` are given and that sum
    /// is positive (`TZ` not counted).
    pub net_duty: HashMap<SmolStr, f32>,
    /// SAIF: `IG` glitch transitions, kept apart from `TC`.
    pub net_ig: HashMap<SmolStr, u64>,
    /// `report_power`: total power per hierarchical instance, in watts.
    pub cell_power_w: HashMap<SmolStr, f64>,
    /// `report_power`: some `cell_power_w` is the sum of a row's internal,
    /// switching and leakage power, its own total being `N/A`.
    pub derived_cell_totals: bool,
    pub summary: PowerSummary,
    /// The span the activity covers (`160 ns`, `10..20 ns`).
    pub duration_label: Option<SmolStr>,
    pub max_toggles: u64,
    pub max_cell_power_w: f64,
}
