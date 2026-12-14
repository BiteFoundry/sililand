//! The `T` label mode on screen: key, status, top-bar badge, Box canvas
//! labels and its Help row.

use std::path::Path;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::{Color, Modifier};
use sililand::render::LabelMode;
use sililand::tui::App;
use sililand::verilog::{ParseOptions, parse_verilog};

fn alu() -> App {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/verilog/02_alu_hier.v");
    App::new(
        parse_verilog(&ParseOptions {
            paths: vec![path],
            ..Default::default()
        })
        .unwrap(),
    )
}

/// Draws a frame and returns the screen rows.
fn draw(app: &mut App, term: &mut Terminal<TestBackend>) -> Vec<String> {
    term.draw(|f| app.render(f)).unwrap();
    let buf = term.backend().buffer();
    (0..buf.area.height)
        .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect())
        .collect()
}

/// The canvas of the last frame as text.
fn canvas(app: &App, term: &Terminal<TestBackend>) -> String {
    let (buf, area) = (term.backend().buffer(), app.canvas());
    (area.top()..area.bottom())
        .map(|y| {
            (area.left()..area.right())
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Colour and boldness of the first cell of `what` on the top line.
fn top_style(term: &Terminal<TestBackend>, rows: &[String], what: &str) -> (Color, bool) {
    let at = rows[0]
        .find(what)
        .unwrap_or_else(|| panic!("{what}\n{}", rows[0]));
    let x = rows[0][..at].chars().count() as u16;
    let cell = &term.backend().buffer()[(x, 0)];
    (cell.fg, cell.modifier.contains(Modifier::BOLD))
}

fn shift_t(app: &mut App, kind: KeyEventKind) -> bool {
    app.handle_key(KeyEvent::new_with_kind(
        KeyCode::Char('T'),
        KeyModifiers::SHIFT,
        kind,
    ))
}

fn press(app: &mut App, code: KeyCode) {
    app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
}

#[test]
fn t_cycles_auto_all_off_once_per_press_with_status_and_badge() {
    let mut app = alu();
    let mut term = Terminal::new(TestBackend::new(200, 50)).unwrap();
    let rows = draw(&mut app, &mut term);
    assert_eq!(app.label_mode, LabelMode::Auto);
    assert!(!rows[0].contains("Labels:"), "{}", rows[0]);

    for (mode, badge) in [
        (LabelMode::All, Some((Color::Yellow, true))),
        (LabelMode::Off, Some((Color::DarkGray, false))),
        (LabelMode::Auto, None),
    ] {
        assert!(shift_t(&mut app, KeyEventKind::Press));
        // Holding the key does not cycle on.
        assert!(!shift_t(&mut app, KeyEventKind::Repeat));
        assert_eq!(app.label_mode, mode);
        let rows = draw(&mut app, &mut term);
        let status = format!(" Labels: {} ", mode.label());
        assert!(
            rows.last().unwrap().starts_with(&status),
            "{:?}",
            rows.last()
        );
        let shown = format!(" ─ Labels: {} ─ Surface: Box", mode.label());
        match badge {
            Some(style) => {
                assert!(rows[0].contains(&shown), "{}", rows[0]);
                assert_eq!(top_style(&term, &rows, "Labels:"), style);
            }
            None => assert!(!rows[0].contains("Labels:"), "{}", rows[0]),
        }
    }
}

#[test]
fn off_clears_the_box_canvas_labels_and_auto_brings_them_back() {
    let mut app = alu();
    // Wide enough that fitting stays at or above 100% zoom.
    let mut term = Terminal::new(TestBackend::new(320, 100)).unwrap();
    draw(&mut app, &mut term);
    let auto = canvas(&app, &term);
    assert!(auto.contains("u_dec") && auto.contains("u_alu"), "{auto}");

    shift_t(&mut app, KeyEventKind::Press);
    shift_t(&mut app, KeyEventKind::Press);
    draw(&mut app, &mut term);
    let off = canvas(&app, &term);
    assert_eq!(app.label_mode, LabelMode::Off);
    assert!(!off.contains("u_dec") && !off.contains("u_alu"), "{off}");
    // The blocks stay.
    assert_eq!(off.matches('┌').count(), auto.matches('┌').count());

    shift_t(&mut app, KeyEventKind::Press);
    draw(&mut app, &mut term);
    assert_eq!(canvas(&app, &term), auto);
}

#[test]
fn help_lists_t_between_d_and_e_in_45_rows_and_scrolls_to_the_end() {
    let mut app = alu();
    let mut term = Terminal::new(TestBackend::new(80, 50)).unwrap();
    draw(&mut app, &mut term);
    press(&mut app, KeyCode::Char('?'));
    let rows = draw(&mut app, &mut term);
    let y = |what: &str| {
        rows.iter()
            .position(|l| l.contains(what))
            .unwrap_or_else(|| panic!("{what}\n{}", rows.join("\n")))
    };
    let t = y("Cycle label visibility (Auto / All / Off)");
    assert_eq!(y("Layout: toggle optical die / CAD view") + 1, t);
    assert_eq!(y("Save view as <module>.svg"), t + 1);
    assert!(rows[t].contains(" T "), "{}", rows[t]);
    assert_eq!(y("Search its cells and nets") - y("Pan (k pans up)"), 44);
    // 80 columns show the longest descriptions whole.
    y("Cycle surface (Box, Braille, HalfBlock, ...)");

    let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
    let first = draw(&mut app, &mut term).join("\n");
    assert!(first.contains("Pan (k pans up)") && !first.contains("Cycle label visibility"));
    press(&mut app, KeyCode::End);
    let last = draw(&mut app, &mut term);
    let y = |what: &str| {
        last.iter()
            .position(|l| l.contains(what))
            .unwrap_or_else(|| panic!("{what}\n{}", last.join("\n")))
    };
    let t = y("Cycle label visibility (Auto / All / Off)");
    assert_eq!(y("Layout: toggle optical die / CAD view") + 1, t);
    assert_eq!(y("Save view as <module>.svg"), t + 1);
    assert!(y("Schematic: toggle PG pins") < t && y("Search its cells and nets") > t);
    assert!(!last.join("\n").contains("Pan (k pans up)"));
}
