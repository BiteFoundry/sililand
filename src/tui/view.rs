use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, List, ListItem, ListState, Paragraph, Sparkline};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::app::{App, DieViewMode, Focus, SchematicFocus, ViewMode};
use super::cross_section::BottomDock;
use super::flow_session::FlowSession;
use super::inspector::log_tail;
use super::modals::{Modal, render_help, render_lab_picker};
use super::pnr_session::{PnrSession, SPEEDS_MS};
use super::ruler::draw_ruler;
use crate::ir::{DesignRef, InstanceId};
use crate::phys::{PhysicalLayout, die_area_bounds_with_kind, die_blend};
use crate::render::{FrameContext, LabelMode};
use crate::scene::{Aabb, Layer};
use crate::schematic::{ConeDir, ConeOptions};

pub(super) const ACCENT: Color = Color::Cyan;
pub(super) const MUTED: Color = Color::DarkGray;
// Each legend is a head, the view's own key hints, then a tail.
const NAV_HEAD: &str = "hjkl:Pan  +/-:Zoom  f:Fit  ";
const PANE_HEAD: &str = "Tab:Pane  hjkl:Pan  +/-:Zoom  f:Fit  ";
const FLOW_HEAD: &str = "[/]:Stage  Tab:Pane  hjkl:Pan  +/-:Zoom  f:Fit  ";
const LEGEND_TAIL: &str = "Enter:Dive  u:Up  /:Search  n:Next  1-9:Layers  v:P&R  g:Surface  m:Minimap  e:SVG  ?:Help  q:Quit";
const PNR_LEGEND: &str = "Space:Play  .:Step  [/]:Speed  r:Replay  t:Heatmap  v:Schematic  hjkl:Pan  +/-:Zoom  f:Fit  Enter:Dive  u:Up  /:Search  1-9:Layers  e:SVG  ?:Help  q:Quit";
const LAYOUT_TAIL: &str =
    "c:Center  d:Ruler  </>:Depth  o/O:Opacity  1-9:Layers  v:View  e:SVG  ?:Help  q:Quit";
const COMPARE_TAIL: &str = "c:Match  Enter:Dive  u:Up  /:Search  n:Next  1-9:Layers  v:Split/Gate/RTL  e:SVG  ?:Help  q:Quit";
/// P&R HUD: seven text rows and a three-row HPWL sparkline inside a border.
const HUD_HEIGHT: u16 = 12;
/// Height of the minimap pane, and the right column height it needs.
const MINIMAP_HEIGHT: u16 = 10;
const MINIMAP_MIN_COLUMN: u16 = 14;

/// Screen regions of one frame.
pub(super) struct Regions {
    top: Rect,
    side: Rect,
    left: Rect,
    right: Rect,
    info: Rect,
    bottom: Rect,
    /// The docked panel under the canvases, waveform or cross-section;
    /// empty while hidden.
    pub(super) dock: Rect,
    /// The sandbox's input strip above the dock; empty while hidden.
    pub(super) sandbox_bar: Rect,
}

impl App {
    pub fn render(&mut self, frame: &mut Frame) {
        // First frame and resizes: the canvases' first fit, or the same view
        // centre and zoom on the new size.
        self.area = frame.area();
        self.layout_canvases();
        self.refresh_search();
        self.ensure_parity();
        let Regions {
            top,
            side,
            left,
            right,
            info,
            bottom,
            dock,
            sandbox_bar,
        } = self.regions(frame.area());
        let split = self.view_mode == ViewMode::Split;
        let (canvas, right_canvas) = (self.left.canvas, self.right.canvas);
        let cameras = [false, true].map(|right| self.render_camera(right));
        let (left_overlay, right_overlay) = (
            self.overlay_key(false, &cameras[0]),
            self.overlay_key(true, &cameras[1]),
        );
        frame.render_widget(self.canvas_block(false), left);
        if split {
            frame.render_widget(self.canvas_block(true), right);
        }
        // The flow's layout pane before its first stage shows what it waits
        // for instead of a scene.
        let waiting = self
            .flow
            .as_ref()
            .filter(|_| self.layout.phys.is_none() && self.pane_view(split) == ViewMode::Layout);
        let modal = self.modal.is_some();
        // By value, before the surfaces are borrowed to draw.
        let frame_of = |right: bool| {
            let ctx = FrameContext {
                scene_gen: self.pane(right).scene_gen,
                obscured: modal,
                interactive: self.pane_animating(right) || self.is_dragging(),
                die_view: self.pane_optical_active(right),
                label_mode: self.label_mode,
            };
            (self.render_camera(right), ctx, self.pane_highlight(right))
        };
        let ((left_camera, left_ctx, left_highlight), (right_camera, right_ctx, right_highlight)) =
            (frame_of(false), frame_of(true));
        let mut redrew = [false; 2];
        if waiting.is_none() || split {
            self.left.surface.set_text_overlay(left_overlay);
            self.left.surface.render(
                &self.left.scene,
                &left_camera,
                left_highlight,
                canvas,
                frame.buffer_mut(),
                left_ctx,
            );
            redrew[0] = self.left.surface.redrew();
        }
        if split && waiting.is_none() {
            self.right.surface.set_text_overlay(right_overlay);
            self.right.surface.render(
                &self.right.scene,
                &right_camera,
                right_highlight,
                right_canvas,
                frame.buffer_mut(),
                right_ctx,
            );
            redrew[1] = self.right.surface.redrew();
        }
        if let Some(flow) = waiting {
            let area = if split { right_canvas } else { canvas };
            frame.render_widget(Paragraph::new(waiting_lines(flow, area.height)), area);
        }
        if let Some(ruler) = self.ruler
            && let Some(a) = ruler.a
        {
            let pane = self.pane(ruler.right);
            let b = ruler.b.unwrap_or(a);
            draw_ruler(
                frame.buffer_mut(),
                pane.canvas,
                pane.surface.kind(),
                &self.render_camera(ruler.right),
                a,
                b,
            );
        }
        if let Some(right) = self.xsec_pane() {
            self.draw_cut_overlay(frame.buffer_mut(), right, redrew[usize::from(right)]);
        }

        match self.active_dock().filter(|_| !dock.is_empty()) {
            Some(BottomDock::Waveform) => {
                let focused = self.focus == Focus::Waveform;
                let (compare, sim) = (self.compare.is_some(), self.sandbox.is_some());
                if let Some(vcd) = &mut self.vcd {
                    let side = compare.then_some(if vcd.active_is_gate { "Gate" } else { "RTL" });
                    vcd.render(frame, dock, focused, side, sim);
                }
            }
            Some(BottomDock::CrossSection) => self.render_cross_section(frame, dock),
            None => {}
        }
        if !sandbox_bar.is_empty() {
            self.render_sandbox(frame, sandbox_bar);
        }
        if !side.is_empty() {
            self.render_sidebar(frame, side);
        }
        let hud = !info.is_empty() && self.render_info(frame, info);
        frame.render_widget(Paragraph::new(self.top_line(hud, top.width)), top);
        frame.render_widget(Paragraph::new(self.footer_lines(bottom.width)), bottom);
        match &self.modal {
            Some(Modal::Help) => {
                render_help(frame, &mut self.help_scroll, self.lab_guide.is_some());
            }
            Some(Modal::Search(search)) => self.render_search(frame, search),
            Some(Modal::LabPicker { cursor }) => {
                render_lab_picker(frame, *cursor, self.lab_guide.map(|g| g.id));
            }
            Some(Modal::CommandPalette { query, cursor }) => {
                self.render_palette(frame, query, *cursor);
            }
            Some(Modal::PathPicker { query, cursor }) => {
                self.render_path_picker(frame, query, *cursor);
            }
            None => {}
        }
    }

    /// The selection a pane highlights: on a layout, a schematic port's net;
    /// in Compare, the one item it stands for in the pane's design.
    pub(super) fn pane_highlight(&self, right: bool) -> Option<DesignRef> {
        let sel = self.pane_selection(self.is_gate_pane(right))?;
        if self.pane_view(right) == ViewMode::Layout
            && matches!(sel, DesignRef::Port(..))
            && let Some(xprobe) = self.layout.xprobe.as_ref()
            && let Some(&phys) = xprobe.phys_matches(sel).first()
        {
            return Some(xprobe.resolve(phys));
        }
        Some(sel)
    }

    /// Lays a frame out. Below 110 columns the side columns narrow; below 80
    /// they fold away, each back while one of its panels has focus.
    pub(super) fn regions(&self, area: Rect) -> Regions {
        let [top, body, bottom] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(self.footer_height(area.width)),
        ])
        .areas(area);
        let (mut side_w, mut info_w) = match area.width {
            110.. => (28, 36),
            80.. => (22, 28),
            _ => (0, 0),
        };
        if side_w == 0 {
            if matches!(self.focus, Focus::Hierarchy | Focus::Layers) {
                side_w = 28;
            }
            if self.focus == Focus::Inspector {
                info_w = 36;
            }
        }
        let [side, main, info] = Layout::horizontal([
            Constraint::Length(side_w),
            Constraint::Min(10),
            Constraint::Length(info_w),
        ])
        .areas(body);
        // The waveform panel takes 30% of the canvases' height, 6 to 12 rows,
        // while it leaves them at least 4. The cross-section takes 40%, 12 to
        // 16 rows from 28 up, at least 6 below, also leaving the canvases 4.
        let mut dock_h = match self.active_dock() {
            Some(BottomDock::Waveform) if main.height >= 10 => {
                (u32::from(main.height) * 30 / 100).clamp(6, 12) as u16
            }
            Some(BottomDock::CrossSection) => {
                let share = main.height * 2 / 5;
                let h = if main.height >= 28 {
                    share.clamp(12, 16)
                } else {
                    share.max(6)
                };
                Some(h.min(main.height.saturating_sub(4)))
                    .filter(|&h| h >= 6)
                    .unwrap_or(0)
            }
            _ => 0,
        };
        // The sandbox strip takes 3 rows, or 1 when short of room; that one
        // row comes before the dock, and the canvases still keep 4.
        let mut bar_h = 0;
        if self.sandbox.is_some() {
            let spare = main.height.saturating_sub(4);
            if dock_h >= spare {
                dock_h = Some(spare.saturating_sub(1))
                    .filter(|&h| h >= 6)
                    .unwrap_or(0);
            }
            bar_h = match spare - dock_h {
                0 => 0,
                1 | 2 => 1,
                _ => 3,
            };
        }
        let [main, sandbox_bar, dock] = Layout::vertical([
            Constraint::Min(0),
            Constraint::Length(bar_h),
            Constraint::Length(dock_h),
        ])
        .areas(main);
        let [left, right] = if self.view_mode == ViewMode::Split {
            Layout::horizontal([Constraint::Fill(1); 2]).areas(main)
        } else {
            [main, Rect::default()]
        };
        Regions {
            top,
            side,
            left,
            right,
            info,
            bottom,
            dock,
            sandbox_bar,
        }
    }

    /// The panel docked in the last frame's area, when it has room.
    fn dock_shown(&self) -> Option<BottomDock> {
        self.active_dock()
            .filter(|_| !self.regions(self.area).dock.is_empty())
    }

    /// Whether the waveform panel shows in the last frame's area.
    pub(super) fn waveform_shown(&self) -> bool {
        self.dock_shown() == Some(BottomDock::Waveform)
    }

    /// Whether the sandbox strip shows in the last frame's area.
    pub(super) fn sandbox_shown(&self) -> bool {
        self.sandbox.is_some() && !self.regions(self.area).sandbox_bar.is_empty()
    }

    /// Whether the cross-section dock shows in the last frame's area.
    pub(super) fn xsec_shown(&self) -> bool {
        self.dock_shown() == Some(BottomDock::CrossSection)
    }

    /// Sets the canvases for the last frame's area in the current view.
    pub(super) fn layout_canvases(&mut self) {
        let r = self.regions(self.area);
        let inner = |rect: Rect| Block::bordered().inner(rect);
        self.set_canvases(inner(r.left), inner(r.right));
        // A hidden panel takes no clicks, and gives its focus back.
        if r.sandbox_bar.is_empty() && self.focus == Focus::Sandbox {
            self.set_focus(Focus::Canvas);
        }
        let dock = self.active_dock().filter(|_| !r.dock.is_empty());
        if dock != Some(BottomDock::Waveform) {
            if let Some(vcd) = &mut self.vcd {
                (vcd.area, vcd.track_area) = (Rect::default(), Rect::default());
            }
            if self.focus == Focus::Waveform {
                self.set_focus(Focus::Canvas);
            }
        }
        if dock != Some(BottomDock::CrossSection) {
            if let Some(cs) = &mut self.cross_section {
                (cs.area, cs.plot_area) = (Rect::default(), Rect::default());
            }
            if self.focus == Focus::CrossSection {
                self.set_focus(Focus::Canvas);
            }
        }
    }

    /// P&R HUD, minimap and Inspector; the HUD and minimap make room while
    /// the Inspector has focus.
    fn render_info(&mut self, frame: &mut Frame, mut info: Rect) -> bool {
        let reading = self.focus == Focus::Inspector;
        let card = self.lab_card_rows(info.width.saturating_sub(2));
        // In the lab the HUD shrinks to its stats and a sparkline row so the
        // whole lesson card stays below it, and gives way below that.
        let hud_h = if self.lab_guide.is_some() {
            let avail = info.height.saturating_sub(card + 2);
            if avail >= 9 { HUD_HEIGHT.min(avail) } else { 0 }
        } else {
            HUD_HEIGHT
        };
        let mut hud_shown = false;
        if !reading
            && hud_h > 0
            && let Some(s) = self.pnr.as_ref().filter(|_| self.pnr_shown())
        {
            let [hud, rest] =
                Layout::vertical([Constraint::Length(hud_h), Constraint::Min(0)]).areas(info);
            render_hud(frame, hud, s);
            info = rest;
            hud_shown = true;
        }
        // In the lab the minimap only shows below the whole lesson card.
        let room = MINIMAP_MIN_COLUMN.max(MINIMAP_HEIGHT + card + 2);
        if !reading && self.minimap && info.height >= room {
            let [rest, map] =
                Layout::vertical([Constraint::Min(0), Constraint::Length(MINIMAP_HEIGHT)])
                    .areas(info);
            info = rest;
            let block = Block::bordered()
                .title(" Minimap ")
                .border_style(Style::new().fg(MUTED));
            let inner = block.inner(map);
            frame.render_widget(block, map);
            // The active pane's overview; a layout shows the whole chip,
            // built the first time it shows.
            let right = self.right_active();
            let camera = self.render_camera(right);
            let layout = self.pane_view(right) == ViewMode::Layout;
            if layout
                && self.layout.overview.is_none()
                && let Some(phys) = &self.layout.phys
            {
                self.layout.overview = Some(phys.overview_scene());
            }
            // Field borrows, so the minimap cache can be borrowed beside them.
            let pane = if right { &self.right } else { &self.left };
            let (scene, generation) = match &self.layout.overview {
                Some(overview) if layout => (overview, self.layout.overview_gen),
                _ => (&pane.scene, pane.scene_gen),
            };
            self.minimap_cache.render(
                generation,
                scene,
                &camera,
                pane.canvas,
                inner,
                frame.buffer_mut(),
            );
        }
        self.render_inspector(frame, info);
        hud_shown
    }

    pub(super) fn pane_block<'a>(&self, focus: Focus, title: impl Into<Line<'a>>) -> Block<'a> {
        let color = if self.focus == focus { ACCENT } else { MUTED };
        Block::bordered()
            .title(title)
            .border_style(Style::new().fg(color))
    }

    /// Border of the main pane, or Split's right pane, with the ruler readout.
    fn canvas_block(&self, right: bool) -> Block<'static> {
        let focus = if right {
            Focus::RightCanvas
        } else {
            Focus::Canvas
        };
        let mut title = self.pane(right).scene.title.to_string();
        // A focus names what it isolates after the module: `alu [Path 1/3]`.
        if let Some(meta) = self.focus_meta(right).filter(|m| !m.label.is_empty()) {
            title = format!("{title} [{}]", meta.label);
        }
        let title = match &self.compare {
            Some(_) if self.is_gate_pane(right) => format!(" {title} [Gate] "),
            Some(_) => format!(" {title} [RTL] "),
            None => format!(" {title} "),
        };
        let block = self.pane_block(focus, title);
        match self.ruler.filter(|r| r.right == right) {
            Some(ruler) => {
                let unit = if self.pane_view(right) == ViewMode::Layout {
                    "μm"
                } else {
                    "units"
                };
                block.title_bottom(Line::from(ruler.label(unit)).fg(Color::Yellow))
            }
            None => block,
        }
    }

    /// The mode, badges and name; `hud`: the P&R HUD, which says
    /// `[MODEL]` itself, shows. Up to the cone, it fits `width` columns.
    fn top_line(&self, hud: bool, width: u16) -> Line<'static> {
        let solo_gate = (self.compare.as_ref()).filter(|_| self.is_gate_pane(false));
        let name = match (&self.layout.phys, &self.flow, solo_gate) {
            (Some(phys), _, _) if self.view_mode == ViewMode::Layout => phys.title.to_string(),
            (None, Some(flow), _) if self.design.is_none() => flow.tool.exe().to_string(),
            (_, _, Some(cmp)) => cmp.design.module(cmp.top).name.to_string(),
            _ => self.breadcrumb(),
        };
        let right = self.right_active();
        let camera = self.render_camera(right);
        let mut spans = vec![
            Span::styled(" sililand", Style::new().fg(ACCENT).bold()),
            Span::raw(match (self.view_mode, &self.compare) {
                (ViewMode::Split, Some(_)) => " ─ [Compare] ",
                (ViewMode::Schematic, _) if solo_gate.is_some() => " ─ [Gate] ",
                (ViewMode::Schematic, _) => " ─ [Schematic] ",
                (ViewMode::Pnr, _) => " ─ [P&R] ",
                (ViewMode::Layout, _) => " ─ [Layout] ",
                (ViewMode::Split, None) => " ─ [Split] ",
            }),
            Span::styled(name, Style::new().bold()),
        ];
        if let Some(sta) = &self.sta
            && let Some(path) = sta.active_timing_path()
        {
            let (label, color) = sta.verdict(path);
            // Before the name, which can be a long breadcrumb.
            spans.insert(
                2,
                Span::styled(
                    format!(
                        "[STA: {}/{} slack {:.3} ns {label}] ",
                        sta.active_path + 1,
                        sta.path_count(),
                        path.slack_ns,
                    ),
                    Style::new().fg(color).bold(),
                ),
            );
            // Confirmed errors only; a clean path keeps the badge alone.
            let n = sta.parity.as_ref().map_or(0, |p| p.errors.len());
            if n > 0 {
                let badge = Span::styled(format!("[PT !{n}] "), Style::new().fg(Color::Red).bold());
                spans.insert(3, badge);
            }
        }
        if self.spef.is_some() {
            let (badge, color) = if self.show_rc_heatmap {
                ("[RC: ON] ", ACCENT)
            } else {
                ("[RC: OFF] ", MUTED)
            };
            // Before the name too, after any STA badge.
            let at = spans.len() - 1;
            spans.insert(at, Span::styled(badge, Style::new().fg(color).bold()));
        }
        if let Some(vcd) = &self.vcd {
            // Right after the mode tag, so 80 columns show it beside STA and RC.
            let kind = if self.sandbox.is_some() { "SIM" } else { "VCD" };
            let badge = format!("[{kind}: {}] ", vcd.data.format_time(vcd.cursor_time()));
            spans.insert(2, Span::styled(badge, Style::new().fg(Color::Cyan).bold()));
        }
        if let Some(g) = self.lab_guide {
            let badge = format!("[Lab {}/{} DEMO] ", g.id, crate::lab::LAB_LESSONS.len());
            spans.insert(
                2,
                Span::styled(badge, Style::new().fg(Color::Yellow).bold()),
            );
        }
        // A synthetic placer's figures, when its HUD does not say so.
        if self.pnr_shown() && !hud {
            spans.insert(
                2,
                Span::styled("[MODEL] ", Style::new().fg(Color::Yellow).bold()),
            );
        }
        // First after the mode tag: the analysis files failed and still read.
        if let Some(sc) = &self.sidecars {
            if sc.pending() {
                let badge = format!("[Loading {}/{}] ", sc.done, sc.total);
                spans.insert(2, Span::styled(badge, Style::new().fg(ACCENT).bold()));
            }
            if !sc.failures.is_empty() {
                let badge = format!("[{} failed] ", sc.failures.len());
                spans.insert(2, Span::styled(badge, Style::new().fg(Color::Red).bold()));
            }
        }
        let name_at = spans.len() - 1;
        let spice_cut = self.spice.as_ref().is_some_and(|s| s.show_cut);
        if let Some(badge) = focus_badge(self.schematic_focus, spice_cut) {
            let style = Style::new().fg(Color::Cyan).bold();
            spans.push(Span::styled(format!(" ─ [{badge}]"), style));
        }
        if let Some(flow) = &self.flow {
            let (state, color) = match (flow.running, &flow.error) {
                (true, _) => ("Running", Color::Yellow),
                (false, None) => ("Done", Color::Green),
                (false, Some(_)) => ("Failed", Color::Red),
            };
            let stage = match flow.stages.get(flow.cursor) {
                Some(entry) if self.layout.phys.is_some() => format!(
                    " | {} {}/{}",
                    entry.stage.label(),
                    flow.cursor + 1,
                    flow.stages.len()
                ),
                _ => String::new(),
            };
            spans.push(Span::styled(
                format!(" ─ [Flow: {state}{stage}]"),
                Style::new().fg(color).bold(),
            ));
        }
        if let Some(pins) = pins_label(self.visible_pin_hints()) {
            spans.push(Span::raw(format!(" ─ [Pins: {pins}]")));
        }
        if self.show_pg {
            spans.push(Span::raw(" ─ [PG]"));
        }
        let cone = self.cone_dir(self.is_gate_pane(right));
        let mut detail = None;
        if let Some(badge) = cone.badge() {
            let color = match cone {
                ConeDir::Fanin => Color::Cyan,
                ConeDir::Fanout => Color::Yellow,
                _ => Color::Magenta,
            };
            spans.push(Span::styled(
                format!(" ─ {badge}"),
                Style::new().fg(color).bold(),
            ));
            if self.cone_options != ConeOptions::default() {
                detail = Some(spans.len());
                let scope = cone_scope(self.cone_options);
                spans.push(Span::styled(format!(" {scope}"), Style::new().fg(color)));
            }
        }
        fit_top(&mut spans, name_at, detail, width.into());
        spans.push(Span::raw(format!(" ─ Zoom: {:.0}%", camera.zoom * 100.0)));
        if self.layout_shown() {
            spans.push(Span::raw(match self.layout.max_depth {
                Some(depth) => format!(" ─ Depth: {depth}"),
                None => " ─ Depth: All".to_string(),
            }));
            if let Some(drc) = &self.layout.drc {
                let (badge, color) = match (drc.violations.len(), self.layout.drc_visible) {
                    (0, _) => (" ─ DRC: 0 clean".to_string(), Color::Green),
                    (n, false) => (format!(" ─ DRC: {n} (off)"), MUTED),
                    (n, true) => {
                        let at = self.layout.drc_cursor.map_or(1, |i| i + 1);
                        (format!(" ─ DRC: {at}/{n}"), Color::Red)
                    }
                };
                spans.push(Span::styled(badge, Style::new().fg(color).bold()));
            }
            // After DRC, which a long name must not push off screen.
            let layout_right = self.view_mode == ViewMode::Split;
            let pane = self.pane(layout_right);
            if self.layout.die_view == DieViewMode::Cad {
                spans.push(Span::styled(" ─ [CAD]", Style::new().fg(MUTED)));
            } else if let Some(die) = &pane.scene.die_map
                && self.pane_optical_active(layout_right)
                && die_blend(die.bounds, &self.render_camera(layout_right), pane.canvas) > 0.05
            {
                spans.push(Span::styled(" ─ [Die]", Style::new().fg(ACCENT)));
            }
        }
        match self.label_mode {
            LabelMode::Auto => {}
            LabelMode::All => spans.push(Span::styled(
                " ─ Labels: All",
                Style::new().fg(Color::Yellow).bold(),
            )),
            LabelMode::Off => spans.push(Span::styled(" ─ Labels: Off", Style::new().fg(MUTED))),
        }
        spans.push(Span::raw(format!(
            " ─ Surface: {}",
            self.left.surface.kind().label()
        )));
        let n = self.design.as_ref().map_or(0, |d| d.diagnostics.len());
        if n > 0 {
            spans.push(Span::styled(
                format!(" ─ ⚠ {n} diagnostics"),
                Style::new().fg(Color::Yellow),
            ));
        }
        Line::from(spans)
    }

    fn render_sidebar(&self, frame: &mut Frame, area: Rect) {
        let layer_list = self.layer_list();
        let mut layers_height = u16::try_from(layer_list.len())
            .unwrap_or(u16::MAX)
            .saturating_add(2);
        // Below a hierarchy the layers take at most half the column.
        if self.design.is_some() {
            layers_height = layers_height.min(area.height / 2);
        }
        let [tree_area, layer_area] =
            Layout::vertical([Constraint::Min(3), Constraint::Length(layers_height)]).areas(area);

        match (&self.design, &self.layout.phys) {
            (None, Some(phys)) => frame.render_widget(
                Paragraph::new(vec![heading("Top", &phys.title), die_field(phys)])
                    .block(self.pane_block(Focus::Hierarchy, " Chip ")),
                tree_area,
            ),
            (None, None) => frame.render_widget(
                Paragraph::new(Line::from("Waiting for the first stage").fg(MUTED))
                    .block(self.pane_block(Focus::Hierarchy, " Chip ")),
                tree_area,
            ),
            _ => self.render_tree(frame, tree_area),
        }

        let layers: Vec<ListItem> = layer_list
            .iter()
            .enumerate()
            .map(|(i, layer)| {
                let (mark, color) = if layer.visible {
                    ("■", Color::Rgb(layer.color.r, layer.color.g, layer.color.b))
                } else {
                    ("□", MUTED)
                };
                // Keys 1-9 reach the first nine layers.
                let key = if i < 9 {
                    format!("[{}]", i + 1)
                } else {
                    "   ".to_string()
                };
                let alpha = match layer.opacity {
                    255 => String::new(),
                    a => format!(" {}%", u32::from(a) * 100 / 255),
                };
                ListItem::new(Line::from(vec![
                    Span::raw(key),
                    Span::styled(mark, Style::new().fg(color)),
                    Span::raw(format!(" {}{alpha}", layer.name)),
                ]))
            })
            .collect();
        let mut state = ListState::default()
            .with_selected((self.focus == Focus::Layers).then_some(self.layout.layer_cursor));
        frame.render_stateful_widget(
            List::new(layers)
                .block(self.pane_block(Focus::Layers, " Layers "))
                .highlight_style(Style::new().reversed()),
            layer_area,
            &mut state,
        );
    }

    /// Layers of the active pane: the physical layers when it shows the layout.
    fn layer_list(&self) -> &[Layer] {
        let right = self.right_active();
        match (&self.layout.phys, self.pane_view(right)) {
            (Some(phys), ViewMode::Layout) => &phys.layers,
            (None, ViewMode::Layout) => &[],
            _ => &self.pane(right).scene.layers,
        }
    }

    /// The rows of the tree on screen, scrolled so the cursor's row is the
    /// last when it is below the first screenful.
    fn render_tree(&self, frame: &mut Frame, tree_area: Rect) {
        let block = self.pane_block(Focus::Hierarchy, " Hierarchy ");
        let height = usize::from(block.inner(tree_area).height);
        let cursor = self.tree_cursor.min(self.tree_row_count() - 1);
        let offset = (cursor + 1).saturating_sub(height);
        let rows: Vec<ListItem> = (self.tree_rows_slice(offset, height).iter())
            .map(|r| ListItem::new(self.tree_label(&r.path)))
            .collect();
        let style = if self.focus == Focus::Hierarchy {
            Style::new().reversed()
        } else {
            Style::new()
        };
        let mut state = ListState::default().with_selected(Some(cursor - offset));
        frame.render_stateful_widget(
            List::new(rows).block(block).highlight_style(style),
            tree_area,
            &mut state,
        );
    }

    fn tree_label(&self, path: &[InstanceId]) -> String {
        let module = self.rtl().module(self.module_at(path));
        let name = self
            .instance_at(path)
            .map_or_else(|| module.name.to_string(), |i| i.name.to_string());
        let marker = if module.instances.is_empty() {
            "•"
        } else if self.path.0.starts_with(path) {
            "▾"
        } else {
            "▸"
        };
        let current = if path == self.path.0.as_slice() {
            " ◀"
        } else {
            ""
        };
        format!("{}{marker} {name}{current}", "  ".repeat(path.len()))
    }

    /// Rows of the footer: one, or two in the lab when its key hints are
    /// wider than `width`. Transient status messages never change it.
    pub(super) fn footer_height(&self, width: u16) -> u16 {
        if self.lab_guide.is_none() {
            return 1;
        }
        let (prefix, head, view, _) = self.footer_parts();
        let hints: usize = prefix.iter().chain(&view).map(Span::width).sum();
        if hints + head.len() > usize::from(width) {
            2
        } else {
            1
        }
    }

    /// The status message, then the key hints and legend; two rows put the
    /// analysis hints alone on the first.
    fn footer_lines(&self, width: u16) -> Vec<Line<'static>> {
        let (prefix, head, view, tail) = self.footer_parts();
        let mut badge = Vec::new();
        if !self.status.is_empty() {
            badge.push(Span::styled(
                format!(" {} ", self.status),
                Style::new().fg(Color::Black).bg(Color::Yellow),
            ));
            badge.push(Span::raw(" "));
        }
        let (head, tail) = (
            Span::styled(head, Style::new().fg(MUTED)),
            Span::styled(tail, Style::new().fg(MUTED)),
        );
        if self.footer_height(width) == 2 {
            vec![
                Line::from(prefix),
                Line::from([badge, view, vec![head, tail]].concat()),
            ]
        } else {
            vec![Line::from(
                [badge, prefix, vec![head], view, vec![tail]].concat(),
            )]
        }
    }

    /// The analysis key hints of what is loaded and shown, the legend's
    /// head, the hints of the panes on screen, and the legend's tail.
    fn footer_parts(
        &self,
    ) -> (
        Vec<Span<'static>>,
        &'static str,
        Vec<Span<'static>>,
        &'static str,
    ) {
        let accent = |hint: &'static str| Span::styled(hint, Style::new().fg(ACCENT));
        let analysis = self.view_mode != ViewMode::Pnr;
        let mut prefix = Vec::new();
        if self.lab_guide.is_some() {
            prefix.push(Span::styled(
                "M:Lab  ",
                Style::new().fg(Color::Yellow).bold(),
            ));
        }
        // Analysis keys go first, where narrow terminals still show them.
        if self.spef.is_some() && analysis {
            prefix.push(accent("w:RC  "));
        }
        if let Some(sta) = self.sta.as_ref().filter(|_| analysis) {
            let hints = [
                (sta.has_timing(), "t:Timing  "),
                (sta.path_count() > 0, "{}:Path  "),
                (sta.has_clocks(), "x:Clk  "),
            ];
            prefix.extend(hints.iter().filter(|(on, _)| *on).map(|(_, h)| accent(h)));
        }
        if let Some(drc) = &self.layout.drc
            && self.layout_shown()
        {
            prefix.push(accent("V:DRC  "));
            if !drc.violations.is_empty() {
                prefix.push(accent("():Jump  "));
            }
        }
        if self.vcd.is_some() && analysis {
            prefix.push(accent("W:Wave  ,;:Step  "));
        }
        if self.has_visible_pg_library() {
            prefix.push(accent("P:PG  "));
        }
        let (head, tail) = match self.view_mode {
            ViewMode::Pnr => ("", PNR_LEGEND),
            ViewMode::Split if self.compare.is_some() => (PANE_HEAD, COMPARE_TAIL),
            _ if self.compare.is_some() => (NAV_HEAD, COMPARE_TAIL),
            ViewMode::Schematic => (NAV_HEAD, LEGEND_TAIL),
            ViewMode::Layout | ViewMode::Split if self.flow.is_some() => (FLOW_HEAD, LAYOUT_TAIL),
            ViewMode::Layout | ViewMode::Split => (PANE_HEAD, LAYOUT_TAIL),
        };
        // After the head, so the existing legends still start with it.
        let mut view = Vec::new();
        if self.any_schematic_shown() {
            view.push(accent("B/F:Cone  "));
        }
        if self.layout_shown() && self.layout_has_die_map() {
            view.push(accent("D:Die  "));
        }
        (prefix, head, view, tail)
    }
}

/// Stage, playback, HPWL and routing figures of the shown frame above a
/// sparkline of the HPWL up to it.
fn render_hud(frame: &mut Frame, area: Rect, s: &PnrSession) {
    let f = s.frame();
    let shown = &s.frames[..=s.cursor];
    let best = shown
        .iter()
        .map(|f| f.placement.hpwl)
        .fold(f64::INFINITY, f64::min);
    let state = if s.playing { "▶" } else { "‖" };
    let mut lines = vec![
        field("Stage", f.stage.label().to_string()),
        field(
            "Frame",
            format!(
                "{}/{} {state} {}ms",
                s.cursor + 1,
                s.frames.len(),
                SPEEDS_MS[s.speed]
            ),
        ),
        field(
            "HPWL",
            format!("{:.0} grid (best {best:.0})", f.placement.hpwl),
        ),
    ];
    match &f.routing {
        Some(r) => {
            let pct = (100 * r.routed_nets)
                .checked_div(r.total_nets)
                .unwrap_or(100);
            lines.push(field(
                "Routed",
                format!("{}/{} ({pct}%)", r.routed_nets, r.total_nets),
            ));
            lines.push(field("WL", format!("{} grid", r.wirelength)));
            lines.push(field("Vias", r.vias.len().to_string()));
        }
        None => {
            lines.push(field("Routed", format!("-/{}", s.netlist.nets.len())));
            lines.push(field("WL", "-".to_string()));
            lines.push(field("Vias", "-".to_string()));
        }
    }
    lines.push(field("Seed", s.seed.to_string()));

    let block = Block::bordered()
        .title(" P&R HUD [MODEL] ")
        .border_style(Style::new().fg(MUTED));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let [text, spark] =
        Layout::vertical([Constraint::Length(lines.len() as u16), Constraint::Min(0)]).areas(inner);
    frame.render_widget(Paragraph::new(lines), text);

    // One column per frame, sampled down to the width; the lowest HPWL so far
    // is a one-step bar so the trend fills the height.
    let hpwl: Vec<f64> = shown.iter().map(|f| f.placement.hpwl).collect();
    let cols = hpwl.len().min(usize::from(spark.width).max(1));
    let data: Vec<u64> = (0..cols)
        .map(|i| (hpwl[i * hpwl.len() / cols] - best) as u64 + 1)
        .collect();
    frame.render_widget(
        Sparkline::default()
            .data(&data)
            .style(Style::new().fg(ACCENT)),
        spark,
    );
}

/// The layout pane before the first stage: what the run waits for, the
/// error if it ended, and as much of its log as fits.
fn waiting_lines(flow: &FlowSession, height: u16) -> Vec<Line<'static>> {
    let exe = flow.tool.exe();
    let title = if flow.running {
        format!(" Waiting for the first stage from {exe}")
    } else {
        format!(" {exe} ended before its first stage")
    };
    let mut out = vec![
        Line::from(title).fg(ACCENT).bold(),
        Line::from(format!(" Run: {}", flow.run_dir.display())).fg(MUTED),
    ];
    if let Some(err) = &flow.error {
        out.push(Line::from(format!(" {err}")).fg(Color::Red));
    }
    out.push(Line::default());
    let room = usize::from(height).saturating_sub(out.len());
    out.extend(log_tail(flow, room));
    out
}

pub(super) fn um_size(b: Aabb) -> String {
    format!("{:.3} × {:.3} μm", b.width(), b.height())
}

/// The die's size, or the extent of the shapes of a layout without one.
pub(super) fn die_field(phys: &PhysicalLayout) -> Line<'static> {
    let (bounds, die) = die_area_bounds_with_kind(phys);
    field(if die { "Die" } else { "Bounds" }, um_size(bounds))
}

pub(super) fn heading(kind: &str, name: &str) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{kind} "), Style::new().fg(MUTED)),
        Span::styled(name.to_string(), Style::new().fg(ACCENT).bold()),
    ])
}

/// `name` padded to 10 columns, and kept apart from `value` when longer.
pub(super) fn field(name: &str, value: String) -> Line<'static> {
    let mut label = format!("{name:<10}");
    if !label.ends_with(' ') {
        label.push(' ');
    }
    Line::from(vec![
        Span::styled(label, Style::new().fg(MUTED)),
        Span::raw(value),
    ])
}

/// Columns a name shortened for the top line keeps at least.
const NAME_MIN: usize = 16;

/// Shortens the name at `name_at` from its front, then drops the cone's
/// options at `detail`, until `spans` fit `width` columns.
fn fit_top(spans: &mut Vec<Span<'static>>, name_at: usize, detail: Option<usize>, width: usize) {
    let used = |spans: &[Span]| spans.iter().map(Span::width).sum::<usize>();
    let over = used(spans).saturating_sub(width);
    if over == 0 {
        return;
    }
    let name = &spans[name_at].content;
    let keep = name.width().saturating_sub(over).max(NAME_MIN);
    spans[name_at].content = tail_fit(name, keep).into();
    if let Some(at) = detail
        && used(spans) > width
    {
        spans.remove(at);
    }
}

/// The top bar's word for a schematic focus; in `Full`, the SPICE cut's while drawn.
fn focus_badge(focus: SchematicFocus, spice_cut: bool) -> Option<&'static str> {
    Some(match focus {
        SchematicFocus::Full => return spice_cut.then_some("SPICE"),
        SchematicFocus::Path { side_loads: false } => "Path",
        SchematicFocus::Path { side_loads: true } => "Path+Loads",
        SchematicFocus::Cone { .. } => "Cone View",
        SchematicFocus::SpiceDeck {
            show_context: false,
        } => "SPICE",
        SchematicFocus::SpiceDeck { show_context: true } => "SPICE+Ctx",
        SchematicFocus::Cluster { .. } => "Clusters",
        SchematicFocus::ClusterSubset { .. } => "Cluster",
    })
}

/// `name` cut from its front to `width` columns, `…` in place of the rest.
fn tail_fit(name: &str, width: usize) -> String {
    if name.width() <= width {
        return name.to_string();
    }
    let mut room = width.saturating_sub(1);
    let fits = |c: &char| {
        let w = c.width().unwrap_or(0);
        let fits = w <= room;
        if fits {
            room -= w;
        }
        fits
    };
    let tail: String = name.chars().rev().take_while(fits).collect();
    format!("…{}", tail.chars().rev().collect::<String>())
}

/// `LEF`, `est` or `LEF+est`: where a design's pins come from beyond its
/// own ports and Liberty, from LEF and from inference.
pub(super) fn pins_label((lef, est): (bool, bool)) -> Option<&'static str> {
    match (lef, est) {
        (true, true) => Some("LEF+est"),
        (true, false) => Some("LEF"),
        (false, true) => Some("est"),
        (false, false) => None,
    }
}

/// What options `o` leave out of a cone and how deep it reaches, in
/// short; `default` for none of it.
pub(super) fn cone_scope(o: ConeOptions) -> String {
    let flags = [
        (o.exclude_scan, "-scan"),
        (o.exclude_clock, "-clock"),
        (o.exclude_reset, "-reset"),
        (!o.stop_at_flop, "thru-FF"),
    ];
    let mut parts: Vec<String> = (flags.into_iter())
        .filter(|(on, _)| *on)
        .map(|(_, tag)| tag.to_string())
        .collect();
    parts.extend(o.max_depth.map(|d| format!("d≤{d}")));
    if parts.is_empty() {
        "default".to_string()
    } else {
        parts.join(" ")
    }
}
