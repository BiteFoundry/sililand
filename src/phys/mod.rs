//! Physical IC layout model (GDSII / DEF / LEF), PDK layer presets,
//! hierarchical BVH/LOD viewport queries, and RTL cross-probing.

pub mod cross_probe;
pub mod def_lef;
pub mod drc;
pub mod flow;
pub mod gds;
pub mod hier;
pub mod oasis;
pub mod pdk;
pub mod spef;
pub mod techmap;

use smol_str::SmolStr;

use crate::scene::{Aabb, Anchor, Layer, LayerId, Point};

pub use cross_probe::CrossProbeMap;
pub use def_lef::{
    LefLibrary, load_def, load_def_unindexed, load_def_unindexed_with_stack, load_def_with_stack,
    load_lef,
};
pub use drc::{DrcGeom, DrcReport, DrcRule, DrcViolation, load_drc, parse_drc};
pub use flow::{
    FlowConfig, FlowEvent, FlowHandle, FlowLog, FlowRun, FlowSnapshot, FlowStage, FlowTool,
    SharedLog,
};
pub use gds::{load_gds, load_gds_unindexed, load_gds_unindexed_with_stack, load_gds_with_stack};
pub use oasis::{
    load_oasis, load_oasis_unindexed, load_oasis_unindexed_with_stack, load_oasis_with_stack,
};
pub use pdk::{PdkPreset, PdkStack};
pub use spef::{NetParasitics, SpefSummary, load_spef};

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
}

#[derive(Debug, Clone, PartialEq)]
pub struct PhysLabel {
    pub pos: Point,
    pub text: SmolStr,
    pub anchor: Anchor,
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

const ORIGIN: Point = Point::new(0.0, 0.0);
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
    pub fn build_index(&mut self) {
        self.shape_tree = ShapeIndex::build(&self.shapes);
        self.ref_tree = FlatBvh::default();
        if self.refs.len() > REF_TREE_MIN {
            let boxes: Vec<Aabb> = self.refs.iter().map(|r| r.parent_bbox).collect();
            self.ref_tree.add_tree(0..boxes.len() as u32, &boxes);
        }
    }
}

/// How the viewport LOD treats a shape: by its size, as a via marker of
/// fixed size, or never (labels).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShapeKind {
    Sized,
    Via,
    Label,
}

impl ShapeKind {
    fn of(geom: &PhysGeom) -> Self {
        match geom {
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

    fn build(shapes: &[PhysShape]) -> Self {
        let boxes: Vec<Aabb> = shapes.iter().map(PhysShape::bbox).collect();
        let mut groups: Vec<(LayerId, ShapeKind, Vec<u32>)> = Vec::new();
        for (i, s) in shapes.iter().enumerate() {
            let key = (s.layer, ShapeKind::of(&s.geom));
            let g = match groups.iter().rposition(|g| (g.0, g.1) == key) {
                Some(g) => g,
                None => {
                    groups.push((key.0, key.1, Vec::new()));
                    groups.len() - 1
                }
            };
            groups[g].2.push(i as u32);
        }
        let mut tree = FlatBvh::default();
        tree.indices.reserve_exact(shapes.len());
        let roots = groups
            .into_iter()
            .map(|(layer, kind, items)| (layer, kind, tree.add_tree(items, &boxes)))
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
    bbox: Aabb,
    /// Largest width or height of an item below, in `f64` as the
    /// per-shape LOD test computes it.
    max_extent: f64,
    /// Leaf: first position in `indices`; inner node: its second child
    /// (the first one follows the node).
    start: u32,
    /// Items in a leaf; 0 for an inner node.
    count: u32,
}

impl FlatBvh {
    pub(crate) fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Adds a tree over `items` (positions in `boxes`) and returns its root node.
    pub(crate) fn add_tree(&mut self, items: impl IntoIterator<Item = u32>, boxes: &[Aabb]) -> u32 {
        let lo = self.indices.len();
        self.indices.extend(items);
        self.node(lo, self.indices.len(), boxes)
    }

    /// Splits at the median centre along the longer side; equal centres keep
    /// their original order, and so does each leaf.
    fn node(&mut self, lo: usize, hi: usize, boxes: &[Aabb]) -> u32 {
        let items = &mut self.indices[lo..hi];
        let mut bbox = boxes[items[0] as usize];
        let mut max_extent = 0.0_f64;
        for &i in items.iter() {
            let b = boxes[i as usize];
            bbox = bbox.union(b);
            max_extent = max_extent.max(b.width().max(b.height()));
        }
        let at = self.nodes.len();
        self.nodes.push(BvhNode {
            bbox,
            max_extent,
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
        self.node(lo, lo + mid, boxes);
        let second = self.node(lo + mid, hi, boxes);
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
        let n = self.nodes[root as usize];
        if !n.bbox.intersects(view) || !big(n.max_extent) {
            return;
        }
        if n.count == 0 {
            self.query(root + 1, view, big, item);
            self.query(n.start, view, big, item);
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
}

impl PhysicalLayout {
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
