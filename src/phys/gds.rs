//! Binary GDSII loader: converts a `gds21` library into a lazy, hierarchical
//! `PhysicalLayout` in authentic chip coordinates (`+Y` up, μm).

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Result, anyhow, bail};
use gds21::{GdsElement, GdsLibrary, GdsPath, GdsPoint, GdsStrans, GdsStruct};
use smol_str::SmolStr;

use crate::phys::pdk::UsedLayers;
use crate::phys::{
    Affine2d, CellRef, PdkPreset, PdkStack, PhysCellDef, PhysComponentMeta, PhysGeom, PhysShape,
    PhysicalLayout, chip_aabb_to_world,
};
use crate::scene::{Aabb, Anchor, Point};

/// Width used for zero-width (or width-less) `PATH` elements so they stay visible.
const DEFAULT_PATH_WIDTH_UM: f64 = 0.1;

pub fn load_gds(path: &Path, top: Option<&str>, pdk: PdkPreset) -> Result<PhysicalLayout> {
    read_gds(path, top, pdk, true)
}

/// `load_gds` without the per-cell R-trees, for whole-layout export.
pub fn load_gds_unindexed(
    path: &Path,
    top: Option<&str>,
    pdk: PdkPreset,
) -> Result<PhysicalLayout> {
    read_gds(path, top, pdk, false)
}

fn read_gds(path: &Path, top: Option<&str>, pdk: PdkPreset, index: bool) -> Result<PhysicalLayout> {
    let mut lib = GdsLibrary::load(path)
        .map_err(|e| anyhow!("failed to read GDSII file {}: {e}", path.display()))?;
    let db_unit = lib.units.db_unit();
    let dbu = if db_unit > 0.0 { db_unit * 1e6 } else { 0.001 };

    let by_name: HashMap<SmolStr, usize> = lib
        .structs
        .iter()
        .enumerate()
        .map(|(i, s)| (SmolStr::new(&s.name), i))
        .collect();
    let mut children = Vec::with_capacity(lib.structs.len());
    for s in &lib.structs {
        let mut kids = Vec::new();
        for name in s.elems.iter().filter_map(ref_name) {
            let Some(&idx) = by_name.get(name) else {
                bail!("cell `{}` references undefined cell `{name}`", s.name);
            };
            kids.push(idx);
        }
        children.push(kids);
    }

    let top_idx = select_top(&lib, &by_name, &children, top, path)?;
    let order = post_order(&lib.structs, &children, top_idx)?;

    // Struct index -> cell index; cells are stored bottom-up so children precede parents.
    let mut cell_of = vec![usize::MAX; lib.structs.len()];
    for (cell_idx, &s) in order.iter().enumerate() {
        cell_of[s] = cell_idx;
    }

    let mut stack = PdkStack::from_preset(pdk);
    let mut used = UsedLayers::default();
    let mut cells: Vec<PhysCellDef> = Vec::with_capacity(order.len());
    for &s in &order {
        let st = &mut lib.structs[s];
        let elems = std::mem::take(&mut st.elems);
        let mut shapes = Vec::new();
        let mut refs = Vec::new();
        for elem in &elems {
            let (layer, datatype, geom) = match elem {
                GdsElement::GdsBoundary(b) => (b.layer, b.datatype, boundary_geom(&b.xy, dbu)),
                GdsElement::GdsBox(b) => {
                    (b.layer, b.boxtype, PhysGeom::Rect(points_bbox(&b.xy, dbu)))
                }
                GdsElement::GdsPath(p) => match path_geom(p, dbu) {
                    Some(geom) => (p.layer, p.datatype, geom),
                    None => continue,
                },
                GdsElement::GdsTextElem(t) => (
                    t.layer,
                    t.texttype,
                    PhysGeom::Label {
                        pos: um(&t.xy, dbu),
                        text: SmolStr::new(&t.string),
                        anchor: Anchor::Left,
                    },
                ),
                GdsElement::GdsStructRef(r) => {
                    let cell_idx = cell_of[by_name[r.name.as_str()]];
                    refs.push(cell_ref(
                        &cells[cell_idx],
                        cell_idx,
                        um(&r.xy, dbu),
                        strans(&r.strans),
                        (1, 1),
                        (Point::new(0.0, 0.0), Point::new(0.0, 0.0)),
                    ));
                    continue;
                }
                GdsElement::GdsArrayRef(a) => {
                    let cell_idx = cell_of[by_name[a.name.as_str()]];
                    let cols = u32::from(a.cols.unsigned_abs()).max(1);
                    let rows = u32::from(a.rows.unsigned_abs()).max(1);
                    let [p0, p1, p2] = a.xy.each_ref().map(|p| um(p, dbu));
                    let step = |p: Point, n: u32| {
                        Point::new((p.x - p0.x) / n as f64, (p.y - p0.y) / n as f64)
                    };
                    refs.push(cell_ref(
                        &cells[cell_idx],
                        cell_idx,
                        p0,
                        strans(&a.strans),
                        (cols, rows),
                        (step(p1, cols), step(p2, rows)),
                    ));
                    continue;
                }
                GdsElement::GdsNode(_) => continue,
            };
            let layer = stack.resolve_gds(layer, datatype);
            used.insert(layer);
            shapes.push(PhysShape {
                layer,
                ref_id: None,
                bbox: geom.bbox(),
                geom,
            });
        }
        cells.push(PhysCellDef::new_unindexed(st.name.as_str(), shapes, refs));
    }
    // The R-trees are built only once the gds21 library is freed.
    drop(lib);
    if index {
        for c in &mut cells {
            c.build_index();
        }
    }

    let top_cell = cells.len() - 1;
    let mut top_refs = std::mem::take(&mut cells[top_cell].refs);
    let mut components = Vec::with_capacity(top_refs.len());
    for (id, r) in top_refs.iter_mut().enumerate() {
        let id = id as u32;
        r.comp_id = Some(id);
        let macro_name = cells[r.cell_idx].name.clone();
        let reflect = if r.reflect_x { "MX " } else { "" };
        components.push(PhysComponentMeta {
            id,
            inst_name: SmolStr::new(format!("{macro_name}_{id}")),
            macro_name,
            bbox: chip_aabb_to_world(r.parent_bbox),
            origin_um: r.origin,
            orient: SmolStr::new(format!("{reflect}R{}", r.angle_deg)),
            has_lef_size: true,
        });
    }
    cells[top_cell].refs = top_refs;

    // Only layers this file draws, so the layer panel lists what is on screen.
    let layers = stack.used_layers(&used.to_set());
    Ok(PhysicalLayout {
        title: cells[top_cell].name.clone(),
        top_cell,
        bounds: chip_aabb_to_world(cells[top_cell].local_bbox),
        layers,
        cells,
        components,
        nets: Vec::new(),
    })
}

fn ref_name(elem: &GdsElement) -> Option<&str> {
    match elem {
        GdsElement::GdsStructRef(r) => Some(&r.name),
        GdsElement::GdsArrayRef(a) => Some(&a.name),
        _ => None,
    }
}

/// Explicit `top` by name, otherwise the unreferenced struct with the most elements
/// (first in file order on ties).
fn select_top(
    lib: &GdsLibrary,
    by_name: &HashMap<SmolStr, usize>,
    children: &[Vec<usize>],
    top: Option<&str>,
    path: &Path,
) -> Result<usize> {
    if lib.structs.is_empty() {
        bail!("GDSII file {} contains no cells", path.display());
    }
    if let Some(name) = top {
        return by_name.get(name).copied().ok_or_else(|| {
            let names: Vec<&str> = lib.structs.iter().map(|s| s.name.as_str()).collect();
            anyhow!(
                "top cell `{name}` not found in {}; available cells: {}",
                path.display(),
                names.join(", ")
            )
        });
    }
    let mut referenced = vec![false; lib.structs.len()];
    for &k in children.iter().flatten() {
        referenced[k] = true;
    }
    let mut best: Option<usize> = None;
    for (i, s) in lib.structs.iter().enumerate() {
        if !referenced[i] && best.is_none_or(|b| s.elems.len() > lib.structs[b].elems.len()) {
            best = Some(i);
        }
    }
    // Every struct is referenced only in a cyclic hierarchy, which `post_order` reports.
    Ok(best.unwrap_or(0))
}

/// DFS from `top`: returns reachable structs in post-order (children first, `top` last)
/// or one error naming the cells of the first reference cycle found.
fn post_order(structs: &[GdsStruct], children: &[Vec<usize>], top: usize) -> Result<Vec<usize>> {
    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        New,
        Open,
        Done,
    }
    let mut mark = vec![Mark::New; structs.len()];
    let mut order = Vec::new();
    // (struct, next child position); the stack is the current DFS path.
    let mut stack = vec![(top, 0usize)];
    mark[top] = Mark::Open;
    while let Some((s, next)) = stack.last_mut() {
        let s = *s;
        let Some(&child) = children[s].get(*next) else {
            mark[s] = Mark::Done;
            order.push(s);
            stack.pop();
            continue;
        };
        *next += 1;
        match mark[child] {
            Mark::New => {
                mark[child] = Mark::Open;
                stack.push((child, 0));
            }
            Mark::Open => {
                let start = stack.iter().position(|&(p, _)| p == child).unwrap_or(0);
                let mut cycle: Vec<&str> = stack[start..]
                    .iter()
                    .map(|&(p, _)| structs[p].name.as_str())
                    .collect();
                cycle.push(&structs[child].name);
                bail!("cyclic GDSII cell reference: {}", cycle.join(" -> "));
            }
            Mark::Done => {}
        }
    }
    Ok(order)
}

fn strans(strans: &Option<GdsStrans>) -> (f64, bool, f64) {
    match strans {
        Some(t) => (t.angle.unwrap_or(0.0), t.reflected, t.mag.unwrap_or(1.0)),
        None => (0.0, false, 1.0),
    }
}

/// Builds a lazy reference whose `parent_bbox` covers every array element: the child's
/// transformed bbox unioned at the four corner placements of the `cols x rows` grid.
fn cell_ref(
    child: &PhysCellDef,
    cell_idx: usize,
    origin: Point,
    (angle_deg, reflect_x, mag): (f64, bool, f64),
    (cols, rows): (u32, u32),
    (col_step, row_step): (Point, Point),
) -> CellRef {
    let base = Affine2d::from_gds(origin, angle_deg, reflect_x, mag).apply_aabb(child.local_bbox);
    let (cn, rn) = ((cols - 1) as f64, (rows - 1) as f64);
    let mut parent_bbox = base;
    for (dx, dy) in [
        (cn * col_step.x, cn * col_step.y),
        (rn * row_step.x, rn * row_step.y),
        (
            cn * col_step.x + rn * row_step.x,
            cn * col_step.y + rn * row_step.y,
        ),
    ] {
        parent_bbox = parent_bbox.union(Aabb::new(
            base.min_x + dx,
            base.min_y + dy,
            base.max_x + dx,
            base.max_y + dy,
        ));
    }
    CellRef {
        cell_idx,
        inst_name: None,
        comp_id: None,
        origin,
        angle_deg,
        reflect_x,
        mag,
        cols,
        rows,
        col_step,
        row_step,
        parent_bbox,
    }
}

fn um(p: &GdsPoint, dbu: f64) -> Point {
    Point::new(p.x as f64 * dbu, p.y as f64 * dbu)
}

fn points_bbox(pts: &[GdsPoint], dbu: f64) -> Aabb {
    let first = Aabb::from_point(um(&pts[0], dbu));
    pts.iter()
        .fold(first, |acc, p| acc.union(Aabb::from_point(um(p, dbu))))
}

/// Axis-aligned 4-corner boundaries become `Rect`, everything else a `Polygon`.
fn boundary_geom(xy: &[GdsPoint], dbu: f64) -> PhysGeom {
    let pts = match xy {
        [first, .., last] if first == last => &xy[..xy.len() - 1],
        _ => xy,
    };
    let axis_rect = pts.len() == 4
        && (0..4).all(|i| {
            let (a, b) = (&pts[i], &pts[(i + 1) % 4]);
            (a.x == b.x) != (a.y == b.y)
        });
    if axis_rect {
        PhysGeom::Rect(points_bbox(pts, dbu))
    } else {
        PhysGeom::Polygon(pts.iter().map(|p| um(p, dbu)).collect())
    }
}

/// Converts a `PATH` centerline into a closed ribbon polygon of the path's physical width,
/// with mitered joins (square outer corners on Manhattan bends) and `PATHTYPE` end extensions.
fn path_geom(p: &GdsPath, dbu: f64) -> Option<PhysGeom> {
    let width = match p.width {
        Some(w) if w != 0 => f64::from(w).abs() * dbu,
        _ => DEFAULT_PATH_WIDTH_UM,
    };
    let hw = width / 2.0;
    let (begin_ext, end_ext) = match p.path_type {
        Some(1 | 2) => (hw, hw),
        Some(4) => (
            f64::from(p.begin_extn.unwrap_or(0)) * dbu,
            f64::from(p.end_extn.unwrap_or(0)) * dbu,
        ),
        _ => (0.0, 0.0),
    };
    // Centerline with repeated points dropped.
    let mut c: Vec<Point> = Vec::with_capacity(p.xy.len());
    for (i, q) in p.xy.iter().enumerate() {
        if i == 0 || p.xy[i - 1] != *q {
            c.push(um(q, dbu));
        }
    }
    let n = c.len();
    if n < 2 {
        return None;
    }
    // Unit direction of segment `k` (from `c[k]` to `c[k + 1]`).
    let dir = |c: &[Point], k: usize| {
        let (dx, dy) = (c[k + 1].x - c[k].x, c[k + 1].y - c[k].y);
        let len = dx.hypot(dy);
        Point::new(dx / len, dy / len)
    };
    let (d0, dn) = (dir(&c, 0), dir(&c, n - 2));
    c[0] = Point::new(c[0].x - d0.x * begin_ext, c[0].y - d0.y * begin_ext);
    c[n - 1] = Point::new(c[n - 1].x + dn.x * end_ext, c[n - 1].y + dn.y * end_ext);

    // Left side forward, then right side backward, closing the ribbon.
    let mut ring = vec![Point::new(0.0, 0.0); 2 * n];
    for i in 0..n {
        let (d_in, d_out) = (dir(&c, i.saturating_sub(1)), dir(&c, i.min(n - 2)));
        // Left-hand normals of the incoming / outgoing segments.
        let (n_in, n_out) = (Point::new(-d_in.y, d_in.x), Point::new(-d_out.y, d_out.x));
        let cos = n_in.x * n_out.x + n_in.y * n_out.y;
        // Miter offset v satisfies v·n_in = v·n_out = hw; a full reversal has no miter point.
        let v = if 1.0 + cos > 1e-9 {
            let k = hw / (1.0 + cos);
            Point::new((n_in.x + n_out.x) * k, (n_in.y + n_out.y) * k)
        } else {
            Point::new(n_in.x * hw, n_in.y * hw)
        };
        ring[i] = Point::new(c[i].x + v.x, c[i].y + v.y);
        ring[2 * n - 1 - i] = Point::new(c[i].x - v.x, c[i].y - v.y);
    }
    Some(PhysGeom::Polygon(ring))
}
