//! Pure-Rust LEF/DEF readers producing a flat [`PhysicalLayout`] in chip
//! coordinates (`+Y` up, μm).

use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::BuildHasher;
use std::io::BufRead;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use foldhash::fast::RandomState;
use foldhash::{HashMap as FastMap, HashMapExt, HashSet as FastSet};
use hashbrown::HashTable;
use smol_str::SmolStr;

use crate::pdk::UsedLayers;
use crate::{
    Affine2d, CellRef, NO_BOX, PdkPreset, PdkStack, PhysCellDef, PhysComponentMeta, PhysGeom,
    PhysNetMeta, PhysRef, PhysShape, PhysicalLayout, chip_aabb_to_world,
};
use sililand_core::io::{open_buf_tracked, read_to_string_maybe_gz, strip_gz};
use sililand_core::name::unescape_def;
use sililand_scene::{Aabb, Anchor, LayerId, Point, Rgba};

/// Width of regular `NETS` wiring, which DEF leaves to the LEF routing rule.
const DEFAULT_WIRE_WIDTH_UM: f64 = 0.2;
/// Layer of the die area, component outlines, placement markers and instance names.
const BOUNDARY_LAYER: &str = "prBoundary";
const ORIGIN: Point = Point::new(0.0, 0.0);
/// Longest name a `SmolStr` keeps inline; a longer one is worth sharing.
const INLINE_LEN: usize = 23;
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
        let text = read_to_string_maybe_gz(path)
            .with_context(|| format!("cannot read LEF file {}", path.display()))?;
        parse_lef(&text, &mut lib)
            .with_context(|| format!("invalid LEF file {}", path.display()))?;
    }
    Ok(lib)
}

/// `load_lef` on one in-memory LEF text.
pub fn parse_lef_str(text: &str) -> Result<LefLibrary> {
    let mut lib = LefLibrary::default();
    parse_lef(text, &mut lib)?;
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

/// `load_def_with_stack` on an in-memory DEF text, titled `stem` when it
/// names no `DESIGN`.
pub fn parse_def_with_stack(
    text: &str,
    stem: &str,
    lef: Option<&LefLibrary>,
    stack: &PdkStack,
) -> Result<PhysicalLayout> {
    let mut layout = parse_def(text.as_bytes(), stem, lef, stack.clone()).map_err(|e| match e {
        DefError::Read(e) | DefError::Syntax(e) => e,
    })?;
    crate::build_indexes(&mut layout.cells, sililand_core::worker_budget());
    layout.build_die_map();
    Ok(layout)
}

fn read_def(
    path: &Path,
    lef: Option<&LefLibrary>,
    pdk: PdkStack,
    index: bool,
) -> Result<PhysicalLayout> {
    let base = strip_gz(path);
    let stem = base.file_stem().unwrap_or_default().to_string_lossy();
    let mut layout = open_buf_tracked(path)
        .map_err(DefError::from)
        .and_then(|r| parse_def(r, &stem, lef, pdk))
        .map_err(|e| match e {
            DefError::Read(e) => e.context(format!("cannot read DEF file {}", path.display())),
            DefError::Syntax(e) => e.context(format!("invalid DEF file {}", path.display())),
        })?;
    if index {
        crate::build_indexes(&mut layout.cells, sililand_core::worker_budget());
        layout.build_die_map();
    }
    Ok(layout)
}

/// Why a DEF did not load: its bytes are no UTF-8 text that could be read,
/// or the text is no DEF.
#[derive(Debug)]
enum DefError {
    Read(anyhow::Error),
    Syntax(anyhow::Error),
}

impl From<anyhow::Error> for DefError {
    fn from(e: anyhow::Error) -> Self {
        Self::Syntax(e)
    }
}

impl From<std::io::Error> for DefError {
    fn from(e: std::io::Error) -> Self {
        Self::Read(e.into())
    }
}

fn parse_def(
    src: impl BufRead,
    stem: &str,
    lef: Option<&LefLibrary>,
    pdk: PdkStack,
) -> Result<PhysicalLayout, DefError> {
    let mut b = DefBuilder {
        lef,
        dbu: 1000.0,
        boundary_layer: None,
        pdk,
        used: UsedLayers::default(),
        top: PhysCellDef::empty(stem, 1.0 / 1000.0),
        cells: Vec::new(),
        macro_cells: FastMap::new(),
        components: Vec::new(),
        long_insts: HashTable::new(),
        bare_macros: FastSet::default(),
        nets: Vec::new(),
        net_ids: HashTable::new(),
        net_pins: Vec::new(),
        hasher: RandomState::default(),
        via_ids: FastMap::new(),
        via_defs: Vec::new(),
        rows: Vec::new(),
        next_port_id: 0,
    };
    let mut title = SmolStr::new(stem);
    let (mut divider_char, mut bus_bit_chars) = ('/', ('[', ']'));
    let mut s = DefStream::new(src);
    // Each statement after its first token is read by a `Lexer` of its own.
    loop {
        // A file cut short, for instance while a flow still writes it, is not a design.
        let tok = s.token()?.context("the file ends before END DESIGN")?;
        match tok {
            "DESIGN" => title = Lexer::new(s.rest()?).stmt().word()?.into(),
            // `DIVIDERCHAR "/"` and `BUSBITCHARS "[]"`, as the names below write them.
            "DIVIDERCHAR" => {
                let mut stmt = Lexer::new(s.rest()?);
                if let Some(c) = stmt.stmt().word()?.trim_matches('"').chars().next() {
                    divider_char = c;
                }
            }
            "BUSBITCHARS" => {
                let mut stmt = Lexer::new(s.rest()?);
                let mut c = stmt.stmt().word()?.trim_matches('"').chars();
                if let (Some(open), Some(close)) = (c.next(), c.next()) {
                    bus_bit_chars = (open, close);
                }
            }
            // `UNITS DISTANCE MICRONS n`
            "UNITS" => {
                let dbu = num(Lexer::new(s.rest()?).stmt().last().unwrap_or_default())?;
                if !(dbu.is_finite() && dbu > 0.0) {
                    return Err(anyhow!("UNITS gives {dbu} database units per micron").into());
                }
                b.dbu = dbu;
                // Shapes before `UNITS` stay at the scale they were packed at.
                if b.top.shape_count() == 0 && b.top.ref_count() == 0 {
                    b.top.um_per_dbu = 1.0 / dbu;
                }
            }
            "DIEAREA" => b.die_area(Lexer::new(s.rest()?).stmt())?,
            "COMPONENTS" => section(&mut s, &mut b, "COMPONENTS", |b, st| b.component(st))?,
            "PINS" => section(&mut s, &mut b, "PINS", |b, st| b.pin(st))?,
            "NETS" => section(&mut s, &mut b, "NETS", |b, st| b.net(st, false))?,
            "SPECIALNETS" => section(&mut s, &mut b, "SPECIALNETS", |b, st| b.net(st, true))?,
            "VIAS" => section(&mut s, &mut b, "VIAS", |b, st| b.via_def(st))?,
            "BLOCKAGES" => section(&mut s, &mut b, "BLOCKAGES", |b, st| b.blockage(st))?,
            "ROW" => b.row(Lexer::new(s.rest()?).stmt())?,
            // Skipped as a block: property names such as `DESIGN` would read as statements.
            "PROPERTYDEFINITIONS" => s.skip_block("PROPERTYDEFINITIONS")?,
            // `END DESIGN` ends the file; any other `END` closes a skipped section.
            "END" => {
                if s.word()? == "DESIGN" {
                    break;
                }
            }
            _ => {
                s.rest()?;
            }
        }
    }
    // What follows `END DESIGN` is no DEF, but still has to read as text.
    while s.token()?.is_some() {}
    b.draw_rows()?;
    let mut cells = b.cells;
    let mut top = b.top;
    top.name = title.clone();
    top.settle(|c| (cells[c].has_geometry == Some(true)).then_some(cells[c].local_bbox));
    cells.push(top);
    let top_cell = cells.len() - 1;
    Ok(PhysicalLayout {
        title,
        top_cell,
        bounds: chip_aabb_to_world(cells[top_cell].local_bbox),
        layers: b.pdk.used_layers(&b.used.to_set()),
        cells,
        components: b.components,
        synthetic_components: false,
        nets: b.nets,
        divider_char,
        bus_bit_chars,
        die_map: None,
    })
}

/// Reads DEF section `name`: its `count ;` header, which `b` makes room
/// for, then each `- ... ;` entry handed to `entry`, up to its `END <SECTION>`.
fn section<'l, R: BufRead>(
    s: &mut DefStream<R>,
    b: &mut DefBuilder<'l>,
    name: &str,
    mut entry: impl for<'s> FnMut(&mut DefBuilder<'l>, Stmt<'_, 's>) -> Result<()>,
) -> Result<(), DefError> {
    let count = Lexer::new(s.rest()?).next().and_then(|w| w.parse().ok());
    b.reserve(name, count.unwrap_or(0));
    loop {
        match s.word()? {
            "-" => entry(b, Lexer::new(s.rest()?).stmt())?,
            "END" => {
                s.token()?;
                return Ok(());
            }
            _ => {
                s.rest()?;
            }
        }
    }
}

/// DEF text read through `fill_buf` / `consume`, a token or the rest of a
/// statement at a time. `text` keeps what is left of the last chunk, and
/// the text of a read that runs past it: a long line of short statements is
/// never kept whole, and a statement longer than the reader's buffer grows
/// `text` chunk by chunk, each byte checked and scanned once.
struct DefStream<R> {
    src: R,
    /// Text from `src`, handed out up to `pos`.
    text: String,
    pos: usize,
    /// The first bytes of a character the last chunk cut off.
    cut: Vec<u8>,
}

impl<R: BufRead> DefStream<R> {
    fn new(src: R) -> Self {
        Self {
            src,
            text: String::new(),
            pos: 0,
            cut: Vec::new(),
        }
    }

    /// The next token, `None` at the end of the file.
    fn token(&mut self) -> Result<Option<&str>, DefError> {
        let (mut scan, mut len, mut start) = (Scan::default(), 0, None);
        let text = self.read(|chunk| {
            for (i, &c) in chunk.iter().enumerate() {
                match (start, scan.step(c)) {
                    (None, Class::Gap) | (Some(_), Class::Word) => {}
                    (None, Class::Word) => start = Some(len + i),
                    (None, Class::Punct) => {
                        start = Some(len + i);
                        return Some(i + 1);
                    }
                    (Some(_), _) => return Some(i),
                }
            }
            len += chunk.len();
            None
        })?;
        Ok(start.map(|i| &text[i..]))
    }

    fn word(&mut self) -> Result<&str, DefError> {
        Ok(self.token()?.context("unexpected end of file")?)
    }

    /// The rest of the current statement through its `;`, or to the end of the file.
    fn rest(&mut self) -> Result<&str, DefError> {
        let mut scan = Scan::default();
        self.read(|chunk| {
            let mut i = 0;
            while let Some(&c) = chunk.get(i) {
                let plain = scan.plain(&chunk[i..]);
                if plain > 0 {
                    scan.step(chunk[i + plain - 1]);
                    i += plain;
                    continue;
                }
                i += 1;
                if scan.step(c) == Class::Punct && c == b';' {
                    return Some(i);
                }
            }
            None
        })
    }

    /// Skips to the `END name` that closes the block just opened by `name`.
    fn skip_block(&mut self, name: &str) -> Result<(), DefError> {
        let mut end = false;
        loop {
            let w = self.word()?;
            if end && w == name {
                return Ok(());
            }
            end = w == "END";
        }
    }

    /// The next text, handing what is not read yet to `end` a chunk at a
    /// time until it gives `Some(n)`: the read ends after the first `n` bytes
    /// of that chunk. Reads end next to ASCII bytes, never inside a character.
    fn read(&mut self, mut end: impl FnMut(&[u8]) -> Option<usize>) -> Result<&str, DefError> {
        // After a statement past 4 MiB, the text not read yet moves to the front
        // once it fits the usual buffer, which then drops the rest of its room.
        if self.text.capacity() > 4 << 20 && self.text.len() - self.pos <= 64 << 10 {
            self.text.drain(..self.pos);
            self.pos = 0;
            self.text.shrink_to(64 << 10);
        }
        let mut start = self.pos;
        loop {
            if let Some(n) = end(&self.text.as_bytes()[self.pos..]) {
                self.pos += n;
                return Ok(&self.text[start..self.pos]);
            }
            // Only the text of this read goes on with the next chunk.
            self.text.drain(..start);
            (start, self.pos) = (0, self.text.len());
            if !self.refill()? {
                return Ok(&self.text);
            }
        }
    }

    /// Adds the next chunk of `src` to `text`; false at the end of the file.
    fn refill(&mut self) -> Result<bool, DefError> {
        let bad = || DefError::Read(anyhow!("stream did not contain valid UTF-8"));
        let chunk = self.src.fill_buf()?;
        let n = chunk.len();
        if n == 0 {
            return if self.cut.is_empty() {
                Ok(false)
            } else {
                Err(bad())
            };
        }
        let bytes = if self.cut.is_empty() {
            chunk
        } else {
            self.cut.extend_from_slice(chunk);
            &self.cut
        };
        let text = match std::str::from_utf8(bytes) {
            Ok(text) => text,
            // The first bytes of a character cut off at the end wait for the next chunk.
            Err(e) if e.error_len().is_none() => {
                std::str::from_utf8(&bytes[..e.valid_up_to()]).expect("valid up to there")
            }
            Err(_) => return Err(bad()),
        };
        self.text.push_str(text);
        self.cut = bytes[text.len()..].to_vec();
        self.src.consume(n);
        Ok(true)
    }
}

struct DefBuilder<'l> {
    lef: Option<&'l LefLibrary>,
    /// DEF database units per micron.
    dbu: f64,
    /// `BOUNDARY_LAYER` in `pdk`, once something is drawn on it.
    boundary_layer: Option<LayerId>,
    pdk: PdkStack,
    used: UsedLayers,
    /// The top cell: its shapes, and its placements of `cells`, one per
    /// component with a LEF macro.
    top: PhysCellDef,
    /// One shared cell per placed LEF macro, before the top cell.
    cells: Vec<PhysCellDef>,
    macro_cells: FastMap<&'l str, usize>,
    components: Vec<PhysComponentMeta>,
    /// Components whose names are too long to be inline, by `name_hash`, so
    /// net pins share those names.
    long_insts: HashTable<u32>,
    /// Macro names too long to be inline that no LEF macro gives, shared.
    bare_macros: FastSet<SmolStr>,
    nets: Vec<PhysNetMeta>,
    /// `nets` joined by name, by `name_hash`.
    net_ids: HashTable<u32>,
    /// The pins of the net being read, moved to it at the end of its entry.
    net_pins: Vec<(SmolStr, SmolStr)>,
    hasher: RandomState,
    /// `VIAS` definitions by name, as positions in `via_defs`.
    via_ids: FastMap<SmolStr, usize>,
    via_defs: Vec<ViaDef>,
    /// `ROW`s as (origin, `DO` counts, `STEP`, LEF site size), drawn once
    /// all are read so a row without a site can take the pitch of the others.
    rows: Vec<Row>,
    /// Id of the next pin port drawn, which its name labels share.
    next_port_id: u32,
}

type Row = (Point, (f64, f64), Option<(f64, f64)>, Option<(f64, f64)>);

/// A `VIAS` definition: its shapes about the via origin, by layer name and
/// the layer in `pdk` once a via places it, so an unknown layer takes its id
/// in drawing order.
type ViaDef = Vec<(SmolStr, Option<LayerId>, PhysGeom)>;

/// The hash of a component or net name, for `long_insts` and `net_ids`.
fn name_hash(hasher: &RandomState, name: &str) -> u64 {
    hasher.hash_one(name)
}

impl<'l> DefBuilder<'l> {
    fn layer(&mut self, name: &str) -> LayerId {
        let layer = self.pdk.resolve_def(name);
        self.used.insert(layer);
        layer
    }

    fn push(&mut self, layer: &str, ref_id: Option<PhysRef>, geom: PhysGeom) -> Result<()> {
        let layer = self.pdk.resolve_def(layer);
        self.push_id(layer, ref_id, geom)
    }

    /// `push` on a layer already resolved.
    fn push_id(&mut self, layer: LayerId, ref_id: Option<PhysRef>, geom: PhysGeom) -> Result<()> {
        let shape = PhysShape {
            layer,
            ref_id,
            geom,
        };
        put(&mut self.top, &mut self.nets, &mut self.used, shape)
    }

    /// Room for the `n` entries the header of DEF section `name` declares; a
    /// count that cannot be had up front leaves the lists to grow as they read.
    fn reserve(&mut self, name: &str, n: usize) {
        let _ = match name {
            "COMPONENTS" => self.components.try_reserve(n),
            "NETS" | "SPECIALNETS" => {
                let (nets, hasher) = (&self.nets, &self.hasher);
                let _ = (self.net_ids)
                    .try_reserve(n, |&id| name_hash(hasher, &nets[id as usize].net_name));
                self.nets.try_reserve(n)
            }
            "VIAS" => (self.via_defs.try_reserve(n)).and(self.via_ids.try_reserve(n)),
            // The shapes grow a chunk at a time.
            _ => Ok(()),
        };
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
        let hash = name_hash(&self.hasher, name);
        let nets = &self.nets;
        if let Some(&id) = self
            .net_ids
            .find(hash, |&id| nets[id as usize].net_name == name)
        {
            return id;
        }
        let id = self.add_net(name);
        let (nets, hasher) = (&self.nets, &self.hasher);
        (self.net_ids).insert_unique(hash, id, |&id| {
            name_hash(hasher, &nets[id as usize].net_name)
        });
        id
    }

    /// Component name `c` as a net pin keeps it: a long one shares the
    /// component's own copy.
    fn pin_inst(&self, c: &str) -> SmolStr {
        if c.len() > INLINE_LEN {
            let comps = &self.components;
            let hash = name_hash(&self.hasher, c);
            if let Some(&id) = (self.long_insts).find(hash, |&id| comps[id as usize].inst_name == c)
            {
                return comps[id as usize].inst_name.clone();
            }
        }
        c.into()
    }

    /// Draws a guide shape that selects nothing on layer `(name, z, color)`,
    /// unless the stack already has a layer of that name.
    fn guide(&mut self, (name, z, color): (&str, i32, Rgba), geom: PhysGeom) -> Result<()> {
        let layer = self.pdk.resolve_def_with_default(name, z, color);
        self.used.insert(layer);
        self.top.add_shape(PhysShape {
            layer,
            ref_id: None,
            geom,
        })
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
        let boundary = self.boundary();
        self.push_id(boundary, None, geom)
    }

    /// `BOUNDARY_LAYER`, taken from `pdk` at its first use like any other layer.
    fn boundary(&mut self) -> LayerId {
        *(self.boundary_layer).get_or_insert_with(|| self.pdk.resolve_def(BOUNDARY_LAYER))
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
        let id = u32::try_from(self.components.len())
            .map_err(|_| anyhow!("more than 2^32 components"))?;
        let r = Some(PhysRef::Component(id));
        let inst_name = SmolStr::new(inst);
        let lef_macro = self.lef.and_then(|l| l.macros.get(macro_name));
        let (bbox, macro_name) = match lef_macro {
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
                // Its box comes from the macro cell once the layout is assembled.
                let place = CellRef {
                    cell_idx,
                    comp_id: Some(id),
                    origin: Point::new(xf.tx, xf.ty),
                    angle_deg,
                    reflect_x,
                    mag: 1.0,
                    array: None,
                    parent_bbox: NO_BOX,
                };
                self.top.add_ref(place, false)?;
                let outline = xf.apply_aabb(size);
                let name = PhysGeom::label(outline.center(), shown(&inst_name), Anchor::Center);
                let boundary = self.boundary();
                self.push_id(boundary, r, name)?;
                (outline, m.name.clone())
            }
            None => {
                let boundary = self.boundary();
                self.push_id(boundary, r, PhysGeom::Via(origin))?;
                let name = PhysGeom::label(origin, shown(&inst_name), Anchor::Left);
                self.push_id(boundary, r, name)?;
                let macro_name = if macro_name.len() <= INLINE_LEN {
                    macro_name.into()
                } else if let Some(shared) = self.bare_macros.get(macro_name) {
                    shared.clone()
                } else {
                    let shared = SmolStr::new(macro_name);
                    self.bare_macros.insert(shared.clone());
                    shared
                };
                (Aabb::from_point(origin), macro_name)
            }
        };
        self.components.push(PhysComponentMeta {
            id,
            inst_name,
            macro_name,
            bbox: chip_aabb_to_world(bbox),
            origin_um: origin,
            orient: orient.into(),
            has_lef_size: lef_macro.is_some(),
        });
        if inst.len() > INLINE_LEN {
            let (comps, hasher) = (&self.components, &self.hasher);
            (self.long_insts).insert_unique(name_hash(hasher, inst), id, |&id| {
                name_hash(hasher, &comps[id as usize].inst_name)
            });
        }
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

    /// Draws the shapes of one pin port at its placement, and its name at the
    /// centre of them all on each layer they use; an unplaced port draws nothing.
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
        let (mut bbox, mut layers): (Option<Aabb>, Vec<&str>) = (None, Vec::new());
        for (layer, geom) in shapes.drain(..) {
            let geom = placed(geom, xf);
            let b = geom.bbox();
            bbox = Some(bbox.map_or(b, |u| u.union(b)));
            if !layers.contains(&layer) {
                layers.push(layer);
            }
            self.push(layer, r, geom)?;
        }
        if let Some(bbox) = bbox {
            // One name per port: the view draws the copy on the first visible layer.
            let (id, text) = (self.next_port_id, SmolStr::from(&*unescape_def(pin)));
            self.next_port_id += 1;
            for layer in layers {
                let name = PhysGeom::port_label(bbox.center(), text.clone(), Anchor::Center, id);
                self.push(layer, r, name)?;
            }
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
        // `layer` resolved at its first shape.
        let mut layer_id = None;
        let mut width = DEFAULT_WIRE_WIDTH_UM;
        // The last point of the wire and its extension.
        let mut last: Option<(Point, Option<f64>)> = None;
        while let Some(w) = s.next() {
            match w {
                "+" => match s.word()? {
                    // `+ ROUTED + RECT ...` starts no wire of its own.
                    "ROUTED" | "FIXED" | "COVER" | "NOSHIELD" if s.peek() != Some("+") => {
                        let (l, w) = self.wire(&mut s, special)?;
                        (layer, layer_id, width, last) = (Some(l), None, w, None);
                    }
                    // `+ SHAPE`, `+ STYLE` and `+ MASK` belong to the wire.
                    "SHAPE" | "STYLE" | "MASK" => {
                        s.next();
                    }
                    // Special-net shapes, in absolute coordinates.
                    "RECT" | "POLYGON" => {
                        let (l, geom) = self.shape(&mut s)?;
                        self.push(l, r, geom)?;
                        layer = None;
                    }
                    // Any other option ends the wire.
                    _ => layer = None,
                },
                "NEW" => {
                    let (l, w) = self.wire(&mut s, special)?;
                    (layer, layer_id, width, last) = (Some(l), None, w, None);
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
                        let l = *layer_id.get_or_insert_with(|| self.pdk.resolve_def(l));
                        self.push_id(l, r, PhysGeom::Rect(corners(a, b)))?;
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
                            let l = *layer_id.get_or_insert_with(|| self.pdk.resolve_def(l));
                            self.push_id(l, r, PhysGeom::Rect(rect))?;
                        }
                        last = Some((p, ext));
                    }
                    // `( component pin [ + ... ] )` connection
                    None => {
                        let comp = s.next().filter(|&t| t != ")");
                        let pin = comp.and_then(|_| s.next().filter(|&t| t != ")"));
                        if let (Some(c), Some(p)) = (comp, pin) {
                            self.net_pins.push((self.pin_inst(c), p.into()));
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
        // Exactly the room of its pins, also when `NETS` adds to a `SPECIALNETS` entry.
        let pins = &mut self.nets[id as usize].pins;
        pins.reserve_exact(self.net_pins.len());
        pins.append(&mut self.net_pins);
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
        let def = self.via_ids.get(name).copied();
        for (dx, dy) in offsets(n, (sx / self.dbu, sy / self.dbu)) {
            let at = Point::new(p.x + dx, p.y + dy);
            match def {
                Some(i) => {
                    let xf = Affine2d {
                        tx: at.x,
                        ty: at.y,
                        ..rot
                    };
                    // The definition is read while the output fields grow.
                    for (layer_name, layer, geom) in &mut self.via_defs[i] {
                        let layer = *layer.get_or_insert_with(|| self.pdk.resolve_def(layer_name));
                        let shape = PhysShape {
                            layer,
                            ref_id: r,
                            geom: placed(geom.clone(), xf),
                        };
                        put(&mut self.top, &mut self.nets, &mut self.used, shape)?;
                    }
                }
                None => self.push(name, r, PhysGeom::Via(at))?,
            }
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
            .map(|(l, g)| (l, None, placed(g, shift)))
            .collect();
        match self.via_ids.get(&name) {
            Some(&i) => self.via_defs[i] = shapes,
            None => {
                self.via_ids.insert(name, self.via_defs.len());
                self.via_defs.push(shapes);
            }
        }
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
                self.guide(kind, geom)?;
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
    fn draw_rows(&mut self) -> Result<()> {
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
            self.guide(ROWS, PhysGeom::Rect(corners(o, end)))?;
        }
        Ok(())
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

/// Adds `shape` to `top`, growing the bbox of the net it belongs to.
fn put(
    top: &mut PhysCellDef,
    nets: &mut [PhysNetMeta],
    used: &mut UsedLayers,
    shape: PhysShape,
) -> Result<()> {
    if let Some(PhysRef::Net(id)) = shape.ref_id {
        let world = chip_aabb_to_world(shape.geom.bbox());
        let meta = &mut nets[id as usize];
        meta.bbox = Some(meta.bbox.map_or(world, |b| b.union(world)));
    }
    used.insert(shape.layer);
    top.add_shape(shape)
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

/// A name as its label shows it, its DEF escapes read (`u_dec\/x` as
/// `u_dec/x`); a name without escapes is shared.
fn shown(name: &SmolStr) -> SmolStr {
    match unescape_def(name) {
        Cow::Borrowed(_) => name.clone(),
        Cow::Owned(text) => text.into(),
    }
}

/// A number as written, in the file's own units. Most are integers, read
/// here a digit at a time; fractions and exponents go through `parse`.
fn num(w: &str) -> Result<f64> {
    let digits = w.strip_prefix('-').unwrap_or(w);
    if (1..=18).contains(&digits.len()) && digits.bytes().all(|c| c.is_ascii_digit()) {
        let v = (digits.bytes()).fold(0_i64, |v, c| v * 10 + i64::from(c - b'0')) as f64;
        return Ok(if digits.len() < w.len() { -v } else { v });
    }
    w.parse()
        .with_context(|| format!("expected a number, found `{w}`"))
}

/// The token rules of LEF/DEF text, a byte at a time: ASCII whitespace and a
/// `#` that starts a token, up to the end of its line, separate tokens; `(`,
/// `)` and `;` stand alone outside a quoted string; a backslash keeps the
/// next byte in its token. `Lexer::cut` and `DefStream` both cut with it.
#[derive(Default)]
struct Scan {
    in_token: bool,
    quoted: bool,
    escaped: bool,
    comment: bool,
}

/// A byte to `Scan`: between tokens, in a word, or a token of its own.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Gap,
    Word,
    Punct,
}

impl Scan {
    fn step(&mut self, c: u8) -> Class {
        let class = if self.comment {
            self.comment = c != b'\n';
            Class::Gap
        } else if self.escaped {
            self.escaped = false;
            Class::Word
        } else {
            match c {
                b'\\' => {
                    self.escaped = true;
                    Class::Word
                }
                b'"' => {
                    self.quoted = !self.quoted;
                    Class::Word
                }
                _ if self.quoted => Class::Word,
                b'(' | b')' | b';' => Class::Punct,
                b'#' if !self.in_token => {
                    self.comment = true;
                    Class::Gap
                }
                c if c.is_ascii_whitespace() => Class::Gap,
                _ => Class::Word,
            }
        };
        self.in_token = class == Class::Word;
        class
    }
    /// How many of `bytes` this scan would only take into or out of a word:
    /// none while a comment, string or escape is open, else those before the
    /// first `"`, `\\`, `#` or `;`.
    fn plain(&self, bytes: &[u8]) -> usize {
        if self.comment || self.quoted || self.escaped {
            return 0;
        }
        let hit = memchr::memchr(b';', bytes).unwrap_or(bytes.len());
        memchr::memchr3(b'"', b'\\', b'#', &bytes[..hit]).unwrap_or(hit)
    }
}

/// LEF/DEF tokens borrowed from the text, one token ahead, cut by `Scan`;
/// tokens keep their quotes and escapes, so `a\[0\]` stays as written.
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
        let mut scan = Scan::default();
        let Some(start) = b.iter().position(|&c| scan.step(c) != Class::Gap) else {
            self.rest = "";
            return None;
        };
        // A word runs up to the first byte out of it; `(`, `)` and `;` are one byte.
        let end = if scan.in_token {
            (b[start + 1..].iter())
                .position(|&c| scan.step(c) != Class::Word)
                .map_or(b.len(), |n| start + 1 + n)
        } else {
            start + 1
        };
        let (tok, rest) = self.rest.split_at(end);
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

    /// A count of copies, a whole number.
    fn count(&mut self) -> Result<u32> {
        let w = self.word()?;
        w.parse()
            .with_context(|| format!("expected a whole count, found `{w}`"))
    }

    /// Reads `nx BY ny STEP sx sy` after `DO`.
    fn array(&mut self) -> Result<((u32, u32), (f64, f64))> {
        let nx = self.count()?;
        self.word()?; // BY
        let ny = self.count()?;
        self.word()?; // STEP
        Ok(((nx, ny), (self.num()?, self.num()?)))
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

#[cfg(test)]
mod tests {
    use std::io::{self, BufReader, Read};

    use super::*;

    const SKY130_DEF: &str = include_str!("../../../fixtures/layout/alu_sky130.def");
    const ICC2_DEF: &str = include_str!("../../../fixtures/synopsys/alu_icc2.def");
    const SKY130_LEF: &str = include_str!("../../../fixtures/layout/alu_sky130.lef");
    /// A property block naming `DESIGN`, sections that end where the next one
    /// starts, escapes, a string over two lines, a comment holding `;` and `"`,
    /// and no line break after `END DESIGN`.
    const BLOCKS: &str = "VERSION 5.8 ; PROPERTYDEFINITIONS DESIGN FAB STRING \"a ; b\" ; \
        END PROPERTYDEFINITIONS\r\nDESIGN 블록 ;\nCOMPONENTS 2 ; \
        - u\\;1 blk + PROPERTY p \"x\n; y\" + PLACED ( 0 0 ) N ; \
        - net#2 blk + PLACED ( 5 5 ) S ; END COMPONENTS PINS 0 ; END PINS\n\
        NETS 1 ; - n\\\"1 ( u\\;1 a ) + ROUTED met1 ( 0 0 ) ( 10 * ) ; END NETS # done ; \"\n\
        END DESIGN";

    /// `text` handed out `chunk` bytes per `fill_buf`.
    fn stream(text: &[u8], chunk: usize) -> DefStream<BufReader<&[u8]>> {
        DefStream::new(BufReader::with_capacity(chunk, text))
    }

    fn parse(src: impl BufRead, lef: Option<&LefLibrary>) -> Result<PhysicalLayout, DefError> {
        parse_def(src, "stem", lef, PdkStack::from_preset(PdkPreset::Sky130))
    }

    /// `Lexer::cut` as it was before `Scan`, the reference for the token rules.
    fn old_cut(rest: &mut &str) -> Option<String> {
        let b = rest.as_bytes();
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
            *rest = "";
            return None;
        }
        let start = i;
        if matches!(b[i], b'(' | b')' | b';') {
            i += 1;
        } else {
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
        let tok = rest[start..i].to_owned();
        *rest = &rest[i..];
        Some(tok)
    }

    /// Pseudo-random texts of the pieces the token rules tell apart.
    fn tricky_texts() -> Vec<String> {
        const PIECES: [&str; 15] = [
            "a", "END", " ", "\n", "\r\n", "\t", "#", "\"", "\\", "(", ")", ";", "한", "-", "x#",
        ];
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as usize
        };
        (0..3000)
            .map(|_| {
                let len = next() % 24;
                (0..len).map(|_| PIECES[next() % PIECES.len()]).collect()
            })
            .collect()
    }

    #[test]
    fn scan_cuts_the_tokens_the_lexer_always_cut() {
        for text in tricky_texts() {
            let mut rest = text.as_str();
            let want: Vec<String> = std::iter::from_fn(|| old_cut(&mut rest)).collect();
            assert_eq!(Lexer::new(&text).collect::<Vec<_>>(), want, "{text:?}");
            for chunk in 1..=3 {
                let mut s = stream(text.as_bytes(), chunk);
                let got: Vec<String> =
                    std::iter::from_fn(|| s.token().unwrap().map(str::to_owned)).collect();
                assert_eq!(got, want, "{text:?} in {chunk}-byte chunks");
            }
        }
    }

    #[test]
    fn stream_frames_statements_as_the_lexer_reads_them() {
        let texts = tricky_texts();
        let fixtures = [SKY130_DEF, ICC2_DEF, BLOCKS];
        for text in texts.iter().map(String::as_str).chain(fixtures) {
            // A first token, then the rest of its statement, as `parse_def` reads them.
            let mut lex = Lexer::new(text);
            let want: Vec<(String, Vec<String>)> = std::iter::from_fn(|| {
                let first = lex.next()?.to_owned();
                Some((first, lex.stmt().map(str::to_owned).collect()))
            })
            .collect();
            for chunk in [1, 2, 3, 64 * 1024] {
                let mut s = stream(text.as_bytes(), chunk);
                let got: Vec<(String, Vec<String>)> = std::iter::from_fn(|| {
                    let first = s.token().unwrap()?.to_owned();
                    let mut lex = Lexer::new(s.rest().unwrap());
                    Some((first, lex.stmt().map(str::to_owned).collect()))
                })
                .collect();
                assert_eq!(got, want, "{text:?} in {chunk}-byte chunks");
            }
        }
    }

    #[test]
    fn every_chunk_size_parses_alike() {
        let mut lef = LefLibrary::default();
        parse_lef(SKY130_LEF, &mut lef).unwrap();
        for (text, lef) in [
            (SKY130_DEF, Some(&lef)),
            (ICC2_DEF, Some(&lef)),
            (BLOCKS, None),
        ] {
            let whole = parse(text.as_bytes(), lef).unwrap();
            assert_eq!(whole.cells[whole.top_cell].has_geometry, Some(true));
            let want = format!("{whole:?}");
            for chunk in 1..=9 {
                let got = parse(BufReader::with_capacity(chunk, text.as_bytes()), lef).unwrap();
                assert_eq!(format!("{got:?}"), want, "{chunk}-byte chunks");
            }
        }
        let blocks = parse(BLOCKS.as_bytes(), None).unwrap();
        assert_eq!(blocks.title, "블록");
        let names: Vec<&str> = blocks
            .components
            .iter()
            .map(|c| c.inst_name.as_str())
            .collect();
        assert_eq!(names, [r"u\;1", "net#2"]);
        assert_eq!(blocks.nets[0].net_name, r#"n\"1"#);
        assert_eq!(blocks.nets[0].pins, [(r"u\;1".into(), "a".into())]);
    }

    #[test]
    fn text_grows_to_one_statement_only() {
        // One special net of 4001 wires past 64 KiB, read 7 bytes at a time.
        let wire = " NEW met1 200 ( 0 0 ) ( 9 * )";
        let entry = format!(
            "- VDD + ROUTED met1 200 ( 0 0 ) ( 9 * ){} ;",
            wire.repeat(4000)
        );
        assert!(entry.len() > 64 * 1024);
        let def = format!("DESIGN g ;\nSPECIALNETS 1 ;\n{entry}\nEND SPECIALNETS\nEND DESIGN\n");
        let layout = parse(BufReader::with_capacity(7, def.as_bytes()), None).unwrap();
        assert_eq!(layout.cells[layout.top_cell].shape_count(), 4001);
        let mut s = stream(def.as_bytes(), 7);
        for want in ["DESIGN", "SPECIALNETS"] {
            assert_eq!(s.token().unwrap(), Some(want));
            s.rest().unwrap();
        }
        assert_eq!(s.token().unwrap(), Some("-"));
        assert_eq!(s.rest().unwrap(), &entry[1..]);
        assert_eq!(s.token().unwrap(), Some("END"));

        // A line of 100,000 short statements is never held whole.
        let line = "- u blk + PLACED ( 0 0 ) N ; ".repeat(100_000);
        let mut s = stream(line.as_bytes(), 64 * 1024);
        while s.token().unwrap().is_some() {
            s.rest().unwrap();
        }
        assert!(s.text.capacity() <= 2 * 64 * 1024, "{}", s.text.capacity());
    }

    /// Fails every read, as a disk gone in the middle of a file.
    struct Gone;

    impl Read for Gone {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("the disk went away"))
        }
    }

    fn cause(e: anyhow::Error) -> String {
        e.root_cause().to_string()
    }

    #[test]
    fn read_failures_stay_apart_from_syntax_errors() {
        let ok = "DESIGN e ;\nCOMPONENTS 1 ;\n- u_한 blk + PLACED ( 0 0 ) N ;\nEND COMPONENTS\nEND DESIGN\n"
            .as_bytes();
        let korean = ok.iter().position(|&c| c >= 0x80).unwrap();
        let mut broken = ok.to_vec();
        broken.remove(korean + 1);
        let trailing = [ok, b"# \xed\x95"].concat();
        for chunk in 1..=4 {
            let read = |bytes: &[u8]| parse(BufReader::with_capacity(chunk, bytes), None);
            read(ok).unwrap();
            for bad in [&broken, &trailing] {
                match read(bad) {
                    Err(DefError::Read(e)) => {
                        assert_eq!(cause(e), "stream did not contain valid UTF-8")
                    }
                    r => panic!("{chunk}: {r:?}"),
                }
            }
            // The disk goes inside a name, and after `END DESIGN`.
            for end in [korean, ok.len()] {
                match parse(BufReader::with_capacity(chunk, ok[..end].chain(Gone)), None) {
                    Err(DefError::Read(e)) => assert_eq!(cause(e), "the disk went away"),
                    r => panic!("{chunk}: {r:?}"),
                }
            }
        }
        let syntax: [(&[u8], &str); 4] = [
            (&ok[..ok.len() - 11], "the file ends before END DESIGN"),
            (b"DESIGN e ;\nEND", "unexpected end of file"),
            (b"PROPERTYDEFINITIONS DESIGN", "unexpected end of file"),
            (b"DESIGN ;", "unexpected end of statement"),
        ];
        for (text, want) in syntax {
            match parse(text, None) {
                Err(DefError::Syntax(e)) => assert_eq!(cause(e), want),
                r => panic!("{r:?}"),
            }
        }
    }
}
