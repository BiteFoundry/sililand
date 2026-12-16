use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

use super::labels::{LabelPlacer, PlacedLabel};
use super::pixel::BACKGROUND;
use super::{FrameContext, LabelMode};
use crate::ir::DesignRef;
use crate::scene::{
    Camera, LayerLookup, MarkerKind, Point, Primitive, Rgba, Scene, SceneSortScratch, SymbolData,
};

pub(super) const HIGHLIGHT_RGBA: Rgba = Rgba::rgb(255, 214, 0);
const HIGHLIGHT: Color = Color::Rgb(HIGHLIGHT_RGBA.r, HIGHLIGHT_RGBA.g, HIGHLIGHT_RGBA.b);

const UP: u8 = 1;
const DOWN: u8 = 2;
const LEFT: u8 = 4;
const RIGHT: u8 = 8;

/// Wire glyphs indexed by the direction bits of a cell, then by
/// `h_bus | v_bus << 1`: [single, horizontal bus, vertical bus, both bus].
const WIRE_GLYPHS: [[&str; 4]; 16] = [
    ["─", "═", "─", "═"], // none
    ["│", "│", "║", "║"], // up
    ["│", "│", "║", "║"], // down
    ["│", "│", "║", "║"], // up down
    ["─", "═", "─", "═"], // left
    ["┘", "╛", "╜", "╝"], // up left
    ["┐", "╕", "╖", "╗"], // down left
    ["┤", "╡", "╢", "╣"], // up down left
    ["─", "═", "─", "═"], // right
    ["└", "╘", "╙", "╚"], // up right
    ["┌", "╒", "╓", "╔"], // down right
    ["├", "╞", "╟", "╠"], // up down right
    ["─", "═", "─", "═"], // left right
    ["┴", "╧", "╨", "╩"], // up left right
    ["┬", "╤", "╥", "╦"], // down left right
    ["┼", "╪", "╫", "╬"], // all
];

/// Wire connections accumulated per screen cell so touching and crossing
/// wires merge into one glyph; a bus on an axis wins over a 1-bit wire.
#[derive(Debug, Default, Clone, Copy)]
struct WireCell {
    dirs: u8,
    h_bus: bool,
    v_bus: bool,
}

impl WireCell {
    fn glyph(self) -> &'static str {
        WIRE_GLYPHS[usize::from(self.dirs)][usize::from(self.h_bus) | usize::from(self.v_bus) << 1]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tone {
    Normal,
    Bright,
    Dim,
}

impl Tone {
    pub(super) fn of(item: Option<DesignRef>, highlight: Option<DesignRef>) -> Self {
        match highlight {
            None => Tone::Normal,
            Some(target) if item == Some(target) => Tone::Bright,
            Some(_) => Tone::Dim,
        }
    }

    pub(super) fn style(self, c: Rgba) -> Style {
        match self {
            Tone::Normal => Style::new().fg(rgb(c)).remove_modifier(Modifier::BOLD),
            Tone::Bright => Style::new().fg(HIGHLIGHT).add_modifier(Modifier::BOLD),
            Tone::Dim => Style::new().fg(dim(c)).remove_modifier(Modifier::BOLD),
        }
    }

    fn fill(self, c: Rgba) -> Color {
        match self {
            Tone::Dim => dim(c),
            Tone::Normal | Tone::Bright => rgb(c),
        }
    }

    /// The fill colour as RGBA: only dimming changes a fill, as in [`Tone::fill`].
    pub(super) fn fill_rgba(self, c: Rgba) -> Rgba {
        match self {
            Tone::Dim => Tone::Dim.rgba(c),
            Tone::Normal | Tone::Bright => c,
        }
    }

    /// The stroke colour as RGBA, for the pixel surfaces.
    pub(super) fn rgba(self, c: Rgba) -> Rgba {
        match self {
            Tone::Normal => c,
            Tone::Bright => HIGHLIGHT_RGBA,
            Tone::Dim => Rgba {
                r: c.r / 3,
                g: c.g / 3,
                b: c.b / 3,
                a: c.a,
            },
        }
    }
}

pub(super) fn rgb(c: Rgba) -> Color {
    Color::Rgb(c.r, c.g, c.b)
}

fn dim(c: Rgba) -> Color {
    Color::Rgb(c.r / 3, c.g / 3, c.b / 3)
}

fn marker_glyph(kind: MarkerKind) -> &'static str {
    match kind {
        MarkerKind::Junction => "●",
        MarkerKind::ArrowRight | MarkerKind::PortOut => "▶",
        MarkerKind::ArrowLeft => "◀",
        MarkerKind::PortIn => "▷",
        MarkerKind::PortInOut => "◆",
        MarkerKind::Via => "◈",
    }
}

/// Draws the scene items visible through `camera` into `area` of `buf`.
/// One world unit is one cell at zoom 1; label text is never scaled.
pub fn render_box(
    scene: &Scene,
    camera: &Camera,
    highlight: Option<DesignRef>,
    area: Rect,
    buf: &mut Buffer,
) {
    BoxScratch::default().render(scene, camera, highlight, area, buf, FrameContext::default());
}

/// Everything a text surface's frame depends on besides the cells it draws over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TextFrameKey {
    scene_gen: u64,
    camera: [u64; 3],
    highlight: Option<DesignRef>,
    area: Rect,
    die_view: bool,
    label_mode: LabelMode,
}

impl TextFrameKey {
    pub(super) fn new(
        camera: &Camera,
        highlight: Option<DesignRef>,
        area: Rect,
        ctx: FrameContext,
    ) -> Self {
        Self {
            scene_gen: ctx.scene_gen,
            camera: [camera.offset_x, camera.offset_y, camera.zoom].map(f64::to_bits),
            highlight,
            area,
            die_view: ctx.die_view,
            label_mode: ctx.label_mode,
        }
    }
}

/// A text surface's last frame: its area's cells before it drew and after.
/// The same key over the same cells draws the same cells, so such a frame
/// copies them back row by row instead.
#[derive(Debug, Default)]
pub(super) struct TextFrameCache {
    key: Option<TextFrameKey>,
    before: Vec<Cell>,
    after: Vec<Cell>,
}

impl TextFrameCache {
    /// Puts the frame for `key` in `buf`: the cells of the last frame when
    /// it had this key over these cells, else what `draw` draws. A scene
    /// generation of 0 always draws.
    pub(super) fn render(
        &mut self,
        key: TextFrameKey,
        buf: &mut Buffer,
        draw: impl FnOnce(&mut Buffer),
    ) {
        let area = key.area;
        if key.scene_gen == 0 || area.is_empty() || buf.area.intersection(area) != area {
            self.key = None;
            draw(buf);
            return;
        }
        let (stride, width) = (usize::from(buf.area.width), usize::from(area.width));
        let origin = buf.index_of(area.x, area.y);
        let rows = move || {
            (0..usize::from(area.height))
                .map(move |r| origin + r * stride..origin + r * stride + width)
        };
        let content = &mut buf.content;
        if self.key == Some(key)
            && rows()
                .zip(self.before.chunks(width))
                .all(|(r, b)| content[r] == *b)
        {
            for (r, a) in rows().zip(self.after.chunks(width)) {
                content[r].clone_from_slice(a);
            }
            return;
        }
        self.key = None;
        self.before.clear();
        for r in rows() {
            self.before.extend_from_slice(&buf.content[r]);
        }
        draw(buf);
        self.after.clear();
        for r in rows() {
            self.after.extend_from_slice(&buf.content[r]);
        }
        self.key = Some(key);
    }
}

/// What [`render_box`] needs besides the buffer, kept by the Box surface
/// from frame to frame.
#[derive(Debug, Default)]
pub(super) struct BoxScratch {
    wires: Vec<WireCell>,
    visible: Vec<(i32, usize)>,
    sort: SceneSortScratch,
    placer: LabelPlacer,
}

impl BoxScratch {
    pub(super) fn render(
        &mut self,
        scene: &Scene,
        camera: &Camera,
        highlight: Option<DesignRef>,
        area: Rect,
        buf: &mut Buffer,
        ctx: FrameContext,
    ) {
        let view = camera.viewport_aabb(f64::from(area.width), f64::from(area.height));
        self.wires.clear();
        self.wires.resize(
            usize::from(area.width) * usize::from(area.height),
            WireCell::default(),
        );
        self.placer.reset(area, false);
        let layers = scene.visible_items_into_with_scratch(view, &mut self.visible, &mut self.sort);
        let mut painter = Painter {
            camera,
            area,
            buf,
            wires: &mut self.wires,
            wires_dirty: false,
        };
        draw_items(
            scene,
            &self.visible,
            &layers,
            highlight,
            &mut painter,
            &mut self.placer,
        );
        let placed = self.placer.place(scene, &layers, camera, highlight, ctx);
        for p in placed {
            draw_placed_label(area, buf, p, p.text(scene), None);
        }
    }
}

fn draw_items(
    scene: &Scene,
    visible: &[(i32, usize)],
    layers: &LayerLookup,
    highlight: Option<DesignRef>,
    painter: &mut Painter,
    placer: &mut LabelPlacer,
) {
    let mut prev_layer = None;
    for item in visible.iter().map(|&(_, idx)| &scene.items[idx]) {
        let apart = item.layer.is_layout() || item.layer.is_overlay();
        if apart && prev_layer != Some(item.layer) && painter.wires_dirty {
            // Keep metal layers independent so un-via'd M1/M2 crossings do not
            // fuse into a junction glyph, nor overlay lines with the wires below.
            painter.wires.fill(WireCell::default());
            painter.wires_dirty = false;
        }
        prev_layer = Some(item.layer);
        let layer_op = layers.opacity(item.layer);
        let apply_op = |c: Rgba| {
            let c = c.with_opacity(layer_op);
            if c.a < 255 {
                c.blend_over(BACKGROUND)
            } else {
                c
            }
        };
        let tone = match Tone::of(item.design_ref, highlight) {
            Tone::Dim if item.layer.is_overlay() => Tone::Normal,
            t => t,
        };
        match &item.primitive {
            Primitive::Rect {
                min,
                max,
                fill,
                stroke,
                double_border,
            } => {
                let mut style = tone.style(apply_op(*stroke));
                if let Some(fill) = fill {
                    style = style.bg(tone.fill(apply_op(*fill)));
                }
                painter.rect(*min, *max, fill.is_some(), *double_border, style);
            }
            Primitive::Polygon {
                points,
                fill,
                stroke,
            } => {
                let mut style = tone.style(apply_op(*stroke));
                if let Some(fill) = fill {
                    style = style.bg(tone.fill(apply_op(*fill)));
                }
                painter.polyline(points, false, style);
                if let (Some(&first), Some(&last)) = (points.first(), points.last())
                    && first != last
                {
                    painter.polyline(&[last, first], false, style);
                }
            }
            Primitive::Polyline {
                points,
                is_bus,
                stroke,
            } => painter.polyline(points, *is_bus, tone.style(apply_op(*stroke))),
            Primitive::Marker { pos, kind, color } => {
                let (x, y) = painter.cell(*pos);
                painter.put(x, y, marker_glyph(*kind), tone.style(apply_op(*color)));
            }
            Primitive::Label { .. } => {}
            Primitive::Symbol(sym) => {
                let mut style = tone.style(apply_op(sym.stroke));
                if let Some(fill) = sym.fill {
                    style = style.bg(tone.fill(apply_op(fill)));
                }
                painter.rect(sym.min, sym.max, sym.fill.is_some(), false, style);
                let (col, row, text) = symbol_text(painter.camera, sym);
                put_text(painter.area, painter.buf, (col, row), text, style);
                if !text.is_empty() {
                    placer.reserve_symbol_text(col, col + text.chars().count() as i32, row);
                }
            }
        }
    }
}

/// The gate text of `sym` cut to the cells between its borders, centred
/// there, with its first cell `(col, row)` in area-local coordinates.
pub(super) fn symbol_text(camera: &Camera, sym: &SymbolData) -> (i32, i32, &'static str) {
    let cell = |p: Point| {
        let (x, y) = camera.world_to_screen(p);
        (x.floor() as i32, y.floor() as i32)
    };
    let ((x0, y0), (x1, y1)) = (cell(sym.min), cell(sym.max));
    let inner = (x1 - x0 - 1).max(0);
    let text = sym.kind.symbol_text();
    let end = text
        .char_indices()
        .nth(inner as usize)
        .map_or(text.len(), |(i, _)| i);
    let text = &text[..end];
    let start = x0 + 1 + (inner - text.chars().count() as i32) / 2;
    (start, (y0 + y1) / 2, text)
}

/// Writes one placed label into `buf`, clipped to `area`. A `backdrop`
/// becomes the background of its cells unless the text is only whitespace.
pub(super) fn draw_placed_label(
    area: Rect,
    buf: &mut Buffer,
    placed: &PlacedLabel,
    text: &str,
    backdrop: Option<Rgba>,
) {
    let mut style = Style::new().fg(rgb(placed.color));
    style = if placed.bold {
        style.add_modifier(Modifier::BOLD)
    } else {
        style.remove_modifier(Modifier::BOLD)
    };
    if let Some(bg) = backdrop.filter(|_| !text.trim().is_empty()) {
        style = style.bg(rgb(bg));
    }
    put_text(area, buf, (placed.col, placed.row), text, style);
}

/// Writes `text` one char per cell from the area-local cell `(col, row)`,
/// clipped to `area`.
pub(super) fn put_text(
    area: Rect,
    buf: &mut Buffer,
    (col, row): (i32, i32),
    text: &str,
    style: Style,
) {
    let y = i32::from(area.y) + row;
    if y < i32::from(area.top()) || y >= i32::from(area.bottom()) {
        return;
    }
    let left = i32::from(area.left());
    let right = i32::from(area.right());
    let start = i32::from(area.x) + col;
    let mut utf8 = [0u8; 4];
    for (i, ch) in text.chars().enumerate() {
        let x = start + i as i32;
        if x >= left
            && x < right
            && let Some(cell) = buf.cell_mut((x as u16, y as u16))
        {
            cell.set_symbol(ch.encode_utf8(&mut utf8)).set_style(style);
        }
    }
}

struct Painter<'a> {
    camera: &'a Camera,
    area: Rect,
    buf: &'a mut Buffer,
    /// One cell per area cell, row-major.
    wires: &'a mut [WireCell],
    /// Whether a wire has been drawn into `wires` since they were cleared.
    wires_dirty: bool,
}

impl Painter<'_> {
    /// Screen cell (absolute buffer coordinates) containing a world point.
    fn cell(&self, p: Point) -> (i32, i32) {
        let (sx, sy) = self.camera.world_to_screen(p);
        (
            i32::from(self.area.x) + sx.floor() as i32,
            i32::from(self.area.y) + sy.floor() as i32,
        )
    }

    /// Inclusive cell span `lo..=hi` clipped to the area along one axis.
    fn clip(&self, lo: i32, hi: i32, horizontal: bool) -> std::ops::RangeInclusive<i32> {
        let (start, end) = if horizontal {
            (self.area.left(), self.area.right())
        } else {
            (self.area.top(), self.area.bottom())
        };
        lo.max(i32::from(start))..=hi.min(i32::from(end) - 1)
    }

    fn put(&mut self, x: i32, y: i32, glyph: &str, style: Style) {
        let inside = self.clip(x, x, true).contains(&x) && self.clip(y, y, false).contains(&y);
        if inside && let Some(cell) = self.buf.cell_mut((x as u16, y as u16)) {
            cell.set_symbol(glyph).set_style(style);
        }
    }

    fn rect(&mut self, min: Point, max: Point, filled: bool, double: bool, style: Style) {
        let (ax, ay) = self.cell(min);
        let (bx, by) = self.cell(max);
        let (x0, x1, y0, y1) = (ax.min(bx), ax.max(bx), ay.min(by), ay.max(by));
        let g = if double {
            ["╔", "╗", "╚", "╝", "═", "║"]
        } else {
            ["┌", "┐", "└", "┘", "─", "│"]
        };
        for y in self.clip(y0, y1, false) {
            if !filled && y != y0 && y != y1 {
                // Only the two sides of an unfilled rect's middle rows.
                self.put(x0, y, g[5], style);
                self.put(x1, y, g[5], style);
                continue;
            }
            for x in self.clip(x0, x1, true) {
                let glyph = match (x == x0, x == x1, y == y0, y == y1) {
                    (true, _, true, _) => g[0],
                    (_, true, true, _) => g[1],
                    (true, _, _, true) => g[2],
                    (_, true, _, true) => g[3],
                    (_, _, true, _) | (_, _, _, true) => g[4],
                    (true, _, _, _) | (_, true, _, _) => g[5],
                    _ => " ",
                };
                self.put(x, y, glyph, style);
            }
        }
    }

    fn polyline(&mut self, points: &[Point], is_bus: bool, style: Style) {
        for seg in points.windows(2) {
            let (x0, y0) = self.cell(seg[0]);
            let (x1, y1) = self.cell(seg[1]);
            // Orthogonal segments are a single run; any other segment is drawn
            // as an L: horizontal first, then vertical.
            self.run(x0, x1, y0, true, is_bus, style);
            self.run(y0, y1, x1, false, is_bus, style);
        }
    }

    fn run(
        &mut self,
        from: i32,
        to: i32,
        fixed: i32,
        horizontal: bool,
        is_bus: bool,
        style: Style,
    ) {
        if from == to {
            return;
        }
        let (lo, hi) = (from.min(to), from.max(to));
        let (back, forward) = if horizontal {
            (LEFT, RIGHT)
        } else {
            (UP, DOWN)
        };
        let (ax, ay) = (i32::from(self.area.x), i32::from(self.area.y));
        let (w, h) = (i32::from(self.area.width), i32::from(self.area.height));
        for i in self.clip(lo, hi, horizontal) {
            let (x, y) = if horizontal { (i, fixed) } else { (fixed, i) };
            // `clip` bounds the run's own axis; a run off the area's other
            // axis has nothing to draw.
            if !(ay..ay + h).contains(&y) || !(ax..ax + w).contains(&x) {
                continue;
            }
            self.wires_dirty = true;
            let cell = &mut self.wires[(y - ay) as usize * w as usize + (x - ax) as usize];
            if i > lo {
                cell.dirs |= back;
            }
            if i < hi {
                cell.dirs |= forward;
            }
            if horizontal {
                cell.h_bus |= is_bus;
            } else {
                cell.v_bus |= is_bus;
            }
            let glyph = cell.glyph();
            self.put(x, y, glyph, style);
        }
    }
}
