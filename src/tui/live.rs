//! Live views: the mini P&R engine runs on a background thread for the
//! module on screen while [`App`] plays its frames back, and a LibreLane /
//! OpenROAD flow run streams its stage layouts in.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::Duration;

use anyhow::{Result, anyhow};
use crossterm::event::KeyCode;
use smol_str::SmolStr;

use super::app::{App, ref_levels};
use crate::ir::{Design, DesignRef, ModuleId};
use crate::phys::flow::load_stage;
use crate::phys::{
    CrossProbeMap, FlowConfig, FlowEvent, FlowHandle, FlowRun, FlowSnapshot, FlowStage, FlowTool,
    LefLibrary, PdkPreset, PdkStack, PhysicalLayout, SharedLog,
};
use crate::pnr::{self, Floorplan, PnrConfig, PnrFrame, PnrNetlist};
use crate::render::{HalfBlockSurface, RenderSurface, TerminalCaps};

/// Playback interval per frame in ms, slowest first; `[` and `]` step through it.
pub const SPEEDS_MS: [u64; 5] = [250, 120, 60, 30, 15];
const DEFAULT_SPEED: usize = 2;
/// How often a run that is still sending frames is checked when not playing.
const RECEIVE_MS: u64 = 33;
/// How often a running flow's log and stages are taken in.
const FLOW_TICK_MS: u64 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    Schematic,
    Pnr,
    /// A GDSII/DEF layout.
    Layout,
    /// Schematic on the left; the layout, or the P&R run without one, on the right.
    Split,
}

/// One P&R run of one module: the frames received so far and the playback
/// position in them.
pub struct PnrSession {
    pub netlist: PnrNetlist,
    pub floorplan: Floorplan,
    pub seed: u64,
    pub frames: Vec<PnrFrame>,
    pub cursor: usize,
    pub playing: bool,
    /// Index into [`SPEEDS_MS`].
    pub speed: usize,
    /// Shows each frame as it arrives (opened without `--animate`) until
    /// playback is controlled by hand.
    follow: bool,
    /// `None` once the run has sent its last frame.
    rx: Option<Receiver<PnrFrame>>,
    /// Set on drop, which stops the run's thread.
    cancel: Arc<AtomicBool>,
}

impl Drop for PnrSession {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl PnrSession {
    /// Prepares the netlist and floorplan here, runs placement and routing on
    /// a thread, and waits for the initial placement only.
    pub(super) fn start(design: &Design, module_id: ModuleId, seed: u64, animate: bool) -> Self {
        let cfg = PnrConfig {
            seed,
            ..PnrConfig::default()
        };
        let (netlist, floorplan) = pnr::prepare(design, module_id, cfg);
        let (tx, rx) = mpsc::channel();
        let (nl, fp) = (netlist.clone(), floorplan.clone());
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancel);
        thread::spawn(move || {
            pnr::run_steps_cancelable(&nl, &fp, cfg, &stop, |f| {
                let _ = tx.send(f);
            });
        });
        let first = rx.recv().expect("P&R sends its initial placement");
        Self {
            netlist,
            floorplan,
            seed,
            frames: vec![first],
            cursor: 0,
            playing: animate,
            speed: DEFAULT_SPEED,
            follow: !animate,
            rx: Some(rx),
            cancel,
        }
    }

    pub fn frame(&self) -> &PnrFrame {
        &self.frames[self.cursor]
    }

    /// Whether the run is still sending frames.
    pub fn streaming(&self) -> bool {
        self.rx.is_some()
    }

    fn receive(&mut self) {
        let Some(rx) = &self.rx else { return };
        loop {
            match rx.try_recv() {
                Ok(frame) => self.frames.push(frame),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => break,
            }
        }
        self.rx = None;
    }
}

impl App {
    /// A viewer opened on the P&R view of the top module, as `sililand pnr`.
    pub fn new_pnr(design: Design, seed: u64, animate: bool) -> Self {
        let mut app = Self::new(design);
        app.open_pnr(seed, animate);
        app
    }

    /// Switches to the P&R view, running every module opened from now on with
    /// `seed`; `animate` plays each run from its first frame, otherwise the
    /// newest frame is shown.
    pub fn open_pnr(&mut self, seed: u64, animate: bool) {
        self.pnr_seed = seed;
        self.pnr_animate = animate;
        self.pnr = None;
        self.set_view(ViewMode::Pnr);
    }

    pub fn view_mode(&self) -> ViewMode {
        self.view_mode
    }

    pub fn pnr(&self) -> Option<&PnrSession> {
        self.pnr.as_ref()
    }

    pub fn pnr_cursor(&self) -> Option<usize> {
        self.pnr.as_ref().map(|s| s.cursor)
    }

    /// Whether the event loop should wake without input: a flow runs or reads
    /// a stage back, or the P&R view is receiving or playing frames.
    pub fn needs_tick(&self) -> bool {
        self.flow
            .as_ref()
            .is_some_and(|f| f.running || f.reload.is_some())
            || (self.pnr_shown()
                && self
                    .pnr
                    .as_ref()
                    .is_some_and(|s| s.playing || s.streaming()))
    }

    /// Time between [`App::tick`] calls: the playback speed while playing.
    pub fn tick_interval(&self) -> Duration {
        match &self.pnr {
            Some(s) if s.playing => Duration::from_millis(SPEEDS_MS[s.speed]),
            _ if self.flow.is_some() => Duration::from_millis(FLOW_TICK_MS),
            _ => Duration::from_millis(RECEIVE_MS),
        }
    }

    /// Takes the frames received so far and shows the next one while playing,
    /// or the newest while following the run; returns whether anything on
    /// screen changed.
    pub fn tick(&mut self) -> bool {
        let flow = self.receive_flow();
        if !self.pnr_shown() {
            return flow;
        }
        let Some(s) = &mut self.pnr else { return flow };
        let (frames, playing) = (s.frames.len(), s.playing);
        s.receive();
        let last = s.frames.len() - 1;
        let cursor = if s.playing {
            (s.cursor + 1).min(last)
        } else if s.follow {
            last
        } else {
            s.cursor
        };
        if s.playing && cursor == last && !s.streaming() {
            s.playing = false;
        }
        // The HUD shows the frame count and whether playback runs.
        let changed = flow || s.frames.len() != frames || s.playing != playing;
        if cursor != s.cursor {
            s.cursor = cursor;
            self.show_frame();
            return true;
        }
        changed
    }

    /// Blocks until the P&R run has sent its last frame, showing it when
    /// following the run, so tests can drive playback frame by frame.
    pub fn wait_pnr(&mut self) {
        let Some(s) = &mut self.pnr else { return };
        if let Some(rx) = s.rx.take() {
            s.frames.extend(rx);
        }
        if s.follow {
            s.cursor = s.frames.len() - 1;
            self.show_frame();
        }
    }

    /// Space, `.`, `[`, `]` and `r` in the P&R view; `false` when it is not shown.
    pub(super) fn playback_key(&mut self, code: KeyCode) -> bool {
        if !self.pnr_shown() {
            return false;
        }
        let Some(s) = &mut self.pnr else { return false };
        let (last, cursor) = (s.frames.len() - 1, s.cursor);
        match code {
            KeyCode::Char(' ') if s.cursor == last && !s.streaming() => {
                s.cursor = 0;
                s.playing = true;
            }
            KeyCode::Char(' ') => s.playing = !s.playing,
            KeyCode::Char('.') => {
                s.playing = false;
                s.cursor = (s.cursor + 1).min(last);
            }
            KeyCode::Char('[') => s.speed = s.speed.saturating_sub(1),
            KeyCode::Char(']') => s.speed = (s.speed + 1).min(SPEEDS_MS.len() - 1),
            KeyCode::Char('r') => {
                s.cursor = 0;
                s.playing = last > 0 || s.streaming();
            }
            _ => return false,
        }
        if code != KeyCode::Char('[') && code != KeyCode::Char(']') {
            s.follow = false;
        }
        if s.cursor != cursor {
            self.show_frame();
        }
        true
    }

    /// Whether a pane shows the P&R run: the P&R view, or Split without a
    /// layout or flow run.
    pub(super) fn pnr_shown(&self) -> bool {
        self.view_mode == ViewMode::Pnr
            || (self.view_mode == ViewMode::Split && self.phys.is_none() && self.flow.is_none())
    }

    /// Draws the frame at the playback cursor with the P&R layer visibility
    /// into its pane, keeping the camera.
    pub(super) fn show_frame(&mut self) {
        let s = self.pnr.as_ref().expect("the P&R view has a run");
        let mut scene = pnr::frame_to_scene(&s.netlist, &s.floorplan, s.frame());
        for (layer, &visible) in scene.layers.iter_mut().zip(&self.pnr_layers) {
            layer.visible = visible;
        }
        self.put_scene(self.view_mode == ViewMode::Split, scene);
    }
}

/// One stage of a flow run. The stage on screen lends its layout to
/// [`App::phys`], so no layout is ever copied, and at most one other stage
/// keeps its layout: the others read theirs again when shown.
pub struct FlowStageEntry {
    pub stage: FlowStage,
    pub path: PathBuf,
    pub layout: Option<PhysicalLayout>,
    /// Outputs of this stage received so far, to tell a read of an older one.
    version: u64,
}

/// A stage being read again for `[` / `]`: shown once read, if it is still
/// the latest stage asked for and still the same output.
struct Reload {
    stage: FlowStage,
    path: PathBuf,
    version: u64,
    rx: Receiver<Result<PhysicalLayout>>,
}

/// A LibreLane / OpenROAD run streaming its stages into the Layout or Split view.
pub struct FlowSession {
    pub tool: FlowTool,
    pub run_dir: PathBuf,
    /// The newest output of each stage so far, in stage order.
    pub stages: Vec<FlowStageEntry>,
    /// The stage on screen, once one has arrived.
    pub cursor: usize,
    /// Moves to each new stage as it arrives, until `[` steps back.
    pub follow: bool,
    pub running: bool,
    pub error: Option<String>,
    pub log: SharedLog,
    /// `log_gen` of the log as last taken in, to tell when lines arrived.
    log_seen: u64,
    rx: Receiver<FlowEvent>,
    _handle: FlowHandle,
    /// Visibility and opacity by layer name, carried from stage to stage.
    layer_prefs: HashMap<SmolStr, (bool, u8)>,
    /// How stage outputs are read, for reading one again.
    lef: Option<Arc<LefLibrary>>,
    pdk: PdkPreset,
    layer_stack: Option<PdkStack>,
    reload: Option<Reload>,
}

impl FlowSession {
    fn index(&self, stage: FlowStage) -> usize {
        self.stages
            .binary_search_by_key(&stage, |e| e.stage)
            .expect("stages stay once they arrive")
    }

    /// Drops the layout kept off screen, before another takes its place.
    fn evict(&mut self) {
        for entry in &mut self.stages {
            entry.layout = None;
        }
    }
}

impl App {
    /// Starts the run in `config` and shows it in the Layout view, or in the
    /// Split view beside `rtl`.
    pub fn new_flow(config: FlowConfig, rtl: Option<Design>) -> Result<Self> {
        let run = FlowRun::start(config)?;
        Ok(Self::flow_with_surface(
            run,
            rtl,
            TerminalCaps::from_env(),
            Box::<HalfBlockSurface>::default(),
        ))
    }

    pub fn flow_with_surface(
        run: FlowRun,
        rtl: Option<Design>,
        caps: TerminalCaps,
        surface: Box<dyn RenderSurface>,
    ) -> Self {
        let mut app = match rtl {
            Some(design) => Self::with_surface(design, caps, surface),
            None => Self::blank(caps, surface),
        };
        app.flow = Some(FlowSession {
            tool: run.tool,
            run_dir: run.run_dir,
            stages: Vec::new(),
            cursor: 0,
            follow: true,
            running: true,
            error: None,
            log: run.log,
            log_seen: 0,
            rx: run.events,
            _handle: run.handle,
            layer_prefs: HashMap::new(),
            lef: run.lef,
            pdk: run.pdk,
            layer_stack: run.layer_stack,
            reload: None,
        });
        let mode = if app.design.is_some() {
            ViewMode::Split
        } else {
            ViewMode::Layout
        };
        app.set_view(mode);
        app
    }

    pub fn flow(&self) -> Option<&FlowSession> {
        self.flow.as_ref()
    }

    /// Takes the stages, log lines and the end of the run sent since the last
    /// tick, and a stage read again; returns whether there were any.
    fn receive_flow(&mut self) -> bool {
        let Some(flow) = &mut self.flow else {
            return false;
        };
        let log_gen = flow.log.lock().map_or(flow.log_seen, |log| log.log_gen);
        let mut changed = std::mem::replace(&mut flow.log_seen, log_gen) != log_gen;
        // One at a time: each stage is filed before the next is taken.
        loop {
            let flow = self.flow.as_mut().expect("a flow is running");
            let event = match flow.rx.try_recv() {
                Ok(event) => event,
                Err(TryRecvError::Empty) => break,
                // A run says how it ended before it hangs up.
                Err(TryRecvError::Disconnected) => {
                    if flow.running {
                        flow.running = false;
                        let exe = flow.tool.exe();
                        flow.error = Some(format!("{exe}: the run stopped without an outcome"));
                        changed = true;
                    }
                    break;
                }
            };
            changed = true;
            match event {
                FlowEvent::Stage(snapshot) => self.add_stage(snapshot),
                FlowEvent::Done => flow.running = false,
                FlowEvent::Failed(err) => {
                    flow.running = false;
                    flow.error = Some(err);
                }
            }
        }
        self.receive_reload() || changed
    }

    /// Shows the stage read again once it is read, if it is still the one
    /// asked for last and its output has not changed since; on failure, the
    /// stage on screen stays and the status line says why.
    fn receive_reload(&mut self) -> bool {
        let Some(flow) = &mut self.flow else {
            return false;
        };
        let Some(reload) = &flow.reload else {
            return false;
        };
        let read = match reload.rx.try_recv() {
            Ok(read) => read,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err(anyhow!("the read stopped")),
        };
        let reload = flow.reload.take().expect("a read is waiting");
        let index = flow.index(reload.stage);
        let entry = &flow.stages[index];
        let current = (&entry.path, entry.version) == (&reload.path, reload.version);
        match read {
            Ok(layout) if current => {
                flow.evict();
                flow.stages[index].layout = Some(layout);
                flow.follow = index == flow.stages.len() - 1;
                self.status.clear();
                self.show_stage(index);
            }
            // A newer output of the stage arrived meanwhile.
            Ok(_) => self.goto_stage(index),
            Err(err) => {
                self.status = format!("{} did not load: {err:#}", reload.path.display());
            }
        }
        true
    }

    /// Files a stage output: a newer output of the stage on screen replaces
    /// it there, and while following the run the newest stage goes on screen.
    fn add_stage(&mut self, snapshot: FlowSnapshot) {
        let FlowSnapshot {
            stage,
            path,
            layout,
        } = snapshot;
        let shown = self.phys.is_some();
        let flow = self.flow.as_mut().expect("stages arrive for a flow");
        let i = match flow.stages.binary_search_by_key(&stage, |e| e.stage) {
            Ok(i) => {
                let entry = &mut flow.stages[i];
                entry.path = path;
                entry.version += 1;
                if shown && i == flow.cursor {
                    self.put_layout(layout);
                    return;
                }
                i
            }
            Err(i) => {
                let entry = FlowStageEntry {
                    stage,
                    path,
                    layout: None,
                    version: 0,
                };
                flow.stages.insert(i, entry);
                if shown && i <= flow.cursor {
                    flow.cursor += 1;
                }
                i
            }
        };
        // The newest output takes the one place off screen.
        flow.evict();
        flow.stages[i].layout = Some(layout);
        let last = flow.stages.len() - 1;
        if !shown || (flow.follow && flow.cursor != last) {
            self.show_stage(last);
        }
    }

    /// `[` / `]` on a flow's layout: the previous or next stage, counted from
    /// the one still being read, if any. Stepping back stays put as stages
    /// arrive; the last stage follows the run again.
    pub(super) fn step_stage(&mut self, forward: bool) {
        let Some(flow) = &self.flow else { return };
        if self.phys.is_none() {
            return;
        }
        let from = flow
            .reload
            .as_ref()
            .map_or(flow.cursor, |r| flow.index(r.stage));
        let last = flow.stages.len() - 1;
        let index = if forward {
            (from + 1).min(last)
        } else {
            from.saturating_sub(1)
        };
        self.goto_stage(index);
    }

    /// Shows stage `index` at once when its layout is at hand; otherwise
    /// reads its output on a thread and shows it once read, the stage on
    /// screen, its cursor and following the run staying until then.
    fn goto_stage(&mut self, index: usize) {
        let flow = self.flow.as_mut().expect("stages belong to a flow");
        let entry = &flow.stages[index];
        if flow.reload.as_ref().is_some_and(|r| r.stage == entry.stage) {
            return;
        }
        flow.reload = None;
        if index == flow.cursor || entry.layout.is_some() {
            flow.follow = index == flow.stages.len() - 1;
            if index != flow.cursor {
                self.show_stage(index);
            }
            return;
        }
        let (tx, rx) = mpsc::channel();
        let path = entry.path.clone();
        let (lef, pdk, stack) = (flow.lef.clone(), flow.pdk, flow.layer_stack.clone());
        let read = path.clone();
        thread::spawn(move || {
            let _ = tx.send(load_stage(&read, lef.as_deref(), pdk, stack.as_ref()));
        });
        self.status = format!("Loading {}", path.display());
        flow.reload = Some(Reload {
            stage: entry.stage,
            path,
            version: entry.version,
            rx,
        });
    }

    /// Swaps the layout of stage `index` with the one on screen, which then
    /// is the one kept off screen.
    fn show_stage(&mut self, index: usize) {
        let flow = self.flow.as_mut().expect("stages belong to a flow");
        let layout = flow.stages[index]
            .layout
            .take()
            .expect("a stage off screen keeps its layout");
        let previous = std::mem::replace(&mut flow.cursor, index);
        if let Some(old) = self.put_layout(layout) {
            let flow = self.flow.as_mut().expect("stages belong to a flow");
            flow.stages[previous].layout = Some(old);
        }
    }

    /// Puts `layout` on screen in place of the current one. Layer visibility
    /// and opacity carry over by name, the cameras stay (the first layout is
    /// fitted), and a physical selection moves to the same name or clears.
    /// Returns the layout it replaced.
    fn put_layout(&mut self, mut layout: PhysicalLayout) -> Option<PhysicalLayout> {
        let flow = self.flow.as_mut().expect("flow stages");
        if let Some(old) = &self.phys {
            let prefs = old
                .layers
                .iter()
                .map(|l| (l.name.clone(), (l.visible, l.opacity)));
            flow.layer_prefs.extend(prefs);
        }
        for l in &mut layout.layers {
            if let Some(&(visible, opacity)) = flow.layer_prefs.get(&l.name) {
                (l.visible, l.opacity) = (visible, opacity);
            }
        }
        let cursor_layer = self
            .phys
            .as_ref()
            .and_then(|p| p.layers.get(self.layer_cursor))
            .map(|l| l.name.clone());
        self.layer_cursor = cursor_layer
            .and_then(|name| layout.layers.iter().position(|l| l.name == name))
            .unwrap_or_else(|| self.layer_cursor.min(layout.layers.len().saturating_sub(1)));
        self.selected = carry_selection(self.selected, self.phys.as_ref(), &layout);
        self.xprobe = self
            .design
            .as_ref()
            .map(|d| CrossProbeMap::build(d, self.top, &layout));
        self.overview = Some(layout.overview_scene());
        self.overview_gen = self.fresh_gen();
        self.phys_levels = ref_levels(&layout);
        self.max_depth = self.max_depth.filter(|&d| d < self.phys_levels);
        let old = self.phys.replace(layout);
        if old.is_none() && self.layout_shown() {
            self.fit_pane(self.view_mode == ViewMode::Split);
        }
        self.requery();
        old
    }
}

/// The selection on the next layout: RTL references stay, a physical cell or
/// net moves to the one of the same name there, or clears.
fn carry_selection(
    selected: Option<DesignRef>,
    old: Option<&PhysicalLayout>,
    new: &PhysicalLayout,
) -> Option<DesignRef> {
    fn unique<T>(mut hits: impl Iterator<Item = T>) -> Option<T> {
        match (hits.next(), hits.next()) {
            (Some(hit), None) => Some(hit),
            _ => None,
        }
    }
    match selected? {
        DesignRef::PhysicalCell(id) => {
            let name = &old?.component(id)?.inst_name;
            unique(new.components.iter().filter(|c| &c.inst_name == name))
                .map(|c| DesignRef::PhysicalCell(c.id))
        }
        DesignRef::PhysicalNet(id) => {
            let name = &old?.net(id)?.net_name;
            unique(new.nets.iter().filter(|n| &n.net_name == name))
                .map(|n| DesignRef::PhysicalNet(n.id))
        }
        rtl => Some(rtl),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Instant;

    use super::*;
    use crate::pnr::PnrStage;

    #[test]
    fn dropping_a_session_stops_its_run_before_done() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/yosys/01_alu_gates.json");
        let design = crate::yosys::parse_yosys_json(&path, None).unwrap();
        let mut session = PnrSession::start(&design, design.primary_top().unwrap(), 42, false);
        let rx = session.rx.take().expect("the run is sending frames");
        let dropped = Instant::now();
        drop(session);
        // The thread drops its sender when the run returns.
        let frames: Vec<PnrFrame> = rx.iter().collect();
        assert!(dropped.elapsed() < Duration::from_secs(2));
        assert!(frames.iter().all(|f| f.stage != PnrStage::Done));
    }
}
