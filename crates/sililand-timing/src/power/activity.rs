//! VCD toggle counting, once per series.

use smol_str::format_smolstr;

use sililand_vcd::{LogicVal, SignalSeriesId, VcdData};

use super::{ActivityMap, ActivitySource};

impl ActivityMap {
    /// Toggles of every `vcd` series over `range` (inclusive ticks; the whole
    /// dump when `None`), indexed like the series so aliases count once.
    /// Counting starts from the value just before `lo`; a series with no
    /// earlier value (its first record, or a trimmed sandbox anchor) takes
    /// its first record in range as the baseline, not as a toggle.
    pub fn from_vcd(vcd: &VcdData, range: Option<(u64, u64)>) -> Self {
        let (lo, hi) = range.unwrap_or((0, u64::MAX));
        let series_toggles: Vec<u64> = (0..vcd.series_count())
            .map(|i| vcd.toggle_count(SignalSeriesId(i as u32), lo, hi))
            .collect();
        let max = series_toggles.iter().copied().max().unwrap_or(0);
        Self::counted(vcd, range, series_toggles, max)
    }

    /// [`Self::from_vcd`] over the listed series only, still indexed like
    /// the series: every other series stays 0, a series listed more than
    /// once (aliases, a port and its net) is counted once, an unknown one
    /// not at all, and `max_toggles` is the largest listed count.
    pub fn from_vcd_filtered(
        vcd: &VcdData,
        range: Option<(u64, u64)>,
        series: impl IntoIterator<Item = SignalSeriesId>,
    ) -> Self {
        let (lo, hi) = range.unwrap_or((0, u64::MAX));
        let mut series_toggles = vec![0; vcd.series_count()];
        let mut done = foldhash::HashSet::default();
        let mut max = 0;
        for id in series {
            if id.index() < series_toggles.len() && done.insert(id.index()) {
                let n = vcd.toggle_count(id, lo, hi);
                series_toggles[id.index()] = n;
                max = max.max(n);
            }
        }
        Self::counted(vcd, range, series_toggles, max)
    }

    fn counted(
        vcd: &VcdData,
        range: Option<(u64, u64)>,
        series_toggles: Vec<u64>,
        max_toggles: u64,
    ) -> Self {
        Self {
            source: Some(ActivitySource::Vcd),
            max_toggles,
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
    a.toggles(b)
}
