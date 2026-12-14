//! `B` / `F` logic cones and the `--compare` RTL / Gate Split on screen:
//! keys, badges, panes, `v` and `c`, the Inspector, Help, SVG names and the
//! CLI.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use sililand::ir::{Design, DesignRef, ModuleId};
use sililand::phys::{CrossProbeMap, PdkStack, load_def_with_stack, load_lef};
use sililand::scene::{Aabb, LayerId, Point};
use sililand::schematic::ConeDir;
use sililand::tui::{App, Focus, LoadConfig, ViewMode, ViewerOptions};

const ALU_RTL: &str = "fixtures/verilog/02_alu_hier.v";
const ALU_VG: &str = "fixtures/synopsys/alu_syn.vg";
const MINI_LIB: &str = "fixtures/synopsys/mini_stdcell.lib";
const ALU_DEF: &str = "fixtures/synopsys/alu_icc2.def";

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

fn instance(design: &Design, m: ModuleId, name: &str) -> DesignRef {
    let inst = (design.module(m).instances.iter())
        .find(|i| i.name == name)
        .unwrap_or_else(|| panic!("no instance {name}"));
    DesignRef::Instance(m, inst.id)
}

struct Harness {
    app: App,
    term: Terminal<TestBackend>,
}

impl Harness {
    fn new(app: App) -> Self {
        let mut h = Self {
            app,
            term: Terminal::new(TestBackend::new(320, 100)).unwrap(),
        };
        h.draw();
        h
    }

    /// The RTL ALU alone.
    fn rtl() -> Self {
        Self::new(App::new(load(&[ALU_RTL], &[])))
    }

    /// The RTL ALU beside its gate-level netlist, as \`--compare\` opens it.
    fn compare() -> Self {
        let gate = load(&[ALU_VG], &[MINI_LIB]);
        let top = gate.primary_top().unwrap();
        let mut app = App::new(load(&[ALU_RTL], &[]));
        app.apply_options(ViewerOptions {
            compare: Some((gate, top)),
            ..ViewerOptions::default()
        });
        Self::new(app)
    }

    /// Draws a frame; its rows.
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

    fn top_line(&mut self) -> String {
        self.draw().swap_remove(0)
    }

    /// Presses \`code\` and draws; whether the key was used.
    fn key(&mut self, code: KeyCode) -> bool {
        let used = self.app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        self.draw();
        used
    }

    fn press(&mut self, c: char) -> bool {
        self.key(KeyCode::Char(c))
    }

    fn type_text(&mut self, s: &str) {
        for c in s.chars() {
            self.press(c);
        }
    }

    /// A held key's repeat.
    fn hold(&mut self, c: char) -> bool {
        self.app.handle_key(KeyEvent::new_with_kind(
            KeyCode::Char(c),
            KeyModifiers::NONE,
            KeyEventKind::Repeat,
        ))
    }

    fn canvas_of(&self, right: bool) -> Rect {
        if right {
            self.app.right_canvas()
        } else {
            self.app.canvas()
        }
    }

    /// Clicks the middle of the block of \`r\` on a pane.
    fn click(&mut self, right: bool, r: DesignRef) {
        let pane = self.app.pane(right);
        let item = (pane.scene.items.iter())
            .find(|i| i.design_ref == Some(r) && i.layer == LayerId::BLOCKS)
            .unwrap_or_else(|| panic!("no block of {r:?}"));
        let (sx, sy) = pane.camera.world_to_screen(item.bounds().center());
        let canvas = self.canvas_of(right);
        for kind in [
            MouseEventKind::Down(MouseButton::Left),
            MouseEventKind::Up(MouseButton::Left),
        ] {
            self.app.handle_mouse(MouseEvent {
                kind,
                column: canvas.x + sx as u16,
                row: canvas.y + sy as u16,
                modifiers: KeyModifiers::NONE,
            });
        }
        self.draw();
        assert_eq!(self.app.selected, Some(r), "click on {r:?}");
    }

    fn focus_right(&mut self) {
        while self.app.focus != Focus::RightCanvas {
            assert_ne!(self.app.focus, Focus::Inspector, "no right canvas");
            self.key(KeyCode::Tab);
        }
    }

    fn rtl_inst(&self, name: &str) -> DesignRef {
        instance(self.app.design.as_ref().unwrap(), self.app.top, name)
    }

    fn gate_inst(&self, name: &str) -> DesignRef {
        let cmp = self.app.compare.as_ref().unwrap();
        instance(&cmp.design, cmp.top, name)
    }

    /// Writes into the compare map that \`rtl\` became \`gates\`.
    fn link(&mut self, rtl: DesignRef, gates: &[DesignRef]) {
        let map = &mut self.app.compare.as_mut().unwrap().map;
        map.rtl_to_gate.insert(rtl, gates.to_vec());
        for &g in gates {
            map.gate_to_rtl.insert(g, rtl);
        }
    }

    /// The extent of the items of \`refs\` on a pane.
    fn extent(&self, right: bool, refs: &[DesignRef]) -> Aabb {
        (self.app.pane(right).scene.items.iter())
            .filter(|i| i.design_ref.is_some_and(|r| refs.contains(&r)))
            .filter_map(|i| i.try_bounds())
            .reduce(Aabb::union)
            .unwrap_or_else(|| panic!("{refs:?} not on the pane"))
    }

    /// Whether a pane shows \`p\` in its middle.
    fn centred_on(&self, right: bool, p: Point) -> bool {
        let c = self.canvas_of(right);
        let camera = &self.app.pane(right).camera;
        let mid = camera.screen_to_world(f64::from(c.width) / 2.0, f64::from(c.height) / 2.0);
        (mid.x - p.x).abs() < 1e-6 && (mid.y - p.y).abs() < 1e-6
    }

    fn cone_layer(&self, right: bool) -> bool {
        (self.app.pane(right).scene.layers.iter()).any(|l| l.id == LayerId::LOGIC_CONE)
    }

    /// Colour and boldness of the first cell of \`what\` on the top line.
    fn top_style(&mut self, what: &str) -> (Color, bool) {
        let top = self.top_line();
        let at = top.find(what).unwrap_or_else(|| panic!("{what}\n{top}"));
        let x = top[..at].chars().count() as u16;
        let cell = &self.term.backend().buffer()[(x, 0)];
        (cell.fg, cell.modifier.contains(Modifier::BOLD))
    }
}

#[test]
fn b_and_f_flip_each_side_of_the_cone_once_per_press() {
    let mut h = Harness::rtl();
    assert!(h.press('B'));
    assert_eq!(h.app.status, "Select an instance, port, or net first");
    assert_eq!(h.app.cone_dir(false), ConeDir::Off);

    let u_alu = h.rtl_inst("u_alu");
    h.click(false, u_alu);
    for (key, dir, badge, status) in [
        (
            'B',
            ConeDir::Fanin,
            Some(("[Cone: In]", Color::Cyan)),
            "Logic cone: Fanin (3 cells, depth 2)",
        ),
        (
            'F',
            ConeDir::Both,
            Some(("[Cone: In+Out]", Color::Magenta)),
            "Logic cone: In 3 / Out 2 cells",
        ),
        (
            'B',
            ConeDir::Fanout,
            Some(("[Cone: Out]", Color::Yellow)),
            "Logic cone: Fanout (2 cells, depth 2)",
        ),
        ('F', ConeDir::Off, None, "Logic cone: off"),
    ] {
        assert!(h.press(key));
        // Holding the key does not flip it back.
        assert!(!h.hold(key));
        assert_eq!(h.app.cone_dir(false), dir, "{key}");
        assert_eq!(h.app.status, status);
        let top = h.top_line();
        match badge {
            Some((badge, color)) => {
                assert!(top.contains(&format!(" ─ {badge} ─ Zoom:")), "{top}");
                assert_eq!(h.top_style(badge), (color, true));
            }
            None => assert!(!top.contains("[Cone:"), "{top}"),
        }
        assert_eq!(h.cone_layer(false), dir.is_active());
        let seed = h.app.cone.as_ref().map(|c| c.seed);
        assert_eq!(seed, dir.is_active().then_some(u_alu));
    }
}

#[test]
fn the_cone_follows_the_selection_up_a_level_and_esc_ends_it() {
    let mut h = Harness::rtl();
    let (u_alu, u_rf, u_dec) = (h.rtl_inst("u_alu"), h.rtl_inst("u_rf"), h.rtl_inst("u_dec"));
    h.click(false, u_alu);
    h.press('F');
    // A click, then a search, give the cone a new seed.
    h.click(false, u_rf);
    let cone = |h: &Harness| h.app.cone.as_ref().map(|c| (c.seed, c.dir));
    assert_eq!(cone(&h), Some((u_rf, ConeDir::Fanout)));
    h.press('/');
    h.type_text("u_dec");
    h.key(KeyCode::Enter);
    assert_eq!(h.app.selected, Some(u_dec));
    assert_eq!(cone(&h), Some((u_dec, ConeDir::Fanout)));

    // Into u_alu the cone ends with the selection; one on a port there
    // follows u_alu back up, which shows fitted.
    h.press('f');
    let fitted = h.app.left.camera;
    h.click(false, u_alu);
    h.key(KeyCode::Enter);
    assert_eq!(h.app.breadcrumb(), "alu_top > u_alu");
    assert_eq!(h.app.cone, None);
    h.press('n');
    assert!(
        matches!(h.app.selected, Some(DesignRef::Port(..))),
        "{:?}",
        h.app.selected
    );
    h.press('B');
    assert!(h.cone_layer(false));
    h.press('u');
    assert_eq!(h.app.breadcrumb(), "alu_top");
    assert_eq!(h.app.selected, Some(u_alu));
    assert_eq!(cone(&h), Some((u_alu, ConeDir::Fanin)));
    assert_eq!(h.app.left.camera, fitted);
    assert!(h.cone_layer(false));

    h.key(KeyCode::Esc);
    assert_eq!((h.app.selected, h.app.cone.as_ref()), (None, None));
    assert!(!h.cone_layer(false));
    assert!(!h.top_line().contains("[Cone:"));
}

#[test]
fn a_layout_search_hit_ends_the_schematic_cone() {
    let stack = PdkStack::from_layer_map_file(&fixture("fixtures/synopsys/mini_pdk.tf")).unwrap();
    let lef = load_lef(&[fixture("fixtures/layout/alu_sky130.lef")]).unwrap();
    let phys = load_def_with_stack(&fixture(ALU_DEF), Some(&lef), &stack).unwrap();
    let design = load(&[ALU_RTL], &[]);
    let xprobe = CrossProbeMap::build(&design, design.primary_top().unwrap(), &phys);
    let mut h = Harness::new(App::new_layout(phys, Some((design, xprobe))));
    assert_eq!(h.app.view_mode(), ViewMode::Split);
    let u_alu = h.rtl_inst("u_alu");
    h.click(false, u_alu);
    h.press('B');
    assert!(h.cone_layer(false));

    // The cell named u_dec\/x is on the layout alone.
    h.press('/');
    h.type_text(r"u_dec\/x");
    h.key(KeyCode::Enter);
    assert!(
        matches!(h.app.selected, Some(DesignRef::PhysicalCell(_))),
        "{:?}",
        h.app.selected
    );
    assert_eq!(h.app.cone, None);
    assert!(!h.cone_layer(false));
    assert!(!h.top_line().contains("[Cone:"));
}

#[test]
fn reload_matches_the_new_rtl_again_and_ends_both_cones() {
    let mut h = Harness::compare();
    let (u_alu, u5) = (h.rtl_inst("u_alu"), h.gate_inst("u_alu/U5"));
    h.link(u_alu, &[u5]);
    h.click(false, u_alu);
    h.press('B');
    h.focus_right();
    h.press('F');
    assert_eq!(
        (h.app.cone_dir(false), h.app.cone_dir(true)),
        (ConeDir::Fanin, ConeDir::Fanout)
    );
    let gate_seed = (h.app.compare.as_ref().unwrap().cone.as_ref()).map(|c| c.seed);
    assert_eq!(gate_seed, Some(u5), "the one gate u_alu stands for");
    assert!(h.top_line().contains("[Cone: Out]"));

    h.app.reload(Ok(load(&[ALU_RTL], &[])));
    h.draw();
    let cmp = h.app.compare.as_ref().unwrap();
    assert!(cmp.cone.is_none() && !cmp.selected_is_gate);
    let new_u_alu = h.rtl_inst("u_alu");
    assert_eq!(
        cmp.map.gate_matches(new_u_alu).len(),
        11,
        "reload rebuilds CompareMap from the new RTL (replacing the 1-gate synthetic override)"
    );
    assert_eq!((h.app.selected, h.app.cone.as_ref()), (None, None));
    assert!(!h.cone_layer(false) && !h.cone_layer(true));
    assert_eq!(h.app.view_mode(), ViewMode::Split);
    assert!(!h.top_line().contains("[Cone:"));
}

#[test]
fn help_lists_b_f_between_m_and_p_in_42_rows_and_its_last_page_shows_it() {
    let mut h = Harness::rtl();
    h.term = Terminal::new(TestBackend::new(80, 50)).unwrap();
    h.press('?');
    let rows = h.draw();
    let y = |what: &str| {
        rows.iter()
            .position(|l| l.contains(what))
            .unwrap_or_else(|| panic!("{what}\n{}", rows.join("\n")))
    };
    let cone = y("Schematic: toggle fanin / fanout logic cone");
    assert_eq!(y("Toggle minimap") + 1, cone);
    assert_eq!(y("Schematic: toggle PG pins"), cone + 1);
    assert!(rows[cone].contains(" B / F "), "{}", rows[cone]);
    assert_eq!(y("Search its cells and nets") - y("Pan (k pans up)"), 41);

    // 24 rows: the first page stops before it, the last one shows it.
    h.key(KeyCode::Esc);
    h.term = Terminal::new(TestBackend::new(80, 24)).unwrap();
    h.press('?');
    let screen = h.screen();
    assert!(screen.contains("Pan (k pans up)"), "{screen}");
    assert!(!screen.contains("fanout logic cone"), "{screen}");
    h.key(KeyCode::End);
    let screen = h.screen();
    assert!(
        screen.contains("fanout logic cone") && screen.contains("Search its cells and nets"),
        "{screen}"
    );
}

#[test]
fn compare_splits_rtl_and_gate_and_v_cycles_gate_rtl_and_split() {
    let mut h = Harness::compare();
    let screen = h.screen();
    let rows: Vec<&str> = screen.lines().collect();
    assert_eq!(h.app.view_mode(), ViewMode::Split);
    assert!(rows[0].contains(" ─ [Compare] alu_top"), "{}", rows[0]);
    assert!(
        screen.contains(" alu_top [RTL] ") && screen.contains(" alu_top [Gate] "),
        "{screen}"
    );
    assert!(rows.last().unwrap().contains("c:Match"), "{screen}");
    assert!(!screen.contains("HPWL"), "no P&R beside the RTL: {screen}");
    let gates = [h.gate_inst("u_alu/U5"), h.gate_inst("u_alu/U6")];
    let on_pane = |h: &Harness, right: bool, r: DesignRef| {
        (h.app.pane(right).scene.items.iter()).any(|i| i.design_ref == Some(r))
    };
    assert!(on_pane(&h, true, gates[0]));

    // u_alu stands for two gates; each view is centred on what it shows of it.
    let u_alu = h.rtl_inst("u_alu");
    h.link(u_alu, &gates);
    h.click(false, u_alu);
    for (tag, gate, mode) in [
        (" ─ [Gate] alu_top", true, ViewMode::Schematic),
        (" ─ [Schematic] alu_top", false, ViewMode::Schematic),
        (" ─ [Compare] alu_top", false, ViewMode::Split),
    ] {
        h.press('v');
        let top = h.top_line();
        assert!(top.contains(tag), "{top}");
        assert_eq!(h.app.view_mode(), mode);
        assert_eq!(on_pane(&h, false, gates[0]), gate, "{tag}");
        let shown = if gate { &gates[..] } else { &[u_alu] };
        assert!(
            h.centred_on(false, h.extent(false, shown).center()),
            "{tag}"
        );
        assert_eq!(h.app.selected, Some(u_alu));
    }
    // The solo Gate's Inspector reads the gate netlist.
    h.key(KeyCode::Esc);
    h.press('v');
    let gate_cells = {
        let cmp = h.app.compare.as_ref().unwrap();
        cmp.design.module(cmp.top).instances.len()
    };
    let screen = h.screen();
    let instances = screen.lines().find(|l| l.contains("Instances")).unwrap();
    assert!(instances.contains(&gate_cells.to_string()), "{instances}");
    assert!(screen.contains("Unmatched"), "{screen}");
}

#[test]
fn c_centres_the_other_pane_on_what_the_selection_stands_for_there() {
    let mut h = Harness::compare();
    let (u_alu, u_rf) = (h.rtl_inst("u_alu"), h.rtl_inst("u_rf"));
    let obuf = h.gate_inst("U_OBUF_0");
    h.click(true, obuf);
    h.press('c');
    assert_eq!(h.app.status, "No match in opposite pane");

    // An RTL instance, on the union of its gates.
    let gates = [h.gate_inst("u_alu/U5"), h.gate_inst("u_rf/U5")];
    h.link(u_alu, &gates);
    h.click(false, u_alu);
    h.press('c');
    assert_ne!(h.app.status, "No match in opposite pane");
    assert!(h.centred_on(true, h.extent(true, &gates).center()));

    // A gate, on its RTL owner: the RTL goes back to the top to show it.
    h.click(false, u_rf);
    h.key(KeyCode::Enter);
    assert_eq!(h.app.breadcrumb(), "alu_top > u_rf");
    h.click(true, gates[1]);
    assert!(h.app.compare.as_ref().unwrap().selected_is_gate);
    h.press('c');
    assert_eq!(h.app.breadcrumb(), "alu_top");
    assert!(h.centred_on(false, h.extent(false, &[u_alu]).center()));
}

#[test]
fn gate_selections_read_the_gate_netlist_in_the_inspector() {
    let mut h = Harness::compare();
    let rtl_nets = (h.app.design.as_ref().unwrap().module(h.app.top).nets.len()) as u32;
    let (u_alu, u5) = (h.rtl_inst("u_alu"), h.gate_inst("u_alu/U5"));
    h.link(u_alu, &[u5]);
    h.click(true, u5);
    let screen = h.screen();
    for line in ["Instance u_alu/U5", "MUX2_X1", "Compare (Gate → RTL)"] {
        assert!(screen.contains(line), "{line}\n{screen}");
    }
    let mapped = screen.lines().find(|l| l.contains("Mapped RTL")).unwrap();
    assert!(mapped.contains("u_alu"), "{mapped}");

    // Gate nets past the RTL top's last one, from the end of the pane.
    h.key(KeyCode::Esc);
    let mut net = None;
    for _ in 0..80 {
        h.press('N');
        if let Some(DesignRef::Net(m, id)) = h.app.selected
            && id.0 >= rtl_nets
        {
            net = Some((m, id));
            break;
        }
    }
    let (m, id) = net.expect("a gate net past the RTL nets");
    assert!(h.app.compare.as_ref().unwrap().selected_is_gate);
    let name = h
        .app
        .compare
        .as_ref()
        .unwrap()
        .design
        .module(m)
        .net(id)
        .name
        .to_string();
    let screen = h.screen();
    assert!(screen.contains(&format!("Net {name}")), "{name}\n{screen}");
    let mapped = screen.lines().find(|l| l.contains("Mapped RTL")).unwrap();
    assert!(mapped.contains("unmatched"), "{mapped}");
}

#[test]
fn gate_pane_cones_need_one_gate_and_layer_keys_reach_both_schematics() {
    let mut h = Harness::compare();
    let u_alu = h.rtl_inst("u_alu");
    let gates = [h.gate_inst("u_alu/U5"), h.gate_inst("u_alu/U6")];
    h.link(u_alu, &gates);
    // Two gates are no seed.
    h.click(false, u_alu);
    h.focus_right();
    h.press('B');
    assert_eq!(h.app.status, "Select an instance, port, or net first");
    assert_eq!(h.app.cone_dir(true), ConeDir::Off);

    h.click(true, gates[0]);
    h.press('B');
    assert_eq!(
        (h.app.cone_dir(false), h.app.cone_dir(true)),
        (ConeDir::Off, ConeDir::Fanin)
    );
    assert!(h.top_line().contains("[Cone: In]"));
    assert!(h.cone_layer(true) && !h.cone_layer(false));

    // \`1\` hides the blocks of both schematics, and shows them again.
    for visible in [false, true] {
        h.press('1');
        for right in [false, true] {
            let scene = &h.app.pane(right).scene;
            assert_eq!(scene.layer_visible(LayerId::BLOCKS), visible, "{right}");
        }
    }
    assert!(h.cone_layer(true));
    // The cone layer's own key ends the cone.
    let at = (h.app.right.scene.layers.iter())
        .position(|l| l.id == LayerId::LOGIC_CONE)
        .unwrap();
    h.press(char::from(b'1' + at as u8));
    assert_eq!(h.app.cone_dir(true), ConeDir::Off);
    assert!(!h.cone_layer(true));
    assert!(!h.top_line().contains("[Cone:"));
}

#[test]
fn compare_svgs_name_their_pane_and_plain_ones_keep_their_name() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("tui_cone_compare_svg");
    if dir.exists() {
        fs::remove_dir_all(&dir).unwrap();
    }
    fs::create_dir_all(&dir).unwrap();
    let mut plain = Harness::rtl();
    plain.app.export_dir = dir.clone();
    plain.press('e');
    let mut h = Harness::compare();
    h.app.export_dir = dir.clone();
    h.press('e');
    h.focus_right();
    h.press('e');
    assert!(
        h.app.status.ends_with("alu_top.gate.svg"),
        "{}",
        h.app.status
    );

    let mut names: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        ["alu_top.gate.svg", "alu_top.rtl.svg", "alu_top.svg"]
    );
    let read = |name: &str| fs::read_to_string(dir.join(name)).unwrap();
    assert_eq!(read("alu_top.rtl.svg"), read("alu_top.svg"));
    assert_ne!(read("alu_top.gate.svg"), read("alu_top.rtl.svg"));
    fs::remove_dir_all(&dir).unwrap();
}

fn sililand(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sililand"))
        .args(args)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env_remove("TMUX")
        .output()
        .unwrap()
}

/// stderr of \`args\`, which fails before the viewer.
fn refused(args: &[&str]) -> String {
    let out = sililand(args);
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!out.status.success(), "{args:?} succeeded: {err}");
    assert!(!err.contains("Kitty"), "{args:?} reached the viewer: {err}");
    err
}

/// \`args\` pass every check and load: they fail only at the Kitty surface.
fn reaches_the_viewer(args: &[&str]) {
    let out = sililand(&[args, &["--surface", "kitty"]].concat());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("did not report Kitty graphics support"),
        "{args:?}: {err}"
    );
}

#[test]
fn cli_offers_compare_to_the_viewer_and_refuses_bad_inputs_before_loading_them() {
    for (args, shown) in [
        (&["--help"][..], true),
        (&["schematic", "--help"], true),
        (&["pnr", "--help"], false),
        (&["layout", "--help"], false),
        (&["flow", "--help"], false),
        (&["export", "--help"], false),
    ] {
        let out = sililand(args);
        assert!(out.status.success(), "{args:?}");
        let help = String::from_utf8_lossy(&out.stdout);
        assert_eq!(
            help.contains("--compare <PATH>..."),
            shown,
            "{args:?}: {help}"
        );
        assert_eq!(
            help.contains("--compare-top <MOD>"),
            shown,
            "{args:?}: {help}"
        );
    }

    // Each is refused before the missing timing report is read.
    for (args, why) in [
        (
            &[ALU_RTL, "--compare-top", "alu_top"][..],
            "--compare-top does not apply without --compare",
        ),
        (
            &[ALU_DEF, "--compare", ALU_VG],
            "--compare does not apply to the layout",
        ),
        (
            &[ALU_DEF, "--compare-top", "alu_top"],
            "--compare-top does not apply to the layout",
        ),
        (&[ALU_RTL, "--compare", ALU_DEF], "not a physical layout"),
        (
            &[ALU_RTL, "--compare", "gate.json", ALU_VG],
            "--compare accepts a single Yosys JSON netlist file",
        ),
    ] {
        let err = refused(&[args, &["--timing", "missing_timing.rpt"]].concat());
        assert!(err.contains(why), "{args:?}: {err}");
    }
    // A Liberty file read as Verilog is a parse error of the netlist.
    let err = refused(&[ALU_RTL, "--compare", ALU_VG, MINI_LIB]);
    assert!(err.contains("--compare netlist has"), "{err}");

    reaches_the_viewer(&[ALU_RTL, "--lib", MINI_LIB, "--compare", ALU_VG]);
    reaches_the_viewer(&[
        "schematic",
        ALU_RTL,
        "--compare",
        ALU_VG,
        "--compare-top",
        "alu_top",
    ]);
}
