use crate::pnr::{Floorplan, Placement, PnrFrame, PnrNetlist, RoutingResult};

pub fn run_routing(
    netlist: &PnrNetlist,
    _fp: &Floorplan,
    _placement: &Placement,
    _start_step: u32,
    _emit: &mut impl FnMut(PnrFrame),
) -> RoutingResult {
    RoutingResult {
        segments: Vec::new(),
        vias: Vec::new(),
        routed_nets: 0,
        total_nets: netlist.nets.len(),
        wirelength: 0,
        congestion: Vec::new(),
        cong_cols: 0,
        cong_rows: 0,
        cong_tile: 4,
    }
}
