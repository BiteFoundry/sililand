//! Streaming IEEE 1364-2005 §18.2 VCD parser: one reused line buffer, header
//! and body commands may span lines or share one line.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use anyhow::{Context, Result, bail};
use smol_str::SmolStr;

use super::{LogicVal, SignalSeries, SignalSeriesId, VcdData, VcdSignal};

/// Loads and parses a VCD file from disk.
pub fn load_vcd(path: &Path) -> Result<VcdData> {
    let file = File::open(path).with_context(|| format!("opening VCD {}", path.display()))?;
    parse_vcd(BufReader::new(file)).with_context(|| format!("parsing VCD {}", path.display()))
}

/// Parses IEEE 1364-2005 VCD from any buffered reader.
///
/// `real`/`realtime`/`string` variables are not recorded; their `r<float> <id>`
/// changes are consumed and dropped.
pub fn parse_vcd<R: BufRead>(reader: R) -> Result<VcdData> {
    let mut toks = Tokens {
        reader,
        buf: String::new(),
        pos: 0,
        tok: (0, 0),
        line: 0,
    };
    let mut data = VcdData::default();
    let mut ids: HashMap<SmolStr, SignalSeriesId> = HashMap::new();
    let mut scope: Vec<SmolStr> = Vec::new();

    loop {
        if !toks.advance()? {
            bail!("line {}: missing $enddefinitions", toks.line);
        }
        let keyword = SmolStr::from(toks.tok());
        match keyword.as_str() {
            "$timescale" => {
                let spec = toks.rest("$timescale")?;
                let digits = spec
                    .find(|c: char| !c.is_ascii_digit())
                    .unwrap_or(spec.len());
                let num: u32 = spec[..digits]
                    .parse()
                    .with_context(|| format!("line {}: invalid $timescale `{spec}`", toks.line))?;
                if num == 0 {
                    bail!("line {}: $timescale factor must not be 0", toks.line);
                }
                data.timescale_num = num;
                data.timescale_unit = SmolStr::from(&spec[digits..]);
            }
            "$scope" => {
                toks.word("$scope type")?;
                scope.push(toks.word("$scope name")?);
                toks.rest("$scope")?;
            }
            "$upscope" => {
                if scope.pop().is_none() {
                    bail!("line {}: $upscope without open $scope", toks.line);
                }
                toks.rest("$upscope")?;
            }
            "$var" => {
                let kind = toks.word("$var type")?;
                let size = toks.word("$var size")?;
                let width: u32 = size
                    .parse()
                    .with_context(|| format!("line {}: invalid $var size `{size}`", toks.line))?;
                let id = toks.word("$var identifier")?;
                let mut name = toks.word("$var reference")?;
                let range = toks.rest("$var")?;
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
                let series = *ids.entry(id).or_insert_with(|| {
                    data.series.push(SignalSeries {
                        changes: Vec::new(),
                        width,
                    });
                    SignalSeriesId(data.series.len() as u32 - 1)
                });
                data.signals.push(VcdSignal {
                    scope: scope.clone(),
                    name,
                    bit_range,
                    width,
                    series,
                });
            }
            "$enddefinitions" => {
                toks.rest("$enddefinitions")?;
                break;
            }
            other if other.starts_with('$') => {
                toks.rest(other)?;
            }
            other => bail!("line {}: unexpected `{other}` in VCD header", toks.line),
        }
    }

    let mut time = 0u64;
    let mut seen_time = false;
    let mut bits = String::new();
    while toks.advance()? {
        let tok = toks.tok();
        let (series, value) = match tok.as_bytes()[0] {
            b'#' => {
                time = tok[1..]
                    .parse()
                    .with_context(|| format!("line {}: invalid timestamp `{tok}`", toks.line))?;
                seen_time = true;
                data.timestamps.push(time);
                continue;
            }
            c @ (b'0' | b'1' | b'x' | b'X' | b'z' | b'Z') => {
                if tok.len() < 2 {
                    bail!("line {}: value `{tok}` has no identifier", toks.line);
                }
                let Some(&series) = ids.get(&tok[1..]) else {
                    continue;
                };
                (series, LogicVal::scalar(char::from(c)))
            }
            b'b' | b'B' => {
                bits.clear();
                bits.push_str(&tok[1..]);
                if !toks.advance()? {
                    bail!(
                        "line {}: vector value `b{bits}` has no identifier",
                        toks.line
                    );
                }
                let Some(&series) = ids.get(toks.tok()) else {
                    continue;
                };
                let width = data.series[series.index()].width;
                (series, LogicVal::from_bits(&bits, width))
            }
            b'r' | b'R' => {
                if !toks.advance()? {
                    bail!("line {}: real value has no identifier", toks.line);
                }
                continue;
            }
            b'$' => {
                let keyword = SmolStr::from(tok);
                if !matches!(
                    keyword.as_str(),
                    "$dumpvars" | "$dumpon" | "$dumpoff" | "$dumpall" | "$end"
                ) {
                    toks.rest(&keyword)?;
                }
                continue;
            }
            _ => bail!("line {}: unexpected `{tok}` in VCD body", toks.line),
        };
        if !seen_time {
            seen_time = true;
            data.timestamps.push(0);
        }
        data.series[series.index()].changes.push((time, value));
    }

    if !data.timestamps.is_sorted() {
        data.timestamps.sort_unstable();
    }
    data.timestamps.dedup();
    for series in &mut data.series {
        let changes = &mut series.changes;
        if !changes.is_sorted_by_key(|c| c.0) {
            changes.sort_by_key(|c| c.0);
        }
        // Last write at one timestamp wins, then drop changes to the same value.
        changes.dedup_by(|later, kept| {
            let same_time = later.0 == kept.0;
            if same_time {
                std::mem::swap(&mut later.1, &mut kept.1);
            }
            same_time
        });
        changes.dedup_by(|later, kept| later.1 == kept.1);
    }
    Ok(data)
}

/// Whitespace-separated VCD tokens over a reused line buffer.
struct Tokens<R> {
    reader: R,
    buf: String,
    pos: usize,
    tok: (usize, usize),
    line: usize,
}

impl<R: BufRead> Tokens<R> {
    /// Moves to the next token; `false` at the end of input.
    fn advance(&mut self) -> Result<bool> {
        loop {
            let rest = self.buf[self.pos..].trim_start_matches(|c: char| c.is_ascii_whitespace());
            if !rest.is_empty() {
                let start = self.buf.len() - rest.len();
                let len = rest
                    .find(|c: char| c.is_ascii_whitespace())
                    .unwrap_or(rest.len());
                self.tok = (start, start + len);
                self.pos = start + len;
                return Ok(true);
            }
            self.buf.clear();
            self.pos = 0;
            let read = (self.reader.read_line(&mut self.buf))
                .with_context(|| format!("line {}: reading VCD", self.line + 1))?;
            if read == 0 {
                return Ok(false);
            }
            self.line += 1;
        }
    }

    fn tok(&self) -> &str {
        &self.buf[self.tok.0..self.tok.1]
    }

    /// The next token, which must exist.
    fn word(&mut self, what: &str) -> Result<SmolStr> {
        if !self.advance()? {
            bail!(
                "line {}: unexpected end of file, expected {what}",
                self.line
            );
        }
        Ok(SmolStr::from(self.tok()))
    }

    /// Concatenates the tokens before the closing `$end`.
    fn rest(&mut self, what: &str) -> Result<String> {
        let mut out = String::new();
        loop {
            if !self.advance()? {
                bail!("line {}: {what} has no closing $end", self.line);
            }
            if self.tok() == "$end" {
                return Ok(out);
            }
            out.push_str(self.tok());
        }
    }
}
