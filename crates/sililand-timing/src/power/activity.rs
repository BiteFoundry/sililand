//! VCD toggle counting, once per series.

use smol_str::format_smolstr;

use sililand_vcd::{LogicVal, VcdData};

use super::{ActivityMap, ActivitySource};

impl ActivityMap {
    /// Toggles of every `vcd` series over `range` (inclusive ticks; the whole
    /// dump when `None`), indexed like `vcd.series` so aliases count once.
    /// Counting starts from the value just before `lo`; a series with no
    /// earlier value (its first record, or a trimmed sandbox anchor) takes
    /// its first record in range as the baseline, not as a toggle.
    pub fn from_vcd(vcd: &VcdData, range: Option<(u64, u64)>) -> Self {
        let (lo, hi) = range.unwrap_or((0, u64::MAX));
        let series_toggles: Vec<u64> = (vcd.series.iter())
            .map(|s| {
                let c = &s.changes;
                let start = c.partition_point(|x| x.0 < lo);
                (c[start.saturating_sub(1)..].windows(2))
                    .take_while(|w| w[1].0 <= hi)
                    .map(|w| toggles(&w[0].1, &w[1].1))
                    .sum()
            })
            .collect();
        Self {
            source: Some(ActivitySource::Vcd),
            max_toggles: series_toggles.iter().copied().max().unwrap_or(0),
            series_toggles,
            duration_label: Some(format_smolstr!(
                "{}..{}",
                vcd.format_time(range.map_or(vcd.start_time(), |r| r.0)),
                vcd.format_time(range.map_or(vcd.end_time(), |r| r.1))
            )),
            ..Self::default()
        }
    }
}

/// Bits that went `0 <-> 1` from `a` to `b`; an X/Z bit on either side never counts.
pub fn toggles(a: &LogicVal, b: &LogicVal) -> u64 {
    match (a, b) {
        (
            LogicVal::Bits64 {
                val: v0,
                xz: x0,
                width,
            },
            LogicVal::Bits64 {
                val: v1, xz: x1, ..
            },
        ) => {
            let mask = if *width >= 64 {
                u64::MAX
            } else {
                (1 << width) - 1
            };
            u64::from(((v0 ^ v1) & !(x0 | x1) & mask).count_ones())
        }
        (LogicVal::Wide(a), LogicVal::Wide(b)) => (a.bytes().rev().zip(b.bytes().rev()))
            .filter(|p| matches!(p, (b'0', b'1') | (b'1', b'0')))
            .count() as u64,
        // A series keeps one width, so one representation.
        _ => 0,
    }
}
