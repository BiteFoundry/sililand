//! The cross-section dock (`X`): a cut line over the layout pane, and the
//! layers under it, bottom to top, drawn in half blocks.

use std::hash::{DefaultHasher, Hash, Hasher};

use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::Line;
use ratatui::widgets::Block;

use super::app::{App, Focus, ViewMode, file_stem, save_unique};
use super::ruler::clip_segment;
use super::view::{MUTED, field, heading};
use crate::export::cross_section::write_cross_section_svg;
use crate::export::svg::SvgTheme;
use crate::lab::MissionGoal;
use crate::phys::{CrossSection, CrossSpan, PhysRef, PhysicalLayout, StackRole};
use crate::render::SurfaceKind;
use crate::scene::{Camera, Point, Rgba};

/// Columns of the layer names left of the stack, the last kept for the
/// scroll arrows.
const LABEL_W: u16 = 6;
const SUBSTRATE: Color = Color::Rgb(96, 84, 72);
const OXIDE: Color = Color::Rgb(22, 26, 34);

/// The panel docked under the canvases; one shows at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BottomDock {
    Waveform,
    CrossSection,
}

/// Two-click entry of a new cut line (`p`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CutPick {
    Idle,
    PickA,
    /// A is set, at this world point.
    PickB(Point),
}

/// `(a, b)` bits, cell depth, overview generation and visible layers.
type SliceKey = ([u64; 4], Option<usize>, u64, u64);

/// The cut line (world coordinates, `+Y` down) and its dock.
#[derive(Debug, Clone)]
pub struct CrossSectionState {
    pub a: Point,
    pub b: Point,
    pub pick: CutPick,
    /// Where the cursor is along the line, `0` at A.
    pub cursor_t: f64,
    /// Stack rows hidden below the dock.
    pub scroll_row: usize,
    /// The dock and its stack of the last frame; empty while hidden.
    pub area: Rect,
    pub plot_area: Rect,
    cached: Option<(SliceKey, CrossSection)>,
    /// How often the layout was sliced.
    slices: u64,
    /// The first dock drawn scrolls to the layers under the cursor.
    center_cursor_layer: bool,
}

impl CrossSectionState {
    fn new(a: Point, b: Point) -> Self {
        Self {
            a,
            b,
            pick: CutPick::Idle,
            cursor_t: 0.5,
            scroll_row: 0,
            area: Rect::default(),
            plot_area: Rect::default(),
            cached: None,
            slices: 0,
            center_cursor_layer: false,
        }
    }

    /// The slice of the last frame.
    pub fn section(&self) -> Option<&CrossSection> {
        self.cached.as_ref().map(|(_, s)| s)
    }

    /// How often the layout was sliced: only for a new line, depth,
    /// layout or set of visible layers.
    pub fn slice_count(&self) -> u64 {
        self.slices
    }

    pub(super) fn invalidate(&mut self) {
        self.cached = None;
    }

    fn at(&self, t: f64) -> Point {
        Point::new(
            self.a.x + t * (self.b.x - self.a.x),
            self.a.y + t * (self.b.y - self.a.y),
        )
    }

    /// The `t` range the cursor's column covers.
    fn cursor_range(&self) -> (f64, f64) {
        let w = self.plot_area.width;
        let half = if w > 1 { 0.5 / f64::from(w - 1) } else { 0.0 };
        (self.cursor_t - half, self.cursor_t + half)
    }
}

/// Where a pane's cut line was last drawn, in screen cells of its canvas.
#[derive(Debug, Default, Clone)]
pub(super) struct CutOverlay {
    /// A, B and the cursor; the ruler's two ends when one shows beside it.
    cut: Option<[(f64, f64); 3]>,
    ruler: Option<[(f64, f64); 2]>,
    area: Rect,
    /// Changes whenever the marks move, for the Sixel overlay key.
    generation: u64,
    /// Flips whenever the graphics behind the marks were sent again, so the
    /// marks are sent again too; they are not sent on other frames.
    mark: bool,
}

/// Column of `t` in a stack `w` columns wide; `t = 1` is the last one.
fn col(t: f64, w: u16) -> u16 {
    let last = w.saturating_sub(1);
    ((t.clamp(0.0, 1.0) * f64::from(last)).round() as u16).min(last)
}

fn rgb(c: Rgba) -> Color {
    Color::Rgb(c.r, c.g, c.b)
}

/// A span's net or component name.
fn span_name(phys: &PhysicalLayout, s: &CrossSpan) -> String {
    match s.ref_id {
        Some(PhysRef::Net(id)) => phys.net(id).map(|n| n.net_name.to_string()),
        Some(PhysRef::Component(id)) => phys.component(id).map(|c| c.inst_name.to_string()),
        None => None,
    }
    .unwrap_or_else(|| "(unnamed)".to_string())
}

impl App {
    /// The pane the cut line is over: the layout pane on screen.
    pub(super) fn xsec_pane(&self) -> Option<bool> {
        self.layout_shown()
            .then_some(self.view_mode == ViewMode::Split)
    }

    pub fn cross_section(&self) -> Option<&CrossSectionState> {
        self.cross_section.as_ref()
    }

    /// The panel docked under the canvases, before any room is checked.
    pub(super) fn active_dock(&self) -> Option<BottomDock> {
        let wave = self.vcd.as_ref().is_some_and(|v| v.visible) && self.design.is_some();
        match (self.cross_section.is_some(), wave) {
            (true, true) => Some(self.dock_front),
            (true, false) => Some(BottomDock::CrossSection),
            (false, true) => Some(BottomDock::Waveform),
            (false, false) => None,
        }
    }

    /// `X`: opens the cut line and its dock, brings the dock in front of the
    /// waveform, or closes both.
    pub(super) fn toggle_cross_section(&mut self) {
        if self.cross_section.is_some() {
            if self.active_dock() != Some(BottomDock::Waveform) {
                self.close_cross_section();
                self.layout_canvases();
                return;
            }
        } else {
            let Some(right) = self.xsec_pane() else {
                return;
            };
            let (a, b) = self.first_cut(right);
            self.cross_section = Some(CrossSectionState::new(a, b));
            self.status =
                "Cross-section: h/l cursor  j/k move  r rotate  p pick  Enter select".to_string();
        }
        self.dock_front = BottomDock::CrossSection;
        self.layout_canvases();
        if self.xsec_shown() {
            self.set_focus(Focus::CrossSection);
        }
    }

    /// The cut line from chip point `a` to `b` (µm, `+Y` up), its cursor at
    /// `cursor_t`, docked in front and focused, its first dock scrolled to
    /// the layers under the cursor. It needs no canvas, so a lesson opens it
    /// before its first frame.
    pub(super) fn open_cross_section_at(&mut self, a: Point, b: Point, cursor_t: f64) {
        let world = |p: Point| Point::new(p.x, -p.y);
        let mut cs = CrossSectionState::new(world(a), world(b));
        cs.cursor_t = cursor_t;
        cs.center_cursor_layer = true;
        self.cross_section = Some(cs);
        self.dock_front = BottomDock::CrossSection;
        self.set_focus(Focus::CrossSection);
    }

    /// Ends the cut line, its picking and its dock.
    pub(super) fn close_cross_section(&mut self) {
        self.cross_section = None;
        if self.focus == Focus::CrossSection {
            self.set_focus(Focus::Canvas);
        }
    }

    /// The finished ruler of the pane, else across the selection, else
    /// across the middle of the view.
    fn first_cut(&mut self, right: bool) -> (Point, Point) {
        if let Some(r) = self.ruler
            && r.right == right
            && let (Some(a), Some(b)) = (r.a, r.b)
            && (b.x - a.x).hypot(b.y - a.y) >= 1e-9
        {
            self.ruler = None;
            return (a, b);
        }
        let phys = self.layout.phys.as_ref().expect("a layout on screen");
        let selected = (self.selected).and_then(|s| phys.bounds_of(s, self.layout.xprobe.as_ref()));
        if let Some(bb) = selected {
            let (y, pad) = (bb.center().y, 0.2 * bb.width());
            let (mut x0, mut x1) = (bb.min_x - pad, bb.max_x + pad);
            if x1 - x0 < 2.0 {
                let x = bb.center().x;
                (x0, x1) = (x - 1.0, x + 1.0);
            }
            return (Point::new(x0, y), Point::new(x1, y));
        }
        let (w, h) = self.pane(right).canvas_size();
        let view = if w > 0.0 && h > 0.0 {
            self.render_camera(right).viewport_aabb(w, h)
        } else {
            phys.bounds
        };
        let y = view.center().y;
        (
            Point::new(view.min_x + 0.2 * view.width(), y),
            Point::new(view.min_x + 0.8 * view.width(), y),
        )
    }

    /// Keys of the focused dock; `false` for other keys.
    pub(super) fn xsec_key(&mut self, code: KeyCode) -> bool {
        let Some(right) = self.xsec_pane() else {
            return false;
        };
        let zoom = self.render_camera(right).zoom;
        let pending_ruler = self.ruler.is_some_and(|r| r.b.is_none());
        let Some(cs) = &mut self.cross_section else {
            return false;
        };
        match code {
            KeyCode::Esc if cs.pick != CutPick::Idle => {
                cs.pick = CutPick::Idle;
                self.status = "Cross-section: pick cancelled".to_string();
            }
            KeyCode::Esc => {
                self.close_cross_section();
                self.layout_canvases();
            }
            KeyCode::Char(c @ ('h' | 'l' | 'H' | 'L')) => {
                let step = match c {
                    'h' => -1,
                    'l' => 1,
                    'H' => -5,
                    _ => 5,
                };
                if cs.step_cursor(step) {
                    self.mark_mission(MissionGoal::MoveCutCursor);
                }
            }
            KeyCode::Left | KeyCode::Right => {
                if cs.step_cursor(if code == KeyCode::Left { -1 } else { 1 }) {
                    self.mark_mission(MissionGoal::MoveCutCursor);
                }
            }
            KeyCode::Char(c @ ('j' | 'k' | 'J' | 'K')) => {
                let cells = match c {
                    'j' => 1.0,
                    'k' => -1.0,
                    'J' => 5.0,
                    _ => -5.0,
                };
                if cs.shift(cells / zoom) {
                    self.mark_mission(MissionGoal::SlideCut);
                }
            }
            KeyCode::Down | KeyCode::Up => {
                if cs.shift(if code == KeyCode::Down { 1.0 } else { -1.0 } / zoom) {
                    self.mark_mission(MissionGoal::SlideCut);
                }
            }
            KeyCode::Char('r') => {
                cs.rotate();
                self.mark_mission(MissionGoal::RotateCut);
            }
            KeyCode::Char('p') => {
                cs.pick = CutPick::PickA;
                if pending_ruler {
                    self.ruler = None;
                }
                self.status = "Cross-section: click point A on the layout".to_string();
            }
            KeyCode::PageUp => cs.scroll_row += 1,
            KeyCode::PageDown => cs.scroll_row = cs.scroll_row.saturating_sub(1),
            KeyCode::Enter => self.select_at_cursor(),
            KeyCode::Char('e') => self.export_cross_section(),
            _ => return false,
        }
        true
    }

    /// `e` in the dock, or the palette: the cut line's section as
    /// `<layout>.xsec.svg` in the export folder, its DRC as shown,
    /// numbered past existing files.
    pub(super) fn export_cross_section(&mut self) {
        self.xsec_slice();
        let section = self
            .cross_section
            .as_ref()
            .and_then(CrossSectionState::section);
        let (Some(phys), Some(section)) = (&self.layout.phys, section) else {
            return;
        };
        let drc = self.layout.drc_visible;
        self.status = save_unique(&self.export_dir, &file_stem(&phys.title), "xsec.svg", |w| {
            write_cross_section_svg(section, SvgTheme::Dark, drc, w)
        });
    }

    /// Enter: selects the topmost named item under the cursor.
    fn select_at_cursor(&mut self) {
        let target = self
            .spans_at_cursor()
            .into_iter()
            .find_map(|(_, s)| s.design_ref);
        match target {
            Some(target) => self.select_ref(Some(target), false),
            None => self.status = "Cross-section: nothing named under the cursor".to_string(),
        }
    }

    /// The spans the cursor's column crosses, topmost layer first, with
    /// each one's stack position.
    fn spans_at_cursor(&mut self) -> Vec<(usize, CrossSpan)> {
        self.xsec_slice();
        let Some(cs) = &self.cross_section else {
            return Vec::new();
        };
        let Some(section) = cs.section() else {
            return Vec::new();
        };
        let (lo, hi) = cs.cursor_range();
        let mut out = Vec::new();
        for (i, spans) in section.spans_by_layer.iter().enumerate().rev() {
            out.extend(
                (spans.iter())
                    .filter(|s| s.t0 <= hi && s.t1 >= lo)
                    .map(|s| (i, s.clone())),
            );
        }
        out
    }

    /// A left press on the dock: focus, and the cursor to a stack column.
    pub(super) fn xsec_click(&mut self, pos: Position) -> bool {
        let Some(cs) = self.cross_section.as_mut().filter(|c| c.area.contains(pos)) else {
            return false;
        };
        let plot = cs.plot_area;
        let before = cs.cursor_t;
        if plot.contains(pos) && plot.width > 1 {
            cs.cursor_t = f64::from(pos.x - plot.x) / f64::from(plot.width - 1);
        }
        if cs.cursor_t != before {
            self.mark_mission(MissionGoal::MoveCutCursor);
        }
        self.drag = None;
        self.set_focus(Focus::CrossSection);
        true
    }

    /// Whether a click on pane `right` sets a point of the cut line.
    pub(super) fn picking_on(&self, right: bool) -> bool {
        self.xsec_pane() == Some(right)
            && self
                .cross_section
                .as_ref()
                .is_some_and(|c| c.pick != CutPick::Idle)
    }

    /// A click while picking: A, then B; a B on A is asked for again.
    pub(super) fn pick_point(&mut self, p: Point) {
        let Some(cs) = &mut self.cross_section else {
            return;
        };
        self.status = match cs.pick {
            CutPick::Idle => return,
            CutPick::PickA => {
                cs.pick = CutPick::PickB(p);
                "Cross-section: click point B".to_string()
            }
            CutPick::PickB(a) if (p.x - a.x).hypot(p.y - a.y) < 1e-9 => {
                "Cross-section: B is on A, click another point B".to_string()
            }
            CutPick::PickB(a) => {
                (cs.a, cs.b, cs.pick, cs.cursor_t) = (a, p, CutPick::Idle, 0.5);
                "Cross-section: new cut line".to_string()
            }
        };
    }

    /// Slices the layout under the cut line unless the last slice still
    /// holds: overlays, cones, the cursor and DRC visibility leave it alone.
    pub(super) fn xsec_slice(&mut self) {
        let (Some(cs), Some(phys)) = (&mut self.cross_section, &self.layout.phys) else {
            return;
        };
        let mut visible = DefaultHasher::new();
        for l in &phys.layers {
            (l.id, l.visible).hash(&mut visible);
        }
        let key = (
            [cs.a.x, cs.a.y, cs.b.x, cs.b.y].map(f64::to_bits),
            self.layout.max_depth,
            self.layout.overview_gen,
            visible.finish(),
        );
        if cs.cached.as_ref().is_some_and(|(k, _)| *k == key) {
            return;
        }
        let section = phys.slice_cross_section(
            cs.a,
            cs.b,
            self.layout.max_depth,
            self.layout.xprobe.as_ref(),
            self.layout.drc.as_ref(),
        );
        cs.cached = Some((key, section));
        cs.slices += 1;
    }

    /// The overlay key of pane `right` this frame: the ruler's own key when
    /// it shows alone, else a new one whenever the cut line, its cursor or a
    /// ruler beside it lands on other cells. Under a modal over the same
    /// canvas the marks stay where they were.
    pub(super) fn overlay_key(&mut self, right: bool, camera: &Camera) -> Option<[u64; 4]> {
        let ruler = (self.ruler.filter(|r| r.right == right))
            .and_then(|r| Some((r.a?, r.b.unwrap_or(r.a?))));
        let canvas = self.pane(right).canvas;
        let cut = (self.cross_section.as_ref())
            .filter(|_| self.xsec_pane() == Some(right))
            .map(|cs| [cs.a, cs.b, cs.at(cs.cursor_t)]);
        let frozen = self.modal.is_some();
        let track = &mut self.cut_overlays[usize::from(right)];
        let Some(cut) = cut else {
            track.cut = None;
            return ruler.map(|(a, b)| super::ruler::overlay_key(camera, a, b));
        };
        if !(frozen && track.cut.is_some() && track.area == canvas) {
            let cut = Some(cut.map(|p| camera.world_to_screen(p)));
            let ruler = ruler.map(|(a, b)| [a, b].map(|p| camera.world_to_screen(p)));
            if (track.cut, track.ruler, track.area) != (cut, ruler, canvas) {
                track.generation += 1;
            }
            (track.cut, track.ruler, track.area) = (cut, ruler, canvas);
        }
        Some([u64::MAX, u64::MAX, track.generation, 0])
    }

    /// The cut line and cursor over pane `right` where they were last
    /// placed, sent again after the pane's graphics were.
    pub(super) fn draw_cut_overlay(&mut self, buf: &mut Buffer, right: bool, redrew: bool) {
        let pane = self.pane(right);
        let (area, kind) = (pane.canvas, pane.surface.kind());
        let track = &mut self.cut_overlays[usize::from(right)];
        let Some([a, b, cursor]) = track.cut else {
            return;
        };
        if redrew {
            track.mark = !track.mark;
        }
        let graphic = matches!(kind, SurfaceKind::Kitty | SurfaceKind::Sixel);
        // Indexed 6 and 3 are cyan and yellow again: a different cell, the same look.
        let (cyan, yellow) = if track.mark {
            (Color::Indexed(6), Color::Indexed(3))
        } else {
            (Color::Cyan, Color::Yellow)
        };
        draw_cutline(buf, area, graphic, (a, b, cursor), (cyan, yellow));
    }

    /// The dock: header, layer names, the stack, and the axis.
    pub(super) fn render_cross_section(&mut self, frame: &mut Frame, area: Rect) {
        self.xsec_slice();
        let header = self.xsec_header();
        let focused = self.focus == Focus::CrossSection;
        let drc_visible = self.layout.drc_visible;
        let Some(cs) = &mut self.cross_section else {
            return;
        };
        let color = if focused { super::view::ACCENT } else { MUTED };
        let block = Block::bordered()
            .title(header)
            .border_style(Style::new().fg(color));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        cs.area = area;
        cs.plot_area = Rect::default();
        let Some((_, section)) = &cs.cached else {
            return;
        };
        if inner.height < 2 || inner.width <= LABEL_W + 1 {
            return;
        }
        let rows = inner.height - 1;
        let plot = Rect::new(inner.x + LABEL_W, inner.y, inner.width - LABEL_W, rows);
        cs.plot_area = plot;
        // Bottom-up rows: the substrate, then each layer.
        let total = section.stack.len() + 1;
        let shown = usize::from(rows).min(total);
        if std::mem::take(&mut cs.center_cursor_layer) {
            let (t0, t1) = cs.cursor_range();
            let hit: Vec<usize> = (section.spans_by_layer.iter().enumerate())
                .filter(|(_, spans)| spans.iter().any(|s| s.t0 <= t1 && s.t1 >= t0))
                .map(|(k, _)| k + 1)
                .collect();
            cs.scroll_row = match (hit.first(), hit.last()) {
                (Some(lo), Some(hi)) => {
                    ((lo + hi) / 2).saturating_sub(shown / 2).min(total - shown)
                }
                _ => 0,
            };
        }
        cs.scroll_row = cs.scroll_row.min(total - shown);
        let first = total - shown - cs.scroll_row;
        let grid = stack_grid(section, plot.width);
        let cursor = col(cs.cursor_t, plot.width);
        let buf = frame.buffer_mut();
        for (y, row) in (plot.y..).zip((first..first + shown).map(|i| total - 1 - i)) {
            let (name, fg) = match row.checked_sub(1) {
                Some(k) => (section.stack[k].short.as_str(), rgb(section.stack[k].color)),
                None => ("Si", SUBSTRATE),
            };
            let width = usize::from(LABEL_W - 1);
            let name: String = if name.chars().count() > width {
                name.chars().take(width - 1).chain(['…']).collect()
            } else {
                name.to_string()
            };
            buf.set_stringn(inner.x, y, &name, width, Style::new().fg(fg).bold());
            for x in 0..plot.width {
                let (top, bottom) = (grid.at(2 * row + 1, x), grid.at(2 * row, x));
                let cell = &mut buf[(plot.x + x, y)];
                if x == cursor && top == OXIDE && bottom == OXIDE {
                    cell.set_symbol("│")
                        .set_style(Style::new().fg(Color::Yellow).bg(OXIDE));
                    continue;
                }
                cell.set_symbol("▀")
                    .set_style(Style::new().fg(top).bg(bottom));
                if x == cursor {
                    cell.modifier.insert(Modifier::REVERSED);
                }
            }
        }
        let arrow = Style::new().fg(Color::Yellow);
        if first > 0 {
            buf.set_string(inner.x + LABEL_W - 1, plot.y, "▲", arrow);
        }
        if cs.scroll_row > 0 {
            buf.set_string(inner.x + LABEL_W - 1, plot.y + rows - 1, "▼", arrow);
        }
        // The axis: 0, L/2 and L, and the DRC violations crossed.
        let (y, w) = (plot.bottom(), usize::from(plot.width));
        let length = section.length_um;
        let ends = [format!("{:.2} µm", length / 2.0), format!("{length:.2} µm")];
        let muted = Style::new().fg(MUTED);
        buf.set_stringn(plot.x, y, "0.0 µm", w, muted);
        let mid = (w / 2).saturating_sub(ends[0].chars().count() / 2);
        if mid > 7 && mid + ends[0].chars().count() + ends[1].chars().count() < w {
            buf.set_string(plot.x + mid as u16, y, &ends[0], muted);
        }
        let right = w.saturating_sub(ends[1].chars().count());
        if right > 7 {
            buf.set_string(plot.x + right as u16, y, &ends[1], muted);
        }
        if drc_visible {
            for &(t0, _) in &section.drc_spans {
                let x = col(t0, plot.width);
                let n = usize::from(plot.width - x);
                buf.set_stringn(plot.x + x, y, "!DRC", n, Style::new().fg(Color::Red).bold());
            }
        }
    }

    /// The dock's title: length, cursor position and what is under it, the
    /// RC of its net with `w`, and the other dock's key.
    fn xsec_header(&mut self) -> Line<'static> {
        let under = self.spans_at_cursor();
        let Some(cs) = &self.cross_section else {
            return Line::default();
        };
        let length = cs.section().map_or(0.0, |s| s.length_um);
        let mut text = format!(
            " Cross-Section (L={length:.2}µm) | {:.2}µm: ",
            cs.cursor_t * length
        );
        let (Some(section), Some(phys)) = (cs.section(), &self.layout.phys) else {
            return Line::from(text);
        };
        match under.first() {
            Some((i, s)) => {
                let layer = &section.stack[*i];
                text += &format!("{} ({})", layer.name, span_name(phys, s));
            }
            None => text += "oxide",
        }
        if let Some((p, res)) = self.xsec_rc(&under) {
            let (r, t) = match res {
                true => (
                    format!("{:.1}Ω", p.total_res_ohm),
                    format!("~{:.1}ps", p.elmore_ps),
                ),
                false => ("-".into(), "-".into()),
            };
            text += &format!(" | ΣR {r} C {:.1}fF {t} (0.5ΣRC)", p.total_cap_ff);
        }
        if self.vcd.is_some() && self.design.is_some() {
            text += " [X: Cross-Section | W: Waveform]";
        }
        text.push(' ');
        Line::from(text)
    }

    /// The SPEF parasitics of the topmost net under the cursor with `w` on,
    /// and whether the SPEF gave it resistance.
    fn xsec_rc(&self, under: &[(usize, CrossSpan)]) -> Option<(&crate::phys::NetParasitics, bool)> {
        let (spef, phys) = (self.spef.as_ref()?, self.layout.phys.as_ref()?);
        if !self.show_rc_heatmap {
            return None;
        }
        let i = under.iter().find_map(|(_, s)| match s.ref_id {
            Some(PhysRef::Net(id)) => spef.lookup_index(&phys.net(id)?.net_name),
            _ => None,
        })?;
        Some((&spef.nets[i], spef.net_has_res(i)))
    }

    /// Inspector lines for the cursor: every span it crosses, with the
    /// layer, owner and width along the line, and the RC of its net.
    pub(super) fn xsec_lines(&mut self) -> Vec<Line<'static>> {
        let under = self.spans_at_cursor();
        let (Some(cs), Some(phys)) = (&self.cross_section, &self.layout.phys) else {
            return Vec::new();
        };
        let Some(section) = cs.section() else {
            return Vec::new();
        };
        let at = format!("{:.2} µm", cs.cursor_t * section.length_um);
        let mut out = vec![Line::default(), heading("Cross-Section", &at)];
        if under.is_empty() {
            out.push(Line::from("Oxide only").fg(MUTED));
        }
        for (i, s) in &under {
            let width = (s.t1 - s.t0) * section.length_um;
            out.push(field(
                &section.stack[*i].name,
                format!("{}  {width:.3} µm", span_name(phys, s)),
            ));
        }
        if let Some((p, res)) = self.xsec_rc(&under) {
            let (r, t) = match res {
                true => (
                    format!("{:.1} Ω", p.total_res_ohm),
                    format!("{:.1} ps", p.elmore_ps),
                ),
                false => ("-".into(), "-".into()),
            };
            out.push(field("RC", format!("{r}  {:.1} fF  {t}", p.total_cap_ff)));
        }
        out
    }
}

impl CrossSectionState {
    /// Moves the cursor `cols` stack columns; whether it moved.
    fn step_cursor(&mut self, cols: i32) -> bool {
        let w = self.plot_area.width;
        let before = self.cursor_t;
        if w > 1 {
            let last = i32::from(w - 1);
            let c = (i32::from(col(self.cursor_t, w)) + cols).clamp(0, last);
            self.cursor_t = f64::from(c) / f64::from(last);
        }
        self.cursor_t != before
    }

    /// Moves the line `by` world units across itself; whether it moved.
    fn shift(&mut self, by: f64) -> bool {
        let (dx, dy) = (self.b.x - self.a.x, self.b.y - self.a.y);
        let len = dx.hypot(dy);
        if len < 1e-9 {
            return false;
        }
        let (nx, ny) = (-dy / len * by, dx / len * by);
        self.a = Point::new(self.a.x + nx, self.a.y + ny);
        self.b = Point::new(self.b.x + nx, self.b.y + ny);
        true
    }

    /// Turns the line a quarter about its middle.
    fn rotate(&mut self) {
        let c = self.at(0.5);
        let (hx, hy) = ((self.b.x - self.a.x) / 2.0, (self.b.y - self.a.y) / 2.0);
        self.a = Point::new(c.x + hy, c.y - hx);
        self.b = Point::new(c.x - hy, c.y + hx);
    }
}

/// Half-block colours of the stack: two sub-rows per row, bottom up.
struct Grid {
    w: u16,
    px: Vec<Color>,
}

impl Grid {
    fn at(&self, sub: usize, x: u16) -> Color {
        self.px[sub * usize::from(self.w) + usize::from(x)]
    }

    fn set(&mut self, sub: usize, x: u16, c: Color) {
        self.px[sub * usize::from(self.w) + usize::from(x)] = c;
    }
}

/// Each layer's material on the bottom half of its row, over oxide, and
/// the substrate under all. A cut fills only its own half unless the
/// layers it joins both show material in its column: then it runs from
/// the lower one's to the upper one's.
fn stack_grid(section: &CrossSection, w: u16) -> Grid {
    let rows = section.stack.len() + 1;
    let mut grid = Grid {
        w,
        px: vec![OXIDE; 2 * rows * usize::from(w)],
    };
    for x in 0..w {
        grid.set(0, x, SUBSTRATE);
        grid.set(1, x, SUBSTRATE);
    }
    let cols = |s: &CrossSpan| col(s.t0, w)..=col(s.t1, w);
    let covered: Vec<Vec<bool>> = (section.spans_by_layer.iter())
        .map(|spans| {
            let mut on = vec![false; usize::from(w)];
            for x in spans.iter().flat_map(cols) {
                on[usize::from(x)] = true;
            }
            on
        })
        .collect();
    let index = |id| section.stack.iter().position(|l| l.id == id);
    for (k, (layer, spans)) in section
        .stack
        .iter()
        .zip(&section.spans_by_layer)
        .enumerate()
    {
        let color = rgb(layer.color);
        let slab = 2 * (k + 1);
        let joins = match (layer.role, layer.connects_below, layer.connects_above) {
            (StackRole::Cut, Some(lo), Some(hi)) => index(lo).zip(index(hi)),
            _ => None,
        };
        for x in spans.iter().flat_map(cols) {
            let bridged = joins
                .filter(|&(lo, hi)| covered[lo][usize::from(x)] && covered[hi][usize::from(x)]);
            match bridged {
                Some((lo, hi)) => {
                    for sub in 2 * (lo + 1) + 1..2 * (hi + 1) {
                        grid.set(sub, x, color);
                    }
                }
                None => grid.set(slab, x, color),
            }
        }
    }
    grid
}

/// The cut line, dotted, from A to B with both ends marked and the cursor
/// on it, over `area`. Graphics surfaces keep their first cell, which sends
/// the image, and have the marks sent like any text, only when they change.
fn draw_cutline(
    buf: &mut Buffer,
    area: Rect,
    graphic: bool,
    ((ax, ay), (bx, by), (cx, cy)): ((f64, f64), (f64, f64), (f64, f64)),
    (cyan, yellow): (Color, Color),
) {
    if area.is_empty() {
        return;
    }
    let (w, h) = (f64::from(area.width), f64::from(area.height));
    let mut put = |x: f64, y: f64, symbol: &str, fg: Color| {
        if !(0.0..w).contains(&x) || !(0.0..h).contains(&y) {
            return;
        }
        let pos = (area.x + x as u16, area.y + y as u16);
        if !(graphic && pos == (area.x, area.y)) {
            let cell = &mut buf[pos];
            cell.set_symbol(symbol)
                .set_style(Style::new().fg(fg).bold());
            cell.set_diff_option(CellDiffOption::None);
        }
    };
    let (dx, dy) = (bx - ax, by - ay);
    if let Some((t0, t1)) = clip_segment(ax, ay, dx, dy, w, h) {
        let (x0, y0) = (ax + dx * t0, ay + dy * t0);
        let (sx, sy) = (dx * (t1 - t0), dy * (t1 - t0));
        let steps = sx.abs().max(sy.abs()).ceil().max(1.0);
        for i in 0..=steps as usize {
            let t = i as f64 / steps;
            put(x0 + sx * t, y0 + sy * t, "·", cyan);
        }
    }
    put(ax, ay, "◆", cyan);
    put(bx, by, "◆", cyan);
    put(cx, cy, "▲", yellow);
}
