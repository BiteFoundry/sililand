use crate::ir::{Design, ModuleId};
use crate::scene::Scene;

pub fn layout_module(design: &Design, module_id: ModuleId) -> Scene {
    let module = design.module(module_id);
    Scene::new(module_id, module.name.clone())
}
