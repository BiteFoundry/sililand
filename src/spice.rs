//! SPICE decks against a design: [`analyze_cut`] with SPEF as the
//! reference, and the cut drawn on [`LayerId::SPICE_CUT`] of a schematic.

use foldhash::HashSet;
use smol_str::SmolStr;

use crate::ir::{Design, DesignRef, ModuleId};
use crate::phys::spef::SpefSummary;
use crate::scene::{Anchor, Layer, LayerId, Point, Primitive, Rgba, Scene, SceneItem};

pub use sililand_spice::*;

const INCLUDED: Rgba = Rgba::rgb(45, 212, 191);
const CUT: Rgba = Rgba::rgb(255, 82, 82);
const CONTEXT: Rgba = Rgba::rgb(255, 176, 32);
const DELTA_C: Rgba = Rgba::rgb(255, 214, 102);

/// [`analyze_cut`] with each net or bit looked up in `spef` by its own
/// name and bit: a bus's worst bit or a base name never stands in for it.
pub fn analyze_cut_with_spef(
    deck: &SpiceDeck,
    design: &Design,
    top: ModuleId,
    spef: Option<&SpefSummary>,
    cap_tol: f64,
) -> SpiceCutReport {
    let lookup = |net: &str, bit: Option<i32>| spef.and_then(|s| spef_net(s, net, bit));
    analyze_cut(deck, design, top, lookup, cap_tol)
}

/// The SPEF net named exactly `net` (bit `bit`), with the design's `/`
/// written as the SPEF divider and the bit in its bus delimiters; a `[`
/// within the name may be escaped.
fn spef_net(spef: &SpefSummary, net: &str, bit: Option<i32>) -> Option<RefNetCap> {
    let base = net.replace('/', spef.divider.encode_utf8(&mut [0; 4]));
    let (open, close) = spef.bus_delimiters;
    let bit = bit.map_or(String::new(), |b| format!("{open}{b}{close}"));
    let escaped = base.replace('[', r"\[").replace(']', r"\]");
    let i = [base, escaped].into_iter().find_map(|name| {
        let name = name + &bit;
        let i = spef.lookup_index(&name)?;
        (spef.nets[i].net_name == name).then_some(i)
    })?;
    let n = &spef.nets[i];
    let file_name = (spef.source_path())
        .and_then(|p| p.file_name())
        .map_or(SmolStr::default(), |f| SmolStr::new(f.to_string_lossy()));
    Some(RefNetCap {
        net_name: n.net_name.clone(),
        total_cap_ff: n.total_cap_ff,
        total_res_ohm: spef.net_has_res(i).then_some(n.total_res_ohm),
        line: n.line,
        file_name,
    })
}

/// Draws `report` over the base geometry of a schematic of its module, on
/// a [`LayerId::SPICE_CUT`] layer the scene does not have yet: an outline
/// on each instance the deck holds, cut nets in red marked `[CUT]`, nets
/// whose capacitance is off marked `ΔC`, and with `show_context` the
/// instances and ports the deck leaves on those nets. Nothing is added when
/// nothing applies.
pub fn apply_spice_cut_to_schematic_clean(
    scene: &mut Scene,
    report: &SpiceCutReport,
    show_context: bool,
    visible: bool,
) {
    if scene.module_id != report.module {
        return;
    }
    let included: HashSet<_> = report.instances.iter().map(|m| m.inst).collect();
    let cut: HashSet<_> = (report.nets.iter())
        .filter(|n| n.cut)
        .map(|n| n.key.net())
        .collect();
    let off = |s: Option<CapStatus>| {
        matches!(
            s,
            Some(CapStatus::UnderExtracted | CapStatus::OverExtracted)
        )
    };
    let delta: HashSet<_> = (report.caps.iter())
        .filter(|c| off(c.status))
        .map(|c| c.key.net())
        .collect();
    let (mut context, mut ports) = (HashSet::default(), HashSet::default());
    for n in report.nets.iter().filter(|_| show_context) {
        let pins = n.excluded_drivers.iter().chain(&n.excluded_loads);
        context.extend(pins.map(|p| p.inst).filter(|i| !included.contains(i)));
        ports.extend(n.excluded_ports.iter().copied());
    }

    let (mut prims, mut badged) = (Vec::new(), HashSet::default());
    let outline = |min: Point, max: Point, stroke| Primitive::Rect {
        min,
        max,
        fill: None,
        stroke,
        double_border: false,
    };
    let badge = |pos, text: &str, color| Primitive::Label {
        pos,
        text: text.into(),
        anchor: Anchor::Left,
        color,
    };
    for it in scene.items.iter().filter(|i| !i.layer.is_overlay()) {
        let b = it.bounds();
        let (min, max) = (Point::new(b.min_x, b.min_y), Point::new(b.max_x, b.max_y));
        match (it.layer, it.design_ref, &it.primitive) {
            (LayerId::BLOCKS, Some(DesignRef::Instance(_, id)), _) => {
                if included.contains(&id) {
                    prims.push(outline(min, max, INCLUDED));
                } else if context.contains(&id) {
                    prims.push(outline(min, max, CONTEXT));
                }
            }
            (LayerId::PORTS, Some(DesignRef::Port(_, id)), _) if ports.contains(&id) => {
                prims.push(outline(min, max, CONTEXT));
            }
            (
                LayerId::WIRES | LayerId::BUSES,
                Some(DesignRef::Net(_, n)),
                Primitive::Polyline { points, is_bus, .. },
            ) => {
                let (Some(&first), Some(&last)) = (points.first(), points.last()) else {
                    continue;
                };
                if cut.contains(&n) {
                    let (points, is_bus) = (points.clone(), *is_bus);
                    prims.push(Primitive::Polyline {
                        points,
                        is_bus,
                        stroke: CUT,
                    });
                }
                if !badged.insert(n) {
                    continue;
                }
                if cut.contains(&n) {
                    prims.push(badge(first, "[CUT]", CUT));
                }
                if delta.contains(&n) {
                    prims.push(badge(last, "ΔC", DELTA_C));
                }
            }
            _ => {}
        }
    }
    if prims.is_empty() {
        return;
    }
    scene.layers.push(Layer::spice_cut(visible));
    for primitive in prims {
        scene.push(SceneItem {
            layer: LayerId::SPICE_CUT,
            design_ref: None,
            primitive,
        });
    }
}
