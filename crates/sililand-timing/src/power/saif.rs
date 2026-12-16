//! Backward SAIF (IEEE 1801 Annex I) toggle records: `TC`, `IG` and duty
//! per hierarchical net or port.

use std::path::Path;

use anyhow::{Context, Result, bail};
use smol_str::{SmolStr, format_smolstr};

use super::{ActivityMap, ActivitySource};
use sililand_core::name::hier_name;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tok<'a> {
    Open,
    Close,
    /// A bare word, backslash escapes kept.
    Word(&'a str),
    /// A quoted string's contents.
    Str(&'a str),
}

/// Reads the SAIF file at `path`.
pub fn load_saif(path: &Path) -> Result<ActivityMap> {
    let src = sililand_core::io::read_to_string_maybe_gz(path)
        .with_context(|| format!("{}: cannot read SAIF", path.display()))?;
    parse_saif(&src, &path.display().to_string())
}

/// Parses SAIF text; `name` labels errors. Comments, strings and escapes are
/// read first, so a `)` in a string or a `(` in a comment never unbalances
/// the groups skipped as unknown.
pub fn parse_saif(src: &str, name: &str) -> Result<ActivityMap> {
    let mut p = Parser {
        toks: tokenize(src, name)?,
        i: 0,
        open: Vec::new(),
        name,
        divider: '.',
    };
    if p.toks.first().map(|t| t.0) != Some(Tok::Open)
        || p.toks.get(1).map(|t| t.0) != Some(Tok::Word("SAIFILE"))
    {
        bail!("{name}: not a SAIF file: it does not start with (SAIFILE");
    }
    p.next()?;
    p.next()?;
    let mut map = ActivityMap {
        source: Some(ActivitySource::Saif),
        ..ActivityMap::default()
    };
    let (mut version, mut timescale, mut duration) = (false, None, None);
    while !p.open.is_empty() {
        if p.next()? != Tok::Open {
            continue;
        }
        match p.keyword() {
            // The SAIF format version; `VERSION` / `PROGRAM_VERSION` are the writer's.
            Some("SAIFVERSION") => {
                version = true;
                p.skip()?;
            }
            Some("DIVIDER") => {
                if let Some(d) = p.atoms()?.first().and_then(|d| d.chars().next()) {
                    p.divider = d;
                }
            }
            Some("TIMESCALE") => timescale = Some(p.atoms()?.concat()),
            Some("DURATION") => duration = p.atoms()?.first().and_then(|d| d.parse::<f64>().ok()),
            Some("INSTANCE") => p.instance("", &mut map)?,
            _ => p.skip()?,
        }
    }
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

fn tokenize<'a>(src: &'a str, name: &str) -> Result<Vec<(Tok<'a>, u64)>> {
    let b = src.as_bytes();
    let (mut i, mut line, mut out) = (0, 1u64, Vec::new());
    let lines = |s: &str| s.bytes().filter(|&c| c == b'\n').count() as u64;
    while i < b.len() {
        let at = |k: usize| b.get(i + k).copied();
        match b[i] {
            b'\n' => line += 1,
            c if c.is_ascii_whitespace() => {}
            b'(' => out.push((Tok::Open, line)),
            b')' => out.push((Tok::Close, line)),
            b'/' if at(1) == Some(b'/') => {
                i = src[i..].find('\n').map_or(b.len(), |n| i + n);
                continue;
            }
            b'/' if at(1) == Some(b'*') => {
                let Some(n) = src[i + 2..].find("*/") else {
                    bail!("{name}:{line}: unclosed /* comment");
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
                    bail!("{name}:{first}: unclosed string");
                }
                line += lines(&src[start..i]);
                out.push((Tok::Str(&src[start..i]), first));
            }
            _ => {
                let start = i;
                while i < b.len()
                    && !(b[i].is_ascii_whitespace() || matches!(b[i], b'(' | b')' | b'"'))
                {
                    // An escaped character stays part of the word.
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i = i.min(b.len());
                out.push((Tok::Word(&src[start..i]), line));
                continue;
            }
        }
        i += 1;
    }
    Ok(out)
}

struct Parser<'a> {
    toks: Vec<(Tok<'a>, u64)>,
    i: usize,
    /// Lines of the groups open at `i`.
    open: Vec<u64>,
    name: &'a str,
    divider: char,
}

impl<'a> Parser<'a> {
    /// The next token; past the end, an error at the innermost unclosed `(`.
    fn next(&mut self) -> Result<Tok<'a>> {
        let Some(&(t, line)) = self.toks.get(self.i) else {
            let line = self.open.last().copied().unwrap_or(1);
            bail!("{}:{line}: unclosed '(' (input ends inside it)", self.name);
        };
        self.i += 1;
        match t {
            Tok::Open => self.open.push(line),
            Tok::Close => {
                self.open.pop();
            }
            _ => {}
        }
        Ok(t)
    }

    /// The word starting the group just opened, if it starts with one.
    fn keyword(&mut self) -> Option<&'a str> {
        let (Tok::Word(w), _) = *self.toks.get(self.i)? else {
            return None;
        };
        self.i += 1;
        Some(w)
    }

    /// Skips the rest of the group just opened, its `)` included.
    fn skip(&mut self) -> Result<()> {
        let depth = self.open.len();
        while self.open.len() >= depth {
            self.next()?;
        }
        Ok(())
    }

    /// The words and strings left in the group just opened, nested groups skipped.
    fn atoms(&mut self) -> Result<Vec<&'a str>> {
        let (depth, mut out) = (self.open.len(), Vec::new());
        while self.open.len() >= depth {
            if let Tok::Word(w) | Tok::Str(w) = self.next()?
                && self.open.len() == depth
            {
                out.push(w);
            }
        }
        Ok(out)
    }

    /// `scope` extended by SAIF name `n`.
    fn path(&self, scope: &str, n: &str) -> String {
        let n = hier_name(n, self.divider);
        if scope.is_empty() {
            n
        } else {
            format!("{scope}/{n}")
        }
    }

    /// `(INSTANCE ["module"] path {NET | PORT | INSTANCE | ...})`, after its keyword.
    fn instance(&mut self, scope: &str, map: &mut ActivityMap) -> Result<()> {
        let depth = self.open.len();
        let mut here = None;
        while self.open.len() >= depth {
            match self.next()? {
                Tok::Word(w) if here.is_none() => here = Some(self.path(scope, w)),
                Tok::Open => {
                    let at = here.as_deref().unwrap_or(scope).to_owned();
                    match self.keyword() {
                        Some("INSTANCE") => self.instance(&at, map)?,
                        Some("NET" | "PORT") => self.signals(&at, map)?,
                        _ => self.skip()?,
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// The `(name (T0 n) (T1 n) (TX n) (TC n) (IG n) ...)` entries of a NET or PORT group.
    fn signals(&mut self, scope: &str, map: &mut ActivityMap) -> Result<()> {
        let depth = self.open.len();
        while self.open.len() >= depth {
            if self.next()? != Tok::Open {
                continue;
            }
            let Some((Tok::Word(n) | Tok::Str(n), _)) = self.toks.get(self.i).copied() else {
                self.skip()?;
                continue;
            };
            self.i += 1;
            let key = SmolStr::from(self.path(scope, n));
            let (mut t, mut tc, mut ig) = ([None; 3], None, None);
            let inner = self.open.len();
            while self.open.len() >= inner {
                if self.next()? != Tok::Open {
                    continue;
                }
                let kw = self.keyword();
                let slot = match kw {
                    Some("T0") => Some(0),
                    Some("T1") => Some(1),
                    Some("TX") => Some(2),
                    _ => None,
                };
                if !matches!(kw, Some("T0" | "T1" | "TX" | "TC" | "IG")) {
                    self.skip()?;
                    continue;
                }
                let v = (self.atoms()?.first())
                    .and_then(|v| v.parse::<f64>().ok())
                    .filter(|v| v.is_finite() && *v >= 0.0);
                match (slot, kw) {
                    (Some(s), _) => t[s] = v,
                    (_, Some("TC")) => tc = v.map(|v| v as u64),
                    _ => ig = v.map(|v| v as u64),
                }
            }
            if let Some(tc) = tc {
                map.net_toggles.insert(key.clone(), tc);
            }
            if let Some(ig) = ig {
                map.net_ig.insert(key.clone(), ig);
            }
            if let [t0, Some(t1), tx] = t {
                let sum = t0.unwrap_or(0.0) + t1 + tx.unwrap_or(0.0);
                if sum > 0.0 {
                    map.net_duty.insert(key, (t1 / sum) as f32);
                }
            }
        }
        Ok(())
    }
}
