//! Orthogonal channel routing.
//!
//! Every pin gets a horizontal stub into the channel next to its side. A net
//! whose pins all touch one channel joins them with one vertical track there.
//! A net touching several channels (feedback loops, nets skipping columns)
//! also gets a horizontal row above or below all boxes and a track in each
//! channel it touches. Tracks in a channel and rows outside the boxes are
//! packed so different nets never overlap.

use std::collections::BTreeMap;

use crate::ir::{DesignRef, Module, ModuleId, NetId};
use crate::scene::{Anchor, LayerId, MarkerKind, Primitive, Rgba, Scene, SceneItem};

use super::{Node, pt};

const BUS_COLOR: Rgba = Rgba::rgb(250, 200, 90);
const WIRE_COLOR: Rgba = Rgba::rgb(140, 220, 160);
const LABEL_COLOR: Rgba = Rgba::rgb(230, 235, 245);
const TRACK_PITCH: i64 = 2;
/// Free cells before the first track and after the last one in a channel.
const CHANNEL_PAD: i64 = 3;

type Seg = ((i64, i64), (i64, i64));

/// A pin touching a net.
struct End {
    node: usize,
    right: bool,
    y: i64,
    channel: usize,
}

/// The vertical extent a net needs in one channel and the track it got.
struct Span {
    lo: i64,
    hi: i64,
    track: usize,
}

struct NetPlan {
    net: NetId,
    ends: Vec<End>,
    spans: BTreeMap<usize, Span>,
    row_y: Option<i64>,
}

/// Places the columns horizontally (setting `Node::x`) and pushes the wires.
pub(super) fn route(
    module_id: ModuleId,
    module: &Module,
    nodes: &mut [Node],
    columns: &[Vec<usize>],
    scene: &mut Scene,
) {
    let mut ends: BTreeMap<NetId, Vec<End>> = BTreeMap::new();
    for (i, node) in nodes.iter().enumerate() {
        for (pins, right) in [(&node.left, false), (&node.right, true)] {
            for pin in pins {
                // Input ports (column 0) have no left pins.
                let channel = if right { node.col } else { node.col - 1 };
                for &net in &pin.nets {
                    ends.entry(net).or_default().push(End {
                        node: i,
                        right,
                        y: pin.y,
                        channel,
                    });
                }
            }
        }
    }
    let mut plans: Vec<NetPlan> = ends
        .into_iter()
        .filter(|(_, ends)| ends.len() >= 2)
        .map(|(net, ends)| {
            let mut spans: BTreeMap<usize, Span> = BTreeMap::new();
            for e in &ends {
                let s = spans.entry(e.channel).or_insert(Span {
                    lo: e.y,
                    hi: e.y,
                    track: 0,
                });
                s.lo = s.lo.min(e.y);
                s.hi = s.hi.max(e.y);
            }
            NetPlan {
                net,
                ends,
                spans,
                row_y: None,
            }
        })
        .collect();

    // Rows above or below the boxes, whichever is nearer to the net's pins.
    let top = nodes.iter().map(|n| n.y).min().unwrap_or(0);
    let bottom = nodes.iter().map(|n| n.y + n.h).max().unwrap_or(0);
    let middle = (top + bottom) as f64 / 2.0;
    for upper in [true, false] {
        let users: Vec<usize> = (0..plans.len())
            .filter(|&i| {
                let p = &plans[i];
                let mean = p.ends.iter().map(|e| e.y as f64).sum::<f64>() / p.ends.len() as f64;
                p.spans.len() > 1 && (mean < middle) == upper
            })
            .collect();
        let ranges: Vec<(i64, i64)> = users
            .iter()
            .map(|&i| {
                let chans = &plans[i].spans;
                let first = chans.keys().next().copied().unwrap_or(0) as i64;
                let last = chans.keys().next_back().copied().unwrap_or(0) as i64;
                (first, last)
            })
            .collect();
        let (rows, _) = pack(&ranges, 1);
        for (&i, row) in users.iter().zip(rows) {
            let offset = 2 * (row as i64 + 1);
            let y = if upper { top - offset } else { bottom + offset };
            plans[i].row_y = Some(y);
            for s in plans[i].spans.values_mut() {
                s.lo = s.lo.min(y);
                s.hi = s.hi.max(y);
            }
        }
    }

    // Vertical tracks per channel; nets sharing a track stay two rows apart.
    let channels = columns.len() - 1;
    let mut track_count = vec![0usize; channels];
    for (ch, count) in track_count.iter_mut().enumerate() {
        let mut spans: Vec<&mut Span> = plans
            .iter_mut()
            .filter_map(|p| p.spans.get_mut(&ch))
            .collect();
        let ranges: Vec<(i64, i64)> = spans.iter().map(|s| (s.lo, s.hi)).collect();
        let (tracks, used) = pack(&ranges, 2);
        for (s, t) in spans.iter_mut().zip(tracks) {
            s.track = t;
        }
        *count = used;
    }

    // Bus width labels sit above driver stubs, left of the channel's tracks.
    let mut margin = vec![CHANNEL_PAD; channels];
    for p in &plans {
        let net = module.net(p.net);
        if net.is_bus() {
            let len = net
                .range
                .as_ref()
                .map_or(0, |r| r.label().chars().count() as i64);
            for e in p.ends.iter().filter(|e| e.right) {
                margin[e.channel] = margin[e.channel].max(len + 2);
            }
        }
    }

    let mut x = 0;
    let mut track_x0 = vec![0; channels];
    for (c, col) in columns.iter().enumerate() {
        let width = col.iter().map(|&n| nodes[n].w).max().unwrap_or(0);
        for &n in col {
            // Input ports line up on their pin side.
            nodes[n].x = if c == 0 { x + width - nodes[n].w } else { x };
        }
        x += width;
        if c < channels {
            track_x0[c] = x + margin[c];
            x += margin[c] + TRACK_PITCH * track_count[c] as i64 + CHANNEL_PAD;
        }
    }

    for p in &plans {
        emit_net(module_id, module, p, nodes, &track_x0, scene);
    }
}

fn emit_net(
    module_id: ModuleId,
    module: &Module,
    p: &NetPlan,
    nodes: &[Node],
    track_x0: &[i64],
    scene: &mut Scene,
) {
    let net = module.net(p.net);
    let is_bus = net.is_bus();
    let (layer, color) = if is_bus {
        (LayerId::BUSES, BUS_COLOR)
    } else {
        (LayerId::WIRES, WIRE_COLOR)
    };
    let track_x = |ch: usize| track_x0[ch] + TRACK_PITCH * p.spans[&ch].track as i64;
    let pin_x = |e: &End| {
        let node = &nodes[e.node];
        if e.right { node.x + node.w } else { node.x }
    };

    let mut segs: Vec<Seg> = p
        .ends
        .iter()
        .map(|e| ((pin_x(e), e.y), (track_x(e.channel), e.y)))
        .collect();
    for (&ch, s) in &p.spans {
        segs.push(((track_x(ch), s.lo), (track_x(ch), s.hi)));
    }
    if let Some(y) = p.row_y {
        let xs: Vec<i64> = p.spans.keys().map(|&ch| track_x(ch)).collect();
        segs.push(((xs[0], y), (xs[xs.len() - 1], y)));
    }

    let net_ref = Some(DesignRef::Net(module_id, p.net));
    for &(a, b) in &segs {
        scene.push(SceneItem {
            layer,
            design_ref: net_ref,
            primitive: Primitive::Polyline {
                points: vec![pt(a.0, a.1), pt(b.0, b.1)],
                is_bus,
                stroke: color,
            },
        });
    }
    let marker = |x: i64, y: i64, kind: MarkerKind| SceneItem {
        layer,
        design_ref: None,
        primitive: Primitive::Marker {
            pos: pt(x, y),
            kind,
            color,
        },
    };
    for (x, y) in junctions(&segs) {
        scene.push(marker(x, y, MarkerKind::Junction));
    }
    for e in &p.ends {
        let x = pin_x(e);
        if !e.right {
            scene.push(marker(x - 1, e.y, MarkerKind::ArrowRight));
        } else if let Some(range) = net.range.as_ref().filter(|_| is_bus) {
            scene.push(SceneItem {
                layer: LayerId::LABELS,
                design_ref: None,
                primitive: Primitive::Label {
                    pos: pt(x + 1, e.y - 1),
                    text: range.label().into(),
                    anchor: Anchor::Left,
                    color: LABEL_COLOR,
                },
            });
        }
    }
}

/// Points where three or more wire directions of one net meet.
fn junctions(segs: &[Seg]) -> Vec<(i64, i64)> {
    let mut points: Vec<(i64, i64)> = segs.iter().flat_map(|&(a, b)| [a, b]).collect();
    points.sort_unstable();
    points.dedup();
    points.retain(|&p| {
        let degree: u32 = segs
            .iter()
            .map(|&(a, b)| {
                let inside = (a.0.min(b.0)..=a.0.max(b.0)).contains(&p.0)
                    && (a.1.min(b.1)..=a.1.max(b.1)).contains(&p.1);
                if p == a || p == b {
                    1
                } else if inside {
                    2
                } else {
                    0
                }
            })
            .sum();
        degree >= 3
    });
    points
}

/// Left-edge interval packing. Returns a track per interval and the track
/// count; intervals on one track keep at least `gap` between them.
fn pack(intervals: &[(i64, i64)], gap: i64) -> (Vec<usize>, usize) {
    let mut order: Vec<usize> = (0..intervals.len()).collect();
    order.sort_by_key(|&i| (intervals[i], i));
    let mut track_ends: Vec<i64> = Vec::new();
    let mut tracks = vec![0; intervals.len()];
    for i in order {
        let (lo, hi) = intervals[i];
        match track_ends.iter().position(|&end| end + gap <= lo) {
            Some(t) => {
                track_ends[t] = hi;
                tracks[i] = t;
            }
            None => {
                tracks[i] = track_ends.len();
                track_ends.push(hi);
            }
        }
    }
    (tracks, track_ends.len())
}
