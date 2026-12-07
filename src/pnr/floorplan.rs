use crate::pnr::cell_lib::{ROW_H, ROW_PITCH};
use crate::pnr::{Floorplan, PnrNetlist};

pub fn build_floorplan(_netlist: &PnrNetlist, _utilization: f64) -> Floorplan {
    Floorplan {
        die_w: 24,
        die_h: 16,
        core_x: 4,
        core_y: 4,
        core_w: 16,
        core_h: 8,
        row_ys: vec![4],
        row_h: ROW_H,
        row_pitch: ROW_PITCH,
        io_pos: Vec::new(),
    }
}
