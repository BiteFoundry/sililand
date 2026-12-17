//! Physical IC layout model (GDSII / DEF / LEF), PDK layer presets,
//! hierarchical BVH/LOD viewport queries, and RTL cross-probing.

pub mod flow;
pub mod spef;

pub use sililand_phys::{
    Affine2d, ArrayGrid, CellRef, PackedRect, PackedRef, PhysCellDef, PhysComponentMeta, PhysGeom,
    PhysLabel, PhysNetMeta, PhysRef, PhysShape, PhysicalLayout, RepeatedGeom, ShapeIndex,
    chip_aabb_to_world, chip_to_world, world_aabb_to_chip, world_to_chip,
};
pub use sililand_phys::{
    CONGESTION_MAX_DIM, CongestionMap, CrossProbeMap, CrossSection, CrossSpan, DrcGeom, DrcReport,
    DrcRule, DrcViolation, GCell, LefLibrary, PdkPreset, PdkStack, StackLayer, StackRole,
    VIA_HALF_UM, apply_congestion_overlay, apply_congestion_overlay_clean, classify_stack,
    load_def, load_def_unindexed, load_def_unindexed_with_stack, load_def_with_stack, load_drc,
    load_gds, load_gds_unindexed, load_gds_unindexed_with_stack, load_gds_with_stack, load_lef,
    load_oasis, load_oasis_unindexed, load_oasis_unindexed_with_stack, load_oasis_with_stack,
    parse_def_with_stack, parse_drc, parse_lef_str, parse_oasis_with_stack,
};
pub use sililand_phys::{
    congestion, cross_probe, cross_section, def_lef, drc, gds, hier, oasis, pdk, techmap,
};

pub mod die_map {
    //! Compact fixed-resolution optical density & diffraction map of a physical
    //! die, and how strongly it shows at the current zoom.

    use ratatui::layout::Rect;
    use sililand_scene::{Aabb, Camera};

    pub use sililand_phys::die_map::{DIE_MAP_MAX_DIM, DieMap, DieTile, build_die_map};
    pub use sililand_scene::die_map::ROW_CHUNK;

    /// Optical blend factor in `[0.0, 1.0]` for a die covering `bounds` on `area`.
    ///
    /// Returns `1.0` when the projected die is at most `1.4x` the canvas extent,
    /// smoothly fades across `1.4..=4.5`, and returns `0.0` once `ratio >= 4.5`
    /// or `area` is empty.
    pub fn die_blend(bounds: Aabb, camera: &Camera, area: Rect) -> f32 {
        if area.is_empty() {
            return 0.0;
        }
        let cw = f64::from(area.width).max(1.0);
        let ch = f64::from(area.height).max(1.0);
        let ratio = (bounds.width() * camera.zoom / cw).max(bounds.height() * camera.zoom / ch);
        let t = ((ratio - 1.4) / (4.5 - 1.4)).clamp(0.0, 1.0) as f32;
        1.0 - t * t * (3.0 - 2.0 * t)
    }
}

pub use die_map::{DIE_MAP_MAX_DIM, DieMap, DieTile, build_die_map, die_blend};
pub use flow::{
    FlowConfig, FlowEvent, FlowHandle, FlowLog, FlowRun, FlowSnapshot, FlowStage, FlowTool,
    SharedLog,
};
pub use spef::{NetParasitics, SpefSummary, load_spef, parse_spef};

/// The die: the top cell's own `prBoundary` outline, as a DEF `DIEAREA`
/// draws it, else the bounds of everything drawn.
pub fn die_area_bounds(phys: &PhysicalLayout) -> sililand_scene::Aabb {
    die_area_bounds_with_kind(phys).0
}

/// [`die_area_bounds`], and whether it is an explicit `DIEAREA` /
/// `prBoundary` outline rather than the bounds of everything drawn.
pub fn die_area_bounds_with_kind(phys: &PhysicalLayout) -> (sililand_scene::Aabb, bool) {
    let boundary = (phys.layers.iter()).find(|l| l.name == "prBoundary");
    let die = (phys.cells.get(phys.top_cell).zip(boundary)).and_then(|(top, layer)| {
        top.shapes().find(|s| {
            s.layer == layer.id
                && s.ref_id.is_none()
                && matches!(s.geom, PhysGeom::Rect(_) | PhysGeom::Polygon(_))
        })
    });
    die.map_or((phys.bounds, false), |s| {
        (chip_aabb_to_world(s.bbox()), true)
    })
}

#[cfg(test)]
mod budgeted_lesson_tests;
