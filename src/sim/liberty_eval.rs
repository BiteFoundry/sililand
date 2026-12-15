//! 4-state values and the small op programs every simulated cell compiles to,
//! with Liberty `function` expressions compiled from the same parse tree the
//! `GateKind` classifier reads ([`crate::liberty::parse_lib_expr`]).

use std::collections::HashMap;

use crate::liberty::{LibExpr, parse_lib_expr};

/// A 4-state logic value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Bit4 {
    #[default]
    Zero,
    One,
    X,
    Z,
}

impl Bit4 {
    pub fn from_bool(b: bool) -> Self {
        if b { Bit4::One } else { Bit4::Zero }
    }

    /// `0`, `1`, `x`/`X`, `z`/`Z`/`?`.
    pub fn from_char(c: char) -> Option<Self> {
        Some(match c {
            '0' => Bit4::Zero,
            '1' => Bit4::One,
            'x' | 'X' => Bit4::X,
            'z' | 'Z' | '?' => Bit4::Z,
            _ => return None,
        })
    }

    pub fn to_char(self) -> char {
        char::from(b"01xz"[self as usize])
    }

    pub fn is_known(self) -> bool {
        matches!(self, Bit4::Zero | Bit4::One)
    }

    /// `Z` read by logic is `X`.
    pub(crate) fn logic(self) -> Self {
        if self == Bit4::Z { Bit4::X } else { self }
    }

    #[allow(clippy::should_implement_trait)]
    pub fn not(self) -> Self {
        self.xor(Bit4::One)
    }

    /// `0` dominates: `0 & X == 0`.
    pub fn and(self, o: Self) -> Self {
        match (self.logic(), o.logic()) {
            (Bit4::Zero, _) | (_, Bit4::Zero) => Bit4::Zero,
            (Bit4::One, Bit4::One) => Bit4::One,
            _ => Bit4::X,
        }
    }

    /// `1` dominates: `1 | X == 1` (De Morgan of [`Bit4::and`]).
    pub fn or(self, o: Self) -> Self {
        self.not().and(o.not()).not()
    }

    pub fn xor(self, o: Self) -> Self {
        if self.is_known() && o.is_known() {
            Bit4::from_bool(self != o)
        } else {
            Bit4::X
        }
    }

    /// `s ? b : a`; an unknown select keeps a bit both sides agree on.
    pub fn mux(s: Self, a: Self, b: Self) -> Self {
        match s.logic() {
            Bit4::Zero => a,
            Bit4::One => b,
            _ if a == b && a.is_known() => a,
            _ => Bit4::X,
        }
    }

    /// Wired resolution of two drivers: `Z` yields, equal values hold,
    /// anything else is `X`.
    pub fn resolve(self, o: Self) -> Self {
        match (self, o) {
            (Bit4::Z, v) | (v, Bit4::Z) => v,
            (a, b) if a == b => a,
            _ => Bit4::X,
        }
    }
}

/// One step of a cell program; operands index earlier steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Op {
    /// The cell's `n`th input, passed through (`Z` stays `Z`).
    In(u32),
    /// The cell's `n`th state variable.
    St(u32),
    K(Bit4),
    /// Gate-style buffer: `Z` in is `X` out.
    Buf(u32),
    Not(u32),
    And(u32, u32),
    Or(u32, u32),
    Xor(u32, u32),
    /// `(s, a, b)`: `s ? b : a`.
    Mux(u32, u32, u32),
}

/// Evaluates `ops` into `out` (same length) from the cell's inputs and state.
pub(crate) fn eval_ops(ops: &[Op], ins: &[Bit4], st: &[Bit4], out: &mut Vec<Bit4>) {
    out.clear();
    for op in ops {
        let at = |i: &u32| out[*i as usize];
        let v = match op {
            Op::In(i) => ins.get(*i as usize).copied().unwrap_or(Bit4::Z),
            Op::St(i) => st[*i as usize],
            Op::K(v) => *v,
            Op::Buf(a) => at(a).logic(),
            Op::Not(a) => at(a).not(),
            Op::And(a, b) => at(a).and(at(b)),
            Op::Or(a, b) => at(a).or(at(b)),
            Op::Xor(a, b) => at(a).xor(at(b)),
            Op::Mux(s, a, b) => Bit4::mux(at(s), at(a), at(b)),
        };
        out.push(v);
    }
}

/// Appends `op` to `ops` and returns its index.
pub(crate) fn push(ops: &mut Vec<Op>, op: Op) -> u32 {
    ops.push(op);
    ops.len() as u32 - 1
}

/// The gate `kind` (`and`, `nand`, `or`, `nor`, `xor`, `xnor`, `buf`,
/// `not`) over `ins`; one input to anything but `not` is buffered.
pub(crate) fn gate(ops: &mut Vec<Op>, kind: &str, ins: &[u32]) -> u32 {
    let op: fn(u32, u32) -> Op = match kind {
        "and" | "nand" => Op::And,
        "xor" | "xnor" => Op::Xor,
        _ => Op::Or,
    };
    let rest = ins[1..].iter();
    let mut acc = rest.fold(ins[0], |acc, &x| push(ops, op(acc, x)));
    if ins.len() == 1 && kind != "not" {
        acc = push(ops, Op::Buf(acc));
    }
    let inv = kind.starts_with('n') || kind == "xnor";
    if inv { push(ops, Op::Not(acc)) } else { acc }
}

/// Compiles the Liberty boolean `function` `src` into `ops`. Names resolve
/// through `vars` (pin inputs and state variables); unknown names read `X`.
/// `None` on a syntax error.
pub(crate) fn compile_function(
    src: &str,
    vars: &HashMap<&str, Op>,
    ops: &mut Vec<Op>,
) -> Option<u32> {
    fn go(e: &LibExpr, vars: &HashMap<&str, Op>, ops: &mut Vec<Op>) -> u32 {
        let op = match e {
            LibExpr::Const(b) => Op::K(Bit4::from_bool(*b)),
            LibExpr::Var(name) => vars.get(name.as_str()).copied().unwrap_or(Op::K(Bit4::X)),
            LibExpr::Not(a) => Op::Not(go(a, vars, ops)),
            LibExpr::And(a, b) => Op::And(go(a, vars, ops), go(b, vars, ops)),
            LibExpr::Or(a, b) => Op::Or(go(a, vars, ops), go(b, vars, ops)),
            LibExpr::Xor(a, b) => Op::Xor(go(a, vars, ops), go(b, vars, ops)),
        };
        push(ops, op)
    }
    Some(go(&parse_lib_expr(src)?, vars, ops))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(src: &str, names: &[&str], vals: &[Bit4]) -> Bit4 {
        let vars = names
            .iter()
            .enumerate()
            .map(|(i, n)| (*n, Op::In(i as u32)))
            .collect();
        let mut ops = Vec::new();
        let r = compile_function(src, &vars, &mut ops).unwrap();
        let mut out = Vec::new();
        eval_ops(&ops, vals, &[], &mut out);
        out[r as usize]
    }

    #[test]
    fn precedence_matches_truth_table_parser() {
        use Bit4::*;
        // `^` binds tighter than `&`: A & (B ^ C).
        assert_eq!(
            eval("A & B ^ C", &["A", "B", "C"], &[Zero, Zero, One]),
            Zero
        );
        assert_eq!(eval("A & B ^ C", &["A", "B", "C"], &[One, One, One]), Zero);
        assert_eq!(eval("A B + C", &["A", "B", "C"], &[One, Zero, One]), One);
        assert_eq!(eval("!A'", &["A"], &[One]), One);
        assert_eq!(eval("A(B+C)", &["A", "B", "C"], &[One, Zero, One]), One);
        assert_eq!(eval("0 & Q", &["A"], &[One]), Zero);
        assert_eq!(eval("A", &["A"], &[Z]), Z);
        assert_eq!(eval("!A", &["A"], &[Z]), X);
    }

    #[test]
    fn controlling_values_and_wide_arity() {
        use Bit4::*;
        assert_eq!(Zero.and(X), Zero);
        assert_eq!(Z.and(Zero), Zero);
        assert_eq!(One.or(Z), One);
        assert_eq!(X.xor(One), X);
        assert_eq!(Bit4::mux(X, One, One), One);
        assert_eq!(Bit4::mux(X, One, Zero), X);
        let names: Vec<String> = (0..70).map(|i| format!("I{i}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let src = refs.join(" & ");
        let mut vals = vec![One; 70];
        assert_eq!(eval(&src, &refs, &vals), One);
        vals[69] = Zero;
        assert_eq!(eval(&src, &refs, &vals), Zero);
    }
}
