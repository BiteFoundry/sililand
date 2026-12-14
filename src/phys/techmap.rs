//! Synopsys `.tf` Tech File and Milkyway `.map` layer map loaders producing [`PdkStack`].

use std::path::Path;

use anyhow::{Result, bail};

use super::pdk::PdkStack;

/// Parses a Synopsys `.tf` Tech File subset (`Color`, `Layer`) into a [`PdkStack`].
pub fn from_tf(_text: &str) -> Result<PdkStack> {
    bail!("Synopsys .tf parser not implemented yet")
}

/// Reads and parses a Synopsys `.tf` Tech File from disk.
pub fn from_tf_file(path: &Path) -> Result<PdkStack> {
    bail!(
        "Synopsys .tf parser not implemented yet ({})",
        path.display()
    )
}

/// Parses a Milkyway `.map` layer map (`D/T/A MW_Layer[:dt] StreamLayer[:dt]`) into a [`PdkStack`].
pub fn from_map(_text: &str) -> Result<PdkStack> {
    bail!("Milkyway .map parser not implemented yet")
}

/// Reads and parses a Milkyway `.map` layer map from disk.
pub fn from_map_file(path: &Path) -> Result<PdkStack> {
    bail!(
        "Milkyway .map parser not implemented yet ({})",
        path.display()
    )
}
