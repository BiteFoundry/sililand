//! Interactive 4-state gate-level logic simulator behind the `S` sandbox.
//!
//! [`SimMetadata`] travels beside a [`Design`] (the IR stays unchanged) with
//! what the loaders know that the structural IR does not keep: Liberty
//! `ff`/`latch` groups, which modules hold behavioral `always`/`initial`
//! code, and Yosys cell parameters.

mod circuit;
mod expr;
mod liberty_eval;

use std::collections::{HashMap, HashSet};
use std::fmt;

use smol_str::SmolStr;

use crate::ir::{Design, ModuleId, SeqKind};
use crate::vcd::{LogicVal, SignalSeries, VcdData, VcdSignal};
use circuit::Circuit;

use Bit4::{One, X, Z, Zero};
pub use circuit::MAX_DELTA_CYCLES;
pub use expr::{BitSrc, conn_bits};
pub use liberty_eval::Bit4;

/// Liberty `clear_preset_var1`/`clear_preset_var2`: the state (`L`, `H`,
/// `N`, `T`, `X`) when `clear` and `preset` are active together.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClearPresetAction {
    pub var1: Option<SmolStr>,
    pub var2: Option<SmolStr>,
}

/// A Liberty `ff (IQ, IQN)` / `latch (IQ, IQN)` group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeqMeta {
    pub kind: SeqKind,
    pub state_var: SmolStr,
    pub state_inv_var: Option<SmolStr>,
    pub clocked_on: Option<SmolStr>,
    pub next_state: Option<SmolStr>,
    pub enable: Option<SmolStr>,
    pub data_in: Option<SmolStr>,
    pub clear: Option<SmolStr>,
    pub preset: Option<SmolStr>,
    pub clear_preset: ClearPresetAction,
}

/// Simulation facts the loaders see but the IR does not keep.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SimMetadata {
    /// Liberty sequential cells by cell name.
    pub seq_cells: HashMap<SmolStr, SeqMeta>,
    /// Modules containing `always`/`initial` code.
    pub behavioral_modules: HashSet<SmolStr>,
    /// Yosys parameters by `(module, cell)`; port `offset`/`upto` by
    /// `(module, port)` as `PORT_OFFSET`/`PORT_UPTO`.
    pub yosys_cell_params: HashMap<(SmolStr, SmolStr), HashMap<SmolStr, SmolStr>>,
}

/// Timestamps (`t = 0` included) a sandbox VCD keeps before dropping its
/// oldest [`TRIM_STEPS`].
pub const MAX_SANDBOX_STEPS: usize = 2_048;
pub const TRIM_STEPS: usize = 1_024;

/// Why a design cannot run in the sandbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotSimulatable(pub String);

impl fmt::Display for NotSimulatable {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "not simulatable: {}", self.0)
    }
}

impl std::error::Error for NotSimulatable {}

/// A drivable top-level port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimPort {
    pub name: SmolStr,
    pub msb: i32,
    pub lsb: i32,
    pub inout: bool,
    /// Feeds a flip-flop clock (or is named `clk`/`clock`/`ck`); `.` pulses it.
    pub clock: bool,
    /// Reset-like and active low (`rst_n`): starts at `1`.
    pub active_low: bool,
}

impl SimPort {
    pub fn width(&self) -> usize {
        self.msb.abs_diff(self.lsb) as usize + 1
    }

    /// Declared index of LSB-first bit `offset`.
    pub fn index_of(&self, offset: usize) -> i32 {
        let step = if self.msb >= self.lsb { 1 } else { -1 };
        self.lsb + step * offset as i32
    }
}

/// A running simulation of one top module, recording into a [`VcdData`].
pub struct SimSession {
    circuit: Circuit,
    ports: Vec<SimPort>,
    /// Each port's driver slots, LSB-first.
    port_slots: Vec<Vec<u32>>,
    series_nodes: Vec<Vec<u32>>,
    node_series: Vec<Vec<u32>>,
    by_path: HashMap<SmolStr, usize>,
    ff_paths: HashMap<SmolStr, u32>,
    /// Monotonic simulation time, independent of the waveform cursor.
    pub sim_time: u64,
    /// Flip-flop states (by instance path, `u_rf/U_REG_0`) startup and `r` restore.
    pub initial_ff_seed: Vec<(SmolStr, Bit4)>,
    pub blackbox_count: usize,
    pub top: ModuleId,
}

impl SimSession {
    /// Compiles `top` and everything it reaches, settles it from inputs `0`
    /// (active-low resets `1`) and flip-flops `0`, and returns the session with
    /// its `t = 0` waveform.
    pub fn build(
        design: &Design,
        top: ModuleId,
        meta: &SimMetadata,
    ) -> Result<(Self, VcdData), NotSimulatable> {
        Self::build_seeded(design, top, meta, Vec::new())
    }

    /// [`Self::build`] with flip-flops starting from `seed`, by instance path
    /// (`u_cnt/Q0`), which `r` restores too.
    pub fn build_seeded(
        design: &Design,
        top: ModuleId,
        meta: &SimMetadata,
        seed: Vec<(SmolStr, Bit4)>,
    ) -> Result<(Self, VcdData), NotSimulatable> {
        let built = circuit::build(design, top, meta).map_err(NotSimulatable)?;
        let (ports, port_slots) = built.ports.into_iter().unzip();
        let (mut signals, series_nodes): (Vec<VcdSignal>, Vec<Vec<u32>>) =
            built.signals.into_iter().unzip();
        let mut node_series = vec![Vec::new(); built.circuit.node_val.len()];
        for (i, nodes) in series_nodes.iter().enumerate() {
            for &n in nodes {
                node_series[n as usize].push(i as u32);
            }
        }
        let path = |s: &VcdSignal| {
            let names = s.scope[1..].iter().chain([&s.name]);
            SmolStr::from(names.map(SmolStr::as_str).collect::<Vec<_>>().join("/"))
        };
        let by_path = signals.iter().enumerate().map(|(i, s)| (path(s), i));
        let by_path = by_path.collect();
        // A flattened bit (`u_rf/regs[0][0]`) is one escaped name: without its
        // `\` a VCD reader splits `[0]` off as a bit index.
        for s in &mut signals {
            if s.bit_range.is_none()
                && !s.name.starts_with('\\')
                && s.name.ends_with(']')
                && s.name.contains('[')
            {
                s.name = format!("\\{}", s.name).into();
            }
        }
        let mut session = SimSession {
            circuit: built.circuit,
            ports,
            port_slots,
            by_path,
            series_nodes,
            node_series,
            ff_paths: built.ff_paths,
            sim_time: 0,
            initial_ff_seed: seed,
            blackbox_count: built.blackbox,
            top,
        };
        session.apply_reset(false);
        session.circuit.take_changed();
        let series = (0..session.series_nodes.len()).map(|i| SignalSeries {
            changes: vec![(0, session.series_value(i))],
            width: session.series_nodes[i].len() as u32,
        });
        let vcd = VcdData {
            timescale_unit: "ns".into(),
            series: series.collect(),
            signals,
            timestamps: vec![0],
            ..VcdData::default()
        };
        Ok((session, vcd))
    }

    pub fn ports(&self) -> &[SimPort] {
        &self.ports
    }

    /// Whether the last step forced an oscillating feedback loop to `X`.
    pub fn oscillating(&self) -> bool {
        self.circuit.oscillating
    }

    /// Port `i`'s driven value, LSB-first.
    pub fn input_bits(&self, i: usize) -> Vec<Bit4> {
        let slots = self.port_slots[i].iter();
        slots.map(|&s| self.circuit.slot_val[s as usize]).collect()
    }

    /// The value of net `path` (`q`, `u_a/q`), LSB-first.
    pub fn net_value(&self, path: &str) -> Option<Vec<Bit4>> {
        let nodes = self.series_nodes[*self.by_path.get(path)?].iter();
        Some(nodes.map(|&n| self.circuit.node_val[n as usize]).collect())
    }

    /// Drives port `i` with `bits` (LSB-first, padded with `0`) and records
    /// a `+10` step; `false` when nothing changed.
    pub fn set_input(&mut self, i: usize, bits: &[Bit4], vcd: &mut VcdData) -> bool {
        let n = self.port_slots[i].len();
        let bits: Vec<Bit4> = (0..n).map(|k| *bits.get(k).unwrap_or(&Zero)).collect();
        if bits == self.input_bits(i) {
            return false;
        }
        self.drive_input(i, bits);
        self.circuit.step();
        self.record(vcd, 10);
        true
    }

    fn drive_input(&mut self, i: usize, bits: impl IntoIterator<Item = Bit4>) {
        for (&s, v) in self.port_slots[i].iter().zip(bits) {
            self.circuit.drive(s, v);
        }
    }

    /// Pulses every clock port (a full `0 → 1 → 0`, or `1 → 0 → 1` when it
    /// is already high) in two `+5` steps; with no clock, one `+10` step.
    pub fn pulse(&mut self, vcd: &mut VcdData) {
        let ports = self.ports.iter().zip(&self.port_slots);
        let slots = ports.filter(|(p, _)| p.clock).map(|(_, s)| s[0]);
        let high = |s: u32| (s, self.circuit.slot_val[s as usize] == One);
        let clocks: Vec<_> = slots.map(high).collect();
        if clocks.is_empty() {
            self.circuit.step();
            return self.record(vcd, 10);
        }
        for half in [true, false] {
            for &(s, high) in &clocks {
                self.circuit.drive(s, Bit4::from_bool(high != half));
            }
            self.circuit.step();
            self.record(vcd, 5);
        }
    }

    /// Inputs back to `0` (active-low resets `1`), flip-flops to `0` and the
    /// seed, or every flip-flop to `X` with `all_x`; records a `+10` step.
    pub fn reset(&mut self, all_x: bool, vcd: &mut VcdData) {
        self.apply_reset(all_x);
        self.record(vcd, 10);
    }

    /// Sets the startup seed and restarts from it.
    pub fn seed(&mut self, seed: Vec<(SmolStr, Bit4)>, vcd: &mut VcdData) {
        self.initial_ff_seed = seed;
        self.reset(false, vcd);
    }

    fn apply_reset(&mut self, all_x: bool) {
        for i in 0..self.ports.len() {
            let low = Bit4::from_bool(self.ports[i].active_low);
            let v = if self.ports[i].inout { Z } else { low };
            self.drive_input(i, std::iter::repeat(v));
        }
        let seed = self.initial_ff_seed.iter().filter(|_| !all_x);
        let seed = seed.filter_map(|(path, v)| Some((*self.ff_paths.get(path)?, *v)));
        self.circuit.reset(if all_x { X } else { Zero }, seed);
    }

    fn series_value(&self, i: usize) -> LogicVal {
        let nodes = self.series_nodes[i].iter();
        to_logic(nodes.map(|&n| self.circuit.node_val[n as usize]))
    }

    /// Appends timestamp `sim_time + dt` with every series that changed.
    fn record(&mut self, vcd: &mut VcdData, dt: u64) {
        self.sim_time += dt;
        let t = self.sim_time;
        vcd.timestamps.push(t);
        let mut seen = HashSet::new();
        for n in self.circuit.take_changed() {
            let series = self.node_series[n as usize].iter();
            for &s in series.filter(|&&s| seen.insert(s)) {
                let v = self.series_value(s as usize);
                let changes = &mut vcd.series[s as usize].changes;
                if changes.last().is_none_or(|(_, last)| *last != v) {
                    changes.push((t, v));
                }
            }
        }
        trim_vcd(vcd);
    }
}

/// Keeps a sandbox waveform under [`MAX_SANDBOX_STEPS`] timestamps: past it,
/// drops the oldest [`TRIM_STEPS`], anchoring each series at the first kept
/// time so values recorded once (supplies) survive.
pub fn trim_vcd(vcd: &mut VcdData) {
    if vcd.timestamps.len() <= MAX_SANDBOX_STEPS {
        return;
    }
    let keep = vcd.timestamps[TRIM_STEPS];
    for s in &mut vcd.series {
        let pos = s.changes.partition_point(|(t, _)| *t <= keep);
        if pos > 0 {
            s.changes[pos - 1].0 = keep;
            s.changes.drain(..pos - 1);
        }
    }
    vcd.timestamps.drain(..TRIM_STEPS);
}

/// LSB-first bits as a [`LogicVal`].
pub fn to_logic(bits: impl ExactSizeIterator<Item = Bit4> + DoubleEndedIterator) -> LogicVal {
    let width = bits.len() as u32;
    LogicVal::from_bits(&bits.rev().map(Bit4::to_char).collect::<String>(), width)
}

/// `rst_n`, `resetn`, `nrst`, `clr_b`...: reset-like names that are active low.
pub(crate) fn active_low(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    let reset = ["rst", "reset", "clr", "clear"]
        .iter()
        .any(|r| n.contains(r));
    reset && (n.ends_with('n') || n.ends_with("_b") || n.starts_with('n'))
}
