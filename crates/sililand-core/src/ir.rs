use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use smol_str::{SmolStr, format_smolstr};

use crate::{name, pin_infer};

macro_rules! id_type {
    ($name:ident) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(pub u32);

        impl $name {
            pub fn index(self) -> usize {
                self.0 as usize
            }
        }
    };
}

id_type!(ModuleId);
id_type!(InstanceId);
id_type!(PortId);
id_type!(NetId);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceSpan {
    pub file: Arc<Path>,
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub file: PathBuf,
    pub line: Option<usize>,
    pub col: Option<usize>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BitRange {
    pub msb: Option<i32>,
    pub lsb: Option<i32>,
    pub expr: Option<SmolStr>,
}

impl BitRange {
    pub fn numeric(msb: i32, lsb: i32) -> Self {
        Self {
            msb: Some(msb),
            lsb: Some(lsb),
            expr: None,
        }
    }

    pub fn from_expr(expr: impl Into<SmolStr>) -> Self {
        Self {
            msb: None,
            lsb: None,
            expr: Some(expr.into()),
        }
    }

    pub fn width(&self) -> Option<u32> {
        match (self.msb, self.lsb) {
            (Some(m), Some(l)) => m.abs_diff(l).checked_add(1),
            _ => None,
        }
    }

    pub fn is_bus(&self) -> bool {
        match (self.msb, self.lsb) {
            (Some(m), Some(l)) => m != l,
            _ => self.expr.is_some(),
        }
    }

    pub fn label(&self) -> SmolStr {
        if let Some(expr) = &self.expr {
            format_smolstr!("[{expr}]")
        } else if let (Some(m), Some(l)) = (self.msb, self.lsb) {
            format_smolstr!("[{m}:{l}]")
        } else {
            SmolStr::default()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PortDir {
    Input,
    Output,
    InOut,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Port {
    pub id: PortId,
    pub name: SmolStr,
    pub dir: PortDir,
    pub range: Option<BitRange>,
    pub net_id: Option<NetId>,
}

impl Port {
    pub fn is_bus(&self) -> bool {
        self.range.as_ref().is_some_and(BitRange::is_bus)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parameter {
    pub name: SmolStr,
    pub default: Option<SmolStr>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortConn {
    pub port_name: Option<SmolStr>,
    pub port_index: usize,
    pub expr: SmolStr,
    pub net_ids: Vec<NetId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instance {
    pub id: InstanceId,
    pub name: SmolStr,
    pub module_name: SmolStr,
    pub module_id: ModuleId,
    pub connections: Vec<PortConn>,
    pub source_span: Option<SourceSpan>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum NetKind {
    #[default]
    Wire,
    Supply0,
    Supply1,
    Tri,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SeqKind {
    FlipFlop,
    Latch,
}

#[derive(Debug, Clone)]
pub struct CellPinMeta {
    pub name: SmolStr,
    pub dir: PortDir,
    pub is_pg: bool,
    pub is_clock: bool,
    /// Named by an `ff`/`latch` `clear` or `preset`.
    pub is_reset: bool,
    /// `signal_type : test_scan_*`.
    pub is_scan: bool,
    pub function: Option<SmolStr>,
    pub capacitance_pf: Option<f64>,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<CellPinMeta>() == 72);

impl PartialEq for CellPinMeta {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.dir == other.dir
            && self.is_pg == other.is_pg
            && self.is_clock == other.is_clock
            && self.is_reset == other.is_reset
            && self.is_scan == other.is_scan
            && self.function == other.function
            && self.capacitance_pf.map(f64::to_bits) == other.capacitance_pf.map(f64::to_bits)
    }
}

impl Eq for CellPinMeta {}

/// Where an effective pin direction, role or sequential kind comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinSource {
    /// The netlist's own port, a user module or a built-in gate.
    Declared,
    Liberty,
    Lef,
    /// Guessed from the pin and cell names (`--infer-pins`).
    Inferred,
}

/// One LEF or inferred pin; `dir` is `None` when LEF gives no `DIRECTION`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinHint {
    pub dir: Option<PortDir>,
    pub is_pg: bool,
    pub is_clock: bool,
    pub is_reset: bool,
    pub is_scan: bool,
}

/// The LEF or inferred pins of one cell type.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CellPinHints {
    pub seq: Option<SeqKind>,
    /// LEF `BUSBITCHARS`; `None` is `[]`.
    pub bus_bit_chars: Option<(char, char)>,
    pub pins: BTreeMap<SmolStr, PinHint>,
}

/// Pin hints beside `Design::cell_lib`, by leaf cell name, one layer per
/// source; read through the `Design::effective_*` helpers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PinHintLibrary {
    pub lef: BTreeMap<SmolStr, CellPinHints>,
    pub inferred: BTreeMap<SmolStr, CellPinHints>,
}

/// The source of each role a pin has, `None` for a role it lacks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PinRoleSources {
    pub pg: Option<PinSource>,
    pub clock: Option<PinSource>,
    pub reset: Option<PinSource>,
    pub scan: Option<PinSource>,
}

#[derive(Debug, Clone)]
pub struct CellMeta {
    pub name: SmolStr,
    pub area: Option<f64>,
    pub gate_kind: GateKind,
    pub seq: Option<SeqKind>,
    /// Signal `pin`s in declaration order first, followed by `pg_pin`s.
    pub pins: Vec<CellPinMeta>,
}

impl CellMeta {
    pub fn find_pin(&self, name: &str) -> Option<&CellPinMeta> {
        self.pins.iter().find(|p| p.name == name)
    }

    /// The member pins of bus `name` (`name[0]`, `name<1>`, ...), which a
    /// Liberty `bus` with member `pin`s keeps instead of `name` itself.
    pub fn bus_pins<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a CellPinMeta> {
        self.pins.iter().filter(move |p| {
            [('[', ']'), ('<', '>')]
                .into_iter()
                .any(|bus| name::strip_bus_bit(&p.name, bus) == Some(name))
        })
    }

    /// The direction of pin `name`, else the one every member of bus
    /// `name` shares.
    fn pin_dir(&self, name: &str) -> Option<PortDir> {
        if let Some(p) = self.find_pin(name) {
            return Some(p.dir);
        }
        let mut dirs = self.bus_pins(name).map(|p| p.dir);
        let dir = dirs.next()?;
        dirs.all(|d| d == dir).then_some(dir)
    }

    /// The `[pg, clock, reset, scan]` roles of pin `name`, else of bus
    /// `name`: power when every member is, any other role one member has.
    fn pin_roles(&self, name: &str) -> Option<[bool; 4]> {
        let roles = |p: &CellPinMeta| [p.is_pg, p.is_clock, p.is_reset, p.is_scan];
        if let Some(p) = self.find_pin(name) {
            return Some(roles(p));
        }
        (self.bus_pins(name).map(roles))
            .reduce(|a, b| [a[0] && b[0], a[1] || b[1], a[2] || b[2], a[3] || b[3]])
    }
}

impl PartialEq for CellMeta {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.area.map(f64::to_bits) == other.area.map(f64::to_bits)
            && self.gate_kind == other.gate_kind
            && self.seq == other.seq
            && self.pins == other.pins
    }
}

impl Eq for CellMeta {}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CellLibrary {
    pub cells: HashMap<SmolStr, CellMeta>,
}

impl CellLibrary {
    pub fn get(&self, name: &str) -> Option<&CellMeta> {
        self.cells.get(name)
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    pub fn len(&self) -> usize {
        self.cells.len()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Net {
    pub id: NetId,
    pub name: SmolStr,
    pub range: Option<BitRange>,
    pub is_port: bool,
    pub kind: NetKind,
}

impl Net {
    pub fn is_bus(&self) -> bool {
        self.range.as_ref().is_some_and(BitRange::is_bus)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssignEdge {
    pub lhs_nets: Vec<NetId>,
    pub rhs_nets: Vec<NetId>,
    pub lhs_expr: SmolStr,
    pub rhs_expr: SmolStr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GateKind {
    And,
    Or,
    Xor,
    Not,
    Mux,
    Dff,
    Add,
    Sub,
    Eq,
    Mem,
    Other,
    Nand,
    Nor,
    Xnor,
    /// Ordering and inequality comparisons: `<`, `<=`, `>`, `>=`, `!=`.
    Cmp,
}

impl GateKind {
    pub fn symbol_text(self) -> &'static str {
        match self {
            GateKind::And => "&",
            GateKind::Or => "≥1",
            GateKind::Xor => "=1",
            GateKind::Not => "~",
            GateKind::Mux => "MUX",
            GateKind::Dff => "DFF",
            GateKind::Add => "+",
            GateKind::Sub => "-",
            GateKind::Eq => "==",
            GateKind::Mem => "MEM",
            GateKind::Other => "CELL",
            GateKind::Nand => "NAND",
            GateKind::Nor => "NOR",
            GateKind::Xnor => "XNOR",
            GateKind::Cmp => "CMP",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModuleKind {
    UserModule,
    BlackBox,
    PrimitiveGate(GateKind),
}

impl ModuleKind {
    pub fn is_leaf(self) -> bool {
        !matches!(self, ModuleKind::UserModule)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module {
    pub id: ModuleId,
    pub name: SmolStr,
    pub kind: ModuleKind,
    pub params: Vec<Parameter>,
    pub ports: Vec<Port>,
    pub instances: Vec<Instance>,
    pub nets: Vec<Net>,
    pub assigns: Vec<AssignEdge>,
    pub source_span: Option<SourceSpan>,
}

impl Module {
    pub fn port(&self, id: PortId) -> &Port {
        &self.ports[id.index()]
    }

    pub fn instance(&self, id: InstanceId) -> &Instance {
        &self.instances[id.index()]
    }

    pub fn net(&self, id: NetId) -> &Net {
        &self.nets[id.index()]
    }

    pub fn find_port(&self, name: &str) -> Option<PortId> {
        self.ports.iter().find(|p| p.name == name).map(|p| p.id)
    }

    /// A built-in Verilog gate (`and` ... `buf`) or a `$` Yosys cell: its
    /// own ports win over any Liberty, LEF or inferred pin.
    pub fn is_builtin_gate(&self) -> bool {
        matches!(self.kind, ModuleKind::PrimitiveGate(_))
            && (self.name.starts_with('$')
                || matches!(
                    self.name.as_str(),
                    "and" | "or" | "xor" | "not" | "nand" | "nor" | "xnor" | "buf"
                ))
    }

    pub fn find_net(&self, name: &str) -> Option<NetId> {
        self.nets.iter().find(|n| n.name == name).map(|n| n.id)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct HierarchyPath(pub Vec<InstanceId>);

impl HierarchyPath {
    pub fn push(&mut self, id: InstanceId) {
        self.0.push(id);
    }

    pub fn pop(&mut self) -> Option<InstanceId> {
        self.0.pop()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DesignRef {
    Module(ModuleId),
    Instance(ModuleId, InstanceId),
    Port(ModuleId, PortId),
    Net(ModuleId, NetId),
    PhysicalCell(u32),
    PhysicalNet(u32),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Design {
    pub top_modules: Vec<ModuleId>,
    pub modules: Vec<Module>,
    pub diagnostics: Vec<Diagnostic>,
    pub cell_lib: Option<Arc<CellLibrary>>,
    /// LEF and inferred pins of the leaf cells, kept apart from `cell_lib`.
    pub pin_hints: Option<Arc<PinHintLibrary>>,
}

impl Design {
    pub fn module(&self, id: ModuleId) -> &Module {
        &self.modules[id.index()]
    }

    pub fn find_module(&self, name: &str) -> Option<ModuleId> {
        self.modules.iter().find(|m| m.name == name).map(|m| m.id)
    }

    pub fn primary_top(&self) -> Option<ModuleId> {
        self.top_modules
            .first()
            .copied()
            .or_else(|| self.modules.first().map(|m| m.id))
    }

    /// Liberty metadata for a leaf module (`BlackBox` or `PrimitiveGate`).
    /// User-defined modules sharing a cell name are never matched.
    pub fn cell_meta(&self, id: ModuleId) -> Option<&CellMeta> {
        let module = self.module(id);
        if !module.kind.is_leaf() {
            return None;
        }
        self.cell_lib.as_deref()?.get(module.name.as_str())
    }

    /// Whether `port_name` on leaf module `child_id` is declared as a Liberty
    /// `pg_pin`, or names a bus of only `pg_pin`s.
    pub fn is_pg_pin(&self, child_id: ModuleId, port_name: &str) -> bool {
        self.cell_meta(child_id)
            .and_then(|cell| cell.pin_roles(port_name))
            .is_some_and(|roles| roles[0])
    }

    /// The direction port `port_name` of leaf `child_id` works in, and where
    /// it comes from: the port's own for user modules, built-in gates and
    /// declared directions, else Liberty, LEF and inferred pins in that
    /// order; `(InOut, None)` when none of them says.
    pub fn effective_pin_dir(
        &self,
        child_id: ModuleId,
        port_name: &str,
        port_dir: PortDir,
    ) -> (PortDir, Option<PinSource>) {
        let module = self.module(child_id);
        if module.kind == ModuleKind::UserModule || module.is_builtin_gate() {
            return (port_dir, Some(PinSource::Declared));
        }
        if matches!(module.kind, ModuleKind::PrimitiveGate(_))
            && let Some(dir) = self.cell_meta(child_id).and_then(|c| c.pin_dir(port_name))
        {
            return (dir, Some(PinSource::Liberty));
        }
        if port_dir != PortDir::InOut {
            return (port_dir, Some(PinSource::Declared));
        }
        if let Some(dir) = self.lef_hint(&module.name, port_name).and_then(|h| h.dir) {
            return (dir, Some(PinSource::Lef));
        }
        if let Some(dir) = self
            .inferred_hint(&module.name, port_name)
            .and_then(|h| h.dir)
        {
            return (dir, Some(PinSource::Inferred));
        }
        (PortDir::InOut, None)
    }

    /// The source of each role of port `port_name` on leaf `child_id`:
    /// Liberty, then LEF (power and clock), then inferred pins. User modules
    /// and built-in gates keep their own: a built-in register's `C`/`CK`/`CLK`.
    pub fn effective_pin_roles(&self, child_id: ModuleId, port_name: &str) -> PinRoleSources {
        let module = self.module(child_id);
        let mut roles = PinRoleSources::default();
        let fixed = module.kind == ModuleKind::UserModule || module.is_builtin_gate();
        let meta = if fixed {
            None
        } else {
            self.cell_meta(child_id)
        };
        if meta.is_none()
            && module.kind == ModuleKind::PrimitiveGate(GateKind::Dff)
            && ["C", "CK", "CLK"]
                .iter()
                .any(|c| c.eq_ignore_ascii_case(port_name))
        {
            roles.clock = Some(PinSource::Declared);
        }
        if fixed {
            return roles;
        }
        if let Some(flags) = meta.and_then(|c| c.pin_roles(port_name)) {
            roles.adopt(flags, PinSource::Liberty);
        }
        if let Some(h) = self.lef_hint(&module.name, port_name) {
            roles.adopt([h.is_pg, h.is_clock, false, false], PinSource::Lef);
        }
        if let Some(h) = self.inferred_hint(&module.name, port_name) {
            let flags = [h.is_pg, h.is_clock, h.is_reset, h.is_scan];
            roles.adopt(flags, PinSource::Inferred);
        }
        roles
    }

    /// Where port `port_name` of leaf `child_id` is said to be a power pin.
    pub fn is_effective_pg_pin(&self, child_id: ModuleId, port_name: &str) -> Option<PinSource> {
        self.effective_pin_roles(child_id, port_name).pg
    }

    /// Whether `child_id` holds state: a built-in register (`Declared`), a
    /// Liberty `ff`/`latch` cell, or an inferred one. LEF never says.
    pub fn effective_seq(&self, child_id: ModuleId) -> Option<(SeqKind, PinSource)> {
        let module = self.module(child_id);
        if module.kind == ModuleKind::UserModule {
            return None;
        }
        let builtin = module.is_builtin_gate();
        if !builtin && let Some(kind) = self.cell_meta(child_id).and_then(|c| c.seq) {
            return Some((kind, PinSource::Liberty));
        }
        if module.kind == ModuleKind::PrimitiveGate(GateKind::Dff) {
            let latch = module.name.contains("dlatch") || module.name.contains("DLATCH");
            let kind = if latch {
                SeqKind::Latch
            } else {
                SeqKind::FlipFlop
            };
            return Some((kind, PinSource::Declared));
        }
        if builtin {
            return None;
        }
        let hints = self.pin_hints.as_deref()?.inferred.get(&module.name)?;
        hints.seq.map(|kind| (kind, PinSource::Inferred))
    }

    /// How many leaf cell types take at least one direction, role or
    /// sequential kind from LEF, and from inferred pins.
    pub fn pin_hint_counts(&self) -> (usize, usize) {
        if self.pin_hints.is_none() {
            return (0, 0);
        }
        let (mut lef, mut inferred) = (HashSet::new(), HashSet::new());
        for module in self.modules.iter().filter(|m| m.kind.is_leaf()) {
            let mut sources = vec![self.effective_seq(module.id).map(|s| s.1)];
            for port in &module.ports {
                let r = self.effective_pin_roles(module.id, &port.name);
                let dir = self.effective_pin_dir(module.id, &port.name, port.dir).1;
                sources.extend([dir, r.pg, r.clock, r.reset, r.scan]);
            }
            if sources.contains(&Some(PinSource::Lef)) {
                lef.insert(module.name.as_str());
            }
            if sources.contains(&Some(PinSource::Inferred)) {
                inferred.insert(module.name.as_str());
            }
        }
        (lef.len(), inferred.len())
    }

    /// The LEF pin `pin` of `cell`, also across bus-bit spellings
    /// (`A[0]` is `A<0>` under `BUSBITCHARS "<>"`), bit for bit.
    fn lef_hint(&self, cell: &str, pin: &str) -> Option<&PinHint> {
        let hints = self.pin_hints.as_deref()?.lef.get(cell)?;
        if let Some(hint) = hints.pins.get(pin) {
            return Some(hint);
        }
        let (open, close) = hints.bus_bit_chars.unwrap_or(('[', ']'));
        [('[', ']'), ('<', '>'), (open, close)]
            .into_iter()
            .find_map(|(o, c)| {
                let base = name::strip_bus_bit(pin, (o, c))?;
                let bit = &pin[base.len() + o.len_utf8()..pin.len() - c.len_utf8()];
                hints.pins.get(format!("{base}{open}{bit}{close}").as_str())
            })
    }

    /// The inferred pin `pin` of `cell`, or of its name without a bit index.
    fn inferred_hint(&self, cell: &str, pin: &str) -> Option<&PinHint> {
        let pins = &self.pin_hints.as_deref()?.inferred.get(cell)?.pins;
        pins.get(pin)
            .or_else(|| pins.get(pin_infer::strip_index(pin)))
    }

    /// Attaches `lib` to the design and promotes undefined `BlackBox` leaf
    /// modules that match `lib` to `PrimitiveGate` with updated port
    /// directions, preserving existing bit ranges, extra pins, and all
    /// `UserModule`s.
    pub fn apply_cell_library(&mut self, lib: Arc<CellLibrary>) {
        for module in &mut self.modules {
            if module.kind != ModuleKind::BlackBox {
                continue;
            }
            let Some(meta) = lib.get(module.name.as_str()) else {
                continue;
            };
            module.kind = ModuleKind::PrimitiveGate(meta.gate_kind);
            for port in &mut module.ports {
                if let Some(pin) = meta.find_pin(port.name.as_str()) {
                    port.dir = pin.dir;
                }
            }
        }
        self.cell_lib = Some(lib);
    }
}

impl PinRoleSources {
    /// Takes each of `[pg, clock, reset, scan]` set in `flags` from `source`
    /// unless an earlier source gave it.
    fn adopt(&mut self, flags: [bool; 4], source: PinSource) {
        let slots = [
            &mut self.pg,
            &mut self.clock,
            &mut self.reset,
            &mut self.scan,
        ];
        for (slot, set) in slots.into_iter().zip(flags) {
            if set && slot.is_none() {
                *slot = Some(source);
            }
        }
    }
}

/// Liberty `clear_preset_var1`/`clear_preset_var2`: the state (`L`, `H`,
/// `N`, `T`, `X`) when `clear` and `preset` are active together.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClearPresetAction {
    pub var1: Option<SmolStr>,
    pub var2: Option<SmolStr>,
}

/// A Liberty `ff (IQ, IQN)` / `latch (IQ, IQN)` group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeqMeta {
    pub kind: SeqKind,
    pub state_var: SmolStr,
    pub state_inv_var: Option<SmolStr>,
    pub clocked_on: Option<SmolStr>,
    pub next_state: Option<SmolStr>,
    pub enable: Option<SmolStr>,
    pub data_in: Option<SmolStr>,
    pub clear: Option<SmolStr>,
    pub preset: Option<SmolStr>,
    pub clear_preset: ClearPresetAction,
}

/// Simulation facts the loaders see but the IR does not keep.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SimMetadata {
    /// Liberty sequential cells by cell name.
    pub seq_cells: HashMap<SmolStr, SeqMeta>,
    /// Modules containing `always`/`initial` code.
    pub behavioral_modules: HashSet<SmolStr>,
    /// Yosys parameters by `(module, cell)`; port `offset`/`upto` by
    /// `(module, port)` as `PORT_OFFSET`/`PORT_UPTO`.
    pub yosys_cell_params: HashMap<(SmolStr, SmolStr), HashMap<SmolStr, SmolStr>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bit_range_width_handles_signed_and_u32_overflow() {
        assert_eq!(BitRange::numeric(7, 0).width(), Some(8));
        assert_eq!(BitRange::numeric(0, 7).width(), Some(8));
        assert_eq!(BitRange::numeric(5, 5).width(), Some(1));
        assert!(!BitRange::numeric(5, 5).is_bus());
        assert_eq!(BitRange::numeric(i32::MAX, -1).width(), Some(2_147_483_649));
        assert!(BitRange::numeric(i32::MAX, -1).is_bus());
        assert_eq!(BitRange::numeric(i32::MAX, i32::MIN).width(), None);
        assert_eq!(BitRange::numeric(i32::MIN, i32::MAX).width(), None);
        assert!(BitRange::numeric(i32::MAX, i32::MIN).is_bus());
        assert!(BitRange::from_expr("W-1:0").is_bus());
    }

    #[test]
    fn cell_library_eq_and_blackbox_only_promotion() {
        let mut cells = HashMap::new();
        cells.insert(
            SmolStr::new_static("INV_X1"),
            CellMeta {
                name: SmolStr::new_static("INV_X1"),
                area: Some(1.25),
                gate_kind: GateKind::Not,
                seq: None,
                pins: vec![
                    CellPinMeta {
                        name: SmolStr::new_static("A"),
                        dir: PortDir::Input,
                        is_pg: false,
                        is_clock: false,
                        is_reset: false,
                        is_scan: false,
                        function: None,
                        capacitance_pf: Some(0.002),
                    },
                    CellPinMeta {
                        name: SmolStr::new_static("Y"),
                        dir: PortDir::Output,
                        is_pg: false,
                        is_clock: false,
                        is_reset: false,
                        is_scan: false,
                        function: Some(SmolStr::new_static("!A")),
                        capacitance_pf: None,
                    },
                    CellPinMeta {
                        name: SmolStr::new_static("VDD"),
                        dir: PortDir::InOut,
                        is_pg: true,
                        is_clock: false,
                        is_reset: false,
                        is_scan: false,
                        function: None,
                        capacitance_pf: None,
                    },
                ],
            },
        );
        let lib = Arc::new(CellLibrary { cells });
        assert_eq!(lib, lib.clone());

        let bb = Module {
            id: ModuleId(0),
            name: SmolStr::new_static("INV_X1"),
            kind: ModuleKind::BlackBox,
            params: vec![],
            ports: vec![
                Port {
                    id: PortId(0),
                    name: SmolStr::new_static("A"),
                    dir: PortDir::InOut,
                    range: Some(BitRange::numeric(3, 0)),
                    net_id: None,
                },
                Port {
                    id: PortId(1),
                    name: SmolStr::new_static("VNW"),
                    dir: PortDir::InOut,
                    range: None,
                    net_id: None,
                },
            ],
            instances: vec![],
            nets: vec![],
            assigns: vec![],
            source_span: None,
        };
        let user_same_name = Module {
            id: ModuleId(1),
            name: SmolStr::new_static("INV_X1"),
            kind: ModuleKind::UserModule,
            params: vec![],
            ports: vec![],
            instances: vec![],
            nets: vec![],
            assigns: vec![],
            source_span: None,
        };
        let mut design = Design {
            top_modules: vec![ModuleId(1)],
            modules: vec![bb, user_same_name],
            diagnostics: vec![],
            cell_lib: None,
            pin_hints: None,
        };
        design.apply_cell_library(Arc::clone(&lib));

        assert_eq!(
            design.module(ModuleId(0)).kind,
            ModuleKind::PrimitiveGate(GateKind::Not)
        );
        assert_eq!(design.module(ModuleId(0)).ports[0].dir, PortDir::Input);
        assert_eq!(
            design.module(ModuleId(0)).ports[0].range,
            Some(BitRange::numeric(3, 0))
        );
        assert_eq!(design.module(ModuleId(0)).ports[1].dir, PortDir::InOut);
        assert_eq!(design.module(ModuleId(1)).kind, ModuleKind::UserModule);
        assert!(design.cell_meta(ModuleId(0)).is_some());
        assert!(design.cell_meta(ModuleId(1)).is_none());
        assert!(design.is_pg_pin(ModuleId(0), "VDD"));
        assert!(!design.is_pg_pin(ModuleId(0), "A"));
        assert!(!design.is_pg_pin(ModuleId(1), "VDD"));
    }
}
