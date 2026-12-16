//! Phase G1A: SDF and DRC reports read from files a buffer at a time, as
//! parsed from whole text, and their indexes answering as the linear lookups.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::write::GzEncoder;
use sililand::ir::ModuleId;
use sililand::phys::drc::DrcIndex;
use sililand::phys::{DrcReport, load_drc, parse_drc};
use sililand::scene::{Aabb, Primitive, Scene};
use sililand::sta::sdf::SdfIndex;
use sililand::sta::{SdfData, load_sdf, parse_sdf};
use smol_str::SmolStr;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures/synopsys")
        .join(name)
}

/// A new directory for one test, removed with everything in it when dropped.
struct Tmp(PathBuf);

impl Tmp {
    fn new(test: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("sililand_g1_{}_{test}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn gz(bytes: &[u8]) -> Vec<u8> {
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(bytes).unwrap();
    enc.finish().unwrap()
}

/// `bytes` gzipped with a wrong CRC in the trailer.
fn bad_crc(bytes: &[u8]) -> Vec<u8> {
    let mut out = gz(bytes);
    let at = out.len() - 8;
    out[at] ^= 0xff;
    out
}

fn err<T>(r: anyhow::Result<T>) -> String {
    format!("{:#}", r.err().expect("an error"))
}

const SDF: &str = r#"(DELAYFILE (DIVIDER /) (TIMESCALE 100 ps)
  // a comment: (not a form
  (CELL (CELLTYPE "SKY130_FD_SC_HD__DFXTP_1_LONG_TYPE") (INSTANCE u_é\/x)
    (DELAY (ABSOLUTE
      (IOPATH (posedge CLK) Q (1:2:3) (4:5:6))
      (COND A_is_high_on_a_long_condition (IOPATH A Q (1)))
    )))
  (CELL (CELLTYPE "SKY130_FD_SC_HD__DFXTP_1_LONG_TYPE") (INSTANCE u2)
    (DELAY (INCREMENT (IOPATH A Q (9)))) (TIMINGCHECK (SETUP D (posedge CLK) (1))))
  (CELL (CELLTYPE "top") (INSTANCE)
    (DELAY (ABSOLUTE (INTERCONNECT u_é\/x/Q u2/A (0.5)) (INTERCONNECT in1 u2/B (0.25)))))
)
"#;

#[test]
fn load_sdf_reads_plain_and_gz_files_as_parse_sdf() {
    let tmp = Tmp::new("sdf_load");
    let alu = fixture("alu.sdf");
    let text = fs::read_to_string(&alu).unwrap();
    for (name, src) in [("alu.sdf", text.as_str()), ("multibyte.sdf", SDF)] {
        for path in [
            tmp.file(name, src.as_bytes()),
            tmp.file(&format!("{name}.gz"), &gz(src.as_bytes())),
        ] {
            let want = parse_sdf(src, &path.display().to_string()).unwrap();
            assert_eq!(load_sdf(&path).unwrap(), want, "{}", path.display());
        }
    }
    let sdf = parse_sdf(SDF, "t.sdf").unwrap();
    assert_eq!(sdf.cells[0].instance, "u_é/x");
    assert_eq!(
        sdf.cells[0].iopaths[1].cond.as_deref(),
        Some("A_is_high_on_a_long_condition")
    );
    assert_eq!(sdf.interconnects[0].from_pin, "u_é/x/Q");
    assert!((sdf.interconnects[1].rise.typ.unwrap() - 0.025).abs() < 1e-12);
}

#[test]
fn load_sdf_wraps_only_read_failures_with_the_path() {
    let tmp = Tmp::new("sdf_errors");
    let missing = tmp.0.join("missing.sdf");
    let e = err(load_sdf(&missing));
    assert!(
        e.starts_with(&format!("cannot read SDF file {}: ", missing.display())),
        "{e}"
    );

    let utf8 = tmp.file("utf8.sdf", b"(DELAYFILE (DESIGN \"\xff\"))");
    let e = err(load_sdf(&utf8));
    assert_eq!(
        e,
        format!(
            "cannot read SDF file {}: stream did not contain valid UTF-8",
            utf8.display()
        )
    );

    let trailer = tmp.file("crc.sdf.gz", &bad_crc(b"(DELAYFILE (DESIGN \"x\"))\n"));
    let e = err(load_sdf(&trailer));
    assert!(
        e.starts_with(&format!("cannot read SDF file {}: ", trailer.display())),
        "{e}"
    );

    // Forms after the first are skipped; a stray `)` is not.
    let extra = tmp.file("extra.sdf", b"(DELAYFILE (DESIGN \"x\"))\n(OTHER (x))\n");
    assert!(load_sdf(&extra).unwrap().cells.is_empty());
    let stray = tmp.file("stray.sdf", b"(DELAYFILE (DESIGN \"x\"))\n// )\n)\n");
    let e = err(load_sdf(&stray));
    assert_eq!(e, format!("{}: unmatched ')' at line 3", stray.display()));
    let open = tmp.file("open.sdf", b"(DELAYFILE\n\"(\" /* ( */\n  (CELL\n");
    let e = err(load_sdf(&open));
    assert_eq!(
        e,
        format!("{}: unclosed '(' opened at line 3", open.display())
    );
}

/// The addresses of `items`, which compare the same entries of one `SdfData`.
fn at<T>(items: Vec<&T>) -> Vec<*const T> {
    items.into_iter().map(|t| t as *const T).collect()
}

/// `(component, pin)` of an SDF endpoint, `PIN` for a top port.
fn end(name: &SmolStr) -> (SmolStr, SmolStr) {
    match name.rsplit_once('/') {
        Some((comp, pin)) => (comp.into(), pin.into()),
        None => ("PIN".into(), name.clone()),
    }
}

#[test]
fn sdf_index_answers_as_sdf_data() {
    for sdf in [
        load_sdf(&fixture("alu.sdf")).unwrap(),
        parse_sdf(SDF, "t.sdf").unwrap(),
    ] {
        let index = SdfIndex::new(&sdf);
        let ends = sdf
            .interconnects
            .iter()
            .flat_map(|ic| [&ic.from_pin, &ic.to_pin]);
        let mut names: Vec<&str> = sdf.cells.iter().map(|c| c.instance.as_str()).collect();
        for end in ends.clone() {
            names.extend(end.match_indices('/').map(|(i, _)| &end[..i]));
            names.push(end);
        }
        names.extend(["", "u", "nope"]);
        for inst in names {
            assert_eq!(
                at(index.cell_delays_for(&sdf, inst)),
                at(sdf.cell_delays_for(inst))
            );
            let wires = index.interconnects_for_inst(&sdf, inst);
            assert_eq!(at(wires), at(sdf.interconnects_for_inst(inst)), "{inst}");
            assert_eq!(index.cell_vs_wire_ns(&sdf, inst), sdf.cell_vs_wire_ns(inst));
        }
        let all: Vec<_> = ends.map(end).collect();
        for pins in [&all[..], &all[..all.len() / 2], &all[1..], &[]] {
            let want = sdf.interconnects_matching_pins(pins);
            assert_eq!(at(index.interconnects_matching_pins(&sdf, pins)), at(want));
        }
    }
}

fn sdf_with_one_arc() -> SdfData {
    parse_sdf("(DELAYFILE (CELL (CELLTYPE \"t\") (INSTANCE) (DELAY (ABSOLUTE (INTERCONNECT a b/c (1))))))", "t.sdf").unwrap()
}

#[test]
fn sdf_index_matches_a_top_port_by_its_bare_name() {
    let sdf = sdf_with_one_arc();
    let index = SdfIndex::new(&sdf);
    let pins: [(SmolStr, SmolStr); 2] = [("PIN".into(), "a".into()), ("b".into(), "c".into())];
    assert_eq!(index.interconnects_matching_pins(&sdf, &pins).len(), 1);
    assert!(
        index
            .interconnects_matching_pins(&sdf, &pins[1..])
            .is_empty()
    );
    assert_eq!(index.interconnects_to(&sdf, "b/c").count(), 1);
    assert_eq!(index.interconnects_to(&sdf, "c").count(), 0);
}

#[test]
fn load_drc_reads_plain_and_gz_files_as_parse_drc() {
    let tmp = Tmp::new("drc_load");
    let text = fs::read_to_string(fixture("alu_drc.rve")).unwrap();
    let boxes = "UNITS 1000\nRULE M1.é: spacing\nBOX 0 0 1000 2000\nm2.w: (0,0;10,10)\n";
    for (name, src) in [("alu.rve", text.as_str()), ("boxes.drc", boxes)] {
        let want = parse_drc(src).unwrap();
        assert!(!want.violations.is_empty());
        for path in [
            tmp.file(name, src.as_bytes()),
            tmp.file(&format!("{name}.gz"), &gz(src.as_bytes())),
        ] {
            assert_eq!(load_drc(&path).unwrap(), want, "{}", path.display());
        }
    }
}

#[test]
fn load_drc_wraps_only_read_failures_with_the_path() {
    let tmp = Tmp::new("drc_errors");
    let missing = tmp.0.join("missing.rve");
    let e = err(load_drc(&missing));
    assert!(
        e.starts_with(&format!(
            "failed to read DRC report {}: ",
            missing.display()
        )),
        "{e}"
    );
    let utf8 = tmp.file("utf8.rve", b"TOP 1000\nR\xff\n");
    let e = err(load_drc(&utf8));
    assert!(
        e.starts_with(&format!("failed to read DRC report {}: ", utf8.display())),
        "{e}"
    );
    let trailer = tmp.file("crc.rve.gz", &bad_crc(b"TOP 1000\nR\n0 0 0\n"));
    let e = err(load_drc(&trailer));
    assert!(
        e.starts_with(&format!(
            "failed to read DRC report {}: ",
            trailer.display()
        )),
        "{e}"
    );

    let cut = tmp.file("cut.rve.gz", &gz(b"TOP 1000\nR\n1 1 0\np 1 3\n0 0\n"));
    let e = err(load_drc(&cut));
    assert_eq!(
        e,
        format!("{}:4: `p 1 3` ends after 1 of 3 vertices", cut.display())
    );
}

/// Rule-box text of `n` 1 x 1 μm boxes, ten to a row, 2 μm apart.
fn grid(n: usize) -> DrcReport {
    let mut text = String::from("RULE R\n");
    for i in 0..n {
        let (x, y) = (2 * (i % 10), 2 * (i / 10));
        text += &format!("BOX {x} {y} {} {}\n", x + 1, y + 1);
    }
    parse_drc(&text).unwrap()
}

fn labels(scene: &Scene) -> Vec<&str> {
    let texts = scene.items.iter().filter_map(|item| match &item.primitive {
        Primitive::Label { text, .. } => Some(text.as_str()),
        _ => None,
    });
    texts.collect()
}

#[test]
fn drc_index_draws_as_the_report() {
    let report = grid(300);
    let index = DrcIndex::new(&report);
    // Rows 10 and 11 (world y is chip y negated), columns 3 to 5.
    let view = Aabb::new(6.5, -23.0, 10.5, -20.0);
    let visible = index.visible(&report, Some(view));
    assert_eq!(visible, [103, 104, 105, 113, 114, 115]);
    assert_eq!(index.visible(&report, None).len(), 300);
    for (view, selected) in [
        (Some(view), Some(114)),
        (Some(view), Some(0)),
        (None, Some(299)),
    ] {
        let mut linear = Scene::new(ModuleId(0), "drc");
        let mut indexed = Scene::new(ModuleId(0), "drc");
        report.append_to_scene(&mut linear, view, selected);
        index.append_to_scene(&report, &mut indexed, view, selected);
        assert_eq!(indexed.items, linear.items);
    }
    let mut scene = Scene::new(ModuleId(0), "drc");
    index.append_to_scene(&report, &mut scene, Some(view), Some(114));
    assert_eq!(labels(&scene), ["#115 R"]);
}
