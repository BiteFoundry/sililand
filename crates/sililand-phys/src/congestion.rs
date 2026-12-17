//! GCell relative metal density of a physical layout (the `C` overlay).
//!
//! Each visible metal `Rect` / `Polygon` of positive area adds its run
//! length, horizontal or vertical by its whole placed shape, to the GCells it
//! covers in proportion to the area it has in each. A GCell's load is
//! `max(Σ horizontal / GCell width, Σ vertical / GCell height)`, shown as a
//! percentage of the median non-empty GCell. This is relative metal density,
//! not track overflow: the layout carries no track capacities, GDS/OAS metal
//! has no net names, and DEF pins and via covers count as metal too.
//!
//! Like [`build_die_map`](crate::build_die_map), cells are summed once bottom-up;
//! instances (or whole arrays) no larger than a GCell spread that summary
//! over the GCells they cover instead of being expanded.

use foldhash::HashSet;

use crate::die_map::lattice_reach;
use crate::hier::{array_range, grid_blocks, grid_range, invert};
use crate::{
    Affine2d, ArrayGrid, CellRef, ORIGIN, PhysGeom, PhysRef, PhysShape, PhysicalLayout,
    RepeatedGeom, StackRole, chip_aabb_to_world, chip_to_world, classify_stack, world_aabb_to_chip,
};
use sililand_core::name::unescape_def;
use sililand_scene::{Aabb, Layer, LayerId, Point, Primitive, Scene, SceneItem, rc_heat_color};

/// GCells along the longer die axis (`128 * 128 * 8 B = 128 KiB` of cells).
pub const CONGESTION_MAX_DIM: u16 = 128;
/// What the map measures, for the Inspector.
pub const CONGESTION_SCOPE: &str = "relative metal density: visible metal rect/polygon run per GCell vs the median GCell \
     (DEF power nets VDD/VSS/VPWR/VGND excluded; pins, via covers and unnamed metal included)";
/// DEF nets whose metal is power delivery rather than routing.
const PG_NETS: [&str; 4] = ["VDD", "VSS", "VPWR", "VGND"];
/// Instances at most this many GCells across spread their summary instead of being expanded.
const SPLAT_CELLS: f64 = 1.0;
/// Displayed percentages saturate here.
const PCT_MAX: f64 = 999.0;
/// How many hotspots the map keeps.
const HOTSPOTS: usize = 5;

/// One GCell; percentages are of the median non-empty GCell's load.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GCell {
    /// Horizontal run per GCell width (saturates at 999).
    pub h_pct: u16,
    /// Vertical run per GCell height (saturates at 999).
    pub v_pct: u16,
    /// `max(h, v)` (saturates at 999).
    pub peak_util_pct: u16,
    /// Contributing shapes touching this GCell (saturating).
    pub shape_count: u16,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CongestionMap {
    /// Die bounds in screen-world coordinates (`+Y` down, as `PhysicalLayout.bounds`).
    pub bounds: Aabb,
    pub width: u16,
    pub height: u16,
    /// Row-major `width * height` GCells (`row = 0` at `bounds.min_y`).
    pub cells: Vec<GCell>,
    /// The highest load before saturation.
    pub max_util_pct: u32,
    /// GCells above the median (`> 100%`), before rounding.
    pub above_median_cells: usize,
    /// Top five `(gx, gy, util_pct)` by load, ties by `(gy, gx)`.
    pub hotspots: Vec<(u16, u16, u32)>,
    /// Placed metal shapes that contributed.
    pub contributed_shapes: u64,
}

impl CongestionMap {
    /// Builds the map of `layout`'s visible metal; `None` for empty or
    /// invalid bounds, no contributing metal, or a self-placing hierarchy.
    pub fn build(layout: &PhysicalLayout) -> Option<Self> {
        layout.cells.get(layout.top_cell)?;
        let bounds = layout.bounds;
        let finite = [bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y]
            .iter()
            .all(|v| v.is_finite());
        if !finite || bounds.width() <= 0.0 || bounds.height() <= 0.0 {
            return None;
        }
        let long = bounds.width().max(bounds.height());
        let max = f64::from(CONGESTION_MAX_DIM);
        let dim = |side: f64| (side / long * max).round().clamp(1.0, max) as u16;
        let (width, height) = (dim(bounds.width()), dim(bounds.height()));
        let (w, h) = (usize::from(width), usize::from(height));
        let len = layout
            .layers
            .iter()
            .map(|l| l.id.index() + 1)
            .max()
            .unwrap_or(0);
        let mut metal = vec![false; len];
        for s in classify_stack(&layout.layers) {
            let visible = layout.layers.iter().any(|l| l.id == s.id && l.visible);
            metal[s.id.index()] = visible && s.role == StackRole::Metal;
        }
        let pg = (layout.nets.iter())
            .filter(|n| is_pg(&n.net_name))
            .map(|n| n.id)
            .collect();
        let mut b = Builder {
            layout,
            metal,
            pg,
            memo: vec![None; layout.cells.len()],
            origin: Point::new(bounds.min_x, bounds.min_y),
            cell: (bounds.width() / w as f64, bounds.height() / h as f64),
            width: w,
            height: h,
            acc: vec![Acc::default(); w * h],
            shapes: 0,
            outline: Vec::new(),
            bands: Vec::new(),
        };
        // The top's own shapes need no summary, only its children's.
        b.memo[layout.top_cell] = Some(Memo::Visiting);
        let top = &layout.cells[layout.top_cell];
        for i in 0..top.ref_count() {
            b.summarize(top.ref_cell(i))?;
        }
        b.place(layout.top_cell, Affine2d::IDENTITY);
        if b.shapes == 0 {
            return None;
        }
        let (cw, ch) = b.cell;
        let loads: Vec<f64> = b.acc.iter().map(|a| (a.h / cw).max(a.v / ch)).collect();
        let mut positive: Vec<f64> = loads.iter().copied().filter(|&d| d > 0.0).collect();
        if positive.is_empty() {
            return None;
        }
        positive.sort_by(f64::total_cmp);
        let n = positive.len();
        let median = if n % 2 == 1 {
            positive[n / 2]
        } else {
            (positive[n / 2 - 1] + positive[n / 2]) / 2.0
        };
        let pct = |d: f64| d / median * 100.0;
        let shown = |d: f64| pct(d).round().min(PCT_MAX) as u16;
        let cells = (b.acc.iter().zip(&loads))
            .map(|(a, &d)| GCell {
                h_pct: shown(a.h / cw),
                v_pct: shown(a.v / ch),
                peak_util_pct: shown(d),
                shape_count: a.n.min(u32::from(u16::MAX)) as u16,
            })
            .collect();
        let mut order: Vec<usize> = (0..loads.len()).filter(|&i| loads[i] > 0.0).collect();
        // Stable: equal loads keep row-major (gy, gx) order.
        order.sort_by(|&x, &y| loads[y].total_cmp(&loads[x]));
        let hotspots = (order.iter().take(HOTSPOTS))
            .map(|&i| ((i % w) as u16, (i / w) as u16, pct(loads[i]).round() as u32))
            .collect();
        Some(Self {
            bounds,
            width,
            height,
            cells,
            max_util_pct: pct(positive[n - 1]).round() as u32,
            above_median_cells: loads.iter().filter(|&&d| d > median).count(),
            hotspots,
            contributed_shapes: b.shapes,
        })
    }

    /// GCell `(gx, gy)`.
    pub fn cell(&self, gx: u16, gy: u16) -> Option<GCell> {
        (gx < self.width && gy < self.height)
            .then(|| self.cells[usize::from(gy) * usize::from(self.width) + usize::from(gx)])
    }

    /// One Inspector line: what is measured and where it peaks.
    pub fn summary(&self) -> String {
        let hot = (self.hotspots.first())
            .map(|&(x, y, p)| format!(", hottest GCell ({x}, {y}) {p}%"))
            .unwrap_or_default();
        format!(
            "relative metal density (median GCell = 100%): max {}%, {} GCells above median, \
             {} shapes{hot}",
            self.max_util_pct, self.above_median_cells, self.contributed_shapes
        )
    }
}

/// Replaces the `LayerId::PHYS_CONGESTION` overlay with soft translucent
/// GCell fills of `map` (none for `None`), above every base layer. Items
/// select nothing and `scene.bounds` stays.
pub fn apply_congestion_overlay(scene: &mut Scene, map: Option<&CongestionMap>) {
    scene
        .items
        .retain(|it| it.layer != LayerId::PHYS_CONGESTION);
    scene.layers.retain(|l| l.id != LayerId::PHYS_CONGESTION);
    if let Some(map) = map {
        apply_congestion_overlay_clean(scene, map);
    }
}

/// [`apply_congestion_overlay`] of `map` on a scene that holds no
/// congestion overlay yet, such as a fresh viewport query: nothing to strip,
/// so its items are not scanned.
pub fn apply_congestion_overlay_clean(scene: &mut Scene, map: &CongestionMap) {
    let z_order = scene.max_base_z().saturating_add(5);
    scene.layers.push(Layer {
        z_order,
        ..Layer::phys_congestion(true)
    });
    let w = usize::from(map.width).max(1);
    let (cw, ch) = (
        map.bounds.width() / w as f64,
        map.bounds.height() / f64::from(map.height.max(1)),
    );
    for (i, c) in map.cells.iter().enumerate() {
        if c.shape_count == 0 && c.peak_util_pct == 0 {
            continue;
        }
        let (x, y) = (
            map.bounds.min_x + (i % w) as f64 * cw,
            map.bounds.min_y + (i / w) as f64 * ch,
        );
        let pct = f32::from(c.peak_util_pct);
        // Under 15% stays faint; the fill strengthens up to 200%.
        let alpha = if pct < 15.0 {
            24
        } else {
            40 + (pct.min(200.0) * 0.4) as u8
        };
        let color = rc_heat_color(pct / 2.0).with_opacity(alpha);
        scene.items.push(SceneItem {
            layer: LayerId::PHYS_CONGESTION,
            design_ref: None,
            primitive: Primitive::Rect {
                min: Point::new(x, y),
                max: Point::new(x + cw, y + ch),
                fill: Some(color),
                stroke: color,
                double_border: false,
            },
        });
    }
}

/// Run length (μm) along each axis and contributing shapes.
#[derive(Debug, Clone, Copy, Default)]
struct Load {
    h: f64,
    v: f64,
    n: u64,
}

impl Load {
    fn add(&mut self, o: Load, k: u64) {
        self.h += o.h * k as f64;
        self.v += o.v * k as f64;
        self.n = self.n.saturating_add(o.n.saturating_mul(k));
    }

    /// `k` of this load at once.
    fn times(self, k: u64) -> Self {
        let mut total = Self::default();
        total.add(self, k);
        total
    }

    /// This cell-local load placed by `x`: scaled, and turned when `x`
    /// lays the local x axis closer to vertical.
    fn placed(self, x: Affine2d) -> Self {
        let scale = (x.a * x.d - x.b * x.c).abs().sqrt();
        let (h, v) = if x.c.abs() > x.a.abs() {
            (self.v, self.h)
        } else {
            (self.h, self.v)
        };
        Self {
            h: h * scale,
            v: v * scale,
            n: self.n,
        }
    }
}

/// Per-GCell accumulator.
#[derive(Debug, Clone, Copy, Default)]
struct Acc {
    h: f64,
    v: f64,
    n: u32,
}

/// Where a placed shape lies: a GCell-unit box, or the world polygon
/// `footprint` left in its `outline`.
enum Foot {
    Box(Aabb),
    Polygon,
}

#[derive(Debug, Clone, Copy)]
enum Memo {
    Visiting,
    Done(Load),
}

struct Builder<'a> {
    layout: &'a PhysicalLayout,
    /// Visible metal per `LayerId::index()`.
    metal: Vec<bool>,
    /// DEF power/ground net ids.
    pg: HashSet<u32>,
    memo: Vec<Option<Memo>>,
    /// World corner of GCell `(0, 0)` and the world size of a GCell.
    origin: Point,
    cell: (f64, f64),
    width: usize,
    height: usize,
    acc: Vec<Acc>,
    shapes: u64,
    /// Polygon points and GCell row bands, reused from shape to shape.
    outline: Vec<Point>,
    bands: Vec<Aabb>,
}

impl Builder<'_> {
    /// Load of cell `idx` in its own frame; `None` when it places itself.
    fn summarize(&mut self, idx: usize) -> Option<Load> {
        match self.memo[idx] {
            Some(Memo::Done(l)) => return Some(l),
            Some(Memo::Visiting) => return None,
            None => self.memo[idx] = Some(Memo::Visiting),
        }
        let cell = &self.layout.cells[idx];
        let mut total = Load::default();
        let mut outline = std::mem::take(&mut self.outline);
        for s in cell.shapes() {
            // A repetition loads once per copy.
            let (g, n) = match &s.geom {
                PhysGeom::Repeated(r) => (&r.geom, copies(&r.grid)),
                g => (g, 1),
            };
            if let Some((_, l)) = self.footprint(&s, g, Affine2d::IDENTITY, &mut outline) {
                total.add(l, n);
            }
        }
        self.outline = outline;
        for r in cell.decoded_refs(&self.layout.cells) {
            let child = self.summarize(r.cell_idx)?;
            let base = Affine2d::from_gds(r.origin, r.angle_deg, r.reflect_x, r.mag);
            total.add(
                child.placed(base),
                u64::from(r.cols()) * u64::from(r.rows()),
            );
        }
        self.memo[idx] = Some(Memo::Done(total));
        Some(total)
    }

    /// Where `g`, metal of shape `s`, placed by `x` lies and its load, a
    /// polygon's world points in `world`; `None` for anything else.
    fn footprint(
        &self,
        s: &PhysShape,
        g: &PhysGeom,
        x: Affine2d,
        world: &mut Vec<Point>,
    ) -> Option<(Foot, Load)> {
        if !self.metal.get(s.layer.index()).copied().unwrap_or(false)
            || matches!(s.ref_id, Some(PhysRef::Net(id)) if self.pg.contains(&id))
        {
            return None;
        }
        let corners = |b: Aabb| {
            [
                Point::new(b.min_x, b.min_y),
                Point::new(b.max_x, b.min_y),
                Point::new(b.max_x, b.max_y),
                Point::new(b.min_x, b.max_y),
            ]
        };
        let placed = |&p: &Point| chip_to_world(x.apply(p));
        world.clear();
        match g {
            PhysGeom::Rect(b) if axis_aligned(x) => {
                let b = self.to_cells(chip_aabb_to_world(x.apply_aabb(*b)));
                let (w, h) = (b.width() * self.cell.0, b.height() * self.cell.1);
                if w * h <= 0.0 {
                    return None;
                }
                let load = if w >= h {
                    Load { h: w, v: 0.0, n: 1 }
                } else {
                    Load { h: 0.0, v: h, n: 1 }
                };
                return Some((Foot::Box(b), load));
            }
            // A turned rectangle is the polygon of its corners.
            PhysGeom::Rect(b) => world.extend(corners(*b).iter().map(placed)),
            PhysGeom::Polygon(pts) => world.extend(pts.iter().map(placed)),
            PhysGeom::Via(_) | PhysGeom::Label(_) | PhysGeom::Repeated(_) => return None,
        }
        let (mut twice, mut run_x, mut run_y) = (0.0, 0.0, 0.0);
        for (i, p) in world.iter().enumerate() {
            let q = world[(i + 1) % world.len()];
            twice += p.x * q.y - q.x * p.y;
            run_x += (q.x - p.x).abs();
            run_y += (q.y - p.y).abs();
        }
        if twice == 0.0 || !twice.is_finite() {
            return None;
        }
        // A ribbon's outline runs twice along its length.
        let load = if run_x >= run_y {
            Load {
                h: run_x / 2.0,
                v: 0.0,
                n: 1,
            }
        } else {
            Load {
                h: 0.0,
                v: run_y / 2.0,
                n: 1,
            }
        };
        Some((Foot::Polygon, load))
    }

    /// World polygon `pts`, turned into GCell units, as one GCell-unit box per
    /// GCell row in `out`: the span it covers in that row.
    fn bands(&self, pts: &mut [Point], out: &mut Vec<Aabb>) {
        for p in pts.iter_mut() {
            let t = self.to_cells(Aabb::from_point(*p));
            *p = Point::new(t.min_x, t.min_y);
        }
        let pts = &*pts;
        let b = (pts.iter().map(|&p| Aabb::from_point(p)))
            .reduce(Aabb::union)
            .unwrap_or(Aabb::new(0.0, 0.0, 0.0, 0.0));
        out.clear();
        out.extend(
            span(b.min_y, b.max_y, self.height)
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
                .filter(|b| b.min_x <= b.max_x),
        );
    }

    /// Adds `load` to the GCells under GCell-unit `boxes`, each its share of
    /// their total area; a box only touching a GCell adds nothing to it.
    /// Whether any GCell of the die took a share.
    fn spread(&mut self, boxes: &[Aabb], load: Load) -> bool {
        let total: f64 = boxes.iter().map(|b| b.width() * b.height()).sum();
        if total.is_nan() || total <= 0.0 {
            return false;
        }
        let mut added = false;
        let count = u32::try_from(load.n).unwrap_or(u32::MAX);
        for b in boxes {
            for row in span(b.min_y, b.max_y, self.height) {
                let oy = b.max_y.min(row as f64 + 1.0) - b.min_y.max(row as f64);
                for c in span(b.min_x, b.max_x, self.width) {
                    let ox = b.max_x.min(c as f64 + 1.0) - b.min_x.max(c as f64);
                    if ox > 0.0 && oy > 0.0 {
                        added = true;
                        let k = ox * oy / total;
                        let a = &mut self.acc[row * self.width + c];
                        a.h += load.h * k;
                        a.v += load.v * k;
                        a.n = a.n.saturating_add(count);
                    }
                }
            }
        }
        added
    }

    /// Accumulates cell `idx` placed by `x` (cell-local chip -> top chip).
    fn place(&mut self, idx: usize, x: Affine2d) {
        let cell = &self.layout.cells[idx];
        let (mut outline, mut bands) = (
            std::mem::take(&mut self.outline),
            std::mem::take(&mut self.bands),
        );
        for s in cell.shapes() {
            match &s.geom {
                PhysGeom::Repeated(r) => self.place_repeated(&s, r, x, &mut outline, &mut bands),
                g => {
                    self.deposit(&s, g, x, 1, &mut outline, &mut bands);
                }
            }
        }
        (self.outline, self.bands) = (outline, bands);
        for r in cell.decoded_refs(&self.layout.cells) {
            self.place_ref(&r, x);
        }
    }

    /// Spreads `g` of shape `s` placed by `x`, `mult` copies lying on one
    /// another; whether any GCell took a share.
    fn deposit(
        &mut self,
        s: &PhysShape,
        g: &PhysGeom,
        x: Affine2d,
        mult: u64,
        outline: &mut Vec<Point>,
        bands: &mut Vec<Aabb>,
    ) -> bool {
        let added = match self.footprint(s, g, x, outline) {
            Some((Foot::Box(b), load)) => self.spread(&[b], load.times(mult)),
            Some((Foot::Polygon, load)) => {
                self.bands(outline, bands);
                self.spread(bands, load.times(mult))
            }
            None => false,
        };
        if added {
            self.shapes = self.shapes.saturating_add(mult);
        }
        added
    }

    /// Repetition `r` of shape `s` placed by `x`. Copies lying on one
    /// another count as one placement of many; a repetition within a GCell
    /// spreads whole; few placements meeting the die spread one by one, and
    /// more share their total load among the GCells by how many copies
    /// reach each.
    fn place_repeated(
        &mut self,
        s: &PhysShape,
        r: &RepeatedGeom,
        x: Affine2d,
        outline: &mut Vec<Point>,
        bands: &mut Vec<Aabb>,
    ) {
        let Some((_, load)) = self.footprint(s, &r.geom, x, outline) else {
            return;
        };
        let n = copies(&r.grid);
        let whole = x.apply_aabb(r.bbox);
        let span = self.to_cells(chip_aabb_to_world(whole));
        if span.width() <= SPLAT_CELLS && span.height() <= SPLAT_CELLS {
            return self.splat(whole, load.times(n));
        }
        let Some(inv) = invert(x) else {
            return;
        };
        let local = |w: Aabb| inv.apply_aabb(world_aabb_to_chip(w));
        let b0 = r.geom.bbox();
        // One lattice point per place, its copies stacked `mult` deep.
        let mut grid = r.grid;
        let mut mult = 1;
        if grid.col_step == ORIGIN {
            (mult, grid.cols) = (mult * u64::from(grid.cols), 1);
        }
        if grid.row_step == ORIGIN {
            (mult, grid.rows) = (mult * u64::from(grid.rows), 1);
        }
        let cells = self.width * self.height;
        let elem = self.to_cells(chip_aabb_to_world(x.apply_aabb(b0)));
        let per = (elem.width().ceil() + 1.0) * (elem.height().ceil() + 1.0);
        let places = grid_range(&grid, b0, local(self.die())).map_or(0.0, |(rows, cols)| {
            f64::from(rows.end() - rows.start() + 1) * f64::from(cols.end() - cols.start() + 1)
        });
        if places * per <= 4.0 * cells as f64 {
            grid_blocks(&grid, b0, Some(local(self.die())), |(rows, cols)| {
                for row in rows {
                    for c in cols.clone() {
                        let at = x.offset_by(grid.offset(c, row));
                        self.deposit(s, &r.geom, at, mult, outline, bands);
                    }
                }
            });
            return;
        }
        // Copies reaching each GCell, of the whole lattice, then the share.
        let (o, (cw, ch)) = (self.origin, self.cell);
        let reach: Vec<u64> = (0..cells)
            .map(|i| {
                let (gx, gy) = ((i % self.width) as f64, (i / self.width) as f64);
                let gcell = Aabb::new(
                    o.x + gx * cw,
                    o.y + gy * ch,
                    o.x + (gx + 1.0) * cw,
                    o.y + (gy + 1.0) * ch,
                );
                grid_range(&r.grid, b0, local(gcell)).map_or(0, |(rows, cols)| {
                    u64::from(rows.end() - rows.start() + 1)
                        * u64::from(cols.end() - cols.start() + 1)
                })
            })
            .collect();
        let sum: f64 = reach.iter().map(|&k| k as f64).sum();
        if sum <= 0.0 {
            return;
        }
        let total = load.times(n);
        for (a, &k) in self.acc.iter_mut().zip(&reach).filter(|(_, k)| **k > 0) {
            let share = k as f64 / sum;
            a.h += total.h * share;
            a.v += total.v * share;
            a.n = a.n.saturating_add(u32::try_from(k).unwrap_or(u32::MAX));
        }
        self.shapes = self.shapes.saturating_add(n);
    }

    /// Spreads the summary `load` of a placement covering chip box `chip`.
    fn splat(&mut self, chip: Aabb, load: Load) {
        let b = self.to_cells(chip_aabb_to_world(chip));
        if self.spread(&[b], load) {
            self.shapes = self.shapes.saturating_add(load.n);
        }
    }

    /// Reference `r` of a cell placed by `parent`: a placement (or a whole
    /// array) no wider than a GCell spreads its summary, a larger one is
    /// expanded; array instances are visited only where they meet the die.
    fn place_ref(&mut self, r: &CellRef, parent: Affine2d) {
        let Some(Memo::Done(sum)) = self.memo[r.cell_idx] else {
            return;
        };
        if sum.n == 0 {
            return;
        }
        let child = self.layout.cells[r.cell_idx].local_bbox;
        let base = Affine2d::from_gds(r.origin, r.angle_deg, r.reflect_x, r.mag);
        let first = base.then(parent);
        let small = |b: Aabb| {
            let t = self.to_cells(chip_aabb_to_world(b));
            t.width() <= SPLAT_CELLS && t.height() <= SPLAT_CELLS
        };
        if !r.is_array() {
            if small(first.apply_aabb(child)) {
                self.splat(first.apply_aabb(child), sum.placed(first));
            } else {
                self.place(r.cell_idx, first);
            }
            return;
        }
        let whole = parent.apply_aabb(r.parent_bbox);
        if small(whole) {
            let mut total = Load::default();
            total.add(sum.placed(first), u64::from(r.cols()) * u64::from(r.rows()));
            self.splat(whole, total);
            return;
        }
        let die = world_aabb_to_chip(self.die());
        let b0 = base.apply_aabb(child);
        let reach = match invert(parent) {
            Some(inv) => lattice_reach(r, b0, inv, self.die()),
            None => array_range(r, b0, r.parent_bbox),
        };
        let Some((cols, rows)) = reach else {
            return;
        };
        let (cs, rs) = (r.col_step(), r.row_step());
        let tiny = small(first.apply_aabb(child));
        let placed = sum.placed(first);
        for row in rows {
            for c in cols.clone() {
                let (c, row) = (f64::from(c), f64::from(row));
                let inst = Affine2d {
                    tx: base.tx + c * cs.x + row * rs.x,
                    ty: base.ty + c * cs.y + row * rs.y,
                    ..base
                }
                .then(parent);
                let bbox = inst.apply_aabb(child);
                if !bbox.intersects(die) {
                    continue;
                }
                if tiny {
                    self.splat(bbox, placed);
                } else {
                    self.place(r.cell_idx, inst);
                }
            }
        }
    }

    /// The die in world coordinates.
    fn die(&self) -> Aabb {
        let (o, (cw, ch)) = (self.origin, self.cell);
        Aabb::new(
            o.x,
            o.y,
            o.x + cw * self.width as f64,
            o.y + ch * self.height as f64,
        )
    }

    /// World box `b` in GCell units, GCell `(0, 0)` spanning `[0, 1]` on both axes.
    fn to_cells(&self, b: Aabb) -> Aabb {
        let (o, (cw, ch)) = (self.origin, self.cell);
        Aabb::new(
            (b.min_x - o.x) / cw,
            (b.min_y - o.y) / ch,
            (b.max_x - o.x) / cw,
            (b.max_y - o.y) / ch,
        )
    }
}

/// Whether DEF net `name` is a power net. An escape at most doubles a name,
/// so a longer one is no power net without being read.
fn is_pg(name: &str) -> bool {
    let name = name.trim();
    name.len() <= 2 * 4 && PG_NETS.contains(&unescape_def(name).as_ref())
}

/// Whether `x` keeps rectangles axis-aligned (multiples of 90°).
fn axis_aligned(x: Affine2d) -> bool {
    const EPS: f64 = 1e-9;
    (x.b.abs() < EPS && x.c.abs() < EPS) || (x.a.abs() < EPS && x.d.abs() < EPS)
}

/// Copies of a repetition.
fn copies(grid: &ArrayGrid) -> u64 {
    u64::from(grid.cols) * u64::from(grid.rows)
}

/// GCells `lo..hi` (GCell units) touches on an axis of `n`.
fn span(lo: f64, hi: f64, n: usize) -> std::ops::Range<usize> {
    let lo = lo.floor().max(0.0) as usize;
    lo..(hi.ceil().max(0.0) as usize).min(n)
}
