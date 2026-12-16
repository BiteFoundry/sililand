//! Track L2-A: streaming IEEE 1364-2005 VCD parser, hierarchical scope matcher,
//! and the 8-cycle fixtures/synopsys/alu_sim.vcd learning stimulus.

use std::path::{Path, PathBuf};

use sililand::ir::{Design, DesignRef, HierarchyPath, ModuleId};
use sililand::vcd::{
    BitState, LogicVal, SignalSeriesId, VcdData, VcdDesignLink, load_vcd, parse_vcd,
};
use sililand::verilog::{ParseOptions, parse_verilog};
use smol_str::SmolStr;

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(rel)
}

fn parse(text: &str) -> VcdData {
    parse_vcd(text.as_bytes()).unwrap()
}

fn parse_err(text: &[u8]) -> String {
    format!("{:#}", parse_vcd(text).unwrap_err())
}

fn alu_vcd() -> VcdData {
    load_vcd(&fixture("synopsys/alu_sim.vcd")).unwrap()
}

fn design(rel: &str) -> (Design, ModuleId) {
    let design = parse_verilog(&ParseOptions {
        paths: vec![fixture(rel)],
        ..Default::default()
    })
    .unwrap();
    let top = design.find_module("alu_top").unwrap();
    (design, top)
}

/// Series of the signal `name` declared directly in the dot-joined `scope`.
fn series(vcd: &VcdData, scope: &str, name: &str) -> SignalSeriesId {
    (vcd.signals().iter())
        .find(|s| vcd.scope_path(s.scope()).join(".") == scope && s.name == name)
        .unwrap_or_else(|| panic!("no VCD signal {scope}.{name}"))
        .series
}

fn changes(vcd: &VcdData, id: SignalSeriesId) -> Vec<(u64, String)> {
    vcd.changes(id)
        .map(|(t, v)| (t, v.format_compact().to_string()))
        .collect()
}

fn ch(list: &[(u64, &str)]) -> Vec<(u64, String)> {
    list.iter().map(|&(t, v)| (t, v.to_string())).collect()
}

fn link_at(vcd: &VcdData, design: &Design, top: ModuleId, inst: Option<&str>) -> VcdDesignLink {
    let mut path = HierarchyPath::default();
    if let Some(name) = inst {
        let module = design.module(top);
        path.push(module.instances.iter().find(|i| i.name == name).unwrap().id);
    }
    VcdDesignLink::match_module(vcd, design, top, &path)
}

fn names(link: &VcdDesignLink) -> Vec<&str> {
    link.matched
        .iter()
        .map(|m| m.display_name.as_str())
        .collect()
}

fn scope(scope: &[SmolStr]) -> Vec<&str> {
    scope.iter().map(SmolStr::as_str).collect()
}

#[test]
fn headers_span_lines_and_share_lines() {
    let vcd = parse(
        "$date today $end $version tool 1.0 $end $timescale\n 100\n ps\n $end\n\
         $scope module top $end $var wire 1 ! clk $end\n\
         $var\nwire\n8\n\"\ndata\n[7:0]\n$end $upscope $end $enddefinitions $end\n\
         #0 1! b1010 \" #5 0!\n",
    );
    assert_eq!(
        (vcd.timescale_num, vcd.timescale_unit.as_str()),
        (100, "ps")
    );
    let paths: Vec<_> = (vcd.signals().iter())
        .map(|s| vcd.scope_path(s.scope()))
        .collect();
    let sigs: Vec<_> = (vcd.signals().iter().zip(&paths))
        .map(|(s, path)| {
            (
                scope(path),
                s.name.as_str(),
                s.bit_range.as_deref(),
                s.width,
            )
        })
        .collect();
    assert_eq!(
        sigs,
        [
            (vec!["top"], "clk", None, 1),
            (vec!["top"], "data", Some("[7:0]"), 8)
        ]
    );
    assert_eq!(vcd.timestamps(), [0, 5]);
    assert_eq!(changes(&vcd, SignalSeriesId(0)), ch(&[(0, "1"), (5, "0")]));
    assert_eq!(changes(&vcd, SignalSeriesId(1)), ch(&[(0, "0xA")]));

    for (spec, num, unit) in [("1ns", 1, "ns"), ("10 us", 10, "us"), ("10", 10, "")] {
        let vcd = parse(&format!("$timescale {spec} $end $enddefinitions $end"));
        assert_eq!(
            (vcd.timescale_num, vcd.timescale_unit.as_str()),
            (num, unit)
        );
    }
}

#[test]
fn timescale_zero_is_rejected() {
    for spec in ["0 ps", "0ns", "0"] {
        let err = parse_err(format!("$timescale {spec} $end $enddefinitions $end").as_bytes());
        assert!(
            err.contains("line 1: $timescale factor must not be 0"),
            "{err}"
        );
    }
}

#[test]
fn identifier_codes_are_case_sensitive_and_may_be_hash_or_end() {
    let vcd = parse(
        "$var wire 1 # a $end $var wire 4 $end b $end\n\
         $var wire 1 aB c $end $var wire 1 Ab d $end $enddefinitions $end\n\
         #0 1# b0101 $end 1aB 0Ab\n\
         #7 0# b1x $end\n",
    );
    let id = |name: &str| series(&vcd, "", name);
    assert_eq!(changes(&vcd, id("a")), ch(&[(0, "1"), (7, "0")]));
    assert_eq!(changes(&vcd, id("b")), ch(&[(0, "0x5"), (7, "4'b001x")]));
    assert_eq!(changes(&vcd, id("c")), ch(&[(0, "1")]));
    assert_eq!(changes(&vcd, id("d")), ch(&[(0, "0")]));
    assert_eq!(vcd.timestamps(), [0, 7]);
}

#[test]
fn single_bit_indices_and_escaped_names_are_preserved() {
    let vcd = parse(
        "$scope module top $end\n\
         $var wire 1 ! sig [0] $end\n\
         $var wire 1 \" sig [1] $end\n\
         $var wire 4 # \\foo[3:0] $end\n\
         $var wire 1 % bar[2] $end\n\
         $var wire 8 & baz[7:0] $end\n\
         $upscope $end $enddefinitions $end\n",
    );
    let sigs: Vec<_> = (vcd.signals().iter())
        .map(|s| (s.name.as_str(), s.bit_range.as_deref(), s.series))
        .collect();
    assert_eq!(
        sigs,
        [
            ("sig", Some("[0]"), SignalSeriesId(0)),
            ("sig", Some("[1]"), SignalSeriesId(1)),
            ("\\foo[3:0]", None, SignalSeriesId(2)),
            ("bar", Some("[2]"), SignalSeriesId(3)),
            ("baz", Some("[7:0]"), SignalSeriesId(4)),
        ]
    );
}

#[test]
fn real_variables_are_skipped_and_their_values_consumed() {
    let vcd = parse(
        "$var real 64 ! temp $end $var realtime 64 \" rt $end $var wire 1 # w $end\n\
         $enddefinitions $end\n\
         #0 r1.5 ! R2.25 \" 1# #10 r3.0 ! 0#\n",
    );
    assert_eq!(vcd.signals().len(), 1);
    assert_eq!(vcd.series_count(), 1);
    assert_eq!(vcd.signals()[0].name, "w");
    assert_eq!(changes(&vcd, SignalSeriesId(0)), ch(&[(0, "1"), (10, "0")]));
}

#[test]
fn truncated_or_malformed_input_reports_the_line() {
    let decl = "$var real 64 ! t $end $var wire 1 \" w $end $var wire 2 # v $end\n\
                $enddefinitions $end\n";
    for (body, want) in [
        ("#0\nr1.5", "line 4: real value has no identifier"),
        ("#0\n1", "line 4: value `1` has no identifier"),
        ("#0\nb10", "line 4: vector value `b10` has no identifier"),
        ("#0\n#x1", "line 4: invalid timestamp `#x1`"),
        ("#0\nq\"", "line 4: unexpected `q\"` in VCD body"),
    ] {
        let err = parse_err(format!("{decl}{body}").as_bytes());
        assert!(err.contains(want), "{body:?}: {err}");
    }
    for (text, want) in [
        (
            "$scope module a $end\n$var wire 1 ! x $end\n",
            "line 2: missing $enddefinitions",
        ),
        ("$upscope $end", "line 1: $upscope without open $scope"),
        (
            "$comment never closed\n",
            "line 1: $comment has no closing $end",
        ),
        (
            "$var wire 1 !\n",
            "line 1: unexpected end of file, expected $var reference",
        ),
    ] {
        let err = parse_err(text.as_bytes());
        assert!(err.contains(want), "{text:?}: {err}");
    }
    let err = parse_err(b"$date \xff\xfe $end");
    assert!(err.contains("line 1: reading VCD"), "{err}");

    let missing = fixture("synopsys/no_such.vcd");
    let err = format!("{:#}", load_vcd(&missing).unwrap_err());
    assert!(err.contains("no_such.vcd"), "{err}");
}

#[test]
fn all_four_dump_blocks_record_values() {
    let vcd = parse(
        "$var wire 1 ! a $end $var wire 2 \" b $end $enddefinitions $end\n\
         #0 $dumpvars 0! b01 \" $end\n\
         #10 $dumpoff x! bxx \" $end\n\
         #20 $dumpon 1! b10 \" $end\n\
         #30 $dumpall 1! b10 \" $end\n\
         $comment #35 0! not a change $end\n\
         #40 0!\n",
    );
    assert_eq!(vcd.timestamps(), [0, 10, 20, 30, 40]);
    assert_eq!(
        changes(&vcd, SignalSeriesId(0)),
        ch(&[(0, "0"), (10, "X"), (20, "1"), (40, "0")])
    );
    assert_eq!(
        changes(&vcd, SignalSeriesId(1)),
        ch(&[(0, "0x1"), (10, "X"), (20, "0x2")])
    );
}

#[test]
fn out_of_order_and_duplicate_times_are_normalized() {
    let decl = "$var wire 1 ! a $end $enddefinitions $end\n";
    let vcd = parse(&format!("{decl}#10 0! #30 0! #20 1!"));
    assert_eq!(vcd.timestamps(), [10, 20, 30]);
    assert_eq!(
        changes(&vcd, SignalSeriesId(0)),
        ch(&[(10, "0"), (20, "1"), (30, "0")])
    );

    let vcd = parse(&format!("{decl}#0 0! #5 1! #5 0!"));
    assert_eq!(vcd.timestamps(), [0, 5]);
    assert_eq!(changes(&vcd, SignalSeriesId(0)), ch(&[(0, "0")]));

    let vcd = parse(&format!("{decl}#0 0! #5 #5 0! #8 1!"));
    assert_eq!(vcd.timestamps(), [0, 5, 8]);
    assert_eq!(changes(&vcd, SignalSeriesId(0)), ch(&[(0, "0"), (8, "1")]));
    assert_eq!(vcd.prev_change(SignalSeriesId(0), 8), Some(0));
    assert_eq!(vcd.next_change(SignalSeriesId(0), 0), Some(8));
}

#[test]
fn time_zero_is_added_only_for_changes_before_the_first_timestamp() {
    let decl = "$var wire 1 ! a $end $enddefinitions $end\n";
    let vcd = parse(&format!("{decl}#50 1! #60 0!"));
    assert_eq!(vcd.timestamps(), [50, 60]);
    assert_eq!(vcd.start_time(), 50);

    let vcd = parse(&format!("{decl}$dumpvars 0! $end #10 1!"));
    assert_eq!(vcd.timestamps(), [0, 10]);
    assert_eq!(changes(&vcd, SignalSeriesId(0)), ch(&[(0, "0"), (10, "1")]));
}

#[test]
fn single_and_empty_timestamp_files_parse() {
    let decl = "$var wire 1 ! a $end $enddefinitions $end\n";
    let vcd = parse(&format!("{decl}#0\n"));
    assert_eq!(vcd.timestamps(), [0]);
    assert_eq!((vcd.start_time(), vcd.end_time()), (0, 0));

    let vcd = parse(decl);
    assert!(vcd.timestamps().is_empty());
    assert!(vcd.changes(SignalSeriesId(0)).next().is_none());
    assert_eq!(vcd.value_at(SignalSeriesId(0), 0), LogicVal::x(1));
}

#[test]
fn vectors_wider_than_64_bits_are_wide_values() {
    let vcd = parse("$var wire 70 ! w $end $enddefinitions $end\n#0 b1 ! #1 bz0_1 !\n");
    let id = SignalSeriesId(0);
    let first = vcd.value_at(id, 0);
    assert!(matches!(first, LogicVal::Wide(_)));
    assert_eq!(first.width(), 70);
    assert_eq!(first.format_compact(), "0x1");
    let second = vcd.value_at(id, 1);
    assert_eq!(second.format_binary(), format!("70'b{}01", "z".repeat(68)));
    assert_eq!(second.bit_state(), BitState::BusZ);
    assert_eq!(second.bit_at(0), Some(LogicVal::scalar('1')));
}

#[test]
fn root_scope_tie_breaks_prefer_the_real_dut() {
    let (design, top) = design("verilog/02_alu_hier.v");
    let ports = "$var wire 1 ! clk $end $var wire 32 \" instr [31:0] $end\n\
                 $var wire 32 # result_out [31:0] $end $var wire 1 $ zero_flag $end\n";

    // tb_alu and tb_alu.dut share all four ports; dut has the u_dec/u_rf/u_alu children.
    let vcd = parse(&format!(
        "$scope module tb_alu $end {ports} $scope module dut $end {ports}\n\
         $scope module u_dec $end $var wire 32 \" instr [31:0] $end $upscope $end\n\
         $scope module u_rf $end $var wire 1 ! clk $end $upscope $end\n\
         $scope module u_alu $end $var wire 1 $ zero $end $upscope $end\n\
         $upscope $end $upscope $end $enddefinitions $end"
    ));
    let link = link_at(&vcd, &design, top, None);
    assert_eq!(scope(&link.root_scope), ["tb_alu", "dut"]);
    assert_eq!(names(&link), ["clk", "instr", "result_out", "zero_flag"]);

    // A scope named like the top module beats an earlier wrapper.
    let vcd = parse(&format!(
        "$scope module tb $end $scope module wrap $end {ports} $upscope $end\n\
         $scope module alu_top $end {ports} $upscope $end $upscope $end $enddefinitions $end"
    ));
    let root = link_at(&vcd, &design, top, None).root_scope;
    assert_eq!(scope(&root), ["tb", "alu_top"]);

    // Then a DUT-like name, and otherwise the first declared scope.
    let vcd = parse(&format!(
        "$scope module tb $end $scope module inst $end {ports} $upscope $end\n\
         $scope module UUT $end {ports} $upscope $end $upscope $end $enddefinitions $end"
    ));
    let root = link_at(&vcd, &design, top, None).root_scope;
    assert_eq!(scope(&root), ["tb", "UUT"]);
    let vcd = parse(&format!(
        "$scope module a $end {ports} $upscope $end\n\
         $scope module b $end {ports} $upscope $end $enddefinitions $end"
    ));
    assert_eq!(scope(&link_at(&vcd, &design, top, None).root_scope), ["a"]);
}

#[test]
fn flat_vcd_matches_at_the_empty_root_scope() {
    let (design, top) = design("verilog/02_alu_hier.v");
    let vcd = parse(
        "$var wire 1 ! clk $end $var wire 32 \" instr $end $var wire 32 # op_a [31:0] $end\n\
         $var wire 1 $ instr [0] $end $enddefinitions $end\n#0 1! b101 \" b11 #\n",
    );
    let link = link_at(&vcd, &design, top, None);
    assert!(link.root_scope.is_empty() && link.target_scope.is_empty());
    // `instr [0]` is the single bit `instr[0]`, not the `instr` bus.
    assert_eq!(names(&link), ["clk", "instr", "op_a"]);
    let instr = DesignRef::Port(top, design.module(top).find_port("instr").unwrap());
    assert_eq!(link.series_for(instr), Some(SignalSeriesId(1)));
}

#[test]
fn alu_sim_fixture_matches_02_alu_hier_rtl_every_cycle() {
    let vcd = alu_vcd();
    assert_eq!((vcd.timescale_num, vcd.timescale_unit.as_str()), (1, "ns"));
    assert_eq!(
        vcd.timestamps(),
        (0..=160).step_by(10).collect::<Vec<u64>>()
    );
    // 14 identifier codes; tb_alu, u_dec, u_rf and u_alu only alias them.
    assert_eq!((vcd.signals().len(), vcd.series_count()), (37, 14));

    let known = |name: &str, t: u64| match vcd.value_at(series(&vcd, "tb_alu.dut", name), t) {
        LogicVal::Bits64 { val, xz: 0, .. } => Some(val),
        _ => None,
    };
    let field = |instr: u64, lsb: u32, bits: u32| (instr >> lsb) & ((1 << bits) - 1);
    let mut regs: [Option<u64>; 32] = [None; 32];
    let mut prev = None;
    for &t in vcd.timestamps() {
        let clk = known("clk", t).unwrap();
        assert_eq!(clk, (t / 10) % 2, "clk at #{t}");
        // Rising edge: u_rf latches the result computed in the cycle before.
        if let Some(p) = prev.filter(|_| clk == 1)
            && known("reg_we", p) == Some(1)
        {
            regs[known("rd", p).unwrap() as usize] = known("alu_result", p);
        }
        if t == 10 {
            regs[..5].copy_from_slice(&[0, 5, 3, 0x14, 0x16].map(Some));
        }
        let instr = known("instr", t).unwrap();
        let op = field(instr, 28, 4);
        let (rs1, rs2, rd) = (
            field(instr, 23, 5),
            field(instr, 18, 5),
            field(instr, 13, 5),
        );
        assert_eq!(known("alu_op", t), Some(op), "alu_op at #{t}");
        assert_eq!(known("rs1", t), Some(rs1), "rs1 at #{t}");
        assert_eq!(known("rs2", t), Some(rs2), "rs2 at #{t}");
        assert_eq!(known("rd", t), Some(rd), "rd at #{t}");
        assert_eq!(known("reg_we", t), Some(instr & 1), "reg_we at #{t}");
        let (a, b) = (regs[rs1 as usize], regs[rs2 as usize]);
        assert_eq!(known("op_a", t), a, "op_a at #{t}");
        assert_eq!(known("op_b", t), b, "op_b at #{t}");
        let y = a.zip(b).map(|(a, b)| {
            if op == 0 {
                (a + b) & 0xFFFF_FFFF
            } else {
                a ^ b
            }
        });
        assert_eq!(known("alu_result", t), y, "alu_result at #{t}");
        assert_eq!(known("result_out", t), y, "result_out at #{t}");
        let zero = y.map(|y| u64::from(y == 0));
        assert_eq!(known("zero_flag", t), zero, "zero_flag at #{t}");
        let bit0 = |r: Option<u64>| r.map(|r| r & 1);
        assert_eq!(
            known("\\u_rf/regs[0][0]", t),
            bit0(regs[0]),
            "regs[0][0] at #{t}"
        );
        assert_eq!(
            known("\\u_rf/regs[1][0]", t),
            bit0(regs[1]),
            "regs[1][0] at #{t}"
        );
        prev = Some(t);
    }
    let expect = [0xF, 5, 3, 0x14, 0x16, 0x8, 0xA, 0xC, 0xF, 0x0, 0x2A].map(Some);
    assert_eq!(regs[..11], expect);

    let instr = series(&vcd, "tb_alu.dut", "instr");
    let words: Vec<_> = changes(&vcd, instr).into_iter().map(|(_, v)| v).collect();
    assert_eq!(
        words,
        [
            "0x0",
            "0x88A001",
            "0x84C001",
            "0x3040001",
            "0x1008E001",
            "0x33050001",
            "0x13192001",
            "0x1914001"
        ]
    );
    let r00 = series(&vcd, "tb_alu.dut", "\\u_rf/regs[0][0]");
    assert_eq!(changes(&vcd, r00), ch(&[(0, "X"), (10, "0"), (70, "1")]));
    let zero = series(&vcd, "tb_alu.dut", "zero_flag");
    assert_eq!(vcd.value_at(zero, 130).format_compact(), "1");
    let result = series(&vcd, "tb_alu.dut", "result_out");
    assert_eq!(vcd.value_at(result, 150).format_compact(), "0x2A");
}

#[test]
fn alu_sim_links_to_rtl_top_and_drilled_children() {
    let (design, top) = design("verilog/02_alu_hier.v");
    let vcd = alu_vcd();

    let link = link_at(&vcd, &design, top, None);
    assert_eq!(scope(&link.root_scope), ["tb_alu", "dut"]);
    assert_eq!(scope(&link.target_scope), ["tb_alu", "dut"]);
    assert_eq!(
        names(&link),
        [
            "clk",
            "instr",
            "result_out",
            "zero_flag",
            "alu_op",
            "rs1",
            "rs2",
            "rd",
            "reg_we",
            "op_a",
            "op_b",
            "alu_result"
        ]
    );
    let m = design.module(top);
    let clk_port = DesignRef::Port(top, m.find_port("clk").unwrap());
    let clk_net = DesignRef::Net(top, m.find_net("clk").unwrap());
    assert!(link.matched[0].is_port());
    assert_eq!(link.matched[0].net_ref, Some(clk_net));
    assert_eq!(
        (link.index_of(clk_port), link.index_of(clk_net)),
        (Some(0), Some(0))
    );
    let alu_result = DesignRef::Net(top, m.find_net("alu_result").unwrap());
    let alu_result = link.series_for(alu_result).unwrap();
    assert_eq!(vcd.value_at(alu_result, 150).format_compact(), "0x2A");

    let dec = link_at(&vcd, &design, top, Some("u_dec"));
    assert_eq!(scope(&dec.target_scope), ["tb_alu", "dut", "u_dec"]);
    assert_eq!(
        names(&dec),
        ["instr", "alu_op", "rs1", "rs2", "rd", "reg_we"]
    );

    // Aliased child ports keep their own names but share the parent series.
    let rf = link_at(&vcd, &design, top, Some("u_rf"));
    assert_eq!(
        names(&rf),
        ["clk", "we", "rs1", "rs2", "rd", "wdata", "rdata1", "rdata2"]
    );
    assert_eq!(rf.matched[5].series, alu_result);

    let alu = link_at(&vcd, &design, top, Some("u_alu"));
    assert_eq!(scope(&alu.target_scope), ["tb_alu", "dut", "u_alu"]);
    assert_eq!(names(&alu), ["op", "a", "b", "y", "zero"]);
    let DesignRef::Port(alu_mod, _) = alu.matched[0].design_ref else {
        panic!("u_alu ports come first");
    };
    assert_eq!(design.module(alu_mod).name, "alu_core");
    assert_eq!(alu.matched[3].series, alu_result);
    assert_eq!(
        vcd.value_at(alu.matched[4].series, 130).format_compact(),
        "1"
    );
}

#[test]
fn alu_sim_links_to_gate_netlist_escaped_nets() {
    let (design, top) = design("synopsys/alu_syn.vg");
    let vcd = alu_vcd();
    let link = link_at(&vcd, &design, top, None);
    assert_eq!(scope(&link.root_scope), ["tb_alu", "dut"]);
    let got = names(&link);
    assert_eq!(got[..4], ["clk", "instr", "result_out", "zero_flag"]);
    for name in [
        "alu_op",
        "op_a",
        "alu_result",
        "u_rf/regs[0][0]",
        "u_rf/regs[1][0]",
    ] {
        assert!(got.contains(&name), "{name} not matched: {got:?}");
    }
    let m = design.module(top);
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
fn direct_names_win_over_relative_paths() {
    let (design, top) = design("synopsys/alu_syn.vg");
    // regs[0][0] is dumped both flattened in dut and inside u_rf; regs[1][0] only inside u_rf.
    let vcd = parse(
        "$scope module tb $end $scope module dut $end\n\
         $var wire 1 ! clk $end $var wire 1 A \\u_rf/regs[0][0] $end\n\
         $scope module u_rf $end $var wire 1 B regs[0][0] $end $var wire 1 C regs[1][0] $end\n\
         $upscope $end $upscope $end $upscope $end $enddefinitions $end\n",
    );
    let link = link_at(&vcd, &design, top, None);
    assert_eq!(scope(&link.target_scope), ["tb", "dut"]);
    let m = design.module(top);
    let net = |name: &str| DesignRef::Net(top, m.find_net(name).unwrap());
    let id = |scope: &str, name: &str| series(&vcd, scope, name);
    assert_eq!(
        link.series_for(net("u_rf/regs[0][0]")),
        Some(id("tb.dut", "\\u_rf/regs[0][0]"))
    );
    assert_eq!(
        link.series_for(net("u_rf/regs[1][0]")),
        Some(id("tb.dut.u_rf", "regs[1]"))
    );
}
