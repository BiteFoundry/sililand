//! Phase F4: cached text frames, the Sixel frame per image, the minimap's
//! tied z-orders, streamed SVG groups and the terminal probe off a terminal.

use std::process::{Command, Stdio};

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::widgets::{Clear, Paragraph, Widget};
use ratatui_image::picker::Picker;
use sililand::export::svg::{SvgTheme, export_svg};
use sililand::ir::ModuleId;
use sililand::render::{
    FrameContext, RenderSurface, SurfaceArg, SurfaceKind, TerminalCaps, create_surface,
    render_minimap, resolve_surface,
};
use sililand::scene::{Anchor, Camera, Layer, LayerId, Point, Primitive, Rgba, Scene, SceneItem};

fn p(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

fn rect(layer: LayerId, min: Point, max: Point, stroke: Rgba, fill: Option<Rgba>) -> SceneItem {
    let primitive = Primitive::Rect {
        min,
        max,
        fill,
        stroke,
        double_border: false,
    };
    SceneItem {
        layer,
        design_ref: None,
        primitive,
    }
}

fn layer(id: u32, name: &str, z_order: i32, visible: bool) -> Layer {
    Layer {
        id: LayerId(id),
        name: name.into(),
        z_order,
        visible,
        color: Rgba::rgb(1, 2, 3),
        opacity: 255,
    }
}

/// Two blocks, a wire and their names; `shift` moves the first block.
fn schematic(shift: f64) -> Scene {
    let mut s = Scene::new(ModuleId(0), "f4");
    let (blue, fill) = (Rgba::rgb(120, 190, 255), Rgba::rgb(20, 30, 45));
    s.push(rect(
        LayerId::BLOCKS,
        p(2.0 + shift, 1.0),
        p(14.0 + shift, 6.0),
        blue,
        Some(fill),
    ));
    s.push(rect(
        LayerId::BLOCKS,
        p(20.0, 3.0),
        p(34.0, 9.0),
        Rgba::rgb(250, 200, 90),
        None,
    ));
    let points = vec![p(14.0, 3.0), p(20.0, 3.0), p(20.0, 8.0)];
    s.push(SceneItem {
        layer: LayerId::WIRES,
        design_ref: None,
        primitive: Primitive::Polyline {
            points,
            is_bus: false,
            stroke: Rgba::rgb(140, 220, 160),
        },
    });
    for (pos, text) in [(p(8.0 + shift, 3.0), "u_dec"), (p(27.0, 6.0), "u_alu")] {
        s.push(SceneItem {
            layer: LayerId::LABELS,
            design_ref: None,
            primitive: Primitive::Label {
                pos,
                text: text.into(),
                anchor: Anchor::Center,
                color: Rgba::rgb(230, 235, 245),
            },
        });
    }
    s
}

/// `surface`'s frame at `area` of a 40 × 14 buffer `under` drew into first.
fn frame(
    surface: &mut dyn RenderSurface,
    scene: &Scene,
    area: Rect,
    scene_gen: u64,
    under: &dyn Fn(&mut Buffer),
) -> Buffer {
    let mut buf = Buffer::empty(Rect::new(0, 0, 40, 14));
    under(&mut buf);
    let ctx = FrameContext {
        scene_gen,
        ..FrameContext::default()
    };
    surface.render(scene, &Camera::default(), None, area, &mut buf, ctx);
    buf
}

#[test]
fn text_surfaces_reuse_a_frame_only_over_the_cells_it_was_drawn_on() {
    let (scene, moved) = (schematic(0.0), schematic(3.0));
    let (a, b) = (Rect::new(3, 2, 30, 10), Rect::new(6, 1, 30, 10));
    let popup = Rect::new(8, 3, 14, 4);
    let blank = |_: &mut Buffer| {};
    let painted = |buf: &mut Buffer| {
        buf.set_style(buf.area, Style::new().bg(Color::Rgb(9, 9, 9)));
        buf.set_string(0, 2, "x".repeat(40), Style::new().fg(Color::Red));
    };
    let modal = |buf: &mut Buffer| {
        Clear.render(popup, buf);
        Paragraph::new("modal").render(popup, buf);
    };
    for kind in [
        SurfaceKind::Box,
        SurfaceKind::Braille,
        SurfaceKind::HalfBlock,
    ] {
        let fresh = || create_surface(kind, &TerminalCaps::default()).unwrap();
        let miss = |scene: &Scene, area: Rect, under: &dyn Fn(&mut Buffer)| {
            frame(fresh().as_mut(), scene, area, 0, under)
        };
        let mut surface = fresh();
        let s = surface.as_mut();
        assert_eq!(
            frame(s, &scene, a, 1, &blank),
            miss(&scene, a, &blank),
            "{kind:?}"
        );
        assert_eq!(
            frame(s, &scene, a, 1, &blank),
            miss(&scene, a, &blank),
            "{kind:?} again"
        );
        // An equal generation is the same scene: the frame drawn for it stays.
        assert_eq!(
            frame(s, &moved, a, 1, &blank),
            miss(&scene, a, &blank),
            "{kind:?} kept"
        );
        // Generation 0 always draws, and keeps nothing.
        assert_eq!(
            frame(s, &moved, a, 0, &blank),
            miss(&moved, a, &blank),
            "{kind:?} gen 0"
        );
        assert_eq!(
            frame(s, &moved, a, 1, &blank),
            miss(&moved, a, &blank),
            "{kind:?} gen 1"
        );
        // A split pane moved to another origin.
        assert_eq!(
            frame(s, &moved, b, 1, &blank),
            miss(&moved, b, &blank),
            "{kind:?} moved"
        );
        // Something under the pane this time, then not.
        assert_eq!(
            frame(s, &moved, b, 1, &painted),
            miss(&moved, b, &painted),
            "{kind:?} under"
        );
        assert_eq!(
            frame(s, &moved, b, 1, &blank),
            miss(&moved, b, &blank),
            "{kind:?} cleared"
        );
        // A modal over the frame, then the frame once it closes.
        let mut covered = frame(s, &moved, b, 1, &blank);
        modal(&mut covered);
        let mut want = miss(&moved, b, &blank);
        modal(&mut want);
        assert_eq!(covered, want, "{kind:?} modal");
        assert_eq!(
            frame(s, &moved, b, 1, &blank),
            miss(&moved, b, &blank),
            "{kind:?} closed"
        );
        // A modal left under the pane in a reused buffer.
        assert_eq!(
            frame(s, &moved, b, 1, &modal),
            miss(&moved, b, &modal),
            "{kind:?} stale"
        );
    }
}

#[test]
fn sixel_builds_a_frame_for_each_new_image_in_the_same_place() {
    let caps = TerminalCaps {
        sixel: true,
        picker: Some(Picker::halfblocks()),
        ..TerminalCaps::default()
    };
    let scene = schematic(0.0);
    let ctx = FrameContext {
        scene_gen: 1,
        ..FrameContext::default()
    };
    let mut panned = Camera::default();
    panned.pan(2.0, 1.0);
    // The DCS on: what follows any `clear_area`.
    let dcs = |s: &mut dyn RenderSurface, camera: &Camera| {
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 14));
        s.render(&scene, camera, None, Rect::new(0, 0, 30, 10), &mut buf, ctx);
        let sym = buf[(0, 0)].symbol();
        sym[sym.find("P9;1;0q").expect("DCS")..].to_string()
    };
    let mut sixel = create_surface(SurfaceKind::Sixel, &caps).unwrap();
    let first = dcs(sixel.as_mut(), &Camera::default());
    let second = dcs(sixel.as_mut(), &panned);
    let third = dcs(sixel.as_mut(), &Camera::default());
    assert_ne!(first, second);
    assert_eq!(first, third);
    let mut fresh = create_surface(SurfaceKind::Sixel, &caps).unwrap();
    assert_eq!(dcs(fresh.as_mut(), &panned), second);
}

/// The minimap of `scene` on a 32 × 12 canvas.
fn minimap(scene: &Scene) -> Buffer {
    let mut buf = Buffer::empty(Rect::new(0, 0, 32, 12));
    let (canvas, area) = (Rect::new(0, 0, 32, 12), Rect::new(1, 1, 30, 10));
    render_minimap(scene, &Camera::default(), canvas, area, &mut buf);
    buf
}

#[test]
fn minimap_draws_tied_z_orders_in_item_order() {
    let r = |l: u32, (x0, y0): (f64, f64), (x1, y1): (f64, f64), c: u8| {
        rect(
            LayerId(l),
            p(x0, y0),
            p(x1, y1),
            Rgba::rgb(c, 255 - c, 90),
            None,
        )
    };
    // A1, B1 and A2 tie at z 1 and share edges; C and the unlisted layer 99
    // sit at z 0; the second layer 10 is ignored.
    let items = [
        r(10, (0.0, 0.0), (20.0, 10.0), 40),
        r(11, (2.0, 2.0), (16.0, 8.0), 80),
        r(12, (0.0, 2.0), (25.0, 12.0), 120),
        r(10, (2.0, 2.0), (12.0, 6.0), 160),
        r(99, (0.0, 0.0), (18.0, 8.0), 200),
    ];
    let layers = vec![
        layer(10, "a", 1, true),
        layer(11, "b", 1, true),
        layer(12, "c", 0, true),
        layer(10, "a2", -5, true),
    ];
    let mut scene = Scene::new(ModuleId(0), "tie");
    scene.layers = layers;
    for item in items {
        scene.push(item);
    }
    // The same items in a given order on one layer.
    let flat = |order: [usize; 5]| {
        let mut flat = Scene::new(ModuleId(0), "flat");
        flat.layers = vec![layer(10, "a", 0, true)];
        for i in order {
            let item = &scene.items[i];
            flat.push(SceneItem {
                layer: LayerId(10),
                ..item.clone()
            });
        }
        flat
    };
    assert_eq!(minimap(&scene), minimap(&flat([2, 4, 0, 1, 3])));
    // By layer instead, A2 would sit under B1.
    assert_ne!(minimap(&scene), minimap(&flat([2, 4, 0, 3, 1])));
}

/// Every value of attribute `name` in document order.
fn attrs<'a>(svg: &'a str, name: &str) -> Vec<&'a str> {
    let key = format!(r#" {name}=""#);
    let values = svg.split(key.as_str()).skip(1);
    values.map(|s| &s[..s.find('"').unwrap()]).collect()
}

#[test]
fn svg_streams_visible_layers_in_z_order_with_their_items_in_scene_order() {
    let mut scene = Scene::new(ModuleId(0), "svg");
    scene.layers = vec![
        layer(20, "Top", 5, true),
        layer(21, "Bottom", -1, true),
        layer(22, "Empty", 2, true),
        layer(23, "Hidden", 0, false),
        layer(24, "Tied", 5, true),
    ];
    let ink = Rgba::rgb(200, 210, 220);
    for (l, x) in [
        (20, 0.0),
        (21, 10.0),
        (20, 20.0),
        (23, 30.0),
        (24, 40.0),
        (21, 50.0),
    ] {
        scene.push(rect(LayerId(l), p(x, 0.0), p(x + 4.0, 2.0), ink, None));
    }
    for theme in [SvgTheme::Dark, SvgTheme::Plotter] {
        let svg = export_svg(&scene, theme);
        let groups: Vec<&str> = (svg.split(r#"<g id="layer-"#).skip(1))
            .map(|s| &s[..s.find('"').unwrap()])
            .collect();
        assert_eq!(groups, ["bottom", "empty", "top", "tied"], "{theme:?}");
        assert!(
            svg.contains("<g id=\"layer-empty\">\n  </g>\n"),
            "{theme:?}"
        );
        // The background, then Bottom's, Top's and Tied's rects (cell centres).
        let xs = attrs(&svg, "x");
        assert_eq!(
            xs[..6],
            ["-20.0", "105.0", "505.0", "5.0", "205.0", "405.0"],
            "{theme:?}"
        );
    }
}

#[test]
fn svg_past_the_display_limit_states_a_smaller_size_only() {
    let ink = Rgba::rgb(200, 210, 220);
    let mut scene = Scene::new(ModuleId(0), "wide");
    scene.push(rect(
        LayerId::BLOCKS,
        p(0.0, 0.0),
        p(999_996.0, 99_996.0),
        ink,
        None,
    ));
    let svg = export_svg(&scene, SvgTheme::Dark);
    let head = svg.lines().next().unwrap();
    // 1,000,000 × 100,000 world units with the margin: 10,000,000 × 2,000,000 px.
    assert!(
        head.contains(r#"viewBox="-20.0 -40.0 10000000.0 2000000.0""#),
        "{head}"
    );
    assert!(
        head.contains(r#" width="8388607.0" height="1677721.4""#),
        "{head}"
    );
    let background = svg.lines().nth(1).unwrap();
    assert!(
        background.contains(r#"width="10000000.0" height="2000000.0""#),
        "{background}"
    );

    let small = export_svg(&schematic(0.0), SvgTheme::Dark);
    let head = small.lines().next().unwrap();
    let (w, h) = (attrs(head, "width")[0], attrs(head, "height")[0]);
    assert!(
        head.contains(&format!(r#" {w} {h}" width="{w}" height="{h}""#)),
        "{head}"
    );
}

const PROBE_CHILD: &str = "SILILAND_F4_PROBE_CHILD";

/// The child of [`surface_args_off_a_terminal_read_the_environment_alone`],
/// run with redirected stdio; a plain test run passes straight through.
#[test]
fn probe_child() {
    if std::env::var_os(PROBE_CHILD).is_none() {
        return;
    }
    let in_tmux = sililand::render::TerminalEnv::from_env().in_mux;
    use SurfaceArg::{Auto, Braille, HalfBlock, Kitty, Sixel};
    for arg in [Auto, SurfaceArg::Box, Braille, HalfBlock, Kitty, Sixel] {
        let caps = TerminalCaps::for_surface(arg);
        let text_only = !caps.kitty && !caps.sixel && caps.picker.is_none();
        assert!(text_only && caps.in_tmux == in_tmux, "{arg:?}: {caps:?}");
        match resolve_surface(arg, &caps) {
            Err(e) => {
                assert!(matches!(arg, Kitty | Sixel) && e.to_string().contains("--surface box"))
            }
            Ok(s) => assert!(!matches!(arg, Kitty | Sixel) && s.kind() != SurfaceKind::Kitty),
        }
    }
    println!("probe child ok");
}

#[test]
fn surface_args_off_a_terminal_read_the_environment_alone() {
    for tmux in [Some("/tmp/tmux-1000/default,1,0"), None] {
        let mut child = Command::new(std::env::current_exe().unwrap());
        child.args(["--exact", "probe_child", "--nocapture", "--test-threads=1"]);
        child.env(PROBE_CHILD, "1").stdin(Stdio::null());
        match tmux {
            Some(v) => child.env("TMUX", v),
            None => child.env_remove("TMUX"),
        };
        let out = child.output().unwrap();
        let (stdout, stderr) = (
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        );
        assert!(
            out.status.success() && stdout.contains("probe child ok"),
            "TMUX {tmux:?}: {stdout}{stderr}"
        );
    }
}
