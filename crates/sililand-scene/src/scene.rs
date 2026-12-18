use std::sync::Arc;

use smol_str::SmolStr;

use crate::die_map::DieMap;
use sililand_core::ir::{DesignRef, GateKind, ModuleId};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl Aabb {
    pub const fn new(min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> Self {
        Self {
            min_x,
            min_y,
            max_x,
            max_y,
        }
    }

    pub const fn from_point(p: Point) -> Self {
        Self::new(p.x, p.y, p.x, p.y)
    }

    pub fn width(self) -> f64 {
        (self.max_x - self.min_x).max(0.0)
    }

    pub fn height(self) -> f64 {
        (self.max_y - self.min_y).max(0.0)
    }

    pub fn center(self) -> Point {
        Point::new(
            (self.min_x + self.max_x) * 0.5,
            (self.min_y + self.max_y) * 0.5,
        )
    }

    pub fn intersects(self, other: Aabb) -> bool {
        self.min_x <= other.max_x
            && self.max_x >= other.min_x
            && self.min_y <= other.max_y
            && self.max_y >= other.min_y
    }

    pub fn contains(self, p: Point) -> bool {
        p.x >= self.min_x && p.x <= self.max_x && p.y >= self.min_y && p.y <= self.max_y
    }

    pub fn expand(self, margin: f64) -> Self {
        Self::new(
            self.min_x - margin,
            self.min_y - margin,
            self.max_x + margin,
            self.max_y + margin,
        )
    }

    pub fn union(self, other: Aabb) -> Self {
        Self::new(
            self.min_x.min(other.min_x),
            self.min_y.min(other.min_y),
            self.max_x.max(other.max_x),
            self.max_y.max(other.max_y),
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn with_opacity(self, opacity: u8) -> Self {
        let a = ((self.a as u16 * opacity as u16) / 255) as u8;
        Self { a, ..self }
    }

    pub const fn blend_over(self, bg: Rgba) -> Rgba {
        let a = self.a as u16;
        let inv = 255 - a;
        Rgba::rgb(
            ((self.r as u16 * a + bg.r as u16 * inv) / 255) as u8,
            ((self.g as u16 * a + bg.g as u16 * inv) / 255) as u8,
            ((self.b as u16 * a + bg.b as u16 * inv) / 255) as u8,
        )
    }

    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}

/// Maps a percentile RC rank (`0.0..=100.0`) to a 4-tier heatmap colour
/// (cool blue -> teal -> amber -> hot red).
pub fn rc_heat_color(rank_pct: f32) -> Rgba {
    if rank_pct >= 85.0 {
        Rgba::rgb(255, 72, 66)
    } else if rank_pct >= 60.0 {
        Rgba::rgb(255, 178, 56)
    } else if rank_pct >= 30.0 {
        Rgba::rgb(72, 212, 168)
    } else {
        Rgba::rgb(82, 156, 255)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LayerId(pub u32);

impl LayerId {
    pub const BLOCKS: LayerId = LayerId(0);
    pub const BUSES: LayerId = LayerId(1);
    pub const WIRES: LayerId = LayerId(2);
    pub const PORTS: LayerId = LayerId(3);
    pub const LABELS: LayerId = LayerId(4);

    // Analysis overlays (disjoint from schematic 0..=4, P&R 10..=18, physical 100+)
    pub const TIMING_PATH: LayerId = LayerId(5);
    pub const CLOCK_TREE: LayerId = LayerId(6);
    pub const PARASITIC_RC: LayerId = LayerId(7);
    pub const DRC_MARKERS: LayerId = LayerId(8);
    pub const LOGIC_CONE: LayerId = LayerId(9);
    pub const WAVEFORM: LayerId = LayerId(20);
    pub const PHYS_CONGESTION: LayerId = LayerId(21);
    pub const ACTIVITY_POWER: LayerId = LayerId(22);
    pub const CLOCK_SKEW: LayerId = LayerId(23);
    pub const SPICE_CUT: LayerId = LayerId(24);

    // P&R physical layout layers (disjoint from schematic IDs 0..=4)
    pub const DIE: LayerId = LayerId(10);
    pub const STD_CELLS: LayerId = LayerId(11);
    pub const CONGESTION: LayerId = LayerId(12);
    pub const METAL1: LayerId = LayerId(13);
    pub const METAL2: LayerId = LayerId(14);
    pub const METAL3: LayerId = LayerId(15);
    pub const VIAS: LayerId = LayerId(16);
    pub const PINS: LayerId = LayerId(17);
    pub const PNR_LABELS: LayerId = LayerId(18);

    // Physical layout layers (GDSII / DEF, disjoint from schematic 0..=4 and P&R 10..=18)
    pub const PHYS_BASE: LayerId = LayerId(100);

    pub fn index(self) -> usize {
        self.0 as usize
    }

    pub fn is_pnr(self) -> bool {
        self.0 >= Self::DIE.0 && self.0 <= Self::PNR_LABELS.0
    }

    pub fn is_physical(self) -> bool {
        self.0 >= Self::PHYS_BASE.0
    }

    pub fn is_layout(self) -> bool {
        self.is_pnr() || self.is_physical()
    }

    pub fn is_overlay(self) -> bool {
        matches!(self.0, 5..=9 | 20..=24)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layer {
    pub id: LayerId,
    pub name: SmolStr,
    pub z_order: i32,
    pub visible: bool,
    pub color: Rgba,
    pub opacity: u8,
}

impl Layer {
    pub fn timing_path(visible: bool) -> Self {
        Self {
            id: LayerId::TIMING_PATH,
            name: SmolStr::new_static("TimingPath"),
            z_order: 950,
            visible,
            color: Rgba::rgb(255, 85, 85),
            opacity: 255,
        }
    }

    pub fn clock_tree(visible: bool) -> Self {
        Self {
            id: LayerId::CLOCK_TREE,
            name: SmolStr::new_static("ClockTree"),
            z_order: 900,
            visible,
            color: Rgba::rgb(80, 210, 255),
            opacity: 255,
        }
    }

    pub fn waveform(visible: bool) -> Self {
        Self {
            id: LayerId::WAVEFORM,
            name: SmolStr::new_static("Waveform"),
            z_order: 920,
            visible,
            color: Rgba::rgb(74, 222, 128),
            opacity: 255,
        }
    }

    pub fn phys_congestion(visible: bool) -> Self {
        Self {
            id: LayerId::PHYS_CONGESTION,
            name: SmolStr::new_static("Congestion"),
            z_order: 820,
            visible,
            color: Rgba::rgb(255, 165, 64),
            opacity: 160,
        }
    }

    pub fn activity_power(visible: bool) -> Self {
        Self {
            id: LayerId::ACTIVITY_POWER,
            name: SmolStr::new_static("ActivityPower"),
            z_order: 860,
            visible,
            color: Rgba::rgb(249, 115, 22),
            opacity: 230,
        }
    }

    pub fn clock_skew(visible: bool) -> Self {
        Self {
            id: LayerId::CLOCK_SKEW,
            name: SmolStr::new_static("ClockSkew"),
            z_order: 915,
            visible,
            color: Rgba::rgb(56, 189, 248),
            opacity: 255,
        }
    }

    pub fn spice_cut(visible: bool) -> Self {
        Self {
            id: LayerId::SPICE_CUT,
            name: SmolStr::new_static("SpiceCut"),
            z_order: 940,
            visible,
            color: Rgba::rgb(255, 127, 80),
            opacity: 255,
        }
    }

    pub fn default_schematic_layers() -> Vec<Layer> {
        vec![
            Layer {
                id: LayerId::BLOCKS,
                name: SmolStr::new_static("Blocks"),
                z_order: 10,
                visible: true,
                color: Rgba::rgb(120, 190, 255),
                opacity: 255,
            },
            Layer {
                id: LayerId::BUSES,
                name: SmolStr::new_static("Buses"),
                z_order: 20,
                visible: true,
                color: Rgba::rgb(250, 200, 90),
                opacity: 255,
            },
            Layer {
                id: LayerId::WIRES,
                name: SmolStr::new_static("Wires"),
                z_order: 30,
                visible: true,
                color: Rgba::rgb(140, 220, 160),
                opacity: 255,
            },
            Layer {
                id: LayerId::PORTS,
                name: SmolStr::new_static("Ports"),
                z_order: 40,
                visible: true,
                color: Rgba::rgb(240, 140, 210),
                opacity: 255,
            },
            Layer {
                id: LayerId::LABELS,
                name: SmolStr::new_static("Labels"),
                z_order: 50,
                visible: true,
                color: Rgba::rgb(230, 235, 245),
                opacity: 255,
            },
        ]
    }

    pub fn default_pnr_layers() -> Vec<Layer> {
        vec![
            Layer {
                id: LayerId::DIE,
                name: SmolStr::new_static("Die"),
                z_order: 5,
                visible: true,
                color: Rgba::rgb(110, 118, 136),
                opacity: 255,
            },
            Layer {
                id: LayerId::STD_CELLS,
                name: SmolStr::new_static("StdCells"),
                z_order: 10,
                visible: true,
                color: Rgba::rgb(110, 168, 254),
                opacity: 255,
            },
            Layer {
                id: LayerId::CONGESTION,
                name: SmolStr::new_static("Congestion"),
                z_order: 15,
                visible: false,
                color: Rgba::rgb(255, 160, 60),
                opacity: 255,
            },
            Layer {
                id: LayerId::METAL1,
                name: SmolStr::new_static("Metal1"),
                z_order: 20,
                visible: true,
                color: Rgba::rgb(78, 168, 222),
                opacity: 255,
            },
            Layer {
                id: LayerId::METAL2,
                name: SmolStr::new_static("Metal2"),
                z_order: 30,
                visible: true,
                color: Rgba::rgb(255, 107, 107),
                opacity: 255,
            },
            Layer {
                id: LayerId::METAL3,
                name: SmolStr::new_static("Metal3"),
                z_order: 40,
                visible: true,
                color: Rgba::rgb(81, 207, 102),
                opacity: 255,
            },
            Layer {
                id: LayerId::VIAS,
                name: SmolStr::new_static("Vias"),
                z_order: 50,
                visible: true,
                color: Rgba::rgb(255, 212, 59),
                opacity: 255,
            },
            Layer {
                id: LayerId::PINS,
                name: SmolStr::new_static("Pins"),
                z_order: 60,
                visible: true,
                color: Rgba::rgb(240, 140, 210),
                opacity: 255,
            },
            Layer {
                id: LayerId::PNR_LABELS,
                name: SmolStr::new_static("Labels"),
                z_order: 70,
                visible: true,
                color: Rgba::rgb(230, 235, 245),
                opacity: 255,
            },
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkerKind {
    Junction,
    ArrowRight,
    ArrowLeft,
    PortIn,
    PortOut,
    PortInOut,
    Via,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SymbolData {
    pub min: Point,
    pub max: Point,
    pub kind: GateKind,
    pub pin_ys_left: Vec<f64>,
    pub pin_ys_right: Vec<f64>,
    pub stroke: Rgba,
    pub fill: Option<Rgba>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Primitive {
    Rect {
        min: Point,
        max: Point,
        fill: Option<Rgba>,
        stroke: Rgba,
        double_border: bool,
    },
    Polygon {
        points: Vec<Point>,
        fill: Option<Rgba>,
        stroke: Rgba,
    },
    Polyline {
        points: Vec<Point>,
        is_bus: bool,
        stroke: Rgba,
    },
    Marker {
        pos: Point,
        kind: MarkerKind,
        color: Rgba,
    },
    Label {
        pos: Point,
        text: SmolStr,
        anchor: Anchor,
        color: Rgba,
    },
    Symbol(Box<SymbolData>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct SceneItem {
    pub layer: LayerId,
    pub design_ref: Option<DesignRef>,
    pub primitive: Primitive,
}

impl SceneItem {
    /// [`SceneItem::try_bounds`], with an empty path at the origin.
    pub fn bounds(&self) -> Aabb {
        self.try_bounds().unwrap_or(Aabb::new(0.0, 0.0, 0.0, 0.0))
    }

    /// The item's extent; `None` for a polyline or polygon without points.
    pub fn try_bounds(&self) -> Option<Aabb> {
        Some(match &self.primitive {
            Primitive::Rect { min, max, .. } => Aabb::new(
                min.x.min(max.x),
                min.y.min(max.y),
                min.x.max(max.x),
                min.y.max(max.y),
            ),
            Primitive::Symbol(sym) => Aabb::new(
                sym.min.x.min(sym.max.x),
                sym.min.y.min(sym.max.y),
                sym.min.x.max(sym.max.x),
                sym.min.y.max(sym.max.y),
            ),
            Primitive::Polyline { points, .. } | Primitive::Polygon { points, .. } => {
                let first = points.first().copied()?;
                points
                    .iter()
                    .copied()
                    .fold(Aabb::from_point(first), |acc, p| {
                        acc.union(Aabb::from_point(p))
                    })
            }
            Primitive::Marker { pos, .. } => Aabb::from_point(*pos),
            Primitive::Label {
                pos, text, anchor, ..
            } => {
                let len = text.chars().count() as f64;
                let (min_x, max_x) = match anchor {
                    Anchor::Left => (pos.x, pos.x + len),
                    Anchor::Center => (pos.x - len * 0.5, pos.x + len * 0.5),
                    Anchor::Right => (pos.x - len, pos.x),
                };
                Aabb::new(min_x, pos.y, max_x, pos.y + 1.0)
            }
        })
    }

    pub fn hits(&self, world: Point, tolerance: f64) -> bool {
        match &self.primitive {
            Primitive::Rect { min, max, .. } => Aabb::new(
                min.x.min(max.x),
                min.y.min(max.y),
                min.x.max(max.x),
                min.y.max(max.y),
            )
            .contains(world),
            Primitive::Symbol(sym) => Aabb::new(
                sym.min.x.min(sym.max.x),
                sym.min.y.min(sym.max.y),
                sym.min.x.max(sym.max.x),
                sym.min.y.max(sym.max.y),
            )
            .contains(world),
            Primitive::Polygon { points, .. } => {
                point_in_polygon(world, points) || polygon_edges_within(world, points, tolerance)
            }
            Primitive::Polyline { points, .. } => points
                .windows(2)
                .any(|seg| point_to_segment_dist(world, seg[0], seg[1]) <= tolerance),
            Primitive::Marker { pos, .. } => {
                ((world.x - pos.x).powi(2) + (world.y - pos.y).powi(2)).sqrt() <= tolerance
            }
            Primitive::Label { .. } => self.bounds().expand(tolerance * 0.5).contains(world),
        }
    }

    /// `self.bounds().intersects(view)`, decided early by a path vertex inside
    /// `view` or by a label's row.
    pub fn intersects_aabb(&self, view: Aabb) -> bool {
        match &self.primitive {
            Primitive::Marker { pos, .. } => view.contains(*pos),
            Primitive::Label { pos, .. } => {
                pos.y <= view.max_y && pos.y + 1.0 >= view.min_y && self.bounds().intersects(view)
            }
            Primitive::Polyline { points, .. } | Primitive::Polygon { points, .. }
                if !points.is_empty() =>
            {
                let mut acc = Aabb::from_point(points[0]);
                for &p in points {
                    if view.contains(p) {
                        return true;
                    }
                    acc = acc.union(Aabb::from_point(p));
                }
                acc.intersects(view)
            }
            _ => self.bounds().intersects(view),
        }
    }
}

fn point_to_segment_dist(p: Point, a: Point, b: Point) -> f64 {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len_sq = dx * dx + dy * dy;
    if len_sq == 0.0 {
        return ((p.x - a.x).powi(2) + (p.y - a.y).powi(2)).sqrt();
    }
    let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / len_sq).clamp(0.0, 1.0);
    let proj_x = a.x + t * dx;
    let proj_y = a.y + t * dy;
    ((p.x - proj_x).powi(2) + (p.y - proj_y).powi(2)).sqrt()
}

fn point_in_polygon(p: Point, pts: &[Point]) -> bool {
    if pts.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = pts.len() - 1;
    for i in 0..pts.len() {
        let a = pts[i];
        let b = pts[j];
        if ((a.y > p.y) != (b.y > p.y)) && (p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x) {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn polygon_edges_within(p: Point, pts: &[Point], tol: f64) -> bool {
    if pts.len() < 2 {
        return false;
    }
    for i in 0..pts.len() {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        if point_to_segment_dist(p, a, b) <= tol {
            return true;
        }
    }
    false
}

#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    pub module_id: ModuleId,
    pub title: SmolStr,
    pub layers: Vec<Layer>,
    pub items: Vec<SceneItem>,
    pub bounds: Aabb,
    /// When true (GDSII/DEF physical layouts), SVG export uses isotropic 1:1 μm
    /// scaling without schematic 10×20 cell distortion or half-cell offset.
    pub isotropic_svg: bool,
    /// Shared optical die map for zoomed-out physical chip rendering (`None` on schematics/P&R).
    pub die_map: Option<Arc<DieMap>>,
}

impl Scene {
    #[doc(hidden)]
    pub fn empty() -> Self {
        Self {
            module_id: ModuleId(0),
            title: SmolStr::new_static(""),
            layers: Vec::new(),
            items: Vec::new(),
            bounds: Aabb::new(0.0, 0.0, 0.0, 0.0),
            isotropic_svg: false,
            die_map: None,
        }
    }

    pub fn new(module_id: ModuleId, title: impl Into<SmolStr>) -> Self {
        Self {
            module_id,
            title: title.into(),
            layers: Layer::default_schematic_layers(),
            ..Self::empty()
        }
    }

    /// Appends `item`; `bounds` grows to cover it unless it is an empty path.
    pub fn push(&mut self, item: SceneItem) {
        if let Some(b) = item.try_bounds() {
            // Until an item with bounds arrives, `bounds` is the initial box.
            let empty = |i: &SceneItem| match &i.primitive {
                Primitive::Polyline { points, .. } | Primitive::Polygon { points, .. } => {
                    points.is_empty()
                }
                _ => false,
            };
            let first = self.items.iter().all(empty);
            self.bounds = if first { b } else { self.bounds.union(b) };
        }
        self.items.push(item);
    }

    pub fn layer(&self, id: LayerId) -> Option<&Layer> {
        self.layers.iter().find(|l| l.id == id)
    }

    pub fn layer_visible(&self, id: LayerId) -> bool {
        self.layer(id).is_none_or(|l| l.visible)
    }

    pub fn layer_opacity(&self, id: LayerId) -> u8 {
        self.layer(id).map_or(255, |l| l.opacity)
    }

    /// Maximum `z_order` among non-overlay layers (0 when none exist), used to
    /// place analysis overlays cleanly above custom high-Z stacks without overflow.
    pub fn max_base_z(&self) -> i32 {
        self.layers
            .iter()
            .filter(|l| !l.id.is_overlay())
            .map(|l| l.z_order)
            .max()
            .unwrap_or(0)
    }

    pub fn toggle_layer(&mut self, index: usize) {
        if let Some(layer) = self.layers.get_mut(index) {
            layer.visible = !layer.visible;
        }
    }

    /// `layers` indexed by id, for per-item lookups in a loop.
    pub fn layer_lookup(&self) -> LayerLookup {
        let len = self
            .layers
            .iter()
            .map(|l| l.id.index() + 1)
            .max()
            .unwrap_or(0);
        let mut props = vec![LayerProps::default(); len];
        // Reversed so the first layer with an id wins, as in `Scene::layer`.
        for l in self.layers.iter().rev() {
            props[l.id.index()] = LayerProps {
                visible: l.visible,
                opacity: l.opacity,
                z_order: l.z_order,
            };
        }
        LayerLookup(props)
    }

    pub fn visible_items_in(&self, view: Aabb) -> Vec<&SceneItem> {
        let mut out = Vec::new();
        self.visible_items_into(view, &mut out);
        out.into_iter().map(|(_, idx)| &self.items[idx]).collect()
    }

    /// Replaces `out` with (z-order, index) of the items on visible layers
    /// that touch `view`, in drawing order: by z-order, then by index. The
    /// returned lookup serves the per-item layer opacity.
    pub fn visible_items_into(&self, view: Aabb, out: &mut Vec<(i32, usize)>) -> LayerLookup {
        self.visible_items_into_with_scratch(view, out, &mut SceneSortScratch::default())
    }

    /// [`Self::visible_items_into`] sorting an out-of-order frame in
    /// `scratch`, which a caller keeps from frame to frame so the sort does
    /// not allocate. `out` keeps its own allocation.
    pub fn visible_items_into_with_scratch(
        &self,
        view: Aabb,
        out: &mut Vec<(i32, usize)>,
        scratch: &mut SceneSortScratch,
    ) -> LayerLookup {
        let layers = self.layer_lookup();
        out.clear();
        let mut prev_z = i32::MIN;
        let mut is_sorted = true;
        for (idx, item) in self.items.iter().enumerate() {
            let p = layers.props(item.layer);
            if p.visible && item.intersects_aabb(view) {
                is_sorted &= p.z_order >= prev_z;
                prev_z = p.z_order;
                out.push((p.z_order, idx));
            }
        }
        if is_sorted {
            return layers;
        }
        // Stable counting sort by the rank of each z-order among the distinct
        // ones; an id with no `Layer` has z-order 0.
        let SceneSortScratch {
            zs,
            ranks,
            offsets,
            sorted,
        } = scratch;
        zs.clear();
        zs.extend(layers.0.iter().map(|p| p.z_order).chain([0]));
        zs.sort_unstable();
        zs.dedup();
        let default_rank = zs.binary_search(&0).unwrap();
        ranks.clear();
        ranks.extend(
            layers
                .0
                .iter()
                .map(|p| zs.binary_search(&p.z_order).unwrap()),
        );
        let rank = |idx: usize| {
            let id = self.items[idx].layer.index();
            ranks.get(id).copied().unwrap_or(default_rank)
        };
        offsets.clear();
        offsets.resize(zs.len(), 0);
        for &(_, idx) in out.iter() {
            offsets[rank(idx)] += 1;
        }
        let mut start = 0;
        for offset in offsets.iter_mut() {
            let count = *offset;
            *offset = start;
            start += count;
        }
        sorted.clear();
        sorted.resize(out.len(), (0, 0));
        for &entry in out.iter() {
            let r = rank(entry.1);
            sorted[offsets[r]] = entry;
            offsets[r] += 1;
        }
        out.copy_from_slice(sorted);
        layers
    }

    pub fn hit_test(&self, world: Point, tolerance: f64) -> Option<DesignRef> {
        let layers = self.layer_lookup();
        self.items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                item.design_ref.is_some()
                    && layers.visible(item.layer)
                    && item.bounds().expand(tolerance).contains(world)
                    && item.hits(world, tolerance)
            })
            .map(|(idx, item)| (layers.z_order(item.layer), idx, item))
            .max_by_key(|(z, idx, _)| (*z, *idx))
            .and_then(|(_, _, item)| item.design_ref)
    }
}

/// The buffers [`Scene::visible_items_into_with_scratch`] sorts an
/// out-of-order frame in, kept from frame to frame.
#[derive(Debug, Default, Clone)]
pub struct SceneSortScratch {
    zs: Vec<i32>,
    ranks: Vec<usize>,
    offsets: Vec<usize>,
    sorted: Vec<(i32, usize)>,
}

#[derive(Debug, Clone, Copy)]
struct LayerProps {
    visible: bool,
    opacity: u8,
    z_order: i32,
}

/// The defaults of an id with no `Layer`: visible, opaque, z-order 0.
impl Default for LayerProps {
    fn default() -> Self {
        Self {
            visible: true,
            opacity: 255,
            z_order: 0,
        }
    }
}

/// Layer visibility, opacity and z-order indexed by [`LayerId`], from
/// [`Scene::layer_lookup`].
#[derive(Debug, Clone)]
pub struct LayerLookup(Vec<LayerProps>);

impl LayerLookup {
    fn props(&self, id: LayerId) -> LayerProps {
        self.0.get(id.index()).copied().unwrap_or_default()
    }

    pub fn visible(&self, id: LayerId) -> bool {
        self.props(id).visible
    }

    pub fn opacity(&self, id: LayerId) -> u8 {
        self.props(id).opacity
    }

    pub fn z_order(&self, id: LayerId) -> i32 {
        self.props(id).z_order
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub offset_x: f64,
    pub offset_y: f64,
    pub zoom: f64,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            offset_x: 0.0,
            offset_y: 0.0,
            zoom: 1.0,
        }
    }
}

/// Zoom limits shared by [`Camera::fit_to`] and [`Camera::zoom_at`], in
/// cells per world unit: 1,000 cells per µm.
const MIN_ZOOM: f64 = 1e-4;
const MAX_ZOOM: f64 = 1e3;

impl Camera {
    /// Centres `bounds` with 5% padding on each side. An axis of zero size,
    /// such as the height of a horizontal line, spans 4 units instead.
    pub fn fit_to(&mut self, bounds: Aabb, view_w: f64, view_h: f64) {
        // At least 1e-3 wide, so the zoom stays finite before its clamp.
        let padded = |len: f64| if len > 0.0 { len * 1.1 } else { 4.0 }.max(1e-3);
        let zx = view_w.max(1.0) / padded(bounds.width());
        let zy = view_h.max(1.0) / padded(bounds.height());
        self.zoom = zx.min(zy).clamp(MIN_ZOOM, MAX_ZOOM);
        let center = bounds.center();
        self.offset_x = center.x - (view_w * 0.5) / self.zoom;
        self.offset_y = center.y - (view_h * 0.5) / self.zoom;
    }

    pub fn world_to_screen(&self, p: Point) -> (f64, f64) {
        (
            (p.x - self.offset_x) * self.zoom,
            (p.y - self.offset_y) * self.zoom,
        )
    }

    pub fn screen_to_world(&self, sx: f64, sy: f64) -> Point {
        Point::new(
            sx / self.zoom + self.offset_x,
            sy / self.zoom + self.offset_y,
        )
    }

    pub fn viewport_aabb(&self, view_w: f64, view_h: f64) -> Aabb {
        let tl = self.screen_to_world(0.0, 0.0);
        let br = self.screen_to_world(view_w, view_h);
        Aabb::new(tl.x, tl.y, br.x, br.y)
    }

    pub fn pan(&mut self, dx_world: f64, dy_world: f64) {
        self.offset_x += dx_world;
        self.offset_y += dy_world;
    }

    pub fn zoom_at(&mut self, factor: f64, screen_cx: f64, screen_cy: f64) {
        let anchor = self.screen_to_world(screen_cx, screen_cy);
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        self.offset_x = anchor.x - screen_cx / self.zoom;
        self.offset_y = anchor.y - screen_cy / self.zoom;
    }
}
