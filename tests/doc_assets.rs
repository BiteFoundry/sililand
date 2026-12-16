//! The showcase images of `docs/assets/`: every one is present, whole
//! and linked from the README. The ignored tests regenerate the six made
//! from the library and the TUI:
//! `cargo test --release --test doc_assets -- --ignored`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use sililand::export::cross_section::export_cross_section_svg;
use sililand::export::svg::SvgTheme;
use sililand::lab::load_lesson;
use sililand::phys::{
    PdkStack, PhysicalLayout, chip_to_world, die_blend, load_def_with_stack, load_drc, load_lef,
};
use sililand::power::load_report_power;
use sililand::render::{HalfBlockSurface, SurfaceArg, TerminalCaps, rasterize_scene};
use sililand::scene::{Camera, Point};
use sililand::sta::parse_timing_with_cts;
use sililand::tui::{ActivityMode, App, Modal, ViewerAnalysis};

const ASSETS: [&str; 10] = [
    "alu_plotter.svg",
    "alu_pnr.svg",
    "alu_sky130_layout.svg",
    "rv32i_schematic.svg",
    "alu_xsec.svg",
    "alu_power_sta.svg",
    "alu_die_optical.png",
    "tui_sandbox.svg",
    "tui_palette.svg",
    "tui_analysis.svg",
];

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn asset(name: &str) -> PathBuf {
    root().join("docs/assets").join(name)
}

fn save(name: &str, bytes: &[u8]) {
    fs::write(asset(name), bytes).unwrap();
    println!("docs/assets/{name}: {} bytes", bytes.len());
}

#[test]
fn every_asset_is_whole_and_the_readme_links_only_existing_ones() {
    for name in ASSETS {
        let bytes = fs::read(asset(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(!bytes.is_empty(), "{name}");
        if name.ends_with(".png") {
            assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"), "{name}");
        } else {
            let svg = String::from_utf8(bytes).unwrap();
            assert!(svg.starts_with("<svg"), "{name}");
            assert!(svg.trim_end().ends_with("</svg>"), "{name}");
        }
    }
    let readme = fs::read_to_string(root().join("README.md")).unwrap();
    // Every file path under docs/assets/, not the directory named in prose.
    let linked: Vec<&str> = (readme.match_indices("docs/assets/"))
        .map(|(at, _)| {
            let rest = &readme[at..];
            let end = rest
                .find([')', '"', '\'', '`', ' ', ']', '>'])
                .unwrap_or(rest.len());
            &rest[..end]
        })
        .filter(|path| path.len() > "docs/assets/".len())
        .collect();
    for path in &linked {
        assert!(root().join(path).is_file(), "README links {path}");
    }
    for name in ASSETS {
        let path = format!("docs/assets/{name}");
        assert!(linked.contains(&path.as_str()), "README misses {path}");
    }
}

fn fixture(rel: &str) -> PathBuf {
    root().join("fixtures").join(rel)
}

/// The ICC2 ALU on its LEF and tech file, indexed with its die map.
fn icc2() -> PhysicalLayout {
    let stack = PdkStack::from_layer_map_file(&fixture("synopsys/mini_pdk.tf")).unwrap();
    let lef = load_lef(&[fixture("layout/alu_sky130.lef")]).unwrap();
    load_def_with_stack(&fixture("synopsys/alu_icc2.def"), Some(&lef), &stack).unwrap()
}

#[test]
#[ignore = "regenerate docs/assets: cargo test --release --test doc_assets -- --ignored"]
fn generate_alu_xsec_svg() {
    let phys = icc2();
    let drc = load_drc(&fixture("synopsys/alu_drc.rve")).unwrap();
    // The Lab 8 cut line, across the ALU's metal and its DRC markers.
    let (a, b) = (Point::new(56.0, 14.125), Point::new(32.0, 40.375));
    let section =
        phys.slice_cross_section(chip_to_world(a), chip_to_world(b), None, None, Some(&drc));
    assert!(!section.stack.is_empty());
    let svg = export_cross_section_svg(&section, SvgTheme::Dark, true);
    save("alu_xsec.svg", svg.as_bytes());
}

#[test]
#[ignore = "regenerate docs/assets: cargo test --release --test doc_assets -- --ignored"]
fn generate_alu_power_sta_svg() {
    let out = Command::new(env!("CARGO_BIN_EXE_sililand"))
        .args([
            "export",
            "fixtures/synopsys/alu_syn.vg",
            "--lib",
            "fixtures/synopsys/mini_stdcell.lib",
            "--power",
            "fixtures/synopsys/alu_power.rpt",
            "--timing",
            "fixtures/synopsys/alu_cts_timing.rpt",
            "--sdc",
            "fixtures/synopsys/alu.sdc",
            "-o",
            "docs/assets/alu_power_sta.svg",
        ])
        .current_dir(root())
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    let len = fs::metadata(asset("alu_power_sta.svg")).unwrap().len();
    println!("docs/assets/alu_power_sta.svg: {len} bytes");
}

#[test]
#[ignore = "regenerate docs/assets: cargo test --release --test doc_assets -- --ignored"]
fn generate_alu_die_optical_png() {
    let phys = icc2();
    let mut camera = Camera::default();
    camera.fit_to(phys.bounds, 80.0, 48.0);
    let scene = phys.query_viewport(phys.bounds, camera.zoom, None, None);
    let area = Rect::new(0, 0, 80, 48);
    let die = scene.die_map.as_ref().expect("an optical die map");
    assert_eq!(die_blend(die.bounds, &camera, area), 1.0);
    let rgba = rasterize_scene(&scene, &camera, None, area, (10, 10))
        .into_rgba8()
        .into_raw();
    let size = tiny_skia::IntSize::from_wh(800, 480).unwrap();
    let png = tiny_skia::Pixmap::from_vec(rgba, size)
        .unwrap()
        .encode_png();
    save("alu_die_optical.png", &png.unwrap());
}

struct Tui {
    app: App,
    term: Terminal<TestBackend>,
}

impl Tui {
    /// `app` on a 120×34 terminal, drawn once.
    fn new(app: App) -> Self {
        let term = Terminal::new(TestBackend::new(120, 34)).unwrap();
        let mut tui = Self { app, term };
        tui.draw();
        tui
    }

    fn lesson(id: u8) -> Self {
        let loaded = load_lesson(id).unwrap();
        let caps = TerminalCaps::default();
        Self::new(App::from_lab_lesson(loaded, caps, SurfaceArg::Auto).unwrap())
    }

    fn draw(&mut self) {
        self.term.draw(|f| self.app.render(f)).unwrap();
    }

    fn key(&mut self, code: KeyCode) {
        self.app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn keys(&mut self, text: &str) {
        text.chars().for_each(|c| self.key(KeyCode::Char(c)));
    }

    /// The screen as SVG, after one more frame.
    fn save(&mut self, name: &str) {
        self.draw();
        save(name, buffer_to_svg(self.term.backend().buffer()).as_bytes());
    }
}

#[test]
#[ignore = "regenerate docs/assets: cargo test --release --test doc_assets -- --ignored"]
fn generate_tui_sandbox_svg() {
    // Lab 7: drive instr with ADDI, then one clock cycle.
    let mut tui = Tui::lesson(7);
    tui.keys("j");
    tui.key(KeyCode::Enter);
    tui.keys("0x20042001");
    tui.key(KeyCode::Enter);
    tui.keys(".");
    assert!(tui.app.vcd().is_some_and(|v| v.data.timestamps().len() > 1));
    tui.save("tui_sandbox.svg");
}

#[test]
#[ignore = "regenerate docs/assets: cargo test --release --test doc_assets -- --ignored"]
fn generate_tui_palette_svg() {
    let mut tui = Tui::lesson(6);
    tui.keys(":");
    assert!(matches!(tui.app.modal, Some(Modal::CommandPalette { .. })));
    tui.save("tui_palette.svg");
}

#[test]
#[ignore = "regenerate docs/assets: cargo test --release --test doc_assets -- --ignored"]
fn generate_tui_analysis_svg() {
    let caps = TerminalCaps::default();
    let surface = Box::<HalfBlockSurface>::default();
    let mut app = App::layout_with_surface(icc2(), None, caps, surface);
    let report = fs::read_to_string(fixture("synopsys/alu_cts_timing.rpt")).unwrap();
    app.apply_analysis(ViewerAnalysis {
        saif: None,
        power: Some(load_report_power(&fixture("synopsys/alu_power.rpt")).unwrap()),
        cts: Some(
            parse_timing_with_cts(&report, "alu_cts_timing.rpt")
                .unwrap()
                .1,
        ),
    });
    let mut tui = Tui::new(app);
    tui.keys("CAY");
    assert!(tui.app.show_congestion());
    assert_eq!(tui.app.activity_mode(), ActivityMode::Power);
    assert!(tui.app.show_cts_skew());
    tui.save("tui_analysis.svg");
}

/// Pixels of one terminal cell, and the size of its text.
const CELL_W: u32 = 9;
const CELL_H: u32 = 18;
const FONT_PX: u32 = 15;
const DEFAULT_FG: [u8; 3] = [0xc9, 0xd1, 0xd9];
const DEFAULT_BG: [u8; 3] = [0x11, 0x15, 0x1c];
/// The 16 named colors, which `Indexed(0..=15)` share.
const BASE16: [[u8; 3]; 16] = [
    [0x1e, 0x22, 0x2a],
    [0xe0, 0x6c, 0x75],
    [0x98, 0xc3, 0x79],
    [0xe5, 0xc0, 0x7b],
    [0x61, 0xaf, 0xef],
    [0xc6, 0x78, 0xdd],
    [0x56, 0xb6, 0xc2],
    [0xab, 0xb2, 0xbf],
    [0x5c, 0x63, 0x70],
    [0xff, 0x7b, 0x86],
    [0xb5, 0xe8, 0x90],
    [0xff, 0xd8, 0x8a],
    [0x82, 0xc4, 0xff],
    [0xe0, 0x9b, 0xf5],
    [0x7f, 0xd8, 0xe3],
    [0xf0, 0xf3, 0xf6],
];

fn rgb(color: Color, reset: [u8; 3]) -> [u8; 3] {
    let named = |i: usize| BASE16[i];
    match color {
        Color::Reset => reset,
        Color::Black => named(0),
        Color::Red => named(1),
        Color::Green => named(2),
        Color::Yellow => named(3),
        Color::Blue => named(4),
        Color::Magenta => named(5),
        Color::Cyan => named(6),
        Color::Gray => named(7),
        Color::DarkGray => named(8),
        Color::LightRed => named(9),
        Color::LightGreen => named(10),
        Color::LightYellow => named(11),
        Color::LightBlue => named(12),
        Color::LightMagenta => named(13),
        Color::LightCyan => named(14),
        Color::White => named(15),
        Color::Rgb(r, g, b) => [r, g, b],
        Color::Indexed(i @ 0..=15) => named(usize::from(i)),
        Color::Indexed(i @ 16..=231) => {
            let level = |v: u8| if v == 0 { 0 } else { 55 + 40 * v };
            let i = i - 16;
            [level(i / 36), level(i / 6 % 6), level(i % 6)]
        }
        Color::Indexed(i) => [8 + 10 * (i - 232); 3],
    }
}

fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// A cell's (foreground, background): Reset resolved first, then REVERSED.
fn colors(cell: &Cell) -> ([u8; 3], [u8; 3]) {
    let (fg, bg) = (rgb(cell.fg, DEFAULT_FG), rgb(cell.bg, DEFAULT_BG));
    if cell.modifier.contains(Modifier::REVERSED) {
        (bg, fg)
    } else {
        (fg, bg)
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// A terminal frame as SVG: one rect per run of a background colour, the
/// top half of each `▀` as a rect, and the text of each run of one style
/// with every character at its cell.
fn buffer_to_svg(buf: &Buffer) -> String {
    let (w, h) = (buf.area.width, buf.area.height);
    let (px_w, px_h) = (u32::from(w) * CELL_W, u32::from(h) * CELL_H);
    let mut svg = format!(
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" "#,
            r#"viewBox="0 0 {w} {h}" font-family="Cascadia Mono, Consolas, "#,
            r#"'DejaVu Sans Mono', Menlo, monospace" font-size="{font}">"#,
            "\n",
            r#"<rect width="{w}" height="{h}" fill="{bg}"/>"#,
            "\n"
        ),
        w = px_w,
        h = px_h,
        font = FONT_PX,
        bg = hex(DEFAULT_BG),
    );
    let mut text = String::new();
    for y in 0..h {
        let cells: Vec<&Cell> = (0..w).map(|x| &buf[(x, y)]).collect();
        let top = u32::from(y) * CELL_H;
        let mut x = 0;
        while x < cells.len() {
            let bg = colors(cells[x]).1;
            let start = x;
            while x < cells.len() && colors(cells[x]).1 == bg {
                x += 1;
            }
            if bg != DEFAULT_BG {
                svg += &format!(
                    "<rect x=\"{}\" y=\"{top}\" width=\"{}\" height=\"{CELL_H}\" fill=\"{}\"/>\n",
                    start as u32 * CELL_W,
                    (x - start) as u32 * CELL_W,
                    hex(bg)
                );
            }
        }
        for (x, cell) in cells.iter().enumerate() {
            if cell.symbol() == "▀" {
                svg += &format!(
                    "<rect x=\"{}\" y=\"{top}\" width=\"{CELL_W}\" height=\"{}\" fill=\"{}\"/>\n",
                    x as u32 * CELL_W,
                    CELL_H / 2,
                    hex(colors(cell).0)
                );
            }
        }
        text += &row_text(&cells, top + CELL_H * 3 / 4);
    }
    svg += "<g xml:space=\"preserve\">\n";
    svg += &text;
    svg += "</g>\n</svg>\n";
    svg
}

/// One `<text>`: its colour and modifiers, the x of each character, and
/// the characters.
type TextRun = (([u8; 3], Modifier), Vec<u32>, String);

/// The `<text>` elements of one row, `baseline` pixels down: a run
/// of one style keeps the blanks between its characters.
fn row_text(cells: &[&Cell], baseline: u32) -> String {
    let style = |c: &Cell| {
        let m = c.modifier;
        let bits = Modifier::BOLD | Modifier::DIM | Modifier::ITALIC | Modifier::UNDERLINED;
        (colors(c).0, m & bits)
    };
    let mut out = String::new();
    let mut run: Option<TextRun> = None;
    let mut blanks = Vec::new();
    let mut flush = |run: &mut Option<TextRun>| {
        let Some(((fg, m), xs, chars)) = run.take() else {
            return;
        };
        let xs: Vec<String> = xs.iter().map(u32::to_string).collect();
        let mut attrs = format!("fill=\"{}\"", hex(fg));
        for (bit, attr) in [
            (Modifier::BOLD, " font-weight=\"bold\""),
            (Modifier::DIM, " fill-opacity=\"0.6\""),
            (Modifier::ITALIC, " font-style=\"italic\""),
            (Modifier::UNDERLINED, " text-decoration=\"underline\""),
        ] {
            if m.contains(bit) {
                attrs += attr;
            }
        }
        out += &format!(
            "<text x=\"{}\" y=\"{baseline}\" {attrs}>{}</text>\n",
            xs.join(" "),
            escape(&chars)
        );
    };
    for (x, cell) in cells.iter().enumerate() {
        let sym = cell.symbol();
        let px = x as u32 * CELL_W;
        if sym == "▀" {
            flush(&mut run);
            blanks.clear();
            continue;
        }
        if sym.trim().is_empty() {
            blanks.push(px);
            continue;
        }
        let key = style(cell);
        match &mut run {
            Some((k, xs, chars)) if *k == key => {
                for &b in &blanks {
                    xs.push(b);
                    chars.push(' ');
                }
            }
            _ => {
                flush(&mut run);
                run = Some((key, Vec::new(), String::new()));
            }
        }
        blanks.clear();
        let (_, xs, chars) = run.as_mut().unwrap();
        for c in sym.chars() {
            xs.push(px);
            chars.push(c);
        }
    }
    flush(&mut run);
    out
}
