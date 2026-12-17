//! Track L3-A: the 10 built-in lab lessons load purely in memory and match the
//! same fixtures loaded from disk, plus the in-memory Verilog edge cases.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sililand::ir::{Design, DesignRef, HierarchyPath, ModuleId, SourceSpan};
use sililand::lab::{
    LAB_LESSONS, LessonPayload, LoadedLesson, find_lesson, format_lesson_list, lesson_sim_metadata,
    load_lesson,
};
use sililand::phys::{
    CrossProbeMap, DrcReport, PdkStack, PhysCellDef, PhysRef, PhysicalLayout, SpefSummary,
    load_def_with_stack, load_drc, load_lef, load_oasis_with_stack, load_spef,
};
use sililand::schematic::CompareMap;
use sililand::sim::SimMetadata;
use sililand::sta::StaBundle;
use sililand::tui::{LoadConfig, ViewerOptions};
use sililand::vcd::{VcdData, VcdDesignLink, load_vcd};
use sililand::verilog::{parse_verilog_str, parse_verilog_strs, parse_verilog_strs_with_sim_meta};
use smol_str::SmolStr;

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(rel)
}

fn lesson(id: u8) -> LoadedLesson {
    let loaded = load_lesson(id).unwrap_or_else(|e| panic!("lesson {id}: {e:#}"));
    assert_eq!(*loaded.lesson, LAB_LESSONS[usize::from(id - 1)]);
    assert_eq!(loaded.lesson.guide.id, id);
    loaded
}

fn schematic(loaded: LoadedLesson) -> (Design, ViewerOptions) {
    match loaded.payload {
        LessonPayload::Schematic(design) => (design, loaded.options),
        LessonPayload::Layout { .. } => panic!("lesson {} is a layout", loaded.lesson.guide.id),
    }
}

type Layout = (PhysicalLayout, Option<(Design, CrossProbeMap)>);

fn layout(loaded: LoadedLesson) -> (Layout, ViewerOptions) {
    match loaded.payload {
        LessonPayload::Layout { phys, rtl } => ((*phys, rtl), loaded.options),
        LessonPayload::Schematic(_) => panic!("lesson {} is a schematic", loaded.lesson.guide.id),
    }
}

/// Which of show_pg, sta, spef, drc, compare and vcd a lesson sets.
fn present(o: &ViewerOptions) -> [bool; 6] {
    [
        o.show_pg,
        o.sta.is_some(),
        o.spef.is_some(),
        o.drc.is_some(),
        o.compare.is_some(),
        o.vcd.is_some(),
    ]
}

fn file_name(s: &str) -> SmolStr {
    SmolStr::new(Path::new(s).file_name().unwrap().to_string_lossy())
}

/// The design with every source span naming only its file, as the embedded
/// lessons' virtual files do.
fn virtual_spans(mut design: Design) -> Design {
    let rename = |span: &mut Option<SourceSpan>| {
        if let Some(s) = span {
            s.file = Arc::from(Path::new(&*file_name(&s.file.to_string_lossy())));
        }
    };
    for m in &mut design.modules {
        rename(&mut m.source_span);
        for i in &mut m.instances {
            rename(&mut i.source_span);
        }
    }
    design
}

fn disk_rtl() -> Design {
    let design = LoadConfig {
        paths: vec![fixture("verilog/02_alu_hier.v")],
        ..LoadConfig::default()
    }
    .load()
    .unwrap();
    virtual_spans(design)
}

fn disk_gate() -> Design {
    let design = LoadConfig {
        paths: vec![fixture("synopsys/alu_syn.vg")],
        lib: vec![fixture("synopsys/mini_stdcell.lib")],
        ..LoadConfig::default()
    }
    .load()
    .unwrap();
    virtual_spans(design)
}

fn disk_vcd() -> VcdData {
    load_vcd(&fixture("synopsys/alu_sim.vcd")).unwrap()
}

fn disk_spef() -> SpefSummary {
    load_spef(&fixture("synopsys/alu.spef")).unwrap()
}

fn disk_drc() -> DrcReport {
    load_drc(&fixture("synopsys/alu_drc.rve")).unwrap()
}

fn disk_def() -> PhysicalLayout {
    let stack = PdkStack::from_layer_map_file(&fixture("synopsys/mini_pdk.tf")).unwrap();
    let lef = load_lef(&[fixture("layout/alu_sky130.lef")]).unwrap();
    load_def_with_stack(&fixture("synopsys/alu_icc2.def"), Some(&lef), &stack).unwrap()
}

fn top(design: &Design) -> ModuleId {
    let top = design.primary_top().unwrap();
    assert_eq!(design.module(top).name, "alu_top");
    top
}

fn counts(design: &Design) -> (usize, usize, usize) {
    let m = design.module(top(design));
    (design.modules.len(), m.instances.len(), m.nets.len())
}

/// The embedded STA bundle against the disk one, the sources named by file.
fn assert_sta_matches_disk(sta: &StaBundle) {
    let mut disk = StaBundle::load(
        Some(&fixture("synopsys/alu_timing.rpt")),
        Some(&fixture("synopsys/alu.sdc")),
        Some(&fixture("synopsys/alu.sdf")),
    )
    .unwrap();
    let (timing, sdc, sdf) = (
        disk.timing.as_mut().unwrap(),
        disk.sdc.as_mut().unwrap(),
        disk.sdf.as_mut().unwrap(),
    );
    timing.source = file_name(&timing.source);
    sdc.source = file_name(&sdc.source);
    sdf.source = file_name(&sdf.source);
    assert_eq!(sta.timing, disk.timing);
    assert_eq!(sta.sdc, disk.sdc);
    assert_eq!(sta.sdf, disk.sdf);
}

fn assert_same_layout(a: &PhysicalLayout, b: &PhysicalLayout) {
    assert_eq!(a.title, b.title);
    assert_eq!(a.top_cell, b.top_cell);
    assert_eq!(a.bounds, b.bounds);
    assert_eq!(a.layers, b.layers);
    assert!(a.iter_components().eq(b.iter_components()));
    assert_eq!(a.nets, b.nets);
    assert_eq!(
        (a.divider_char, a.bus_bit_chars),
        (b.divider_char, b.bus_bit_chars)
    );
    assert_eq!(a.die_map, b.die_map);
    assert_eq!(a.cells.len(), b.cells.len());
    for (x, y) in a.cells.iter().zip(&b.cells) {
        assert_eq!(x.name, y.name);
        assert_eq!(x.local_bbox, y.local_bbox);
        assert_eq!(
            x.shapes().collect::<Vec<_>>(),
            y.shapes().collect::<Vec<_>>()
        );
        let refs =
            |l: &PhysicalLayout, c: &PhysCellDef| c.decoded_refs(&l.cells).collect::<Vec<_>>();
        assert_eq!(refs(a, x), refs(b, y));
        assert_eq!(x.shape_tree.size(), y.shape_tree.size(), "{}", x.name);
    }
}

/// The DEF Split of lessons 4 and 6: layout, gate netlist and cross-probes.
fn assert_def_split(layout: Layout) -> Design {
    let (phys, rtl) = layout;
    assert_same_layout(&phys, &disk_def());
    assert_eq!(phys.title, "alu_top");
    assert_eq!(
        (
            phys.cells.len(),
            phys.components.len(),
            phys.nets.len(),
            phys.layers.len()
        ),
        (4, 5, 14, 13)
    );
    assert!(phys.die_map.is_some());
    for c in &phys.cells {
        assert_eq!(c.shape_tree.size(), c.shape_count(), "{} unindexed", c.name);
    }

    let (design, xprobe) = rtl.expect("DEF Split carries the gate netlist");
    assert_eq!(design, disk_gate());
    let top = top(&design);
    let disk = CrossProbeMap::build(&design, top, &disk_def());
    assert_eq!(xprobe.module_id, Some(top));
    assert_eq!(xprobe, disk);
    assert_eq!(xprobe.phys_len(), disk.phys_len());

    let m = design.module(top);
    let comp = (phys.components.iter())
        .position(|c| c.inst_name == r"u_alu/u_add\/0")
        .unwrap();
    let DesignRef::Instance(_, inst) = xprobe.resolve(PhysRef::Component(comp as u32)) else {
        panic!("u_alu/u_add\\/0 matches no instance");
    };
    assert_eq!(m.instance(inst).name, "u_alu/u_add/0");
    let net = (phys.nets.iter())
        .position(|n| n.net_name == r"alu_result\[0\]")
        .unwrap();
    let DesignRef::Net(_, net) = xprobe.resolve(PhysRef::Net(net as u32)) else {
        panic!("alu_result\\[0\\] matches no net");
    };
    assert_eq!(m.net(net).name, "alu_result");
    design
}

fn link_names(vcd: &VcdData, design: &Design, inst: Option<&str>) -> (VcdDesignLink, Vec<String>) {
    let top = top(design);
    let mut path = HierarchyPath::default();
    if let Some(name) = inst {
        let module = design.module(top);
        path.push(module.instances.iter().find(|i| i.name == name).unwrap().id);
    }
    let link = VcdDesignLink::match_module(vcd, design, top, &path);
    let names = (link.matched.iter())
        .map(|m| m.display_name.to_string())
        .collect();
    (link, names)
}

#[test]
fn find_lesson_takes_numbers_and_slugs() {
    for (i, lesson) in LAB_LESSONS.iter().enumerate() {
        let id = lesson.guide.id;
        assert_eq!(usize::from(id), i + 1);
        assert_eq!(find_lesson(&id.to_string()).unwrap(), lesson);
        assert_eq!(find_lesson(lesson.guide.slug).unwrap(), lesson);
        let shouted = format!("  {}\t", lesson.guide.slug.to_ascii_uppercase());
        assert_eq!(find_lesson(&shouted).unwrap(), lesson);
    }
    assert_eq!(find_lesson(" 6 ").unwrap().guide.slug, "full");
    assert_eq!(find_lesson("Rtl-Sim").unwrap().guide.id, 1);

    assert_eq!(find_lesson("7").unwrap().guide.slug, "sandbox");
    assert_eq!(find_lesson(" XSEC ").unwrap().guide.id, 8);

    assert_eq!(find_lesson("9").unwrap().guide.slug, "rv32i");
    assert_eq!(find_lesson(" PnR ").unwrap().guide.id, 10);

    for bad in ["0", "11", "", "rtl", "lesson 1", "-1", "256"] {
        let err = format!("{:#}", find_lesson(bad).unwrap_err());
        for slug in [
            "rtl-sim", "compare", "sta", "rc", "tapeout", "full", "sandbox", "xsec", "rv32i", "pnr",
        ] {
            assert!(err.contains(slug), "{bad:?}: {err}");
        }
        assert!(err.contains("1-10"), "{bad:?}: {err}");
        assert!(err.contains("sililand lab --list"), "{bad:?}: {err}");
        assert!(!err.contains('\n'), "{bad:?}: {err}");
    }
}

#[test]
fn load_lesson_rejects_ids_outside_1_to_10() {
    for id in [0, 11, u8::MAX] {
        let Err(err) = load_lesson(id) else {
            panic!("lesson {id} loaded");
        };
        let err = format!("{err:#}");
        assert!(
            err.contains(&format!("invalid lab lesson id {id}")),
            "{err}"
        );
        assert!(err.contains("1..=10"), "{err}");
    }
}

#[test]
fn lesson_list_names_every_lesson_and_how_to_run_one() {
    let list = format_lesson_list();
    for lesson in &LAB_LESSONS {
        let g = &lesson.guide;
        let line = (list.lines())
            .find(|l| l.contains(&format!("[{}]", g.id)))
            .unwrap_or_else(|| panic!("lesson {} missing:\n{list}", g.id));
        for part in [g.slug, g.title, g.summary] {
            assert!(line.contains(part), "{part:?} not in {line:?}");
        }
    }
    for run in [
        "sililand lab ",
        "sililand lab 1 ",
        "sililand lab full ",
        "sililand lab sandbox ",
        "sililand lab xsec ",
        "sililand lab rv32i ",
        "sililand lab pnr ",
    ] {
        assert!(list.contains(run), "{run:?} missing:\n{list}");
    }
}

#[test]
fn lesson_1_rtl_with_vcd_links_rtl_sub_scopes() {
    let (rtl, options) = schematic(lesson(1));
    assert_eq!(present(&options), [false, false, false, false, false, true]);
    assert_eq!(rtl, disk_rtl());
    assert_eq!(counts(&rtl), (4, 3, 12));
    let vcd = options.vcd.unwrap();
    assert_eq!(vcd, disk_vcd());

    let (link, names) = link_names(&vcd, &rtl, None);
    assert_eq!(link.root_scope, ["tb_alu", "dut"]);
    assert_eq!(names.len(), 12);
    assert_eq!(names[..4], ["clk", "instr", "result_out", "zero_flag"]);
    for (inst, want) in [
        (
            "u_dec",
            &["instr", "alu_op", "rs1", "rs2", "rd", "reg_we"][..],
        ),
        (
            "u_rf",
            &["clk", "we", "rs1", "rs2", "rd", "wdata", "rdata1", "rdata2"],
        ),
        ("u_alu", &["op", "a", "b", "y", "zero"]),
    ] {
        let (link, names) = link_names(&vcd, &rtl, Some(inst));
        assert_eq!(link.target_scope, ["tb_alu", "dut", inst]);
        assert_eq!(names, want, "{inst}");
        let disk = link_names(&disk_vcd(), &disk_rtl(), Some(inst)).0;
        assert_eq!(link, disk, "{inst}");
    }
}

#[test]
fn lesson_2_compares_rtl_with_the_gate_netlist() {
    let (rtl, options) = schematic(lesson(2));
    assert_eq!(present(&options), [false, false, false, false, true, false]);
    assert_eq!(rtl, disk_rtl());
    let (gate, gate_top) = options.compare.unwrap();
    assert_eq!(gate, disk_gate());
    assert_eq!(gate.module(gate_top).name, "alu_top");
    assert_eq!(gate_top, gate.primary_top().unwrap());

    let rtl_top = top(&rtl);
    let map = CompareMap::build(&rtl, rtl_top, &gate, gate_top);
    let disk = CompareMap::build(&disk_rtl(), rtl_top, &disk_gate(), gate_top);
    assert_eq!(map, disk);
    assert_eq!(
        (map.unmatched_rtl, map.unmatched_gate),
        (disk.unmatched_rtl, disk.unmatched_gate)
    );
    let m = rtl.module(rtl_top);
    for inst in &m.instances {
        let r = DesignRef::Instance(rtl_top, inst.id);
        let gates = map.gate_matches(r);
        assert!(!gates.is_empty(), "{} has no gates", inst.name);
        for &g in gates {
            assert_eq!(map.rtl_owner(g), Some(r));
        }
    }
}

#[test]
fn lesson_3_gate_netlist_with_sta_sdc_sdf() {
    let (gate, options) = schematic(lesson(3));
    assert_eq!(present(&options), [false, true, false, false, false, false]);
    assert_eq!(gate, disk_gate());
    assert_eq!(counts(&gate), (10, 27, 30));
    assert_eq!(gate.cell_lib.as_ref().unwrap().len(), 18);

    let sta = options.sta.unwrap();
    assert_sta_matches_disk(&sta);
    let timing = sta.timing.as_ref().unwrap();
    assert_eq!(timing.source, "alu_timing.rpt");
    let slacks: Vec<String> = (timing.paths.iter())
        .map(|p| format!("{:+.3}", p.slack_ns))
        .collect();
    assert_eq!(slacks, ["-0.420", "+1.150", "-0.080"]);
    assert!(!sta.sdc.as_ref().unwrap().clocks.is_empty());
    assert_eq!(sta.sdf.as_ref().unwrap().cells.len(), 11);
}

#[test]
fn lesson_4_def_split_with_spef() {
    let (layout, options) = layout(lesson(4));
    assert_eq!(present(&options), [false, false, true, false, false, false]);
    assert_def_split(layout);
    let spef = options.spef.unwrap();
    assert_eq!(spef, disk_spef());
    assert_eq!(spef.nets.len(), 12);
}

#[test]
fn lesson_5_oasis_tapeout_with_drc() {
    let ((phys, rtl), options) = layout(lesson(5));
    assert_eq!(present(&options), [false, false, false, true, false, false]);
    assert!(rtl.is_none());
    let stack = PdkStack::from_layer_map_file(&fixture("synopsys/mini_pdk.map")).unwrap();
    let disk = load_oasis_with_stack(&fixture("synopsys/alu_top.oas"), None, &stack).unwrap();
    assert_same_layout(&phys, &disk);
    assert_eq!(phys.title, "alu_top");
    assert_eq!(
        (
            phys.cells.len(),
            phys.component_count(),
            phys.nets.len(),
            phys.layers.len()
        ),
        (5, 6, 0, 6)
    );
    assert!(phys.die_map.is_some());
    let top = &phys.cells[phys.top_cell];
    assert!(
        top.decoded_refs(&phys.cells)
            .any(|r| (r.cols(), r.rows()) == (30, 6))
    );

    let drc = options.drc.unwrap();
    assert_eq!(drc, disk_drc());
    assert_eq!((drc.rules.len(), drc.violations.len()), (4, 4));
}

#[test]
fn lesson_6_full_stack_links_vcd_to_gate_top() {
    let (layout, options) = layout(lesson(6));
    assert_eq!(present(&options), [false, true, true, true, false, true]);
    let gate = assert_def_split(layout);
    assert_sta_matches_disk(options.sta.as_ref().unwrap());
    assert_eq!(options.spef.unwrap(), disk_spef());
    assert_eq!(options.drc.unwrap(), disk_drc());
    let vcd = options.vcd.unwrap();
    assert_eq!(vcd, disk_vcd());

    let (link, names) = link_names(&vcd, &gate, None);
    assert_eq!(link.root_scope, ["tb_alu", "dut"]);
    assert_eq!(names[..4], ["clk", "instr", "result_out", "zero_flag"]);
    for name in [
        "alu_op",
        "op_a",
        "alu_result",
        "u_rf/regs[0][0]",
        "u_rf/regs[1][0]",
    ] {
        assert!(
            names.iter().any(|n| n == name),
            "{name} not matched: {names:?}"
        );
    }
    let top = top(&gate);
    let m = gate.module(top);
    let value = |name: &str, t: u64| {
        let net = DesignRef::Net(top, m.find_net(name).unwrap());
        vcd.value_at(link.series_for(net).unwrap(), t)
            .format_compact()
    };
    assert_eq!(value("u_rf/regs[0][0]", 10), "0");
    assert_eq!(value("u_rf/regs[0][0]", 70), "1");
    assert_eq!(value("u_rf/regs[1][0]", 10), "1");
    assert_eq!(value("op_a", 140), "0x14");
}

#[test]
fn lesson_7_sandbox_is_the_bare_gate_netlist() {
    let (gate, options) = schematic(lesson(7));
    assert_eq!(present(&options), [false; 6]);
    assert_eq!(gate, disk_gate());
    assert!(!LAB_LESSONS[6].prefers_color_surface);
}

#[test]
fn lesson_8_xsec_is_the_bare_def_with_spef_and_drc() {
    let ((phys, rtl), options) = layout(lesson(8));
    assert_eq!(present(&options), [false, false, true, true, false, false]);
    // The cut line reads the layout alone: no RTL, no cross-probes.
    assert!(rtl.is_none());
    assert_same_layout(&phys, &disk_def());
    assert_eq!(options.spef.unwrap(), disk_spef());
    assert_eq!(options.drc.unwrap(), disk_drc());
    assert!(LAB_LESSONS[7].prefers_color_surface);
}

#[test]
fn lesson_9_rv32i_is_the_four_file_directory_load() {
    let (rtl, options) = schematic(lesson(9));
    assert_eq!(present(&options), [false; 6]);
    assert!(!LAB_LESSONS[8].prefers_color_surface);
    let dir = fixture("verilog/04_rv32i_mini");
    let disk = LoadConfig {
        paths: vec![dir.clone()],
        ..LoadConfig::default()
    }
    .load()
    .unwrap();
    assert_eq!(rtl, virtual_spans(disk));
    let top = rtl.primary_top().unwrap();
    assert_eq!(rtl.module(top).name, "rv32i_top");
    let leaves = rtl.modules.iter().filter(|m| m.kind.is_leaf()).count();
    assert_eq!((rtl.modules.len() - leaves, leaves), (11, 2));

    // Every module's span names its own file and the line it starts on.
    for m in rtl.modules.iter().filter(|m| !m.kind.is_leaf()) {
        let span = m.source_span.as_ref().unwrap();
        let text = std::fs::read_to_string(dir.join(&*span.file)).unwrap();
        let line = text.lines().nth(span.line - 1).unwrap();
        assert!(line.starts_with(&format!("module {}", m.name)), "{span:?}");
    }

    // The sandbox refuses the two clocked modules by name.
    let behavioral = lesson_sim_metadata(9).behavioral_modules;
    assert_eq!(
        behavioral,
        HashSet::from(["pc_reg".into(), "rv_regfile".into()])
    );
}

#[test]
fn lesson_10_pnr_is_the_bare_gate_netlist_with_its_flip_flops() {
    let (gate, options) = schematic(lesson(10));
    assert_eq!(present(&options), [false; 6]);
    assert_eq!(gate, disk_gate());
    assert!(LAB_LESSONS[9].prefers_color_surface);
    assert!(!lesson_sim_metadata(10).seq_cells.is_empty());
}

#[test]
fn parse_verilog_strs_carries_macros_and_keeps_earlier_files() {
    // A macro of the first source names the second's module.
    let files = [
        ("defs.vh", "`define LEAF leaf\n"),
        (
            "leaf.v",
            "module `LEAF(input a, output y);\n  assign y = a;\nendmodule\n",
        ),
    ];
    let design = parse_verilog_strs(&files, None).unwrap();
    let names: Vec<&str> = design.modules.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["leaf"]);

    // The second source falls back to sv-parser after its first module; the
    // first source's module stays, and each module names its own file.
    let a = "module a(input x, output y);\n  assign y = x;\nendmodule\n";
    let b = "module b1(input x, output y);\n  assign y = x;\nendmodule\nmodule b2(input clk, input d, output reg q);\n  always @(posedge clk) q <= d;\nendmodule\n";
    let mut meta = SimMetadata::default();
    let design =
        parse_verilog_strs_with_sim_meta(&[("a.v", a), ("b.v", b)], None, &mut meta).unwrap();
    let spans: Vec<(&str, &Path, usize)> = (design.modules.iter())
        .map(|m| {
            let s = m.source_span.as_ref().unwrap();
            (m.name.as_str(), &*s.file, s.line)
        })
        .collect();
    assert_eq!(
        spans,
        [
            ("a", Path::new("a.v"), 1),
            ("b1", Path::new("b.v"), 1),
            ("b2", Path::new("b.v"), 4)
        ]
    );
    assert_eq!(meta.behavioral_modules, HashSet::from(["b2".into()]));

    // No source, and a broken one after a good one, are errors naming it.
    let err = format!("{:#}", parse_verilog_strs(&[], None).unwrap_err());
    assert!(err.contains("no Verilog modules"), "{err}");
    let broken = "module broken(input a\n  wire ;\nendmodule\n";
    let err = parse_verilog_strs(&[("a.v", a), ("broken.v", broken)], None).unwrap_err();
    let err = format!("{err:#}");
    assert!(err.starts_with("broken.v:"), "{err}");
    assert!(err.contains("syntax error"), "{err}");
}

#[test]
fn parse_verilog_str_names_a_virtual_file() {
    let name = "virtual_lab.v";
    assert!(!Path::new(name).exists());
    let src = std::fs::read_to_string(fixture("verilog/02_alu_hier.v")).unwrap();
    let design = parse_verilog_str(&src, name, None).unwrap();
    let top = top(&design);
    let span = design.module(top).source_span.as_ref().unwrap();
    assert_eq!((&*span.file, span.line), (Path::new(name), 47));
    for inst in &design.module(top).instances {
        let span = inst.source_span.as_ref().unwrap();
        assert_eq!(&*span.file, Path::new(name), "{}", inst.name);
    }
}

#[test]
fn parse_verilog_str_rejects_empty_and_broken_input() {
    for empty in ["", "  \n// nothing here\n"] {
        let err = format!(
            "{:#}",
            parse_verilog_str(empty, "empty_virtual.v", None).unwrap_err()
        );
        assert!(err.contains("empty_virtual.v"), "{err}");
    }
    let broken = "module ok(input a, output y);\n  assign y = a;\nendmodule\nmodule broken(input a\n  wire ;\nendmodule\n";
    let err = format!(
        "{:#}",
        parse_verilog_str(broken, "broken_virtual.v", None).unwrap_err()
    );
    let at = err
        .strip_prefix("broken_virtual.v:")
        .unwrap_or_else(|| panic!("no virtual file in {err:?}"));
    let mut parts = at.splitn(3, ':');
    let (line, col) = (parts.next().unwrap(), parts.next().unwrap());
    assert!(line.parse::<usize>().unwrap() >= 4, "{err}");
    assert!(col.parse::<usize>().is_ok(), "{err}");
    assert!(err.contains("syntax error"), "{err}");
}

#[test]
fn parse_verilog_str_ignores_includes() {
    let include = "nonexistent_virtual_file.vh";
    assert!(!Path::new(include).exists());
    let src = format!(
        "`include \"{include}\"\nmodule leaf(input a, output y);\n  assign y = a;\nendmodule\n"
    );
    let design = parse_verilog_str(&src, "include_virtual.v", None).unwrap();
    let top = design.primary_top().unwrap();
    assert_eq!(design.module(top).name, "leaf");
    assert!(design.diagnostics.is_empty());
}
