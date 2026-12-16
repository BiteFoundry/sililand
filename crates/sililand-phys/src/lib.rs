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
pub mod techmap;

use std::sync::Arc;

use foldhash::{HashMap, HashMapExt};
use sililand_scene::{Aabb, Anchor, Layer, LayerId, Point};
use smol_str::SmolStr;

pub use congestion::{CONGESTION_MAX_DIM, CongestionMap, GCell, apply_congestion_overlay};
pub use cross_probe::CrossProbeMap;
pub use cross_section::{
    CrossSection, CrossSpan, StackLayer, StackRole, VIA_HALF_UM, classify_stack,
};
pub use def_lef::{
    LefLibrary, load_def, load_def_unindexed, load_def_unindexed_with_stack, load_def_with_stack,
    load_lef, parse_def_with_stack, parse_lef_str,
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

#[derive(Debug, Clone)]
pub struct PhysCellDef {
    pub name: SmolStr,
    pub local_bbox: Aabb,
    pub shapes: Vec<PhysShape>,
    pub shape_tree: ShapeIndex,
    pub refs: Vec<CellRef>,
    /// `refs` by `parent_bbox`, built only past `REF_TREE_MIN` references.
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
    /// export; `build_index` fills it for viewport queries.
    pub fn new_unindexed(
        name: impl Into<SmolStr>,
        shapes: Vec<PhysShape>,
        refs: Vec<CellRef>,
    ) -> Self {
        let mut cell = Self::assemble(name, shapes, refs, |_| true);
        cell.has_geometry = if !cell.shapes.is_empty() {
            Some(true)
        } else if cell.refs.is_empty() {
            Some(false)
        } else {
            None
        };
        cell
    }

    /// `new_unindexed` where `bounded(r)` tells whether reference `r` places
    /// anything: a reference to an empty cell keeps its place in `refs` but
    /// does not stretch `local_bbox` toward its placement.
    pub(crate) fn assemble(
        name: impl Into<SmolStr>,
        shapes: Vec<PhysShape>,
        refs: Vec<CellRef>,
        bounded: impl Fn(&CellRef) -> bool,
    ) -> Self {
        let local_bbox = shapes
            .iter()
            .map(PhysShape::bbox)
            .chain(refs.iter().filter(|r| bounded(r)).map(|r| r.parent_bbox))
            .reduce(Aabb::union);
        let has_geometry = Some(local_bbox.is_some());
        Self {
            name: name.into(),
            local_bbox: local_bbox.unwrap_or(Aabb::new(0.0, 0.0, 0.0, 0.0)),
            shapes,
            shape_tree: ShapeIndex::default(),
            refs,
            ref_tree: FlatBvh::default(),
            has_geometry,
        }
    }

    /// Builds `shape_tree` from `shapes`, and `ref_tree` for a cell with many references.
    /// A list too long for `u32` positions is left unindexed and scanned.
    pub fn build_index(&mut self) {
        self.shape_tree = ShapeIndex::build(&self.shapes);
        self.ref_tree = FlatBvh::default();
        if let Ok(n) = u32::try_from(self.refs.len())
            && self.refs.len() > REF_TREE_MIN
        {
            let boxes: Vec<Aabb> = self.refs.iter().map(|r| r.parent_bbox).collect();
            self.ref_tree.add_tree(0..n, &boxes);
        }
    }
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
    /// group's run of `indices`, in `shapes` order.
    fn build(shapes: &[PhysShape]) -> Self {
        if u32::try_from(shapes.len()).is_err() {
            return Self::default();
        }
        // The f64 boxes give the split centres, extents and ties; nodes keep `Aabb32`.
        let boxes: Vec<Aabb> = shapes.iter().map(PhysShape::bbox).collect();
        // A repetition splits and meets views by its whole box, but is seen
        // at the size of one element.
        let extent = |i: u32| match &shapes[i as usize].geom {
            PhysGeom::Repeated(r) => side(r.geom.bbox()),
            _ => side(boxes[i as usize]),
        };
        let mut slots: HashMap<(LayerId, ShapeKind), u32> = HashMap::new();
        let mut keys: Vec<(LayerId, ShapeKind)> = Vec::new();
        let mut ends: Vec<usize> = Vec::new();
        let mut group = Vec::with_capacity(shapes.len());
        for s in shapes {
            let key = (s.layer, ShapeKind::of(&s.geom));
            let g = *slots.entry(key).or_insert_with(|| {
                keys.push(key);
                ends.push(0);
                (keys.len() - 1) as u32
            });
            ends[g as usize] += 1;
            group.push(g);
        }
        let mut next = Vec::with_capacity(ends.len());
        let mut end = 0;
        for e in &mut ends {
            next.push(end);
            end += *e;
            *e = end;
        }
        let mut tree = FlatBvh {
            nodes: Vec::with_capacity(keys.len() + shapes.len() / (LEAF_MAX / 4)),
            indices: vec![0; shapes.len()],
        };
        for (i, g) in group.into_iter().enumerate() {
            let at = &mut next[g as usize];
            tree.indices[*at] = i as u32;
            *at += 1;
        }
        let mut lo = 0;
        let roots = keys
            .into_iter()
            .zip(ends)
            .map(|((layer, kind), hi)| {
                let root = tree.node(lo, hi, &boxes, &extent);
                lo = hi;
                (layer, kind, root)
            })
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

#[derive(Debug, Clone, Copy)]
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
#[derive(Debug, Clone, Copy)]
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

impl FlatBvh {
    pub(crate) fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Adds a tree over `items` (positions in `boxes`) and returns its root node.
    pub(crate) fn add_tree(&mut self, items: impl IntoIterator<Item = u32>, boxes: &[Aabb]) -> u32 {
        let lo = self.indices.len();
        self.indices.extend(items);
        self.node(lo, self.indices.len(), boxes, &|i| side(boxes[i as usize]))
    }

    /// Splits at the median centre along the longer side; equal centres keep
    /// their original order, and so does each leaf.
    fn node(&mut self, lo: usize, hi: usize, boxes: &[Aabb], extent: &impl Fn(u32) -> f64) -> u32 {
        let items = &mut self.indices[lo..hi];
        let mut bbox = boxes[items[0] as usize];
        let mut max_extent = 0.0_f64;
        for &i in items.iter() {
            bbox = bbox.union(boxes[i as usize]);
            max_extent = max_extent.max(extent(i));
        }
        let at = self.nodes.len();
        self.nodes.push(BvhNode {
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
        self.node(lo, lo + mid, boxes, extent);
        let second = self.node(lo + mid, hi, boxes, extent);
        self.nodes[at].start = second;
        self.nodes[at].count = 0;
        at as u32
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
    pub components: Vec<PhysComponentMeta>,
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

    /// Component `id`: its index when ids are dense, a search when they are not.
    pub fn component(&self, id: u32) -> Option<&PhysComponentMeta> {
        self.components
            .get(id as usize)
            .filter(|c| c.id == id)
            .or_else(|| self.components.iter().find(|c| c.id == id))
    }

    /// Net `id`: its index when ids are dense, a search when they are not.
    pub fn net(&self, id: u32) -> Option<&PhysNetMeta> {
        self.nets
            .get(id as usize)
            .filter(|n| n.id == id)
            .or_else(|| self.nets.iter().find(|n| n.id == id))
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
        let rad = angle_deg.to_radians();
        let (sin, cos) = rad.sin_cos();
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
}
