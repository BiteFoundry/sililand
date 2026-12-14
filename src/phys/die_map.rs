//! Compact fixed-resolution optical density & diffraction map of a physical die.
//!
//! [`DieMap::build`] sums each cell's material once, bottom-up, into a
//! per-area summary, then walks the hierarchy from the top: instances wider
//! than about a tile are expanded so the channels between them stay dark,
//! smaller ones splat their summary onto the tiles they cover, and dense
//! arrays of tiny cells spread it over the tiles their lattice reaches without
//! visiting each instance.

use std::ops::Range;

use ratatui::layout::Rect;

use crate::phys::hier::{array_range, invert};
use crate::phys::{
    Affine2d, CellRef, PhysGeom, PhysShape, PhysicalLayout, chip_aabb_to_world, chip_to_world,
    world_aabb_to_chip,
};
use crate::scene::{Aabb, Camera, Point, Rgba};

/// Maximum tile count along the longer die axis (`256 * 256 * 4 B = 262,144 B` tile payload cap).
pub const DIE_MAP_MAX_DIM: u16 = 256;

/// Deep bare-silicon substrate color (`#0d111a`).
const SILICON_BASE: Rgba = Rgba::rgb(13, 17, 26);
/// Layers that outline or guide placement rather than deposit material.
const GUIDE_LAYERS: [&str; 4] = ["prBoundary", "rows", "placementBlockage", "routingBlockage"];
/// Side of the square a point via deposits, in μm.
const VIA_SIDE: f64 = 0.2;
/// Instances at most this many tiles across splat their cell summary instead of being expanded.
const SPLAT_TILES: f64 = 1.5;
/// Micrograph palette by phase: steel blue, teal, silver-gold, soft violet, back to steel blue.
const PALETTE: [(f32, [f32; 3]); 5] = [
    (0.0, [34.0, 86.0, 110.0]),
    (0.30, [56.0, 148.0, 156.0]),
    (0.62, [186.0, 168.0, 124.0]),
    (0.85, [138.0, 98.0, 152.0]),
    (1.0, [34.0, 86.0, 110.0]),
];

/// Optical properties of one silicon die tile.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DieTile {
    /// Total metal/poly/active coverage density (`0` = bare silicon, `255` = saturated).
    pub density: u8,
    /// Height-weighted metal stack level (`0` = lower poly/M1, `255` = top metal).
    pub stack_height: u8,
    /// Horizontal (`+127`) vs vertical (`-127`) routing anisotropy (`0` = isotropic).
    pub anisotropy: i8,
    /// Fine-feature diffraction grating strength (`0..=255`).
    pub grating: u8,
}

/// Compact fixed-resolution optical density & diffraction map of a physical die.
#[derive(Debug, Clone, PartialEq)]
pub struct DieMap {
    /// Die bounds in screen-world coordinates (`+Y` down, matching `PhysicalLayout.bounds`).
    pub bounds: Aabb,
    pub width: u16,
    pub height: u16,
    /// Row-major `width * height` tiles (`row = 0` maps to `bounds.min_y`).
    pub tiles: Vec<DieTile>,
}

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

impl DieMap {
    /// Builds an optical die map from `layout`; returns `None` for empty or
    /// degenerate layouts and for a cell hierarchy that places itself.
    pub fn build(layout: &PhysicalLayout) -> Option<Self> {
        layout.cells.get(layout.top_cell)?;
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
            acc: vec![CellOpticalSummary::default(); w * h],
        };
        b.summarize(layout.top_cell)?;
        b.place(layout.top_cell, Affine2d::IDENTITY);
        let tiles = b.acc.iter().map(|a| a.tile()).collect();
        Some(Self {
            bounds,
            width,
            height,
            tiles,
        })
    }

    /// Evaluates the shaded silicon color at normalized die coordinates `u, v` in `[0.0, 1.0]`.
    pub fn shade_uv(&self, u: f32, v: f32) -> Rgba {
        let (w, h) = (usize::from(self.width), usize::from(self.height));
        if w == 0 || h == 0 || self.tiles.len() < w * h {
            return SILICON_BASE;
        }
        // Tile centres sit at `(i + 0.5) / n`; past the outer centres the edge tile repeats.
        let axis = |t: f32, n: usize| {
            let f = (t.clamp(0.0, 1.0) * n as f32 - 0.5).max(0.0);
            let i = f as usize;
            (i, (i + 1).min(n - 1), f - i as f32)
        };
        let ((c0, c1, fx), (r0, r1, fy)) = (axis(u, w), axis(v, h));
        let t = [(c0, r0), (c1, r0), (c0, r1), (c1, r1)].map(|(c, r)| self.tiles[r * w + c]);
        let sample = |f: fn(DieTile) -> f32| {
            lerp(lerp(f(t[0]), f(t[1]), fx), lerp(f(t[2]), f(t[3]), fx), fy)
        };
        let d = sample(|t| f32::from(t.density)) / 255.0;
        if d == 0.0 {
            return SILICON_BASE;
        }
        let height = sample(|t| f32::from(t.stack_height)) / 255.0;
        let aniso = sample(|t| f32::from(t.anisotropy)) / 127.0;
        let g = sample(|t| f32::from(t.grating)) / 255.0;
        // Thin-film interference shifts with stack height and the grazing angle;
        // fine gratings spread it into diffraction colours.
        let angle = u * 0.55 + v * 0.35 - 0.45;
        let phase = (height * 0.72 + angle * (0.25 + 0.55 * g) + aniso * 0.16).rem_euclid(1.0);
        let i = PALETTE[1..].iter().position(|s| phase <= s.0).unwrap_or(3);
        let ((p0, a), (p1, b)) = (PALETTE[i], PALETTE[i + 1]);
        let irid = [0, 1, 2].map(|k| lerp(a[k], b[k], (phase - p0) / (p1 - p0)));
        // Coarse metal reads as brushed silver-bronze, fine gratings keep their colour.
        let luma = 0.30 * irid[0] + 0.59 * irid[1] + 0.11 * irid[2];
        let sat = 0.3 + 0.7 * g;
        let base = [SILICON_BASE.r, SILICON_BASE.g, SILICON_BASE.b];
        let [r, g, b] = [(0, 1.06), (1, 1.0), (2, 0.86)].map(|(k, tint)| {
            let metal = lerp(luma * tint, irid[k], sat);
            lerp(f32::from(base[k]), metal, d).round() as u8
        });
        Rgba::rgb(r, g, b)
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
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
fn layer_optics(layout: &PhysicalLayout) -> Vec<(f32, f32)> {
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
        table[index] = ((0.45 + 0.55 * h) as f32, h as f32);
    }
    table
}

/// Layer-weighted material per unit area: coverage, and coverage times
/// height, anisotropy and fine-feature share. Also the per-tile accumulator.
#[derive(Debug, Clone, Copy, Default)]
struct CellOpticalSummary {
    cov_per_area: f32,
    height_weighted: f32,
    aniso_weighted: f32,
    grating_per_area: f32,
}

impl CellOpticalSummary {
    fn add(&mut self, o: Self, k: f64) {
        let k = k as f32;
        self.cov_per_area += o.cov_per_area * k;
        self.height_weighted += o.height_weighted * k;
        self.aniso_weighted += o.aniso_weighted * k;
        self.grating_per_area += o.grating_per_area * k;
    }

    /// This material placed by `x`: a quarter turn swaps horizontal and vertical runs.
    fn oriented(self, x: Affine2d) -> Self {
        let turn = (x.a * x.a - x.c * x.c) / (x.a * x.a + x.c * x.c);
        Self {
            aniso_weighted: self.aniso_weighted * turn as f32,
            ..self
        }
    }

    /// The tile this accumulated material shows as; Beer-Lambert saturation applies once, here.
    fn tile(self) -> DieTile {
        let cov = self.cov_per_area;
        if cov <= 0.0 {
            return DieTile::default();
        }
        let unit = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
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
    layers: Vec<(f32, f32)>,
    /// Per cell: `None` until [`Builder::summarize`] reaches it.
    memo: Vec<Option<Memo>>,
    /// World position of tile `(0, 0)`'s corner and the world size of a tile.
    origin: Point,
    tile: (f64, f64),
    width: usize,
    height: usize,
    acc: Vec<CellOpticalSummary>,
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
        for s in &cell.shapes {
            if let Some((_, a, m)) = self.footprint(s, Affine2d::IDENTITY) {
                total.add(m, a);
            }
        }
        for r in &cell.refs {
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

    /// `s` placed by `xform`: its footprint, area (μm²) and material per unit area;
    /// `None` for labels and weightless layers.
    fn footprint(
        &self,
        s: &PhysShape,
        xform: Affine2d,
    ) -> Option<(Footprint, f64, CellOpticalSummary)> {
        let &(weight, height) = self.layers.get(s.layer.index()).filter(|l| l.0 > 0.0)?;
        let world = |p: Point| chip_to_world(xform.apply(p));
        let (fp, a, aniso) = match &s.geom {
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
            PhysGeom::Label(_) => return None,
        };
        let size = match &fp {
            Footprint::Box(b) => *b,
            Footprint::Polygon(_) => chip_aabb_to_world(xform.apply_aabb(s.bbox())),
        };
        // A feature under half a tile on either axis diffracts like a grating line.
        let fine = size.width() < self.tile.0 * 0.5 || size.height() < self.tile.1 * 0.5;
        let m = CellOpticalSummary {
            cov_per_area: weight,
            height_weighted: weight * height,
            aniso_weighted: weight * aniso as f32,
            grating_per_area: if fine { weight } else { 0.0 },
        };
        Some((fp, a, m))
    }

    /// Accumulates cell `idx` placed by `xform` (cell-local chip -> top chip).
    fn place(&mut self, idx: usize, xform: Affine2d) {
        let layout = self.layout;
        let cell = &layout.cells[idx];
        for s in &cell.shapes {
            match self.footprint(s, xform) {
                Some((Footprint::Box(b), _, m)) => {
                    self.splat(self.to_tiles(b), m, 1.0, |_, _| true)
                }
                Some((Footprint::Polygon(pts), a, m)) => {
                    self.splat_polygon(&pts, a / (self.tile.0 * self.tile.1), m);
                }
                None => {}
            }
        }
        for r in &cell.refs {
            self.place_ref(r, xform);
        }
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
        let Some(inv) = invert(parent) else {
            return;
        };
        let child = &self.layout.cells[r.cell_idx];
        let b0 = base.apply_aabb(child.local_bbox);
        let (cs, rs) = (r.col_step(), r.row_step());
        let count = (u64::from(r.cols()) * u64::from(r.rows())) as f64;
        let det = (cs.x * rs.y - cs.y * rs.x).abs();
        let lattice_cell = if det > 0.0 {
            det
        } else {
            area(r.parent_bbox) / count
        };
        let fill = (area(child.local_bbox) * r.mag * r.mag / lattice_cell).min(1.0);
        let region = self.to_tiles(chip_aabb_to_world(parent.apply_aabb(r.parent_bbox)));
        let (origin, (tw, th)) = (self.origin, self.tile);
        self.splat(region, m, fill, |c, row| {
            let (x, y) = (origin.x + c as f64 * tw, origin.y + row as f64 * th);
            let tile = world_aabb_to_chip(Aabb::new(x, y, x + tw, y + th));
            array_range(r, b0, inv.apply_aabb(tile)).is_some()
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
    /// tile-unit box `b`.
    fn splat(
        &mut self,
        b: Aabb,
        m: CellOpticalSummary,
        k: f64,
        keep: impl Fn(usize, usize) -> bool,
    ) {
        for row in span(b.min_y, b.max_y, self.height) {
            let oy = b.max_y.min(row as f64 + 1.0) - b.min_y.max(row as f64);
            for c in span(b.min_x, b.max_x, self.width) {
                if keep(c, row) {
                    let ox = b.max_x.min(c as f64 + 1.0) - b.min_x.max(c as f64);
                    self.acc[row * self.width + c].add(m, ox * oy * k);
                }
            }
        }
    }

    /// Splats world polygon `pts` of `tile_area` tiles row by row over the span it
    /// covers in each tile row, so a bent ribbon lights only the tiles it crosses.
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
