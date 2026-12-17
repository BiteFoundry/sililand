//! Phase J T2B: what the TUI labels as a demo, a simulation, a model or a
//! derived value, the report lines behind the timing path, \`Enter\`'s raw
//! line preview, and the PT parity of the active path.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use flate2::Compression;
use flate2::write::GzEncoder;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use sililand::ir::{Design, DesignRef, ModuleId};
use sililand::lab::load_lesson;
use sililand::phys::{CrossProbeMap, PdkPreset, PhysicalLayout, load_def, load_lef, load_spef};
use sililand::render::{SurfaceArg, TerminalCaps};
use sililand::sta::{
    DelayTriplet, PathType, SdfCell, SdfData, SdfInterconnect, SdfIoPath, SlackStatus, StaBundle,
    TimingPath, TimingPoint, TimingReport, load_timing_with_audit, parse_timing_with_audit,
};
use sililand::tui::{App, Focus, LoadConfig, ViewMode};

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

fn alu() -> Design {
    load(&["fixtures/verilog/02_alu_hier.v"], &[])
}

fn alu_def() -> PhysicalLayout {
    let lef = load_lef(&[fixture("fixtures/layout/alu_sky130.lef")]).unwrap();
    let def = fixture("fixtures/layout/alu_sky130.def");
    load_def(&def, Some(&lef), PdkPreset::Sky130).unwrap()
}

/// A file of this test run, in a directory of its own.
fn temp(name: &str, bytes: &[u8]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sililand_trust_p0_tui_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    fs::write(&path, bytes).unwrap();
    path
}

struct H {
    app: App,
    term: Terminal<TestBackend>,
}

impl H {
    fn new(app: App, w: u16, h: u16) -> Self {
        let mut h = Self {
            app,
            term: Terminal::new(TestBackend::new(w, h)).unwrap(),
        };
        h.rows();
        h
    }

    fn lesson(id: u8, w: u16, h: u16) -> Self {
        let loaded = load_lesson(id).unwrap();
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

    fn screen(&mut self) -> String {
        self.rows().join("\n")
    }

    fn key(&mut self, code: KeyCode) -> bool {
        let used = self.app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        self.rows();
        used
    }

    fn press(&mut self, c: char) -> bool {
        self.key(KeyCode::Char(c))
    }

    fn focus(&mut self, focus: Focus) {
        for _ in 0..10 {
            if self.app.focus == focus {
                return;
            }
            self.key(KeyCode::Tab);
        }
        panic!("no {focus:?}");
    }

    /// Rows of the box whose top border holds \`title\`, borders included.
    fn box_rows(&mut self, title: &str) -> u16 {
        self.rows();
        let buf = self.term.backend().buffer();
        let area = buf.area;
        for y in 0..area.height {
            for x in 0..area.width {
                let top: String = (x + 1..area.width).map(|i| buf[(i, y)].symbol()).collect();
                if buf[(x, y)].symbol() == "┌" && top.starts_with(title) {
                    let bottom = (y..area.height).find(|&b| buf[(x, b)].symbol() == "└");
                    return bottom.map_or(0, |b| b - y + 1);
                }
            }
        }
        panic!("no box {title}");
    }

    /// Waits for the raw-line read \`Enter\` started to end.
    fn wait_preview(&mut self) {
        let end = Instant::now() + Duration::from_secs(10);
        while !self.app.poll_preview() {
            assert!(Instant::now() < end, "the preview read never ended");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn point(name: &str, cell: Option<&str>, incr: f64, path: f64) -> TimingPoint {
    TimingPoint {
        point: name.into(),
        cell_type: cell.map(Into::into),
        is_net: cell.is_none(),
        incr_ns: Some(incr),
        path_ns: Some(path),
        edge: None,
        line: 0,
    }
}

/// A setup path over \`points\` (incr 0.1 each) with its \`slack\`.
fn path(index: usize, points: &[(&str, Option<&str>)], slack: f64) -> TimingPath {
    let data_points: Vec<TimingPoint> = (points.iter().enumerate())
        .map(|(i, (name, cell))| point(name, *cell, 0.1, 0.1 * (i + 1) as f64))
        .collect();
    let arrival = 0.1 * points.len() as f64;
    TimingPath {
        index,
        startpoint: "u_rf/rdata1".into(),
        endpoint: "u_alu/a".into(),
        path_group: Some("clk".into()),
        path_type: PathType::Max,
        check_kind: "setup".into(),
        launch_clock_points: Vec::new(),
        data_points,
        data_arrival_ns: arrival,
        data_required_ns: arrival + slack,
        slack_ns: slack,
        status: if slack < 0.0 {
            SlackStatus::Violated
        } else {
            SlackStatus::Met
        },
        line: 0,
        arrival_line: 0,
        required_line: 0,
        slack_line: 0,
    }
}

const CLEAN: &[(&str, Option<&str>)] = &[
    ("u_rf/rdata1", Some("regfile")),
    ("op_a", None),
    ("u_alu/a", Some("alu_core")),
];

fn report(paths: Vec<TimingPath>) -> TimingReport {
    TimingReport {
        source: "alu_timing.rpt".into(),
        paths,
        ..TimingReport::default()
    }
}

fn timing(paths: Vec<TimingPath>) -> StaBundle {
    StaBundle {
        timing: Some(report(paths)),
        ..StaBundle::default()
    }
}

fn typ(ns: f64) -> DelayTriplet {
    DelayTriplet {
        min: None,
        typ: Some(ns),
        max: None,
    }
}

fn instance(design: &Design, name: &str) -> DesignRef {
    let top = design.primary_top().unwrap();
    let inst = (design.module(top).instances.iter())
        .find(|i| i.name == name)
        .unwrap();
    DesignRef::Instance(top, inst.id)
}

fn net(design: &Design, name: &str) -> DesignRef {
    let top: ModuleId = design.primary_top().unwrap();
    let net = (design.module(top).nets.iter())
        .find(|n| n.name == name)
        .unwrap();
    DesignRef::Net(top, net.id)
}

#[test]
fn lab_badges_keep_the_80x24_split_hud_and_the_inspector_title() {
    let mut h = H::lesson(3, 80, 24);
    let rows = h.rows();
    assert!(rows[0].contains("[Lab 3/10 DEMO]"), "{}", rows[0]);
    assert!(rows.join("\n").contains(" Inspector [DEMO] "));

    // Split: the HUD, a model, still keeps its stats and sparkline rows.
    h.press('v');
    h.press('v');
    assert_eq!(h.app.view_mode(), ViewMode::Split);
    let hud = h.box_rows(" P&R HUD [MODEL] ");
    assert!(hud >= 9, "{hud}\n{}", h.screen());

    // Scrolled down, the Inspector keeps its title.
    h.focus(Focus::Inspector);
    h.key(KeyCode::PageDown);
    h.key(KeyCode::PageDown);
    assert!(h.screen().contains(" Inspector [DEMO] "));
}

#[test]
fn the_sandbox_is_labelled_a_simulation_and_the_dump_after_it_is_not() {
    let mut h = H::lesson(6, 160, 50);
    let screen = h.screen();
    let top = screen.lines().next().unwrap();
    assert!(
        top.contains("[VCD: 0 ns]") && !top.contains("[SIM"),
        "{top}"
    );
    assert!(
        screen.contains("┌ Wave") && screen.contains("VCD"),
        "{screen}"
    );

    h.press('S');
    let screen = h.screen();
    let top = screen.lines().next().unwrap();
    assert!(top.contains("[SIM: ") && !top.contains("[VCD"), "{top}");
    assert!(
        screen.contains("┌ Sim Wave") && screen.contains("Sandbox VCD (ideal)"),
        "{screen}"
    );

    h.focus(Focus::Canvas);
    h.press('S');
    let screen = h.screen();
    let top = screen.lines().next().unwrap();
    assert!(
        top.contains("[VCD: 0 ns]") && !top.contains("[SIM"),
        "{top}"
    );
    assert!(
        screen.contains("┌ Wave")
            && !screen.contains("Sim Wave")
            && !screen.contains("Sandbox VCD"),
        "{screen}"
    );
}

#[test]
fn the_pnr_hud_is_a_model_in_grid_units() {
    let mut h = H::lesson(10, 120, 40);
    h.app.wait_pnr();
    while h.app.needs_tick() {
        h.app.tick();
    }
    let rows = h.rows();
    let screen = rows.join("\n");
    assert!(screen.contains(" P&R HUD [MODEL] "), "{screen}");
    assert!(
        screen.contains(" grid (best") && screen.contains("WL") && screen.contains(" grid"),
        "{screen}"
    );
    assert!(!rows[0].contains("[MODEL]"), "{}", rows[0]);

    // Reading the Inspector hides the HUD: the top bar says it instead.
    h.focus(Focus::Inspector);
    let rows = h.rows();
    assert!(!rows.join("\n").contains(" P&R HUD"));
    assert!(rows[0].contains("[MODEL]"), "{}", rows[0]);
}

#[test]
fn spef_values_say_what_they_rest_on() {
    let text = "*SPEF \"IEEE 1481-1998\"\n*DESIGN \"alu_top\"\n*DIVIDER /\n*DELIMITER :\n\
                *BUS_DELIMITER [ ]\n*C_UNIT 1 FF\n*R_UNIT 1 OHM\n\
                *D_NET op_a 1:2:3\n*RES\n1 op_a:1 op_a:2 30\n*END\n\
                *D_NET op_b 4\n*END\n";
    let file = temp("trust.spef", text.as_bytes());
    let design = alu();
    let (op_a, op_b) = (net(&design, "op_a"), net(&design, "op_b"));
    let mut h = H::new(App::new(design), 160, 60);
    h.app.set_spef(load_spef(&file).unwrap());

    // The module: the hottest nets, an estimate, op_b without R.
    let screen = h.screen();
    for want in [
        "SPEF alu_top (typ)",
        "Hottest (0.5ΣRC est)",
        " op_b  -",
        "4.0 fF  -",
    ] {
        assert!(screen.contains(want), "{want}\n{screen}");
    }

    h.app.selected = Some(op_a);
    let screen = h.screen();
    let line = text
        .lines()
        .position(|l| l.starts_with("*D_NET op_a"))
        .unwrap()
        + 1;
    for want in [
        "SPEF RC op_a (typ)".to_string(),
        format!("*D_NET    trust.spef:{line}"),
        "ΣR        30.0 Ω".to_string(),
        "0.5ΣR·C est".to_string(),
    ] {
        assert!(screen.contains(&want), "{want}\n{screen}");
    }
    assert!(!screen.contains("배선"), "{screen}");

    h.app.selected = Some(op_b);
    let screen = h.screen();
    for want in [
        "Cap       4.0 fF",
        "ΣR        -",
        "0.5ΣR·C est -",
        "Rank      -",
    ] {
        assert!(screen.contains(want), "{want}\n{screen}");
    }
    assert!(
        !screen.contains("0.0 Ω") && !screen.contains("0.0 ps"),
        "{screen}"
    );
}

#[test]
fn sdf_delays_name_their_corner_and_a_cell_without_any_says_so() {
    let design = alu();
    let (u_alu, u_dec) = (instance(&design, "u_alu"), instance(&design, "u_dec"));
    let mut app = App::new(design);
    app.set_sta(StaBundle {
        sdf: Some(SdfData {
            source: "alu.sdf".into(),
            cells: vec![SdfCell {
                celltype: "alu_core".into(),
                instance: "u_alu".into(),
                iopaths: vec![SdfIoPath {
                    from_pin: "a".into(),
                    from_edge: None,
                    to_pin: "y".into(),
                    cond: None,
                    rise: typ(0.42),
                    fall: Some(typ(0.38)),
                    line: 12,
                }],
            }],
            interconnects: vec![SdfInterconnect {
                from_pin: "u_rf/rdata1".into(),
                to_pin: "u_alu/a".into(),
                rise: typ(0.031),
                fall: None,
            }],
            ..SdfData::default()
        }),
        ..StaBundle::default()
    });
    let mut h = H::new(app, 160, 60);
    h.app.selected = Some(u_alu);
    let screen = h.screen();
    for want in [
        "Cell max (typ)",
        "Wire max (typ)",
        "rise 0.420 fall 0.380",
        "alu.sdf:12",
    ] {
        assert!(screen.contains(want), "{want}\n{screen}");
    }
    h.app.selected = Some(u_dec);
    let screen = h.screen();
    assert!(
        screen.contains("SDF u_dec") && screen.contains("No SDF delays on it"),
        "{screen}"
    );
    assert!(!screen.contains("Cell max"), "{screen}");
}

#[test]
fn the_timing_path_heading_names_the_report_and_the_path_in_it() {
    let mut app = App::new(alu());
    app.set_sta(timing(vec![
        path(0, CLEAN, -0.42),
        path(1, CLEAN, 0.85),
        path(2, CLEAN, -0.05),
    ]));
    let mut h = H::new(app, 200, 60);
    // Worst first: the report's paths 1, 3 and 2, under the report's name.
    for want in ["1/3 (#1)", "2/3 (#3)", "3/3 (#2)"] {
        let screen = h.screen();
        let want = format!("Timing Path {want}");
        assert!(screen.contains(&want), "{want}\n{screen}");
        assert!(screen.contains("│alu_timing.rpt "), "{screen}");
        h.press('}');
    }
}

#[test]
fn stages_are_marked_by_how_they_resolved_and_errors_reach_the_top_bar() {
    // A clean path: every stage exact, no [PT !n].
    let mut h = H::new(App::new(alu()), 200, 60);
    h.app.set_sta(timing(vec![path(0, CLEAN, 0.5)]));
    let rows = h.rows();
    let screen = rows.join("\n");
    assert!(!rows[0].contains("[PT"), "{}", rows[0]);
    assert!(screen.contains("match (0 errors)"), "{screen}");
    assert!(
        screen.contains("✓★  0.100   0.100  u_rf/rdata1"),
        "{screen}"
    );
    assert!(screen.contains("✓   0.100   0.200  op_a (net)"), "{screen}");

    // A gate inside an RTL instance, a pin the instance lacks, a name the
    // design lacks.
    let points = [
        ("u_rf/rdata1", Some("regfile")),
        ("u_alu/u_add/0/S", Some("FA_X1")),
        ("u_alu/zz", Some("alu_core")),
        ("ghost/y", Some("alu_core")),
    ];
    h.app.set_sta(timing(vec![path(0, &points, 0.5)]));
    let rows = h.rows();
    let screen = rows.join("\n");
    assert!(rows[0].contains("[PT !"), "{}", rows[0]);
    for want in [
        "✓★  0.100   0.100  u_rf/rdata1",
        "~   0.100   0.200  u_alu/u_add/0/S",
        "✗   0.100   0.300  u_alu/zz",
        "?   0.100   0.400  ghost/y",
        "Mismatches (",
    ] {
        assert!(screen.contains(want), "{want}\n{screen}");
    }

    // Sums that do not add up are an error too.
    let mut bad = path(0, CLEAN, 0.5);
    bad.data_required_ns += 0.2;
    h.app.set_sta(timing(vec![bad]));
    let rows = h.rows();
    assert!(rows[0].contains("[PT !1]"), "{}", rows[0]);
    let screen = rows.join("\n");
    assert!(
        screen.contains("PT Parity 1 errors (parse 0, math"),
        "{screen}"
    );
    assert!(screen.contains(" Math: slack: "), "{screen}");
}

#[test]
fn an_unknown_slack_label_shows_as_printed_not_as_met() {
    let text = fs::read_to_string(fixture("fixtures/synopsys/alu_timing.rpt")).unwrap();
    let text = text.replacen("slack (MET)", "slack (UNTESTED)", 1);
    let (report, cts, audit) = parse_timing_with_audit(&text, "alu_timing.rpt").unwrap();
    let mut h = H::new(App::new(alu()), 200, 60);
    h.app.merge_timing_with_audit(report, cts, audit);
    // The MET path is the last of three, worst first.
    h.press('}');
    h.press('}');
    let rows = h.rows();
    assert!(
        rows[0].contains("3/3") && rows[0].contains("UNTESTED") && !rows[0].contains("MET"),
        "{}",
        rows[0]
    );
    assert!(
        rows.join("\n").contains("1.150 ns UNTESTED"),
        "{}",
        rows.join("\n")
    );
}

/// The first data stage of the worst path in \`text\`: its line and point.
fn first_stage(text: &str) -> (u32, String) {
    let (mut report, ..) = parse_timing_with_audit(text, "x.rpt").unwrap();
    report
        .paths
        .sort_by(|a, b| a.slack_ns.total_cmp(&b.slack_ns));
    let pt = &report.paths[0].data_points[0];
    (pt.line, pt.point.to_string())
}

/// \`Enter\` in the Inspector shows the stage's report line; again hides it.
fn preview_shows_and_hides(h: &mut H, line: u32, point: &str, threaded: bool) {
    h.focus(Focus::Inspector);
    let mark = format!("{line:>5}│");
    assert!(!h.screen().contains(&mark));
    assert!(h.key(KeyCode::Enter));
    if threaded {
        assert!(h.screen().contains(&format!("Loading line {line}...")));
        h.wait_preview();
    }
    let rows = h.rows();
    assert!(
        rows.iter().any(|r| r.contains(&mark) && r.contains(point)),
        "{mark} {point}\n{}",
        rows.join("\n")
    );
    assert!(!rows.join("\n").contains("\\r"), "{}", rows.join("\n"));
    assert!(h.key(KeyCode::Enter));
    assert!(!h.screen().contains(&mark));
}

#[test]
fn enter_previews_a_stage_from_a_file_a_gzip_and_the_lab() {
    let text = fs::read_to_string(fixture("fixtures/synopsys/alu_timing.rpt")).unwrap();
    let (line, point) = first_stage(&text);
    // CRLF line ends and a tab: the preview shows neither.
    let crlf = text.replace('\n', "\r\n").replacen("  ", "\t", 1);
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(crlf.as_bytes()).unwrap();
    for file in [
        temp("plain.rpt", crlf.as_bytes()),
        temp("packed.rpt.gz", &gz.finish().unwrap()),
    ] {
        let (report, cts, audit) = load_timing_with_audit(&file).unwrap();
        let mut h = H::new(App::new(alu()), 200, 90);
        h.app.merge_timing_with_audit(report, cts, audit);
        preview_shows_and_hides(&mut h, line, &point, true);
    }

    // The lab's report is built in: no file to read.
    let mut h = H::lesson(3, 200, 90);
    preview_shows_and_hides(&mut h, line, &point, false);

    // A report given as a string has no lines to show.
    let mut p = path(0, CLEAN, 0.5);
    p.data_points[0].line = 12;
    let mut h = H::new(App::new(alu()), 200, 60);
    h.app.set_sta(timing(vec![p]));
    h.focus(Focus::Inspector);
    h.key(KeyCode::Enter);
    let screen = h.screen();
    assert!(screen.contains("alu_timing.rpt:12 (in-memory"), "{screen}");
}

#[test]
fn enter_outside_the_inspector_still_dives() {
    let design = alu();
    let u_alu = instance(&design, "u_alu");
    let mut h = H::new(App::new(design), 160, 50);
    h.app.set_sta(timing(vec![path(0, CLEAN, 0.5)]));
    h.focus(Focus::Canvas);
    h.app.selected = Some(u_alu);
    assert!(h.key(KeyCode::Enter));
    assert_eq!(h.app.breadcrumb(), "alu_top > u_alu");
}

#[test]
fn a_hidden_pane_drops_what_it_matched_for_the_path() {
    let design = alu();
    let top = design.primary_top().unwrap();
    let phys = alu_def();
    let xprobe = CrossProbeMap::build(&design, top, &phys);
    let mut h = H::new(App::new_layout(phys, Some((design, xprobe))), 200, 70);
    h.app
        .set_sta(timing(vec![path(0, CLEAN, -0.42), path(1, CLEAN, 0.85)]));
    let view = |h: &mut H, want: ViewMode| {
        for _ in 0..5 {
            if h.app.view_mode() == want {
                return h.screen();
            }
            h.press('v');
        }
        panic!("no {want:?}");
    };
    let both = |s: &str| s.contains("Matched   schematic") && s.contains("Matched   layout");
    let screen = view(&mut h, ViewMode::Split);
    assert!(both(&screen), "{screen}");
    let screen = view(&mut h, ViewMode::Schematic);
    assert!(!screen.contains("Matched   layout"), "{screen}");
    h.press('}');
    assert!(!h.screen().contains("Matched   layout"));
    let screen = view(&mut h, ViewMode::Split);
    assert!(
        both(&screen) && screen.contains("Timing Path 2/2"),
        "{screen}"
    );
}

#[test]
fn compare_counts_the_gate_pane_too() {
    let gate = load(
        &["fixtures/synopsys/alu_syn.vg"],
        &["fixtures/synopsys/mini_stdcell.lib"],
    );
    let gate_top = gate.primary_top().unwrap();
    let mut app = App::new(alu());
    app.set_compare(gate, gate_top);
    let file = fixture("fixtures/synopsys/alu_timing.rpt");
    let (report, cts, audit) = load_timing_with_audit(&file).unwrap();
    app.merge_timing_with_audit(report, cts, audit);
    let mut h = H::new(app, 320, 100);
    assert_eq!(h.app.view_mode(), ViewMode::Split);
    h.focus(Focus::RightCanvas);
    let screen = h.screen();
    assert!(screen.contains("Matched   gate 19/19"), "{screen}");
    assert!(
        screen.contains("✓   0.400   0.460  u_rf/U_REG_0/Q"),
        "{screen}"
    );
}
