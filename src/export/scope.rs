//! `export --scope`: the part of a schematic an export keeps, the timing
//! path drawn on what is left, and the strict `--select` lookup.

use std::collections::HashSet;
use std::iter::once;

use anyhow::{Result, bail};

use crate::ir::{Design, DesignRef, ModuleId};
use crate::scene::{Aabb, LayerId, Scene};
use crate::schematic::cone::{
    ConeDir, ConeOptions, ConeResult, apply_cone_overlay_clean, compute_cone_with_options,
};
use crate::sta::overlay::{
    OverlaySummary, ResolveDetail, RowRef, Sch, apply_timing_to_filtered_schematic,
};
use crate::sta::{SdfData, TimingPath, TimingReport};

/// What a scoped export keeps of the top module's schematic.
#[derive(Debug, Clone, Copy)]
pub enum Scope<'a> {
    /// The objects the data stages of one timing path name.
    Path(&'a TimingPath),
    /// An object and its logic cone, drawn over them.
    Cone(DesignRef, ConeDir, ConeOptions),
    /// One object.
    Selection(DesignRef),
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

/// The instance, port or net `name` names exactly in `top`, for
/// `--select`; a pin (`u1/D[0]`) selects its instance once the cell is
/// known to have it.
pub fn select(design: &Design, top: ModuleId, name: &str) -> Result<DesignRef> {
    use ResolveDetail::*;
    let found = Sch::new(design, top, &[]).resolve(RowRef::pin(name));
    let module = &design.module(top).name;
    match (found.obj, found.detail, found.pin) {
        (Some(r), ExactPin | MissingPin, Some(pin)) => {
            if !has_pin(design, r, pin) {
                let cell = &name[..name.len() - pin.len() - 1];
                bail!("--select {name}: {cell} has no pin {pin}");
            }
            Ok(r)
        }
        (Some(r), ExactPin | ExactNet | ExactPort, None) => Ok(r),
        (_, Ambiguous, _) => bail!("--select {name}: several objects in {module} share that name"),
        _ => bail!("--select {name}: no instance, port, net or pin of that name in {module}"),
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
