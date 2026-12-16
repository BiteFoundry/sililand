//! The live P&R view: the mini P&R engine runs on a background thread for
//! the module on screen while [`App`] plays its frames back.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::Duration;

use crossterm::event::KeyCode;

use super::app::{App, ViewMode};
use super::flow_session::{FLOW_TICK_MS, FlowSession};
use super::waveform::VCD_PLAY_MS;
use crate::ir::{Design, ModuleId};
use crate::lab::MissionGoal;
use crate::pnr::{self, Floorplan, PnrConfig, PnrFrame, PnrNetlist};
use crate::scene::Scene;

/// Why the P&R view does not place `module_id`: more than
/// [`MAX_PNR_CELLS`] cells, counted before anything is prepared.
pub(super) fn pnr_refusal(design: &Design, module_id: ModuleId) -> Option<String> {
    let m = design.module(module_id);
    let cells = m.instances.len() + m.assigns.len();
    (cells > MAX_PNR_CELLS)
        .then(|| format!("P&R: {} has {cells} cells, over {MAX_PNR_CELLS}", m.name))
}

/// Playback interval per frame in ms, slowest first; `[` and `]` step through it.
pub const SPEEDS_MS: [u64; 5] = [250, 120, 60, 30, 15];
const DEFAULT_SPEED: usize = 2;
/// How often a run that is still sending frames is checked when not playing.
const RECEIVE_MS: u64 = 33;
/// The most cells (instances and assigns) of a module the P&R view places.
const MAX_PNR_CELLS: usize = 50_000;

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
        if let Some(why) = (self.design.as_ref()).and_then(|d| pnr_refusal(d, self.module_id())) {
            self.status = why;
            return;
        }
        self.pnr_seed = seed;
        self.pnr_animate = animate;
        self.pnr = None;
        self.set_view(ViewMode::Pnr);
    }

    pub fn pnr(&self) -> Option<&PnrSession> {
        self.pnr.as_ref()
    }

    pub fn pnr_cursor(&self) -> Option<usize> {
        self.pnr.as_ref().map(|s| s.cursor)
    }

    /// Whether the event loop should wake without input: a flow, the P&R
    /// view or VCD playback has work.
    pub fn needs_tick(&self) -> bool {
        self.needs_pnr_flow_tick() || self.vcd_playing()
    }

    /// Time between [`App::tick`] calls: the sooner of the P&R/Flow and VCD
    /// intervals of those running.
    pub fn tick_interval(&self) -> Duration {
        let vcd = Duration::from_millis(VCD_PLAY_MS);
        match (self.needs_pnr_flow_tick(), self.vcd_playing()) {
            (true, true) => self.pnr_flow_tick_interval().min(vcd),
            (false, true) => vcd,
            _ => self.pnr_flow_tick_interval(),
        }
    }

    /// Steps the P&R/Flow view and VCD playback; whether anything on screen
    /// changed.
    pub fn tick(&mut self) -> bool {
        let pnr = self.tick_pnr_flow();
        let vcd = self.tick_vcd();
        pnr | vcd
    }

    /// Whether a flow runs or reads a stage back, or the P&R view is
    /// receiving or playing frames.
    pub fn needs_pnr_flow_tick(&self) -> bool {
        self.flow.as_ref().is_some_and(FlowSession::busy)
            || (self.pnr_shown()
                && self
                    .pnr
                    .as_ref()
                    .is_some_and(|s| s.playing || s.streaming()))
    }

    /// Time between P&R/Flow ticks: the playback speed while playing on
    /// screen; a hidden run does not set a flow's pace.
    pub fn pnr_flow_tick_interval(&self) -> Duration {
        match &self.pnr {
            Some(s) if s.playing && self.pnr_shown() => Duration::from_millis(SPEEDS_MS[s.speed]),
            _ if self.flow.is_some() => Duration::from_millis(FLOW_TICK_MS),
            _ => Duration::from_millis(RECEIVE_MS),
        }
    }

    /// Takes the frames received so far and shows the next one while playing,
    /// or the newest while following the run; returns whether anything on
    /// screen changed.
    pub fn tick_pnr_flow(&mut self) -> bool {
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
        let moved = s.cursor != cursor;
        if moved {
            self.show_frame();
        }
        // Space always plays, pauses or replays; `.` on the last frame shows
        // nothing new.
        match code {
            KeyCode::Char(' ') => self.mark_mission(MissionGoal::PnrTogglePlay),
            KeyCode::Char('.') if moved => self.mark_mission(MissionGoal::PnrStep),
            _ => {}
        }
        true
    }

    /// Whether a pane shows the P&R run: the P&R view, or Split without a
    /// layout or flow run.
    pub(super) fn pnr_shown(&self) -> bool {
        self.view_mode == ViewMode::Pnr
            || (self.view_mode == ViewMode::Split
                && self.layout.phys.is_none()
                && self.flow.is_none()
                && self.compare.is_none())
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

    /// Shows the current module's P&R run, starting one when the module changed.
    pub(super) fn show_pnr(&mut self) {
        let module_id = self.module_id();
        if self
            .pnr
            .as_ref()
            .is_none_or(|s| s.netlist.module_id != module_id)
        {
            if let Some(why) = (self.design.as_ref()).and_then(|d| pnr_refusal(d, module_id)) {
                self.pnr = None;
                self.status = why;
                let empty = Scene::new(module_id, self.module().name.clone());
                self.put_scene(self.view_mode == ViewMode::Split, empty);
                return;
            }
            self.pnr = Some(PnrSession::start(
                self.rtl(),
                module_id,
                self.pnr_seed,
                self.pnr_animate,
            ));
        }
        self.show_frame();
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
