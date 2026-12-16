//! Phase G3A: logic cones through the two-pass CSR (scalar and split bit
//! groups), the per-kind `CompareMap` tables and their `set_matches`, and
//! `load_spef` read on a second thread for large regular files.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use flate2::Compression;
use flate2::write::GzEncoder;
use sililand::io::install_read_counter;
use sililand::ir::{Design, DesignRef, InstanceId, ModuleId, PortId};
use sililand::phys::{SpefSummary, load_spef, parse_spef};
use sililand::schematic::{CompareMap, ConeDir, ConeResult, compute_cone};
use sililand::verilog::parse_verilog_str;

fn parse(src: &str) -> Design {
    let design = parse_verilog_str(src, "g3a.v", None).unwrap();
    assert!(design.diagnostics.is_empty(), "{:?}", design.diagnostics);
    design
}

fn inst(d: &Design, m: ModuleId, name: &str) -> DesignRef {
    let i = d.module(m).instances.iter().find(|i| i.name == name);
    DesignRef::Instance(m, i.unwrap_or_else(|| panic!("no instance {name}")).id)
}

fn port(d: &Design, m: ModuleId, name: &str) -> DesignRef {
    DesignRef::Port(m, d.module(m).find_port(name).unwrap())
}

fn net(d: &Design, m: ModuleId, name: &str) -> DesignRef {
    DesignRef::Net(m, d.module(m).find_net(name).unwrap())
}

fn ids(refs: impl IntoIterator<Item = DesignRef>) -> HashSet<InstanceId> {
    (refs.into_iter())
        .map(|r| match r {
            DesignRef::Instance(_, id) => id,
            other => panic!("{other:?}"),
        })
        .collect()
}

// ---- logic cones ---------------------------------------------------------

const CHAIN: usize = 300;

/// `a` through `CHAIN` inverters to `y`, scalar nets only.
fn chain() -> String {
    let mut s = String::from("module chain(input a, output y);\n");
    for i in 0..CHAIN - 1 {
        let _ = writeln!(s, "  wire n{i};");
    }
    s.push_str("  not g0(n0, a);\n");
    for i in 1..CHAIN - 1 {
        let _ = writeln!(s, "  not g{i}(n{i}, n{});", i - 1);
    }
    let _ = writeln!(s, "  not g{}(y, n{});\nendmodule", CHAIN - 1, CHAIN - 2);
    s
}

#[test]
fn a_scalar_chain_cone_reaches_every_stage() {
    let d = parse(&chain());
    let m = d.find_module("chain").unwrap();
    let all: HashSet<InstanceId> = d.module(m).instances.iter().map(|i| i.id).collect();
    assert_eq!(all.len(), CHAIN);
    let (a, y) = (port(&d, m, "a"), port(&d, m, "y"));
    let out = compute_cone(&d, m, a, ConeDir::Fanout, false);
    assert_eq!((&out.fanout_instances, out.fanout_depth), (&all, CHAIN));
    assert_eq!(out.fanout_nets.len(), CHAIN + 1);
    assert_eq!(ids([]), out.fanout_seq_stops);
    let inp = compute_cone(&d, m, y, ConeDir::Fanin, false);
    assert_eq!((&inp.fanin_instances, inp.fanin_depth), (&all, CHAIN));
    let ports = |c: &HashSet<PortId>| c.iter().map(|&p| DesignRef::Port(m, p)).collect::<Vec<_>>();
    assert_eq!(
        (ports(&out.fanout_ports), ports(&inp.fanin_ports)),
        (vec![y], vec![a])
    );
    // From the middle: each side of the seed, which is in neither.
    let mid = inst(&d, m, &format!("g{}", CHAIN / 2));
    let both = compute_cone(&d, m, mid, ConeDir::Both, false);
    assert_eq!(
        (both.fanin_depth, both.fanout_depth),
        (CHAIN / 2, CHAIN / 2 - 1)
    );
    let mut seen = ids([mid]);
    seen.extend(&both.fanin_instances);
    seen.extend(&both.fanout_instances);
    assert_eq!(seen, all);
    let net_mid = net(&d, m, &format!("n{}", CHAIN / 2));
    let from_net = compute_cone(&d, m, net_mid, ConeDir::Both, false);
    assert_eq!(from_net.fanin_depth + from_net.fanout_depth, CHAIN);
}

#[test]
fn split_bit_groups_keep_a_cone_on_its_bits() {
    let d = parse(
        "module bits(input a, input c, input [3:0] d, output y, output [1:0] q);
           wire [1:0] b;
           not ga(b[0], a);
           not gb(b[1], c);
           not gy(y, b[1]);
           assign q = d[2:1];
         endmodule",
    );
    let m = d.find_module("bits").unwrap();
    let cone = |seed, dir| compute_cone(&d, m, seed, dir, false);
    let inp = cone(port(&d, m, "y"), ConeDir::Fanin);
    assert_eq!(
        inp.fanin_instances,
        ids([inst(&d, m, "gy"), inst(&d, m, "gb")]),
        "b[0] stays out"
    );
    assert_eq!(inp.fanin_depth, 2);
    let out = cone(port(&d, m, "a"), ConeDir::Fanout);
    assert_eq!(out.fanout_instances, ids([inst(&d, m, "ga")]));
    assert!(out.fanout_ports.is_empty(), "{out:?}");
    let q: ConeResult = cone(net(&d, m, "q"), ConeDir::Fanin);
    assert!(q.fanin_instances.is_empty() && q.fanin_depth == 0);
    assert!(q.fanin_ports.contains(&d.module(m).find_port("d").unwrap()));
}

// ---- CompareMap --------------------------------------------------------------

const RTL: &str = "
    module leaf(input i, output o);
      assign o = i;
    endmodule
    module top(input a, input [1:0] b, output y);
      wire t;
      leaf u_a(.i(a), .o(t));
      leaf u_b(.i(t), .o(y));
    endmodule";

const GATE: &str = "
    module top(input a, input [1:0] b, output y);
      wire t, z;
      not \\u_a/U1 (t, a);
      not \\u_b/U1 (y, t);
      and \\u_b/U2 (z, b[0], b[1]);
      not U9 (z, a);
    endmodule";

fn designs() -> (Design, ModuleId, Design, ModuleId) {
    let (rtl, gate) = (parse(RTL), parse(GATE));
    let (rt, gt) = (
        rtl.find_module("top").unwrap(),
        gate.find_module("top").unwrap(),
    );
    (rtl, rt, gate, gt)
}

/// Both directions agree and the unmatched counts are the instances without a link.
fn assert_consistent(map: &CompareMap, rtl: &Design, gate: &Design) {
    let (rm, gm) = (rtl.module(map.rtl_module), gate.module(map.gate_module));
    let mut unmatched_rtl = 0;
    for i in &rm.instances {
        let r = DesignRef::Instance(map.rtl_module, i.id);
        let gates = map.gate_matches(r);
        unmatched_rtl += usize::from(gates.is_empty());
        for &g in gates {
            assert_eq!(map.rtl_owner(g), Some(r), "{g:?}");
        }
    }
    let mut unmatched_gate = 0;
    for g in &gm.instances {
        let g = DesignRef::Instance(map.gate_module, g.id);
        match map.rtl_owner(g) {
            Some(r) => assert!(map.gate_matches(r).contains(&g), "{g:?} of {r:?}"),
            None => unmatched_gate += 1,
        }
    }
    assert_eq!(
        (map.unmatched_rtl, map.unmatched_gate),
        (unmatched_rtl, unmatched_gate)
    );
}

#[test]
fn compare_keeps_each_kind_in_its_own_table() {
    let (rtl, rt, gate, gt) = designs();
    assert_ne!(rt, gt, "the module ids differ, so a wrong-side ref is seen");
    let map = CompareMap::build(&rtl, rt, &gate, gt);
    assert_consistent(&map, &rtl, &gate);
    assert_eq!(
        (map.unmatched_rtl, map.unmatched_gate),
        (0, 1),
        "U9; nets and ports uncounted"
    );
    // Instance 0, port 0 and net 0 on each side share an id and nothing else.
    let zero = [
        DesignRef::Instance(rt, InstanceId(0)),
        DesignRef::Port(rt, PortId(0)),
        net(&rtl, rt, "a"),
    ];
    let want = [
        inst(&gate, gt, "u_a/U1"),
        port(&gate, gt, "a"),
        net(&gate, gt, "a"),
    ];
    for (r, g) in zero.into_iter().zip(want) {
        assert_eq!(map.gate_matches(r), [g], "{r:?}");
        assert_eq!(map.rtl_owner(g), Some(r), "{g:?}");
    }
    assert_eq!(
        map.gate_matches(inst(&rtl, rt, "u_b")),
        [inst(&gate, gt, "u_b/U1"), inst(&gate, gt, "u_b/U2")]
    );
    assert_eq!(
        map.gate_matches(port(&rtl, rt, "b")),
        [port(&gate, gt, "b")]
    );
    // Refs of the other side, past the end or of no kind find nothing.
    for r in [
        DesignRef::Instance(gt, InstanceId(0)),
        DesignRef::Instance(rt, InstanceId(99)),
        DesignRef::Module(rt),
    ] {
        assert!(map.gate_matches(r).is_empty(), "{r:?}");
    }
    for g in [
        DesignRef::Instance(rt, InstanceId(0)),
        DesignRef::Instance(gt, InstanceId(99)),
        DesignRef::Net(gt, sililand::ir::NetId(99)),
        DesignRef::PhysicalCell(0),
    ] {
        assert_eq!(map.rtl_owner(g), None, "{g:?}");
    }
    assert_eq!(map, CompareMap::build(&rtl, rt, &gate, gt));
    assert_eq!(map.clone(), map);
    assert_ne!(map, CompareMap::empty(rt, gt));
}

#[test]
fn compare_takes_the_last_of_equal_rtl_names() {
    let (mut rtl, rt, gate, gt) = designs();
    rtl.modules[rt.index()].instances[1].name = "u_a".into();
    let map = CompareMap::build(&rtl, rt, &gate, gt);
    let (first, last) = (
        DesignRef::Instance(rt, InstanceId(0)),
        DesignRef::Instance(rt, InstanceId(1)),
    );
    assert!(map.gate_matches(first).is_empty());
    assert_eq!(map.gate_matches(last), [inst(&gate, gt, "u_a/U1")]);
    assert_eq!((map.unmatched_rtl, map.unmatched_gate), (1, 3));
    assert_consistent(&map, &rtl, &gate);
}

#[test]
fn set_matches_moves_links_and_keeps_both_sides_and_counts() {
    let (rtl, rt, gate, gt) = designs();
    let built = CompareMap::build(&rtl, rt, &gate, gt);
    let mut map = built.clone();
    let (u_a, u_b) = (inst(&rtl, rt, "u_a"), inst(&rtl, rt, "u_b"));
    let g = |name| inst(&gate, gt, name);
    let (a1, b1, b2) = (g("u_a/U1"), g("u_b/U1"), g("u_b/U2"));

    map.set_matches(u_a, &[b2, a1]);
    assert_eq!(map.gate_matches(u_a), [b2, a1], "in the order given");
    assert_eq!(map.gate_matches(u_b), [b1], "b2 left its old owner");
    assert_eq!(map.rtl_owner(b2), Some(u_a));
    assert_consistent(&map, &rtl, &gate);
    assert_ne!(map, built);

    map.set_matches(u_b, &[]);
    assert_eq!((map.rtl_owner(b1), map.gate_matches(u_b)), (None, &[][..]));
    assert_eq!((map.unmatched_rtl, map.unmatched_gate), (1, 2));
    assert_consistent(&map, &rtl, &gate);

    map.set_matches(u_a, &[a1]);
    map.set_matches(u_b, &[b1, b2]);
    assert_consistent(&map, &rtl, &gate);
    assert_eq!(map, built, "the same links again");

    // Ports move the same way and leave the instance counts alone.
    let (pa, pb) = (port(&rtl, rt, "a"), port(&rtl, rt, "b"));
    let gb = port(&gate, gt, "b");
    map.set_matches(pa, &[gb]);
    assert_eq!(map.rtl_owner(gb), Some(pa));
    assert!(map.gate_matches(pb).is_empty());
    assert_eq!(map.rtl_owner(port(&gate, gt, "a")), None);
    assert_eq!((map.unmatched_rtl, map.unmatched_gate), (0, 1));
}

// ---- SPEF ----------------------------------------------------------------------

/// A scratch directory removed when dropped, pass or fail.
struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn temp_dir(tag: &str) -> TempDir {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("perf_g3_csr_spef_{tag}_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    TempDir(dir)
}

/// `nets` named nets with scattered values, so gzip leaves it large.
fn spef_text(nets: usize) -> String {
    let mut s = String::from("*SPEF \"IEEE 1481-1998\"\n*DESIGN \"g3a\"\n");
    s.push_str("*DIVIDER /\n*C_UNIT 1 FF\n*R_UNIT 1 OHM\n*NAME_MAP\n");
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    for i in 1..=nets {
        let tag = next() % 0xFFFF_FFFF;
        let _ = writeln!(s, "*{i} u_{tag:x}/n_{i}[{}]", i % 8);
    }
    for i in 1..=nets {
        let (c, cf, r, rf) = (next() % 100, next() % 1000, next() % 1000, next() % 100);
        let _ = writeln!(
            s,
            "*D_NET *{i} {c}.{cf:03}\n*CONN\n*I *{i}:1 I\n*RES\n1 *{i}:1 *{i}:2 {r}.{rf:02}\n*END\n"
        );
    }
    s
}

fn gz(bytes: &[u8]) -> Vec<u8> {
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(bytes).unwrap();
    enc.finish().unwrap()
}

/// `load_spef(path)` and the bytes it read from disk.
fn counted(path: &Path) -> (anyhow::Result<SpefSummary>, u64) {
    let counter = Arc::new(AtomicU64::new(0));
    let _counting = install_read_counter(counter.clone());
    let out = load_spef(path);
    (out, counter.load(Ordering::Relaxed))
}

#[test]
fn load_spef_reads_large_files_ahead_with_the_same_result_and_count() {
    let dir = temp_dir("same");
    let text = spef_text(20_000);
    let want = parse_spef(text.as_bytes()).unwrap();
    let small_text = spef_text(50);
    let files = [
        ("big.spef", text.as_bytes().to_vec(), &want),
        ("big.spef.gz", gz(text.as_bytes()), &want),
        (
            "small.spef",
            small_text.as_bytes().to_vec(),
            &parse_spef(small_text.as_bytes()).unwrap(),
        ),
        (
            "small.spef.gz",
            gz(small_text.as_bytes()),
            &parse_spef(small_text.as_bytes()).unwrap(),
        ),
    ];
    assert!(
        files[0].1.len() >= 1 << 20 && files[1].1.len() >= 64 << 10,
        "both read ahead"
    );
    assert!(files[3].1.len() < 64 << 10, "read in place");
    for (name, bytes, want) in &files {
        let path = dir.0.join(name);
        fs::write(&path, bytes).unwrap();
        let (got, read) = counted(&path);
        assert_eq!(&got.unwrap(), *want, "{name}");
        assert_eq!(read, bytes.len() as u64, "{name}: every byte on disk, once");
    }
}

#[test]
fn load_spef_read_ahead_keeps_its_error_context() {
    let dir = temp_dir("error");
    let mut text = spef_text(20_000);
    let line = text.lines().count() + 1;
    text.push_str("*D_NET *1 1.0\n*RES\n");
    let bad = dir.0.join("bad.spef");
    fs::write(&bad, &text).unwrap();
    let e = format!("{:#}", counted(&bad).0.unwrap_err());
    assert!(
        e.contains("invalid SPEF file") && e.contains("bad.spef"),
        "{e}"
    );
    assert!(
        e.contains(&format!("line {line}: *D_NET")) && e.contains("missing *END"),
        "{e}"
    );

    // A wrong gzip checksum fails after the records before it.
    let mut packed = gz(spef_text(20_000).as_bytes());
    let crc = packed.len() - 8;
    packed[crc] ^= 0xFF;
    let corrupt = dir.0.join("corrupt.spef.gz");
    fs::write(&corrupt, &packed).unwrap();
    let e = format!("{:#}", counted(&corrupt).0.unwrap_err());
    assert!(
        e.contains("invalid SPEF file") && e.contains("corrupt.spef.gz"),
        "{e}"
    );

    let missing = dir.0.join("missing.spef");
    let e = format!("{:#}", counted(&missing).0.unwrap_err());
    assert!(
        e.contains("cannot open SPEF file") && e.contains("missing.spef"),
        "{e}"
    );
}
