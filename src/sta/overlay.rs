//! Dual-domain STA timing-path, SDF, and SDC clock overlays on schematic and
//! physical layout [`Scene`]s.

use smol_str::SmolStr;

use crate::ir::{Design, DesignRef, HierarchyPath, ModuleId};
use crate::phys::{CrossProbeMap, PhysicalLayout};
use crate::scene::{Layer, LayerId, Scene};

use super::sdc::SdcConstraints;
use super::sdf::SdfData;
use super::timing::TimingReport;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MatchKind {
    ExactLeaf,
    ProjectedOwner,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedPoint {
    pub stage_index: usize,
    pub raw_point: SmolStr,
    pub design_ref: Option<DesignRef>,
    pub match_kind: Option<MatchKind>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OverlaySummary {
    pub matched_stages: usize,
    pub total_stages: usize,
    pub resolved: Vec<ResolvedPoint>,
    pub max_incr_stage: Option<usize>,
}

/// Removes any existing STA overlay layers (`TIMING_PATH`, `CLOCK_TREE`) and
/// their decorative items from `scene`.
pub fn strip_sta_overlays(scene: &mut Scene) {
    scene
        .items
        .retain(|it| !matches!(it.layer, LayerId::TIMING_PATH | LayerId::CLOCK_TREE));
    scene
        .layers
        .retain(|l| !matches!(l.id, LayerId::TIMING_PATH | LayerId::CLOCK_TREE));
}

fn ensure_overlay_layer(scene: &mut Scene, mut layer: Layer, z_order: i32) {
    layer.z_order = z_order;
    if let Some(existing) = scene.layers.iter_mut().find(|l| l.id == layer.id) {
        *existing = layer;
    } else {
        scene.layers.push(layer);
    }
}

/// Applies the active timing path and/or SDF delay overlay onto a schematic `Scene`.
#[allow(clippy::too_many_arguments)]
pub fn apply_timing_to_schematic(
    scene: &mut Scene,
    _design: &Design,
    _module_id: ModuleId,
    _path: &HierarchyPath,
    report: Option<&TimingReport>,
    active_path: usize,
    sdf: Option<&SdfData>,
    visible: bool,
) -> OverlaySummary {
    if report.is_none() && sdf.is_none() {
        return OverlaySummary::default();
    }
    let z = 950i32.max(scene.max_base_z().saturating_add(30));
    ensure_overlay_layer(scene, Layer::timing_path(visible), z);
    let total_stages = report
        .and_then(|r| r.paths.get(active_path))
        .map_or(0, |p| p.data_points.len());
    OverlaySummary {
        total_stages,
        max_incr_stage: report
            .and_then(|r| r.paths.get(active_path))
            .and_then(|p| p.max_incr_stage().map(|(i, _)| i)),
        ..OverlaySummary::default()
    }
}

/// Applies the active timing path and/or SDF delay overlay onto a physical layout `Scene`.
pub fn apply_timing_to_layout(
    scene: &mut Scene,
    _phys: &PhysicalLayout,
    _rtl_ctx: Option<(&Design, ModuleId, &CrossProbeMap)>,
    report: Option<&TimingReport>,
    active_path: usize,
    sdf: Option<&SdfData>,
    visible: bool,
) -> OverlaySummary {
    if report.is_none() && sdf.is_none() {
        return OverlaySummary::default();
    }
    let z = 950i32.max(scene.max_base_z().saturating_add(30));
    ensure_overlay_layer(scene, Layer::timing_path(visible), z);
    let total_stages = report
        .and_then(|r| r.paths.get(active_path))
        .map_or(0, |p| p.data_points.len());
    OverlaySummary {
        total_stages,
        max_incr_stage: report
            .and_then(|r| r.paths.get(active_path))
            .and_then(|p| p.max_incr_stage().map(|(i, _)| i)),
        ..OverlaySummary::default()
    }
}

/// Applies SDC clock domain and I/O delay annotations onto a schematic `Scene`.
pub fn apply_clocks_to_schematic(
    scene: &mut Scene,
    _design: &Design,
    _module_id: ModuleId,
    sdc: &SdcConstraints,
    visible: bool,
) {
    if !sdc.has_clock_overlay() {
        return;
    }
    let z = 900i32.max(scene.max_base_z().saturating_add(20));
    ensure_overlay_layer(scene, Layer::clock_tree(visible), z);
}

/// Applies SDC clock domain and I/O delay annotations onto a physical layout `Scene`.
pub fn apply_clocks_to_layout(
    scene: &mut Scene,
    _phys: &PhysicalLayout,
    _rtl_ctx: Option<(&Design, ModuleId, &CrossProbeMap)>,
    sdc: &SdcConstraints,
    visible: bool,
) {
    if !sdc.has_clock_overlay() {
        return;
    }
    let z = 900i32.max(scene.max_base_z().saturating_add(20));
    ensure_overlay_layer(scene, Layer::clock_tree(visible), z);
}
