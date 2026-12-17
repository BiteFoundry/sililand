//! Pure-Rust streaming SEMI P39 OASIS (`.oas` / `.oasis`) physical layout loader:
//! records stream into the same lazy, hierarchical `PhysicalLayout` as GDSII, in
//! authentic chip coordinates (`+Y` up, μm).

use std::io::{BufRead, Read};
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use flate2::bufread::DeflateDecoder;
use foldhash::{HashMap, HashMapExt};
use smol_str::SmolStr;

use crate::gds::{RawCell, RefNames, build_physical_layout, manhattan_rect, ribbon_polygon};
use crate::{
    ArrayGrid, CellRef, NO_BOX, PdkPreset, PdkStack, PhysGeom, PhysShape, PhysicalLayout,
    RepeatedGeom,
};
use sililand_core::io::{finish_gz, is_gz, open_buf_tracked};
use sililand_scene::{Aabb, Anchor, LayerId, Point};

const MAGIC: &[u8; 13] = b"%SEMI-OASIS\r\n";

pub fn load_oasis(path: &Path, top: Option<&str>, pdk: PdkPreset) -> Result<PhysicalLayout> {
    read_oasis(path, top, PdkStack::from_preset(pdk), true)
}

/// `load_oasis` without the per-cell indexes, for whole-layout export.
pub fn load_oasis_unindexed(
    path: &Path,
    top: Option<&str>,
    pdk: PdkPreset,
) -> Result<PhysicalLayout> {
    read_oasis(path, top, PdkStack::from_preset(pdk), false)
}

/// `load_oasis` on a copy of `stack`, such as a `--layer-map`, so the file's
/// unknown layers stay out of `stack`.
pub fn load_oasis_with_stack(
    path: &Path,
    top: Option<&str>,
    stack: &PdkStack,
) -> Result<PhysicalLayout> {
    read_oasis(path, top, stack.clone(), true)
}

/// `load_oasis_unindexed` on a copy of `stack`.
pub fn load_oasis_unindexed_with_stack(
    path: &Path,
    top: Option<&str>,
    stack: &PdkStack,
) -> Result<PhysicalLayout> {
    read_oasis(path, top, stack.clone(), false)
}

/// `load_oasis_with_stack` on in-memory OASIS bytes, with `name` standing in
/// for the file path.
pub fn parse_oasis_with_stack(
    bytes: &[u8],
    name: &str,
    top: Option<&str>,
    stack: &PdkStack,
) -> Result<PhysicalLayout> {
    let mut stack = stack.clone();
    let raw = Reader::new(bytes, &mut stack).read()?;
    build_physical_layout(raw, Path::new(name), top, stack, true, "OASIS")
}

fn read_oasis(
    path: &Path,
    top: Option<&str>,
    mut stack: PdkStack,
    index: bool,
) -> Result<PhysicalLayout> {
    let raw = open_buf_tracked(path)
        .map_err(anyhow::Error::from)
        .and_then(|mut r| {
            let cells = Reader::new(&mut r, &mut stack).read()?;
            finish_gz(&mut r, is_gz(path))?;
            Ok(cells)
        })
        .map_err(|e| anyhow!("failed to read OASIS file {}: {e:#}", path.display()))?;
    build_physical_layout(raw, path, top, stack, index, "OASIS")
}

/// A cell or text name: inline, or a reference number into the `CELLNAME` /
/// `TEXTSTRING` table, which may only be complete at `END`.
#[derive(Clone)]
enum NameRef {
    Inline(SmolStr),
    RefNum(u64),
}

/// A repetition's placements as DBU offsets from the element's position.
#[derive(Clone)]
enum Rep {
    /// Instance `(c, r)` at `c * col + r * row`, both per-step parent vectors.
    Grid {
        cols: u32,
        rows: u32,
        col: (i64, i64),
        row: (i64, i64),
    },
    /// Every offset, starting with `(0, 0)`.
    List(Vec<(i64, i64)>),
}

/// Where a listed repetition puts its element; `(0, 0)` alone otherwise, a
/// grid being kept whole ([`Reader::grid`]).
fn offsets(rep: Option<&Rep>) -> &[(i64, i64)] {
    match rep {
        Some(Rep::List(v)) => v,
        _ => &[(0, 0)],
    }
}

/// The modal variables: `CELL` resets them to absolute mode, zero positions and
/// everything else undefined.
#[derive(Default)]
struct Modals {
    relative: bool,
    placement_xy: (i64, i64),
    text_xy: (i64, i64),
    geom_xy: (i64, i64),
    /// The placement cell, as its position in `Reader::ref_names`.
    cell: Option<u32>,
    text: Option<NameRef>,
    layer: Option<u64>,
    datatype: Option<u64>,
    textlayer: Option<u64>,
    texttype: Option<u64>,
    width: Option<u64>,
    height: Option<u64>,
    polygon: Option<Vec<(i64, i64)>>,
    path: Option<Vec<(i64, i64)>>,
    halfwidth: Option<u64>,
    start_ext: Option<i64>,
    end_ext: Option<i64>,
    ctrapezoid: Option<u64>,
    rep: Option<Rep>,
}

/// Modal variable `name`, which an earlier record must have set.
fn modal<T: Clone>(v: &Option<T>, name: &str) -> Result<T> {
    v.clone()
        .with_context(|| format!("modal variable {name} is undefined"))
}

/// A cell as read; its names are filled in once the tables are known.
struct Cell {
    name: NameRef,
    raw: RawCell,
    /// Labels by their place in `raw.cell.spilled`, and their text.
    texts: Vec<(usize, NameRef)>,
}

/// The byte stream: the file, or a `C-BLOCK`'s inflated records until they run out.
struct Src<R> {
    file: R,
    /// Bytes read from `file`.
    pos: u64,
    /// Inflated bytes, the next one to read, and the block's offset in the file.
    block: Option<(Vec<u8>, usize, u64)>,
    /// The buffer of the last block read, for the next one.
    spare: Vec<u8>,
}

impl<R: BufRead> Src<R> {
    fn byte(&mut self) -> Result<u8> {
        if let Some((bytes, at, start)) = &mut self.block {
            if let Some(&b) = bytes.get(*at) {
                *at += 1;
                return Ok(b);
            }
            bail!("truncated record at end of C-BLOCK at byte {start}");
        }
        let Some(&b) = self.file.fill_buf()?.first() else {
            bail!("the file ends before its END record");
        };
        self.file.consume(1);
        self.pos += 1;
        Ok(b)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut a = [0; N];
        for b in &mut a {
            *b = self.byte()?;
        }
        Ok(a)
    }

    /// Whether the next byte comes from a `C-BLOCK`; a used-up block returns to the file.
    fn in_block(&mut self) -> bool {
        if let Some((bytes, ..)) = self.block.take_if(|(bytes, at, _)| *at >= bytes.len()) {
            self.spare = bytes;
        }
        self.block.is_some()
    }

    /// 7-bit LEB128 `unsigned-integer` of at most 64 bits.
    fn uint(&mut self) -> Result<u64> {
        self.leb128(false)
    }

    /// `uint`, in at most 10 bytes unless `any_length`: KLayout writes the `END`
    /// padding length as `0x80 ... 0x00`, a zero spread over many bytes.
    fn leb128(&mut self, any_length: bool) -> Result<u64> {
        let mut v = 0u64;
        let mut shift = 0u32;
        loop {
            let b = self.byte()?;
            let bits = u64::from(b & 0x7f);
            if bits != 0 {
                if shift >= 64 || (bits << shift) >> shift != bits {
                    bail!("unsigned-integer overflows 64 bits");
                }
                v |= bits << shift;
            }
            if b & 0x80 == 0 {
                return Ok(v);
            }
            shift += 7;
            if !any_length && shift == 70 {
                bail!("unsigned-integer is longer than 10 bytes");
            }
        }
    }

    /// `signed-integer` (and `1-delta`): sign in bit 0, magnitude above it.
    fn sint(&mut self) -> Result<i64> {
        let u = self.uint()?;
        let mag = (u >> 1) as i64;
        Ok(if u & 1 == 1 { -mag } else { mag })
    }

    fn real(&mut self) -> Result<f64> {
        let t = self.uint()?;
        self.real_of(t)
    }

    /// A `real` of type `t`: whole, reciprocal and ratio forms, each with either
    /// sign, then IEEE-754 `f32` / `f64` little-endian.
    fn real_of(&mut self, t: u64) -> Result<f64> {
        let sign = if t % 2 == 1 { -1.0 } else { 1.0 };
        Ok(match t {
            0 | 1 => sign * self.uint()? as f64,
            2..=5 => {
                let num = if t >= 4 { self.uint()? as f64 } else { 1.0 };
                let den = self.uint()?;
                if den == 0 {
                    bail!("real has a zero denominator");
                }
                sign * num / den as f64
            }
            6 => f64::from(f32::from_le_bytes(self.array()?)),
            7 => f64::from_le_bytes(self.array()?),
            _ => bail!("real type {t} is not 0..=7"),
        })
    }

    fn string(&mut self) -> Result<SmolStr> {
        let n = self.uint()?;
        let bytes = (0..n).map(|_| self.byte()).collect::<Result<Vec<u8>>>()?;
        Ok(SmolStr::new(String::from_utf8_lossy(&bytes)))
    }

    fn skip(&mut self, n: u64) -> Result<()> {
        for _ in 0..n {
            self.byte()?;
        }
        Ok(())
    }

    fn skip_string(&mut self) -> Result<()> {
        let n = self.uint()?;
        self.skip(n)
    }

    /// `2-delta`: E / N / W / S in the low 2 bits.
    fn delta2(&mut self) -> Result<(i64, i64)> {
        let u = self.uint()?;
        Ok(dir(u & 3, (u >> 2) as i64))
    }

    /// `3-delta`: one of 8 directions in the low 3 bits.
    fn delta3(&mut self) -> Result<(i64, i64)> {
        let u = self.uint()?;
        Ok(dir(u & 7, (u >> 3) as i64))
    }

    /// `g-delta`: an 8-way form (bit 0 clear), or `x` with its sign in bit 1
    /// followed by a `signed-integer` `y`.
    fn gdelta(&mut self) -> Result<(i64, i64)> {
        let u = self.uint()?;
        if u & 1 == 0 {
            return Ok(dir((u >> 1) & 7, (u >> 4) as i64));
        }
        let x = (u >> 2) as i64;
        Ok((if u & 2 != 0 { -x } else { x }, self.sint()?))
    }

    /// A `point-list` from `(0, 0)`: that point, then one per delta. Types 0 / 1
    /// alternate horizontal and vertical `1-delta`s, and only a `POLYGON` gets
    /// their implied closing corner.
    fn point_list(&mut self, polygon: bool) -> Result<Vec<(i64, i64)>> {
        let t = self.uint()?;
        let n = self.uint()?;
        let (mut p, mut v) = ((0i64, 0i64), (0i64, 0i64));
        let mut pts = vec![p];
        for i in 0..n {
            let d = match t {
                0 | 1 => {
                    let d = self.sint()?;
                    if (i % 2 == 0) == (t == 0) {
                        (d, 0)
                    } else {
                        (0, d)
                    }
                }
                2 => self.delta2()?,
                3 => self.delta3()?,
                4 => self.gdelta()?,
                5 => {
                    let g = self.gdelta()?;
                    v = (v.0 + g.0, v.1 + g.1);
                    v
                }
                _ => bail!("point-list type {t} is not 0..=5"),
            };
            p = (p.0 + d.0, p.1 + d.1);
            pts.push(p);
        }
        if polygon && t <= 1 {
            pts.push(if (n % 2 == 0) == (t == 0) {
                (0, p.1)
            } else {
                (p.0, 0)
            });
        }
        Ok(pts)
    }

    /// A repetition dimension `n`, which stands for `n + 2` placements.
    fn dim(&mut self) -> Result<u32> {
        let n = self.uint()?;
        n.checked_add(2)
            .and_then(|n| u32::try_from(n).ok())
            .with_context(|| format!("repetition dimension {n} is too large"))
    }

    /// A `repetition` of type 0..=11; type 0 reuses `last`, every other one becomes it.
    fn repetition(&mut self, last: &mut Option<Rep>) -> Result<Rep> {
        let t = self.uint()?;
        let rep = match t {
            0 => return modal(last, "repetition"),
            1 | 8 => {
                let (cols, rows) = (self.dim()?, self.dim()?);
                let (col, row) = if t == 1 {
                    ((self.uint()? as i64, 0), (0, self.uint()? as i64))
                } else {
                    (self.gdelta()?, self.gdelta()?)
                };
                Rep::Grid {
                    cols,
                    rows,
                    col,
                    row,
                }
            }
            2 | 9 => {
                let cols = self.dim()?;
                let col = if t == 2 {
                    (self.uint()? as i64, 0)
                } else {
                    self.gdelta()?
                };
                Rep::Grid {
                    cols,
                    rows: 1,
                    col,
                    row: (0, 0),
                }
            }
            3 => {
                let rows = self.dim()?;
                Rep::Grid {
                    cols: 1,
                    rows,
                    col: (0, 0),
                    row: (0, self.uint()? as i64),
                }
            }
            4..=7 | 10 | 11 => {
                let n = self.dim()?;
                let grid = if matches!(t, 5 | 7 | 11) {
                    self.uint()? as i64
                } else {
                    1
                };
                let mut p = (0, 0);
                let mut list = vec![p];
                for _ in 1..n {
                    let d = match t {
                        4 | 5 => (self.uint()? as i64, 0),
                        6 | 7 => (0, self.uint()? as i64),
                        _ => self.gdelta()?,
                    };
                    p = (p.0 + d.0 * grid, p.1 + d.1 * grid);
                    list.push(p);
                }
                Rep::List(list)
            }
            _ => bail!("repetition type {t} is not 0..=11"),
        };
        *last = Some(rep.clone());
        Ok(rep)
    }

    /// A record's `(x, y)`, each read when its info bit (`x_bit`, then `x_bit >> 1`)
    /// is set, as an offset from `xy` in relative mode, else the modal `xy`.
    fn xy(
        &mut self,
        info: u8,
        x_bit: u8,
        relative: bool,
        xy: &mut (i64, i64),
    ) -> Result<(i64, i64)> {
        for (bit, v) in [(x_bit, &mut xy.0), (x_bit >> 1, &mut xy.1)] {
            if info & bit != 0 {
                let d = self.sint()?;
                *v = if relative { *v + d } else { d };
            }
        }
        Ok(*xy)
    }

    /// One of the 6 `(strict, offset)` table-offset pairs `START` or `END` holds.
    fn tables(&mut self) -> Result<()> {
        for _ in 0..12 {
            self.uint()?;
        }
        Ok(())
    }

    /// Inflates a `C-BLOCK` (after its record ID), whose records are read next.
    fn cblock(&mut self) -> Result<()> {
        let kind = self.uint()?;
        if kind != 0 {
            bail!("C-BLOCK compression type {kind} is not 0 (DEFLATE)");
        }
        let (uncomp, comp) = (self.uint()?, self.uint()?);
        let start = self.pos;
        let mut bytes = std::mem::take(&mut self.spare);
        bytes.clear();
        // Only room asked for: a declared size past memory shows as a length mismatch.
        let _ = bytes.try_reserve(usize::try_from(uncomp).unwrap_or(usize::MAX));
        // Bounded so the decoder cannot read ahead into the records after the block,
        // and inflates no more than one byte past the declared size.
        let mut inflate = DeflateDecoder::new(self.file.by_ref().take(comp));
        (&mut inflate)
            .take(uncomp.saturating_add(1))
            .read_to_end(&mut bytes)
            .context("C-BLOCK holds invalid DEFLATE data")?;
        if bytes.len() as u64 > uncomp {
            bail!("C-BLOCK inflates to more than the declared {uncomp} bytes");
        }
        if inflate.total_in() != comp {
            bail!(
                "C-BLOCK DEFLATE data is {} bytes, not the declared {comp}",
                inflate.total_in()
            );
        }
        if bytes.len() as u64 != uncomp {
            bail!(
                "C-BLOCK inflates to {} bytes, not the declared {uncomp}",
                bytes.len()
            );
        }
        self.pos += comp;
        self.block = Some((bytes, 0, start));
        Ok(())
    }
}

/// `m` toward direction `d`: E, N, W, S, NE, NW, SW, SE.
fn dir(d: u64, m: i64) -> (i64, i64) {
    match d {
        0 => (m, 0),
        1 => (0, m),
        2 => (-m, 0),
        3 => (0, -m),
        4 => (m, m),
        5 => (-m, m),
        6 => (-m, -m),
        _ => (m, -m),
    }
}

/// An element's outline (`RECTANGLE` .. `CTRAPEZOID`) or `PATH` centerline in DBU,
/// relative to its position.
enum Shape {
    /// A `RECTANGLE`'s width and height.
    Rect(i64, i64),
    Outline(Vec<(i64, i64)>),
    Path {
        pts: Vec<(i64, i64)>,
        hw: i64,
        ext: (i64, i64),
    },
}

struct Reader<'a, R> {
    src: Src<R>,
    stack: &'a mut PdkStack,
    /// Micrometers per database unit.
    dbu: f64,
    tables_at_end: bool,
    m: Modals,
    cells: Vec<Cell>,
    cellnames: HashMap<u64, SmolStr>,
    textstrings: HashMap<u64, SmolStr>,
    /// The next implicit `CELLNAME` and `TEXTSTRING` reference numbers.
    next_names: (u64, u64),
    /// The names placements use; a reference number's name is set at `END`.
    ref_names: RefNames,
    /// The position in `ref_names` of each placement reference number.
    ref_ids: HashMap<u64, u32>,
}

impl<'a, R: BufRead> Reader<'a, R> {
    fn new(file: R, stack: &'a mut PdkStack) -> Self {
        Self {
            src: Src {
                file,
                pos: 0,
                block: None,
                spare: Vec::new(),
            },
            stack,
            dbu: 1.0,
            tables_at_end: false,
            m: Modals::default(),
            cells: Vec::new(),
            cellnames: HashMap::new(),
            textstrings: HashMap::new(),
            next_names: (0, 0),
            ref_names: RefNames::default(),
            ref_ids: HashMap::new(),
        }
    }

    /// Reads the magic, `START` and every record up to `END`, and the
    /// names the placements use.
    fn read(mut self) -> Result<(Vec<RawCell>, Vec<SmolStr>)> {
        if &self.src.array::<13>()? != MAGIC {
            bail!("not an OASIS file: it does not start with %SEMI-OASIS");
        }
        if self.src.byte()? != 1 {
            bail!("no START record after the magic");
        }
        let version = self.src.string()?;
        if version != "1.0" {
            bail!("OASIS version {version} is not 1.0");
        }
        let unit = self.src.real()?;
        if !(unit > 0.0 && unit.is_finite()) {
            bail!("START unit {unit} is not a positive number of DBU per micron");
        }
        self.dbu = 1.0 / unit;
        match self.src.uint()? {
            0 => self.src.tables()?,
            1 => self.tables_at_end = true,
            f => bail!("START offset-flag {f} is not 0 or 1"),
        }
        loop {
            let in_block = self.src.in_block();
            let pos = self.src.pos;
            let block = self.src.block.as_ref().map(|b| (b.1, b.2));
            let id = self.src.byte()?;
            let end = self.record(id, in_block).with_context(|| match block {
                Some((at, start)) => {
                    format!("record {id} at byte {at} of the C-BLOCK at byte {start}")
                }
                None => format!("record {id} at byte {pos}"),
            })?;
            if end {
                return self.resolve();
            }
        }
    }

    /// Reads record `id`'s fields; true at `END`.
    fn record(&mut self, id: u8, in_block: bool) -> Result<bool> {
        match id {
            0 | 29 => {}
            2 if in_block => bail!("END inside a C-BLOCK"),
            2 => {
                self.end()?;
                return Ok(true);
            }
            3..=6 => {
                let name = self.src.string()?;
                let (table, next) = if id <= 4 {
                    (&mut self.cellnames, &mut self.next_names.0)
                } else {
                    (&mut self.textstrings, &mut self.next_names.1)
                };
                let n = if id % 2 == 1 {
                    *next += 1;
                    *next - 1
                } else {
                    self.src.uint()?
                };
                table.insert(n, name);
            }
            // PROPNAME / PROPSTRING, then an explicit reference number on even IDs.
            7..=10 => {
                self.src.skip_string()?;
                if id.is_multiple_of(2) {
                    self.src.uint()?;
                }
            }
            // LAYERNAME: name, layer and datatype intervals.
            11 | 12 => {
                self.src.skip_string()?;
                for _ in 0..2 {
                    let n = match self.src.uint()? {
                        0 => 0,
                        1..=3 => 1,
                        4 => 2,
                        t => bail!("interval type {t} is not 0..=4"),
                    };
                    for _ in 0..n {
                        self.src.uint()?;
                    }
                }
            }
            13 | 14 => {
                let name = if id == 13 {
                    NameRef::RefNum(self.src.uint()?)
                } else {
                    NameRef::Inline(self.src.string()?)
                };
                self.cells.push(Cell {
                    name,
                    raw: RawCell::new(self.dbu),
                    texts: Vec::new(),
                });
                self.m = Modals::default();
            }
            15 | 16 => self.m.relative = id == 16,
            17 | 18 => self.placement(id)?,
            19 => self.text()?,
            20..=26 => self.geometry(id)?,
            27 => bail!("CIRCLE records are not supported"),
            28 => self.property()?,
            // XNAME: attribute, string, and an explicit reference number on 31.
            30 | 31 => {
                self.src.uint()?;
                self.src.skip_string()?;
                if id == 31 {
                    self.src.uint()?;
                }
            }
            // XELEMENT: attribute and string.
            32 => {
                self.src.uint()?;
                self.src.skip_string()?;
            }
            33 => self.xgeometry()?,
            34 if in_block => bail!("nested C-BLOCK"),
            34 => self.src.cblock()?,
            _ => bail!("unknown record type"),
        }
        Ok(false)
    }

    /// `END`: the tables when `START` deferred them, padding, the validation scheme
    /// and its optional 4-byte signature, 256 bytes in all.
    fn end(&mut self) -> Result<()> {
        let start = self.src.pos - 1;
        if self.tables_at_end {
            self.src.tables()?;
        }
        let padding = self.src.leb128(true)?;
        self.src.skip(padding)?;
        match self.src.uint()? {
            0 => {}
            1 | 2 => {
                self.src.array::<4>()?;
            }
            s => bail!("validation scheme {s} is not 0, 1 or 2"),
        }
        let len = self.src.pos - start;
        if len != 256 {
            bail!("END record is {len} bytes, not 256");
        }
        Ok(())
    }

    fn cell(&mut self) -> Result<&mut Cell> {
        self.cells.last_mut().context("element outside a CELL")
    }

    fn um(&self, (x, y): (i64, i64)) -> Point {
        Point::new(x as f64 * self.dbu, y as f64 * self.dbu)
    }

    /// A grid repetition in μm, kept whole however many places it names.
    fn grid(&self, rep: Option<&Rep>) -> Option<ArrayGrid> {
        match *rep? {
            Rep::Grid {
                cols,
                rows,
                col,
                row,
            } => Some(ArrayGrid {
                cols,
                rows,
                col_step: self.um(col),
                row_step: self.um(row),
            }),
            Rep::List(_) => None,
        }
    }

    /// The display layer of an OASIS pair; numbers past `i16` become `L{layer}/{datatype}`.
    fn layer(&mut self, layer: u64, datatype: u64) -> LayerId {
        match (i16::try_from(layer), i16::try_from(datatype)) {
            (Ok(l), Ok(d)) => self.stack.resolve_gds(l, d),
            _ => self.stack.resolve_def(&format!("L{layer}/{datatype}")),
        }
    }

    fn rep(&mut self, present: bool) -> Result<Option<Rep>> {
        if !present {
            return Ok(None);
        }
        self.src.repetition(&mut self.m.rep).map(Some)
    }

    /// `PLACEMENT` 17 (`CNXYRAAF`) or 18 (`CNXYRMAF`, magnification and angle
    /// before `x` / `y`). A regular repetition stays one lazy `ArrayGrid`.
    fn placement(&mut self, id: u8) -> Result<()> {
        let info = self.src.byte()?;
        if info & 0x80 != 0 {
            self.m.cell = Some(if info & 0x40 != 0 {
                let n = self.src.uint()?;
                match self.ref_ids.get(&n) {
                    Some(&id) => id,
                    None => {
                        let id = self.ref_names.later()?;
                        self.ref_ids.insert(n, id);
                        id
                    }
                }
            } else {
                self.ref_names.intern(&self.src.string()?)?
            });
        }
        let name_id = modal(&self.m.cell, "placement-cell")?;
        let (mag, angle) = if id == 17 {
            (1.0, f64::from((info >> 1) & 3) * 90.0)
        } else {
            let mag = if info & 0x04 != 0 {
                self.src.real()?
            } else {
                1.0
            };
            let angle = if info & 0x02 != 0 {
                self.src.real()?
            } else {
                0.0
            };
            (mag, angle)
        };
        if !(mag > 0.0 && mag.is_finite()) {
            bail!("PLACEMENT magnification {mag} is not positive");
        }
        let (x, y) = self
            .src
            .xy(info, 0x20, self.m.relative, &mut self.m.placement_xy)?;
        let rep = self.rep(info & 0x08 != 0)?;
        // The child by its name's number until the layout resolves it.
        let place = |origin, array| CellRef {
            cell_idx: name_id as usize,
            comp_id: None,
            origin,
            angle_deg: angle,
            reflect_x: info & 1 != 0,
            mag,
            array,
            parent_bbox: NO_BOX,
        };
        let refs: Vec<CellRef> = match self.grid(rep.as_ref()) {
            Some(grid) => vec![place(self.um((x, y)), Some(Box::new(grid)))],
            None => offsets(rep.as_ref())
                .iter()
                .map(|&(dx, dy)| place(self.um((x + dx, y + dy)), None))
                .collect(),
        };
        let cell = self.cell()?;
        cell.raw.elems += 1;
        for r in refs {
            cell.raw.cell.add_ref(r, false)?;
        }
        Ok(())
    }

    /// `TEXT` (`0CNXYRTL`): string, textlayer, texttype, `x`, `y`, repetition.
    fn text(&mut self) -> Result<()> {
        let info = self.src.byte()?;
        if info & 0x40 != 0 {
            self.m.text = Some(if info & 0x20 != 0 {
                NameRef::RefNum(self.src.uint()?)
            } else {
                NameRef::Inline(self.src.string()?)
            });
        }
        let text = modal(&self.m.text, "text-string")?;
        if info & 0x01 != 0 {
            self.m.textlayer = Some(self.src.uint()?);
        }
        if info & 0x02 != 0 {
            self.m.texttype = Some(self.src.uint()?);
        }
        let (l, d) = (
            modal(&self.m.textlayer, "textlayer")?,
            modal(&self.m.texttype, "texttype")?,
        );
        let layer = self.layer(l, d);
        let (x, y) = self
            .src
            .xy(info, 0x10, self.m.relative, &mut self.m.text_xy)?;
        let rep = self.rep(info & 0x04 != 0)?;
        let label =
            |(dx, dy): (i64, i64)| PhysGeom::label(self.um((x + dx, y + dy)), "", Anchor::Left);
        let labels: Vec<PhysShape> = match self.grid(rep.as_ref()) {
            Some(grid) => vec![PhysGeom::Repeated(Box::new(RepeatedGeom::new(
                label((0, 0)),
                grid,
            )))],
            None => offsets(rep.as_ref()).iter().map(|&d| label(d)).collect(),
        }
        .into_iter()
        .map(|geom| PhysShape {
            layer,
            ref_id: None,
            geom,
        })
        .collect();
        let cell = self.cell()?;
        cell.raw.elems += 1;
        for shape in labels {
            // A label is never packed, so it is the next spilled shape.
            cell.texts.push((cell.raw.cell.spilled.len(), text.clone()));
            cell.raw.cell.add_shape(shape)?;
        }
        Ok(())
    }

    /// `RECTANGLE` 20 .. `CTRAPEZOID` 26: `[layer] [datatype]`, the shape's own
    /// fields, then `x`, `y` and repetition.
    fn geometry(&mut self, id: u8) -> Result<()> {
        let info = self.src.byte()?;
        if info & 0x01 != 0 {
            self.m.layer = Some(self.src.uint()?);
        }
        if info & 0x02 != 0 {
            self.m.datatype = Some(self.src.uint()?);
        }
        let shape = match id {
            // SWHXYRDL: a square (S) also sets the height to its width.
            20 => {
                if info & 0x40 != 0 {
                    self.m.width = Some(self.src.uint()?);
                }
                if info & 0x80 != 0 {
                    self.m.height = self.m.width;
                } else if info & 0x20 != 0 {
                    self.m.height = Some(self.src.uint()?);
                }
                Shape::Rect(self.width()?, self.height()?)
            }
            // 00PXYRDL
            21 => {
                if info & 0x20 != 0 {
                    self.m.polygon = Some(self.src.point_list(true)?);
                }
                Shape::Outline(modal(&self.m.polygon, "polygon-point-list")?)
            }
            // EWPXYRDL: extension scheme 0000SSEE, each end 0 modal / 1 flush /
            // 2 half-width / 3 explicit.
            22 => {
                if info & 0x40 != 0 {
                    self.m.halfwidth = Some(self.src.uint()?);
                }
                let hw = modal(&self.m.halfwidth, "path-halfwidth")? as i64;
                if info & 0x80 != 0 {
                    let scheme = self.src.uint()?;
                    for (bits, ext) in [
                        ((scheme >> 2) & 3, &mut self.m.start_ext),
                        (scheme & 3, &mut self.m.end_ext),
                    ] {
                        match bits {
                            1 => *ext = Some(0),
                            2 => *ext = Some(hw),
                            3 => *ext = Some(self.src.sint()?),
                            _ => {}
                        }
                    }
                }
                if info & 0x20 != 0 {
                    self.m.path = Some(self.src.point_list(false)?);
                }
                Shape::Path {
                    pts: modal(&self.m.path, "path-point-list")?,
                    hw,
                    ext: (
                        modal(&self.m.start_ext, "path-start-extension")?,
                        modal(&self.m.end_ext, "path-end-extension")?,
                    ),
                }
            }
            // OWHXYRDL: 23 has both deltas, 24 only delta-a, 25 only delta-b.
            23..=25 => {
                if info & 0x40 != 0 {
                    self.m.width = Some(self.src.uint()?);
                }
                if info & 0x20 != 0 {
                    self.m.height = Some(self.src.uint()?);
                }
                let (w, h) = (self.width()?, self.height()?);
                let a = if id != 25 { self.src.sint()? } else { 0 };
                let b = if id != 24 { self.src.sint()? } else { 0 };
                Shape::Outline(trapezoid(info & 0x80 != 0, w, h, a, b))
            }
            // TWHXYRDL: types with an implied dimension write it back to the modals.
            _ => {
                if info & 0x80 != 0 {
                    self.m.ctrapezoid = Some(self.src.uint()?);
                }
                if info & 0x40 != 0 {
                    self.m.width = Some(self.src.uint()?);
                }
                if info & 0x20 != 0 {
                    self.m.height = Some(self.src.uint()?);
                }
                let t = modal(&self.m.ctrapezoid, "ctrapezoid-type")?;
                let (w, h) = match t {
                    16..=19 | 25 => (self.width()?, self.width()?),
                    20 | 21 => (2 * self.height()?, self.height()?),
                    22 | 23 => (self.width()?, 2 * self.width()?),
                    _ => (self.width()?, self.height()?),
                };
                self.m.width = Some(w as u64);
                self.m.height = Some(h as u64);
                Shape::Outline(ctrapezoid(t, w, h)?)
            }
        };
        let (l, d) = (
            modal(&self.m.layer, "layer")?,
            modal(&self.m.datatype, "datatype")?,
        );
        let layer = self.layer(l, d);
        let (x, y) = self
            .src
            .xy(info, 0x10, self.m.relative, &mut self.m.geom_xy)?;
        let rep = self.rep(info & 0x04 != 0)?;
        let grid = self.grid(rep.as_ref());
        let offsets = offsets(rep.as_ref());
        let dbu = self.dbu;
        let cell = self.cell()?;
        cell.raw.elems += 1;
        // The points of one placement in μm, reused by the next.
        let mut pts = Vec::new();
        for &(dx, dy) in offsets.iter() {
            // A rectangle, or a straight Manhattan path, goes in database units.
            let (ox, oy) = (
                i128::from(x) + i128::from(dx),
                i128::from(y) + i128::from(dy),
            );
            let dbu_rect = match &shape {
                _ if grid.is_some() => None,
                &Shape::Rect(w, h) if w > 0 && h > 0 => {
                    let side = |v: i128| i32::try_from(v).ok();
                    (|| {
                        let (w, h) = (i128::from(w), i128::from(h));
                        Some((side(ox)?, side(oy)?, side(ox + w)?, side(oy + h)?))
                    })()
                }
                Shape::Path { pts: line, hw, ext } => match line[..] {
                    [a, b] => {
                        let at = |(px, py): (i64, i64)| {
                            let wide = |v: i128| i64::try_from(v).ok();
                            Some((wide(ox + i128::from(px))?, wide(oy + i128::from(py))?))
                        };
                        (|| manhattan_rect(at(a)?, at(b)?, *hw, *ext))()
                    }
                    _ => None,
                },
                _ => None,
            };
            if let Some(rect) = dbu_rect {
                cell.raw.push_rect(rect, layer);
                continue;
            }
            let at = |&(px, py): &(i64, i64)| {
                Point::new((x + dx + px) as f64 * dbu, (y + dy + py) as f64 * dbu)
            };
            let geom = match &shape {
                &Shape::Rect(w, h) => {
                    Some(outline(&[(0, 0), (w, 0), (w, h), (0, h)].map(|p| at(&p))))
                }
                Shape::Outline(outline_pts) => {
                    pts.clear();
                    pts.extend(outline_pts.iter().map(at));
                    Some(outline(&pts))
                }
                Shape::Path { pts: line, hw, ext } => {
                    pts.clear();
                    pts.extend(line.iter().map(at));
                    ribbon_polygon(
                        &pts,
                        *hw as f64 * dbu,
                        ext.0 as f64 * dbu,
                        ext.1 as f64 * dbu,
                    )
                }
            };
            if let Some(geom) = geom {
                cell.raw.cell.add_shape(PhysShape {
                    layer,
                    ref_id: None,
                    geom: match grid {
                        Some(grid) => PhysGeom::Repeated(Box::new(RepeatedGeom::new(geom, grid))),
                        None => geom,
                    },
                })?;
            }
        }
        Ok(())
    }

    fn width(&self) -> Result<i64> {
        Ok(modal(&self.m.width, "geometry-w")? as i64)
    }

    fn height(&self) -> Result<i64> {
        Ok(modal(&self.m.height, "geometry-h")? as i64)
    }

    /// `PROPERTY` (`UUUUVCNS`): an optional name, then `UUUU` (15: a count follows)
    /// typed values unless `V` reuses the last list. Only consumed.
    fn property(&mut self) -> Result<()> {
        let info = self.src.byte()?;
        if info & 0x04 != 0 {
            if info & 0x02 != 0 {
                self.src.uint()?;
            } else {
                self.src.skip_string()?;
            }
        }
        if info & 0x08 != 0 {
            return Ok(());
        }
        let n = match info >> 4 {
            15 => self.src.uint()?,
            n => u64::from(n),
        };
        for _ in 0..n {
            match self.src.uint()? {
                t @ 0..=7 => {
                    self.src.real_of(t)?;
                }
                // Unsigned and signed integers, and PROPSTRING reference numbers.
                8 | 9 | 13..=15 => {
                    self.src.uint()?;
                }
                10..=12 => self.src.skip_string()?,
                t => bail!("property value type {t} is not 0..=15"),
            }
        }
        Ok(())
    }

    /// `XGEOMETRY` (`000XYRDL`): skipped, but its layer, datatype, position and
    /// repetition stay modal for the shapes after it.
    fn xgeometry(&mut self) -> Result<()> {
        let info = self.src.byte()?;
        self.src.uint()?;
        if info & 0x01 != 0 {
            self.m.layer = Some(self.src.uint()?);
        }
        if info & 0x02 != 0 {
            self.m.datatype = Some(self.src.uint()?);
        }
        self.src.skip_string()?;
        self.src
            .xy(info, 0x10, self.m.relative, &mut self.m.geom_xy)?;
        self.rep(info & 0x04 != 0)?;
        Ok(())
    }

    /// Names every cell, reference and label from the tables read up to `END`.
    fn resolve(self) -> Result<(Vec<RawCell>, Vec<SmolStr>)> {
        let name = |n: &NameRef, table: &HashMap<u64, SmolStr>, kind: &str| match n {
            NameRef::Inline(s) => Ok(s.clone()),
            NameRef::RefNum(i) => table
                .get(i)
                .cloned()
                .with_context(|| format!("no {kind} record has reference-number {i}")),
        };
        let mut ref_names = self.ref_names.names;
        // In the order the placements first used them, so the first missing one is named.
        let mut ref_ids: Vec<(u64, u32)> = self.ref_ids.into_iter().collect();
        ref_ids.sort_unstable_by_key(|&(_, id)| id);
        for (n, id) in ref_ids {
            ref_names[id as usize] = name(&NameRef::RefNum(n), &self.cellnames, "CELLNAME")?;
        }
        let cells = self
            .cells
            .into_iter()
            .map(|c| {
                let mut raw = c.raw;
                raw.cell.name = name(&c.name, &self.cellnames, "CELLNAME")?;
                for (i, n) in &c.texts {
                    // A repeated label names all its copies at once.
                    let geom = match &mut raw.cell.spilled[*i].1.geom {
                        PhysGeom::Repeated(r) => &mut r.geom,
                        g => g,
                    };
                    if let PhysGeom::Label(l) = geom {
                        l.text = name(n, &self.textstrings, "TEXTSTRING")?;
                    }
                }
                Ok(raw)
            })
            .collect::<Result<_>>()?;
        Ok((cells, ref_names))
    }
}

/// An outline in μm: an axis-aligned rectangle, also closed by repeating its
/// first corner, becomes `Rect`, anything else a `Polygon`.
fn outline(pts: &[Point]) -> PhysGeom {
    let corners = match pts {
        [first, .., last] if pts.len() == 5 && first == last => &pts[..4],
        _ => pts,
    };
    let rect = corners.len() == 4
        && (0..4).all(|i| {
            let (a, b) = (corners[i], corners[(i + 1) % 4]);
            (a.x == b.x) != (a.y == b.y)
        });
    if rect {
        let first = Aabb::from_point(corners[0]);
        PhysGeom::Rect(
            corners
                .iter()
                .fold(first, |b, &p| b.union(Aabb::from_point(p))),
        )
    } else {
        PhysGeom::polygon(pts.to_vec())
    }
}

/// `pts` without a corner repeating the one before it (or the first, at the end).
fn dedup(mut pts: Vec<(i64, i64)>) -> Vec<(i64, i64)> {
    pts.dedup();
    if pts.len() > 1 && pts.first() == pts.last() {
        pts.pop();
    }
    pts
}

/// A `TRAPEZOID` in its `w` x `h` box: horizontal parallel edges unless `vertical`.
/// `a` and `b` are the top-minus-bottom (right-minus-left when vertical) offsets of
/// the start and end of the parallel edges.
fn trapezoid(vertical: bool, w: i64, h: i64, a: i64, b: i64) -> Vec<(i64, i64)> {
    let pts = if vertical {
        [
            (0, a.max(0)),
            (0, h + b.min(0)),
            (w, h - b.max(0)),
            (w, -a.min(0)),
        ]
    } else {
        [
            (-a.min(0), 0),
            (a.max(0), h),
            (w + b.min(0), h),
            (w - b.max(0), 0),
        ]
    };
    dedup(pts.to_vec())
}

/// `CTRAPEZOID` type `t` in its `w` x `h` box (already completed for the types
/// that imply a dimension): 45-degree trapezoids 0..=15, triangles 16..=23, 24 and 25
/// a rectangle and a square.
fn ctrapezoid(t: u64, w: i64, h: i64) -> Result<Vec<(i64, i64)>> {
    Ok(match t {
        0 => vec![(0, 0), (0, h), (w - h, h), (w, 0)],
        1 => vec![(0, 0), (0, h), (w, h), (w - h, 0)],
        2 => vec![(0, 0), (h, h), (w, h), (w, 0)],
        3 => vec![(h, 0), (0, h), (w, h), (w, 0)],
        4 => vec![(0, 0), (h, h), (w - h, h), (w, 0)],
        5 => vec![(h, 0), (0, h), (w, h), (w - h, 0)],
        6 => vec![(0, 0), (h, h), (w, h), (w - h, 0)],
        7 => vec![(h, 0), (0, h), (w - h, h), (w, 0)],
        8 => vec![(0, 0), (0, h), (w, h - w), (w, 0)],
        9 => vec![(0, 0), (0, h - w), (w, h), (w, 0)],
        10 => vec![(0, 0), (0, h), (w, h), (w, w)],
        11 => vec![(0, w), (0, h), (w, h), (w, 0)],
        12 => vec![(0, 0), (0, h), (w, h - w), (w, w)],
        13 => vec![(0, w), (0, h - w), (w, h), (w, 0)],
        14 => vec![(0, 0), (0, h - w), (w, h), (w, w)],
        15 => vec![(0, w), (0, h), (w, h - w), (w, 0)],
        16 => vec![(0, 0), (0, w), (w, 0)],
        17 => vec![(0, 0), (0, w), (w, w)],
        18 => vec![(0, 0), (w, w), (w, 0)],
        19 => vec![(0, w), (w, w), (w, 0)],
        20 => vec![(0, 0), (h, h), (w, 0)],
        21 => vec![(0, h), (w, h), (h, 0)],
        22 => vec![(0, 0), (0, h), (w, w)],
        23 => vec![(w, 0), (0, w), (w, h)],
        24 | 25 => vec![(0, 0), (0, h), (w, h), (w, 0)],
        _ => bail!("CTRAPEZOID type {t} is not 0..=25"),
    })
}
