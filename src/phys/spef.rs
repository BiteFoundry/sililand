//! Streaming IEEE 1481 SPEF (StarRC) parasitic RC summary parser and
//! `LayerId::PARASITIC_RC` heatmap overlay for Schematic and Physical Layout.

use std::collections::HashMap;

use foldhash::fast::RandomState;
use smol_str::SmolStr;

use crate::ir::{Design, DesignRef, ModuleId};
use crate::phys::{CrossProbeMap, PhysRef, PhysicalLayout};
use crate::scene::{Layer, LayerId, Primitive, Rgba, Scene, SceneItem};

pub use sililand_scene::rc_heat_color;
pub use sililand_spef::*;

const RC_LAYER_NAME: &str = "ParasiticRC";
/// Fill alpha of heat-coloured layout shapes, so the metal below stays visible.
const RC_FILL_ALPHA: u8 = 160;

/// Applies the `LayerId::PARASITIC_RC` heatmap overlay onto a schematic [`Scene`]:
/// each net line on a visible `Wires` / `Buses` layer, re-drawn in its heat colour.
pub fn apply_schematic_rc_overlay(
    scene: &mut Scene,
    design: &Design,
    module_id: ModuleId,
    hier_prefix: &str,
    spef: &SpefSummary,
) {
    strip_rc_overlay(scene);
    apply_schematic_rc_overlay_clean(scene, design, module_id, hier_prefix, spef);
}

/// [`apply_schematic_rc_overlay`] on a `scene` already without an RC layer.
pub(crate) fn apply_schematic_rc_overlay_clean(
    scene: &mut Scene,
    design: &Design,
    module_id: ModuleId,
    hier_prefix: &str,
    spef: &SpefSummary,
) {
    let module = design.module(module_id);
    let shown = [LayerId::WIRES, LayerId::BUSES].map(|l| scene.layer_visible(l));
    // `<hier_prefix><divider>`, then each net name in turn.
    let mut hier = String::new();
    if !hier_prefix.is_empty() {
        hier.extend([hier_prefix, spef.divider.encode_utf8(&mut [0; 4])]);
    }
    let base = hier.len();
    // Per net: its heat colour, the hierarchical name before the local one.
    let mut memo = HashMap::with_hasher(RandomState::default());
    let mut heat = |net| {
        *memo.entry(net).or_insert_with(|| {
            let name = &module.net(net).name;
            let hit = if base > 0 {
                hier.truncate(base);
                hier.push_str(name);
                spef.lookup(&hier)
            } else {
                None
            };
            hit.or_else(|| spef.lookup(name))
                .map(|n| rc_heat_color(n.rank_pct))
        })
    };
    let prims = scene
        .items
        .iter()
        .filter(|it| match it.layer {
            LayerId::WIRES => shown[0],
            LayerId::BUSES => shown[1],
            _ => false,
        })
        .filter_map(|it| {
            let (Some(DesignRef::Net(_, net)), Primitive::Polyline { points, is_bus, .. }) =
                (it.design_ref, &it.primitive)
            else {
                return None;
            };
            Some(Primitive::Polyline {
                points: points.clone(),
                is_bus: *is_bus,
                stroke: heat(net)?,
            })
        })
        .collect();
    push_rc_layer(scene, 45, 255, prims);
}

/// Applies the `LayerId::PARASITIC_RC` heatmap overlay onto a physical layout [`Scene`]:
/// each net rectangle / polygon, re-drawn in its heat colour above every base layer.
///
/// With `xprobe`, a net matched to an RTL net or port takes the worst bit among
/// all physical nets of that match, as Split shows it (also for a scene from
/// `export_scene`, whose shapes carry `PhysicalNet`); otherwise each physical
/// net takes its own value.
pub fn apply_layout_rc_overlay(
    scene: &mut Scene,
    phys: &PhysicalLayout,
    xprobe: Option<&CrossProbeMap>,
    spef: &SpefSummary,
) {
    strip_rc_overlay(scene);
    apply_layout_rc_overlay_clean(scene, phys, xprobe, spef);
}

/// [`apply_layout_rc_overlay`] on a `scene` already without an RC layer.
pub fn apply_layout_rc_overlay_clean(
    scene: &mut Scene,
    phys: &PhysicalLayout,
    xprobe: Option<&CrossProbeMap>,
    spef: &SpefSummary,
) {
    let bit = |id: u32| phys.net(id).and_then(|n| spef.lookup(&n.net_name));
    // Highest rank = worst `elmore_ps`, ties in the summary's own order.
    let rtl = |key: DesignRef| {
        xprobe?
            .phys_matches(key)
            .iter()
            .filter_map(|r| match *r {
                PhysRef::Net(id) => bit(id),
                PhysRef::Component(_) => None,
            })
            .max_by(|a, b| a.rank_pct.total_cmp(&b.rank_pct))
    };
    let heat = |r: DesignRef| {
        match r {
            DesignRef::Net(..) | DesignRef::Port(..) => rtl(r),
            DesignRef::PhysicalNet(id) => match xprobe.map(|xp| xp.resolve(PhysRef::Net(id))) {
                Some(m @ (DesignRef::Net(..) | DesignRef::Port(..))) => rtl(m),
                _ => bit(id),
            },
            _ => None,
        }
        .map(|n| rc_heat_color(n.rank_pct))
    };
    let mut memo: HashMap<DesignRef, Option<Rgba>, RandomState> = HashMap::default();
    let prims = scene
        .items
        .iter()
        .filter_map(|it| {
            // Only nets and ports take heat: cell shapes never enter `memo`.
            let r = it.design_ref.filter(|r| {
                matches!(
                    r,
                    DesignRef::Net(..) | DesignRef::Port(..) | DesignRef::PhysicalNet(_)
                )
            })?;
            let color = (*memo.entry(r).or_insert_with_key(|&r| heat(r)))?;
            let fill = Some(color.with_opacity(RC_FILL_ALPHA));
            Some(match &it.primitive {
                Primitive::Rect { min, max, .. } => Primitive::Rect {
                    min: *min,
                    max: *max,
                    fill,
                    stroke: color,
                    double_border: false,
                },
                Primitive::Polygon { points, .. } => Primitive::Polygon {
                    points: points.clone(),
                    fill,
                    stroke: color,
                },
                _ => return None,
            })
        })
        .collect();
    let z = scene.max_base_z().saturating_add(10);
    push_rc_layer(scene, z, 210, prims);
}

/// Strips any existing `LayerId::PARASITIC_RC` layer and decorative items from `scene`.
pub fn strip_rc_overlay(scene: &mut Scene) {
    scene.items.retain(|it| it.layer != LayerId::PARASITIC_RC);
    scene.layers.retain(|l| l.id != LayerId::PARASITIC_RC);
}

/// Adds the RC layer with `prims`, none of them selectable; scene bounds stay.
fn push_rc_layer(scene: &mut Scene, z_order: i32, opacity: u8, prims: Vec<Primitive>) {
    scene.layers.push(Layer {
        id: LayerId::PARASITIC_RC,
        name: SmolStr::new_static(RC_LAYER_NAME),
        z_order,
        visible: true,
        color: rc_heat_color(100.0),
        opacity,
    });
    scene
        .items
        .extend(prims.into_iter().map(|primitive| SceneItem {
            layer: LayerId::PARASITIC_RC,
            design_ref: None,
            primitive,
        }));
}
