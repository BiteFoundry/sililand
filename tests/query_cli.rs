//! Phase K4: headless `sililand query` — its four modes as text and JSON,
//! Search's own matches and paths, strict lookups and exit codes 0/1/2.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::{env, fs};

use serde_json::{Value, json};

const VG: &str = "fixtures/synopsys/alu_syn.vg";
const LIB: &str = "fixtures/synopsys/mini_stdcell.lib";
const HIER: &str = "fixtures/verilog/02_alu_hier.v";

/// A declared, a Liberty, a LEF, an inferred and an unknown pin direction,
/// and a register only `--infer-pins` names.
const FIVE: &str = "module sub (input wire a, output wire y);
  assign y = a;
endmodule
module top (input wire clk, input wire a, output wire y, output wire z);
  wire n0, n1, n2;
  sub u_sub (.a(a), .y(n0));
  INV_X1 u_inv (.A(n0), .Y(n1));
  BB u_bb (.A(n1), .Y(n2), .FOO(clk));
  DFFQX1 u_ff (.D(n2), .CK(clk), .Q(z));
  assign y = n2;
endmodule
";

const BB_LEF: &str = "VERSION 5.8 ;
MACRO BB
  CLASS CORE ;
  SIZE 1 BY 1 ;
  PIN A
    DIRECTION INPUT ;
  END A
END BB
END LIBRARY
";

/// Instances whose flattened names hold a `/` inside one level.
const NESTED: &str = r"module leaf (input wire a, output wire y);
  assign y = a;
endmodule
module mid (input wire a, output wire y);
  wire n0;
  leaf u_l0 (.a(a), .y(n0));
  leaf \u_l1/x  (.a(n0), .y(y));
endmodule
module top (input wire a, output wire y);
  mid u_m (.a(a), .y(y));
endmodule
";

const BUS_LIB: &str = r#"library (t) {
  type (bus2) { base_type : array; data_type : bit; bit_width : 2; bit_from : 1; bit_to : 0; }
  cell (REG2) {
    bus (D) {
      bus_type : bus2;
      direction : input;
      pin (D[1]) { }
      pin (D[0]) { }
    }
    bus (Q) { bus_type : bus2; direction : output; }
    pin (CK) { direction : input; clock : true; }
  }
}"#;

const BUS_TOP: &str = r"module top (input clk, input [1:0] d, output [1:0] q);
  wire n0;
  REG2 r0 (.\D[0] (n0), .CK(clk), .Q(q));
  REG2 r1 (.D(d), .CK(clk));
  assign n0 = d[0];
endmodule
";

/// Two instances one plain name names: `u_dec/x` and `u_dec\/x`.
const TWINS: &str = r"module top (input wire a, output wire y, output wire z);
  INV_X1 \u_dec/x  (.A(a), .Y(y));
  INV_X1 \u_dec\/x  (.A(a), .Y(z));
endmodule
";

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn query(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sililand"))
        .arg("query")
        .args(args)
        .current_dir(root())
        .env_remove("TMUX")
        .output()
        .unwrap()
}

/// The stdout of a query that exits 0.
fn ok(args: &[&str]) -> String {
    let o = query(args);
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(0), "{args:?}: {err}");
    String::from_utf8(o.stdout).unwrap()
}

/// The answer of a `--format json` query, which is all its stdout holds.
fn json(args: &[&str]) -> Value {
    let out = ok(&[args, &["--format", "json"]].concat());
    serde_json::from_str(&out).unwrap_or_else(|e| panic!("{args:?}: {e}\n{out}"))
}

/// The exit code and stderr of a refused query, which writes no stdout.
fn refused(args: &[&str]) -> (i32, String) {
    let o = query(args);
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.is_empty(), "{args:?} wrote stdout: {out}");
    (
        o.status.code().unwrap(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

/// A new directory of `files` (name, text) under the system temp dir.
fn temp(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = env::temp_dir().join(format!("sililand_query_{}_{name}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    for (file, text) in files {
        fs::write(dir.join(file), text).unwrap();
    }
    dir
}

fn s(path: &Path) -> &str {
    path.to_str().unwrap()
}

/// The (name, dir, source) of each pin of an `--info` instance.
fn pins(info: &Value) -> Vec<(String, String, String)> {
    let field = |p: &Value, k: &str| p[k].as_str().unwrap().to_owned();
    (info["pins"].as_array().unwrap().iter())
        .map(|p| (field(p, "name"), field(p, "dir"), field(p, "source")))
        .collect()
}

fn pin<'a>(info: &'a Value, name: &str) -> &'a Value {
    (info["pins"].as_array().unwrap().iter())
        .find(|p| p["name"] == name)
        .unwrap_or_else(|| panic!("no pin {name} in {info}"))
}

#[test]
fn search_lists_a_page_of_200_that_limit_0_extends() {
    let mut src = String::from("module t (input wire a, output wire y);\n");
    for i in 0..300 {
        src.push_str(&format!("  wire m{i};\n"));
    }
    src.push_str("  assign y = a;\nendmodule\n");
    let dir = temp("limit", &[("wide.v", &src)]);
    let v = dir.join("wide.v");
    let page = json(&[s(&v), "--search", "m"]);
    let all = json(&[s(&v), "--search", "m", "--limit", "0"]);
    let some = json(&[s(&v), "--search", "m", "--limit", "250"]);
    let hits = |j: &Value| j["hits"].as_array().unwrap().clone();
    assert_eq!((hits(&page).len(), &page["truncated"]), (200, &json!(true)));
    assert_eq!((hits(&all).len(), &all["truncated"]), (300, &json!(false)));
    assert_eq!((hits(&some).len(), &some["truncated"]), (250, &json!(true)));
    assert_eq!(hits(&page)[..], hits(&all)[..200]);
    assert_eq!(hits(&all)[299]["path"], "m299");
    let text = ok(&[s(&v), "--search", "m"]);
    assert_eq!(text.lines().count(), 201, "{text}");
    assert!(text.ends_with("(the first 200 matches; --limit 0 lists all)\n"));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn search_paths_are_read_from_ids_with_escaped_dividers() {
    let dir = temp("nested", &[("nested.v", NESTED)]);
    let v = dir.join("nested.v");
    let found = json(&[s(&v), "--search", "u_l"]);
    let hits = found["hits"].as_array().unwrap();
    let paths: Vec<_> = hits
        .iter()
        .map(|h| (&h["kind"], &h["path"], &h["leaf"]))
        .collect();
    assert_eq!(
        paths,
        [
            (&json!("inst"), &json!("u_m/u_l0"), &json!("u_l0")),
            (&json!("inst"), &json!(r"u_m/u_l1\/x"), &json!("u_l1/x")),
        ]
    );
    // A pin of a report path, verified; the path names the instance again.
    let pinned = json(&[s(&v), "--search", r"u_m/u_l1\/x/a"]);
    let hit = &pinned["hits"][0];
    assert_eq!(
        (&hit["path"], &hit["pin"], &hit["pin_verified"]),
        (&json!(r"u_m/u_l1\/x"), &json!("a"), &json!(true))
    );
    let info = json(&[s(&v), "--info", r"u_m/u_l1\/x"]);
    assert_eq!(
        (&info["kind"], &info["path"], &info["name"]),
        (&json!("instance"), &json!(r"u_m/u_l1\/x"), &json!("u_l1/x"))
    );
    // 0 matches is an answer.
    let none = json(&[s(&v), "--search", "zz"]);
    assert_eq!(
        (&none["hits"], &none["truncated"]),
        (&json!([]), &json!(false))
    );
    assert_eq!(ok(&[s(&v), "--search", "zz"]), "no matches\n");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn info_reads_each_pin_source_and_the_options_that_change_it() {
    let dir = temp("five", &[("five.v", FIVE), ("bb.lef", BB_LEF)]);
    let (v, lef) = (dir.join("five.v"), dir.join("bb.lef"));
    let base = [s(&v), "--lib", LIB];
    let bb = |extra: &[&str]| json(&[&base[..], extra, &["--info", "u_bb"]].concat());
    let p =
        |name: &str, dir: &str, source: &str| (name.to_owned(), dir.to_owned(), source.to_owned());
    assert_eq!(
        pins(&bb(&[])),
        [
            p("A", "inout", "unknown"),
            p("Y", "inout", "unknown"),
            p("FOO", "inout", "unknown")
        ]
    );
    assert_eq!(
        pins(&bb(&["--infer-pins"])),
        [
            p("A", "input", "inferred"),
            p("Y", "output", "inferred"),
            p("FOO", "inout", "unknown")
        ]
    );
    // --lef before the netlist: one file each, the path still read.
    let lef_first = json(&[
        "--lef",
        s(&lef),
        s(&v),
        "--lib",
        LIB,
        "--infer-pins",
        "--info",
        "u_bb",
    ]);
    assert_eq!(
        pins(&lef_first),
        [
            p("A", "input", "lef"),
            p("Y", "output", "inferred"),
            p("FOO", "inout", "unknown")
        ]
    );
    assert_eq!(
        (&lef_first["module_kind"], &lef_first["seq"]),
        (&json!("black_box"), &Value::Null)
    );
    let sub = json(&[&base[..], &["--info", "u_sub"]].concat());
    assert_eq!(
        pins(&sub),
        [p("a", "input", "declared"), p("y", "output", "declared")]
    );
    assert_eq!(
        (&sub["module"], &sub["module_kind"]),
        (&json!("sub"), &json!("user_module"))
    );
    let inv = json(&[&base[..], &["--info", "u_inv/Y"]].concat());
    assert_eq!(pin(&inv, "A")["source"], "liberty");
    assert_eq!(
        (&pin(&inv, "Y")["net"], &pin(&inv, "VDD")["roles"]["pg"]),
        (&json!("n1"), &json!("liberty"))
    );
    assert_eq!(
        (&inv["selected_pin"], &inv["gate_kind"], &inv["area"]),
        (&json!("Y"), &json!("not"), &json!(0.532))
    );
    assert!(inv["source_span"].as_str().unwrap().ends_with("five.v:7"));
    let ff = json(&[&base[..], &["--infer-pins", "--info", "u_ff"]].concat());
    assert_eq!(
        (&ff["seq"], &ff["seq_source"]),
        (&json!("flip_flop"), &json!("inferred"))
    );
    assert_eq!(pin(&ff, "CK")["roles"]["clock"], "inferred");
    // Ports and nets: their bits, and what drives and loads a net.
    let n2 = json(&[&base[..], &["--infer-pins", "--info", "n2"]].concat());
    let end =
        |name: &str, pin: Option<&str>, kind: &str| json!({"name": name, "pin": pin, "kind": kind});
    assert_eq!(
        (&n2["kind"], &n2["net_kind"], &n2["width"], &n2["is_port"]),
        (&json!("net"), &json!("wire"), &json!(1), &json!(false))
    );
    assert_eq!(n2["drivers"], json!([end("u_bb", Some("Y"), "pin")]));
    assert_eq!(
        n2["loads"],
        json!([end("u_ff", Some("D"), "pin"), end("y", None, "assign")])
    );
    let clk = json(&[&base[..], &["--info", "top/clk"]].concat());
    assert_eq!(
        (&clk["kind"], &clk["dir"], &clk["net"]),
        (&json!("port"), &json!("input"), &json!("clk"))
    );
    let text = ok(&[
        &base[..],
        &["--lef", s(&lef), "--infer-pins", "--info", "u_bb"],
    ]
    .concat());
    assert!(text.contains("A        input  lef       -> n1\n"), "{text}");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn info_and_cone_name_exact_objects_only() {
    let dir = temp(
        "strict",
        &[
            ("bus.lib", BUS_LIB),
            ("bus.v", BUS_TOP),
            ("twins.v", TWINS),
            ("five.v", FIVE),
        ],
    );
    let (bus_v, bus_lib) = (dir.join("bus.v"), dir.join("bus.lib"));
    let (five_v, twins_v) = (dir.join("five.v"), dir.join("twins.v"));
    let bus = [s(&bus_v), "--lib", s(&bus_lib)];
    // D[0] is a Liberty pin of its own before it is a bit of bus D; Search's
    // walk takes D[2] for D, which r1 connects, and the strict lookup refuses it.
    let r0 = json(&[&bus[..], &["--info", "r0/D[0]"]].concat());
    assert_eq!(
        (&r0["selected_pin"], &pin(&r0, "D[0]")["net"]),
        (&json!("D[0]"), &json!("n0"))
    );
    assert_eq!(pin(&r0, "D[0]")["source"], "liberty");
    let five = [s(&five_v), "--lib", LIB];
    let twins = [s(&twins_v), "--lib", LIB];
    for (args, why) in [
        (
            [&bus[..], &["--info", "r0/D[2]"]].concat(),
            "--info r0/D[2]: r0 has no pin D[2]",
        ),
        (
            [&five[..], &["--info", "u_inv/NO_SUCH_PIN"]].concat(),
            "--info u_inv/NO_SUCH_PIN: no instance",
        ),
        (
            [&five[..], &["--info", "u_in"]].concat(),
            "--info u_in: no instance",
        ),
        (
            [&five[..], &["--info", "n"]].concat(),
            "--info n: no instance",
        ),
        (
            [&twins[..], &["--info", "u_dec/x"]].concat(),
            "several objects in top share that name",
        ),
        (
            [&twins[..], &["--info", r"u_dec\/x"]].concat(),
            "several objects in top share that name",
        ),
        (
            [&twins[..], &["--cone", "u_dec/x"]].concat(),
            "--cone u_dec/x: several objects",
        ),
        (
            [&five[..], &["--cone", "u_in"]].concat(),
            "--cone u_in: no instance, port, net or pin of that name in top",
        ),
        (
            [&five[..], &["--cone", "u_inv/NO_SUCH_PIN"]].concat(),
            "--cone u_inv/NO_SUCH_PIN: u_inv has no pin NO_SUCH_PIN",
        ),
    ] {
        let (code, err) = refused(&args);
        assert_eq!(code, 1, "{args:?}: {err}");
        assert!(
            err.starts_with("error: ") && err.contains(why),
            "{args:?}: {err}"
        );
    }
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn stats_count_the_top_module() {
    let dir = temp("stats", &[("five.v", FIVE), ("bb.lef", BB_LEF)]);
    let v = dir.join("five.v");
    let stats = json(&[
        s(&v),
        "--lib",
        LIB,
        "--lef",
        s(&dir.join("bb.lef")),
        "--infer-pins",
        "--stats",
    ]);
    let children = json!([
        {"module": "BB", "count": 1},
        {"module": "DFFQX1", "count": 1},
        {"module": "INV_X1", "count": 1},
        {"module": "sub", "count": 1},
    ]);
    assert_eq!(
        stats,
        json!({
            "module": "top", "instances": 4, "assigns": 1, "ports": 4, "nets": 7, "pins": 10,
            "seq_count": 1, "seq_inferred_count": 1, "children": children, "total_modules": 5,
        })
    );
    let plain = json(&[s(&v), "--lib", LIB, "--stats"]);
    assert_eq!(
        (&plain["seq_count"], &plain["seq_inferred_count"]),
        (&json!(0), &json!(0))
    );
    let alu = json(&[VG, "--lib", LIB, "--stats"]);
    assert_eq!(
        (
            &alu["seq_count"],
            &alu["seq_inferred_count"],
            &alu["instances"]
        ),
        (&json!(2), &json!(0), &json!(27))
    );
    let text = ok(&[HIER, "--stats"]);
    assert!(
        text.starts_with("instances           3\nassigns             1\n"),
        "{text}"
    );
    assert!(text.ends_with("children of alu_top\n  alu_core          1\n  decoder           1\n  regfile           1\n"), "{text}");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn cone_takes_the_export_filters_and_answers_alike_every_run() {
    let cone =
        |extra: &[&str]| json(&[&[VG, "--lib", LIB, "--cone", "u_rf/U_REG_0"][..], extra].concat());
    let both = cone(&[]);
    assert_eq!(both, cone(&["--cone-dir", "both"]));
    assert_eq!(
        (
            &both["seed"],
            &both["seed_kind"],
            &both["dir"],
            &both["module"]
        ),
        (
            &json!("u_rf/U_REG_0"),
            &json!("inst"),
            &json!("both"),
            &json!("alu_top")
        )
    );
    let fanin = &both["fanin"];
    let names = fanin["instances"].as_array().unwrap();
    assert!(
        names.windows(2).all(|w| w[0].as_str() <= w[1].as_str()),
        "{names:?}"
    );
    assert_eq!(
        (names.len(), fanin["seq_stops"].as_array().unwrap().len()),
        (22, 2)
    );
    let fin = cone(&["--cone-dir", "in"]);
    let fout = cone(&["--cone-dir", "out"]);
    assert_eq!((&fin["fanin"], fin.get("fanout")), (fanin, None));
    assert_eq!(
        (fout.get("fanin"), &fout["fanout"]),
        (None, &both["fanout"])
    );
    let near = cone(&["--max-depth", "1"]);
    assert_eq!(near["fanin"]["depth"], 1);
    assert!(!near["fanin"]["depth_stops"].as_array().unwrap().is_empty());
    let through = cone(&["--through-flops"]);
    assert_eq!(through["fanin"]["seq_stops"], json!([]));
    assert!(through["fanin"]["instances"].as_array().unwrap().len() > names.len());
    assert_eq!(
        cone(&["--exclude-clock"])["fanin"]["excluded"],
        json!({"clock": 1, "reset": 0, "scan": 0})
    );
    assert_eq!(
        fanin["excluded"],
        json!({"clock": 0, "reset": 0, "scan": 0})
    );
    // Two processes write the same bytes, as text and as JSON.
    for format in ["text", "json"] {
        let args = [
            VG,
            "--lib",
            LIB,
            "--cone",
            "u_rf/U_REG_0/D",
            "--format",
            format,
        ];
        assert_eq!(ok(&args), ok(&args));
    }
    let text = ok(&[HIER, "--cone", "u_alu", "--cone-dir", "out"]);
    assert!(text.starts_with("seed         inst u_alu\nmodule       alu_top\ndir          out\nfanout       depth 2\n"), "{text}");
}

#[test]
fn query_exits_2_on_a_usage_or_read_error() {
    let dir = temp("usage", &[("five.v", FIVE)]);
    let v = s(&dir.join("five.v")).to_owned();
    let v = v.as_str();
    for (args, why) in [
        (vec![v], "required arguments were not provided"),
        (vec![v, "--stats", "--info", "u_bb"], "cannot be used with"),
        (
            vec![v, "--search", "u", "--cone", "u_bb"],
            "cannot be used with",
        ),
        (vec![v, "--stats", "--limit", "3"], "'--limit <N>'"),
        (vec![v, "--info", "u_bb", "--limit", "0"], "'--limit <N>'"),
        (
            vec![v, "--stats", "--max-depth", "2"],
            "--max-depth does not apply without --cone",
        ),
        (
            vec![v, "--search", "u", "--cone-dir", "in", "--through-flops"],
            "--cone-dir, --through-flops do not apply without --cone",
        ),
        (vec![v, "--search", "/[x/"], "--search /[x/: regex"),
        (vec![v, "--stats", "--json"], "unexpected argument '--json'"),
        (
            vec![v, "--cone", "u_bb", "--dir", "in"],
            "unexpected argument '--dir'",
        ),
        (
            vec![v, "--stats", "--format", "yaml"],
            "invalid value 'yaml'",
        ),
        (
            vec!["fixtures/layout/alu_sky130.def", "--stats"],
            "not a GDSII, DEF or OASIS layout",
        ),
        (
            vec![v, "fixtures/layout/sample_chip.gds", "--stats"],
            "not a GDSII, DEF or OASIS layout",
        ),
        (vec!["no_such_file.v", "--stats"], "no_such_file.v"),
    ] {
        let (code, err) = refused(&args);
        assert_eq!(code, 2, "{args:?}: {err}");
        assert!(err.contains(why), "{args:?}: {err}");
    }
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn diagnostics_go_to_stderr_and_stdout_holds_the_answer() {
    let bad = "module broken (input a;\nendmodule\n";
    let dir = temp("diag", &[("five.v", FIVE), ("bad.v", bad)]);
    let (five, bad) = (dir.join("five.v"), dir.join("bad.v"));
    let o = query(&[s(&five), s(&bad), "--stats", "--format", "json"]);
    assert_eq!(o.status.code(), Some(0));
    let answer: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(answer["module"], "top");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.starts_with("warning: ") && err.contains("bad.v:1: syntax error"),
        "{err}"
    );
    fs::remove_dir_all(&dir).unwrap();
}
