//! Bidirectional name/hierarchy matching and summary statistics between an RTL
//! module and a synthesized gate-level netlist (`--compare`).

use std::borrow::Cow;
use std::fmt::Write;

use foldhash::HashMap;

use crate::ir::{
    CellMeta, Design, DesignRef, GateKind, Instance, InstanceId, ModuleId, ModuleKind, NetId,
    PortId,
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

/// A gate id no RTL id owns.
const UNMATCHED: u32 = u32::MAX;

/// The links of one kind of item (instances, ports or nets) by id; all
/// three tables are empty when the kind has no link.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct KindMap {
    /// RTL id `r` stands for the gates `items[start[r]..start[r + 1]]`.
    start: Vec<usize>,
    items: Vec<DesignRef>,
    /// The RTL id owning each gate id, or [`UNMATCHED`].
    gate_to_rtl: Vec<u32>,
}

impl KindMap {
    /// The links of `gate_to_rtl`, each RTL id's gates in gate id order.
    fn new(rtl_len: usize, gate_to_rtl: Vec<u32>, gate: impl Fn(u32) -> DesignRef) -> Self {
        let mut start = vec![0; rtl_len + 1];
        for &r in gate_to_rtl.iter().filter(|&&r| r != UNMATCHED) {
            start[r as usize + 1] += 1;
        }
        let mut total = 0;
        for s in &mut start {
            total += *s;
            *s = total;
        }
        if total == 0 {
            return Self::default();
        }
        let mut items = vec![gate(0); total];
        for (g, &r) in gate_to_rtl.iter().enumerate() {
            if r != UNMATCHED {
                items[start[r as usize]] = gate(g as u32);
                start[r as usize] += 1;
            }
        }
        // Each RTL id's offset is now where the next one's gates start.
        start.copy_within(..rtl_len, 1);
        start[0] = 0;
        Self {
            start,
            items,
            gate_to_rtl,
        }
    }

    fn gates(&self, r: usize) -> &[DesignRef] {
        match (self.start.get(r), self.start.get(r + 1)) {
            (Some(&a), Some(&b)) => &self.items[a..b],
            _ => &[],
        }
    }

    fn owner(&self, g: usize) -> Option<u32> {
        self.gate_to_rtl.get(g).copied().filter(|&r| r != UNMATCHED)
    }

    /// RTL ids with a gate, and gate ids with an owner.
    fn linked(&self) -> (usize, usize) {
        let rtl = self.start.windows(2).filter(|w| w[0] < w[1]).count();
        let gates = self.gate_to_rtl.iter().filter(|&&r| r != UNMATCHED);
        (rtl, gates.count())
    }
}

/// The [`CompareMap`] table of an instance, port or net, with its module and id.
fn kind(r: DesignRef) -> Option<(usize, ModuleId, usize)> {
    match r {
        DesignRef::Instance(m, id) => Some((0, m, id.index())),
        DesignRef::Port(m, id) => Some((1, m, id.index())),
        DesignRef::Net(m, id) => Some((2, m, id.index())),
        _ => None,
    }
}

/// Bidirectional correspondence between one RTL module and one synthesized gate module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompareMap {
    pub rtl_module: ModuleId,
    pub gate_module: ModuleId,
    /// Instance, port and net links, as [`kind`] numbers them.
    links: [KindMap; 3],
    pub unmatched_rtl: usize,
    pub unmatched_gate: usize,
}

impl CompareMap {
    pub fn empty(rtl_module: ModuleId, gate_module: ModuleId) -> Self {
        Self {
            rtl_module,
            gate_module,
            links: Default::default(),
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
        let mut by_suffix: HashMap<InstanceId, Slot> = HashMap::default();
        // The RTL owner of each gate instance, and the RTL instances owning one.
        let mut owner = vec![UNMATCHED; gm.instances.len()];
        let mut claimed = vec![false; rm.instances.len()];
        for g in &gm.instances {
            let name = g.name.as_str();
            let first = cuts(name, '/')
                .next()
                .into_iter()
                .chain(cuts(name, '.').next())
                .min();
            let owner_of = rtl_insts.get(plain(name).as_ref()).copied().or_else(|| {
                let seg = plain(&name[..first?]);
                (rtl_insts.get(seg.as_ref()))
                    .or_else(|| rtl_insts.get(strip_bus_bit(&seg, BUS)?))
                    .copied()
            });
            if let Some(r) = owner_of {
                owner[g.id.index()] = r.0;
                claimed[r.index()] = true;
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
                && !claimed[r.index()]
            {
                owner[g.index()] = r.0;
                claimed[r.index()] = true;
            }
        }
        let unmatched_rtl = claimed.iter().filter(|&&c| !c).count();
        let unmatched_gate = owner.iter().filter(|&&r| r == UNMATCHED).count();

        let rtl_ports: HashMap<Cow<str>, _> =
            rm.ports.iter().map(|p| (plain(&p.name), p.id)).collect();
        let ports = (gm.ports.iter())
            .map(|p| by_bus(&rtl_ports, &p.name).map_or(UNMATCHED, |r| r.0))
            .collect();
        let rtl_nets: HashMap<Cow<str>, _> =
            rm.nets.iter().map(|n| (plain(&n.name), n.id)).collect();
        let nets = (gm.nets.iter())
            .map(|n| by_bus(&rtl_nets, &n.name).map_or(UNMATCHED, |r| r.0))
            .collect();
        let m = gate_module;
        Self {
            rtl_module,
            gate_module,
            links: [
                KindMap::new(rm.instances.len(), owner, |g| {
                    DesignRef::Instance(m, InstanceId(g))
                }),
                KindMap::new(rm.ports.len(), ports, |g| DesignRef::Port(m, PortId(g))),
                KindMap::new(rm.nets.len(), nets, |g| DesignRef::Net(m, NetId(g))),
            ],
            unmatched_rtl,
            unmatched_gate,
        }
    }

    pub fn gate_matches(&self, rtl_ref: DesignRef) -> &[DesignRef] {
        match kind(rtl_ref) {
            Some((k, m, r)) if m == self.rtl_module => self.links[k].gates(r),
            _ => &[],
        }
    }

    pub fn rtl_owner(&self, gate_ref: DesignRef) -> Option<DesignRef> {
        let (k, _, g) = kind(gate_ref).filter(|&(_, m, _)| m == self.gate_module)?;
        let r = self.links[k].owner(g)?;
        let rm = self.rtl_module;
        Some(match k {
            0 => DesignRef::Instance(rm, InstanceId(r)),
            1 => DesignRef::Port(rm, PortId(r)),
            _ => DesignRef::Net(rm, NetId(r)),
        })
    }

    /// Makes `gates`, in this order, all that `rtl` stands for: the gates it
    /// had and each new gate's old owner let go of them, and on a map from
    /// [`Self::build`] the unmatched instance counts follow. `rtl` is an
    /// instance, port or net of `rtl_module`, `gates` of its kind in `gate_module`.
    #[doc(hidden)]
    pub fn set_matches(&mut self, rtl: DesignRef, gates: &[DesignRef]) {
        let (k, m, r) = kind(rtl).expect("an instance, port or net");
        assert_eq!(m, self.rtl_module, "{rtl:?} is not of the RTL module");
        let table = &mut self.links[k];
        let before = table.linked();
        let mut owner = std::mem::take(&mut table.gate_to_rtl);
        for &g in table.gates(r) {
            if let Some((_, _, g)) = kind(g) {
                owner[g] = UNMATCHED;
            }
        }
        for &g in gates {
            let (gk, gm, g) = kind(g).expect("an instance, port or net");
            assert!(
                gk == k && gm == self.gate_module,
                "{g:?} is no gate like {rtl:?}"
            );
            if g >= owner.len() {
                owner.resize(g + 1, UNMATCHED);
            }
            owner[g] = r as u32;
        }
        let rtl_len = table.start.len().saturating_sub(1).max(r + 1);
        let (mut start, mut items) = (Vec::with_capacity(rtl_len + 1), Vec::new());
        start.push(0);
        for i in 0..rtl_len {
            if i == r {
                items.extend_from_slice(gates);
            } else {
                items.extend(table.gates(i).iter().filter(|g| !gates.contains(g)));
            }
            start.push(items.len());
        }
        *table = if items.is_empty() {
            KindMap::default()
        } else {
            KindMap {
                start,
                items,
                gate_to_rtl: owner,
            }
        };
        let after = table.linked();
        if k == 0 {
            self.unmatched_rtl = self.unmatched_rtl + before.0 - after.0;
            self.unmatched_gate = self.unmatched_gate + before.1 - after.1;
        }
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
