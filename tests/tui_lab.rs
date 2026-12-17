//! Track L3-B: \`sililand lab\`, its lesson picker, Lab Guide card, \`[Lab N/10]\`
//! badge, dynamic footer hints and Lab Help row, driven headlessly over
//! lessons assembled from the fixture files on disk.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use sililand::ir::Design;
use sililand::lab::{LAB_LESSONS, LessonPayload, LoadedLesson};
use sililand::phys::{
    CrossProbeMap, PdkStack, PhysicalLayout, load_def_with_stack, load_drc, load_lef,
    load_oasis_with_stack, load_spef,
};
use sililand::render::{SurfaceArg, SurfaceKind, TerminalCaps};
use sililand::sta::StaBundle;
use sililand::tui::{App, LoadConfig, Modal, ViewMode, ViewerOptions};
use sililand::vcd::load_vcd;

const RTL: &str = "verilog/02_alu_hier.v";
const GATE: &str = "synopsys/alu_syn.vg";
const LIB: &str = "synopsys/mini_stdcell.lib";
const RV32I: &str = "verilog/04_rv32i_mini";

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(rel)
}

fn design(paths: &[&str], lib: &[&str]) -> Design {
    LoadConfig {
        paths: paths.iter().map(|p| fixture(p)).collect(),
        lib: lib.iter().map(|p| fixture(p)).collect(),
        ..LoadConfig::default()
    }
    .load()
    .unwrap()
}

fn sta() -> StaBundle {
    StaBundle::load(
        Some(&fixture("synopsys/alu_timing.rpt")),
        Some(&fixture("synopsys/alu.sdc")),
        Some(&fixture("synopsys/alu.sdf")),
    )
    .unwrap()
}

fn def() -> PhysicalLayout {
    let stack = PdkStack::from_layer_map_file(&fixture("synopsys/mini_pdk.tf")).unwrap();
    let lef = load_lef(&[fixture("layout/alu_sky130.lef")]).unwrap();
    load_def_with_stack(&fixture("synopsys/alu_icc2.def"), Some(&lef), &stack).unwrap()
}

/// The ICC2 DEF beside the gate netlist it was placed from.
fn def_beside_gates() -> LessonPayload {
    let phys = def();
    let rtl = design(&[GATE], &[LIB]);
    let xprobe = CrossProbeMap::build(&rtl, rtl.primary_top().unwrap(), &phys);
    LessonPayload::Layout {
        phys: Box::new(phys),
        rtl: Some((rtl, xprobe)),
    }
}

fn oasis() -> PhysicalLayout {
    let stack = PdkStack::from_layer_map_file(&fixture("synopsys/mini_pdk.map")).unwrap();
    load_oasis_with_stack(&fixture("synopsys/alu_top.oas"), None, &stack).unwrap()
}

/// Lesson \`id\` as the built-in lab assembles it, read from the fixture files.
fn lesson(id: u8) -> LoadedLesson {
    let drc = || Some(load_drc(&fixture("synopsys/alu_drc.rve")).unwrap());
    let spef = || Some(load_spef(&fixture("synopsys/alu.spef")).unwrap());
    let vcd = || Some(load_vcd(&fixture("synopsys/alu_sim.vcd")).unwrap());
    let (payload, options) = match id {
        1 => (
            LessonPayload::Schematic(design(&[RTL], &[])),
            ViewerOptions {
                vcd: vcd(),
                ..ViewerOptions::default()
            },
        ),
        2 => {
            let gate = design(&[GATE], &[LIB]);
            let top = gate.primary_top().unwrap();
            (
                LessonPayload::Schematic(design(&[RTL], &[])),
                ViewerOptions {
                    compare: Some((gate, top)),
                    ..ViewerOptions::default()
                },
            )
        }
        3 => (
            LessonPayload::Schematic(design(&[GATE], &[LIB])),
            ViewerOptions {
                sta: Some(sta()),
                ..ViewerOptions::default()
            },
        ),
        4 => (
            def_beside_gates(),
            ViewerOptions {
                spef: spef(),
                ..ViewerOptions::default()
            },
        ),
        5 => (
            LessonPayload::Layout {
                phys: Box::new(oasis()),
                rtl: None,
            },
            ViewerOptions {
                drc: drc(),
                ..ViewerOptions::default()
            },
        ),
        6 => (
            def_beside_gates(),
            ViewerOptions {
                sta: Some(sta()),
                spef: spef(),
                drc: drc(),
                vcd: vcd(),
                ..ViewerOptions::default()
            },
        ),
        7 => (
            LessonPayload::Schematic(design(&[GATE], &[LIB])),
            ViewerOptions::default(),
        ),
        8 => (
            LessonPayload::Layout {
                phys: Box::new(def()),
                rtl: None,
            },
            ViewerOptions {
                spef: spef(),
                drc: drc(),
                ..ViewerOptions::default()
            },
        ),
        9 => (
            LessonPayload::Schematic(design(&[RV32I], &[])),
            ViewerOptions::default(),
        ),
        10 => (
            LessonPayload::Schematic(design(&[GATE], &[LIB])),
            ViewerOptions::default(),
        ),
        _ => panic!("no lesson {id}"),
    };
    LoadedLesson {
        lesson: &LAB_LESSONS[usize::from(id - 1)],
        payload,
        options,
    }
}

struct Lab {
    app: App,
    term: Terminal<TestBackend>,
}

impl Lab {
    fn new(app: App, w: u16, h: u16) -> Self {
        Self {
            app,
            term: Terminal::new(TestBackend::new(w, h)).unwrap(),
        }
    }

    /// Lesson \`id\` on the text surfaces \`--surface auto\` picks headlessly.
    fn lesson(id: u8, w: u16, h: u16) -> Self {
        Self::loaded(lesson(id), w, h)
    }

    fn loaded(loaded: LoadedLesson, w: u16, h: u16) -> Self {
        let app = App::from_lab_lesson(loaded, TerminalCaps::default(), SurfaceArg::Auto).unwrap();
        Self::new(app, w, h)
    }

    fn rows(&mut self) -> Vec<String> {
        self.term.draw(|f| self.app.render(f)).unwrap();
        let buf = self.term.backend().buffer();
        (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect())
            .collect()
    }

    fn key(&mut self, code: KeyCode) -> bool {
        self.app.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn press(&mut self, c: char) -> bool {
        self.key(KeyCode::Char(c))
    }

    fn picker(&self) -> Option<usize> {
        match self.app.modal {
            Some(Modal::LabPicker { cursor }) => Some(cursor),
            _ => None,
        }
    }

    fn lesson_id(&self) -> u8 {
        self.app.lab_guide.unwrap().id
    }
}

fn sililand(args: &[&str]) -> Output {
    // Anywhere but the checkout: the lab needs no fixtures directory.
    Command::new(env!("CARGO_BIN_EXE_sililand"))
        .args(args)
        .current_dir(env!("CARGO_TARGET_TMPDIR"))
        .env_remove("TMUX")
        .output()
        .unwrap()
}

#[test]
fn lab_lists_its_lessons_and_rejects_unknown_or_conflicting_ones() {
    let out = sililand(&["lab", "--list"]);
    let list = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    for lesson in &LAB_LESSONS {
        let g = &lesson.guide;
        assert!(list.contains(&format!("[{}] {}", g.id, g.slug)), "{list}");
        assert!(list.contains(g.title), "{list}");
    }
    assert!(list.contains("sililand lab full"), "{list}");

    for bad in ["11", "0", "timing"] {
        let out = sililand(&["lab", bad]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{bad}");
        assert!(
            err.contains("unknown lab lesson") && err.contains("sililand lab --list"),
            "{bad}: {err}"
        );
    }

    let out = sililand(&["lab", "3", "--list"]);
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("cannot be used with"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let out = sililand(&["lab", "--help"]);
    let help = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success());
    for part in [
        "[LESSON]",
        "--list",
        "--surface",
        "rtl-sim",
        "sandbox",
        "xsec",
    ] {
        assert!(help.contains(part), "{part}: {help}");
    }
    let out = sililand(&["--help"]);
    assert!(String::from_utf8_lossy(&out.stdout).contains("lab "));
}

#[test]
fn the_picker_moves_clamps_and_takes_every_key() {
    let mut lab = Lab::lesson(1, 120, 40);
    lab.rows();
    lab.app.open_lab_picker();
    assert_eq!(lab.picker(), Some(0));
    assert!(lab.press('k'));
    assert_eq!(lab.picker(), Some(0), "clamped at the first lesson");
    for _ in 0..LAB_LESSONS.len() {
        lab.key(KeyCode::Down);
    }
    assert_eq!(
        lab.picker(),
        Some(LAB_LESSONS.len() - 1),
        "clamped at the last"
    );
    lab.key(KeyCode::Up);
    lab.press('k');
    assert_eq!(lab.picker(), Some(7));
    let rows = lab.rows().join("\n");
    assert!(rows.contains(" ASIC Learning Lab [DEMO] "), "{rows}");
    assert!(rows.contains(" 1-9, 0 / j k Enter"), "{rows}");
    assert!(rows.contains("[1] rtl-sim") && rows.contains("◀"), "{rows}");
    for id in ["[8] xsec", "[9] rv32i", "[10] pnr"] {
        assert!(rows.contains(id), "{id}\n{rows}");
    }
    assert!(rows.contains(LAB_LESSONS[7].guide.summary), "{rows}");

    // Nothing behind the picker pans, toggles a layer or quits.
    let camera = lab.app.left.camera;
    let layers: Vec<bool> = lab
        .app
        .left
        .scene
        .layers
        .iter()
        .map(|l| l.visible)
        .collect();
    for c in ['h', 'l', 'x', 'f', 'v'] {
        lab.press(c);
    }
    assert_eq!(lab.app.left.camera, camera);
    let after: Vec<bool> = lab
        .app
        .left
        .scene
        .layers
        .iter()
        .map(|l| l.visible)
        .collect();
    assert_eq!(after, layers);
    assert_eq!(lab.app.view_mode(), ViewMode::Schematic);
    assert_eq!((lab.picker(), lab.lesson_id()), (Some(7), 1));
    assert!(lab.press('q'));
    assert!(!lab.app.quit, "q closes the picker only");
    assert_eq!(lab.picker(), None);

    // M reopens it on the lesson shown; M and Esc close it.
    assert!(lab.press('M'));
    assert_eq!(lab.picker(), Some(0));
    lab.press('M');
    assert_eq!(lab.picker(), None);
    lab.press('M');
    lab.key(KeyCode::Esc);
    assert_eq!((lab.picker(), lab.lesson_id()), (None, 1));
}

#[test]
fn picker_keys_open_lessons_and_the_lesson_shown_only_closes_it() {
    let mut lab = Lab::lesson(1, 120, 40);
    lab.rows();
    lab.press('+');
    lab.press('n');
    let (camera, selected) = (lab.app.left.camera, lab.app.selected);
    assert!(selected.is_some());
    lab.press('M');
    lab.key(KeyCode::Enter);
    assert_eq!(lab.picker(), None);
    assert_eq!((lab.app.left.camera, lab.app.selected), (camera, selected));
    lab.press('M');
    lab.press('1');
    assert_eq!((lab.picker(), lab.lesson_id()), (None, 1));
    assert_eq!(
        lab.app.left.camera, camera,
        "the same lesson keeps its view"
    );

    lab.press('M');
    assert!(lab.press('3'));
    assert_eq!((lab.picker(), lab.lesson_id()), (None, 3));
    assert!(lab.app.status.is_empty(), "{}", lab.app.status);
    assert!(lab.rows()[0].contains("[Lab 3/10 DEMO]"));
    lab.press('M');
    assert_eq!(lab.picker(), Some(2));
    lab.press('j');
    lab.key(KeyCode::Enter);
    assert_eq!((lab.picker(), lab.lesson_id()), (None, 4));
    for id in [7, 8, 9, 10] {
        lab.press('M');
        let key = if id == 10 { '0' } else { char::from(b'0' + id) };
        assert!(lab.press(key));
        assert_eq!((lab.picker(), lab.lesson_id()), (None, id));
        assert!(lab.rows()[0].contains(&format!("[Lab {id}/10 DEMO]")));
    }
}

#[test]
fn m_opens_the_picker_only_in_the_lab_and_not_while_held() {
    let mut plain = Lab::new(App::new(design(&[RTL], &[])), 80, 24);
    assert!(!plain.press('M'), "M is unbound outside the lab");
    assert!(plain.app.modal.is_none() && plain.app.status.is_empty());

    let mut lab = Lab::lesson(1, 80, 24);
    let held = KeyEvent::new_with_kind(
        KeyCode::Char('M'),
        KeyModifiers::SHIFT,
        KeyEventKind::Repeat,
    );
    assert!(!lab.app.handle_key(held));
    assert_eq!(lab.picker(), None);
    lab.app
        .handle_key(KeyEvent::new(KeyCode::Char('M'), KeyModifiers::SHIFT));
    assert_eq!(lab.picker(), Some(0));
    lab.key(KeyCode::Esc);

    // Search still types an M.
    lab.press('/');
    lab.press('M');
    let Some(Modal::Search(search)) = &lab.app.modal else {
        panic!("Search stays open");
    };
    assert_eq!(search.query, "M");
}

#[test]
fn every_lab_guide_card_shows_whole_on_80x24() {
    for lesson in &LAB_LESSONS {
        let g = &lesson.guide;
        let mut lab = Lab::lesson(g.id, 80, 24);
        let rows = lab.rows();
        let screen = rows.join("\n");
        assert!(
            rows[0].contains(&format!("[Lab {}/10 DEMO]", g.id)),
            "{}",
            rows[0]
        );
        let n = g.missions().len();
        assert!(
            screen.contains(&format!("Lab {}/10 [0/{n}]", g.id)),
            "{screen}"
        );
        assert!(screen.contains(g.summary), "{screen}");
        for m in g.missions() {
            let shown = format!("[ ] {:<6}{}", m.key_hint, m.label);
            assert!(
                screen.contains(&shown),
                "lesson {}: {shown}\n{screen}",
                g.id
            );
        }
        let last = rows
            .iter()
            .position(|r| r.contains("    M     Switch lesson"));
        let inspector_bottom = rows
            .iter()
            .rposition(|r| r.ends_with('┘') && r.contains("──"))
            .unwrap();
        assert!(
            last.is_some_and(|y| y < inspector_bottom),
            "lesson {}:\n{screen}",
            g.id
        );
    }

    let mut plain = Lab::new(App::new(design(&[RTL], &[])), 80, 24);
    let screen = plain.rows().join("\n");
    assert!(
        !screen.contains("[Lab") && !screen.contains("Switch lesson"),
        "{screen}"
    );
    assert!(!screen.contains("M:Lab"), "{screen}");
}

/// The rows of a lesson's footer; each hint must start one of them.
fn footer(lab: &mut Lab) -> Vec<String> {
    let rows = lab.rows();
    let h = rows.len();
    let two = rows[h - 2].starts_with("M:Lab");
    rows[if two { h - 2 } else { h - 1 }..].to_vec()
}

#[test]
fn lessons_one_to_five_keep_one_footer_row_on_80_columns() {
    let die = |id: u8| match lesson(id).payload {
        LessonPayload::Layout { phys, .. } => phys.die_map.is_some(),
        LessonPayload::Schematic(_) => false,
    };
    let expect = [
        "M:Lab  W:Wave  ,;:Step  hjkl:Pan  +/-:Zoom  f:Fit  B/F:Cone  Enter:Dive".to_string(),
        "M:Lab  P:PG  Tab:Pane  hjkl:Pan  +/-:Zoom  f:Fit  B/F:Cone  c:Match".to_string(),
        "M:Lab  t:Timing  {}:Path  x:Clk  P:PG  hjkl:Pan  +/-:Zoom  f:Fit  B/F:Cone  ".to_string(),
        format!(
            "M:Lab  w:RC  P:PG  Tab:Pane  hjkl:Pan  +/-:Zoom  f:Fit  B/F:Cone  {}c:Center",
            if die(4) { "D:Die  " } else { "" }
        ),
        format!(
            "M:Lab  V:DRC  ():Jump  Tab:Pane  hjkl:Pan  +/-:Zoom  f:Fit  {}c:Center",
            if die(5) { "D:Die  " } else { "" }
        ),
    ];
    for (id, want) in (1..=5).zip(expect) {
        let mut lab = Lab::lesson(id, 80, 24);
        let rows = footer(&mut lab);
        assert_eq!(rows.len(), 1, "lesson {id}: {rows:?}");
        // Only the hints ahead of the legend tail decide the height, so the
        // tail may run past the 80th column.
        let want = &want[..want.len().min(80)];
        assert!(
            rows[0].starts_with(want),
            "lesson {id}:\n{}\n{want}",
            rows[0]
        );
    }
}

#[test]
fn compare_shows_pg_only_while_the_gate_netlist_is_on_screen() {
    let mut lab = Lab::lesson(2, 120, 40);
    assert_eq!(lab.app.view_mode(), ViewMode::Split);
    assert!(footer(&mut lab)[0].starts_with("M:Lab  P:PG  Tab:Pane"));
    lab.press('v');
    let gate = footer(&mut lab);
    assert!(
        gate[0].starts_with("M:Lab  P:PG  hjkl:Pan  +/-:Zoom  f:Fit  B/F:Cone  c:Match"),
        "{gate:?}"
    );
    lab.press('v');
    let rtl = footer(&mut lab);
    assert!(
        rtl[0].starts_with("M:Lab  hjkl:Pan  +/-:Zoom  f:Fit  B/F:Cone  c:Match"),
        "the RTL alone has no Liberty cells: {rtl:?}"
    );
}

#[test]
fn lesson_six_wraps_its_hints_onto_two_footer_rows() {
    let die = match lesson(6).payload {
        LessonPayload::Layout { phys, .. } => phys.die_map.is_some(),
        LessonPayload::Schematic(_) => false,
    };
    let analysis = "M:Lab  w:RC  t:Timing  {}:Path  x:Clk  V:DRC  ():Jump  W:Wave  ,;:Step  P:PG";
    let views = format!(
        "B/F:Cone  {}Tab:Pane  hjkl:Pan",
        if die { "D:Die  " } else { "" }
    );
    for (w, h) in [(80, 24), (120, 40)] {
        let mut lab = Lab::lesson(6, w, h);
        let rows = lab.rows();
        let n = rows.len();
        assert!(
            rows[n - 2].starts_with(analysis),
            "{w}x{h}: {}",
            rows[n - 2]
        );
        assert!(rows[n - 1].starts_with(&views), "{w}x{h}: {}", rows[n - 1]);

        // A status message leads the second row; the height stays.
        lab.press('w');
        let rows = lab.rows();
        assert!(rows[n - 2].starts_with(analysis), "{}", rows[n - 2]);
        assert!(
            rows[n - 1].starts_with(&format!(" RC heatmap: hidden  {views}")),
            "{}",
            rows[n - 1]
        );
    }
}

#[test]
fn a_clean_drc_report_leaves_out_jump() {
    let mut loaded = lesson(5);
    loaded.options.drc.as_mut().unwrap().violations.clear();
    let mut lab = Lab::loaded(loaded, 80, 24);
    let row = footer(&mut lab).remove(0);
    assert!(row.starts_with("M:Lab  V:DRC  Tab:Pane"), "{row}");
    assert!(!row.contains("():Jump"), "{row}");
}

#[test]
fn pnr_leaves_out_the_analysis_and_cone_hints() {
    let mut loaded = lesson(1);
    loaded.options.sta = Some(sta());
    loaded.options.spef = Some(load_spef(&fixture("synopsys/alu.spef")).unwrap());
    let mut lab = Lab::loaded(loaded, 120, 40);
    assert!(footer(&mut lab)[0].starts_with("M:Lab  w:RC  t:Timing"));
    lab.press('v');
    assert_eq!(lab.app.view_mode(), ViewMode::Pnr);
    let row = footer(&mut lab).remove(0);
    assert!(row.starts_with("M:Lab  Space:Play"), "{row}");
    for hint in ["W:Wave", "w:RC", "t:Timing", "B/F:Cone", "P:PG"] {
        assert!(!row.contains(hint), "{hint}: {row}");
    }
}

#[test]
fn auto_picks_box_for_schematic_lessons_and_halfblock_for_layouts() {
    for lesson_id in 1..=10u8 {
        let kind = |arg| {
            App::from_lab_lesson(lesson(lesson_id), TerminalCaps::default(), arg)
                .unwrap()
                .surface_kind()
        };
        let auto = if matches!(lesson_id, 1..=3 | 7 | 9) {
            SurfaceKind::Box
        } else {
            SurfaceKind::HalfBlock
        };
        assert_eq!(kind(SurfaceArg::Auto), auto, "lesson {lesson_id}");
        assert_eq!(kind(SurfaceArg::Braille), SurfaceKind::Braille);
    }
    // A switch resolves \`auto\` again for the new lesson.
    let mut lab = Lab::lesson(1, 120, 40);
    lab.press('M');
    lab.press('4');
    assert_eq!(lab.app.surface_kind(), SurfaceKind::HalfBlock);
    lab.press('M');
    lab.press('2');
    assert_eq!(lab.app.surface_kind(), SurfaceKind::Box);
}

/// Row of the first line of the Help modal that contains \`what\`.
fn help_row(rows: &[String], what: &str) -> usize {
    rows.iter()
        .position(|r| r.contains(what))
        .unwrap_or_else(|| panic!("{what}\n{}", rows.join("\n")))
}

#[test]
fn lab_help_lists_m_after_z_and_its_last_page_keeps_p_m_and_search() {
    // 55 rows and the border show whole from 57 rows.
    let mut lab = Lab::lesson(1, 120, 57);
    lab.press('?');
    let rows = lab.rows();
    let z = help_row(&rows, "Undo / redo a view change");
    assert_eq!(help_row(&rows, "Lab: open lesson picker"), z + 1);
    assert_eq!(help_row(&rows, "Scroll Inspector focus"), z + 2);
    let s = help_row(&rows, "Schematic: live logic sandbox");
    assert_eq!(help_row(&rows, "Command palette"), s + 1);
    assert_eq!(help_row(&rows, "Layout: toggle congestion map"), s + 2);
    assert_eq!(
        help_row(&rows, "Activity overlay: Off/Power/SAIF/VCD"),
        s + 3
    );
    assert_eq!(help_row(&rows, "Toggle CTS clock skew overlay"), s + 4);
    assert_eq!(help_row(&rows, "Cycle surface"), s + 5);
    let first = help_row(&rows, "Pan (k pans up)");
    assert_eq!(help_row(&rows, "Search its cells and nets") - first, 54);

    for (w, h) in [(120, 50), (80, 24)] {
        let mut lab = Lab::lesson(1, w, h);
        lab.press('?');
        lab.rows(); // A drawn frame fits the scroll to the modal.
        lab.key(KeyCode::End);
        let screen = lab.rows().join("\n");
        for what in [
            "Schematic: toggle PG pins",
            "Lab: open lesson picker",
            "Search its cells and nets",
        ] {
            assert!(screen.contains(what), "{w}x{h} {what}\n{screen}");
        }
        assert!(!screen.contains("Pan (k pans up)"), "{w}x{h}\n{screen}");
    }
}

#[test]
fn help_outside_the_lab_keeps_its_54_rows_without_m() {
    let mut plain = Lab::new(App::new(design(&[RTL], &[])), 120, 56);
    plain.press('?');
    let rows = plain.rows();
    let first = help_row(&rows, "Pan (k pans up)");
    assert_eq!(help_row(&rows, "Search its cells and nets") - first, 53);
    assert!(!rows.join("\n").contains("Lab: open lesson picker"));
}
