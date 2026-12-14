//! Synopsys PrimeTime / DC / ICC2 `report_timing` and OpenSTA
//! `report_checks -format full` timing path parser.

use std::path::Path;

use anyhow::{Result, bail};
use smol_str::SmolStr;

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

    /// Separates cell vs net delay totals when the report contains separable
    /// net arcs (explicit `(net)` rows with numeric `incr_ns`, or input-to-output
    /// pin pairs on the same instance). Returns `None` when cell and net delays
    /// are combined into output-only rows.
    pub fn cell_vs_net_totals(&self) -> Option<(f64, f64)> {
        let has_numeric_net = self
            .data_points
            .iter()
            .any(|p| p.is_net && p.incr_ns.is_some());
        if has_numeric_net {
            let mut cell = 0.0;
            let mut net = 0.0;
            for pt in &self.data_points {
                let Some(d) = pt.incr_ns else { continue };
                if pt.is_net {
                    net += d;
                } else {
                    cell += d;
                }
            }
            return Some((cell, net));
        }

        // Consecutive pin rows sharing an instance prefix (`inst/in` then `inst/out`)
        // indicate input-pin reporting where the entry arc is interconnect and
        // the exit arc is cell delay.
        fn inst_of(pt: &TimingPoint) -> Option<&str> {
            if pt.is_net || pt.cell_type.is_none() {
                return None;
            }
            pt.point.rsplit_once('/').map(|(inst, _)| inst)
        }
        let mut cell = 0.0;
        let mut net = 0.0;
        let mut separated = false;
        let mut prev_inst: Option<&str> = None;
        for pt in &self.data_points {
            let cur_inst = inst_of(pt);
            if let Some(d) = pt.incr_ns {
                if cur_inst.is_some() && cur_inst == prev_inst {
                    cell += d;
                    separated = true;
                } else if cur_inst.is_some() && prev_inst.is_some() {
                    net += d;
                } else {
                    cell += d;
                }
            }
            if !pt.is_net {
                prev_inst = cur_inst;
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
pub fn parse_timing(_src: &str, name: &str) -> Result<TimingReport> {
    bail!("timing report parser not implemented yet ({name})")
}

/// Reads and parses a timing report file from disk.
pub fn load_timing(path: &Path) -> Result<TimingReport> {
    let src = std::fs::read_to_string(path)?;
    parse_timing(&src, &path.display().to_string())
}
