//! Pure-Rust streaming IEEE 1364-2005 VCD waveform model, reader, writer and
//! scope matcher.

pub mod link;
pub mod parser;
pub mod writer;

use std::collections::HashMap;
use std::fmt::Write;
use std::sync::Arc;

use smol_str::{SmolStr, format_smolstr};

use sililand_core::ir::{Design, DesignRef, HierarchyPath, ModuleId};

pub use parser::{VcdHeader, load_vcd, load_vcd_filtered, load_vcd_header, parse_vcd};
pub use writer::{export_vcd, write_vcd};

/// A value series of a [`VcdData`]; aliased `$var` declarations share one.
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
        if bits.is_ascii() {
            Self::from_digits(bits.bytes().map(char::from), width, Some(bits))
        } else {
            Self::from_digits(bits.chars(), width, None)
        }
    }

    /// [`Self::from_bits`] over the characters of `bits`; `ascii` is the same
    /// text when it is ASCII, which a normalized wide value keeps as it is.
    fn from_digits(
        digits: impl Iterator<Item = char> + Clone,
        width: u32,
        ascii: Option<&str>,
    ) -> Self {
        if width == 0 {
            return Self::Bits64 {
                val: 0,
                xz: 0,
                width: 0,
            };
        }
        let digits = digits.filter(|&c| c != '_');
        let mut first_char = None;
        let mut bit_count = 0usize;
        for ch in digits.clone() {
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
            for ch in digits.skip(skip) {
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
            if let Some(s) = ascii
                && s.len() == w
                && s.bytes().all(|b| matches!(b, b'0' | b'1' | b'x' | b'z'))
            {
                return Self::Wide(Arc::from(s));
            }
            let mut s = String::with_capacity(w);
            for _ in bit_count..w {
                s.push(fill);
            }
            for ch in digits.skip(bit_count.saturating_sub(w)) {
                s.push(norm_bit(ch));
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

    /// Bits that went `0 <-> 1` from `self` to `next`; an X/Z bit on either
    /// side never counts, nor does a change between the 64-bit and wide forms.
    pub fn toggles(&self, next: &Self) -> u64 {
        match (self, next) {
            (
                Self::Bits64 {
                    val: v0,
                    xz: x0,
                    width,
                },
                Self::Bits64 {
                    val: v1, xz: x1, ..
                },
            ) => u64::from(((v0 ^ v1) & !(x0 | x1) & mask64(*width)).count_ones()),
            (Self::Wide(a), Self::Wide(b)) => (a.bytes().rev().zip(b.bytes().rev()))
                .filter(|p| matches!(p, (b'0', b'1') | (b'1', b'0')))
                .count() as u64,
            _ => 0,
        }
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

/// A `$scope` of a [`VcdData`]; [`ScopeId::ROOT`] is the unnamed top.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ScopeId(u32);

impl ScopeId {
    pub const ROOT: Self = Self(0);
}

/// One `$var` declaration inside a VCD hierarchy scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VcdSignal {
    scope: ScopeId,
    pub name: SmolStr,
    /// Optional bus range (`"[31:0]"`) or single-bit index (`"[0]"`) preserved from `$var`.
    pub bit_range: Option<SmolStr>,
    pub width: u32,
    pub series: SignalSeriesId,
}

impl VcdSignal {
    /// The declaring scope, named by [`VcdData::scope_path`].
    pub fn scope(&self) -> ScopeId {
        self.scope
    }
}

#[derive(Debug, Clone)]
struct Scope {
    parent: ScopeId,
    name: SmolStr,
}

/// First time index the 4-byte change records cannot hold.
const NARROW_LIMIT: usize = 1 << 30;

#[cfg(not(test))]
fn narrow_limit() -> usize {
    NARROW_LIMIT
}

#[cfg(test)]
fn narrow_limit() -> usize {
    tests::NARROW.with(std::cell::Cell::get)
}

/// Change records `(t_idx << 2) | state`: `t_idx` indexes
/// [`VcdData::timestamps`] and `state` is a scalar value `val | xz << 1`.
#[derive(Debug, Clone)]
enum Keys {
    Narrow(Vec<u32>),
    Wide(Vec<u64>),
}

impl Keys {
    fn len(&self) -> usize {
        match self {
            Self::Narrow(k) => k.len(),
            Self::Wide(k) => k.len(),
        }
    }

    fn get(&self, i: usize) -> u64 {
        match self {
            Self::Narrow(k) => u64::from(k[i]),
            Self::Wide(k) => k[i],
        }
    }

    fn time(&self, i: usize) -> usize {
        (self.get(i) >> 2) as usize
    }

    /// How many records come before time index `t`.
    fn before(&self, t: usize) -> usize {
        match self {
            Self::Narrow(k) => k.partition_point(|&k| ((k >> 2) as usize) < t),
            Self::Wide(k) => k.partition_point(|&k| ((k >> 2) as usize) < t),
        }
    }

    fn push(&mut self, t: usize, state: u8) {
        if let Self::Narrow(k) = self {
            if t < narrow_limit() {
                return k.push(((t as u32) << 2) | u32::from(state));
            }
            *self = Self::Wide(k.iter().map(|&k| u64::from(k)).collect());
        }
        if let Self::Wide(k) = self {
            k.push(((t as u64) << 2) | u64::from(state));
        }
    }

    /// Copies record `from` over the earlier record `to`.
    fn copy(&mut self, from: usize, to: usize) {
        match self {
            Self::Narrow(k) => k[to] = k[from],
            Self::Wide(k) => k[to] = k[from],
        }
    }

    fn truncate(&mut self, n: usize) {
        match self {
            Self::Narrow(k) => k.truncate(n),
            Self::Wide(k) => k.truncate(n),
        }
    }

    /// Drops the first `n` records and moves the rest `by` time indices
    /// earlier, down to 0.
    fn trim(&mut self, n: usize, by: usize) {
        match self {
            Self::Narrow(k) => {
                k.drain(..n);
                let by = by.min(u32::MAX as usize) as u32;
                k.iter_mut()
                    .for_each(|k| *k = ((*k >> 2).saturating_sub(by) << 2) | (*k & 3));
            }
            Self::Wide(k) => {
                k.drain(..n);
                k.iter_mut()
                    .for_each(|k| *k = ((*k >> 2).saturating_sub(by as u64) << 2) | (*k & 3));
            }
        }
    }
}

/// The scalar state of `v`, when it is a normalized 1-bit value.
fn state_of(v: &LogicVal) -> Option<u8> {
    match *v {
        LogicVal::Bits64 { val, xz, width: 1 } if val <= 1 && xz <= 1 => {
            Some((val | xz << 1) as u8)
        }
        _ => None,
    }
}

/// The values of one VCD ID code, time-ordered with no repeated value.
#[derive(Debug, Clone)]
struct Series {
    /// Declared width; a value may have another (a scalar on a bus).
    width: u32,
    keys: Keys,
    /// One value per record, or none while every value is a scalar state.
    vals: Vec<LogicVal>,
}

static NO_SERIES: Series = Series::new(0);

impl Series {
    const fn new(width: u32) -> Self {
        Self {
            width,
            keys: Keys::Narrow(Vec::new()),
            vals: Vec::new(),
        }
    }

    fn len(&self) -> usize {
        self.keys.len()
    }

    fn value(&self, i: usize) -> LogicVal {
        match self.vals.get(i) {
            Some(v) => v.clone(),
            None => {
                let s = self.keys.get(i);
                LogicVal::Bits64 {
                    val: s & 1,
                    xz: (s >> 1) & 1,
                    width: 1,
                }
            }
        }
    }

    fn same(&self, i: usize, j: usize) -> bool {
        if self.vals.is_empty() {
            (self.keys.get(i) ^ self.keys.get(j)) & 3 == 0
        } else {
            self.vals[i] == self.vals[j]
        }
    }

    /// Records `v` at time index `t`, replacing a record already there.
    fn push(&mut self, t: usize, v: LogicVal) {
        let n = self.len();
        if n > 0 && self.keys.time(n - 1) == t {
            self.keys.truncate(n - 1);
            self.vals.truncate(n - 1);
        }
        match state_of(&v) {
            Some(s) if self.vals.is_empty() => self.keys.push(t, s),
            _ => {
                if self.vals.is_empty() {
                    self.vals = (0..self.len()).map(|i| self.value(i)).collect();
                }
                self.keys.push(t, 0);
                self.vals.push(v);
            }
        }
    }

    /// Orders the records by the new time index `map[t]` (stable, by time only).
    fn remap(&mut self, map: &[usize]) {
        let mut order: Vec<usize> = (0..self.len()).collect();
        order.sort_by_key(|&i| map[self.keys.time(i)]);
        let keys = std::mem::replace(
            &mut self.keys,
            Keys::Narrow(Vec::with_capacity(order.len())),
        );
        for &i in &order {
            let k = keys.get(i);
            self.keys.push(map[(k >> 2) as usize], (k & 3) as u8);
        }
        if !self.vals.is_empty() {
            self.vals = order.iter().map(|&i| self.vals[i].clone()).collect();
        }
    }

    /// On time-ordered records, keeps the last value at each time, then
    /// drops values equal to the one before.
    fn compact(&mut self) {
        let n = self.len();
        let mut w = 0;
        for r in 0..n {
            if r + 1 < n && self.keys.time(r + 1) == self.keys.time(r) {
                continue;
            }
            if w > 0 && self.same(w - 1, r) {
                continue;
            }
            if w != r {
                self.keys.copy(r, w);
                if !self.vals.is_empty() {
                    self.vals.swap(r, w);
                }
            }
            w += 1;
        }
        self.keys.truncate(w);
        self.vals.truncate(w);
    }

    /// Toggles of records `from..to` against the record before each.
    fn toggles(&self, from: usize, to: usize) -> u64 {
        if self.vals.is_empty() {
            let state = |i| (self.keys.get(i) & 3) as u8;
            (from..to)
                .filter(|&i| state(i) < 2 && state(i - 1) < 2 && state(i) != state(i - 1))
                .count() as u64
        } else {
            (from..to)
                .map(|i| self.vals[i - 1].toggles(&self.vals[i]))
                .sum()
        }
    }
}

/// Parsed VCD waveform database: a scope tree of declarations and one
/// packed change list per series over a shared time table.
#[derive(Debug, Clone)]
pub struct VcdData {
    pub timescale_num: u32,
    pub timescale_unit: SmolStr,
    signals: Vec<VcdSignal>,
    series: Vec<Series>,
    /// Strictly ascending unique timestamps once finished.
    timestamps: Vec<u64>,
    scopes: Vec<Scope>,
    children: foldhash::HashMap<(ScopeId, SmolStr), ScopeId>,
    /// A time went backwards: [`Self::finish`] sorts.
    unsorted: bool,
}

impl Default for VcdData {
    fn default() -> Self {
        Self {
            timescale_num: 1,
            timescale_unit: SmolStr::default(),
            signals: Vec::new(),
            series: Vec::new(),
            timestamps: Vec::new(),
            scopes: vec![Scope {
                parent: ScopeId::ROOT,
                name: SmolStr::default(),
            }],
            children: foldhash::HashMap::default(),
            unsorted: false,
        }
    }
}

/// Equal time unit, time table, declarations (scope paths, aliases, widths)
/// and values, however the records are stored or the scopes were created.
impl PartialEq for VcdData {
    fn eq(&self, other: &Self) -> bool {
        let same_signal = |a: &VcdSignal, b: &VcdSignal| {
            (&a.name, &a.bit_range, a.width, a.series) == (&b.name, &b.bit_range, b.width, b.series)
                && self.same_scope(a.scope, other, b.scope)
        };
        let same_series = |a: &Series, b: &Series| {
            a.width == b.width
                && a.len() == b.len()
                && (0..a.len())
                    .all(|i| a.keys.time(i) == b.keys.time(i) && a.value(i) == b.value(i))
        };
        (self.timescale_num, &self.timescale_unit, &self.timestamps)
            == (
                other.timescale_num,
                &other.timescale_unit,
                &other.timestamps,
            )
            && self.signals.len() == other.signals.len()
            && (self.signals.iter().zip(&other.signals)).all(|(a, b)| same_signal(a, b))
            && self.series.len() == other.series.len()
            && (self.series.iter().zip(&other.series)).all(|(a, b)| same_series(a, b))
    }
}

impl Eq for VcdData {}

impl VcdData {
    /// The child `name` of `parent`, added on first use.
    pub fn add_scope(&mut self, parent: ScopeId, name: &str) -> ScopeId {
        let key = (parent, SmolStr::new(name));
        if let Some(&id) = self.children.get(&key) {
            return id;
        }
        let id = ScopeId(self.scopes.len() as u32);
        self.scopes.push(Scope {
            parent,
            name: key.1.clone(),
        });
        self.children.insert(key, id);
        id
    }

    /// The scope at `path` below the root, added on first use.
    pub fn add_scope_path<S: AsRef<str>>(&mut self, path: &[S]) -> ScopeId {
        (path.iter()).fold(ScopeId::ROOT, |p, s| self.add_scope(p, s.as_ref()))
    }

    /// The existing scope at `path` below the root.
    pub fn find_scope<S: AsRef<str>>(&self, path: &[S]) -> Option<ScopeId> {
        path.iter().try_fold(ScopeId::ROOT, |p, s| {
            self.children.get(&(p, SmolStr::new(s.as_ref()))).copied()
        })
    }

    /// The enclosing scope, `None` for the root.
    pub fn scope_parent(&self, id: ScopeId) -> Option<ScopeId> {
        (id != ScopeId::ROOT).then(|| self.scopes[id.0 as usize].parent)
    }

    /// The last segment of the scope's path (empty for the root).
    pub fn scope_name(&self, id: ScopeId) -> &SmolStr {
        &self.scopes[id.0 as usize].name
    }

    /// The scope's path below the root, outermost first.
    pub fn scope_path(&self, id: ScopeId) -> Vec<SmolStr> {
        let mut path = Vec::new();
        let mut at = id;
        while let Some(parent) = self.scope_parent(at) {
            path.push(self.scope_name(at).clone());
            at = parent;
        }
        path.reverse();
        path
    }

    fn same_scope(&self, mut a: ScopeId, other: &Self, mut b: ScopeId) -> bool {
        loop {
            match (self.scope_parent(a), other.scope_parent(b)) {
                (None, None) => return true,
                (Some(pa), Some(pb)) if self.scope_name(a) == other.scope_name(b) => {
                    (a, b) = (pa, pb);
                }
                _ => return false,
            }
        }
    }

    /// Declares a signal in `scope`: with `alias`, one more name of that
    /// series; else a new series of declared `width`.
    pub fn add_signal(
        &mut self,
        scope: ScopeId,
        name: SmolStr,
        bit_range: Option<SmolStr>,
        width: u32,
        alias: Option<SignalSeriesId>,
    ) -> SignalSeriesId {
        let series = alias.unwrap_or_else(|| {
            self.series.push(Series::new(width));
            SignalSeriesId(self.series.len() as u32 - 1)
        });
        self.signals.push(VcdSignal {
            scope,
            name,
            bit_range,
            width,
            series,
        });
        series
    }

    /// Starts time `t` for the next [`Self::push_change`]s; the latest time
    /// again continues it, and an earlier one waits for [`Self::finish`].
    pub fn push_time(&mut self, t: u64) {
        match self.timestamps.last() {
            Some(&last) if last == t => {}
            last => {
                self.unsorted |= last.is_some_and(|&l| t < l);
                self.timestamps.push(t);
            }
        }
    }

    /// Records `val` for `id` at the latest time (time 0 before any time);
    /// a later value at the same time replaces it.
    pub fn push_change(&mut self, id: SignalSeriesId, val: LogicVal) {
        if self.timestamps.is_empty() {
            self.timestamps.push(0);
        }
        let t = self.timestamps.len() - 1;
        self.series[id.index()].push(t, val);
    }

    /// Sorts times pushed out of order, then keeps each series' last value
    /// at a time and drops values equal to the one before.
    pub fn finish(&mut self) {
        if std::mem::take(&mut self.unsorted) {
            let mut times = self.timestamps.clone();
            times.sort_unstable();
            times.dedup();
            let map: Vec<usize> = (self.timestamps.iter())
                .map(|t| times.partition_point(|x| x < t))
                .collect();
            self.series.iter_mut().for_each(|s| s.remap(&map));
            self.timestamps = times;
        }
        self.series.iter_mut().for_each(Series::compact);
    }

    /// Drops the `n` oldest times (none unless a later one stays); each
    /// series keeps its value at the new first time as a change there.
    pub fn trim_oldest(&mut self, n: usize) {
        if n == 0 || n >= self.timestamps.len() {
            return;
        }
        for s in &mut self.series {
            let drop = s.keys.before(n + 1).saturating_sub(1);
            s.keys.trim(drop, n);
            if !s.vals.is_empty() {
                s.vals.drain(..drop);
            }
        }
        self.timestamps.drain(..n);
    }

    /// Strictly ascending unique timestamps (may be empty if the VCD has none).
    pub fn timestamps(&self) -> &[u64] {
        &self.timestamps
    }

    pub fn signals(&self) -> &[VcdSignal] {
        &self.signals
    }

    pub fn series_count(&self) -> usize {
        self.series.len()
    }

    /// The declared width of series `id`.
    pub fn series_width(&self, id: SignalSeriesId) -> Option<u32> {
        self.series.get(id.index()).map(|s| s.width)
    }

    /// `id`'s changes `(time, value)` in time order (none for a bad `id`).
    pub fn changes(
        &self,
        id: SignalSeriesId,
    ) -> impl DoubleEndedIterator<Item = (u64, LogicVal)> + ExactSizeIterator + '_ {
        let s = self.series.get(id.index()).unwrap_or(&NO_SERIES);
        (0..s.len()).map(move |i| (self.timestamps[s.keys.time(i)], s.value(i)))
    }

    /// `0 <-> 1` bit flips of `id` over the inclusive ticks `lo..=hi`,
    /// counted from its value just before `lo` (a series with none takes its
    /// first record as the baseline); 0 for a bad `id`.
    pub fn toggle_count(&self, id: SignalSeriesId, lo: u64, hi: u64) -> u64 {
        let Some(s) = self.series.get(id.index()) else {
            return 0;
        };
        let from = s
            .keys
            .before(self.timestamps.partition_point(|&t| t < lo))
            .max(1);
        let to = s.keys.before(self.timestamps.partition_point(|&t| t <= hi));
        s.toggles(from, to.max(from))
    }

    pub fn start_time(&self) -> u64 {
        self.timestamps.first().copied().unwrap_or(0)
    }

    pub fn end_time(&self) -> u64 {
        self.timestamps.last().copied().unwrap_or(0)
    }

    /// The record of `id` before time index `t`, with its series.
    fn last_before(&self, id: SignalSeriesId, t: usize) -> Option<(&Series, Option<usize>)> {
        let s = self.series.get(id.index())?;
        Some((s, s.keys.before(t).checked_sub(1)))
    }

    /// Last recorded value at or before `time`, or declaration-width `X` before the first change.
    pub fn value_at(&self, id: SignalSeriesId, time: u64) -> LogicVal {
        let t = self.timestamps.partition_point(|&t| t <= time);
        match self.last_before(id, t) {
            None => LogicVal::x(1),
            Some((s, None)) => LogicVal::x(s.width),
            Some((s, Some(i))) => s.value(i),
        }
    }

    /// Latest transition timestamp strictly before `time`.
    pub fn prev_change(&self, id: SignalSeriesId, time: u64) -> Option<u64> {
        let t = self.timestamps.partition_point(|&t| t < time);
        let (s, i) = self.last_before(id, t)?;
        Some(self.timestamps[s.keys.time(i?)])
    }

    /// Earliest transition timestamp strictly after `time`.
    pub fn next_change(&self, id: SignalSeriesId, time: u64) -> Option<u64> {
        let s = self.series.get(id.index())?;
        let i = s
            .keys
            .before(self.timestamps.partition_point(|&t| t <= time));
        (i < s.len()).then(|| self.timestamps[s.keys.time(i)])
    }

    /// Whether `id` has any recorded transition in the half-open interval `(lo, hi]`.
    pub fn has_transition_in(&self, id: SignalSeriesId, lo: u64, hi: u64) -> bool {
        hi > lo && self.next_change(id, lo).is_some_and(|t| t <= hi)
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

    /// [`Self::match_module`] reusing the `root_scope` of an earlier link to `root_top`.
    pub fn match_module_with_root(
        vcd: &VcdData,
        design: &Design,
        root_top: ModuleId,
        path: &HierarchyPath,
        root_scope: Vec<SmolStr>,
    ) -> Self {
        link::match_module_with_root(vcd, design, root_top, path, root_scope)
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
        let nets = self.matched.iter().filter(|m| m.net_ref.is_some()).count();
        self.by_ref.reserve(self.matched.len() + nets);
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

    #[test]
    fn logic_val_size() {
        assert_eq!(size_of::<LogicVal>(), 24);
        assert_eq!(size_of::<(u64, LogicVal)>(), 32);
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
        let mut data = VcdData {
            timescale_num: 100,
            timescale_unit: "ps".into(),
            ..VcdData::default()
        };
        data.add_signal(ScopeId::ROOT, "a".into(), None, 1, None);
        for (t, v) in [(10, '0'), (30, '1'), (50, '0')] {
            data.push_time(t);
            data.push_change(s0, LogicVal::scalar(v));
        }
        assert_eq!(data.timestamps(), [10, 30, 50]);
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
        let mut single = VcdData::default();
        single.push_time(0);
        assert_eq!(
            (
                single.start_time(),
                single.end_time(),
                single.timestamp_index_at(0)
            ),
            (0, 0, 0)
        );
    }

    thread_local! {
        /// [`narrow_limit`] on this test thread.
        pub(super) static NARROW: std::cell::Cell<usize> = const { std::cell::Cell::new(NARROW_LIMIT) };
    }

    fn assert_shared<T: Send + Sync + Clone + PartialEq + Eq>() {}

    /// `(time, values per series)` pushed in order into series of `widths`.
    fn build(widths: &[u32], steps: &[(u64, &[(u32, &str)])]) -> VcdData {
        assert_shared::<VcdData>();
        let mut d = VcdData::default();
        let top = d.add_scope_path(&["top"]);
        for (i, &w) in widths.iter().enumerate() {
            d.add_signal(top, format!("s{i}").into(), None, w, None);
        }
        for &(t, values) in steps {
            d.push_time(t);
            for &(s, bits) in values {
                let w = widths[s as usize];
                d.push_change(SignalSeriesId(s), LogicVal::from_bits(bits, w));
            }
        }
        d.finish();
        d
    }

    fn changes(d: &VcdData, s: u32) -> Vec<(u64, String)> {
        (d.changes(SignalSeriesId(s)))
            .map(|(t, v)| (t, v.format_binary()))
            .collect()
    }

    #[test]
    fn records_promote_to_wide_keys_at_the_narrow_limit() {
        let steps: Vec<(u64, Vec<(u32, &str)>)> = (0..9u64)
            .map(|t| {
                let bit = if t % 2 == 0 { "0" } else { "1" };
                // Series 1 changes only before the limit; 2 holds a vector.
                let mut v = vec![(0, bit)];
                if t < 3 {
                    v.push((1, bit));
                }
                v.push((2, if t % 3 == 0 { "10" } else { "x1" }));
                (t * 10, v)
            })
            .collect();
        let steps: Vec<_> = steps.iter().map(|(t, v)| (*t, v.as_slice())).collect();
        let narrow = build(&[1, 1, 2], &steps);
        NARROW.with(|n| n.set(4));
        let wide = build(&[1, 1, 2], &steps);
        NARROW.with(|n| n.set(NARROW_LIMIT));
        let tier = |d: &VcdData, s: usize| matches!(d.series[s].keys, Keys::Wide(_));
        assert_eq!([0, 1, 2].map(|s| tier(&narrow, s)), [false; 3]);
        assert_eq!([0, 1, 2].map(|s| tier(&wide, s)), [true, false, true]);
        // Index 4 is the first wide one; every index survives the shift.
        let keys = &wide.series[0].keys;
        assert_eq!(
            (0..keys.len()).map(|i| keys.time(i)).collect::<Vec<_>>(),
            (0..9).collect::<Vec<_>>()
        );
        assert_eq!(wide, narrow, "tiers compare by value");
        assert_eq!(changes(&wide, 0), changes(&narrow, 0));
        assert_eq!(changes(&wide, 2)[2], (30, "2'b10".to_string()));

        // A backward time remaps narrow and wide series alike.
        NARROW.with(|n| n.set(2));
        let mixed = build(
            &[1, 2],
            &[
                (40, &[(0, "1"), (1, "10")]),
                (10, &[(0, "0")]),
                (30, &[(0, "1"), (1, "01")]),
                (20, &[(0, "0"), (1, "01")]),
                (40, &[(1, "11")]),
            ],
        );
        NARROW.with(|n| n.set(NARROW_LIMIT));
        assert_eq!(mixed.timestamps(), [10, 20, 30, 40]);
        assert_eq!(
            changes(&mixed, 0),
            [(10, "1'b0"), (30, "1'b1")].map(|(t, v)| (t, v.to_string()))
        );
        assert_eq!(
            changes(&mixed, 1),
            [(20, "2'b01"), (40, "2'b11")].map(|(t, v)| (t, v.to_string()))
        );
    }

    #[test]
    fn same_time_keeps_the_last_value_and_repeats_drop_after_sorting() {
        // #0 0 #5 1 #5 0: one index for both #5, and 0 again is no change.
        let d = build(
            &[1],
            &[(0, &[(0, "0")]), (5, &[(0, "1")]), (5, &[(0, "0")])],
        );
        assert_eq!(d.timestamps(), [0, 5]);
        assert_eq!(changes(&d, 0), [(0, "1'b0".to_string())]);
        // A repeat is only dropped once a backward time is sorted in.
        let d = build(
            &[1],
            &[(0, &[(0, "0")]), (10, &[(0, "0")]), (5, &[(0, "1")])],
        );
        assert_eq!(
            changes(&d, 0),
            [(0, "1'b0"), (5, "1'b1"), (10, "1'b0")].map(|(t, v)| (t, v.to_string()))
        );
        // A scalar on a 128-bit declaration keeps its own width.
        let s = SignalSeriesId(0);
        let mut d = build(&[128], &[(0, &[(0, &"1".repeat(128))])]);
        d.push_time(3);
        d.push_change(s, LogicVal::scalar('1'));
        assert_eq!(d.value_at(s, 3), LogicVal::scalar('1'));
        assert_eq!(d.value_at(s, 0).width(), 128);
        assert_eq!(d.series_width(s), Some(128));
        let mut again = d.clone();
        again.push_change(s, LogicVal::scalar('1'));
        assert_eq!(again, d, "the same value again at the latest time");
    }

    #[test]
    fn trim_oldest_pins_the_last_earlier_value_at_the_new_start() {
        let mut d = build(
            &[1, 1, 1],
            &[
                (0, &[(0, "0")]),
                (1, &[(0, "1")]),
                (2, &[]),
                (3, &[(0, "0"), (1, "1")]),
                (4, &[(0, "1")]),
            ],
        );
        d.trim_oldest(2);
        assert_eq!(d.timestamps(), [2, 3, 4]);
        let ch = |s| changes(&d, s);
        let want = |l: &[(u64, &str)]| {
            l.iter()
                .map(|&(t, v)| (t, v.to_string()))
                .collect::<Vec<_>>()
        };
        assert_eq!(ch(0), want(&[(2, "1'b1"), (3, "1'b0"), (4, "1'b1")]));
        assert_eq!(
            ch(1),
            want(&[(3, "1'b1")]),
            "no baseline before its first value"
        );
        assert!(ch(2).is_empty());
        assert_eq!(d.value_at(SignalSeriesId(1), 2), LogicVal::x(1));
        // Nothing to keep after the cut: unchanged.
        let before = d.clone();
        d.trim_oldest(3);
        assert_eq!(d, before);
    }

    #[test]
    fn equality_ignores_scope_creation_order_and_empty_scopes() {
        let declare = |d: &mut VcdData, order: &[&[&str]]| {
            for path in order {
                d.add_scope_path(path);
            }
            let a = d.add_scope_path(&["top", "a"]);
            let top = d.add_scope_path(&["top"]);
            let s = d.add_signal(a, "x".into(), None, 1, None);
            d.add_signal(top, "x_alias".into(), None, 1, Some(s));
            d.push_change(s, LogicVal::scalar('1'));
        };
        let (mut p, mut q) = (VcdData::default(), VcdData::default());
        declare(&mut p, &[]);
        declare(&mut q, &[&["empty"], &["top", "b"], &["top", "a"]]);
        assert_ne!(p.signals()[0].scope(), q.signals()[0].scope());
        assert_eq!(p, q);
        assert_eq!(q.scope_path(q.signals()[0].scope()), ["top", "a"]);
        assert_eq!(
            q.find_scope(&["top", "b"])
                .map(|b| q.scope_name(b).as_str()),
            Some("b")
        );
        assert_eq!(q.find_scope(&["top", "c"]), None);
        let mut r = VcdData::default();
        let c = r.add_scope_path(&["top", "c"]);
        let s = r.add_signal(c, "x".into(), None, 1, None);
        r.add_signal(
            r.find_scope(&["top"]).unwrap(),
            "x_alias".into(),
            None,
            1,
            Some(s),
        );
        r.push_change(s, LogicVal::scalar('1'));
        assert_ne!(p, r, "another scope path");
    }

    #[test]
    fn ascii_and_unicode_bits_normalize_alike() {
        let wide = "01xz".repeat(17);
        assert_eq!(
            LogicVal::from_bits(&wide, 68),
            LogicVal::Wide(Arc::from(wide.as_str()))
        );
        assert_eq!(
            LogicVal::from_bits(&wide.to_uppercase().replace("XZ", "X_Z"), 68),
            LogicVal::Wide(Arc::from(wide.as_str()))
        );
        assert_eq!(
            LogicVal::from_bits("1\u{e9}0", 4).format_binary(),
            "4'b01x0"
        );
        assert_eq!(
            LogicVal::from_bits("Z\u{e9}0", 70).format_binary(),
            format!("70'b{}zx0", "z".repeat(67))
        );
    }
}
