//! Track S3-B: the streaming SPEF parser and the `ParasiticRC` heatmap overlay
//! on schematic, physical layout (DEF) and Split scenes.

use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};

use sililand::export::svg::{SvgTheme, export_svg};
use sililand::ir::{Design, DesignRef, ModuleId};
use sililand::phys::spef::{
    SpefSummary, apply_layout_rc_overlay, apply_schematic_rc_overlay, parse_spef, rc_heat_color,
    strip_rc_overlay,
};
use sililand::phys::{CrossProbeMap, PdkPreset, PhysicalLayout, load_def, load_lef, load_spef};
use sililand::scene::{Layer, LayerId, Point, Primitive, Rgba, Scene, SceneItem};
use sililand::schematic::layout_module;
use sililand::verilog::{ParseOptions, parse_verilog};

const HOT: Rgba = Rgba::rgb(255, 72, 66);
const COOL: Rgba = Rgba::rgb(82, 156, 255);

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(rel)
}

fn alu() -> SpefSummary {
    load_spef(&fixture("synopsys/alu.spef")).unwrap()
}

fn spef(text: &str) -> SpefSummary {
    parse_spef(text.as_bytes()).unwrap()
}

fn spef_err(text: &str) -> String {
    format!("{:#}", parse_spef(text.as_bytes()).unwrap_err())
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * b.abs().max(1.0)
}

/// `(cap fF, res Ω, elmore ps)` of `name`.
fn rc_of(s: &SpefSummary, name: &str) -> (f64, f64, f64) {
    let n = s.lookup(name).unwrap_or_else(|| panic!("no net {name}"));
    (n.total_cap_ff, n.total_res_ohm, n.elmore_ps)
}

fn hier() -> Design {
    let opts = ParseOptions {
        paths: vec![fixture("verilog/02_alu_hier.v")],
        ..Default::default()
    };
    parse_verilog(&opts).unwrap()
}

fn top(d: &Design) -> ModuleId {
    d.primary_top().unwrap()
}

fn module(d: &Design, name: &str) -> ModuleId {
    d.modules.iter().find(|m| m.name == name).unwrap().id
}

fn lef() -> sililand::phys::LefLibrary {
    load_lef(&[fixture("layout/alu_sky130.lef")]).unwrap()
}

fn def() -> PhysicalLayout {
    load_def(
        &fixture("layout/alu_sky130.def"),
        Some(&lef()),
        PdkPreset::Sky130,
    )
    .unwrap()
}

fn rc(scene: &Scene) -> Vec<&SceneItem> {
    scene
        .items
        .iter()
        .filter(|i| i.layer == LayerId::PARASITIC_RC)
        .collect()
}

fn rc_layer(scene: &Scene) -> &Layer {
    let mut layers = scene
        .layers
        .iter()
        .filter(|l| l.id == LayerId::PARASITIC_RC);
    let layer = layers.next().expect("a ParasiticRC layer");
    assert!(layers.next().is_none(), "one ParasiticRC layer");
    layer
}

fn stroke(p: &Primitive) -> Rgba {
    match p {
        Primitive::Rect { stroke, .. }
        | Primitive::Polygon { stroke, .. }
        | Primitive::Polyline { stroke, .. } => *stroke,
        other => panic!("unexpected RC primitive {other:?}"),
    }
}

/// Points of a line or shape, to pair an RC copy with its source.
fn shape(p: &Primitive) -> Option<Vec<Point>> {
    match p {
        Primitive::Rect { min, max, .. } => Some(vec![*min, *max]),
        Primitive::Polygon { points, .. } | Primitive::Polyline { points, .. } => {
            Some(points.clone())
        }
        _ => None,
    }
}

/// Heat colours of the RC copies of the items `source` picks.
fn rc_colors(scene: &Scene, source: impl Fn(&SceneItem) -> bool) -> Vec<Rgba> {
    let shapes: Vec<Vec<Point>> = scene
        .items
        .iter()
        .filter(|i| i.layer != LayerId::PARASITIC_RC && source(i))
        .filter_map(|i| shape(&i.primitive))
        .collect();
    assert!(!shapes.is_empty(), "the source items exist");
    rc(scene)
        .into_iter()
        .filter(|i| shape(&i.primitive).is_some_and(|s| shapes.contains(&s)))
        .map(|i| stroke(&i.primitive))
        .collect()
}

fn phys_net(l: &PhysicalLayout, name: &str) -> u32 {
    l.nets.iter().find(|n| n.net_name == name).unwrap().id
}

/// The `<g id="layer-parasiticrc" ...>` group of an SVG document.
fn rc_group(svg: &str) -> &str {
    let start = svg.find(r#"<g id="layer-parasiticrc""#).expect("RC group");
    let end = start + svg[start..].find("</g>").unwrap();
    &svg[start..end]
}

// ---------------------------------------------------------------- parser

#[test]
fn fixture_alu_result_is_the_worst_net() {
    let s = alu();
    assert_eq!(s.design, "alu_top");
    assert_eq!(s.divider, '/');
    assert_eq!(s.bus_delimiters, ('[', ']'));
    let mut names: Vec<&str> = s.nets.iter().map(|n| n.net_name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "alu_op[0]",
            "alu_result[0]",
            "clk",
            "instr[0]",
            "op_a[0]",
            "op_b[0]",
            "rd[0]",
            "reg_we",
            "result_out[0]",
            "rs1[0]",
            "rs2[0]",
            "zero_flag",
        ]
    );

    // 1 PF x 0.185 = 185 fF, 1 KOHM x (0.56 + 0.56) = 1120 ohm -> 103.6 ps.
    let worst = &s.nets[0];
    assert_eq!(worst.net_name, "alu_result[0]");
    assert!(close(worst.total_cap_ff, 185.0), "{}", worst.total_cap_ff);
    assert!(
        close(worst.total_res_ohm, 1120.0),
        "{}",
        worst.total_res_ohm
    );
    assert!(close(worst.elmore_ps, 103.6), "{}", worst.elmore_ps);
    assert_eq!(worst.rank_pct, 100.0);
    assert_eq!(s.lookup("alu_result[0]"), Some(worst));

    // Short local nets: a few fF and ohms, well under a picosecond.
    let (cap, res, ps) = rc_of(&s, "rs1[0]");
    assert!(
        close(cap, 8.0) && close(res, 18.0) && ps < 0.1,
        "{cap} {res} {ps}"
    );
    let (cap, res, ps) = rc_of(&s, "zero_flag");
    assert!(
        close(cap, 7.8) && close(res, 17.5) && ps < 0.1,
        "{cap} {res} {ps}"
    );
    assert_eq!(s.nets.last().unwrap().net_name, "zero_flag");
    assert_eq!(s.nets.last().unwrap().rank_pct, 0.0);

    // The triplet's typ: 0.058:0.064:0.071 PF -> 64 fF; 0.5 KOHM of *RES.
    let (cap, res, ps) = rc_of(&s, "alu_op[0]");
    assert!(close(cap, 64.0) && close(res, 500.0) && close(ps, 16.0));
    let top3: Vec<&str> = s.top_nets(3).iter().map(|n| n.net_name.as_str()).collect();
    assert_eq!(top3, ["alu_result[0]", "alu_op[0]", "clk"]);
    for (i, n) in s.nets.iter().enumerate() {
        assert_eq!(n.rank_pct, 100.0 * (11 - i) as f32 / 11.0, "{}", n.net_name);
    }
}

#[test]
fn units_scale_to_ff_and_ohm() {
    let net = |units: &str, cap: &str, r: &str| {
        let text = format!("{units}\n*D_NET n {cap}\n*RES\n1 n:1 n:2 {r}\n2 n:2 n:3 {r}\n*END\n");
        rc_of(&spef(&text), "n")
    };
    let standard = net("*C_UNIT 1 PF\n*R_UNIT 1 KOHM", "0.185", "0.56");
    let plain = net("*C_UNIT 1 FF\n*R_UNIT 1 OHM", "185", "560");
    for (a, b) in [(standard, plain), (standard, (185.0, 1120.0, 103.6))] {
        assert!(
            close(a.0, b.0) && close(a.1, b.1) && close(a.2, b.2),
            "{a:?} {b:?}"
        );
    }
    for (units, cap, r) in [
        ("*C_UNIT 10 FF\n*R_UNIT 1 OHM", "18.5", "560"),
        ("*C_UNIT 1 NF\n*R_UNIT 1 MOHM", "0.000185", "0.00056"),
        ("*C_UNIT 1 UF\n*R_UNIT 1 KOHM", "1.85e-7", "0.56"),
        ("*C_UNIT 1 F\n*R_UNIT 1 KOHM", "1.85e-13", "0.56"),
        (
            "*C_UNIT 1 PF\n*R_UNIT 1 KOHM",
            "0.1:0.185:0.3",
            "0.5:0.56:0.6",
        ),
    ] {
        let got = net(units, cap, r);
        assert!(
            close(got.0, 185.0) && close(got.1, 1120.0) && close(got.2, 103.6),
            "{units}: {got:?}"
        );
    }
}

#[test]
fn comments_are_stripped_outside_quotes_and_escapes() {
    let s = spef(concat!(
        "*DESIGN \"top//not a comment /* nor this */\"  /* a block\n",
        "   comment over lines: *D_NET fake 99 *END */\n",
        "*DIVIDER /\n",
        "*C_UNIT 1 FF // trailing comment\n",
        "*R_UNIT 1 OHM\n",
        "*NAME_MAP\n",
        "*1 a\\/\\/b\n",
        "*D_NET *1 10 // total cap\n",
        "*RES\n",
        "1 *1:1 *1:2 0.56 // metal 4\n",
        "2 *1:2 /* inline */ *1:3 0.44/* glued */\n",
        "*END\n",
        "*D_NET esc\\//x 1\n",
        "*END\n",
    ));
    assert_eq!(s.design, "top//not a comment /* nor this */");
    assert_eq!(s.nets.len(), 2);
    assert!(s.lookup("fake").is_none());
    let (cap, res, _) = rc_of(&s, "a\\/\\/b");
    assert!(close(cap, 10.0) && close(res, 1.0), "{cap} {res}");
    assert!(s.lookup("esc\\//x").is_some());
}

#[test]
fn res_records_span_lines_share_lines_and_ignore_sc() {
    let s = spef(concat!(
        "*D_NET n 10\n",
        "*RES\n",
        "1 n:1\n",
        "  n:2\n",
        "  0.25\n",
        "2 n:2 n:3 0.25 3 n:3 n:4 0.25 4 n:4 n:5 0.25\n",
        "*END\n",
        "*D_NET sc 10\n",
        "*RES\n",
        "1 sc:1 sc:2 0.5 *SC 1:0.02 2:-0.01\n",
        "2 sc:2 sc:3 0.25 *SC 0.4 3 sc:3 sc:4 0.125\n",
        "4 sc:4 sc:5 0.125\n",
        "*END\n",
        "*D_NET open 3\n",
        "*END\n",
    ));
    assert!(close(rc_of(&s, "n").1, 1.0));
    assert!(close(rc_of(&s, "sc").1, 1.0));
    // No *RES section: no resistance, no delay.
    assert_eq!(rc_of(&s, "open"), (3.0, 0.0, 0.0));
}

#[test]
fn detail_sections_and_r_net_are_skipped() {
    let s = spef(concat!(
        "*NAME_MAP\n",
        "*1 a\n",
        "*2 u1\n",
        "*D_NET *1 5 *V 0.9\n",
        "*CONN\n",
        "*P *1 I *C 0 0\n",
        "*I *2:A I *L 0.001 *D INV\n",
        "*CAP\n",
        "1 *1:1 0.1\n",
        "2 *1:1 b:1 0.2\n",
        "*INDUC\n",
        "1 *1:1 *1:2 0.003\n",
        "*RES\n",
        "1 *1:1 *1:2 2.0\n",
        "*CAP\n",
        "3 *1:2 0.4\n",
        "*END\n",
        "*R_NET r 7\n",
        "*DRIVER u1:Z\n",
        "*CELL INV\n",
        "*C2_R1_C1 0.1 1.0 0.2\n",
        "*LOADS\n",
        "*RC u2:A 0.5\n",
        "*END\n",
    ));
    assert_eq!(s.nets.len(), 1);
    assert!(s.lookup("r").is_none());
    // Total C is the *D_NET value, never the *CAP sum; *INDUC is no resistance.
    let (cap, res, _) = rc_of(&s, "a");
    assert!(close(cap, 5.0) && close(res, 2.0), "{cap} {res}");
}

#[test]
fn large_detailed_net_streams() {
    /// Reads lines from an iterator as they are asked for.
    struct Lines<I> {
        lines: I,
        cur: Vec<u8>,
        pos: usize,
    }
    impl<I: Iterator<Item = String>> Read for Lines<I> {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            while self.pos == self.cur.len() {
                let Some(line) = self.lines.next() else {
                    return Ok(0);
                };
                (self.cur, self.pos) = (line.into_bytes(), 0);
            }
            let n = out.len().min(self.cur.len() - self.pos);
            out[..n].copy_from_slice(&self.cur[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
    }
    const N: usize = 300_000;
    let lines = ["*C_UNIT 1 FF\n*R_UNIT 1 OHM\n*D_NET big 12.5\n*CAP\n".to_string()]
        .into_iter()
        .chain((1..=N).map(|i| format!("{i} big:{i} big:{} 0.001 // coupling\n", i + 1)))
        .chain(["*RES\n".to_string()])
        .chain((1..=N).map(|i| format!("{i} big:{i} big:{} 0.5\n", i + 1)))
        .chain(["*END\n*D_NET small 1\n*RES\n1 s:1 s:2 1\n*END\n".to_string()]);
    let reader = BufReader::new(Lines {
        lines,
        cur: Vec::new(),
        pos: 0,
    });
    let s = parse_spef(reader).unwrap();
    assert_eq!(s.nets.len(), 2);
    let (cap, res, _) = rc_of(&s, "big");
    assert!(
        close(cap, 12.5) && close(res, 0.5 * N as f64),
        "{cap} {res}"
    );
    assert_eq!(s.nets[0].net_name, "big");
}

#[test]
fn lookup_never_falls_back_to_a_sibling_bit() {
    let s = alu();
    assert!(s.lookup("alu_result[99]").is_none());
    assert_eq!(s.lookup("alu_result").unwrap().net_name, "alu_result[0]");
    assert!(s.lookup("nope").is_none());

    let s = spef(concat!(
        "*D_NET foo 1\n*RES\n1 a b 1\n*END\n",
        "*D_NET d[0] 1\n*END\n",
        "*D_NET d[1] 5\n*RES\n1 a b 5\n*END\n",
    ));
    // A bus-level net covers its bits; a bus name takes its worst bit.
    assert_eq!(s.lookup("foo[3]").unwrap().net_name, "foo");
    assert_eq!(s.lookup("d").unwrap().net_name, "d[1]");
    assert!(s.lookup("d[2]").is_none());
}

#[test]
fn errors_name_the_line_and_cause() {
    let cases = [
        ("*NAME_MAP\n*1 a\n*D_NET *9 1\n*END\n", "line 3", "*9"),
        // *2 only appears as a node inside *CONN, never in *NAME_MAP.
        (
            "*NAME_MAP\n*1 a\n*D_NET *1 5\n*CONN\n*I *2:Z O\n*END\n*D_NET *2 3\n*END\n",
            "line 7",
            "*2, which *NAME_MAP does not define",
        ),
        (
            "*D_NET a\n*CONN\n*END\n",
            "line 2",
            "truncated *D_NET record",
        ),
        ("\n*D_NET", "line 2", "truncated *D_NET record"),
        (
            "*D_NET a 1\n*RES\n1 a:1 a:2\n*END\n",
            "line 4",
            "truncated *RES record",
        ),
        (
            "*D_NET a 1\n*RES\n1 a:1 a:2 0.5\n",
            "line 1",
            "a is missing *END",
        ),
        (
            "*D_NET a 1\n*D_NET b 1\n*END\n",
            "line 1",
            "a is missing *END",
        ),
        ("*C_UNIT 1 XF\n", "line 1", "unsupported *C_UNIT `XF`"),
        ("\n*R_UNIT 1 mOHM\n", "line 2", "unsupported *R_UNIT `mOHM`"),
        (
            "*D_NET a abc\n*END\n",
            "line 1",
            "invalid *D_NET value `abc`",
        ),
        (
            "*D_NET a 1\n*RES\n1 a b 1:2\n*END\n",
            "line 3",
            "invalid *RES value `1:2`",
        ),
        (
            "*DESIGN \"x\"\n*C_UNIT 1 FF\n",
            "line 2",
            "no *D_NET entries",
        ),
    ];
    for (text, line, cause) in cases {
        let err = spef_err(text);
        assert!(err.contains(line) && err.contains(cause), "{text:?}: {err}");
    }
    let missing = fixture("synopsys/missing.spef");
    let err = format!("{:#}", load_spef(&missing).unwrap_err());
    assert!(err.contains("missing.spef"), "{err}");
}

// --------------------------------------------------------- schematic overlay

/// Schematic net lines of `net` in `module`.
fn net_lines(d: &Design, m: ModuleId, net: &str) -> impl Fn(&SceneItem) -> bool {
    let id = d.module(m).find_net(net).unwrap();
    move |i| {
        i.design_ref == Some(DesignRef::Net(m, id))
            && matches!(i.primitive, Primitive::Polyline { .. })
    }
}

/// Lines on visible Wires / Buses whose net has SPEF values.
fn matched_lines(scene: &Scene, d: &Design, m: ModuleId, s: &SpefSummary) -> usize {
    scene
        .items
        .iter()
        .filter(|i| matches!(i.layer, LayerId::WIRES | LayerId::BUSES))
        .filter(|i| scene.layer_visible(i.layer))
        .filter(|i| matches!(i.primitive, Primitive::Polyline { .. }))
        .filter(|i| match i.design_ref {
            Some(DesignRef::Net(_, n)) => s.lookup(&d.module(m).net(n).name).is_some(),
            _ => false,
        })
        .count()
}

#[test]
fn schematic_overlay_colours_alu_top_nets() {
    let (d, s) = (hier(), alu());
    let t = top(&d);
    let mut scene = layout_module(&d, t);
    let before = scene.clone();
    apply_schematic_rc_overlay(&mut scene, &d, t, "", &s);

    let layer = rc_layer(&scene);
    assert_eq!(
        (
            layer.name.as_str(),
            layer.z_order,
            layer.opacity,
            layer.visible
        ),
        ("ParasiticRC", 45, 255, true)
    );
    let items = rc(&scene);
    assert_eq!(items.len(), matched_lines(&before, &d, t, &s));
    assert!(items.len() > 10, "{}", items.len());
    assert!(items.iter().all(|i| i.design_ref.is_none()));
    assert!(
        items
            .iter()
            .all(|i| matches!(i.primitive, Primitive::Polyline { .. }))
    );
    // alu_result -> worst bit alu_result[0]: hot; zero_flag: coolest.
    let hot = rc_colors(&scene, net_lines(&d, t, "alu_result"));
    assert!(!hot.is_empty() && hot.iter().all(|&c| c == HOT), "{hot:?}");
    let cool = rc_colors(&scene, net_lines(&d, t, "zero_flag"));
    assert!(
        !cool.is_empty() && cool.iter().all(|&c| c == COOL),
        "{cool:?}"
    );
    assert_eq!(scene.bounds, before.bounds);

    // Clicks still select the nets under the heat lines.
    for item in before.items.iter().filter(|i| i.design_ref.is_some()) {
        if let Primitive::Polyline { points, .. } = &item.primitive {
            let p = points[0];
            assert_eq!(scene.hit_test(p, 0.5), before.hit_test(p, 0.5), "{p:?}");
        }
    }

    // Re-applying replaces the overlay; stripping restores the scene.
    let count = items.len();
    apply_schematic_rc_overlay(&mut scene, &d, t, "", &s);
    assert_eq!(rc(&scene).len(), count);
    rc_layer(&scene);
    strip_rc_overlay(&mut scene);
    assert_eq!(scene, before);
}

#[test]
fn hidden_wires_or_buses_leave_no_ghost_rc() {
    let (d, s) = (hier(), alu());
    let t = top(&d);
    let mut scene = layout_module(&d, t);
    let all = matched_lines(&scene, &d, t, &s);
    let set = |scene: &mut Scene, id: LayerId, visible: bool| {
        scene
            .layers
            .iter_mut()
            .find(|l| l.id == id)
            .unwrap()
            .visible = visible;
    };

    set(&mut scene, LayerId::WIRES, false);
    apply_schematic_rc_overlay(&mut scene, &d, t, "", &s);
    let buses_only = rc(&scene).len();
    assert_eq!(buses_only, matched_lines(&scene, &d, t, &s));
    assert!(0 < buses_only && buses_only < all, "{buses_only} of {all}");
    let wire_shapes: Vec<_> = scene
        .items
        .iter()
        .filter(|i| i.layer == LayerId::WIRES)
        .filter_map(|i| shape(&i.primitive))
        .collect();
    assert!(
        rc(&scene)
            .iter()
            .all(|i| !wire_shapes.contains(&shape(&i.primitive).unwrap()))
    );

    set(&mut scene, LayerId::BUSES, false);
    apply_schematic_rc_overlay(&mut scene, &d, t, "", &s);
    assert!(rc(&scene).is_empty());
    rc_layer(&scene);

    set(&mut scene, LayerId::WIRES, true);
    set(&mut scene, LayerId::BUSES, true);
    apply_schematic_rc_overlay(&mut scene, &d, t, "", &s);
    assert_eq!(rc(&scene).len(), all);
}

#[test]
fn schematic_submodule_prefers_the_hierarchical_name() {
    let d = hier();
    let core = module(&d, "alu_core");
    // u_alu/y[0] is hot; the plain top-level `y` would be cool.
    let s = spef(concat!(
        "*C_UNIT 1 FF\n*R_UNIT 1 OHM\n",
        "*D_NET u_alu/y[0] 100\n*RES\n1 a b 1000\n*END\n",
        "*D_NET a[0] 2\n*END\n",
        "*D_NET y 1\n*END\n",
    ));
    let mut scene = layout_module(&d, core);
    apply_schematic_rc_overlay(&mut scene, &d, core, "u_alu", &s);
    let y = rc_colors(&scene, net_lines(&d, core, "y"));
    assert!(!y.is_empty() && y.iter().all(|&c| c == HOT), "{y:?}");
    // No u_alu/a: the plain name `a` -> bus a[0] (rank 50, teal).
    let a = rc_colors(&scene, net_lines(&d, core, "a"));
    assert!(
        !a.is_empty() && a.iter().all(|&c| c == rc_heat_color(50.0)),
        "{a:?}"
    );

    apply_schematic_rc_overlay(&mut scene, &d, core, "", &s);
    let y = rc_colors(&scene, net_lines(&d, core, "y"));
    assert!(!y.is_empty() && y.iter().all(|&c| c == COOL), "{y:?}");
}

// ------------------------------------------------------------ layout overlay

fn phys_lines(id: u32) -> impl Fn(&SceneItem) -> bool {
    move |i| {
        i.design_ref == Some(DesignRef::PhysicalNet(id))
            && matches!(
                i.primitive,
                Primitive::Rect { .. } | Primitive::Polygon { .. }
            )
    }
}

#[test]
fn layout_overlay_colours_def_net_shapes() {
    let (l, s) = (def(), alu());
    let mut scene = l.export_scene(None).unwrap();
    let before = scene.clone();
    apply_layout_rc_overlay(&mut scene, &l, None, &s);

    let layer = rc_layer(&scene);
    assert_eq!(layer.name, "ParasiticRC");
    assert_eq!(layer.opacity, 210);
    assert_eq!(layer.z_order, before.max_base_z() + 10);
    let items = rc(&scene);
    let expected = before
        .items
        .iter()
        .filter(|i| {
            matches!(
                i.primitive,
                Primitive::Rect { .. } | Primitive::Polygon { .. }
            )
        })
        .filter(|i| match i.design_ref {
            Some(DesignRef::PhysicalNet(id)) => s.lookup(&l.net(id).unwrap().net_name).is_some(),
            _ => false,
        })
        .count();
    assert_eq!(items.len(), expected);
    assert!(items.len() >= 9, "{}", items.len());
    assert!(items.iter().all(|i| i.design_ref.is_none()));
    assert!(items.iter().all(|i| matches!(
        i.primitive,
        Primitive::Rect { .. } | Primitive::Polygon { .. }
    )));
    // alu_result[0] is the hot net; DEF `rs1` takes bus bit rs1[0] (cool).
    let hot = rc_colors(&scene, phys_lines(phys_net(&l, "alu_result[0]")));
    assert!(!hot.is_empty() && hot.iter().all(|&c| c == HOT), "{hot:?}");
    for net in ["rs1", "zero_flag"] {
        let cool = rc_colors(&scene, phys_lines(phys_net(&l, net)));
        assert!(
            !cool.is_empty() && cool.iter().all(|&c| c == COOL),
            "{net}: {cool:?}"
        );
    }

    // Selection is unchanged at every net shape.
    for item in before.items.iter().filter(|i| i.design_ref.is_some()) {
        let p = item.bounds().center();
        assert_eq!(scene.hit_test(p, 0.1), before.hit_test(p, 0.1), "{p:?}");
    }

    // Net ids that are not vector positions still resolve.
    let mut sparse = l.clone();
    sparse.nets.reverse();
    let mut again = before.clone();
    apply_layout_rc_overlay(&mut again, &sparse, None, &s);
    assert_eq!(again, scene);

    strip_rc_overlay(&mut scene);
    assert_eq!(scene, before);
}

#[test]
fn layout_overlay_z_order_never_overflows() {
    let (l, s) = (def(), alu());
    let mut scene = l.export_scene(None).unwrap();
    let base = scene.max_base_z();
    // STA overlays above the RC layer do not lift it.
    scene.layers.push(Layer::clock_tree(true));
    scene.layers.push(Layer::timing_path(true));
    apply_layout_rc_overlay(&mut scene, &l, None, &s);
    let z = rc_layer(&scene).z_order;
    assert_eq!(z, base + 10);
    assert!(z < 900, "{z}");
    apply_layout_rc_overlay(&mut scene, &l, None, &s);
    assert_eq!(rc_layer(&scene).z_order, z);

    // A user layer map at the top of the i32 range.
    let mut tall = l.export_scene(None).unwrap();
    tall.layers[0].z_order = i32::MAX;
    apply_layout_rc_overlay(&mut tall, &l, None, &s);
    assert_eq!(rc_layer(&tall).z_order, i32::MAX);
    assert!(!rc(&tall).is_empty());
}

/// `alu_sky130.def` with a second, short `alu_result[1]` bit; both bits fold
/// into the RTL bus `alu_result`.
fn two_bit_def() -> PhysicalLayout {
    let text = std::fs::read_to_string(fixture("layout/alu_sky130.def"))
        .unwrap()
        .replace("NETS 9 ;", "NETS 10 ;")
        .replace(
            "END NETS",
            "  - alu_result[1] ( u_alu y ) ( u_rf wdata )\n    + ROUTED met1 ( 70000 30000 ) ( 76000 * ) ;\nEND NETS",
        );
    let path = std::env::temp_dir().join(format!("sililand_spef_{}.def", std::process::id()));
    std::fs::write(&path, text).unwrap();
    let l = load_def(&path, Some(&lef()), PdkPreset::Sky130);
    std::fs::remove_file(&path).unwrap();
    l.unwrap()
}

#[test]
fn split_screen_and_split_export_pick_the_same_worst_bit() {
    let d = hier();
    let t = top(&d);
    let l = two_bit_def();
    let text = std::fs::read_to_string(fixture("synopsys/alu.spef")).unwrap()
        + "*D_NET alu_result[1] 0.001\n*END\n";
    let s = spef(&text);
    let xp = CrossProbeMap::build(&d, t, &l);
    let bit1 = phys_lines(phys_net(&l, "alu_result[1]"));

    // Standalone DEF: each physical bit has its own value.
    let mut alone = l.export_scene(None).unwrap();
    let plain = alone.clone();
    apply_layout_rc_overlay(&mut alone, &l, None, &s);
    let own = rc_colors(&alone, &bit1);
    assert!(!own.is_empty() && own.iter().all(|&c| c == COOL), "{own:?}");

    // Split `e` export: PhysicalNet shapes, resolved through xprobe.
    let mut export = plain.clone();
    apply_layout_rc_overlay(&mut export, &l, Some(&xp), &s);
    let folded = rc_colors(&export, &bit1);
    assert!(
        !folded.is_empty() && folded.iter().all(|&c| c == HOT),
        "{folded:?}"
    );

    // Split screen: shapes carry the RTL net; every RC copy matches the export.
    let mut screen = l.query_viewport(l.bounds, 8.0, None, Some(&xp));
    apply_layout_rc_overlay(&mut screen, &l, Some(&xp), &s);
    let exported: Vec<_> = rc(&export)
        .iter()
        .map(|i| (shape(&i.primitive), stroke(&i.primitive)))
        .collect();
    let shown = rc(&screen);
    assert!(shown.len() >= 9, "{}", shown.len());
    for i in shown {
        let key = (shape(&i.primitive), stroke(&i.primitive));
        assert!(exported.contains(&key), "{key:?}");
        assert!(i.design_ref.is_none());
    }
    let bit1_shapes: Vec<_> = plain
        .items
        .iter()
        .filter(|i| bit1(i))
        .filter_map(|i| shape(&i.primitive))
        .collect();
    let on_screen: Vec<Rgba> = rc(&screen)
        .iter()
        .filter(|i| bit1_shapes.contains(&shape(&i.primitive).unwrap()))
        .map(|i| stroke(&i.primitive))
        .collect();
    assert!(!on_screen.is_empty() && on_screen.iter().all(|&c| c == HOT));
}

// ---------------------------------------------------------------- SVG export

#[test]
fn dark_svg_groups_real_heat_primitives() {
    let (d, s) = (hier(), alu());
    let t = top(&d);
    let mut sch = layout_module(&d, t);
    apply_schematic_rc_overlay(&mut sch, &d, t, "", &s);
    let svg = export_svg(&sch, SvgTheme::Dark);
    let group = rc_group(&svg);
    assert!(
        group.starts_with(r#"<g id="layer-parasiticrc">"#),
        "{group}"
    );
    assert!(group.contains("<polyline"), "{group}");
    for hex in ["#ff4842", "#529cff"] {
        assert!(
            group.contains(&format!(r#"stroke="{hex}""#)),
            "{hex}: {group}"
        );
    }
    assert_eq!(HOT.to_hex(), "#ff4842");

    let l = def();
    let mut layout = l.export_scene(None).unwrap();
    apply_layout_rc_overlay(&mut layout, &l, None, &s);
    let svg = export_svg(&layout, SvgTheme::Dark);
    let group = rc_group(&svg);
    assert!(group.starts_with(r#"<g id="layer-parasiticrc" opacity="0.82">"#));
    assert!(
        group.contains("<rect") && group.contains(r##"stroke="#ff4842""##),
        "{group}"
    );
    assert!(group.contains(r##"fill="#ff4842""##), "{group}");
    // Painted last: above every physical layer.
    assert_eq!(
        svg.rfind(r#"<g id="layer-"#),
        svg.find(r#"<g id="layer-parasiticrc""#)
    );
}
