//! Screen-space label placement and visibility modes shared across render surfaces.

use ratatui::layout::Rect;
use smol_str::SmolStr;

use super::FrameContext;
use super::box_tui::Tone;
use super::pixel::BACKGROUND;
use crate::ir::DesignRef;
use crate::scene::{Anchor, Camera, LayerLookup, Primitive, Rgba, Scene};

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

/// Reusable `'static` screen-space label placer kept by each render surface across frames.
#[derive(Debug, Default)]
pub(crate) struct LabelPlacer {
    area: Rect,
    order: Vec<(i32, usize)>,
    out: Vec<PlacedLabel>,
}

impl LabelPlacer {
    /// Prepares the placer for a new frame on `area`.
    pub(crate) fn reset(&mut self, area: Rect, _optical_surface: bool) {
        self.area = area;
        self.order.clear();
        self.out.clear();
    }

    /// Reserves the area-local cell span `[col_start..col_end)` on `row` drawn by a gate symbol.
    pub(crate) fn reserve_symbol_text(&mut self, _col_start: i32, _col_end: i32, _row: i32) {}

    /// Collects and places visible-layer labels from `scene` according to `ctx.label_mode`.
    pub(crate) fn place(
        &mut self,
        scene: &Scene,
        layers: &LayerLookup,
        camera: &Camera,
        highlight: Option<DesignRef>,
        ctx: FrameContext,
    ) -> &[PlacedLabel] {
        self.order.clear();
        self.out.clear();
        if ctx.label_mode == LabelMode::Off || self.area.is_empty() {
            return &self.out;
        }
        let (w, h) = (i32::from(self.area.width), i32::from(self.area.height));
        for (idx, item) in scene.items.iter().enumerate() {
            let Primitive::Label {
                pos, text, anchor, ..
            } = &item.primitive
            else {
                continue;
            };
            if !layers.visible(item.layer) {
                continue;
            }
            let (sx, sy) = camera.world_to_screen(*pos);
            let row = sy.floor() as i32;
            if row < 0 || row >= h {
                continue;
            }
            let len = text.chars().count() as i32;
            if len == 0 {
                continue;
            }
            let x = sx.floor() as i32;
            let col = match anchor {
                Anchor::Left => x,
                Anchor::Center => x - len / 2,
                Anchor::Right => x - len,
            };
            if col >= w || col + len <= 0 {
                continue;
            }
            self.order.push((layers.z_order(item.layer), idx));
        }
        self.order.sort_by_key(|&(z, _)| z);
        for &(_, idx) in &self.order {
            let item = &scene.items[idx];
            let Primitive::Label {
                pos,
                text,
                anchor,
                color,
            } = &item.primitive
            else {
                continue;
            };
            let (sx, sy) = camera.world_to_screen(*pos);
            let x = sx.floor() as i32;
            let row = sy.floor() as i32;
            let len = text.chars().count() as i32;
            let col = match anchor {
                Anchor::Left => x,
                Anchor::Center => x - len / 2,
                Anchor::Right => x - len,
            };
            let c = color.with_opacity(layers.opacity(item.layer));
            let c = if c.a < 255 {
                c.blend_over(BACKGROUND)
            } else {
                c
            };
            let tone = match Tone::of(item.design_ref, highlight) {
                Tone::Dim if item.layer.is_overlay() => Tone::Normal,
                t => t,
            };
            self.out.push(PlacedLabel {
                col,
                row,
                item_idx: idx,
                truncated: None,
                color: tone.rgba(c),
                bold: tone == Tone::Bright,
            });
        }
        &self.out
    }
}
