//! Structured trace events and the immutable [`Run`] they form.

use crate::model::{
    AnalysisMode, Candidate, CandidateId, EventId, FieldDecision, Forwarded, Overrides, Snapshot,
    ValueState,
};

/// One step of a run with its operands; the front end formats the text.
#[derive(Clone, Debug, PartialEq)]
pub enum EventKind {
    /// A candidate reaches the merge pin (a scenario input).
    Input(Candidate),
    /// A worst-case choice of one field.
    Select(FieldDecision),
    /// State `state` leaves the merge pin for the INV.
    Forward {
        state: usize,
        arrival_src: CandidateId,
        slew_src: CandidateId,
        arrival_ps: f64,
        slew_ps: f64,
    },
    /// `delay = 20 + 0.5 * slew`.
    InvDelay {
        state: usize,
        slew_ps: f64,
        delay_ps: f64,
    },
    /// `out = arrival + delay`.
    OutArrival {
        state: usize,
        arrival_ps: f64,
        delay_ps: f64,
        out_ps: f64,
    },
    /// `R(merge) = R(out) - delay`, with this state's own delay.
    Required {
        state: usize,
        required_out_ps: f64,
        delay_ps: f64,
        required_ps: f64,
    },
    /// `slack = R(merge) - arrival`.
    Slack {
        state: usize,
        required_ps: f64,
        arrival_ps: f64,
        slack_ps: f64,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct TraceEvent {
    pub kind: EventKind,
    /// The events whose results this one used, first operand first.
    pub sources: Vec<EventId>,
    /// The active mode's counters after this event.
    pub forwarded_states: usize,
    pub inv_evals: usize,
}

/// One analysis of a scenario, fully computed up front.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub mode: AnalysisMode,
    pub overrides: Overrides,
    pub required_out_ps: f64,
    /// Worst output arrival over every candidate, computed outside the
    /// trace: never counted in `forwarded_states` or `inv_evals`.
    pub reference_worst_ps: f64,
    pub events: Vec<TraceEvent>,
    /// `snapshots[0]` before `events[0]`, `snapshots[i + 1]` after `events[i]`.
    pub snapshots: Vec<Snapshot>,
}

impl Run {
    /// Appends `kind` and the snapshot after it; returns its id.
    pub(crate) fn push(&mut self, kind: EventKind, sources: Vec<EventId>) -> EventId {
        let mut next = self.last().clone();
        next.apply(&kind);
        self.events.push(TraceEvent {
            kind,
            sources,
            forwarded_states: next.forwarded_states,
            inv_evals: next.inv_evals,
        });
        self.snapshots.push(next);
        self.events.len() - 1
    }

    pub fn last(&self) -> &Snapshot {
        self.snapshots
            .last()
            .expect("a run starts with its initial snapshot")
    }
}

impl Snapshot {
    pub(crate) fn apply(&mut self, kind: &EventKind) {
        match *kind {
            EventKind::Input(ref c) => self.candidates.push(c.clone()),
            EventKind::Select(ref d) => self.decisions.push(d.clone()),
            EventKind::Forward {
                arrival_src,
                slew_src,
                arrival_ps,
                slew_ps,
                ..
            } => {
                self.states.push(Forwarded {
                    arrival_src,
                    slew_src,
                    arrival_ps,
                    slew_ps,
                    delay_ps: ValueState::Uncomputed,
                    out_arrival_ps: ValueState::Uncomputed,
                    required_ps: ValueState::Uncomputed,
                    slack_ps: ValueState::Uncomputed,
                });
                self.forwarded_states += 1;
            }
            EventKind::InvDelay {
                state, delay_ps, ..
            } => {
                self.states[state].delay_ps = ValueState::of(delay_ps);
                self.inv_evals += 1;
            }
            EventKind::OutArrival { state, out_ps, .. } => {
                self.states[state].out_arrival_ps = ValueState::of(out_ps);
            }
            EventKind::Required {
                state, required_ps, ..
            } => self.states[state].required_ps = ValueState::of(required_ps),
            EventKind::Slack {
                state, slack_ps, ..
            } => self.states[state].slack_ps = ValueState::of(slack_ps),
        }
    }
}
