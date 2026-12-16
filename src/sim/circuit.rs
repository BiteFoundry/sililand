//! A design flattened into one bit-level circuit and its 4-state evaluation.
//!
//! Net bits of every instance merge through port connections into nodes
//! (union-find). Gates, cells, primitives and `assign`s become cells running
//! small op programs that drive slots; a node's value is the wired resolution
//! of its slots. Cells run in strongly-connected-component order: acyclic ones
//! once, a feedback loop until it settles or for [`MAX_DELTA_CYCLES`] rounds,
//! after which the bits still changing are forced to `X`.

use std::collections::HashMap;
use std::mem::{replace, take};
use std::slice::from_ref;

use smol_str::{SmolStr, format_smolstr};

use super::expr::{self, BitSrc};
use super::liberty_eval::{Bit4, Op, compile_function, eval_ops, gate, push};
use super::{SeqMeta, SimMetadata, SimPort};
use crate::ir::{
    AssignEdge, CellMeta, CellPinMeta, Design, Instance, Module, ModuleId, ModuleKind, NetId,
    NetKind, PortDir, SeqKind,
};
use Bit4::{One, X, Z, Zero};

/// Rounds a combinational feedback loop may take before its changing bits go `X`.
pub const MAX_DELTA_CYCLES: usize = 64;
const NONE: u32 = u32::MAX;

/// One flip-flop or latch bit, op indices (or [`NONE`]); the program's `j`th
/// element keeps its state in state variable `j`.
#[derive(Debug, Clone)]
struct SeqEl {
    ff: bool,
    clk: u32,
    next: u32,
    en: u32,
    /// `clear` and `preset`.
    rst: [u32; 2],
    /// `clear_preset_var1/2` as `L`, `H`, `N`, `T` or `X`.
    cp: [u8; 2],
    /// The inverted state variable.
    inv: u32,
}

#[derive(Debug, Clone, Default)]
struct Prog {
    ops: Vec<Op>,
    outs: Vec<u32>,
    seq: Vec<SeqEl>,
    n_state: u32,
    n_ins: u32,
}

impl Prog {
    /// The inputs the ops `roots` (other than [`NONE`]) read.
    fn reads(&self, roots: impl IntoIterator<Item = u32>) -> Vec<bool> {
        let mut live = vec![false; self.ops.len()];
        for r in roots.into_iter().filter(|&r| r != NONE) {
            live[r as usize] = true;
        }
        let mut deps = vec![false; self.n_ins as usize];
        for i in (0..self.ops.len()).rev() {
            if !live[i] {
                continue;
            }
            match self.ops[i] {
                Op::In(k) => deps[k as usize] = true,
                Op::Buf(a) | Op::Not(a) => live[a as usize] = true,
                Op::And(a, b) | Op::Or(a, b) | Op::Xor(a, b) => {
                    live[a as usize] = true;
                    live[b as usize] = true;
                }
                Op::Mux(s, a, b) => [s, a, b].into_iter().for_each(|x| live[x as usize] = true),
                Op::St(_) | Op::K(_) => {}
            }
        }
        deps
    }

    /// Inputs that can change an output without a clock edge.
    fn async_inputs(&self) -> Vec<bool> {
        if self.seq.is_empty() {
            return self.reads(0..self.ops.len() as u32);
        }
        let mut roots = self.outs.clone();
        for e in &self.seq {
            roots.extend(e.rst);
            if !e.ff {
                roots.extend([e.en, e.next]);
            }
        }
        self.reads(roots)
    }
}

#[derive(Debug, Clone, Copy)]
struct Cell {
    prog: u32,
    ins: u32,
    outs: u32,
    st: u32,
    /// First index into `prev_clk`.
    seq: u32,
}

#[derive(Default)]
pub(crate) struct Circuit {
    progs: Vec<Prog>,
    cells: Vec<Cell>,
    cell_ins: Vec<u32>,
    cell_outs: Vec<u32>,
    ff_cells: Vec<u32>,
    state: Vec<Bit4>,
    prev_clk: Vec<Bit4>,
    pub slot_val: Vec<Bit4>,
    slot_node: Vec<u32>,
    sticky: Vec<bool>,
    pub node_val: Vec<Bit4>,
    node_slots: Vec<Vec<u32>>,
    node_readers: Vec<Vec<u32>>,
    order: Vec<u32>,
    sccs: Vec<(u32, u32, bool)>,
    dirty: Vec<bool>,
    /// Nodes changed since [`Circuit::take_changed`], possibly repeated.
    changed: Vec<u32>,
    pub oscillating: bool,
    /// Scratch: the running cell's input values and op results.
    ins: Vec<Bit4>,
    vals: Vec<Bit4>,
}

/// A net of one module instance: the waveform signal it records into.
pub(crate) struct SimSignal {
    /// Instance names from the top module's own name down.
    pub scope: Vec<SmolStr>,
    pub name: SmolStr,
    pub bit_range: Option<SmolStr>,
}

/// Everything [`build`] produces.
pub(crate) struct Built {
    pub circuit: Circuit,
    /// Every net of every module instance, with its nodes LSB-first.
    pub signals: Vec<(SimSignal, Vec<u32>)>,
    /// Top-level input and inout ports, with their driver slots LSB-first.
    pub ports: Vec<(SimPort, Vec<u32>)>,
    /// Flip-flop/latch instance paths (`u_rf/U_REG_0`) to their state index.
    pub ff_paths: HashMap<SmolStr, u32>,
    pub blackbox: usize,
}

/// Pin names to their builder bits, LSB-first.
type Conns = HashMap<SmolStr, Vec<u32>>;
type Names<'a> = HashMap<&'a str, NetId>;

/// The builder; `c` collects cells and slots with bit (not yet node) indices.
struct B<'a> {
    d: &'a Design,
    meta: &'a SimMetadata,
    c: Circuit,
    uf: Vec<u32>,
    /// Liberty cell programs by cell name.
    cache: HashMap<SmolStr, u32>,
    stack: Vec<ModuleId>,
    signals: Vec<(SimSignal, Vec<u32>)>,
    clk_bits: Vec<u32>,
    ff_paths: HashMap<SmolStr, u32>,
    bb_inout: Vec<u32>,
    blackbox: usize,
}

/// Flattens `top` into a [`Circuit`]; `Err` names why it cannot be simulated.
pub(crate) fn build(d: &Design, top: ModuleId, meta: &SimMetadata) -> Result<Built, String> {
    let mut b = B {
        d,
        meta,
        c: Circuit::default(),
        uf: Vec::new(),
        cache: HashMap::new(),
        stack: Vec::new(),
        signals: Vec::new(),
        clk_bits: Vec::new(),
        ff_paths: HashMap::new(),
        bb_inout: Vec::new(),
        blackbox: 0,
    };
    let m = d.module(top);
    let base = b.module(top, from_ref(&m.name), "")?;
    let mut ports = Vec::new();
    for p in m.ports.iter().filter(|p| p.dir != PortDir::Output) {
        let Some(net) = p.net_id.or_else(|| m.find_net(&p.name)) else {
            continue;
        };
        let (msb, lsb) = expr::net_bounds(m, net)?;
        let inout = p.dir == PortDir::InOut;
        let first = base[net.index()];
        let bits = first..=first + msb.abs_diff(lsb);
        let slots = bits.map(|bit| b.slot(bit, if inout { Z } else { Zero }));
        let port = SimPort {
            name: p.name.clone(),
            msb,
            lsb,
            inout,
            clock: false,
            active_low: super::active_low(&p.name),
        };
        ports.push((port, slots.collect()));
    }
    Ok(b.finish(ports))
}

impl B<'_> {
    fn alloc(&mut self, w: u32) -> u32 {
        let base = self.uf.len() as u32;
        self.uf.extend(base..base + w);
        base
    }

    fn find(&mut self, mut x: u32) -> u32 {
        while self.uf[x as usize] != x {
            let p = self.uf[x as usize];
            self.uf[x as usize] = self.uf[p as usize];
            x = p;
        }
        x
    }

    fn union(&mut self, a: u32, b: u32) {
        let (a, b) = (self.find(a), self.find(b));
        self.uf[a as usize] = b;
    }

    fn slot(&mut self, bit: u32, init: Bit4) -> u32 {
        self.c.slot_node.push(bit);
        self.c.slot_val.push(init);
        self.c.slot_val.len() as u32 - 1
    }

    /// The builder bit of `b` in a module whose nets start at `base`; a
    /// constant gets a fresh bit it drives.
    fn bit(&mut self, base: &[u32], b: BitSrc) -> u32 {
        match b {
            BitSrc::Net(id, o) => base[id.index()] + o,
            BitSrc::K(v) => {
                let x = self.alloc(1);
                self.slot(x, v);
                x
            }
        }
    }

    /// Adds a cell of program `prog` reading bits `ins` and driving `outs`;
    /// returns its first state index.
    fn add_cell(&mut self, prog: u32, ins: Vec<u32>, outs: Vec<Option<u32>>) -> u32 {
        let c = &mut self.c;
        let p = &c.progs[prog as usize];
        let st = c.state.len() as u32;
        if p.seq.iter().any(|e| e.ff) {
            c.ff_cells.push(c.cells.len() as u32);
        }
        let clocks = p.reads(p.seq.iter().filter(|e| e.ff).map(|e| e.clk));
        let clocks = ins.iter().zip(clocks).filter(|c| c.1).map(|c| *c.0);
        self.clk_bits.extend(clocks);
        let cell = Cell {
            prog,
            ins: c.cell_ins.len() as u32,
            outs: c.cell_outs.len() as u32,
            st,
            seq: c.prev_clk.len() as u32,
        };
        c.cells.push(cell);
        c.state.resize((st + p.n_state) as usize, Zero);
        c.prev_clk.resize(cell.seq as usize + p.seq.len(), X);
        c.cell_ins.extend(ins);
        for out in outs {
            let slot = out.map_or(NONE, |bit| self.slot(bit, Z));
            self.c.cell_outs.push(slot);
        }
        st
    }

    /// Adds a cell running `pb`'s program.
    fn add_pb(&mut self, mut pb: Pb) -> u32 {
        (pb.p.n_state, pb.p.n_ins) = (pb.p.seq.len() as u32, pb.ins.len() as u32);
        self.c.progs.push(pb.p);
        self.add_cell(self.c.progs.len() as u32 - 1, pb.ins, pb.out_bits)
    }

    fn module(&mut self, id: ModuleId, scope: &[SmolStr], path: &str) -> Result<Vec<u32>, String> {
        let m = self.d.module(id);
        let name = &m.name;
        if self.stack.contains(&id) {
            return Err(format!("module `{name}` instantiates itself"));
        }
        if self.meta.behavioral_modules.contains(name) {
            return Err(format!("`{name}` is behavioral RTL (always/initial)"));
        }
        let outs = m.ports.iter().any(|p| p.dir == PortDir::Output);
        if outs && m.instances.is_empty() && m.assigns.is_empty() {
            let why = "drives its outputs with no gate or assign";
            return Err(format!("`{name}` {why}"));
        }
        self.stack.push(id);
        let mut base = Vec::with_capacity(m.nets.len());
        for net in &m.nets {
            let (msb, lsb) = expr::net_bounds(m, net.id)?;
            let w = msb.abs_diff(lsb) + 1;
            let b = self.alloc(w);
            base.push(b);
            let signal = SimSignal {
                scope: scope.to_vec(),
                name: net.name.clone(),
                bit_range: net.range.as_ref().map(|r| r.label()),
            };
            self.signals.push((signal, (b..b + w).collect()));
            let v = match net.kind {
                NetKind::Supply0 => Zero,
                NetKind::Supply1 => One,
                _ => continue,
            };
            for x in b..b + w {
                self.slot(x, v);
            }
        }
        let names = expr::net_names(m);
        for a in &m.assigns {
            self.assign(m, &names, &base, a)?;
        }
        for inst in &m.instances {
            self.instance(m, &names, &base, inst, scope, path)?;
        }
        self.stack.pop();
        Ok(base)
    }

    fn assign(
        &mut self,
        m: &Module,
        names: &Names,
        base: &[u32],
        a: &AssignEdge,
    ) -> Result<(), String> {
        let lhs = expr::parse(&a.lhs_expr, m, names)?
            .and_then(|e| expr::plain_bits(&e))
            .ok_or_else(|| format!("unsupported assign target `{}`", a.lhs_expr))?;
        let rhs = expr::parse(&a.rhs_expr, m, names)?.ok_or("empty assign")?;
        let mut pb = Pb::default();
        for &t in &lhs {
            let BitSrc::Net(id, o) = t else {
                return Err(format!("constant assign target `{}`", a.lhs_expr));
            };
            pb.out_bits.push(Some(base[id.index()] + o));
        }
        let w = (lhs.len() as u32).max(rhs.width());
        let bits = expr::emit(&rhs, w, &mut pb.p.ops, &mut |s| match s {
            BitSrc::Net(id, o) => input(&mut pb.ins, Some(base[id.index()] + o)),
            BitSrc::K(v) => Op::K(v),
        });
        pb.p.outs = bits[..lhs.len()].to_vec();
        self.add_pb(pb);
        Ok(())
    }

    fn instance(
        &mut self,
        m: &Module,
        names: &Names,
        base: &[u32],
        inst: &Instance,
        scope: &[SmolStr],
        path: &str,
    ) -> Result<(), String> {
        let child = self.d.module(inst.module_id);
        let mut conns = Conns::new();
        for c in &inst.connections {
            let name = c.port_name.clone();
            let Some(port) = name.or_else(|| Some(child.ports.get(c.port_index)?.name.clone()))
            else {
                continue;
            };
            let bits = match expr::parse(&c.expr, m, names)? {
                None => Vec::new(),
                Some(e) => expr::plain_bits(&e)
                    .ok_or_else(|| format!("expression `{}` on {}.{port}", c.expr, inst.name))?,
            };
            conns.insert(port, bits.into_iter().map(|b| self.bit(base, b)).collect());
        }
        let inst_path = match path {
            "" => inst.name.clone(),
            _ => format_smolstr!("{path}/{}", inst.name),
        };
        if child.kind == ModuleKind::UserModule {
            let scope = [scope, from_ref(&inst.name)].concat();
            let cb = self.module(child.id, &scope, &inst_path)?;
            for p in &child.ports {
                let net = p.net_id.or_else(|| child.find_net(&p.name));
                let (Some(bits), Some(net)) = (conns.get(&p.name), net) else {
                    continue;
                };
                let (msb, lsb) = expr::net_bounds(child, net)?;
                for (i, &x) in bits.iter().enumerate().take(msb.abs_diff(lsb) as usize + 1) {
                    self.union(x, cb[net.index()] + i as u32);
                }
            }
            return Ok(());
        }
        let st = match self.d.cell_meta(child.id) {
            Some(cell) if cell.seq.is_none() || self.meta.seq_cells.contains_key(&cell.name) => {
                Some(self.liberty(cell, &conns))
            }
            None if matches!(child.kind, ModuleKind::PrimitiveGate(_)) => {
                self.prim(m, inst, child, &conns)
            }
            _ => None,
        };
        match st {
            None => self.blackbox(child, &conns),
            Some(st) if (st as usize) < self.c.state.len() => {
                _ = self.ff_paths.insert(inst_path, st)
            }
            Some(_) => {}
        }
        Ok(())
    }

    /// A Liberty cell: each output pin's `function`, plus its `ff`/`latch`.
    fn liberty(&mut self, cell: &CellMeta, conns: &Conns) -> u32 {
        let prog = *self.cache.entry(cell.name.clone()).or_insert_with(|| {
            let seq = self.meta.seq_cells.get(&cell.name);
            self.c.progs.push(liberty_prog(cell, seq));
            self.c.progs.len() as u32 - 1
        });
        // An unconnected input reads a fresh, undriven bit.
        let ins =
            lib_pins(cell, true).map(|p| conn(conns, &p.name, 0).unwrap_or_else(|| self.alloc(1)));
        let ins = ins.collect();
        let outs = lib_pins(cell, false).map(|p| conn(conns, &p.name, 0));
        self.add_cell(prog, ins, outs.collect())
    }

    /// Verilog gates and Yosys internal cells; `None` for an unknown type.
    fn prim(&mut self, m: &Module, inst: &Instance, child: &Module, conns: &Conns) -> Option<u32> {
        let ty = child.name.as_str();
        let key = (m.name.clone(), inst.name.clone());
        let params = self.meta.yosys_cell_params.get(&key);
        let param = |k: &str| params.and_then(|p| p.get(k)).map(SmolStr::as_str);
        let pos = |k: &str| param(k).is_none_or(|v| v.ends_with('1'));
        let width = |p: &str| conns.get(p).map_or(0, Vec::len);
        let y_w = width("Y").max(width("Q"));
        let mut pb = Pb::default();
        // A flip-flop or latch: `(ff, clock or enable pin, its polarity,
        // reset as (pin, polarity, value per bit), width)`.
        let mut seq = None;
        match ty {
            "and" | "nand" | "or" | "nor" | "xor" | "xnor" | "buf" | "not" => {
                let ports = |dir| child.ports.iter().filter(move |p| p.dir == dir);
                let ins: Vec<u32> = ports(PortDir::Input)
                    .map(|p| pb.port(conns, &p.name, 1)[0])
                    .collect();
                if ins.is_empty() {
                    return None;
                }
                let y = gate(&mut pb.p.ops, ty, &ins);
                ports(PortDir::Output).for_each(|p| pb.out(conns, &p.name, vec![y]));
            }
            "$_AND_" | "$_NAND_" | "$_OR_" | "$_NOR_" | "$_XOR_" | "$_XNOR_" | "$_NOT_"
            | "$_BUF_" => {
                let kind = ty[2..ty.len() - 1].to_ascii_lowercase();
                let mut ins = pb.port(conns, "A", 1);
                if !matches!(ty, "$_NOT_" | "$_BUF_") {
                    ins.extend(pb.port(conns, "B", 1));
                }
                let y = gate(&mut pb.p.ops, &kind, &ins);
                pb.out(conns, "Y", vec![y]);
            }
            "$_MUX_" | "$mux" => {
                let (a, b) = (pb.port(conns, "A", y_w), pb.port(conns, "B", y_w));
                let s = pb.port(conns, "S", 1)[0];
                let ab = a.into_iter().zip(b);
                let y = ab.map(|(a, b)| pb.op(Op::Mux(s, a, b))).collect();
                pb.out(conns, "Y", y);
            }
            _ if ty.starts_with("$_DFF_") || ty.starts_with("$_DLATCH_") => {
                let ff = ty.starts_with("$_DFF_");
                let code = ty.trim_start_matches(if ff { "$_DFF_" } else { "$_DLATCH_" });
                let code = code.trim_end_matches('_').as_bytes();
                if !matches!(code.len(), 1 | 3) {
                    return None;
                }
                let rst = (code.len() == 3).then(|| ("R", code[1] == b'P', vec![code[2] == b'1']));
                seq = Some((ff, if ff { "C" } else { "E" }, code[0] == b'P', rst, 1));
            }
            "$dff" | "$adff" | "$dlatch" => {
                let ff = ty != "$dlatch";
                let cp = if ff { "CLK" } else { "EN" };
                let value = param("ARST_VALUE").unwrap_or("").as_bytes();
                let one = |i: usize| value.len() > i && value[value.len() - 1 - i] == b'1';
                let rst = (ty == "$adff")
                    .then(|| ("ARST", pos("ARST_POLARITY"), (0..y_w).map(one).collect()));
                seq = Some((ff, cp, pos(&format!("{cp}_POLARITY")), rst, y_w));
            }
            "$and" | "$or" | "$xor" | "$xnor" | "$not" | "$add" | "$sub" | "$eq" => {
                let signed = !pos("A_SIGNED") && !pos("B_SIGNED") && params.is_some();
                let eq_w = width("A").max(width("B"));
                let ext_w = if ty == "$eq" { eq_w } else { y_w };
                let a = pb.ext(conns, "A", ext_w, signed);
                let b = pb.ext(conns, "B", ext_w, signed);
                let y = match ty {
                    "$add" | "$sub" => {
                        // `a + !b + 1` subtracts.
                        let mut c = pb.op(Op::K(Bit4::from_bool(ty == "$sub")));
                        let inv = c;
                        let sum = |(&x, y): (&u32, u32)| {
                            let y = pb.op(Op::Xor(y, inv));
                            let t = pb.op(Op::Xor(x, y));
                            let s = pb.op(Op::Xor(t, c));
                            let (g, p) = (pb.op(Op::And(x, y)), pb.op(Op::And(t, c)));
                            c = pb.op(Op::Or(g, p));
                            s
                        };
                        a.iter().zip(b).map(sum).collect()
                    }
                    "$eq" => {
                        let mut eq = pb.op(Op::K(One));
                        for (&x, y) in a.iter().zip(b) {
                            let e = gate(&mut pb.p.ops, "xnor", &[x, y]);
                            eq = pb.op(Op::And(eq, e));
                        }
                        let zero = pb.op(Op::K(Zero));
                        (0..y_w).map(|i| if i == 0 { eq } else { zero }).collect()
                    }
                    "$not" => a.iter().map(|&x| pb.op(Op::Not(x))).collect(),
                    _ => {
                        let bit = |(&x, y)| gate(&mut pb.p.ops, &ty[1..], &[x, y]);
                        a.iter().zip(b).map(bit).collect()
                    }
                };
                pb.out(conns, "Y", y);
            }
            _ => return None,
        }
        if let Some((ff, cp, c_pos, rst, w)) = seq {
            let c = pb.pin(conns, cp, c_pos);
            let rst = rst.map(|(r, r_pos, ones)| (pb.pin(conns, r, r_pos), ones));
            let d = pb.port(conns, "D", w);
            for (i, &next) in d.iter().enumerate() {
                // A reset clears a bit, or presets it when its value is 1.
                let mut r = [NONE; 2];
                if let Some((x, ones)) = &rst {
                    r[usize::from(ones[i])] = *x;
                }
                pb.p.seq.push(SeqEl {
                    ff,
                    clk: if ff { c } else { NONE },
                    next,
                    en: if ff { NONE } else { c },
                    rst: r,
                    cp: [b'X'; 2],
                    inv: NONE,
                });
            }
            let q = (0..w as u32).map(|i| pb.op(Op::St(i))).collect();
            pb.out(conns, "Q", q);
        }
        Some(self.add_pb(pb))
    }

    /// An unmodelled cell: known outputs and pins of unknown direction that
    /// nothing else drives read `X`.
    fn blackbox(&mut self, child: &Module, conns: &Conns) {
        self.blackbox += 1;
        for (name, bits) in conns {
            match child.find_port(name).map(|p| child.port(p).dir) {
                Some(PortDir::Output) => bits.iter().for_each(|&x| _ = self.slot(x, X)),
                Some(PortDir::Input) => {}
                _ => self.bb_inout.extend(bits),
            }
        }
    }

    fn finish(mut self, mut ports: Vec<(SimPort, Vec<u32>)>) -> Built {
        let mut roots = HashMap::new();
        let node: Vec<u32> = (0..self.uf.len() as u32)
            .map(|b| {
                let (r, n) = (self.find(b), roots.len() as u32);
                *roots.entry(r).or_insert(n)
            })
            .collect();
        let n_nodes = roots.len();
        let mut driven = vec![false; n_nodes];
        for &b in &self.c.slot_node {
            driven[node[b as usize] as usize] = true;
        }
        for b in take(&mut self.bb_inout) {
            if !driven[node[b as usize] as usize] {
                self.slot(b, X);
            }
        }
        let mut c = take(&mut self.c);
        let bits = c.slot_node.iter_mut().chain(&mut c.cell_ins);
        let bits = bits.chain(&mut self.clk_bits);
        let bits = bits.chain(self.signals.iter_mut().flat_map(|s| &mut s.1));
        bits.for_each(|b| *b = node[*b as usize]);
        c.node_slots = vec![Vec::new(); n_nodes];
        for (s, &n) in c.slot_node.iter().enumerate() {
            c.node_slots[n as usize].push(s as u32);
        }
        // Readers of each node, and those an output depends on without a clock.
        let deps: Vec<Vec<bool>> = c.progs.iter().map(Prog::async_inputs).collect();
        c.node_readers = vec![Vec::new(); n_nodes];
        let mut dep_readers = c.node_readers.clone();
        for (i, cell) in c.cells.iter().enumerate() {
            for k in 0..c.progs[cell.prog as usize].n_ins {
                let n = c.cell_ins[(cell.ins + k) as usize] as usize;
                c.node_readers[n].push(i as u32);
                if deps[cell.prog as usize][k as usize] {
                    dep_readers[n].push(i as u32);
                }
            }
        }
        let mut succ = vec![Vec::new(); c.cells.len()];
        for (i, cell) in c.cells.iter().enumerate() {
            let outs = &c.cell_outs[cell.outs as usize..][..c.progs[cell.prog as usize].outs.len()];
            for &s in outs.iter().filter(|&&s| s != NONE) {
                succ[i].extend(&dep_readers[c.slot_node[s as usize] as usize]);
            }
        }
        (c.order, c.sccs) = sccs(&succ);
        // Clocks are the ports that reach a flip-flop clock pin, else those
        // named `clk`/`clock`/`ck`.
        let mut clk = vec![false; n_nodes];
        self.clk_bits.iter().for_each(|&n| clk[n as usize] = true);
        let feeds = |s: &[u32]| s.iter().any(|&s| clk[c.slot_node[s as usize] as usize]);
        let named = !ports.iter().any(|(_, s)| feeds(s));
        for (p, s) in &mut ports {
            let name = p.name.to_ascii_lowercase();
            p.clock = feeds(s) || (named && matches!(name.as_str(), "clk" | "clock" | "ck"));
        }
        c.sticky = vec![false; c.slot_node.len()];
        c.dirty = vec![true; c.cells.len()];
        c.node_val = (0..n_nodes as u32).map(|n| c.resolve(n)).collect();
        Built {
            circuit: c,
            signals: self.signals,
            ports,
            ff_paths: self.ff_paths,
            blackbox: self.blackbox,
        }
    }
}

/// A Liberty cell's signal input pins, or its outputs (and pins with a
/// `function`).
fn lib_pins(cell: &CellMeta, input: bool) -> impl Iterator<Item = &CellPinMeta> {
    cell.pins.iter().filter(move |p| {
        let out = p.dir == PortDir::Output || p.function.is_some();
        !p.is_pg && (p.dir == PortDir::Input) == input && (input || out)
    })
}

/// The program of a Liberty cell: its output functions and `seq` group.
fn liberty_prog(cell: &CellMeta, seq: Option<&SeqMeta>) -> Prog {
    let pins = lib_pins(cell, true).enumerate();
    let mut vars: HashMap<&str, Op> = pins
        .map(|(i, p)| (p.name.as_str(), Op::In(i as u32)))
        .collect();
    if let Some(s) = seq {
        vars.insert(&s.state_var, Op::St(0));
        if let Some(inv) = &s.state_inv_var {
            vars.insert(inv, Op::St(1));
        }
    }
    // Op 0 is what an output with no (or a malformed) function reads.
    let mut ops = vec![Op::K(X)];
    let mut f = |e: &Option<SmolStr>| compile_function(e.as_deref()?, &vars, &mut ops);
    let outs = lib_pins(cell, false).map(|p| f(&p.function).unwrap_or(0));
    let outs = outs.collect();
    let mut f = |e: &Option<SmolStr>| f(e).unwrap_or(NONE);
    let seq = seq.map(|s| {
        let ff = s.kind == SeqKind::FlipFlop;
        let code = |v: &Option<SmolStr>| {
            let c = v.as_ref().and_then(|v| v.bytes().next());
            c.map_or(b'X', |c| c.to_ascii_uppercase())
        };
        SeqEl {
            ff,
            clk: f(&s.clocked_on),
            next: f(if ff { &s.next_state } else { &s.data_in }),
            en: f(&s.enable),
            rst: [f(&s.clear), f(&s.preset)],
            cp: [code(&s.clear_preset.var1), code(&s.clear_preset.var2)],
            inv: if s.state_inv_var.is_some() { 1 } else { NONE },
        }
    });
    Prog {
        n_state: seq.as_ref().map_or(0, |e| 1 + u32::from(e.inv != NONE)),
        n_ins: lib_pins(cell, true).count() as u32,
        seq: seq.into_iter().collect(),
        outs,
        ops,
    }
}

/// Bit `i` of pin `name`, if connected.
fn conn(conns: &Conns, name: &str, i: usize) -> Option<u32> {
    conns.get(name)?.get(i).copied()
}

/// The op reading connection bit `x`: a new input among `ins`, or `Z` when
/// unconnected.
fn input(ins: &mut Vec<u32>, x: Option<u32>) -> Op {
    let Some(x) = x else { return Op::K(Z) };
    ins.push(x);
    Op::In(ins.len() as u32 - 1)
}

/// Builds a per-instance program from connection bits.
#[derive(Default)]
struct Pb {
    p: Prog,
    ins: Vec<u32>,
    out_bits: Vec<Option<u32>>,
}

impl Pb {
    fn op(&mut self, op: Op) -> u32 {
        push(&mut self.p.ops, op)
    }

    /// `w` bits of pin `name`, unconnected ones floating (`Z`).
    fn port(&mut self, conns: &Conns, name: &str, w: usize) -> Vec<u32> {
        let bits = (0..w).map(|i| conn(conns, name, i));
        bits.map(|x| push(&mut self.p.ops, input(&mut self.ins, x)))
            .collect()
    }

    /// Bit 0 of pin `name`, inverted unless `positive`.
    fn pin(&mut self, conns: &Conns, name: &str, positive: bool) -> u32 {
        let x = self.port(conns, name, 1)[0];
        if positive { x } else { self.op(Op::Not(x)) }
    }

    /// Pin `name` widened to `w` (zero- or sign-extended) or truncated.
    fn ext(&mut self, conns: &Conns, name: &str, w: usize, signed: bool) -> Vec<u32> {
        let n = conns.get(name).map_or(0, Vec::len);
        let mut v = self.port(conns, name, n.min(w));
        let fill = match v.last() {
            Some(&msb) if signed => msb,
            _ => self.op(Op::K(Zero)),
        };
        v.resize(w, fill);
        v
    }

    /// Drives pin `name` with `ops`, LSB-first.
    fn out(&mut self, conns: &Conns, name: &str, ops: Vec<u32>) {
        for (i, op) in ops.into_iter().enumerate() {
            self.p.outs.push(op);
            self.out_bits.push(conn(conns, name, i));
        }
    }
}

/// Tarjan's strongly connected components of the cell graph, as an
/// evaluation order and `(start, end, cyclic)` ranges in topological order.
fn sccs(succ: &[Vec<u32>]) -> (Vec<u32>, Vec<(u32, u32, bool)>) {
    let n = succ.len();
    let (mut index, mut low, mut on) = (vec![usize::MAX; n], vec![0; n], vec![false; n]);
    let (mut stack, mut next, mut comps) = (Vec::new(), 0, Vec::new());
    for root in 0..n {
        if index[root] != usize::MAX {
            continue;
        }
        let mut call = vec![(root, 0)];
        while let Some(&mut (v, ref mut i)) = call.last_mut() {
            if *i == 0 {
                (index[v], low[v], next) = (next, next, next + 1);
                stack.push(v);
                on[v] = true;
            }
            if let Some(&w) = succ[v].get(*i) {
                let w = w as usize;
                *i += 1;
                if index[w] == usize::MAX {
                    call.push((w, 0));
                } else if on[w] {
                    low[v] = low[v].min(index[w]);
                }
                continue;
            }
            call.pop();
            if let Some(&(u, _)) = call.last() {
                low[u] = low[u].min(low[v]);
            }
            if low[v] == index[v] {
                let at = stack.iter().rposition(|&w| w == v).unwrap_or(0);
                let comp = stack.split_off(at);
                comp.iter().for_each(|&w| on[w] = false);
                comps.push(comp);
            }
        }
    }
    let (mut order, mut ranges) = (Vec::with_capacity(n), Vec::with_capacity(comps.len()));
    for comp in comps.into_iter().rev() {
        let cyclic = comp.len() > 1 || succ[comp[0]].contains(&(comp[0] as u32));
        let start = order.len() as u32;
        order.extend(comp.iter().rev().map(|&c| c as u32));
        ranges.push((start, order.len() as u32, cyclic));
    }
    (order, ranges)
}

impl Circuit {
    fn resolve(&self, n: u32) -> Bit4 {
        let slots = self.node_slots[n as usize].iter();
        slots.fold(Z, |a, &s| a.resolve(self.slot_val[s as usize]))
    }

    /// Sets driver `slot` to `v` (`X` while forced), updating its node and
    /// marking its readers.
    pub fn drive(&mut self, slot: u32, v: Bit4) {
        let s = slot as usize;
        let v = if self.sticky[s] { X } else { v };
        if replace(&mut self.slot_val[s], v) == v {
            return;
        }
        let n = self.slot_node[s];
        let nv = self.resolve(n);
        if replace(&mut self.node_val[n as usize], nv) != nv {
            for &r in &self.node_readers[n as usize] {
                self.dirty[r as usize] = true;
            }
            self.changed.push(n);
        }
    }

    /// Nodes whose value changed since the last call.
    pub fn take_changed(&mut self) -> Vec<u32> {
        take(&mut self.changed)
    }

    /// Runs cell `c`'s program into `vals`, applying latch transparency
    /// and asynchronous clear/preset to its state first.
    fn run(&mut self, progs: &[Prog], c: usize) {
        let cell = self.cells[c];
        let p = &progs[cell.prog as usize];
        let ins = self.cell_ins[cell.ins as usize..][..p.n_ins as usize].iter();
        self.ins.clear();
        self.ins.extend(ins.map(|&n| self.node_val[n as usize]));
        let st = cell.st as usize..(cell.st + p.n_state) as usize;
        eval_ops(&p.ops, &self.ins, &self.state[st.clone()], &mut self.vals);
        if p.seq.is_empty() {
            return;
        }
        let state = &mut self.state[st.clone()];
        let before = state.to_vec();
        for (j, e) in p.seq.iter().enumerate() {
            let get = |i: u32| self.vals.get(i as usize).copied();
            let mut s = state[j];
            let mut sn = None;
            if let Some(en) = get(e.en) {
                let d = Bit4::mux(en, s, self.vals[e.next as usize]);
                if d != s {
                    s = d.logic();
                    sn = Some(s.not());
                }
            }
            let (c, p) = (get(e.rst[0]), get(e.rst[1]));
            let on = |v: Option<Bit4>| v == Some(One);
            let unk = |v: Option<Bit4>| matches!(v, Some(X | Z));
            if on(c) && on(p) {
                let pick = |code: u8, cur: Bit4| match code {
                    b'L' => Zero,
                    b'H' => One,
                    b'N' => cur,
                    b'T' => cur.not(),
                    _ => X,
                };
                let inv = state.get(e.inv as usize).copied().unwrap_or(s.not());
                (s, sn) = (pick(e.cp[0], s), Some(pick(e.cp[1], inv)));
            } else if on(c) || on(p) {
                let known = !unk(c) && !unk(p);
                s = if known { Bit4::from_bool(on(p)) } else { X };
                sn = Some(s.not());
            } else if (unk(c) && s != Zero) || (unk(p) && s != One) {
                (s, sn) = (X, Some(X));
            }
            state[j] = s;
            if let (Some(sn), Some(inv)) = (sn, state.get_mut(e.inv as usize)) {
                *inv = sn;
            }
        }
        if *state != before[..] {
            eval_ops(&p.ops, &self.ins, &self.state[st], &mut self.vals);
        }
    }

    /// Evaluates dirty cells until the circuit is stable.
    fn stabilize(&mut self) {
        let progs = take(&mut self.progs);
        for k in 0..self.sccs.len() {
            let (a, b, cyclic) = self.sccs[k];
            let (mut rounds, mut forced) = (0, Vec::<u32>::new());
            loop {
                let mut any = false;
                for i in a..b {
                    let c = self.order[i as usize] as usize;
                    if !self.dirty[c] {
                        continue;
                    }
                    self.dirty[c] = false;
                    self.run(&progs, c);
                    let cell = self.cells[c];
                    for (k, &o) in progs[cell.prog as usize].outs.iter().enumerate() {
                        let slot = self.cell_outs[cell.outs as usize + k];
                        if slot != NONE {
                            self.drive(slot, self.vals[o as usize]);
                        }
                    }
                    any = true;
                }
                // An acyclic cell runs once.
                if !any || !cyclic {
                    break;
                }
                rounds += 1;
                if rounds % MAX_DELTA_CYCLES == 0 {
                    // Still changing: force the cells still being triggered
                    // (all of the loop on a second pass) to `X`.
                    self.oscillating = true;
                    for i in a..b {
                        let c = self.order[i as usize] as usize;
                        if self.dirty[c] || rounds > MAX_DELTA_CYCLES {
                            let cell = self.cells[c];
                            let n = progs[cell.prog as usize].outs.len();
                            let outs = &self.cell_outs[cell.outs as usize..][..n];
                            forced.extend(outs.iter().filter(|&&s| s != NONE));
                        }
                    }
                    forced.iter().for_each(|&s| self.sticky[s as usize] = true);
                }
            }
            forced.iter().for_each(|&s| self.sticky[s as usize] = false);
        }
        self.progs = progs;
    }

    /// Samples every flip-flop clock: on a rising edge against `prev_clk` the
    /// next state is taken from the pre-edge values of all flip-flops at once
    /// (outputs change only in the next [`Circuit::stabilize`]). With `sample`
    /// false only `prev_clk` is recorded. Returns whether any state was
    /// committed.
    fn clock_edges(&mut self, sample: bool) -> bool {
        let progs = take(&mut self.progs);
        let mut any = false;
        for i in 0..self.ff_cells.len() {
            let c = self.ff_cells[i] as usize;
            self.run(&progs, c);
            let cell = self.cells[c];
            for (j, e) in progs[cell.prog as usize].seq.iter().enumerate() {
                if !e.ff || e.clk == NONE {
                    continue;
                }
                let clk = self.vals[e.clk as usize];
                let prev = replace(&mut self.prev_clk[cell.seq as usize + j], clk);
                // A possible edge (`0 -> X`, `X -> 1`) keeps only a value
                // the state already holds.
                if !sample || prev == One || clk == Zero || prev == clk {
                    continue;
                }
                let st = cell.st as usize + j;
                let d = self.vals[e.next as usize].logic();
                let rising = prev == Zero && clk == One;
                let v = if rising || d == self.state[st] { d } else { X };
                self.state[st] = v;
                if e.inv != NONE {
                    self.state[(cell.st + e.inv) as usize] = v.not();
                }
                (self.dirty[c], any) = (true, true);
            }
        }
        self.progs = progs;
        any
    }

    /// One input event: settle, then clock every flip-flop that saw an edge,
    /// settling again after each commit (cascaded clocks included).
    pub fn step(&mut self) {
        self.oscillating = false;
        self.stabilize();
        for _ in 0..MAX_DELTA_CYCLES {
            if !self.clock_edges(true) {
                break;
            }
            self.stabilize();
        }
    }

    /// Sets every state variable to `v`, then those in `seed`, inverted ones
    /// to the inverse; re-evaluates everything and records each flip-flop
    /// clock as its `prev_clk`, without clocking.
    pub fn reset(&mut self, v: Bit4, seed: impl IntoIterator<Item = (u32, Bit4)>) {
        self.state.fill(v);
        for (st, v) in seed {
            self.state[st as usize] = v;
        }
        for cell in &self.cells {
            let seq = self.progs[cell.prog as usize].seq.iter().enumerate();
            for (j, e) in seq.filter(|(_, e)| e.inv != NONE) {
                self.state[(cell.st + e.inv) as usize] = self.state[cell.st as usize + j].not();
            }
        }
        self.oscillating = false;
        self.dirty.fill(true);
        self.stabilize();
        self.clock_edges(false);
    }
}
