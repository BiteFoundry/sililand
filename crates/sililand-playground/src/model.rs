//! Values, inputs, candidates and per-field decisions.

use std::collections::BTreeMap;

use crate::nldm::NldmTable;

/// Index of a [`crate::TraceEvent`] in its [`crate::Run`].
pub type EventId = usize;

/// `v` with `-0.0` turned into `0.0`.
pub fn normalize(v: f64) -> f64 {
    if v == 0.0 { 0.0 } else { v }
}

/// A quantity the trace has not reached yet, its value, or why it has none.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ValueState {
    #[default]
    Uncomputed,
    Value(f64),
    /// No active path reaches the pin on this edge.
    NoPath,
    /// Reached, but no required time constrains it.
    Unconstrained,
    /// An NLDM lookup outside its table: `value` is not in `min..=max`.
    OutOfRange {
        axis: &'static str,
        value: f64,
        min: f64,
        max: f64,
    },
    /// The model cannot compute it; never stands in for `0.0`.
    Unsupported(&'static str),
}

impl ValueState {
    /// `Value(v)`, `-0.0` normalized.
    pub fn of(v: f64) -> Self {
        Self::Value(normalize(v))
    }

    pub fn get(self) -> Option<f64> {
        match self {
            Self::Value(v) => Some(v),
            _ => None,
        }
    }
}

/// An editable input; each belongs to one scenario.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OverrideKey {
    RequiredPs,
    BArrivalPs,
    BSlewPs,
    /// `prop-dag`: the `C → D` delay.
    CdDelayPs,
    /// `prop-dag`: `R(D)`; may be [`Override::Unconstrained`].
    ReqDPs,
    /// `nldm`: the input slew.
    InSlewPs,
    /// `nldm`: stage 1's output load.
    Load1Ff,
    /// `nldm`: stage 2's output load (chained mode).
    Load2Ff,
}

impl OverrideKey {
    pub fn label(self) -> &'static str {
        match self {
            Self::RequiredPs => "R(out)",
            Self::BArrivalPs => "B.arrival",
            Self::BSlewPs => "B.slew",
            Self::CdDelayPs => "C→D",
            Self::ReqDPs => "R(D)",
            Self::InSlewPs => "in.slew",
            Self::Load1Ff => "load1",
            Self::Load2Ff => "load2",
        }
    }

    /// The default in mode number `mode` of the key's scenario: `prop-dag`'s
    /// `R(D)` is 1100 for setup and 850 for hold, `nldm`'s `load1` is 10
    /// when chained.
    pub fn default_value(self, mode: usize) -> f64 {
        match (self, mode) {
            (Self::RequiredPs, _) => 155.0,
            (Self::BArrivalPs, _) => 90.0,
            (Self::BSlewPs, _) => 80.0,
            (Self::CdDelayPs, _) => 200.0,
            (Self::ReqDPs, 0) => 1100.0,
            (Self::ReqDPs, _) => 850.0,
            (Self::InSlewPs, _) | (Self::Load2Ff, _) => 25.0,
            (Self::Load1Ff, 2) => 10.0,
            (Self::Load1Ff, _) => 25.0,
        }
    }
}

/// An explicit input; a key absent from [`Overrides`] keeps its default.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Override {
    Value(f64),
    /// `R(D) = off`: no constraint, unlike a numeric `0`.
    Unconstrained,
}

pub type Overrides = BTreeMap<OverrideKey, Override>;

/// The input `key` in mode number `mode`: its override or its default.
pub fn input(overrides: &Overrides, key: OverrideKey, mode: usize) -> ValueState {
    match overrides.get(&key) {
        Some(&Override::Value(v)) => ValueState::of(v),
        Some(Override::Unconstrained) => ValueState::Unconstrained,
        None => ValueState::of(key.default_value(mode)),
    }
}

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

/// A pin of a propagation graph: its index there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PinId(pub u16);

impl PinId {
    pub fn index(self) -> usize {
        usize::from(self.0)
    }
}

/// An arc of a propagation graph: its index there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ArcId(pub u16);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Edge {
    Rise,
    Fall,
}

impl Edge {
    pub const ALL: [Self; 2] = [Self::Rise, Self::Fall];
}

/// Setup keeps the latest arrival and the earliest required; hold the
/// earliest arrival and the latest required.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Check {
    Setup,
    Hold,
}

/// How an arc maps its input edge to output edges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimingSense {
    /// `↑ → ↑`, `↓ → ↓`.
    PositiveUnate,
    /// `↑ → ↓`, `↓ → ↑`.
    NegativeUnate,
    /// Either input edge to both output edges.
    NonUnate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinKind {
    PrimaryInput,
    PrimaryOutput,
    /// A flip-flop output: a path starts here.
    LaunchQ,
    /// A flip-flop data input: a path ends here.
    CaptureD,
    Internal,
}

/// An arc's delay model.
#[derive(Clone, Debug, PartialEq)]
pub enum DelaySpec {
    Fixed(f64),
    /// `base + slope × input slew`; no output slew.
    LinearSlew {
        base_ps: f64,
        slope: f64,
    },
    Nldm(NldmTable),
}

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
    /// Required time, over successors.
    Required,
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
    /// Never evaluated: its arc's condition is not the fixed one.
    InactiveCondition,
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
