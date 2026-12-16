//! Live 4-state/bus schematic signal overlay on `LayerId::WAVEFORM`: matched
//! port boxes and wires are redrawn in their value colour, and each drawn
//! signal gets one `=<value>` badge.

use smol_str::{SmolStr, format_smolstr};

use crate::ir::{Design, HierarchyPath, ModuleId};
use crate::scene::{Aabb, Anchor, Layer, LayerId, Point, Primitive, Rgba, Scene, SceneItem};

use super::{BitState, VcdData, VcdDesignLink};

pub const COLOR_ONE: Rgba = Rgba::rgb(74, 222, 128);
pub const COLOR_ZERO: Rgba = Rgba::rgb(96, 165, 250);
pub const COLOR_X: Rgba = Rgba::rgb(248, 113, 113);
pub const COLOR_Z: Rgba = Rgba::rgb(251, 191, 36);
pub const COLOR_BUS_KNOWN: Rgba = Rgba::rgb(56, 217, 210);

/// The margin SVG export draws around `scene.bounds` (`PAD` in `export/svg.rs`).
const SVG_PAD: f64 = 2.0;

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

/// Where a signal's badge goes: priority (0 port box, 1 horizontal wire,
/// 2 first wire point, lower wins), position and anchor.
type Spot = (u8, Point, Anchor);

/// Replaces the `LayerId::WAVEFORM` overlay with the values of `link`'s signals
/// at `time`, and returns how many of them had visible geometry to draw on.
///
/// Visible `PORTS` boxes and `WIRES`/`BUSES` lines of a matched signal are
/// copied in its value colour. Its badge sits above its port box, else above the
/// middle of its first horizontal wire segment, else above its first wire point.
/// The overlay never touches `scene.bounds` and carries no `design_ref`, so
/// fitting and clicks still see the schematic underneath.
pub fn apply_vcd_with_link(
    scene: &mut Scene,
    link: &VcdDesignLink,
    vcd: &VcdData,
    time: u64,
    visible: bool,
) -> usize {
    strip_vcd_overlay(scene);
    apply_vcd_with_link_clean(scene, link, vcd, time, visible)
}

/// [`apply_vcd_with_link`] on a `scene` already without a waveform layer.
pub(crate) fn apply_vcd_with_link_clean(
    scene: &mut Scene,
    link: &VcdDesignLink,
    vcd: &VcdData,
    time: u64,
    visible: bool,
) -> usize {
    if link.matched.is_empty() {
        return 0;
    }
    let styles: Vec<(Rgba, SmolStr)> = (link.matched.iter())
        .map(|m| {
            let v = vcd.value_at(m.series, time);
            (
                logic_color(v.bit_state()),
                format_smolstr!("={}", v.format_compact()),
            )
        })
        .collect();
    let mut spots: Vec<Option<Spot>> = vec![None; styles.len()];
    let mut prims = Vec::new();
    let layers = scene.layer_lookup();
    for item in &scene.items {
        let Some(idx) = item.design_ref.and_then(|r| link.index_of(r)) else {
            continue;
        };
        if !layers.visible(item.layer) {
            continue;
        }
        let (color, text) = &styles[idx];
        let (color, len) = (*color, text.chars().count() as f64);
        let spot = &mut spots[idx];
        match (&item.primitive, item.layer) {
            (Primitive::Rect { min, max, .. }, LayerId::PORTS) => {
                prims.push(Primitive::Rect {
                    min: *min,
                    max: *max,
                    fill: None,
                    stroke: color,
                    double_border: false,
                });
                if spot.is_none_or(|o| o.0 > 0) {
                    let y = min.y - 1.0;
                    *spot = Some(badge_spot(0, scene.bounds, (min.x, max.x), y, len));
                }
            }
            (Primitive::Polyline { points, is_bus, .. }, LayerId::WIRES | LayerId::BUSES)
                if !points.is_empty() =>
            {
                prims.push(Primitive::Polyline {
                    points: points.clone(),
                    is_bus: *is_bus,
                    stroke: color,
                });
                let horizontal = points
                    .windows(2)
                    .find(|s| (s[0].y - s[1].y).abs() < 1e-6 && (s[0].x - s[1].x).abs() >= 1.0);
                match horizontal {
                    Some(s) if spot.is_none_or(|o| o.0 > 1) => {
                        let span = (s[0].x.min(s[1].x), s[0].x.max(s[1].x));
                        *spot = Some(badge_spot(1, scene.bounds, span, s[0].y - 1.0, len));
                    }
                    _ if spot.is_none() => {
                        let p = points[0];
                        *spot = Some(badge_spot(2, scene.bounds, (p.x, p.x), p.y - 1.0, len));
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    let mut drawn = 0;
    for ((_, pos, anchor), (color, text)) in spots
        .into_iter()
        .zip(styles)
        .filter_map(|(spot, style)| Some((spot?, style)))
    {
        prims.push(Primitive::Label {
            pos,
            text,
            anchor,
            color,
        });
        drawn += 1;
    }
    let z_order = 920i32.max(scene.max_base_z().saturating_add(20));
    scene.layers.push(Layer {
        z_order,
        ..Layer::waveform(visible)
    });
    scene
        .items
        .extend(prims.into_iter().map(|primitive| SceneItem {
            layer: LayerId::WAVEFORM,
            design_ref: None,
            primitive,
        }));
    drawn
}

/// The badge of `len` chars on row `y` above the span `(x0, x1)`: centred, or
/// from the span's left or right end when centring would leave the SVG margin.
fn badge_spot(priority: u8, bounds: Aabb, (x0, x1): (f64, f64), y: f64, len: f64) -> Spot {
    let mid = (x0 + x1) * 0.5;
    if mid - len * 0.5 < bounds.min_x - SVG_PAD {
        (priority, Point::new(x0, y), Anchor::Left)
    } else if mid + len * 0.5 > bounds.max_x + SVG_PAD {
        (priority, Point::new(x1, y), Anchor::Right)
    } else {
        (priority, Point::new(mid, y), Anchor::Center)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waveform_layer_predicates() {
        assert_eq!(LayerId::WAVEFORM, LayerId(20));
        assert!(LayerId::WAVEFORM.is_overlay());
        assert!(!LayerId::WAVEFORM.is_pnr());
        assert!(!LayerId::WAVEFORM.is_physical());
        assert!(!LayerId::WAVEFORM.is_layout());
    }
}
