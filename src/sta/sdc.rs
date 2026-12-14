//! Static SDC (Synopsys Design Constraints) 6-command parser.

use std::path::Path;

use anyhow::{Result, bail};
use smol_str::SmolStr;

use crate::ir::PortDir;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SdcTarget {
    Port(SmolStr),
    Pin(SmolStr),
    Net(SmolStr),
    Cell(SmolStr),
    Clock(SmolStr),
    AllInputs,
    AllOutputs,
    Bare(SmolStr),
}

impl SdcTarget {
    pub fn name(&self) -> Option<&str> {
        match self {
            SdcTarget::Port(s)
            | SdcTarget::Pin(s)
            | SdcTarget::Net(s)
            | SdcTarget::Cell(s)
            | SdcTarget::Clock(s)
            | SdcTarget::Bare(s) => Some(s.as_str()),
            SdcTarget::AllInputs | SdcTarget::AllOutputs => None,
        }
    }

    pub fn matches_port(&self, port: &str, dir: Option<PortDir>) -> bool {
        match self {
            SdcTarget::Port(s) | SdcTarget::Bare(s) => target_name_matches(s, port),
            SdcTarget::AllInputs => matches!(dir, Some(PortDir::Input | PortDir::InOut)),
            SdcTarget::AllOutputs => matches!(dir, Some(PortDir::Output | PortDir::InOut)),
            _ => false,
        }
    }

    pub fn matches_name(&self, name: &str) -> bool {
        match self {
            SdcTarget::AllInputs | SdcTarget::AllOutputs => false,
            _ => self.name().is_some_and(|s| target_name_matches(s, name)),
        }
    }
}

fn target_name_matches(target: &str, candidate: &str) -> bool {
    if target == candidate {
        return true;
    }
    if let Some((base, _)) = target.split_once('[')
        && base == candidate
    {
        return true;
    }
    if let Some((inst, _)) = target.rsplit_once('/')
        && inst == candidate
    {
        return true;
    }
    false
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClockDef {
    pub name: SmolStr,
    pub period_ns: f64,
    pub waveform: Option<(f64, f64)>,
    pub targets: Vec<SdcTarget>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GeneratedClockDef {
    pub name: SmolStr,
    pub master_clock: Option<SmolStr>,
    pub source: Vec<SdcTarget>,
    pub targets: Vec<SdcTarget>,
    pub divide_by: Option<f64>,
    pub multiply_by: Option<f64>,
    pub derived_period_ns: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IoDelayKind {
    Input,
    Output,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IoDelay {
    pub kind: IoDelayKind,
    pub clock: SmolStr,
    pub delay_ns: f64,
    pub is_min: bool,
    pub is_max: bool,
    pub targets: Vec<SdcTarget>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TimingExceptionKind {
    FalsePath,
    MulticyclePath {
        cycles: u32,
        is_setup: bool,
        is_hold: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct TimingException {
    pub kind: TimingExceptionKind,
    pub from: Vec<SdcTarget>,
    pub through: Vec<SdcTarget>,
    pub to: Vec<SdcTarget>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SdcConstraints {
    pub source: SmolStr,
    pub clocks: Vec<ClockDef>,
    pub generated_clocks: Vec<GeneratedClockDef>,
    pub io_delays: Vec<IoDelay>,
    pub exceptions: Vec<TimingException>,
    pub ignored_commands: usize,
}

impl SdcConstraints {
    pub fn is_empty(&self) -> bool {
        self.clocks.is_empty()
            && self.generated_clocks.is_empty()
            && self.io_delays.is_empty()
            && self.exceptions.is_empty()
    }

    /// True when there is at least one clock or I/O delay to draw on `CLOCK_TREE`.
    pub fn has_clock_overlay(&self) -> bool {
        !self.clocks.is_empty() || !self.generated_clocks.is_empty() || !self.io_delays.is_empty()
    }

    pub fn clocks_for_port(&self, port: &str) -> Vec<&ClockDef> {
        self.clocks
            .iter()
            .filter(|c| c.targets.iter().any(|t| t.matches_port(port, None)))
            .collect()
    }

    pub fn io_delays_for_port(&self, port: &str, dir: PortDir) -> Vec<&IoDelay> {
        self.io_delays
            .iter()
            .filter(|d| d.targets.iter().any(|t| t.matches_port(port, Some(dir))))
            .collect()
    }

    pub fn exceptions_for(&self, name: &str) -> Vec<&TimingException> {
        self.exceptions
            .iter()
            .filter(|e| {
                e.from
                    .iter()
                    .chain(&e.through)
                    .chain(&e.to)
                    .any(|t| t.matches_name(name))
            })
            .collect()
    }
}

/// Parses static SDC constraints (6 supported commands).
pub fn parse_sdc(_src: &str, name: &str) -> Result<SdcConstraints> {
    bail!("SDC parser not implemented yet ({name})")
}

/// Reads and parses an SDC file from disk.
pub fn load_sdc(path: &Path) -> Result<SdcConstraints> {
    let src = std::fs::read_to_string(path)?;
    parse_sdc(&src, &path.display().to_string())
}
