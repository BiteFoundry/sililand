//! Verilog expressions in port connections and `assign`s: names, bit and
//! part selects on `[msb:lsb]` buses in either order, sized constants,
//! concatenation, replication and the bitwise operators `~ & | ^ ~^ ?:`.
//! Anything else (`==`, `+`, a variable index) is refused.

use std::collections::HashMap;

use super::liberty_eval::{Bit4, Op, gate, push};
use crate::ir::{Module, NetId};

/// One bit an expression reads or writes, LSB-first within its vector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BitSrc {
    /// Bit `offset` (0 = the range's right end) of a net.
    Net(NetId, u32),
    K(Bit4),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum VExpr {
    Bits(Vec<BitSrc>),
    Concat(Vec<VExpr>),
    Repl(u32, Box<VExpr>),
    Not(Box<VExpr>),
    /// Reduction to one bit by the [`gate`] `and`, `or` or `xor`.
    Red(&'static str, Box<VExpr>),
    /// The bitwise [`gate`] `and`, `or`, `xor` or `xnor`.
    Bin(&'static str, Box<VExpr>, Box<VExpr>),
    Cond(Box<VExpr>, Box<VExpr>, Box<VExpr>),
}

/// Net names of a module, for matching whole (escaped) names before selects.
pub(crate) fn net_names(module: &Module) -> HashMap<&str, NetId> {
    let nets = module.nets.iter();
    nets.map(|n| (n.name.as_str(), n.id)).collect()
}

/// The declared `(msb, lsb)` of net `id`, `(0, 0)` for a scalar.
pub(crate) fn net_bounds(module: &Module, id: NetId) -> Result<(i32, i32), String> {
    let net = module.net(id);
    let r = net.range.as_ref();
    let bounds = r.map_or(Some((0, 0)), |r| r.msb.zip(r.lsb));
    bounds.ok_or_else(|| format!("unresolved width of `{}`", net.name))
}

/// Parses `src`; `Ok(None)` for an empty connection.
pub(crate) fn parse(
    src: &str,
    module: &Module,
    names: &HashMap<&str, NetId>,
) -> Result<Option<VExpr>, String> {
    let mut p = P {
        s: src.as_bytes(),
        i: 0,
        module,
        names,
    };
    if p.peek().is_none() {
        return Ok(None);
    }
    let e = p.cond()?;
    match p.peek() {
        None => Ok(Some(e)),
        Some(c) => Err(p.unsupported(c)),
    }
}

/// The plain bits of a connection (no operators), LSB-first.
pub fn conn_bits(src: &str, module: &Module) -> Result<Vec<BitSrc>, String> {
    match parse(src, module, &net_names(module))? {
        None => Ok(Vec::new()),
        Some(e) => plain_bits(&e).ok_or_else(|| format!("expression `{src}` in a port connection")),
    }
}

/// `e`'s bits when it uses no operator.
pub(crate) fn plain_bits(e: &VExpr) -> Option<Vec<BitSrc>> {
    Some(match e {
        VExpr::Bits(b) => b.clone(),
        VExpr::Concat(parts) => {
            let parts = parts.iter().rev().map(plain_bits);
            parts.collect::<Option<Vec<_>>>()?.concat()
        }
        VExpr::Repl(n, e) => plain_bits(e)?.repeat(*n as usize),
        _ => return None,
    })
}

impl VExpr {
    /// The self-determined width.
    pub(crate) fn width(&self) -> u32 {
        match self {
            VExpr::Bits(b) => b.len() as u32,
            VExpr::Concat(p) => p.iter().map(VExpr::width).sum(),
            VExpr::Repl(n, e) => n * e.width(),
            VExpr::Not(e) => e.width(),
            VExpr::Red(..) => 1,
            VExpr::Bin(_, a, b) | VExpr::Cond(_, a, b) => a.width().max(b.width()),
        }
    }
}

/// Emits `e` at context width `w` into `ops`, LSB-first; `input` turns each
/// leaf bit into an op (a cell input or a constant).
pub(crate) fn emit(
    e: &VExpr,
    w: u32,
    ops: &mut Vec<Op>,
    input: &mut dyn FnMut(BitSrc) -> Op,
) -> Vec<u32> {
    let mut bits = match e {
        VExpr::Bits(b) => b.iter().map(|&s| push(ops, input(s))).collect(),
        VExpr::Concat(parts) => {
            let parts = parts.iter().rev();
            parts.flat_map(|p| emit(p, p.width(), ops, input)).collect()
        }
        VExpr::Repl(n, e) => emit(e, e.width(), ops, input).repeat(*n as usize),
        VExpr::Not(a) => {
            let a = emit(a, w, ops, input);
            a.into_iter().map(|x| push(ops, Op::Not(x))).collect()
        }
        VExpr::Red(kind, a) => {
            let a = emit(a, a.width(), ops, input);
            vec![gate(ops, kind, &a)]
        }
        VExpr::Bin(kind, a, b) => {
            let (a, b) = (emit(a, w, ops, input), emit(b, w, ops, input));
            let ab = a.into_iter().zip(b);
            ab.map(|(x, y)| gate(ops, kind, &[x, y])).collect()
        }
        VExpr::Cond(c, a, b) => {
            let c = emit(c, c.width(), ops, input);
            let s = c[1..].iter().fold(c[0], |s, &x| push(ops, Op::Or(s, x)));
            let (a, b) = (emit(a, w, ops, input), emit(b, w, ops, input));
            let ba = b.into_iter().zip(a);
            ba.map(|(f, t)| push(ops, Op::Mux(s, f, t))).collect()
        }
    };
    if bits.len() < w as usize {
        let zero = push(ops, Op::K(Bit4::Zero));
        bits.resize(w as usize, zero);
    }
    bits.truncate(w as usize);
    bits
}

struct P<'a> {
    s: &'a [u8],
    i: usize,
    module: &'a Module,
    names: &'a HashMap<&'a str, NetId>,
}

/// Characters that end a name (selects are split off afterwards).
const STOP: &[u8] = b" \t\r\n,(){}?:~&|^!=<>+-*%;'\"";

impl P<'_> {
    fn peek(&mut self) -> Option<u8> {
        while self.s.get(self.i).is_some_and(u8::is_ascii_whitespace) {
            self.i += 1;
        }
        self.s.get(self.i).copied()
    }

    fn at(&mut self, tok: &str) -> bool {
        self.peek();
        self.s[self.i..].starts_with(tok.as_bytes())
    }

    fn eat(&mut self, tok: &str) -> bool {
        let hit = self.at(tok);
        self.i += if hit { tok.len() } else { 0 };
        hit
    }

    /// The bytes from here on while `ok` holds, consumed.
    fn take(&mut self, ok: impl Fn(u8) -> bool) -> String {
        let start = self.i;
        while self.s.get(self.i).is_some_and(|&c| ok(c)) {
            self.i += 1;
        }
        String::from_utf8_lossy(&self.s[start..self.i]).into_owned()
    }

    fn unsupported(&self, c: u8) -> String {
        let rest = String::from_utf8_lossy(&self.s[self.i..]);
        format!("unsupported `{}` in `{rest}`", char::from(c))
    }

    fn expect(&mut self, tok: &str) -> Result<(), String> {
        match self.peek() {
            _ if self.eat(tok) => Ok(()),
            Some(c) => Err(self.unsupported(c)),
            None => Err(format!("expected `{tok}`")),
        }
    }

    fn cond(&mut self) -> Result<VExpr, String> {
        let c = self.binary(0)?;
        if !self.eat("?") {
            return Ok(c);
        }
        let a = self.cond()?;
        self.expect(":")?;
        let b = self.cond()?;
        Ok(VExpr::Cond(Box::new(c), Box::new(a), Box::new(b)))
    }

    /// Binary operators from the loosest: `|`, then `^` and `~^`, then `&`.
    fn binary(&mut self, level: u8) -> Result<VExpr, String> {
        if level == 3 {
            return self.unary();
        }
        let mut v = self.binary(level + 1)?;
        loop {
            let kind = match level {
                0 if !self.at("||") && self.eat("|") => "or",
                1 if self.eat("~^") || self.eat("^~") => "xnor",
                1 if self.eat("^") => "xor",
                2 if !self.at("&&") && self.eat("&") => "and",
                _ => return Ok(v),
            };
            v = VExpr::Bin(kind, Box::new(v), Box::new(self.binary(level + 1)?));
        }
    }

    fn unary(&mut self) -> Result<VExpr, String> {
        for (tok, kind) in [("~&", "and"), ("~|", "or"), ("~^", "xor")] {
            if self.eat(tok) {
                let r = VExpr::Red(kind, Box::new(self.unary()?));
                return Ok(VExpr::Not(Box::new(r)));
            }
        }
        if self.eat("~") {
            return Ok(VExpr::Not(Box::new(self.unary()?)));
        }
        for (op, kind) in [(b'&', "and"), (b'|', "or"), (b'^', "xor")] {
            if self.peek() == Some(op) && self.s.get(self.i + 1) != Some(&op) {
                self.i += 1;
                return Ok(VExpr::Red(kind, Box::new(self.unary()?)));
            }
        }
        self.primary()
    }

    fn primary(&mut self) -> Result<VExpr, String> {
        match self.peek() {
            Some(b'(') => {
                self.i += 1;
                let v = self.cond()?;
                self.expect(")")?;
                Ok(v)
            }
            Some(b'{') => {
                self.i += 1;
                let first = self.cond()?;
                if !self.eat("{") {
                    return self.concat_tail(first);
                }
                let n = const_value(&first).ok_or("non-constant replication count")?;
                let inner = self.cond()?;
                let inner = self.concat_tail(inner)?;
                self.expect("}")?;
                Ok(VExpr::Repl(n, Box::new(inner)))
            }
            Some(c) if c.is_ascii_digit() || c == b'\'' => self.number().map(VExpr::Bits),
            Some(c) if !STOP.contains(&c) && c != b'[' => self.name(),
            Some(c) => Err(self.unsupported(c)),
            None => Err("unexpected end of expression".into()),
        }
    }

    /// The rest of `{first, ...}` after `first`, through the closing brace.
    fn concat_tail(&mut self, first: VExpr) -> Result<VExpr, String> {
        let mut parts = vec![first];
        while self.eat(",") {
            parts.push(self.cond()?);
        }
        self.expect("}")?;
        Ok(match parts.len() {
            1 => parts.remove(0),
            _ => VExpr::Concat(parts),
        })
    }

    /// A net name, matched whole first (`u_rf/regs[0][0]` is one escaped
    /// name), then at most one constant bit or part select.
    fn name(&mut self) -> Result<VExpr, String> {
        let start = self.i;
        let text = self.take(|c| !STOP.contains(&c));
        let cut = (1..=text.len())
            .rev()
            .filter(|&k| k == text.len() || text.as_bytes()[k] == b'[')
            .find(|&k| text.is_char_boundary(k) && self.names.contains_key(&text[..k]));
        let Some(k) = cut else {
            return Err(format!("unknown name `{text}`"));
        };
        let (name, id) = (&text[..k], self.names[&text[..k]]);
        self.i = start + k;
        let (msb, lsb) = net_bounds(self.module, id)?;
        let (mut hi, mut lo) = (i64::from(msb), i64::from(lsb));
        if self.eat("[") {
            hi = self.index()?;
            lo = if self.eat(":") { self.index()? } else { hi };
            self.expect("]")?;
            if self.at("[") {
                return Err(format!("memory index on `{name}`"));
            }
        }
        let offset = |idx: i64| -> Result<u32, String> {
            if idx < msb.min(lsb).into() || idx > msb.max(lsb).into() {
                return Err(format!("index {idx} outside `{name}[{msb}:{lsb}]`"));
            }
            Ok(idx.abs_diff(lsb.into()) as u32)
        };
        let (a, b) = (offset(lo)?, offset(hi)?);
        let bits = (0..=a.abs_diff(b)).map(|k| BitSrc::Net(id, if a <= b { a + k } else { a - k }));
        Ok(VExpr::Bits(bits.collect()))
    }

    fn index(&mut self) -> Result<i64, String> {
        self.peek();
        let start = self.i;
        self.eat("-");
        self.take(|c| c.is_ascii_digit());
        let text = String::from_utf8_lossy(&self.s[start..self.i]);
        text.parse().map_err(|_| {
            let rest = String::from_utf8_lossy(&self.s[start..]);
            format!("variable or memory index `[{rest}`")
        })
    }

    /// `12`, `4'b10xz`, `8'hff`, `'d3`: LSB-first bits, unsized as 32.
    fn number(&mut self) -> Result<Vec<BitSrc>, String> {
        let size = self.take(|c| c.is_ascii_digit() || c == b'_');
        let size = size.replace('_', "");
        if self.s.get(self.i) != Some(&b'\'') {
            let v: u64 = size.parse().map_err(|_| format!("bad number `{size}`"))?;
            let bits = (0..32).map(|i| BitSrc::K(Bit4::from_bool(v >> i & 1 == 1)));
            return Ok(bits.collect());
        }
        self.i += 1;
        if matches!(self.s.get(self.i), Some(b's' | b'S')) {
            self.i += 1;
        }
        let base = self.s.get(self.i).map(u8::to_ascii_lowercase);
        self.i += 1;
        self.peek();
        let text = self.take(|c| c.is_ascii_hexdigit() || b"xXzZ?_".contains(&c));
        let text = text.replace('_', "");
        let per = match base {
            Some(b'b') => 1,
            Some(b'o') => 3,
            Some(b'h') => 4,
            Some(b'd') => 0,
            _ => return Err("bad number base".into()),
        };
        let mut bits: Vec<Bit4> = Vec::new();
        if per == 0 {
            let known = text.bytes().all(|c| c.is_ascii_digit());
            let v = known.then(|| text.parse::<u128>().unwrap_or(0));
            bits = (0..128)
                .map(|i| v.map_or(Bit4::X, |v| Bit4::from_bool(v >> i & 1 == 1)))
                .collect();
        } else {
            for c in text.chars().rev() {
                for i in 0..per {
                    bits.push(match c.to_digit(16) {
                        Some(d) if d < 1 << per => Bit4::from_bool(d >> i & 1 == 1),
                        _ => Bit4::from_char(c).ok_or_else(|| format!("bad digit `{c}`"))?,
                    });
                }
            }
        }
        let width: usize = match size.as_str() {
            "" => 32,
            s => s.parse().map_err(|_| "bad size")?,
        };
        let fill = match bits.last() {
            Some(b @ (Bit4::X | Bit4::Z)) if per != 0 => *b,
            _ => Bit4::Zero,
        };
        bits.resize(width.max(bits.len()), fill);
        bits.truncate(width);
        Ok(bits.into_iter().map(BitSrc::K).collect())
    }
}

/// The value of a constant expression, for replication counts.
fn const_value(e: &VExpr) -> Option<u32> {
    let bits = plain_bits(e)?;
    bits.iter().rev().try_fold(0u32, |acc, b| match b {
        BitSrc::K(Bit4::Zero) => Some(acc << 1),
        BitSrc::K(Bit4::One) => Some(acc << 1 | 1),
        _ => None,
    })
}
