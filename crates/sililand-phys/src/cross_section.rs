//! Vertical cross-sections of a physical layout: the layers a cut line from
//! A to B crosses, bottom to top, and where along it each owner's material
//! lies, as exact parameter ranges `t ∈ [0, 1]` of the line.

use smol_str::SmolStr;

use crate::hier::{array_range, grid_range, invert, row_cols};
use crate::{
    Affine2d, ArrayGrid, CellRef, CrossProbeMap, DrcReport, ORIGIN, PhysGeom, PhysRef, PhysShape,
    PhysicalLayout, RepeatedGeom, world_to_chip,
};
use sililand_core::ir::DesignRef;
use sililand_scene::{Aabb, Layer, LayerId, Point, Rgba};

/// Half the side of a point via, in top-level chip micrometres.
pub const VIA_HALF_UM: f64 = 0.15;
/// Pieces of one owner this close along the line join.
const JOIN_EPS: f64 = 1e-9;

/// Where a layer sits in the vertical stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackRole {
    /// Wells and implants in the substrate.
    Well,
    /// Diffusion and poly.
    Feol,
    /// A process mask that connects nothing (sky130 `npc`, `hvtp`).
    Mask,
    /// A contact or via.
    Cut,
    /// A routing layer, and any physical layer not named otherwise.
    Metal,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StackLayer {
    pub id: LayerId,
    pub name: SmolStr,
    /// At most five characters for the stack's axis (`M1`, `V2`, `TM1`),
    /// or the whole `L{layer}/{datatype}` of an unmapped GDS layer.
    pub short: SmolStr,
    pub z_order: i32,
    pub color: Rgba,
    pub role: StackRole,
    /// For a cut, the nearest conductor (metal or FEOL) below and above it
    /// in the whole stack, hidden layers included.
    pub connects_below: Option<LayerId>,
    pub connects_above: Option<LayerId>,
}

/// Material of one owner on one layer from `t0` to `t1` along the line.
#[derive(Debug, Clone, PartialEq)]
pub struct CrossSpan {
    pub layer: LayerId,
    pub t0: f64,
    pub t1: f64,
    pub ref_id: Option<PhysRef>,
    pub design_ref: Option<DesignRef>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CrossSection {
    /// The cut line in chip coordinates (`+Y` up, μm).
    pub a: Point,
    pub b: Point,
    pub length_um: f64,
    /// The visible layers, bottom first.
    pub stack: Vec<StackLayer>,
    /// The spans of each layer of `stack`, by `t0`.
    pub spans_by_layer: Vec<Vec<CrossSpan>>,
    /// `(t0, t1)` of each DRC violation box the line crosses, by `t0`.
    pub drc_spans: Vec<(f64, f64)>,
}

/// The physical layers with material, bottom first: the wells, then the
/// rest, each by `(z_order, id)`, with their roles; each cut joins the
/// nearest conductors of this whole stack, so hiding a metal never makes a
/// via reach the one beyond it. An unmapped GDS layer counts as a metal.
pub fn classify_stack(layers: &[Layer]) -> Vec<StackLayer> {
    let mut stack: Vec<StackLayer> = (layers.iter())
        .filter(|l| l.id.is_physical())
        .filter_map(|l| {
            let (role, short) = if unmapped_gds(&l.name) {
                (StackRole::Metal, l.name.clone())
            } else {
                let base = l.name.split([':', '/']).next().unwrap_or("");
                let base = base.to_ascii_lowercase();
                (role_of(&base)?, short_name(&base))
            };
            Some(StackLayer {
                id: l.id,
                name: l.name.clone(),
                short,
                z_order: l.z_order,
                color: l.color,
                role,
                connects_below: None,
                connects_above: None,
            })
        })
        .collect();
    stack.sort_by_key(|s| (u8::from(s.role != StackRole::Well), s.z_order, s.id.0));
    let conductor = |s: &&StackLayer| matches!(s.role, StackRole::Metal | StackRole::Feol);
    for i in 0..stack.len() {
        if stack[i].role == StackRole::Cut {
            stack[i].connects_below = stack[..i].iter().rev().find(conductor).map(|s| s.id);
            stack[i].connects_above = stack[i + 1..].iter().find(conductor).map(|s| s.id);
        }
    }
    stack
}

/// `L{layer}/{datatype}`, the name a GDS pair outside the layer map gets.
fn unmapped_gds(name: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
    (name.strip_prefix('L'))
        .and_then(|rest| rest.split_once('/'))
        .is_some_and(|(layer, datatype)| digits(layer) && digits(datatype))
}

/// The role of a lower-case layer name; `None` for guides, markers and
/// text with no material.
fn role_of(name: &str) -> Option<StackRole> {
    let numbered = |prefix: &str| {
        (name.strip_prefix(prefix))
            .is_some_and(|d| !d.is_empty() && d.bytes().all(|c| c.is_ascii_digit()))
    };
    Some(match name {
        "prboundary" | "rows" | "areaid" | "text" | "outline" | "poly_short" => return None,
        _ if name.ends_with("blockage") => return None,
        "nwell" | "pwell" | "nsdm" | "psdm" | "nsd" | "psd" => StackRole::Well,
        "diff" | "active" | "activ" | "tap" | "poly" | "gatpoly" => StackRole::Feol,
        "npc" | "hvtp" => StackRole::Mask,
        _ if ["licon", "mcon", "cont", "via", "topvia"]
            .iter()
            .any(|p| name.starts_with(p))
            || numbered("v")
            || name.find("_pr").is_some_and(|i| name[..i].contains('m')) =>
        {
            StackRole::Cut
        }
        _ => StackRole::Metal,
    })
}

/// `M3` for `met3`, `metal3` or `m3`, and `V2`, `TM1`, `TV1` alike; other names
/// upper-cased.
fn short_name(base: &str) -> SmolStr {
    let digits = base.trim_start_matches(|c: char| !c.is_ascii_digit());
    let tag = match &base[..base.len() - digits.len()] {
        "met" | "metal" | "m" => "M",
        "via" | "v" => "V",
        "topmetal" => "TM",
        "topvia" => "TV",
        _ => "",
    };
    let numbered = !digits.is_empty() && digits.bytes().all(|c| c.is_ascii_digit());
    let name = if !tag.is_empty() && numbered {
        format!("{tag}{digits}")
    } else {
        base.to_ascii_uppercase()
    };
    name.chars().take(5).collect::<String>().into()
}

impl PhysicalLayout {
    /// The cross-section under the cut line from `a` to `b` (world
    /// coordinates, `+Y` down) on the visible layers, cells expanded
    /// `max_depth` levels below the top as the viewer does but every shape
    /// exact: no LOD and no instance boxes. `drc` boxes are in chip
    /// coordinates already.
    ///
    /// Cells are searched through the indexes `PhysCellDef::new` and
    /// `build_index` make, as the loaders do; a cell without them is scanned
    /// whole, which is exact but slower.
    pub fn slice_cross_section(
        &self,
        a: Point,
        b: Point,
        max_depth: Option<usize>,
        xprobe: Option<&CrossProbeMap>,
        drc: Option<&DrcReport>,
    ) -> CrossSection {
        let (a, b) = (world_to_chip(a), world_to_chip(b));
        let visible = |id: LayerId| self.layers.iter().any(|l| l.id == id && l.visible);
        let stack: Vec<StackLayer> = (classify_stack(&self.layers).into_iter())
            .filter(|s| visible(s.id))
            .collect();
        let length_um = (b.x - a.x).hypot(b.y - a.y);
        let mut out = CrossSection {
            a,
            b,
            length_um,
            spans_by_layer: vec![Vec::new(); stack.len()],
            drc_spans: Vec::new(),
            stack,
        };
        if length_um.is_nan() || length_um < 1e-9 {
            return out;
        }
        let slots = out
            .stack
            .iter()
            .map(|s| s.id.index() + 1)
            .max()
            .unwrap_or(0);
        let mut slot = vec![None; slots];
        for (i, s) in out.stack.iter().enumerate() {
            slot[s.id.index()] = Some(i);
        }
        let mut cut = Slicer {
            layout: self,
            a,
            b,
            via_t: VIA_HALF_UM / length_um,
            slot,
            max_depth,
            hits: Vec::new(),
        };
        cut.cell(self.top_cell, Affine2d::IDENTITY, 0, None);
        let mut hits = cut.hits;
        let owner = |r: Option<PhysRef>| match r {
            None => (0, 0),
            Some(PhysRef::Component(id)) => (1, id),
            Some(PhysRef::Net(id)) => (2, id),
        };
        // Each owner's pieces of a layer join first, whatever lies between.
        hits.sort_unstable_by(|x, y| {
            (x.0, owner(x.1))
                .cmp(&(y.0, owner(y.1)))
                .then(x.2.total_cmp(&y.2))
        });
        let design_ref = |r: PhysRef| match (xprobe, r) {
            (Some(x), r) => x.resolve(r),
            (None, PhysRef::Component(id)) => DesignRef::PhysicalCell(id),
            (None, PhysRef::Net(id)) => DesignRef::PhysicalNet(id),
        };
        let mut hits = hits.into_iter().peekable();
        while let Some((slot, ref_id, t0, mut t1)) = hits.next() {
            while let Some(&(s, r, n0, n1)) = hits.peek()
                && (s, r) == (slot, ref_id)
                && n0 <= t1 + JOIN_EPS
            {
                t1 = t1.max(n1);
                hits.next();
            }
            out.spans_by_layer[slot].push(CrossSpan {
                layer: out.stack[slot].id,
                t0,
                t1,
                ref_id,
                design_ref: ref_id.map(design_ref),
            });
        }
        for spans in &mut out.spans_by_layer {
            spans.sort_by(|x, y| x.t0.total_cmp(&y.t0));
        }
        if let Some(drc) = drc {
            out.drc_spans = (drc.violations.iter())
                .filter_map(|v| clip_rect(a, b, v.bbox_um))
                .collect();
            out.drc_spans.sort_by(|x, y| x.0.total_cmp(&y.0));
        }
        out
    }
}

/// One slice in progress: the line in chip coordinates and the raw pieces.
struct Slicer<'a> {
    layout: &'a PhysicalLayout,
    a: Point,
    b: Point,
    /// `VIA_HALF_UM` as a length of `t`.
    via_t: f64,
    /// Position in the stack by `LayerId::index()`; `None` skips the layer.
    slot: Vec<Option<usize>>,
    max_depth: Option<usize>,
    hits: Vec<Hit>,
}

impl Slicer<'_> {
    /// Cell `idx` placed by `xform` (cell-local chip -> top chip).
    fn cell(&mut self, idx: usize, xform: Affine2d, depth: usize, comp: Option<u32>) {
        let layout = self.layout;
        let cell = &layout.cells[idx];
        let Some(inv) = invert(xform) else { return };
        // The part of the line within a via's reach of the placed cell, as a
        // box around it in the cell's frame; the line's ends keep their `t`.
        let placed = grow(xform.apply_aabb(cell.local_bbox), VIA_HALF_UM);
        let Some((t0, t1)) = clip_rect(self.a, self.b, placed) else {
            return;
        };
        let near = Aabb::from_point(self.at(t0)).union(Aabb::from_point(self.at(t1)));
        let view = inv.apply_aabb(grow(near, VIA_HALF_UM));
        let (la, lb) = (inv.apply(self.a), inv.apply(self.b));
        // A node is entered when its placed box, grown by a via's reach,
        // meets the line itself: a long diagonal skips what its box covers.
        let (a, b) = (self.a, self.b);
        let meets = |nb: Aabb| {
            nb.intersects(view)
                && clip_rect(a, b, grow(xform.apply_aabb(nb), VIA_HALF_UM)).is_some()
        };
        let index = &cell.shape_tree;
        if index.roots.is_empty() {
            for s in cell.shapes().filter(|s| s.bbox().intersects(view)) {
                self.shape(&s, la, lb, xform, comp);
            }
        }
        for &(layer, _, root) in &index.roots {
            if self.slot.get(layer.index()).copied().flatten().is_none() {
                continue;
            }
            index.tree.query_by(root, &meets, &mut |i| {
                let s = cell.shape(i as usize);
                if s.bbox().intersects(view) {
                    self.shape(&s, la, lb, xform, comp);
                }
            });
        }
        // At the depth limit the children are left out, not boxed.
        if self.max_depth.is_some_and(|m| depth >= m) {
            return;
        }
        if cell.ref_tree.is_empty() {
            for r in cell.decoded_refs(&layout.cells) {
                self.cell_ref(&r, xform, view, depth, comp);
            }
        } else {
            let mut hits = Vec::new();
            cell.ref_tree.query_by(0, &meets, &mut |i| hits.push(i));
            for i in hits {
                let r = cell.decode_ref(i as usize, &layout.cells);
                self.cell_ref(&r, xform, view, depth, comp);
            }
        }
    }

    /// The placements of `r` that `view` (parent frame) can reach.
    fn cell_ref(
        &mut self,
        r: &CellRef,
        xform: Affine2d,
        view: Aabb,
        depth: usize,
        comp: Option<u32>,
    ) {
        if !r.parent_bbox.intersects(view) {
            return;
        }
        let comp = r.comp_id.or(comp);
        let base = Affine2d::from_gds(r.origin, r.angle_deg, r.reflect_x, r.mag);
        if !r.is_array() {
            self.cell(r.cell_idx, base.then(xform), depth + 1, comp);
            return;
        }
        let b0 = base.apply_aabb(self.layout.cells[r.cell_idx].local_bbox);
        let Some((cols, rows)) = array_range(r, b0, view) else {
            return;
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
                self.cell(r.cell_idx, inst.then(xform), depth + 1, comp);
            }
        }
    }

    /// The pieces of `s`, the line running from `la` to `lb` in its cell's frame.
    fn shape(&mut self, s: &PhysShape, la: Point, lb: Point, xform: Affine2d, comp: Option<u32>) {
        let Some(slot) = self.slot.get(s.layer.index()).copied().flatten() else {
            return;
        };
        let owner = s.ref_id.or(comp.map(PhysRef::Component));
        if let PhysGeom::Repeated(r) = &s.geom {
            return self.repeated(slot, owner, r, la, lb, xform);
        }
        let (a, b, via_t, hits) = (self.a, self.b, self.via_t, &mut self.hits);
        piece(&s.geom, (a, b, via_t), la, lb, xform, &mut |t0, t1| {
            let (t0, t1) = (t0.max(0.0), t1.min(1.0));
            if t0 <= t1 {
                hits.push((slot, owner, t0, t1));
            }
        });
    }

    /// The pieces of repetition `r`: copies lying on one another once, and
    /// a run of copies along the line as one translated range. Other copies
    /// are found row by row, in the columns the line reaches within the row.
    /// Overlapping pieces join as they come, as they would once sorted.
    fn repeated(
        &mut self,
        slot: usize,
        owner: Option<PhysRef>,
        r: &RepeatedGeom,
        la: Point,
        lb: Point,
        xform: Affine2d,
    ) {
        let g = &r.geom;
        if matches!(g, PhysGeom::Label(_)) {
            return;
        }
        let mut grid = r.grid;
        for (step, n) in [
            (grid.col_step, &mut grid.cols),
            (grid.row_step, &mut grid.rows),
        ] {
            if step == ORIGIN {
                *n = 1;
            }
        }
        let d = Point::new(lb.x - la.x, lb.y - la.y);
        let along = |p: Point| p != ORIGIN && p.x * d.y == p.y * d.x;
        if along(grid.row_step) && !along(grid.col_step) {
            grid = ArrayGrid {
                cols: grid.rows,
                rows: grid.cols,
                col_step: grid.row_step,
                row_step: grid.col_step,
            };
        }
        // A via reaches `VIA_HALF_UM` of the top frame, at most this far here.
        let mut b0 = g.bbox();
        if matches!(g, PhysGeom::Via(_)) {
            let reach =
                invert(xform).map_or(0.0, |i| (i.a.abs() + i.b.abs()).max(i.c.abs() + i.d.abs()));
            b0 = grow(b0, VIA_HALF_UM * reach);
        }
        let line = Aabb::from_point(la).union(Aabb::from_point(lb));
        let Some((rows, cols)) = grid_range(&grid, b0, line) else {
            return;
        };
        let line_t = (self.a, self.b, self.via_t);
        let mut join = Join::default();
        let mut sink =
            |t0: f64, t1: f64| join.add(t0.max(0.0), t1.min(1.0), &mut self.hits, (slot, owner));
        let run = along(grid.col_step) && !matches!(g, PhysGeom::Via(_));
        let len2 = d.x * d.x + d.y * d.y;
        for row in rows {
            let base = grid.offset(0, row);
            let first = Aabb::new(
                b0.min_x + base.x,
                b0.min_y + base.y,
                b0.max_x + base.x,
                b0.max_y + base.y,
            );
            let last = grid.offset(grid.cols - 1, row);
            let last = Aabb::new(
                b0.min_x + last.x,
                b0.min_y + last.y,
                b0.max_x + last.x,
                b0.max_y + last.y,
            );
            // The part of the line within the row's reach.
            let Some((ta, tb)) = clip_rect(la, lb, first.union(last)) else {
                continue;
            };
            let at = |t: f64| Point::new(la.x + t * d.x, la.y + t * d.y);
            let reach = Aabb::from_point(at(ta)).union(Aabb::from_point(at(tb)));
            let Some(cols) = row_cols(&grid, b0, reach, row, cols.clone()) else {
                continue;
            };
            if run {
                // Each column moves the pieces by `dt` along the line.
                let (c0, n) = (*cols.start(), f64::from(cols.end() - cols.start()));
                let dt = (grid.col_step.x * d.x + grid.col_step.y * d.y) / len2;
                let o = grid.offset(c0, row);
                let (pa, pb) = (
                    Point::new(la.x - o.x, la.y - o.y),
                    Point::new(lb.x - o.x, lb.y - o.y),
                );
                let mut spans = Vec::new();
                piece_unclipped(g, pa, pb, &mut |t0, t1| spans.push((t0, t1)));
                for (t0, t1) in spans {
                    // Copies `k` whose piece meets `[0, 1]`.
                    let (lo, hi) = if dt > 0.0 {
                        ((-t1) / dt, (1.0 - t0) / dt)
                    } else {
                        ((1.0 - t0) / dt, (-t1) / dt)
                    };
                    let (lo, hi) = (lo.ceil().max(0.0), hi.floor().min(n));
                    if lo > hi {
                        continue;
                    }
                    if t1 - t0 + JOIN_EPS >= dt.abs() {
                        let ends = [t0 + lo * dt, t1 + lo * dt, t0 + hi * dt, t1 + hi * dt];
                        let min = ends.iter().copied().fold(f64::INFINITY, f64::min);
                        let max = ends.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                        sink(min, max);
                    } else {
                        let mut k = lo;
                        while k <= hi {
                            sink(t0 + k * dt, t1 + k * dt);
                            k += 1.0;
                        }
                    }
                }
                continue;
            }
            for c in cols {
                let o = grid.offset(c, row);
                let (pa, pb) = (
                    Point::new(la.x - o.x, la.y - o.y),
                    Point::new(lb.x - o.x, lb.y - o.y),
                );
                piece(g, line_t, pa, pb, xform.offset_by(o), &mut sink);
            }
        }
        join.flush(&mut self.hits, (slot, owner));
    }

    fn at(&self, t: f64) -> Point {
        Point::new(
            self.a.x + t * (self.b.x - self.a.x),
            self.a.y + t * (self.b.y - self.a.y),
        )
    }
}

/// Overlapping pieces of one owner on one layer, joined as they come.
#[derive(Default)]
struct Join(Option<(f64, f64)>);

impl Join {
    fn add(&mut self, t0: f64, t1: f64, hits: &mut Vec<Hit>, key: (usize, Option<PhysRef>)) {
        if t0 > t1 {
            return;
        }
        match &mut self.0 {
            Some((a, b)) if t0 <= *b + JOIN_EPS && t1 + JOIN_EPS >= *a => {
                (*a, *b) = (a.min(t0), b.max(t1));
            }
            pending => {
                if let Some((a, b)) = pending.replace((t0, t1)) {
                    hits.push((key.0, key.1, a, b));
                }
            }
        }
    }

    fn flush(self, hits: &mut Vec<Hit>, key: (usize, Option<PhysRef>)) {
        if let Some((a, b)) = self.0 {
            hits.push((key.0, key.1, a, b));
        }
    }
}

/// `(slot, owner, t0, t1)`.
type Hit = (usize, Option<PhysRef>, f64, f64);

/// The pieces of `g` placed by `xform`, the line running from `la` to `lb`
/// in its frame and from `line.0` to `line.1` in the top's, a via's half
/// side being `line.2` of it: given to `push` unclipped.
fn piece(
    g: &PhysGeom,
    line: (Point, Point, f64),
    la: Point,
    lb: Point,
    xform: Affine2d,
    push: &mut impl FnMut(f64, f64),
) {
    match g {
        PhysGeom::Rect(r) => {
            if let Some((t0, t1)) = clip_rect(la, lb, *r) {
                push(t0, t1);
            }
        }
        PhysGeom::Via(p) => {
            // Distance to the finite line in top-level micrometres.
            let (a, b, p) = (line.0, line.1, xform.apply(*p));
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            let t = ((p.x - a.x) * dx + (p.y - a.y) * dy) / (dx * dx + dy * dy);
            let tc = t.clamp(0.0, 1.0);
            let (nx, ny) = (a.x + tc * dx, a.y + tc * dy);
            if (p.x - nx).hypot(p.y - ny) <= VIA_HALF_UM {
                push(t - line.2, t + line.2);
            }
        }
        g => piece_unclipped(g, la, lb, push),
    }
}

/// The pieces of a rectangle or polygon on the whole line through `la` and
/// `lb`, not only between them.
fn piece_unclipped(g: &PhysGeom, la: Point, lb: Point, push: &mut impl FnMut(f64, f64)) {
    match g {
        PhysGeom::Rect(r) => {
            if let Some(t) = clip_line(la, lb, *r, f64::NEG_INFINITY, f64::INFINITY) {
                push(t.0, t.1);
            }
        }
        PhysGeom::Polygon(pts) => polygon_spans(la, lb, pts, push),
        _ => {}
    }
}

fn grow(b: Aabb, by: f64) -> Aabb {
    Aabb::new(b.min_x - by, b.min_y - by, b.max_x + by, b.max_y + by)
}

/// Liang-Barsky: the `t` range of `a + t (b - a)`, `t ∈ [0, 1]`, inside
/// `r`, its edges included.
fn clip_rect(a: Point, b: Point, r: Aabb) -> Option<(f64, f64)> {
    clip_line(a, b, r, 0.0, 1.0)
}

/// Liang-Barsky within `t ∈ [t0, t1]`.
fn clip_line(a: Point, b: Point, r: Aabb, mut t0: f64, mut t1: f64) -> Option<(f64, f64)> {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    for (p, q) in [
        (-dx, a.x - r.min_x),
        (dx, r.max_x - a.x),
        (-dy, a.y - r.min_y),
        (dy, r.max_y - a.y),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else if p < 0.0 {
            t0 = t0.max(q / p);
        } else {
            t1 = t1.min(q / p);
        }
    }
    (t0 <= t1).then_some((t0, t1))
}

/// The `t` ranges where the line through `a` and `b` meets polygon `pts`,
/// boundary included as for a rectangle, given unclipped to `push`. Edges
/// crossing the line count by a half-open rule, so a vertex on it counts
/// once; edges along it and vertices touching it add their own ranges.
fn polygon_spans(a: Point, b: Point, pts: &[Point], push: &mut impl FnMut(f64, f64)) {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let len2 = dx * dx + dy * dy;
    let tol = JOIN_EPS * len2.sqrt();
    // Signed side (0 on the line) and position along it of each vertex.
    let side = |p: Point| {
        let s = dx * (p.y - a.y) - dy * (p.x - a.x);
        if s.abs() <= tol { 0.0 } else { s }
    };
    let along = |p: Point| ((p.x - a.x) * dx + (p.y - a.y) * dy) / len2;
    let mut xs = Vec::new();
    for (i, &p) in pts.iter().enumerate() {
        let q = pts[(i + 1) % pts.len()];
        let (sp, sq) = (side(p), side(q));
        if (sp >= 0.0) != (sq >= 0.0) {
            let (up, uq) = (along(p), along(q));
            xs.push(up + (uq - up) * sp / (sp - sq));
        }
        if sp == 0.0 {
            // On the line: an edge along it, or a vertex touching it.
            let u = along(p);
            let v = if sq == 0.0 { along(q) } else { u };
            push(u.min(v), u.max(v));
        }
    }
    xs.sort_unstable_by(f64::total_cmp);
    for &[t0, t1] in xs.as_chunks::<2>().0 {
        push(t0, t1);
    }
}
