//! VCD toggle counting, once per series.

use smol_str::format_smolstr;

use sililand_vcd::{LogicVal, SignalSeries, SignalSeriesId, VcdData};

use super::{ActivityMap, ActivitySource};

impl ActivityMap {
    /// Toggles of every `vcd` series over `range` (inclusive ticks; the whole
    /// dump when `None`), indexed like `vcd.series` so aliases count once.
    /// Counting starts from the value just before `lo`; a series with no
    /// earlier value (its first record, or a trimmed sandbox anchor) takes
    /// its first record in range as the baseline, not as a toggle.
    pub fn from_vcd(vcd: &VcdData, range: Option<(u64, u64)>) -> Self {
        let (lo, hi) = range.unwrap_or((0, u64::MAX));
        let series_toggles = (vcd.series.iter()).map(|s| count(s, lo, hi)).collect();
        Self::counted(vcd, range, series_toggles)
    }

    /// [`Self::from_vcd`] over the listed series only, still indexed like
    /// `vcd.series`: every other series stays 0, a series listed more than
    /// once (aliases, a port and its net) is counted once, and `max_toggles`
    /// is the largest listed count.
    pub fn from_vcd_filtered(
        vcd: &VcdData,
        range: Option<(u64, u64)>,
        series: impl IntoIterator<Item = SignalSeriesId>,
    ) -> Self {
        let (lo, hi) = range.unwrap_or((0, u64::MAX));
        let mut series_toggles = vec![0; vcd.series.len()];
        let mut done = vec![false; vcd.series.len()];
        for i in series.into_iter().map(SignalSeriesId::index) {
            if let Some(s) = vcd.series.get(i)
                && !std::mem::replace(&mut done[i], true)
            {
                series_toggles[i] = count(s, lo, hi);
            }
        }
        Self::counted(vcd, range, series_toggles)
    }

    fn counted(vcd: &VcdData, range: Option<(u64, u64)>, series_toggles: Vec<u64>) -> Self {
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

/// Toggles of `s` over the inclusive ticks `lo..=hi`, from its value just before `lo`.
fn count(s: &SignalSeries, lo: u64, hi: u64) -> u64 {
    let c = &s.changes;
    let start = c.partition_point(|x| x.0 < lo);
    (c[start.saturating_sub(1)..].windows(2))
        .take_while(|w| w[1].0 <= hi)
        .map(|w| toggles(&w[0].1, &w[1].1))
        .sum()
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
