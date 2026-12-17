//! Stage P0-A of the STA algorithm playground: `sililand play [merge]` and
//! `--list`, driven headlessly on a `TestBackend` and from the command line.

use std::process::{Command, Output};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use sililand::tui::PlaygroundApp;
use sililand_playground::{AnalysisMode, Override, OverrideKey, find_scenario};

fn app() -> PlaygroundApp {
    PlaygroundApp::new(find_scenario("merge").unwrap())
}

fn screen(app: &PlaygroundApp, w: u16, h: u16) -> String {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| app.render(f)).unwrap();
    let buf = term.backend().buffer();
    (0..h)
        .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

fn press(app: &mut PlaygroundApp, code: KeyCode) {
    app.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
}

fn keys(app: &mut PlaygroundApp, text: &str) {
    for c in text.chars() {
        press(app, KeyCode::Char(c));
    }
}

fn to_end(app: &mut PlaygroundApp) {
    while app.cursor < app.run.events.len() {
        press(app, KeyCode::Char('n'));
    }
}

/// Opens the editor, moves `down` fields, replaces the text with `value`.
fn type_value(app: &mut PlaygroundApp, down: usize, value: &str) {
    keys(app, "e");
    for _ in 0..down {
        press(app, KeyCode::Down);
    }
    while !app.edit.as_ref().unwrap().text.is_empty() {
        press(app, KeyCode::Backspace);
    }
    keys(app, value);
}

#[test]
fn split_and_tabbed_layouts() {
    let mut a = app();
    to_end(&mut a);
    let wide = screen(&a, 120, 40);
    for want in [
        "merge [MODEL]",
        "ps / fF / Ω",
        "step 9/9",
        " Graph ",
        " Inspector ",
        "[Candidates]",
        "Q: ",
    ] {
        assert!(wide.contains(want), "120x40 misses {want}:\n{wide}");
    }
    let at90 = screen(&a, 90, 30);
    assert!(
        at90.contains(" Graph ") && at90.contains(" Inspector "),
        "{at90}"
    );
    assert!(!at90.contains("(Tab)"));
    let at89 = screen(&a, 89, 30);
    assert!(at89.contains("[Graph] Inspector (Tab)"), "{at89}");
    assert!(!at89.contains("fwd / inv_evals"));
    press(&mut a, KeyCode::Tab);
    let inspector = screen(&a, 89, 30);
    assert!(
        inspector.contains("Graph [Inspector] (Tab)") && inspector.contains("fwd / inv_evals"),
        "{inspector}"
    );
    for (w, h) in [(80, 24), (60, 20)] {
        let s = screen(&a, w, h);
        assert!(
            s.contains("[MODEL]") && s.contains("[Candidates]"),
            "{w}x{h}:\n{s}"
        );
    }
}

#[test]
fn press_and_release_step_once() {
    let mut a = app();
    let n = KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE);
    let release = KeyEvent::new_with_kind(
        KeyCode::Char('n'),
        KeyModifiers::NONE,
        KeyEventKind::Release,
    );
    assert!(a.handle_event(&Event::Key(n)));
    assert!(!a.handle_event(&Event::Key(release)));
    assert_eq!(a.cursor, 1);
    assert!(a.handle_event(&Event::Resize(100, 30)));
    press(&mut a, KeyCode::Right);
    press(&mut a, KeyCode::Left);
    press(&mut a, KeyCode::Char('p'));
    assert_eq!(a.cursor, 0);
    press(&mut a, KeyCode::Char('p'));
    assert_eq!(a.cursor, 0, "stepping back stops at 0");
}

#[test]
fn markers_and_synthetic_row() {
    let mut a = app();
    let start = screen(&a, 120, 40);
    assert!(
        !start.contains("SYNTHETIC (") && start.contains("reaches merge at step 1"),
        "{start}"
    );
    to_end(&mut a);
    let s = screen(&a, 120, 40);
    for want in [
        "[*]",
        "[x]",
        "SYNTHETIC (100, 80)",
        "arr←A slew←B",
        "-5 VIOLATED",
        "↑",
        "↓",
        "1/2 sources",
    ] {
        assert!(s.contains(want), "misses {want}:\n{s}");
    }
    // B.arrival = 100: the arrival tie shows, and (100, 80) is B's own row.
    type_value(&mut a, 1, "100");
    press(&mut a, KeyCode::Enter);
    to_end(&mut a);
    let tie = screen(&a, 120, 40);
    assert!(tie.contains("[=]") && !tie.contains("SYNTHETIC ("), "{tie}");
    assert!(tie.contains("-5 VIOLATED"));
}

#[test]
fn why_jumps_to_arrival_and_slew_sources() {
    let mut a = app();
    to_end(&mut a);
    keys(&mut a, "1");
    assert_eq!((a.cursor, a.selection), (1, 0), "1 jumps to A's input");
    assert!(screen(&a, 120, 40).contains("Step 1/9: A ↑ reaches merge"));
    to_end(&mut a);
    keys(&mut a, "2");
    assert_eq!((a.cursor, a.selection), (2, 1), "2 jumps to B's input");
    // w walks first operands back to A's input, then stops.
    to_end(&mut a);
    let mut seen = vec![a.cursor];
    for _ in 0..10 {
        keys(&mut a, "w");
        seen.push(a.cursor);
    }
    assert_eq!(*seen.last().unwrap(), 1, "{seen:?}");
    assert!(seen.windows(2).all(|w| w[1] <= w[0]), "{seen:?}");
}

#[test]
fn why_not_reasons_per_field() {
    let mut a = app();
    to_end(&mut a);
    press(&mut a, KeyCode::Up);
    press(&mut a, KeyCode::Up);
    assert_eq!(a.selection, 1);
    keys(&mut a, "y");
    let s = screen(&a, 120, 40);
    assert!(s.contains("Why not B?"), "{s}");
    assert!(
        s.contains("merge arrival: [x] not worst: 90 < max 100 (A)"),
        "{s}"
    );
    assert!(
        s.contains("merge slew: [*] selected: 80 is the worst"),
        "{s}"
    );
    keys(&mut a, "mm");
    assert_eq!(a.run.mode, AnalysisMode::PbaWorstArrivalOnly);
    to_end(&mut a);
    let s = screen(&a, 120, 40);
    assert!(s.contains("excluded by input-arrival subset"), "{s}");
    assert!(
        s.contains("1/1") && s.contains("full-example worst 150"),
        "{s}"
    );
}

#[test]
fn inline_edit_apply_invalid_cancel_restore_reset() {
    let mut a = app();
    to_end(&mut a);
    // Apply R(out) = 150: a new run at step 0, the override listed.
    type_value(&mut a, 0, "150");
    keys(&mut a, "n");
    assert_eq!(a.cursor, 9, "keys typed while editing are swallowed");
    press(&mut a, KeyCode::Enter);
    assert_eq!(a.edit, None);
    assert_eq!(a.cursor, 0);
    assert_eq!(
        a.run.overrides.get(&OverrideKey::RequiredPs),
        Some(&Override::Value(150.0))
    );
    assert!(screen(&a, 120, 40).contains("overrides (1): R(out)=150"));
    to_end(&mut a);
    assert!(screen(&a, 120, 40).contains("-10 VIOLATED"));
    // Invalid text keeps the run and the editor, with the reason inline.
    let before = a.run.clone();
    type_value(&mut a, 2, "1.2.3");
    press(&mut a, KeyCode::Enter);
    assert!(a.edit.as_ref().unwrap().error.is_some());
    assert!(screen(&a, 120, 40).contains("is not a finite number"));
    assert_eq!(a.run, before);
    // Esc cancels.
    press(&mut a, KeyCode::Esc);
    assert_eq!((a.edit.is_none(), &a.run), (true, &before));
    // Delete restores the default of the field being edited.
    keys(&mut a, "e");
    press(&mut a, KeyCode::Delete);
    assert!(a.run.overrides.is_empty());
    assert!(screen(&a, 120, 40).contains("overrides: none"));
    // R clears every override and rewinds; m keeps them.
    type_value(&mut a, 2, "20");
    press(&mut a, KeyCode::Enter);
    keys(&mut a, "m");
    assert_eq!(
        (a.run.mode, a.run.overrides.len(), a.cursor),
        (AnalysisMode::PbaAll, 1, 0)
    );
    to_end(&mut a);
    keys(&mut a, "R");
    assert_eq!(
        (a.run.overrides.len(), a.cursor, a.run.mode),
        (0, 0, AnalysisMode::PbaAll)
    );
}

#[test]
fn previous_then_step_redraws_exactly() {
    for mode_presses in ["", "m", "mm"] {
        let mut a = app();
        keys(&mut a, mode_presses);
        keys(&mut a, "]]");
        for k in 1..=a.run.events.len() {
            a.cursor = k;
            let here = screen(&a, 120, 40);
            keys(&mut a, "p");
            assert_ne!(screen(&a, 120, 40), here);
            keys(&mut a, "n");
            assert_eq!(screen(&a, 120, 40), here, "{mode_presses} step {k}");
        }
        keys(&mut a, "r");
        assert_eq!(a.cursor, 0);
    }
}

#[test]
fn narrow_screen_reaches_candidates_compare_and_trace() {
    let mut a = app();
    to_end(&mut a);
    let s = screen(&a, 60, 20);
    for want in ["A ↑", "B ↑", "SYNTHETIC (100, 80)"] {
        assert!(s.contains(want), "60x20 misses {want}:\n{s}");
    }
    keys(&mut a, "c");
    let s = screen(&a, 60, 20);
    assert!(s.contains("[Compare]") && s.contains("PBA all"), "{s}");
    keys(&mut a, "]");
    let s = screen(&a, 60, 20);
    assert!(s.contains("[Trace]") && s.contains("▶#9"), "{s}");
    keys(&mut a, "[[");
    assert!(screen(&a, 60, 20).contains("[Candidates]"));
}

#[test]
fn compare_tab_lists_all_three_modes() {
    let mut a = app();
    keys(&mut a, "c");
    let s = screen(&a, 120, 40);
    for want in [
        "[*]GBA",
        "PBA all",
        "PBA worst-arr",
        "160",
        "150",
        "130",
        "-5 VIOLATED",
        "+5 MET",
        "+25 MET",
        "1/1",
        "2/2",
    ] {
        assert!(s.contains(want), "Compare misses {want}:\n{s}");
    }
}

#[test]
fn quit_keys() {
    let mut a = app();
    keys(&mut a, "q");
    assert!(a.should_quit);
    let mut a = app();
    keys(&mut a, "e");
    a.handle_event(&Event::Key(KeyEvent::new(
        KeyCode::Char('c'),
        KeyModifiers::CONTROL,
    )));
    assert!(a.should_quit, "Ctrl+C quits even while editing");
}

fn sililand(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sililand"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn cli_contract() {
    let help = String::from_utf8_lossy(&sililand(&["--help"]).stdout).into_owned();
    assert!(help.contains("play") && help.contains("lab"), "{help}");
    let out = sililand(&["play", "--help"]);
    assert!(out.status.success());
    let out = sililand(&["play", "--list"]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("merge"));
    let out = sililand(&["play", "nope"]);
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("merge") && err.contains("play --list"),
        "{err}"
    );
    assert_eq!(
        sililand(&["play", "merge", "--list"]).status.code(),
        Some(2)
    );
    // Piped: refused before raw mode, with no terminal escapes written.
    for args in [&["play"][..], &["play", "merge"]] {
        let out = sililand(args);
        assert!(!out.status.success());
        assert!(
            out.stdout.is_empty(),
            "{:?}",
            String::from_utf8_lossy(&out.stdout)
        );
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("play --list") && !err.contains('\x1b'),
            "{err}"
        );
    }
}
