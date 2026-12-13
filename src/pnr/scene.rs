//! Converts a P&R frame into a layered physical-layout `Scene`.

use smol_str::SmolStr;

use crate::ir::{DesignRef, PortDir};
use crate::pnr::{CellKind, Floorplan, PnrFrame, PnrNetlist, terminal_pos};
use crate::scene::{Anchor, Layer, LayerId, MarkerKind, Point, Primitive, Rgba, Scene, SceneItem};

const GUIDE: Rgba = Rgba::rgb(62, 68, 82);
const FLYLINE: Rgba = Rgba::rgb(150, 160, 180);
const METALS: [LayerId; 3] = [LayerId::METAL1, LayerId::METAL2, LayerId::METAL3];

/// Builds the P&R scene for one frame: die and row guides, placed cells,
/// congestion tiles, flylines (before routing, and for the nets routing has
/// not connected) or metal and vias, I/O pins and labels.
pub fn frame_to_scene(netlist: &PnrNetlist, fp: &Floorplan, frame: &PnrFrame) -> Scene {
    let layers = Layer::default_pnr_layers();
    let color = |id: LayerId| {
        layers
            .iter()
            .find(|l| l.id == id)
            .expect("default P&R layer")
            .color
    };
    let (die_color, label_color) = (color(LayerId::DIE), color(LayerId::PNR_LABELS));
    let (via_color, pin_color) = (color(LayerId::VIAS), color(LayerId::PINS));
    let metal_colors = METALS.map(color);
    let mut scene = Scene::new(netlist.module_id, netlist.module_name.clone());
    scene.layers = layers;
    let all: Vec<usize>;
    let unrouted = match &frame.routing {
        None => {
            all = (0..netlist.nets.len()).collect();
            &all
        }
        Some(r) => &r.unrouted_nets,
    };
    let flylines: usize = (unrouted.iter())
        .map(|&n| netlist.nets[n].terminals.len().saturating_sub(1))
        .sum();
    let wires = flylines
        + frame.routing.as_ref().map_or(0, |r| {
            r.congestion.iter().filter(|&&c| c > 0).count() + r.segments.len() + r.vias.len()
        });
    scene.items.reserve(
        2 + 2 * fp.row_ys.len() + 3 * netlist.cells.len() + wires + 2 * netlist.pins.len(),
    );
    let mut add = |layer: LayerId, design_ref: Option<DesignRef>, primitive: Primitive| {
        scene.push(SceneItem {
            layer,
            design_ref,
            primitive,
        });
    };
    let label = |x: f64, y: f64, text: SmolStr, anchor: Anchor| Primitive::Label {
        pos: Point::new(x, y),
        text,
        anchor,
        color: label_color,
    };

    let (w, h) = (fp.die_w, fp.die_h);
    add(
        LayerId::DIE,
        None,
        line(&[(0, 0), (w, 0), (w, h), (0, h), (0, 0)], die_color, false),
    );
    let (x0, y0) = (fp.core_x, fp.core_y);
    let (x1, y1) = (x0 + fp.core_w, y0 + fp.core_h);
    add(
        LayerId::DIE,
        None,
        line(
            &[(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)],
            GUIDE,
            false,
        ),
    );
    for &y in &fp.row_ys {
        for y in [y, y + fp.row_h] {
            add(LayerId::DIE, None, line(&[(x0, y), (x1, y)], GUIDE, false));
        }
    }

    for (cell, &(x, y)) in netlist.cells.iter().zip(&frame.placement.cell_pos) {
        let c = cell.color;
        add(
            LayerId::STD_CELLS,
            Some(cell.design_ref),
            Primitive::Rect {
                min: pt(x, y),
                max: pt(x + cell.width, y + cell.height),
                fill: Some(c),
                stroke: Rgba::rgb(c.r / 2 + 128, c.g / 2 + 128, c.b / 2 + 128),
                double_border: cell.template == CellKind::Block,
            },
        );
        let cx = f64::from(x) + f64::from(cell.width) * 0.5;
        let cy = f64::from(y) + f64::from(cell.height) * 0.5;
        add(
            LayerId::PNR_LABELS,
            None,
            label(cx, cy - 1.0, cell.name.clone(), Anchor::Center),
        );
        add(
            LayerId::PNR_LABELS,
            None,
            label(
                cx,
                cy,
                SmolStr::new_static(cell.template.label()),
                Anchor::Center,
            ),
        );
    }

    for net in unrouted.iter().map(|&n| &netlist.nets[n]) {
        let mut ends = net
            .terminals
            .iter()
            .map(|&t| terminal_pos(t, fp, &frame.placement));
        let Some(first) = ends.next() else {
            continue;
        };
        for p in ends {
            add(
                LayerId::METAL1,
                Some(net.design_ref),
                line(&[first, p], FLYLINE, net.is_bus),
            );
        }
    }
    if let Some(routing) = &frame.routing {
        let t = routing.cong_tile;
        for (i, &count) in routing.congestion.iter().enumerate() {
            if count == 0 {
                continue;
            }
            let (col, row) = (
                (i % routing.cong_cols) as i32,
                (i / routing.cong_cols) as i32,
            );
            // A tile covers the cells of its grid nodes, clipped to the grid,
            // and holds as many nodes on each metal layer.
            let edge = |c: i32, limit: i32| f64::from((c * t).min(limit + 1)) - 0.5;
            let nodes = |c: i32, limit: i32| edge(c + 1, limit) - edge(c, limit);
            let capacity = nodes(col, w) * nodes(row, h) * METALS.len() as f64;
            let heat = heat(f64::from(count) / capacity);
            add(
                LayerId::CONGESTION,
                None,
                Primitive::Rect {
                    min: Point::new(edge(col, w), edge(row, h)),
                    max: Point::new(edge(col + 1, w), edge(row + 1, h)),
                    fill: Some(Rgba { a: 110, ..heat }),
                    stroke: heat,
                    double_border: false,
                },
            );
        }
        for s in &routing.segments {
            let net = &netlist.nets[s.net];
            let layer = s.layer as usize;
            add(
                METALS[layer],
                Some(net.design_ref),
                line(
                    &[(s.x0, s.y0), (s.x1, s.y1)],
                    metal_colors[layer],
                    net.is_bus,
                ),
            );
        }
        for v in &routing.vias {
            add(
                LayerId::VIAS,
                Some(netlist.nets[v.net].design_ref),
                Primitive::Marker {
                    pos: pt(v.x, v.y),
                    kind: MarkerKind::Via,
                    color: via_color,
                },
            );
        }
    }

    for (pin, &(x, y)) in netlist.pins.iter().zip(&fp.io_pos) {
        let kind = match pin.dir {
            PortDir::Input => MarkerKind::PortIn,
            PortDir::Output => MarkerKind::PortOut,
            PortDir::InOut => MarkerKind::PortInOut,
        };
        add(
            LayerId::PINS,
            Some(pin.design_ref),
            Primitive::Marker {
                pos: pt(x, y),
                kind,
                color: pin_color,
            },
        );
        let ((lx, ly), anchor) = if x == 0 {
            ((x + 1, y), Anchor::Left)
        } else if x == w {
            ((x - 1, y), Anchor::Right)
        } else if y == 0 {
            ((x, y + 1), Anchor::Center)
        } else {
            ((x, y - 1), Anchor::Center)
        };
        add(
            LayerId::PNR_LABELS,
            None,
            label(f64::from(lx), f64::from(ly), pin.name.clone(), anchor),
        );
    }
    scene
}

fn pt(x: i32, y: i32) -> Point {
    Point::new(f64::from(x), f64::from(y))
}

fn line(points: &[(i32, i32)], stroke: Rgba, is_bus: bool) -> Primitive {
    Primitive::Polyline {
        points: points.iter().map(|&(x, y)| pt(x, y)).collect(),
        is_bus,
        stroke,
    }
}

/// Green at 0, yellow at 0.5, red at 1.
fn heat(t: f64) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        Rgba::rgb((510.0 * t) as u8, 255, 0)
    } else {
        Rgba::rgb(255, (510.0 * (1.0 - t)) as u8, 0)
    }
}
