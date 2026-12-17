//! Built-in PDK layer stacks and user layer maps: GDS (layer, datatype) pairs
//! and DEF/LEF layer names mapped to display layers. Unknown layers are
//! registered on first use.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;

use anyhow::{Context, Result, bail};
use foldhash::HashMap as FastMap;
use serde::Deserialize;
use smol_str::SmolStr;

use sililand_scene::{Layer, LayerId, Rgba};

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
    gds: GdsSpec,
    z: i32,
    color: [u8; 3],
    #[serde(default)]
    aliases: Vec<String>,
}

/// `gds = [layer, datatype]` or `gds = [[layer, datatype], ...]` for a
/// layer drawn under several pairs (drawing, pin, label).
#[derive(Deserialize)]
#[serde(untagged)]
enum GdsSpec {
    One([i16; 2]),
    Many(Vec<[i16; 2]>),
}

impl GdsSpec {
    fn pairs(&self) -> &[[i16; 2]] {
        match self {
            GdsSpec::One(pair) => std::slice::from_ref(pair),
            GdsSpec::Many(pairs) => pairs,
        }
    }
}

/// Normalized layer specification shared by TOML, Synopsys `.tf`, and Milkyway `.map` loaders.
#[derive(Debug, Clone)]
pub(crate) struct LayerSpec {
    pub name: SmolStr,
    pub gds: Vec<(i16, i16)>,
    pub z: i32,
    pub color: Rgba,
    pub aliases: Vec<SmolStr>,
}

#[derive(Debug, Clone)]
pub struct PdkStack {
    pub preset: PdkPreset,
    pub layers: Vec<Layer>,
    gds_map: HashMap<(i16, i16), LayerId>,
    def_map: FastMap<String, LayerId>,
    /// DEF/LEF names as written, so repeated names skip the lowercase lookup.
    def_exact: FastMap<String, LayerId>,
    next_id: u32,
    next_z: i32,
}

impl PdkStack {
    /// The built-in stack, parsed once per process; each caller gets its own
    /// copy to register a file's unknown layers in.
    pub fn from_preset(preset: PdkPreset) -> Self {
        static PRESETS: [OnceLock<PdkStack>; 3] = [const { OnceLock::new() }; 3];
        PRESETS[preset as usize]
            .get_or_init(|| Self::from_toml(preset.toml(), preset).expect("built-in PDK preset"))
            .clone()
    }

    /// Builds a [`PdkStack`] from normalized [`LayerSpec`] records, checking
    /// cross-layer GDS pair and case-insensitive name/alias collisions.
    pub(crate) fn from_specs(specs: Vec<LayerSpec>, preset: PdkPreset) -> Result<Self> {
        if specs.is_empty() {
            bail!("the layer map has no layers");
        }
        let mut stack = Self {
            preset,
            layers: Vec::with_capacity(specs.len()),
            gds_map: HashMap::new(),
            def_map: FastMap::default(),
            def_exact: FastMap::default(),
            next_id: LayerId::PHYS_BASE.0,
            next_z: 0,
        };
        for l in specs {
            let id = stack.push_layer(l.name.clone(), l.z, l.color);
            for (layer, datatype) in l.gds {
                if let Some(other) = stack.gds_map.insert((layer, datatype), id)
                    && other != id
                {
                    let other = stack.name(other);
                    bail!(
                        "GDS {layer}/{datatype} is on both `{other}` and `{}`",
                        l.name
                    );
                }
            }
            for name in std::iter::once(&l.name).chain(&l.aliases) {
                if let Some(other) = stack.def_map.insert(name.to_ascii_lowercase(), id)
                    && other != id
                {
                    let other = stack.name(other);
                    bail!("name `{name}` is on both `{other}` and `{}`", l.name);
                }
            }
        }
        Ok(stack)
    }

    /// A stack from a layer map in the presets' TOML format, labelled `preset`.
    /// Every layer needs a GDS pair; a pair or a name (case-insensitive) that
    /// two layers claim is an error naming both.
    pub fn from_toml(text: &str, preset: PdkPreset) -> Result<Self> {
        let file: PresetFile = toml::from_str(text)?;
        if file.layers.is_empty() {
            bail!("the layer map has no layers");
        }
        let mut specs = Vec::with_capacity(file.layers.len());
        for l in file.layers {
            if l.gds.pairs().is_empty() {
                bail!("layer `{}` has no GDS pair", l.name);
            }
            let [r, g, b] = l.color;
            specs.push(LayerSpec {
                name: SmolStr::new(&l.name),
                gds: l.gds.pairs().iter().map(|&[la, dt]| (la, dt)).collect(),
                z: l.z,
                color: Rgba::rgb(r, g, b),
                aliases: l.aliases.into_iter().map(SmolStr::from).collect(),
            });
        }
        Self::from_specs(specs, preset)
    }

    /// `from_toml` on a `--layer-map` file, labelled `Generic`: a user map
    /// stands for no built-in preset.
    pub fn from_toml_file(path: &Path) -> Result<Self> {
        let text = sililand_core::io::read_to_string_maybe_gz(path)
            .with_context(|| format!("cannot read layer map {}", path.display()))?;
        Self::from_toml(&text, PdkPreset::Generic)
            .with_context(|| format!("invalid layer map {}", path.display()))
    }

    /// Loads a `--layer-map` file dispatching by extension (`.toml`, `.tf`, `.map`).
    pub fn from_layer_map_file(path: &Path) -> Result<Self> {
        let ext = sililand_core::io::effective_extension(path).map(str::to_ascii_lowercase);
        match ext.as_deref() {
            Some("toml") => Self::from_toml_file(path),
            Some("tf") => super::techmap::from_tf_file(path),
            Some("map") => super::techmap::from_map_file(path),
            _ => bail!(
                "unsupported layer map format for {} (supported extensions: .toml, .tf, .map)",
                path.display()
            ),
        }
    }

    fn name(&self, id: LayerId) -> &str {
        self.layers
            .iter()
            .find(|l| l.id == id)
            .map_or("", |l| l.name.as_str())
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
        if let Some(&id) = self.def_map.get(&key) {
            self.def_exact.insert(name.to_string(), id);
            return id;
        }
        let z = self.next_z;
        let color = auto_color(&key);
        self.resolve_def_with_default(name, z, color)
    }

    /// Resolves `name` in the DEF/LEF layer map, creating it with `(default_z, default_color)`
    /// when absent (preserving any user-defined layer with the same name).
    pub(crate) fn resolve_def_with_default(
        &mut self,
        name: &str,
        default_z: i32,
        default_color: Rgba,
    ) -> LayerId {
        if let Some(&id) = self.def_exact.get(name) {
            return id;
        }
        let key = name.to_ascii_lowercase();
        let id = match self.def_map.get(&key) {
            Some(&id) => id,
            None => {
                let id = self.push_layer(SmolStr::new(name), default_z, default_color);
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
        self.next_z = self.next_z.max(z_order.saturating_add(10));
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
pub(crate) fn auto_color(name: &str) -> Rgba {
    let h = name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    let ch = |shift: u32| 90 + ((h >> shift) & 0xff) as u8 % 150;
    Rgba::rgb(ch(0), ch(8), ch(16))
}
