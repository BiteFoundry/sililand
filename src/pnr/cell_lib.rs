use crate::ir::ModuleKind;
use crate::pnr::CellKind;
use crate::scene::Rgba;

pub const ROW_H: i32 = 4;
pub const ROW_PITCH: i32 = 6;

pub fn template_for(kind: ModuleKind, _port_count: usize) -> (CellKind, i32, Rgba) {
    match kind {
        ModuleKind::UserModule | ModuleKind::BlackBox => (
            CellKind::Block,
            10,
            Rgba {
                r: 110,
                g: 168,
                b: 254,
                a: 90,
            },
        ),
        ModuleKind::PrimitiveGate(_) => (
            CellKind::Cell,
            6,
            Rgba {
                r: 110,
                g: 220,
                b: 210,
                a: 90,
            },
        ),
    }
}
