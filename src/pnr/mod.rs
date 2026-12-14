//! Built-in lightweight mini Place & Route engine and Scene builder.

pub mod cell_lib;
pub mod def_export;
pub mod floorplan;
pub mod netlist;
pub mod place;
pub mod route;
pub mod scene;

use std::sync::atomic::AtomicBool;

use smol_str::SmolStr;

use crate::ir::{Design, DesignRef, ModuleId, NetId, PortDir};
use crate::scene::Rgba;

pub use self::def_export::{export_def, to_physical_layout};
pub use self::scene::frame_to_scene;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PnrConfig {
    pub seed: u64,
    pub utilization: f64,
}

impl Default for PnrConfig {
    fn default() -> Self {
        Self {
            seed: 42,
            utilization: 0.60,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PnrStage {
    Floorplan,
    Placing,
    Routing,
    Done,
}

impl PnrStage {
    pub fn label(self) -> &'static str {
        match self {
            PnrStage::Floorplan => "Floorplan",
            PnrStage::Placing => "Placing",
            PnrStage::Routing => "Routing",
            PnrStage::Done => "Done",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CellKind {
    Inv,
    And2,
    Or2,
    Xor2,
    Nand2,
    Nor2,
    Xnor2,
    Mux2,
    Dff,
    Alu,
    Cmp,
    Mem,
    Buf,
    Block,
    Cell,
}

impl CellKind {
    pub fn label(self) -> &'static str {
        match self {
            CellKind::Inv => "INV",
            CellKind::And2 => "AND2",
            CellKind::Or2 => "OR2",
            CellKind::Xor2 => "XOR2",
            CellKind::Nand2 => "NAND2",
            CellKind::Nor2 => "NOR2",
            CellKind::Xnor2 => "XNOR2",
            CellKind::Mux2 => "MUX2",
            CellKind::Dff => "DFF",
            CellKind::Alu => "ALU",
            CellKind::Cmp => "CMP",
            CellKind::Mem => "MEM",
            CellKind::Buf => "BUF",
            CellKind::Block => "BLOCK",
            CellKind::Cell => "CELL",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PnrCell {
    pub name: SmolStr,
    pub template: CellKind,
    pub width: i32,
    pub height: i32,
    pub color: Rgba,
    pub design_ref: DesignRef,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PnrPin {
    pub name: SmolStr,
    pub dir: PortDir,
    pub design_ref: DesignRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Terminal {
    IoPin {
        pin_idx: usize,
    },
    CellPin {
        cell_idx: usize,
        offset_x: i32,
        offset_y: i32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PnrNet {
    pub original_net: NetId,
    pub name: SmolStr,
    pub is_bus: bool,
    pub design_ref: DesignRef,
    pub terminals: Vec<Terminal>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PnrNetlist {
    pub module_id: ModuleId,
    pub module_name: SmolStr,
    pub cells: Vec<PnrCell>,
    pub pins: Vec<PnrPin>,
    pub nets: Vec<PnrNet>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Floorplan {
    pub die_w: i32,
    pub die_h: i32,
    pub core_x: i32,
    pub core_y: i32,
    pub core_w: i32,
    pub core_h: i32,
    pub row_ys: Vec<i32>,
    pub row_h: i32,
    pub row_pitch: i32,
    pub io_pos: Vec<(i32, i32)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Placement {
    pub cell_pos: Vec<(i32, i32)>,
    pub hpwl: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RouteSegment {
    pub net: usize,
    /// `0` = Metal1 (horizontal preferred), `1` = Metal2 (vertical preferred), `2` = Metal3.
    pub layer: u8,
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViaPoint {
    pub net: usize,
    /// `0` = M1↔M2, `1` = M2↔M3.
    pub lower_layer: u8,
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutingResult {
    pub segments: Vec<RouteSegment>,
    pub vias: Vec<ViaPoint>,
    pub routed_nets: usize,
    pub total_nets: usize,
    pub wirelength: u32,
    pub congestion: Vec<u16>,
    pub cong_cols: usize,
    pub cong_rows: usize,
    pub cong_tile: i32,
    /// Indices into `PnrNetlist::nets` of the nets without metal in this
    /// snapshot; `routed_nets + unrouted_nets.len() == total_nets`.
    pub unrouted_nets: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PnrFrame {
    pub stage: PnrStage,
    pub step: u32,
    pub temperature: f64,
    pub placement: Placement,
    pub routing: Option<RoutingResult>,
}

/// Grid coordinate of a net terminal under the given floorplan and placement.
pub fn terminal_pos(t: Terminal, fp: &Floorplan, placement: &Placement) -> (i32, i32) {
    match t {
        Terminal::IoPin { pin_idx } => fp.io_pos[pin_idx],
        Terminal::CellPin {
            cell_idx,
            offset_x,
            offset_y,
        } => {
            let (cx, cy) = placement.cell_pos[cell_idx];
            (cx + offset_x, cy + offset_y)
        }
    }
}

/// Unweighted Half-Perimeter Wirelength for one net.
pub fn net_hpwl(net: &PnrNet, fp: &Floorplan, placement: &Placement) -> f64 {
    let Some(&first) = net.terminals.first() else {
        return 0.0;
    };
    let (x0, y0) = terminal_pos(first, fp, placement);
    let (mut min_x, mut max_x, mut min_y, mut max_y) = (x0, x0, y0, y0);
    for &t in &net.terminals[1..] {
        let (x, y) = terminal_pos(t, fp, placement);
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    f64::from((max_x - min_x) + (max_y - min_y))
}

/// Unified Half-Perimeter Wirelength across all nets (used by initial
/// placement, SA objective, best tracking, and the HUD).
pub fn total_hpwl(netlist: &PnrNetlist, fp: &Floorplan, placement: &Placement) -> f64 {
    netlist
        .nets
        .iter()
        .map(|n| net_hpwl(n, fp, placement))
        .sum()
}

/// Builds the P&R netlist and floorplan synchronously so the UI can render
/// the very first streamed frame without waiting for placement or routing.
pub fn prepare(design: &Design, module_id: ModuleId, cfg: PnrConfig) -> (PnrNetlist, Floorplan) {
    let netlist = netlist::from_module(design, module_id);
    let floorplan = floorplan::build_floorplan(&netlist, cfg.utilization);
    (netlist, floorplan)
}

/// Runs placement and 3-layer routing on a prepared netlist and floorplan,
/// calling `emit` with intermediate frames and returning the final `Done` frame.
pub fn run_steps(
    netlist: &PnrNetlist,
    floorplan: &Floorplan,
    cfg: PnrConfig,
    emit: impl FnMut(PnrFrame),
) -> PnrFrame {
    run_steps_cancelable(netlist, floorplan, cfg, &AtomicBool::new(false), emit)
        .expect("never cancelled")
}

/// [`run_steps`] that stops once `cancel` is set, checked every 1,024
/// annealing moves and before each net is routed, and then returns `None`
/// without routing or emitting the `Done` frame.
pub fn run_steps_cancelable(
    netlist: &PnrNetlist,
    floorplan: &Floorplan,
    cfg: PnrConfig,
    cancel: &AtomicBool,
    mut emit: impl FnMut(PnrFrame),
) -> Option<PnrFrame> {
    let (placement, next_step) =
        place::run_placement_cancelable(netlist, floorplan, cfg.seed, cancel, &mut emit)?;
    let (routing, next_step) = route::run_routing_cancelable(
        netlist, floorplan, &placement, next_step, cancel, &mut emit,
    )?;
    let done = PnrFrame {
        stage: PnrStage::Done,
        step: next_step,
        temperature: 0.0,
        placement,
        routing: Some(routing),
    };
    emit(done.clone());
    Some(done)
}

/// Runs the full mini P&R flow and returns the final state.
pub fn run_pnr(
    design: &Design,
    module_id: ModuleId,
    cfg: PnrConfig,
) -> (PnrNetlist, Floorplan, PnrFrame) {
    let (netlist, floorplan) = prepare(design, module_id, cfg);
    let final_frame = run_steps(&netlist, &floorplan, cfg, |_| {});
    (netlist, floorplan, final_frame)
}
