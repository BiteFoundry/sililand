//! Wave L3.2 end-to-end integration tests for the built-in zero-setup ASIC
//! Learning Studio (`sililand lab`): all 10 real embedded lessons, full-cycle
//! in-TUI switching without state leaks, and fixtureless CWD execution.

use std::process::{Command, Output};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use sililand::ir::DesignRef;
use sililand::lab::{LAB_LESSONS, lesson_sim_metadata, load_lesson};
use sililand::render::{SurfaceArg, SurfaceKind, TerminalCaps};
use sililand::scene::LayerId;
use sililand::sim::SimSession;
use sililand::tui::{App, DieViewMode, Modal, ViewMode};

struct LabHarness {
    app: App,
    term: Terminal<TestBackend>,
}

impl LabHarness {
    fn open(id: u8, w: u16, h: u16) -> Self {
        let loaded = load_lesson(id).unwrap();
        let app = App::from_lab_lesson(loaded, TerminalCaps::default(), SurfaceArg::Auto).unwrap();
        let mut harness = Self {
            app,
            term: Terminal::new(TestBackend::new(w, h)).unwrap(),
        };
        harness.draw();
        harness
    }

    fn draw(&mut self) -> Vec<String> {
        let app = &mut self.app;
        self.term.draw(|f| app.render(f)).unwrap();
        let buf = self.term.backend().buffer();
        (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect())
            .collect()
    }

    fn press(&mut self, c: char) -> bool {
        let used = self
            .app
            .handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        self.draw();
        used
    }

    fn key(&mut self, code: KeyCode) -> bool {
        let used = self.app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        self.draw();
        used
    }

    fn switch_via_m(&mut self, id: u8) -> Vec<String> {
        assert!(self.press('M'));
        assert!(matches!(self.app.modal, Some(Modal::LabPicker { .. })));
        let digit = if id == 10 { '0' } else { (b'0' + id) as char };
        assert!(self.press(digit));
        assert!(self.app.modal.is_none());
        self.draw()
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
        self.draw();
    }
}

/// Whether the lesson card's `M` row shows above the Inspector's bottom.
fn card_m_shown(rows: &[String]) -> bool {
    let m = rows
        .iter()
        .position(|r| r.contains("    M     Switch lesson"));
    let bottom = (rows.iter()).rposition(|r| r.ends_with('┘') && r.contains("──"));
    matches!((m, bottom), (Some(m), Some(bottom)) if m < bottom)
}

fn run_from_tmpdir(args: &[&str]) -> Output {
    let dir = env!("CARGO_TARGET_TMPDIR");
    Command::new(env!("CARGO_BIN_EXE_sililand"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn all_ten_real_embedded_lessons_render_and_respond_on_120x40_and_80x24() {
    // Lesson 1: RTL Schematic & Live VCD
    {
        let mut h80 = LabHarness::open(1, 80, 24);
        let r80 = h80.draw();
        let s80 = r80.join("\n");
        assert!(r80[0].contains("[Lab 1/10 DEMO]"), "{}", r80[0]);
        assert!(
            s80.contains("Lab 1/10") && s80.contains("M     Switch lesson"),
            "{s80}"
        );
        assert!(
            r80[23].contains("M:Lab")
                && r80[23].contains("W:Wave")
                && r80[23].contains(",;:Step")
                && r80[23].contains("B/F:Cone"),
            "{}",
            r80[23]
        );
        assert_eq!(h80.app.surface_kind(), SurfaceKind::Box);
        assert_eq!(h80.app.view_mode(), ViewMode::Schematic);

        let mut h = LabHarness::open(1, 120, 40);
        let t0 = h.app.vcd().unwrap().cursor_time();
        assert!(h.app.vcd().unwrap().visible);
        assert!(h.press(';'));
        assert!(h.app.vcd().unwrap().cursor_time() > t0);
        assert!(h.press('W'));
        assert!(!h.app.vcd().unwrap().visible);
        assert!(h.press('W'));
        assert!(h.app.vcd().unwrap().visible);
    }

    // Lesson 2: RTL <-> Gate-Level Compare
    {
        let mut h80 = LabHarness::open(2, 80, 24);
        let r80 = h80.draw();
        let s80 = r80.join("\n");
        assert!(r80[0].contains("[Lab 2/10 DEMO]"), "{}", r80[0]);
        assert!(
            s80.contains("Lab 2/10") && s80.contains("M     Switch lesson"),
            "{s80}"
        );
        assert!(
            r80[23].contains("M:Lab") && r80[23].contains("P:PG") && r80[23].contains("B/F:Cone"),
            "{}",
            r80[23]
        );
        assert_eq!(h80.app.surface_kind(), SurfaceKind::Box);
        assert_eq!(h80.app.view_mode(), ViewMode::Split);
        assert!(h80.app.compare.is_some());

        let mut h = LabHarness::open(2, 120, 40);
        assert!(h.press('n'));
        assert!(h.app.selected.is_some());
        assert!(!h.app.show_pg);
        assert!(h.press('P'));
        assert!(h.app.show_pg);
        // Split -> Gate -> RTL: solo RTL hides `P:PG` because RTL has no Liberty library
        assert!(h.press('v')); // Gate
        assert!(h.draw()[39].contains("P:PG"));
        assert!(h.press('v')); // RTL
        let rtl_footer = h.draw()[39].clone();
        assert!(!rtl_footer.contains("P:PG"), "{rtl_footer}");
    }

    // Lesson 3: Static Timing (STA/SDC/SDF)
    {
        let mut h80 = LabHarness::open(3, 80, 24);
        let r80 = h80.draw();
        let s80 = r80.join("\n");
        assert!(r80[0].contains("[Lab 3/10 DEMO]"), "{}", r80[0]);
        assert!(
            r80[0].contains("[STA: 1/3 slack -0.420 ns VIOLATED]"),
            "{}",
            r80[0]
        );
        assert!(
            s80.contains("Lab 3/10") && s80.contains("M     Switch lesson"),
            "{s80}"
        );
        assert!(
            r80[23].contains("M:Lab")
                && r80[23].contains("t:Timing")
                && r80[23].contains("{}:Path")
                && r80[23].contains("x:Clk")
                && r80[23].contains("P:PG")
                && r80[23].contains("B/F:Cone"),
            "{}",
            r80[23]
        );
        assert_eq!(h80.app.surface_kind(), SurfaceKind::Box);
        // Split (`v` twice) wraps the footer onto two rows and adds the
        // P&R HUD; the card still shows whole below it.
        h80.press('v');
        h80.press('v');
        assert_eq!(h80.app.view_mode(), ViewMode::Split);
        let r80 = h80.draw();
        let s80 = r80.join("\n");
        assert!(s80.contains(" P&R HUD ") && card_m_shown(&r80), "{s80}");

        let mut h = LabHarness::open(3, 120, 40);
        assert!(h.press('}'));
        let row0 = h.draw()[0].clone();
        // Worst slack first: the -0.080 ns hold violation comes second.
        assert!(
            row0.contains("2/3") && row0.contains("-0.080 ns VIOLATED"),
            "{row0}"
        );
        assert!(h.press('t'));
        assert!(!h.app.sta.as_ref().unwrap().show_timing);
        assert!(h.press('x'));
        assert!(!h.app.sta.as_ref().unwrap().show_clocks);
    }

    // Lesson 4: Parasitic RC (SPEF + DEF)
    {
        let mut h80 = LabHarness::open(4, 80, 24);
        let r80 = h80.draw();
        let s80 = r80.join("\n");
        assert!(r80[0].contains("[Lab 4/10 DEMO]"), "{}", r80[0]);
        assert!(r80[0].contains("[RC: ON]"), "{}", r80[0]);
        assert!(
            s80.contains("Lab 4/10") && s80.contains("M     Switch lesson"),
            "{s80}"
        );
        assert!(
            r80[23].contains("M:Lab")
                && r80[23].contains("w:RC")
                && r80[23].contains("P:PG")
                && r80[23].contains("B/F:Cone")
                && r80[23].contains("D:Die"),
            "{}",
            r80[23]
        );
        assert_eq!(h80.app.surface_kind(), SurfaceKind::HalfBlock);
        assert_eq!(h80.app.view_mode(), ViewMode::Split);

        let mut h = LabHarness::open(4, 120, 40);
        assert!(h.app.show_rc_heatmap);
        assert!(h.press('w'));
        assert!(!h.app.show_rc_heatmap);
        assert_eq!(h.app.layout.die_view, DieViewMode::Auto);
        assert!(h.press('D'));
        assert_eq!(h.app.layout.die_view, DieViewMode::Cad);
    }

    // Lesson 5: OASIS Tapeout & DRC Check
    {
        let mut h80 = LabHarness::open(5, 80, 24);
        let r80 = h80.draw();
        let s80 = r80.join("\n");
        assert!(r80[0].contains("[Lab 5/10 DEMO]"), "{}", r80[0]);
        assert!(r80[0].contains("DRC: 1/4"), "{}", r80[0]);
        assert!(
            s80.contains("Lab 5/10") && s80.contains("M     Switch lesson"),
            "{s80}"
        );
        assert!(
            r80[23].contains("M:Lab")
                && r80[23].contains("V:DRC")
                && r80[23].contains("():Jump")
                && r80[23].contains("D:Die")
                && !r80[23].contains("B/F:Cone"),
            "{}",
            r80[23]
        );
        assert_eq!(h80.app.surface_kind(), SurfaceKind::HalfBlock);
        assert_eq!(h80.app.view_mode(), ViewMode::Layout);

        let mut h = LabHarness::open(5, 120, 40);
        assert_eq!(h.app.layout.drc_cursor, Some(0));
        assert!(h.press(')'));
        assert_eq!(h.app.layout.drc_cursor, Some(1));
        assert!(h.draw()[0].contains("DRC: 2/4"));
        assert!(h.press('V'));
        assert!(!h.app.layout.drc_visible);
    }

    // Lesson 6: Full-Stack ASIC Overlays (pre-loaded Split, no background FlowRun)
    {
        let required_hints = [
            "M:Lab", "w:RC", "t:Timing", "{}:Path", "x:Clk", "V:DRC", "():Jump", "W:Wave",
            ",;:Step", "P:PG", "B/F:Cone", "D:Die",
        ];
        for (w, h) in [(80u16, 24u16), (120, 40)] {
            let mut harness = LabHarness::open(6, w, h);
            let rows = harness.draw();
            let screen = rows.join("\n");
            assert!(rows[0].contains("[Lab 6/10 DEMO]"), "{w}x{h}: {}", rows[0]);
            assert!(
                screen.contains("Lab 6/10") && screen.contains("M     Switch lesson"),
                "{w}x{h}:\n{screen}"
            );
            let footer_two_lines =
                format!("{}\n{}", rows[(h - 2) as usize], rows[(h - 1) as usize]);
            for hint in required_hints {
                assert!(
                    footer_two_lines.contains(hint),
                    "{w}x{h} missing {hint} in 2-line footer:\n{footer_two_lines}"
                );
            }
            assert_eq!(harness.app.surface_kind(), SurfaceKind::HalfBlock);
            assert_eq!(harness.app.view_mode(), ViewMode::Split);
            assert!(!harness.app.show_pg);
            assert!(!harness.app.vcd().unwrap().rtl_link.matched.is_empty());
            assert!(harness.app.left.scene.layer(LayerId::WAVEFORM).is_some());
            assert!(
                harness
                    .app
                    .right
                    .scene
                    .layer(LayerId::PARASITIC_RC)
                    .is_some()
            );
            assert!(
                harness
                    .app
                    .right
                    .scene
                    .layer(LayerId::TIMING_PATH)
                    .is_some()
            );
            assert!(
                harness
                    .app
                    .right
                    .scene
                    .layer(LayerId::DRC_MARKERS)
                    .is_some()
            );
            assert!(harness.app.right.scene.layer(LayerId::WAVEFORM).is_none());
        }
    }

    // Lesson 7: Live Gate-Level Sandbox (seeded, its waveform shown)
    {
        let mut h80 = LabHarness::open(7, 80, 24);
        let r80 = h80.draw();
        let s80 = r80.join("\n");
        assert!(r80[0].contains("[Lab 7/10 DEMO]"), "{}", r80[0]);
        assert!(
            s80.contains("Lab 7/10 [0/4]") && s80.contains("M     Switch lesson"),
            "{s80}"
        );
        assert!(
            s80.contains("┌ Sandbox") && s80.contains("┌ Sim Wave"),
            "{s80}"
        );
        assert!(
            r80[23].contains("M:Lab") && r80[23].contains("W:Wave"),
            "{}",
            r80[23]
        );
        assert_eq!(h80.app.surface_kind(), SurfaceKind::Box);
        assert_eq!(h80.app.view_mode(), ViewMode::Schematic);

        let mut h = LabHarness::open(7, 120, 40);
        assert!(h.press(' '));
        assert!(h.press('.'));
        assert_eq!(h.app.lab_missions_done(), 0b0011);
        assert!(h.draw().join("\n").contains("Lab 7/10 [2/4]"));
    }

    // Lesson 8: 3D Metal Stack Cross-Section (ICC2 layout alone, cut line open)
    {
        let mut h80 = LabHarness::open(8, 80, 24);
        let r80 = h80.draw();
        let s80 = r80.join("\n");
        assert!(
            r80[0].contains("[Lab 8/10 DEMO]") && r80[0].contains("[RC: ON]"),
            "{}",
            r80[0]
        );
        assert!(
            s80.contains("Lab 8/10 [0/4]") && s80.contains("M     Switch lesson"),
            "{s80}"
        );
        assert!(s80.contains("┌ Cross-Section (L=35.57µm)"), "{s80}");
        assert!(
            r80[23].contains("M:Lab") && r80[23].contains("w:RC"),
            "{}",
            r80[23]
        );
        assert_eq!(h80.app.surface_kind(), SurfaceKind::HalfBlock);
        assert_eq!(h80.app.view_mode(), ViewMode::Layout);

        let mut h = LabHarness::open(8, 120, 40);
        let t = h.app.cross_section().unwrap().cursor_t;
        assert!(h.press('h'));
        assert!(h.app.cross_section().unwrap().cursor_t < t);
        assert!(h.press('r'));
        assert!(h.press('w'));
        assert!(!h.app.show_rc_heatmap);
        assert_eq!(h.app.lab_missions_done(), 0b1101);
    }

    // Lesson 9: RV32I Mini CPU (four in-memory files, one hierarchy)
    {
        let mut h80 = LabHarness::open(9, 80, 24);
        let r80 = h80.draw();
        let s80 = r80.join("\n");
        assert!(r80[0].contains("[Lab 9/10 DEMO]"), "{}", r80[0]);
        assert!(
            s80.contains("Lab 9/10 [0/4]") && card_m_shown(&r80),
            "{s80}"
        );
        assert_eq!(h80.app.surface_kind(), SurfaceKind::Box);
        assert_eq!(h80.app.view_mode(), ViewMode::Schematic);

        let mut h = LabHarness::open(9, 120, 40);
        assert_eq!(h.app.module().name, "rv32i_top");
        h.select("u_core");
        h.key(KeyCode::Enter);
        assert_eq!(h.app.module().name, "cpu_core");
        h.select("u_if");
        h.key(KeyCode::Enter);
        assert_eq!(h.app.module().name, "if_stage");
        h.press('u');
        assert_eq!(h.app.module().name, "cpu_core");
        assert_eq!(h.app.lab_missions_done(), 0b0011);

        // The sandbox flattens from the top: if_stage's `pc + 32'd4` stops
        // it before its child pc_reg's `always`, and no waveform opens.
        h.press('S');
        let status = &h.app.status;
        assert!(
            status.starts_with("Sandbox: not simulatable:") && status.contains("unsupported `+`"),
            "{status}"
        );
        assert!(h.app.vcd().is_none());
        // The two clocked modules are refused by name on their own.
        let design = h.app.design.as_ref().unwrap();
        let meta = lesson_sim_metadata(9);
        for name in ["pc_reg", "rv_regfile"] {
            let m = design.modules.iter().find(|m| m.name == name).unwrap();
            let Err(err) = SimSession::build(design, m.id, &meta) else {
                panic!("{name} simulated");
            };
            let want = format!("not simulatable: `{name}` is behavioral RTL (always/initial)");
            assert_eq!(err.to_string(), want);
        }
    }

    // Lesson 10: Mini Place & Route (the gate netlist placed and routed live)
    {
        let mut h80 = LabHarness::open(10, 80, 24);
        assert!(
            h80.app.status.starts_with("Mini P&R:"),
            "{}",
            h80.app.status
        );
        assert_eq!(h80.app.surface_kind(), SurfaceKind::HalfBlock);
        assert_eq!(h80.app.view_mode(), ViewMode::Pnr);
        assert_eq!(h80.app.lab_missions_done(), 0);
        // Played from its first frame: the run ends fully routed, and the
        // ticks play it to there.
        h80.app.wait_pnr();
        let last = h80.app.pnr().unwrap().frames.last().unwrap();
        let routing = last.routing.as_ref().unwrap();
        assert_eq!((routing.routed_nets, routing.total_nets), (28, 28));
        while h80.app.needs_tick() {
            h80.app.tick();
        }
        let r80 = h80.draw();
        let s80 = r80.join("\n");
        assert!(r80[0].contains("[Lab 10/10 DEMO]"), "{}", r80[0]);
        assert!(
            s80.contains(" P&R HUD ") && s80.contains("28/28 (100%)"),
            "{s80}"
        );
        assert!(
            s80.contains("Lab 10/10 [0/4]") && card_m_shown(&r80),
            "{s80}"
        );
    }
}

#[test]
fn in_tui_lesson_switching_leaves_zero_leaked_state_and_preserves_same_id() {
    // Cycle 6 -> 1 -> 5 -> 2 -> 3 -> 7 -> 8 -> 1
    let mut h = LabHarness::open(6, 120, 40);
    assert!(h.press(';'));
    assert!(h.app.vcd().unwrap().cursor_time() > 0);
    assert!(h.press('n'));
    assert!(h.app.selected.is_some());

    // 6 -> 1: STA/SPEF/DRC/Layout cleared, Box restored, VCD reset to cursor 0, paused, no selection
    h.switch_via_m(1);
    assert_eq!(h.app.lab_guide.unwrap().id, 1);
    assert_eq!(h.app.surface_kind(), SurfaceKind::Box);
    assert_eq!(h.app.view_mode(), ViewMode::Schematic);
    assert!(h.app.sta.is_none());
    assert!(h.app.spef.is_none());
    assert!(h.app.layout.phys.is_none());
    assert!(h.app.layout.drc.is_none());
    assert!(h.app.compare.is_none());
    assert!(h.app.selected.is_none());
    let vcd = h.app.vcd().unwrap();
    assert_eq!(vcd.cursor_idx, 0);
    assert!(!vcd.playing);

    // Same-ID re-select on Lesson 1 preserves zoom, selection, and VCD cursor
    assert!(h.press('n'));
    let saved_sel = h.app.selected;
    assert!(saved_sel.is_some());
    assert!(h.press('+'));
    let saved_zoom = h.app.left.camera.zoom;
    assert!(h.press(';'));
    let saved_vcd_idx = h.app.vcd().unwrap().cursor_idx;
    assert!(h.press('M'));
    assert!(h.key(KeyCode::Enter));
    assert!(h.app.modal.is_none());
    assert_eq!(h.app.selected, saved_sel);
    assert!((h.app.left.camera.zoom - saved_zoom).abs() < 1e-9);
    assert_eq!(h.app.vcd().unwrap().cursor_idx, saved_vcd_idx);

    // 1 -> 5: VCD & design removed, OASIS+DRC loaded, HalfBlock selected
    h.switch_via_m(5);
    assert_eq!(h.app.lab_guide.unwrap().id, 5);
    assert_eq!(h.app.surface_kind(), SurfaceKind::HalfBlock);
    assert_eq!(h.app.view_mode(), ViewMode::Layout);
    assert!(h.app.vcd().is_none());
    assert!(h.app.design.is_none());
    assert!(h.app.layout.phys.is_some());
    assert!(h.app.layout.drc.is_some());

    // 5 -> 2: DRC & physical layout removed, Compare Split active, Box restored
    h.switch_via_m(2);
    assert_eq!(h.app.lab_guide.unwrap().id, 2);
    assert_eq!(h.app.surface_kind(), SurfaceKind::Box);
    assert_eq!(h.app.view_mode(), ViewMode::Split);
    assert!(h.app.layout.phys.is_none());
    assert!(h.app.layout.drc.is_none());
    assert!(h.app.compare.is_some());

    // 2 -> 3: Compare removed, STA active, Box kept
    h.switch_via_m(3);
    assert_eq!(h.app.lab_guide.unwrap().id, 3);
    assert_eq!(h.app.surface_kind(), SurfaceKind::Box);
    assert_eq!(h.app.view_mode(), ViewMode::Schematic);
    assert!(h.app.compare.is_none());
    assert!(h.app.sta.is_some());

    // 3 -> 7: STA removed, the gate netlist with its seeded sandbox and waveform
    let rows = h.switch_via_m(7);
    assert_eq!(h.app.lab_guide.unwrap().id, 7);
    assert_eq!(h.app.surface_kind(), SurfaceKind::Box);
    assert!(h.app.sta.is_none());
    assert!(h.app.vcd().unwrap().visible);
    assert!(rows.join("\n").contains("┌ Sandbox"));
    assert_eq!(h.app.lab_missions_done(), 0);

    // 7 -> 8: sandbox, waveform and design removed, the cut line on the layout
    let rows = h.switch_via_m(8);
    assert_eq!(h.app.lab_guide.unwrap().id, 8);
    assert_eq!(h.app.surface_kind(), SurfaceKind::HalfBlock);
    assert!(!rows.join("\n").contains("┌ Sandbox"));
    assert!(h.app.design.is_none() && h.app.vcd().is_none());
    assert!(h.app.cross_section().is_some());
    assert!(h.app.spef.is_some() && h.app.layout.drc.is_some());

    // 8 -> 1: the cut line closed; layout, SPEF and DRC removed
    let rows = h.switch_via_m(1);
    assert!(h.app.cross_section().is_none());
    assert!(!rows.join("\n").contains("Cross-Section (L="));
    assert!(h.app.layout.phys.is_none() && h.app.spef.is_none() && h.app.layout.drc.is_none());

    // Cycle 6 -> 4: STA/DRC/VCD cleared, DEF+SPEF Split retained
    let mut h64 = LabHarness::open(6, 120, 40);
    h64.switch_via_m(4);
    assert_eq!(h64.app.lab_guide.unwrap().id, 4);
    assert_eq!(h64.app.surface_kind(), SurfaceKind::HalfBlock);
    assert_eq!(h64.app.view_mode(), ViewMode::Split);
    assert!(h64.app.sta.is_none());
    assert!(h64.app.layout.drc.is_none());
    assert!(h64.app.vcd().is_none());
    assert!(h64.app.spef.is_some());
    assert!(h64.app.layout.phys.is_some());
    assert!(h64.app.design.is_some());
}

#[test]
fn lab_runs_from_fixtureless_directory_without_disk_fixtures() {
    // 1. `--list` works from CARGO_TARGET_TMPDIR (no `fixtures/` directory)
    let list = run_from_tmpdir(&["lab", "--list"]);
    assert!(
        list.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&list.stderr)
    );
    let stdout = String::from_utf8_lossy(&list.stdout);
    for lesson in &LAB_LESSONS {
        assert!(stdout.contains(lesson.guide.slug), "{stdout}");
        assert!(stdout.contains(lesson.guide.title), "{stdout}");
    }
    assert!(stdout.contains("sililand lab"), "{stdout}");
    assert!(stdout.contains("sililand lab 1"), "{stdout}");
    assert!(stdout.contains("sililand lab full"), "{stdout}");

    // 2. Default `sililand lab` and every slug load embedded assets cleanly and
    //    stop only at the piped terminal's missing Kitty graphics support.
    let mut cases: Vec<Vec<&str>> = vec![vec!["lab", "--surface", "kitty"]];
    for lesson in &LAB_LESSONS {
        cases.push(vec!["lab", lesson.guide.slug, "--surface", "kitty"]);
    }
    for args in cases {
        let out = run_from_tmpdir(&args);
        assert!(!out.status.success(), "{args:?} unexpectedly succeeded");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("did not report Kitty graphics support"),
            "{args:?}: expected clean asset load stopping only at Kitty check, got: {stderr}"
        );
    }

    // 3. Unknown lesson reports allowed slugs and `--list` hint.
    let bad = run_from_tmpdir(&["lab", "nope"]);
    assert!(!bad.status.success());
    let stderr = String::from_utf8_lossy(&bad.stderr);
    assert!(
        stderr.contains("nope")
            && stderr.contains("rtl-sim")
            && stderr.contains("full")
            && stderr.contains("--list"),
        "{stderr}"
    );
}
