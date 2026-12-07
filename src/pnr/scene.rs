use crate::pnr::{Floorplan, PnrFrame, PnrNetlist};
use crate::scene::{Layer, Scene};

pub fn frame_to_scene(netlist: &PnrNetlist, _fp: &Floorplan, _frame: &PnrFrame) -> Scene {
    let mut scene = Scene::new(netlist.module_id, netlist.module_name.clone());
    scene.layers = Layer::default_pnr_layers();
    scene
}
