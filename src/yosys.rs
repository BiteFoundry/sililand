use std::path::Path;

use anyhow::Result;

use crate::ir::Design;
use crate::verilog::ParseOptions;

pub fn parse_yosys_json(_path: &Path, _top: Option<&str>) -> Result<Design> {
    anyhow::bail!("parse_yosys_json not implemented yet")
}

pub fn run_yosys_verilog(_opts: &ParseOptions) -> Result<Design> {
    anyhow::bail!("run_yosys_verilog not implemented yet")
}
