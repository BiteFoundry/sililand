//! Streaming IEEE 1364-2005 VCD parser (full implementation in Track L2-A).

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use anyhow::{Context, Result};

use super::VcdData;

/// Loads and parses a VCD file from disk.
pub fn load_vcd(path: &Path) -> Result<VcdData> {
    let file = File::open(path).with_context(|| format!("opening VCD {}", path.display()))?;
    parse_vcd(BufReader::new(file)).with_context(|| format!("parsing VCD {}", path.display()))
}

/// Parses IEEE 1364-2005 VCD from any buffered reader (stub in L2.0; full parser in Track L2-A).
pub fn parse_vcd<R: BufRead>(_reader: R) -> Result<VcdData> {
    Ok(VcdData::default())
}
