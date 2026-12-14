//! ASCII DRC violation report model (Calibre RVE-compatible ASCII subset and
//! learning rule-box text) and `LayerId::DRC_MARKERS` scene overlay.

use std::path::Path;

use anyhow::{Result, bail};
use smol_str::SmolStr;

use crate::phys::{chip_aabb_to_world, chip_to_world};
use crate::scene::{Aabb, Anchor, Layer, LayerId, Point, Primitive, Rgba, Scene, SceneItem};

#[derive(Debug, Clone, PartialEq)]
pub enum DrcGeom {
    /// Axis-aligned rectangle in chip coordinates (`+Y` up, μm).
    Box(Aabb),
    /// Polygon vertices in chip coordinates (`+Y` up, μm).
    Polygon(Vec<Point>),
    /// Independent edge segments in chip coordinates (`+Y` up, μm).
    Edges(Vec<(Point, Point)>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct DrcViolation {
    pub rule_idx: usize,
    pub geom: DrcGeom,
    /// Bounding box in chip coordinates (`+Y` up, μm).
    pub bbox_um: Aabb,
}

impl DrcViolation {
    /// Bounding box converted once into screen-world coordinates (`world_y = -chip_y`).
    pub fn world_bbox(&self) -> Aabb {
        chip_aabb_to_world(self.bbox_um)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DrcRule {
    pub name: SmolStr,
    pub description: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DrcReport {
    pub cell_name: SmolStr,
    pub rules: Vec<DrcRule>,
    pub violations: Vec<DrcViolation>,
}

impl DrcReport {
    pub fn rule(&self, violation: &DrcViolation) -> Option<&DrcRule> {
        self.rules.get(violation.rule_idx)
    }

    /// Appends DRC markers directly onto `scene` on `LayerId::DRC_MARKERS`
    /// (bypassing `SHAPE_LOD_CELLS` and preserving `scene.bounds`).
    ///
    /// - `view_world == Some(area)` filters to violations intersecting `area` (TUI viewport);
    ///   `None` includes every violation (SVG export).
    /// - All emitted items carry `design_ref: None` so underlying selection stays intact.
    pub fn append_to_scene(
        &self,
        scene: &mut Scene,
        view_world: Option<Aabb>,
        selected: Option<usize>,
    ) {
        let z_order = 1000i32.max(scene.max_base_z().saturating_add(40));
        let drc_layer = Layer {
            id: LayerId::DRC_MARKERS,
            name: SmolStr::new_static("DRC"),
            z_order,
            visible: true,
            color: Rgba::rgb(255, 64, 128),
            opacity: 255,
        };
        if let Some(existing) = scene
            .layers
            .iter_mut()
            .find(|l| l.id == LayerId::DRC_MARKERS)
        {
            *existing = drc_layer;
        } else {
            scene.layers.push(drc_layer);
        }

        for (idx, v) in self.violations.iter().enumerate() {
            let wb = v.world_bbox();
            if let Some(view) = view_world
                && !wb.intersects(view)
            {
                continue;
            }
            let is_sel = selected == Some(idx);
            let stroke = if is_sel {
                Rgba::rgb(255, 240, 80)
            } else {
                Rgba::rgb(255, 64, 128)
            };
            let fill = Some(stroke.with_opacity(if is_sel { 96 } else { 64 }));
            match &v.geom {
                DrcGeom::Box(b) => {
                    let r = chip_aabb_to_world(*b);
                    scene.items.push(SceneItem {
                        layer: LayerId::DRC_MARKERS,
                        primitive: Primitive::Rect {
                            min: Point::new(r.min_x, r.min_y),
                            max: Point::new(r.max_x, r.max_y),
                            stroke,
                            fill,
                            double_border: is_sel,
                        },
                        design_ref: None,
                    });
                }
                DrcGeom::Polygon(pts) => scene.items.push(SceneItem {
                    layer: LayerId::DRC_MARKERS,
                    primitive: Primitive::Polygon {
                        points: pts.iter().map(|&p| chip_to_world(p)).collect(),
                        stroke,
                        fill,
                    },
                    design_ref: None,
                }),
                DrcGeom::Edges(edges) => {
                    for &(a, b) in edges {
                        scene.items.push(SceneItem {
                            layer: LayerId::DRC_MARKERS,
                            primitive: Primitive::Polyline {
                                points: vec![chip_to_world(a), chip_to_world(b)],
                                stroke,
                                is_bus: is_sel,
                            },
                            design_ref: None,
                        });
                    }
                }
            }
            if is_sel {
                let rule_name = self.rule(v).map_or("DRC", |r| r.name.as_str());
                scene.items.push(SceneItem {
                    layer: LayerId::DRC_MARKERS,
                    primitive: Primitive::Label {
                        pos: Point::new(wb.min_x, wb.min_y),
                        text: SmolStr::new(format!("#{} {rule_name}", idx + 1)),
                        color: stroke,
                        anchor: Anchor::Left,
                    },
                    design_ref: None,
                });
            }
        }
    }
}

/// Parses an ASCII DRC report (Calibre RVE-compatible ASCII subset or learning rule-box text).
pub fn parse_drc(_text: &str) -> Result<DrcReport> {
    bail!("DRC parser not implemented yet")
}

/// Reads and parses an ASCII DRC report file from disk.
pub fn load_drc(path: &Path) -> Result<DrcReport> {
    bail!("DRC parser not implemented yet ({})", path.display())
}
