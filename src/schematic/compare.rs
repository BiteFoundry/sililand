//! Bidirectional name/hierarchy matching and summary statistics between an RTL
//! module and a synthesized gate-level netlist (`--compare`).

use std::collections::HashMap;
use std::fmt::Write;

use crate::ir::{Design, DesignRef, GateKind, ModuleId};
use crate::scene::Scene;

/// Gate breakdown and Liberty area summary for an RTL instance or whole gate module.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CompareSummary {
    pub gate_count: usize,
    pub seq_count: usize,
    pub comb_count: usize,
    pub total_area: Option<f64>,
    pub area_cells: usize,
    pub by_kind: Vec<(GateKind, usize)>,
}

impl CompareSummary {
    /// Formats `by_kind` as a compact comma-separated list (e.g. `"4 MUX, 2 AND, 2 DFF, 1 INV"`).
    pub fn format_breakdown(&self) -> String {
        let mut out = String::new();
        for (i, &(kind, count)) in self.by_kind.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            let _ = write!(out, "{count} {}", gate_kind_label(kind));
        }
        out
    }
}

fn gate_kind_label(kind: GateKind) -> &'static str {
    match kind {
        GateKind::Dff => "DFF",
        GateKind::Mux => "MUX",
        GateKind::Not => "INV",
        GateKind::And => "AND",
        GateKind::Or => "OR",
        GateKind::Xor => "XOR",
        GateKind::Nand => "NAND",
        GateKind::Nor => "NOR",
        GateKind::Xnor => "XNOR",
        GateKind::Add => "ADD",
        GateKind::Sub => "SUB",
        GateKind::Eq => "EQ",
        GateKind::Cmp => "CMP",
        GateKind::Mem => "MEM",
        GateKind::Other => "CELL",
    }
}

/// Bidirectional correspondence between one RTL module and one synthesized gate module.
#[derive(Debug, Clone)]
pub struct CompareMap {
    pub rtl_module: ModuleId,
    pub gate_module: ModuleId,
    pub rtl_to_gate: HashMap<DesignRef, Vec<DesignRef>>,
    pub gate_to_rtl: HashMap<DesignRef, DesignRef>,
    pub unmatched_rtl: usize,
    pub unmatched_gate: usize,
}

impl CompareMap {
    pub fn empty(rtl_module: ModuleId, gate_module: ModuleId) -> Self {
        Self {
            rtl_module,
            gate_module,
            rtl_to_gate: HashMap::new(),
            gate_to_rtl: HashMap::new(),
            unmatched_rtl: 0,
            unmatched_gate: 0,
        }
    }

    /// Builds a name/hierarchy map between `rtl_module` and `gate_module`.
    /// Full 2-pass matching is implemented in Track L1-B.
    pub fn build(
        _rtl: &Design,
        rtl_module: ModuleId,
        _gate: &Design,
        gate_module: ModuleId,
    ) -> Self {
        Self::empty(rtl_module, gate_module)
    }

    pub fn gate_matches(&self, rtl_ref: DesignRef) -> &[DesignRef] {
        self.rtl_to_gate.get(&rtl_ref).map_or(&[], Vec::as_slice)
    }

    pub fn rtl_owner(&self, gate_ref: DesignRef) -> Option<DesignRef> {
        self.gate_to_rtl.get(&gate_ref).copied()
    }

    pub fn summary_for_rtl(&self, _rtl_ref: DesignRef, _gate: &Design) -> CompareSummary {
        CompareSummary::default()
    }

    pub fn module_summary(&self, _gate: &Design) -> CompareSummary {
        CompareSummary::default()
    }
}

/// Appends gold multi-target compare highlights onto `LayerId::LOGIC_CONE`
/// without removing existing cone items. Full rendering is implemented in Track L1-B.
pub fn append_compare_highlights(_scene: &mut Scene, _targets: &[DesignRef]) {}
