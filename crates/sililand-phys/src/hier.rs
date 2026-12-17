//! Hierarchical viewport, overview and export queries over a `PhysicalLayout`.
//!
//! Cells are walked from the top with composed chip-space transforms; each
//! cell's per-layer BVH returns only the shapes under the viewport that are
//! big enough to see, `AREF` arrays visit only the rows and columns that
//! intersect it, and instances that are too small on screen collapse to a
//! single bounding box.

use std::ops::RangeInclusive;

use anyhow::{Context, Result, anyhow, bail};
use foldhash::{HashSet, HashSetExt};

use crate::{
    Affine2d, ArrayGrid, CellRef, CrossProbeMap, ORIGIN, PhysCellDef, PhysGeom, PhysRef, PhysShape,
    PhysicalLayout, REF_TREE_MIN, RepeatedGeom, ShapeKind, chip_aabb_to_world, chip_to_world,
    world_aabb_to_chip, world_to_chip,
};
use sililand_core::ir::{DesignRef, ModuleId};
use sililand_scene::{Aabb, Layer, LayerId, MarkerKind, Point, Primitive, Rgba, Scene, SceneItem};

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
#[doc(hidden)]
pub const VIEWPORT_ITEM_BUDGET: usize = 65_536;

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
    /// of the Rect, Polygon and Via shapes and collapsed boxes nothing
    /// selects (no `ref_id`, no placing component). A cluster of indexed
    /// placements too small to expand is drawn as one such box when every
    /// cell holding shapes holds one on a visible layer; otherwise, up to
    /// `max_items`, it emits exactly what the unbudgeted query does.
    /// Selectable shapes, labels and the boxes of components always stay;
    /// [`PhysicalLayout::pick_component_at`] finds the component under a
    /// cluster's box.
    #[doc(hidden)]
    pub fn query_viewport_budgeted_into(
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
        // walks again, from a fresh state, with the counts it found. With no
        // room at all the first walk has already left every candidate out.
        match walk(&mut scene.items, budget) {
            Some(counted) if counted.total > counted.max && counted.max > 0 => {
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
    /// without screen LOD, for isotropic SVG export. Its items and polygon
    /// points are counted first: an export too large to hold is an error
    /// before any of it is made.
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
        let (items, points) = walk.export_size(self.top_cell)?;
        let items = addressable::<SceneItem>(items, "shapes")?;
        addressable::<Point>(points, "polygon points")?;
        walk.items
            .try_reserve_exact(items)
            .with_context(|| format!("the export's {items} shapes do not fit in memory"))?;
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
            rtl => xprobe?.phys_matches(rtl),
        };
        refs.iter()
            .filter_map(|r| match *r {
                PhysRef::Component(id) => self.component(id).map(|c| c.bbox),
                PhysRef::Net(id) => self.net(id).and_then(|n| n.bbox),
            })
            .reduce(Aabb::union)
    }

    /// The component a click at `world_pt` selects when every placement
    /// that draws, down to `max_depth`, is its own box: the last one in
    /// `refs` order, depth first, that holds the point and has a component.
    /// A cluster of placements drawn as one box selects nothing itself.
    pub fn pick_component_at(&self, world_pt: Point, max_depth: Option<usize>) -> Option<u32> {
        let mut items = Vec::new();
        let mut walk = Walk::new(self, &self.layers, None, &mut items);
        walk.max_depth = max_depth;
        let mut picked = None;
        walk.pick(self.top_cell, world_to_chip(world_pt), 0, None, &mut picked);
        picked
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
    /// `shapes_show`, once known.
    shapes_show: Option<bool>,
    /// DEF ports already named: a port on several layers is named once.
    named_ports: HashSet<u32>,
    budget: Option<Budget>,
    /// `ref_tree` hits of the cells being walked, each cell's after its parent's.
    ref_hits: Vec<u32>,
    /// Lattice blocks and kept ordinals of the repetition being emitted.
    blocks: Vec<Block>,
    kept: Vec<u64>,
    /// Export: items and polygon points per cell, `None` until counted.
    sizes: Vec<Option<(u64, u64)>>,
}

/// Rows and columns of a lattice whose copies all meet a view.
type Block = (RangeInclusive<u32>, RangeInclusive<u32>);

/// A cap on the shapes one query emits. The first walk counts each layer's
/// candidates; past `max`, a second walk keeps a quota of them per slot,
/// spread evenly over the order the walk meets them in. Counts are `u128`:
/// one repetition alone may hold `(2^32 - 1)^2` copies.
struct Budget {
    max: u128,
    /// Every Rect, Polygon, Via and collapsed box is a candidate (the
    /// overview), or only the shapes and boxes nothing selects (the viewer).
    all: bool,
    /// Candidates per `LayerId::index()`; the last slot counts collapsed boxes.
    hits: Vec<u128>,
    total: u128,
    /// Second walk: each slot's quota of its hits.
    sample: Option<Vec<Quota>>,
}

/// Keeps `q` of `h` candidates met run by run, evenly: candidate `n` is
/// kept when `(n + 1) * q / h > n * q / h`, the `j`-th kept one being
/// `ceil((j + 1) * h / q) - 1`, found by quotient and remainder of `h / q`
/// so nothing overflows and only kept candidates are visited.
#[derive(Debug, Clone, Copy)]
struct Quota {
    q: u128,
    step: u128,
    rem: u128,
    /// Candidates met and kept so far.
    seen: u128,
    next: u128,
}

impl Quota {
    fn new(q: u128, h: u128) -> Self {
        let (step, rem) = (h.checked_div(q).unwrap_or(0), h.checked_rem(q).unwrap_or(0));
        Self {
            q,
            step,
            rem,
            seen: 0,
            next: 0,
        }
    }

    /// Meets the next `count` candidates; `keep` gets the offset of each kept one.
    fn take(&mut self, count: u64, mut keep: impl FnMut(u64)) {
        let end = self.seen + u128::from(count);
        while self.next < self.q {
            let m = self.next + 1;
            // `m * rem < q^2` and `m * step <= h`.
            let n = m * self.step + (m * self.rem).div_ceil(self.q) - 1;
            if n >= end {
                break;
            }
            keep((n - self.seen) as u64);
            self.next = m;
        }
        self.seen = end;
    }
}

impl Budget {
    fn new(max: usize, all: bool, layers: &[Layer]) -> Self {
        let slots = layers.iter().map(|l| l.id.index() + 1).max().unwrap_or(0) + 1;
        Self {
            max: max as u128,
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
        let slots = self.hits.iter().filter(|&&h| h > 0).count() as u128;
        let quotas: Vec<u128> = if slots > self.max {
            let mut room = self.max;
            (self.hits.iter())
                .map(|&h| {
                    let q = u128::from(h > 0 && room > 0);
                    room -= q;
                    q
                })
                .collect()
        } else {
            // `total > max >= slots`, so `spare > rest` and no quota exceeds its hits.
            let (rest, spare) = (self.max - slots, self.total - slots);
            (self.hits.iter())
                .map(|&h| match h {
                    0 => 0,
                    h => 1 + mul_div(rest, h - 1, spare),
                })
                .collect()
        };
        let quotas = quotas.iter().zip(&self.hits);
        self.sample = Some(quotas.map(|(&q, &h)| Quota::new(q, h)).collect());
        self
    }

    /// Takes a candidate of `slot`; whether it is emitted.
    fn admit(&mut self, slot: usize) -> bool {
        let mut kept = false;
        self.admit_run(slot, 1, |_| kept = true);
        kept
    }

    /// Takes `count` candidates of `slot` at once; `keep` gets the offset of
    /// each one emitted. The first walk emits up to `max` in all, the second
    /// each slot's quota, a zero quota without looking at the run.
    fn admit_run(&mut self, slot: usize, count: u64, mut keep: impl FnMut(u64)) {
        if let Some(quotas) = &mut self.sample {
            return quotas[slot].take(count, keep);
        }
        let room = self.max.saturating_sub(self.total).min(u128::from(count)) as u64;
        (0..room).for_each(&mut keep);
        self.hits[slot] = self.hits[slot].saturating_add(u128::from(count));
        self.total = self.total.saturating_add(u128::from(count));
    }
}

/// `a * b / d` rounded down, for `b <= d`, bit by bit so nothing overflows.
fn mul_div(a: u128, b: u128, d: u128) -> u128 {
    // Quotient and remainder by `d` plus `x <= d`: `r < d`, so one
    // subtraction brings the remainder back below `d`.
    let add = |(q, r): (u128, u128), x: u128| {
        let (sum, over) = r.overflowing_add(x);
        if over || sum >= d {
            (q + 1, sum.wrapping_sub(d))
        } else {
            (q, sum)
        }
    };
    // `b` times the bits of `a` read so far, from the top.
    let mut acc = (0, 0);
    for bit in (0..128 - a.leading_zeros()).rev() {
        acc = add((acc.0 << 1, acc.1), acc.1);
        if a >> bit & 1 == 1 {
            acc = add(acc, b);
        }
    }
    acc.0
}

/// `n` values of `T` as a `Vec` length, or the error that no `Vec` holds them.
fn addressable<T>(n: u64, what: &str) -> Result<usize> {
    let max = isize::MAX as usize / size_of::<T>().max(1);
    usize::try_from(n)
        .ok()
        .filter(|&n| n <= max)
        .with_context(|| format!("the export would hold {n} {what}, more than memory can address"))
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
            shapes_show: None,
            named_ports: HashSet::new(),
            budget: None,
            ref_hits: Vec::new(),
            blocks: Vec::new(),
            kept: Vec::new(),
            sizes: Vec::new(),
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
        let cell = &layout.cells[idx];
        let draws = (0..cell.ref_count()).any(|i| self.cell_draws(cell.ref_cell(i)));
        self.draws_cache[idx] = Some(draws);
        draws
    }

    /// Whether every cell holding shapes holds one on a visible layer, so
    /// that a box over a cluster of placements outlines only what is drawn.
    /// Once per walk, from the shapes alone.
    fn shapes_show(&mut self) -> bool {
        if let Some(show) = self.shapes_show {
            return show;
        }
        let visible = |l: LayerId| self.colors.get(l.index()).copied().flatten().is_some();
        let show = self.layout.cells.iter().all(|c| {
            c.shape_count() == 0
                || if c.shape_tree.size() == c.shape_count() {
                    c.shape_tree.roots.iter().any(|&(l, ..)| visible(l))
                } else {
                    c.layers().any(visible)
                }
        });
        self.shapes_show = Some(show);
        show
    }

    /// Items and polygon points a whole walk of cell `idx` emits at most,
    /// memoized; an error past `u64`.
    fn export_size(&mut self, idx: usize) -> Result<(u64, u64)> {
        if self.sizes.is_empty() {
            self.sizes = vec![None; self.layout.cells.len()];
        }
        if let Some(size) = self.sizes[idx] {
            return Ok(size);
        }
        let cell = &self.layout.cells[idx];
        let overflow = || anyhow!("the export would hold more than {} shapes", u64::MAX);
        let add = |(items, points): (u64, u64), (i, p): (u64, u64), n: u64| {
            let items = i.checked_mul(n).and_then(|i| items.checked_add(i));
            let points = p.checked_mul(n).and_then(|p| points.checked_add(p));
            items.zip(points).ok_or_else(overflow)
        };
        let mut size = (0, 0);
        for s in cell.shapes() {
            if self
                .colors
                .get(s.layer.index())
                .copied()
                .flatten()
                .is_none()
            {
                continue;
            }
            let (g, n) = match &s.geom {
                PhysGeom::Repeated(r) => (&r.geom, u64::from(r.grid.cols) * u64::from(r.grid.rows)),
                g => (g, 1),
            };
            let points = match g {
                PhysGeom::Polygon(pts) => pts.len() as u64,
                PhysGeom::Rect(_) => 4,
                _ => 0,
            };
            size = add(size, (1, points), n)?;
        }
        for i in 0..cell.ref_count() {
            let r = cell.decode_ref(i, &self.layout.cells);
            let child = self.export_size(r.cell_idx)?;
            size = add(size, child, u64::from(r.cols()) * u64::from(r.rows()))?;
        }
        self.sizes[idx] = Some(size);
        Ok(size)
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
            Some(v) if cell.shape_tree.size() == cell.shape_count() => {
                self.indexed_shapes(cell, v, xform, identity, comp);
            }
            // Without an index, the same view test shape by shape.
            Some(v) => {
                for s in cell.shapes().filter(|s| s.bbox().intersects(v)) {
                    self.shape(&s, xform, identity, comp, local_view);
                }
            }
            None => {
                for s in cell.shapes() {
                    self.shape(&s, xform, identity, comp, None);
                }
            }
        }
        match local_view {
            Some(v) if cell.ref_count() > REF_TREE_MIN && !cell.ref_tree.is_empty() => {
                // Visited in `refs` order, as a scan would. The hits of the
                // cells placed below go after these and are gone on return.
                let mut hits = std::mem::take(&mut self.ref_hits);
                let start = hits.len();
                // A budgeted view draws a cluster too small to expand as one box.
                let lod = self
                    .zoom
                    .filter(|_| self.budget.is_some() && self.shapes_show());
                if let Some(z) = lod {
                    // No placed width or height exceeds the local one times the larger row sum.
                    let scale = (xform.a.abs() + xform.b.abs()).max(xform.c.abs() + xform.d.abs());
                    let s = scale * z;
                    cell.ref_tree.query_lod(
                        0,
                        v,
                        SHAPE_LOD_CELLS / s,
                        CELL_LOD_CELLS / s,
                        &mut |b| {
                            self.summary_box(if identity { b } else { xform.apply_aabb(b) }, None)
                        },
                        &mut |i| hits.push(i),
                    );
                } else {
                    cell.ref_tree.query(0, v, &|_| true, &mut |i| hits.push(i));
                }
                hits[start..].sort_unstable();
                self.ref_hits = hits;
                for k in start..self.ref_hits.len() {
                    let r = cell.decode_ref(self.ref_hits[k] as usize, &layout.cells);
                    self.cell_ref(&r, xform, identity, local_view, depth, comp);
                }
                self.ref_hits.truncate(start);
            }
            _ => {
                for r in cell.decoded_refs(&layout.cells) {
                    self.cell_ref(&r, xform, identity, local_view, depth, comp);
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
                let s = cell.shape(i as usize);
                if s.bbox().intersects(view) {
                    self.shape(&s, xform, identity, comp, Some(view));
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

    /// Emits shape `s` of a cell placed by `xform`; `view` is the viewport in
    /// that cell's frame, `None` for everything.
    fn shape(
        &mut self,
        s: &PhysShape,
        xform: Affine2d,
        identity: bool,
        comp: Option<u32>,
        view: Option<Aabb>,
    ) {
        if self
            .colors
            .get(s.layer.index())
            .copied()
            .flatten()
            .is_none()
        {
            return;
        }
        if let PhysGeom::Repeated(r) = &s.geom {
            return self.repeated(s, r, xform, comp, view);
        }
        if self.hidden(s, &s.geom, xform, identity) {
            return;
        }
        if self.candidate(s, comp)
            && let Some(budget) = &mut self.budget
            && !budget.admit(s.layer.index())
        {
            return;
        }
        self.emit(s, &s.geom, xform, identity, comp);
    }

    /// Whether the LOD hides `g`, drawn for `s` placed by `xform`.
    fn hidden(&self, s: &PhysShape, g: &PhysGeom, xform: Affine2d, identity: bool) -> bool {
        let Some(zoom) = self.zoom else {
            return false;
        };
        let small = |w: f64, h: f64, min: f64| w * zoom < min && h * zoom < min;
        match g {
            PhysGeom::Via(_) => small(VIA_MARKER, VIA_MARKER, SHAPE_LOD_CELLS),
            // A component's name shows while its known outline would be expanded.
            PhysGeom::Label(_) => self
                .sized_component(s.ref_id)
                .is_some_and(|b| small(b.width(), b.height(), CELL_LOD_CELLS)),
            _ => {
                let b = placed(g.bbox(), xform, identity);
                small(b.width(), b.height(), SHAPE_LOD_CELLS)
            }
        }
    }

    /// Whether `s` counts against the budget: labels never do.
    fn candidate(&self, s: &PhysShape, comp: Option<u32>) -> bool {
        !matches!(s.geom.element(), PhysGeom::Label(_))
            && (self.budget.as_ref())
                .is_some_and(|b| b.all || (s.ref_id.is_none() && comp.is_none()))
    }

    /// The copies of `r` (shape `s`) under `view`, each placed by its offset
    /// then `xform`. A budgeted query takes a bulk run's share without
    /// visiting the rest of it, and keeps of a run of labels nothing selects
    /// no more than its budget, spread over the run; other queries keep all.
    fn repeated(
        &mut self,
        s: &PhysShape,
        r: &RepeatedGeom,
        xform: Affine2d,
        comp: Option<u32>,
        view: Option<Aabb>,
    ) {
        // One element's size decides the LOD of every copy.
        if self.hidden(s, &r.geom, xform, false) {
            return;
        }
        let mut blocks = std::mem::take(&mut self.blocks);
        blocks.clear();
        grid_blocks(&r.grid, r.geom.bbox(), view, |b| blocks.push(b));
        let size = |b: &Block| {
            u64::from(b.0.end() - b.0.start() + 1) * u64::from(b.1.end() - b.1.start() + 1)
        };
        let label = matches!(r.geom.element(), PhysGeom::Label(_));
        let mut sample = match &self.budget {
            Some(b) if label && s.ref_id.is_none() && comp.is_none() => {
                let n = blocks.iter().map(|b| u128::from(size(b))).sum::<u128>();
                (n > b.max).then(|| Quota::new(b.max.max(1), n))
            }
            _ => None,
        };
        let candidate = self.candidate(s, comp);
        let mut kept = std::mem::take(&mut self.kept);
        for b in &blocks {
            let (n, cols) = (size(b), u64::from(b.1.end() - b.1.start() + 1));
            let emit = |walk: &mut Self, k: u64| {
                let (c, row) = (k % cols, k / cols);
                let o = r
                    .grid
                    .offset(b.1.start() + c as u32, b.0.start() + row as u32);
                walk.emit(s, &r.geom, xform.offset_by(o), false, comp);
            };
            kept.clear();
            match (&mut self.budget, &mut sample) {
                (Some(budget), _) if candidate => {
                    budget.admit_run(s.layer.index(), n, |k| kept.push(k))
                }
                (_, Some(quota)) => quota.take(n, |k| kept.push(k)),
                _ => {
                    (0..n).for_each(|k| emit(self, k));
                    continue;
                }
            }
            for &k in &kept {
                emit(self, k);
            }
        }
        (self.blocks, self.kept) = (blocks, kept);
    }

    /// Pushes the item of `g` (drawn for `s`) placed by `xform`.
    fn emit(
        &mut self,
        s: &PhysShape,
        g: &PhysGeom,
        xform: Affine2d,
        identity: bool,
        comp: Option<u32>,
    ) {
        let Some(color) = self.colors.get(s.layer.index()).copied().flatten() else {
            return;
        };
        if let PhysGeom::Label(l) = g
            && let Some(id) = l.port_id
            && !self.named_ports.insert(id)
        {
            return;
        }
        let world = placed(g.bbox(), xform, identity);
        let to_world = |p: Point| chip_to_world(if identity { p } else { xform.apply(p) });
        let fill = Some(color.with_opacity(FILL_ALPHA));
        let primitive = match g {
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
            // The readers never repeat a repetition.
            PhysGeom::Repeated(_) => return,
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
        // An export also skips what its layers leave empty.
        let empty =
            |w: &Self| (w.sizes.get(r.cell_idx).copied().flatten()).is_some_and(|s| s.0 == 0);
        if local_view.is_some_and(|v| !r.parent_bbox.intersects(v))
            || !self.cell_draws(r.cell_idx)
            || empty(self)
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
            let bbox = if identity {
                r.parent_bbox
            } else {
                inst.apply_aabb(child.local_bbox)
            };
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

    /// Sets `picked` to the component of each placement in cell `idx` that
    /// holds `p` (cell-local), in `refs` order, each before those it places.
    fn pick(
        &mut self,
        idx: usize,
        p: Point,
        depth: usize,
        comp: Option<u32>,
        picked: &mut Option<u32>,
    ) {
        let layout = self.layout;
        let cell = &layout.cells[idx];
        let at = Aabb::from_point(p);
        // Positions of the references to test, `None` for all of them.
        let hits = (cell.ref_count() > REF_TREE_MIN && !cell.ref_tree.is_empty()).then(|| {
            let mut hits = Vec::new();
            cell.ref_tree.query(0, at, &|_| true, &mut |i| hits.push(i));
            hits.sort_unstable();
            hits
        });
        let deep = self.max_depth.is_some_and(|m| depth >= m);
        let n = hits.as_ref().map_or(cell.ref_count(), Vec::len);
        for k in 0..n {
            let i = hits.as_ref().map_or(k, |h| h[k] as usize);
            let r = &cell.decode_ref(i, &layout.cells);
            if !r.parent_bbox.contains(p) || !self.cell_draws(r.cell_idx) {
                continue;
            }
            let child = &layout.cells[r.cell_idx];
            let comp = r.comp_id.or(comp);
            let base = Affine2d::from_gds(r.origin, r.angle_deg, r.reflect_x, r.mag);
            let Some((cols, rows)) = array_range(r, base.apply_aabb(child.local_bbox), at) else {
                continue;
            };
            let (cs, rs) = (r.col_step(), r.row_step());
            for row in rows {
                for c in cols.clone() {
                    let (c, row) = (f64::from(c), f64::from(row));
                    let inst = Affine2d {
                        tx: base.tx + c * cs.x + row * rs.x,
                        ty: base.ty + c * cs.y + row * rs.y,
                        ..base
                    };
                    if !inst.apply_aabb(child.local_bbox).contains(p) {
                        continue;
                    }
                    if comp.is_some() {
                        *picked = comp;
                    }
                    if !deep && let Some(inv) = invert(inst) {
                        self.pick(r.cell_idx, inv.apply(p), depth + 1, comp, picked);
                    }
                }
            }
        }
    }

    fn summary_box(&mut self, chip_bbox: Aabb, comp: Option<u32>) {
        let Some((layer, color)) = self.summary else {
            return;
        };
        if let Some(budget) = self.budget.as_mut().filter(|b| b.all || comp.is_none())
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
/// when no instance can. Of coinciding instances only the first is kept.
pub(crate) fn array_range(
    r: &CellRef,
    b0: Aabb,
    view: Aabb,
) -> Option<(RangeInclusive<u32>, RangeInclusive<u32>)> {
    let single = ArrayGrid {
        cols: 1,
        rows: 1,
        col_step: ORIGIN,
        row_step: ORIGIN,
    };
    lattice_range(r.array.as_deref().unwrap_or(&single), b0, view)
}

/// Like [`array_range`] for a repetition, keeping every copy: an axis with a
/// zero step spans all of its copies, which lie on one another.
pub(crate) fn grid_range(grid: &ArrayGrid, b0: Aabb, view: Aabb) -> Option<Block> {
    let (cols, rows) = lattice_range(grid, b0, view)?;
    let all = |step: Point, n: u32, range| if step == ORIGIN { 0..=n - 1 } else { range };
    Some((
        all(grid.row_step, grid.rows, rows),
        all(grid.col_step, grid.cols, cols),
    ))
}

/// Calls `block` with blocks of the copies of a repetition (copy `(0, 0)`
/// bounded by `b0`) that meet `view`, all of them for `None`: a row at a
/// time, each row's columns narrowed to those that do meet it, rows lying on
/// one another at once.
pub(crate) fn grid_blocks(
    grid: &ArrayGrid,
    b0: Aabb,
    view: Option<Aabb>,
    mut block: impl FnMut(Block),
) {
    if grid.cols == 0 || grid.rows == 0 {
        return;
    }
    let Some(view) = view else {
        return block((0..=grid.rows - 1, 0..=grid.cols - 1));
    };
    let Some((rows, cols)) = grid_range(grid, b0, view) else {
        return;
    };
    let row_cols = |row| row_cols(grid, b0, view, row, cols.clone());
    if grid.row_step == ORIGIN {
        if let Some(cols) = row_cols(0) {
            block((rows, cols));
        }
        return;
    }
    // When rows move along one axis and columns along the other, every row
    // that meets the view does so in the same columns.
    let (cs, rs) = (grid.col_step, grid.row_step);
    if (cs.y == 0.0 && rs.x == 0.0) || (cs.x == 0.0 && rs.y == 0.0) {
        let (mut lo, mut hi) = (*rows.start(), *rows.end());
        while lo < hi && row_cols(lo).is_none() {
            lo += 1;
        }
        while hi > lo && row_cols(hi).is_none() {
            hi -= 1;
        }
        if let Some(cols) = row_cols(lo) {
            block((lo..=hi, cols));
        }
        return;
    }
    for row in rows {
        if let Some(cols) = row_cols(row) {
            block((row..=row, cols));
        }
    }
}

/// The columns of `cols` in lattice row `row` whose copies meet `view`: the
/// row is a line of copies, crossing the view in one run.
pub(crate) fn row_cols(
    grid: &ArrayGrid,
    b0: Aabb,
    view: Aabb,
    row: u32,
    cols: RangeInclusive<u32>,
) -> Option<RangeInclusive<u32>> {
    let base = grid.offset(0, row);
    let meets = |c: u32| {
        let o = grid.offset(c, row);
        Aabb::new(
            b0.min_x + o.x,
            b0.min_y + o.y,
            b0.max_x + o.x,
            b0.max_y + o.y,
        )
        .intersects(view)
    };
    let (mut lo, mut hi) = (f64::from(*cols.start()), f64::from(*cols.end()));
    let axes = [
        (
            grid.col_step.x,
            base.x,
            view.min_x - b0.max_x,
            view.max_x - b0.min_x,
        ),
        (
            grid.col_step.y,
            base.y,
            view.min_y - b0.max_y,
            view.max_y - b0.min_y,
        ),
    ];
    // Copy c's offset on an axis, `base + c * step`, lies in `[min, max]`.
    for (step, base, min, max) in axes {
        let (a, b) = ((min - base) / step, (max - base) / step);
        if step != 0.0 {
            lo = lo.max(a.min(b).floor());
            hi = hi.min(a.max(b).ceil());
        } else if base < min || base > max {
            return None;
        }
    }
    if lo > hi {
        return None;
    }
    // The rounded ends may lie one copy out.
    let (mut lo, mut hi) = (lo as u32, hi as u32);
    while lo <= hi && !meets(lo) {
        lo += 1;
    }
    while hi > lo && !meets(hi) {
        hi -= 1;
    }
    (lo <= hi && meets(lo)).then_some(lo..=hi)
}

/// `b` (cell-local chip) placed by `xform`, in world coordinates.
fn placed(b: Aabb, xform: Affine2d, identity: bool) -> Aabb {
    chip_aabb_to_world(if identity { b } else { xform.apply_aabb(b) })
}

/// The column and row ranges of a lattice whose copies (copy `(0, 0)` bounded
/// by `b0`) can meet `view`; an axis with a zero step keeps index 0.
pub(crate) fn lattice_range(
    grid: &ArrayGrid,
    b0: Aabb,
    view: Aabb,
) -> Option<(RangeInclusive<u32>, RangeInclusive<u32>)> {
    // Instance (c, row) is offset by o = c * cs + row * rs and intersects the
    // view iff o lies in this rectangle; map its corners to lattice coordinates.
    let (min_o, max_o) = (
        Point::new(view.min_x - b0.max_x, view.min_y - b0.max_y),
        Point::new(view.max_x - b0.min_x, view.max_y - b0.min_y),
    );
    let (cs, rs) = (grid.col_step, grid.row_step);
    let (cols, rows) = (grid.cols.max(1), grid.rows.max(1));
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
    use sililand_scene::Anchor;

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

    /// The kept offsets of `q` of `h` candidates met in runs of `run`.
    fn quota_keeps(q: u128, h: u128, run: u64) -> Vec<u128> {
        let mut quota = Quota::new(q, h);
        let mut kept = Vec::new();
        let mut at = 0;
        while at < h {
            let count = (h - at).min(u128::from(run)) as u64;
            quota.take(count, |k| kept.push(at + u128::from(k)));
            at += u128::from(count);
        }
        kept
    }

    #[test]
    fn quotas_keep_by_quotient_and_remainder_what_the_floor_rule_keeps() {
        for (h, q) in [(10, 3), (7, 7), (1, 1), (100, 1), (12, 5), (5, 0), (97, 13)] {
            let want: Vec<u128> = (0..h).filter(|n| (n + 1) * q / h > n * q / h).collect();
            assert_eq!(want.len() as u128, q);
            for run in [1, 2, 3, 7, 100] {
                assert_eq!(quota_keeps(q, h, run), want, "{q} of {h} in runs of {run}");
            }
        }
        // 3 of a `u32::MAX`-squared run: a third apart, the last one last.
        let h = u128::from(u32::MAX).pow(2);
        let mut kept = Vec::new();
        Quota::new(3, h).take(u64::MAX, |k| kept.push(u128::from(k)));
        assert_eq!(kept, [h / 3 - 1, 2 * h / 3 - 1, h - 1]);
    }

    #[test]
    fn the_first_walk_admits_runs_up_to_max_and_counts_them_all() {
        let mut budget = Budget::new(5, false, &layers());
        let mut kept = Vec::new();
        budget.admit_run(0, 3, |k| kept.push(k));
        budget.admit_run(1, 4, |k| kept.push(100 + k));
        assert!(!budget.admit(1));
        assert_eq!(kept, [0, 1, 2, 100, 101]);
        assert_eq!((&budget.hits[..2], budget.total), (&[3, 5][..], 8));
        // A second walk shares 5 as `1 + 3 * (h - 1) / 6`: 2 of 3 and 3 of 5.
        let mut budget = budget.sampling();
        let mut kept = Vec::new();
        budget.admit_run(0, 3, |k| kept.push(k));
        budget.admit_run(1, 5, |k| kept.push(100 + k));
        assert_eq!(kept, [1, 2, 101, 103, 104]);
        // Counts saturate rather than wrap.
        let mut budget = Budget::new(0, false, &layers());
        for _ in 0..3 {
            budget.admit_run(0, u64::MAX, |_| panic!("no room"));
        }
        budget.total = u128::MAX - 1;
        budget.admit_run(0, 2, |_| panic!("no room"));
        assert_eq!(budget.total, u128::MAX);
    }

    #[test]
    fn mul_div_rounds_down_without_overflow() {
        for a in 0..40_u128 {
            for d in 1..20_u128 {
                for b in 0..=d {
                    assert_eq!(mul_div(a, b, d), a * b / d, "{a} * {b} / {d}");
                }
            }
        }
        assert_eq!(mul_div(u128::MAX, u128::MAX - 1, u128::MAX), u128::MAX - 1);
        assert_eq!(mul_div(u128::MAX, u128::MAX, u128::MAX), u128::MAX);
        assert_eq!(
            mul_div(u128::MAX, 5, 7),
            u128::MAX / 7 * 5 + u128::MAX % 7 * 5 / 7
        );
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
            synthetic_components: false,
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
    fn budgeted_query_never_drops_component_shapes() {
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
