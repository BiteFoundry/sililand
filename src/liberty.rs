//! Streaming Liberty (`.lib`) standard-cell library parser and `GateKind`
//! classifier.

use std::io::BufRead;
use std::path::PathBuf;

use anyhow::{Result, bail};

use crate::ir::{CellLibrary, CellMeta, GateKind};

/// Loads and merges one or more Liberty (`.lib`) files in order (later cells
/// override earlier ones with the same name).
pub fn load_liberty(paths: &[PathBuf]) -> Result<CellLibrary> {
    if paths.is_empty() {
        return Ok(CellLibrary::default());
    }
    bail!(
        "Liberty parser not implemented yet (requested {})",
        paths[0].display()
    )
}

/// Parses a Liberty library from an in-memory string.
pub fn parse_liberty_str(src: &str, name: &str) -> Result<CellLibrary> {
    parse_liberty_reader(src.as_bytes(), name)
}

/// Streams a Liberty library from `reader` without loading the full file into
/// memory.
pub fn parse_liberty_reader<R: BufRead>(_reader: R, name: &str) -> Result<CellLibrary> {
    bail!("Liberty parser not implemented yet ({name})")
}

/// Classifies a parsed Liberty cell into a schematic [`GateKind`].
pub fn classify_gate_kind(cell: &CellMeta) -> GateKind {
    if cell.seq.is_some() {
        GateKind::Dff
    } else {
        GateKind::Other
    }
}
