//! Bit-range selection and overlap helpers for bus nets.

use std::collections::HashMap;

use crate::ir::{Module, Net, NetId};

/// The bits of one net a connection carries: all of them, or the declared
/// indices `lo..=hi` (`lo <= hi` whichever way the net is declared).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BitKey {
    Whole(NetId),
    Bits(NetId, i32, i32),
}

impl BitKey {
    /// The underlying net ID.
    pub fn net(self) -> NetId {
        match self {
            Self::Whole(n) | Self::Bits(n, ..) => n,
        }
    }

    /// Whether two keys refer to the same net and share at least one bit.
    pub fn overlaps(self, other: Self) -> bool {
        if self.net() != other.net() {
            return false;
        }
        match (self, other) {
            (Self::Whole(_), _) | (_, Self::Whole(_)) => true,
            (Self::Bits(_, a_lo, a_hi), Self::Bits(_, b_lo, b_hi)) => a_lo <= b_hi && b_lo <= a_hi,
        }
    }

    /// The single bit index when this key selects exactly one bit.
    pub fn single_bit(self) -> Option<i32> {
        match self {
            Self::Bits(_, lo, hi) if lo == hi => Some(lo),
            _ => None,
        }
    }

    /// By net, a whole key first, then by range.
    fn order(self) -> (NetId, bool, i32, i32) {
        match self {
            Self::Whole(n) => (n, false, 0, 0),
            Self::Bits(n, lo, hi) => (n, true, lo, hi),
        }
    }
}

/// The bits of `nets` (ascending, distinct) that `expr`, the unescaped text
/// of their connection, carries: sorted by net with each net at least once,
/// or empty when every net is carried whole. Names, constants, constant
/// `[i]`, `[m:l]`, `[b+:w]` and `[b-:w]` selects, concatenations and
/// replications are split; any other expression carries its nets whole.
pub fn bit_keys(module: &Module, nets: &[NetId], expr: &str) -> Vec<BitKey> {
    if !nets.iter().any(|&n| module.net(n).is_bus()) {
        return Vec::new();
    }
    let by_name: HashMap<&str, NetId> = if nets.len() > 16 {
        (nets.iter())
            .map(|&n| (module.net(n).name.as_str(), n))
            .collect()
    } else {
        HashMap::new()
    };
    let find = |name: &str| {
        if by_name.is_empty() {
            nets.iter().copied().find(|&n| module.net(n).name == name)
        } else {
            by_name.get(name).copied()
        }
    };
    // A whole name first: an escaped name may hold any character.
    if find(expr.trim()).is_some() {
        return Vec::new();
    }
    let mut keys = Vec::new();
    let mut term = |t: &str| {
        let t = t.trim();
        if let Some(n) = find(t) {
            keys.push(BitKey::Whole(n));
            return true;
        }
        // Empty, a constant or a replication count.
        if t.is_empty() || t.starts_with(|c: char| c.is_ascii_digit() || c == '\'') {
            return true;
        }
        let Some((base, sel)) = t.strip_suffix(']').and_then(|t| t.rsplit_once('[')) else {
            return false;
        };
        let key = find(base.trim_end()).and_then(|n| select(module.net(n), n, sel));
        keys.extend(key);
        key.is_some()
    };
    let (mut depth, mut start) = (0usize, 0);
    for (i, c) in expr.char_indices() {
        match c {
            '[' => depth += 1,
            ']' => depth = depth.saturating_sub(1),
            '{' | '}' | ',' if depth == 0 => {
                if !term(&expr[start..i]) {
                    return Vec::new();
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    if !term(&expr[start..]) {
        return Vec::new();
    }
    // Per net: a whole key absorbs the rest, and touching ranges join.
    keys.sort_unstable_by_key(|k| k.order());
    let mut merged: Vec<BitKey> = Vec::with_capacity(keys.len());
    for k in keys {
        match (merged.last_mut(), k) {
            (Some(last @ BitKey::Whole(_)), _) if last.net() == k.net() => {}
            (Some(BitKey::Bits(n, _, hi)), BitKey::Bits(m, lo, top))
                if *n == m && i64::from(lo) <= i64::from(*hi) + 1 =>
            {
                *hi = (*hi).max(top);
            }
            _ => merged.push(k),
        }
    }
    for k in &mut merged {
        if let BitKey::Bits(n, lo, hi) = *k
            && declared(module.net(n)) == Some((lo, hi))
        {
            *k = BitKey::Whole(n);
        }
    }
    let covers = (merged.chunk_by(|a, b| a.net() == b.net()))
        .map(|run| run[0].net())
        .eq(nets.iter().copied());
    if !covers || merged.iter().all(|k| matches!(k, BitKey::Whole(_))) {
        return Vec::new();
    }
    merged
}

/// Like [`bit_keys`], but accepts arbitrary order/duplicates in `nets` and
/// expands an empty whole-net result into explicit `BitKey::Whole(n)` entries
/// so callers can intersect directly without dropping scalars or whole buses.
pub fn expand_bit_keys(module: &Module, nets: &[NetId], expr: &str) -> Vec<BitKey> {
    if nets.is_empty() {
        return Vec::new();
    }
    let sorted = nets.windows(2).all(|w| w[0] < w[1]);
    if sorted {
        let keys = bit_keys(module, nets, expr);
        if keys.is_empty() {
            nets.iter().copied().map(BitKey::Whole).collect()
        } else {
            keys
        }
    } else {
        let mut uniq = nets.to_vec();
        uniq.sort_unstable();
        uniq.dedup();
        let keys = bit_keys(module, &uniq, expr);
        if keys.is_empty() {
            uniq.into_iter().map(BitKey::Whole).collect()
        } else {
            keys
        }
    }
}

/// Resolves an external net or bus-bit name against `module`.
///
/// Checks the full trimmed name first so scalar nets containing brackets (such
/// as `u_rf/regs[0][0]`) stay whole. Otherwise splits a trailing `[...]` or
/// `<...>` constant select against a declared bus, returning `None` when the
/// base net does not exist or the select falls outside declared bounds.
pub fn resolve_net_bit(module: &Module, name: &str) -> Option<BitKey> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    if let Some(id) = module.find_net(name) {
        return Some(BitKey::Whole(id));
    }
    let (base, sel) = name
        .strip_suffix(']')
        .and_then(|s| s.rsplit_once('['))
        .or_else(|| name.strip_suffix('>').and_then(|s| s.rsplit_once('<')))?;
    let id = module.find_net(base.trim_end())?;
    select_strict(module.net(id), id, sel)
}

/// Parses a constant select expression (`i`, `m:l`, `b+:w`, `b-:w`) into an
/// unordered `(a, b)` endpoint pair.
fn parse_select_bounds(sel: &str) -> Option<(i32, i32)> {
    let int = |s: &str| s.trim().parse::<i32>().ok();
    let width = |s: &str| int(s).filter(|&w| w > 0).map(|w| w - 1);
    if let Some((base, w)) = sel.split_once("+:") {
        let base = int(base)?;
        Some((base, base.checked_add(width(w)?)?))
    } else if let Some((base, w)) = sel.split_once("-:") {
        let base = int(base)?;
        Some((base, base.checked_sub(width(w)?)?))
    } else if let Some((m, l)) = sel.split_once(':') {
        Some((int(m)?, int(l)?))
    } else {
        let i = int(sel)?;
        Some((i, i))
    }
}

/// The key of the constant select `sel` of net `n`, clipped to its declared
/// bits; `None` when `sel` is not a constant select.
fn select(net: &Net, n: NetId, sel: &str) -> Option<BitKey> {
    let (a, b) = parse_select_bounds(sel)?;
    let Some((first, last)) = declared(net) else {
        return Some(BitKey::Whole(n));
    };
    let (lo, hi) = (a.min(b).max(first), a.max(b).min(last));
    Some(if lo > hi || (lo, hi) == (first, last) {
        BitKey::Whole(n)
    } else {
        BitKey::Bits(n, lo, hi)
    })
}

/// Strict variant of [`select`]: requires a declared numeric range and rejects
/// any bit index outside `first..=last`.
fn select_strict(net: &Net, n: NetId, sel: &str) -> Option<BitKey> {
    let (a, b) = parse_select_bounds(sel)?;
    let (first, last) = declared(net)?;
    let (lo, hi) = (a.min(b), a.max(b));
    if lo < first || hi > last {
        return None;
    }
    Some(if (lo, hi) == (first, last) {
        BitKey::Whole(n)
    } else {
        BitKey::Bits(n, lo, hi)
    })
}

/// The lowest and highest declared index of a net with a numeric range.
fn declared(net: &Net) -> Option<(i32, i32)> {
    let range = net.range.as_ref()?;
    let (msb, lsb) = (range.msb?, range.lsb?);
    Some((msb.min(lsb), msb.max(lsb)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{BitRange, ModuleId, ModuleKind, NetKind};

    fn test_module() -> Module {
        Module {
            id: ModuleId(0),
            name: "m".into(),
            kind: ModuleKind::UserModule,
            params: vec![],
            ports: vec![],
            instances: vec![],
            nets: vec![],
            assigns: vec![],
            source_span: None,
        }
    }

    fn add_net(m: &mut Module, name: &str, range: Option<(i32, i32)>) -> NetId {
        let id = NetId(m.nets.len() as u32);
        m.nets.push(Net {
            id,
            name: name.into(),
            range: range.map(|(msb, lsb)| BitRange::numeric(msb, lsb)),
            is_port: false,
            kind: NetKind::Wire,
        });
        id
    }

    #[test]
    fn overlaps_checks_same_net_and_bit_ranges() {
        let a = NetId(0);
        let b = NetId(1);
        assert!(BitKey::Whole(a).overlaps(BitKey::Bits(a, 3, 3)));
        assert!(BitKey::Bits(a, 0, 3).overlaps(BitKey::Bits(a, 3, 5)));
        assert!(!BitKey::Bits(a, 0, 2).overlaps(BitKey::Bits(a, 3, 5)));
        assert!(!BitKey::Whole(a).overlaps(BitKey::Whole(b)));
        assert_eq!(BitKey::Bits(a, 4, 4).single_bit(), Some(4));
        assert_eq!(BitKey::Bits(a, 4, 5).single_bit(), None);
        assert_eq!(BitKey::Whole(a).single_bit(), None);
    }

    #[test]
    fn expand_bit_keys_preserves_scalars_whole_buses_and_concats() {
        let mut m = test_module();
        let bus = add_net(&mut m, "b", Some((7, 0)));
        let s = add_net(&mut m, "s", None);
        assert_eq!(expand_bit_keys(&m, &[s], "s"), vec![BitKey::Whole(s)]);
        assert_eq!(expand_bit_keys(&m, &[bus], "b"), vec![BitKey::Whole(bus)]);
        assert_eq!(
            expand_bit_keys(&m, &[s, bus, s], "{s, b[1], 2'b00}"),
            vec![BitKey::Bits(bus, 1, 1), BitKey::Whole(s)]
        );
    }

    #[test]
    fn resolve_net_bit_prefers_exact_name_and_rejects_out_of_bounds() {
        let mut m = test_module();
        let instr = add_net(&mut m, "instr", Some((31, 0)));
        let reg = add_net(&mut m, "u_rf/regs[0][0]", None);
        let scalar = add_net(&mut m, "clk", None);

        assert_eq!(
            resolve_net_bit(&m, "u_rf/regs[0][0]"),
            Some(BitKey::Whole(reg))
        );
        assert_eq!(
            resolve_net_bit(&m, "instr[28]"),
            Some(BitKey::Bits(instr, 28, 28))
        );
        assert_eq!(
            resolve_net_bit(&m, "instr<28>"),
            Some(BitKey::Bits(instr, 28, 28))
        );
        assert_eq!(
            resolve_net_bit(&m, "instr[3:0]"),
            Some(BitKey::Bits(instr, 0, 3))
        );
        assert_eq!(
            resolve_net_bit(&m, "instr[31:0]"),
            Some(BitKey::Whole(instr))
        );
        assert_eq!(resolve_net_bit(&m, "instr[32]"), None);
        assert_eq!(resolve_net_bit(&m, "instr[-1]"), None);
        assert_eq!(resolve_net_bit(&m, "clk[0]"), None);
        assert_eq!(resolve_net_bit(&m, "missing[0]"), None);
        assert_eq!(resolve_net_bit(&m, "clk"), Some(BitKey::Whole(scalar)));
    }
}
