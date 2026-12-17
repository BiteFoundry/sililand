//! Synopsys `report_power` text (Design Compiler, PrimeTime PX, Fusion /
//! ICC2): the design summary and the per-cell / per-hierarchy totals of its
//! tables, all in watts. OpenSTA's `report_power` gives only its `Group`
//! table, whose `Total` row under the closing rule is the design summary.
//!
//! A value's unit is, in order: its own suffix (`2.5 uW`), its column's unit,
//! the report's `Dynamic` / `Leakage Power Units` header for that kind of
//! power, else watts (PrimeTime PX prints bare watts).

use std::collections::HashMap;
use std::io::BufRead;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use smol_str::SmolStr;

use super::{ActivityMap, ActivitySource, PowerSummary};
use sililand_core::io::open_buf_tracked;
use sililand_core::name::hier_name;

const UNITS: [(&str, f64); 6] = [
    ("pW", 1e-12),
    ("nW", 1e-9),
    ("uW", 1e-6),
    ("mW", 1e-3),
    ("W", 1.0),
    ("Watts", 1.0),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Internal,
    Switching,
    Leakage,
    Total,
    Other,
}

/// What a table's rows are named by.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Rows {
    Cells,
    /// Indented, relative hierarchy names.
    Hierarchy,
    /// OpenSTA's power groups, none of them a cell; the unit of their values.
    Groups(f64),
}

/// Header units: `[dynamic, leakage]` scale to watts.
type Units = [Option<f64>; 2];

impl Kind {
    fn of(word: &str) -> Option<Self> {
        Some(match word {
            "int" | "internal" => Self::Internal,
            "switch" | "switching" => Self::Switching,
            "leak" | "leakage" => Self::Leakage,
            "total" => Self::Total,
            "power" | "%" | "attrs" | "" => return None,
            _ => Self::Other,
        })
    }

    /// The header unit for this kind of power.
    fn header(self, units: Units) -> Option<f64> {
        units[usize::from(self == Self::Leakage)]
    }
}

/// Reads the `report_power` output at `path`.
pub fn load_report_power(path: &Path) -> Result<ActivityMap> {
    let name = path.display().to_string();
    let file =
        open_buf_tracked(path).with_context(|| format!("{name}: cannot read power report"))?;
    let mut map = read_report_power(file, &name)?;
    map.source_path = Some(Arc::from(path));
    Ok(map)
}

/// Parses `report_power` text; `name` labels errors. Power Group tables,
/// `Totals` rows and the design's own hierarchy row are never stored, and no
/// row is added to another: a hierarchy row keeps its own reported total. A
/// row whose total is `N/A` gets the sum of its internal, switching and
/// leakage power only when all three are given.
pub fn parse_report_power(src: &str, name: &str) -> Result<ActivityMap> {
    read_report_power(src.as_bytes(), name)
}

/// [`parse_report_power`] a line at a time, keeping only the two lines
/// before the current one: a rule under them opens a table when they are its
/// header, and the line that ends a table is read once more as any other.
fn read_report_power(mut r: impl BufRead, name: &str) -> Result<ActivityMap> {
    let mut units: Units = [None; 2];
    // internal, switching, leakage, total, total dynamic
    let mut sum = [None; 5];
    let mut cells = HashMap::new();
    let (mut found, mut derived) = (0, false);
    let mut table: Option<Table> = None;
    // Set by the rule closing a Group table: the unit of the `Total` row next.
    let mut group_summary_unit: Option<f64> = None;
    // The two lines above the current one, the nearer last.
    let (mut above, mut buf) = ([String::new(), String::new()], String::new());
    loop {
        buf.clear();
        let n =
            (r.read_line(&mut buf)).with_context(|| format!("{name}: cannot read power report"))?;
        if n == 0 {
            break;
        }
        let line = line_text(&buf);
        if let Some(unit) = group_summary_unit.take() {
            let mut toks = line.split_whitespace().peekable();
            if toks.next() == Some("Total") {
                for slot in &mut sum[..4] {
                    *slot = value(&mut toks).map(|(v, k)| v * k.unwrap_or(unit));
                }
                found += 1;
            }
        }
        if let Some(t) = &mut table {
            if !line.trim().is_empty() && !is_rule(line) {
                t.row(line, units, &mut cells, &mut found, &mut derived);
                above.rotate_left(1);
                std::mem::swap(&mut above[1], &mut buf);
                continue;
            }
            if let Rows::Groups(unit) = t.rows
                && is_rule(line)
            {
                group_summary_unit = Some(unit);
            }
            table = None;
        }
        if is_rule(line) {
            table = header(&above).map(Table::new);
        } else if let Some((label, rest)) = line.split_once('=') {
            let label = label
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_ascii_lowercase();
            let mut toks = rest.split_whitespace().peekable();
            if label.ends_with("power units") {
                let unit = value(&mut toks).and_then(|(v, k)| Some(v * k?));
                let dynamic = !label.contains("leakage");
                let leakage = !label.contains("dynamic");
                for (slot, on) in units.iter_mut().zip([dynamic, leakage]) {
                    if on && unit.is_some() {
                        *slot = unit;
                    }
                }
            }
            let slot = match label.as_str() {
                "cell internal power" | "internal power" => Some((0, Kind::Internal)),
                "net switching power" | "switching power" => Some((1, Kind::Switching)),
                "cell leakage power" | "leakage power" => Some((2, Kind::Leakage)),
                "total power" => Some((3, Kind::Total)),
                "total dynamic power" => Some((4, Kind::Total)),
                _ => None,
            };
            if let Some((at, kind)) = slot
                && let Some((v, k)) = value(&mut toks)
            {
                sum[at] = Some(v * k.or(kind.header(units)).unwrap_or(1.0));
                found += 1;
            }
        }
        above.rotate_left(1);
        std::mem::swap(&mut above[1], &mut buf);
    }
    if found == 0 {
        bail!("{name}: no power values found (not a report_power output?)");
    }
    let [internal_w, switching_w, leakage_w, total, total_dynamic] = sum;
    let dynamic = total_dynamic.or(internal_w.zip(switching_w).map(|(a, b)| a + b));
    let max_cell_power_w = cells.values().copied().fold(0.0, f64::max);
    // A reported total wins; the dynamic total is never added to it again.
    let total_w = total.or(dynamic.zip(leakage_w).map(|(d, l)| d + l));
    Ok(ActivityMap {
        source: Some(ActivitySource::ReportPower),
        cell_power_w: cells,
        derived_cell_totals: derived,
        summary: PowerSummary {
            internal_w,
            switching_w,
            leakage_w,
            total_w,
            total_derived: total.is_none() && total_w.is_some(),
        },
        max_cell_power_w,
        ..ActivityMap::default()
    })
}

/// A line read by `read_line` as `str::lines` gives it: without its `\n`
/// or `\r\n`.
fn line_text(buf: &str) -> &str {
    buf.strip_suffix('\n')
        .map_or(buf, |l| l.strip_suffix('\r').unwrap_or(l))
}

fn is_rule(line: &str) -> bool {
    let t = line.trim();
    t.len() >= 8 && t.bytes().all(|b| b == b'-')
}

/// A column: what it holds and the unit its header gives it.
#[derive(Debug, Clone, Copy)]
struct Col {
    kind: Kind,
    unit: Option<f64>,
}

/// Columns of the table whose header (one or two lines) ends at `above`'s
/// end; `None` when that is no power table or a Power Group one. The first
/// column holds hierarchy (indented, relative) names when it is `Hierarchy`,
/// and OpenSTA's power groups when it is `Group` over the four powers in one unit.
fn header(above: &[String; 2]) -> Option<(Vec<Col>, Rows)> {
    let lines: Vec<&str> = (above.iter().rev())
        .map(|l| line_text(l))
        .take_while(|l| !l.trim().is_empty() && !is_rule(l))
        .collect();
    if lines.is_empty() || lines.iter().any(|l| l.contains('=')) {
        return None;
    }
    let mut cols: Vec<Col> = Vec::new();
    let (mut hierarchy, mut group) = (false, false);
    for line in lines.iter().rev() {
        let mut rest = *line;
        if !line.starts_with(char::is_whitespace) {
            // The name column's label runs up to a wide gap.
            let end = line.find("  ").unwrap_or(line.len());
            let label = line[..end].trim().to_ascii_lowercase();
            if label.starts_with("power group") {
                return None;
            }
            hierarchy |= label == "hierarchy";
            group |= label == "group";
            rest = &line[end..];
        }
        let words: Vec<(&str, String)> = (rest.split_whitespace())
            .map(|t| t.trim_matches(|c| c == '(' || c == ')'))
            .map(|w| (w, w.to_ascii_lowercase()))
            .collect();
        // A line naming kinds adds columns; a line under it ("Power (uW)  Power")
        // only gives units, each to the column of the `Power` before it.
        let unit = |w: &str| UNITS.iter().find(|u| u.0 == w).map(|u| u.1);
        let kinds = (words.iter()).any(|w| unit(w.0).is_none() && Kind::of(&w.1).is_some());
        let (mut at, mut powers): (Option<usize>, usize) = (None, 0);
        for (w, lower) in &words {
            if let Some(k) = unit(w) {
                if let Some(c) = at.and_then(|i| cols.get_mut(i)) {
                    c.unit.get_or_insert(k);
                }
            } else if kinds {
                if let Some(kind) = Kind::of(lower) {
                    cols.push(Col { kind, unit: None });
                    at = Some(cols.len() - 1);
                }
            } else if lower == "power" {
                at = Some(powers);
                powers += 1;
            }
        }
    }
    let power = |k| {
        matches!(
            k,
            Kind::Internal | Kind::Switching | Kind::Leakage | Kind::Total
        )
    };
    let kinds: Vec<Kind> = cols.iter().map(|c| c.kind).collect();
    let rows = match cols.iter().find_map(|c| c.unit) {
        Some(unit)
            if group && kinds == [Kind::Internal, Kind::Switching, Kind::Leakage, Kind::Total] =>
        {
            Rows::Groups(unit)
        }
        _ if hierarchy => Rows::Hierarchy,
        _ => Rows::Cells,
    };
    cols.iter().any(|c| power(c.kind)).then_some((cols, rows))
}

/// A table being read, a row at a time, into `cells` keyed by `/`-joined
/// hierarchical name.
struct Table {
    cols: Vec<Col>,
    rows: Rows,
    /// Open hierarchy rows as (indent, length of `path` before its name), the
    /// design itself first.
    stack: Vec<(usize, usize)>,
    /// The names of `stack` past the design, joined with `/`.
    path: String,
    /// A long name alone on its line, with its indent, waiting for its values.
    wrapped: Option<(usize, String)>,
}

impl Table {
    fn new((cols, rows): (Vec<Col>, Rows)) -> Self {
        Self {
            cols,
            rows,
            stack: Vec::new(),
            path: String::new(),
            wrapped: None,
        }
    }

    /// One row: neither blank nor a rule. A power group is no cell.
    fn row(
        &mut self,
        line: &str,
        units: Units,
        cells: &mut HashMap<SmolStr, f64>,
        found: &mut usize,
        derived: &mut bool,
    ) {
        if let Rows::Groups(_) = self.rows {
            return;
        }
        let first = (line.split_whitespace()).position(|t| t == "N/A" || quantity(t).is_some());
        let lead = line.split_whitespace().next().unwrap_or_default();
        let indent = line.len() - line.trim_start().len();
        let wrapped;
        let (indent, name, rest) = match first {
            // A long name sits alone on its line, its values on the next.
            None => {
                self.wrapped = Some((indent, lead.to_owned()));
                return;
            }
            Some(0) => match self.wrapped.take() {
                Some(w) => {
                    wrapped = w;
                    (wrapped.0, wrapped.1.as_str(), 0)
                }
                None => return,
            },
            // Anything between the name and the values is its reference cell.
            Some(k) => (indent, lead, k),
        };
        if name.eq_ignore_ascii_case("totals") || name.eq_ignore_ascii_case("total") {
            return;
        }
        let mut toks = line.split_whitespace().skip(rest).peekable();
        // The first Total column, N/A or not, and the sum of the parts, whole
        // only when each of the three is given.
        let (mut own, mut parts, mut kinds, mut missing) = (None, 0.0, [false; 3], false);
        for c in &self.cols {
            let v = if toks.next_if_eq(&"N/A").is_some() {
                None
            } else {
                let Some((v, k)) = value(&mut toks) else {
                    break;
                };
                Some(v * k.or(c.unit).or(c.kind.header(units)).unwrap_or(1.0))
            };
            match c.kind {
                Kind::Total => own = own.or(Some(v)),
                Kind::Internal | Kind::Switching | Kind::Leakage => {
                    kinds[c.kind as usize] = true;
                    match v {
                        Some(v) => parts += v,
                        None => missing = true,
                    }
                }
                Kind::Other => {}
            }
        }
        let parts = (kinds == [true; 3] && !missing).then_some(parts);
        let total = own.flatten().or(parts);
        *found += usize::from(total.is_some());
        // A row without a total still opens its level of the hierarchy.
        let key = if self.rows == Rows::Hierarchy {
            while let Some(&(at, len)) = self.stack.last()
                && at >= indent
            {
                self.stack.pop();
                self.path.truncate(len);
            }
            let len = self.path.len();
            match self.stack.len() {
                // The design's own row: the total of everything below it.
                0 => {
                    self.stack.push((indent, len));
                    return;
                }
                1 => {}
                _ => self.path.push('/'),
            }
            self.path.push_str(name);
            self.stack.push((indent, len));
            hier_name(&self.path, '/')
        } else {
            hier_name(name, '/')
        };
        let Some(total) = total else { return };
        *derived |= own.flatten().is_none();
        cells.insert(key.into(), total);
    }
}

/// A number with its own unit suffix's scale, if any (`2.5uW` -> `(2.5, 1e-6)`).
fn quantity(t: &str) -> Option<(f64, Option<f64>)> {
    let finite = |s: &str| s.parse::<f64>().ok().filter(|v| v.is_finite());
    if let Some(v) = finite(t) {
        return Some((v, None));
    }
    UNITS
        .iter()
        .find_map(|&(u, k)| Some((finite(t.strip_suffix(u)?)?, Some(k))))
}

/// The next value of `toks` and its unit, taking a following unit token
/// (`2.5 uW`) too; a `%` is never a unit.
fn value<'a>(
    toks: &mut std::iter::Peekable<impl Iterator<Item = &'a str>>,
) -> Option<(f64, Option<f64>)> {
    let (v, k) = quantity(toks.next()?)?;
    if k.is_some() {
        return Some((v, k));
    }
    let unit = toks
        .peek()
        .and_then(|t| UNITS.iter().find(|u| u.0 == *t))
        .map(|u| u.1);
    if unit.is_some() {
        toks.next();
    }
    Some((v, unit))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The table cells as the whole-text reader found them before streaming:
    /// the header from the two lines above each rule, a table read to its
    /// blank or rule line, which is then read again.
    fn reference(src: &str) -> HashMap<SmolStr, f64> {
        let lines: Vec<&str> = src.lines().collect();
        let mut units: Units = [None; 2];
        let mut cells = HashMap::new();
        let mut i = 0;
        while i < lines.len() {
            let above = [2, 1].map(|k| i.checked_sub(k).map_or("", |k| lines[k]).to_owned());
            if is_rule(lines[i]) {
                if let Some(cols) = header(&above) {
                    i = table(&lines, i + 1, &cols, units, &mut cells);
                    continue;
                }
            } else if let Some((label, rest)) = lines[i].split_once('=') {
                let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
                let label = label.to_ascii_lowercase();
                if label.ends_with("power units") {
                    let unit = value(&mut rest.split_whitespace().peekable());
                    let unit = unit.and_then(|(v, k)| Some(v * k?));
                    let on = [!label.contains("leakage"), !label.contains("dynamic")];
                    for (slot, on) in units.iter_mut().zip(on) {
                        if on && unit.is_some() {
                            *slot = unit;
                        }
                    }
                }
            }
            i += 1;
        }
        cells
    }

    fn table(
        lines: &[&str],
        start: usize,
        (cols, rows): &(Vec<Col>, Rows),
        units: Units,
        cells: &mut HashMap<SmolStr, f64>,
    ) -> usize {
        let mut stack: Vec<(usize, &str)> = Vec::new();
        let mut wrapped: Option<(usize, &str)> = None;
        let mut i = start;
        while let Some(line) = lines.get(i).filter(|l| !l.trim().is_empty() && !is_rule(l)) {
            i += 1;
            if let Rows::Groups(_) = rows {
                continue;
            }
            let toks: Vec<&str> = line.split_whitespace().collect();
            let first = (toks.iter()).position(|t| *t == "N/A" || quantity(t).is_some());
            let indent = line.len() - line.trim_start().len();
            let (indent, name, rest) = match first {
                None => {
                    wrapped = Some((indent, toks[0]));
                    continue;
                }
                Some(0) => match wrapped.take() {
                    Some((indent, name)) => (indent, name, &toks[..]),
                    None => continue,
                },
                Some(k) => (indent, toks[0], &toks[k..]),
            };
            if name.eq_ignore_ascii_case("totals") || name.eq_ignore_ascii_case("total") {
                continue;
            }
            let mut toks = rest.iter().copied().peekable();
            let mut vals = Vec::new();
            for c in cols {
                if toks.next_if_eq(&"N/A").is_some() {
                    vals.push((c.kind, None));
                    continue;
                }
                let Some((v, k)) = value(&mut toks) else {
                    break;
                };
                let k = k.or(c.unit).or(c.kind.header(units)).unwrap_or(1.0);
                vals.push((c.kind, Some(v * k)));
            }
            let own = |want: Kind| vals.iter().find(|v| v.0 == want).and_then(|v| v.1);
            let has = |want: Kind| vals.iter().any(|v| v.0 == want);
            let parts = (has(Kind::Internal) && has(Kind::Switching) && has(Kind::Leakage))
                .then(|| {
                    (vals.iter())
                        .filter(|v| matches!(v.0, Kind::Internal | Kind::Switching | Kind::Leakage))
                        .map(|v| v.1)
                        .sum::<Option<f64>>()
                })
                .flatten();
            let total = own(Kind::Total).or(parts);
            let key = if *rows == Rows::Hierarchy {
                while stack.last().is_some_and(|s| s.0 >= indent) {
                    stack.pop();
                }
                stack.push((indent, name));
                if stack.len() == 1 {
                    continue;
                }
                let path: Vec<&str> = stack[1..].iter().map(|s| s.1).collect();
                hier_name(&path.join("/"), '/')
            } else {
                hier_name(name, '/')
            };
            let Some(total) = total else { continue };
            cells.insert(key.into(), total);
        }
        i
    }

    #[test]
    fn streamed_tables_match_the_whole_text_reader() {
        let pieces = [
            "                Internal  Switching  Total",
            "Cell            Power     Power      Power",
            "                Leakage   Total",
            "                Int       Switch     Leak      Total",
            "                Internal  Switching  Leakage",
            "Hierarchy       Power     Power      Power     Power (uW)",
            "Power Group     Internal  Total",
            "--------------------------------",
            "  ---------",
            "",
            "   ",
            "top             3.0       1.0        4.0      8.0",
            "u1              1.0       2.0        3.0",
            "  u2            0.5       N/A        1.5      2.0",
            "    u3          N/A       N/A        N/A",
            "  u4 (REF)      2.5uW     1.0 mW     7",
            "u_a_rather_long_wrapped_name (AND2_X1)",
            "                0.25      0.75       1.00 mW",
            "Totals          1         2          3",
            "Total Power = 1.0",
            "  Dynamic Power Units = 1mW",
            "Leakage Power Units = 1nW",
            "Power Units = 1uW",
        ];
        let mut x = 5u32;
        let mut next = |n: usize| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 8) as usize % n
        };
        let mut tables = 0;
        for case in 0..4000 {
            let len = next(16);
            let lines: Vec<&str> = (0..len).map(|_| pieces[next(pieces.len())]).collect();
            let eol = ["\n", "\r\n"][case % 2];
            let mut src = lines.join(eol);
            if case % 3 == 0 {
                src.push_str(eol);
            }
            let want = reference(&src);
            tables += usize::from(!want.is_empty());
            let got = parse_report_power(&src, "t").map(|m| m.cell_power_w);
            assert_eq!(got.unwrap_or_default(), want, "{src:?}");
        }
        assert!(tables > 100, "{tables}");
    }
}
