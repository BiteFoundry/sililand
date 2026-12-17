//! Compact fixed-resolution optical density & diffraction map of a physical die.
//!
//! [`build_die_map`] sums each cell's material once, bottom-up, into a
//! per-area summary, then walks the hierarchy from the top: instances wider
//! than about a tile are expanded so the channels between them stay dark,
//! smaller ones splat their summary onto the tiles they cover, and dense
//! arrays of tiny cells spread it over the tiles their lattice reaches without
//! visiting each instance.

use std::ops::{Deref, Range, RangeInclusive};

use crate::hier::{array_range, grid_blocks, invert, lattice_range};
use crate::{
    Affine2d, ArrayGrid, CellRef, PhysGeom, PhysicalLayout, RepeatedGeom, chip_aabb_to_world,
    chip_to_world, world_aabb_to_chip,
};
use sililand_scene::{Aabb, LayerId, Point};

pub use sililand_scene::die_map::{DIE_MAP_MAX_DIM, DieMap, DieTile};

/// Layers that outline or guide placement rather than deposit material.
const GUIDE_LAYERS: [&str; 4] = ["prBoundary", "rows", "placementBlockage", "routingBlockage"];
/// Side of the square a point via deposits, in μm.
const VIA_SIDE: f64 = 0.2;
/// Instances at most this many tiles across splat their cell summary instead of being expanded.
const SPLAT_TILES: f64 = 1.5;
/// Shapes and references the top cell needs before bands of rows are placed on several threads.
const PAR_PLACES: usize = 16_384;

/// Builds an optical die map from `layout`; returns `None` for empty or
/// degenerate layouts and for a cell hierarchy that places itself.
pub fn build_die_map(layout: &PhysicalLayout) -> Option<DieMap> {
    let (width, height, acc) = accumulate(layout, sililand_core::worker_budget())?;
    Some(DieMap {
        bounds: layout.bounds,
        width,
        height,
        tiles: acc.iter().map(|a| a.tile()).collect(),
    })
}

/// The map's tile counts and material per tile. A large top cell is placed
/// on up to `budget` threads, each walking the whole hierarchy into its own
/// band of rows, so every tile sums the same terms in the same order.
fn accumulate(
    layout: &PhysicalLayout,
    budget: usize,
) -> Option<(u16, u16, Vec<CellOpticalSummary>)> {
    let top = layout.cells.get(layout.top_cell)?;
    let bounds = layout.bounds;
    if bounds.width() <= 0.0 || bounds.height() <= 0.0 {
        return None;
    }
    let long = bounds.width().max(bounds.height());
    let max = f64::from(DIE_MAP_MAX_DIM);
    let dim = |side: f64| (side / long * max).round().clamp(1.0, max) as u16;
    let (width, height) = (dim(bounds.width()), dim(bounds.height()));
    let (w, h) = (usize::from(width), usize::from(height));
    let mut b = Builder {
        layout,
        layers: layer_optics(layout),
        memo: vec![None; layout.cells.len()],
        origin: Point::new(bounds.min_x, bounds.min_y),
        tile: (bounds.width() / w as f64, bounds.height() / h as f64),
        width: w,
        height: h,
    };
    // The top's own shapes need no summary, only its children's.
    b.memo[layout.top_cell] = Some(Memo::Visiting);
    for i in 0..top.ref_count() {
        b.summarize(top.ref_cell(i))?;
    }
    let mut acc = vec![CellOpticalSummary::default(); w * h];
    let threads = if top.shape_count() + top.ref_count() >= PAR_PLACES {
        budget.min(h)
    } else {
        1
    };
    let rows = h.div_ceil(threads);
    let b = &b;
    let place = |(i, acc): (usize, &mut [CellOpticalSummary])| {
        let r0 = i * rows;
        let r1 = r0 + acc.len() / w;
        Placer { b, acc, r0, r1 }.place(layout.top_cell, Affine2d::IDENTITY);
    };
    let mut bands = acc.chunks_mut(rows * w).enumerate();
    let last = bands.next_back().expect("at least one row");
    std::thread::scope(|s| {
        for band in bands {
            s.spawn(move || place(band));
        }
        place(last);
    });
    Some((width, height, acc))
}

/// The columns and rows of array `r` (first instance box `b0` in its parent's
/// frame) that may meet world box `world`, with `inv` taking top chip
/// coordinates into that frame.
pub(crate) fn lattice_reach(
    r: &CellRef,
    b0: Aabb,
    inv: Affine2d,
    world: Aabb,
) -> Option<(RangeInclusive<u32>, RangeInclusive<u32>)> {
    array_range(r, b0, inv.apply_aabb(world_aabb_to_chip(world)))
}

fn area(b: Aabb) -> f64 {
    b.width() * b.height()
}

/// Share of the longer of two runs: `+1` all along `x`, `-1` all along `y`.
fn lean(x: f64, y: f64) -> f64 {
    if x + y > 0.0 { (x - y) / (x + y) } else { 0.0 }
}

/// Tiles `lo..hi` (tile units) touches on an axis of `n` tiles.
fn span(lo: f64, hi: f64, n: usize) -> Range<usize> {
    lo.floor() as usize..(hi.ceil() as usize).min(n)
}

/// `(weight, normalized height)` per `LayerId::index()`: guide and unknown layers weigh
/// nothing, the rest rise from `0.45` at the lowest `z_order` to `1.0` at the highest.
fn layer_optics(layout: &PhysicalLayout) -> Vec<(f64, f64)> {
    let optical: Vec<_> = layout
        .layers
        .iter()
        .filter(|l| !GUIDE_LAYERS.iter().any(|g| l.name.eq_ignore_ascii_case(g)))
        .map(|l| (l.id.index(), f64::from(l.z_order)))
        .collect();
    let (lo, hi) = optical
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), l| {
            (lo.min(l.1), hi.max(l.1))
        });
    let len = layout
        .layers
        .iter()
        .map(|l| l.id.index() + 1)
        .max()
        .unwrap_or(0);
    let mut table = vec![(0.0, 0.0); len];
    for (index, z) in optical {
        let h = if hi > lo { (z - lo) / (hi - lo) } else { 0.5 };
        table[index] = (0.45 + 0.55 * h, h);
    }
    table
}

/// Layer-weighted material per unit area: coverage, and coverage times
/// height, anisotropy and fine-feature share. Also the per-tile accumulator.
#[derive(Debug, Clone, Copy, Default)]
struct CellOpticalSummary {
    cov_per_area: f64,
    height_weighted: f64,
    aniso_weighted: f64,
    grating_per_area: f64,
}

impl CellOpticalSummary {
    fn add(&mut self, o: Self, k: f64) {
        self.cov_per_area += o.cov_per_area * k;
        self.height_weighted += o.height_weighted * k;
        self.aniso_weighted += o.aniso_weighted * k;
        self.grating_per_area += o.grating_per_area * k;
    }

    /// This material placed by `x`: a quarter turn swaps horizontal and vertical runs.
    fn oriented(self, x: Affine2d) -> Self {
        let turn = (x.a * x.a - x.c * x.c) / (x.a * x.a + x.c * x.c);
        Self {
            aniso_weighted: self.aniso_weighted * turn,
            ..self
        }
    }

    /// The tile this accumulated material shows as; Beer-Lambert saturation applies once, here.
    fn tile(self) -> DieTile {
        let cov = self.cov_per_area;
        if cov <= 0.0 {
            return DieTile::default();
        }
        let unit = |x: f64| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
        DieTile {
            density: unit(1.0 - (-cov * 1.35).exp()),
            stack_height: unit(self.height_weighted / cov),
            anisotropy: ((self.aniso_weighted / cov).clamp(-1.0, 1.0) * 127.0).round() as i8,
            grating: unit(1.0 - (-self.grating_per_area * 0.85).exp()),
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Memo {
    Visiting,
    Done(CellOpticalSummary),
}

/// Where a shape deposits its material, in screen-world coordinates.
enum Footprint {
    Box(Aabb),
    Polygon(Vec<Point>),
}

struct Builder<'a> {
    layout: &'a PhysicalLayout,
    /// From [`layer_optics`].
    layers: Vec<(f64, f64)>,
    /// Per cell: `None` until [`Builder::summarize`] reaches it.
    memo: Vec<Option<Memo>>,
    /// World position of tile `(0, 0)`'s corner and the world size of a tile.
    origin: Point,
    tile: (f64, f64),
    width: usize,
    height: usize,
}

impl Builder<'_> {
    /// Per-area summary of cell `idx` in its own frame; `None` when it places itself.
    fn summarize(&mut self, idx: usize) -> Option<CellOpticalSummary> {
        match self.memo[idx] {
            Some(Memo::Done(s)) => return Some(s),
            Some(Memo::Visiting) => return None,
            None => self.memo[idx] = Some(Memo::Visiting),
        }
        let layout = self.layout;
        let cell = &layout.cells[idx];
        let mut total = CellOpticalSummary::default();
        for s in cell.shapes() {
            // A repetition deposits once per copy.
            let (g, n) = match &s.geom {
                PhysGeom::Repeated(r) => (&r.geom, f64::from(r.grid.cols) * f64::from(r.grid.rows)),
                g => (g, 1.0),
            };
            if let Some((_, a, m)) = self.footprint(s.layer, g, Affine2d::IDENTITY) {
                total.add(m, a * n);
            }
        }
        for r in cell.decoded_refs(&layout.cells) {
            let child = self.summarize(r.cell_idx)?;
            let count = u64::from(r.cols()) * u64::from(r.rows());
            let a = area(layout.cells[r.cell_idx].local_bbox) * r.mag * r.mag * count as f64;
            let base = Affine2d::from_gds(r.origin, r.angle_deg, r.reflect_x, r.mag);
            total.add(child.oriented(base), a);
        }
        let mut s = CellOpticalSummary::default();
        let a = area(cell.local_bbox);
        if a > 0.0 {
            s.add(total, 1.0 / a);
        }
        self.memo[idx] = Some(Memo::Done(s));
        Some(s)
    }

    /// `g` on `layer` placed by `xform`: its footprint, area (μm²) and material
    /// per unit area; `None` for labels, repetitions and weightless layers.
    fn footprint(
        &self,
        layer: LayerId,
        g: &PhysGeom,
        xform: Affine2d,
    ) -> Option<(Footprint, f64, CellOpticalSummary)> {
        let &(weight, height) = self.layers.get(layer.index()).filter(|l| l.0 > 0.0)?;
        let world = |p: Point| chip_to_world(xform.apply(p));
        let (fp, a, aniso) = match g {
            PhysGeom::Rect(b) => {
                let b = chip_aabb_to_world(xform.apply_aabb(*b));
                (Footprint::Box(b), area(b), lean(b.width(), b.height()))
            }
            PhysGeom::Polygon(pts) => {
                let pts: Vec<Point> = pts.iter().map(|&p| world(p)).collect();
                let (mut twice, mut run_x, mut run_y) = (0.0, 0.0, 0.0);
                for (i, p) in pts.iter().enumerate() {
                    let q = pts[(i + 1) % pts.len()];
                    twice += p.x * q.y - q.x * p.y;
                    run_x += (q.x - p.x).abs();
                    run_y += (q.y - p.y).abs();
                }
                (
                    Footprint::Polygon(pts),
                    twice.abs() * 0.5,
                    lean(run_x, run_y),
                )
            }
            PhysGeom::Via(p) => {
                let b = Aabb::from_point(world(*p)).expand(VIA_SIDE * 0.5);
                (Footprint::Box(b), VIA_SIDE * VIA_SIDE, 0.0)
            }
            PhysGeom::Label(_) | PhysGeom::Repeated(_) => return None,
        };
        let size = match &fp {
            Footprint::Box(b) => *b,
            Footprint::Polygon(_) => chip_aabb_to_world(xform.apply_aabb(g.bbox())),
        };
        // A feature under half a tile on either axis diffracts like a grating line.
        let fine = size.width() < self.tile.0 * 0.5 || size.height() < self.tile.1 * 0.5;
        let m = CellOpticalSummary {
            cov_per_area: weight,
            height_weighted: weight * height,
            aniso_weighted: weight * aniso,
            grating_per_area: if fine { weight } else { 0.0 },
        };
        Some((fp, a, m))
    }
}

/// Rows `r0..r1` of the map, held by `acc`: placing walks the whole layout
/// in global tile coordinates and only writes are kept to these rows.
struct Placer<'a, 'b> {
    b: &'b Builder<'a>,
    acc: &'b mut [CellOpticalSummary],
    r0: usize,
    r1: usize,
}

impl<'a> Deref for Placer<'a, '_> {
    type Target = Builder<'a>;

    fn deref(&self) -> &Builder<'a> {
        self.b
    }
}

impl Placer<'_, '_> {
    /// Accumulates cell `idx` placed by `xform` (cell-local chip -> top chip).
    fn place(&mut self, idx: usize, xform: Affine2d) {
        let layout = self.layout;
        let cell = &layout.cells[idx];
        for s in cell.shapes() {
            match &s.geom {
                PhysGeom::Repeated(r) => self.place_repeated(s.layer, r, xform),
                g => self.deposit(s.layer, g, xform),
            }
        }
        for r in cell.decoded_refs(&layout.cells) {
            self.place_ref(&r, xform);
        }
    }

    /// Splats `g` on `layer` placed by `xform`, a box or a polygon.
    fn deposit(&mut self, layer: LayerId, g: &PhysGeom, xform: Affine2d) {
        match self.footprint(layer, g, xform) {
            Some((Footprint::Box(b), _, m)) => self.splat(self.to_tiles(b), m, 1.0, |_, _| true),
            Some((Footprint::Polygon(pts), a, m)) => {
                self.splat_polygon(&pts, a / (self.tile.0 * self.tile.1), m);
            }
            None => {}
        }
    }

    /// Repetition `r` on `layer` placed by `xform`: copies more than
    /// [`SPLAT_TILES`] apart deposit one by one where they meet the die, a
    /// denser lattice spreads over the tiles it reaches like an array.
    fn place_repeated(&mut self, layer: LayerId, r: &RepeatedGeom, xform: Affine2d) {
        let Some((_, a, m)) = self.footprint(layer, &r.geom, xform) else {
            return;
        };
        let Some(inv) = invert(xform) else {
            return;
        };
        let grid = &r.grid;
        // A step placed by `xform`, in tiles.
        let tiles = |p: Point| {
            let x = xform.a * p.x + xform.b * p.y;
            let y = xform.c * p.x + xform.d * p.y;
            Point::new(x / self.tile.0, y / self.tile.1)
        };
        let (cs, rs) = (tiles(grid.col_step), tiles(grid.row_step));
        let apart = |p: Point, n: u32| n < 2 || p.x.hypot(p.y) > SPLAT_TILES;
        // A thin lattice of long steps still packs its copies closely.
        let det = (cs.x * rs.y - cs.y * rs.x).abs();
        let flat = grid.cols < 2 || grid.rows < 2;
        if apart(cs, grid.cols) && apart(rs, grid.rows) && (flat || det > SPLAT_TILES * SPLAT_TILES)
        {
            let (o, (tw, th)) = (self.origin, self.tile);
            let die = Aabb::new(
                o.x,
                o.y,
                o.x + tw * self.width as f64,
                o.y + th * self.height as f64,
            );
            let die = inv.apply_aabb(world_aabb_to_chip(die));
            grid_blocks(grid, r.geom.bbox(), Some(die), |(rows, cols)| {
                for row in rows {
                    for c in cols.clone() {
                        self.deposit(layer, &r.geom, xform.offset_by(grid.offset(c, row)));
                    }
                }
            });
            return;
        }
        let local = a / (xform.a * xform.d - xform.b * xform.c).abs();
        self.splat_grid(r.geom.bbox(), r.bbox, grid, xform, local, m);
    }

    /// Reference `r` of a cell placed by `parent`: expanded while an instance spans
    /// more than [`SPLAT_TILES`], splatted per instance on a sparse lattice, and
    /// spread tile by tile over a dense one.
    fn place_ref(&mut self, r: &CellRef, parent: Affine2d) {
        let Some(Memo::Done(sum)) = self.memo[r.cell_idx] else {
            return;
        };
        if sum.cov_per_area == 0.0 {
            return;
        }
        let child = &self.layout.cells[r.cell_idx];
        let base = Affine2d::from_gds(r.origin, r.angle_deg, r.reflect_x, r.mag);
        let xform = base.then(parent);
        let m = sum.oriented(xform);
        let size = self.to_tiles(chip_aabb_to_world(xform.apply_aabb(child.local_bbox)));
        let small = size.width() <= SPLAT_TILES && size.height() <= SPLAT_TILES;
        if !r.is_array() {
            if small {
                let b = chip_aabb_to_world(parent.apply_aabb(r.parent_bbox));
                self.splat(self.to_tiles(b), m, 1.0, |_, _| true);
            } else {
                self.place(r.cell_idx, xform);
            }
            return;
        }
        // Array steps live in the parent frame; only its linear part moves them.
        let linear = |p: Point| {
            Point::new(
                parent.a * p.x + parent.b * p.y,
                parent.c * p.x + parent.d * p.y,
            )
        };
        let (cs, rs) = (linear(r.col_step()), linear(r.row_step()));
        let (cols, rows) = (r.cols(), r.rows());
        let pitch = |p: Point, n: u32| {
            if n > 1 {
                (p.x / self.tile.0).hypot(p.y / self.tile.1)
            } else {
                f64::INFINITY
            }
        };
        if small && (pitch(cs, cols) <= SPLAT_TILES || pitch(rs, rows) <= SPLAT_TILES) {
            self.splat_lattice(r, base, parent, m);
            return;
        }
        for row in 0..rows {
            for c in 0..cols {
                let (c, row) = (f64::from(c), f64::from(row));
                let inst = Affine2d {
                    tx: xform.tx + c * cs.x + row * rs.x,
                    ty: xform.ty + c * cs.y + row * rs.y,
                    ..xform
                };
                if small {
                    let b = chip_aabb_to_world(inst.apply_aabb(child.local_bbox));
                    self.splat(self.to_tiles(b), m, 1.0, |_, _| true);
                } else {
                    self.place(r.cell_idx, inst);
                }
            }
        }
    }

    /// Spreads dense array `r` (instance transform `base` in a cell placed by
    /// `parent`) over the tiles its lattice reaches, scaled by the share of a
    /// lattice cell an instance fills; tiles no instance reaches, such as the
    /// corners of a skewed lattice, stay empty.
    fn splat_lattice(
        &mut self,
        r: &CellRef,
        base: Affine2d,
        parent: Affine2d,
        m: CellOpticalSummary,
    ) {
        let Some(grid) = r.array.as_deref() else {
            return;
        };
        let child = &self.layout.cells[r.cell_idx];
        let b0 = base.apply_aabb(child.local_bbox);
        let a = area(child.local_bbox) * r.mag * r.mag;
        self.splat_grid(b0, r.parent_bbox, grid, parent, a, m);
    }

    /// Spreads a lattice placed by `xform` over the tiles a copy reaches,
    /// each the share of a lattice cell a copy fills: copy `(0, 0)` bounded
    /// by `elem` and all by `whole`, each holding `a` μm² in that frame.
    /// Steps without area spread over `whole` instead of a lattice cell.
    fn splat_grid(
        &mut self,
        elem: Aabb,
        whole: Aabb,
        grid: &ArrayGrid,
        xform: Affine2d,
        a: f64,
        m: CellOpticalSummary,
    ) {
        let Some(inv) = invert(xform) else {
            return;
        };
        let (cs, rs) = (grid.col_step, grid.row_step);
        let count = (u64::from(grid.cols) * u64::from(grid.rows)) as f64;
        let det = (cs.x * rs.y - cs.y * rs.x).abs();
        let lattice_cell = if det > 0.0 { det } else { area(whole) / count };
        let fill = (a / lattice_cell).min(1.0);
        let region = self.to_tiles(chip_aabb_to_world(xform.apply_aabb(whole)));
        let (origin, (tw, th)) = (self.origin, self.tile);
        self.splat(region, m, fill, |c, row| {
            let (x, y) = (origin.x + c as f64 * tw, origin.y + row as f64 * th);
            let tile = world_aabb_to_chip(Aabb::new(x, y, x + tw, y + th));
            lattice_range(grid, elem, inv.apply_aabb(tile)).is_some()
        });
    }

    /// World box `b` in tile units, tile `(0, 0)` spanning `[0, 1]` on both axes.
    fn to_tiles(&self, b: Aabb) -> Aabb {
        let (o, (tw, th)) = (self.origin, self.tile);
        Aabb::new(
            (b.min_x - o.x) / tw,
            (b.min_y - o.y) / th,
            (b.max_x - o.x) / tw,
            (b.max_y - o.y) / th,
        )
    }

    /// Adds `m * k` times the overlapped share of every tile `keep` accepts under
    /// tile-unit box `b` in rows `r0..r1`.
    fn splat(
        &mut self,
        b: Aabb,
        m: CellOpticalSummary,
        k: f64,
        keep: impl Fn(usize, usize) -> bool,
    ) {
        let (w, rows) = (self.width, span(b.min_y, b.max_y, self.height));
        for row in rows.start.max(self.r0)..rows.end.min(self.r1) {
            let oy = b.max_y.min(row as f64 + 1.0) - b.min_y.max(row as f64);
            for c in span(b.min_x, b.max_x, w) {
                if keep(c, row) {
                    let ox = b.max_x.min(c as f64 + 1.0) - b.min_x.max(c as f64);
                    self.acc[(row - self.r0) * w + c].add(m, ox * oy * k);
                }
            }
        }
    }

    /// Splats world polygon `pts` of `tile_area` tiles row by row over the span it
    /// covers in each tile row, so a bent ribbon lights only the tiles it crosses.
    /// `covered` sums every row of the polygon, also those past `r0..r1`.
    fn splat_polygon(&mut self, pts: &[Point], tile_area: f64, m: CellOpticalSummary) {
        let pts: Vec<Point> = pts
            .iter()
            .map(|&p| {
                let t = self.to_tiles(Aabb::from_point(p));
                Point::new(t.min_x, t.min_y)
            })
            .collect();
        let Some(b) = pts.iter().map(|&p| Aabb::from_point(p)).reduce(Aabb::union) else {
            return;
        };
        let bands: Vec<Aabb> = span(b.min_y, b.max_y, self.height)
            .map(|row| {
                let (ya, yb) = (b.min_y.max(row as f64), b.max_y.min(row as f64 + 1.0));
                let (mut x0, mut x1) = (f64::INFINITY, f64::NEG_INFINITY);
                for (i, &p) in pts.iter().enumerate() {
                    let q = pts[(i + 1) % pts.len()];
                    let (lo, hi) = (p.y.min(q.y).max(ya), p.y.max(q.y).min(yb));
                    if lo > hi {
                        continue;
                    }
                    let xs = if p.y == q.y {
                        [p.x, q.x]
                    } else {
                        [lo, hi].map(|y| p.x + (q.x - p.x) * (y - p.y) / (q.y - p.y))
                    };
                    for x in xs {
                        x0 = x0.min(x);
                        x1 = x1.max(x);
                    }
                }
                Aabb::new(x0, ya, x1, yb)
            })
            .collect();
        let covered: f64 = bands.iter().map(|&b| area(b)).sum();
        if covered > 0.0 {
            let k = (tile_area / covered).min(1.0);
            for band in bands {
                self.splat(band, m, k, |_, _| true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PhysCellDef, PhysShape};
    use sililand_scene::{Layer, Rgba};

    const MET1: LayerId = LayerId(LayerId::PHYS_BASE.0);
    const MET2: LayerId = LayerId(LayerId::PHYS_BASE.0 + 1);
    const GUIDE: LayerId = LayerId(LayerId::PHYS_BASE.0 + 2);

    fn shape(layer: LayerId, geom: PhysGeom) -> PhysShape {
        PhysShape {
            layer,
            ref_id: None,
            geom,
        }
    }

    fn rect(layer: LayerId, x0: f64, y0: f64, x1: f64, y1: f64) -> PhysShape {
        shape(layer, PhysGeom::Rect(Aabb::new(x0, y0, x1, y1)))
    }

    fn polygon(layer: LayerId, pts: &[(f64, f64)]) -> PhysShape {
        let pts = pts.iter().map(|&(x, y)| Point::new(x, y)).collect();
        shape(layer, PhysGeom::polygon(pts))
    }

    /// `cells[idx]` at `origin` turned by `angle`, over `grid` if any.
    fn placed(
        cells: &[PhysCellDef],
        idx: usize,
        origin: (f64, f64),
        angle_deg: f64,
        grid: Option<ArrayGrid>,
    ) -> CellRef {
        let origin = Point::new(origin.0, origin.1);
        let b = Affine2d::from_gds(origin, angle_deg, false, 1.0).apply_aabb(cells[idx].local_bbox);
        let g = grid.unwrap_or(ArrayGrid {
            cols: 1,
            rows: 1,
            col_step: Point::new(0.0, 0.0),
            row_step: Point::new(0.0, 0.0),
        });
        CellRef {
            cell_idx: idx,
            comp_id: None,
            origin,
            angle_deg,
            reflect_x: false,
            mag: 1.0,
            array: grid.map(Box::new),
            parent_bbox: RepeatedGeom::new(PhysGeom::Rect(b), g).bbox,
        }
    }

    /// A 512 μm die of 2 μm tiles, so the band edges of 2–4 threads fall on
    /// exact tile rows (chip `y` 128, 168, 256, 340, 384), with a concave
    /// polygon across all of them, shapes touching each, a rotated dense
    /// lattice, a rotated cell of repetitions and a sparse array.
    fn die() -> PhysicalLayout {
        let leaf = PhysCellDef::new_unindexed("leaf", vec![rect(MET1, 0.0, 0.0, 1.0, 1.0)], vec![]);
        let dense = RepeatedGeom::new(
            PhysGeom::Rect(Aabb::new(0.0, 0.0, 0.5, 0.5)),
            ArrayGrid {
                cols: 100,
                rows: 100,
                col_step: Point::new(1.2, 0.0),
                row_step: Point::new(0.0, 1.2),
            },
        );
        let sparse = RepeatedGeom::new(
            PhysGeom::Rect(Aabb::new(0.0, 0.0, 3.0, 3.0)),
            ArrayGrid {
                cols: 5,
                rows: 5,
                col_step: Point::new(30.0, 0.0),
                row_step: Point::new(0.0, 30.0),
            },
        );
        let big = PhysCellDef::new_unindexed(
            "big",
            vec![
                shape(MET2, PhysGeom::Repeated(Box::new(dense))),
                shape(MET1, PhysGeom::Repeated(Box::new(sparse))),
                polygon(
                    MET2,
                    &[
                        (0.0, 140.0),
                        (150.0, 140.0),
                        (150.0, 150.0),
                        (10.0, 150.0),
                        (10.0, 0.0),
                        (0.0, 0.0),
                    ],
                ),
            ],
            vec![],
        );
        let mid = PhysCellDef::new_unindexed(
            "mid",
            vec![
                rect(MET1, 0.0, 0.0, 10.0, 1.0),
                polygon(
                    MET2,
                    &[
                        (0.0, 0.0),
                        (10.0, 0.0),
                        (10.0, 10.0),
                        (5.0, 3.0),
                        (0.0, 10.0),
                    ],
                ),
            ],
            vec![],
        );
        let mut cells = vec![leaf, big, mid];
        let mut shapes = vec![rect(GUIDE, 0.0, 0.0, 512.0, 512.0)];
        let mut state = 11_u64;
        let mut rand = move |below: u64| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((state >> 33) % below) as f64 * 0.01
        };
        for i in 0..PAR_PLACES {
            let (x, y, long, short) =
                (rand(50_000), rand(50_000), rand(800) + 0.1, rand(300) + 0.1);
            let layer = if i % 2 == 0 { MET1 } else { MET2 };
            shapes.push(match i % 3 {
                0 => rect(layer, x, y, x + long, y + short),
                1 => rect(layer, x, y, x + short, y + long),
                _ => shape(layer, PhysGeom::Via(Point::new(x, y))),
            });
        }
        for y in [128.0, 168.0, 256.0, 340.0, 384.0] {
            shapes.push(rect(MET1, 10.0, y - 3.0, 60.0, y));
            shapes.push(rect(MET2, 70.0, y, 120.0, y + 3.0));
            shapes.push(shape(MET1, PhysGeom::Via(Point::new(130.0, y))));
        }
        shapes.push(polygon(
            MET2,
            &[
                (100.0, 20.0),
                (300.0, 20.0),
                (300.0, 60.0),
                (150.0, 60.0),
                (150.0, 450.0),
                (300.0, 450.0),
                (300.0, 490.0),
                (100.0, 490.0),
            ],
        ));
        shapes.push(polygon(
            MET1,
            &[
                (400.0, 10.0),
                (500.0, 100.0),
                (420.0, 200.0),
                (500.0, 300.0),
                (400.0, 400.0),
                (480.0, 300.0),
                (400.0, 200.0),
                (480.0, 100.0),
            ],
        ));
        let (s, c) = 30_f64.to_radians().sin_cos();
        let refs = vec![
            placed(
                &cells,
                0,
                (250.0, 40.0),
                30.0,
                Some(ArrayGrid {
                    cols: 100,
                    rows: 100,
                    col_step: Point::new(2.4 * c, 2.4 * s),
                    row_step: Point::new(-2.4 * s, 2.4 * c),
                }),
            ),
            placed(&cells, 1, (480.0, 300.0), 90.0, None),
            placed(
                &cells,
                2,
                (20.0, 30.0),
                0.0,
                Some(ArrayGrid {
                    cols: 4,
                    rows: 6,
                    col_step: Point::new(60.0, 0.0),
                    row_step: Point::new(0.0, 70.0),
                }),
            ),
        ];
        cells.push(PhysCellDef::new_unindexed("top", shapes, refs));
        let layers = [
            ("met1", MET1, 10),
            ("met2", MET2, 20),
            ("prBoundary", GUIDE, 0),
        ]
        .map(|(name, id, z_order)| Layer {
            id,
            name: name.into(),
            z_order,
            visible: true,
            color: Rgba::rgb(120, 160, 220),
            opacity: 255,
        });
        PhysicalLayout {
            title: "die".into(),
            top_cell: 3,
            bounds: chip_aabb_to_world(Aabb::new(0.0, 0.0, 512.0, 512.0)),
            layers: layers.to_vec(),
            cells,
            components: Vec::new(),
            synthetic_components: false,
            nets: Vec::new(),
            divider_char: '/',
            bus_bit_chars: ('[', ']'),
            die_map: None,
        }
    }

    fn bits(acc: &[CellOpticalSummary]) -> Vec<[u64; 4]> {
        acc.iter()
            .map(|a| {
                [
                    a.cov_per_area,
                    a.height_weighted,
                    a.aniso_weighted,
                    a.grating_per_area,
                ]
                .map(f64::to_bits)
            })
            .collect()
    }

    #[test]
    fn bands_of_rows_sum_every_tile_as_one_thread_does() {
        let layout = die();
        let (w, h, serial) = accumulate(&layout, 1).unwrap();
        assert_eq!((w, h), (DIE_MAP_MAX_DIM, DIE_MAP_MAX_DIM));
        // Every band, the short last one of three threads included, has material.
        for rows in [0..64, 64..86, 86..128, 128..172, 172..192, 192..256] {
            let band = &serial[rows.start * 256..rows.end * 256];
            assert!(band.iter().any(|a| a.grating_per_area > 0.0), "{rows:?}");
        }
        for budget in 2..=4 {
            let (pw, ph, par) = accumulate(&layout, budget).unwrap();
            assert_eq!((pw, ph), (w, h));
            assert!(bits(&par) == bits(&serial), "budget {budget}");
        }
        let tiles: Vec<DieTile> = serial.iter().map(|a| a.tile()).collect();
        assert_eq!(build_die_map(&layout).unwrap().tiles, tiles);
    }
}
