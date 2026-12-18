//! `sililand query`: one answer about a design without the viewer: the
//! logic cone of a `--top` object, Search's matches, the `--top` module's
//! counts, one object's details, or what a SPICE deck cuts out of `--top`,
//! as text or one JSON document.

use std::collections::{BTreeMap, HashSet};
use std::fmt::{self, Write as _};

use serde::Serialize;
use smol_str::SmolStr;

use crate::export::scope;
use crate::ir::{
    BitRange, Design, DesignRef, HierarchyPath, Instance, InstanceId, Module, ModuleId, ModuleKind,
    NetId, NetKind, PinSource, PortDir, PortId, SeqKind,
};
use crate::name::{cuts, plain, strip_bus_bit, unescape_def};
use crate::phys::spef::SpefSummary;
use crate::schematic::compact::{PathStage, resolve_path_elements};
use crate::schematic::{ConeDir, ConeExcluded, ConeOptions, compute_cone_with_options};
use crate::spice::{CapStatus, DeckLine, PinRef, SpiceDeck, analyze_cut_with_spef};
use crate::sta::TimingPath;
use crate::tui::{SearchHit, find_design_path, search_design};

/// What `sililand query` asks of a design.
#[derive(Debug, Clone, Copy)]
pub enum Query<'a> {
    /// The logic cone of an instance, port, net or pin (`u1/A`) of
    /// `--top`, named as `export --select` names one.
    Cone(&'a str, ConeDir, ConeOptions),
    /// Search's matches of a pattern, the first `limit` (all for `None`).
    Search(&'a str, Option<usize>),
    /// The counts of the `--top` module.
    Stats,
    /// One instance, port, net or pin by its path from the top.
    Info(&'a str),
    /// What a SPICE deck cuts out of `--top`: its cells, the nets it cuts
    /// and, against `spef`, their capacitance within `cap_tol`; with a
    /// timing path (its 1-based number in its report), how much of it the
    /// deck holds.
    SpiceCut {
        deck: &'a SpiceDeck,
        spef: Option<&'a SpefSummary>,
        path: Option<(usize, &'a TimingPath)>,
        cap_tol: f64,
    },
}

/// Why a query has no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryError {
    /// The `--cone` or `--info` object is not in the design.
    NotFound(String),
    /// A `--search` `/pattern/` that does not compile.
    Invalid(String),
}

impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(why) | Self::Invalid(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for QueryError {}

/// The answer to `query` on `design` below `top`: readable lines, or one
/// JSON document when `json`; the same bytes on every run.
pub fn run(
    design: &Design,
    top: ModuleId,
    query: Query<'_>,
    json: bool,
) -> Result<String, QueryError> {
    let answer = match query {
        Query::Cone(name, dir, options) => Answer::Cone(cone(design, top, name, dir, options)?),
        Query::Search(pattern, limit) => Answer::Search(search(design, top, pattern, limit)?),
        Query::Stats => Answer::Stats(stats(design, top)),
        Query::Info(name) => Answer::Info(info(design, top, name)?),
        Query::SpiceCut {
            deck,
            spef,
            path,
            cap_tol,
        } => Answer::SpiceCut(spice_cut(design, top, deck, spef, path, cap_tol)),
    };
    let mut out = String::new();
    if json {
        out = serde_json::to_string_pretty(&answer).expect("answers are plain data");
        out.push('\n');
    } else {
        answer.text(&mut out).expect("a String takes every write");
    }
    Ok(out)
}

#[derive(Serialize)]
#[serde(untagged)]
enum Answer {
    Cone(Cone),
    Search(Found),
    Stats(Stats),
    Info(Info),
    SpiceCut(SpiceCut),
}

#[derive(Serialize)]
struct Cone {
    seed: String,
    seed_kind: &'static str,
    dir: &'static str,
    module: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    fanin: Option<ConeSide>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fanout: Option<ConeSide>,
    used_name_filter: bool,
    used_inferred_hints: bool,
}

/// One direction of a cone; each list by plain name, then by id.
#[derive(Serialize)]
struct ConeSide {
    depth: usize,
    instances: Vec<String>,
    ports: Vec<String>,
    nets: Vec<String>,
    seq_stops: Vec<String>,
    depth_stops: Vec<String>,
    excluded: Excluded,
}

#[derive(Serialize)]
struct Excluded {
    clock: usize,
    reset: usize,
    scan: usize,
}

#[derive(Serialize)]
struct Found {
    query: String,
    hits: Vec<Hit>,
    truncated: bool,
}

/// A Search match: its path from the top by escaped names (`u_rf\/U_REG_0`
/// for a flattened name), its own name, and the pin a report path named.
#[derive(Serialize)]
struct Hit {
    kind: &'static str,
    path: String,
    leaf: String,
    pin: Option<String>,
    pin_verified: bool,
}

#[derive(Serialize)]
struct Stats {
    module: String,
    instances: usize,
    assigns: usize,
    ports: usize,
    nets: usize,
    /// Port connections of the module's instances.
    pins: usize,
    seq_count: usize,
    seq_inferred_count: usize,
    children: Vec<Child>,
    total_modules: usize,
}

#[derive(Serialize)]
struct Child {
    module: String,
    count: usize,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Info {
    Instance(InstanceInfo),
    Port(PortInfo),
    Net(NetInfo),
}

#[derive(Serialize)]
struct InstanceInfo {
    path: String,
    name: String,
    module: String,
    module_kind: &'static str,
    seq: Option<&'static str>,
    seq_source: Option<&'static str>,
    area: Option<f64>,
    gate_kind: Option<String>,
    pins: Vec<PinInfo>,
    selected_pin: Option<String>,
    source_span: Option<String>,
}

#[derive(Serialize)]
struct PinInfo {
    name: String,
    dir: &'static str,
    source: &'static str,
    roles: Roles,
    net: Option<String>,
}

/// The source of each role a pin has.
#[derive(Serialize)]
struct Roles {
    pg: Option<&'static str>,
    clock: Option<&'static str>,
    reset: Option<&'static str>,
    scan: Option<&'static str>,
}

#[derive(Serialize)]
struct PortInfo {
    path: String,
    name: String,
    dir: &'static str,
    range: Option<String>,
    width: Option<u32>,
    net: Option<String>,
}

#[derive(Serialize)]
struct NetInfo {
    path: String,
    name: String,
    net_kind: &'static str,
    range: Option<String>,
    width: Option<u32>,
    is_port: bool,
    drivers: Vec<End>,
    loads: Vec<End>,
}

/// An instance pin, a port or an `assign` on a net, sorted by name and pin.
#[derive(Clone, Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct End {
    name: String,
    pin: Option<String>,
    kind: &'static str,
}

fn cone(
    design: &Design,
    top: ModuleId,
    name: &str,
    dir: ConeDir,
    options: ConeOptions,
) -> Result<Cone, QueryError> {
    let seed = scope::resolve_exact(design, top, name)
        .map_err(|why| QueryError::NotFound(format!("--cone {name}: {why}")))?;
    let c = compute_cone_with_options(design, top, seed, dir, false, options);
    let m = design.module(top);
    let (seed_kind, seed_name) = named(design, seed);
    Ok(Cone {
        seed: plain(seed_name).into_owned(),
        seed_kind,
        dir: match dir {
            ConeDir::Fanin => "in",
            ConeDir::Fanout => "out",
            _ => "both",
        },
        module: m.name.to_string(),
        fanin: dir.has_fanin().then(|| {
            let insts = [&c.fanin_instances, &c.fanin_seq_stops, &c.fanin_depth_stops];
            let (ports, nets) = (&c.fanin_ports, &c.fanin_nets);
            side(m, c.fanin_depth, insts, ports, nets, c.fanin_excluded)
        }),
        fanout: dir.has_fanout().then(|| {
            let insts = [
                &c.fanout_instances,
                &c.fanout_seq_stops,
                &c.fanout_depth_stops,
            ];
            let (ports, nets) = (&c.fanout_ports, &c.fanout_nets);
            side(m, c.fanout_depth, insts, ports, nets, c.fanout_excluded)
        }),
        used_name_filter: c.used_name_filter,
        used_inferred_hints: c.used_inferred_hints,
    })
}

fn side(
    m: &Module,
    depth: usize,
    [instances, seq_stops, depth_stops]: [&HashSet<InstanceId>; 3],
    ports: &HashSet<PortId>,
    nets: &HashSet<NetId>,
    excluded: ConeExcluded,
) -> ConeSide {
    let insts = |ids: &HashSet<InstanceId>| sorted(ids.iter().map(|&i| (&m.instance(i).name, i)));
    ConeSide {
        depth,
        instances: insts(instances),
        ports: sorted(ports.iter().map(|&p| (&m.port(p).name, p))),
        nets: sorted(nets.iter().map(|&n| (&m.net(n).name, n))),
        seq_stops: insts(seq_stops),
        depth_stops: insts(depth_stops),
        excluded: Excluded {
            clock: excluded.clock,
            reset: excluded.reset,
            scan: excluded.scan,
        },
    }
}

/// Plain names by name, then by id, so every run lists them alike.
fn sorted<'n, I: Ord>(items: impl Iterator<Item = (&'n SmolStr, I)>) -> Vec<String> {
    let mut items: Vec<_> = items.map(|(n, id)| (plain(n).into_owned(), id)).collect();
    items.sort_unstable();
    items.into_iter().map(|(n, _)| n).collect()
}

fn search(
    design: &Design,
    top: ModuleId,
    pattern: &str,
    limit: Option<usize>,
) -> Result<Found, QueryError> {
    let (hits, truncated) = search_design(design, top, pattern, limit)
        .map_err(|e| QueryError::Invalid(format!("--search {pattern}: {e}")))?;
    let hits = hits.iter().map(|h| hit(design, top, h)).collect();
    Ok(Found {
        query: pattern.to_owned(),
        hits,
        truncated,
    })
}

/// `h` by the names of its objects, read from its ids: never from its label.
fn hit(design: &Design, top: ModuleId, h: &SearchHit) -> Hit {
    let (mut path, _) = path_from(design, top, &h.path);
    let leaf = match h.target {
        Some(t) => {
            let name = named(design, t).1;
            push_segment(&mut path, name);
            plain(name).into_owned()
        }
        None => design.module(top).name.to_string(),
    };
    Hit {
        kind: h.kind,
        path,
        leaf,
        pin: h.pin.as_ref().map(SmolStr::to_string),
        pin_verified: h.pin_verified,
    }
}

/// The instances of `path` from `top`, by plain name: `/` between them and
/// `\/` inside one; and the module the last one opens.
fn path_from(design: &Design, top: ModuleId, path: &HierarchyPath) -> (String, ModuleId) {
    let mut out = String::new();
    let end = path.0.iter().fold(top, |m, &i| {
        let inst = design.module(m).instance(i);
        push_segment(&mut out, &inst.name);
        inst.module_id
    });
    (out, end)
}

fn push_segment(path: &mut String, name: &str) {
    if !path.is_empty() {
        path.push('/');
    }
    path.push_str(&plain(name).replace('/', "\\/"));
}

/// The kind and own name of an RTL object.
fn named(design: &Design, r: DesignRef) -> (&'static str, &SmolStr) {
    match r {
        DesignRef::Instance(m, i) => ("inst", &design.module(m).instance(i).name),
        DesignRef::Port(m, p) => ("port", &design.module(m).port(p).name),
        DesignRef::Net(m, n) => ("net", &design.module(m).net(n).name),
        DesignRef::Module(m) => ("module", &design.module(m).name),
        DesignRef::PhysicalCell(_) | DesignRef::PhysicalNet(_) => {
            unreachable!("a query reads no layout")
        }
    }
}

fn stats(design: &Design, top: ModuleId) -> Stats {
    let m = design.module(top);
    let seq: Vec<_> = (m.instances.iter())
        .filter_map(|i| design.effective_seq(i.module_id))
        .collect();
    let mut children = BTreeMap::<&str, usize>::new();
    for i in &m.instances {
        *children
            .entry(&design.module(i.module_id).name)
            .or_default() += 1;
    }
    Stats {
        module: m.name.to_string(),
        instances: m.instances.len(),
        assigns: m.assigns.len(),
        ports: m.ports.len(),
        nets: m.nets.len(),
        pins: m.instances.iter().map(|i| i.connections.len()).sum(),
        seq_count: seq.len(),
        seq_inferred_count: seq.iter().filter(|s| s.1 == PinSource::Inferred).count(),
        children: (children.into_iter())
            .map(|(module, count)| Child {
                module: module.to_owned(),
                count,
            })
            .collect(),
        total_modules: design.modules.len(),
    }
}

/// The object `name` names by Search's exact path walk from the top, read
/// again by `export --select` in its own module: so a pin is checked by its
/// exact name (`D[0]`) before its bus, a bit against its bus's range, and a
/// name two objects share is refused.
fn info(design: &Design, top: ModuleId, name: &str) -> Result<Info, QueryError> {
    let name = name.trim();
    let asked = format!("--info {name}");
    let missing = || {
        let top = &design.module(top).name;
        QueryError::NotFound(format!(
            "{asked}: no instance, port, net or pin of that path in {top}"
        ))
    };
    let hit = find_design_path(design, top, name).ok_or_else(missing)?;
    let target = hit.target.ok_or_else(missing)?;
    let (mut path, m) = path_from(design, top, &hit.path);
    let own = plain(named(design, target).1).into_owned();
    let tail = match &hit.pin {
        Some(_) => cuts(name, '/').last().map(|c| &name[c..]),
        None if !own.ends_with(']') => strip_bus_bit(name, ('[', ']')).map(|b| &name[b.len()..]),
        None => None,
    };
    let strict = format!("{own}{}", unescape_def(tail.unwrap_or_default()));
    match scope::resolve_exact(design, m, &strict) {
        Ok(r) if r == target => {}
        Ok(_) => {
            let m = &design.module(m).name;
            return Err(QueryError::NotFound(format!(
                "{asked}: several objects in {m} share that name"
            )));
        }
        Err(why) => return Err(QueryError::NotFound(format!("{asked}: {why}"))),
    }
    push_segment(&mut path, &own);
    Ok(match target {
        DesignRef::Instance(m, i) => {
            let inst = design.module(m).instance(i);
            Info::Instance(instance_info(design, inst, path, hit.pin.map(String::from)))
        }
        DesignRef::Port(m, p) => {
            let (module, port) = (design.module(m), design.module(m).port(p));
            Info::Port(PortInfo {
                path,
                name: own,
                dir: dir_name(port.dir),
                range: port.range.as_ref().map(|r| r.label().into()),
                width: width(port.range.as_ref()),
                net: (port.net_id).map(|n| plain(&module.net(n).name).into_owned()),
            })
        }
        DesignRef::Net(m, n) => Info::Net(net_info(design, design.module(m), n, path, own)),
        _ => unreachable!("Search's path walk finds instances, ports and nets"),
    })
}

fn instance_info(
    design: &Design,
    inst: &Instance,
    path: String,
    selected_pin: Option<String>,
) -> InstanceInfo {
    let child = design.module(inst.module_id);
    let cell = design.cell_meta(child.id);
    let pin = |name: &SmolStr, declared: PortDir, net: Option<String>| {
        let (dir, source) = design.effective_pin_dir(child.id, name, declared);
        let r = design.effective_pin_roles(child.id, name);
        let role = |s: Option<PinSource>| s.map(|s| source_name(Some(s)));
        PinInfo {
            name: name.to_string(),
            dir: dir_name(dir),
            source: source_name(source),
            roles: Roles {
                pg: role(r.pg),
                clock: role(r.clock),
                reset: role(r.reset),
                scan: role(r.scan),
            },
            net,
        }
    };
    let pins = (child.ports.iter().enumerate())
        .map(|(k, p)| {
            let conn = inst.connections.iter().find(|c| match &c.port_name {
                Some(n) => *n == p.name,
                None => c.port_index == k,
            });
            pin(&p.name, p.dir, conn.map(|c| c.expr.to_string()))
        })
        .collect();
    let seq = design.effective_seq(child.id);
    InstanceInfo {
        path,
        name: plain(&inst.name).into_owned(),
        module: child.name.to_string(),
        module_kind: match child.kind {
            ModuleKind::UserModule => "user_module",
            ModuleKind::BlackBox => "black_box",
            ModuleKind::PrimitiveGate(_) => "primitive_gate",
        },
        seq: seq.map(|(kind, _)| match kind {
            SeqKind::FlipFlop => "flip_flop",
            SeqKind::Latch => "latch",
        }),
        seq_source: seq.map(|(_, s)| source_name(Some(s))),
        area: cell.and_then(|c| c.area),
        gate_kind: cell.map(|c| format!("{:?}", c.gate_kind).to_lowercase()),
        pins,
        selected_pin,
        source_span: (inst.source_span.as_ref())
            .map(|s| format!("{}:{}", s.file.display(), s.line)),
    }
}

/// Net `n` of `module`: what drives it and what it loads, an `inout` pin
/// or port in both lists.
fn net_info(design: &Design, module: &Module, n: NetId, path: String, name: String) -> NetInfo {
    let net = module.net(n);
    let (mut drivers, mut loads) = (Vec::new(), Vec::new());
    let mut add = |dir: PortDir, end: End| match dir {
        PortDir::Output => drivers.push(end),
        PortDir::Input => loads.push(end),
        PortDir::InOut => {
            drivers.push(end.clone());
            loads.push(end);
        }
    };
    for inst in &module.instances {
        let child = design.module(inst.module_id);
        for c in inst.connections.iter().filter(|c| c.net_ids.contains(&n)) {
            let port = match &c.port_name {
                Some(name) => child.ports.iter().find(|p| p.name == *name),
                None => child.ports.get(c.port_index),
            };
            let pin = (c.port_name.as_ref().or(port.map(|p| &p.name))).map(SmolStr::to_string);
            let declared = port.map_or(PortDir::InOut, |p| p.dir);
            let pin_name = pin.as_deref().unwrap_or_default();
            let (dir, _) = design.effective_pin_dir(child.id, pin_name, declared);
            add(dir, End::new(&inst.name, pin, "pin"));
        }
    }
    // A port drives its net from outside when it is an input.
    for p in module.ports.iter().filter(|p| p.net_id == Some(n)) {
        let dir = match p.dir {
            PortDir::Input => PortDir::Output,
            PortDir::Output => PortDir::Input,
            PortDir::InOut => PortDir::InOut,
        };
        add(dir, End::new(&p.name, None, "port"));
    }
    for a in &module.assigns {
        if a.lhs_nets.contains(&n) {
            add(PortDir::Output, End::new(&a.rhs_expr, None, "assign"));
        }
        if a.rhs_nets.contains(&n) {
            add(PortDir::Input, End::new(&a.lhs_expr, None, "assign"));
        }
    }
    drivers.sort();
    loads.sort();
    NetInfo {
        path,
        name,
        net_kind: match net.kind {
            NetKind::Wire => "wire",
            NetKind::Supply0 => "supply0",
            NetKind::Supply1 => "supply1",
            NetKind::Tri => "tri",
        },
        range: net.range.as_ref().map(|r| r.label().into()),
        width: width(net.range.as_ref()),
        is_port: net.is_port,
        drivers,
        loads,
    }
}

impl End {
    fn new(name: &str, pin: Option<String>, kind: &'static str) -> Self {
        let name = plain(name).into_owned();
        Self { name, pin, kind }
    }
}

/// Bits of a range; one without a range, `None` for a parameter's.
fn width(range: Option<&BitRange>) -> Option<u32> {
    range.map_or(Some(1), BitRange::width)
}

fn dir_name(dir: PortDir) -> &'static str {
    match dir {
        PortDir::Input => "input",
        PortDir::Output => "output",
        PortDir::InOut => "inout",
    }
}

#[derive(Serialize)]
struct SpiceCut {
    deck_path: Option<String>,
    title: Option<String>,
    module: String,
    includes: Vec<Include>,
    included_instances: Vec<DeckCell>,
    unmatched_instances: Vec<UnmatchedCell>,
    cut_nets: Vec<CutNet>,
    cap_deltas: Vec<CapRow>,
    timing_path_coverage: Option<Coverage>,
}

#[derive(Serialize)]
struct Include {
    path: String,
    corner: Option<String>,
    line: u32,
}

/// A deck `X` line and the instance it names.
#[derive(Serialize)]
struct DeckCell {
    name: String,
    subckt: String,
    instance: String,
    cell_mismatch: bool,
    line: u32,
}

#[derive(Serialize)]
struct UnmatchedCell {
    name: String,
    subckt: String,
    line: u32,
}

/// A net with a driver, load or port outside the deck; each list by name.
#[derive(Serialize)]
struct CutNet {
    net: String,
    has_source: bool,
    excluded_drivers: Vec<Pin>,
    excluded_loads: Vec<Pin>,
    excluded_ports: Vec<String>,
    missing_pin_cap_ff: Option<f64>,
    on_timing_path: Option<bool>,
}

#[derive(Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct Pin {
    instance: String,
    pin: String,
}

/// The deck's capacitance of one net against SPEF; judged rows first.
#[derive(Serialize)]
struct CapRow {
    net: String,
    spef_cap_ff: f64,
    deck_cap_ff: Option<f64>,
    delta_ff: Option<f64>,
    status: Option<&'static str>,
    missing_res: bool,
    spef_line: u32,
    deck_line: Option<u32>,
    on_timing_path: Option<bool>,
}

/// How much of one timing path the deck holds: its distinct cells (a
/// register it starts and ends at counts once) and the bits it runs on.
#[derive(Serialize)]
struct Coverage {
    path: usize,
    startpoint: String,
    endpoint: String,
    slack_ns: f64,
    cells: usize,
    cells_in_deck: usize,
    nets: usize,
    nets_in_deck: usize,
    missing_cells: Vec<String>,
}

fn spice_cut(
    design: &Design,
    top: ModuleId,
    deck: &SpiceDeck,
    spef: Option<&SpefSummary>,
    path: Option<(usize, &TimingPath)>,
    cap_tol: f64,
) -> SpiceCut {
    let report = analyze_cut_with_spef(deck, design, top, spef, cap_tol);
    let m = design.module(top);
    let inst = |i: InstanceId| plain(&m.instance(i).name).into_owned();
    let pins = |list: &[PinRef]| {
        let mut pins: Vec<Pin> = (list.iter())
            .map(|p| Pin {
                instance: inst(p.inst),
                pin: p.pin.to_string(),
            })
            .collect();
        pins.sort();
        pins
    };
    let walk = path.map(|(_, p)| resolve_path_elements(design, top, &HierarchyPath::default(), p));
    let on_path = |k| walk.as_ref().map(|w| w.bits.iter().any(|b| b.overlaps(k)));
    let coverage = path.zip(walk.as_ref()).map(|((number, p), w)| {
        let in_deck: HashSet<InstanceId> = report.instances.iter().map(|x| x.inst).collect();
        let cells: HashSet<InstanceId> = (w.stages.iter())
            .filter_map(|s| match s {
                PathStage::Instance(i) => Some(*i),
                _ => None,
            })
            .collect();
        let mut missing_cells: Vec<String> = (cells.iter())
            .filter(|i| !in_deck.contains(i))
            .map(|&i| inst(i))
            .collect();
        missing_cells.sort();
        Coverage {
            path: number,
            startpoint: plain(&p.startpoint).into_owned(),
            endpoint: plain(&p.endpoint).into_owned(),
            slack_ns: p.slack_ns,
            cells: cells.len(),
            cells_in_deck: cells.len() - missing_cells.len(),
            nets: w.bits.len(),
            nets_in_deck: (w.bits.iter())
                .filter(|&&b| report.nets.iter().any(|n| n.key.overlaps(b)))
                .count(),
            missing_cells,
        }
    });
    SpiceCut {
        deck_path: (deck.source_path.as_ref()).map(|p| p.display().to_string()),
        title: deck.title.as_ref().map(|t| t.to_string()),
        module: m.name.to_string(),
        includes: (deck.includes.iter())
            .map(|i| Include {
                path: i.path.to_string(),
                corner: i.corner.as_ref().map(|c| c.to_string()),
                line: i.line,
            })
            .collect(),
        included_instances: (report.instances.iter())
            .map(|x| DeckCell {
                name: x.name.to_string(),
                subckt: x.subckt.to_string(),
                instance: inst(x.inst),
                cell_mismatch: x.cell_mismatch,
                line: x.line,
            })
            .collect(),
        unmatched_instances: (report.unmatched_instances.iter())
            .map(|x| UnmatchedCell {
                name: x.name.to_string(),
                subckt: x.subckt.to_string(),
                line: x.line,
            })
            .collect(),
        cut_nets: (report.nets.iter().filter(|n| n.cut))
            .map(|n| CutNet {
                net: n.name.to_string(),
                has_source: n.has_source,
                excluded_drivers: pins(&n.excluded_drivers),
                excluded_loads: pins(&n.excluded_loads),
                excluded_ports: sorted(n.excluded_ports.iter().map(|&p| (&m.port(p).name, p))),
                missing_pin_cap_ff: n.missing_pin_cap_ff,
                on_timing_path: on_path(n.key),
            })
            .collect(),
        cap_deltas: (report.caps.iter())
            .map(|c| CapRow {
                net: c.net.to_string(),
                spef_cap_ff: c.spef_cap_ff,
                deck_cap_ff: c.deck_cap_ff,
                delta_ff: c.delta_ff,
                status: c.status.map(|s| match s {
                    CapStatus::MissingCap => "missing_cap",
                    CapStatus::UnderExtracted => "under_extracted",
                    CapStatus::OverExtracted => "over_extracted",
                    CapStatus::Ok => "ok",
                }),
                missing_res: c.missing_res,
                spef_line: c.spef_line,
                deck_line: c.deck_line.map(DeckLine::line),
                on_timing_path: on_path(c.key),
            })
            .collect(),
        timing_path_coverage: coverage,
    }
}

fn source_name(source: Option<PinSource>) -> &'static str {
    match source {
        Some(PinSource::Declared) => "declared",
        Some(PinSource::Liberty) => "liberty",
        Some(PinSource::Lef) => "lef",
        Some(PinSource::Inferred) => "inferred",
        None => "unknown",
    }
}

impl Answer {
    fn text(&self, out: &mut String) -> fmt::Result {
        match self {
            Self::Cone(c) => {
                writeln!(out, "seed         {} {}", c.seed_kind, c.seed)?;
                writeln!(out, "module       {}", c.module)?;
                writeln!(out, "dir          {}", c.dir)?;
                for (label, side) in [("fanin", &c.fanin), ("fanout", &c.fanout)] {
                    if let Some(s) = side {
                        s.text(label, out)?;
                    }
                }
                writeln!(out, "used_name_filter     {}", c.used_name_filter)?;
                writeln!(out, "used_inferred_hints  {}", c.used_inferred_hints)
            }
            Self::Search(f) => {
                for h in &f.hits {
                    let shown = if h.path.is_empty() { &h.leaf } else { &h.path };
                    let pin = match (&h.pin, h.pin_verified) {
                        (Some(p), true) => format!(" (pin {p})"),
                        (Some(p), false) => format!(" (pin {p}, unverified)"),
                        (None, _) => String::new(),
                    };
                    writeln!(out, "{:<6} {shown}{pin}", h.kind)?;
                }
                match (f.hits.len(), f.truncated) {
                    (0, _) => writeln!(out, "no matches"),
                    (n, true) => writeln!(out, "(the first {n} matches; --limit 0 lists all)"),
                    _ => Ok(()),
                }
            }
            Self::Stats(s) => {
                for (key, value) in [
                    ("instances", s.instances),
                    ("assigns", s.assigns),
                    ("ports", s.ports),
                    ("nets", s.nets),
                    ("pins", s.pins),
                    ("seq_count", s.seq_count),
                    ("seq_inferred_count", s.seq_inferred_count),
                    ("total_modules", s.total_modules),
                ] {
                    writeln!(out, "{key:<19} {value}")?;
                }
                writeln!(out, "children of {}", s.module)?;
                for c in &s.children {
                    writeln!(out, "  {:<17} {}", c.module, c.count)?;
                }
                Ok(())
            }
            Self::Info(Info::Instance(i)) => {
                writeln!(out, "instance     {}", i.path)?;
                writeln!(out, "module       {} ({})", i.module, i.module_kind)?;
                if let (Some(seq), Some(source)) = (i.seq, i.seq_source) {
                    writeln!(out, "seq          {seq} ({source})")?;
                }
                if let Some(kind) = &i.gate_kind {
                    let area = i.area.map_or(String::new(), |a| format!(", area {a}"));
                    writeln!(out, "liberty      {kind}{area}")?;
                }
                if let Some(span) = &i.source_span {
                    writeln!(out, "source       {span}")?;
                }
                writeln!(out, "pins")?;
                for p in &i.pins {
                    let roles = [
                        ("pg", p.roles.pg),
                        ("clock", p.roles.clock),
                        ("reset", p.roles.reset),
                        ("scan", p.roles.scan),
                    ];
                    write!(out, "  {:<8} {:<6} {:<9}", p.name, p.dir, p.source)?;
                    for (role, source) in roles {
                        if let Some(source) = source {
                            write!(out, " {role}:{source}")?;
                        }
                    }
                    write!(out, " -> {}", p.net.as_deref().unwrap_or("(none)"))?;
                    let selected = i.selected_pin.as_ref() == Some(&p.name);
                    writeln!(out, "{}", if selected { "  (selected)" } else { "" })?;
                }
                Ok(())
            }
            Self::Info(Info::Port(p)) => {
                writeln!(out, "port         {}", p.path)?;
                writeln!(out, "dir          {}", p.dir)?;
                write_range(out, p.range.as_deref(), p.width)?;
                writeln!(out, "net          {}", p.net.as_deref().unwrap_or("(none)"))
            }
            Self::Info(Info::Net(n)) => {
                writeln!(out, "net          {}", n.path)?;
                writeln!(out, "kind         {}", n.net_kind)?;
                write_range(out, n.range.as_deref(), n.width)?;
                writeln!(out, "is_port      {}", n.is_port)?;
                for (label, ends) in [("drivers", &n.drivers), ("loads", &n.loads)] {
                    writeln!(out, "{label}")?;
                    for e in ends {
                        let pin = e.pin.as_ref().map_or(String::new(), |p| format!("/{p}"));
                        writeln!(out, "  {:<6} {}{pin}", e.kind, e.name)?;
                    }
                }
                Ok(())
            }
            Self::SpiceCut(s) => s.text(out),
        }
    }
}

impl SpiceCut {
    fn text(&self, out: &mut String) -> fmt::Result {
        // Rounded to 0.001: sums of fF values carry float noise.
        let dash =
            |v: Option<f64>| v.map_or("-".to_owned(), |v| ((v * 1e3).round() / 1e3).to_string());
        writeln!(
            out,
            "deck         {}",
            self.deck_path.as_deref().unwrap_or("-")
        )?;
        writeln!(out, "title        {}", self.title.as_deref().unwrap_or("-"))?;
        writeln!(out, "module       {}", self.module)?;
        for i in &self.includes {
            let corner = i.corner.as_ref().map_or(String::new(), |c| format!(" {c}"));
            writeln!(out, "include      {}{corner} (line {})", i.path, i.line)?;
        }
        writeln!(out, "instances    {}", self.included_instances.len())?;
        for x in &self.included_instances {
            let mismatch = if x.cell_mismatch {
                ", cell mismatch"
            } else {
                ""
            };
            writeln!(
                out,
                "  {} {} -> {} (line {}{mismatch})",
                x.name, x.subckt, x.instance, x.line
            )?;
        }
        writeln!(out, "unmatched    {}", self.unmatched_instances.len())?;
        for x in &self.unmatched_instances {
            writeln!(out, "  {} {} (line {})", x.name, x.subckt, x.line)?;
        }
        writeln!(out, "cut nets     {}", self.cut_nets.len())?;
        for n in &self.cut_nets {
            let source = if n.has_source { ", source" } else { "" };
            let on = if n.on_timing_path == Some(true) {
                ", on path"
            } else {
                ""
            };
            let cap = dash(n.missing_pin_cap_ff);
            writeln!(out, "  {} (missing pin cap {cap} fF{source}{on})", n.net)?;
            for (label, pins) in [("driver", &n.excluded_drivers), ("load", &n.excluded_loads)] {
                for p in pins {
                    writeln!(out, "    {label:<6} {}/{}", p.instance, p.pin)?;
                }
            }
            for p in &n.excluded_ports {
                writeln!(out, "    port   {p}")?;
            }
        }
        writeln!(out, "cap deltas   {}", self.cap_deltas.len())?;
        for c in &self.cap_deltas {
            let on = if c.on_timing_path == Some(true) {
                ", on path"
            } else {
                ""
            };
            let res = if c.missing_res { ", missing R" } else { "" };
            writeln!(
                out,
                "  {} spef {} fF, deck {} fF, delta {} fF: {}{res}{on}",
                c.net,
                dash(Some(c.spef_cap_ff)),
                dash(c.deck_cap_ff),
                dash(c.delta_ff),
                c.status.unwrap_or("-"),
            )?;
        }
        match &self.timing_path_coverage {
            None => writeln!(out, "timing path  -"),
            Some(c) => {
                writeln!(
                    out,
                    "timing path  {}: {} -> {}, slack {} ns",
                    c.path, c.startpoint, c.endpoint, c.slack_ns
                )?;
                writeln!(
                    out,
                    "  cells      {} of {} in the deck",
                    c.cells_in_deck, c.cells
                )?;
                writeln!(
                    out,
                    "  nets       {} of {} in the deck",
                    c.nets_in_deck, c.nets
                )?;
                for cell in &c.missing_cells {
                    writeln!(out, "  missing    {cell}")?;
                }
                Ok(())
            }
        }
    }
}

impl ConeSide {
    fn text(&self, label: &str, out: &mut String) -> fmt::Result {
        writeln!(out, "{label:<12} depth {}", self.depth)?;
        for (key, names) in [
            ("instances", &self.instances),
            ("ports", &self.ports),
            ("nets", &self.nets),
            ("seq_stops", &self.seq_stops),
            ("depth_stops", &self.depth_stops),
        ] {
            writeln!(out, "  {key:<11} {}", names.len())?;
            for name in names {
                writeln!(out, "    {name}")?;
            }
        }
        let e = &self.excluded;
        let (clock, reset, scan) = (e.clock, e.reset, e.scan);
        writeln!(
            out,
            "  excluded    clock {clock}, reset {reset}, scan {scan}"
        )
    }
}

fn write_range(out: &mut String, range: Option<&str>, width: Option<u32>) -> fmt::Result {
    let width = width.map_or("?".to_owned(), |w| w.to_string());
    writeln!(out, "range        {} ({width} bits)", range.unwrap_or("-"))
}
