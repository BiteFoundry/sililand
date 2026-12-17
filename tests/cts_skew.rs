//! Track B3-core: clock latency and skew from the clock rows of a timing
//! report, and the clock-skew overlay on schematic and layout scenes.

use std::path::{Path, PathBuf};

use sililand::ir::{Design, DesignRef, HierarchyPath, ModuleId};
use sililand::phys::{
    CrossProbeMap, PdkPreset, PdkStack, PhysicalLayout, chip_to_world, load_def, load_lef,
    parse_def_with_stack, parse_lef_str,
};
use sililand::scene::{LayerId, MarkerKind, Point, Primitive, Rgba, Scene};
use sililand::schematic::layout_module;
use sililand::sta::{
    ClockDomainSkew, ClockEdge, CtsReport, EdgeDir, MatchKind, PathType, ResolvedPoint,
    apply_cts_to_layout, apply_cts_to_schematic, parse_timing, parse_timing_with_cts,
};
use sililand::tui::LoadConfig;
use sililand::verilog::{ParseOptions, parse_verilog};

use EdgeDir::{Fall, Rise};
use MatchKind::{ExactLeaf, ProjectedOwner};
use PathType::{Max, Min};

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(rel)
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(fixture(rel)).unwrap()
}

/// The CTS half of a report, checked against the plain parse: same paths, one slot each.
fn cts(src: &str) -> CtsReport {
    let (report, cts) = parse_timing_with_cts(src, "t.rpt").unwrap();
    assert_eq!(parse_timing(src, "t.rpt").unwrap(), report);
    assert_eq!(
        cts.path_skews.len(),
        report.paths.len(),
        "one slot per path"
    );
    cts
}

fn domain(c: &CtsReport, ty: PathType, edge: EdgeDir) -> &ClockDomainSkew {
    domain_of(c, "clk", ty, edge)
}

fn domain_of<'c>(c: &'c CtsReport, clock: &str, ty: PathType, e: EdgeDir) -> &'c ClockDomainSkew {
    let found = c
        .domains
        .iter()
        .find(|d| d.clock == clock && d.path_type == ty && d.edge == e);
    found.unwrap_or_else(|| panic!("no {clock} {ty:?} {e:?} cohort in {:#?}", c.domains))
}

fn sinks(d: &ClockDomainSkew) -> Vec<(&str, f64, f64)> {
    let pins = d.sinks.iter();
    pins.map(|s| (s.pin.as_str(), s.min_latency_ns, s.max_latency_ns))
        .collect()
}

/// \`(launch, capture, signed skew)\` latencies of path \`i\`.
fn skew(c: &CtsReport, i: usize) -> (f64, f64, f64) {
    let s = c.path_skews[i].as_ref().expect("a measurable path");
    (s.launch_latency_ns, s.capture_latency_ns, s.signed_skew_ns)
}

/// A PrimeTime-style row: point, \`Incr\`, \`Path\`, edge mark.
fn row(point: &str, incr: f64, path: f64, mark: &str) -> String {
    format!("  {point:<40}{incr:>6.2}{path:>11.2} {mark}\n")
}

/// A clock edge row at \`at\`, a propagated network delay \`net\`, then clock pin \`pin\`.
fn clocked(clock: &str, edge: &str, at: f64, net: f64, pin: &str, mark: &str) -> String {
    row(&format!("clock {clock} ({edge} edge)"), at, at, "")
        + &row("clock network delay (propagated)", net, at + net, "")
        + &row(&format!("{pin} (DFF)"), 0.0, at + net, mark)
}

fn total(label: &str, v: f64) -> String {
    format!("  {label:<46}{v:>11.2}\n")
}

/// One path block. \`launch\` ends at the launch clock pin; \`capture\` runs from
/// the capture clock edge to the check. Without \`slack\` the block is cut off
/// before its required time, as a truncated report is.
fn block(
    start: &str,
    end: &str,
    ty: &str,
    launch: &str,
    capture: &str,
    slack: Option<f64>,
) -> String {
    let dash = format!("  {}\n", "-".repeat(57));
    let mut s = format!("  Startpoint: {start}\n  Endpoint: {end}\n  Path Group: clk\n");
    s += &format!(
        "  Path Type: {ty}\n\n  {:<40}{:>6}{:>11}\n{dash}",
        "Point", "Incr", "Path"
    );
    s += launch;
    s += &row(&format!("{start}/Q (DFF)"), 0.30, 9.00, "f");
    s += &row(&format!("{end}/D (DFF)"), 0.20, 9.20, "f");
    s += &(total("data arrival time", 9.20) + "\n");
    s += capture;
    if let Some(slack) = slack {
        let status = if slack < 0.0 { "VIOLATED" } else { "MET" };
        s += &(total("data required time", 9.20 + slack) + &dash);
        s += &(total(&format!("slack ({status})"), slack) + "\n");
    }
    s
}

/// A setup path \`a -> b\` with propagated latencies \`la\` and \`lb\` on a 2 ns rising clock.
fn setup(a: &str, b: &str, la: f64, lb: f64) -> String {
    let launch = clocked("clk", "rise", 0.0, la, &format!("{a}/CK"), "r");
    let capture = clocked("clk", "rise", 2.0, lb, &format!("{b}/CK"), "r")
        + &row("library setup time", -0.10, 1.90 + lb, "");
    block(a, b, "max", &launch, &capture, Some(0.5))
}

#[test]
fn alu_timing_fixture_measures_each_side_from_its_own_edge() {
    let c = cts(&read("synopsys/alu_timing.rpt"));
    let p0 = c.path_skews[0].as_ref().unwrap();
    assert_eq!(
        (
            p0.clock.as_str(),
            p0.launch_pin.as_str(),
            p0.capture_pin.as_str()
        ),
        ("clk", "u_rf/U_REG_0/CK", "u_rf/U_REG_0/CK")
    );
    // Capture CK 2.06 minus its own 2.00 edge, never minus the launch edge.
    assert_eq!((p0.path_type, skew(&c, 0)), (Max, (0.06, 0.06, 0.0)));
    assert_eq!(p0.hint, None, "no skew, nothing gained or lost");
    assert_eq!(c.path_skews[1], None, "ideal input and output sides");
    let p2 = c.path_skews[2].as_ref().unwrap();
    assert_eq!((p2.path_type, skew(&c, 2)), (Min, (0.06, 0.06, 0.0)));

    let max = domain(&c, Max, Rise);
    assert!(
        !max.is_ideal,
        "the ideal I/O path shares clk with real sinks"
    );
    assert_eq!(sinks(max), [("u_rf/U_REG_0/CK", 0.06, 0.06)]);
    assert_eq!(max.observed_skew_ns, None, "launch and capture are one pin");
    assert_eq!(max.sinks[0].source_ns, 0.0);
    let edge = ClockEdge {
        from: "clk".into(),
        to: "u_rf/U_REG_0/CK".into(),
        delay_ns: 0.06,
        line: 0,
    };
    assert_eq!(max.edges, [edge]);
    let min = domain(&c, Min, Rise);
    assert_eq!(sinks(min), [("u_rf/U_REG_1/CK", 0.06, 0.06)]);
    assert_eq!(c.domains.len(), 2);
}

#[test]
fn cts_fixture_teaches_buffer_stages_and_signed_skew() {
    let c = cts(&read("synopsys/alu_cts_timing.rpt"));
    assert_eq!(skew(&c, 0), (0.08, 0.13, 0.05));
    let setup = c.path_skews[0].as_ref().unwrap();
    assert_eq!(setup.hint, Some("helps setup, hurts hold"));
    // Hold: CRPR and uncertainty after the capture CK never reach its latency.
    assert_eq!(skew(&c, 1), (0.11, 0.09, -0.02));
    let hold = c.path_skews[1].as_ref().unwrap();
    assert_eq!(hold.hint, Some("hurts setup, helps hold"));

    let max = domain(&c, Max, Rise);
    assert_eq!(
        sinks(max),
        [
            ("u_rf/U_REG_0/CK", 0.08, 0.08),
            ("u_rf/U_REG_1/CK", 0.13, 0.13)
        ]
    );
    assert_eq!(max.observed_skew_ns, Some(0.05));
    assert!(max.sinks.iter().all(|s| s.source_ns == 0.02));
    // The shared root stage appears once; net rows are not pins.
    let arcs: Vec<_> = (max.edges.iter())
        .map(|e| (e.from.as_str(), e.to.as_str(), e.delay_ns))
        .collect();
    assert_eq!(
        arcs,
        [
            ("clk", "cts_buf_0/A", 0.01),
            ("cts_buf_0/A", "cts_buf_0/Y", 0.04),
            ("cts_buf_0/Y", "u_rf/U_REG_0/CK", 0.01),
            ("cts_buf_0/Y", "cts_buf_1/A", 0.01),
            ("cts_buf_1/A", "cts_buf_1/Y", 0.04),
            ("cts_buf_1/Y", "u_rf/U_REG_1/CK", 0.01),
        ]
    );
    let min = domain(&c, Min, Rise);
    assert_eq!(
        sinks(min),
        [
            ("u_rf/U_REG_1/CK", 0.11, 0.11),
            ("u_rf/U_REG_0/CK", 0.09, 0.09)
        ]
    );
    assert_eq!(min.observed_skew_ns, Some(0.02));
}

#[test]
fn truncated_block_between_paths_takes_no_slot() {
    let cut = block(
        "t",
        "u",
        "max",
        &clocked("clk", "rise", 0.0, 0.30, "t/CK", "r"),
        &clocked("clk", "rise", 2.0, 0.40, "u/CK", "r"),
        None,
    );
    let src = setup("a", "b", 0.04, 0.10) + &cut + &setup("c", "d", 0.07, 0.05);
    let (report, _) = parse_timing_with_cts(&src, "t.rpt").unwrap();
    assert_eq!(report.paths.len(), 2);
    let c = cts(&src);
    assert_eq!(skew(&c, 0), (0.04, 0.10, 0.06));
    assert_eq!(skew(&c, 1), (0.07, 0.05, -0.02));
    assert_eq!(c.path_skews[1].as_ref().unwrap().launch_pin, "c/CK");
    assert!(
        c.domains
            .iter()
            .all(|d| d.sinks.iter().all(|s| s.pin != "t/CK"))
    );
}

#[test]
fn fall_multicycle_and_generated_clocks_use_their_own_edges() {
    // Fall launch 1.00 -> 1.12, multicycle capture 5.00 -> 5.19.
    let launch = clocked("clk", "fall", 1.0, 0.12, "a/CK", "f");
    let capture = clocked("clk", "rise", 5.0, 0.19, "b/CK", "r")
        + &row("library setup time", -0.10, 5.09, "");
    let multicycle = block("a", "b", "max", &launch, &capture, Some(1.0));
    // A generated clock: its own edges, never the master period.
    let gen_launch = clocked("gclk", "rise", 0.5, 0.12, "g1/CK", "r");
    let gen_capture = clocked("gclk", "rise", 4.5, 0.10, "g2/CK", "r");
    let generated = block("g1", "g2", "max", &gen_launch, &gen_capture, Some(1.0));
    // clk -> gclk: two domains, no single-domain skew; both sinks still count.
    let cross_launch = clocked("clk", "rise", 0.0, 0.05, "x/CK", "r");
    let cross = block("x", "g2", "max", &cross_launch, &gen_capture, Some(1.0));
    let recovery = clocked("clk", "rise", 2.0, 0.09, "b/CK", "r")
        + &row("library recovery time", -0.10, 1.99, "");
    let recovery = block("x", "b", "max", &cross_launch, &recovery, Some(1.0));

    let c = cts(&(multicycle + &generated + &cross + &recovery));
    assert_eq!(skew(&c, 0), (0.12, 0.19, 0.07));
    let mc = c.path_skews[0].as_ref().unwrap();
    assert_eq!((mc.launch_edge, mc.capture_edge), (Fall, Rise));
    assert_eq!(mc.hint, Some("helps setup, hurts hold"));
    assert_eq!(skew(&c, 1), (0.12, 0.10, -0.02));
    assert_eq!(c.path_skews[1].as_ref().unwrap().clock, "gclk");
    assert_eq!(c.path_skews[2], None, "cross-domain");
    assert_eq!(skew(&c, 3), (0.05, 0.09, 0.04));
    assert_eq!(
        c.path_skews[3].as_ref().unwrap().hint,
        None,
        "recovery check"
    );

    assert_eq!(sinks(domain(&c, Max, Fall)), [("a/CK", 0.12, 0.12)]);
    assert_eq!(
        sinks(domain(&c, Max, Rise)),
        [("b/CK", 0.09, 0.19), ("x/CK", 0.05, 0.05)]
    );
    let gclk = domain_of(&c, "gclk", Max, Rise);
    assert_eq!(sinks(gclk), [("g1/CK", 0.12, 0.12), ("g2/CK", 0.10, 0.10)]);
}

#[test]
fn crpr_and_uncertainty_count_only_before_the_clock_pin() {
    let launch = clocked("clk", "rise", 0.0, 0.04, "a/CK", "r");
    let before = row("clock clk (rise edge)", 2.0, 2.0, "")
        + &row("clock network delay (propagated)", 0.10, 2.10, "")
        + &row("clock reconvergence pessimism", 0.02, 2.12, "")
        + &row("clock uncertainty", -0.05, 2.07, "")
        + &row("b/CK (DFF)", 0.0, 2.07, "r")
        + &row("library setup time", -0.10, 1.97, "");
    let after = row("clock clk (rise edge)", 2.0, 2.0, "")
        + &row("clock network delay (propagated)", 0.10, 2.10, "")
        + &row("c/CK (DFF)", 0.0, 2.10, "r")
        + &row("clock reconvergence pessimism", 0.02, 2.12, "")
        + &row("clock uncertainty", -0.05, 2.07, "")
        + &row("library setup time", -0.10, 1.97, "");
    let src = block("a", "b", "max", &launch, &before, Some(0.1))
        + &block("a", "c", "max", &launch, &after, Some(0.1));
    let c = cts(&src);
    assert_eq!(
        skew(&c, 0),
        (0.04, 0.10, 0.06),
        "CK 2.07 holds +0.02 - 0.05"
    );
    assert_eq!(skew(&c, 1), (0.04, 0.10, 0.06), "CK 2.10 holds neither");
}

#[test]
fn a_skew_range_needs_two_distinct_sinks() {
    let one = cts(&setup("a", "a", 0.06, 0.06));
    assert_eq!(skew(&one, 0), (0.06, 0.06, 0.0));
    assert_eq!(domain(&one, Max, Rise).observed_skew_ns, None);

    let two = cts(&setup("a", "b", 0.06, 0.06));
    assert_eq!(domain(&two, Max, Rise).observed_skew_ns, Some(0.0));

    // One pin seen at 0.06 and at 0.19 is one sink's spread, not two sinks.
    let repeated = cts(&(setup("a", "a", 0.06, 0.06) + &setup("a", "a", 0.19, 0.19)));
    let d = domain(&repeated, Max, Rise);
    assert_eq!(sinks(d), [("a/CK", 0.06, 0.19)]);
    assert_eq!(d.observed_skew_ns, None);

    // Every side ideal: the domain is ideal, with no sink to show.
    let ideal = row("clock clk (rise edge)", 0.0, 0.0, "")
        + &row("clock network delay (ideal)", 0.0, 0.0, "")
        + &row("a/CK (DFF)", 0.0, 0.0, "r");
    let capture = row("clock clk (rise edge)", 2.0, 2.0, "")
        + &row("clock network delay (ideal)", 0.0, 2.0, "")
        + &row("b/CK (DFF)", 0.0, 2.0, "r");
    let c = cts(&block("a", "b", "max", &ideal, &capture, Some(0.1)));
    assert_eq!(c.path_skews, [None]);
    let d = domain(&c, Max, Rise);
    assert!(d.is_ideal && d.sinks.is_empty());
}

#[test]
fn opensta_edge_marks_pick_the_cohort() {
    let src = "\
Startpoint: r1 (falling edge-triggered flip-flop clocked by clk)
Endpoint: r2 (rising edge-triggered flip-flop clocked by clk)
Path Group: clk
Path Type: max

  Delay    Time   Description
---------------------------------------------------------
   5.00    5.00   clock clk (fall edge)
   0.02    5.02   clock network delay (propagated)
   0.00    5.02 v r1/CK (DFF_X1)
   0.30    5.32 ^ r1/Q (DFF_X1)
   0.10    5.42 ^ r2/D (DFF_X1)
           5.42   data arrival time

  10.00   10.00   clock clk (rise edge)
   0.05   10.05   clock network delay (propagated)
   0.00   10.05   clock reconvergence pessimism
          10.05 ^ r2/CK (DFF_X1)
  -0.04   10.01   library setup time
          10.01   data required time
---------------------------------------------------------
          10.01   data required time
          -5.42   data arrival time
---------------------------------------------------------
           4.59   slack (MET)
";
    let c = cts(src);
    assert_eq!(skew(&c, 0), (0.02, 0.05, 0.03));
    assert_eq!(sinks(domain(&c, Max, Fall)), [("r1/CK", 0.02, 0.02)]);
    assert_eq!(sinks(domain(&c, Max, Rise)), [("r2/CK", 0.05, 0.05)]);
}

// ---- overlays ---------------------------------------------------------------

fn hier() -> Design {
    let opts = ParseOptions {
        paths: vec![fixture("verilog/02_alu_hier.v")],
        ..Default::default()
    };
    parse_verilog(&opts).unwrap()
}

fn synth() -> Design {
    let config = LoadConfig {
        paths: vec![fixture("synopsys/alu_syn.vg")],
        lib: vec![fixture("synopsys/mini_stdcell.lib")],
        ..LoadConfig::default()
    };
    config.load().unwrap()
}

fn top(d: &Design) -> ModuleId {
    d.primary_top().unwrap()
}

fn inst(d: &Design, m: ModuleId, name: &str) -> DesignRef {
    let i = d.module(m).instances.iter().find(|i| i.name == name);
    DesignRef::Instance(m, i.unwrap_or_else(|| panic!("no instance {name}")).id)
}

fn icc2(with_lef: bool) -> PhysicalLayout {
    let lef = with_lef.then(|| load_lef(&[fixture("layout/alu_sky130.lef")]).unwrap());
    let def = fixture("synopsys/alu_icc2.def");
    load_def(&def, lef.as_ref(), PdkPreset::Sky130).unwrap()
}

fn comp(l: &PhysicalLayout, name: &str) -> usize {
    l.components
        .iter()
        .position(|c| c.inst_name == name)
        .unwrap()
}

fn cell(l: &PhysicalLayout, name: &str) -> DesignRef {
    DesignRef::PhysicalCell(l.components[comp(l, name)].id)
}

fn kinds(r: &[ResolvedPoint]) -> Vec<(Option<DesignRef>, Option<MatchKind>)> {
    r.iter().map(|p| (p.design_ref, p.match_kind)).collect()
}

fn skew_prims(scene: &Scene) -> Vec<&Primitive> {
    let items = scene
        .items
        .iter()
        .filter(|i| i.layer == LayerId::CLOCK_SKEW);
    items.map(|i| &i.primitive).collect()
}

fn texts(scene: &Scene) -> Vec<String> {
    let labels = skew_prims(scene).into_iter().filter_map(|p| match p {
        Primitive::Label { text, .. } => Some(text.to_string()),
        _ => None,
    });
    labels.collect()
}

fn dots(scene: &Scene) -> Vec<(Point, Rgba)> {
    let dots = skew_prims(scene).into_iter().filter_map(|p| match p {
        Primitive::Marker {
            pos,
            kind: MarkerKind::Junction,
            color,
        } => Some((*pos, *color)),
        _ => None,
    });
    dots.collect()
}

fn lines(scene: &Scene) -> Vec<(Vec<Point>, Rgba)> {
    let lines = skew_prims(scene).into_iter().filter_map(|p| match p {
        Primitive::Polyline { points, stroke, .. } => Some((points.clone(), *stroke)),
        _ => None,
    });
    lines.collect()
}

fn skew_z(scene: &Scene) -> i32 {
    let layers: Vec<_> = (scene.layers.iter())
        .filter(|l| l.id == LayerId::CLOCK_SKEW)
        .collect();
    assert_eq!(layers.len(), 1, "one clock-skew layer");
    layers[0].z_order
}

fn no_skew_layer(scene: &Scene) -> bool {
    scene.layers.iter().all(|l| l.id != LayerId::CLOCK_SKEW)
        && scene.items.iter().all(|i| i.layer != LayerId::CLOCK_SKEW)
}

const TREE_LEF: &str = "\
VERSION 5.8 ;
UNITS
  DATABASE MICRONS 1000 ;
END UNITS
MACRO DFF
  CLASS CORE ;
  ORIGIN 0 0 ;
  SIZE 4.0 BY 2.0 ;
END DFF
MACRO CKBUF
  CLASS CORE ;
  ORIGIN 0 0 ;
  SIZE 2.0 BY 2.0 ;
END CKBUF
";

/// Two leaf flip-flops far apart and the clock buffer between them.
const TREE_DEF: &str = "\
VERSION 5.8 ;
DIVIDERCHAR \"/\" ;
BUSBITCHARS \"[]\" ;
DESIGN cts_tree ;
UNITS DISTANCE MICRONS 1000 ;
DIEAREA ( 0 0 ) ( 40000 30000 ) ;
COMPONENTS 3 ;
  - ckbuf CKBUF + PLACED ( 18000 4000 ) N ;
  - ffa DFF + PLACED ( 4000 24000 ) N ;
  - ffb DFF + PLACED ( 32000 24000 ) N ;
END COMPONENTS
END DESIGN
";

/// \`ffa -> ffb\` through \`ckbuf\`, latencies 0.08 and 0.15.
fn tree_report() -> String {
    let side = |at: f64, ff: &str, last: f64| {
        row("clock clk (rise edge)", at, at, "")
            + &row("clk (in)", 0.0, at, "r")
            + &row("ckbuf/A (CKBUF)", 0.01, at + 0.01, "r")
            + &row("ckbuf/Y (CKBUF)", 0.05, at + 0.06, "r")
            + &row(&format!("{ff}/CK (DFF)"), last, at + 0.06 + last, "r")
    };
    let capture = side(2.0, "ffb", 0.09) + &row("library setup time", -0.10, 2.05, "");
    block(
        "ffa",
        "ffb",
        "max",
        &side(0.0, "ffa", 0.02),
        &capture,
        Some(0.2),
    )
}

#[test]
fn layout_tree_draws_exact_edges_diverging_colours_and_extremes() {
    let lef = parse_lef_str(TREE_LEF).unwrap();
    let stack = PdkStack::from_preset(PdkPreset::Sky130);
    let l = parse_def_with_stack(TREE_DEF, "cts_tree", Some(&lef), &stack).unwrap();
    let c = cts(&tree_report());
    assert_eq!(skew(&c, 0), (0.08, 0.15, 0.07));

    let mut scene = l.export_scene(None).unwrap();
    let base = scene.max_base_z();
    let bounds = scene.bounds;
    let r = apply_cts_to_layout(&mut scene, &l, None, Some(&c), 0, true);
    assert_eq!(
        kinds(&r),
        [
            (Some(cell(&l, "ffa")), Some(ExactLeaf)),
            (Some(cell(&l, "ffb")), Some(ExactLeaf)),
        ]
    );
    assert_eq!(scene.bounds, bounds);
    assert_eq!(skew_z(&scene), base + 25);
    let center = |n: &str| l.components[comp(&l, n)].bbox.center();
    let (a, b) = (center("ffa"), center("ffb"));
    let dots = dots(&scene);
    assert_eq!(dots.iter().map(|d| d.0).collect::<Vec<_>>(), [a, b]);
    let (early, late) = (dots[0].1, dots[1].1);
    assert!(
        early.b > early.r + 100,
        "early sink is cyan-blue: {early:?}"
    );
    assert!(late.r > late.b + 100, "late sink is orange-red: {late:?}");
    // Buffer output to each sink, in the sink's colour; A -> Y stays inside one cell.
    let buf = center("ckbuf");
    assert_eq!(lines(&scene), [(vec![buf, a], early), (vec![buf, b], late)]);
    let t = texts(&scene);
    for want in [
        "CTS clk max rise: 2 sinks 0.08-0.15ns, skew 0.07ns observed",
        "path skew +0.07ns = capture 0.15 - launch 0.08 (helps setup, hurts hold)",
        "MIN 0.08ns",
        "MAX 0.15ns",
    ] {
        assert!(t.contains(&want.to_string()), "{want} in {t:?}");
    }
    let skew_items = scene
        .items
        .iter()
        .filter(|i| i.layer == LayerId::CLOCK_SKEW);
    assert!(skew_items.clone().all(|i| i.design_ref.is_none()));
    let count = scene.items.len();

    // A custom 5000 base stack: re-applying replaces and stays on top.
    scene.layers[0].z_order = 5000;
    apply_cts_to_layout(&mut scene, &l, None, Some(&c), 0, false);
    assert_eq!(skew_z(&scene), 5025);
    assert_eq!(scene.items.len(), count);
    // Off: the layer goes even though nothing is drawn.
    apply_cts_to_layout(&mut scene, &l, None, None, 0, true);
    assert!(no_skew_layer(&scene));
}

#[test]
fn icc2_sinks_on_one_block_share_one_range_label_and_never_bridge() {
    let c = cts(&read("synopsys/alu_cts_timing.rpt"));
    let merged = "MIN/MAX 2 sinks 0.08-0.13ns".to_string();
    let extremes = |t: &[String]| {
        t.iter()
            .filter(|t| t.contains("MIN") || t.contains("MAX"))
            .count()
    };

    // No LEF: u_rf is its placement point.
    let bare = icc2(false);
    let mut scene = bare.export_scene(None).unwrap();
    let r = apply_cts_to_layout(&mut scene, &bare, None, Some(&c), 0, true);
    let rf = Some(cell(&bare, "u_rf"));
    assert_eq!(kinds(&r), [(rf, Some(ProjectedOwner)); 2]);
    let origin = chip_to_world(bare.components[comp(&bare, "u_rf")].origin_um);
    assert_eq!(
        dots(&scene).iter().map(|d| d.0).collect::<Vec<_>>(),
        [origin]
    );
    // cts_buf_0/1 are not in the DEF: no line skips over them to u_rf.
    assert!(lines(&scene).is_empty());
    let t = texts(&scene);
    assert!(t.contains(&merged), "{t:?}");
    assert_eq!(extremes(&t), 1);

    // LEF: the centre of u_rf's world box.
    let l = icc2(true);
    let mut scene = l.export_scene(None).unwrap();
    apply_cts_to_layout(&mut scene, &l, None, Some(&c), 0, true);
    let center = l.components[comp(&l, "u_rf")].bbox.center();
    assert_eq!(
        dots(&scene).iter().map(|d| d.0).collect::<Vec<_>>(),
        [center]
    );
    assert!(texts(&scene).contains(&merged));

    // Split: the keys the cross-probed scene selects by.
    let d = hier();
    let t = top(&d);
    let xprobe = CrossProbeMap::build(&d, t, &l);
    let mut split = l.query_viewport(l.bounds, 8.0, None, Some(&xprobe));
    let r = apply_cts_to_layout(&mut split, &l, Some((&d, t, &xprobe)), Some(&c), 0, true);
    assert_eq!(
        kinds(&r),
        [(Some(inst(&d, t, "u_rf")), Some(ProjectedOwner)); 2]
    );
    assert_eq!(dots(&split).len(), 1);
}

#[test]
fn schematic_shows_leaf_sinks_apart_and_projected_ones_together() {
    let c = cts(&read("synopsys/alu_cts_timing.rpt"));
    let root = HierarchyPath::default();

    // Flat netlist: both flip-flops are leaves.
    let d = synth();
    let t = top(&d);
    let mut sch = layout_module(&d, t);
    let bounds = sch.bounds;
    let r = apply_cts_to_schematic(&mut sch, &d, t, &root, Some(&c), 0, true);
    let (r0, r1) = (inst(&d, t, "u_rf/U_REG_0"), inst(&d, t, "u_rf/U_REG_1"));
    assert_eq!(
        kinds(&r),
        [(Some(r0), Some(ExactLeaf)), (Some(r1), Some(ExactLeaf))]
    );
    assert_eq!(skew_z(&sch), 915);
    assert_eq!(sch.bounds, bounds);
    assert_eq!(dots(&sch).len(), 2);
    let labels = texts(&sch);
    assert!(labels.contains(&"MIN 0.08ns".to_string()), "{labels:?}");
    assert!(labels.contains(&"MAX 0.13ns".to_string()));
    // clk resolves, cts_buf_0 does not: no line from the port to the flip-flops.
    assert!(lines(&sch).is_empty());

    // The hold path shows its own cohort.
    apply_cts_to_schematic(&mut sch, &d, t, &root, Some(&c), 1, true);
    let labels = texts(&sch);
    assert!(
        labels.contains(&"CTS clk min rise: 2 sinks 0.09-0.11ns, skew 0.02ns observed".to_string())
    );
    assert!(labels.iter().any(|l| l.starts_with("path skew -0.02ns")));

    // RTL hierarchy: both project onto u_rf, one label.
    let h = hier();
    let ht = top(&h);
    let mut sch = layout_module(&h, ht);
    let r = apply_cts_to_schematic(&mut sch, &h, ht, &root, Some(&c), 0, true);
    assert_eq!(
        kinds(&r),
        [(Some(inst(&h, ht, "u_rf")), Some(ProjectedOwner)); 2]
    );
    assert_eq!(dots(&sch).len(), 1);
    assert!(texts(&sch).contains(&"MIN/MAX 2 sinks 0.08-0.13ns".to_string()));

    apply_cts_to_schematic(&mut sch, &h, ht, &root, None, 0, true);
    assert!(no_skew_layer(&sch));
}
