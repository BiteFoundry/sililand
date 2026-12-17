//! Static SDC (Synopsys Design Constraints) 6-command parser.

use std::collections::HashMap;
use std::io::BufRead;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use foldhash::fast::RandomState;
use smol_str::SmolStr;

use sililand_core::io::open_buf_tracked;
use sililand_core::ir::PortDir;

use super::timing::time_unit_scale_ns;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SdcTarget {
    Port(SmolStr),
    Pin(SmolStr),
    Net(SmolStr),
    Cell(SmolStr),
    Clock(SmolStr),
    AllInputs,
    AllOutputs,
    Bare(SmolStr),
}

impl SdcTarget {
    pub fn name(&self) -> Option<&str> {
        match self {
            SdcTarget::Port(s)
            | SdcTarget::Pin(s)
            | SdcTarget::Net(s)
            | SdcTarget::Cell(s)
            | SdcTarget::Clock(s)
            | SdcTarget::Bare(s) => Some(s.as_str()),
            SdcTarget::AllInputs | SdcTarget::AllOutputs => None,
        }
    }

    pub fn matches_port(&self, port: &str, dir: Option<PortDir>) -> bool {
        match self {
            SdcTarget::Port(s) | SdcTarget::Bare(s) => target_name_matches(s, port),
            SdcTarget::AllInputs => matches!(dir, Some(PortDir::Input | PortDir::InOut)),
            SdcTarget::AllOutputs => matches!(dir, Some(PortDir::Output | PortDir::InOut)),
            _ => false,
        }
    }

    pub fn matches_name(&self, name: &str) -> bool {
        match self {
            SdcTarget::AllInputs | SdcTarget::AllOutputs => false,
            _ => self.name().is_some_and(|s| target_name_matches(s, name)),
        }
    }
}

fn target_name_matches(target: &str, candidate: &str) -> bool {
    if target == candidate {
        return true;
    }
    if let Some((base, _)) = target.split_once('[')
        && base == candidate
    {
        return true;
    }
    if let Some((inst, _)) = target.rsplit_once('/')
        && inst == candidate
    {
        return true;
    }
    false
}

#[derive(Debug, Clone)]
pub struct ClockDef {
    pub name: SmolStr,
    pub period_ns: f64,
    pub waveform: Option<(f64, f64)>,
    pub targets: Vec<SdcTarget>,
    /// 1-based line where the command starts; 0 when unknown.
    pub line: u32,
}

eq_ignoring!(ClockDef { name, period_ns, waveform, targets } ignoring { line });

#[derive(Debug, Clone)]
pub struct GeneratedClockDef {
    pub name: SmolStr,
    pub master_clock: Option<SmolStr>,
    pub source: Vec<SdcTarget>,
    pub targets: Vec<SdcTarget>,
    pub divide_by: Option<f64>,
    pub multiply_by: Option<f64>,
    pub derived_period_ns: Option<f64>,
    /// 1-based line where the command starts; 0 when unknown.
    pub line: u32,
}

eq_ignoring!(GeneratedClockDef {
    name, master_clock, source, targets, divide_by, multiply_by, derived_period_ns
} ignoring { line });

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IoDelayKind {
    Input,
    Output,
}

#[derive(Debug, Clone)]
pub struct IoDelay {
    pub kind: IoDelayKind,
    pub clock: SmolStr,
    pub delay_ns: f64,
    pub is_min: bool,
    pub is_max: bool,
    pub targets: Vec<SdcTarget>,
    /// 1-based line where the command starts; 0 when unknown.
    pub line: u32,
}

eq_ignoring!(IoDelay { kind, clock, delay_ns, is_min, is_max, targets } ignoring { line });

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<IoDelay>() == 64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TimingExceptionKind {
    FalsePath,
    MulticyclePath {
        cycles: u32,
        is_setup: bool,
        is_hold: bool,
    },
}

#[derive(Debug, Clone)]
pub struct TimingException {
    pub kind: TimingExceptionKind,
    pub from: Vec<SdcTarget>,
    pub through: Vec<SdcTarget>,
    pub to: Vec<SdcTarget>,
    /// 1-based line where the command starts; 0 when unknown.
    pub line: u32,
}

eq_ignoring!(TimingException { kind, from, through, to } ignoring { line });

#[derive(Debug, Clone, Default)]
pub struct SdcConstraints {
    pub source: SmolStr,
    /// The file `load_sdc` read; `None` for a parsed string.
    pub source_path: Option<Arc<Path>>,
    pub clocks: Vec<ClockDef>,
    pub generated_clocks: Vec<GeneratedClockDef>,
    pub io_delays: Vec<IoDelay>,
    pub exceptions: Vec<TimingException>,
    pub ignored_commands: usize,
    /// The last `set_units -time` read; times are in ns either way.
    pub time_unit: Option<SmolStr>,
}

eq_ignoring!(SdcConstraints {
    source, clocks, generated_clocks, io_delays, exceptions, ignored_commands, time_unit
} ignoring { source_path });

impl SdcConstraints {
    pub fn is_empty(&self) -> bool {
        self.clocks.is_empty()
            && self.generated_clocks.is_empty()
            && self.io_delays.is_empty()
            && self.exceptions.is_empty()
    }

    /// True when there is at least one clock or I/O delay to draw on `CLOCK_TREE`.
    pub fn has_clock_overlay(&self) -> bool {
        !self.clocks.is_empty() || !self.generated_clocks.is_empty() || !self.io_delays.is_empty()
    }

    pub fn clocks_for_port(&self, port: &str) -> Vec<&ClockDef> {
        self.clocks
            .iter()
            .filter(|c| c.targets.iter().any(|t| t.matches_port(port, None)))
            .collect()
    }

    pub fn io_delays_for_port(&self, port: &str, dir: PortDir) -> Vec<&IoDelay> {
        self.io_delays
            .iter()
            .filter(|d| d.targets.iter().any(|t| t.matches_port(port, Some(dir))))
            .collect()
    }

    pub fn exceptions_for(&self, name: &str) -> Vec<&TimingException> {
        self.exceptions
            .iter()
            .filter(|e| {
                e.from
                    .iter()
                    .chain(&e.through)
                    .chain(&e.to)
                    .any(|t| t.matches_name(name))
            })
            .collect()
    }
}

/// Name lookups over one [`SdcConstraints`], answering as its
/// `clocks_for_port`, `io_delays_for_port` and `exceptions_for` do (bus base,
/// instance of a pin, `all_inputs`/`all_outputs` by port direction), in
/// constraint order without repeats. It keeps positions, so it answers only
/// for the constraints it was built from, unchanged.
#[derive(Debug, Clone, Default)]
pub struct SdcIndex {
    clocks: Names,
    io_delays: Names,
    all_inputs: Vec<usize>,
    all_outputs: Vec<usize>,
    exceptions: Names,
}

/// Positions per name a target matches, each list ascending.
type Names = HashMap<SmolStr, Vec<usize>, RandomState>;

impl SdcIndex {
    pub fn new(sdc: &SdcConstraints) -> Self {
        let mut ix = Self::default();
        for (i, c) in sdc.clocks.iter().enumerate() {
            for t in &c.targets {
                if let SdcTarget::Port(s) | SdcTarget::Bare(s) = t {
                    index_name(&mut ix.clocks, s, i);
                }
            }
        }
        for (i, d) in sdc.io_delays.iter().enumerate() {
            for t in &d.targets {
                match t {
                    SdcTarget::Port(s) | SdcTarget::Bare(s) => index_name(&mut ix.io_delays, s, i),
                    SdcTarget::AllInputs => ix.all_inputs.push(i),
                    SdcTarget::AllOutputs => ix.all_outputs.push(i),
                    _ => {}
                }
            }
        }
        ix.all_inputs.dedup();
        ix.all_outputs.dedup();
        for (i, e) in sdc.exceptions.iter().enumerate() {
            for name in e
                .from
                .iter()
                .chain(&e.through)
                .chain(&e.to)
                .filter_map(SdcTarget::name)
            {
                index_name(&mut ix.exceptions, name, i);
            }
        }
        ix
    }

    /// [`SdcConstraints::clocks_for_port`] of the constraints this was built from.
    pub fn clocks_for_port<'s>(&self, sdc: &'s SdcConstraints, port: &str) -> Vec<&'s ClockDef> {
        pick(&sdc.clocks, named(&self.clocks, port))
    }

    /// [`SdcConstraints::io_delays_for_port`] of the constraints this was built from.
    pub fn io_delays_for_port<'s>(
        &self,
        sdc: &'s SdcConstraints,
        port: &str,
        dir: PortDir,
    ) -> Vec<&'s IoDelay> {
        let ins = matches!(dir, PortDir::Input | PortDir::InOut).then_some(&self.all_inputs);
        let outs = matches!(dir, PortDir::Output | PortDir::InOut).then_some(&self.all_outputs);
        let mut at: Vec<usize> = (named(&self.io_delays, port).iter())
            .chain(ins.into_iter().flatten())
            .chain(outs.into_iter().flatten())
            .copied()
            .collect();
        at.sort_unstable();
        at.dedup();
        pick(&sdc.io_delays, &at)
    }

    /// [`SdcConstraints::exceptions_for`] of the constraints this was built from.
    pub fn exceptions_for<'s>(
        &self,
        sdc: &'s SdcConstraints,
        name: &str,
    ) -> Vec<&'s TimingException> {
        pick(&sdc.exceptions, named(&self.exceptions, name))
    }
}

/// Files item `i` under every name target `target` matches (see `target_name_matches`).
fn index_name(names: &mut Names, target: &str, i: usize) {
    let base = target.split_once('[').map(|(b, _)| b);
    let inst = target.rsplit_once('/').map(|(p, _)| p);
    for key in [Some(target), base, inst].into_iter().flatten() {
        let at = names.entry(key.into()).or_default();
        if at.last() != Some(&i) {
            at.push(i);
        }
    }
}

fn named<'a>(names: &'a Names, name: &str) -> &'a [usize] {
    names.get(name).map_or(&[], Vec::as_slice)
}

fn pick<'s, T>(items: &'s [T], at: &[usize]) -> Vec<&'s T> {
    at.iter().filter_map(|&i| items.get(i)).collect()
}

/// Parses static SDC constraints (6 supported commands, and `set_units -time`).
///
/// `\` continuations are folded, then top-level commands are split at `;` and
/// unquoted newlines. Any other command (`if`, `foreach`, `proc`, `set`,
/// `source`, ...), including its whole braced body, and any supported command
/// that needs Tcl evaluation (`$var`, `[expr ...]`) counts once in
/// `ignored_commands`. `-min`/`-max` given alone narrow an I/O delay, neither
/// means both; a multicycle path without `-hold` is a setup multiplier.
/// Times are scaled to ns by the `set_units -time` before them.
pub fn parse_sdc(src: &str, name: &str) -> Result<SdcConstraints> {
    read_sdc(src.as_bytes(), name)
}

/// [`parse_sdc`] a line at a time: only the text of a supported command is
/// kept, from its first character to its end.
fn read_sdc(mut r: impl BufRead, name: &str) -> Result<SdcConstraints> {
    let mut sdc = SdcConstraints {
        source: name.into(),
        ..SdcConstraints::default()
    };
    let (mut cmds, mut line) = (Commands::default(), String::new());
    loop {
        line.clear();
        if (r.read_line(&mut line)).with_context(|| format!("cannot read SDC file {name}"))? == 0 {
            break;
        }
        cmds.line = cmds.line.saturating_add(1);
        // A `\` before the line end is folded into a blank before any escape is read.
        let folded = (line.strip_suffix("\\\r\n")).or_else(|| line.strip_suffix("\\\n"));
        for c in folded.unwrap_or(&line).chars() {
            cmds.push(c, &mut sdc);
        }
        if folded.is_some() {
            cmds.push(' ', &mut sdc);
        }
    }
    cmds.end(&mut sdc);
    if sdc.is_empty() && (sdc.ignored_commands > 0 || sdc.time_unit.is_some()) {
        bail!("{name}: no supported SDC constraints found");
    }
    Ok(sdc)
}

/// The commands `command` reads; any other is only counted.
const SUPPORTED: [&str; 7] = [
    "set_units",
    "create_clock",
    "create_generated_clock",
    "set_input_delay",
    "set_output_delay",
    "set_false_path",
    "set_multicycle_path",
];

/// Commands split from the text a character at a time at `;` and newlines
/// outside quotes, braces and brackets; a `#` at a command start comments
/// out the rest of its line.
#[derive(Default)]
struct Commands {
    /// The command so far from its first non-blank character; once its first
    /// word names no supported command, nothing more.
    text: String,
    /// A non-blank character was seen in this command.
    seen: bool,
    /// The first word has ended.
    named: bool,
    /// The first word names no supported command.
    skip: bool,
    depth: usize,
    quoted: bool,
    escaped: bool,
    comment: bool,
    /// 1-based line being read, and the one this command starts on.
    line: u32,
    start: u32,
}

impl Commands {
    fn push(&mut self, c: char, sdc: &mut SdcConstraints) {
        if self.comment {
            self.comment = c != '\n';
            return;
        }
        let top = !self.escaped && !self.quoted && self.depth == 0;
        match c {
            _ if self.escaped => self.escaped = false,
            '\\' => self.escaped = true,
            '"' if self.depth == 0 => self.quoted = !self.quoted,
            _ if self.quoted => {}
            '{' | '[' => self.depth += 1,
            '}' | ']' => self.depth = self.depth.saturating_sub(1),
            '#' if self.depth == 0 && !self.seen => {
                self.comment = true;
                return;
            }
            ';' | '\n' if self.depth == 0 => return self.end(sdc),
            _ => {}
        }
        if !self.seen {
            if c.is_whitespace() {
                return;
            }
            (self.seen, self.start) = (true, self.line);
        } else if !self.named && top && c.is_whitespace() {
            self.named = true;
            self.skip = !SUPPORTED.contains(&unwrap_word(self.text.trim_end()));
            if self.skip {
                self.text.clear();
            }
        }
        if !self.skip {
            self.text.push(c);
        }
    }

    /// Ends the current command, counting it when it is not read.
    fn end(&mut self, sdc: &mut SdcConstraints) {
        if self.seen && (self.skip || command(sdc, &words(&self.text), self.start).is_none()) {
            sdc.ignored_commands += 1;
        }
        self.text.clear();
        (self.seen, self.named, self.skip) = (false, false, false);
    }
}

/// Options whose value is the next word; any other `-word` is a flag.
const VALUED: &[&str] = &[
    "name",
    "period",
    "waveform",
    "source",
    "master_clock",
    "divide_by",
    "multiply_by",
    "clock",
    "from",
    "through",
    "to",
    "edges",
    "edge_shift",
    "duty_cycle",
    "reference_pin",
    "comment",
    "time",
];

/// Adds one supported command, starting on `line`, to `sdc`; `None` when
/// it is not one.
fn command(sdc: &mut SdcConstraints, cmd_words: &[&str], line: u32) -> Option<()> {
    let (&cmd, rest) = cmd_words.split_first()?;
    if rest.iter().any(|w| w.contains('$')) {
        return None;
    }
    let (mut opts, mut flags, mut args) = (Vec::new(), Vec::new(), Vec::new());
    let mut it = rest.iter().copied();
    while let Some(w) = it.next() {
        // `-0.05` is a value, `-min` an option; `-rise_from` reads as `-from`.
        match w
            .strip_prefix('-')
            .filter(|o| o.starts_with(|c: char| c.is_ascii_alphabetic()))
        {
            None => args.push(w),
            Some(o) => {
                let key = o
                    .strip_prefix("rise_")
                    .or_else(|| o.strip_prefix("fall_"))
                    .unwrap_or(o);
                if VALUED.contains(&key) {
                    opts.push((key, it.next()?));
                } else {
                    flags.push(key);
                }
            }
        }
    }
    let opt = |k: &str| opts.iter().find(|(o, _)| *o == k).map(|&(_, v)| v);
    let num = |k: &str| opt(k).and_then(|v| v.parse::<f64>().ok());
    let ns = (sdc.time_unit.as_deref()).map_or(1.0, |u| time_unit_scale_ns(u).unwrap_or(1.0));
    let flag = |k: &str| flags.contains(&k);
    let list = |k: &str| -> Vec<SdcTarget> {
        opts.iter()
            .filter(|(o, _)| *o == k)
            .flat_map(|&(_, v)| targets(v))
            .collect()
    };
    let objects = |ws: &[&str]| -> Vec<SdcTarget> { ws.iter().flat_map(|w| targets(w)).collect() };
    let name_or_first = |targets: &[SdcTarget]| {
        opt("name")
            .map(SmolStr::from)
            .or_else(|| targets.iter().find_map(SdcTarget::name).map(SmolStr::from))
    };
    match cmd {
        // Only a time unit counts; any other is read as not supported.
        "set_units" => {
            let unit = opt("time")?;
            time_unit_scale_ns(unit)?;
            sdc.time_unit = Some(unit.into());
        }
        "create_clock" => {
            let targets = objects(&args);
            sdc.clocks.push(ClockDef {
                name: name_or_first(&targets)?,
                period_ns: num("period")? * ns,
                waveform: opt("waveform").and_then(|w| {
                    let edges: Vec<f64> = words(w).iter().filter_map(|e| e.parse().ok()).collect();
                    Some((*edges.first()? * ns, *edges.get(1)? * ns))
                }),
                targets,
                line,
            });
        }
        "create_generated_clock" => {
            let (targets, source) = (objects(&args), list("source"));
            let master_clock = opt("master_clock").map(clock_name);
            let (divide_by, multiply_by) = (num("divide_by"), num("multiply_by"));
            // Derived only from a master clock defined earlier and a static factor.
            let master = sdc.clocks.iter().find(|c| match &master_clock {
                Some(m) => c.name == *m,
                None => c
                    .targets
                    .iter()
                    .any(|t| t.name().is_some() && source.iter().any(|s| s.name() == t.name())),
            });
            let derived_period_ns = master
                .filter(|_| divide_by.is_some() || multiply_by.is_some())
                .map(|m| m.period_ns * divide_by.unwrap_or(1.0) / multiply_by.unwrap_or(1.0));
            sdc.generated_clocks.push(GeneratedClockDef {
                name: name_or_first(&targets)?,
                master_clock,
                source,
                targets,
                divide_by,
                multiply_by,
                derived_period_ns,
                line,
            });
        }
        "set_input_delay" | "set_output_delay" => {
            let (delay, objs) = args.split_first()?;
            sdc.io_delays.push(IoDelay {
                kind: if cmd == "set_input_delay" {
                    IoDelayKind::Input
                } else {
                    IoDelayKind::Output
                },
                clock: opt("clock").map(clock_name).unwrap_or_default(),
                delay_ns: delay.parse::<f64>().ok()? * ns,
                is_min: flag("min") || !flag("max"),
                is_max: flag("max") || !flag("min"),
                targets: objects(objs),
                line,
            });
        }
        "set_false_path" | "set_multicycle_path" => {
            let kind = if cmd == "set_false_path" {
                TimingExceptionKind::FalsePath
            } else {
                TimingExceptionKind::MulticyclePath {
                    cycles: args.first()?.parse().ok()?,
                    is_setup: flag("setup") || !flag("hold"),
                    is_hold: flag("hold"),
                }
            };
            sdc.exceptions.push(TimingException {
                kind,
                from: list("from"),
                through: list("through"),
                to: list("to"),
                line,
            });
        }
        _ => return None,
    }
    Some(())
}

/// `[get_ports {a b}]` -> `Port` per name, `[all_inputs]` -> `AllInputs`, a bare
/// word or braced list -> `Bare` per name.
fn targets(word: &str) -> Vec<SdcTarget> {
    let Some(inner) = word.strip_prefix('[').and_then(|w| w.strip_suffix(']')) else {
        return words(word)
            .into_iter()
            .map(|n| SdcTarget::Bare(n.into()))
            .collect();
    };
    let ws = words(inner);
    let Some((&cmd, names)) = ws.split_first() else {
        return Vec::new();
    };
    let make: fn(SmolStr) -> SdcTarget = match cmd {
        "all_inputs" => return vec![SdcTarget::AllInputs],
        "all_outputs" => return vec![SdcTarget::AllOutputs],
        c if c.starts_with("get_port") => SdcTarget::Port,
        c if c.starts_with("get_pin") => SdcTarget::Pin,
        c if c.starts_with("get_net") => SdcTarget::Net,
        c if c.starts_with("get_cell") => SdcTarget::Cell,
        c if c.starts_with("get_clock") => SdcTarget::Clock,
        _ => return vec![SdcTarget::Bare(word.into())],
    };
    let (mut out, mut names) = (Vec::new(), names.iter());
    while let Some(&n) = names.next() {
        match n {
            // `-filter {expr}`: one grouped argument, then names again.
            "-filter" => {
                names.next();
            }
            _ if n.starts_with('-') => {}
            _ => out.extend(words(n).into_iter().map(|w| make(w.into()))),
        }
    }
    out
}

/// `clk` or `[get_clocks clk]` -> `clk`.
fn clock_name(word: &str) -> SmolStr {
    targets(word)
        .first()
        .and_then(SdcTarget::name)
        .map_or_else(|| word.into(), SmolStr::from)
}

/// Top-level words of a command, each with one `{...}` or `"..."` layer removed.
fn words(s: &str) -> Vec<&str> {
    split_top(s).into_iter().map(unwrap_word).collect()
}

/// `w` without one `{...}` or `"..."` layer.
fn unwrap_word(w: &str) -> &str {
    w.strip_prefix('{')
        .and_then(|w| w.strip_suffix('}'))
        .or_else(|| w.strip_prefix('"').and_then(|w| w.strip_suffix('"')))
        .unwrap_or(w)
}

/// Splits `s` at top-level blanks, tracking `"..."`, `{...}`, `[...]` and `\`
/// escapes.
fn split_top(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut start, mut depth) = (0, 0usize);
    let (mut quoted, mut escaped) = (false, false);
    for (i, c) in s.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' if depth == 0 => quoted = !quoted,
            _ if quoted => {}
            '{' | '[' => depth += 1,
            '}' | ']' => depth = depth.saturating_sub(1),
            _ if depth == 0 && c.is_whitespace() => {
                out.push(&s[start..i]);
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out.into_iter()
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .collect()
}

/// Reads and parses an SDC file from disk.
pub fn load_sdc(path: &Path) -> Result<SdcConstraints> {
    let name = path.display().to_string();
    let file = open_buf_tracked(path).with_context(|| format!("cannot read SDC file {name}"))?;
    let mut sdc = read_sdc(file, &name)?;
    sdc.source_path = Some(Arc::from(path));
    Ok(sdc)
}

#[cfg(test)]
mod tests {
    use std::io::BufReader;

    use super::*;

    /// `parse_sdc` before streaming: continuations folded over the whole
    /// text, then commands split at top-level `;` and newlines.
    fn reference(src: &str) -> Result<SdcConstraints, String> {
        let s = src.replace("\\\r\n", " ").replace("\\\n", " ");
        let mut sdc = SdcConstraints {
            source: "t".into(),
            ..SdcConstraints::default()
        };
        let mut cmds = Vec::new();
        let (mut start, mut depth) = (0, 0usize);
        let (mut quoted, mut escaped, mut comment) = (false, false, false);
        for (i, c) in s.char_indices() {
            match c {
                _ if comment => {
                    if c == '\n' {
                        comment = false;
                        start = i + 1;
                    }
                }
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' if depth == 0 => quoted = !quoted,
                _ if quoted => {}
                '{' | '[' => depth += 1,
                '}' | ']' => depth = depth.saturating_sub(1),
                '#' if depth == 0 && s[start..i].trim().is_empty() => comment = true,
                ';' | '\n' if depth == 0 => {
                    cmds.push(&s[start..i]);
                    start = i + 1;
                }
                _ => {}
            }
        }
        if !comment {
            cmds.push(&s[start..]);
        }
        for cmd in cmds.into_iter().map(str::trim).filter(|c| !c.is_empty()) {
            if command(&mut sdc, &words(cmd), 0).is_none() {
                sdc.ignored_commands += 1;
            }
        }
        if sdc.is_empty() && (sdc.ignored_commands > 0 || sdc.time_unit.is_some()) {
            return Err("t: no supported SDC constraints found".into());
        }
        Ok(sdc)
    }

    #[test]
    fn the_streamed_commands_match_the_whole_text_split() {
        let pieces = [
            "create_clock",
            "set_false_path",
            "{create_clock}",
            "if",
            "set",
            " ",
            "\t",
            "\n",
            "\r\n",
            ";",
            "#",
            "{",
            "}",
            "[",
            "]",
            "\"",
            "\\",
            "\\\n",
            "\\\r\n",
            " -period 2",
            " -name c",
            " [get_ports a]",
            " -to b",
            " $x",
            "é",
        ];
        let mut x = 11u32;
        let mut next = |n: usize| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 8) as usize % n
        };
        for case in 0..4000 {
            let len = next(20);
            let src: String = (0..len).map(|_| pieces[next(pieces.len())]).collect();
            let chunk = 1 + case % 5;
            let got = read_sdc(BufReader::with_capacity(chunk, src.as_bytes()), "t");
            assert_eq!(got.map_err(|e| e.to_string()), reference(&src), "{src:?}");
        }
    }

    #[test]
    fn an_unsupported_command_keeps_only_its_first_word() {
        let (mut cmds, mut sdc) = (Commands::default(), SdcConstraints::default());
        let body = "proc mk {} {\n  create_clock -name ghost -period 1 [get_ports x];\n  set y [list a b]\n}";
        for c in body.chars() {
            cmds.push(c, &mut sdc);
            assert!(cmds.text.len() <= "proc".len(), "{:?}", cmds.text);
        }
        for c in "\ncreate_clock -name real -period 2 [get_ports y]\n".chars() {
            cmds.push(c, &mut sdc);
        }
        cmds.end(&mut sdc);
        assert_eq!(sdc.ignored_commands, 1);
        assert_eq!(sdc.clocks.len(), 1);
        assert_eq!(sdc.clocks[0].name, "real");
    }
}
