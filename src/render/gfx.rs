//! Kitty and Sixel surfaces: the rasterized scene sent as a terminal image.

use ratatui::buffer::Buffer;
use ratatui::layout::{Rect, Size};
use ratatui::style::Style;
use ratatui::widgets::Widget;
use ratatui_image::Image;
use ratatui_image::picker::{Capability, Picker};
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

/// Everything a frame's image depends on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GfxFrameKey {
    scene_gen: u64,
    camera: [u64; 3],
    highlight: Option<DesignRef>,
    area: Rect,
    font_size: (u16, u16),
}

#[derive(Clone)]
pub struct GfxSurface {
    kind: SurfaceKind,
    font_size: (u16, u16),
    in_tmux: bool,
    /// Kitty transmission options the terminal confirmed.
    compress: bool,
    shm: bool,
    scene_gen: u64,
    obscured: bool,
    /// The last frame's encoded image; it is what the terminal now holds.
    last: Option<(GfxFrameKey, Protocol)>,
}

impl std::fmt::Debug for GfxSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GfxSurface")
            .field("kind", &self.kind)
            .field("font_size", &self.font_size)
            .field("in_tmux", &self.in_tmux)
            .field("compress", &self.compress)
            .field("shm", &self.shm)
            .field("scene_gen", &self.scene_gen)
            .field("obscured", &self.obscured)
            .finish_non_exhaustive()
    }
}

impl GfxSurface {
    /// `kind` is [`SurfaceKind::Kitty`] or [`SurfaceKind::Sixel`]; the
    /// picker supplies the terminal's cell size in pixels and which Kitty
    /// transmission options it answered.
    pub fn new(kind: SurfaceKind, picker: &Picker, in_tmux: bool) -> Self {
        let font = picker.font_size();
        let caps = picker.capabilities();
        Self {
            kind,
            font_size: (font.width, font.height),
            in_tmux,
            compress: caps.contains(&Capability::KittyCompression),
            shm: caps.contains(&Capability::KittySharedMemory),
            scene_gen: 0,
            obscured: false,
            last: None,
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
        let key = GfxFrameKey {
            scene_gen: self.scene_gen,
            camera: [camera.offset_x, camera.offset_y, camera.zoom].map(f64::to_bits),
            highlight,
            area,
            font_size: self.font_size,
        };
        // Under an overlay the transmit cell may be overwritten, so the frame
        // is neither served from nor kept in the cache, and uses no shared
        // memory object that nobody would read.
        let cacheable = self.scene_gen != 0 && !self.obscured;
        if let Some((last, protocol)) = &self.last
            && cacheable
            && *last == key
        {
            Image::new(protocol).render(area, buf);
            return;
        }
        // Any new image replaces what the terminal holds under this id.
        self.last = None;
        let image = rasterize_scene(scene, camera, highlight, area, self.font_size);
        let size = Size::new(area.width, area.height);
        let kitty_id = KITTY_IMAGE_ID ^ ((u32::from(area.x) << 16) | u32::from(area.y));
        let protocol = match self.kind {
            SurfaceKind::Kitty => {
                let shm = self.shm && !self.obscured;
                Kitty::new(image, size, kitty_id, self.in_tmux, self.compress, shm)
                    .map(Protocol::Kitty)
            }
            _ => Sixel::new(image, size, self.in_tmux).map(Protocol::Sixel),
        };
        match protocol {
            Ok(protocol) => {
                Image::new(&protocol).render(area, buf);
                if cacheable {
                    self.last = Some((key, protocol));
                }
            }
            Err(e) => {
                let msg = format!("{} image encoding failed: {e}", self.kind.label());
                buf.set_stringn(area.x, area.y, msg, usize::from(area.width), Style::new());
            }
        }
    }

    fn set_scene_generation(&mut self, generation: u64) {
        self.scene_gen = generation;
    }

    fn set_overlay_obscured(&mut self, obscured: bool) {
        self.obscured = obscured;
    }
}
