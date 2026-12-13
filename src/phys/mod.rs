//! Physical IC layout model (GDSII / DEF / LEF), PDK layer presets,
//! hierarchical R-tree/LOD viewport queries, and RTL cross-probing.

pub mod cross_probe;
pub mod def_lef;
pub mod flow;
pub mod gds;
pub mod hier;
pub mod pdk;

use rstar::{AABB, RTree, RTreeObject};
use smol_str::SmolStr;

use crate::scene::{Aabb, Anchor, Layer, LayerId, Point};

pub use cross_probe::CrossProbeMap;
pub use def_lef::{LefLibrary, load_def, load_def_unindexed, load_lef};
pub use flow::{
    FlowConfig, FlowEvent, FlowHandle, FlowLog, FlowRun, FlowSnapshot, FlowStage, FlowTool,
    SharedLog,
};
pub use gds::{load_gds, load_gds_unindexed};
pub use pdk::{PdkPreset, PdkStack};

/// Reference from a physical shape back to a DEF/GDS component or net.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PhysRef {
    Component(u32),
    Net(u32),
}

/// Physical geometry in authentic chip coordinates (`+Y` up, micrometers).
#[derive(Debug, Clone, PartialEq)]
pub enum PhysGeom {
    Rect(Aabb),
    Polygon(Vec<Point>),
    Via(Point),
    Label {
        pos: Point,
        text: SmolStr,
        anchor: Anchor,
    },
}

impl PhysGeom {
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
            PhysGeom::Label { pos, .. } => Aabb::from_point(*pos),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PhysShape {
    pub layer: LayerId,
    pub ref_id: Option<PhysRef>,
    pub geom: PhysGeom,
    pub bbox: Aabb,
}

/// R*-tree entry referencing a shape inside a `PhysCellDef::shapes` slice.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IndexedShape {
    pub index: usize,
    pub bbox: Aabb,
}

impl RTreeObject for IndexedShape {
    type Envelope = AABB<[f64; 2]>;

    fn envelope(&self) -> Self::Envelope {
        AABB::from_corners(
            [self.bbox.min_x, self.bbox.min_y],
            [self.bbox.max_x, self.bbox.max_y],
        )
    }
}

/// Lazy `SREF` / `AREF` reference inside a cell definition.
/// All transform parameters live in authentic chip coordinates (`+Y` up, μm).
#[derive(Debug, Clone, PartialEq)]
pub struct CellRef {
    pub cell_idx: usize,
    pub inst_name: Option<SmolStr>,
    pub comp_id: Option<u32>,
    pub origin: Point,
    pub angle_deg: f64,
    pub reflect_x: bool,
    pub mag: f64,
    pub cols: u32,
    pub rows: u32,
    pub col_step: Point,
    pub row_step: Point,
    /// Bounding box in the parent cell's local chip coordinate frame.
    pub parent_bbox: Aabb,
}

#[derive(Debug, Clone)]
pub struct PhysCellDef {
    pub name: SmolStr,
    pub local_bbox: Aabb,
    pub shapes: Vec<PhysShape>,
    pub shape_tree: RTree<IndexedShape>,
    pub refs: Vec<CellRef>,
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
        Self::assemble(name, shapes, refs, |_| true)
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
            .map(|s| s.bbox)
            .chain(refs.iter().filter(|r| bounded(r)).map(|r| r.parent_bbox))
            .reduce(Aabb::union);
        Self {
            name: name.into(),
            local_bbox: local_bbox.unwrap_or(Aabb::new(0.0, 0.0, 0.0, 0.0)),
            shapes,
            shape_tree: RTree::new(),
            refs,
        }
    }

    /// Bulk-loads `shape_tree` from `shapes`.
    pub fn build_index(&mut self) {
        let indexed = self
            .shapes
            .iter()
            .enumerate()
            .map(|(index, s)| IndexedShape {
                index,
                bbox: s.bbox,
            })
            .collect();
        self.shape_tree = RTree::bulk_load(indexed);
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
