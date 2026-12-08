//! Pure-Rust LEF/DEF readers producing a flat [`PhysicalLayout`] in chip
//! coordinates (`+Y` up, μm).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use smol_str::SmolStr;

use crate::phys::pdk::UsedLayers;
use crate::phys::{
    Affine2d, PdkPreset, PdkStack, PhysCellDef, PhysComponentMeta, PhysGeom, PhysNetMeta, PhysRef,
    PhysShape, PhysicalLayout, chip_aabb_to_world,
};
use crate::scene::{Aabb, Anchor, Point};

/// Width of regular `NETS` wiring, which DEF leaves to the LEF routing rule.
const DEFAULT_WIRE_WIDTH_UM: f64 = 0.2;
/// Layer of the die area, component outlines, placement markers and instance names.
const BOUNDARY_LAYER: &str = "prBoundary";
const ORIGIN: Point = Point::new(0.0, 0.0);

#[derive(Debug, Clone, Default)]
pub struct LefMacro {
    pub name: SmolStr,
    pub width: f64,
    pub height: f64,
    pub pins: Vec<(SmolStr, SmolStr, Aabb)>,
    pub obs: Vec<(SmolStr, Aabb)>,
}

#[derive(Debug, Clone, Default)]
pub struct LefLibrary {
    pub macros: HashMap<SmolStr, LefMacro>,
}

/// Reads the macros of every LEF file into one library (μm, macro origin at lower-left).
pub fn load_lef(paths: &[PathBuf]) -> Result<LefLibrary> {
    let mut lib = LefLibrary::default();
    for path in paths {
        let text = fs::read_to_string(path)
            .with_context(|| format!("cannot read LEF file {}", path.display()))?;
        parse_lef(&text, &mut lib)
            .with_context(|| format!("invalid LEF file {}", path.display()))?;
    }
    Ok(lib)
}

fn parse_lef(text: &str, lib: &mut LefLibrary) -> Result<()> {
    let mut t = Tokens::new(text);
    while let Some(tok) = t.next() {
        if tok == "MACRO" {
            let m = parse_macro(&mut t)?;
            lib.macros.insert(m.name.clone(), m);
        }
    }
    Ok(())
}

fn parse_macro(t: &mut Tokens) -> Result<LefMacro> {
    let name = t.word()?;
    let mut m = LefMacro {
        name: name.into(),
        ..LefMacro::default()
    };
    let mut origin = ORIGIN;
    loop {
        match t.word()? {
            "END" if t.peek() == Some(name) => {
                t.next();
                break;
            }
            "SIZE" => {
                let mut s = t.statement();
                m.width = s.num()?;
                s.word()?; // BY
                m.height = s.num()?;
            }
            "ORIGIN" => {
                let mut s = t.statement();
                origin = Point::new(s.num()?, s.num()?);
            }
            "PIN" => {
                let pin = SmolStr::new(t.word()?);
                loop {
                    match t.word()? {
                        "PORT" => {
                            for (layer, rect) in lef_geometry(t)? {
                                m.pins.push((pin.clone(), layer, rect));
                            }
                        }
                        "END" => {
                            t.next();
                            break;
                        }
                        _ => {
                            t.statement();
                        }
                    }
                }
            }
            "OBS" => m.obs.extend(lef_geometry(t)?),
            _ => {
                t.statement();
            }
        }
    }
    // `ORIGIN` shifts the geometry so the macro's lower-left corner is (0, 0).
    let shift = |r: Aabb| {
        Aabb::new(
            r.min_x + origin.x,
            r.min_y + origin.y,
            r.max_x + origin.x,
            r.max_y + origin.y,
        )
    };
    for pin in &mut m.pins {
        pin.2 = shift(pin.2);
    }
    for obs in &mut m.obs {
        obs.1 = shift(obs.1);
    }
    Ok(m)
}

/// Reads `LAYER` / `RECT` statements up to the `END` of a `PORT` or `OBS` block.
fn lef_geometry(t: &mut Tokens) -> Result<Vec<(SmolStr, Aabb)>> {
    let mut layer = SmolStr::default();
    let mut out = Vec::new();
    loop {
        match t.word()? {
            "END" => return Ok(out),
            "LAYER" => layer = t.statement().word()?.into(),
            "RECT" => {
                // `RECT [MASK n] x1 y1 x2 y2`: the corners are the last four numbers.
                let s = t.statement();
                let Some(nums) = s
                    .toks
                    .get(s.toks.len().saturating_sub(4)..)
                    .filter(|n| n.len() == 4)
                else {
                    bail!("RECT needs four coordinates");
                };
                let [x1, y1, x2, y2] = [num(nums[0])?, num(nums[1])?, num(nums[2])?, num(nums[3])?];
                out.push((
                    layer.clone(),
                    corners(Point::new(x1, y1), Point::new(x2, y2)),
                ));
            }
            _ => {
                t.statement();
            }
        }
    }
}

/// Reads a DEF file. With a LEF macro, components get their real outline, pins and
/// obstructions; without one, only the placement origin and instance name are drawn.
pub fn load_def(path: &Path, lef: Option<&LefLibrary>, pdk: PdkPreset) -> Result<PhysicalLayout> {
    read_def(path, lef, pdk, true)
}

/// `load_def` without the R-tree, for whole-layout export.
pub fn load_def_unindexed(
    path: &Path,
    lef: Option<&LefLibrary>,
    pdk: PdkPreset,
) -> Result<PhysicalLayout> {
    read_def(path, lef, pdk, false)
}

fn read_def(
    path: &Path,
    lef: Option<&LefLibrary>,
    pdk: PdkPreset,
    index: bool,
) -> Result<PhysicalLayout> {
    let text = fs::read_to_string(path)
        .with_context(|| format!("cannot read DEF file {}", path.display()))?;
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let mut layout = parse_def(&text, &stem, lef, pdk)
        .with_context(|| format!("invalid DEF file {}", path.display()))?;
    drop(text);
    if index {
        layout.cells[0].build_index();
    }
    Ok(layout)
}

fn parse_def(
    text: &str,
    stem: &str,
    lef: Option<&LefLibrary>,
    pdk: PdkPreset,
) -> Result<PhysicalLayout> {
    let mut b = DefBuilder {
        lef,
        dbu: 1000.0,
        pdk: PdkStack::from_preset(pdk),
        used: UsedLayers::default(),
        shapes: Vec::new(),
        components: Vec::new(),
        nets: Vec::new(),
        net_ids: HashMap::new(),
    };
    let mut title = SmolStr::new(stem);
    let mut t = Tokens::new(text);
    while let Some(tok) = t.next() {
        match tok {
            "DESIGN" => title = t.statement().word()?.into(),
            // `UNITS DISTANCE MICRONS n`
            "UNITS" => b.dbu = num(t.statement().toks.last().copied().unwrap_or_default())?,
            "DIEAREA" => b.die_area(t.statement())?,
            "COMPONENTS" => {
                for s in section(&mut t)? {
                    b.component(s)?;
                }
            }
            "PINS" => {
                for s in section(&mut t)? {
                    b.pin(s)?;
                }
            }
            "NETS" | "SPECIALNETS" => {
                for s in section(&mut t)? {
                    b.net(s, tok == "SPECIALNETS")?;
                }
            }
            // Skipped as a block: property names such as `DESIGN` would read as statements.
            "PROPERTYDEFINITIONS" => while t.word()? != "PROPERTYDEFINITIONS" {},
            "END" => {
                t.next();
            }
            _ => {
                t.statement();
            }
        }
    }
    let top = PhysCellDef::new_unindexed(title.clone(), b.shapes, Vec::new());
    Ok(PhysicalLayout {
        title,
        top_cell: 0,
        bounds: chip_aabb_to_world(top.local_bbox),
        layers: b.pdk.used_layers(&b.used.to_set()),
        cells: vec![top],
        components: b.components,
        nets: b.nets,
    })
}

/// Reads the `- ... ;` entries of a DEF section up to its `END <SECTION>`.
fn section<'a>(t: &mut Tokens<'a>) -> Result<Vec<Tokens<'a>>> {
    t.statement(); // entry count
    let mut entries = Vec::new();
    loop {
        match t.word()? {
            "-" => entries.push(t.statement()),
            "END" => {
                t.next();
                return Ok(entries);
            }
            _ => {
                t.statement();
            }
        }
    }
}

struct DefBuilder<'l> {
    lef: Option<&'l LefLibrary>,
    /// DEF database units per micron.
    dbu: f64,
    pdk: PdkStack,
    used: UsedLayers,
    shapes: Vec<PhysShape>,
    components: Vec<PhysComponentMeta>,
    nets: Vec<PhysNetMeta>,
    net_ids: HashMap<SmolStr, u32>,
}

impl DefBuilder<'_> {
    fn push(&mut self, layer: &str, ref_id: Option<PhysRef>, geom: PhysGeom) {
        let bbox = geom.bbox();
        if let Some(PhysRef::Net(id)) = ref_id {
            let world = chip_aabb_to_world(bbox);
            let meta = &mut self.nets[id as usize];
            meta.bbox = Some(meta.bbox.map_or(world, |b| b.union(world)));
        }
        let layer = self.pdk.resolve_def(layer);
        self.used.insert(layer);
        self.shapes.push(PhysShape {
            layer,
            ref_id,
            geom,
            bbox,
        });
    }

    fn net_id(&mut self, name: &str) -> u32 {
        if let Some(&id) = self.net_ids.get(name) {
            return id;
        }
        let id = self.nets.len() as u32;
        self.nets.push(PhysNetMeta {
            id,
            net_name: name.into(),
            bbox: None,
        });
        self.net_ids.insert(name.into(), id);
        id
    }

    /// Reads `x y [ext] )` after an opening `(`; `*` repeats the coordinate of `prev`.
    fn point(&self, s: &mut Tokens, prev: Point) -> Result<Point> {
        let coord = |w: &str, prev: f64| {
            if w == "*" {
                Ok(prev)
            } else {
                num(w).map(|v| v / self.dbu)
            }
        };
        let p = Point::new(coord(s.word()?, prev.x)?, coord(s.word()?, prev.y)?);
        while s.word()? != ")" {}
        Ok(p)
    }

    /// Reads `( x y ) orient` after `PLACED` / `FIXED` / `COVER`.
    fn placement<'a>(&self, s: &mut Tokens<'a>) -> Result<(Point, &'a str)> {
        s.word()?; // (
        let p = self.point(s, ORIGIN)?;
        Ok((p, s.word()?))
    }

    fn die_area(&mut self, mut s: Tokens) -> Result<()> {
        let mut pts = Vec::new();
        while s.any(|w| w == "(") {
            pts.push(self.point(&mut s, ORIGIN)?);
        }
        let geom = if pts.len() == 2 {
            PhysGeom::Rect(corners(pts[0], pts[1]))
        } else {
            PhysGeom::Polygon(pts)
        };
        self.push(BOUNDARY_LAYER, None, geom);
        Ok(())
    }

    fn component(&mut self, mut s: Tokens) -> Result<()> {
        let inst = s.word()?;
        let macro_name = s.word()?;
        // UNPLACED components have no location to draw.
        if !s.any(|w| matches!(w, "PLACED" | "FIXED" | "COVER")) {
            return Ok(());
        }
        let (origin, orient) = self.placement(&mut s)?;
        let rot = orientation(orient)?;
        let id = self.components.len() as u32;
        let r = Some(PhysRef::Component(id));
        let lef_macro = self.lef.and_then(|l| l.macros.get(macro_name));
        let bbox = match lef_macro {
            Some(m) => {
                let size = Aabb::new(0.0, 0.0, m.width, m.height);
                // DEF puts the lower-left corner of the oriented macro on the placement point.
                let body = rot.apply_aabb(size);
                let xf = Affine2d {
                    tx: origin.x - body.min_x,
                    ty: origin.y - body.min_y,
                    ..rot
                };
                let outline = xf.apply_aabb(size);
                self.push(BOUNDARY_LAYER, r, PhysGeom::Rect(outline));
                for (_, layer, rect) in &m.pins {
                    self.push(layer, r, PhysGeom::Rect(xf.apply_aabb(*rect)));
                }
                for (layer, rect) in &m.obs {
                    self.push(layer, r, PhysGeom::Rect(xf.apply_aabb(*rect)));
                }
                self.push(
                    BOUNDARY_LAYER,
                    r,
                    label(inst, outline.center(), Anchor::Center),
                );
                outline
            }
            None => {
                self.push(BOUNDARY_LAYER, r, PhysGeom::Via(origin));
                self.push(BOUNDARY_LAYER, r, label(inst, origin, Anchor::Left));
                Aabb::from_point(origin)
            }
        };
        self.components.push(PhysComponentMeta {
            id,
            inst_name: inst.into(),
            macro_name: macro_name.into(),
            bbox: chip_aabb_to_world(bbox),
            origin_um: origin,
            orient: orient.into(),
            has_lef_size: lef_macro.is_some(),
        });
        Ok(())
    }

    fn pin(&mut self, mut s: Tokens) -> Result<()> {
        let name = s.word()?;
        let mut net = name;
        let mut rects = Vec::new();
        while let Some(w) = s.next() {
            match w {
                "NET" => net = s.word()?,
                "LAYER" => {
                    let layer = s.word()?;
                    s.any(|w| w == "(");
                    let a = self.point(&mut s, ORIGIN)?;
                    s.word()?; // (
                    let b = self.point(&mut s, ORIGIN)?;
                    rects.push((layer, corners(a, b)));
                }
                // A placement applies to the port shapes listed before it.
                "PLACED" | "FIXED" | "COVER" => {
                    let (at, orient) = self.placement(&mut s)?;
                    let xf = Affine2d {
                        tx: at.x,
                        ty: at.y,
                        ..orientation(orient)?
                    };
                    let r = Some(PhysRef::Net(self.net_id(net)));
                    for (layer, rect) in rects.drain(..) {
                        let rect = xf.apply_aabb(rect);
                        self.push(layer, r, PhysGeom::Rect(rect));
                        self.push(layer, r, label(name, rect.center(), Anchor::Center));
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Reads one `NETS` / `SPECIALNETS` entry: wires become width-bearing rects,
    /// via names become via markers at the current point.
    fn net(&mut self, mut s: Tokens, special: bool) -> Result<()> {
        let r = Some(PhysRef::Net(self.net_id(s.word()?)));
        let mut layer = None;
        let mut width = DEFAULT_WIRE_WIDTH_UM;
        let mut last: Option<Point> = None;
        while let Some(w) = s.next() {
            match w {
                "ROUTED" | "FIXED" | "COVER" | "NOSHIELD" | "NEW" => {
                    layer = Some(s.word()?);
                    if special {
                        width = s.num()? / self.dbu;
                    }
                    last = None;
                }
                // `+ SHAPE`, `+ STYLE` and `+ MASK` belong to the wire; other options end it.
                "+" => {
                    if !matches!(s.peek(), Some("SHAPE" | "STYLE" | "MASK")) {
                        layer = None;
                    }
                }
                "SHAPE" | "STYLE" | "MASK" | "TAPERRULE" => {
                    s.next();
                }
                "TAPER" => {}
                "RECT" | "VIRTUAL" => {
                    s.any(|w| w == ")");
                }
                "(" => match layer {
                    Some(l) => {
                        let p = self.point(&mut s, last.unwrap_or(ORIGIN))?;
                        if let Some(a) = last {
                            self.push(l, r, PhysGeom::Rect(corners(a, p).expand(width / 2.0)));
                        }
                        last = Some(p);
                    }
                    // `( component pin )` connection
                    None => {
                        s.any(|w| w == ")");
                    }
                },
                via if layer.is_some() => {
                    if let Some(p) = last {
                        self.push(via, r, PhysGeom::Via(p));
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// DEF orientation as a rotation/mirror about the origin in chip coordinates
/// (`FW` = mirror X then rotate 90°, `FE` = mirror Y then rotate 90°).
fn orientation(o: &str) -> Result<Affine2d> {
    let (a, b, c, d) = match o {
        "N" => (1.0, 0.0, 0.0, 1.0),
        "W" => (0.0, -1.0, 1.0, 0.0),
        "S" => (-1.0, 0.0, 0.0, -1.0),
        "E" => (0.0, 1.0, -1.0, 0.0),
        "FN" => (-1.0, 0.0, 0.0, 1.0),
        "FS" => (1.0, 0.0, 0.0, -1.0),
        "FW" => (0.0, 1.0, 1.0, 0.0),
        "FE" => (0.0, -1.0, -1.0, 0.0),
        _ => bail!("unknown DEF orientation `{o}`"),
    };
    Ok(Affine2d {
        a,
        b,
        c,
        d,
        tx: 0.0,
        ty: 0.0,
    })
}

fn corners(a: Point, b: Point) -> Aabb {
    Aabb::new(a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y))
}

fn label(text: &str, pos: Point, anchor: Anchor) -> PhysGeom {
    PhysGeom::Label {
        pos,
        text: text.into(),
        anchor,
    }
}

fn num(w: &str) -> Result<f64> {
    w.parse()
        .with_context(|| format!("expected a number, found `{w}`"))
}

/// Whitespace-separated LEF/DEF tokens with `#` comments removed and `;` split off.
struct Tokens<'a> {
    toks: Vec<&'a str>,
    pos: usize,
}

impl<'a> Tokens<'a> {
    fn new(text: &'a str) -> Self {
        let mut toks = Vec::new();
        for line in text.lines() {
            let code = line.split('#').next().unwrap_or_default();
            for tok in code.split_whitespace() {
                match tok.strip_suffix(';') {
                    Some(head) if !head.is_empty() => toks.extend([head, ";"]),
                    _ => toks.push(tok),
                }
            }
        }
        Self { toks, pos: 0 }
    }

    fn peek(&self) -> Option<&'a str> {
        self.toks.get(self.pos).copied()
    }

    fn word(&mut self) -> Result<&'a str> {
        self.next().context("unexpected end of file")
    }

    fn num(&mut self) -> Result<f64> {
        num(self.word()?)
    }

    /// Consumes the rest of the current `;`-terminated statement and returns it.
    fn statement(&mut self) -> Tokens<'a> {
        let start = self.pos.min(self.toks.len());
        let end = self.toks[start..]
            .iter()
            .position(|&t| t == ";")
            .map_or(self.toks.len(), |i| start + i);
        self.pos = end + 1;
        Tokens {
            toks: self.toks[start..end].to_vec(),
            pos: 0,
        }
    }
}

impl<'a> Iterator for Tokens<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<&'a str> {
        let tok = self.peek()?;
        self.pos += 1;
        Some(tok)
    }
}
