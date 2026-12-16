//! ASCII DRC violation report model (Calibre RVE-compatible ASCII subset and
//! learning rule-box text) and `LayerId::DRC_MARKERS` scene overlay.

use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use foldhash::{HashMap, HashMapExt};
use smol_str::SmolStr;

use crate::{chip_aabb_to_world, chip_to_world};
use sililand_scene::{Aabb, Anchor, Layer, LayerId, Point, Primitive, Rgba, Scene, SceneItem};

#[derive(Debug, Clone, PartialEq)]
pub enum DrcGeom {
    /// Axis-aligned rectangle in chip coordinates (`+Y` up, μm).
    Box(Aabb),
    /// Polygon vertices in chip coordinates (`+Y` up, μm).
    Polygon(Vec<Point>),
    /// Independent edge segments in chip coordinates (`+Y` up, μm).
    Edges(Vec<(Point, Point)>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct DrcViolation {
    pub rule_idx: usize,
    pub geom: DrcGeom,
    /// Bounding box in chip coordinates (`+Y` up, μm).
    pub bbox_um: Aabb,
}

impl DrcViolation {
    /// Bounding box converted once into screen-world coordinates (`world_y = -chip_y`).
    pub fn world_bbox(&self) -> Aabb {
        chip_aabb_to_world(self.bbox_um)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DrcRule {
    pub name: SmolStr,
    pub description: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DrcReport {
    pub cell_name: SmolStr,
    pub rules: Vec<DrcRule>,
    pub violations: Vec<DrcViolation>,
}

impl DrcReport {
    pub fn rule(&self, violation: &DrcViolation) -> Option<&DrcRule> {
        self.rules.get(violation.rule_idx)
    }

    /// Appends DRC markers directly onto `scene` on `LayerId::DRC_MARKERS`
    /// (bypassing `SHAPE_LOD_CELLS` and preserving `scene.bounds`).
    ///
    /// - `view_world == Some(area)` filters to violations intersecting `area` (TUI viewport);
    ///   `None` includes every violation (SVG export).
    /// - All emitted items carry `design_ref: None` so underlying selection stays intact.
    pub fn append_to_scene(
        &self,
        scene: &mut Scene,
        view_world: Option<Aabb>,
        selected: Option<usize>,
    ) {
        let z_order = 1000i32.max(scene.max_base_z().saturating_add(40));
        let drc_layer = Layer {
            id: LayerId::DRC_MARKERS,
            name: SmolStr::new_static("DRC"),
            z_order,
            visible: true,
            color: Rgba::rgb(255, 64, 128),
            opacity: 255,
        };
        if let Some(existing) = scene
            .layers
            .iter_mut()
            .find(|l| l.id == LayerId::DRC_MARKERS)
        {
            *existing = drc_layer;
        } else {
            scene.layers.push(drc_layer);
        }

        for (idx, v) in self.violations.iter().enumerate() {
            let wb = v.world_bbox();
            if let Some(view) = view_world
                && !wb.intersects(view)
            {
                continue;
            }
            let is_sel = selected == Some(idx);
            let stroke = if is_sel {
                Rgba::rgb(255, 240, 80)
            } else {
                Rgba::rgb(255, 64, 128)
            };
            let fill = Some(stroke.with_opacity(if is_sel { 96 } else { 64 }));
            match &v.geom {
                DrcGeom::Box(b) => {
                    let r = chip_aabb_to_world(*b);
                    scene.items.push(SceneItem {
                        layer: LayerId::DRC_MARKERS,
                        primitive: Primitive::Rect {
                            min: Point::new(r.min_x, r.min_y),
                            max: Point::new(r.max_x, r.max_y),
                            stroke,
                            fill,
                            double_border: is_sel,
                        },
                        design_ref: None,
                    });
                }
                DrcGeom::Polygon(pts) => scene.items.push(SceneItem {
                    layer: LayerId::DRC_MARKERS,
                    primitive: Primitive::Polygon {
                        points: pts.iter().map(|&p| chip_to_world(p)).collect(),
                        stroke,
                        fill,
                    },
                    design_ref: None,
                }),
                DrcGeom::Edges(edges) => {
                    for &(a, b) in edges {
                        scene.items.push(SceneItem {
                            layer: LayerId::DRC_MARKERS,
                            primitive: Primitive::Polyline {
                                points: vec![chip_to_world(a), chip_to_world(b)],
                                stroke,
                                is_bus: is_sel,
                            },
                            design_ref: None,
                        });
                    }
                }
            }
            if is_sel {
                let rule_name = self.rule(v).map_or("DRC", |r| r.name.as_str());
                scene.items.push(SceneItem {
                    layer: LayerId::DRC_MARKERS,
                    primitive: Primitive::Label {
                        pos: Point::new(wb.min_x, wb.min_y),
                        text: SmolStr::new(format!("#{} {rule_name}", idx + 1)),
                        color: stroke,
                        anchor: Anchor::Left,
                    },
                    design_ref: None,
                });
            }
        }
    }
}

/// Parses an ASCII DRC report, choosing the format once from the first line
/// that is neither blank nor a `#` / `//` comment:
///
/// - **Learning rule-box text** when it starts with `UNITS`, `PRECISION`,
///   `RULE`, `BOX`, `EDGE` or `POLYGON` (any case), or is a KLayout-style
///   value such as `box: (x0,y0;x1,y1)`.
/// - **Calibre RVE-compatible ASCII subset** when it is `<cell> <precision>`.
///
/// Blank input is a clean report. A malformed line fails as `line <n>: <reason>`
/// without trying the other format.
pub fn parse_drc(text: &str) -> Result<DrcReport> {
    parse(text, "line ")
}

/// Reads and parses an ASCII DRC report file; errors read `<path>:<line>: <reason>`.
pub fn load_drc(path: &Path) -> Result<DrcReport> {
    let text = sililand_core::io::read_to_string_maybe_gz(path)
        .with_context(|| format!("failed to read DRC report {}", path.display()))?;
    parse(&text, &format!("{}:", path.display()))
}

fn parse(text: &str, at: &str) -> Result<DrcReport> {
    let mut src = Src {
        lines: text.lines().enumerate(),
        at,
        n: 0,
    };
    let Some(first) = src.data() else {
        return Ok(DrcReport::default());
    };
    if keyword(first).is_some() || value_style(first).is_some() {
        return rule_box(&mut src, first);
    }
    let toks: Vec<&str> = first.split_whitespace().collect();
    if let [cell, precision] = toks[..]
        && let Ok(p) = precision.parse::<f64>()
    {
        if p > 0.0 && p.is_finite() {
            return rve(&mut src, cell, p);
        }
        bail!(src.err(format!(
            "RVE precision must be a positive finite number, got `{precision}`"
        )));
    }
    bail!(src.err("expected a `<cell> <precision>` Calibre RVE header or a rule-box statement"))
}

/// Report lines with 1-based numbers; errors read `<at><line>: <reason>`.
struct Src<'a> {
    lines: std::iter::Enumerate<std::str::Lines<'a>>,
    at: &'a str,
    n: usize,
}

impl<'a> Src<'a> {
    /// The next physical line, trimmed, blank or not.
    fn raw(&mut self) -> Option<&'a str> {
        let (i, line) = self.lines.next()?;
        self.n = i + 1;
        Some(line.trim())
    }

    /// The next line that is neither blank nor a `#` / `//` comment.
    fn data(&mut self) -> Option<&'a str> {
        while let Some(line) = self.raw() {
            if !(line.is_empty() || line.starts_with('#') || line.starts_with("//")) {
                return Some(line);
            }
        }
        None
    }

    /// The next RVE result line, skipping `PV` properties and applying
    /// `CN <cell> [c] [<m11> <m21> <m12> <m22> <dx> <dy>]` on the way (column-major
    /// order, matching Calibre RVE / KLayout `rdbRVEReader.cc`): with `c`
    /// the following coordinates are in that cell and the matrix maps them
    /// into the top cell; without it they are top-cell coordinates already.
    fn entry(&mut self, cn: &mut [f64; 6]) -> Result<Option<&'a str>> {
        while let Some(line) = self.data() {
            match line.split_whitespace().next() {
                Some("PV") => {}
                Some("CN") => {
                    let t: Vec<&str> = line.split_whitespace().collect();
                    let cell_space = t.get(2).is_some_and(|f| f.eq_ignore_ascii_case("c"));
                    let m = &t[(2 + usize::from(cell_space)).min(t.len())..];
                    *cn = TOP;
                    if !m.is_empty() {
                        let mut v = Vec::new();
                        self.nums(m, 6, &mut v)?;
                        if cell_space {
                            *cn = std::array::from_fn(|i| v[i]);
                        }
                    }
                }
                _ => return Ok(Some(line)),
            }
        }
        Ok(None)
    }

    /// `toks` as exactly `n` finite numbers, in `out`.
    fn nums(&self, toks: &[&str], n: usize, out: &mut Vec<f64>) -> Result<()> {
        out.clear();
        out.extend(
            toks.iter()
                .map_while(|t| t.parse().ok().filter(|v: &f64| v.is_finite())),
        );
        if out.len() != n || toks.len() != n {
            bail!(self.err(format!("expected {n} numbers, found `{}`", toks.join(" "))));
        }
        Ok(())
    }

    fn err(&self, msg: impl std::fmt::Display) -> anyhow::Error {
        self.err_at(self.n, msg)
    }

    fn err_at(&self, line: usize, msg: impl std::fmt::Display) -> anyhow::Error {
        anyhow!("{}{line}: {msg}", self.at)
    }
}

/// The identity `CN` transform `[m11, m21, m12, m22, dx, dy]`.
const TOP: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// Calibre RVE-compatible ASCII subset after the `<cell> <precision>` header:
/// per rule `<name>`, `<count> <orig_count> <comment_lines> [...]`, exactly
/// `<comment_lines>` description lines, then `<count>` `p` / `e` results.
fn rve(src: &mut Src, cell: &str, precision: f64) -> Result<DrcReport> {
    // Calibre RVE writes the 2x2 matrix column-major (`m11 m21 m12 m22 dx dy`):
    // x' = (m11 x + m12 y + dx) / precision, y' = (m21 x + m22 y + dy) / precision
    let top = |m: [f64; 6], x: f64, y: f64| {
        let [m11, m21, m12, m22, dx, dy] = m;
        Point::new(
            (m11 * x + m12 * y + dx) / precision,
            (m21 * x + m22 * y + dy) / precision,
        )
    };
    let mut report = DrcReport {
        cell_name: cell.into(),
        ..DrcReport::default()
    };
    // The tokens and numbers of one line, reused by the next.
    let (mut toks, mut vals): (Vec<&str>, Vec<f64>) = (Vec::new(), Vec::new());
    while let Some(name) = src.data() {
        let missing =
            || format!("rule `{name}` has no `<count> <orig_count> <comment_lines>` line");
        let head = src.data().ok_or_else(|| src.err(missing()))?;
        let counts: Vec<usize> = head
            .split_whitespace()
            .take(3)
            .map_while(|t| t.parse().ok())
            .collect();
        let [count, _, comments] = counts[..] else {
            bail!(src.err(format!("{}, found `{head}`", missing())));
        };
        let mut description = Vec::new();
        for _ in 0..comments {
            let ends = || format!("rule `{name}` ends inside its {comments} description lines");
            let line = src.raw().ok_or_else(|| src.err(ends()))?;
            if !line.is_empty() {
                description.push(line);
            }
        }
        let rule_idx = report.rules.len();
        report.rules.push(DrcRule {
            name: name.into(),
            description: description.join("\n"),
        });
        // The count is the file's word: room for it is only asked for, and at most 65,536.
        let _ = report.violations.try_reserve(count.min(65_536));
        let mut cn = TOP;
        for k in 0..count {
            let ends = || format!("rule `{name}` ends after {k} of {count} results");
            let item = src.entry(&mut cn)?.ok_or_else(|| src.err(ends()))?;
            let at = src.n;
            toks.clear();
            toks.extend(item.split_whitespace());
            let edges = toks[0].eq_ignore_ascii_case("e");
            let kind = edges || toks[0].eq_ignore_ascii_case("p");
            let n = toks.get(2).and_then(|n| n.parse::<usize>().ok());
            let Some(n) = n.filter(|&n| kind && n >= if edges { 1 } else { 3 }) else {
                bail!(src.err(format!(
                    "expected `p <idx> <vertices>` (3 or more) or `e <idx> <edges>` in rule `{name}`, found `{item}`"
                )));
            };
            let (per, what) = if edges { (4, "edges") } else { (2, "vertices") };
            let mut pts = Vec::new();
            let _ = pts.try_reserve(n.min(65_536) * per / 2);
            for k in 0..n {
                let ends = || format!("`{item}` ends after {k} of {n} {what}");
                let line = src.entry(&mut cn)?.ok_or_else(|| src.err_at(at, ends()))?;
                toks.clear();
                toks.extend(line.split_whitespace());
                src.nums(&toks, per, &mut vals)?;
                for c in vals.chunks(2) {
                    pts.push(top(cn, c[0], c[1]));
                }
            }
            let bbox_um = bbox(&pts);
            let geom = if edges {
                DrcGeom::Edges(pts.chunks(2).map(|e| (e[0], e[1])).collect())
            } else {
                polygon(pts)
            };
            report.violations.push(DrcViolation {
                rule_idx,
                geom,
                bbox_um,
            });
        }
    }
    Ok(report)
}

/// Learning rule-box text: `UNITS` / `PRECISION <n>` (raw coordinates are
/// divided by it, default `1.0` = μm), `RULE <name> [: <desc>]`,
/// `BOX x0 y0 x1 y1 [rule]`, `EDGE x1 y1 x2 y2 [rule]`,
/// `POLYGON x0 y0 x1 y1 x2 y2 ... [rule]`, and KLayout-style values
/// `box: (x0,y0;x1,y1)`, `edge: (x1,y1;x2,y2)`, `polygon: (x,y;...)` and
/// `<rule>: (x0,y0;x1,y1)`.
fn rule_box(src: &mut Src, first: &str) -> Result<DrcReport> {
    let mut report = DrcReport::default();
    // Rules by name, so a name looks its rule up once.
    let mut rules = HashMap::new();
    let mut vals = Vec::new();
    let (mut scale, mut active) = (1.0, None);
    let mut next = Some(first);
    while let Some(line) = next.take().or_else(|| src.data()) {
        let (kind, toks, rule): (&str, Vec<&str>, _) = match (keyword(line), value_style(line)) {
            (Some((kw @ ("UNITS" | "PRECISION"), rest)), _) => {
                let bad = || format!("{kw} must be a positive finite number, got `{rest}`");
                let s = rest
                    .parse::<f64>()
                    .ok()
                    .filter(|s| *s > 0.0 && s.is_finite());
                scale = s.ok_or_else(|| src.err(bad()))?;
                continue;
            }
            (Some(("RULE", rest)), _) => {
                let (name, desc) = rest.split_once(':').unwrap_or((rest, ""));
                let idx = rule_index(&mut report.rules, &mut rules, name.trim());
                if !desc.trim().is_empty() {
                    report.rules[idx].description = desc.trim().into();
                }
                active = Some(idx);
                continue;
            }
            (Some((kw, rest)), _) => {
                let mut toks: Vec<&str> = rest.split_whitespace().collect();
                let rule = if toks.len() % 2 == 1 {
                    toks.pop()
                } else {
                    None
                };
                (kw, toks, rule)
            }
            (None, Some((key, inner))) => {
                let Some(inner) = inner.strip_suffix(')') else {
                    bail!(src.err(format!("expected `{key}: (x0,y0;x1,y1)`, found `{line}`")));
                };
                let toks = inner.split([',', ';']).map(str::trim).collect();
                let kind = ["BOX", "EDGE", "POLYGON"]
                    .into_iter()
                    .find(|k| key.eq_ignore_ascii_case(k));
                (kind.unwrap_or("BOX"), toks, kind.is_none().then_some(key))
            }
            (None, None) => bail!(src.err(
                "expected a rule-box statement (RULE, BOX, EDGE, POLYGON, UNITS, PRECISION) \
                 or `<key>: (x0,y0;x1,y1)`"
            )),
        };
        let n = match kind {
            "POLYGON" if toks.len() < 6 || toks.len() % 2 == 1 => {
                bail!(src.err(format!(
                    "POLYGON needs at least 3 `x y` vertices, found `{line}`"
                )))
            }
            "POLYGON" => toks.len(),
            _ => 4,
        };
        src.nums(&toks, n, &mut vals)?;
        let pts: Vec<Point> = (vals.chunks(2))
            .map(|c| Point::new(c[0] / scale, c[1] / scale))
            .collect();
        let rule_idx = match rule {
            Some(name) => rule_index(&mut report.rules, &mut rules, name),
            None => active.ok_or_else(|| {
                src.err("no rule for this violation: add `RULE <name>` first or name it after the coordinates")
            })?,
        };
        let bbox_um = bbox(&pts);
        let geom = match kind {
            "BOX" => DrcGeom::Box(bbox_um),
            "EDGE" => DrcGeom::Edges(vec![(pts[0], pts[1])]),
            _ => polygon(pts),
        };
        report.violations.push(DrcViolation {
            rule_idx,
            geom,
            bbox_um,
        });
    }
    Ok(report)
}

/// A rule-box keyword followed by whitespace, upper-cased, and the rest of the line.
fn keyword(line: &str) -> Option<(&'static str, &str)> {
    let (word, rest) = line.split_once(char::is_whitespace)?;
    let kw = ["UNITS", "PRECISION", "RULE", "BOX", "EDGE", "POLYGON"]
        .into_iter()
        .find(|k| word.eq_ignore_ascii_case(k))?;
    Some((kw, rest.trim()))
}

/// `<key>: (...` as the key and the text after `(`.
fn value_style(line: &str) -> Option<(&str, &str)> {
    let (key, val) = line.split_once(':')?;
    let key = key.trim();
    let inner = val.trim().strip_prefix('(')?;
    (!key.is_empty() && !key.contains(char::is_whitespace)).then_some((key, inner))
}

/// The rule named `name`, added to `rules` and `index` when new.
fn rule_index(rules: &mut Vec<DrcRule>, index: &mut HashMap<SmolStr, usize>, name: &str) -> usize {
    if let Some(&i) = index.get(name) {
        return i;
    }
    let name = SmolStr::new(name);
    index.insert(name.clone(), rules.len());
    rules.push(DrcRule {
        name,
        description: String::new(),
    });
    rules.len() - 1
}

/// `pts` as a box when they are the corners of an axis-aligned rectangle
/// (optionally closed by repeating the first), else as a polygon.
fn polygon(pts: Vec<Point>) -> DrcGeom {
    let open = match &pts[..] {
        [a, .., z] if pts.len() == 5 && a == z => &pts[..4],
        p => p,
    };
    if let &[a, b, c, d] = open {
        let hv = a.y == b.y && b.x == c.x && c.y == d.y && d.x == a.x;
        let vh = a.x == b.x && b.y == c.y && c.x == d.x && d.y == a.y;
        if (hv || vh) && a.x != c.x && a.y != c.y {
            return DrcGeom::Box(bbox(open));
        }
    }
    DrcGeom::Polygon(pts)
}

fn bbox(pts: &[Point]) -> Aabb {
    let first = Aabb::from_point(pts[0]);
    pts.iter().fold(first, |b, &p| b.union(Aabb::from_point(p)))
}
