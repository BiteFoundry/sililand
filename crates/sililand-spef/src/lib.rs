//! Streaming IEEE 1481 SPEF (StarRC) parasitic RC summary parser.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::hash::BuildHasher;
use std::io::{BufRead, ErrorKind};
use std::path::Path;
use std::sync::OnceLock;

use anyhow::{Context, Result, anyhow, bail};
use foldhash::fast::RandomState;
use hashbrown::HashTable;
use hashbrown::hash_table::Entry;
use smol_str::SmolStr;

use sililand_core::io::open_buf_tracked;
use sililand_core::name::{strip_bus_bit, unescape_def};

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

#[derive(Clone)]
pub struct SpefSummary {
    pub design: SmolStr,
    pub divider: char,
    pub bus_delimiters: (char, char),
    /// Nets sorted worst-first: `(elmore_ps desc, total_cap_ff desc, net_name asc)`.
    pub nets: Vec<NetParasitics>,
    hasher: RandomState,
    /// Index into `nets` per name, the first (worst) of equal names.
    by_name: HashTable<usize>,
    /// `(index into nets, prefix length)` per bus prefix of a net name, its
    /// worst bit; built by the first lookup that needs it.
    by_bus: OnceLock<HashTable<(usize, usize)>>,
}

/// The lookup indices follow from the public fields, so only those compare and print.
impl PartialEq for SpefSummary {
    fn eq(&self, other: &Self) -> bool {
        (&self.design, self.divider, self.bus_delimiters, &self.nets)
            == (
                &other.design,
                other.divider,
                other.bus_delimiters,
                &other.nets,
            )
    }
}

impl fmt::Debug for SpefSummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SpefSummary")
            .field("design", &self.design)
            .field("divider", &self.divider)
            .field("bus_delimiters", &self.bus_delimiters)
            .field("nets", &self.nets)
            .finish_non_exhaustive()
    }
}

impl SpefSummary {
    /// Builds a ranked [`SpefSummary`] from extracted per-net parasitic totals.
    pub fn from_nets(
        design: impl Into<SmolStr>,
        divider: char,
        bus_delimiters: (char, char),
        mut nets: Vec<NetParasitics>,
    ) -> Self {
        sort_worst_first(&mut nets);
        nets.shrink_to_fit();
        let n = nets.len();
        for (i, net) in nets.iter_mut().enumerate() {
            net.rank_pct = if n <= 1 {
                100.0
            } else {
                (100.0 * (n - 1 - i) as f64 / (n - 1) as f64) as f32
            };
        }
        let hasher = RandomState::default();
        let mut by_name = HashTable::with_capacity(n);
        let name_of = |j: &usize| nets[*j].net_name.as_str();
        for (i, net) in nets.iter().enumerate() {
            let name = net.net_name.as_str();
            let hash = hasher.hash_one(name);
            let entry = by_name.entry(
                hash,
                |j| name_of(j) == name,
                |j| hasher.hash_one(name_of(j)),
            );
            if let Entry::Vacant(slot) = entry {
                slot.insert(i);
            }
        }
        Self {
            design: design.into(),
            divider,
            bus_delimiters,
            nets,
            hasher,
            by_name,
            by_bus: OnceLock::new(),
        }
    }

    /// 3-step net lookup (exact -> bus worst-bit -> stripped-bit exact `by_name` only),
    /// then the same for a DEF-escaped name read plainly (`alu_result\[0\]`).
    /// A missing bit like `alu_result[99]` never falls back to a sibling bit `alu_result[0]`.
    pub fn lookup(&self, name: &str) -> Option<&NetParasitics> {
        self.find(name).or_else(|| match unescape_def(name) {
            Cow::Owned(plain) => self.find(&plain),
            Cow::Borrowed(_) => None,
        })
    }

    fn find(&self, name: &str) -> Option<&NetParasitics> {
        let hash = self.hasher.hash_one(name);
        if let Some(net) = self.exact(hash, name) {
            return Some(net);
        }
        let bus = self
            .bus_index()
            .find(hash, |&(i, len)| self.prefix(i, len) == Some(name));
        if let Some(&(i, _)) = bus {
            return self.nets.get(i);
        }
        let mut base = name;
        while let Some(next) = strip_bus_bit(base, self.bus_delimiters) {
            if let Some(net) = self.exact(self.hasher.hash_one(next), next) {
                return Some(net);
            }
            base = next;
        }
        None
    }

    fn exact(&self, hash: u64, name: &str) -> Option<&NetParasitics> {
        let same = |&i: &usize| self.nets.get(i).is_some_and(|n| n.net_name == name);
        self.nets.get(*self.by_name.find(hash, same)?)
    }

    /// The first `len` bytes of the name of `nets[i]`, while `nets` still has them.
    fn prefix(&self, i: usize, len: usize) -> Option<&str> {
        self.nets.get(i)?.net_name.get(..len)
    }

    /// Every nested bus prefix (`a[0]` of `a[0][1]`, then `a`) of each net,
    /// to its first (worst) net.
    fn bus_index(&self) -> &HashTable<(usize, usize)> {
        self.by_bus.get_or_init(|| {
            let mut table = HashTable::new();
            let rehash = |&(i, len): &(usize, usize)| {
                self.hasher
                    .hash_one(self.prefix(i, len).unwrap_or_default())
            };
            for (i, net) in self.nets.iter().enumerate() {
                let mut name = net.net_name.as_str();
                while let Some(base) = strip_bus_bit(name, self.bus_delimiters) {
                    let hash = self.hasher.hash_one(base);
                    let same = |&(j, len): &(usize, usize)| self.prefix(j, len) == Some(base);
                    if let Entry::Vacant(slot) = table.entry(hash, same, rehash) {
                        slot.insert((i, base.len()));
                    }
                    name = base;
                }
            }
            table
        })
    }

    /// Returns up to `n` worst nets in descending RC order.
    pub fn top_nets(&self, n: usize) -> &[NetParasitics] {
        &self.nets[..n.min(self.nets.len())]
    }
}

/// Sorts `nets` worst-first (`elmore_ps` desc, `total_cap_ff` desc, `net_name`
/// asc), equal records in input order.
fn sort_worst_first(nets: &mut [NetParasitics]) {
    let mut order: Vec<usize> = (0..nets.len()).collect();
    order.sort_unstable_by(|&a, &b| {
        let (x, y) = (&nets[a], &nets[b]);
        (y.elmore_ps.total_cmp(&x.elmore_ps))
            .then_with(|| y.total_cap_ff.total_cmp(&x.total_cap_ff))
            .then_with(|| x.net_name.cmp(&y.net_name))
            .then(a.cmp(&b))
    });
    // `order[k]` is the input position of rank `k`: walk each cycle once.
    for start in 0..order.len() {
        let mut k = start;
        loop {
            let from = std::mem::replace(&mut order[k], k);
            if from == start {
                break;
            }
            nets.swap(k, from);
            k = from;
        }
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
    let mut names = NameMap::default();
    let mut nets = Vec::new();
    loop {
        lx.skip_plain_lines()?;
        if !lx.advance()? {
            break;
        }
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
            "*NAME_MAP" => loop {
                let entry = |t: &[&str]| match *t {
                    [id, name] if is_ref(id) => {
                        names.insert(id, name);
                        Some(())
                    }
                    _ => None,
                };
                if lx.fast_line(entry)?.is_some() {
                    continue;
                }
                if !lx.advance()? {
                    break;
                }
                if !is_ref(lx.tok()) {
                    lx.hold();
                    break;
                }
                let id = SmolStr::new(lx.tok());
                want(&mut lx, "*NAME_MAP")?;
                names.insert(&id, lx.tok());
            },
            "*D_NET" => nets.push(d_net(&mut lx, &names, c_mult, r_mult)?),
            "*R_NET" | "*D_PNET" | "*R_PNET" => loop {
                lx.skip_plain_lines()?;
                if !lx.advance()? || lx.tok() == "*END" {
                    break;
                }
            },
            _ => {}
        }
    }
    if nets.is_empty() {
        bail!("line {}: no *D_NET entries found", lx.line);
    }
    drop(names);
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
    names: &NameMap,
    c_mult: f64,
    r_mult: f64,
) -> Result<NetParasitics> {
    let start = lx.line;
    want(lx, "*D_NET")?;
    let net = lx.tok();
    let net_name = if is_ref(net) {
        names.get(net).map(SmolStr::new).ok_or_else(|| {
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
    // A whole `<id> <node1> <node2> <value>` line (or a blank one) at a record boundary.
    let res_line = |t: &[&str]| match *t {
        [] => Some(0.0),
        [_, _, _, v] => typ_value(v),
        _ => None,
    };
    loop {
        if in_res {
            while let Some(r) = lx.fast_line(res_line)? {
                res += r;
            }
        } else {
            lx.skip_plain_lines()?;
        }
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
    typ_value(lx.tok())
        .ok_or_else(|| anyhow!("line {}: invalid {what} value `{}`", lx.line, lx.tok()))
}

/// A number, or the `typ` of `min:typ:max`.
fn typ_value(t: &str) -> Option<f64> {
    let mut parts = t.split(':');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(v), None, _, _) | (Some(_), Some(v), Some(_), None) => decimal(v),
        _ => None,
    }
}

/// Powers of ten an `f64` holds exactly.
const POW10: [f64; 23] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
    1e17, 1e18, 1e19, 1e20, 1e21, 1e22,
];

/// `str::parse::<f64>`, reading plain `123.456` of at most 19 bytes directly:
/// a mantissa below `2^53` over one exact power of ten rounds once, as the
/// full parser does.
fn decimal(t: &str) -> Option<f64> {
    if t.len() <= 19 {
        let (mut m, mut frac, mut dot, mut digits) = (0u64, 0, false, 0);
        let plain = t.bytes().all(|c| match c {
            b'0'..=b'9' => {
                m = m * 10 + u64::from(c - b'0');
                frac += usize::from(dot);
                digits += 1;
                true
            }
            b'.' if !dot => {
                dot = true;
                true
            }
            _ => false,
        });
        if plain && digits > 0 && m < 1 << 53 {
            return Some(m as f64 / POW10[frac]);
        }
    }
    t.parse().ok()
}

/// One 64 MiB chunk of the name arena; a span's offset field holds any offset in it.
const CHUNK: usize = 1 << 26;
/// Names this long or longer do not fit a span's length field.
const MAX_SPAN_LEN: usize = 1 << 18;
/// Chunks a span's chunk field can number.
const MAX_CHUNKS: usize = 1 << 20;
/// An id without a span; no real span has every bit set, as `off + len <= 2^26`.
const NO_SPAN: u64 = u64::MAX;

/// `*NAME_MAP` entries, the last definition of each id winning. A decimal id
/// at most twice the entry count (`*12`) keeps a packed `chunk << 44 | off << 18
/// | len` span into 64 MiB name chunks; any other id (`*01`, `*1:2`, sparse) and
/// any name too long for a span keeps its own map entry.
#[derive(Default)]
struct NameMap {
    chunks: Vec<String>,
    spans: Vec<u64>,
    other: HashMap<SmolStr, SmolStr>,
    count: u64,
}

impl NameMap {
    fn insert(&mut self, id: &str, name: &str) {
        self.count += 1;
        let slot = (dense_id(id).and_then(|n| usize::try_from(n).ok()))
            .filter(|&n| n < self.spans.len() || (n as u128) < 2 * u128::from(self.count));
        let span = slot
            .filter(|_| name.len() < MAX_SPAN_LEN)
            .and_then(|_| self.push_name(name));
        match (slot, span) {
            (Some(n), Some(span)) => {
                if n >= self.spans.len() {
                    self.spans.resize(n + 1, NO_SPAN);
                }
                self.spans[n] = span;
                if !self.other.is_empty() {
                    self.other.remove(id);
                }
            }
            _ => {
                if let Some(old) = slot.and_then(|n| self.spans.get_mut(n)) {
                    *old = NO_SPAN;
                }
                self.other.insert(id.into(), name.into());
            }
        }
    }

    /// Appends `name` to the last chunk, or a new one when it would overflow.
    fn push_name(&mut self, name: &str) -> Option<u64> {
        if self
            .chunks
            .last()
            .is_none_or(|c| c.len() + name.len() > CHUNK)
        {
            if self.chunks.len() == MAX_CHUNKS {
                return None;
            }
            self.chunks.push(String::new());
        }
        let chunk = self.chunks.len() - 1;
        let c = &mut self.chunks[chunk];
        if c.capacity() - c.len() < name.len() {
            let grown = (c.capacity() * 2).clamp(4096, CHUNK);
            c.reserve_exact((grown - c.len()).max(name.len()));
        }
        let off = c.len();
        c.push_str(name);
        Some(((chunk as u64) << 44) | ((off as u64) << 18) | name.len() as u64)
    }

    fn get(&self, id: &str) -> Option<&str> {
        let span = dense_id(id).and_then(|n| self.spans.get(usize::try_from(n).ok()?));
        match span.copied().filter(|&s| s != NO_SPAN) {
            Some(s) => {
                let off = ((s >> 18) & (CHUNK as u64 - 1)) as usize;
                let len = (s & (MAX_SPAN_LEN as u64 - 1)) as usize;
                self.chunks.get((s >> 44) as usize)?.get(off..off + len)
            }
            None => self.other.get(id).map(SmolStr::as_str),
        }
    }
}

/// `*12` as `12`: decimal digits without a leading zero, the one spelling of that id.
fn dense_id(id: &str) -> Option<u64> {
    let d = id.strip_prefix('*')?;
    let canonical = d.bytes().all(|b| b.is_ascii_digit()) && !(d.len() > 1 && d.starts_with('0'));
    canonical.then(|| d.parse().ok()).flatten()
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
/// `/* ... */` comments outside `"..."` and `\` escapes removed. Lines that
/// need no tokens of their own are read in place from the reader's buffer.
struct Lexer<R> {
    reader: R,
    /// The line being tokenized, `\n` included; it spills across reader chunks.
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
                self.pos = 0;
                if !self.read_line()? {
                    return Ok(false);
                }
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

    /// Reads the next line into `buf`, checking it is UTF-8; `false` at the end of input.
    fn read_line(&mut self) -> Result<bool> {
        let mut bytes = std::mem::take(&mut self.buf).into_bytes();
        bytes.clear();
        loop {
            let chunk = fill(&mut self.reader)?;
            if chunk.is_empty() {
                break;
            }
            let (n, done) = match memchr::memchr(b'\n', chunk) {
                Some(at) => (at + 1, true),
                None => (chunk.len(), false),
            };
            bytes.extend_from_slice(&chunk[..n]);
            self.reader.consume(n);
            if done {
                break;
            }
        }
        if bytes.is_empty() {
            return Ok(false);
        }
        self.line += 1;
        self.buf = String::from_utf8(bytes)
            .map_err(|_| anyhow!("line {}: stream did not contain valid UTF-8", self.line))?;
        Ok(true)
    }

    /// Between tokens at the end of a line, nothing held, outside a comment.
    fn at_line_start(&self) -> bool {
        !self.held
            && !self.in_comment
            && self.buf.as_bytes()[self.pos..]
                .iter()
                .all(u8::is_ascii_whitespace)
    }

    /// From a line start, skips whole lines in the reader's buffer that cannot
    /// hold a keyword, comment or quote, where only keywords matter.
    fn skip_plain_lines(&mut self) -> Result<()> {
        if !self.at_line_start() {
            return Ok(());
        }
        loop {
            let chunk = fill(&mut self.reader)?;
            let (mut end, mut lines) = (0, 0);
            while let Some(at) = memchr::memchr(b'\n', &chunk[end..]) {
                if !is_plain(&chunk[end..end + at]) {
                    break;
                }
                (end, lines) = (end + at + 1, lines + 1);
            }
            if end == 0 {
                return Ok(());
            }
            if let Err(e) = std::str::from_utf8(&chunk[..end]) {
                let line =
                    self.line + 1 + memchr::memchr_iter(b'\n', &chunk[..e.valid_up_to()]).count();
                bail!("line {line}: stream did not contain valid UTF-8");
            }
            self.reader.consume(end);
            self.line += lines;
        }
    }

    /// From a line start, hands the tokens of the next whole line in the
    /// reader's buffer to `f` when they are plain (no keyword, comment, quote
    /// or escaped blank) and at most 5; the line is consumed only when `f`
    /// takes it, so any other line reaches the token path untouched.
    fn fast_line<T>(&mut self, f: impl FnOnce(&[&str]) -> Option<T>) -> Result<Option<T>> {
        if !self.at_line_start() {
            return Ok(None);
        }
        let chunk = fill(&mut self.reader)?;
        let Some(at) = memchr::memchr(b'\n', chunk) else {
            return Ok(None);
        };
        let Ok(line) = std::str::from_utf8(&chunk[..at]) else {
            return Ok(None);
        };
        let mut toks = [""; 5];
        let Some(v) = split_plain(line, &mut toks).and_then(|n| f(&toks[..n])) else {
            return Ok(None);
        };
        self.reader.consume(at + 1);
        self.line += 1;
        Ok(Some(v))
    }
}

/// `reader.fill_buf()`, retried when interrupted as `read_line` does.
fn fill<R: BufRead>(reader: &mut R) -> std::io::Result<&[u8]> {
    loop {
        match reader.fill_buf() {
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
            Ok(_) => break,
        }
    }
    reader.fill_buf()
}

/// A line with no keyword at a token start, comment or quote. Escapes only
/// join tokens, so a `*` after any blank counts as a token start.
fn is_plain(line: &[u8]) -> bool {
    memchr::memchr3_iter(b'*', b'/', b'"', line).all(|i| {
        let next = line.get(i + 1);
        match line[i] {
            b'*' => {
                (i > 0 && !line[i - 1].is_ascii_whitespace())
                    || !next.is_some_and(u8::is_ascii_alphabetic)
            }
            b'/' => !matches!(next, Some(b'/' | b'*')),
            _ => false,
        }
    })
}

/// The blank-separated tokens of `line` into `out`, as the token path splits
/// them; `None` for a keyword, quote, comment, `\` before a blank or more
/// tokens than `out` holds.
fn split_plain<'a>(line: &'a str, out: &mut [&'a str]) -> Option<usize> {
    let b = line.as_bytes();
    let (mut i, mut n) = (0, 0);
    loop {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i == b.len() {
            return Some(n);
        }
        let start = i;
        while i < b.len() && !b[i].is_ascii_whitespace() {
            match b[i] {
                b'"' => return None,
                b'\\' if b.get(i + 1).is_none_or(u8::is_ascii_whitespace) => return None,
                b'\\' => i += 1,
                b'/' if matches!(b.get(i + 1), Some(b'/' | b'*')) => return None,
                _ => {}
            }
            i += 1;
        }
        let t = &line[start..i];
        if is_keyword(t) || n == out.len() {
            return None;
        }
        out[n] = t;
        n += 1;
    }
}
