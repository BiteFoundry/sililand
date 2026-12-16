//! Switching activity and power (the `A` overlay): the activity and power
//! records, with their schematic and layout overlays.

pub mod overlay;

pub use overlay::{
    apply_layout_activity_overlay, apply_schematic_activity_overlay, strip_activity_overlay,
};
pub use sililand_timing::power::*;
