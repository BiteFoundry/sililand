use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use sililand::export::svg::{SvgTheme, export_svg};
use sililand::ir::{DesignRef, InstanceId, ModuleId, NetId};
use sililand::render::box_tui::render_box;
use sililand::scene::{
    Anchor, Camera, LayerId, MarkerKind, Point, Primitive, Rgba, Scene, SceneItem,
};

const BLOCK: Rgba = Rgba::rgb(120, 190, 255);
const BUS: Rgba = Rgba::rgb(250, 200, 90);
const WIRE: Rgba = Rgba::rgb(140, 220, 160);
const PORT: Rgba = Rgba::rgb(240, 140, 210);
const TEXT: Rgba = Rgba::rgb(230, 235, 245);

const U_DEC: DesignRef = DesignRef::Instance(ModuleId(0), InstanceId(0));
const U_ALU: DesignRef = DesignRef::Instance(ModuleId(0), InstanceId(1));
const DATA: DesignRef = DesignRef::Net(ModuleId(0), NetId(0));
const CTRL: DesignRef = DesignRef::Net(ModuleId(0), NetId(1));

fn p(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

fn item(layer: LayerId, design_ref: Option<DesignRef>, primitive: Primitive) -> SceneItem {
    SceneItem {
        layer,
        design_ref,
        primitive,
    }
}

fn block(
    min: Point,
    max: Point,
    double_border: bool,
    fill: Option<Rgba>,
    r: DesignRef,
) -> SceneItem {
    item(
        LayerId::BLOCKS,
        Some(r),
        Primitive::Rect {
            min,
            max,
            fill,
            stroke: BLOCK,
            double_border,
        },
    )
}

fn wire(points: &[Point], is_bus: bool, r: Option<DesignRef>) -> SceneItem {
    let (layer, stroke) = if is_bus {
        (LayerId::BUSES, BUS)
    } else {
        (LayerId::WIRES, WIRE)
    };
    item(
        layer,
        r,
        Primitive::Polyline {
            points: points.to_vec(),
            is_bus,
            stroke,
        },
    )
}

fn marker(pos: Point, kind: MarkerKind, r: Option<DesignRef>) -> SceneItem {
    item(
        LayerId::PORTS,
        r,
        Primitive::Marker {
            pos,
            kind,
            color: PORT,
        },
    )
}

fn label(pos: Point, text: &str, anchor: Anchor, r: Option<DesignRef>) -> SceneItem {
    item(
        LayerId::LABELS,
        r,
        Primitive::Label {
            pos,
            text: text.into(),
            anchor,
            color: TEXT,
        },
    )
}

/// Two blocks joined by a bus, plus a 1-bit net with a branch and junction.
fn fixture() -> Scene {
    let mut scene = Scene::new(ModuleId(0), "top");
    scene.push(block(p(1.0, 1.0), p(11.0, 5.0), false, None, U_DEC));
    scene.push(block(
        p(22.0, 1.0),
        p(32.0, 5.0),
        true,
        Some(Rgba::rgb(20, 30, 45)),
        U_ALU,
    ));
    scene.push(wire(&[p(11.0, 3.0), p(22.0, 3.0)], true, Some(DATA)));
    scene.push(wire(
        &[p(6.0, 5.0), p(6.0, 8.0), p(27.0, 8.0), p(27.0, 5.0)],
        false,
        Some(CTRL),
    ));
    scene.push(wire(&[p(16.0, 8.0), p(16.0, 10.0)], false, Some(CTRL)));
    scene.push(marker(p(16.0, 8.0), MarkerKind::Junction, Some(CTRL)));
    scene.push(marker(p(21.0, 3.0), MarkerKind::ArrowRight, Some(DATA)));
    scene.push(label(p(6.0, 3.0), "u_dec", Anchor::Center, Some(U_DEC)));
    scene.push(label(p(27.0, 3.0), "u_alu", Anchor::Center, Some(U_ALU)));
    scene.push(label(
        p(17.0, 2.0),
        "data[31:0]",
        Anchor::Center,
        Some(DATA),
    ));
    scene
}

fn render(scene: &Scene, camera: Camera, highlight: Option<DesignRef>, w: u16, h: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
    terminal
        .draw(|frame| render_box(scene, &camera, highlight, frame.area(), frame.buffer_mut()))
        .unwrap();
    terminal.backend().buffer().clone()
}

fn rows(buf: &Buffer) -> Vec<String> {
    let area = buf.area;
    (area.top()..area.bottom())
        .map(|y| {
            (area.left()..area.right())
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect()
}

#[test]
fn box_render_snapshot() {
    let buf = render(&fixture(), Camera::default(), None, 36, 12);
    let expected = [
        "",
        " ┌─────────┐          ╔═════════╗",
        " │         │data[31:0]║         ║",
        " │  u_dec  ══════════▶═  u_alu  ║",
        " │         │          ║         ║",
        " └────│────┘          ╚════│════╝",
        "      │                    │",
        "      │                    │",
        "      └─────────●──────────┘",
        "                │",
        "                │",
        "",
    ];
    assert_eq!(rows(&buf), expected);
}

#[test]
fn wire_glyphs_merge_into_corners_tees_and_crossings() {
    let mut scene = Scene::new(ModuleId(0), "merge");
    // 1-bit: crossing, tee, corner.
    scene.push(wire(&[p(0.0, 2.0), p(8.0, 2.0)], false, None));
    scene.push(wire(&[p(4.0, 0.0), p(4.0, 4.0)], false, None));
    scene.push(wire(&[p(6.0, 2.0), p(6.0, 4.0)], false, None));
    scene.push(wire(
        &[p(10.0, 0.0), p(12.0, 0.0), p(12.0, 2.0)],
        false,
        None,
    ));
    // Bus: crossing, tee, corner.
    scene.push(wire(&[p(0.0, 6.0), p(8.0, 6.0)], true, None));
    scene.push(wire(&[p(6.0, 5.0), p(6.0, 7.0)], true, None));
    scene.push(wire(&[p(4.0, 6.0), p(4.0, 8.0)], true, None));
    scene.push(wire(
        &[p(14.0, 0.0), p(16.0, 0.0), p(16.0, 2.0)],
        true,
        None,
    ));
    // Bus meets 1-bit wire: the bus keeps its double stroke on its own axis.
    scene.push(wire(&[p(2.0, 5.0), p(2.0, 7.0)], false, None));
    scene.push(wire(&[p(10.0, 4.0), p(14.0, 4.0)], false, None));
    scene.push(wire(&[p(12.0, 3.0), p(12.0, 5.0)], true, None));
    scene.push(wire(&[p(8.0, 6.0), p(8.0, 8.0)], false, None));

    let buf = render(&scene, Camera::default(), None, 20, 10);
    let at = |x: u16, y: u16| buf[(x, y)].symbol().to_string();
    assert_eq!(at(1, 2), "─");
    assert_eq!(at(4, 1), "│");
    assert_eq!(at(4, 2), "┼");
    assert_eq!(at(6, 2), "┬");
    assert_eq!(at(12, 0), "┐");
    assert_eq!(at(1, 6), "═");
    assert_eq!(at(6, 6), "╬");
    assert_eq!(at(4, 6), "╦");
    assert_eq!(at(16, 0), "╗");
    assert_eq!(at(16, 1), "║");
    assert_eq!(at(2, 6), "╪");
    assert_eq!(at(12, 4), "╫");
    assert_eq!(at(8, 6), "╕");
}

#[test]
fn markers_use_their_glyphs() {
    let mut scene = Scene::new(ModuleId(0), "markers");
    let kinds = [
        (MarkerKind::Junction, "●"),
        (MarkerKind::ArrowRight, "▶"),
        (MarkerKind::ArrowLeft, "◀"),
        (MarkerKind::PortIn, "▷"),
        (MarkerKind::PortOut, "▶"),
        (MarkerKind::PortInOut, "◆"),
    ];
    for (i, (kind, _)) in kinds.iter().enumerate() {
        scene.push(marker(p(i as f64 * 2.0, 0.0), *kind, None));
    }
    let buf = render(&scene, Camera::default(), None, 12, 1);
    for (i, (_, glyph)) in kinds.iter().enumerate() {
        assert_eq!(buf[(i as u16 * 2, 0)].symbol(), *glyph);
    }
}

#[test]
fn labels_follow_anchor_and_clip_multibyte_text_to_area() {
    let mut scene = Scene::new(ModuleId(0), "labels");
    scene.push(label(p(5.0, 0.0), "left", Anchor::Left, None));
    scene.push(label(p(5.0, 1.0), "mid", Anchor::Center, None));
    scene.push(label(p(5.0, 2.0), "right", Anchor::Right, None));
    scene.push(label(p(6.0, 3.0), "ünï→code", Anchor::Left, None));
    scene.push(label(p(-2.0, 4.0), "abcdef", Anchor::Left, None));
    let buf = render(&scene, Camera::default(), None, 10, 5);
    assert_eq!(
        rows(&buf),
        ["     left", "    mid", "right", "      ünï→", "cdef"]
    );
}

#[test]
fn pan_and_zoom_follow_the_camera() {
    let scene = fixture();
    let panned = Camera {
        offset_x: 4.0,
        offset_y: 0.0,
        zoom: 1.0,
    };
    let buf = render(&scene, panned, None, 36, 12);
    assert_eq!(rows(&buf)[1], "───────┐          ╔═════════╗");

    let zoomed = Camera {
        offset_x: 0.0,
        offset_y: 0.0,
        zoom: 2.0,
    };
    let buf = render(&scene, zoomed, None, 40, 24);
    assert_eq!(buf[(2, 2)].symbol(), "┌");
    assert_eq!(buf[(22, 2)].symbol(), "┐");
    assert_eq!(buf[(22, 10)].symbol(), "┘");
    assert_eq!(buf[(23, 6)].symbol(), "═");
    // The right block starts at x = 44, outside the 40-column view.
    assert!(rows(&buf).iter().all(|r| !r.contains('╔')));
}

#[test]
fn drawing_stays_inside_the_target_area() {
    let scene = fixture();
    let area = Rect::new(3, 2, 10, 5);
    let mut buf = Buffer::empty(Rect::new(0, 0, 30, 12));
    render_box(&scene, &Camera::default(), None, area, &mut buf);
    assert_eq!(buf[(4, 3)].symbol(), "┌");
    assert_eq!(buf[(4, 6)].symbol(), "│");
    for y in 0..12 {
        for x in 0..30 {
            if !area.contains((x, y).into()) {
                assert_eq!(
                    buf[(x, y)].symbol(),
                    " ",
                    "drawn outside area at ({x}, {y})"
                );
            }
        }
    }
}

#[test]
fn hidden_layers_are_not_drawn() {
    let mut scene = fixture();
    scene.toggle_layer(LayerId::BUSES.index());
    let buf = render(&scene, Camera::default(), None, 36, 12);
    let rows = rows(&buf);
    assert_eq!(rows[3], " │  u_dec  │         ▶║  u_alu  ║");
    assert!(rows[1].contains('┌'));
}

#[test]
fn highlight_brightens_the_target_and_dims_the_rest() {
    let scene = fixture();
    let normal = render(&scene, Camera::default(), None, 36, 12);
    let lit = render(&scene, Camera::default(), Some(DATA), 36, 12);

    let bus = (14, 3);
    assert_eq!(normal[bus].fg, Color::Rgb(BUS.r, BUS.g, BUS.b));
    assert!(lit[bus].modifier.contains(Modifier::BOLD));
    assert_ne!(lit[bus].fg, normal[bus].fg);

    let border = (1, 1);
    assert_eq!(normal[border].fg, Color::Rgb(BLOCK.r, BLOCK.g, BLOCK.b));
    let (Color::Rgb(r, g, b), Color::Rgb(nr, ng, nb)) = (lit[border].fg, normal[border].fg) else {
        panic!("expected RGB colours");
    };
    assert!(r < nr && g < ng && b < nb);
    assert!(!lit[border].modifier.contains(Modifier::BOLD));
    assert!(!normal[bus].modifier.contains(Modifier::BOLD));
}

/// Minimal XML well-formedness check: every element closes in order.
fn assert_balanced_xml(svg: &str) {
    let mut stack: Vec<&str> = Vec::new();
    let mut rest = svg;
    while let Some(start) = rest.find('<') {
        let end = rest[start..].find('>').expect("unterminated tag") + start;
        let tag = &rest[start + 1..end];
        if let Some(name) = tag.strip_prefix('/') {
            assert_eq!(stack.pop(), Some(name), "mismatched </{name}>");
        } else if !tag.ends_with('/') {
            stack.push(tag.split_whitespace().next().unwrap());
        }
        let text = &rest[..start];
        assert!(!text.contains('<') && !text.contains('>'));
        rest = &rest[end + 1..];
    }
    assert!(stack.is_empty(), "unclosed elements: {stack:?}");
}

#[test]
fn svg_snapshot_of_a_small_scene() {
    let mut scene = Scene::new(ModuleId(0), "tiny");
    scene.push(block(p(0.0, 0.0), p(4.0, 2.0), false, None, U_DEC));
    scene.push(label(p(2.0, 1.0), "u0", Anchor::Center, Some(U_DEC)));
    let svg = export_svg(&scene, SvgTheme::Dark);
    let expected = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="-20.0 -40.0 80.0 120.0" width="80.0" height="120.0" font-family="monospace" font-size="16">
  <rect x="-20.0" y="-40.0" width="80.0" height="120.0" fill="#11151c"/>
  <g id="layer-blocks">
    <rect x="5.0" y="10.0" width="40.0" height="40.0" fill="none" stroke="#78beff" stroke-width="1.5"/>
  </g>
  <g id="layer-buses">
  </g>
  <g id="layer-wires">
  </g>
  <g id="layer-ports">
  </g>
  <g id="layer-labels">
    <text x="20.0" y="35.0" text-anchor="middle" fill="#e6ebf5">u0</text>
  </g>
</svg>
"##;
    assert_eq!(svg, expected);
    assert_balanced_xml(&svg);
}

#[test]
fn svg_themes_set_root_and_background() {
    let scene = fixture();
    for (theme, background) in [(SvgTheme::Dark, "#11151c"), (SvgTheme::Light, "#ffffff")] {
        let svg = export_svg(&scene, theme);
        assert!(svg.starts_with(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox=""#));
        assert!(svg.contains(&format!(r#"fill="{background}"/>"#)));
        assert!(svg.ends_with("</svg>\n"));
        assert_balanced_xml(&svg);
    }
    let light = export_svg(&scene, SvgTheme::Light);
    // Light theme darkens strokes and text so they read on white.
    assert!(light.contains(r##"stroke="#3c5f7f""##));
    assert!(!light.contains("#78beff"));
}

#[test]
fn svg_groups_visible_layers_in_z_order() {
    let mut scene = fixture();
    let svg = export_svg(&scene, SvgTheme::Dark);
    let pos = |svg: &str, name: &str| svg.find(&format!(r#"<g id="layer-{name}">"#)).unwrap();
    let order: Vec<usize> = ["blocks", "buses", "wires", "ports", "labels"]
        .iter()
        .map(|n| pos(&svg, n))
        .collect();
    assert!(order.windows(2).all(|w| w[0] < w[1]));

    scene.layers[0].z_order = 100;
    scene.toggle_layer(LayerId::WIRES.index());
    let svg = export_svg(&scene, SvgTheme::Dark);
    assert!(pos(&svg, "labels") < pos(&svg, "blocks"));
    assert!(!svg.contains("layer-wires"));
    assert!(!svg.contains(r#"stroke-width="1.2""#));
}

#[test]
fn svg_draws_each_primitive_kind() {
    let svg = export_svg(&fixture(), SvgTheme::Dark);
    assert!(svg.contains(r#"stroke-width="2.5""#), "bus stroke");
    assert!(svg.contains(r#"stroke-width="1.2""#), "wire stroke");
    assert!(
        svg.contains(r#"<circle cx="165.0" cy="170.0" r="3.5""#),
        "junction"
    );
    assert!(svg.contains("<polygon points="), "arrow");
    assert!(svg.contains(">data[31:0]</text>"));
    // The double-bordered block draws an outer and an inner rect.
    let blocks = &svg[svg.find("layer-blocks").unwrap()..svg.find("layer-buses").unwrap()];
    assert_eq!(blocks.matches("<rect").count(), 3);
    assert!(blocks.contains(r##"fill="#141e2d""##));
}

#[test]
fn svg_escapes_label_text() {
    let mut scene = Scene::new(ModuleId(0), "esc");
    scene.push(label(p(0.0, 0.0), r#"a<b & "c" 'd'>"#, Anchor::Left, None));
    let svg = export_svg(&scene, SvgTheme::Dark);
    assert!(svg.contains(">a&lt;b &amp; &quot;c&quot; &apos;d&apos;&gt;</text>"));
    assert_balanced_xml(&svg);
}

#[test]
fn svg_output_is_deterministic() {
    let scene = fixture();
    let first = export_svg(&scene, SvgTheme::Dark);
    assert_eq!(first, export_svg(&scene.clone(), SvgTheme::Dark));
    assert_eq!(
        export_svg(&scene, SvgTheme::Light),
        export_svg(&scene, SvgTheme::Light)
    );
}

#[test]
fn svg_of_an_empty_scene_is_a_padded_background() {
    let svg = export_svg(&Scene::new(ModuleId(0), "empty"), SvgTheme::Dark);
    assert!(svg.contains(r#"viewBox="-20.0 -40.0 40.0 80.0""#));
    assert!(svg.contains(r#"<g id="layer-blocks">"#));
    for tag in ["<polyline", "<text", "<circle", "<polygon"] {
        assert!(!svg.contains(tag));
    }
    assert_eq!(svg.matches("<rect").count(), 1);
    assert_balanced_xml(&svg);
}
