use std::collections::HashSet;
use std::path::Path;

use ratatui::Frame;
use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, List, ListItem, ListState, Paragraph, Sparkline};

use super::app::{App, Focus, Modal, Scroll, Search};
use super::live::{FlowSession, PnrSession, SPEEDS_MS, ViewMode};
use crate::ir::{
    BitRange, DesignRef, InstanceId, Module, ModuleKind, PortConn, PortDir, SourceSpan,
};
use crate::phys::PhysicalLayout;
use crate::render::{FrameContext, SurfaceKind};
use crate::scene::{Aabb, Camera, Layer, Point};

const ACCENT: Color = Color::Cyan;
const MUTED: Color = Color::DarkGray;
const LEGEND: &str = "hjkl:Pan  +/-:Zoom  f:Fit  Enter:Dive  u:Up  /:Search  n:Next  1-9:Layers  v:P&R  g:Surface  m:Minimap  e:SVG  ?:Help  q:Quit";
const PNR_LEGEND: &str = "Space:Play  .:Step  [/]:Speed  r:Replay  t:Heatmap  v:Schematic  hjkl:Pan  +/-:Zoom  f:Fit  Enter:Dive  u:Up  /:Search  1-9:Layers  e:SVG  ?:Help  q:Quit";
const LAYOUT_LEGEND: &str = "Tab:Pane  hjkl:Pan  +/-:Zoom  f:Fit  c:Center  d:Ruler  </>:Depth  o/O:Opacity  1-9:Layers  v:View  e:SVG  ?:Help  q:Quit";
const FLOW_LEGEND: &str = "[/]:Stage  Tab:Pane  hjkl:Pan  +/-:Zoom  f:Fit  c:Center  d:Ruler  </>:Depth  o/O:Opacity  1-9:Layers  v:View  e:SVG  ?:Help  q:Quit";
/// Log lines under the flow's stages in the Inspector.
const INSPECTOR_LOG_LINES: usize = 8;
/// P&R HUD: seven text rows and a three-row HPWL sparkline inside a border.
const HUD_HEIGHT: u16 = 12;
/// Height of the minimap pane, and the right column height it needs.
const MINIMAP_HEIGHT: u16 = 10;
const MINIMAP_MIN_COLUMN: u16 = 14;
const HELP: [(&str, &str); 32] = [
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
    ("j k Space", "Move / toggle in Layers focus"),
    ("o / O", "Layers focus: lower / raise opacity"),
    ("< / >", "Layout: less / more cell depth"),
    ("d", "Ruler: click two points (d / Esc ends)"),
    ("c", "Center the other pane on the selection"),
    ("v", "Switch Schematic / P&R view, Split, Layout"),
    ("Space", "P&R: play / pause, replay at the end"),
    (".", "P&R: pause and step one frame"),
    ("[ / ]", "P&R: slower / faster playback"),
    ("[ / ]", "Flow: previous / next stage"),
    ("r", "P&R: replay from the first frame"),
    ("t", "P&R: toggle congestion heatmap"),
    ("g", "Cycle surface (Box, Braille, HalfBlock, ...)"),
    ("m", "Toggle minimap"),
    ("e", "Save view as <module>.svg"),
    ("Esc", "Close modal / clear selection"),
    ("q, Ctrl+C", "Quit"),
    ("z / Z", "Undo / redo a view change"),
    ("j k PgUp PgDn", "Scroll Inspector focus and this help"),
    ("/ on a layout", "Search its cells and nets"),
];

/// Screen regions of one frame.
struct Regions {
    top: Rect,
    side: Rect,
    left: Rect,
    right: Rect,
    info: Rect,
    bottom: Rect,
}

impl App {
    pub fn render(&mut self, frame: &mut Frame) {
        // First frame and resizes: the canvases' first fit, or the same view
        // centre and zoom on the new size.
        self.area = frame.area();
        self.layout_canvases();
        self.refresh_search();
        let Regions {
            top,
            side,
            left,
            right,
            info,
            bottom,
        } = self.regions(frame.area());
        let split = self.view_mode == ViewMode::Split;
        let (canvas, right_canvas) = (self.canvas, self.right_canvas);
        frame.render_widget(self.canvas_block(false), left);
        if split {
            frame.render_widget(self.canvas_block(true), right);
        }
        // The flow's layout pane before its first stage shows what it waits
        // for instead of a scene.
        let waiting = self
            .flow
            .as_ref()
            .filter(|_| self.phys.is_none() && self.pane_view(split) == ViewMode::Layout);
        let modal = self.modal.is_some();
        if waiting.is_none() || split {
            self.surface.render(
                &self.scene,
                &self.camera,
                self.selected,
                canvas,
                frame.buffer_mut(),
                FrameContext {
                    scene_gen: self.scene_gen,
                    obscured: modal,
                },
            );
        }
        if split && waiting.is_none() {
            self.right_surface.render(
                &self.right_scene,
                &self.right_camera,
                self.selected,
                right_canvas,
                frame.buffer_mut(),
                FrameContext {
                    scene_gen: self.right_scene_gen,
                    obscured: modal,
                },
            );
        }
        if let Some(flow) = waiting {
            let area = if split { right_canvas } else { canvas };
            frame.render_widget(Paragraph::new(waiting_lines(flow, area.height)), area);
        }
        if let Some(ruler) = self.ruler
            && let Some(a) = ruler.a
        {
            let (camera, area, surface) = if ruler.right {
                (&self.right_camera, self.right_canvas, &self.right_surface)
            } else {
                (&self.camera, self.canvas, &self.surface)
            };
            let b = ruler.b.unwrap_or(a);
            draw_ruler(frame.buffer_mut(), area, surface.kind(), camera, a, b);
        }

        frame.render_widget(Paragraph::new(self.top_line()), top);
        if !side.is_empty() {
            self.render_sidebar(frame, side);
        }
        if !info.is_empty() {
            self.render_info(frame, info);
        }
        frame.render_widget(Paragraph::new(self.status_line()), bottom);
        match &self.modal {
            Some(Modal::Help) => render_help(frame, &mut self.help_scroll),
            Some(Modal::Search(search)) => self.render_search(frame, search),
            None => {}
        }
    }

    /// Lays a frame out. Below 110 columns the side columns narrow; below 80
    /// they fold away, each back while one of its panels has focus.
    fn regions(&self, area: Rect) -> Regions {
        let [top, body, bottom] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(1),
        ])
        .areas(area);
        let (mut side_w, mut info_w) = match area.width {
            110.. => (28, 36),
            80.. => (22, 28),
            _ => (0, 0),
        };
        if side_w == 0 {
            if matches!(self.focus, Focus::Hierarchy | Focus::Layers) {
                side_w = 28;
            }
            if self.focus == Focus::Inspector {
                info_w = 36;
            }
        }
        let [side, main, info] = Layout::horizontal([
            Constraint::Length(side_w),
            Constraint::Min(10),
            Constraint::Length(info_w),
        ])
        .areas(body);
        let [left, right] = if self.view_mode == ViewMode::Split {
            Layout::horizontal([Constraint::Fill(1); 2]).areas(main)
        } else {
            [main, Rect::default()]
        };
        Regions {
            top,
            side,
            left,
            right,
            info,
            bottom,
        }
    }

    /// Sets the canvases for the last frame's area in the current view.
    pub(super) fn layout_canvases(&mut self) {
        let r = self.regions(self.area);
        let inner = |rect: Rect| Block::bordered().inner(rect);
        self.set_canvases(inner(r.left), inner(r.right));
    }

    /// P&R HUD, minimap and Inspector; the HUD and minimap make room while
    /// the Inspector has focus.
    fn render_info(&mut self, frame: &mut Frame, mut info: Rect) {
        let reading = self.focus == Focus::Inspector;
        if !reading && let Some(s) = self.pnr.as_ref().filter(|_| self.pnr_shown()) {
            let [hud, rest] =
                Layout::vertical([Constraint::Length(HUD_HEIGHT), Constraint::Min(0)]).areas(info);
            render_hud(frame, hud, s);
            info = rest;
        }
        if !reading && self.minimap && info.height >= MINIMAP_MIN_COLUMN {
            let [rest, map] =
                Layout::vertical([Constraint::Min(0), Constraint::Length(MINIMAP_HEIGHT)])
                    .areas(info);
            info = rest;
            let block = Block::bordered()
                .title(" Minimap ")
                .border_style(Style::new().fg(MUTED));
            let inner = block.inner(map);
            frame.render_widget(block, map);
            // The active pane's overview; a layout shows the whole chip.
            let right = self.right_active();
            let (scene, camera, canvas) = if right {
                (&self.right_scene, &self.right_camera, self.right_canvas)
            } else {
                (&self.scene, &self.camera, self.canvas)
            };
            let (scene, generation) = match (&self.overview, self.pane_view(right)) {
                (Some(overview), ViewMode::Layout) => (overview, self.overview_gen),
                _ if right => (scene, self.right_scene_gen),
                _ => (scene, self.scene_gen),
            };
            self.minimap_cache
                .render(generation, scene, camera, canvas, inner, frame.buffer_mut());
        }
        let block = self.pane(Focus::Inspector, " Inspector ");
        let rows = block.inner(info);
        let lines = wrap(self.inspector_lines(), rows.width);
        self.inspector_scroll.fit(lines.len(), rows.height);
        frame.render_widget(
            Paragraph::new(lines)
                .scroll((self.inspector_scroll.at, 0))
                .block(block),
            info,
        );
    }

    fn pane<'a>(&self, focus: Focus, title: impl Into<Line<'a>>) -> Block<'a> {
        let color = if self.focus == focus { ACCENT } else { MUTED };
        Block::bordered()
            .title(title)
            .border_style(Style::new().fg(color))
    }

    /// Border of the main pane, or Split's right pane, with the ruler readout.
    fn canvas_block(&self, right: bool) -> Block<'static> {
        let (focus, scene) = if right {
            (Focus::RightCanvas, &self.right_scene)
        } else {
            (Focus::Canvas, &self.scene)
        };
        let block = self.pane(focus, format!(" {} ", scene.title));
        match self.ruler.filter(|r| r.right == right) {
            Some(ruler) => {
                let unit = if self.pane_view(right) == ViewMode::Layout {
                    "μm"
                } else {
                    "units"
                };
                block.title_bottom(Line::from(ruler.label(unit)).fg(Color::Yellow))
            }
            None => block,
        }
    }

    fn top_line(&self) -> Line<'static> {
        let name = match (&self.phys, &self.flow) {
            (Some(phys), _) if self.view_mode == ViewMode::Layout => phys.title.to_string(),
            (None, Some(flow)) if self.design.is_none() => flow.tool.exe().to_string(),
            _ => self.breadcrumb(),
        };
        let camera = if self.right_active() {
            &self.right_camera
        } else {
            &self.camera
        };
        let mut spans = vec![
            Span::styled(" sililand", Style::new().fg(ACCENT).bold()),
            Span::raw(match self.view_mode {
                ViewMode::Schematic => " ─ [Schematic] ",
                ViewMode::Pnr => " ─ [P&R] ",
                ViewMode::Layout => " ─ [Layout] ",
                ViewMode::Split => " ─ [Split] ",
            }),
            Span::styled(name, Style::new().bold()),
        ];
        if let Some(flow) = &self.flow {
            let (state, color) = match (flow.running, &flow.error) {
                (true, _) => ("Running", Color::Yellow),
                (false, None) => ("Done", Color::Green),
                (false, Some(_)) => ("Failed", Color::Red),
            };
            let stage = match flow.stages.get(flow.cursor) {
                Some(entry) if self.phys.is_some() => format!(
                    " | {} {}/{}",
                    entry.stage.label(),
                    flow.cursor + 1,
                    flow.stages.len()
                ),
                _ => String::new(),
            };
            spans.push(Span::styled(
                format!(" ─ [Flow: {state}{stage}]"),
                Style::new().fg(color).bold(),
            ));
        }
        spans.push(Span::raw(format!(" ─ Zoom: {:.0}%", camera.zoom * 100.0)));
        if self.layout_shown() {
            spans.push(Span::raw(match self.max_depth {
                Some(depth) => format!(" ─ Depth: {depth}"),
                None => " ─ Depth: All".to_string(),
            }));
        }
        spans.push(Span::raw(format!(
            " ─ Surface: {}",
            self.surface.kind().label()
        )));
        let n = self.design.as_ref().map_or(0, |d| d.diagnostics.len());
        if n > 0 {
            spans.push(Span::styled(
                format!(" ─ ⚠ {n} diagnostics"),
                Style::new().fg(Color::Yellow),
            ));
        }
        Line::from(spans)
    }

    fn render_sidebar(&self, frame: &mut Frame, area: Rect) {
        let layer_list = self.layer_list();
        let mut layers_height = layer_list.len() as u16 + 2;
        // Below a hierarchy the layers take at most half the column.
        if self.design.is_some() {
            layers_height = layers_height.min(area.height / 2);
        }
        let [tree_area, layer_area] =
            Layout::vertical([Constraint::Min(3), Constraint::Length(layers_height)]).areas(area);

        match (&self.design, &self.phys) {
            (None, Some(phys)) => frame.render_widget(
                Paragraph::new(vec![
                    heading("Top", &phys.title),
                    field("Die", um_size(phys.bounds)),
                ])
                .block(self.pane(Focus::Hierarchy, " Chip ")),
                tree_area,
            ),
            (None, None) => frame.render_widget(
                Paragraph::new(Line::from("Waiting for the first stage").fg(MUTED))
                    .block(self.pane(Focus::Hierarchy, " Chip ")),
                tree_area,
            ),
            _ => self.render_tree(frame, tree_area),
        }

        let layers: Vec<ListItem> = layer_list
            .iter()
            .enumerate()
            .map(|(i, layer)| {
                let (mark, color) = if layer.visible {
                    ("■", Color::Rgb(layer.color.r, layer.color.g, layer.color.b))
                } else {
                    ("□", MUTED)
                };
                // Keys 1-9 reach the first nine layers.
                let key = if i < 9 {
                    format!("[{}]", i + 1)
                } else {
                    "   ".to_string()
                };
                let alpha = match layer.opacity {
                    255 => String::new(),
                    a => format!(" {}%", u32::from(a) * 100 / 255),
                };
                ListItem::new(Line::from(vec![
                    Span::raw(key),
                    Span::styled(mark, Style::new().fg(color)),
                    Span::raw(format!(" {}{alpha}", layer.name)),
                ]))
            })
            .collect();
        let mut state = ListState::default()
            .with_selected((self.focus == Focus::Layers).then_some(self.layer_cursor));
        frame.render_stateful_widget(
            List::new(layers)
                .block(self.pane(Focus::Layers, " Layers "))
                .highlight_style(Style::new().reversed()),
            layer_area,
            &mut state,
        );
    }

    /// Layers of the active pane: the physical layers when it shows the layout.
    fn layer_list(&self) -> &[Layer] {
        let right = self.right_active();
        match (&self.phys, self.pane_view(right)) {
            (Some(phys), ViewMode::Layout) => &phys.layers,
            (None, ViewMode::Layout) => &[],
            _ if right => &self.right_scene.layers,
            _ => &self.scene.layers,
        }
    }

    fn render_tree(&self, frame: &mut Frame, tree_area: Rect) {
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
    }

    fn tree_label(&self, path: &[InstanceId]) -> String {
        let module = self.rtl().module(self.module_at(path));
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

    /// The item lines, made again only for a new selection, level or layout,
    /// then the flow's stages and latest log.
    fn inspector_lines(&mut self) -> Vec<Line<'static>> {
        let key = (self.selected, self.path.clone(), self.overview_gen);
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
            out.extend(flow_lines(flow, self.phys.is_some()));
        }
        out
    }

    /// The selected item, the current module, or the chip of a lone layout.
    fn item_lines(&self) -> Vec<Line<'static>> {
        if let Some(phys) = &self.phys {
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
            Some(DesignRef::Net(mod_id, id)) => {
                let module = self.rtl().module(mod_id);
                let net = module.net(id);
                out.push(heading("Net", &net.name));
                out.push(field("Range", range(net.range.as_ref())));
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
            ViewMode::Layout | ViewMode::Split if self.flow.is_some() => FLOW_LEGEND,
            ViewMode::Layout | ViewMode::Split => LAYOUT_LEGEND,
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
        // Only the rows on screen, scrolled so the cursor's row is the last.
        let height = usize::from(list.height);
        let offset = (search.cursor + 1).saturating_sub(height);
        let items: Vec<ListItem> = hits
            .iter()
            .skip(offset)
            .take(height)
            .map(|hit| {
                ListItem::new(Line::from(vec![
                    Span::styled(format!("{:<7}", hit.kind), Style::new().fg(MUTED)),
                    Span::raw(hit.label.clone()),
                    Span::styled(
                        if hit.physical() {
                            String::new()
                        } else {
                            format!("  {}", self.path_label(&hit.path.0))
                        },
                        Style::new().fg(MUTED),
                    ),
                ]))
            })
            .collect();
        let mut state = ListState::default()
            .with_selected((!hits.is_empty()).then_some(search.cursor.saturating_sub(offset)));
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

/// Line from A to B with both ends marked, over the measured pane drawn by
/// a `kind` surface. Only the part on screen is stepped through.
fn draw_ruler(
    buf: &mut Buffer,
    area: Rect,
    kind: SurfaceKind,
    camera: &Camera,
    a: Point,
    b: Point,
) {
    if area.is_empty() {
        return;
    }
    let (ax, ay) = camera.world_to_screen(a);
    let (bx, by) = camera.world_to_screen(b);
    let (w, h) = (f64::from(area.width), f64::from(area.height));
    // A graphics image is sent from the pane's first cell and covers the
    // others; ruler cells are sent every frame so they show over it.
    let graphic = matches!(kind, SurfaceKind::Kitty | SurfaceKind::Sixel);
    let style = Style::new().fg(Color::Yellow).bold();
    let mut put = |x: f64, y: f64, symbol: &str| {
        if !(0.0..w).contains(&x) || !(0.0..h).contains(&y) {
            return;
        }
        let pos = (area.x + x as u16, area.y + y as u16);
        if graphic && pos == (area.x, area.y) {
            return;
        }
        let cell = &mut buf[pos];
        cell.set_symbol(symbol).set_style(style);
        if graphic {
            cell.set_diff_option(CellDiffOption::AlwaysUpdate);
        }
    };
    let (dx, dy) = (bx - ax, by - ay);
    if let Some((t0, t1)) = clip_segment(ax, ay, dx, dy, w, h) {
        let (x0, y0) = (ax + dx * t0, ay + dy * t0);
        let (sx, sy) = (dx * (t1 - t0), dy * (t1 - t0));
        let steps = sx.abs().max(sy.abs()).ceil().max(1.0);
        for i in 0..=steps as usize {
            let t = i as f64 / steps;
            put(x0 + sx * t, y0 + sy * t, "·");
        }
    }
    put(ax, ay, "◆");
    put(bx, by, "◆");
    // Sixel paints its image from the first cell alone, the others being
    // skipped, so marks the ruler leaves are painted over only when that cell
    // is sent again. Tinted by where the ruler lies (the image leaves it
    // uncoloured), it differs, and is sent, as the ruler appears, moves and
    // goes; its symbol and diff option stay as the image set them.
    if kind == SurfaceKind::Sixel {
        let key = [ax, ay, bx, by].iter().fold(0_u64, |k, v| {
            (k ^ v.to_bits()).wrapping_mul(0x0100_0000_01b3)
        });
        let [r, g, b, ..] = key.to_le_bytes();
        buf[(area.x, area.y)].set_fg(Color::Rgb(r, g, b));
    }
}

/// Liang-Barsky: the parameters `t0 <= t1` in `[0, 1]` of the part of
/// `(x, y) + t (dx, dy)` inside `[0, w] × [0, h]`, or `None` when it misses.
fn clip_segment(x: f64, y: f64, dx: f64, dy: f64, w: f64, h: f64) -> Option<(f64, f64)> {
    let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
    for (p, q) in [(-dx, x), (dx, w - x), (-dy, y), (dy, h - y)] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else if p < 0.0 {
            t0 = t0.max(q / p);
        } else {
            t1 = t1.min(q / p);
        }
    }
    (t0 <= t1).then_some((t0, t1))
}

/// The layout pane before the first stage: what the run waits for, the
/// error if it ended, and as much of its log as fits.
fn waiting_lines(flow: &FlowSession, height: u16) -> Vec<Line<'static>> {
    let exe = flow.tool.exe();
    let title = if flow.running {
        format!(" Waiting for the first stage from {exe}")
    } else {
        format!(" {exe} ended before its first stage")
    };
    let mut out = vec![
        Line::from(title).fg(ACCENT).bold(),
        Line::from(format!(" Run: {}", flow.run_dir.display())).fg(MUTED),
    ];
    if let Some(err) = &flow.error {
        out.push(Line::from(format!(" {err}")).fg(Color::Red));
    }
    out.push(Line::default());
    let room = usize::from(height).saturating_sub(out.len());
    out.extend(log_tail(flow, room));
    out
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
fn log_tail(flow: &FlowSession, n: usize) -> Vec<Line<'static>> {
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

fn um_size(b: Aabb) -> String {
    format!("{:.3} × {:.3} μm", b.width(), b.height())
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

fn render_help(frame: &mut Frame, scroll: &mut Scroll) {
    let area = centered(frame.area(), 60, HELP.len() as u16 + 2);
    scroll.fit(HELP.len(), area.height.saturating_sub(2));
    let lines: Vec<Line> = HELP
        .iter()
        .map(|(keys, what)| {
            Line::from(vec![
                Span::styled(format!(" {keys:<18}"), Style::new().fg(ACCENT)),
                Span::raw(*what),
            ])
        })
        .collect();
    let mut block = Block::bordered()
        .title(" Keys ")
        .border_style(Style::new().fg(ACCENT));
    if scroll.max > 0 {
        block = block.title_bottom(" j/k: Scroll ");
    }
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(lines).scroll((scroll.at, 0)).block(block),
        area,
    );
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
