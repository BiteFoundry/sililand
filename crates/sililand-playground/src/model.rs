//! Values, inputs, candidates and per-field decisions.

use std::collections::BTreeMap;

/// Index of a [`crate::TraceEvent`] in its [`crate::Run`].
pub type EventId = usize;

/// `v` with `-0.0` turned into `0.0`.
pub fn normalize(v: f64) -> f64 {
    if v == 0.0 { 0.0 } else { v }
}

/// A quantity the trace has not reached yet, or its value.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ValueState {
    #[default]
    Uncomputed,
    Value(f64),
}

impl ValueState {
    /// `Value(v)`, `-0.0` normalized.
    pub fn of(v: f64) -> Self {
        Self::Value(normalize(v))
    }

    pub fn get(self) -> Option<f64> {
        match self {
            Self::Value(v) => Some(v),
            Self::Uncomputed => None,
        }
    }
}

/// An editable input of the `merge` scenario.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum OverrideKey {
    RequiredPs,
    BArrivalPs,
    BSlewPs,
}

impl OverrideKey {
    pub const ALL: [Self; 3] = [Self::RequiredPs, Self::BArrivalPs, Self::BSlewPs];

    pub fn label(self) -> &'static str {
        match self {
            Self::RequiredPs => "R(out)",
            Self::BArrivalPs => "B.arrival",
            Self::BSlewPs => "B.slew",
        }
    }
}

/// An explicit input; a key absent from [`Overrides`] keeps its default.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Override {
    Value(f64),
}

pub type Overrides = BTreeMap<OverrideKey, Override>;

/// How the merge pin's candidates reach the output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AnalysisMode {
    /// Worst arrival and worst slew picked independently at the merge pin.
    #[default]
    GbaIndependentMax,
    /// Every candidate forwarded through the INV on its own.
    PbaAll,
    /// Only the worst-input-arrival candidate forwarded.
    PbaWorstArrivalOnly,
}

impl AnalysisMode {
    pub const ALL: [Self; 3] = [
        Self::GbaIndependentMax,
        Self::PbaAll,
        Self::PbaWorstArrivalOnly,
    ];

    pub fn next(self) -> Self {
        Self::ALL[(self as usize + 1) % Self::ALL.len()]
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::GbaIndependentMax => "GBA independent max",
            Self::PbaAll => "PBA all paths",
            Self::PbaWorstArrivalOnly => "PBA worst-arrival only",
        }
    }
}

/// Stable identity of an input candidate; ties go to the lowest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CandidateId(pub u8);

/// A real input row at the merge pin.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub id: CandidateId,
    pub name: &'static str,
    pub arrival_ps: f64,
    pub slew_ps: f64,
    /// The event that brought it to the merge pin.
    pub from_event: EventId,
}

/// The quantity a [`FieldDecision`] compares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    /// Input arrival at the merge pin.
    Arrival,
    /// Input slew at the merge pin.
    Slew,
    /// Arrival at the output.
    OutArrival,
}

/// What one field decision made of one candidate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldOutcome {
    Selected,
    /// Holds the exact worst value, but a lower id represents it.
    TiedNotRepresentative,
    /// Below the maximum.
    NotWorstMax,
    /// Above the minimum.
    NotWorstMin,
    /// Never compared: an earlier subset choice left it out.
    ExcludedFromSubset,
}

/// One worst-case choice of one field among candidates.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldDecision {
    pub field: Field,
    pub winner: CandidateId,
    /// The compared values, by ascending id.
    pub operands: Vec<(CandidateId, f64)>,
    /// Other candidates holding exactly the winner's value.
    pub ties: Vec<CandidateId>,
    pub outcomes: Vec<(CandidateId, FieldOutcome)>,
}

impl FieldDecision {
    pub fn value_ps(&self) -> f64 {
        let winner = self.operands.iter().find(|(id, _)| *id == self.winner);
        winner.map_or(f64::NAN, |&(_, v)| v)
    }

    pub fn outcome(&self, id: CandidateId) -> Option<FieldOutcome> {
        self.outcomes
            .iter()
            .find(|(c, _)| *c == id)
            .map(|&(_, o)| o)
    }
}

/// A state sent from the merge pin through the INV, and what it became.
#[derive(Clone, Debug, PartialEq)]
pub struct Forwarded {
    pub arrival_src: CandidateId,
    pub slew_src: CandidateId,
    pub arrival_ps: f64,
    pub slew_ps: f64,
    pub delay_ps: ValueState,
    pub out_arrival_ps: ValueState,
    /// Required time at the merge pin: `R(out)` minus this state's own delay.
    pub required_ps: ValueState,
    pub slack_ps: ValueState,
}

/// Everything known after some prefix of a run's events.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub candidates: Vec<Candidate>,
    pub decisions: Vec<FieldDecision>,
    pub states: Vec<Forwarded>,
    pub forwarded_states: usize,
    pub inv_evals: usize,
}

impl Snapshot {
    pub fn decision(&self, field: Field) -> Option<&FieldDecision> {
        self.decisions.iter().find(|d| d.field == field)
    }

    pub fn candidate(&self, id: CandidateId) -> Option<&Candidate> {
        self.candidates.iter().find(|c| c.id == id)
    }

    /// The state the worst output comes from: the output decision's winner,
    /// or the only state forwarded.
    pub fn selected_state(&self) -> Option<&Forwarded> {
        match self.decision(Field::OutArrival) {
            Some(d) => self.states.iter().find(|s| s.arrival_src == d.winner),
            None if self.states.len() == 1 => self.states.first(),
            None => None,
        }
    }

    /// Whether some real candidate row holds exactly `(arrival, slew)`.
    pub fn is_real_pair(&self, arrival_ps: f64, slew_ps: f64) -> bool {
        self.candidates.iter().any(|c| {
            normalize(c.arrival_ps) == normalize(arrival_ps)
                && normalize(c.slew_ps) == normalize(slew_ps)
        })
    }

    /// True iff no single candidate row holds both the selected arrival and
    /// the selected slew.
    pub fn is_synthetic_combo(&self) -> bool {
        self.selected_state()
            .is_some_and(|s| !self.is_real_pair(s.arrival_ps, s.slew_ps))
    }

    pub fn worst_arrival(&self) -> ValueState {
        self.selected_state()
            .map_or(ValueState::Uncomputed, |s| s.out_arrival_ps)
    }

    /// The least slack, once every forwarded state has one.
    pub fn worst_slack(&self) -> ValueState {
        if self.states.is_empty() {
            return ValueState::Uncomputed;
        }
        self.states
            .iter()
            .try_fold(f64::INFINITY, |m, s| s.slack_ps.get().map(|v| m.min(v)))
            .map_or(ValueState::Uncomputed, ValueState::of)
    }
}
