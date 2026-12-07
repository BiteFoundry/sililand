use smol_str::SmolStr;

use crate::ir::{DesignRef, GateKind, ModuleId};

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

    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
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

    pub fn index(self) -> usize {
        self.0 as usize
    }

    pub fn is_pnr(self) -> bool {
        self.0 >= Self::DIE.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layer {
    pub id: LayerId,
    pub name: SmolStr,
    pub z_order: i32,
    pub visible: bool,
    pub color: Rgba,
}

impl Layer {
    pub fn default_schematic_layers() -> Vec<Layer> {
        vec![
            Layer {
                id: LayerId::BLOCKS,
                name: SmolStr::new_static("Blocks"),
                z_order: 10,
                visible: true,
                color: Rgba::rgb(120, 190, 255),
            },
            Layer {
                id: LayerId::BUSES,
                name: SmolStr::new_static("Buses"),
                z_order: 20,
                visible: true,
                color: Rgba::rgb(250, 200, 90),
            },
            Layer {
                id: LayerId::WIRES,
                name: SmolStr::new_static("Wires"),
                z_order: 30,
                visible: true,
                color: Rgba::rgb(140, 220, 160),
            },
            Layer {
                id: LayerId::PORTS,
                name: SmolStr::new_static("Ports"),
                z_order: 40,
                visible: true,
                color: Rgba::rgb(240, 140, 210),
            },
            Layer {
                id: LayerId::LABELS,
                name: SmolStr::new_static("Labels"),
                z_order: 50,
                visible: true,
                color: Rgba::rgb(230, 235, 245),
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
            },
            Layer {
                id: LayerId::STD_CELLS,
                name: SmolStr::new_static("StdCells"),
                z_order: 10,
                visible: true,
                color: Rgba::rgb(110, 168, 254),
            },
            Layer {
                id: LayerId::CONGESTION,
                name: SmolStr::new_static("Congestion"),
                z_order: 15,
                visible: false,
                color: Rgba::rgb(255, 160, 60),
            },
            Layer {
                id: LayerId::METAL1,
                name: SmolStr::new_static("Metal1"),
                z_order: 20,
                visible: true,
                color: Rgba::rgb(78, 168, 222),
            },
            Layer {
                id: LayerId::METAL2,
                name: SmolStr::new_static("Metal2"),
                z_order: 30,
                visible: true,
                color: Rgba::rgb(255, 107, 107),
            },
            Layer {
                id: LayerId::METAL3,
                name: SmolStr::new_static("Metal3"),
                z_order: 40,
                visible: true,
                color: Rgba::rgb(81, 207, 102),
            },
            Layer {
                id: LayerId::VIAS,
                name: SmolStr::new_static("Vias"),
                z_order: 50,
                visible: true,
                color: Rgba::rgb(255, 212, 59),
            },
            Layer {
                id: LayerId::PINS,
                name: SmolStr::new_static("Pins"),
                z_order: 60,
                visible: true,
                color: Rgba::rgb(240, 140, 210),
            },
            Layer {
                id: LayerId::PNR_LABELS,
                name: SmolStr::new_static("Labels"),
                z_order: 70,
                visible: true,
                color: Rgba::rgb(230, 235, 245),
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
pub enum Primitive {
    Rect {
        min: Point,
        max: Point,
        fill: Option<Rgba>,
        stroke: Rgba,
        double_border: bool,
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
    Symbol {
        min: Point,
        max: Point,
        kind: GateKind,
        pin_ys_left: Vec<f64>,
        pin_ys_right: Vec<f64>,
        stroke: Rgba,
        fill: Option<Rgba>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct SceneItem {
    pub layer: LayerId,
    pub design_ref: Option<DesignRef>,
    pub primitive: Primitive,
}

impl SceneItem {
    pub fn bounds(&self) -> Aabb {
        match &self.primitive {
            Primitive::Rect { min, max, .. } | Primitive::Symbol { min, max, .. } => Aabb::new(
                min.x.min(max.x),
                min.y.min(max.y),
                min.x.max(max.x),
                min.y.max(max.y),
            ),
            Primitive::Polyline { points, .. } => {
                let Some(first) = points.first().copied() else {
                    return Aabb::new(0.0, 0.0, 0.0, 0.0);
                };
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
        }
    }

    pub fn hits(&self, world: Point, tolerance: f64) -> bool {
        match &self.primitive {
            Primitive::Rect { min, max, .. } | Primitive::Symbol { min, max, .. } => Aabb::new(
                min.x.min(max.x),
                min.y.min(max.y),
                min.x.max(max.x),
                min.y.max(max.y),
            )
            .contains(world),
            Primitive::Polyline { points, .. } => points
                .windows(2)
                .any(|seg| point_to_segment_dist(world, seg[0], seg[1]) <= tolerance),
            Primitive::Marker { pos, .. } => {
                ((world.x - pos.x).powi(2) + (world.y - pos.y).powi(2)).sqrt() <= tolerance
            }
            Primitive::Label { .. } => self.bounds().expand(tolerance * 0.5).contains(world),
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

#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    pub module_id: ModuleId,
    pub title: SmolStr,
    pub layers: Vec<Layer>,
    pub items: Vec<SceneItem>,
    pub bounds: Aabb,
}

impl Scene {
    pub fn new(module_id: ModuleId, title: impl Into<SmolStr>) -> Self {
        Self {
            module_id,
            title: title.into(),
            layers: Layer::default_schematic_layers(),
            items: Vec::new(),
            bounds: Aabb::new(0.0, 0.0, 0.0, 0.0),
        }
    }

    pub fn push(&mut self, item: SceneItem) {
        let b = item.bounds();
        if self.items.is_empty() {
            self.bounds = b;
        } else {
            self.bounds = self.bounds.union(b);
        }
        self.items.push(item);
    }

    pub fn layer(&self, id: LayerId) -> Option<&Layer> {
        self.layers.iter().find(|l| l.id == id)
    }

    pub fn layer_visible(&self, id: LayerId) -> bool {
        self.layer(id).is_none_or(|l| l.visible)
    }

    pub fn toggle_layer(&mut self, index: usize) {
        if let Some(layer) = self.layers.get_mut(index) {
            layer.visible = !layer.visible;
        }
    }

    pub fn visible_items_in(&self, view: Aabb) -> Vec<&SceneItem> {
        let mut out: Vec<(i32, usize, &SceneItem)> = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| self.layer_visible(item.layer) && item.bounds().intersects(view))
            .map(|(idx, item)| {
                let z = self.layer(item.layer).map_or(0, |l| l.z_order);
                (z, idx, item)
            })
            .collect();
        out.sort_by_key(|(z, idx, _)| (*z, *idx));
        out.into_iter().map(|(_, _, item)| item).collect()
    }

    pub fn hit_test(&self, world: Point, tolerance: f64) -> Option<DesignRef> {
        let mut candidates: Vec<(i32, usize, &SceneItem)> = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                item.design_ref.is_some()
                    && self.layer_visible(item.layer)
                    && item.hits(world, tolerance)
            })
            .map(|(idx, item)| {
                let z = self.layer(item.layer).map_or(0, |l| l.z_order);
                (z, idx, item)
            })
            .collect();
        candidates.sort_by_key(|(z, idx, _)| (*z, *idx));
        candidates.last().and_then(|(_, _, item)| item.design_ref)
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

impl Camera {
    pub fn fit_to(&mut self, bounds: Aabb, view_w: f64, view_h: f64) {
        let margin = 2.0;
        let w = (bounds.width() + margin * 2.0).max(1.0);
        let h = (bounds.height() + margin * 2.0).max(1.0);
        let zx = (view_w.max(1.0) / w).clamp(0.15, 4.0);
        let zy = (view_h.max(1.0) / h).clamp(0.15, 4.0);
        self.zoom = zx.min(zy);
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
        self.zoom = (self.zoom * factor).clamp(0.15, 6.0);
        self.offset_x = anchor.x - screen_cx / self.zoom;
        self.offset_y = anchor.y - screen_cy / self.zoom;
    }
}
