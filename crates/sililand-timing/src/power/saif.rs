//! Backward SAIF (IEEE 1801 Annex I) toggle records: `TC`, `IG` and duty
//! per hierarchical net or port.

use std::borrow::Cow;
use std::io::{self, BufRead, ErrorKind};
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use memchr::{memchr, memchr2};
use smol_str::{SmolStr, format_smolstr};

use super::{ActivityMap, ActivitySource};
use sililand_core::io::open_buf_tracked;
use sililand_core::name::hier_name;

/// A token; a `Word` or `Str` leaves its text in `Parser::text`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tok {
    Open,
    Close,
    /// A bare word, backslash escapes kept.
    Word,
    /// A quoted string's contents.
    Str,
    End,
}

/// The keywords a group can start with, as far as this reader cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kw {
    SaifVersion,
    Divider,
    Timescale,
    Duration,
    Instance,
    /// `NET` or `PORT`.
    Net,
    /// `T0`, `T1`, `TX` as their slot.
    T(usize),
    Tc,
    Ig,
    Other,
}

/// Reads the SAIF file at `path`.
pub fn load_saif(path: &Path) -> Result<ActivityMap> {
    let name = path.display().to_string();
    let file = open_buf_tracked(path).with_context(|| format!("{name}: cannot read SAIF"))?;
    let mut map = read_saif(file, &name)?;
    map.source_path = Some(Arc::from(path));
    Ok(map)
}

/// Parses SAIF text; `name` labels errors. Comments, strings and escapes are
/// read first, so a `)` in a string or a `(` in a comment never unbalances
/// the groups skipped as unknown.
pub fn parse_saif(src: &str, name: &str) -> Result<ActivityMap> {
    read_saif(src.as_bytes(), name)
}

fn read_saif(r: impl BufRead, name: &str) -> Result<ActivityMap> {
    let mut p = Parser::new(r, name);
    let (open, line) = p.lex()?;
    if open != Tok::Open || p.lex()?.0 != Tok::Word || p.text() != "SAIFILE" {
        bail!("{name}: not a SAIF file: it does not start with (SAIFILE");
    }
    p.open.push(line);
    let mut map = ActivityMap {
        source: Some(ActivitySource::Saif),
        ..ActivityMap::default()
    };
    let (mut version, mut timescale, mut duration) = (false, None, None);
    while !p.open.is_empty() {
        if p.next()? != Tok::Open {
            continue;
        }
        match p.keyword()? {
            // The SAIF format version; `VERSION` / `PROGRAM_VERSION` are the writer's.
            Kw::SaifVersion => {
                version = true;
                p.skip()?;
            }
            Kw::Divider => {
                if let Some(d) = p.first_atom(|d| d.chars().next())? {
                    p.divider = d;
                }
            }
            Kw::Timescale => {
                let mut t = String::new();
                p.atoms(|a| t.push_str(a))?;
                timescale = Some(t);
            }
            Kw::Duration => duration = p.first_atom(|d| d.parse::<f64>().ok())?,
            Kw::Instance => p.instance(&mut map)?,
            _ => p.skip()?,
        }
    }
    // What follows the closed SAIFILE is not read as SAIF, but it still has
    // to lex: comments and strings closed, UTF-8 and a gzip trailer intact.
    while p.lex()?.0 != Tok::End {}
    if !version {
        bail!("{name}: no (SAIFVERSION ...) in the SAIF header");
    }
    map.duration_label = duration.map(|d| match timescale.as_deref().map(split_number) {
        Some((Some(k), unit)) => format_smolstr!("{} {unit}", d * k),
        _ => format_smolstr!("{d}"),
    });
    map.max_toggles = map.net_toggles.values().copied().max().unwrap_or(0);
    Ok(map)
}

/// `1ns` as `(Some(1.0), "ns")`.
fn split_number(s: &str) -> (Option<f64>, &str) {
    let at = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(s.len());
    (s[..at].parse().ok(), s[at..].trim())
}

/// Where the lexer is inside a token or between tokens.
#[derive(Clone, Copy)]
enum Lex {
    Blank,
    /// A `/` at a token start: a comment or the start of a word.
    Slash,
    LineComment,
    /// Inside `/* */`; true right after a `*`.
    Block(bool),
    /// Inside `"..."`; true right after a backslash.
    Str(bool),
    Word(bool),
}

struct Parser<'n, R> {
    r: R,
    name: &'n str,
    utf8: Utf8Check,
    line: u64,
    /// The text of the last word or string read.
    text: Vec<u8>,
    peeked: Option<(Tok, u64)>,
    /// Lines of the groups open now.
    open: Vec<u64>,
    divider: char,
    /// The hierarchical path of the innermost instance read.
    scope: String,
}

impl<'n, R: BufRead> Parser<'n, R> {
    fn new(r: R, name: &'n str) -> Self {
        Self {
            r,
            name,
            utf8: Utf8Check::default(),
            line: 1,
            text: Vec::new(),
            peeked: None,
            open: Vec::new(),
            divider: '.',
            scope: String::new(),
        }
    }

    /// The next token and the line it starts on, pulled from the reader a
    /// chunk at a time. `//` and `/*` start comments only at a token start.
    fn lex(&mut self) -> Result<(Tok, u64)> {
        let (mut st, mut start, mut tok) = (Lex::Blank, self.line, None);
        let (line, text) = (&mut self.line, &mut self.text);
        text.clear();
        let scan = |b: &[u8]| {
            let mut i = 0;
            while let Some(&c) = b.get(i) {
                match st {
                    Lex::Blank => {
                        start = *line;
                        match c {
                            b'\n' => *line += 1,
                            _ if c.is_ascii_whitespace() => {}
                            b'(' | b')' => {
                                tok = Some(if c == b'(' { Tok::Open } else { Tok::Close });
                                return Some(i + 1);
                            }
                            b'"' => st = Lex::Str(false),
                            b'/' => st = Lex::Slash,
                            _ => {
                                st = Lex::Word(false);
                                continue;
                            }
                        }
                    }
                    Lex::Slash => match c {
                        b'/' => st = Lex::LineComment,
                        b'*' => st = Lex::Block(false),
                        _ => {
                            text.push(b'/');
                            st = Lex::Word(false);
                            continue;
                        }
                    },
                    Lex::LineComment => match memchr(b'\n', &b[i..]) {
                        Some(n) => {
                            i += n;
                            st = Lex::Blank;
                            continue;
                        }
                        None => return None,
                    },
                    Lex::Block(true) if c == b'/' => st = Lex::Blank,
                    Lex::Block(_) => {
                        *line += u64::from(c == b'\n');
                        st = Lex::Block(c == b'*');
                        if c != b'*' {
                            // Only a `*` or a newline matters up to the next one.
                            match memchr2(b'*', b'\n', &b[i + 1..]) {
                                Some(n) => i += n,
                                None => return None,
                            }
                        }
                    }
                    Lex::Str(escaped) => {
                        *line += u64::from(c == b'\n');
                        if !escaped && c == b'"' {
                            tok = Some(Tok::Str);
                            return Some(i + 1);
                        }
                        text.push(c);
                        st = Lex::Str(!escaped && c == b'\\');
                    }
                    Lex::Word(escaped) => {
                        // An escaped character stays part of the word.
                        if !escaped && (c.is_ascii_whitespace() || matches!(c, b'(' | b')' | b'"'))
                        {
                            tok = Some(Tok::Word);
                            return Some(i);
                        }
                        text.push(c);
                        st = Lex::Word(!escaped && c == b'\\');
                    }
                }
                i += 1;
            }
            None
        };
        pull(&mut self.r, &mut self.utf8, scan)
            .with_context(|| format!("{}: cannot read SAIF", self.name))?;
        if let Some(t) = tok {
            return Ok((t, start));
        }
        // The end of the input.
        let name = self.name;
        match st {
            Lex::Block(_) => bail!("{name}:{start}: unclosed /* comment"),
            Lex::Str(_) => bail!("{name}:{start}: unclosed string"),
            Lex::Slash => {
                self.text.push(b'/');
                Ok((Tok::Word, start))
            }
            Lex::Word(_) => Ok((Tok::Word, start)),
            Lex::Blank | Lex::LineComment => Ok((Tok::End, self.line)),
        }
    }

    /// The text of the last word or string. Every byte read was checked as
    /// UTF-8 (a bad one fails the read), so it is borrowed as it is.
    fn text(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(&self.text)
    }

    fn peek(&mut self) -> Result<Tok> {
        let t = match self.peeked {
            Some(t) => t,
            None => self.lex()?,
        };
        self.peeked = Some(t);
        Ok(t.0)
    }

    /// The next token; past the end, an error at the innermost unclosed `(`.
    fn next(&mut self) -> Result<Tok> {
        let (t, line) = match self.peeked.take() {
            Some(t) => t,
            None => self.lex()?,
        };
        match t {
            Tok::Open => self.open.push(line),
            Tok::Close => {
                self.open.pop();
            }
            Tok::End => {
                let line = self.open.last().copied().unwrap_or(1);
                bail!("{}:{line}: unclosed '(' (input ends inside it)", self.name);
            }
            _ => {}
        }
        Ok(t)
    }

    /// The word starting the group just opened, read when it is one.
    fn keyword(&mut self) -> Result<Kw> {
        if self.peek()? != Tok::Word {
            return Ok(Kw::Other);
        }
        self.peeked = None;
        Ok(match &*self.text() {
            "SAIFVERSION" => Kw::SaifVersion,
            "DIVIDER" => Kw::Divider,
            "TIMESCALE" => Kw::Timescale,
            "DURATION" => Kw::Duration,
            "INSTANCE" => Kw::Instance,
            "NET" | "PORT" => Kw::Net,
            "T0" => Kw::T(0),
            "T1" => Kw::T(1),
            "TX" => Kw::T(2),
            "TC" => Kw::Tc,
            "IG" => Kw::Ig,
            _ => Kw::Other,
        })
    }

    /// Skips the rest of the group just opened, its `)` included.
    fn skip(&mut self) -> Result<()> {
        let depth = self.open.len();
        while self.open.len() >= depth {
            self.next()?;
        }
        Ok(())
    }

    /// Hands the words and strings left in the group just opened to `f`,
    /// nested groups skipped, and reads on through its `)`.
    fn atoms(&mut self, mut f: impl FnMut(&str)) -> Result<()> {
        let depth = self.open.len();
        while self.open.len() >= depth {
            if matches!(self.next()?, Tok::Word | Tok::Str) && self.open.len() == depth {
                f(&self.text());
            }
        }
        Ok(())
    }

    /// `f` of the first of [`Self::atoms`], the rest read too.
    fn first_atom<T>(&mut self, f: impl FnOnce(&str) -> Option<T>) -> Result<Option<T>> {
        let (mut f, mut v) = (Some(f), None);
        self.atoms(|a| {
            if let Some(f) = f.take() {
                v = f(a);
            }
        })?;
        Ok(v)
    }

    /// Adds SAIF name `text` to `scope`.
    fn push_name(&mut self) {
        let n = hier_name(&self.text(), self.divider);
        if !self.scope.is_empty() {
            self.scope.push('/');
        }
        self.scope.push_str(&n);
    }

    /// `(INSTANCE ["module"] path {NET | PORT | INSTANCE | ...})`, after its keyword.
    fn instance(&mut self, map: &mut ActivityMap) -> Result<()> {
        let (depth, base) = (self.open.len(), self.scope.len());
        let mut named = false;
        while self.open.len() >= depth {
            match self.next()? {
                Tok::Word if !named => {
                    named = true;
                    self.push_name();
                }
                Tok::Open => match self.keyword()? {
                    Kw::Instance => self.instance(map)?,
                    Kw::Net => self.signals(map)?,
                    _ => self.skip()?,
                },
                _ => {}
            }
        }
        self.scope.truncate(base);
        Ok(())
    }

    /// The `(name (T0 n) (T1 n) (TX n) (TC n) (IG n) ...)` entries of a NET or PORT group.
    fn signals(&mut self, map: &mut ActivityMap) -> Result<()> {
        let depth = self.open.len();
        while self.open.len() >= depth {
            if self.next()? != Tok::Open {
                continue;
            }
            if !matches!(self.peek()?, Tok::Word | Tok::Str) {
                self.skip()?;
                continue;
            }
            self.peeked = None;
            let base = self.scope.len();
            self.push_name();
            let key = SmolStr::from(self.scope.as_str());
            self.scope.truncate(base);
            let (mut t, mut tc, mut ig) = ([None; 3], None, None);
            let inner = self.open.len();
            while self.open.len() >= inner {
                if self.next()? != Tok::Open {
                    continue;
                }
                let kw = self.keyword()?;
                if !matches!(kw, Kw::T(_) | Kw::Tc | Kw::Ig) {
                    self.skip()?;
                    continue;
                }
                let v = self.first_atom(|v| {
                    (v.parse::<f64>().ok()).filter(|v| v.is_finite() && *v >= 0.0)
                })?;
                match kw {
                    Kw::T(s) => t[s] = v,
                    Kw::Tc => tc = v.map(|v| v as u64),
                    _ => ig = v.map(|v| v as u64),
                }
            }
            if let Some(tc) = tc {
                map.net_toggles.insert(key.clone(), tc);
            }
            if let Some(ig) = ig {
                map.net_ig.insert(key.clone(), ig);
            }
            // Without `T0` the share of time at 1 is unknown.
            if let [Some(t0), Some(t1), tx] = t {
                let sum = t0 + t1 + tx.unwrap_or(0.0);
                if sum > 0.0 {
                    map.net_duty.insert(key, (t1 / sum) as f32);
                }
            }
        }
        Ok(())
    }
}

/// Hands `r`'s bytes to `scan` a chunk at a time, consuming them,
/// until it returns `Some(n)`: then only the first `n` bytes of that chunk.
/// Every byte consumed is checked as UTF-8, the last at the end of input.
fn pull<R: BufRead>(
    r: &mut R,
    utf8: &mut Utf8Check,
    mut scan: impl FnMut(&[u8]) -> Option<usize>,
) -> io::Result<()> {
    loop {
        // Retried when interrupted, as `read_line` does.
        loop {
            match r.fill_buf() {
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
                Ok(_) => break,
            }
        }
        let chunk = r.fill_buf()?;
        if chunk.is_empty() {
            return utf8.finish();
        }
        let (n, done) = scan(chunk).map_or((chunk.len(), false), |n| (n, true));
        utf8.feed(&chunk[..n])?;
        r.consume(n);
        if done {
            return Ok(());
        }
    }
}

/// UTF-8 checked a slice at a time: a character cut at the end of one is
/// finished by the next.
#[derive(Default)]
struct Utf8Check {
    cut: [u8; 4],
    len: usize,
}

impl Utf8Check {
    fn feed(&mut self, mut b: &[u8]) -> io::Result<()> {
        while self.len > 0 {
            let Some((&c, rest)) = b.split_first() else {
                return Ok(());
            };
            (self.cut[self.len], self.len, b) = (c, self.len + 1, rest);
            match std::str::from_utf8(&self.cut[..self.len]) {
                Ok(_) => self.len = 0,
                Err(e) if e.error_len().is_none() => {}
                Err(_) => return Err(bad_utf8()),
            }
        }
        match std::str::from_utf8(b) {
            Ok(_) => Ok(()),
            Err(e) if e.error_len().is_none() => {
                let tail = &b[e.valid_up_to()..];
                self.cut[..tail.len()].copy_from_slice(tail);
                self.len = tail.len();
                Ok(())
            }
            Err(_) => Err(bad_utf8()),
        }
    }

    fn finish(&self) -> io::Result<()> {
        if self.len > 0 {
            Err(bad_utf8())
        } else {
            Ok(())
        }
    }
}

fn bad_utf8() -> io::Error {
    io::Error::new(ErrorKind::InvalidData, "stream did not contain valid UTF-8")
}

#[cfg(test)]
mod tests {
    use std::io::BufReader;

    use super::*;

    type Toks = Result<Vec<(Tok, String, u64)>, String>;

    /// The tokens of `src` as the whole-text tokenizer read them before
    /// streaming, errors as `t:{line}: ...`.
    fn reference(src: &str) -> Toks {
        let b = src.as_bytes();
        let (mut i, mut line, mut out) = (0, 1u64, Vec::new());
        let lines = |s: &str| s.bytes().filter(|&c| c == b'\n').count() as u64;
        while i < b.len() {
            let at = |k: usize| b.get(i + k).copied();
            match b[i] {
                b'\n' => line += 1,
                c if c.is_ascii_whitespace() => {}
                b'(' => out.push((Tok::Open, String::new(), line)),
                b')' => out.push((Tok::Close, String::new(), line)),
                b'/' if at(1) == Some(b'/') => {
                    i = src[i..].find('\n').map_or(b.len(), |n| i + n);
                    continue;
                }
                b'/' if at(1) == Some(b'*') => {
                    let Some(n) = src[i + 2..].find("*/") else {
                        return Err(format!("t:{line}: unclosed /* comment"));
                    };
                    line += lines(&src[i..i + n + 4]);
                    i += n + 4;
                    continue;
                }
                b'"' => {
                    let (start, first) = (i + 1, line);
                    i += 1;
                    while i < b.len() && b[i] != b'"' {
                        i += if b[i] == b'\\' { 2 } else { 1 };
                    }
                    if i >= b.len() {
                        return Err(format!("t:{first}: unclosed string"));
                    }
                    line += lines(&src[start..i]);
                    out.push((Tok::Str, src[start..i].to_owned(), first));
                }
                _ => {
                    let start = i;
                    while i < b.len()
                        && !(b[i].is_ascii_whitespace() || matches!(b[i], b'(' | b')' | b'"'))
                    {
                        i += if b[i] == b'\\' { 2 } else { 1 };
                    }
                    i = i.min(b.len());
                    out.push((Tok::Word, src[start..i].to_owned(), line));
                    continue;
                }
            }
            i += 1;
        }
        Ok(out)
    }

    /// The tokens the pull lexer reads from `src`, `chunk` bytes per fill.
    fn streamed(src: &[u8], chunk: usize) -> Toks {
        let mut p = Parser::new(BufReader::with_capacity(chunk, src), "t");
        let mut out = Vec::new();
        loop {
            let (t, line) = p.lex().map_err(|e| format!("{e:#}"))?;
            let text = match t {
                Tok::End => return Ok(out),
                Tok::Word | Tok::Str => p.text().into_owned(),
                _ => String::new(),
            };
            out.push((t, text, line));
        }
    }

    #[test]
    fn the_pull_lexer_reads_every_split_as_the_whole_text_tokenizer() {
        let pieces = [
            "(", ")", "\"", "\\", "/", "*", "\n", " ", "\t", "\r\n", "a", "TC", "1.5", "//", "/*",
            "*/", "é", "가", "😀",
        ];
        let mut x = 7u32;
        let mut next = |n: usize| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 8) as usize % n
        };
        for case in 0..4000 {
            let len = next(24);
            let src: String = (0..len).map(|_| pieces[next(pieces.len())]).collect();
            let chunk = 1 + case % 7;
            assert_eq!(
                streamed(src.as_bytes(), chunk),
                reference(&src),
                "{src:?} by {chunk}"
            );
        }
    }

    const SAIF: &str = "// header ( comment\n\
        (SAIFILE (SAIFVERSION \"2.0\") /* a ( b\n c */ (DIVIDER /)\n\
        (TIMESCALE 10 ps) (DURATION 2.5e3) (VENDOR \"x ) \\\" y\")\n\
        (INSTANCE \"m\" tb/dut (NET (n\\[0\\] (T0 2) (T1 3) (TX 5) (TC 4) (IG 0)) (가 (TC 9)))\n\
          (INSTANCE u_é (PORT (\"q😀\" (TC 1) (IG 2))) (NET (z (FUTURE (x)) (TC 6))))))\n\
        // trailer\n";

    #[test]
    fn any_chunk_size_reads_the_same_map() {
        let whole = parse_saif(SAIF, "t").unwrap();
        assert_eq!(whole.net_toggles.get("tb/dut/n[0]"), Some(&4));
        assert_eq!(whole.net_ig.get("tb/dut/n[0]"), Some(&0));
        assert_eq!(whole.net_toggles.get("tb/dut/가"), Some(&9));
        assert_eq!(whole.net_ig.get("tb/dut/u_é/q😀"), Some(&2));
        assert_eq!(whole.net_toggles.get("tb/dut/u_é/z"), Some(&6));
        assert_eq!(whole.duration_label.as_deref(), Some("25000 ps"));
        for chunk in 1..=9 {
            let m = read_saif(BufReader::with_capacity(chunk, SAIF.as_bytes()), "t").unwrap();
            let fields = |m: &ActivityMap| {
                (
                    m.net_toggles.clone(),
                    m.net_ig.clone(),
                    m.net_duty.clone(),
                    m.duration_label.clone(),
                    m.max_toggles,
                )
            };
            assert_eq!(fields(&m), fields(&whole), "by {chunk}");
        }
    }

    #[test]
    fn bad_utf8_fails_wherever_it_sits_and_however_it_is_split() {
        let closed = "(SAIFILE (SAIFVERSION \"2.0\") (INSTANCE t (NET (a (TC 1)))))";
        let (head, tail) = closed.split_at(closed.find("a (TC").unwrap() + 1);
        let cases: [(&str, Vec<u8>); 4] = [
            (
                "in a name",
                [head.as_bytes(), b"\xFF", tail.as_bytes()].concat(),
            ),
            (
                "in a trailing comment",
                [closed.as_bytes(), b"\n// \xFF\n"].concat(),
            ),
            (
                "in a trailing string",
                [closed.as_bytes(), b" \"\xC3(\""].concat(),
            ),
            ("cut at the end", [closed.as_bytes(), b" \xEA\xB0"].concat()),
        ];
        for (what, bytes) in cases {
            for chunk in 1..=6 {
                let got = read_saif(BufReader::with_capacity(chunk, &bytes[..]), "t");
                assert_eq!(
                    format!("{:#}", got.unwrap_err()),
                    "t: cannot read SAIF: stream did not contain valid UTF-8",
                    "{what} by {chunk}"
                );
            }
        }
        // A character split at every point of the chunks reads whole.
        let wide = "(SAIFILE (SAIFVERSION \"2.0\") (INSTANCE t (NET (😀가é (TC 3)))))";
        for chunk in 1..=6 {
            let m = read_saif(BufReader::with_capacity(chunk, wide.as_bytes()), "t").unwrap();
            assert_eq!(m.net_toggles.get("t/😀가é"), Some(&3), "by {chunk}");
        }
    }
}
