//! Wave L1.2 end-to-end integration tests across real bundled fixtures:
//! `fixtures/verilog/02_alu_hier.v`, `fixtures/synopsys/alu_syn.vg`,
//! `fixtures/synopsys/mini_stdcell.lib`, `fixtures/synopsys/alu.spef`, and
//! `fixtures/synopsys/alu_timing.rpt`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::Color;
use sililand::ir::{Design, DesignRef, ModuleId};
use sililand::phys::load_spef;
use sililand::render::{HalfBlockSurface, LabelMode, TerminalCaps};
use sililand::scene::{Aabb, LayerId, Primitive, Rgba};
use sililand::schematic::ConeDir;
use sililand::sta::StaBundle;
use sililand::tui::{App, LoadConfig, ViewMode, ViewerOptions};

const ALU_RTL: &str = "fixtures/verilog/02_alu_hier.v";
const ALU_VG: &str = "fixtures/synopsys/alu_syn.vg";
const MINI_LIB: &str = "fixtures/synopsys/mini_stdcell.lib";
const ALU_SPEF: &str = "fixtures/synopsys/alu.spef";
const ALU_TIMING: &str = "fixtures/synopsys/alu_timing.rpt";
const SAMPLE_GDS: &str = "fixtures/layout/sample_chip.gds";
const ALU_YOSYS: &str = "fixtures/yosys/01_alu_gates.json";

const CONE_CYAN: Color = Color::Rgb(77, 208, 255);
const COMPARE_GOLD: Rgba = Rgba::rgb(255, 214, 0);
const COMPARE_GOLD_CELL: Color = Color::Rgb(255, 214, 0);

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)
}

fn load_design(paths: &[&str], lib: &[&str]) -> Design {
    LoadConfig {
        paths: paths.iter().map(|p| fixture(p)).collect(),
        lib: lib.iter().map(|p| fixture(p)).collect(),
        ..LoadConfig::default()
    }
    .load()
    .unwrap()
}

fn find_port(design: &Design, m: ModuleId, name: &str) -> DesignRef {
    let p = design
        .module(m)
        .ports
        .iter()
        .find(|p| p.name == name)
        .unwrap_or_else(|| panic!("missing port {name}"));
    DesignRef::Port(m, p.id)
}

fn find_inst(design: &Design, m: ModuleId, name: &str) -> DesignRef {
    let i = design
        .module(m)
        .instances
        .iter()
        .find(|i| i.name == name)
        .unwrap_or_else(|| panic!("missing instance {name}"));
    DesignRef::Instance(m, i.id)
}

fn find_net(design: &Design, m: ModuleId, name: &str) -> DesignRef {
    let n = design
        .module(m)
        .nets
        .iter()
        .find(|n| n.name == name)
        .unwrap_or_else(|| panic!("missing net {name}"));
    DesignRef::Net(m, n.id)
}

struct E2eHarness {
    app: App,
    term: Terminal<TestBackend>,
}

impl E2eHarness {
    fn new(app: App, w: u16, h: u16) -> Self {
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

    fn screen(&mut self) -> String {
        self.draw().join("\n")
    }

    fn key(&mut self, code: KeyCode) -> bool {
        let used = self.app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        self.draw();
        used
    }

    fn press(&mut self, c: char) -> bool {
        self.key(KeyCode::Char(c))
    }

    fn item_bounds(&self, right: bool, target: DesignRef) -> Aabb {
        self.app
            .pane(right)
            .scene
            .items
            .iter()
            .filter(|i| i.design_ref == Some(target) && !i.layer.is_overlay())
            .filter_map(|i| i.try_bounds())
            .reduce(Aabb::union)
            .unwrap_or_else(|| panic!("target {target:?} not found on pane right={right}"))
    }

    fn click_point(&self, right: bool, target: DesignRef) -> sililand::scene::Point {
        for item in &self.app.pane(right).scene.items {
            if item.design_ref != Some(target) || item.layer.is_overlay() {
                continue;
            }
            match &item.primitive {
                Primitive::Rect { .. } | Primitive::Symbol(_) => {
                    return item.bounds().center();
                }
                Primitive::Polyline { points, .. } if points.len() >= 2 => {
                    return sililand::scene::Point::new(
                        (points[0].x + points[1].x) * 0.5,
                        (points[0].y + points[1].y) * 0.5,
                    );
                }
                _ => {}
            }
        }
        self.item_bounds(right, target).center()
    }

    fn click_target(&mut self, right: bool, target: DesignRef) {
        let center = self.click_point(right, target);
        let area = if right {
            self.app.right_canvas()
        } else {
            self.app.canvas()
        };
        let pane = self.app.pane_mut(right);
        pane.camera.zoom = pane.camera.zoom.max(1.0);
        pane.camera.offset_x = center.x - f64::from(area.width) / (2.0 * pane.camera.zoom);
        pane.camera.offset_y = center.y - f64::from(area.height) / (2.0 * pane.camera.zoom);
        self.draw();
        let col = area.x + area.width / 2;
        let row = area.y + area.height / 2;
        for kind in [
            MouseEventKind::Down(MouseButton::Left),
            MouseEventKind::Up(MouseButton::Left),
        ] {
            self.app.handle_mouse(MouseEvent {
                kind,
                column: col,
                row,
                modifiers: KeyModifiers::NONE,
            });
        }
        self.draw();
        assert_eq!(
            self.app.selected,
            Some(target),
            "click failed on {target:?}"
        );
    }

    fn has_canvas_color(&self, right: bool, color: Color, check_bg: bool) -> bool {
        let area = if right {
            self.app.right_canvas()
        } else {
            self.app.canvas()
        };
        let buf = self.term.backend().buffer();
        for y in area.y..area.y + area.height {
            for x in area.x..area.x + area.width {
                let cell = &buf[(x, y)];
                if cell.fg == color || (check_bg && cell.bg == color) {
                    return true;
                }
            }
        }
        false
    }
}

#[test]
fn gate_netlist_logic_cone_e2e_scene_buffer_and_pg_invariance() {
    // 1. BoxSurface: real alu_syn.vg + mini_stdcell.lib
    let design = load_design(&[ALU_VG], &[MINI_LIB]);
    let top = design.primary_top().unwrap();
    let zero_flag = find_port(&design, top, "zero_flag");
    let r0 = design
        .module(top)
        .instances
        .iter()
        .find(|i| i.name == "u_rf/U_REG_0")
        .unwrap()
        .id;
    let r1 = design
        .module(top)
        .instances
        .iter()
        .find(|i| i.name == "u_rf/U_REG_1")
        .unwrap()
        .id;
    let clk = design
        .module(top)
        .ports
        .iter()
        .find(|p| p.name == "clk")
        .unwrap()
        .id;

    let mut h = E2eHarness::new(App::new(design), 160, 48);
    h.click_target(false, zero_flag);
    assert!(h.press('B'));

    // Scene & data assertions
    let cone = h.app.cone.as_ref().expect("active Fanin cone");
    assert_eq!(cone.dir, ConeDir::Fanin);
    assert_eq!(cone.fanin_instances.len(), 19);
    assert_eq!(cone.fanin_nets.len(), 19);
    assert_eq!(cone.fanin_depth, 7);
    assert!(cone.fanin_seq_stops.contains(&r0) && cone.fanin_seq_stops.contains(&r1));
    assert!(!cone.fanin_ports.contains(&clk));

    let layer = h
        .app
        .left
        .scene
        .layer(LayerId::LOGIC_CONE)
        .expect("LOGIC_CONE layer");
    assert_eq!(layer.z_order, 910);
    let cone_items: Vec<_> = h
        .app
        .left
        .scene
        .items
        .iter()
        .filter(|i| i.layer == LayerId::LOGIC_CONE)
        .collect();
    assert!(!cone_items.is_empty());
    assert!(cone_items.iter().all(|i| i.design_ref.is_none()));
    let ff_labels: Vec<_> = cone_items
        .iter()
        .filter_map(|i| match &i.primitive {
            Primitive::Label { pos, text, .. } if text == "[FF]" => Some(*pos),
            _ => None,
        })
        .collect();
    assert_eq!(ff_labels.len(), 2, "two sequential stop [FF] labels");

    // Inspector & top-bar badge
    let screen = h.screen();
    assert!(screen.contains("[Cone: In]"), "{screen}");
    assert!(screen.contains("Logic Cone"), "{screen}");
    assert!(screen.contains("19 cells"), "{screen}");
    assert!(screen.contains("depth 7"), "{screen}");

    // Buffer assertion: un-dimmed Cyan on BoxSurface
    assert!(
        h.has_canvas_color(false, CONE_CYAN, false),
        "BoxSurface must render un-dimmed Cyan cone geometry"
    );

    // Explicit camera over an [FF] marker with LabelMode::All verifies "[FF]" text on buffer
    h.app.label_mode = LabelMode::All;
    let area = h.app.canvas();
    h.app.left.camera.zoom = 1.0;
    h.app.left.camera.offset_x = ff_labels[0].x - f64::from(area.width) / 2.0;
    h.app.left.camera.offset_y = ff_labels[0].y - f64::from(area.height) / 2.0;
    let ff_screen = h.screen();
    assert!(
        ff_screen.contains("[FF]"),
        "expected [FF] marker in canvas buffer:\n{ff_screen}"
    );
    h.app.label_mode = LabelMode::Auto;

    // P toggle (show_pg = true) preserves 19 cells / 19 nets
    assert!(h.press('P'));
    assert!(h.app.show_pg);
    let cone_pg = h.app.cone.as_ref().expect("cone remains after P");
    assert_eq!(cone_pg.fanin_instances.len(), 19);
    assert_eq!(cone_pg.fanin_nets.len(), 19);

    // F adds Fanout -> Both; Esc clears everything cleanly
    assert!(h.press('F'));
    assert_eq!(h.app.cone_dir(false), ConeDir::Both);
    assert!(h.screen().contains("[Cone: In+Out]"));
    assert!(h.key(KeyCode::Esc));
    assert_eq!(h.app.selected, None);
    assert_eq!(h.app.cone, None);
    assert!(h.app.left.scene.layer(LayerId::LOGIC_CONE).is_none());

    // 2. HalfBlockSurface: verify fg or bg Cyan rendering
    let design_hb = load_design(&[ALU_VG], &[MINI_LIB]);
    let top_hb = design_hb.primary_top().unwrap();
    let zf_hb = find_port(&design_hb, top_hb, "zero_flag");
    let app_hb = App::with_surface(
        design_hb,
        TerminalCaps::default(),
        Box::<HalfBlockSurface>::default(),
    );
    let mut hb = E2eHarness::new(app_hb, 160, 48);
    hb.click_target(false, zf_hb);
    hb.press('B');
    assert!(
        hb.has_canvas_color(false, CONE_CYAN, true),
        "HalfBlockSurface must render Cyan cone in fg or bg"
    );
}

#[test]
fn rtl_vs_gate_compare_split_e2e_highlights_crossprobe_overlays_and_svg() {
    let rtl = load_design(&[ALU_RTL], &[]);
    let gate = load_design(&[ALU_VG], &[MINI_LIB]);
    let rtl_top = rtl.primary_top().unwrap();
    let gate_top = gate.primary_top().unwrap();
    let u_alu = find_inst(&rtl, rtl_top, "u_alu");
    let u_rf = find_inst(&rtl, rtl_top, "u_rf");
    let u_reg_0 = find_inst(&gate, gate_top, "u_rf/U_REG_0");
    let internal_net = find_net(&gate, gate_top, "u_rf/regs[0][0]");
    let gate_zero = find_port(&gate, gate_top, "zero_flag");

    let mut app = App::new(rtl);
    app.apply_options(ViewerOptions {
        compare: Some((gate, gate_top)),
        ..ViewerOptions::default()
    });
    let mut h = E2eHarness::new(app, 200, 60);

    // Opens in [Compare] Split with no P&R HUD
    assert_eq!(h.app.view_mode(), ViewMode::Split);
    let initial = h.screen();
    assert!(initial.contains("[Compare]"), "{initial}");
    assert!(!initial.contains("P&R HUD"), "{initial}");
    assert!(!initial.contains("HPWL"), "{initial}");

    // Click u_alu on left -> 11 gold double-border frames matching u_alu/* on right
    h.click_target(false, u_alu);
    let gold_frames = |app: &App| -> Vec<Aabb> {
        app.right
            .scene
            .items
            .iter()
            .filter_map(|i| match &i.primitive {
                Primitive::Rect {
                    min,
                    max,
                    fill: None,
                    stroke,
                    double_border: true,
                } if i.layer == LayerId::LOGIC_CONE && *stroke == COMPARE_GOLD => {
                    Some(Aabb::new(min.x, min.y, max.x, max.y))
                }
                _ => None,
            })
            .collect()
    };
    let alu_frames = gold_frames(&h.app);
    assert_eq!(alu_frames.len(), 11, "11 gold frames for u_alu/*");
    let expected_alu_union = h
        .app
        .compare
        .as_ref()
        .unwrap()
        .map
        .gate_matches(u_alu)
        .iter()
        .map(|&r| h.item_bounds(true, r))
        .reduce(Aabb::union)
        .unwrap();
    let actual_alu_union = alu_frames.iter().copied().reduce(Aabb::union).unwrap();
    assert!((actual_alu_union.min_x - expected_alu_union.min_x).abs() < 1e-6);
    assert!((actual_alu_union.max_x - expected_alu_union.max_x).abs() < 1e-6);
    assert!((actual_alu_union.min_y - expected_alu_union.min_y).abs() < 1e-6);
    assert!((actual_alu_union.max_y - expected_alu_union.max_y).abs() < 1e-6);

    // Inspector shows 11 gates (0 seq, 11 comb), 15.694 area, and gate kinds
    let alu_screen = h.screen();
    let alu_norm = alu_screen.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        alu_norm.contains("11 gates (0 seq, 11") && alu_norm.contains("comb)"),
        "{alu_screen}"
    );
    assert!(alu_screen.contains("15.694"), "{alu_screen}");
    assert!(
        alu_screen.contains("ADD") && alu_screen.contains("MUX") && alu_screen.contains("INV"),
        "{alu_screen}"
    );
    // Buffer renders gold double-border cells on right canvas
    assert!(
        h.has_canvas_color(true, COMPARE_GOLD_CELL, false),
        "right BoxSurface must render gold compare highlight"
    );

    // `c` centers right pane on the 11-gate union bbox
    assert!(h.press('c'));
    let rc = h.app.right_canvas();
    let got_center = h
        .app
        .right
        .camera
        .screen_to_world(f64::from(rc.width) / 2.0, f64::from(rc.height) / 2.0);
    let want_center = expected_alu_union.center();
    assert!((got_center.x - want_center.x).abs() < 0.5);
    assert!((got_center.y - want_center.y).abs() < 0.5);

    // Switch to u_rf (1->N to another 1->N) -> right frames switch to 9
    h.click_target(false, u_rf);
    assert_eq!(gold_frames(&h.app).len(), 9, "9 gold frames for u_rf/*");

    // Click u_rf/U_REG_0 on right -> left highlights u_rf, Inspector reads Gate Liberty meta
    h.click_target(true, u_reg_0);
    assert!(h.app.compare.as_ref().unwrap().selected_is_gate);
    let reg_screen = h.screen();
    assert!(reg_screen.contains("DFFR_X1"), "{reg_screen}");
    assert!(reg_screen.contains("5.320"), "{reg_screen}");
    assert!(reg_screen.contains("FlipFlop"), "{reg_screen}");
    assert!(reg_screen.contains("Mapped RTL"), "{reg_screen}");
    assert!(reg_screen.contains("u_rf"), "{reg_screen}");

    // Click internal gate NetId(12) (\u_rf/regs[0][0]) -> zero panic, Inspector reads Gate net
    h.click_target(true, internal_net);
    let net_screen = h.screen();
    assert!(net_screen.contains("u_rf/regs[0][0]"), "{net_screen}");

    // Gate-pane B cone on zero_flag coexists with Compare
    h.click_target(true, gate_zero);
    assert!(h.press('B'));
    let gate_cone = h
        .app
        .compare
        .as_ref()
        .unwrap()
        .cone
        .as_ref()
        .expect("gate cone active");
    assert_eq!(gate_cone.fanin_instances.len(), 19);

    // Attach SPEF + STA timing report and cycle v: Split -> Gate -> RTL -> Split
    let spef = load_spef(&fixture(ALU_SPEF)).unwrap();
    let sta = StaBundle::load(Some(&fixture(ALU_TIMING)), None, None).unwrap();
    h.app.set_spef(spef);
    h.app.set_sta(sta);
    h.key(KeyCode::Esc);

    // v #1: solo Gate with STA + SPEF and empty-selection Gate overview/title
    assert!(h.press('v'));
    assert_eq!(h.app.view_mode(), ViewMode::Schematic);
    assert!(h.app.compare.as_ref().unwrap().solo_gate);
    let gate_solo = h.screen();
    let gate_top_line = gate_solo.lines().next().unwrap_or("");
    assert!(
        gate_top_line.contains(" ─ [Gate] ")
            && gate_top_line.contains("[STA:")
            && gate_top_line.contains("[RC: ON]")
            && gate_top_line.contains("alu_top"),
        "{gate_top_line}"
    );
    assert!(gate_solo.contains("Instances 27"), "{gate_solo}");
    assert!(h.press('w'));
    assert!(h.press('w'));
    assert!(h.press('t'));
    assert!(h.press('t'));

    // Export distinct SVG filenames in Compare mode under CARGO_TARGET_TMPDIR
    let out_dir =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("l1_e2e_{}", std::process::id()));
    fs::create_dir_all(&out_dir).unwrap();
    h.app.export_dir = out_dir.clone();
    assert!(h.press('e')); // solo Gate -> alu_top.gate.svg
    assert!(out_dir.join("alu_top.gate.svg").is_file());

    // v #2: solo RTL
    assert!(h.press('v'));
    assert_eq!(h.app.view_mode(), ViewMode::Schematic);
    assert!(!h.app.compare.as_ref().unwrap().solo_gate);
    assert!(h.press('e')); // solo RTL -> alu_top.rtl.svg
    assert!(out_dir.join("alu_top.rtl.svg").is_file());

    // v #3: back to Split
    assert!(h.press('v'));
    assert_eq!(h.app.view_mode(), ViewMode::Split);

    let _ = fs::remove_file(out_dir.join("alu_top.gate.svg"));
    let _ = fs::remove_file(out_dir.join("alu_top.rtl.svg"));
    let _ = fs::remove_dir(&out_dir);
}

#[test]
fn cli_compare_help_token_placement_and_upfront_refusals() {
    let bin = env!("CARGO_BIN_EXE_sililand");
    let count_opt = |help: &str, token: &str| -> usize {
        help.lines()
            .filter(|line| {
                let trimmed = line.trim_start();
                trimmed == token
                    || trimmed.starts_with(&format!("{token} "))
                    || trimmed.starts_with(&format!("{token}="))
            })
            .count()
    };

    for sub in [&[][..], &["schematic"][..]] {
        let out = Command::new(bin).args(sub).arg("--help").output().unwrap();
        assert!(out.status.success());
        let text = String::from_utf8_lossy(&out.stdout);
        assert_eq!(count_opt(&text, "--compare"), 1, "{sub:?}\n{text}");
        assert_eq!(count_opt(&text, "--compare-top"), 1, "{sub:?}\n{text}");
    }
    for sub in ["pnr", "layout", "flow", "export"] {
        let out = Command::new(bin).args([sub, "--help"]).output().unwrap();
        assert!(out.status.success());
        let text = String::from_utf8_lossy(&out.stdout);
        assert_eq!(count_opt(&text, "--compare"), 0, "{sub}\n{text}");
        assert_eq!(count_opt(&text, "--compare-top"), 0, "{sub}\n{text}");
    }

    let cases: [(&str, Vec<PathBuf>, &str); 5] = [
        (
            "layout primary with --compare",
            vec![fixture(SAMPLE_GDS), "--compare".into(), fixture(ALU_VG)],
            "--compare",
        ),
        (
            "orphan --compare-top",
            vec![fixture(ALU_RTL), "--compare-top".into(), "alu_top".into()],
            "--compare-top",
        ),
        (
            "layout path in --compare",
            vec![fixture(ALU_RTL), "--compare".into(), fixture(SAMPLE_GDS)],
            "not a physical layout",
        ),
        (
            "mixed JSON in --compare",
            vec![
                fixture(ALU_RTL),
                "--compare".into(),
                fixture(ALU_VG),
                fixture(ALU_YOSYS),
            ],
            "single Yosys JSON",
        ),
        (
            "multi-Verilog parse failure in --compare",
            vec![
                fixture(ALU_RTL),
                "--compare".into(),
                fixture(ALU_VG),
                fixture(MINI_LIB),
            ],
            "mini_stdcell.lib",
        ),
    ];
    for (label, args, needle) in cases {
        let out = Command::new(bin).args(&args).output().unwrap();
        assert!(!out.status.success(), "{label} unexpectedly succeeded");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains(needle),
            "{label}: expected `{needle}` in stderr:\n{stderr}"
        );
    }
}
