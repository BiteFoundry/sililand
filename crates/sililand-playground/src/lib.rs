//! Deterministic, UI-independent STA algorithm playground engine.
//!
//! A built-in scenario precomputes an immutable [`Run`]: structured
//! [`TraceEvent`]s plus the [`Snapshot`] before and after each one, so a
//! front end can step, rewind and explain every number (in ps) without
//! recomputing anything.

mod merge;
mod model;
mod trace;

pub use merge::{
    A_ARRIVAL_PS, A_SLEW_PS, default_value, input_value, inv_delay_ps, merge_run, select_worst,
};
pub use model::{
    AnalysisMode, Candidate, CandidateId, EventId, Field, FieldDecision, FieldOutcome, Forwarded,
    Override, OverrideKey, Overrides, Snapshot, ValueState, normalize,
};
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
pub const SCENARIOS: &[Scenario] = &[Scenario {
    id: "merge",
    title: "GBA vs PBA at one merge pin (INV delay = 20 + 0.5 x input slew)",
    question: "Is GBA's worst arrival a path that really exists?",
}];

/// The scenario named `id` (ASCII case ignored).
pub fn find_scenario(id: &str) -> Option<&'static Scenario> {
    SCENARIOS
        .iter()
        .find(|s| s.id.eq_ignore_ascii_case(id.trim()))
}
