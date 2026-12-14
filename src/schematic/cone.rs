//! Fanin / Fanout combinational logic cone traversal and `LayerId::LOGIC_CONE`
//! schematic overlay.

use std::collections::HashSet;

use crate::ir::{Design, DesignRef, InstanceId, ModuleId, NetId, PortId};
use crate::scene::{Layer, LayerId, Rgba, Scene};

const CONE_FANIN: Rgba = Rgba::rgb(77, 208, 255);
const CONE_FANOUT: Rgba = Rgba::rgb(255, 170, 51);
const CONE_BOTH: Rgba = Rgba::rgb(208, 112, 255);

/// Active logic-cone direction on a schematic pane (`B` / `F`).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConeDir {
    #[default]
    Off,
    Fanin,
    Fanout,
    Both,
}

impl ConeDir {
    pub fn toggle_fanin(self) -> Self {
        match self {
            Self::Off => Self::Fanin,
            Self::Fanin => Self::Off,
            Self::Fanout => Self::Both,
            Self::Both => Self::Fanout,
        }
    }

    pub fn toggle_fanout(self) -> Self {
        match self {
            Self::Off => Self::Fanout,
            Self::Fanout => Self::Off,
            Self::Fanin => Self::Both,
            Self::Both => Self::Fanin,
        }
    }

    pub fn has_fanin(self) -> bool {
        matches!(self, Self::Fanin | Self::Both)
    }

    pub fn has_fanout(self) -> bool {
        matches!(self, Self::Fanout | Self::Both)
    }

    pub fn is_active(self) -> bool {
        self != Self::Off
    }

    pub fn badge(self) -> Option<&'static str> {
        match self {
            Self::Off => None,
            Self::Fanin => Some("[Cone: In]"),
            Self::Fanout => Some("[Cone: Out]"),
            Self::Both => Some("[Cone: In+Out]"),
        }
    }
}

/// Combinational logic cone reached from `seed` inside `module_id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConeResult {
    pub module_id: ModuleId,
    pub seed: DesignRef,
    pub dir: ConeDir,
    pub fanin_instances: HashSet<InstanceId>,
    pub fanin_ports: HashSet<PortId>,
    pub fanin_nets: HashSet<NetId>,
    pub fanin_seq_stops: HashSet<InstanceId>,
    pub fanin_depth: usize,
    pub fanout_instances: HashSet<InstanceId>,
    pub fanout_ports: HashSet<PortId>,
    pub fanout_nets: HashSet<NetId>,
    pub fanout_seq_stops: HashSet<InstanceId>,
    pub fanout_depth: usize,
}

impl ConeResult {
    pub fn empty(module_id: ModuleId, seed: DesignRef, dir: ConeDir) -> Self {
        Self {
            module_id,
            seed,
            dir,
            fanin_instances: HashSet::new(),
            fanin_ports: HashSet::new(),
            fanin_nets: HashSet::new(),
            fanin_seq_stops: HashSet::new(),
            fanin_depth: 0,
            fanout_instances: HashSet::new(),
            fanout_ports: HashSet::new(),
            fanout_nets: HashSet::new(),
            fanout_seq_stops: HashSet::new(),
            fanout_depth: 0,
        }
    }
}

/// Computes the combinational fanin and/or fanout cone of `seed` inside
/// `module_id`. Full 0-1 BFS traversal is implemented in Track L1-A.
pub fn compute_cone(
    _design: &Design,
    module_id: ModuleId,
    seed: DesignRef,
    dir: ConeDir,
    _show_pg: bool,
) -> ConeResult {
    ConeResult::empty(module_id, seed, dir)
}

/// Removes any `LayerId::LOGIC_CONE` overlay layer and its items from `scene`.
pub fn strip_cone_overlay(scene: &mut Scene) {
    scene.items.retain(|it| it.layer != LayerId::LOGIC_CONE);
    scene.layers.retain(|l| l.id != LayerId::LOGIC_CONE);
}

/// Draws `cone` onto `LayerId::LOGIC_CONE` (full geometry is implemented in Track L1-A).
pub fn apply_cone_overlay(scene: &mut Scene, cone: &ConeResult) {
    strip_cone_overlay(scene);
    if !cone.dir.is_active() || scene.module_id != cone.module_id {
        return;
    }
    let color = match cone.dir {
        ConeDir::Fanin => CONE_FANIN,
        ConeDir::Fanout => CONE_FANOUT,
        ConeDir::Both | ConeDir::Off => CONE_BOTH,
    };
    let z_order = 910i32.max(scene.max_base_z().saturating_add(15));
    scene.layers.push(Layer {
        id: LayerId::LOGIC_CONE,
        name: "LogicCone".into(),
        z_order,
        visible: true,
        color,
        opacity: 255,
    });
}
