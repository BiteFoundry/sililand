use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use sililand::export::svg::{SvgTheme, export_svg};
use sililand::ir::{Design, DesignRef, ModuleKind};
use sililand::render::box_tui::render_box;
use sililand::scene::{Camera, LayerId};
use sililand::schematic::layout_module;
use sililand::tui::{App, Focus, Modal};
use sililand::verilog::{ParseOptions, parse_verilog};

const HIGHLIGHT: Color = Color::Rgb(255, 214, 0);

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures/verilog")
        .join(rel)
}

fn parse(rel: &str, include: Option<&str>) -> Design {
    parse_verilog(&ParseOptions {
        paths: vec![fixture(rel)],
        include_dirs: include.map(fixture).into_iter().collect(),
        ..Default::default()
    })
    .unwrap()
}

fn text(buf: &Buffer, area: Rect) -> String {
    let mut out = String::new();
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    fs::create_dir_all(&dir).unwrap();
    dir
}

struct Harness {
    app: App,
    term: Terminal<TestBackend>,
}

impl Harness {
    fn new(design: Design) -> Self {
        Self {
            app: App::new(design),
            // Wide enough that fitting stays at or above 100% zoom, where the
            // unscaled labels of the box renderer do not overlap.
            term: Terminal::new(TestBackend::new(320, 100)).unwrap(),
        }
    }

    /// Draws a frame and returns the whole screen as text.
    fn draw(&mut self) -> String {
        let app = &mut self.app;
        self.term.draw(|f| app.render(f)).unwrap();
        let buf = self.term.backend().buffer();
        text(buf, buf.area)
    }

    fn canvas_text(&self) -> String {
        text(self.term.backend().buffer(), self.app.canvas())
    }

    fn top_line(&self) -> String {
        let buf = self.term.backend().buffer();
        text(buf, Rect::new(0, 0, buf.area.width, 1))
    }

    fn key(&mut self, code: KeyCode) -> String {
        self.app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        self.draw()
    }

    fn keys(&mut self, s: &str) -> String {
        for c in s.chars() {
            self.app
                .handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        self.draw()
    }

    fn mouse(&mut self, kind: MouseEventKind, column: u16, row: u16) {
        self.app.handle_mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        });
    }

    /// Clicks the middle of an instance box in the current scene.
    fn click_instance(&mut self, name: &str) -> DesignRef {
        let inst = self
            .app
            .module()
            .instances
            .iter()
            .find(|i| i.name == name)
            .unwrap();
        let r = DesignRef::Instance(self.app.module_id(), inst.id);
        let item = self
            .app
            .left
            .scene
            .items
            .iter()
            .find(|i| i.design_ref == Some(r) && i.layer == LayerId::BLOCKS)
            .unwrap();
        let (sx, sy) = self.app.left.camera.world_to_screen(item.bounds().center());
        let canvas = self.app.canvas();
        self.mouse(
            MouseEventKind::Down(MouseButton::Left),
            canvas.x + sx as u16,
            canvas.y + sy as u16,
        );
        self.mouse(
            MouseEventKind::Up(MouseButton::Left),
            canvas.x + sx as u16,
            canvas.y + sy as u16,
        );
        self.draw();
        assert_eq!(self.app.selected, Some(r), "click on {name}");
        r
    }

    fn highlighted_cells(&self) -> usize {
        let buf = self.term.backend().buffer();
        let c = self.app.canvas();
        (c.top()..c.bottom())
            .flat_map(|y| (c.left()..c.right()).map(move |x| (x, y)))
            .filter(|&p| buf[p].fg == HIGHLIGHT && buf[p].modifier.contains(Modifier::BOLD))
            .count()
    }
}

#[test]
fn every_fixture_module_renders_and_exports() {
    let fixtures = [
        ("01_counter.v", None, "counter", vec!["clk", "count"]),
        (
            "02_alu_hier.v",
            None,
            "alu_top",
            vec!["u_dec", "u_rf", "u_alu"],
        ),
        (
            "03_uart_multi",
            Some("03_uart_multi/inc"),
            "uart_top",
            vec!["u_tx", "u_rx", "u_tx_fifo"],
        ),
        (
            "04_rv32i_mini",
            None,
            "rv32i_top",
            vec!["u_core", "u_imem", "u_dmem"],
        ),
    ];
    for (rel, include, top, names) in fixtures {
        let design = parse(rel, include);
        let mut h = Harness::new(design.clone());
        let screen = h.draw();
        assert!(
            h.top_line().contains(&format!("[Schematic] {top}")),
            "{rel}: {}",
            h.top_line()
        );
        let canvas = h.canvas_text();
        for name in names {
            assert!(canvas.contains(name), "{rel}: {name} not drawn\n{screen}");
        }

        for module in design
            .modules
            .iter()
            .filter(|m| m.kind == ModuleKind::UserModule)
        {
            let scene = layout_module(&design, module.id);
            assert!(
                !scene.items.is_empty(),
                "{rel}/{}: empty scene",
                module.name
            );
            let b = scene.bounds.expand(2.0);
            let area = Rect::new(0, 0, b.width() as u16 + 1, b.height() as u16 + 1);
            let camera = Camera {
                offset_x: b.min_x,
                offset_y: b.min_y,
                zoom: 1.0,
            };
            let mut buf = Buffer::empty(area);
            render_box(&scene, &camera, None, area, &mut buf);
            let drawn = text(&buf, area);
            let first_port = &module.ports[0].name;
            assert!(
                drawn.contains(first_port.as_str()),
                "{rel}/{}: {first_port} missing\n{drawn}",
                module.name
            );

            let svg = export_svg(&scene, SvgTheme::Dark);
            assert!(svg.starts_with("<svg") && svg.ends_with("</svg>\n"));
            assert!(
                svg.contains(&format!(">{first_port}</text>")),
                "{rel}/{}",
                module.name
            );
        }
    }
}

#[test]
fn rv32i_mini_phase1_dod() {
    let start = Instant::now();
    let design = parse("04_rv32i_mini", None);
    let parsed = start.elapsed();
    let mut h = Harness::new(design);
    let laid_out = start.elapsed();
    let screen = h.draw();
    let first_frame = start.elapsed();
    eprintln!(
        "04_rv32i_mini timing: parse {:.2} ms, layout {:.2} ms, first frame {:.2} ms, total {:.2} ms",
        parsed.as_secs_f64() * 1e3,
        (laid_out - parsed).as_secs_f64() * 1e3,
        (first_frame - laid_out).as_secs_f64() * 1e3,
        first_frame.as_secs_f64() * 1e3,
    );

    // 1. Opens at the top with its three instances.
    assert_eq!(h.app.breadcrumb(), "rv32i_top");
    assert!(
        h.top_line().contains("[Schematic] rv32i_top ─ Zoom:"),
        "{}",
        h.top_line()
    );
    for name in ["u_core", "u_imem", "u_dmem"] {
        assert!(h.canvas_text().contains(name), "{name}\n{screen}");
    }
    assert!(screen.contains("▾ rv32i_top ◀"), "{screen}");
    assert!(
        screen.contains("[1]■ Blocks") && screen.contains("[5]■ Labels"),
        "{screen}"
    );
    assert!(screen.contains("Module rv32i_top"), "{screen}");
    let fitted = h.app.left.camera;

    // BlackBox instances do not open.
    h.click_instance("u_imem");
    let screen = h.key(KeyCode::Enter);
    assert_eq!(h.app.breadcrumb(), "rv32i_top");
    assert!(screen.contains("u_imem is a BlackBox"), "{screen}");
    assert!(
        screen.contains("Instance u_imem") && screen.contains("imem_ip (BlackBox)"),
        "{screen}"
    );

    // 2. Drill into u_core and u_ex, then back up twice.
    let u_core = h.click_instance("u_core");
    assert!(h.draw().contains("cpu_core (UserModule)"));
    h.key(KeyCode::Enter);
    assert_eq!(h.app.breadcrumb(), "rv32i_top > u_core");
    assert!(
        h.top_line().contains("rv32i_top > u_core"),
        "{}",
        h.top_line()
    );
    for name in ["u_if", "u_id", "u_ex", "u_wb"] {
        assert!(h.canvas_text().contains(name), "{name}\n{}", h.draw());
    }
    h.click_instance("u_ex");
    let screen = h.key(KeyCode::Enter);
    assert_eq!(h.app.breadcrumb(), "rv32i_top > u_core > u_ex");
    assert!(h.canvas_text().contains("u_alu"), "{screen}");
    assert!(
        screen.contains("• u_alu") && screen.contains("▾ u_ex ◀"),
        "{screen}"
    );
    h.key(KeyCode::Backspace);
    assert_eq!(h.app.breadcrumb(), "rv32i_top > u_core");
    h.key(KeyCode::Backspace);
    assert_eq!(h.app.breadcrumb(), "rv32i_top");
    assert_eq!(h.app.selected, Some(u_core));
    assert_eq!(h.app.left.camera, fitted);

    // 3. Search a net by name; it is selected and drawn highlighted.
    h.key(KeyCode::Esc);
    assert_eq!(h.app.selected, None);
    assert_eq!(h.highlighted_cells(), 0);
    h.key(KeyCode::Char('/'));
    let screen = h.keys("IMEM_ADDR");
    assert!(
        screen.contains("/IMEM_ADDR") && screen.contains("net    imem_addr"),
        "{screen}"
    );
    let screen = h.key(KeyCode::Enter);
    let top = h.app.top;
    let net = h
        .app
        .design
        .as_ref()
        .unwrap()
        .module(top)
        .find_net("imem_addr")
        .unwrap();
    assert_eq!(h.app.selected, Some(DesignRef::Net(top, net)));
    assert!(h.app.modal.is_none());
    assert!(h.highlighted_cells() > 0, "{screen}");
    assert!(
        screen.contains("Net imem_addr") && screen.contains("u_core.imem_addr"),
        "{screen}"
    );

    // A net one level down: search moves there and highlights it.
    h.key(KeyCode::Char('/'));
    h.keys("alu_y");
    h.key(KeyCode::Enter);
    assert_eq!(h.app.breadcrumb(), "rv32i_top > u_core");
    assert!(matches!(h.app.selected, Some(DesignRef::Net(..))));
    assert!(h.highlighted_cells() > 0);
    h.key(KeyCode::Char('u'));
    h.key(KeyCode::Char('f'));
    assert_eq!(h.app.left.camera, fitted);

    // 4. Pan, zoom, fit, layers, help, export, quit.
    let before = h.app.left.camera;
    h.key(KeyCode::Char('k'));
    let up = before.offset_y - h.app.left.camera.offset_y;
    assert!(
        up > 0.0 && h.app.left.camera.offset_x == before.offset_x,
        "k pans up"
    );
    h.key(KeyCode::Char('j'));
    assert_eq!(h.app.left.camera, before);
    h.key(KeyCode::Char('h'));
    assert!(h.app.left.camera.offset_x < before.offset_x);
    h.key(KeyCode::Char('l'));
    h.key(KeyCode::Char('K'));
    assert!((before.offset_y - h.app.left.camera.offset_y - 3.0 * up).abs() < 1e-9);
    h.key(KeyCode::Up);
    assert!((before.offset_y - h.app.left.camera.offset_y - 4.0 * up).abs() < 1e-9);

    let z = h.app.left.camera.zoom;
    h.key(KeyCode::Char('+'));
    assert!(h.app.left.camera.zoom > z);
    h.key(KeyCode::Char('-'));
    h.key(KeyCode::Char('-'));
    assert!(h.app.left.camera.zoom < z);
    let canvas = h.app.canvas();
    h.mouse(MouseEventKind::ScrollUp, canvas.x + 5, canvas.y + 5);
    h.mouse(MouseEventKind::ScrollUp, canvas.x + 5, canvas.y + 5);
    assert!(h.app.left.camera.zoom > z);
    h.mouse(
        MouseEventKind::Down(MouseButton::Left),
        canvas.x + 1,
        canvas.y + 1,
    );
    let dragged_from = h.app.left.camera;
    h.mouse(
        MouseEventKind::Drag(MouseButton::Left),
        canvas.x + 11,
        canvas.y + 1,
    );
    assert!(
        h.app.left.camera.offset_x < dragged_from.offset_x,
        "dragging right pans left"
    );
    h.mouse(
        MouseEventKind::Up(MouseButton::Left),
        canvas.x + 11,
        canvas.y + 1,
    );
    let screen = h.key(KeyCode::Char('f'));
    assert_eq!(h.app.left.camera, fitted);
    assert!(screen.contains(&format!("Zoom: {:.0}%", fitted.zoom * 100.0)));

    let with_blocks = h.canvas_text();
    let screen = h.key(KeyCode::Char('1'));
    assert!(!h.app.left.scene.layers[0].visible);
    assert!(screen.contains("[1]□ Blocks"), "{screen}");
    assert_ne!(h.canvas_text(), with_blocks);
    h.key(KeyCode::Char('1'));
    assert!(h.app.left.scene.layers[0].visible);
    assert_eq!(h.canvas_text(), with_blocks);

    let screen = h.key(KeyCode::Char('?'));
    assert!(screen.contains("Drill into selected instance"), "{screen}");
    let screen = h.key(KeyCode::Char('?'));
    assert!(!screen.contains("Drill into selected instance"));

    let dir = tmp("dod_export");
    let saved = dir.join("rv32i_top.svg");
    let _ = fs::remove_file(&saved);
    h.app.export_dir = dir.clone();
    let screen = h.key(KeyCode::Char('e'));
    assert!(
        screen.contains(&format!("Saved {}", saved.display())),
        "{screen}"
    );
    let svg = fs::read_to_string(&saved).unwrap();
    let _ = fs::remove_file(&saved);
    assert!(svg.starts_with("<svg") && svg.contains("u_core : cpu_core"));

    // Hierarchy focus: move to u_core and open it from the tree.
    h.key(KeyCode::Tab);
    assert_eq!(h.app.focus, Focus::Hierarchy);
    h.key(KeyCode::Char('j'));
    h.key(KeyCode::Enter);
    assert_eq!(h.app.breadcrumb(), "rv32i_top > u_core");
    h.key(KeyCode::BackTab);
    assert_eq!(h.app.focus, Focus::Canvas);

    // n / N step through the selectable items, instances first.
    h.key(KeyCode::Char('n'));
    assert!(matches!(h.app.selected, Some(DesignRef::Instance(..))));
    let first = h.app.selected;
    h.key(KeyCode::Char('n'));
    h.key(KeyCode::Char('N'));
    assert_eq!(h.app.selected, first);

    h.key(KeyCode::Char('q'));
    assert!(h.app.quit);
}

#[test]
fn ctrl_c_quits_from_search() {
    let mut h = Harness::new(parse("01_counter.v", None));
    h.draw();
    h.key(KeyCode::Char('/'));
    h.keys("q");
    assert!(!h.app.quit, "q is typed into the query");
    h.app
        .handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(h.app.quit);
}

#[test]
fn cli_export_writes_svg() {
    let out = tmp("cli_export").join("rv32i.svg");
    let run = Command::new(env!("CARGO_BIN_EXE_sililand"))
        .arg("export")
        .arg(fixture("04_rv32i_mini"))
        .arg("-o")
        .arg(&out)
        .args(["-D", "UNUSED", "-D", "WIDTH=32", "--theme", "light"])
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(stdout.starts_with("Exported rv32i_top to "), "{stdout}");
    let svg = fs::read_to_string(&out).unwrap();
    assert!(svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""));
    assert!(svg.ends_with("</svg>\n"));
    for name in ["u_core : cpu_core", "u_imem : imem_ip", "u_dmem : dmem_ip"] {
        assert!(svg.contains(name), "{name}");
    }
}

#[test]
fn cli_defines_reach_the_preprocessor() {
    let export = |defines: &[&str]| {
        let out = tmp("cli_defines").join(format!("uart{}.svg", defines.len()));
        let run = Command::new(env!("CARGO_BIN_EXE_sililand"))
            .arg("export")
            .arg(fixture("03_uart_multi"))
            .arg("-I")
            .arg(fixture("03_uart_multi/inc"))
            .args(defines)
            .arg("-o")
            .arg(&out)
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        fs::read_to_string(&out).unwrap()
    };
    assert!(!export(&[]).contains("u_parity"));
    assert!(export(&["-D", "USE_PARITY=1"]).contains("u_parity : parity_chk_ip"));
}

#[test]
fn search_list_scrolls_to_the_cursor_on_a_short_terminal() {
    let mut h = Harness::new(parse("04_rv32i_mini", None));
    // The modal shrinks to 14 rows, which leaves 11 for its list.
    h.term = Terminal::new(TestBackend::new(120, 14)).unwrap();
    h.key(KeyCode::Char('/'));
    for _ in 0..15 {
        h.app
            .handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    }
    let screen = h.draw();
    let Some(Modal::Search(search)) = &h.app.modal else {
        panic!("search is open");
    };
    assert_eq!(search.cursor, 15);
    let hit = search.matches()[15];
    let row = format!("{:<7}{}", hit.kind, hit.label);
    let buf = h.term.backend().buffer();
    let list = Rect::new(25, 2, 70, 11);
    let selected: Vec<String> = (list.top()..list.bottom())
        .filter(|&y| buf[(list.x, y)].modifier.contains(Modifier::REVERSED))
        .map(|y| text(buf, Rect::new(list.x, y, list.width, 1)))
        .collect();
    assert_eq!(selected.len(), 1, "{screen}");
    assert!(selected[0].starts_with(&row), "{selected:?} is not {row}");
}

#[test]
fn cli_without_paths_is_a_usage_error() {
    let run = Command::new(env!("CARGO_BIN_EXE_sililand"))
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&run.stderr).contains("<PATH>"));
}

#[test]
fn search_lists_recursive_modules_once_per_branch() {
    let dir = tmp("recursive");
    let path = dir.join("ping_pong.v");
    fs::write(
        &path,
        "module top (input wire clk);
    ping u_ping (.x(clk));
    pong u_pong (.x(clk));
endmodule

module ping (input wire x);
    pong u_pong (.x(x));
endmodule

module pong (input wire x);
    ping u_ping (.x(x));
endmodule
",
    )
    .unwrap();
    let design = parse_verilog(&ParseOptions {
        paths: vec![path],
        ..Default::default()
    })
    .unwrap();
    let mut h = Harness::new(design);
    h.draw();
    h.key(KeyCode::Char('/'));
    let screen = h.keys("u_pong : pong");
    let Some(Modal::Search(search)) = &h.app.modal else {
        panic!("search is open\n{screen}");
    };
    // Under top, under top > u_ping, and once more under top > u_pong >
    // u_ping, where the cycle back to pong ends that branch.
    let mut depths: Vec<usize> = search
        .matches()
        .iter()
        .map(|hit| hit.path.0.len())
        .collect();
    depths.sort_unstable();
    assert_eq!(depths, [0, 1, 2], "{screen}");
    // Depth first, the first hit is the pong inside top > u_ping.
    h.key(KeyCode::Enter);
    assert_eq!(h.app.breadcrumb(), "top > u_ping");
    assert!(h.draw().contains("Instance u_pong"));
}

#[test]
fn reloading_an_empty_design_keeps_the_view() {
    let mut h = Harness::new(parse("04_rv32i_mini", None));
    h.draw();
    h.click_instance("u_core");
    h.key(KeyCode::Enter);
    let u_ex = h.click_instance("u_ex");
    let (camera, canvas) = (h.app.left.camera, h.canvas_text());
    h.app.reload(Ok(Design::default()));
    let screen = h.draw();
    assert!(
        screen.contains("Reload skipped: the design has no modules"),
        "{screen}"
    );
    assert_eq!(h.app.breadcrumb(), "rv32i_top > u_core");
    assert_eq!(h.app.selected, Some(u_ex));
    assert_eq!(h.app.left.camera, camera);
    assert_eq!(h.canvas_text(), canvas);
}

fn view_centre(camera: &Camera, canvas: Rect) -> (f64, f64) {
    let c = camera
        .viewport_aabb(f64::from(canvas.width), f64::from(canvas.height))
        .center();
    (c.x, c.y)
}

#[test]
fn narrow_terminals_fold_the_side_columns_until_tab_reaches_them() {
    let mut h = Harness::new(parse("04_rv32i_mini", None));
    h.draw();
    let (zoom, centre) = (
        h.app.left.camera.zoom,
        view_centre(&h.app.left.camera, h.app.canvas()),
    );
    let same_view = |h: &Harness| {
        let (x, y) = view_centre(&h.app.left.camera, h.app.canvas());
        h.app.left.camera.zoom == zoom && (x - centre.0).abs() < 1e-6 && (y - centre.1).abs() < 1e-6
    };
    // Below 110 columns the side columns narrow; below 80 they fold away.
    h.term = Terminal::new(TestBackend::new(100, 30)).unwrap();
    h.draw();
    assert_eq!(h.app.canvas(), Rect::new(23, 2, 48, 26));
    assert!(same_view(&h), "a resize keeps the view");
    h.term = Terminal::new(TestBackend::new(70, 30)).unwrap();
    let screen = h.draw();
    assert_eq!(h.app.canvas(), Rect::new(1, 2, 68, 26));
    assert!(!screen.contains("Hierarchy") && !screen.contains("Inspector"));
    // Tab still reaches each folded panel, which opens while it has focus.
    let screen = h.key(KeyCode::Tab);
    assert_eq!(h.app.focus, Focus::Hierarchy);
    assert!(
        screen.contains("Hierarchy") && screen.contains("u_core"),
        "{screen}"
    );
    assert_eq!(h.app.canvas(), Rect::new(29, 2, 40, 26));
    let screen = h.key(KeyCode::Tab);
    assert_eq!(h.app.focus, Focus::Inspector);
    assert!(screen.contains("Inspector") && !screen.contains("Hierarchy"));
    assert_eq!(h.app.canvas(), Rect::new(1, 2, 32, 26));
    h.key(KeyCode::Tab);
    assert_eq!(h.app.canvas(), Rect::new(1, 2, 68, 26));
    assert!(same_view(&h), "folding panels keeps the view");
}

#[test]
fn inspector_and_help_scroll_to_their_last_wrapped_line() {
    let mut h = Harness::new(parse("04_rv32i_mini", None));
    h.term = Terminal::new(TestBackend::new(120, 16)).unwrap();
    h.draw();
    h.click_instance("u_core");
    // The Inspector column, inside its border.
    let rows = Rect::new(85, 2, 34, 12);
    let inspector = |h: &Harness| text(h.term.backend().buffer(), rows);
    h.key(KeyCode::Tab);
    h.key(KeyCode::Tab);
    assert_eq!(h.app.focus, Focus::Inspector);
    let first = inspector(&h);
    assert!(first.contains("Instance u_core"), "{first}");
    h.key(KeyCode::End);
    let last = inspector(&h);
    assert_ne!(last, first);
    assert!(
        !last.lines().last().unwrap().trim().is_empty(),
        "the last wrapped line ends the panel\n{last}"
    );
    h.key(KeyCode::Char('j'));
    assert_eq!(inspector(&h), last, "no scrolling past the end");
    h.key(KeyCode::Home);
    assert_eq!(inspector(&h), first);

    // 24 rows show the first help page as before, and scroll to the rest.
    h.term = Terminal::new(TestBackend::new(120, 24)).unwrap();
    h.key(KeyCode::Esc);
    let screen = h.key(KeyCode::Char('?'));
    assert!(screen.contains("Pan (k pans up)") && screen.contains("j/k: Scroll"));
    assert!(!screen.contains("Search its cells and nets"), "{screen}");
    let screen = h.key(KeyCode::End);
    assert!(screen.contains("Search its cells and nets"), "{screen}");
    assert!(!screen.contains("Pan (k pans up)"));
    h.key(KeyCode::Esc);
    assert!(h.app.modal.is_none());
}
