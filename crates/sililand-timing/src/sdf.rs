//! IEEE 1497 Standard Delay Format (SDF) `DELAY/ABSOLUTE` parser.

use std::io::BufRead;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use foldhash::{HashMap, HashSet};
use memchr::{memchr, memchr_iter, memmem};
use smol_str::SmolStr;

use super::timing::EdgeDir;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DelayTriplet {
    pub min: Option<f64>,
    pub typ: Option<f64>,
    pub max: Option<f64>,
}

impl DelayTriplet {
    pub fn representative(&self) -> Option<f64> {
        self.typ.or(self.max).or(self.min)
    }

    pub fn corner_label(&self) -> Option<&'static str> {
        if self.typ.is_some() {
            Some("typ")
        } else if self.max.is_some() {
            Some("max")
        } else if self.min.is_some() {
            Some("min")
        } else {
            None
        }
    }
}

#[derive(Debug, Clone)]
pub struct SdfIoPath {
    pub from_pin: SmolStr,
    pub from_edge: Option<EdgeDir>,
    pub to_pin: SmolStr,
    pub cond: Option<SmolStr>,
    pub rise: DelayTriplet,
    pub fall: Option<DelayTriplet>,
    /// 1-based line of the `(IOPATH`; 0 when unknown.
    pub line: u32,
}

eq_ignoring!(SdfIoPath { from_pin, from_edge, to_pin, cond, rise, fall } ignoring { line });

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<SdfIoPath>() == 176);

impl SdfIoPath {
    /// Worst-case representative delay across rising and falling arcs (never summed).
    pub fn worst_ns(&self) -> Option<f64> {
        match (
            self.rise.representative(),
            self.fall.and_then(|f| f.representative()),
        ) {
            (Some(r), Some(f)) => Some(r.max(f)),
            (Some(r), None) => Some(r),
            (None, Some(f)) => Some(f),
            (None, None) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SdfCell {
    pub celltype: SmolStr,
    pub instance: SmolStr,
    pub iopaths: Vec<SdfIoPath>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SdfInterconnect {
    /// Instance-scoped normalized driver pin (`inst/pin` or top port name).
    pub from_pin: SmolStr,
    /// Instance-scoped normalized load pin (`inst/pin` or top port name).
    pub to_pin: SmolStr,
    pub rise: DelayTriplet,
    pub fall: Option<DelayTriplet>,
}

impl SdfInterconnect {
    /// Worst-case representative interconnect delay across rising and falling arcs.
    pub fn worst_ns(&self) -> Option<f64> {
        match (
            self.rise.representative(),
            self.fall.and_then(|f| f.representative()),
        ) {
            (Some(r), Some(f)) => Some(r.max(f)),
            (Some(r), None) => Some(r),
            (None, Some(f)) => Some(f),
            (None, None) => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SdfData {
    pub source: SmolStr,
    /// The file `load_sdf` read; `None` for a parsed string.
    pub source_path: Option<Arc<Path>>,
    /// Hierarchy divider declared in SDF (IEEE 1497 default `.`).
    pub divider: char,
    /// Unit multiplier normalized to nanoseconds (default `1.0`).
    pub timescale_ns: f64,
    pub cells: Vec<SdfCell>,
    pub interconnects: Vec<SdfInterconnect>,
}

eq_ignoring!(SdfData { source, divider, timescale_ns, cells, interconnects } ignoring { source_path });

impl Default for SdfData {
    fn default() -> Self {
        Self {
            source: SmolStr::default(),
            source_path: None,
            divider: '.',
            timescale_ns: 1.0,
            cells: Vec::new(),
            interconnects: Vec::new(),
        }
    }
}

impl SdfData {
    /// All `IOPATH` entries belonging to normalized instance `inst`.
    pub fn cell_delays_for(&self, inst: &str) -> Vec<&SdfIoPath> {
        self.cells
            .iter()
            .filter(|c| c.instance == inst)
            .flat_map(|c| c.iopaths.iter())
            .collect()
    }

    /// All `INTERCONNECT` entries whose driver or load pin sits on instance `inst`.
    pub fn interconnects_for_inst(&self, inst: &str) -> Vec<&SdfInterconnect> {
        self.interconnects
            .iter()
            .filter(|ic| {
                endpoint_matches_inst(&ic.from_pin, inst) || endpoint_matches_inst(&ic.to_pin, inst)
            })
            .collect()
    }

    /// All `INTERCONNECT` entries whose driver and/or load pin matches the given
    /// `(component_or_PIN, pin)` endpoint set (e.g. from IR `PortConn` or DEF `PhysNetMeta.pins`).
    pub fn interconnects_matching_pins(
        &self,
        pins: &[(SmolStr, SmolStr)],
    ) -> Vec<&SdfInterconnect> {
        let matches = |ep: &str| {
            pins.iter().any(|(comp, pin)| {
                if comp == "PIN" {
                    ep == pin.as_str()
                } else {
                    ep.strip_prefix(comp.as_str())
                        .and_then(|rest| rest.strip_prefix('/'))
                        .is_some_and(|p| p == pin.as_str())
                }
            })
        };
        self.interconnects
            .iter()
            .filter(|ic| matches(&ic.from_pin) && matches(&ic.to_pin))
            .collect()
    }

    /// Representative `(cell_ns, wire_ns)` maxima for normalized instance `inst`.
    pub fn cell_vs_wire_ns(&self, inst: &str) -> (Option<f64>, Option<f64>) {
        cell_vs_wire(
            self.cell_delays_for(inst),
            self.interconnects_for_inst(inst),
        )
    }
}

fn cell_vs_wire(
    cells: Vec<&SdfIoPath>,
    wires: Vec<&SdfInterconnect>,
) -> (Option<f64>, Option<f64>) {
    let cell_ns = cells
        .into_iter()
        .filter_map(SdfIoPath::worst_ns)
        .reduce(f64::max);
    let wire_ns = wires
        .into_iter()
        .filter_map(SdfInterconnect::worst_ns)
        .reduce(f64::max);
    (cell_ns, wire_ns)
}

fn endpoint_matches_inst(endpoint: &str, inst: &str) -> bool {
    endpoint == inst
        || endpoint
            .strip_prefix(inst)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Lookups into one [`SdfData`] by instance and pin, kept beside it. Each
/// query takes the `SdfData` the index was built from and answers as the
/// `SdfData` method of the same name, in file order.
#[derive(Debug, Clone, Default)]
pub struct SdfIndex {
    /// Positions in `cells` by instance.
    cells: HashMap<SmolStr, Vec<usize>>,
    /// Positions in `interconnects` by each endpoint and each path above
    /// it: `u1`, `u1/u2` and `u1/u2/A` for `u1/u2/A`.
    by_inst: HashMap<SmolStr, Vec<usize>>,
    /// Positions in `interconnects` by load pin.
    by_load: HashMap<SmolStr, Vec<usize>>,
}

impl SdfIndex {
    pub fn new(sdf: &SdfData) -> Self {
        let mut index = Self::default();
        for (i, cell) in sdf.cells.iter().enumerate() {
            add(&mut index.cells, &cell.instance, i);
        }
        for (i, ic) in sdf.interconnects.iter().enumerate() {
            for end in [&ic.from_pin, &ic.to_pin] {
                for at in memchr_iter(b'/', end.as_bytes()).chain([end.len()]) {
                    add(&mut index.by_inst, &end[..at], i);
                }
            }
            add(&mut index.by_load, &ic.to_pin, i);
        }
        index
    }

    /// [`SdfData::cell_delays_for`] of `sdf`.
    pub fn cell_delays_for<'s>(&self, sdf: &'s SdfData, inst: &str) -> Vec<&'s SdfIoPath> {
        let cells = at(&self.cells, inst).iter();
        cells.flat_map(|&i| &sdf.cells[i].iopaths).collect()
    }

    /// [`SdfData::interconnects_for_inst`] of `sdf`.
    pub fn interconnects_for_inst<'s>(
        &self,
        sdf: &'s SdfData,
        inst: &str,
    ) -> Vec<&'s SdfInterconnect> {
        let arcs = at(&self.by_inst, inst).iter();
        arcs.map(|&i| &sdf.interconnects[i]).collect()
    }

    /// [`SdfData::interconnects_matching_pins`] of `sdf`.
    pub fn interconnects_matching_pins<'s>(
        &self,
        sdf: &'s SdfData,
        pins: &[(SmolStr, SmolStr)],
    ) -> Vec<&'s SdfInterconnect> {
        let ends: HashSet<String> = pins
            .iter()
            .map(|(comp, pin)| {
                if comp == "PIN" {
                    pin.to_string()
                } else {
                    format!("{comp}/{pin}")
                }
            })
            .collect();
        // An arc has one load pin, so it is found once.
        let mut found: Vec<usize> = (ends.iter())
            .flat_map(|end| at(&self.by_load, end))
            .copied()
            .filter(|&i| ends.contains(sdf.interconnects[i].from_pin.as_str()))
            .collect();
        found.sort_unstable();
        found.into_iter().map(|i| &sdf.interconnects[i]).collect()
    }

    /// The `INTERCONNECT`s of `sdf` whose load pin is `pin`, in file order.
    pub fn interconnects_to<'s>(
        &self,
        sdf: &'s SdfData,
        pin: &str,
    ) -> impl Iterator<Item = &'s SdfInterconnect> {
        at(&self.by_load, pin)
            .iter()
            .map(|&i| &sdf.interconnects[i])
    }

    /// [`SdfData::cell_vs_wire_ns`] of `sdf`.
    pub fn cell_vs_wire_ns(&self, sdf: &SdfData, inst: &str) -> (Option<f64>, Option<f64>) {
        cell_vs_wire(
            self.cell_delays_for(sdf, inst),
            self.interconnects_for_inst(sdf, inst),
        )
    }
}

/// Adds position `i` under `key` once.
fn add(map: &mut HashMap<SmolStr, Vec<usize>>, key: &str, i: usize) {
    match map.get_mut(key) {
        Some(list) if list.last() == Some(&i) => {}
        Some(list) => list.push(i),
        None => {
            map.insert(key.into(), vec![i]);
        }
    }
}

fn at<'m>(map: &'m HashMap<SmolStr, Vec<usize>>, key: &str) -> &'m [usize] {
    map.get(key).map_or(&[], Vec::as_slice)
}

/// Parses an IEEE 1497 SDF string (`DELAY/ABSOLUTE` scope).
///
/// Instance and pin paths are normalized once here: unescaped `DIVIDER`
/// characters become `/` and escapes are dropped (`u_rf\/U_REG_0` is
/// `u_rf/U_REG_0`, as `alu_syn.vg` names it), and every delay value is
/// scaled from `TIMESCALE` to ns.
pub fn parse_sdf(src: &str, name: &str) -> Result<SdfData> {
    parse(src.as_bytes(), name)
}

/// Reads and parses an IEEE 1497 SDF file from disk, a chunk at a time.
pub fn load_sdf(path: &Path) -> Result<SdfData> {
    let src = sililand_core::io::open_buf_tracked(path)
        .with_context(|| format!("cannot read SDF file {}", path.display()))?;
    let mut sdf = parse(src, &path.display().to_string())?;
    sdf.source_path = Some(Arc::from(path));
    Ok(sdf)
}

/// Parses SDF from `src` in one pass. The first top-level list is the root;
/// the rest of the input is read to its end too, which checks its
/// parentheses, its text and a `.gz` trailer.
fn parse(src: impl BufRead, name: &str) -> Result<SdfData> {
    let not_sdf = || anyhow!("{name}: expected IEEE 1497 SDF (DELAYFILE ...)");
    let mut lx = Lexer::new(src, name);
    let mut build = Build {
        sdf: SdfData {
            source: name.into(),
            ..SdfData::default()
        },
        names: HashSet::default(),
        val: String::new(),
        path: String::new(),
        err: None,
    };
    let root = match lx.next()? {
        Tok::Open => lx.form()?,
        Tok::End => None,
        _ => return Err(not_sdf()),
    };
    match root {
        Some(Kw::DelayFile) => build.delayfile(&mut lx)?,
        Some(_) => lx.close()?,
        None => {}
    }
    loop {
        match lx.next()? {
            Tok::Open => lx.close()?,
            Tok::Atom(_) | Tok::Str(_) => return Err(not_sdf()),
            Tok::Close | Tok::End => break,
        }
    }
    match (root, build.err) {
        (Some(Kw::DelayFile), None) => Ok(build.sdf),
        (Some(Kw::DelayFile), Some(e)) => Err(e),
        _ => Err(not_sdf()),
    }
}

/// One token of SDF text.
enum Tok<'t> {
    Open,
    Close,
    Atom(&'t str),
    /// A quoted string's text, escapes kept.
    Str(&'t str),
    End,
}

/// A pull lexer over SDF read a chunk at a time: only the token being read
/// stays with the chunk. A backslash takes the next character whole, and
/// `//` and `/* */` comments end words.
struct Lexer<'n, R> {
    src: R,
    name: &'n str,
    /// Text read and not passed yet, whole characters only.
    text: String,
    /// Where the token being read starts; a refill drops the text before it.
    start: usize,
    pos: usize,
    /// The first bytes of a character the last chunk cut off.
    cut: Vec<u8>,
    line: u64,
    /// Lines of the `(`s still open, innermost last.
    opens: Vec<u64>,
}

impl<'n, R: BufRead> Lexer<'n, R> {
    fn new(src: R, name: &'n str) -> Self {
        Self {
            src,
            name,
            text: String::new(),
            start: 0,
            pos: 0,
            cut: Vec::new(),
            line: 1,
            opens: Vec::new(),
        }
    }

    /// Reads chunks until the text grows; false at the end of the input.
    fn more(&mut self) -> Result<bool> {
        self.text.drain(..self.start);
        self.pos -= self.start;
        self.start = 0;
        let name = self.name;
        let fail = |e: anyhow::Error| e.context(format!("cannot read SDF file {name}"));
        let bad = || fail(anyhow!("stream did not contain valid UTF-8"));
        let len = self.text.len();
        while self.text.len() == len {
            let chunk = self.src.fill_buf().map_err(|e| fail(e.into()))?;
            let n = chunk.len();
            if n == 0 {
                return if self.cut.is_empty() {
                    Ok(false)
                } else {
                    Err(bad())
                };
            }
            let bytes = if self.cut.is_empty() {
                chunk
            } else {
                self.cut.extend_from_slice(chunk);
                &self.cut
            };
            let text = match std::str::from_utf8(bytes) {
                Ok(text) => text,
                // The first bytes of a character cut off at the end wait for the next chunk.
                Err(e) if e.error_len().is_none() => {
                    std::str::from_utf8(&bytes[..e.valid_up_to()]).expect("valid up to there")
                }
                Err(_) => return Err(bad()),
            };
            self.text.push_str(text);
            self.cut = bytes[text.len()..].to_vec();
            self.src.consume(n);
        }
        Ok(true)
    }

    /// The next token. A `)` with no list open, and the end of the input
    /// with one still open, are errors.
    fn next(&mut self) -> Result<Tok<'_>> {
        loop {
            let rest = &self.text.as_bytes()[self.pos..];
            let blank = (rest.iter())
                .position(|c| !c.is_ascii_whitespace())
                .unwrap_or(rest.len());
            self.line += memchr_iter(b'\n', &rest[..blank]).count() as u64;
            self.pos += blank;
            self.start = self.pos;
            if blank < rest.len() {
                if rest[blank] != b'/' || !self.comment()? {
                    break;
                }
            } else if !self.more()? {
                if let Some(line) = self.opens.last() {
                    bail!("{}: unclosed '(' opened at line {line}", self.name);
                }
                return Ok(Tok::End);
            }
        }
        match self.text.as_bytes()[self.pos] {
            b'(' => {
                self.pos += 1;
                self.opens.push(self.line);
                Ok(Tok::Open)
            }
            b')' => {
                if self.opens.pop().is_none() {
                    bail!("{}: unmatched ')' at line {}", self.name, self.line);
                }
                self.pos += 1;
                Ok(Tok::Close)
            }
            b'"' => {
                self.pos += 1;
                self.word(true)
            }
            _ => self.word(false),
        }
    }

    /// Passes the `//` comment up to its newline or the `/* */` comment at
    /// `pos`, which runs to the end of the input if it is not closed; false
    /// when the `/` there starts neither.
    fn comment(&mut self) -> Result<bool> {
        while self.pos + 1 == self.text.len() {
            if !self.more()? {
                return Ok(false);
            }
        }
        let block = match self.text.as_bytes()[self.pos + 1] {
            b'/' => false,
            b'*' => true,
            _ => return Ok(false),
        };
        self.pos += 2;
        loop {
            let rest = &self.text.as_bytes()[self.pos..];
            let found = if block {
                memmem::find(rest, b"*/").map(|at| (at, at + 2))
            } else {
                memchr(b'\n', rest).map(|at| (at, at))
            };
            // A last `*` may start the `*/` that the next chunk ends.
            let kept = usize::from(block && rest.ends_with(b"*"));
            let (seen, passed) = found.unwrap_or((rest.len() - kept, rest.len() - kept));
            self.line += memchr_iter(b'\n', &rest[..seen]).count() as u64;
            self.pos += passed;
            if found.is_some() {
                return Ok(true);
            }
            self.start = self.pos;
            if !self.more()? {
                self.pos = self.text.len();
                return Ok(true);
            }
        }
    }

    /// An atom from `pos`, which ends before `(`, `)`, `"`, white space or a
    /// comment, or (`quoted`) a string's text up to its closing `"`; either
    /// runs to the end of the input at the latest.
    fn word(&mut self, quoted: bool) -> Result<Tok<'_>> {
        loop {
            let text = self.text.as_str();
            let b = text.as_bytes();
            let (mut i, mut lines) = (self.pos, 0);
            let done = loop {
                let Some(&c) = b.get(i) else {
                    break false;
                };
                match c {
                    b'"' => break true,
                    _ if !quoted && (c.is_ascii_whitespace() || matches!(c, b'(' | b')')) => {
                        break true;
                    }
                    // Both wait for the byte after them.
                    b'\\' | b'/' if i + 1 == b.len() => break false,
                    b'\\' => {
                        let next = text[i + 1..].chars().next().unwrap_or_default();
                        lines += u64::from(next == '\n');
                        i += 1 + next.len_utf8();
                    }
                    b'/' if !quoted && matches!(b[i + 1], b'/' | b'*') => break true,
                    _ => {
                        lines += u64::from(c == b'\n');
                        i += 1;
                    }
                }
            };
            self.line += lines;
            self.pos = i;
            if !done && self.more()? {
                continue;
            }
            let end = if done { self.pos } else { self.text.len() };
            self.pos = end + usize::from(quoted && done);
            let word = &self.text[self.start + usize::from(quoted)..end];
            return Ok(if quoted {
                Tok::Str(word)
            } else {
                Tok::Atom(word)
            });
        }
    }

    /// Reads on through the `)` that leaves fewer than `depth` lists open.
    fn close_to(&mut self, depth: usize) -> Result<()> {
        while self.opens.len() >= depth {
            self.next()?;
        }
        Ok(())
    }

    /// Reads on through the `)` of the innermost open list.
    fn close(&mut self) -> Result<()> {
        self.close_to(self.opens.len())
    }

    /// The keyword of the list just opened, read up to it; a list that does
    /// not start with one is passed whole as `None`.
    fn form(&mut self) -> Result<Option<Kw>> {
        let depth = self.opens.len();
        match self.next()? {
            Tok::Atom(word) => return Ok(Some(Kw::of(word))),
            Tok::Close | Tok::End => return Ok(None),
            Tok::Open | Tok::Str(_) => {}
        }
        self.close_to(depth)?;
        Ok(None)
    }

    /// The next item of the open list: `Some(Some(kw))` inside a keyword
    /// form, `Some(None)` for any other item, already passed, and `None`
    /// after its `)`.
    fn item(&mut self) -> Result<Option<Option<Kw>>> {
        match self.next()? {
            Tok::Open => self.form().map(Some),
            Tok::Atom(_) | Tok::Str(_) => Ok(Some(None)),
            Tok::Close | Tok::End => Ok(None),
        }
    }

    /// `f` of the open list's first item if it is an atom or a string,
    /// read through the list's `)`.
    fn first<T>(&mut self, f: impl FnOnce(&str) -> T) -> Result<Option<T>> {
        let depth = self.opens.len();
        let value = match self.next()? {
            Tok::Atom(word) | Tok::Str(word) => Some(f(word)),
            _ => None,
        };
        self.close_to(depth)?;
        Ok(value)
    }

    /// Adds the open list's atoms and strings to `out`, nested lists passed,
    /// through its `)`.
    fn texts(&mut self, out: &mut String) -> Result<()> {
        loop {
            match self.next()? {
                Tok::Atom(word) | Tok::Str(word) => out.push_str(word),
                Tok::Open => self.close()?,
                Tok::Close | Tok::End => return Ok(()),
            }
        }
    }
}

/// The keywords the parser reads; any other is `Other`.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kw {
    DelayFile,
    Divider,
    Timescale,
    Cell,
    CellType,
    Instance,
    Delay,
    Absolute,
    Cond,
    IoPath,
    Interconnect,
    Other,
}

impl Kw {
    fn of(word: &str) -> Kw {
        use Kw::*;
        let all = [
            ("DELAYFILE", DelayFile),
            ("DIVIDER", Divider),
            ("TIMESCALE", Timescale),
            ("CELL", Cell),
            ("CELLTYPE", CellType),
            ("INSTANCE", Instance),
            ("DELAY", Delay),
            ("ABSOLUTE", Absolute),
            ("COND", Cond),
            ("IOPATH", IoPath),
            ("INTERCONNECT", Interconnect),
        ];
        (all.into_iter())
            .find(|(kw, _)| word.eq_ignore_ascii_case(kw))
            .map_or(Other, |(_, kw)| kw)
    }
}

/// The `SdfData` of a parse so far, with its scratch text.
struct Build {
    sdf: SdfData,
    /// Names too long to keep inline, one shared copy each.
    names: HashSet<SmolStr>,
    /// A delay's or the `TIMESCALE`'s text.
    val: String,
    /// A normalized path.
    path: String,
    /// The first value error, given after the whole input is lexed, as
    /// parentheses and text errors come first.
    err: Option<anyhow::Error>,
}

impl Build {
    /// The items of `(DELAYFILE ...)`, applied in order.
    fn delayfile<R: BufRead>(&mut self, lx: &mut Lexer<'_, R>) -> Result<()> {
        while let Some(item) = lx.item()? {
            match item {
                Some(Kw::Divider) => {
                    if let Some(Some(c)) = lx.first(|t| t.chars().next())? {
                        self.sdf.divider = c;
                    }
                }
                Some(Kw::Timescale) => {
                    self.val.clear();
                    lx.texts(&mut self.val)?;
                    match timescale_ns(&self.val) {
                        Some(ns) => self.sdf.timescale_ns = ns,
                        None => self.fail(anyhow!(
                            "{}: invalid TIMESCALE (expected a positive number and s/ms/us/ns/ps/fs, e.g. 100 ps)",
                            self.sdf.source
                        )),
                    }
                }
                Some(Kw::Cell) => self.cell(lx)?,
                Some(_) => lx.close()?,
                None => {}
            }
        }
        Ok(())
    }

    /// One `(CELL ...)`: only `DELAY/ABSOLUTE` arcs are read; `INCREMENT`,
    /// `PATHPULSE`, `TIMINGCHECK` and the rest are passed whole.
    fn cell<R: BufRead>(&mut self, lx: &mut Lexer<'_, R>) -> Result<()> {
        let mut cell = SdfCell {
            celltype: SmolStr::default(),
            instance: SmolStr::default(),
            iopaths: Vec::new(),
        };
        while let Some(item) = lx.item()? {
            match item {
                Some(Kw::CellType) => {
                    let name = lx.first(|t| intern(&mut self.names, t))?;
                    cell.celltype = name.unwrap_or_default();
                }
                // An empty `(INSTANCE)` is the top scope.
                Some(Kw::Instance) => {
                    let divider = self.sdf.divider;
                    let path = &mut self.path;
                    let inst = lx.first(|t| SmolStr::new(normalize(t, "", divider, path)))?;
                    cell.instance = inst.unwrap_or_default();
                }
                Some(Kw::Delay) => {
                    while let Some(item) = lx.item()? {
                        match item {
                            Some(Kw::Absolute) => {
                                while let Some(item) = lx.item()? {
                                    if let Some(kw) = item {
                                        self.arc(lx, kw, None, &mut cell)?;
                                    }
                                }
                            }
                            Some(_) => lx.close()?,
                            None => {}
                        }
                    }
                }
                Some(_) => lx.close()?,
                None => {}
            }
        }
        self.sdf.cells.push(cell);
        Ok(())
    }

    /// One `ABSOLUTE` entry after its keyword: `IOPATH`, `(COND expr (IOPATH ...))`
    /// or `INTERCONNECT`.
    fn arc<R: BufRead>(
        &mut self,
        lx: &mut Lexer<'_, R>,
        kw: Kw,
        cond: Option<SmolStr>,
        cell: &mut SdfCell,
    ) -> Result<()> {
        match kw {
            Kw::Cond => self.cond(lx, cell),
            Kw::IoPath | Kw::Interconnect => self.path_arc(lx, kw == Kw::IoPath, cond, cell),
            _ => lx.close(),
        }
    }

    /// A `COND` after its keyword: its last item is the arc, the items before
    /// it (but a leading quoted name) the condition, kept as text.
    fn cond<R: BufRead>(&mut self, lx: &mut Lexer<'_, R>, cell: &mut SdfCell) -> Result<()> {
        let mut text = String::new();
        let depth = lx.opens.len();
        // Where the second and the last item start, and whether the first is a string.
        let (mut second, mut last, mut named) = (None, None, false);
        // The line of the last item's `(`, which the arc's own lexer starts on.
        let mut last_line = 0;
        let mut first_in_list = true;
        loop {
            let top = lx.opens.len() == depth;
            let tok = lx.next()?;
            if let Tok::Close | Tok::End = tok {
                if top {
                    break;
                }
                text.push(')');
                first_in_list = false;
                continue;
            }
            if !first_in_list {
                text.push(' ');
            }
            if top {
                match last {
                    None => named = matches!(tok, Tok::Str(_)),
                    Some(_) if second.is_none() => second = Some(text.len()),
                    Some(_) => {}
                }
                last = Some(text.len());
                last_line = 0;
            }
            first_in_list = matches!(tok, Tok::Open);
            match tok {
                Tok::Open => {
                    text.push('(');
                    if top {
                        last_line = lx.opens.last().copied().unwrap_or(0);
                    }
                }
                Tok::Atom(word) => text.push_str(word),
                Tok::Str(word) => {
                    text.push('"');
                    text.push_str(word);
                    text.push('"');
                }
                Tok::Close | Tok::End => {}
            }
        }
        let Some(last) = last else {
            return Ok(());
        };
        let start = if named { second.unwrap_or(last) } else { 0 };
        let cond = intern(
            &mut self.names,
            &text[start..last.saturating_sub(1).max(start)],
        );
        if text[last..].starts_with('(') {
            let mut arc = Lexer::new(&text.as_bytes()[last..], lx.name);
            arc.line = last_line;
            arc.next()?;
            if let Some(kw) = arc.form()? {
                self.arc(&mut arc, kw, Some(cond), cell)?;
            }
        }
        Ok(())
    }

    /// An `IOPATH` (`iopath`) or `INTERCONNECT` after its keyword. The first two
    /// delay values are the output rise and fall transitions; with one value
    /// `fall` stays `None` (the value applies to both).
    fn path_arc<R: BufRead>(
        &mut self,
        lx: &mut Lexer<'_, R>,
        iopath: bool,
        cond: Option<SmolStr>,
        cell: &mut SdfCell,
    ) -> Result<()> {
        let line = (lx.opens.last().copied()).map_or(0, |l| u32::try_from(l).unwrap_or(0));
        // INTERCONNECT endpoints are relative to the cell's INSTANCE scope.
        let scope = if iopath {
            SmolStr::default()
        } else {
            cell.instance.clone()
        };
        let Some((from_edge, from_pin)) = self.end(lx, iopath, &scope)? else {
            return Ok(());
        };
        let Some((_, to_pin)) = self.end(lx, false, &scope)? else {
            return Ok(());
        };
        let mut values = [None, None];
        let mut k = 0;
        loop {
            self.val.clear();
            let depth = lx.opens.len() + 1;
            match lx.next()? {
                Tok::Atom(word) | Tok::Str(word) => self.val.push_str(word),
                Tok::Open => {
                    match lx.next()? {
                        Tok::Atom(word) if word.eq_ignore_ascii_case("RETAIN") => {
                            lx.close_to(depth)?;
                            continue;
                        }
                        Tok::Atom(word) | Tok::Str(word) => self.val.push_str(word),
                        Tok::Open => lx.close()?,
                        Tok::Close | Tok::End => {}
                    }
                    if lx.opens.len() >= depth {
                        lx.texts(&mut self.val)?;
                    }
                }
                Tok::Close | Tok::End => break,
            }
            if let Some(value) = values.get_mut(k) {
                match triplet(&self.val, &self.sdf) {
                    Ok(t) => *value = Some(t),
                    Err(e) => self.fail(e),
                }
            }
            k += 1;
        }
        let [rise, fall] = values;
        let rise = rise.unwrap_or_default();
        if iopath {
            cell.iopaths.push(SdfIoPath {
                from_pin,
                from_edge,
                to_pin,
                cond,
                rise,
                fall,
                line,
            });
        } else {
            self.sdf.interconnects.push(SdfInterconnect {
                from_pin,
                to_pin,
                rise,
                fall,
            });
        }
        Ok(())
    }

    /// The next endpoint of an arc as `(edge, pin)`, reading `(posedge A)` when
    /// it may have an `edge`; any other list is an empty pin. `None` after
    /// the arc's `)`.
    fn end<R: BufRead>(
        &mut self,
        lx: &mut Lexer<'_, R>,
        edge: bool,
        scope: &str,
    ) -> Result<Option<(Option<EdgeDir>, SmolStr)>> {
        let depth = lx.opens.len() + 1;
        match lx.next()? {
            Tok::Atom(word) | Tok::Str(word) => return Ok(Some((None, self.pin(word, scope)))),
            Tok::Close | Tok::End => return Ok(None),
            Tok::Open => {}
        }
        let mut port = None;
        if edge && let Tok::Atom(word) = lx.next()? {
            let dir = edge_dir(word);
            port = match lx.next()? {
                Tok::Atom(word) | Tok::Str(word) => Some((dir, self.pin(word, scope))),
                Tok::Open => {
                    lx.close()?;
                    Some((dir, self.pin("", scope)))
                }
                Tok::Close | Tok::End => None,
            };
            // Only `(edge port)` names an edge.
            if port.is_some() && !matches!(lx.next()?, Tok::Close) {
                port = None;
            }
        }
        lx.close_to(depth)?;
        Ok(Some(port.unwrap_or_else(|| (None, self.pin("", scope)))))
    }

    fn fail(&mut self, e: anyhow::Error) {
        self.err.get_or_insert(e);
    }

    fn pin(&mut self, text: &str, scope: &str) -> SmolStr {
        let path = normalize(text, scope, self.sdf.divider, &mut self.path);
        intern(&mut self.names, path)
    }
}

/// `s` as a `SmolStr`, sharing one copy of each name too long to keep inline.
fn intern(names: &mut HashSet<SmolStr>, s: &str) -> SmolStr {
    if s.len() <= 23 {
        return SmolStr::new(s);
    }
    if let Some(name) = names.get(s) {
        return name.clone();
    }
    let name = SmolStr::new(s);
    names.insert(name.clone());
    name
}

/// `scope/path` (`path` alone at the top scope) in `out`, with unescaped
/// `divider`s in `path` as `/` and `\x` escapes as `x`.
fn normalize<'o>(path: &str, scope: &str, divider: char, out: &'o mut String) -> &'o str {
    out.clear();
    if !scope.is_empty() {
        out.push_str(scope);
        out.push('/');
    }
    let mut chars = path.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.extend(chars.next()),
            c if c == divider => out.push('/'),
            c => out.push(c),
        }
    }
    out
}

/// `(min:typ:max)` with empty slots kept as `None`; `(v)` is `v` at every corner.
fn triplet(text: &str, sdf: &SdfData) -> Result<DelayTriplet> {
    let value = |s: &str| -> Result<Option<f64>> {
        if s.is_empty() {
            return Ok(None);
        }
        let v: f64 = s
            .parse()
            .map_err(|_| anyhow!("{}: invalid delay value ({text})", sdf.source))?;
        Ok(Some(v * sdf.timescale_ns))
    };
    let mut parts = text.split(':');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(""), None, ..) => Ok(DelayTriplet::default()),
        (Some(one), None, ..) => {
            let v = value(one)?;
            Ok(DelayTriplet {
                min: v,
                typ: v,
                max: v,
            })
        }
        (Some(min), Some(typ), Some(max), None) => Ok(DelayTriplet {
            min: value(min)?,
            typ: value(typ)?,
            max: value(max)?,
        }),
        _ => bail!("{}: invalid delay triplet ({text})", sdf.source),
    }
}

/// `100 ps` or `100ps` as ns per SDF time unit.
fn timescale_ns(text: &str) -> Option<f64> {
    let at = text.find(|c: char| c.is_ascii_alphabetic())?;
    let unit_ns = match text[at..].to_ascii_lowercase().as_str() {
        "s" => 1e9,
        "ms" => 1e6,
        "us" => 1e3,
        "ns" => 1.0,
        "ps" => 1e-3,
        "fs" => 1e-6,
        _ => return None,
    };
    let n: f64 = text[..at].parse().ok()?;
    (n > 0.0).then_some(n * unit_ns)
}

fn edge_dir(edge: &str) -> Option<EdgeDir> {
    match edge.to_ascii_lowercase().as_str() {
        "posedge" | "01" => Some(EdgeDir::Rise),
        "negedge" | "10" => Some(EdgeDir::Fall),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::io::BufReader;

    use super::*;

    /// Multibyte names and escapes, comments that end words, a skipped
    /// group with a string and a comment holding parentheses, and a COND.
    const SRC: &str = "(DELAYFILE (DIVIDER .) (TIMESCALE 100 ps) /* a * / b */\n\
        (CELL (CELLTYPE \"cell_type_é_longer_than_23_bytes\") (INSTANCE u_é.u\\.x)\n\
        (TIMINGCHECK (SETUP D (posedge CK) (1)) \"(\" // )\n)\n\
        (DELAY (ABSOLUTE (COND \"n\" (A & B)//c\n(IOPATH (posedge CKé) Y\\é (RETAIN (9)) (1:2:3) (4)))\n\
        (INTERCONNECT u1.Y/*w*/u2.A (5))))))\n";

    #[test]
    fn chunks_read_as_the_whole_text() {
        let whole = parse_sdf(SRC, "t.sdf").unwrap();
        for cap in 1..=8 {
            let chunked = parse(BufReader::with_capacity(cap, SRC.as_bytes()), "t.sdf").unwrap();
            assert_eq!(chunked, whole, "capacity {cap}");
        }
        let cell = &whole.cells[0];
        assert_eq!(cell.celltype, "cell_type_é_longer_than_23_bytes");
        assert_eq!(cell.instance, "u_é/u.x");
        let io = &cell.iopaths[0];
        assert_eq!(io.from_edge, Some(EdgeDir::Rise));
        assert_eq!((io.from_pin.as_str(), io.to_pin.as_str()), ("CKé", "Yé"));
        assert_eq!(io.cond.as_deref(), Some("(A & B)"));
        assert_eq!(
            (io.rise.typ, io.fall.and_then(|f| f.typ)),
            (Some(0.2), Some(0.4))
        );
        let ic = &whole.interconnects[0];
        assert_eq!(
            (ic.from_pin.as_str(), ic.to_pin.as_str()),
            ("u_é/u.x/u1/Y", "u_é/u.x/u2/A")
        );
    }

    #[test]
    fn bad_utf8_fails_where_a_chunk_splits_it_too() {
        for bytes in [
            &b"(DELAYFILE (DESIGN \"\xC3\x28\"))"[..],
            b"(DELAYFILE) \xE2\x82",
        ] {
            for cap in [1, 2, 64] {
                let e = parse(BufReader::with_capacity(cap, bytes), "t.sdf").unwrap_err();
                assert_eq!(
                    format!("{e:#}"),
                    "cannot read SDF file t.sdf: stream did not contain valid UTF-8"
                );
            }
        }
    }

    #[test]
    fn lines_count_through_strings_comments_and_escapes() {
        let src = "(DELAYFILE \"a\nb\" /* c\nd */ // e\n x\\\ny\n (CELL";
        for cap in [1, 3, 64] {
            let e = parse(BufReader::with_capacity(cap, src.as_bytes()), "t.sdf").unwrap_err();
            assert_eq!(e.to_string(), "t.sdf: unclosed '(' opened at line 6");
        }
    }
}
