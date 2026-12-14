//! IEEE 1497 Standard Delay Format (SDF) `DELAY/ABSOLUTE` parser.

use std::path::Path;

use anyhow::{Result, bail};
use smol_str::SmolStr;

use super::timing::EdgeDir;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DelayTriplet {
    pub min: Option<f64>,
    pub typ: Option<f64>,
    pub max: Option<f64>,
}

impl DelayTriplet {
    pub fn representative(&self) -> Option<f64> {
        self.typ.or(self.max).or(self.min)
    }

    pub fn corner_label(&self) -> Option<&'static str> {
        if self.typ.is_some() {
            Some("typ")
        } else if self.max.is_some() {
            Some("max")
        } else if self.min.is_some() {
            Some("min")
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SdfIoPath {
    pub from_pin: SmolStr,
    pub from_edge: Option<EdgeDir>,
    pub to_pin: SmolStr,
    pub cond: Option<SmolStr>,
    pub rise: DelayTriplet,
    pub fall: Option<DelayTriplet>,
}

impl SdfIoPath {
    /// Worst-case representative delay across rising and falling arcs (never summed).
    pub fn worst_ns(&self) -> Option<f64> {
        match (
            self.rise.representative(),
            self.fall.and_then(|f| f.representative()),
        ) {
            (Some(r), Some(f)) => Some(r.max(f)),
            (Some(r), None) => Some(r),
            (None, Some(f)) => Some(f),
            (None, None) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SdfCell {
    pub celltype: SmolStr,
    pub instance: SmolStr,
    pub iopaths: Vec<SdfIoPath>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SdfInterconnect {
    /// Instance-scoped normalized driver pin (`inst/pin` or top port name).
    pub from_pin: SmolStr,
    /// Instance-scoped normalized load pin (`inst/pin` or top port name).
    pub to_pin: SmolStr,
    pub rise: DelayTriplet,
    pub fall: Option<DelayTriplet>,
}

impl SdfInterconnect {
    /// Worst-case representative interconnect delay across rising and falling arcs.
    pub fn worst_ns(&self) -> Option<f64> {
        match (
            self.rise.representative(),
            self.fall.and_then(|f| f.representative()),
        ) {
            (Some(r), Some(f)) => Some(r.max(f)),
            (Some(r), None) => Some(r),
            (None, Some(f)) => Some(f),
            (None, None) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SdfData {
    pub source: SmolStr,
    /// Hierarchy divider declared in SDF (IEEE 1497 default `.`).
    pub divider: char,
    /// Unit multiplier normalized to nanoseconds (default `1.0`).
    pub timescale_ns: f64,
    pub cells: Vec<SdfCell>,
    pub interconnects: Vec<SdfInterconnect>,
}

impl Default for SdfData {
    fn default() -> Self {
        Self {
            source: SmolStr::default(),
            divider: '.',
            timescale_ns: 1.0,
            cells: Vec::new(),
            interconnects: Vec::new(),
        }
    }
}

impl SdfData {
    /// All `IOPATH` entries belonging to normalized instance `inst`.
    pub fn cell_delays_for(&self, inst: &str) -> Vec<&SdfIoPath> {
        self.cells
            .iter()
            .filter(|c| c.instance == inst)
            .flat_map(|c| c.iopaths.iter())
            .collect()
    }

    /// All `INTERCONNECT` entries whose driver or load pin sits on instance `inst`.
    pub fn interconnects_for_inst(&self, inst: &str) -> Vec<&SdfInterconnect> {
        self.interconnects
            .iter()
            .filter(|ic| {
                endpoint_matches_inst(&ic.from_pin, inst) || endpoint_matches_inst(&ic.to_pin, inst)
            })
            .collect()
    }

    /// All `INTERCONNECT` entries whose driver and/or load pin matches the given
    /// `(component_or_PIN, pin)` endpoint set (e.g. from IR `PortConn` or DEF `PhysNetMeta.pins`).
    pub fn interconnects_matching_pins(
        &self,
        pins: &[(SmolStr, SmolStr)],
    ) -> Vec<&SdfInterconnect> {
        let matches = |ep: &str| {
            pins.iter().any(|(comp, pin)| {
                if comp == "PIN" {
                    ep == pin.as_str()
                } else {
                    ep.strip_prefix(comp.as_str())
                        .and_then(|rest| rest.strip_prefix('/'))
                        .is_some_and(|p| p == pin.as_str())
                }
            })
        };
        self.interconnects
            .iter()
            .filter(|ic| matches(&ic.from_pin) && matches(&ic.to_pin))
            .collect()
    }

    /// Representative `(cell_ns, wire_ns)` maxima for normalized instance `inst`.
    pub fn cell_vs_wire_ns(&self, inst: &str) -> (Option<f64>, Option<f64>) {
        let cell_ns = self
            .cell_delays_for(inst)
            .into_iter()
            .filter_map(SdfIoPath::worst_ns)
            .reduce(f64::max);
        let wire_ns = self
            .interconnects_for_inst(inst)
            .into_iter()
            .filter_map(SdfInterconnect::worst_ns)
            .reduce(f64::max);
        (cell_ns, wire_ns)
    }
}

fn endpoint_matches_inst(endpoint: &str, inst: &str) -> bool {
    endpoint == inst
        || endpoint
            .strip_prefix(inst)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Parses an IEEE 1497 SDF string (`DELAY/ABSOLUTE` scope).
pub fn parse_sdf(_src: &str, name: &str) -> Result<SdfData> {
    bail!("SDF parser not implemented yet ({name})")
}

/// Reads and parses an IEEE 1497 SDF file from disk.
pub fn load_sdf(path: &Path) -> Result<SdfData> {
    let src = std::fs::read_to_string(path)?;
    parse_sdf(&src, &path.display().to_string())
}
