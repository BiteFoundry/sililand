//! Pure-Rust LEF/DEF readers producing a flat [`PhysicalLayout`] in chip
//! coordinates (`+Y` up, μm).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use smol_str::SmolStr;

use crate::phys::cross_probe::unescape_def;
use crate::phys::pdk::UsedLayers;
use crate::phys::{
    Affine2d, CellRef, PdkPreset, PdkStack, PhysCellDef, PhysComponentMeta, PhysGeom, PhysNetMeta,
    PhysRef, PhysShape, PhysicalLayout, chip_aabb_to_world,
};
use crate::scene::{Aabb, Anchor, LayerId, Point, Rgba};

/// Width of regular `NETS` wiring, which DEF leaves to the LEF routing rule.
const DEFAULT_WIRE_WIDTH_UM: f64 = 0.2;
/// Layer of the die area, component outlines, placement markers and instance names.
const BOUNDARY_LAYER: &str = "prBoundary";
const ORIGIN: Point = Point::new(0.0, 0.0);
/// Guide layers drawn under the cells, registered by their first shape.
const ROWS: (&str, i32, Rgba) = ("rows", 2, Rgba::rgb(112, 128, 144));
const PLACEMENT_BLOCKAGE: (&str, i32, Rgba) = ("placementBlockage", 4, Rgba::rgb(255, 127, 80));
const ROUTING_BLOCKAGE: (&str, i32, Rgba) = ("routingBlockage", 5, Rgba::rgb(230, 120, 170));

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
    /// `SITE name ... SIZE w BY h` in μm, which DEF `ROW`s repeat.
    pub sites: HashMap<SmolStr, (f64, f64)>,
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
    let mut t = Lexer::new(text);
    while let Some(tok) = t.next() {
        match tok {
            "MACRO" => {
                let m = parse_macro(&mut t)?;
                lib.macros.insert(m.name.clone(), m);
            }
            "SITE" => {
                let name = t.word()?;
                let mut size = (0.0, 0.0);
                loop {
                    match t.word()? {
                        "END" if t.peek() == Some(name) => {
                            t.next();
                            break;
                        }
                        "SIZE" => {
                            let mut s = t.stmt();
                            size.0 = s.num()?;
                            s.word()?; // BY
                            size.1 = s.num()?;
                        }
                        _ => {
                            t.stmt();
                        }
                    }
                }
                lib.sites.insert(name.into(), size);
            }
            // Skipped as a block: a property of object type `MACRO` is no macro.
            "PROPERTYDEFINITIONS" => t.skip_block(tok)?,
            _ => {}
        }
    }
    Ok(())
}

fn parse_macro(t: &mut Lexer) -> Result<LefMacro> {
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
                let mut s = t.stmt();
                m.width = s.num()?;
                s.word()?; // BY
                m.height = s.num()?;
            }
            "ORIGIN" => {
                let mut s = t.stmt();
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
                            t.stmt();
                        }
                    }
                }
            }
            "OBS" => m.obs.extend(lef_geometry(t)?),
            _ => {
                t.stmt();
            }
        }
    }
    // `ORIGIN` shifts the geometry so the macro's lower-left corner is (0, 0).
    for pin in &mut m.pins {
        pin.2 = moved(pin.2, origin.x, origin.y);
    }
    for obs in &mut m.obs {
        obs.1 = moved(obs.1, origin.x, origin.y);
    }
    Ok(m)
}

/// Reads `LAYER` / `RECT` / `POLYGON` statements up to the `END` of a `PORT` or
/// `OBS` block. A polygon keeps its bounding box, and an
/// `ITERATE ... DO nx BY ny STEP sx sy` shape gives one box per copy.
fn lef_geometry(t: &mut Lexer) -> Result<Vec<(SmolStr, Aabb)>> {
    let mut layer = SmolStr::default();
    let mut out = Vec::new();
    loop {
        match t.word()? {
            "END" => return Ok(out),
            "LAYER" => layer = t.stmt().word()?.into(),
            kind @ ("RECT" | "POLYGON") => {
                let mut s = t.stmt();
                let mut xy = Vec::new();
                let mut copies = ((1, 1), (0.0, 0.0));
                while let Some(w) = s.next() {
                    match w {
                        "MASK" => {
                            s.next();
                        }
                        "ITERATE" | "(" | ")" => {}
                        "DO" => copies = s.array()?,
                        w => xy.push(num(w)?),
                    }
                }
                let ok = if kind == "RECT" {
                    xy.len() == 4
                } else {
                    xy.len() >= 6 && xy.len() % 2 == 0
                };
                if !ok {
                    bail!("{kind} has {} coordinates", xy.len());
                }
                let b = xy
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&[x, y]| Aabb::from_point(Point::new(x, y)))
                    .reduce(Aabb::union)
                    .unwrap_or(Aabb::from_point(ORIGIN));
                let (n, step) = copies;
                out.extend(offsets(n, step).map(|(dx, dy)| (layer.clone(), moved(b, dx, dy))));
            }
            _ => {
                t.stmt();
            }
        }
    }
}

/// Reads a DEF file. With a LEF macro, components place one shared cell of its
/// real outline, pins and obstructions; without one, only the placement
/// origin and instance name are drawn.
pub fn load_def(path: &Path, lef: Option<&LefLibrary>, pdk: PdkPreset) -> Result<PhysicalLayout> {
    read_def(path, lef, PdkStack::from_preset(pdk), true)
}

/// `load_def` without the cell indexes, for whole-layout export.
pub fn load_def_unindexed(
    path: &Path,
    lef: Option<&LefLibrary>,
    pdk: PdkPreset,
) -> Result<PhysicalLayout> {
    read_def(path, lef, PdkStack::from_preset(pdk), false)
}

/// `load_def` on a copy of `stack`, such as a `--layer-map`, so the file's
/// unknown layers stay out of `stack`.
pub fn load_def_with_stack(
    path: &Path,
    lef: Option<&LefLibrary>,
    stack: &PdkStack,
) -> Result<PhysicalLayout> {
    read_def(path, lef, stack.clone(), true)
}

/// `load_def_unindexed` on a copy of `stack`.
pub fn load_def_unindexed_with_stack(
    path: &Path,
    lef: Option<&LefLibrary>,
    stack: &PdkStack,
) -> Result<PhysicalLayout> {
    read_def(path, lef, stack.clone(), false)
}

fn read_def(
    path: &Path,
    lef: Option<&LefLibrary>,
    pdk: PdkStack,
    index: bool,
) -> Result<PhysicalLayout> {
    let text = fs::read_to_string(path)
        .with_context(|| format!("cannot read DEF file {}", path.display()))?;
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let mut layout = parse_def(&text, &stem, lef, pdk)
        .with_context(|| format!("invalid DEF file {}", path.display()))?;
    drop(text);
    if index {
        for c in &mut layout.cells {
            c.build_index();
        }
    }
    Ok(layout)
}

fn parse_def(
    text: &str,
    stem: &str,
    lef: Option<&LefLibrary>,
    pdk: PdkStack,
) -> Result<PhysicalLayout> {
    let mut b = DefBuilder {
        lef,
        dbu: 1000.0,
        pdk,
        used: UsedLayers::default(),
        shapes: Vec::new(),
        cells: Vec::new(),
        macro_cells: HashMap::new(),
        refs: Vec::new(),
        components: Vec::new(),
        nets: Vec::new(),
        net_ids: HashMap::new(),
        vias: HashMap::new(),
        rows: Vec::new(),
    };
    let mut title = SmolStr::new(stem);
    let (mut divider_char, mut bus_bit_chars) = ('/', ('[', ']'));
    let mut t = Lexer::new(text);
    loop {
        // A file cut short, for instance while a flow still writes it, is not a design.
        let tok = t.next().context("the file ends before END DESIGN")?;
        match tok {
            "DESIGN" => title = t.stmt().word()?.into(),
            // `DIVIDERCHAR "/"` and `BUSBITCHARS "[]"`, as the names below write them.
            "DIVIDERCHAR" => {
                if let Some(c) = t.stmt().word()?.trim_matches('"').chars().next() {
                    divider_char = c;
                }
            }
            "BUSBITCHARS" => {
                let mut c = t.stmt().word()?.trim_matches('"').chars();
                if let (Some(open), Some(close)) = (c.next(), c.next()) {
                    bus_bit_chars = (open, close);
                }
            }
            // `UNITS DISTANCE MICRONS n`
            "UNITS" => {
                let dbu = num(t.stmt().last().unwrap_or_default())?;
                if !(dbu.is_finite() && dbu > 0.0) {
                    bail!("UNITS gives {dbu} database units per micron");
                }
                b.dbu = dbu;
            }
            "DIEAREA" => b.die_area(t.stmt())?,
            "COMPONENTS" => section(&mut t, |s| b.component(s))?,
            "PINS" => section(&mut t, |s| b.pin(s))?,
            "NETS" | "SPECIALNETS" => section(&mut t, |s| b.net(s, tok == "SPECIALNETS"))?,
            "VIAS" => section(&mut t, |s| b.via_def(s))?,
            "BLOCKAGES" => section(&mut t, |s| b.blockage(s))?,
            "ROW" => b.row(t.stmt())?,
            // Skipped as a block: property names such as `DESIGN` would read as statements.
            "PROPERTYDEFINITIONS" => t.skip_block(tok)?,
            // `END DESIGN` ends the file; any other `END` closes a skipped section.
            "END" => {
                if t.word()? == "DESIGN" {
                    break;
                }
            }
            _ => {
                t.stmt();
            }
        }
    }
    b.draw_rows();
    let mut cells = b.cells;
    cells.push(PhysCellDef::new_unindexed(title.clone(), b.shapes, b.refs));
    let top_cell = cells.len() - 1;
    Ok(PhysicalLayout {
        title,
        top_cell,
        bounds: chip_aabb_to_world(cells[top_cell].local_bbox),
        layers: b.pdk.used_layers(&b.used.to_set()),
        cells,
        components: b.components,
        nets: b.nets,
        divider_char,
        bus_bit_chars,
    })
}

/// Hands each `- ... ;` entry of a DEF section to `entry`, up to its `END <SECTION>`.
fn section<'a>(t: &mut Lexer<'a>, mut entry: impl FnMut(Stmt<'_, 'a>) -> Result<()>) -> Result<()> {
    t.stmt(); // entry count
    loop {
        match t.word()? {
            "-" => entry(t.stmt())?,
            "END" => {
                t.next();
                return Ok(());
            }
            _ => {
                t.stmt();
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
    /// Shapes of the top cell.
    shapes: Vec<PhysShape>,
    /// One shared cell per placed LEF macro, before the top cell.
    cells: Vec<PhysCellDef>,
    macro_cells: HashMap<&'l str, usize>,
    /// The top cell's placements of `cells`, one per component.
    refs: Vec<CellRef>,
    components: Vec<PhysComponentMeta>,
    nets: Vec<PhysNetMeta>,
    net_ids: HashMap<SmolStr, u32>,
    /// `VIAS` definitions: their shapes about the via origin, by via name.
    vias: HashMap<SmolStr, Vec<(SmolStr, PhysGeom)>>,
    /// `ROW`s as (origin, `DO` counts, `STEP`, LEF site size), drawn once
    /// all are read so a row without a site can take the pitch of the others.
    rows: Vec<Row>,
}

type Row = (Point, (f64, f64), Option<(f64, f64)>, Option<(f64, f64)>);

impl<'l> DefBuilder<'l> {
    fn layer(&mut self, name: &str) -> LayerId {
        let layer = self.pdk.resolve_def(name);
        self.used.insert(layer);
        layer
    }

    fn push(&mut self, layer: &str, ref_id: Option<PhysRef>, geom: PhysGeom) {
        if let Some(PhysRef::Net(id)) = ref_id {
            let world = chip_aabb_to_world(geom.bbox());
            let meta = &mut self.nets[id as usize];
            meta.bbox = Some(meta.bbox.map_or(world, |b| b.union(world)));
        }
        let layer = self.layer(layer);
        self.shapes.push(PhysShape {
            layer,
            ref_id,
            geom,
        });
    }

    /// The cell of macro `m`, built at its first placement: outline, pins and
    /// obstructions in macro coordinates, without a reference of their own so
    /// they take the id of the component placing them.
    fn macro_cell(&mut self, m: &'l LefMacro) -> usize {
        if let Some(&idx) = self.macro_cells.get(m.name.as_str()) {
            return idx;
        }
        let outline = (BOUNDARY_LAYER, Aabb::new(0.0, 0.0, m.width, m.height));
        let pins = m.pins.iter().map(|(_, l, r)| (l.as_str(), *r));
        let obs = m.obs.iter().map(|(l, r)| (l.as_str(), *r));
        let shapes = std::iter::once(outline)
            .chain(pins)
            .chain(obs)
            .map(|(layer, rect)| PhysShape {
                layer: self.layer(layer),
                ref_id: None,
                geom: PhysGeom::Rect(rect),
            })
            .collect();
        self.cells.push(PhysCellDef::new_unindexed(
            m.name.clone(),
            shapes,
            Vec::new(),
        ));
        self.macro_cells.insert(&m.name, self.cells.len() - 1);
        self.cells.len() - 1
    }

    /// The net named `name`, shared by every pin and entry that names it.
    fn net_id(&mut self, name: &str) -> u32 {
        if let Some(&id) = self.net_ids.get(name) {
            return id;
        }
        let id = self.add_net(name);
        self.net_ids.insert(name.into(), id);
        id
    }

    /// Draws a guide shape that selects nothing on layer `(name, z, color)`,
    /// unless the stack already has a layer of that name.
    fn guide(&mut self, (name, z, color): (&str, i32, Rgba), geom: PhysGeom) {
        let layer = self.pdk.resolve_def_with_default(name, z, color);
        self.used.insert(layer);
        self.shapes.push(PhysShape {
            layer,
            ref_id: None,
            geom,
        });
    }

    /// A new net that no later entry joins by name.
    fn add_net(&mut self, name: &str) -> u32 {
        let id = self.nets.len() as u32;
        self.nets.push(PhysNetMeta {
            id,
            net_name: name.into(),
            bbox: None,
            pins: Vec::new(),
        });
        id
    }

    /// Reads `x y [ext] )` after an opening `(`; `*` repeats the coordinate of
    /// `prev`, never its extension.
    fn point(&self, s: &mut Stmt, prev: Point) -> Result<(Point, Option<f64>)> {
        let coord = |w: &str, prev: f64| {
            if w == "*" {
                Ok(prev)
            } else {
                num(w).map(|v| v / self.dbu)
            }
        };
        let p = Point::new(coord(s.word()?, prev.x)?, coord(s.word()?, prev.y)?);
        let ext = match s.word()? {
            ")" => None,
            w => {
                while s.word()? != ")" {}
                Some(num(w)? / self.dbu)
            }
        };
        Ok((p, ext))
    }

    /// Reads the `( x y )` points that follow.
    fn points(&self, s: &mut Stmt) -> Result<Vec<Point>> {
        let mut pts: Vec<Point> = Vec::new();
        while s.peek() == Some("(") {
            s.next();
            pts.push(self.point(s, pts.last().copied().unwrap_or(ORIGIN))?.0);
        }
        Ok(pts)
    }

    /// Reads `layer [MASK n | SPACING d | DESIGNRULEWIDTH w] pt pt ...` after
    /// `LAYER`, `RECT` or `POLYGON`.
    fn shape<'a>(&self, s: &mut Stmt<'_, 'a>) -> Result<(&'a str, PhysGeom)> {
        let layer = s.word()?;
        while s.peek().is_some_and(|w| w != "(") {
            s.next();
        }
        Ok((layer, outline(self.points(s)?)?))
    }

    /// Reads `( x y ) orient` after `PLACED` / `FIXED` / `COVER`.
    fn placement<'a>(&self, s: &mut Stmt<'_, 'a>) -> Result<(Point, &'a str)> {
        s.word()?; // (
        let (p, _) = self.point(s, ORIGIN)?;
        Ok((p, s.word()?))
    }

    fn die_area(&mut self, mut s: Stmt) -> Result<()> {
        let geom = outline(self.points(&mut s)?)?;
        self.push(BOUNDARY_LAYER, None, geom);
        Ok(())
    }

    fn component(&mut self, mut s: Stmt) -> Result<()> {
        let inst = s.word()?;
        let macro_name = s.word()?;
        // UNPLACED components have no location to draw.
        if !s.any(|w| matches!(w, "PLACED" | "FIXED" | "COVER")) {
            return Ok(());
        }
        let (origin, orient) = self.placement(&mut s)?;
        let (rot, angle_deg, reflect_x) = orientation(orient)?;
        let id = self.components.len() as u32;
        let r = Some(PhysRef::Component(id));
        let lef_macro = self.lef.and_then(|l| l.macros.get(macro_name));
        let bbox = match lef_macro {
            Some(m) => {
                let cell_idx = self.macro_cell(m);
                let size = Aabb::new(0.0, 0.0, m.width, m.height);
                // DEF puts the lower-left corner of the oriented macro on the placement point.
                let body = rot.apply_aabb(size);
                let xf = Affine2d {
                    tx: origin.x - body.min_x,
                    ty: origin.y - body.min_y,
                    ..rot
                };
                self.refs.push(CellRef {
                    cell_idx,
                    comp_id: Some(id),
                    origin: Point::new(xf.tx, xf.ty),
                    angle_deg,
                    reflect_x,
                    mag: 1.0,
                    array: None,
                    parent_bbox: xf.apply_aabb(self.cells[cell_idx].local_bbox),
                });
                let outline = xf.apply_aabb(size);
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

    /// Reads one `PINS` entry. Its ports, the implicit first one and each
    /// `+ PORT`, gather their shapes in pin coordinates and are drawn at their
    /// own placement when the next `+ PORT` or the `;` ends them.
    fn pin(&mut self, mut s: Stmt) -> Result<()> {
        let name = s.word()?;
        let mut net = name;
        let mut shapes = Vec::new();
        let mut at = None;
        while let Some(w) = s.next() {
            if w != "+" {
                continue;
            }
            match s.word()? {
                "NET" => net = s.word()?,
                "PORT" => self.port(name, net, &mut shapes, at.take())?,
                "LAYER" | "POLYGON" => shapes.push(self.shape(&mut s)?),
                "PLACED" | "FIXED" | "COVER" => at = Some(self.placement(&mut s)?),
                _ => {}
            }
        }
        self.port(name, net, &mut shapes, at)
    }

    /// Draws the shapes of one pin port at its placement; an unplaced port draws nothing.
    fn port(
        &mut self,
        pin: &str,
        net: &str,
        shapes: &mut Vec<(&str, PhysGeom)>,
        at: Option<(Point, &str)>,
    ) -> Result<()> {
        let Some((at, orient)) = at else {
            shapes.clear();
            return Ok(());
        };
        let xf = Affine2d {
            tx: at.x,
            ty: at.y,
            ..orientation(orient)?.0
        };
        let r = Some(PhysRef::Net(self.net_id(net)));
        for (layer, geom) in shapes.drain(..) {
            let geom = placed(geom, xf);
            let center = geom.bbox().center();
            self.push(layer, r, geom);
            self.push(layer, r, label(pin, center, Anchor::Center));
        }
        Ok(())
    }

    /// Reads one `NETS` / `SPECIALNETS` entry: wires become width-bearing rects,
    /// via names become via markers at the current point.
    fn net(&mut self, mut s: Stmt, special: bool) -> Result<()> {
        let name = s.word()?;
        // Each `MUSTJOIN ( comp pin )` entry is a net of its own.
        let id = if name == "MUSTJOIN" {
            self.add_net(name)
        } else {
            self.net_id(name)
        };
        let r = Some(PhysRef::Net(id));
        let mut layer = None;
        let mut width = DEFAULT_WIRE_WIDTH_UM;
        // The last point of the wire and its extension.
        let mut last: Option<(Point, Option<f64>)> = None;
        while let Some(w) = s.next() {
            match w {
                "+" => match s.word()? {
                    // `+ ROUTED + RECT ...` starts no wire of its own.
                    "ROUTED" | "FIXED" | "COVER" | "NOSHIELD" if s.peek() != Some("+") => {
                        let (l, w) = self.wire(&mut s, special)?;
                        (layer, width, last) = (Some(l), w, None);
                    }
                    // `+ SHAPE`, `+ STYLE` and `+ MASK` belong to the wire.
                    "SHAPE" | "STYLE" | "MASK" => {
                        s.next();
                    }
                    // Special-net shapes, in absolute coordinates.
                    "RECT" | "POLYGON" => {
                        let (l, geom) = self.shape(&mut s)?;
                        self.push(l, r, geom);
                        layer = None;
                    }
                    // Any other option ends the wire.
                    _ => layer = None,
                },
                "NEW" => {
                    let (l, w) = self.wire(&mut s, special)?;
                    (layer, width, last) = (Some(l), w, None);
                }
                "TAPERRULE" | "STYLE" | "MASK" => {
                    s.next();
                }
                "TAPER" => {}
                // A patch relative to the current point.
                "RECT" => {
                    s.word()?; // (
                    let mut d = [0.0; 4];
                    for v in &mut d {
                        *v = s.num()? / self.dbu;
                    }
                    s.word()?; // )
                    if let (Some(l), Some((p, _))) = (layer, last) {
                        let a = Point::new(p.x + d[0], p.y + d[1]);
                        let b = Point::new(p.x + d[2], p.y + d[3]);
                        self.push(l, r, PhysGeom::Rect(corners(a, b)));
                    }
                }
                // The wire goes on from here without a segment to it.
                "VIRTUAL" => {
                    s.word()?; // (
                    last = Some(self.point(&mut s, last.map_or(ORIGIN, |(p, _)| p))?);
                }
                "(" => match layer {
                    Some(l) => {
                        let (p, ext) = self.point(&mut s, last.map_or(ORIGIN, |(p, _)| p))?;
                        // A width-0 wire only places the vias on its points.
                        if let Some((a, a_ext)) = last
                            && width > 0.0
                        {
                            let rect = match (a_ext, ext) {
                                (None, None) => corners(a, p).expand(width / 2.0),
                                // DEF 5.8: special wiring stops at a point given no extension.
                                _ => {
                                    let omitted = if special { 0.0 } else { width / 2.0 };
                                    let (ea, eb) =
                                        (a_ext.unwrap_or(omitted), ext.unwrap_or(omitted));
                                    segment(a, ea, p, eb, width)
                                }
                            };
                            self.push(l, r, PhysGeom::Rect(rect));
                        }
                        last = Some((p, ext));
                    }
                    // `( component pin [ + ... ] )` connection
                    None => {
                        let comp = s.next().filter(|&t| t != ")");
                        let pin = comp.and_then(|_| s.next().filter(|&t| t != ")"));
                        if let (Some(c), Some(p)) = (comp, pin) {
                            self.nets[id as usize].pins.push((c.into(), p.into()));
                            s.any(|w| w == ")");
                        } else if comp.is_some() {
                            s.any(|w| w == ")");
                        }
                    }
                },
                via if layer.is_some() => self.via(&mut s, via, r, last.map(|(p, _)| p))?,
                _ => {}
            }
        }
        Ok(())
    }

    /// Reads `layer [width]` starting a wire; only special nets give the width.
    fn wire<'a>(&self, s: &mut Stmt<'_, 'a>, special: bool) -> Result<(&'a str, f64)> {
        let layer = s.word()?;
        let width = if special {
            s.num()? / self.dbu
        } else {
            DEFAULT_WIRE_WIDTH_UM
        };
        Ok((layer, width))
    }

    /// Places via `name` at `at`, with the orientation or `DO nx BY ny STEP sx sy`
    /// array that may follow it: a `VIAS` definition draws its shapes turned
    /// by the orientation, any other via a marker.
    fn via(
        &mut self,
        s: &mut Stmt,
        name: &str,
        r: Option<PhysRef>,
        at: Option<Point>,
    ) -> Result<()> {
        let orient = match s.peek() {
            Some(o @ ("N" | "S" | "E" | "W" | "FN" | "FS" | "FE" | "FW")) => {
                s.next();
                o
            }
            _ => "N",
        };
        let (n, (sx, sy)) = if s.peek() == Some("DO") {
            s.next();
            s.array()?
        } else {
            ((1, 1), (0.0, 0.0))
        };
        let Some(p) = at else {
            return Ok(());
        };
        let rot = orientation(orient)?.0;
        let def = self.vias.remove_entry(name);
        for (dx, dy) in offsets(n, (sx / self.dbu, sy / self.dbu)) {
            let at = Point::new(p.x + dx, p.y + dy);
            match &def {
                Some((_, shapes)) => {
                    let xf = Affine2d {
                        tx: at.x,
                        ty: at.y,
                        ..rot
                    };
                    for (layer, geom) in shapes {
                        self.push(layer, r, placed(geom.clone(), xf));
                    }
                }
                None => self.push(name, r, PhysGeom::Via(at)),
            }
        }
        if let Some((name, shapes)) = def {
            self.vias.insert(name, shapes);
        }
        Ok(())
    }

    /// Reads one `VIAS` entry: `+ RECT` / `+ POLYGON` shapes, or a `+ VIARULE`
    /// array of `ROWCOL rows cols` cuts (`cols` along X) centred on the via
    /// origin, with `ENCLOSURE` metal below and above it, all moved by `ORIGIN`.
    fn via_def(&mut self, mut s: Stmt) -> Result<()> {
        let name = SmolStr::new(s.word()?);
        let mut shapes = Vec::new();
        let (mut cut, mut space, mut enc) = ((0.0, 0.0), (0.0, 0.0), [0.0; 4]);
        let (mut rows, mut cols, mut origin, mut layers) = (1.0, 1.0, ORIGIN, None);
        let dbu = self.dbu;
        let pair = |s: &mut Stmt| -> Result<(f64, f64)> { Ok((s.num()? / dbu, s.num()? / dbu)) };
        while let Some(w) = s.next() {
            match w {
                "RECT" | "POLYGON" => {
                    let (layer, geom) = self.shape(&mut s)?;
                    shapes.push((SmolStr::new(layer), geom));
                }
                "CUTSIZE" => cut = pair(&mut s)?,
                "CUTSPACING" => space = pair(&mut s)?,
                "ENCLOSURE" => {
                    let ((bx, by), (tx, ty)) = (pair(&mut s)?, pair(&mut s)?);
                    enc = [bx, by, tx, ty];
                }
                "ROWCOL" => (rows, cols) = (s.num()?, s.num()?),
                "ORIGIN" => origin = pair(&mut s).map(|(x, y)| Point::new(x, y))?,
                "LAYERS" => layers = Some([s.word()?, s.word()?, s.word()?].map(SmolStr::new)),
                _ => {}
            }
        }
        if let Some([bottom, cut_layer, top]) = layers {
            let (w, h) = (
                cols * cut.0 + (cols - 1.0) * space.0,
                rows * cut.1 + (rows - 1.0) * space.1,
            );
            let (x0, y0) = (-w / 2.0, -h / 2.0);
            for i in 0..cols as u32 {
                for j in 0..rows as u32 {
                    let x = x0 + f64::from(i) * (cut.0 + space.0);
                    let y = y0 + f64::from(j) * (cut.1 + space.1);
                    let rect = Aabb::new(x, y, x + cut.0, y + cut.1);
                    shapes.push((cut_layer.clone(), PhysGeom::Rect(rect)));
                }
            }
            let around =
                |ex: f64, ey: f64| PhysGeom::Rect(Aabb::new(x0 - ex, y0 - ey, ex - x0, ey - y0));
            shapes.push((bottom, around(enc[0], enc[1])));
            shapes.push((top, around(enc[2], enc[3])));
        }
        let shift = Affine2d {
            tx: origin.x,
            ty: origin.y,
            ..Affine2d::IDENTITY
        };
        let shapes = shapes
            .into_iter()
            .map(|(l, g)| (l, placed(g, shift)))
            .collect();
        self.vias.insert(name, shapes);
        Ok(())
    }

    /// Reads one `BLOCKAGES` entry, `- LAYER name ...` or `- PLACEMENT ...`,
    /// and draws each of its `RECT` / `POLYGON` shapes as a guide.
    fn blockage(&mut self, mut s: Stmt) -> Result<()> {
        let kind = match s.word()? {
            "PLACEMENT" => PLACEMENT_BLOCKAGE,
            _ => ROUTING_BLOCKAGE,
        };
        while let Some(w) = s.next() {
            if matches!(w, "RECT" | "POLYGON") {
                let geom = outline(self.points(&mut s)?)?;
                self.guide(kind, geom);
            }
        }
        Ok(())
    }

    /// Reads `ROW name site x y orient [DO nx BY ny [STEP sx sy]]`.
    fn row(&mut self, mut s: Stmt) -> Result<()> {
        s.word()?; // row name
        let site = s.word()?;
        let origin = Point::new(s.num()? / self.dbu, s.num()? / self.dbu);
        s.word()?; // orient: a flipped site keeps its footprint
        let (mut n, mut step) = ((1.0, 1.0), None);
        if s.peek() == Some("DO") {
            s.next();
            n.0 = s.num()?;
            s.word()?; // BY
            n.1 = s.num()?;
            if s.peek() == Some("STEP") {
                s.next();
                step = Some((s.num()? / self.dbu, s.num()? / self.dbu));
            }
        }
        let size = self.lef.and_then(|l| l.sites.get(site)).copied();
        self.rows.push((origin, n, step, size));
        Ok(())
    }

    /// Draws each `ROW` from its first site over its repeats. A site the LEF
    /// does not give is as tall as the nearest gap between rows (1 μm for a
    /// lone row) and has no width, so the row spans only its repeat points.
    fn draw_rows(&mut self) {
        let mut ys: Vec<f64> = self.rows.iter().map(|r| r.0.y).collect();
        ys.sort_by(f64::total_cmp);
        let pitch = (ys.windows(2).map(|w| w[1] - w[0]))
            .filter(|&d| d > 0.0)
            .reduce(f64::min)
            .unwrap_or(1.0);
        for (o, (nx, ny), step, size) in std::mem::take(&mut self.rows) {
            let (w, h) = size.unwrap_or((0.0, pitch));
            let (sx, sy) = step.unwrap_or((w, h));
            let end = Point::new(o.x + (nx - 1.0) * sx + w, o.y + (ny - 1.0) * sy + h);
            self.guide(ROWS, PhysGeom::Rect(corners(o, end)));
        }
    }
}

/// DEF orientation as an exact rotation/mirror about the origin in chip
/// coordinates (`FW` = mirror X then rotate 90°, `FE` = mirror Y then rotate
/// 90°), with the same transform in GDS order for a `CellRef`: the CCW angle
/// applied after an optional mirror across the X axis.
fn orientation(o: &str) -> Result<(Affine2d, f64, bool)> {
    let ((a, b, c, d), angle, reflect) = match o {
        "N" => ((1.0, 0.0, 0.0, 1.0), 0.0, false),
        "W" => ((0.0, -1.0, 1.0, 0.0), 90.0, false),
        "S" => ((-1.0, 0.0, 0.0, -1.0), 180.0, false),
        "E" => ((0.0, 1.0, -1.0, 0.0), 270.0, false),
        "FN" => ((-1.0, 0.0, 0.0, 1.0), 180.0, true),
        "FS" => ((1.0, 0.0, 0.0, -1.0), 0.0, true),
        "FW" => ((0.0, 1.0, 1.0, 0.0), 90.0, true),
        "FE" => ((0.0, -1.0, -1.0, 0.0), 270.0, true),
        _ => bail!("unknown DEF orientation `{o}`"),
    };
    let matrix = Affine2d {
        a,
        b,
        c,
        d,
        tx: 0.0,
        ty: 0.0,
    };
    Ok((matrix, angle, reflect))
}

fn corners(a: Point, b: Point) -> Aabb {
    Aabb::new(a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y))
}

/// Wire `a` -> `b` of width `w`: each end goes past its point by its own
/// extension along the wire, and the sides `w / 2` either side of it.
fn segment(a: Point, ext_a: f64, b: Point, ext_b: f64, w: f64) -> Aabb {
    let dir = |d: f64| {
        if d > 0.0 {
            1.0
        } else if d < 0.0 {
            -1.0
        } else {
            0.0
        }
    };
    let (ux, uy) = (dir(b.x - a.x), dir(b.y - a.y));
    let r = corners(
        Point::new(a.x - ux * ext_a, a.y - uy * ext_a),
        Point::new(b.x + ux * ext_b, b.y + uy * ext_b),
    );
    let h = w / 2.0;
    let hx = if ux != 0.0 && uy == 0.0 { 0.0 } else { h };
    let hy = if uy != 0.0 && ux == 0.0 { 0.0 } else { h };
    Aabb::new(r.min_x - hx, r.min_y - hy, r.max_x + hx, r.max_y + hy)
}

/// `geom` under the transform `xf`.
fn placed(geom: PhysGeom, xf: Affine2d) -> PhysGeom {
    match geom {
        PhysGeom::Polygon(pts) => PhysGeom::Polygon(pts.iter().map(|&p| xf.apply(p)).collect()),
        PhysGeom::Rect(b) => PhysGeom::Rect(xf.apply_aabb(b)),
        g => g,
    }
}

fn moved(b: Aabb, dx: f64, dy: f64) -> Aabb {
    Aabb::new(b.min_x + dx, b.min_y + dy, b.max_x + dx, b.max_y + dy)
}

/// Two points make a rectangle, three or more a polygon.
fn outline(pts: Vec<Point>) -> Result<PhysGeom> {
    Ok(match pts.len() {
        2 => PhysGeom::Rect(corners(pts[0], pts[1])),
        3.. => PhysGeom::polygon(pts),
        n => bail!("a shape needs two or more points, found {n}"),
    })
}

/// Offsets of the copies in a `DO nx BY ny STEP sx sy` array.
fn offsets((nx, ny): (u32, u32), (sx, sy): (f64, f64)) -> impl Iterator<Item = (f64, f64)> {
    (0..nx).flat_map(move |i| (0..ny).map(move |j| (f64::from(i) * sx, f64::from(j) * sy)))
}

/// A name label, shown with its DEF escapes read (`u_dec\/x` as `u_dec/x`).
fn label(text: &str, pos: Point, anchor: Anchor) -> PhysGeom {
    PhysGeom::label(pos, &*unescape_def(text), anchor)
}

fn num(w: &str) -> Result<f64> {
    w.parse()
        .with_context(|| format!("expected a number, found `{w}`"))
}

/// LEF/DEF tokens borrowed from the text, one token ahead. `(`, `)` and `;`
/// stand alone and a token starting with `#` comments out the rest of the
/// line, except inside a quoted string or after a backslash; tokens keep
/// their quotes and escapes, so `a\[0\]` stays as written.
struct Lexer<'a> {
    rest: &'a str,
    ahead: Option<&'a str>,
}

impl<'a> Lexer<'a> {
    fn new(text: &'a str) -> Self {
        let mut lex = Self {
            rest: text,
            ahead: None,
        };
        lex.ahead = lex.cut();
        lex
    }

    fn peek(&self) -> Option<&'a str> {
        self.ahead
    }

    fn word(&mut self) -> Result<&'a str> {
        self.next().context("unexpected end of file")
    }

    /// The rest of the current `;`-terminated statement.
    fn stmt(&mut self) -> Stmt<'_, 'a> {
        Stmt {
            lex: self,
            done: false,
        }
    }

    /// Skips to the `END name` that closes the block just opened by `name`.
    fn skip_block(&mut self, name: &str) -> Result<()> {
        while self.word()? != "END" || self.peek() != Some(name) {}
        self.next();
        Ok(())
    }

    /// Splits the next token off `rest`.
    fn cut(&mut self) -> Option<&'a str> {
        let b = self.rest.as_bytes();
        let mut i = 0;
        loop {
            while b.get(i).is_some_and(u8::is_ascii_whitespace) {
                i += 1;
            }
            if b.get(i) != Some(&b'#') {
                break;
            }
            while b.get(i).is_some_and(|&c| c != b'\n') {
                i += 1;
            }
        }
        if i == b.len() {
            self.rest = "";
            return None;
        }
        let start = i;
        if matches!(b[i], b'(' | b')' | b';') {
            i += 1;
        } else {
            // Splits only at ASCII bytes, so never inside a UTF-8 character.
            let mut quoted = false;
            while let Some(&c) = b.get(i) {
                match c {
                    b'\\' => i += 1,
                    b'"' => quoted = !quoted,
                    b'(' | b')' | b';' if !quoted => break,
                    c if !quoted && c.is_ascii_whitespace() => break,
                    _ => {}
                }
                i += 1;
            }
            i = i.min(b.len());
        }
        let (tok, rest) = self.rest.split_at(i);
        self.rest = rest;
        Some(&tok[start..])
    }
}

impl<'a> Iterator for Lexer<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<&'a str> {
        let tok = self.ahead?;
        self.ahead = self.cut();
        Some(tok)
    }
}

/// The tokens of one `;`-terminated statement, without the `;`; dropping it
/// skips whatever of the statement is left.
struct Stmt<'l, 'a> {
    lex: &'l mut Lexer<'a>,
    done: bool,
}

impl<'a> Stmt<'_, 'a> {
    fn peek(&self) -> Option<&'a str> {
        self.lex.peek().filter(|&t| !self.done && t != ";")
    }

    fn word(&mut self) -> Result<&'a str> {
        self.next().context("unexpected end of statement")
    }

    fn num(&mut self) -> Result<f64> {
        num(self.word()?)
    }

    /// Reads `nx BY ny STEP sx sy` after `DO`.
    fn array(&mut self) -> Result<((u32, u32), (f64, f64))> {
        let nx = self.num()?;
        self.word()?; // BY
        let ny = self.num()?;
        self.word()?; // STEP
        Ok(((nx as u32, ny as u32), (self.num()?, self.num()?)))
    }
}

impl<'a> Iterator for Stmt<'_, 'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<&'a str> {
        if self.done {
            return None;
        }
        let tok = self.lex.next().filter(|&t| t != ";");
        self.done = tok.is_none();
        tok
    }
}

impl Drop for Stmt<'_, '_> {
    fn drop(&mut self) {
        while self.next().is_some() {}
    }
}
