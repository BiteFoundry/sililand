//! Hierarchical name helpers shared by the DEF, SPEF, power and STA readers:
//! bus-bit stripping, unescaped divider cuts and DEF/Verilog escape removal.

use std::borrow::Cow;

/// Drops one trailing numeric bus index (`name[0]` -> `name`) using `(open, close)`.
pub fn strip_bus_bit(name: &str, (open, close): (char, char)) -> Option<&str> {
    let (base, bit) = name.strip_suffix(close)?.rsplit_once(open)?;
    if bit.is_empty() || !bit.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(base)
}

/// Byte offsets of the dividers in `name` that no backslash escapes.
pub fn cuts(name: &str, divider: char) -> impl Iterator<Item = usize> + '_ {
    let mut escaped = false;
    name.char_indices().filter_map(move |(i, c)| {
        let cut = c == divider && !escaped;
        escaped = c == '\\' && !escaped;
        cut.then_some(i)
    })
}

/// DEF name with each `\c` escape read once as `c`, so `\\` stays one `\`
/// (`u_dec\/x` is `u_dec/x`, `y\[0\]` is `y[0]`).
pub fn unescape_def(s: &str) -> Cow<'_, str> {
    if !s.contains('\\') {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        out.extend(if c == '\\' { chars.next() } else { Some(c) });
    }
    Cow::Owned(out)
}

/// Name with DEF/Verilog escapes removed (`\\u_alu`, `alu_result\\[0\\]`).
pub fn plain(name: &str) -> Cow<'_, str> {
    let trimmed = name.trim();
    if trimmed.contains('\\') {
        Cow::Owned(trimmed.replace('\\', ""))
    } else {
        Cow::Borrowed(trimmed)
    }
}

/// `name` split at the dividers no backslash escapes, each segment unescaped
/// once, joined with `/`.
pub fn hier_name(name: &str, divider: char) -> String {
    let name = name.trim();
    let mut out = String::with_capacity(name.len());
    let mut start = 0;
    for cut in cuts(name, divider).chain([name.len()]) {
        if start > 0 {
            out.push('/');
        }
        out.push_str(&unescape_def(&name[start..cut]));
        start = cut + divider.len_utf8();
    }
    out
}

/// [`plain`] into `buf`: borrowed from `name` when it has no `\`.
pub fn plain_into<'a>(name: &'a str, buf: &'a mut String) -> &'a str {
    let trimmed = name.trim();
    if !trimmed.contains('\\') {
        return trimmed;
    }
    buf.clear();
    buf.extend(trimmed.split('\\'));
    buf
}

/// [`hier_name`] into `buf`: borrowed from `name` when it has no `\` and
/// `divider` is `/`.
pub fn hier_name_into<'a>(name: &'a str, divider: char, buf: &'a mut String) -> &'a str {
    let name = name.trim();
    if divider == '/' && !name.contains('\\') {
        return name;
    }
    buf.clear();
    let mut start = 0;
    for cut in cuts(name, divider).chain([name.len()]) {
        if start > 0 {
            buf.push('/');
        }
        buf.push_str(&unescape_def(&name[start..cut]));
        start = cut + divider.len_utf8();
    }
    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn into_variants_match_the_owned_ones_and_borrow_plain_names() {
        let names = [
            "u_alu/U5",
            "  u_alu/U5 ",
            r"\u_alu",
            r"alu_result\[0\]",
            r"u_dec\/x/Y",
            r"a\\b/c",
            "/lead",
            "",
            "a.b.c",
            r"a\.b.c",
        ];
        let mut buf = String::new();
        for name in names {
            assert_eq!(plain_into(name, &mut buf), plain(name), "{name}");
            for d in ['/', '.'] {
                assert_eq!(
                    hier_name_into(name, d, &mut buf),
                    hier_name(name, d),
                    "{name} {d}"
                );
            }
        }
        let name = " u_alu/U5 ";
        assert!(std::ptr::eq(plain_into(name, &mut buf), name.trim()));
        assert!(std::ptr::eq(
            hier_name_into(name, '/', &mut buf),
            name.trim()
        ));
    }
}
