//! Sixel encoder for the rasterized canvas. Up to 256 colours keep their
//! exact RGB; past that an RGB555 median cut picks the palette. Every pixel
//! maps to one colour without dithering, so a still scene encodes the same
//! way frame after frame. All buffers are kept from frame to frame. A large
//! frame's bands are encoded on several threads into the same bytes.

use std::ops::Range;

use ratatui::layout::Rect;
use ratatui_image::picker::cap_parser::Parser;

/// Slots in the exact-colour table: twice the palette, so probing ends.
const EXACT_SLOTS: usize = 512;
/// An empty exact-table slot; a colour key only uses the low 24 bits.
const EMPTY: u32 = u32::MAX;
/// RGB555 histogram buckets.
const BUCKETS: usize = 1 << 15;
const MAX_COLORS: usize = 256;
/// A frame of at least this many bands and pixels splits its bands among
/// [`sililand_core::worker_budget`] threads.
const PAR_MIN_BANDS: usize = 64;
const PAR_MIN_PIXELS: usize = 250_000;

/// The 0..=100 Sixel colour component of an 8-bit channel, rounded.
fn pct(v: u8) -> u32 {
    (u32::from(v) * 100 + 127) / 255
}

fn rgb_key(px: &[u8; 4]) -> u32 {
    u32::from_be_bytes([0, px[0], px[1], px[2]])
}

fn bucket(px: &[u8; 4]) -> usize {
    (usize::from(px[0] >> 3) << 10) | (usize::from(px[1] >> 3) << 5) | usize::from(px[2] >> 3)
}

/// The slot holding `key`, or the empty slot where it goes.
fn exact_slot(keys: &[u32], key: u32) -> usize {
    let mut i = (key.wrapping_mul(0x9E37_79B1) >> 23) as usize;
    while keys[i] != key && keys[i] != EMPTY {
        i = (i + 1) % EXACT_SLOTS;
    }
    i
}

/// Occupied buckets `occupied[start..end]` of one median-cut box, with the
/// channel (R, G, B on ties) its buckets spread widest along.
#[derive(Debug, Clone, Copy)]
struct ColorBox {
    start: usize,
    end: usize,
    axis: usize,
    range: u16,
}

const SHIFTS: [u16; 3] = [10, 5, 0];

impl ColorBox {
    fn new(occupied: &[u16], start: usize, end: usize) -> Self {
        let (mut lo, mut hi) = ([u16::MAX; 3], [0; 3]);
        for &b in &occupied[start..end] {
            for (c, shift) in SHIFTS.iter().enumerate() {
                let v = (b >> shift) & 31;
                lo[c] = lo[c].min(v);
                hi[c] = hi[c].max(v);
            }
        }
        let (mut axis, mut range) = (0, 0);
        for (c, (h, l)) in hi.iter().zip(&lo).enumerate() {
            if h - l > range {
                (axis, range) = (c, h - l);
            }
        }
        Self {
            start,
            end,
            axis,
            range,
        }
    }
}

/// The frame's palette and the map from each pixel to its index.
#[derive(Debug, Default)]
struct Palette {
    colors: Vec<[u8; 3]>,
    /// Past 256 colours: `lut` maps RGB555 buckets, else the exact table.
    quantized: bool,
    exact_keys: Vec<u32>,
    exact_idx: Vec<u8>,
    /// `(count, r_sum, g_sum, b_sum)` per RGB555 bucket.
    hist: Vec<[u64; 4]>,
    lut: Vec<u8>,
    occupied: Vec<u16>,
    boxes: Vec<ColorBox>,
}

impl Palette {
    fn build(&mut self, px: &[[u8; 4]]) {
        self.quantized = !self.collect_exact(px);
        if self.quantized {
            self.median_cut(px);
        }
    }

    /// Collects every distinct RGB; false at the 257th.
    fn collect_exact(&mut self, px: &[[u8; 4]]) -> bool {
        self.colors.clear();
        self.exact_keys.clear();
        self.exact_keys.resize(EXACT_SLOTS, EMPTY);
        self.exact_idx.clear();
        self.exact_idx.resize(EXACT_SLOTS, 0);
        let mut last = EMPTY;
        for p in px {
            let key = rgb_key(p);
            if key == last {
                continue;
            }
            last = key;
            let slot = exact_slot(&self.exact_keys, key);
            if self.exact_keys[slot] == EMPTY {
                if self.colors.len() == MAX_COLORS {
                    return false;
                }
                self.exact_keys[slot] = key;
                self.exact_idx[slot] = self.colors.len() as u8;
                self.colors.push([p[0], p[1], p[2]]);
            }
        }
        true
    }

    /// Splits the occupied RGB555 buckets of every pixel into up to 256
    /// boxes at their weighted medians, each box's colour its pixels' mean.
    fn median_cut(&mut self, px: &[[u8; 4]]) {
        if self.hist.is_empty() {
            self.hist.resize(BUCKETS, [0; 4]);
        } else {
            self.hist.fill([0; 4]);
        }
        for p in px {
            let h = &mut self.hist[bucket(p)];
            h[0] += 1;
            h[1] += u64::from(p[0]);
            h[2] += u64::from(p[1]);
            h[3] += u64::from(p[2]);
        }
        let hist = &self.hist;
        self.occupied.clear();
        self.occupied
            .extend((0..BUCKETS as u16).filter(|&b| hist[usize::from(b)][0] > 0));
        self.boxes.clear();
        self.boxes
            .push(ColorBox::new(&self.occupied, 0, self.occupied.len()));
        while self.boxes.len() < MAX_COLORS {
            let mut pick: Option<usize> = None;
            for (i, b) in self.boxes.iter().enumerate() {
                if b.end - b.start >= 2 && pick.is_none_or(|p| b.range > self.boxes[p].range) {
                    pick = Some(i);
                }
            }
            let Some(i) = pick else { break };
            let b = self.boxes[i];
            let shift = SHIFTS[b.axis];
            let part = &mut self.occupied[b.start..b.end];
            part.sort_unstable_by_key(|&k| ((k >> shift) & 31, k));
            let total: u64 = part.iter().map(|&k| hist[usize::from(k)][0]).sum();
            let (mut acc, mut mid) = (0, part.len());
            for (j, &k) in part.iter().enumerate() {
                acc += hist[usize::from(k)][0];
                if acc * 2 >= total {
                    mid = j + 1;
                    break;
                }
            }
            let mid = b.start + mid.clamp(1, part.len() - 1);
            self.boxes[i] = ColorBox::new(&self.occupied, b.start, mid);
            self.boxes.push(ColorBox::new(&self.occupied, mid, b.end));
        }
        self.colors.clear();
        self.lut.resize(BUCKETS, 0);
        for (idx, b) in self.boxes.iter().enumerate() {
            let mut sum = [0u64; 4];
            for &k in &self.occupied[b.start..b.end] {
                for (s, v) in sum.iter_mut().zip(hist[usize::from(k)]) {
                    *s += v;
                }
                self.lut[usize::from(k)] = idx as u8;
            }
            let n = sum[0];
            self.colors
                .push([1, 2, 3].map(|c| ((sum[c] + n / 2) / n) as u8));
        }
    }

    fn index_of(&self, p: &[u8; 4]) -> u8 {
        if self.quantized {
            self.lut[bucket(p)]
        } else {
            self.exact_idx[exact_slot(&self.exact_keys, rgb_key(p))]
        }
    }
}

/// What one thread needs to encode bands.
#[derive(Debug, Default)]
struct BandScratch {
    /// One six-bit column mask per colour and column of the current band.
    masks: Vec<u8>,
    used_colors: Vec<u8>,
}

impl BandScratch {
    /// Appends `bands` (six rows each, the image's last one maybe fewer) of
    /// `px`, each ending in `-`, its colours in ascending order.
    fn encode(
        &mut self,
        px: &[[u8; 4]],
        width: usize,
        height: usize,
        bands: Range<usize>,
        palette: &Palette,
        out: &mut String,
    ) {
        let Self { masks, used_colors } = self;
        masks.clear();
        masks.resize(palette.colors.len() * width, 0);
        // Only a cache of the last lookup: any start gives the same indices.
        let (mut last_key, mut last_idx) = (EMPTY, 0);
        for by in bands.map(|b| b * 6) {
            let mut used = [0u64; 4];
            used_colors.clear();
            for dy in 0..(height - by).min(6) {
                let row = (by + dy) * width;
                for (x, p) in px[row..row + width].iter().enumerate() {
                    let key = rgb_key(p);
                    if key != last_key {
                        (last_key, last_idx) = (key, palette.index_of(p));
                    }
                    let c = usize::from(last_idx);
                    masks[c * width + x] |= 1 << dy;
                    if used[c / 64] & (1 << (c % 64)) == 0 {
                        used[c / 64] |= 1 << (c % 64);
                        used_colors.push(last_idx);
                    }
                }
            }
            used_colors.sort_unstable();
            for (n, &c) in used_colors.iter().enumerate() {
                if n > 0 {
                    out.push('$');
                }
                out.push('#');
                push_num(out, c);
                let row = &mut masks[usize::from(c) * width..][..width];
                let end = row.iter().rposition(|&m| m != 0).map_or(0, |x| x + 1);
                push_rle(out, &row[..end]);
                row[..end].fill(0);
            }
            out.push('-');
        }
    }
}

/// What [`SixelScratch::encode`] keeps from frame to frame.
#[derive(Debug, Default)]
pub(super) struct SixelScratch {
    palette: Palette,
    band: BandScratch,
    /// Each thread's buffers and text in a parallel encode, the caller's last.
    workers: Vec<(BandScratch, String)>,
    /// The DCS without its ESC: `P9;1;0q"1;1;{w};{h}`, palette, bands.
    dcs_body: String,
    emit_buf: String,
    /// Area, `clear`, tmux and image of the frame in `emit_buf`.
    emit_key: Option<(Rect, bool, bool, u64)>,
}

/// Appends `n` in decimal.
fn push_num(out: &mut String, n: impl itoa::Integer) {
    out.push_str(itoa::Buffer::new().format(n));
}

impl SixelScratch {
    /// Encodes `rgba`, `width` × `height` opaque pixels, into the DCS body.
    pub(super) fn encode(&mut self, rgba: &[u8], width: usize, height: usize) {
        self.encode_on(rgba, width, height, sililand_core::worker_budget());
    }

    /// [`Self::encode`], a large frame's bands split among `w` threads: the
    /// caller does the last share and the texts join in order.
    fn encode_on(&mut self, rgba: &[u8], width: usize, height: usize, w: usize) {
        let px = rgba.as_chunks::<4>().0;
        debug_assert_eq!(px.len(), width * height);
        let Self {
            palette,
            band,
            workers,
            dcs_body: out,
            ..
        } = self;
        self.emit_key = None;
        palette.build(px);
        out.clear();
        out.push_str("P9;1;0q\"1;1;");
        push_num(out, width);
        out.push(';');
        push_num(out, height);
        for (i, &[r, g, b]) in palette.colors.iter().enumerate() {
            out.push('#');
            push_num(out, i);
            out.push_str(";2;");
            push_num(out, pct(r));
            out.push(';');
            push_num(out, pct(g));
            out.push(';');
            push_num(out, pct(b));
        }
        let bands = height.div_ceil(6);
        if w < 2 || bands < PAR_MIN_BANDS || px.len() < PAR_MIN_PIXELS {
            band.encode(px, width, height, 0..bands, palette, out);
            return;
        }
        workers.resize_with(w, Default::default);
        let palette = &*palette;
        let share = |k: usize| k * bands / w..(k + 1) * bands / w;
        let (theirs, mine) = workers.split_at_mut(w - 1);
        std::thread::scope(|s| {
            for (k, (scratch, text)) in theirs.iter_mut().enumerate() {
                s.spawn(move || {
                    text.clear();
                    scratch.encode(px, width, height, share(k), palette, text);
                });
            }
            let (scratch, text) = &mut mine[0];
            text.clear();
            scratch.encode(px, width, height, share(w - 1), palette, text);
        });
        for (_, text) in workers.iter() {
            out.push_str(text);
        }
    }

    /// The origin cell's symbol for the last encoded image, the surface's
    /// image number `encoded`, at `area`:
    /// `{start}[clear_area]{esc}{dcs_body}{esc}\{end}` and then, outside any
    /// tmux wrapper, a 1-based `CUP` to `(area.x + 1, area.y)`, so a
    /// first-row cell right of the origin lands on row 0, not below the image.
    /// The same frame as last time is not assembled again.
    pub(super) fn frame(&mut self, area: Rect, clear: bool, in_tmux: bool, encoded: u64) -> &str {
        let key = Some((area, clear, in_tmux, encoded));
        if self.emit_key == key {
            return &self.emit_buf;
        }
        self.emit_key = key;
        let (start, esc, end) = Parser::tmux_start_escape_end(in_tmux);
        let out = &mut self.emit_buf;
        out.clear();
        out.push_str(start);
        if clear {
            clear_area(out, esc, area.width, area.height);
        }
        out.push_str(esc);
        out.push_str(&self.dcs_body);
        out.push_str(esc);
        out.push('\\');
        out.push_str(end);
        out.push_str("\x1b[");
        push_num(out, u32::from(area.y) + 1);
        out.push(';');
        push_num(out, u32::from(area.x) + 2);
        out.push('H');
        out
    }

    /// Frees every buffer.
    pub(super) fn release(&mut self) {
        *self = Self::default();
    }
}

/// `ECH` over each of `height` rows from the cursor, then back up: the
/// text cells under the image would otherwise show through it.
fn clear_area(out: &mut String, esc: &str, width: u16, height: u16) {
    let ech = |out: &mut String| {
        out.push_str(esc);
        out.push('[');
        push_num(out, width);
        out.push('X');
    };
    if height == 1 {
        ech(out);
    } else {
        for _ in 0..height {
            ech(out);
            out.push_str(esc);
            out.push_str("[1B");
        }
        out.push_str(esc);
        out.push('[');
        push_num(out, height);
        out.push('A');
    }
}

/// Sixel characters for `masks`, runs of four or more as `!{run}{ch}`.
fn push_rle(out: &mut String, masks: &[u8]) {
    let mut x = 0;
    while x < masks.len() {
        let m = masks[x];
        let run = masks[x..].iter().take_while(|&&n| n == m).count();
        let ch = char::from(0x3F + m);
        if run >= 4 {
            out.push('!');
            push_num(out, run);
            out.push(ch);
        } else {
            out.extend(std::iter::repeat_n(ch, run));
        }
        x += run;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Sixel body decoded back: its size, its palette in percent, and the
    /// colour painted at each pixel. Panics where a pixel is painted twice,
    /// a bit falls outside the image, or a pixel is left unpainted.
    fn decode(body: &str) -> (usize, usize, Vec<[u32; 3]>, Vec<usize>) {
        let rest = body.strip_prefix("P9;1;0q\"1;1;").expect("DCS header");
        let mut chars = rest.chars().peekable();
        let number = |chars: &mut std::iter::Peekable<std::str::Chars>| {
            let mut n = 0usize;
            while let Some(d) = chars.peek().and_then(|c| c.to_digit(10)) {
                n = n * 10 + d as usize;
                chars.next();
            }
            n
        };
        let w = number(&mut chars);
        assert_eq!(chars.next(), Some(';'));
        let h = number(&mut chars);
        let mut palette = Vec::new();
        let mut grid = vec![None; w * h];
        let (mut color, mut x, mut band) = (usize::MAX, 0, 0);
        let paint = |grid: &mut Vec<Option<usize>>, color: usize, x: usize, band: usize, ch| {
            let bits = u32::from(ch) - 0x3F;
            assert!(bits < 64, "sixel {ch:?}");
            for dy in (0..6).filter(|dy| bits >> dy & 1 == 1) {
                let y = band * 6 + dy;
                assert!(x < w && y < h, "bit at ({x}, {y}) outside {w}×{h}");
                let px = &mut grid[y * w + x];
                assert!(px.is_none(), "({x}, {y}) painted twice");
                *px = Some(color);
            }
        };
        while let Some(c) = chars.next() {
            match c {
                '#' => {
                    let n = number(&mut chars);
                    if chars.peek() == Some(&';') {
                        chars.next();
                        assert_eq!(number(&mut chars), 2, "RGB colour space");
                        let mut rgb = [0; 3];
                        for v in &mut rgb {
                            assert_eq!(chars.next(), Some(';'));
                            *v = number(&mut chars) as u32;
                        }
                        assert_eq!(n, palette.len(), "palette in order");
                        palette.push(rgb);
                    } else {
                        assert!(n < palette.len(), "colour {n} undefined");
                        color = n;
                    }
                }
                '!' => {
                    let run = number(&mut chars);
                    assert!(run >= 4, "run of {run} encoded as a repeat");
                    let ch = chars.next().expect("repeated sixel");
                    for _ in 0..run {
                        paint(&mut grid, color, x, band, ch);
                        x += 1;
                    }
                }
                '$' => x = 0,
                '-' => (x, band) = (0, band + 1),
                '?'..='~' => {
                    paint(&mut grid, color, x, band, c);
                    x += 1;
                }
                _ => panic!("unexpected {c:?}"),
            }
        }
        assert_eq!(band, h.div_ceil(6), "one '-' per band");
        let grid = grid
            .into_iter()
            .enumerate()
            .map(|(i, c)| c.unwrap_or_else(|| panic!("pixel {i} unpainted")))
            .collect();
        (w, h, palette, grid)
    }

    /// Encodes `rgb` (one colour per pixel), checks the decoded body against
    /// the palette and returns the body.
    fn roundtrip(s: &mut SixelScratch, rgb: &[[u8; 3]], w: usize, h: usize) -> String {
        let rgba: Vec<u8> = rgb.iter().flat_map(|&[r, g, b]| [r, g, b, 255]).collect();
        s.encode(&rgba, w, h);
        let (dw, dh, palette, grid) = decode(&s.dcs_body);
        assert_eq!((dw, dh), (w, h));
        assert_eq!(palette.len(), s.palette.colors.len());
        assert!(palette.len() <= MAX_COLORS);
        for (p, &idx) in rgba.as_chunks::<4>().0.iter().zip(&grid) {
            assert_eq!(idx, usize::from(s.palette.index_of(p)));
            let color = s.palette.colors[idx];
            if !s.palette.quantized {
                assert_eq!(color, [p[0], p[1], p[2]], "exact palette lost a colour");
            }
            assert_eq!(palette[idx], color.map(pct));
        }
        s.dcs_body.clone()
    }

    fn distinct(n: usize) -> Vec<[u8; 3]> {
        (0..n)
            .map(|i| [(i * 37) as u8, (i * 11 / 3) as u8, (i / 256 * 90) as u8])
            .collect()
    }

    #[test]
    fn sixel_quantizer_edge_cases_and_roundtrip_decode() {
        // Percent rounding: 2 is now 1%, 128 stays 50%.
        assert_eq!([0, 1, 2, 128, 255].map(pct), [0, 0, 1, 50, 100]);
        let mut s = SixelScratch::default();

        // One black pixel: the empty-slot marker is not black.
        let body = roundtrip(&mut s, &[[0, 0, 0]], 1, 1);
        assert_eq!(body, "P9;1;0q\"1;1;1;1#0;2;0;0;0#0@-");
        // One colour, 1×7: a full band, then its seventh row alone.
        let body = roundtrip(&mut s, &[[255, 0, 0]; 7], 1, 7);
        assert!(body.ends_with("#0~-#0@-"), "{body}");
        // Runs: three repeat, four and more use `!`.
        for (w, tail) in [(3, "#0~~~-"), (4, "#0!4~-"), (100, "#0!100~-")] {
            let body = roundtrip(&mut s, &vec![[9, 9, 9]; w * 6], w, 6);
            assert!(body.ends_with(tail), "{w}: {body}");
        }
        // Short last bands keep the rows below the image empty; one column
        // wide; a colour's empty trailing columns are left out.
        for (w, h) in [(1, 5), (1, 6), (1, 7), (3, 5), (5, 6), (4, 7), (7, 13)] {
            let rgb: Vec<_> = (0..w * h)
                .map(|i| {
                    if (i / w + i % w) % 3 == 0 {
                        [250, 10, 0]
                    } else {
                        [0, 0, 0]
                    }
                })
                .collect();
            roundtrip(&mut s, &rgb, w, h);
        }
        let body = roundtrip(&mut s, &[[1, 1, 1], [2, 2, 2], [2, 2, 2], [2, 2, 2]], 4, 1);
        assert!(body.ends_with("#0@$#1?@@@-"), "{body}");

        // 255 and 256 colours stay exact (black included); the 257th new
        // colour switches to the median cut, every earlier pixel counted.
        for n in [255, 256] {
            let mut rgb = distinct(n);
            rgb[0] = [0, 0, 0];
            rgb.extend_from_within(..);
            roundtrip(&mut s, &rgb, n, 2);
            assert!(!s.palette.quantized && s.palette.colors.len() == n);
        }
        let rgb = distinct(257);
        roundtrip(&mut s, &rgb, 257, 1);
        assert!(s.palette.quantized && s.palette.colors.len() <= MAX_COLORS);
        // 257 colours in one RGB555 bucket: one box, their mean.
        let one_bucket: Vec<[u8; 3]> = (0..257)
            .map(|i| [(i % 8) as u8, (i / 8 % 8) as u8, (i / 64) as u8])
            .collect();
        roundtrip(&mut s, &one_bucket, 257, 1);
        assert!(s.palette.quantized);
        assert_eq!(s.palette.colors, [[3, 3, 2]]);
        // Skewed: one dominant colour among 2,000 rare ones. The dominant
        // bucket gets its own box and the same input encodes the same way.
        let mut skewed = vec![[40, 200, 120]; 20_000];
        skewed.extend((0..2_000).map(|i| [(i % 251) as u8, (i * 7 % 256) as u8, (i / 8) as u8]));
        let first = roundtrip(&mut s, &skewed, 200, 110);
        let dominant = s.palette.colors[usize::from(s.palette.index_of(&[40, 200, 120, 255]))];
        assert_eq!(dominant, [40, 200, 120]);
        assert_eq!(
            roundtrip(&mut s, &skewed, 200, 110),
            first,
            "not deterministic"
        );

        // The next frame of the same size reuses every buffer.
        let held = |s: &SixelScratch| {
            [
                (s.dcs_body.as_ptr() as usize, s.dcs_body.capacity()),
                (s.band.masks.as_ptr() as usize, s.band.masks.capacity()),
                (s.palette.hist.as_ptr() as usize, s.palette.hist.capacity()),
                (s.palette.lut.as_ptr() as usize, s.palette.lut.capacity()),
                (s.emit_buf.as_ptr() as usize, s.emit_buf.capacity()),
            ]
        };
        s.frame(Rect::new(0, 0, 20, 6), true, false, 1);
        let before = held(&s);
        roundtrip(&mut s, &skewed, 200, 110);
        s.frame(Rect::new(0, 0, 20, 6), true, false, 2);
        assert_eq!(held(&s), before);
        s.release();
        assert_eq!(s.dcs_body.capacity() + s.palette.hist.capacity(), 0);
    }

    #[test]
    fn a_split_frame_encodes_the_serial_bytes_and_keeps_each_threads_buffers() {
        // 80 bands, the last of five rows.
        let (w, h) = (640_usize, 479_usize);
        assert!(h.div_ceil(6) >= PAR_MIN_BANDS && w * h >= PAR_MIN_PIXELS);
        let mut x = 1u32;
        let mut noise = || {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 24) as u8
        };
        // 200 exact colours in patches, then a gradient past 256 colours.
        let exact: Vec<[u8; 3]> = (0..w * h)
            .map(|i| {
                let c = (i % w / 7 + i / w / 5 * 3 + usize::from(noise() < 8)) % 200;
                [c as u8, (c * 3) as u8, 255 - c as u8]
            })
            .collect();
        let gradient: Vec<[u8; 3]> = (0..w * h)
            .map(|i| [(i % w * 255 / w) as u8, (i / w * 255 / h) as u8, noise()])
            .collect();
        for (rgb, quantized) in [(exact, false), (gradient, true)] {
            let rgba: Vec<u8> = rgb.iter().flat_map(|&[r, g, b]| [r, g, b, 255]).collect();
            let mut serial = SixelScratch::default();
            serial.encode_on(&rgba, w, h, 1);
            assert_eq!(serial.palette.quantized, quantized);
            assert!(serial.workers.is_empty());
            let body = serial.dcs_body;
            // `encode` itself, on this machine's budget, decodes back.
            assert!(roundtrip(&mut SixelScratch::default(), &rgb, w, h) == body);
            for threads in 2..=4 {
                let mut s = SixelScratch::default();
                s.encode_on(&rgba, w, h, threads);
                assert!(s.dcs_body == body, "{threads} threads differ");
                // Every thread had bands; the serial buffers stayed unused.
                assert_eq!(s.workers.len(), threads);
                assert!(s.workers.iter().all(|(_, text)| text.ends_with('-')));
                assert_eq!(s.band.masks.capacity(), 0);
            }
        }

        // A second frame on four threads reuses every thread's buffers.
        let rgba: Vec<u8> = (0..w * h)
            .flat_map(|i| [(i % 251) as u8, (i % w) as u8, 9, 255])
            .collect();
        let mut s = SixelScratch::default();
        let held = |s: &SixelScratch| {
            let mut held = vec![(s.dcs_body.as_ptr() as usize, s.dcs_body.capacity())];
            for (b, text) in &s.workers {
                held.extend([
                    (b.masks.as_ptr() as usize, b.masks.capacity()),
                    (b.used_colors.as_ptr() as usize, b.used_colors.capacity()),
                    (text.as_ptr() as usize, text.capacity()),
                ]);
            }
            held
        };
        s.encode_on(&rgba, w, h, 4);
        let (before, first) = (held(&s), s.dcs_body.clone());
        s.encode_on(&rgba, w, h, 4);
        assert_eq!(held(&s), before);
        assert_eq!(before.len(), 1 + 4 * 3);
        assert!(s.dcs_body == first);
        s.release();
        assert_eq!(s.workers.capacity() + s.dcs_body.capacity(), 0);
    }
}
