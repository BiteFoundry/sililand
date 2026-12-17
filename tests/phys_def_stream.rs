//! The streaming DEF reader read against whole files: statements longer than
//! its 64 KiB buffer, whole designs on one line, tokens split by a buffer
//! refill, and read failures kept apart from syntax errors.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use sililand::phys::{
    LefLibrary, PdkPreset, PhysGeom, PhysRef, PhysicalLayout, load_def, load_lef,
};
use sililand::scene::Aabb;

/// The read buffer of `load_def`: a byte past it arrives with the next `fill_buf`.
const CHUNK: usize = 64 * 1024;

/// Escapes, quotes, a string over two lines, Korean names, comments holding
/// `;` and `"`, `#` inside names, a property block naming `DESIGN`, sections
/// that end on the line where the next one starts, and no line break after
/// `END DESIGN`.
const TRICKY: &str = r##"VERSION 5.8 ;
# A comment holding ; and " runs to the end of its line
DIVIDERCHAR "/" ;
BUSBITCHARS "[]" ;
PROPERTYDEFINITIONS
  DESIGN FAB STRING "a ; b" ;
  COMPONENT note STRING ;
END PROPERTYDEFINITIONS
DESIGN 스트림_top ;
UNITS DISTANCE MICRONS 1000 ;
DIEAREA ( 0 0 ) ( 100000 50000 ) ;
COMPONENTS 4 ;
- u_한글 blk + PROPERTY note "x ) ; \" # y" + PLACED ( 1000 1000 ) N ; # after ; and "
- u\/a\;b\\c blk + PLACED ( 2000 1000 ) N ;
- net#0 blk + PROPERTY note "two
lines ; here" + PLACED ( 3000 1000 ) FS ;
- \[0\]u blk + UNPLACED ;
END COMPONENTS PINS 1 ; - p\"q + NET net#0 + LAYER met1 ( -500 -500 ) ( 500 500 ) + PLACED ( 0 10000 ) N ; END PINS
NETS 2 ;
- net#0 ( u_한글 a ) ( PIN p\"q ) + ROUTED met1 ( 1000 2000 ) ( 3000 * ) ;
- 넷\/1 ( u\/a\;b\\c y ) + ROUTED met2 ( 3000 2000 ) ( * 9000 ) ;
END NETS
END DESIGN"##;

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(rel)
}

fn tmp_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "sililand_def_stream_{}_{name}.def",
        std::process::id()
    ))
}

/// Loads `bytes` written as file `name`, which is removed again.
fn load_bytes(
    name: &str,
    bytes: &[u8],
    lef: Option<&LefLibrary>,
) -> anyhow::Result<PhysicalLayout> {
    let path = tmp_path(name);
    fs::write(&path, bytes).unwrap();
    let layout = load_def(&path, lef, PdkPreset::Sky130);
    fs::remove_file(&path).unwrap();
    layout
}

/// `text` behind a comment line that makes the first read buffer end
/// right before `text[at]`.
fn split_at(text: &[u8], at: usize) -> Vec<u8> {
    let mut bytes = vec![b'#'];
    bytes.resize(CHUNK - at - 1, b'x');
    bytes.push(b'\n');
    bytes.extend_from_slice(text);
    bytes
}

/// Each offset that splits one of `needles` in `text`.
fn splits_inside(text: &str, needles: &[&str]) -> Vec<usize> {
    let mut at: Vec<usize> = needles
        .iter()
        .flat_map(|n| text.match_indices(n).flat_map(|(i, n)| i + 1..i + n.len()))
        .collect();
    at.sort_unstable();
    at.dedup();
    at
}

/// Names, placements, nets, cell shapes and the exported items in order.
fn summary(l: &PhysicalLayout) -> String {
    let mut s = format!(
        "{} {:?} {:?} {:?}\n",
        l.title, l.bounds, l.divider_char, l.bus_bit_chars
    );
    for x in &l.layers {
        writeln!(s, "{x:?}").unwrap();
    }
    for x in &l.components {
        writeln!(s, "{x:?}").unwrap();
    }
    for x in &l.nets {
        writeln!(s, "{x:?}").unwrap();
    }
    for c in &l.cells {
        writeln!(
            s,
            "{} {:?} {:?} {:?}",
            c.name,
            c.local_bbox,
            c.shapes().collect::<Vec<_>>(),
            c.decoded_refs(&l.cells).collect::<Vec<_>>()
        )
        .unwrap();
    }
    for i in l.export_scene(None).unwrap().items {
        writeln!(s, "{i:?}").unwrap();
    }
    s
}

/// The rects of net `name` in DEF order.
fn net_rects(layout: &PhysicalLayout, name: &str) -> Vec<Aabb> {
    let id = layout.nets.iter().find(|n| n.net_name == name).unwrap().id;
    layout.cells[layout.top_cell]
        .shapes()
        .filter(|s| s.ref_id == Some(PhysRef::Net(id)))
        .filter_map(|s| match s.geom {
            PhysGeom::Rect(r) => Some(r),
            _ => None,
        })
        .collect()
}

fn assert_aabb(actual: Aabb, [x0, y0, x1, y1]: [f64; 4]) {
    let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
    assert!(
        close(actual.min_x, x0)
            && close(actual.min_y, y0)
            && close(actual.max_x, x1)
            && close(actual.max_y, y1),
        "{actual:?} != {:?}",
        [x0, y0, x1, y1]
    );
}

#[test]
fn fixtures_load_the_same_on_one_line_with_crlf_and_split_anywhere() {
    let lef = load_lef(&[fixture("layout/alu_sky130.lef")]).unwrap();
    for (rel, components, nets) in [
        ("layout/alu_sky130.def", 3, 12),
        ("synopsys/alu_icc2.def", 5, 14),
    ] {
        let layout = load_def(&fixture(rel), Some(&lef), PdkPreset::Sky130).unwrap();
        assert_eq!(
            (layout.components.len(), layout.nets.len()),
            (components, nets),
            "{rel}"
        );
        let want = summary(&layout);
        let text = fs::read_to_string(fixture(rel)).unwrap();
        let load = |bytes: &[u8]| summary(&load_bytes("fixture", bytes, Some(&lef)).unwrap());
        // Comments run to the end of their line, so they go before the lines are joined.
        let one_line: Vec<&str> = text
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .collect();
        assert_eq!(
            load(one_line.join(" ").as_bytes()),
            want,
            "{rel} on one line"
        );
        let crlf = text.replace('\n', "\r\n");
        assert_eq!(load(crlf.as_bytes()), want, "{rel} with CRLF");
        for at in splits_inside(&crlf, &["\r\n", "\\[", "\\/", " ;", "# ", "\""]) {
            assert_eq!(
                load(&split_at(crlf.as_bytes(), at)),
                want,
                "{rel} split at {at}"
            );
        }
    }
}

#[test]
fn tricky_tokens_load_the_same_however_the_buffer_splits_them() {
    let layout = load_bytes("tricky", TRICKY.as_bytes(), None).unwrap();
    assert_eq!(layout.title, "스트림_top");
    let names: Vec<&str> = layout
        .components
        .iter()
        .map(|c| c.inst_name.as_str())
        .collect();
    assert_eq!(names, ["u_한글", r"u\/a\;b\\c", "net#0"]);
    let nets: Vec<(&str, Vec<(&str, &str)>)> = layout
        .nets
        .iter()
        .map(|n| {
            let pins = n
                .pins
                .iter()
                .map(|(c, p)| (c.as_str(), p.as_str()))
                .collect();
            (n.net_name.as_str(), pins)
        })
        .collect();
    assert_eq!(
        nets,
        [
            ("net#0", vec![("u_한글", "a"), ("PIN", r#"p\"q"#)]),
            (r"넷\/1", vec![(r"u\/a\;b\\c", "y")]),
        ]
    );
    assert_aabb(net_rects(&layout, r"넷\/1")[0], [2.9, 1.9, 3.1, 9.1]);
    let want = summary(&layout);

    let crlf = TRICKY.replace('\n', "\r\n");
    let needles = [
        "\\\"",
        "\\\\",
        "\\/",
        "\\;",
        "한",
        "글",
        "넷",
        "\r\n",
        "# ",
        "\" ",
        "ND D",
        "Y\r\n",
        "PROPERTYDEFINITIONS",
    ];
    for text in [TRICKY, &crlf] {
        let splits = splits_inside(text, &needles);
        assert!(splits.len() > 40, "{splits:?}");
        for at in splits {
            let layout = load_bytes("tricky_split", &split_at(text.as_bytes(), at), None).unwrap();
            assert_eq!(summary(&layout), want, "split at {at} of {:?}", &text[..at]);
        }
    }
}

/// A DEF whose one `SPECIALNETS` entry routes `n` stripes, `sep` apart, before a
/// regular net in the section after it.
fn power_grid(n: usize, sep: &str) -> String {
    let mut def = String::from(
        "VERSION 5.8 ;\nDESIGN grid ;\nUNITS DISTANCE MICRONS 1000 ;\nSPECIALNETS 1 ;\n- VDD ( * VPWR ) + USE POWER",
    );
    for i in 0..n {
        let start = if i == 0 { "+ ROUTED" } else { "NEW" };
        write!(def, "{sep}{start} met1 200 ( 0 {} ) ( 100000 * )", i * 400).unwrap();
    }
    def.push_str(
        " ;\nEND SPECIALNETS NETS 1 ; - n1 + ROUTED met2 ( 0 0 ) ( 0 1000 ) ; END NETS\nEND DESIGN",
    );
    def
}

#[test]
fn a_special_net_longer_than_the_read_buffer_loads_whole() {
    const STRIPES: usize = 4000;
    for (name, sep) in [("grid_one_line", " "), ("grid_lines", "\n    ")] {
        let def = power_grid(STRIPES, sep);
        let entry = def.find("- VDD").unwrap()..def.find(" ;\nEND SPECIALNETS").unwrap();
        assert!(entry.len() > 2 * CHUNK, "{}", entry.len());
        let layout = load_bytes(name, def.as_bytes(), None).unwrap();
        let stripes = net_rects(&layout, "VDD");
        assert_eq!(stripes.len(), STRIPES, "{name}");
        for (i, r) in stripes.iter().enumerate() {
            let y = i as f64 * 0.4;
            assert_aabb(*r, [-0.1, y - 0.1, 100.1, y + 0.1]);
        }
        assert_aabb(net_rects(&layout, "n1")[0], [-0.1, -0.1, 0.1, 1.1]);
    }
}

#[test]
fn read_failures_and_syntax_errors_keep_their_own_context() {
    const NOT_TEXT: &str = "stream did not contain valid UTF-8";
    let ok =
        "DESIGN e ;\nCOMPONENTS 1 ;\n- u_한 blk + PLACED ( 0 0 ) N ;\nEND COMPONENTS\nEND DESIGN\n";
    let korean = ok.find('한').unwrap();
    let mut broken = ok.as_bytes().to_vec();
    broken.remove(korean + 1);
    let cases: [(&str, Vec<u8>, &str, &str); 10] = [
        ("broken_name", broken.clone(), "cannot read", NOT_TEXT),
        (
            "broken_split",
            split_at(&broken, korean + 1),
            "cannot read",
            NOT_TEXT,
        ),
        (
            "broken_comment",
            b"# caf\xc3\nDESIGN e ;\nEND DESIGN\n".to_vec(),
            "cannot read",
            NOT_TEXT,
        ),
        (
            "broken_after_end",
            [ok.as_bytes(), b"# \xed\x95"].concat(),
            "cannot read",
            NOT_TEXT,
        ),
        (
            "broken_token_after_end",
            b"DESIGN e ;\nEND DESIGN \xff ;".to_vec(),
            "cannot read",
            NOT_TEXT,
        ),
        (
            "cut",
            ok.as_bytes()[..ok.len() - 11].to_vec(),
            "invalid",
            "the file ends before END DESIGN",
        ),
        (
            "end_at_eof",
            b"DESIGN e ;\nEND".to_vec(),
            "invalid",
            "unexpected end of file",
        ),
        (
            "open_block",
            b"PROPERTYDEFINITIONS\n  DESIGN FAB STRING ;\n".to_vec(),
            "invalid",
            "unexpected end of file",
        ),
        (
            "empty_design",
            b"DESIGN ;\nEND DESIGN\n".to_vec(),
            "invalid",
            "unexpected end of statement",
        ),
        (
            "zero_units",
            b"UNITS DISTANCE MICRONS 0 ;\nEND DESIGN".to_vec(),
            "invalid",
            "UNITS gives 0 database units per micron",
        ),
    ];
    for (name, bytes, kind, cause) in cases {
        let path = tmp_path(name);
        fs::write(&path, &bytes).unwrap();
        let err = load_def(&path, None, PdkPreset::Sky130).unwrap_err();
        fs::remove_file(&path).unwrap();
        assert_eq!(
            err.to_string(),
            format!("{kind} DEF file {}", path.display()),
            "{name}"
        );
        assert_eq!(err.root_cause().to_string(), cause, "{name}");
    }
    load_bytes("whole", ok.as_bytes(), None).unwrap();
    load_bytes("whole_split", &split_at(ok.as_bytes(), korean + 1), None).unwrap();

    let missing = tmp_path("missing");
    let err = load_def(&missing, None, PdkPreset::Sky130).unwrap_err();
    assert_eq!(
        err.to_string(),
        format!("cannot read DEF file {}", missing.display())
    );
}
