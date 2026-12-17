//! Pinned run A against active run B: facts aligned by stable keys (never
//! event indices or display text) and listed in causal order, so the first
//! entry is the first divergence.

use std::collections::{BTreeMap, BTreeSet};

use crate::engine::{DagEventKind, DagRun, PathId};
use crate::merge::input_value;
use crate::model::{CandidateId, Check, Edge, EventId, Field, OverrideKey, PinId, ValueState};
use crate::trace::{EventKind, Run};

/// The active run of any scenario.
#[derive(Clone, Debug, PartialEq)]
pub enum ScenarioRun {
    Merge(Run),
    Dag(DagRun),
}

impl ScenarioRun {
    pub fn mode_label(&self) -> &'static str {
        match self {
            Self::Merge(r) => r.mode.label(),
            Self::Dag(r) => r.mode_label,
        }
    }
}

/// Causal order: inputs, forward (topological), backward (reverse), slack.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Phase {
    Inputs,
    Forward,
    Backward,
    Slack,
}

/// What differs at a site, in causal order within it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DiffField {
    Input,
    ActiveCondition,
    TableCoords,
    Delay,
    Arrival,
    Slew,
    WinnerOrTies,
    Required,
    Slack,
}

/// A candidate's identity across runs.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum CandKey {
    /// A `merge` state: where its arrival and its slew came from.
    Merge {
        arrival: CandidateId,
        slew: CandidateId,
    },
    Path(PathId),
}

/// Where a fact lives; candidates sort before their pin's summary.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Site {
    Input(OverrideKey),
    Candidate {
        pin: PinId,
        key: CandKey,
    },
    Pin {
        pin: PinId,
        edge: Edge,
        check: Check,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum DiffValue {
    State(ValueState),
    Active(bool),
    /// Lower slew row, lower load column and the weights `u`, `v`.
    Coords {
        row: usize,
        col: usize,
        u: f64,
        v: f64,
    },
    Winner {
        winner: CandKey,
        ties: Vec<CandKey>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct DiffEntry {
    pub phase: Phase,
    pub site: Site,
    pub field: DiffField,
    /// `None`: no such fact on that side.
    pub a_value: Option<DiffValue>,
    pub b_value: Option<DiffValue>,
    /// The event that computed it on each side.
    pub a_step: Option<EventId>,
    pub b_step: Option<EventId>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DiffReport {
    /// `(A, B)` mode labels when they differ.
    pub mode: Option<(&'static str, &'static str)>,
    /// Causal order: `entries[0]` is the first divergence.
    pub entries: Vec<DiffEntry>,
}

struct Fact {
    at: (Phase, usize),
    value: DiffValue,
    step: Option<EventId>,
}

#[derive(Default)]
struct Facts(BTreeMap<(Site, DiffField), Fact>);

impl Facts {
    fn put(
        &mut self,
        at: (Phase, usize),
        site: &Site,
        field: DiffField,
        value: DiffValue,
        step: Option<EventId>,
    ) {
        self.0
            .insert((site.clone(), field), Fact { at, value, step });
    }
}

fn state(v: ValueState) -> DiffValue {
    DiffValue::State(v)
}

fn of(v: f64) -> DiffValue {
    DiffValue::State(ValueState::of(v))
}

fn dag_facts(r: &DagRun) -> Facts {
    let mut f = Facts::default();
    let n = r.topo_order.len();
    let pos = |p: PinId| r.topo_order.iter().position(|&q| q == p).unwrap_or(n);
    let (mut settled, mut required) = (BTreeMap::new(), BTreeMap::new());
    for (i, ev) in r.events.iter().enumerate() {
        match &ev.kind {
            DagEventKind::Input { key, value, .. } => {
                let site = Site::Input(*key);
                f.put(
                    (Phase::Inputs, 0),
                    &site,
                    DiffField::Input,
                    state(*value),
                    Some(i),
                );
            }
            DagEventKind::Settle { pin, .. } => _ = settled.insert(*pin, i),
            DagEventKind::Required { pin, edge, .. } => _ = required.insert((*pin, *edge), i),
            _ => {}
        }
    }
    for (p, view) in r.last().pins.iter().enumerate() {
        let pin = PinId(p as u16);
        let fwd = (Phase::Forward, pos(pin));
        let key = |id: CandidateId| {
            let c = view.candidates.iter().find(|c| c.id == id);
            c.map(|c| CandKey::Path(c.path.clone()))
        };
        for c in &view.candidates {
            let site = Site::Candidate {
                pin,
                key: CandKey::Path(c.path.clone()),
            };
            let step = Some(c.event);
            f.put(
                fwd,
                &site,
                DiffField::ActiveCondition,
                DiffValue::Active(c.active),
                step,
            );
            if let Some(e) = &c.nldm {
                let (row, col, u, v) = (e.row, e.col, e.u, e.v);
                let coords = DiffValue::Coords { row, col, u, v };
                f.put(fwd, &site, DiffField::TableCoords, coords, step);
            }
            f.put(fwd, &site, DiffField::Delay, state(c.delay), step);
            f.put(fwd, &site, DiffField::Arrival, state(c.arrival), step);
            f.put(fwd, &site, DiffField::Slew, state(c.slew), step);
        }
        for edge in Edge::ALL {
            let s = &view.states[edge as usize];
            if s.arrival == ValueState::NoPath {
                continue;
            }
            let site = Site::Pin {
                pin,
                edge,
                check: r.check,
            };
            let step = settled.get(&pin).copied();
            f.put(fwd, &site, DiffField::Arrival, state(s.arrival), step);
            f.put(fwd, &site, DiffField::Slew, state(s.slew), step);
            if let Some(d) = &s.arrival_pick {
                let ties = d.ties.iter().filter_map(|&t| key(t)).collect();
                if let Some(winner) = key(d.winner) {
                    let w = DiffValue::Winner { winner, ties };
                    f.put(fwd, &site, DiffField::WinnerOrTies, w, step);
                }
            }
            let step = required.get(&(pin, edge)).copied();
            let back = (Phase::Backward, n - pos(pin));
            f.put(back, &site, DiffField::Required, state(s.required), step);
            let slack = (Phase::Slack, pos(pin));
            f.put(slack, &site, DiffField::Slack, state(s.slack), step);
        }
    }
    f
}

/// `merge` facts: pins `A`, `B`, `merge`, `out` are 0 to 3, forwarded
/// states are candidates at `out`.
fn merge_facts(r: &Run) -> Facts {
    let mut f = Facts::default();
    let last = r.last();
    let key = |arrival, slew| CandKey::Merge { arrival, slew };
    let same = |ids: &[CandidateId]| ids.iter().map(|&t| key(t, t)).collect();
    let pin = |p: u16, edge| Site::Pin {
        pin: PinId(p),
        edge,
        check: Check::Setup,
    };
    let required = r
        .events
        .iter()
        .position(|e| matches!(e.kind, EventKind::Required { .. }));
    let b_input = last.candidate(CandidateId(1)).map(|c| c.from_event);
    for k in [
        OverrideKey::RequiredPs,
        OverrideKey::BArrivalPs,
        OverrideKey::BSlewPs,
    ] {
        let step = if k == OverrideKey::RequiredPs {
            required
        } else {
            b_input
        };
        let value = of(input_value(&r.overrides, k));
        f.put(
            (Phase::Inputs, 0),
            &Site::Input(k),
            DiffField::Input,
            value,
            step,
        );
    }
    let mut states = Vec::new();
    let cand = |states: &[CandKey], state: usize| Site::Candidate {
        pin: PinId(3),
        key: states[state].clone(),
    };
    for (i, ev) in r.events.iter().enumerate() {
        let step = Some(i);
        match &ev.kind {
            EventKind::Input(c) => {
                let at = (Phase::Forward, usize::from(c.id.0));
                let site = pin(u16::from(c.id.0), Edge::Rise);
                f.put(at, &site, DiffField::Arrival, of(c.arrival_ps), step);
                f.put(at, &site, DiffField::Slew, of(c.slew_ps), step);
            }
            EventKind::Select(d) if d.field == Field::Slew => {
                let site = pin(2, Edge::Rise);
                f.put(
                    (Phase::Forward, 2),
                    &site,
                    DiffField::Slew,
                    of(d.value_ps()),
                    step,
                );
            }
            EventKind::Select(d) if d.field == Field::Arrival => {
                let (at, site) = ((Phase::Forward, 2), pin(2, Edge::Rise));
                f.put(at, &site, DiffField::Arrival, of(d.value_ps()), step);
                let winner = key(d.winner, d.winner);
                let w = DiffValue::Winner {
                    winner,
                    ties: same(&d.ties),
                };
                f.put(at, &site, DiffField::WinnerOrTies, w, step);
            }
            EventKind::Forward {
                arrival_src,
                slew_src,
                ..
            } => states.push(key(*arrival_src, *slew_src)),
            EventKind::InvDelay {
                state, delay_ps, ..
            } => {
                let site = cand(&states, *state);
                f.put(
                    (Phase::Forward, 3),
                    &site,
                    DiffField::Delay,
                    of(*delay_ps),
                    step,
                );
            }
            EventKind::OutArrival { state, out_ps, .. } => {
                let site = cand(&states, *state);
                f.put(
                    (Phase::Forward, 3),
                    &site,
                    DiffField::Arrival,
                    of(*out_ps),
                    step,
                );
            }
            EventKind::Required {
                state, required_ps, ..
            } => {
                let site = cand(&states, *state);
                f.put(
                    (Phase::Backward, 0),
                    &site,
                    DiffField::Required,
                    of(*required_ps),
                    step,
                );
            }
            EventKind::Slack {
                state, slack_ps, ..
            } => {
                let site = cand(&states, *state);
                f.put(
                    (Phase::Slack, 3),
                    &site,
                    DiffField::Slack,
                    of(*slack_ps),
                    step,
                );
            }
            EventKind::Select(_) => {}
        }
    }
    let out = pin(3, Edge::Fall);
    let out_step = r.events.iter().rposition(|e| match &e.kind {
        EventKind::Select(d) => d.field == Field::OutArrival,
        kind => matches!(kind, EventKind::OutArrival { .. }),
    });
    if let Some(s) = last.selected_state() {
        let at = (Phase::Forward, 3);
        f.put(
            at,
            &out,
            DiffField::Arrival,
            state(last.worst_arrival()),
            out_step,
        );
        let ties = last
            .decision(Field::OutArrival)
            .map_or(Vec::new(), |d| same(&d.ties));
        let winner = key(s.arrival_src, s.slew_src);
        let w = DiffValue::Winner { winner, ties };
        f.put(at, &out, DiffField::WinnerOrTies, w, out_step);
    }
    let last_step = r.events.len().checked_sub(1);
    f.put(
        (Phase::Slack, 3),
        &out,
        DiffField::Slack,
        state(last.worst_slack()),
        last_step,
    );
    f
}

/// Every fact that differs between `a` and `b` (runs of one scenario),
/// in causal order; the cursor plays no part.
pub fn diff_runs(a: &ScenarioRun, b: &ScenarioRun) -> DiffReport {
    let facts = |r: &ScenarioRun| match r {
        ScenarioRun::Merge(r) => merge_facts(r),
        ScenarioRun::Dag(r) => dag_facts(r),
    };
    let (fa, fb) = (facts(a), facts(b));
    let keys: BTreeSet<&(Site, DiffField)> = fa.0.keys().chain(fb.0.keys()).collect();
    let mut entries: Vec<((Phase, usize), DiffEntry)> = (keys.into_iter())
        .filter_map(|k| {
            let (x, y) = (fa.0.get(k), fb.0.get(k));
            if x.map(|f| &f.value) == y.map(|f| &f.value) {
                return None;
            }
            let at = y.or(x)?.at;
            let entry = DiffEntry {
                phase: at.0,
                site: k.0.clone(),
                field: k.1,
                a_value: x.map(|f| f.value.clone()),
                b_value: y.map(|f| f.value.clone()),
                a_step: x.and_then(|f| f.step),
                b_step: y.and_then(|f| f.step),
            };
            Some((at, entry))
        })
        .collect();
    entries.sort_by(|(p, e), (q, g)| (p, &e.site, e.field).cmp(&(q, &g.site, g.field)));
    let (ma, mb) = (a.mode_label(), b.mode_label());
    DiffReport {
        mode: (ma != mb).then_some((ma, mb)),
        entries: entries.into_iter().map(|(_, e)| e).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge::merge_run;
    use crate::model::{AnalysisMode, Override, Overrides};
    use crate::scenarios::dag_run;

    fn merge(mode: AnalysisMode, edits: &[(OverrideKey, f64)]) -> ScenarioRun {
        let o: Overrides = edits
            .iter()
            .map(|&(k, v)| (k, Override::Value(v)))
            .collect();
        ScenarioRun::Merge(merge_run(mode, &o))
    }

    fn nldm(load1: f64) -> ScenarioRun {
        let o = Overrides::from([(OverrideKey::Load1Ff, Override::Value(load1))]);
        ScenarioRun::Dag(dag_run("nldm", 2, &o).unwrap())
    }

    fn cand(arrival: u8, slew: u8) -> CandKey {
        CandKey::Merge {
            arrival: CandidateId(arrival),
            slew: CandidateId(slew),
        }
    }

    /// Entries at candidate `key`: (field, a present, b present).
    fn at(report: &DiffReport, key: &CandKey) -> Vec<(DiffField, bool, bool)> {
        (report.entries.iter())
            .filter(|e| matches!(&e.site, Site::Candidate { key: k, .. } if k == key))
            .map(|e| (e.field, e.a_step.is_some(), e.b_step.is_some()))
            .collect()
    }

    #[test]
    fn identical_runs_agree() {
        let runs = [
            merge(AnalysisMode::GbaIndependentMax, &[]),
            ScenarioRun::Dag(dag_run("prop-dag", 1, &Overrides::new()).unwrap()),
            nldm(10.0),
        ];
        for r in runs {
            assert_eq!(diff_runs(&r, &r.clone()), DiffReport::default());
        }
    }

    #[test]
    fn gba_vs_pba_all_unions_candidates() {
        let d = diff_runs(
            &merge(AnalysisMode::GbaIndependentMax, &[]),
            &merge(AnalysisMode::PbaAll, &[]),
        );
        assert_eq!(d.mode, Some(("GBA independent max", "PBA all paths")));
        let only = |a, b| {
            vec![
                (DiffField::Delay, a, b),
                (DiffField::Arrival, a, b),
                (DiffField::Required, a, b),
                (DiffField::Slack, a, b),
            ]
        };
        assert_eq!(
            at(&d, &cand(0, 1)),
            only(true, false),
            "synthetic state only in A"
        );
        assert_eq!(at(&d, &cand(0, 0)), only(false, true));
        assert_eq!(at(&d, &cand(1, 1)), only(false, true));
        let out = |field| {
            let e = d
                .entries
                .iter()
                .find(|e| e.field == field && matches!(e.site, Site::Pin { pin: PinId(3), .. }));
            e.map(|e| (e.a_value.clone(), e.b_value.clone()))
        };
        assert_eq!(
            out(DiffField::Arrival),
            Some((Some(of(160.0)), Some(of(150.0))))
        );
        assert_eq!(out(DiffField::Slack), Some((Some(of(-5.0)), Some(of(5.0)))));
        assert!(out(DiffField::WinnerOrTies).is_some());
    }

    #[test]
    fn b_slew_edit_keeps_the_winner() {
        let gba = AnalysisMode::GbaIndependentMax;
        let d = diff_runs(
            &merge(gba, &[]),
            &merge(gba, &[(OverrideKey::BSlewPs, 70.0)]),
        );
        assert_eq!(d.mode, None);
        let first = &d.entries[0];
        assert_eq!(
            (first.phase, &first.site),
            (Phase::Inputs, &Site::Input(OverrideKey::BSlewPs))
        );
        assert_eq!((first.a_step, first.b_step), (Some(1), Some(1)));
        assert!(d.entries.iter().all(|e| e.field != DiffField::WinnerOrTies));
        let synthetic = d.entries.iter().find(|e| {
            e.site
                == Site::Candidate {
                    pin: PinId(3),
                    key: cand(0, 1),
                }
        });
        let delay = synthetic.unwrap();
        assert_eq!(
            (delay.field, delay.a_value.clone(), delay.b_value.clone()),
            (DiffField::Delay, Some(of(60.0)), Some(of(55.0)))
        );
    }

    #[test]
    fn subset_vs_all_is_one_sided() {
        let d = diff_runs(
            &merge(AnalysisMode::PbaWorstArrivalOnly, &[]),
            &merge(AnalysisMode::PbaAll, &[]),
        );
        assert!(at(&d, &cand(0, 0)).is_empty(), "A's own path agrees");
        let b = d
            .entries
            .iter()
            .find(|e| matches!(&e.site, Site::Candidate { key, .. } if *key == cand(1, 1)));
        let b = b.unwrap();
        assert_eq!((b.a_step, b.a_value.clone()), (None, None));
        assert!(b.b_step.is_some());
    }

    #[test]
    fn nldm_first_divergence_precedes_the_winner_flip() {
        let d = diff_runs(&nldm(10.0), &nldm(15.0));
        let first = &d.entries[0];
        assert_eq!(first.site, Site::Input(OverrideKey::Load1Ff));
        assert_eq!(
            (first.a_value.clone(), first.b_value.clone()),
            (Some(of(10.0)), Some(of(15.0)))
        );
        let forward = d
            .entries
            .iter()
            .find(|e| e.phase == Phase::Forward)
            .unwrap();
        assert!(
            matches!(forward.site, Site::Candidate { pin: PinId(2), .. }),
            "N1 first"
        );
        assert_eq!(forward.field, DiffField::TableCoords);
        let flip = d
            .entries
            .iter()
            .position(|e| e.field == DiffField::WinnerOrTies)
            .unwrap();
        let stage2 = d.entries.iter().position(|e| {
            e.field == DiffField::Delay && matches!(e.site, Site::Candidate { pin: PinId(1), .. })
        });
        assert!(stage2.unwrap() < flip);
        let e = &d.entries[flip];
        assert!(e.b_step > e.a_step.map(|_| 0));
        let out = d
            .entries
            .iter()
            .find(|e| {
                e.field == DiffField::Arrival && matches!(e.site, Site::Pin { pin: PinId(1), .. })
            })
            .unwrap();
        assert_eq!(
            (out.a_value.clone(), out.b_value.clone()),
            (Some(of(50.0)), Some(of(53.625)))
        );
    }
}
