//! Track H1-5: the ORFS dogfood fixes (#4, #8, #9, #10, #13), the DEF die
//! area readout and the click that picks a component a box does not select.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use sililand::ir::DesignRef;
use sililand::phys::{
    PdkPreset, PdkStack, PhysGeom, PhysRef, PhysShape, PhysicalLayout, chip_aabb_to_world,
    die_area_bounds, load_def, load_lef, parse_def_with_stack,
};
use sililand::power::parse_report_power;
use sililand::scene::Aabb;
use sililand::sta::{StaBundle, load_timing_with_cts};
use sililand::tui::App;

/// OpenSTA `report_power` of the ORFS gcd design: its Group table only.
const GCD_POWER: &str = "\
Group                  Internal  Switching    Leakage      Total
                          Power      Power      Power      Power (Watts)
----------------------------------------------------------------
Sequential           1.6590e-03 1.4651e-04 3.5122e-10 1.8056e-03  19.4%
Combinational        3.5348e-03 2.6761e-03 1.8634e-09 6.2108e-03  66.8%
Clock                7.3390e-04 5.4189e-04 6.1183e-11 1.2758e-03  13.7%
Macro                0.0000e+00 0.0000e+00 0.0000e+00 0.0000e+00   0.0%
Pad                  0.0000e+00 0.0000e+00 0.0000e+00 0.0000e+00   0.0%
----------------------------------------------------------------
Total                5.9277e-03 3.3645e-03 2.2758e-09 9.2922e-03 100.0%
                          63.8%      36.2%       0.0%
";

/// An ORFS-style constraint file: every value a Tcl variable.
const TCL_SDC: &str = "\
current_design gcd
set clk_name core_clock
set clk_port_name clk
set clk_period 1.1
set clk_port [get_ports $clk_port_name]
create_clock -name $clk_name -period $clk_period $clk_port
";

const SDC_HINT: &str =
    "hint: sililand reads expanded static SDC (e.g. write_sdc / 6_final.sdc), not Tcl-variable SDC";

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn fixture(rel: &str) -> PathBuf {
    root().join("fixtures").join(rel)
}

/// A directory of this test run's own, removed with its files when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("h1_dogfood_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, text).unwrap();
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn sililand(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sililand"))
        .args(args)
        .current_dir(root())
        .env_remove("TMUX")
        .output()
        .unwrap()
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn alu_def() -> PhysicalLayout {
    let lef = load_lef(&[fixture("layout/alu_sky130.lef")]).unwrap();
    load_def(
        &fixture("layout/alu_sky130.def"),
        Some(&lef),
        PdkPreset::Sky130,
    )
    .unwrap()
}

fn def(body: &str) -> PhysicalLayout {
    let text =
        format!("VERSION 5.8 ;\nDESIGN chip ;\nUNITS DISTANCE MICRONS 1000 ;\n{body}END DESIGN\n");
    parse_def_with_stack(
        &text,
        "chip",
        None,
        &PdkStack::from_preset(PdkPreset::Sky130),
    )
    .unwrap()
}

fn draw(app: &mut App, term: &mut Terminal<TestBackend>) -> String {
    term.draw(|f| app.render(f)).unwrap();
    let buf = term.backend().buffer();
    (0..buf.area.height)
        .map(|y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn press(app: &mut App, c: char) {
    app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
}

// ---------------------------------------------------------------- #4

#[test]
fn e_twice_saves_a_second_svg_beside_the_first() {
    let tmp = TempDir::new("export");
    let mut app = App::new_layout(alu_def(), None);
    app.export_dir = tmp.0.clone();
    let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
    draw(&mut app, &mut term);

    press(&mut app, 'e');
    let first = tmp.0.join("alu_top.svg");
    assert_eq!(app.status, format!("Saved {}", first.display()));
    let svg = fs::read_to_string(&first).unwrap();
    press(&mut app, 'e');
    let second = tmp.0.join("alu_top_1.svg");
    assert_eq!(app.status, format!("Saved {}", second.display()));
    assert_eq!(fs::read_to_string(&second).unwrap(), svg);
    assert_eq!(fs::read_to_string(&first).unwrap(), svg, "kept as it was");
}

// ---------------------------------------------------------------- #8

#[test]
fn a_tcl_variable_sdc_is_refused_with_what_sdc_is_read() {
    let tmp = TempDir::new("sdc");
    let sdc = tmp.file("constraint.sdc", TCL_SDC);
    let out = tmp.0.join("alu.svg");
    let o = sililand(&[
        "export",
        "fixtures/verilog/02_alu_hier.v",
        "--sdc",
        s(&sdc),
        "-o",
        s(&out),
    ]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(!o.status.success(), "{err}");
    assert!(
        err.contains(&format!("no supported SDC constraints found\n{SDC_HINT}")),
        "{err}"
    );
    assert!(!out.exists());
}

// ---------------------------------------------------------------- #9

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * b.abs()
}

#[test]
fn an_opensta_group_summary_is_the_design_total_and_no_cell() {
    let map = parse_report_power(GCD_POWER, "gcd_power.rpt").unwrap();
    let s = &map.summary;
    assert!(close(s.internal_w.unwrap(), 5.9277e-3), "{s:?}");
    assert!(close(s.switching_w.unwrap(), 3.3645e-3), "{s:?}");
    assert!(close(s.leakage_w.unwrap(), 2.2758e-9), "{s:?}");
    assert!(close(s.total_w.unwrap(), 9.2922e-3), "{s:?}");
    assert!(map.cell_power_w.is_empty(), "{:?}", map.cell_power_w);

    // `A` names the total of the report it draws.
    let mut app = App::new_layout(alu_def(), None);
    app.set_activity(map);
    press(&mut app, 'A');
    assert_eq!(app.status, "Activity: Power (9.292 mW)");
}

#[test]
fn export_says_once_why_a_group_summary_paints_nothing() {
    let tmp = TempDir::new("power");
    let power = tmp.file("gcd_power.rpt", GCD_POWER);
    let out = tmp.0.join("alu.svg");
    let o = sililand(&[
        "export",
        "fixtures/layout/alu_sky130.def",
        "--lef",
        "fixtures/layout/alu_sky130.lef",
        "--power",
        s(&power),
        "-o",
        s(&out),
    ]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{err}");
    assert_eq!(err.matches("warning:").count(), 1, "{err}");
    assert!(
        err.contains("9.2922e-3 W") && err.contains("no per-instance rows"),
        "{err}"
    );
    assert!(fs::read_to_string(&out).unwrap().starts_with("<svg"));
}

// ---------------------------------------------------------------- #10

#[test]
fn clock_skews_follow_their_paths_sorted_worst_first() {
    let rpt = fixture("synopsys/alu_timing.rpt");
    let (timing, cts) = load_timing_with_cts(&rpt).unwrap();
    let raw: Vec<bool> = cts.path_skews.iter().map(Option::is_some).collect();
    assert_eq!(raw, [true, false, true]);
    let sorted = |app: &App| {
        let sta = app.sta.as_ref().unwrap();
        let slacks: Vec<f64> = (sta.bundle.timing.as_ref().unwrap().paths.iter())
            .map(|p| p.slack_ns)
            .collect();
        let skews: Vec<bool> = (app.cts_report().unwrap().path_skews.iter())
            .map(Option::is_some)
            .collect();
        (sta.path_order.clone(), slacks, skews, sta.active_path)
    };
    let want = (
        vec![0, 2, 1],
        vec![-0.42, -0.08, 1.15],
        vec![true, true, false],
        0,
    );

    // Read after the viewer showed, with its latencies.
    let mut app = App::new_layout(alu_def(), None);
    app.merge_timing_with_cts(timing.clone(), cts.clone());
    assert_eq!(sorted(&app), want);

    // Given at the start, then the latencies: sorted once, the skews once.
    let mut app = App::new_layout(alu_def(), None);
    app.set_sta(StaBundle {
        timing: Some(timing),
        ..StaBundle::default()
    });
    app.set_cts_report(cts);
    assert_eq!(sorted(&app), want);
    assert!(!app.show_cts_skew(), "attaching keeps the skew hidden");
}

/// `alu_timing.rpt` with its paths in the order 1, 0, 2: the worst second.
fn worst_second(tmp: &TempDir) -> PathBuf {
    let text = fs::read_to_string(fixture("synopsys/alu_timing.rpt")).unwrap();
    let at: Vec<usize> = text
        .match_indices("  Startpoint:")
        .map(|(i, _)| i)
        .collect();
    let [a, b, c] = at[..] else { panic!("{at:?}") };
    let moved = [&text[..a], &text[b..c], &text[a..b], &text[c..]].concat();
    tmp.file("worst_second.rpt", &moved)
}

#[test]
fn export_draws_the_first_worst_path() {
    let tmp = TempDir::new("worst");
    let rpt = worst_second(&tmp);
    let layout = tmp.0.join("layout.svg");
    let schematic = tmp.0.join("schematic.svg");
    let runs = [
        vec![
            "export",
            "fixtures/layout/alu_sky130.def",
            "--lef",
            "fixtures/layout/alu_sky130.lef",
            "--timing",
            s(&rpt),
            "-o",
            s(&layout),
        ],
        vec![
            "export",
            "fixtures/synopsys/alu_syn.vg",
            "--lib",
            "fixtures/synopsys/mini_stdcell.lib",
            "--timing",
            s(&rpt),
            "-o",
            s(&schematic),
        ],
    ];
    for (args, out) in runs.iter().zip([&layout, &schematic]) {
        let o = sililand(args);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let svg = fs::read_to_string(out).unwrap();
        assert!(svg.contains("slack -0.42ns"), "{args:?}");
        assert!(!svg.contains("slack 1.15ns"), "{args:?}");
    }
}

// ---------------------------------------------------------------- #13 and DIEAREA

/// `n` components without LEF, the last outside a 100 um die.
fn chip_of(n: usize) -> PhysicalLayout {
    let mut body = String::from("DIEAREA ( 0 0 ) ( 100000 100000 ) ;\n");
    body += &format!("COMPONENTS {n} ;\n");
    for i in 0..n - 1 {
        let (x, y) = (i % 40 * 2000, i / 40 * 4000);
        body += &format!("- c{i} CELL + PLACED ( {x} {y} ) N ;\n");
    }
    body += &format!("- c{} CELL + PLACED ( 150000 50000 ) N ;\n", n - 1);
    body += "END COMPONENTS\n";
    def(&body)
}

#[test]
fn chip_fields_keep_a_space_after_a_ten_column_label() {
    let phys = chip_of(813);
    let (cells, layers, die) = (phys.cells.len(), phys.layers.len(), phys.bounds);
    let mut app = App::new_layout(phys, None);
    let mut term = Terminal::new(TestBackend::new(160, 50)).unwrap();
    let screen = draw(&mut app, &mut term);
    assert!(screen.contains("Components 813"), "{screen}");
    // Shorter labels still pad to 10 columns.
    assert!(
        screen.contains(&format!("{:<10}{cells}", "Cells")),
        "{screen}"
    );
    assert!(
        screen.contains(&format!("{:<10}{layers}", "Layers")),
        "{screen}"
    );
    // The die is the DIEAREA, not everything drawn.
    assert!(
        screen.contains("Die       100.000 × 100.000 μm"),
        "{screen}"
    );
    let drawn = format!("{:.3} × {:.3} μm", die.width(), die.height());
    assert!(!screen.contains(&drawn), "{screen}");
}

#[test]
fn the_die_is_the_top_cell_outline_it_owns_by_itself() {
    let world = |x0, y0, x1, y1| chip_aabb_to_world(Aabb::new(x0, y0, x1, y1));
    let comp = "COMPONENTS 1 ;\n- c0 CELL + PLACED ( 60000 30000 ) N ;\nEND COMPONENTS\n";

    let rect = def(&format!("DIEAREA ( 0 0 ) ( 40000 20000 ) ;\n{comp}"));
    assert_eq!(die_area_bounds(&rect), world(0.0, 0.0, 40.0, 20.0));
    assert_ne!(die_area_bounds(&rect), rect.bounds);

    let polygon = "DIEAREA ( 0 0 ) ( 40000 0 ) ( 40000 20000 ) ( 20000 20000 ) ( 20000 40000 ) ( 0 40000 ) ;\n";
    let polygon = def(&format!("{polygon}{comp}"));
    assert_eq!(die_area_bounds(&polygon), world(0.0, 0.0, 40.0, 40.0));

    // A component's own outline on the boundary layer is no die.
    let mut owned = def(comp);
    let boundary = (owned.layers.iter())
        .find(|l| l.name == "prBoundary")
        .unwrap()
        .id;
    let top = owned.top_cell;
    owned.cells[top].shapes.push(PhysShape {
        layer: boundary,
        ref_id: Some(PhysRef::Component(0)),
        geom: PhysGeom::Rect(Aabb::new(60.0, 30.0, 61.0, 31.0)),
    });
    assert_eq!(die_area_bounds(&owned), owned.bounds);
}

// ---------------------------------------------------------------- click pick

#[test]
fn a_click_on_a_box_that_selects_nothing_picks_the_component_under_it() {
    let phys = alu_def();
    let comp = (phys.components.iter())
        .find(|c| c.inst_name == "u_alu")
        .unwrap();
    let (id, at) = (comp.id, comp.bbox.center());
    let mut app = App::new_layout(phys, None);
    let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
    draw(&mut app, &mut term);
    let area = app.canvas();
    let pane = app.pane_mut(false);
    pane.camera.offset_x = at.x - f64::from(area.width) / (2.0 * pane.camera.zoom);
    pane.camera.offset_y = at.y - f64::from(area.height) / (2.0 * pane.camera.zoom);
    draw(&mut app, &mut term);
    // As a placement collapsed into a cluster box: drawn, selecting nothing.
    for item in &mut app.pane_mut(false).scene.items {
        item.design_ref = None;
    }
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        app.handle_mouse(MouseEvent {
            kind,
            column: area.x + area.width / 2,
            row: area.y + area.height / 2,
            modifiers: KeyModifiers::NONE,
        });
    }
    assert_eq!(app.selected, Some(DesignRef::PhysicalCell(id)));
}
