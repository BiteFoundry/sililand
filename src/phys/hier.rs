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
/// Most shapes and boxes the minimap overview keeps (about 1 MiB of items).
const OVERVIEW_ITEM_BUDGET: usize = 16_384;
/// Most unselectable shapes a viewer query keeps (about 4 MiB of items).
pub(crate) const VIEWPORT_ITEM_BUDGET: usize = 65_536;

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
        self.query_into(view_world, zoom, max_depth, xprobe, None, scene);
    }

    /// [`PhysicalLayout::query_viewport_into`] keeping at most `max_items`
    /// of the Rect, Polygon and Via shapes nothing selects (no `ref_id`, no
    /// placing component): up to that many it emits exactly what the
    /// unbudgeted query does. Selectable shapes, labels and collapsed
    /// instances always stay.
    pub(crate) fn query_viewport_budgeted_into(
        &self,
        view_world: Aabb,
        zoom: f64,
        max_depth: Option<usize>,
        xprobe: Option<&CrossProbeMap>,
        max_items: usize,
        scene: &mut Scene,
    ) {
        let budget = Budget::new(max_items, false, &self.layers);
        self.query_into(view_world, zoom, max_depth, xprobe, Some(budget), scene);
    }

    /// The viewport query; past `budget` candidates a second walk keeps an
    /// even share of each layer's. Returns whether it did.
    fn query_into(
        &self,
        view_world: Aabb,
        zoom: f64,
        max_depth: Option<usize>,
        xprobe: Option<&CrossProbeMap>,
        budget: Option<Budget>,
        scene: &mut Scene,
    ) -> bool {
        scene.module_id = ModuleId(0);
        scene.title.clone_from(&self.title);
        scene.layers.clone_from(&self.layers);
        scene.bounds = self.bounds;
        scene.isotropic_svg = true;
        // A depth limit hides the cells below it; the whole-die map would show them.
        scene.die_map = if max_depth.is_none() {
            self.die_map.clone()
        } else {
            None
        };
        let walk = |items: &mut Vec<SceneItem>, budget: Option<Budget>| -> Option<Budget> {
            items.clear();
            let mut walk = Walk::new(self, &self.layers, xprobe, items);
            walk.view = Some(world_aabb_to_chip(view_world));
            walk.zoom = Some(zoom);
            walk.max_depth = max_depth;
            walk.budget = budget;
            walk.cell(self.top_cell, Affine2d::IDENTITY, 0, None);
            walk.budget
        };
        // The first walk emits everything while it counts; only an overflow
        // walks again, from a fresh state, with the counts it found.
        match walk(&mut scene.items, budget) {
            Some(counted) if counted.total > counted.max => {
                walk(&mut scene.items, Some(counted.sampling()));
                true
            }
            _ => false,
        }
    }

    /// Whole chip at minimap detail: one level of hierarchy, small shapes
    /// dropped, and at most `OVERVIEW_ITEM_BUDGET` shapes and boxes besides labels.
    pub fn overview_scene(&self) -> Scene {
        let span = self.bounds.width().max(self.bounds.height());
        // A single point has no extent to fit; any finite zoom shows it.
        let zoom = OVERVIEW_CELLS / if span > 0.0 { span } else { 1.0 };
        let mut scene = Scene::empty();
        let budget = Budget::new(OVERVIEW_ITEM_BUDGET, true, &self.layers);
        if self.query_into(self.bounds, zoom, Some(1), None, Some(budget), &mut scene) {
            // Kept until the layout or a layer changes; the overflow walk grew it.
            scene.items.shrink_to_fit();
        }
        scene
    }

    /// Every shape of the top cell on the requested layers (all when `None`),
    /// without screen LOD, for isotropic SVG export.
    pub fn export_scene(&self, layer_filter: Option<&[String]>) -> Result<Scene> {
        let layers = match layer_filter {
            Some(names) => self.filter_layers(names)?,
            None => self.layers.clone(),
        };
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

    /// A copy of the layers with exactly `names` visible (ASCII case
    /// insensitive); an unknown name is an error listing the available ones.
    pub fn filter_layers(&self, names: &[String]) -> Result<Vec<Layer>> {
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
        let mut layers = self.layers.clone();
        for l in &mut layers {
            l.visible = names.iter().any(|n| l.name.eq_ignore_ascii_case(n));
        }
        Ok(layers)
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
    budget: Option<Budget>,
}

/// A cap on the shapes one query emits. The first walk counts each layer's
/// candidates; past `max`, a second walk keeps `quotas[slot]` of them,
/// spread evenly over the order the walk meets them in.
struct Budget {
    max: usize,
    /// Every Rect, Polygon, Via and collapsed box is a candidate (the
    /// overview), or only the shapes nothing selects (the viewer).
    all: bool,
    /// Candidates per `LayerId::index()`; the last slot counts collapsed boxes.
    hits: Vec<usize>,
    total: usize,
    /// Second walk: what each slot keeps, and how many of its hits came so far.
    sample: Option<(Vec<usize>, Vec<usize>)>,
}

impl Budget {
    fn new(max: usize, all: bool, layers: &[Layer]) -> Self {
        let slots = layers.iter().map(|l| l.id.index() + 1).max().unwrap_or(0) + 1;
        Self {
            max,
            all,
            hits: vec![0; slots],
            total: 0,
            sample: None,
        }
    }

    /// The second walk's budget: each slot with a hit keeps one (while there
    /// is room for one each), the rest is shared in proportion to the hits
    /// beyond that.
    fn sampling(mut self) -> Self {
        let slots = self.hits.iter().filter(|&&h| h > 0).count();
        let quotas = if slots > self.max {
            let mut room = self.max;
            (self.hits.iter())
                .map(|&h| {
                    let q = usize::from(h > 0 && room > 0);
                    room -= q;
                    q
                })
                .collect()
        } else {
            // `total > max >= slots`, so `spare > rest` and no quota exceeds its hits.
            let (rest, spare) = ((self.max - slots) as u128, (self.total - slots) as u128);
            (self.hits.iter())
                .map(|&h| match h {
                    0 => 0,
                    h => 1 + (rest * (h - 1) as u128 / spare) as usize,
                })
                .collect()
        };
        self.sample = Some((quotas, vec![0; self.hits.len()]));
        self
    }

    /// Takes a candidate of `slot`; whether it is emitted.
    fn admit(&mut self, slot: usize) -> bool {
        let Some((quotas, seen)) = &mut self.sample else {
            self.hits[slot] += 1;
            self.total += 1;
            return self.total <= self.max;
        };
        let (n, q, h) = (
            seen[slot] as u128,
            quotas[slot] as u128,
            self.hits[slot] as u128,
        );
        seen[slot] += 1;
        // Exactly `q` of the `h` hits step this floor up.
        (n + 1) * q / h > n * q / h
    }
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
            budget: None,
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
        if let Some(budget) = &mut self.budget
            && !matches!(s.geom, PhysGeom::Label(_))
            && (budget.all || (s.ref_id.is_none() && comp.is_none()))
            && !budget.admit(s.layer.index())
        {
            return;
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
        if let Some(budget) = self.budget.as_mut().filter(|b| b.all)
            && !budget.admit(budget.hits.len() - 1)
        {
            return;
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lab::{LessonPayload, load_lesson};
    use crate::phys::spef::apply_layout_rc_overlay;
    use crate::scene::Anchor;

    const MET1: LayerId = LayerId::PHYS_BASE;
    const MET2: LayerId = LayerId(LayerId::PHYS_BASE.0 + 1);
    const MET3: LayerId = LayerId(LayerId::PHYS_BASE.0 + 2);

    fn layers() -> Vec<Layer> {
        [("met1", MET1, 20), ("met2", MET2, 30), ("met3", MET3, 40)]
            .into_iter()
            .map(|(name, id, z_order)| Layer {
                id,
                name: name.into(),
                z_order,
                visible: true,
                color: Rgba::rgb(120, 160, 220),
                opacity: 255,
            })
            .collect()
    }

    fn rect(layer: LayerId, b: Aabb) -> PhysShape {
        PhysShape {
            layer,
            ref_id: None,
            geom: PhysGeom::Rect(b),
        }
    }

    /// `n` squares of side `side` on `layer`, 1000 to a row, `2 * side` apart.
    fn grid(layer: LayerId, n: usize, side: f64) -> Vec<PhysShape> {
        (0..n)
            .map(|i| {
                let (x, y) = (
                    (i % 1000) as f64 * 2.0 * side,
                    (i / 1000) as f64 * 2.0 * side,
                );
                rect(layer, Aabb::new(x, y, x + side, y + side))
            })
            .collect()
    }

    fn sref(cells: &[PhysCellDef], cell_idx: usize, at: Point, angle: f64, mag: f64) -> CellRef {
        let xform = Affine2d::from_gds(at, angle, false, mag);
        CellRef {
            cell_idx,
            comp_id: None,
            origin: at,
            angle_deg: angle,
            reflect_x: false,
            mag,
            array: None,
            parent_bbox: xform.apply_aabb(cells[cell_idx].local_bbox),
        }
    }

    /// The last cell is the top.
    fn layout(cells: Vec<PhysCellDef>) -> PhysicalLayout {
        let top_cell = cells.len() - 1;
        PhysicalLayout {
            title: "budget".into(),
            top_cell,
            bounds: chip_aabb_to_world(cells[top_cell].local_bbox),
            layers: layers(),
            cells,
            components: Vec::new(),
            nets: Vec::new(),
            divider_char: '/',
            bus_bit_chars: ('[', ']'),
            die_map: None,
        }
    }

    fn flat(shapes: Vec<PhysShape>) -> PhysicalLayout {
        layout(vec![PhysCellDef::new("top", shapes, Vec::new())])
    }

    fn full(chip: &PhysicalLayout, zoom: f64, xprobe: Option<&CrossProbeMap>) -> Scene {
        chip.query_viewport(chip.bounds, zoom, None, xprobe)
    }

    fn budgeted(
        chip: &PhysicalLayout,
        zoom: f64,
        xprobe: Option<&CrossProbeMap>,
        max: usize,
    ) -> Scene {
        let mut scene = Scene::empty();
        chip.query_viewport_budgeted_into(chip.bounds, zoom, None, xprobe, max, &mut scene);
        scene
    }

    /// `part`'s items appear in `whole` in the same order.
    fn ordered_subset(part: &Scene, whole: &Scene) -> bool {
        let mut rest = whole.items.iter();
        part.items.iter().all(|a| rest.any(|b| a == b))
    }

    fn on(scene: &Scene, layer: LayerId) -> usize {
        scene.items.iter().filter(|i| i.layer == layer).count()
    }

    fn label(i: &SceneItem) -> bool {
        matches!(i.primitive, Primitive::Label { .. })
    }

    /// Items the budget may drop.
    fn dropped(i: &SceneItem) -> bool {
        i.design_ref.is_none() && !label(i)
    }

    fn kept_by(s: &Scene, keep: fn(&SceneItem) -> bool) -> Vec<SceneItem> {
        s.items.iter().filter(|i| keep(i)).cloned().collect()
    }

    /// Past the budget, the kept shapes are the query's own, in its order,
    /// within the budget, with every layer that had one.
    fn assert_sampled(chip: &PhysicalLayout, zoom: f64, max: usize) -> Scene {
        let (all, kept) = (full(chip, zoom, None), budgeted(chip, zoom, None, max));
        assert!(kept_by(&all, dropped).len() > max && kept_by(&kept, dropped).len() <= max);
        assert!(ordered_subset(&kept, &all));
        for l in [MET1, MET2, MET3] {
            assert_eq!(on(&kept, l) > 0, on(&all, l) > 0, "{l:?}");
        }
        assert_eq!((&kept.layers, kept.bounds), (&all.layers, all.bounds));
        kept
    }

    #[test]
    fn budgeted_query_exact_boundary_and_sparse_layer_preservation() {
        let budget = VIEWPORT_ITEM_BUDGET;
        let wires = grid(MET1, budget + 1, 1.0);
        for n in [budget - 1, budget] {
            let chip = flat(wires[..n].to_vec());
            assert_eq!(budgeted(&chip, 1.0, None, budget), full(&chip, 1.0, None));
        }
        let kept = assert_sampled(&flat(wires.clone()), 1.0, budget);
        assert_eq!(kept.items.len(), budget);
        // One shape on a layer of its own outlives 65,537 on another.
        let mut shapes = wires;
        shapes.push(rect(MET2, Aabb::new(0.0, -3.0, 1.0, -2.0)));
        let kept = assert_sampled(&flat(shapes), 1.0, budget);
        assert_eq!((on(&kept, MET1), on(&kept, MET2)), (budget - 1, 1));

        // A hidden layer counts for nothing.
        let mut shapes = grid(MET2, 1000, 1.0);
        shapes.extend(grid(MET1, 100, 1.0));
        let mut chip = flat(shapes);
        chip.layers[1].visible = false;
        assert_eq!(budgeted(&chip, 1.0, None, 100), full(&chip, 1.0, None));

        // A child too small to see unless magnified, rotated and placed
        // twice: only the magnified copy's squares count, the via of both.
        let mut child = grid(MET1, 400, 0.25);
        child.push(rect(MET2, Aabb::new(0.0, -1.0, 0.25, -0.75)));
        child.push(PhysShape {
            layer: MET3,
            ref_id: None,
            geom: PhysGeom::Via(Point::new(0.0, -2.0)),
        });
        let mut cells = vec![PhysCellDef::new("child", child, Vec::new())];
        let refs = vec![
            sref(&cells, 0, Point::new(0.0, 0.0), 90.0, 2.0),
            sref(&cells, 0, Point::new(500.0, 0.0), 0.0, 1.0),
        ];
        cells.push(PhysCellDef::new("top", Vec::new(), refs));
        let chip = layout(cells);
        let all = full(&chip, 1.0, None);
        assert_eq!((all.items.len(), on(&all, MET3)), (403, 2));
        assert_eq!(budgeted(&chip, 1.0, None, 403), all);
        // One each, then 399 shared by the hits beyond it: 398 + 0 + 0.
        let kept = assert_sampled(&chip, 1.0, 402);
        assert_eq!(
            (on(&kept, MET1), on(&kept, MET2), on(&kept, MET3)),
            (399, 1, 1)
        );
        assert_sampled(&chip, 1.0, 3);
        // Fewer places than layers: the first layers keep one each.
        let kept = budgeted(&chip, 1.0, None, 2);
        assert_eq!(
            (on(&kept, MET1), on(&kept, MET2), on(&kept, MET3)),
            (1, 1, 0)
        );

        // A port on two layers is named once, however many shapes are dropped.
        let mut shapes = grid(MET1, 500, 1.0);
        for layer in [MET1, MET2] {
            shapes.push(PhysShape {
                layer,
                ref_id: None,
                geom: PhysGeom::port_label(Point::new(1.0, 1.0), "clk", Anchor::Center, 7),
            });
        }
        let chip = flat(shapes);
        let kept = assert_sampled(&chip, 1.0, 100);
        assert_eq!(kept_by(&kept, label).len(), 1);
        assert_eq!(
            kept_by(&kept, label),
            kept_by(&full(&chip, 1.0, None), label)
        );

        // Two placements of 40,000 squares share one budget, and both show.
        let mut cells = vec![PhysCellDef::new(
            "half",
            grid(MET1, 40_000, 1.0),
            Vec::new(),
        )];
        let refs = vec![
            sref(&cells, 0, Point::new(0.0, 0.0), 0.0, 1.0),
            sref(&cells, 0, Point::new(0.0, -200.0), 0.0, 1.0),
        ];
        cells.push(PhysCellDef::new("top", Vec::new(), refs));
        let chip = layout(cells);
        let kept = assert_sampled(&chip, 1.0, budget);
        let lower = |i: &&SceneItem| i.bounds().min_y > 0.0;
        let below = kept.items.iter().filter(lower).count();
        assert!(below > 0 && below < kept.items.len(), "{below} below");

        // The overview keeps 16,384 of every visible shape, the sparse layer too.
        let mut shapes: Vec<PhysShape> = (0..20_000)
            .map(|i| {
                rect(
                    MET1,
                    Aabb::new(0.0, f64::from(i), 2000.0, f64::from(i) + 0.5),
                )
            })
            .collect();
        shapes.push(rect(MET2, Aabb::new(0.0, -2.0, 2000.0, -1.0)));
        let overview = flat(shapes).overview_scene();
        assert_eq!(overview.items.len(), OVERVIEW_ITEM_BUDGET);
        assert_eq!(overview.items.capacity(), OVERVIEW_ITEM_BUDGET);
        assert_eq!(on(&overview, MET2), 1);
    }

    #[test]
    fn budgeted_query_never_drops_selectable_refs_or_rc_targets() {
        let loaded = load_lesson(4).unwrap();
        let LessonPayload::Layout { phys, rtl } = loaded.payload else {
            panic!("lesson 4 is a layout");
        };
        let (mut chip, xprobe) = (*phys, rtl.map(|(_, x)| x));
        let spef = loaded.options.spef.unwrap();
        // 300 x 240 unselectable squares over the whole die, more than the budget.
        let die = chip.cells[chip.top_cell].local_bbox;
        let (dx, dy) = (die.width() / 300.0, die.height() / 240.0);
        let side = dx.min(dy) / 2.0;
        let layer = chip.layers.iter().find(|l| l.visible).unwrap().id;
        let top = &mut chip.cells[chip.top_cell];
        for i in 0..300 * 240 {
            let x = die.min_x + f64::from(i % 300) * dx;
            let y = die.min_y + f64::from(i / 300) * dy;
            top.shapes
                .push(rect(layer, Aabb::new(x, y, x + side, y + side)));
        }
        top.build_index();
        let zoom = 1.0 / side;
        let xprobe = xprobe.as_ref();
        let (all, kept) = (
            full(&chip, zoom, xprobe),
            budgeted(&chip, zoom, xprobe, VIEWPORT_ITEM_BUDGET),
        );
        fn selectable(i: &SceneItem) -> bool {
            i.design_ref.is_some()
        }
        assert!(kept_by(&kept, dropped).len() <= VIEWPORT_ITEM_BUDGET);
        assert!(kept_by(&all, dropped).len() > VIEWPORT_ITEM_BUDGET);
        let targets = kept_by(&all, selectable);
        assert!(targets.len() > 100, "{} selectable", targets.len());
        assert_eq!(kept_by(&kept, selectable), targets);
        assert_eq!(kept_by(&kept, label), kept_by(&all, label));
        assert!(ordered_subset(&kept, &all));
        // Clicks, and so `n` / `N` over the same hits, pick the same item.
        let step = targets.len() / 64 + 1;
        for t in targets.iter().step_by(step) {
            let at = t.bounds().center();
            assert_eq!(kept.hit_test(at, 0.5), all.hit_test(at, 0.5));
        }
        // The RC heatmap colours the same wires.
        let rc = |mut s: Scene| -> Vec<SceneItem> {
            apply_layout_rc_overlay(&mut s, &chip, xprobe, &spef);
            s.items.retain(|i| i.layer == LayerId::PARASITIC_RC);
            s.items
        };
        let heat = rc(all);
        assert!(!heat.is_empty());
        assert_eq!(rc(kept), heat);

        // Shapes a component places are its own: none are dropped.
        let mut cells = vec![PhysCellDef::new(
            "macro",
            grid(MET1, 70_000, 1.0),
            Vec::new(),
        )];
        let mut placed = sref(&cells, 0, Point::new(0.0, 0.0), 0.0, 1.0);
        placed.comp_id = Some(0);
        cells.push(PhysCellDef::new("top", Vec::new(), vec![placed]));
        let chip = layout(cells);
        assert_eq!(budgeted(&chip, 1.0, None, 1_000), full(&chip, 1.0, None));
    }
}
