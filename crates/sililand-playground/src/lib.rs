//! Deterministic, UI-independent STA algorithm playground engine.
//!
//! A built-in scenario precomputes an immutable run (`merge`: [`Run`]; the
//! propagation scenarios: [`DagRun`]): structured events plus the snapshot
//! before and after each one, so a front end can step, rewind, explain and
//! compare every number (in ps) without recomputing anything.

mod diff;
mod engine;
mod merge;
mod model;
mod nldm;
mod scenarios;
mod trace;

pub use diff::{
    CandKey, DiffEntry, DiffField, DiffReport, DiffValue, Phase, ScenarioRun, Site, diff_runs,
};
pub use engine::{
    Arc, ArcKind, DagCandidate, DagEvent, DagEventKind, DagRun, DagSnapshot, EdgeState, Graph,
    NO_SLEW, PathId, Pin, PinView, RequiredTerm, run_dag,
};
pub use merge::{
    A_ARRIVAL_PS, A_SLEW_PS, default_value, input_value, inv_delay_ps, merge_run, select_worst,
};
pub use model::{
    AnalysisMode, ArcId, Candidate, CandidateId, Check, DelaySpec, Edge, EventId, Field,
    FieldDecision, FieldOutcome, Forwarded, Override, OverrideKey, Overrides, PinId, PinKind,
    Snapshot, TimingSense, ValueState, input, normalize,
};
pub use nldm::{NldmEval, NldmTable};
pub use scenarios::{NLDM_MODES, PROP_DAG_MODES, dag_run, keys, modes, nldm_table};
pub use trace::{EventKind, Run, TraceEvent};

/// A built-in scenario, listed by `sililand play --list`.
#[derive(Debug, PartialEq, Eq)]
pub struct Scenario {
    pub id: &'static str,
    pub title: &'static str,
    /// The question the scenario helps answer, shown in its header.
    pub question: &'static str,
}

/// Every built-in scenario, in `--list` order.
pub const SCENARIOS: &[Scenario] = &[
    Scenario {
        id: "merge",
        title: "GBA vs PBA at one merge pin (INV delay = 20 + 0.5 x input slew)",
        question: "Is GBA's worst arrival a path that really exists?",
    },
    Scenario {
        id: "prop-dag",
        title: "Kahn order: arrival forward, required backward, setup vs hold",
        question: "Which path sets D's slack, and why does hold pick the other one?",
    },
    Scenario {
        id: "nldm",
        title: "NLDM bilinear lookup, one stage or two chained",
        question: "Where does a delay between table points come from?",
    },
];

/// The scenario named `id` (ASCII case ignored).
pub fn find_scenario(id: &str) -> Option<&'static Scenario> {
    SCENARIOS
        .iter()
        .find(|s| s.id.eq_ignore_ascii_case(id.trim()))
}
