use std::path::PathBuf;

use anyhow::Result;

use crate::ir::Design;

#[derive(Debug, Clone, Default)]
pub struct ParseOptions {
    pub paths: Vec<PathBuf>,
    pub include_dirs: Vec<PathBuf>,
    pub defines: Vec<(String, Option<String>)>,
    pub top: Option<String>,
}

pub fn parse_verilog(_opts: &ParseOptions) -> Result<Design> {
    anyhow::bail!("parse_verilog not implemented yet")
}
