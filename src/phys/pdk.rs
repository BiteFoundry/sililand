use std::collections::HashMap;

use smol_str::SmolStr;

use crate::scene::{Layer, LayerId, Rgba};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PdkPreset {
    #[default]
    Sky130,
    Sg13g2,
    Generic,
}

#[derive(Debug, Clone)]
pub struct PdkStack {
    pub preset: PdkPreset,
    pub layers: Vec<Layer>,
    gds_map: HashMap<(i16, i16), LayerId>,
    def_map: HashMap<String, LayerId>,
    next_id: u32,
}

impl PdkStack {
    pub fn from_preset(preset: PdkPreset) -> Self {
        Self {
            preset,
            layers: Vec::new(),
            gds_map: HashMap::new(),
            def_map: HashMap::new(),
            next_id: LayerId::PHYS_BASE.0,
        }
    }

    pub fn resolve_gds(&mut self, layer: i16, datatype: i16) -> LayerId {
        if let Some(&id) = self.gds_map.get(&(layer, datatype)) {
            return id;
        }
        let id = LayerId(self.next_id);
        self.next_id += 1;
        self.layers.push(Layer {
            id,
            name: SmolStr::new(format!("L{layer}/{datatype}")),
            z_order: (id.0 - LayerId::PHYS_BASE.0) as i32 * 10,
            visible: true,
            color: Rgba::rgb(160, 180, 220),
            opacity: 255,
        });
        self.gds_map.insert((layer, datatype), id);
        id
    }

    pub fn resolve_def(&mut self, name: &str) -> LayerId {
        let key = name.to_ascii_lowercase();
        if let Some(&id) = self.def_map.get(&key) {
            return id;
        }
        let id = LayerId(self.next_id);
        self.next_id += 1;
        self.layers.push(Layer {
            id,
            name: SmolStr::new(name),
            z_order: (id.0 - LayerId::PHYS_BASE.0) as i32 * 10,
            visible: true,
            color: Rgba::rgb(160, 180, 220),
            opacity: 255,
        });
        self.def_map.insert(key, id);
        id
    }
}
