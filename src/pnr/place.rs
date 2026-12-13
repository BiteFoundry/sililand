//! Deterministic standard-cell placement: barycenter initial placement,
//! row legalization, and simulated-annealing refinement on unified HPWL.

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

    /// Uniform in `0..n` (`n > 0`).
    fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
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

    let mut slots = legalize(&netlist.cells, fp, &initial_slots(netlist, fp));
    let mut current = to_placement(netlist, fp, &slots);
    let mut best = current.clone();
    let t_start = (current.hpwl / netlist.nets.len().max(1) as f64).max(1.0);
    emit(frame(PnrStage::Floorplan, 0, t_start, current.clone()));

    let mut rng = SplitMix64(seed);
    let alpha = T_END_RATIO.powf(1.0 / f64::from(EPOCHS));
    let mut temp = t_start;
    let mut step = 1;
    for _ in 0..EPOCHS {
        for m in 0..MOVES_PER_CELL * n {
            if m % CANCEL_EVERY == 0 && cancel.load(Ordering::Relaxed) {
                return None;
            }
            let mut desired = slots.clone();
            let i = rng.below(n);
            if n >= 2 && rng.next_f64() < SWAP_RATIO {
                let j = (i + 1 + rng.below(n - 1)) % n;
                desired.swap(i, j);
            } else {
                let free = (fp.core_w - netlist.cells[i].width).max(0) as usize;
                desired[i] = (
                    fp.core_x + rng.below(free + 1) as i32,
                    rng.below(fp.row_ys.len()),
                );
            }
            let cand_slots = legalize(&netlist.cells, fp, &desired);
            let cand = to_placement(netlist, fp, &cand_slots);
            let delta = cand.hpwl - current.hpwl;
            if delta <= 0.0 || rng.next_f64() < (-delta / temp).exp() {
                slots = cand_slots;
                current = cand;
                if current.hpwl < best.hpwl {
                    best = current.clone();
                }
            }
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
/// its connected terminals (I/O pins and neighbour cells) for `FD_ITERS` rounds.
fn initial_slots(netlist: &PnrNetlist, fp: &Floorplan) -> Vec<Slot> {
    let n = netlist.cells.len();
    // (net index, pin offset) for every pin of every cell.
    let mut cell_pins: Vec<Vec<(usize, i32, i32)>> = vec![Vec::new(); n];
    for (ni, net) in netlist.nets.iter().enumerate() {
        for &t in &net.terminals {
            if let Terminal::CellPin {
                cell_idx,
                offset_x,
                offset_y,
            } = t
            {
                cell_pins[cell_idx].push((ni, offset_x, offset_y));
            }
        }
    }

    let cx = f64::from(fp.core_x) + f64::from(fp.core_w) / 2.0;
    let cy = f64::from(fp.core_y) + f64::from(fp.core_h - fp.row_h) / 2.0;
    let mut pos: Vec<(f64, f64)> = netlist
        .cells
        .iter()
        .map(|c| (cx - f64::from(c.width) / 2.0, cy))
        .collect();

    for _ in 0..FD_ITERS {
        let snapshot = Placement {
            cell_pos: pos
                .iter()
                .map(|&(x, y)| (x.round() as i32, y.round() as i32))
                .collect(),
            hpwl: 0.0,
        };
        for (c, pins) in cell_pins.iter().enumerate() {
            let (mut sx, mut sy, mut count) = (0.0, 0.0, 0usize);
            for &(ni, ox, oy) in pins {
                for &t in &netlist.nets[ni].terminals {
                    if matches!(t, Terminal::CellPin { cell_idx, .. } if cell_idx == c) {
                        continue;
                    }
                    let (tx, ty) = crate::pnr::terminal_pos(t, fp, &snapshot);
                    sx += f64::from(tx - ox);
                    sy += f64::from(ty - oy);
                    count += 1;
                }
            }
            if count > 0 {
                pos[c] = (sx / count as f64, sy / count as f64);
            }
        }
    }

    pos.iter()
        .map(|&(x, y)| (x.round() as i32, nearest_row(fp, y)))
        .collect()
}

fn nearest_row(fp: &Floorplan, y: f64) -> usize {
    (0..fp.row_ys.len())
        .min_by(|&a, &b| {
            let da = (f64::from(fp.row_ys[a]) - y).abs();
            let db = (f64::from(fp.row_ys[b]) - y).abs();
            da.total_cmp(&db)
        })
        .unwrap_or(0)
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
