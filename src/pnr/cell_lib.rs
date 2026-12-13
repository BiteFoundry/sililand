//! Virtual standard-cell library: fixed-height cells with grid-aligned pins.

use crate::ir::{GateKind, ModuleKind};
use crate::pnr::CellKind;
use crate::scene::Rgba;

/// Height of every cell row.
pub const ROW_H: i32 = 4;
/// Distance between row origins; the gap of `ROW_PITCH - ROW_H` is a routing channel.
pub const ROW_PITCH: i32 = 6;

const fn fill(r: u8, g: u8, b: u8) -> Rgba {
    Rgba { r, g, b, a: 90 }
}

/// Cell template for an instance of a module of `kind`; `port_count` sizes
/// hierarchical and black-box blocks.
pub fn template_for(kind: ModuleKind, port_count: usize) -> (CellKind, i32, Rgba) {
    let gate = match kind {
        ModuleKind::UserModule | ModuleKind::BlackBox => {
            let width = (6 + port_count as i32 * 2).clamp(8, 22);
            return (CellKind::Block, width, fill(110, 168, 254));
        }
        ModuleKind::PrimitiveGate(gate) => gate,
    };
    match gate {
        GateKind::Not => (CellKind::Inv, 4, fill(255, 196, 100)),
        GateKind::And => (CellKind::And2, 6, fill(110, 220, 210)),
        GateKind::Or => (CellKind::Or2, 6, fill(130, 200, 120)),
        GateKind::Xor => (CellKind::Xor2, 6, fill(190, 150, 250)),
        GateKind::Mux => (CellKind::Mux2, 8, fill(250, 150, 190)),
        GateKind::Dff => (CellKind::Dff, 8, fill(240, 110, 110)),
        GateKind::Add | GateKind::Sub => (CellKind::Alu, 10, fill(255, 170, 90)),
        GateKind::Nand => (CellKind::Nand2, 6, fill(110, 220, 210)),
        GateKind::Nor => (CellKind::Nor2, 6, fill(130, 200, 120)),
        GateKind::Xnor => (CellKind::Xnor2, 6, fill(190, 150, 250)),
        GateKind::Eq | GateKind::Cmp => (CellKind::Cmp, 8, fill(230, 220, 110)),
        GateKind::Mem => (CellKind::Mem, 12, fill(150, 160, 180)),
        GateKind::Other => (CellKind::Cell, 6, fill(160, 210, 230)),
    }
}

/// Cell template for a continuous `assign`.
pub fn assign_template() -> (CellKind, i32, Rgba) {
    (CellKind::Buf, 4, fill(180, 180, 180))
}

/// Widens `width` so `pins` pins on one edge get distinct offsets from [`pin_offset`].
pub fn fit_width(width: i32, pins: usize) -> i32 {
    width.max(2 * pins as i32)
}

/// Offset of a pin from the cell origin, two sites apart: inputs along the top
/// edge from the left, outputs and inouts along the bottom edge from the right.
pub fn pin_offset(
    cell_width: i32,
    cell_height: i32,
    pin_slot: usize,
    is_output: bool,
) -> (i32, i32) {
    let step = 1 + 2 * pin_slot as i32;
    if is_output {
        (cell_width - step, cell_height)
    } else {
        (step, 0)
    }
}
