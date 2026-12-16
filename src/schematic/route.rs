//! Orthogonal channel routing.
//!
//! Every pin gets a horizontal stub into the channel next to its side. A net
//! whose pins all touch one channel joins them with one vertical track there.
//! A net touching several channels (feedback loops, nets skipping columns)
//! also gets a horizontal row above or below all boxes and a track in each
//! channel it touches. Tracks in a channel and rows outside the boxes are
//! packed so different nets never overlap.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::ir::{DesignRef, Module, ModuleId, NetId};
use crate::scene::{Anchor, LayerId, MarkerKind, Point, Primitive, Rgba, Scene, SceneItem};

use super::{Node, pt};

const BUS_COLOR: Rgba = Rgba::rgb(250, 200, 90);
const WIRE_COLOR: Rgba = Rgba::rgb(140, 220, 160);
const LABEL_COLOR: Rgba = Rgba::rgb(230, 235, 245);
const TRACK_PITCH: i64 = 2;
/// Free cells before the first track and after the last one in a channel.
const CHANNEL_PAD: i64 = 3;

#[cfg(test)]
type Seg = ((i64, i64), (i64, i64));

/// A pin touching a net.
struct End {
    net: NetId,
    node: usize,
    right: bool,
    y: i64,
    channel: usize,
}

/// The vertical extent a net needs in one channel and the track it got.
struct Span {
    channel: usize,
    lo: i64,
    hi: i64,
    track: usize,
}

struct NetPlan<'a> {
    net: NetId,
    ends: &'a [End],
    /// `spans[start..end]` of all nets: one per channel the net touches, in
    /// channel order.
    spans: (u32, u32),
    row_y: Option<i64>,
}

impl NetPlan<'_> {
    fn spans(&self) -> std::ops::Range<usize> {
        self.spans.0 as usize..self.spans.1 as usize
    }
}

/// Buffers [`emit_net`] reuses from net to net.
#[derive(Default)]
struct Scratch {
    corners: Vec<[Option<usize>; 2]>,
    junctions: Vec<(i64, i64)>,
    lines: Vec<Option<Vec<Point>>>,
    tail: Vec<Point>,
}

/// Places the columns horizontally (setting `Node::x`) and pushes the wires.
pub(super) fn route(
    module_id: ModuleId,
    module: &Module,
    nodes: &mut [Node],
    columns: &[Vec<usize>],
    scene: &mut Scene,
) {
    // Every pin of every net, each net's in node order.
    let mut ends = Vec::new();
    for (i, node) in nodes.iter().enumerate() {
        for (pins, right) in [(&node.left, false), (&node.right, true)] {
            for pin in pins {
                // Input ports (column 0) have no left pins.
                let channel = if right { node.col } else { node.col - 1 };
                ends.extend(pin.nets.iter().zip(pin.row_ys()).map(|(&net, y)| End {
                    net,
                    node: i,
                    right,
                    y,
                    channel,
                }));
            }
        }
    }
    // (node, side, row) rises with the push order, so each net keeps its
    // ends in that order.
    ends.sort_unstable_by_key(|e| (e.net, e.node, e.right, e.y));
    let span_index = |i: usize| u32::try_from(i).expect("fewer than 2^32 wire spans");
    let mut pin_rows: Vec<(usize, i64)> = Vec::new();
    let mut spans: Vec<Span> = Vec::new();
    let mut plans: Vec<NetPlan> = Vec::new();
    for ends in ends
        .chunk_by(|a, b| a.net == b.net)
        .filter(|ends| ends.len() >= 2)
    {
        pin_rows.clear();
        pin_rows.extend(ends.iter().map(|e| (e.channel, e.y)));
        pin_rows.sort_unstable();
        let first = spans.len();
        spans.extend(pin_rows.chunk_by(|a, b| a.0 == b.0).map(|run| Span {
            channel: run[0].0,
            lo: run[0].1,
            hi: run[run.len() - 1].1,
            track: 0,
        }));
        plans.push(NetPlan {
            net: ends[0].net,
            ends,
            spans: (span_index(first), span_index(spans.len())),
            row_y: None,
        });
    }

    // Rows above or below the boxes, whichever is nearer to the net's pins.
    let top = nodes.iter().map(|n| n.y).min().unwrap_or(0);
    let bottom = nodes.iter().map(|n| n.y + n.h).max().unwrap_or(0);
    let middle = (top + bottom) as f64 / 2.0;
    // Nets on several channels, and whether their pins sit above the middle.
    let rowed: Vec<(usize, bool)> = (plans.iter().enumerate())
        .filter(|(_, p)| p.spans().len() > 1)
        .map(|(i, p)| {
            let mean = p.ends.iter().map(|e| e.y as f64).sum::<f64>() / p.ends.len() as f64;
            (i, mean < middle)
        })
        .collect();
    for upper in [true, false] {
        let users: Vec<usize> = (rowed.iter())
            .filter(|r| r.1 == upper)
            .map(|r| r.0)
            .collect();
        let ranges: Vec<(usize, i64, i64)> = users
            .iter()
            .map(|&i| {
                let own = &spans[plans[i].spans()];
                let (first, last) = (&own[0], &own[own.len() - 1]);
                (0, first.channel as i64, last.channel as i64)
            })
            .collect();
        let (rows, _) = pack(&ranges, 1, 1);
        for (&i, row) in users.iter().zip(rows) {
            let offset = 2 * (row as i64 + 1);
            let y = if upper { top - offset } else { bottom + offset };
            plans[i].row_y = Some(y);
            for s in &mut spans[plans[i].spans()] {
                s.lo = s.lo.min(y);
                s.hi = s.hi.max(y);
            }
        }
    }

    // Vertical tracks per channel; nets sharing a track stay two rows apart.
    let channels = columns.len() - 1;
    let ranges: Vec<(usize, i64, i64)> = spans.iter().map(|s| (s.channel, s.lo, s.hi)).collect();
    let (tracks, track_count) = pack(&ranges, channels, 2);
    for (s, t) in spans.iter_mut().zip(tracks) {
        s.track = t;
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

    let mut scratch = Scratch::default();
    for p in &plans {
        let own = &spans[p.spans()];
        emit_net(
            module_id,
            module,
            p,
            own,
            nodes,
            &track_x0,
            scene,
            &mut scratch,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_net(
    module_id: ModuleId,
    module: &Module,
    p: &NetPlan,
    spans: &[Span],
    nodes: &[Node],
    track_x0: &[i64],
    scene: &mut Scene,
    scratch: &mut Scratch,
) {
    let Scratch {
        corners,
        junctions,
        lines,
        tail,
    } = scratch;
    let net = module.net(p.net);
    let is_bus = net.is_bus();
    let (layer, color) = if is_bus {
        (LayerId::BUSES, BUS_COLOR)
    } else {
        (LayerId::WIRES, WIRE_COLOR)
    };
    let x_of = |s: &Span| track_x0[s.channel] + TRACK_PITCH * s.track as i64;
    let span_of = |e: &End| spans.partition_point(|s| s.channel < e.channel);
    let pin_at = |e: &End| {
        let node = &nodes[e.node];
        (if e.right { node.x + node.w } else { node.x }, e.y)
    };
    let point = |(x, y): (i64, i64)| pt(x, y);

    // A track runs between its outermost rows: the pins it turns into at
    // either end, or the row. The pins between them meet it at T-junctions,
    // and so do the tracks between the first and the last on the row.
    corners.clear();
    corners.resize(spans.len(), [None, None]);
    junctions.clear();
    for (i, e) in p.ends.iter().enumerate() {
        let k = span_of(e);
        let s = &spans[k];
        if e.y == s.lo {
            corners[k][0] = Some(i);
        } else if e.y == s.hi {
            corners[k][1] = Some(i);
        } else {
            junctions.push((x_of(s), e.y));
        }
    }
    // A track from its low end to its high end, through its corner pins.
    let track_into = |k: usize, line: &mut Vec<Point>| {
        let (s, [lo, hi]) = (&spans[k], corners[k]);
        let pin = |end: Option<usize>| end.map(|i| point(pin_at(&p.ends[i])));
        line.extend(pin(lo));
        line.extend([pt(x_of(s), s.lo), pt(x_of(s), s.hi)]);
        line.extend(pin(hi));
    };
    let track = |k: usize| {
        let mut line = Vec::with_capacity(4);
        track_into(k, &mut line);
        line
    };
    // The line of each track; on a row, the first track's line runs on
    // through the row and the last track.
    let last = spans.len() - 1;
    lines.clear();
    match p.row_y {
        None => lines.extend((0..=last).map(|k| Some(track(k)))),
        Some(y) => {
            junctions.extend(spans[1..last].iter().map(|s| (x_of(s), y)));
            let y = y as f64;
            let mut line = track(0);
            tail.clear();
            track_into(last, tail);
            if line[0].y == y {
                line.reverse();
            }
            if tail[tail.len() - 1].y == y {
                tail.reverse();
            }
            line.extend_from_slice(tail);
            lines.push(Some(line));
            lines.extend((1..last).map(|k| Some(track(k))));
            lines.push(None);
        }
    }
    let line_of = |k: usize| if p.row_y.is_some() && k == last { 0 } else { k };
    junctions.sort_unstable();

    let net_ref = Some(DesignRef::Net(module_id, p.net));
    let mut draw = |points: Vec<Point>| {
        scene.push(SceneItem {
            layer,
            design_ref: net_ref,
            primitive: Primitive::Polyline {
                points,
                is_bus,
                stroke: color,
            },
        });
    };
    // In pin order: a stub alone, or the first pin's line drawn from it.
    for (i, e) in p.ends.iter().enumerate() {
        let k = span_of(e);
        let start = point(pin_at(e));
        if !corners[k].contains(&Some(i)) {
            draw(vec![start, pt(x_of(&spans[k]), e.y)]);
        } else if let Some(mut line) = lines[line_of(k)].take() {
            if line[0] != start {
                line.reverse();
            }
            draw(line);
        }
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
    for (x, y) in junctions.drain(..) {
        scene.push(marker(x, y, MarkerKind::Junction));
    }
    for e in p.ends {
        let (x, y) = pin_at(e);
        if !e.right {
            scene.push(marker(x - 1, y, MarkerKind::ArrowRight));
        } else if let Some(range) = net.range.as_ref().filter(|_| is_bus) {
            scene.push(SceneItem {
                layer: LayerId::LABELS,
                design_ref: None,
                primitive: Primitive::Label {
                    pos: pt(x + 1, y - 1),
                    text: range.label(),
                    anchor: Anchor::Left,
                    color: LABEL_COLOR,
                },
            });
        }
    }
}

/// Points where three or more wire directions of one net meet: the
/// reference [`emit_net`] places its junction markers by.
#[cfg(test)]
fn junctions(segs: &[Seg]) -> Vec<(i64, i64)> {
    if segs.len() <= 32 {
        junction_scan(segs)
    } else {
        junction_sweep(segs)
    }
}

#[cfg(test)]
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
#[cfg(test)]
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

/// Left-edge interval packing of `(group, lo, hi)` intervals, each group on
/// its own tracks. Returns a track per interval and the track count of each
/// of `groups` groups; intervals on one track keep at least `gap` between them.
fn pack(intervals: &[(usize, i64, i64)], groups: usize, gap: i64) -> (Vec<usize>, Vec<usize>) {
    let mut order: Vec<usize> = (0..intervals.len()).collect();
    order.sort_unstable_by_key(|&i| (intervals[i], i));
    let mut counts = vec![0; groups];
    let mut tracks = vec![0; intervals.len()];
    // Intervals come in by start, so a track that is free stays free: the
    // lowest free track is the first fit.
    let mut busy: BinaryHeap<Reverse<(i64, usize)>> = BinaryHeap::new();
    let mut free: BinaryHeap<Reverse<usize>> = BinaryHeap::new();
    for group in order.chunk_by(|&a, &b| intervals[a].0 == intervals[b].0) {
        busy.clear();
        free.clear();
        let count = &mut counts[intervals[group[0]].0];
        for &i in group {
            let (_, lo, hi) = intervals[i];
            while let Some(&Reverse((end, t))) = busy.peek()
                && end + gap <= lo
            {
                busy.pop();
                free.push(Reverse(t));
            }
            let t = match free.pop() {
                Some(Reverse(t)) => t,
                None => {
                    *count += 1;
                    *count - 1
                }
            };
            tracks[i] = t;
            busy.push(Reverse((hi, t)));
        }
    }
    (tracks, counts)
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

    /// Each group packs on its own, as `first_fit` over just its intervals.
    #[test]
    fn pack_matches_first_fit() {
        let mut next = rng(7);
        for _ in 0..500 {
            let (gap, groups) = (next(3), 1 + next(3) as usize);
            let intervals: Vec<(usize, i64, i64)> = (0..next(60))
                .map(|_| {
                    let lo = next(40);
                    (next(groups as i64) as usize, lo, lo + next(8))
                })
                .collect();
            let (tracks, counts) = pack(&intervals, groups, gap);
            for (g, &count) in counts.iter().enumerate() {
                let members: Vec<usize> = (0..intervals.len())
                    .filter(|&i| intervals[i].0 == g)
                    .collect();
                let own: Vec<(i64, i64)> = members
                    .iter()
                    .map(|&i| (intervals[i].1, intervals[i].2))
                    .collect();
                let got: Vec<usize> = members.iter().map(|&i| tracks[i]).collect();
                assert_eq!((got, count), first_fit(&own, gap));
            }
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
