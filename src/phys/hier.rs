//! Hierarchical viewport, overview and export queries over a `PhysicalLayout`.
//!
//! Cells are walked from the top with composed chip-space transforms; each
//! cell's R-tree returns only the shapes under the viewport, `AREF` arrays
//! visit only the rows and columns that intersect it, and instances that are
//! too small on screen collapse to a single bounding box.

use std::ops::RangeInclusive;

use anyhow::{Result, bail};
use rstar::AABB;

use crate::ir::{DesignRef, ModuleId};
use crate::phys::{
    Affine2d, CellRef, CrossProbeMap, PhysGeom, PhysRef, PhysShape, PhysicalLayout,
    chip_aabb_to_world, chip_to_world, world_aabb_to_chip,
};
use crate::scene::{Aabb, Layer, LayerId, MarkerKind, Point, Primitive, Rgba, Scene, SceneItem};

/// Shapes smaller than this many screen cells in both directions are skipped.
const SHAPE_LOD_CELLS: f64 = 0.35;
/// Cell instances smaller than this many screen cells in both directions are
/// drawn as their bounding box instead of being expanded.
const CELL_LOD_CELLS: f64 = 2.0;
/// Side of the via marker square the renderers draw, in world units.
const VIA_MARKER: f64 = 0.72;
/// Width of the low-detail overview, in screen cells.
const OVERVIEW_CELLS: f64 = 64.0;
/// Fill alpha of physical shapes, so stacked layers stay readable.
const FILL_ALPHA: u8 = 96;

impl PhysicalLayout {
    /// Shapes under `view_world` at `zoom` screen cells per μm, with
    /// cross-probe references attached per placement.
    pub fn query_viewport(
        &self,
        view_world: Aabb,
        zoom: f64,
        max_depth: Option<usize>,
        xprobe: Option<&CrossProbeMap>,
    ) -> Scene {
        let mut walk = Walk::new(self, &self.layers, xprobe);
        walk.view = Some(world_aabb_to_chip(view_world));
        walk.zoom = Some(zoom);
        walk.max_depth = max_depth;
        walk.cell(self.top_cell, Affine2d::IDENTITY, 0, None);
        walk.into_scene(self.layers.clone())
    }

    /// Whole chip at minimap detail: one level of hierarchy, small shapes dropped.
    pub fn overview_scene(&self) -> Scene {
        let span = self.bounds.width().max(self.bounds.height());
        // A single point has no extent to fit; any finite zoom shows it.
        let zoom = OVERVIEW_CELLS / if span > 0.0 { span } else { 1.0 };
        self.query_viewport(self.bounds, zoom, Some(1), None)
    }

    /// Every shape of the top cell on the requested layers (all when `None`),
    /// without screen LOD, for isotropic SVG export.
    pub fn export_scene(&self, layer_filter: Option<&[String]>) -> Result<Scene> {
        let mut layers = self.layers.clone();
        if let Some(names) = layer_filter {
            let known = |n: &str| self.layers.iter().any(|l| l.name.eq_ignore_ascii_case(n));
            let unknown: Vec<&str> = names
                .iter()
                .map(String::as_str)
                .filter(|n| !known(n))
                .collect();
            if !unknown.is_empty() {
                let available: Vec<&str> = self.layers.iter().map(|l| l.name.as_str()).collect();
                bail!(
                    "unknown layer(s): {}; available layers: {}",
                    unknown.join(", "),
                    available.join(", ")
                );
            }
            for l in &mut layers {
                l.visible = names.iter().any(|n| l.name.eq_ignore_ascii_case(n));
            }
        }
        let mut walk = Walk::new(self, &layers, None);
        walk.cell(self.top_cell, Affine2d::IDENTITY, 0, None);
        Ok(walk.into_scene(layers))
    }

    /// Full world bounding box of a component or net (union over all physical
    /// matches of an RTL reference), whether or not it is on screen.
    pub fn bounds_of(&self, target: DesignRef, xprobe: Option<&CrossProbeMap>) -> Option<Aabb> {
        let direct;
        let refs: &[PhysRef] = match target {
            DesignRef::PhysicalCell(id) => {
                direct = [PhysRef::Component(id)];
                &direct
            }
            DesignRef::PhysicalNet(id) => {
                direct = [PhysRef::Net(id)];
                &direct
            }
            rtl => xprobe?.rtl_to_phys.get(&rtl)?,
        };
        refs.iter()
            .filter_map(|r| match *r {
                PhysRef::Component(id) => self.component(id).map(|c| c.bbox),
                PhysRef::Net(id) => self.net(id).and_then(|n| n.bbox),
            })
            .reduce(Aabb::union)
    }
}

struct Walk<'a> {
    layout: &'a PhysicalLayout,
    /// Colour per `LayerId::index()`, `None` for hidden or unknown layers.
    colors: Vec<Option<Rgba>>,
    /// Layer of collapsed-instance boxes: the lowest visible layer.
    summary: Option<(LayerId, Rgba)>,
    xprobe: Option<&'a CrossProbeMap>,
    /// Viewport in chip coordinates; `None` walks everything.
    view: Option<Aabb>,
    /// Screen cells per μm; `None` disables LOD.
    zoom: Option<f64>,
    max_depth: Option<usize>,
    items: Vec<SceneItem>,
}

impl<'a> Walk<'a> {
    fn new(
        layout: &'a PhysicalLayout,
        layers: &[Layer],
        xprobe: Option<&'a CrossProbeMap>,
    ) -> Self {
        let len = layers.iter().map(|l| l.id.index() + 1).max().unwrap_or(0);
        let mut colors = vec![None; len];
        for l in layers.iter().filter(|l| l.visible) {
            colors[l.id.index()] = Some(l.color);
        }
        let summary = layers
            .iter()
            .filter(|l| l.visible)
            .min_by_key(|l| l.z_order)
            .map(|l| (l.id, l.color));
        Self {
            layout,
            colors,
            summary,
            xprobe,
            view: None,
            zoom: None,
            max_depth: None,
            items: Vec::new(),
        }
    }

    fn into_scene(self, layers: Vec<Layer>) -> Scene {
        let mut scene = Scene::new(ModuleId(0), self.layout.title.clone());
        scene.layers = layers;
        scene.items = self.items;
        scene.bounds = self.layout.bounds;
        scene.isotropic_svg = true;
        scene
    }

    fn design_ref(&self, r: PhysRef) -> DesignRef {
        match (self.xprobe, r) {
            (Some(x), r) => x.resolve(r),
            (None, PhysRef::Component(id)) => DesignRef::PhysicalCell(id),
            (None, PhysRef::Net(id)) => DesignRef::PhysicalNet(id),
        }
    }

    /// Emits cell `idx` placed by `xform` (cell-local chip -> top chip).
    fn cell(&mut self, idx: usize, xform: Affine2d, depth: usize, comp: Option<u32>) {
        let layout = self.layout;
        let cell = &layout.cells[idx];
        let local_view = self
            .view
            .map(|v| invert(xform).map_or(cell.local_bbox, |inv| inv.apply_aabb(v)));
        match local_view {
            Some(v) => {
                let env = AABB::from_corners([v.min_x, v.min_y], [v.max_x, v.max_y]);
                for e in cell.shape_tree.locate_in_envelope_intersecting(env) {
                    self.shape(&cell.shapes[e.index], xform, comp);
                }
            }
            None => {
                for s in &cell.shapes {
                    self.shape(s, xform, comp);
                }
            }
        }
        for r in &cell.refs {
            self.cell_ref(r, xform, local_view, depth, comp);
        }
    }

    fn shape(&mut self, s: &PhysShape, xform: Affine2d, comp: Option<u32>) {
        let Some(color) = self.colors.get(s.layer.index()).copied().flatten() else {
            return;
        };
        let world = chip_aabb_to_world(xform.apply_aabb(s.bbox));
        if let Some(zoom) = self.zoom {
            let (w, h) = match s.geom {
                PhysGeom::Via(_) => (VIA_MARKER, VIA_MARKER),
                _ => (world.width(), world.height()),
            };
            let label = matches!(s.geom, PhysGeom::Label { .. });
            if !label && w * zoom < SHAPE_LOD_CELLS && h * zoom < SHAPE_LOD_CELLS {
                return;
            }
        }
        let to_world = |p: Point| chip_to_world(xform.apply(p));
        let fill = Some(color.with_opacity(FILL_ALPHA));
        let primitive = match &s.geom {
            PhysGeom::Rect(_) if axis_aligned(xform) => Primitive::Rect {
                min: Point::new(world.min_x, world.min_y),
                max: Point::new(world.max_x, world.max_y),
                fill,
                stroke: color,
                double_border: false,
            },
            PhysGeom::Rect(b) => Primitive::Polygon {
                points: [
                    Point::new(b.min_x, b.min_y),
                    Point::new(b.max_x, b.min_y),
                    Point::new(b.max_x, b.max_y),
                    Point::new(b.min_x, b.max_y),
                ]
                .map(to_world)
                .to_vec(),
                fill,
                stroke: color,
            },
            PhysGeom::Polygon(pts) => Primitive::Polygon {
                points: pts.iter().map(|&p| to_world(p)).collect(),
                fill,
                stroke: color,
            },
            PhysGeom::Via(p) => Primitive::Marker {
                pos: to_world(*p),
                kind: MarkerKind::Via,
                color,
            },
            PhysGeom::Label { pos, text, anchor } => Primitive::Label {
                pos: to_world(*pos),
                text: text.clone(),
                anchor: *anchor,
                color,
            },
        };
        let design_ref = s
            .ref_id
            .or(comp.map(PhysRef::Component))
            .map(|r| self.design_ref(r));
        self.items.push(SceneItem {
            layer: s.layer,
            design_ref,
            primitive,
        });
    }

    fn cell_ref(
        &mut self,
        r: &CellRef,
        xform: Affine2d,
        local_view: Option<Aabb>,
        depth: usize,
        comp: Option<u32>,
    ) {
        // `parent_bbox` covers every array instance in this cell's frame.
        let layout = self.layout;
        // An empty cell draws nothing, not even a collapsed box at its placement.
        if local_view.is_some_and(|v| !r.parent_bbox.intersects(v)) || !draws(layout, r.cell_idx) {
            return;
        }
        let child = &layout.cells[r.cell_idx];
        let comp = r.comp_id.or(comp);
        let base = Affine2d::from_gds(r.origin, r.angle_deg, r.reflect_x, r.mag);
        let (cols, rows) = (r.cols.max(1), r.rows.max(1));
        let (col_range, row_range) = match local_view {
            Some(v) => match array_range(r, base.apply_aabb(child.local_bbox), v) {
                Some(ranges) => ranges,
                None => return,
            },
            None => (0..=cols - 1, 0..=rows - 1),
        };
        let place = |c: u32, row: u32| {
            let (c, row) = (f64::from(c), f64::from(row));
            Affine2d {
                tx: base.tx + c * r.col_step.x + row * r.row_step.x,
                ty: base.ty + c * r.col_step.y + row * r.row_step.y,
                ..base
            }
            .then(xform)
        };
        let size = place(0, 0).apply_aabb(child.local_bbox);
        let tiny = self.zoom.is_some_and(|z| {
            size.width() * z < CELL_LOD_CELLS && size.height() * z < CELL_LOD_CELLS
        });
        let (c0, c1, r0, r1) = (
            *col_range.start(),
            *col_range.end(),
            *row_range.start(),
            *row_range.end(),
        );
        if tiny && (c1 > c0 || r1 > r0) {
            // A block of sub-cell instances reads as one box; the corner
            // instances bound the whole block.
            let block = [(c0, r0), (c1, r0), (c0, r1), (c1, r1)]
                .map(|(c, row)| place(c, row).apply_aabb(child.local_bbox))
                .into_iter()
                .reduce(Aabb::union);
            if let Some(b) = block {
                self.summary_box(b, comp);
            }
            return;
        }
        let collapse = tiny || self.max_depth.is_some_and(|m| depth >= m);
        for row in row_range {
            for c in col_range.clone() {
                let inst = place(c, row);
                let bbox = inst.apply_aabb(child.local_bbox);
                if self.view.is_some_and(|v| !bbox.intersects(v)) {
                    continue;
                }
                if collapse {
                    self.summary_box(bbox, comp);
                } else {
                    self.cell(r.cell_idx, inst, depth + 1, comp);
                }
            }
        }
    }

    fn summary_box(&mut self, chip_bbox: Aabb, comp: Option<u32>) {
        let Some((layer, color)) = self.summary else {
            return;
        };
        let b = chip_aabb_to_world(chip_bbox);
        let design_ref = comp.map(|c| self.design_ref(PhysRef::Component(c)));
        self.items.push(SceneItem {
            layer,
            design_ref,
            primitive: Primitive::Rect {
                min: Point::new(b.min_x, b.min_y),
                max: Point::new(b.max_x, b.max_y),
                fill: None,
                stroke: color,
                double_border: false,
            },
        });
    }
}

/// Column and row ranges of array `r` whose instances can intersect `view`
/// (parent frame), given the bounding box `b0` of instance (0, 0); `None`
/// when no instance can.
fn array_range(
    r: &CellRef,
    b0: Aabb,
    view: Aabb,
) -> Option<(RangeInclusive<u32>, RangeInclusive<u32>)> {
    // Instance (c, row) is offset by o = c * cs + row * rs and intersects the
    // view iff o lies in this rectangle; map its corners to lattice coordinates.
    let (min_o, max_o) = (
        Point::new(view.min_x - b0.max_x, view.min_y - b0.max_y),
        Point::new(view.max_x - b0.min_x, view.max_y - b0.min_y),
    );
    let (cs, rs) = (r.col_step, r.row_step);
    let det = cs.x * rs.y - cs.y * rs.x;
    let project = |p: Point, s: Point| {
        let n = s.x * s.x + s.y * s.y;
        if n > 0.0 {
            (p.x * s.x + p.y * s.y) / n
        } else {
            0.0
        }
    };
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for (x, y) in [
        (min_o.x, min_o.y),
        (max_o.x, min_o.y),
        (min_o.x, max_o.y),
        (max_o.x, max_o.y),
    ] {
        let uv = if det != 0.0 {
            [(x * rs.y - y * rs.x) / det, (cs.x * y - cs.y * x) / det]
        } else {
            let p = Point::new(x, y);
            [project(p, cs), project(p, rs)]
        };
        for i in 0..2 {
            lo[i] = lo[i].min(uv[i]);
            hi[i] = hi[i].max(uv[i]);
        }
    }
    let clamp = |lo: f64, hi: f64, n: u32| {
        let (lo, hi) = (lo.floor().max(0.0), hi.ceil().min(f64::from(n - 1)));
        (lo <= hi).then_some(lo as u32..=hi as u32)
    };
    Some((
        clamp(lo[0], hi[0], r.cols.max(1))?,
        clamp(lo[1], hi[1], r.rows.max(1))?,
    ))
}

/// Whether cell `idx` holds a shape, itself or through the cells it places.
fn draws(layout: &PhysicalLayout, idx: usize) -> bool {
    let cell = &layout.cells[idx];
    !cell.shapes.is_empty() || cell.refs.iter().any(|r| draws(layout, r.cell_idx))
}

/// The inverse transform, or `None` when it is singular or not finite.
fn invert(x: Affine2d) -> Option<Affine2d> {
    let det = x.a * x.d - x.b * x.c;
    let (a, b, c, d) = (x.d / det, -x.b / det, -x.c / det, x.a / det);
    let inv = Affine2d {
        a,
        b,
        c,
        d,
        tx: -(a * x.tx + b * x.ty),
        ty: -(c * x.tx + d * x.ty),
    };
    [inv.a, inv.b, inv.c, inv.d, inv.tx, inv.ty]
        .iter()
        .all(|v| v.is_finite())
        .then_some(inv)
}

/// Whether the transform keeps rectangles axis-aligned (multiples of 90°).
fn axis_aligned(x: Affine2d) -> bool {
    const EPS: f64 = 1e-9;
    (x.b.abs() < EPS && x.c.abs() < EPS) || (x.a.abs() < EPS && x.d.abs() < EPS)
}
