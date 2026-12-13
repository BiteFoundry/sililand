use sililand::ir::{DesignRef, InstanceId, ModuleId, NetId, PortDir, PortId};
use sililand::pnr::place::run_placement;
use sililand::pnr::{
    CellKind, Floorplan, Placement, PnrCell, PnrFrame, PnrNet, PnrNetlist, PnrPin, PnrStage,
    Terminal, total_hpwl,
};
use sililand::scene::Rgba;

const DIE_W: i32 = 60;

fn cell(i: usize, width: i32) -> PnrCell {
    PnrCell {
        name: format!("c{i}").into(),
        template: CellKind::Cell,
        width,
        height: 4,
        color: Rgba::rgb(110, 220, 210),
        design_ref: DesignRef::Instance(ModuleId(0), InstanceId(i as u32)),
    }
}

fn pin(i: usize, dir: PortDir) -> PnrPin {
    PnrPin {
        name: format!("p{i}").into(),
        dir,
        design_ref: DesignRef::Port(ModuleId(0), PortId(i as u32)),
    }
}

fn net(i: usize, terminals: Vec<Terminal>) -> PnrNet {
    PnrNet {
        original_net: NetId(i as u32),
        name: format!("n{i}").into(),
        is_bus: false,
        design_ref: DesignRef::Net(ModuleId(0), NetId(i as u32)),
        terminals,
    }
}

fn io(pin_idx: usize) -> Terminal {
    Terminal::IoPin { pin_idx }
}

/// Left-edge pin of a cell, at mid row height.
fn left(cell_idx: usize) -> Terminal {
    Terminal::CellPin {
        cell_idx,
        offset_x: 0,
        offset_y: 2,
    }
}

/// Right-edge pin of a cell of the given width.
fn right(cell_idx: usize, width: i32) -> Terminal {
    Terminal::CellPin {
        cell_idx,
        offset_x: width,
        offset_y: 2,
    }
}

fn netlist(cells: Vec<PnrCell>, pins: Vec<PnrPin>, nets: Vec<PnrNet>) -> PnrNetlist {
    PnrNetlist {
        module_id: ModuleId(0),
        module_name: "top".into(),
        cells,
        pins,
        nets,
    }
}

/// Die `DIE_W` wide, Core at x = 6 with rows every 6 units starting at y = 6.
fn floorplan(core_w: i32, rows: usize, io_pos: Vec<(i32, i32)>) -> Floorplan {
    let row_ys: Vec<i32> = (0..rows as i32).map(|r| 6 + 6 * r).collect();
    Floorplan {
        die_w: DIE_W,
        die_h: 12 + 6 * rows as i32,
        core_x: 6,
        core_y: 6,
        core_w,
        core_h: 6 * rows as i32 - 2,
        row_ys,
        row_h: 4,
        row_pitch: 6,
        io_pos,
    }
}

fn run(nl: &PnrNetlist, fp: &Floorplan, seed: u64) -> (Placement, u32, Vec<PnrFrame>) {
    let mut frames = Vec::new();
    let (placement, next) = run_placement(nl, fp, seed, &mut |f| frames.push(f));
    (placement, next, frames)
}

/// Every cell on a row, inside the Core, no overlap, and unified HPWL.
fn assert_legal(nl: &PnrNetlist, fp: &Floorplan, p: &Placement) {
    assert_packed(nl, fp, p);
    let right_edge = fp.core_x + fp.core_w;
    for (i, &(x, _)) in p.cell_pos.iter().enumerate() {
        let w = nl.cells[i].width;
        assert!(
            x + w <= right_edge,
            "cell {i} [{x}, {}] past the Core's right edge {right_edge}",
            x + w
        );
    }
}

/// Every cell on a row, right of the Core's left edge, no overlap, and
/// unified HPWL.
fn assert_packed(nl: &PnrNetlist, fp: &Floorplan, p: &Placement) {
    assert_eq!(p.cell_pos.len(), nl.cells.len());
    for (i, &(x, y)) in p.cell_pos.iter().enumerate() {
        assert!(fp.row_ys.contains(&y), "cell {i} off-row at y={y}");
        assert!(
            x >= fp.core_x,
            "cell {i} at x={x} left of the Core at {}",
            fp.core_x
        );
    }
    for &row_y in &fp.row_ys {
        let mut row: Vec<(i32, i32)> = p
            .cell_pos
            .iter()
            .enumerate()
            .filter(|(_, pos)| pos.1 == row_y)
            .map(|(i, pos)| (pos.0, nl.cells[i].width))
            .collect();
        row.sort();
        for pair in row.windows(2) {
            assert!(
                pair[0].0 + pair[0].1 <= pair[1].0,
                "overlap on row y={row_y}: {pair:?}"
            );
        }
    }
    assert_eq!(p.hpwl, total_hpwl(nl, fp, p));
}

/// `n` cells of width `w`, each tied to a West and an East pin at y = 8,
/// which is the pin height of row 0.
fn pulled_to_row0(widths: &[i32], core_w: i32, rows: usize) -> (PnrNetlist, Floorplan) {
    let cells = widths
        .iter()
        .enumerate()
        .map(|(i, &w)| cell(i, w))
        .collect();
    let pins = vec![pin(0, PortDir::Input), pin(1, PortDir::Output)];
    let nets = widths
        .iter()
        .enumerate()
        .flat_map(|(i, &w)| {
            [
                net(2 * i, vec![io(0), left(i)]),
                net(2 * i + 1, vec![right(i, w), io(1)]),
            ]
        })
        .collect();
    let fp = floorplan(core_w, rows, vec![(0, 8), (DIE_W, 8)]);
    (netlist(cells, pins, nets), fp)
}

#[test]
fn zero_cells_places_without_panic() {
    let nl = netlist(
        Vec::new(),
        vec![pin(0, PortDir::Input), pin(1, PortDir::Output)],
        vec![net(0, vec![io(0), io(1)])],
    );
    let fp = floorplan(48, 3, vec![(0, 10), (DIE_W, 20)]);
    let (placement, next, frames) = run(&nl, &fp, 42);

    assert!(placement.cell_pos.is_empty());
    assert_eq!(placement.hpwl, 70.0);
    assert_eq!(next, 1);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].stage, PnrStage::Floorplan);
    assert_eq!(frames[0].step, 0);
    assert_eq!(frames[0].placement, placement);
}

#[test]
fn single_cell_moves_toward_pins_without_swap_panic() {
    // Pins at y = 32 match the pin height of the top row (y = 30).
    let nl = netlist(
        vec![cell(0, 6)],
        vec![pin(0, PortDir::Input), pin(1, PortDir::Output)],
        vec![
            net(0, vec![io(0), left(0)]),
            net(1, vec![right(0, 6), io(1)]),
        ],
    );
    let fp = floorplan(48, 5, vec![(0, 32), (DIE_W, 32)]);
    let (placement, next, frames) = run(&nl, &fp, 7);

    assert_legal(&nl, &fp, &placement);
    assert_eq!(placement.cell_pos[0].1, 30);
    // x span of both nets is 60 - 6 = 54 wherever the cell sits; y span is 0.
    assert_eq!(placement.hpwl, 54.0);
    assert!(frames.len() > 1);
    assert_eq!(next, frames.last().unwrap().step + 1);
}

#[test]
fn sa_improves_or_preserves_hpwl_with_zero_overlap_and_in_core() {
    // Four chains of four cells, each running from a West pin to an East pin,
    // plus a multi-pin net tying the chains together.
    let widths = [4, 6, 8, 6, 4, 6, 8, 6, 4, 6, 8, 6, 4, 6, 8, 6];
    let cells = widths
        .iter()
        .enumerate()
        .map(|(i, &w)| cell(i, w))
        .collect();
    let mut pins = Vec::new();
    let mut io_pos = Vec::new();
    let mut nets = Vec::new();
    for k in 0..4 {
        let y = 8 + 6 * k as i32;
        pins.push(pin(2 * k, PortDir::Input));
        io_pos.push((0, y));
        pins.push(pin(2 * k + 1, PortDir::Output));
        io_pos.push((DIE_W, y));
        let chain: Vec<usize> = (4 * k..4 * k + 4).collect();
        nets.push(net(nets.len(), vec![io(2 * k), left(chain[0])]));
        for pair in chain.windows(2) {
            nets.push(net(
                nets.len(),
                vec![right(pair[0], widths[pair[0]]), left(pair[1])],
            ));
        }
        nets.push(net(
            nets.len(),
            vec![right(chain[3], widths[chain[3]]), io(2 * k + 1)],
        ));
    }
    nets.push(net(nets.len(), vec![left(0), left(5), left(10), left(15)]));
    let nl = netlist(cells, pins, nets);
    let fp = floorplan(48, 5, io_pos);

    let (best, next, frames) = run(&nl, &fp, 42);

    let initial = &frames[0];
    assert_eq!(initial.stage, PnrStage::Floorplan);
    assert_eq!(initial.step, 0);
    assert!(initial.temperature > 0.0);
    assert!(frames[1..].iter().all(|f| f.stage == PnrStage::Placing));
    assert!(frames.len() > 10, "only {} frames", frames.len());
    assert!(frames.windows(2).all(|w| w[0].step < w[1].step));
    assert_eq!(next, frames.last().unwrap().step + 1);
    for f in &frames {
        assert!(f.routing.is_none());
        assert_legal(&nl, &fp, &f.placement);
    }

    assert_legal(&nl, &fp, &best);
    assert!(
        best.hpwl <= initial.placement.hpwl,
        "best {} > initial {}",
        best.hpwl,
        initial.placement.hpwl
    );
    assert_eq!(best, frames.last().unwrap().placement);
}

#[test]
fn row_overflow_spills_to_spare_row() {
    // 6 x 10 = 60 units of cells want row 0, which holds 40.
    let (nl, fp) = pulled_to_row0(&[10; 6], 40, 3);
    let (best, _, frames) = run(&nl, &fp, 42);

    assert_legal(&nl, &fp, &frames[0].placement);
    assert_legal(&nl, &fp, &best);
    let rows_used = |p: &Placement| {
        let mut ys: Vec<i32> = p.cell_pos.iter().map(|&(_, y)| y).collect();
        ys.sort();
        ys.dedup();
        ys.len()
    };
    assert!(rows_used(&frames[0].placement) >= 2);
    assert!(rows_used(&best) >= 2);
}

#[test]
fn row_overflow_falls_back_to_first_fit_decreasing() {
    // Spilling the 4-wide cells first leaves no room for a 6-wide cell, so
    // only a width-ordered packing ({6, 4} per row) fits both rows.
    let (nl, fp) = pulled_to_row0(&[6, 6, 4, 4], 10, 2);
    let (best, _, frames) = run(&nl, &fp, 42);

    assert_legal(&nl, &fp, &frames[0].placement);
    assert_legal(&nl, &fp, &best);
}

#[test]
fn overfilled_rows_stay_right_of_the_core_without_overlap() {
    // 6 x 10 = 60 units of cells for two rows of 20: rows run past the right
    // edge, but never past the left one.
    let (nl, fp) = pulled_to_row0(&[10; 6], 20, 2);
    let (best, _, frames) = run(&nl, &fp, 42);

    for f in &frames {
        assert_packed(&nl, &fp, &f.placement);
    }
    assert_packed(&nl, &fp, &best);
}

#[test]
fn no_rows_lines_cells_up_from_the_core_corner_in_one_frame() {
    let (nl, fp) = pulled_to_row0(&[4, 6, 8], 48, 0);
    assert!(fp.row_ys.is_empty());
    let (placement, next, frames) = run(&nl, &fp, 42);

    assert_eq!(placement.cell_pos, [(6, 6), (10, 6), (16, 6)]);
    // Pins sit at y = 8; a cell's two nets span 60 - width between them.
    assert_eq!(placement.hpwl, 162.0);
    assert_eq!(placement.hpwl, total_hpwl(&nl, &fp, &placement));
    assert_eq!(next, 1);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].stage, PnrStage::Floorplan);
    assert_eq!(frames[0].step, 0);
    assert_eq!(frames[0].placement, placement);
}

#[test]
fn placement_is_deterministic_for_same_seed() {
    let (nl, fp) = pulled_to_row0(&[4, 6, 8, 6, 4, 6, 8, 6], 30, 4);
    let (a, next_a, frames_a) = run(&nl, &fp, 42);
    let (b, next_b, frames_b) = run(&nl, &fp, 42);

    assert_eq!(a, b);
    assert_eq!(next_a, next_b);
    assert_eq!(frames_a, frames_b);
}
