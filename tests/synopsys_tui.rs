//! The TUI's learning views over a synthetic Liberty library: standard-cell
//! metadata in the Inspector, the `P` PG-pin toggle and its Help entry.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use sililand::ir::{
    CellLibrary, CellMeta, CellPinMeta, Design, DesignRef, GateKind, Instance, InstanceId, Module,
    ModuleId, ModuleKind, Net, NetId, NetKind, Port, PortConn, PortDir, PortId, SeqKind,
};
use sililand::render::{FrameContext, RenderSurface, SurfaceKind, TerminalCaps};
use sililand::scene::{Camera, Scene};
use sililand::tui::{App, LoadConfig, ViewMode};

fn pin(name: &str, dir: PortDir, cap: Option<f64>) -> CellPinMeta {
    CellPinMeta {
        is_reset: false,
        is_scan: false,
        name: name.into(),
        dir,
        is_pg: false,
        is_clock: false,
        function: None,
        capacitance_pf: cap,
    }
}

fn output(name: &str, function: &str) -> CellPinMeta {
    CellPinMeta {
        function: Some(function.into()),
        ..pin(name, PortDir::Output, None)
    }
}

fn pg(name: &str) -> CellPinMeta {
    CellPinMeta {
        is_pg: true,
        ..pin(name, PortDir::InOut, None)
    }
}

fn cell(name: &str, area: Option<f64>, seq: Option<SeqKind>, pins: Vec<CellPinMeta>) -> CellMeta {
    let gate_kind = if seq.is_some() {
        GateKind::Dff
    } else {
        GateKind::Other
    };
    CellMeta {
        name: name.into(),
        area,
        gate_kind,
        seq,
        pins,
    }
}

/// An inverter and a flip-flop with areas, input caps and PG pins, and a
/// buffer with a large input cap and no area.
fn library() -> CellLibrary {
    use PortDir::Input;
    let clock = CellPinMeta {
        is_clock: true,
        ..pin("CK", Input, Some(0.0009))
    };
    let cells = [
        cell(
            "INV_X1",
            Some(0.532),
            None,
            vec![
                pin("A", Input, Some(0.0015)),
                output("Y", "!A"),
                pg("VDD"),
                pg("VSS"),
            ],
        ),
        cell(
            "DFF_X1",
            Some(4.522),
            Some(SeqKind::FlipFlop),
            vec![
                pin("D", Input, Some(0.0011)),
                clock,
                output("Q", "IQ"),
                pg("VDD"),
                pg("VSS"),
            ],
        ),
        cell(
            "BIG_BUF",
            None,
            None,
            vec![pin("A", Input, Some(0.15)), output("Y", "A")],
        ),
    ];
    CellLibrary {
        cells: cells.into_iter().map(|c| (c.name.clone(), c)).collect(),
    }
}

const NETS: [(&str, bool, NetKind); 8] = [
    ("clk", true, NetKind::Wire),
    ("a", true, NetKind::Wire),
    ("q", true, NetKind::Wire),
    ("y", true, NetKind::Wire),
    ("n1", false, NetKind::Wire),
    ("VDD", false, NetKind::Supply1),
    ("VSS", false, NetKind::Supply0),
    ("t", false, NetKind::Tri),
];

fn net(name: &str) -> NetId {
    NetId(NETS.iter().position(|n| n.0 == name).unwrap() as u32)
}

/// Pin name, or `None` by position, and the net of each connection.
type Conns = &'static [(Option<&'static str>, &'static str)];

/// `u_inv` and `u_buf` connect by position, `u_ff` by name with PG pins.
/// The cells are undefined leaves, as a netlist without them leaves them,
/// until `lib` is applied.
fn design(lib: CellLibrary) -> Design {
    let mut modules = vec![Module {
        id: ModuleId(0),
        name: "top".into(),
        kind: ModuleKind::UserModule,
        params: vec![],
        ports: [
            ("clk", PortDir::Input),
            ("a", PortDir::Input),
            ("q", PortDir::Output),
            ("y", PortDir::Output),
        ]
        .iter()
        .enumerate()
        .map(|(i, &(name, dir))| Port {
            id: PortId(i as u32),
            name: name.into(),
            dir,
            range: None,
            net_id: Some(net(name)),
        })
        .collect(),
        instances: vec![],
        nets: NETS
            .iter()
            .enumerate()
            .map(|(i, &(name, is_port, kind))| Net {
                id: NetId(i as u32),
                name: name.into(),
                range: None,
                is_port,
                kind,
            })
            .collect(),
        assigns: vec![],
        source_span: None,
    }];
    let instances: [(&str, &str, Conns); 3] = [
        ("u_inv", "INV_X1", &[(None, "a"), (None, "n1")]),
        (
            "u_ff",
            "DFF_X1",
            &[
                (Some("D"), "n1"),
                (Some("CK"), "clk"),
                (Some("Q"), "q"),
                (Some("VDD"), "VDD"),
                (Some("VSS"), "VSS"),
            ],
        ),
        ("u_buf", "BIG_BUF", &[(None, "n1"), (None, "y")]),
    ];
    for (i, (inst, cell, conns)) in instances.into_iter().enumerate() {
        let id = ModuleId(modules.len() as u32);
        modules.push(Module {
            id,
            name: cell.into(),
            kind: ModuleKind::BlackBox,
            params: vec![],
            ports: lib.cells[cell]
                .pins
                .iter()
                .enumerate()
                .map(|(p, pin)| Port {
                    id: PortId(p as u32),
                    name: pin.name.clone(),
                    dir: PortDir::InOut,
                    range: None,
                    net_id: None,
                })
                .collect(),
            instances: vec![],
            nets: vec![],
            assigns: vec![],
            source_span: None,
        });
        modules[0].instances.push(Instance {
            id: InstanceId(i as u32),
            name: inst.into(),
            module_name: cell.into(),
            module_id: id,
            connections: conns
                .iter()
                .enumerate()
                .map(|(k, &(port, expr))| PortConn {
                    port_name: port.map(Into::into),
                    port_index: k,
                    expr: expr.into(),
                    net_ids: vec![net(expr)],
                })
                .collect(),
            source_span: None,
        });
    }
    let mut design = Design {
        top_modules: vec![ModuleId(0)],
        modules,
        ..Default::default()
    };
    design.apply_cell_library(Arc::new(lib));
    design
}

/// Records the scene generation of each frame the left pane draws.
struct Spy(Rc<RefCell<Vec<u64>>>);

impl RenderSurface for Spy {
    fn kind(&self) -> SurfaceKind {
        SurfaceKind::Box
    }

    fn render(
        &mut self,
        _: &Scene,
        _: &Camera,
        _: Option<DesignRef>,
        _: Rect,
        _: &mut Buffer,
        ctx: FrameContext,
    ) {
        self.0.borrow_mut().push(ctx.scene_gen);
    }
}

struct Harness {
    app: App,
    term: Terminal<TestBackend>,
    gens: Rc<RefCell<Vec<u64>>>,
}

impl Harness {
    fn new(design: Design) -> Self {
        let gens = Rc::new(RefCell::new(Vec::new()));
        let spy = Box::new(Spy(Rc::clone(&gens)));
        let mut app = App::with_surface(design, TerminalCaps::from_env(), spy);
        app.minimap = false;
        let mut h = Self {
            app,
            term: Terminal::new(TestBackend::new(160, 50)).unwrap(),
            gens,
        };
        h.draw();
        h
    }

    /// Draws a frame and returns the rows in `area` with runs of spaces
    /// squeezed to one, so field padding does not matter.
    fn draw_area(&mut self, area: impl Fn(Rect) -> Rect) -> String {
        let app = &mut self.app;
        self.term.draw(|f| app.render(f)).unwrap();
        let buf = self.term.backend().buffer();
        let area = area(buf.area);
        let mut out = String::new();
        for y in area.top()..area.bottom() {
            let row: String = (area.left()..area.right())
                .map(|x| buf[(x, y)].symbol())
                .collect();
            out.push_str(&row.split_whitespace().collect::<Vec<_>>().join(" "));
            out.push('\n');
        }
        out
    }

    fn draw(&mut self) -> String {
        self.draw_area(|a| a)
    }

    fn top_line(&mut self) -> String {
        self.draw_area(|a| Rect::new(0, 0, a.width, 1))
    }

    /// The Inspector column inside its border, with `item` selected.
    fn inspector(&mut self, item: Option<DesignRef>) -> String {
        self.app.selected = item;
        self.draw_area(|a| Rect::new(a.width - 35, 2, 34, a.height - 4))
    }

    /// Generation of the scene the left pane drew last.
    fn scene_gen(&self) -> u64 {
        *self.gens.borrow().last().unwrap()
    }

    fn key(&mut self, code: KeyCode, kind: KeyEventKind) -> bool {
        let modifiers = match code {
            KeyCode::Char(c) if c.is_ascii_uppercase() => KeyModifiers::SHIFT,
            _ => KeyModifiers::NONE,
        };
        self.app
            .handle_key(KeyEvent::new_with_kind(code, modifiers, kind))
    }

    fn press(&mut self, c: char) -> bool {
        self.key(KeyCode::Char(c), KeyEventKind::Press)
    }
}

fn instance(i: u32) -> Option<DesignRef> {
    Some(DesignRef::Instance(ModuleId(0), InstanceId(i)))
}

fn net_ref(name: &str) -> Option<DesignRef> {
    Some(DesignRef::Net(ModuleId(0), net(name)))
}

#[test]
fn standard_cells_show_area_function_seq_and_pin_badges() {
    let mut h = Harness::new(design(library()));

    let ff = h.inspector(instance(1));
    for line in [
        "Instance u_ff",
        "Module DFF_X1 (Dff gate)",
        "Area 4.522",
        "Function Q = IQ",
        "Seq FlipFlop",
        "▷ D ─ n1 Cap 1.1 fF",
        "▷ CK ─ clk [CLK] Cap 0.9 fF",
        "▶ Q ─ q\n",
        "◆ VDD ─ VDD [PG]\n",
        "◆ VSS ─ VSS [PG]\n",
    ] {
        assert!(ff.contains(line), "{line:?} in\n{ff}");
    }

    // Positional connections resolve to the cell's pins in Liberty order.
    let inv = h.inspector(instance(0));
    for line in [
        "Area 0.532",
        "Function Y = !A",
        "▷ A ─ a Cap 1.5 fF",
        "▶ Y ─ n1\n",
    ] {
        assert!(inv.contains(line), "{line:?} in\n{inv}");
    }
    assert!(!inv.contains("Seq") && !inv.contains("[CLK]"), "{inv}");

    // A cell without an area shows none, not a zero.
    let buf = h.inspector(instance(2));
    assert!(buf.contains("Function Y = A"), "{buf}");
    assert!(buf.contains("▷ A ─ n1 Cap 0.15 pF"), "{buf}");
    assert!(!buf.contains("Area") && !buf.contains("0.000"), "{buf}");
}

#[test]
fn modules_sum_known_cell_area_and_nets_their_input_load() {
    let mut h = Harness::new(design(library()));
    let module = h.inspector(None);
    assert!(module.contains("Cell Area 5.054 ("), "{module}");

    // Known input pins only: the driver's output and the PG pins add nothing.
    for (name, load) in [
        ("n1", "Pin Load 0.15 pF"),
        ("a", "Pin Load 1.5 fF"),
        ("clk", "Pin Load 0.9 fF"),
    ] {
        let lines = h.inspector(net_ref(name));
        assert!(lines.contains(load), "{name}: {lines}");
        assert!(!lines.contains("Kind"), "a plain wire: {lines}");
    }
    for (name, kind) in [
        ("VDD", "Kind supply1"),
        ("VSS", "Kind supply0"),
        ("t", "Kind tri"),
    ] {
        let lines = h.inspector(net_ref(name));
        assert!(lines.contains(kind), "{name}: {lines}");
        assert!(!lines.contains("Pin Load"), "{name}: {lines}");
    }
    let q = h.inspector(net_ref("q"));
    assert!(!q.contains("Pin Load") && !q.contains("0.0 fF"), "{q}");

    // Without any known area there is no total.
    let mut lib = library();
    for cell in lib.cells.values_mut() {
        cell.area = None;
    }
    let mut h = Harness::new(design(lib));
    let module = h.inspector(None);
    assert!(
        module.contains("Instances 3") && !module.contains("Cell Area"),
        "{module}"
    );
}

#[test]
fn p_toggles_pg_pins_in_the_schematic_and_renews_its_scene() {
    let mut h = Harness::new(design(library()));
    let (first, camera) = (h.scene_gen(), h.app.left.camera);
    assert!(!h.app.show_pg);
    assert!(!h.top_line().contains("[PG]"));

    assert!(h.press('P'));
    assert!(h.app.show_pg);
    assert_eq!(h.app.status, "PG pins: shown");
    let top = h.top_line();
    assert!(top.contains("[Schematic] top ─ [PG] ─ Zoom"), "{top}");
    let shown = h.scene_gen();
    assert_ne!(shown, first, "the schematic is laid out again");
    assert_eq!(h.app.left.camera, camera, "the camera stays");

    // A held P does not toggle back.
    assert!(!h.key(KeyCode::Char('P'), KeyEventKind::Repeat));
    assert!(h.app.show_pg);

    assert!(h.press('P'));
    assert!(!h.app.show_pg);
    assert_eq!(h.app.status, "PG pins: hidden");
    assert!(!h.top_line().contains("[PG]"));
    assert_ne!(h.scene_gen(), shown);
}

#[test]
fn p_in_the_pnr_view_keeps_its_scene_until_the_schematic_returns() {
    let mut h = Harness::new(design(library()));
    h.press('v');
    assert_eq!(h.app.view_mode(), ViewMode::Pnr);
    h.draw();
    let (pnr, title) = (h.scene_gen(), h.app.left.scene.title.clone());

    assert!(h.press('P'));
    assert!(h.app.show_pg);
    assert!(h.top_line().contains("[PG]"));
    assert_eq!(h.scene_gen(), pnr, "the P&R scene is not replaced");
    assert_eq!(h.app.left.scene.title, title);

    // Split shows the schematic again on the left, now with PG pins.
    h.press('v');
    assert_eq!(h.app.view_mode(), ViewMode::Split);
    h.draw();
    assert_eq!(h.app.left.scene.title, "top");
    assert!(h.app.show_pg);
    let split = h.scene_gen();
    h.app.set_show_pg(false);
    h.draw();
    assert_ne!(
        h.scene_gen(),
        split,
        "Split's schematic follows the setting"
    );
}

#[test]
fn help_lists_the_pg_toggle_after_the_minimap_and_still_scrolls() {
    let mut h = Harness::new(design(library()));
    // The 53 rows of Help and its border show whole from 55 rows.
    h.term = Terminal::new(TestBackend::new(160, 55)).unwrap();
    h.press('?');
    let screen = h.draw();
    let at = |text: &str| {
        screen
            .find(text)
            .unwrap_or_else(|| panic!("{text}\n{screen}"))
    };
    assert!(at("Toggle minimap") < at("P Schematic: toggle PG pins"));
    assert!(at("P Schematic: toggle PG pins") < at("Save view as"));
    assert!(at("Save view as") < at("Search its cells and nets"));

    // 24 rows show the first page, and End the last one with `P` on it.
    h.term = Terminal::new(TestBackend::new(120, 24)).unwrap();
    h.press('?');
    h.press('?');
    let first = h.draw();
    assert!(first.contains("Pan (k pans up)") && first.contains("j/k: Scroll"));
    assert!(!first.contains("toggle PG pins"), "{first}");
    h.key(KeyCode::End, KeyEventKind::Press);
    let last = h.draw();
    assert!(last.contains("toggle PG pins") && last.contains("Search its cells and nets"));
    assert!(!last.contains("Pan (k pans up)"), "{last}");
}

#[test]
fn a_liberty_file_that_fails_to_load_fails_verilog_and_yosys_loads() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let missing = Path::new(env!("CARGO_TARGET_TMPDIR")).join("synopsys_tui_missing.lib");
    for input in [
        "fixtures/verilog/01_counter.v",
        "fixtures/yosys/02_counter_rtl.json",
    ] {
        let config = |lib: Vec<PathBuf>| LoadConfig {
            paths: vec![root.join(input)],
            lib,
            ..Default::default()
        };
        assert!(config(vec![]).load().is_ok(), "{input}");
        assert!(config(vec![missing.clone()]).load().is_err(), "{input}");
    }
}
