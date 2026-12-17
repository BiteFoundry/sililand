//! Stage P0-B of the STA algorithm playground: `prop-dag` and `nldm` on the
//! Kahn engine, Pin A / A↔B Diff, Run to …, and Predict / Reveal, driven
//! headlessly on a `TestBackend` and from the command line.

use std::process::{Command, Output};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use sililand::tui::PlaygroundApp;
use sililand_playground::{DagEventKind, Override, OverrideKey, ValueState};

fn app(id: &str) -> PlaygroundApp {
    PlaygroundApp::for_scenario(id).unwrap()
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

fn len(app: &PlaygroundApp) -> usize {
    app.dag
        .as_ref()
        .map_or(app.run.events.len(), |d| d.events.len())
}

fn to_end(app: &mut PlaygroundApp) {
    while app.cursor < len(app) {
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

fn sililand(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sililand"))
        .args(args)
        .output()
        .unwrap()
}

const IDS: [&str; 3] = ["merge", "prop-dag", "nldm"];

fn dag_event(app: &PlaygroundApp) -> &DagEventKind {
    &app.dag.as_ref().unwrap().events[app.cursor - 1].kind
}

#[test]
fn cli_lists_and_opens_every_scenario() {
    let out = sililand(&["play", "--list"]);
    assert!(out.status.success());
    let list = String::from_utf8_lossy(&out.stdout);
    for id in IDS {
        assert!(list.contains(&format!("  {id} ")), "{list}");
    }
    assert!(sililand(&["play", "prop-dag", "--help"]).status.success());
    let out = sililand(&["play", "bad"]);
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("prop-dag") && err.contains("nldm"), "{err}");
    // Piped: refused before raw mode, with no terminal escapes written.
    let out = sililand(&["play", "nldm"]);
    assert!(!out.status.success() && out.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&out.stderr).contains('\x1b'));
}

#[test]
fn every_scenario_renders_at_every_width() {
    for id in IDS {
        let mut a = app(id);
        assert!(PlaygroundApp::for_scenario("bad").is_none());
        for _ in 0..3 {
            for (w, h) in [(120, 40), (89, 30), (80, 24), (60, 20)] {
                for tab in ["[Candidates]", "[Compare]", "[Trace]", "[Diff]"] {
                    let s = screen(&a, w, h);
                    assert!(
                        s.contains(&format!("{id} [MODEL]")) && s.contains(tab),
                        "{w}x{h}:\n{s}"
                    );
                    keys(&mut a, "]");
                }
                assert_eq!(screen(&a, w, h).contains("(Tab)"), w < 90);
            }
            // Every pin, both panes, narrow.
            for _ in 0..5 {
                press(&mut a, KeyCode::Down);
                press(&mut a, KeyCode::Tab);
                screen(&a, 60, 20);
            }
            keys(&mut a, "nnnnn");
        }
    }
}

#[test]
fn prop_dag_mode_toggles_setup_and_hold() {
    let mut a = app("prop-dag");
    to_end(&mut a);
    let s = screen(&a, 120, 40);
    for want in [
        "setup · step 17/17",
        "D   ↑ 1000 R 1100 +100 MET",
        "D path S→C→D",
        "slack = R − A",
    ] {
        assert!(s.contains(want), "misses {want}:\n{s}");
    }
    keys(&mut a, "m");
    assert_eq!(a.cursor, 0);
    to_end(&mut a);
    let s = screen(&a, 120, 40);
    for want in [
        "hold · step 17/17",
        "D   ↑ 800 R 850 -50 VIOLATED",
        "D path S→A→B→D",
        "operator (min)",
    ] {
        assert!(s.contains(want), "misses {want}:\n{s}");
    }
    keys(&mut a, "m");
    assert!(screen(&a, 120, 40).contains("setup · step 0/17"));
}

#[test]
fn nldm_shows_the_table_and_the_chain_winner_flip() {
    let mut a = app("nldm");
    to_end(&mut a);
    let s = screen(&a, 120, 40);
    for want in [
        "[23]   [30]",
        "[29]   [37]",
        "= 29.75 ps · out slew",
        "arc_evals 1",
    ] {
        assert!(s.contains(want), "misses {want}:\n{s}");
    }
    keys(&mut a, "m");
    to_end(&mut a);
    assert!(screen(&a, 120, 40).contains("UNSUPPORTED (no transition table)"));
    keys(&mut a, "m");
    to_end(&mut a);
    assert!(screen(&a, 120, 40).contains("OUT path IN→OUT"));
    type_value(&mut a, 1, "15");
    press(&mut a, KeyCode::Enter);
    to_end(&mut a);
    let s = screen(&a, 120, 40);
    assert!(
        s.contains("OUT path IN→N1→OUT") && s.contains("53.625"),
        "{s}"
    );
    type_value(&mut a, 1, "25");
    press(&mut a, KeyCode::Enter);
    to_end(&mut a);
    let s = screen(&a, 120, 40);
    assert!(s.contains("OUT OF RANGE slew 37.5 ∉ [10, 30]"), "{s}");
}

#[test]
fn required_off_is_unconstrained_and_delete_restores() {
    let mut a = app("prop-dag");
    let overrides = |a: &PlaygroundApp| a.dag.as_ref().unwrap().overrides.clone();
    type_value(&mut a, 1, "OfF");
    press(&mut a, KeyCode::Enter);
    assert_eq!(
        overrides(&a).get(&OverrideKey::ReqDPs),
        Some(&Override::Unconstrained)
    );
    to_end(&mut a);
    let s = screen(&a, 120, 40);
    assert!(
        s.contains("R(D)=off") && s.contains("D   ↑ 1000 R UNCONSTRAINED UNCONSTRAINED"),
        "{s}"
    );
    // A numeric 0 is a constraint, unlike off.
    type_value(&mut a, 1, "0");
    press(&mut a, KeyCode::Enter);
    assert_eq!(
        overrides(&a).get(&OverrideKey::ReqDPs),
        Some(&Override::Value(0.0))
    );
    to_end(&mut a);
    assert!(screen(&a, 120, 40).contains("-1000 VIOLATED"));
    keys(&mut a, "e");
    press(&mut a, KeyCode::Down);
    press(&mut a, KeyCode::Delete);
    assert!(overrides(&a).is_empty() && a.edit.is_none());
    assert!(screen(&a, 120, 40).contains("overrides: none"));
    // Only R(D) takes off: C→D swallows the letters.
    type_value(&mut a, 0, "off");
    assert_eq!(a.edit.as_ref().unwrap().text, "");
    press(&mut a, KeyCode::Esc);
    type_value(&mut a, 1, "of");
    press(&mut a, KeyCode::Enter);
    assert!(screen(&a, 120, 40).contains("is not a finite number of ps or off"));
}

#[test]
fn pin_a_diff_and_first_divergence() {
    let mut a = app("nldm");
    keys(&mut a, "mmd");
    assert!(screen(&a, 120, 40).contains("no Pin A yet"));
    keys(&mut a, "a");
    assert!(screen(&a, 120, 40).contains("[Pin A]"));
    keys(&mut a, "bd");
    let s = screen(&a, 120, 40);
    assert!(
        s.contains("[Diff]") && s.contains("A and B agree: 0 differences"),
        "{s}"
    );
    type_value(&mut a, 1, "15");
    press(&mut a, KeyCode::Enter);
    to_end(&mut a);
    keys(&mut a, "d");
    // B's step 2 computed load1: the inputs come first in causal order.
    assert_eq!(a.cursor, 2);
    let s = screen(&a, 120, 60);
    for want in [
        "first divergence (B step 2): load1 Input: 10 → 15",
        "OUT ↑ Setup WinnerOrTies: IN→OUT → IN→N1→OUT",
        "OUT ↑ Setup Arrival: 50 → 53.625",
    ] {
        assert!(s.contains(want), "misses {want}:\n{s}");
    }
    keys(&mut a, "[");
    assert!(screen(&a, 120, 40).contains("[Trace]"));
    keys(&mut a, "]");
    assert!(screen(&a, 120, 40).contains("[Diff]"));
}

#[test]
fn run_to_searches_strictly_after_the_cursor() {
    let mut a = app("prop-dag");
    keys(&mut a, "g1");
    assert!(matches!(dag_event(&a), DagEventKind::Settle { pin, .. } if pin.0 == 4));
    let at = a.cursor;
    keys(&mut a, "g1");
    assert_eq!(a.cursor, at, "no merge after D's");
    assert!(screen(&a, 120, 40).contains(&format!("Run to: nothing after step {at}")));
    keys(&mut a, "rg2");
    assert_eq!(a.cursor, 0, "setup meets everywhere");
    keys(&mut a, "mg2");
    assert!(
        matches!(dag_event(&a), DagEventKind::Required { pin, slack, .. }
        if pin.0 == 4 && *slack == ValueState::Value(-50.0))
    );
    // 3: the selected pin's next update, each strictly later.
    keys(&mut a, "r");
    let mut seen = Vec::new();
    for _ in 0..4 {
        keys(&mut a, "g3");
        seen.push(a.cursor);
    }
    assert!(
        seen.windows(2).all(|w| w[0] < w[1]) && seen.len() == 4,
        "{seen:?}"
    );
    // Esc cancels the prompt.
    keys(&mut a, "g");
    assert!(screen(&a, 120, 40).contains("Run to: 1 next merge"));
    press(&mut a, KeyCode::Esc);
    keys(&mut a, "n");
    assert_eq!(a.cursor, seen[3] + 1);
    // 4: the first A/B divergence after the cursor.
    keys(&mut a, "g4");
    assert!(screen(&a, 120, 40).contains("no Pin A yet"));
    keys(&mut a, "a");
    type_value(&mut a, 0, "0");
    press(&mut a, KeyCode::Enter);
    keys(&mut a, "g4");
    assert_eq!(a.cursor, 1, "C→D input");
    keys(&mut a, "g4");
    assert!(a.cursor > 1);
    // A single NLDM stage merges nothing.
    for (id, merges) in [("merge", true), ("prop-dag", true), ("nldm", false)] {
        let mut a = app(id);
        keys(&mut a, "g1");
        assert_eq!(a.cursor > 0, merges, "{id}");
    }
}

#[test]
fn predict_masks_the_latest_result_everywhere() {
    let mut a = app("prop-dag");
    let cd = (a.dag.as_ref().unwrap().events.iter())
        .position(|e| matches!(&e.kind, DagEventKind::ArcEval { cand, .. } if cand.arc.0 == 4))
        .unwrap();
    while a.cursor <= cd {
        keys(&mut a, "n");
    }
    keys(&mut a, "a");
    assert!(screen(&a, 120, 40).contains("arrival = 800 + 200 = 1000"));
    keys(&mut a, "P");
    for _ in 0..4 {
        let s = screen(&a, 120, 40);
        assert!(s.contains("???") && !s.contains("1000"), "{s}");
        keys(&mut a, "]");
    }
    keys(&mut a, "P");
    assert!(screen(&a, 120, 40).contains("1000"));
    for id in IDS {
        let mut a = app(id);
        to_end(&mut a);
        keys(&mut a, "P");
        assert!(screen(&a, 120, 40).contains("PREDICT ???"), "{id}");
    }
    let mut merge = app("merge");
    to_end(&mut merge);
    keys(&mut merge, "P");
    let s = screen(&merge, 120, 40);
    assert!(
        s.contains("full-example worst ???") && s.contains("step 9/9"),
        "{s}"
    );
}

#[test]
fn new_keys_act_on_press_only() {
    for id in IDS {
        let mut a = app(id);
        for c in ['a', 'b', 'd', 'g', 'P'] {
            let key = KeyEvent {
                kind: KeyEventKind::Release,
                ..KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
            };
            assert!(!a.handle_event(&Event::Key(key)));
        }
        assert!(
            a.pinned_a.is_none() && !a.predict_hidden && !a.run_to,
            "{id}"
        );
    }
}
