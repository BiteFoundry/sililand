use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};
use smol_str::SmolStr;

use super::live::{FlowSession, PnrSession, ViewMode};
use crate::export::svg::{SvgTheme, export_svg};
use crate::ir::{
    Design, DesignRef, HierarchyPath, Instance, InstanceId, Module, ModuleId, ModuleKind,
};
use crate::phys::{CrossProbeMap, PhysicalLayout, world_to_chip};
use crate::pnr::PnrConfig;
use crate::render::{
    BoxSurface, HalfBlockSurface, MinimapCache, RenderSurface, SurfaceKind, TerminalCaps,
    available_surfaces, create_surface,
};
use crate::scene::{Aabb, Camera, Layer, Point, Scene};
use crate::schematic::layout_module;

/// Keyboard pan step in screen cells; `H/J/K/L` pan three times as far.
const PAN_X: f64 = 4.0;
const PAN_Y: f64 = 2.0;
const ZOOM_STEP: f64 = 1.25;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Canvas,
    /// The right pane of the Split view.
    RightCanvas,
    Hierarchy,
    /// The layer list of a physical layout.
    Layers,
    Inspector,
}

/// Two points measured with `d`, in the world coordinates of one pane.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ruler {
    /// Measuring in the right pane of the Split view.
    pub right: bool,
    pub a: Option<Point>,
    pub b: Option<Point>,
}

impl Ruler {
    /// `(dx, dy)` from A to B in chip coordinates, `+Y` up.
    pub fn delta(&self) -> Option<Point> {
        let (a, b) = (world_to_chip(self.a?), world_to_chip(self.b?));
        Some(Point::new(b.x - a.x, b.y - a.y))
    }

    /// The readout shown on the measured pane's border.
    pub fn label(&self, unit: &str) -> String {
        match (self.a, self.delta()) {
            (_, Some(d)) => format!(
                " dx {:.3}  dy {:.3}  Manhattan {:.3}  Euclidean {:.3} {unit} ",
                d.x,
                d.y,
                d.x.abs() + d.y.abs(),
                d.x.hypot(d.y)
            ),
            (None, _) => " Ruler: click point A ".to_string(),
            (Some(_), None) => " Ruler: click point B ".to_string(),
        }
    }

    /// Sets A, then B; the next point starts a new measurement.
    fn click(&mut self, p: Point) {
        if self.a.is_none() || self.b.is_some() {
            (self.a, self.b) = (Some(p), None);
        } else {
            self.b = Some(p);
        }
    }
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
    /// The lowercased label of each entry, and the entries matching `query`.
    keys: Vec<String>,
    hits: Vec<usize>,
}

impl Search {
    fn new(entries: Vec<SearchHit>) -> Self {
        Self {
            query: String::new(),
            cursor: 0,
            keys: entries.iter().map(|e| e.label.to_lowercase()).collect(),
            hits: (0..entries.len()).collect(),
            entries,
        }
    }

    /// Entries whose label contains the query, ignoring case.
    pub fn matches(&self) -> Vec<&SearchHit> {
        self.hits.iter().map(|&i| &self.entries[i]).collect()
    }

    /// Matches the edited query again, from the first hit.
    fn refilter(&mut self) {
        let query = self.query.to_lowercase();
        self.hits = (0..self.keys.len())
            .filter(|&i| self.keys[i].contains(&query))
            .collect();
        self.cursor = 0;
    }
}

/// A layout query: pane (`true` for the right), viewport and zoom bits, cell
/// depth, and the overview generation, which changes with the layout and
/// with layer visibility.
type QueryKey = (bool, [u64; 5], Option<usize>, u64);

#[derive(Debug, Clone)]
pub enum Modal {
    Help,
    Search(Search),
}

pub struct App {
    /// The RTL design; `None` for a physical layout opened on its own.
    pub design: Option<Design>,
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
    /// Last drag position and whether it pans the right pane.
    drag: Option<(u16, u16, bool)>,
    /// Schematic, P&R, layout or Split view (`v`).
    pub(super) view_mode: ViewMode,
    /// The run shown in the P&R view; kept while the schematic is shown.
    pub(super) pnr: Option<PnrSession>,
    /// Seed and playback for runs of newly opened modules.
    pub(super) pnr_seed: u64,
    pub(super) pnr_animate: bool,
    /// Layer visibility of each view, kept across modules and frames.
    schematic_layers: Vec<bool>,
    pub(super) pnr_layers: Vec<bool>,
    /// The GDSII/DEF layout of the Layout view and of Split's right pane.
    pub phys: Option<PhysicalLayout>,
    /// Name matches between `phys` and the top module of `design`.
    pub xprobe: Option<CrossProbeMap>,
    /// Cell levels expanded below the top (`<` / `>`); `None` expands all.
    pub max_depth: Option<usize>,
    /// Row under the cursor in Layers focus.
    pub layer_cursor: usize,
    /// Distance measurement (`d`).
    pub ruler: Option<Ruler>,
    /// Right pane of the Split view: the layout, or the P&R run without one.
    pub right_scene: Scene,
    pub right_camera: Camera,
    pub(super) right_surface: Box<dyn RenderSurface>,
    pub(super) right_canvas: Rect,
    /// Whole-chip minimap scene, rebuilt when a layer changes.
    pub(super) overview: Option<Scene>,
    /// Levels of cell references below the top cell.
    pub(super) phys_levels: usize,
    /// The LibreLane / OpenROAD run whose stages `phys` shows.
    pub(super) flow: Option<FlowSession>,
    /// Source of scene generations: `scene_gen`, `right_scene_gen` and
    /// `overview_gen` take a value never used before whenever their scene
    /// changes, so the graphics surfaces and the minimap draw it again.
    next_gen: u64,
    pub(super) scene_gen: u64,
    pub(super) right_scene_gen: u64,
    pub(super) overview_gen: u64,
    /// The layout query behind the scene of the pane it names.
    last_query_key: Option<QueryKey>,
    pub(super) minimap_cache: MinimapCache,
}

impl App {
    pub fn new(design: Design) -> Self {
        Self::with_surface(
            design,
            TerminalCaps::from_env(),
            Box::<BoxSurface>::default(),
        )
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
            design: Some(design),
            top,
            scene,
            status,
            ..Self::blank(caps, surface)
        }
    }

    /// A viewer on `phys` alone in the Layout view, or beside its RTL design
    /// and name matches in the Split view.
    pub fn new_layout(phys: PhysicalLayout, rtl: Option<(Design, CrossProbeMap)>) -> Self {
        Self::layout_with_surface(
            phys,
            rtl,
            TerminalCaps::from_env(),
            Box::<HalfBlockSurface>::default(),
        )
    }

    pub fn layout_with_surface(
        phys: PhysicalLayout,
        rtl: Option<(Design, CrossProbeMap)>,
        caps: TerminalCaps,
        surface: Box<dyn RenderSurface>,
    ) -> Self {
        let (design, xprobe) = rtl.unzip();
        let mut app = match design {
            Some(design) => Self::with_surface(design, caps, surface),
            None => Self::blank(caps, surface),
        };
        app.overview = Some(phys.overview_scene());
        app.phys_levels = ref_levels(&phys);
        app.phys = Some(phys);
        app.xprobe = xprobe;
        let mode = if app.design.is_some() {
            ViewMode::Split
        } else {
            ViewMode::Layout
        };
        app.set_view(mode);
        app
    }

    /// Every field at its starting value, without a design or layout.
    pub(super) fn blank(caps: TerminalCaps, surface: Box<dyn RenderSurface>) -> Self {
        let right_surface =
            create_surface(surface.kind(), &caps).expect("the main surface's kind opens again");
        Self {
            design: None,
            top: ModuleId(0),
            path: HierarchyPath::default(),
            scene: Scene::new(ModuleId(0), ""),
            camera: Camera::default(),
            selected: None,
            focus: Focus::Canvas,
            tree_cursor: 0,
            modal: None,
            status: String::new(),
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
            phys: None,
            xprobe: None,
            max_depth: None,
            layer_cursor: 0,
            ruler: None,
            right_scene: Scene::new(ModuleId(0), ""),
            right_camera: Camera::default(),
            right_surface,
            right_canvas: Rect::default(),
            overview: None,
            phys_levels: 0,
            flow: None,
            next_gen: 4,
            scene_gen: 1,
            right_scene_gen: 2,
            overview_gen: 3,
            last_query_key: None,
            minimap_cache: MinimapCache::default(),
        }
    }

    /// Gives a pane's scene a new generation after it changed.
    pub(super) fn touch(&mut self, right: bool) {
        let generation = self.fresh_gen();
        if right {
            self.right_scene_gen = generation;
        } else {
            self.scene_gen = generation;
        }
    }

    pub(super) fn fresh_gen(&mut self) -> u64 {
        self.next_gen += 1;
        self.next_gen - 1
    }

    /// Shows `scene` in a pane; a layout query kept for that pane no longer
    /// describes what it shows.
    pub(super) fn put_scene(&mut self, right: bool, scene: Scene) {
        *self.pane_mut(right).0 = scene;
        self.touch(right);
        if self.last_query_key.is_some_and(|k| k.0 == right) {
            self.last_query_key = None;
        }
    }

    /// The RTL design; only views of a loaded design call this.
    pub(super) fn rtl(&self) -> &Design {
        self.design.as_ref().expect("RTL views have a design")
    }

    /// Whether keys act on the right pane: Split view, focus off the left canvas.
    pub(super) fn right_active(&self) -> bool {
        self.view_mode == ViewMode::Split && self.focus != Focus::Canvas
    }

    /// What the main pane, or the right pane of Split, shows.
    pub(super) fn pane_view(&self, right: bool) -> ViewMode {
        match (self.view_mode, right) {
            (ViewMode::Split, false) => ViewMode::Schematic,
            (ViewMode::Split, true) if self.phys.is_some() || self.flow.is_some() => {
                ViewMode::Layout
            }
            (ViewMode::Split, true) => ViewMode::Pnr,
            (mode, _) => mode,
        }
    }

    /// Whether a pane shows the physical layout.
    pub(super) fn layout_shown(&self) -> bool {
        self.phys.is_some() && matches!(self.view_mode, ViewMode::Layout | ViewMode::Split)
    }

    fn pane_mut(&mut self, right: bool) -> (&mut Scene, &mut Camera) {
        if right {
            (&mut self.right_scene, &mut self.right_camera)
        } else {
            (&mut self.scene, &mut self.camera)
        }
    }

    pub fn canvas(&self) -> Rect {
        self.canvas
    }

    pub fn right_canvas(&self) -> Rect {
        self.right_canvas
    }

    pub fn surface_kind(&self) -> SurfaceKind {
        self.surface.kind()
    }

    pub fn module_id(&self) -> ModuleId {
        self.module_at(&self.path.0)
    }

    pub fn module(&self) -> &Module {
        self.rtl().module(self.module_id())
    }

    pub(super) fn module_at(&self, path: &[InstanceId]) -> ModuleId {
        path.iter().fold(self.top, |m, id| {
            self.rtl().module(m).instance(*id).module_id
        })
    }

    /// The instance a non-empty path ends at.
    pub(super) fn instance_at(&self, path: &[InstanceId]) -> Option<&Instance> {
        let (last, parent) = path.split_last()?;
        Some(self.rtl().module(self.module_at(parent)).instance(*last))
    }

    pub fn breadcrumb(&self) -> String {
        self.path_label(&self.path.0)
    }

    pub(super) fn path_label(&self, path: &[InstanceId]) -> String {
        let mut parts = vec![self.rtl().module(self.top).name.to_string()];
        parts.extend(
            (1..=path.len())
                .filter_map(|n| self.instance_at(&path[..n]).map(|i| i.name.to_string())),
        );
        parts.join(" > ")
    }

    /// Every instance path under the top, depth first, starting with the top.
    /// An instance of a module already open above it on its path is listed
    /// but not opened again, so recursive modules end.
    pub fn hierarchy(&self) -> Vec<Vec<InstanceId>> {
        let mut out = Vec::new();
        // Each path with the modules from the top down to the one it opens.
        let mut stack = vec![(Vec::new(), vec![self.top])];
        while let Some((path, modules)) = stack.pop() {
            let (&module, ancestors) = modules.split_last().expect("the top is on every path");
            if !ancestors.contains(&module) {
                for inst in self.rtl().module(module).instances.iter().rev() {
                    let mut child = path.clone();
                    child.push(inst.id);
                    let mut chain = modules.clone();
                    chain.push(inst.module_id);
                    stack.push((child, chain));
                }
            }
            out.push(path);
        }
        out
    }

    /// Sidebar rows: the top plus the children of every level on the current
    /// path, depth first; only the levels on the path are expanded.
    pub fn tree_rows(&self) -> Vec<Vec<InstanceId>> {
        let mut out = Vec::new();
        let mut stack = vec![Vec::new()];
        while let Some(path) = stack.pop() {
            if self.path.0.starts_with(&path) {
                let module = self.rtl().module(self.module_at(&path));
                for inst in module.instances.iter().rev() {
                    let mut child = path.clone();
                    child.push(inst.id);
                    stack.push(child);
                }
            }
            out.push(path);
        }
        out
    }

    /// Applies a key press; returns whether anything on screen changed.
    pub fn handle_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.quit = true;
            return true;
        }
        let cleared = !self.status.is_empty();
        self.status.clear();
        match self.modal {
            Some(Modal::Help) => {
                let close = matches!(key.code, KeyCode::Esc | KeyCode::Char('?' | 'q'));
                if close {
                    self.modal = None;
                }
                return cleared || close;
            }
            Some(Modal::Search(_)) => {
                self.search_key(key.code);
                return true;
            }
            None => {}
        }
        if self.focus == Focus::Hierarchy && self.tree_key(key.code) {
            return true;
        }
        let right = self.right_active();
        let changed = if self.focus == Focus::Layers && self.layer_key(key.code) {
            true
        } else if let Some((dx, dy)) = pan_step(key.code) {
            let camera = self.pane_mut(right).1;
            camera.pan(dx / camera.zoom, dy / camera.zoom);
            true
        } else {
            self.command_key(key.code, right)
        };
        self.requery();
        cleared || changed
    }

    /// Runs the command bound to `code`; `false` for an unbound key.
    fn command_key(&mut self, code: KeyCode, right: bool) -> bool {
        let (w, h) = self.canvas_size(right);
        match code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('+' | '=') => self.pane_mut(right).1.zoom_at(ZOOM_STEP, w / 2.0, h / 2.0),
            KeyCode::Char('-') => self
                .pane_mut(right)
                .1
                .zoom_at(1.0 / ZOOM_STEP, w / 2.0, h / 2.0),
            KeyCode::Char('f') => self.fit_pane(right),
            KeyCode::Enter if self.ruler.is_some() => self.ruler_at_center(),
            KeyCode::Enter => self.drill_down(),
            KeyCode::Backspace | KeyCode::Char('u') => self.go_up(),
            KeyCode::Tab => self.cycle_focus(true),
            KeyCode::BackTab => self.cycle_focus(false),
            KeyCode::Char('n') => self.cycle_selection(true),
            KeyCode::Char('N') => self.cycle_selection(false),
            KeyCode::Char('/') if self.design.is_some() => {
                self.modal = Some(Modal::Search(Search::new(self.search_entries())));
            }
            KeyCode::Char(c @ '1'..='9') => self.toggle_layer(c as usize - '1' as usize),
            // Congestion is the third P&R layer, the same as key `3`.
            KeyCode::Char('t') if self.pane_view(right) == ViewMode::Pnr => self.toggle_layer(2),
            KeyCode::Char('[' | ']')
                if self.flow.is_some()
                    && matches!(self.view_mode, ViewMode::Layout | ViewMode::Split) =>
            {
                self.step_stage(code == KeyCode::Char(']'));
            }
            KeyCode::Char(' ' | '.' | '[' | ']' | 'r') => return self.playback_key(code),
            KeyCode::Char('v') if self.design.is_some() => self.set_view(self.next_view()),
            KeyCode::Char('c') => {
                if let Some(target) = self.selected {
                    self.center_pane(self.view_mode == ViewMode::Split && !right, target);
                }
            }
            KeyCode::Char('d') => {
                let measurable = matches!(self.pane_view(right), ViewMode::Layout | ViewMode::Pnr);
                self.ruler = match self.ruler {
                    None if measurable => Some(Ruler {
                        right,
                        a: None,
                        b: None,
                    }),
                    _ => None,
                };
            }
            KeyCode::Char('<') if self.layout_shown() => {
                self.max_depth = Some(self.max_depth.unwrap_or(self.phys_levels).saturating_sub(1));
            }
            KeyCode::Char('>') => {
                self.max_depth = self
                    .max_depth
                    .map(|d| d + 1)
                    .filter(|&d| d < self.phys_levels);
            }
            KeyCode::Char('e') => self.export(),
            KeyCode::Char('g') => self.cycle_surface(),
            KeyCode::Char('m') => self.minimap = !self.minimap,
            KeyCode::Char('?') => self.modal = Some(Modal::Help),
            KeyCode::Esc if self.ruler.is_some() => self.ruler = None,
            KeyCode::Esc => self.selected = None,
            _ => return false,
        }
        true
    }

    /// `v`: RTL alone cycles Schematic, P&R and Split; with a layout, Split,
    /// Layout and Schematic.
    fn next_view(&self) -> ViewMode {
        match (self.phys.is_some() || self.flow.is_some(), self.view_mode) {
            (true, ViewMode::Split) => ViewMode::Layout,
            (true, ViewMode::Layout) => ViewMode::Schematic,
            (true, _) => ViewMode::Split,
            (false, ViewMode::Schematic) => ViewMode::Pnr,
            (false, ViewMode::Pnr) => ViewMode::Split,
            (false, _) => ViewMode::Schematic,
        }
    }

    /// Enter while measuring: a ruler point at the centre of its pane.
    fn ruler_at_center(&mut self) {
        let Some(mut ruler) = self.ruler else { return };
        let (w, h) = self.canvas_size(ruler.right);
        ruler.click(
            self.pane_mut(ruler.right)
                .1
                .screen_to_world(w / 2.0, h / 2.0),
        );
        self.ruler = Some(ruler);
    }

    /// `j`/`k`, Space/Enter and `o`/`O` in Layers focus; `false` for other keys.
    fn layer_key(&mut self, code: KeyCode) -> bool {
        let last = self
            .phys
            .as_ref()
            .map_or(0, |p| p.layers.len().saturating_sub(1));
        let i = self.layer_cursor;
        match code {
            KeyCode::Up | KeyCode::Char('k') => self.layer_cursor = i.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => self.layer_cursor = (i + 1).min(last),
            KeyCode::Char(' ') | KeyCode::Enter => {
                self.edit_phys_layer(i, |l| l.visible = !l.visible);
            }
            KeyCode::Char('o') => self.edit_phys_layer(i, |l| {
                l.opacity = match l.opacity {
                    255 => 191,
                    191 => 128,
                    128 => 64,
                    _ => 255,
                }
            }),
            KeyCode::Char('O') => self.edit_phys_layer(i, |l| {
                l.opacity = match l.opacity {
                    64 => 128,
                    128 => 191,
                    191 => 255,
                    _ => 64,
                }
            }),
            _ => return false,
        }
        true
    }

    /// Changes a physical layer where every re-query reads it. Visibility
    /// changes what the query and the minimap's overview hold, so the
    /// overview is rebuilt and the next [`App::requery`] runs again; opacity
    /// only tints the layout pane's scene, so it is changed there in place.
    fn edit_phys_layer(&mut self, index: usize, edit: impl FnOnce(&mut Layer)) {
        if let Some(phys) = &mut self.phys
            && let Some(layer) = phys.layers.get_mut(index)
        {
            let visible = layer.visible;
            edit(layer);
            if layer.visible != visible {
                self.overview = Some(phys.overview_scene());
                self.overview_gen = self.fresh_gen();
            } else {
                // The layout pane's scene holds a copy of the physical layers.
                let (id, opacity) = (layer.id, layer.opacity);
                let right = self.view_mode == ViewMode::Split;
                let layers = &mut self.pane_mut(right).0.layers;
                if let Some(copy) = layers.iter_mut().find(|l| l.id == id) {
                    copy.opacity = opacity;
                }
                self.touch(right);
            }
        }
    }

    /// Tab order of the panes on screen.
    fn focus_order(&self) -> Vec<Focus> {
        let mut order = vec![Focus::Canvas];
        if self.view_mode == ViewMode::Split {
            order.push(Focus::RightCanvas);
        }
        if self.design.is_some() {
            order.push(Focus::Hierarchy);
        }
        if self.layout_shown() {
            order.push(Focus::Layers);
        }
        order.push(Focus::Inspector);
        order
    }

    fn cycle_focus(&mut self, forward: bool) {
        let order = self.focus_order();
        let n = order.len();
        let i = order.iter().position(|f| *f == self.focus).unwrap_or(0);
        self.focus = order[if forward { i + 1 } else { i + n - 1 } % n];
    }

    /// Rebuilds the layout pane's scene for its camera, layers and depth.
    pub(super) fn requery(&mut self) {
        let right = match self.view_mode {
            ViewMode::Layout => false,
            ViewMode::Split => true,
            _ => return,
        };
        let Some(phys) = &self.phys else { return };
        let (w, h) = self.canvas_size(right);
        let camera = if right {
            self.right_camera
        } else {
            self.camera
        };
        let view = camera.viewport_aabb(w, h);
        let bits = [view.min_x, view.min_y, view.max_x, view.max_y, camera.zoom].map(f64::to_bits);
        let key = (right, bits, self.max_depth, self.overview_gen);
        if self.last_query_key == Some(key) {
            return;
        }
        let scene = phys.query_viewport(view, camera.zoom, self.max_depth, self.xprobe.as_ref());
        self.put_scene(right, scene);
        self.last_query_key = Some(key);
    }

    /// Applies a mouse event; returns whether anything on screen changed.
    pub fn handle_mouse(&mut self, mouse: MouseEvent) -> bool {
        let changed = self.apply_mouse(mouse);
        self.requery();
        changed
    }

    /// [`App::handle_mouse`] without the layout re-query, so a burst of pans
    /// and zooms can query once.
    pub(super) fn apply_mouse(&mut self, mouse: MouseEvent) -> bool {
        let pos = Position::new(mouse.column, mouse.row);
        let right = self.view_mode == ViewMode::Split && self.right_canvas.contains(pos);
        let c = if right {
            self.right_canvas
        } else {
            self.canvas
        };
        let inside = c.contains(pos);
        // Centre of the clicked cell, relative to the canvas.
        let sx = f64::from(mouse.column) - f64::from(c.x) + 0.5;
        let sy = f64::from(mouse.row) - f64::from(c.y) + 0.5;
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) if inside => {
                self.focus = if right {
                    Focus::RightCanvas
                } else {
                    Focus::Canvas
                };
                let (scene, camera) = self.pane_mut(right);
                let world = camera.screen_to_world(sx, sy);
                let hit = scene.hit_test(world, 0.75 / camera.zoom);
                match &mut self.ruler {
                    Some(ruler) if ruler.right == right => ruler.click(world),
                    _ => self.selected = hit,
                }
                self.drag = Some((mouse.column, mouse.row, right));
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if let Some((x, y, right)) = self.drag {
                    let camera = self.pane_mut(right).1;
                    let z = camera.zoom;
                    let dx = f64::from(x) - f64::from(mouse.column);
                    let dy = f64::from(y) - f64::from(mouse.row);
                    camera.pan(dx / z, dy / z);
                    self.drag = Some((mouse.column, mouse.row, right));
                } else {
                    return false;
                }
            }
            MouseEventKind::Up(_) => {
                self.drag = None;
                return false;
            }
            MouseEventKind::ScrollUp if inside => self.pane_mut(right).1.zoom_at(ZOOM_STEP, sx, sy),
            MouseEventKind::ScrollDown if inside => {
                self.pane_mut(right).1.zoom_at(1.0 / ZOOM_STEP, sx, sy);
            }
            _ => return false,
        }
        true
    }

    /// Fits every pane on screen to its whole scene, a layout to the whole chip.
    pub fn fit(&mut self) {
        self.fit_pane(false);
        if self.view_mode == ViewMode::Split {
            self.fit_pane(true);
        }
        self.requery();
    }

    pub(super) fn fit_pane(&mut self, right: bool) {
        let bounds = match (&self.phys, self.pane_view(right)) {
            (Some(phys), ViewMode::Layout) => phys.bounds,
            _ if right => self.right_scene.bounds,
            _ => self.scene.bounds,
        };
        let (w, h) = self.canvas_size(right);
        self.pane_mut(right).1.fit_to(bounds, w, h);
    }

    fn canvas_size(&self, right: bool) -> (f64, f64) {
        let c = if right {
            self.right_canvas
        } else {
            self.canvas
        };
        (f64::from(c.width), f64::from(c.height))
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
            self.center_pane(false, target);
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
        let Some(top) = design.primary_top() else {
            self.status = "Reload skipped: the design has no modules".to_string();
            return;
        };
        let mut module = self.top;
        let names: Vec<SmolStr> = self
            .path
            .0
            .iter()
            .map(|id| {
                let inst = self.rtl().module(module).instance(*id);
                module = inst.module_id;
                inst.name.clone()
            })
            .collect();

        self.top = top;
        self.design = Some(design);
        let mut module = self.top;
        let found: Option<Vec<InstanceId>> = names
            .iter()
            .map(|name| {
                let inst = self
                    .rtl()
                    .module(module)
                    .instances
                    .iter()
                    .find(|i| i.name == *name)?;
                module = inst.module_id;
                (!self.rtl().module(module).kind.is_leaf()).then_some(inst.id)
            })
            .collect();

        self.selected = None;
        self.pnr = None;
        if matches!(self.modal, Some(Modal::Search(_))) {
            self.modal = None;
        }
        self.path = HierarchyPath(found.clone().unwrap_or_default());
        self.relayout();
        // The layout's items carry RTL ids of the old design: match the new
        // one and query the layout pane again, even with the same camera.
        if let Some(phys) = &self.phys {
            self.xprobe = Some(CrossProbeMap::build(self.rtl(), self.top, phys));
            self.last_query_key = None;
            self.requery();
        }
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
        self.ruler = None;
        if !self.focus_order().contains(&self.focus) {
            self.focus = Focus::Canvas;
        }
        self.show_module();
        self.fit();
        if let Some(target) = self.selected {
            self.center_pane(false, target);
        }
    }

    /// Builds the current module's scenes in the current view; the layout is
    /// queried by [`App::requery`].
    fn show_module(&mut self) {
        match self.view_mode {
            ViewMode::Layout => {}
            ViewMode::Pnr => self.show_pnr(),
            ViewMode::Schematic | ViewMode::Split => {
                let mut scene = layout_module(self.rtl(), self.module_id());
                for (layer, &visible) in scene.layers.iter_mut().zip(&self.schematic_layers) {
                    layer.visible = visible;
                }
                self.put_scene(false, scene);
                if self.pnr_shown() {
                    self.show_pnr();
                }
            }
        }
    }

    /// Shows the current module's P&R run, starting one when the module changed.
    fn show_pnr(&mut self) {
        let module_id = self.module_id();
        if self
            .pnr
            .as_ref()
            .is_none_or(|s| s.netlist.module_id != module_id)
        {
            self.pnr = Some(PnrSession::start(
                self.rtl(),
                module_id,
                self.pnr_seed,
                self.pnr_animate,
            ));
        }
        self.show_frame();
    }

    /// Toggles the layer at `index` of the active pane.
    fn toggle_layer(&mut self, index: usize) {
        let right = self.right_active();
        let layers = match self.pane_view(right) {
            ViewMode::Layout => return self.edit_phys_layer(index, |l| l.visible = !l.visible),
            ViewMode::Pnr => &mut self.pnr_layers,
            _ => &mut self.schematic_layers,
        };
        if let Some(visible) = layers.get_mut(index) {
            *visible = !*visible;
        }
        self.pane_mut(right).0.toggle_layer(index);
        self.touch(right);
    }

    fn cycle_surface(&mut self) {
        let kinds = available_surfaces(&self.caps);
        let next = kinds
            .iter()
            .position(|k| *k == self.surface.kind())
            .map_or(0, |i| (i + 1) % kinds.len());
        // Each pane draws through its own surface, so Kitty image ids differ.
        let open = || create_surface(kinds[next], &self.caps);
        match open().and_then(|left| Ok((left, open()?))) {
            Ok((left, right)) => {
                self.surface = left;
                self.right_surface = right;
                self.status = format!("Surface: {}", kinds[next].label());
            }
            Err(err) => self.status = err.to_string(),
        }
    }

    /// Centres one pane on `target`: a layout on the target's whole extent,
    /// on screen or not; other views on its items in their scene.
    fn center_pane(&mut self, right: bool, target: DesignRef) {
        let bounds = match (&self.phys, self.pane_view(right)) {
            (Some(phys), ViewMode::Layout) => phys.bounds_of(target, self.xprobe.as_ref()),
            _ => {
                let scene = if right {
                    &self.right_scene
                } else {
                    &self.scene
                };
                scene
                    .items
                    .iter()
                    .filter(|i| i.design_ref == Some(target))
                    .map(|i| i.bounds())
                    .reduce(Aabb::union)
            }
        };
        let Some(b) = bounds else { return };
        let (w, h) = self.canvas_size(right);
        let camera = self.pane_mut(right).1;
        let c = b.center();
        camera.offset_x = c.x - w / 2.0 / camera.zoom;
        camera.offset_y = c.y - h / 2.0 / camera.zoom;
        self.requery();
    }

    fn drill_down(&mut self) {
        let Some(DesignRef::Instance(mod_id, id)) = self.selected else {
            return;
        };
        // An instance of another level, selected on the layout of Split.
        if mod_id != self.module_id() {
            return;
        }
        let inst = self.module().instance(id);
        match self.rtl().module(inst.module_id).kind {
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
            self.selected = Some(DesignRef::Instance(self.module_id(), id));
        }
    }

    /// Opens a hierarchy path; a BlackBox instance is selected in its parent.
    fn open_path(&mut self, path: Vec<InstanceId>) {
        match path.split_last() {
            Some((last, parent)) if self.rtl().module(self.module_at(&path)).kind.is_leaf() => {
                self.goto(
                    HierarchyPath(parent.to_vec()),
                    Some(DesignRef::Instance(self.module_at(parent), *last)),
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
            DesignRef::Instance(..) => 0,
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
        self.center_pane(false, refs[next]);
    }

    fn search_entries(&self) -> Vec<SearchHit> {
        let top = self.rtl().module(self.top);
        let mut out = vec![SearchHit {
            kind: "module",
            label: top.name.to_string(),
            path: HierarchyPath::default(),
            target: None,
        }];
        for path in self.hierarchy() {
            if let Some(inst) = self.instance_at(&path) {
                let parent = &path[..path.len() - 1];
                out.push(SearchHit {
                    kind: "inst",
                    label: format!("{} : {}", inst.name, inst.module_name),
                    path: HierarchyPath(parent.to_vec()),
                    target: Some(DesignRef::Instance(self.module_at(parent), inst.id)),
                });
            }
            let id = self.module_at(&path);
            let module = self.rtl().module(id);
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
                if let Some(&i) = search.hits.get(search.cursor) {
                    let hit = search.entries[i].clone();
                    self.modal = None;
                    self.goto(hit.path, hit.target);
                }
            }
            KeyCode::Up => search.cursor = search.cursor.saturating_sub(1),
            KeyCode::Down => {
                search.cursor = (search.cursor + 1).min(search.hits.len().saturating_sub(1));
            }
            KeyCode::Backspace => {
                search.query.pop();
                search.refilter();
            }
            KeyCode::Char(c) => {
                search.query.push(c);
                search.refilter();
            }
            _ => {}
        }
    }

    /// Saves the active pane as SVG: a layout as its whole top cell.
    fn export(&mut self) {
        let right = self.right_active();
        let whole;
        let scene = match (&self.phys, self.pane_view(right)) {
            (Some(phys), ViewMode::Layout) => {
                whole = phys.export_scene(None).expect("no layer filter to reject");
                &whole
            }
            _ if right => &self.right_scene,
            _ => &self.scene,
        };
        let path = self
            .export_dir
            .join(format!("{}.svg", file_stem(&scene.title)));
        self.status = match fs::write(&path, export_svg(scene, SvgTheme::Dark)) {
            Ok(()) => format!("Saved {}", path.display()),
            Err(err) => format!("Export failed: {}: {err}", path.display()),
        };
    }
}

/// `title` as one file name component: characters outside `A-Za-z0-9_.-`
/// and leading dots become `_`, so Yosys names like `$paramod\foo/bar` stay
/// inside the export directory. Windows device names (`CON`, `aux.v`,
/// `COM1`) get a leading `_`, as Windows opens the device for them.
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
    let base = stem
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let numbered = base.len() == 4
        && (base.starts_with("COM") || base.starts_with("LPT"))
        && matches!(base.as_bytes()[3], b'1'..=b'9');
    if stem.is_empty() {
        "schematic".to_string()
    } else if numbered || ["CON", "PRN", "AUX", "NUL"].contains(&base.as_str()) {
        format!("_{stem}")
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

/// Levels of cell references below the top cell (0 for a flat layout); a
/// reference back to a cell on the current path is not followed.
pub(super) fn ref_levels(phys: &PhysicalLayout) -> usize {
    /// `memo`: `None` unvisited, `Some(None)` on the path, `Some(Some(n))` done.
    fn levels(
        phys: &PhysicalLayout,
        cell: usize,
        memo: &mut [Option<Option<usize>>],
    ) -> Option<usize> {
        if let Some(done) = memo[cell] {
            return done;
        }
        memo[cell] = Some(None);
        let n = phys.cells[cell]
            .refs
            .iter()
            .filter_map(|r| levels(phys, r.cell_idx, memo))
            .map(|n| n + 1)
            .max()
            .unwrap_or(0);
        memo[cell] = Some(Some(n));
        Some(n)
    }
    if phys.top_cell >= phys.cells.len() {
        return 0;
    }
    levels(phys, phys.top_cell, &mut vec![None; phys.cells.len()]).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::Path;
    use std::rc::Rc;

    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;

    use super::*;
    use crate::phys::{CellRef, PdkPreset, load_gds};
    use crate::verilog::{ParseOptions, parse_verilog};

    /// Keeps the scene generation and overlay flag of each frame drawn.
    struct Spy(Rc<RefCell<Vec<(u64, bool)>>>, u64, bool);

    impl RenderSurface for Spy {
        fn kind(&self) -> SurfaceKind {
            SurfaceKind::Box
        }

        fn render(&mut self, _: &Scene, _: &Camera, _: Option<DesignRef>, _: Rect, _: &mut Buffer) {
            self.0.borrow_mut().push((self.1, self.2));
        }

        fn set_scene_generation(&mut self, generation: u64) {
            self.1 = generation;
        }

        fn set_overlay_obscured(&mut self, obscured: bool) {
            self.2 = obscured;
        }
    }

    fn chip() -> PhysicalLayout {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/layout/sample_chip.gds");
        load_gds(&path, None, PdkPreset::Sky130).unwrap()
    }

    fn press(app: &mut App, c: char) -> bool {
        app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
    }

    #[test]
    fn layer_edits_renew_the_generations_they_change() {
        let frames = Rc::new(RefCell::new(Vec::new()));
        let spy = Box::new(Spy(Rc::clone(&frames), 0, false));
        let mut app = App::layout_with_surface(chip(), None, TerminalCaps::from_env(), spy);
        let mut term = Terminal::new(TestBackend::new(160, 50)).unwrap();
        let mut draw = |app: &mut App| {
            term.draw(|f| app.render(f)).unwrap();
            *frames.borrow().last().unwrap()
        };
        let (first, overview) = (draw(&mut app), app.overview_gen);
        assert_eq!(draw(&mut app), first);

        // Opacity tints the shown scene in place; the overview stays.
        app.focus = Focus::Layers;
        let before = app.phys.as_ref().unwrap().layers[0].opacity;
        assert!(press(&mut app, 'o'));
        let tinted = draw(&mut app);
        let after = app.phys.as_ref().unwrap().layers[0].opacity;
        assert_ne!(after, before);
        assert_eq!(app.scene.layers[0].opacity, after);
        assert_ne!(tinted.0, first.0);
        assert_eq!(app.overview_gen, overview);

        // Visibility re-queries the scene and rebuilds the overview.
        assert!(press(&mut app, ' '));
        assert_ne!(app.overview_gen, overview);
        assert_ne!(draw(&mut app).0, tinted.0);
        assert!(press(&mut app, '?'));
        assert!(draw(&mut app).1, "Help covers the canvas");
    }

    #[test]
    fn a_schematic_over_the_layout_pane_drops_its_query() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/verilog/01_counter.v");
        let options = ParseOptions {
            paths: vec![path],
            ..Default::default()
        };
        let design = parse_verilog(&options).unwrap();
        let phys = chip();
        let title = phys.title.clone();
        let xprobe = CrossProbeMap::build(&design, design.primary_top().unwrap(), &phys);
        let mut app = App::new_layout(phys, Some((design, xprobe)));
        let mut term = Terminal::new(TestBackend::new(160, 50)).unwrap();
        term.draw(|f| app.render(f)).unwrap();

        app.set_view(ViewMode::Layout);
        assert!(app.last_query_key.is_some_and(|k| !k.0));
        app.set_view(ViewMode::Schematic);
        assert_eq!(app.last_query_key, None);
        // Fitted to the same camera, the layout is queried again.
        app.set_view(ViewMode::Layout);
        assert_eq!(app.scene.title, title);
    }

    #[test]
    fn ref_levels_ends_on_cycles_and_empty_layouts() {
        let mut phys = chip();
        assert_eq!(ref_levels(&phys), 1);
        let top = phys.top_cell;
        let down = phys.cells[top].refs[0].clone();
        let child = down.cell_idx;
        // The child refers back to the top and to itself.
        for cell_idx in [top, child] {
            phys.cells[child].refs.push(CellRef {
                cell_idx,
                ..down.clone()
            });
        }
        assert_eq!(ref_levels(&phys), 1);
        // A self-reference on the top is skipped too.
        phys.cells[top].refs.push(CellRef {
            cell_idx: top,
            ..down
        });
        assert_eq!(ref_levels(&phys), 1);
        phys.cells.clear();
        assert_eq!(ref_levels(&phys), 0);
    }

    #[test]
    fn file_stem_prefixes_windows_device_names() {
        for (title, stem) in [
            ("CON", "_CON"),
            ("aux.v", "_aux.v"),
            ("COM1", "_COM1"),
            ("LPT9", "_LPT9"),
            ("prn", "_prn"),
            ("Nul.tar.gz", "_Nul.tar.gz"),
            ("COM10", "COM10"),
            ("COM0", "COM0"),
            ("console", "console"),
            ("alu_top", "alu_top"),
            ("$paramod\\foo/bar", "_paramod_foo_bar"),
            ("..", "__"),
            ("", "schematic"),
        ] {
            assert_eq!(file_stem(title), stem, "{title}");
        }
    }

    #[test]
    fn opacity_edits_find_the_scene_copy_of_the_layer_by_id() {
        let mut app = App::layout_with_surface(
            chip(),
            None,
            TerminalCaps::from_env(),
            Box::<BoxSurface>::default(),
        );
        let phys_layers = |app: &App| app.phys.as_ref().unwrap().layers.clone();
        let id = phys_layers(&app)[0].id;
        assert!(app.scene.layers.len() > 1);
        // The scene's copies in another order than the physical layers.
        app.scene.layers.reverse();
        let others: Vec<_> = app
            .scene
            .layers
            .iter()
            .filter(|l| l.id != id)
            .cloned()
            .collect();
        app.edit_phys_layer(0, |l| l.opacity = 64);
        assert_eq!(phys_layers(&app)[0].opacity, 64);
        assert_eq!(app.scene.layer(id).unwrap().opacity, 64);
        let after: Vec<_> = app
            .scene
            .layers
            .iter()
            .filter(|l| l.id != id)
            .cloned()
            .collect();
        assert_eq!(after, others, "other layers keep their opacity");
        // Without a copy only the physical layer changes.
        app.scene.layers.clear();
        app.edit_phys_layer(0, |l| l.opacity = 128);
        assert_eq!(phys_layers(&app)[0].opacity, 128);
    }
}
