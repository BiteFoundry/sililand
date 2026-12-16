//! Streaming IEEE 1481 SPEF (StarRC) parasitic RC summary parser and
//! `LayerId::PARASITIC_RC` heatmap overlay for Schematic and Physical Layout.

use std::collections::HashMap;
use std::io::BufRead;
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use smol_str::SmolStr;

use crate::io::open_buf_tracked;
use crate::name::{strip_bus_bit, unescape_def};

pub use super::spef_overlay::{
    apply_layout_rc_overlay, apply_schematic_rc_overlay, strip_rc_overlay,
};
pub use crate::scene::rc_heat_color;

#[derive(Debug, Clone, PartialEq)]
pub struct NetParasitics {
    pub net_name: SmolStr,
    /// Total lumped capacitance in femtofarads (`fF`).
    pub total_cap_ff: f64,
    /// Sum of `*RES` segment resistances in ohms (`Ω`).
    pub total_res_ohm: f64,
    /// Wire RC delay approximation: `0.5 * total_res_ohm * total_cap_ff * 1e-3` (`ps`).
    pub elmore_ps: f64,
    /// Percentile rank in `0.0..=100.0` (`100.0` = hottest / worst net).
    pub rank_pct: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpefSummary {
    pub design: SmolStr,
    pub divider: char,
    pub bus_delimiters: (char, char),
    /// Nets sorted worst-first: `(elmore_ps desc, total_cap_ff desc, net_name asc)`.
    pub nets: Vec<NetParasitics>,
    by_name: HashMap<SmolStr, usize>,
    by_bus: HashMap<SmolStr, usize>,
}

impl SpefSummary {
    /// Builds a ranked [`SpefSummary`] from extracted per-net parasitic totals.
    pub fn from_nets(
        design: impl Into<SmolStr>,
        divider: char,
        bus_delimiters: (char, char),
        mut nets: Vec<NetParasitics>,
    ) -> Self {
        nets.sort_by(|a, b| {
            b.elmore_ps
                .total_cmp(&a.elmore_ps)
                .then_with(|| b.total_cap_ff.total_cmp(&a.total_cap_ff))
                .then_with(|| a.net_name.cmp(&b.net_name))
        });
        let n = nets.len();
        let mut by_name = HashMap::with_capacity(n);
        let mut by_bus = HashMap::new();
        for (i, net) in nets.iter_mut().enumerate() {
            net.rank_pct = if n <= 1 {
                100.0
            } else {
                100.0 * (n - 1 - i) as f32 / (n - 1) as f32
            };
            by_name.entry(net.net_name.clone()).or_insert(i);
            let mut b = net.net_name.as_str();
            while let Some(base) = strip_bus_bit(b, bus_delimiters) {
                by_bus.entry(SmolStr::new(base)).or_insert(i);
                b = base;
            }
        }
        Self {
            design: design.into(),
            divider,
            bus_delimiters,
            nets,
            by_name,
            by_bus,
        }
    }

    /// 3-step net lookup (exact -> bus worst-bit -> stripped-bit exact `by_name` only),
    /// then the same for a DEF-escaped name read plainly (`alu_result\[0\]`).
    /// A missing bit like `alu_result[99]` never falls back to a sibling bit `alu_result[0]`.
    pub fn lookup(&self, name: &str) -> Option<&NetParasitics> {
        self.find(name).or_else(|| match unescape_def(name) {
            std::borrow::Cow::Owned(plain) => self.find(&plain),
            std::borrow::Cow::Borrowed(_) => None,
        })
    }

    fn find(&self, name: &str) -> Option<&NetParasitics> {
        if let Some(&idx) = self.by_name.get(name) {
            return self.nets.get(idx);
        }
        if let Some(&idx) = self.by_bus.get(name) {
            return self.nets.get(idx);
        }
        let mut base = name;
        while let Some(next) = strip_bus_bit(base, self.bus_delimiters) {
            if let Some(&idx) = self.by_name.get(next) {
                return self.nets.get(idx);
            }
            base = next;
        }
        None
    }

    /// Returns up to `n` worst nets in descending RC order.
    pub fn top_nets(&self, n: usize) -> &[NetParasitics] {
        &self.nets[..n.min(self.nets.len())]
    }
}

/// Streams a SPEF input into a [`SpefSummary`].
///
/// Keeps per-net totals only: `*D_NET` total capacitance and the sum of its
/// `*RES` values, scaled by `*C_UNIT` / `*R_UNIT` (`min:typ:max` -> `typ`).
/// `*CONN`, `*CAP`, `*INDUC`, `*R_NET` and other sections are read past
/// without storing their records.
pub fn parse_spef(reader: impl BufRead) -> Result<SpefSummary> {
    let mut lx = Lexer::new(reader);
    let (mut design, mut divider, mut bus) = (SmolStr::default(), '/', ('[', ']'));
    let (mut c_mult, mut r_mult) = (1.0, 1.0);
    let mut names: HashMap<SmolStr, SmolStr> = HashMap::new();
    let mut nets = Vec::new();
    while lx.advance()? {
        match lx.tok() {
            "*DESIGN" => {
                want(&mut lx, "*DESIGN")?;
                design = SmolStr::new(lx.tok().trim_matches('"'));
            }
            "*DIVIDER" => {
                want(&mut lx, "*DIVIDER")?;
                divider = lx.tok().chars().next().unwrap_or(divider);
            }
            "*DELIMITER" => want(&mut lx, "*DELIMITER")?,
            "*BUS_DELIMITER" => {
                want(&mut lx, "*BUS_DELIMITER")?;
                let mut pair = lx.tok().to_owned();
                // `[]` or `[ ]`: a lone prefix may be followed by its suffix.
                if pair.chars().count() == 1 && lx.advance()? {
                    match lx.tok() {
                        t if is_keyword(t) => lx.hold(),
                        t => pair.push_str(t),
                    }
                }
                let mut cs = pair.chars();
                bus = match (cs.next(), cs.next(), cs.next()) {
                    (Some(open), Some(close), None) => (open, close),
                    _ => bail!("line {}: unsupported *BUS_DELIMITER `{pair}`", lx.line),
                };
            }
            "*C_UNIT" => c_mult = unit(&mut lx, "*C_UNIT", C_UNITS)?,
            "*R_UNIT" => r_mult = unit(&mut lx, "*R_UNIT", R_UNITS)?,
            // Entries are `*<id> <name>` up to the next keyword; `*7:1`
            // elsewhere is a node, never a name map entry.
            "*NAME_MAP" => {
                while lx.advance()? {
                    if !is_ref(lx.tok()) {
                        lx.hold();
                        break;
                    }
                    let id = SmolStr::new(lx.tok());
                    want(&mut lx, "*NAME_MAP")?;
                    names.insert(id, SmolStr::new(lx.tok()));
                }
            }
            "*D_NET" => nets.push(d_net(&mut lx, &names, c_mult, r_mult)?),
            "*R_NET" | "*D_PNET" | "*R_PNET" => while lx.advance()? && lx.tok() != "*END" {},
            _ => {}
        }
    }
    if nets.is_empty() {
        bail!("line {}: no *D_NET entries found", lx.line);
    }
    Ok(SpefSummary::from_nets(design, divider, bus, nets))
}

/// Reads and parses a SPEF file from disk.
pub fn load_spef(path: &Path) -> Result<SpefSummary> {
    let file = open_buf_tracked(path)
        .with_context(|| format!("cannot open SPEF file {}", path.display()))?;
    parse_spef(file).with_context(|| format!("invalid SPEF file {}", path.display()))
}

/// `*C_UNIT` names to femtofarads (`NF`/`UF`/`F` extend IEEE 1481's `FF`/`PF`).
const C_UNITS: &[(&str, f64)] = &[
    ("FF", 1.0),
    ("PF", 1e3),
    ("NF", 1e6),
    ("UF", 1e9),
    ("F", 1e15),
];
/// `*R_UNIT` names to ohms; uppercase `MOHM` is megaohm (extension).
const R_UNITS: &[(&str, f64)] = &[("OHM", 1.0), ("KOHM", 1e3), ("MOHM", 1e6)];

/// One `*D_NET` after its keyword, through `*END`.
fn d_net(
    lx: &mut Lexer<impl BufRead>,
    names: &HashMap<SmolStr, SmolStr>,
    c_mult: f64,
    r_mult: f64,
) -> Result<NetParasitics> {
    let start = lx.line;
    want(lx, "*D_NET")?;
    let net = lx.tok();
    let net_name = if is_ref(net) {
        names.get(net).cloned().ok_or_else(|| {
            anyhow!(
                "line {}: *D_NET refers to {net}, which *NAME_MAP does not define",
                lx.line
            )
        })?
    } else {
        SmolStr::new(net)
    };
    let total_cap_ff = number(lx, "*D_NET")? * c_mult;
    let (mut res, mut in_res) = (0.0, false);
    loop {
        if !lx.advance()? {
            bail!("line {start}: *D_NET {net_name} is missing *END");
        }
        match lx.tok() {
            "*END" => break,
            "*RES" => in_res = true,
            "*CONN" | "*CAP" | "*INDUC" => in_res = false,
            "*D_NET" | "*R_NET" | "*D_PNET" | "*R_PNET" => {
                bail!("line {start}: *D_NET {net_name} is missing *END")
            }
            // Sensitivity: `*SC <coeff>` or `*SC <i>:<v> ...`, up to the next record id.
            "*SC" if in_res => {
                let mut first = true;
                while lx.advance()? {
                    let t = lx.tok();
                    if is_keyword(t) || !(first || t.contains(':')) {
                        lx.hold();
                        break;
                    }
                    first = false;
                }
            }
            // `<id> <node1> <node2> <value>`, across lines or several per line.
            t if in_res && !is_keyword(t) => {
                want(lx, "*RES")?;
                want(lx, "*RES")?;
                res += number(lx, "*RES")?;
            }
            _ => {}
        }
    }
    let total_res_ohm = res * r_mult;
    Ok(NetParasitics {
        net_name,
        total_cap_ff,
        total_res_ohm,
        elmore_ps: 0.5 * total_res_ohm * total_cap_ff * 1e-3,
        rank_pct: 0.0,
    })
}

/// `*NAME`: a section or record keyword.
fn is_keyword(t: &str) -> bool {
    t.strip_prefix('*')
        .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_alphabetic()))
}

/// `*12` (or a node `*12:3`): a name map index.
fn is_ref(t: &str) -> bool {
    t.strip_prefix('*')
        .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()))
}

/// Advances to a value token of `what`, failing at a keyword or end of input.
fn want(lx: &mut Lexer<impl BufRead>, what: &str) -> Result<()> {
    if !lx.advance()? {
        bail!(
            "line {}: truncated {what} record: the input ends here",
            lx.line
        );
    }
    if is_keyword(lx.tok()) {
        bail!(
            "line {}: truncated {what} record: expected a value, found `{}`",
            lx.line,
            lx.tok()
        );
    }
    Ok(())
}

/// A value of `what`: a number, or the `typ` of `min:typ:max`.
fn number(lx: &mut Lexer<impl BufRead>, what: &str) -> Result<f64> {
    want(lx, what)?;
    let mut parts = lx.tok().split(':');
    let typ = match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(v), None, _, _) | (Some(_), Some(v), Some(_), None) => v.parse().ok(),
        _ => None,
    };
    typ.ok_or_else(|| anyhow!("line {}: invalid {what} value `{}`", lx.line, lx.tok()))
}

/// `<n> <unit>` as a multiplier from the `units` table.
fn unit(lx: &mut Lexer<impl BufRead>, what: &str, units: &[(&str, f64)]) -> Result<f64> {
    let n = number(lx, what)?;
    want(lx, what)?;
    match units.iter().find(|(name, _)| *name == lx.tok()) {
        Some((_, mult)) => Ok(n * mult),
        None => {
            let known: Vec<&str> = units.iter().map(|(name, _)| *name).collect();
            bail!(
                "line {}: unsupported {what} `{}` (expected {})",
                lx.line,
                lx.tok(),
                known.join(", ")
            )
        }
    }
}

/// Whitespace-separated tokens over one reused line buffer, with `//` and
/// `/* ... */` comments outside `"..."` and `\` escapes removed.
struct Lexer<R> {
    reader: R,
    buf: String,
    /// Scan position in `buf`.
    pos: usize,
    /// 1-based line number of `buf`.
    line: usize,
    in_comment: bool,
    /// The current token's byte range in `buf`.
    tok: (usize, usize),
    /// `advance` returns the current token again.
    held: bool,
}

impl<R: BufRead> Lexer<R> {
    fn new(reader: R) -> Self {
        Self {
            reader,
            buf: String::new(),
            pos: 0,
            line: 0,
            in_comment: false,
            tok: (0, 0),
            held: false,
        }
    }

    fn tok(&self) -> &str {
        &self.buf[self.tok.0..self.tok.1]
    }

    /// Puts the current token back for the next `advance`.
    fn hold(&mut self) {
        self.held = true;
    }

    /// Moves to the next token; `false` at the end of input.
    fn advance(&mut self) -> Result<bool> {
        if std::mem::take(&mut self.held) {
            return Ok(true);
        }
        loop {
            let bytes = self.buf.as_bytes();
            let at = |i: usize, s: &[u8]| bytes[i..].starts_with(s);
            let mut i = self.pos;
            if self.in_comment {
                match self.buf[i..].find("*/") {
                    Some(k) => {
                        self.pos = i + k + 2;
                        self.in_comment = false;
                        continue;
                    }
                    None => i = bytes.len(),
                }
            }
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i == bytes.len() || at(i, b"//") {
                self.buf.clear();
                self.pos = 0;
                if self.reader.read_line(&mut self.buf)? == 0 {
                    return Ok(false);
                }
                self.line += 1;
                continue;
            }
            if at(i, b"/*") {
                self.in_comment = true;
                self.pos = i + 2;
                continue;
            }
            let (start, mut quoted, mut escaped) = (i, false, false);
            while i < bytes.len() {
                let b = bytes[i];
                if escaped {
                    escaped = false;
                } else if b == b'\\' {
                    escaped = true;
                } else if b == b'"' {
                    quoted = !quoted;
                } else if !quoted && (b.is_ascii_whitespace() || at(i, b"//") || at(i, b"/*")) {
                    break;
                }
                i += 1;
            }
            self.tok = (start, i);
            self.pos = i;
            return Ok(true);
        }
    }
}
