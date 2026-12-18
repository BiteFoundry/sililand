//! Keys and mouse events: what each does to the panes, panels and modals.

use std::collections::HashSet;
use std::time::Duration;

use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Position;

use super::app::{App, Focus, SchematicFocus, Scroll, ViewMode};
use super::cross_section::CutPick;
use super::modals::Modal;
use super::palette::CommandId;
use super::pnr_session::pnr_refusal;
use super::ruler::Ruler;
use super::search::Search;
use crate::ir::DesignRef;
use crate::lab::MissionGoal;
use crate::scene::{Layer, LayerId};

/// Keyboard pan step in screen cells; `H/J/K/L` pan three times as far.
pub(super) const PAN_X: f64 = 4.0;
const PAN_Y: f64 = 2.0;
const ZOOM_STEP: f64 = 1.25;
/// Zoom of one wheel notch; two notches still zoom past one `+`.
const WHEEL_ZOOM_STEP: f64 = 1.15;

/// A left-button press on a canvas: its pane, the cell it was last at, and
/// whether it has moved since the press.
#[derive(Debug, Clone, Copy)]
pub(super) struct Drag {
    right: bool,
    at: (u16, u16),
    moved: bool,
}

impl App {
    /// Applies a key press; returns whether anything on screen changed.
    pub fn handle_key(&mut self, key: KeyEvent) -> bool {
        let changed = self.apply_key(key);
        self.requery();
        changed
    }

    /// Whether `key` only moves the camera of the focused canvas, so the
    /// event loop can apply a run of them with [`App::apply_key`] and query
    /// the layout once.
    pub(super) fn moves_camera(&self, key: &KeyEvent) -> bool {
        self.modal.is_none()
            && matches!(self.focus, Focus::Canvas | Focus::RightCanvas)
            && key.kind != KeyEventKind::Release
            && !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            && (pan_step(key.code).is_some() || matches!(key.code, KeyCode::Char('+' | '=' | '-')))
    }

    /// [`App::handle_key`] without the layout re-query.
    pub(super) fn apply_key(&mut self, key: KeyEvent) -> bool {
        if key.kind == KeyEventKind::Release {
            return false;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.quit = true;
            return true;
        }
        // Ctrl+P opens the palette over the panes; in it or the path list,
        // Ctrl+P / Ctrl+N move.
        let ctrl = match key.code {
            KeyCode::Char(c)
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                Some(c.to_ascii_lowercase())
            }
            _ => None,
        };
        let editing = self.sandbox.as_ref().is_some_and(|sb| sb.edit.is_some());
        if matches!(
            self.modal,
            Some(Modal::CommandPalette { .. } | Modal::PathPicker { .. })
        ) {
            if let Some(c @ ('p' | 'n')) = ctrl {
                let code = if c == 'p' { KeyCode::Up } else { KeyCode::Down };
                if matches!(self.modal, Some(Modal::PathPicker { .. })) {
                    self.path_picker_key(code);
                } else {
                    self.palette_key(code);
                }
                return true;
            }
        } else if ctrl == Some('p')
            && self.modal.is_none()
            && !editing
            && key.kind == KeyEventKind::Press
        {
            self.open_palette();
            return true;
        }
        // Other Ctrl and Alt chords belong to the terminal (Shift only types
        // capitals), and a held key repeats moves, zooms, list steps and
        // typing, not toggles or saves.
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            || (key.kind == KeyEventKind::Repeat && !self.repeats(key.code))
        {
            return false;
        }
        let cleared = !self.status.is_empty();
        self.status.clear();
        match self.modal {
            Some(Modal::Help) => {
                let close = matches!(key.code, KeyCode::Esc | KeyCode::Char('?' | 'q'));
                if close {
                    self.modal = None;
                }
                let scrolled = self.help_scroll.key(key.code);
                return cleared || close || scrolled;
            }
            Some(Modal::Search(_)) => {
                self.search_key(key.code);
                return true;
            }
            // The picker takes every key, so none reaches the panes behind it.
            Some(Modal::LabPicker { ref mut cursor }) => {
                let id = match key.code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        *cursor = cursor.saturating_sub(1);
                        return true;
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        *cursor = (*cursor + 1).min(crate::lab::LAB_LESSONS.len() - 1);
                        return true;
                    }
                    KeyCode::Char(c @ '1'..='9') => (c as u8) - b'0',
                    KeyCode::Char('0') => 10,
                    KeyCode::Enter => (*cursor as u8) + 1,
                    KeyCode::Esc | KeyCode::Char('M' | 'q') => {
                        self.modal = None;
                        return true;
                    }
                    _ => return cleared,
                };
                self.switch_lab_lesson(id);
                return true;
            }
            Some(Modal::CommandPalette { .. }) => {
                self.palette_key(key.code);
                return true;
            }
            Some(Modal::PathPicker { .. }) => {
                self.path_picker_key(key.code);
                return true;
            }
            None => {}
        }
        if editing {
            self.sandbox_edit_key(key.code);
            return true;
        }
        // `:` opens the palette from anywhere; Windows reads it as Shift+`;`.
        if key.code == KeyCode::Char(':')
            || (key.code == KeyCode::Char(';') && key.modifiers.contains(KeyModifiers::SHIFT))
        {
            self.open_palette();
            return true;
        }
        if self.focus == Focus::Inspector {
            if key.code == KeyCode::Enter && self.toggle_preview() {
                return true;
            }
            if self.inspector_scroll.key(key.code) {
                return true;
            }
        }
        if self.focus == Focus::Hierarchy && self.tree_key(key.code) {
            return true;
        }
        if self.focus == Focus::Layers && self.layer_key(key.code) {
            return true;
        }
        if self.focus == Focus::Waveform && self.waveform_key(key.code) {
            return true;
        }
        if self.focus == Focus::CrossSection && self.xsec_key(key.code) {
            return true;
        }
        if self.focus == Focus::Sandbox && self.sandbox_key(key.code) {
            return true;
        }
        let right = self.right_active();
        if matches!(self.focus, Focus::Canvas | Focus::RightCanvas)
            && self.sandbox_canvas_key(key.code, right)
        {
            return true;
        }
        let changed = if let Some((dx, dy)) = pan_step(key.code) {
            let pane = self.pane_mut(right);
            pane.record(true);
            let camera = &mut pane.camera;
            camera.pan(dx / camera.zoom, dy / camera.zoom);
            true
        } else {
            self.command_key(key.code, right)
        };
        cleared || changed
    }

    /// Keys that act again while held: moves, zooms, list and scroll steps,
    /// and typing into Search.
    fn repeats(&self, code: KeyCode) -> bool {
        match self.modal {
            Some(Modal::Search(_) | Modal::CommandPalette { .. } | Modal::PathPicker { .. }) => {
                !matches!(code, KeyCode::Enter | KeyCode::Esc)
            }
            _ => {
                pan_step(code).is_some()
                    || matches!(
                        code,
                        KeyCode::Char('+' | '=' | '-' | ',' | ';')
                            | KeyCode::PageUp
                            | KeyCode::PageDown
                    )
            }
        }
    }

    /// Runs the command bound to `code`; `false` for an unbound key.
    fn command_key(&mut self, code: KeyCode, right: bool) -> bool {
        let (w, h) = self.pane(right).canvas_size();
        match code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char(c @ ('+' | '=' | '-')) => {
                let factor = if c == '-' { 1.0 / ZOOM_STEP } else { ZOOM_STEP };
                self.zoom_at(right, factor, w / 2.0, h / 2.0);
            }
            KeyCode::Char('f') => self.fit_key(right),
            KeyCode::Char('z') => return self.pane_mut(right).step_history(true),
            KeyCode::Char('Z') => return self.pane_mut(right).step_history(false),
            KeyCode::Enter if self.ruler.is_some() => self.ruler_at_center(),
            KeyCode::Enter => self.drill_down(),
            KeyCode::Backspace | KeyCode::Char('u') => self.go_up(),
            KeyCode::Tab => self.cycle_focus(true),
            KeyCode::BackTab => self.cycle_focus(false),
            KeyCode::Char('n') => self.cycle_selection(true),
            KeyCode::Char('N') => self.cycle_selection(false),
            KeyCode::Char('/') if self.design.is_some() || self.layout_shown() => {
                self.open_search();
            }
            KeyCode::Char(c @ '1'..='9') => self.toggle_layer(c as usize - '1' as usize),
            // Congestion is the third P&R layer, the same as key `3`.
            KeyCode::Char('t') if self.pane_view(right) == ViewMode::Pnr => self.toggle_layer(2),
            KeyCode::Char('t') if self.sta.as_ref().is_some_and(|s| s.has_timing()) => {
                self.toggle_timing_overlay();
            }
            KeyCode::Char(c @ ('{' | '}'))
                if self.sta.as_ref().is_some_and(|s| s.path_count() > 0) =>
            {
                self.cycle_timing_path(if c == '}' { 1 } else { -1 });
            }
            KeyCode::Char('p') if self.sta.as_ref().is_some_and(|s| s.path_count() > 0) => {
                self.open_path_picker();
            }
            KeyCode::Char('x') if self.sta.as_ref().is_some_and(|s| s.has_clocks()) => {
                self.toggle_clock_overlay();
            }
            KeyCode::Char('w') if self.spef.is_some() => self.toggle_rc_heatmap(),
            KeyCode::Char('W') if self.vcd.is_some() && self.design.is_some() => {
                self.toggle_waveform();
            }
            KeyCode::Char(c @ (',' | ';')) if self.vcd.is_some() => {
                self.step_vcd(if c == ';' { 1 } else { -1 });
            }
            KeyCode::Char('V') => self.toggle_drc(),
            KeyCode::Char('(') => self.step_drc(-1),
            KeyCode::Char(')') => self.step_drc(1),
            KeyCode::Char('[' | ']')
                if self.flow.is_some()
                    && matches!(self.view_mode, ViewMode::Layout | ViewMode::Split) =>
            {
                self.step_stage(code == KeyCode::Char(']'));
            }
            KeyCode::Char('.') if self.sandbox.is_some() && !self.pnr_shown() => {
                self.sandbox_pulse();
            }
            KeyCode::Char(' ' | '.' | '[' | ']' | 'r') => return self.playback_key(code),
            KeyCode::Char('S') if self.design.is_some() => self.toggle_sandbox(),
            KeyCode::Char('v') if self.design.is_some() => self.cycle_view(),
            KeyCode::Char('c') => self.center_key(right),
            KeyCode::Char('d') => self.toggle_ruler(right),
            KeyCode::Char(c @ ('<' | '>')) if self.layout_shown() => self.step_depth(c == '>'),
            KeyCode::Char('D') if self.layout_shown() => self.toggle_die_view(),
            KeyCode::Char('X') if self.layout_shown() => self.toggle_cross_section(),
            KeyCode::Char('T') => self.cycle_label_mode(),
            KeyCode::Char('e') => self.export(),
            KeyCode::Char('g') => self.cycle_surface(),
            KeyCode::Char('m') => self.minimap = !self.minimap,
            KeyCode::Char('i') => self.toggle_focus(),
            KeyCode::Char('P') if self.design.is_some() => self.toggle_pg(),
            KeyCode::Char(c @ ('B' | 'F'))
                if self.design.is_some() && self.pane_view(right) == ViewMode::Schematic =>
            {
                self.toggle_cone(right, c == 'B');
            }
            KeyCode::Char('C') if self.can_run(CommandId::Congestion) => self.toggle_congestion(),
            KeyCode::Char('A') if self.can_run(CommandId::Activity) => self.cycle_activity(),
            KeyCode::Char('Y') if self.can_run(CommandId::CtsSkew) => self.toggle_cts_skew(),
            KeyCode::Char('?') => self.open_help(),
            KeyCode::Char('M') if self.lab_guide.is_some() => self.open_lab_picker(),
            KeyCode::Esc if self.ruler.is_some() => self.ruler = None,
            KeyCode::Esc if self.schematic_focus != SchematicFocus::Full => {
                self.set_schematic_focus(SchematicFocus::Full);
            }
            KeyCode::Esc => self.clear_selection_and_cones(),
            _ => return false,
        }
        true
    }

    /// Runs a command of the palette, as its key does on the active canvas.
    pub(super) fn execute_command(&mut self, id: CommandId) {
        let right = self.right_active();
        match id {
            CommandId::CycleView => self.cycle_view(),
            CommandId::Fit => self.fit_key(right),
            CommandId::Minimap => self.minimap = !self.minimap,
            CommandId::Labels => self.cycle_label_mode(),
            CommandId::Surface => self.cycle_surface(),
            CommandId::Help => self.open_help(),
            CommandId::NextItem => self.cycle_selection(true),
            CommandId::PrevItem => self.cycle_selection(false),
            CommandId::DrillDown => self.drill_down(),
            CommandId::UpLevel => self.go_up(),
            CommandId::Search => self.open_search(),
            CommandId::Center => self.center_key(right),
            CommandId::Undo => _ = self.pane_mut(right).step_history(true),
            CommandId::Redo => _ = self.pane_mut(right).step_history(false),
            CommandId::Timing => self.toggle_timing_overlay(),
            CommandId::NextPath => self.cycle_timing_path(1),
            CommandId::PrevPath => self.cycle_timing_path(-1),
            CommandId::PathPicker => self.open_path_picker(),
            CommandId::Clock => self.toggle_clock_overlay(),
            CommandId::Rc => self.toggle_rc_heatmap(),
            CommandId::Drc => self.toggle_drc(),
            CommandId::NextDrc => self.step_drc(1),
            CommandId::PrevDrc => self.step_drc(-1),
            CommandId::Die => self.toggle_die_view(),
            CommandId::CrossSection => self.toggle_cross_section(),
            CommandId::SaveCrossSection => self.export_cross_section(),
            CommandId::LessDepth => self.step_depth(false),
            CommandId::MoreDepth => self.step_depth(true),
            CommandId::Congestion => self.toggle_congestion(),
            CommandId::Activity => self.cycle_activity(),
            CommandId::CtsSkew => self.toggle_cts_skew(),
            CommandId::Pg => self.toggle_pg(),
            CommandId::Fanin => self.toggle_cone(right, true),
            CommandId::Fanout => self.toggle_cone(right, false),
            CommandId::ExcludeConeScan => self.set_cone_options(|o| o.exclude_scan ^= true),
            CommandId::ExcludeConeClock => self.set_cone_options(|o| o.exclude_clock ^= true),
            CommandId::ExcludeConeReset => self.set_cone_options(|o| o.exclude_reset ^= true),
            CommandId::ToggleConeStopFlop => self.set_cone_options(|o| o.stop_at_flop ^= true),
            CommandId::DecreaseConeDepth => self.set_cone_options(|o| {
                o.max_depth = o.max_depth.and_then(|n| n.checked_sub(1));
            }),
            CommandId::IncreaseConeDepth => self.set_cone_options(|o| {
                o.max_depth = Some(o.max_depth.map_or(1, |n| n.saturating_add(1)));
            }),
            CommandId::Isolate => self.toggle_focus(),
            CommandId::FocusPath => {
                self.set_schematic_focus(SchematicFocus::Path { side_loads: true })
            }
            CommandId::PathSideLoads => self.set_schematic_focus(SchematicFocus::Path {
                side_loads: self.schematic_focus == SchematicFocus::Path { side_loads: false },
            }),
            CommandId::FocusCone => self.set_schematic_focus(SchematicFocus::Cone {
                gate: self.is_gate_pane(right),
            }),
            CommandId::FocusSpice => self.set_schematic_focus(SchematicFocus::SpiceDeck {
                show_context: false,
            }),
            // From any other focus, the deck with what it cuts off.
            CommandId::SpiceContext => self.set_schematic_focus(SchematicFocus::SpiceDeck {
                show_context: self.schematic_focus
                    != SchematicFocus::SpiceDeck { show_context: true },
            }),
            CommandId::ClusterView => self.set_schematic_focus(match self.schematic_focus {
                SchematicFocus::Cluster { .. } | SchematicFocus::ClusterSubset { .. } => {
                    SchematicFocus::Full
                }
                _ => SchematicFocus::Cluster {
                    gate: self.is_gate_pane(right),
                },
            }),
            CommandId::Ruler => self.toggle_ruler(right),
            CommandId::Waveform => self.toggle_waveform(),
            CommandId::SaveVcd => self.export_vcd(),
            CommandId::VcdNext => self.step_vcd(1),
            CommandId::VcdPrev => self.step_vcd(-1),
            CommandId::Sandbox => self.toggle_sandbox(),
            CommandId::ClockStep => self.sandbox_pulse(),
            CommandId::Lab => self.open_lab_picker(),
            CommandId::Export => self.export(),
            CommandId::Quit => self.quit = true,
        }
    }

    fn fit_key(&mut self, right: bool) {
        self.pane_mut(right).record(false);
        self.fit_pane(right);
    }

    fn open_help(&mut self) {
        self.help_scroll = Scroll::default();
        self.modal = Some(Modal::Help);
    }

    fn open_search(&mut self) {
        self.start_search(Search::new(self.layout.overview_gen), Duration::ZERO);
        self.mark_mission(MissionGoal::OpenSearch);
    }

    /// `c`: Compare's Split centres the other pane on what the selection
    /// stands for there; otherwise the other pane centres on the selection.
    fn center_key(&mut self, right: bool) {
        if self.compare.is_some() && self.view_mode == ViewMode::Split {
            self.center_opposite(right);
        } else if let Some(target) = self.selected
            && self.center_pane_on(self.view_mode == ViewMode::Split && !right, &[target])
        {
            self.mark_mission(MissionGoal::CenterOpposite);
        }
    }

    /// `d`: a ruler over a layout or P&R pane, or none.
    fn toggle_ruler(&mut self, right: bool) {
        let measurable = matches!(self.pane_view(right), ViewMode::Layout | ViewMode::Pnr);
        // A ruler and a cut line do not wait for clicks together.
        if let Some(cs) = &mut self.cross_section {
            cs.pick = CutPick::Idle;
        }
        self.ruler = match self.ruler {
            None if measurable => Some(Ruler {
                right,
                a: None,
                b: None,
            }),
            _ => None,
        };
    }

    /// `<` / `>`: one cell level less or more of the layout.
    fn step_depth(&mut self, deeper: bool) {
        let levels = self.layout.phys_levels;
        let depth = self.layout.max_depth;
        self.layout.max_depth = if deeper {
            depth.map(|d| d + 1).filter(|&d| d < levels)
        } else {
            Some(depth.unwrap_or(levels).saturating_sub(1))
        };
        if self.layout.max_depth != depth {
            self.mark_mission(MissionGoal::StepDepth);
        }
    }

    /// `v`: Compare cycles its Split, the Gate alone and the RTL alone;
    /// otherwise [`Self::next_view`].
    fn cycle_view(&mut self) {
        let mode = if let Some(cmp) = &mut self.compare {
            let (solo, mode) = match (self.view_mode, cmp.solo_gate) {
                (ViewMode::Split, _) => (true, ViewMode::Schematic),
                (_, true) => (false, ViewMode::Schematic),
                _ => (false, ViewMode::Split),
            };
            cmp.solo_gate = solo;
            mode
        } else {
            let mut mode = self.next_view();
            let no_layout = self.layout.phys.is_none() && self.flow.is_none();
            let shows_pnr = mode == ViewMode::Pnr || (mode == ViewMode::Split && no_layout);
            if shows_pnr
                && let Some(why) = self
                    .design
                    .as_ref()
                    .and_then(|d| pnr_refusal(d, self.module_id()))
            {
                self.status = why;
                if self.view_mode == ViewMode::Schematic {
                    return;
                }
                mode = ViewMode::Schematic;
            }
            mode
        };
        self.set_view(mode);
        self.mark_mission(MissionGoal::CycleView);
    }

    /// RTL alone cycles Schematic, P&R and Split; with a layout, Split,
    /// Layout and Schematic.
    fn next_view(&self) -> ViewMode {
        match (
            self.layout.phys.is_some() || self.flow.is_some(),
            self.view_mode,
        ) {
            (true, ViewMode::Split) => ViewMode::Layout,
            (true, ViewMode::Layout) => ViewMode::Schematic,
            (true, _) => ViewMode::Split,
            (false, ViewMode::Schematic) => ViewMode::Pnr,
            (false, ViewMode::Pnr) => ViewMode::Split,
            (false, _) => ViewMode::Schematic,
        }
    }

    /// `j`/`k`, Space/Enter and `o`/`O` in Layers focus; `false` for other keys.
    fn layer_key(&mut self, code: KeyCode) -> bool {
        let last = self
            .layout
            .phys
            .as_ref()
            .map_or(0, |p| p.layers.len().saturating_sub(1));
        let i = self.layout.layer_cursor;
        match code {
            KeyCode::Up | KeyCode::Char('k') => self.layout.layer_cursor = i.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => self.layout.layer_cursor = (i + 1).min(last),
            KeyCode::Char(' ') | KeyCode::Enter => {
                self.edit_phys_layer(i, |l| l.visible = !l.visible);
            }
            KeyCode::Char('o') => self.edit_phys_layer(i, |l| {
                l.opacity = match l.opacity {
                    255 => 191,
                    191 => 128,
                    128 => 64,
                    _ => 255,
                }
            }),
            KeyCode::Char('O') => self.edit_phys_layer(i, |l| {
                l.opacity = match l.opacity {
                    64 => 128,
                    128 => 191,
                    191 => 255,
                    _ => 64,
                }
            }),
            _ => return false,
        }
        true
    }

    /// Changes a physical layer where every re-query reads it. Visibility
    /// changes what the query and the minimap's overview hold, so the
    /// overview is dropped, to be built again when the minimap shows it, and
    /// the next [`App::requery`] runs again; opacity only tints the layout
    /// pane's scene, so it is changed there in place.
    pub(super) fn edit_phys_layer(&mut self, index: usize, edit: impl FnOnce(&mut Layer)) {
        if let Some(phys) = &mut self.layout.phys
            && let Some(layer) = phys.layers.get_mut(index)
        {
            let visible = layer.visible;
            edit(layer);
            if layer.visible != visible {
                self.layout.overview = None;
                self.layout.overview_gen = self.fresh_gen();
            } else {
                // The layout pane's scene holds a copy of the physical layers.
                let (id, opacity) = (layer.id, layer.opacity);
                let right = self.view_mode == ViewMode::Split;
                let layers = &mut self.pane_mut(right).scene.layers;
                if let Some(copy) = layers.iter_mut().find(|l| l.id == id) {
                    copy.opacity = opacity;
                }
                self.touch(right);
            }
        }
    }

    /// Tab order of the panes on screen.
    pub(super) fn focus_order(&self) -> Vec<Focus> {
        let mut order = vec![Focus::Canvas];
        if self.view_mode == ViewMode::Split {
            order.push(Focus::RightCanvas);
        }
        if self.design.is_some() {
            order.push(Focus::Hierarchy);
        }
        if self.layout_shown() {
            order.push(Focus::Layers);
        }
        order.push(Focus::Inspector);
        if self.sandbox_shown() {
            order.push(Focus::Sandbox);
        }
        if self.waveform_shown() {
            order.push(Focus::Waveform);
        } else if self.xsec_shown() {
            order.push(Focus::CrossSection);
        }
        order
    }

    fn cycle_focus(&mut self, forward: bool) {
        let order = self.focus_order();
        let n = order.len();
        let i = order.iter().position(|f| *f == self.focus).unwrap_or(0);
        self.set_focus(order[if forward { i + 1 } else { i + n - 1 } % n]);
    }

    /// Applies a mouse event; returns whether anything on screen changed.
    pub fn handle_mouse(&mut self, mouse: MouseEvent) -> bool {
        let changed = self.apply_mouse(mouse);
        self.requery();
        changed
    }

    /// [`App::handle_mouse`] without the layout re-query, so a burst of pans
    /// and zooms can query once.
    pub(super) fn apply_mouse(&mut self, mouse: MouseEvent) -> bool {
        // Behind a modal the canvases take no clicks, drags or wheel turns.
        if self.modal.is_some() {
            self.drag = None;
            return false;
        }
        let pos = Position::new(mouse.column, mouse.row);
        // The waveform panel takes its presses before any canvas drag starts.
        if mouse.kind == MouseEventKind::Down(MouseButton::Left)
            && (self.waveform_click(pos) || self.xsec_click(pos) || self.sandbox_click(pos))
        {
            return true;
        }
        let right = self.view_mode == ViewMode::Split && self.right.canvas.contains(pos);
        let c = self.pane(right).canvas;
        let inside = c.contains(pos);
        // Centre of the clicked cell, relative to the canvas.
        let sx = f64::from(mouse.column) - f64::from(c.x) + 0.5;
        let sy = f64::from(mouse.row) - f64::from(c.y) + 0.5;
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) if inside => {
                // Picking a cut line keeps the dock focused.
                if !self.picking_on(right) {
                    self.set_focus(if right {
                        Focus::RightCanvas
                    } else {
                        Focus::Canvas
                    });
                }
                self.drag = Some(Drag {
                    right,
                    at: (mouse.column, mouse.row),
                    moved: false,
                });
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                let Some(mut drag) = self.drag else {
                    return false;
                };
                let (x, y) = drag.at;
                if (x, y) == (mouse.column, mouse.row) {
                    return false;
                }
                // The world under the hand follows it from where it is drawn.
                let base = self.render_camera(drag.right);
                let pane = self.pane_mut(drag.right);
                pane.record(true);
                let dx = f64::from(x) - f64::from(mouse.column);
                let dy = f64::from(y) - f64::from(mouse.row);
                pane.camera = base;
                pane.camera.pan(dx / base.zoom, dy / base.zoom);
                pane.snap_display();
                drag.at = (mouse.column, mouse.row);
                drag.moved = true;
                self.drag = Some(drag);
            }
            // A press and release in one place of one pane is a click.
            MouseEventKind::Up(MouseButton::Left) => {
                let Some(drag) = self.drag.take() else {
                    return false;
                };
                if drag.moved || drag.right != right || !inside {
                    return false;
                }
                let camera = self.render_camera(right);
                let world = camera.screen_to_world(sx, sy);
                if self.picking_on(right) {
                    self.pick_point(world);
                    return true;
                }
                let hit = self.pane(right).scene.hit_test(world, 0.75 / camera.zoom);
                // Zoomed out, a layout draws placements as collapsed boxes
                // that select nothing: the component under the click is picked.
                let hit = hit.or_else(|| {
                    let phys = self.layout.phys.as_ref()?;
                    (self.pane_view(right) == ViewMode::Layout)
                        .then(|| phys.pick_component_at(world, self.layout.max_depth))?
                        .map(DesignRef::PhysicalCell)
                });
                match &mut self.ruler {
                    Some(ruler) if ruler.right == right => ruler.click(world),
                    _ if hit.is_none() => self.select_card(right, world),
                    _ => self.select_ref(hit, self.is_gate_pane(right)),
                }
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown if inside => {
                let factor = if mouse.kind == MouseEventKind::ScrollUp {
                    WHEEL_ZOOM_STEP
                } else {
                    1.0 / WHEEL_ZOOM_STEP
                };
                self.zoom_at(right, factor, sx, sy);
            }
            _ => return false,
        }
        true
    }

    /// Zooms a pane's camera by `factor` about screen point `(sx, sy)`,
    /// holding the world point drawn there: a zoom during a glide holds what
    /// is under the cursor and drops the rest of the glide's pan.
    fn zoom_at(&mut self, right: bool, factor: f64, sx: f64, sy: f64) {
        let anchor = self.render_camera(right).screen_to_world(sx, sy);
        let pane = self.pane_mut(right);
        pane.record(false);
        let camera = &mut pane.camera;
        camera.zoom_at(factor, sx, sy);
        camera.offset_x = anchor.x - sx / camera.zoom;
        camera.offset_y = anchor.y - sy / camera.zoom;
    }

    /// A drag the event loop skips for a later one still moved the press.
    pub(super) fn skip_drag(&mut self, mouse: &MouseEvent) {
        if let Some(drag) = &mut self.drag
            && drag.at != (mouse.column, mouse.row)
        {
            drag.moved = true;
        }
    }

    /// Toggles the layer at `index` of the active pane; a schematic's STA
    /// and RC overlay layers follow their `t` / `x` / `w` setting, the
    /// cone layer's key ends the pane's cone, and the RC heatmap follows the
    /// Buses and Wires it covers. Compare's two schematics share visibility.
    fn toggle_layer(&mut self, index: usize) {
        let right = self.right_active();
        let mut resync = false;
        // Key `3` or `t`: P&R's third layer is its congestion heatmap.
        let pnr_heatmap = self.pane_view(right) == ViewMode::Pnr && index == 2;
        let id = self.pane(right).scene.layers.get(index).map(|l| l.id);
        let layers = match self.pane_view(right) {
            ViewMode::Layout => return self.edit_phys_layer(index, |l| l.visible = !l.visible),
            ViewMode::Pnr => &mut self.pnr_layers,
            _ => match id {
                Some(LayerId::TIMING_PATH) => return self.toggle_timing_overlay(),
                Some(LayerId::CLOCK_TREE) => return self.toggle_clock_overlay(),
                Some(LayerId::PARASITIC_RC) => return self.toggle_rc_heatmap(),
                Some(LayerId::WAVEFORM) => return self.toggle_vcd_overlay(),
                Some(LayerId::ACTIVITY_POWER) => return self.cycle_activity(),
                Some(LayerId::CLOCK_SKEW) => return self.toggle_cts_skew(),
                Some(LayerId::SPICE_CUT) => return self.toggle_spice_cut(),
                Some(LayerId::LOGIC_CONE) => {
                    *self.cone_slot(self.is_gate_pane(right)) = None;
                    return self.cones_changed();
                }
                id => {
                    resync =
                        self.show_rc_heatmap && matches!(id, Some(LayerId::BUSES | LayerId::WIRES));
                    &mut self.schematic_layers
                }
            },
        };
        if let Some(visible) = layers.get_mut(index) {
            *visible = !*visible;
            if pnr_heatmap {
                self.mark_mission(MissionGoal::PnrHeatmap);
            }
        }
        let panes = if self.schematic_shown(true) {
            vec![false, true]
        } else {
            vec![right]
        };
        // Cones are drawn over the blocks, ports, wires and buses they cover.
        let under_cone = matches!(
            id,
            Some(LayerId::BLOCKS | LayerId::PORTS | LayerId::WIRES | LayerId::BUSES)
        );
        for pane in panes {
            let scene = &mut self.pane_mut(pane).scene;
            if scene.layers.get(index).map(|l| l.id) == id {
                scene.toggle_layer(index);
            }
            self.touch(pane);
            if under_cone && self.pane_view(pane) == ViewMode::Schematic {
                self.sync_cone_layer(pane);
            }
        }
        // The VCD colours copies of the ports, wires and buses it shows.
        let vcd_resync = self.vcd.is_some()
            && matches!(id, Some(LayerId::PORTS | LayerId::WIRES | LayerId::BUSES));
        if resync {
            self.redraw_slot(LayerId::PARASITIC_RC);
        } else if vcd_resync {
            self.apply_vcd_step();
        }
    }

    fn tree_key(&mut self, code: KeyCode) -> bool {
        let last = self.tree_row_count() - 1;
        match code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.tree_cursor = self.tree_cursor.saturating_sub(1)
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.tree_cursor = (self.tree_cursor + 1).min(last)
            }
            KeyCode::Enter => {
                let row = self.tree_rows_slice(self.tree_cursor.min(last), 1);
                self.open_path(row.into_iter().next().map(|r| r.path).unwrap_or_default());
            }
            _ => return false,
        }
        true
    }

    /// Whether a pane is being dragged, so its frames draw quickly.
    pub(super) fn is_dragging(&self) -> bool {
        self.drag.is_some_and(|d| d.moved)
    }

    /// Steps the selection through the instances, then ports, then nets shown
    /// in the active pane: on screen and on a visible layer.
    fn cycle_selection(&mut self, forward: bool) {
        let right = self.right_active();
        let pane = self.pane(right);
        let (w, h) = pane.canvas_size();
        let scene = &pane.scene;
        let view = self.render_camera(right).viewport_aabb(w, h);
        let mut seen = HashSet::new();
        let layers = scene.layer_lookup();
        let mut refs: Vec<DesignRef> = scene
            .items
            .iter()
            .filter(|i| layers.visible(i.layer))
            .filter(|i| i.try_bounds().is_some_and(|b| b.intersects(view)))
            .filter_map(|i| i.design_ref)
            .filter(|r| seen.insert(*r))
            .collect();
        refs.sort_by_key(|r| match r {
            DesignRef::Instance(..) => 0,
            DesignRef::Port(..) => 1,
            _ => 2,
        });
        let n = refs.len();
        if n == 0 {
            return;
        }
        let gate = self.is_gate_pane(right);
        let current = self
            .pane_selection(gate)
            .and_then(|s| refs.iter().position(|r| *r == s));
        let next = match (current, forward) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
        };
        self.select_ref(Some(refs[next]), gate);
        self.center_pane(right, refs[next]);
        self.mark_mission(MissionGoal::MoveSelection);
    }
}

fn pan_step(code: KeyCode) -> Option<(f64, f64)> {
    let (dx, dy) = match code {
        KeyCode::Char('h' | 'H') | KeyCode::Left => (-PAN_X, 0.0),
        KeyCode::Char('l' | 'L') | KeyCode::Right => (PAN_X, 0.0),
        KeyCode::Char('k' | 'K') | KeyCode::Up => (0.0, -PAN_Y),
        KeyCode::Char('j' | 'J') | KeyCode::Down => (0.0, PAN_Y),
        _ => return None,
    };
    let fast = matches!(code, KeyCode::Char(c) if c.is_ascii_uppercase());
    let scale = if fast { 3.0 } else { 1.0 };
    Some((dx * scale, dy * scale))
}
