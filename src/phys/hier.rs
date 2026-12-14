//! Hierarchical viewport, overview and export queries over a `PhysicalLayout`.
//!
//! Cells are walked from the top with composed chip-space transforms; each
//! cell's per-layer BVH returns only the shapes under the viewport that are
//! big enough to see, `AREF` arrays visit only the rows and columns that
//! intersect it, and instances that are too small on screen collapse to a
//! single bounding box.

use std::collections::HashSet;
use std::ops::RangeInclusive;

use anyhow::{Result, bail};

use crate::ir::{DesignRef, ModuleId};
use crate::phys::{
    Affine2d, CellRef, CrossProbeMap, PhysCellDef, PhysGeom, PhysRef, PhysShape, PhysicalLayout,
    REF_TREE_MIN, ShapeKind, chip_aabb_to_world, chip_to_world, world_aabb_to_chip,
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
        let mut scene = Scene::empty();
        self.query_viewport_into(view_world, zoom, max_depth, xprobe, &mut scene);
        scene
    }

    /// [`PhysicalLayout::query_viewport`] written over `scene`, reusing the
    /// allocations of its `items` and `layers`.
    pub fn query_viewport_into(
        &self,
        view_world: Aabb,
        zoom: f64,
        max_depth: Option<usize>,
        xprobe: Option<&CrossProbeMap>,
        scene: &mut Scene,
    ) {
        scene.module_id = ModuleId(0);
        scene.title.clone_from(&self.title);
        scene.layers.clone_from(&self.layers);
        scene.items.clear();
        scene.bounds = self.bounds;
        scene.isotropic_svg = true;
        // A depth limit hides the cells below it; the whole-die map would show them.
        scene.die_map = if max_depth.is_none() {
            self.die_map.clone()
        } else {
            None
        };
        let mut walk = Walk::new(self, &self.layers, xprobe, &mut scene.items);
        walk.view = Some(world_aabb_to_chip(view_world));
        walk.zoom = Some(zoom);
        walk.max_depth = max_depth;
        walk.cell(self.top_cell, Affine2d::IDENTITY, 0, None);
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
        let mut scene = Scene {
            title: self.title.clone(),
            layers,
            bounds: self.bounds,
            isotropic_svg: true,
            ..Scene::empty()
        };
        let mut walk = Walk::new(self, &scene.layers, None, &mut scene.items);
        walk.cell(self.top_cell, Affine2d::IDENTITY, 0, None);
        Ok(scene)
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
    items: &'a mut Vec<SceneItem>,
    /// `cell_draws` of cells without `has_geometry`, sized on first use.
    draws_cache: Vec<Option<bool>>,
    /// DEF ports already named: a port on several layers is named once.
    named_ports: HashSet<u32>,
}

impl<'a> Walk<'a> {
    fn new(
        layout: &'a PhysicalLayout,
        layers: &[Layer],
        xprobe: Option<&'a CrossProbeMap>,
        items: &'a mut Vec<SceneItem>,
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
            items,
            draws_cache: Vec::new(),
            named_ports: HashSet::new(),
        }
    }

    /// Whether cell `idx` holds a shape, itself or through the cells it places.
    fn cell_draws(&mut self, idx: usize) -> bool {
        let layout = self.layout;
        if let Some(draws) = layout.cells[idx].has_geometry {
            return draws;
        }
        if self.draws_cache.is_empty() {
            self.draws_cache = vec![None; layout.cells.len()];
        }
        if let Some(draws) = self.draws_cache[idx] {
            return draws;
        }
        let draws = layout.cells[idx]
            .refs
            .iter()
            .any(|r| self.cell_draws(r.cell_idx));
        self.draws_cache[idx] = Some(draws);
        draws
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
        let identity = xform == Affine2d::IDENTITY;
        let local_view = self.view.map(|v| {
            if identity {
                v
            } else {
                invert(xform).map_or(cell.local_bbox, |inv| inv.apply_aabb(v))
            }
        });
        match local_view {
            Some(v) => self.indexed_shapes(cell, v, xform, identity, comp),
            None => {
                for s in &cell.shapes {
                    self.shape(s, xform, identity, comp);
                }
            }
        }
        match local_view {
            Some(v) if cell.refs.len() > REF_TREE_MIN && !cell.ref_tree.is_empty() => {
                // Visited in `refs` order, as a scan would.
                let mut hits = Vec::new();
                cell.ref_tree.query(0, v, &|_| true, &mut |i| hits.push(i));
                hits.sort_unstable();
                for i in hits {
                    let r = &cell.refs[i as usize];
                    self.cell_ref(r, xform, identity, local_view, depth, comp);
                }
            }
            _ => {
                for r in &cell.refs {
                    self.cell_ref(r, xform, identity, local_view, depth, comp);
                }
            }
        }
    }

    /// The shapes of `cell` under `view` (cell-local), layer by layer: a
    /// hidden layer is skipped whole, and so is a subtree whose largest shape
    /// would be dropped by `shape`'s LOD test however it is placed.
    fn indexed_shapes(
        &mut self,
        cell: &PhysCellDef,
        view: Aabb,
        xform: Affine2d,
        identity: bool,
        comp: Option<u32>,
    ) {
        // No placed width or height exceeds the local one times the larger row sum.
        let scale = (xform.a.abs() + xform.b.abs()).max(xform.c.abs() + xform.d.abs());
        let zoom = self.zoom;
        let sized = |extent: f64| zoom.is_none_or(|z| extent * scale * z >= SHAPE_LOD_CELLS);
        let any = |_: f64| true;
        let index = &cell.shape_tree;
        for &(layer, kind, root) in &index.roots {
            if self.colors.get(layer.index()).copied().flatten().is_none() {
                continue;
            }
            let mut emit = |i: u32| {
                let s = &cell.shapes[i as usize];
                if s.bbox().intersects(view) {
                    self.shape(s, xform, identity, comp);
                }
            };
            match kind {
                ShapeKind::Sized => index.tree.query(root, view, &sized, &mut emit),
                // Via markers have one size at every placement.
                ShapeKind::Via if zoom.is_some_and(|z| VIA_MARKER * z < SHAPE_LOD_CELLS) => {}
                ShapeKind::Via | ShapeKind::Label => index.tree.query(root, view, &any, &mut emit),
            }
        }
    }

    fn shape(&mut self, s: &PhysShape, xform: Affine2d, identity: bool, comp: Option<u32>) {
        let Some(color) = self.colors.get(s.layer.index()).copied().flatten() else {
            return;
        };
        let bbox = s.bbox();
        let world = chip_aabb_to_world(if identity {
            bbox
        } else {
            xform.apply_aabb(bbox)
        });
        if let Some(zoom) = self.zoom {
            let small = |w: f64, h: f64, min: f64| w * zoom < min && h * zoom < min;
            let hidden = match &s.geom {
                PhysGeom::Via(_) => small(VIA_MARKER, VIA_MARKER, SHAPE_LOD_CELLS),
                // A component's name shows while its known outline would be expanded.
                PhysGeom::Label(_) => self
                    .sized_component(s.ref_id)
                    .is_some_and(|b| small(b.width(), b.height(), CELL_LOD_CELLS)),
                _ => small(world.width(), world.height(), SHAPE_LOD_CELLS),
            };
            if hidden {
                return;
            }
        }
        if let PhysGeom::Label(l) = &s.geom
            && let Some(id) = l.port_id
            && !self.named_ports.insert(id)
        {
            return;
        }
        let to_world = |p: Point| chip_to_world(if identity { p } else { xform.apply(p) });
        let fill = Some(color.with_opacity(FILL_ALPHA));
        let primitive = match &s.geom {
            PhysGeom::Rect(_) if identity || axis_aligned(xform) => Primitive::Rect {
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
            PhysGeom::Label(l) => Primitive::Label {
                pos: to_world(l.pos),
                text: l.text.clone(),
                anchor: l.anchor,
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

    /// World outline of component `r` when its size is known.
    fn sized_component(&self, r: Option<PhysRef>) -> Option<Aabb> {
        match r? {
            PhysRef::Component(id) => self
                .layout
                .component(id)
                .filter(|c| c.has_lef_size)
                .map(|c| c.bbox),
            PhysRef::Net(_) => None,
        }
    }

    fn cell_ref(
        &mut self,
        r: &CellRef,
        xform: Affine2d,
        identity: bool,
        local_view: Option<Aabb>,
        depth: usize,
        comp: Option<u32>,
    ) {
        // `parent_bbox` covers every array instance in this cell's frame.
        let layout = self.layout;
        // An empty cell draws nothing, not even a collapsed box at its placement.
        if local_view.is_some_and(|v| !r.parent_bbox.intersects(v)) || !self.cell_draws(r.cell_idx)
        {
            return;
        }
        let child = &layout.cells[r.cell_idx];
        let comp = r.comp_id.or(comp);
        let base = Affine2d::from_gds(r.origin, r.angle_deg, r.reflect_x, r.mag);
        let zoom = self.zoom;
        let tiny = |b: Aabb| {
            zoom.is_some_and(|z| b.width() * z < CELL_LOD_CELLS && b.height() * z < CELL_LOD_CELLS)
        };
        let deep = self.max_depth.is_some_and(|m| depth >= m);
        if !r.is_array() {
            // One placement: no lattice to search.
            let inst = if identity { base } else { base.then(xform) };
            let bbox = inst.apply_aabb(child.local_bbox);
            if self.view.is_none_or(|v| bbox.intersects(v)) {
                if tiny(bbox) || deep {
                    self.summary_box(bbox, comp);
                } else {
                    self.cell(r.cell_idx, inst, depth + 1, comp);
                }
            }
            return;
        }
        let (cols, rows) = (r.cols().max(1), r.rows().max(1));
        let (col_step, row_step) = (r.col_step(), r.row_step());
        let (col_range, row_range) = match local_view {
            Some(v) => match array_range(r, base.apply_aabb(child.local_bbox), v) {
                Some(ranges) => ranges,
                None => return,
            },
            None => (0..=cols - 1, 0..=rows - 1),
        };
        let place = |c: u32, row: u32| {
            let (c, row) = (f64::from(c), f64::from(row));
            let inst = Affine2d {
                tx: base.tx + c * col_step.x + row * row_step.x,
                ty: base.ty + c * col_step.y + row * row_step.y,
                ..base
            };
            if identity { inst } else { inst.then(xform) }
        };
        let tiny = tiny(place(0, 0).apply_aabb(child.local_bbox));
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
        let collapse = tiny || deep;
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
pub(crate) fn array_range(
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
    let (cs, rs) = (r.col_step(), r.row_step());
    let (cols, rows) = (r.cols().max(1), r.rows().max(1));
    let det = cs.x * rs.y - cs.y * rs.x;
    let corners = [
        (min_o.x, min_o.y),
        (max_o.x, min_o.y),
        (min_o.x, max_o.y),
        (max_o.x, max_o.y),
    ];
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    if det != 0.0 {
        for (x, y) in corners {
            let uv = [(x * rs.y - y * rs.x) / det, (cs.x * y - cs.y * x) / det];
            for i in 0..2 {
                lo[i] = lo[i].min(uv[i]);
                hi[i] = hi[i].max(uv[i]);
            }
        }
    } else {
        // Collinear steps: every offset lies on the line along the longer
        // step, where column c and row j sit at `c * a + j * b`. Each axis
        // keeps the indices that some index of the other axis brings into
        // the window's span [t0, t1] on that line.
        let dir = if cs.x * cs.x + cs.y * cs.y >= rs.x * rs.x + rs.y * rs.y {
            cs
        } else {
            rs
        };
        let n = dir.x * dir.x + dir.y * dir.y;
        let t = |x: f64, y: f64| {
            if n > 0.0 {
                (x * dir.x + y * dir.y) / n
            } else {
                0.0
            }
        };
        let (mut t0, mut t1) = (f64::INFINITY, f64::NEG_INFINITY);
        for (x, y) in corners {
            t0 = t0.min(t(x, y));
            t1 = t1.max(t(x, y));
        }
        let (a, b) = (t(cs.x, cs.y), t(rs.x, rs.y));
        // Indices k with `own * k` in [t0 - other * j, t1 - other * j] for some j < other_n;
        // a zero step keeps index 0 only, its copies all coincide.
        let span = |own: f64, other: f64, other_n: u32| {
            let reach = other * f64::from(other_n - 1);
            let (lo, hi) = (t0 - reach.max(0.0), t1 - reach.min(0.0));
            if own > 0.0 {
                (lo / own, hi / own)
            } else if own < 0.0 {
                (hi / own, lo / own)
            } else {
                (0.0, 0.0)
            }
        };
        ((lo[0], hi[0]), (lo[1], hi[1])) = (span(a, b, rows), span(b, a, cols));
    }
    let clamp = |lo: f64, hi: f64, n: u32| {
        let (lo, hi) = (lo.floor().max(0.0), hi.ceil().min(f64::from(n - 1)));
        (lo <= hi).then_some(lo as u32..=hi as u32)
    };
    Some((clamp(lo[0], hi[0], cols)?, clamp(lo[1], hi[1], rows)?))
}

/// The inverse transform, or `None` when it is singular or not finite.
pub(crate) fn invert(x: Affine2d) -> Option<Affine2d> {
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
