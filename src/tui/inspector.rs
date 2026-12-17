//! The Inspector panel: the selected item, the current module or the chip,
//! and a flow run's stages and log.

use std::collections::HashSet;
use std::path::Path;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use smol_str::SmolStr;
use unicode_width::UnicodeWidthStr;

use super::app::{App, Focus};
use super::flow_session::FlowSession;
use super::sta_state::{StaState, verdict};
use super::view::{ACCENT, MUTED, field, heading, um_size};
use super::waveform::VcdState;
use crate::ir::{
    BitRange, CellPinMeta, Design, DesignRef, HierarchyPath, Instance, Module, ModuleId,
    ModuleKind, NetId, NetKind, PortConn, PortDir, SourceSpan,
};
use crate::lab::{LAB_LESSONS, LabGuide};
use crate::phys::{DrcGeom, NetParasitics, PhysicalLayout, SpefSummary, die_area_bounds};
use crate::schematic::CompareSummary;
use crate::sim::{BitSrc, conn_bits};
use crate::sta::sdc::SdcIndex;
use crate::sta::sdf::SdfIndex;
use crate::sta::{
    EdgeDir, IoDelayKind, SdcConstraints, SdcTarget, SdfData, TimingExceptionKind, TimingPath,
};
use crate::vcd::{LogicVal, logic_color};

/// Log lines under the flow's stages in the Inspector.
const INSPECTOR_LOG_LINES: usize = 8;

/// Entries a list in the Inspector shows before it counts the rest.
const LIST_ROWS: usize = 200;

/// What the Inspector's item lines depend on: selection, whether it reads the
/// Gate netlist, level, layout, shared analysis overlay generation, the
/// VCD cursor's tick, and the lab missions done.
pub(super) type InspectorKey = (
    Option<DesignRef>,
    bool,
    HierarchyPath,
    u64,
    u64,
    Option<u64>,
    u8,
);

/// The Inspector's lines, wrapped to the width they were made for: the lab
/// card and item lines, which follow the VCD cursor, then the cone, compare,
/// RC, STA, DRC and analysis lines, which do not.
pub(in crate::tui) struct InspectorCache {
    key: InspectorKey,
    width: u16,
    item: Vec<Line<'static>>,
    rest: Vec<Line<'static>>,
}

impl App {
    /// The Inspector in `area`, wrapped to its width and scrolled: only the
    /// rows on screen are handed on.
    pub(super) fn render_inspector(&mut self, frame: &mut Frame, area: Rect) {
        let block = self.pane_block(Focus::Inspector, " Inspector ");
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
        let lines: Vec<Line<'static>> = (cache.item.iter().chain(&cache.rest).chain(&live))
            .skip(shown.start)
            .take(shown.len())
            .cloned()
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
        if rest.as_ref().is_some_and(|c| c.key.5 == key.5) {
            self.inspector_cache = rest;
            return;
        }
        let done = self.lab_missions_done;
        let mut item = (self.lab_guide).map_or_else(Vec::new, |g| lab_guide_lines(g, done));
        item.extend(self.item_lines());
        let rest = match rest {
            Some(c) => c.rest,
            None => {
                let mut lines = self.cone_lines();
                lines.extend(self.compare_lines());
                lines.extend(self.rc_lines());
                lines.extend(self.sta_lines());
                lines.extend(self.drc_lines());
                lines.extend(self.analysis_lines());
                wrap(lines, width)
            }
        };
        self.inspector_cache = Some(InspectorCache {
            key,
            width,
            item: wrap(item, width),
            rest,
        });
    }

    /// The selected item, the current module, or the chip of a lone layout.
    fn item_lines(&self) -> Vec<Line<'static>> {
        if let Some(phys) = &self.layout.phys {
            match self.selected {
                Some(DesignRef::PhysicalCell(id)) => return phys_cell_lines(phys, id),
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
                let kind = match child.kind {
                    ModuleKind::PrimitiveGate(gate) => format!("{gate:?} gate"),
                    kind => format!("{kind:?}"),
                };
                out.push(field("Module", format!("{} ({kind})", child.name)));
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
                for conn in &inst.connections {
                    let dir = conn_port(child, conn).map(|p| p.dir);
                    let mut spans = vec![Span::raw(format!(
                        " {} {} ─ {}",
                        dir_glyph(dir),
                        conn_label(child, conn),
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
                    spans.push(Span::raw(tags));
                    out.push(Line::from(spans));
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
                // Liberty input capacitance of the pins this net drives.
                let load = module
                    .instances
                    .iter()
                    .flat_map(|inst| {
                        let conns = inst.connections.iter().filter(|c| c.net_ids.contains(&id));
                        conns.filter_map(|c| cell_pin(design, inst, c))
                    })
                    .filter(|p| p.dir == PortDir::Input)
                    .filter_map(|p| p.capacitance_pf)
                    .reduce(|a, b| a + b);
                if let Some(pf) = load {
                    out.push(field("Load Cap", cap(pf)));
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
                let area = module
                    .instances
                    .iter()
                    .filter_map(|i| design.cell_meta(i.module_id)?.area)
                    .reduce(|a, b| a + b);
                if let Some(area) = area {
                    out.push(field("Cell Area", format!("{area:.3}")));
                }
                out.push(field("Nets", module.nets.len().to_string()));
                out.push(field("Assigns", module.assigns.len().to_string()));
                if let Some(vcd) = &self.vcd {
                    let link = vcd.link(self.inspect_gate());
                    out.push(Line::from("VCD").bold());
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
                (n.net_name.to_string(), spef.lookup(&n.net_name))
            }
            Some(DesignRef::Module(_)) | None => return rc_overview(spef),
            Some(DesignRef::Instance(..) | DesignRef::PhysicalCell(_)) => return Vec::new(),
        };
        let mut out = vec![Line::default(), heading("SPEF RC", &name)];
        let Some(p) = hit else {
            out.push(Line::from("Not in the SPEF").fg(MUTED));
            return out;
        };
        if p.net_name != name {
            out.push(field("Matched", p.net_name.to_string()));
        }
        out.push(field("Cap", format!("{:.1} fF", p.total_cap_ff)));
        out.push(field("ΣR", format!("{:.1} Ω", p.total_res_ohm)));
        out.push(field(
            "배선 0.5ΣR·C 근사 ",
            format!("{:.1} ps", p.elmore_ps),
        ));
        out.push(field("Rank", format!("{:.0}%", p.rank_pct)));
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
    fn rc_net<'s>(
        &self,
        spef: &'s SpefSummary,
        m: ModuleId,
        name: &str,
    ) -> (String, Option<&'s NetParasitics>) {
        let div = spef.divider;
        let full = (self.hier_prefix_by(m, div))
            .map_or_else(|| name.to_string(), |p| format!("{p}{div}{name}"));
        let hit = spef.lookup(&full).or_else(|| spef.lookup(name));
        (full, hit)
    }

    /// The active timing path, then the SDC constraints and SDF delays of
    /// the selected item, after any item lines, early returns included.
    fn sta_lines(&self) -> Vec<Line<'static>> {
        let Some(sta) = &self.sta else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if let Some(path) = sta.active_timing_path() {
            out.extend(path_lines(sta, path));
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
                &cone.fanin_seq_stops,
                &cone.fanin_ports,
            ),
            (
                cone.dir.has_fanout(),
                "Fanout",
                cone.fanout_instances.len(),
                cone.fanout_nets.len(),
                cone.fanout_depth,
                &cone.fanout_seq_stops,
                &cone.fanout_ports,
            ),
        ];
        let mut out = vec![Line::default(), Line::from("Logic Cone").bold()];
        for (_, side, cells, nets, depth, stops, ports) in sides.into_iter().filter(|s| s.0) {
            out.push(field(
                side,
                format!("{cells} cells, {nets} nets, depth {depth}"),
            ));
            if !stops.is_empty() {
                let names = stops.iter().map(|&i| module.instance(i).name.as_str());
                out.push(field(" [FF]", sorted(names.collect())));
            }
            if !ports.is_empty() {
                let names = ports.iter().map(|&p| module.port(p).name.as_str());
                out.push(field(" Ports", sorted(names.collect())));
            }
        }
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

/// The active path: its ends, check and slack, the stage with the largest
/// delay increment, and every data stage.
fn path_lines(sta: &StaState, p: &TimingPath) -> Vec<Line<'static>> {
    let check = match p.check_kind.to_ascii_lowercase().as_str() {
        "setup" => "Setup".to_string(),
        "hold" => "Hold".to_string(),
        _ => p.check_kind.to_string(),
    };
    let color = if p.is_violated() {
        Color::Red
    } else {
        Color::Green
    };
    let n = format!("{}/{}", sta.active_path + 1, sta.path_count());
    let mut out = vec![
        Line::default(),
        heading("Timing Path", &n),
        Line::from(format!("{} → {}", p.startpoint, p.endpoint)),
        field("Group", p.path_group.as_deref().unwrap_or("-").to_string()),
        field("Check", format!("{check} ({:?})", p.path_type)),
        Line::from(vec![
            Span::styled(format!("{:<10}", "Slack"), Style::new().fg(MUTED)),
            Span::styled(
                format!("{:.3} ns {}", p.slack_ns, verdict(p)),
                Style::new().fg(color).bold(),
            ),
        ]),
        field("Arrival", format!("{:.3} ns", p.data_arrival_ns)),
        field("Required", format!("{:.3} ns", p.data_required_ns)),
    ];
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
    let matched: Vec<String> = [
        ("schematic", &sta.schematic_summary),
        ("layout", &sta.layout_summary),
    ]
    .into_iter()
    .filter_map(|(pane, s)| {
        let s = s.as_ref()?;
        Some(format!("{pane} {}/{}", s.matched_stages, s.total_stages))
    })
    .collect();
    if !matched.is_empty() {
        out.push(field("Matched", matched.join(", ")));
    }
    out.push(Line::from(format!("Stages ({})", p.data_points.len())).bold());
    out.push(Line::from("    Incr    Path  Point").fg(MUTED));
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
        out.push(Line::from(format!(
            "{mark}{:>7} {:>7}  {}{what}{edge}",
            ns(pt.incr_ns),
            ns(pt.path_ns),
            pt.point
        )));
    }
    out
}

/// The SDC clocks, I/O delays and exceptions naming the selected item, or a
/// summary of the file with nothing selected.
fn sdc_lines(
    sdc: &SdcConstraints,
    index: &SdcIndex,
    target: Option<&StaTarget>,
) -> Vec<Line<'static>> {
    let mut out = vec![Line::default()];
    let Some(t) = target else {
        out.push(heading("SDC", &sdc.source));
        out.extend(
            sdc.clocks
                .iter()
                .map(|c| field("Clock", format!("{} {:.3} ns", c.name, c.period_ns))),
        );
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
    out.push(heading("SDC", &t.name));
    let hits = |x: &SdcTarget| x.matches_port(&t.name, t.dir) || x.matches_name(&t.name);
    for c in sdc.clocks.iter().filter(|c| c.targets.iter().any(hits)) {
        out.push(field("Clock", format!("{} {:.3} ns", c.name, c.period_ns)));
    }
    for g in &sdc.generated_clocks {
        if g.targets.iter().chain(&g.source).any(hits) {
            let period = g
                .derived_period_ns
                .map_or_else(String::new, |p| format!(" {p:.3} ns"));
            out.push(field(
                "Gen Clock",
                format!("{} from {}{period}", g.name, targets(&g.source)),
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
            format!("{:.3} ns @{}{bound}", d.delay_ns, d.clock),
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
            format!("{} → {}{through}", targets(&e.from), targets(&e.to)),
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
    if t.cell {
        let (cell, wire) = index.cell_vs_wire_ns(sdf, &t.name);
        out.push(field("Cell", format!("{} ns", ns(cell))));
        out.push(field("Wire", format!("{} ns", ns(wire))));
        for io in index.cell_delays_for(sdf, &t.name) {
            let cond = io
                .cond
                .as_ref()
                .map_or_else(String::new, |c| format!(" if {c}"));
            out.push(Line::from(format!(
                " {} → {}  rise {} fall {}{cond}",
                io.from_pin,
                io.to_pin,
                ns(io.rise.representative()),
                ns(io.fall.and_then(|f| f.representative())),
            )));
        }
    } else {
        for ic in index.interconnects_matching_pins(sdf, &t.pins) {
            out.push(Line::from(format!(
                " {} → {}  {} ns",
                ic.from_pin,
                ic.to_pin,
                ns(ic.worst_ns())
            )));
        }
    }
    if out.len() == 2 {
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
    let mut out = vec![
        Line::default(),
        heading("SPEF", &spef.design),
        field("Nets", format!("{} extracted", spef.nets.len())),
        Line::from("Hottest").bold(),
    ];
    for p in spef.top_nets(3) {
        out.push(Line::from(format!(
            " {}  {:.1} ps",
            p.net_name, p.elmore_ps
        )));
        out.push(
            Line::from(format!(
                "   {:.1} fF  {:.1} Ω",
                p.total_cap_ff, p.total_res_ohm
            ))
            .fg(MUTED),
        );
    }
    out
}

/// Die size and counts of a layout opened without RTL.
fn chip_lines(phys: &PhysicalLayout) -> Vec<Line<'static>> {
    vec![
        heading("Chip", &phys.title),
        field("Die", um_size(die_area_bounds(phys))),
        field("Cells", phys.cells.len().to_string()),
        field("Components", phys.component_count().to_string()),
        field("Nets", phys.nets.len().to_string()),
        field("Layers", phys.layers.len().to_string()),
    ]
}

fn phys_cell_lines(phys: &PhysicalLayout, id: u32) -> Vec<Line<'static>> {
    let c = phys.component(id).expect("selected from this layout");
    vec![
        heading("Cell", &c.inst_name),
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

fn dir_glyph(dir: Option<PortDir>) -> &'static str {
    match dir {
        Some(PortDir::Input) => "▷",
        Some(PortDir::Output) => "▶",
        Some(PortDir::InOut) => "◆",
        None => "?",
    }
}
