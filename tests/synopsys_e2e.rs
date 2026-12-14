//! End-to-end Phase S1 integration tests exercising all four tracks together on
//! the real `fixtures/synopsys/{mini_stdcell.lib,alu_syn.vg}` learning fixtures.

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use sililand::ir::{DesignRef, GateKind, ModuleKind, NetKind, PortDir, SeqKind};
use sililand::liberty::load_liberty;
use sililand::phys::{CrossProbeMap, PdkPreset, PhysRef, load_def};
use sililand::pnr::{self, PnrConfig};
use sililand::render::{FrameContext, RenderSurface, SurfaceKind, TerminalCaps};
use sililand::scene::{Camera, Primitive, Scene};
use sililand::schematic;
use sililand::tui::{App, LoadConfig};

fn fixture(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel)
}

#[derive(Default)]
struct SpySurface {
    gens: Arc<Mutex<Vec<u64>>>,
}

impl RenderSurface for SpySurface {
    fn kind(&self) -> SurfaceKind {
        SurfaceKind::Box
    }

    fn render(
        &mut self,
        _scene: &Scene,
        _camera: &Camera,
        _selected: Option<DesignRef>,
        _area: Rect,
        _buf: &mut Buffer,
        ctx: FrameContext,
    ) {
        self.gens.lock().unwrap().push(ctx.scene_gen);
    }
}

fn buffer_text(terminal: &Terminal<TestBackend>) -> String {
    let buf = terminal.backend().buffer();
    let area = buf.area;
    let mut out = String::new();
    for y in area.y..area.y + area.height {
        for x in area.x..area.x + area.width {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

#[test]
fn full_synopsys_s1_pipeline_on_real_learning_fixtures() {
    let lib_path = fixture("fixtures/synopsys/mini_stdcell.lib");
    let vg_path = fixture("fixtures/synopsys/alu_syn.vg");

    // 1. Track S1-A: real streaming Liberty parse on `mini_stdcell.lib`.
    let lib = load_liberty(std::slice::from_ref(&lib_path)).unwrap();
    assert_eq!(lib.len(), 18);
    assert_eq!(lib.get("INV_X1").unwrap().gate_kind, GateKind::Not);
    assert_eq!(lib.get("NAND2_X1").unwrap().gate_kind, GateKind::Nand);
    assert_eq!(lib.get("NOR2_X1").unwrap().gate_kind, GateKind::Nor);
    assert_eq!(lib.get("AND2_X1").unwrap().gate_kind, GateKind::And);
    assert_eq!(lib.get("OR2_X1").unwrap().gate_kind, GateKind::Or);
    assert_eq!(lib.get("XOR2_X1").unwrap().gate_kind, GateKind::Xor);
    assert_eq!(lib.get("XNOR2_X1").unwrap().gate_kind, GateKind::Xnor);
    assert_eq!(lib.get("MUX2_X1").unwrap().gate_kind, GateKind::Mux);
    assert_eq!(lib.get("MUX4_X1").unwrap().gate_kind, GateKind::Mux);
    assert_eq!(lib.get("HA_X1").unwrap().gate_kind, GateKind::Add);
    assert_eq!(lib.get("FA_X1").unwrap().gate_kind, GateKind::Add);
    assert_eq!(lib.get("AOI21_X1").unwrap().gate_kind, GateKind::Other);
    assert_eq!(lib.get("DFFR_X1").unwrap().gate_kind, GateKind::Dff);
    assert_eq!(lib.get("DFFR_X1").unwrap().seq, Some(SeqKind::FlipFlop));
    assert_eq!(lib.get("DLATCH_X1").unwrap().gate_kind, GateKind::Dff);
    assert_eq!(lib.get("DLATCH_X1").unwrap().seq, Some(SeqKind::Latch));

    // Signal pins must precede pg_pins even though `mini_stdcell.lib` declares pg_pin first.
    let fa_pins: Vec<(&str, bool)> = lib
        .get("FA_X1")
        .unwrap()
        .pins
        .iter()
        .map(|p| (p.name.as_str(), p.is_pg))
        .collect();
    assert_eq!(
        fa_pins,
        vec![
            ("A", false),
            ("B", false),
            ("CI", false),
            ("S", false),
            ("CO", false),
            ("VDD", true),
            ("VSS", true),
        ]
    );

    // 2. Track S1-B + S1-D LoadConfig: load `alu_syn.vg` with `mini_stdcell.lib`.
    let design = LoadConfig {
        paths: vec![vg_path],
        lib: vec![lib_path],
        ..LoadConfig::default()
    }
    .load()
    .unwrap();
    let top_id = design.primary_top().unwrap();
    let top = design.module(top_id);
    assert_eq!(top.name.as_str(), "alu_top");
    assert_eq!(top.instances.len(), 27);

    // Raw unescaped IR names + Liberty gate promotion + pin directions.
    let fa_inst = top
        .instances
        .iter()
        .find(|i| i.name.as_str() == "u_alu/u_add/0")
        .expect("u_alu/u_add/0 must be unescaped in raw IR");
    let fa_mod = design.module(fa_inst.module_id);
    assert_eq!(fa_mod.kind, ModuleKind::PrimitiveGate(GateKind::Add));
    assert_eq!(
        fa_mod.port(fa_mod.find_port("S").unwrap()).dir,
        PortDir::Output
    );

    let dff_inst = top
        .instances
        .iter()
        .find(|i| i.name.as_str() == "u_rf/U_REG_0")
        .expect("u_rf/U_REG_0 must be unescaped in raw IR");
    let dff_id = dff_inst.id;
    assert_eq!(
        design.module(dff_inst.module_id).kind,
        ModuleKind::PrimitiveGate(GateKind::Dff)
    );

    // Supply / Tri NetKinds.
    assert_eq!(top.net(top.find_net("VDD").unwrap()).kind, NetKind::Supply1);
    assert_eq!(top.net(top.find_net("VSS").unwrap()).kind, NetKind::Supply0);
    assert_eq!(
        top.net(top.find_net("alu_zero").unwrap()).kind,
        NetKind::Tri
    );

    // CrossProbe against escaped DEF component `u_alu/u_add\/0`.
    let def_src = "\
VERSION 5.8 ;
DIVIDERCHAR \"/\" ;
BUSBITCHARS \"[]\" ;
DESIGN alu_top ;
UNITS DISTANCE MICRONS 1000 ;
DIEAREA ( 0 0 ) ( 10000 10000 ) ;
COMPONENTS 1 ;
- u_alu/u_add\\/0 FA_X1 + PLACED ( 1000 2000 ) N ;
END COMPONENTS
END DESIGN
";
    let def_path = std::env::temp_dir().join(format!("sililand_s1_e2e_{}.def", std::process::id()));
    fs::write(&def_path, def_src).unwrap();
    let phys = load_def(&def_path, None, PdkPreset::Sky130).unwrap();
    let _ = fs::remove_file(&def_path);
    let xprobe = CrossProbeMap::build(&design, top_id, &phys);
    assert_eq!(
        xprobe.resolve(PhysRef::Component(0)),
        DesignRef::Instance(top_id, fa_inst.id)
    );

    // 3. Track S1-C: Schematic PG hidden vs PG shown (actual VDD/VSS wire counts) + P&R filtering.
    let vdd_id = top.find_net("VDD").unwrap();
    let vss_id = top.find_net("VSS").unwrap();
    let count_net_wires = |scene: &Scene, nid| {
        scene
            .items
            .iter()
            .filter(|it| {
                it.design_ref == Some(DesignRef::Net(top_id, nid))
                    && matches!(it.primitive, Primitive::Polyline { .. })
            })
            .count()
    };
    let hidden = schematic::layout_module_with_pg(&design, top_id, false);
    let shown = schematic::layout_module_with_pg(&design, top_id, true);
    assert_eq!(count_net_wires(&hidden, vdd_id), 0);
    assert_eq!(count_net_wires(&hidden, vss_id), 0);
    assert!(
        count_net_wires(&shown, vdd_id) > 0,
        "VDD should route when show_pg=true"
    );
    assert!(
        count_net_wires(&shown, vss_id) > 0,
        "VSS should route when show_pg=true"
    );

    let (pnr_netlist, _, done) = pnr::run_pnr(&design, top_id, PnrConfig::default());
    assert!(
        !pnr_netlist
            .nets
            .iter()
            .any(|n| n.name == "VDD" || n.name == "VSS")
    );
    assert!(done.routing.is_some());

    // 4. Track S1-D: Headless TUI Inspector + `P` toggle + FrameContext.scene_gen observation.
    let gens = Arc::new(Mutex::new(Vec::new()));
    let spy = SpySurface {
        gens: Arc::clone(&gens),
    };
    let mut app = App::with_surface(design, TerminalCaps::default(), Box::new(spy));
    app.selected = Some(DesignRef::Instance(top_id, dff_id));

    let mut term = Terminal::new(TestBackend::new(140, 40)).unwrap();
    term.draw(|f| app.render(f)).unwrap();
    let before_text = buffer_text(&term);
    assert!(before_text.contains("DFFR_X1"), "{before_text}");
    assert!(before_text.contains("FlipFlop"), "{before_text}");
    assert!(before_text.contains("[CLK]"), "{before_text}");
    assert!(before_text.contains("[PG]"), "{before_text}");
    assert!(!before_text.contains("─ [PG]"), "{before_text}");

    let gen_before = *gens.lock().unwrap().last().unwrap();
    app.handle_key(KeyEvent::new(KeyCode::Char('P'), KeyModifiers::SHIFT));
    assert!(app.show_pg);
    term.draw(|f| app.render(f)).unwrap();
    let after_text = buffer_text(&term);
    assert!(after_text.contains("─ [PG]"), "{after_text}");
    let gen_after = *gens.lock().unwrap().last().unwrap();
    assert_ne!(
        gen_before, gen_after,
        "P toggle must bump FrameContext.scene_gen"
    );
}
