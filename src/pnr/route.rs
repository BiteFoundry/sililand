//! 3-layer Manhattan A* maze router with rip-up and reroute.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::pnr::{
    Floorplan, Placement, PnrFrame, PnrNetlist, PnrStage, RouteSegment, RoutingResult, ViaPoint,
    net_hpwl, terminal_pos,
};

const LAYERS: usize = 3;
/// Cost of one horizontal / vertical step on each layer: M1 prefers
/// horizontal, M2 vertical, M3 is an even-cost detour layer.
const H_COST: [u32; LAYERS] = [1, 4, 2];
const V_COST: [u32; LAYERS] = [4, 1, 2];
const VIA_COST: u32 = 6;
const CONG_TILE: i32 = 4;
/// Rip-up and reroute passes after the first routing pass; routing stops
/// early once every net is connected.
const REROUTE_PASSES: usize = 30;
/// Passes in a row that fail more nets than the best pass so far before
/// rip-up and reroute stops and keeps the routing of that best pass.
const STALL_PASSES: usize = 3;
/// History cost added to a contested node each time it blocks a net.
const HISTORY_STEP: u32 = 4;
/// Extra cost of crossing another net's node when looking for blockers.
const CROSS_COST: u32 = 20;
/// After this many A* pops a search that may not cross other nets also
/// grows a plain BFS from the net's tree, one node every `BFS_EVERY` pops;
/// a BFS that runs out without meeting the start proves there is no path.
const BFS_AFTER: u32 = 4_096;
const BFS_EVERY: u32 = 8;
/// A* pops between checks of the cancel flag.
const CANCEL_EVERY: u32 = 4_096;
/// Nets with at least this many terminal sites join each one to the tree
/// in Prim order, nearest first; smaller nets keep their terminal order.
const PRIM_MIN_PINS: usize = 5;
/// `owner` and `pin` of a node no net holds.
const UNOWNED: u32 = u32::MAX;

/// One routed net: its grid nodes and, merged once when it is committed,
/// its metal and vias.
struct NetRoute {
    nodes: Vec<usize>,
    horiz: Vec<RouteSegment>,
    vert: Vec<RouteSegment>,
    vias: Vec<ViaPoint>,
    wirelength: u32,
}

struct Router<'a> {
    w: i32,
    h: i32,
    /// Nodes on one layer; node `i` is on layer `i / plane`.
    plane: usize,
    /// Net whose wire occupies each `(x, y, layer)` node.
    owner: Vec<u32>,
    /// Layer-0 pin sites reserved for the net that owns the terminal.
    pin: Vec<u32>,
    history: Vec<u32>,
    routes: Vec<Option<NetRoute>>,
    /// Routed nodes per congestion tile, routed nets and their unit edges.
    congestion: Vec<u16>,
    cong_cols: usize,
    routed: usize,
    wirelength: u32,
    /// Search state kept between searches: `dist` and `prev` hold for a
    /// node only while its `stamp` is the current `generation`, and `seen`
    /// marks the nodes the BFS reached the same way.
    dist: Vec<u32>,
    prev: Vec<u32>,
    stamp: Vec<u32>,
    seen: Vec<u32>,
    generation: u32,
    heap: BinaryHeap<Reverse<(u32, u32, u32, u32)>>,
    queue: VecDeque<u32>,
    cancel: &'a AtomicBool,
    cancelled: bool,
}

/// Routes every net of `netlist` on a 3-layer grid spanning the die, emitting
/// `Routing` frames as nets complete. Nets that cannot be fully connected
/// after rip-up and reroute are left unrouted and not counted in `routed_nets`.
pub fn run_routing(
    netlist: &PnrNetlist,
    fp: &Floorplan,
    placement: &Placement,
    start_step: u32,
    emit: &mut impl FnMut(PnrFrame),
) -> RoutingResult {
    let never = AtomicBool::new(false);
    run_routing_cancelable(netlist, fp, placement, start_step, &never, emit)
        .expect("never cancelled")
        .0
}

/// [`run_routing`] that also returns the step after its last `Routing` frame,
/// or `None` once `cancel` is set, checked before each net and every
/// [`CANCEL_EVERY`] A* pops.
pub(crate) fn run_routing_cancelable(
    netlist: &PnrNetlist,
    fp: &Floorplan,
    placement: &Placement,
    start_step: u32,
    cancel: &AtomicBool,
    emit: &mut impl FnMut(PnrFrame),
) -> Option<(RoutingResult, u32)> {
    let nets = &netlist.nets;
    let (w, h) = (fp.die_w + 1, fp.die_h + 1);
    let plane = usize::try_from(w)
        .ok()
        .zip(usize::try_from(h).ok())
        .and_then(|(w, h)| w.checked_mul(h))
        .expect("die grid size fits usize");
    let size = plane.checked_mul(LAYERS).expect("die grid size fits usize");
    let cong_cols = (w as usize).div_ceil(CONG_TILE as usize);
    let cong_rows = (h as usize).div_ceil(CONG_TILE as usize);
    let mut router = Router {
        w,
        h,
        plane,
        owner: vec![UNOWNED; size],
        pin: vec![UNOWNED; plane],
        history: vec![0; size],
        routes: nets.iter().map(|_| None).collect(),
        congestion: vec![0; cong_cols * cong_rows],
        cong_cols,
        routed: 0,
        wirelength: 0,
        dist: vec![0; size],
        prev: vec![0; size],
        stamp: vec![0; size],
        seen: vec![0; size],
        generation: 0,
        heap: BinaryHeap::new(),
        queue: VecDeque::new(),
        cancel,
        cancelled: false,
    };
    let terms: Vec<Vec<(i32, i32)>> = nets
        .iter()
        .map(|net| {
            let mut pts = Vec::new();
            for &t in &net.terminals {
                let p = terminal_pos(t, fp, placement);
                if !pts.contains(&p) {
                    pts.push(p);
                }
            }
            pts
        })
        .collect();
    for (n, pts) in terms.iter().enumerate() {
        for &(x, y) in pts {
            let i = router.idx(x, y, 0);
            if router.pin[i] == UNOWNED {
                router.pin[i] = n as u32;
            }
        }
    }

    let hpwl: Vec<f64> = nets.iter().map(|n| net_hpwl(n, fp, placement)).collect();
    let mut order: Vec<usize> = (0..nets.len()).collect();
    order.sort_by(|&a, &b| {
        hpwl[a]
            .total_cmp(&hpwl[b])
            .then(nets[a].original_net.cmp(&nets[b].original_net))
            .then(a.cmp(&b))
    });

    let every = nets.len().div_ceil(20).max(1);
    let (mut shown, mut frames) = (0, 0);
    // The routing after the pass that failed the fewest nets, taken before its rip-up.
    let (mut best, mut best_failed, mut worse, mut last_failed) = (None, usize::MAX, 0, 0);
    for pass in 0..=REROUTE_PASSES {
        let (mut failed, mut contested) = (Vec::new(), Vec::new());
        for &n in &order {
            if router.routes[n].is_some() {
                continue;
            }
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let routed = router.route_net(n, &terms[n]);
            if router.cancelled {
                return None;
            }
            if let Err(nodes) = routed {
                failed.push(n);
                contested.extend(nodes);
                continue;
            }
            if router.routed >= shown + every || router.routed == nets.len() {
                shown = router.routed;
                emit(PnrFrame {
                    stage: PnrStage::Routing,
                    step: start_step + frames,
                    temperature: 0.0,
                    placement: placement.clone(),
                    routing: Some(router.result(cong_rows)),
                });
                frames += 1;
            }
        }
        last_failed = failed.len();
        if failed.is_empty() || pass == REROUTE_PASSES {
            break;
        }
        if failed.len() < best_failed {
            (best, best_failed, worse) = (Some(router.result(cong_rows)), failed.len(), 0);
        } else if failed.len() == best_failed {
            worse = 0;
        } else {
            worse += 1;
            if worse == STALL_PASSES {
                break;
            }
        }
        let mut ripped = 0;
        for i in contested {
            router.history[i] += HISTORY_STEP;
            let v = router.owner[i];
            if v != UNOWNED && router.rip_up(v as usize) {
                ripped += 1;
            }
        }
        // Without a ripped net the next pass would meet the same walls.
        if ripped == 0 {
            break;
        }
        order.retain(|n| !failed.contains(n));
        order.splice(0..0, failed);
    }
    let result = best
        .filter(|_| best_failed < last_failed)
        .unwrap_or_else(|| router.result(cong_rows));
    Some((result, start_step + frames))
}

/// The order in which a net joins its terminal sites: the first seeds the
/// tree, and each later one is paired with the site it is joined toward.
/// Small nets keep their order; larger ones follow Prim's tree, taking the
/// unjoined site nearest any joined one (ties by lower site, then lower
/// joined site).
fn join_order(terms: &[(i32, i32)]) -> Vec<(usize, Option<usize>)> {
    let k = terms.len();
    if k < PRIM_MIN_PINS {
        return (0..k).map(|v| (v, None)).collect();
    }
    let d = |a: usize, b: usize| (terms[a].0 - terms[b].0).abs() + (terms[a].1 - terms[b].1).abs();
    // Nearest joined site of every unjoined one, as (distance, site).
    let mut near: Vec<Option<(i32, usize)>> = (0..k).map(|v| Some((d(v, 0), 0))).collect();
    near[0] = None;
    let mut order = vec![(0, None)];
    while let Some((_, v, u)) = (0..k)
        .filter_map(|v| near[v].map(|(dist, u)| (dist, v, u)))
        .min()
    {
        order.push((v, Some(u)));
        near[v] = None;
        for (x, slot) in near.iter_mut().enumerate() {
            if let Some(best) = slot
                && (d(x, v), v) < *best
            {
                *best = (d(x, v), v);
            }
        }
    }
    order
}

impl Router<'_> {
    fn idx(&self, x: i32, y: i32, layer: usize) -> usize {
        (layer * self.h as usize + y as usize) * self.w as usize + x as usize
    }

    fn coords(&self, i: usize) -> (i32, i32, usize) {
        let r = i % self.plane;
        let w = self.w as usize;
        ((r % w) as i32, (r / w) as i32, i / self.plane)
    }

    /// Connects every terminal of `net` into one tree: the first terminal
    /// seeds the tree and each later one is joined to it by A* in
    /// [`join_order`]. Commits the tree when all terminals connect;
    /// otherwise releases it and returns the other nets' nodes on the
    /// cheapest path that would have connected it.
    fn route_net(&mut self, net: usize, terms: &[(i32, i32)]) -> Result<(), Vec<usize>> {
        let me = net as u32;
        let (mut nodes, mut edges) = (Vec::new(), Vec::new());
        let mut bbox: Option<(i32, i32, i32, i32)> = None;
        let mut failure = None;
        for (v, toward) in join_order(terms) {
            let (x, y) = terms[v];
            let start = self.idx(x, y, 0);
            // Only a net sharing this pin site holds it; ripping wires cannot free it.
            if self.pin[start] != me {
                failure = Some(Vec::new());
                break;
            }
            let toward = toward.map(|u| terms[u]);
            let path = match bbox {
                None => vec![start],
                Some(b) => match self.search(me, start, nodes[0], toward, b, false) {
                    Some(path) => path,
                    None if self.cancelled => {
                        failure = Some(Vec::new());
                        break;
                    }
                    None => {
                        let through = self
                            .search(me, start, nodes[0], toward, b, true)
                            .unwrap_or_default();
                        let others = |&i: &usize| self.owner[i] != UNOWNED && self.owner[i] != me;
                        failure = Some(through.into_iter().filter(others).collect());
                        break;
                    }
                },
            };
            for &i in &path {
                if self.owner[i] != me {
                    self.owner[i] = me;
                    nodes.push(i);
                    let (x, y, _) = self.coords(i);
                    bbox = Some(bbox.map_or((x, y, x, y), |(x0, y0, x1, y1)| {
                        (x0.min(x), y0.min(y), x1.max(x), y1.max(y))
                    }));
                }
            }
            edges.extend(path.windows(2).map(|e| (e[0], e[1])));
        }
        if let Some(contested) = failure {
            for &i in &nodes {
                self.owner[i] = UNOWNED;
            }
            return Err(contested);
        }
        self.commit(net, nodes, &edges);
        Ok(())
    }

    /// Stores the routed tree of `net` with its merged segments and vias
    /// and adds it to the congestion and wirelength totals.
    fn commit(&mut self, net: usize, nodes: Vec<usize>, edges: &[(usize, usize)]) {
        // Unit edges keyed (net, layer, line, start) so collinear steps sort together.
        let (mut horiz, mut vert, mut vias) = (Vec::new(), Vec::new(), Vec::new());
        for &(a, b) in edges {
            let ((ax, ay, al), (bx, by, bl)) = (self.coords(a), self.coords(b));
            if al != bl {
                vias.push((al.min(bl) as u8, ax, ay));
            } else if ay == by {
                horiz.push((net, al as u8, ay, ax.min(bx)));
            } else {
                vert.push((net, al as u8, ax, ay.min(by)));
            }
        }
        let (mut h_segs, mut v_segs) = (Vec::new(), Vec::new());
        let wirelength = merge(&mut horiz, &mut h_segs, |net, layer, y, x0, x1| {
            RouteSegment {
                net,
                layer,
                x0,
                y0: y,
                x1,
                y1: y,
            }
        }) + merge(&mut vert, &mut v_segs, |net, layer, x, y0, y1| {
            RouteSegment {
                net,
                layer,
                x0: x,
                y0,
                x1: x,
                y1,
            }
        });
        vias.sort_unstable();
        vias.dedup();
        for &i in &nodes {
            let tile = self.tile(i);
            self.congestion[tile] += 1;
        }
        self.routed += 1;
        self.wirelength += wirelength;
        self.routes[net] = Some(NetRoute {
            nodes,
            horiz: h_segs,
            vert: v_segs,
            vias: vias
                .into_iter()
                .map(|(lower_layer, x, y)| ViaPoint {
                    net,
                    lower_layer,
                    x,
                    y,
                })
                .collect(),
            wirelength,
        });
    }

    /// Releases the routed tree of `net`, if any; true when there was one.
    fn rip_up(&mut self, net: usize) -> bool {
        let Some(route) = self.routes[net].take() else {
            return false;
        };
        for &i in &route.nodes {
            self.owner[i] = UNOWNED;
            let tile = self.tile(i);
            self.congestion[tile] -= 1;
        }
        self.routed -= 1;
        self.wirelength -= route.wirelength;
        true
    }

    fn tile(&self, i: usize) -> usize {
        let (x, y, _) = self.coords(i);
        (y / CONG_TILE) as usize * self.cong_cols + (x / CONG_TILE) as usize
    }

    /// A* from `start` to the nearest node already owned by `net`, whose
    /// nodes lie inside `bbox` and include `tree`; among equally good
    /// nodes it first expands those nearest `toward`. Returns the path from
    /// that node back to `start`. With `cross`, other nets' wires (not pin
    /// sites) are passable at `CROSS_COST` each, to find which nets are in
    /// the way. Sets `cancelled` and returns `None` once `cancel` is set.
    fn search(
        &mut self,
        net: u32,
        start: usize,
        tree: usize,
        toward: Option<(i32, i32)>,
        (bx0, by0, bx1, by1): (i32, i32, i32, i32),
        cross: bool,
    ) -> Option<Vec<usize>> {
        // Manhattan distance to the box, and to `toward` for ties.
        let heuristic = |x: i32, y: i32| {
            ((bx0 - x).max(0) + (x - bx1).max(0) + (by0 - y).max(0) + (y - by1).max(0)) as u32
        };
        let tie =
            |x: i32, y: i32| toward.map_or(0, |(ux, uy)| ((x - ux).abs() + (y - uy).abs()) as u32);
        self.generation = self.generation.wrapping_add(1);
        if self.generation == 0 {
            self.stamp.fill(0);
            self.seen.fill(0);
            self.generation = 1;
        }
        let generation = self.generation;
        self.heap.clear();
        self.stamp[start] = generation;
        self.dist[start] = 0;
        let (sx, sy, _) = self.coords(start);
        let h = heuristic(sx, sy);
        self.heap.push(Reverse((h, h, tie(sx, sy), start as u32)));
        let (mut pops, mut bfs) = (0, !cross);
        while let Some(Reverse((f, hv, _, i))) = self.heap.pop() {
            pops += 1;
            if pops % CANCEL_EVERY == 0 && self.cancel.load(Ordering::Relaxed) {
                self.cancelled = true;
                return None;
            }
            // The BFS from the tree passes where this search does; if it
            // runs out before meeting `start`, the A* would too, only later.
            if bfs && pops >= BFS_AFTER && pops % BFS_EVERY == 0 {
                if pops == BFS_AFTER {
                    self.queue.clear();
                    self.queue.push_back(tree as u32);
                    self.seen[tree] = generation;
                }
                let b = self.queue.pop_front()? as usize;
                let (bx, by, bl) = self.coords(b);
                let (next, len) = self.neighbors(b, bx, by, bl);
                for &(j, _, _, _) in &next[..len] {
                    let free = |o: u32| o == UNOWNED || o == net;
                    if self.seen[j] != generation
                        && (j >= self.plane || free(self.pin[j]))
                        && free(self.owner[j])
                    {
                        bfs &= j != start;
                        self.seen[j] = generation;
                        self.queue.push_back(j as u32);
                    }
                }
            }
            let (i, g) = (i as usize, f - hv);
            if g > self.dist[i] {
                continue;
            }
            if self.owner[i] == net {
                let mut path = vec![i];
                while let Some(&last) = path.last()
                    && last != start
                {
                    path.push(self.prev[last] as usize);
                }
                return Some(path);
            }
            let (x, y, l) = self.coords(i);
            let (next, len) = self.neighbors(i, x, y, l);
            for &(j, cost, nx, ny) in &next[..len] {
                let other = self.owner[j] != UNOWNED && self.owner[j] != net;
                let pin = j < self.plane && self.pin[j] != UNOWNED && self.pin[j] != net;
                if pin || (other && !cross) {
                    continue;
                }
                let ng = g + cost + self.history[j] + if other { CROSS_COST } else { 0 };
                if self.stamp[j] != generation || ng < self.dist[j] {
                    self.stamp[j] = generation;
                    self.dist[j] = ng;
                    self.prev[j] = i as u32;
                    let hj = heuristic(nx, ny);
                    self.heap
                        .push(Reverse((ng + hj, hj, tie(nx, ny), j as u32)));
                }
            }
        }
        None
    }

    /// The nodes one grid step or one via from node `i` at `(x, y, l)`, each
    /// as `(node, step cost, x, y)`, and how many there are.
    fn neighbors(
        &self,
        i: usize,
        x: i32,
        y: i32,
        l: usize,
    ) -> ([(usize, u32, i32, i32); 6], usize) {
        let w = self.w as usize;
        let mut out = [(0, 0, 0, 0); 6];
        let mut len = 0;
        let mut add = |n| {
            out[len] = n;
            len += 1;
        };
        if x > 0 {
            add((i - 1, H_COST[l], x - 1, y));
        }
        if x + 1 < self.w {
            add((i + 1, H_COST[l], x + 1, y));
        }
        if y > 0 {
            add((i - w, V_COST[l], x, y - 1));
        }
        if y + 1 < self.h {
            add((i + w, V_COST[l], x, y + 1));
        }
        if l > 0 {
            add((i - self.plane, VIA_COST, x, y));
        }
        if l + 1 < LAYERS {
            add((i + self.plane, VIA_COST, x, y));
        }
        (out, len)
    }

    /// Snapshot of the routed nets: merged segments, vias and congestion.
    fn result(&self, cong_rows: usize) -> RoutingResult {
        let routes = || self.routes.iter().flatten();
        RoutingResult {
            segments: routes()
                .flat_map(|r| &r.horiz)
                .chain(routes().flat_map(|r| &r.vert))
                .copied()
                .collect(),
            vias: routes().flat_map(|r| &r.vias).copied().collect(),
            routed_nets: self.routed,
            total_nets: self.routes.len(),
            wirelength: self.wirelength,
            congestion: self.congestion.clone(),
            cong_cols: self.cong_cols,
            cong_rows,
            cong_tile: CONG_TILE,
            unrouted_nets: (0..self.routes.len())
                .filter(|&n| self.routes[n].is_none())
                .collect(),
        }
    }
}

/// Merges unit edges `(net, layer, line, start)` into maximal collinear runs,
/// built into segments by `seg(net, layer, line, from, to)`. Returns the
/// number of unit edges.
fn merge(
    edges: &mut Vec<(usize, u8, i32, i32)>,
    out: &mut Vec<RouteSegment>,
    seg: impl Fn(usize, u8, i32, i32, i32) -> RouteSegment,
) -> u32 {
    edges.sort_unstable();
    edges.dedup();
    let mut run: Option<(usize, u8, i32, i32, i32)> = None;
    for &(n, l, line, s) in edges.iter() {
        match &mut run {
            Some((rn, rl, rline, _, end)) if (*rn, *rl, *rline, *end) == (n, l, line, s) => {
                *end = s + 1;
            }
            _ => {
                if let Some((rn, rl, rline, a, b)) = run {
                    out.push(seg(rn, rl, rline, a, b));
                }
                run = Some((n, l, line, s, s + 1));
            }
        }
    }
    if let Some((rn, rl, rline, a, b)) = run {
        out.push(seg(rn, rl, rline, a, b));
    }
    edges.len() as u32
}
