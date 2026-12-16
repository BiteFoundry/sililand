//! Streaming IEEE 1364-2005 §18.2 VCD parser over the reader's own buffer:
//! header and body commands may span lines or share one line.

use std::collections::HashMap;
use std::io::BufRead;
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use smol_str::SmolStr;

use super::{LogicVal, ScopeId, SignalSeriesId, VcdData};

/// Loads and parses a VCD file from disk.
pub fn load_vcd(path: &Path) -> Result<VcdData> {
    parse_vcd(open(path)?).with_context(|| format!("parsing VCD {}", path.display()))
}

fn open(path: &Path) -> Result<impl BufRead> {
    sililand_core::io::open_buf_tracked(path)
        .with_context(|| format!("opening VCD {}", path.display()))
}

/// Parses IEEE 1364-2005 VCD from any buffered reader.
///
/// `real`/`realtime`/`string` variables are not recorded; their `r<float> <id>`
/// changes are consumed and dropped.
pub fn parse_vcd<R: BufRead>(reader: R) -> Result<VcdData> {
    let mut scan = Scanner::new(reader);
    let (mut data, ids) = header(&mut scan)?;
    body(&mut scan, &mut data, &ids, None)?;
    Ok(data)
}

/// The declarations of a VCD with no value changes, to link with
/// [`crate::VcdDesignLink::match_module`] before [`load_vcd_filtered`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VcdHeader(VcdData);

impl VcdHeader {
    pub fn data(&self) -> &VcdData {
        &self.0
    }
}

/// Reads the declarations of the VCD at `path`, up to `$enddefinitions`.
pub fn load_vcd_header(path: &Path) -> Result<VcdHeader> {
    let data = header(&mut Scanner::new(open(path)?))
        .with_context(|| format!("parsing VCD {}", path.display()))?;
    Ok(VcdHeader(data.0))
}

/// Reads the VCD at `path` again, storing the values of the series `keep`
/// only: every declaration and time stays as [`load_vcd`] reads it, and the
/// whole stream is still checked. Fails if the declarations are no longer
/// those of `header`.
pub fn load_vcd_filtered(
    path: &Path,
    header: &VcdHeader,
    keep: &[SignalSeriesId],
) -> Result<VcdData> {
    filtered(&mut Scanner::new(open(path)?), header, keep)
        .with_context(|| format!("parsing VCD {}", path.display()))
}

fn filtered<R: BufRead>(
    scan: &mut Scanner<R>,
    want: &VcdHeader,
    keep: &[SignalSeriesId],
) -> Result<VcdData> {
    let (mut data, ids) = header(scan)?;
    if data != want.0 {
        bail!("its declarations changed since they were first read");
    }
    let mut kept = vec![false; data.series_count()];
    for id in keep {
        if let Some(k) = kept.get_mut(id.index()) {
            *k = true;
        }
    }
    body(scan, &mut data, &ids, Some(&kept))?;
    Ok(data)
}

fn header<R: BufRead>(scan: &mut Scanner<R>) -> Result<(VcdData, Ids)> {
    let mut data = VcdData::default();
    let mut ids = Ids::default();
    let mut scope = ScopeId::ROOT;
    loop {
        let Some((line, keyword)) = scan.next()? else {
            bail!("line {}: missing $enddefinitions", scan.pos.line);
        };
        let keyword = SmolStr::new(keyword);
        match keyword.as_str() {
            "$timescale" => {
                let spec = scan.rest("$timescale")?;
                let line = scan.pos.line;
                let digits = spec
                    .find(|c: char| !c.is_ascii_digit())
                    .unwrap_or(spec.len());
                let num: u32 = spec[..digits]
                    .parse()
                    .with_context(|| format!("line {line}: invalid $timescale `{spec}`"))?;
                if num == 0 {
                    bail!("line {line}: $timescale factor must not be 0");
                }
                data.timescale_num = num;
                data.timescale_unit = SmolStr::from(&spec[digits..]);
            }
            "$scope" => {
                scan.word("$scope type")?;
                scope = data.add_scope(scope, &scan.word("$scope name")?);
                scan.rest("$scope")?;
            }
            "$upscope" => {
                scope = (data.scope_parent(scope))
                    .ok_or_else(|| anyhow!("line {line}: $upscope without open $scope"))?;
                scan.rest("$upscope")?;
            }
            "$var" => {
                let kind = scan.word("$var type")?;
                let size = scan.word("$var size")?;
                let width: u32 = size.parse().with_context(|| {
                    format!("line {}: invalid $var size `{size}`", scan.pos.line)
                })?;
                let id = scan.word("$var identifier")?;
                let mut name = scan.word("$var reference")?;
                let range = scan.rest("$var")?;
                let mut bit_range = (!range.is_empty()).then(|| SmolStr::from(range));
                if bit_range.is_none()
                    && !name.starts_with('\\')
                    && name.ends_with(']')
                    && let Some(open) = name.rfind('[')
                {
                    bit_range = Some(SmolStr::from(&name[open..]));
                    name = SmolStr::from(&name[..open]);
                }
                if matches!(kind.as_str(), "real" | "realtime" | "string") {
                    continue;
                }
                let alias = ids.get(&id);
                if alias.is_none() && data.series_count() >= NONE as usize {
                    bail!("line {}: too many VCD identifier codes", scan.pos.line);
                }
                let series = data.add_signal(scope, name, bit_range, width, alias);
                ids.insert(&id, series);
            }
            "$enddefinitions" => {
                scan.rest("$enddefinitions")?;
                return Ok((data, ids));
            }
            other if other.starts_with('$') => {
                scan.rest(other)?;
            }
            other => bail!("line {line}: unexpected `{other}` in VCD header"),
        }
    }
}

/// Reads the value changes to the end, storing those of the `keep` series.
fn body<R: BufRead>(
    scan: &mut Scanner<R>,
    data: &mut VcdData,
    ids: &Ids,
    keep: Option<&[bool]>,
) -> Result<()> {
    while let Some((line, tok)) = scan.next()? {
        let (series, value) = match tok.as_bytes()[0] {
            b'#' => {
                let time = tok[1..]
                    .parse()
                    .with_context(|| format!("line {line}: invalid timestamp `{tok}`"))?;
                data.push_time(time);
                continue;
            }
            c @ (b'0' | b'1' | b'x' | b'X' | b'z' | b'Z') => {
                if tok.len() < 2 {
                    bail!("line {line}: value `{tok}` has no identifier");
                }
                let Some(series) = ids.get(&tok[1..]) else {
                    continue;
                };
                (series, LogicVal::scalar(char::from(c)))
            }
            b'b' | b'B' => {
                let (bits, code) = scan.pair()?;
                let Some(series) = ids.get(code) else {
                    continue;
                };
                let width = data.series_width(series).unwrap_or(0);
                (series, LogicVal::from_bits(&bits[1..], width))
            }
            b'r' | b'R' => {
                if scan.next()?.is_none() {
                    bail!("line {}: real value has no identifier", scan.pos.line);
                }
                continue;
            }
            b'$' => {
                if !matches!(
                    tok,
                    "$dumpvars" | "$dumpon" | "$dumpoff" | "$dumpall" | "$end"
                ) {
                    let keyword = SmolStr::new(tok);
                    scan.rest(&keyword)?;
                }
                continue;
            }
            _ => bail!("line {line}: unexpected `{tok}` in VCD body"),
        };
        // A change before the first `#` is at time 0, stored or not.
        if data.timestamps().is_empty() {
            data.push_time(0);
        }
        if keep.is_none_or(|k| k[series.index()]) {
            data.push_change(series, value);
        }
    }
    data.finish();
    Ok(())
}

/// No series for an ID code.
const NONE: u32 = u32::MAX;

/// ID codes to series: one or two base-94 characters by table, others hashed.
struct Ids {
    one: [u32; 94],
    /// Made on the first two-character code.
    two: Vec<u32>,
    more: HashMap<SmolStr, u32, foldhash::fast::RandomState>,
}

impl Default for Ids {
    fn default() -> Self {
        Self {
            one: [NONE; 94],
            two: Vec::new(),
            more: HashMap::default(),
        }
    }
}

/// Table slot of a one- or two-character base-94 code, and whether it has two.
fn slot(code: &[u8]) -> Option<(bool, usize)> {
    let digit = |b: u8| (b'!'..=b'~').contains(&b).then(|| usize::from(b - b'!'));
    match *code {
        [a] => Some((false, digit(a)?)),
        [a, b] => Some((true, digit(a)? * 94 + digit(b)?)),
        _ => None,
    }
}

impl Ids {
    fn get(&self, code: &str) -> Option<SignalSeriesId> {
        let id = match slot(code.as_bytes()) {
            Some((false, i)) => self.one[i],
            Some((true, i)) => self.two.get(i).copied().unwrap_or(NONE),
            None => self.more.get(code).copied().unwrap_or(NONE),
        };
        (id != NONE).then_some(SignalSeriesId(id))
    }

    fn insert(&mut self, code: &str, id: SignalSeriesId) {
        match slot(code.as_bytes()) {
            Some((false, i)) => self.one[i] = id.0,
            Some((true, i)) => {
                if self.two.is_empty() {
                    self.two = vec![NONE; 94 * 94];
                }
                self.two[i] = id.0;
            }
            None => {
                self.more.insert(SmolStr::new(code), id.0);
            }
        }
    }
}

/// Where the scanner is in lines.
struct Lines {
    /// Lines begun so far: the line of the current token.
    line: usize,
    /// The next byte begins a line.
    fresh: bool,
}

impl Lines {
    fn see(&mut self, bytes: &[u8]) {
        let Some(&last) = bytes.last() else {
            return;
        };
        let breaks = memchr::memchr_iter(b'\n', bytes).count();
        self.line += usize::from(self.fresh) + breaks - usize::from(last == b'\n');
        self.fresh = last == b'\n';
    }

    /// The line a read error happened on.
    fn reading(&self) -> String {
        format!("line {}: reading VCD", self.line + usize::from(self.fresh))
    }
}

fn utf8(bytes: &[u8], line: usize) -> Result<&str> {
    std::str::from_utf8(bytes).with_context(|| format!("line {line}: reading VCD"))
}

/// Whitespace-separated tokens, read in place from the reader's buffer.
struct Scanner<R> {
    reader: R,
    /// Bytes of the reader's buffer scanned and not yet consumed.
    used: usize,
    /// The current token in the reader's buffer, else in `spill`.
    at: Option<(usize, usize)>,
    /// A token that crossed a buffer refill.
    spill: Vec<u8>,
    /// A vector's bits, kept across a refill to its identifier.
    held: Vec<u8>,
    pos: Lines,
}

impl<R: BufRead> Scanner<R> {
    fn new(reader: R) -> Self {
        Self {
            reader,
            used: 0,
            at: None,
            spill: Vec::new(),
            held: Vec::new(),
            pos: Lines {
                line: 0,
                fresh: true,
            },
        }
    }

    /// Moves to the next token; `false` at the end of input.
    fn advance(&mut self) -> Result<bool> {
        self.reader.consume(std::mem::take(&mut self.used));
        loop {
            let buf = (self.reader.fill_buf()).with_context(|| self.pos.reading())?;
            if buf.is_empty() {
                return Ok(false);
            }
            let Some(start) = buf.iter().position(|b| !b.is_ascii_whitespace()) else {
                self.pos.see(buf);
                let n = buf.len();
                self.reader.consume(n);
                continue;
            };
            if let Some(len) = buf[start..].iter().position(u8::is_ascii_whitespace) {
                self.pos.see(&buf[..start + len]);
                self.at = Some((start, start + len));
                self.used = start + len;
                return Ok(true);
            }
            self.pos.see(buf);
            self.spill.clear();
            self.spill.extend_from_slice(&buf[start..]);
            let n = buf.len();
            self.reader.consume(n);
            self.at = None;
            loop {
                let buf = (self.reader.fill_buf()).with_context(|| self.pos.reading())?;
                let end = (buf.iter().position(u8::is_ascii_whitespace)).unwrap_or(buf.len());
                self.spill.extend_from_slice(&buf[..end]);
                if end < buf.len() || buf.is_empty() {
                    self.used = end;
                    return Ok(true);
                }
                self.reader.consume(end);
            }
        }
    }

    /// The next token and its line, checked to be UTF-8.
    fn next(&mut self) -> Result<Option<(usize, &str)>> {
        if !self.advance()? {
            return Ok(None);
        }
        let line = self.pos.line;
        let bytes: &[u8] = match self.at {
            // Still buffered: no read.
            Some((s, e)) => &self.reader.fill_buf()?[s..e],
            None => &self.spill,
        };
        Ok(Some((line, utf8(bytes, line)?)))
    }

    /// The current vector token (`b0101`) and the identifier after it,
    /// borrowed together when one buffer holds both.
    fn pair(&mut self) -> Result<(&str, &str)> {
        if let Some((s, e)) = self.at {
            let buf = self.reader.fill_buf()?;
            let rest = &buf[e..];
            let next = (rest.iter().position(|b| !b.is_ascii_whitespace())).and_then(|gap| {
                let len = rest[gap..].iter().position(u8::is_ascii_whitespace)?;
                Some((e + gap, e + gap + len))
            });
            match next {
                Some((s2, e2)) => {
                    let buf = self.reader.fill_buf()?;
                    self.pos.see(&buf[e..e2]);
                    (self.at, self.used) = (Some((s2, e2)), e2);
                    let line = self.pos.line;
                    return Ok((utf8(&buf[s..e], line)?, utf8(&buf[s2..e2], line)?));
                }
                None => {
                    self.held.clear();
                    self.held.extend_from_slice(&buf[s..e]);
                }
            }
        } else {
            std::mem::swap(&mut self.held, &mut self.spill);
        }
        if !self.advance()? {
            bail!(
                "line {}: vector value `{}` has no identifier",
                self.pos.line,
                String::from_utf8_lossy(&self.held)
            );
        }
        let line = self.pos.line;
        let code: &[u8] = match self.at {
            Some((s, e)) => &self.reader.fill_buf()?[s..e],
            None => &self.spill,
        };
        Ok((utf8(&self.held, line)?, utf8(code, line)?))
    }

    /// The next token, which must exist.
    fn word(&mut self, what: &str) -> Result<SmolStr> {
        match self.next()? {
            Some((_, tok)) => Ok(SmolStr::new(tok)),
            None => bail!(
                "line {}: unexpected end of file, expected {what}",
                self.pos.line
            ),
        }
    }

    /// Concatenates the tokens before the closing `$end`.
    fn rest(&mut self, what: &str) -> Result<String> {
        let mut out = String::new();
        loop {
            match self.next()? {
                None => bail!("line {}: {what} has no closing $end", self.pos.line),
                Some((_, "$end")) => return Ok(out),
                Some((_, tok)) => out.push_str(tok),
            }
        }
    }
}
