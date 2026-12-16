//! Synopsys `.tf` and Milkyway `.map` layer maps: the `mini_pdk` learning
//! fixtures on `sample_chip.gds` and the ALU DEF, and the parsers' rules and errors.

use std::path::{Path, PathBuf};

use sililand::phys::techmap::{from_map, from_map_file, from_tf, from_tf_file};
use sililand::phys::{PdkPreset, PdkStack, load_def_with_stack, load_gds_with_stack, load_lef};
use sililand::scene::LayerId;

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn fixture(rel: &str) -> PathBuf {
    root().join("fixtures").join(rel)
}

fn temp_file(name: &str, text: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("sililand_techmap_{}_{name}", std::process::id()));
    std::fs::write(&path, text).unwrap();
    path
}

/// Both mini PDKs, bottom to top.
const STACK: [&str; 11] = [
    "prBoundary",
    "diff",
    "poly",
    "li1",
    "met1",
    "via",
    "met2",
    "via2",
    "met3",
    "via3",
    "met4",
];

type Rgb = (u8, u8, u8);

/// The five layers `sample_chip.gds` draws on: GDS pair, name and colour.
const SAMPLE_CHIP: [((i16, i16), &str, Rgb); 5] = [
    ((65, 20), "diff", (70, 200, 90)),
    ((66, 20), "poly", (230, 70, 70)),
    ((68, 20), "met1", (78, 168, 222)),
    ((68, 44), "via", (255, 212, 59)),
    ((69, 20), "met2", (255, 107, 107)),
];

fn mini_pdks() -> [(&'static str, PdkStack); 2] {
    ["mini_pdk.tf", "mini_pdk.map"].map(|f| {
        let path = fixture(&format!("synopsys/{f}"));
        (f, PdkStack::from_layer_map_file(&path).unwrap())
    })
}

fn name_of(stack: &PdkStack, id: LayerId) -> &str {
    stack
        .layers
        .iter()
        .find(|l| l.id == id)
        .unwrap()
        .name
        .as_str()
}

fn rgb_of(stack: &PdkStack, id: LayerId) -> Rgb {
    let c = stack.layers.iter().find(|l| l.id == id).unwrap().color;
    (c.r, c.g, c.b)
}

fn names_and_z(stack: &PdkStack) -> Vec<(&str, i32)> {
    stack
        .layers
        .iter()
        .map(|l| (l.name.as_str(), l.z_order))
        .collect()
}

/// `err` names `path` and contains every `want`.
fn assert_error(err: anyhow::Error, path: &Path, want: &[&str]) {
    let err = format!("{err:#}");
    assert!(err.contains(&path.display().to_string()), "{err}");
    for w in want {
        assert!(err.contains(w), "missing {w:?} in: {err}");
    }
}

// ---- --layer-map dispatch and the fixtures ----------------------------------

#[test]
fn layer_map_file_dispatches_toml_tf_and_map_by_extension() {
    let toml = root().join("crates/sililand-phys/src/presets/sky130.toml");
    let via_dispatch = PdkStack::from_layer_map_file(&toml).unwrap();
    let direct = PdkStack::from_toml_file(&toml).unwrap();
    assert_eq!(via_dispatch.preset, PdkPreset::Generic);
    assert_eq!(names_and_z(&via_dispatch), names_and_z(&direct));

    let want: Vec<(&str, i32)> = STACK
        .iter()
        .enumerate()
        .map(|(i, &n)| (n, i as i32 * 10))
        .collect();
    for (file, stack) in mini_pdks() {
        assert_eq!(stack.preset, PdkPreset::Generic, "{file}");
        assert_eq!(names_and_z(&stack), want, "{file}");
    }

    let json = temp_file("map.json", "{}");
    let err = PdkStack::from_layer_map_file(&json).unwrap_err();
    assert_error(err, &json, &[".toml, .tf, .map"]);
}

#[test]
fn sample_chip_gds_opens_on_both_mini_pdks_with_every_name_and_colour() {
    let gds = fixture("layout/sample_chip.gds");
    let want: Vec<(&str, Rgb)> = SAMPLE_CHIP.iter().map(|&(_, n, c)| (n, c)).collect();
    for (file, stack) in mini_pdks() {
        let layout = load_gds_with_stack(&gds, None, &stack).unwrap();
        let got: Vec<(&str, Rgb)> = layout
            .layers
            .iter()
            .map(|l| (l.name.as_str(), (l.color.r, l.color.g, l.color.b)))
            .collect();
        assert_eq!(
            got, want,
            "{file}: no layer may fall back to L<layer>/<datatype>"
        );

        let mut probe = stack.clone();
        for ((layer, dt), name, rgb) in SAMPLE_CHIP {
            let id = probe.resolve_gds(layer, dt);
            assert_eq!(name_of(&probe, id), name, "{file}: {layer}/{dt}");
            assert_eq!(rgb_of(&probe, id), rgb, "{file}: {name}");
        }
        assert_eq!(probe.layers.len(), stack.layers.len(), "{file}");
    }
}

#[test]
fn map_puts_met1_drawing_pin_and_label_pairs_on_one_layer() {
    let mut stack = from_map_file(&fixture("synopsys/mini_pdk.map")).unwrap();
    let met1 = stack.resolve_def("met1");
    for (layer, dt) in [(68, 20), (68, 16), (68, 5)] {
        assert_eq!(stack.resolve_gds(layer, dt), met1, "{layer}/{dt}");
    }
    assert_eq!(stack.layers.len(), STACK.len());
}

#[test]
fn alu_def_opens_on_both_mini_pdks_without_new_layers() {
    let lef = load_lef(&[fixture("layout/alu_sky130.lef")]).unwrap();
    let def = fixture("layout/alu_sky130.def");
    for (file, stack) in mini_pdks() {
        let layout = load_def_with_stack(&def, Some(&lef), &stack).unwrap();
        let names: Vec<&str> = layout.layers.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "prBoundary",
                "poly",
                "li1",
                "met1",
                "via",
                "met2",
                "via2",
                "met3",
                "met4"
            ],
            "{file}"
        );
        for l in &layout.layers {
            assert!(
                stack.layers.contains(l),
                "{file}: {} is not a mini_pdk layer",
                l.name
            );
        }
    }
}

// ---- .tf rules --------------------------------------------------------------

#[test]
fn tf_numeric_and_named_colour_references_give_the_same_rgb() {
    let text = r##"
Color 12 { name = "blue" redIntensity = 10 greenIntensity = 20 blueIntensity = 30 }
Color "teal" { redIntensity = 0 greenIntensity = 128 blueIntensity = 128 }
Layer "a" { layerNumber = 1 color = 12 }
Layer "b" { layerNumber = 2 color = "12" }
Layer "c" { layerNumber = 3 color = "blue" }
Layer "d" { layerNumber = 4 color = "teal" }
Layer "e" { layerNumber = 5 color = "cyan" }
Layer "f" { layerNumber = 6 color = "#102030" }
Layer "g" { layerNumber = 7 }
Layer "h" { layerNumber = 8 color = 99 }
"##;
    let mut stack = from_tf(text).unwrap();
    let rgb = |s: &mut PdkStack, n: &str| {
        let id = s.resolve_def(n);
        rgb_of(s, id)
    };
    for n in ["a", "b", "c"] {
        assert_eq!(rgb(&mut stack, n), (10, 20, 30), "{n}");
    }
    assert_eq!(rgb(&mut stack, "d"), (0, 128, 128));
    assert_eq!(rgb(&mut stack, "e"), (0, 255, 255));
    assert_eq!(rgb(&mut stack, "f"), (16, 32, 48));
    // No colour, or one no block defines: the stable colour an unknown DEF
    // layer of that name gets.
    let mut generic = PdkStack::from_preset(PdkPreset::Generic);
    assert_eq!(rgb(&mut stack, "g"), rgb(&mut generic, "g"));
    assert_eq!(rgb(&mut stack, "h"), rgb(&mut generic, "99"));
    assert_eq!(stack.layers.len(), 8);
}

#[test]
fn tf_layer_without_layer_number_has_no_gds_pair() {
    let mut stack =
        from_tf("Layer \"outline\" { color = \"gray\" }\nLayer \"m1\" { layerNumber = 10 }\n")
            .unwrap();
    let m1 = stack.resolve_def("m1");
    let outline = stack.resolve_def("outline");
    assert_eq!(stack.resolve_gds(10, 0), m1, "an omitted dataType is 0");
    let zero = stack.resolve_gds(0, 0);
    assert_ne!(zero, outline);
    assert_eq!(name_of(&stack, zero), "L0/0");

    let mut tf = from_tf_file(&fixture("synopsys/mini_pdk.tf")).unwrap();
    let zero = tf.resolve_gds(0, 0);
    assert_eq!(name_of(&tf, zero), "L0/0", "prBoundary has no layerNumber");
    assert_eq!(tf.layers.len(), STACK.len() + 1);
}

#[test]
fn tf_primary_names_come_before_mask_names() {
    let text = r#"
Layer "M1"    { layerNumber = 1 maskName = "metal1" }
Layer "M1PIN" { layerNumber = 1 dataType = 1 maskName = "metal1" }
Layer "VIA1"  { layerNumber = 2 maskName = "m2" }
Layer "M2"    { layerNumber = 3 maskName = "metal2" }
"#;
    let mut stack = from_tf(text).unwrap();
    let ids = ["M1", "M1PIN", "VIA1", "M2"].map(|n| stack.resolve_def(n));
    assert_eq!(
        stack.resolve_def("METAL1"),
        ids[0],
        "a maskName drawing and pin share stays with the first"
    );
    assert_eq!(
        stack.resolve_def("m2"),
        ids[3],
        "an earlier maskName never takes a later layer's own name"
    );
    assert_eq!(stack.resolve_def("metal2"), ids[3]);
    assert_eq!(stack.resolve_gds(1, 1), ids[1]);
    assert_eq!(stack.layers.len(), 4);

    let mut tf = from_tf_file(&fixture("synopsys/mini_pdk.tf")).unwrap();
    for (mask, name) in [
        ("active", "diff"),
        ("li", "li1"),
        ("metal1", "met1"),
        ("via1", "via"),
        ("metal2", "met2"),
        ("metal3", "met3"),
        ("metal4", "met4"),
    ] {
        let id = tf.resolve_def(mask);
        assert_eq!(name_of(&tf, id), name, "{mask}");
    }
    assert_eq!(tf.layers.len(), STACK.len());
}

#[test]
fn tf_skips_comments_other_blocks_nested_blocks_and_drc_tables() {
    let text = r#"
/* a block comment
   Layer "fake" { layerNumber = 99 } */
Technology { name = "t" nested { deeper { layerNumber = 97 } } }
// Layer "commented" { layerNumber = 98 }
Tile "unit" { width = 0.46 ; height = 2.72 ; }
Layer "m1" {
    layerNumber = 5 ; dataType = 2 ;   // trailing comment
    spacingTable { widths = (0, 1) { layerNumber = 96 } }
    fatTblSpacing = (0.1, 0.2,
                     0.3, 0.4)
    color = "red" /* inline */ minWidth = 0.1
}
DesignRule { layer1 = "m1" layer2 = "m1" minSpacing = 0.2 }
Layer "m2" { layerNumber = 6 }
"#;
    let mut stack = from_tf(text).unwrap();
    assert_eq!(names_and_z(&stack), [("m1", 0), ("m2", 10)]);
    let m1 = stack.resolve_gds(5, 2);
    assert_eq!(name_of(&stack, m1), "m1");
    assert_eq!(rgb_of(&stack, m1), (255, 0, 0));
    assert_eq!(stack.layers.len(), 2);
}

#[test]
fn tf_rejects_empty_and_malformed_files_with_line_and_cause() {
    let cases: [(&str, &str, &[&str]); 12] = [
        ("empty.tf", "", &["no layers"]),
        (
            "nolayers.tf",
            "Technology { name = \"t\" }\nColor 1 { redIntensity = 1 }\n",
            &["no layers"],
        ),
        (
            "number.tf",
            "Layer \"m1\" {\n  layerNumber = abc\n}\n",
            &["line 2", "layerNumber", "abc"],
        ),
        (
            "intensity.tf",
            "Color 1 {\n  redIntensity = 300\n}\n",
            &["line 2", "redIntensity", "300"],
        ),
        (
            "novalue.tf",
            "Layer \"m1\" {\n  layerNumber =\n}\n",
            &["line 2", "layerNumber", "no value"],
        ),
        (
            "unclosed.tf",
            "Layer \"m1\" {\n  layerNumber = 1\n",
            &["line 1", "never closed"],
        ),
        (
            "comment.tf",
            "Layer \"m1\" { }\n/* open\n",
            &["line 2", "/*"],
        ),
        ("string.tf", "Layer \"m1 {\n", &["line 1", "string"]),
        ("brace.tf", "Layer \"m1\" { }\n}\n", &["line 2", "`}`"]),
        ("noname.tf", "Layer {\n}\n", &["line 1", "Layer"]),
        (
            "twice.tf",
            "Layer \"met1\" { layerNumber = 1 }\nLayer \"MET1\" { layerNumber = 2 }\n",
            &["`met1`", "`MET1`"],
        ),
        (
            "pair.tf",
            "Layer \"a\" { layerNumber = 1 }\nLayer \"b\" { layerNumber = 1 }\n",
            &["GDS 1/0", "`a`", "`b`"],
        ),
    ];
    for (name, text, want) in cases {
        let path = temp_file(name, text);
        assert_error(
            PdkStack::from_layer_map_file(&path).unwrap_err(),
            &path,
            want,
        );
    }
}

// ---- .map rules -------------------------------------------------------------

#[test]
fn map_groups_pairs_per_layer_and_keeps_numeric_layers_literal() {
    let text = "\
D 31:0 31:0
D 31:1 31 1
D met1:pin 68:16 ; pin
T met1 68 5 // label
A MET1 68:5
D met1:drawing 68:20
D met1 68:20
D m2 69
";
    let mut stack = from_map(text).unwrap();
    assert_eq!(names_and_z(&stack), [("31", 0), ("met1", 10), ("m2", 20)]);
    let num = stack.resolve_def("31");
    assert_eq!(stack.resolve_gds(31, 0), num);
    assert_eq!(stack.resolve_gds(31, 1), num);
    let met1 = stack.resolve_def("met1");
    for (layer, dt) in [(68, 16), (68, 5), (68, 20)] {
        assert_eq!(stack.resolve_gds(layer, dt), met1, "{layer}/{dt}");
    }
    let m2 = stack.resolve_gds(69, 0);
    assert_eq!(name_of(&stack, m2), "m2", "an omitted stream datatype is 0");
    assert_eq!(stack.layers.len(), 3);
}

#[test]
fn map_rejects_shared_pairs_empty_and_malformed_files() {
    let cases: [(&str, &str, &[&str]); 6] = [
        (
            "pair.map",
            "D met1 68:20\nD met2 68:20\n",
            &["68/20", "`met1`", "`met2`"],
        ),
        (
            "empty.map",
            "# only comments\n\n; and more\n",
            &["no layers"],
        ),
        (
            "kind.map",
            "D met1 68:20\nX met2 69:20\n",
            &["line 2", "D|T|A", "X met2 69:20"],
        ),
        ("short.map", "D met1\n", &["line 1", "D met1"]),
        ("number.map", "D met1 68:x\n", &["line 1", "68:x"]),
        ("long.map", "D met1 68 20 9\n", &["line 1", "68 20 9"]),
    ];
    for (name, text, want) in cases {
        let path = temp_file(name, text);
        assert_error(
            PdkStack::from_layer_map_file(&path).unwrap_err(),
            &path,
            want,
        );
    }
}
