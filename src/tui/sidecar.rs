//! Analysis files read after the viewer shows: one worker reads those given,
//! in a fixed order, and sends each as it is read, so the design shows first
//! and each overlay joins it when its file comes in. A file that fails
//! leaves the others: the top line counts it, the status line says it once,
//! and it is printed again once the terminal is given back.

use std::any::Any;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread::{self, JoinHandle};

use anyhow::Result;

use super::app::App;
use crate::io::install_read_counter;
use crate::phys::{DrcReport, SpefSummary, load_drc, load_spef};
use crate::power::{ActivityMap, load_report_power, load_saif};
use crate::spice::{SpiceDeck, load_spice};
use crate::sta::{
    CtsReport, SdcConstraints, SdfData, TimingAudit, TimingReport, load_sdc, load_sdf,
    load_timing_with_audit,
};
use crate::vcd::{VcdData, load_vcd};

/// The analysis files a viewer reads once it shows; `None` for each not given.
#[derive(Debug, Clone, Default)]
pub struct SidecarPlan {
    /// `--timing`, read with the clock latencies in it.
    pub timing: Option<PathBuf>,
    pub sdc: Option<PathBuf>,
    pub sdf: Option<PathBuf>,
    pub spef: Option<PathBuf>,
    /// `--spice`, a SPICE subcircuit/path deck for cut-boundary comparison.
    pub spice: Option<PathBuf>,
    pub drc: Option<PathBuf>,
    pub vcd: Option<PathBuf>,
    pub saif: Option<PathBuf>,
    /// `--power`, a `report_power` file.
    pub power: Option<PathBuf>,
}

/// What one file holds. Names only: the viewer binds it to the design it
/// shows when it comes in.
enum Sidecar {
    Timing(TimingReport, CtsReport, TimingAudit),
    Sdc(SdcConstraints),
    Sdf(SdfData),
    Spef(SpefSummary),
    Spice(SpiceDeck),
    Drc(DrcReport),
    Vcd(VcdData),
    Activity(ActivityMap),
}

/// A file read, or its flag and why it could not be.
type Arrival = std::result::Result<Sidecar, String>;

type Load = fn(&Path) -> Result<Sidecar>;

type Job = (&'static str, PathBuf, Load);

impl SidecarPlan {
    /// The files given, in the order they are read.
    fn jobs(self) -> Vec<Job> {
        let Self {
            timing,
            sdc,
            sdf,
            spef,
            spice,
            drc,
            vcd,
            saif,
            power,
        } = self;
        let all: [(&'static str, Option<PathBuf>, Load); 9] = [
            ("--timing", timing, |p| {
                let (timing, cts, audit) = load_timing_with_audit(p)?;
                Ok(Sidecar::Timing(timing, cts, audit))
            }),
            ("--sdc", sdc, |p| {
                load_sdc(p).map(Sidecar::Sdc).map_err(|err| {
                    let msg = format!("{err:#}");
                    if msg.contains("no supported SDC constraints found") {
                        anyhow::anyhow!(
                            "{msg}; hint: sililand reads expanded static SDC (e.g. write_sdc / 6_final.sdc), not Tcl-variable SDC"
                        )
                    } else {
                        err
                    }
                })
            }),
            ("--sdf", sdf, |p| load_sdf(p).map(Sidecar::Sdf)),
            ("--spef", spef, |p| load_spef(p).map(Sidecar::Spef)),
            ("--spice", spice, |p| load_spice(p).map(Sidecar::Spice)),
            ("--drc", drc, |p| load_drc(p).map(Sidecar::Drc)),
            ("--vcd", vcd, |p| load_vcd(p).map(Sidecar::Vcd)),
            ("--saif", saif, |p| load_saif(p).map(Sidecar::Activity)),
            ("--power", power, |p| {
                load_report_power(p).map(Sidecar::Activity)
            }),
        ];
        (all.into_iter())
            .filter_map(|(flag, path, load)| Some((flag, path?, load)))
            .collect()
    }
}

/// The worker reading a [`SidecarPlan`], and what came of its files so far.
pub(super) struct Sidecars {
    rx: Receiver<Arrival>,
    /// Joined only when it is gone with files unread; quitting leaves it.
    worker: Option<JoinHandle<()>>,
    pub(super) done: usize,
    pub(super) total: usize,
    /// Each file that failed, as its flag and error.
    pub(super) failures: Vec<String>,
    /// How many of `failures` the status line has shown.
    shown: usize,
    /// The worker's panic, raised again once the terminal is back.
    lost: Option<Box<dyn Any + Send>>,
}

impl Sidecars {
    /// Starts reading the files of `plan`; without any, no worker.
    pub(super) fn spawn(plan: SidecarPlan) -> Option<Self> {
        Self::start(plan.jobs())
    }

    fn start(jobs: Vec<Job>) -> Option<Self> {
        if jobs.is_empty() {
            return None;
        }
        let total = jobs.len();
        let (tx, rx) = mpsc::sync_channel(total + 1);
        let worker = thread::spawn(move || {
            for (flag, path, load) in jobs {
                // Each file's reads counted on their own.
                let _reads = install_read_counter(Arc::new(AtomicU64::new(0)));
                let arrival = load(&path).map_err(|e| format!("{flag}: {e:#}"));
                if tx.send(arrival).is_err() {
                    return;
                }
            }
        });
        Some(Self {
            rx,
            worker: Some(worker),
            done: 0,
            total,
            failures: Vec::new(),
            shown: 0,
            lost: None,
        })
    }

    pub(super) fn pending(&self) -> bool {
        self.done < self.total
    }
}

impl App {
    /// Whether files of the plan are still being read.
    pub(super) fn sidecars_pending(&self) -> bool {
        self.sidecars.as_ref().is_some_and(Sidecars::pending)
    }

    /// Applies the files read since the last call, in order, to the design
    /// shown now; then, after `fresh` input or a reload, or with a file
    /// failed just now, puts the next failure not shown yet on the status
    /// line. A worker gone with files unread ends the viewer. Whether
    /// anything on screen changed.
    pub(super) fn take_sidecars(&mut self, fresh: bool) -> bool {
        let mut arrived = Vec::new();
        if let Some(sc) = &mut self.sidecars {
            while sc.pending() {
                match sc.rx.try_recv() {
                    Ok(arrival) => {
                        sc.done += 1;
                        arrived.push(arrival);
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        let panic = match sc.worker.take().map(JoinHandle::join) {
                            Some(Err(panic)) => panic,
                            _ => Box::new("the sidecar loader stopped early"),
                        };
                        sc.lost = Some(panic);
                        // Nothing more to draw: the loop ends with this pass.
                        self.quit = true;
                        return false;
                    }
                }
            }
        }
        let changed = !arrived.is_empty();
        let mut failed = false;
        for arrival in arrived {
            match arrival {
                Ok(sidecar) => self.apply_sidecar(sidecar),
                Err(failure) => {
                    failed = true;
                    if let Some(sc) = &mut self.sidecars {
                        sc.failures.push(failure);
                    }
                }
            }
        }
        self.show_sidecar_failure(fresh || failed) || changed
    }

    fn apply_sidecar(&mut self, sidecar: Sidecar) {
        match sidecar {
            Sidecar::Timing(timing, cts, audit) => self.merge_timing_with_audit(timing, cts, audit),
            Sidecar::Sdc(sdc) => self.merge_sdc(sdc),
            Sidecar::Sdf(sdf) => self.merge_sdf(sdf),
            Sidecar::Spef(spef) => self.set_spef(spef),
            Sidecar::Spice(deck) => self.set_spice(deck),
            Sidecar::Drc(drc) => self.set_drc(drc),
            Sidecar::Vcd(vcd) => self.set_vcd(vcd),
            Sidecar::Activity(map) => self.set_activity(map),
        }
    }

    /// The next failure the status line has not shown, there now when `due`.
    fn show_sidecar_failure(&mut self, due: bool) -> bool {
        let Some(sc) = (self.sidecars.as_mut()).filter(|sc| due && sc.shown < sc.failures.len())
        else {
            return false;
        };
        let lines: Vec<&str> = sc.failures[sc.shown].lines().map(str::trim).collect();
        self.status = format!("Could not read {}", lines.join(" "));
        sc.shown += 1;
        true
    }

    /// Each file that failed, as its flag and error.
    pub(super) fn sidecar_failures(&self) -> &[String] {
        self.sidecars.as_ref().map_or(&[], |sc| &sc.failures)
    }

    /// The panic of a worker gone with files unread.
    pub(super) fn take_sidecar_panic(&mut self) -> Option<Box<dyn Any + Send>> {
        self.sidecars.as_mut()?.lost.take()
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;
    use crate::tui::{LoadConfig, sidecar_wait};

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("fixtures/synopsys")
            .join(name)
    }

    fn alu() -> App {
        let config = LoadConfig {
            paths: vec![fixture("alu_syn.vg")],
            lib: vec![fixture("mini_stdcell.lib")],
            ..LoadConfig::default()
        };
        App::new(config.load_with_sim_meta().unwrap().0)
    }

    /// Takes what the worker sends until it is done or the viewer ends.
    fn settle(app: &mut App) {
        let start = Instant::now();
        while app.sidecars_pending() && !app.quit {
            app.take_sidecars(false);
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "the worker hangs"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn top_line(app: &mut App) -> String {
        let mut term = Terminal::new(TestBackend::new(60, 20)).unwrap();
        term.draw(|f| app.render(f)).unwrap();
        let buf = term.backend().buffer();
        (0..60).map(|x| buf[(x, 0)].symbol()).collect()
    }

    #[test]
    fn the_files_given_are_read_in_one_order_and_none_start_no_worker() {
        let p = |name: &str| Some(PathBuf::from(name));
        let flags =
            |plan: SidecarPlan| plan.jobs().into_iter().map(|(f, ..)| f).collect::<Vec<_>>();
        let all = SidecarPlan {
            timing: p("t"),
            sdc: p("c"),
            sdf: p("f"),
            spef: p("s"),
            spice: p("x"),
            drc: p("d"),
            vcd: p("v"),
            saif: p("a"),
            power: p("p"),
        };
        let order = [
            "--timing", "--sdc", "--sdf", "--spef", "--spice", "--drc", "--vcd", "--saif",
            "--power",
        ];
        assert_eq!(flags(all), order);
        let two = SidecarPlan {
            vcd: p("v"),
            sdc: p("c"),
            ..SidecarPlan::default()
        };
        assert_eq!(flags(two), ["--sdc", "--vcd"]);
        assert!(Sidecars::spawn(SidecarPlan::default()).is_none());
        assert_eq!(sidecar_wait(&alu()), None);
    }

    #[test]
    fn spice_deck_arrives_from_worker_and_binds_to_design() {
        let mut app = alu();
        app.sidecars = Sidecars::spawn(SidecarPlan {
            spice: Some(fixture("alu_path.sp")),
            ..SidecarPlan::default()
        });
        assert_eq!(sidecar_wait(&app), Some(Duration::from_millis(50)));
        settle(&mut app);
        assert_eq!(sidecar_wait(&app), None);
        assert!(!app.quit && app.take_sidecar_panic().is_none());
        assert!(app.sidecar_failures().is_empty());

        let state = app.spice.as_ref().expect("spice deck bound on arrival");
        assert!(state.deck.source_path.is_some());
        let rtl = state.rtl_report.as_ref().expect("rtl cut report built");
        assert!(!rtl.instances.is_empty());
        assert!(rtl.nets.iter().any(|n| n.cut));
        assert!(state.gate_report.is_none());
    }

    #[test]
    fn a_file_that_fails_leaves_the_others_and_is_told_once() {
        let mut app = alu();
        app.sidecars = Sidecars::spawn(SidecarPlan {
            timing: Some(fixture("alu_cts_timing.rpt")),
            sdc: Some(fixture("missing_g4a.sdc")),
            ..SidecarPlan::default()
        });
        assert_eq!(sidecar_wait(&app), Some(Duration::from_millis(50)));
        assert!(top_line(&mut app).contains("[Loading 0/2]"));
        settle(&mut app);
        assert_eq!(sidecar_wait(&app), None);
        assert!(!app.quit && app.take_sidecar_panic().is_none());

        // The timing came in with its clock latencies; the SDC did not.
        let sta = app.sta.as_ref().unwrap();
        assert!(sta.show_timing && sta.bundle.timing.is_some() && sta.bundle.sdc.is_none());
        assert!(app.cts_report().is_some_and(|c| !c.domains.is_empty()));
        let [failure] = app.sidecar_failures() else {
            panic!("{:?}", app.sidecar_failures());
        };
        assert!(failure.starts_with("--sdc: ") && failure.contains("missing_g4a.sdc"));
        assert!(
            app.status.starts_with("Could not read --sdc: "),
            "{}",
            app.status
        );

        // Told once on the status line; counted ahead of the title.
        app.status.clear();
        assert!(!app.take_sidecars(true));
        assert!(app.status.is_empty());
        let top = top_line(&mut app);
        assert!(
            top.contains("[1 failed]") && !top.contains("Loading"),
            "{top}"
        );
    }

    #[test]
    fn a_tcl_variable_sdc_is_told_which_sdc_is_read() {
        let dir = std::env::temp_dir().join(format!("sililand_sidecar_sdc_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sdc = dir.join("constraint.sdc");
        let tcl =
            "set clk_period 1.1\ncreate_clock -name clk -period $clk_period [get_ports clk]\n";
        std::fs::write(&sdc, tcl).unwrap();
        let mut app = alu();
        app.sidecars = Sidecars::spawn(SidecarPlan {
            sdc: Some(sdc),
            ..SidecarPlan::default()
        });
        settle(&mut app);
        let _ = std::fs::remove_dir_all(&dir);
        let [failure] = app.sidecar_failures() else {
            panic!("{:?}", app.sidecar_failures());
        };
        assert!(
            failure.ends_with(
                "no supported SDC constraints found; hint: sililand reads expanded static SDC (e.g. write_sdc / 6_final.sdc), not Tcl-variable SDC"
            ),
            "{failure}"
        );
    }

    #[test]
    fn a_worker_gone_with_files_unread_ends_the_viewer_with_its_panic() {
        let mut app = alu();
        let boom: Load = |_| panic!("boom");
        let jobs = vec![
            ("--sdc", PathBuf::new(), boom),
            ("--sdf", PathBuf::new(), boom),
        ];
        app.sidecars = Sidecars::start(jobs);
        settle(&mut app);
        assert!(app.quit);
        let panic = app.take_sidecar_panic().expect("the worker's panic");
        assert_eq!(panic.downcast_ref::<&str>(), Some(&"boom"));
    }
}
