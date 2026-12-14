//! The distance ruler (`d`): two points in the world coordinates of one pane.

use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};

use super::app::App;
use crate::phys::world_to_chip;
use crate::render::SurfaceKind;
use crate::scene::{Camera, Point};

/// Two points measured with `d`, in the world coordinates of one pane.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ruler {
    /// Measuring in the right pane of the Split view.
    pub right: bool,
    pub a: Option<Point>,
    pub b: Option<Point>,
}

impl Ruler {
    /// `(dx, dy)` from A to B in chip coordinates, `+Y` up.
    pub fn delta(&self) -> Option<Point> {
        let (a, b) = (world_to_chip(self.a?), world_to_chip(self.b?));
        Some(Point::new(b.x - a.x, b.y - a.y))
    }

    /// The readout shown on the measured pane's border.
    pub fn label(&self, unit: &str) -> String {
        match (self.a, self.delta()) {
            (_, Some(d)) => format!(
                " dx {:.3}  dy {:.3}  Manhattan {:.3}  Euclidean {:.3} {unit} ",
                d.x,
                d.y,
                d.x.abs() + d.y.abs(),
                d.x.hypot(d.y)
            ),
            (None, _) => " Ruler: click point A ".to_string(),
            (Some(_), None) => " Ruler: click point B ".to_string(),
        }
    }

    /// Sets A, then B; the next point starts a new measurement.
    pub(super) fn click(&mut self, p: Point) {
        if self.a.is_none() || self.b.is_some() {
            (self.a, self.b) = (Some(p), None);
        } else {
            self.b = Some(p);
        }
    }
}

impl App {
    /// Enter while measuring: a ruler point at the centre of its pane.
    pub(super) fn ruler_at_center(&mut self) {
        let Some(mut ruler) = self.ruler else { return };
        let (w, h) = self.pane(ruler.right).canvas_size();
        let camera = self.render_camera(ruler.right);
        ruler.click(camera.screen_to_world(w / 2.0, h / 2.0));
        self.ruler = Some(ruler);
    }
}

/// Line from A to B with both ends marked, over the measured pane drawn by
/// a `kind` surface. Only the part on screen is stepped through.
pub(super) fn draw_ruler(
    buf: &mut Buffer,
    area: Rect,
    kind: SurfaceKind,
    camera: &Camera,
    a: Point,
    b: Point,
) {
    if area.is_empty() {
        return;
    }
    let (ax, ay) = camera.world_to_screen(a);
    let (bx, by) = camera.world_to_screen(b);
    let (w, h) = (f64::from(area.width), f64::from(area.height));
    // A graphics image is sent from the pane's first cell and covers the
    // others; ruler cells are sent every frame so they show over it.
    let graphic = matches!(kind, SurfaceKind::Kitty | SurfaceKind::Sixel);
    let style = Style::new().fg(Color::Yellow).bold();
    let mut put = |x: f64, y: f64, symbol: &str| {
        if !(0.0..w).contains(&x) || !(0.0..h).contains(&y) {
            return;
        }
        let pos = (area.x + x as u16, area.y + y as u16);
        if graphic && pos == (area.x, area.y) {
            return;
        }
        let cell = &mut buf[pos];
        cell.set_symbol(symbol).set_style(style);
        if graphic {
            cell.set_diff_option(CellDiffOption::AlwaysUpdate);
        }
    };
    let (dx, dy) = (bx - ax, by - ay);
    if let Some((t0, t1)) = clip_segment(ax, ay, dx, dy, w, h) {
        let (x0, y0) = (ax + dx * t0, ay + dy * t0);
        let (sx, sy) = (dx * (t1 - t0), dy * (t1 - t0));
        let steps = sx.abs().max(sy.abs()).ceil().max(1.0);
        for i in 0..=steps as usize {
            let t = i as f64 / steps;
            put(x0 + sx * t, y0 + sy * t, "·");
        }
    }
    put(ax, ay, "◆");
    put(bx, by, "◆");
    // Sixel paints its image from the first cell alone, the others being
    // skipped, so marks the ruler leaves are painted over only when that cell
    // is sent again. Tinted by where the ruler lies (the image leaves it
    // uncoloured), it differs, and is sent, as the ruler appears, moves and
    // goes; its symbol and diff option stay as the image set them.
    if kind == SurfaceKind::Sixel {
        let key = [ax, ay, bx, by].iter().fold(0_u64, |k, v| {
            (k ^ v.to_bits()).wrapping_mul(0x0100_0000_01b3)
        });
        let [r, g, b, ..] = key.to_le_bytes();
        buf[(area.x, area.y)].set_fg(Color::Rgb(r, g, b));
    }
}

/// Liang-Barsky: the parameters `t0 <= t1` in `[0, 1]` of the part of
/// `(x, y) + t (dx, dy)` inside `[0, w] × [0, h]`, or `None` when it misses.
fn clip_segment(x: f64, y: f64, dx: f64, dy: f64, w: f64, h: f64) -> Option<(f64, f64)> {
    let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
    for (p, q) in [(-dx, x), (dx, w - x), (-dy, y), (dy, h - y)] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else if p < 0.0 {
            t0 = t0.max(q / p);
        } else {
            t1 = t1.min(q / p);
        }
    }
    (t0 <= t1).then_some((t0, t1))
}
