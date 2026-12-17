//! The shared Kahn propagation engine: arrival and slew forward per
//! `(pin, edge)` in topological order, then candidate-attributed required
//! times backward and slack, all recorded as an immutable [`DagRun`].

use std::collections::BTreeSet;

use crate::merge::select_worst;
use crate::model::{
    ArcId, CandidateId, Check, DelaySpec, Edge, EventId, Field, FieldDecision, FieldOutcome,
    OverrideKey, Overrides, PinId, PinKind, TimingSense, ValueState,
};
use crate::nldm::NldmEval;

/// The output slew of a fixed or linear delay, which models none.
pub const NO_SLEW: &str = "no slew model";

/// What an arc stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArcKind {
    /// A combinational data arc.
    Comb,
    /// A flip-flop's `D → Q`: not a data arc, so a path ends at `D`.
    FlopDq,
    /// A transparent latch's `D → Q`: not modeled.
    LatchDq,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pin {
    pub name: &'static str,
    pub kind: PinKind,
    /// Launched edges: `(edge, arrival, slew)`.
    pub launch: Vec<(Edge, f64, ValueState)>,
    /// The required time on every edge; `None`: no constraint here.
    pub required_ps: Option<f64>,
}

impl Pin {
    pub fn new(name: &'static str, kind: PinKind) -> Self {
        Self {
            name,
            kind,
            launch: Vec::new(),
            required_ps: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Arc {
    pub from: PinId,
    pub to: PinId,
    pub sense: TimingSense,
    /// The side-input value the arc needs; `None`: always active.
    pub cond: Option<u8>,
    pub kind: ArcKind,
    /// `None`: the pins connect but no timing arc exists.
    pub delay: Option<DelaySpec>,
    /// The output load an NLDM delay looks up.
    pub load_ff: f64,
}

impl Arc {
    /// A positive-unate combinational arc.
    pub fn new(from: u16, to: u16, delay: DelaySpec) -> Self {
        Self {
            from: PinId(from),
            to: PinId(to),
            sense: TimingSense::PositiveUnate,
            cond: None,
            kind: ArcKind::Comb,
            delay: Some(delay),
            load_ff: 0.0,
        }
    }

    fn out_edges(&self, edge: Edge) -> &'static [Edge] {
        use TimingSense::*;
        match (self.sense, edge) {
            (PositiveUnate, Edge::Rise) | (NegativeUnate, Edge::Fall) => &[Edge::Rise],
            (PositiveUnate, Edge::Fall) | (NegativeUnate, Edge::Rise) => &[Edge::Fall],
            (NonUnate, _) => &Edge::ALL,
        }
    }
}

/// What to propagate: pins, arcs, the check and the fixed condition.
#[derive(Clone, Debug, PartialEq)]
pub struct Graph {
    pub pins: Vec<Pin>,
    pub arcs: Vec<Arc>,
    pub check: Check,
    /// The fixed side-input value; `None` enumerates every condition.
    pub cond: Option<u8>,
}

/// A path's stable identity across runs: its launch and the arcs it took.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PathId {
    pub origin: PinId,
    pub edge: Edge,
    /// `(arc, output edge, arc condition)`, launch first.
    pub hops: Vec<(ArcId, Edge, Option<u8>)>,
}

/// One input state of a pin through one arc.
#[derive(Clone, Debug, PartialEq)]
pub struct DagCandidate {
    pub id: CandidateId,
    pub path: PathId,
    pub arc: ArcId,
    pub from_edge: Edge,
    pub edge: Edge,
    /// False when the arc's condition is not the fixed one: never evaluated.
    pub active: bool,
    pub in_arrival: ValueState,
    pub in_slew: ValueState,
    pub delay: ValueState,
    pub nldm: Option<NldmEval>,
    pub arrival: ValueState,
    pub slew: ValueState,
    pub event: EventId,
}

/// A pin's result on one edge.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EdgeState {
    pub arrival: ValueState,
    pub slew: ValueState,
    pub required: ValueState,
    pub slack: ValueState,
    /// The worst-arrival choice among active candidates.
    pub arrival_pick: Option<FieldDecision>,
    pub slew_pick: Option<FieldDecision>,
    /// The representative path.
    pub path: Option<PathId>,
}

impl EdgeState {
    fn all(v: ValueState) -> Self {
        Self {
            arrival: v,
            slew: v,
            required: v,
            slack: v,
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PinView {
    /// Unique data predecessors not settled yet.
    pub remaining: usize,
    pub settled: bool,
    /// By `Edge as usize`: rise, fall.
    pub states: [EdgeState; 2],
    pub candidates: Vec<DagCandidate>,
}

/// `R(successor) - delay` through one evaluated candidate.
#[derive(Clone, Debug, PartialEq)]
pub struct RequiredTerm {
    pub pin: PinId,
    pub edge: Edge,
    pub arc: ArcId,
    pub required_ps: f64,
    pub delay_ps: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DagEventKind {
    /// A scenario input: its override or default.
    Input {
        key: OverrideKey,
        value: ValueState,
        overridden: bool,
    },
    /// One candidate through one arc, or skipped by its condition.
    ArcEval { pin: PinId, cand: Box<DagCandidate> },
    /// A pin's per-edge results (a launch, or choices among its candidates);
    /// its successors' remaining counts drop.
    Settle {
        pin: PinId,
        states: Box<[EdgeState; 2]>,
    },
    /// `R` from the constraint or the successors' terms, and the slack.
    Required {
        pin: PinId,
        edge: Edge,
        terms: Vec<RequiredTerm>,
        pick: Option<FieldDecision>,
        required: ValueState,
        slack: ValueState,
    },
    /// Pins Kahn could not schedule.
    Unscheduled {
        pins: Vec<PinId>,
        reason: &'static str,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct DagEvent {
    pub kind: DagEventKind,
    /// The events whose results this one used, first operand first.
    pub sources: Vec<EventId>,
    /// Remaining predecessor counts this event changed.
    pub remaining: Vec<(PinId, usize)>,
    /// Ready pins after this event, ascending.
    pub ready_queue: Vec<PinId>,
    /// Delay evaluations so far; one NLDM lookup counts once.
    pub arc_evals: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DagSnapshot {
    pub pins: Vec<PinView>,
    pub ready_queue: Vec<PinId>,
    pub arc_evals: usize,
}

/// One propagation of a graph, fully computed up front.
#[derive(Clone, Debug, PartialEq)]
pub struct DagRun {
    pub scenario_id: &'static str,
    pub check: Check,
    pub mode_label: &'static str,
    pub overrides: Overrides,
    pub pins: Vec<Pin>,
    pub arcs: Vec<Arc>,
    pub topo_order: Vec<PinId>,
    pub events: Vec<DagEvent>,
    /// `snapshots[0]` before `events[0]`, `snapshots[i + 1]` after `events[i]`.
    pub snapshots: Vec<DagSnapshot>,
}

impl DagRun {
    pub fn last(&self) -> &DagSnapshot {
        self.snapshots
            .last()
            .expect("a run starts with its initial snapshot")
    }

    fn push(
        &mut self,
        kind: DagEventKind,
        sources: Vec<EventId>,
        remaining: Vec<(PinId, usize)>,
        ready: &BTreeSet<PinId>,
    ) -> EventId {
        let evaluated = matches!(&kind, DagEventKind::ArcEval { cand, .. }
            if matches!(cand.delay, ValueState::Value(_) | ValueState::OutOfRange { .. }));
        let event = DagEvent {
            kind,
            sources,
            remaining,
            ready_queue: ready.iter().copied().collect(),
            arc_evals: self.last().arc_evals + usize::from(evaluated),
        };
        let mut next = self.last().clone();
        next.apply(&event);
        self.snapshots.push(next);
        self.events.push(event);
        self.events.len() - 1
    }
}

impl DagSnapshot {
    pub(crate) fn apply(&mut self, ev: &DagEvent) {
        for &(pin, r) in &ev.remaining {
            self.pins[pin.index()].remaining = r;
        }
        self.ready_queue.clone_from(&ev.ready_queue);
        self.arc_evals = ev.arc_evals;
        match &ev.kind {
            DagEventKind::Input { .. } => {}
            DagEventKind::ArcEval { pin, cand } => {
                self.pins[pin.index()].candidates.push((**cand).clone())
            }
            DagEventKind::Settle { pin, states } => {
                let view = &mut self.pins[pin.index()];
                view.settled = true;
                view.states = (**states).clone();
            }
            DagEventKind::Required {
                pin,
                edge,
                required,
                slack,
                ..
            } => {
                let s = &mut self.pins[pin.index()].states[*edge as usize];
                (s.required, s.slack) = (*required, *slack);
            }
            DagEventKind::Unscheduled { pins, reason } => {
                for pin in pins {
                    let bad = ValueState::Unsupported(reason);
                    self.pins[pin.index()].states = Edge::ALL.map(|_| EdgeState::all(bad));
                }
            }
        }
    }
}

/// Delay, NLDM lookup and output slew of `arc` for an input slew.
fn arc_delay(arc: &Arc, in_slew: ValueState) -> (ValueState, Option<NldmEval>, ValueState) {
    let no_slew = ValueState::Unsupported(NO_SLEW);
    let unsupported = |why| {
        (
            ValueState::Unsupported(why),
            None,
            ValueState::Unsupported(why),
        )
    };
    match (arc.kind, &arc.delay, in_slew) {
        (ArcKind::LatchDq, ..) => unsupported("transparent latch"),
        (_, None, _) => unsupported("missing timing arc"),
        (_, Some(DelaySpec::Fixed(d)), _) => (ValueState::of(*d), None, no_slew),
        (_, Some(DelaySpec::LinearSlew { base_ps, slope }), ValueState::Value(s)) => {
            (ValueState::of(base_ps + slope * s), None, no_slew)
        }
        (_, Some(DelaySpec::Nldm(t)), ValueState::Value(s)) => match t.lookup(s, arc.load_ff) {
            Ok(e) => (ValueState::of(e.delay_ps), Some(e.clone()), e.out_slew),
            Err(bad) => (bad, None, bad),
        },
        // A slew-dependent delay without an input slew.
        (.., bad) => (bad, None, bad),
    }
}

fn launch(pin: &Pin, id: PinId) -> [EdgeState; 2] {
    Edge::ALL.map(|edge| match pin.launch.iter().find(|l| l.0 == edge) {
        Some(&(_, arrival, slew)) => EdgeState {
            arrival: ValueState::of(arrival),
            slew,
            path: Some(PathId {
                origin: id,
                edge,
                hops: Vec::new(),
            }),
            ..EdgeState::default()
        },
        None => EdgeState::all(ValueState::NoPath),
    })
}

/// Worst arrival and slew per edge among a pin's active candidates; a
/// candidate that could not be computed halts the edge with its state.
fn settle(cands: &[DagCandidate], check: Check) -> [EdgeState; 2] {
    let max = check == Check::Setup;
    Edge::ALL.map(|edge| {
        let here: Vec<&DagCandidate> = cands.iter().filter(|c| c.edge == edge).collect();
        let live: Vec<&DagCandidate> = here.iter().copied().filter(|c| c.active).collect();
        let Some(&first) = live.first() else {
            return EdgeState::all(ValueState::NoPath);
        };
        let arrivals: Option<Vec<_>> = live
            .iter()
            .map(|c| c.arrival.get().map(|v| (c.id, v)))
            .collect();
        let Some(arrivals) = arrivals else {
            let bad = live
                .iter()
                .find(|c| c.arrival.get().is_none())
                .unwrap_or(&first);
            return EdgeState {
                arrival: bad.arrival,
                slew: bad.arrival,
                path: Some(bad.path.clone()),
                ..EdgeState::default()
            };
        };
        let mut pick = select_worst(Field::Arrival, &arrivals, max);
        let inactive = here.iter().filter(|c| !c.active);
        pick.outcomes
            .extend(inactive.map(|c| (c.id, FieldOutcome::InactiveCondition)));
        pick.outcomes.sort_by_key(|&(id, _)| id);
        let winner = live.iter().find(|c| c.id == pick.winner).unwrap_or(&first);
        let slews: Vec<_> = live
            .iter()
            .filter_map(|c| c.slew.get().map(|s| (c.id, s)))
            .collect();
        let slew_pick = (!slews.is_empty()).then(|| select_worst(Field::Slew, &slews, max));
        EdgeState {
            arrival: ValueState::of(pick.value_ps()),
            slew: slew_pick
                .as_ref()
                .map_or(winner.slew, |d| ValueState::of(d.value_ps())),
            path: Some(winner.path.clone()),
            arrival_pick: Some(pick),
            slew_pick,
            ..EdgeState::default()
        }
    })
}

/// Propagates `graph`: `inputs` first, then Kahn's order over unique data
/// predecessors (ties to the lowest pin), then required times backward.
pub fn run_dag(
    scenario_id: &'static str,
    mode_label: &'static str,
    overrides: &Overrides,
    inputs: &[(OverrideKey, ValueState)],
    graph: Graph,
) -> DagRun {
    let Graph {
        pins,
        arcs,
        check,
        cond,
    } = graph;
    let n = pins.len();
    let cond_ok = |a: &Arc| a.cond.is_none() || cond.is_none() || a.cond == cond;
    let pin_id = |p: usize| PinId(p as u16);
    let (mut preds, mut succs) = (vec![BTreeSet::new(); n], vec![BTreeSet::new(); n]);
    for a in arcs
        .iter()
        .filter(|a| a.kind != ArcKind::FlopDq && cond_ok(a))
    {
        preds[a.to.index()].insert(a.from);
        succs[a.from.index()].insert(a.to);
    }
    let mut remaining: Vec<usize> = preds.iter().map(BTreeSet::len).collect();
    let mut ready: BTreeSet<PinId> = (0..n).filter(|&p| remaining[p] == 0).map(pin_id).collect();
    let first = DagSnapshot {
        pins: remaining
            .iter()
            .map(|&remaining| PinView {
                remaining,
                ..PinView::default()
            })
            .collect(),
        ready_queue: ready.iter().copied().collect(),
        arc_evals: 0,
    };
    let mut run = DagRun {
        scenario_id,
        check,
        mode_label,
        overrides: overrides.clone(),
        pins: pins.clone(),
        arcs: arcs.clone(),
        topo_order: Vec::new(),
        events: Vec::new(),
        snapshots: vec![first],
    };
    for &(key, value) in inputs {
        let overridden = overrides.contains_key(&key);
        let kind = DagEventKind::Input {
            key,
            value,
            overridden,
        };
        run.push(kind, Vec::new(), Vec::new(), &ready);
    }

    let mut settled_at = vec![0; n];
    while let Some(pin) = ready.pop_first() {
        run.topo_order.push(pin);
        let p = pin.index();
        let (states, sources) = if pins[p].launch.is_empty() {
            let mut evals = Vec::new();
            let incoming = arcs.iter().enumerate();
            for (a, arc) in incoming.filter(|(_, a)| a.to == pin && a.kind != ArcKind::FlopDq) {
                let from = arc.from.index();
                // Only an inactive arc can come from a pin not settled yet.
                if !run.last().pins[from].settled {
                    continue;
                }
                for from_edge in Edge::ALL {
                    let state = run.last().pins[from].states[from_edge as usize].clone();
                    if state.arrival == ValueState::NoPath {
                        continue;
                    }
                    for &edge in arc.out_edges(from_edge) {
                        let active = cond_ok(arc);
                        let (delay, nldm, slew, arrival) = match (active, state.arrival) {
                            (false, _) => Default::default(),
                            (true, ValueState::Value(x)) => {
                                let (delay, nldm, slew) = arc_delay(arc, state.slew);
                                let arrival = match delay {
                                    ValueState::Value(d) => ValueState::of(x + d),
                                    bad => bad,
                                };
                                (delay, nldm, slew, arrival)
                            }
                            (true, bad) => (ValueState::Uncomputed, None, bad, bad),
                        };
                        let mut path = state.path.clone().unwrap_or(PathId {
                            origin: arc.from,
                            edge: from_edge,
                            hops: Vec::new(),
                        });
                        path.hops.push((ArcId(a as u16), edge, arc.cond));
                        let cand = DagCandidate {
                            id: CandidateId(run.last().pins[p].candidates.len() as u8),
                            path,
                            arc: ArcId(a as u16),
                            from_edge,
                            edge,
                            active,
                            in_arrival: state.arrival,
                            in_slew: state.slew,
                            delay,
                            nldm,
                            arrival,
                            slew,
                            event: run.events.len(),
                        };
                        let kind = DagEventKind::ArcEval {
                            pin,
                            cand: Box::new(cand),
                        };
                        evals.push(run.push(kind, vec![settled_at[from]], Vec::new(), &ready));
                    }
                }
            }
            (settle(&run.last().pins[p].candidates, check), evals)
        } else {
            (launch(&pins[p], pin), Vec::new())
        };
        let mut changed = Vec::new();
        for &s in &succs[p] {
            remaining[s.index()] -= 1;
            changed.push((s, remaining[s.index()]));
            if remaining[s.index()] == 0 {
                ready.insert(s);
            }
        }
        let states = Box::new(states);
        settled_at[p] = run.push(
            DagEventKind::Settle { pin, states },
            sources,
            changed,
            &ready,
        );
    }
    let stuck: Vec<PinId> = (0..n)
        .filter(|&p| !run.last().pins[p].settled)
        .map(pin_id)
        .collect();
    if !stuck.is_empty() {
        let kind = DagEventKind::Unscheduled {
            pins: stuck,
            reason: "combinational cycle",
        };
        run.push(kind, Vec::new(), Vec::new(), &ready);
    }

    let mut required_at = vec![[0; 2]; n];
    for pin in run.topo_order.clone().into_iter().rev() {
        let p = pin.index();
        for edge in Edge::ALL {
            let arrival = run.last().pins[p].states[edge as usize].arrival;
            if arrival == ValueState::NoPath {
                continue;
            }
            let (mut terms, mut term_sources, mut blocked) = (Vec::new(), Vec::new(), None);
            if arrival.get().is_some() && pins[p].required_ps.is_none() {
                // A successor Kahn never reached blocks with its own state.
                for s in succs[p].iter().map(|s| &run.last().pins[s.index()]) {
                    if !s.settled {
                        blocked.get_or_insert(s.states[edge as usize].arrival);
                    }
                }
                for (w, view) in run.last().pins.iter().enumerate() {
                    let from_here = |c: &&DagCandidate| {
                        c.active && arcs[usize::from(c.arc.0)].from == pin && c.from_edge == edge
                    };
                    for c in view.candidates.iter().filter(from_here) {
                        match (view.states[c.edge as usize].required, c.delay) {
                            (ValueState::Value(r), ValueState::Value(d)) => {
                                terms.push(RequiredTerm {
                                    pin: pin_id(w),
                                    edge: c.edge,
                                    arc: c.arc,
                                    required_ps: r,
                                    delay_ps: d,
                                });
                                term_sources.push([required_at[w][c.edge as usize], c.event]);
                            }
                            (ValueState::Unconstrained | ValueState::NoPath, _) => {}
                            (ValueState::Value(_), bad) | (bad, _) => {
                                blocked.get_or_insert(bad);
                            }
                        }
                    }
                }
            }
            let (required, pick) = match (arrival, pins[p].required_ps, blocked) {
                (ValueState::Value(_), Some(r), _) => (ValueState::of(r), None),
                (ValueState::Value(_), None, Some(bad)) => (bad, None),
                (ValueState::Value(_), None, None) if terms.is_empty() => {
                    (ValueState::Unconstrained, None)
                }
                (ValueState::Value(_), None, None) => {
                    let ops: Vec<_> = (terms.iter().enumerate())
                        .map(|(i, t)| (CandidateId(i as u8), t.required_ps - t.delay_ps))
                        .collect();
                    let pick = select_worst(Field::Required, &ops, check == Check::Hold);
                    (ValueState::of(pick.value_ps()), Some(pick))
                }
                (bad, ..) => (bad, None),
            };
            let slack = match (arrival, required) {
                (ValueState::Value(a), ValueState::Value(r)) => {
                    ValueState::of(if check == Check::Setup { r - a } else { a - r })
                }
                (ValueState::Value(_), other) => other,
                (bad, _) => bad,
            };
            // The deciding term's events first, then the others, then the arrival.
            let first = pick.as_ref().map_or(0, |d| usize::from(d.winner.0));
            let rest = (term_sources.iter().enumerate()).filter(|&(i, _)| i != first);
            let mut sources: Vec<EventId> = term_sources
                .get(first)
                .into_iter()
                .flatten()
                .copied()
                .collect();
            sources.extend(rest.flat_map(|(_, s)| s.iter().copied()));
            sources.push(settled_at[p]);
            let kind = DagEventKind::Required {
                pin,
                edge,
                terms,
                pick,
                required,
                slack,
            };
            required_at[p][edge as usize] = run.push(kind, sources, Vec::new(), &ready);
        }
    }
    run
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge::inv_delay_ps;
    use crate::model::Edge::{Fall, Rise};
    use crate::model::PinKind::*;
    use crate::model::TimingSense::*;
    use ValueState::{NoPath, Uncomputed, Unconstrained, Unsupported, Value};

    fn source(name: &'static str, rise: f64, fall: f64, slew: ValueState) -> Pin {
        Pin {
            launch: vec![(Rise, rise, slew), (Fall, fall, slew)],
            ..Pin::new(name, PrimaryInput)
        }
    }

    fn fixed(from: u16, to: u16, ps: f64) -> Arc {
        Arc::new(from, to, DelaySpec::Fixed(ps))
    }

    fn run(pins: Vec<Pin>, arcs: Vec<Arc>, cond: Option<u8>) -> DagRun {
        let graph = Graph {
            pins,
            arcs,
            check: Check::Setup,
            cond,
        };
        let r = run_dag("test", "test", &Overrides::new(), &[], graph);
        for (i, ev) in r.events.iter().enumerate() {
            let mut s = r.snapshots[i].clone();
            s.apply(ev);
            assert_eq!(s, r.snapshots[i + 1], "event {i} replays");
            assert!(ev.sources.iter().all(|&src| src < i));
        }
        r
    }

    fn at(r: &DagRun, pin: usize) -> [ValueState; 2] {
        r.last().pins[pin].states.each_ref().map(|s| s.arrival)
    }

    fn unscheduled(r: &DagRun) -> bool {
        (r.events.iter()).any(|e| matches!(e.kind, DagEventKind::Unscheduled { .. }))
    }

    #[test]
    fn unateness_maps_edges() {
        let with = |sense| {
            let pins = vec![
                source("I", 0.0, 10.0, Unsupported(NO_SLEW)),
                Pin::new("O", PrimaryOutput),
            ];
            run(
                pins,
                vec![Arc {
                    sense,
                    ..fixed(0, 1, 5.0)
                }],
                None,
            )
        };
        assert_eq!(at(&with(PositiveUnate), 1), [Value(5.0), Value(15.0)]);
        assert_eq!(at(&with(NegativeUnate), 1), [Value(15.0), Value(5.0)]);
        // Either input edge reaches both output edges; setup keeps the later.
        let non = with(NonUnate);
        assert_eq!(at(&non, 1), [Value(15.0), Value(15.0)]);
        assert_eq!(
            (non.last().pins[1].candidates.len(), non.last().arc_evals),
            (4, 4)
        );
    }

    /// XOR `A → Z`: positive unate when side input B = 0, negative when B = 1.
    fn xor(cond: Option<u8>) -> DagRun {
        let pins = vec![
            source("A", 0.0, 10.0, Unsupported(NO_SLEW)),
            Pin::new("Z", PrimaryOutput),
        ];
        let arcs = vec![
            Arc {
                cond: Some(0),
                ..fixed(0, 1, 5.0)
            },
            Arc {
                sense: NegativeUnate,
                cond: Some(1),
                ..fixed(0, 1, 7.0)
            },
        ];
        run(pins, arcs, cond)
    }

    #[test]
    fn xor_condition_fixed_and_enumerated() {
        let b0 = xor(Some(0));
        assert_eq!(at(&b0, 1), [Value(5.0), Value(15.0)]);
        let z = &b0.last().pins[1];
        let rise = z.states[0].arrival_pick.as_ref().unwrap();
        let inactive = z
            .candidates
            .iter()
            .find(|c| !c.active && c.edge == Rise)
            .unwrap();
        assert_eq!(
            rise.outcome(inactive.id),
            Some(FieldOutcome::InactiveCondition)
        );
        assert_eq!((inactive.delay, inactive.arrival), (Uncomputed, Uncomputed));
        assert_eq!(b0.last().arc_evals, 2, "inactive arcs are not evaluated");
        assert_eq!(at(&xor(Some(1)), 1), [Value(17.0), Value(7.0)]);
        // Enumerated: both conditions compete, each path naming its own.
        let both = xor(None);
        assert_eq!(at(&both, 1), [Value(17.0), Value(15.0)]);
        assert_eq!(both.last().arc_evals, 4);
        let path = both.last().pins[1].states[0].path.clone().unwrap();
        assert_eq!(
            (path.edge, path.hops),
            (Fall, vec![(ArcId(1), Rise, Some(1))])
        );
    }

    #[test]
    fn kahn_counts_unique_predecessors_once() {
        // Two parallel arcs A → Z count as one predecessor.
        let r = xor(None);
        assert_eq!(r.snapshots[0].pins[1].remaining, 1);
        assert_eq!(r.snapshots[0].ready_queue, [PinId(0)]);
        let settle_a = r
            .events
            .iter()
            .find(|e| matches!(e.kind, DagEventKind::Settle { pin: PinId(0), .. }));
        let settle_a = settle_a.unwrap();
        assert_eq!(
            (settle_a.remaining.clone(), settle_a.ready_queue.clone()),
            (vec![(PinId(1), 0)], vec![PinId(1)])
        );
        assert_eq!(r.topo_order, [PinId(0), PinId(1)]);
    }

    /// `A → Z → W` with `W → Z` only when B = 1.
    fn loop_back(cond: Option<u8>) -> DagRun {
        let pins = vec![
            source("A", 0.0, 0.0, Unsupported(NO_SLEW)),
            Pin::new("Z", Internal),
            Pin::new("W", Internal),
        ];
        let back = Arc {
            cond: Some(1),
            ..fixed(2, 1, 1.0)
        };
        run(pins, vec![fixed(0, 1, 5.0), fixed(1, 2, 5.0), back], cond)
    }

    #[test]
    fn inactive_arc_does_not_deadlock_but_a_cycle_is_unsupported() {
        let open = loop_back(Some(0));
        assert!(!unscheduled(&open));
        assert_eq!(at(&open, 2), [Value(10.0), Value(10.0)]);
        let cycle = loop_back(None);
        assert!(unscheduled(&cycle));
        let bad = Unsupported("combinational cycle");
        for pin in [1, 2] {
            assert_eq!(at(&cycle, pin), [bad, bad]);
            assert_eq!(cycle.last().pins[pin].states[0].slack, bad);
        }
        assert_eq!(at(&cycle, 0), [Value(0.0), Value(0.0)]);
        // Upstream of the cycle is blocked too, never unconstrained.
        assert_eq!(cycle.last().pins[0].states[0].slack, bad);
    }

    #[test]
    fn same_flop_path_stops_at_d() {
        let pins = vec![
            Pin {
                launch: vec![(Rise, 0.0, Unsupported(NO_SLEW))],
                ..Pin::new("FF0/Q", LaunchQ)
            },
            Pin::new("X", Internal),
            Pin {
                required_ps: Some(100.0),
                ..Pin::new("FF0/D", CaptureD)
            },
        ];
        let dq = Arc {
            kind: ArcKind::FlopDq,
            ..fixed(2, 0, 25.0)
        };
        let r = run(pins, vec![fixed(0, 1, 30.0), fixed(1, 2, 40.0), dq], None);
        assert!(!unscheduled(&r));
        assert_eq!(r.topo_order, [PinId(0), PinId(1), PinId(2)]);
        let d = &r.last().pins[2].states[0];
        assert_eq!(
            (d.arrival, d.required, d.slack),
            (Value(70.0), Value(100.0), Value(30.0))
        );
        assert_eq!(r.last().pins[0].states[0].required, Value(30.0));
    }

    #[test]
    fn latch_and_missing_arc_are_unsupported_never_zero() {
        let chain = |middle: Arc| {
            let pins = vec![
                source("IN", 0.0, 0.0, Unsupported(NO_SLEW)),
                Pin::new("L/D", Internal),
                Pin::new("L/Q", Internal),
                Pin::new("OUT", PrimaryOutput),
            ];
            run(
                pins,
                vec![fixed(0, 1, 10.0), middle, fixed(2, 3, 10.0)],
                None,
            )
        };
        let latch = chain(Arc {
            kind: ArcKind::LatchDq,
            ..fixed(1, 2, 5.0)
        });
        let why = Unsupported("transparent latch");
        assert_eq!((at(&latch, 2), at(&latch, 3)), ([why, why], [why, why]));
        let missing = chain(Arc {
            delay: None,
            ..fixed(1, 2, 0.0)
        });
        let why = Unsupported("missing timing arc");
        assert_eq!(at(&missing, 3), [why, why]);
        assert_eq!(missing.last().pins[3].states[0].slack, why);
        assert_eq!(missing.last().arc_evals, 2, "IN → L/D only, both edges");
    }

    #[test]
    fn unreached_pins_have_no_path() {
        let pins = vec![
            source("A", 0.0, 0.0, Unsupported(NO_SLEW)),
            Pin::new("Y", Internal),
            Pin::new("Z", PrimaryOutput),
        ];
        let r = run(pins, vec![fixed(1, 2, 5.0)], None);
        for pin in [1, 2] {
            let s = &r.last().pins[pin].states[0];
            assert_eq!((s.arrival, s.required, s.slack), (NoPath, NoPath, NoPath));
        }
        assert_eq!(r.last().pins[0].states[0].slack, Unconstrained);
    }

    #[test]
    fn linear_slew_matches_the_merge_inv_and_invents_no_slew() {
        let pins = vec![
            source("IN", 0.0, 0.0, Value(80.0)),
            Pin::new("INV", Internal),
            Pin::new("OUT", PrimaryOutput),
        ];
        let inv = DelaySpec::LinearSlew {
            base_ps: 20.0,
            slope: 0.5,
        };
        let r = run(
            pins,
            vec![Arc::new(0, 1, inv.clone()), Arc::new(1, 2, inv)],
            None,
        );
        let s = &r.last().pins[1].states[0];
        assert_eq!(
            (s.arrival, s.slew),
            (Value(inv_delay_ps(80.0)), Unsupported(NO_SLEW))
        );
        assert_eq!(at(&r, 2)[0], Unsupported(NO_SLEW));
    }
}
