//! Streaming VCD writer: the inverse of [`super::parse_vcd`] for any
//! [`VcdData`] it could have produced.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::io;

use smol_str::SmolStr;

use super::{LogicVal, VcdData};

/// [`write_vcd`] into a string.
pub fn export_vcd(data: &VcdData) -> String {
    let mut out = Vec::new();
    write_vcd(data, &mut out).expect("writing to memory cannot fail");
    String::from_utf8(out).expect("the VCD writer emits UTF-8")
}

/// Streams `data` as an IEEE 1364-2005 VCD that [`super::parse_vcd`] reads
/// back equal.
///
/// Expects what the parser produces: each series' `changes` strictly
/// ascending in time, values as wide as their series (a scalar or the
/// zero-width `b0` aside), and every `VcdSignal::series` a valid index.
/// Each series gets the code of its index, so aliases share it, and the
/// signals are declared in order, opening and closing only the scopes that
/// differ from the previous signal's. The body merges the series' changes
/// with `timestamps` lazily (`O(E log S)`), writing every time once.
pub fn write_vcd(data: &VcdData, mut w: impl io::Write) -> io::Result<()> {
    w.write_all(b"$version sililand $end\n")?;
    if (data.timescale_num, data.timescale_unit.as_str()) != (1, "") {
        writeln!(
            w,
            "$timescale {}{} $end",
            data.timescale_num, data.timescale_unit
        )?;
    }
    let mut line = String::new();
    let mut scope: &[SmolStr] = &[];
    for sig in &data.signals {
        let common = (scope.iter().zip(&sig.scope))
            .take_while(|(a, b)| a == b)
            .count();
        for _ in common..scope.len() {
            w.write_all(b"$upscope $end\n")?;
        }
        for s in &sig.scope[common..] {
            writeln!(w, "$scope module {s} $end")?;
        }
        scope = &sig.scope;
        line.clear();
        push_code(&mut line, sig.series.index());
        write!(w, "$var wire {} {line} {}", sig.width, sig.name)?;
        if let Some(r) = &sig.bit_range {
            write!(w, " {r}")?;
        }
        w.write_all(b" $end\n")?;
    }
    for _ in 0..scope.len() {
        w.write_all(b"$upscope $end\n")?;
    }
    w.write_all(b"$enddefinitions $end\n")?;

    let mut next: BinaryHeap<Reverse<(u64, usize, usize)>> = (data.series.iter().enumerate())
        .filter_map(|(s, series)| Some(Reverse((series.changes.first()?.0, s, 0))))
        .collect();
    let mut times = data.timestamps.iter().copied().peekable();
    loop {
        let change = next.peek().map(|Reverse((t, ..))| *t);
        let Some(t) = times.peek().copied().into_iter().chain(change).min() else {
            return Ok(());
        };
        writeln!(w, "#{t}")?;
        while times.next_if_eq(&t).is_some() {}
        while let Some(&Reverse((at, s, i))) = next.peek()
            && at == t
        {
            next.pop();
            let changes = &data.series[s].changes;
            if let Some(&(after, _)) = changes.get(i + 1) {
                next.push(Reverse((after, s, i + 1)));
            }
            line.clear();
            push_value(&mut line, &changes[i].1);
            push_code(&mut line, s);
            line.push('\n');
            w.write_all(line.as_bytes())?;
        }
    }
}

/// `val` by its own width: `b0 ` for zero bits, a bare scalar for one,
/// else `b<bits> `; the code follows.
fn push_value(line: &mut String, val: &LogicVal) {
    match val.width() {
        0 => line.push_str("b0 "),
        1 => line.push(val.bit_char(0)),
        w => {
            line.push('b');
            line.extend((0..w).rev().map(|b| val.bit_char(b)));
            line.push(' ');
        }
    }
}

/// Series `n` as a bijective base-94 code over `!`..=`~`: `0` is `!`,
/// `93` is `~`, `94` is `!!`.
fn push_code(line: &mut String, mut n: usize) {
    let mut code = [0u8; 10];
    let mut at = code.len();
    loop {
        at -= 1;
        code[at] = b'!' + (n % 94) as u8;
        n /= 94;
        if n == 0 {
            break;
        }
        n -= 1;
    }
    line.extend(code[at..].iter().map(|&b| char::from(b)));
}
