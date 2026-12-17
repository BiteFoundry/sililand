//! Phase K1B on screen: the pin-hint badges in the top bar, the footer and
//! the Inspector, and the cone scope commands of the palette, also in the
//! 80×24 Lab.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use sililand::ir::{CellPinHints, Design, DesignRef, PinHint, PinHintLibrary};
use sililand::lab::load_lesson;
use sililand::phys::parse_lef_str;
use sililand::render::{SurfaceArg, TerminalCaps};
use sililand::schematic::{ConeDir, ConeOptions};
use sililand::tui::{App, LoadConfig, ViewMode, ViewerOptions};

const LEF: &str = "VERSION 5.8 ;
MACRO BB1
  SIZE 1 BY 1 ;
  PIN A DIRECTION INPUT ; END A
  PIN Y DIRECTION OUTPUT ; END Y
  PIN VDD DIRECTION INOUT ; USE POWER ; END VDD
END BB1
END LIBRARY
";

/// A LEF-only cell feeding a register only its name tells of.
const JSON: &str = r#"{"modules": {"top": {
  "attributes": {"top": "00000000000000000000000000000001"},
  "ports": {"a": {"direction": "input", "bits": [2]}, "ck": {"direction": "input", "bits": [3]},
            "y": {"direction": "output", "bits": [4]}},
  "cells": {
    "u1": {"type": "BB1", "connections": {"A": [2], "Y": [5], "VDD": [6]}},
    "r1": {"type": "DFFX_X1", "connections": {"CK": [3], "D": [5], "Q": [4]}}
  },
  "netnames": {}
}}}"#;

/// The netlist above with its LEF and `--infer-pins`, read from file `name`.
fn hinted(name: &str) -> Design {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let path = dir.join(format!("k1b_tui_{}_{name}.json", std::process::id()));
    fs::write(&path, JSON).unwrap();
    let lef = parse_lef_str(LEF).unwrap();
    let config = LoadConfig {
        paths: vec![path.clone()],
        infer_pins: true,
        ..LoadConfig::default()
    };
    let design = config.load_with_lef(Some(&lef)).unwrap();
    fs::remove_file(path).unwrap();
    design
}

fn alu_rtl() -> Design {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/verilog/02_alu_hier.v");
    let config = LoadConfig {
        paths: vec![path],
        ..LoadConfig::default()
    };
    config.load().unwrap()
}

struct H {
    app: App,
    term: Terminal<TestBackend>,
}

impl H {
    fn new(app: App, w: u16, h: u16) -> Self {
        let term = Terminal::new(TestBackend::new(w, h)).unwrap();
        let mut h = Self { app, term };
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

    fn key(&mut self, code: KeyCode) {
        self.app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        self.draw();
    }

    fn typed(&mut self, text: &str) {
        text.chars().for_each(|c| self.key(KeyCode::Char(c)));
    }

    /// The palette's first row for `query`.
    fn top(&mut self, query: &str) -> String {
        self.typed(&format!(":{query}"));
        let rows = self.draw();
        let at = (rows.iter())
            .position(|r| r.contains(" Command Palette "))
            .unwrap();
        self.key(KeyCode::Esc);
        rows[at + 2].clone()
    }

    /// Runs the palette command titled `title`.
    fn run(&mut self, title: &str) {
        self.typed(&format!(":{title}"));
        self.key(KeyCode::Enter);
    }

    /// Selects `target` in the module shown.
    fn select(&mut self, target: DesignRef) {
        let path = self.app.path.clone();
        self.app.goto(path, Some(target));
        self.draw();
    }

    fn instance(&self, name: &str) -> DesignRef {
        let m = self.app.module();
        let inst = m.instances.iter().find(|i| i.name == name).unwrap();
        DesignRef::Instance(m.id, inst.id)
    }

    fn port(&self, name: &str) -> DesignRef {
        let m = self.app.module();
        DesignRef::Port(m.id, m.find_port(name).unwrap())
    }

    /// The Inspector's words, its wrapped lines joined.
    fn inspector(&mut self) -> String {
        let rows: Vec<Vec<char>> = self.draw().iter().map(|r| r.chars().collect()).collect();
        let (y, x) = (rows.iter().enumerate())
            .find_map(|(y, r)| {
                let at = r
                    .windows(11)
                    .position(|w| w.iter().collect::<String>() == "┌ Inspector");
                at.map(|x| (y, x))
            })
            .expect("an Inspector");
        let inner = rows[y + 1..].iter().take_while(|r| r[x] != '└');
        let lines = inner.map(|r| {
            let line: String = r[x + 1..].iter().take_while(|&&c| c != '│').collect();
            line.trim_end().to_string()
        });
        let text = lines.collect::<Vec<_>>().join(" ");
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// Rows of the box whose top border holds `title`, borders included.
    fn box_rows(&mut self, title: &str) -> usize {
        let rows: Vec<Vec<char>> = self.draw().iter().map(|r| r.chars().collect()).collect();
        for (y, row) in rows.iter().enumerate() {
            for x in 0..row.len() {
                let rest: String = row[x + 1..].iter().collect();
                if row[x] == '┌' && rest.starts_with(title) {
                    let end = (y..rows.len()).find(|&b| rows[b].get(x) == Some(&'└'));
                    return end.map_or(0, |b| b - y + 1);
                }
            }
        }
        panic!("no box {title}");
    }
}

#[test]
fn the_palette_steps_cone_depth_all_one_zero_all_and_scope_shows_where_asked() {
    let mut h = H::new(App::new(alu_rtl()), 160, 50);
    assert!(h.top("cone").contains("Fanin Logic Cone"));
    for title in [
        "Exclude Scan from Cone",
        "Exclude Clock from Cone",
        "Exclude Reset from Cone",
        "Stop Cone at Flops",
        "Decrease Cone Max Depth",
        "Increase Cone Max Depth",
    ] {
        assert!(h.top(title).contains(title), "{title}");
    }
    assert!(h.top("Increase Cone Max Depth").contains("[All]"));
    let result = h.port("result_out");
    h.select(result);
    h.key(KeyCode::Char('B'));
    assert_eq!(h.app.cone_dir(false), ConeDir::Fanin);
    assert!(
        !h.inspector().contains("Scope"),
        "default options without hints"
    );

    let steps = [
        (
            "Increase Cone Max Depth",
            Some(1),
            "[Cone: In] d≤1",
            "[d≤1]",
        ),
        (
            "Decrease Cone Max Depth",
            Some(0),
            "[Cone: In] d≤0",
            "[d≤0]",
        ),
        (
            "Decrease Cone Max Depth",
            None,
            "[Cone: In] ─ Zoom:",
            "[All]",
        ),
    ];
    for (title, depth, top_bar, badge) in steps {
        h.run(title);
        assert_eq!(h.app.cone_options.max_depth, depth, "{title}");
        if depth == Some(0) {
            assert_eq!(h.app.status, "Cone scope: d≤0 (assign only)");
            let text = h.inspector();
            assert!(text.contains("Scope d≤0 (assign only)"), "{text}");
            assert!(text.contains("[Depth]"), "{text}");
        }
        let rows = h.draw();
        assert!(rows[0].contains(top_bar), "{}", rows[0]);
        assert!(h.top(title).contains(badge), "{title}: {badge}");
        assert_eq!(h.app.cone.as_ref().unwrap().options.max_depth, depth);
    }
    assert_eq!(h.app.cone_options, ConeOptions::default());
    h.run("Exclude Clock from Cone");
    assert!(h.draw()[0].contains("[Cone: In] -clock"));
    let text = h.inspector();
    assert!(text.contains("Scope -clock"), "{text}");
}

#[test]
fn pin_badges_and_pg_follow_the_design_on_screen_only() {
    let gate = hinted("compare");
    let top = gate.primary_top().unwrap();
    let mut app = App::new(alu_rtl());
    app.apply_options(ViewerOptions {
        compare: Some((gate, top)),
        ..ViewerOptions::default()
    });
    let mut h = H::new(app, 200, 50);
    let shows = |rows: &[String]| {
        let footer = rows[rows.len() - 2..].join("\n");
        (rows[0].contains("[Pins: LEF+est]"), footer.contains("P:PG"))
    };
    assert_eq!(h.app.view_mode(), ViewMode::Split);
    assert_eq!(shows(&h.draw()), (true, true), "Split shows the Gate");
    h.key(KeyCode::Char('v'));
    assert_eq!(shows(&h.draw()), (true, true), "the Gate alone");
    h.key(KeyCode::Char('v'));
    let rows = h.draw();
    assert_eq!(shows(&rows), (false, false), "the RTL alone: {}", rows[0]);
}

#[test]
fn the_inspector_marks_lef_and_estimated_pins_and_the_scope_they_shape() {
    let mut h = H::new(App::new(hinted("alone")), 200, 60);
    assert!(h.draw()[0].contains("[Pins: LEF+est]"));
    let text = h.inspector();
    assert!(text.contains("Pins 1 LEF, 1 est"), "{text}");

    h.select(h.instance("u1"));
    let text = h.inspector();
    for want in [
        "BB1 (BlackBox, pins: LEF)",
        "▷ A ─ a [LEF]",
        "VDD ─ n6 [LEF] [PG LEF]",
    ] {
        assert!(text.contains(want), "{want}\n{text}");
    }
    h.select(h.instance("r1"));
    let text = h.inspector();
    for want in [
        "DFFX_X1 (BlackBox, pins: est)",
        "Seq FlipFlop (est)",
        "[CLK est]",
    ] {
        assert!(text.contains(want), "{want}\n{text}");
    }

    // A cone the guesses stop: its scope says so with the options untouched.
    h.select(h.port("y"));
    h.key(KeyCode::Char('B'));
    assert_eq!(h.app.cone_options, ConeOptions::default());
    assert!(h.app.cone.as_ref().unwrap().used_inferred_hints);
    let text = h.inspector();
    assert!(text.contains("Scope default (pins est)"), "{text}");
    assert!(!h.draw()[0].contains("default"));
}

#[test]
fn a_long_name_shortens_from_its_front_before_the_cone_scope_drops() {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("k1b_tui_long.json");
    let long = JSON.replace(
        r#"{"modules": {"top": {"#,
        r#"{"modules": {"a_rather_long_top_module_name": {"#,
    );
    fs::write(&path, long).unwrap();
    let config = LoadConfig {
        paths: vec![path.clone()],
        ..LoadConfig::default()
    };
    let mut h = H::new(App::new(config.load().unwrap()), 66, 30);
    fs::remove_file(path).unwrap();
    h.select(h.port("y"));
    h.key(KeyCode::Char('B'));
    for (title, want) in [
        (
            "Exclude Scan from Cone",
            " …r_long_top_module_name ─ [Cone: In] -scan",
        ),
        (
            "Exclude Reset from Cone",
            " …top_module_name ─ [Cone: In] -scan -reset",
        ),
        (
            "Exclude Clock from Cone",
            " …top_module_name ─ [Cone: In] ─ Zoom",
        ),
    ] {
        h.run(title);
        let top = h.draw().swap_remove(0);
        assert!(top.contains(want), "{title}: {top}");
    }
}

/// Says the first port of each library cell in `design` is a LEF clock.
fn hint_clocks(design: &mut Design) {
    let cells = (design.modules.iter()).filter(|m| m.kind.is_leaf() && !m.is_builtin_gate());
    let lef = cells
        .filter_map(|m| {
            Some((
                m.name.as_str().into(),
                m.ports.first()?.name.as_str().into(),
            ))
        })
        .map(|(cell, pin)| {
            let hint = PinHint {
                dir: None,
                is_pg: false,
                is_clock: true,
                is_reset: false,
                is_scan: false,
            };
            let pins = BTreeMap::from([(pin, hint)]);
            (
                cell,
                CellPinHints {
                    pins,
                    ..CellPinHints::default()
                },
            )
        })
        .collect();
    let hints = PinHintLibrary {
        lef,
        ..PinHintLibrary::default()
    };
    design.pin_hints = Some(Arc::new(hints));
}

#[test]
fn lab_3_and_10_keep_one_top_line_and_the_hud_at_80x24_with_pins_and_cone_scope() {
    // Lab 3's badges fill the line; Lab 10 leaves its scope to the Inspector.
    let tops = [
        (3, "[Lab 3/10 DEMO] [STA: 1/3 slack -0.420 ns VIOLATED]"),
        (
            10,
            "[Lab 10/10 DEMO] alu_top ─ [Pins: LEF] ─ [Cone: In] ─ Zoom:",
        ),
    ];
    for (id, badge) in tops {
        let lesson = load_lesson(id).unwrap();
        let app = App::from_lab_lesson(lesson, TerminalCaps::default(), SurfaceArg::Auto).unwrap();
        let mut h = H::new(app, 80, 24);
        for _ in 0..3 {
            if h.app.view_mode() != ViewMode::Split {
                h.key(KeyCode::Char('v'));
            }
        }
        assert_eq!(h.app.view_mode(), ViewMode::Split, "Lab {id}");
        let hud = h.box_rows(" P&R HUD");
        hint_clocks(h.app.design.as_mut().unwrap());
        assert_ne!(h.app.design.as_ref().unwrap().pin_hint_counts(), (0, 0));
        let first = h.app.module().instances[0].name.clone();
        h.select(h.instance(&first));
        h.key(KeyCode::Char('B'));
        h.run("Exclude Scan from Cone");
        h.run("Increase Cone Max Depth");
        assert_ne!(h.app.cone_options, ConeOptions::default());
        let rows = h.draw();
        assert!(rows[0].contains(badge), "{}", rows[0]);
        assert!(!rows[1].contains(badge), "{}", rows[1]);
        assert_eq!(h.box_rows(" P&R HUD"), hud, "Lab {id}");
        assert!(hud >= 9, "Lab {id}: {hud} rows");
    }
}
