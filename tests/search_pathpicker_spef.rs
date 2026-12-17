//! Phase K2: Search's globs, `/regex/` and report paths down to a pin, the
//! timing path picker (`p`), and the SPEF overview of a submodule.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use sililand::ir::{Design, DesignRef, InstanceId, ModuleId};
use sililand::phys::{CrossProbeMap, PdkPreset, PhysicalLayout, SpefSummary, load_def, parse_spef};
use sililand::scene::{Camera, Point};
use sililand::sta::{CtsReport, TimingAudit, TimingReport, parse_timing_with_audit};
use sililand::tui::{App, LoadConfig, Modal, Search, SearchHit, ViewMode};
use sililand::verilog::parse_verilog_str;

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)
}

/// A file of this test run, in a directory of its own.
fn temp(name: &str, text: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sililand_k2_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    fs::write(&path, text).unwrap();
    path
}

fn load(paths: &[PathBuf], lib: &[PathBuf]) -> Design {
    LoadConfig {
        paths: paths.to_vec(),
        lib: lib.to_vec(),
        ..LoadConfig::default()
    }
    .load()
    .unwrap()
}

fn rtl(src: &str) -> Design {
    parse_verilog_str(src, "k2.v", None).unwrap()
}

fn alu() -> Design {
    load(&[fixture("fixtures/verilog/02_alu_hier.v")], &[])
}

/// The flattened gate netlist, its cells from the Liberty.
fn alu_syn() -> Design {
    load(
        &[fixture("fixtures/synopsys/alu_syn.vg")],
        &[fixture("fixtures/synopsys/mini_stdcell.lib")],
    )
}

/// `u_alu`'s own cells and a bus net, named with `.` and `<>`.
const DOT_ANGLE: &str = "VERSION 5.8 ;\nDIVIDERCHAR \".\" ;\nBUSBITCHARS \"<>\" ;\nDESIGN alu_top ;\n\
UNITS DISTANCE MICRONS 1000 ;\nCOMPONENTS 2 ;\n\
- u_alu._0042_ blk + PLACED ( 1000 1000 ) N ;\n\
- u_alu._0043_ blk + PLACED ( 9000 4000 ) N ;\nEND COMPONENTS\nNETS 1 ;\n\
- u_alu.y<0> + ROUTED met1 ( 0 1000 ) ( 1000 1000 ) ;\nEND NETS\nEND DESIGN\n";

fn dot_angle() -> PhysicalLayout {
    load_def(&temp("dot_angle.def", DOT_ANGLE), None, PdkPreset::Sky130).unwrap()
}

/// The instance of `module` named `name` read plainly.
fn inst(design: &Design, module: ModuleId, name: &str) -> InstanceId {
    let m = design.module(module);
    m.instances
        .iter()
        .find(|i| i.name.replace('\\', "").trim() == name)
        .unwrap_or_else(|| panic!("no {name}"))
        .id
}

struct H {
    app: App,
    term: Terminal<TestBackend>,
}

impl H {
    fn new(app: App) -> Self {
        let mut h = Self {
            app,
            term: Terminal::new(TestBackend::new(160, 48)).unwrap(),
        };
        h.screen();
        h
    }

    fn screen(&mut self) -> String {
        self.term.draw(|f| self.app.render(f)).unwrap();
        let buf = self.term.backend().buffer();
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn key(&mut self, code: KeyCode) -> String {
        self.app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        self.screen()
    }

    fn keys(&mut self, text: &str) -> String {
        for c in text.chars() {
            self.app
                .handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        self.screen()
    }

    /// A fresh Search for `query`, typed after the `/` that opens it.
    fn search(&mut self, query: &str) -> Vec<SearchHit> {
        if self.app.modal.is_some() {
            self.key(KeyCode::Esc);
        }
        self.keys("/");
        self.keys(query);
        self.hits()
    }

    fn open(&self) -> &Search {
        match &self.app.modal {
            Some(Modal::Search(s)) => s,
            _ => panic!("Search is open"),
        }
    }

    fn hits(&self) -> Vec<SearchHit> {
        self.open().matches().into_iter().cloned().collect()
    }

    fn labels(&mut self, query: &str) -> BTreeSet<String> {
        self.search(query).into_iter().map(|h| h.label).collect()
    }

    /// Whether the buffer's `◀` is bold, on the row that also shows `text`.
    fn marked_row(&self, text: &str) -> Option<bool> {
        let buf = self.term.backend().buffer();
        (0..buf.area.height).find_map(|y| {
            let row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
            let x = (0..buf.area.width).find(|&x| buf[(x, y)].symbol() == "◀")?;
            row.contains(text)
                .then(|| buf[(x, y)].modifier.contains(Modifier::BOLD))
        })
    }
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| s.to_string()).collect()
}

fn view_center(camera: &Camera, canvas: Rect) -> Point {
    camera
        .viewport_aabb(f64::from(canvas.width), f64::from(canvas.height))
        .center()
}

#[test]
fn a_slash_pattern_between_slashes_is_a_case_blind_ascii_regex_over_names_and_paths() {
    let mut h = H::new(App::new(alu()));
    // `//u_alu/` typed: Search opens on `/`, its query is `/u_alu/`.
    let hits = h.search("/u_alu/");
    assert_eq!(h.open().query, "/u_alu/");
    assert!(hits.iter().any(|x| x.label == "u_alu : alu_core"));
    // Its ports match by their path, `u_alu/a`.
    assert!(hits.iter().any(|x| x.label == "a" && x.path.0.len() == 1));
    assert!(hits.iter().all(|x| !x.label.starts_with("u_dec")));

    assert_eq!(h.labels(r"/^rs\d$/"), set(&["rs1", "rs2"]));
    // `\D` keeps its case: lowercased, it would be `\d`.
    assert_eq!(h.labels(r"/^RS\D$/"), BTreeSet::new());
    assert_eq!(h.labels(r"/^u_\w\w$/"), set(&["u_rf : regfile"]));
    assert_eq!(h.labels(r"/\s/"), BTreeSet::new());
    let not_a = h.search("/^u_[^a]/");
    assert!(not_a.iter().any(|x| x.label == "u_dec : decoder"));
    assert!(not_a.iter().any(|x| x.label == "u_rf : regfile"));
    assert!(not_a.iter().all(|x| !x.label.starts_with("u_alu")));
    // `\/` is a slash, so the closing one still ends the pattern.
    let below = h.search(r"/^u_alu\//");
    assert!(!below.is_empty());
    assert!(
        below
            .iter()
            .all(|x| x.path.0.len() == 1 && x.kind != "inst")
    );
}

#[test]
fn an_open_or_broken_regex_lists_nothing_and_backspace_mends_it() {
    let mut h = H::new(App::new(alu()));
    // Still being typed: nothing, and no complaint.
    assert!(h.search("/u_al").is_empty());
    assert_eq!(h.open().error, None);
    h.keys("u/");
    assert!(h.hits().iter().any(|x| x.label == "u_alu : alu_core"));

    let hits = h.search("/[u/");
    let screen = h.screen();
    let error = h.open().error.clone().expect("a regex error");
    assert!(hits.is_empty() && error.starts_with("regex "), "{error}");
    assert!(screen.contains(&error), "{screen}");
    // Enter on no row keeps Search open on the query.
    h.key(KeyCode::Enter);
    assert_eq!(h.open().query, "/[u/");
    h.key(KeyCode::Backspace);
    assert_eq!((h.open().query.as_str(), &h.open().error), ("/[u", &None));
    h.keys("]_alu/");
    assert!(h.hits().iter().any(|x| x.label == "u_alu : alu_core"));
    assert_eq!(h.open().error, None);
}

#[test]
fn a_glob_matches_a_whole_name_or_with_a_slash_the_whole_path() {
    let mut h = H::new(App::new(alu()));
    assert_eq!(
        h.labels("u_*"),
        set(&["u_alu : alu_core", "u_dec : decoder", "u_rf : regfile"])
    );
    assert_eq!(h.labels("ALU_O?"), set(&["alu_op"]));
    assert_eq!(h.labels("*_op"), set(&["alu_op"]));
    // Anchored: `lu_*` starts no name, though text `lu_` is in `u_alu`.
    assert!(h.search("lu_*").is_empty());
    let below = h.search("u_alu/*");
    assert!(below.iter().any(|x| x.label == "zero"));
    assert!(
        below
            .iter()
            .all(|x| x.path.0.len() == 1 && x.kind != "inst")
    );
}

/// `pong` opens `ping` again below it, so the walk lists that instance and
/// steps back out of it without opening it; then a sibling, then the top's.
const CYCLE: &str = "module top (input wire x);\n  ping u_ping (.x(x));\n  leaf u_tail (.x(x));\nendmodule\n\
module ping (input wire x);\n  pong u_pong (.x(x));\nendmodule\n\
module pong (input wire x);\n  ping u_back (.x(x));\n  leaf u_side (.x(x));\nendmodule\n\
module leaf (input wire x);\nendmodule\n";

#[test]
fn path_globs_and_regexes_step_back_out_of_each_instance() {
    let design = rtl(CYCLE);
    let top = design.primary_top().unwrap();
    let u_tail = inst(&design, top, "u_tail");
    let mut h = H::new(App::new(design));
    // Out of a module already open above: its ports listed under it...
    let back = h.search("u_ping/u_pong/u_back/?");
    assert!(!back.is_empty() && back.iter().all(|x| x.label == "x" && x.path.0.len() == 3));
    // ...and the path back where it was for the next sibling.
    let side = h.search("u_ping/u_pong/u_sid?");
    assert_eq!(side.len(), 1);
    assert_eq!(
        (side[0].label.as_str(), side[0].path.0.len()),
        ("u_side : leaf", 2)
    );
    // Out of every open module, back at the top.
    let tail = h.search("u_tail/?");
    assert!(!tail.is_empty() && tail.iter().all(|x| x.label == "x" && x.path.0 == [u_tail]));
    assert_eq!(h.labels("/^u_tail$/"), set(&["u_tail : leaf"]));
    assert_eq!(
        h.labels(r"/^u_ping\/u_pong\/u_side$/"),
        set(&["u_side : leaf"])
    );
}

#[test]
fn a_report_path_finds_a_flattened_cell_and_its_liberty_pin() {
    let design = alu_syn();
    let top = design.primary_top().unwrap();
    let (reg, add) = (
        inst(&design, top, "u_rf/U_REG_0"),
        inst(&design, top, "u_alu/u_add/0"),
    );
    let mut h = H::new(App::new(design));
    for q in ["u_rf/U_REG_0/Q", "alu_top/u_rf/U_REG_0/Q"] {
        let hits = h.search(q);
        assert_eq!(hits.len(), 1, "{q}");
        let hit = &hits[0];
        assert_eq!(
            (
                hit.kind,
                hit.label.as_str(),
                hit.pin.as_deref(),
                hit.pin_verified
            ),
            ("inst", "u_rf/U_REG_0", Some("Q"), true)
        );
        assert_eq!(hit.target, Some(DesignRef::Instance(top, reg)));
    }
    let hits = h.search("u_alu/u_add/0/A");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].target, Some(DesignRef::Instance(top, add)));
    assert_eq!(hits[0].pin.as_deref(), Some("A"));
    // A whole flattened net name, brackets and all.
    let net = h.search("u_rf/regs[0][0]");
    assert_eq!((net.len(), net[0].kind), (1, "net"));
    // A pin the cell does not list is no pin.
    assert!(h.search("u_rf/U_REG_0/NOPE").is_empty());

    h.search("u_rf/U_REG_0/Q");
    h.key(KeyCode::Enter);
    assert_eq!(h.app.status, "Selected u_rf/U_REG_0 (pin Q)");
    assert_eq!(h.app.selected, Some(DesignRef::Instance(top, reg)));
    assert_eq!(h.app.selected_pin, Some(("Q".into(), true)));
}

/// `mid` two levels down, and `sub` under an escaped name with a `/`.
const NESTED: &str = "module leaf (input wire a, output wire y);\n  assign y = a;\nendmodule\n\
module mid (input wire a, output wire y);\n  wire n1;\n  leaf u_leaf (.a(a), .y(n1));\n  assign y = n1;\nendmodule\n\
module sub (input wire a);\n  wire n1;\n  assign n1 = a;\nendmodule\n\
module top (input wire a, output wire y);\n  mid u_mid (.a(a), .y(y));\n  sub \\u_dec/x  (.a(a));\nendmodule\n";

#[test]
fn a_report_path_goes_down_the_hierarchy_and_reads_escapes_and_bus_bits() {
    let design = rtl(NESTED);
    let top = design.primary_top().unwrap();
    let u_mid = inst(&design, top, "u_mid");
    let mid = design.module(top).instance(u_mid).module_id;
    let u_leaf = inst(&design, mid, "u_leaf");
    let n1 = design.module(mid).find_net("n1").unwrap();
    let u_dec = inst(&design, top, "u_dec/x");
    let sub = design.module(top).instance(u_dec).module_id;
    let sub_n1 = design.module(sub).find_net("n1").unwrap();
    let mut h = H::new(App::new(design));

    let pin = h.search("u_mid/u_leaf/a");
    assert_eq!(pin.len(), 1);
    assert_eq!(
        (
            pin[0].target,
            pin[0].path.0.as_slice(),
            pin[0].pin.as_deref()
        ),
        (
            Some(DesignRef::Instance(mid, u_leaf)),
            &[u_mid][..],
            Some("a")
        )
    );
    assert_eq!(pin[0].label, "u_mid/u_leaf");
    for q in ["u_mid/n1", "top/u_mid/n1"] {
        let net = h.search(q);
        assert_eq!(net.len(), 1, "{q}");
        assert_eq!(net[0].target, Some(DesignRef::Net(mid, n1)));
        assert_eq!(
            (net[0].label.as_str(), net[0].pin.as_ref()),
            ("u_mid/n1", None)
        );
    }
    let escaped = h.search(r"u_dec\/x/n1");
    assert_eq!(escaped.len(), 1);
    assert_eq!(escaped[0].target, Some(DesignRef::Net(sub, sub_n1)));
    assert_eq!(escaped[0].path.0, [u_dec]);
    assert!(h.search("u_mid/u_leaf/nope").is_empty());
    h.search("u_mid/u_leaf/a");
    h.key(KeyCode::Enter);
    assert_eq!(h.app.breadcrumb(), "top > u_mid");

    // A bus bit: of an instance's bus pin, else of the net it names.
    let mut h = H::new(App::new(alu()));
    let top = h.app.top;
    let y = h.search("u_alu/y[3]");
    assert_eq!(
        (y.len(), y[0].pin.as_deref(), y[0].pin_verified),
        (1, Some("y"), true)
    );
    let op_a = h.search("alu_top/op_a[3]");
    assert_eq!(op_a.len(), 1);
    assert!(matches!(op_a[0].target, Some(DesignRef::Net(m, _)) if m == top));
}

/// A cell with a two-bit bus pin `D` whose Liberty lists only its bits.
const REG2_LIB: &str = r#"library (t) {
  type (bus2) { base_type : array; data_type : bit; bit_width : 2; bit_from : 1; bit_to : 0; }
  cell (REG2) {
    pg_pin (VDD) { pg_type : primary_power; }
    bus (D) {
      bus_type : bus2;
      direction : input;
      pin (D[1]) { capacitance : 0.003; }
      pin (D[0]) { capacitance : 0.004; }
    }
    bus (Q) { bus_type : bus2; direction : output; }
    pin (CK) { direction : input; clock : true; }
  }
}"#;

#[test]
fn an_exact_pin_comes_before_its_bus() {
    let v = temp(
        "reg2.v",
        "module top (input wire ck, input wire [1:0] d, output wire [1:0] q);\n  REG2 u_reg (.CK(ck), .D(d), .Q(q));\nendmodule\n",
    );
    let mut h = H::new(App::new(load(&[v], &[temp("reg2.lib", REG2_LIB)])));
    let pin = |h: &mut H, q: &str| h.search(q).first().and_then(|x| x.pin.clone());
    assert_eq!(pin(&mut h, "u_reg/D[0]").as_deref(), Some("D[0]"));
    assert_eq!(pin(&mut h, "u_reg/Q[1]").as_deref(), Some("Q"));
    assert!(h.search("u_reg/X").is_empty());
}

#[test]
fn a_layout_path_reads_its_divider_and_bus_bits_and_names_an_unverified_pin() {
    let mut h = H::new(App::new_layout(dot_angle(), None));
    for q in ["u_alu/_0042_/A", "u_alu._0042_.A"] {
        let hits = h.search(q);
        assert_eq!(hits.len(), 1, "{q}");
        assert_eq!(
            (
                hits[0].kind,
                hits[0].label.as_str(),
                hits[0].pin.as_deref(),
                hits[0].pin_verified
            ),
            ("cell", "u_alu._0042_", Some("A"), false)
        );
        assert_eq!(hits[0].target, Some(DesignRef::PhysicalCell(0)));
    }
    let cell = h.search("u_alu._0043_");
    assert_eq!((cell.len(), cell[0].pin.as_ref()), (1, None));
    let net = h.search("u_alu/y[0]");
    assert_eq!((net.len(), net[0].label.as_str()), (1, "u_alu.y<0>"));

    h.search("u_alu/_0042_/A");
    let screen = h.key(KeyCode::Enter);
    assert_eq!(h.app.status, "Selected u_alu._0042_ (pin A, unverified)");
    assert!(screen.contains("Pin       A (unverified)"), "{screen}");
}

#[test]
fn split_lists_a_cell_below_an_rtl_instance_only_for_a_path_and_centres_on_it() {
    let design = alu();
    let top = design.primary_top().unwrap();
    let phys = dot_angle();
    let xprobe = CrossProbeMap::build(&design, top, &phys);
    let mut h = H::new(App::new_layout(phys.clone(), Some((design, xprobe))));
    assert_eq!(h.app.view_mode(), ViewMode::Split);
    // `u_alu`'s own cells cross-probe to it, so text lists only the instance.
    let plain = h.search("u_alu");
    assert!(plain.iter().any(|x| x.label == "u_alu : alu_core"));
    assert!(plain.iter().all(|x| !x.physical()), "{plain:?}");
    // The RTL has no `_0043_` below `u_alu`: the layout's cell is the match.
    let hits = h.search("u_alu/_0043_/B");
    assert_eq!(hits.len(), 1);
    assert_eq!(
        (hits[0].target, hits[0].pin.as_deref(), hits[0].pin_verified),
        (Some(DesignRef::PhysicalCell(1)), Some("B"), false)
    );
    h.key(KeyCode::Enter);
    assert_eq!(h.app.selected, Some(DesignRef::PhysicalCell(1)));
    assert_eq!(h.app.selected_pin, Some(("B".into(), false)));
    let (c, t) = (
        view_center(&h.app.right.camera, h.app.right_canvas()),
        phys.components[1].bbox.center(),
    );
    assert!(
        (c.x - t.x).abs() < 1e-6 && (c.y - t.y).abs() < 1e-6,
        "{c:?} {t:?}"
    );
}

#[test]
fn the_inspector_marks_the_searched_pin_and_follows_each_new_one() {
    let mut h = H::new(App::new(alu_syn()));
    h.search("u_rf/U_REG_0/Q");
    h.key(KeyCode::Enter);
    assert_eq!(h.marked_row(" Q ─"), Some(true), "{}", h.screen());
    assert_eq!(h.marked_row(" D ─"), None);
    // Another pin of the same instance: the Inspector follows.
    h.search("u_rf/U_REG_0/D");
    h.key(KeyCode::Enter);
    assert_eq!(h.marked_row(" D ─"), Some(true), "{}", h.screen());
    assert_eq!(h.marked_row(" Q ─"), None);
    // The instance itself: no pin.
    h.search("u_rf/U_REG_0");
    h.key(KeyCode::Enter);
    assert_eq!(h.app.selected_pin, None);
    assert_eq!((h.marked_row(" D ─"), h.marked_row(" Q ─")), (None, None));
}

// ---------------------------------------------------------------- PathPicker

/// `alu_timing.rpt`: its worst path, `copies` of its MET path in group
/// `feed`, then its hold path, whose slack `bad` misprints.
fn report(copies: usize, bad: bool) -> (TimingReport, CtsReport, TimingAudit) {
    let text = fs::read_to_string(fixture("fixtures/synopsys/alu_timing.rpt")).unwrap();
    let starts: Vec<usize> = text
        .match_indices("  Startpoint:")
        .map(|(i, _)| i)
        .collect();
    let feed = text[starts[1]..starts[2]].replace("Path Group: clk", "Path Group: feed");
    let mut hold = text[starts[2]..].to_string();
    if bad {
        hold = hold.replace("-0.08", "-0.18");
    }
    let src = format!("{}{}{hold}", &text[..starts[1]], feed.repeat(copies));
    parse_timing_with_audit(&src, "k2.rpt").unwrap()
}

/// The gate netlist with `report(copies, bad)` merged.
fn timed(copies: usize, bad: bool) -> H {
    let mut h = H::new(App::new(alu_syn()));
    let (r, c, a) = report(copies, bad);
    h.app.merge_timing_with_audit(r, c, a);
    h.screen();
    h
}

impl H {
    fn sized(app: App, w: u16, h: u16) -> Self {
        let mut h = Self {
            app,
            term: Terminal::new(TestBackend::new(w, h)).unwrap(),
        };
        h.screen();
        h
    }

    fn chord(&mut self, c: char) -> String {
        self.app
            .handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
        self.screen()
    }

    /// The path list's filter and cursor.
    fn picker(&self) -> (String, usize) {
        match &self.app.modal {
            Some(Modal::PathPicker { query, cursor }) => (query.clone(), *cursor),
            other => panic!("{other:?}"),
        }
    }

    fn cursor(&self) -> usize {
        self.picker().1
    }

    fn active(&self) -> usize {
        self.app.sta.as_ref().unwrap().active_path
    }

    fn errors(&self) -> Vec<Option<usize>> {
        self.app.sta.as_ref().unwrap().parity_errors.clone()
    }
}

/// The row of the path list showing `rank` (1-based).
fn ranked(screen: &str, rank: usize) -> Option<&str> {
    let at = format!("{rank:>5} #");
    screen.lines().find(|l| {
        l.find(&at)
            .is_some_and(|i| matches!(&l[..i].chars().last(), Some('◀' | ' ')))
    })
}

#[test]
fn p_lists_the_paths_by_rank_and_report_number_and_enter_shows_one() {
    let mut h = timed(1, false);
    let screen = h.keys("p");
    assert!(screen.contains(" Timing Paths "), "{screen}");
    assert_eq!(h.picker(), (String::new(), 0));
    // Worst first: the report's paths 1, 3 and 2.
    let row = ranked(&screen, 1).unwrap();
    assert!(
        row.contains("◀    1 #1 ") && row.contains("-0.420 ns VIOLATED"),
        "{row}"
    );
    assert!(row.contains("u_rf/U_REG_0 → u_rf/U_REG_0"), "{row}");
    assert!(
        ranked(&screen, 2).unwrap().contains("    2 #3 "),
        "{screen}"
    );
    let row = ranked(&screen, 3).unwrap();
    assert!(
        row.contains("    3 #2 ") && row.contains("1.150 ns MET"),
        "{row}"
    );
    assert!(row.contains("[feed] instr[28] → result_out[0]"), "{row}");
    assert!(screen.contains("> "), "{screen}");
    assert!(screen.contains("3/3"), "{screen}");
    assert!(screen.contains("·: not checked"), "{screen}");

    h.key(KeyCode::Down);
    h.key(KeyCode::Enter);
    assert!(h.app.modal.is_none());
    assert_eq!(h.active(), 1);
    assert!(
        h.app
            .status
            .starts_with("Timing path 2/3: u_rf/U_REG_1 → u_rf/U_REG_1, slack -0.080 ns VIOLATED"),
        "{}",
        h.app.status
    );
    // Open again on the path shown.
    let screen = h.keys("p");
    assert_eq!(h.cursor(), 1);
    assert!(
        ranked(&screen, 2).unwrap().contains("◀    2 #3 "),
        "{screen}"
    );
}

#[test]
fn every_word_must_match_and_enter_maps_the_filtered_row_to_its_rank() {
    let mut h = timed(1, false);
    h.keys("p");
    let screen = h.keys("FEED");
    assert!(screen.contains("1/3"), "{screen}");
    assert!(ranked(&screen, 3).is_some() && ranked(&screen, 1).is_none());

    // `u_rf violated` holds for paths 1 and 3; `#3` keeps only the report's third.
    h.key(KeyCode::Esc);
    h.keys("p");
    let screen = h.keys("u_rf violated");
    assert!(screen.contains("2/3"), "{screen}");
    let screen = h.keys(" #3");
    assert!(screen.contains("1/3"), "{screen}");
    h.key(KeyCode::Enter);
    assert_eq!((h.app.modal.is_none(), h.active()), (true, 1));

    // A rank and a check kind are words too.
    h.keys("p");
    let screen = h.keys("3 setup");
    assert!(
        screen.contains("1/3") && ranked(&screen, 3).is_some(),
        "{screen}"
    );
    h.key(KeyCode::Enter);
    assert_eq!(h.active(), 2);

    // Nothing matches: Enter stays, Backspace mends.
    h.keys("p");
    let screen = h.keys("zzz");
    assert!(
        screen.contains("No matching path") && screen.contains("0/3"),
        "{screen}"
    );
    h.key(KeyCode::Enter);
    assert_eq!(h.picker(), ("zzz".to_string(), 0));
    assert_eq!(h.active(), 2);
    h.key(KeyCode::Backspace);
    h.key(KeyCode::Backspace);
    let screen = h.key(KeyCode::Backspace);
    assert!(screen.contains("3/3"), "{screen}");
}

#[test]
fn the_list_pages_jumps_steps_with_ctrl_and_repeats_held_keys() {
    // 23 paths; 160x48 shows the list 100x24, 20 of them a page.
    let mut h = timed(21, false);
    h.keys("p");
    for (code, want) in [
        (KeyCode::PageDown, 20),
        (KeyCode::PageDown, 22),
        (KeyCode::PageUp, 2),
        (KeyCode::Home, 0),
        (KeyCode::Up, 0),
        (KeyCode::End, 22),
        (KeyCode::Down, 22),
        (KeyCode::Up, 21),
    ] {
        h.key(code);
        assert_eq!(h.cursor(), want, "{code:?}");
    }
    h.chord('p');
    assert_eq!(h.cursor(), 20);
    h.chord('n');
    assert_eq!(h.cursor(), 21);
    let held = KeyEvent::new_with_kind(KeyCode::Up, KeyModifiers::NONE, KeyEventKind::Repeat);
    h.app.handle_key(held);
    h.app.handle_key(held);
    assert_eq!(h.cursor(), 19);
    // Scrolled so the cursor's row is the last: rank 1 is off the list.
    let screen = h.key(KeyCode::End);
    assert!(
        ranked(&screen, 23).is_some() && ranked(&screen, 1).is_none(),
        "{screen}"
    );
    // A held Enter or Esc does nothing.
    let enter = KeyEvent::new_with_kind(KeyCode::Enter, KeyModifiers::NONE, KeyEventKind::Repeat);
    h.app.handle_key(enter);
    assert_eq!(h.cursor(), 22);
    h.key(KeyCode::Esc);
    assert!(h.app.modal.is_none());
    assert_eq!(h.active(), 0);
}

#[test]
fn a_narrow_list_keeps_rank_number_slack_and_verdict_and_a_flat_one_has_no_rows() {
    let (r, c, a) = report(1, false);
    let mut app = App::new(alu_syn());
    app.merge_timing_with_audit(r, c, a);
    let mut h = H::sized(app, 60, 12);
    let screen = h.keys("p");
    let row = ranked(&screen, 1).unwrap();
    assert!(
        row.contains("◀    1 #1        -0.420 ns VIOLATED ok"),
        "{row}\n{screen}"
    );
    assert!(ranked(&screen, 3).is_some(), "{screen}");

    // Two rows inside the border: the filter and the legend, no path.
    let (r, c, a) = report(1, false);
    let mut app = App::new(alu_syn());
    app.merge_timing_with_audit(r, c, a);
    let mut h = H::sized(app, 60, 4);
    let screen = h.keys("p");
    assert!(ranked(&screen, 1).is_none(), "{screen}");
    h.key(KeyCode::PageDown);
    h.key(KeyCode::Down);
    assert_eq!(h.cursor(), 2);
    h.key(KeyCode::Enter);
    assert_eq!(h.active(), 2);
}

#[test]
fn parity_shows_once_a_path_is_checked_and_stays_across_path_steps() {
    let mut h = timed(1, true);
    let first = h.errors();
    assert_eq!(first, [Some(0), None, None]);
    let screen = h.keys("p");
    assert!(
        ranked(&screen, 1).unwrap().contains("VIOLATED ok "),
        "{screen}"
    );
    assert!(
        ranked(&screen, 2).unwrap().contains("VIOLATED · "),
        "{screen}"
    );
    assert!(
        ranked(&screen, 3).unwrap().contains("MET      · "),
        "{screen}"
    );
    h.key(KeyCode::Esc);

    // The misprinted hold slack is an error of its sums.
    h.keys("}");
    let n = h.errors()[1].unwrap();
    assert!(n > 0);
    assert_eq!(
        n,
        h.app
            .sta
            .as_ref()
            .unwrap()
            .parity
            .as_ref()
            .unwrap()
            .errors
            .len()
    );
    h.keys("}");
    h.keys("{{");
    assert_eq!(h.errors(), [Some(0), Some(n), Some(0)]);
    let screen = h.keys("p");
    let row = ranked(&screen, 2).unwrap();
    assert!(row.contains(&format!("VIOLATED PT!{n} ")), "{row}");
    assert!(
        ranked(&screen, 3).unwrap().contains("MET      ok "),
        "{screen}"
    );
    // The list opened from the palette, as from `p`.
    h.key(KeyCode::Esc);
    h.keys(":path picker");
    h.key(KeyCode::Enter);
    assert_eq!(h.picker(), (String::new(), 0));
}

#[test]
fn another_view_design_or_audit_checks_again_and_another_report_closes_the_list() {
    let mut h = timed(1, true);
    h.keys("}");
    h.keys("}");
    let n = h.errors()[1].unwrap();
    assert_eq!(h.errors(), [Some(0), Some(n), Some(0)]);
    // Another view: only the path shown is checked again at once.
    h.keys("v");
    let errors = h.errors();
    assert!(
        errors[..2] == [None, None] && errors[2].is_some(),
        "{errors:?}"
    );
    h.keys("v");
    h.keys("}");
    h.keys("}");
    assert!(h.errors().iter().all(Option::is_some));
    // The design read again.
    h.app.reload(Ok(alu_syn()));
    h.screen();
    assert_eq!(h.errors(), [None, Some(n), None]);
    // The audit read again.
    h.keys("}");
    let (_, _, audit) = report(1, true);
    h.app.set_timing_audit(audit);
    h.screen();
    assert_eq!(h.errors()[..2], [None, None]);

    // A shorter report replaces the paths under the open list, then a longer.
    h.keys("p");
    h.key(KeyCode::End);
    let (r, c, a) = report(0, false);
    h.app.merge_timing_with_audit(r, c, a);
    let screen = h.screen();
    assert!(
        h.app.modal.is_none() && !screen.contains(" Timing Paths "),
        "{screen}"
    );
    assert_eq!((h.active(), h.errors().len()), (0, 2));
    h.keys("p");
    assert_eq!(h.cursor(), 0);
    let (r, c, a) = report(21, false);
    h.app.merge_timing_with_audit(r, c, a);
    h.screen();
    assert!(h.app.modal.is_none());
    assert_eq!(h.errors().len(), 23);
    assert_eq!(h.errors()[0], Some(0));
}

#[test]
fn p_needs_timing_paths() {
    let mut h = H::new(App::new(alu_syn()));
    h.keys("p");
    assert!(h.app.modal.is_none());
    h.keys(":path picker");
    h.key(KeyCode::Enter);
    assert!(h.app.modal.is_none());
    assert_eq!(
        h.app.status,
        "Open Timing Path Picker: needs timing paths (--timing)"
    );
}

// ------------------------------------------------------------- SPEF Hottest

/// `u_alu`, its look-alike `u_alu_2`, an escaped `u_dec/x` and an empty
/// `u_spare`, each a `mid` around a `leaf`.
const SUBS: &str = "module leaf(input a, output y);\n  assign y = a;\nendmodule\n\
module mid(input a, output y);\n  wire n1;\n  leaf u_l(.a(a), .y(n1));\n  assign y = n1;\nendmodule\n\
module top(input a, output y, output z, output w, output v);\n  mid u_alu(.a(a), .y(y));\n\
  mid u_alu_2(.a(a), .y(z));\n  mid \\u_dec/x (.a(a), .y(w));\n  mid u_spare(.a(a), .y(v));\nendmodule\n";

/// Nine nets worst first: those with `*RES` by 0.5RC, then the `*CAP`-only.
fn subs_spef() -> SpefSummary {
    let nets = [
        ("u_alu_2/n1", 0.100, Some(1.0)),
        (r"u_dec\/x/n1", 0.080, Some(1.0)),
        ("u_alu", 0.070, Some(1.0)),
        ("u_alu/n1", 0.060, Some(1.0)),
        ("u_alu/u_l/q", 0.050, Some(1.0)),
        ("u_alu/n2", 0.040, Some(1.0)),
        ("top_n", 0.010, Some(0.1)),
        ("u_alu/n9", 0.500, None),
        ("u_alu_2/n9", 0.300, None),
    ];
    let mut text = String::from(
        "*SPEF \"IEEE 1481-1998\"\n*DESIGN \"top\"\n*DIVIDER /\n*DELIMITER :\n\
         *BUS_DELIMITER []\n*T_UNIT 1 NS\n*C_UNIT 1 PF\n*R_UNIT 1 KOHM\n",
    );
    for (name, cap, res) in nets {
        text += &format!("*D_NET {name} {cap}\n*CAP\n1 {name} {cap}\n");
        if let Some(r) = res {
            text += &format!("*RES\n1 {name} {name}:1 {r}\n");
        }
        text += "*END\n";
    }
    let spef = parse_spef(text.as_bytes()).unwrap();
    assert_eq!(spef.nets.len(), 9);
    spef
}

/// The SPEF lines of the Inspector, from its heading to the box's end.
fn spef_part(screen: &str) -> String {
    let rows: Vec<String> = screen
        .lines()
        .map(|l| {
            let cells: Vec<&str> = l.split('│').collect();
            cells
                .get(cells.len().saturating_sub(2))
                .unwrap_or(&"")
                .trim_end()
                .to_string()
        })
        .collect();
    let at = rows
        .iter()
        .position(|r| r.starts_with("SPEF"))
        .expect(screen);
    rows[at..]
        .iter()
        .take(10)
        .cloned()
        .collect::<Vec<_>>()
        .join("\n")
}

impl H {
    /// Opens the instance `name` of the module shown, its selection cleared.
    fn dive(&mut self, module: ModuleId, id: InstanceId) -> String {
        self.app.selected = Some(DesignRef::Instance(module, id));
        self.key(KeyCode::Enter);
        self.app.selected = None;
        spef_part(&self.screen())
    }
}

#[test]
fn a_submodule_lists_only_its_own_nets_by_their_index_in_the_spef() {
    let design = rtl(SUBS);
    let top = design.primary_top().unwrap();
    let mid = design.module(top).instances[0].module_id;
    let [u_alu, u_alu_2, u_dec, u_spare] =
        ["u_alu", "u_alu_2", "u_dec/x", "u_spare"].map(|n| inst(&design, top, n));
    let u_l = inst(&design, mid, "u_l");
    let mut app = App::new(design);
    app.set_spef(subs_spef());
    let mut h = H::sized(app, 240, 60);
    let whole = spef_part(&h.screen());
    assert!(
        whole.contains("Nets      9 extracted") && whole.contains("Hottest (0.5ΣRC est)"),
        "{whole}"
    );

    // Four below u_alu, the top three shown; not the top net u_alu.
    let part = h.dive(top, u_alu);
    assert!(part.contains("Nets      4 of 9 extracted"), "{part}");
    assert!(part.contains("Hottest in u_alu (0.5ΣRC est)"), "{part}");
    for net in ["u_alu/n1", "u_alu/u_l/q", "u_alu/n2"] {
        assert!(part.contains(&format!(" {net}  ")), "{net}\n{part}");
    }
    assert!(
        !part.contains("u_alu/n9") && !part.contains("u_alu_2"),
        "{part}"
    );
    assert!(!part.lines().any(|l| l.starts_with(" u_alu  ")), "{part}");
    // Down again, then back up to the top.
    let part = h.dive(mid, u_l);
    assert!(part.contains("Nets      1 of 9 extracted"), "{part}");
    assert!(
        part.contains("Hottest in u_alu/u_l (0.5ΣRC est)") && part.contains(" u_alu/u_l/q  "),
        "{part}"
    );
    h.key(KeyCode::Char('u'));
    h.key(KeyCode::Char('u'));
    h.key(KeyCode::Esc);
    assert_eq!(spef_part(&h.screen()), whole);

    // The look-alike's *CAP-only net reads its own bit: no R, no estimate.
    let part = h.dive(top, u_alu_2);
    assert!(part.contains("Nets      2 of 9 extracted"), "{part}");
    assert!(
        part.contains(" u_alu_2/n9  -") && part.contains("300.0 fF  -"),
        "{part}"
    );
    assert!(part.contains(" u_alu_2/n1  50.0 ps"), "{part}");
    h.key(KeyCode::Char('u'));

    // An escaped divider stays in its instance's name.
    let part = h.dive(top, u_dec);
    assert!(part.contains("Nets      1 of 9 extracted"), "{part}");
    assert!(part.contains(r" u_dec\/x/n1  40.0 ps"), "{part}");
    h.key(KeyCode::Char('u'));

    let part = h.dive(top, u_spare);
    assert!(part.contains("Nets      0 of 9 extracted"), "{part}");
    assert!(part.contains("Hottest in u_spare (0.5ΣRC est)"), "{part}");
    assert!(part.contains(" (none under u_spare)"), "{part}");
}

#[test]
fn a_layout_alone_and_the_gate_pane_keep_the_whole_spef() {
    let mut app = App::new_layout(dot_angle(), None);
    app.set_spef(subs_spef());
    let mut h = H::sized(app, 240, 60);
    let part = spef_part(&h.screen());
    assert!(
        part.contains("Nets      9 extracted") && part.contains("Hottest (0.5ΣRC est)"),
        "{part}"
    );

    let design = rtl(SUBS);
    let top = design.primary_top().unwrap();
    let u_alu = inst(&design, top, "u_alu");
    let gate = rtl(SUBS);
    let mut app = App::new(design);
    app.set_compare(gate, top);
    app.set_spef(subs_spef());
    let mut h = H::sized(app, 240, 60);
    let whole = spef_part(&h.screen());
    assert!(h.dive(top, u_alu).contains("Hottest in u_alu"));
    h.app.focus = sililand::tui::Focus::RightCanvas;
    let part = spef_part(&h.screen());
    assert_eq!(part, whole);
}
