//! Static Timing Analysis (STA) learning visualizations: Synopsys PrimeTime /
//! DC / ICC2 & OpenSTA timing reports, static SDC constraints, IEEE 1497 SDF
//! delays, and dual-domain schematic / physical layout overlays.

mod cts_overlay;
pub mod overlay;
mod verify;

pub mod cts {
    //! Clock tree latency and skew, with their schematic and layout overlays.

    pub use super::cts_overlay::{apply_cts_to_layout, apply_cts_to_schematic};
    pub use sililand_timing::cts::*;
}

pub use sililand_timing::{StaBundle, sdc, sdf, timing};

pub use cts::{
    ClockDomainSkew, ClockEdge, ClockSink, CtsReport, PathSkew, apply_cts_to_layout,
    apply_cts_to_schematic,
};
pub(crate) use cts_overlay::apply_cts_to_schematic_clean;
pub use overlay::{
    MatchKind, OverlaySummary, ResolveDetail, ResolvedPoint, apply_clocks_to_layout,
    apply_clocks_to_schematic, apply_sta_to_layout_clean, apply_timing_to_layout,
    apply_timing_to_schematic, strip_sta_overlays,
};
pub use sdc::{
    ClockDef, GeneratedClockDef, IoDelay, IoDelayKind, SdcConstraints, SdcTarget, TimingException,
    TimingExceptionKind, load_sdc, parse_sdc,
};
pub use sdf::{
    DelayTriplet, SdfCell, SdfData, SdfIndex, SdfInterconnect, SdfIoPath, load_sdf, parse_sdf,
};
pub use timing::{
    AnomalyKind, DelayMarkers, EdgeDir, ParseAnomaly, PathAudit, PathType, PointAudit, PortTag,
    SlackStatus, TimingAudit, TimingPath, TimingPoint, TimingReport, load_timing,
    load_timing_with_audit, load_timing_with_cts, parse_timing, parse_timing_with_audit,
    parse_timing_with_cts, time_unit_scale_ns,
};
pub use verify::*;
