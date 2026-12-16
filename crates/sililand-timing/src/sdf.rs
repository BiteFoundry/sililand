//! IEEE 1497 Standard Delay Format (SDF) `DELAY/ABSOLUTE` parser.

use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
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

#[derive(Debug, Clone, PartialEq)]
pub struct SdfIoPath {
    pub from_pin: SmolStr,
    pub from_edge: Option<EdgeDir>,
    pub to_pin: SmolStr,
    pub cond: Option<SmolStr>,
    pub rise: DelayTriplet,
    pub fall: Option<DelayTriplet>,
}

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

#[derive(Debug, Clone, PartialEq)]
pub struct SdfData {
    pub source: SmolStr,
    /// Hierarchy divider declared in SDF (IEEE 1497 default `.`).
    pub divider: char,
    /// Unit multiplier normalized to nanoseconds (default `1.0`).
    pub timescale_ns: f64,
    pub cells: Vec<SdfCell>,
    pub interconnects: Vec<SdfInterconnect>,
}

impl Default for SdfData {
    fn default() -> Self {
        Self {
            source: SmolStr::default(),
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
        let cell_ns = self
            .cell_delays_for(inst)
            .into_iter()
            .filter_map(SdfIoPath::worst_ns)
            .reduce(f64::max);
        let wire_ns = self
            .interconnects_for_inst(inst)
            .into_iter()
            .filter_map(SdfInterconnect::worst_ns)
            .reduce(f64::max);
        (cell_ns, wire_ns)
    }
}

fn endpoint_matches_inst(endpoint: &str, inst: &str) -> bool {
    endpoint == inst
        || endpoint
            .strip_prefix(inst)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Parses an IEEE 1497 SDF string (`DELAY/ABSOLUTE` scope).
///
/// Instance and pin paths are normalized once here: unescaped `DIVIDER`
/// characters become `/` and escapes are dropped (`u_rf\/U_REG_0` is
/// `u_rf/U_REG_0`, as `alu_syn.vg` names it), and every delay value is
/// scaled from `TIMESCALE` to ns.
pub fn parse_sdf(src: &str, name: &str) -> Result<SdfData> {
    let root = read_tree(src, name)?;
    let mut sdf = SdfData {
        source: name.into(),
        ..SdfData::default()
    };
    for (kw, rest) in root.iter().filter_map(Sx::form) {
        match kw.to_ascii_uppercase().as_str() {
            "DIVIDER" => {
                if let Some(c) = rest
                    .first()
                    .and_then(Sx::text)
                    .and_then(|t| t.chars().next())
                {
                    sdf.divider = c;
                }
            }
            "TIMESCALE" => {
                sdf.timescale_ns = timescale_ns(rest).ok_or_else(|| {
                    anyhow!(
                        "{name}: invalid TIMESCALE (expected a positive number and s/ms/us/ns/ps/fs, e.g. 100 ps)"
                    )
                })?;
            }
            "CELL" => parse_cell(rest, &mut sdf)?,
            _ => {}
        }
    }
    Ok(sdf)
}

/// Reads and parses an IEEE 1497 SDF file from disk.
pub fn load_sdf(path: &Path) -> Result<SdfData> {
    let src = sililand_core::io::read_to_string_maybe_gz(path)
        .with_context(|| format!("cannot read SDF file {}", path.display()))?;
    parse_sdf(&src, &path.display().to_string())
}

/// One S-expression node; text borrows the source.
enum Sx<'a> {
    List(Vec<Sx<'a>>),
    Atom(&'a str),
    Str(&'a str),
}

impl<'a> Sx<'a> {
    /// `(KEYWORD rest...)` as `(KEYWORD, rest)`.
    fn form(&self) -> Option<(&'a str, &[Sx<'a>])> {
        match self {
            Sx::List(items) => match items.split_first() {
                Some((Sx::Atom(kw), rest)) => Some((*kw, rest)),
                _ => None,
            },
            _ => None,
        }
    }

    fn text(&self) -> Option<&'a str> {
        match self {
            Sx::Atom(t) | Sx::Str(t) => Some(t),
            Sx::List(_) => None,
        }
    }
}

/// Lexes `src` into the items of its `(DELAYFILE ...)` root, skipping `//`
/// and `/* */` comments and keeping quoted strings and `\x` escapes whole.
fn read_tree<'a>(src: &'a str, name: &str) -> Result<Vec<Sx<'a>>> {
    let line = |at: usize| src[..at].matches('\n').count() + 1;
    let not_sdf = || anyhow!("{name}: expected IEEE 1497 SDF (DELAYFILE ...)");
    let b = src.as_bytes();
    let comment_at = |j: usize| b[j] == b'/' && matches!(b.get(j + 1), Some(b'/' | b'*'));
    let mut stack: Vec<(usize, Vec<Sx<'a>>)> = Vec::new();
    let mut root = None;
    let mut i = 0;
    while i < b.len() {
        let start = i;
        let node = match b[i] {
            c if c.is_ascii_whitespace() => {
                i += 1;
                continue;
            }
            b'(' => {
                stack.push((i, Vec::new()));
                i += 1;
                continue;
            }
            _ if comment_at(i) => {
                i = if b[i + 1] == b'/' {
                    src[i..].find('\n').map_or(b.len(), |e| i + e)
                } else {
                    src[i + 2..].find("*/").map_or(b.len(), |e| i + e + 4)
                };
                continue;
            }
            b')' => {
                i += 1;
                let (_, items) = stack
                    .pop()
                    .ok_or_else(|| anyhow!("{name}: unmatched ')' at line {}", line(start)))?;
                if stack.is_empty() {
                    root.get_or_insert(items);
                    continue;
                }
                Sx::List(items)
            }
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
                Sx::Str(&src[start + 1..(i - 1).min(b.len())])
            }
            _ => {
                while i < b.len()
                    && !(matches!(b[i], b'(' | b')' | b'"')
                        || b[i].is_ascii_whitespace()
                        || comment_at(i))
                {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                Sx::Atom(&src[start..i.min(b.len())])
            }
        };
        stack.last_mut().ok_or_else(not_sdf)?.1.push(node);
    }
    if let Some((open, _)) = stack.last() {
        bail!("{name}: unclosed '(' opened at line {}", line(*open));
    }
    root.filter(|items: &Vec<Sx>| {
        matches!(items.first(), Some(Sx::Atom(kw)) if kw.eq_ignore_ascii_case("DELAYFILE"))
    })
    .ok_or_else(not_sdf)
}

/// One `(CELL ...)`: only `DELAY/ABSOLUTE` arcs are read; `INCREMENT`,
/// `PATHPULSE`, `TIMINGCHECK` and the rest are skipped whole.
fn parse_cell(items: &[Sx], sdf: &mut SdfData) -> Result<()> {
    let mut cell = SdfCell {
        celltype: SmolStr::default(),
        instance: SmolStr::default(),
        iopaths: Vec::new(),
    };
    for (kw, rest) in items.iter().filter_map(Sx::form) {
        match kw.to_ascii_uppercase().as_str() {
            "CELLTYPE" => cell.celltype = rest.first().and_then(Sx::text).unwrap_or("").into(),
            // An empty `(INSTANCE)` is the top scope.
            "INSTANCE" => {
                cell.instance = rest
                    .first()
                    .and_then(Sx::text)
                    .map_or_else(SmolStr::default, |t| hier(t, sdf.divider));
            }
            "DELAY" => {
                for (kind, arcs) in rest.iter().filter_map(Sx::form) {
                    if kind.eq_ignore_ascii_case("ABSOLUTE") {
                        for arc in arcs {
                            parse_arc(arc, None, &mut cell, sdf)?;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    sdf.cells.push(cell);
    Ok(())
}

/// One `ABSOLUTE` entry: `IOPATH`, `(COND expr (IOPATH ...))` or `INTERCONNECT`.
fn parse_arc(arc: &Sx, cond: Option<SmolStr>, cell: &mut SdfCell, sdf: &mut SdfData) -> Result<()> {
    let Some((kw, rest)) = arc.form() else {
        return Ok(());
    };
    match kw.to_ascii_uppercase().as_str() {
        "COND" => {
            if let Some((iopath, expr)) = rest.split_last() {
                // An optional quoted condition name precedes the expression.
                let expr = match expr {
                    [Sx::Str(_), tail @ ..] => tail,
                    _ => expr,
                };
                parse_arc(iopath, Some(render(expr).into()), cell, sdf)?;
            }
        }
        "IOPATH" => {
            if let [from, to, delays @ ..] = rest {
                let (from_edge, from) = match from.form() {
                    Some((edge, [port])) => (edge_dir(edge), port),
                    _ => (None, from),
                };
                let (rise, fall) = rise_fall(delays, sdf)?;
                cell.iopaths.push(SdfIoPath {
                    from_pin: pin(from, sdf.divider),
                    from_edge,
                    to_pin: pin(to, sdf.divider),
                    cond,
                    rise,
                    fall,
                });
            }
        }
        "INTERCONNECT" => {
            if let [from, to, delays @ ..] = rest {
                // Endpoints are relative to the cell's INSTANCE scope.
                let scoped = |p: &Sx| match cell.instance.as_str() {
                    "" => pin(p, sdf.divider),
                    inst => format!("{inst}/{}", pin(p, sdf.divider)).into(),
                };
                let (from_pin, to_pin) = (scoped(from), scoped(to));
                let (rise, fall) = rise_fall(delays, sdf)?;
                sdf.interconnects.push(SdfInterconnect {
                    from_pin,
                    to_pin,
                    rise,
                    fall,
                });
            }
        }
        _ => {}
    }
    Ok(())
}

/// The first two delay values are the output rise and fall transitions; with
/// one value `fall` stays `None` (the value applies to both).
fn rise_fall(delays: &[Sx], sdf: &SdfData) -> Result<(DelayTriplet, Option<DelayTriplet>)> {
    let mut values = delays.iter().filter(|d| {
        !d.form()
            .is_some_and(|(kw, _)| kw.eq_ignore_ascii_case("RETAIN"))
    });
    let rise = values.next().map(|d| triplet(d, sdf)).transpose()?;
    let fall = values.next().map(|d| triplet(d, sdf)).transpose()?;
    Ok((rise.unwrap_or_default(), fall))
}

/// `(min:typ:max)` with empty slots kept as `None`; `(v)` is `v` at every corner.
fn triplet(delay: &Sx, sdf: &SdfData) -> Result<DelayTriplet> {
    let text: String = match delay {
        Sx::List(items) => items.iter().filter_map(Sx::text).collect(),
        other => other.text().unwrap_or("").into(),
    };
    let value = |s: &str| -> Result<Option<f64>> {
        if s.is_empty() {
            return Ok(None);
        }
        let v: f64 = s
            .parse()
            .map_err(|_| anyhow!("{}: invalid delay value ({text})", sdf.source))?;
        Ok(Some(v * sdf.timescale_ns))
    };
    match text.split(':').collect::<Vec<_>>()[..] {
        [""] => Ok(DelayTriplet::default()),
        [one] => {
            let v = value(one)?;
            Ok(DelayTriplet {
                min: v,
                typ: v,
                max: v,
            })
        }
        [min, typ, max] => Ok(DelayTriplet {
            min: value(min)?,
            typ: value(typ)?,
            max: value(max)?,
        }),
        _ => bail!("{}: invalid delay triplet ({text})", sdf.source),
    }
}

/// `100 ps` or `100ps` as ns per SDF time unit.
fn timescale_ns(rest: &[Sx]) -> Option<f64> {
    let text: String = rest.iter().filter_map(Sx::text).collect();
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

fn pin(port: &Sx, divider: char) -> SmolStr {
    hier(port.text().unwrap_or(""), divider)
}

/// `path` with unescaped `divider`s as `/` and `\x` escapes as `x`.
fn hier(path: &str, divider: char) -> SmolStr {
    let mut out = String::with_capacity(path.len());
    let mut chars = path.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.extend(chars.next()),
            c if c == divider => out.push('/'),
            c => out.push(c),
        }
    }
    out.into()
}

/// A `COND` expression as text, nested parentheses kept.
fn render(items: &[Sx]) -> String {
    let parts: Vec<String> = items
        .iter()
        .map(|s| match s {
            Sx::List(inner) => format!("({})", render(inner)),
            Sx::Atom(t) => (*t).to_string(),
            Sx::Str(t) => format!("\"{t}\""),
        })
        .collect();
    parts.join(" ")
}
