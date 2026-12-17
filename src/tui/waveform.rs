//! The docked VCD waveform panel (`W`): one VCD shared by both schematics
//! of a Compare Split, a link from it to each design, one cursor, zoom and
//! playback, and how they are drawn.

use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};

use super::app::{App, Focus};
use super::cross_section::BottomDock;
use super::view::{ACCENT, MUTED};

use foldhash::HashMap;
use smol_str::SmolStr;

use crate::ir::{HierarchyPath, ModuleId};
use crate::lab::MissionGoal;
use crate::scene::{LayerId, Rgba, Scene};
use crate::vcd::overlay::apply_vcd_with_link_clean;
use crate::vcd::{BitState, ScopeId, SignalSeriesId, VcdData, VcdDesignLink, logic_color};

/// Time between the steps of VCD playback (`Space` in the waveform panel).
pub const VCD_PLAY_MS: u64 = 250;
/// The signal column: this many cells, within half the panel.
const NAME_COLUMNS: (u16, u16) = (18, 22);
/// Background of the cursor's column on every row.
const CURSOR_BG: Color = Color::Rgb(55, 65, 81);

/// A loaded VCD: its data, where it matches each design, and the panel.
#[derive(Debug)]
pub struct VcdState {
    pub data: VcdData,
    /// The RTL module shown (`App::top` and `App::path`).
    pub rtl_link: VcdDesignLink,
    /// The top of the `--compare` netlist; empty without one.
    pub gate_link: VcdDesignLink,
    /// Whether the panel lists the Gate netlist's signals.
    pub active_is_gate: bool,
    /// Index into `data.timestamps` of the cursor both schematics show.
    pub cursor_idx: usize,
    /// Selected row of the panel and the first row shown.
    pub signal_cursor: usize,
    pub signal_scroll: usize,
    /// Raw VCD ticks across the tracks.
    pub view_start: u64,
    pub view_end: u64,
    /// Whether the panel shows (`W`), when there is room for it.
    pub visible: bool,
    /// Whether the schematics, and their SVG, show the values (the Waveform layer).
    pub overlay_visible: bool,
    pub playing: bool,
    /// The panel and its tracks as last drawn; empty while it does not show.
    pub area: Rect,
    pub track_area: Rect,
    /// The VCD scope each design's top was matched under, RTL then Gate,
    /// so moving through the hierarchy ranks the scopes once.
    pub(super) root_scopes: [Option<(ModuleId, Vec<SmolStr>)>; 2],
    /// The signals by name and innermost scope, in dump order.
    pub(super) scope_index: Option<HashMap<(SmolStr, SmolStr), Vec<usize>>>,
    /// Bumped whenever either link changes: what VCD activity counts.
    pub(super) link_gen: u64,
}

impl VcdState {
    pub fn new(data: VcdData) -> Self {
        let (view_start, view_end) = (data.start_time(), data.end_time());
        Self {
            data,
            rtl_link: VcdDesignLink::default(),
            gate_link: VcdDesignLink::default(),
            active_is_gate: false,
            cursor_idx: 0,
            signal_cursor: 0,
            signal_scroll: 0,
            view_start,
            view_end,
            root_scopes: Default::default(),
            scope_index: None,
            link_gen: 0,
            visible: true,
            overlay_visible: true,
            playing: false,
            area: Rect::default(),
            track_area: Rect::default(),
        }
    }

    pub fn link(&self, gate: bool) -> &VcdDesignLink {
        if gate {
            &self.gate_link
        } else {
            &self.rtl_link
        }
    }

    /// The link of the design the panel lists.
    pub fn active_link(&self) -> &VcdDesignLink {
        self.link(self.active_is_gate)
    }

    pub fn cursor_time(&self) -> u64 {
        (self.data.timestamps().get(self.cursor_idx).copied())
            .unwrap_or_else(|| self.data.start_time())
    }

    /// Moves the cursor to timestamp `idx`, the last one past the end, and
    /// slides the window, at its zoom, to keep it in view; whether it moved.
    pub fn seek(&mut self, idx: usize) -> bool {
        let idx = idx.min(self.data.timestamps().len().saturating_sub(1));
        let moved = idx != self.cursor_idx;
        self.cursor_idx = idx;
        let (t, span) = (self.cursor_time(), self.view_end - self.view_start);
        if t < self.view_start {
            (self.view_start, self.view_end) = (t, t + span);
        } else if t > self.view_end {
            (self.view_start, self.view_end) = (t - span, t);
        }
        moved
    }

    /// Moves the cursor `delta` timestamps.
    pub fn step(&mut self, delta: isize) -> bool {
        self.seek(self.cursor_idx.saturating_add_signed(delta))
    }

    /// Scales the window by `factor` about the cursor, between one tick and
    /// the whole VCD.
    pub fn zoom(&mut self, factor: f64) {
        let (start, end) = (self.data.start_time(), self.data.end_time());
        if end == start {
            return;
        }
        let span = (self.view_end - self.view_start) as f64;
        let span = ((span * factor).round() as u64).clamp(1, end - start);
        let lo = (self.cursor_time().saturating_sub(span / 2)).clamp(start, end - span);
        (self.view_start, self.view_end) = (lo, lo + span);
    }

    /// Shows the whole VCD.
    pub fn fit(&mut self) {
        (self.view_start, self.view_end) = (self.data.start_time(), self.data.end_time());
    }

    /// `Space`: plays from the cursor, from the first timestamp at the last;
    /// a VCD with one timestamp or none stays paused. Whether the cursor moved.
    pub fn toggle_play(&mut self) -> bool {
        let last = self.data.timestamps().len().saturating_sub(1);
        if self.playing || last == 0 {
            self.playing = false;
            return false;
        }
        self.playing = true;
        self.cursor_idx == last && self.seek(0)
    }

    /// One playback step, ending playback on the last timestamp.
    fn advance(&mut self) -> bool {
        let moved = self.step(1);
        if self.cursor_idx + 1 >= self.data.timestamps().len() {
            self.playing = false;
        }
        moved
    }

    /// Keeps the selected row among the listed signals.
    pub(super) fn clamp_signals(&mut self) {
        let n = self.active_link().matched.len();
        self.signal_cursor = self.signal_cursor.min(n.saturating_sub(1));
        self.signal_scroll = self.signal_scroll.min(self.signal_cursor);
    }

    /// Draws the panel in `area`, keeping it and its tracks for the mouse.
    /// `side` names the design in a Compare; `sim`: the sandbox writes it.
    pub(super) fn render(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        focused: bool,
        side: Option<&str>,
        sim: bool,
    ) {
        let inner = Block::bordered().inner(area);
        let (lo, hi) = NAME_COLUMNS;
        let name_w = (inner.width / 4).clamp(lo, hi).min(inner.width / 2);
        let track = Rect {
            x: inner.x + name_w,
            width: inner.width - name_w,
            ..inner
        };
        (self.area, self.track_area) = (area, track);
        // Time and playback first, so a narrow panel still shows them.
        let per_col = (self.view_end - self.view_start) / u64::from(track.width.max(2) - 1);
        let title = format!(
            " {}Wave {} {}{} / {} [{}/div] ",
            if sim { "Sim " } else { "" },
            self.data.format_time(self.cursor_time()),
            if self.playing { "▶" } else { "‖" },
            side.map_or_else(String::new, |s| format!(" [{s}]")),
            self.data.format_time(self.data.end_time()),
            self.data.format_time(per_col),
        );
        let color = if focused { ACCENT } else { MUTED };
        frame.render_widget(
            Block::bordered()
                .title(title)
                .border_style(Style::new().fg(color)),
            area,
        );
        let n = self.active_link().matched.len();
        if n == 0 {
            let note = Paragraph::new(" No VCD signals matched this module").fg(MUTED);
            frame.render_widget(note, inner);
            return;
        }
        let rows = usize::from(inner.height);
        if self.signal_cursor < self.signal_scroll {
            self.signal_scroll = self.signal_cursor;
        } else if rows > 0 && self.signal_cursor >= self.signal_scroll + rows {
            self.signal_scroll = self.signal_cursor + 1 - rows;
        }
        let (data, link, now) = (&self.data, self.active_link(), self.cursor_time());
        let (start, end) = (self.view_start, self.view_end);
        let cursor_col = (start..=end)
            .contains(&now)
            .then(|| time_to_col(now, track.width, start, end));
        let buf = frame.buffer_mut();
        for (i, m) in link
            .matched
            .iter()
            .enumerate()
            .skip(self.signal_scroll)
            .take(rows)
        {
            let y = inner.y + (i - self.signal_scroll) as u16;
            let val = data.value_at(m.series, now);
            let text = val.format_compact();
            let room = usize::from(name_w).saturating_sub(text.chars().count() + 2);
            let name = ellipsize(&m.display_name, room);
            let pad =
                usize::from(name_w).saturating_sub(name.chars().count() + text.chars().count() + 1);
            let mut style = Style::new();
            if i == self.signal_cursor {
                style = style.reversed();
            }
            let label = Line::from(vec![
                Span::styled(format!("{name}{}", " ".repeat(pad)), style),
                Span::styled(
                    text.to_string(),
                    style.fg(rgb(logic_color(val.bit_state()))),
                ),
            ]);
            buf.set_line(inner.x, y, &label, name_w);
            let cells = if data.series_width(m.series) == Some(1) {
                bit_cells(data, m.series, track.width, start, end)
            } else {
                bus_cells(data, m.series, track.width, start, end)
            };
            for (x, (c, color)) in (track.x..).zip(cells) {
                if let Some(cell) = buf.cell_mut((x, y)) {
                    cell.set_char(c).set_fg(color);
                }
            }
        }
        if let Some(col) = cursor_col {
            let x = track.x + col;
            for y in inner.y..inner.bottom() {
                if let Some(cell) = buf.cell_mut((x, y)) {
                    cell.set_bg(CURSOR_BG);
                }
            }
            // On the bottom border, clear of the title.
            if let Some(cell) = buf.cell_mut((x, area.bottom() - 1)) {
                cell.set_char('▲').set_fg(Color::Yellow);
            }
        }
    }
}

/// The tick at track column `col` of `width`: `view_start` at the first,
/// `view_end` at the last.
pub fn col_to_time(col: u16, width: u16, view_start: u64, view_end: u64) -> u64 {
    if width <= 1 || view_end <= view_start {
        return view_start;
    }
    let span = u128::from(view_end - view_start);
    let col = u128::from(col.min(width - 1));
    view_start + (span * col / u128::from(width - 1)) as u64
}

/// The track column of `width` nearest to `time`, clamped to the track.
pub fn time_to_col(time: u64, width: u16, view_start: u64, view_end: u64) -> u16 {
    if width <= 1 || view_end <= view_start {
        return 0;
    }
    let span = u128::from(view_end - view_start);
    let t = u128::from(time.clamp(view_start, view_end) - view_start);
    let col = (2 * t * u128::from(width - 1) + span) / (2 * span);
    col.min(u128::from(width - 1)) as u16
}

/// The ticks column `col` covers: after the previous column's, up to its own.
fn col_span(col: u16, width: u16, start: u64, end: u64) -> (u64, u64) {
    let hi = col_to_time(col, width, start, end);
    let lo = match col {
        0 => hi,
        _ => col_to_time(col - 1, width, start, end),
    };
    (lo, hi)
}

/// A one-bit track: `▁` 0, `‾` 1, `▒` X, `─` Z, `╱` / `╲` edges, and
/// `╳` for a pulse or a change to or from X or Z inside one column.
fn bit_cells(
    data: &VcdData,
    id: SignalSeriesId,
    width: u16,
    start: u64,
    end: u64,
) -> Vec<(char, Color)> {
    (0..width)
        .map(|col| {
            let (lo, hi) = col_span(col, width, start, end);
            let now = data.value_at(id, hi).bit_state();
            let color = rgb(logic_color(now));
            if !data.has_transition_in(id, lo, hi) {
                let c = match now {
                    BitState::One => '‾',
                    BitState::Zero => '▁',
                    BitState::X | BitState::BusX => '▒',
                    BitState::Z | BitState::BusZ => '─',
                    BitState::BusKnown => '═',
                };
                return (c, color);
            }
            match (data.value_at(id, lo).bit_state(), now) {
                (BitState::Zero, BitState::One) => ('╱', color),
                (BitState::One, BitState::Zero) => ('╲', color),
                (before, now) if before == now => ('╳', Color::White),
                _ => ('╳', color),
            }
        })
        .collect()
}

/// A bus track: `═` runs of one value split by `╳` at each change, each
/// run labelled `╡ value ╞` where it fits.
fn bus_cells(
    data: &VcdData,
    id: SignalSeriesId,
    width: u16,
    start: u64,
    end: u64,
) -> Vec<(char, Color)> {
    let mut cells = Vec::with_capacity(usize::from(width));
    // Start column, length and value of each run between changes.
    let mut runs: Vec<(usize, usize, smol_str::SmolStr)> = Vec::new();
    for col in 0..width {
        let (lo, hi) = col_span(col, width, start, end);
        let val = data.value_at(id, hi);
        let color = rgb(logic_color(val.bit_state()));
        let col = usize::from(col);
        if data.has_transition_in(id, lo, hi) {
            cells.push(('╳', color));
            continue;
        }
        cells.push(('═', color));
        match runs.last_mut() {
            Some((s, len, _)) if *s + *len == col => *len += 1,
            _ => runs.push((col, 1, val.format_compact())),
        }
    }
    for (s, len, text) in runs {
        let n = text.chars().count();
        let label = if len >= n + 4 {
            format!("╡ {text} ╞")
        } else if len >= n + 2 {
            format!("╡{text}╞")
        } else {
            continue;
        };
        for (cell, c) in cells[s..].iter_mut().zip(label.chars()) {
            cell.0 = c;
        }
    }
    cells
}

fn rgb(c: Rgba) -> Color {
    Color::Rgb(c.r, c.g, c.b)
}

/// `s` in at most `max` characters, cut with `…`.
fn ellipsize(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    if max > 0 {
        out.push('…');
    }
    out
}

impl App {
    /// Attaches a VCD (`--vcd`): its values over the schematics on screen and
    /// in the waveform panel, a cross-section dock in front kept there. While
    /// the sandbox runs, it waits for the sandbox to stop.
    pub fn set_vcd(&mut self, data: VcdData) {
        if let Some(sb) = &mut self.sandbox {
            sb.stashed_vcd = Some(VcdState::new(data));
            return;
        }
        self.vcd = Some(VcdState::new(data));
        self.bump_vcd_gen();
        self.inspector_cache = None;
        self.relink_vcd();
        self.sync_vcd_side();
        self.redraw_slot(LayerId::WAVEFORM);
        // `A` on VCD activity: counted over the new dump before it is drawn.
        if self.vcd_activity_stale() {
            self.ensure_vcd_activity();
            self.refresh_slot(LayerId::ACTIVITY_POWER);
        }
        self.layout_canvases();
    }

    pub fn vcd(&self) -> Option<&VcdState> {
        self.vcd.as_ref()
    }

    pub fn vcd_playing(&self) -> bool {
        self.vcd.as_ref().is_some_and(|v| v.playing)
    }

    /// Matches the VCD to the RTL module shown and to the top of the Gate
    /// netlist, keeping the panel's row in range.
    pub(super) fn relink_vcd(&mut self) {
        let (Some(vcd), Some(design)) = (&mut self.vcd, &self.design) else {
            return;
        };
        // Compare's sandbox runs the Gate netlist: nothing of it is the RTL's.
        let rtl_link = if self.sandbox.as_ref().is_some_and(|sb| sb.gate) {
            VcdDesignLink::default()
        } else {
            link(
                &vcd.data,
                &mut vcd.root_scopes[0],
                design,
                self.top,
                &self.path,
            )
        };
        let gate_link = (self.compare.as_ref()).map_or_else(VcdDesignLink::default, |c| {
            let top = HierarchyPath::default();
            link(&vcd.data, &mut vcd.root_scopes[1], &c.design, c.top, &top)
        });
        if (&rtl_link, &gate_link) != (&vcd.rtl_link, &vcd.gate_link) {
            vcd.link_gen = vcd.link_gen.wrapping_add(1);
        }
        (vcd.rtl_link, vcd.gate_link) = (rtl_link, gate_link);
        if vcd.scope_index.is_none() {
            let mut index: HashMap<(SmolStr, SmolStr), Vec<usize>> = HashMap::default();
            for (i, s) in vcd.data.signals().iter().enumerate() {
                if s.scope() != ScopeId::ROOT {
                    let scope = vcd.data.scope_name(s.scope()).clone();
                    index.entry((s.name.clone(), scope)).or_default().push(i);
                }
            }
            vcd.scope_index = Some(index);
        }
        vcd.clamp_signals();
    }

    /// A pane's schematic with the VCD values at the cursor, through its
    /// design's link; without a VCD, none.
    pub(super) fn schematic_vcd(&self, scene: &mut Scene, right: bool) {
        if let Some(vcd) = &self.vcd {
            let link = vcd.link(self.is_gate_pane(right));
            let (time, visible) = (vcd.cursor_time(), vcd.overlay_visible);
            apply_vcd_with_link_clean(scene, link, &vcd.data, time, visible);
        }
    }

    /// Draws the VCD values of each schematic on screen again, in the slot
    /// of its Waveform layer, and nothing else: no other overlay, selection
    /// or layout query changes.
    /// VCD activity (`A`) counted over another window or older data is
    /// counted again, with every overlay redrawn and the layout queried.
    pub(super) fn apply_vcd_step(&mut self) {
        if self.vcd_activity_stale() {
            return self.refresh_overlays();
        }
        self.redraw_slot(LayerId::WAVEFORM);
    }

    /// `,` / `;`: the cursor `delta` timestamps on.
    pub(super) fn step_vcd(&mut self, delta: isize) {
        if self.vcd.as_mut().is_some_and(|v| v.step(delta)) {
            self.mark_mission(MissionGoal::StepVcd);
            self.apply_vcd_step();
        }
    }

    /// One step of VCD playback; whether anything on screen changed.
    pub fn tick_vcd(&mut self) -> bool {
        let Some(vcd) = self.vcd.as_mut().filter(|v| v.playing) else {
            return false;
        };
        if vcd.advance() {
            self.mark_mission(MissionGoal::StepVcd);
            self.apply_vcd_step();
        }
        true
    }

    /// `W`: shows or hides the waveform panel, focus leaving it with it.
    pub(super) fn toggle_waveform(&mut self) {
        // Behind the cross-section, it comes to the front instead.
        let behind = self.active_dock() == Some(BottomDock::CrossSection);
        let Some(vcd) = &mut self.vcd else { return };
        vcd.visible = behind || !vcd.visible;
        let shown = vcd.visible;
        if shown {
            self.dock_front = BottomDock::Waveform;
            self.mark_mission(MissionGoal::OpenWaveform);
        }
        self.status = format!("Waveform panel: {}", if shown { "shown" } else { "hidden" });
        if !shown && self.focus == Focus::Waveform {
            self.set_focus(Focus::Canvas);
        }
        self.layout_canvases();
    }

    /// The Waveform layer key: shows or hides the VCD values on the
    /// schematics, and in the SVG they save.
    pub(super) fn toggle_vcd_overlay(&mut self) {
        let Some(vcd) = &mut self.vcd else { return };
        vcd.overlay_visible = !vcd.overlay_visible;
        let on = vcd.overlay_visible;
        self.status = format!("Waveform overlay: {}", if on { "ON" } else { "OFF" });
        self.apply_vcd_step();
    }

    /// The panel lists the design of the schematic focused last.
    /// Compare's sandbox keeps it on the Gate netlist it runs.
    pub(super) fn sync_vcd_side(&mut self) {
        let gate = if self.sandbox.as_ref().is_some_and(|sb| sb.gate) {
            true
        } else {
            let right = match self.focus {
                Focus::Canvas => false,
                Focus::RightCanvas => true,
                _ => return,
            };
            if !self.schematic_shown(right) {
                return;
            }
            self.is_gate_pane(right)
        };
        if let Some(vcd) = &mut self.vcd
            && vcd.active_is_gate != gate
        {
            vcd.active_is_gate = gate;
            vcd.clamp_signals();
        }
    }

    /// The panel's row follows the selection, in the link of its design.
    pub(super) fn sync_waveform_selection(&mut self) {
        let gate = self.compare.as_ref().is_some_and(|c| c.selected_is_gate);
        let (Some(sel), Some(vcd)) = (self.selected, &mut self.vcd) else {
            return;
        };
        if let Some(i) = vcd.link(gate).index_of(sel) {
            vcd.active_is_gate = gate;
            vcd.signal_cursor = i;
        }
    }

    /// Selects the signal of the panel's row `row` in its design.
    fn select_signal(&mut self, row: usize) {
        let Some(vcd) = &mut self.vcd else { return };
        let Some(m) = vcd.active_link().matched.get(row) else {
            return;
        };
        let (target, gate) = (m.design_ref, vcd.active_is_gate);
        vcd.signal_cursor = row;
        self.select_ref(Some(target), gate);
    }

    /// Keys of the focused waveform panel; `false` for other keys.
    pub(super) fn waveform_key(&mut self, code: KeyCode) -> bool {
        let Some(vcd) = &mut self.vcd else {
            return false;
        };
        let row = vcd.signal_cursor;
        let window = (vcd.view_start, vcd.view_end);
        let moved = match code {
            KeyCode::Char('j') | KeyCode::Down => {
                self.select_signal(row + 1);
                false
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.select_signal(row.saturating_sub(1));
                false
            }
            KeyCode::Char('h') | KeyCode::Left => vcd.step(-1),
            KeyCode::Char('l') | KeyCode::Right => vcd.step(1),
            KeyCode::Char('H') => vcd.step(-10),
            KeyCode::Char('L') => vcd.step(10),
            KeyCode::Char('+' | '=') => {
                vcd.zoom(0.5);
                false
            }
            KeyCode::Char('-') => {
                vcd.zoom(2.0);
                false
            }
            KeyCode::Char('f') => {
                vcd.fit();
                false
            }
            KeyCode::Char(' ') => vcd.toggle_play(),
            KeyCode::Char('r') => {
                vcd.playing = false;
                vcd.seek(0)
            }
            _ => return false,
        };
        if moved {
            self.mark_mission(MissionGoal::StepVcd);
            self.apply_vcd_step();
        } else if self.vcd_activity_stale()
            && self
                .vcd
                .as_ref()
                .is_some_and(|v| (v.view_start, v.view_end) != window)
        {
            // A zoom or fit counts VCD activity over the new window.
            self.refresh_overlays();
        }
        true
    }

    /// A left press on the waveform panel: on a row it selects that signal,
    /// on a track it moves the cursor to the timestamp there. The canvases
    /// take no drag from it.
    pub(super) fn waveform_click(&mut self, pos: Position) -> bool {
        let Some(vcd) = self.vcd.as_mut().filter(|v| v.area.contains(pos)) else {
            return false;
        };
        let inner = Block::bordered().inner(vcd.area);
        let row = (inner.contains(pos))
            .then(|| vcd.signal_scroll + usize::from(pos.y - inner.y))
            .filter(|&r| r < vcd.active_link().matched.len());
        let track = vcd.track_area;
        let moved = track.contains(pos) && {
            let t = col_to_time(pos.x - track.x, track.width, vcd.view_start, vcd.view_end);
            let idx = vcd.data.timestamp_index_at(t);
            vcd.seek(idx)
        };
        self.drag = None;
        self.set_focus(Focus::Waveform);
        if let Some(row) = row {
            self.select_signal(row);
        }
        if moved {
            self.mark_mission(MissionGoal::StepVcd);
            self.apply_vcd_step();
        }
        true
    }
}

/// The link of `design`'s module at `path` below `top`, under the root
/// scope found for `top` before, kept in `root`.
fn link(
    vcd: &VcdData,
    root: &mut Option<(ModuleId, Vec<SmolStr>)>,
    design: &crate::ir::Design,
    top: ModuleId,
    path: &HierarchyPath,
) -> VcdDesignLink {
    if let Some((m, scope)) = root.as_ref().filter(|(m, _)| *m == top) {
        return VcdDesignLink::match_module_with_root(vcd, design, *m, path, scope.clone());
    }
    let link = VcdDesignLink::match_module(vcd, design, top, path);
    *root = Some((top, link.root_scope.clone()));
    link
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_and_ticks_meet_at_both_ends_and_survive_empty_spans() {
        assert_eq!(col_to_time(0, 11, 100, 200), 100);
        assert_eq!(col_to_time(10, 11, 100, 200), 200);
        assert_eq!(col_to_time(5, 11, 100, 200), 150);
        assert_eq!(time_to_col(150, 11, 100, 200), 5);
        assert_eq!(time_to_col(999, 11, 100, 200), 10);
        for col in 0..40 {
            let t = col_to_time(col, 40, 0, 1_000_003);
            assert_eq!(time_to_col(t, 40, 0, 1_000_003), col);
        }
        // Huge ticks multiply in u128.
        assert_eq!(col_to_time(1, 2, 0, u64::MAX), u64::MAX);
        assert_eq!(time_to_col(u64::MAX, 3, 0, u64::MAX), 2);
        for (w, s, e) in [(0, 5, 5), (1, 0, 10), (8, 7, 7), (8, 9, 3)] {
            assert_eq!(col_to_time(3, w, s, e), s);
            assert_eq!(time_to_col(4, w, s, e), 0);
        }
    }

    #[test]
    fn ellipsize_cuts_long_names_only() {
        assert_eq!(ellipsize("clk", 5), "clk");
        assert_eq!(ellipsize("alu_result", 5), "alu_…");
        assert_eq!(ellipsize("alu_result", 0), "");
    }
}
