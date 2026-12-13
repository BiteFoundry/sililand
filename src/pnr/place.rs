//! Deterministic standard-cell placement: barycenter initial placement,
//! row legalization, and simulated-annealing refinement on unified HPWL.
//!
//! The annealer moves cells freely along the rows, overlaps allowed but
//! penalised, and scores each move by the change in HPWL of the nets it
//! touches; every epoch ends with one legalization, whose HPWL is what the
//! frames show and what picks the best placement.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::pnr::{
    Floorplan, Placement, PnrCell, PnrFrame, PnrNetlist, PnrStage, Terminal, total_hpwl,
};

/// Barycenter iterations for the initial placement.
const FD_ITERS: usize = 5;
/// Annealing epochs; one `Placing` frame is emitted per epoch.
const EPOCHS: u32 = 60;
/// Candidate moves per cell in every epoch.
const MOVES_PER_CELL: usize = 20;
/// Final temperature as a fraction of the start temperature.
const T_END_RATIO: f64 = 0.01;
/// Share of swap moves when at least two cells exist.
const SWAP_RATIO: f64 = 0.5;
/// Annealing moves between checks of the cancel flag.
const CANCEL_EVERY: usize = 1_024;
/// Annealing cost of each Core site covered by one cell more than it holds.
const OVERLAP_COST: i64 = 2;

/// SplitMix64: small, seedable, platform-independent PRNG.
struct SplitMix64(u64);

impl SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `[0, 1)`.
    fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Uniform in `0..n` (`n > 0`), by multiply-shift instead of division.
    fn below(&mut self, n: usize) -> usize {
        ((u128::from(self.next_u64()) * n as u128) >> 64) as usize
    }
}

/// A cell's row slot: left edge `x` and row index into `fp.row_ys`.
type Slot = (i32, usize);

pub fn run_placement(
    netlist: &PnrNetlist,
    fp: &Floorplan,
    seed: u64,
    emit: &mut impl FnMut(PnrFrame),
) -> (Placement, u32) {
    run_placement_cancelable(netlist, fp, seed, &AtomicBool::new(false), emit)
        .expect("never cancelled")
}

/// [`run_placement`] that returns `None` once `cancel` is set, checked
/// every [`CANCEL_EVERY`] annealing moves.
pub(crate) fn run_placement_cancelable(
    netlist: &PnrNetlist,
    fp: &Floorplan,
    seed: u64,
    cancel: &AtomicBool,
    emit: &mut impl FnMut(PnrFrame),
) -> Option<(Placement, u32)> {
    let n = netlist.cells.len();
    if n == 0 || fp.row_ys.is_empty() {
        // Nothing to anneal: the cells sit side by side from the Core corner.
        let mut x = fp.core_x;
        let cell_pos = netlist
            .cells
            .iter()
            .map(|c| {
                let at = (x, fp.core_y);
                x += c.width;
                at
            })
            .collect();
        let mut placement = Placement {
            cell_pos,
            hpwl: 0.0,
        };
        placement.hpwl = total_hpwl(netlist, fp, &placement);
        emit(frame(PnrStage::Floorplan, 0, 0.0, placement.clone()));
        return Some((placement, 1));
    }

    let slots = legalize(&netlist.cells, fp, &initial_slots(netlist, fp));
    let mut current = to_placement(netlist, fp, &slots);
    let t_start = (current.hpwl / netlist.nets.len().max(1) as f64).max(1.0);
    emit(frame(PnrStage::Floorplan, 0, t_start, current.clone()));
    if netlist.nets.is_empty() {
        // Without nets every legal placement has the same (zero) HPWL.
        return Some((current, 1));
    }
    let mut best = current.clone();

    let mut sa = Annealer::new(netlist, fp);
    sa.reset(&slots);
    let mut rng = SplitMix64(seed);
    let alpha = T_END_RATIO.powf(1.0 / f64::from(EPOCHS));
    let mut temp = t_start;
    let mut step = 1;
    for _ in 0..EPOCHS {
        for m in 0..MOVES_PER_CELL * n {
            if m % CANCEL_EVERY == 0 && cancel.load(Ordering::Relaxed) {
                return None;
            }
            sa.try_move(&mut rng, temp);
        }
        // The next epoch starts from the legalized cells.
        let slots = legalize(&netlist.cells, fp, &sa.slots);
        current = to_placement(netlist, fp, &slots);
        sa.reset(&slots);
        if current.hpwl < best.hpwl {
            best = current.clone();
        }
        emit(frame(PnrStage::Placing, step, temp, current.clone()));
        step += 1;
        temp *= alpha;
    }
    if current.cell_pos != best.cell_pos {
        emit(frame(PnrStage::Placing, step, temp, best.clone()));
        step += 1;
    }
    Some((best, step))
}

/// Annealing state: every cell has a row and a left edge inside the Core,
/// possibly overlapping others, with the site coverage and per-net HPWL
/// kept in step with it.
struct Annealer<'a> {
    cells: &'a [PnrCell],
    fp: &'a Floorplan,
    slots: Vec<Slot>,
    /// Origin of each cell, then `(0, 0)` for the I/O pins.
    xy: Vec<(i32, i32)>,
    /// Cells covering each Core site, row after row, and the coverage past
    /// one cell per site summed over all sites.
    cover: Vec<u16>,
    overlap: i64,
    /// Terminals of net `k` are `pins[net_at[k]..net_at[k + 1]]`, each
    /// `(index into xy, dx, dy)`; an I/O pin is its position from the origin.
    net_at: Vec<usize>,
    pins: Vec<(usize, i32, i32)>,
    /// Nets of cell `c`, each once: `cell_nets[cell_at[c]..cell_at[c + 1]]`.
    cell_at: Vec<usize>,
    cell_nets: Vec<u32>,
    /// HPWL of each net under `slots`.
    cost: Vec<i64>,
    /// Nets already gathered by the current move have `stamp == mark`.
    stamp: Vec<u32>,
    mark: u32,
    /// Nets touched by the current move with their HPWL after it.
    touched: Vec<(usize, i64)>,
}

impl<'a> Annealer<'a> {
    fn new(netlist: &'a PnrNetlist, fp: &'a Floorplan) -> Self {
        let n = netlist.cells.len();
        let (mut net_at, mut pins) = (vec![0], Vec::new());
        let mut adj: Vec<Vec<u32>> = vec![Vec::new(); n];
        for (k, net) in netlist.nets.iter().enumerate() {
            for &t in &net.terminals {
                pins.push(match t {
                    Terminal::IoPin { pin_idx } => {
                        let (x, y) = fp.io_pos[pin_idx];
                        (n, x, y)
                    }
                    Terminal::CellPin {
                        cell_idx,
                        offset_x,
                        offset_y,
                    } => {
                        // Terminals of one net come together, so a repeat is adjacent.
                        if adj[cell_idx].last() != Some(&(k as u32)) {
                            adj[cell_idx].push(k as u32);
                        }
                        (cell_idx, offset_x, offset_y)
                    }
                });
            }
            net_at.push(pins.len());
        }
        let mut cell_at = vec![0];
        cell_at.extend(adj.iter().scan(0, |at, a| {
            *at += a.len();
            Some(*at)
        }));
        Self {
            cells: &netlist.cells,
            fp,
            slots: Vec::new(),
            xy: vec![(0, 0); n + 1],
            cover: vec![0; fp.row_ys.len() * fp.core_w.max(0) as usize],
            overlap: 0,
            net_at,
            pins,
            cell_at,
            cell_nets: adj.concat(),
            cost: vec![0; netlist.nets.len()],
            stamp: vec![0; netlist.nets.len()],
            mark: 0,
            touched: Vec::new(),
        }
    }

    /// Restarts from `slots`, recomputing the site coverage and net HPWLs.
    fn reset(&mut self, slots: &[Slot]) {
        self.slots.clear();
        self.slots.extend_from_slice(slots);
        self.cover.fill(0);
        self.overlap = 0;
        for (c, &slot) in slots.iter().enumerate() {
            self.xy[c] = (slot.0, self.fp.row_ys[slot.1]);
            self.cover(c, slot, true);
        }
        for k in 0..self.cost.len() {
            self.cost[k] = self.hpwl(k);
        }
    }

    fn hpwl(&self, k: usize) -> i64 {
        let (mut x0, mut x1, mut y0, mut y1) = (i32::MAX, i32::MIN, i32::MAX, i32::MIN);
        for &(c, dx, dy) in &self.pins[self.net_at[k]..self.net_at[k + 1]] {
            let (x, y) = self.xy[c];
            let (x, y) = (x + dx, y + dy);
            (x0, x1, y0, y1) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y));
        }
        (i64::from(x1) - i64::from(x0)) + (i64::from(y1) - i64::from(y0))
    }

    /// Adds (or removes) cell `c` at `slot` to the coverage of the Core
    /// sites it spans; sites past the Core's right edge are not counted.
    fn cover(&mut self, c: usize, (x, r): Slot, add: bool) {
        let w = self.fp.core_w as usize;
        let s0 = ((x - self.fp.core_x) as usize).min(w);
        let s1 = (s0 + self.cells[c].width as usize).min(w);
        let sites = &mut self.cover[r * w + s0..r * w + s1];
        let mut excess = 0;
        if add {
            for n in sites {
                excess += i64::from(*n >= 1);
                *n += 1;
            }
            self.overlap += excess;
        } else {
            for n in sites {
                *n -= 1;
                excess += i64::from(*n >= 1);
            }
            self.overlap -= excess;
        }
    }

    fn put(&mut self, c: usize, slot: Slot) {
        self.cover(c, self.slots[c], false);
        self.cover(c, slot, true);
        self.slots[c] = slot;
        self.xy[c] = (slot.0, self.fp.row_ys[slot.1]);
    }

    /// Proposes one swap or displacement and keeps it by the Metropolis rule.
    fn try_move(&mut self, rng: &mut SplitMix64, temp: f64) {
        let (n, fp) = (self.cells.len(), self.fp);
        let fit = |c: usize, x: i32| {
            x.min(fp.core_x + fp.core_w - self.cells[c].width)
                .max(fp.core_x)
        };
        let i = rng.below(n);
        let from = self.slots[i];
        let other = (n >= 2 && rng.next_f64() < SWAP_RATIO).then(|| {
            let j = i + 1 + rng.below(n - 1);
            if j >= n { j - n } else { j }
        });
        let to = match other {
            Some(j) => (fit(i, self.slots[j].0), self.slots[j].1),
            None => {
                let free = (fp.core_w - self.cells[i].width).max(0) as usize;
                (
                    fp.core_x + rng.below(free + 1) as i32,
                    rng.below(fp.row_ys.len()),
                )
            }
        };
        let before = self.overlap;
        let swapped = other.map(|j| (j, self.slots[j]));
        self.put(i, to);
        if let Some((j, _)) = swapped {
            self.put(j, (fit(j, from.0), from.1));
        }
        let mut delta = OVERLAP_COST * (self.overlap - before);

        self.mark += 1;
        self.touched.clear();
        for c in [Some(i), other].into_iter().flatten() {
            for &k in &self.cell_nets[self.cell_at[c]..self.cell_at[c + 1]] {
                let k = k as usize;
                if self.stamp[k] != self.mark {
                    self.stamp[k] = self.mark;
                    self.touched.push((k, 0));
                }
            }
        }
        for t in 0..self.touched.len() {
            let k = self.touched[t].0;
            let after = self.hpwl(k);
            delta += after - self.cost[k];
            self.touched[t].1 = after;
        }

        if delta <= 0 || rng.next_f64() < (-(delta as f64) / temp).exp() {
            for &(k, after) in &self.touched {
                self.cost[k] = after;
            }
        } else {
            if let Some((j, slot)) = swapped {
                self.put(j, slot);
            }
            self.put(i, from);
        }
    }
}

fn frame(stage: PnrStage, step: u32, temperature: f64, placement: Placement) -> PnrFrame {
    PnrFrame {
        stage,
        step,
        temperature,
        placement,
        routing: None,
    }
}

fn to_placement(netlist: &PnrNetlist, fp: &Floorplan, slots: &[Slot]) -> Placement {
    let mut placement = Placement {
        cell_pos: slots.iter().map(|&(x, r)| (x, fp.row_ys[r])).collect(),
        hpwl: 0.0,
    };
    placement.hpwl = total_hpwl(netlist, fp, &placement);
    placement
}

/// Starts every cell at the Core center and pulls each one toward the mean of
/// its connected terminals (I/O pins and neighbour cells) for `FD_ITERS`
/// rounds; every terminal of a net of degree `d` weighs `1 / (d - 1)`.
fn initial_slots(netlist: &PnrNetlist, fp: &Floorplan) -> Vec<Slot> {
    let n = netlist.cells.len();
    let cx = f64::from(fp.core_x) + f64::from(fp.core_w) / 2.0;
    let cy = f64::from(fp.core_y) + f64::from(fp.core_h - fp.row_h) / 2.0;
    let mut pos: Vec<(f64, f64)> = netlist
        .cells
        .iter()
        .map(|c| (cx - f64::from(c.width) / 2.0, cy))
        .collect();

    // Summed position and count of one cell's terminals on the current net.
    let mut own = vec![(0.0, 0.0, 0usize); n];
    // Weighted pull on each cell: summed target x, y and weight.
    let mut pull = vec![(0.0, 0.0, 0.0); n];
    for _ in 0..FD_ITERS {
        let snapshot: Vec<(i32, i32)> = pos
            .iter()
            .map(|&(x, y)| (x.round() as i32, y.round() as i32))
            .collect();
        let at = |t: Terminal| match t {
            Terminal::IoPin { pin_idx } => (fp.io_pos[pin_idx], None),
            Terminal::CellPin {
                cell_idx,
                offset_x,
                offset_y,
            } => {
                let (x, y) = snapshot[cell_idx];
                (
                    (x + offset_x, y + offset_y),
                    Some((cell_idx, offset_x, offset_y)),
                )
            }
        };
        pull.fill((0.0, 0.0, 0.0));
        for net in &netlist.nets {
            let deg = net.terminals.len();
            let (mut sx, mut sy) = (0.0, 0.0);
            for &t in &net.terminals {
                let ((x, y), cell) = at(t);
                (sx, sy) = (sx + f64::from(x), sy + f64::from(y));
                if let Some((c, _, _)) = cell {
                    own[c] = (0.0, 0.0, 0);
                }
            }
            for &t in &net.terminals {
                if let ((x, y), Some((c, _, _))) = at(t) {
                    let o = &mut own[c];
                    *o = (o.0 + f64::from(x), o.1 + f64::from(y), o.2 + 1);
                }
            }
            // A cell's own terminals on the net are not its neighbours.
            let weight = 1.0 / (deg as f64 - 1.0);
            for &t in &net.terminals {
                let (_, Some((c, ox, oy))) = at(t) else {
                    continue;
                };
                let (own_x, own_y, k) = own[c];
                if k == deg {
                    continue;
                }
                let others = (deg - k) as f64;
                let p = &mut pull[c];
                p.0 += weight * (sx - own_x - others * f64::from(ox));
                p.1 += weight * (sy - own_y - others * f64::from(oy));
                p.2 += weight * others;
            }
        }
        for (p, &(sx, sy, wt)) in pos.iter_mut().zip(&pull) {
            if wt > 0.0 {
                *p = (sx / wt, sy / wt);
            }
        }
    }

    pos.iter()
        .map(|&(x, y)| (x.round() as i32, nearest_row(fp, y)))
        .collect()
}

/// Row whose origin is nearest `y` (the lower one at equal distance), for
/// rows `row_pitch` apart.
fn nearest_row(fp: &Floorplan, y: f64) -> usize {
    let last = fp.row_ys.len() - 1;
    let t = (y - f64::from(fp.row_ys[0])) / f64::from(fp.row_pitch);
    let r = t.floor().clamp(0.0, last as f64) as usize;
    let d = |r: usize| (f64::from(fp.row_ys[r]) - y).abs();
    if r < last && d(r + 1) < d(r) {
        r + 1
    } else {
        r
    }
}

/// Snaps desired slots to legal, non-overlapping row positions inside the Core.
fn legalize(cells: &[PnrCell], fp: &Floorplan, desired: &[Slot]) -> Vec<Slot> {
    let rows = spill_rows(cells, fp, desired).unwrap_or_else(|| first_fit_decreasing(cells, fp));
    let right = fp.core_x + fp.core_w;
    let mut out = vec![(0, 0); cells.len()];
    for (r, mut row) in rows.into_iter().enumerate() {
        row.sort_by_key(|&c| (desired[c].0, c));
        // Forward pass keeps desired x when free; backward pass pulls the
        // tail back inside the Core's right edge.
        let mut cursor = fp.core_x;
        let mut xs: Vec<i32> = row
            .iter()
            .map(|&c| {
                let x = desired[c].0.max(cursor);
                cursor = x + cells[c].width;
                x
            })
            .collect();
        let mut limit = right;
        for (k, &c) in row.iter().enumerate().rev() {
            xs[k] = xs[k].min(limit - cells[c].width);
            limit = xs[k];
        }
        // A row wider than the Core keeps its left edge and runs past the right.
        if let Some(&first) = xs.first().filter(|&&x| x < fp.core_x) {
            xs.iter_mut().for_each(|x| *x += fp.core_x - first);
        }
        for (k, &c) in row.iter().enumerate() {
            out[c] = (xs[k], r);
        }
    }
    out
}

/// Buckets cells by desired row and moves the rightmost cells of an
/// overflowing row to the nearest row with room. `None` if a cell fits nowhere.
fn spill_rows(cells: &[PnrCell], fp: &Floorplan, desired: &[Slot]) -> Option<Vec<Vec<usize>>> {
    let nrows = fp.row_ys.len();
    let mut rows = vec![Vec::new(); nrows];
    let mut load = vec![0; nrows];
    for (c, &(_, r)) in desired.iter().enumerate() {
        rows[r].push(c);
        load[r] += cells[c].width;
    }
    for r in 0..nrows {
        rows[r].sort_by_key(|&c| (desired[c].0, c));
        while load[r] > fp.core_w {
            let c = rows[r].pop()?;
            let w = cells[c].width;
            load[r] -= w;
            let target = (1..nrows)
                .flat_map(|d| [r.checked_sub(d), Some(r + d)])
                .flatten()
                .find(|&t| t < nrows && load[t] + w <= fp.core_w)?;
            rows[target].push(c);
            load[target] += w;
        }
    }
    Some(rows)
}

/// Fallback packing: widest cells first, each into the first row with room
/// (the least-loaded row when none has room).
fn first_fit_decreasing(cells: &[PnrCell], fp: &Floorplan) -> Vec<Vec<usize>> {
    let nrows = fp.row_ys.len();
    let mut order: Vec<usize> = (0..cells.len()).collect();
    order.sort_by_key(|&c| (std::cmp::Reverse(cells[c].width), c));
    let mut rows = vec![Vec::new(); nrows];
    let mut load = vec![0; nrows];
    for c in order {
        let w = cells[c].width;
        let r = (0..nrows)
            .find(|&r| load[r] + w <= fp.core_w)
            .unwrap_or_else(|| (0..nrows).min_by_key(|&r| load[r]).unwrap_or(0));
        rows[r].push(c);
        load[r] += w;
    }
    rows
}
