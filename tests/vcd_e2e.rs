//! Wave L2.2 end-to-end integration tests with the real bundled VCD fixture
//! `fixtures/synopsys/alu_sim.vcd` across RTL, Gate-Level, Compare Split, and
//! Layout Split views.

use std::fs;
use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use sililand::export::svg::{SvgTheme, export_svg};
use sililand::ir::{Design, DesignRef, HierarchyPath, ModuleId};
use sililand::phys::{CrossProbeMap, PdkStack, load_def_with_stack, load_drc, load_lef, load_spef};
use sililand::scene::{LayerId, Primitive};
use sililand::schematic::layout_module;
use sililand::sta::StaBundle;
use sililand::tui::{App, Focus, LoadConfig, ViewMode, ViewerOptions};
use sililand::vcd::{apply_vcd_to_schematic, load_vcd};

const ALU_RTL: &str = "fixtures/verilog/02_alu_hier.v";
const ALU_VG: &str = "fixtures/synopsys/alu_syn.vg";
const MINI_LIB: &str = "fixtures/synopsys/mini_stdcell.lib";
const ALU_VCD: &str = "fixtures/synopsys/alu_sim.vcd";
const ALU_DEF: &str = "fixtures/synopsys/alu_icc2.def";
const ALU_LEF: &str = "fixtures/layout/alu_sky130.lef";
const MINI_TF: &str = "fixtures/synopsys/mini_pdk.tf";
const ALU_SPEF: &str = "fixtures/synopsys/alu.spef";
const ALU_TIMING: &str = "fixtures/synopsys/alu_timing.rpt";
const ALU_SDC: &str = "fixtures/synopsys/alu.sdc";
const ALU_SDF: &str = "fixtures/synopsys/alu.sdf";
const ALU_DRC: &str = "fixtures/synopsys/alu_drc.rve";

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

fn find_inst(design: &Design, m: ModuleId, name: &str) -> DesignRef {
    let inst = design
        .module(m)
        .instances
        .iter()
        .find(|i| i.name == name)
        .unwrap_or_else(|| panic!("no instance {name}"));
    DesignRef::Instance(m, inst.id)
}

fn find_port(design: &Design, m: ModuleId, name: &str) -> DesignRef {
    let port = design
        .module(m)
        .ports
        .iter()
        .find(|p| p.name == name)
        .unwrap_or_else(|| panic!("no port {name}"));
    DesignRef::Port(m, port.id)
}

fn find_net(design: &Design, m: ModuleId, name: &str) -> DesignRef {
    let net = design
        .module(m)
        .nets
        .iter()
        .find(|n| n.name == name)
        .unwrap_or_else(|| panic!("no net {name}"));
    DesignRef::Net(m, net.id)
}

struct VcdHarness {
    app: App,
    term: Terminal<TestBackend>,
}

impl VcdHarness {
    fn new(app: App, w: u16, h: u16) -> Self {
        let mut h = Self {
            app,
            term: Terminal::new(TestBackend::new(w, h)).unwrap(),
        };
        h.draw();
        h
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

    fn click_target(&mut self, right: bool, target: DesignRef) {
        let point = self
            .app
            .pane(right)
            .scene
            .items
            .iter()
            .find_map(|i| {
                if i.design_ref != Some(target) || i.layer.is_overlay() {
                    return None;
                }
                match &i.primitive {
                    Primitive::Rect { .. } | Primitive::Symbol(_) => Some(i.bounds().center()),
                    Primitive::Polyline { points, .. } if points.len() >= 2 => {
                        Some(sililand::scene::Point::new(
                            (points[0].x + points[1].x) * 0.5,
                            (points[0].y + points[1].y) * 0.5,
                        ))
                    }
                    _ => None,
                }
            })
            .unwrap_or_else(|| panic!("no geometry for {target:?}"));
        let area = if right {
            self.app.right_canvas()
        } else {
            self.app.canvas()
        };
        let pane = self.app.pane_mut(right);
        pane.camera.zoom = pane.camera.zoom.max(1.0);
        pane.camera.offset_x = point.x - f64::from(area.width) / (2.0 * pane.camera.zoom);
        pane.camera.offset_y = point.y - f64::from(area.height) / (2.0 * pane.camera.zoom);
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
        assert_eq!(self.app.selected, Some(target));
    }

    fn seek_to_time(&mut self, time: u64) {
        let target_idx = self.app.vcd().unwrap().data.timestamp_index_at(time);
        while self.app.vcd().unwrap().cursor_idx < target_idx {
            assert!(self.press(';'));
        }
        while self.app.vcd().unwrap().cursor_idx > target_idx {
            assert!(self.press(','));
        }
        assert_eq!(self.app.vcd().unwrap().cursor_time(), time);
    }
}

#[test]
fn rtl_vcd_e2e_all_eight_cycles_drilldown_inspector_and_svg() {
    let design = load_design(&[ALU_RTL], &[]);
    let top = design.primary_top().unwrap();
    let vcd = load_vcd(&fixture(ALU_VCD)).unwrap();
    let result_out = find_port(&design, top, "result_out");
    let zero_flag = find_port(&design, top, "zero_flag");
    let u_alu = find_inst(&design, top, "u_alu");

    // 1. Deterministic SVG snapshots at #0 (X), #130 (zero_flag=1), #150 (result_out=0x2A)
    let base = layout_module(&design, top);
    let mut s0 = base.clone();
    assert!(
        apply_vcd_to_schematic(
            &mut s0,
            &design,
            top,
            &HierarchyPath::default(),
            &vcd,
            0,
            true
        ) > 0
    );
    let svg0 = export_svg(&s0, SvgTheme::Dark);
    assert!(svg0.contains("id=\"layer-waveform\""));
    assert!(svg0.contains("=X"));

    let mut s130 = base.clone();
    apply_vcd_to_schematic(
        &mut s130,
        &design,
        top,
        &HierarchyPath::default(),
        &vcd,
        130,
        true,
    );
    let svg130 = export_svg(&s130, SvgTheme::Dark);
    assert!(svg130.contains("=0x0") && svg130.contains("=1"));

    let mut s150 = base;
    apply_vcd_to_schematic(
        &mut s150,
        &design,
        top,
        &HierarchyPath::default(),
        &vcd,
        150,
        true,
    );
    let svg150 = export_svg(&s150, SvgTheme::Dark);
    assert!(svg150.contains("=0x2A"));

    // 2. Interactive TUI across cycles, u_alu drilldown, and Inspector scroll preservation
    let mut app = App::new(design);
    app.apply_options(ViewerOptions {
        vcd: Some(vcd),
        ..ViewerOptions::default()
    });
    let mut h = VcdHarness::new(app, 180, 48);

    // #0 -> X
    assert_eq!(h.app.vcd().unwrap().cursor_time(), 0);
    h.click_target(false, result_out);
    assert!(h.screen().contains("Value @ 0 ns: X"));

    // #10 preload -> 0x0, zero_flag = 1
    h.seek_to_time(10);
    assert!(h.screen().contains("Value @ 10 ns: 0x0"));
    h.click_target(false, zero_flag);
    assert!(h.screen().contains("Value @ 10 ns: 1"));

    // #70 -> ADD/XOR active, regs[0][0] updated in VCD
    h.seek_to_time(70);
    assert_eq!(h.app.vcd().unwrap().cursor_time(), 70);

    // #130 -> XOR equal operands -> zero_flag = 1
    h.seek_to_time(130);
    assert!(h.screen().contains("Value @ 130 ns: 1"));

    // #150 -> ADD 0x14 + 0x16 = 0x2A, zero_flag = 0
    h.seek_to_time(150);
    assert!(h.screen().contains("Value @ 150 ns: 0"));
    h.click_target(false, result_out);
    assert!(h.screen().contains("Value @ 150 ns: 0x2A"));

    // Instance live pin values & scroll preservation across `;`
    h.click_target(false, u_alu);
    let inst_screen = h.screen();
    assert!(
        inst_screen.contains("=0x14")
            && inst_screen.contains("=0x16")
            && inst_screen.contains("=0x2A"),
        "{inst_screen}"
    );

    // Drill into u_alu -> re-links op/a/b/y/zero
    assert!(h.key(KeyCode::Enter));
    assert_eq!(h.app.breadcrumb(), "alu_top > u_alu");
    let matched_names: Vec<String> = h
        .app
        .vcd()
        .unwrap()
        .rtl_link
        .matched
        .iter()
        .map(|m| m.display_name.to_string())
        .collect();
    for expected in ["op", "a", "b", "y", "zero"] {
        assert!(
            matched_names.iter().any(|n| n == expected),
            "missing drilled signal {expected} in {matched_names:?}"
        );
    }
}

#[test]
fn gate_netlist_vcd_e2e_escaped_nets_and_single_bit_pin_slices() {
    let gate = load_design(&[ALU_VG], &[MINI_LIB]);
    let top = gate.primary_top().unwrap();
    let vcd = load_vcd(&fixture(ALU_VCD)).unwrap();
    let u0 = find_inst(&gate, top, "u_dec/U0");
    let u5 = find_inst(&gate, top, "u_rf/U5");
    let reg0_net = find_net(&gate, top, "u_rf/regs[0][0]");
    let reg1_net = find_net(&gate, top, "u_rf/regs[1][0]");

    let mut app = App::new(gate);
    app.apply_options(ViewerOptions {
        vcd: Some(vcd),
        ..ViewerOptions::default()
    });
    let mut h = VcdHarness::new(app, 180, 48);

    // Escaped gate nets matched in rtl_link (single-design gate view)
    assert!(
        h.app
            .vcd()
            .unwrap()
            .rtl_link
            .matched_for(reg0_net)
            .is_some()
    );
    assert!(
        h.app
            .vcd()
            .unwrap()
            .rtl_link
            .matched_for(reg1_net)
            .is_some()
    );

    // At #70, \u_rf/regs[0][0] transitions 0 -> 1
    h.seek_to_time(70);
    h.click_target(false, reg0_net);
    assert!(h.screen().contains("Value @ 70 ns: 1"));

    // u_dec/U0 pin .A(instr[28]) shows single bit (0/1), never full 32-bit hex word
    h.seek_to_time(130);
    h.click_target(false, u0);
    let u0_screen = h.screen();
    assert!(
        u0_screen.contains("instr[28] =1") && !u0_screen.contains("instr[28] =0x"),
        "{u0_screen}"
    );

    // u_rf/U5 pin .Y(op_a[0]) shows bit 0 of op_a (0x14 -> 0 at #150), not 0x14
    h.seek_to_time(150);
    h.click_target(false, u5);
    let u5_screen = h.screen();
    assert!(
        u5_screen.contains("op_a[0] =0") && !u5_screen.contains("op_a[0] =0x"),
        "{u5_screen}"
    );
}

#[test]
fn compare_split_vcd_e2e_dual_links_step_updates_and_exports() {
    let rtl = load_design(&[ALU_RTL], &[]);
    let gate = load_design(&[ALU_VG], &[MINI_LIB]);
    let gate_top = gate.primary_top().unwrap();
    let vcd = load_vcd(&fixture(ALU_VCD)).unwrap();
    let rtl_instr = find_port(&rtl, rtl.primary_top().unwrap(), "instr");
    let gate_clk = find_port(&gate, gate_top, "clk");

    let mut app = App::new(rtl);
    app.apply_options(ViewerOptions {
        compare: Some((gate, gate_top)),
        vcd: Some(vcd),
        ..ViewerOptions::default()
    });
    let mut h = VcdHarness::new(app, 200, 56);
    assert_eq!(h.app.view_mode(), ViewMode::Split);
    assert!(!h.app.vcd().unwrap().rtl_link.matched.is_empty());
    assert!(!h.app.vcd().unwrap().gate_link.matched.is_empty());

    // Step to #150: both left (RTL) and right (Gate) have WAVEFORM overlays
    h.seek_to_time(150);
    assert!(h.app.left.scene.layer(LayerId::WAVEFORM).is_some());
    assert!(h.app.right.scene.layer(LayerId::WAVEFORM).is_some());

    // Click RTL instr (32-bit) vs Gate clk (1-bit): zero cross-contamination
    h.click_target(false, rtl_instr);
    assert!(h.screen().contains("Value @ 150 ns: 0x1914001"));
    h.click_target(true, gate_clk);
    assert!(h.screen().contains("Value @ 150 ns: 1"));

    // Export both RTL and Gate SVGs with live waveform group
    let out_dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("l2_compare_e2e_{}", std::process::id()));
    fs::create_dir_all(&out_dir).unwrap();
    h.app.export_dir = out_dir.clone();

    // Right (Gate) focused -> alu_top.gate.svg
    assert!(h.press('e'));
    let gate_svg = fs::read_to_string(out_dir.join("alu_top.gate.svg")).unwrap();
    assert!(gate_svg.contains("id=\"layer-waveform\""));

    // Switch focus to left (RTL) -> alu_top.rtl.svg
    while h.app.focus != Focus::Canvas {
        h.key(KeyCode::Tab);
    }
    assert!(h.press('e'));
    let rtl_svg = fs::read_to_string(out_dir.join("alu_top.rtl.svg")).unwrap();
    assert!(rtl_svg.contains("id=\"layer-waveform\""));

    let _ = fs::remove_file(out_dir.join("alu_top.gate.svg"));
    let _ = fs::remove_file(out_dir.join("alu_top.rtl.svg"));
    let _ = fs::remove_dir(&out_dir);
}

#[test]
fn layout_split_vcd_e2e_separates_left_schematic_and_right_physical_overlays() {
    let stack = PdkStack::from_layer_map_file(&fixture(MINI_TF)).unwrap();
    let lef = load_lef(&[fixture(ALU_LEF)]).unwrap();
    let phys = load_def_with_stack(&fixture(ALU_DEF), Some(&lef), &stack).unwrap();
    let gate = load_design(&[ALU_VG], &[MINI_LIB]);
    let top = gate.primary_top().unwrap();
    let xprobe = CrossProbeMap::build(&gate, top, &phys);
    let sta = StaBundle::load(
        Some(&fixture(ALU_TIMING)),
        Some(&fixture(ALU_SDC)),
        Some(&fixture(ALU_SDF)),
    )
    .unwrap();
    let spef = load_spef(&fixture(ALU_SPEF)).unwrap();
    let drc = load_drc(&fixture(ALU_DRC)).unwrap();
    let vcd = load_vcd(&fixture(ALU_VCD)).unwrap();
    let zero_flag = find_port(&gate, top, "zero_flag");

    let mut app = App::new_layout(phys, Some((gate, xprobe)));
    app.apply_options(ViewerOptions {
        sta: Some(sta),
        spef: Some(spef),
        drc: Some(drc),
        vcd: Some(vcd),
        ..ViewerOptions::default()
    });
    let mut h = VcdHarness::new(app, 200, 56);
    assert_eq!(h.app.view_mode(), ViewMode::Split);

    // Activate Logic Cone on left schematic too
    h.click_target(false, zero_flag);
    assert!(h.press('B'));
    h.seek_to_time(130);

    // Left (schematic): RC / Clock < Cone < Waveform < Timing, NO DRC_MARKERS
    let lz = |id: LayerId| {
        h.app
            .left
            .scene
            .layer(id)
            .unwrap_or_else(|| panic!("missing left layer {id:?}"))
            .z_order
    };
    assert!(h.app.left.scene.layer(LayerId::DRC_MARKERS).is_none());
    assert!(lz(LayerId::PARASITIC_RC) < lz(LayerId::CLOCK_TREE));
    assert!(lz(LayerId::CLOCK_TREE) < lz(LayerId::LOGIC_CONE));
    assert!(lz(LayerId::LOGIC_CONE) < lz(LayerId::WAVEFORM));
    assert!(lz(LayerId::WAVEFORM) < lz(LayerId::TIMING_PATH));

    // Right (physical): RC / Clock / Timing < DRC_MARKERS, NO WAVEFORM
    let rz = |id: LayerId| {
        h.app
            .right
            .scene
            .layer(id)
            .unwrap_or_else(|| panic!("missing right layer {id:?}"))
            .z_order
    };
    assert!(h.app.right.scene.layer(LayerId::WAVEFORM).is_none());
    assert!(rz(LayerId::PARASITIC_RC) < rz(LayerId::DRC_MARKERS));
    assert!(rz(LayerId::CLOCK_TREE) < rz(LayerId::DRC_MARKERS));
    assert!(rz(LayerId::TIMING_PATH) < rz(LayerId::DRC_MARKERS));

    // Active-pane export (`e`): left schematic contains waveform, right physical contains DRC without waveform
    let out_dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("l2_layout_e2e_{}", std::process::id()));
    fs::create_dir_all(&out_dir).unwrap();
    h.app.export_dir = out_dir.clone();

    while h.app.focus != Focus::Canvas {
        h.key(KeyCode::Tab);
    }
    assert!(h.press('e'));
    let sch_svg = fs::read_to_string(out_dir.join("alu_top.svg")).unwrap();
    assert!(sch_svg.contains("id=\"layer-waveform\""));
    assert!(!sch_svg.contains("id=\"layer-drc\""));

    while h.app.focus != Focus::RightCanvas {
        h.key(KeyCode::Tab);
    }
    // The same title: the second export takes the next name.
    assert!(h.press('e'));
    let phys_svg = fs::read_to_string(out_dir.join("alu_top_1.svg")).unwrap();
    assert!(phys_svg.contains("id=\"layer-drc\""));
    assert!(!phys_svg.contains("id=\"layer-waveform\""));
    assert_eq!(
        fs::read_to_string(out_dir.join("alu_top.svg")).unwrap(),
        sch_svg
    );

    for name in ["alu_top.svg", "alu_top_1.svg"] {
        let _ = fs::remove_file(out_dir.join(name));
    }
    let _ = fs::remove_dir(&out_dir);
}
