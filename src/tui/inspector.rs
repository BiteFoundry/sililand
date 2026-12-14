//! The Inspector panel: the selected item, the current module or the chip,
//! and a flow run's stages and log.

use std::collections::HashSet;
use std::path::Path;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::app::{App, Focus};
use super::flow_session::FlowSession;
use super::view::{MUTED, field, heading, um_size};
use crate::ir::{
    BitRange, CellPinMeta, Design, DesignRef, HierarchyPath, Instance, Module, ModuleKind, NetKind,
    PortConn, PortDir, SourceSpan,
};
use crate::phys::PhysicalLayout;

/// Log lines under the flow's stages in the Inspector.
const INSPECTOR_LOG_LINES: usize = 8;

/// What the Inspector's item lines depend on: selection, level, layout, and
/// shared analysis overlay generation.
pub(super) type InspectorKey = (Option<DesignRef>, HierarchyPath, u64, u64);

impl App {
    /// The Inspector in `area`, wrapped to its width and scrolled.
    pub(super) fn render_inspector(&mut self, frame: &mut Frame, area: Rect) {
        let block = self.pane_block(Focus::Inspector, " Inspector ");
        let rows = block.inner(area);
        let lines = wrap(self.inspector_lines(), rows.width);
        self.inspector_scroll.fit(lines.len(), rows.height);
        frame.render_widget(
            Paragraph::new(lines)
                .scroll((self.inspector_scroll.at, 0))
                .block(block),
            area,
        );
    }

    /// The item lines, made again only for a new selection, level or layout,
    /// then the flow's stages and latest log.
    fn inspector_lines(&mut self) -> Vec<Line<'static>> {
        let key = (
            self.selected,
            self.path.clone(),
            self.layout.overview_gen,
            self.overlay_gen,
        );
        if self.inspector_cache.as_ref().is_none_or(|(k, _)| *k != key) {
            // A new item shows from its top.
            self.inspector_scroll.at = 0;
            self.inspector_cache = Some((key, self.item_lines()));
        }
        let mut out = self
            .inspector_cache
            .as_ref()
            .map_or_else(Vec::new, |(_, lines)| lines.clone());
        if let Some(flow) = &self.flow {
            out.extend(flow_lines(flow, self.layout.phys.is_some()));
        }
        out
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
        let module = self.module();
        let mut out = Vec::new();
        match self.selected {
            Some(DesignRef::Instance(mod_id, id)) => {
                // A layout click in Split can select an item of the top while
                // a submodule is shown, so each reference names its module.
                let inst = self.rtl().module(mod_id).instance(id);
                let child = self.rtl().module(inst.module_id);
                out.push(heading("Instance", &inst.name));
                let kind = match child.kind {
                    ModuleKind::PrimitiveGate(gate) => format!("{gate:?} gate"),
                    kind => format!("{kind:?}"),
                };
                out.push(field("Module", format!("{} ({kind})", child.name)));
                if let Some(cell) = self.rtl().cell_meta(inst.module_id) {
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
                    let mut line = format!(
                        " {} {} ─ {}",
                        dir_glyph(dir),
                        conn_label(child, conn),
                        conn.expr
                    );
                    if let Some(pin) = cell_pin(self.rtl(), inst, conn) {
                        if pin.is_clock {
                            line.push_str(" [CLK]");
                        }
                        if pin.is_pg {
                            line.push_str(" [PG]");
                        }
                        if let Some(pf) = pin.capacitance_pf {
                            line.push_str(&format!(" Cap {}", cap(pf)));
                        }
                    }
                    out.push(Line::from(line));
                }
                let nets: HashSet<_> = inst.connections.iter().flat_map(|c| &c.net_ids).collect();
                out.push(field("Nets", format!("{} connected", nets.len())));
            }
            Some(DesignRef::Net(mod_id, id)) => {
                let module = self.rtl().module(mod_id);
                let net = module.net(id);
                out.push(heading("Net", &net.name));
                out.push(field("Range", range(net.range.as_ref())));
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
                        conns.filter_map(|c| cell_pin(self.rtl(), inst, c))
                    })
                    .filter(|p| p.dir == PortDir::Input)
                    .filter_map(|p| p.capacitance_pf)
                    .reduce(|a, b| a + b);
                if let Some(pf) = load {
                    out.push(field("Load Cap", cap(pf)));
                }
                let mut ends = Vec::new();
                if net.is_port {
                    ends.push(format!("port {}", net.name));
                }
                for inst in &module.instances {
                    let child = self.rtl().module(inst.module_id);
                    for conn in inst.connections.iter().filter(|c| c.net_ids.contains(&id)) {
                        ends.push(format!("{}.{}", inst.name, conn_label(child, conn)));
                    }
                }
                for a in &module.assigns {
                    if a.lhs_nets.contains(&id) || a.rhs_nets.contains(&id) {
                        ends.push(format!("assign {} = {}", a.lhs_expr, a.rhs_expr));
                    }
                }
                out.push(Line::from(format!("Endpoints ({})", ends.len())).bold());
                out.extend(ends.into_iter().map(|e| Line::from(format!(" {e}"))));
            }
            Some(DesignRef::Port(mod_id, id)) => {
                let port = self.rtl().module(mod_id).port(id);
                out.push(heading("Port", &port.name));
                out.push(field("Dir", format!("{:?}", port.dir)));
                out.push(field("Range", range(port.range.as_ref())));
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
                    .filter_map(|i| self.rtl().cell_meta(i.module_id)?.area)
                    .reduce(|a, b| a + b);
                if let Some(area) = area {
                    out.push(field("Cell Area", format!("{area:.3}")));
                }
                out.push(field("Nets", module.nets.len().to_string()));
                out.push(field("Assigns", module.assigns.len().to_string()));
                let diags = &self.rtl().diagnostics;
                if !diags.is_empty() {
                    out.push(
                        Line::from(format!("Diagnostics ({})", diags.len()))
                            .fg(Color::Yellow)
                            .bold(),
                    );
                    out.extend(diags.iter().map(|d| Line::from(super::describe(d))));
                }
            }
        }
        out
    }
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

/// Die size and counts of a layout opened without RTL.
fn chip_lines(phys: &PhysicalLayout) -> Vec<Line<'static>> {
    vec![
        heading("Chip", &phys.title),
        field("Die", um_size(phys.bounds)),
        field("Cells", phys.cells.len().to_string()),
        field("Components", phys.components.len().to_string()),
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
        let cells: Vec<(char, Style, usize)> = line
            .spans
            .iter()
            .flat_map(|s| s.content.chars().map(move |c| (c, s.style)))
            .map(|(c, style)| (c, style, Span::raw(c.to_string()).width()))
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
