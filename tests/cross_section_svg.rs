//! Phase D2: the cross-section as a standalone SVG, from the Lab 8 ICC2 DEF
//! and from hand-built sections.

use sililand::export::cross_section::{export_cross_section_svg, write_cross_section_svg};
use sililand::export::svg::SvgTheme;
use sililand::lab::{LessonPayload, load_lesson};
use sililand::phys::{
    CrossSection, CrossSpan, DrcReport, PhysicalLayout, StackLayer, StackRole, chip_to_world,
};
use sililand::scene::{LayerId, Point, Rgba};

const THEMES: [SvgTheme; 3] = [SvgTheme::Dark, SvgTheme::Light, SvgTheme::Plotter];

/// The Lab 8 layout (`alu_icc2.def` on its LEF and tech file) and its DRC report.
fn lab8() -> (PhysicalLayout, DrcReport) {
    let lesson = load_lesson(8).unwrap();
    let LessonPayload::Layout { phys, .. } = lesson.payload else {
        panic!("lesson 8 is a layout");
    };
    (*phys, lesson.options.drc.unwrap())
}

/// The Lab 8 cut line, given in chip coordinates.
fn lab8_cut(phys: &PhysicalLayout, drc: &DrcReport) -> CrossSection {
    let (a, b) = (Point::new(56.0, 14.125), Point::new(32.0, 40.375));
    phys.slice_cross_section(chip_to_world(a), chip_to_world(b), None, None, Some(drc))
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

fn layer_id(phys: &PhysicalLayout, name: &str) -> u32 {
    (phys.layers.iter().find(|l| l.name == name))
        .unwrap_or_else(|| panic!("no layer {name}"))
        .id
        .0
}

/// Every `fill` but the paper's is `none`.
#[track_caller]
fn plotter_strokes_only(svg: &str) {
    assert_eq!(svg.matches(r##"fill="#ffffff""##).count(), 1, "{svg}");
    assert_eq!(
        svg.matches("fill=\"").count(),
        svg.matches(r#"fill="none""#).count() + 1,
        "{svg}"
    );
    assert!(!svg.contains("fill-opacity"));
}

#[test]
fn cross_section_svg_lab8_cut_line_in_every_theme() {
    let (mut phys, drc) = lab8();
    phys.layers = phys
        .filter_layers(&names(&["met1", "VIA", "met2"]))
        .unwrap();
    let section = lab8_cut(&phys, &drc);
    assert!(
        (section.length_um - 35.57).abs() < 0.01,
        "{}",
        section.length_um
    );
    let ids: Vec<u32> = section.stack.iter().map(|s| s.id.0).collect();
    let (met1, via, met2) = (
        layer_id(&phys, "met1"),
        layer_id(&phys, "via"),
        layer_id(&phys, "met2"),
    );
    assert_eq!(ids, [met1, via, met2]);

    for theme in THEMES {
        let svg = export_cross_section_svg(&section, theme, true);
        assert!(svg.starts_with("<svg ") && svg.ends_with("</svg>\n"));
        assert!(svg.contains(r#"width="920.0" height="192.0""#), "{svg}");
        assert!(svg.contains("Cross-Section (56.00, "));
        assert!(svg.contains("L=35.57 µm"));
        for id in [met1, via, met2] {
            assert_eq!(
                svg.matches(&format!(r#"<g id="layer-phys-{id}">"#)).count(),
                1
            );
        }
        assert!(
            svg.matches("<rect").count() > 6,
            "material on the line: {svg}"
        );
        // One via on the line joins met1 to met2; one DRC box crosses it.
        assert_eq!(plugs(&svg).len(), 1, "{svg}");
        assert_eq!(svg.matches(r#"<g id="layer-drc">"#).count(), 1);
        assert_eq!(svg.matches(">!DRC</text>").count(), 1);
        let mut streamed = Vec::new();
        write_cross_section_svg(&section, theme, true, &mut streamed).unwrap();
        assert_eq!(String::from_utf8(streamed).unwrap(), svg);
        match theme {
            SvgTheme::Dark => assert!(svg.contains(r##"fill="#11151c""##)),
            SvgTheme::Light => assert!(svg.contains(r##"fill="#ffffff""##)),
            SvgTheme::Plotter => plotter_strokes_only(&svg),
        }
    }

    // met2 hidden: no group, and the vias stop short of it.
    phys.layers = phys.filter_layers(&names(&["met1", "via"])).unwrap();
    let hidden = lab8_cut(&phys, &drc);
    let svg = export_cross_section_svg(&hidden, SvgTheme::Dark, true);
    assert!(!svg.contains(&format!("layer-phys-{met2}")));
    assert!(svg.contains(&format!("layer-phys-{via}")));
    assert!(!svg.contains(r#"height="42.0""#));
    assert!(svg.contains(r#"height="164.0""#));
}

#[test]
fn cross_section_svg_filter_layers_matches_export_scene() {
    let (phys, _) = lab8();
    let err = phys.filter_layers(&names(&["met1", "foo"])).unwrap_err();
    assert!(
        err.to_string()
            .starts_with("unknown layer(s): foo; available layers: ")
    );
    assert_eq!(
        (phys.export_scene(Some(&names(&["met1", "foo"]))))
            .unwrap_err()
            .to_string(),
        err.to_string()
    );
    // `None` keeps the layers as they are; an empty list hides them all.
    assert_eq!(phys.export_scene(None).unwrap().layers, phys.layers);
    assert!(phys.filter_layers(&[]).unwrap().iter().all(|l| !l.visible));
    let met2 = phys.filter_layers(&names(&["MET2"])).unwrap();
    assert_eq!(
        phys.export_scene(Some(&names(&["MET2"]))).unwrap().layers,
        met2
    );
    assert!(met2.iter().all(|l| l.visible == (l.name == "met2")));
}

fn stack_layer(id: u32, short: &str, role: StackRole) -> StackLayer {
    StackLayer {
        id: LayerId(id),
        name: short.into(),
        short: short.into(),
        z_order: id as i32,
        color: Rgba::rgb(0x40, 0x80, 0xc0),
        role,
        connects_below: None,
        connects_above: None,
    }
}

fn span(layer: u32, t0: f64, t1: f64) -> CrossSpan {
    CrossSpan {
        layer: LayerId(layer),
        t0,
        t1,
        ref_id: None,
        design_ref: None,
    }
}

fn section(stack: Vec<StackLayer>, spans: Vec<Vec<CrossSpan>>, drc: &[(f64, f64)]) -> CrossSection {
    CrossSection {
        a: Point::new(0.0, 0.0),
        b: Point::new(10.0, 0.0),
        length_um: 10.0,
        stack,
        spans_by_layer: spans,
        drc_spans: drc.to_vec(),
    }
}

/// M1, a via joining it to M2, and M2, with their spans.
fn via_stack(m1: &[(f64, f64)], via: &[(f64, f64)], m2: &[(f64, f64)]) -> CrossSection {
    let mut cut = stack_layer(102, "V1", StackRole::Cut);
    cut.connects_below = Some(LayerId(101));
    cut.connects_above = Some(LayerId(103));
    let row = |id, s: &[(f64, f64)]| s.iter().map(|&(a, b)| span(id, a, b)).collect();
    section(
        vec![
            stack_layer(101, "M1", StackRole::Metal),
            cut,
            stack_layer(103, "M2", StackRole::Metal),
        ],
        vec![row(101, m1), row(102, via), row(103, m2)],
        &[],
    )
}

fn plugs(svg: &str) -> Vec<&str> {
    (svg.lines())
        .filter(|l| l.contains(r#"height="42.0""#))
        .collect()
}

#[test]
fn cross_section_svg_plugs_only_where_three_ranges_meet() {
    let s = via_stack(
        &[(0.1, 0.35), (0.55, 0.8)],
        &[(0.1, 0.9)],
        &[(0.2, 0.4), (0.6, 0.95)],
    );
    for theme in THEMES {
        let svg = export_cross_section_svg(&s, theme, false);
        let got = plugs(&svg);
        assert_eq!(got.len(), 2, "{svg}");
        assert!(got[0].contains(r#"<rect x="248.0" y="65.0" width="120.0" height="42.0""#));
        assert!(got[1].contains(r#"<rect x="568.0" y="65.0" width="160.0" height="42.0""#));
        if theme == SvgTheme::Plotter {
            plotter_strokes_only(&svg);
        }
    }
    // M1 and M2 each under the via, but never at the same place.
    let apart = via_stack(&[(0.1, 0.45)], &[(0.1, 0.9)], &[(0.55, 0.9)]);
    assert!(plugs(&export_cross_section_svg(&apart, SvgTheme::Dark, false)).is_empty());
    // Owners overlapping on one layer still make one plug.
    let owners = via_stack(&[(0.1, 0.3), (0.2, 0.5)], &[(0.0, 1.0)], &[(0.0, 1.0)]);
    let svg = export_cross_section_svg(&owners, SvgTheme::Dark, false);
    assert_eq!(plugs(&svg).len(), 1);
    assert!(plugs(&svg)[0].contains(r#"x="168.0" y="65.0" width="320.0""#));
}

#[test]
fn cross_section_svg_clamps_the_right_end_and_sizes_an_empty_stack() {
    let s = section(
        vec![stack_layer(101, "M1", StackRole::Metal)],
        vec![vec![span(101, 1.0, 1.0), span(101, 0.0, 0.0)]],
        &[],
    );
    let svg = export_cross_section_svg(&s, SvgTheme::Dark, false);
    assert!(svg.contains(r#"<rect x="887.0" y="51.0" width="1.0" height="14.0""#));
    assert!(svg.contains(r#"<rect x="88.0" y="51.0" width="1.0" height="14.0""#));

    let empty = section(Vec::new(), Vec::new(), &[]);
    let svg = export_cross_section_svg(&empty, SvgTheme::Light, true);
    assert!(svg.contains(r#"viewBox="0 0 920.0 108.0" width="920.0" height="108.0""#));
    assert!(!svg.contains("layer-phys-"));
}

#[test]
fn cross_section_svg_drc_band_on_off_and_none() {
    let stack = || vec![stack_layer(101, "M1", StackRole::Metal)];
    let with = section(stack(), vec![vec![span(101, 0.0, 1.0)]], &[(0.25, 0.5)]);
    let svg = export_cross_section_svg(&with, SvgTheme::Dark, true);
    assert_eq!(svg.matches(r#"<g id="layer-drc">"#).count(), 1);
    assert!(svg.contains(
        r##"<rect x="288.0" y="44.0" width="200.0" height="52.0" fill="#ef4444" fill-opacity="0.22""##
    ));
    assert!(svg.contains(">!DRC</text>"));

    let plot = export_cross_section_svg(&with, SvgTheme::Plotter, true);
    assert!(plot.contains(r#"<g id="layer-drc">"#));
    assert!(plot.contains(r#"stroke-dasharray="4 3""#));
    plotter_strokes_only(&plot);

    let off = export_cross_section_svg(&with, SvgTheme::Dark, false);
    assert!(!off.contains("layer-drc") && !off.contains("!DRC"));
    let none = section(stack(), vec![Vec::new()], &[]);
    let svg = export_cross_section_svg(&none, SvgTheme::Dark, true);
    assert!(!svg.contains("layer-drc") && !svg.contains("!DRC"));
}

#[test]
fn cross_section_svg_group_ids_are_unique_and_labels_escaped() {
    let s = section(
        vec![
            stack_layer(101, "M1", StackRole::Metal),
            stack_layer(205, "M1", StackRole::Metal),
            stack_layer(300, "<>&\"'", StackRole::Metal),
        ],
        vec![Vec::new(), Vec::new(), Vec::new()],
        &[],
    );
    let svg = export_cross_section_svg(&s, SvgTheme::Dark, false);
    assert_eq!(svg.matches(r#"<g id="layer-phys-"#).count(), 3);
    for id in [101, 205, 300] {
        assert_eq!(svg.matches(&format!(r#"id="layer-phys-{id}""#)).count(), 1);
    }
    assert_eq!(svg.matches(">M1</text>").count(), 2);
    assert!(svg.contains(">&lt;&gt;&amp;&quot;&apos;</text>"));
    assert!(!svg.contains("<>&\"'"));
}
