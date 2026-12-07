use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::ir::DesignRef;
use crate::scene::{Camera, Scene};

pub fn render_box(
    _scene: &Scene,
    _camera: &Camera,
    _highlight: Option<DesignRef>,
    _area: Rect,
    _buf: &mut Buffer,
) {
}
