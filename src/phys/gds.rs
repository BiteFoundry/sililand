use std::path::Path;

use anyhow::Result;

use crate::phys::{PdkPreset, PhysicalLayout};

pub fn load_gds(_path: &Path, _top: Option<&str>, _pdk: PdkPreset) -> Result<PhysicalLayout> {
    anyhow::bail!("load_gds not implemented yet")
}
