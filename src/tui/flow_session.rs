//! The live flow view: a LibreLane / OpenROAD run streams its stage
//! layouts into the Layout or Split view.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use anyhow::{Result, anyhow};
use smol_str::SmolStr;

use super::app::{App, ViewMode, ref_levels};
use crate::ir::{Design, DesignRef};
use crate::phys::flow::load_stage;
use crate::phys::{
    CrossProbeMap, FlowConfig, FlowEvent, FlowHandle, FlowRun, FlowSnapshot, FlowStage, FlowTool,
    LefLibrary, PdkPreset, PdkStack, PhysicalLayout, SharedLog,
};
use crate::render::{HalfBlockSurface, RenderSurface, TerminalCaps};
use crate::scene::Scene;

/// How often a running flow's log and stages are taken in.
pub(super) const FLOW_TICK_MS: u64 = 100;

/// One stage of a flow run. The stage on screen lends its layout to
/// [`LayoutState::phys`](super::LayoutState::phys), so no layout is ever copied, and at most one other stage
/// keeps its layout: the others read theirs again when shown.
pub struct FlowStageEntry {
    pub stage: FlowStage,
    pub path: PathBuf,
    pub layout: Option<PhysicalLayout>,
    /// Outputs of this stage received so far, to tell a read of an older one.
    version: u64,
}

/// A stage asked for by `[` / `]`: shown once read, if it is still the
/// latest ask (`ask`) and still the same output (`path`, `version`).
#[derive(Clone, PartialEq)]
struct Request {
    stage: FlowStage,
    path: PathBuf,
    version: u64,
    ask: u64,
}

/// The one stage read under way.
struct Reading {
    request: Request,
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
    /// The stage asked for last, until it shows or fails.
    wanted: Option<Request>,
    /// One read at a time; a newer ask waits in `wanted` until it ends.
    reading: Option<Reading>,
    /// Counts the moves of `[` / `]`, so a read asked for before the last
    /// one is told apart.
    asks: u64,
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

    /// Whether the run or a stage read is still under way.
    pub(super) fn busy(&self) -> bool {
        self.running || self.reading.is_some()
    }

    /// Reads the stage asked for last on a thread, unless a read is under way.
    fn start_read(&mut self) {
        let (None, Some(request)) = (&self.reading, &self.wanted) else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        let (lef, pdk, stack) = (self.lef.clone(), self.pdk, self.layer_stack.clone());
        let path = request.path.clone();
        thread::spawn(move || {
            let _ = tx.send(load_stage(&path, lef.as_deref(), pdk, stack.as_ref()));
        });
        let request = request.clone();
        self.reading = Some(Reading { request, rx });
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
            wanted: None,
            reading: None,
            asks: 0,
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
    pub(super) fn receive_flow(&mut self) -> bool {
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
    /// stage on screen stays and the status line says why. A read asked for
    /// before the last ask is dropped, and that ask read next.
    fn receive_reload(&mut self) -> bool {
        let Some(flow) = &mut self.flow else {
            return false;
        };
        let Some(reading) = &flow.reading else {
            return false;
        };
        let read = match reading.rx.try_recv() {
            Ok(read) => read,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err(anyhow!("the read stopped")),
        };
        let reload = flow.reading.take().expect("a read is under way").request;
        if flow.wanted.as_ref() != Some(&reload) {
            drop(read);
            flow.start_read();
            return false;
        }
        flow.wanted = None;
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
        let shown = self.layout.phys.is_some();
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
        if self.layout.phys.is_none() {
            return;
        }
        let from = flow
            .wanted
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
        if flow.wanted.as_ref().is_some_and(|r| r.stage == entry.stage) {
            return;
        }
        // Any move, to a layout at hand too, outdates the asks before it.
        flow.asks += 1;
        flow.wanted = None;
        if index == flow.cursor || entry.layout.is_some() {
            flow.follow = index == flow.stages.len() - 1;
            if index != flow.cursor {
                self.show_stage(index);
            }
            return;
        }
        self.status = format!("Loading {}", entry.path.display());
        flow.wanted = Some(Request {
            stage: entry.stage,
            path: entry.path.clone(),
            version: entry.version,
            ask: flow.asks,
        });
        flow.start_read();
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
        if let Some(old) = &self.layout.phys {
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
            .layout
            .phys
            .as_ref()
            .and_then(|p| p.layers.get(self.layout.layer_cursor))
            .map(|l| l.name.clone());
        self.layout.layer_cursor = cursor_layer
            .and_then(|name| layout.layers.iter().position(|l| l.name == name))
            .unwrap_or_else(|| {
                self.layout
                    .layer_cursor
                    .min(layout.layers.len().saturating_sub(1))
            });
        let carried = carry_selection(self.selected, self.layout.phys.as_ref(), &layout);
        if carried != self.selected {
            self.selected_pin = None;
        }
        self.selected = carried;
        // A cut line over another chip means nothing on this one.
        self.close_cross_section();
        self.layout.xprobe = self
            .design
            .as_ref()
            .map(|d| CrossProbeMap::build(d, self.top, &layout));
        self.layout.overview = None;
        self.layout.overview_gen = self.fresh_gen();
        self.layout.phys_levels = ref_levels(&layout);
        self.layout.max_depth = self
            .layout
            .max_depth
            .filter(|&d| d < self.layout.phys_levels);
        let old = self.layout.phys.replace(layout);
        self.forget_parity();
        if self.layout_shown() {
            // The old layout's scene buffers fit it, not this one.
            let right = self.view_mode == ViewMode::Split;
            self.pane_mut(right).scene = Scene::empty();
            if old.is_none() {
                self.fit_pane(right);
            }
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
            unique(new.iter_components().filter(|c| &c.inst_name == name))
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
    use std::sync::mpsc::Sender;
    use std::time::{Duration, Instant};

    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use super::*;

    /// A run fed by hand with four stages of one DEF: the route on screen,
    /// CTS kept off screen.
    fn fed() -> (App, Sender<FlowEvent>) {
        let def = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/layout/alu_sky130.def");
        let (tx, events) = mpsc::channel();
        let run = FlowRun {
            tool: FlowTool::OpenRoad,
            run_dir: def.parent().unwrap().to_path_buf(),
            log: SharedLog::default(),
            events,
            handle: FlowHandle::idle(),
            lef: None,
            pdk: PdkPreset::Sky130,
            layer_stack: None,
        };
        let surface = Box::<HalfBlockSurface>::default();
        let mut app = App::flow_with_surface(run, None, TerminalCaps::default(), surface);
        for stage in [
            FlowStage::Floorplan,
            FlowStage::Place,
            FlowStage::Cts,
            FlowStage::Route,
        ] {
            let layout = load_stage(&def, None, PdkPreset::Sky130, None).unwrap();
            let path = def.clone();
            tx.send(FlowEvent::Stage(FlowSnapshot {
                stage,
                path,
                layout,
            }))
            .unwrap();
        }
        app.receive_flow();
        (app, tx)
    }

    fn press(app: &mut App, c: char) {
        app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }

    /// Takes reads in until none is under way.
    fn settle(app: &mut App) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while app.flow().unwrap().reading.is_some() {
            assert!(Instant::now() < deadline, "the read never ended");
            app.receive_flow();
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn asked(app: &App) -> (Option<FlowStage>, Option<FlowStage>) {
        let flow = app.flow().unwrap();
        let reading = flow.reading.as_ref().map(|r| r.request.stage);
        (reading, flow.wanted.as_ref().map(|r| r.stage))
    }

    #[test]
    fn one_stage_is_read_at_a_time_and_only_the_last_ask_shows() {
        use FlowStage::*;
        let (mut app, _run) = fed();
        assert_eq!(app.flow().unwrap().cursor, 3);

        // [ to CTS at once; [ [ ask for Place, then Floorplan while Place is read.
        press(&mut app, '[');
        assert_eq!(app.flow().unwrap().cursor, 2);
        press(&mut app, '[');
        press(&mut app, '[');
        assert_eq!(asked(&app), (Some(Place), Some(Floorplan)));
        settle(&mut app);
        let flow = app.flow().unwrap();
        assert_eq!((flow.cursor, flow.stages[1].layout.is_some()), (0, false));
        assert_eq!(asked(&app), (None, None));

        // ] asks for Place; ] again reaches CTS, kept, at once: Place's read
        // is then an older ask and never shows.
        press(&mut app, ']');
        assert_eq!(asked(&app), (Some(Place), Some(Place)));
        press(&mut app, ']');
        assert_eq!(app.flow().unwrap().cursor, 2);
        assert_eq!(asked(&app), (Some(Place), None));
        settle(&mut app);
        let flow = app.flow().unwrap();
        assert_eq!(flow.cursor, 2);
        assert!(flow.stages[1].layout.is_none());
    }

    #[test]
    fn another_stage_forgets_the_parity_and_the_pin_of_a_selection_it_lacks() {
        let (mut app, _run) = fed();
        let rpt = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/synopsys/alu_timing.rpt");
        let timing = crate::sta::load_timing(&rpt).unwrap();
        app.set_sta(crate::sta::StaBundle {
            timing: Some(timing),
            ..Default::default()
        });
        let checked = |app: &mut App| app.sta.as_mut().unwrap().parity_errors.fill(Some(0));
        let cell = app
            .layout
            .phys
            .as_ref()
            .unwrap()
            .iter_components()
            .next()
            .unwrap()
            .id;

        // The same cell on the next stage keeps its pin.
        checked(&mut app);
        app.selected = Some(DesignRef::PhysicalCell(cell));
        app.selected_pin = Some(("A".into(), false));
        press(&mut app, '[');
        assert_eq!(app.flow().unwrap().cursor, 2);
        assert_eq!(app.sta.as_ref().unwrap().parity_errors, [None; 3]);
        assert_eq!(app.selected_pin, Some(("A".into(), false)));

        // A cell it lacks goes, and its pin with it.
        checked(&mut app);
        app.selected = Some(DesignRef::PhysicalCell(u32::MAX));
        press(&mut app, ']');
        settle(&mut app);
        assert_eq!(app.flow().unwrap().cursor, 3);
        assert_eq!(app.sta.as_ref().unwrap().parity_errors, [None; 3]);
        assert_eq!((app.selected, app.selected_pin.clone()), (None, None));
    }
}
