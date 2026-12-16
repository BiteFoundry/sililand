//! Bidirectional name/hierarchy matching and summary statistics between an RTL
//! module and a synthesized gate-level netlist (`--compare`).

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt::Write;

use crate::ir::{
    CellMeta, Design, DesignRef, GateKind, Instance, InstanceId, ModuleId, ModuleKind,
};
use crate::name::{cuts, plain, strip_bus_bit};
use crate::scene::{Layer, LayerId, Point, Primitive, Rgba, Scene, SceneItem};

/// Gold of the 1 -> N compare frames, as `box_tui::HIGHLIGHT_RGBA`.
const COMPARE_HIGHLIGHT: Rgba = Rgba::rgb(255, 214, 0);
const BUS: (char, char) = ('[', ']');

/// Gate breakdown and Liberty area summary for an RTL instance or whole gate module.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CompareSummary {
    pub gate_count: usize,
    pub seq_count: usize,
    pub comb_count: usize,
    pub total_area: Option<f64>,
    pub area_cells: usize,
    pub by_kind: Vec<(GateKind, usize)>,
}

impl CompareSummary {
    /// Formats `by_kind` as a compact comma-separated list (e.g. `"4 MUX, 2 AND, 2 DFF, 1 INV"`).
    pub fn format_breakdown(&self) -> String {
        let mut out = String::new();
        for (i, &(kind, count)) in self.by_kind.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            let _ = write!(out, "{count} {}", gate_kind_label(kind));
        }
        out
    }
}

fn gate_kind_label(kind: GateKind) -> &'static str {
    match kind {
        GateKind::Dff => "DFF",
        GateKind::Mux => "MUX",
        GateKind::Not => "INV",
        GateKind::And => "AND",
        GateKind::Or => "OR",
        GateKind::Xor => "XOR",
        GateKind::Nand => "NAND",
        GateKind::Nor => "NOR",
        GateKind::Xnor => "XNOR",
        GateKind::Add => "ADD",
        GateKind::Sub => "SUB",
        GateKind::Eq => "EQ",
        GateKind::Cmp => "CMP",
        GateKind::Mem => "MEM",
        GateKind::Other => "CELL",
    }
}

/// Bidirectional correspondence between one RTL module and one synthesized gate module.
#[derive(Debug, Clone)]
pub struct CompareMap {
    pub rtl_module: ModuleId,
    pub gate_module: ModuleId,
    pub rtl_to_gate: HashMap<DesignRef, Vec<DesignRef>>,
    pub gate_to_rtl: HashMap<DesignRef, DesignRef>,
    pub unmatched_rtl: usize,
    pub unmatched_gate: usize,
}

impl CompareMap {
    pub fn empty(rtl_module: ModuleId, gate_module: ModuleId) -> Self {
        Self {
            rtl_module,
            gate_module,
            rtl_to_gate: HashMap::new(),
            gate_to_rtl: HashMap::new(),
            unmatched_rtl: 0,
            unmatched_gate: 0,
        }
    }

    /// Builds a name/hierarchy map between `rtl_module` and `gate_module`.
    ///
    /// A gate instance belongs to the RTL instance of its exact name, else to
    /// the one owning its first hierarchy segment, cut at the first unescaped
    /// `/` or `.` (`u_alu/u_add/0`, `u_alu.u_add/0` and `u_lane[0]/U1` ->
    /// `u_alu`, `u_alu`, `u_lane`); one RTL instance may own many gates.
    /// A gate left over then takes the RTL instance named by its last segment
    /// (`blk/u_rf`) when no gate claimed that instance and no other leftover
    /// gate names it. Ports and nets match their own kind by exact name, else
    /// by the bus above a scalarized bit (`op_a[0]` -> `op_a`).
    pub fn build(rtl: &Design, rtl_module: ModuleId, gate: &Design, gate_module: ModuleId) -> Self {
        let mut map = Self::empty(rtl_module, gate_module);
        let (rm, gm) = (rtl.module(rtl_module), gate.module(gate_module));
        let rtl_insts: HashMap<Cow<str>, InstanceId> = rm
            .instances
            .iter()
            .map(|i| (plain(&i.name), i.id))
            .collect();
        /// The leftover gates naming one RTL instance by their last segment.
        enum Slot {
            One(InstanceId),
            Many,
        }
        let mut by_suffix: HashMap<InstanceId, Slot> = HashMap::new();
        // Instances linked so far on each side.
        let (mut rtl_linked, mut gate_linked) = (0, 0);
        let mut link = |map: &mut Self, r: InstanceId, g: InstanceId| {
            let rtl_ref = DesignRef::Instance(rtl_module, r);
            rtl_linked += usize::from(!map.rtl_to_gate.contains_key(&rtl_ref));
            gate_linked += 1;
            map.link(rtl_ref, DesignRef::Instance(gate_module, g));
        };
        for g in &gm.instances {
            let name = g.name.as_str();
            let first = cuts(name, '/')
                .next()
                .into_iter()
                .chain(cuts(name, '.').next())
                .min();
            let owner = rtl_insts.get(plain(name).as_ref()).copied().or_else(|| {
                let seg = plain(&name[..first?]);
                (rtl_insts.get(seg.as_ref()))
                    .or_else(|| rtl_insts.get(strip_bus_bit(&seg, BUS)?))
                    .copied()
            });
            if let Some(r) = owner {
                link(&mut map, r, g.id);
                continue;
            }
            let last = cuts(name, '/').chain(cuts(name, '.')).max();
            if let Some(&r) = last.and_then(|cut| rtl_insts.get(plain(&name[cut + 1..]).as_ref())) {
                (by_suffix.entry(r))
                    .and_modify(|slot| *slot = Slot::Many)
                    .or_insert(Slot::One(g.id));
            }
        }
        for (r, slot) in by_suffix {
            if let Slot::One(g) = slot
                && !map
                    .rtl_to_gate
                    .contains_key(&DesignRef::Instance(rtl_module, r))
            {
                link(&mut map, r, g);
            }
        }

        let rtl_ports: HashMap<Cow<str>, _> =
            rm.ports.iter().map(|p| (plain(&p.name), p.id)).collect();
        for p in &gm.ports {
            if let Some(r) = by_bus(&rtl_ports, &p.name) {
                map.link(
                    DesignRef::Port(rtl_module, r),
                    DesignRef::Port(gate_module, p.id),
                );
            }
        }
        let rtl_nets: HashMap<Cow<str>, _> =
            rm.nets.iter().map(|n| (plain(&n.name), n.id)).collect();
        for n in &gm.nets {
            if let Some(r) = by_bus(&rtl_nets, &n.name) {
                map.link(
                    DesignRef::Net(rtl_module, r),
                    DesignRef::Net(gate_module, n.id),
                );
            }
        }

        map.unmatched_rtl = rm.instances.len() - rtl_linked;
        map.unmatched_gate = gm.instances.len() - gate_linked;
        map
    }

    fn link(&mut self, rtl: DesignRef, gate: DesignRef) {
        self.rtl_to_gate.entry(rtl).or_default().push(gate);
        self.gate_to_rtl.insert(gate, rtl);
    }

    pub fn gate_matches(&self, rtl_ref: DesignRef) -> &[DesignRef] {
        self.rtl_to_gate.get(&rtl_ref).map_or(&[], Vec::as_slice)
    }

    pub fn rtl_owner(&self, gate_ref: DesignRef) -> Option<DesignRef> {
        self.gate_to_rtl.get(&gate_ref).copied()
    }

    /// Summary of the gate instances matched to `rtl_ref`.
    pub fn summary_for_rtl(&self, rtl_ref: DesignRef, gate: &Design) -> CompareSummary {
        let insts = self.gate_matches(rtl_ref).iter().filter_map(|&r| match r {
            DesignRef::Instance(m, id) => Some(gate.module(m).instance(id)),
            _ => None,
        });
        summarize(gate, insts)
    }

    /// Summary of every instance of the gate module, matched or not.
    pub fn module_summary(&self, gate: &Design) -> CompareSummary {
        summarize(gate, gate.module(self.gate_module).instances.iter())
    }
}

/// The id named `name`, or the nearest bus above it: each numeric bit dropped
/// from the end (`mem[3][0]`, then `mem[3]`, then `mem`).
fn by_bus<T: Copy>(ids: &HashMap<Cow<'_, str>, T>, name: &str) -> Option<T> {
    let name = plain(name);
    let mut cur: &str = &name;
    loop {
        if let Some(&id) = ids.get(cur) {
            return Some(id);
        }
        cur = strip_bus_bit(cur, BUS)?;
    }
}

fn summarize<'d>(gate: &'d Design, insts: impl Iterator<Item = &'d Instance>) -> CompareSummary {
    let mut s = CompareSummary::default();
    let mut area = 0.0;
    // The Liberty cell and primitive kind of each module, looked up once.
    let mut kinds: Vec<Option<(Option<&CellMeta>, Option<GateKind>)>> =
        vec![None; gate.modules.len()];
    for inst in insts {
        let (cell, prim) = *kinds[inst.module_id.index()].get_or_insert_with(|| {
            let prim = match gate.module(inst.module_id).kind {
                ModuleKind::PrimitiveGate(k) => Some(k),
                _ => None,
            };
            (gate.cell_meta(inst.module_id), prim)
        });
        if cell.is_some_and(|c| c.seq.is_some()) || prim == Some(GateKind::Dff) {
            s.seq_count += 1;
        } else {
            s.comb_count += 1;
        }
        if let Some(a) = cell.and_then(|c| c.area) {
            area += a;
            s.area_cells += 1;
        }
        let kind = cell
            .map(|c| c.gate_kind)
            .or(prim)
            .unwrap_or(GateKind::Other);
        match s.by_kind.iter_mut().find(|(k, _)| *k == kind) {
            Some((_, n)) => *n += 1,
            None => s.by_kind.push((kind, 1)),
        }
        s.gate_count += 1;
    }
    s.total_area = (s.area_cells > 0).then_some(area);
    s.by_kind.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| gate_kind_label(a.0).cmp(gate_kind_label(b.0)))
    });
    s
}

/// Appends gold frames around the visible `BLOCKS`/`PORTS` shapes and gold
/// bus lines over the visible `WIRES`/`BUSES` lines of `targets`, on
/// `LayerId::LOGIC_CONE` beside any cone items already there. The frames are
/// not selectable and leave `scene.bounds` as it is.
pub fn append_compare_highlights(scene: &mut Scene, targets: &[DesignRef]) {
    if targets.is_empty() {
        return;
    }
    let set: foldhash::HashSet<DesignRef> = if targets.len() > 16 {
        targets.iter().copied().collect()
    } else {
        foldhash::HashSet::default()
    };
    let is_target = |r: &DesignRef| {
        if set.is_empty() {
            targets.contains(r)
        } else {
            set.contains(r)
        }
    };
    let layers = scene.layer_lookup();
    let frames: Vec<SceneItem> = (scene.items.iter())
        .filter(|it| layers.visible(it.layer) && it.design_ref.as_ref().is_some_and(is_target))
        .filter_map(|it| {
            let primitive = match (it.layer, &it.primitive) {
                (LayerId::BLOCKS | LayerId::PORTS, _) => {
                    let b = it.bounds();
                    Primitive::Rect {
                        min: Point::new(b.min_x, b.min_y),
                        max: Point::new(b.max_x, b.max_y),
                        fill: None,
                        stroke: COMPARE_HIGHLIGHT,
                        double_border: true,
                    }
                }
                (LayerId::WIRES | LayerId::BUSES, Primitive::Polyline { points, .. }) => {
                    Primitive::Polyline {
                        points: points.clone(),
                        is_bus: true,
                        stroke: COMPARE_HIGHLIGHT,
                    }
                }
                _ => return None,
            };
            Some(SceneItem {
                layer: LayerId::LOGIC_CONE,
                design_ref: None,
                primitive,
            })
        })
        .collect();
    if frames.is_empty() {
        return;
    }
    if scene.layer(LayerId::LOGIC_CONE).is_none() {
        scene.layers.push(Layer {
            id: LayerId::LOGIC_CONE,
            name: "LogicCone".into(),
            z_order: 910i32.max(scene.max_base_z().saturating_add(15)),
            visible: true,
            color: COMPARE_HIGHLIGHT,
            opacity: 255,
        });
    }
    scene.items.extend(frames);
}
