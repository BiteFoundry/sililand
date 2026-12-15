//! A loading card on the alternate screen while a slow load runs on a
//! worker thread, cancellable from the keyboard. Quick loads, and loads
//! without a terminal on both ends, never touch the screen.

use std::io::{self, IsTerminal};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::EnterAlternateScreen;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Style, Stylize};
use ratatui::text::Line;
use ratatui::widgets::{Block, Clear, Paragraph, Widget};

use super::view::{ACCENT, MUTED};

/// Inputs at least this large load behind [`run_with_spinner`].
pub const ASYNC_LOAD_MIN_BYTES: u64 = 4 * 1024 * 1024;

/// How a [`run_with_spinner`] load ended.
#[derive(Debug)]
pub enum LoadOutcome<T> {
    /// The load's own result.
    Ready(Result<T>),
    /// Esc, `q` or Ctrl+C; the load runs on, detached, its result dropped.
    Cancelled,
}

/// How long a load may take before the card shows.
const GRACE: Duration = Duration::from_millis(150);
/// The card's redraw and key poll interval.
const TICK: Duration = Duration::from_millis(100);
const SPINNER: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];

/// Runs `load` on a worker thread. A result within 150 ms returns as it is;
/// after that a card names `label` and `size_bytes` until the result comes
/// or a key cancels, with the share of `size_bytes` read so far by the files
/// `load` opens through [`crate::io`] once any is read. With stdin or stdout
/// not a terminal it just waits. A panic in `load` resumes here once the
/// screen is restored.
pub fn run_with_spinner<T, F>(label: &str, size_bytes: Option<u64>, load: F) -> LoadOutcome<T>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T> + Send + 'static,
{
    let (tx, rx) = mpsc::sync_channel(1);
    let read = Arc::new(AtomicU64::new(0));
    let counter = Arc::clone(&read);
    // A cancelled load finds no receiver; its result just drops.
    let worker = thread::spawn(move || {
        let _counting = crate::io::install_read_counter(counter);
        drop(tx.send(load()));
    });
    if !(io::stdin().is_terminal() && io::stdout().is_terminal()) {
        return LoadOutcome::Ready(wait(&rx, worker));
    }
    drive(&rx, worker, GRACE, || {
        TtyScreen::open(label, size_bytes, read)
    })
}

/// What the card is drawn on: the terminal, or a stand-in under test.
trait Screen {
    fn draw(&mut self, elapsed: Duration) -> io::Result<()>;
    /// Whether a key within `wait` asked to cancel.
    fn cancelled(&mut self, wait: Duration) -> io::Result<bool>;
}

/// [`run_with_spinner`] past the thread: a result (or the worker's end)
/// within `grace` returns without a screen; otherwise `open` shows one,
/// restored (dropped) before returning.
fn drive<T, S: Screen>(
    rx: &Receiver<Result<T>>,
    worker: JoinHandle<()>,
    grace: Duration,
    open: impl FnOnce() -> io::Result<S>,
) -> LoadOutcome<T> {
    let start = Instant::now();
    match rx.recv_timeout(grace) {
        Ok(res) => return LoadOutcome::Ready(res),
        Err(RecvTimeoutError::Disconnected) => return LoadOutcome::Ready(rethrow(worker)),
        Err(RecvTimeoutError::Timeout) => {}
    }
    let Ok(mut screen) = open() else {
        return LoadOutcome::Ready(wait(rx, worker));
    };
    loop {
        match rx.try_recv() {
            Ok(res) => return LoadOutcome::Ready(res),
            Err(TryRecvError::Disconnected) => {
                drop(screen);
                return LoadOutcome::Ready(rethrow(worker));
            }
            Err(TryRecvError::Empty) => {}
        }
        match screen
            .draw(start.elapsed())
            .and_then(|()| screen.cancelled(TICK))
        {
            Ok(false) => {}
            Ok(true) => return LoadOutcome::Cancelled,
            // A terminal that stopped answering: wait without it.
            Err(_) => {
                drop(screen);
                return LoadOutcome::Ready(wait(rx, worker));
            }
        }
    }
}

/// The load's result, waited for.
fn wait<T>(rx: &Receiver<Result<T>>, worker: JoinHandle<()>) -> Result<T> {
    rx.recv().unwrap_or_else(|_| rethrow(worker))
}

/// The worker's panic, resumed here, now that it ended without a result.
fn rethrow<T>(worker: JoinHandle<()>) -> Result<T> {
    match worker.join() {
        Err(panic) => std::panic::resume_unwind(panic),
        Ok(()) => Err(anyhow!("the load ended without a result")),
    }
}

/// Whether `event` is a press (not a release or repeat) of Esc, `q` or
/// Ctrl+C.
fn cancels(event: &Event) -> bool {
    let Event::Key(key) = event else {
        return false;
    };
    let ctrl_c = key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL);
    key.kind == KeyEventKind::Press
        && (ctrl_c || matches!(key.code, KeyCode::Esc | KeyCode::Char('q')))
}

/// Calls its function when dropped: restores whatever was entered so far.
struct Restore(fn());

impl Drop for Restore {
    fn drop(&mut self) {
        (self.0)();
    }
}

/// `raw`, then `rest` under a [`Restore`] of `restore` from the moment
/// `raw` succeeds, so `rest` failing part way restores at once.
fn enter<S>(
    raw: impl FnOnce() -> io::Result<()>,
    restore: fn(),
    rest: impl FnOnce() -> io::Result<S>,
) -> io::Result<(S, Restore)> {
    raw()?;
    let guard = Restore(restore);
    Ok((rest()?, guard))
}

/// The card on the real terminal's alternate screen.
struct TtyScreen {
    // Dropped first, then the guard restores.
    terminal: Terminal<CrosstermBackend<io::Stdout>>,
    _restore: Restore,
    label: String,
    size_bytes: Option<u64>,
    /// Bytes the load has read so far.
    read: Arc<AtomicU64>,
}

impl TtyScreen {
    fn open(label: &str, size_bytes: Option<u64>, read: Arc<AtomicU64>) -> io::Result<Self> {
        let (terminal, restore) = enter(super::enter_raw_mode, super::restore_terminal, || {
            execute!(io::stdout(), EnterAlternateScreen)?;
            Terminal::new(CrosstermBackend::new(io::stdout()))
        })?;
        Ok(Self {
            terminal,
            _restore: restore,
            label: label.to_owned(),
            size_bytes,
            read,
        })
    }
}

impl Screen for TtyScreen {
    fn draw(&mut self, elapsed: Duration) -> io::Result<()> {
        // A panic elsewhere already handed the terminal back.
        if super::terminal_active() {
            let (label, size) = (&self.label, self.size_bytes);
            let read = self.read.load(Ordering::Relaxed);
            self.terminal.draw(|frame| {
                let area = frame.area();
                render_loading_card(area, frame.buffer_mut(), label, size, read, elapsed);
            })?;
        }
        Ok(())
    }

    fn cancelled(&mut self, mut wait: Duration) -> io::Result<bool> {
        let mut cancel = false;
        while event::poll(wait)? {
            cancel |= cancels(&event::read()?);
            wait = Duration::ZERO;
        }
        Ok(cancel)
    }
}

/// A card centred in `area`: a spinner, `label`, its size and the time so
/// far, and the cancel keys; once `read_bytes` of a known size are read, that
/// share (capped at 100%) and a bar under it when the card has the room.
/// Clipped to whatever `area` holds.
fn render_loading_card(
    area: Rect,
    buf: &mut Buffer,
    label: &str,
    size_bytes: Option<u64>,
    read_bytes: u64,
    elapsed: Duration,
) {
    let spin = SPINNER[(elapsed.as_millis() / TICK.as_millis()) as usize % SPINNER.len()];
    let mib = |b: u64| b as f64 / 1048576.0;
    let read = size_bytes
        .filter(|&total| total > 0 && read_bytes > 0)
        .map(|total| (read_bytes.min(total), total));
    let size = match (read, size_bytes) {
        (Some((done, total)), _) => {
            let pct = u128::from(done) * 100 / u128::from(total);
            format!(" · {:.1} / {:.1} MiB ({pct}%)", mib(done), mib(total))
        }
        (None, Some(b)) => format!(" · {:.1} MiB", mib(b)),
        (None, None) => String::new(),
    };
    let status = format!(" {spin} {label}{size} · {:.1} s", elapsed.as_secs_f64());
    let width = (status.chars().count() + 3).clamp(30, 72) as u16;
    let rows = if read.is_some() { 5 } else { 4 };
    let (w, h) = (width.min(area.width), rows.min(area.height));
    let card = Rect::new(
        area.x + (area.width - w) / 2,
        area.y + (area.height - h) / 2,
        w,
        h,
    );
    let block = Block::bordered()
        .title(" Loading ")
        .border_style(Style::new().fg(ACCENT));
    let mut lines = vec![Line::from(status)];
    if let Some((done, total)) = read
        && h >= 5
    {
        let bar_w = usize::from(w.saturating_sub(4));
        let filled = (u128::from(done) * bar_w as u128 / u128::from(total)) as usize;
        let bar = format!(" {}{}", "█".repeat(filled), "░".repeat(bar_w - filled));
        lines.push(Line::from(bar).fg(ACCENT));
    }
    lines.push(Line::from(" Esc / q: cancel").fg(MUTED));
    Clear.render(card, buf);
    Paragraph::new(lines).block(block).render(card, buf);
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::rc::Rc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crossterm::event::KeyEvent;

    use super::*;

    /// A screen that counts its draws, cancels on draw `cancel_on`, lets the
    /// worker go on at its first draw, and tells when it is dropped
    /// (restored).
    struct Fake {
        draws: usize,
        cancel_on: Option<usize>,
        go: Option<mpsc::Sender<()>>,
        restored: Rc<Cell<bool>>,
    }

    impl Fake {
        fn new(cancel_on: Option<usize>, go: mpsc::Sender<()>, restored: &Rc<Cell<bool>>) -> Self {
            let restored = restored.clone();
            Self {
                draws: 0,
                cancel_on,
                go: Some(go),
                restored,
            }
        }
    }

    impl Screen for Fake {
        fn draw(&mut self, _: Duration) -> io::Result<()> {
            self.draws += 1;
            if let Some(go) = self.go.take() {
                let _ = go.send(());
            }
            Ok(())
        }
        fn cancelled(&mut self, _: Duration) -> io::Result<bool> {
            Ok(self.cancel_on == Some(self.draws))
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            self.restored.set(true);
        }
    }

    /// Runs `load` (handed the go signal of the fake screen's first draw)
    /// through [`drive`], and tells whether a screen opened and was then
    /// restored.
    fn run(
        grace: Duration,
        cancel_on: Option<usize>,
        load: impl FnOnce(Receiver<()>) -> Option<Result<u32>> + Send + 'static,
    ) -> (LoadOutcome<u32>, Option<bool>) {
        let (tx, rx) = mpsc::sync_channel(1);
        let (go, gone) = mpsc::channel();
        let worker = thread::spawn(move || {
            if let Some(res) = load(gone) {
                drop(tx.send(res));
            }
        });
        let (opened, restored) = (Cell::new(false), Rc::new(Cell::new(false)));
        let out = drive(&rx, worker, grace, || {
            opened.set(true);
            Ok(Fake::new(cancel_on, go, &restored))
        });
        (out, opened.get().then(|| restored.get()))
    }

    const LONG: Duration = Duration::from_secs(30);
    const SHORT: Duration = Duration::from_millis(1);

    #[test]
    fn a_quick_result_returns_without_a_screen() {
        let (out, screen) = run(LONG, None, |_| Some(Ok(7)));
        assert!(matches!(out, LoadOutcome::Ready(Ok(7))) && screen.is_none());
        let (out, screen) = run(LONG, None, |_| Some(Err(anyhow!("bad netlist"))));
        assert!(matches!(&out, LoadOutcome::Ready(Err(e)) if e.to_string() == "bad netlist"));
        assert!(screen.is_none());
    }

    #[test]
    fn a_slow_result_returns_once_the_screen_is_restored() {
        let (out, screen) = run(SHORT, None, |go| go.recv().ok().map(|()| Ok(9)));
        assert!(matches!(out, LoadOutcome::Ready(Ok(9))) && screen == Some(true));
        let (out, screen) = run(SHORT, None, |go| {
            go.recv().ok().map(|()| Err(anyhow!("late")))
        });
        assert!(matches!(out, LoadOutcome::Ready(Err(_))) && screen == Some(true));
    }

    #[test]
    fn a_worker_gone_without_a_result_is_an_error_before_or_after_the_screen() {
        let (out, screen) = run(LONG, None, |_| None);
        assert!(matches!(out, LoadOutcome::Ready(Err(_))) && screen.is_none());
        let (out, screen) = run(SHORT, None, |go| go.recv().ok().and(None));
        assert!(matches!(out, LoadOutcome::Ready(Err(_))) && screen == Some(true));
    }

    #[test]
    fn a_worker_panic_resumes_here_once_the_screen_is_restored() {
        let early = catch_unwind(|| run(LONG, None, |_| panic!("early")));
        assert_eq!(early.unwrap_err().downcast_ref::<&str>(), Some(&"early"));
        let restored = Rc::new(Cell::new(false));
        let late = catch_unwind(AssertUnwindSafe(|| {
            run_late_panic(&restored);
        }));
        assert_eq!(late.unwrap_err().downcast_ref::<&str>(), Some(&"late"));
        assert!(restored.get());
    }

    fn run_late_panic(restored: &Rc<Cell<bool>>) {
        let (tx, rx) = mpsc::sync_channel::<Result<u32>>(1);
        let (go, gone) = mpsc::channel();
        let worker = thread::spawn(move || {
            let _tx = tx;
            if gone.recv().is_ok() {
                panic!("late");
            }
        });
        drop(drive(&rx, worker, SHORT, || {
            Ok(Fake::new(None, go, restored))
        }));
    }

    #[test]
    fn a_cancel_returns_at_once_and_restores() {
        // The load only ends once the test is over.
        let (hold, held) = mpsc::channel::<()>();
        let (out, screen) = run(SHORT, Some(2), move |_| held.recv().ok().map(|()| Ok(1)));
        assert!(matches!(out, LoadOutcome::Cancelled) && screen == Some(true));
        drop(hold);
    }

    #[test]
    fn only_a_press_of_esc_q_or_ctrl_c_cancels() {
        let key = |code, mods, kind| Event::Key(KeyEvent::new_with_kind(code, mods, kind));
        let none = KeyModifiers::NONE;
        for (code, mods) in [
            (KeyCode::Esc, none),
            (KeyCode::Char('q'), none),
            (KeyCode::Char('c'), KeyModifiers::CONTROL),
        ] {
            assert!(cancels(&key(code, mods, KeyEventKind::Press)));
            assert!(!cancels(&key(code, mods, KeyEventKind::Release)));
            assert!(!cancels(&key(code, mods, KeyEventKind::Repeat)));
        }
        assert!(!cancels(&key(
            KeyCode::Char('c'),
            none,
            KeyEventKind::Press
        )));
        assert!(!cancels(&key(KeyCode::Enter, none, KeyEventKind::Press)));
        assert!(!cancels(&Event::FocusLost));
    }

    static RESTORES: AtomicUsize = AtomicUsize::new(0);

    fn count_restore() {
        RESTORES.fetch_add(1, Ordering::SeqCst);
    }

    #[test]
    fn a_failure_after_raw_mode_restores_at_once() {
        let restores = || RESTORES.load(Ordering::SeqCst);
        let alt = || Err::<(), _>(io::Error::other("no alt screen"));
        assert!(enter(|| Ok(()), count_restore, alt).is_err());
        assert_eq!(restores(), 1);
        let no_tty = || Err(io::Error::other("no tty"));
        assert!(enter(no_tty, count_restore, || Ok(())).is_err());
        assert_eq!(restores(), 1);
        let (_, guard) = enter(|| Ok(()), count_restore, || Ok(())).unwrap();
        assert_eq!(restores(), 1);
        drop(guard);
        assert_eq!(restores(), 2);
    }

    #[test]
    fn the_card_fits_any_area() {
        for area in [
            Rect::new(0, 0, 0, 0),
            Rect::new(0, 0, 1, 1),
            Rect::new(3, 2, 5, 2),
            Rect::new(1, 1, 120, 3),
            Rect::new(0, 0, 80, 24),
        ] {
            let mut buf = Buffer::empty(area);
            let elapsed = Duration::from_millis(1250);
            render_loading_card(area, &mut buf, "top.json", Some(6 << 20), 0, elapsed);
            let text: String = buf.content().iter().map(|c| c.symbol()).collect();
            if area.height >= 4 {
                assert!(text.contains("top.json · 6.0 MiB · 1.2 s"), "{text}");
                assert!(text.contains("Esc / q: cancel"), "{text}");
            }
        }
    }

    const MIB: u64 = 1 << 20;

    /// The non-blank rows of a card for `top.json` (`total` bytes, `read`
    /// read) in `area`.
    fn card(area: Rect, total: Option<u64>, read: u64) -> Vec<String> {
        let mut buf = Buffer::empty(area);
        let elapsed = Duration::from_millis(1250);
        render_loading_card(area, &mut buf, "top.json", total, read, elapsed);
        (area.top()..area.bottom())
            .map(|y| {
                (area.left()..area.right())
                    .map(|x| buf[(x, y)].symbol())
                    .collect()
            })
            .filter(|row: &String| !row.trim().is_empty())
            .collect()
    }

    /// The filled and empty cells of the bar in `rows`.
    fn bar(rows: &[String]) -> (usize, usize) {
        let text = rows.concat();
        (text.matches('█').count(), text.matches('░').count())
    }

    #[test]
    fn the_card_shows_the_share_read_capped_at_the_size() {
        let area = Rect::new(0, 0, 80, 24);
        for (read, status, cells) in [
            (1, "top.json · 0.0 / 6.0 MiB (0%) · 1.2 s", (0, 39)),
            (3 * MIB, "top.json · 3.0 / 6.0 MiB (50%) · 1.2 s", (20, 20)),
            (
                6 * MIB - 1,
                "top.json · 6.0 / 6.0 MiB (99%) · 1.2 s",
                (39, 1),
            ),
            (6 * MIB, "top.json · 6.0 / 6.0 MiB (100%) · 1.2 s", (41, 0)),
            (7 * MIB, "top.json · 6.0 / 6.0 MiB (100%) · 1.2 s", (41, 0)),
        ] {
            let rows = card(area, Some(6 * MIB), read);
            assert_eq!(rows.len(), 5, "{rows:#?}");
            assert!(rows[1].contains(status), "{rows:#?}");
            assert_eq!(bar(&rows[2..3]), cells, "{rows:#?}");
            assert!(rows[3].contains("Esc / q: cancel"), "{rows:#?}");
        }
        // Nothing read yet, or no size to share: the plain card.
        for (total, read, status) in [
            (Some(6 * MIB), 0, "top.json · 6.0 MiB · 1.2 s"),
            (Some(0), 5, "top.json · 0.0 MiB · 1.2 s"),
            (None, 5, "top.json · 1.2 s"),
        ] {
            let rows = card(area, total, read);
            assert_eq!(rows.len(), 4, "{rows:#?}");
            assert!(
                rows[1].contains(status) && !rows[1].contains('%'),
                "{rows:#?}"
            );
            assert!(rows[2].contains("Esc / q: cancel"), "{rows:#?}");
        }
    }

    #[test]
    fn a_short_or_narrow_area_keeps_the_cancel_keys_before_the_bar() {
        let rows = card(Rect::new(0, 0, 80, 4), Some(6 * MIB), 3 * MIB);
        assert_eq!(rows.len(), 4, "{rows:#?}");
        assert!(rows[1].contains("(50%)") && rows[2].contains("Esc / q: cancel"));
        assert_eq!(bar(&rows), (0, 0));
        let rows = card(Rect::new(0, 0, 29, 5), Some(6 * MIB), 3 * MIB);
        assert_eq!((rows.len(), rows[0].chars().count()), (5, 29), "{rows:#?}");
        assert_eq!(bar(&rows), (12, 13));
        assert!(rows[3].contains("Esc / q"), "{rows:#?}");
        let rows = card(Rect::new(0, 0, 4, 5), Some(6 * MIB), 3 * MIB);
        assert_eq!((rows.len(), bar(&rows)), (5, (0, 0)), "{rows:#?}");
        assert!(card(Rect::new(0, 0, 0, 0), Some(6 * MIB), 3 * MIB).is_empty());
    }

    #[test]
    fn the_load_alone_runs_under_a_read_counter() {
        let out = run_with_spinner("t", None, || Ok(crate::io::read_counter().is_some()));
        assert!(matches!(out, LoadOutcome::Ready(Ok(true))));
        assert!(crate::io::read_counter().is_none());
    }
}
