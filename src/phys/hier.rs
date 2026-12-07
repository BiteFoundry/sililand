use anyhow::Result;

use crate::ir::{DesignRef, ModuleId};
use crate::phys::{CrossProbeMap, PhysicalLayout};
use crate::scene::{Aabb, Scene};

impl PhysicalLayout {
    pub fn query_viewport(
        &self,
        _view_world: Aabb,
        _zoom: f64,
        _max_depth: Option<usize>,
        _xprobe: Option<&CrossProbeMap>,
    ) -> Scene {
        let mut s = Scene::new(ModuleId(0), self.title.clone());
        s.layers = self.layers.clone();
        s.bounds = self.bounds;
        s.isotropic_svg = true;
        s
    }

    pub fn overview_scene(&self) -> Scene {
        let mut s = Scene::new(ModuleId(0), self.title.clone());
        s.layers = self.layers.clone();
        s.bounds = self.bounds;
        s.isotropic_svg = true;
        s
    }

    pub fn export_scene(&self, _layer_filter: Option<&[String]>) -> Result<Scene> {
        Ok(self.overview_scene())
    }

    pub fn bounds_of(&self, _target: DesignRef, _xprobe: Option<&CrossProbeMap>) -> Option<Aabb> {
        None
    }
}
