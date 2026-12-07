pub mod box_tui;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::ir::DesignRef;
use crate::scene::{Camera, Scene};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceKind {
    Box,
    Braille,
    HalfBlock,
    Kitty,
    Sixel,
}

impl SurfaceKind {
    pub fn label(self) -> &'static str {
        match self {
            SurfaceKind::Box => "Box",
            SurfaceKind::Braille => "Braille",
            SurfaceKind::HalfBlock => "HalfBlock",
            SurfaceKind::Kitty => "Kitty",
            SurfaceKind::Sixel => "Sixel",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SurfaceArg {
    #[default]
    Auto,
    Box,
    Braille,
    HalfBlock,
    Kitty,
    Sixel,
}

pub trait RenderSurface {
    fn kind(&self) -> SurfaceKind;

    fn render(
        &mut self,
        scene: &Scene,
        camera: &Camera,
        highlight: Option<DesignRef>,
        area: Rect,
        buf: &mut Buffer,
    );
}

#[derive(Debug, Default)]
pub struct BoxSurface;

impl RenderSurface for BoxSurface {
    fn kind(&self) -> SurfaceKind {
        SurfaceKind::Box
    }

    fn render(
        &mut self,
        scene: &Scene,
        camera: &Camera,
        highlight: Option<DesignRef>,
        area: Rect,
        buf: &mut Buffer,
    ) {
        box_tui::render_box(scene, camera, highlight, area, buf);
    }
}
