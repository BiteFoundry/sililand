//! Track L2-C: the docked VCD waveform panel, its keys and mouse, Compare's
//! two links to one VCD, the Inspector's live values, independent playback
//! ticks, the \`[VCD: ...]\` badge and the \`--vcd\` / \`--vcd-time\` CLI, on
//! synthetic \`VcdData\` given to \`App::set_vcd\` / \`ViewerOptions::vcd\`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;
use ratatui::style::Color;
use sililand::ir::{Design, DesignRef, ModuleId};
use sililand::phys::load_spef;
use sililand::scene::LayerId;
use sililand::sta::StaBundle;
use sililand::tui::{App, Focus, LoadConfig, VCD_PLAY_MS, VcdState, ViewMode, ViewerOptions};
use sililand::vcd::{LogicVal, SignalSeries, SignalSeriesId, VcdData, VcdDesignLink, VcdSignal};

const ALU_RTL: &str = "fixtures/verilog/02_alu_hier.v";
const ALU_VG: &str = "fixtures/synopsys/alu_syn.vg";
const MINI_LIB: &str = "fixtures/synopsys/mini_stdcell.lib";
const ALU_DEF: &str = "fixtures/layout/alu_sky130.def";
const TOP: &[&str] = &["alu_top"];

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)
}

fn load(paths: &[&str], lib: &[&str]) -> Design {
    LoadConfig {
        paths: paths.iter().map(|p| fixture(p)).collect(),
        lib: lib.iter().map(|p| fixture(p)).collect(),
        ..LoadConfig::default()
    }
    .load()
    .unwrap()
}

/// One VCD signal: its scope, name, width and \`(tick, value)\` changes.
struct Sig {
    scope: Vec<&'static str>,
    name: &'static str,
    width: u32,
    changes: Vec<(u64, LogicVal)>,
}

fn bits(scope: &[&'static str], name: &'static str, changes: &[(u64, &str)]) -> Sig {
    Sig {
        scope: scope.to_vec(),
        name,
        width: 1,
        changes: changes
            .iter()
            .map(|&(t, b)| (t, LogicVal::scalar(b.chars().next().unwrap())))
            .collect(),
    }
}

/// A 32-bit signal; \`None\` is all X.
fn word(scope: &[&'static str], name: &'static str, changes: &[(u64, Option<u64>)]) -> Sig {
    let val = |v: Option<u64>| {
        v.map_or_else(
            || LogicVal::x(32),
            |v| LogicVal::from_bits(&format!("{v:b}"), 32),
        )
    };
    Sig {
        scope: scope.to_vec(),
        name,
        width: 32,
        changes: changes.iter().map(|&(t, v)| (t, val(v))).collect(),
    }
}

/// A VCD in ns of \`sigs\`, with a timestamp at every change.
fn vcd(sigs: Vec<Sig>) -> VcdData {
    let mut data = VcdData {
        timescale_unit: "ns".into(),
        ..VcdData::default()
    };
    for (i, s) in sigs.into_iter().enumerate() {
        data.timestamps.extend(s.changes.iter().map(|c| c.0));
        data.signals.push(VcdSignal {
            scope: s.scope.iter().map(|&n| n.into()).collect(),
            name: s.name.into(),
            bit_range: (s.width > 1).then(|| format!("[{}:0]", s.width - 1).into()),
            width: s.width,
            series: SignalSeriesId(i as u32),
        });
        data.series.push(SignalSeries {
            changes: s.changes,
            width: s.width,
        });
    }
    data.timestamps.sort_unstable();
    data.timestamps.dedup();
    data
}

/// The ALU's signals over 0..=2000 ns: \`clk\` every 100 ns, \`zero_flag\` X
/// then 0, 1, 0, a 1 ns pulse on \`reg_we\`, \`instr\` X then two words,
/// \`op_a\` 0xA then 0xB, the Gate's escaped \`u_rf/regs[0][0]\`, \`result_out\`.
fn alu_signals() -> Vec<Sig> {
    let clk: Vec<(u64, &str)> = (0..=20)
        .map(|i| (i * 100, if i % 2 == 0 { "0" } else { "1" }))
        .collect();
    vec![
        bits(TOP, "clk", &clk),
        bits(
            TOP,
            "zero_flag",
            &[(0, "x"), (400, "0"), (1000, "1"), (1800, "0")],
        ),
        bits(TOP, "reg_we", &[(0, "0"), (1500, "1"), (1501, "0")]),
        word(
            TOP,
            "instr",
            &[(0, None), (200, Some(0x1000_0001)), (1200, Some(0xA))],
        ),
        word(TOP, "op_a", &[(0, Some(0xA)), (1100, Some(0xB))]),
        bits(TOP, "u_rf/regs[0][0]", &[(0, "1"), (700, "0")]),
        word(TOP, "result_out", &[(0, Some(0x2A))]),
    ]
}

fn alu_vcd() -> VcdData {
    vcd(alu_signals())
}

fn row_of(link: &VcdDesignLink, name: &str) -> usize {
    (link.matched.iter())
        .position(|m| m.display_name == name)
        .unwrap_or_else(|| panic!("{name} not matched"))
}

fn instance(design: &Design, m: ModuleId, name: &str) -> DesignRef {
    let inst = (design.module(m).instances.iter())
        .find(|i| i.name == name)
        .unwrap_or_else(|| panic!("no instance {name}"));
    DesignRef::Instance(m, inst.id)
}

struct Harness {
    app: App,
    term: Terminal<TestBackend>,
}

impl Harness {
    fn new(app: App, w: u16, h: u16) -> Self {
        let mut h = Self {
            app,
            term: Terminal::new(TestBackend::new(w, h)).unwrap(),
        };
        h.draw();
        h
    }

    /// The RTL ALU with \`vcd\`, as \`--vcd\` opens it.
    fn rtl(vcd: VcdData, w: u16, h: u16) -> Self {
        let mut app = App::new(load(&[ALU_RTL], &[]));
        app.apply_options(ViewerOptions {
            vcd: Some(vcd),
            ..ViewerOptions::default()
        });
        Self::new(app, w, h)
    }

    /// The RTL ALU beside its gate-level netlist, both reading \`vcd\`.
    fn compare(vcd: VcdData, w: u16, h: u16) -> Self {
        let gate = load(&[ALU_VG], &[MINI_LIB]);
        let top = gate.primary_top().unwrap();
        let mut app = App::new(load(&[ALU_RTL], &[]));
        app.apply_options(ViewerOptions {
            compare: Some((gate, top)),
            vcd: Some(vcd),
            ..ViewerOptions::default()
        });
        Self::new(app, w, h)
    }

    fn resize(&mut self, w: u16, h: u16) {
        self.term = Terminal::new(TestBackend::new(w, h)).unwrap();
        self.draw();
    }

    fn draw(&mut self) -> Vec<String> {
        let app = &mut self.app;
        self.term.draw(|f| app.render(f)).unwrap();
        let buf = self.term.backend().buffer();
        (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect())
            .collect()
    }

    fn key(&mut self, code: KeyCode) -> bool {
        let used = self.app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        self.draw();
        used
    }

    fn press(&mut self, c: char) -> bool {
        self.key(KeyCode::Char(c))
    }

    fn hold(&mut self, c: char) -> bool {
        self.app.handle_key(KeyEvent::new_with_kind(
            KeyCode::Char(c),
            KeyModifiers::NONE,
            KeyEventKind::Repeat,
        ))
    }

    fn mouse(&mut self, kind: MouseEventKind, (column, row): (u16, u16)) -> bool {
        let used = self.app.handle_mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        });
        self.draw();
        used
    }

    fn click(&mut self, at: (u16, u16)) {
        self.mouse(MouseEventKind::Down(MouseButton::Left), at);
        self.mouse(MouseEventKind::Up(MouseButton::Left), at);
    }

    /// Clicks the middle of the block of \`r\` on a pane.
    fn click_block(&mut self, right: bool, r: DesignRef) {
        let pane = self.app.pane(right);
        let item = (pane.scene.items.iter())
            .find(|i| i.design_ref == Some(r) && i.layer == LayerId::BLOCKS)
            .unwrap_or_else(|| panic!("no block of {r:?}"));
        let (sx, sy) = pane.camera.world_to_screen(item.bounds().center());
        let c = if right {
            self.app.right_canvas()
        } else {
            self.app.canvas()
        };
        self.click((c.x + sx as u16, c.y + sy as u16));
        assert_eq!(self.app.selected, Some(r), "click on {r:?}");
    }

    /// Tabs to \`focus\`, which must be in the Tab order.
    fn focus(&mut self, focus: Focus) {
        for _ in 0..8 {
            if self.app.focus == focus {
                return;
            }
            self.key(KeyCode::Tab);
        }
        panic!("{focus:?} is not in the Tab order");
    }

    fn vcd(&self) -> &VcdState {
        self.app.vcd().unwrap()
    }

    /// Text and colours of \`width\` cells from \`(x, y)\`.
    fn cells(&self, x: u16, y: u16, width: u16) -> (String, Vec<Color>) {
        let buf = self.term.backend().buffer();
        (x..x + width)
            .map(|x| (buf[(x, y)].symbol(), buf[(x, y)].fg))
            .fold((String::new(), Vec::new()), |(mut s, mut c), (sym, fg)| {
                s.push_str(sym);
                c.push(fg);
                (s, c)
            })
    }

    /// The track of the panel's row \`row\`.
    fn track(&self, row: usize) -> String {
        let t = self.vcd().track_area;
        self.cells(t.x, t.y + row as u16, t.width).0
    }

    /// The signal column of the panel's row \`row\`.
    fn label(&self, row: usize) -> String {
        let (a, t) = (self.vcd().area, self.vcd().track_area);
        self.cells(a.x + 1, t.y + row as u16, t.x - a.x - 1).0
    }

    /// The Inspector's rows inside its border, in the last 36 columns.
    fn inspector(&mut self) -> Vec<String> {
        let rows = self.draw();
        let title = rows.iter().position(|r| r.contains(" Inspector ")).unwrap();
        rows[title + 1..]
            .iter()
            .map(|r| {
                r.chars()
                    .rev()
                    .skip(1)
                    .take(34)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect::<String>()
            })
            .take_while(|r| !r.contains('─') || r.contains(" ─ "))
            .collect()
    }
}

#[test]
fn the_panel_docks_under_the_canvases_by_height_and_w_and_shrinking_give_focus_back() {
    let mut h = Harness::rtl(alu_vcd(), 120, 24);
    // main.height 9 / 10 / 22 / 48: no panel, then 6, 6 and 12 rows.
    for (rows, dock, canvas) in [(11, 0, 7), (12, 6, 2), (24, 6, 14), (50, 12, 34)] {
        h.resize(120, rows);
        assert_eq!(h.vcd().area.height, dock, "{rows} rows");
        assert_eq!(h.app.canvas().height, canvas, "{rows} rows");
        if dock == 0 {
            assert_eq!(h.vcd().track_area, Rect::default());
        } else {
            assert_eq!(
                h.vcd().area.bottom() + 1,
                rows,
                "right above the status line"
            );
        }
    }

    h.resize(120, 24);
    h.focus(Focus::Waveform);
    // Shrunk below 10 rows, the panel leaves the Tab order and gives focus back.
    h.resize(120, 11);
    assert_eq!(h.app.focus, Focus::Canvas);
    assert_eq!(h.vcd().area, Rect::default());
    for _ in 0..6 {
        h.key(KeyCode::Tab);
        assert_ne!(h.app.focus, Focus::Waveform);
    }
    assert!(h.vcd().visible, "the panel shows again with room");

    h.resize(120, 24);
    h.focus(Focus::Waveform);
    assert!(h.press('W'));
    assert!(!h.vcd().visible && h.vcd().area.is_empty());
    assert_eq!(h.app.focus, Focus::Canvas);
    assert_eq!(h.app.canvas().height, 20);
    assert_eq!(h.app.status, "Waveform panel: hidden");
    assert!(!h.hold('W'), "a held W does not toggle");
    assert!(!h.vcd().visible);
    h.press('W');
    assert_eq!(h.vcd().area.height, 6);

    // Without a VCD, W is unbound and nothing docks.
    let mut plain = Harness::new(App::new(load(&[ALU_RTL], &[])), 120, 24);
    assert!(!plain.press('W'));
    assert_eq!(plain.app.canvas().height, 20);
    assert!(!plain.draw().join("\n").contains(" Wave "));
}

#[test]
fn tracks_draw_levels_edges_x_pulses_buses_and_the_cursor() {
    let mut h = Harness::rtl(alu_vcd(), 120, 40);
    let link = h.vcd().rtl_link.clone();
    let (area, track) = (h.vcd().area, h.vcd().track_area);
    let title = h.cells(area.x, area.y, area.width).0;
    assert!(title.contains(" Wave 0 ns ‖ / 2000 ns ["), "{title}");

    let zero = h.track(row_of(&link, "zero_flag"));
    let (_, colors) = h.cells(
        track.x,
        track.y + row_of(&link, "zero_flag") as u16,
        track.width,
    );
    assert!(
        zero.starts_with('▒') && colors[0] == Color::Rgb(248, 113, 113),
        "{zero}"
    );
    for c in ['▁', '╱', '‾', '╲'] {
        assert!(zero.contains(c), "{c} in {zero}");
    }
    let clk = h.track(row_of(&link, "clk"));
    assert!(clk.contains('╱') && clk.contains('╲'), "{clk}");
    // A 1 ns pulse inside one column still shows.
    let pulse = h.track(row_of(&link, "reg_we"));
    assert!(pulse.contains('╳') && !pulse.contains('‾'), "{pulse}");
    let bus = h.track(row_of(&link, "instr"));
    assert!(bus.contains("╡ 0x10000001 ╞") && bus.contains('╳'), "{bus}");

    // Names with their value at the cursor.
    let label = h.label(row_of(&link, "result_out"));
    assert!(
        label.starts_with("result_out") && label.trim_end().ends_with("0x2A"),
        "{label}"
    );
    assert!(h.label(row_of(&link, "instr")).trim_end().ends_with('X'));
    // The cursor's column, marked on the border.
    let buf = h.term.backend().buffer();
    assert_eq!(buf[(track.x, area.bottom() - 1)].symbol(), "▲");
    assert_eq!(buf[(track.x, track.y)].bg, Color::Rgb(55, 65, 81));

    // 80 columns keep the time and play state at the front of the title.
    h.resize(80, 24);
    let a = h.vcd().area;
    let title = h.cells(a.x, a.y, a.width).0;
    assert!(title.contains("Wave 0 ns ‖"), "{title}");
}

#[test]
fn waveform_keys_step_zoom_fit_play_and_rewind_with_the_cursor_in_view() {
    let mut h = Harness::rtl(alu_vcd(), 120, 40);
    let last = h.vcd().data.timestamps.len() - 1;
    h.focus(Focus::Waveform);
    let camera = h.app.left.camera;
    h.press('l');
    assert_eq!(h.vcd().cursor_idx, 1);
    h.press('L');
    assert_eq!(h.vcd().cursor_idx, 11);
    h.press('H');
    h.press('h');
    assert_eq!(h.vcd().cursor_idx, 0);
    assert_eq!(h.app.left.camera, camera, "stepping keeps the camera");

    h.press('+');
    h.press('=');
    assert_eq!((h.vcd().view_start, h.vcd().view_end), (0, 500));
    // Steps past the window slide it at the same zoom.
    for _ in 0..12 {
        h.press('l');
    }
    let (t, v) = (h.vcd().cursor_time(), h.vcd());
    assert!(
        v.view_start <= t && t <= v.view_end && v.view_end - v.view_start == 500,
        "{t}"
    );
    h.press('-');
    h.press('-');
    h.press('-');
    assert_eq!(
        (h.vcd().view_start, h.vcd().view_end),
        (0, 2000),
        "out to the whole VCD"
    );
    h.press('+');
    h.press('f');
    assert_eq!((h.vcd().view_start, h.vcd().view_end), (0, 2000));

    // , and ; step anywhere, and repeat while held.
    h.key(KeyCode::Esc);
    h.focus(Focus::Canvas);
    h.press(';');
    assert!(h.hold(';'));
    assert_eq!(h.vcd().cursor_idx, 14);
    h.press(',');
    assert_eq!(h.vcd().cursor_idx, 13);

    h.focus(Focus::Waveform);
    h.press(' ');
    assert!(h.vcd().playing);
    assert!(h.draw()[0].contains("[VCD: "));
    assert!(!h.hold(' '), "a held Space does not toggle");
    h.press('r');
    assert!(!h.vcd().playing && h.vcd().cursor_idx == 0);
    h.press('L');
    h.press('L');
    h.press('L');
    assert_eq!(h.vcd().cursor_idx, last);
    h.press(' ');
    assert!(
        h.vcd().playing && h.vcd().cursor_idx == 0,
        "Space at the end replays"
    );
}

#[test]
fn one_timestamp_or_none_stays_paused_and_safe() {
    let one = vcd(vec![bits(TOP, "clk", &[(5, "1")])]);
    for data in [one, VcdData::default()] {
        let mut h = Harness::rtl(data, 120, 40);
        h.focus(Focus::Waveform);
        for c in [' ', 'r', '+', '-', 'f', 'l', 'h', ';', ','] {
            h.press(c);
        }
        assert!(!h.vcd().playing && h.vcd().cursor_idx == 0);
        let t = h.vcd().track_area;
        if !t.is_empty() {
            h.click((t.x + t.width - 1, t.y));
            assert_eq!(h.vcd().cursor_idx, 0);
        }
        assert!(!h.app.needs_tick());
    }
    let mut h = Harness::rtl(VcdData::default(), 120, 40);
    let screen = h.draw().join("\n");
    assert!(
        screen.contains("No VCD signals matched this module"),
        "{screen}"
    );
}

#[test]
fn panel_presses_select_rows_and_seek_without_a_canvas_drag() {
    let mut h = Harness::rtl(alu_vcd(), 120, 40);
    let link = h.vcd().rtl_link.clone();
    let (area, track) = (h.vcd().area, h.vcd().track_area);
    let camera = h.app.left.camera;
    let row = row_of(&link, "instr");
    let at = (area.x + 2, track.y + row as u16);
    h.mouse(MouseEventKind::Down(MouseButton::Left), at);
    assert_eq!(h.app.focus, Focus::Waveform);
    assert_eq!(h.app.selected, Some(link.matched[row].design_ref));
    assert_eq!(h.vcd().signal_cursor, row);
    // The press started no drag of the canvas.
    assert!(!h.mouse(
        MouseEventKind::Drag(MouseButton::Left),
        (at.0 + 20, at.1 - 10)
    ));
    h.mouse(
        MouseEventKind::Up(MouseButton::Left),
        (at.0 + 20, at.1 - 10),
    );
    assert_eq!(h.app.left.camera, camera);

    // A track press seeks to the timestamp under it.
    h.click((track.x + track.width - 1, track.y + 1));
    assert_eq!(h.vcd().cursor_idx, h.vcd().data.timestamps.len() - 1);
    h.click((track.x, track.y));
    assert_eq!(h.vcd().cursor_idx, 0);
    assert_eq!(h.app.selected, Some(link.matched[0].design_ref));
    // The border and empty rows keep the selection and time.
    h.click((track.x + 5, area.y));
    h.click((track.x + 5, area.bottom() - 1));
    assert_eq!(
        (h.app.selected, h.vcd().cursor_idx),
        (Some(link.matched[0].design_ref), 0)
    );

    // j / k select through L1's selection, and the row follows other selections.
    h.press('j');
    assert_eq!(h.app.selected, Some(link.matched[1].design_ref));
    h.key(KeyCode::Esc);
    h.focus(Focus::Canvas);
    h.press('n');
    let sel = h.app.selected.unwrap();
    if let Some(i) = link.index_of(sel) {
        assert_eq!(h.vcd().signal_cursor, i);
    }
}

#[test]
fn compare_keeps_one_vcd_with_a_link_per_design_and_exports_the_panel_s_side() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("tui_waveform_svg");
    if dir.exists() {
        fs::remove_dir_all(&dir).unwrap();
    }
    fs::create_dir_all(&dir).unwrap();
    let mut h = Harness::compare(alu_vcd(), 240, 60);
    h.app.export_dir = dir.clone();
    assert_eq!(h.app.view_mode(), ViewMode::Split);
    let (rtl, gate) = (h.vcd().rtl_link.clone(), h.vcd().gate_link.clone());
    // The escaped Gate net matches only the Gate netlist.
    row_of(&gate, "u_rf/regs[0][0]");
    assert!(
        rtl.matched
            .iter()
            .all(|m| m.display_name != "u_rf/regs[0][0]")
    );
    for right in [false, true] {
        let layers = &h.app.pane(right).scene.layers;
        assert!(
            layers.iter().any(|l| l.id == LayerId::WAVEFORM),
            "pane {right}"
        );
    }
    let title = |h: &Harness| {
        let a = h.vcd().area;
        h.cells(a.x, a.y, a.width).0
    };
    assert!(!h.vcd().active_is_gate && title(&h).contains("[RTL]"));

    // The right canvas makes the panel list the Gate's signals.
    h.focus(Focus::RightCanvas);
    assert!(h.vcd().active_is_gate && title(&h).contains("[Gate]"));
    h.focus(Focus::Waveform);
    h.press('j');
    let cmp = h.app.compare.as_ref().unwrap();
    assert!(cmp.selected_is_gate);
    assert_eq!(h.app.selected, Some(gate.matched[1].design_ref));
    h.press('e');
    assert!(
        h.app.status.ends_with("alu_top.gate.svg"),
        "{}",
        h.app.status
    );

    h.focus(Focus::Canvas);
    assert!(!h.vcd().active_is_gate);
    // Waveform is last in the Tab order: BackTab skips the right canvas.
    h.key(KeyCode::BackTab);
    assert_eq!(h.app.focus, Focus::Waveform);
    h.press('e');
    assert!(
        h.app.status.ends_with("alu_top.rtl.svg"),
        "{}",
        h.app.status
    );
    assert!(dir.join("alu_top.gate.svg").exists() && dir.join("alu_top.rtl.svg").exists());

    // A step moves the one cursor both schematics show.
    let gens = (
        h.app.left.scene.layers.len(),
        h.app.right.scene.layers.len(),
    );
    h.press('l');
    assert_eq!(h.vcd().cursor_idx, 1);
    assert_eq!(
        gens,
        (
            h.app.left.scene.layers.len(),
            h.app.right.scene.layers.len()
        )
    );

    // v shows the Gate alone, which the panel then lists.
    h.focus(Focus::Canvas);
    h.press('v');
    assert_eq!(h.app.view_mode(), ViewMode::Schematic);
    assert!(h.vcd().active_is_gate);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn layers_keep_rc_clock_waveform_timing_cone_order_and_resync_hidden_wires() {
    let mut h = Harness::rtl(alu_vcd(), 120, 40);
    let ids =
        |h: &Harness| -> Vec<LayerId> { h.app.left.scene.layers.iter().map(|l| l.id).collect() };
    let slot = |h: &Harness| {
        ids(h)
            .iter()
            .position(|&id| id == LayerId::WAVEFORM)
            .unwrap()
    };
    let wave_items = |h: &Harness| {
        (h.app.left.scene.items.iter())
            .filter(|i| i.layer == LayerId::WAVEFORM)
            .count()
    };
    let (at, shown) = (slot(&h), wave_items(&h));

    // A cone goes after the VCD layer.
    h.focus(Focus::Waveform);
    h.press('j');
    h.focus(Focus::Canvas);
    h.press('B');
    let cone = ids(&h).iter().position(|&id| id == LayerId::LOGIC_CONE);
    assert!(cone.is_some_and(|c| c > slot(&h)), "{:?}", ids(&h));
    assert_eq!(slot(&h), at);

    // Hiding ports, wires and buses draws the VCD values again without them.
    let keys: Vec<char> = [LayerId::PORTS, LayerId::WIRES, LayerId::BUSES]
        .iter()
        .map(|id| char::from(b'1' + ids(&h).iter().position(|l| l == id).unwrap() as u8))
        .collect();
    for &k in &keys {
        h.press(k);
        assert_eq!(slot(&h), at, "key {k}");
    }
    assert_eq!(wave_items(&h), 0, "no value is left on a hidden shape");
    for &k in &keys {
        h.press(k);
    }
    assert_eq!(wave_items(&h), shown);

    // The Waveform layer's own key shows and hides the values.
    let k = char::from(b'1' + at as u8);
    h.press(k);
    assert!(!h.vcd().overlay_visible && !h.app.left.scene.layers[at].visible);
    assert_eq!(h.app.status, "Waveform overlay: OFF");
    h.press(k);
    assert!(h.vcd().overlay_visible && h.app.left.scene.layers[at].visible);

    // Without a VCD there is no Waveform layer.
    let plain = Harness::new(App::new(load(&[ALU_RTL], &[])), 120, 40);
    assert!(
        plain
            .app
            .left
            .scene
            .layers
            .iter()
            .all(|l| l.id != LayerId::WAVEFORM)
    );
}

#[test]
fn vcd_and_pnr_playback_tick_on_their_own_intervals() {
    let mut h = Harness::rtl(alu_vcd(), 120, 40);
    let last = h.vcd().data.timestamps.len() - 1;
    assert!(!h.app.needs_tick());
    h.focus(Focus::Waveform);
    h.press(' ');
    assert!(h.app.needs_tick() && !h.app.needs_pnr_flow_tick());
    assert_eq!(h.app.tick_interval(), Duration::from_millis(VCD_PLAY_MS));
    let mut ticks = 0;
    while h.app.needs_tick() {
        assert!(h.app.tick());
        ticks += 1;
    }
    assert_eq!((ticks, h.vcd().cursor_idx), (last, last));

    // P&R plays at its own speed; VCD playback joins without slowing it.
    let mut app = App::new_pnr(load(&[ALU_RTL], &[]), 42, true);
    app.set_vcd(alu_vcd());
    let mut h = Harness::new(app, 120, 40);
    h.app.wait_pnr();
    assert!(h.app.needs_pnr_flow_tick() && !h.app.vcd_playing());
    assert_eq!(h.app.tick_interval(), Duration::from_millis(60));
    h.focus(Focus::Waveform);
    h.press(' ');
    assert!(
        h.app.vcd_playing() && h.app.pnr().unwrap().playing,
        "Space here plays the VCD"
    );
    assert_eq!(h.app.pnr_flow_tick_interval(), Duration::from_millis(60));
    assert_eq!(h.app.tick_interval(), Duration::from_millis(60));
    // One tick advances both, neither cutting the other short.
    let pnr = h.app.pnr_cursor().unwrap();
    assert!(h.app.tick());
    assert_eq!((h.app.pnr_cursor(), h.vcd().cursor_idx), (Some(pnr + 1), 1));
    assert!(h.app.tick_vcd());
    assert_eq!((h.app.pnr_cursor(), h.vcd().cursor_idx), (Some(pnr + 1), 2));

    // Back on the schematic, the paused VCD resumes with Space after P&R.
    h.press(' ');
    h.focus(Focus::Canvas);
    h.press('v');
    h.press('v');
    assert_eq!(h.app.view_mode(), ViewMode::Schematic);
    assert!(!h.app.needs_pnr_flow_tick() && !h.app.vcd_playing());
    h.focus(Focus::Waveform);
    h.press(' ');
    assert!(h.app.vcd_playing());
    assert_eq!(h.app.tick_interval(), Duration::from_millis(VCD_PLAY_MS));
    assert!(h.app.tick());
    assert_eq!(h.vcd().cursor_idx, 3);
}

#[test]
fn the_inspector_reads_pin_bits_escaped_nets_and_dumped_pins_and_keeps_its_scroll() {
    let mut h = Harness::compare(alu_vcd(), 320, 100);
    let cmp = h.app.compare.as_ref().unwrap();
    let (gate, gtop) = (&cmp.design, cmp.top);
    let (u0, u5, reg0) = (
        instance(gate, gtop, "u_dec/U0"),
        instance(gate, gtop, "u_rf/U5"),
        instance(gate, gtop, "u_rf/U_REG_0"),
    );
    let line = |rows: &[String], what: &str| -> String {
        rows.iter()
            .find(|r| r.contains(what))
            .unwrap_or_else(|| panic!("{what}\n{}", rows.join("\n")))
            .trim_end()
            .to_string()
    };

    // instr[28] shows bit 28 of instr: X at 0 ns, 1 at 200 ns.
    h.click_block(true, u0);
    let rows = h.inspector();
    let instr = line(&rows, "instr[28]");
    assert!(instr.contains("instr[28] =X"), "{instr}");
    assert!(!line(&rows, "alu_op[0]").contains('='));
    h.press(';');
    h.press(';');
    assert_eq!(h.vcd().cursor_time(), 200);
    let rows = h.inspector();
    let instr = line(&rows, "instr[28]");
    assert!(instr.contains("instr[28] =1"), "{instr}");

    // op_a[0] of 0xA is 0, never the whole word; the escaped net is read as named.
    h.click_block(true, u5);
    let rows = h.inspector();
    let op_a = line(&rows, "op_a[0]");
    assert!(
        op_a.contains("op_a[0] =0") && !op_a.contains("0xA"),
        "{op_a}"
    );
    let regs = line(&rows, "u_rf/regs[0][0]");
    assert!(regs.contains("u_rf/regs[0][0] =1 Cap "), "{regs}");
    h.click_block(true, reg0);
    let rows = h.inspector();
    assert!(
        !line(&rows, "1'b1").contains('='),
        "a constant has no value"
    );

    // A port reads its value, with the binary of a bus.
    h.focus(Focus::Canvas);
    h.key(KeyCode::BackTab);
    let rtl = h.vcd().rtl_link.clone();
    let row = row_of(&rtl, "instr");
    h.click((h.vcd().area.x + 2, h.vcd().track_area.y + row as u16));
    let rows = h.inspector();
    let joined = rows.iter().map(|r| r.trim()).collect::<Vec<_>>().join(" ");
    assert!(
        joined.contains("Value @ 200 ns: 0x10000001 (32'b0001"),
        "{joined}"
    );

    // A pin dumped in its instance's own scope wins over the parent's net.
    let mut sigs = alu_signals();
    let mut scope: Vec<&'static str> = Vec::new();
    for s in &rtl.target_scope {
        scope.push(Box::leak(s.to_string().into_boxed_str()));
    }
    scope.push("u_alu");
    sigs.push(word(&scope, "a", &[(0, Some(0x5))]));
    h.app.set_vcd(vcd(sigs));
    let u_alu = instance(h.app.design.as_ref().unwrap(), h.app.top, "u_alu");
    h.focus(Focus::Canvas);
    h.click_block(false, u_alu);
    let rows = h.inspector();
    let a = line(&rows, " a ─ op_a");
    assert!(a.ends_with("a ─ op_a =0x5"), "{a}");
    let b = line(&rows, " b ─ op_b");
    assert!(b.ends_with("─ op_b"), "op_b is not in the VCD: {b}");

    // Steps keep the Inspector's place; the line under it shows the new time.
    h.click_block(true, u0);
    h.resize(120, 14);
    h.focus(Focus::Inspector);
    h.press('j');
    h.press('j');
    let before = h.inspector();
    assert!(!before[0].contains("Instance"), "scrolled: {before:?}");
    h.press(',');
    h.press(',');
    let after = h.inspector();
    assert_eq!(before[0], after[0]);
    assert!(
        line(&after, "instr[28]").contains("instr[28] =X"),
        "{after:?}"
    );
}

#[test]
fn the_vcd_badge_follows_the_mode_tag_on_80_columns_with_sta_and_rc() {
    let sta = StaBundle::load(
        Some(&fixture("fixtures/synopsys/alu_timing.rpt")),
        Some(&fixture("fixtures/synopsys/alu.sdc")),
        None,
    )
    .unwrap();
    let mut app = App::new(load(&[ALU_RTL], &[]));
    app.apply_options(ViewerOptions {
        sta: Some(sta),
        spef: Some(load_spef(&fixture("fixtures/synopsys/alu.spef")).unwrap()),
        vcd: Some(alu_vcd()),
        ..ViewerOptions::default()
    });
    let mut h = Harness::new(app, 80, 24);
    let rows = h.draw();
    let top: Vec<char> = rows[0].chars().collect();
    let badge: String = top[24..36].iter().collect();
    assert_eq!(badge, "[VCD: 0 ns] ", "{}", rows[0]);
    let rest: String = top[36..].iter().collect();
    assert!(
        rest.starts_with("[STA: ") || rest.starts_with("[RC: "),
        "{}",
        rows[0]
    );
    assert!(rows[23].contains("W:Wave  ,;:Step"), "{}", rows[23]);
    h.press(';');
    assert!(h.draw()[0].contains("[VCD: 100 ns] "));

    // P&R's legend leaves the VCD hint out.
    h.press('v');
    assert_eq!(h.app.view_mode(), ViewMode::Pnr);
    assert!(!h.draw()[23].contains("W:Wave"));

    let mut plain = Harness::new(App::new(load(&[ALU_RTL], &[])), 80, 24);
    let rows = plain.draw();
    assert!(!rows[0].contains("[VCD:") && !rows[23].contains("W:Wave"));
}

/// A new, empty directory under the test target.
fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("tui_waveform_{name}"));
    if dir.exists() {
        fs::remove_dir_all(&dir).unwrap();
    }
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sililand(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sililand"))
        .args(args)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap()
}

fn refused(args: &[&str]) -> String {
    let out = sililand(args);
    assert!(!out.status.success(), "{args:?} ran");
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn vcd_options_are_refused_where_they_do_not_apply_before_any_output() {
    let dir = tmp("cli");
    let ok = dir.join("ok.vcd");
    fs::write(
        &ok,
        "$timescale 1ns $end\n$scope module alu_top $end\n$var wire 1 ! clk $end\n$upscope $end\n$enddefinitions $end\n#0\n0!\n#5\n1!\n",
    )
    .unwrap();
    let (ok, out) = (ok.to_str().unwrap(), dir.join("out.svg"));
    let out_s = out.to_str().unwrap();

    let err = refused(&["export", ALU_RTL, "-o", out_s, "--vcd-time", "5"]);
    assert!(err.contains("--vcd-time requires --vcd"), "{err}");
    let err = refused(&[
        "export",
        ALU_DEF,
        "-o",
        out_s,
        "--vcd",
        ok,
        "--vcd-time",
        "5",
    ]);
    assert!(
        err.contains("--vcd, --vcd-time do not apply to the layout"),
        "{err}"
    );
    let err = refused(&["export", ALU_RTL, "--mode", "pnr", "-o", out_s, "--vcd", ok]);
    assert!(
        err.contains("--vcd does not apply with --mode pnr"),
        "{err}"
    );
    let def = dir.join("out.def");
    let err = refused(&[
        "export",
        ALU_RTL,
        "--mode",
        "pnr",
        "-o",
        def.to_str().unwrap(),
        "--vcd",
        ok,
    ]);
    assert!(err.contains("--vcd does not apply to DEF output"), "{err}");
    let err = refused(&["layout", ALU_DEF, "--vcd", ok]);
    assert!(err.contains("--vcd does not apply without --rtl"), "{err}");
    let err = refused(&[ALU_DEF, "--vcd", ok]);
    assert!(err.contains("--vcd does not apply to the layout"), "{err}");
    for cmd in ["flow", "pnr"] {
        let err = refused(&[cmd, ALU_RTL, "--vcd", ok]);
        assert!(err.contains("--vcd"), "{cmd}: {err}");
    }
    assert!(!out.exists() && !def.exists());

    // A VCD that cannot be read leaves an earlier SVG as it was.
    fs::write(&out, "kept").unwrap();
    let missing = dir.join("missing.vcd");
    let err = refused(&[
        "export",
        ALU_RTL,
        "-o",
        out_s,
        "--vcd",
        missing.to_str().unwrap(),
    ]);
    assert!(err.contains("missing.vcd"), "{err}");
    assert_eq!(fs::read_to_string(&out).unwrap(), "kept");

    let run = sililand(&[
        "export",
        ALU_RTL,
        "-o",
        out_s,
        "--vcd",
        ok,
        "--vcd-time",
        "5",
    ]);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(
        fs::read_to_string(&out).unwrap().starts_with("<svg")
            || fs::read_to_string(&out).unwrap().starts_with("<?xml")
    );
    fs::remove_dir_all(&dir).unwrap();
}
