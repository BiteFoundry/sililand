//! Clean-room reader for the SPICE decks a path or cut-boundary study uses
//! (SPICE3 / HSPICE / PrimeTime `write_spice_deck` subset), and the analysis
//! of where such a deck cuts a design and how its parasitics compare to SPEF.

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

mod cut;
mod parse;

pub use cut::{
    CapDelta, CapStatus, CutNet, DeckLine, InstanceMatch, PinRef, RefNetCap, SpiceCutReport,
    UnmatchedInstance, analyze_cut,
};
pub use parse::{
    CapKind, SpiceBody, SpiceCapacitor, SpiceDeck, SpiceInclude, SpiceInstance, SpiceParam,
    SpiceResistor, SpiceSource, SubcktDef, load_spice, parse_spice,
};
