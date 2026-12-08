//! Orthogonal channel routing.
//!
//! Every pin gets a horizontal stub into the channel next to its side. A net
//! whose pins all touch one channel joins them with one vertical track there.
//! A net touching several channels (feedback loops, nets skipping columns)
//! also gets a horizontal row above or below all boxes and a track in each
//! channel it touches. Tracks in a channel and rows outside the boxes are
//! packed so different nets never overlap.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};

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
    let mut by_channel: Vec<Vec<&mut Span>> = (0..channels).map(|_| Vec::new()).collect();
    for p in &mut plans {
        for (&ch, s) in &mut p.spans {
            by_channel[ch].push(s);
        }
    }
    let mut track_count = vec![0usize; channels];
    for (spans, count) in by_channel.iter_mut().zip(&mut track_count) {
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
    if segs.len() <= 32 {
        junction_scan(segs)
    } else {
        junction_sweep(segs)
    }
}

fn junction_scan(segs: &[Seg]) -> Vec<(i64, i64)> {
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

/// Same points as [`junction_scan`] for axis-aligned segments, found by binary
/// search over the endpoints sorted by (x, y) and by (y, x).
fn junction_sweep(segs: &[Seg]) -> Vec<(i64, i64)> {
    // A zero-length segment touches its point once.
    let mut ends: Vec<(i64, i64)> = segs
        .iter()
        .flat_map(|&(a, b)| [Some(a), (b != a).then_some(b)])
        .flatten()
        .collect();
    ends.sort_unstable();
    let mut degree: Vec<u32> = ends
        .chunk_by(|p, q| p == q)
        .map(|r| r.len() as u32)
        .collect();
    ends.dedup();
    let points = ends;
    let mut by_y: Vec<((i64, i64), usize)> = points
        .iter()
        .enumerate()
        .map(|(i, &(x, y))| ((y, x), i))
        .collect();
    by_y.sort_unstable();
    // Endpoints strictly inside a segment gain two wire directions.
    for &(a, b) in segs {
        let (lo, hi) = (a.min(b), a.max(b));
        if a.0 == b.0 {
            let start = points.partition_point(|&p| p <= lo);
            let end = start + points[start..].partition_point(|&p| p < hi);
            degree[start..end].iter_mut().for_each(|d| *d += 2);
        } else {
            let start = by_y.partition_point(|&(q, _)| q <= (lo.1, lo.0));
            let end = start + by_y[start..].partition_point(|&(q, _)| q < (hi.1, hi.0));
            for &(_, i) in &by_y[start..end] {
                degree[i] += 2;
            }
        }
    }
    points
        .into_iter()
        .zip(degree)
        .filter(|&(_, d)| d >= 3)
        .map(|(p, _)| p)
        .collect()
}

/// Left-edge interval packing. Returns a track per interval and the track
/// count; intervals on one track keep at least `gap` between them.
fn pack(intervals: &[(i64, i64)], gap: i64) -> (Vec<usize>, usize) {
    let mut order: Vec<usize> = (0..intervals.len()).collect();
    order.sort_by_key(|&i| (intervals[i], i));
    // Intervals come in by start, so a track that is free stays free: the
    // lowest free track is the first fit.
    let mut busy: BinaryHeap<Reverse<(i64, usize)>> = BinaryHeap::new();
    let mut free: BinaryHeap<Reverse<usize>> = BinaryHeap::new();
    let mut count = 0;
    let mut tracks = vec![0; intervals.len()];
    for i in order {
        let (lo, hi) = intervals[i];
        while let Some(&Reverse((end, t))) = busy.peek()
            && end + gap <= lo
        {
            busy.pop();
            free.push(Reverse(t));
        }
        let t = match free.pop() {
            Some(Reverse(t)) => t,
            None => {
                count += 1;
                count - 1
            }
        };
        tracks[i] = t;
        busy.push(Reverse((hi, t)));
    }
    (tracks, count)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// xorshift64, for repeatable inputs without a dependency.
    fn rng(mut s: u64) -> impl FnMut(i64) -> i64 {
        move |n| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s % n as u64) as i64
        }
    }

    /// The linear first fit `pack` replaced.
    fn first_fit(intervals: &[(i64, i64)], gap: i64) -> (Vec<usize>, usize) {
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

    #[test]
    fn pack_matches_first_fit() {
        let mut next = rng(7);
        for _ in 0..500 {
            let gap = next(3);
            let intervals: Vec<(i64, i64)> = (0..next(60))
                .map(|_| {
                    let lo = next(40);
                    (lo, lo + next(8))
                })
                .collect();
            assert_eq!(pack(&intervals, gap), first_fit(&intervals, gap));
        }
    }

    /// Random axis-aligned segments on a 12 x 12 grid: T-junctions,
    /// crossings, collinear overlaps, reversed and zero-length segments.
    #[test]
    fn junction_sweep_matches_scan() {
        let mut next = rng(0x9e37_79b9_7f4a_7c15);
        let mut found = 0;
        for _ in 0..300 {
            let segs: Vec<Seg> = (0..33 + next(40))
                .map(|_| {
                    let (x, y, d) = (next(12), next(12), next(6));
                    let b = if next(2) == 0 { (x + d, y) } else { (x, y + d) };
                    if next(2) == 0 {
                        ((x, y), b)
                    } else {
                        (b, (x, y))
                    }
                })
                .collect();
            let expected = junction_scan(&segs);
            found += expected.len();
            assert_eq!(junction_sweep(&segs), expected);
            assert_eq!(junctions(&segs), expected);
        }
        assert!(found > 0);
    }
}
