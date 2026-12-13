//! Built-in PDK layer stacks: GDS (layer, datatype) and DEF/LEF layer names
//! mapped to display layers. Unknown layers are registered on first use.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use serde::Deserialize;
use smol_str::SmolStr;

use crate::scene::{Layer, LayerId, Rgba};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PdkPreset {
    #[default]
    Sky130,
    Sg13g2,
    Generic,
}

impl PdkPreset {
    fn toml(self) -> &'static str {
        match self {
            PdkPreset::Sky130 => include_str!("presets/sky130.toml"),
            PdkPreset::Sg13g2 => include_str!("presets/sg13g2.toml"),
            PdkPreset::Generic => include_str!("presets/generic.toml"),
        }
    }
}

#[derive(Deserialize)]
struct PresetFile {
    layers: Vec<PresetLayer>,
}

#[derive(Deserialize)]
struct PresetLayer {
    name: String,
    gds: [i16; 2],
    z: i32,
    color: [u8; 3],
    #[serde(default)]
    aliases: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct PdkStack {
    pub preset: PdkPreset,
    pub layers: Vec<Layer>,
    gds_map: HashMap<(i16, i16), LayerId>,
    def_map: HashMap<String, LayerId>,
    /// DEF/LEF names as written, so repeated names skip the lowercase lookup.
    def_exact: HashMap<String, LayerId>,
    next_id: u32,
    next_z: i32,
}

impl PdkStack {
    /// The built-in stack, parsed once per process; each caller gets its own
    /// copy to register a file's unknown layers in.
    pub fn from_preset(preset: PdkPreset) -> Self {
        static PRESETS: [OnceLock<PdkStack>; 3] = [const { OnceLock::new() }; 3];
        PRESETS[preset as usize]
            .get_or_init(|| Self::parse(preset))
            .clone()
    }

    fn parse(preset: PdkPreset) -> Self {
        let file: PresetFile = toml::from_str(preset.toml()).expect("built-in PDK preset parses");
        let mut stack = Self {
            preset,
            layers: Vec::with_capacity(file.layers.len()),
            gds_map: HashMap::new(),
            def_map: HashMap::new(),
            def_exact: HashMap::new(),
            next_id: LayerId::PHYS_BASE.0,
            next_z: 0,
        };
        for l in file.layers {
            let [r, g, b] = l.color;
            let id = stack.push_layer(SmolStr::new(&l.name), l.z, Rgba::rgb(r, g, b));
            stack.gds_map.insert((l.gds[0], l.gds[1]), id);
            for name in std::iter::once(&l.name).chain(&l.aliases) {
                stack.def_map.insert(name.to_ascii_lowercase(), id);
            }
        }
        stack
    }

    /// Preset layer for a GDS pair; an unmapped pair gets a new `L{layer}/{datatype}` layer.
    pub fn resolve_gds(&mut self, layer: i16, datatype: i16) -> LayerId {
        if let Some(&id) = self.gds_map.get(&(layer, datatype)) {
            return id;
        }
        let name = format!("L{layer}/{datatype}");
        let id = self.push_layer(SmolStr::new(&name), self.next_z, auto_color(&name));
        self.gds_map.insert((layer, datatype), id);
        id
    }

    /// Preset layer for a DEF/LEF name or alias (case-insensitive); an unknown
    /// name gets a new layer under that name.
    pub fn resolve_def(&mut self, name: &str) -> LayerId {
        if let Some(&id) = self.def_exact.get(name) {
            return id;
        }
        let key = name.to_ascii_lowercase();
        let id = match self.def_map.get(&key) {
            Some(&id) => id,
            None => {
                let id = self.push_layer(SmolStr::new(name), self.next_z, auto_color(&key));
                self.def_map.insert(key, id);
                id
            }
        };
        self.def_exact.insert(name.to_string(), id);
        id
    }

    /// Layers present in `used`, sorted by `z_order`, so the layer panel and
    /// `1`..`9` keys list only what the loaded file draws.
    pub fn used_layers(&self, used: &HashSet<LayerId>) -> Vec<Layer> {
        let mut out: Vec<Layer> = self
            .layers
            .iter()
            .filter(|l| used.contains(&l.id))
            .cloned()
            .collect();
        out.sort_by_key(|l| (l.z_order, l.id));
        out
    }

    fn push_layer(&mut self, name: SmolStr, z_order: i32, color: Rgba) -> LayerId {
        let id = LayerId(self.next_id);
        self.next_id += 1;
        self.next_z = self.next_z.max(z_order + 10);
        self.layers.push(Layer {
            id,
            name,
            z_order,
            visible: true,
            color,
            opacity: 255,
        });
        id
    }
}

/// Layers a loader has drawn on, flagged by `LayerId` index.
#[derive(Debug, Default)]
pub(crate) struct UsedLayers(Vec<bool>);

impl UsedLayers {
    pub(crate) fn insert(&mut self, id: LayerId) {
        let i = id.index();
        if self.0.len() <= i {
            self.0.resize(i + 1, false);
        }
        self.0[i] = true;
    }

    pub(crate) fn to_set(&self) -> HashSet<LayerId> {
        (0..self.0.len())
            .filter(|&i| self.0[i])
            .map(|i| LayerId(i as u32))
            .collect()
    }
}

/// Stable colour derived from the layer name (FNV-1a), kept bright enough to
/// read on the dark canvas.
fn auto_color(name: &str) -> Rgba {
    let h = name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    let ch = |shift: u32| 90 + ((h >> shift) & 0xff) as u8 % 150;
    Rgba::rgb(ch(0), ch(8), ch(16))
}
