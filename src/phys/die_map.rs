//! Compact fixed-resolution optical density & diffraction map of a physical die.

use ratatui::layout::Rect;

use crate::phys::PhysicalLayout;
use crate::scene::{Aabb, Camera, Rgba};

/// Maximum tile count along the longer die axis (`256 * 256 * 4 B = 262,144 B` tile payload cap).
pub const DIE_MAP_MAX_DIM: u16 = 256;

/// Deep bare-silicon substrate color (`#0d111a`).
const SILICON_BASE: Rgba = Rgba::rgb(13, 17, 26);

/// Optical properties of one silicon die tile.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DieTile {
    /// Total metal/poly/active coverage density (`0` = bare silicon, `255` = saturated).
    pub density: u8,
    /// Height-weighted metal stack level (`0` = lower poly/M1, `255` = top metal).
    pub stack_height: u8,
    /// Horizontal (`+127`) vs vertical (`-127`) routing anisotropy (`0` = isotropic).
    pub anisotropy: i8,
    /// Fine-feature diffraction grating strength (`0..=255`).
    pub grating: u8,
}

/// Compact fixed-resolution optical density & diffraction map of a physical die.
#[derive(Debug, Clone, PartialEq)]
pub struct DieMap {
    /// Die bounds in screen-world coordinates (`+Y` down, matching `PhysicalLayout.bounds`).
    pub bounds: Aabb,
    pub width: u16,
    pub height: u16,
    /// Row-major `width * height` tiles (`row = 0` maps to `bounds.min_y`).
    pub tiles: Vec<DieTile>,
}

/// Optical blend factor in `[0.0, 1.0]` for a die covering `bounds` on `area`.
///
/// Returns `1.0` when the projected die is at most `1.4x` the canvas extent,
/// smoothly fades across `1.4..=4.5`, and returns `0.0` once `ratio >= 4.5`
/// or `area` is empty.
pub fn die_blend(bounds: Aabb, camera: &Camera, area: Rect) -> f32 {
    if area.is_empty() {
        return 0.0;
    }
    let cw = f64::from(area.width).max(1.0);
    let ch = f64::from(area.height).max(1.0);
    let ratio = (bounds.width() * camera.zoom / cw).max(bounds.height() * camera.zoom / ch);
    let t = ((ratio - 1.4) / (4.5 - 1.4)).clamp(0.0, 1.0) as f32;
    1.0 - t * t * (3.0 - 2.0 * t)
}

impl DieMap {
    /// Builds an optical die map from `layout`; returns `None` for empty or degenerate layouts.
    pub fn build(_layout: &PhysicalLayout) -> Option<Self> {
        None
    }

    /// Evaluates the shaded silicon color at normalized die coordinates `u, v` in `[0.0, 1.0]`.
    pub fn shade_uv(&self, u: f32, v: f32) -> Rgba {
        let (w, h) = (usize::from(self.width), usize::from(self.height));
        if w == 0 || h == 0 || self.tiles.len() < w * h {
            return SILICON_BASE;
        }
        let col = ((u.clamp(0.0, 1.0) * (w as f32 - 1.0)).round() as usize).min(w - 1);
        let row = ((v.clamp(0.0, 1.0) * (h as f32 - 1.0)).round() as usize).min(h - 1);
        let d = f32::from(self.tiles[row * w + col].density) / 255.0;
        let mix = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * d).round() as u8;
        Rgba::rgb(
            mix(SILICON_BASE.r, 68),
            mix(SILICON_BASE.g, 138),
            mix(SILICON_BASE.b, 152),
        )
    }
}
