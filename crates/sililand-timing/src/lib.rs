//! Static timing analysis inputs: Synopsys PrimeTime / DC / ICC2 & OpenSTA
//! timing reports with clock tree skew, static SDC constraints, IEEE 1497 SDF
//! delays, and switching activity and power records.

/// `PartialEq` over every field but the listed source locations, which only
/// say where a value was read. Naming every field keeps a new one from being
/// left out of the comparison unnoticed.
macro_rules! eq_ignoring {
    ($t:ident { $($f:ident),* $(,)? } ignoring { $($skip:ident),* $(,)? }) => {
        impl PartialEq for $t {
            fn eq(&self, other: &Self) -> bool {
                let $t { $($f,)* $($skip: _,)* } = self;
                $(*$f == other.$f)&&*
            }
        }
    };
}

pub mod cts;
pub mod power;
pub mod sdc;
pub mod sdf;
pub mod timing;

use std::path::Path;

use anyhow::Result;

pub use cts::{ClockDomainSkew, ClockEdge, ClockSink, CtsReport, PathSkew};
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

/// Optional bundle of timing report, static SDC constraints, and SDF delays
/// attached to a viewer or export session.
#[derive(Debug, Clone, Default)]
pub struct StaBundle {
    pub timing: Option<TimingReport>,
    pub sdc: Option<SdcConstraints>,
    pub sdf: Option<SdfData>,
}

impl StaBundle {
    /// Loads whichever of `--timing`, `--sdc`, and `--sdf` were provided.
    pub fn load(timing: Option<&Path>, sdc: Option<&Path>, sdf: Option<&Path>) -> Result<Self> {
        Ok(Self {
            timing: timing.map(load_timing).transpose()?,
            sdc: sdc.map(load_sdc).transpose()?,
            sdf: sdf.map(load_sdf).transpose()?,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.timing.is_none() && self.sdc.is_none() && self.sdf.is_none()
    }
}
