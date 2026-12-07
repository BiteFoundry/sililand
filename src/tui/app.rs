use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};
use smol_str::SmolStr;

use super::live::{PnrSession, ViewMode};
use crate::export::svg::{SvgTheme, export_svg};
use crate::ir::{
    Design, DesignRef, HierarchyPath, Instance, InstanceId, Module, ModuleId, ModuleKind,
};
use crate::pnr::PnrConfig;
use crate::render::{
    BoxSurface, RenderSurface, SurfaceKind, TerminalCaps, available_surfaces, create_surface,
};
use crate::scene::{Aabb, Camera, Layer, Scene};
use crate::schematic::layout_module;

/// Keyboard pan step in screen cells; `H/J/K/L` pan three times as far.
const PAN_X: f64 = 4.0;
const PAN_Y: f64 = 2.0;
const ZOOM_STEP: f64 = 1.25;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Canvas,
    Hierarchy,
    Inspector,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub kind: &'static str,
    pub label: String,
    /// Hierarchy level to show; `target` is selected in that level's scene.
    pub path: HierarchyPath,
    pub target: Option<DesignRef>,
}

#[derive(Debug, Clone)]
pub struct Search {
    pub query: String,
    pub cursor: usize,
    entries: Vec<SearchHit>,
}

impl Search {
    /// Entries whose label contains the query, ignoring case.
    pub fn matches(&self) -> Vec<&SearchHit> {
        let query = self.query.to_lowercase();
        self.entries
            .iter()
            .filter(|e| e.label.to_lowercase().contains(&query))
            .collect()
    }
}

#[derive(Debug, Clone)]
pub enum Modal {
    Help,
    Search(Search),
}

pub struct App {
    pub design: Design,
    pub top: ModuleId,
    pub path: HierarchyPath,
    pub scene: Scene,
    pub camera: Camera,
    pub selected: Option<DesignRef>,
    pub focus: Focus,
    pub tree_cursor: usize,
    pub modal: Option<Modal>,
    pub status: String,
    /// Directory `e` writes `<module>.svg` into; empty means the working directory.
    pub export_dir: PathBuf,
    /// Whether the Braille overview shows below the Inspector (`m`).
    pub minimap: bool,
    pub quit: bool,
    /// Terminal capabilities from startup, for `g` surface cycling.
    pub caps: TerminalCaps,
    pub(super) surface: Box<dyn RenderSurface>,
    /// Canvas area of the last frame, used for fitting, zooming and mouse hits.
    pub(super) canvas: Rect,
    drag: Option<(u16, u16)>,
    /// Schematic or physical layout of the current module (`v`).
    pub(super) view_mode: ViewMode,
    /// The run shown in the P&R view; kept while the schematic is shown.
    pub(super) pnr: Option<PnrSession>,
    /// Seed and playback for runs of newly opened modules.
    pub(super) pnr_seed: u64,
    pub(super) pnr_animate: bool,
    /// Layer visibility of each view, kept across modules and frames.
    schematic_layers: Vec<bool>,
    pub(super) pnr_layers: Vec<bool>,
}

impl App {
    pub fn new(design: Design) -> Self {
        Self::with_surface(design, TerminalCaps::from_env(), Box::new(BoxSurface))
    }

    pub fn with_surface(
        design: Design,
        caps: TerminalCaps,
        surface: Box<dyn RenderSurface>,
    ) -> Self {
        let top = design.primary_top().expect("a parsed design has a module");
        let scene = layout_module(&design, top);
        let status = match design.diagnostics.len() {
            0 => String::new(),
            n => format!("{n} parse diagnostics, see Inspector"),
        };
        Self {
            design,
            top,
            path: HierarchyPath::default(),
            scene,
            camera: Camera::default(),
            selected: None,
            focus: Focus::Canvas,
            tree_cursor: 0,
            modal: None,
            status,
            export_dir: PathBuf::new(),
            minimap: true,
            quit: false,
            caps,
            surface,
            canvas: Rect::default(),
            drag: None,
            view_mode: ViewMode::Schematic,
            pnr: None,
            pnr_seed: PnrConfig::default().seed,
            pnr_animate: false,
            schematic_layers: visibility(Layer::default_schematic_layers()),
            pnr_layers: visibility(Layer::default_pnr_layers()),
        }
    }

    pub fn canvas(&self) -> Rect {
        self.canvas
    }

    pub fn surface_kind(&self) -> SurfaceKind {
        self.surface.kind()
    }

    pub fn module_id(&self) -> ModuleId {
        self.module_at(&self.path.0)
    }

    pub fn module(&self) -> &Module {
        self.design.module(self.module_id())
    }

    pub(super) fn module_at(&self, path: &[InstanceId]) -> ModuleId {
        path.iter().fold(self.top, |m, id| {
            self.design.module(m).instance(*id).module_id
        })
    }

    /// The instance a non-empty path ends at.
    pub(super) fn instance_at(&self, path: &[InstanceId]) -> Option<&Instance> {
        let (last, parent) = path.split_last()?;
        Some(self.design.module(self.module_at(parent)).instance(*last))
    }

    pub fn breadcrumb(&self) -> String {
        self.path_label(&self.path.0)
    }

    pub(super) fn path_label(&self, path: &[InstanceId]) -> String {
        let mut parts = vec![self.design.module(self.top).name.to_string()];
        parts.extend(
            (1..=path.len())
                .filter_map(|n| self.instance_at(&path[..n]).map(|i| i.name.to_string())),
        );
        parts.join(" > ")
    }

    /// Every instance path under the top, depth first, starting with the top.
    pub fn hierarchy(&self) -> Vec<Vec<InstanceId>> {
        let mut out = Vec::new();
        let mut stack = vec![Vec::new()];
        while let Some(path) = stack.pop() {
            for inst in self
                .design
                .module(self.module_at(&path))
                .instances
                .iter()
                .rev()
            {
                let mut child = path.clone();
                child.push(inst.id);
                stack.push(child);
            }
            out.push(path);
        }
        out
    }

    /// Sidebar rows: the top plus the children of every level on the current path.
    pub fn tree_rows(&self) -> Vec<Vec<InstanceId>> {
        self.hierarchy()
            .into_iter()
            .filter(|p| {
                p.split_last()
                    .is_none_or(|(_, parent)| self.path.0.starts_with(parent))
            })
            .collect()
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.quit = true;
            return;
        }
        self.status.clear();
        match self.modal {
            Some(Modal::Help) => {
                if matches!(key.code, KeyCode::Esc | KeyCode::Char('?' | 'q')) {
                    self.modal = None;
                }
                return;
            }
            Some(Modal::Search(_)) => return self.search_key(key.code),
            None => {}
        }
        if self.focus == Focus::Hierarchy && self.tree_key(key.code) {
            return;
        }
        if let Some((dx, dy)) = pan_step(key.code) {
            self.camera
                .pan(dx / self.camera.zoom, dy / self.camera.zoom);
            return;
        }
        let (w, h) = self.canvas_size();
        match key.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('+' | '=') => self.camera.zoom_at(ZOOM_STEP, w / 2.0, h / 2.0),
            KeyCode::Char('-') => self.camera.zoom_at(1.0 / ZOOM_STEP, w / 2.0, h / 2.0),
            KeyCode::Char('f') => self.fit(),
            KeyCode::Enter => self.drill_down(),
            KeyCode::Backspace | KeyCode::Char('u') => self.go_up(),
            KeyCode::Tab => self.focus = cycle_focus(self.focus, 1),
            KeyCode::BackTab => self.focus = cycle_focus(self.focus, 2),
            KeyCode::Char('n') => self.cycle_selection(true),
            KeyCode::Char('N') => self.cycle_selection(false),
            KeyCode::Char('/') => {
                self.modal = Some(Modal::Search(Search {
                    query: String::new(),
                    cursor: 0,
                    entries: self.search_entries(),
                }));
            }
            KeyCode::Char(c @ '1'..='9') => self.toggle_layer(c as usize - '1' as usize),
            // Congestion is the third P&R layer, the same as key `3`.
            KeyCode::Char('t') if self.view_mode == ViewMode::Pnr => self.toggle_layer(2),
            KeyCode::Char(' ' | '.' | '[' | ']' | 'r') => self.playback_key(key.code),
            KeyCode::Char('v') => self.set_view(match self.view_mode {
                ViewMode::Schematic => ViewMode::Pnr,
                ViewMode::Pnr => ViewMode::Schematic,
            }),
            KeyCode::Char('e') => self.export(),
            KeyCode::Char('g') => self.cycle_surface(),
            KeyCode::Char('m') => self.minimap = !self.minimap,
            KeyCode::Char('?') => self.modal = Some(Modal::Help),
            KeyCode::Esc => self.selected = None,
            _ => {}
        }
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent) {
        let c = self.canvas;
        let inside = c.contains(Position::new(mouse.column, mouse.row));
        // Centre of the clicked cell, relative to the canvas.
        let sx = f64::from(mouse.column) - f64::from(c.x) + 0.5;
        let sy = f64::from(mouse.row) - f64::from(c.y) + 0.5;
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) if inside => {
                self.focus = Focus::Canvas;
                let world = self.camera.screen_to_world(sx, sy);
                self.selected = self.scene.hit_test(world, 0.75 / self.camera.zoom);
                self.drag = Some((mouse.column, mouse.row));
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if let Some((x, y)) = self.drag {
                    let z = self.camera.zoom;
                    let dx = f64::from(x) - f64::from(mouse.column);
                    let dy = f64::from(y) - f64::from(mouse.row);
                    self.camera.pan(dx / z, dy / z);
                    self.drag = Some((mouse.column, mouse.row));
                }
            }
            MouseEventKind::Up(_) => self.drag = None,
            MouseEventKind::ScrollUp if inside => self.camera.zoom_at(ZOOM_STEP, sx, sy),
            MouseEventKind::ScrollDown if inside => self.camera.zoom_at(1.0 / ZOOM_STEP, sx, sy),
            _ => {}
        }
    }

    pub fn fit(&mut self) {
        let (w, h) = self.canvas_size();
        self.camera.fit_to(self.scene.bounds, w, h);
    }

    fn canvas_size(&self) -> (f64, f64) {
        (f64::from(self.canvas.width), f64::from(self.canvas.height))
    }

    /// Shows the module at `path` (fitted, when the level changes) and selects
    /// `target` in it, centred on screen.
    pub fn goto(&mut self, path: HierarchyPath, target: Option<DesignRef>) {
        if path != self.path {
            self.path = path;
            self.relayout();
            self.fit();
        }
        self.selected = target;
        if let Some(target) = target {
            self.center_on(target);
        }
    }

    /// Shows the module at `self.path` in the current view.
    fn relayout(&mut self) {
        self.show_module();
        self.tree_cursor = self
            .tree_rows()
            .iter()
            .position(|p| *p == self.path.0)
            .unwrap_or(0);
    }

    /// Replaces the design after its files changed. A failed or partial parse
    /// keeps the current view; a clean one reopens the same instance path by
    /// name with the same camera, or the top when that path is gone.
    pub fn reload(&mut self, result: Result<Design>) {
        let design = match result {
            Ok(design) if design.diagnostics.is_empty() => design,
            Ok(design) => {
                self.status = format!(
                    "Reload skipped, {} parse diagnostics: {}",
                    design.diagnostics.len(),
                    super::describe(&design.diagnostics[0])
                );
                return;
            }
            Err(err) => {
                let msg = format!("{err:#}");
                self.status = format!(
                    "Reload failed: {}",
                    msg.lines().map(str::trim).collect::<Vec<_>>().join(" ")
                );
                return;
            }
        };
        let mut module = self.top;
        let names: Vec<SmolStr> = self
            .path
            .0
            .iter()
            .map(|id| {
                let inst = self.design.module(module).instance(*id);
                module = inst.module_id;
                inst.name.clone()
            })
            .collect();

        self.top = design.primary_top().expect("a parsed design has a module");
        self.design = design;
        let mut module = self.top;
        let found: Option<Vec<InstanceId>> = names
            .iter()
            .map(|name| {
                let inst = self
                    .design
                    .module(module)
                    .instances
                    .iter()
                    .find(|i| i.name == *name)?;
                module = inst.module_id;
                (!self.design.module(module).kind.is_leaf()).then_some(inst.id)
            })
            .collect();

        self.selected = None;
        self.pnr = None;
        if matches!(self.modal, Some(Modal::Search(_))) {
            self.modal = None;
        }
        self.path = HierarchyPath(found.clone().unwrap_or_default());
        self.relayout();
        self.status = if found.is_some() {
            "Reloaded".to_string()
        } else {
            self.fit();
            "Reloaded (path removed, returned to top)".to_string()
        };
    }

    /// Shows the current module in `mode`, fitted and centred on the
    /// selection, which is kept.
    pub(super) fn set_view(&mut self, mode: ViewMode) {
        self.view_mode = mode;
        self.show_module();
        self.fit();
        if let Some(target) = self.selected {
            self.center_on(target);
        }
    }

    /// Builds the current module's scene in the current view; the P&R view
    /// starts a new run when the module changed.
    fn show_module(&mut self) {
        let module_id = self.module_id();
        match self.view_mode {
            ViewMode::Schematic => {
                self.scene = layout_module(&self.design, module_id);
                for (layer, &visible) in self.scene.layers.iter_mut().zip(&self.schematic_layers) {
                    layer.visible = visible;
                }
            }
            ViewMode::Pnr => {
                if self
                    .pnr
                    .as_ref()
                    .is_none_or(|s| s.netlist.module_id != module_id)
                {
                    self.pnr = Some(PnrSession::start(
                        &self.design,
                        module_id,
                        self.pnr_seed,
                        self.pnr_animate,
                    ));
                }
                self.show_frame();
            }
        }
    }

    /// Toggles the layer at `index` of the current view.
    fn toggle_layer(&mut self, index: usize) {
        let layers = match self.view_mode {
            ViewMode::Schematic => &mut self.schematic_layers,
            ViewMode::Pnr => &mut self.pnr_layers,
        };
        if let Some(visible) = layers.get_mut(index) {
            *visible = !*visible;
        }
        self.scene.toggle_layer(index);
    }

    fn cycle_surface(&mut self) {
        let kinds = available_surfaces(&self.caps);
        let next = kinds
            .iter()
            .position(|k| *k == self.surface.kind())
            .map_or(0, |i| (i + 1) % kinds.len());
        match create_surface(kinds[next], &self.caps) {
            Ok(surface) => {
                self.surface = surface;
                self.status = format!("Surface: {}", kinds[next].label());
            }
            Err(err) => self.status = err.to_string(),
        }
    }

    fn center_on(&mut self, target: DesignRef) {
        let bounds = self
            .scene
            .items
            .iter()
            .filter(|i| i.design_ref == Some(target))
            .map(|i| i.bounds())
            .reduce(Aabb::union);
        if let Some(b) = bounds {
            let (w, h) = self.canvas_size();
            let c = b.center();
            self.camera.offset_x = c.x - w / 2.0 / self.camera.zoom;
            self.camera.offset_y = c.y - h / 2.0 / self.camera.zoom;
        }
    }

    fn drill_down(&mut self) {
        let Some(DesignRef::Instance(id)) = self.selected else {
            return;
        };
        let inst = self.module().instance(id);
        match self.design.module(inst.module_id).kind {
            ModuleKind::BlackBox => {
                self.status = format!("{} is a BlackBox", inst.name);
                return;
            }
            ModuleKind::PrimitiveGate(_) => {
                self.status = format!("{} is a primitive gate", inst.name);
                return;
            }
            ModuleKind::UserModule => {}
        }
        let mut path = self.path.clone();
        path.push(id);
        self.goto(path, None);
    }

    fn go_up(&mut self) {
        let mut path = self.path.clone();
        if let Some(id) = path.pop() {
            self.goto(path, None);
            self.selected = Some(DesignRef::Instance(id));
        }
    }

    /// Opens a hierarchy path; a BlackBox instance is selected in its parent.
    fn open_path(&mut self, path: Vec<InstanceId>) {
        match path.split_last() {
            Some((last, parent)) if self.design.module(self.module_at(&path)).kind.is_leaf() => {
                self.goto(
                    HierarchyPath(parent.to_vec()),
                    Some(DesignRef::Instance(*last)),
                );
            }
            _ => self.goto(HierarchyPath(path), None),
        }
    }

    fn tree_key(&mut self, code: KeyCode) -> bool {
        let rows = self.tree_rows();
        match code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.tree_cursor = self.tree_cursor.saturating_sub(1)
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.tree_cursor = (self.tree_cursor + 1).min(rows.len() - 1)
            }
            KeyCode::Enter => self.open_path(rows[self.tree_cursor.min(rows.len() - 1)].clone()),
            _ => return false,
        }
        true
    }

    /// Steps the selection through the scene's instances, then ports, then nets.
    fn cycle_selection(&mut self, forward: bool) {
        let mut seen = HashSet::new();
        let mut refs: Vec<DesignRef> = self
            .scene
            .items
            .iter()
            .filter_map(|i| i.design_ref)
            .filter(|r| seen.insert(*r))
            .collect();
        refs.sort_by_key(|r| match r {
            DesignRef::Instance(_) => 0,
            DesignRef::Port(..) => 1,
            _ => 2,
        });
        let n = refs.len();
        if n == 0 {
            return;
        }
        let current = self
            .selected
            .and_then(|s| refs.iter().position(|r| *r == s));
        let next = match (current, forward) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
        };
        self.selected = Some(refs[next]);
        self.center_on(refs[next]);
    }

    fn search_entries(&self) -> Vec<SearchHit> {
        let top = self.design.module(self.top);
        let mut out = vec![SearchHit {
            kind: "module",
            label: top.name.to_string(),
            path: HierarchyPath::default(),
            target: None,
        }];
        for path in self.hierarchy() {
            if let Some(inst) = self.instance_at(&path) {
                out.push(SearchHit {
                    kind: "inst",
                    label: format!("{} : {}", inst.name, inst.module_name),
                    path: HierarchyPath(path[..path.len() - 1].to_vec()),
                    target: Some(DesignRef::Instance(inst.id)),
                });
            }
            let id = self.module_at(&path);
            let module = self.design.module(id);
            if module.kind.is_leaf() {
                continue;
            }
            for port in &module.ports {
                out.push(SearchHit {
                    kind: "port",
                    label: port.name.to_string(),
                    path: HierarchyPath(path.clone()),
                    target: Some(DesignRef::Port(id, port.id)),
                });
            }
            for net in &module.nets {
                out.push(SearchHit {
                    kind: "net",
                    label: net.name.to_string(),
                    path: HierarchyPath(path.clone()),
                    target: Some(DesignRef::Net(id, net.id)),
                });
            }
        }
        out
    }

    fn search_key(&mut self, code: KeyCode) {
        let Some(Modal::Search(search)) = &mut self.modal else {
            return;
        };
        match code {
            KeyCode::Esc => self.modal = None,
            KeyCode::Enter => {
                if let Some(hit) = search.matches().get(search.cursor).map(|h| (*h).clone()) {
                    self.modal = None;
                    self.goto(hit.path, hit.target);
                }
            }
            KeyCode::Up => search.cursor = search.cursor.saturating_sub(1),
            KeyCode::Down => {
                search.cursor = (search.cursor + 1).min(search.matches().len().saturating_sub(1));
            }
            KeyCode::Backspace => {
                search.query.pop();
                search.cursor = 0;
            }
            KeyCode::Char(c) => {
                search.query.push(c);
                search.cursor = 0;
            }
            _ => {}
        }
    }

    fn export(&mut self) {
        let path = self
            .export_dir
            .join(format!("{}.svg", file_stem(&self.scene.title)));
        self.status = match fs::write(&path, export_svg(&self.scene, SvgTheme::Dark)) {
            Ok(()) => format!("Saved {}", path.display()),
            Err(err) => format!("Export failed: {}: {err}", path.display()),
        };
    }
}

/// `title` as one file name component: characters outside `A-Za-z0-9_.-`
/// and leading dots become `_`, so Yosys names like `$paramod\foo/bar` stay
/// inside the export directory.
fn file_stem(title: &str) -> String {
    let mut leading = true;
    let stem: String = title
        .chars()
        .map(|c| {
            let keep = c.is_ascii_alphanumeric() || c == '_' || c == '-' || (c == '.' && !leading);
            leading &= c == '.';
            if keep { c } else { '_' }
        })
        .collect();
    if stem.is_empty() {
        "schematic".to_string()
    } else {
        stem
    }
}

fn visibility(layers: Vec<Layer>) -> Vec<bool> {
    layers.iter().map(|l| l.visible).collect()
}

fn pan_step(code: KeyCode) -> Option<(f64, f64)> {
    let (dx, dy) = match code {
        KeyCode::Char('h' | 'H') | KeyCode::Left => (-PAN_X, 0.0),
        KeyCode::Char('l' | 'L') | KeyCode::Right => (PAN_X, 0.0),
        KeyCode::Char('k' | 'K') | KeyCode::Up => (0.0, -PAN_Y),
        KeyCode::Char('j' | 'J') | KeyCode::Down => (0.0, PAN_Y),
        _ => return None,
    };
    let fast = matches!(code, KeyCode::Char(c) if c.is_ascii_uppercase());
    let scale = if fast { 3.0 } else { 1.0 };
    Some((dx * scale, dy * scale))
}

fn cycle_focus(focus: Focus, by: usize) -> Focus {
    const ORDER: [Focus; 3] = [Focus::Canvas, Focus::Hierarchy, Focus::Inspector];
    let i = ORDER.iter().position(|f| *f == focus).unwrap_or(0);
    ORDER[(i + by) % ORDER.len()]
}
