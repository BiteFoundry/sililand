use crate::ir::{Design, ModuleId};
use crate::pnr::PnrNetlist;

pub fn from_module(design: &Design, module_id: ModuleId) -> PnrNetlist {
    let module = design.module(module_id);
    PnrNetlist {
        module_id,
        module_name: module.name.clone(),
        cells: Vec::new(),
        pins: Vec::new(),
        nets: Vec::new(),
    }
}
