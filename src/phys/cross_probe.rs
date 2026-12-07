use std::collections::HashMap;

use crate::ir::{Design, DesignRef, ModuleId};
use crate::phys::{PhysRef, PhysicalLayout};

#[derive(Debug, Clone, Default)]
pub struct CrossProbeMap {
    pub module_id: Option<ModuleId>,
    pub phys_to_rtl: HashMap<PhysRef, DesignRef>,
    pub rtl_to_phys: HashMap<DesignRef, Vec<PhysRef>>,
}

impl CrossProbeMap {
    pub fn build(_design: &Design, module_id: ModuleId, _layout: &PhysicalLayout) -> Self {
        Self {
            module_id: Some(module_id),
            phys_to_rtl: HashMap::new(),
            rtl_to_phys: HashMap::new(),
        }
    }

    pub fn resolve(&self, r: PhysRef) -> DesignRef {
        if let Some(&rtl) = self.phys_to_rtl.get(&r) {
            return rtl;
        }
        match r {
            PhysRef::Component(id) => DesignRef::PhysicalCell(id),
            PhysRef::Net(id) => DesignRef::PhysicalNet(id),
        }
    }
}
