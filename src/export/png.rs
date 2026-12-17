//! Direct PNG export: the TUI's raster drawing of the whole scene, fitted
//! and centred on an image of a chosen size.

use std::io;

use anyhow::{Result, bail};

use super::svg::frame;
use super::{FitUnit, PageFit};
use crate::render::raster::rasterize_export;
use crate::scene::Scene;

/// The most pixels a side and in all.
pub const MAX_SIDE: u32 = 16_384;
pub const MAX_AREA: u64 = 67_108_864;
/// The long side of an image without `--fit`, in pixels.
pub const DEFAULT_SIDE: f64 = 4096.0;
/// Pixels per inch for a page in mm.
pub const DEFAULT_DPI: f64 = 150.0;

/// The drawing's size in SVG pixels, margin included: its shape decides a
/// page's orientation and the image size without `--fit`.
pub fn natural_size(scene: &Scene) -> (f64, f64) {
    let (b, fw, fh) = frame(scene);
    (b.width() * fw, b.height() * fh)
}

/// The image's width and height: the `fit` page, a page in mm at `dpi`
/// (rounded), or else `natural` scaled to a [`DEFAULT_SIDE`] long side,
/// each side at least 1. Fails past [`MAX_SIDE`] or [`MAX_AREA`].
pub fn png_size(fit: Option<PageFit>, dpi: f64, natural: (f64, f64)) -> Result<(u32, u32)> {
    let (w, h) = match fit {
        Some(fit) => {
            let (w, h) = fit.page(natural.0 > natural.1);
            match fit.unit {
                FitUnit::Mm => (w * dpi / 25.4, h * dpi / 25.4),
                FitUnit::Px => (w, h),
            }
        }
        None => {
            let k = DEFAULT_SIDE / natural.0.max(natural.1);
            ((natural.0 * k).max(1.0), (natural.1 * k).max(1.0))
        }
    };
    let (w, h) = (w.round(), h.round());
    let max = f64::from(MAX_SIDE);
    // Written so that NaN fails too.
    if !(w >= 1.0 && h >= 1.0 && w <= max && h <= max && w * h <= MAX_AREA as f64) {
        bail!(
            "a {w}x{h} px PNG is out of range: each side 1 to {MAX_SIDE} px, at most {MAX_AREA} px in all"
        );
    }
    Ok((w as u32, h as u32))
}

/// `scene` as PNG bytes of `size`, on the dark page or a `light` one.
pub fn encode_png(scene: &Scene, light: bool, size: (u32, u32)) -> io::Result<Vec<u8>> {
    let pixmap = rasterize_export(scene, size, frame(scene), light).ok_or_else(|| {
        io::Error::other(format!("cannot allocate a {}x{} image", size.0, size.1))
    })?;
    pixmap.encode_png().map_err(io::Error::other)
}
