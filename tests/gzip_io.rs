//! Transparent `.gz` input: every format reads the same through one gzip
//! layer, with content compared apart from the source path it records; a
//! broken stream fails with its path; `export -o` keeps inputs safe and
//! compresses a `.gz` output.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;
use std::time::Instant;

use flate2::Compression;
use flate2::read::MultiGzDecoder;
use flate2::write::GzEncoder;
use gds21::{GdsBoundary, GdsElement, GdsLibrary, GdsPoint, GdsStruct};
use sililand::io::{create_maybe_gz, effective_extension, is_gz, strip_gz};
use sililand::ir::{Design, SourceSpan};
use sililand::liberty::load_liberty;
use sililand::phys::flow::FlowInput;
use sililand::phys::{PdkPreset, PdkStack, load_def, load_drc, load_gds, load_oasis, load_spef};
use sililand::sta::{load_sdc, load_sdf, load_timing};
use sililand::vcd::load_vcd;
use sililand::verilog::{ParseOptions, parse_verilog};
use sililand::yosys::parse_yosys_json;

const GDS: &str = "fixtures/layout/sample_chip.gds";
const DEF: &str = "fixtures/layout/alu_sky130.def";
const LEF: &str = "fixtures/layout/alu_sky130.lef";
const OAS: &str = "fixtures/synopsys/alu_top.oas";
const MAP: &str = "fixtures/synopsys/mini_pdk.map";
const SDC: &str = "fixtures/synopsys/alu.sdc";
const VCD: &str = "fixtures/synopsys/alu_sim.vcd";
const ALU: &str = "fixtures/verilog/02_alu_hier.v";

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// A new, empty directory for one test.
fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sililand_gz_{}_{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn gz(bytes: &[u8]) -> Vec<u8> {
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(bytes).unwrap();
    enc.finish().unwrap()
}

fn fixture(rel: &str) -> Vec<u8> {
    fs::read(root().join(rel)).unwrap()
}

/// `dir/name` as `bytes`, compressed when the name ends in `.gz`.
fn put(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    let bytes = if is_gz(&path) {
        gz(bytes)
    } else {
        bytes.to_vec()
    };
    fs::write(&path, bytes).unwrap();
    path
}

/// Fixture `rel` copied into `dir` as `name` and as `name.gz`.
fn pair(dir: &Path, rel: &str, name: &str) -> (PathBuf, PathBuf) {
    let bytes = fixture(rel);
    (
        put(dir, name, &bytes),
        put(dir, &format!("{name}.gz"), &bytes),
    )
}

fn sililand(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sililand"))
        .args(args)
        .current_dir(root())
        .env_remove("TMUX")
        .output()
        .unwrap()
}

/// The SVG `sililand export` writes for `args` to `out`.
fn export_svg(args: &[&str], out: &Path) -> String {
    let o = sililand(&[&["export"], args, &["-o", s(out)]].concat());
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{args:?}: {err}");
    fs::read_to_string(out).unwrap()
}

/// What `sililand export` writes for `args` to the `.gz` file `out`,
/// which must be gzip, decompressed.
fn export_gz(args: &[&str], out: &Path) -> Vec<u8> {
    let o = sililand(&[&["export"], args, &["-o", s(out)]].concat());
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{args:?}: {err}");
    let bytes = fs::read(out).unwrap();
    assert!(bytes.starts_with(&[0x1f, 0x8b]), "{}", out.display());
    let mut plain = Vec::new();
    MultiGzDecoder::new(bytes.as_slice())
        .read_to_end(&mut plain)
        .unwrap();
    plain
}

/// stderr of `args`, which must fail without writing to stdout.
fn refused(args: &[&str]) -> String {
    let o = sililand(args);
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(!o.status.success(), "{args:?} succeeded: {err}");
    assert!(o.stdout.is_empty(), "{args:?} wrote to stdout");
    err
}

fn spans(d: &mut Design) -> impl Iterator<Item = &mut SourceSpan> {
    d.modules.iter_mut().flat_map(|m| {
        let insts = m
            .instances
            .iter_mut()
            .flat_map(|i| i.source_span.iter_mut());
        m.source_span.iter_mut().chain(insts)
    })
}

#[test]
fn paths_peel_one_gz_layer() {
    for (path, compressed, ext) in [
        ("dir.gz/a.b.DEF.GZ", true, Some("DEF")),
        ("d.v/foo.gz", true, None),
        (".gz", false, None),
        ("foo.def.gz.gz", true, Some("gz")),
        ("foo.def.gz.tmp", false, Some("tmp")),
        ("chip.gds", false, Some("gds")),
    ] {
        let path = Path::new(path);
        assert_eq!(is_gz(path), compressed, "{path:?}");
        assert_eq!(effective_extension(path), ext, "{path:?}");
    }
    assert_eq!(
        &*strip_gz(Path::new("dir.gz/a.b.DEF.GZ")),
        Path::new("dir.gz/a.b.DEF")
    );
    assert_eq!(
        &*strip_gz(Path::new("foo.def.gz.gz")),
        Path::new("foo.def.gz")
    );
    assert_eq!(&*strip_gz(Path::new(".gz")), Path::new(".gz"));
}

#[test]
fn text_and_stream_formats_read_the_same_through_gzip() {
    let dir = tmp("formats");
    let (p, g) = pair(&dir, "fixtures/synopsys/alu.spef", "alu.spef");
    assert_eq!(load_spef(&g).unwrap(), load_spef(&p).unwrap());
    let (p, g) = pair(&dir, VCD, "alu.vcd");
    assert_eq!(load_vcd(&g).unwrap(), load_vcd(&p).unwrap());
    let (p, g) = pair(&dir, "fixtures/synopsys/mini_stdcell.lib", "cells.lib");
    assert_eq!(load_liberty(&[g]).unwrap(), load_liberty(&[p]).unwrap());
    let (p, g) = pair(&dir, "fixtures/synopsys/alu_drc.rve", "alu.rve");
    assert_eq!(load_drc(&g).unwrap(), load_drc(&p).unwrap());
    let (p, g) = pair(&dir, "fixtures/yosys/01_alu_gates.json", "alu.json");
    assert_eq!(
        parse_yosys_json(&g, None).unwrap(),
        parse_yosys_json(&p, None).unwrap()
    );

    // STA files record their source: the real `.gz` path, beside equal content.
    let (p, g) = pair(&dir, SDC, "alu.sdc");
    let (mut a, b) = (load_sdc(&g).unwrap(), load_sdc(&p).unwrap());
    assert_eq!(a.source, g.display().to_string());
    a.source = b.source.clone();
    assert_eq!(a, b);
    let (p, g) = pair(&dir, "fixtures/synopsys/alu.sdf", "alu.sdf");
    let (mut a, b) = (load_sdf(&g).unwrap(), load_sdf(&p).unwrap());
    assert_eq!(a.source, g.display().to_string());
    a.source = b.source.clone();
    assert_eq!(a, b);
    let (p, g) = pair(&dir, "fixtures/synopsys/alu_timing.rpt", "alu.rpt");
    let (mut a, b) = (load_timing(&g).unwrap(), load_timing(&p).unwrap());
    assert_eq!(a.source, g.display().to_string());
    a.source = b.source.clone();
    assert_eq!(a, b);

    // Layer maps dispatch on the extension under `.gz`.
    for (rel, name) in [
        ("fixtures/synopsys/mini_pdk.tf", "pdk.tf"),
        (MAP, "pdk.map"),
        ("crates/sililand-phys/src/presets/sky130.toml", "pdk.toml"),
    ] {
        let (p, g) = pair(&dir, rel, name);
        let (a, b) = (
            PdkStack::from_layer_map_file(&g).unwrap(),
            PdkStack::from_layer_map_file(&p).unwrap(),
        );
        assert_eq!((a.preset, a.layers), (b.preset, b.layers), "{name}");
    }

    // Verilog spans name the `.gz` file, on the plain file's lines.
    for (rel, name) in [
        (ALU, "alu.v"),
        ("fixtures/verilog/01_counter.v", "counter.sv"),
        ("fixtures/synopsys/alu_syn.vg", "alu.vg"),
    ] {
        let (p, g) = pair(&dir, rel, name);
        let parse = |path: &Path| {
            parse_verilog(&ParseOptions {
                paths: vec![path.to_path_buf()],
                ..ParseOptions::default()
            })
            .unwrap()
        };
        let (mut a, b) = (parse(&g), parse(&p));
        for span in spans(&mut a) {
            assert_eq!(&*span.file, g.as_path(), "{name}");
            span.file = Arc::from(p.as_path());
        }
        assert_eq!(a, b, "{name}");
    }
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn layouts_export_the_same_svg_through_gzip() {
    let dir = tmp("layouts");
    let (lef, lef_gz) = pair(&dir, LEF, "alu.lef");
    for (rel, name, plain_extra, gz_extra) in [
        (GDS, "chip.gds", vec![], vec![]),
        (GDS, "chip.gds2", vec![], vec![]),
        (GDS, "chip.GDSII", vec![], vec![]),
        (
            OAS,
            "alu.oas",
            vec!["--layer-map", MAP],
            vec!["--layer-map", MAP],
        ),
        (
            OAS,
            "alu.OASIS",
            vec!["--layer-map", MAP],
            vec!["--layer-map", MAP],
        ),
        (
            DEF,
            "alu.def",
            vec!["--lef", s(&lef)],
            vec!["--lef", s(&lef_gz)],
        ),
    ] {
        let (p, g) = pair(&dir, rel, name);
        let plain = export_svg(
            &[&[s(&p)], &plain_extra[..]].concat(),
            &dir.join("plain.svg"),
        );
        let packed = export_svg(&[&[s(&g)], &gz_extra[..]].concat(), &dir.join("gz.svg"));
        assert!(plain.starts_with("<svg"), "{name}");
        assert_eq!(packed, plain, "{name}");
    }
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn concatenated_members_cut_mid_record_and_mid_token_read_as_one() {
    let dir = tmp("members");
    let (gds, def) = (fixture(GDS), fixture(DEF));
    // An odd offset is inside a GDSII record; `COMPO|NENTS` inside a DEF token.
    let def_cut = String::from_utf8_lossy(&def).find("COMPONENTS").unwrap() + 5;
    for (name, bytes, cut, extra) in [
        ("chip.gds", &gds, (gds.len() / 2) | 1, vec![]),
        ("alu.def", &def, def_cut, vec!["--lef", LEF]),
    ] {
        let plain = put(&dir, name, bytes);
        let multi = dir.join(format!("{name}.gz"));
        fs::write(&multi, [gz(&bytes[..cut]), gz(&bytes[cut..])].concat()).unwrap();
        let a = export_svg(&[&[s(&multi)], &extra[..]].concat(), &dir.join("multi.svg"));
        let b = export_svg(&[&[s(&plain)], &extra[..]].concat(), &dir.join("plain.svg"));
        assert_eq!(a, b, "{name}");
    }
    let vcd = fixture(VCD);
    let cut = String::from_utf8_lossy(&vcd).find("$var").unwrap() + 2;
    let multi = dir.join("alu.vcd.gz");
    fs::write(&multi, [gz(&vcd[..cut]), gz(&vcd[cut..])].concat()).unwrap();
    assert_eq!(
        load_vcd(&multi).unwrap(),
        load_vcd(&put(&dir, "alu.vcd", &vcd)).unwrap()
    );
    fs::remove_dir_all(&dir).unwrap();
}

/// Each way a `.gz` file can be broken, from the gzip of `plain`.
fn broken(plain: &[u8]) -> Vec<(&'static str, Vec<u8>)> {
    let packed = gz(plain);
    let n = packed.len();
    let mut bad_crc = packed.clone();
    bad_crc[n - 8] ^= 0xFF;
    vec![
        ("empty file", Vec::new()),
        ("cut header", packed[..5].to_vec()),
        ("plain text renamed", plain.to_vec()),
        ("bad CRC", bad_crc),
        ("trailer cut by one byte", packed[..n - 1].to_vec()),
        (
            "garbage after the member",
            [&packed[..], b"garbage"].concat(),
        ),
    ]
}

type Load = fn(&Path) -> anyhow::Result<()>;

#[test]
fn broken_gzip_fails_with_its_path_in_every_loader_kind() {
    let dir = tmp("broken");
    let loaders: [(&str, &str, Load); 5] = [
        (DEF, "alu.def.gz", |p| {
            load_def(p, None, PdkPreset::Sky130).map(drop)
        }),
        (VCD, "alu.vcd.gz", |p| load_vcd(p).map(drop)),
        (SDC, "alu.sdc.gz", |p| load_sdc(p).map(drop)),
        // The binary loaders stop at `ENDLIB` / `END`, then read the trailer.
        (GDS, "chip.gds.gz", |p| {
            load_gds(p, None, PdkPreset::Sky130).map(drop)
        }),
        (OAS, "alu.oas.gz", |p| {
            load_oasis(p, None, PdkPreset::Generic).map(drop)
        }),
    ];
    for (rel, name, load) in loaders {
        let path = dir.join(name);
        fs::write(&path, gz(&fixture(rel))).unwrap();
        load(&path).unwrap_or_else(|e| panic!("intact {name}: {e:#}"));
        for (what, bytes) in broken(&fixture(rel)) {
            fs::write(&path, bytes).unwrap();
            let err = format!("{:#}", load(&path).expect_err(&format!("{what} {name}")));
            assert!(err.contains(s(&path)), "{what} {name}: {err}");
        }
    }
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn compressed_verilog_keeps_its_path_lines_and_macros_both_ways() {
    let dir = tmp("verilog");
    let put = |name: &str, text: &str| put(&dir, name, text.as_bytes());
    let a = put(
        "a.sv.gz",
        "`define W 7\nmodule a(input [`W:0] x); endmodule\n",
    );
    let b = put("b.sv", "module b(input [`W:0] y); endmodule\n");
    let c = put("c.sv", "`define V 3\nmodule c(input [`V:0] x); endmodule\n");
    let d = put("d.sv.gz", "module d(input [`V:0] y); endmodule\n");
    for (paths, module, msb) in [(vec![a, b], "b", 7), (vec![c, d], "d", 3)] {
        let design = parse_verilog(&ParseOptions {
            paths,
            ..ParseOptions::default()
        })
        .unwrap();
        let m = design.module(design.find_module(module).unwrap());
        assert_eq!(
            m.ports[0].range.as_ref().unwrap().msb,
            Some(msb),
            "{module}"
        );
    }

    // A syntax error points into the compressed file itself.
    let ok = put("ok.v", "module ok; endmodule\n");
    let bad = put("bad.sv.gz", "module bad;\n\n  assign = ;\nendmodule\n");
    let design = parse_verilog(&ParseOptions {
        paths: vec![ok, bad.clone()],
        ..ParseOptions::default()
    })
    .unwrap();
    let diag = &design.diagnostics[0];
    assert_eq!((diag.file.as_path(), diag.line), (bad.as_path(), Some(3)));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_directory_reads_compressed_sources_but_prefers_a_plain_twin() {
    let dir = tmp("twins");
    let plain = put(&dir, "a.sv", b"module a_plain; endmodule\n");
    let twin = put(&dir, "a.sv.gz", b"module a_gz; endmodule\n");
    put(&dir, "z.v.gz", b"module z; endmodule\n");
    let design = parse_verilog(&ParseOptions {
        paths: vec![dir.clone()],
        ..ParseOptions::default()
    })
    .unwrap();
    let names: Vec<_> = design.modules.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["a_plain", "z"]);
    let [diag] = &design.diagnostics[..] else {
        panic!("{:?}", design.diagnostics)
    };
    assert_eq!(diag.file, twin);
    assert!(diag.message.contains(s(&plain)), "{}", diag.message);

    // The flow hands only plain sources to LibreLane.
    let Ok(FlowInput::Rtl(files)) = FlowInput::classify(std::slice::from_ref(&dir)) else {
        panic!("a source folder is RTL")
    };
    assert_eq!(files, [plain]);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_double_gz_is_not_read_as_a_layout() {
    let dir = tmp("double");
    let path = dir.join("alu.def.gz.gz");
    fs::write(&path, gz(&gz(&fixture(DEF)))).unwrap();
    let out = dir.join("out.svg");
    let err = refused(&["export", s(&path), "-o", s(&out)]);
    assert!(err.contains(s(&path)), "{err}");
    assert!(!out.exists());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn export_refuses_compressed_layout_outputs_and_its_own_input() {
    let dir = tmp("export_guard");
    let (_, chip) = pair(&dir, GDS, "chip.gds");
    fs::create_dir(dir.join("sub")).unwrap();
    let chip_again = dir.join("sub").join("..").join("chip.gds.gz");
    let (kept_oas, kept_def) = (dir.join("kept.oas.gz"), dir.join("kept.def.gz"));
    fs::write(&kept_oas, b"KEEP").unwrap();
    fs::write(&kept_def, b"KEEP").unwrap();
    let (new_oasis, new_def) = (dir.join("new.OASIS.GZ"), dir.join("new.def.gz"));
    let chip_bytes = fs::read(&chip).unwrap();
    for (args, expected) in [
        (vec![s(&chip), "-o", s(&kept_oas)], "exporting to OASIS"),
        (vec![s(&chip), "-o", s(&new_oasis)], "exporting to OASIS"),
        (vec![s(&chip), "-o", s(&kept_def)], "DEF output (-o *.def)"),
        (
            vec![ALU, "-o", s(&new_def)],
            "exporting to .def requires --mode pnr",
        ),
        (vec![s(&chip), "-o", s(&chip)], "names an input file"),
        (vec![s(&chip), "-o", s(&chip_again)], "names an input file"),
    ] {
        let err = refused(&[&["export"], &args[..]].concat());
        assert!(err.contains(expected), "{args:?}: {err}");
    }
    assert!(!new_oasis.exists() && !new_def.exists());
    assert_eq!(fs::read(&kept_oas).unwrap(), b"KEEP");
    assert_eq!(fs::read(&kept_def).unwrap(), b"KEEP");
    assert_eq!(fs::read(&chip).unwrap(), chip_bytes);

    // `-o out.svg.gz`, in any case, is the plain SVG compressed.
    let svg = export_svg(&[s(&chip)], &dir.join("out.svg"));
    assert!(svg.starts_with("<svg"));
    for name in ["out.svg.gz", "out.SVG.GZ"] {
        assert_eq!(
            export_gz(&[s(&chip)], &dir.join(name)),
            svg.as_bytes(),
            "{name}"
        );
    }
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn pnr_exports_the_same_def_through_gzip() {
    let dir = tmp("pnr_def");
    let args = [ALU, "--mode", "pnr", "--seed", "42"];
    let plain = dir.join("out.def");
    let o = sililand(&[&["export"], &args[..], &["-o", s(&plain)]].concat());
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let text = fs::read(&plain).unwrap();
    assert!(text.starts_with(b"VERSION 5.8 ;"));
    let want = load_def(&plain, None, PdkPreset::Sky130).unwrap();
    for name in ["out.def.gz", "out.DEF.GZ"] {
        let packed = dir.join(name);
        assert_eq!(export_gz(&args, &packed), text, "{name}");
        let got = load_def(&packed, None, PdkPreset::Sky130).unwrap();
        assert_eq!(got.title, want.title, "{name}");
        assert_eq!(got.components, want.components, "{name}");
        assert_eq!(got.nets, want.nets, "{name}");
    }
    assert!(!want.components.is_empty() && !want.nets.is_empty());
    // One `.gz` layer only: `out.def.gz.gz` is no DEF, so P&R writes SVG once compressed.
    let svg = export_gz(&args, &dir.join("out.def.gz.gz"));
    assert!(svg.starts_with(b"<svg"));
    fs::remove_dir_all(&dir).unwrap();
}

/// Seconds and compressed MiB/s of `load` on `path`, printed; what it
/// loaded is returned (and dropped) outside the timer.
fn timed<T>(name: &str, path: &Path, load: impl FnOnce(&Path) -> T) -> T {
    let start = Instant::now();
    let loaded = load(path);
    let secs = start.elapsed().as_secs_f64();
    let mib = fs::metadata(path).unwrap().len() as f64 / 1_048_576.0;
    println!(
        "{name}: {secs:.3} s for {mib:.2} MiB compressed, {:.1} MiB/s",
        mib / secs
    );
    loaded
}

#[test]
#[ignore = "release timing: cargo test --release --test gzip_io -- --ignored --nocapture"]
fn loads_500k_component_def_and_500k_boundary_gds_through_gzip() {
    const N: i32 = 500_000;
    let dir = tmp("500k");
    // 1,000 columns by 500 rows of placed components, 1 um apart.
    let def = dir.join("grid.def.gz");
    let mut out = create_maybe_gz(&def).unwrap();
    writeln!(
        out,
        "VERSION 5.8 ;\nDESIGN grid ;\nUNITS DISTANCE MICRONS 1000 ;"
    )
    .unwrap();
    writeln!(
        out,
        "DIEAREA ( 0 0 ) ( 1000000 500000 ) ;\nCOMPONENTS {N} ;"
    )
    .unwrap();
    for i in 0..N {
        let (x, y) = (i % 1000 * 1000, i / 1000 * 1000);
        writeln!(out, "  - u{i} decoder + PLACED ( {x} {y} ) N ;").unwrap();
    }
    writeln!(out, "END COMPONENTS\nEND DESIGN").unwrap();
    out.finish().unwrap();
    // The same grid as closed met1 boxes; `GdsLibrary::save` would write it plain.
    let gds = dir.join("grid.gds.gz");
    let mut top = GdsStruct::new("TOP");
    top.elems = (0..N)
        .map(|i| {
            let (x, y) = (i % 1000 * 1000, i / 1000 * 1000);
            let corners = [
                (x, y),
                (x + 500, y),
                (x + 500, y + 500),
                (x, y + 500),
                (x, y),
            ];
            GdsElement::GdsBoundary(GdsBoundary {
                layer: 68,
                datatype: 20,
                xy: GdsPoint::vec(&corners),
                ..Default::default()
            })
        })
        .collect();
    let mut lib = GdsLibrary::new("grid");
    lib.structs = vec![top];
    let mut out = create_maybe_gz(&gds).unwrap();
    lib.write(&mut out).unwrap();
    out.finish().unwrap();
    drop(lib);

    let layout = timed("500k .def.gz", &def, |p| {
        load_def(p, None, PdkPreset::Sky130).unwrap()
    });
    assert_eq!(layout.components.len(), 500_000);
    drop(layout);
    let layout = timed("500k .gds.gz", &gds, |p| {
        load_gds(p, None, PdkPreset::Sky130).unwrap()
    });
    assert_eq!(layout.cells[layout.top_cell].shape_count(), 500_000);
    drop(layout);
    fs::remove_dir_all(&dir).unwrap();
}
