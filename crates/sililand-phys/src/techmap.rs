//! Synopsys `.tf` Tech File and Milkyway `.map` layer map loaders producing [`PdkStack`].
//!
//! `.tf`: `Color` and `Layer` blocks; every other block (`Technology`, `Tile`,
//! `Stipple`, `ContactCode`, `DesignRule`, ...) and every other property,
//! DRC values included, is skipped. `.map`: `D|T|A MW_Layer[:dt]
//! StreamLayer[:dt]` lines, `met1`, `met1:pin`, ... gathered on one layer.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::str::FromStr;

use anyhow::{Context, Result, anyhow, bail};
use smol_str::SmolStr;

use super::pdk::{LayerSpec, PdkPreset, PdkStack, auto_color};
use sililand_scene::Rgba;

/// Parses a Synopsys `.tf` Tech File subset (`Color`, `Layer`) into a [`PdkStack`].
///
/// `layerNumber` and `dataType` (0 when omitted) give a layer its GDS pair;
/// without `layerNumber` it is found by name only. A `color` names a `Color`
/// block by number or name. `maskName` becomes an alias unless it is some
/// layer's own name or an earlier layer's `maskName`.
pub fn from_tf(text: &str) -> Result<PdkStack> {
    let toks = tokenize(text)?;
    let mut colors: HashMap<String, Rgba> = HashMap::new();
    let mut layers: Vec<TfLayer> = Vec::new();
    let mut i = 0;
    while let Some(&t) = toks.get(i) {
        let kind = if t.quoted { "" } else { t.text };
        match kind {
            "}" => bail!("line {}: `}}` has no matching `{{`", t.line),
            "{" => i = close(&toks, i, "{", "}")?,
            "Color" | "Layer" => {
                let (head, open) = match toks.get(i + 1) {
                    Some(n) if n.is("{") => (None, i + 1),
                    Some(&n) if toks.get(i + 2).is_some_and(|b| b.is("{")) => (Some(n), i + 2),
                    _ => bail!("line {}: expected `{kind} <name> {{`", t.line),
                };
                let (props, next) = properties(&toks, open)?;
                i = next;
                if kind == "Color" {
                    let mut rgb = [0u8; 3];
                    let mut keys: Vec<&str> = head.map(|h| h.text).into_iter().collect();
                    for &(key, v) in &props {
                        match key {
                            "name" => keys.push(v.text),
                            "redIntensity" => rgb[0] = number(key, v)?,
                            "greenIntensity" => rgb[1] = number(key, v)?,
                            "blueIntensity" => rgb[2] = number(key, v)?,
                            _ => {}
                        }
                    }
                    for k in keys {
                        colors.insert(k.to_ascii_lowercase(), Rgba::rgb(rgb[0], rgb[1], rgb[2]));
                    }
                } else {
                    let Some(name) = head else {
                        bail!("line {}: `Layer` needs a name", t.line);
                    };
                    let mut layer = TfLayer {
                        name: name.text,
                        ..TfLayer::default()
                    };
                    for &(key, v) in &props {
                        match key {
                            "layerNumber" => layer.number = Some(number(key, v)?),
                            "dataType" => layer.datatype = number(key, v)?,
                            "maskName" => layer.mask = Some(v.text),
                            "color" => layer.color = Some(v.text),
                            _ => {}
                        }
                    }
                    layers.push(layer);
                }
            }
            _ => i += 1,
        }
    }

    // Every primary name first, so a `maskName` cannot take a later layer's name.
    let primaries: HashSet<String> = layers.iter().map(|l| l.name.to_ascii_lowercase()).collect();
    let mut claimed = HashSet::new();
    let mut specs = Vec::with_capacity(layers.len());
    for (idx, l) in layers.into_iter().enumerate() {
        let mut aliases = Vec::new();
        if let Some(mask) = l.mask {
            let key = mask.to_ascii_lowercase();
            if !primaries.contains(&key) && claimed.insert(key) {
                aliases.push(SmolStr::new(mask));
            }
        }
        specs.push(LayerSpec {
            name: SmolStr::new(l.name),
            gds: l.number.map(|n| (n, l.datatype)).into_iter().collect(),
            z: z_order(idx, l.name),
            color: l
                .color
                .map_or_else(|| auto_color(l.name), |c| color_ref(&colors, c)),
            aliases,
        });
    }
    PdkStack::from_specs(specs, PdkPreset::Generic)
}

/// Reads and parses a Synopsys `.tf` Tech File from disk.
pub fn from_tf_file(path: &Path) -> Result<PdkStack> {
    read(path, "tech file", from_tf)
}

/// Parses a Milkyway `.map` layer map (`D/T/A MW_Layer[:dt] StreamLayer[:dt]`) into a [`PdkStack`].
///
/// Pairs gather on the MW layer's name before `:` (`met1:pin` is `met1`);
/// a numeric MW layer keeps its number as its name. A stream datatype left
/// out is 0. Layers stack in first-appearance order.
pub fn from_map(text: &str) -> Result<PdkStack> {
    let mut specs: Vec<LayerSpec> = Vec::new();
    let mut by_name: HashMap<String, usize> = HashMap::new();
    for (n, raw) in text.lines().enumerate() {
        let line = raw.split(['#', ';']).next().unwrap_or("");
        let line = line.split("//").next().unwrap_or("");
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.is_empty() {
            continue;
        }
        let bad = || {
            anyhow!(
                "line {}: expected `D|T|A MW_Layer[:dt] StreamLayer[:dt]`, found `{}`",
                n + 1,
                raw.trim()
            )
        };
        let (mw, layer, datatype) = match fields[..] {
            [k, mw, s] if MAP_KINDS.contains(&k) => match s.split_once(':') {
                Some((l, d)) => (mw, l, d),
                None => (mw, s, "0"),
            },
            [k, mw, l, d] if MAP_KINDS.contains(&k) => (mw, l, d),
            _ => return Err(bad()),
        };
        let pair = (
            layer.parse::<i16>().map_err(|_| bad())?,
            datatype.parse::<i16>().map_err(|_| bad())?,
        );
        let base = mw.split_once(':').map_or(mw, |(b, _)| b);
        let idx = *by_name.entry(base.to_ascii_lowercase()).or_insert_with(|| {
            specs.push(LayerSpec {
                name: SmolStr::new(base),
                gds: Vec::new(),
                z: z_order(specs.len(), base),
                color: map_color(base),
                aliases: Vec::new(),
            });
            specs.len() - 1
        });
        if !specs[idx].gds.contains(&pair) {
            specs[idx].gds.push(pair);
        }
    }
    PdkStack::from_specs(specs, PdkPreset::Generic)
}

/// Reads and parses a Milkyway `.map` layer map from disk.
pub fn from_map_file(path: &Path) -> Result<PdkStack> {
    read(path, "Milkyway layer map", from_map)
}

fn read(path: &Path, what: &str, parse: fn(&str) -> Result<PdkStack>) -> Result<PdkStack> {
    let text = sililand_core::io::read_to_string_maybe_gz(path)
        .with_context(|| format!("cannot read {what} {}", path.display()))?;
    parse(&text).with_context(|| format!("invalid {what} {}", path.display()))
}

/// `prBoundary` at the bottom, every other layer 10 apart in file order.
fn z_order(idx: usize, name: &str) -> i32 {
    if name.eq_ignore_ascii_case("prBoundary") {
        0
    } else {
        idx as i32 * 10
    }
}

#[derive(Default)]
struct TfLayer<'a> {
    name: &'a str,
    number: Option<i16>,
    datatype: i16,
    mask: Option<&'a str>,
    color: Option<&'a str>,
}

/// A `.tf` token: a word, number or symbol, or a quoted string's contents.
#[derive(Clone, Copy)]
struct Tok<'a> {
    text: &'a str,
    quoted: bool,
    line: usize,
}

impl Tok<'_> {
    fn is(&self, sym: &str) -> bool {
        !self.quoted && self.text == sym
    }

    fn symbol(&self) -> bool {
        !self.quoted && self.text.len() == 1 && SYMBOLS.contains(&self.text.as_bytes()[0])
    }
}

const SYMBOLS: &[u8] = b"{}=;(),";
const MAP_KINDS: [&str; 3] = ["D", "T", "A"];

/// Splits `.tf` text into tokens, dropping `//` and `/* */` comments.
fn tokenize<'a>(text: &'a str) -> Result<Vec<Tok<'a>>> {
    let tok = |text: &'a str, quoted, line| Tok { text, quoted, line };
    let b = text.as_bytes();
    let (mut i, mut line, mut out) = (0, 1, Vec::new());
    while i < b.len() {
        let start = i;
        match b[i] {
            b'\n' => {
                line += 1;
                i += 1;
            }
            c if c.is_ascii_whitespace() => i += 1,
            b'/' if b[i..].starts_with(b"//") => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if b[i..].starts_with(b"/*") => {
                let end = text[i + 2..]
                    .find("*/")
                    .ok_or_else(|| anyhow!("line {line}: `/*` comment is never closed"))?;
                i += end + 4;
                line += text[start..i].matches('\n').count();
            }
            b'"' => {
                let end = text[i + 1..]
                    .find('"')
                    .ok_or_else(|| anyhow!("line {line}: string is never closed"))?;
                out.push(tok(&text[i + 1..i + 1 + end], true, line));
                i += end + 2;
                line += text[start..i].matches('\n').count();
            }
            c if SYMBOLS.contains(&c) => {
                out.push(tok(&text[i..i + 1], false, line));
                i += 1;
            }
            _ => {
                while i < b.len()
                    && !b[i].is_ascii_whitespace()
                    && !SYMBOLS.contains(&b[i])
                    && b[i] != b'"'
                    && !b[i..].starts_with(b"//")
                    && !b[i..].starts_with(b"/*")
                {
                    i += 1;
                }
                out.push(tok(&text[start..i], false, line));
            }
        }
    }
    Ok(out)
}

/// The `key = value` pairs of the block opened at `open`, skipping nested
/// blocks and `( ... )` lists, and the index past its `}`.
fn properties<'a>(toks: &[Tok<'a>], open: usize) -> Result<(Vec<(&'a str, Tok<'a>)>, usize)> {
    let mut props = Vec::new();
    let mut i = open + 1;
    loop {
        let Some(t) = toks.get(i) else {
            bail!("line {}: `{{` is never closed", toks[open].line);
        };
        if t.is("}") {
            return Ok((props, i + 1));
        }
        if t.is("{") {
            i = close(toks, i, "{", "}")?;
        } else if toks.get(i + 1).is_some_and(|e| e.is("=")) {
            let Some(&v) = toks.get(i + 2).filter(|v| v.is("(") || !v.symbol()) else {
                bail!("line {}: `{}` has no value", t.line, t.text);
            };
            props.push((t.text, v));
            i = if v.is("(") {
                close(toks, i + 2, "(", ")")?
            } else {
                i + 3
            };
        } else {
            i += 1;
        }
    }
}

/// The index past the `close` matching the `open` at `at`.
fn close(toks: &[Tok], at: usize, open: &str, close: &str) -> Result<usize> {
    let mut depth = 0;
    for (i, t) in toks.iter().enumerate().skip(at) {
        if t.is(open) {
            depth += 1;
        } else if t.is(close) {
            depth -= 1;
            if depth == 0 {
                return Ok(i + 1);
            }
        }
    }
    bail!("line {}: `{open}` is never closed", toks[at].line)
}

fn number<T: FromStr>(key: &str, v: Tok) -> Result<T> {
    v.text
        .parse()
        .map_err(|_| anyhow!("line {}: `{key}` has an invalid value `{}`", v.line, v.text))
}

const BASIC_COLORS: [(&str, [u8; 3]); 10] = [
    ("red", [255, 0, 0]),
    ("green", [0, 255, 0]),
    ("blue", [0, 0, 255]),
    ("yellow", [255, 255, 0]),
    ("cyan", [0, 255, 255]),
    ("magenta", [255, 0, 255]),
    ("white", [255, 255, 255]),
    ("orange", [255, 165, 0]),
    ("purple", [160, 32, 240]),
    ("gray", [190, 190, 190]),
];

/// A `.tf` `color` value: a `Color` block's number or name, a basic colour
/// name, `#RRGGBB`, else a stable colour derived from the value.
fn color_ref(colors: &HashMap<String, Rgba>, value: &str) -> Rgba {
    let key = value.to_ascii_lowercase();
    if let Some(&c) = colors.get(&key) {
        return c;
    }
    if let Some((_, [r, g, b])) = BASIC_COLORS.iter().find(|(n, _)| *n == key) {
        return Rgba::rgb(*r, *g, *b);
    }
    if let Some(hex) = key.strip_prefix('#')
        && hex.len() == 6
        && let Ok(v) = u32::from_str_radix(hex, 16)
    {
        return Rgba::rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
    }
    auto_color(&key)
}

const METAL_COLORS: [[u8; 3]; 5] = [
    [78, 168, 222],
    [255, 107, 107],
    [81, 207, 102],
    [200, 120, 255],
    [255, 230, 120],
];
const VIA_COLORS: [[u8; 3]; 4] = [
    [255, 212, 59],
    [255, 170, 60],
    [150, 230, 230],
    [255, 140, 200],
];

/// `.map` layers carry no colour: boundary, diffusion, poly, metal `n` and
/// via `n` names get a fixed palette, any other name `auto_color`.
fn map_color(name: &str) -> Rgba {
    let n = name.to_ascii_lowercase();
    let level = |prefix: &str| {
        let digits = n.strip_prefix(prefix)?;
        if digits.is_empty() {
            Some(1)
        } else {
            digits.parse::<usize>().ok()
        }
    };
    let pick = |table: &[[u8; 3]], level: usize| {
        let [r, g, b] = table[level.saturating_sub(1) % table.len()];
        Rgba::rgb(r, g, b)
    };
    if n.contains("boundary") {
        Rgba::rgb(110, 118, 136)
    } else if n.starts_with("diff") || n == "active" {
        Rgba::rgb(70, 200, 90)
    } else if n.starts_with("poly") {
        Rgba::rgb(230, 70, 70)
    } else if let Some(l) = level("via") {
        pick(&VIA_COLORS, l)
    } else if let Some(l) = level("met").or_else(|| level("metal")) {
        pick(&METAL_COLORS, l)
    } else {
        auto_color(&n)
    }
}
