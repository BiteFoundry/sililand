use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::text::Line;
use smol_str::SmolStr;

use super::ViewerOptions;
use super::cross_section::{BottomDock, CrossSectionState, CutOverlay};
use super::flow_session::FlowSession;
use super::input::Drag;
use super::inspector::InspectorKey;
use super::modals::Modal;
use super::pnr_session::PnrSession;
use super::ruler::Ruler;
use super::sandbox::SandboxState;
use super::sta_state::StaState;
use super::waveform::VcdState;
use crate::export::svg::{SvgTheme, export_svg};
use crate::ir::{
    Design, DesignRef, HierarchyPath, Instance, InstanceId, Module, ModuleId, ModuleKind,
};
use crate::lab::{LabGuide, LessonPayload, LoadedLesson, MissionGoal};
use crate::phys::hier::VIEWPORT_ITEM_BUDGET;
use crate::phys::spef::{apply_layout_rc_overlay, apply_schematic_rc_overlay, strip_rc_overlay};
use crate::phys::{CrossProbeMap, DrcReport, PhysicalLayout, SpefSummary};
use crate::pnr::PnrConfig;
use crate::render::{
    BoxSurface, HalfBlockSurface, LabelMode, MinimapCache, RenderSurface, SurfaceArg, SurfaceKind,
    TerminalCaps, available_surfaces, create_surface,
};
use crate::scene::{Aabb, Camera, Layer, Point, Scene};
use crate::schematic::{
    CompareMap, ConeDir, ConeResult, append_compare_highlights, apply_cone_overlay, compute_cone,
    layout_module_with_pg, strip_cone_overlay,
};
use crate::sim::{Bit4, SimMetadata};
use crate::sta::{
    OverlaySummary, StaBundle, apply_clocks_to_layout, apply_clocks_to_schematic,
    apply_timing_to_layout, apply_timing_to_schematic, strip_sta_overlays,
};

/// Steps of `z` kept per pane.
const HISTORY_CAP: usize = 64;
/// A layout pane also queries this share of its width and height beyond each
/// edge, so small pans reuse the scene.
const OVERSCAN: f64 = 0.25;
/// Time constant of a gliding camera's approach to its target, in seconds.
const CAMERA_TAU_SECS: f64 = 0.055;
/// A glide ends on its target within this many cells of offset and this
/// relative zoom.
const SETTLE_CELLS: f64 = 0.02;
const SETTLE_ZOOM_REL: f64 = 0.001;
/// While a layout pane glides, its scene serves zooms in this range of the
/// zoom it was queried at.
const ZOOM_HYSTERESIS_LO: f64 = 0.65;
const ZOOM_HYSTERESIS_HI: f64 = 1.60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Canvas,
    /// The right pane of the Split view.
    RightCanvas,
    Hierarchy,
    /// The layer list of a physical layout.
    Layers,
    Inspector,
    /// The input strip of the live logic sandbox (`S`).
    Sandbox,
    /// The docked VCD waveform panel.
    Waveform,
    /// The docked cross-section stack (`X`).
    CrossSection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    Schematic,
    Pnr,
    /// A GDSII/DEF layout.
    Layout,
    /// Schematic on the left; the layout, or the P&R run without one, on the right.
    Split,
}

/// What a zoomed-out layout shows (`D`).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum DieViewMode {
    /// The optical die where the pane can show it, the CAD layers elsewhere.
    #[default]
    Auto,
    /// The CAD layers at every zoom.
    Cad,
}

/// A layout query: pane (`true` for the right), zoom bits, cell depth,
/// overview generation, and shared analysis overlay generation.
type QueryKey = (bool, u64, Option<usize>, u64, u64);

/// One canvas: the main pane, or the right pane of the Split view.
pub struct PaneState {
    pub scene: Scene,
    /// Where the pane looks; a smooth camera glides `display_camera` to it.
    pub camera: Camera,
    /// Where the pane is drawn, read through [`App::render_camera`].
    display_camera: Camera,
    pub(super) surface: Box<dyn RenderSurface>,
    /// Canvas area of the last frame, used for fitting, zooming and mouse hits.
    pub(super) canvas: Rect,
    /// Takes a value never used before whenever `scene` changes, so the
    /// graphics surfaces and the minimap draw it again.
    pub(super) scene_gen: u64,
    /// Fitted on a canvas with room and something to show.
    fitted: bool,
    history: CameraHistory,
}

/// `z` / `Z` steps of one pane as view centres and zooms, so they survive
/// a resize.
#[derive(Debug, Default)]
struct CameraHistory {
    undo: Vec<(Point, f64)>,
    redo: Vec<(Point, f64)>,
    /// The last step was a pan, which a further pan extends.
    panning: bool,
    /// Canvas size of the last frame with room; the camera's centre refers to it.
    size: (f64, f64),
}

/// The GDSII/DEF layout of the Layout view and of Split's right pane, and
/// what is derived from it.
#[derive(Default)]
pub struct LayoutState {
    pub phys: Option<PhysicalLayout>,
    /// Name matches between `phys` and the top module of `design`.
    pub xprobe: Option<CrossProbeMap>,
    /// Cell levels expanded below the top (`<` / `>`); `None` expands all.
    pub max_depth: Option<usize>,
    /// Row under the cursor in Layers focus.
    pub layer_cursor: usize,
    /// Whole-chip minimap scene, built when the minimap first draws the
    /// layout and dropped when the layout or a layer's visibility changes.
    pub(super) overview: Option<Scene>,
    /// Generation of `overview`, which changes with the layout and with layer
    /// visibility.
    pub(super) overview_gen: u64,
    /// Levels of cell references below the top cell.
    pub(super) phys_levels: usize,
    /// The layout query behind the scene of the pane it names, and the world
    /// area it covers.
    last_query: Option<(QueryKey, Aabb)>,
    /// The DRC report drawn over the layout; `None` without one.
    pub drc: Option<DrcReport>,
    /// Whether the DRC markers show (`V`).
    pub drc_visible: bool,
    /// The violation `(` / `)` last jumped to; `None` for a clean report.
    pub drc_cursor: Option<usize>,
    /// Optical die or CAD layers when zoomed out (`D`).
    pub die_view: DieViewMode,
}

/// The gate-level netlist of `--compare` and how it matches the RTL top.
#[derive(Debug)]
pub struct CompareState {
    pub design: Design,
    pub top: ModuleId,
    pub map: CompareMap,
    /// `true` when `App::selected` refers to `design` (Gate pane).
    pub selected_is_gate: bool,
    /// `true` during the middle step of `v` cycling (`Split -> Gate -> RTL -> Split`).
    pub solo_gate: bool,
    /// Active logic cone for the Gate schematic (`None` == `ConeDir::Off`).
    pub cone: Option<ConeResult>,
}

/// A scrolled panel as of the last frame: the first line shown, its largest
/// value, and the rows on screen.
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct Scroll {
    pub(super) at: u16,
    pub(super) max: u16,
    page: u16,
}

impl Scroll {
    /// Moves for `j`/`k`, arrows, Page Up/Down, Home and End; `false` for
    /// other keys.
    pub(super) fn key(&mut self, code: KeyCode) -> bool {
        let page = self.page.max(1);
        self.at = match code {
            KeyCode::Up | KeyCode::Char('k') => self.at.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => self.at.saturating_add(1),
            KeyCode::PageUp => self.at.saturating_sub(page),
            KeyCode::PageDown => self.at.saturating_add(page),
            KeyCode::Home => 0,
            KeyCode::End => self.max,
            _ => return false,
        }
        .min(self.max);
        true
    }

    /// Takes the frame's line count and rows, keeping the offset in range.
    pub(super) fn fit(&mut self, lines: usize, rows: u16) {
        self.page = rows;
        self.max = u16::try_from(lines)
            .unwrap_or(u16::MAX)
            .saturating_sub(rows);
        self.at = self.at.min(self.max);
    }
}

pub struct App {
    /// The RTL design; `None` for a physical layout opened on its own.
    pub design: Option<Design>,
    pub top: ModuleId,
    pub path: HierarchyPath,
    pub selected: Option<DesignRef>,
    pub focus: Focus,
    pub tree_cursor: usize,
    pub modal: Option<Modal>,
    pub status: String,
    /// Directory `e` writes `<module>.svg` into; empty means the working directory.
    pub export_dir: PathBuf,
    /// Whether the Braille overview shows below the Inspector (`m`).
    pub minimap: bool,
    /// Whether the schematic shows Liberty power/ground pins (`P`).
    pub show_pg: bool,
    pub quit: bool,
    /// Terminal capabilities from startup, for `g` surface cycling.
    pub caps: TerminalCaps,
    pub left: PaneState,
    /// Right pane of the Split view: the layout, or the P&R run without one.
    pub right: PaneState,
    pub layout: LayoutState,
    pub(super) drag: Option<Drag>,
    /// Schematic, P&R, layout or Split view (`v`).
    pub(super) view_mode: ViewMode,
    /// The run shown in the P&R view; kept while the schematic is shown.
    pub(super) pnr: Option<PnrSession>,
    /// Seed and playback for runs of newly opened modules.
    pub(super) pnr_seed: u64,
    pub(super) pnr_animate: bool,
    /// Layer visibility of each view, kept across modules and frames.
    pub(super) schematic_layers: Vec<bool>,
    pub(super) pnr_layers: Vec<bool>,
    /// Distance measurement (`d`).
    pub ruler: Option<Ruler>,
    /// The cut line over the layout pane and its dock (`X`).
    pub(super) cross_section: Option<CrossSectionState>,
    /// The dock in front while the waveform and the cross-section both show.
    pub(super) dock_front: BottomDock,
    /// Where each pane's cut line was drawn, left then right.
    pub(super) cut_overlays: [CutOverlay; 2],
    /// The LibreLane / OpenROAD run whose stages `layout.phys` shows.
    pub(super) flow: Option<FlowSession>,
    /// Source of the scene generations of both panes and the overview, shared
    /// so no two scenes drawn by the minimap ever have the same one.
    next_gen: u64,
    pub(super) minimap_cache: MinimapCache,
    /// Frame area of the last draw, to lay out the canvases of a new view.
    pub(super) area: Rect,
    /// The canvas last focused, which Hierarchy and Inspector keys act on in Split.
    last_canvas_right: bool,
    pub(super) inspector_scroll: Scroll,
    pub(super) help_scroll: Scroll,
    /// The Inspector's item lines and what they were made for.
    pub(super) inspector_cache: Option<(InspectorKey, Vec<Line<'static>>)>,
    /// Generation shared across STA / SPEF / DRC overlays to invalidate layout
    /// viewport queries and Inspector caches cleanly without separate counters.
    pub(super) overlay_gen: u64,
    /// The timing report, SDC and SDF drawn over both panes; `None` without any.
    pub sta: Option<StaState>,
    /// Per-net SPEF parasitics; `None` without a SPEF.
    pub spef: Option<SpefSummary>,
    /// Whether the SPEF RC heatmap shows over both panes (`w`).
    pub show_rc_heatmap: bool,
    /// Whether panes glide to camera changes, stepped by [`App::advance_camera`].
    smooth_camera: bool,
    /// Label visibility of both panes (`T`).
    pub label_mode: LabelMode,
    /// Active logic cone for the RTL schematic (`None` == `ConeDir::Off`).
    pub cone: Option<ConeResult>,
    /// The `--compare` netlist shown beside the RTL.
    pub compare: Option<CompareState>,
    /// The `--vcd` waveform, its panel and where it matches each design.
    pub(super) vcd: Option<VcdState>,
    /// What the loaders of the RTL and of `--compare` found for the sandbox.
    pub(super) sim_meta: SimMetadata,
    pub(super) compare_sim_meta: SimMetadata,
    /// The live logic sandbox (`S`), while it runs.
    pub(super) sandbox: Option<Box<SandboxState>>,
    /// The built-in lab lesson shown (`sililand lab`); `None` outside the lab.
    pub lab_guide: Option<&'static LabGuide>,
    /// The lesson's missions done this session, bit `i` for mission `i`.
    pub(super) lab_missions_done: u8,
    /// The `--surface` of `sililand lab`, resolved again for each lesson.
    lab_surface_arg: SurfaceArg,
    /// Set by a lesson switch on a graphics surface: the next draw starts
    /// from a cleared terminal.
    needs_terminal_clear: bool,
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
        let status = match design.diagnostics.len() {
            0 => String::new(),
            n => format!("{n} parse diagnostics, see Inspector"),
        };
        let mut app = Self {
            design: Some(design),
            top,
            status,
            ..Self::blank(caps, surface)
        };
        app.rebuild_schematic();
        app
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
        app.layout.phys_levels = ref_levels(&phys);
        app.layout.phys = Some(phys);
        app.layout.xprobe = xprobe;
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
            selected: None,
            focus: Focus::Canvas,
            tree_cursor: 0,
            modal: None,
            status: String::new(),
            export_dir: PathBuf::new(),
            minimap: true,
            show_pg: false,
            quit: false,
            caps,
            left: PaneState::new(surface, 1),
            right: PaneState::new(right_surface, 2),
            layout: LayoutState {
                overview_gen: 3,
                ..LayoutState::default()
            },
            drag: None,
            view_mode: ViewMode::Schematic,
            pnr: None,
            pnr_seed: PnrConfig::default().seed,
            pnr_animate: false,
            schematic_layers: visibility(Layer::default_schematic_layers()),
            pnr_layers: visibility(Layer::default_pnr_layers()),
            ruler: None,
            cross_section: None,
            dock_front: BottomDock::Waveform,
            cut_overlays: Default::default(),
            flow: None,
            next_gen: 4,
            minimap_cache: MinimapCache::default(),
            area: Rect::default(),
            last_canvas_right: false,
            inspector_scroll: Scroll::default(),
            help_scroll: Scroll::default(),
            inspector_cache: None,
            overlay_gen: 0,
            sta: None,
            spef: None,
            show_rc_heatmap: false,
            smooth_camera: false,
            label_mode: LabelMode::Auto,
            cone: None,
            compare: None,
            vcd: None,
            sim_meta: SimMetadata::default(),
            compare_sim_meta: SimMetadata::default(),
            sandbox: None,
            lab_guide: None,
            lab_missions_done: 0,
            lab_surface_arg: SurfaceArg::Auto,
            needs_terminal_clear: false,
        }
    }

    /// A viewer on a built-in lab lesson, its surface resolved for the
    /// lesson's scene from `surface_arg`.
    pub fn from_lab_lesson(
        loaded: LoadedLesson,
        caps: TerminalCaps,
        surface_arg: SurfaceArg,
    ) -> Result<Self> {
        let surface =
            super::resolve_lab_surface(surface_arg, loaded.lesson.prefers_color_surface, &caps)?;
        let mut app = match loaded.payload {
            LessonPayload::Schematic(design) => Self::with_surface(design, caps, surface),
            LessonPayload::Layout { phys, rtl } => {
                Self::layout_with_surface(*phys, rtl, caps, surface)
            }
        };
        app.lab_guide = Some(&loaded.lesson.guide);
        app.lab_surface_arg = surface_arg;
        app.apply_options(loaded.options);
        let meta = crate::lab::lesson_sim_metadata(loaded.lesson.guide.id);
        app.set_compare_sim_metadata(meta.clone());
        app.set_sim_metadata(meta);
        match loaded.lesson.guide.id {
            // The sandbox from the teaching seed (Q0, Q1) = (1, 0), its
            // waveform shown and its strip focused.
            7 => {
                if app.enable_sandbox_with_seed(vec![("u_rf/U_REG_0".into(), Bit4::One)]) {
                    if let Some(vcd) = &mut app.vcd {
                        vcd.visible = true;
                    }
                    app.set_focus(Focus::Sandbox);
                    app.status = "Seed (Q0,Q1)=(1,0): r restores it, R sets every FF to X".into();
                }
            }
            // From alu_op's M1-M2 via over M2.W.1 to alu_result[0]'s M2-M3
            // via, the cursor on the latter.
            8 => {
                let (a, b) = (Point::new(56.0, 14.125), Point::new(32.0, 40.375));
                app.open_cross_section_at(a, b, 5.0 / 6.0);
                app.status = "Cross-section: h/l cursor  j/k slide  r rotate".into();
            }
            _ => {}
        }
        Ok(app)
    }

    /// Checks off the lesson's mission waiting for `goal`, if it has one.
    pub(super) fn mark_mission(&mut self, goal: MissionGoal) {
        let missions = self.lab_guide.map_or(&[][..], LabGuide::missions);
        if let Some(i) = missions.iter().position(|m| m.goal == goal) {
            self.lab_missions_done |= 1 << i;
        }
    }

    /// The lesson's missions done this session, bit `i` for mission `i`.
    pub fn lab_missions_done(&self) -> u8 {
        self.lab_missions_done
    }

    /// What the RTL design's loader found for the sandbox (`S`).
    pub fn set_sim_metadata(&mut self, meta: SimMetadata) {
        self.sim_meta = meta;
    }

    /// What the `--compare` netlist's loader found for the sandbox (`S`).
    pub fn set_compare_sim_metadata(&mut self, meta: SimMetadata) {
        self.compare_sim_meta = meta;
    }

    /// `M`: the lesson picker, on the lesson shown.
    pub fn open_lab_picker(&mut self) {
        let cursor = self
            .lab_guide
            .map_or(0, |g| usize::from(g.id.saturating_sub(1)));
        self.modal = Some(Modal::LabPicker { cursor });
    }

    /// Opens lesson `id` from the picker; the lesson shown only closes it.
    pub(super) fn switch_lab_lesson(&mut self, id: u8) {
        if self.lab_guide.is_some_and(|g| g.id == id) {
            self.modal = None;
            return;
        }
        match crate::lab::load_lesson(id) {
            Ok(loaded) => self.apply_loaded_lesson(loaded),
            Err(e) => {
                self.status = format!("Lab load failed: {e}");
                self.modal = None;
            }
        }
    }

    /// Replaces the whole viewer with `loaded`, keeping only the frame
    /// area, camera gliding and export folder. A lesson that cannot open
    /// leaves the one shown as it is.
    pub(super) fn apply_loaded_lesson(&mut self, loaded: LoadedLesson) {
        let mut next = match Self::from_lab_lesson(loaded, self.caps.clone(), self.lab_surface_arg)
        {
            Ok(next) => next,
            Err(e) => {
                self.status = format!("Lab load failed: {e}");
                self.modal = None;
                return;
            }
        };
        let gfx = |app: &Self| {
            [&app.left, &app.right]
                .iter()
                .any(|p| matches!(p.surface.kind(), SurfaceKind::Kitty | SurfaceKind::Sixel))
        };
        let needs_clear = gfx(self) || gfx(&next);
        self.left.surface.clear_graphics();
        self.right.surface.clear_graphics();
        next.area = self.area;
        next.smooth_camera = self.smooth_camera;
        next.export_dir = self.export_dir.clone();
        next.needs_terminal_clear = needs_clear;
        *self = next;
        self.layout_canvases();
        self.fit();
    }

    /// Whether the next draw must clear the terminal first; asks once.
    pub(super) fn take_terminal_clear(&mut self) -> bool {
        std::mem::take(&mut self.needs_terminal_clear)
    }

    /// Turns gliding cameras on (the terminal app) or off (headless use, the
    /// default); either way the panes show their cameras at once.
    pub fn set_smooth_camera(&mut self, enabled: bool) {
        self.smooth_camera = enabled;
        self.snap_displays();
        self.requery();
    }

    /// Whether a pane on screen still glides to its camera.
    pub fn camera_animating(&self) -> bool {
        self.smooth_camera
            && (self.left.camera_differs()
                || (self.view_mode == ViewMode::Split && self.right.camera_differs()))
    }

    /// Whether one pane still glides to its camera.
    pub fn pane_animating(&self, right: bool) -> bool {
        self.smooth_camera && self.pane(right).camera_differs()
    }

    /// The camera a pane is drawn with, which input and the ruler read too.
    pub fn render_camera(&self, right: bool) -> Camera {
        let pane = self.pane(right);
        if self.smooth_camera {
            pane.display_camera
        } else {
            pane.camera
        }
    }

    /// Glides the panes on screen `dt` further and queries the layout for
    /// where it is drawn; returns whether a pane moved, its last step included.
    pub fn advance_camera(&mut self, dt: Duration) -> bool {
        if !self.smooth_camera {
            return false;
        }
        let left = self.left.step_display(dt);
        let right = self.view_mode == ViewMode::Split && self.right.step_display(dt);
        if left || right {
            self.requery();
        }
        left || right
    }

    /// Ends the glides of both panes on their cameras.
    fn snap_displays(&mut self) {
        self.left.snap_display();
        self.right.snap_display();
    }

    /// Whether a pane shows the layout as the optical die: Auto, all cell
    /// levels, a pixel surface, and a die map under every physical layer
    /// shown in full. Otherwise it shows the CAD layers.
    pub(super) fn pane_optical_active(&self, right: bool) -> bool {
        let pane = self.pane(right);
        let scene = &pane.scene;
        self.pane_view(right) == ViewMode::Layout
            && self.layout.die_view == DieViewMode::Auto
            && self.layout.max_depth.is_none()
            && matches!(
                pane.surface.kind(),
                SurfaceKind::HalfBlock | SurfaceKind::Kitty | SurfaceKind::Sixel
            )
            && scene.die_map.is_some()
            && (scene.layers.iter())
                .filter(|l| l.id.is_physical())
                .all(|l| l.visible && l.opacity == 255)
    }

    /// `D`: switches a layout between Auto and the CAD layers, and says
    /// which one shows.
    pub(super) fn toggle_die_view(&mut self) {
        self.layout.die_view = match self.layout.die_view {
            DieViewMode::Auto => DieViewMode::Cad,
            DieViewMode::Cad => DieViewMode::Auto,
        };
        self.mark_mission(MissionGoal::ToggleDie);
        let optical = self.pane_optical_active(self.view_mode == ViewMode::Split);
        self.status = match (self.layout.die_view, optical) {
            (DieViewMode::Cad, _) => "Die view: CAD",
            (DieViewMode::Auto, true) => "Die view: Auto (optical)",
            (DieViewMode::Auto, false) => "Die view: Auto (CAD active)",
        }
        .to_string();
    }

    /// `T`: cycles the labels of both panes through Auto, All and Off.
    pub(crate) fn cycle_label_mode(&mut self) {
        self.label_mode = self.label_mode.next();
        self.status = format!("Labels: {}", self.label_mode.label());
    }

    /// Advances the shared analysis-overlay generation and invalidates the
    /// cached layout viewport query so both panes and Inspector refresh.
    pub(super) fn bump_overlay(&mut self) {
        self.overlay_gen = self.overlay_gen.wrapping_add(1);
        self.layout.last_query = None;
    }

    /// A new overlay generation for the Inspector alone: the layout's last
    /// query still serves, as selections and cones do not change it.
    pub(super) fn bump_inspector_overlay(&mut self) {
        self.overlay_gen = self.overlay_gen.wrapping_add(1);
        if let Some((key, _)) = &mut self.layout.last_query {
            key.4 = self.overlay_gen;
        }
    }

    /// Applies startup [`ViewerOptions`] identically for CLI and headless tests.
    pub fn apply_options(&mut self, opts: ViewerOptions) {
        if opts.show_pg {
            self.set_show_pg(true);
        }
        if let Some((gate, top)) = opts.compare {
            self.set_compare(gate, top);
        }
        if let Some(sta) = opts.sta {
            self.set_sta(sta);
        }
        if let Some(spef) = opts.spef {
            self.set_spef(spef);
        }
        if let Some(drc) = opts.drc {
            self.set_drc(drc);
        }
        if let Some(vcd) = opts.vcd {
            self.set_vcd(vcd);
        }
    }

    /// Attaches a SPEF summary (`--spef`) to the viewer and shows its RC
    /// heatmap on the panes on screen, from the first frame.
    pub fn set_spef(&mut self, spef: SpefSummary) {
        self.spef = Some(spef);
        self.show_rc_heatmap = true;
        self.refresh_overlays();
    }

    /// `w` and the ParasiticRC layer key: shows or hides the RC heatmap.
    pub(super) fn toggle_rc_heatmap(&mut self) {
        self.show_rc_heatmap = !self.show_rc_heatmap;
        let state = if self.show_rc_heatmap {
            "shown"
        } else {
            "hidden"
        };
        self.status = format!("RC heatmap: {state}");
        self.mark_mission(MissionGoal::ToggleRc);
        self.refresh_overlays();
    }

    /// Attaches an STA bundle (`--timing` / `--sdc` / `--sdf`) to the viewer
    /// and draws its overlays on the panes on screen, from the first frame.
    pub fn set_sta(&mut self, sta: StaBundle) {
        self.sta = (!sta.is_empty()).then(|| StaState::from_bundle(sta));
        self.refresh_overlays();
    }

    /// Attaches a DRC report (`--drc`) to the layout and shows its markers
    /// from the first frame, the first violation picked.
    pub fn set_drc(&mut self, report: DrcReport) {
        self.layout.drc_visible = true;
        self.layout.drc_cursor = (!report.violations.is_empty()).then_some(0);
        self.layout.drc = Some(report);
        if let Some(cs) = &mut self.cross_section {
            cs.invalidate();
        }
        self.bump_overlay();
        self.requery();
    }

    /// `V`: shows or hides the DRC markers of a layout on screen.
    pub(crate) fn toggle_drc(&mut self) {
        let Some(drc) = self.layout.drc.as_ref().filter(|_| self.layout_shown()) else {
            return;
        };
        let n = drc.violations.len();
        self.layout.drc_visible = !self.layout.drc_visible;
        self.status = match (self.layout.drc_visible, n) {
            (false, _) => "DRC overlay: OFF".to_string(),
            (true, 0) => "DRC overlay: ON (clean)".to_string(),
            (true, 1) => "DRC overlay: ON (1 violation)".to_string(),
            (true, n) => format!("DRC overlay: ON ({n} violations)"),
        };
        self.mark_mission(MissionGoal::ToggleDrc);
        self.bump_overlay();
        self.requery();
    }

    /// `(` / `)`: the previous or next DRC violation, shown and centred at
    /// the current zoom on the layout pane, which takes focus in Split.
    pub(crate) fn step_drc(&mut self, delta: isize) {
        let Some(drc) = self.layout.drc.as_ref().filter(|_| self.layout_shown()) else {
            return;
        };
        let n = drc.violations.len();
        if n == 0 {
            self.status = "DRC: 0 violations".to_string();
            return;
        }
        let at = self.layout.drc_cursor.unwrap_or(0) as isize;
        let next = (at + delta).rem_euclid(n as isize) as usize;
        let v = &drc.violations[next];
        let center = v.world_bbox().center();
        let (name, desc) = drc.rule(v).map_or(("DRC", ""), |r| {
            (
                r.name.as_str(),
                r.description.lines().next().unwrap_or("").trim(),
            )
        });
        self.status = if desc.is_empty() {
            format!("DRC {}/{n}: {name}", next + 1)
        } else {
            format!("DRC {}/{n}: {name} — {desc}", next + 1)
        };
        self.layout.drc_visible = true;
        self.layout.drc_cursor = Some(next);
        let right = self.view_mode == ViewMode::Split;
        if right {
            self.set_focus(Focus::RightCanvas);
        }
        let pane = self.pane_mut(right);
        pane.record(false);
        pane.place((center, pane.camera.zoom));
        self.mark_mission(MissionGoal::JumpDrc);
        self.bump_overlay();
        self.requery();
    }

    /// The DRC markers on a layout scene while they show, over the other
    /// overlays; `view` keeps those meeting a queried area, `None` all.
    fn layout_drc(&self, scene: &mut Scene, view: Option<Aabb>) {
        if let Some(drc) = self.layout.drc.as_ref().filter(|_| self.layout.drc_visible) {
            drc.append_to_scene(scene, view, self.layout.drc_cursor);
        }
    }

    /// After the STA or SPEF state changed: a new overlay generation, the
    /// schematic on screen with its overlays again, and the layout queried again.
    pub(super) fn refresh_overlays(&mut self) {
        self.bump_overlay();
        self.reapply_schematic_overlays();
        self.requery();
    }

    /// The schematics on screen with their RC, clock and timing overlays again.
    pub(super) fn reapply_schematic_overlays(&mut self) {
        for right in [false, true] {
            if self.schematic_shown(right) {
                let mut scene = std::mem::replace(&mut self.pane_mut(right).scene, Scene::empty());
                strip_sta_overlays(&mut scene);
                self.put_schematic(right, scene);
            }
        }
    }

    /// The RC heatmap on a pane's schematic while it shows.
    fn schematic_rc(&self, scene: &mut Scene, right: bool) {
        match &self.spef {
            Some(spef) if self.show_rc_heatmap && self.design.is_some() => {
                let gate = self.is_gate_pane(right);
                let (design, module) = self.design_of(gate);
                let prefix = if gate {
                    String::new()
                } else {
                    self.path_names(spef.divider)
                };
                apply_schematic_rc_overlay(scene, design, module, &prefix, spef);
            }
            _ => strip_rc_overlay(scene),
        }
    }

    /// The RC heatmap on a layout scene while it shows.
    fn layout_rc(&self, scene: &mut Scene) {
        match (&self.spef, &self.layout.phys) {
            (Some(spef), Some(phys)) if self.show_rc_heatmap => {
                apply_layout_rc_overlay(scene, phys, self.layout.xprobe.as_ref(), spef);
            }
            _ => strip_rc_overlay(scene),
        }
    }

    /// The SDC clock overlay, the VCD values, then the timing overlay, on a
    /// pane's schematic: the layer order the number keys reach them in.
    fn schematic_overlays(&self, scene: &mut Scene, right: bool) -> Option<OverlaySummary> {
        let sta = self.sta.as_ref().filter(|_| self.design.is_some());
        let gate = self.is_gate_pane(right);
        if let Some(sta) = sta
            && let Some(sdc) = &sta.bundle.sdc
        {
            let (design, module) = self.design_of(gate);
            apply_clocks_to_schematic(scene, design, module, sdc, sta.show_clocks);
        }
        self.schematic_vcd(scene, right);
        let sta = sta?;
        let (design, module) = self.design_of(gate);
        let top = HierarchyPath::default();
        let path = if gate { &top } else { &self.path };
        Some(apply_timing_to_schematic(
            scene,
            design,
            module,
            path,
            sta.bundle.timing.as_ref(),
            sta.active_path,
            sta.bundle.sdf.as_ref(),
            sta.show_timing,
        ))
    }

    /// The SDC clock overlay, then the timing overlay, on a layout scene.
    fn layout_overlays(&self, scene: &mut Scene) -> Option<OverlaySummary> {
        let (Some(sta), Some(phys)) = (&self.sta, &self.layout.phys) else {
            return None;
        };
        let rtl = (self.design.as_ref())
            .zip(self.layout.xprobe.as_ref())
            .map(|(design, xprobe)| (design, self.top, xprobe));
        if let Some(sdc) = &sta.bundle.sdc {
            apply_clocks_to_layout(scene, phys, rtl, sdc, sta.show_clocks);
        }
        Some(apply_timing_to_layout(
            scene,
            phys,
            rtl,
            sta.bundle.timing.as_ref(),
            sta.active_path,
            sta.bundle.sdf.as_ref(),
            sta.show_timing,
        ))
    }

    /// Shows a schematic in a pane with its RC, clock, VCD, timing, then cone
    /// overlays; the main pane's timing summary is the one kept.
    fn put_schematic(&mut self, right: bool, mut scene: Scene) {
        self.schematic_rc(&mut scene, right);
        let summary = self.schematic_overlays(&mut scene, right);
        if !right && let Some(sta) = &mut self.sta {
            sta.schematic_summary = summary;
        }
        self.cone_overlay(right, &mut scene);
        self.put_scene(right, scene);
    }

    /// A pane's `LayerId::LOGIC_CONE` items: its design's cone, then the
    /// frames of an RTL selection that matches several gates.
    fn cone_overlay(&self, right: bool, scene: &mut Scene) {
        let gate = self.is_gate_pane(right);
        match self.cone_of(gate) {
            Some(cone) => apply_cone_overlay(scene, cone),
            None => strip_cone_overlay(scene),
        }
        if gate
            && let (Some(cmp), Some(sel)) = (&self.compare, self.selected)
            && !cmp.selected_is_gate
        {
            let matches = cmp.map.gate_matches(sel);
            if matches.len() >= 2 {
                append_compare_highlights(scene, matches);
            }
        }
    }

    /// Draws a pane's cone layer again, and the pane with it.
    pub(super) fn sync_cone_layer(&mut self, right: bool) {
        let mut scene = std::mem::replace(&mut self.pane_mut(right).scene, Scene::empty());
        self.cone_overlay(right, &mut scene);
        self.pane_mut(right).scene = scene;
        self.touch(right);
    }

    /// Direction of the RTL schematic's logic cone, or of the Gate one.
    pub fn cone_dir(&self, is_gate: bool) -> ConeDir {
        self.cone_of(is_gate).map_or(ConeDir::Off, |c| c.dir)
    }

    pub(super) fn cone_of(&self, gate: bool) -> Option<&ConeResult> {
        if gate {
            self.compare.as_ref()?.cone.as_ref()
        } else {
            self.cone.as_ref()
        }
    }

    pub(super) fn cone_slot(&mut self, gate: bool) -> &mut Option<ConeResult> {
        match &mut self.compare {
            Some(cmp) if gate => &mut cmp.cone,
            _ => &mut self.cone,
        }
    }

    /// The design and module a schematic shows: the Gate netlist's top, or
    /// the RTL module at the current path.
    pub(super) fn design_of(&self, gate: bool) -> (&Design, ModuleId) {
        match &self.compare {
            Some(cmp) if gate => (&cmp.design, cmp.top),
            _ => (self.rtl(), self.module_id()),
        }
    }

    /// Whether a pane shows the Gate netlist: Compare's right pane, or the
    /// main pane while the Gate shows alone.
    pub(super) fn is_gate_pane(&self, right: bool) -> bool {
        let Some(cmp) = &self.compare else {
            return false;
        };
        match self.view_mode {
            ViewMode::Split => right && self.layout.phys.is_none() && self.flow.is_none(),
            ViewMode::Schematic => !right && cmp.solo_gate,
            _ => false,
        }
    }

    /// Whether a pane on screen shows a schematic.
    pub(super) fn schematic_shown(&self, right: bool) -> bool {
        self.design.is_some()
            && (!right || self.view_mode == ViewMode::Split)
            && self.pane_view(right) == ViewMode::Schematic
    }

    /// Whether either pane on screen shows a schematic.
    pub(super) fn any_schematic_shown(&self) -> bool {
        self.schematic_shown(false) || self.schematic_shown(true)
    }

    /// Whether a schematic on screen draws a design with Liberty cells, so
    /// `P` has PG pins to show: the RTL, or the Gate netlist beside or
    /// instead of it.
    pub(super) fn has_visible_pg_library(&self) -> bool {
        let cells = |d: Option<&Design>| {
            d.and_then(|d| d.cell_lib.as_ref())
                .is_some_and(|lib| !lib.cells.is_empty())
        };
        let rtl = self.schematic_shown(false) && !self.is_gate_pane(false);
        let gate = self.is_gate_pane(false) || self.is_gate_pane(true);
        (rtl && cells(self.design.as_ref()))
            || (gate && cells(self.compare.as_ref().map(|c| &c.design)))
    }

    /// Whether the layout has an optical die map for `D`.
    pub(super) fn layout_has_die_map(&self) -> bool {
        self.layout
            .phys
            .as_ref()
            .is_some_and(|p| p.die_map.is_some())
    }

    /// What the selection stands for in the design of a pane: itself in its
    /// own design, its RTL owner, or every gate it matches.
    pub(super) fn pane_targets(&self, gate: bool) -> Vec<DesignRef> {
        let Some(sel) = self.selected else {
            return Vec::new();
        };
        match &self.compare {
            Some(cmp) if gate != cmp.selected_is_gate => {
                if gate {
                    cmp.map.gate_matches(sel).to_vec()
                } else {
                    cmp.map.rtl_owner(sel).into_iter().collect()
                }
            }
            _ => vec![sel],
        }
    }

    /// The one item the selection stands for in a pane's design, if one.
    pub(super) fn pane_selection(&self, gate: bool) -> Option<DesignRef> {
        match self.pane_targets(gate).as_slice() {
            [one] => Some(*one),
            _ => None,
        }
    }

    /// A pane's selection when it is an instance, port or net of the module shown.
    fn cone_seed(&self, gate: bool) -> Option<DesignRef> {
        let seed = self.pane_selection(gate)?;
        let (_, module) = self.design_of(gate);
        matches!(seed, DesignRef::Instance(m, _) | DesignRef::Port(m, _) | DesignRef::Net(m, _) if m == module)
            .then_some(seed)
    }

    fn pane_cone(&self, gate: bool, seed: DesignRef, dir: ConeDir) -> ConeResult {
        let (design, module) = self.design_of(gate);
        compute_cone(design, module, seed, dir, self.show_pg)
    }

    /// Selects `target`, an item of the Gate netlist when `is_gate`. Each
    /// active cone follows it as its seed, and ends where there is none.
    pub(super) fn select_ref(&mut self, target: Option<DesignRef>, is_gate: bool) {
        self.selected = target;
        let mut redraw = (self.compare.as_mut())
            .map(|c| c.selected_is_gate = is_gate)
            .is_some();
        for gate in [false, true] {
            if let Some(dir) = self.cone_of(gate).map(|c| c.dir) {
                let cone = (self.cone_seed(gate)).map(|seed| self.pane_cone(gate, seed, dir));
                *self.cone_slot(gate) = cone;
                redraw = true;
            }
        }
        if redraw {
            for right in [false, true] {
                if self.schematic_shown(right) {
                    self.sync_cone_layer(right);
                }
            }
            self.bump_inspector_overlay();
        }
        self.sync_waveform_selection();
    }

    /// `Esc`: no selection, so no cone on either pane.
    pub(super) fn clear_selection_and_cones(&mut self) {
        self.select_ref(None, false);
    }

    /// `B` / `F`: turns the fanin or fanout side of a schematic pane's
    /// logic cone on or off, from the pane's selection.
    pub(super) fn toggle_cone(&mut self, right: bool, fanin: bool) {
        let gate = self.is_gate_pane(right);
        let cur = self.cone_dir(gate);
        let next = match self.cone_seed(gate) {
            Some(seed) => {
                let dir = if fanin {
                    cur.toggle_fanin()
                } else {
                    cur.toggle_fanout()
                };
                dir.is_active().then(|| self.pane_cone(gate, seed, dir))
            }
            None if cur.is_active() => None,
            None => {
                self.status = "Select an instance, port, or net first".to_string();
                return;
            }
        };
        self.status = match &next {
            None => "Logic cone: off".to_string(),
            Some(c) if c.dir == ConeDir::Fanin => format!(
                "Logic cone: Fanin ({} cells, depth {})",
                c.fanin_instances.len(),
                c.fanin_depth
            ),
            Some(c) if c.dir == ConeDir::Fanout => format!(
                "Logic cone: Fanout ({} cells, depth {})",
                c.fanout_instances.len(),
                c.fanout_depth
            ),
            Some(c) => format!(
                "Logic cone: In {} / Out {} cells",
                c.fanin_instances.len(),
                c.fanout_instances.len()
            ),
        };
        if next.is_some() {
            self.mark_mission(MissionGoal::MakeCone);
            if gate {
                self.mark_mission(MissionGoal::GateCone);
            }
        }
        *self.cone_slot(gate) = next;
        self.sync_cone_layer(right);
        self.bump_inspector_overlay();
    }

    /// Shows the gate-level netlist `gate` beside the RTL in a Compare
    /// Split, its `gate_top` matched to the RTL top.
    pub fn set_compare(&mut self, gate: Design, gate_top: ModuleId) {
        let map = CompareMap::build(self.rtl(), self.top, &gate, gate_top);
        self.compare = Some(CompareState {
            design: gate,
            top: gate_top,
            map,
            selected_is_gate: false,
            solo_gate: false,
            cone: None,
        });
        self.set_view(ViewMode::Split);
    }

    /// `c` in Compare's Split: centres the other pane on what the selection
    /// stands for there, the RTL back at its top for an owner there.
    pub(super) fn center_opposite(&mut self, right: bool) {
        let other = !right;
        let gate = self.is_gate_pane(other);
        let targets = self.pane_targets(gate);
        let top = self.top;
        let at_top = |r: &DesignRef| matches!(r, DesignRef::Instance(m, _) | DesignRef::Port(m, _) | DesignRef::Net(m, _) if *m == top);
        if !gate && !self.path.0.is_empty() && targets.iter().any(at_top) {
            self.path = HierarchyPath::default();
            self.cone = None;
            self.relayout();
        }
        if self.center_pane_on(other, &targets) {
            self.mark_mission(MissionGoal::CenterOpposite);
        } else {
            self.status = "No match in opposite pane".to_string();
        }
    }

    /// Gives a pane's scene a new generation after it changed.
    pub(super) fn touch(&mut self, right: bool) {
        let generation = self.fresh_gen();
        self.pane_mut(right).scene_gen = generation;
    }

    pub(super) fn fresh_gen(&mut self) -> u64 {
        self.next_gen += 1;
        self.next_gen - 1
    }

    /// Shows `scene` in a pane; a layout query kept for that pane no longer
    /// describes what it shows.
    pub(super) fn put_scene(&mut self, right: bool, scene: Scene) {
        self.pane_mut(right).scene = scene;
        self.touch(right);
        if self.layout.last_query.is_some_and(|(k, _)| k.0 == right) {
            self.layout.last_query = None;
        }
    }

    /// The RTL design; only views of a loaded design call this.
    pub(super) fn rtl(&self) -> &Design {
        self.design.as_ref().expect("RTL views have a design")
    }

    /// Whether keys act on the right pane in Split: its canvas or the layout's
    /// Layers have focus, or a side panel entered from the right canvas.
    pub(super) fn right_active(&self) -> bool {
        self.view_mode == ViewMode::Split
            && match self.focus {
                Focus::Canvas => false,
                Focus::RightCanvas | Focus::Layers => true,
                Focus::Hierarchy | Focus::Inspector => self.last_canvas_right,
                // The panel acts on the schematic of the design it lists.
                Focus::Waveform | Focus::Sandbox => {
                    self.vcd.as_ref().is_some_and(|v| v.active_is_gate) && self.is_gate_pane(true)
                }
                // The cut line is over the layout, the right pane of Split.
                Focus::CrossSection => true,
            }
    }

    pub(super) fn set_focus(&mut self, focus: Focus) {
        self.focus = focus;
        if matches!(focus, Focus::Canvas | Focus::RightCanvas) {
            self.last_canvas_right = focus == Focus::RightCanvas;
            self.sync_vcd_side();
        }
    }

    /// What the main pane, or the right pane of Split, shows.
    pub(super) fn pane_view(&self, right: bool) -> ViewMode {
        match (self.view_mode, right) {
            (ViewMode::Split, false) => ViewMode::Schematic,
            (ViewMode::Split, true) if self.layout.phys.is_some() || self.flow.is_some() => {
                ViewMode::Layout
            }
            (ViewMode::Split, true) if self.compare.is_some() => ViewMode::Schematic,
            (ViewMode::Split, true) => ViewMode::Pnr,
            (mode, _) => mode,
        }
    }

    /// Whether a pane shows the physical layout.
    pub(super) fn layout_shown(&self) -> bool {
        self.layout.phys.is_some() && matches!(self.view_mode, ViewMode::Layout | ViewMode::Split)
    }

    pub fn view_mode(&self) -> ViewMode {
        self.view_mode
    }

    /// The main pane, or the right pane of Split.
    pub fn pane(&self, right: bool) -> &PaneState {
        if right { &self.right } else { &self.left }
    }

    pub fn pane_mut(&mut self, right: bool) -> &mut PaneState {
        if right {
            &mut self.right
        } else {
            &mut self.left
        }
    }

    pub fn canvas(&self) -> Rect {
        self.left.canvas
    }

    pub fn right_canvas(&self) -> Rect {
        self.right.canvas
    }

    pub fn surface_kind(&self) -> SurfaceKind {
        self.left.surface.kind()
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

    /// Names of the instances on the path to the module shown, joined by `sep`.
    pub(super) fn path_names(&self, sep: char) -> String {
        let names: Vec<String> = (1..=self.path.0.len())
            .filter_map(|n| {
                self.instance_at(&self.path.0[..n])
                    .map(|i| i.name.to_string())
            })
            .collect();
        names.join(&sep.to_string())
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

    /// Rebuilds the layout pane's scene for its camera, layers and depth.
    pub(super) fn requery(&mut self) {
        let right = match self.view_mode {
            ViewMode::Layout => false,
            ViewMode::Split => true,
            _ => return,
        };
        let Some(phys) = &self.layout.phys else {
            return;
        };
        let (w, h) = self.pane(right).canvas_size();
        let camera = self.render_camera(right);
        let view = camera.viewport_aabb(w, h);
        let key = (
            right,
            camera.zoom.to_bits(),
            self.layout.max_depth,
            self.layout.overview_gen,
            self.overlay_gen,
        );
        // The last query still serves while the whole viewport is inside it.
        let inside = |area: Aabb| {
            area.contains(Point::new(view.min_x, view.min_y))
                && area.contains(Point::new(view.max_x, view.max_y))
        };
        // A gliding pane keeps a scene queried at a nearby zoom; a settled
        // one needs its exact zoom.
        let animating = self.pane_animating(right);
        let serves = |k: QueryKey| {
            let ratio = camera.zoom / f64::from_bits(k.1);
            (k.0, k.2, k.3, k.4) == (key.0, key.2, key.3, key.4)
                && if animating {
                    (ZOOM_HYSTERESIS_LO..=ZOOM_HYSTERESIS_HI).contains(&ratio)
                } else {
                    k.1 == key.1
                }
        };
        if self
            .layout
            .last_query
            .is_some_and(|(k, area)| serves(k) && inside(area))
        {
            return;
        }
        let (mx, my) = (view.width() * OVERSCAN, view.height() * OVERSCAN);
        let area = Aabb::new(
            view.min_x - mx,
            view.min_y - my,
            view.max_x + mx,
            view.max_y + my,
        );
        let pane = if right {
            &mut self.right
        } else {
            &mut self.left
        };
        // Exact while the queried area, overscan included, holds at most
        // `VIEWPORT_ITEM_BUDGET` unselectable shapes. Zooming in keeps the
        // capacity a zoomed-out chip grew, which the budget bounds.
        let mut scene = std::mem::replace(&mut pane.scene, Scene::empty());
        phys.query_viewport_budgeted_into(
            area,
            camera.zoom,
            self.layout.max_depth,
            self.layout.xprobe.as_ref(),
            VIEWPORT_ITEM_BUDGET,
            &mut scene,
        );
        self.layout_rc(&mut scene);
        let summary = self.layout_overlays(&mut scene);
        self.layout_drc(&mut scene, Some(area));
        // What the overlay matched depends on the area queried.
        if let Some(sta) = &mut self.sta
            && sta.layout_summary != summary
        {
            sta.layout_summary = summary;
            self.inspector_cache = None;
        }
        self.put_scene(right, scene);
        self.layout.last_query = Some((key, area));
    }

    /// Fits every pane on screen to its whole scene, a layout to the whole
    /// chip, at once: a new view or module does not glide in.
    pub fn fit(&mut self) {
        self.fit_pane(false);
        if self.view_mode == ViewMode::Split {
            self.fit_pane(true);
        }
        self.snap_displays();
        self.requery();
    }

    /// Fits one pane; an empty canvas, or a flow's layout before its first
    /// stage, is fitted once it has room and something to show. That first
    /// fit shows at once; later ones glide.
    pub(super) fn fit_pane(&mut self, right: bool) {
        let (w, h) = self.pane(right).canvas_size();
        let view = self.pane_view(right);
        let pending =
            w == 0.0 || h == 0.0 || (view == ViewMode::Layout && self.layout.phys.is_none());
        let was_fitted = self.pane(right).fitted;
        self.pane_mut(right).fitted = !pending;
        if pending {
            return;
        }
        let bounds = match (&self.layout.phys, view) {
            (Some(phys), ViewMode::Layout) => phys.bounds,
            _ => self.pane(right).scene.bounds,
        };
        let pane = self.pane_mut(right);
        pane.camera.fit_to(bounds, w, h);
        if !was_fitted {
            pane.snap_display();
        }
    }

    /// Takes the canvases of a new frame layout. A pane gets its first fit
    /// once it has room; after that a resize keeps the world point at its
    /// centre and its zoom, and a hidden pane keeps both until it returns.
    pub(super) fn set_canvases(&mut self, canvas: Rect, right_canvas: Rect) {
        let mut changed = false;
        for (right, rect) in [(false, canvas), (true, right_canvas)] {
            let pane = self.pane_mut(right);
            if std::mem::replace(&mut pane.canvas, rect) == rect || rect.is_empty() {
                continue;
            }
            let view = pane.view();
            pane.history.size = (f64::from(rect.width), f64::from(rect.height));
            if pane.fitted {
                pane.place(view);
                pane.snap_display();
            } else {
                self.fit_pane(right);
            }
            changed = true;
        }
        if changed {
            self.requery();
        }
    }

    /// Forgets the `z` steps of both panes when what they show changes.
    fn reset_history(&mut self) {
        for pane in [&mut self.left, &mut self.right] {
            let history = &mut pane.history;
            history.undo.clear();
            history.redo.clear();
            history.panning = false;
        }
    }

    /// Shows the module at `path` (fitted, when the level changes) and selects
    /// `target` in it, centred on screen. Search and the hierarchy find RTL
    /// items, so the Gate shown alone gives way to Compare's Split.
    pub fn goto(&mut self, path: HierarchyPath, target: Option<DesignRef>) {
        self.open_level(path, target, true);
    }

    /// [`Self::goto`], centred on `target` only when `centre`.
    fn open_level(&mut self, path: HierarchyPath, target: Option<DesignRef>, centre: bool) {
        if (self.compare.as_mut()).is_some_and(|c| std::mem::take(&mut c.solo_gate)) {
            self.set_focus(Focus::Canvas);
            self.set_view(ViewMode::Split);
        }
        let level = path != self.path;
        if level {
            self.path = path;
            self.reset_history();
            self.relayout();
            self.fit();
        }
        self.select_ref(target, false);
        if centre && let Some(target) = target {
            self.center_pane(false, target);
        }
        // Another level shows where it ends up, without a glide.
        if level {
            self.snap_displays();
            self.requery();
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
        self.reload_with_sim_meta(result.map(|design| (design, None)));
    }

    /// [`Self::reload`] that also takes the new sandbox metadata. A clean
    /// reload stops the sandbox; one that keeps the view keeps it running.
    pub fn reload_with_sim_meta(&mut self, result: Result<(Design, Option<SimMetadata>)>) {
        let (design, meta) = match result {
            Ok((design, meta)) if design.diagnostics.is_empty() => (design, meta),
            Ok((design, _)) => {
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

        self.exit_sandbox();
        if let Some(meta) = meta {
            self.sim_meta = meta;
        }
        if let Some(cmp) = &mut self.compare {
            cmp.map = CompareMap::build(&design, top, &cmp.design, cmp.top);
            cmp.selected_is_gate = false;
            cmp.cone = None;
        }
        self.cone = None;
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
        self.inspector_cache = None;
        if matches!(self.modal, Some(Modal::Search(_))) {
            self.modal = None;
        }
        self.path = HierarchyPath(found.clone().unwrap_or_default());
        // The layout's items carry RTL ids of the old design: match the new
        // one before either pane is drawn again, so the overlays bind to it,
        // and query the layout pane again, even with the same camera.
        if let Some(phys) = &self.layout.phys {
            self.layout.xprobe = Some(CrossProbeMap::build(self.rtl(), self.top, phys));
            self.layout.last_query = None;
            if let Some(cs) = &mut self.cross_section {
                cs.invalidate();
            }
        }
        self.relayout();
        self.snap_displays();
        self.requery();
        self.status = if found.is_some() {
            "Reloaded".to_string()
        } else {
            self.reset_history();
            self.fit();
            "Reloaded (path removed, returned to top)".to_string()
        };
    }

    /// Shows the current module in `mode`, fitted and centred on the
    /// selection, which is kept.
    pub(super) fn set_view(&mut self, mode: ViewMode) {
        if self.view_mode == ViewMode::Split && mode != ViewMode::Split {
            self.right.surface.clear_graphics();
        }
        self.view_mode = mode;
        self.ruler = None;
        // The cut line moves with the layout between Split and Layout.
        if !self.layout_shown() {
            self.close_cross_section();
        }
        if (self.sandbox.as_ref()).is_some_and(|sb| !self.sandbox_owner_shown(sb.gate)) {
            self.exit_sandbox();
        }
        if !self.focus_order().contains(&self.focus) {
            self.set_focus(Focus::Canvas);
        }
        self.sync_vcd_side();
        self.reset_history();
        // Fit and centre on the canvases of the new view, not the old one.
        self.layout_canvases();
        self.show_module();
        self.fit();
        // What the selection stands for in the design now shown.
        let targets = self.pane_targets(self.is_gate_pane(false));
        self.center_pane_on(false, &targets);
        self.snap_displays();
        self.requery();
    }

    /// Builds the current module's scenes in the current view; the layout is
    /// queried by [`App::requery`].
    fn show_module(&mut self) {
        self.relink_vcd();
        match self.view_mode {
            ViewMode::Layout => {}
            ViewMode::Pnr => self.show_pnr(),
            ViewMode::Schematic | ViewMode::Split => {
                self.rebuild_schematic();
                if self.pnr_shown() {
                    self.show_pnr();
                }
            }
        }
    }

    /// Lays the left pane's schematic out again, and Compare's Gate pane,
    /// with the kept layer visibility, PG setting and overlays; the cameras stay.
    pub(super) fn rebuild_schematic(&mut self) {
        for right in [false, true] {
            if right && !self.schematic_shown(true) {
                continue;
            }
            let (design, module) = self.design_of(self.is_gate_pane(right));
            let mut scene = layout_module_with_pg(design, module, self.show_pg);
            for (layer, &visible) in scene.layers.iter_mut().zip(&self.schematic_layers) {
                layer.visible = visible;
            }
            self.put_schematic(right, scene);
        }
    }

    /// Shows or hides Liberty PG pins, which cones follow. A schematic on
    /// screen is laid out again; other views take the setting when the
    /// schematic next shows.
    pub fn set_show_pg(&mut self, show: bool) {
        self.show_pg = show;
        for gate in [false, true] {
            if let Some(c) = self.cone_of(gate) {
                let cone = self.pane_cone(gate, c.seed, c.dir);
                *self.cone_slot(gate) = Some(cone);
            }
        }
        if self.schematic_shown(false) {
            self.rebuild_schematic();
        }
    }

    /// `P`: flips [`App::show_pg`] and says which way.
    pub(super) fn toggle_pg(&mut self) {
        self.set_show_pg(!self.show_pg);
        let state = if self.show_pg { "shown" } else { "hidden" };
        self.status = format!("PG pins: {state}");
        self.mark_mission(MissionGoal::TogglePg);
    }

    pub(super) fn cycle_surface(&mut self) {
        let kinds = available_surfaces(&self.caps);
        let next = kinds
            .iter()
            .position(|k| *k == self.left.surface.kind())
            .map_or(0, |i| (i + 1) % kinds.len());
        // Each pane draws through its own surface, so Kitty image ids differ.
        let open = || create_surface(kinds[next], &self.caps);
        match open().and_then(|left| Ok((left, open()?))) {
            Ok((left, right)) => {
                self.left.surface.clear_graphics();
                self.right.surface.clear_graphics();
                self.left.surface = left;
                self.right.surface = right;
                self.status = format!("Surface: {}", kinds[next].label());
            }
            Err(err) => self.status = err.to_string(),
        }
    }

    /// Centres one pane on `target`: a layout on the target's whole extent,
    /// on screen or not; other views on its items in their scene.
    pub(super) fn center_pane(&mut self, right: bool, target: DesignRef) {
        self.center_pane_on(right, &[target]);
    }

    /// [`Self::center_pane`] on the union of `targets`; `false` when none
    /// of them shows there.
    pub(super) fn center_pane_on(&mut self, right: bool, targets: &[DesignRef]) -> bool {
        let bounds = match (&self.layout.phys, self.pane_view(right)) {
            (Some(phys), ViewMode::Layout) => (targets.iter())
                .filter_map(|t| phys.bounds_of(*t, self.layout.xprobe.as_ref()))
                .reduce(Aabb::union),
            _ => self
                .pane(right)
                .scene
                .items
                .iter()
                .filter(|i| i.design_ref.is_some_and(|r| targets.contains(&r)))
                .filter_map(|i| i.try_bounds())
                .reduce(Aabb::union),
        };
        let Some(b) = bounds else { return false };
        let pane = self.pane_mut(right);
        pane.record(false);
        pane.place((b.center(), pane.camera.zoom));
        self.requery();
        true
    }

    pub(super) fn drill_down(&mut self) {
        let Some(DesignRef::Instance(mod_id, id)) = self.selected else {
            return;
        };
        let gate = self.compare.as_ref().is_some_and(|c| c.selected_is_gate);
        let (design, module) = self.design_of(gate);
        // An instance of another level, selected on the layout of Split.
        if mod_id != module {
            return;
        }
        let inst = design.module(mod_id).instance(id);
        self.status = match design.module(inst.module_id).kind {
            ModuleKind::BlackBox => format!("{} is a BlackBox", inst.name),
            ModuleKind::PrimitiveGate(_) => format!("{} is a primitive gate", inst.name),
            ModuleKind::UserModule if gate => {
                format!(
                    "{} is a gate-level module; the Gate pane shows its top",
                    inst.name
                )
            }
            ModuleKind::UserModule => {
                let mut path = self.path.clone();
                path.push(id);
                self.goto(path, None);
                return self.mark_mission(MissionGoal::DrillDown);
            }
        };
    }

    pub(super) fn go_up(&mut self) {
        let mut path = self.path.clone();
        if let Some(id) = path.pop() {
            // The parent stays fitted, its cone following the instance left.
            let parent = DesignRef::Instance(self.module_at(&path.0), id);
            self.open_level(path, Some(parent), false);
        }
    }

    /// Opens a hierarchy path; a BlackBox instance is selected in its parent.
    pub(super) fn open_path(&mut self, path: Vec<InstanceId>) {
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

    /// Saves the active pane as SVG: a layout as its whole top cell on the
    /// visible layers, with the RC, STA and every shown DRC marker.
    pub(super) fn export(&mut self) {
        let right = self.right_active();
        let whole;
        let scene = match (&self.layout.phys, self.pane_view(right)) {
            (Some(phys), ViewMode::Layout) => {
                let mut scene = phys.export_scene(None).expect("no layer filter to reject");
                self.layout_rc(&mut scene);
                self.layout_overlays(&mut scene);
                self.layout_drc(&mut scene, None);
                whole = scene;
                &whole
            }
            _ => &self.pane(right).scene,
        };
        // Compare's panes have one title, so each names its design.
        let side = match &self.compare {
            Some(_) if self.is_gate_pane(right) => ".gate",
            Some(_) => ".rtl",
            None => "",
        };
        let path = self
            .export_dir
            .join(format!("{}{side}.svg", file_stem(&scene.title)));
        self.status = match fs::write(&path, export_svg(scene, SvgTheme::Dark)) {
            Ok(()) => format!("Saved {}", path.display()),
            Err(err) => format!("Export failed: {}: {err}", path.display()),
        };
    }
}

impl PaneState {
    fn new(surface: Box<dyn RenderSurface>, scene_gen: u64) -> Self {
        Self {
            scene: Scene::new(ModuleId(0), ""),
            camera: Camera::default(),
            display_camera: Camera::default(),
            surface,
            canvas: Rect::default(),
            scene_gen,
            fitted: false,
            history: CameraHistory::default(),
        }
    }

    pub(super) fn canvas_size(&self) -> (f64, f64) {
        (f64::from(self.canvas.width), f64::from(self.canvas.height))
    }

    /// The world point at the centre of the pane, and its zoom.
    pub(super) fn view(&self) -> (Point, f64) {
        let (w, h) = self.history.size;
        (
            self.camera.screen_to_world(w / 2.0, h / 2.0),
            self.camera.zoom,
        )
    }

    /// Draws the pane at its camera, ending a glide.
    pub(super) fn snap_display(&mut self) {
        self.display_camera = self.camera;
    }

    fn camera_differs(&self) -> bool {
        self.display_camera != self.camera
    }

    /// Glides the drawn camera `dt` towards the target: the zoom in log
    /// space, the offset by the share of the change in `1 / zoom` that
    /// holds the screen point both cameras show at one world point. Ends on
    /// the target once close. Returns whether it moved.
    fn step_display(&mut self, dt: Duration) -> bool {
        if !self.camera_differs() {
            return false;
        }
        let (cur, target) = (self.display_camera, self.camera);
        let alpha = 1.0 - (-dt.as_secs_f64() / CAMERA_TAU_SECS).exp();
        let ln_r = (target.zoom / cur.zoom).ln();
        let (zoom, beta) = if ln_r == 0.0 {
            (target.zoom, alpha)
        } else {
            let beta = (-alpha * ln_r).exp_m1() / (-ln_r).exp_m1();
            (cur.zoom * (alpha * ln_r).exp(), beta)
        };
        let next = Camera {
            offset_x: cur.offset_x + (target.offset_x - cur.offset_x) * beta,
            offset_y: cur.offset_y + (target.offset_y - cur.offset_y) * beta,
            zoom,
        };
        let settled = (target.offset_x - next.offset_x).abs() * target.zoom < SETTLE_CELLS
            && (target.offset_y - next.offset_y).abs() * target.zoom < SETTLE_CELLS
            && (target.zoom / next.zoom - 1.0).abs() < SETTLE_ZOOM_REL;
        self.display_camera = if settled { target } else { next };
        true
    }

    /// Puts world point `c` at the centre of the pane, at `zoom`.
    fn place(&mut self, (c, zoom): (Point, f64)) {
        let (w, h) = self.history.size;
        let camera = &mut self.camera;
        camera.zoom = zoom;
        camera.offset_x = c.x - w / 2.0 / zoom;
        camera.offset_y = c.y - h / 2.0 / zoom;
    }

    /// Keeps the view for `z` before it changes. A run of pans is one
    /// step, and a new step drops the ones `z` went back over.
    pub(super) fn record(&mut self, pan: bool) {
        let view = self.view();
        let history = &mut self.history;
        if !(pan && history.panning) {
            if history.undo.len() == HISTORY_CAP {
                history.undo.remove(0);
            }
            history.undo.push(view);
            history.redo.clear();
        }
        history.panning = pan;
    }

    /// `z` / `Z`: the view before the last change, or forward again.
    pub(super) fn step_history(&mut self, back: bool) -> bool {
        let view = self.view();
        let history = &mut self.history;
        let (from, to) = if back {
            (&mut history.undo, &mut history.redo)
        } else {
            (&mut history.redo, &mut history.undo)
        };
        let Some(step) = from.pop() else {
            return false;
        };
        to.push(view);
        history.panning = false;
        self.place(step);
        true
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

    use crossterm::event::{
        KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };

    use super::*;
    use std::sync::Arc;

    use crate::ir::NetId;
    use crate::phys::{CellRef, DieMap, DieTile, PdkPreset, load_def, load_gds, load_lef};
    use crate::render::FrameContext;
    use crate::scene::{LayerId, Primitive, SceneItem};
    use crate::tui::input::PAN_X;
    use crate::verilog::{ParseOptions, parse_verilog};

    /// Keeps the scene generation and overlay flag of each frame drawn.
    struct Spy(Rc<RefCell<Vec<(u64, bool)>>>);

    impl RenderSurface for Spy {
        fn kind(&self) -> SurfaceKind {
            SurfaceKind::Box
        }

        fn render(
            &mut self,
            _: &Scene,
            _: &Camera,
            _: Option<DesignRef>,
            _: Rect,
            _: &mut Buffer,
            ctx: crate::render::FrameContext,
        ) {
            self.0.borrow_mut().push((ctx.scene_gen, ctx.obscured));
        }
    }

    fn chip() -> PhysicalLayout {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/layout/sample_chip.gds");
        load_gds(&path, None, PdkPreset::Sky130).unwrap()
    }

    fn press(app: &mut App, c: char) -> bool {
        app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
    }

    fn rtl(rel: &str) -> Design {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("fixtures/verilog")
            .join(rel);
        parse_verilog(&ParseOptions {
            paths: vec![path],
            ..Default::default()
        })
        .unwrap()
    }

    fn drawn(mut app: App, w: u16, h: u16) -> (App, Terminal<TestBackend>) {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| app.render(f)).unwrap();
        (app, term)
    }

    fn split() -> App {
        let design = rtl("01_counter.v");
        let phys = chip();
        let xprobe = CrossProbeMap::build(&design, design.primary_top().unwrap(), &phys);
        App::new_layout(phys, Some((design, xprobe)))
    }

    fn key(app: &mut App, code: KeyCode, modifiers: KeyModifiers, kind: KeyEventKind) -> bool {
        app.handle_key(KeyEvent::new_with_kind(code, modifiers, kind))
    }

    fn click(app: &mut App, kind: MouseEventKind, (column, row): (u16, u16)) -> bool {
        app.handle_mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        })
    }

    fn same_view(a: Camera, b: Camera) -> bool {
        (a.offset_x - b.offset_x).abs() < 1e-9
            && (a.offset_y - b.offset_y).abs() < 1e-9
            && (a.zoom - b.zoom).abs() < 1e-12
    }

    /// Keeps the context of each frame drawn, as a surface of its kind.
    struct Frames(SurfaceKind, Rc<RefCell<Vec<FrameContext>>>);

    impl RenderSurface for Frames {
        fn kind(&self) -> SurfaceKind {
            self.0
        }

        fn render(
            &mut self,
            _: &Scene,
            _: &Camera,
            _: Option<DesignRef>,
            _: Rect,
            _: &mut Buffer,
            ctx: FrameContext,
        ) {
            self.1.borrow_mut().push(ctx);
        }
    }

    type CtxFrames = Rc<RefCell<Vec<(FrameContext, Option<DesignRef>)>>>;

    /// Keeps the context and highlight of each frame drawn.
    struct CtxSpy(CtxFrames);

    impl RenderSurface for CtxSpy {
        fn kind(&self) -> SurfaceKind {
            SurfaceKind::Box
        }

        fn render(
            &mut self,
            _: &Scene,
            _: &Camera,
            highlight: Option<DesignRef>,
            _: Rect,
            _: &mut Buffer,
            ctx: FrameContext,
        ) {
            self.0.borrow_mut().push((ctx, highlight));
        }
    }

    /// Puts a `CtxSpy` on both panes; returns their frames.
    fn spy_panes(app: &mut App) -> (CtxFrames, CtxFrames) {
        let (left, right): (CtxFrames, CtxFrames) = (Rc::default(), Rc::default());
        app.left.surface = Box::new(CtxSpy(Rc::clone(&left)));
        app.right.surface = Box::new(CtxSpy(Rc::clone(&right)));
        (left, right)
    }

    const FRAME: Duration = Duration::from_millis(16);

    /// A die map over the chip, on the layout and the layout pane's scene.
    fn add_die_map(app: &mut App) {
        let phys = app.layout.phys.as_mut().unwrap();
        let tile = DieTile {
            density: 200,
            ..DieTile::default()
        };
        let map = Arc::new(DieMap {
            bounds: phys.bounds,
            width: 2,
            height: 2,
            tiles: vec![tile; 4],
        });
        phys.die_map = Some(Arc::clone(&map));
        let right = app.view_mode == ViewMode::Split;
        app.pane_mut(right).scene.die_map = Some(map);
    }

    /// The layout pane rests, its scene queried at the zoom it is drawn at.
    fn queried_exactly(app: &App) -> bool {
        let right = app.view_mode == ViewMode::Split;
        let zoom = app.render_camera(right).zoom.to_bits();
        !app.pane_animating(right)
            && (app.layout.last_query).is_some_and(|(k, _)| k.0 == right && k.1 == zoom)
    }

    /// Starts a zoom glide on the layout pane, still drawn as queried.
    fn glide_layout(app: &mut App) {
        let right = app.view_mode == ViewMode::Split;
        app.set_focus(if right {
            Focus::RightCanvas
        } else {
            Focus::Canvas
        });
        assert!(press(app, '+'));
        assert!(app.pane_animating(right));
        assert!(!queried_exactly(app));
    }

    #[test]
    fn panes_glide_and_settle_on_their_own_and_a_settled_layout_queries_its_zoom() {
        let (mut app, _term) = drawn(split(), 160, 50);
        app.set_smooth_camera(true);
        assert!(!app.camera_animating());
        // A zoom on the layout, and a longer pan on the schematic.
        app.set_focus(Focus::RightCanvas);
        assert!(press(&mut app, '+'));
        let queried = app.right.scene_gen;
        app.set_focus(Focus::Canvas);
        for _ in 0..3 {
            press(&mut app, 'L');
        }
        let (left, right) = (app.render_camera(false), app.render_camera(true));
        assert!(app.advance_camera(FRAME));
        assert_ne!(app.render_camera(false), left);
        assert_ne!(app.render_camera(true), right, "both panes step");
        let mut layout_first = false;
        while app.advance_camera(FRAME) {
            if app.pane_animating(true) {
                assert_eq!(app.right.scene_gen, queried, "a glide keeps the scene");
            } else {
                assert!(queried_exactly(&app));
                layout_first |= app.pane_animating(false);
            }
        }
        assert!(
            layout_first,
            "the layout settles while the schematic glides"
        );
        assert_ne!(app.right.scene_gen, queried, "the new zoom is queried");
        assert!(!app.camera_animating());
        assert_eq!(app.render_camera(false), app.left.camera);
        assert_eq!(app.render_camera(true), app.right.camera);
    }

    #[test]
    fn a_gliding_layout_keeps_its_scene_within_the_zoom_band_and_inside_its_area() {
        let (mut app, _term) = drawn(App::new_layout(chip(), None), 160, 50);
        app.set_smooth_camera(true);
        let queried = app.left.scene_gen;
        // 1.25² is inside the band: two zooms glide on one scene.
        press(&mut app, '+');
        press(&mut app, '+');
        let mut gens = vec![];
        while app.pane_animating(false) {
            app.advance_camera(FRAME);
            gens.push(app.left.scene_gen);
        }
        let (gliding, last) = gens.split_at(gens.len() - 1);
        assert!(gliding.iter().all(|&g| g == queried));
        assert_ne!(last[0], queried, "the settled zoom is queried");
        // 1.25⁴ is past it: the glide queries again on the way.
        let settled = app.left.scene_gen;
        for _ in 0..4 {
            press(&mut app, '+');
        }
        let mut gens = vec![];
        while app.pane_animating(false) {
            app.advance_camera(FRAME);
            gens.push(app.left.scene_gen);
        }
        assert!(gens[..gens.len() - 1].iter().any(|&g| g != settled));
        assert!(queried_exactly(&app));
    }

    #[test]
    fn every_snap_queries_the_layout_at_the_zoom_it_is_drawn_at() {
        let (mut app, mut term) = drawn(split(), 160, 50);
        app.set_smooth_camera(true);
        glide_layout(&mut app);
        app.set_smooth_camera(false);
        assert!(queried_exactly(&app), "turning the glide off");
        app.set_smooth_camera(true);

        glide_layout(&mut app);
        term.backend_mut().resize(150, 45);
        term.draw(|f| app.render(f)).unwrap();
        assert!(queried_exactly(&app), "a resize");

        glide_layout(&mut app);
        app.reload(Ok(rtl("01_counter.v")));
        assert!(queried_exactly(&app), "a reload");

        glide_layout(&mut app);
        app.set_view(ViewMode::Layout);
        assert!(queried_exactly(&app), "another view");

        // Another level.
        let design = rtl("02_alu_hier.v");
        let phys = chip();
        let xprobe = CrossProbeMap::build(&design, design.primary_top().unwrap(), &phys);
        let (mut app, _term) = drawn(App::new_layout(phys, Some((design, xprobe))), 160, 50);
        app.set_smooth_camera(true);
        let child = (app.hierarchy().into_iter())
            .find(|p| {
                p.len() == 1 && app.rtl().module(app.module_at(p)).kind == ModuleKind::UserModule
            })
            .unwrap();
        glide_layout(&mut app);
        app.goto(HierarchyPath(child), None);
        assert!(queried_exactly(&app), "a drill down");
        glide_layout(&mut app);
        app.go_up();
        assert!(queried_exactly(&app), "going up");

        // The first fit shows at once; a later one glides.
        let mut app = App::new_layout(chip(), None);
        app.set_smooth_camera(true);
        let (mut app, _term) = drawn(app, 160, 50);
        assert!(app.left.fitted && queried_exactly(&app));
        press(&mut app, '+');
        while app.advance_camera(FRAME) {}
        assert!(press(&mut app, 'f'));
        assert!(app.camera_animating(), "f glides");
    }

    #[test]
    fn frames_mark_gliding_panes_and_the_optical_die_on_pixel_surfaces() {
        let (mut app, mut term) = drawn(split(), 160, 50);
        let (left, right) = (Rc::default(), Rc::default());
        app.left.surface = Box::new(Frames(SurfaceKind::HalfBlock, Rc::clone(&left)));
        app.right.surface = Box::new(Frames(SurfaceKind::HalfBlock, Rc::clone(&right)));
        let mut draw = |app: &mut App| {
            term.draw(|f| app.render(f)).unwrap();
            let last = |frames: &Rc<RefCell<Vec<FrameContext>>>| {
                let ctx = *frames.borrow().last().unwrap();
                (ctx.interactive, ctx.die_view)
            };
            (last(&left), last(&right))
        };
        // Indexed GDS loads build a real DieMap, so optical die view starts on
        // the layout pane; clearing it turns die_view off until one is attached.
        assert_eq!(draw(&mut app), ((false, false), (false, true)));
        app.right.scene.die_map = None;
        assert_eq!(
            draw(&mut app),
            ((false, false), (false, false)),
            "no die map"
        );
        add_die_map(&mut app);
        assert_eq!(draw(&mut app), ((false, false), (false, true)));

        app.set_smooth_camera(true);
        app.set_focus(Focus::RightCanvas);
        press(&mut app, '+');
        assert_eq!(draw(&mut app), ((false, false), (true, true)));
        app.set_focus(Focus::Canvas);
        press(&mut app, 'l');
        assert_eq!(draw(&mut app), ((true, false), (true, true)));
        while app.advance_camera(FRAME) {}
        assert_eq!(draw(&mut app), ((false, false), (false, true)));

        for (kind, optical) in [
            (SurfaceKind::Box, false),
            (SurfaceKind::Braille, false),
            (SurfaceKind::Kitty, true),
            (SurfaceKind::Sixel, true),
            (SurfaceKind::HalfBlock, true),
        ] {
            app.right.surface = Box::new(Frames(kind, Rc::clone(&right)));
            assert_eq!(draw(&mut app).1, (false, optical), "{kind:?}");
        }
    }

    #[test]
    fn small_pans_reuse_the_overscanned_query_until_the_view_leaves_it() {
        let (mut app, _term) = drawn(App::new_layout(chip(), None), 160, 50);
        let queried = app.left.scene_gen;
        let (w, _) = app.left.canvas_size();
        // Pans of PAN_X cells stay inside the margin until they add up past it.
        let steps = (w * OVERSCAN / PAN_X).ceil() as usize;
        for _ in 1..steps {
            assert!(press(&mut app, 'l'));
            assert_eq!(app.left.scene_gen, queried, "a small pan reuses the scene");
        }
        assert!(press(&mut app, 'l'));
        let requeried = app.left.scene_gen;
        assert_ne!(requeried, queried, "leaving the stored area queries once");
        assert!(press(&mut app, 'h'));
        assert_eq!(app.left.scene_gen, requeried);
        // A zoom is a new query.
        assert!(press(&mut app, '+'));
        assert_ne!(app.left.scene_gen, requeried);
    }

    #[test]
    fn z_steps_back_over_a_run_of_pans_as_one_and_a_new_step_drops_redo() {
        let (mut app, _term) = drawn(App::new(rtl("02_alu_hier.v")), 120, 40);
        let fitted = app.left.camera;
        for _ in 0..3 {
            press(&mut app, 'l');
        }
        let panned = app.left.camera;
        press(&mut app, '+');
        assert!(press(&mut app, 'z'));
        assert!(same_view(app.left.camera, panned));
        assert!(press(&mut app, 'z'));
        assert!(
            same_view(app.left.camera, fitted),
            "three pans are one step"
        );
        assert!(!press(&mut app, 'z'));
        assert!(press(&mut app, 'Z'));
        assert!(same_view(app.left.camera, panned));
        press(&mut app, 'h');
        assert!(!press(&mut app, 'Z'), "a new step drops the redo");

        // Only the last HISTORY_CAP steps are kept; zooming goes on.
        for i in 0..HISTORY_CAP + 6 {
            press(&mut app, if i % 2 == 0 { '+' } else { '-' });
        }
        let mut steps = 0;
        while press(&mut app, 'z') {
            steps += 1;
        }
        assert_eq!(steps, HISTORY_CAP);
    }

    #[test]
    fn a_resize_keeps_the_view_centre_and_zoom() {
        let (mut app, mut term) = drawn(App::new(rtl("02_alu_hier.v")), 120, 40);
        press(&mut app, '+');
        press(&mut app, 'l');
        let (centre, zoom) = app.left.view();
        for (w, h) in [(150, 45), (90, 30), (60, 20)] {
            term.backend_mut().resize(w, h);
            term.draw(|f| app.render(f)).unwrap();
            let (c, z) = app.left.view();
            assert_eq!(z, zoom);
            assert!((c.x - centre.x).abs() < 1e-9 && (c.y - centre.y).abs() < 1e-9);
        }
    }

    #[test]
    fn v_fits_and_centres_on_the_canvases_of_the_new_view() {
        let (mut app, mut term) = drawn(App::new(rtl("02_alu_hier.v")), 160, 40);
        press(&mut app, 'n');
        let target = app.selected.unwrap();
        // Schematic, P&R, then Split halves the left canvas.
        press(&mut app, 'v');
        press(&mut app, 'v');
        assert_eq!(app.view_mode, ViewMode::Split);
        let camera = app.left.camera;
        term.draw(|f| app.render(f)).unwrap();
        assert_eq!(app.left.camera, camera, "the draw does not fit again");
        let item = app
            .left
            .scene
            .items
            .iter()
            .find(|i| i.design_ref == Some(target));
        let (sx, _) = app
            .left
            .camera
            .world_to_screen(item.unwrap().bounds().center());
        assert!((sx - f64::from(app.left.canvas.width) / 2.0).abs() < 1e-6);
    }

    #[test]
    fn held_keys_repeat_moves_only_and_chords_are_left_to_the_terminal() {
        let (mut app, _term) = drawn(App::new(rtl("02_alu_hier.v")), 120, 40);
        let fitted = app.left.camera;
        let (none, repeat) = (KeyModifiers::NONE, KeyEventKind::Repeat);
        assert!(key(&mut app, KeyCode::Char('l'), none, repeat));
        assert_ne!(app.left.camera, fitted);
        assert!(!key(&mut app, KeyCode::Char('v'), none, repeat));
        assert_eq!(app.view_mode, ViewMode::Schematic);
        assert!(!key(
            &mut app,
            KeyCode::Char('l'),
            none,
            KeyEventKind::Release
        ));
        let ctrl = KeyModifiers::CONTROL;
        assert!(!key(
            &mut app,
            KeyCode::Char('q'),
            ctrl,
            KeyEventKind::Press
        ));
        assert!(!key(
            &mut app,
            KeyCode::Char('e'),
            KeyModifiers::ALT,
            KeyEventKind::Press
        ));
        assert!(!app.quit && app.status.is_empty());
        // Shift types capitals.
        assert!(key(
            &mut app,
            KeyCode::Char('N'),
            KeyModifiers::SHIFT,
            KeyEventKind::Press
        ));
        assert!(app.selected.is_some());
        // Ctrl+C quits from inside a modal.
        press(&mut app, '/');
        assert!(key(&mut app, KeyCode::Char('c'), ctrl, KeyEventKind::Press));
        assert!(app.quit);
    }

    #[test]
    fn split_panels_act_on_the_canvas_they_were_entered_from() {
        let (mut app, _term) = drawn(split(), 160, 50);
        let tab = |app: &mut App, code| key(app, code, KeyModifiers::NONE, KeyEventKind::Press);
        tab(&mut app, KeyCode::Tab);
        tab(&mut app, KeyCode::Tab);
        assert_eq!(app.focus, Focus::Hierarchy);
        assert!(app.right_active());
        for _ in 0..3 {
            tab(&mut app, KeyCode::BackTab);
        }
        assert_eq!(app.focus, Focus::Inspector);
        assert!(!app.right_active(), "entered from the left canvas");
        tab(&mut app, KeyCode::BackTab);
        assert_eq!(app.focus, Focus::Layers);
        assert!(app.right_active(), "Layers belong to the layout pane");

        // Depth keys need the layout on screen.
        app.focus = Focus::Canvas;
        press(&mut app, '<');
        let depth = app.layout.max_depth;
        assert!(depth.is_some());
        press(&mut app, 'v');
        press(&mut app, 'v');
        assert_eq!(app.view_mode, ViewMode::Schematic);
        press(&mut app, '>');
        assert_eq!(app.layout.max_depth, depth);
    }

    #[test]
    fn only_a_press_and_release_in_place_of_one_pane_clicks() {
        let (mut app, _term) = drawn(split(), 160, 50);
        let (l, r) = (app.left.canvas, app.right.canvas);
        let (left, right) = ((l.x + 2, l.y + 2), (r.x + 2, r.y + 2));
        let (down, up) = (
            MouseEventKind::Down(MouseButton::Left),
            MouseEventKind::Up(MouseButton::Left),
        );
        let kept = Some(DesignRef::Module(app.module_id()));
        app.selected = kept;
        // A release over the other pane is no click.
        click(&mut app, down, left);
        assert!(!click(&mut app, up, right));
        assert_eq!(app.selected, kept);
        // Nor is a press that moved, even back to where it started.
        click(&mut app, down, left);
        click(
            &mut app,
            MouseEventKind::Drag(MouseButton::Left),
            (left.0 + 3, left.1),
        );
        click(&mut app, MouseEventKind::Drag(MouseButton::Left), left);
        assert!(!click(&mut app, up, left));
        assert_eq!(app.selected, kept);
        // Behind a modal the canvas takes no clicks.
        press(&mut app, '?');
        click(&mut app, down, left);
        assert!(!click(&mut app, up, left));
        assert_eq!(app.selected, kept);
        press(&mut app, '?');
        // In place, the release selects what is under it.
        assert!(click(&mut app, down, left));
        assert!(click(&mut app, up, left));
        assert_ne!(app.selected, kept);
    }

    #[test]
    fn an_open_search_lists_the_new_layout_after_a_stage_swap() {
        let def = |name: &str| {
            let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/layout/alu_sky130.def");
            let mut phys = crate::phys::load_def(&path, None, PdkPreset::Sky130).unwrap();
            let alu = phys.components.iter_mut().find(|c| c.inst_name == "u_alu");
            alu.unwrap().inst_name = name.into();
            phys
        };
        let (mut app, _term) = drawn(App::new_layout(def("u_alu"), None), 160, 50);
        press(&mut app, '/');
        for c in "u_al".chars() {
            press(&mut app, c);
        }
        // What a flow stage does to the layout on screen.
        app.layout.phys = Some(def("u_alu_next"));
        app.layout.overview_gen = app.fresh_gen();
        press(&mut app, 'u');
        let Some(Modal::Search(search)) = &app.modal else {
            panic!("Search stays open")
        };
        assert_eq!(search.query, "u_alu");
        assert_eq!(search.matches()[0].label, "u_alu_next");
    }

    /// Counts the terminal images it is asked to drop.
    struct Clears(Rc<RefCell<usize>>);

    impl RenderSurface for Clears {
        fn kind(&self) -> SurfaceKind {
            SurfaceKind::Box
        }

        fn render(
            &mut self,
            _: &Scene,
            _: &Camera,
            _: Option<DesignRef>,
            _: Rect,
            _: &mut Buffer,
            _: crate::render::FrameContext,
        ) {
        }

        fn clear_graphics(&mut self) {
            *self.0.borrow_mut() += 1;
        }
    }

    #[test]
    fn hiding_a_pane_or_switching_surfaces_drops_its_graphics() {
        let (mut app, _term) = drawn(split(), 160, 50);
        let (left, right) = (Rc::new(RefCell::new(0)), Rc::new(RefCell::new(0)));
        app.left.surface = Box::new(Clears(Rc::clone(&left)));
        app.right.surface = Box::new(Clears(Rc::clone(&right)));
        press(&mut app, 'v');
        assert_eq!(app.view_mode, ViewMode::Layout);
        assert_eq!((*left.borrow(), *right.borrow()), (0, 1));
        press(&mut app, 'g');
        assert_eq!((*left.borrow(), *right.borrow()), (1, 2));
    }

    #[test]
    fn t_cycles_the_labels_of_both_split_panes_on_the_same_scenes() {
        let (mut app, mut term) = drawn(split(), 160, 50);
        let (left, right) = spy_panes(&mut app);
        let mut draw = |app: &mut App| {
            term.draw(|f| app.render(f)).unwrap();
            let last = |frames: &CtxFrames| frames.borrow().last().unwrap().0;
            (last(&left), last(&right))
        };
        let (l0, r0) = draw(&mut app);
        assert_eq!(
            (l0.label_mode, r0.label_mode),
            (LabelMode::Auto, LabelMode::Auto)
        );
        for mode in [LabelMode::All, LabelMode::Off, LabelMode::Auto] {
            assert!(press(&mut app, 'T'));
            assert_eq!(app.status, format!("Labels: {}", mode.label()));
            let (l, r) = draw(&mut app);
            assert_eq!((l.label_mode, r.label_mode), (mode, mode));
            assert_eq!((l.scene_gen, r.scene_gen), (l0.scene_gen, r0.scene_gen));
        }
    }

    #[test]
    fn a_layout_pane_highlights_the_net_of_a_selected_schematic_port() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/layout");
        let lef = load_lef(&[dir.join("alu_sky130.lef")]).unwrap();
        let phys = load_def(&dir.join("alu_sky130.def"), Some(&lef), PdkPreset::Sky130).unwrap();
        let design = rtl("02_alu_hier.v");
        let top = design.primary_top().unwrap();
        let xprobe = CrossProbeMap::build(&design, top, &phys);
        let (mut app, mut term) = drawn(App::new_layout(phys, Some((design, xprobe))), 160, 50);
        let (left, right) = spy_panes(&mut app);
        let mut draw = |app: &mut App| {
            term.draw(|f| app.render(f)).unwrap();
            let last = |frames: &CtxFrames| frames.borrow().last().unwrap().1;
            (last(&left), last(&right))
        };
        let module = app.rtl().module(top);
        let port = DesignRef::Port(top, module.find_port("zero_flag").unwrap());
        let net = DesignRef::Net(top, module.find_net("zero_flag").unwrap());

        app.selected = Some(port);
        assert_eq!(draw(&mut app), (Some(port), Some(net)));
        app.selected = Some(net);
        assert_eq!(draw(&mut app), (Some(net), Some(net)));
        app.selected = Some(port);
        app.set_view(ViewMode::Layout);
        assert_eq!(draw(&mut app).0, Some(net), "the Layout view");
    }

    #[test]
    fn layer_edits_renew_the_generations_they_change() {
        let frames = Rc::new(RefCell::new(Vec::new()));
        let spy = Box::new(Spy(Rc::clone(&frames)));
        let mut app = App::layout_with_surface(chip(), None, TerminalCaps::from_env(), spy);
        let mut term = Terminal::new(TestBackend::new(160, 50)).unwrap();
        let mut draw = |app: &mut App| {
            term.draw(|f| app.render(f)).unwrap();
            *frames.borrow().last().unwrap()
        };
        let (first, overview) = (draw(&mut app), app.layout.overview_gen);
        assert_eq!(draw(&mut app), first);

        // Opacity tints the shown scene in place; the overview stays.
        app.focus = Focus::Layers;
        let before = app.layout.phys.as_ref().unwrap().layers[0].opacity;
        assert!(press(&mut app, 'o'));
        let tinted = draw(&mut app);
        let after = app.layout.phys.as_ref().unwrap().layers[0].opacity;
        assert_ne!(after, before);
        assert_eq!(app.left.scene.layers[0].opacity, after);
        assert_ne!(tinted.0, first.0);
        assert_eq!(app.layout.overview_gen, overview);

        // Visibility re-queries the scene and rebuilds the overview.
        assert!(press(&mut app, ' '));
        assert_ne!(app.layout.overview_gen, overview);
        assert_ne!(draw(&mut app).0, tinted.0);
        assert!(press(&mut app, '?'));
        assert!(draw(&mut app).1, "Help covers the canvas");
    }

    #[test]
    fn lazy_overview_builds_only_on_minimap_render_and_preserves_gen() {
        let draw = |app: &mut App, (w, h): (u16, u16)| {
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            term.draw(|f| app.render(f)).unwrap();
        };
        let mut app = App::new_layout(chip(), None);
        let generation = app.layout.overview_gen;
        // Hidden, behind the Inspector, in a window too narrow or too short.
        app.minimap = false;
        draw(&mut app, (160, 50));
        app.minimap = true;
        app.focus = Focus::Inspector;
        draw(&mut app, (160, 50));
        app.focus = Focus::Canvas;
        draw(&mut app, (70, 50));
        draw(&mut app, (160, 14));
        assert!(app.layout.overview.is_none());
        // Shown: built on the draw, once, under the layout's generation.
        app.minimap = false;
        assert!(press(&mut app, 'm'));
        assert!(app.layout.overview.is_none());
        draw(&mut app, (160, 50));
        let built = |app: &App| app.layout.overview.as_ref().map(|o| o.items.as_ptr());
        let first = built(&app);
        assert!(first.is_some());
        for _ in 0..2 {
            assert!(press(&mut app, 'm'));
            draw(&mut app, (160, 50));
        }
        assert_eq!((built(&app), app.layout.overview_gen), (first, generation));
        // Opacity keeps it; visibility drops it under a new generation.
        app.focus = Focus::Layers;
        assert!(press(&mut app, 'o'));
        draw(&mut app, (160, 50));
        assert_eq!((built(&app), app.layout.overview_gen), (first, generation));
        assert!(press(&mut app, ' '));
        assert!(app.layout.overview.is_none());
        let hidden = app.layout.overview_gen;
        assert_ne!(hidden, generation);
        draw(&mut app, (160, 50));
        assert!(app.layout.overview.is_some());
        assert_eq!(app.layout.overview_gen, hidden);

        // Split: only the layout pane's minimap builds it.
        let mut app = split();
        draw(&mut app, (160, 50));
        assert!(!app.right_active() && app.layout.overview.is_none());
        app.set_focus(Focus::RightCanvas);
        draw(&mut app, (160, 50));
        assert!(app.layout.overview.is_some());
    }

    #[test]
    fn requery_keeps_capacity_across_zoom_cycles_and_releases_on_layout_swap() {
        // 100,000 unselectable wires across the chip: past the budget in
        // full, a few thousand zoomed in.
        let mut phys = chip();
        let top = phys.top_cell;
        let die = phys.cells[top].local_bbox;
        let (layer, pitch) = (phys.layers[0].id, die.height() / 100_000.0);
        let wires = (0..100_000).map(|i| {
            let y = die.min_y + f64::from(i) * pitch;
            let b = Aabb::new(die.min_x, y, die.max_x, y + pitch / 2.0);
            crate::phys::PhysShape {
                layer,
                ref_id: None,
                geom: crate::phys::PhysGeom::Rect(b),
            }
        });
        phys.cells[top].shapes.extend(wires);
        phys.cells[top].build_index();
        let (mut app, _term) = drawn(App::new_layout(phys, None), 160, 50);
        let unselectable = |app: &App| {
            let s = &app.left.scene;
            let label = |i: &&SceneItem| matches!(i.primitive, Primitive::Label { .. });
            s.items
                .iter()
                .filter(|i| i.design_ref.is_none() && !label(i))
                .count()
        };
        assert_eq!(unselectable(&app), VIEWPORT_ITEM_BUDGET);
        let cycle = |app: &mut App| {
            let mut least = usize::MAX;
            for c in ['+'; 20].into_iter().chain(['-'; 20]) {
                assert!(press(app, c));
                least = least.min(unselectable(app));
            }
            assert!(least < 4096, "{least} zoomed in");
            assert_eq!(unselectable(app), VIEWPORT_ITEM_BUDGET);
        };
        let buffers = |app: &App| {
            let s = &app.left.scene;
            let (items, layers) = (&s.items, &s.layers);
            (
                items.as_ptr(),
                items.capacity(),
                layers.as_ptr(),
                layers.capacity(),
            )
        };
        cycle(&mut app);
        let warm = buffers(&app);
        assert!(warm.1 <= 2 * VIEWPORT_ITEM_BUDGET, "{} items", warm.1);
        for _ in 0..2 {
            cycle(&mut app);
            assert_eq!(buffers(&app), warm);
        }
        // Another lesson's layout starts from buffers of its own size.
        app.apply_loaded_lesson(crate::lab::load_lesson(5).unwrap());
        assert!(app.lab_guide.is_some_and(|g| g.id == 5));
        assert!(buffers(&app).1 < warm.1 / 4, "{} items", buffers(&app).1);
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
        assert!(app.layout.last_query.is_some_and(|(k, _)| !k.0));
        app.set_view(ViewMode::Schematic);
        assert!(app.layout.last_query.is_none());
        // Fitted to the same camera, the layout is queried again.
        app.set_view(ViewMode::Layout);
        assert_eq!(app.left.scene.title, title);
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
        let phys_layers = |app: &App| app.layout.phys.as_ref().unwrap().layers.clone();
        let id = phys_layers(&app)[0].id;
        assert!(app.left.scene.layers.len() > 1);
        // The scene's copies in another order than the physical layers.
        app.left.scene.layers.reverse();
        let others: Vec<_> = app
            .left
            .scene
            .layers
            .iter()
            .filter(|l| l.id != id)
            .cloned()
            .collect();
        app.edit_phys_layer(0, |l| l.opacity = 64);
        assert_eq!(phys_layers(&app)[0].opacity, 64);
        assert_eq!(app.left.scene.layer(id).unwrap().opacity, 64);
        let after: Vec<_> = app
            .left
            .scene
            .layers
            .iter()
            .filter(|l| l.id != id)
            .cloned()
            .collect();
        assert_eq!(after, others, "other layers keep their opacity");
        // Without a copy only the physical layer changes.
        app.left.scene.layers.clear();
        app.edit_phys_layer(0, |l| l.opacity = 128);
        assert_eq!(phys_layers(&app)[0].opacity, 128);
    }

    fn alu_load(paths: &[&str], lib: &[&str]) -> Design {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        crate::tui::LoadConfig {
            paths: paths.iter().map(|p| root.join(p)).collect(),
            lib: lib.iter().map(|p| root.join(p)).collect(),
            ..Default::default()
        }
        .load()
        .unwrap()
    }

    fn named(design: &Design, m: ModuleId, name: &str) -> DesignRef {
        let inst = (design.module(m).instances.iter())
            .find(|i| i.name == name)
            .unwrap();
        DesignRef::Instance(m, inst.id)
    }

    /// The RTL ALU in a Compare Split beside its gate-level netlist.
    fn compare_alu() -> App {
        let gate = alu_load(
            &["fixtures/synopsys/alu_syn.vg"],
            &["fixtures/synopsys/mini_stdcell.lib"],
        );
        let top = gate.primary_top().unwrap();
        let mut app = App::new(alu_load(&["fixtures/verilog/02_alu_hier.v"], &[]));
        app.set_compare(gate, top);
        app
    }

    #[test]
    fn compare_panes_highlight_the_one_item_the_selection_stands_for() {
        let (mut app, mut term) = drawn(compare_alu(), 200, 60);
        let (left, right) = spy_panes(&mut app);
        let rtl = |name| named(app.rtl(), app.top, name);
        let (u_alu, u_rf, u_dec) = (rtl("u_alu"), rtl("u_rf"), rtl("u_dec"));
        let cmp = app.compare.as_ref().unwrap();
        let gate = |name| named(&cmp.design, cmp.top, name);
        let (alu, obuf) = (gate("u_alu/U5"), gate("U_OBUF_0"));
        let rf = [gate("u_rf/U5"), gate("u_rf/U6")];
        let dec = [gate("u_dec/U0"), gate("u_dec/U1")];
        let map = &mut app.compare.as_mut().unwrap().map;
        for (r, gates) in [(u_alu, &[alu][..]), (u_rf, &rf), (u_dec, &dec)] {
            map.rtl_to_gate.insert(r, gates.to_vec());
            for &g in gates {
                map.gate_to_rtl.insert(g, r);
            }
        }
        // Each pane's highlight and scene generation in a new frame.
        let mut frame = |app: &mut App, sel: DesignRef, is_gate: bool| {
            app.select_ref(Some(sel), is_gate);
            term.draw(|f| app.render(f)).unwrap();
            let last = |f: &CtxFrames| f.borrow().last().map(|(c, h)| (*h, c.scene_gen));
            (last(&left).unwrap(), last(&right).unwrap())
        };
        let ((l, _), (r, _)) = frame(&mut app, u_alu, false);
        assert_eq!((l, r), (Some(u_alu), Some(alu)), "1:1");
        let ((l, _), (r, rf_gen)) = frame(&mut app, u_rf, false);
        assert_eq!((l, r), (Some(u_rf), None), "1:N highlights no one gate");
        let (_, (r, dec_gen)) = frame(&mut app, u_dec, false);
        assert_eq!(r, None);
        assert_ne!(dec_gen, rf_gen, "another 1:N draws the Gate pane again");
        let ((l, _), (r, _)) = frame(&mut app, rf[1], true);
        assert_eq!(
            (l, r),
            (Some(u_rf), Some(rf[1])),
            "a gate shows its RTL owner"
        );
        let ((l, _), (r, _)) = frame(&mut app, obuf, true);
        assert_eq!((l, r), (None, Some(obuf)), "an unmatched gate");
        assert!(
            app.pnr.is_none() && !app.pnr_shown(),
            "no P&R beside the RTL"
        );
    }

    #[test]
    fn selections_and_cones_leave_the_layout_query_alone() {
        let (mut app, mut term) = drawn(split(), 160, 50);
        let port = (app.left.scene.items.iter())
            .find_map(|i| i.design_ref.filter(|r| matches!(r, DesignRef::Port(..))))
            .unwrap();
        assert!(app.layout.last_query.is_some());
        let (queried, overlays) = (app.right.scene_gen, app.overlay_gen);
        app.select_ref(Some(port), false);
        assert!(press(&mut app, 'B'));
        assert_eq!(app.cone_dir(false), ConeDir::Fanin);
        assert!(app.layout.last_query.is_some());
        assert_ne!(app.overlay_gen, overlays, "the Inspector shows the cone");
        key(
            &mut app,
            KeyCode::Esc,
            KeyModifiers::NONE,
            KeyEventKind::Press,
        );
        assert_eq!((app.selected, app.cone_dir(false)), (None, ConeDir::Off));
        term.draw(|f| app.render(f)).unwrap();
        assert!(app.layout.last_query.is_some());
        assert_eq!(
            app.right.scene_gen, queried,
            "the layout is not queried again"
        );
    }

    #[test]
    fn the_gate_netlist_alone_takes_its_own_sta_and_spef_overlays() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/synopsys");
        let sta = StaBundle::load(
            Some(&dir.join("alu_timing.rpt")),
            Some(&dir.join("alu.sdc")),
            Some(&dir.join("alu.sdf")),
        )
        .unwrap();
        let spef = crate::phys::load_spef(&dir.join("alu.spef")).unwrap();
        let mut app = compare_alu();
        app.apply_options(ViewerOptions {
            sta: Some(sta),
            spef: Some(spef),
            ..ViewerOptions::default()
        });
        let (mut app, mut term) = drawn(app, 200, 60);
        let rc = |app: &App, right: bool| {
            (app.pane(right).scene.items.iter())
                .filter(|i| i.layer == LayerId::PARASITIC_RC)
                .count()
        };
        assert!(
            rc(&app, true) > 0,
            "the Gate pane's nets carry their SPEF RC"
        );
        press(&mut app, 'v');
        assert!(app.is_gate_pane(false));
        assert!(rc(&app, false) > 0);
        // RC, timing, clocks, paths and PG pins, each on the gate netlist.
        for c in ['w', 'w', 't', 't', 'x', 'x', '}', '{', 'P', 'P'] {
            press(&mut app, c);
            term.draw(|f| app.render(f)).unwrap();
        }
        // A gate net past the RTL top's last one, in the Inspector.
        let (top, nets) = {
            let cmp = app.compare.as_ref().unwrap();
            (cmp.top, cmp.design.module(cmp.top).nets.len())
        };
        assert!(nets > app.rtl().module(app.top).nets.len());
        let last = u32::try_from(nets - 1).unwrap();
        app.select_ref(Some(DesignRef::Net(top, NetId(last))), true);
        term.draw(|f| app.render(f)).unwrap();
    }
    #[test]
    fn a_vcd_step_beside_a_still_layout_leaves_its_query_alone() {
        use crate::vcd::{LogicVal, SignalSeries, SignalSeriesId, VcdData, VcdSignal};
        let levels = [(0, '0'), (5, '1'), (10, '0')];
        let data = VcdData {
            timescale_unit: "ns".into(),
            timestamps: levels.iter().map(|l| l.0).collect(),
            signals: vec![VcdSignal {
                scope: vec!["counter".into()],
                name: "clk".into(),
                bit_range: None,
                width: 1,
                series: SignalSeriesId(0),
            }],
            series: vec![SignalSeries {
                changes: levels
                    .iter()
                    .map(|&(t, b)| (t, LogicVal::scalar(b)))
                    .collect(),
                width: 1,
            }],
            ..VcdData::default()
        };
        let mut app = split();
        app.set_vcd(data);
        let (mut app, mut term) = drawn(app, 160, 50);
        let has_wave = |app: &App, right: bool| {
            (app.pane(right).scene.layers.iter()).any(|l| l.id == LayerId::WAVEFORM)
        };
        assert!(
            has_wave(&app, false) && !has_wave(&app, true),
            "values on the schematic only"
        );
        let key = app.layout.last_query.map(|q| q.0);
        assert!(key.is_some());
        let (queried, camera) = (app.right.scene_gen, app.right.camera);
        for _ in 0..2 {
            assert!(press(&mut app, ';'));
            term.draw(|f| app.render(f)).unwrap();
        }
        assert_eq!(app.vcd().unwrap().cursor_idx, 2);
        assert_eq!(
            app.layout.last_query.map(|q| q.0),
            key,
            "the step keeps the layout query"
        );
        assert_eq!((app.right.scene_gen, app.right.camera), (queried, camera));
    }

    /// Lesson switches of `sililand lab`, over lessons read from the fixtures.
    mod lab {
        use std::cell::Cell as Count;
        use std::path::PathBuf;

        use ratatui::backend::Backend;
        use ratatui_image::picker::Picker;

        use super::*;
        use crate::lab::LAB_LESSONS;
        use crate::phys::{
            PdkStack, load_def_with_stack, load_drc, load_oasis_with_stack, load_spef,
        };
        use crate::sta::StaBundle;
        use crate::tui::{LoadConfig, ViewerOptions};
        use crate::vcd::load_vcd;

        fn fixture(rel: &str) -> PathBuf {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("fixtures")
                .join(rel)
        }

        fn load(paths: &[&str], lib: &[&str]) -> Design {
            LoadConfig {
                paths: paths.iter().map(|p| fixture(p)).collect(),
                lib: lib.iter().map(|p| fixture(p)).collect(),
                ..LoadConfig::default()
            }
            .load()
            .unwrap()
        }

        /// Lesson `id` (1, 2, 5 or 6) with the payload and overlays the lab
        /// gives it, read from the fixtures.
        fn lesson(id: u8) -> LoadedLesson {
            let rtl = || load(&["verilog/02_alu_hier.v"], &[]);
            let gates = || load(&["synopsys/alu_syn.vg"], &["synopsys/mini_stdcell.lib"]);
            let vcd = || Some(load_vcd(&fixture("synopsys/alu_sim.vcd")).unwrap());
            let drc = || Some(load_drc(&fixture("synopsys/alu_drc.rve")).unwrap());
            let (payload, options) = match id {
                1 => (
                    LessonPayload::Schematic(rtl()),
                    ViewerOptions {
                        vcd: vcd(),
                        ..ViewerOptions::default()
                    },
                ),
                2 => {
                    let gate = gates();
                    let top = gate.primary_top().unwrap();
                    (
                        LessonPayload::Schematic(rtl()),
                        ViewerOptions {
                            compare: Some((gate, top)),
                            ..ViewerOptions::default()
                        },
                    )
                }
                5 => {
                    let map = PdkStack::from_layer_map_file(&fixture("synopsys/mini_pdk.map"));
                    let oas = fixture("synopsys/alu_top.oas");
                    let phys = load_oasis_with_stack(&oas, None, &map.unwrap()).unwrap();
                    (
                        LessonPayload::Layout {
                            phys: Box::new(phys),
                            rtl: None,
                        },
                        ViewerOptions {
                            drc: drc(),
                            ..ViewerOptions::default()
                        },
                    )
                }
                _ => {
                    let tf = PdkStack::from_layer_map_file(&fixture("synopsys/mini_pdk.tf"));
                    let lef = load_lef(&[fixture("layout/alu_sky130.lef")]).unwrap();
                    let def = fixture("synopsys/alu_icc2.def");
                    let phys = load_def_with_stack(&def, Some(&lef), &tf.unwrap()).unwrap();
                    let gate = gates();
                    let xprobe = CrossProbeMap::build(&gate, gate.primary_top().unwrap(), &phys);
                    let sta = StaBundle::load(
                        Some(&fixture("synopsys/alu_timing.rpt")),
                        Some(&fixture("synopsys/alu.sdc")),
                        Some(&fixture("synopsys/alu.sdf")),
                    );
                    (
                        LessonPayload::Layout {
                            phys: Box::new(phys),
                            rtl: Some((gate, xprobe)),
                        },
                        ViewerOptions {
                            sta: Some(sta.unwrap()),
                            spef: Some(load_spef(&fixture("synopsys/alu.spef")).unwrap()),
                            drc: drc(),
                            vcd: vcd(),
                            ..ViewerOptions::default()
                        },
                    )
                }
            };
            LoadedLesson {
                lesson: &LAB_LESSONS[usize::from(id - 1)],
                payload,
                options,
            }
        }

        /// Counts the `clear_graphics` calls of a surface of its kind.
        struct Clears(SurfaceKind, Rc<Count<usize>>);

        impl RenderSurface for Clears {
            fn kind(&self) -> SurfaceKind {
                self.0
            }

            fn render(
                &mut self,
                _: &Scene,
                _: &Camera,
                _: Option<DesignRef>,
                _: Rect,
                _: &mut Buffer,
                _: FrameContext,
            ) {
            }

            fn clear_graphics(&mut self) {
                self.1.set(self.1.get() + 1);
            }
        }

        fn open(id: u8) -> (App, Terminal<TestBackend>) {
            let loaded = lesson(id);
            drawn(
                App::from_lab_lesson(loaded, TerminalCaps::default(), SurfaceArg::Auto).unwrap(),
                120,
                40,
            )
        }

        /// Puts surfaces of `kind` counting their clears in both panes.
        fn spy(app: &mut App, kind: SurfaceKind) -> Rc<Count<usize>> {
            let clears = Rc::new(Count::new(0));
            app.left.surface = Box::new(Clears(kind, Rc::clone(&clears)));
            app.right.surface = Box::new(Clears(kind, Rc::clone(&clears)));
            clears
        }

        #[test]
        fn a_switch_replaces_the_payload_and_every_overlay() {
            let (mut app, _term) = open(6);
            app.export_dir = PathBuf::from("lab-out");
            let area = app.area;
            assert_eq!(app.view_mode, ViewMode::Split);
            assert!(app.sta.is_some() && app.spef.is_some() && app.vcd.is_some());
            assert!(app.layout.drc.is_some() && app.layout.phys.is_some());

            app.apply_loaded_lesson(lesson(1));
            assert_eq!(
                (app.lab_guide.unwrap().id, app.view_mode),
                (1, ViewMode::Schematic)
            );
            assert!(app.vcd.is_some() && app.design.is_some());
            assert!(app.sta.is_none() && app.spef.is_none());
            assert!(app.layout.drc.is_none() && app.layout.phys.is_none());

            app.apply_loaded_lesson(lesson(5));
            assert_eq!(
                (app.lab_guide.unwrap().id, app.view_mode),
                (5, ViewMode::Layout)
            );
            assert!(app.layout.drc.is_some() && app.layout.phys.is_some());
            assert!(app.design.is_none() && app.vcd.is_none());

            app.apply_loaded_lesson(lesson(2));
            assert_eq!(
                (app.lab_guide.unwrap().id, app.view_mode),
                (2, ViewMode::Split)
            );
            assert!(app.compare.is_some() && app.design.is_some());
            assert!(app.layout.drc.is_none() && app.layout.phys.is_none());

            // Only the session carries over.
            assert_eq!(app.area, area);
            assert_eq!(app.export_dir, PathBuf::from("lab-out"));
            assert!(app.status.is_empty(), "{}", app.status);
        }

        #[test]
        fn only_a_switch_to_another_lesson_releases_the_graphics() {
            let (mut app, _term) = open(1);
            press(&mut app, '+');
            press(&mut app, 'n');
            app.inspector_scroll.at = 1;
            let clears = spy(&mut app, SurfaceKind::Box);
            let view = (app.left.camera, app.selected, app.inspector_scroll.at);
            assert!(view.1.is_some());

            app.open_lab_picker();
            app.switch_lab_lesson(1);
            assert!(app.modal.is_none());
            assert_eq!(
                (app.left.camera, app.selected, app.inspector_scroll.at),
                view
            );

            // A lesson that does not load and a surface that does not open
            // both leave the lesson shown as it is.
            app.open_lab_picker();
            app.switch_lab_lesson(9);
            assert!(app.status.starts_with("Lab load failed"), "{}", app.status);
            assert!(app.modal.is_none());
            app.lab_surface_arg = SurfaceArg::Kitty;
            app.open_lab_picker();
            app.apply_loaded_lesson(lesson(5));
            assert!(app.status.contains("Kitty graphics"), "{}", app.status);
            assert!(app.modal.is_none());
            assert_eq!(clears.get(), 0);
            assert_eq!(
                (app.lab_guide.unwrap().id, app.view_mode),
                (1, ViewMode::Schematic)
            );
            assert_eq!(
                (app.left.camera, app.selected, app.inspector_scroll.at),
                view
            );

            app.lab_surface_arg = SurfaceArg::Auto;
            app.apply_loaded_lesson(lesson(5));
            assert_eq!(clears.get(), 2, "each pane once");
            assert_eq!(app.lab_guide.unwrap().id, 5);
            assert!(!app.take_terminal_clear(), "text surfaces redraw in place");
        }

        #[test]
        fn a_graphics_surface_on_either_side_redraws_from_a_cleared_terminal() {
            use SurfaceKind::{Box as BoxKind, HalfBlock, Kitty, Sixel};
            for kind in [Kitty, Sixel, BoxKind, HalfBlock] {
                let (mut app, mut term) = open(1);
                spy(&mut app, kind);
                // An image left over the cell of the next frame's origin.
                let stale = ratatui::buffer::Cell::new("X");
                term.backend_mut()
                    .draw(std::iter::once((1, 0, &stale)))
                    .unwrap();
                app.apply_loaded_lesson(lesson(2));
                let gfx = matches!(kind, Kitty | Sixel);
                assert_eq!(app.take_terminal_clear(), gfx, "{kind:?}");
                assert!(!app.take_terminal_clear(), "{kind:?}: asked once");
                if gfx {
                    term.clear().unwrap();
                }
                term.draw(|f| app.render(f)).unwrap();
                let origin = term.backend().buffer()[(1, 0)].symbol();
                assert_eq!(origin, if gfx { "s" } else { "X" }, "{kind:?}");
            }

            // The surface of the lesson opened counts too.
            let (mut app, _term) = open(1);
            app.caps = TerminalCaps {
                kitty: true,
                picker: Some(Picker::halfblocks()),
                ..TerminalCaps::default()
            };
            app.lab_surface_arg = SurfaceArg::Kitty;
            app.apply_loaded_lesson(lesson(2));
            assert_eq!(app.surface_kind(), Kitty);
            assert!(app.take_terminal_clear());
        }
    }
}
