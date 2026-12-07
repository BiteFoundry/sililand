//! Kitty and Sixel surfaces: the rasterized scene sent as a terminal image.

use ratatui::buffer::Buffer;
use ratatui::layout::{Rect, Size};
use ratatui::style::Style;
use ratatui::widgets::Widget;
use ratatui_image::Image;
use ratatui_image::picker::Picker;
use ratatui_image::protocol::Protocol;
use ratatui_image::protocol::kitty::Kitty;
use ratatui_image::protocol::sixel::Sixel;

use super::raster::rasterize_scene;
use super::{RenderSurface, SurfaceKind};
use crate::ir::DesignRef;
use crate::scene::{Camera, Scene};

/// One Kitty image id for the canvas: each frame replaces the previous
/// image instead of piling new ones up in the terminal.
const KITTY_IMAGE_ID: u32 = 0x0053_494C;

#[derive(Debug, Clone)]
pub struct GfxSurface {
    kind: SurfaceKind,
    font_size: (u16, u16),
    in_tmux: bool,
}

impl GfxSurface {
    /// `kind` is [`SurfaceKind::Kitty`] or [`SurfaceKind::Sixel`]; the
    /// picker supplies the terminal's cell size in pixels.
    pub fn new(kind: SurfaceKind, picker: &Picker, in_tmux: bool) -> Self {
        let font = picker.font_size();
        Self {
            kind,
            font_size: (font.width, font.height),
            in_tmux,
        }
    }
}

impl RenderSurface for GfxSurface {
    fn kind(&self) -> SurfaceKind {
        self.kind
    }

    fn render(
        &mut self,
        scene: &Scene,
        camera: &Camera,
        highlight: Option<DesignRef>,
        area: Rect,
        buf: &mut Buffer,
    ) {
        if area.is_empty() {
            return;
        }
        let image = rasterize_scene(scene, camera, highlight, area, self.font_size);
        let size = Size::new(area.width, area.height);
        let kitty_id = KITTY_IMAGE_ID ^ ((u32::from(area.x) << 16) | u32::from(area.y));
        let protocol = match self.kind {
            SurfaceKind::Kitty => {
                Kitty::new(image, size, kitty_id, self.in_tmux, false, false).map(Protocol::Kitty)
            }
            _ => Sixel::new(image, size, self.in_tmux).map(Protocol::Sixel),
        };
        match protocol {
            Ok(protocol) => Image::new(&protocol).render(area, buf),
            Err(e) => {
                let msg = format!("{} image encoding failed: {e}", self.kind.label());
                buf.set_stringn(area.x, area.y, msg, usize::from(area.width), Style::new());
            }
        }
    }
}
