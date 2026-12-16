//! Synopsys `report_power` text (Design Compiler, PrimeTime PX, Fusion /
//! ICC2): the design summary and the per-cell / per-hierarchy totals of its
//! tables, all in watts.
//!
//! A value's unit is, in order: its own suffix (`2.5 uW`), its column's unit,
//! the report's `Dynamic` / `Leakage Power Units` header for that kind of
//! power, else watts (PrimeTime PX prints bare watts).

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result, bail};
use smol_str::SmolStr;

use super::{ActivityMap, ActivitySource, PowerSummary};
use sililand_core::name::hier_name;

const UNITS: [(&str, f64); 5] = [
    ("pW", 1e-12),
    ("nW", 1e-9),
    ("uW", 1e-6),
    ("mW", 1e-3),
    ("W", 1.0),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Internal,
    Switching,
    Leakage,
    Total,
    Other,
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
    let src = sililand_core::io::read_to_string_maybe_gz(path)
        .with_context(|| format!("{}: cannot read power report", path.display()))?;
    parse_report_power(&src, &path.display().to_string())
}

/// Parses `report_power` text; `name` labels errors. Power Group tables,
/// `Totals` rows and the design's own hierarchy row are never stored, and no
/// row is added to another: a hierarchy row keeps its own reported total.
pub fn parse_report_power(src: &str, name: &str) -> Result<ActivityMap> {
    let lines: Vec<&str> = src.lines().collect();
    let mut units: Units = [None; 2];
    // internal, switching, leakage, total, total dynamic
    let mut sum = [None; 5];
    let mut cells = HashMap::new();
    let mut found = 0;
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if is_rule(line) {
            if let Some(cols) = header(&lines[..i]) {
                i = table(&lines, i + 1, &cols, units, &mut cells, &mut found);
                continue;
            }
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
        i += 1;
    }
    if found == 0 {
        bail!("{name}: no power values found (not a report_power output?)");
    }
    let [internal_w, switching_w, leakage_w, total, total_dynamic] = sum;
    let dynamic = total_dynamic.or(internal_w.zip(switching_w).map(|(a, b)| a + b));
    let max_cell_power_w = cells.values().copied().fold(0.0, f64::max);
    Ok(ActivityMap {
        source: Some(ActivitySource::ReportPower),
        cell_power_w: cells,
        summary: PowerSummary {
            internal_w,
            switching_w,
            leakage_w,
            // A reported total wins; the dynamic total is never added to it again.
            total_w: total.or(dynamic.zip(leakage_w).map(|(d, l)| d + l)),
        },
        max_cell_power_w,
        ..ActivityMap::default()
    })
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
/// column holds hierarchy (indented, relative) names when it is `Hierarchy`.
fn header(above: &[&str]) -> Option<(Vec<Col>, bool)> {
    let lines: Vec<&str> = (above.iter().rev())
        .take(2)
        .take_while(|l| !l.trim().is_empty() && !is_rule(l))
        .copied()
        .collect();
    if lines.is_empty() || lines.iter().any(|l| l.contains('=')) {
        return None;
    }
    let mut cols: Vec<Col> = Vec::new();
    let mut hierarchy = false;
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
    cols.iter()
        .any(|c| power(c.kind))
        .then_some((cols, hierarchy))
}

/// Reads table rows from `lines[start..]` up to a blank line or rule into
/// `cells`, keyed by `/`-joined hierarchical name; returns where it stopped.
fn table(
    lines: &[&str],
    start: usize,
    (cols, hierarchy): &(Vec<Col>, bool),
    units: Units,
    cells: &mut HashMap<SmolStr, f64>,
    found: &mut usize,
) -> usize {
    // Open hierarchy rows (indent, name), the design itself first.
    let mut stack: Vec<(usize, &str)> = Vec::new();
    let mut wrapped: Option<(usize, &str)> = None;
    let mut i = start;
    while let Some(line) = lines.get(i).filter(|l| !l.trim().is_empty() && !is_rule(l)) {
        i += 1;
        let toks: Vec<&str> = line.split_whitespace().collect();
        let first = toks
            .iter()
            .position(|t| *t == "N/A" || quantity(t).is_some());
        let indent = line.len() - line.trim_start().len();
        let (indent, name, rest) = match first {
            // A long name sits alone on its line, its values on the next.
            None => {
                wrapped = Some((indent, toks[0]));
                continue;
            }
            Some(0) => match wrapped.take() {
                Some((indent, name)) => (indent, name, &toks[..]),
                None => continue,
            },
            // Anything between the name and the values is its reference cell.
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
        let parts = (vals.iter())
            .filter(|v| matches!(v.0, Kind::Internal | Kind::Switching | Kind::Leakage))
            .filter_map(|v| v.1)
            .reduce(|a, b| a + b);
        let Some(total) = own(Kind::Total).or(parts) else {
            continue;
        };
        *found += 1;
        let key = if *hierarchy {
            while stack.last().is_some_and(|s| s.0 >= indent) {
                stack.pop();
            }
            stack.push((indent, name));
            if stack.len() == 1 {
                // The design's own row: the total of everything below it.
                continue;
            }
            let path: Vec<&str> = stack[1..].iter().map(|s| s.1).collect();
            hier_name(&path.join("/"), '/')
        } else {
            hier_name(name, '/')
        };
        cells.insert(key.into(), total);
    }
    i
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
