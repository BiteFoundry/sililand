//! ASCII DRC violation report model (Calibre RVE-compatible ASCII subset and
//! learning rule-box text) and `LayerId::DRC_MARKERS` scene overlay.

use std::io::BufRead;
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use foldhash::{HashMap, HashMapExt};
use smol_str::SmolStr;

use crate::{FlatBvh, REF_TREE_MIN, chip_aabb_to_world, chip_to_world, world_aabb_to_chip};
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
        let all = 0..self.violations.len();
        self.append_items(scene, all.filter(|&i| self.meets(i, view_world)), selected);
    }

    /// Whether violation `i` meets `view_world`; every one meets `None`.
    fn meets(&self, i: usize, view_world: Option<Aabb>) -> bool {
        view_world.is_none_or(|view| self.violations[i].world_bbox().intersects(view))
    }

    /// The DRC layer, and the markers of the violations at `items`.
    fn append_items(
        &self,
        scene: &mut Scene,
        items: impl IntoIterator<Item = usize>,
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

        for idx in items {
            let v = &self.violations[idx];
            let wb = v.world_bbox();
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

/// The violations of one [`DrcReport`] by area, built once beside it, so a
/// viewport visits only the violations near it once there are more than
/// `REF_TREE_MIN`. Build it again whenever the report changes.
#[derive(Debug, Clone, Default)]
pub struct DrcIndex {
    /// Empty up to `REF_TREE_MIN` violations, which are tested one by one.
    tree: FlatBvh,
    root: u32,
}

impl DrcIndex {
    pub fn new(report: &DrcReport) -> Self {
        let mut index = Self::default();
        let n = report.violations.len();
        if n > REF_TREE_MIN
            && let Ok(n) = u32::try_from(n)
        {
            let boxes: Vec<Aabb> = report.violations.iter().map(|v| v.bbox_um).collect();
            index.root = index.tree.add_tree(0..n, &boxes);
        }
        index
    }

    /// Positions of the violations of `report` meeting `view_world`, in
    /// order; all of them for `None`.
    pub fn visible(&self, report: &DrcReport, view_world: Option<Aabb>) -> Vec<usize> {
        let meets = |&i: &usize| report.meets(i, view_world);
        let Some(view) = view_world.filter(|_| !self.tree.is_empty()) else {
            return (0..report.violations.len()).filter(meets).collect();
        };
        let mut hits = Vec::new();
        let chip = world_aabb_to_chip(view);
        (self.tree).query(self.root, chip, &|_| true, &mut |i| hits.push(i as usize));
        // The tree's boxes are rounded outward: each hit is tested again.
        hits.sort_unstable();
        hits.retain(meets);
        hits
    }

    /// [`DrcReport::append_to_scene`] for the `report` this index was built from.
    pub fn append_to_scene(
        &self,
        report: &DrcReport,
        scene: &mut Scene,
        view_world: Option<Aabb>,
        selected: Option<usize>,
    ) {
        report.append_items(scene, self.visible(report, view_world), selected);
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
    parse(text.as_bytes(), "line ", "")
}

/// Reads and parses an ASCII DRC report file a line at a time; errors read
/// `<path>:<line>: <reason>`.
pub fn load_drc(path: &Path) -> Result<DrcReport> {
    let file = path.display().to_string();
    let src = sililand_core::io::open_buf_tracked(path)
        .with_context(|| format!("failed to read DRC report {file}"))?;
    parse(src, &format!("{file}:"), &file)
}

fn parse(r: impl BufRead, at: &str, file: &str) -> Result<DrcReport> {
    let mut src = Src {
        r,
        buf: String::new(),
        at,
        file,
        n: 0,
    };
    if !src.data()? {
        return Ok(DrcReport::default());
    }
    let first = src.line();
    if keyword(first).is_some() || value_style(first).is_some() {
        return rule_box(&mut src);
    }
    let mut toks = first.split_whitespace();
    if let (Some(cell), Some(precision), None) = (toks.next(), toks.next(), toks.next())
        && let Ok(p) = precision.parse::<f64>()
    {
        if p > 0.0 && p.is_finite() {
            let cell = SmolStr::new(cell);
            return rve(&mut src, cell, p);
        }
        bail!(src.err(format!(
            "RVE precision must be a positive finite number, got `{precision}`"
        )));
    }
    bail!(src.err("expected a `<cell> <precision>` Calibre RVE header or a rule-box statement"))
}

/// Report lines read one at a time with 1-based numbers; errors read
/// `<at><line>: <reason>`.
struct Src<'a, R> {
    r: R,
    /// The line last read, as read.
    buf: String,
    at: &'a str,
    /// The report's path, for read errors.
    file: &'a str,
    n: usize,
}

impl<R: BufRead> Src<'_, R> {
    /// Reads the next physical line, blank or not; false at the end.
    fn raw(&mut self) -> Result<bool> {
        self.buf.clear();
        let read = (self.r.read_line(&mut self.buf))
            .with_context(|| format!("failed to read DRC report {}", self.file))?;
        self.n += usize::from(read > 0);
        Ok(read > 0)
    }

    /// The line last read, trimmed.
    fn line(&self) -> &str {
        self.buf.trim()
    }

    /// Reads on to the next line that is neither blank nor a `#` / `//` comment.
    fn data(&mut self) -> Result<bool> {
        while self.raw()? {
            let line = self.line();
            if !(line.is_empty() || line.starts_with('#') || line.starts_with("//")) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Reads on to the next RVE result line, skipping `PV` properties and applying
    /// `CN <cell> [c] [<m11> <m21> <m12> <m22> <dx> <dy>]` on the way (column-major
    /// order, matching Calibre RVE / KLayout `rdbRVEReader.cc`): with `c`
    /// the following coordinates are in that cell and the matrix maps them
    /// into the top cell; without it they are top-cell coordinates already.
    fn entry(&mut self, cn: &mut [f64; 6], vals: &mut Vec<f64>) -> Result<bool> {
        while self.data()? {
            let mut t = self.line().split_whitespace();
            match t.next() {
                Some("PV") => {}
                Some("CN") => {
                    let cell_space = t
                        .clone()
                        .nth(1)
                        .is_some_and(|f| f.eq_ignore_ascii_case("c"));
                    let m = t.skip(1 + usize::from(cell_space));
                    *cn = TOP;
                    if m.clone().next().is_some() {
                        self.nums(m, 6, vals)?;
                        if cell_space {
                            *cn = std::array::from_fn(|i| vals[i]);
                        }
                    }
                }
                _ => return Ok(true),
            }
        }
        Ok(false)
    }

    /// `toks` as exactly `n` finite numbers, in `out`.
    fn nums<'t>(
        &self,
        toks: impl Iterator<Item = &'t str> + Clone,
        n: usize,
        out: &mut Vec<f64>,
    ) -> Result<()> {
        out.clear();
        out.extend((toks.clone()).map_while(|t| t.parse().ok().filter(|v: &f64| v.is_finite())));
        if out.len() != n || toks.clone().count() != n {
            let found: Vec<&str> = toks.collect();
            bail!(self.err(format!("expected {n} numbers, found `{}`", found.join(" "))));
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
fn rve<R: BufRead>(src: &mut Src<R>, cell: SmolStr, precision: f64) -> Result<DrcReport> {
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
        cell_name: cell,
        ..DrcReport::default()
    };
    // The numbers, points and result line of one violation, reused by the next.
    let (mut vals, mut pts, mut item) = (Vec::new(), Vec::new(), String::new());
    while src.data()? {
        let name = SmolStr::new(src.line());
        let missing =
            || format!("rule `{name}` has no `<count> <orig_count> <comment_lines>` line");
        if !src.data()? {
            bail!(src.err(missing()));
        }
        let head = src.line();
        let mut counts = (head.split_whitespace().take(3)).map_while(|t| t.parse::<usize>().ok());
        let (Some(count), Some(_), Some(comments)) = (counts.next(), counts.next(), counts.next())
        else {
            bail!(src.err(format!("{}, found `{head}`", missing())));
        };
        let mut description = String::new();
        for _ in 0..comments {
            if !src.raw()? {
                let ends = format!("rule `{name}` ends inside its {comments} description lines");
                bail!(src.err(ends));
            }
            let line = src.line();
            if !line.is_empty() {
                if !description.is_empty() {
                    description.push('\n');
                }
                description.push_str(line);
            }
        }
        let rule_idx = report.rules.len();
        report.rules.push(DrcRule {
            name: name.clone(),
            description,
        });
        // The count is the file's word: room for it is only asked for, and at most 65,536.
        let _ = report.violations.try_reserve(count.min(65_536));
        let mut cn = TOP;
        for k in 0..count {
            if !src.entry(&mut cn, &mut vals)? {
                bail!(src.err(format!("rule `{name}` ends after {k} of {count} results")));
            }
            let at = src.n;
            item.clear();
            item.push_str(src.line());
            let mut toks = item.split_whitespace();
            let first = toks.next().unwrap_or_default();
            let edges = first.eq_ignore_ascii_case("e");
            let kind = edges || first.eq_ignore_ascii_case("p");
            let n = toks.nth(1).and_then(|n| n.parse::<usize>().ok());
            let Some(n) = n.filter(|&n| kind && n >= if edges { 1 } else { 3 }) else {
                bail!(src.err(format!(
                    "expected `p <idx> <vertices>` (3 or more) or `e <idx> <edges>` in rule `{name}`, found `{item}`"
                )));
            };
            let (per, what) = if edges { (4, "edges") } else { (2, "vertices") };
            pts.clear();
            let _ = pts.try_reserve(n.min(65_536) * per / 2);
            for k in 0..n {
                if !src.entry(&mut cn, &mut vals)? {
                    bail!(src.err_at(at, format!("`{item}` ends after {k} of {n} {what}")));
                }
                src.nums(src.line().split_whitespace(), per, &mut vals)?;
                pts.extend(vals.chunks(2).map(|c| top(cn, c[0], c[1])));
            }
            let bbox_um = bbox(&pts);
            let geom = if edges {
                DrcGeom::Edges(pts.chunks(2).map(|e| (e[0], e[1])).collect())
            } else {
                polygon(&pts)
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

/// Learning rule-box text from the line `src` last read: `UNITS` /
/// `PRECISION <n>` (raw coordinates are divided by it, default `1.0` = μm),
/// `RULE <name> [: <desc>]`, `BOX x0 y0 x1 y1 [rule]`, `EDGE x1 y1 x2 y2 [rule]`,
/// `POLYGON x0 y0 x1 y1 x2 y2 ... [rule]`, and KLayout-style values
/// `box: (x0,y0;x1,y1)`, `edge: (x1,y1;x2,y2)`, `polygon: (x,y;...)` and
/// `<rule>: (x0,y0;x1,y1)`.
fn rule_box<R: BufRead>(src: &mut Src<R>) -> Result<DrcReport> {
    let mut report = DrcReport::default();
    // Rules by name, so a name looks its rule up once.
    let mut rules = HashMap::new();
    let (mut vals, mut pts) = (Vec::new(), Vec::new());
    let (mut scale, mut active) = (1.0, None);
    let mut first = true;
    while std::mem::take(&mut first) || src.data()? {
        let line = src.line();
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
        src.nums(toks.iter().copied(), n, &mut vals)?;
        pts.clear();
        pts.extend((vals.chunks(2)).map(|c| Point::new(c[0] / scale, c[1] / scale)));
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
            _ => polygon(&pts),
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
fn polygon(pts: &[Point]) -> DrcGeom {
    let open = match pts {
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
    DrcGeom::Polygon(pts.to_vec())
}

fn bbox(pts: &[Point]) -> Aabb {
    let first = Aabb::from_point(pts[0]);
    pts.iter().fold(first, |b, &p| b.union(Aabb::from_point(p)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `n` half-micron boxes on the diagonal, the `i`-th at `(i, i)`.
    fn diagonal(n: usize) -> DrcReport {
        let mut text = String::from("RULE R\n");
        for i in 0..n {
            text += &format!("BOX {i} {i} {i}.5 {i}.5\n");
        }
        parse_drc(&text).unwrap()
    }

    #[test]
    fn index_builds_a_tree_only_past_ref_tree_min_and_draws_as_the_report() {
        // World y is chip y negated; the top edge stops a hair above box 10.
        let near = Aabb::new(10.2, -40.0, 30.0, -10.500_000_000_1);
        for n in [0, 1, REF_TREE_MIN, REF_TREE_MIN + 1, 500] {
            let report = diagonal(n);
            let index = DrcIndex::new(&report);
            assert_eq!(index.tree.is_empty(), n <= REF_TREE_MIN, "{n} violations");
            let far = Aabb::new(-9.0, 5.0, -1.0, 9.0);
            for view in [None, Some(near), Some(far)] {
                let (mut linear, mut indexed) = (Scene::empty(), Scene::empty());
                report.append_to_scene(&mut linear, view, n.checked_sub(1));
                index.append_to_scene(&report, &mut indexed, view, n.checked_sub(1));
                assert_eq!(linear.items, indexed.items, "{n} violations, view {view:?}");
            }
            assert_eq!(index.visible(&report, None), (0..n).collect::<Vec<_>>());
        }
        let report = diagonal(500);
        let index = DrcIndex::new(&report);
        assert_eq!(
            index.visible(&report, Some(near)),
            (11..=30).collect::<Vec<_>>()
        );
    }

    #[test]
    fn reads_a_byte_at_a_time_as_the_whole_text() {
        let text = "TOP 1000\nM1.é\n1 1 1\nspacing é\nCN sub c 1 0 0 1 1000 0\np 1 3\n0 0\n1000 0\n0 1000\n";
        let whole = parse_drc(text).unwrap();
        let bytes = std::io::BufReader::with_capacity(1, text.as_bytes());
        let chunked = parse(bytes, "line ", "").unwrap();
        assert_eq!(chunked.rules[0].name, "M1.é");
        assert_eq!(chunked.rules[0].description, "spacing é");
        assert_eq!(chunked.violations[0].bbox_um, Aabb::new(1.0, 0.0, 2.0, 1.0));
        assert_eq!(format!("{chunked:?}"), format!("{whole:?}"));
    }
}
