//! The `prop-dag` and `nldm` scenarios on [`crate::engine`], and the
//! per-scenario modes and editable inputs.

use crate::engine::{Arc, DagRun, Graph, NO_SLEW, Pin, run_dag};
use crate::model::{Check, DelaySpec, Edge, OverrideKey, Overrides, PinKind, ValueState, input};
use crate::nldm::NldmTable;

use OverrideKey::*;

/// `prop-dag` modes: the check.
pub const PROP_DAG_MODES: [&str; 2] = ["setup", "hold"];
/// `nldm` modes.
pub const NLDM_MODES: [&str; 3] = ["single stage", "single delay-only", "chained"];

/// Mode names of a propagation scenario (none for `merge`).
pub fn modes(id: &str) -> &'static [&'static str] {
    match id {
        "prop-dag" => &PROP_DAG_MODES,
        "nldm" => &NLDM_MODES,
        _ => &[],
    }
}

/// The inputs `e` edits in mode number `mode` of scenario `id`.
pub fn keys(id: &str, mode: usize) -> &'static [OverrideKey] {
    match (id, mode) {
        ("prop-dag", _) => &[CdDelayPs, ReqDPs],
        ("nldm", 2) => &[InSlewPs, Load1Ff, Load2Ff],
        ("nldm", _) => &[InSlewPs, Load1Ff],
        _ => &[RequiredPs, BArrivalPs, BSlewPs],
    }
}

/// The run of propagation scenario `id` in mode number `mode`.
pub fn dag_run(id: &str, mode: usize, overrides: &Overrides) -> Option<DagRun> {
    match id {
        "prop-dag" => Some(prop_dag(mode, overrides)),
        "nldm" => Some(nldm(mode, overrides)),
        _ => None,
    }
}

/// `S → A(200) → B(300) → D(300)` and `S → C(800) → D(C→D)`, launched
/// rising at 0 ps from `S`, checked at `D`.
fn prop_dag(mode: usize, overrides: &Overrides) -> DagRun {
    let cd = input(overrides, CdDelayPs, mode);
    let req = input(overrides, ReqDPs, mode);
    let fixed = |from, to, ps| Arc::new(from, to, DelaySpec::Fixed(ps));
    let graph = Graph {
        pins: vec![
            Pin {
                launch: vec![(Edge::Rise, 0.0, ValueState::Unsupported(NO_SLEW))],
                ..Pin::new("S", PinKind::LaunchQ)
            },
            Pin::new("A", PinKind::Internal),
            Pin::new("B", PinKind::Internal),
            Pin::new("C", PinKind::Internal),
            Pin {
                required_ps: req.get(),
                ..Pin::new("D", PinKind::CaptureD)
            },
        ],
        arcs: vec![
            fixed(0, 1, 200.0),
            fixed(1, 2, 300.0),
            fixed(2, 4, 300.0),
            fixed(0, 3, 800.0),
            Arc {
                delay: cd.get().map(DelaySpec::Fixed),
                ..fixed(3, 4, 0.0)
            },
        ],
        check: [Check::Setup, Check::Hold][mode.min(1)],
        cond: None,
    };
    let inputs = [(CdDelayPs, cd), (ReqDPs, req)];
    run_dag(
        "prop-dag",
        PROP_DAG_MODES[mode.min(1)],
        overrides,
        &inputs,
        graph,
    )
}

/// The scenario's 3×4 table; its transition grid is `0.5 × slew + load`.
pub fn nldm_table(with_transition: bool) -> NldmTable {
    let slew = vec![10.0, 20.0, 30.0];
    let load = vec![10.0, 20.0, 30.0, 40.0];
    let transition = with_transition.then(|| {
        let row = |s: &f64| load.iter().map(|l| 0.5 * s + l).collect();
        slew.iter().map(row).collect()
    });
    NldmTable {
        delay_ps: vec![
            vec![12.0, 18.0, 24.0, 31.0],
            vec![16.0, 23.0, 30.0, 38.0],
            vec![21.0, 29.0, 37.0, 46.0],
        ],
        slew_axis_ps: slew,
        load_axis_ff: load,
        transition_ps: transition,
    }
}

/// `IN → OUT` through one NLDM stage, or (chained) `IN → N1 → OUT`
/// through two, racing a fixed 50 ps `IN → OUT` arc. `IN` and `OUT` keep
/// their pin ids in every mode, so A↔B diffs across modes line up.
fn nldm(mode: usize, overrides: &Overrides) -> DagRun {
    let mode = mode.min(2);
    let value = |key| input(overrides, key, mode);
    let load = |key: OverrideKey| value(key).get().unwrap_or(key.default_value(mode));
    let table = DelaySpec::Nldm(nldm_table(mode != 1));
    let stage = |from, to, key| Arc {
        load_ff: load(key),
        ..Arc::new(from, to, table.clone())
    };
    let source = Pin {
        launch: vec![(Edge::Rise, 0.0, value(InSlewPs))],
        ..Pin::new("IN", PinKind::PrimaryInput)
    };
    let (pins, arcs) = if mode == 2 {
        let pins = vec![
            source,
            Pin::new("OUT", PinKind::PrimaryOutput),
            Pin::new("N1", PinKind::Internal),
        ];
        let fixed = Arc::new(0, 1, DelaySpec::Fixed(50.0));
        (
            pins,
            vec![stage(0, 2, Load1Ff), stage(2, 1, Load2Ff), fixed],
        )
    } else {
        let pins = vec![source, Pin::new("OUT", PinKind::PrimaryOutput)];
        (pins, vec![stage(0, 1, Load1Ff)])
    };
    let inputs: Vec<_> = keys("nldm", mode).iter().map(|&k| (k, value(k))).collect();
    let graph = Graph {
        pins,
        arcs,
        check: Check::Setup,
        cond: None,
    };
    run_dag("nldm", NLDM_MODES[mode], overrides, &inputs, graph)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::DagEventKind;
    use crate::model::{Override, PinId};

    fn run(id: &str, mode: usize, edits: &[(OverrideKey, Override)]) -> DagRun {
        dag_run(id, mode, &edits.iter().copied().collect()).unwrap()
    }

    /// Per pin (rise): arrival, required, slack.
    fn vectors(r: &DagRun) -> [Vec<ValueState>; 3] {
        let rise = |f: fn(&crate::engine::EdgeState) -> ValueState| {
            r.last().pins.iter().map(|p| f(&p.states[0])).collect()
        };
        [rise(|s| s.arrival), rise(|s| s.required), rise(|s| s.slack)]
    }

    fn values(v: &[f64]) -> Vec<ValueState> {
        v.iter().map(|&x| ValueState::Value(x)).collect()
    }

    fn endpoint_path(r: &DagRun) -> Vec<&'static str> {
        let path = r.last().pins[4].states[0].path.clone().unwrap();
        let hops = path
            .hops
            .iter()
            .map(|h| r.pins[r.arcs[usize::from(h.0.0)].to.index()].name);
        std::iter::once(r.pins[path.origin.index()].name)
            .chain(hops)
            .collect()
    }

    #[test]
    fn prop_dag_setup_and_hold() {
        let setup = run("prop-dag", 0, &[]);
        assert_eq!(
            vectors(&setup),
            [
                values(&[0.0, 200.0, 500.0, 800.0, 1000.0]),
                values(&[100.0, 500.0, 800.0, 900.0, 1100.0]),
                values(&[100.0, 300.0, 300.0, 100.0, 100.0]),
            ]
        );
        assert_eq!(endpoint_path(&setup), ["S", "C", "D"]);
        let hold = run("prop-dag", 1, &[]);
        assert_eq!(
            vectors(&hold),
            [
                values(&[0.0, 200.0, 500.0, 800.0, 800.0]),
                values(&[50.0, 250.0, 550.0, 650.0, 850.0]),
                values(&[-50.0, -50.0, -50.0, 150.0, -50.0]),
            ]
        );
        assert_eq!(endpoint_path(&hold), ["S", "A", "B", "D"]);
        // Falling edges are never launched: no path, never 0.
        assert!(
            hold.last()
                .pins
                .iter()
                .all(|p| p.states[1].arrival == ValueState::NoPath)
        );
    }

    #[test]
    fn prop_dag_tie_keeps_the_alternate_path() {
        let tie = [(CdDelayPs, Override::Value(0.0))];
        let setup = run("prop-dag", 0, &tie);
        assert_eq!(
            vectors(&setup),
            [
                values(&[0.0, 200.0, 500.0, 800.0, 800.0]),
                values(&[300.0, 500.0, 800.0, 1100.0, 1100.0]),
                values(&[300.0; 5]),
            ]
        );
        // R(C) = R(D) - d(C→D) = 850 - 0: the slack is -50 everywhere.
        let hold = run("prop-dag", 1, &tie);
        assert_eq!(
            vectors(&hold),
            [
                values(&[0.0, 200.0, 500.0, 800.0, 800.0]),
                values(&[50.0, 250.0, 550.0, 850.0, 850.0]),
                values(&[-50.0; 5]),
            ]
        );
        for r in [&setup, &hold] {
            // B→D (arc 2) represents; C→D (arc 4) is the tied alternate.
            assert_eq!(endpoint_path(r), ["S", "A", "B", "D"]);
            let d = &r.last().pins[4];
            let pick = d.states[0].arrival_pick.as_ref().unwrap();
            let tied = &d.candidates[usize::from(pick.ties[0].0)];
            assert_eq!(tied.arc.0, 4);
        }
    }

    #[test]
    fn prop_dag_unconstrained_keeps_arrivals() {
        let off = run("prop-dag", 0, &[(ReqDPs, Override::Unconstrained)]);
        let [arrival, required, slack] = vectors(&off);
        assert_eq!(arrival, values(&[0.0, 200.0, 500.0, 800.0, 1000.0]));
        assert!(
            required
                .iter()
                .chain(&slack)
                .all(|&v| v == ValueState::Unconstrained)
        );
        // A numeric 0 is a constraint, unlike off.
        let zero = run("prop-dag", 0, &[(ReqDPs, Override::Value(0.0))]);
        assert_eq!(vectors(&zero)[2][4], ValueState::Value(-1000.0));
    }

    fn endpoint(r: &DagRun) -> &crate::engine::EdgeState {
        &r.last().pins[1].states[0]
    }

    #[test]
    fn nldm_single_stage_and_delay_only() {
        let single = run("nldm", 0, &[]);
        let out = endpoint(&single);
        assert_eq!(
            (out.arrival, out.slew),
            (ValueState::Value(29.75), ValueState::Value(37.5))
        );
        assert_eq!(out.slack, ValueState::Unconstrained);
        // Four corners, one lookup: one arc evaluation.
        assert_eq!(single.last().arc_evals, 1);
        let only = run("nldm", 1, &[]);
        let out = endpoint(&only);
        assert_eq!(out.arrival, ValueState::Value(29.75));
        assert_eq!(out.slew, ValueState::Unsupported("no transition table"));
        let slew35 = run("nldm", 0, &[(InSlewPs, Override::Value(35.0))]);
        assert!(matches!(
            endpoint(&slew35).arrival,
            ValueState::OutOfRange {
                axis: "slew",
                value: 35.0,
                ..
            }
        ));
    }

    #[test]
    fn nldm_chain_halts_out_of_range() {
        let r = run("nldm", 2, &[(Load1Ff, Override::Value(25.0))]);
        let n1 = &r.last().pins[2].states[0];
        assert_eq!(
            (n1.arrival, n1.slew),
            (ValueState::Value(29.75), ValueState::Value(37.5))
        );
        let bad = ValueState::OutOfRange {
            axis: "slew",
            value: 37.5,
            min: 10.0,
            max: 30.0,
        };
        // The fixed 50 ps branch does not hide the halted stage.
        assert_eq!((endpoint(&r).arrival, endpoint(&r).slack), (bad, bad));
    }

    #[test]
    fn nldm_chain_flips_the_setup_winner() {
        let stage_delays = |r: &DagRun| -> Vec<f64> {
            (r.events.iter())
                .filter_map(|e| match &e.kind {
                    DagEventKind::ArcEval { cand, .. } if cand.nldm.is_some() => cand.delay.get(),
                    _ => None,
                })
                .collect()
        };
        let winner_arc = |r: &DagRun| {
            let out = endpoint(r);
            let id = out.arrival_pick.as_ref().unwrap().winner;
            r.last().pins[1].candidates[usize::from(id.0)].arc.0
        };
        let base = run("nldm", 2, &[]);
        assert_eq!(stage_delays(&base), [18.5, 28.125]);
        assert_eq!(base.last().pins[2].states[0].slew, ValueState::Value(22.5));
        assert_eq!(endpoint(&base).arrival, ValueState::Value(50.0));
        assert_eq!(winner_arc(&base), 2, "the fixed 50 ps arc wins");
        let edited = run("nldm", 2, &[(Load1Ff, Override::Value(15.0))]);
        assert_eq!(stage_delays(&edited), [22.25, 31.375]);
        assert_eq!(
            edited.last().pins[2].states[0].slew,
            ValueState::Value(27.5)
        );
        let chain = |r: &DagRun| r.last().pins[1].candidates[0].arrival;
        assert_eq!(
            (chain(&base), chain(&edited)),
            (ValueState::Value(46.625), ValueState::Value(53.625))
        );
        assert_eq!(edited.topo_order, [PinId(0), PinId(2), PinId(1)]);
        assert_eq!(endpoint(&edited).arrival, ValueState::Value(53.625));
        assert_eq!(winner_arc(&edited), 1, "the NLDM chain wins");
    }

    #[test]
    fn keys_follow_the_mode() {
        assert_eq!(keys("nldm", 0), [InSlewPs, Load1Ff]);
        assert_eq!(keys("nldm", 2), [InSlewPs, Load1Ff, Load2Ff]);
        assert_eq!(keys("prop-dag", 1), [CdDelayPs, ReqDPs]);
        assert_eq!(keys("merge", 0), [RequiredPs, BArrivalPs, BSlewPs]);
        assert_eq!(
            (ReqDPs.default_value(0), ReqDPs.default_value(1)),
            (1100.0, 850.0)
        );
    }
}
