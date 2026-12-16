//! Yosys `write_json` netlists as [`Design`]s.
//!
//! Connectivity inside a module follows Yosys bit IDs. Each bit belongs to one
//! net: ports claim their bits first (inputs before the rest), then named
//! wires (visible before hidden), then `n<bit>` nets synthesized for bits no
//! wire names (`n<bit>_1`, `_2`, ... when that name is taken). A wire repeating
//! a port's bits (an alias) therefore resolves to the port's net, which the
//! schematic routes to the port box.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs;
use std::io::{self, BufRead, BufReader, ErrorKind, Read};
use std::marker::PhantomData;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde::de::{self, DeserializeSeed, IgnoredAny, MapAccess, Visitor};
use serde_json::Value;
use smol_str::{SmolStr, format_smolstr};

use crate::verilog::{ParseOptions, push_new};
use sililand_core::io::open_buf_tracked;
use sililand_core::ir::{
    AssignEdge, BitRange, Design, GateKind, Instance, InstanceId, Module, ModuleId, ModuleKind,
    Net, NetId, NetKind, Port, PortConn, PortDir, PortId, SimMetadata, SourceSpan,
};

/// One entry of `"modules"`, read whole, built and dropped.
struct JsonModule {
    attrs: Attrs,
    ports: BTreeMap<String, JsonPort>,
    cells: BTreeMap<String, JsonCell>,
    netnames: BTreeMap<String, JsonNet>,
}

#[derive(Deserialize)]
struct JsonPort {
    direction: JsonPortDir,
    bits: Vec<Bit>,
    #[serde(default)]
    offset: i64,
    #[serde(default)]
    upto: u8,
}

struct JsonCell {
    cell_type: String,
    attrs: Attrs,
    port_directions: BTreeMap<String, JsonPortDir>,
    connections: BTreeMap<String, Vec<Bit>>,
    params: HashMap<SmolStr, SmolStr>,
}

/// The `attributes` read: the Yosys `top` mark and `src`.
#[derive(Default)]
struct Attrs {
    top: bool,
    src: Option<String>,
}

/// Cell parameters the simulator reads.
const SIM_PARAMS: [&str; 8] = [
    "CLK_POLARITY",
    "ARST_POLARITY",
    "ARST_VALUE",
    "EN_POLARITY",
    "A_SIGNED",
    "B_SIGNED",
    "SRST_POLARITY",
    "SRST_VALUE",
];

#[derive(Deserialize)]
struct JsonNet {
    #[serde(default)]
    hide_name: u8,
    bits: Vec<Bit>,
}

/// `"input"`, `"output"`, and any other direction as inout.
#[derive(Clone, Copy)]
struct JsonPortDir(PortDir);

impl<'de> Deserialize<'de> for JsonPortDir {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct DirVisitor;
        impl serde::de::Visitor<'_> for DirVisitor {
            type Value = JsonPortDir;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a port direction")
            }
            fn visit_str<E: serde::de::Error>(self, dir: &str) -> Result<JsonPortDir, E> {
                Ok(JsonPortDir(match dir {
                    "input" => PortDir::Input,
                    "output" => PortDir::Output,
                    _ => PortDir::InOut,
                }))
            }
        }
        de.deserialize_str(DirVisitor)
    }
}

/// A signal bit ID, or a constant `b'0'`, `b'1'`, `b'x'`, `b'z'`. Vectors are LSB first.
#[derive(Clone, Copy)]
enum Bit {
    Id(u64),
    Const(u8),
}

// Written out because `#[serde(untagged)]` buffers every bit and builds an
// error for each constant before it tries the string variant.
impl<'de> Deserialize<'de> for Bit {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct BitVisitor;
        impl serde::de::Visitor<'_> for BitVisitor {
            type Value = Bit;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a bit ID or a constant bit")
            }
            fn visit_u64<E: serde::de::Error>(self, id: u64) -> Result<Bit, E> {
                Ok(Bit::Id(id))
            }
            fn visit_str<E: serde::de::Error>(self, c: &str) -> Result<Bit, E> {
                match c {
                    "0" | "1" | "x" | "z" => Ok(Bit::Const(c.as_bytes()[0])),
                    _ => Err(E::invalid_value(serde::de::Unexpected::Str(c), &self)),
                }
            }
        }
        de.deserialize_any(BitVisitor)
    }
}

/// A value read from a JSON object entry by entry, with the [`Builder`] the
/// netlist goes into.
trait FromObj: Sized {
    fn read<'de, A: MapAccess<'de>>(map: A, b: &mut Builder) -> Result<Self, A::Error>;
}

/// Reads a JSON object as a `T`.
struct Obj<'b, T>(&'b mut Builder, PhantomData<T>);

impl<'b, T> Obj<'b, T> {
    fn new(b: &'b mut Builder) -> Self {
        Self(b, PhantomData)
    }
}

impl<'de, T: FromObj> DeserializeSeed<'de> for Obj<'_, T> {
    type Value = T;
    fn deserialize<D: de::Deserializer<'de>>(self, de: D) -> Result<T, D::Error> {
        de.deserialize_map(self)
    }
}

impl<'de, T: FromObj> Visitor<'de> for Obj<'_, T> {
    type Value = T;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a JSON object")
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
        T::read(map, self.0)
    }
}

/// An object key: one of the names given, or `None` for a key to skip.
struct Key(&'static [&'static str]);

impl<'de> DeserializeSeed<'de> for Key {
    type Value = Option<&'static str>;
    fn deserialize<D: de::Deserializer<'de>>(self, de: D) -> Result<Self::Value, D::Error> {
        de.deserialize_str(self)
    }
}

impl Visitor<'_> for Key {
    type Value = Option<&'static str>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("an object key")
    }
    fn visit_str<E: de::Error>(self, key: &str) -> Result<Self::Value, E> {
        Ok(self.0.iter().copied().find(|name| *name == key))
    }
}

/// The top-level object: `"modules"` is built, other keys are skipped.
struct Netlist;

impl FromObj for Netlist {
    fn read<'de, A: MapAccess<'de>>(mut map: A, b: &mut Builder) -> Result<Self, A::Error> {
        let mut modules = None;
        while let Some(key) = map.next_key_seed(Key(&["modules"]))? {
            match key {
                Some(_) if modules.is_none() => {
                    modules = Some(map.next_value_seed(Obj::<Modules>::new(b))?);
                }
                Some(field) => return Err(de::Error::duplicate_field(field)),
                None => _ = map.next_value::<IgnoredAny>()?,
            }
        }
        Ok(Netlist)
    }
}

/// The `"modules"` object, each module built as soon as it is read.
struct Modules;

impl FromObj for Modules {
    fn read<'de, A: MapAccess<'de>>(mut map: A, b: &mut Builder) -> Result<Self, A::Error> {
        while let Some(name) = map.next_key::<String>()? {
            let module = map.next_value_seed(Obj::new(b))?;
            b.stage(name, module);
        }
        Ok(Modules)
    }
}

impl FromObj for JsonModule {
    fn read<'de, A: MapAccess<'de>>(mut map: A, b: &mut Builder) -> Result<Self, A::Error> {
        let (mut attrs, mut ports, mut cells, mut netnames) = (None, None, None, None);
        while let Some(key) =
            map.next_key_seed(Key(&["attributes", "ports", "cells", "netnames"]))?
        {
            match key {
                Some("attributes") if attrs.is_none() => {
                    attrs = Some(map.next_value_seed(Obj::new(b))?)
                }
                Some("ports") if ports.is_none() => ports = Some(map.next_value()?),
                Some("cells") if cells.is_none() => cells = Some(map.next_value_seed(Obj::new(b))?),
                Some("netnames") if netnames.is_none() => netnames = Some(map.next_value()?),
                Some(field) => return Err(de::Error::duplicate_field(field)),
                None => _ = map.next_value::<IgnoredAny>()?,
            }
        }
        Ok(Self {
            attrs: attrs.unwrap_or_default(),
            ports: ports.unwrap_or_default(),
            cells: cells.unwrap_or_default(),
            netnames: netnames.unwrap_or_default(),
        })
    }
}

impl FromObj for JsonCell {
    fn read<'de, A: MapAccess<'de>>(mut map: A, b: &mut Builder) -> Result<Self, A::Error> {
        let (mut cell_type, mut attrs, mut dirs, mut conns, mut params) =
            (None, None, None, None, None);
        const KEYS: [&str; 5] = [
            "type",
            "attributes",
            "port_directions",
            "connections",
            "parameters",
        ];
        while let Some(key) = map.next_key_seed(Key(&KEYS))? {
            match key {
                Some("type") if cell_type.is_none() => cell_type = Some(map.next_value()?),
                Some("attributes") if attrs.is_none() => {
                    attrs = Some(map.next_value_seed(Obj::new(b))?)
                }
                Some("port_directions") if dirs.is_none() => dirs = Some(map.next_value()?),
                Some("connections") if conns.is_none() => conns = Some(map.next_value()?),
                Some("parameters") if params.is_none() => {
                    params = Some(map.next_value_seed(Obj::new(b))?)
                }
                Some(field) => return Err(de::Error::duplicate_field(field)),
                None => _ = map.next_value::<IgnoredAny>()?,
            }
        }
        Ok(Self {
            cell_type: cell_type.ok_or_else(|| de::Error::missing_field("type"))?,
            attrs: attrs.unwrap_or_default(),
            port_directions: dirs.unwrap_or_default(),
            connections: conns.unwrap_or_default(),
            params: params.unwrap_or_default(),
        })
    }
}

/// Cell names to cells.
impl<T: FromObj> FromObj for BTreeMap<String, T> {
    fn read<'de, A: MapAccess<'de>>(mut map: A, b: &mut Builder) -> Result<Self, A::Error> {
        let mut out = BTreeMap::new();
        while let Some(name) = map.next_key()? {
            out.insert(name, map.next_value_seed(Obj::new(b))?);
        }
        Ok(out)
    }
}

impl FromObj for Attrs {
    fn read<'de, A: MapAccess<'de>>(mut map: A, _: &mut Builder) -> Result<Self, A::Error> {
        let mut attrs = Attrs::default();
        while let Some(key) = map.next_key_seed(Key(&["top", "src"]))? {
            match key {
                // Yosys writes the mark as a bit string, "000...01".
                Some("top") => {
                    attrs.top = match map.next_value()? {
                        Value::String(bits) => bits.ends_with('1'),
                        Value::Number(n) => n.as_u64() == Some(1),
                        _ => false,
                    }
                }
                Some(_) => {
                    attrs.src = match map.next_value()? {
                        Value::String(src) => Some(src),
                        _ => None,
                    }
                }
                None => _ = map.next_value::<IgnoredAny>()?,
            }
        }
        Ok(attrs)
    }
}

/// A cell's `parameters`: the [`SIM_PARAMS`] as MSB-first binary text (JSON
/// numbers are converted), read only for a caller's [`SimMetadata`].
impl FromObj for HashMap<SmolStr, SmolStr> {
    fn read<'de, A: MapAccess<'de>>(mut map: A, b: &mut Builder) -> Result<Self, A::Error> {
        let mut params = HashMap::new();
        let names: &'static [&'static str] = if b.sim { &SIM_PARAMS } else { &[] };
        while let Some(key) = map.next_key_seed(Key(names))? {
            let Some(key) = key else {
                map.next_value::<IgnoredAny>()?;
                continue;
            };
            let text = match map.next_value()? {
                Value::Number(n) => n.as_u64().map(|n| format_smolstr!("{n:b}")),
                Value::String(s) => Some(s.trim_end().into()),
                _ => None,
            };
            match text {
                Some(text) => params.insert(SmolStr::new_static(key), text),
                None => params.remove(key),
            };
        }
        Ok(params)
    }
}

/// Passes on a buffered reader's bytes once they read as UTF-8: serde_json
/// checks the strings it keeps, not the ones it skips. A character the inner
/// buffer cuts off is joined with the bytes after it.
struct Utf8Reader<R> {
    inner: R,
    /// Checked bytes at the front of the inner buffer.
    checked: usize,
    /// A joined character and how much of it is read.
    joined: [u8; 4],
    joined_pos: usize,
    joined_len: usize,
}

impl<R: BufRead> Utf8Reader<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            checked: 0,
            joined: [0; 4],
            joined_pos: 0,
            joined_len: 0,
        }
    }

    fn check(&mut self) -> io::Result<()> {
        let invalid =
            || io::Error::new(ErrorKind::InvalidData, "stream did not contain valid UTF-8");
        let buf = self.inner.fill_buf()?;
        let cut = match std::str::from_utf8(buf) {
            Ok(_) => buf.len(),
            Err(e) if e.error_len().is_some() => return Err(invalid()),
            Err(e) => e.valid_up_to(),
        };
        if cut > 0 || buf.is_empty() {
            self.checked = cut;
            return Ok(());
        }
        // The buffer holds only the start of a character.
        let mut len = buf.len();
        self.joined[..len].copy_from_slice(buf);
        self.inner.consume(len);
        loop {
            let &[b, ..] = self.inner.fill_buf()? else {
                return Err(invalid());
            };
            self.inner.consume(1);
            self.joined[len] = b;
            len += 1;
            match std::str::from_utf8(&self.joined[..len]) {
                Ok(_) => break,
                Err(e) if e.error_len().is_none() => {}
                Err(_) => return Err(invalid()),
            }
        }
        (self.joined_pos, self.joined_len) = (0, len);
        Ok(())
    }
}

impl<R: BufRead> BufRead for Utf8Reader<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.joined_pos == self.joined_len && self.checked == 0 {
            self.check()?;
        }
        if self.joined_pos < self.joined_len {
            return Ok(&self.joined[self.joined_pos..self.joined_len]);
        }
        Ok(&self.inner.fill_buf()?[..self.checked])
    }

    fn consume(&mut self, n: usize) {
        if self.joined_pos < self.joined_len {
            self.joined_pos += n;
        } else {
            self.checked -= n;
            self.inner.consume(n);
        }
    }
}

impl<R: BufRead> Read for Utf8Reader<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let buf = self.fill_buf()?;
        let n = buf.len().min(out.len());
        out[..n].copy_from_slice(&buf[..n]);
        self.consume(n);
        Ok(n)
    }
}

/// Reads a Yosys JSON netlist. `top` picks the top module by name; otherwise
/// modules marked with the Yosys `top` attribute, else the modules no other
/// module instantiates.
pub fn parse_yosys_json(path: &Path, top: Option<&str>) -> Result<Design> {
    parse(path, top, None)
}

/// [`parse_yosys_json`], also keeping the cell parameters and port bit order
/// the simulator needs in `meta.yosys_cell_params`, which a failed read
/// leaves as it was.
pub fn parse_yosys_json_with_sim_meta(
    path: &Path,
    top: Option<&str>,
    meta: &mut SimMetadata,
) -> Result<Design> {
    parse(path, top, Some(meta))
}

fn parse(path: &Path, top: Option<&str>, meta: Option<&mut SimMetadata>) -> Result<Design> {
    let file = open_buf_tracked(path).with_context(|| format!("cannot read {}", path.display()))?;
    // serde_json reads a byte at a time, which `BufReader` serves from memory.
    let mut de = serde_json::Deserializer::from_reader(BufReader::new(Utf8Reader::new(file)));
    let mut b = Builder::new(meta.is_some());
    // `end` reads on to EOF: trailing bytes, a second value or a bad gzip
    // trailer fail the whole read.
    let read = Obj::<Netlist>::new(&mut b).deserialize(&mut de);
    if let Err(e) = read.and_then(|_| de.end()) {
        let context = if e.is_io() {
            format!("cannot read {}", path.display())
        } else {
            format!("{} is not a Yosys JSON netlist", path.display())
        };
        return Err(anyhow::Error::new(e).context(context));
    }
    drop(de);
    b.finish(path, top, meta)
}

/// Builds each module of a netlist as it is read. A module name read again
/// replaces the earlier definition, so IDs and `meta` wait for the end.
struct Builder {
    sim: bool,
    staged: BTreeMap<String, Staged>,
    leaves: Leaves,
    files: foldhash::HashMap<String, Arc<Path>>,
}

/// A built module, numbered once the netlist is read.
struct Staged {
    module: Result<Module>,
    cells: usize,
    top: bool,
    /// Simulation parameters by cell, then port `offset`/`upto` by port.
    params: Vec<(SmolStr, HashMap<SmolStr, SmolStr>)>,
}

impl Builder {
    fn new(sim: bool) -> Self {
        Self {
            sim,
            staged: BTreeMap::new(),
            leaves: Leaves::default(),
            files: foldhash::HashMap::default(),
        }
    }

    fn stage(&mut self, name: String, mut m: JsonModule) {
        let mut params = Vec::new();
        if self.sim {
            for (cell_name, cell) in m.cells.iter_mut().filter(|(_, c)| !c.params.is_empty()) {
                params.push((cell_name.into(), std::mem::take(&mut cell.params)));
            }
            for (port_name, p) in m.ports.iter().filter(|(_, p)| p.offset != 0 || p.upto != 0) {
                let port = HashMap::from([
                    ("PORT_OFFSET".into(), format_smolstr!("{}", p.offset)),
                    ("PORT_UPTO".into(), format_smolstr!("{}", p.upto)),
                ]);
                params.push((port_name.into(), port));
            }
        }
        let module = build_module(&name, &m, self);
        let (cells, top) = (m.cells.len(), m.attrs.top);
        drop(m);
        let staged = Staged {
            module,
            cells,
            top,
            params,
        };
        self.staged.insert(name, staged);
    }

    /// Numbers the surviving modules by name, then the leaves in order of
    /// first use by their instances, and only then fills `meta`.
    fn finish(
        self,
        path: &Path,
        top: Option<&str>,
        meta: Option<&mut SimMetadata>,
    ) -> Result<Design> {
        if self.staged.is_empty() {
            bail!("{} contains no modules", path.display());
        }
        // Module IDs, leaves' among them, stay below this count, so they fit.
        let count =
            (self.staged.values()).try_fold(self.staged.len(), |n, s| n.checked_add(s.cells));
        if count.is_none_or(|n| u32::try_from(n).is_err()) {
            bail!(
                "{} has more than {} modules and cells",
                path.display(),
                u32::MAX
            );
        }
        let users = self.staged.len();
        let (names, staged): (Vec<String>, Vec<Staged>) = self.staged.into_iter().unzip();
        let ids: foldhash::HashMap<&str, ModuleId> = (names.iter().enumerate())
            .map(|(i, name)| (name.as_str(), ModuleId(i as u32)))
            .collect();
        let mut leaf_ids = vec![None; self.leaves.modules.len()];
        let mut used = Vec::new();
        let mut design = Design::default();
        let (mut marked, mut params) = (Vec::new(), Vec::new());
        for (i, s) in staged.into_iter().enumerate() {
            let mut module = s.module?;
            module.id = ModuleId(i as u32);
            for inst in &mut module.instances {
                let leaf = inst.module_id.index();
                inst.module_id = match ids.get(inst.module_name.as_str()) {
                    Some(&id) => id,
                    None => *leaf_ids[leaf].get_or_insert_with(|| {
                        used.push(leaf);
                        ModuleId((users + used.len() - 1) as u32)
                    }),
                };
            }
            if s.top {
                marked.push(module.id);
            }
            params.push(s.params);
            design.modules.push(module);
        }
        let mut leaves: Vec<Option<Module>> = self.leaves.modules.into_iter().map(Some).collect();
        for (i, leaf) in used.into_iter().enumerate() {
            let mut module = leaves[leaf].take().expect("each leaf is numbered once");
            module.id = ModuleId((users + i) as u32);
            design.modules.push(module);
        }
        design.top_modules = select_tops(&design, users, marked, top)?;
        if let Some(meta) = meta {
            for (module, params) in names.iter().zip(params) {
                for (name, p) in params {
                    meta.yosys_cell_params.insert((module.into(), name), p);
                }
            }
        }
        Ok(design)
    }
}

fn empty_module(id: ModuleId, name: &str, kind: ModuleKind) -> Module {
    Module {
        id,
        name: name.into(),
        kind,
        params: Vec::new(),
        ports: Vec::new(),
        instances: Vec::new(),
        nets: Vec::new(),
        assigns: Vec::new(),
        source_span: None,
    }
}

/// Builds `m`; [`Builder::finish`] numbers it and its instances' modules.
fn build_module(name: &str, m: &JsonModule, b: &mut Builder) -> Result<Module> {
    let mut module = empty_module(ModuleId(0), name, ModuleKind::UserModule);
    module.source_span = source_span(m.attrs.src.as_deref(), &mut b.files);
    // Yosys numbers a module's bits from 2 up, so its IDs stay below the bit
    // count + 2 and all land in the dense table, as long as the largest of
    // them; other IDs go to `sparse`.
    let vectors = || {
        (m.ports.values().map(|p| &p.bits))
            .chain(m.netnames.values().map(|n| &n.bits))
            .chain(m.cells.values().flat_map(|c| c.connections.values()))
    };
    let bit_count: usize = vectors().map(Vec::len).sum();
    // Port, net and instance IDs and bit indices, after sorting too, stay
    // below this count, so they fit.
    if u32::try_from(bit_count + m.ports.len() + m.netnames.len() + m.cells.len()).is_err() {
        bail!(
            "module `{name}` has more than {} bits, ports, wires and cells",
            u32::MAX
        );
    }
    let dense_len = (vectors().flatten())
        .filter_map(|b| match *b {
            Bit::Id(id) => usize::try_from(id).ok().filter(|&id| id < bit_count + 2),
            Bit::Const(_) => None,
        })
        .max()
        .map_or(0, |id| id + 1);
    let mut nets = Nets {
        dense: vec![None; dense_len],
        ..Nets::default()
    };

    // Inputs claim their bits first, so an output repeating an input's bits
    // (`assign out = in`) is driven from it through an assign.
    let mut ports: Vec<_> = m.ports.iter().collect();
    ports.sort_by_key(|(_, p)| p.direction.0 != PortDir::Input);
    for (port_name, p) in ports {
        let dir = p.direction.0;
        let net = nets.add(port_name, &p.bits, true);
        module.ports.push(Port {
            id: PortId(module.ports.len() as u32),
            name: port_name.into(),
            dir,
            range: bus_range(p.bits.len()),
            net_id: Some(net),
        });
        // Each run of constant bits or bits another port already owns gets an
        // assign to that slice, `y[3:2] = {a[1], 1'b1}`.
        if dir != PortDir::Input {
            let foreign = |b: &Bit| nets.owner(b) != Some(net);
            let mut lo = 0;
            for run in p.bits.chunk_by(|a, b| foreign(a) && foreign(b)) {
                let hi = lo + run.len() as u32 - 1;
                if foreign(&run[0]) {
                    module.assigns.push(AssignEdge {
                        lhs_nets: vec![net],
                        rhs_nets: nets.ids(run),
                        lhs_expr: nets.slice(net, lo, hi),
                        rhs_expr: nets.expr(run),
                    });
                }
                lo = hi + 1;
            }
        }
    }

    let mut named: Vec<_> = m.netnames.iter().collect();
    named.sort_by_key(|(_, n)| n.hide_name != 0);
    for (net_name, n) in named {
        if n.bits.iter().any(|b| nets.is_free(b)) {
            nets.add(net_name, &n.bits, false);
        }
    }

    for (cell_name, cell) in &m.cells {
        for bits in cell.connections.values() {
            let free: Vec<Bit> = bits.iter().filter(|b| nets.is_free(b)).copied().collect();
            if let Some(Bit::Id(first)) = free.first() {
                nets.add(&format!("n{first}"), &free, false);
            }
        }
        let connections = cell
            .connections
            .iter()
            .enumerate()
            .map(|(i, (pin, bits))| PortConn {
                port_name: Some(pin.into()),
                port_index: i,
                expr: nets.expr(bits),
                net_ids: nets.ids(bits),
            })
            .collect();
        // A provisional leaf number, unless the type is a module read
        // already; module names are only all known at the end.
        let module_id = if b.staged.contains_key(&cell.cell_type) {
            ModuleId(u32::MAX)
        } else {
            ModuleId(b.leaves.get(cell))
        };
        module.instances.push(Instance {
            id: InstanceId(module.instances.len() as u32),
            name: cell_name.into(),
            module_name: cell.cell_type.as_str().into(),
            module_id,
            connections,
            source_span: source_span(cell.attrs.src.as_deref(), &mut b.files),
        });
    }
    module.nets = nets.nets;
    Ok(module)
}

/// The start of the first readable range in a Yosys `src` attribute,
/// `file:line.col-line.col` with ranges joined by `|`. The position is split
/// off at the last `:`, so a Windows drive letter stays in the path.
fn source_span(
    src: Option<&str>,
    files: &mut foldhash::HashMap<String, Arc<Path>>,
) -> Option<SourceSpan> {
    src?.split('|').find_map(|range| {
        let (file, pos) = range.rsplit_once(':')?;
        let start = pos.split('-').next()?;
        let (line, col) = start.split_once('.').unwrap_or((start, "1"));
        let (line, col) = (line.parse().ok()?, col.parse().ok()?);
        if file.is_empty() {
            return None;
        }
        let file = match files.get(file) {
            Some(known) => known.clone(),
            None => {
                let new: Arc<Path> = Arc::from(Path::new(file));
                files.insert(file.to_owned(), new.clone());
                new
            }
        };
        Some(SourceSpan { file, line, col })
    })
}

fn bus_range(width: usize) -> Option<BitRange> {
    (width > 1).then(|| BitRange::numeric(width as i32 - 1, 0))
}

/// Nets of one module and the (net, bit index) each Yosys bit ID belongs to.
#[derive(Default)]
struct Nets {
    nets: Vec<Net>,
    /// Owners of the bit IDs below its length.
    dense: Vec<Option<(NetId, u32)>>,
    /// Owners of larger bit IDs.
    sparse: foldhash::HashMap<u64, (NetId, u32)>,
    used_names: foldhash::HashSet<SmolStr>,
}

impl Nets {
    fn add(&mut self, name: &str, bits: &[Bit], is_port: bool) -> NetId {
        let mut unique = SmolStr::from(name);
        for k in 1.. {
            if self.used_names.insert(unique.clone()) {
                break;
            }
            unique = format_smolstr!("{name}_{k}");
        }
        let id = NetId(self.nets.len() as u32);
        self.nets.push(Net {
            id,
            name: unique,
            range: bus_range(bits.len()),
            is_port,
            kind: NetKind::Wire,
        });
        for (i, bit) in bits.iter().enumerate() {
            if let Bit::Id(b) = bit {
                let owner = (id, i as u32);
                match usize::try_from(*b).ok().and_then(|b| self.dense.get_mut(b)) {
                    Some(slot) => {
                        slot.get_or_insert(owner);
                    }
                    None => {
                        self.sparse.entry(*b).or_insert(owner);
                    }
                }
            }
        }
        id
    }

    /// The (net, bit index) that owns bit ID `b`.
    fn bit(&self, b: u64) -> Option<(NetId, u32)> {
        match usize::try_from(b).ok().and_then(|b| self.dense.get(b)) {
            Some(&owner) => owner,
            None => self.sparse.get(&b).copied(),
        }
    }

    fn owner(&self, bit: &Bit) -> Option<NetId> {
        match bit {
            Bit::Id(b) => self.bit(*b).map(|(net, _)| net),
            Bit::Const(_) => None,
        }
    }

    fn is_free(&self, bit: &Bit) -> bool {
        matches!(bit, Bit::Id(b) if self.bit(*b).is_none())
    }

    /// Nets touched by `bits`, in order of first appearance.
    fn ids(&self, bits: &[Bit]) -> Vec<NetId> {
        let (mut ids, mut seen) = (Vec::new(), foldhash::HashSet::default());
        for net in bits.iter().filter_map(|b| self.owner(b)) {
            push_new(&mut ids, &mut seen, net);
        }
        ids
    }

    /// Verilog text of an LSB-first bit vector, e.g. `{a[3:1], 1'b0}` or `4'b1000`,
    /// empty for no bits like an unconnected Verilog pin.
    fn expr(&self, bits: &[Bit]) -> SmolStr {
        // A single run, the common case: `a`, `a[3]`, `a[3:1]` or one constant bit.
        match bits {
            [] => return SmolStr::default(),
            [Bit::Const(c)] => return format_smolstr!("1'b{}", char::from(*c)),
            [Bit::Id(first), rest @ ..] => {
                if let Some((net, lo)) = self.bit(*first)
                    && rest
                        .iter()
                        .zip(lo + 1..)
                        .all(|(b, i)| matches!(b, Bit::Id(b) if self.bit(*b) == Some((net, i))))
                {
                    return self.slice(net, lo, lo + rest.len() as u32);
                }
            }
            _ => {}
        }
        enum Run {
            Net(NetId, u32, u32),
            /// LSB first.
            Const(Vec<u8>),
        }
        let mut runs: Vec<Run> = Vec::new();
        for bit in bits {
            match (bit, runs.last_mut()) {
                (Bit::Id(b), Some(Run::Net(net, _, hi)))
                    if self.bit(*b) == Some((*net, *hi + 1)) =>
                {
                    *hi += 1
                }
                (Bit::Id(b), _) => {
                    let (net, i) = self.bit(*b).expect("port and cell bits have nets");
                    runs.push(Run::Net(net, i, i));
                }
                (Bit::Const(c), Some(Run::Const(text))) => text.push(*c),
                (Bit::Const(c), _) => runs.push(Run::Const(vec![*c])),
            }
        }
        let parts: Vec<SmolStr> = runs
            .iter()
            .rev()
            .map(|run| match run {
                Run::Const(bits) => {
                    let text: SmolStr = bits.iter().rev().map(|&b| char::from(b)).collect();
                    format_smolstr!("{}'b{text}", bits.len())
                }
                Run::Net(net, lo, hi) => self.slice(*net, *lo, *hi),
            })
            .collect();
        // Repeated bits (sign extension, enables) become `{n{a[7]}}`.
        let parts: Vec<SmolStr> = parts
            .chunk_by(|a, b| a == b)
            .map(|same| match same {
                [one] => one.clone(),
                _ => format_smolstr!("{{{}{{{}}}}}", same.len(), same[0]),
            })
            .collect();
        match parts.as_slice() {
            [one] => one.clone(),
            _ => format_smolstr!("{{{}}}", parts.join(", ")),
        }
    }

    /// `a`, `a[3]` or `a[3:1]`: bits `lo..=hi` of `net`.
    fn slice(&self, net: NetId, lo: u32, hi: u32) -> SmolStr {
        let net = &self.nets[net.index()];
        let width = net.range.as_ref().and_then(BitRange::width).unwrap_or(1);
        if lo == 0 && hi + 1 == width {
            net.name.clone()
        } else if lo == hi {
            format_smolstr!("{}[{lo}]", net.name)
        } else {
            format_smolstr!("{}[{hi}:{lo}]", net.name)
        }
    }
}

/// Primitive and black-box definitions, one per cell type and pin signature
/// (names, the directions Yosys reports and widths), in order of definition.
#[derive(Default)]
struct Leaves {
    /// Definitions by cell type, one per pin signature.
    ids: foldhash::HashMap<String, Vec<u32>>,
    modules: Vec<Module>,
}

impl Leaves {
    /// The number of the definition for `cell`'s type and pins.
    fn get(&mut self, cell: &JsonCell) -> u32 {
        let dir = |pin: &str| {
            cell.port_directions
                .get(pin)
                .map_or(PortDir::InOut, |d| d.0)
        };
        for &i in self.ids.get(&cell.cell_type).into_iter().flatten() {
            let m = &self.modules[i as usize];
            if m.ports.len() == cell.connections.len()
                && (m.ports.iter().zip(&cell.connections)).all(|(p, (pin, bits))| {
                    p.name == *pin && p.dir == dir(pin) && p.range == bus_range(bits.len())
                })
            {
                return i;
            }
        }
        let i = self.modules.len() as u32;
        let kind = if cell.cell_type.starts_with('$') {
            ModuleKind::PrimitiveGate(gate_kind(&cell.cell_type))
        } else {
            ModuleKind::BlackBox
        };
        let mut module = empty_module(ModuleId(i), &cell.cell_type, kind);
        module.ports = (cell.connections.iter().enumerate())
            .map(|(i, (pin, bits))| Port {
                id: PortId(i as u32),
                name: pin.into(),
                dir: dir(pin),
                range: bus_range(bits.len()),
                net_id: None,
            })
            .collect();
        self.modules.push(module);
        self.ids.entry(cell.cell_type.clone()).or_default().push(i);
        i
    }
}

fn gate_kind(cell_type: &str) -> GateKind {
    match cell_type {
        "$and" | "$_AND_" | "$logic_and" | "$reduce_and" => GateKind::And,
        "$or" | "$_OR_" | "$logic_or" | "$reduce_or" | "$reduce_bool" => GateKind::Or,
        "$xor" | "$_XOR_" | "$reduce_xor" => GateKind::Xor,
        "$not" | "$_NOT_" | "$logic_not" => GateKind::Not,
        "$_NAND_" => GateKind::Nand,
        "$_NOR_" => GateKind::Nor,
        "$xnor" | "$_XNOR_" | "$reduce_xnor" => GateKind::Xnor,
        "$mux" | "$_MUX_" | "$pmux" => GateKind::Mux,
        "$add" => GateKind::Add,
        "$sub" => GateKind::Sub,
        "$eq" | "$eqx" => GateKind::Eq,
        "$lt" | "$le" | "$gt" | "$ge" | "$ne" | "$nex" => GateKind::Cmp,
        "$ff" | "$_FF_" => GateKind::Dff,
        // $dff, $sdff, $adffe, $_DFF_P_, $_SDFFE_PP0P_, $dlatch, $_DLATCH_P_, ...
        t if {
            let t = t.to_ascii_lowercase();
            t.contains("dff") || t.contains("dlatch")
        } =>
        {
            GateKind::Dff
        }
        t if t.starts_with("$mem") => GateKind::Mem,
        _ => GateKind::Other,
    }
}

/// Picks the top modules among the first `users` of `design`; `marked`
/// carry the Yosys `top` attribute.
fn select_tops(
    design: &Design,
    users: usize,
    marked: Vec<ModuleId>,
    top: Option<&str>,
) -> Result<Vec<ModuleId>> {
    let users = &design.modules[..users];
    if let Some(name) = top {
        let Some(module) = users.iter().find(|m| m.name == name) else {
            let names: Vec<&str> = users.iter().map(|m| m.name.as_str()).collect();
            bail!(
                "top module `{name}` not found; available modules: {}",
                names.join(", ")
            );
        };
        return Ok(vec![module.id]);
    }
    if !marked.is_empty() {
        return Ok(marked);
    }
    let instantiated: foldhash::HashSet<ModuleId> = users
        .iter()
        .flat_map(|m| &m.instances)
        .map(|i| i.module_id)
        .collect();
    let tops: Vec<ModuleId> = users
        .iter()
        .filter(|m| !instantiated.contains(&m.id))
        .map(|m| m.id)
        .collect();
    // Every module is instantiated somewhere (a cycle): offer all of them.
    Ok(if tops.is_empty() {
        users.iter().map(|m| m.id).collect()
    } else {
        tops
    })
}

static RUNS: AtomicUsize = AtomicUsize::new(0);

/// Synthesizes `opts.paths` (files, or directories of `.v`/`.sv`/`.vg` files)
/// with `yosys` (`prep`, generic RTL cells) and reads the netlist it writes to
/// a temporary JSON file.
pub fn run_yosys_verilog(opts: &ParseOptions) -> Result<Design> {
    synthesize(opts, None)
}

/// [`run_yosys_verilog`], also keeping the simulator's cell parameters in `meta`.
pub fn run_yosys_verilog_with_sim_meta(
    opts: &ParseOptions,
    meta: &mut SimMetadata,
) -> Result<Design> {
    synthesize(opts, Some(meta))
}

fn synthesize(opts: &ParseOptions, meta: Option<&mut SimMetadata>) -> Result<Design> {
    // The top name goes into the yosys script.
    if let Some(top) = &opts.top
        && (top.is_empty()
            || top.starts_with('-')
            || top.chars().any(|c| {
                c.is_whitespace() || c.is_control() || matches!(c, ';' | '"' | '\'' | '\\')
            }))
    {
        bail!(
            "yosys cannot take top module {top:?}: the name must not be empty, start with `-` or contain whitespace, control characters, `;`, quotes or `\\`"
        );
    }
    let json = std::env::temp_dir().join(format!(
        "sililand-yosys-{}-{}.json",
        std::process::id(),
        RUNS.fetch_add(1, Ordering::Relaxed)
    ));
    // Created here, so the cleanup below only removes a file this run made.
    fs::File::create_new(&json).with_context(|| format!("cannot create {}", json.display()))?;
    let result = yosys_command(opts, &json)
        .and_then(run_yosys)
        .and_then(|()| parse(&json, opts.top.as_deref(), meta));
    let _ = fs::remove_file(&json);
    result
}

fn yosys_command(opts: &ParseOptions, json: &Path) -> Result<Command> {
    // Source paths go to yosys as separate arguments. Include dirs and defines
    // pass through its frontend command line, which splits at whitespace.
    let mut frontend = String::from("verilog -sv");
    for dir in &opts.include_dirs {
        let dir = dir.to_string_lossy();
        if dir.contains(char::is_whitespace) {
            bail!(
                "yosys cannot take include directory `{dir}` because it contains whitespace; pass it as a relative path without spaces"
            );
        }
        frontend.push_str(&format!(" -I{dir}"));
    }
    for (name, value) in &opts.defines {
        let define = match value {
            Some(value) => format!("{name}={value}"),
            None => name.clone(),
        };
        if define.contains(char::is_whitespace) {
            bail!("yosys cannot take define `{define}` because it contains whitespace");
        }
        frontend.push_str(&format!(" -D{define}"));
    }
    let files = crate::verilog::collect_files(&opts.paths)?;
    if files.is_empty() {
        let inputs: Vec<String> = opts.paths.iter().map(|p| p.display().to_string()).collect();
        bail!("no Verilog files (.v, .sv, .vg) in {}", inputs.join(", "));
    }
    let top = match &opts.top {
        Some(top) => format!("-top {top}"),
        None => "-auto-top".to_string(),
    };
    // `hierarchy` without `-check` keeps undefined modules as black-box cells.
    // The JSON path stays a separate argument, out of the script's quoting.
    let script = format!("hierarchy {top}; prep -run coarse");
    let mut command = Command::new("yosys");
    (command.args(["-q", "-f", &frontend, "-p", &script, "-b", "json", "-o"]))
        .arg(json)
        .args(files);
    Ok(command)
}

fn run_yosys(mut command: Command) -> Result<()> {
    let output = match command.output() {
        Err(err) if err.kind() == ErrorKind::NotFound => {
            bail!(
                "`--yosys` needs the `yosys` executable, but it was not found on PATH; install Yosys or open a Yosys JSON netlist instead"
            )
        }
        output => output.context("cannot run yosys")?,
    };
    if !output.status.success() {
        bail!(
            "yosys failed ({}):\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn yosys_command_expands_directories_and_keeps_the_json_path_whole() {
        let dir =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/verilog/04_rv32i_mini");
        let json = Path::new(r"C:\Users\some one\AppData\Local\Temp\sililand yosys;1.json");
        let opts = ParseOptions {
            paths: vec![dir.clone()],
            top: Some("rv32i_top".into()),
            ..ParseOptions::default()
        };
        let command = yosys_command(&opts, json).unwrap();
        let files: Vec<PathBuf> = ["ex_stage.v", "id_stage.v", "if_stage.v", "rv32i_top.v"]
            .iter()
            .map(|f| dir.join(f))
            .collect();
        let mut expected: Vec<&OsStr> = [
            "-q",
            "-f",
            "verilog -sv",
            "-p",
            "hierarchy -top rv32i_top; prep -run coarse",
            "-b",
            "json",
            "-o",
        ]
        .map(OsStr::new)
        .into();
        expected.push(json.as_os_str());
        expected.extend(files.iter().map(|f| f.as_os_str()));
        assert_eq!(command.get_args().collect::<Vec<_>>(), expected);
    }

    #[test]
    fn utf8_reader_joins_characters_cut_by_any_buffer_and_rejects_bad_bytes() {
        let read = |bytes: &[u8], cap: usize| {
            let mut out = Vec::new();
            let inner = std::io::BufReader::with_capacity(cap, bytes);
            Utf8Reader::new(inner).read_to_end(&mut out).map(|_| out)
        };
        let text = "a\u{e9}\u{20ac}\u{1f600}b".repeat(3);
        for cap in 1..=9 {
            assert_eq!(
                read(text.as_bytes(), cap).unwrap(),
                text.as_bytes(),
                "{cap}"
            );
            let bad: [&[u8]; 4] = [b"ab\xffcd", b"a\xe2\x82", b"\xe2\x82x", b"\xed\xa0\x80"];
            for bytes in bad {
                let err = read(bytes, cap).unwrap_err();
                assert_eq!(err.kind(), ErrorKind::InvalidData, "{bytes:?} {cap}");
            }
        }
    }

    #[test]
    fn simulation_parameters_are_read_only_for_a_caller_meta() {
        let json = r#"{"modules": {"m": {
            "ports": {"p": {"direction": "input", "bits": [2], "offset": 1}},
            "cells": {"c": {"type": "$dff", "parameters": {"CLK_POLARITY": 1, "WIDTH": 8}}}
        }}}"#;
        for sim in [false, true] {
            let mut b = Builder::new(sim);
            let mut de = serde_json::Deserializer::from_str(json);
            Obj::<Netlist>::new(&mut b).deserialize(&mut de).unwrap();
            let params = &b.staged["m"].params;
            if !sim {
                assert!(params.is_empty());
                continue;
            }
            let cell = HashMap::from([("CLK_POLARITY".into(), "1".into())]);
            let port = HashMap::from([
                ("PORT_OFFSET".into(), "1".into()),
                ("PORT_UPTO".into(), "0".into()),
            ]);
            assert_eq!(*params, [("c".into(), cell), ("p".into(), port)]);
        }
    }

    #[test]
    fn bit_reads_ids_and_constants() {
        let json = r#"[2, 18446744073709551615, "0", "1", "x", "z"]"#;
        let bits: Vec<Bit> = serde_json::from_str(json).unwrap();
        let shown: Vec<String> = bits
            .iter()
            .map(|b| match b {
                Bit::Id(id) => id.to_string(),
                Bit::Const(c) => format!("'{}'", char::from(*c)),
            })
            .collect();
        assert_eq!(
            shown,
            ["2", "18446744073709551615", "'0'", "'1'", "'x'", "'z'"]
        );
        // The same inputs the untagged derive rejected.
        for bad in ["-1", "1.5", "null", "[2]"] {
            assert!(serde_json::from_str::<Bit>(bad).is_err(), "{bad}");
        }
    }
}
