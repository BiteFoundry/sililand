//! 3-layer Manhattan A* maze router with rip-up and reroute.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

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
/// History cost added to a contested node each time it blocks a net.
const HISTORY_STEP: u32 = 4;
/// Extra cost of crossing another net's node when looking for blockers.
const CROSS_COST: u32 = 20;

/// Grid nodes and unit edges (as node index pairs) of one routed net.
struct NetRoute {
    nodes: Vec<usize>,
    edges: Vec<(usize, usize)>,
}

struct Router {
    w: i32,
    h: i32,
    /// Net whose wire occupies each `(x, y, layer)` node.
    owner: Vec<Option<usize>>,
    /// Layer-0 pin sites reserved for the net that owns the terminal.
    pin: Vec<Option<usize>>,
    history: Vec<u32>,
    routes: Vec<Option<NetRoute>>,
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
    let nets = &netlist.nets;
    let (w, h) = (fp.die_w + 1, fp.die_h + 1);
    let size = (w * h) as usize * LAYERS;
    let mut router = Router {
        w,
        h,
        owner: vec![None; size],
        pin: vec![None; size],
        history: vec![0; size],
        routes: nets.iter().map(|_| None).collect(),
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
            router.pin[i].get_or_insert(n);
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
    let (mut routed, mut shown, mut frames) = (0, 0, 0);
    for pass in 0..=REROUTE_PASSES {
        let (mut failed, mut contested) = (Vec::new(), Vec::new());
        for &n in &order {
            if router.routes[n].is_some() {
                continue;
            }
            if let Err(nodes) = router.route_net(n, &terms[n]) {
                failed.push(n);
                contested.extend(nodes);
                continue;
            }
            routed += 1;
            if routed >= shown + every || routed == nets.len() {
                shown = routed;
                emit(PnrFrame {
                    stage: PnrStage::Routing,
                    step: start_step + frames,
                    temperature: 0.0,
                    placement: placement.clone(),
                    routing: Some(router.result()),
                });
                frames += 1;
            }
        }
        if failed.is_empty() || pass == REROUTE_PASSES {
            break;
        }
        for i in contested {
            router.history[i] += HISTORY_STEP;
            if let Some(v) = router.owner[i]
                && let Some(route) = router.routes[v].take()
            {
                for j in route.nodes {
                    router.owner[j] = None;
                }
                routed -= 1;
            }
        }
        order.retain(|n| !failed.contains(n));
        order.splice(0..0, failed);
    }
    router.result()
}

impl Router {
    fn idx(&self, x: i32, y: i32, layer: usize) -> usize {
        (layer * self.h as usize + y as usize) * self.w as usize + x as usize
    }

    fn coords(&self, i: usize) -> (i32, i32, usize) {
        let (w, plane) = (self.w as usize, (self.w * self.h) as usize);
        let r = i % plane;
        ((r % w) as i32, (r / w) as i32, i / plane)
    }

    /// Connects every terminal of `net` into one tree: the first terminal
    /// seeds the tree and each later one is joined to it by A*. Commits the
    /// tree when all terminals connect; otherwise releases it and returns the
    /// other nets' nodes on the cheapest path that would have connected it.
    fn route_net(&mut self, net: usize, terms: &[(i32, i32)]) -> Result<(), Vec<usize>> {
        let mut route = NetRoute {
            nodes: Vec::new(),
            edges: Vec::new(),
        };
        let mut bbox: Option<(i32, i32, i32, i32)> = None;
        let mut failure = None;
        for &(x, y) in terms {
            let start = self.idx(x, y, 0);
            // Only a net sharing this pin site holds it; ripping wires cannot free it.
            if self.pin[start] != Some(net) {
                failure = Some(Vec::new());
                break;
            }
            let path = match bbox {
                None => vec![start],
                Some(b) => match self.search(net, start, b, false) {
                    Some(path) => path,
                    None => {
                        let through = self.search(net, start, b, true).unwrap_or_default();
                        let others = |&i: &usize| self.owner[i].is_some_and(|o| o != net);
                        failure = Some(through.into_iter().filter(others).collect());
                        break;
                    }
                },
            };
            for &i in &path {
                if self.owner[i] != Some(net) {
                    self.owner[i] = Some(net);
                    route.nodes.push(i);
                    let (x, y, _) = self.coords(i);
                    bbox = Some(bbox.map_or((x, y, x, y), |(x0, y0, x1, y1)| {
                        (x0.min(x), y0.min(y), x1.max(x), y1.max(y))
                    }));
                }
            }
            route.edges.extend(path.windows(2).map(|e| (e[0], e[1])));
        }
        if let Some(contested) = failure {
            for &i in &route.nodes {
                self.owner[i] = None;
            }
            return Err(contested);
        }
        self.routes[net] = Some(route);
        Ok(())
    }

    /// A* from `start` to the nearest node already owned by `net`, whose
    /// nodes lie inside `bbox`. Returns the path from that node back to
    /// `start`. With `cross`, other nets' wires (not pin sites) are passable
    /// at `CROSS_COST` each, to find which nets are in the way.
    fn search(
        &self,
        net: usize,
        start: usize,
        (bx0, by0, bx1, by1): (i32, i32, i32, i32),
        cross: bool,
    ) -> Option<Vec<usize>> {
        let heuristic = |i: usize| {
            let (x, y, _) = self.coords(i);
            ((bx0 - x).max(0) + (x - bx1).max(0) + (by0 - y).max(0) + (y - by1).max(0)) as u32
        };
        let mut dist = vec![u32::MAX; self.owner.len()];
        let mut prev = vec![usize::MAX; self.owner.len()];
        let mut heap = BinaryHeap::new();
        dist[start] = 0;
        heap.push(Reverse((heuristic(start), heuristic(start), start)));
        while let Some(Reverse((f, hv, i))) = heap.pop() {
            let g = f - hv;
            if g > dist[i] {
                continue;
            }
            if self.owner[i] == Some(net) {
                let mut path = vec![i];
                while let Some(&last) = path.last()
                    && last != start
                {
                    path.push(prev[last]);
                }
                return Some(path);
            }
            let (x, y, l) = self.coords(i);
            let planar = [
                (x - 1, y, l, H_COST[l]),
                (x + 1, y, l, H_COST[l]),
                (x, y - 1, l, V_COST[l]),
                (x, y + 1, l, V_COST[l]),
            ];
            let vias = [
                (l > 0).then(|| (x, y, l - 1, VIA_COST)),
                (l + 1 < LAYERS).then(|| (x, y, l + 1, VIA_COST)),
            ];
            for (nx, ny, nl, cost) in planar.into_iter().chain(vias.into_iter().flatten()) {
                if nx < 0 || ny < 0 || nx >= self.w || ny >= self.h {
                    continue;
                }
                let j = self.idx(nx, ny, nl);
                let other = self.owner[j].is_some_and(|o| o != net);
                if self.pin[j].is_some_and(|o| o != net) || (other && !cross) {
                    continue;
                }
                let ng = g + cost + self.history[j] + if other { CROSS_COST } else { 0 };
                if ng < dist[j] {
                    dist[j] = ng;
                    prev[j] = i;
                    let hj = heuristic(j);
                    heap.push(Reverse((ng + hj, hj, j)));
                }
            }
        }
        None
    }

    /// Snapshot of the routed nets: merged segments, vias and congestion.
    fn result(&self) -> RoutingResult {
        let cong_cols = (self.w as usize).div_ceil(CONG_TILE as usize);
        let cong_rows = (self.h as usize).div_ceil(CONG_TILE as usize);
        let mut congestion = vec![0u16; cong_cols * cong_rows];
        // Unit edges keyed (net, layer, line, start) so collinear steps sort together.
        let (mut horiz, mut vert, mut vias) = (Vec::new(), Vec::new(), Vec::new());
        let mut routed_nets = 0;
        for (n, route) in self.routes.iter().enumerate() {
            let Some(route) = route else { continue };
            routed_nets += 1;
            for &i in &route.nodes {
                let (x, y, _) = self.coords(i);
                let tile = (y / CONG_TILE) as usize * cong_cols + (x / CONG_TILE) as usize;
                congestion[tile] = congestion[tile].saturating_add(1);
            }
            for &(a, b) in &route.edges {
                let ((ax, ay, al), (bx, by, bl)) = (self.coords(a), self.coords(b));
                if al != bl {
                    vias.push((n, al.min(bl) as u8, ax, ay));
                } else if ay == by {
                    horiz.push((n, al as u8, ay, ax.min(bx)));
                } else {
                    vert.push((n, al as u8, ax, ay.min(by)));
                }
            }
        }
        let mut segments = Vec::new();
        let wirelength = merge(&mut horiz, &mut segments, |net, layer, y, x0, x1| {
            RouteSegment {
                net,
                layer,
                x0,
                y0: y,
                x1,
                y1: y,
            }
        }) + merge(&mut vert, &mut segments, |net, layer, x, y0, y1| {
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
        RoutingResult {
            segments,
            vias: vias
                .into_iter()
                .map(|(net, lower_layer, x, y)| ViaPoint {
                    net,
                    lower_layer,
                    x,
                    y,
                })
                .collect(),
            routed_nets,
            total_nets: self.routes.len(),
            wirelength,
            congestion,
            cong_cols,
            cong_rows,
            cong_tile: CONG_TILE,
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
