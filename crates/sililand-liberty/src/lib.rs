//! Streaming Liberty (`.lib`) standard-cell library parser and `GateKind`
//! classifier.

use std::fmt::Display;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use std::collections::HashMap;

use anyhow::{Context, Result, anyhow};
use memchr::{memchr, memchr_iter, memchr2, memchr3};
use smol_str::SmolStr;

use sililand_core::io::{install_read_counter, open_buf_tracked, read_counter};
use sililand_core::ir::{
    CellLibrary, CellMeta, CellPinMeta, ClearPresetAction, GateKind, PortDir, SeqKind, SeqMeta,
};

/// Sequential (`ff`/`latch`) metadata by cell name, kept beside a [`CellLibrary`].
pub type SeqCells = HashMap<SmolStr, SeqMeta>;

/// Loads and merges one or more Liberty (`.lib`) files in order (later cells
/// override earlier ones with the same name).
pub fn load_liberty(paths: &[PathBuf]) -> Result<CellLibrary> {
    load(paths, false).map(|(lib, _)| lib)
}

/// [`load_liberty`] plus each sequential cell's `ff`/`latch` metadata. A later
/// combinational cell of the same name drops the earlier sequential entry.
pub fn load_liberty_with_seq(paths: &[PathBuf]) -> Result<(CellLibrary, SeqCells)> {
    load(paths, true)
}

/// Loads `paths` in order, building [`SeqCells`] only when `want_seq`.
fn load(paths: &[PathBuf], want_seq: bool) -> Result<(CellLibrary, SeqCells)> {
    load_on(paths, want_seq, sililand_core::worker_budget())
}

/// [`load`], parsing several files on `w` threads first; they still merge
/// in order, and the first file in order that fails is the error.
fn load_on(paths: &[PathBuf], want_seq: bool, w: usize) -> Result<(CellLibrary, SeqCells)> {
    let mut parsed = if paths.len() >= 2 && w > 1 {
        load_all(paths, want_seq, w)
    } else {
        Vec::new()
    }
    .into_iter();
    let (mut lib, mut seq) = (CellLibrary::default(), SeqCells::new());
    for path in paths {
        let (one, mut one_seq) = match parsed.next() {
            Some(slot) => slot.expect("every file before the first failure is parsed")?,
            None => load_file(path, want_seq)?,
        };
        if want_seq {
            for name in one.cells.keys() {
                match one_seq.remove(name) {
                    Some(meta) => seq.insert(name.clone(), meta),
                    None => seq.remove(name),
                };
            }
        }
        lib.cells.extend(one.cells);
    }
    Ok((lib, seq))
}

fn load_file(path: &Path, want_seq: bool) -> Result<(CellLibrary, SeqCells)> {
    let file = open_buf_tracked(path)
        .with_context(|| format!("cannot read Liberty file {}", path.display()))?;
    parse(file, &path.display().to_string(), want_seq)
}

/// [`load_file`] of every path on `w` threads, the caller and `w - 1`
/// scoped ones, each taking the next file, their reads counted on the
/// caller's read counter. Past a failure the files after it are skipped
/// (`None`); every file before it is parsed.
fn load_all(
    paths: &[PathBuf],
    want_seq: bool,
    w: usize,
) -> Vec<Option<Result<(CellLibrary, SeqCells)>>> {
    // Taken here: a new thread starts without the caller's counter.
    let counter = read_counter();
    let (next, first_err) = (AtomicUsize::new(0), AtomicUsize::new(usize::MAX));
    let slots: Vec<OnceLock<_>> = paths.iter().map(|_| OnceLock::new()).collect();
    let run = || {
        loop {
            // Files are taken in order, so a later one is past the failure too.
            let i = next.fetch_add(1, Ordering::Relaxed);
            if i >= paths.len() || i > first_err.load(Ordering::Relaxed) {
                break;
            }
            let one = load_file(&paths[i], want_seq);
            if one.is_err() {
                first_err.fetch_min(i, Ordering::Relaxed);
            }
            let _ = slots[i].set(one);
        }
    };
    std::thread::scope(|s| {
        for _ in 1..w.min(paths.len()) {
            let counter = counter.clone();
            s.spawn(move || {
                let _counted = counter.map(install_read_counter);
                run();
            });
        }
        run();
    });
    slots.into_iter().map(OnceLock::into_inner).collect()
}

/// Parses a Liberty library from an in-memory string.
pub fn parse_liberty_str(src: &str, name: &str) -> Result<CellLibrary> {
    parse_liberty_reader(src.as_bytes(), name)
}

/// [`parse_liberty_str`] plus sequential cell metadata.
pub fn parse_liberty_str_with_seq(src: &str, name: &str) -> Result<(CellLibrary, SeqCells)> {
    parse_liberty_reader_with_seq(src.as_bytes(), name)
}

/// Streams a Liberty library from `reader` without loading the full file into
/// memory. Errors read `name:line: message` with 1-based line numbers.
pub fn parse_liberty_reader<R: BufRead>(reader: R, name: &str) -> Result<CellLibrary> {
    parse(reader, name, false).map(|(lib, _)| lib)
}

/// [`parse_liberty_reader`] plus sequential cell metadata.
pub fn parse_liberty_reader_with_seq<R: BufRead>(
    reader: R,
    name: &str,
) -> Result<(CellLibrary, SeqCells)> {
    parse(reader, name, true)
}

fn parse<R: BufRead>(reader: R, name: &str, want_seq: bool) -> Result<(CellLibrary, SeqCells)> {
    let mut p = Parser {
        r: reader,
        name,
        line: 1,
        tok_line: 1,
        stmt_line: 1,
        opens: Vec::new(),
        buf: Vec::new(),
        stmt_name: Vec::new(),
        back: None,
        want_seq,
    };
    let (mut lib, mut seq) = (CellLibrary::default(), SeqCells::new());
    let mut found = false;
    loop {
        match p.stmt(&["library"])? {
            Stmt::Group(n, _) if n == "library" => {
                found = true;
                p.library(&mut lib, &mut seq)?;
            }
            Stmt::Eof if found => return Ok((lib, seq)),
            Stmt::Eof => return Err(anyhow!("{name}: no `library` group found")),
            _ => return Err(p.err(p.stmt_line, "expected a `library` group")),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Tok {
    Word,
    Str,
    Punct(u8),
    Eof,
}

enum Stmt {
    /// `name : value ;`
    Attr(String, String),
    /// `name (args) ;`
    Complex(String, Vec<String>),
    /// `name (args) {`, positioned at the start of the body.
    Group(String, Vec<String>),
    /// `}`
    End,
    Eof,
}

/// One byte-level `BufRead` scanner shared by statement parsing and group
/// skipping, so quotes, comments, `\` continuations, braces and line numbers
/// follow the same rules everywhere.
struct Parser<'a, R> {
    r: R,
    name: &'a str,
    line: usize,
    /// Line where the last token started.
    tok_line: usize,
    /// Line where the last statement started.
    stmt_line: usize,
    /// Lines of the currently open `{`s.
    opens: Vec<usize>,
    /// Text of the last `Word`/`Str` token.
    buf: Vec<u8>,
    /// Name of the statement being read.
    stmt_name: Vec<u8>,
    /// A token read ahead while looking for an optional `;`.
    back: Option<Tok>,
    /// Whether to build `ff`/`latch` [`SeqMeta`].
    want_seq: bool,
}

const DELIMS: &[u8] = b" \t\r\n\\\"(){}:;,";

impl<R: BufRead> Parser<'_, R> {
    fn err(&self, line: usize, msg: impl Display) -> anyhow::Error {
        anyhow!("{}:{line}: {msg}", self.name)
    }

    fn peek(&mut self) -> Result<Option<u8>> {
        match self.r.fill_buf() {
            Ok(buf) => Ok(buf.first().copied()),
            Err(e) => Err(self.err(self.line, e)),
        }
    }

    fn next(&mut self) -> Result<Option<u8>> {
        let c = self.peek()?;
        if let Some(c) = c {
            self.r.consume(1);
            self.line += usize::from(c == b'\n');
        }
        Ok(c)
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.buf).into_owned()
    }

    /// At a `/`: consumes it and skips a following `/* */` or `//` comment,
    /// returning whether there was one.
    fn comment(&mut self) -> Result<bool> {
        let start = self.line;
        self.next()?;
        match self.peek()? {
            Some(b'/') => {
                while self.peek()?.is_some_and(|c| c != b'\n') {
                    self.next()?;
                }
            }
            Some(b'*') => {
                self.next()?;
                let mut star = false;
                loop {
                    match self.next()? {
                        None => return Err(self.err(start, "unterminated `/*` comment")),
                        Some(b'/') if star => break,
                        Some(c) => star = c == b'*',
                    }
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn tok(&mut self) -> Result<Tok> {
        if let Some(t) = self.back.take() {
            return Ok(t);
        }
        self.buf.clear();
        loop {
            self.tok_line = self.line;
            let Some(c) = self.peek()? else {
                return match self.opens.last() {
                    Some(&open) => Err(self.err(open, "unclosed `{`")),
                    None => Ok(Tok::Eof),
                };
            };
            match c {
                // Outside strings a `\` only continues the line.
                b' ' | b'\t' | b'\r' | b'\n' | b'\\' => {
                    self.next()?;
                }
                b'/' => {
                    if !self.comment()? {
                        self.buf.push(b'/');
                        return self.word();
                    }
                }
                b'"' => {
                    self.next()?;
                    return self.string();
                }
                b'(' | b')' | b'{' | b'}' | b':' | b';' | b',' => {
                    self.next()?;
                    if c == b'{' {
                        self.opens.push(self.line);
                    } else if c == b'}' && self.opens.pop().is_none() {
                        return Err(self.err(self.line, "unmatched `}`"));
                    }
                    return Ok(Tok::Punct(c));
                }
                _ => return self.word(),
            }
        }
    }

    fn word(&mut self) -> Result<Tok> {
        while let Some(c) = self.peek()? {
            if c == b'/' {
                if self.comment()? {
                    break;
                }
            } else if DELIMS.contains(&c) {
                break;
            } else {
                self.next()?;
            }
            self.buf.push(c);
        }
        Ok(Tok::Word)
    }

    fn string(&mut self) -> Result<Tok> {
        loop {
            let c = match self.next()? {
                Some(b'"') => return Ok(Tok::Str),
                Some(b'\\') => match self.next()? {
                    // `\` + newline continues the string on the next line.
                    Some(b'\r') => {
                        if self.peek()? == Some(b'\n') {
                            self.next()?;
                        }
                        continue;
                    }
                    Some(b'\n') => continue,
                    c => c,
                },
                c => c,
            };
            match c {
                Some(c) => self.buf.push(c),
                None => return Err(self.err(self.tok_line, "unterminated string")),
            }
        }
    }

    fn unexpected(&self, t: Tok, want: &str) -> anyhow::Error {
        let found = match t {
            Tok::Eof => "end of file".to_string(),
            Tok::Punct(c) => format!("`{}`", c as char),
            Tok::Word | Tok::Str => format!("`{}`", self.text()),
        };
        self.err(self.tok_line, format!("expected {want}, found {found}"))
    }

    /// Reads the token after a statement, keeping it unless it is the
    /// (optional) `;`.
    fn semi(&mut self, t: Tok) {
        if t != Tok::Punct(b';') {
            self.back = Some(t);
        }
    }

    /// Reads one statement. A name outside `want` comes back empty, with no
    /// value or arguments, since callers ignore or skip those statements.
    fn stmt(&mut self, want: &[&str]) -> Result<Stmt> {
        loop {
            match self.tok()? {
                Tok::Word => break,
                Tok::Punct(b';') => {}
                Tok::Punct(b'}') => return Ok(Stmt::End),
                Tok::Eof => return Ok(Stmt::Eof),
                t => return Err(self.unexpected(t, "an attribute or group name")),
            }
        }
        std::mem::swap(&mut self.buf, &mut self.stmt_name);
        let keep = want.iter().any(|w| w.as_bytes() == self.stmt_name);
        let name = if keep {
            String::from_utf8_lossy(&self.stmt_name).into_owned()
        } else {
            String::new()
        };
        self.stmt_line = self.tok_line;
        match self.tok()? {
            Tok::Punct(b':') => match self.tok()? {
                Tok::Word | Tok::Str => {
                    let value = if keep { self.text() } else { String::new() };
                    let t = self.tok()?;
                    self.semi(t);
                    Ok(Stmt::Attr(name, value))
                }
                t => Err(self.unexpected(t, "a value")),
            },
            Tok::Punct(b'(') => {
                let mut args = Vec::new();
                loop {
                    match self.tok()? {
                        Tok::Word | Tok::Str if keep => args.push(self.text()),
                        Tok::Word | Tok::Str | Tok::Punct(b',') => {}
                        Tok::Punct(b')') => break,
                        t => return Err(self.unexpected(t, "`)`")),
                    }
                }
                match self.tok()? {
                    Tok::Punct(b'{') => Ok(Stmt::Group(name, args)),
                    t => {
                        self.semi(t);
                        Ok(Stmt::Complex(name, args))
                    }
                }
            }
            t => {
                let name = String::from_utf8_lossy(&self.stmt_name);
                Err(self.unexpected(t, &format!("`:` or `(` after `{name}`")))
            }
        }
    }

    /// Consumes buffered bytes up to the first one `find` locates, counting
    /// lines, and returns it unread; `None` at the end of the input.
    fn scan_to(&mut self, find: impl Fn(&[u8]) -> Option<usize>) -> Result<Option<u8>> {
        loop {
            let (end, c) = match self.r.fill_buf() {
                Ok([]) => return Ok(None),
                Ok(buf) => {
                    let end = find(buf).unwrap_or(buf.len());
                    self.line += memchr_iter(b'\n', &buf[..end]).count();
                    (end, buf.get(end).copied())
                }
                Err(e) => return Err(self.err(self.line, e)),
            };
            self.r.consume(end);
            if c.is_some() {
                return Ok(c);
            }
        }
    }

    /// Skips the body of a group whose `{` was just read (so no token is held
    /// back), jumping between the bytes that matter to the tokens: braces,
    /// quotes and comment slashes. Outside strings a `\` is blank; inside
    /// them it escapes the next byte.
    fn skip(&mut self) -> Result<()> {
        let depth = self.opens.len();
        let structural = |buf: &[u8]| {
            let end = memchr3(b'{', b'}', b'"', buf);
            memchr(b'/', &buf[..end.unwrap_or(buf.len())]).or(end)
        };
        while self.opens.len() >= depth {
            match self.scan_to(structural)? {
                None => {
                    let open = self.opens[self.opens.len() - 1];
                    return Err(self.err(open, "unclosed `{`"));
                }
                Some(b'/') => _ = self.comment()?,
                Some(b'"') => {
                    let start = self.line;
                    self.next()?;
                    loop {
                        let c = self.scan_to(|buf| memchr2(b'"', b'\\', buf))?;
                        self.next()?;
                        if c == Some(b'"') {
                            break;
                        }
                        if c.is_none() || self.next()?.is_none() {
                            return Err(self.err(start, "unterminated string"));
                        }
                    }
                }
                Some(c) => {
                    self.next()?;
                    if c == b'{' {
                        self.opens.push(self.line);
                    } else {
                        self.opens.pop();
                    }
                }
            }
        }
        Ok(())
    }

    fn num(&self, s: &str) -> Result<f64> {
        s.trim()
            .parse()
            .map_err(|_| self.err(self.stmt_line, format!("expected a number, found `{s}`")))
    }

    fn library(&mut self, lib: &mut CellLibrary, seq: &mut SeqCells) -> Result<()> {
        let mut unit_pf = 1.0;
        let mut cells = Vec::new();
        loop {
            match self.stmt(&["capacitive_load_unit", "cell"])? {
                Stmt::Complex(n, args) if n == "capacitive_load_unit" => {
                    let scale = match args.get(1).map(|u| u.to_ascii_lowercase()).as_deref() {
                        Some("ff") => 1e-3,
                        Some("pf") => 1.0,
                        Some("nf") => 1e3,
                        _ => {
                            let msg = "expected `capacitive_load_unit (<value>, ff|pf|nf)`";
                            return Err(self.err(self.stmt_line, msg));
                        }
                    };
                    unit_pf = self.num(&args[0])? * scale;
                }
                Stmt::Group(n, args) if n == "cell" => {
                    let name = args.into_iter().next().unwrap_or_default();
                    cells.push(self.cell(name)?);
                }
                Stmt::Group(..) => self.skip()?,
                Stmt::End | Stmt::Eof => break,
                Stmt::Attr(..) | Stmt::Complex(..) => {}
            }
        }
        // The unit applies library-wide wherever it is declared.
        for (mut cell, meta) in cells {
            if self.want_seq {
                match meta {
                    Some(meta) => seq.insert(cell.name.clone(), meta),
                    None => seq.remove(&cell.name),
                };
            }
            for cap in cell
                .pins
                .iter_mut()
                .filter_map(|p| p.capacitance_pf.as_mut())
            {
                *cap *= unit_pf;
            }
            cell.gate_kind = classify_gate_kind(&cell);
            lib.cells.insert(cell.name.clone(), cell);
        }
        Ok(())
    }

    fn cell(&mut self, name: String) -> Result<(CellMeta, Option<SeqMeta>)> {
        let (mut pins, mut pg, mut clocks, mut resets) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let (mut area, mut seq, mut meta) = (None, None, None);
        let want = [
            "area",
            "pin",
            "bus",
            "pg_pin",
            "ff",
            "ff_bank",
            "latch",
            "latch_bank",
        ];
        loop {
            match self.stmt(&want)? {
                Stmt::Attr(n, v) if n == "area" => area = Some(self.num(&v)?),
                Stmt::Group(n, names) if matches!(n.as_str(), "pin" | "bus" | "pg_pin") => {
                    let mut pin = CellPinMeta {
                        name: SmolStr::default(),
                        dir: PortDir::InOut,
                        is_pg: n == "pg_pin",
                        is_clock: false,
                        is_reset: false,
                        is_scan: false,
                        function: None,
                        capacitance_pf: None,
                    };
                    let mut members = Vec::new();
                    let internal = self.pin(&mut pin, &mut members)?;
                    let list = if pin.is_pg { &mut pg } else { &mut pins };
                    if !members.is_empty() {
                        list.append(&mut members);
                    } else if !internal {
                        list.extend(named(&pin, names));
                    }
                }
                Stmt::Group(n, args)
                    if matches!(n.as_str(), "ff" | "ff_bank" | "latch" | "latch_bank") =>
                {
                    let kind = if n.starts_with("ff") {
                        SeqKind::FlipFlop
                    } else {
                        SeqKind::Latch
                    };
                    seq = Some(kind);
                    let m = self.seq(&mut clocks, &mut resets, kind, args)?;
                    // Banks drive bus outputs the simulator does not model.
                    meta = m.filter(|_| !n.ends_with("_bank"));
                }
                Stmt::Group(..) => self.skip()?,
                Stmt::End | Stmt::Eof => break,
                Stmt::Attr(..) | Stmt::Complex(..) => {}
            }
        }
        for pin in &mut pins {
            pin.is_clock |= clocks.iter().any(|c| pin.name == c.as_str());
            pin.is_reset |= resets.iter().any(|c| pin.name == c.as_str());
        }
        pins.append(&mut pg);
        let cell = CellMeta {
            name: name.into(),
            area,
            gate_kind: GateKind::Other,
            seq,
            pins,
        };
        Ok((cell, meta))
    }

    /// Reads a `pin`/`bus`/`pg_pin` body into `pin` and returns whether it is
    /// `direction : internal`. Member `pin`s of a `bus` inherit its attributes
    /// and go to `members`.
    fn pin(&mut self, pin: &mut CellPinMeta, members: &mut Vec<CellPinMeta>) -> Result<bool> {
        let mut internal = false;
        loop {
            let want = [
                "direction",
                "clock",
                "function",
                "capacitance",
                "pin",
                "signal_type",
            ];
            match self.stmt(&want)? {
                Stmt::Attr(n, v) => match n.as_str() {
                    "direction" => match v.as_str() {
                        "input" => pin.dir = PortDir::Input,
                        "output" => pin.dir = PortDir::Output,
                        "inout" => pin.dir = PortDir::InOut,
                        "internal" => internal = true,
                        _ => {
                            return Err(
                                self.err(self.stmt_line, format!("unknown direction `{v}`"))
                            );
                        }
                    },
                    "clock" => pin.is_clock |= v == "true",
                    "signal_type" if v.starts_with("test_scan_") => {
                        pin.is_scan = true;
                        pin.is_clock |= v == "test_scan_clock";
                    }
                    "function" => pin.function = Some(v.into()),
                    "capacitance" => pin.capacitance_pf = Some(self.num(&v)?),
                    _ => {}
                },
                Stmt::Group(n, names) if n == "pin" => {
                    let mut member = pin.clone();
                    if !self.pin(&mut member, &mut Vec::new())? {
                        members.extend(named(&member, names));
                    }
                }
                Stmt::Group(..) => self.skip()?,
                Stmt::End | Stmt::Eof => {
                    // A `bus` role read after its member `pin`s holds for them too.
                    for member in members {
                        member.is_clock |= pin.is_clock;
                        member.is_scan |= pin.is_scan;
                    }
                    return Ok(internal);
                }
                Stmt::Complex(..) => {}
            }
        }
    }

    /// Reads an `ff`/`latch` body (`args` are its `(IQ, IQN)` state variables)
    /// into [`SeqMeta`] when `want_seq`, always collecting the names its
    /// `clocked_on` and `enable` expressions use as clock pins and its
    /// `clear` and `preset` ones as reset pins.
    fn seq(
        &mut self,
        clocks: &mut Vec<String>,
        resets: &mut Vec<String>,
        kind: SeqKind,
        args: Vec<String>,
    ) -> Result<Option<SeqMeta>> {
        let mut args = args.into_iter().map(SmolStr::from);
        let mut m = self.want_seq.then(|| SeqMeta {
            kind,
            state_var: args.next().unwrap_or_default(),
            state_inv_var: args.next(),
            clocked_on: None,
            next_state: None,
            enable: None,
            data_in: None,
            clear: None,
            preset: None,
            clear_preset: ClearPresetAction::default(),
        });
        let attrs = [
            "clocked_on",
            "enable",
            "clear",
            "preset",
            "next_state",
            "data_in",
            "clear_preset_var1",
            "clear_preset_var2",
        ];
        let want = if self.want_seq {
            &attrs[..]
        } else {
            &attrs[..4]
        };
        loop {
            match self.stmt(want)? {
                Stmt::Attr(n, v) => {
                    let pins = match n.as_str() {
                        "clocked_on" | "enable" => Some(&mut *clocks),
                        "clear" | "preset" => Some(&mut *resets),
                        _ => None,
                    };
                    if let Some(pins) = pins {
                        let names = v.split(|c: char| !(c.is_ascii() && is_ident(c as u8)));
                        pins.extend(names.filter(|s| !s.is_empty()).map(String::from));
                    }
                    let Some(m) = m.as_mut() else { continue };
                    let slot = match n.as_str() {
                        "clocked_on" => &mut m.clocked_on,
                        "next_state" => &mut m.next_state,
                        "enable" => &mut m.enable,
                        "data_in" => &mut m.data_in,
                        "clear" => &mut m.clear,
                        "preset" => &mut m.preset,
                        "clear_preset_var1" => &mut m.clear_preset.var1,
                        "clear_preset_var2" => &mut m.clear_preset.var2,
                        _ => continue,
                    };
                    *slot = Some(v.into());
                }
                Stmt::Group(..) => self.skip()?,
                Stmt::End | Stmt::Eof => return Ok(m),
                Stmt::Complex(..) => {}
            }
        }
    }
}

/// Copies of `pin` under each of `names` (`pin (A, B)`).
fn named(pin: &CellPinMeta, names: Vec<String>) -> impl Iterator<Item = CellPinMeta> {
    names.into_iter().map(move |name| CellPinMeta {
        name: name.into(),
        ..pin.clone()
    })
}

/// Truth-table column of input variable `i` over all 64 rows of 6 variables.
/// A function of fewer variables repeats its table across the 64 bits, so
/// tables compare directly without masking.
const VARS: [u64; 6] = [
    0xAAAA_AAAA_AAAA_AAAA,
    0xCCCC_CCCC_CCCC_CCCC,
    0xF0F0_F0F0_F0F0_F0F0,
    0xFF00_FF00_FF00_FF00,
    0xFFFF_0000_FFFF_0000,
    0xFFFF_FFFF_0000_0000,
];

/// Classifies a parsed Liberty cell into a schematic [`GateKind`] from its
/// `ff`/`latch` group or the truth tables of its output `function`s over its
/// signal (non-PG) input pins. Anything unrecognised is [`GateKind::Other`].
pub fn classify_gate_kind(cell: &CellMeta) -> GateKind {
    use GateKind::*;
    if cell.seq.is_some() {
        return Dff;
    }
    let signal = || cell.pins.iter().filter(|p| !p.is_pg);
    let inputs: Vec<&str> = signal()
        .filter(|p| p.dir == PortDir::Input)
        .map(|p| p.name.as_str())
        .collect();
    let n = inputs.len();
    if n > VARS.len() {
        return Other;
    }
    let outs: Option<Vec<u64>> = signal()
        .filter(|p| p.dir == PortDir::Output)
        .filter_map(|p| p.function.as_deref())
        .map(|f| truth_table(f, &inputs))
        .collect();
    let Some(outs) = outs else {
        return Other;
    };
    let vars = &VARS[..n];
    let all = vars.iter().fold(u64::MAX, |m, v| m & v);
    let any = vars.iter().fold(0, |m, v| m | v);
    let par = vars.iter().fold(0, |m, v| m ^ v);
    match (outs.as_slice(), n) {
        (&[a, b], 2 | 3) => {
            let [x, y, z] = [VARS[0], VARS[1], VARS[2]];
            let carry = if n == 2 {
                all
            } else {
                (x & y) | (x & z) | (y & z)
            };
            if (a, b) == (par, carry) || (b, a) == (par, carry) {
                Add
            } else {
                Other
            }
        }
        (&[f], 1) if f == !VARS[0] => Not,
        (&[f], 2..) => [
            (all, And),
            (!all, Nand),
            (any, Or),
            (!any, Nor),
            (par, Xor),
            (!par, Xnor),
        ]
        .into_iter()
        .find(|&(t, _)| t == f)
        .map_or_else(|| if is_mux(f, n) { Mux } else { Other }, |(_, k)| k),
        _ => Other,
    }
}

/// MUX2 (3 variables) or MUX4 (6 variables), optionally inverted: some choice
/// of 1 or 2 select variables makes every select cofactor equal a distinct
/// data input.
fn is_mux(f: u64, n: usize) -> bool {
    let k = match n {
        3 => 1,
        6 => 2,
        _ => return false,
    };
    (0u32..1 << n).filter(|s| s.count_ones() == k).any(|sel| {
        [0, u64::MAX].into_iter().any(|inv| {
            let mut used = sel;
            (0..1u32 << k).all(|r| {
                // Rows where the select variables spell `r`.
                let mut region = u64::MAX;
                for (j, s) in (0..n).filter(|&s| (sel >> s) & 1 == 1).enumerate() {
                    region &= if (r >> j) & 1 == 1 { VARS[s] } else { !VARS[s] };
                }
                let unused = |d: &usize| (used >> d) & 1 == 0;
                match (0..n).find(|d| unused(d) && (f ^ inv ^ VARS[*d]) & region == 0) {
                    Some(d) => {
                        used |= 1 << d;
                        true
                    }
                    None => false,
                }
            })
        })
    })
}

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b"_[]".contains(&c)
}

/// Evaluates a Liberty boolean `function` on the [`VARS`] columns of `vars`;
/// `None` for unknown names or unsupported syntax.
fn truth_table(src: &str, vars: &[&str]) -> Option<u64> {
    fn eval(e: &LibExpr, vars: &[&str]) -> Option<u64> {
        Some(match e {
            LibExpr::Const(b) => 0u64.wrapping_sub(u64::from(*b)),
            LibExpr::Var(w) => VARS[vars.iter().position(|v| *v == w.as_str())?],
            LibExpr::Not(a) => !eval(a, vars)?,
            LibExpr::And(a, b) => eval(a, vars)? & eval(b, vars)?,
            LibExpr::Or(a, b) => eval(a, vars)? | eval(b, vars)?,
            LibExpr::Xor(a, b) => eval(a, vars)? ^ eval(b, vars)?,
        })
    }
    eval(&parse_lib_expr(src)?, vars)
}

/// A parsed Liberty boolean expression, shared by the `GateKind` classifier
/// and the 4-state simulator so both read the same precedence.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LibExpr {
    Const(bool),
    Var(SmolStr),
    Not(Box<LibExpr>),
    And(Box<LibExpr>, Box<LibExpr>),
    Or(Box<LibExpr>, Box<LibExpr>),
    Xor(Box<LibExpr>, Box<LibExpr>),
}

/// Parses a Liberty boolean `function`; `None` on unsupported syntax.
#[doc(hidden)]
pub fn parse_lib_expr(src: &str) -> Option<LibExpr> {
    let mut e = Expr {
        s: src.as_bytes(),
        i: 0,
    };
    let v = e.or()?;
    e.peek().is_none().then_some(v)
}

/// Recursive-descent parser, loosest first: `+`/`|`, `*`/`&`/adjacency,
/// `^`, prefix `!`, postfix `'`.
struct Expr<'a> {
    s: &'a [u8],
    i: usize,
}

fn bin(op: fn(Box<LibExpr>, Box<LibExpr>) -> LibExpr, a: LibExpr, b: LibExpr) -> LibExpr {
    op(Box::new(a), Box::new(b))
}

impl Expr<'_> {
    fn peek(&mut self) -> Option<u8> {
        while self.s.get(self.i).is_some_and(u8::is_ascii_whitespace) {
            self.i += 1;
        }
        self.s.get(self.i).copied()
    }

    fn eat(&mut self, ops: &[u8]) -> bool {
        let hit = self.peek().is_some_and(|c| ops.contains(&c));
        self.i += usize::from(hit);
        hit
    }

    fn or(&mut self) -> Option<LibExpr> {
        let mut v = self.and()?;
        while self.eat(b"+|") {
            v = bin(LibExpr::Or, v, self.and()?);
        }
        Some(v)
    }

    fn and(&mut self) -> Option<LibExpr> {
        let mut v = self.xor()?;
        while self.eat(b"*&")
            || self
                .peek()
                .is_some_and(|c| c == b'(' || c == b'!' || is_ident(c))
        {
            v = bin(LibExpr::And, v, self.xor()?);
        }
        Some(v)
    }

    fn xor(&mut self) -> Option<LibExpr> {
        let mut v = self.unary()?;
        while self.eat(b"^") {
            v = bin(LibExpr::Xor, v, self.unary()?);
        }
        Some(v)
    }

    fn unary(&mut self) -> Option<LibExpr> {
        if self.eat(b"!") {
            return self.unary().map(|v| LibExpr::Not(Box::new(v)));
        }
        let mut v = self.primary()?;
        while self.eat(b"'") {
            v = LibExpr::Not(Box::new(v));
        }
        Some(v)
    }

    fn primary(&mut self) -> Option<LibExpr> {
        if self.eat(b"(") {
            let v = self.or()?;
            return self.eat(b")").then_some(v);
        }
        let start = self.i;
        while self.s.get(self.i).copied().is_some_and(is_ident) {
            self.i += 1;
        }
        match &self.s[start..self.i] {
            b"" => None,
            b"0" => Some(LibExpr::Const(false)),
            b"1" => Some(LibExpr::Const(true)),
            w => Some(LibExpr::Var(String::from_utf8_lossy(w).into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufReader, Read};

    use super::*;

    /// The result, line, open braces and unread input after skipping the
    /// group `src` opens, read `cap` bytes at a time.
    fn skipped(src: &[u8], cap: usize, scan: bool) -> String {
        let mut p = Parser {
            r: BufReader::with_capacity(cap, src),
            name: "t",
            line: 1,
            tok_line: 1,
            stmt_line: 1,
            opens: Vec::new(),
            buf: Vec::new(),
            stmt_name: Vec::new(),
            back: None,
            want_seq: false,
        };
        let out = p.tok().and_then(|_| {
            if scan {
                return p.skip();
            }
            // The token-by-token skip `skip` replaced.
            while !p.opens.is_empty() {
                p.tok()?;
            }
            Ok(())
        });
        let mut rest = Vec::new();
        p.r.read_to_end(&mut rest).unwrap();
        match out {
            Ok(()) => format!("line {} opens {:?} rest {rest:?}", p.line, p.opens),
            Err(e) => e.to_string(),
        }
    }

    #[test]
    fn files_load_on_several_threads_as_on_one() {
        use std::sync::Arc;
        use std::sync::atomic::AtomicU64;

        let dir = std::env::temp_dir().join(format!("sililand-par-lib-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let put = |name: &str, text: &str| {
            let path = dir.join(name);
            std::fs::write(&path, text).unwrap();
            path
        };
        let dff = "cell (DFF) { ff (IQ, IQN) { next_state : \"D\"; clocked_on : \"CK\"; }\n\
                   pin (CK) { direction : input; } pin (D) { direction : input; }\n\
                   pin (Q) { direction : output; function : \"IQ\"; } }\n";
        let inv = |name: &str| {
            format!(
                "cell ({name}) {{ pin (A) {{ direction : input; }}\n\
                 pin (Y) {{ direction : output; function : \"!A\"; }} }}\n"
            )
        };
        let lat = "cell (LAT) { latch (IQ, IQN) { enable : \"G\"; data_in : \"D\"; }\n\
                   pin (G) { direction : input; } pin (D) { direction : input; } }\n";
        let a = put("a.lib", &format!("library (a) {{\n{dff}{}}}\n", inv("INV")));
        // A combinational DFF after a's drops a's sequential one.
        let b = put("b.lib", &format!("library (b) {{\n{}{lat}}}\n", inv("DFF")));
        let c = put("c.lib", &format!("library (c) {{\n{}}}\n", inv("BUF")));
        let bad = put(
            "bad.lib",
            "library (bad) {\n  cell (X) {\n    pin (A) { : }\n",
        );
        let missing = dir.join("missing.lib");

        // The library, sequential cells or error, and the bytes read.
        let load = |paths: &[PathBuf], w| {
            let counter = Arc::new(AtomicU64::new(0));
            let _counted = install_read_counter(counter.clone());
            let got = load_on(paths, true, w).map_err(|e| format!("{e:#}"));
            (got, counter.load(Ordering::Relaxed))
        };
        let sets = [
            vec![a.clone(), c.clone(), b.clone(), c.clone()],
            vec![a.clone(), bad.clone(), b.clone(), missing.clone()],
            vec![a.clone(), missing.clone(), bad.clone(), c.clone()],
        ];
        let [ok, bad_first, missing_first] = sets.map(|paths| {
            let serial = load(&paths, 1);
            for w in 2..=4 {
                let (got, read) = load(&paths, w);
                assert_eq!(got, serial.0, "{w} threads");
                // Past a failure, files the serial load never opens may be read.
                if serial.0.is_ok() {
                    assert_eq!(read, serial.1, "{w} threads");
                }
            }
            serial
        });
        let size = |p: &PathBuf| std::fs::metadata(p).unwrap().len();
        let all = [&a, &c, &b, &c].map(size).iter().sum::<u64>();
        std::fs::remove_dir_all(&dir).unwrap();

        let ((lib, seq), read) = (ok.0.unwrap(), ok.1);
        assert_eq!(read, all);
        let mut names: Vec<_> = lib.cells.keys().map(SmolStr::as_str).collect();
        names.sort_unstable();
        assert_eq!(names, ["BUF", "DFF", "INV", "LAT"]);
        assert_eq!(lib.get("DFF").unwrap().gate_kind, GateKind::Not);
        let mut seq: Vec<_> = seq.keys().map(SmolStr::as_str).collect();
        seq.sort_unstable();
        assert_eq!(seq, ["LAT"]);
        let err = bad_first.0.unwrap_err();
        assert!(err.starts_with(&format!("{}:", bad.display())), "{err}");
        let err = missing_first.0.unwrap_err();
        assert!(
            err.starts_with("cannot read Liberty file") && err.contains("missing.lib"),
            "{err}"
        );
    }

    #[test]
    fn scanning_skip_matches_the_token_skip_at_every_buffer_size() {
        let alphabet = b"{}\"\\/*\n\ra ";
        let mut x = 7u32;
        for _ in 0..20_000 {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let len = (x >> 26) as usize;
            let mut src = vec![b'{'];
            for _ in 0..len {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                src.push(alphabet[(x >> 24) as usize % alphabet.len()]);
            }
            let want = skipped(&src, 64, false);
            for cap in [1, 2, 3, 5, 64] {
                assert_eq!(skipped(&src, cap, true), want, "{:?} cap {cap}", src);
            }
        }
    }
}
