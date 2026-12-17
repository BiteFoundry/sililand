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

use std::sync::{Arc, Mutex};

use foldhash::{HashMap, HashMapExt};
use sililand_scene::{Aabb, Anchor, Layer, LayerId, Point};
use smol_str::SmolStr;

pub use congestion::{
    CONGESTION_MAX_DIM, CongestionMap, GCell, apply_congestion_overlay,
    apply_congestion_overlay_clean,
};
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
/// Items a BVH build needs before it shares its subtrees among threads.
const PAR_ITEMS: usize = 4_096;
/// Shapes and references the smaller cells need together before they are
/// indexed on several threads.
const PAR_CELLS: usize = 8_192;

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
        self.build_index_on(sililand_core::worker_budget(), &[]);
    }

    /// `build_index` on up to `budget` threads. A reference to a cell
    /// `empty` marks stays out of `ref_tree`: it draws nothing, so no box
    /// over a cluster of placements may reach out to it.
    fn build_index_on(&mut self, budget: usize, empty: &[bool]) {
        self.shape_tree = ShapeIndex::build(&self.shapes, budget);
        self.ref_tree = FlatBvh::default();
        let placed = |&i: &u32| empty.get(self.refs[i as usize].cell_idx) != Some(&true);
        if let Ok(n) = u32::try_from(self.refs.len())
            && self.refs.len() > REF_TREE_MIN
            && (0..n).any(|i| placed(&i))
        {
            let boxes: Vec<Aabb> = self.refs.iter().map(|r| r.parent_bbox).collect();
            self.ref_tree
                .add_tree_on((0..n).filter(placed), &boxes, budget);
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
    let (big, small): (Vec<_>, Vec<_>) = cells
        .iter_mut()
        .partition(|c| c.shapes.len().max(c.refs.len()) >= PAR_ITEMS);
    for c in big {
        c.build_index_on(budget, &empty);
    }
    let items: usize = small.iter().map(|c| c.shapes.len() + c.refs.len()).sum();
    let budget = if items >= PAR_CELLS { budget } else { 1 };
    run_on(small, budget, |c| c.build_index_on(1, &empty));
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
    fn build(shapes: &[PhysShape], budget: usize) -> Self {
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
        let mut lens: Vec<usize> = Vec::new();
        let mut group = Vec::with_capacity(shapes.len());
        for s in shapes {
            let key = (s.layer, ShapeKind::of(&s.geom));
            let g = *slots.entry(key).or_insert_with(|| {
                keys.push(key);
                lens.push(0);
                (keys.len() - 1) as u32
            });
            lens[g as usize] += 1;
            group.push(g);
        }
        let mut next = Vec::with_capacity(lens.len());
        let mut end = 0;
        for &n in &lens {
            next.push(end);
            end += n;
        }
        let mut tree = FlatBvh {
            nodes: Vec::new(),
            indices: vec![0; shapes.len()],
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
            let serial = ShapeIndex::build(&shapes, 1);
            assert!(serial.roots.len() >= 7, "{:?}", serial.roots);
            for budget in 2..=4 {
                let par = ShapeIndex::build(&shapes, budget);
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
                assert_eq!(a.shape_tree.size(), a.shapes.len());
                assert_eq!(a.ref_tree.is_empty(), a.refs.len() <= REF_TREE_MIN);
            }
        }
    }
}
