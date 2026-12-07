use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::Result;
use smol_str::SmolStr;

use crate::phys::{PdkPreset, PhysicalLayout};
use crate::scene::Aabb;

#[derive(Debug, Clone, Default)]
pub struct LefMacro {
    pub name: SmolStr,
    pub width: f64,
    pub height: f64,
    pub pins: Vec<(SmolStr, SmolStr, Aabb)>,
    pub obs: Vec<(SmolStr, Aabb)>,
}

#[derive(Debug, Clone, Default)]
pub struct LefLibrary {
    pub macros: HashMap<SmolStr, LefMacro>,
}

pub fn load_lef(_paths: &[PathBuf]) -> Result<LefLibrary> {
    anyhow::bail!("load_lef not implemented yet")
}

pub fn load_def(
    _path: &Path,
    _lef: Option<&LefLibrary>,
    _pdk: PdkPreset,
) -> Result<PhysicalLayout> {
    anyhow::bail!("load_def not implemented yet")
}
