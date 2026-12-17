//! The `merge` scenario: candidates `A` and `B` meet at one pin (rising)
//! ahead of an INV (falling output) whose delay is `20 + 0.5 * input slew`,
//! checked for setup at `out`.

use crate::model::{
    AnalysisMode, Candidate, CandidateId, EventId, Field, FieldDecision, FieldOutcome, Override,
    OverrideKey, Overrides, Snapshot, normalize,
};
use crate::trace::{EventKind, Run};

pub const A_ARRIVAL_PS: f64 = 100.0;
pub const A_SLEW_PS: f64 = 20.0;

/// The scenario's value of `key` when no override sets it.
pub fn default_value(key: OverrideKey) -> f64 {
    match key {
        OverrideKey::RequiredPs => 155.0,
        OverrideKey::BArrivalPs => 90.0,
        OverrideKey::BSlewPs => 80.0,
    }
}

/// The value of `key`: its override, or its default.
pub fn input_value(overrides: &Overrides, key: OverrideKey) -> f64 {
    match overrides.get(&key) {
        Some(&Override::Value(v)) => v,
        None => default_value(key),
    }
}

/// The INV's delay for an input slew: `20 + 0.5 * slew` ps.
pub fn inv_delay_ps(slew_ps: f64) -> f64 {
    20.0 + 0.5 * slew_ps
}

/// The exact maximum (or minimum, when `!max`) of `operands`, which must
/// not be empty; among exact ties the lowest id represents the value.
pub fn select_worst(field: Field, operands: &[(CandidateId, f64)], max: bool) -> FieldDecision {
    let mut operands = operands.to_vec();
    operands.sort_by_key(|&(id, _)| id);
    let (mut winner, mut best) = operands[0];
    for &(id, v) in &operands[1..] {
        let worse = if max { v > best } else { v < best };
        if worse {
            (winner, best) = (id, v);
        }
    }
    let outcome = |id, v| {
        if id == winner {
            FieldOutcome::Selected
        } else if v == best {
            FieldOutcome::TiedNotRepresentative
        } else if max {
            FieldOutcome::NotWorstMax
        } else {
            FieldOutcome::NotWorstMin
        }
    };
    let ties = operands
        .iter()
        .filter(|&&(id, v)| id != winner && v == best)
        .map(|&(id, _)| id)
        .collect();
    let outcomes = operands
        .iter()
        .map(|&(id, v)| (id, outcome(id, v)))
        .collect();
    FieldDecision {
        field,
        winner,
        operands,
        ties,
        outcomes,
    }
}

/// One state forwarded through the INV.
struct Path {
    src: CandidateId,
    arrival: f64,
    delay: f64,
    out: f64,
    forward: EventId,
    delay_event: EventId,
    out_event: EventId,
}

/// The whole `merge` run of `mode` over `overrides`.
pub fn merge_run(mode: AnalysisMode, overrides: &Overrides) -> Run {
    let required_out = normalize(input_value(overrides, OverrideKey::RequiredPs));
    let rows = [
        (CandidateId(0), "A", A_ARRIVAL_PS, A_SLEW_PS),
        (
            CandidateId(1),
            "B",
            input_value(overrides, OverrideKey::BArrivalPs),
            input_value(overrides, OverrideKey::BSlewPs),
        ),
    ];
    let reference = rows
        .iter()
        .map(|&(.., a, s)| a + inv_delay_ps(s))
        .fold(f64::NEG_INFINITY, f64::max);
    let mut run = Run {
        mode,
        overrides: overrides.clone(),
        required_out_ps: required_out,
        reference_worst_ps: normalize(reference),
        events: Vec::new(),
        snapshots: vec![Snapshot::default()],
    };
    let mut cands = Vec::new();
    for (id, name, arrival, slew) in rows {
        let c = Candidate {
            id,
            name,
            arrival_ps: normalize(arrival),
            slew_ps: normalize(slew),
            from_event: run.events.len(),
        };
        run.push(EventKind::Input(c.clone()), Vec::new());
        cands.push(c);
    }
    let inputs: Vec<EventId> = cands.iter().map(|c| c.from_event).collect();
    let arrivals: Vec<_> = cands.iter().map(|c| (c.id, c.arrival_ps)).collect();
    // Arrival source, slew source, and the events that picked them.
    let picks: Vec<(CandidateId, CandidateId, Vec<EventId>)> = match mode {
        AnalysisMode::GbaIndependentMax => {
            let slews: Vec<_> = cands.iter().map(|c| (c.id, c.slew_ps)).collect();
            let arrival = select_worst(Field::Arrival, &arrivals, true);
            let slew = select_worst(Field::Slew, &slews, true);
            let (a, s) = (arrival.winner, slew.winner);
            let picked = vec![
                run.push(EventKind::Select(arrival), inputs.clone()),
                run.push(EventKind::Select(slew), inputs.clone()),
            ];
            vec![(a, s, picked)]
        }
        AnalysisMode::PbaAll => cands
            .iter()
            .map(|c| (c.id, c.id, vec![c.from_event]))
            .collect(),
        AnalysisMode::PbaWorstArrivalOnly => {
            let arrival = select_worst(Field::Arrival, &arrivals, true);
            let a = arrival.winner;
            vec![(a, a, vec![run.push(EventKind::Select(arrival), inputs)])]
        }
    };
    let cand = |id: CandidateId| &cands[usize::from(id.0)];
    let mut paths = Vec::new();
    for (state, (arrival_src, slew_src, sources)) in picks.into_iter().enumerate() {
        let (arrival, slew) = (cand(arrival_src).arrival_ps, cand(slew_src).slew_ps);
        let forward = run.push(
            EventKind::Forward {
                state,
                arrival_src,
                slew_src,
                arrival_ps: arrival,
                slew_ps: slew,
            },
            sources,
        );
        let delay = normalize(inv_delay_ps(slew));
        let delay_event = run.push(
            EventKind::InvDelay {
                state,
                slew_ps: slew,
                delay_ps: delay,
            },
            vec![forward],
        );
        let out = normalize(arrival + delay);
        let out_event = run.push(
            EventKind::OutArrival {
                state,
                arrival_ps: arrival,
                delay_ps: delay,
                out_ps: out,
            },
            vec![forward, delay_event],
        );
        paths.push(Path {
            src: arrival_src,
            arrival,
            delay,
            out,
            forward,
            delay_event,
            out_event,
        });
    }
    if mode != AnalysisMode::GbaIndependentMax {
        let outs: Vec<_> = paths.iter().map(|p| (p.src, p.out)).collect();
        let mut out = select_worst(Field::OutArrival, &outs, true);
        for c in &cands {
            if out.outcome(c.id).is_none() {
                out.outcomes.push((c.id, FieldOutcome::ExcludedFromSubset));
            }
        }
        out.outcomes.sort_by_key(|&(id, _)| id);
        run.push(
            EventKind::Select(out),
            paths.iter().map(|p| p.out_event).collect(),
        );
    }
    for (state, p) in paths.iter().enumerate() {
        let required = normalize(required_out - p.delay);
        let required_event = run.push(
            EventKind::Required {
                state,
                required_out_ps: required_out,
                delay_ps: p.delay,
                required_ps: required,
            },
            vec![p.delay_event],
        );
        run.push(
            EventKind::Slack {
                state,
                required_ps: required,
                arrival_ps: p.arrival,
                slack_ps: normalize(required - p.arrival),
            },
            vec![required_event, p.forward],
        );
    }
    run
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Snapshot, ValueState};
    use crate::{SCENARIOS, find_scenario};

    use AnalysisMode::{GbaIndependentMax as Gba, PbaAll, PbaWorstArrivalOnly as PbaWorst};
    use FieldOutcome::*;

    const A: CandidateId = CandidateId(0);
    const B: CandidateId = CandidateId(1);

    fn run(mode: AnalysisMode, edits: &[(OverrideKey, f64)]) -> Run {
        let overrides = edits
            .iter()
            .map(|&(k, v)| (k, Override::Value(v)))
            .collect();
        merge_run(mode, &overrides)
    }

    /// Worst output arrival, worst slack, synthetic, forwarded / INV evals.
    fn summary(run: &Run) -> (f64, f64, bool, usize, usize) {
        let s = run.last();
        (
            s.worst_arrival().get().unwrap(),
            s.worst_slack().get().unwrap(),
            s.is_synthetic_combo(),
            s.forwarded_states,
            s.inv_evals,
        )
    }

    fn state_of(s: &Snapshot, id: CandidateId) -> &crate::Forwarded {
        s.states.iter().find(|p| p.arrival_src == id).unwrap()
    }

    #[test]
    fn default_vectors() {
        let gba = run(Gba, &[]);
        assert_eq!(summary(&gba), (160.0, -5.0, true, 1, 1));
        let s = gba.last();
        let (arr, slew) = (
            s.decision(Field::Arrival).unwrap(),
            s.decision(Field::Slew).unwrap(),
        );
        assert_eq!((arr.winner, arr.value_ps()), (A, 100.0));
        assert_eq!((slew.winner, slew.value_ps()), (B, 80.0));
        // B wins slew but loses arrival; A the other way round.
        assert_eq!(arr.outcome(B), Some(NotWorstMax));
        assert_eq!(slew.outcome(B), Some(Selected));
        assert_eq!(slew.outcome(A), Some(NotWorstMax));
        let merged = &s.states[0];
        assert_eq!((merged.arrival_src, merged.slew_src), (A, B));
        assert_eq!(
            (merged.delay_ps, merged.required_ps),
            (ValueState::Value(60.0), ValueState::Value(95.0))
        );
        assert_eq!(gba.reference_worst_ps, 150.0);

        let all = run(PbaAll, &[]);
        assert_eq!(summary(&all), (150.0, 5.0, false, 2, 2));
        let s = all.last();
        assert_eq!(state_of(s, A).out_arrival_ps, ValueState::Value(130.0));
        assert_eq!(state_of(s, B).out_arrival_ps, ValueState::Value(150.0));
        // Candidate-attributed required: each path subtracts its own delay.
        assert_eq!(
            (state_of(s, A).required_ps, state_of(s, A).slack_ps),
            (ValueState::Value(125.0), ValueState::Value(25.0))
        );
        assert_eq!(
            (state_of(s, B).required_ps, state_of(s, B).slack_ps),
            (ValueState::Value(95.0), ValueState::Value(5.0))
        );
        let out = s.decision(Field::OutArrival).unwrap();
        assert_eq!((out.winner, out.outcome(A)), (B, Some(NotWorstMax)));

        let worst = run(PbaWorst, &[]);
        assert_eq!(summary(&worst), (130.0, 25.0, false, 1, 1));
        // The full-example worst is tracked apart from the active counters.
        assert_eq!(worst.reference_worst_ps, 150.0);
        let s = worst.last();
        assert_eq!(state_of(s, A).required_ps, ValueState::Value(125.0));
        assert_eq!(
            s.decision(Field::Arrival).unwrap().outcome(B),
            Some(NotWorstMax)
        );
        assert_eq!(
            s.decision(Field::OutArrival).unwrap().outcome(B),
            Some(ExcludedFromSubset)
        );
        assert_eq!(
            s.decision(Field::OutArrival).unwrap().outcome(A),
            Some(Selected)
        );
    }

    #[test]
    fn b_slew_20_agrees_everywhere() {
        let edit = [(OverrideKey::BSlewPs, 20.0)];
        for mode in AnalysisMode::ALL {
            let r = run(mode, &edit);
            let (arr, slack, synthetic, ..) = summary(&r);
            assert_eq!((arr, slack, synthetic), (130.0, 25.0, false), "{mode:?}");
        }
        let all = run(PbaAll, &edit);
        assert_eq!(
            state_of(all.last(), B).out_arrival_ps,
            ValueState::Value(120.0)
        );
        // Exact slew tie: A represents, B is tied.
        let gba = run(Gba, &edit);
        let slew = gba.last().decision(Field::Slew).unwrap().clone();
        assert_eq!(
            (slew.winner, slew.ties.clone(), slew.outcome(B)),
            (A, vec![B], Some(TiedNotRepresentative))
        );
    }

    #[test]
    fn b_arrival_100_is_not_synthetic() {
        let edit = [(OverrideKey::BArrivalPs, 100.0)];
        let gba = run(Gba, &edit);
        assert_eq!(summary(&gba), (160.0, -5.0, false, 1, 1));
        let arr = gba.last().decision(Field::Arrival).unwrap();
        assert_eq!(
            (arr.winner, arr.outcome(B)),
            (A, Some(TiedNotRepresentative))
        );
        assert_eq!(summary(&run(PbaAll, &edit)), (160.0, -5.0, false, 2, 2));
        let worst = run(PbaWorst, &edit);
        assert_eq!(summary(&worst), (130.0, 25.0, false, 1, 1));
        assert_eq!(worst.reference_worst_ps, 160.0);
        assert_eq!(
            worst.last().decision(Field::Arrival).unwrap().outcome(B),
            Some(TiedNotRepresentative)
        );
    }

    #[test]
    fn snapshots_replay_events_exactly() {
        for mode in AnalysisMode::ALL {
            let r = run(mode, &[]);
            assert_eq!(r.snapshots.len(), r.events.len() + 1);
            assert_eq!(r.snapshots[0], Snapshot::default());
            for (i, ev) in r.events.iter().enumerate() {
                let mut s = r.snapshots[i].clone();
                s.apply(&ev.kind);
                assert_eq!(s, r.snapshots[i + 1], "{mode:?} event {i}");
                assert!(ev.sources.iter().all(|&src| src < i));
                assert_eq!(
                    (ev.forwarded_states, ev.inv_evals),
                    (s.forwarded_states, s.inv_evals)
                );
            }
            assert_eq!(r, run(mode, &[]));
        }
    }

    #[test]
    fn negative_zero_is_normalized() {
        let r = run(
            PbaAll,
            &[
                (OverrideKey::BArrivalPs, -0.0),
                (OverrideKey::RequiredPs, -0.0),
            ],
        );
        let b = r.last().candidate(B).unwrap();
        assert!(b.arrival_ps == 0.0 && b.arrival_ps.is_sign_positive());
        assert!(r.required_out_ps.is_sign_positive());
        assert!(matches!(ValueState::of(-0.0), ValueState::Value(v) if v.is_sign_positive()));
        // Negative slack stays negative: never rounded to met.
        assert!(r.last().worst_slack().get().unwrap() < 0.0);
    }

    #[test]
    fn min_selection_and_input_order() {
        let d = select_worst(
            Field::Arrival,
            &[(B, 5.0), (CandidateId(2), 5.0), (A, 9.0)],
            false,
        );
        assert_eq!((d.winner, d.ties.clone()), (B, vec![CandidateId(2)]));
        assert_eq!(d.outcome(A), Some(NotWorstMin));
        assert_eq!(d.outcomes[0].0, A);
    }

    #[test]
    fn steps_are_uncomputed_until_reached() {
        let r = run(Gba, &[]);
        assert_eq!(r.snapshots[0].worst_arrival(), ValueState::Uncomputed);
        assert!(!r.snapshots[0].is_synthetic_combo());
        let first_value = r
            .snapshots
            .iter()
            .position(|s| s.worst_slack().get().is_some());
        assert_eq!(first_value, Some(r.events.len()));
    }

    #[test]
    fn scenario_registry() {
        assert_eq!(SCENARIOS.len(), 1);
        assert_eq!(find_scenario(" MERGE ").map(|s| s.id), Some("merge"));
        assert!(find_scenario("nope").is_none());
    }
}
