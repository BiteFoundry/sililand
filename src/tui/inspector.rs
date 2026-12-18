//! The Inspector panel: the selected item, the current module or the chip,
//! and a flow run's stages and log.

use std::collections::HashSet;
use std::io::BufRead;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use smol_str::SmolStr;
use unicode_width::UnicodeWidthStr;

use super::app::{App, Focus};
use super::flow_session::FlowSession;
use super::sta_state::StaState;
use super::view::{ACCENT, MUTED, cone_scope, die_field, field, heading, pins_label, um_size};
use super::waveform::VcdState;
use crate::ir::{
    BitRange, CellPinMeta, Design, DesignRef, HierarchyPath, Instance, Module, ModuleId,
    ModuleKind, NetId, NetKind, PinSource, PortConn, PortDir, SourceSpan,
};
use crate::lab::{LAB_LESSONS, LabGuide};
use crate::name::{cuts, plain, unescape_def};
use crate::phys::{DrcGeom, NetParasitics, PhysicalLayout, SpefSummary};
use crate::schematic::{CompareSummary, ConeOptions};
use crate::sim::{BitSrc, conn_bits};
use crate::spice::{CapStatus, DeckLine, PinRef};
use crate::sta::sdc::SdcIndex;
use crate::sta::sdf::SdfIndex;
use crate::sta::{
    EdgeDir, IoDelayKind, OverlaySummary, SdcConstraints, SdcTarget, SdfData, TimingExceptionKind,
    TimingPath, TimingReport,
};
use crate::vcd::{LogicVal, logic_color};

/// Log lines under the flow's stages in the Inspector.
const INSPECTOR_LOG_LINES: usize = 8;

/// Entries a list in the Inspector shows before it counts the rest.
const LIST_ROWS: usize = 200;

/// What the Inspector's item lines depend on: selection, whether it reads the
/// Gate netlist, level, layout, shared analysis overlay generation, the
/// VCD cursor's tick, the lab missions done, and the pin Search named.
pub(super) type InspectorKey = (
    Option<DesignRef>,
    bool,
    HierarchyPath,
    u64,
    u64,
    Option<u64>,
    u8,
    Option<(SmolStr, bool)>,
);

/// The Inspector's lines, wrapped to the width they were made for: the lab
/// card and item lines, which follow the VCD cursor, then the cone, compare,
/// RC, STA, DRC and analysis lines, which do not.
pub(in crate::tui) struct InspectorCache {
    key: InspectorKey,
    width: u16,
    item: Vec<Line<'static>>,
    rest: Vec<Line<'static>>,
    /// The row in `rest` of each stage of the active timing path.
    stages: Vec<usize>,
}

/// A stage's raw report lines, opened with `Enter` in the Inspector and
/// read off the UI thread; `rx` until the read ends.
pub(in crate::tui) struct Preview {
    path: usize,
    stage: usize,
    first: u32,
    read: Read,
    rx: Option<Receiver<Read>>,
}

/// Numbered raw lines, or why there are none.
type Read = Result<Vec<(u32, String)>, String>;

impl Preview {
    /// Reads lines `want` of the report: a file on a thread, the lab's
    /// report from memory; a report given as a string has none to read.
    fn open(report: &TimingReport, lab: bool, path: usize, stage: usize, want: Vec<u32>) -> Self {
        let first = want.first().copied().unwrap_or(0);
        let mut v = Preview {
            path,
            stage,
            first,
            read: Err("No report line for this stage".into()),
            rx: None,
        };
        if want.is_empty() {
            return v;
        }
        match &report.source_path {
            Some(file) => {
                let (tx, rx) = mpsc::channel();
                let file = Arc::clone(file);
                std::thread::spawn(move || {
                    let read = crate::io::open_buf_maybe_gz(&file)
                        .and_then(|r| pick_lines(r, &want))
                        .map_err(|e| format!("{}: {e}", base(&file)));
                    let _ = tx.send(read);
                });
                v.rx = Some(rx);
            }
            None if lab => {
                v.read = pick_lines(crate::lab::ALU_TIMING_RPT.as_bytes(), &want)
                    .map_err(|e| e.to_string());
            }
            None => {
                let name = base(Path::new(report.source.as_str()));
                v.read = Err(format!("{name}:{first} (in-memory source)"));
            }
        }
        v
    }

    fn lines(&self) -> Vec<Line<'static>> {
        if self.rx.is_some() {
            return vec![Line::from(format!("   Loading line {}...", self.first)).fg(MUTED)];
        }
        match &self.read {
            Ok(rows) => (rows.iter())
                .map(|(n, text)| Line::from(format!("   {n:>5}│ {text}")).fg(ACCENT))
                .collect(),
            Err(e) => vec![Line::from(format!("   {e}")).fg(Color::Red)],
        }
    }
}

/// Lines `want` (1-based, ascending) of `reader`, read no further than the
/// last, with tabs as spaces and other control characters escaped.
fn pick_lines(reader: impl BufRead, want: &[u32]) -> std::io::Result<Vec<(u32, String)>> {
    let last = want.last().copied().unwrap_or(0);
    let mut out = Vec::new();
    for (n, row) in (1..=last).zip(reader.split(b'\n')) {
        let row = row?;
        if want.contains(&n) {
            out.push((n, printable(&String::from_utf8_lossy(&row))));
        }
    }
    if out.len() < want.len() {
        return Err(std::io::Error::other(format!("no line {last}")));
    }
    Ok(out)
}

fn printable(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\t' => out.push_str("    "),
            '\r' | '\n' => {}
            c if c.is_control() => out.extend(c.escape_default()),
            c => out.push(c),
        }
    }
    out
}

impl App {
    /// The Inspector in `area`, wrapped to its width and scrolled: only the
    /// rows on screen are handed on.
    pub(super) fn render_inspector(&mut self, frame: &mut Frame, area: Rect) {
        let title = if self.lab_guide.is_some() {
            " Inspector [DEMO] "
        } else {
            " Inspector "
        };
        let block = self.pane_block(Focus::Inspector, title);
        let rows = block.inner(area);
        self.refresh_inspector(rows.width);
        // The cross-section follows its cursor, the flow its log, every frame.
        let mut live = self.xsec_lines();
        if let Some(flow) = &self.flow {
            live.extend(flow_lines(flow, self.layout.phys.is_some()));
        }
        let live = wrap(live, rows.width);
        let cache = self.inspector_cache.as_ref().expect("refreshed above");
        let total = cache.item.len() + cache.rest.len() + live.len();
        self.inspector_scroll.fit(total, rows.height);
        let shown = self.inspector_scroll.shown(total);
        // In focus, the first stage on screen is the one `Enter` opens.
        let top = cache.item.len();
        self.inspector_stage = (self.focus == Focus::Inspector)
            .then(|| {
                cache
                    .stages
                    .iter()
                    .position(|&r| shown.contains(&(top + r)))
            })
            .flatten();
        let marked = self.inspector_stage.map(|s| top + cache.stages[s]);
        let lines: Vec<Line<'static>> = (cache.item.iter().chain(&cache.rest).chain(&live))
            .enumerate()
            .skip(shown.start)
            .take(shown.len())
            .map(|(row, line)| match marked == Some(row) {
                true => line.clone().reversed(),
                false => line.clone(),
            })
            .collect();
        frame.render_widget(Paragraph::new(lines).block(block), area);
    }

    /// Makes the item lines again for a new selection, level, layout or VCD
    /// time, and the others only when what they show changed.
    fn refresh_inspector(&mut self, width: u16) {
        let key = (
            self.selected,
            self.inspect_gate(),
            self.path.clone(),
            self.layout.overview_gen,
            self.overlay_gen,
            self.vcd.as_ref().map(VcdState::cursor_time),
            self.lab_missions_done,
            self.selected_pin.clone(),
        );
        let cache = self.inspector_cache.take();
        let same = |c: &InspectorCache| {
            (c.key.0, c.key.1, &c.key.2, c.key.3) == (key.0, key.1, &key.2, key.3)
        };
        // A new item shows from its top; new overlays or VCD times on it
        // keep the place.
        if !cache.as_ref().is_some_and(same) {
            self.inspector_scroll.at = 0;
        }
        let rest =
            cache.filter(|c| same(c) && c.width == width && (c.key.4, c.key.6) == (key.4, key.6));
        if rest
            .as_ref()
            .is_some_and(|c| c.key.5 == key.5 && c.key.7 == key.7)
        {
            self.inspector_cache = rest;
            return;
        }
        let done = self.lab_missions_done;
        let mut item = (self.lab_guide).map_or_else(Vec::new, |g| lab_guide_lines(g, done));
        item.extend(self.item_lines());
        let (rest, stages) = match rest {
            Some(c) => (c.rest, c.stages),
            None => {
                let mut lines = self.focus_lines();
                lines.extend(self.cone_lines());
                lines.extend(self.compare_lines());
                lines.extend(self.rc_lines());
                let (at, mut stages) = (lines.len(), Vec::new());
                lines.extend(self.sta_lines(&mut stages));
                stages.iter_mut().for_each(|r| *r += at);
                lines.extend(self.drc_lines());
                lines.extend(self.analysis_lines());
                lines.extend(self.spice_lines());
                wrap_marked(lines, width, &stages)
            }
        };
        self.inspector_cache = Some(InspectorCache {
            key,
            width,
            item: wrap(item, width),
            rest,
            stages,
        });
    }

    /// Opens the raw report lines of the stage marked in the Inspector, or
    /// closes them when open; false when no stage is marked.
    pub(super) fn toggle_preview(&mut self) -> bool {
        let (Some(stage), Some(sta)) = (self.inspector_stage, &self.sta) else {
            return false;
        };
        let (Some(report), Some(p)) = (&sta.bundle.timing, sta.active_timing_path()) else {
            return false;
        };
        let Some(pt) = p.data_points.get(stage) else {
            return false;
        };
        let path = sta.active_path;
        let open = self.preview.as_ref().map(|v| (v.path, v.stage));
        self.preview = if open == Some((path, stage)) {
            None
        } else {
            let value = (sta.active_audit())
                .and_then(|a| a.data_points.get(stage))
                .map_or(0, |q| q.value_line);
            let mut want: Vec<u32> = [pt.line, value].into_iter().filter(|&l| l > 0).collect();
            want.dedup();
            let lab = self.lab_guide.is_some();
            Some(Preview::open(report, lab, path, stage, want))
        };
        self.bump_inspector_overlay();
        true
    }

    /// Takes a raw-line read that has ended; true when it did.
    pub fn poll_preview(&mut self) -> bool {
        let Some(v) = &mut self.preview else {
            return false;
        };
        let Some(rx) = &v.rx else {
            return false;
        };
        v.read = match rx.try_recv() {
            Ok(read) => read,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err("The read stopped".into()),
        };
        v.rx = None;
        self.bump_inspector_overlay();
        true
    }

    pub(in crate::tui) fn preview_pending(&self) -> bool {
        self.preview.as_ref().is_some_and(|v| v.rx.is_some())
    }

    /// The selected item, the current module, or the chip of a lone layout.
    fn item_lines(&self) -> Vec<Line<'static>> {
        if let Some(phys) = &self.layout.phys {
            match self.selected {
                Some(DesignRef::PhysicalCell(id)) => {
                    let mut lines = phys_cell_lines(phys, id);
                    lines.extend(self.pin_line());
                    return lines;
                }
                Some(DesignRef::PhysicalNet(id)) => return phys_net_lines(phys, id),
                _ if self.design.is_none() => return chip_lines(phys),
                _ => {}
            }
        }
        if self.design.is_none() {
            return Vec::new();
        }
        let (design, shown, _) = self.inspected_design();
        let module = design.module(shown);
        let mut out = Vec::new();
        match self.selected {
            Some(DesignRef::Instance(mod_id, id)) => {
                // A layout click in Split can select an item of the top while
                // a submodule is shown, so each reference names its module.
                let inst = design.module(mod_id).instance(id);
                let child = design.module(inst.module_id);
                out.push(heading("Instance", &inst.name));
                let mut kind = match child.kind {
                    ModuleKind::PrimitiveGate(gate) => format!("{gate:?} gate"),
                    kind => format!("{kind:?}"),
                };
                if let Some(pins) = pins_label(hint_sources(design, child)) {
                    kind.push_str(&format!(", pins: {pins}"));
                }
                out.push(field("Module", format!("{} ({kind})", child.name)));
                if let Some((seq, PinSource::Inferred)) = design.effective_seq(child.id) {
                    out.push(field("Seq", format!("{seq:?} (est)")));
                }
                if let Some(cell) = design.cell_meta(inst.module_id) {
                    if let Some(area) = cell.area {
                        out.push(field("Area", format!("{area:.3}")));
                    }
                    let functions: Vec<String> = cell
                        .pins
                        .iter()
                        .filter(|p| p.dir == PortDir::Output)
                        .filter_map(|p| Some(format!("{} = {}", p.name, p.function.as_ref()?)))
                        .collect();
                    if !functions.is_empty() {
                        out.push(field("Function", functions.join(", ")));
                    }
                    if let Some(seq) = cell.seq {
                        out.push(field("Seq", format!("{seq:?}")));
                    }
                }
                out.push(field("Source", source(inst.source_span.as_ref())));
                out.push(Line::from(format!("Ports ({})", inst.connections.len())).bold());
                let pin = self.selected_pin.as_ref().map(|p| p.0.as_str());
                let mut marked = false;
                for conn in &inst.connections {
                    let port = conn_port(child, conn);
                    let dir = port.map(|p| design.effective_pin_dir(child.id, &p.name, p.dir));
                    let label = conn_label(child, conn);
                    let here = pin == Some(label.as_str());
                    marked |= here;
                    let mut spans = vec![Span::raw(format!(
                        " {} {label} ─ {}",
                        dir_glyph(dir.map(|d| d.0)),
                        conn.expr
                    ))];
                    // The value beside its net, before the tags, so it stays on the row.
                    if let Some(val) = self.pin_value(design, mod_id, inst, conn) {
                        let color = vcd_color(&val);
                        spans.push(Span::styled(format!(" ={}", val.format_compact()), color));
                    }
                    let mut tags = String::new();
                    if let Some(pin) = cell_pin(design, inst, conn) {
                        if pin.is_clock {
                            tags.push_str(" [CLK]");
                        }
                        if pin.is_pg {
                            tags.push_str(" [PG]");
                        }
                        if let Some(pf) = pin.capacitance_pf {
                            tags.push_str(&format!(" Cap {}", cap(pf)));
                        }
                    }
                    if let Some(p) = port.filter(|_| design.pin_hints.is_some()) {
                        let roles = design.effective_pin_roles(child.id, &p.name);
                        let sources = [
                            (dir.and_then(|d| d.1), ""),
                            (roles.clock, "CLK "),
                            (roles.pg, "PG "),
                        ];
                        for (src, role) in sources {
                            if let Some(src) = hint_tag(src) {
                                tags.push_str(&format!(" [{role}{src}]"));
                            }
                        }
                    }
                    spans.push(Span::raw(tags));
                    if here {
                        spans.push(Span::raw(" ◀"));
                        out.push(Line::from(spans).bold());
                    } else {
                        out.push(Line::from(spans));
                    }
                }
                if !marked {
                    out.extend(self.pin_line());
                }
                let nets: HashSet<_> = inst.connections.iter().flat_map(|c| &c.net_ids).collect();
                out.push(field("Nets", format!("{} connected", nets.len())));
            }
            Some(DesignRef::Net(mod_id, id)) => {
                let module = design.module(mod_id);
                let net = module.net(id);
                out.push(heading("Net", &net.name));
                out.push(field("Range", range(net.range.as_ref())));
                out.extend(self.vcd_value_line(DesignRef::Net(mod_id, id)));
                let kind = match net.kind {
                    NetKind::Wire => None,
                    NetKind::Supply0 => Some("supply0"),
                    NetKind::Supply1 => Some("supply1"),
                    NetKind::Tri => Some("tri"),
                };
                if let Some(kind) = kind {
                    out.push(field("Kind", kind.to_string()));
                }
                // Liberty input capacitance of the pins this net drives, and
                // how many of them the library gives one.
                let caps: Vec<Option<f64>> = (module.instances.iter())
                    .flat_map(|inst| {
                        let conns = inst.connections.iter().filter(|c| c.net_ids.contains(&id));
                        conns.filter_map(|c| cell_pin(design, inst, c))
                    })
                    .filter(|p| p.dir == PortDir::Input)
                    .map(|p| p.capacitance_pf)
                    .collect();
                let known: Vec<f64> = caps.iter().flatten().copied().collect();
                if !known.is_empty() {
                    let part = if known.len() < caps.len() {
                        format!(" ({}/{})", known.len(), caps.len())
                    } else {
                        String::new()
                    };
                    out.push(field(
                        "Pin Load",
                        format!("{}{part}", cap(known.iter().sum())),
                    ));
                }
                let port = net.is_port.then(|| format!("port {}", net.name));
                let pins = (module.instances.iter()).flat_map(|inst| {
                    let on = inst
                        .connections
                        .iter()
                        .filter(move |c| c.net_ids.contains(&id));
                    on.map(move |conn| (inst, conn))
                });
                let assigns = (module.assigns.iter())
                    .filter(|a| a.lhs_nets.contains(&id) || a.rhs_nets.contains(&id));
                let total =
                    usize::from(port.is_some()) + pins.clone().count() + assigns.clone().count();
                out.push(Line::from(format!("Endpoints ({total})")).bold());
                let ends = port
                    .into_iter()
                    .chain(pins.map(|(inst, conn)| {
                        let child = design.module(inst.module_id);
                        format!("{}.{}", inst.name, conn_label(child, conn))
                    }))
                    .chain(assigns.map(|a| format!("assign {} = {}", a.lhs_expr, a.rhs_expr)));
                out.extend(ends.take(LIST_ROWS).map(|e| Line::from(format!(" {e}"))));
                out.extend(more(total));
            }
            Some(DesignRef::Port(mod_id, id)) => {
                let port = design.module(mod_id).port(id);
                out.push(heading("Port", &port.name));
                out.push(field("Dir", format!("{:?}", port.dir)));
                out.push(field("Range", range(port.range.as_ref())));
                out.extend(self.vcd_value_line(DesignRef::Port(mod_id, id)));
            }
            Some(DesignRef::PhysicalCell(id)) => {
                out.push(heading("Physical Cell", &format!("#{id}")));
            }
            Some(DesignRef::PhysicalNet(id)) => {
                out.push(heading("Physical Net", &format!("#{id}")));
            }
            Some(DesignRef::Module(_)) | None => {
                out.push(heading("Module", &module.name));
                out.push(field("Source", source(module.source_span.as_ref())));
                let count = |dir| module.ports.iter().filter(|p| p.dir == dir).count();
                out.push(field(
                    "Ports",
                    format!(
                        "{} in / {} out / {} inout",
                        count(PortDir::Input),
                        count(PortDir::Output),
                        count(PortDir::InOut)
                    ),
                ));
                out.push(field("Instances", module.instances.len().to_string()));
                let (lef, est) = design.pin_hint_counts();
                if (lef, est) != (0, 0) {
                    out.push(field("Pins", format!("{lef} LEF, {est} est")));
                }
                let areas: Vec<f64> = (module.instances.iter())
                    .filter_map(|i| design.cell_meta(i.module_id)?.area)
                    .collect();
                if !areas.is_empty() {
                    out.push(field(
                        "Cell Area",
                        format!(
                            "{:.3} ({}/{} cells)",
                            areas.iter().sum::<f64>(),
                            areas.len(),
                            module.instances.len()
                        ),
                    ));
                }
                out.push(field("Nets", module.nets.len().to_string()));
                out.push(field("Assigns", module.assigns.len().to_string()));
                if let Some(vcd) = &self.vcd {
                    let link = vcd.link(self.inspect_gate());
                    let title = if self.sandbox.is_some() {
                        "Sandbox VCD (ideal)"
                    } else {
                        "VCD"
                    };
                    out.push(Line::from(title).bold());
                    out.push(field("Time", vcd.data.format_time(vcd.cursor_time())));
                    out.push(field("Matched", format!("{} signals", link.matched.len())));
                }
                let diags = &design.diagnostics;
                if !diags.is_empty() {
                    out.push(
                        Line::from(format!("Diagnostics ({})", diags.len()))
                            .fg(Color::Yellow)
                            .bold(),
                    );
                    let shown = diags.iter().take(LIST_ROWS);
                    out.extend(shown.map(|d| Line::from(super::describe(d))));
                    out.extend(more(diags.len()));
                }
            }
        }
        out
    }
}

impl App {
    /// `Value @ <time>` of a port or net the VCD matches.
    fn vcd_value_line(&self, sel: DesignRef) -> Option<Line<'static>> {
        let vcd = self.vcd.as_ref()?;
        let m = vcd.link(self.inspect_gate()).matched_for(sel)?;
        let (now, val) = (
            vcd.cursor_time(),
            vcd.data.value_at(m.series, vcd.cursor_time()),
        );
        let text = match val.width() {
            0 | 1 => val.format_compact().to_string(),
            _ => format!("{} ({})", val.format_compact(), val.format_binary()),
        };
        Some(Line::from(vec![
            Span::styled(format!("Value @ {}: ", vcd.data.format_time(now)), MUTED),
            Span::styled(text, vcd_color(&val)),
        ]))
    }

    /// The VCD value on pin `conn` of `inst` in module `mod_id` when it is the
    /// module shown: the child's own dumped pin, else the net the expression
    /// names, else one constant bit of a net; none for other expressions.
    fn pin_value(
        &self,
        design: &Design,
        mod_id: ModuleId,
        inst: &Instance,
        conn: &PortConn,
    ) -> Option<LogicVal> {
        let vcd = self.vcd.as_ref()?;
        let gate = self.inspect_gate();
        let link = vcd.link(gate);
        if mod_id != self.design_of(gate).1 {
            return None;
        }
        let (data, now) = (&vcd.data, vcd.cursor_time());
        let pin = conn_label(design.module(inst.module_id), conn);
        let target = data.find_scope(&link.target_scope);
        let is_pin = |s: &&crate::vcd::VcdSignal| {
            s.name == pin
                && target.is_some_and(|t| data.scope_parent(s.scope()) == Some(t))
                && *data.scope_name(s.scope()) == inst.name
        };
        let dumped = match &vcd.scope_index {
            Some(index) => (index.get(&(SmolStr::new(&pin), inst.name.clone())))
                .into_iter()
                .flatten()
                .filter_map(|&i| data.signals().get(i))
                .find(is_pin),
            None => data.signals().iter().find(is_pin),
        };
        if let Some(sig) = dumped {
            return Some(data.value_at(sig.series, now));
        }
        let module = design.module(mod_id);
        let net_value = |id: NetId| {
            let series = link.series_for(DesignRef::Net(mod_id, id))?;
            Some(data.value_at(series, now))
        };
        let expr = conn.expr.trim();
        let expr = expr.strip_prefix('\\').unwrap_or(expr);
        if let Some(id) = module.find_net(expr) {
            return net_value(id);
        }
        // A bit, a slice or a concatenation; a constant such as `1'b1` has a
        // value only in the sandbox, which drives it, never in a dump.
        let bits = conn_bits(conn.expr.trim(), module).ok()?;
        let mut text = String::new();
        for b in bits.iter().rev() {
            text.push(match *b {
                BitSrc::Net(id, off) => net_value(id)?.bit_at(off)?.format_binary().pop()?,
                BitSrc::K(k) if self.sandbox.is_some() => k.to_char(),
                BitSrc::K(_) => return None,
            });
        }
        (!bits.is_empty()).then(|| LogicVal::from_bits(&text, bits.len() as u32))
    }
}

/// The colour of a VCD value's state.
fn vcd_color(val: &LogicVal) -> Style {
    let c = logic_color(val.bit_state());
    Style::new().fg(Color::Rgb(c.r, c.g, c.b))
}

/// The selected item by the names STA files give it.
struct StaTarget {
    /// Instance path and name, `/`-separated.
    name: String,
    /// Direction of a top port, which `all_inputs` / `all_outputs` reach.
    dir: Option<PortDir>,
    /// An instance or placed cell, whose SDF IOPATHs apply; else a net or port.
    cell: bool,
    /// `(instance, pin)` ends of a net, `("PIN", port)` for a top port.
    pins: Vec<(SmolStr, SmolStr)>,
}

impl App {
    /// The SPEF parasitics of the selected net, or the extracted nets and
    /// the hottest ones with the module or chip shown, after any item lines.
    fn rc_lines(&self) -> Vec<Line<'static>> {
        let Some(spef) = &self.spef else {
            return Vec::new();
        };
        let design = || self.inspected_design().0;
        let (name, hit) = match self.selected {
            Some(DesignRef::Net(m, id)) => self.rc_net(spef, m, &design().module(m).net(id).name),
            Some(DesignRef::Port(m, id)) => self.rc_net(spef, m, &design().module(m).port(id).name),
            Some(DesignRef::PhysicalNet(id)) => {
                let Some(n) = self.layout.phys.as_ref().and_then(|p| p.net(id)) else {
                    return Vec::new();
                };
                (n.net_name.to_string(), spef.lookup_index(&n.net_name))
            }
            Some(DesignRef::Module(_)) | None => return self.rc_here(spef),
            Some(DesignRef::Instance(..) | DesignRef::PhysicalCell(_)) => return Vec::new(),
        };
        let title = format!("{name}{}", spef_notes(spef));
        let mut out = vec![Line::default(), heading("SPEF RC", &title)];
        let Some(i) = hit else {
            out.push(Line::from("Not in the SPEF").fg(MUTED));
            return out;
        };
        let p = &spef.nets[i];
        if p.net_name != name {
            out.push(field("Matched", p.net_name.to_string()));
        }
        // Read from its *D_NET: the net and C; ΣR, the estimate and the
        // rank are derived, and without *RES there is no R to derive from.
        if p.line > 0 {
            let at = (spef.source_path()).map_or_else(
                || format!("line {}", p.line),
                |f| format!("{}:{}", base(f), p.line),
            );
            out.push(field("*D_NET", at));
        }
        let res = spef.net_has_res(i);
        let derived = |text: String| if res { text } else { "-".to_string() };
        out.push(field("Cap", format!("{:.1} fF", p.total_cap_ff)));
        out.push(field("ΣR", derived(format!("{:.1} Ω", p.total_res_ohm))));
        out.push(field(
            "0.5ΣR·C est",
            derived(format!("{:.1} ps", p.elmore_ps)),
        ));
        out.push(field("Rank", derived(format!("{:.0}%", p.rank_pct))));
        out
    }

    /// The SPEF overview; inside a submodule of the RTL, its count and
    /// hottest nets are those below it.
    fn rc_here(&self, spef: &SpefSummary) -> Vec<Line<'static>> {
        let path = &self.path.0;
        if self.design.is_none() || self.inspect_gate() || path.is_empty() {
            return rc_overview(spef);
        }
        // Each instance's own name, so an escaped `/` stays in its segment.
        let segs: Vec<String> = (1..=path.len())
            .filter_map(|n| self.instance_at(&path[..n]))
            .map(|i| plain(&i.name).into_owned())
            .collect();
        let below = |net: &str| {
            let (mut start, mut at) = (0, cuts(net, spef.divider));
            segs.iter().all(|seg| {
                let Some(cut) = at.next() else { return false };
                let same = unescape_def(&net[start..cut]) == seg.as_str();
                start = cut + spef.divider.len_utf8();
                same
            })
        };
        let (mut matched, mut hot) = (0, Vec::with_capacity(3));
        for (i, p) in (spef.nets.iter().enumerate()).filter(|(_, p)| below(&p.net_name)) {
            if hot.len() < 3 {
                hot.push((i, p));
            }
            matched += 1;
        }
        let prefix = segs.join("/");
        let mut out = rc_summary(
            spef,
            format!("{matched} of {} extracted", spef.nets.len()),
            format!("Hottest in {prefix} (0.5ΣRC est)"),
            &hot,
        );
        if matched == 0 {
            out.push(Line::from(format!(" (none under {prefix})")).fg(MUTED));
        }
        out
    }

    /// The DRC report's counts, then the violation `(` / `)` picked: its
    /// rule, description, geometry and chip bounds, after any item lines.
    fn drc_lines(&self) -> Vec<Line<'static>> {
        let Some(drc) = &self.layout.drc else {
            return Vec::new();
        };
        let n = drc.violations.len();
        let mut out = vec![Line::default(), heading("DRC", &drc.cell_name)];
        if n == 0 {
            out.push(Line::from("0 violations (clean)"));
            return out;
        }
        let count = |k: usize, what: &str| format!("{k} {what}{}", if k == 1 { "" } else { "s" });
        let overlay = if self.layout.drc_visible { "on" } else { "off" };
        out.push(Line::from(format!(
            "{}, {}, overlay {overlay}",
            count(n, "violation"),
            count(drc.rules.len(), "rule")
        )));
        let Some((i, v)) = (self.layout.drc_cursor).and_then(|i| Some((i, drc.violations.get(i)?)))
        else {
            return out;
        };
        out.push(field("Violation", format!("#{}/{n}", i + 1)));
        if let Some(rule) = drc.rule(v) {
            out.push(field("Rule", rule.name.to_string()));
            out.extend(
                rule.description
                    .lines()
                    .map(|l| Line::from(format!(" {l}"))),
            );
        }
        out.push(field(
            "Kind",
            match &v.geom {
                DrcGeom::Box(_) => "Box".to_string(),
                DrcGeom::Polygon(pts) => format!("Polygon ({} pts)", pts.len()),
                DrcGeom::Edges(edges) => format!("Edges ({} segs)", edges.len()),
            },
        ));
        let b = v.bbox_um;
        out.push(field(
            "At",
            format!(
                "({:.3}, {:.3})..({:.3}, {:.3}) μm",
                b.min_x, b.min_y, b.max_x, b.max_y
            ),
        ));
        out.push(field("Size", um_size(b)));
        out
    }

    /// Net `name` of module `m` by its SPEF name under the instance path on
    /// screen, else as given.
    fn rc_net(&self, spef: &SpefSummary, m: ModuleId, name: &str) -> (String, Option<usize>) {
        let div = spef.divider;
        let full = (self.hier_prefix_by(m, div))
            .map_or_else(|| name.to_string(), |p| format!("{p}{div}{name}"));
        let hit = spef.lookup_index(&full).or_else(|| spef.lookup_index(name));
        (full, hit)
    }

    /// The active timing path, then the SDC constraints and SDF delays of
    /// the selected item, after any item lines, early returns included.
    fn sta_lines(&self, stages: &mut Vec<usize>) -> Vec<Line<'static>> {
        let Some(sta) = &self.sta else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if let (Some(report), Some(path)) = (&sta.bundle.timing, sta.active_timing_path()) {
            out.extend(self.path_lines(sta, report, path, stages));
        }
        let target = self.sta_target();
        if let (Some(sdc), Some(index)) = (&sta.bundle.sdc, &sta.sdc_index) {
            out.extend(sdc_lines(sdc, index, target.as_ref()));
        }
        if let (Some((sdf, index)), Some(target)) = (sta.sdf(), &target) {
            out.extend(sdf_lines(sdf, index, target));
        }
        out
    }

    fn sta_target(&self) -> Option<StaTarget> {
        let target = |name, dir, cell, pins| StaTarget {
            name,
            dir,
            cell,
            pins,
        };
        let selected = self.selected?;
        let design = || self.inspected_design().0;
        // Only SDF delays name a net by its pins.
        let sdf = self.sta.as_ref().is_some_and(|s| s.bundle.sdf.is_some());
        let net_pins = |m, id| {
            if sdf {
                self.net_pins(m, id)
            } else {
                Vec::new()
            }
        };
        let is_top = |m| {
            let (_, shown, gate) = self.inspected_design();
            m == if gate { shown } else { self.top }
        };
        Some(match selected {
            DesignRef::PhysicalCell(id) => {
                let c = self.layout.phys.as_ref()?.component(id)?;
                target(c.inst_name.to_string(), None, true, Vec::new())
            }
            DesignRef::PhysicalNet(id) => {
                let n = self.layout.phys.as_ref()?.net(id)?;
                target(n.net_name.to_string(), None, false, n.pins.clone())
            }
            DesignRef::Instance(m, id) => {
                let name = &design().module(m).instance(id).name;
                target(self.hier_name(m, name), None, true, Vec::new())
            }
            DesignRef::Port(m, id) => {
                let module = design().module(m);
                let port = module.port(id);
                let pins = (module.find_net(&port.name)).map_or_else(Vec::new, |n| net_pins(m, n));
                let dir = is_top(m).then_some(port.dir);
                target(self.hier_name(m, &port.name), dir, false, pins)
            }
            DesignRef::Net(m, id) => {
                let module = design().module(m);
                let net = module.net(id);
                let dir = (is_top(m) && net.is_port)
                    .then(|| module.find_port(&net.name))
                    .flatten()
                    .map(|p| module.port(p).dir);
                target(self.hier_name(m, &net.name), dir, false, net_pins(m, id))
            }
            DesignRef::Module(_) => return None,
        })
    }

    /// The instance path to items of module `m`: the path on screen when `m`
    /// is the module shown below the top, else none, as a layout click in
    /// Split selects items of the top at any level.
    fn hier_prefix(&self, m: ModuleId) -> Option<String> {
        self.hier_prefix_by(m, '/')
    }

    /// [`Self::hier_prefix`] with the instance names joined by `sep`.
    fn hier_prefix_by(&self, m: ModuleId, sep: char) -> Option<String> {
        (!self.inspect_gate() && m == self.module_id() && !self.path.0.is_empty())
            .then(|| self.path_names(sep))
    }

    fn hier_name(&self, m: ModuleId, name: &str) -> String {
        self.hier_prefix(m)
            .map_or_else(|| name.to_string(), |p| format!("{p}/{name}"))
    }

    /// The `(instance, pin)` ends of net `id` of module `m`, as SDF
    /// INTERCONNECTs name them.
    fn net_pins(&self, m: ModuleId, id: NetId) -> Vec<(SmolStr, SmolStr)> {
        let design = self.inspected_design().0;
        let module = design.module(m);
        let mut pins = Vec::new();
        for inst in &module.instances {
            let mut on = (inst.connections.iter())
                .filter(|c| c.net_ids.contains(&id))
                .peekable();
            if on.peek().is_none() {
                continue;
            }
            let child = design.module(inst.module_id);
            let name = SmolStr::from(self.hier_name(m, &inst.name));
            for conn in on {
                pins.push((name.clone(), SmolStr::from(conn_label(child, conn))));
            }
        }
        let net = module.net(id);
        if net.is_port {
            let owner = self
                .hier_prefix(m)
                .map_or_else(|| "PIN".into(), SmolStr::from);
            pins.push((owner, net.name.clone()));
        }
        pins
    }
}

impl App {
    /// `Pin` for the pin Search named when no row of the item shows it.
    fn pin_line(&self) -> Option<Line<'static>> {
        let (pin, verified) = self.selected_pin.as_ref()?;
        let unverified = if *verified { "" } else { " (unverified)" };
        Some(field("Pin", format!("{pin}{unverified}")))
    }

    /// Whether the Inspector reads the Gate netlist: for its selection, or
    /// with nothing selected, while the active pane shows it.
    pub(super) fn inspect_gate(&self) -> bool {
        self.compare.as_ref().is_some_and(|c| match self.selected {
            Some(_) => c.selected_is_gate,
            None => self.is_gate_pane(self.right_active()),
        })
    }

    /// The design the Inspector reads, the module of it shown, and whether
    /// it is the Gate netlist.
    fn inspected_design(&self) -> (&Design, ModuleId, bool) {
        let gate = self.inspect_gate();
        let (design, module) = self.design_of(gate);
        (design, module, gate)
    }

    /// The cone of the design inspected: each side's cells, nets, depth,
    /// flip-flops it stops at and ports it reaches.
    fn cone_lines(&self) -> Vec<Line<'static>> {
        let gate = self.inspect_gate();
        let Some(cone) = self.cone_of(gate) else {
            return Vec::new();
        };
        let module = self.design_of(gate).0.module(cone.module_id);
        // The first names in order, the rest counted.
        let sorted = |mut names: Vec<&str>| {
            let total = names.len();
            if total > LIST_ROWS {
                names.select_nth_unstable(LIST_ROWS);
                names.truncate(LIST_ROWS);
            }
            names.sort_unstable();
            let mut text = names.join(", ");
            if total > LIST_ROWS {
                text.push_str(&format!(", … {} more", total - LIST_ROWS));
            }
            text
        };
        let sides = [
            (
                cone.dir.has_fanin(),
                "Fanin",
                cone.fanin_instances.len(),
                cone.fanin_nets.len(),
                cone.fanin_depth,
                [&cone.fanin_seq_stops, &cone.fanin_depth_stops],
                &cone.fanin_ports,
                cone.fanin_excluded,
            ),
            (
                cone.dir.has_fanout(),
                "Fanout",
                cone.fanout_instances.len(),
                cone.fanout_nets.len(),
                cone.fanout_depth,
                [&cone.fanout_seq_stops, &cone.fanout_depth_stops],
                &cone.fanout_ports,
                cone.fanout_excluded,
            ),
        ];
        let mut out = vec![Line::default(), Line::from("Logic Cone").bold()];
        let options = cone.options;
        if options != ConeOptions::default() || cone.used_inferred_hints {
            let mut scope = cone_scope(options);
            for (on, note) in [
                (cone.used_name_filter, " (name est)"),
                (cone.used_inferred_hints, " (pins est)"),
                (options.max_depth == Some(0), " (assign only)"),
            ] {
                if on {
                    scope.push_str(note);
                }
            }
            out.push(field("Scope", scope));
        }
        let sides = sides.into_iter().filter(|s| s.0);
        for (_, side, cells, nets, depth, ends, ports, skipped) in sides {
            out.push(field(
                side,
                format!("{cells} cells, {nets} nets, depth {depth}"),
            ));
            for (stops, tag) in ends.into_iter().zip([" [FF]", " [Depth]"]) {
                if !stops.is_empty() {
                    let names = stops.iter().map(|&i| module.instance(i).name.as_str());
                    out.push(field(tag, sorted(names.collect())));
                }
            }
            if !ports.is_empty() {
                let names = ports.iter().map(|&p| module.port(p).name.as_str());
                out.push(field(" Ports", sorted(names.collect())));
            }
            let counts = [
                (skipped.clock, "clock"),
                (skipped.reset, "reset"),
                (skipped.scan, "scan"),
            ];
            let counts: Vec<String> = (counts.into_iter())
                .filter(|(n, _)| *n > 0)
                .map(|(n, role)| format!("{n} {role}"))
                .collect();
            if !counts.is_empty() {
                out.push(field(" Skipped", counts.join(", ")));
            }
        }
        out
    }

    /// The focus the inspected design's schematic shows: its boxes, or its
    /// cluster cards with the clicked one's cells, worst path and RC.
    fn focus_lines(&self) -> Vec<Line<'static>> {
        let gate = self.inspect_gate();
        let Some(meta) = [false, true]
            .into_iter()
            .filter(|&right| self.is_gate_pane(right) == gate)
            .find_map(|right| self.focus_meta(right))
        else {
            return Vec::new();
        };
        let head = if meta.cards.is_empty() {
            "Focus"
        } else {
            "Cluster Cards"
        };
        let mut out = vec![Line::default(), Line::from(head).bold()];
        if !meta.label.is_empty() {
            out.push(field("View", meta.label.clone()));
        }
        if let Some(c) = meta.compact {
            let left_out = match c.omitted_loads {
                0 => String::new(),
                n => format!(", {n} side loads left out"),
            };
            out.push(field("Boxes", format!("{}{left_out}", c.nodes)));
        }
        if !meta.cards.is_empty() {
            out.push(field(
                "Cards",
                format!("{} at depth {}", meta.cards.len(), meta.depth),
            ));
        }
        let Some(card) = meta.selected_card.and_then(|i| meta.cards.get(i)) else {
            return out;
        };
        out.push(field("Card", card.label.to_string()));
        out.push(field(
            "Cells",
            format!("{} ({} sequential)", card.cell_count, card.seq_count),
        ));
        if let (Some(slack), Some(rank)) = (card.worst_slack_ns, card.worst_path_rank) {
            let timing = self.sta.as_ref().and_then(|s| s.bundle.timing.as_ref());
            let ends = (timing.and_then(|t| t.paths.get(rank))).map_or_else(String::new, |p| {
                format!(": {} → {}", p.startpoint, p.endpoint)
            });
            out.push(field(
                "Worst",
                format!("{slack:.3} ns, path #{}{ends}", rank + 1),
            ));
        }
        if let Some(rc) = card.hottest_rc_ps {
            out.push(field("Hottest RC", format!("{rc:.1} ps")));
        }
        out.push(Line::from(" Enter opens it, u goes back").fg(MUTED));
        out
    }

    /// What the selection, or the whole Gate netlist, matches across `--compare`.
    fn compare_lines(&self) -> Vec<Line<'static>> {
        let Some(cmp) = &self.compare else {
            return Vec::new();
        };
        let mut out = vec![Line::default()];
        match self.selected {
            Some(sel) if cmp.selected_is_gate => {
                out.push(Line::from("Compare (Gate → RTL)").bold());
                let owner = cmp.map.rtl_owner(sel).and_then(|r| ref_name(self.rtl(), r));
                out.push(field(
                    "Mapped RTL",
                    owner.unwrap_or_else(|| "unmatched".to_string()),
                ));
            }
            Some(sel @ DesignRef::Instance(..)) => {
                out.push(Line::from("Compare (RTL → Gate)").bold());
                out.extend(summary_lines(
                    "Matched",
                    &cmp.map.summary_for_rtl(sel, &cmp.design),
                ));
            }
            Some(DesignRef::Module(_)) | None => {
                out.push(Line::from("Compare").bold());
                out.extend(summary_lines("Total", &cmp.map.module_summary(&cmp.design)));
                out.push(field(
                    "Unmatched",
                    format!(
                        "{} RTL / {} gate",
                        cmp.map.unmatched_rtl, cmp.map.unmatched_gate
                    ),
                ));
            }
            Some(_) => return Vec::new(),
        }
        out
    }

    /// The SPICE deck (`--spice`) on each design: its cells, the nets it
    /// cuts with the drivers, loads and ports it leaves out, and SPEF
    /// against deck capacitance, each at its file and line.
    fn spice_lines(&self) -> Vec<Line<'static>> {
        let Some(spice) = &self.spice else {
            return Vec::new();
        };
        let mut out = vec![Line::default(), Line::from("SPICE Deck").bold()];
        let file = spice.deck.source_path.as_deref().map(base);
        if let Some(file) = &file {
            out.push(field("File", file.clone()));
        }
        if let Some(title) = &spice.deck.title {
            out.push(field("Title", title.to_string()));
        }
        let at = |file: Option<&str>, line: Option<u32>| {
            (file.zip(line).and_then(|(f, l)| at_line(f, l))).unwrap_or_else(|| "-".to_string())
        };
        let ff = |v: Option<f64>| v.map_or_else(|| "-".to_string(), |v| format!("{v:.2}"));
        for (gate, label, report) in [
            (false, "RTL", spice.rtl_report.as_ref()),
            (true, "Gate", spice.gate_report.as_ref()),
        ] {
            let Some(r) = report else { continue };
            let module = self.design_of(gate).0.module(r.module);
            let cuts: Vec<_> = r.nets.iter().filter(|n| n.cut).collect();
            out.push(field(
                label,
                format!("{} inst, {} cut", r.instances.len(), cuts.len()),
            ));
            let (insts, nodes) = (r.unmatched_instances.len(), r.unmatched_nodes.len());
            if insts + nodes > 0 {
                out.push(field(" Unmatched", format!("{insts} inst, {nodes} nodes")));
            }
            for m in r.instances.iter().filter(|m| m.cell_mismatch) {
                let line = at(file.as_deref(), Some(m.line));
                out.push(field(
                    " Mismatch",
                    format!("{} not {} at {line}", m.name, m.subckt),
                ));
            }
            let pins = |pins: &[PinRef]| {
                let names = pins
                    .iter()
                    .map(|p| format!("{}/{}", module.instance(p.inst).name, p.pin));
                names.collect::<Vec<_>>().join(", ")
            };
            for net in cuts.iter().take(LIST_ROWS) {
                out.push(Line::from(format!(" {} [CUT]", net.name)).fg(Color::Red));
                for (tag, list) in [
                    ("  Drivers", &net.excluded_drivers),
                    ("  Loads", &net.excluded_loads),
                ] {
                    if !list.is_empty() {
                        out.push(field(tag, pins(list)));
                    }
                }
                if !net.excluded_ports.is_empty() {
                    let names = net
                        .excluded_ports
                        .iter()
                        .map(|&p| module.port(p).name.as_str());
                    out.push(field("  Ports", names.collect::<Vec<_>>().join(", ")));
                }
                if !net.excluded_loads.is_empty() {
                    out.push(field(
                        "  Pin cap",
                        format!("{} fF", ff(net.missing_pin_cap_ff)),
                    ));
                }
            }
            out.extend(more(cuts.len()));
            for cap in r.caps.iter().take(LIST_ROWS) {
                let status = match cap.status {
                    Some(CapStatus::MissingCap) => "no deck C",
                    Some(CapStatus::UnderExtracted) => "under",
                    Some(CapStatus::OverExtracted) => "over",
                    Some(CapStatus::Ok) => "ok",
                    None => "-",
                };
                let res = if cap.missing_res { ", no deck R" } else { "" };
                let delta = ff(cap.delta_ff);
                out.push(Line::from(format!(
                    " {} ΔC {delta} fF ({status}{res})",
                    cap.net
                )));
                let spef_at = at(Some(&cap.spef_file), Some(cap.spef_line));
                out.push(field(
                    "  SPEF",
                    format!("{:.2} fF at {spef_at}", cap.spef_cap_ff),
                ));
                let deck_at = at(cap.deck_file.as_deref(), cap.deck_line.map(DeckLine::line));
                out.push(field(
                    "  Deck",
                    format!("{} fF at {deck_at}", ff(cap.deck_cap_ff)),
                ));
            }
            out.extend(more(r.caps.len()));
        }
        out
    }
}

/// Gate counts, Liberty area (with the share of cells it covers when
/// partial) and gate kinds.
fn summary_lines(label: &str, s: &CompareSummary) -> Vec<Line<'static>> {
    let mut out = vec![field(
        label,
        format!(
            "{} gates ({} seq, {} comb)",
            s.gate_count, s.seq_count, s.comb_count
        ),
    )];
    if let Some(area) = s.total_area {
        let part = if s.area_cells < s.gate_count {
            format!(" ({}/{} cells)", s.area_cells, s.gate_count)
        } else {
            String::new()
        };
        out.push(field("Area", format!("{area:.3}{part}")));
    }
    if !s.by_kind.is_empty() {
        out.push(field("Gates", s.format_breakdown()));
    }
    out
}

/// The name of an RTL item.
fn ref_name(design: &Design, r: DesignRef) -> Option<String> {
    let name = match r {
        DesignRef::Module(m) => &design.module(m).name,
        DesignRef::Instance(m, id) => &design.module(m).instance(id).name,
        DesignRef::Port(m, id) => &design.module(m).port(id).name,
        DesignRef::Net(m, id) => &design.module(m).net(id).name,
        DesignRef::PhysicalCell(_) | DesignRef::PhysicalNet(_) => return None,
    };
    Some(name.to_string())
}

impl App {
    /// The active path: where the report is and which path of it, its ends,
    /// check, slack and the lines they were read from, what each pane
    /// matched, the parity, then every data stage marked by how it resolved
    /// with its raw line when opened (`Enter`), and the mismatches. The
    /// stage rows' indices go to `stages`.
    fn path_lines(
        &self,
        sta: &StaState,
        report: &TimingReport,
        p: &TimingPath,
        stages: &mut Vec<usize>,
    ) -> Vec<Line<'static>> {
        // The heading names the report; the rest give its line numbers.
        let src = report.source.as_str();
        let at = |line: u32| {
            if line > 0 {
                format!("  :{line}")
            } else {
                String::new()
            }
        };
        let muted = |text: String| Span::styled(text, Style::new().fg(MUTED));
        let check = match p.check_kind.to_ascii_lowercase().as_str() {
            "setup" => "Setup".to_string(),
            "hold" => "Hold".to_string(),
            _ => p.check_kind.to_string(),
        };
        let (label, color) = sta.verdict(p);
        let n = format!(
            "{}/{} (#{}) {}",
            sta.active_path + 1,
            sta.path_count(),
            p.index + 1,
            base(Path::new(src))
        );
        let mut out = vec![
            Line::default(),
            heading("Timing Path", &n),
            Line::from(vec![
                Span::raw(format!("{} → {}", p.startpoint, p.endpoint)),
                muted(at(p.line)),
            ]),
            field("Group", p.path_group.as_deref().unwrap_or("-").to_string()),
            field("Check", format!("{check} ({:?})", p.path_type)),
            Line::from(vec![
                Span::styled(format!("{:<10}", "Slack"), Style::new().fg(MUTED)),
                Span::styled(
                    format!("{:.3} ns {label}", p.slack_ns),
                    Style::new().fg(color).bold(),
                ),
                muted(at(p.slack_line)),
            ]),
            field(
                "Arrival",
                format!("{:.3} ns{}", p.data_arrival_ns, at(p.arrival_line)),
            ),
            field(
                "Required",
                format!("{:.3} ns{}", p.data_required_ns, at(p.required_line)),
            ),
        ];
        match report.time_unit.as_deref() {
            None => out.push(Line::from("(unit assumed ns)").fg(MUTED)),
            unit => {
                let note = unit_note(unit);
                if !note.is_empty() {
                    out.push(Line::from(format!("ns{note}")).fg(MUTED));
                }
            }
        }
        let star = p.max_incr_stage();
        if let Some((_, pt)) = star {
            out.push(Line::from(vec![
                Span::styled("★ Max Incr ", Style::new().fg(Color::Yellow)),
                Span::raw(format!("{} ns at {}", ns(pt.incr_ns), pt.point)),
            ]));
        }
        if let Some((cell, net)) = p.cell_vs_net_totals() {
            out.push(field("Cell/Net", format!("{cell:.3} / {net:.3} ns")));
        }
        let drawn = [
            ("schematic", &sta.schematic_summary),
            ("gate", &sta.right_summary),
            ("layout", &sta.layout_summary),
        ];
        for (pane, s) in drawn {
            let Some(s) = s else { continue };
            let undrawn = if s.undrawn > 0 {
                format!(" / undrawn {}", s.undrawn)
            } else {
                String::new()
            };
            out.push(field(
                "Matched",
                format!(
                    "{pane} {}/{}: exact {} / projected {} / miss {}{undrawn}",
                    s.matched_stages, s.total_stages, s.exact, s.projected, s.missing
                ),
            ));
        }
        out.extend(self.parity_lines(sta, &drawn));
        let marks = self.stage_marks(sta, p);
        let audit = sta.active_audit();
        let preview = self.preview.as_ref().filter(|v| v.path == sta.active_path);
        out.push(Line::from(format!("Stages ({})", p.data_points.len())).bold());
        out.push(Line::from("     Incr    Path  Point").fg(MUTED));
        for (i, pt) in p.data_points.iter().enumerate() {
            let mark = if star.is_some_and(|(s, _)| s == i) {
                "★"
            } else {
                " "
            };
            let what = match (&pt.cell_type, pt.is_net) {
                (_, true) => " (net)".to_string(),
                (Some(cell), false) => format!(" ({cell})"),
                (None, false) => String::new(),
            };
            let edge = match pt.edge {
                Some(EdgeDir::Rise) => " r",
                Some(EdgeDir::Fall) => " f",
                None => "",
            };
            // Where the row was read, through the line its values are on.
            let value = audit
                .and_then(|a| a.data_points.get(i))
                .map_or(0, |q| q.value_line);
            let read = match at(pt.line) {
                l if l.is_empty() || value == 0 || value == pt.line => l,
                l => format!("{l}..{value}"),
            };
            let (res, res_color) = marks[i];
            stages.push(out.len());
            out.push(Line::from(vec![
                Span::styled(res.to_string(), Style::new().fg(res_color).bold()),
                Span::raw(format!(
                    "{mark}{:>7} {:>7}  {}{what}{edge}",
                    ns(pt.incr_ns),
                    ns(pt.path_ns),
                    pt.point
                )),
                muted(read),
            ]));
            if let Some(v) = preview.filter(|v| v.stage == i) {
                out.extend(v.lines());
            }
        }
        if let Some(par) = sta.parity.as_ref().filter(|par| !par.errors.is_empty()) {
            out.push(
                Line::from(format!("Mismatches ({})", par.errors.len()))
                    .fg(Color::Red)
                    .bold(),
            );
            for f in par.errors.iter().take(LIST_ROWS) {
                let stage = (p.data_points.iter())
                    .position(|pt| f.point.as_deref() == Some(&*pt.point) && f.line == pt.line)
                    .map_or_else(String::new, |i| format!("#{} ", i + 1));
                let line = if f.line > 0 {
                    format!(":{} ", f.line)
                } else {
                    String::new()
                };
                out.push(Line::from(format!(
                    " {line}{stage}{:?}: {}",
                    f.category, f.message
                )));
            }
            out.extend(more(par.errors.len()));
        }
        out
    }

    /// The parity of the active path: the designs it was checked against
    /// without a scene of their own, then its verdict.
    fn parity_lines(
        &self,
        sta: &StaState,
        drawn: &[(&str, &Option<OverlaySummary>)],
    ) -> Vec<Line<'static>> {
        let Some(par) = &sta.parity else {
            return Vec::new();
        };
        let mut out = Vec::new();
        // A module too large to lay out still resolves its names.
        for pr in &par.projections {
            if drawn
                .iter()
                .any(|(pane, s)| *pane == pr.target && s.is_some())
            {
                continue;
            }
            out.push(field(
                "Matched",
                format!(
                    "{} (no scene): exact {} / projected {} / miss {}",
                    pr.target, pr.exact, pr.projected, pr.missing
                ),
            ));
        }
        let scope: Vec<&str> = par.projections.iter().map(|p| p.target.as_str()).collect();
        let scope = if scope.is_empty() {
            " vs report".to_string()
        } else {
            format!(" vs {}", scope.join("+"))
        };
        let unaudited = if sta.audit.is_none() {
            " (parse audit unavailable)"
        } else {
            ""
        };
        let (text, color) = match par.errors.len() {
            0 => (format!("match (0 errors){unaudited}{scope}"), Color::Green),
            n => {
                let [a, b, c, d, e] = par.by_category();
                let text = format!(
                    "{n} errors (parse {a}, math {b}, proj {c}, conn {d}, status {e}){unaudited}{scope}"
                );
                (text, Color::Red)
            }
        };
        out.push(Line::from(vec![
            Span::styled(format!("{:<10}", "PT Parity"), Style::new().fg(MUTED)),
            Span::styled(text, Style::new().fg(color)),
        ]));
        out
    }

    /// Each data stage's mark: `✓` exact, `~` projected, `?` unmatched,
    /// `✗` a missing pin or an error at it, from the pane in focus, else
    /// any pane drawn, else the first design checked.
    fn stage_marks(&self, sta: &StaState, p: &TimingPath) -> Vec<(char, Color)> {
        use crate::sta::ResolveDetail::*;
        let right = self.right_active();
        let focused = match (self.schematic_shown(right), right) {
            (true, true) => &sta.right_summary,
            (true, false) => &sta.schematic_summary,
            (false, _) => &sta.layout_summary,
        };
        let summary = (focused.as_ref())
            .or(sta.schematic_summary.as_ref())
            .or(sta.right_summary.as_ref())
            .or(sta.layout_summary.as_ref());
        let par = sta.parity.as_ref();
        let rows = par
            .and_then(|par| par.projections.first())
            .map(|pr| &pr.rows);
        let errors = par.map_or(&[][..], |par| &par.errors[..]);
        (p.data_points.iter().enumerate())
            .map(|(i, pt)| {
                let at =
                    |point: Option<&str>, line: u32| point == Some(&*pt.point) && line == pt.line;
                if errors.iter().any(|f| at(f.point.as_deref(), f.line)) {
                    return ('✗', Color::Red);
                }
                let detail = match summary {
                    Some(s) => s
                        .resolved
                        .iter()
                        .find(|r| r.stage_index == i)
                        .map(|r| r.detail),
                    None => (rows.into_iter().flatten())
                        .find(|r| !r.clock && at(Some(&r.point), r.line))
                        .map(|r| r.detail),
                };
                match detail {
                    Some(ExactPin | ExactNet | ExactPort) => ('✓', Color::Green),
                    Some(MissingPin) => ('✗', Color::Red),
                    Some(Unmatched) => ('?', Color::Yellow),
                    Some(NonDesignRow) | None => (' ', MUTED),
                    Some(_) => ('~', ACCENT),
                }
            })
            .collect()
    }
}

/// The SDC clocks, I/O delays and exceptions naming the selected item, or a
/// summary of the file with nothing selected.
fn sdc_lines(
    sdc: &SdcConstraints,
    index: &SdcIndex,
    target: Option<&StaTarget>,
) -> Vec<Line<'static>> {
    let mut out = vec![Line::default()];
    // Each constraint's `file:line`, where the file says.
    let at = |line: u32| at_line(&sdc.source, line).map_or_else(String::new, |l| format!("  {l}"));
    let unit = unit_note(sdc.time_unit.as_deref());
    let Some(t) = target else {
        out.push(heading("SDC", &format!("{}{unit}", sdc.source)));
        out.extend(sdc.clocks.iter().map(|c| {
            let text = format!("{} {:.3} ns{}", c.name, c.period_ns, at(c.line));
            field("Clock", text)
        }));
        out.push(field("I/O Delays", sdc.io_delays.len().to_string()));
        out.push(field("Exceptions", sdc.exceptions.len().to_string()));
        if sdc.ignored_commands > 0 {
            out.push(field(
                "Skipped",
                format!("{} commands", sdc.ignored_commands),
            ));
        }
        return out;
    };
    out.push(heading("SDC", &format!("{}{unit}", t.name)));
    let hits = |x: &SdcTarget| x.matches_port(&t.name, t.dir) || x.matches_name(&t.name);
    for c in sdc.clocks.iter().filter(|c| c.targets.iter().any(hits)) {
        let text = format!("{} {:.3} ns{}", c.name, c.period_ns, at(c.line));
        out.push(field("Clock", text));
    }
    for g in &sdc.generated_clocks {
        if g.targets.iter().chain(&g.source).any(hits) {
            let period = g
                .derived_period_ns
                .map_or_else(String::new, |p| format!(" {p:.3} ns"));
            out.push(field(
                "Gen Clock",
                format!(
                    "{} from {}{period}{}",
                    g.name,
                    targets(&g.source),
                    at(g.line)
                ),
            ));
        }
    }
    for d in sdc.io_delays.iter().filter(|d| d.targets.iter().any(hits)) {
        let kind = match d.kind {
            IoDelayKind::Input => "In Delay",
            IoDelayKind::Output => "Out Delay",
        };
        let bound = match (d.is_min, d.is_max) {
            (true, false) => " min",
            (false, true) => " max",
            _ => "",
        };
        out.push(field(
            kind,
            format!("{:.3} ns @{}{bound}{}", d.delay_ns, d.clock, at(d.line)),
        ));
    }
    for e in index.exceptions_for(sdc, &t.name) {
        let kind = match e.kind {
            TimingExceptionKind::FalsePath => "False Path".to_string(),
            TimingExceptionKind::MulticyclePath {
                cycles,
                is_setup,
                is_hold,
            } => {
                let check = match (is_setup, is_hold) {
                    (true, false) => " setup",
                    (false, true) => " hold",
                    _ => "",
                };
                format!("Multicycle {cycles}{check}")
            }
        };
        let through = if e.through.is_empty() {
            String::new()
        } else {
            format!(" via {}", targets(&e.through))
        };
        out.push(field(
            &kind,
            format!(
                "{} → {}{through}{}",
                targets(&e.from),
                targets(&e.to),
                at(e.line)
            ),
        ));
    }
    if out.len() == 2 {
        out.push(Line::from("No constraints name it").fg(MUTED));
    }
    out
}

/// SDF delays of the selected item: a cell's IOPATHs against the wire
/// delays at its pins, or a net's INTERCONNECTs.
fn sdf_lines(sdf: &SdfData, index: &SdfIndex, t: &StaTarget) -> Vec<Line<'static>> {
    let mut out = vec![Line::default(), heading("SDF", &t.name)];
    // The triplet value every delay shows: typ, else max, else min.
    let corner = (sdf.cells.iter().flat_map(|c| &c.iopaths))
        .find_map(|io| io.rise.corner_label())
        .unwrap_or("-");
    let mut any = false;
    if t.cell {
        let (cell, wire) = index.cell_vs_wire_ns(sdf, &t.name);
        let arcs = index.cell_delays_for(sdf, &t.name);
        any = cell.is_some() || wire.is_some() || !arcs.is_empty();
        if any {
            out.push(field(
                &format!("Cell max ({corner})"),
                format!("{} ns", ns(cell)),
            ));
            out.push(field(
                &format!("Wire max ({corner})"),
                format!("{} ns", ns(wire)),
            ));
        }
        for io in arcs {
            let cond = io
                .cond
                .as_ref()
                .map_or_else(String::new, |c| format!(" if {c}"));
            let at = at_line(&sdf.source, io.line).map_or_else(String::new, |l| format!("  {l}"));
            out.push(Line::from(format!(
                " {} → {}  rise {} fall {}{cond}{at}",
                io.from_pin,
                io.to_pin,
                ns(io.rise.representative()),
                ns(io.fall.and_then(|f| f.representative())),
            )));
        }
    } else {
        for ic in index.interconnects_matching_pins(sdf, &t.pins) {
            any = true;
            out.push(Line::from(format!(
                " {} → {}  {} ns",
                ic.from_pin,
                ic.to_pin,
                ns(ic.worst_ns())
            )));
        }
    }
    if !any {
        out.push(Line::from("No SDF delays on it").fg(MUTED));
    }
    out
}

/// A delay in ns, `-` where the file gives none.
fn ns(v: Option<f64>) -> String {
    v.map_or_else(|| "-".to_string(), |v| format!("{v:.3}"))
}

fn targets(list: &[SdcTarget]) -> String {
    if list.is_empty() {
        return "*".to_string();
    }
    let name = |t: &SdcTarget| match t {
        SdcTarget::AllInputs => "all_inputs".to_string(),
        SdcTarget::AllOutputs => "all_outputs".to_string(),
        t => t.name().unwrap_or_default().to_string(),
    };
    list.iter().map(name).collect::<Vec<_>>().join(" ")
}

/// Inspector section of a flow run: its stages with the one on screen
/// marked, the error that ended it, and the latest log lines.
fn flow_lines(flow: &FlowSession, shown: bool) -> Vec<Line<'static>> {
    let mut out = vec![
        Line::default(),
        heading("Flow", flow.tool.exe()),
        field("Run", flow.run_dir.display().to_string()),
    ];
    for (i, entry) in flow.stages.iter().enumerate() {
        let mark = if shown && i == flow.cursor {
            "▶"
        } else {
            " "
        };
        let file = entry
            .path
            .strip_prefix(&flow.run_dir)
            .unwrap_or(&entry.path);
        out.push(Line::from(format!(
            "{mark} {:<10}{}",
            entry.stage.label(),
            file.display()
        )));
    }
    if let Some(err) = &flow.error {
        out.push(Line::from(err.clone()).fg(Color::Red));
    }
    out.push(Line::from("Log").bold());
    out.extend(log_tail(flow, INSPECTOR_LOG_LINES));
    out
}

/// The last `n` lines the tool printed.
pub(super) fn log_tail(flow: &FlowSession, n: usize) -> Vec<Line<'static>> {
    let Ok(log) = flow.log.lock() else {
        return Vec::new();
    };
    let skip = log.lines.len().saturating_sub(n);
    log.lines
        .iter()
        .skip(skip)
        .map(|l| Line::from(format!(" {l}")).fg(MUTED))
        .collect()
}

/// How many nets the SPEF has, and its three hottest with their figures.
fn rc_overview(spef: &SpefSummary) -> Vec<Line<'static>> {
    let hot: Vec<_> = spef.top_nets(3).iter().enumerate().collect();
    let nets = format!("{} extracted", spef.nets.len());
    rc_summary(spef, nets, "Hottest (0.5ΣRC est)".to_string(), &hot)
}

/// The SPEF's heading, its net count `nets`, and `hot` by their index in
/// it under `title`, each with its figures.
fn rc_summary(
    spef: &SpefSummary,
    nets: String,
    title: String,
    hot: &[(usize, &NetParasitics)],
) -> Vec<Line<'static>> {
    let mut out = vec![
        Line::default(),
        heading("SPEF", &format!("{}{}", spef.design, spef_notes(spef))),
        field("Nets", nets),
        Line::from(title).bold(),
    ];
    for &(i, p) in hot {
        let (ps, ohm) = if spef.net_has_res(i) {
            (
                format!("{:.1} ps", p.elmore_ps),
                format!("{:.1} Ω", p.total_res_ohm),
            )
        } else {
            ("-".to_string(), "-".to_string())
        };
        out.push(Line::from(format!(" {}  {ps}", p.net_name)));
        out.push(Line::from(format!("   {:.1} fF  {ohm}", p.total_cap_ff)).fg(MUTED));
    }
    out
}

/// What the SPEF's figures rest on: `typ` of triplets, units it assumed.
fn spef_notes(spef: &SpefSummary) -> &'static str {
    let (c, r) = spef.defaulted_units();
    match (spef.used_triplet_typ(), c || r) {
        (true, true) => " (typ) (default unit)",
        (true, false) => " (typ)",
        (false, true) => " (default unit)",
        (false, false) => "",
    }
}

/// Die size and counts of a layout opened without RTL.
fn chip_lines(phys: &PhysicalLayout) -> Vec<Line<'static>> {
    vec![
        heading("Chip", &phys.title),
        die_field(phys),
        field("Cells", phys.cells.len().to_string()),
        field("Components", phys.component_count().to_string()),
        field("Nets", phys.nets.len().to_string()),
        field("Layers", phys.layers.len().to_string()),
    ]
}

fn phys_cell_lines(phys: &PhysicalLayout, id: u32) -> Vec<Line<'static>> {
    let c = phys.component(id).expect("selected from this layout");
    // A GDS / OASIS placement has no instance name: one is made from its ref.
    let made = if phys.synthetic_components {
        " (ref)"
    } else {
        ""
    };
    vec![
        heading("Cell", &format!("{}{made}", c.inst_name)),
        field("Macro", c.macro_name.to_string()),
        field(
            "Origin",
            format!("({:.3}, {:.3}) μm", c.origin_um.x, c.origin_um.y),
        ),
        field("Orient", c.orient.to_string()),
        field(
            "Size",
            if c.has_lef_size {
                um_size(c.bbox)
            } else {
                "no LEF size".to_string()
            },
        ),
    ]
}

fn phys_net_lines(phys: &PhysicalLayout, id: u32) -> Vec<Line<'static>> {
    let n = phys.net(id).expect("selected from this layout");
    vec![
        heading("Net", &n.net_name),
        field(
            "Size",
            n.bbox.map_or_else(|| "unrouted".to_string(), um_size),
        ),
    ]
}

/// The lab lesson's card: title and missions done, summary, each mission
/// checked or not with its key, and `M`, in nine rows of the 26-column
/// Inspector of an 80-column terminal.
fn lab_guide_lines(g: &LabGuide, done: u8) -> Vec<Line<'static>> {
    let key = |k: String, color: Color| Span::styled(k, Style::new().fg(color).bold());
    let missions = g.missions();
    let checked = |i: usize| done & (1 << i) != 0;
    let n = (0..missions.len()).filter(|&i| checked(i)).count();
    let mut out = vec![
        heading(
            &format!(
                "Lab {}/{} [{n}/{}]",
                g.id,
                LAB_LESSONS.len(),
                missions.len()
            ),
            g.title,
        ),
        Line::from(g.summary).fg(MUTED),
    ];
    out.extend(missions.iter().enumerate().map(|(i, m)| {
        let (mark, color) = if checked(i) {
            ("[✓] ", Color::Green)
        } else {
            ("[ ] ", MUTED)
        };
        Line::from(vec![
            Span::styled(mark, Style::new().fg(color)),
            key(format!("{:<6}", m.key_hint), ACCENT),
            Span::raw(m.label),
        ])
    }));
    out.push(Line::from(vec![
        key("    M     ".to_string(), Color::Yellow),
        Span::raw("Switch lesson"),
    ]));
    out.push(Line::default());
    out
}

impl App {
    /// Rows the lab card takes in an Inspector `width` columns wide; `0`
    /// outside the lab.
    pub(super) fn lab_card_rows(&self, width: u16) -> u16 {
        let card =
            (self.lab_guide).map_or_else(Vec::new, |g| lab_guide_lines(g, self.lab_missions_done));
        wrap(card, width).len() as u16
    }
}

/// `lines` broken into rows of `width` columns, after a space where one
/// fits, so a scrolled panel knows its height.
/// [`wrap`], with the rows that lines `marks` (ascending) start on.
fn wrap_marked(
    lines: Vec<Line<'static>>,
    width: u16,
    marks: &[usize],
) -> (Vec<Line<'static>>, Vec<usize>) {
    let mut out = Vec::with_capacity(lines.len());
    let mut rows = Vec::with_capacity(marks.len());
    for (i, line) in lines.into_iter().enumerate() {
        if marks.binary_search(&i).is_ok() {
            rows.push(out.len());
        }
        out.extend(wrap(vec![line], width));
    }
    (out, rows)
}

fn wrap(lines: Vec<Line<'static>>, width: u16) -> Vec<Line<'static>> {
    let width = usize::from(width.max(1));
    let mut out = Vec::with_capacity(lines.len());
    for line in lines {
        if line.width() <= width {
            out.push(line);
            continue;
        }
        let mut buf = [0; 4];
        let cells: Vec<(char, Style, usize)> = line
            .spans
            .iter()
            .flat_map(|s| s.content.chars().map(move |c| (c, s.style)))
            .map(|(c, style)| (c, style, UnicodeWidthStr::width(&*c.encode_utf8(&mut buf))))
            .collect();
        let mut start = 0;
        while start < cells.len() {
            let (mut end, mut used) = (start, 0);
            while end < cells.len() && (end == start || used + cells[end].2 <= width) {
                used += cells[end].2;
                end += 1;
            }
            if end < cells.len()
                && cells[end].0 != ' '
                && let Some(space) = (start + 1..end).rev().find(|&i| cells[i].0 == ' ')
            {
                end = space + 1;
            }
            let mut spans: Vec<Span<'static>> = Vec::new();
            for &(c, style, _) in &cells[start..end] {
                match spans.last_mut() {
                    Some(span) if span.style == style => span.content.to_mut().push(c),
                    _ => spans.push(Span::styled(c.to_string(), style)),
                }
            }
            out.push(Line::from(spans).style(line.style));
            start = end;
        }
    }
    out
}

/// `… N more` under a list of `total` entries cut at [`LIST_ROWS`].
fn more(total: usize) -> Option<Line<'static>> {
    (total > LIST_ROWS).then(|| Line::from(format!(" … {} more", total - LIST_ROWS)).fg(MUTED))
}

/// A file's name without its directories.
fn base(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |f| f.to_string_lossy().into_owned(),
    )
}

/// `file:line` of line `line` of the file `name`; `None` for an unknown line.
fn at_line(name: &str, line: u32) -> Option<String> {
    (line > 0).then(|| format!("{}:{line}", base(Path::new(name))))
}

/// The source's time unit when it is not ns; values show in ns either way.
fn unit_note(unit: Option<&str>) -> String {
    match unit {
        Some(u) if crate::sta::time_unit_scale_ns(u) != Some(1.0) => format!(" (src: {u})"),
        _ => String::new(),
    }
}

fn source(span: Option<&SourceSpan>) -> String {
    span.map_or_else(
        || "-".to_string(),
        |s| {
            let file = s.file.file_name().map_or(s.file.as_ref(), Path::new);
            format!("{}:{}", file.display(), s.line)
        },
    )
}

fn range(r: Option<&BitRange>) -> String {
    r.map_or_else(|| "1 bit".to_string(), |r| r.label().to_string())
}

fn conn_port<'m>(child: &'m Module, conn: &PortConn) -> Option<&'m crate::ir::Port> {
    match &conn.port_name {
        Some(name) => child.find_port(name).map(|id| child.port(id)),
        None => child.ports.get(conn.port_index),
    }
}

/// The Liberty pin that `conn` of standard-cell instance `inst` reaches,
/// by name or position.
fn cell_pin<'d>(design: &'d Design, inst: &Instance, conn: &PortConn) -> Option<&'d CellPinMeta> {
    let port = conn_port(design.module(inst.module_id), conn)?;
    design.cell_meta(inst.module_id)?.find_pin(&port.name)
}

/// A capacitance in pF, below 0.1 pF in fF.
fn cap(pf: f64) -> String {
    if pf < 0.1 {
        format!("{:.1} fF", pf * 1000.0)
    } else {
        format!("{pf:.2} pF")
    }
}

fn conn_label(child: &Module, conn: &PortConn) -> String {
    conn_port(child, conn).map_or_else(|| format!("#{}", conn.port_index), |p| p.name.to_string())
}

/// Whether leaf `child` takes a pin's direction or role, or its register
/// kind, from LEF, and from inference.
fn hint_sources(design: &Design, child: &Module) -> (bool, bool) {
    if design.pin_hints.is_none() {
        return (false, false);
    }
    let mut sources = vec![design.effective_seq(child.id).map(|s| s.1)];
    for p in &child.ports {
        let r = design.effective_pin_roles(child.id, &p.name);
        let dir = design.effective_pin_dir(child.id, &p.name, p.dir).1;
        sources.extend([dir, r.pg, r.clock, r.reset, r.scan]);
    }
    let has = |s| sources.contains(&Some(s));
    (has(PinSource::Lef), has(PinSource::Inferred))
}

/// `LEF` or `est` for what LEF or inference says of a pin.
fn hint_tag(source: Option<PinSource>) -> Option<&'static str> {
    match source? {
        PinSource::Lef => Some("LEF"),
        PinSource::Inferred => Some("est"),
        PinSource::Declared | PinSource::Liberty => None,
    }
}

fn dir_glyph(dir: Option<PortDir>) -> &'static str {
    match dir {
        Some(PortDir::Input) => "▷",
        Some(PortDir::Output) => "▶",
        Some(PortDir::InOut) => "◆",
        None => "?",
    }
}
