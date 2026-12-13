use std::collections::{HashMap, HashSet};
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};

use sililand::export::svg::{SvgTheme, export_svg};
use sililand::ir::{DesignRef, InstanceId, ModuleId, NetId, PortDir, PortId};
use sililand::pnr::floorplan::build_floorplan;
use sililand::pnr::netlist::from_module;
use sililand::pnr::route::run_routing;
use sililand::pnr::{
    CellKind, Floorplan, Placement, PnrCell, PnrConfig, PnrFrame, PnrNet, PnrNetlist, PnrPin,
    PnrStage, RoutingResult, Terminal, frame_to_scene, run_steps, run_steps_cancelable,
    terminal_pos,
};
use sililand::scene::{Aabb, Camera, LayerId, MarkerKind, Point, Primitive, Rgba, Scene};
use sililand::yosys::parse_yosys_json;

const M: ModuleId = ModuleId(0);
type Node = (i32, i32, u8);

fn floorplan(die_w: i32, die_h: i32, io_pos: Vec<(i32, i32)>) -> Floorplan {
    Floorplan {
        die_w,
        die_h,
        core_x: 4,
        core_y: 2,
        core_w: die_w - 8,
        core_h: die_h - 4,
        row_ys: vec![2, 8, 14],
        row_h: 4,
        row_pitch: 6,
        io_pos,
    }
}

fn cell(i: u32, name: &str, template: CellKind, width: i32) -> PnrCell {
    PnrCell {
        name: name.into(),
        template,
        width,
        height: 4,
        color: Rgba {
            r: 110,
            g: 168,
            b: 254,
            a: 90,
        },
        design_ref: DesignRef::Instance(M, InstanceId(i)),
    }
}

fn pin(i: u32, name: &str, dir: PortDir) -> PnrPin {
    PnrPin {
        name: name.into(),
        dir,
        design_ref: DesignRef::Port(M, PortId(i)),
    }
}

fn net(i: u32, is_bus: bool, terminals: Vec<Terminal>) -> PnrNet {
    PnrNet {
        original_net: NetId(i),
        name: format!("n{i}").into(),
        is_bus,
        design_ref: DesignRef::Net(M, NetId(i)),
        terminals,
    }
}

fn io(pin_idx: usize) -> Terminal {
    Terminal::IoPin { pin_idx }
}

fn cp(cell_idx: usize, offset_x: i32, offset_y: i32) -> Terminal {
    Terminal::CellPin {
        cell_idx,
        offset_x,
        offset_y,
    }
}

fn netlist(cells: Vec<PnrCell>, pins: Vec<PnrPin>, nets: Vec<PnrNet>) -> PnrNetlist {
    PnrNetlist {
        module_id: M,
        module_name: "top".into(),
        cells,
        pins,
        nets,
    }
}

/// Two nets crossing the die diagonally, a 5-pin fanout from a block, a bus
/// net and a net with a duplicated terminal.
fn crossing_design() -> (PnrNetlist, Floorplan, Placement) {
    let pins = vec![
        pin(0, "a_in", PortDir::Input),
        pin(1, "b_in", PortDir::Input),
        pin(2, "a_out", PortDir::Output),
        pin(3, "b_out", PortDir::Output),
        pin(4, "io", PortDir::InOut),
        pin(5, "d_in", PortDir::Input),
        pin(6, "e_out", PortDir::Output),
    ];
    let fp = floorplan(
        32,
        20,
        vec![
            (0, 4),
            (0, 16),
            (32, 16),
            (32, 4),
            (16, 0),
            (0, 10),
            (32, 10),
        ],
    );
    let cells = vec![
        cell(0, "u_drv", CellKind::Block, 6),
        cell(1, "u_l0", CellKind::And2, 4),
        cell(2, "u_l1", CellKind::And2, 4),
        cell(3, "u_l2", CellKind::And2, 4),
    ];
    let placement = Placement {
        cell_pos: vec![(6, 8), (20, 2), (20, 8), (20, 14)],
        hpwl: 0.0,
    };
    let nets = vec![
        net(0, false, vec![io(0), io(2)]),
        net(1, false, vec![io(1), io(3)]),
        net(
            2,
            false,
            vec![cp(0, 6, 2), cp(1, 0, 2), cp(2, 0, 2), cp(3, 0, 2), io(4)],
        ),
        net(3, true, vec![io(5), cp(0, 0, 2)]),
        net(4, false, vec![cp(2, 4, 2), cp(2, 4, 2), io(6)]),
    ];
    (netlist(cells, pins, nets), fp, placement)
}

/// Pin (5,5) of net 0 is boxed in on M1 by the pins of nets 1 and 2, which
/// are shorter and route first; net 2's cheapest path takes the M2 site
/// above (5,5), so net 0 only routes after rip-up and reroute.
fn boxed_pin_design() -> (PnrNetlist, Floorplan, Placement) {
    let io_pos = vec![(5, 5), (15, 5), (4, 5), (6, 5), (5, 4), (5, 6)];
    let pins = (0..6)
        .map(|i| pin(i, &format!("p{i}"), PortDir::Input))
        .collect();
    let nets = vec![
        net(0, false, vec![io(0), io(1)]),
        net(1, false, vec![io(2), io(3)]),
        net(2, false, vec![io(4), io(5)]),
    ];
    let placement = Placement {
        cell_pos: Vec::new(),
        hpwl: 0.0,
    };
    (
        netlist(Vec::new(), pins, nets),
        floorplan(20, 10, io_pos),
        placement,
    )
}

fn route(nl: &PnrNetlist, fp: &Floorplan, placement: &Placement) -> (RoutingResult, Vec<PnrFrame>) {
    let mut frames = Vec::new();
    let result = run_routing(nl, fp, placement, 7, &mut |f| frames.push(f));
    (result, frames)
}

fn find(parent: &mut HashMap<Node, Node>, n: Node) -> Node {
    let p = *parent.entry(n).or_insert(n);
    if p == n {
        return n;
    }
    let root = find(parent, p);
    parent.insert(n, root);
    root
}

fn union(parent: &mut HashMap<Node, Node>, a: Node, b: Node) {
    let (ra, rb) = (find(parent, a), find(parent, b));
    parent.insert(ra, rb);
}

/// Checks geometry, exclusive occupancy, via attachment and that every
/// terminal of every net is connected through its segments and vias.
fn assert_valid_routing(nl: &PnrNetlist, fp: &Floorplan, placement: &Placement, r: &RoutingResult) {
    check_routing(nl, fp, placement, r, &|_| true);
}

/// [`assert_valid_routing`] for a partial routing: only the nets with
/// metal must connect, and there are `routed_nets` of them.
fn assert_valid_partial_routing(
    nl: &PnrNetlist,
    fp: &Floorplan,
    placement: &Placement,
    r: &RoutingResult,
) {
    let routed: HashSet<usize> = r.segments.iter().map(|s| s.net).collect();
    assert_eq!(routed.len(), r.routed_nets);
    check_routing(nl, fp, placement, r, &|n| routed.contains(&n));
}

/// The snapshot lists as unrouted exactly the nets it has no metal for.
fn assert_unrouted_nets_lack_metal(r: &RoutingResult) {
    let metal: HashSet<usize> = (r.segments.iter().map(|s| s.net))
        .chain(r.vias.iter().map(|v| v.net))
        .collect();
    let unrouted: Vec<usize> = (0..r.total_nets).filter(|n| !metal.contains(n)).collect();
    assert_eq!(r.unrouted_nets, unrouted);
    assert_eq!(r.routed_nets + r.unrouted_nets.len(), r.total_nets);
}

fn check_routing(
    nl: &PnrNetlist,
    fp: &Floorplan,
    placement: &Placement,
    r: &RoutingResult,
    connects: &dyn Fn(usize) -> bool,
) {
    let mut owner: HashMap<Node, usize> = HashMap::new();
    // How many segments, vias and terminals of the owning net touch each node.
    let mut touches: HashMap<Node, usize> = HashMap::new();
    let mut parent: HashMap<Node, Node> = HashMap::new();
    let mut claim = |net: usize, node: Node, touches: &mut HashMap<Node, usize>| {
        let prev = owner.insert(node, net);
        assert!(
            prev.is_none_or(|p| p == net),
            "node {node:?} used by nets {prev:?} and {net}"
        );
        *touches.entry(node).or_default() += 1;
    };
    for s in &r.segments {
        assert!(
            (s.x0 == s.x1) != (s.y0 == s.y1),
            "segment {s:?} must be orthogonal with non-zero length"
        );
        assert!(s.layer < 3);
        let (dx, dy) = ((s.x1 - s.x0).signum(), (s.y1 - s.y0).signum());
        let len = (s.x1 - s.x0).abs() + (s.y1 - s.y0).abs();
        let mut prev = None;
        for k in 0..=len {
            let node = (s.x0 + dx * k, s.y0 + dy * k, s.layer);
            claim(s.net, node, &mut touches);
            if let Some(p) = prev {
                union(&mut parent, p, node);
            }
            prev = Some(node);
        }
    }
    for v in &r.vias {
        assert!(v.lower_layer <= 1, "via {v:?} has an invalid lower layer");
        let (lo, hi) = ((v.x, v.y, v.lower_layer), (v.x, v.y, v.lower_layer + 1));
        claim(v.net, lo, &mut touches);
        claim(v.net, hi, &mut touches);
        union(&mut parent, lo, hi);
    }
    let mut terminals: Vec<Vec<Node>> = Vec::new();
    for (n, net) in nl.nets.iter().enumerate() {
        let mut pts: Vec<Node> = net
            .terminals
            .iter()
            .map(|&t| {
                let (x, y) = terminal_pos(t, fp, placement);
                (x, y, 0)
            })
            .collect();
        pts.sort_unstable();
        pts.dedup();
        for &p in &pts {
            if pts.len() > 1 && connects(n) {
                assert_eq!(
                    owner.get(&p),
                    Some(&n),
                    "terminal {p:?} of net {n} unrouted"
                );
            }
            *touches.entry(p).or_default() += 1;
        }
        terminals.push(pts);
    }
    for v in &r.vias {
        for l in [v.lower_layer, v.lower_layer + 1] {
            assert!(
                touches[&(v.x, v.y, l)] >= 2,
                "via {v:?} does not connect anything on layer {l}"
            );
        }
    }
    for (n, pts) in terminals.iter().enumerate().filter(|(n, _)| connects(*n)) {
        let roots: HashSet<Node> = pts.iter().map(|&p| find(&mut parent, p)).collect();
        assert_eq!(roots.len(), 1, "net {n} terminals are not all connected");
    }
}

#[test]
fn routes_crossing_and_fanout_nets_without_overlap() {
    let (nl, fp, placement) = crossing_design();
    let (r, _) = route(&nl, &fp, &placement);
    assert_eq!(r.total_nets, 5);
    assert_eq!(r.routed_nets, r.total_nets);
    assert_valid_routing(&nl, &fp, &placement, &r);
    assert!(!r.vias.is_empty(), "diagonal nets must change layers");
    let edges: i32 = r
        .segments
        .iter()
        .map(|s| (s.x1 - s.x0).abs() + (s.y1 - s.y0).abs())
        .sum();
    assert_eq!(r.wirelength, edges as u32);
}

#[test]
fn segments_are_maximal_runs() {
    let (nl, fp, placement) = crossing_design();
    let (r, _) = route(&nl, &fp, &placement);
    for a in &r.segments {
        for b in &r.segments {
            let collinear_h = a.y0 == a.y1 && b.y0 == b.y1 && a.y0 == b.y0;
            let collinear_v = a.x0 == a.x1 && b.x0 == b.x1 && a.x0 == b.x0;
            if a.net == b.net && a.layer == b.layer && (collinear_h || collinear_v) {
                assert!(
                    (a.x1, a.y1) != (b.x0, b.y0),
                    "{a:?} and {b:?} should be one segment"
                );
            }
        }
    }
}

#[test]
fn boxed_in_pin_routes_after_rip_up() {
    let (nl, fp, placement) = boxed_pin_design();
    let (r, frames) = route(&nl, &fp, &placement);
    assert_eq!(r.routed_nets, 3);
    assert_valid_routing(&nl, &fp, &placement, &r);
    // Nets 1 and 2 route first, then all three after the reroute.
    let counts: Vec<usize> = frames
        .iter()
        .map(|f| f.routing.as_ref().unwrap().routed_nets)
        .collect();
    assert_eq!(counts, vec![1, 2, 3]);
}

/// A `w` × `h` die with `nets` nets of two to four I/O pins each on
/// distinct sites drawn from an LCG seeded with `seed`.
fn random_pins(seed: u64, w: i32, h: i32, nets: usize) -> (PnrNetlist, Floorplan, Placement) {
    let mut state = seed;
    let mut below = |n: u64| {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 33) % n
    };
    let mut used = HashSet::new();
    let (mut io_pos, mut pnets) = (Vec::new(), Vec::new());
    for n in 0..nets {
        let mut terms = Vec::new();
        for _ in 0..2 + below(3) {
            let p = loop {
                let p = (below(w as u64 + 1) as i32, below(h as u64 + 1) as i32);
                if used.insert(p) {
                    break p;
                }
            };
            terms.push(io(io_pos.len()));
            io_pos.push(p);
        }
        pnets.push(net(n as u32, false, terms));
    }
    let pins = (0..io_pos.len() as u32)
        .map(|i| pin(i, &format!("p{i}"), PortDir::Input))
        .collect();
    let placement = Placement {
        cell_pos: Vec::new(),
        hpwl: 0.0,
    };
    (
        netlist(Vec::new(), pins, pnets),
        floorplan(w, h, io_pos),
        placement,
    )
}

fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[test]
fn reused_search_buffers_and_bfs_fail_fast_route_exactly_as_before() {
    // Digests of the routing from before the search kept its buffers and
    // gave up early on a BFS from the tree; the 80 x 50 runs give up so.
    let cases = [
        ((40, 24, 40, 0), 0x83b1_5627_18f6_3a7c),
        ((40, 24, 40, 1), 0xf386_f9a2_fd99_b55c),
        ((80, 50, 80, 1), 0x00c4_7951_e5a7_9466),
        ((80, 50, 80, 2), 0x166a_5d9e_9a58_b65e),
    ];
    for ((w, h, nets, seed), digest) in cases {
        let (nl, fp, placement) = random_pins(seed * 7919 + w as u64, w, h, nets);
        let (r, _) = route(&nl, &fp, &placement);
        assert_eq!(r.routed_nets, nets);
        assert!(r.unrouted_nets.is_empty());
        assert_valid_routing(&nl, &fp, &placement, &r);
        // The digests predate `unrouted_nets`; the routing they pin is unchanged.
        let text = format!("{r:?}").replace(", unrouted_nets: []", "");
        assert_eq!(fnv(&text), digest, "{w} x {h}, seed {seed}");
    }
}

#[test]
fn congested_routing_keeps_its_best_pass() {
    let mut counts = Vec::new();
    for seed in 0..6 {
        let (nl, fp, placement) = random_pins(seed * 7919 + 16, 16, 10, 30);
        let (r, frames) = route(&nl, &fp, &placement);
        assert_valid_partial_routing(&nl, &fp, &placement, &r);
        for f in &frames {
            assert!(f.routing.as_ref().unwrap().routed_nets <= r.routed_nets);
        }
        // Each frame and the kept best pass list the nets of their own snapshot.
        for routing in frames.iter().filter_map(|f| f.routing.as_ref()).chain([&r]) {
            assert_unrouted_nets_lack_metal(routing);
        }
        counts.push(r.routed_nets);
    }
    // The last pass, returned before, routed 16, 13, 13, 15, 17 and 17.
    assert_eq!(counts, [19, 17, 18, 16, 20, 20]);
}

#[test]
fn routing_is_deterministic_and_streams_frames() {
    let (nl, fp, placement) = crossing_design();
    let (r1, f1) = route(&nl, &fp, &placement);
    let (r2, f2) = route(&nl, &fp, &placement);
    assert_eq!(r1, r2);
    assert_eq!(f1, f2);

    assert!(!f1.is_empty());
    for (k, f) in f1.iter().enumerate() {
        assert_eq!(f.stage, PnrStage::Routing);
        assert_eq!(f.step, 7 + k as u32);
        assert_eq!(f.placement, placement);
        let routing = f.routing.as_ref().unwrap();
        assert_eq!(routing.total_nets, 5);
        assert_eq!(routing.cong_tile, 4);
        assert_eq!(routing.cong_cols, 9);
        assert_eq!(routing.cong_rows, 6);
    }
    let counts: Vec<usize> = f1
        .iter()
        .map(|f| f.routing.as_ref().unwrap().routed_nets)
        .collect();
    assert!(counts.windows(2).all(|w| w[0] < w[1]));
    assert_eq!(f1.last().unwrap().routing.as_ref(), Some(&r1));
}

#[test]
fn congestion_counts_every_routed_node() {
    let (nl, fp, placement) = crossing_design();
    let (r, _) = route(&nl, &fp, &placement);
    let mut nodes: HashSet<Node> = HashSet::new();
    for s in &r.segments {
        let (dx, dy) = ((s.x1 - s.x0).signum(), (s.y1 - s.y0).signum());
        for k in 0..=(s.x1 - s.x0).abs() + (s.y1 - s.y0).abs() {
            nodes.insert((s.x0 + dx * k, s.y0 + dy * k, s.layer));
        }
    }
    for v in &r.vias {
        nodes.insert((v.x, v.y, v.lower_layer));
        nodes.insert((v.x, v.y, v.lower_layer + 1));
    }
    let mut expected = vec![0u16; r.cong_cols * r.cong_rows];
    for (x, y, _) in nodes {
        expected[(y / 4) as usize * r.cong_cols + (x / 4) as usize] += 1;
    }
    assert_eq!(r.congestion, expected);
}

#[test]
fn empty_netlist_routes_nothing() {
    let nl = netlist(Vec::new(), Vec::new(), Vec::new());
    let fp = floorplan(12, 8, Vec::new());
    let placement = Placement {
        cell_pos: Vec::new(),
        hpwl: 0.0,
    };
    let (r, frames) = route(&nl, &fp, &placement);
    assert_eq!((r.routed_nets, r.total_nets), (0, 0));
    assert!(r.segments.is_empty() && r.vias.is_empty() && r.unrouted_nets.is_empty());
    assert!(frames.is_empty());
}

/// Placement, routing and `Done` number their frames without a gap, also
/// when there is nothing to route.
#[test]
fn done_follows_the_last_frame_step() {
    for with_nets in [true, false] {
        let (mut nl, ..) = crossing_design();
        if !with_nets {
            nl.nets.clear();
        }
        let fp = build_floorplan(&nl, 0.6);
        let mut frames = Vec::new();
        let done = run_steps(&nl, &fp, PnrConfig::default(), |f| frames.push(f));
        assert_eq!(frames.last(), Some(&done));
        assert_eq!(done.stage, PnrStage::Done);
        let routing = frames
            .iter()
            .filter(|f| f.stage == PnrStage::Routing)
            .count();
        assert_eq!(routing > 0, with_nets);
        let placed = frames.len() - routing - 1;
        let steps: Vec<u32> = frames[placed - 1..].iter().map(|f| f.step).collect();
        let first = steps[0];
        assert_eq!(
            steps,
            (first..first + steps.len() as u32).collect::<Vec<_>>()
        );
    }
}

#[test]
fn cancelling_during_routing_returns_none_without_done() {
    let (nl, ..) = crossing_design();
    let fp = build_floorplan(&nl, 0.6);
    let cancel = AtomicBool::new(false);
    let mut stages = Vec::new();
    let done = run_steps_cancelable(&nl, &fp, PnrConfig::default(), &cancel, |f| {
        stages.push(f.stage);
        cancel.store(f.stage == PnrStage::Routing, Ordering::Relaxed);
    });
    assert_eq!(done, None);
    assert_eq!(stages.last(), Some(&PnrStage::Routing));
    assert_eq!(
        stages.iter().filter(|&&s| s == PnrStage::Routing).count(),
        1
    );
}

/// Nets routing has not connected keep their flylines next to the metal, in
/// every `Routing` frame and in the kept best pass.
#[test]
fn unrouted_nets_draw_flylines_next_to_the_metal() {
    let (nl, fp, placement) = random_pins(16, 16, 10, 30);
    let (r, frames) = route(&nl, &fp, &placement);
    assert!(!r.unrouted_nets.is_empty());
    for routing in frames.into_iter().filter_map(|f| f.routing).chain([r]) {
        let scene = frame_to_scene(&nl, &fp, &frame(&placement, Some(routing.clone())));
        let m1 = items(&scene, LayerId::METAL1);
        let flylines: usize = (routing.unrouted_nets.iter())
            .map(|&n| nl.nets[n].terminals.len() - 1)
            .sum();
        let metal = routing.segments.iter().filter(|s| s.layer == 0).count();
        assert_eq!(m1.len(), metal + flylines);
        for &n in &routing.unrouted_nets {
            assert!(
                m1.iter()
                    .any(|i| i.design_ref == Some(nl.nets[n].design_ref))
            );
        }
    }
}

/// A tile's heat is its share of the nodes it holds on the three layers; the
/// tiles on the far edges hold only the grid nodes inside the die.
#[test]
fn congestion_heat_is_the_share_of_tile_capacity() {
    // 13 x 9 grid nodes: 4 x 3 tiles, the last column and row one node wide.
    let fp = floorplan(12, 8, Vec::new());
    let mut congestion = vec![0; 12];
    (congestion[0], congestion[1], congestion[11]) = (1, 24, 3);
    let routing = RoutingResult {
        segments: Vec::new(),
        vias: Vec::new(),
        routed_nets: 0,
        total_nets: 0,
        wirelength: 0,
        congestion,
        cong_cols: 4,
        cong_rows: 3,
        cong_tile: 4,
        unrouted_nets: Vec::new(),
    };
    let placement = Placement {
        cell_pos: Vec::new(),
        hpwl: 0.0,
    };
    let nl = netlist(Vec::new(), Vec::new(), Vec::new());
    let scene = frame_to_scene(&nl, &fp, &frame(&placement, Some(routing)));
    let tiles: Vec<_> = items(&scene, LayerId::CONGESTION)
        .iter()
        .map(|i| match i.primitive {
            Primitive::Rect {
                min, max, stroke, ..
            } => ((min.x, min.y, max.x, max.y), (stroke.r, stroke.g, stroke.b)),
            _ => panic!("congestion tile is not a Rect"),
        })
        .collect();
    assert_eq!(
        tiles,
        [
            ((-0.5, -0.5, 3.5, 3.5), (10, 255, 0)),
            ((3.5, -0.5, 7.5, 3.5), (255, 255, 0)),
            ((11.5, 7.5, 12.5, 8.5), (255, 0, 0)),
        ]
    );
}

/// A black box's inout pins: one per net, on the output (bottom) and input
/// (top) edges in turn.
#[test]
fn black_box_inouts_get_one_pin_per_net_on_alternating_edges() {
    let json = r#"{"modules": {"top": {
        "ports": {
            "a": {"direction": "input", "bits": [2]},
            "b": {"direction": "input", "bits": [3]},
            "y": {"direction": "output", "bits": [4]}
        },
        "cells": {"u": {"type": "ext", "connections": {"A": [2], "B": [3], "C": [2], "D": [4]}}}
    }}}"#;
    let path = std::env::temp_dir().join(format!("sililand-pnr-bb-{}.json", std::process::id()));
    fs::write(&path, json).unwrap();
    let design = parse_yosys_json(&path, None).unwrap();
    fs::remove_file(&path).unwrap();
    let nl = from_module(&design, ModuleId(0));
    let names: Vec<&str> = nl.nets.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(names, ["a", "b", "y"]);
    let pins: Vec<Vec<(i32, i32)>> = (nl.nets.iter())
        .map(|n| {
            (n.terminals.iter())
                .filter_map(|t| match *t {
                    Terminal::CellPin {
                        offset_x, offset_y, ..
                    } => Some((offset_x, offset_y)),
                    Terminal::IoPin { .. } => None,
                })
                .collect()
        })
        .collect();
    let w = nl.cells[0].width;
    assert_eq!(pins, [vec![(w - 1, 4)], vec![(1, 0)], vec![(w - 3, 4)]]);
}

/// 5% padding on each side of a 0.5 µm cell; only an empty axis falls back
/// to 4 units; fit and zoom stop at the same limit.
#[test]
fn fit_to_pads_sub_micron_bounds_in_proportion() {
    let mut camera = Camera::default();
    camera.fit_to(Aabb::new(0.0, 0.0, 0.5, 0.5), 100.0, 40.0);
    assert!((camera.zoom - 40.0 / 0.55).abs() < 1e-9, "{}", camera.zoom);
    let (sx, sy) = camera.world_to_screen(Point::new(0.25, 0.25));
    assert!((sx - 50.0).abs() < 1e-9 && (sy - 20.0).abs() < 1e-9);

    camera.fit_to(Aabb::new(0.0, 3.0, 10.0, 3.0), 100.0, 40.0);
    assert!((camera.zoom - 100.0 / 11.0).abs() < 1e-9, "{}", camera.zoom);

    camera.fit_to(Aabb::new(0.0, 0.0, 1e-6, 1e-6), 100.0, 40.0);
    let limit = camera.zoom;
    assert!(limit.is_finite() && limit > 40.0 / 0.55);
    camera.zoom_at(10.0, 50.0, 20.0);
    assert_eq!(camera.zoom, limit);
}

fn frame(placement: &Placement, routing: Option<RoutingResult>) -> PnrFrame {
    PnrFrame {
        stage: if routing.is_some() {
            PnrStage::Done
        } else {
            PnrStage::Placing
        },
        step: 3,
        temperature: 0.0,
        placement: placement.clone(),
        routing,
    }
}

fn items(scene: &Scene, layer: LayerId) -> Vec<&sililand::scene::SceneItem> {
    scene.items.iter().filter(|i| i.layer == layer).collect()
}

#[test]
fn placing_frame_draws_die_cells_flylines_and_pins() {
    let (nl, fp, placement) = crossing_design();
    let scene = frame_to_scene(&nl, &fp, &frame(&placement, None));
    assert_eq!(scene.layers, sililand::scene::Layer::default_pnr_layers());

    let die = items(&scene, LayerId::DIE);
    assert!(
        die.iter()
            .all(|i| matches!(i.primitive, Primitive::Polyline { .. }))
    );
    let Primitive::Polyline { points, .. } = &die[0].primitive else {
        unreachable!()
    };
    let outline: Vec<(f64, f64)> = points.iter().map(|p| (p.x, p.y)).collect();
    assert_eq!(
        outline,
        vec![
            (0.0, 0.0),
            (32.0, 0.0),
            (32.0, 20.0),
            (0.0, 20.0),
            (0.0, 0.0)
        ]
    );

    let cells = items(&scene, LayerId::STD_CELLS);
    assert_eq!(cells.len(), 4);
    for (k, item) in cells.iter().enumerate() {
        assert_eq!(item.design_ref, Some(nl.cells[k].design_ref));
        let Primitive::Rect {
            min,
            max,
            fill,
            double_border,
            ..
        } = &item.primitive
        else {
            panic!("cell {k} is not a Rect");
        };
        let (x, y) = placement.cell_pos[k];
        assert_eq!((min.x, min.y), (f64::from(x), f64::from(y)));
        assert_eq!(
            (max.x, max.y),
            (f64::from(x + nl.cells[k].width), f64::from(y + 4))
        );
        assert_eq!(*fill, Some(nl.cells[k].color));
        assert_eq!(*double_border, k == 0);
    }

    let flylines = items(&scene, LayerId::METAL1);
    assert_eq!(flylines.len(), 1 + 1 + 4 + 1 + 2);
    assert!(
        flylines
            .iter()
            .all(|i| matches!(i.design_ref, Some(DesignRef::Net(..))))
    );
    assert!(
        flylines
            .iter()
            .any(|i| matches!(i.primitive, Primitive::Polyline { is_bus: true, .. }))
    );
    assert!(items(&scene, LayerId::CONGESTION).is_empty());
    assert!(items(&scene, LayerId::VIAS).is_empty());

    let pins = items(&scene, LayerId::PINS);
    assert_eq!(pins.len(), 7);
    for (k, item) in pins.iter().enumerate() {
        assert_eq!(item.design_ref, Some(nl.pins[k].design_ref));
        let Primitive::Marker { kind, .. } = item.primitive else {
            panic!("pin {k} is not a Marker");
        };
        let expected = match nl.pins[k].dir {
            PortDir::Input => MarkerKind::PortIn,
            PortDir::Output => MarkerKind::PortOut,
            PortDir::InOut => MarkerKind::PortInOut,
        };
        assert_eq!(kind, expected);
    }

    let labels: Vec<&str> = items(&scene, LayerId::PNR_LABELS)
        .iter()
        .filter_map(|i| match &i.primitive {
            Primitive::Label { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    for text in ["u_drv", "BLOCK", "u_l0", "AND2", "a_in", "e_out"] {
        assert!(labels.contains(&text), "missing label {text}");
    }
}

#[test]
fn routed_frame_draws_metal_vias_and_congestion() {
    let (nl, fp, placement) = crossing_design();
    let (r, _) = route(&nl, &fp, &placement);
    let scene = frame_to_scene(&nl, &fp, &frame(&placement, Some(r.clone())));

    let metal: Vec<_> = scene
        .items
        .iter()
        .filter(|i| [LayerId::METAL1, LayerId::METAL2, LayerId::METAL3].contains(&i.layer))
        .collect();
    assert_eq!(metal.len(), r.segments.len());
    for (item, s) in metal.iter().zip(&r.segments) {
        assert_eq!(item.design_ref, Some(nl.nets[s.net].design_ref));
        let expected = [LayerId::METAL1, LayerId::METAL2, LayerId::METAL3][s.layer as usize];
        assert_eq!(item.layer, expected);
    }

    let vias = items(&scene, LayerId::VIAS);
    assert_eq!(vias.len(), r.vias.len());
    for (item, v) in vias.iter().zip(&r.vias) {
        assert_eq!(item.design_ref, Some(nl.nets[v.net].design_ref));
        assert!(matches!(
            item.primitive,
            Primitive::Marker {
                kind: MarkerKind::Via,
                ..
            }
        ));
    }

    let tiles = items(&scene, LayerId::CONGESTION);
    assert_eq!(tiles.len(), r.congestion.iter().filter(|&&c| c > 0).count());
    for t in &tiles {
        assert_eq!(t.design_ref, None);
        assert!(matches!(
            t.primitive,
            Primitive::Rect {
                fill: Some(Rgba { a: 110, .. }),
                ..
            }
        ));
    }
    assert!(!scene.layer_visible(LayerId::CONGESTION));
}

#[test]
fn plotter_svg_keeps_metal_over_cells_intact() {
    // One net runs straight along y = 10 over the block between x = 10 and 18.
    let pins = vec![
        pin(0, "a", PortDir::Input),
        pin(1, "y", PortDir::Output),
        pin(2, "b", PortDir::Input),
        pin(3, "z", PortDir::Output),
    ];
    let fp = floorplan(30, 20, vec![(0, 10), (30, 10), (14, 0), (14, 20)]);
    let nl = netlist(
        vec![cell(0, "u_blk", CellKind::Block, 8)],
        pins,
        vec![
            net(0, false, vec![io(0), io(1)]),
            net(1, true, vec![io(2), io(3)]),
        ],
    );
    let placement = Placement {
        cell_pos: vec![(10, 8)],
        hpwl: 0.0,
    };
    let (r, _) = route(&nl, &fp, &placement);
    assert_eq!(r.routed_nets, 2);
    let scene = frame_to_scene(&nl, &fp, &frame(&placement, Some(r.clone())));
    let svg = export_svg(&scene, SvgTheme::Plotter);

    let px = |x: i32, y: i32| {
        format!(
            "{:.1},{:.1}",
            (f64::from(x) + 0.5) * 10.0,
            (f64::from(y) + 0.5) * 20.0
        )
    };
    for s in &r.segments {
        let points = format!(
            r#"<polyline points="{} {}""#,
            px(s.x0, s.y0),
            px(s.x1, s.y1)
        );
        assert!(
            svg.contains(&points),
            "segment {s:?} cut or missing in plotter SVG"
        );
    }
    let over_cell = |s: &&sililand::pnr::RouteSegment| {
        let (x0, x1) = (s.x0.min(s.x1), s.x0.max(s.x1));
        let (y0, y1) = (s.y0.min(s.y1), s.y0.max(s.y1));
        x0 < 18 && x1 > 10 && y0 < 12 && y1 > 8
    };
    assert!(
        r.segments.iter().filter(over_cell).count() >= 2,
        "both nets should cross the block: {:?}",
        r.segments
    );
}
