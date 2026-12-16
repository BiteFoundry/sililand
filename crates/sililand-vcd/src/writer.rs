//! Streaming VCD writer: the inverse of [`super::parse_vcd`] for any
//! [`VcdData`] it could have produced.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::io;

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
/// Expects values as wide as their series (a scalar or the zero-width `b0`
/// aside). Each series gets the code of its index, so aliases share it, and
/// the signals are declared in order, opening and closing only the scopes
/// that differ from the previous signal's. The body walks the timestamps,
/// writing every time once with the changes at it, merged lazily
/// (`O(E log S)`).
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
    // The open scopes and the next signal's, outermost first.
    let (mut open, mut path) = (Vec::new(), Vec::new());
    for sig in &data.signals {
        path.clear();
        let mut at = sig.scope();
        while let Some(parent) = data.scope_parent(at) {
            path.push(at);
            at = parent;
        }
        path.reverse();
        let common = (open.iter().zip(&path)).take_while(|(a, b)| a == b).count();
        for _ in common..open.len() {
            w.write_all(b"$upscope $end\n")?;
        }
        for &s in &path[common..] {
            writeln!(w, "$scope module {} $end", data.scope_name(s))?;
        }
        std::mem::swap(&mut open, &mut path);
        line.clear();
        push_code(&mut line, sig.series.index());
        write!(w, "$var wire {} {line} {}", sig.width, sig.name)?;
        if let Some(r) = &sig.bit_range {
            write!(w, " {r}")?;
        }
        w.write_all(b" $end\n")?;
    }
    for _ in 0..open.len() {
        w.write_all(b"$upscope $end\n")?;
    }
    w.write_all(b"$enddefinitions $end\n")?;

    // `(time index, series, record)` of each series' next record.
    let mut next: BinaryHeap<Reverse<(usize, usize, usize)>> = (data.series.iter().enumerate())
        .filter(|(_, series)| series.len() > 0)
        .map(|(s, series)| Reverse((series.keys.time(0), s, 0)))
        .collect();
    for (t_idx, t) in data.timestamps.iter().enumerate() {
        writeln!(w, "#{t}")?;
        while let Some(&Reverse((at, s, i))) = next.peek()
            && at == t_idx
        {
            next.pop();
            let series = &data.series[s];
            if i + 1 < series.len() {
                next.push(Reverse((series.keys.time(i + 1), s, i + 1)));
            }
            line.clear();
            push_value(&mut line, &series.value(i));
            push_code(&mut line, s);
            line.push('\n');
            w.write_all(line.as_bytes())?;
        }
    }
    Ok(())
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
