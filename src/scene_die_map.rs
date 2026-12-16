//! Compact fixed-resolution optical density & diffraction map of a physical
//! die: the tile data and its silicon shading. `phys::build_die_map` fills it.

use std::ops::RangeInclusive;

use crate::scene::{Aabb, Rgba};

/// Maximum tile count along the longer die axis (`256 * 256 * 4 B = 262,144 B` tile payload cap).
pub const DIE_MAP_MAX_DIM: u16 = 256;

/// Deep bare-silicon substrate color (`#0d111a`).
const SILICON_BASE: Rgba = Rgba::rgb(13, 17, 26);
/// Micrograph palette by phase: steel blue, teal, silver-gold, soft violet, back to steel blue.
const PALETTE: [(f32, [f32; 3]); 5] = [
    (0.0, [34.0, 86.0, 110.0]),
    (0.30, [56.0, 148.0, 156.0]),
    (0.62, [186.0, 168.0, 124.0]),
    (0.85, [138.0, 98.0, 152.0]),
    (1.0, [34.0, 86.0, 110.0]),
];
/// One over the phase width of each [`PALETTE`] segment.
const SEGMENT_SCALE: [f32; 4] = {
    let mut s = [0.0; 4];
    let mut i = 0;
    while i < 4 {
        s[i] = 1.0 / (PALETTE[i + 1].0 - PALETTE[i].0);
        i += 1;
    }
    s
};
/// Columns a [`DieColumns`] shades per row: one stack chunk, so the die view never allocates.
#[doc(hidden)]
pub const ROW_CHUNK: usize = 256;
/// Most tiles across a map a [`DieColumns`] row blends on the stack (`256 * 16 B = 4 KiB`);
/// wider hand-built maps shade pixel by pixel.
const ROW_TILES: usize = DIE_MAP_MAX_DIM as usize;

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

impl DieMap {
    /// Evaluates the shaded silicon color at normalized die coordinates `u, v` in `[0.0, 1.0]`.
    pub fn shade_uv(&self, u: f32, v: f32) -> Rgba {
        let (w, h) = (usize::from(self.width), usize::from(self.height));
        if w == 0 || h == 0 || self.tiles.len() < w * h {
            return SILICON_BASE;
        }
        // Tile centres sit at `(i + 0.5) / n`; past the outer centres the edge tile repeats.
        let axis = |t: f32, n: usize| {
            let f = (t.clamp(0.0, 1.0) * n as f32 - 0.5).max(0.0);
            let i = f as usize;
            (i, (i + 1).min(n - 1), f - i as f32)
        };
        let ((c0, c1, fx), (r0, r1, fy)) = (axis(u, w), axis(v, h));
        let t = [(c0, r0), (c1, r0), (c0, r1), (c1, r1)].map(|(c, r)| self.tiles[r * w + c]);
        let sample = |f: fn(DieTile) -> f32| {
            lerp(lerp(f(t[0]), f(t[1]), fx), lerp(f(t[2]), f(t[3]), fx), fy)
        };
        let d = sample(|t| f32::from(t.density)) / 255.0;
        if d == 0.0 {
            return SILICON_BASE;
        }
        let height = sample(|t| f32::from(t.stack_height)) / 255.0;
        let aniso = sample(|t| f32::from(t.anisotropy)) / 127.0;
        let g = sample(|t| f32::from(t.grating)) / 255.0;
        // Thin-film interference shifts with stack height and the grazing angle;
        // fine gratings spread it into diffraction colours.
        let angle = u * 0.55 + v * 0.35 - 0.45;
        let phase = (height * 0.72 + angle * (0.25 + 0.55 * g) + aniso * 0.16).rem_euclid(1.0);
        let i = PALETTE[1..].iter().position(|s| phase <= s.0).unwrap_or(3);
        let ((p0, a), (p1, b)) = (PALETTE[i], PALETTE[i + 1]);
        let irid = [0, 1, 2].map(|k| lerp(a[k], b[k], (phase - p0) / (p1 - p0)));
        // Coarse metal reads as brushed silver-bronze, fine gratings keep their colour.
        let luma = 0.30 * irid[0] + 0.59 * irid[1] + 0.11 * irid[2];
        let sat = 0.3 + 0.7 * g;
        let base = [SILICON_BASE.r, SILICON_BASE.g, SILICON_BASE.b];
        let [r, g, b] = [(0, 1.06), (1, 1.0), (2, 0.86)].map(|(k, tint)| {
            let metal = lerp(luma * tint, irid[k], sat);
            lerp(f32::from(base[k]), metal, d).round() as u8
        });
        Rgba::rgb(r, g, b)
    }

    /// The `len` (at most [`ROW_CHUNK`]) columns at `u = u0 + i * du` for
    /// [`DieColumns::shade`].
    #[doc(hidden)]
    pub fn columns(&self, u0: f64, du: f64, len: usize) -> DieColumns<'_> {
        let (w, h) = (usize::from(self.width), usize::from(self.height));
        let mut cols = DieColumns {
            die: self,
            len: len.min(ROW_CHUNK),
            u: [0.0; ROW_CHUNK],
            pair: [[0; 2]; ROW_CHUNK],
            fx: [0.0; ROW_CHUNK],
            tiles: None,
            row: [[0.0; 4]; ROW_TILES],
            blended: [[0.0; ROW_CHUNK]; 4],
            out: [SILICON_BASE; ROW_CHUNK],
        };
        for (i, u) in cols.u[..cols.len].iter_mut().enumerate() {
            *u = (u0 + i as f64 * du) as f32;
        }
        if cols.len > 0 && (1..=ROW_TILES).contains(&w) && h > 0 && self.tiles.len() >= w * h {
            for i in 0..cols.len {
                let (c0, c1, fx) = axis(cols.u[i], w);
                // Below `ROW_TILES`, so a byte holds it.
                cols.pair[i] = [c0 as u8, c1 as u8];
                cols.fx[i] = fx;
            }
            let (lo, hi) = (cols.pair[0][0], cols.pair[cols.len - 1][1]);
            cols.tiles = Some(usize::from(lo)..=usize::from(hi));
        }
        cols
    }
}

/// Up to [`ROW_CHUNK`] columns of a [`DieMap`] shaded row after row, within
/// 1 LSB of [`DieMap::shade_uv`]: each column finds its tile pair and blend
/// share once for every row, and each row blends its two tile rows once,
/// before the columns, into a stack buffer.
#[doc(hidden)]
pub struct DieColumns<'a> {
    die: &'a DieMap,
    len: usize,
    /// Each column's `u`, advanced in `f64` and rounded to `f32` once.
    u: [f32; ROW_CHUNK],
    /// Each column's left and right tile, and the right one's share.
    pair: [[u8; 2]; ROW_CHUNK],
    fx: [f32; ROW_CHUNK],
    /// The tiles the columns read; `None` shades each pixel with `shade_uv`.
    tiles: Option<RangeInclusive<usize>>,
    /// The current row's tiles blended down, as [`optics`].
    row: [[f32; 4]; ROW_TILES],
    /// Each column's blended [`optics`], channel by channel.
    blended: [[f32; ROW_CHUNK]; 4],
    out: [Rgba; ROW_CHUNK],
}

impl DieColumns<'_> {
    /// The columns' shades on the row at `v`.
    pub fn shade(&mut self, v: f32) -> &[Rgba] {
        let (die, n) = (self.die, self.len);
        let Some(tiles) = self.tiles.clone() else {
            for (o, &u) in self.out[..n].iter_mut().zip(&self.u[..n]) {
                *o = die.shade_uv(u, v);
            }
            return &self.out[..n];
        };
        let w = usize::from(die.width);
        let (r0, r1, fy) = axis(v, usize::from(die.height));
        // Plain loops: an array `map` here stays a call across codegen units.
        for c in tiles {
            let (a, b) = (optics(die.tiles[r0 * w + c]), optics(die.tiles[r1 * w + c]));
            for k in 0..4 {
                self.row[c][k] = lerp(a[k], b[k], fy);
            }
        }
        // Every slot, so the count is fixed; unused ones read tile 0.
        for i in 0..ROW_CHUNK {
            let [c0, c1] = self.pair[i];
            let (a, b) = (self.row[usize::from(c0)], self.row[usize::from(c1)]);
            for k in 0..4 {
                self.blended[k][i] = lerp(a[k], b[k], self.fx[i]);
            }
        }
        tint_all(&self.blended, &self.u, v, &mut self.out);
        &self.out[..n]
    }
}

/// [`DieMap::shade_uv`]'s axis: the tiles `(i, i + 1)` whose centres
/// surround `t` on an axis of `n` tiles, the edge tile repeating past the
/// outer centres, and the second one's share.
fn axis(t: f32, n: usize) -> (usize, usize, f32) {
    let f = (t.clamp(0.0, 1.0) * n as f32 - 0.5).max(0.0);
    let i = f as usize;
    (i, (i + 1).min(n - 1), f - i as f32)
}

/// A tile's `[density, stack_height, anisotropy, grating]`.
fn optics(t: DieTile) -> [f32; 4] {
    [
        f32::from(t.density),
        f32::from(t.stack_height),
        f32::from(t.anisotropy),
        f32::from(t.grating),
    ]
}

/// [`tint`] for every column slot, the unused ones too: a fixed count of
/// columns in arrays no one else can change vectorizes.
fn tint_all(
    blended: &[[f32; ROW_CHUNK]; 4],
    u: &[f32; ROW_CHUNK],
    v: f32,
    out: &mut [Rgba; ROW_CHUNK],
) {
    let [d, height, aniso, g] = blended;
    for i in 0..ROW_CHUNK {
        out[i] = tint([d[i], height[i], aniso[i], g[i]], u[i], v);
    }
}

/// [`DieMap::shade_uv`]'s colour at `(u, v)` for blended [`optics`],
/// branch-free and without a float-to-integer conversion or an array
/// combinator, so a row of them vectorizes: divisions become products, and
/// the palette's four segments add up as ramps, each `0` ahead of the phase
/// and `1` behind it, so only the phase's own segment is part way.
#[inline(always)]
fn tint([d, height, aniso, g]: [f32; 4], u: f32, v: f32) -> Rgba {
    let d = d * (1.0 / 255.0);
    let (height, aniso, g) = (
        height * (1.0 / 255.0),
        aniso * (1.0 / 127.0),
        g * (1.0 / 255.0),
    );
    let angle = u * 0.55 + v * 0.35 - 0.45;
    let phase = height * 0.72 + angle * (0.25 + 0.55 * g) + aniso * 0.16;
    // `rem_euclid(1.0)`, i.e. `phase - phase.floor()`, step for step: a
    // float `1.5 * 2^23` above the phase keeps no fraction, so subtracting it
    // back rounds the phase to an integer, one too high when it rounded up.
    // A negative phase whose wrap rounds to `1.0` ends the last segment.
    let near = (phase + 12_582_912.0) - 12_582_912.0;
    let phase = phase - if near > phase { near - 1.0 } else { near };
    let ramp = |j: usize| ((phase - PALETTE[j].0) * SEGMENT_SCALE[j]).clamp(0.0, 1.0);
    let ramps = [ramp(0), ramp(1), ramp(2), ramp(3)];
    let irid = |k: usize| {
        let mut c = PALETTE[0].1[k];
        for (j, ramp) in ramps.into_iter().enumerate() {
            c += (PALETTE[j + 1].1[k] - PALETTE[j].1[k]) * ramp;
        }
        c
    };
    let (ir, ig, ib) = (irid(0), irid(1), irid(2));
    let luma = 0.30 * ir + 0.59 * ig + 0.11 * ib;
    let sat = 0.3 + 0.7 * g;
    // Exactly the bare silicon at `d == 0`. A shade lies in `13..=186`, so
    // `2^23` above it the low mantissa byte is the shade rounded (ties to
    // even).
    let shade = |base: u8, tint: f32, irid: f32| {
        let metal = lerp(luma * tint, irid, sat);
        (lerp(f32::from(base), metal, d) + 8_388_608.0).to_bits() as u8
    };
    let base = SILICON_BASE;
    Rgba::rgb(
        shade(base.r, 1.06, ir),
        shade(base.g, 1.0, ig),
        shade(base.b, 0.86, ib),
    )
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(density: u8, stack_height: u8, anisotropy: i8, grating: u8) -> DieTile {
        DieTile {
            density,
            stack_height,
            anisotropy,
            grating,
        }
    }

    fn map(width: u16, height: u16, tiles: Vec<DieTile>) -> DieMap {
        DieMap {
            bounds: Aabb::new(0.0, 0.0, 1.0, 1.0),
            width,
            height,
            tiles,
        }
    }

    /// The largest channel difference between a [`DieColumns`] row and
    /// `shade_uv` at the same `u`.
    fn worst(die: &DieMap, u0: f64, du: f64, len: usize, v: f32) -> u8 {
        let mut cols = die.columns(u0, du, len);
        let row = cols.shade(v).to_vec();
        assert_eq!(row.len(), len);
        let us = (0..len).map(|i| (u0 + i as f64 * du) as f32);
        row.iter().zip(us).fold(0, |w, (c, u)| {
            let s = die.shade_uv(u, v);
            [
                c.r.abs_diff(s.r),
                c.g.abs_diff(s.g),
                c.b.abs_diff(s.b),
                c.a.abs_diff(s.a),
            ]
            .into_iter()
            .fold(w, u8::max)
        })
    }

    #[test]
    fn rows_stay_within_one_lsb_of_shade_uv() {
        let mut s = 0x2545_F491_u32;
        let tiles = (0..37 * 23)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                let [a, b, c, d] = s.to_le_bytes();
                tile(a % 3 * 120, b, c as i8, d)
            })
            .collect();
        let die = map(37, 23, tiles);
        for (u0, du, len) in [
            (0.0, 1.0 / 255.0, 256),
            (0.0005, 1.0 / 997.0, 200),
            (0.37, 0.0021, 1),
        ] {
            for v in [0.0, 0.013, 0.5, 0.731, 0.999, 1.0] {
                assert!(worst(&die, u0, du, len, v) <= 1, "u0 {u0}, du {du}, v {v}");
            }
        }
        assert!(die.columns(0.5, 0.1, 0).shade(0.5).is_empty());
    }

    /// Phases at each palette stop, `0` from either side and the wrap from
    /// just below `0` that rounds to `1`, a few ULPs of `u` either way.
    #[test]
    fn palette_stops_and_the_wrap_match_shade_uv() {
        for (t, v, phase) in [
            (tile(255, 0, 0, 255), 0.0, 0.0),
            (tile(255, 0, -128, 255), 1.0, 0.0),
            (tile(255, 0, 0, 255), 1.0, 0.30),
            (tile(255, 255, 0, 255), 0.0, 0.62),
            (tile(255, 255, 0, 255), 1.0, 0.85),
            (tile(255, 255, 127, 255), 1.0, 1.0),
        ] {
            let die = map(1, 1, vec![t]);
            let [_, h, a, g] = optics(t);
            let (h, a, g) = (
                f64::from(h) / 255.0,
                f64::from(a) / 127.0,
                f64::from(g) / 255.0,
            );
            let angle = (phase - 0.72 * h - 0.16 * a) / (0.25 + 0.55 * g);
            let mut u = ((angle + 0.45 - 0.35 * f64::from(v)) / 0.55) as f32;
            assert!((0.0..=1.0).contains(&u), "{phase} at u {u}");
            for _ in 0..64 {
                u = u.next_down();
            }
            for _ in 0..128 {
                assert!(
                    worst(&die, f64::from(u), 0.0, 1, v) <= 1,
                    "{phase} at u {u}"
                );
                u = u.next_up();
            }
        }
    }

    /// Bare tiles stay exactly the bare silicon, and a map wider than the
    /// row buffer is `shade_uv` itself.
    #[test]
    fn bare_tiles_and_wide_maps_are_exact() {
        let die = map(
            2,
            2,
            vec![
                tile(0, 9, 9, 9),
                tile(255, 0, 0, 0),
                tile(255, 255, 127, 255),
                tile(0, 0, 0, 0),
            ],
        );
        assert!(
            die.columns(0.0, 1.0 / 512.0, 128)
                .shade(0.1)
                .iter()
                .all(|&c| c == SILICON_BASE)
        );
        assert!(worst(&die, 0.0, 1.0 / 255.0, 256, 0.6) <= 1);
        let wide = map(
            300,
            2,
            (0..600u32)
                .map(|i| tile(i as u8 | 1, (i * 7) as u8, i as i8, (i * 3) as u8))
                .collect(),
        );
        let mut cols = wide.columns(0.001, 1.0 / 256.0, 256);
        for v in [0.0, 0.4, 1.0] {
            let row = cols.shade(v).to_vec();
            for (i, c) in row.into_iter().enumerate() {
                assert_eq!(c, wide.shade_uv((0.001 + i as f64 / 256.0) as f32, v));
            }
        }
    }
}
