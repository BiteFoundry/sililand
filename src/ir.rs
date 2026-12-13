use std::path::{Path, PathBuf};
use std::sync::Arc;

use smol_str::{SmolStr, format_smolstr};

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Net {
    pub id: NetId,
    pub name: SmolStr,
    pub range: Option<BitRange>,
    pub is_port: bool,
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
}
