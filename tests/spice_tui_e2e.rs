//! Phase L5: the README's SPICE example run as it is written, and the same
//! deck through the viewer: `i` isolates it, the palette adds its cut
//! context, the Inspector gives each row's file and line, and `e` saves it.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use sililand::phys::spef::load_spef;
use sililand::spice::load_spice;
use sililand::tui::{App, Focus, LoadConfig, SchematicFocus, ViewerOptions};

const LIB: &str = "fixtures/synopsys/mini_stdcell.lib";

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// A new, empty directory for one test.
fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sililand_l5_{}_{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// The arguments after `sililand` of the README's first `sililand {sub}`
/// command that passes `flag`, its `\\` continuation lines joined.
fn readme_command(sub: &str, flag: &str) -> Vec<String> {
    let readme = fs::read_to_string(root().join("README.md")).unwrap();
    let joined = readme.replace("\r\n", "\n").replace(" \\\n", " ");
    let head = format!("sililand {sub} ");
    let line = (joined.lines())
        .find(|l| l.starts_with(&head) && l.split_whitespace().any(|w| w == flag))
        .unwrap_or_else(|| panic!("the README runs no `{head}` with {flag}"));
    line.split_whitespace().skip(1).map(str::to_owned).collect()
}

/// Runs `sililand args` from the crate root, which must succeed: its stdout.
fn sililand(args: &[String]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_sililand"))
        .args(args)
        .current_dir(root())
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{args:?}: {err}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn the_readme_spice_query_reports_the_cut_the_caps_and_the_path_it_documents() {
    let args = readme_command("query", "--spice-cut");
    // `--lib` gives the cells the pin directions and capacitance the cut needs.
    assert!(args.windows(2).any(|w| w == ["--lib", LIB]), "{args:?}");
    let text = sililand(&args);
    for line in [
        "instances    5\n",
        "cut nets     11\n",
        "  op_a[0] (missing pin cap 4.8 fF)\n    load   u_alu/U0/A\n    load   u_alu/U2/A\n    load   u_alu/U3/A1\n",
        "cap deltas   6\n",
        "  op_a[0] spef 26 fF, deck 18 fF, delta 8 fF: under_extracted\n",
        "timing path  2: instr[28] -> result_out[0], slack 1.15 ns\n",
        "  cells      3 of 4 in the deck\n",
        "  missing    u_dec/U0\n",
    ] {
        assert!(text.contains(line), "{line:?} in\n{text}");
    }
    // Every output line the README quotes from it is printed.
    let readme = fs::read_to_string(root().join("README.md")).unwrap();
    for quoted in [
        "op_a[0] (missing pin cap 4.8 fF)",
        "op_a[0] spef 26 fF, deck 18 fF, delta 8 fF: under_extracted",
        "cells 3 of 4 in the deck",
        "missing u_dec/U0",
    ] {
        assert!(readme.contains(&format!("`{quoted}`")), "{quoted}");
        let printed = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(printed.contains(quoted), "{quoted} in\n{text}");
    }
}

#[test]
fn the_readme_spice_export_draws_the_deck_with_its_cut_and_cap_badges() {
    let mut args = readme_command("export", "--spice");
    let dir = tmp("export");
    let svg = dir.join("alu_spice.svg");
    let at = args.iter().position(|a| a == "-o").unwrap();
    assert_eq!(args[at + 1], "alu_spice.svg");
    args[at + 1] = svg.to_str().unwrap().to_owned();
    let said = sililand(&args);
    assert!(
        said.starts_with("Exported alu_top: SPICE deck to "),
        "{said}"
    );
    let drawn = fs::read_to_string(&svg).unwrap();
    assert!(drawn.contains(">[CUT]<") && drawn.contains("ΔC"));
    for cell in [
        "u_rf/U5",
        "u_alu/u_add/0",
        "u_alu/U_MUX_0",
        "u_alu/U5",
        "U_OBUF_0",
    ] {
        assert!(drawn.contains(&format!("{cell} : ")), "{cell}");
    }
    fs::remove_dir_all(dir).unwrap();
}

fn key(app: &mut App, code: KeyCode) {
    app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
}

fn keys(app: &mut App, text: &str) {
    for c in text.chars() {
        key(app, KeyCode::Char(c));
    }
}

fn draw(app: &mut App, w: u16, h: u16) -> String {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| app.render(f)).unwrap();
    let buf = term.backend().buffer();
    let rows = (0..h).map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>());
    rows.collect::<Vec<_>>().join("\n")
}

#[test]
fn the_spice_deck_isolates_takes_its_context_shows_its_provenance_and_saves() {
    let file = |rel: &str| root().join("fixtures/synopsys").join(rel);
    let design = LoadConfig {
        paths: vec![file("alu_syn.vg")],
        lib: vec![root().join(LIB)],
        ..LoadConfig::default()
    }
    .load()
    .unwrap();
    let mut app = App::new(design);
    // What `--spice` and `--spef` hand the viewer.
    app.apply_options(ViewerOptions {
        spice: Some(load_spice(&file("alu_path.sp")).unwrap()),
        spef: Some(load_spef(&file("alu.spef")).unwrap()),
        ..ViewerOptions::default()
    });
    let dir = tmp("tui");
    app.export_dir = dir.clone();
    let whole = app.left.scene.items.len();

    // Without a timing path or a cone, `i` isolates the deck.
    keys(&mut app, "i");
    let deck = |show_context| SchematicFocus::SpiceDeck { show_context };
    assert_eq!(app.schematic_focus, deck(false));
    let alone = app.left.scene.items.len();
    assert!(alone < whole, "{alone} of {whole}");
    keys(&mut app, ":spice cut context");
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.schematic_focus, deck(true));
    assert!(
        app.left.scene.items.len() > alone,
        "the context adds the neighbours"
    );

    // The Inspector: the cut, the pin cap left out (op_a[0]'s 4.8 fF, to two
    // places), the SPEF rows and where each comes from.
    app.focus = Focus::Inspector;
    let mut pages = String::new();
    for _ in 0..60 {
        pages.push_str(&draw(&mut app, 120, 40));
        key(&mut app, KeyCode::PageDown);
    }
    for want in [
        "View      SPICE+Ctx",
        "op_a[0] [CUT]",
        "4.80 fF",
        "ΔC",
        "alu.spef:",
        "alu_path.sp:",
    ] {
        assert!(pages.contains(want), "{want}");
    }

    // `e` saves the focus under its own name, badges included.
    app.focus = Focus::Canvas;
    keys(&mut app, "e");
    let saved: Vec<_> = (fs::read_dir(&dir).unwrap())
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(saved, ["alu_top_spice.svg"], "{}", app.status);
    let svg = fs::read_to_string(dir.join("alu_top_spice.svg")).unwrap();
    assert!(svg.contains(">[CUT]<") && svg.contains("ΔC"));
    fs::remove_dir_all(dir).unwrap();
}
