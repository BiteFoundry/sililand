use std::collections::HashSet;
use std::path::Path;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, List, ListItem, ListState, Paragraph, Sparkline, Wrap};

use super::app::{App, Focus, Modal, Search};
use super::live::{PnrSession, SPEEDS_MS, ViewMode};
use crate::ir::{
    BitRange, DesignRef, InstanceId, Module, ModuleKind, PortConn, PortDir, SourceSpan,
};
use crate::render::render_minimap;

const ACCENT: Color = Color::Cyan;
const MUTED: Color = Color::DarkGray;
const LEGEND: &str = "hjkl:Pan  +/-:Zoom  f:Fit  Enter:Dive  u:Up  /:Search  n:Next  1-9:Layers  v:P&R  g:Surface  m:Minimap  e:SVG  ?:Help  q:Quit";
const PNR_LEGEND: &str = "Space:Play  .:Step  [/]:Speed  r:Replay  t:Heatmap  v:Schematic  hjkl:Pan  +/-:Zoom  f:Fit  Enter:Dive  u:Up  /:Search  1-9:Layers  e:SVG  ?:Help  q:Quit";
/// P&R HUD: seven text rows and a three-row HPWL sparkline inside a border.
const HUD_HEIGHT: u16 = 12;
/// Height of the minimap pane, and the right column height it needs.
const MINIMAP_HEIGHT: u16 = 10;
const MINIMAP_MIN_COLUMN: u16 = 14;
const HELP: [(&str, &str); 23] = [
    ("h j k l, arrows", "Pan (k pans up)"),
    ("H J K L", "Fast pan"),
    ("+ = / -", "Zoom in / out"),
    ("f", "Fit to view"),
    ("mouse", "Click select, drag pan, wheel zoom"),
    ("Enter", "Drill into selected instance"),
    ("Backspace, u", "Up one level"),
    ("Tab, Shift+Tab", "Cycle focus"),
    ("j k Enter", "Move / open in Hierarchy focus"),
    ("n / N", "Next / previous item"),
    ("/", "Search modules, instances, ports, nets"),
    ("1-9", "Toggle layer"),
    ("v", "Switch Schematic / P&R view"),
    ("Space", "P&R: play / pause, replay at the end"),
    (".", "P&R: pause and step one frame"),
    ("[ / ]", "P&R: slower / faster playback"),
    ("r", "P&R: replay from the first frame"),
    ("t", "P&R: toggle congestion heatmap"),
    ("g", "Cycle surface (Box, Braille, HalfBlock, ...)"),
    ("m", "Toggle minimap"),
    ("e", "Save view as <module>.svg"),
    ("Esc", "Close modal / clear selection"),
    ("q, Ctrl+C", "Quit"),
];

impl App {
    pub fn render(&mut self, frame: &mut Frame) {
        let [top, body, bottom] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(1),
        ])
        .areas(frame.area());
        let [side, main, info] = Layout::horizontal([
            Constraint::Length(28),
            Constraint::Min(10),
            Constraint::Length(36),
        ])
        .areas(body);

        let canvas_block = self.pane(Focus::Canvas, format!(" {} ", self.scene.title));
        let canvas = canvas_block.inner(main);
        frame.render_widget(canvas_block, main);
        // First frame and terminal resizes: fit the schematic to the new canvas.
        if canvas != self.canvas {
            self.canvas = canvas;
            self.fit();
        }
        self.surface.render(
            &self.scene,
            &self.camera,
            self.selected,
            canvas,
            frame.buffer_mut(),
        );

        frame.render_widget(Paragraph::new(self.top_line()), top);
        self.render_sidebar(frame, side);
        let mut info = info;
        if let Some(s) = self
            .pnr
            .as_ref()
            .filter(|_| self.view_mode == ViewMode::Pnr)
        {
            let [hud, rest] =
                Layout::vertical([Constraint::Length(HUD_HEIGHT), Constraint::Min(0)]).areas(info);
            render_hud(frame, hud, s);
            info = rest;
        }
        if self.minimap && info.height >= MINIMAP_MIN_COLUMN {
            let [rest, map] =
                Layout::vertical([Constraint::Min(0), Constraint::Length(MINIMAP_HEIGHT)])
                    .areas(info);
            info = rest;
            let block = Block::bordered()
                .title(" Minimap ")
                .border_style(Style::new().fg(MUTED));
            let inner = block.inner(map);
            frame.render_widget(block, map);
            render_minimap(
                &self.scene,
                &self.camera,
                self.canvas,
                inner,
                frame.buffer_mut(),
            );
        }
        frame.render_widget(
            Paragraph::new(self.inspector_lines())
                .wrap(Wrap { trim: false })
                .block(self.pane(Focus::Inspector, " Inspector ")),
            info,
        );
        frame.render_widget(Paragraph::new(self.status_line()), bottom);
        match &self.modal {
            Some(Modal::Help) => render_help(frame),
            Some(Modal::Search(search)) => self.render_search(frame, search),
            None => {}
        }
    }

    fn pane<'a>(&self, focus: Focus, title: impl Into<Line<'a>>) -> Block<'a> {
        let color = if self.focus == focus { ACCENT } else { MUTED };
        Block::bordered()
            .title(title)
            .border_style(Style::new().fg(color))
    }

    fn top_line(&self) -> Line<'static> {
        let mut spans = vec![
            Span::styled(" sililand", Style::new().fg(ACCENT).bold()),
            Span::raw(match self.view_mode {
                ViewMode::Schematic => " ─ [Schematic] ",
                ViewMode::Pnr => " ─ [P&R] ",
            }),
            Span::styled(self.breadcrumb(), Style::new().bold()),
            Span::raw(format!(" ─ Zoom: {:.0}%", self.camera.zoom * 100.0)),
            Span::raw(format!(" ─ Surface: {}", self.surface.kind().label())),
        ];
        let n = self.design.diagnostics.len();
        if n > 0 {
            spans.push(Span::styled(
                format!(" ─ ⚠ {n} diagnostics"),
                Style::new().fg(Color::Yellow),
            ));
        }
        Line::from(spans)
    }

    fn render_sidebar(&self, frame: &mut Frame, area: Rect) {
        let layers_height = self.scene.layers.len() as u16 + 2;
        let [tree_area, layer_area] =
            Layout::vertical([Constraint::Min(3), Constraint::Length(layers_height)]).areas(area);

        let rows: Vec<ListItem> = self
            .tree_rows()
            .iter()
            .map(|p| ListItem::new(self.tree_label(p)))
            .collect();
        let cursor = if self.focus == Focus::Hierarchy {
            Style::new().reversed()
        } else {
            Style::new()
        };
        let mut state = ListState::default().with_selected(Some(self.tree_cursor));
        frame.render_stateful_widget(
            List::new(rows)
                .block(self.pane(Focus::Hierarchy, " Hierarchy "))
                .highlight_style(cursor),
            tree_area,
            &mut state,
        );

        let layers: Vec<Line> = self
            .scene
            .layers
            .iter()
            .enumerate()
            .map(|(i, layer)| {
                let (mark, color) = if layer.visible {
                    ("■", Color::Rgb(layer.color.r, layer.color.g, layer.color.b))
                } else {
                    ("□", MUTED)
                };
                Line::from(vec![
                    Span::raw(format!("[{}]", i + 1)),
                    Span::styled(mark, Style::new().fg(color)),
                    Span::raw(format!(" {}", layer.name)),
                ])
            })
            .collect();
        frame.render_widget(
            Paragraph::new(layers).block(
                Block::bordered()
                    .title(" Layers ")
                    .border_style(Style::new().fg(MUTED)),
            ),
            layer_area,
        );
    }

    fn tree_label(&self, path: &[InstanceId]) -> String {
        let module = self.design.module(self.module_at(path));
        let name = self
            .instance_at(path)
            .map_or_else(|| module.name.to_string(), |i| i.name.to_string());
        let marker = if module.instances.is_empty() {
            "•"
        } else if self.path.0.starts_with(path) {
            "▾"
        } else {
            "▸"
        };
        let current = if path == self.path.0.as_slice() {
            " ◀"
        } else {
            ""
        };
        format!("{}{marker} {name}{current}", "  ".repeat(path.len()))
    }

    fn inspector_lines(&self) -> Vec<Line<'static>> {
        let module = self.module();
        let mut out = Vec::new();
        match self.selected {
            Some(DesignRef::Instance(id)) => {
                let inst = module.instance(id);
                let child = self.design.module(inst.module_id);
                out.push(heading("Instance", &inst.name));
                let kind = match child.kind {
                    ModuleKind::PrimitiveGate(gate) => format!("{gate:?} gate"),
                    kind => format!("{kind:?}"),
                };
                out.push(field("Module", format!("{} ({kind})", child.name)));
                out.push(field("Source", source(inst.source_span.as_ref())));
                out.push(Line::from(format!("Ports ({})", inst.connections.len())).bold());
                for conn in &inst.connections {
                    let dir = conn_port(child, conn).map(|p| p.dir);
                    out.push(Line::from(format!(
                        " {} {} ─ {}",
                        dir_glyph(dir),
                        conn_label(child, conn),
                        conn.expr
                    )));
                }
                let nets: HashSet<_> = inst.connections.iter().flat_map(|c| &c.net_ids).collect();
                out.push(field("Nets", format!("{} connected", nets.len())));
            }
            Some(DesignRef::Net(_, id)) => {
                let net = module.net(id);
                out.push(heading("Net", &net.name));
                out.push(field("Range", range(net.range.as_ref())));
                let mut ends = Vec::new();
                if net.is_port {
                    ends.push(format!("port {}", net.name));
                }
                for inst in &module.instances {
                    let child = self.design.module(inst.module_id);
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
            Some(DesignRef::Port(_, id)) => {
                let port = module.port(id);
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
                out.push(field("Nets", module.nets.len().to_string()));
                out.push(field("Assigns", module.assigns.len().to_string()));
                let diags = &self.design.diagnostics;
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

    fn status_line(&self) -> Line<'static> {
        let mut spans = Vec::new();
        if !self.status.is_empty() {
            spans.push(Span::styled(
                format!(" {} ", self.status),
                Style::new().fg(Color::Black).bg(Color::Yellow),
            ));
            spans.push(Span::raw(" "));
        }
        let legend = match self.view_mode {
            ViewMode::Schematic => LEGEND,
            ViewMode::Pnr => PNR_LEGEND,
        };
        spans.push(Span::styled(legend, Style::new().fg(MUTED)));
        Line::from(spans)
    }

    fn render_search(&self, frame: &mut Frame, search: &Search) {
        let area = centered(frame.area(), 72, 20);
        let block = Block::bordered()
            .title(" Search ")
            .border_style(Style::new().fg(ACCENT));
        let inner = block.inner(area);
        frame.render_widget(Clear, area);
        frame.render_widget(block, area);
        let [input, list] =
            Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(inner);
        frame.render_widget(Paragraph::new(format!("/{}", search.query)), input);
        let hits = search.matches();
        let items: Vec<ListItem> = hits
            .iter()
            .map(|hit| {
                ListItem::new(Line::from(vec![
                    Span::styled(format!("{:<7}", hit.kind), Style::new().fg(MUTED)),
                    Span::raw(hit.label.clone()),
                    Span::styled(
                        format!("  {}", self.path_label(&hit.path.0)),
                        Style::new().fg(MUTED),
                    ),
                ]))
            })
            .collect();
        let mut state =
            ListState::default().with_selected((!hits.is_empty()).then_some(search.cursor));
        frame.render_stateful_widget(
            List::new(items).highlight_style(Style::new().reversed()),
            list,
            &mut state,
        );
    }
}

/// Stage, playback, HPWL and routing figures of the shown frame above a
/// sparkline of the HPWL up to it.
fn render_hud(frame: &mut Frame, area: Rect, s: &PnrSession) {
    let f = s.frame();
    let shown = &s.frames[..=s.cursor];
    let best = shown
        .iter()
        .map(|f| f.placement.hpwl)
        .fold(f64::INFINITY, f64::min);
    let state = if s.playing { "▶" } else { "‖" };
    let mut lines = vec![
        field("Stage", f.stage.label().to_string()),
        field(
            "Frame",
            format!(
                "{}/{} {state} {}ms",
                s.cursor + 1,
                s.frames.len(),
                SPEEDS_MS[s.speed]
            ),
        ),
        field("HPWL", format!("{:.0} (best {best:.0})", f.placement.hpwl)),
    ];
    match &f.routing {
        Some(r) => {
            let pct = (100 * r.routed_nets)
                .checked_div(r.total_nets)
                .unwrap_or(100);
            lines.push(field(
                "Routed",
                format!("{}/{} ({pct}%)", r.routed_nets, r.total_nets),
            ));
            lines.push(field("WL", r.wirelength.to_string()));
            lines.push(field("Vias", r.vias.len().to_string()));
        }
        None => {
            lines.push(field("Routed", format!("-/{}", s.netlist.nets.len())));
            lines.push(field("WL", "-".to_string()));
            lines.push(field("Vias", "-".to_string()));
        }
    }
    lines.push(field("Seed", s.seed.to_string()));

    let block = Block::bordered()
        .title(" P&R HUD ")
        .border_style(Style::new().fg(MUTED));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let [text, spark] =
        Layout::vertical([Constraint::Length(lines.len() as u16), Constraint::Min(0)]).areas(inner);
    frame.render_widget(Paragraph::new(lines), text);

    // One column per frame, sampled down to the width; the lowest HPWL so far
    // is a one-step bar so the trend fills the height.
    let hpwl: Vec<f64> = shown.iter().map(|f| f.placement.hpwl).collect();
    let cols = hpwl.len().min(usize::from(spark.width).max(1));
    let data: Vec<u64> = (0..cols)
        .map(|i| (hpwl[i * hpwl.len() / cols] - best) as u64 + 1)
        .collect();
    frame.render_widget(
        Sparkline::default()
            .data(&data)
            .style(Style::new().fg(ACCENT)),
        spark,
    );
}

fn render_help(frame: &mut Frame) {
    let area = centered(frame.area(), 60, HELP.len() as u16 + 2);
    let lines: Vec<Line> = HELP
        .iter()
        .map(|(keys, what)| {
            Line::from(vec![
                Span::styled(format!(" {keys:<18}"), Style::new().fg(ACCENT)),
                Span::raw(*what),
            ])
        })
        .collect();
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::bordered()
                .title(" Keys ")
                .border_style(Style::new().fg(ACCENT)),
        ),
        area,
    );
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let (w, h) = (width.min(area.width), height.min(area.height));
    Rect::new(
        area.x + (area.width - w) / 2,
        area.y + (area.height - h) / 2,
        w,
        h,
    )
}

fn heading(kind: &str, name: &str) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{kind} "), Style::new().fg(MUTED)),
        Span::styled(name.to_string(), Style::new().fg(ACCENT).bold()),
    ])
}

fn field(name: &str, value: String) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{name:<10}"), Style::new().fg(MUTED)),
        Span::raw(value),
    ])
}

fn source(span: Option<&SourceSpan>) -> String {
    span.map_or_else(
        || "-".to_string(),
        |s| {
            let file = s.file.file_name().map_or(s.file.as_path(), Path::new);
            format!("{}:{}", file.display(), s.line)
        },
    )
}

fn range(r: Option<&BitRange>) -> String {
    r.map_or_else(|| "1 bit".to_string(), BitRange::label)
}

fn conn_port<'m>(child: &'m Module, conn: &PortConn) -> Option<&'m crate::ir::Port> {
    match &conn.port_name {
        Some(name) => child.find_port(name).map(|id| child.port(id)),
        None => child.ports.get(conn.port_index),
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
