//! Static SDC (Synopsys Design Constraints) 6-command parser.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result, bail};
use foldhash::fast::RandomState;
use smol_str::SmolStr;

use sililand_core::ir::PortDir;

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

#[derive(Debug, Clone, PartialEq)]
pub struct ClockDef {
    pub name: SmolStr,
    pub period_ns: f64,
    pub waveform: Option<(f64, f64)>,
    pub targets: Vec<SdcTarget>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GeneratedClockDef {
    pub name: SmolStr,
    pub master_clock: Option<SmolStr>,
    pub source: Vec<SdcTarget>,
    pub targets: Vec<SdcTarget>,
    pub divide_by: Option<f64>,
    pub multiply_by: Option<f64>,
    pub derived_period_ns: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IoDelayKind {
    Input,
    Output,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IoDelay {
    pub kind: IoDelayKind,
    pub clock: SmolStr,
    pub delay_ns: f64,
    pub is_min: bool,
    pub is_max: bool,
    pub targets: Vec<SdcTarget>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TimingExceptionKind {
    FalsePath,
    MulticyclePath {
        cycles: u32,
        is_setup: bool,
        is_hold: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct TimingException {
    pub kind: TimingExceptionKind,
    pub from: Vec<SdcTarget>,
    pub through: Vec<SdcTarget>,
    pub to: Vec<SdcTarget>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SdcConstraints {
    pub source: SmolStr,
    pub clocks: Vec<ClockDef>,
    pub generated_clocks: Vec<GeneratedClockDef>,
    pub io_delays: Vec<IoDelay>,
    pub exceptions: Vec<TimingException>,
    pub ignored_commands: usize,
}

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

/// Parses static SDC constraints (6 supported commands).
///
/// `\` continuations are folded, then top-level commands are split at `;` and
/// unquoted newlines. Any other command (`if`, `foreach`, `proc`, `set`,
/// `source`, ...), including its whole braced body, and any supported command
/// that needs Tcl evaluation (`$var`, `[expr ...]`) counts once in
/// `ignored_commands`. `-min`/`-max` given alone narrow an I/O delay, neither
/// means both; a multicycle path without `-hold` is a setup multiplier.
pub fn parse_sdc(src: &str, name: &str) -> Result<SdcConstraints> {
    let src = src.replace("\\\r\n", " ").replace("\\\n", " ");
    let mut sdc = SdcConstraints {
        source: name.into(),
        ..SdcConstraints::default()
    };
    for cmd in split_top(&src, |c| c == ';' || c == '\n', true) {
        if command(&mut sdc, &words(cmd)).is_none() {
            sdc.ignored_commands += 1;
        }
    }
    if sdc.is_empty() && sdc.ignored_commands > 0 {
        bail!("{name}: no supported SDC constraints found");
    }
    Ok(sdc)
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
];

/// Adds one supported command to `sdc`; `None` when it is not one.
fn command(sdc: &mut SdcConstraints, cmd_words: &[&str]) -> Option<()> {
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
        "create_clock" => {
            let targets = objects(&args);
            sdc.clocks.push(ClockDef {
                name: name_or_first(&targets)?,
                period_ns: num("period")?,
                waveform: opt("waveform").and_then(|w| {
                    let edges: Vec<f64> = words(w).iter().filter_map(|e| e.parse().ok()).collect();
                    Some((*edges.first()?, *edges.get(1)?))
                }),
                targets,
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
                delay_ns: delay.parse().ok()?,
                is_min: flag("min") || !flag("max"),
                is_max: flag("max") || !flag("min"),
                targets: objects(objs),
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
    split_top(s, char::is_whitespace, false)
        .into_iter()
        .map(|w| {
            w.strip_prefix('{')
                .and_then(|w| w.strip_suffix('}'))
                .or_else(|| w.strip_prefix('"').and_then(|w| w.strip_suffix('"')))
                .unwrap_or(w)
        })
        .collect()
}

/// Splits `s` at top-level `sep` characters, tracking `"..."`, `{...}`,
/// `[...]` and `\` escapes. With `comments`, a `#` at command start runs to
/// the end of its line.
fn split_top(s: &str, sep: fn(char) -> bool, comments: bool) -> Vec<&str> {
    let mut out = Vec::new();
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
            '#' if comments && depth == 0 && s[start..i].trim().is_empty() => comment = true,
            _ if depth == 0 && sep(c) => {
                out.push(&s[start..i]);
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    if !comment {
        out.push(&s[start..]);
    }
    out.into_iter()
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .collect()
}

/// Reads and parses an SDC file from disk.
pub fn load_sdc(path: &Path) -> Result<SdcConstraints> {
    let src = sililand_core::io::read_to_string_maybe_gz(path)
        .with_context(|| format!("cannot read SDC file {}", path.display()))?;
    parse_sdc(&src, &path.display().to_string())
}
