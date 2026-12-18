//! `export --scope`: the part of a schematic an export keeps, laid out on
//! its own or cut from the whole module, the timing path drawn on what is
//! left, and the strict `--select` lookup.

use std::collections::HashSet;
use std::iter::once;

use anyhow::{Result, anyhow, bail};
use sililand_core::bit::{BitKey, expand_bit_keys, resolve_net_bit};

use crate::ir::{Design, DesignRef, HierarchyPath, InstanceId, Module, ModuleId, PortDir, PortId};
use crate::scene::{Aabb, LayerId, Scene};
use crate::schematic::compact::{self, CompactError, CompactPathOptions};
use crate::schematic::cone::{
    ConeDir, ConeOptions, ConeResult, apply_cone_overlay_clean, compute_cone_with_options,
    compute_cone_with_options_bit,
};
use crate::spice::SpiceCutReport;
use crate::sta::overlay::{
    OverlaySummary, ResolveDetail, RowRef, Sch, apply_timing_to_filtered_schematic,
};
use crate::sta::{SdfData, TimingPath, TimingReport};

/// Cells a compact path draws beside each path bit, and a selected net
/// beside its drivers.
const SIDE_LOADS: usize = 3;

/// What a scoped export keeps of the top module's schematic.
#[derive(Debug, Clone, Copy)]
pub enum Scope<'a> {
    /// The objects the data stages of one timing path name.
    Path(&'a TimingPath),
    /// An object and its logic cone, drawn over them.
    Cone(DesignRef, ConeDir, ConeOptions),
    /// One object.
    Selection(DesignRef),
    /// The instances and nets of a SPICE deck; with `show_context`, the
    /// cells and ports its cut nets leave out too.
    Spice {
        report: &'a SpiceCutReport,
        show_context: bool,
    },
}

/// The objects a scoped export keeps, and the cone it draws.
#[derive(Debug, Clone)]
pub struct Subset {
    keep: HashSet<DesignRef>,
    cone: Option<ConeResult>,
}

impl Subset {
    pub fn new(design: &Design, top: ModuleId, scope: Scope<'_>) -> Self {
        let (keep, cone) = match scope {
            Scope::Path(path) => {
                let sch = Sch::new(design, top, &[]);
                let stages = path.data_points.iter();
                let keep = stages.filter_map(|p| sch.resolve(RowRef::of(p)).obj);
                (keep.collect(), None)
            }
            Scope::Cone(seed, dir, options) => {
                let cone = compute_cone_with_options(design, top, seed, dir, false, options);
                let m = cone.module_id;
                let insts = cone.fanin_instances.iter().chain(&cone.fanout_instances);
                let ports = cone.fanin_ports.iter().chain(&cone.fanout_ports);
                let nets = cone.fanin_nets.iter().chain(&cone.fanout_nets);
                let keep = once(seed)
                    .chain(insts.map(|&i| DesignRef::Instance(m, i)))
                    .chain(ports.map(|&p| DesignRef::Port(m, p)))
                    .chain(nets.map(|&n| DesignRef::Net(m, n)))
                    .collect();
                (keep, Some(cone))
            }
            Scope::Selection(r) => (HashSet::from([r]), None),
            Scope::Spice {
                report,
                show_context,
            } => {
                let (insts, ports, bits) = spice_members(report, show_context);
                let keep = (insts.into_iter().map(|i| DesignRef::Instance(top, i)))
                    .chain(ports.into_iter().map(|p| DesignRef::Port(top, p)))
                    .chain(bits.iter().map(|k| DesignRef::Net(top, k.net())))
                    .collect();
                (keep, None)
            }
        };
        Self { keep, cone }
    }

    /// Keeps the items of the kept objects, each with the unowned markers
    /// and labels after it, and bounds `scene` to them; fails when none is
    /// drawn, before anything is written.
    pub fn filter(&self, scene: &mut Scene) -> Result<()> {
        let mut kept = false;
        scene.items.retain(|it| {
            match it.design_ref {
                Some(r) => kept = self.keep.contains(&r),
                // An `assign` box driving no net: its labels go with it.
                None if it.layer == LayerId::BLOCKS => kept = false,
                None => {}
            }
            kept
        });
        match bounds(scene) {
            Some(b) => scene.bounds = b,
            None => bail!("--scope keeps nothing drawn in {}", scene.title),
        }
        Ok(())
    }

    /// [`crate::sta::apply_timing_to_schematic`] on the filtered scene: a
    /// flightline breaks at a stage the filter took out.
    pub fn apply_timing(
        &self,
        scene: &mut Scene,
        design: &Design,
        top: ModuleId,
        report: Option<&TimingReport>,
        active_path: usize,
        sdf: Option<&SdfData>,
    ) -> OverlaySummary {
        apply_timing_to_filtered_schematic(scene, design, top, report, active_path, sdf)
    }

    /// Draws the cone, then grows the bounds over every overlay item, so the
    /// timing banner above the drawing stays on the page.
    pub fn finish(&self, scene: &mut Scene) {
        if let Some(cone) = &self.cone {
            apply_cone_overlay_clean(scene, cone);
        }
        if let Some(b) = bounds(scene) {
            scene.bounds = scene.bounds.union(b);
        }
    }
}

/// The union of every item's bounds, a flat axis widened by a cell each way.
fn bounds(scene: &Scene) -> Option<Aabb> {
    let items = scene.items.iter().filter_map(|it| it.try_bounds());
    let mut b = items.reduce(Aabb::union)?;
    if b.width() <= 0.0 {
        (b.min_x, b.max_x) = (b.min_x - 1.0, b.max_x + 1.0);
    }
    if b.height() <= 0.0 {
        (b.min_y, b.max_y) = (b.min_y - 1.0, b.max_y + 1.0);
    }
    Some(b)
}

/// The instances, ports and bits a SPICE scope keeps: the deck's instances
/// and nets, and with `show_context` the cells and ports its cut nets leave
/// out, one hop and no further.
fn spice_members(
    report: &SpiceCutReport,
    show_context: bool,
) -> (Vec<InstanceId>, Vec<PortId>, Vec<BitKey>) {
    let mut insts: Vec<InstanceId> = report.instances.iter().map(|m| m.inst).collect();
    let mut ports = Vec::new();
    for n in report.nets.iter().filter(|n| show_context && n.cut) {
        insts.extend((n.excluded_drivers.iter().chain(&n.excluded_loads)).map(|p| p.inst));
        ports.extend_from_slice(&n.excluded_ports);
    }
    (insts, ports, report.nets.iter().map(|n| n.key).collect())
}

/// `scope` of module `top` laid out on its own, never the whole module, so
/// a module too large to draw whole exports too; `select_expr` (the
/// `--select` text) narrows a bus port or net to the bits it names, and
/// `side_loads` draws the cells beside a path. The subset finishes the
/// scene: it draws a cone over it. Fails before anything is written when
/// nothing is drawn or the scope is too large to draw.
pub fn layout_compact(
    design: &Design,
    top: ModuleId,
    scope: Scope<'_>,
    select_expr: Option<&str>,
    show_pg: bool,
    side_loads: bool,
) -> Result<(Scene, Subset)> {
    let module = design.module(top);
    let port_net = |p: PortId| {
        let port = module.port(p);
        port.net_id.or_else(|| module.find_net(&port.name))
    };
    // The bits `--select` names of a bus, kept in place of its whole net.
    let bit = select_expr
        .and_then(|e| resolve_net_bit(module, e))
        .filter(|k| matches!(k, BitKey::Bits(..)));
    let narrow = |n| bit.filter(|k| k.net() == n).unwrap_or(BitKey::Whole(n));
    let name = select_expr.unwrap_or(&module.name);
    let subset = |insts: &[InstanceId], ports: &[PortId], bits: &[BitKey], title: String| {
        compact::layout_subset(design, top, insts, ports, bits, show_pg, &title)
    };
    let (layout, cone) = match scope {
        Scope::Path(path) => {
            let opts = CompactPathOptions {
                show_side_loads: side_loads,
                max_side_loads_per_net: SIDE_LOADS,
            };
            let root = HierarchyPath::default();
            let layout = compact::layout_timing_path(design, top, &root, path, show_pg, opts);
            (layout, None)
        }
        Scope::Cone(seed, dir, options) => {
            let seed_net = match seed {
                DesignRef::Port(_, p) => port_net(p),
                DesignRef::Net(_, n) => Some(n),
                _ => None,
            };
            let bit = bit.filter(|k| Some(k.net()) == seed_net);
            let cone = compute_cone_with_options_bit(design, top, seed, bit, dir, options);
            let mut insts: Vec<InstanceId> =
                (cone.fanin_instances.iter().chain(&cone.fanout_instances))
                    .copied()
                    .collect();
            let mut ports: Vec<PortId> = (cone.fanin_ports.iter().chain(&cone.fanout_ports))
                .copied()
                .collect();
            let nets = (cone.fanin_nets.iter().chain(&cone.fanout_nets)).chain(&seed_net);
            let bits: Vec<BitKey> = nets.map(|&n| narrow(n)).collect();
            match seed {
                DesignRef::Instance(_, i) => insts.push(i),
                DesignRef::Port(_, p) => ports.push(p),
                _ => {}
            }
            let title = format!("{}: cone of {name}", module.name);
            (subset(&insts, &ports, &bits, title), Some(cone))
        }
        Scope::Selection(r) => {
            let title = format!("{}: {name}", module.name);
            let layout = match r {
                DesignRef::Instance(_, i) => subset(&[i], &[], &[], title),
                DesignRef::Port(_, p) => {
                    let bits: Vec<BitKey> = port_net(p).map(narrow).into_iter().collect();
                    subset(&[], &[p], &bits, title)
                }
                DesignRef::Net(_, n) => {
                    let key = narrow(n);
                    let (insts, more) = net_cells(design, module, key);
                    let ports: Vec<PortId> = (module.ports.iter())
                        .filter(|p| port_net(p.id) == Some(n))
                        .map(|p| p.id)
                        .collect();
                    let title = match more {
                        0 => title,
                        more => format!("{title} (+{more} more loads)"),
                    };
                    subset(&insts, &ports, &[key], title)
                }
                _ => Err(CompactError::Empty),
            };
            (layout, None)
        }
        Scope::Spice {
            report,
            show_context,
        } => {
            let (insts, ports, bits) = spice_members(report, show_context);
            let title = format!("{}: SPICE deck", module.name);
            (subset(&insts, &ports, &bits, title), None)
        }
    };
    let layout = layout.map_err(|e| match e {
        CompactError::Empty => anyhow!("--scope keeps nothing drawn in {}", module.name),
        CompactError::TooLarge { nodes, limit } => anyhow!(
            "--scope keeps {nodes} objects of {}, more than the {limit} a schematic draws: narrow it",
            module.name
        ),
    })?;
    let keep = HashSet::new();
    Ok((layout.scene, Subset { keep, cone }))
}

/// The cells on `key` of `module`: each driving it, then the first
/// [`SIDE_LOADS`] reading it in design order; and how many more read it.
fn net_cells(design: &Design, module: &Module, key: BitKey) -> (Vec<InstanceId>, usize) {
    let (mut cells, mut loads, mut more) = (Vec::new(), 0, 0);
    for inst in &module.instances {
        let child = design.module(inst.module_id);
        let mut drives = None;
        for c in inst
            .connections
            .iter()
            .filter(|c| c.net_ids.contains(&key.net()))
        {
            if !(expand_bit_keys(module, &c.net_ids, &c.expr).iter()).any(|k| k.overlaps(key)) {
                continue;
            }
            let port = match &c.port_name {
                Some(name) => child.find_port(name).map(|p| child.port(p)),
                None => child.ports.get(c.port_index),
            };
            let pin = c.port_name.as_ref().or(port.map(|p| &p.name));
            let declared = port.map_or(PortDir::InOut, |p| p.dir);
            let pin = pin.map_or("", |p| p.as_str());
            let dir = design.effective_pin_dir(child.id, pin, declared).0;
            drives = Some(drives.unwrap_or(false) || dir != PortDir::Input);
        }
        match drives {
            Some(true) => cells.push(inst.id),
            Some(false) if loads < SIDE_LOADS => {
                loads += 1;
                cells.push(inst.id);
            }
            Some(false) => more += 1,
            None => {}
        }
    }
    (cells, more)
}

/// The instance, port or net `name` names exactly in `top`, for
/// `--select`; a pin (`u1/D[0]`) selects its instance once the cell is
/// known to have it.
pub fn select(design: &Design, top: ModuleId, name: &str) -> Result<DesignRef> {
    resolve_exact(design, top, name).map_err(|why| anyhow!("--select {name}: {why}"))
}

/// [`select`]'s lookup, failing with the reason alone, so `query` can say
/// it of its own option.
pub(crate) fn resolve_exact(
    design: &Design,
    top: ModuleId,
    name: &str,
) -> Result<DesignRef, String> {
    use ResolveDetail::*;
    let found = Sch::new(design, top, &[]).resolve(RowRef::pin(name));
    let module = &design.module(top).name;
    match (found.obj, found.detail, found.pin) {
        (Some(r), ExactPin | MissingPin, Some(pin)) if !has_pin(design, r, pin) => {
            let cell = &name[..name.len() - pin.len() - 1];
            Err(format!("{cell} has no pin {pin}"))
        }
        (Some(r), ExactPin | MissingPin, Some(_))
        | (Some(r), ExactPin | ExactNet | ExactPort, None) => Ok(r),
        (_, Ambiguous, _) => Err(format!("several objects in {module} share that name")),
        _ => Err(format!(
            "no instance, port, net or pin of that name in {module}"
        )),
    }
}

/// Whether instance `r` has `pin` by exactly that name (`D[0]`), else
/// as a bit its bus pin holds.
fn has_pin(design: &Design, r: DesignRef, pin: &str) -> bool {
    let DesignRef::Instance(m, i) = r else {
        return false;
    };
    let inst = design.module(m).instance(i);
    let child = design.module(inst.module_id);
    let lib = design.cell_meta(inst.module_id);
    let conn =
        |name: &str| (inst.connections.iter()).find(|c| c.port_name.as_deref() == Some(name));
    let port = |name: &str| child.ports.iter().find(|p| p.name == name);
    if lib.is_some_and(|c| c.find_pin(pin).is_some()) || port(pin).is_some() || conn(pin).is_some()
    {
        return true;
    }
    let Some((base, bit)) = pin.strip_suffix(']').and_then(|p| p.split_once('[')) else {
        return false;
    };
    let Ok(bit) = bit.parse::<i32>() else {
        return false;
    };
    let range = port(base).and_then(|p| p.range.as_ref());
    match range.and_then(|r| r.msb.zip(r.lsb)) {
        Some((a, b)) => (a.min(b)..=a.max(b)).contains(&bit),
        None => conn(base).is_some_and(|c| usize::try_from(bit).is_ok_and(|b| b < c.net_ids.len())),
    }
}
