//! Phase L1: the clean-room SPICE deck reader on synthetic decks.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use flate2::Compression;
use flate2::write::GzEncoder;

use sililand::io::install_read_counter;
use sililand_spice::{CapKind, SpiceDeck, SpiceInclude, load_spice, parse_spice};

fn deck(text: &str) -> SpiceDeck {
    parse_spice(text).unwrap()
}

/// A directory of its own under the system temp directory, emptied on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("sililand_spice_{}_{name}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        for entry in fs::read_dir(&self.0).into_iter().flatten().flatten() {
            let _ = fs::remove_file(entry.path());
        }
        let _ = fs::remove_dir(&self.0);
    }
}

fn gz(text: &str) -> Vec<u8> {
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(text.as_bytes()).unwrap();
    enc.finish().unwrap()
}

// ---- the reader ------------------------------------------------------------

#[test]
fn line_one_is_an_element_or_directive_when_it_reads_as_one_else_the_title() {
    let d = deck("ALU path deck\nR1 a b 1k\n");
    assert_eq!(d.title.as_deref(), Some("ALU path deck"));
    assert_eq!(d.top.resistors[0].ohm, Some(1000.0));
    assert_eq!(d.top.resistors[0].line, 2);

    // An excerpt: line 1 is already an element or a directive.
    let d = deck("R1 a b 1k\nC1 b 0 2f\n");
    assert_eq!(
        (d.title, d.top.resistors.len(), d.top.resistors[0].line),
        (None, 1, 1)
    );
    let d = deck("Xu1 a y inv\n");
    assert_eq!((d.title, &*d.top.instances[0].subckt), (None, "inv"));
    let d = deck(".SUBCKT inv a y\n.ENDS\n");
    assert_eq!(
        (d.title, &d.subckts[0].pins),
        (None, &vec!["a".into(), "y".into()])
    );
    let d = deck("V1 in 0 1.8\n");
    assert_eq!((d.title, d.top.sources.len()), (None, 1));

    // Words that only start like an element or a directive.
    assert_eq!(
        deck("Rising edge study\n").title.as_deref(),
        Some("Rising edge study")
    );
    assert_eq!(
        deck("Vector test 2\n").title.as_deref(),
        Some("Vector test 2")
    );
    assert_eq!(
        deck(".hidden path\n").title.as_deref(),
        Some(".hidden path")
    );
    let d = deck("* written by hand\nR1 a b 1\n");
    assert_eq!(d.title.as_deref(), Some("* written by hand"));
    // Past line 1 the same words are an R without a value, and too few
    // nodes are an error.
    assert_eq!(deck("t\nRising edge study\n").top.resistors[0].ohm, None);
    assert!(parse_spice("t\nR1 a\n").is_err());
}

#[test]
fn subckts_nest_and_keep_their_elements_and_params() {
    let d = deck(
        "deck
.subckt outer a y PARAMS: w=2
.param rl=5
.SUBCKT inner p q
R1 p q rl
.ends inner
Xi a y inner
C1 y 0 1f
.ENDS
R2 top1 top2 3
.end
R3 never read 1
",
    );
    let names: Vec<&str> = d.subckts.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["inner", "outer"]);
    let (inner, outer) = (&d.subckts[0], &d.subckts[1]);
    // The inner R reads the outer local parameter.
    assert_eq!(inner.body.resistors[0].ohm, Some(5.0));
    assert_eq!(outer.pins, ["a", "y"]);
    let params: Vec<_> = outer
        .body
        .params
        .iter()
        .map(|p| (p.name.as_str(), p.value))
        .collect();
    assert_eq!(params, [("w", Some(2.0)), ("rl", Some(5.0))]);
    assert_eq!(
        (outer.body.instances.len(), outer.body.capacitors.len()),
        (1, 1)
    );
    assert_eq!(outer.line, 2);
    // `.ENDS` never ends the deck; `.end` does.
    assert_eq!(d.top.resistors.len(), 1);
    assert_eq!(d.top.resistors[0].name, "R2");
    assert!(d.top.params.is_empty());

    assert!(parse_spice("t\n.ends\n").is_err());
    assert!(parse_spice("t\n.subckt open a\nR1 a 0 1\n").is_err());
}

#[test]
fn continuations_join_past_comment_and_blank_lines() {
    let d = deck("t\nXu1 a\n* between the parts\n+ b\n\n+ c inv\nC1 a 0\n*\n+ 2f\n");
    let x = &d.top.instances[0];
    assert_eq!(
        (&x.nodes, &*x.subckt, x.line),
        (&vec!["a".into(), "b".into(), "c".into()], "inv", 2)
    );
    assert_eq!(
        (d.top.capacitors[0].cap_ff, d.top.capacitors[0].line),
        (Some(2.0), 7)
    );
}

#[test]
fn inline_comments_end_outside_quotes_and_braces_and_keep_dollar_names() {
    let d = deck(
        "t
.param rq=10
R1 n$1 b 1k $ wire
R2 a b 'rq' m=2 ; two in parallel
R3 n$1 0 {rq} $ x
.INCLUDE 'my;file$ x.sp' ; listed
.LIB {a;b} tt
",
    );
    let r = &d.top.resistors;
    assert_eq!((&*r[0].a, r[0].ohm), ("n$1", Some(1000.0)));
    assert_eq!(r[1].ohm, Some(5.0));
    assert_eq!((&*r[2].a, r[2].ohm), ("n$1", Some(10.0)));
    let inc: Vec<_> = d
        .includes
        .iter()
        .map(|i| (i.path.as_str(), i.corner.as_deref()))
        .collect();
    assert_eq!(inc, [("my;file$ x.sp", None), ("{a;b}", Some("tt"))]);
}

#[test]
fn params_take_numbers_aliases_quotes_braces_and_r_c_m() {
    let d = deck(
        "t
.param a=2k b = a c='a' d={b} cf=3f
R1 x y a
R2 x y r=b
R3 x y 'c'
R4 x y {d}
R5 x y 1k m=4
C1 x 0 c = cf m=2
C2 x 0 2f m=0
",
    );
    let ohm: Vec<_> = d.top.resistors.iter().map(|r| r.ohm).collect();
    assert_eq!(
        ohm,
        [
            Some(2000.0),
            Some(2000.0),
            Some(2000.0),
            Some(2000.0),
            Some(250.0)
        ]
    );
    let ff: Vec<_> = d.top.capacitors.iter().map(|c| c.cap_ff).collect();
    assert_eq!(ff, [Some(6.0), Some(2.0)]);
}

#[test]
fn expressions_beyond_a_number_or_a_name_stay_unvalued() {
    let d = deck(
        "t
.param a=2 e='a*2'
R1 x y 'a*2'
R2 x y e
R3 x y
C1 x 0 {a+1}
C2 x 0 undefined
C3 x 0 1k2
",
    );
    assert_eq!(d.top.params[1].value, None);
    assert!(d.top.resistors.iter().all(|r| r.ohm.is_none()));
    assert!(d.top.capacitors.iter().all(|c| c.cap_ff.is_none()));
}

#[test]
fn scale_suffixes_take_the_longest_match_and_skip_units() {
    let d = deck(
        "t
R1 x y 2meg
R2 x y 3m
R3 x y 1mil
R4 x y 50ohm
R5 x y 2.2K
C1 x 0 1.5e-15
C2 x 0 0.2pF
C3 x 0 26fF
C4 x 0 1e-12
C5 x 0 7.5f
",
    );
    let ohm: Vec<_> = d.top.resistors.iter().map(|r| r.ohm.unwrap()).collect();
    let want = [2e6, 3e-3, 25.4e-6, 50.0, 2200.0];
    for (got, want) in ohm.iter().zip(want) {
        assert!((got - want).abs() <= want * 1e-12, "{got} vs {want}");
    }
    let ff: Vec<_> = d.top.capacitors.iter().map(|c| c.cap_ff.unwrap()).collect();
    assert_eq!(ff[0], 1.5);
    assert_eq!(ff[2], 26.0);
    assert_eq!(ff[4], 7.5);
    assert!((ff[1] - 200.0).abs() < 1e-9 && (ff[3] - 1000.0).abs() < 1e-9);
}

#[test]
fn rails_and_globals_make_grounded_caps() {
    let d = deck(
        "t\n.GLOBAL vcc!\nC1 a 0 1f\nC2 a GND 1f\nC3 a vss! 1f\nC4 a VCC 1f\nC5 a b 1f\nC6 a VPWR 1f\n",
    );
    let kinds: Vec<_> = d.top.capacitors.iter().map(|c| c.kind).collect();
    use CapKind::{Coupling, Grounded};
    assert_eq!(
        kinds,
        [Grounded, Grounded, Grounded, Grounded, Coupling, Grounded]
    );
    assert!(d.is_rail("Vdd!") && d.is_rail("vgnd") && !d.is_rail("vddx"));
}

#[test]
fn includes_and_libs_are_listed_and_never_read() {
    let dir = TempDir::new("include");
    let cells = "* would add an element if read\nRcell a b 1\n";
    dir.file("cells.sp", cells.as_bytes());
    dir.file("models.lib", b".lib tt\n.endl\n");
    let text =
        ".INCLUDE 'cells.sp'\n.inc \"cells.sp\"\n.LIB 'models.lib' tt\n.lib models.lib\nR1 a b 1\n";
    let path = dir.file("top.sp", text.as_bytes());

    let counter = Arc::new(AtomicU64::new(0));
    let d = {
        let _counted = install_read_counter(counter.clone());
        load_spice(&path).unwrap()
    };
    // Only the deck itself came off the disk.
    assert_eq!(counter.load(Ordering::Relaxed), text.len() as u64);
    let inc = |path: &str, corner: Option<&str>, line| SpiceInclude {
        path: path.into(),
        corner: corner.map(Into::into),
        line,
    };
    let want = [
        inc("cells.sp", None, 1),
        inc("cells.sp", None, 2),
        inc("models.lib", Some("tt"), 3),
        inc("models.lib", None, 4),
    ];
    assert_eq!(d.includes, want);
    assert_eq!(d.top.resistors.len(), 1);
}

#[test]
fn gzip_decks_load_and_a_cut_trailer_fails_with_or_without_end() {
    let dir = TempDir::new("gz");
    let ended = "t\nR1 a b 1k\n.END\nR2 after the end 1\n";
    let open = "t\nR1 a b 1k\n";
    for (name, text) in [("ended.sp.gz", ended), ("open.sp.gz", open)] {
        let bytes = gz(text);
        let whole = load_spice(&dir.file(name, &bytes)).unwrap();
        assert_eq!(whole, deck(text), "{name}");
        assert_eq!(
            whole.source_path.as_deref(),
            Some(dir.0.join(name).as_path())
        );
        let cut = dir.file(&format!("cut_{name}"), &bytes[..bytes.len() - 4]);
        let err = load_spice(&cut).unwrap_err();
        assert!(
            format!("{err:#}").contains("invalid SPICE deck"),
            "{name}: {err:#}"
        );
    }
    assert!(load_spice(&dir.0.join("missing.sp")).is_err());
}

#[test]
fn equality_ignores_source_paths_and_lines_at_every_depth() {
    let a = "t\n.subckt s p\nR1 p 0 1\n.ends\nXu1 n s\nC1 n 0 1f\n.include 'x.sp'\n.param k=1\nV1 n 0 1\n";
    let b = "t\n\n* moved\n.subckt s p\n\nR1 p 0 1\n.ends\n\nXu1 n s\nC1 n 0 1f\n\n.include 'x.sp'\n.param k=1\nV1 n 0 1\n";
    assert_eq!(deck(a), deck(b));
    assert_ne!(
        deck(a).subckts[0].body.resistors[0].line,
        deck(b).subckts[0].body.resistors[0].line
    );
    assert_ne!(deck(a), deck(&a.replace("R1 p 0 1", "R1 p 0 2")));
    assert_ne!(deck(a), deck(&a.replace("C1 n 0 1f", "C1 n 0")));

    let dir = TempDir::new("eq");
    let loaded = load_spice(&dir.file("a.sp", a.as_bytes())).unwrap();
    assert!(loaded.source_path.is_some());
    assert_eq!(loaded, deck(a));
}
