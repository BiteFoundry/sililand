//! Pure-Rust streaming SEMI P39 OASIS (`.oas` / `.oasis`) physical layout loader.

use std::path::Path;

use anyhow::{Result, bail};

use crate::phys::{PdkPreset, PdkStack, PhysicalLayout};

pub fn load_oasis(path: &Path, _top: Option<&str>, _pdk: PdkPreset) -> Result<PhysicalLayout> {
    bail!("OASIS loader not implemented yet ({})", path.display())
}

pub fn load_oasis_unindexed(
    path: &Path,
    _top: Option<&str>,
    _pdk: PdkPreset,
) -> Result<PhysicalLayout> {
    bail!("OASIS loader not implemented yet ({})", path.display())
}

pub fn load_oasis_with_stack(
    path: &Path,
    _top: Option<&str>,
    _stack: &PdkStack,
) -> Result<PhysicalLayout> {
    bail!("OASIS loader not implemented yet ({})", path.display())
}

pub fn load_oasis_unindexed_with_stack(
    path: &Path,
    _top: Option<&str>,
    _stack: &PdkStack,
) -> Result<PhysicalLayout> {
    bail!("OASIS loader not implemented yet ({})", path.display())
}
