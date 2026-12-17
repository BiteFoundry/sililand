//! Binary GDSII loader: streams the file's records into a lazy, hierarchical
//! `PhysicalLayout` in authentic chip coordinates (`+Y` up, μm).

use std::collections::HashMap;
use std::hash::BuildHasher;
use std::io::{ErrorKind, Read};
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use foldhash::fast::RandomState;
use hashbrown::HashTable;
use smol_str::SmolStr;

use crate::pdk::UsedLayers;
use crate::{
    ArrayGrid, CellRef, CompIds, NO_BOX, NO_REF, PackedRect, PdkPreset, PdkStack, PhysCellDef,
    PhysGeom, PhysShape, PhysicalLayout, chip_aabb_to_world,
};
use sililand_core::io::{finish_gz, is_gz, open_buf_tracked};
use sililand_scene::{Aabb, Anchor, LayerId, Point};

/// Width used for zero-width (or width-less) `PATH` elements so they stay visible.
const DEFAULT_PATH_WIDTH_UM: f64 = 0.1;
/// Longest miter at a `PATH` bend, in half-widths; sharper bends are bevelled.
const MITER_LIMIT: f64 = 2.0;

// Record types used by the reader; every other record is skipped.
const UNITS: u8 = 0x03;
const ENDLIB: u8 = 0x04;
const BGNSTR: u8 = 0x05;
const STRNAME: u8 = 0x06;
const ENDSTR: u8 = 0x07;
const BOUNDARY: u8 = 0x08;
const PATH: u8 = 0x09;
const SREF: u8 = 0x0A;
const AREF: u8 = 0x0B;
const TEXT: u8 = 0x0C;
const LAYER: u8 = 0x0D;
const DATATYPE: u8 = 0x0E;
const WIDTH: u8 = 0x0F;
const XY: u8 = 0x10;
const ENDEL: u8 = 0x11;
const SNAME: u8 = 0x12;
const COLROW: u8 = 0x13;
const NODE: u8 = 0x15;
const TEXTTYPE: u8 = 0x16;
const STRING: u8 = 0x19;
const STRANS: u8 = 0x1A;
const MAG: u8 = 0x1B;
const ANGLE: u8 = 0x1C;
const PATHTYPE: u8 = 0x21;
const BOX: u8 = 0x2D;
const BOXTYPE: u8 = 0x2E;
const BGNEXTN: u8 = 0x30;
const ENDEXTN: u8 = 0x31;

pub fn load_gds(path: &Path, top: Option<&str>, pdk: PdkPreset) -> Result<PhysicalLayout> {
    read_gds(path, top, PdkStack::from_preset(pdk), true)
}

/// `load_gds` without the per-cell indexes, for whole-layout export.
pub fn load_gds_unindexed(
    path: &Path,
    top: Option<&str>,
    pdk: PdkPreset,
) -> Result<PhysicalLayout> {
    read_gds(path, top, PdkStack::from_preset(pdk), false)
}

/// `load_gds` on a copy of `stack`, such as a `--layer-map`, so the file's
/// unknown layers stay out of `stack`.
pub fn load_gds_with_stack(
    path: &Path,
    top: Option<&str>,
    stack: &PdkStack,
) -> Result<PhysicalLayout> {
    read_gds(path, top, stack.clone(), true)
}

/// `load_gds_unindexed` on a copy of `stack`.
pub fn load_gds_unindexed_with_stack(
    path: &Path,
    top: Option<&str>,
    stack: &PdkStack,
) -> Result<PhysicalLayout> {
    read_gds(path, top, stack.clone(), false)
}

/// A structure as read, and how many elements it holds for picking the top
/// cell. Until the layout resolves them, the `cell_idx` of each of its
/// references is the position of its child's name in the file's [`RefNames`].
pub(crate) struct RawCell {
    pub(crate) cell: PhysCellDef,
    pub(crate) elems: usize,
}

impl RawCell {
    /// An empty structure at `um_per_dbu` μm per database unit.
    pub(crate) fn new(um_per_dbu: f64) -> Self {
        Self {
            cell: PhysCellDef::empty("", um_per_dbu),
            elems: 0,
        }
    }

    /// Adds an axis-aligned rectangle in database units on `layer`.
    pub(crate) fn push_rect(
        &mut self,
        (min_x, min_y, max_x, max_y): (i32, i32, i32, i32),
        layer: LayerId,
    ) {
        let rect = PackedRect {
            min_x,
            min_y,
            max_x,
            max_y,
            layer: layer.0,
        };
        self.cell.push_rect(rect, NO_REF);
    }
}

/// The cell names references point at, each stored once.
#[derive(Default)]
pub(crate) struct RefNames {
    pub(crate) names: Vec<SmolStr>,
    /// Positions in `names` by the hash of the name.
    ids: HashTable<u32>,
    hasher: RandomState,
}

impl RefNames {
    /// The position of `name`, added at its first use.
    pub(crate) fn intern(&mut self, name: &str) -> Result<u32> {
        let hash = self.hasher.hash_one(name);
        let names = &self.names;
        if let Some(&id) = self.ids.find(hash, |&id| names[id as usize] == name) {
            return Ok(id);
        }
        let id = self.next_id()?;
        self.names.push(SmolStr::new(name));
        let (names, hasher) = (&self.names, &self.hasher);
        self.ids
            .insert_unique(hash, id, |&id| hasher.hash_one(names[id as usize].as_str()));
        Ok(id)
    }

    /// A position for a name the file gives later, set in `names` then.
    pub(crate) fn later(&mut self) -> Result<u32> {
        let id = self.next_id()?;
        self.names.push(SmolStr::default());
        Ok(id)
    }

    fn next_id(&self) -> Result<u32> {
        u32::try_from(self.names.len())
            .map_err(|_| anyhow!("references name more than 2^32 different cells"))
    }
}

/// The records of the element being read, cleared at its `ENDEL`.
#[derive(Default)]
struct Elem {
    /// Record type that opened it (`BOUNDARY`, `PATH`, ...).
    kind: u8,
    layer: i16,
    datatype: i16,
    width: Option<i32>,
    path_type: i16,
    ext: (i32, i32),
    xy: Vec<(i32, i32)>,
    /// The `SNAME` of a reference, as its position in [`RefNames`].
    name_id: Option<u32>,
    text: SmolStr,
    colrow: (i16, i16),
    reflect: bool,
    mag: Option<f64>,
    angle: Option<f64>,
}

impl Elem {
    /// Starts an element of record type `kind`, keeping only the room of `xy`.
    fn start(&mut self, kind: u8) {
        let mut xy = std::mem::take(&mut self.xy);
        xy.clear();
        *self = Elem {
            kind,
            xy,
            ..Elem::default()
        };
    }
}

fn read_gds(
    path: &Path,
    top: Option<&str>,
    mut stack: PdkStack,
    index: bool,
) -> Result<PhysicalLayout> {
    let raw = open_buf_tracked(path)
        .map_err(anyhow::Error::from)
        .and_then(|mut r| {
            let cells = parse_gds(&mut r, &mut stack)?;
            finish_gz(&mut r, is_gz(path))?;
            Ok(cells)
        })
        .map_err(|e| anyhow!("failed to read GDSII file {}: {e:#}", path.display()))?;
    build_physical_layout(raw, path, top, stack, index, "GDSII")
}

/// Assembles raw hierarchical cells (GDSII or OASIS) and the names their
/// references use bottom-up into a [`PhysicalLayout`], building per-cell
/// spatial indexes once when `index` is true. Each top-level reference is
/// component `i` of its position, made when asked for.
pub(crate) fn build_physical_layout(
    (mut raw, ref_names): (Vec<RawCell>, Vec<SmolStr>),
    path: &Path,
    top: Option<&str>,
    stack: PdkStack,
    index: bool,
    format: &str,
) -> Result<PhysicalLayout> {
    let by_name: HashMap<SmolStr, usize> = raw
        .iter()
        .enumerate()
        .map(|(i, c)| (c.cell.name.clone(), i))
        .collect();
    // The struct each reference name stands for, `None` for an undefined one.
    let target: Vec<Option<usize>> = ref_names.iter().map(|n| by_name.get(n).copied()).collect();
    let children = child_lists(&raw, &target);
    let top_idx = select_top(&raw, &by_name, &children, top, path, format)?;
    let order = post_order(&raw, &children, top_idx, format)?;
    drop(children);

    // Struct index -> cell index; cells are stored bottom-up so children precede parents.
    let mut cell_of = vec![u32::MAX; raw.len()];
    let mut used = UsedLayers::default();
    let mut cells: Vec<PhysCellDef> = Vec::with_capacity(order.len());
    for &s in &order {
        let mut cell = std::mem::replace(&mut raw[s], RawCell::new(0.0)).cell;
        // Name numbers become cell indexes in place.
        for r in cell.packed_refs.iter_mut() {
            let Some(child) = target[r.cell_idx as usize] else {
                let missing = &ref_names[r.cell_idx as usize];
                bail!("cell `{}` references undefined cell `{missing}`", cell.name);
            };
            r.cell_idx = cell_of[child];
        }
        cell.settle(|c| (cells[c].has_geometry == Some(true)).then_some(cells[c].local_bbox));
        for layer in cell.layers() {
            used.insert(layer);
        }
        cell_of[s] = u32::try_from(cells.len())
            .map_err(|_| anyhow!("{format} file {} has more than 2^32 cells", path.display()))?;
        cells.push(cell);
    }
    // The indexes are built only once the unreachable cells are freed.
    drop(raw);
    if index {
        crate::build_indexes(&mut cells, sililand_core::worker_budget());
    }

    let top_cell = cells.len() - 1;
    let top = &mut cells[top_cell];
    if let Some(last) = top.ref_count().checked_sub(1) {
        u32::try_from(last)
            .map_err(|_| anyhow!("top cell `{}` places more than 2^32 components", top.name))?;
        top.comp_ids = CompIds::Identity;
    }

    // Only layers the shown cells draw, so the layer panel lists what is on screen.
    let layers = stack.used_layers(&used.to_set());
    let mut layout = PhysicalLayout {
        title: cells[top_cell].name.clone(),
        top_cell,
        bounds: chip_aabb_to_world(cells[top_cell].local_bbox),
        layers,
        cells,
        components: Vec::new(),
        synthetic_components: true,
        nets: Vec::new(),
        divider_char: '/',
        bus_bit_chars: ('[', ']'),
        die_map: None,
    };
    if index {
        layout.build_die_map();
    }
    Ok(layout)
}

/// The structs each struct references, through `target` of each reference's
/// name, each once in first-seen order. Known children only: a missing name
/// matters once it is reachable from the top.
fn child_lists(raw: &[RawCell], target: &[Option<usize>]) -> Vec<Vec<usize>> {
    // The parent that last listed each struct.
    let mut seen = vec![usize::MAX; raw.len()];
    (raw.iter().enumerate())
        .map(|(i, c)| {
            let mut kids = Vec::new();
            for r in c.cell.packed_refs.iter() {
                if let Some(k) = target[r.cell_idx as usize]
                    && seen[k] != i
                {
                    seen[k] = i;
                    kids.push(k);
                }
            }
            kids
        })
        .collect()
}

/// Reads records up to `ENDLIB`, turning each element into a shape or a
/// named reference as soon as its `ENDEL` arrives; also returns the names
/// the references use.
fn parse_gds(mut r: impl Read, stack: &mut PdkStack) -> Result<(Vec<RawCell>, Vec<SmolStr>)> {
    let mut cells = Vec::new();
    let mut cell: Option<RawCell> = None;
    let mut el = Elem::default();
    let mut dbu = None;
    let mut p = Vec::new();
    // `SNAME`s read so far, so each reference to a cell keeps one number.
    let mut names = RefNames::default();
    loop {
        let mut head = [0u8; 4];
        r.read_exact(&mut head).map_err(truncated)?;
        let len = usize::from(u16::from_be_bytes([head[0], head[1]]));
        let rt = head[2];
        if len < 4 || len % 2 != 0 {
            bail!("record 0x{rt:02X} has invalid length {len}");
        }
        p.resize(len - 4, 0);
        r.read_exact(&mut p).map_err(truncated)?;
        let int2 = |at| field::<2>(&p, at, rt).map(i16::from_be_bytes);
        let int4 = |at| field::<4>(&p, at, rt).map(i32::from_be_bytes);
        let real = |at| field::<8>(&p, at, rt).map(real8);
        match rt {
            UNITS => {
                // The second value: meters per database unit.
                let m = real(8)?;
                if m <= 0.0 {
                    bail!("UNITS gives {m} meters per database unit");
                }
                dbu = Some(m * 1e6);
            }
            ENDLIB => {
                if let Some(c) = cell {
                    bail!("cell `{}` has no ENDSTR", c.cell.name);
                }
                return Ok((cells, names.names));
            }
            BGNSTR => {
                if let Some(c) = &cell {
                    bail!("cell `{}` has no ENDSTR", c.cell.name);
                }
                let dbu = dbu.context("no UNITS record before the first cell")?;
                cell = Some(RawCell::new(dbu));
            }
            STRNAME => cell.as_mut().context("STRNAME outside a cell")?.cell.name = string(&p),
            ENDSTR => cells.push(cell.take().context("ENDSTR outside a cell")?),
            BOUNDARY | PATH | SREF | AREF | TEXT | NODE | BOX => {
                cell.as_mut().context("element outside a cell")?.elems += 1;
                el.start(rt);
            }
            LAYER => el.layer = int2(0)?,
            DATATYPE | TEXTTYPE | BOXTYPE => el.datatype = int2(0)?,
            WIDTH => el.width = Some(int4(0)?),
            XY => {
                if p.len() % 8 != 0 {
                    bail!("XY record of {} bytes is not a list of points", p.len());
                }
                el.xy.extend(
                    p.as_chunks::<8>()
                        .0
                        .iter()
                        .map(|&[a, b, c, d, e, f, g, h]| {
                            (
                                i32::from_be_bytes([a, b, c, d]),
                                i32::from_be_bytes([e, f, g, h]),
                            )
                        }),
                );
            }
            ENDEL => {
                let c = cell.as_mut().context("ENDEL outside a cell")?;
                let dbu = dbu.context("no UNITS record before the first cell")?;
                finish(&mut el, c, dbu, stack, &mut names)?;
                el.start(0);
            }
            SNAME => {
                el.name_id = Some(names.intern(&String::from_utf8_lossy(&p[..unpadded(&p)]))?);
            }
            COLROW => el.colrow = (int2(0)?, int2(2)?),
            STRING => el.text = string(&p),
            STRANS => el.reflect = field::<2>(&p, 0, rt)?[0] & 0x80 != 0,
            MAG => el.mag = Some(real(0)?),
            ANGLE => el.angle = Some(real(0)?),
            PATHTYPE => el.path_type = int2(0)?,
            BGNEXTN => el.ext.0 = int4(0)?,
            ENDEXTN => el.ext.1 = int4(0)?,
            _ => {}
        }
    }
}

fn truncated(e: std::io::Error) -> anyhow::Error {
    if e.kind() == ErrorKind::UnexpectedEof {
        anyhow!("the file ends before ENDLIB")
    } else {
        e.into()
    }
}

/// `N` bytes of record `rt` from offset `at`.
fn field<const N: usize>(p: &[u8], at: usize, rt: u8) -> Result<[u8; N]> {
    p.get(at..at + N)
        .and_then(|b| b.try_into().ok())
        .with_context(|| format!("record 0x{rt:02X} is too short"))
}

/// IBM excess-64 8-byte real: sign bit, base-16 exponent, 56-bit fraction.
fn real8(b: [u8; 8]) -> f64 {
    let bits = u64::from_be_bytes(b);
    let sign = if bits >> 63 == 1 { -1.0 } else { 1.0 };
    let exp = ((bits >> 56) & 0x7f) as i32 - 64;
    let frac = (bits & 0x00ff_ffff_ffff_ffff) as f64 / (1u64 << 56) as f64;
    sign * frac * 16f64.powi(exp)
}

/// A string record without its NUL padding.
fn string(p: &[u8]) -> SmolStr {
    SmolStr::new(String::from_utf8_lossy(&p[..unpadded(p)]))
}

/// Length of `p` without its NUL padding.
fn unpadded(p: &[u8]) -> usize {
    p.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1)
}

/// Files element `el` in `cell`: references by name, everything drawn as a
/// shape, a rectangle or a straight Manhattan `PATH` of even width straight
/// in database units.
fn finish(
    el: &mut Elem,
    cell: &mut RawCell,
    dbu: f64,
    stack: &mut PdkStack,
    names: &mut RefNames,
) -> Result<()> {
    let geom = match el.kind {
        BOUNDARY | BOX if !el.xy.is_empty() => {
            if let Some(rect) = boundary_rect(&el.xy) {
                cell.push_rect(rect, stack.resolve_gds(el.layer, el.datatype));
                return Ok(());
            }
            boundary_geom(&el.xy, dbu)
        }
        PATH => {
            if let Some(rect) = path_rect(el) {
                cell.push_rect(rect, stack.resolve_gds(el.layer, el.datatype));
                return Ok(());
            }
            match path_geom(el, dbu) {
                Some(geom) => geom,
                None => return Ok(()),
            }
        }
        TEXT => {
            let Some(&p) = el.xy.first() else {
                bail!("cell `{}` has a TEXT without a position", cell.cell.name);
            };
            PhysGeom::label(um(p, dbu), std::mem::take(&mut el.text), Anchor::Left)
        }
        SREF | AREF => {
            let name = &cell.cell.name;
            let r = raw_ref(el, dbu, names).with_context(|| format!("in cell `{name}`"))?;
            return cell.cell.add_ref(r, false);
        }
        // NODE, and boundaries without points.
        _ => return Ok(()),
    };
    let layer = stack.resolve_gds(el.layer, el.datatype);
    cell.cell.add_shape(PhysShape {
        layer,
        ref_id: None,
        geom,
    })
}

/// A reference to the cell its `SNAME` names, by the name's number, its box
/// left for its child to give.
fn raw_ref(el: &mut Elem, dbu: f64, names: &mut RefNames) -> Result<CellRef> {
    // A reference without an `SNAME` names the empty cell name.
    let name_id = match el.name_id {
        Some(id) => id,
        None => names.intern("")?,
    };
    let name = &names.names[name_id as usize];
    let array = el.kind == AREF;
    let need = if array { 3 } else { 1 };
    if el.xy.len() < need {
        bail!(
            "the reference to `{name}` has {} of its {need} XY points",
            el.xy.len()
        );
    }
    // An 8-byte real is always finite; a scale must also be positive.
    let mag = el.mag.unwrap_or(1.0);
    if mag <= 0.0 {
        bail!("the reference to `{name}` has MAG {mag}");
    }
    let p0 = um(el.xy[0], dbu);
    let grid = array.then(|| {
        let cols = u32::from(el.colrow.0.unsigned_abs()).max(1);
        let rows = u32::from(el.colrow.1.unsigned_abs()).max(1);
        // The second and third points end the whole column and row vectors.
        let step = |p: (i32, i32), n: u32| {
            let p = um(p, dbu);
            Point::new((p.x - p0.x) / f64::from(n), (p.y - p0.y) / f64::from(n))
        };
        Box::new(ArrayGrid {
            cols,
            rows,
            col_step: step(el.xy[1], cols),
            row_step: step(el.xy[2], rows),
        })
    });
    Ok(CellRef {
        cell_idx: name_id as usize,
        comp_id: None,
        origin: p0,
        angle_deg: el.angle.unwrap_or(0.0),
        reflect_x: el.reflect,
        mag,
        array: grid,
        parent_bbox: NO_BOX,
    })
}

/// Explicit `top` by name, otherwise the unreferenced struct with the most elements
/// (first in file order on ties).
fn select_top(
    cells: &[RawCell],
    by_name: &HashMap<SmolStr, usize>,
    children: &[Vec<usize>],
    top: Option<&str>,
    path: &Path,
    format: &str,
) -> Result<usize> {
    if cells.is_empty() {
        bail!("{format} file {} contains no cells", path.display());
    }
    if let Some(name) = top {
        return by_name.get(name).copied().ok_or_else(|| {
            let names: Vec<&str> = cells.iter().map(|s| s.cell.name.as_str()).collect();
            anyhow!(
                "top cell `{name}` not found in {}; available cells: {}",
                path.display(),
                names.join(", ")
            )
        });
    }
    let mut referenced = vec![false; cells.len()];
    for &k in children.iter().flatten() {
        referenced[k] = true;
    }
    let mut best: Option<usize> = None;
    for (i, s) in cells.iter().enumerate() {
        if !referenced[i] && best.is_none_or(|b| s.elems > cells[b].elems) {
            best = Some(i);
        }
    }
    // Every struct is referenced only in a cyclic hierarchy, which `post_order` reports.
    Ok(best.unwrap_or(0))
}

/// DFS from `top`: returns reachable structs in post-order (children first, `top` last)
/// or one error naming the cells of the first reference cycle found.
fn post_order(
    cells: &[RawCell],
    children: &[Vec<usize>],
    top: usize,
    format: &str,
) -> Result<Vec<usize>> {
    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        New,
        Open,
        Done,
    }
    let mut mark = vec![Mark::New; cells.len()];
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
                    .map(|&(p, _)| cells[p].cell.name.as_str())
                    .collect();
                cycle.push(&cells[child].cell.name);
                bail!("cyclic {format} cell reference: {}", cycle.join(" -> "));
            }
            Mark::Done => {}
        }
    }
    Ok(order)
}

fn um((x, y): (i32, i32), dbu: f64) -> Point {
    Point::new(f64::from(x) * dbu, f64::from(y) * dbu)
}

fn points_bbox(pts: &[(i32, i32)], dbu: f64) -> Aabb {
    let first = Aabb::from_point(um(pts[0], dbu));
    pts.iter()
        .fold(first, |acc, &p| acc.union(Aabb::from_point(um(p, dbu))))
}

/// Axis-aligned 4-corner boundaries and boxes become `Rect`, everything else a `Polygon`.
fn boundary_geom(xy: &[(i32, i32)], dbu: f64) -> PhysGeom {
    let pts = match xy {
        [first, .., last] if first == last => &xy[..xy.len() - 1],
        _ => xy,
    };
    let axis_rect = pts.len() == 4
        && (0..4).all(|i| {
            let (a, b) = (pts[i], pts[(i + 1) % 4]);
            (a.0 == b.0) != (a.1 == b.1)
        });
    if axis_rect {
        PhysGeom::Rect(points_bbox(pts, dbu))
    } else {
        PhysGeom::polygon(pts.iter().map(|&p| um(p, dbu)).collect())
    }
}

/// A boundary of four axis-aligned corners, also closed by repeating its
/// first, as `(min_x, min_y, max_x, max_y)`.
fn boundary_rect(xy: &[(i32, i32)]) -> Option<(i32, i32, i32, i32)> {
    let pts = match xy {
        [first, .., last] if first == last => &xy[..xy.len() - 1],
        _ => xy,
    };
    let axis_rect = pts.len() == 4
        && (0..4).all(|i| {
            let (a, b) = (pts[i], pts[(i + 1) % 4]);
            (a.0 == b.0) != (a.1 == b.1)
        });
    axis_rect.then(|| {
        let (xs, ys) = (pts.iter().map(|p| p.0), pts.iter().map(|p| p.1));
        (
            xs.clone().min().unwrap_or(0),
            ys.clone().min().unwrap_or(0),
            xs.max().unwrap_or(0),
            ys.max().unwrap_or(0),
        )
    })
}

/// The rectangle a two-point horizontal or vertical `PATH` of even `WIDTH`
/// covers in database units.
fn path_rect(p: &Elem) -> Option<(i32, i32, i32, i32)> {
    let [a, b] = p.xy[..] else {
        return None;
    };
    let w = i64::from(p.width?.unsigned_abs());
    if w % 2 != 0 {
        return None;
    }
    let hw = w / 2;
    let ext = match p.path_type {
        1 | 2 => (hw, hw),
        4 => (i64::from(p.ext.0), i64::from(p.ext.1)),
        _ => (0, 0),
    };
    let at = |(x, y): (i32, i32)| (i64::from(x), i64::from(y));
    manhattan_rect(at(a), at(b), hw, ext)
}

/// The rectangle a horizontal or vertical segment `a` -> `b` of half-width
/// `hw` covers once its ends move out by `begin` and `end`, all in database
/// units, as `ribbon_polygon` draws it; `None` for a slanted or empty one,
/// one whose ends overrun each other, or one with a side outside `i32`.
pub(crate) fn manhattan_rect(
    a: (i64, i64),
    b: (i64, i64),
    hw: i64,
    (begin, end): (i64, i64),
) -> Option<(i32, i32, i32, i32)> {
    if hw <= 0 || a == b || (a.0 != b.0 && a.1 != b.1) {
        return None;
    }
    let wide = |(x, y): (i64, i64)| (i128::from(x), i128::from(y));
    let (a, b, hw) = (wide(a), wide(b), i128::from(hw));
    let (begin, end) = (i128::from(begin), i128::from(end));
    let (dx, dy) = ((b.0 - a.0).signum(), (b.1 - a.1).signum());
    let len = (b.0 - a.0).abs() + (b.1 - a.1).abs();
    if len + begin + end < 0 {
        return None;
    }
    let (x0, y0) = (a.0 - dx * begin, a.1 - dy * begin);
    let (x1, y1) = (b.0 + dx * end, b.1 + dy * end);
    // Half a width across the segment: along y for a horizontal one.
    let (nx, ny) = (dy.abs() * hw, dx.abs() * hw);
    let side = |v: i128| i32::try_from(v).ok();
    Some((
        side(x0.min(x1) - nx)?,
        side(y0.min(y1) - ny)?,
        side(x0.max(x1) + nx)?,
        side(y0.max(y1) + ny)?,
    ))
}

/// Converts a `PATH` centerline into a closed ribbon polygon of the path's physical width,
/// with mitered joins (square outer corners on Manhattan bends), bevels where a miter would
/// pass `MITER_LIMIT`, and `PATHTYPE` end extensions.
fn path_geom(p: &Elem, dbu: f64) -> Option<PhysGeom> {
    let width = match p.width {
        Some(w) if w != 0 => f64::from(w).abs() * dbu,
        _ => DEFAULT_PATH_WIDTH_UM,
    };
    let hw = width / 2.0;
    let (begin_ext, end_ext) = match p.path_type {
        1 | 2 => (hw, hw),
        4 => (f64::from(p.ext.0) * dbu, f64::from(p.ext.1) * dbu),
        _ => (0.0, 0.0),
    };
    match p.xy[..] {
        [a, b] => ribbon_polygon(&[um(a, dbu), um(b, dbu)], hw, begin_ext, end_ext),
        _ => {
            let pts: Vec<Point> = p.xy.iter().map(|&q| um(q, dbu)).collect();
            ribbon_polygon(&pts, hw, begin_ext, end_ext)
        }
    }
}

/// Converts a μm centerline with half-width and start/end extensions into a
/// closed mitered/bevelled ribbon polygon (shared by GDSII and OASIS `PATH`).
pub(crate) fn ribbon_polygon(
    pts: &[Point],
    hw_um: f64,
    begin_ext_um: f64,
    end_ext_um: f64,
) -> Option<PhysGeom> {
    let given = hw_um > 0.0 && hw_um.is_finite();
    let hw = if given {
        hw_um
    } else {
        DEFAULT_PATH_WIDTH_UM / 2.0
    };
    if let Some((a, b)) = segment(pts) {
        let ring = ribbon_segment((a, b), hw, (begin_ext_um, end_ext_um));
        // A horizontal or vertical segment of its own width is its bounding box,
        // unless a negative extension turns it around: that one keeps its ring.
        let along = (ring[1].x - ring[0].x) * (b.x - a.x) + (ring[1].y - ring[0].y) * (b.y - a.y);
        if given && (a.x == b.x || a.y == b.y) && along.is_finite() && along >= 0.0 {
            let first = Aabb::from_point(ring[0]);
            return Some(PhysGeom::Rect(
                ring.iter()
                    .fold(first, |r, &p| r.union(Aabb::from_point(p))),
            ));
        }
        return Some(PhysGeom::polygon(ring.to_vec()));
    }
    // Centerline with consecutive repeated points dropped.
    let mut c: Vec<Point> = Vec::with_capacity(pts.len());
    for &q in pts {
        if c.last().is_none_or(|prev| prev.x != q.x || prev.y != q.y) {
            c.push(q);
        }
    }
    let n = c.len();
    if n < 2 {
        return None;
    }
    // Segment directions of the original centerline, so a negative extension
    // that moves an end past its neighbour keeps the ribbon's orientation.
    let dirs: Vec<Point> = c
        .windows(2)
        .map(|s| {
            let (dx, dy) = (s[1].x - s[0].x, s[1].y - s[0].y);
            let len = dx.hypot(dy);
            Point::new(dx / len, dy / len)
        })
        .collect();
    let (d0, dn) = (dirs[0], dirs[n - 2]);
    c[0] = Point::new(c[0].x - d0.x * begin_ext_um, c[0].y - d0.y * begin_ext_um);
    c[n - 1] = Point::new(
        c[n - 1].x + dn.x * end_ext_um,
        c[n - 1].y + dn.y * end_ext_um,
    );

    // Left side forward, then right side backward, closing the ribbon.
    let (mut left, mut right) = (Vec::with_capacity(n), Vec::with_capacity(n));
    for i in 0..n {
        let (d_in, d_out) = (dirs[i.saturating_sub(1)], dirs[i.min(n - 2)]);
        // Left-hand normals of the incoming / outgoing segments.
        let (n_in, n_out) = (Point::new(-d_in.y, d_in.x), Point::new(-d_out.y, d_out.x));
        let cos = n_in.x * n_out.x + n_in.y * n_out.y;
        let at = |v: Point, k: f64| Point::new(c[i].x + v.x * k, c[i].y + v.y * k);
        // The miter v satisfies v·n_in = v·n_out = hw, so |v| = hw·sqrt(2 / (1 + cos)).
        if (1.0 + cos) * MITER_LIMIT * MITER_LIMIT < 2.0 {
            // Bevel: both sides keep each segment's own offset, so neither the
            // outer corner nor the inner one reaches past half a width.
            left.extend([at(n_in, hw), at(n_out, hw)]);
            right.extend([at(n_in, -hw), at(n_out, -hw)]);
        } else {
            let k = hw / (1.0 + cos);
            let v = Point::new(n_in.x + n_out.x, n_in.y + n_out.y);
            left.push(at(v, k));
            right.push(at(v, -k));
        }
    }
    left.extend(right.into_iter().rev());
    Some(PhysGeom::polygon(left))
}

/// The two ends of a centerline that is one segment once repeated points are
/// dropped.
fn segment(pts: &[Point]) -> Option<(Point, Point)> {
    let same = |p: Point, q: Point| p.x == q.x && p.y == q.y;
    let a = *pts.first()?;
    let i = pts.iter().position(|&q| !same(q, a))?;
    let b = pts[i];
    pts[i..].iter().all(|&q| same(q, b)).then_some((a, b))
}

/// `ribbon_polygon`'s four corners of one segment `a` -> `b`, worked out
/// as its loop would: a straight join is a miter of half a width.
fn ribbon_segment((a, b): (Point, Point), hw: f64, (begin, end): (f64, f64)) -> [Point; 4] {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let len = dx.hypot(dy);
    let d = Point::new(dx / len, dy / len);
    let a = Point::new(a.x - d.x * begin, a.y - d.y * begin);
    let b = Point::new(b.x + d.x * end, b.y + d.y * end);
    let n = Point::new(-d.y, d.x);
    let k = hw / (1.0 + (n.x * n.x + n.y * n.y));
    let v = Point::new(n.x + n.x, n.y + n.y);
    let at = |c: Point, k: f64| Point::new(c.x + v.x * k, c.y + v.y * k);
    [at(a, k), at(b, k), at(b, -k), at(a, -k)]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A struct named `name` placing the reference names `refs`, each one at
    /// x = its position.
    fn raw_cell(name: &str, refs: &[u32]) -> RawCell {
        let mut raw = RawCell::new(1.0);
        raw.cell.name = name.into();
        for (i, &name_id) in refs.iter().enumerate() {
            let r = CellRef {
                cell_idx: name_id as usize,
                comp_id: None,
                origin: Point::new(i as f64, 0.0),
                angle_deg: 0.0,
                reflect_x: false,
                mag: 1.0,
                array: None,
                parent_bbox: NO_BOX,
            };
            raw.cell.add_ref(r, false).unwrap();
        }
        raw.elems = refs.len();
        raw
    }

    #[test]
    fn paths_pack_at_an_even_width_with_every_side_in_i32() {
        let path = |width, path_type, xy: &[(i32, i32)]| Elem {
            width: Some(width),
            path_type,
            xy: xy.to_vec(),
            ..Elem::default()
        };
        let flat = [(0, 0), (10, 0)];
        assert_eq!(path_rect(&path(4, 0, &flat)), Some((0, -2, 10, 2)));
        assert_eq!(path_rect(&path(-4, 2, &flat)), Some((-2, -2, 12, 2)));
        // Half of an odd width is no whole unit.
        assert_eq!(path_rect(&path(3, 0, &flat)), None);
        assert_eq!(path_rect(&path(4, 0, &[(0, 0), (10, 10)])), None);
        // A side one unit past `i32`, and one just inside.
        let top = [(0, i32::MAX - 1), (10, i32::MAX - 1)];
        assert_eq!(path_rect(&path(4, 0, &top)), None);
        assert_eq!(
            path_rect(&path(2, 0, &top)),
            Some((0, i32::MAX - 2, 10, i32::MAX))
        );
    }

    #[test]
    fn raw_refs_keep_a_name_number() {
        let mut names = RefNames::default();
        let id = |id: Result<u32>| id.unwrap();
        let (b, a) = (id(names.intern("b")), id(names.intern("a")));
        let later = id(names.later());
        assert_eq!((b, a, later), (0, 1, 2));
        // Past a few regrowths of the table every name still finds its number.
        for i in 0..1000 {
            assert_eq!(id(names.intern(&format!("cell_{i}"))), i + 3);
        }
        assert_eq!((id(names.intern("a")), id(names.intern("b"))), (1, 0));
        assert_eq!(id(names.intern("cell_999")), 1002);
        assert_eq!(names.names.len(), 1003);
        assert_eq!(names.names[..3], ["b", "a", ""]);
    }

    #[test]
    fn references_resolve_by_name_and_list_each_child_once() {
        // Name numbers follow first use (b, a, ghost), unlike the struct order
        // (a, b, top, orphan), so a name number is no struct or cell index.
        let names = ["b", "a", "ghost"].map(SmolStr::new).to_vec();
        let raw = || {
            vec![
                raw_cell("a", &[]),
                raw_cell("b", &[]),
                raw_cell("top", &[0, 1, 0, 1, 0]),
                raw_cell("orphan", &[2]),
            ]
        };
        let target = [Some(1), Some(0), None];
        assert_eq!(
            child_lists(&raw(), &target),
            [vec![], vec![], vec![1, 0], vec![]]
        );

        let stack = || PdkStack::from_preset(PdkPreset::Generic);
        let path = Path::new("t.gds");
        let layout = build_physical_layout(
            (raw(), names.clone()),
            path,
            Some("top"),
            stack(),
            false,
            "GDSII",
        )
        .unwrap();
        // Bottom-up in first-seen order, b before a.
        let cells: Vec<&str> = layout.cells.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(cells, ["b", "a", "top"]);
        let top = &layout.cells[layout.top_cell];
        let placed: Vec<(&str, f64)> = (top.decoded_refs(&layout.cells))
            .map(|r| (layout.cells[r.cell_idx].name.as_str(), r.origin.x))
            .collect();
        assert_eq!(
            placed,
            [("b", 0.0), ("a", 1.0), ("b", 2.0), ("a", 3.0), ("b", 4.0)]
        );

        // An undefined name is an error once the top reaches it.
        let err = build_physical_layout(
            (raw(), names),
            path,
            Some("orphan"),
            stack(),
            false,
            "GDSII",
        )
        .unwrap_err();
        assert_eq!(
            err.to_string(),
            "cell `orphan` references undefined cell `ghost`"
        );
    }
}
