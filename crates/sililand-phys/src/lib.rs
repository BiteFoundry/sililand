//! Physical IC layout model (GDSII / DEF / LEF), PDK layer presets,
//! hierarchical BVH/LOD viewport queries, and RTL cross-probing.

pub mod congestion;
pub mod cross_probe;
pub mod cross_section;
pub mod def_lef;
pub mod die_map;
pub mod drc;
pub mod gds;
pub mod hier;
pub mod oasis;
pub mod pdk;
mod seg_vec;
pub mod techmap;

use std::borrow::Cow;
use std::sync::{Arc, Mutex};

use anyhow::{Result, anyhow, bail};
use foldhash::{HashMap, HashMapExt};
use sililand_scene::{Aabb, Anchor, Layer, LayerId, Point};
use smol_str::{SmolStr, format_smolstr};

use seg_vec::SegVec;

pub use congestion::{
    CONGESTION_MAX_DIM, CongestionMap, GCell, apply_congestion_overlay,
    apply_congestion_overlay_clean,
};
pub use cross_probe::CrossProbeMap;
pub use cross_section::{
    CrossSection, CrossSpan, StackLayer, StackRole, VIA_HALF_UM, classify_stack,
};
pub use def_lef::{
    LefLibrary, LefPinMeta, load_def, load_def_unindexed, load_def_unindexed_with_stack,
    load_def_with_stack, load_lef, parse_def_with_stack, parse_lef_str,
};
pub use die_map::{DIE_MAP_MAX_DIM, DieMap, DieTile, build_die_map};
pub use drc::{DrcGeom, DrcReport, DrcRule, DrcViolation, load_drc, parse_drc};
pub use gds::{load_gds, load_gds_unindexed, load_gds_unindexed_with_stack, load_gds_with_stack};
pub use oasis::{
    load_oasis, load_oasis_unindexed, load_oasis_unindexed_with_stack, load_oasis_with_stack,
    parse_oasis_with_stack,
};
pub use pdk::{PdkPreset, PdkStack};

/// Reference from a physical shape back to a DEF/GDS component or net.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PhysRef {
    Component(u32),
    Net(u32),
}

/// Physical geometry in authentic chip coordinates (`+Y` up, micrometers).
/// Polygons and labels are boxed so the common rectangle keeps shapes small.
#[derive(Debug, Clone, PartialEq)]
pub enum PhysGeom {
    Rect(Aabb),
    Polygon(Box<[Point]>),
    Via(Point),
    Label(Box<PhysLabel>),
    /// One element at every offset of an OASIS repetition grid, stored once.
    Repeated(Box<RepeatedGeom>),
}

/// `geom` copied to each offset of `grid`; the copy at `(0, 0)` is `geom` itself.
#[derive(Debug, Clone, PartialEq)]
pub struct RepeatedGeom {
    pub geom: PhysGeom,
    pub grid: ArrayGrid,
    /// Bounds of every copy.
    pub bbox: Aabb,
}

impl RepeatedGeom {
    /// `geom` over `grid`, bounded by its four corner copies.
    pub fn new(geom: PhysGeom, grid: ArrayGrid) -> Self {
        let b = geom.bbox();
        let (c, r) = (grid.cols.max(1) - 1, grid.rows.max(1) - 1);
        let bbox = [(0, 0), (c, 0), (0, r), (c, r)]
            .map(|(c, r)| {
                let o = grid.offset(c, r);
                Aabb::new(b.min_x + o.x, b.min_y + o.y, b.max_x + o.x, b.max_y + o.y)
            })
            .into_iter()
            .fold(b, Aabb::union);
        Self { geom, grid, bbox }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PhysLabel {
    pub pos: Point,
    pub text: SmolStr,
    pub anchor: Anchor,
    /// The DEF `+ PORT` named, shared by its copies on each layer the port touches.
    pub(crate) port_id: Option<u32>,
}

impl PhysGeom {
    pub fn polygon(points: Vec<Point>) -> Self {
        PhysGeom::Polygon(points.into_boxed_slice())
    }

    pub fn label(pos: Point, text: impl Into<SmolStr>, anchor: Anchor) -> Self {
        PhysGeom::Label(Box::new(PhysLabel {
            pos,
            text: text.into(),
            anchor,
            port_id: None,
        }))
    }

    /// A name of DEF port `port_id`, drawn once however many layers carry a copy.
    pub(crate) fn port_label(
        pos: Point,
        text: impl Into<SmolStr>,
        anchor: Anchor,
        port_id: u32,
    ) -> Self {
        PhysGeom::Label(Box::new(PhysLabel {
            pos,
            text: text.into(),
            anchor,
            port_id: Some(port_id),
        }))
    }

    pub fn bbox(&self) -> Aabb {
        match self {
            PhysGeom::Rect(b) => *b,
            PhysGeom::Polygon(pts) => {
                let Some(first) = pts.first().copied() else {
                    return Aabb::new(0.0, 0.0, 0.0, 0.0);
                };
                pts.iter().copied().fold(Aabb::from_point(first), |acc, p| {
                    acc.union(Aabb::from_point(p))
                })
            }
            PhysGeom::Via(p) => Aabb::from_point(*p),
            PhysGeom::Label(l) => Aabb::from_point(l.pos),
            PhysGeom::Repeated(r) => r.bbox,
        }
    }

    /// The geometry drawn at each place: a repeated element, else itself.
    pub(crate) fn element(&self) -> &PhysGeom {
        match self {
            PhysGeom::Repeated(r) => r.geom.element(),
            g => g,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PhysShape {
    pub layer: LayerId,
    pub ref_id: Option<PhysRef>,
    pub geom: PhysGeom,
}

impl PhysShape {
    pub fn bbox(&self) -> Aabb {
        self.geom.bbox()
    }
}

/// Lazy `SREF` / `AREF` reference inside a cell definition.
/// All transform parameters live in authentic chip coordinates (`+Y` up, μm).
#[derive(Debug, Clone, PartialEq)]
pub struct CellRef {
    pub cell_idx: usize,
    pub comp_id: Option<u32>,
    pub origin: Point,
    pub angle_deg: f64,
    pub reflect_x: bool,
    pub mag: f64,
    /// The `AREF` lattice; `None` for a single placement.
    pub array: Option<Box<ArrayGrid>>,
    /// Bounding box in the parent cell's local chip coordinate frame.
    pub parent_bbox: Aabb,
}

/// `cols x rows` placements, instance `(c, r)` offset by `c * col_step + r * row_step`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ArrayGrid {
    pub cols: u32,
    pub rows: u32,
    pub col_step: Point,
    pub row_step: Point,
}

impl ArrayGrid {
    /// Offset of instance `(col, row)`.
    pub(crate) fn offset(&self, col: u32, row: u32) -> Point {
        let (c, r) = (f64::from(col), f64::from(row));
        Point::new(
            c * self.col_step.x + r * self.row_step.x,
            c * self.col_step.y + r * self.row_step.y,
        )
    }
}

impl CellRef {
    pub fn is_array(&self) -> bool {
        self.array.is_some()
    }

    pub fn cols(&self) -> u32 {
        self.array.as_ref().map_or(1, |a| a.cols)
    }

    pub fn rows(&self) -> u32 {
        self.array.as_ref().map_or(1, |a| a.rows)
    }

    pub fn col_step(&self) -> Point {
        self.array.as_ref().map_or(ORIGIN, |a| a.col_step)
    }

    pub fn row_step(&self) -> Point {
        self.array.as_ref().map_or(ORIGIN, |a| a.row_step)
    }
}

pub(crate) const ORIGIN: Point = Point::new(0.0, 0.0);
/// Most items a BVH leaf holds; smaller sets are scanned in order.
const LEAF_MAX: usize = 16;
/// Cells with more references than this find them through `ref_tree`.
pub(crate) const REF_TREE_MIN: usize = 64;
/// Items a BVH build needs before it shares its subtrees among threads.
const PAR_ITEMS: usize = 4_096;
/// Shapes and references the smaller cells need together before they are
/// indexed on several threads.
const PAR_CELLS: usize = 8_192;

/// A reference in 16 bytes. `tag` holds the quarter turns it gives its child
/// (bits 0..=1), a mirror across X before them (bit 2), and whether a
/// `RefExtra` describes it instead (bit 3), numbered by bits 4..32.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackedRef {
    pub cell_idx: u32,
    pub x_dbu: i32,
    pub y_dbu: i32,
    pub tag: u32,
}

/// An axis-aligned rectangle in 20 bytes, in database units.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackedRect {
    pub min_x: i32,
    pub min_y: i32,
    pub max_x: i32,
    pub max_y: i32,
    pub layer: u32,
}

const REFLECT: u32 = 1 << 2;
const HAS_EXTRA: u32 = 1 << 3;
const EXTRA_SHIFT: u32 = 4;
/// `RefExtra`s a cell can number in `PackedRef::tag`.
const MAX_EXTRAS: usize = 1 << (32 - EXTRA_SHIFT);
/// `RectRefs` code of a rectangle that belongs to nothing.
pub(crate) const NO_REF: u32 = u32::MAX;
const NET_BIT: u32 = 1 << 31;
/// The box of a cell drawing nothing, and of a reference before its child gives one.
pub(crate) const NO_BOX: Aabb = Aabb::new(0.0, 0.0, 0.0, 0.0);

/// What a reference holds beyond a right-angle placement at whole database
/// units: an array, another angle, a scale, an origin off the grid, a box its
/// caller gave, or component id `u32::MAX`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RefExtra {
    origin_um: Point,
    angle_deg: f64,
    reflect_x: bool,
    mag: f64,
    array: Option<Box<ArrayGrid>>,
    explicit_bbox: Option<Aabb>,
    /// `comp_id` is `u32::MAX`, which `CompIds::Dense` keeps for `None`.
    max_comp: bool,
}

impl RefExtra {
    /// Bounds of every copy placed of a child bounded by `child`: its
    /// transformed box, and that box at the far corners of an array.
    fn placed_bbox(&self, child: Aabb) -> Aabb {
        let xf = Affine2d::from_gds(self.origin_um, self.angle_deg, self.reflect_x, self.mag);
        let base = xf.apply_aabb(child);
        let Some(a) = &self.array else {
            return base;
        };
        let (cn, rn) = (f64::from(a.cols - 1), f64::from(a.rows - 1));
        let (col_step, row_step) = (a.col_step, a.row_step);
        let mut bbox = base;
        for (dx, dy) in [
            (cn * col_step.x, cn * col_step.y),
            (rn * row_step.x, rn * row_step.y),
            (
                cn * col_step.x + rn * row_step.x,
                cn * col_step.y + rn * row_step.y,
            ),
        ] {
            bbox = bbox.union(Aabb::new(
                base.min_x + dx,
                base.min_y + dy,
                base.max_x + dx,
                base.max_y + dy,
            ));
        }
        bbox
    }
}

/// The `comp_id` of each reference of a cell.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) enum CompIds {
    /// None has one.
    #[default]
    None,
    /// Reference `i` is component `i`, as each top-level GDSII / OASIS placement.
    Identity,
    /// One per reference, `u32::MAX` for `None`.
    Dense(Vec<u32>),
}

impl CompIds {
    /// Records `comp` for reference `i`, the next one; true when it is
    /// `u32::MAX`, which a `RefExtra` has to tell from `None`.
    fn push(&mut self, i: usize, comp: Option<u32>) -> bool {
        let identity = comp.is_some_and(|c| c as usize == i);
        match self {
            CompIds::None if comp.is_none() => false,
            CompIds::None if identity && i == 0 => {
                *self = CompIds::Identity;
                false
            }
            CompIds::Identity if identity => false,
            _ => {
                let mut ids = match std::mem::take(self) {
                    CompIds::Dense(ids) => ids,
                    CompIds::Identity => (0..i as u32).collect(),
                    CompIds::None => vec![u32::MAX; i],
                };
                ids.push(comp.unwrap_or(u32::MAX));
                *self = CompIds::Dense(ids);
                comp == Some(u32::MAX)
            }
        }
    }
}

/// The `PhysRef` of each packed rectangle as a code: bit 31 clear for
/// `Component(id)`, set for `Net(id)`, and `NO_REF` for `None`.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) enum RectRefs {
    /// No rectangle belongs to anything.
    #[default]
    Empty,
    Packed(SegVec<u32>),
}

/// The code of `r`; `None` for an id a code cannot tell from another.
fn ref_code(r: Option<PhysRef>) -> Option<u32> {
    match r {
        None => Some(NO_REF),
        Some(PhysRef::Component(id)) => (id < NET_BIT).then_some(id),
        Some(PhysRef::Net(id)) => (id < NO_REF & !NET_BIT).then_some(NET_BIT | id),
    }
}

fn ref_of(code: u32) -> Option<PhysRef> {
    match code {
        NO_REF => None,
        c if c & NET_BIT != 0 => Some(PhysRef::Net(c & !NET_BIT)),
        c => Some(PhysRef::Component(c)),
    }
}

/// `b` mirrored across X when `reflect`, turned by `rot` quarter turns and
/// moved to `at`: what `Affine2d::from_gds(at, 90 * rot, reflect, 1)` makes of
/// it, its products all by 0 or ±1.
fn right_angle_bbox(b: Aabb, at: Point, rot: u32, reflect: bool) -> Aabb {
    let (x0, x1) = (b.min_x, b.max_x);
    let (y0, y1) = if reflect {
        (-b.max_y, -b.min_y)
    } else {
        (b.min_y, b.max_y)
    };
    let (min_x, min_y, max_x, max_y) = match rot {
        0 => (x0, y0, x1, y1),
        1 => (-y1, x0, -y0, x1),
        2 => (-x1, -y1, -x0, -y0),
        _ => (y0, -x1, y1, -x0),
    };
    Aabb::new(at.x + min_x, at.y + min_y, at.x + max_x, at.y + max_y)
}

/// A cell's shapes and references. Rectangles and right-angle placements at
/// whole database units are packed; any other shape stays whole in
/// `spilled` at its place among them all, and any other reference keeps
/// what the packing leaves out in a `RefExtra`.
#[derive(Debug, Clone)]
pub struct PhysCellDef {
    pub name: SmolStr,
    pub local_bbox: Aabb,
    pub shape_tree: ShapeIndex,
    /// The packed rectangles in order, the spilled shapes left out.
    pub(crate) rects: SegVec<PackedRect>,
    pub(crate) rect_refs: RectRefs,
    /// Shapes `rects` cannot hold, after their positions among all shapes.
    pub(crate) spilled: Vec<(u32, PhysShape)>,
    pub(crate) packed_refs: SegVec<PackedRef>,
    pub(crate) ref_extras: Vec<RefExtra>,
    pub(crate) comp_ids: CompIds,
    /// μm per database unit of `rects` and `packed_refs`; 0 for a cell
    /// built from shapes and references in μm, which packs none.
    pub(crate) um_per_dbu: f64,
    /// Database units per μm of a cell whose unit `n` reads as `n / dbu_per_um`
    /// μm, as DEF writes it; 0 when it reads as `n * um_per_dbu`.
    pub(crate) dbu_per_um: f64,
    /// References by box, built only past `REF_TREE_MIN` references.
    pub(crate) ref_tree: FlatBvh,
    /// Whether this cell or any descendant draws geometry. Bottom-up loaders
    /// resolve `Some(bool)` eagerly; `None` is lazily memoized during walks for
    /// ref-only cells constructed via public APIs without child visibility.
    pub(crate) has_geometry: Option<bool>,
}

impl PhysCellDef {
    pub fn new(name: impl Into<SmolStr>, shapes: Vec<PhysShape>, refs: Vec<CellRef>) -> Self {
        let mut cell = Self::new_unindexed(name, shapes, refs);
        cell.build_index();
        cell
    }

    /// A cell with an empty `shape_tree`, for whole-cell walks such as SVG
    /// export; `build_index` fills it for viewport queries. Each reference
    /// keeps the `parent_bbox` it is given.
    ///
    /// # Panics
    ///
    /// Past 2^32 shapes or 2^28 references, which a cell in μm cannot number.
    pub fn new_unindexed(
        name: impl Into<SmolStr>,
        shapes: Vec<PhysShape>,
        refs: Vec<CellRef>,
    ) -> Self {
        let mut cell = Self::empty(name, 0.0);
        for s in shapes {
            cell.push_shape(s);
        }
        for r in refs {
            cell.push_ref(r);
        }
        cell.settle(|_| Some(NO_BOX));
        cell.has_geometry = if cell.shape_count() > 0 {
            Some(true)
        } else if cell.ref_count() == 0 {
            Some(false)
        } else {
            None
        };
        cell
    }

    /// A cell with nothing in it yet, packing at `um_per_dbu` μm per database unit.
    pub(crate) fn empty(name: impl Into<SmolStr>, um_per_dbu: f64) -> Self {
        Self {
            name: name.into(),
            local_bbox: NO_BOX,
            shape_tree: ShapeIndex::default(),
            rects: SegVec::default(),
            rect_refs: RectRefs::Empty,
            spilled: Vec::new(),
            packed_refs: SegVec::default(),
            ref_extras: Vec::new(),
            comp_ids: CompIds::None,
            um_per_dbu,
            dbu_per_um: 0.0,
            ref_tree: FlatBvh::default(),
            has_geometry: None,
        }
    }

    /// `empty` at `dbu` database units per μm, unit `n` read as `n / dbu` μm.
    pub(crate) fn empty_def(name: impl Into<SmolStr>, dbu: f64) -> Self {
        Self {
            dbu_per_um: dbu,
            ..Self::empty(name, 1.0 / dbu)
        }
    }

    /// Adds `shape` after the others, as `Vec::push` would: `local_bbox` and
    /// the indexes stay as they are until rebuilt.
    ///
    /// # Panics
    ///
    /// When it cannot be packed and 2^32 shapes come before it.
    pub fn push_shape(&mut self, shape: PhysShape) {
        self.add_shape(shape)
            .expect("a cell numbers its shapes in 32 bits");
    }

    /// Adds `r` after the other references with its `parent_bbox` as given;
    /// `ref_tree` stays as it is until rebuilt.
    ///
    /// # Panics
    ///
    /// Past 2^28 references added so, or a `cell_idx` past `u32`.
    pub fn push_ref(&mut self, r: CellRef) {
        self.add_ref(r, true)
            .expect("a cell numbers its references in 32 bits");
    }

    /// Adds `shape`, packed when it is a rectangle at whole database units of
    /// an id a code can hold; past 2^32 shapes any other one is an error.
    pub(crate) fn add_shape(&mut self, shape: PhysShape) -> Result<()> {
        if let PhysGeom::Rect(b) = shape.geom
            && let Some(code) = ref_code(shape.ref_id)
            && let (Some(min_x), Some(min_y), Some(max_x), Some(max_y)) = (
                self.to_dbu(b.min_x),
                self.to_dbu(b.min_y),
                self.to_dbu(b.max_x),
                self.to_dbu(b.max_y),
            )
        {
            let rect = PackedRect {
                min_x,
                min_y,
                max_x,
                max_y,
                layer: shape.layer.0,
            };
            self.push_rect(rect, code);
            return Ok(());
        }
        let at = self.shape_count();
        let at = u32::try_from(at).map_err(|_| anyhow!("a cell holds more than 2^32 shapes"))?;
        self.spilled.push((at, shape));
        Ok(())
    }

    /// Adds a rectangle already in database units, of `RectRefs` code `code`.
    pub(crate) fn push_rect(&mut self, rect: PackedRect, code: u32) {
        match &mut self.rect_refs {
            RectRefs::Packed(codes) => codes.push(code),
            RectRefs::Empty if code != NO_REF => {
                let mut codes = SegVec::default();
                for _ in 0..self.rects.len() {
                    codes.push(NO_REF);
                }
                codes.push(code);
                self.rect_refs = RectRefs::Packed(codes);
            }
            RectRefs::Empty => {}
        }
        self.rects.push(rect);
    }

    /// Packs rectangle `r`, `[min_x, min_y, max_x, max_y]` in database units,
    /// as `add_shape` packs one in μm, and gives its box in μm; `None`, the
    /// cell as it was, past `i32` units, for an id a code cannot hold, or in
    /// a cell in μm.
    pub(crate) fn add_rect_dbu(
        &mut self,
        layer: LayerId,
        ref_id: Option<PhysRef>,
        r: [i64; 4],
    ) -> Option<Aabb> {
        let [Ok(min_x), Ok(min_y), Ok(max_x), Ok(max_y)] = r.map(i32::try_from) else {
            return None;
        };
        let code = ref_code(ref_id).filter(|_| self.um_per_dbu > 0.0)?;
        let rect = PackedRect {
            min_x,
            min_y,
            max_x,
            max_y,
            layer: layer.0,
        };
        self.push_rect(rect, code);
        let um = |v| self.um(v);
        Some(Aabb::new(um(min_x), um(min_y), um(max_x), um(max_y)))
    }

    /// Adds reference `r`, packed when it is an unscaled right-angle
    /// placement at a whole database unit; `keep_bbox` keeps its `parent_bbox`
    /// as given rather than worked out from its child.
    pub(crate) fn add_ref(&mut self, r: CellRef, keep_bbox: bool) -> Result<()> {
        let cell_idx = u32::try_from(r.cell_idx)
            .map_err(|_| anyhow!("cell index {} does not fit in 32 bits", r.cell_idx))?;
        let max_comp = self.comp_ids.push(self.packed_refs.len(), r.comp_id);
        let rot = [0.0_f64, 90.0, 180.0, 270.0]
            .iter()
            .position(|a| a.to_bits() == r.angle_deg.to_bits());
        let plain =
            !keep_bbox && !max_comp && r.array.is_none() && r.mag.to_bits() == 1.0_f64.to_bits();
        let packed = match (rot, self.to_dbu(r.origin.x), self.to_dbu(r.origin.y)) {
            (Some(rot), Some(x_dbu), Some(y_dbu)) if plain => PackedRef {
                cell_idx,
                x_dbu,
                y_dbu,
                tag: rot as u32 | if r.reflect_x { REFLECT } else { 0 },
            },
            _ => {
                let extra = self.ref_extras.len();
                if extra >= MAX_EXTRAS {
                    bail!(
                        "cell `{}` has more than 2^28 references that are arrays, scaled, \
                         turned off a right angle or placed off the database grid",
                        self.name
                    );
                }
                self.ref_extras.push(RefExtra {
                    origin_um: r.origin,
                    angle_deg: r.angle_deg,
                    reflect_x: r.reflect_x,
                    mag: r.mag,
                    array: r.array,
                    explicit_bbox: keep_bbox.then_some(r.parent_bbox),
                    max_comp,
                });
                PackedRef {
                    cell_idx,
                    x_dbu: 0,
                    y_dbu: 0,
                    tag: HAS_EXTRA | (extra as u32) << EXTRA_SHIFT,
                }
            }
        };
        self.packed_refs.push(packed);
        Ok(())
    }

    /// `v` μm as a whole number of database units that gives it back bit
    /// for bit, if there is one.
    fn to_dbu(&self, v: f64) -> Option<i32> {
        let u = self.um_per_dbu;
        if u <= 0.0 {
            return None;
        }
        // `as` saturates; the round trip turns down what it changed.
        let n = (v / u).round() as i32;
        (self.um(n).to_bits() == v.to_bits()).then_some(n)
    }

    fn um(&self, v: i32) -> f64 {
        if self.dbu_per_um > 0.0 {
            f64::from(v) / self.dbu_per_um
        } else {
            f64::from(v) * self.um_per_dbu
        }
    }

    /// Sets `local_bbox` and `has_geometry` from the shapes and the references
    /// whose child `child(cell_idx)` bounds; `None` for a child drawing nothing.
    pub(crate) fn settle(&mut self, child: impl Fn(usize) -> Option<Aabb>) {
        let refs =
            (0..self.ref_count()).filter_map(|i| self.ref_bbox(i, Some(child(self.ref_cell(i))?)));
        let bbox = self
            .shapes()
            .map(|s| s.bbox())
            .chain(refs)
            .reduce(Aabb::union);
        self.has_geometry = Some(bbox.is_some());
        self.local_bbox = bbox.unwrap_or(NO_BOX);
    }

    /// The layer of each shape, packed ones first.
    pub(crate) fn layers(&self) -> impl Iterator<Item = LayerId> + '_ {
        (self.rects.iter().map(|r| LayerId(r.layer))).chain(self.spilled.iter().map(|s| s.1.layer))
    }

    /// Number of shapes, packed and spilled.
    pub fn shape_count(&self) -> usize {
        self.rects.len() + self.spilled.len()
    }

    /// Shape `i` in insertion order.
    ///
    /// # Panics
    ///
    /// When `i` is not below `shape_count()`.
    pub fn shape(&self, i: usize) -> Cow<'_, PhysShape> {
        if self.rects.is_empty() {
            return Cow::Borrowed(&self.spilled[i].1);
        }
        let k = self.spilled.partition_point(|&(at, _)| (at as usize) < i);
        match self.spilled.get(k) {
            Some((at, s)) if *at as usize == i => Cow::Borrowed(s),
            _ => Cow::Owned(self.rect_shape(i - k)),
        }
    }

    /// Every shape in insertion order: the packed rectangles and the spilled
    /// shapes merged by their positions.
    pub fn shapes(&self) -> impl Iterator<Item = Cow<'_, PhysShape>> + '_ {
        let mut spilled = self.spilled.iter().peekable();
        let mut k = 0;
        (0..self.shape_count()).map(
            move |i| match spilled.next_if(|&&(at, _)| at as usize == i) {
                Some((_, s)) => Cow::Borrowed(s),
                None => {
                    k += 1;
                    Cow::Owned(self.rect_shape(k - 1))
                }
            },
        )
    }

    /// Calls `f` with the net id and the shape of each shape owned by a net
    /// `wanted` takes, in insertion order. It unpacks no other rectangle, and
    /// looks at none when no rectangle has an owner.
    pub fn for_each_net_shape(
        &self,
        mut wanted: impl FnMut(u32) -> bool,
        mut f: impl FnMut(u32, &PhysShape),
    ) {
        let mut codes = match &self.rect_refs {
            RectRefs::Packed(codes) => Some(codes.iter().enumerate()),
            RectRefs::Empty => None,
        };
        let mut passed = 0;
        // Spilled shape `j`, at `at` among them all, follows `at - j` rectangles.
        let spilled =
            (self.spilled.iter().enumerate()).map(|(j, (at, s))| (*at as usize - j, Some(s)));
        for (end, s) in spilled.chain([(self.rects.len(), None)]) {
            if let Some(codes) = &mut codes {
                for (k, &code) in codes.take(end - passed) {
                    let id = code & !NET_BIT;
                    if code != NO_REF && code & NET_BIT != 0 && wanted(id) {
                        f(id, &self.rect_shape(k));
                    }
                }
            }
            passed = end;
            if let Some(s) = s
                && let Some(PhysRef::Net(id)) = s.ref_id
                && wanted(id)
            {
                f(id, s);
            }
        }
    }

    /// Packed rectangle `k` in μm.
    fn rect_shape(&self, k: usize) -> PhysShape {
        let r = self.rects[k];
        let code = match &self.rect_refs {
            RectRefs::Packed(codes) => codes[k],
            RectRefs::Empty => NO_REF,
        };
        PhysShape {
            layer: LayerId(r.layer),
            ref_id: ref_of(code),
            geom: PhysGeom::Rect(Aabb::new(
                self.um(r.min_x),
                self.um(r.min_y),
                self.um(r.max_x),
                self.um(r.max_y),
            )),
        }
    }

    pub fn ref_count(&self) -> usize {
        self.packed_refs.len()
    }

    /// The cell reference `i` places, without unpacking the rest of it.
    pub fn ref_cell(&self, i: usize) -> usize {
        self.packed_refs[i].cell_idx as usize
    }

    /// Reference `i` unpacked; `cells`, the layout's, hold its child, whose
    /// box gives `parent_bbox` unless the reference keeps one of its own.
    pub fn decode_ref(&self, i: usize, cells: &[PhysCellDef]) -> CellRef {
        self.unpack_ref(i, |c| cells[c].local_bbox)
    }

    /// Every reference unpacked in order, as `decode_ref` gives them.
    pub fn decoded_refs<'a>(
        &'a self,
        cells: &'a [PhysCellDef],
    ) -> impl Iterator<Item = CellRef> + 'a {
        (0..self.ref_count()).map(|i| self.decode_ref(i, cells))
    }

    /// Reference `i`, its child bounded by `child(cell_idx)`.
    pub(crate) fn unpack_ref(&self, i: usize, child: impl FnOnce(usize) -> Aabb) -> CellRef {
        let p = self.packed_refs[i];
        let cell_idx = p.cell_idx as usize;
        let extra = self.extra(p);
        let comp_id = match &self.comp_ids {
            CompIds::None => None,
            CompIds::Identity => Some(i as u32),
            CompIds::Dense(ids) => match ids[i] {
                u32::MAX => extra.filter(|e| e.max_comp).map(|_| u32::MAX),
                id => Some(id),
            },
        };
        let Some(e) = extra else {
            let origin = Point::new(self.um(p.x_dbu), self.um(p.y_dbu));
            let (rot, reflect_x) = (p.tag & 3, p.tag & REFLECT != 0);
            return CellRef {
                cell_idx,
                comp_id,
                origin,
                angle_deg: f64::from(rot) * 90.0,
                reflect_x,
                mag: 1.0,
                array: None,
                parent_bbox: right_angle_bbox(child(cell_idx), origin, rot, reflect_x),
            };
        };
        CellRef {
            cell_idx,
            comp_id,
            origin: e.origin_um,
            angle_deg: e.angle_deg,
            reflect_x: e.reflect_x,
            mag: e.mag,
            array: e.array.clone(),
            parent_bbox: e
                .explicit_bbox
                .unwrap_or_else(|| e.placed_bbox(child(cell_idx))),
        }
    }

    /// The box of reference `i` in this cell, its child bounded by `child`;
    /// with `None` only a box the reference keeps is known.
    fn ref_bbox(&self, i: usize, child: Option<Aabb>) -> Option<Aabb> {
        let p = self.packed_refs[i];
        match self.extra(p) {
            None => Some(right_angle_bbox(
                child?,
                Point::new(self.um(p.x_dbu), self.um(p.y_dbu)),
                p.tag & 3,
                p.tag & REFLECT != 0,
            )),
            Some(e) => e.explicit_bbox.or_else(|| Some(e.placed_bbox(child?))),
        }
    }

    fn extra(&self, p: PackedRef) -> Option<&RefExtra> {
        (p.tag & HAS_EXTRA != 0).then(|| &self.ref_extras[(p.tag >> EXTRA_SHIFT) as usize])
    }

    /// Builds `shape_tree` from the shapes, and `ref_tree` for a cell with many
    /// references when it holds their boxes itself, as `new` makes them; a
    /// loaded cell's references take theirs from their children, which
    /// `PhysicalLayout::build_cell_index` sees. A list too long for `u32`
    /// positions is left unindexed and scanned.
    pub fn build_index(&mut self) {
        self.build_index_on(sililand_core::worker_budget(), &[], &[]);
    }

    /// `build_index` on up to `budget` threads, the children bounded by
    /// `children` by cell index. A reference to a cell `empty` marks stays out
    /// of `ref_tree`: it draws nothing, so no box over a cluster of
    /// placements may reach out to it. Without every box, references are scanned.
    fn build_index_on(&mut self, budget: usize, empty: &[bool], children: &[Aabb]) {
        self.shape_tree = ShapeIndex::build(self, budget);
        self.ref_tree = FlatBvh::default();
        let refs = &self.packed_refs;
        let placed = |&i: &u32| empty.get(refs[i as usize].cell_idx as usize) != Some(&true);
        if let Ok(n) = u32::try_from(refs.len())
            && refs.len() > REF_TREE_MIN
            && (0..n).any(|i| placed(&i))
        {
            let child = |i: usize| children.get(refs[i].cell_idx as usize).copied();
            let boxes: Option<Vec<Aabb>> = (0..refs.len())
                .map(|i| self.ref_bbox(i, child(i)))
                .collect();
            if let Some(boxes) = boxes {
                self.ref_tree
                    .add_tree_on((0..n).filter(placed), &boxes, budget);
            }
        }
    }
}

/// Indexes `cells` on up to `budget` threads: a cell of `PAR_ITEMS` shapes
/// or references at a time with all of them, then the others whole, one cell
/// per thread at a time, once they hold `PAR_CELLS` items together.
pub(crate) fn build_indexes(cells: &mut [PhysCellDef], budget: usize) {
    let empty: Vec<bool> = cells
        .iter()
        .map(|c| c.has_geometry == Some(false))
        .collect();
    let children: Vec<Aabb> = cells.iter().map(|c| c.local_bbox).collect();
    let (big, small): (Vec<_>, Vec<_>) = cells
        .iter_mut()
        .partition(|c| c.shape_count().max(c.ref_count()) >= PAR_ITEMS);
    for c in big {
        c.build_index_on(budget, &empty, &children);
    }
    let items: usize = small.iter().map(|c| c.shape_count() + c.ref_count()).sum();
    let budget = if items >= PAR_CELLS { budget } else { 1 };
    run_on(small, budget, |c| c.build_index_on(1, &empty, &children));
}

/// Runs `work` on each task, on the caller and `budget - 1` scoped threads,
/// each taking the last task left.
fn run_on<T: Send>(tasks: Vec<T>, budget: usize, work: impl Fn(T) + Sync) {
    if budget <= 1 {
        tasks.into_iter().for_each(work);
        return;
    }
    let threads = budget.min(tasks.len());
    let queue = Mutex::new(tasks);
    let run = || {
        loop {
            let next = queue
                .lock()
                .expect("no task panics holding the queue")
                .pop();
            let Some(task) = next else { break };
            work(task);
        }
    };
    std::thread::scope(|s| {
        for _ in 1..threads {
            s.spawn(run);
        }
        run();
    });
}

/// How the viewport LOD treats a shape: by its size, as a via marker of
/// fixed size, or never (labels).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ShapeKind {
    Sized,
    Via,
    Label,
}

impl ShapeKind {
    fn of(geom: &PhysGeom) -> Self {
        match geom.element() {
            PhysGeom::Via(_) => ShapeKind::Via,
            PhysGeom::Label(_) => ShapeKind::Label,
            _ => ShapeKind::Sized,
        }
    }
}

/// One BVH per layer and `ShapeKind` over a cell's shapes, so hidden layers
/// and layers too small to see are skipped at their root. `shapes` keeps its order.
#[derive(Debug, Clone, Default)]
pub struct ShapeIndex {
    pub(crate) tree: FlatBvh,
    /// `(layer, kind, root node)` in order of first appearance.
    pub(crate) roots: Vec<(LayerId, ShapeKind, u32)>,
}

impl ShapeIndex {
    /// Number of indexed shapes.
    pub fn size(&self) -> usize {
        self.tree.indices.len()
    }

    /// Groups by counting sort: sizes first, then each position into its
    /// group's run of `indices`, in `shapes` order; the trees are built on up
    /// to `budget` threads.
    fn build(cell: &PhysCellDef, budget: usize) -> Self {
        let n = cell.shape_count();
        if u32::try_from(n).is_err() {
            return Self::default();
        }
        // The f64 boxes give the split centres, extents and ties; nodes keep `Aabb32`.
        let mut boxes: Vec<Aabb> = Vec::with_capacity(n);
        // A repetition splits and meets views by its whole box, but is seen
        // at the size of one element: `(position, extent)` of each.
        let mut repeated: Vec<(u32, f64)> = Vec::new();
        let mut slots: HashMap<(LayerId, ShapeKind), u32> = HashMap::new();
        let mut keys: Vec<(LayerId, ShapeKind)> = Vec::new();
        let mut lens: Vec<usize> = Vec::new();
        let mut group = Vec::with_capacity(n);
        for (i, s) in cell.shapes().enumerate() {
            let key = (s.layer, ShapeKind::of(&s.geom));
            let g = *slots.entry(key).or_insert_with(|| {
                keys.push(key);
                lens.push(0);
                (keys.len() - 1) as u32
            });
            lens[g as usize] += 1;
            group.push(g);
            boxes.push(s.bbox());
            if let PhysGeom::Repeated(r) = &s.geom {
                repeated.push((i as u32, side(r.geom.bbox())));
            }
        }
        let extent = |i: u32| match repeated.binary_search_by_key(&i, |r| r.0) {
            Ok(k) => repeated[k].1,
            Err(_) => side(boxes[i as usize]),
        };
        let mut next = Vec::with_capacity(lens.len());
        let mut end = 0;
        for &n in &lens {
            next.push(end);
            end += n;
        }
        let mut tree = FlatBvh {
            nodes: Vec::new(),
            indices: vec![0; n],
        };
        for (i, g) in group.into_iter().enumerate() {
            let at = &mut next[g as usize];
            tree.indices[*at] = i as u32;
            *at += 1;
        }
        let roots = tree.grow(&lens, &boxes, &extent, budget);
        let roots = keys
            .into_iter()
            .zip(roots)
            .map(|((layer, kind), root)| (layer, kind, root))
            .collect();
        Self { tree, roots }
    }
}

/// Bounding volume hierarchy stored flat: nodes in depth-first order and
/// the indexed items' positions, each leaf owning a contiguous run.
#[derive(Debug, Clone, Default)]
pub(crate) struct FlatBvh {
    nodes: Vec<BvhNode>,
    indices: Vec<u32>,
}

#[derive(Debug, Clone, Copy, Default)]
struct BvhNode {
    /// The items' `f64` bounds rounded outward.
    bbox: Aabb32,
    /// Largest width or height of an item below, rounded up from the `f64`
    /// the per-shape LOD test computes.
    max_extent: f32,
    /// Leaf: first position in `indices`; inner node: its second child
    /// (the first one follows the node).
    start: u32,
    /// Items in a leaf; 0 for an inner node.
    count: u32,
}

/// An `f32` box containing the `f64` box it was made from.
#[derive(Debug, Clone, Copy, Default)]
struct Aabb32 {
    min_x: f32,
    min_y: f32,
    max_x: f32,
    max_y: f32,
}

impl Aabb32 {
    fn enclosing(b: Aabb) -> Self {
        Self {
            min_x: floor_f32(b.min_x),
            min_y: floor_f32(b.min_y),
            max_x: ceil_f32(b.max_x),
            max_y: ceil_f32(b.max_y),
        }
    }

    fn intersects(self, other: Self) -> bool {
        self.min_x <= other.max_x
            && self.max_x >= other.min_x
            && self.min_y <= other.max_y
            && self.max_y >= other.min_y
    }
}

/// The longer side of `b`.
fn side(b: Aabb) -> f64 {
    b.width().max(b.height())
}

/// The largest `f32` not above `x`.
fn floor_f32(x: f64) -> f32 {
    let f = x as f32;
    if f64::from(f) > x { f.next_down() } else { f }
}

/// The smallest `f32` not below `x`.
fn ceil_f32(x: f64) -> f32 {
    let f = x as f32;
    if f64::from(f) < x { f.next_up() } else { f }
}

/// Nodes in a tree over `n` items: a leaf, or a node over two halves.
fn nodes_for(n: usize) -> usize {
    if n <= LEAF_MAX {
        1
    } else {
        1 + nodes_for(n / 2) + nodes_for(n - n / 2)
    }
}

/// A subtree being built: its nodes and items, at node `at` and position
/// `lo` of the whole `FlatBvh`.
struct Sub<'a> {
    nodes: &'a mut [BvhNode],
    items: &'a mut [u32],
    at: u32,
    lo: usize,
}

impl<'a> Sub<'a> {
    /// Writes the node over `items`, a leaf sorted in place up to `LEAF_MAX`
    /// of them; past that, splits them at the median centre along the longer
    /// side (equal centres keep their original order) into the two subtrees
    /// returned.
    fn split(self, boxes: &[Aabb], extent: &impl Fn(u32) -> f64) -> Option<(Sub<'a>, Sub<'a>)> {
        let (nodes, items, at, lo) = (self.nodes, self.items, self.at, self.lo);
        let mut bbox = boxes[items[0] as usize];
        let mut max_extent = 0.0_f64;
        for &i in items.iter() {
            bbox = bbox.union(boxes[i as usize]);
            max_extent = max_extent.max(extent(i));
        }
        let (node, nodes) = nodes.split_first_mut().expect("a node per subtree");
        *node = BvhNode {
            bbox: Aabb32::enclosing(bbox),
            max_extent: ceil_f32(max_extent),
            start: lo as u32,
            count: items.len() as u32,
        };
        if items.len() <= LEAF_MAX {
            items.sort_unstable();
            return None;
        }
        let along_x = bbox.width() >= bbox.height();
        let centre = |i: &u32| {
            let b = boxes[*i as usize];
            if along_x {
                b.min_x + b.max_x
            } else {
                b.min_y + b.max_y
            }
        };
        let mid = items.len() / 2;
        items.select_nth_unstable_by(mid, |a, b| centre(a).total_cmp(&centre(b)).then(a.cmp(b)));
        let (left, right) = nodes.split_at_mut(nodes_for(mid));
        let (low, high) = items.split_at_mut(mid);
        let second = at + 1 + left.len() as u32;
        (node.start, node.count) = (second, 0);
        let low = Sub {
            nodes: left,
            items: low,
            at: at + 1,
            lo,
        };
        let high = Sub {
            nodes: right,
            items: high,
            at: second,
            lo: lo + mid,
        };
        Some((low, high))
    }

    /// Writes this whole subtree, depth first.
    fn fill(self, boxes: &[Aabb], extent: &impl Fn(u32) -> f64) {
        if let Some((low, high)) = self.split(boxes, extent) {
            low.fill(boxes, extent);
            high.fill(boxes, extent);
        }
    }
}

impl FlatBvh {
    pub(crate) fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Adds a tree over `items` (positions in `boxes`) and returns its root node.
    pub(crate) fn add_tree(&mut self, items: impl IntoIterator<Item = u32>, boxes: &[Aabb]) -> u32 {
        self.add_tree_on(items, boxes, 1)
    }

    /// `add_tree` on up to `budget` threads.
    fn add_tree_on(
        &mut self,
        items: impl IntoIterator<Item = u32>,
        boxes: &[Aabb],
        budget: usize,
    ) -> u32 {
        let lo = self.indices.len();
        self.indices.extend(items);
        let lens = [self.indices.len() - lo];
        self.grow(&lens, boxes, &|i| side(boxes[i as usize]), budget)[0]
    }

    /// Adds a tree over each of the runs of `lens` items that end `indices`
    /// and returns their roots. Each tree's node count follows from its length,
    /// so its subtrees are laid out in advance where the serial depth-first
    /// build puts them, and past `PAR_ITEMS` items they are built on up to
    /// `budget` threads once this one has split them down to a share each.
    fn grow(
        &mut self,
        lens: &[usize],
        boxes: &[Aabb],
        extent: &(impl Fn(u32) -> f64 + Sync),
        budget: usize,
    ) -> Vec<u32> {
        let total: usize = lens.iter().sum();
        let (mut at, mut lo) = (self.nodes.len(), self.indices.len() - total);
        let sizes: Vec<usize> = lens.iter().map(|&n| nodes_for(n)).collect();
        self.nodes
            .resize(at + sizes.iter().sum::<usize>(), BvhNode::default());
        let (mut nodes, mut items) = (&mut self.nodes[at..], &mut self.indices[lo..]);
        let (mut roots, mut subs) = (Vec::new(), Vec::new());
        for (&n, &size) in lens.iter().zip(&sizes) {
            let (tree, rest) = std::mem::take(&mut nodes).split_at_mut(size);
            let (run, others) = std::mem::take(&mut items).split_at_mut(n);
            roots.push(at as u32);
            subs.push(Sub {
                nodes: tree,
                items: run,
                at: at as u32,
                lo,
            });
            (nodes, items, at, lo) = (rest, others, at + size, lo + n);
        }
        if budget <= 1 || total < PAR_ITEMS {
            for s in subs {
                s.fill(boxes, extent);
            }
            return roots;
        }
        // Halves of more than half a thread's share are split here; the
        // largest go first.
        let cut = total / (2 * budget);
        let mut ready = Vec::new();
        while let Some(s) = subs.pop() {
            if s.items.len() <= cut {
                ready.push(s);
            } else if let Some((low, high)) = s.split(boxes, extent) {
                subs.extend([low, high]);
            }
        }
        ready.sort_unstable_by_key(|s| s.items.len());
        run_on(ready, budget, |s| s.fill(boxes, extent));
        roots
    }

    /// Calls `item` with every item in leaves under `root` whose node boxes
    /// meet `view`, skipping subtrees whose largest item fails `big`; the
    /// caller tests each item's own box.
    pub(crate) fn query(
        &self,
        root: u32,
        view: Aabb,
        big: &impl Fn(f64) -> bool,
        item: &mut impl FnMut(u32),
    ) {
        self.query_node(root, Aabb32::enclosing(view), big, item);
    }

    /// Like `query` with no size test, entering only the nodes whose boxes
    /// (which enclose their items) `meets` accepts.
    pub(crate) fn query_by(
        &self,
        root: u32,
        meets: &impl Fn(Aabb) -> bool,
        item: &mut impl FnMut(u32),
    ) {
        let n = self.nodes[root as usize];
        let b = n.bbox;
        let bbox = Aabb::new(
            f64::from(b.min_x),
            f64::from(b.min_y),
            f64::from(b.max_x),
            f64::from(b.max_y),
        );
        if !meets(bbox) {
            return;
        }
        if n.count == 0 {
            self.query_by(root + 1, meets, item);
            self.query_by(n.start, meets, item);
        } else {
            for &i in &self.indices[n.start as usize..][..n.count as usize] {
                item(i);
            }
        }
    }

    /// Like `query` with no size test, except that a node under `view`
    /// whose items are all narrower than `min_item_extent` and whose box is
    /// narrower than `collapse_box` both ways goes to `on_collapse` whole.
    pub(crate) fn query_lod(
        &self,
        root: u32,
        view: Aabb,
        min_item_extent: f64,
        collapse_box: f64,
        on_collapse: &mut impl FnMut(Aabb),
        on_hit: &mut impl FnMut(u32),
    ) {
        let n = self.nodes[root as usize];
        let b = n.bbox;
        let bbox = Aabb::new(
            f64::from(b.min_x),
            f64::from(b.min_y),
            f64::from(b.max_x),
            f64::from(b.max_y),
        );
        if !bbox.intersects(view) {
            return;
        }
        if f64::from(n.max_extent) < min_item_extent
            && bbox.max_x - bbox.min_x < collapse_box
            && bbox.max_y - bbox.min_y < collapse_box
        {
            on_collapse(bbox);
        } else if n.count == 0 {
            let (min, cap) = (min_item_extent, collapse_box);
            self.query_lod(root + 1, view, min, cap, on_collapse, on_hit);
            self.query_lod(n.start, view, min, cap, on_collapse, on_hit);
        } else {
            for &i in &self.indices[n.start as usize..][..n.count as usize] {
                on_hit(i);
            }
        }
    }

    fn query_node(
        &self,
        root: u32,
        view: Aabb32,
        big: &impl Fn(f64) -> bool,
        item: &mut impl FnMut(u32),
    ) {
        let n = self.nodes[root as usize];
        if !n.bbox.intersects(view) || !big(f64::from(n.max_extent)) {
            return;
        }
        if n.count == 0 {
            self.query_node(root + 1, view, big, item);
            self.query_node(n.start, view, big, item);
        } else {
            let run = &self.indices[n.start as usize..][..n.count as usize];
            for &i in run {
                item(i);
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PhysComponentMeta {
    pub id: u32,
    pub inst_name: SmolStr,
    pub macro_name: SmolStr,
    /// Full component bounding box in screen-world coordinates (`world_y = -chip_y`).
    pub bbox: Aabb,
    /// Placement origin in chip coordinates (`+Y` up, μm).
    pub origin_um: Point,
    pub orient: SmolStr,
    pub has_lef_size: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PhysNetMeta {
    pub id: u32,
    pub net_name: SmolStr,
    /// Union of all routed segments for this net in screen-world coordinates (`world_y = -chip_y`).
    pub bbox: Option<Aabb>,
    /// DEF `( component pin )` connections recorded for this net (`("PIN", name)` for I/O pins).
    pub pins: Vec<(SmolStr, SmolStr)>,
}

#[derive(Debug, Clone)]
pub struct PhysicalLayout {
    pub title: SmolStr,
    pub top_cell: usize,
    /// Full chip bounds in screen-world coordinates (`world_y = -chip_y`).
    pub bounds: Aabb,
    pub layers: Vec<Layer>,
    pub cells: Vec<PhysCellDef>,
    /// The components as read (DEF); empty when `synthetic_components`.
    pub components: Vec<PhysComponentMeta>,
    /// Each top-level reference is component `i` of its position, made when
    /// asked for (GDSII / OASIS): see `component` and `iter_components`.
    pub synthetic_components: bool,
    pub nets: Vec<PhysNetMeta>,
    /// Hierarchy separator of component and net names (DEF `DIVIDERCHAR`, `/`).
    pub divider_char: char,
    /// Bus bit brackets of net names (DEF `BUSBITCHARS`, `[]`).
    pub bus_bit_chars: (char, char),
    /// Fixed-resolution optical density & diffraction map for zoomed-out die view.
    pub die_map: Option<Arc<DieMap>>,
}

impl PhysicalLayout {
    /// Builds and caches `die_map` from this layout's hierarchy and layers.
    pub fn build_die_map(&mut self) {
        self.die_map = die_map::build_die_map(self).map(Arc::new);
    }

    /// Rebuilds the indexes of cell `cell`, as after adding to its shapes or
    /// references, with the boxes of its children.
    pub fn build_cell_index(&mut self, cell: usize) {
        let empty: Vec<bool> = (self.cells.iter())
            .map(|c| c.has_geometry == Some(false))
            .collect();
        let children: Vec<Aabb> = self.cells.iter().map(|c| c.local_bbox).collect();
        let budget = sililand_core::worker_budget();
        self.cells[cell].build_index_on(budget, &empty, &children);
    }

    /// Reference `i` of cell `cell`, unpacked.
    pub fn ref_at(&self, cell: usize, i: usize) -> CellRef {
        self.cells[cell].decode_ref(i, &self.cells)
    }

    /// Number of components, synthetic or read.
    pub fn component_count(&self) -> usize {
        if self.synthetic_components {
            self.cells
                .get(self.top_cell)
                .map_or(0, PhysCellDef::ref_count)
        } else {
            self.components.len()
        }
    }

    /// Component `id`: made from top-level reference `id` when synthetic,
    /// otherwise its index when ids are dense, a search when they are not.
    pub fn component(&self, id: u32) -> Option<Cow<'_, PhysComponentMeta>> {
        if self.synthetic_components {
            return self.synthetic_component(id).map(Cow::Owned);
        }
        self.components
            .get(id as usize)
            .filter(|c| c.id == id)
            .or_else(|| self.components.iter().find(|c| c.id == id))
            .map(Cow::Borrowed)
    }

    /// Every component in id order (synthetic) or as read.
    pub fn iter_components(&self) -> impl Iterator<Item = Cow<'_, PhysComponentMeta>> + '_ {
        let (listed, synthetic) = if self.synthetic_components {
            (&[][..], self.component_count())
        } else {
            (&self.components[..], 0)
        };
        (listed.iter().map(Cow::Borrowed)).chain(
            (0..synthetic).filter_map(|i| self.synthetic_component(i as u32).map(Cow::Owned)),
        )
    }

    /// Top-level reference `id` as component `{macro}_{id}` of its child.
    fn synthetic_component(&self, id: u32) -> Option<PhysComponentMeta> {
        let top = self.cells.get(self.top_cell)?;
        if id as usize >= top.ref_count() {
            return None;
        }
        let r = top.decode_ref(id as usize, &self.cells);
        let macro_name = self.cells[r.cell_idx].name.clone();
        Some(PhysComponentMeta {
            id,
            inst_name: format_smolstr!("{macro_name}_{id}"),
            macro_name,
            bbox: chip_aabb_to_world(r.parent_bbox),
            origin_um: r.origin,
            orient: orient_name(r.reflect_x, r.angle_deg),
            has_lef_size: true,
        })
    }

    /// Net `id`: its index when ids are dense, a search when they are not.
    pub fn net(&self, id: u32) -> Option<&PhysNetMeta> {
        self.nets
            .get(id as usize)
            .filter(|n| n.id == id)
            .or_else(|| self.nets.iter().find(|n| n.id == id))
    }
}

/// A reference's orientation as `[MX ]R<angle>`; the eight orthogonal ones
/// are shared, not written out.
pub(crate) fn orient_name(reflect_x: bool, angle_deg: f64) -> SmolStr {
    const ORIENTS: [[&str; 4]; 2] = [
        ["R0", "R90", "R180", "R270"],
        ["MX R0", "MX R90", "MX R180", "MX R270"],
    ];
    let quarter = [0.0_f64, 90.0, 180.0, 270.0]
        .iter()
        .position(|a| a.to_bits() == angle_deg.to_bits());
    match quarter {
        Some(q) => SmolStr::new_static(ORIENTS[usize::from(reflect_x)][q]),
        None => {
            let reflect = if reflect_x { "MX " } else { "" };
            format_smolstr!("{reflect}R{angle_deg}")
        }
    }
}

/// Converts a chip-space point (`+Y` up, μm) into screen-world coordinates (`+Y` down).
pub fn chip_to_world(p: Point) -> Point {
    Point::new(p.x, -p.y)
}

/// Converts a screen-world point (`+Y` down) back into chip-space coordinates (`+Y` up, μm).
pub fn world_to_chip(p: Point) -> Point {
    Point::new(p.x, -p.y)
}

/// Converts a chip-space AABB (`+Y` up) into a screen-world AABB (`+Y` down).
pub fn chip_aabb_to_world(b: Aabb) -> Aabb {
    Aabb::new(b.min_x, -b.max_y, b.max_x, -b.min_y)
}

/// Converts a screen-world AABB (`+Y` down) into a chip-space AABB (`+Y` up).
pub fn world_aabb_to_chip(b: Aabb) -> Aabb {
    Aabb::new(b.min_x, -b.max_y, b.max_x, -b.min_y)
}

/// 2D affine transform in chip coordinates (`+Y` up, μm):
/// `x' = a*x + b*y + tx`, `y' = c*x + d*y + ty`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Affine2d {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub tx: f64,
    pub ty: f64,
}

impl Default for Affine2d {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Affine2d {
    pub const IDENTITY: Self = Self {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        tx: 0.0,
        ty: 0.0,
    };

    /// GDSII transform order: reflect across X axis (`y -> -y`), scale by `mag`,
    /// rotate CCW by `angle_deg`, then translate by `origin`.
    pub fn from_gds(origin: Point, angle_deg: f64, reflect_x: bool, mag: f64) -> Self {
        // Right angles exactly, as DEF orientations have them.
        let (sin, cos) = match angle_deg {
            0.0 => (0.0, 1.0),
            90.0 => (1.0, 0.0),
            180.0 => (0.0, -1.0),
            270.0 => (-1.0, 0.0),
            a => a.to_radians().sin_cos(),
        };
        let sy = if reflect_x { -mag } else { mag };
        Self {
            a: cos * mag,
            b: -sin * sy,
            c: sin * mag,
            d: cos * sy,
            tx: origin.x,
            ty: origin.y,
        }
    }

    pub fn then(self, parent: Self) -> Self {
        Self {
            a: parent.a * self.a + parent.b * self.c,
            b: parent.a * self.b + parent.b * self.d,
            c: parent.c * self.a + parent.d * self.c,
            d: parent.c * self.b + parent.d * self.d,
            tx: parent.a * self.tx + parent.b * self.ty + parent.tx,
            ty: parent.c * self.tx + parent.d * self.ty + parent.ty,
        }
    }

    /// A translation by `o` in the local frame, then this transform.
    pub(crate) fn offset_by(self, o: Point) -> Self {
        Self {
            tx: self.a * o.x + self.b * o.y + self.tx,
            ty: self.c * o.x + self.d * o.y + self.ty,
            ..self
        }
    }

    pub fn apply(self, p: Point) -> Point {
        Point::new(
            self.a * p.x + self.b * p.y + self.tx,
            self.c * p.x + self.d * p.y + self.ty,
        )
    }

    pub fn apply_aabb(self, b: Aabb) -> Aabb {
        let corners = [
            self.apply(Point::new(b.min_x, b.min_y)),
            self.apply(Point::new(b.max_x, b.min_y)),
            self.apply(Point::new(b.max_x, b.max_y)),
            self.apply(Point::new(b.min_x, b.max_y)),
        ];
        corners
            .into_iter()
            .fold(Aabb::from_point(corners[0]), |acc, p| {
                acc.union(Aabb::from_point(p))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect_shape(layer: u32, ref_id: Option<PhysRef>, b: [f64; 4]) -> PhysShape {
        let geom = PhysGeom::Rect(Aabb::new(b[0], b[1], b[2], b[3]));
        PhysShape {
            layer: LayerId(layer),
            ref_id,
            geom,
        }
    }

    #[test]
    fn shapes_pack_or_spill_and_come_back_in_order() {
        let unit = [0.0, 0.0, 1.0, 1.0];
        let other = |geom| PhysShape {
            layer: LayerId(2),
            ref_id: None,
            geom,
        };
        let shapes = vec![
            rect_shape(1, None, unit),
            other(PhysGeom::polygon(vec![
                Point::new(0.0, 0.0),
                Point::new(1.0, 0.0),
                Point::new(0.0, 1.0),
            ])),
            rect_shape(1, Some(PhysRef::Net(3)), unit),
            other(PhysGeom::label(Point::new(0.5, 0.5), "a", Anchor::Left)),
            rect_shape(1, Some(PhysRef::Component(0x7fff_ffff)), unit),
            rect_shape(1, Some(PhysRef::Net(0x7fff_fffe)), unit),
            // Codes past these are `NO_REF` or the net bit.
            rect_shape(1, Some(PhysRef::Net(0x7fff_ffff)), unit),
            rect_shape(1, Some(PhysRef::Component(0x8000_0000)), unit),
            // Off the grid, a sign a unit count drops, and past `i32` units.
            rect_shape(1, None, [0.0005, 0.0, 1.0, 1.0]),
            rect_shape(1, None, [-0.0, 0.0, 1.0, 1.0]),
            rect_shape(1, None, [0.0, 0.0, 3e6, 1.0]),
        ];
        let mut cell = PhysCellDef::empty("c", 0.001);
        for s in &shapes {
            cell.add_shape(s.clone()).unwrap();
        }
        let at: Vec<u32> = cell.spilled.iter().map(|s| s.0).collect();
        assert_eq!(at, [1, 3, 6, 7, 8, 9, 10]);
        assert_eq!(cell.rects.len(), 4);
        let RectRefs::Packed(codes) = &cell.rect_refs else {
            panic!("a rectangle with an owner packs the codes");
        };
        let codes: Vec<u32> = codes.iter().copied().collect();
        assert_eq!(
            codes,
            [NO_REF, NET_BIT | 3, 0x7fff_ffff, NET_BIT | 0x7fff_fffe]
        );
        // Bit for bit, `-0.0` too.
        let got: Vec<PhysShape> = cell.shapes().map(Cow::into_owned).collect();
        assert_eq!(format!("{got:?}"), format!("{shapes:?}"));
        for (i, s) in shapes.iter().enumerate() {
            assert_eq!(
                format!("{:?}", cell.shape(i)),
                format!("{s:?}"),
                "shape {i}"
            );
        }
    }

    #[test]
    fn net_shapes_come_in_order_unpacking_only_the_wanted() {
        let net = |id| Some(PhysRef::Net(id));
        let label = |id| PhysShape {
            layer: LayerId(2),
            ref_id: net(id),
            geom: PhysGeom::label(Point::new(0.5, 0.5), "n", Anchor::Left),
        };
        let shapes = vec![
            rect_shape(1, net(1), [0.0, 0.0, 1.0, 1.0]),
            label(2),
            rect_shape(1, Some(PhysRef::Component(1)), [0.0, 0.0, 2.0, 2.0]),
            rect_shape(1, net(2), [0.0, 0.0, 3.0, 3.0]),
            // Off the grid, so spilled.
            rect_shape(1, net(2), [0.0005, 0.0, 3.0, 3.0]),
            rect_shape(1, None, [0.0, 0.0, 4.0, 4.0]),
            label(1),
            rect_shape(1, net(1), [0.0, 0.0, 5.0, 5.0]),
        ];
        let mut cell = PhysCellDef::empty("c", 0.001);
        for s in &shapes {
            cell.add_shape(s.clone()).unwrap();
        }
        for want in [&[1][..], &[2], &[1, 2], &[]] {
            let mut got = Vec::new();
            cell.for_each_net_shape(|id| want.contains(&id), |id, s| got.push((id, s.clone())));
            let expect: Vec<(u32, PhysShape)> = (shapes.iter())
                .filter_map(|s| match s.ref_id {
                    Some(PhysRef::Net(id)) if want.contains(&id) => Some((id, s.clone())),
                    _ => None,
                })
                .collect();
            assert_eq!(format!("{got:?}"), format!("{expect:?}"), "{want:?}");
        }
        // Without an owned rectangle, only the spilled shapes are looked at.
        let mut cell = PhysCellDef::empty("c", 1.0);
        cell.add_shape(rect_shape(1, None, [0.0, 0.0, 1.0, 1.0]))
            .unwrap();
        cell.add_shape(label(7)).unwrap();
        let mut asked = Vec::new();
        cell.for_each_net_shape(
            |id| {
                asked.push(id);
                true
            },
            |_, _| {},
        );
        assert_eq!(asked, [7]);
    }

    #[test]
    fn rectangles_owned_by_nothing_keep_no_codes_until_one_is_owned() {
        let mut cell = PhysCellDef::empty("c", 1.0);
        for _ in 0..3 {
            cell.add_shape(rect_shape(1, None, [0.0, 0.0, 1.0, 1.0]))
                .unwrap();
        }
        assert_eq!(cell.rect_refs, RectRefs::Empty);
        let owned = rect_shape(1, Some(PhysRef::Component(4)), [0.0, 0.0, 2.0, 2.0]);
        cell.add_shape(owned).unwrap();
        let RectRefs::Packed(codes) = &cell.rect_refs else {
            panic!("still empty");
        };
        assert_eq!(
            codes.iter().copied().collect::<Vec<_>>(),
            [NO_REF, NO_REF, NO_REF, 4]
        );
        let refs: Vec<Option<PhysRef>> = cell.shapes().map(|s| s.ref_id).collect();
        assert_eq!(refs, [None, None, None, Some(PhysRef::Component(4))]);
    }

    #[test]
    fn def_units_pack_a_coordinate_only_when_it_reads_back_the_same() {
        // A DEF coordinate is `n / dbu` μm, packed as `n` at `1 / dbu` μm each.
        for dbu in [100.0, 1000.0, 2000.0] {
            let cell = PhysCellDef::empty("def", 1.0 / dbu);
            let mut packed = 0;
            for n in (-100_000..100_000).step_by(7) {
                let v = f64::from(n) / dbu;
                if let Some(k) = cell.to_dbu(v) {
                    assert_eq!((k, cell.um(k).to_bits()), (n, v.to_bits()), "{n} / {dbu}");
                    packed += 1;
                }
            }
            // Most pack: about 87 in 100 at these units.
            assert!(packed * 10 > 28_571 * 8, "{packed} of 28571 at {dbu}");
        }
    }

    #[test]
    fn references_round_trip_packed_or_through_their_extra() {
        let child = Aabb::new(0.0, 0.0, 2.0, 1.0);
        let at = Point::new(1.0, 2.0);
        let place = |origin, angle_deg, reflect_x, mag, array, comp_id| CellRef {
            cell_idx: 0,
            comp_id,
            origin,
            angle_deg,
            reflect_x,
            mag,
            array,
            parent_bbox: NO_BOX,
        };
        let grid = ArrayGrid {
            cols: 3,
            rows: 2,
            col_step: Point::new(4.0, 0.0),
            row_step: Point::new(0.0, 2.0),
        };
        let refs = [
            place(at, 270.0, true, 1.0, None, Some(0)),
            place(at, 45.0, false, 1.0, None, Some(1)),
            place(at, 0.0, false, 2.0, None, None),
            place(at, 90.0, false, 1.0, Some(Box::new(grid)), Some(u32::MAX)),
            place(Point::new(0.0005, 2.0), 0.0, false, 1.0, None, Some(7)),
        ];
        let mut cell = PhysCellDef::empty("top", 0.001);
        for r in &refs {
            cell.add_ref(r.clone(), false).unwrap();
        }
        assert_eq!(cell.packed_refs[0].tag, 3 | REFLECT);
        assert_eq!(cell.ref_extras.len(), 4);
        for (i, want) in refs.iter().enumerate() {
            let got = cell.unpack_ref(i, |_| child);
            let bbox = match &want.array {
                // Turned a quarter to (0, 2)..(1, 4), then 2 more columns and 1 row.
                Some(_) => Aabb::new(0.0, 2.0, 9.0, 6.0),
                None => Affine2d::from_gds(want.origin, want.angle_deg, want.reflect_x, want.mag)
                    .apply_aabb(child),
            };
            assert_eq!(got.parent_bbox, bbox, "reference {i}");
            let got = CellRef {
                parent_bbox: NO_BOX,
                ..got
            };
            assert_eq!(&got, want, "reference {i}");
        }
    }

    #[test]
    fn bvh_node_fits_in_28_bytes() {
        let size = size_of::<BvhNode>();
        assert!(size <= 28, "BvhNode is {size} bytes");
    }

    #[test]
    fn f32_bounds_round_outward() {
        let tiny = f32::from_bits(1);
        // Finite in `f64`, past `f32::MAX`.
        let huge = 1e39;
        for (x, floor, ceil) in [
            (1.5, 1.5, 1.5),
            (0.0, 0.0, 0.0),
            (-0.0, -0.0, -0.0),
            (f64::INFINITY, f32::INFINITY, f32::INFINITY),
            (f64::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY),
            (1e-50, 0.0, tiny),
            (-1e-50, -tiny, -0.0),
            (huge, f32::MAX, f32::INFINITY),
            (-huge, f32::NEG_INFINITY, -f32::MAX),
        ] {
            assert_eq!(floor_f32(x).to_bits(), floor.to_bits(), "floor_f32({x:e})");
            assert_eq!(ceil_f32(x).to_bits(), ceil.to_bits(), "ceil_f32({x:e})");
        }
        // Normal, subnormal and overflowing magnitudes of both signs: an exact
        // value keeps its bits, any other lands on the neighbouring `f32` each side.
        let mut xs = vec![0.1, 0.35, 1000.0 + 2f64.powi(-20), f64::from(f32::MAX)];
        for e in (-1080..1024).step_by(13) {
            for m in [1.0, 1.1, 1.5 + 2f64.powi(-40), 2.0 - 2f64.powi(-52)] {
                xs.push(m * 2f64.powi(e));
            }
        }
        for x in xs.into_iter().flat_map(|x| [x, -x]) {
            let (lo, hi) = (floor_f32(x), ceil_f32(x));
            if f64::from(lo) == x {
                assert_eq!(lo.to_bits(), hi.to_bits(), "{x:e}");
                assert_eq!(lo.is_sign_negative(), x.is_sign_negative(), "{x:e}");
            } else {
                assert!(f64::from(lo) < x && x < f64::from(hi), "{x:e}");
                assert_eq!(lo.next_up().to_bits(), hi.to_bits(), "{x:e}");
            }
        }
    }

    #[test]
    fn flat_bvh_query_returns_every_box_meeting_the_view() {
        // Rows a sub-ULP step apart near y = 1000, where neighbouring edges
        // share one `f32`, and widths at and just under the 0.35 LOD threshold
        // (`0.35_f64 as f32` rounds below it).
        let ulp = 2f64.powi(-20);
        let widths = [0.35, 0.35 + 2f64.powi(-40), 0.35 - 2f64.powi(-40)];
        let boxes: Vec<Aabb> = (0..300)
            .map(|i| {
                let x = f64::from(i % 3) * -0.35;
                let y = 1000.0 + f64::from(i / 3) * ulp;
                Aabb::new(x, y, x + widths[i as usize % 3], y + ulp)
            })
            .collect();
        let mut bvh = FlatBvh::default();
        let root = bvh.add_tree(0..boxes.len() as u32, &boxes);
        assert!(bvh.nodes.len() > 1, "a single leaf");
        let mut checked = 0;
        for b in boxes.iter().step_by(7) {
            // Touching each side exactly, or missing it by one sub-ULP step.
            let views = [
                Aabb::new(b.max_x, b.max_y, b.max_x + 1.0, b.max_y + ulp),
                Aabb::new(b.min_x - 1.0, b.min_y - ulp, b.min_x, b.min_y),
                Aabb::new(b.min_x, b.max_y + ulp, b.max_x, b.max_y + 2.0 * ulp),
                Aabb::new(b.min_x, b.min_y - 2.0 * ulp, b.max_x, b.min_y - ulp),
            ];
            for view in views {
                for min_extent in [0.0, 0.35] {
                    let big = |e: f64| e >= min_extent;
                    let mut got = Vec::new();
                    bvh.query(root, view, &big, &mut |i| got.push(i));
                    for (i, b) in boxes.iter().enumerate() {
                        if b.intersects(view) && big(b.width().max(b.height())) {
                            assert!(got.contains(&(i as u32)), "{b:?} missed by {view:?}");
                            checked += 1;
                        }
                    }
                }
            }
        }
        assert!(checked > 100, "only {checked} boxes met a view");
    }

    /// Every node of `t` and its `indices`, bit for bit.
    fn bits(t: &FlatBvh) -> (Vec<[u32; 7]>, Vec<u32>) {
        let nodes = t.nodes.iter().map(|n| {
            let b = n.bbox;
            let f = [b.min_x, b.min_y, b.max_x, b.max_y, n.max_extent].map(f32::to_bits);
            [f[0], f[1], f[2], f[3], f[4], n.start, n.count]
        });
        (nodes.collect(), t.indices.clone())
    }

    /// `n` shapes on three layers, most on the first, of every kind: runs on
    /// one centre, small repetitions, vias, labels and boxes of mixed sizes.
    fn mixed_shapes(n: u32, seed: u64) -> Vec<PhysShape> {
        let mut state = seed;
        let mut rand = move |below: u64| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((state >> 33) % below) as f64
        };
        (0..n)
            .map(|i| {
                let layer = LayerId(LayerId::PHYS_BASE.0 + [0, 0, 0, 1, 2][i as usize % 5]);
                let (x, y) = (rand(40_000) * 0.01, rand(40_000) * 0.01);
                let geom = match i % 9 {
                    0 | 1 => PhysGeom::Rect(Aabb::new(50.0, 50.0, 51.0, 51.0)),
                    2 => PhysGeom::Via(Point::new(x, y)),
                    3 => PhysGeom::label(Point::new(x, y), "l", Anchor::Left),
                    4 => PhysGeom::Repeated(Box::new(RepeatedGeom::new(
                        PhysGeom::Rect(Aabb::new(x, y, x + 0.2, y + 0.3)),
                        ArrayGrid {
                            cols: 3,
                            rows: 2,
                            col_step: Point::new(0.5, 0.0),
                            row_step: Point::new(0.0, 0.7),
                        },
                    ))),
                    _ => PhysGeom::Rect(Aabb::new(x, y, x + rand(300) * 0.01 + 0.01, y + 0.2)),
                };
                PhysShape {
                    layer,
                    ref_id: None,
                    geom,
                }
            })
            .collect()
    }

    /// The depth-first build pushing node after node, as before threads: the
    /// layout `grow` lays out in advance.
    fn pushed(
        t: &mut FlatBvh,
        lo: usize,
        hi: usize,
        boxes: &[Aabb],
        extent: &impl Fn(u32) -> f64,
    ) -> u32 {
        let items = &mut t.indices[lo..hi];
        let mut bbox = boxes[items[0] as usize];
        let mut max_extent = 0.0_f64;
        for &i in items.iter() {
            bbox = bbox.union(boxes[i as usize]);
            max_extent = max_extent.max(extent(i));
        }
        let at = t.nodes.len();
        t.nodes.push(BvhNode {
            bbox: Aabb32::enclosing(bbox),
            max_extent: ceil_f32(max_extent),
            start: lo as u32,
            count: items.len() as u32,
        });
        if items.len() <= LEAF_MAX {
            items.sort_unstable();
            return at as u32;
        }
        let along_x = bbox.width() >= bbox.height();
        let centre = |i: &u32| {
            let b = boxes[*i as usize];
            if along_x {
                b.min_x + b.max_x
            } else {
                b.min_y + b.max_y
            }
        };
        let mid = items.len() / 2;
        items.select_nth_unstable_by(mid, |a, b| centre(a).total_cmp(&centre(b)).then(a.cmp(b)));
        pushed(t, lo, lo + mid, boxes, extent);
        let second = pushed(t, lo + mid, hi, boxes, extent);
        t.nodes[at].start = second;
        t.nodes[at].count = 0;
        at as u32
    }

    #[test]
    fn laid_out_trees_match_the_depth_first_build() {
        let shapes = mixed_shapes(9_001, 5);
        let boxes: Vec<Aabb> = shapes.iter().map(PhysShape::bbox).collect();
        let extent = |i: u32| side(boxes[i as usize]);
        // Roots of one item, one leaf, one item past a leaf, an unbalanced
        // run large enough to be split for the threads, and smaller ones.
        let lens = [1, 16, 17, 4_097, 2_000, 33];
        let total: usize = lens.iter().sum();
        let items: Vec<u32> = (0..total)
            .map(|i| (i * 7_919 % boxes.len()) as u32)
            .collect();
        let mut want = FlatBvh {
            nodes: Vec::new(),
            indices: items.clone(),
        };
        let mut lo = 0;
        let roots: Vec<u32> = lens
            .iter()
            .map(|&n| {
                lo += n;
                pushed(&mut want, lo - n, lo, &boxes, &extent)
            })
            .collect();
        for budget in 1..=4 {
            let mut t = FlatBvh {
                nodes: Vec::new(),
                indices: items.clone(),
            };
            assert_eq!(t.grow(&lens, &boxes, &extent, budget), roots);
            assert_eq!(bits(&t), bits(&want), "budget {budget}");
        }
    }

    #[test]
    fn threads_build_the_serial_trees_bit_for_bit() {
        // Odd lengths split unevenly down to the last leaf; the first layer's
        // sized root is split here before the threads share it out.
        for n in [4_097, 9_001] {
            let shapes = mixed_shapes(n, u64::from(n));
            let cell = PhysCellDef::new_unindexed("mixed", shapes.clone(), Vec::new());
            let serial = ShapeIndex::build(&cell, 1);
            assert!(serial.roots.len() >= 7, "{:?}", serial.roots);
            for budget in 2..=4 {
                let par = ShapeIndex::build(&cell, budget);
                assert_eq!(par.roots, serial.roots, "{n} on {budget}");
                assert_eq!(bits(&par.tree), bits(&serial.tree), "{n} on {budget}");
            }
            // One root, as a cell's references are indexed.
            let boxes: Vec<Aabb> = shapes.iter().map(PhysShape::bbox).collect();
            let mut one = FlatBvh::default();
            assert_eq!(one.add_tree_on(0..n, &boxes, 1), 0);
            for budget in 2..=4 {
                let mut t = FlatBvh::default();
                assert_eq!(t.add_tree_on(0..n, &boxes, budget), 0);
                assert_eq!(bits(&t), bits(&one), "{n} refs on {budget}");
            }
        }
    }

    #[test]
    fn cells_indexed_together_match_one_by_one() {
        let place = |i: u32| {
            let o = Point::new(f64::from(i % 97) * 3.0, f64::from(i / 97) * 3.0);
            CellRef {
                cell_idx: 0,
                comp_id: None,
                origin: o,
                angle_deg: 0.0,
                reflect_x: false,
                mag: 1.0,
                array: None,
                parent_bbox: Aabb::new(o.x, o.y, o.x + 2.0, o.y + 2.0),
            }
        };
        // Many small cells past `PAR_CELLS` together, and cells past
        // `PAR_ITEMS` shapes or references on their own.
        let mut cells: Vec<PhysCellDef> = (0..40)
            .map(|i| {
                PhysCellDef::new_unindexed("c", mixed_shapes(300, i), (0..70).map(place).collect())
            })
            .collect();
        cells.push(PhysCellDef::new_unindexed(
            "shapes",
            mixed_shapes(5_000, 99),
            vec![],
        ));
        cells.push(PhysCellDef::new_unindexed(
            "refs",
            vec![],
            (0..5_000).map(place).collect(),
        ));
        let mut serial = cells.clone();
        build_indexes(&mut serial, 1);
        for budget in 2..=4 {
            let mut par = cells.clone();
            build_indexes(&mut par, budget);
            for (a, b) in par.iter().zip(&serial) {
                assert_eq!(a.shape_tree.roots, b.shape_tree.roots);
                assert_eq!(bits(&a.shape_tree.tree), bits(&b.shape_tree.tree));
                assert_eq!(bits(&a.ref_tree), bits(&b.ref_tree));
                assert_eq!(a.shape_tree.size(), a.shape_count());
                assert_eq!(a.ref_tree.is_empty(), a.ref_count() <= REF_TREE_MIN);
            }
        }
    }
}
