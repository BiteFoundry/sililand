//! Sizes the core rows and die outline and fixes I/O pins on the die edge.

use crate::ir::PortDir;
use crate::pnr::cell_lib::{ROW_H, ROW_PITCH};
use crate::pnr::{Floorplan, PnrNetlist};

/// Routing ring between the core and the die edge.
const MARGIN: i32 = 6;
/// Target core width : height.
const ASPECT: f64 = 1.4;

pub fn build_floorplan(netlist: &PnrNetlist, utilization: f64) -> Floorplan {
    let utilization = if utilization.is_finite() {
        utilization.clamp(0.2, 0.85)
    } else {
        0.6
    };
    let mut widths: Vec<i32> = netlist.cells.iter().map(|c| c.width).collect();
    widths.sort_unstable_by(|a, b| b.cmp(a));
    let max_w = widths.first().copied().unwrap_or(0);

    // Total row length the cells need at this utilization, folded into rows
    // so that core_w ≈ ASPECT * rows * ROW_PITCH.
    let row_len = f64::from(widths.iter().sum::<i32>()) / utilization;
    let rows = ((row_len / (ASPECT * f64::from(ROW_PITCH))).sqrt().round() as usize).max(1);
    let core_w = ((row_len / rows as f64).ceil() as i32).max(max_w + 6);
    let rows = rows.max(ffd_rows(&widths, core_w) + 1);
    let core_h = rows as i32 * ROW_PITCH;

    let (inputs, outputs): (Vec<usize>, Vec<usize>) =
        (0..netlist.pins.len()).partition(|&i| netlist.pins[i].dir == PortDir::Input);
    let mut margin = MARGIN;
    let need = inputs.len().max(outputs.len());
    while edge_cap(core_h + 2 * margin) + edge_cap(core_w + 2 * margin) < need {
        margin += 1;
    }
    let (die_w, die_h) = (core_w + 2 * margin, core_h + 2 * margin);

    let mut io_pos = vec![(0, 0); netlist.pins.len()];
    place_io(&inputs, (0, 0), die_w, die_h, &mut io_pos);
    place_io(&outputs, (die_w, die_h), die_w, die_h, &mut io_pos);

    Floorplan {
        die_w,
        die_h,
        core_x: margin,
        core_y: margin,
        core_w,
        core_h,
        row_ys: (0..rows as i32).map(|r| margin + r * ROW_PITCH).collect(),
        row_h: ROW_H,
        row_pitch: ROW_PITCH,
        io_pos,
    }
}

/// Rows a First-Fit-Decreasing packing of `widths` (sorted descending) uses,
/// keeping one free site after every cell.
fn ffd_rows(widths: &[i32], core_w: i32) -> usize {
    let mut free: Vec<i32> = Vec::new();
    for &w in widths {
        match free.iter_mut().find(|f| **f > w) {
            Some(f) => *f -= w + 1,
            None => free.push(core_w - w - 1),
        }
    }
    free.len()
}

/// Pins that fit on a die edge of length `len`, two units apart, corners excluded.
fn edge_cap(len: i32) -> usize {
    (len / 2 - 1).max(0) as usize
}

/// Spreads `pins` down the vertical edge at `x = edge.0` and spills the rest
/// along the horizontal edge at `y = edge.1`.
fn place_io(pins: &[usize], edge: (i32, i32), die_w: i32, die_h: i32, io_pos: &mut [(i32, i32)]) {
    let (side, spill) = pins.split_at(pins.len().min(edge_cap(die_h)));
    for (k, &p) in side.iter().enumerate() {
        io_pos[p] = (edge.0, spread(k, side.len(), die_h));
    }
    for (k, &p) in spill.iter().enumerate() {
        io_pos[p] = (spread(k, spill.len(), die_w), edge.1);
    }
}

/// Position of the `k`-th of `n` points spread evenly inside `0..len`.
fn spread(k: usize, n: usize, len: i32) -> i32 {
    ((k as i64 + 1) * i64::from(len) / (n as i64 + 1)) as i32
}
