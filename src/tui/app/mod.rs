mod navigation;
mod overlays;
mod pane;
#[cfg(test)]
mod tests;

use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use crossterm::event::KeyCode;
use ratatui::layout::Rect;
use smol_str::SmolStr;

use super::ViewerOptions;
use super::analysis::{
    ActivityMode, OVERLAY_SLOTS, VcdActivityKey, ViewerAnalysis, order_overlays, overlay_rank,
};
use super::cross_section::{BottomDock, CrossSectionState, CutOverlay};
use super::flow_session::FlowSession;
use super::input::Drag;
use super::inspector::{InspectorCache, Preview};
use super::modals::Modal;
use super::pnr_session::PnrSession;
use super::ruler::Ruler;
use super::sandbox::SandboxState;
use super::search::SearchCursor;
use super::sidecar::Sidecars;
use super::sta_state::StaState;
use super::waveform::VcdState;
use crate::export::svg::{SvgTheme, write_svg};
use crate::ir::{
    Design, DesignRef, HierarchyPath, Instance, InstanceId, Module, ModuleId, ModuleKind, NetId,
    PortId,
};
use crate::lab::{LabGuide, LessonPayload, LoadedLesson, MissionGoal};
use crate::phys::drc::DrcIndex;
use crate::phys::hier::VIEWPORT_ITEM_BUDGET;
use crate::phys::spef::{apply_layout_rc_overlay_clean, apply_schematic_rc_overlay_clean};
use crate::phys::{CongestionMap, CrossProbeMap, DrcReport, PhysicalLayout, SpefSummary};
use crate::pnr::PnrConfig;
use crate::power::{ActivityMap, ActivitySource};
use crate::render::{
    BoxSurface, HalfBlockSurface, LabelMode, MinimapCache, RenderSurface, SurfaceArg, SurfaceKind,
    TerminalCaps, TerminalEnv, available_surfaces, create_surface,
};
use crate::scene::{Aabb, Camera, Layer, LayerId, Point, Scene};
use crate::schematic::cluster::{
    ClusterCard, ClusterKey, ClusterSummary, cluster_members, cluster_summary_scene,
};
use crate::schematic::compact::{
    CompactError, CompactLayout, CompactMeta, CompactPathOptions, layout_subset, layout_timing_path,
};
use crate::schematic::cone::{Graph, apply_cone_overlay_clean};
use crate::schematic::{
    CompareMap, ConeDir, ConeOptions, ConeResult, MAX_SCHEMATIC_NODES, append_compare_highlights,
    layout_module_with_pg,
};
use crate::sim::{Bit4, SimMetadata};
use crate::spice::{
    SpiceCutReport, SpiceDeck, analyze_cut_with_spef, apply_spice_cut_to_schematic_clean,
};
use crate::sta::overlay::apply_clocks_to_schematic_clean;
use crate::sta::{CtsReport, OverlaySummary, StaBundle, apply_sta_to_layout_clean};
use sililand_core::bit::BitKey;

pub use pane::PaneState;

/// Steps of `z` kept per pane.
const HISTORY_CAP: usize = 64;
/// A layout pane also queries this share of its width and height beyond each
/// edge, so small pans reuse the scene.
const OVERSCAN: f64 = 0.25;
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
    /// The DRC report drawn over the layout; `None` without one. Replace it
    /// through `App::set_drc`, which indexes it for drawing.
    pub drc: Option<DrcReport>,
    /// The violations of `drc` by area.
    drc_index: Option<DrcIndex>,
    /// Whether the DRC markers show (`V`).
    pub drc_visible: bool,
    /// The violation `(` / `)` last jumped to; `None` for a clean report.
    pub drc_cursor: Option<usize>,
    /// Optical die or CAD layers when zoomed out (`D`).
    pub die_view: DieViewMode,
}

impl LayoutState {
    /// Shows `report` with its first violation picked, indexed for drawing.
    fn attach_drc(&mut self, report: DrcReport) {
        self.drc_visible = true;
        self.drc_cursor = (!report.violations.is_empty()).then_some(0);
        self.drc_index = Some(DrcIndex::new(&report));
        self.drc = Some(report);
    }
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
    pub(super) at: usize,
    pub(super) max: usize,
    page: usize,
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
        self.page = usize::from(rows);
        self.max = lines.saturating_sub(self.page);
        self.at = self.at.min(self.max);
    }

    /// The range of `lines` lines shown, as of the last [`Self::fit`].
    pub(super) fn shown(&self, lines: usize) -> std::ops::Range<usize> {
        let at = self.at.min(lines);
        at..(at + self.page).min(lines)
    }
}

/// A row of the module tree: the instance path it opens.
pub(in crate::tui) struct TreeRow {
    pub(in crate::tui) path: Vec<InstanceId>,
}

/// Whether a module has more instances, assigns and ports than a schematic
/// lays out; it shows as its summary card.
pub(super) fn too_large(module: &Module) -> bool {
    module.instances.len() + module.assigns.len() + module.ports.len() > MAX_SCHEMATIC_NODES
}

/// What the schematics isolate (`i`): the whole module, or a compact
/// sub-schematic of the active timing path, a pinned cone, the SPICE deck's
/// cut, or cluster cards, on the panes of the design it belongs to.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum SchematicFocus {
    #[default]
    Full,
    Path {
        side_loads: bool,
    },
    Cone {
        gate: bool,
    },
    SpiceDeck {
        show_context: bool,
    },
    Cluster {
        gate: bool,
    },
    ClusterSubset {
        gate: bool,
    },
}

/// What a pane shows in place of its whole module's schematic.
#[derive(Default)]
pub(in crate::tui) struct FocusMeta {
    /// After the pane's title (`Path 1/3`); empty for a module too large
    /// to lay out, which shows its cluster cards without a focus.
    pub(in crate::tui) label: String,
    /// The cluster cards drawn, and the one clicked.
    pub(in crate::tui) cards: Vec<ClusterCard>,
    pub(in crate::tui) selected_card: Option<usize>,
    /// The prefix depth the cards are cut at.
    pub(in crate::tui) depth: usize,
    /// The boxes a compact layout drew.
    pub(in crate::tui) compact: Option<CompactMeta>,
}

/// A cluster card opened (`Enter`): its members, whose own cards are cut
/// one prefix level deeper.
pub(in crate::tui) struct ClusterDrillFrame {
    pub(in crate::tui) key: ClusterKey,
    pub(in crate::tui) members: Vec<InstanceId>,
    pub(in crate::tui) depth: usize,
}

/// Loaded SPICE deck and its per-design cut-boundary analysis (`--spice`).
pub(in crate::tui) struct SpiceState {
    pub(in crate::tui) deck: SpiceDeck,
    pub(in crate::tui) rtl_report: Option<SpiceCutReport>,
    pub(in crate::tui) gate_report: Option<SpiceCutReport>,
    /// Whether the cut shows on the schematics.
    pub(in crate::tui) show_cut: bool,
}

pub struct App {
    /// The RTL design; `None` for a physical layout opened on its own.
    pub design: Option<Design>,
    pub top: ModuleId,
    pub path: HierarchyPath,
    pub selected: Option<DesignRef>,
    /// The pin a Search report path named on `selected`, and whether its
    /// cell lists it; any other selection drops it.
    pub selected_pin: Option<(SmolStr, bool)>,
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
    pub(super) inspector_cache: Option<InspectorCache>,
    /// The stage `Enter` opens in the Inspector, as last drawn.
    pub(super) inspector_stage: Option<usize>,
    /// The raw report lines of a stage, open in the Inspector.
    pub(super) preview: Option<Preview>,
    /// What the schematics isolate (`i`).
    pub schematic_focus: SchematicFocus,
    /// The cluster cards opened on the RTL, then on the Gate netlist.
    pub(in crate::tui) cluster_stack: [Vec<ClusterDrillFrame>; 2],
    /// Generation shared across STA / SPEF / DRC overlays to invalidate layout
    /// viewport queries and Inspector caches cleanly without separate counters.
    pub(super) overlay_gen: u64,
    /// The timing report, SDC and SDF drawn over both panes; `None` without any.
    pub sta: Option<StaState>,
    /// Per-net SPEF parasitics; `None` without a SPEF.
    pub spef: Option<SpefSummary>,
    /// Loaded SPICE deck and per-design cut-boundary reports; `None` without `--spice`.
    pub(in crate::tui) spice: Option<SpiceState>,
    /// Whether the SPEF RC heatmap shows over both panes (`w`).
    pub show_rc_heatmap: bool,
    /// The GCell congestion map built for `layout.overview_gen`, `None`
    /// inside when no metal showed, and whether it shows (`C`).
    pub(super) congestion: Option<(u64, Option<CongestionMap>)>,
    pub(super) show_congestion: bool,
    /// `--saif` and `--power` activity, and the VCD's over the waveform window.
    pub(super) activity_saif: Option<ActivityMap>,
    pub(super) activity_power: Option<ActivityMap>,
    pub(super) activity_vcd_cache: Option<(VcdActivityKey, ActivityMap)>,
    /// The activity source drawn (`A`).
    pub(super) activity_mode: ActivityMode,
    /// The clock latencies of `--timing`, and whether their skew shows (`Y`).
    pub(super) cts: Option<CtsReport>,
    pub(super) show_cts_skew: bool,
    /// Bumped when the VCD's values change: a new dump or a sandbox step.
    pub(super) vcd_gen: u64,
    /// Whether panes glide to camera changes, stepped by [`App::advance_camera`].
    smooth_camera: bool,
    /// Label visibility of both panes (`T`).
    pub label_mode: LabelMode,
    /// Active logic cone for the RTL schematic (`None` == `ConeDir::Off`).
    pub cone: Option<ConeResult>,
    /// What the cones of both designs leave out and how deep they reach,
    /// set from the palette.
    pub cone_options: ConeOptions,
    /// The connectivity cones walk, of the RTL module shown and of the Gate
    /// top, each with the module it was built for.
    pub(super) cone_graphs: [Option<(ModuleId, Graph)>; 2],
    /// The `--compare` netlist shown beside the RTL.
    pub compare: Option<CompareState>,
    /// The `--vcd` waveform, its panel and where it matches each design.
    pub(super) vcd: Option<VcdState>,
    /// What the loaders of the RTL and of `--compare` found for the sandbox.
    pub(super) sim_meta: SimMetadata,
    pub(super) compare_sim_meta: SimMetadata,
    /// The live logic sandbox (`S`), while it runs.
    pub(super) sandbox: Option<Box<SandboxState>>,
    /// The analysis files read after the viewer showed, and their failures.
    pub(super) sidecars: Option<Sidecars>,
    /// The built-in lab lesson shown (`sililand lab`); `None` outside the lab.
    pub lab_guide: Option<&'static LabGuide>,
    /// The lesson's missions done this session, bit `i` for mission `i`.
    pub(super) lab_missions_done: u8,
    /// The `--surface` of `sililand lab`, resolved again for each lesson.
    lab_surface_arg: SurfaceArg,
    /// The terminal's environment, read at startup and kept across lessons.
    pub(in crate::tui) terminal_env: TerminalEnv,
    /// Set by a lesson switch on a graphics surface: the next draw starts
    /// from a cleared terminal.
    needs_terminal_clear: bool,
    /// Where the open Search's walk of the list stands, and the generation
    /// of the last one started.
    pub(super) search_cursor: Option<SearchCursor>,
    pub(super) search_gen: u64,
    /// Whether Search waits for a pause in typing and walks in slices
    /// between frames, as the terminal viewer does; headless, it walks at once.
    pub(super) search_sliced: bool,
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
        let mut app = Self::with_surface_unbuilt(design, caps, surface);
        app.rebuild_schematic();
        app
    }

    /// [`Self::with_surface`] before its schematic is laid out, which
    /// [`Self::apply_startup`] does once.
    pub(in crate::tui) fn with_surface_unbuilt(
        design: Design,
        caps: TerminalCaps,
        surface: Box<dyn RenderSurface>,
    ) -> Self {
        let top = design.primary_top().expect("a parsed design has a module");
        let status = match design.diagnostics.len() {
            0 => String::new(),
            n => format!("{n} parse diagnostics, see Inspector"),
        };
        Self {
            design: Some(design),
            top,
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
        let mut app = Self::layout_with_surface_unbuilt(phys, rtl, caps, surface);
        app.set_view(app.view_mode);
        app
    }

    /// [`Self::layout_with_surface`] before either pane is built, which
    /// [`Self::apply_startup`] does once.
    pub(in crate::tui) fn layout_with_surface_unbuilt(
        phys: PhysicalLayout,
        rtl: Option<(Design, CrossProbeMap)>,
        caps: TerminalCaps,
        surface: Box<dyn RenderSurface>,
    ) -> Self {
        let (design, xprobe) = rtl.unzip();
        let mut app = match design {
            Some(design) => Self::with_surface_unbuilt(design, caps, surface),
            None => Self::blank(caps, surface),
        };
        app.layout.phys_levels = ref_levels(&phys);
        app.layout.phys = Some(phys);
        app.layout.xprobe = xprobe;
        app.view_mode = if app.design.is_some() {
            ViewMode::Split
        } else {
            ViewMode::Layout
        };
        app
    }

    /// What [`Self::apply_options`] then [`Self::apply_analysis`] attach to
    /// a viewer from [`Self::with_surface_unbuilt`] or
    /// [`Self::layout_with_surface_unbuilt`], each pane on screen then built
    /// once. The clock latencies go in after the STA bundle, which drops them.
    pub(in crate::tui) fn apply_startup(&mut self, opts: ViewerOptions, analysis: ViewerAnalysis) {
        let ViewerOptions {
            show_pg,
            sta,
            spef,
            drc,
            compare,
            vcd,
            spice,
        } = opts;
        if show_pg {
            self.show_pg = true;
        }
        if let Some((gate, top)) = compare {
            let map = CompareMap::build(self.rtl(), self.top, &gate, top);
            self.compare = Some(CompareState {
                design: gate,
                top,
                map,
                selected_is_gate: false,
                solo_gate: false,
                cone: None,
            });
            self.view_mode = ViewMode::Split;
        }
        if let Some(sta) = sta {
            self.sta = (!sta.is_empty()).then(|| StaState::from_bundle(sta));
            self.cts = None;
        }
        if let Some(spef) = spef {
            self.spef = Some(spef);
            self.show_rc_heatmap = true;
        }
        if let Some(drc) = drc {
            self.layout.attach_drc(drc);
        }
        let ViewerAnalysis { saif, power, cts } = analysis;
        for map in [saif, power].into_iter().flatten() {
            match map.source {
                Some(ActivitySource::ReportPower) => self.activity_power = Some(map),
                Some(ActivitySource::Saif) => self.activity_saif = Some(map),
                Some(ActivitySource::Vcd) | None => {}
            }
        }
        if let Some(cts) = cts {
            self.set_cts_report(cts);
        }
        if let Some(vcd) = vcd {
            self.vcd = Some(VcdState::new(vcd));
            self.bump_vcd_gen();
        }
        if let Some(deck) = spice {
            self.set_spice(deck);
        }
        self.set_view(self.view_mode);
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
            selected_pin: None,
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
            inspector_stage: None,
            preview: None,
            schematic_focus: SchematicFocus::Full,
            cluster_stack: Default::default(),
            overlay_gen: 0,
            sta: None,
            spef: None,
            spice: None,
            show_rc_heatmap: false,
            congestion: None,
            show_congestion: false,
            activity_saif: None,
            activity_power: None,
            activity_vcd_cache: None,
            activity_mode: ActivityMode::Off,
            cts: None,
            show_cts_skew: false,
            vcd_gen: 0,
            smooth_camera: false,
            label_mode: LabelMode::Auto,
            cone: None,
            cone_options: ConeOptions::default(),
            cone_graphs: Default::default(),
            compare: None,
            vcd: None,
            sim_meta: SimMetadata::default(),
            compare_sim_meta: SimMetadata::default(),
            sandbox: None,
            sidecars: None,
            lab_guide: None,
            lab_missions_done: 0,
            lab_surface_arg: SurfaceArg::Auto,
            terminal_env: TerminalEnv::default(),
            needs_terminal_clear: false,
            search_cursor: None,
            search_gen: 0,
            search_sliced: false,
        }
    }

    /// A viewer on a built-in lab lesson, its surface resolved for the
    /// lesson's scene from `surface_arg`.
    pub fn from_lab_lesson(
        loaded: LoadedLesson,
        caps: TerminalCaps,
        surface_arg: SurfaceArg,
    ) -> Result<Self> {
        Self::from_lab_lesson_with_env(loaded, caps, TerminalEnv::default(), surface_arg)
    }

    /// [`Self::from_lab_lesson`] on the terminal `env` describes.
    pub fn from_lab_lesson_with_env(
        loaded: LoadedLesson,
        caps: TerminalCaps,
        env: TerminalEnv,
        surface_arg: SurfaceArg,
    ) -> Result<Self> {
        let prefers_color = loaded.lesson.prefers_color_surface;
        let surface = super::resolve_lab_surface(surface_arg, prefers_color, &caps, &env)?;
        let mut app = match loaded.payload {
            LessonPayload::Schematic(design) => Self::with_surface(design, caps, surface),
            LessonPayload::Layout { phys, rtl } => {
                Self::layout_with_surface(*phys, rtl, caps, surface)
            }
        };
        app.lab_guide = Some(&loaded.lesson.guide);
        app.lab_surface_arg = surface_arg;
        app.terminal_env = env;
        app.apply_options(loaded.options);
        let meta = crate::lab::lesson_sim_metadata(loaded.lesson.guide.id);
        app.set_compare_sim_metadata(meta.clone());
        app.set_sim_metadata(meta);
        if let Some((cts, audit)) = crate::lab::lesson_timing_audit(loaded.lesson.guide.id) {
            app.set_cts_report(cts);
            app.set_timing_audit(audit);
        }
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
            // The gate netlist's P&R run, played from its first frame.
            10 => {
                app.open_pnr(42, true);
                app.status =
                    "Mini P&R: Space play/pause  . step  [/] speed  t heatmap  r replay".into();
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
    /// area, camera gliding, sliced Search and export folder. A lesson
    /// that cannot open leaves the one shown as it is.
    pub(super) fn apply_loaded_lesson(&mut self, loaded: LoadedLesson) {
        let (caps, env, arg) = (self.caps.clone(), self.terminal_env, self.lab_surface_arg);
        let mut next = match Self::from_lab_lesson_with_env(loaded, caps, env, arg) {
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
        next.search_sliced = self.search_sliced;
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
        if let Some(deck) = opts.spice {
            self.set_spice(deck);
        }
    }

    /// Binds a loaded SPICE deck to the current RTL and optional Compare
    /// gate designs, its cut drawn on the schematics.
    pub(in crate::tui) fn set_spice(&mut self, deck: SpiceDeck) {
        self.spice = Some(SpiceState {
            deck,
            rtl_report: None,
            gate_report: None,
            show_cut: true,
        });
        self.analyze_spice();
        self.refresh_slot(LayerId::SPICE_CUT);
        self.refresh_focus(false);
    }

    /// The SPICE deck's cut reports for the designs and SPEF loaded now.
    pub(in crate::tui) fn analyze_spice(&mut self) {
        let Some(mut spice) = self.spice.take() else {
            return;
        };
        let (deck, spef) = (&spice.deck, self.spef.as_ref());
        spice.rtl_report =
            (self.design.as_ref()).map(|d| analyze_cut_with_spef(deck, d, self.top, spef, 0.15));
        spice.gate_report = (self.compare.as_ref())
            .map(|cmp| analyze_cut_with_spef(deck, &cmp.design, cmp.top, spef, 0.15));
        self.spice = Some(spice);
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
        // The VCD binds to the new design: its activity is counted again.
        self.activity_vcd_cache = None;
        self.bump_vcd_gen();
        if let Some(meta) = meta {
            self.sim_meta = meta;
        }
        // The old design and what was made from it go before the new one's
        // matches are built, so the two designs alone are held together.
        self.design = None;
        self.cone = None;
        self.cone_graphs = Default::default();
        if let Some(vcd) = &mut self.vcd {
            vcd.root_scopes = Default::default();
        }
        self.pnr = None;
        self.inspector_cache = None;
        self.left.scene = Scene::empty();
        self.right.scene = Scene::empty();
        if let Some(cmp) = &mut self.compare {
            cmp.selected_is_gate = false;
            cmp.cone = None;
            cmp.map = CompareMap::build(&design, top, &cmp.design, cmp.top);
        }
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
        self.selected_pin = None;
        if matches!(self.modal, Some(Modal::Search(_))) {
            self.modal = None;
            self.search_cursor = None;
        }
        self.path = HierarchyPath(found.clone().unwrap_or_default());
        // Cones and opened clusters name the old design's items; a Path or
        // SPICE focus is found again in the new one.
        self.cluster_stack = Default::default();
        if matches!(self.schematic_focus, SchematicFocus::Cone { .. }) {
            self.reset_focus();
        }
        self.analyze_spice();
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
        self.forget_parity();
        self.invalidate_timing_views();
        self.status = if found.is_some() {
            "Reloaded".to_string()
        } else {
            self.reset_history();
            self.fit();
            "Reloaded (path removed, returned to top)".to_string()
        };
    }
}

/// `title` as one file name component: characters outside `A-Za-z0-9_.-`
/// and leading dots become `_`, so Yosys names like `$paramod\foo/bar` stay
/// inside the export directory. Windows device names (`CON`, `aux.v`,
/// `COM1`) get a leading `_`, as Windows opens the device for them.
pub(in crate::tui) fn file_stem(title: &str) -> String {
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

/// Creates `{stem}.{ext}` in `dir`, or `{stem}_1.{ext}`, `{stem}_2.{ext}`, …
/// past the names taken, so a save never replaces a file (a `--vcd` among them).
pub(in crate::tui) fn create_unique(
    dir: &Path,
    stem: &str,
    ext: &str,
) -> io::Result<(PathBuf, File)> {
    let mut n = 0;
    loop {
        let name = match n {
            0 => format!("{stem}.{ext}"),
            _ => format!("{stem}_{n}.{ext}"),
        };
        let path = dir.join(name);
        match File::create_new(&path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => n += 1,
            created => return created.map(|file| (path, file)),
        }
    }
}

/// Writes a new file from [`create_unique`] through `write`; the status line
/// naming it, or why it failed.
pub(in crate::tui) fn save_unique(
    dir: &Path,
    stem: &str,
    ext: &str,
    write: impl FnOnce(&mut BufWriter<File>) -> io::Result<()>,
) -> String {
    let (path, file) = match create_unique(dir, stem, ext) {
        Ok(created) => created,
        Err(err) => {
            let path = dir.join(format!("{stem}.{ext}"));
            return format!("Export failed: {}: {err}", path.display());
        }
    };
    let mut out = BufWriter::new(file);
    match write(&mut out).and_then(|()| out.flush()) {
        Ok(()) => format!("Saved {}", path.display()),
        Err(err) => format!("Export failed: {}: {err}", path.display()),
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
        let c = &phys.cells[cell];
        let n = (0..c.ref_count())
            .filter_map(|i| levels(phys, c.ref_cell(i), memo))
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
