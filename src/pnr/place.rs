use crate::pnr::{Floorplan, Placement, PnrFrame, PnrNetlist, PnrStage};

pub fn run_placement(
    netlist: &PnrNetlist,
    fp: &Floorplan,
    _seed: u64,
    emit: &mut impl FnMut(PnrFrame),
) -> (Placement, u32) {
    let placement = Placement {
        cell_pos: vec![(fp.core_x, fp.core_y); netlist.cells.len()],
        hpwl: 0.0,
    };
    emit(PnrFrame {
        stage: PnrStage::Floorplan,
        step: 0,
        temperature: 0.0,
        placement: placement.clone(),
        routing: None,
    });
    (placement, 1)
}
