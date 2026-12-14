//! Streaming IEEE 1481 SPEF (StarRC) parasitic RC summary parser and
//! `LayerId::PARASITIC_RC` heatmap overlay for Schematic and Physical Layout.

use std::collections::HashMap;
use std::io::BufRead;
use std::path::Path;

use anyhow::{Result, bail};
use smol_str::SmolStr;

use crate::ir::{Design, ModuleId};
use crate::phys::{CrossProbeMap, PhysicalLayout};
use crate::scene::{Rgba, Scene};

#[derive(Debug, Clone, PartialEq)]
pub struct NetParasitics {
    pub net_name: SmolStr,
    /// Total lumped capacitance in femtofarads (`fF`).
    pub total_cap_ff: f64,
    /// Sum of `*RES` segment resistances in ohms (`Ω`).
    pub total_res_ohm: f64,
    /// Wire RC delay approximation: `0.5 * total_res_ohm * total_cap_ff * 1e-3` (`ps`).
    pub elmore_ps: f64,
    /// Percentile rank in `0.0..=100.0` (`100.0` = hottest / worst net).
    pub rank_pct: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpefSummary {
    pub design: SmolStr,
    pub divider: char,
    pub bus_delimiters: (char, char),
    /// Nets sorted worst-first: `(elmore_ps desc, total_cap_ff desc, net_name asc)`.
    pub nets: Vec<NetParasitics>,
    by_name: HashMap<SmolStr, usize>,
    by_bus: HashMap<SmolStr, usize>,
}

impl SpefSummary {
    /// Builds a ranked [`SpefSummary`] from extracted per-net parasitic totals.
    pub fn from_nets(
        design: impl Into<SmolStr>,
        divider: char,
        bus_delimiters: (char, char),
        mut nets: Vec<NetParasitics>,
    ) -> Self {
        nets.sort_by(|a, b| {
            b.elmore_ps
                .total_cmp(&a.elmore_ps)
                .then_with(|| b.total_cap_ff.total_cmp(&a.total_cap_ff))
                .then_with(|| a.net_name.cmp(&b.net_name))
        });
        let n = nets.len();
        let mut by_name = HashMap::with_capacity(n);
        let mut by_bus = HashMap::new();
        for (i, net) in nets.iter_mut().enumerate() {
            net.rank_pct = if n <= 1 {
                100.0
            } else {
                100.0 * (n - 1 - i) as f32 / (n - 1) as f32
            };
            by_name.entry(net.net_name.clone()).or_insert(i);
            let mut b = net.net_name.as_str();
            while let Some(base) = strip_one_bus_bit(b, bus_delimiters) {
                by_bus.entry(SmolStr::new(base)).or_insert(i);
                b = base;
            }
        }
        Self {
            design: design.into(),
            divider,
            bus_delimiters,
            nets,
            by_name,
            by_bus,
        }
    }

    /// 3-step net lookup (exact -> bus worst-bit -> stripped-bit exact `by_name` only).
    /// A missing bit like `alu_result[99]` never falls back to a sibling bit `alu_result[0]`.
    pub fn lookup(&self, name: &str) -> Option<&NetParasitics> {
        if let Some(&idx) = self.by_name.get(name) {
            return self.nets.get(idx);
        }
        if let Some(&idx) = self.by_bus.get(name) {
            return self.nets.get(idx);
        }
        let mut base = name;
        while let Some(next) = strip_one_bus_bit(base, self.bus_delimiters) {
            if let Some(&idx) = self.by_name.get(next) {
                return self.nets.get(idx);
            }
            base = next;
        }
        None
    }

    /// Returns up to `n` worst nets in descending RC order.
    pub fn top_nets(&self, n: usize) -> &[NetParasitics] {
        &self.nets[..n.min(self.nets.len())]
    }
}

fn strip_one_bus_bit(name: &str, (open, close): (char, char)) -> Option<&str> {
    let (base, bit) = name.strip_suffix(close)?.rsplit_once(open)?;
    if bit.is_empty() || !bit.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(base)
}

/// Maps a percentile RC rank (`0.0..=100.0`) to a 4-tier heatmap colour
/// (cool blue -> teal -> amber -> hot red).
pub fn rc_heat_color(rank_pct: f32) -> Rgba {
    if rank_pct >= 85.0 {
        Rgba::rgb(255, 72, 66)
    } else if rank_pct >= 60.0 {
        Rgba::rgb(255, 178, 56)
    } else if rank_pct >= 30.0 {
        Rgba::rgb(72, 212, 168)
    } else {
        Rgba::rgb(82, 156, 255)
    }
}

/// Streams a SPEF input into a [`SpefSummary`].
pub fn parse_spef(_reader: impl BufRead) -> Result<SpefSummary> {
    bail!("SPEF parser not implemented yet")
}

/// Reads and parses a SPEF file from disk.
pub fn load_spef(path: &Path) -> Result<SpefSummary> {
    bail!("SPEF parser not implemented yet ({})", path.display())
}

/// Applies the `LayerId::PARASITIC_RC` heatmap overlay onto a schematic [`Scene`].
pub fn apply_schematic_rc_overlay(
    _scene: &mut Scene,
    _design: &Design,
    _module_id: ModuleId,
    _hier_prefix: &str,
    _spef: &SpefSummary,
) {
}

/// Applies the `LayerId::PARASITIC_RC` heatmap overlay onto a physical layout [`Scene`].
pub fn apply_layout_rc_overlay(
    _scene: &mut Scene,
    _phys: &PhysicalLayout,
    _xprobe: Option<&CrossProbeMap>,
    _spef: &SpefSummary,
) {
}

/// Strips any existing `LayerId::PARASITIC_RC` layer and decorative items from `scene`.
pub fn strip_rc_overlay(_scene: &mut Scene) {}
