//! The deck reader: `X`/`R`/`C`/`V`/`I` elements, `.SUBCKT`/`.ENDS`,
//! `.PARAM`, `.INCLUDE`/`.INC`/`.LIB`, `.GLOBAL` and `.END`; other
//! elements and directives are read past. Files a deck refers to are listed,
//! never opened.

use std::io::BufRead;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use smol_str::SmolStr;

use sililand_core::io::{finish_gz, is_gz, open_buf_tracked};

/// A SPICE deck: its top level, its subcircuits and what it refers to.
#[derive(Debug, Clone, Default)]
pub struct SpiceDeck {
    /// Line 1 when it is neither a directive nor an element.
    pub title: Option<SmolStr>,
    /// `.GLOBAL` nodes, rails like `0`, `gnd` and `vdd`.
    pub globals: Vec<SmolStr>,
    /// `.INCLUDE`, `.INC` and `.LIB` references, in deck order.
    pub includes: Vec<SpiceInclude>,
    /// Every `.SUBCKT`, a nested one included, in the order they close.
    pub subckts: Vec<SubcktDef>,
    /// What lies outside every `.SUBCKT`.
    pub top: SpiceBody,
    /// The file [`load_spice`] read.
    pub source_path: Option<PathBuf>,
}

eq_ignoring!(SpiceDeck { title, globals, includes, subckts, top } ignoring { source_path });

/// The parameters and elements of the top level or of one subcircuit.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpiceBody {
    pub params: Vec<SpiceParam>,
    pub instances: Vec<SpiceInstance>,
    pub resistors: Vec<SpiceResistor>,
    pub capacitors: Vec<SpiceCapacitor>,
    pub sources: Vec<SpiceSource>,
}

#[derive(Debug, Clone)]
pub struct SubcktDef {
    pub name: SmolStr,
    pub pins: Vec<SmolStr>,
    pub body: SpiceBody,
    pub line: u32,
}

eq_ignoring!(SubcktDef { name, pins, body } ignoring { line });

/// A file the deck refers to, with the `.LIB` section named after it.
#[derive(Debug, Clone)]
pub struct SpiceInclude {
    pub path: SmolStr,
    pub corner: Option<SmolStr>,
    pub line: u32,
}

eq_ignoring!(SpiceInclude { path, corner } ignoring { line });

/// A `.PARAM`; `value` is `None` for an expression beyond a number or a name.
#[derive(Debug, Clone)]
pub struct SpiceParam {
    pub name: SmolStr,
    pub value: Option<f64>,
    pub line: u32,
}

eq_ignoring!(SpiceParam { name, value } ignoring { line });

/// An `X` subcircuit instance.
#[derive(Debug, Clone)]
pub struct SpiceInstance {
    pub name: SmolStr,
    pub nodes: Vec<SmolStr>,
    pub subckt: SmolStr,
    pub line: u32,
}

eq_ignoring!(SpiceInstance { name, nodes, subckt } ignoring { line });

/// An `R`; `ohm` is `None` when its value is an expression this reader leaves.
#[derive(Debug, Clone)]
pub struct SpiceResistor {
    pub name: SmolStr,
    pub a: SmolStr,
    pub b: SmolStr,
    pub ohm: Option<f64>,
    pub line: u32,
}

eq_ignoring!(SpiceResistor { name, a, b, ohm } ignoring { line });

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapKind {
    /// One end on a rail.
    Grounded,
    /// Between two signal nodes.
    Coupling,
}

/// A `C`, in femtofarads; `cap_ff` is `None` as for [`SpiceResistor::ohm`].
#[derive(Debug, Clone)]
pub struct SpiceCapacitor {
    pub name: SmolStr,
    pub a: SmolStr,
    pub b: SmolStr,
    pub cap_ff: Option<f64>,
    pub kind: CapKind,
    pub line: u32,
}

eq_ignoring!(SpiceCapacitor { name, a, b, cap_ff, kind } ignoring { line });

/// A `V` or `I` source between `pos` and `neg`.
#[derive(Debug, Clone)]
pub struct SpiceSource {
    pub name: SmolStr,
    pub pos: SmolStr,
    pub neg: SmolStr,
    pub line: u32,
}

eq_ignoring!(SpiceSource { name, pos, neg } ignoring { line });

impl SpiceDeck {
    /// `0`, `gnd`, `vss`, `vgnd`, `vdd` or `vpwr` in any case, or a
    /// `.GLOBAL` node; a trailing `!` is read past.
    pub fn is_rail(&self, node: &str) -> bool {
        is_rail(&self.globals, node)
    }
}

fn is_rail(globals: &[SmolStr], node: &str) -> bool {
    let bare = |n: &str| n.strip_suffix('!').unwrap_or(n).to_owned();
    let node = bare(node);
    node == "0"
        || ["gnd", "vss", "vgnd", "vdd", "vpwr"]
            .iter()
            .any(|r| r.eq_ignore_ascii_case(&node))
        || globals.iter().any(|g| bare(g).eq_ignore_ascii_case(&node))
}

/// Reads a deck from `text`.
pub fn parse_spice(text: &str) -> Result<SpiceDeck> {
    let mut parser = Parser::default();
    for (i, raw) in text.lines().enumerate() {
        if !parser.line(raw, u32::try_from(i + 1).unwrap_or(u32::MAX))? {
            break;
        }
    }
    parser.finish()
}

/// Reads the deck at `path`, gzip-compressed when it ends in `.gz`. A
/// compressed file is read to its end, `.END` or not, so a cut trailer fails.
pub fn load_spice(path: &Path) -> Result<SpiceDeck> {
    let invalid = || format!("invalid SPICE deck {}", path.display());
    let mut reader = open_buf_tracked(path)
        .with_context(|| format!("cannot open SPICE deck {}", path.display()))?;
    let mut parser = Parser::default();
    let (mut buf, mut line) = (String::new(), 0u32);
    loop {
        buf.clear();
        if reader.read_line(&mut buf).with_context(invalid)? == 0 {
            break;
        }
        line = line.saturating_add(1);
        if !parser.line(&buf, line).with_context(invalid)? {
            break;
        }
    }
    finish_gz(reader, is_gz(path)).with_context(invalid)?;
    let mut deck = parser.finish().with_context(invalid)?;
    deck.source_path = Some(path.to_path_buf());
    Ok(deck)
}

/// Directives line 1 is read as rather than as the title.
const DIRECTIVES: [&str; 14] = [
    ".subckt", ".ends", ".include", ".inc", ".lib", ".global", ".param", ".end", ".tran", ".meas",
    ".probe", ".options", ".option", ".ic",
];

#[derive(Default)]
struct Parser {
    deck: SpiceDeck,
    /// The `.SUBCKT`s open around the current line, innermost last.
    open: Vec<SubcktDef>,
    /// The logical line read so far and its first physical line.
    pending: Option<(String, u32)>,
}

impl Parser {
    /// Takes physical line `no`; false once `.END` ends the deck.
    fn line(&mut self, raw: &str, no: u32) -> Result<bool> {
        let raw = raw.trim_end_matches(['\r', '\n']);
        if raw.trim_start().starts_with('*') {
            if no == 1 {
                self.deck.title = Some(raw.trim().into());
            }
            return Ok(true);
        }
        let text = strip_comment(raw).trim();
        if text.is_empty() {
            return Ok(true);
        }
        if let Some(more) = text.strip_prefix('+') {
            if let Some((pending, _)) = &mut self.pending {
                pending.push(' ');
                pending.push_str(more);
            }
            return Ok(true);
        }
        self.flush()?;
        let head = text.split_whitespace().next().unwrap_or_default();
        if head.eq_ignore_ascii_case(".end") {
            return Ok(false);
        }
        self.pending = Some((text.to_owned(), no));
        Ok(true)
    }

    /// Reads the pending logical line.
    fn flush(&mut self) -> Result<()> {
        let Some((text, line)) = self.pending.take() else {
            return Ok(());
        };
        let toks = tokens(&text);
        let head = toks[0].to_ascii_lowercase();
        let first = line == 1;
        if head.starts_with('.') {
            if first && !DIRECTIVES.contains(&head.as_str()) {
                self.deck.title = Some(text.into());
                return Ok(());
            }
            return self.directive(&head, &toks[1..], line);
        }
        if !matches!(head.as_bytes()[0], b'x' | b'r' | b'c' | b'v' | b'i') {
            // Other elements lie outside this reader.
            if first {
                self.deck.title = Some(text.into());
            }
            return Ok(());
        }
        if !self.element(&toks, line, first) {
            if !first {
                bail!("line {line}: `{text}` is not a complete element");
            }
            self.deck.title = Some(text.into());
        }
        Ok(())
    }

    fn directive(&mut self, head: &str, args: &[String], line: u32) -> Result<()> {
        match head {
            ".subckt" => {
                let Some((name, rest)) = args.split_first() else {
                    bail!("line {line}: .SUBCKT has no name");
                };
                let n = rest
                    .iter()
                    .position(|t| t.contains('=') || t.eq_ignore_ascii_case("params:"))
                    .unwrap_or(rest.len());
                self.open.push(SubcktDef {
                    name: name.into(),
                    pins: rest[..n].iter().map(SmolStr::new).collect(),
                    body: SpiceBody::default(),
                    line,
                });
                self.params(&rest[n..], line);
            }
            ".ends" => {
                let Some(def) = self.open.pop() else {
                    bail!("line {line}: .ENDS without .SUBCKT");
                };
                self.deck.subckts.push(def);
            }
            ".include" | ".inc" | ".lib" => {
                let Some(path) = args.first() else {
                    bail!("line {line}: {} names no file", head.to_ascii_uppercase());
                };
                self.deck.includes.push(SpiceInclude {
                    path: unquote(path).into(),
                    corner: args.get(1).filter(|_| head == ".lib").map(SmolStr::new),
                    line,
                });
            }
            ".global" => self.deck.globals.extend(args.iter().map(SmolStr::new)),
            ".param" => self.params(args, line),
            // .TRAN, .MEAS, .PROBE, .OPTIONS, .IC and the rest.
            _ => {}
        }
        Ok(())
    }

    /// `name=value` assignments into the current scope.
    fn params(&mut self, args: &[String], line: u32) {
        for (name, value) in args.iter().filter_map(|a| a.split_once('=')) {
            let param = SpiceParam {
                name: name.into(),
                value: self.value(value).map(|v| si(v, 0)),
                line,
            };
            self.body().params.push(param);
        }
    }

    /// Reads an `X`, `R`, `C`, `V` or `I` line; false when it is not one,
    /// on line 1 also when `R`/`C`/`V`/`I` give no numeric value.
    fn element(&mut self, toks: &[String], line: u32, first: bool) -> bool {
        let name = SmolStr::new(&toks[0]);
        let (pos, kv): (Vec<&String>, Vec<&String>) =
            toks[1..].iter().partition(|t| !t.contains('='));
        let key = |k: &str| {
            kv.iter().find_map(|t| {
                let (key, v) = t.split_once('=')?;
                key.eq_ignore_ascii_case(k).then_some(v)
            })
        };
        let letter = toks[0].as_bytes()[0].to_ascii_lowercase();
        match letter {
            b'r' | b'c' => {
                let [a, b, rest @ ..] = &pos[..] else {
                    return false;
                };
                let (shift, k) = if letter == b'r' { (0, "r") } else { (15, "c") };
                let raw = rest.first().map(|t| t.as_str()).or_else(|| key(k));
                let mut v = raw.and_then(|t| self.value(t)).map(|v| si(v, shift));
                if first && v.is_none() {
                    return false;
                }
                let m = key("m").and_then(|t| self.value(t)).map(|m| si(m, 0));
                if let Some(m) = m.filter(|m| m.is_finite() && *m > 0.0) {
                    v = v.map(|v| if letter == b'r' { v / m } else { v * m });
                }
                let (a, b) = (SmolStr::new(a), SmolStr::new(b));
                if letter == b'r' {
                    let r = SpiceResistor {
                        name,
                        a,
                        b,
                        ohm: v,
                        line,
                    };
                    self.body().resistors.push(r);
                } else {
                    let kind = CapKind::Coupling;
                    let c = SpiceCapacitor {
                        name,
                        a,
                        b,
                        cap_ff: v,
                        kind,
                        line,
                    };
                    self.body().capacitors.push(c);
                }
            }
            b'v' | b'i' => {
                let [p, n, rest @ ..] = &pos[..] else {
                    return false;
                };
                if first && !rest.iter().any(|t| number(t).is_some()) {
                    return false;
                }
                let (pos, neg) = (SmolStr::new(p), SmolStr::new(n));
                self.body().sources.push(SpiceSource {
                    name,
                    pos,
                    neg,
                    line,
                });
            }
            _ => {
                // Parameters and `PARAMS:` from the right, then an HSPICE `/`.
                let mut rest = &toks[1..];
                while let Some((last, init)) = rest.split_last()
                    && (last.contains('=') || last.eq_ignore_ascii_case("params:"))
                {
                    rest = init;
                }
                let Some((subckt, mut nodes)) = rest.split_last() else {
                    return false;
                };
                if let Some((slash, init)) = nodes.split_last()
                    && slash == "/"
                {
                    nodes = init;
                }
                if nodes.is_empty() {
                    return false;
                }
                self.body().instances.push(SpiceInstance {
                    name,
                    nodes: nodes.iter().map(SmolStr::new).collect(),
                    subckt: subckt.into(),
                    line,
                });
            }
        }
        true
    }

    fn body(&mut self) -> &mut SpiceBody {
        match self.open.last_mut() {
            Some(def) => &mut def.body,
            None => &mut self.deck.top,
        }
    }

    /// A number, or a `.PARAM` of an open scope or the top level, bare or as
    /// `'name'` / `{name}`; `None` for any other expression.
    fn value(&self, t: &str) -> Option<(f64, i32)> {
        let t = (t.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
            .or_else(|| t.strip_prefix('{').and_then(|s| s.strip_suffix('}')))
            .unwrap_or(t)
            .trim();
        let scopes = self.open.iter().rev().map(|d| &d.body);
        number(t).or_else(|| {
            scopes
                .chain([&self.deck.top])
                .find_map(|b| {
                    b.params
                        .iter()
                        .rev()
                        .find(|p| p.name.eq_ignore_ascii_case(t))
                })
                .and_then(|p| Some((p.value?, 0)))
        })
    }

    fn finish(mut self) -> Result<SpiceDeck> {
        self.flush()?;
        if let Some(def) = self.open.last() {
            bail!("line {}: .SUBCKT {} has no .ENDS", def.line, def.name);
        }
        let mut deck = self.deck;
        let globals = std::mem::take(&mut deck.globals);
        let bodies =
            std::iter::once(&mut deck.top).chain(deck.subckts.iter_mut().map(|d| &mut d.body));
        for c in bodies.flat_map(|b| &mut b.capacitors) {
            if is_rail(&globals, &c.a) || is_rail(&globals, &c.b) {
                c.kind = CapKind::Grounded;
            }
        }
        deck.globals = globals;
        Ok(deck)
    }
}

/// `raw` before a `;`, or a `$` at its start or after a space, outside
/// `'...'`, `"..."` and `{...}`.
fn strip_comment(raw: &str) -> &str {
    let (mut close, mut after_space) = (None, true);
    for (i, c) in raw.char_indices() {
        match close {
            Some(end) if c == end => close = None,
            Some(_) => {}
            None => match c {
                ';' => return &raw[..i],
                '$' if after_space => return &raw[..i],
                '\'' | '"' => close = Some(c),
                '{' => close = Some('}'),
                _ => {}
            },
        }
        after_space = c.is_whitespace();
    }
    raw
}

/// The words of a logical line, a `'...'`, `"..."` or `{...}` kept whole,
/// with `name = value` joined into `name=value`.
fn tokens(text: &str) -> Vec<String> {
    let (mut words, mut word, mut close) = (Vec::new(), String::new(), None);
    for c in text.chars() {
        match close {
            Some(end) => {
                word.push(c);
                if c == end {
                    close = None;
                }
            }
            None if c.is_whitespace() => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            None => {
                close = match c {
                    '\'' | '"' => Some(c),
                    '{' => Some('}'),
                    _ => None,
                };
                word.push(c);
            }
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    let mut out: Vec<String> = Vec::with_capacity(words.len());
    for w in words {
        match out.last_mut() {
            Some(last) if last.ends_with('=') || w.starts_with('=') => last.push_str(&w),
            _ => out.push(w),
        }
    }
    out
}

fn unquote(t: &str) -> &str {
    ['\'', '"']
        .iter()
        .find_map(|&q| t.strip_prefix(q)?.strip_suffix(q))
        .unwrap_or(t)
}

/// A SPICE number as `(mantissa, power of ten)`: digits, an `e` exponent,
/// then the longest scale suffix (`meg` and `mil` before `m`) and unit
/// letters such as `F`, `ohm`, `V` or `A`, read past.
fn number(t: &str) -> Option<(f64, i32)> {
    const SCALES: [(&str, f64, i32); 11] = [
        ("meg", 1.0, 6),
        ("mil", 25.4, -6),
        ("t", 1.0, 12),
        ("g", 1.0, 9),
        ("k", 1.0, 3),
        ("m", 1.0, -3),
        ("u", 1.0, -6),
        ("n", 1.0, -9),
        ("p", 1.0, -12),
        ("f", 1.0, -15),
        ("a", 1.0, -18),
    ];
    let b = t.as_bytes();
    let sign = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    let mut i = sign
        + b[sign..]
            .iter()
            .take_while(|c| c.is_ascii_digit() || **c == b'.')
            .count();
    if !b[sign..i].iter().any(u8::is_ascii_digit) {
        return None;
    }
    let mantissa: f64 = t[..i].parse().ok()?;
    let mut exp = 0i32;
    if matches!(b.get(i), Some(b'e' | b'E')) {
        let j = i + 1 + usize::from(matches!(b.get(i + 1), Some(b'+' | b'-')));
        let k = j + b[j..].iter().take_while(|c| c.is_ascii_digit()).count();
        if k > j {
            exp = t[i + 1..k].parse().ok()?;
            i = k;
        }
    }
    let rest = t[i..].to_ascii_lowercase();
    let (suffix, mul, shift) = SCALES
        .iter()
        .find(|s| rest.starts_with(s.0))
        .copied()
        .unwrap_or(("", 1.0, 0));
    if !rest[suffix.len()..]
        .bytes()
        .all(|c| c.is_ascii_alphabetic())
    {
        return None;
    }
    Some((mantissa * mul, exp.checked_add(shift)?))
}

/// `m * 10^(e + shift)`, dividing for a negative power so an exact decimal
/// such as `1.5e-15` in fF stays `1.5`.
fn si((m, e): (f64, i32), shift: i32) -> f64 {
    let e = e.saturating_add(shift);
    if e >= 0 {
        m * 10f64.powi(e)
    } else {
        m / 10f64.powi(e.saturating_neg())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_take_the_longest_scale_after_the_exponent() {
        let ff = |t: &str| number(t).map(|v| si(v, 15));
        assert_eq!(ff("1.5e-15"), Some(1.5));
        assert_eq!(ff("26f"), Some(26.0));
        assert_eq!(ff("26fF"), Some(26.0));
        assert_eq!(ff("0.2pF"), Some(200.0));
        assert_eq!(number("2meg").map(|v| si(v, 0)), Some(2e6));
        assert_eq!(number("3m").map(|v| si(v, 0)), Some(0.003));
        assert_eq!(number("1mil").map(|v| si(v, 6)), Some(25.4));
        assert_eq!(number("50ohm").map(|v| si(v, 0)), Some(50.0));
        assert_eq!(number("1.1V").map(|v| si(v, 0)), Some(1.1));
        assert_eq!(number("1k2"), None);
        assert_eq!(number("abc"), None);
    }

    #[test]
    fn comments_stop_outside_quotes_and_keep_dollar_names() {
        assert_eq!(strip_comment("R1 n$1 b 1k $ wire"), "R1 n$1 b 1k ");
        assert_eq!(strip_comment("R1 a b 'x;y' ; note"), "R1 a b 'x;y' ");
        assert_eq!(strip_comment("C1 a b {p $q} $c"), "C1 a b {p $q} ");
        assert_eq!(
            tokens("R1 a b r = 1k m= 2"),
            ["R1", "a", "b", "r=1k", "m=2"]
        );
        assert_eq!(
            tokens("X1 a 'p * 2' {q r}"),
            ["X1", "a", "'p * 2'", "{q r}"]
        );
    }
}
