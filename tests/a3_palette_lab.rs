//! Phase A3: the command palette (`:` / `Ctrl+P`), lessons 7 and 8 as they first
//! open, directly or from the picker, and the lab missions that check off
//! only when their action really happens.

use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::Modifier;
use sililand::ir::DesignRef;
use sililand::lab::{LAB_LESSONS, load_lesson};
use sililand::phys::PhysRef;
use sililand::render::{SurfaceArg, TerminalCaps};
use sililand::scene::Point;
use sililand::tui::{App, Focus, Modal, ViewMode};
use sililand::vcd::LogicVal;

struct H {
    app: App,
    term: Terminal<TestBackend>,
}

impl H {
    fn lesson(id: u8, w: u16, h: u16) -> Self {
        let loaded = load_lesson(id).unwrap();
        let app = App::from_lab_lesson(loaded, TerminalCaps::default(), SurfaceArg::Auto).unwrap();
        let mut h = Self {
            app,
            term: Terminal::new(TestBackend::new(w, h)).unwrap(),
        };
        h.rows();
        h
    }

    /// Lesson 1, then lesson `id` through the picker.
    fn picked(id: u8, w: u16, h: u16) -> Self {
        let mut h = Self::lesson(1, w, h);
        h.press('M');
        h.press(if id == 10 { '0' } else { char::from(b'0' + id) });
        assert_eq!(h.app.lab_guide.unwrap().id, id);
        h
    }

    fn resize(&mut self, w: u16, h: u16) {
        self.term = Terminal::new(TestBackend::new(w, h)).unwrap();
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

    fn chord(&mut self, code: KeyCode, mods: KeyModifiers) -> bool {
        self.app.handle_key(KeyEvent::new(code, mods))
    }

    fn key(&mut self, code: KeyCode) -> bool {
        self.chord(code, KeyModifiers::NONE)
    }

    fn press(&mut self, c: char) -> bool {
        self.key(KeyCode::Char(c))
    }

    fn ctrl(&mut self, c: char) -> bool {
        self.chord(KeyCode::Char(c), KeyModifiers::CONTROL)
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

    fn click(&mut self, column: u16, row: u16) {
        self.app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row,
            modifiers: KeyModifiers::NONE,
        });
    }

    fn done(&self) -> u8 {
        self.app.lab_missions_done()
    }

    fn palette(&self) -> Option<(String, usize)> {
        match &self.app.modal {
            Some(Modal::CommandPalette { query, cursor }) => Some((query.clone(), *cursor)),
            _ => None,
        }
    }

    /// The palette's border: top and bottom rows, left and right columns.
    fn palette_box(&mut self) -> (usize, usize, usize, usize) {
        let rows = self.rows();
        let top = (rows.iter())
            .position(|r| r.contains(" Command Palette "))
            .unwrap_or_else(|| panic!("no palette\n{}", rows.join("\n")));
        let line: Vec<char> = rows[top].chars().collect();
        let left = line.iter().position(|&c| c == '┌').unwrap();
        let right = left + line[left..].iter().position(|&c| c == '┐').unwrap();
        let bottom = (top + 1..rows.len())
            .find(|&y| rows[y].chars().nth(left) == Some('└'))
            .unwrap();
        (top, bottom, left, right)
    }

    /// The palette's best match, the row under its query.
    fn top_match(&mut self) -> String {
        let (top, ..) = self.palette_box();
        self.rows()[top + 2].clone()
    }

    /// The palette's highlighted row, which must be on screen.
    fn highlighted(&mut self) -> String {
        let (top, bottom, left, right) = self.palette_box();
        let rows = self.rows();
        let buf = self.term.backend().buffer();
        let reversed = |x: usize, y: usize| {
            let cell = &buf[(x as u16, y as u16)];
            cell.modifier.contains(Modifier::REVERSED)
        };
        let y = (top + 2..bottom)
            .find(|&y| (left + 1..right).any(|x| reversed(x, y)))
            .unwrap_or_else(|| panic!("no highlighted row\n{}", rows.join("\n")));
        rows[y].clone()
    }

    /// `query` typed into a fresh palette, then `Enter`.
    fn run(&mut self, query: &str) {
        self.press(':');
        self.type_text(query);
        self.key(KeyCode::Enter);
        assert!(self.app.modal.is_none(), "{query}");
    }

    /// Selects instance `name` of the module shown.
    fn select(&mut self, name: &str) {
        let top = self.app.module_id();
        let inst = (self.app.module().instances.iter())
            .find(|i| i.name == name)
            .unwrap_or_else(|| panic!("no instance {name}"))
            .id;
        let path = self.app.path.clone();
        self.app.goto(path, Some(DesignRef::Instance(top, inst)));
    }

    /// `(Q0, Q1)` of the sandbox's register file at the cursor.
    fn regs(&self) -> (LogicVal, LogicVal) {
        let v = self.app.vcd().expect("the sandbox waveform");
        let at = |name: &str| {
            let sig = (v.data.signals().iter())
                .find(|s| s.name == name)
                .unwrap_or_else(|| panic!("no signal {name}"));
            v.data.value_at(sig.series, v.cursor_time())
        };
        (at("\\u_rf/regs[0][0]"), at("\\u_rf/regs[1][0]"))
    }

    /// Types `hex` into the selected sandbox input, then one clock cycle.
    fn input_and_clock(&mut self, hex: &str) {
        self.key(KeyCode::Enter);
        self.type_text(hex);
        self.key(KeyCode::Enter);
        self.press('.');
    }
}

fn bit(c: char) -> LogicVal {
    LogicVal::scalar(c)
}

#[test]
fn command_palette_input_fuzzy_dispatch_and_scroll() {
    let mut h = H::lesson(5, 120, 40);

    // `:`, Shift+; (Windows' `:`) and Ctrl+P open it empty; Esc closes it.
    // A held Ctrl+P opens nothing.
    let held = KeyEvent::new_with_kind(
        KeyCode::Char('p'),
        KeyModifiers::CONTROL,
        KeyEventKind::Repeat,
    );
    h.app.handle_key(held);
    assert_eq!(h.palette(), None);
    for (code, mods) in [
        (KeyCode::Char(':'), KeyModifiers::NONE),
        (KeyCode::Char(':'), KeyModifiers::SHIFT),
        (KeyCode::Char(';'), KeyModifiers::SHIFT),
        (KeyCode::Char('p'), KeyModifiers::CONTROL),
        (
            KeyCode::Char('P'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        ),
    ] {
        assert!(h.chord(code, mods), "{code:?} {mods:?}");
        assert_eq!(h.palette(), Some((String::new(), 0)), "{code:?} {mods:?}");
        h.key(KeyCode::Esc);
        assert_eq!(h.palette(), None);
    }

    // Every character types, the viewer's keys too; Ctrl+P neither opens
    // it again nor clears it.
    h.press(':');
    h.type_text("jkq: 1");
    assert_eq!(h.palette(), Some(("jkq: 1".into(), 0)));
    assert!(!h.app.quit);
    h.ctrl('p');
    assert_eq!(h.palette(), Some(("jkq: 1".into(), 0)));
    for _ in 0..6 {
        h.key(KeyCode::Backspace);
    }
    assert_eq!(h.palette(), Some((String::new(), 0)));

    // Down / Ctrl+N and Up / Ctrl+P move; typing goes back to the top.
    h.ctrl('n');
    h.key(KeyCode::Down);
    assert_eq!(h.palette(), Some((String::new(), 2)));
    h.key(KeyCode::Up);
    h.ctrl('p');
    h.ctrl('p');
    assert_eq!(h.palette(), Some((String::new(), 0)));
    h.key(KeyCode::Down);
    h.press('d');
    assert_eq!(h.palette(), Some(("d".into(), 0)));
    h.key(KeyCode::Esc);

    // Best matches: what can run here first, a key in its exact case
    // before the same key in the other case, and the state each toggles.
    let top = |h: &mut H, query: &str| {
        h.press(':');
        h.type_text(query);
        let row = h.top_match();
        h.key(KeyCode::Esc);
        row
    };
    for (query, title, badge) in [
        ("xsec", "Toggle Cross-Section Cutline", "[OFF]"),
        ("sixel", "Cycle Render Surface", "[HalfBlock]"),
        ("die", "Toggle Optical Die / CAD", "[Auto]"),
        ("drc", "Toggle DRC Overlay", "[ON]"),
        ("lesson", "Switch Lab Lesson…", "[Lab 5/10]"),
        ("d", "Measure Distance (Ruler)", "[OFF]"),
        ("D", "Toggle Optical Die / CAD", "[Auto]"),
        ("SANDBOX", "Toggle Live Logic Sandbox", "[n/a]"),
    ] {
        let row = top(&mut h, query);
        assert!(row.contains(title) && row.contains(badge), "{query}: {row}");
        assert!(!row.contains("]g") && !row.contains("]D"), "{query}: {row}");
    }
    assert!(top(&mut h, "drc").contains("[Analysis]"));

    // Enter runs the command and closes; one that cannot run here says why.
    assert!(h.app.layout.drc_visible);
    h.run("drc");
    assert!(!h.app.layout.drc_visible);
    h.run("sandbox");
    assert_eq!(
        h.app.status,
        "Toggle Live Logic Sandbox: needs a schematic design"
    );

    // No match: a note, and Enter and Down do nothing.
    h.press(':');
    h.type_text("zzqq");
    assert!(h.screen().contains("No matching command"));
    h.key(KeyCode::Enter);
    h.key(KeyCode::Down);
    assert_eq!(h.palette(), Some(("zzqq".into(), 0)));
    h.key(KeyCode::Esc);

    // 76 x 22 where it fits; the highlighted row stays on screen down to
    // the last command, here and on a small terminal.
    h.press(':');
    let (t, b, l, r) = h.palette_box();
    assert_eq!((r - l + 1, b - t + 1), (76, 22));
    for (w, rows) in [(120, 40), (60, 12)] {
        h.resize(w, rows);
        for _ in 0..60 {
            h.key(KeyCode::Down);
        }
        let row = h.highlighted();
        assert!(row.contains("Step Sandbox Clock"), "{w}x{rows}: {row}");
        assert!(!h.screen().contains("Fit to View"), "{w}x{rows}: scrolled");
        for _ in 0..60 {
            h.ctrl('p');
        }
        assert!(h.highlighted().contains("Fit to View"));
    }
    h.key(KeyCode::Esc);

    // A schematic lesson: the sandbox and the cone lead their queries.
    let mut h7 = H::lesson(7, 120, 40);
    h7.focus(Focus::Canvas);
    let row = top(&mut h7, "sim");
    assert!(
        row.contains("Toggle Live Logic Sandbox") && row.contains("[ON]"),
        "{row}"
    );
    assert!(top(&mut h7, "cone").contains("Fanin Logic Cone"));

    // A value typed into the sandbox keeps `:` and Ctrl+P from the palette.
    h7.focus(Focus::Sandbox);
    h7.key(KeyCode::Enter);
    h7.press(':');
    h7.ctrl('p');
    assert_eq!(h7.palette(), None);
    h7.key(KeyCode::Esc);

    // Plain `;` still steps the waveform and `P` still shows PG pins.
    let mut h6 = H::lesson(6, 120, 40);
    let t0 = h6.app.vcd().unwrap().cursor_time();
    h6.press(';');
    assert!(h6.palette().is_none() && h6.app.vcd().unwrap().cursor_time() > t0);
    h6.press('P');
    assert!(h6.palette().is_none() && h6.app.show_pg);
}

#[test]
fn lab_7_and_8_initial_state_and_direct_vs_picker() {
    let seed = (bit('1'), bit('0'));
    for (how, mut h) in [
        ("lab 7", H::lesson(7, 120, 40)),
        ("M 7", H::picked(7, 120, 40)),
    ] {
        let screen = h.screen();
        assert_eq!(h.app.focus, Focus::Sandbox, "{how}");
        assert!(h.app.vcd().unwrap().visible, "{how}");
        assert!(
            screen.contains("┌ Sandbox") && screen.contains("▸clk=0"),
            "{how}\n{screen}"
        );
        assert!(screen.contains("┌ Sim Wave"), "{how}\n{screen}");
        assert!(screen.contains("Live sim (Q0,Q1)=(1,0)"), "{how}\n{screen}");
        assert!(h.app.status.contains("r restores it"), "{how}");
        assert_eq!(h.regs(), seed, "{how}: the teaching seed");
        assert_eq!(h.done(), 0, "{how}: nothing done yet");

        // OR into Q1: (1, 1); back to the seed; ADD Q0 + Q0 into Q0: (0, 0).
        h.press('j');
        h.input_and_clock("0x20042001");
        assert_eq!(h.regs(), (bit('1'), bit('1')), "{how}");
        h.press('r');
        assert_eq!(h.regs(), seed, "{how}");
        h.input_and_clock("0x00000001");
        assert_eq!(h.regs(), (bit('0'), bit('0')), "{how}");
        assert_eq!(h.done(), 0b0011, "{how}: driven and clocked");
    }

    for (how, mut h) in [
        ("lab 8", H::lesson(8, 160, 50)),
        ("M 8", H::picked(8, 160, 50)),
    ] {
        let screen = h.screen();
        assert_eq!(h.app.focus, Focus::CrossSection, "{how}");
        assert_eq!(h.app.view_mode(), ViewMode::Layout, "{how}");
        assert!(h.app.design.is_none(), "{how}: the layout alone");
        assert_eq!(h.done(), 0, "{how}");
        let cs = h.app.cross_section().unwrap();
        assert_eq!(cs.cursor_t, 5.0 / 6.0);
        let s = cs.section().expect("sliced on the first frame");
        assert_eq!(
            (s.a, s.b),
            (Point::new(56.0, 14.125), Point::new(32.0, 40.375))
        );
        let phys = h.app.layout.phys.as_ref().unwrap();
        let at = |t: f64| {
            let mut out = Vec::new();
            for (layer, spans) in s.stack.iter().zip(&s.spans_by_layer) {
                for sp in spans.iter().filter(|sp| sp.t0 <= t && t <= sp.t1) {
                    let Some(PhysRef::Net(n)) = sp.ref_id else {
                        panic!("{}: {sp:?}", layer.name);
                    };
                    let net = phys.net(n).unwrap().net_name.to_string();
                    out.push((layer.name.to_string(), net));
                }
            }
            out
        };
        let stack =
            |names: [&str; 3], net: &str| names.map(|l| (l.to_string(), net.to_string())).to_vec();
        // A met4 VSS stripe runs above alu_op's via stack.
        let mut want = stack(["met1", "via", "met2"], "alu_op");
        want.push(("met4".into(), "VSS".into()));
        assert_eq!(at(1.0 / 6.0), want);
        assert_eq!(
            at(5.0 / 6.0),
            stack(["met2", "via2", "met3"], r"alu_result\[0\]")
        );

        // The one DRC box crossed is M2.W.1's.
        let drc = h.app.layout.drc.as_ref().unwrap();
        let m2w1 = (drc.violations.iter())
            .find(|v| drc.rules[v.rule_idx].name == "M2.W.1")
            .unwrap()
            .bbox_um;
        assert_eq!(s.drc_spans.len(), 1, "{how}");
        let mid = (s.drc_spans[0].0 + s.drc_spans[0].1) / 2.0;
        let p = Point::new(s.a.x + (s.b.x - s.a.x) * mid, s.a.y + (s.b.y - s.a.y) * mid);
        let e = 1e-6;
        assert!(
            (m2w1.min_x - e..=m2w1.max_x + e).contains(&p.x)
                && (m2w1.min_y - e..=m2w1.max_y + e).contains(&p.y),
            "{how}: {p:?} outside {m2w1:?}"
        );

        // The dock reads alu_result[0] on met3 with its SPEF RC.
        assert!(
            screen.contains(r"met3 (alu_result\[0\]) | ΣR 1120.0Ω C 185.0fF"),
            "{how}\n{screen}"
        );
        assert!(screen.contains("!DRC"), "{how}\n{screen}");

        // A click a sixth along, under the VSS stripe: the cursor's mission.
        let plot = h.app.cross_section().unwrap().plot_area;
        let col = (f64::from(plot.width - 1) / 6.0).round() as u16;
        h.click(plot.x + col, plot.y);
        assert!(h.screen().contains("µm: met4 (VSS)"), "{how}");
        assert_eq!(h.done(), 0b0001, "{how}");
    }
}

/// The dock's layer names of the last frame, top first: the 5 columns left
/// of its stack, not the Inspector's `M1-Via-M2-Via2-M3`.
fn dock_axis(h: &H) -> Vec<String> {
    let plot = h.app.cross_section().unwrap().plot_area;
    let buf = h.term.backend().buffer();
    (plot.y..plot.bottom())
        .map(|y| {
            let name: String = (plot.x - 6..plot.x - 1)
                .map(|x| buf[(x, y)].symbol())
                .collect();
            name.trim_end().to_string()
        })
        .collect()
}

fn scroll_row(h: &H) -> usize {
    h.app.cross_section().unwrap().scroll_row
}

#[test]
fn lab8_dock_opens_on_the_cursor_layers_at_80x24() {
    let (centered, paged) = (
        ["V3", "M3", "V2", "M2", "VIA"],
        ["M3", "V2", "M2", "VIA", "M1"],
    );
    let mut picked = H::picked(8, 80, 24);
    picked.rows();
    for (how, mut h) in [("lab 8", H::lesson(8, 80, 24)), ("M 8", picked)] {
        // met2, via2 and met3 under the cursor, on its first frame.
        assert_eq!(
            (scroll_row(&h), dock_axis(&h)),
            (4, centered.map(String::from).to_vec()),
            "{how}"
        );
        assert_eq!(h.app.focus, Focus::CrossSection, "{how}");
        // Once: PgDn stays where it went.
        h.key(KeyCode::PageDown);
        for _ in 0..2 {
            h.rows();
            assert_eq!(
                (scroll_row(&h), dock_axis(&h)),
                (3, paged.map(String::from).to_vec()),
                "{how}"
            );
        }
    }

    // No room on the first frame: the first dock drawn scrolls instead.
    let mut h = H::lesson(8, 0, 0);
    h.resize(80, 24);
    h.rows();
    assert_eq!(
        (scroll_row(&h), dock_axis(&h)),
        (4, centered.map(String::from).to_vec())
    );
    // The hidden dock gave focus back to the canvas.
    h.focus(Focus::CrossSection);
    h.key(KeyCode::PageDown);
    h.rows();
    assert_eq!(scroll_row(&h), 3);
}

/// The lesson's card on 80 x 24, every mission checked, `M` above the
/// Inspector's bottom.
fn assert_all_checked(h: &mut H) {
    let g = h.app.lab_guide.unwrap();
    h.resize(80, 24);
    let rows = h.rows();
    let screen = rows.join("\n");
    let n = g.missions().len();
    assert_eq!(h.done().count_ones() as usize, n, "lesson {}", g.id);
    assert!(
        screen.contains(&format!("Lab {}/10 [{n}/{n}]", g.id)),
        "{screen}"
    );
    for m in g.missions() {
        let line = format!("[✓] {:<6}{}", m.key_hint, m.label);
        assert!(screen.contains(&line), "lesson {}: {line}\n{screen}", g.id);
    }
    let m = rows
        .iter()
        .position(|r| r.contains("    M     Switch lesson"));
    let bottom = (rows.iter())
        .rposition(|r| r.ends_with('┘') && r.contains("──"))
        .unwrap();
    assert!(m.is_some_and(|y| y < bottom), "lesson {}\n{screen}", g.id);
}

type Step<'a> = (&'a dyn Fn(&mut H), u8);

/// Runs each step, then checks the missions done.
fn steps(h: &mut H, steps: &[Step]) {
    for (i, (act, want)) in steps.iter().enumerate() {
        act(h);
        assert_eq!(h.done(), *want, "step {i}");
    }
}

#[test]
fn lab_missions_reactive_real_actions_and_80x24_fit() {
    // Each lesson opens with nothing checked, auto-activation included.
    for lesson in &LAB_LESSONS {
        let h = H::lesson(lesson.guide.id, 80, 24);
        assert_eq!(h.done(), 0, "lesson {}", lesson.guide.id);
        assert_eq!(lesson.guide.missions().len(), 4);
    }

    // 1: no-ops first: back from the first timestamp, a cone of nothing,
    // the waveform hidden.
    let mut h = H::lesson(1, 120, 40);
    h.press(',');
    h.press('B');
    h.press('W');
    assert_eq!(h.done(), 0);
    steps(
        &mut h,
        &[
            (&|h| _ = h.press('W'), 0b0001),
            (&|h| _ = h.press(';'), 0b0011),
            (&|h| h.select("u_alu"), 0b0011),
            (&|h| _ = h.press('B'), 0b0111),
            (&|h| _ = h.key(KeyCode::Enter), 0b1111),
        ],
    );
    assert_all_checked(&mut h);
    // The same lesson again keeps them; another starts afresh.
    h.press('M');
    h.key(KeyCode::Enter);
    h.press('M');
    h.press('1');
    assert_eq!(h.done(), 0b1111);
    h.press('M');
    h.press('2');
    assert_eq!(h.done(), 0);

    // 2: bits in the lesson's own order: PG pins are its second mission.
    h.resize(120, 40);
    steps(
        &mut h,
        &[
            (&|h| _ = h.press('P'), 0b0010),
            (&|h| _ = h.press('v'), 0b1010),
            (&|h| _ = h.press('n'), 0b1011),
            (&|h| _ = h.press('B'), 0b1111),
        ],
    );
    assert_all_checked(&mut h);

    // 3: PG pins are its fourth; the palette checks one off as its key does.
    let mut h = H::lesson(3, 120, 40);
    steps(
        &mut h,
        &[
            (&|h| _ = h.press('P'), 0b1000),
            (&|h| h.run("next timing path"), 0b1001),
            (&|h| _ = h.press('t'), 0b1011),
            (&|h| _ = h.press('x'), 0b1111),
        ],
    );
    assert_all_checked(&mut h);

    // 4: `c` with nothing selected does nothing.
    let mut h = H::lesson(4, 120, 40);
    h.press('c');
    assert_eq!(h.done(), 0);
    steps(
        &mut h,
        &[
            (&|h| _ = h.press('w'), 0b0001),
            (&|h| h.select("u_alu/u_add/0"), 0b0001),
            (&|h| _ = h.press('c'), 0b0011),
            (&|h| _ = h.press('D'), 0b0111),
            (&|h| _ = h.press('v'), 0b1111),
        ],
    );
    assert_all_checked(&mut h);

    // 5: `>` at full depth does nothing.
    let mut h = H::lesson(5, 120, 40);
    h.press('>');
    assert_eq!(h.done(), 0);
    steps(
        &mut h,
        &[
            (&|h| _ = h.press(')'), 0b0001),
            (&|h| _ = h.press('V'), 0b0011),
            (&|h| _ = h.press('D'), 0b0111),
            (&|h| _ = h.press('<'), 0b1111),
        ],
    );
    assert_all_checked(&mut h);

    // 6.
    let mut h = H::lesson(6, 120, 40);
    steps(
        &mut h,
        &[
            (&|h| _ = h.press(';'), 0b0001),
            (&|h| _ = h.press('}'), 0b0011),
            (&|h| _ = h.press(')'), 0b0111),
            (&|h| _ = h.press('P'), 0b1111),
        ],
    );
    assert_all_checked(&mut h);

    // 7: the sandbox's strip, then the canvas, a cone of nothing first.
    let mut h = H::lesson(7, 120, 40);
    steps(
        &mut h,
        &[
            (&|h| _ = h.press(' '), 0b0001),
            (&|h| _ = h.press('.'), 0b0011),
            (&|h| h.focus(Focus::Canvas), 0b0011),
            (&|h| _ = h.press('F'), 0b0011),
            (&|h| h.select("u_rf/U_REG_0"), 0b0011),
            (&|h| _ = h.press('F'), 0b0111),
            (&|h| _ = h.press('P'), 0b1111),
        ],
    );
    assert_all_checked(&mut h);

    // 8: the cursor by mouse, the line by keys.
    let mut h = H::lesson(8, 120, 40);
    let plot = h.app.cross_section().unwrap().plot_area;
    h.click(plot.x + 1, plot.y);
    assert_eq!(h.done(), 0b0001);
    steps(
        &mut h,
        &[
            (&|h| _ = h.press('j'), 0b0011),
            (&|h| _ = h.press('r'), 0b0111),
            (&|h| _ = h.press('w'), 0b1111),
        ],
    );
    assert_all_checked(&mut h);

    // 9: `u` at the top goes nowhere; a search closed unused still counts.
    let mut h = H::lesson(9, 120, 40);
    h.press('u');
    assert_eq!(h.done(), 0);
    steps(
        &mut h,
        &[
            (&|h| h.select("u_core"), 0b0000),
            (&|h| _ = h.key(KeyCode::Enter), 0b0001),
            (&|h| _ = h.press('u'), 0b0011),
            (&|h| _ = h.press('/'), 0b0111),
            (&|h| _ = h.key(KeyCode::Esc), 0b0111),
            (&|h| _ = h.press('B'), 0b1111),
        ],
    );
    assert_all_checked(&mut h);

    // 10: the run played to its last frame, where `.` shows nothing new;
    // Space replays it from the first, then `.` steps.
    let mut h = H::lesson(10, 120, 40);
    h.app.wait_pnr();
    while h.app.needs_tick() {
        h.app.tick();
    }
    steps(
        &mut h,
        &[
            (&|h| _ = h.press('.'), 0b0000),
            (&|h| _ = h.press(' '), 0b0001),
            (&|h| _ = h.press('.'), 0b0011),
            (&|h| _ = h.press('t'), 0b0111),
            (&|h| _ = h.press('v'), 0b1111),
        ],
    );
    assert_eq!(h.app.pnr_cursor(), Some(1));
    assert_all_checked(&mut h);
    // Space on the first frame pauses the run, and counts too.
    let mut h = H::lesson(10, 120, 40);
    assert!(h.app.pnr().unwrap().playing);
    h.press(' ');
    assert!(!h.app.pnr().unwrap().playing);
    assert_eq!(h.done(), 0b0001);
}

#[test]
fn command_palette_renders_safely_on_zero_height_list() {
    let mut h = H::lesson(1, 80, 24);
    h.app.modal = Some(Modal::CommandPalette {
        query: String::new(),
        cursor: 999,
    });
    h.rows();
    h.resize(80, 3);
    h.rows();
}
