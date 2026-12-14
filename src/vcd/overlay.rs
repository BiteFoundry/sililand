//! Live 4-state/bus schematic signal overlay on `LayerId::WAVEFORM`
//! (palette, strip, and minimal layer stub in L2.0; full overlay in Track L2-B).

use crate::ir::{Design, HierarchyPath, ModuleId};
use crate::scene::{Layer, LayerId, Rgba, Scene};

use super::{BitState, VcdData, VcdDesignLink};

pub const COLOR_ONE: Rgba = Rgba::rgb(74, 222, 128);
pub const COLOR_ZERO: Rgba = Rgba::rgb(96, 165, 250);
pub const COLOR_X: Rgba = Rgba::rgb(248, 113, 113);
pub const COLOR_Z: Rgba = Rgba::rgb(251, 191, 36);
pub const COLOR_BUS_KNOWN: Rgba = Rgba::rgb(56, 217, 210);

/// Maps a 4-state display category to its live schematic / waveform RGB color.
pub fn logic_color(state: BitState) -> Rgba {
    match state {
        BitState::One => COLOR_ONE,
        BitState::Zero => COLOR_ZERO,
        BitState::X | BitState::BusX => COLOR_X,
        BitState::Z | BitState::BusZ => COLOR_Z,
        BitState::BusKnown => COLOR_BUS_KNOWN,
    }
}

/// Removes any `LayerId::WAVEFORM` overlay layer and items from `scene`.
pub fn strip_vcd_overlay(scene: &mut Scene) {
    scene.items.retain(|it| it.layer != LayerId::WAVEFORM);
    scene.layers.retain(|l| l.id != LayerId::WAVEFORM);
}

/// Matches `vcd` to `(root_top, path)` and applies the `LayerId::WAVEFORM` overlay.
pub fn apply_vcd_to_schematic(
    scene: &mut Scene,
    design: &Design,
    root_top: ModuleId,
    path: &HierarchyPath,
    vcd: &VcdData,
    time: u64,
    visible: bool,
) -> usize {
    let link = VcdDesignLink::match_module(vcd, design, root_top, path);
    apply_vcd_with_link(scene, &link, vcd, time, visible)
}

/// Applies the `LayerId::WAVEFORM` overlay using a precomputed [`VcdDesignLink`].
/// Minimal layer registration stub in L2.0; full geometry & badge placement in Track L2-B.
pub fn apply_vcd_with_link(
    scene: &mut Scene,
    link: &VcdDesignLink,
    _vcd: &VcdData,
    _time: u64,
    visible: bool,
) -> usize {
    strip_vcd_overlay(scene);
    if link.matched.is_empty() {
        return 0;
    }
    let z_order = 920i32.max(scene.max_base_z().saturating_add(20));
    scene.layers.push(Layer {
        z_order,
        ..Layer::waveform(visible)
    });
    link.matched.len()
}
