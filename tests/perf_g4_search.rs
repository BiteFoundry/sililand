//! Phase G4C: without a terminal, Search walks its list at once; a full
//! page counts as truncated only once the match after it is found, and
//! Enter, Esc and a reload treat an open Search as before.

use std::fmt::Write as _;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use sililand::ir::{Design, DesignRef};
use sililand::tui::{App, Modal, Search};
use sililand::verilog::parse_verilog_str;

/// `top` with nets `m0`..`m{n-1}`, then `tail` nets without an `m`, then
/// `more` `m` nets.
fn design(n: usize, tail: usize, more: usize) -> Design {
    let mut src = String::from("module top (input wire a, output wire y);\n");
    for i in 0..n {
        writeln!(src, "  wire m{i};").unwrap();
    }
    for i in 0..tail {
        writeln!(src, "  wire x{i};").unwrap();
    }
    for i in n..n + more {
        writeln!(src, "  wire m{i};").unwrap();
    }
    src.push_str("  assign y = a;\nendmodule\n");
    parse_verilog_str(&src, "page.v", None).unwrap()
}

fn key(app: &mut App, code: KeyCode) {
    app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
}

fn keys(app: &mut App, text: &str) {
    for c in text.chars() {
        key(app, KeyCode::Char(c));
    }
}

fn search(app: &App) -> &Search {
    match &app.modal {
        Some(Modal::Search(s)) => s,
        _ => panic!("Search is open"),
    }
}

/// The matches listed, whether more match, and the cursor's row.
fn page(app: &App) -> (usize, bool, usize) {
    let s = search(app);
    (s.matches().len(), s.truncated(), s.cursor)
}

#[test]
fn a_page_of_200_is_truncated_only_when_a_201st_match_follows() {
    // 200 matches, then a long stretch without one, to the end.
    let mut app = App::new(design(200, 5000, 0));
    keys(&mut app, "/m");
    assert_eq!(page(&app), (200, false, 0));
    for _ in 0..200 {
        key(&mut app, KeyCode::Down);
    }
    assert_eq!(page(&app), (200, false, 199));

    // One more match after that stretch.
    let mut app = App::new(design(200, 5000, 1));
    keys(&mut app, "/m");
    assert_eq!(page(&app), (200, true, 0));
    for _ in 0..199 {
        key(&mut app, KeyCode::Down);
    }
    assert_eq!(page(&app), (200, true, 199));
    key(&mut app, KeyCode::Down);
    assert_eq!(page(&app), (201, false, 200));
    assert_eq!(search(&app).matches()[200].label, "m200");
    key(&mut app, KeyCode::Down);
    assert_eq!(page(&app), (201, false, 200));
}

#[test]
fn enter_goes_to_its_row_and_without_one_search_stays_open() {
    let mut app = App::new(design(3, 0, 0));
    keys(&mut app, "/m2");
    key(&mut app, KeyCode::Enter);
    assert!(app.modal.is_none());
    let net = app.module().find_net("m2").unwrap();
    assert_eq!(app.selected, Some(DesignRef::Net(app.top, net)));

    keys(&mut app, "/zz");
    key(&mut app, KeyCode::Enter);
    assert_eq!(page(&app), (0, false, 0));
    assert_eq!(search(&app).query, "zz");
}

#[test]
fn a_failed_reload_keeps_search_where_it_was_and_a_clean_one_closes_it() {
    let mut app = App::new(design(300, 0, 0));
    keys(&mut app, "/m");
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Down);
    app.reload_with_sim_meta(Err(anyhow::anyhow!("syntax error")));
    assert!(app.status.starts_with("Reload failed"), "{}", app.status);
    assert_eq!(page(&app), (200, true, 2));
    // The next page still follows the first.
    for _ in 2..200 {
        key(&mut app, KeyCode::Down);
    }
    assert_eq!(page(&app), (300, false, 200));
    assert_eq!(search(&app).matches()[200].label, "m200");

    app.reload_with_sim_meta(Ok((design(5, 0, 0), None)));
    assert!(app.modal.is_none(), "{}", app.status);
    keys(&mut app, "/m");
    assert_eq!(page(&app), (5, false, 0));
}

#[test]
fn esc_drops_a_search_and_slash_opens_a_new_one() {
    let mut app = App::new(design(300, 0, 0));
    keys(&mut app, "/m");
    for _ in 0..3 {
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Esc);
    assert!(app.modal.is_none());
    keys(&mut app, "/");
    assert_eq!(search(&app).query, "");
    // Every entry matches an empty query: the top, its ports, its nets.
    assert_eq!(page(&app), (200, true, 0));
    assert_eq!(search(&app).matches()[0].kind, "module");
}
