//! Projections of an [`ActivityMap`] onto schematic and layout scenes as
//! `LayerId::ACTIVITY_POWER` outlines and badges: power on cells, toggles on
//! nets and ports. Overlay items select nothing and `scene.bounds` stays.

use std::cell::OnceCell;
use std::collections::HashMap;

use foldhash::fast::RandomState;
use smol_str::{SmolStr, format_smolstr};

use crate::ir::{BitRange, Design, DesignRef, ModuleId};
use crate::name::{hier_name, hier_name_into, strip_bus_bit};
use crate::phys::{CrossProbeMap, PhysRef, PhysicalLayout};
use crate::scene::{
    Anchor, Layer, LayerId, Point, Primitive, Rgba, Scene, SceneItem, rc_heat_color,
};
use crate::vcd::VcdDesignLink;

use super::{ActivityMap, ActivitySource};

/// Schematic overlay z-order (`Layer::activity_power`).
const SCHEMATIC_Z: i32 = 860;
/// Badged hottest targets.
const BADGES: usize = 5;
/// Colour when nothing toggled.
const NEUTRAL: Rgba = Rgba::rgb(148, 163, 184);

pub fn strip_activity_overlay(scene: &mut Scene) {
    scene.items.retain(|i| i.layer != LayerId::ACTIVITY_POWER);
    scene.layers.retain(|l| l.id != LayerId::ACTIVITY_POWER);
}

/// Replaces the activity overlay of a schematic of `module`, shown at
/// hierarchical `scope` (`""` for the top, else `u_alu` or `u_cpu/u_alu`).
/// VCD toggles come only through `link`; SAIF and `report_power` names
/// are matched below their testbench wrapper. Returns the painted targets.
pub fn apply_schematic_activity_overlay(
    scene: &mut Scene,
    map: Option<&ActivityMap>,
    design: &Design,
    module: ModuleId,
    scope: &str,
    link: Option<&VcdDesignLink>,
) -> usize {
    strip_activity_overlay(scene);
    apply_schematic_activity_overlay_clean(scene, map, design, module, scope, link)
}

/// [`apply_schematic_activity_overlay`] on a `scene` already without an activity layer.
pub(crate) fn apply_schematic_activity_overlay_clean(
    scene: &mut Scene,
    map: Option<&ActivityMap>,
    design: &Design,
    module: ModuleId,
    scope: &str,
    link: Option<&VcdDesignLink>,
) -> usize {
    let Some(map) = map else {
        return 0;
    };
    let mut values = vcd_values(map, link);
    let cells = Power::new(&map.cell_power_w);
    let m = design.module(module);
    let scope = scope.trim_matches('/');
    let rel = |n: &str| {
        let n = n.trim_start_matches('\\').trim();
        if scope.is_empty() {
            n.to_owned()
        } else {
            format!("{scope}/{n}")
        }
    };
    if !map.net_toggles.is_empty() {
        let nets: Vec<String> = m.nets.iter().map(|n| rel(&n.name)).collect();
        let wrap = wrapper(map.net_toggles.keys(), &nets);
        for (n, key) in m.nets.iter().zip(&nets) {
            let wrapped;
            let key = if wrap.is_empty() {
                key
            } else {
                wrapped = format!("{wrap}{key}");
                &wrapped
            };
            if let Some(tc) = toggles(map, key, n.range.as_ref()) {
                values.insert(DesignRef::Net(module, n.id), tc as f64);
            }
        }
    }
    for p in &m.ports {
        if let Some(&v) = p
            .net_id
            .and_then(|n| values.get(&DesignRef::Net(module, n)))
        {
            values.entry(DesignRef::Port(module, p.id)).or_insert(v);
        }
    }
    for inst in &m.instances {
        if let Some(w) = cells.get(&rel(&inst.name)) {
            values.insert(DesignRef::Instance(module, inst.id), w);
        }
    }
    paint(scene, |r| values.get(&r).copied(), SCHEMATIC_Z, map)
}

/// Replaces the activity overlay of a `layout` scene: power on DEF
/// components by instance name, SAIF toggles on DEF nets by name, VCD toggles
/// through `link` and `xprobe`. Items keep their `PhysicalCell` /
/// `PhysicalNet` or resolved RTL references either way.
pub fn apply_layout_activity_overlay(
    scene: &mut Scene,
    map: Option<&ActivityMap>,
    layout: &PhysicalLayout,
    xprobe: Option<&CrossProbeMap>,
    link: Option<&VcdDesignLink>,
) -> usize {
    strip_activity_overlay(scene);
    apply_layout_activity_overlay_clean(scene, map, layout, xprobe, link)
}

/// [`apply_layout_activity_overlay`] on a `scene` already without an activity layer.
pub fn apply_layout_activity_overlay_clean(
    scene: &mut Scene,
    map: Option<&ActivityMap>,
    layout: &PhysicalLayout,
    xprobe: Option<&CrossProbeMap>,
    link: Option<&VcdDesignLink>,
) -> usize {
    let Some(map) = map else {
        return 0;
    };
    let rtl = vcd_values(map, link);
    let div = layout.divider_char;
    let cells = Power::new(&map.cell_power_w);
    let wrap = if map.net_toggles.is_empty() {
        String::new()
    } else {
        let nets: Vec<String> = (layout.nets.iter())
            .map(|n| hier_name(&n.net_name, div))
            .collect();
        wrapper(map.net_toggles.keys(), &nets)
    };
    // Only what the scene shows is looked up, once per reference (`paint`).
    let phys = |p: PhysRef| {
        let mut buf = String::new();
        match p {
            PhysRef::Component(id) => cells.get(hier_name_into(
                &layout.component(id)?.inst_name,
                div,
                &mut buf,
            )),
            PhysRef::Net(id) => {
                let name = hier_name_into(&layout.net(id)?.net_name, div, &mut buf);
                let tc = if wrap.is_empty() {
                    map.net_toggles.get(name)
                } else {
                    map.net_toggles.get(format!("{wrap}{name}").as_str())
                };
                tc.map(|&tc| tc as f64)
            }
        }
    };
    let of = |p: PhysRef| phys(p).or_else(|| rtl.get(&xprobe?.resolve(p)).copied());
    let z_order = scene.max_base_z().saturating_add(12);
    paint(
        scene,
        |r| match r {
            DesignRef::PhysicalCell(id) => of(PhysRef::Component(id)),
            DesignRef::PhysicalNet(id) => of(PhysRef::Net(id)),
            r => rtl.get(&r).copied().or_else(|| {
                let refs = xprobe?.phys_matches(r);
                refs.iter().filter_map(|&p| phys(p)).reduce(f64::max)
            }),
        },
        z_order,
        map,
    )
}

/// VCD toggles of every linked design reference, a port and its net alike.
fn vcd_values(map: &ActivityMap, link: Option<&VcdDesignLink>) -> HashMap<DesignRef, f64> {
    let mut out = HashMap::new();
    if map.source != Some(ActivitySource::Vcd) {
        return out;
    }
    for m in link.map_or(&[][..], |l| &l.matched) {
        if let Some(&t) = map.series_toggles.get(m.series.index()) {
            for r in std::iter::once(m.design_ref).chain(m.net_ref) {
                out.insert(r, t as f64);
            }
        }
    }
    out
}

/// The prefix (`tb/dut/`) under which most of `names` (bus bits included)
/// appear among `keys`; ties go to the deeper prefix.
fn wrapper<'a>(keys: impl Iterator<Item = &'a SmolStr>, names: &[String]) -> String {
    let names: std::collections::HashSet<&str, RandomState> =
        names.iter().map(String::as_str).collect();
    let mut count = HashMap::<&str, usize, RandomState>::default();
    for k in keys {
        let starts = std::iter::once(0).chain(k.match_indices('/').map(|(i, _)| i + 1));
        for at in starts {
            let tail = &k[at..];
            if names.contains(tail)
                || strip_bus_bit(tail, ('[', ']')).is_some_and(|b| names.contains(b))
            {
                *count.entry(&k[..at]).or_default() += 1;
            }
        }
    }
    (count.into_iter())
        .max_by(|a, b| (a.1, a.0.len(), b.0).cmp(&(b.1, b.0.len(), a.0)))
        .map_or_else(String::new, |w| w.0.to_owned())
}

/// SAIF `TC` of net `key`; for a bus without its own record, the sum of its
/// distinct recorded bits.
fn toggles(map: &ActivityMap, key: &str, range: Option<&BitRange>) -> Option<u64> {
    if let Some(&tc) = map.net_toggles.get(key) {
        return Some(tc);
    }
    let (m, l) = (range?.msb?, range?.lsb?);
    (m.min(l)..=m.max(l))
        .filter_map(|i| map.net_toggles.get(format!("{key}[{i}]").as_str()))
        .copied()
        .reduce(|a, b| a + b)
}

/// Reported power per instance name.
struct Power<'m> {
    cells: &'m HashMap<SmolStr, f64>,
    /// The names in hierarchy order (`a`, `a/b`, `a/b/c`, `a/b-c`): each
    /// subtree right after its root. Built by the first unreported lookup.
    tree: OnceCell<Vec<&'m str>>,
}

impl<'m> Power<'m> {
    fn new(cells: &'m HashMap<SmolStr, f64>) -> Self {
        Self {
            cells,
            tree: OnceCell::new(),
        }
    }

    /// The reported power of instance `key`; for an unreported hierarchy, the
    /// sum of its outermost reported descendants (never a parent and its child).
    fn get(&self, key: &str) -> Option<f64> {
        if let Some(&w) = self.cells.get(key) {
            return Some(w);
        }
        let tree = self.tree.get_or_init(|| {
            let mut tree: Vec<&str> = self.cells.keys().map(SmolStr::as_str).collect();
            tree.sort_unstable_by(|a, b| a.split('/').cmp(b.split('/')));
            tree
        });
        let below = |k: &str, root: &str| {
            k.len() > root.len() && k.starts_with(root) && k.as_bytes()[root.len()] == b'/'
        };
        let start = tree.partition_point(|k| k.split('/').le(key.split('/')));
        let (mut sum, mut outer) = (None, None);
        for &k in tree[start..].iter().take_while(|k| below(k, key)) {
            if outer.is_some_and(|o| below(k, o)) {
                continue;
            }
            outer = Some(k);
            let w = self.cells.get(k).copied().unwrap_or_default();
            sum = Some(sum.map_or(w, |s| s + w));
        }
        sum
    }
}

/// Outlines every item on a visible layer whose reference has a value,
/// coloured by its share of the largest, and badges the hottest few.
/// Pushes nothing when nothing matched. Returns the painted references.
fn paint(
    scene: &mut Scene,
    value: impl Fn(DesignRef) -> Option<f64>,
    z_order: i32,
    map: &ActivityMap,
) -> usize {
    let layers = scene.layer_lookup();
    let mut memo = HashMap::<DesignRef, Option<f64>, RandomState>::default();
    let hits: Vec<(&SceneItem, DesignRef, f64)> = (scene.items.iter())
        .filter(|it| layers.visible(it.layer))
        .filter_map(|it| {
            let r = it.design_ref?;
            Some((it, r, (*memo.entry(r).or_insert_with(|| value(r)))?))
        })
        .collect();
    let max = hits.iter().map(|h| h.2).fold(0.0, f64::max);
    let color = |v: f64| {
        if max > 0.0 {
            rc_heat_color((v / max * 100.0) as f32)
        } else {
            NEUTRAL
        }
    };
    let mut items = Vec::new();
    let mut targets = HashMap::<DesignRef, (f64, crate::scene::Aabb), RandomState>::default();
    for &(it, r, v) in &hits {
        let stroke = color(v);
        let b = it.bounds();
        let primitive = match &it.primitive {
            Primitive::Polygon { points, .. } => Primitive::Polygon {
                points: points.clone(),
                fill: None,
                stroke,
            },
            Primitive::Polyline { points, is_bus, .. } => Primitive::Polyline {
                points: points.clone(),
                is_bus: *is_bus,
                stroke,
            },
            _ => Primitive::Rect {
                min: Point::new(b.min_x, b.min_y),
                max: Point::new(b.max_x, b.max_y),
                fill: None,
                stroke,
                double_border: false,
            },
        };
        items.push(SceneItem {
            layer: LayerId::ACTIVITY_POWER,
            design_ref: None,
            primitive,
        });
        let t = targets.entry(r).or_insert((v, b));
        t.1 = t.1.union(b);
    }
    if items.is_empty() {
        return 0;
    }
    let mut top: Vec<_> = targets.values().copied().collect();
    let hottest = |a: &(f64, crate::scene::Aabb), b: &(f64, crate::scene::Aabb)| {
        (b.0.total_cmp(&a.0))
            .then(a.1.min_y.total_cmp(&b.1.min_y))
            .then(a.1.min_x.total_cmp(&b.1.min_x))
    };
    if top.len() > BADGES {
        top.select_nth_unstable_by(BADGES, hottest);
        top.truncate(BADGES);
    }
    top.sort_by(hottest);
    let watts = map.source == Some(ActivitySource::ReportPower);
    for &(v, b) in &top {
        items.push(SceneItem {
            layer: LayerId::ACTIVITY_POWER,
            design_ref: None,
            primitive: Primitive::Label {
                pos: Point::new(b.max_x, b.min_y),
                text: badge(v, watts),
                anchor: Anchor::Left,
                color: color(v),
            },
        });
    }
    scene.layers.push(Layer {
        z_order,
        ..Layer::activity_power(true)
    });
    scene.items.extend(items);
    targets.len()
}

/// `1.2 mW` for power, `16 tc` for toggles.
fn badge(v: f64, watts: bool) -> SmolStr {
    if !watts {
        return format_smolstr!("{v} tc");
    }
    let (k, u) = [(1.0, "W"), (1e-3, "mW"), (1e-6, "uW"), (1e-9, "nW")]
        .into_iter()
        .find(|&(k, _)| v.abs() >= k)
        .unwrap_or((1e-12, "pW"));
    format_smolstr!("{:.3} {u}", v / k)
}
