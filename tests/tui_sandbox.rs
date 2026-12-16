//! Phase A2 sandbox in the viewer (`S`): its waveform in place of the
//! `--vcd` one, Compare's Gate link, giving the dump back, the Inspector,
//! the strip's keys and values, the hierarchy, and the trim through keys.

use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use sililand::ir::{Design, DesignRef, HierarchyPath, ModuleId};
use sililand::lab::load_lesson;
use sililand::liberty::parse_liberty_str;
use sililand::render::{SurfaceArg, TerminalCaps};
use sililand::sim::{MAX_SANDBOX_STEPS, TRIM_STEPS};
use sililand::tui::{App, Focus, VcdState};
use sililand::vcd::LogicVal;
use sililand::verilog::parse_verilog_str;

struct H {
    app: App,
    term: Terminal<TestBackend>,
}

impl H {
    fn new(app: App, w: u16, h: u16) -> Self {
        let term = Terminal::new(TestBackend::new(w, h)).unwrap();
        let mut h = Self { app, term };
        h.rows();
        h
    }

    fn lesson(id: u8, w: u16, h: u16) -> Self {
        let loaded = load_lesson(id).unwrap();
        let app = App::from_lab_lesson(loaded, TerminalCaps::default(), SurfaceArg::Auto).unwrap();
        Self::new(app, w, h)
    }

    fn resize(&mut self, w: u16, h: u16) {
        self.term = Terminal::new(TestBackend::new(w, h)).unwrap();
        self.rows();
    }

    fn rows(&mut self) -> Vec<String> {
        self.term.draw(|f| self.app.render(f)).unwrap();
        let buf = self.term.backend().buffer();
        (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect())
            .collect()
    }

    fn screen(&mut self) -> String {
        self.rows().join("\n")
    }

    /// The screen line holding `what`, such as an Inspector pin.
    fn line(&mut self, what: &str) -> String {
        let rows = self.rows();
        let row = rows.iter().find(|r| r.contains(what));
        row.unwrap_or_else(|| panic!("{what}\n{}", rows.join("\n")))
            .clone()
    }

    fn key(&mut self, code: KeyCode) -> bool {
        self.app.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn press(&mut self, c: char) -> bool {
        self.key(KeyCode::Char(c))
    }

    fn type_text(&mut self, text: &str) {
        text.chars().for_each(|c| _ = self.press(c));
    }

    fn focus(&mut self, focus: Focus) {
        for _ in 0..10 {
            if self.app.focus == focus {
                return;
            }
            self.key(KeyCode::Tab);
        }
        panic!("{focus:?} is not in the Tab order");
    }

    fn vcd(&self) -> &VcdState {
        self.app.vcd().expect("a waveform")
    }

    fn times(&self) -> Vec<u64> {
        self.vcd().data.timestamps().to_vec()
    }

    /// The top-level signal `name` at the cursor.
    fn value(&self, name: &str) -> LogicVal {
        let v = self.vcd();
        let sig = (v.data.signals().iter())
            .find(|s| s.name == name && v.data.scope_path(s.scope()).len() == 1)
            .unwrap_or_else(|| panic!("no signal {name}"));
        v.data.value_at(sig.series, v.cursor_time())
    }

    fn window_holds_cursor(&self) -> bool {
        let v = self.vcd();
        let (start, end, t) = (v.data.start_time(), v.data.end_time(), v.cursor_time());
        start <= v.view_start && v.view_start <= t && t <= v.view_end && v.view_end <= end
    }
}

fn module(design: &Design, name: &str) -> ModuleId {
    design.modules.iter().find(|m| m.name == name).unwrap().id
}

fn zeros(n: usize) -> String {
    "0".repeat(n)
}

#[test]
fn sandbox_vcd_trim_compare_restore_and_input() {
    // Lab 6 at t=0: the dump, the sandbox, then the dump again. The time
    // never moves, and the Inspector still reads each one.
    let mut h = H::lesson(6, 160, 50);
    let dump = (h.times(), h.vcd().data.signals().len());
    let top = h.app.module_id();
    let reg = (h.app.module().instances.iter())
        .find(|i| i.name == "u_rf/U_REG_0")
        .unwrap()
        .id;
    h.app.goto(
        HierarchyPath::default(),
        Some(DesignRef::Instance(top, reg)),
    );
    assert!(
        !h.line("1'b1").contains("1'b1 ="),
        "a dump never drives a constant"
    );
    h.press('S');
    assert_eq!(h.app.focus, Focus::Sandbox);
    assert_eq!(h.times(), [0]);
    let pin = h.line("1'b1");
    assert!(pin.contains("1'b1 =1"), "{pin}");
    assert!(h.screen().contains("┌ Sandbox"));

    // S, X, a resize and S again: the dump is back, the cut line in front.
    h.focus(Focus::Canvas);
    h.press('X');
    assert_eq!(h.app.focus, Focus::CrossSection);
    h.resize(120, 40);
    h.press('S');
    assert_eq!((h.times(), h.vcd().data.signals().len()), dump);
    assert_eq!(h.app.focus, Focus::CrossSection);
    assert!(!h.screen().contains("┌ Sandbox"));
    assert!(!h.line("1'b1").contains('='));

    // Lab 2: the sandbox runs the Gate netlist and links only it, whichever
    // pane has focus; showing the RTL alone stops it.
    let mut h = H::lesson(2, 160, 50);
    assert!(h.app.vcd().is_none());
    h.press('S');
    let gate_only = |h: &H| {
        let v = h.vcd();
        v.rtl_link.matched.is_empty() && !v.gate_link.matched.is_empty() && v.active_is_gate
    };
    assert!(gate_only(&h));
    h.focus(Focus::Canvas);
    assert!(gate_only(&h));
    h.press('v');
    assert!(gate_only(&h), "the Gate alone keeps it");
    h.press('v');
    assert!(h.app.vcd().is_none(), "the RTL alone stops it");

    // Lab 3: a step after rewinding, and one while playing, land after the
    // last step with the cursor on them, a zoomed window following.
    let mut h = H::lesson(3, 160, 50);
    h.press('S');
    h.press('.');
    h.press('.');
    assert_eq!(h.times(), [0, 5, 10, 15, 20]);
    h.press(',');
    h.press(',');
    assert_eq!(h.vcd().cursor_idx, 2);
    h.press('.');
    assert_eq!((h.times().len(), h.vcd().cursor_idx), (7, 6));
    h.focus(Focus::Waveform);
    h.press('+');
    h.press('+');
    h.press(' ');
    assert!(h.app.vcd_playing());
    h.press('.');
    assert_eq!(h.vcd().cursor_idx, 8);
    assert!(h.window_holds_cursor());

    // The trim: 2,047 and 2,048 timestamps stay; the 2,049th drops the
    // oldest 1,024, and VDD keeps its value from the first kept one.
    h.focus(Focus::Sandbox);
    while h.times().len() < MAX_SANDBOX_STEPS - 1 {
        h.press('.');
    }
    assert_eq!(h.times().len(), 2_047);
    h.press('j');
    h.press(' ');
    assert_eq!(h.times().len(), MAX_SANDBOX_STEPS);
    let keep = h.times()[TRIM_STEPS];
    h.press(' ');
    let times = h.times();
    assert_eq!(
        (times.len(), times[0]),
        (MAX_SANDBOX_STEPS + 1 - TRIM_STEPS, keep)
    );
    assert_eq!(h.vcd().cursor_idx, times.len() - 1);
    assert_eq!(h.value("VDD"), LogicVal::scalar('1'));
    assert!(h.window_holds_cursor());
}

#[test]
fn sandbox_strip_takes_wide_values_and_keeps_typed_keys() {
    let src = "module wide(input [64:0] a, output [64:0] y);\n  assign y = a;\nendmodule\n";
    let mut h = H::new(
        App::new(parse_verilog_str(src, "wide.v", None).unwrap()),
        160,
        50,
    );
    let layer = |h: &H| h.app.pane(false).scene.layers[0].visible;
    let shown = layer(&h);
    h.press('S');
    assert_eq!(h.app.focus, Focus::Sandbox);
    h.key(KeyCode::Tab);
    assert_eq!(h.app.focus, Focus::Waveform);
    h.key(KeyCode::BackTab);
    h.key(KeyCode::BackTab);
    assert_eq!(h.app.focus, Focus::Inspector);
    h.key(KeyCode::Tab);

    // Typing `0x10` neither toggles layer 1 nor steps; Esc drops it.
    h.key(KeyCode::Enter);
    h.type_text("0x10");
    assert_eq!(layer(&h), shown);
    assert!(h.screen().contains("a:=0x10_"));
    h.key(KeyCode::Esc);
    assert_eq!(h.times(), [0]);
    assert_eq!(h.value("y"), LogicVal::from_bits(&zeros(65), 65));

    // All 65 bits, and a value too wide for them changes nothing.
    h.key(KeyCode::Enter);
    h.type_text(&format!("0b1{}", zeros(64)));
    h.key(KeyCode::Enter);
    let top_bit = LogicVal::from_bits(&format!("1{}", zeros(64)), 65);
    assert_eq!((h.times(), h.value("y")), (vec![0, 10], top_bit.clone()));
    h.key(KeyCode::Enter);
    h.type_text(&format!("0b1{}", zeros(65)));
    h.key(KeyCode::Enter);
    assert!(
        h.app.status.contains("not a 65-bit value"),
        "{}",
        h.app.status
    );
    assert_eq!((h.times(), h.value("y")), (vec![0, 10], top_bit));

    // Bit 64 by its declared index, still in view on 80 columns.
    for _ in 0..70 {
        h.press('h');
    }
    assert!(h.screen().contains("▸a[64]=1"));
    h.resize(80, 24);
    assert!(h.screen().contains("▸a[64]=1"));
    h.press('x');
    assert!(h.screen().contains("▸a[64]=x"));

    // A circuit with no inputs: `.` still steps and TIEH drives 1.
    let lib = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/fixtures/synopsys/mini_stdcell.lib"
    ))
    .unwrap();
    let lib = Arc::new(parse_liberty_str(&lib, "mini_stdcell.lib").unwrap());
    let src = "module tie(output y);\n  TIEH_X1 u0 (.Y(y));\nendmodule\n";
    let design = parse_verilog_str(src, "tie.v", Some(lib)).unwrap();
    let mut h = H::new(App::new(design), 120, 40);
    h.press('S');
    assert!(h.screen().contains("no inputs"));
    h.press('.');
    assert_eq!(
        (h.times(), h.value("y")),
        (vec![0, 10], LogicVal::scalar('1'))
    );
}

#[test]
fn sandbox_follows_the_hierarchy_and_canvas_inputs_without_resetting() {
    let src = "module inv(input a, output y);\n  assign y = ~a;\nendmodule\n\
               module two(input a, output y0, output y1);\n  wire m;\n\
               inv u0 (.a(a), .y(m));\n  inv u1 (.a(m), .y(y1));\n\
               assign y0 = m;\nendmodule\n";
    let design = parse_verilog_str(src, "two.v", None).unwrap();
    let (top, inv) = (module(&design, "two"), module(&design, "inv"));
    let inst = |name: &str| {
        let m = design.module(top);
        m.instances.iter().find(|i| i.name == name).unwrap().id
    };
    let (u0, u1) = (inst("u0"), inst("u1"));
    let (a, y) = (
        design.module(top).find_port("a").unwrap(),
        design.module(inv).find_net("y").unwrap(),
    );
    let mut h = H::new(App::new(design), 160, 50);
    h.press('S');
    h.press(' ');
    assert_eq!(
        (h.times(), h.value("y1")),
        (vec![0, 10], LogicVal::scalar('1'))
    );

    // Each instance has its own values; going down and up keeps the run.
    let inv_y = |h: &mut H, path: Vec<_>| {
        h.app.goto(HierarchyPath(path), None);
        let v = h.vcd();
        let series = v.rtl_link.series_for(DesignRef::Net(inv, y)).unwrap();
        v.data.value_at(series, v.cursor_time())
    };
    assert_eq!(inv_y(&mut h, vec![u0]), LogicVal::scalar('0'));
    assert_eq!(inv_y(&mut h, vec![u1]), LogicVal::scalar('1'));
    h.key(KeyCode::Char('u'));
    assert_eq!(h.times(), [0, 10]);

    // On the canvas, `0` sets the selected top input; with nothing
    // selected, `1` stays the layer key.
    h.focus(Focus::Canvas);
    h.app
        .goto(HierarchyPath::default(), Some(DesignRef::Port(top, a)));
    h.press('0');
    assert_eq!(
        (h.times(), h.value("y1")),
        (vec![0, 10, 20], LogicVal::scalar('0'))
    );
    h.key(KeyCode::Esc);
    h.press('1');
    assert_eq!(h.times(), [0, 10, 20]);
}
