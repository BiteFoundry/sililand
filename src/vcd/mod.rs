//! Pure-Rust streaming IEEE 1364-2005 VCD waveform model, scope matcher, and
//! live schematic signal value overlay (`LayerId::WAVEFORM`).

pub mod link;
pub mod overlay;
pub mod parser;
pub mod writer;

use std::collections::HashMap;
use std::fmt::Write;
use std::sync::Arc;

use smol_str::{SmolStr, format_smolstr};

use crate::ir::{Design, DesignRef, HierarchyPath, ModuleId};

pub use overlay::{
    COLOR_BUS_KNOWN, COLOR_ONE, COLOR_X, COLOR_Z, COLOR_ZERO, apply_vcd_to_schematic,
    apply_vcd_with_link, logic_color, strip_vcd_overlay,
};
pub use parser::{load_vcd, parse_vcd};
pub use writer::{export_vcd, write_vcd};

/// Index into [`VcdData::series`]; aliased `$var` declarations share one series.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SignalSeriesId(pub u32);

impl SignalSeriesId {
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// High-level 4-state display classification of a [`LogicVal`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BitState {
    Zero,
    One,
    X,
    Z,
    BusKnown,
    BusX,
    BusZ,
}

/// Compact 4-state digital logic value (`size_of::<LogicVal>() == 24 B`).
///
/// For `width <= 64`, each bit `i` (0 = LSB) is encoded in `(val, xz)`:
/// `0 = (0, 0)`, `1 = (1, 0)`, `X = (0, 1)`, `Z = (1, 1)`.
/// For `width > 64`, stored as a normalized MSB-first lowercase ASCII string
/// of length `width` (`'0' | '1' | 'x' | 'z'`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogicVal {
    Bits64 { val: u64, xz: u64, width: u32 },
    Wide(Arc<str>),
}

fn mask64(width: u32) -> u64 {
    if width == 0 {
        0
    } else if width >= 64 {
        u64::MAX
    } else {
        (1u64 << width) - 1
    }
}

fn norm_bit(ch: char) -> char {
    match ch {
        '0' => '0',
        '1' => '1',
        'z' | 'Z' => 'z',
        _ => 'x',
    }
}

fn left_fill(first: char) -> char {
    match first {
        '0' | '1' => '0',
        'z' => 'z',
        _ => 'x',
    }
}

impl LogicVal {
    /// Single-bit 4-state scalar value (`width == 1`).
    pub fn scalar(bit: char) -> Self {
        let (val, xz) = match norm_bit(bit) {
            '0' => (0, 0),
            '1' => (1, 0),
            'z' => (1, 1),
            _ => (0, 1),
        };
        Self::Bits64 { val, xz, width: 1 }
    }

    /// Parses a VCD binary bit string into a `width`-bit [`LogicVal`].
    ///
    /// Ignores `_` separators, applies IEEE Std 1364-2005 §18.2.2 Table 18-1/18-2
    /// left-extension (`0`/`1` -> `0`, `x` -> `x`, `z` -> `z`), and keeps the
    /// least-significant `width` bits when `bits` is wider than `width`.
    pub fn from_bits(bits: &str, width: u32) -> Self {
        if width == 0 {
            return Self::Bits64 {
                val: 0,
                xz: 0,
                width: 0,
            };
        }
        let mut first_char = None;
        let mut bit_count = 0usize;
        for ch in bits.chars().filter(|&c| c != '_') {
            if first_char.is_none() {
                first_char = Some(norm_bit(ch));
            }
            bit_count += 1;
        }
        let Some(first) = first_char else {
            return Self::x(width);
        };
        let fill = left_fill(first);
        let w = width as usize;

        if width <= 64 {
            let mut val = 0u64;
            let mut xz = 0u64;
            let skip = bit_count.saturating_sub(w);
            let mut seen = 0usize;
            for ch in bits.chars().filter(|&c| c != '_').skip(skip) {
                let (b_val, b_xz) = match norm_bit(ch) {
                    '0' => (0u64, 0u64),
                    '1' => (1u64, 0u64),
                    'z' => (1u64, 1u64),
                    _ => (0u64, 1u64),
                };
                val = (val << 1) | b_val;
                xz = (xz << 1) | b_xz;
                seen += 1;
            }
            if seen < w {
                let upper_mask = mask64(width) & !mask64(seen as u32);
                match fill {
                    'z' => {
                        val |= upper_mask;
                        xz |= upper_mask;
                    }
                    'x' => {
                        xz |= upper_mask;
                    }
                    _ => {}
                }
            }
            let m = mask64(width);
            Self::Bits64 {
                val: val & m,
                xz: xz & m,
                width,
            }
        } else {
            let mut s = String::with_capacity(w);
            if bit_count < w {
                for _ in 0..(w - bit_count) {
                    s.push(fill);
                }
                for ch in bits.chars().filter(|&c| c != '_') {
                    s.push(norm_bit(ch));
                }
            } else {
                let skip = bit_count - w;
                for ch in bits.chars().filter(|&c| c != '_').skip(skip) {
                    s.push(norm_bit(ch));
                }
            }
            Self::Wide(Arc::from(s))
        }
    }

    /// All-`X` value of `width` bits.
    pub fn x(width: u32) -> Self {
        if width <= 64 {
            Self::Bits64 {
                val: 0,
                xz: mask64(width),
                width,
            }
        } else {
            Self::Wide(Arc::from("x".repeat(width as usize)))
        }
    }

    pub fn width(&self) -> u32 {
        match self {
            Self::Bits64 { width, .. } => *width,
            Self::Wide(s) => s.len() as u32,
        }
    }

    /// Extracts the single bit at `bit_from_lsb` (`0` = LSB) as a 1-bit scalar.
    pub fn bit_at(&self, bit_from_lsb: u32) -> Option<Self> {
        let w = self.width();
        if bit_from_lsb >= w {
            return None;
        }
        Some(match self {
            Self::Bits64 { val, xz, .. } => Self::Bits64 {
                val: (val >> bit_from_lsb) & 1,
                xz: (xz >> bit_from_lsb) & 1,
                width: 1,
            },
            Self::Wide(s) => {
                let idx = (w - 1 - bit_from_lsb) as usize;
                Self::scalar(s.as_bytes()[idx] as char)
            }
        })
    }

    /// 4-state display category (`BusX` takes priority over `BusZ` when mixed).
    pub fn bit_state(&self) -> BitState {
        match self {
            Self::Bits64 {
                val,
                xz,
                width: 0 | 1,
            } => match (val & 1, xz & 1) {
                (0, 0) => BitState::Zero,
                (1, 0) => BitState::One,
                (1, 1) => BitState::Z,
                _ => BitState::X,
            },
            Self::Bits64 { val, xz, width } => {
                let m = mask64(*width);
                let xz = xz & m;
                if xz == 0 {
                    BitState::BusKnown
                } else if (xz & !val) != 0 {
                    BitState::BusX
                } else {
                    BitState::BusZ
                }
            }
            Self::Wide(s) => {
                let mut has_z = false;
                for b in s.bytes() {
                    match b {
                        b'x' => return BitState::BusX,
                        b'z' => has_z = true,
                        _ => {}
                    }
                }
                if has_z {
                    BitState::BusZ
                } else {
                    BitState::BusKnown
                }
            }
        }
    }

    /// Compact representation for waveform lozenges, schematic badges, and dock labels.
    pub fn format_compact(&self) -> SmolStr {
        let w = self.width();
        if w <= 1 {
            return match self.bit_state() {
                BitState::Zero => SmolStr::new_static("0"),
                BitState::One => SmolStr::new_static("1"),
                BitState::Z => SmolStr::new_static("Z"),
                _ => SmolStr::new_static("X"),
            };
        }
        if let Self::Bits64 { val, xz, width } = *self {
            let m = mask64(width);
            let xz = xz & m;
            let val = val & m;
            if xz == 0 {
                return format_smolstr!("0x{val:X}");
            }
            if xz == m {
                if (val & m) == 0 {
                    return SmolStr::new_static("X");
                }
                if (val & m) == m {
                    return SmolStr::new_static("Z");
                }
            }
        } else if let Self::Wide(s) = self {
            if s.bytes().all(|b| b == b'x') {
                return SmolStr::new_static("X");
            }
            if s.bytes().all(|b| b == b'z') {
                return SmolStr::new_static("Z");
            }
        }
        if w <= 8 {
            return SmolStr::from(self.format_binary());
        }
        let nibbles = w.div_ceil(4);
        let mut hex = String::with_capacity(2 + nibbles as usize);
        hex.push_str("0x");
        let mut started = false;
        for n in (0..nibbles).rev() {
            let lo = n * 4;
            let hi = (lo + 4).min(w);
            let mut has_x = false;
            let mut has_z = false;
            let mut digit = 0u8;
            for b in (lo..hi).rev() {
                digit <<= 1;
                match self.bit_char(b) {
                    '1' => digit |= 1,
                    'x' => has_x = true,
                    'z' => has_z = true,
                    _ => {}
                }
            }
            let ch = if has_x {
                'X'
            } else if has_z {
                'Z'
            } else {
                char::from_digit(u32::from(digit), 16)
                    .unwrap()
                    .to_ascii_uppercase()
            };
            if ch != '0' || started || n == 0 {
                started = true;
                hex.push(ch);
            }
        }
        SmolStr::from(hex)
    }

    /// Full binary representation for Inspector (`"{width}'b..."`).
    pub fn format_binary(&self) -> String {
        let w = self.width();
        let mut out = String::with_capacity(w as usize + 8);
        let _ = write!(out, "{w}'b");
        match self {
            Self::Bits64 { .. } => {
                for b in (0..w).rev() {
                    out.push(self.bit_char(b));
                }
            }
            Self::Wide(s) => out.push_str(s),
        }
        out
    }

    fn bit_char(&self, bit_from_lsb: u32) -> char {
        match self {
            Self::Bits64 { val, xz, .. } => {
                match ((val >> bit_from_lsb) & 1, (xz >> bit_from_lsb) & 1) {
                    (0, 0) => '0',
                    (1, 0) => '1',
                    (1, 1) => 'z',
                    _ => 'x',
                }
            }
            Self::Wide(s) => {
                let idx = (s.len() as u32 - 1 - bit_from_lsb) as usize;
                s.as_bytes()[idx] as char
            }
        }
    }
}

/// One `$var` declaration inside a VCD hierarchy scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VcdSignal {
    pub scope: Vec<SmolStr>,
    pub name: SmolStr,
    /// Optional bus range (`"[31:0]"`) or single-bit index (`"[0]"`) preserved from `$var`.
    pub bit_range: Option<SmolStr>,
    pub width: u32,
    pub series: SignalSeriesId,
}

/// Normalized time-ordered transition list shared by all aliases of a VCD ID code.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SignalSeries {
    /// Strictly ascending timestamps with adjacent duplicate values removed.
    pub changes: Vec<(u64, LogicVal)>,
    pub width: u32,
}

/// Parsed VCD waveform database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VcdData {
    pub timescale_num: u32,
    pub timescale_unit: SmolStr,
    pub signals: Vec<VcdSignal>,
    pub series: Vec<SignalSeries>,
    /// Strictly ascending unique timestamps (may be empty if the VCD has none).
    pub timestamps: Vec<u64>,
}

impl Default for VcdData {
    fn default() -> Self {
        Self {
            timescale_num: 1,
            timescale_unit: SmolStr::default(),
            signals: Vec::new(),
            series: Vec::new(),
            timestamps: Vec::new(),
        }
    }
}

impl VcdData {
    pub fn start_time(&self) -> u64 {
        self.timestamps.first().copied().unwrap_or(0)
    }

    pub fn end_time(&self) -> u64 {
        self.timestamps.last().copied().unwrap_or(0)
    }

    /// Last recorded value at or before `time`, or declaration-width `X` before the first change.
    pub fn value_at(&self, id: SignalSeriesId, time: u64) -> LogicVal {
        let Some(series) = self.series.get(id.index()) else {
            return LogicVal::x(1);
        };
        let pos = series.changes.partition_point(|(t, _)| *t <= time);
        if pos == 0 {
            LogicVal::x(series.width)
        } else {
            series.changes[pos - 1].1.clone()
        }
    }

    /// Latest transition timestamp strictly before `time`.
    pub fn prev_change(&self, id: SignalSeriesId, time: u64) -> Option<u64> {
        let series = self.series.get(id.index())?;
        let pos = series.changes.partition_point(|(t, _)| *t < time);
        pos.checked_sub(1).map(|i| series.changes[i].0)
    }

    /// Earliest transition timestamp strictly after `time`.
    pub fn next_change(&self, id: SignalSeriesId, time: u64) -> Option<u64> {
        let series = self.series.get(id.index())?;
        let pos = series.changes.partition_point(|(t, _)| *t <= time);
        series.changes.get(pos).map(|(t, _)| *t)
    }

    /// Whether `id` has any recorded transition in the half-open interval `(lo, hi]`.
    pub fn has_transition_in(&self, id: SignalSeriesId, lo: u64, hi: u64) -> bool {
        if hi <= lo {
            return false;
        }
        let Some(series) = self.series.get(id.index()) else {
            return false;
        };
        let pos = series.changes.partition_point(|(t, _)| *t <= lo);
        series.changes.get(pos).is_some_and(|(t, _)| *t <= hi)
    }

    /// Formats a raw VCD tick using `u128` multiplication by `timescale_num`.
    pub fn format_time(&self, time: u64) -> String {
        let scaled = u128::from(time) * u128::from(self.timescale_num);
        if self.timescale_unit.is_empty() {
            scaled.to_string()
        } else {
            format!("{scaled} {}", self.timescale_unit)
        }
    }

    /// Index of the latest timestamp `<= time` (or `0` when `timestamps` is empty).
    pub fn timestamp_index_at(&self, time: u64) -> usize {
        if self.timestamps.is_empty() {
            0
        } else {
            self.timestamps
                .partition_point(|&t| t <= time)
                .saturating_sub(1)
        }
    }
}

/// One port or internal net in a module matched to a VCD transition series.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchedSignal {
    pub design_ref: DesignRef,
    /// Companion `DesignRef::Net` when `design_ref` is a `Port` backed by a port net.
    pub net_ref: Option<DesignRef>,
    pub display_name: SmolStr,
    pub series: SignalSeriesId,
}

impl MatchedSignal {
    pub fn is_port(&self) -> bool {
        matches!(self.design_ref, DesignRef::Port(..))
    }
}

/// Correspondence between a VCD hierarchy scope and a `Design` module at `path`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VcdDesignLink {
    pub matched: Vec<MatchedSignal>,
    pub root_scope: Vec<SmolStr>,
    /// Full VCD scope matching the drilled-down module (`root_scope + instance names`).
    pub target_scope: Vec<SmolStr>,
    /// O(1) lookup from `design_ref` or companion `net_ref` to index in `matched`.
    pub by_ref: HashMap<DesignRef, usize>,
}

impl VcdDesignLink {
    pub fn match_module(
        vcd: &VcdData,
        design: &Design,
        root_top: ModuleId,
        path: &HierarchyPath,
    ) -> Self {
        link::match_module(vcd, design, root_top, path)
    }

    pub fn matched_for(&self, r: DesignRef) -> Option<&MatchedSignal> {
        self.by_ref.get(&r).map(|&i| &self.matched[i])
    }

    pub fn series_for(&self, r: DesignRef) -> Option<SignalSeriesId> {
        self.matched_for(r).map(|m| m.series)
    }

    pub fn index_of(&self, r: DesignRef) -> Option<usize> {
        self.by_ref.get(&r).copied()
    }

    pub fn rebuild_index(&mut self) {
        self.by_ref.clear();
        self.by_ref.reserve(self.matched.len() * 2);
        for (i, m) in self.matched.iter().enumerate() {
            self.by_ref.insert(m.design_ref, i);
            if let Some(net) = m.net_ref {
                self.by_ref.insert(net, i);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::mem::size_of;

    use super::*;
    use crate::scene::LayerId;

    #[test]
    fn logic_val_size_and_layer_predicates() {
        assert_eq!(size_of::<LogicVal>(), 24);
        assert_eq!(size_of::<(u64, LogicVal)>(), 32);
        assert_eq!(LayerId::WAVEFORM, LayerId(20));
        assert!(LayerId::WAVEFORM.is_overlay());
        assert!(!LayerId::WAVEFORM.is_pnr());
        assert!(!LayerId::WAVEFORM.is_physical());
        assert!(!LayerId::WAVEFORM.is_layout());
    }

    #[test]
    fn ieee_1364_left_extension_masks_and_wide_values() {
        // IEEE Std 1364-2005 §18.2.2 Table 18-1 & 18-2
        assert_eq!(LogicVal::from_bits("1", 4).format_binary(), "4'b0001");
        assert_eq!(LogicVal::from_bits("0X1", 4).format_binary(), "4'b00x1");
        assert_eq!(LogicVal::from_bits("X10", 4).format_binary(), "4'bxx10");
        assert_eq!(LogicVal::from_bits("ZX0", 4).format_binary(), "4'bzzx0");
        assert_eq!(LogicVal::from_bits("1010_0101", 8).format_compact(), "0xA5");
        assert_eq!(LogicVal::from_bits("11101", 4).format_binary(), "4'b1101");

        // Exact 64-bit mask without shift overflow
        let full64 = LogicVal::from_bits(
            "1111_1111_1111_1111_1111_1111_1111_1111_1111_1111_1111_1111_1111_1111_1111_1111",
            64,
        );
        assert_eq!(full64.format_compact(), "0xFFFFFFFFFFFFFFFF");
        assert_eq!(full64.bit_at(63), Some(LogicVal::scalar('1')));
        assert_eq!(full64.bit_at(64), None);

        let all_x64 = LogicVal::x(64);
        assert_eq!(all_x64.bit_state(), BitState::BusX);
        assert_eq!(all_x64.format_compact(), "X");

        let all_z64 = LogicVal::from_bits("z", 64);
        assert_eq!(all_z64.bit_state(), BitState::BusZ);
        assert_eq!(all_z64.format_compact(), "Z");

        // >64-bit Wide path with left-extension & bit_at
        let wide = LogicVal::from_bits("z101", 68);
        assert_eq!(wide.width(), 68);
        assert_eq!(wide.bit_state(), BitState::BusZ);
        assert_eq!(wide.bit_at(0), Some(LogicVal::scalar('1')));
        assert_eq!(wide.bit_at(1), Some(LogicVal::scalar('0')));
        assert_eq!(wide.bit_at(2), Some(LogicVal::scalar('1')));
        assert_eq!(wide.bit_at(67), Some(LogicVal::scalar('z')));
        assert_eq!(wide.bit_at(68), None);
        assert!(wide.format_compact().starts_with("0xZ"));
    }

    #[test]
    fn vcd_data_time_queries_edge_cases_and_u128_format() {
        let s0 = SignalSeriesId(0);
        let data = VcdData {
            timescale_num: 100,
            timescale_unit: "ps".into(),
            signals: vec![],
            series: vec![SignalSeries {
                changes: vec![
                    (10, LogicVal::scalar('0')),
                    (30, LogicVal::scalar('1')),
                    (50, LogicVal::scalar('0')),
                ],
                width: 1,
            }],
            timestamps: vec![10, 30, 50],
        };
        assert_eq!(data.start_time(), 10);
        assert_eq!(data.end_time(), 50);
        assert_eq!(data.value_at(s0, 5), LogicVal::x(1));
        assert_eq!(data.value_at(s0, 10), LogicVal::scalar('0'));
        assert_eq!(data.value_at(s0, 30), LogicVal::scalar('1'));
        assert_eq!(data.value_at(s0, 45), LogicVal::scalar('1'));
        assert_eq!(data.prev_change(s0, 10), None);
        assert_eq!(data.prev_change(s0, 30), Some(10));
        assert_eq!(data.next_change(s0, 30), Some(50));
        assert_eq!(data.next_change(s0, 50), None);
        assert!(data.has_transition_in(s0, 10, 30));
        assert!(!data.has_transition_in(s0, 10, 29));
        assert!(!data.has_transition_in(s0, 30, 30));
        assert_eq!(data.format_time(130), "13000 ps");
        assert_eq!(
            data.format_time(u64::MAX),
            format!("{} ps", u128::from(u64::MAX) * 100)
        );
        assert_eq!(data.timestamp_index_at(5), 0);
        assert_eq!(data.timestamp_index_at(30), 1);
        assert_eq!(data.timestamp_index_at(99), 2);

        // Single-timestamp (#0) and empty-timestamp VCD safety
        let empty = VcdData::default();
        assert_eq!(
            (
                empty.start_time(),
                empty.end_time(),
                empty.timestamp_index_at(10)
            ),
            (0, 0, 0)
        );
        assert_eq!(empty.format_time(42), "42");
        let single = VcdData {
            timestamps: vec![0],
            ..VcdData::default()
        };
        assert_eq!(
            (
                single.start_time(),
                single.end_time(),
                single.timestamp_index_at(0)
            ),
            (0, 0, 0)
        );
    }
}
