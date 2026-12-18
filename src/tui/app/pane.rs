use super::*;

/// Time constant of a gliding camera's approach to its target, in seconds.
const CAMERA_TAU_SECS: f64 = 0.055;
/// A glide ends on its target within this many cells of offset and this
/// relative zoom.
const SETTLE_CELLS: f64 = 0.02;
const SETTLE_ZOOM_REL: f64 = 0.001;

/// One canvas: the main pane, or the right pane of the Split view.
pub struct PaneState {
    pub scene: Scene,
    /// Where the pane looks; a smooth camera glides `display_camera` to it.
    pub camera: Camera,
    /// Where the pane is drawn, read through [`App::render_camera`].
    display_camera: Camera,
    pub(in crate::tui) surface: Box<dyn RenderSurface>,
    /// Canvas area of the last frame, used for fitting, zooming and mouse hits.
    pub(in crate::tui) canvas: Rect,
    /// Takes a value never used before whenever `scene` changes, so the
    /// graphics surfaces and the minimap draw it again.
    pub(in crate::tui) scene_gen: u64,
    /// Fitted on a canvas with room and something to show.
    pub(super) fitted: bool,
    pub(super) history: CameraHistory,
    /// Cluster cards: no overlays, no export.
    pub(super) is_summary: bool,
    /// A sub-schematic: timing flightlines break at stages it leaves out.
    pub(super) is_compact: bool,
    pub(super) focus_meta: Option<FocusMeta>,
}

/// `z` / `Z` steps of one pane as view centres and zooms, so they survive
/// a resize.
#[derive(Debug, Default)]
pub(super) struct CameraHistory {
    pub(super) undo: Vec<(Point, f64)>,
    pub(super) redo: Vec<(Point, f64)>,
    /// The last step was a pan, which a further pan extends.
    pub(super) panning: bool,
    /// Canvas size of the last frame with room; the camera's centre refers to it.
    pub(super) size: (f64, f64),
}

impl App {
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
    pub(super) fn snap_displays(&mut self) {
        self.left.snap_display();
        self.right.snap_display();
    }
}

impl PaneState {
    pub(super) fn new(surface: Box<dyn RenderSurface>, scene_gen: u64) -> Self {
        Self {
            scene: Scene::new(ModuleId(0), ""),
            camera: Camera::default(),
            display_camera: Camera::default(),
            surface,
            canvas: Rect::default(),
            scene_gen,
            fitted: false,
            history: CameraHistory::default(),
            is_summary: false,
            is_compact: false,
            focus_meta: None,
        }
    }

    pub(in crate::tui) fn canvas_size(&self) -> (f64, f64) {
        (f64::from(self.canvas.width), f64::from(self.canvas.height))
    }

    /// The world point at the centre of the pane, and its zoom.
    pub(in crate::tui) fn view(&self) -> (Point, f64) {
        let (w, h) = self.history.size;
        (
            self.camera.screen_to_world(w / 2.0, h / 2.0),
            self.camera.zoom,
        )
    }

    /// Draws the pane at its camera, ending a glide.
    pub(in crate::tui) fn snap_display(&mut self) {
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
    pub(super) fn place(&mut self, (c, zoom): (Point, f64)) {
        let (w, h) = self.history.size;
        let camera = &mut self.camera;
        camera.zoom = zoom;
        camera.offset_x = c.x - w / 2.0 / zoom;
        camera.offset_y = c.y - h / 2.0 / zoom;
    }

    /// Keeps the view for `z` before it changes. A run of pans is one
    /// step, and a new step drops the ones `z` went back over.
    pub(in crate::tui) fn record(&mut self, pan: bool) {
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
    pub(in crate::tui) fn step_history(&mut self, back: bool) -> bool {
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
