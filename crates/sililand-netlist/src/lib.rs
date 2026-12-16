//! Netlist readers into the shared design IR: structural Verilog always,
//! RTL Verilog / SystemVerilog through the `sv-parser` feature, and Yosys
//! `write_json` netlists through the `yosys` feature.

pub mod verilog;
#[cfg(feature = "yosys")]
pub mod yosys;
