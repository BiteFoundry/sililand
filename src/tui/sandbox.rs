//! The live logic sandbox (`S`): the schematic's design runs in a
//! [`SimSession`] whose waveform stands in for the `--vcd` one, so the
//! waveform panel, the schematic overlays and the Inspector all show it. A
//! strip above the dock drives the top-level inputs.

use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};
use smol_str::SmolStr;

use super::app::{App, Focus, file_stem, save_unique};
use super::cross_section::BottomDock;
use super::view::{ACCENT, MUTED};
use super::waveform::VcdState;
use crate::ir::{Design, DesignRef, ModuleId, ModuleKind, PortDir};
use crate::lab::MissionGoal;
use crate::sim::{Bit4, MAX_DELTA_CYCLES, SimSession, to_logic};
use crate::vcd::{VcdData, write_vcd};

/// The most cells (assigns and leaf instances, through every level) a
/// sandbox simulates.
const MAX_SANDBOX_CELLS: usize = 10_000;

/// Cells `id` flattens to as [`SimSession`] builds it: its assigns and leaf
/// instances, and those of every user module below; `memo` holds each
/// module's count by index (0 while it is being counted, so a module inside
/// itself, which does not build, adds nothing).
fn flat_cells(design: &Design, id: ModuleId, memo: &mut [Option<usize>]) -> usize {
    if let Some(n) = memo[id.index()] {
        return n;
    }
    memo[id.index()] = Some(0);
    let m = design.module(id);
    let n = m.instances.iter().fold(m.assigns.len(), |n, inst| {
        let child = design.module(inst.module_id);
        n.saturating_add(match child.kind {
            ModuleKind::UserModule => flat_cells(design, inst.module_id, memo),
            _ => 1,
        })
    });
    memo[id.index()] = Some(n);
    n
}

/// A running sandbox.
pub(super) struct SandboxState {
    pub session: SimSession,
    /// Simulating Compare's Gate netlist rather than the RTL.
    pub gate: bool,
    /// The `--vcd` waveform put aside until the sandbox stops.
    pub stashed_vcd: Option<VcdState>,
    /// Input row and bit (from the LSB) under the strip's cursor.
    pub port: usize,
    pub bit: usize,
    /// Text typed after `Enter`, until `Enter` or `Esc`.
    pub edit: Option<String>,
}

impl App {
    /// `S`: starts the sandbox on the schematic's design, or stops it.
    pub(super) fn toggle_sandbox(&mut self) {
        if self.sandbox.is_some() {
            self.exit_sandbox();
            self.status = "Sandbox off".into();
        } else {
            self.enable_sandbox_with_seed(Vec::new());
        }
    }

    /// Starts the sandbox (again) with flip-flops seeded by instance path,
    /// as `("Q0", Bit4::One)`; `false` when the design cannot run, which
    /// leaves the waveform as it was.
    pub(crate) fn enable_sandbox_with_seed(&mut self, seed: Vec<(SmolStr, Bit4)>) -> bool {
        // Sized before the running sandbox stops, so a refusal keeps it.
        let target = match &self.compare {
            Some(c) => Some((&c.design, c.top)),
            None => self.design.as_ref().map(|d| (d, self.top)),
        };
        if let Some((design, top)) = target {
            let cells = flat_cells(design, top, &mut vec![None; design.modules.len()]);
            if cells > MAX_SANDBOX_CELLS {
                let name = &design.module(top).name;
                self.status =
                    format!("Sandbox: {name} flattens to {cells} cells, over {MAX_SANDBOX_CELLS}");
                return false;
            }
        }
        self.exit_sandbox();
        let gate = self.compare.is_some();
        if self.design.is_none() || !self.sandbox_owner_shown(gate) {
            let side = if gate { "Gate" } else { "RTL" };
            self.status = format!("Sandbox: show the {side} schematic first");
            return false;
        }
        let (design, top) = match &self.compare {
            Some(c) => (&c.design, c.top),
            None => (self.rtl(), self.top),
        };
        let meta = if gate {
            &self.compare_sim_meta
        } else {
            &self.sim_meta
        };
        let (session, data) = match SimSession::build_seeded(design, top, meta, seed) {
            Ok(built) => built,
            Err(e) => {
                self.status = format!("Sandbox: {e}");
                return false;
            }
        };
        let blackbox = session.blackbox_count;
        let stashed_vcd = self.vcd.replace(VcdState::new(data));
        let edit = None;
        self.sandbox = Some(Box::new(SandboxState {
            session,
            gate,
            stashed_vcd,
            port: 0,
            bit: 0,
            edit,
        }));
        self.dock_front = BottomDock::Waveform;
        self.refresh_vcd_views();
        if self.focus_order().contains(&Focus::Sandbox) {
            self.set_focus(Focus::Sandbox);
        }
        self.status = match blackbox {
            0 => "Sandbox on: j/k input  Space/0/1/x set  Enter type  . clock  r/R reset  S off"
                .into(),
            n => format!("{n} blackbox cell(s) driven X"),
        };
        true
    }

    /// Stops the sandbox, giving the `--vcd` waveform back.
    pub(super) fn exit_sandbox(&mut self) {
        if let Some(sb) = self.sandbox.take() {
            self.vcd = sb.stashed_vcd;
            self.refresh_vcd_views();
        }
    }

    /// The waveform's links, overlays, panels and focus after it changed hands.
    fn refresh_vcd_views(&mut self) {
        self.bump_vcd_gen();
        self.inspector_cache = None;
        self.relink_vcd();
        self.sync_vcd_side();
        self.reapply_schematic_overlays();
        self.layout_canvases();
        if !self.focus_order().contains(&self.focus) {
            self.set_focus(Focus::Canvas);
        }
    }

    /// Whether a schematic of the design the sandbox runs (or would run) shows.
    pub(super) fn sandbox_owner_shown(&self, gate: bool) -> bool {
        [false, true]
            .into_iter()
            .any(|r| self.schematic_shown(r) && self.is_gate_pane(r) == gate)
    }

    /// Runs `f` on the session and its waveform; when it recorded a step,
    /// the cursor goes to it and the window follows, fitted if it showed all.
    /// Whether it recorded one.
    fn sim_step(&mut self, f: impl FnOnce(&mut SimSession, &mut VcdData) -> bool) -> bool {
        let (Some(sb), Some(vcd)) = (self.sandbox.as_deref_mut(), self.vcd.as_mut()) else {
            return false;
        };
        let full = vcd.view_start <= vcd.data.start_time() && vcd.view_end >= vcd.data.end_time();
        let span = vcd.view_end - vcd.view_start;
        if !f(&mut sb.session, &mut vcd.data) {
            return false;
        }
        vcd.cursor_idx = vcd.data.timestamps().len() - 1;
        let (start, t) = (vcd.data.start_time(), vcd.cursor_time());
        if full {
            vcd.fit();
        } else {
            (vcd.view_start, vcd.view_end) = (t.saturating_sub(span).max(start), t);
        }
        if sb.session.oscillating() {
            self.status =
                format!("Feedback loop still changing after {MAX_DELTA_CYCLES} rounds: forced X");
        }
        self.inspector_cache = None;
        self.bump_vcd_gen();
        self.apply_vcd_step();
        true
    }

    /// Bit `bit` of input `port` to `v`, or toggled with `None`.
    fn drive_bit(&mut self, port: usize, bit: usize, v: Option<Bit4>) {
        let driven = self.sim_step(|s, vcd| {
            let mut bits = s.input_bits(port);
            let one = bits[bit] == Bit4::One;
            bits[bit] = v.unwrap_or(Bit4::from_bool(!one));
            s.set_input(port, &bits, vcd)
        });
        if driven {
            self.mark_mission(MissionGoal::DriveInput);
        }
    }

    /// `.`: one clock cycle, or one settle step without a clock.
    pub(super) fn sandbox_pulse(&mut self) {
        let stepped = self.sim_step(|s, vcd| {
            s.pulse(vcd);
            true
        });
        if stepped {
            self.mark_mission(MissionGoal::StepClock);
        }
    }

    /// Keys of the focused strip; `false` for others, `Tab` among them.
    pub(super) fn sandbox_key(&mut self, code: KeyCode) -> bool {
        let Some(sb) = self.sandbox.as_deref_mut() else {
            return false;
        };
        let n = sb.session.ports().len();
        let (port, bit) = (sb.port, sb.bit);
        match code {
            KeyCode::Char('j') | KeyCode::Down => sb.port = (port + 1).min(n.saturating_sub(1)),
            KeyCode::Char('k') | KeyCode::Up => sb.port = port.saturating_sub(1),
            KeyCode::Char('h') | KeyCode::Left => sb.bit = bit + 1,
            KeyCode::Char('l') | KeyCode::Right => sb.bit = bit.saturating_sub(1),
            KeyCode::Enter if n > 0 => sb.edit = Some(String::new()),
            KeyCode::Char(' ') if n > 0 => self.drive_bit(port, bit, None),
            KeyCode::Char(c @ ('0' | '1' | 'x')) if n > 0 => {
                self.drive_bit(port, bit, Bit4::from_char(c));
            }
            KeyCode::Char('.' | 's') => self.sandbox_pulse(),
            KeyCode::Char('e') => self.export_vcd(),
            KeyCode::Char(c @ ('r' | 'R')) => {
                self.sim_step(|s, vcd| {
                    s.reset(c == 'R', vcd);
                    true
                });
            }
            _ => return false,
        }
        if let Some(sb) = self.sandbox.as_deref_mut() {
            let width = sb.session.ports().get(sb.port).map_or(1, |p| p.width());
            sb.bit = sb.bit.min(width - 1);
        }
        true
    }

    /// `e` in the strip, or the palette: the waveform shown, the sandbox's or
    /// `--vcd`'s, as `<top>.vcd` (`<top>.gate.vcd` for Compare's Gate
    /// sandbox) in the export folder, numbered past existing files.
    pub(super) fn export_vcd(&mut self) {
        let Some(vcd) = &self.vcd else {
            return;
        };
        let gate = self.sandbox.as_ref().is_some_and(|sb| sb.gate);
        let (name, ext) = match &self.compare {
            Some(c) if gate => (c.design.module(c.top).name.as_str(), "gate.vcd"),
            _ => {
                let design = self.design.as_ref();
                (
                    design.map_or("waveform", |d| d.module(self.top).name.as_str()),
                    "vcd",
                )
            }
        };
        self.status = save_unique(&self.export_dir, &file_stem(name), ext, |w| {
            write_vcd(&vcd.data, w)
        });
    }

    /// A value being typed takes every key (`Ctrl+C` aside): `Enter` sets it,
    /// `Esc` drops it, and a value that is no number or does not fit
    /// changes nothing.
    pub(super) fn sandbox_edit_key(&mut self, code: KeyCode) {
        let Some(sb) = self.sandbox.as_deref_mut() else {
            return;
        };
        let Some(text) = &mut sb.edit else {
            return;
        };
        match code {
            KeyCode::Char(c) if c.is_ascii_hexdigit() || "xXzZ_".contains(c) => text.push(c),
            KeyCode::Backspace => _ = text.pop(),
            KeyCode::Esc => sb.edit = None,
            KeyCode::Enter => {
                let (port, text) = (sb.port, sb.edit.take().unwrap_or_default());
                let width = sb.session.ports()[port].width();
                match parse_value(&text, width) {
                    Some(bits) => {
                        if self.sim_step(|s, vcd| s.set_input(port, &bits, vcd)) {
                            self.mark_mission(MissionGoal::DriveInput);
                        }
                    }
                    None => self.status = format!("Sandbox: `{text}` is not a {width}-bit value"),
                }
            }
            _ => {}
        }
    }

    /// `Space`/`0`/`1` on the sandbox's schematic at its top while a top
    /// input is selected: sets that input; `false` otherwise.
    pub(super) fn sandbox_canvas_key(&mut self, code: KeyCode, right: bool) -> bool {
        let v = match code {
            KeyCode::Char(' ') => None,
            KeyCode::Char(c @ ('0' | '1')) => Bit4::from_char(c),
            _ => return false,
        };
        let Some(sb) = &self.sandbox else {
            return false;
        };
        let gate = sb.gate;
        // Space plays the P&R run beside it.
        if self.pnr_shown() || !self.schematic_shown(right) || self.is_gate_pane(right) != gate {
            return false;
        }
        let (design, shown) = self.design_of(gate);
        let top = self
            .compare
            .as_ref()
            .filter(|_| gate)
            .map_or(self.top, |c| c.top);
        let Some(DesignRef::Port(m, p)) = self.pane_selection(gate) else {
            return false;
        };
        let port = design.module(m).port(p);
        if m != top || shown != top || port.dir != PortDir::Input {
            return false;
        }
        let Some(i) = sb.session.ports().iter().position(|q| q.name == port.name) else {
            return false;
        };
        let bit = if i == sb.port { sb.bit } else { 0 };
        if let Some(sb) = self.sandbox.as_deref_mut() {
            (sb.port, sb.bit) = (i, bit);
        }
        self.drive_bit(i, bit, v);
        true
    }

    /// A left press on the strip focuses it.
    pub(super) fn sandbox_click(&mut self, pos: Position) -> bool {
        let hit = self.sandbox.is_some() && self.regions(self.area).sandbox_bar.contains(pos);
        if hit {
            self.set_focus(Focus::Sandbox);
        }
        hit
    }

    /// The strip: each input and its value, the selected one with its
    /// declared bit, scrolled to keep that in view.
    pub(super) fn render_sandbox(&self, frame: &mut Frame, area: Rect) {
        let Some(sb) = &self.sandbox else { return };
        let color = if self.focus == Focus::Sandbox {
            ACCENT
        } else {
            MUTED
        };
        let row = if area.height >= 3 {
            let block = Block::bordered()
                .title(" Sandbox ")
                .border_style(Style::new().fg(color));
            let inner = block.inner(area);
            frame.render_widget(block, area);
            inner
        } else {
            area
        };
        let mut cells: Vec<(char, Style)> = Vec::new();
        let put = |cells: &mut Vec<(char, Style)>, s: &str, st: Style| {
            cells.extend(s.chars().map(|c| (c, st)))
        };
        let (mut keep, plain) = ((0, 0), Style::new());
        put(
            &mut cells,
            &format!("t={} ", sb.session.sim_time),
            Style::new().fg(MUTED),
        );
        let ports = sb.session.ports();
        if ports.is_empty() {
            put(
                &mut cells,
                "no inputs  .:step  r:reset",
                Style::new().fg(MUTED),
            );
        }
        for (i, p) in ports.iter().enumerate() {
            let bits = sb.session.input_bits(i);
            if i != sb.port {
                let value = to_logic(bits.into_iter()).format_compact();
                put(&mut cells, &format!("{}={value}  ", p.name), plain);
                continue;
            }
            let start = cells.len();
            let label = match (&sb.edit, p.width()) {
                (Some(text), _) => format!("▸{}:={text}_", p.name),
                (None, 1) => format!("▸{}={}", p.name, bits[0].to_char()),
                (None, _) => format!(
                    "▸{}[{}]={}",
                    p.name,
                    p.index_of(sb.bit),
                    bits[sb.bit].to_char()
                ),
            };
            put(
                &mut cells,
                &label,
                Style::new().fg(ACCENT).add_modifier(Modifier::BOLD),
            );
            keep = (start, cells.len());
            if sb.edit.is_none() && p.width() > 1 {
                put(&mut cells, " ", plain);
                for (k, b) in bits.iter().enumerate().rev() {
                    let st = if k == sb.bit {
                        plain.add_modifier(Modifier::REVERSED)
                    } else {
                        bit_style(*b)
                    };
                    cells.push((b.to_char(), st));
                }
            }
            put(&mut cells, "  ", plain);
        }
        let w = usize::from(row.width);
        let offset = keep.1.saturating_sub(w).min(keep.0);
        let spans = cells
            .iter()
            .skip(offset)
            .take(w)
            .map(|(c, st)| Span::styled(c.to_string(), *st));
        frame.render_widget(Paragraph::new(Line::from(spans.collect::<Vec<_>>())), row);
    }
}

fn bit_style(b: Bit4) -> Style {
    match b {
        Bit4::X => Style::new().fg(Color::Red),
        Bit4::Z => Style::new().fg(Color::Yellow),
        _ => Style::new(),
    }
}

/// `text` as `width` bits, LSB first: decimal, or binary or hex after
/// `0b`/`0x` whose digits may be `x`/`z`; a lone `x` or `z` fills every
/// bit. `None` when it is no number or does not fit.
pub(super) fn parse_value(text: &str, width: usize) -> Option<Vec<Bit4>> {
    let t = text.replace('_', "").to_ascii_lowercase();
    let unknown = |c: char| Bit4::from_char(c).filter(|b| !b.is_known());
    if let (Some(fill), 1) = (t.chars().next().and_then(unknown), t.len()) {
        return Some(vec![fill; width]);
    }
    let per = match t.get(..2) {
        Some("0b") if t.len() > 2 => 1,
        Some("0x") if t.len() > 2 => 4,
        _ => 0,
    };
    let mut bits = Vec::new();
    if per == 0 {
        let v: u128 = t.parse().ok()?;
        bits.extend((0..128).map(|i| Bit4::from_bool(v >> i & 1 == 1)));
    } else {
        for c in t[2..].chars().rev() {
            for i in 0..per {
                bits.push(match c.to_digit(1 << per) {
                    Some(d) => Bit4::from_bool(d >> i & 1 == 1),
                    None => unknown(c)?,
                });
            }
        }
    }
    if bits.iter().skip(width).any(|b| *b != Bit4::Zero) {
        return None;
    }
    bits.resize(width, Bit4::Zero);
    Some(bits)
}
