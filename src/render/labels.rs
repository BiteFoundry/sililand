//! Screen-space label placement and visibility modes shared across render surfaces.

use ratatui::layout::Rect;
use smol_str::SmolStr;

use super::FrameContext;
use super::box_tui::Tone;
use super::pixel::BACKGROUND;
use crate::ir::DesignRef;
use crate::phys::die_blend;
use crate::scene::{
    Aabb, Anchor, Camera, LayerId, LayerLookup, Point, Primitive, Rgba, Scene, SceneItem,
};

/// Unselected schematic pins and bus widths show from this zoom up.
const PIN_MIN_ZOOM: f64 = 0.75;
/// Optical die blend above which pixel surfaces hide unselected physical pins and text.
const OPTICAL_HIDE_BLEND: f32 = 0.35;

/// Interactive label visibility policy toggled with `T`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LabelMode {
    /// Priority-ordered placement with 2D collision avoidance, box clamping,
    /// zoom-adaptive pin hiding, and optical-die suppression.
    #[default]
    Auto,
    /// Draw every visible-layer label in the current `Scene` without culling or truncation.
    All,
    /// Hide all `Primitive::Label` items.
    Off,
}

impl LabelMode {
    /// Advances `Auto -> All -> Off -> Auto`.
    pub fn next(self) -> Self {
        match self {
            LabelMode::Auto => LabelMode::All,
            LabelMode::All => LabelMode::Off,
            LabelMode::Off => LabelMode::Auto,
        }
    }

    /// Short human-readable name for status bar and badges.
    pub fn label(self) -> &'static str {
        match self {
            LabelMode::Auto => "Auto",
            LabelMode::All => "All",
            LabelMode::Off => "Off",
        }
    }
}

/// One label accepted for rendering in area-local cell coordinates.
#[derive(Debug, Clone)]
pub(crate) struct PlacedLabel {
    /// Unclipped starting column in area-local coordinates (may be negative for left-edge clipping).
    pub col: i32,
    /// Row in area-local coordinates (`0..area.height`).
    pub row: i32,
    /// Index into `scene.items` for zero-copy text borrowing.
    pub item_idx: usize,
    /// `Some(s)` only when box-inner clamping truncated the label with `…`.
    pub truncated: Option<SmolStr>,
    /// Final RGBA color (layer opacity applied; overlays keep native colors without selection dim).
    pub color: Rgba,
    pub bold: bool,
}

impl PlacedLabel {
    pub(crate) fn text<'a>(&'a self, scene: &'a Scene) -> &'a str {
        if let Some(s) = &self.truncated {
            return s.as_str();
        }
        match &scene.items[self.item_idx].primitive {
            Primitive::Label { text, .. } => text.as_str(),
            _ => "",
        }
    }
}

/// Placement priority, highest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum LabelTier {
    Overlay,
    Selected,
    Title,
    Port,
    Detail,
}

/// What a label names, which decides how `Auto` fits or hides it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    /// Centred name inside its owner box; schematic titles step off the top border.
    Title { nudge: bool },
    /// Schematic port name, starting inside its port box and cut to fit.
    Port,
    /// Schematic block pin: whole inside its box, hidden when zoomed out.
    Pin,
    /// Schematic bus width beside its driver, hidden when zoomed out.
    Bus,
    /// Physical pin or text, hidden over the optical die.
    Optical,
    /// Drawn where it is.
    Free,
}

#[derive(Debug, Clone, Copy)]
struct Candidate {
    tier: LabelTier,
    z: i32,
    idx: usize,
    col: i32,
    row: i32,
    /// Chars drawn: the text length, or the cut width when `cut`.
    len: i32,
    cut: bool,
    tone: Tone,
    /// The last schematic or P&R box before this label, which usually owns it.
    prev_box: Option<usize>,
}

/// A box that can own labels, taken from `scene.items` whatever its layer's visibility.
#[derive(Debug, Clone, Copy)]
struct OwnerBox {
    bounds: Aabb,
    layer: LayerId,
    design_ref: Option<DesignRef>,
    /// Physical outlines: 2 on `prBoundary`, 1 for a collapsed instance box.
    priority: u8,
    item: usize,
}

/// Owner boxes sorted by their low edge on the axis where they overlap least,
/// with the running maximum of their high edges: a lookup costs O(log N + k)
/// for the k boxes spanning the point on that axis. Boxes over 8 times the
/// mean length on that axis (in world units) sit apart in `large`, indexed
/// the same way, so they do not keep every lookup past them walking back.
#[derive(Debug, Default)]
struct OwnerIndex {
    boxes: Vec<OwnerBox>,
    prefix_max: Vec<f64>,
    large: Vec<OwnerBox>,
    large_max: Vec<f64>,
    by_y: bool,
    /// Ends of schematic bus polylines, by x.
    bus_ends: Vec<(Point, Option<DesignRef>)>,
}

impl OwnerIndex {
    fn build(&mut self, scene: &Scene) {
        let boundary = (scene.layers.iter())
            .find(|l| l.name.eq_ignore_ascii_case("prBoundary"))
            .map(|l| l.id);
        self.boxes.clear();
        self.bus_ends.clear();
        for (idx, item) in scene.items.iter().enumerate() {
            if let Some(b) = owner_box(item, idx, boundary) {
                self.boxes.push(b);
            } else if let (LayerId::BUSES, Primitive::Polyline { points, .. }) =
                (item.layer, &item.primitive)
            {
                let ends = [points.first(), points.last()].into_iter().flatten();
                self.bus_ends.extend(ends.map(|&p| (p, item.design_ref)));
            }
        }
        (self.bus_ends).sort_by(|(a, _), (b, _)| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
        let ext = self.boxes.iter().map(|b| b.bounds).reduce(Aabb::union);
        let (w, h) = ext.map_or((0.0, 0.0), |e| (e.width(), e.height()));
        let (sw, sh) = (self.boxes.iter()).fold((0.0, 0.0), |(sw, sh), b| {
            (sw + b.bounds.width(), sh + b.bounds.height())
        });
        // Fewer boxes cover each coordinate where they stack up: y for one column.
        let by_y = sh * w < sw * h;
        let long = 8.0 * if by_y { sh } else { sw } / self.boxes.len().max(1) as f64;
        let span = |b: &OwnerBox| {
            let r = b.bounds;
            if by_y {
                (r.min_y, r.max_y)
            } else {
                (r.min_x, r.max_x)
            }
        };
        self.large.clear();
        self.boxes.retain(|b| {
            let (lo, hi) = span(b);
            let keep = hi - lo <= long;
            if !keep {
                self.large.push(*b);
            }
            keep
        });
        for (boxes, prefix_max) in [
            (&mut self.boxes, &mut self.prefix_max),
            (&mut self.large, &mut self.large_max),
        ] {
            boxes.sort_by(|a, b| span(a).0.total_cmp(&span(b).0));
            prefix_max.clear();
            let mut max = f64::NEG_INFINITY;
            for b in boxes.iter() {
                max = max.max(span(b).1);
                prefix_max.push(max);
            }
        }
        self.by_y = by_y;
    }

    fn lo(&self, b: &OwnerBox) -> f64 {
        if self.by_y {
            b.bounds.min_y
        } else {
            b.bounds.min_x
        }
    }

    /// The box holding `p` that `want` accepts, highest priority then latest drawn.
    fn owner(&self, p: Point, want: impl Fn(&OwnerBox) -> bool) -> Option<OwnerBox> {
        let c = if self.by_y { p.y } else { p.x };
        let mut best: Option<OwnerBox> = None;
        for (boxes, prefix_max) in [
            (&self.boxes, &self.prefix_max),
            (&self.large, &self.large_max),
        ] {
            let mut i = boxes.partition_point(|b| self.lo(b) <= c);
            while i > 0 {
                i -= 1;
                if prefix_max[i] < c {
                    break;
                }
                let b = boxes[i];
                if b.bounds.contains(p)
                    && want(&b)
                    && best.is_none_or(|o| (o.priority, o.item) < (b.priority, b.item))
                {
                    best = Some(b);
                }
            }
        }
        best
    }

    /// Design refs of the bus polylines with an end at `p`, on the whole-unit schematic grid.
    fn buses_at(&self, p: Point) -> impl Iterator<Item = Option<DesignRef>> + '_ {
        let i = (self.bus_ends).partition_point(|(e, _)| (e.x, e.y) < (p.x, p.y));
        let ends = self.bus_ends[i..].iter();
        ends.take_while(move |(e, _)| *e == p).map(|&(_, r)| r)
    }
}

/// Schematic blocks and ports and P&R cells, which own the labels drawn right after them.
fn is_logic_box(item: &SceneItem) -> bool {
    matches!(
        (&item.primitive, item.layer),
        (
            Primitive::Rect { .. },
            LayerId::BLOCKS | LayerId::PORTS | LayerId::STD_CELLS
        ) | (Primitive::Symbol(_), LayerId::BLOCKS)
    )
}

fn is_cell(r: Option<DesignRef>) -> bool {
    matches!(
        r,
        Some(DesignRef::PhysicalCell(_) | DesignRef::Instance(..))
    )
}

/// Labels named after the box around them.
fn wants_owner(item: &SceneItem) -> bool {
    matches!(item.layer, LayerId::LABELS | LayerId::PNR_LABELS)
        || (item.layer.is_physical() && is_cell(item.design_ref))
}

fn owner_box(item: &SceneItem, idx: usize, boundary: Option<LayerId>) -> Option<OwnerBox> {
    let priority = match &item.primitive {
        _ if is_logic_box(item) => 0,
        // A physical cell owns its name through its outline only, never
        // through its pin or obstruction rectangles.
        Primitive::Rect { fill, .. } if item.layer.is_physical() && is_cell(item.design_ref) => {
            if Some(item.layer) == boundary {
                2
            } else if fill.is_none() {
                1
            } else {
                return None;
            }
        }
        _ => return None,
    };
    Some(OwnerBox {
        bounds: item.bounds(),
        layer: item.layer,
        design_ref: item.design_ref,
        priority,
        item: idx,
    })
}

/// Area-local start column and row of `len` chars anchored at `pos`.
fn cell(camera: &Camera, pos: Point, anchor: Anchor, len: i32) -> (i32, i32) {
    let (sx, sy) = camera.world_to_screen(pos);
    let x = sx.floor() as i32;
    let col = match anchor {
        Anchor::Left => x,
        Anchor::Center => x - len / 2,
        Anchor::Right => x - len,
    };
    (col, sy.floor() as i32)
}

/// `text` cut to `n` chars, the last one `…` from two up.
fn ellipsis(text: &str, n: usize) -> SmolStr {
    if n < 2 {
        return text.chars().take(n).collect();
    }
    text.chars().take(n - 1).chain(['…']).collect()
}

fn is_free(occ: &[u64], lo: usize, hi: usize) -> bool {
    (lo..hi).all(|i| occ[i / 64] & (1 << (i % 64)) == 0)
}

fn mark(occ: &mut [u64], lo: usize, hi: usize) {
    for i in lo..hi {
        occ[i / 64] |= 1 << (i % 64);
    }
}

/// What deciding one label's role and fit needs from the frame.
struct Frame<'a> {
    scene: &'a Scene,
    camera: &'a Camera,
    highlight: Option<DesignRef>,
    index: &'a OwnerIndex,
    /// Unselected physical pins and text hide over the optical die.
    optical: bool,
    /// Area width in cells.
    width: i32,
}

impl Frame<'_> {
    fn is_selected(&self, r: Option<DesignRef>) -> bool {
        self.highlight.is_some() && r == self.highlight
    }

    /// The owner box of `c` at `pos`: the box drawn just before it, or a lookup.
    fn owner(
        &self,
        c: &Candidate,
        pos: Point,
        want: impl Fn(&OwnerBox) -> bool,
    ) -> Option<OwnerBox> {
        (c.prev_box)
            .and_then(|i| owner_box(&self.scene.items[i], i, None))
            .filter(|b| want(b) && b.bounds.contains(pos))
            .or_else(|| self.index.owner(pos, &want))
    }

    /// The role of `c`, its owner box and its tier before selection; marks it
    /// selected when it or what it names is highlighted.
    fn classify(&self, c: &Candidate, selected: &mut bool) -> (Role, Option<OwnerBox>, LabelTier) {
        let item = &self.scene.items[c.idx];
        let Primitive::Label { pos, anchor, .. } = item.primitive else {
            return (Role::Free, None, LabelTier::Detail);
        };
        *selected = self.is_selected(item.design_ref);
        let schematic = |b: &OwnerBox| matches!(b.layer, LayerId::BLOCKS | LayerId::PORTS);
        match item.layer {
            l if l.is_overlay() => (Role::Free, None, LabelTier::Overlay),
            LayerId::LABELS => match self.owner(c, pos, schematic) {
                Some(b) => {
                    *selected |= self.is_selected(b.design_ref);
                    match (b.layer, anchor) {
                        (LayerId::PORTS, _) => (Role::Port, Some(b), LabelTier::Port),
                        (_, Anchor::Center) => {
                            (Role::Title { nudge: true }, Some(b), LabelTier::Title)
                        }
                        _ => (Role::Pin, Some(b), LabelTier::Detail),
                    }
                }
                None if anchor == Anchor::Left => {
                    // A bus width sits up and right of the output it labels.
                    let contact = Point::new(pos.x - 1.0, pos.y + 1.0);
                    let driver = self
                        .index
                        .owner(contact, |b| schematic(b) && b.bounds.max_x == contact.x);
                    let mut nets = self.index.buses_at(contact).peekable();
                    if driver.is_none() && nets.peek().is_none() {
                        return (Role::Free, None, LabelTier::Detail);
                    }
                    *selected |= driver.is_some_and(|b| self.is_selected(b.design_ref))
                        || nets.any(|r| self.is_selected(r));
                    (Role::Bus, driver, LabelTier::Detail)
                }
                None => (Role::Free, None, LabelTier::Detail),
            },
            LayerId::PNR_LABELS => {
                if let Some(b) = self.owner(c, pos, |b| b.layer == LayerId::STD_CELLS) {
                    *selected |= self.is_selected(b.design_ref);
                    return (Role::Title { nudge: false }, Some(b), LabelTier::Title);
                }
                // An I/O pin name follows its pin marker.
                let marker = c.idx.checked_sub(1).map(|i| &self.scene.items[i]);
                match marker {
                    Some(SceneItem {
                        layer: LayerId::PINS,
                        design_ref,
                        primitive: Primitive::Marker { pos: m, .. },
                    }) if (pos.x - m.x).abs() + (pos.y - m.y).abs() <= 1.5 => {
                        *selected |= self.is_selected(*design_ref);
                        (Role::Free, None, LabelTier::Port)
                    }
                    _ => (Role::Free, None, LabelTier::Detail),
                }
            }
            l if l.is_physical() => match item.design_ref {
                r if is_cell(r) => {
                    let b = (self.index).owner(pos, |b| b.layer.is_physical() && b.design_ref == r);
                    // Only macro titles bounded by an outline stay over the optical die;
                    // unboxed labels (GDS child TEXT, LEF-less markers) hide until CAD/zoom/select.
                    let role = b.map_or(Role::Optical, |_| Role::Title { nudge: false });
                    (role, b, LabelTier::Title)
                }
                Some(_) => (Role::Optical, None, LabelTier::Port),
                None => (Role::Optical, None, LabelTier::Detail),
            },
            _ => (Role::Free, None, LabelTier::Detail),
        }
    }

    /// Sets the tier and tone of `c`, and in `Auto` fits it inside its owner
    /// box; false when `Auto` hides it.
    fn fit(&self, c: &mut Candidate, auto: bool) -> bool {
        let mut selected = false;
        let (role, owner, tier) = self.classify(c, &mut selected);
        (c.tier, c.tone) = match tier {
            LabelTier::Overlay => (tier, Tone::Normal),
            _ if selected => (LabelTier::Selected, Tone::Bright),
            _ if self.highlight.is_some() => (tier, Tone::Dim),
            _ => (tier, Tone::Normal),
        };
        if !auto {
            return true;
        }
        if self.scene.items[c.idx].layer == LayerId::WAVEFORM {
            // A value badge shows whole or not at all: `=0x2` must never stand for `=0x2A`.
            if c.len > self.width {
                return false;
            }
            c.col = c.col.clamp(0, self.width - c.len);
            return true;
        }
        let shown = selected && tier != LabelTier::Overlay;
        match role {
            Role::Pin | Role::Bus if !shown && self.camera.zoom < PIN_MIN_ZOOM => return false,
            Role::Optical if !shown && self.optical => return false,
            _ => {}
        }
        let Some(b) = owner else {
            return true;
        };
        let at = |x, y| cell(self.camera, Point::new(x, y), Anchor::Left, 0);
        let ((bx0, by0), (bx1, by1)) = (
            at(b.bounds.min_x, b.bounds.min_y),
            at(b.bounds.max_x, b.bounds.max_y),
        );
        if role == Role::Bus {
            // A width starts past its driver's border, which zooming out can reach.
            c.col = c.col.max(bx1 + 1);
            return true;
        }
        let (inner_w, inner_h) = (bx1 - bx0 - 1, by1 - by0 - 1);
        if inner_w < 1 || inner_h < 1 {
            return false;
        }
        let inside = by0 + 1..by1;
        match role {
            Role::Title { nudge } => {
                if nudge && c.row == by0 {
                    c.row = by0 + 1;
                }
                if !inside.contains(&c.row) {
                    return false;
                }
                if c.len > inner_w {
                    (c.len, c.cut) = (inner_w, true);
                }
                if c.col <= bx0 || c.col + c.len > bx1 {
                    c.col = bx0 + 1 + (inner_w - c.len) / 2;
                }
            }
            Role::Port => {
                if !inside.contains(&c.row) {
                    c.row = by0 + 1;
                }
                c.col = c.col.max(bx0 + 1);
                let avail = bx1 - c.col;
                if avail < 1 {
                    return false;
                }
                if c.len > avail {
                    (c.len, c.cut) = (avail, true);
                }
            }
            Role::Pin => return inside.contains(&c.row) && c.col > bx0 && c.col + c.len <= bx1,
            Role::Bus | Role::Optical | Role::Free => {}
        }
        true
    }
}

/// Reusable `'static` screen-space label placer kept by each render surface across frames.
#[derive(Debug, Default)]
pub(crate) struct LabelPlacer {
    area: Rect,
    /// Whether the surface paints the optical die under its labels.
    optical_surface: bool,
    /// Labels go on a white page (a light PNG export), at half brightness.
    pub(crate) light: bool,
    /// Bit ranges of gate symbol text, reserved right after overlays.
    symbols: Vec<(usize, usize)>,
    cands: Vec<Candidate>,
    /// The scene's labels and the logic boxes that may own them, in item
    /// order, collected for the scene generation `labels_gen`.
    owner_labels: Vec<usize>,
    labels_gen: u64,
    index: OwnerIndex,
    /// The scene generation `index` was built for; 0 for none.
    owner_gen: u64,
    /// One bit per area cell, row-major.
    occ: Vec<u64>,
    out: Vec<PlacedLabel>,
}

impl LabelPlacer {
    /// Prepares the placer for a new frame on `area`.
    pub(crate) fn reset(&mut self, area: Rect, optical_surface: bool) {
        self.area = area;
        self.optical_surface = optical_surface;
        self.symbols.clear();
        self.cands.clear();
        self.out.clear();
    }

    /// Reserves the area-local cell span `[col_start..col_end)` on `row` drawn by a gate symbol.
    pub(crate) fn reserve_symbol_text(&mut self, col_start: i32, col_end: i32, row: i32) {
        if let Some((base, c0, c1, _)) = self.span(row, col_start, col_end - col_start) {
            self.symbols.push((base + c0, base + c1));
        }
    }

    /// The bit offset of `row`, the columns `[c0, c1)` of `len` cells from
    /// `col` that are on the area, and the area width; `None` when none are.
    fn span(&self, row: i32, col: i32, len: i32) -> Option<(usize, usize, usize, usize)> {
        let (w, h) = (i32::from(self.area.width), i32::from(self.area.height));
        let (start, end) = (col.max(0), (col + len).min(w));
        if row < 0 || row >= h || start >= end {
            return None;
        }
        let w = w as usize;
        Some((row as usize * w, start as usize, end as usize, w))
    }

    /// Collects and places visible-layer labels from `scene` according to `ctx.label_mode`.
    pub(crate) fn place(
        &mut self,
        scene: &Scene,
        layers: &LayerLookup,
        camera: &Camera,
        highlight: Option<DesignRef>,
        ctx: FrameContext,
    ) -> &[PlacedLabel] {
        self.cands.clear();
        self.out.clear();
        if ctx.label_mode == LabelMode::Off {
            return &self.out;
        }
        // Equal non-zero generations are the same scene; 0 is unknown.
        let scene_gen = ctx.scene_gen;
        if scene_gen == 0 || self.labels_gen != scene_gen {
            self.labels_gen = 0;
            self.owner_labels.clear();
            let kept = |(_, item): &(usize, &SceneItem)| {
                matches!(item.primitive, Primitive::Label { .. }) || is_logic_box(item)
            };
            (self.owner_labels).extend(scene.items.iter().enumerate().filter(kept).map(|(i, _)| i));
            self.labels_gen = scene_gen;
        }
        let (mut prev_box, mut needs_owner) = (None, false);
        for &idx in &self.owner_labels {
            let item = &scene.items[idx];
            let Primitive::Label {
                pos, text, anchor, ..
            } = &item.primitive
            else {
                prev_box = Some(idx);
                continue;
            };
            if !layers.visible(item.layer) {
                continue;
            }
            // Off-screen rows go before their text is measured.
            let row = camera.world_to_screen(*pos).1.floor();
            if row < 0.0 || row >= f64::from(self.area.height) {
                continue;
            }
            let len = text.chars().count() as i32;
            let (col, row) = cell(camera, *pos, *anchor, len);
            if self.span(row, col, len).is_none() {
                continue;
            }
            needs_owner |= wants_owner(item);
            self.cands.push(Candidate {
                tier: LabelTier::Detail,
                z: layers.z_order(item.layer),
                idx,
                col,
                row,
                len,
                cut: false,
                tone: Tone::Normal,
                prev_box,
            });
        }
        if self.cands.is_empty() {
            return &self.out;
        }
        if needs_owner && (scene_gen == 0 || self.owner_gen != scene_gen) {
            self.owner_gen = 0;
            self.index.build(scene);
            self.owner_gen = scene_gen;
        }
        let auto = ctx.label_mode == LabelMode::Auto;
        let frame = Frame {
            scene,
            camera,
            highlight,
            index: &self.index,
            optical: self.optical_surface
                && ctx.die_view
                && (scene.die_map.as_ref())
                    .is_some_and(|d| die_blend(d.bounds, camera, self.area) > OPTICAL_HIDE_BLEND),
            width: i32::from(self.area.width),
        };
        let mut cands = std::mem::take(&mut self.cands);
        cands.retain_mut(|c| frame.fit(c, auto));
        if auto {
            cands.sort_by_key(|c| (c.tier, c.z, c.idx));
            let cells = usize::from(self.area.width) * usize::from(self.area.height);
            self.occ.clear();
            self.occ.resize(cells.div_ceil(64), 0);
        } else {
            cands.sort_by_key(|c| (c.z, c.idx));
        }
        let mut reserved = false;
        for c in &cands {
            if auto && !reserved && c.tier > LabelTier::Overlay {
                // Gate text is drawn already: only overlays may cover it.
                for &(lo, hi) in &self.symbols {
                    mark(&mut self.occ, lo, hi);
                }
                reserved = true;
            }
            let Some((base, c0, c1, w)) = self.span(c.row, c.col, c.len) else {
                continue;
            };
            if auto {
                // One free cell on either side; only the drawn cells are taken.
                if !is_free(
                    &self.occ,
                    base + c0.saturating_sub(1),
                    base + (c1 + 1).min(w),
                ) {
                    continue;
                }
                mark(&mut self.occ, base + c0, base + c1);
            }
            let item = &scene.items[c.idx];
            let Primitive::Label { text, color, .. } = &item.primitive else {
                continue;
            };
            let color = color.with_opacity(layers.opacity(item.layer));
            let (color, page) = if self.light {
                let (r, g, b) = (color.r / 2, color.g / 2, color.b / 2);
                (Rgba { r, g, b, ..color }, Rgba::rgb(255, 255, 255))
            } else {
                (color, BACKGROUND)
            };
            let color = if color.a < 255 {
                color.blend_over(page)
            } else {
                color
            };
            self.out.push(PlacedLabel {
                col: c.col,
                row: c.row,
                item_idx: c.idx,
                truncated: c.cut.then(|| ellipsis(text, c.len as usize)),
                color: c.tone.rgba(color),
                bold: c.tone == Tone::Bright,
            });
        }
        self.cands = cands;
        &self.out
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::ir::{GateKind, InstanceId, ModuleId, NetId, PortId};
    use crate::phys::{DieMap, DieTile};
    use crate::scene::{Layer, MarkerKind, SymbolData};

    const WHITE: Rgba = Rgba::rgb(255, 255, 255);
    const M: ModuleId = ModuleId(0);
    const BOUNDARY: LayerId = LayerId(LayerId::PHYS_BASE.0 + 1);

    fn inst(i: u32) -> Option<DesignRef> {
        Some(DesignRef::Instance(M, InstanceId(i)))
    }

    fn rect(
        layer: LayerId,
        design_ref: Option<DesignRef>,
        [x0, y0, x1, y1]: [f64; 4],
    ) -> SceneItem {
        SceneItem {
            layer,
            design_ref,
            primitive: Primitive::Rect {
                min: Point::new(x0, y0),
                max: Point::new(x1, y1),
                fill: None,
                stroke: WHITE,
                double_border: false,
            },
        }
    }

    fn label(
        layer: LayerId,
        design_ref: Option<DesignRef>,
        (x, y): (f64, f64),
        text: &str,
        anchor: Anchor,
    ) -> SceneItem {
        SceneItem {
            layer,
            design_ref,
            primitive: Primitive::Label {
                pos: Point::new(x, y),
                text: text.into(),
                anchor,
                color: WHITE,
            },
        }
    }

    /// A left-anchored schematic name: a pin when a box holds it.
    fn name(x: f64, y: f64, text: &str) -> SceneItem {
        label(LayerId::LABELS, None, (x, y), text, Anchor::Left)
    }

    /// A P&R name with no box or marker around it.
    fn pnr(x: f64, y: f64, text: &str) -> SceneItem {
        label(LayerId::PNR_LABELS, None, (x, y), text, Anchor::Left)
    }

    fn scene(items: Vec<SceneItem>) -> Scene {
        let mut s = Scene::new(M, "t");
        let ids = [
            LayerId::BLOCKS,
            LayerId::BUSES,
            LayerId::WIRES,
            LayerId::PORTS,
            LayerId::LABELS,
            LayerId::TIMING_PATH,
            LayerId::STD_CELLS,
            LayerId::PINS,
            LayerId::PNR_LABELS,
            LayerId::PHYS_BASE,
            BOUNDARY,
        ];
        s.layers = (ids.into_iter().zip(0..))
            .map(|(id, z_order)| Layer {
                id,
                name: if id == BOUNDARY {
                    "prBoundary".into()
                } else {
                    format!("l{}", id.0).into()
                },
                z_order,
                visible: true,
                color: WHITE,
                opacity: 255,
            })
            .collect();
        for item in items {
            s.push(item);
        }
        s
    }

    fn hide(s: &mut Scene, id: LayerId) {
        s.layers.iter_mut().find(|l| l.id == id).unwrap().visible = false;
    }

    fn camera(zoom: f64) -> Camera {
        Camera {
            offset_x: 0.0,
            offset_y: 0.0,
            zoom,
        }
    }

    type Placed = Vec<(String, i32, i32, bool)>;

    /// What \`placer\` places, as (text, col, row, bold).
    fn placed(
        placer: &mut LabelPlacer,
        scene: &Scene,
        camera: Camera,
        highlight: Option<DesignRef>,
        ctx: FrameContext,
    ) -> Placed {
        let layers = scene.layer_lookup();
        (placer.place(scene, &layers, &camera, highlight, ctx).iter())
            .map(|l| (l.text(scene).to_string(), l.col, l.row, l.bold))
            .collect()
    }

    /// What \`mode\` places on a fresh 40x12 Box surface.
    fn run(scene: &Scene, camera: Camera, highlight: Option<DesignRef>, mode: LabelMode) -> Placed {
        let mut placer = LabelPlacer::default();
        placer.reset(Rect::new(0, 0, 40, 12), false);
        let ctx = FrameContext {
            label_mode: mode,
            ..Default::default()
        };
        placed(&mut placer, scene, camera, highlight, ctx)
    }

    /// Each placed label as \`text@col,row\`.
    fn at(out: &Placed) -> Vec<String> {
        out.iter()
            .map(|(t, c, r, _)| format!("{t}@{c},{r}"))
            .collect()
    }

    fn texts(scene: &Scene, zoom: f64, highlight: Option<DesignRef>) -> Vec<String> {
        let out = run(scene, camera(zoom), highlight, LabelMode::Auto);
        out.into_iter().map(|l| l.0).collect()
    }

    /// The labels drawn as selected.
    fn bold(scene: &Scene, highlight: Option<DesignRef>) -> Vec<String> {
        let out = run(scene, camera(1.0), highlight, LabelMode::Auto);
        out.into_iter().filter(|l| l.3).map(|l| l.0).collect()
    }

    #[test]
    fn tiers_take_shared_cells_in_priority_order() {
        let net = Some(DesignRef::Net(M, NetId(0)));
        let mut items = vec![
            pnr(8.0, 1.0, "detail"),
            rect(LayerId::PORTS, None, [6.0, 0.0, 16.0, 2.0]),
            name(8.0, 1.0, "port"),
            rect(LayerId::BLOCKS, inst(0), [0.0, 0.0, 20.0, 4.0]),
            label(LayerId::LABELS, None, (10.0, 1.0), "title", Anchor::Center),
            label(
                LayerId::PNR_LABELS,
                net,
                (8.0, 1.0),
                "selected",
                Anchor::Left,
            ),
            label(
                LayerId::TIMING_PATH,
                None,
                (8.0, 1.0),
                "overlay",
                Anchor::Left,
            ),
        ];
        // Each winner leaves in turn, and the next tier takes the cells.
        for want in ["overlay", "selected", "title", "port", "detail"] {
            assert_eq!(texts(&scene(items.clone()), 1.0, net), [want]);
            items
                .retain(|i| !matches!(&i.primitive, Primitive::Label { text, .. } if text == want));
        }
    }

    #[test]
    fn overlays_keep_their_colours_while_selection_dims_the_rest() {
        let red = Rgba::rgb(230, 40, 40);
        let mut warn = label(LayerId::TIMING_PATH, None, (0.0, 0.0), "-0.2", Anchor::Left);
        if let Primitive::Label { color, .. } = &mut warn.primitive {
            *color = red;
        }
        let s = scene(vec![warn, name(0.0, 2.0, "other")]);
        let mut placer = LabelPlacer::default();
        placer.reset(Rect::new(0, 0, 40, 12), false);
        let layers = s.layer_lookup();
        let out = placer.place(&s, &layers, &camera(1.0), inst(9), FrameContext::default());
        let colours: Vec<(Rgba, bool)> = out.iter().map(|l| (l.color, l.bold)).collect();
        assert_eq!(colours, [(red, false), (Tone::Dim.rgba(WHITE), false)]);
    }

    #[test]
    fn boxes_select_the_names_inside_them() {
        let assign = Some(DesignRef::Net(M, NetId(1)));
        let port = Some(DesignRef::Port(M, PortId(0)));
        let gate = SceneItem {
            layer: LayerId::BLOCKS,
            design_ref: inst(1),
            primitive: Primitive::Symbol(Box::new(SymbolData {
                min: Point::new(12.0, 0.0),
                max: Point::new(20.0, 6.0),
                kind: GateKind::Mux,
                pin_ys_left: vec![],
                pin_ys_right: vec![],
                stroke: WHITE,
                fill: None,
            })),
        };
        let s = scene(vec![
            rect(LayerId::BLOCKS, inst(0), [0.0, 0.0, 10.0, 6.0]),
            name(2.0, 3.0, "a"),
            gate,
            name(14.0, 3.0, "s"),
            rect(LayerId::BLOCKS, assign, [22.0, 0.0, 30.0, 6.0]),
            name(24.0, 3.0, "y"),
            rect(LayerId::PORTS, port, [32.0, 0.0, 39.0, 2.0]),
            name(34.0, 1.0, "clk"),
            // An assign with no net to name.
            rect(LayerId::BLOCKS, None, [0.0, 7.0, 10.0, 11.0]),
            name(2.0, 9.0, "n"),
        ]);
        for (r, want) in [(inst(0), "a"), (inst(1), "s"), (assign, "y"), (port, "clk")] {
            assert_eq!(bold(&s, r), [want]);
        }
        assert!(
            bold(&s, None).is_empty(),
            "no selection, not even of a box without a ref"
        );
    }

    #[test]
    fn bus_widths_pin_names_and_own_refs_follow_selection() {
        let net = Some(DesignRef::Net(M, NetId(0)));
        let port = Some(DesignRef::Port(M, PortId(0)));
        let marker = |x, y| SceneItem {
            layer: LayerId::PINS,
            design_ref: port,
            primitive: Primitive::Marker {
                pos: Point::new(x, y),
                kind: MarkerKind::PortIn,
                color: WHITE,
            },
        };
        let bus = SceneItem {
            layer: LayerId::BUSES,
            design_ref: net,
            primitive: Primitive::Polyline {
                points: vec![Point::new(20.0, 2.0), Point::new(30.0, 2.0)],
                is_bus: true,
                stroke: WHITE,
            },
        };
        let s = scene(vec![
            rect(LayerId::BLOCKS, inst(0), [0.0, 0.0, 10.0, 6.0]),
            // A width sits up and right of the output it labels: on the edge
            // of its driver, or on the end of its net.
            name(11.0, 1.0, "[3:0]"),
            bus,
            name(31.0, 1.0, "[7:0]"),
            // A P&R pin name follows its marker within 1.5.
            marker(20.0, 8.0),
            pnr(21.0, 8.0, "io"),
            marker(30.0, 8.0),
            pnr(32.0, 8.0, "far"),
            label(LayerId::PNR_LABELS, net, (20.0, 10.0), "own", Anchor::Left),
        ]);
        assert_eq!(bold(&s, inst(0)), ["[3:0]"]);
        assert_eq!(bold(&s, net), ["[7:0]", "own"]);
        assert_eq!(bold(&s, port), ["io"]);
        // Zoomed out only the selected width shows, past its driver's border.
        let out = run(&s, camera(0.5), inst(0), LabelMode::Auto);
        assert_eq!(at(&out), ["[3:0]@6,0", "io@10,4", "far@16,4", "own@10,5"]);
    }

    #[test]
    fn hiding_blocks_keeps_titles_titles() {
        let mut s = scene(vec![
            rect(LayerId::BLOCKS, inst(0), [0.0, 0.0, 20.0, 8.0]),
            label(LayerId::LABELS, None, (10.0, 1.0), "u_core", Anchor::Center),
            name(2.0, 3.0, "clk"),
            name(30.0, 3.0, "note"),
        ]);
        // Zoomed out the pin hides; the free name is no bus width.
        let shown = run(&s, camera(0.5), None, LabelMode::Auto);
        assert_eq!(at(&shown), ["u_core@2,1", "note@15,1"]);
        hide(&mut s, LayerId::BLOCKS);
        assert_eq!(run(&s, camera(0.5), None, LabelMode::Auto), shown);
    }

    #[test]
    fn a_thousand_block_line_finds_owners_on_its_stacking_axis() {
        for column in [true, false] {
            let place = |i: u32| {
                let lo = 10.0 * f64::from(i);
                if column {
                    [0.0, lo, 20.0, lo + 8.0]
                } else {
                    [lo, 0.0, lo + 8.0, 20.0]
                }
            };
            let s = scene(
                (0..1000)
                    .map(|i| rect(LayerId::BLOCKS, inst(i), place(i)))
                    .collect(),
            );
            let mut index = OwnerIndex::default();
            index.build(&s);
            assert_eq!(index.by_y, column);
            for i in 0..1000 {
                let [x0, y0, x1, y1] = place(i);
                let centre = Point::new((x0 + x1) / 2.0, (y0 + y1) / 2.0);
                assert_eq!(
                    index.owner(centre, |_| true).map(|b| b.item),
                    Some(i as usize)
                );
                let gap = if column {
                    Point::new(10.0, y1 + 1.0)
                } else {
                    Point::new(x1 + 1.0, 10.0)
                };
                assert!(index.owner(gap, |_| true).is_none());
            }
        }
        // Titles drawn after every box: only the index knows their owners.
        let mut items: Vec<SceneItem> = (0..1000)
            .map(|i| {
                rect(
                    LayerId::BLOCKS,
                    inst(i),
                    [0.0, 10.0 * f64::from(i), 20.0, 10.0 * f64::from(i) + 8.0],
                )
            })
            .collect();
        items.extend((0..1000).map(|i| {
            label(
                LayerId::LABELS,
                None,
                (10.0, 10.0 * f64::from(i) + 1.0),
                "t",
                Anchor::Center,
            )
        }));
        let s = scene(items);
        let cam = Camera {
            offset_y: 5000.0,
            ..camera(1.0)
        };
        let out = run(&s, cam, inst(501), LabelMode::Auto);
        assert_eq!(at(&out), ["t@10,11", "t@10,1"]);
        assert_eq!(out.iter().map(|l| l.3).collect::<Vec<_>>(), [true, false]);
    }

    #[test]
    fn auto_moves_waveform_badges_inside_whole_or_hides_them() {
        let badge = |x, y, text: &str| label(LayerId::WAVEFORM, None, (x, y), text, Anchor::Left);
        let wide = format!("=0x{}", "F".repeat(38));
        let s = scene(vec![
            badge(33.0, 0.0, "=1"),
            // Moved in to 35, it would touch `=1`.
            badge(37.0, 0.0, "=0x2A"),
            badge(38.0, 1.0, "=0x2A"),
            badge(-2.0, 2.0, "=0x2A"),
            // 41 chars never fit the 40-wide area.
            badge(0.0, 3.0, &wide),
        ]);
        let out = run(&s, camera(1.0), None, LabelMode::Auto);
        assert_eq!(at(&out), ["=1@33,0", "=0x2A@35,1", "=0x2A@0,2"]);
        let all = run(&s, camera(1.0), None, LabelMode::All);
        let wide_at = format!("{wide}@0,3");
        assert_eq!(
            at(&all),
            [
                "=1@33,0",
                "=0x2A@37,0",
                "=0x2A@38,1",
                "=0x2A@-2,2",
                &wide_at
            ]
        );
        assert!(run(&s, camera(1.0), None, LabelMode::Off).is_empty());
    }

    #[test]
    fn names_at_and_past_the_left_edge_place_without_underflow() {
        let s = scene(vec![
            pnr(0.0, 0.0, "edge"),
            pnr(-3.0, 1.0, "clipped"),
            pnr(5.0, 1.0, "next"),
            pnr(-9.0, 2.0, "gone"),
        ]);
        let out = run(&s, camera(1.0), None, LabelMode::Auto);
        assert_eq!(at(&out), ["edge@0,0", "clipped@-3,1", "next@5,1"]);
    }

    #[test]
    fn neighbours_keep_one_free_cell_between_them() {
        let s = scene(vec![
            pnr(0.0, 0.0, "ab"),
            pnr(2.0, 0.0, "cd"),
            pnr(0.0, 1.0, "ef"),
            pnr(3.0, 1.0, "gh"),
            pnr(2.0, 2.0, "ij"),
            pnr(38.0, 0.0, "zz"),
        ]);
        let out = run(&s, camera(1.0), None, LabelMode::Auto);
        assert_eq!(
            at(&out),
            ["ab@0,0", "ef@0,1", "gh@3,1", "ij@2,2", "zz@38,0"]
        );
    }

    #[test]
    fn zoomed_out_names_crossing_either_edge_are_collected() {
        let s = scene(vec![
            // Its world extent is left of the view; its cells are not.
            label(
                LayerId::PNR_LABELS,
                None,
                (-8.0, 4.0),
                "abcdefgh",
                Anchor::Center,
            ),
            label(
                LayerId::PNR_LABELS,
                None,
                (168.0, 8.0),
                "abcdefgh",
                Anchor::Right,
            ),
            label(
                LayerId::PNR_LABELS,
                None,
                (-40.0, 12.0),
                "abcdefgh",
                Anchor::Center,
            ),
        ]);
        for mode in [LabelMode::Auto, LabelMode::All] {
            let out = run(&s, camera(0.25), None, mode);
            assert_eq!(at(&out), ["abcdefgh@-6,1", "abcdefgh@34,2"]);
        }
    }

    #[test]
    fn titles_and_ports_need_an_inner_row_and_cut_to_the_inner_width() {
        let s = scene(vec![
            rect(LayerId::BLOCKS, inst(0), [0.0, 0.0, 22.0, 4.0]),
            label(
                LayerId::LABELS,
                None,
                (11.0, 1.0),
                "u_dec : decoder",
                Anchor::Center,
            ),
            rect(LayerId::PORTS, None, [30.0, 0.0, 38.0, 2.0]),
            name(32.0, 1.0, "instr_long"),
        ]);
        let auto = |zoom| at(&run(&s, camera(zoom), None, LabelMode::Auto));
        assert_eq!(auto(1.0), ["u_dec : decoder@4,1", "instr…@32,1"]);
        // The title steps off the top border and is cut; the port has no inner row.
        assert_eq!(auto(0.5), ["u_dec : d…@1,1"]);
        assert!(auto(0.25).is_empty());
        let all = run(&s, camera(0.5), None, LabelMode::All);
        assert_eq!(at(&all), ["u_dec : decoder@-2,0", "instr_long@16,0"]);
    }

    #[test]
    fn gate_text_is_kept_from_selected_pins_but_not_from_overlays() {
        let s = scene(vec![
            rect(LayerId::BLOCKS, inst(0), [0.0, 0.0, 12.0, 4.0]),
            name(1.0, 2.0, "sel"),
            label(LayerId::TIMING_PATH, None, (6.0, 2.0), "warn", Anchor::Left),
        ]);
        let mut placer = LabelPlacer::default();
        for (mux, want) in [(false, &["warn", "sel"][..]), (true, &["warn"])] {
            placer.reset(Rect::new(0, 0, 40, 12), false);
            if mux {
                placer.reserve_symbol_text(4, 7, 2);
            }
            let out = placed(
                &mut placer,
                &s,
                camera(1.0),
                inst(0),
                FrameContext::default(),
            );
            assert_eq!(out.into_iter().map(|l| l.0).collect::<Vec<_>>(), want);
        }
    }

    #[test]
    fn optical_die_hides_unselected_physical_names_on_pixel_surfaces() {
        let sel = Some(DesignRef::PhysicalNet(1));
        let phys = |y, r, text| label(LayerId::PHYS_BASE, r, (1.0, y), text, Anchor::Left);
        let mut s = scene(vec![
            phys(1.0, None, "TEXT"),
            phys(2.0, Some(DesignRef::PhysicalNet(0)), "pin"),
            phys(3.0, sel, "sel"),
        ]);
        let bounds = Aabb::new(0.0, 0.0, 40.0, 12.0);
        s.die_map = Some(Arc::new(DieMap {
            bounds,
            width: 1,
            height: 1,
            tiles: vec![DieTile::default()],
        }));
        let area = Rect::new(0, 0, 40, 12);
        let shown = |optical_surface, die_view, zoom, label_mode| {
            let mut placer = LabelPlacer::default();
            placer.reset(area, optical_surface);
            let ctx = FrameContext {
                die_view,
                label_mode,
                ..Default::default()
            };
            let out = placed(&mut placer, &s, camera(zoom), sel, ctx);
            out.into_iter().map(|l| l.0).collect::<Vec<_>>()
        };
        let all = ["sel", "pin", "TEXT"];
        for (zoom, over) in [(1.0, true), (3.0, true), (3.6, false)] {
            assert_eq!(
                die_blend(bounds, &camera(zoom), area) > OPTICAL_HIDE_BLEND,
                over
            );
            let want: &[&str] = if over { &["sel"] } else { &all };
            assert_eq!(shown(true, true, zoom, LabelMode::Auto), want);
            // The CAD view, Box and Braille draw no die; All hides nothing.
            assert_eq!(shown(true, false, zoom, LabelMode::Auto), all);
            assert_eq!(shown(false, true, zoom, LabelMode::Auto), all);
            assert_eq!(
                shown(true, true, zoom, LabelMode::All),
                ["TEXT", "pin", "sel"]
            );
        }
    }

    #[test]
    fn physical_cells_own_names_through_their_outline_only() {
        let cell = |i| Some(DesignRef::PhysicalCell(i));
        let mut obs = rect(LayerId::PHYS_BASE, cell(0), [2.0, 1.0, 39.0, 3.0]);
        if let Primitive::Rect { fill, .. } = &mut obs.primitive {
            *fill = Some(WHITE);
        }
        let s = scene(vec![
            rect(BOUNDARY, cell(0), [0.0, 0.0, 10.0, 4.0]),
            obs,
            label(
                LayerId::PHYS_BASE,
                cell(0),
                (5.0, 2.0),
                "u_alu_core",
                Anchor::Center,
            ),
            // A collapsed instance box owns its name when no outline is drawn.
            rect(LayerId::PHYS_BASE, cell(1), [0.0, 5.0, 10.0, 9.0]),
            label(
                LayerId::PHYS_BASE,
                cell(1),
                (5.0, 7.0),
                "u_regs",
                Anchor::Center,
            ),
            // Without LEF a component has no outline, and its name is drawn whole.
            label(
                LayerId::PHYS_BASE,
                cell(2),
                (12.0, 10.0),
                "u_no_lef_macro",
                Anchor::Left,
            ),
        ]);
        let out = run(&s, camera(1.0), None, LabelMode::Auto);
        assert_eq!(
            at(&out),
            ["u_alu_co…@1,2", "u_regs@2,7", "u_no_lef_macro@12,10"]
        );
    }

    #[test]
    fn off_hides_every_name_and_all_every_visible_one() {
        let mut s = scene(vec![
            pnr(0.0, 0.0, "first"),
            pnr(2.0, 0.0, "second"),
            label(LayerId::STD_CELLS, None, (0.0, 3.0), "hidden", Anchor::Left),
        ]);
        hide(&mut s, LayerId::STD_CELLS);
        assert_eq!(texts(&s, 1.0, None), ["first"]);
        let all = run(&s, camera(1.0), None, LabelMode::All);
        assert_eq!(at(&all), ["first@0,0", "second@2,0"]);
        assert!(run(&s, camera(1.0), None, LabelMode::Off).is_empty());
    }
}
