//! Phase D2 wiring: `export --cross-section` on the command line, and the
//! TUI's `e` and palette saves of the waveform (VCD) and of the cut line
//! (SVG), which number their files rather than replace one.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use flate2::read::MultiGzDecoder;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::Modifier;
use sililand::export::cross_section::export_cross_section_svg;
use sililand::export::svg::SvgTheme;
use sililand::lab::{LessonPayload, load_lesson};
use sililand::phys::{PdkStack, chip_to_world, load_def_unindexed_with_stack, load_drc, load_lef};
use sililand::render::{SurfaceArg, TerminalCaps};
use sililand::scene::Point;
use sililand::tui::{App, Focus};
use sililand::vcd::{VcdData, load_vcd, parse_vcd};

const DEF: &str = "fixtures/synopsys/alu_icc2.def";
const LEF: &str = "fixtures/layout/alu_sky130.lef";
const TF: &str = "fixtures/synopsys/mini_pdk.tf";
const DRC: &str = "fixtures/synopsys/alu_drc.rve";
const VG: &str = "fixtures/synopsys/alu_syn.vg";
const LIB: &str = "fixtures/synopsys/mini_stdcell.lib";
const VCD: &str = "fixtures/synopsys/alu_sim.vcd";
/// The Lab 8 cut line in chip coordinates.
const CUT: &str = "56,14.125,32,40.375";

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// A new, empty directory for one test.
fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sililand_d2_{}_{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn sililand(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sililand"))
        .args(args)
        .current_dir(root())
        .env_remove("TMUX")
        .output()
        .unwrap()
}

/// stdout of `export <DEF on its LEF and tech file> args -o out`, which must succeed.
fn export_def(args: &[&str], out: &Path) -> String {
    let base = ["export", DEF, "--lef", LEF, "--layer-map", TF];
    let o = sililand(&[&base[..], args, &["-o", s(out)]].concat());
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{args:?}: {err}");
    String::from_utf8(o.stdout).unwrap()
}

/// stderr of `args`, which must fail without writing to stdout.
fn refused(args: &[&str]) -> String {
    let o = sililand(args);
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(!o.status.success(), "{args:?} succeeded: {err}");
    assert!(o.stdout.is_empty(), "{args:?} wrote to stdout");
    err
}

/// The section the CLI slices for chip points `a` to `b`, as SVG.
fn library_svg(layers: &[&str], a: Point, b: Point, theme: SvgTheme, drc: bool) -> String {
    let stack = PdkStack::from_layer_map_file(&root().join(TF)).unwrap();
    let lef = load_lef(&[root().join(LEF)]).unwrap();
    let mut phys = load_def_unindexed_with_stack(&root().join(DEF), Some(&lef), &stack).unwrap();
    if !layers.is_empty() {
        let names: Vec<String> = layers.iter().map(|l| l.to_string()).collect();
        phys.layers = phys.filter_layers(&names).unwrap();
    }
    let report = drc.then(|| load_drc(&root().join(DRC)).unwrap());
    let section = phys.slice_cross_section(
        chip_to_world(a),
        chip_to_world(b),
        None,
        None,
        report.as_ref(),
    );
    export_cross_section_svg(&section, theme, drc)
}

#[test]
fn export_cross_section_matches_the_library_writer_in_every_theme() {
    let dir = tmp("cli");
    let (a, b) = (Point::new(56.0, 14.125), Point::new(32.0, 40.375));
    let mut dark = String::new();
    for (name, theme) in [
        ("dark", SvgTheme::Dark),
        ("light", SvgTheme::Light),
        ("plotter", SvgTheme::Plotter),
    ] {
        let out = dir.join(format!("alu.{name}.xsec.svg"));
        let cut = format!("--cross-section={CUT}");
        let args = [
            "--layers",
            "met1,via,met2",
            "--drc",
            DRC,
            &cut,
            "--theme",
            name,
        ];
        let stdout = export_def(&args, &out);
        assert!(
            stdout.contains("Exported the cross-section of alu_top to")
                && stdout.contains("(3 layers, L=35.57 µm)"),
            "{stdout}"
        );
        let svg = fs::read_to_string(&out).unwrap();
        let want = library_svg(&["met1", "via", "met2"], a, b, theme, true);
        assert_eq!(svg, want, "{name}");
        assert!(svg.contains(r#"<g id="layer-drc">"#), "{name}");
        if theme == SvgTheme::Dark {
            dark = svg;
        }
    }

    // .gz compresses the same SVG.
    let gz = dir.join("alu.xsec.svg.gz");
    let cut = format!("--cross-section={CUT}");
    export_def(&["--layers", "met1,via,met2", "--drc", DRC, &cut], &gz);
    let bytes = fs::read(&gz).unwrap();
    assert!(bytes.starts_with(&[0x1f, 0x8b]));
    let mut plain = String::new();
    MultiGzDecoder::new(bytes.as_slice())
        .read_to_string(&mut plain)
        .unwrap();
    assert_eq!(plain, dark);

    // Negative coordinates as a separate value, every layer, no DRC.
    let out = dir.join("neg.svg");
    let stdout = export_def(&["--cross-section", "-8,-2.5,40,-6"], &out);
    assert!(stdout.contains("L=48.13 µm"), "{stdout}");
    let svg = fs::read_to_string(&out).unwrap();
    let (a, b) = (Point::new(-8.0, -2.5), Point::new(40.0, -6.0));
    assert_eq!(svg, library_svg(&[], a, b, SvgTheme::Dark, false));
    assert!(svg.contains("Cross-Section (-8.00, -2.50) -&gt; (40.00, -6.00) µm"));
    assert!(!svg.contains("layer-drc"));
    // An unknown layer fails as the top-view export does.
    let err = refused(&[
        "export",
        DEF,
        "--layers",
        "met9",
        "--cross-section",
        CUT,
        "-o",
        s(&dir.join("x.svg")),
    ]);
    assert!(err.contains("met9"), "{err}");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn export_cross_section_refusals_keep_the_output_file() {
    let dir = tmp("refuse");
    let kept = dir.join("kept.svg");
    fs::write(&kept, "sentinel").unwrap();
    let o = s(&kept);
    let analysis: [[&str; 2]; 6] = [
        ["--timing", "fixtures/synopsys/alu_timing.rpt"],
        ["--sdc", "fixtures/synopsys/alu.sdc"],
        ["--sdf", "fixtures/synopsys/alu.sdf"],
        ["--saif", "fixtures/synopsys/alu.saif"],
        ["--power", "fixtures/synopsys/alu_power.rpt"],
        ["--spef", "fixtures/synopsys/alu.spef"],
    ];
    let mut cases: Vec<(Vec<&str>, String)> = vec![
        (
            vec!["export", VG, "--lib", LIB, "--cross-section", CUT],
            "--cross-section does not apply to Verilog or Yosys JSON input".into(),
        ),
        (
            vec!["export", DEF, "--vcd", VCD, "--cross-section", CUT],
            "--vcd does not apply to the layout".into(),
        ),
        (
            vec!["export", DEF, "--mode", "pnr", "--cross-section", CUT],
            "--mode pnr does not apply to the layout".into(),
        ),
        (
            vec!["export", DEF, "--cross-section", "NaN,1,2,3"],
            "must be finite numbers".into(),
        ),
        (
            vec!["export", DEF, "--cross-section", "1,-2,1,-2"],
            "the two points of the cut line are the same".into(),
        ),
        (
            vec!["export", DEF, "--cross-section", "1,2,3"],
            "expected X0,Y0,X1,Y1, got 3 numbers".into(),
        ),
        (
            vec!["export", DEF, "--cross-section", "1,2,x,4"],
            "invalid value '1,2,x,4' for '--cross-section".into(),
        ),
    ];
    for [flag, file] in analysis {
        cases.push((
            vec!["export", DEF, flag, file, "--cross-section", CUT],
            format!("{flag} does not apply with --cross-section"),
        ));
    }
    let mut all = vec!["export", DEF, "--cross-section", CUT];
    all.extend(analysis.iter().flatten());
    cases.push((
        all,
        "--timing, --sdc, --sdf, --saif, --power, --spef do not apply with --cross-section".into(),
    ));
    for (args, why) in cases {
        let err = refused(&[&args[..], &["-o", o]].concat());
        assert!(err.contains(&why), "{args:?}: {err}");
        assert_eq!(fs::read_to_string(&kept).unwrap(), "sentinel", "{args:?}");
    }
    fs::remove_dir_all(&dir).unwrap();
}

struct H {
    app: App,
    term: Terminal<TestBackend>,
}

impl H {
    fn new(app: App, dir: &Path) -> Self {
        let mut h = Self {
            app,
            term: Terminal::new(TestBackend::new(120, 40)).unwrap(),
        };
        h.app.export_dir = dir.to_path_buf();
        h.draw();
        h
    }

    fn lesson(id: u8, dir: &Path) -> Self {
        let loaded = load_lesson(id).unwrap();
        let app = App::from_lab_lesson(loaded, TerminalCaps::default(), SurfaceArg::Auto).unwrap();
        Self::new(app, dir)
    }

    fn draw(&mut self) {
        self.term.draw(|f| self.app.render(f)).unwrap();
    }

    fn rows(&mut self) -> Vec<String> {
        self.draw();
        let buf = self.term.backend().buffer();
        (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect())
            .collect()
    }

    fn screen(&mut self) -> String {
        self.rows().join("\n")
    }

    /// The palette row under its cursor.
    fn highlighted(&mut self) -> String {
        let rows = self.rows();
        let buf = self.term.backend().buffer();
        let reversed =
            |y: u16| (0..buf.area.width).any(|x| buf[(x, y)].modifier.contains(Modifier::REVERSED));
        let y = (0..buf.area.height)
            .find(|&y| reversed(y))
            .expect("a highlighted row");
        rows[usize::from(y)].clone()
    }

    fn key(&mut self, code: KeyCode) {
        self.app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        self.draw();
    }

    fn press(&mut self, c: char) {
        self.key(KeyCode::Char(c));
    }

    fn type_text(&mut self, text: &str) {
        text.chars().for_each(|c| self.press(c));
    }

    /// `query` typed into a fresh palette, then `Enter`.
    fn run(&mut self, query: &str) {
        self.press(':');
        self.type_text(query);
        self.key(KeyCode::Enter);
        assert!(self.app.modal.is_none(), "{query}");
    }

    fn focus(&mut self, focus: Focus) {
        for _ in 0..10 {
            if self.app.focus == focus {
                return;
            }
            self.key(KeyCode::Tab);
        }
        panic!("no {focus:?} focus");
    }

    fn vcd(&self) -> &VcdData {
        &self.app.vcd().expect("a waveform").data
    }

    /// The file the status line says was saved, which must be `dir/name`.
    #[track_caller]
    fn saved(&self, dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        assert_eq!(self.app.status, format!("Saved {}", path.display()));
        path
    }
}

fn read_vcd(path: &Path) -> VcdData {
    parse_vcd(fs::read(path).unwrap().as_slice()).unwrap()
}

/// The files in `dir`, sorted.
fn files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = (fs::read_dir(dir).unwrap())
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn lab7_sandbox_e_and_the_palette_save_numbered_vcds_beside_a_dump() {
    let dir = tmp("lab7");
    let dump = dir.join("alu_top.vcd");
    fs::write(&dump, "sentinel").unwrap();
    let mut h = H::lesson(7, &dir);
    assert_eq!(h.app.focus, Focus::Sandbox);
    h.press('j');
    h.key(KeyCode::Enter);
    h.type_text("0x20042001");
    h.key(KeyCode::Enter);
    h.press('.');

    h.press('e');
    let first = h.saved(&dir, "alu_top_1.vcd");
    assert_eq!(fs::read_to_string(&dump).unwrap(), "sentinel");
    assert_eq!(&read_vcd(&first), h.vcd());
    h.run("save vcd");
    let second = h.saved(&dir, "alu_top_2.vcd");
    assert_eq!(fs::read(&second).unwrap(), fs::read(&first).unwrap());

    // While a value is typed, e is a hex digit: it drives the input.
    let steps = h.vcd().timestamps().len();
    h.key(KeyCode::Enter);
    h.type_text("0xe");
    h.key(KeyCode::Enter);
    assert_eq!(h.vcd().timestamps().len(), steps + 1);
    assert_eq!(
        files(&dir),
        ["alu_top.vcd", "alu_top_1.vcd", "alu_top_2.vcd"]
    );

    // On the canvas and the waveform, e still saves the view as SVG, the
    // second beside the first.
    h.focus(Focus::Canvas);
    h.press('e');
    let first = h.saved(&dir, "alu_top.svg");
    let svg = fs::read_to_string(&first).unwrap();
    assert!(svg.starts_with("<svg"));
    h.focus(Focus::Waveform);
    h.press('e');
    let second = h.saved(&dir, "alu_top_1.svg");
    assert!(fs::read_to_string(&second).unwrap().starts_with("<svg"));
    assert_eq!(fs::read_to_string(&first).unwrap(), svg);
    assert_eq!(
        files(&dir),
        [
            "alu_top.svg",
            "alu_top.vcd",
            "alu_top_1.svg",
            "alu_top_1.vcd",
            "alu_top_2.vcd"
        ]
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn lab8_xsec_e_and_the_palette_save_numbered_svgs() {
    let dir = tmp("lab8");
    let mut h = H::lesson(8, &dir);
    assert_eq!(h.app.focus, Focus::CrossSection);
    h.press('e');
    let first = h.saved(&dir, "alu_top.xsec.svg");
    h.run("save xsec");
    let second = h.saved(&dir, "alu_top_1.xsec.svg");
    let svg = fs::read_to_string(&first).unwrap();
    assert_eq!(fs::read_to_string(&second).unwrap(), svg);
    let section = h.app.cross_section().unwrap().section().unwrap();
    let drc = h.app.layout.drc_visible;
    assert!(drc);
    assert_eq!(svg, export_cross_section_svg(section, SvgTheme::Dark, drc));
    assert!(svg.contains("L=35.57 µm") && svg.contains(r#"<g id="layer-drc">"#));

    // Without the cut line the palette lists it below what can run, and
    // says how to get one.
    h.key(KeyCode::Esc);
    assert!(h.app.cross_section().is_none());
    h.press(':');
    h.type_text("save xsec");
    let screen = h.screen();
    let row = (screen.lines())
        .find(|l| l.contains("Save Cross-Section as SVG"))
        .unwrap_or_else(|| panic!("{screen}"));
    assert!(row.contains("[n/a]"), "{row}");
    while !h.highlighted().contains("Save Cross-Section as SVG") {
        h.key(KeyCode::Down);
    }
    h.key(KeyCode::Enter);
    assert!(h.app.cross_section().is_none());
    assert_eq!(
        h.app.status,
        "Save Cross-Section as SVG: open the cross-section (X) first"
    );
    assert_eq!(files(&dir), ["alu_top.xsec.svg", "alu_top_1.xsec.svg"]);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn lab2_gate_sandbox_saves_a_gate_vcd() {
    let dir = tmp("lab2");
    let mut h = H::lesson(2, &dir);
    h.press('S');
    assert_eq!(h.app.focus, Focus::Sandbox);
    h.press('.');
    h.press('e');
    let saved = h.saved(&dir, "alu_top.gate.vcd");
    assert_eq!(&read_vcd(&saved), h.vcd());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_layout_alone_saves_its_dump_as_waveform_vcd() {
    let dir = tmp("layout");
    let LessonPayload::Layout { phys, .. } = load_lesson(8).unwrap().payload else {
        panic!("lesson 8 is a layout");
    };
    let mut h = H::new(App::new_layout(*phys, None), &dir);
    let dump = load_vcd(&root().join(VCD)).unwrap();
    h.app.set_vcd(dump.clone());
    h.draw();
    h.run("save vcd");
    let saved = h.saved(&dir, "waveform.vcd");
    assert_eq!(read_vcd(&saved), dump);
    fs::remove_dir_all(&dir).unwrap();
}
