//! Pure-Rust streaming IEEE 1364-2005 VCD waveform model, scope matcher, and
//! live schematic signal value overlay (`LayerId::WAVEFORM`).

pub mod overlay;

pub use overlay::{
    COLOR_BUS_KNOWN, COLOR_ONE, COLOR_X, COLOR_Z, COLOR_ZERO, apply_vcd_to_schematic,
    apply_vcd_with_link, logic_color, strip_vcd_overlay,
};
pub use sililand_vcd::*;
