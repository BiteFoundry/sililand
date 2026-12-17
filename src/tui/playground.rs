//! `sililand play`: steps through one built-in STA playground run event by
//! event. Everything drawn comes from `cursor` (the snapshot after
//! `events[..cursor]`, or the one before it while `Predict` hides the latest
//! result), so stepping back and forth redraws the same screens.

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use sililand_playground::{
    AnalysisMode, CandKey, CandidateId, Check, DagEventKind, DagRun, DagSnapshot, DelaySpec,
    DiffEntry, DiffReport, DiffValue, Edge, EventId, EventKind, Field, FieldDecision, FieldOutcome,
    Override, OverrideKey, Overrides, PathId, PinId, PinView, Run, Scenario, ScenarioRun, Site,
    Snapshot, TraceEvent, ValueState, dag_run, diff_runs, find_scenario, input, keys, merge_run,
    modes, normalize,
};

/// Narrower than this, Graph and Inspector take turns in the main area.
pub const SPLIT_MIN_WIDTH: u16 = 90;

/// The pins Up/Down select, top to bottom.
const PINS: [&str; 4] = ["A", "B", "merge", "out"];
const OUT_PIN: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayFocus {
    Graph,
    Inspector,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BottomTab {
    Candidates,
    Compare,
    Trace,
    /// Pinned run A against the active run B.
    Diff,
}

const TABS: [BottomTab; 4] = [
    BottomTab::Candidates,
    BottomTab::Compare,
    BottomTab::Trace,
    BottomTab::Diff,
];

/// An input being typed after `e`.
#[derive(Clone, Debug, PartialEq)]
pub struct EditState {
    /// Index into the scenario's editable keys.
    pub field: usize,
    pub text: String,
    /// Why the last `Enter` was refused.
    pub error: Option<String>,
}

/// The playground's whole state, drivable without a terminal.
pub struct PlaygroundApp {
    pub scenario: &'static Scenario,
    /// The `merge` run; `prop-dag` and `nldm` run in `dag` instead.
    pub run: Run,
    pub dag: Option<DagRun>,
    /// Events applied, `0..=run.events.len()`.
    pub cursor: usize,
    pub focus: PlayFocus,
    pub bottom_tab: BottomTab,
    /// Index of the selected pin: `A`, `B`, `merge`, `out` (or the graph's).
    pub selection: usize,
    pub show_why_not: bool,
    pub edit: Option<EditState>,
    pub should_quit: bool,
    /// `a`: the run the active one (B) is compared against.
    pub pinned_a: Option<ScenarioRun>,
    /// `P`: the latest step's result is hidden in every pane.
    pub predict_hidden: bool,
    /// `g` waits for its target key.
    pub run_to: bool,
    /// A one-key message in the footer.
    pub note: Option<String>,
}

impl PlaygroundApp {
    pub fn new(scenario: &'static Scenario) -> Self {
        let dag = dag_run(scenario.id, 0, &Overrides::new());
        Self {
            scenario,
            run: merge_run(AnalysisMode::default(), &Overrides::new()),
            selection: dag.as_ref().map_or(OUT_PIN, endpoint),
            dag,
            cursor: 0,
            focus: PlayFocus::Graph,
            bottom_tab: BottomTab::Candidates,
            show_why_not: false,
            edit: None,
            should_quit: false,
            pinned_a: None,
            predict_hidden: false,
            run_to: false,
            note: None,
        }
    }

    /// The app for scenario `id`, if there is one.
    pub fn for_scenario(id: &str) -> Option<Self> {
        find_scenario(id).map(Self::new)
    }

    /// The snapshot on screen: one step back while the latest is hidden.
    fn view(&self) -> usize {
        match self.predict_hidden {
            true => self.cursor.saturating_sub(1),
            false => self.cursor,
        }
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.run.snapshots[self.view()]
    }

    fn dag_view(&self) -> Option<(&DagRun, &DagSnapshot)> {
        self.dag.as_ref().map(|d| (d, &d.snapshots[self.view()]))
    }

    /// The active run, as `a` pins it.
    pub fn active(&self) -> ScenarioRun {
        match &self.dag {
            Some(d) => ScenarioRun::Dag(d.clone()),
            None => ScenarioRun::Merge(self.run.clone()),
        }
    }

    fn len(&self) -> usize {
        self.dag
            .as_ref()
            .map_or(self.run.events.len(), |d| d.events.len())
    }

    fn mode(&self) -> usize {
        match &self.dag {
            Some(d) => (modes(self.scenario.id).iter())
                .position(|&m| m == d.mode_label)
                .unwrap_or(0),
            None => self.run.mode as usize,
        }
    }

    fn mode_label(&self) -> &'static str {
        self.dag
            .as_ref()
            .map_or(self.run.mode.label(), |d| d.mode_label)
    }

    fn overrides(&self) -> &Overrides {
        self.dag
            .as_ref()
            .map_or(&self.run.overrides, |d| &d.overrides)
    }

    fn keys(&self) -> &'static [OverrideKey] {
        keys(self.scenario.id, self.mode())
    }

    fn pin_count(&self) -> usize {
        self.dag.as_ref().map_or(PINS.len(), |d| d.pins.len())
    }

    fn sources(&self, event: usize) -> &[EventId] {
        match &self.dag {
            Some(d) => &d.events[event].sources,
            None => &self.run.events[event].sources,
        }
    }

    /// The pin an event's result belongs to.
    fn event_pin(&self, event: usize) -> Option<usize> {
        let Some(d) = &self.dag else {
            return Some(pin_of(&self.run.events[event].kind));
        };
        match &d.events[event].kind {
            DagEventKind::ArcEval { pin, .. }
            | DagEventKind::Settle { pin, .. }
            | DagEventKind::Required { pin, .. } => Some(pin.index()),
            _ => None,
        }
    }

    fn diff(&self) -> Option<DiffReport> {
        (self.pinned_a.as_ref()).map(|a| diff_runs(a, &self.active()))
    }

    /// Applies one terminal event; whether to redraw. Only presses count, so
    /// a terminal that also reports releases moves once per key.
    pub fn handle_event(&mut self, event: &Event) -> bool {
        match event {
            Event::Key(key) if key.kind == KeyEventKind::Press => {
                self.handle_key(*key);
                true
            }
            Event::Resize(..) => true,
            _ => false,
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        self.note = None;
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.should_quit = true;
        } else if self.edit.is_some() {
            self.edit_key(key.code);
        } else if self.run_to {
            self.run_to = false;
            if let KeyCode::Char(c @ '1'..='4') = key.code {
                self.run_to_target(c);
            }
        } else {
            self.command_key(key.code);
        }
    }

    fn command_key(&mut self, code: KeyCode) {
        let tab = TABS.iter().position(|&t| t == self.bottom_tab).unwrap_or(0);
        match code {
            KeyCode::Char('n') | KeyCode::Right => {
                self.cursor = (self.cursor + 1).min(self.len());
            }
            KeyCode::Char('p') | KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Char('r') => self.cursor = 0,
            KeyCode::Char('R') => self.rebuild(self.mode(), Overrides::new()),
            KeyCode::Char('m') => {
                let count = self
                    .dag
                    .as_ref()
                    .map_or(AnalysisMode::ALL.len(), |_| modes(self.scenario.id).len());
                self.rebuild((self.mode() + 1) % count, self.overrides().clone());
            }
            KeyCode::Char('c') => self.bottom_tab = BottomTab::Compare,
            KeyCode::Char('a') => {
                self.pinned_a = Some(self.active());
                self.note = Some("Pin A set: change an input or the mode, then b / d".into());
            }
            KeyCode::Char('b') => self.bottom_tab = BottomTab::Diff,
            KeyCode::Char('d') => self.first_divergence(),
            KeyCode::Char('g') => self.run_to = true,
            KeyCode::Char('P') => self.predict_hidden = !self.predict_hidden,
            KeyCode::Tab => {
                self.focus = match self.focus {
                    PlayFocus::Graph => PlayFocus::Inspector,
                    PlayFocus::Inspector => PlayFocus::Bottom,
                    PlayFocus::Bottom => PlayFocus::Graph,
                }
            }
            KeyCode::Char('[') => self.bottom_tab = TABS[(tab + TABS.len() - 1) % TABS.len()],
            KeyCode::Char(']') => self.bottom_tab = TABS[(tab + 1) % TABS.len()],
            KeyCode::Up => {
                let n = self.pin_count();
                self.selection = (self.selection + n - 1) % n;
            }
            KeyCode::Down => self.selection = (self.selection + 1) % self.pin_count(),
            KeyCode::Char('w') => {
                let step = self.cursor.checked_sub(1);
                if let Some(&source) = step.and_then(|i| self.sources(i).first()) {
                    self.jump(source);
                }
            }
            KeyCode::Char(c @ ('1' | '2')) => {
                let event = match self.dag_view() {
                    // The winning candidate of the selected pin's arrival or slew.
                    Some((_, s)) => {
                        let view = &s.pins[self.selection];
                        let pick = view.states.iter().find_map(|st| match c {
                            '1' => st.arrival_pick.as_ref(),
                            _ => st.slew_pick.as_ref(),
                        });
                        let cand =
                            pick.and_then(|d| view.candidates.iter().find(|x| x.id == d.winner));
                        cand.map(|x| x.event)
                    }
                    None => {
                        let state = self.snapshot().selected_state();
                        let src = state.map(|s| if c == '1' { s.arrival_src } else { s.slew_src });
                        let from = src.and_then(|id| self.run.last().candidate(id));
                        from.map(|c| c.from_event)
                    }
                };
                if let Some(event) = event {
                    self.jump(event);
                }
            }
            KeyCode::Char('y') => self.show_why_not = !self.show_why_not,
            KeyCode::Char('e') => self.open_edit(0),
            KeyCode::Char('q') => self.should_quit = true,
            _ => {}
        }
    }

    /// Shows `event` as the current step, its pin selected.
    fn jump(&mut self, event: usize) {
        self.cursor = event + 1;
        if let Some(pin) = self.event_pin(event) {
            self.selection = pin;
        }
    }

    /// A new run of mode number `mode` from step 0.
    fn rebuild(&mut self, mode: usize, overrides: Overrides) {
        self.dag = dag_run(self.scenario.id, mode, &overrides);
        if self.dag.is_none() {
            self.run = merge_run(AnalysisMode::ALL[mode], &overrides);
        }
        self.cursor = 0;
        self.selection = self.selection.min(self.pin_count() - 1);
    }

    /// `d`: shows B's step of the first divergence from pinned A.
    fn first_divergence(&mut self) {
        let Some(report) = self.diff() else {
            self.note = Some("no Pin A yet: a pins the active run".into());
            return;
        };
        let note = match report.entries.first() {
            None => "A and B agree: 0 differences".into(),
            Some(e) => {
                let text = match self.predict_hidden {
                    true => "??? (P reveals)".into(),
                    false => self.entry_text(e),
                };
                match (e.b_step, e.a_step) {
                    (Some(b), _) => {
                        self.jump(b);
                        format!("first divergence (B step {}): {text}", b + 1)
                    }
                    (None, Some(a)) => {
                        format!("first divergence only in A (step {}): {text}", a + 1)
                    }
                    (None, None) => format!("first divergence: {text}"),
                }
            }
        };
        self.note = Some(note);
    }

    /// `g` then 1 to 4: the first matching step strictly after the cursor.
    fn run_to_target(&mut self, target: char) {
        let from = self.cursor;
        if target == '4' && self.pinned_a.is_none() {
            self.note = Some("no Pin A yet: a pins the active run".into());
            return;
        }
        let found = match target {
            '4' => self.diff().and_then(|d| {
                let steps = d.entries.iter().filter_map(|e| e.b_step);
                steps.filter(|&s| s >= from).min()
            }),
            _ => (from..self.len()).find(|&i| match target {
                '1' => self.is_merge(i),
                '2' => self.slack_after(i).is_some_and(|s| s < 0.0),
                _ => self.event_pin(i) == Some(self.selection),
            }),
        };
        match found {
            Some(i) => self.jump(i),
            None => self.note = Some(format!("Run to: nothing after step {from}")),
        }
    }

    /// Whether event `i` chooses among two or more candidates.
    fn is_merge(&self, i: usize) -> bool {
        let Some(d) = &self.dag else {
            return matches!(self.run.events[i].kind, EventKind::Select(_));
        };
        let DagEventKind::Settle { pin, .. } = d.events[i].kind else {
            return false;
        };
        let cands = &d.snapshots[i + 1].pins[pin.index()].candidates;
        cands.iter().filter(|c| c.active).count() >= 2
    }

    /// The slack event `i` computes, if any.
    fn slack_after(&self, i: usize) -> Option<f64> {
        match &self.dag {
            Some(d) => match d.events[i].kind {
                DagEventKind::Required { slack, .. } => slack.get(),
                _ => None,
            },
            None => match self.run.events[i].kind {
                EventKind::Slack { slack_ps, .. } => Some(slack_ps),
                _ => None,
            },
        }
    }

    /// An input's current value, `off` when unconstrained.
    fn arg(&self, key: OverrideKey) -> String {
        input(self.overrides(), key, self.mode())
            .get()
            .map_or("off".into(), ps)
    }

    fn open_edit(&mut self, field: usize) {
        self.edit = Some(EditState {
            field,
            text: self.arg(self.keys()[field]),
            error: None,
        });
    }

    /// Every key but `Ctrl+C` goes to the value being typed.
    fn edit_key(&mut self, code: KeyCode) {
        let (keys, mode, mut overrides) = (self.keys(), self.mode(), self.overrides().clone());
        let Some(edit) = self.edit.as_mut() else {
            return;
        };
        let (field, key) = (edit.field, keys[edit.field]);
        // Only R(D) may be switched off.
        let off_ok = key == OverrideKey::ReqDPs;
        match code {
            KeyCode::Char(c)
                if c.is_ascii_digit() || ".-".contains(c) || (off_ok && "ofOF".contains(c)) =>
            {
                edit.text.push(c);
                edit.error = None;
            }
            KeyCode::Backspace => _ = edit.text.pop(),
            KeyCode::Up => self.open_edit((field + keys.len() - 1) % keys.len()),
            KeyCode::Down | KeyCode::Tab => self.open_edit((field + 1) % keys.len()),
            KeyCode::Esc => self.edit = None,
            KeyCode::Delete => {
                overrides.remove(&key);
                self.edit = None;
                self.rebuild(mode, overrides);
            }
            KeyCode::Enter => {
                let text = edit.text.trim();
                let value = match text.parse::<f64>() {
                    Ok(v) if v.is_finite() => Some(Override::Value(normalize(v))),
                    _ if off_ok && text.eq_ignore_ascii_case("off") => {
                        Some(Override::Unconstrained)
                    }
                    _ => None,
                };
                match value {
                    Some(value) => {
                        overrides.insert(key, value);
                        self.edit = None;
                        self.rebuild(mode, overrides);
                    }
                    None => {
                        let or_off = if off_ok { " or off" } else { "" };
                        let what = format!(
                            "`{}` is not a finite number of {}{or_off}",
                            edit.text,
                            unit(key)
                        );
                        edit.error = Some(what);
                    }
                }
            }
            _ => {}
        }
    }

    pub fn render(&self, frame: &mut Frame) {
        let area = frame.area();
        let bottom_h = (area.height.saturating_sub(4) * 2 / 5).max(7);
        let [header, main, bottom, footer] = Layout::vertical([
            Constraint::Length(3),
            Constraint::Min(3),
            Constraint::Length(bottom_h),
            Constraint::Length(1),
        ])
        .areas(area);
        frame.render_widget(Paragraph::new(self.header_lines()), header);
        let (graph, inspector) = (
            self.focus == PlayFocus::Graph,
            self.focus == PlayFocus::Inspector,
        );
        if area.width >= SPLIT_MIN_WIDTH {
            let [left, right] =
                Layout::horizontal([Constraint::Percentage(45), Constraint::Percentage(55)])
                    .areas(main);
            pane(frame, left, " Graph ", graph, self.graph_lines());
            pane(
                frame,
                right,
                " Inspector ",
                inspector,
                self.inspector_lines(),
            );
        } else if inspector {
            pane(
                frame,
                main,
                " Graph [Inspector] (Tab) ",
                true,
                self.inspector_lines(),
            );
        } else {
            pane(
                frame,
                main,
                " [Graph] Inspector (Tab) ",
                graph,
                self.graph_lines(),
            );
        }
        let tabs: Vec<String> = TABS
            .iter()
            .map(|&t| match t == self.bottom_tab {
                true => format!("[{t:?}]"),
                false => format!("{t:?}"),
            })
            .collect();
        let title = format!(" {} │ [*] worst [=] tie [x] dropped ", tabs.join(" "));
        let lines = match (self.bottom_tab, self.dag_view()) {
            (BottomTab::Compare | BottomTab::Diff, _) if self.predict_hidden => vec![HIDDEN.into()],
            (BottomTab::Candidates, Some((d, s))) => self.dag_candidate_lines(d, s),
            (BottomTab::Candidates, None) => self.candidate_lines(),
            (BottomTab::Compare, Some((d, _))) => self.dag_compare_lines(d),
            (BottomTab::Compare, None) => self.compare_lines(),
            (BottomTab::Trace, _) => self.trace_lines(),
            (BottomTab::Diff, _) => self.diff_lines(),
        };
        pane(
            frame,
            bottom,
            &title,
            self.focus == PlayFocus::Bottom,
            lines,
        );
        frame.render_widget(Paragraph::new(self.footer()), footer);
    }

    fn header_lines(&self) -> Vec<Line<'static>> {
        let mut status = format!(
            "{} [MODEL] · {} · step {}/{} · ps / fF / Ω",
            self.scenario.id,
            self.mode_label(),
            self.cursor,
            self.len()
        );
        if self.pinned_a.is_some() {
            status += " · [Pin A]";
        }
        if self.predict_hidden {
            status += " · PREDICT ???";
        }
        let overrides = self.overrides();
        let inputs = match &self.edit {
            Some(e) => {
                let fields: Vec<String> = (self.keys().iter().enumerate())
                    .map(|(i, &k)| match i == e.field {
                        true => format!("{} [{}▌]", k.label(), e.text),
                        false => format!("{} {}", k.label(), self.arg(k)),
                    })
                    .collect();
                format!("edit: {}", fields.join(" · "))
            }
            None if overrides.is_empty() => "overrides: none (scenario defaults)".into(),
            None => {
                let set: Vec<String> = (overrides.iter())
                    .map(|(k, o)| match o {
                        Override::Value(v) => format!("{}={}", k.label(), ps(*v)),
                        Override::Unconstrained => format!("{}=off", k.label()),
                    })
                    .collect();
                format!("overrides ({}): {}", set.len(), set.join(" · "))
            }
        };
        let question = format!("Q: {}", self.scenario.question);
        vec![status.into(), inputs.into(), question.into()]
    }

    fn graph_lines(&self) -> Vec<Line<'static>> {
        if let Some((d, s)) = self.dag_view() {
            return self.dag_graph_lines(d, s);
        }
        let s = self.snapshot();
        let io = |i: usize| {
            s.candidates.get(i).map_or("—/—".into(), |c| {
                format!("{}/{}", ps(c.arrival_ps), ps(c.slew_ps))
            })
        };
        let mut lines: Vec<Line> = vec![
            format!("A ↑ {:>9} ─┐", io(0)).into(),
            format!("{:15}├─▶ merge ↑ ─▶ INV ─▶ out ↓", "").into(),
            format!("B ↑ {:>9} ─┘", io(1)).into(),
            Line::default(),
        ];
        for (i, pin) in PINS.iter().enumerate() {
            let text = format!(
                "{} {pin:<6}{}",
                sel(i == self.selection),
                self.pin_summary(i)
            );
            lines.push(styled(text, i == self.selection));
        }
        lines
    }

    fn pin_summary(&self, pin: usize) -> String {
        let s = self.snapshot();
        match pin {
            0 | 1 => {
                let id = CandidateId(pin as u8);
                let Some(c) = s.candidate(id) else {
                    return format!(
                        "arrives at step {}",
                        self.run.last().candidates[pin].from_event + 1
                    );
                };
                let m = |f| mark(s.decision(f).and_then(|d| d.outcome(id)));
                let mut text = format!(
                    "arr {}{}  slew {}{}",
                    m(Field::Arrival),
                    ps(c.arrival_ps),
                    m(Field::Slew),
                    ps(c.slew_ps)
                );
                if s.decision(Field::OutArrival).is_some() {
                    text += &format!("  out {}", m(Field::OutArrival));
                }
                text
            }
            2 => match s.states.as_slice() {
                [] => format!("{} choice(s) made", s.decisions.len()),
                [one] => {
                    let syn = if s.is_real_pair(one.arrival_ps, one.slew_ps) {
                        ""
                    } else {
                        "  SYNTHETIC"
                    };
                    format!(
                        "({}, {}) → INV  R {}{syn}",
                        ps(one.arrival_ps),
                        ps(one.slew_ps),
                        vs(one.required_ps)
                    )
                }
                many => format!("{} states → INV", many.len()),
            },
            _ => format!(
                "arr {}  slack {}",
                vs(s.worst_arrival()),
                slack_vs(s.worst_slack())
            ),
        }
    }

    /// The current step, its formula and where its first operand came from.
    fn step_lines(&self) -> Vec<String> {
        let n = self.len();
        let Some(i) = self.cursor.checked_sub(1) else {
            return vec![format!("Step 0/{n}: nothing computed yet (n steps)")];
        };
        let mut out = vec![format!("Step {}/{n}: {}", self.cursor, self.describe_at(i))];
        out.push(match self.sources(i).first() {
            Some(&src) => format!("  Why? w → step {} ({})", src + 1, self.short(src)),
            None => "  Why? scenario input: nothing earlier".into(),
        });
        let Some(d) = &self.dag else { return out };
        let ev = &d.events[i];
        let name = |p: &PinId| d.pins[p.index()].name;
        let queue: Vec<&str> = ev.ready_queue.iter().map(name).collect();
        let waits: Vec<String> = (ev.remaining.iter())
            .map(|(p, r)| format!("{} waits {r}", name(p)))
            .collect();
        if !waits.is_empty() {
            out.push(format!(
                "  Kahn: {} · ready [{}]",
                waits.join(", "),
                queue.join(" ")
            ));
        }
        out
    }

    /// Event `i`'s text; the hidden step's result is masked.
    fn describe_at(&self, i: usize) -> String {
        let text = match &self.dag {
            Some(d) => dag_describe(d, i),
            None => self.describe(&self.run.events[i]),
        };
        match self.predict_hidden && i + 1 == self.cursor {
            true => mask(&text),
            false => text,
        }
    }

    fn inspector_lines(&self) -> Vec<Line<'static>> {
        if let Some((d, s)) = self.dag_view() {
            return self.dag_inspector_lines(d, s);
        }
        let s = self.snapshot();
        let mut out = self.step_lines();
        out.push(String::new());
        out.push(format!(
            "Pin {}: {}",
            PINS[self.selection],
            self.pin_summary(self.selection)
        ));
        if let Some(state) = s.selected_state().filter(|_| self.selection >= 2) {
            let from = |id| {
                self.run
                    .last()
                    .candidate(id)
                    .map_or(0, |c| c.from_event + 1)
            };
            let (a, b) = (state.arrival_src, state.slew_src);
            out.push(format!(
                "  arrival from {} (1 → step {}) · slew from {} (2 → step {})",
                self.name(a),
                from(a),
                self.name(b),
                from(b)
            ));
            if s.is_synthetic_combo() {
                out.push(format!(
                    "  SYNTHETIC: no real row holds ({}, {})",
                    ps(state.arrival_ps),
                    ps(state.slew_ps)
                ));
            }
        }
        out.push(format!(
            "  R(out) {} ps · worst slack {}",
            ps(self.run.required_out_ps),
            slack_vs(s.worst_slack())
        ));
        let reference = match self.predict_hidden {
            true => "???".into(),
            false => ps(self.run.reference_worst_ps),
        };
        out.push(format!(
            "fwd / inv_evals: {}/{} · full-example worst {reference} ps (reference, not counted)",
            s.forwarded_states, s.inv_evals,
        ));
        if self.show_why_not {
            out.push(String::new());
            out.extend(self.why_not_lines());
        } else {
            out.push("y: Why not? per-field drop reasons".into());
        }
        out.into_iter().map(Line::from).collect()
    }

    fn why_not_lines(&self) -> Vec<String> {
        let s = self.snapshot();
        let ids: Vec<CandidateId> = match self.selection {
            pin @ (0 | 1) => vec![CandidateId(pin as u8)],
            _ => s.candidates.iter().map(|c| c.id).collect(),
        };
        let mut out = Vec::new();
        for id in ids {
            out.push(format!("Why not {}?", self.name(id)));
            let name = |id| self.name(id).to_string();
            let reasons: Vec<String> = s
                .decisions
                .iter()
                .filter_map(|d| {
                    d.outcome(id).map(|o| {
                        format!(
                            "  {}: {} {}",
                            field_name(d.field),
                            mark(Some(o)),
                            reason(d, id, o, name)
                        )
                    })
                })
                .collect();
            if reasons.is_empty() {
                out.push("  no choice made yet at this step".into());
            }
            out.extend(reasons);
        }
        out
    }

    fn candidate_lines(&self) -> Vec<Line<'static>> {
        let s = self.snapshot();
        let mut lines = vec![Line::from(format!(
            "  {:<6}{:<10}{:<10}{:<10}{:<10}slack",
            "", "arrival", "slew", "out arr", "R(merge)"
        ))];
        for (i, row) in self.run.last().candidates.iter().enumerate() {
            let text = match s.candidate(row.id) {
                None => format!(
                    "{} {} ↑  (reaches merge at step {})",
                    sel(i == self.selection),
                    row.name,
                    row.from_event + 1
                ),
                Some(c) => {
                    let m = |f| mark(s.decision(f).and_then(|d| d.outcome(c.id)));
                    let own = s
                        .states
                        .iter()
                        .find(|p| p.arrival_src == c.id && p.slew_src == c.id);
                    let out = match (
                        own,
                        s.decision(Field::OutArrival).and_then(|d| d.outcome(c.id)),
                    ) {
                        (_, Some(FieldOutcome::ExcludedFromSubset)) => "[x]excl".into(),
                        (Some(p), o) => format!("{}{}", mark(o), vs(p.out_arrival_ps)),
                        (None, _) => "—".into(),
                    };
                    let (req, slack) = own.map_or(("—".into(), "—".into()), |p| {
                        (vs(p.required_ps), slack_vs(p.slack_ps))
                    });
                    format!(
                        "{} {:<4}{:<10}{:<10}{:<10}{:<10}{slack}",
                        sel(i == self.selection),
                        format!("{} ↑", c.name),
                        format!("{}{}", m(Field::Arrival), ps(c.arrival_ps)),
                        format!("{}{}", m(Field::Slew), ps(c.slew_ps)),
                        out,
                        req
                    )
                }
            };
            lines.push(styled(text, i == self.selection));
        }
        if let Some(p) = s.selected_state().filter(|_| s.is_synthetic_combo()) {
            let text = format!(
                "{} SYNTHETIC ({}, {})  arr←{} slew←{}  out {}  R {}  slack {}",
                sel(self.selection == 2),
                ps(p.arrival_ps),
                ps(p.slew_ps),
                self.name(p.arrival_src),
                self.name(p.slew_src),
                vs(p.out_arrival_ps),
                vs(p.required_ps),
                slack_vs(p.slack_ps)
            );
            lines.push(styled(text, self.selection == 2));
        }
        lines
    }

    /// Final results of all three modes over the current inputs.
    fn compare_lines(&self) -> Vec<Line<'static>> {
        let runs: Vec<Run> = AnalysisMode::ALL
            .iter()
            .map(|&m| merge_run(m, &self.run.overrides))
            .collect();
        let row = |label: &str, f: &dyn Fn(&Run) -> String| {
            let cells: String = runs.iter().map(|r| format!("{:<17}", f(r))).collect();
            Line::from(format!("{label:<16}{cells}"))
        };
        let names = ["GBA", "PBA all", "PBA worst-arr"];
        let name = |r: &Run| names[r.mode as usize];
        vec![
            row("final results", &|r| match r.mode == self.run.mode {
                true => format!("[*]{}", name(r)),
                false => name(r).into(),
            }),
            row("worst arrival", &|r| vs(r.last().worst_arrival())),
            row("worst slack", &|r| slack_vs(r.last().worst_slack())),
            row("synthetic", &|r| {
                let syn = r.last().is_synthetic_combo();
                (if syn { "SYNTHETIC" } else { "no" }).into()
            }),
            row("fwd/inv_evals", &|r| {
                format!("{}/{}", r.last().forwarded_states, r.last().inv_evals)
            }),
            row("full-ex. worst", &|r| ps(r.reference_worst_ps)),
        ]
    }

    /// The steps up to the cursor, newest (current, marked) first so it
    /// stays in view.
    fn trace_lines(&self) -> Vec<Line<'static>> {
        if self.cursor == 0 {
            return vec!["(no steps yet: n steps forward)".into()];
        }
        (0..self.cursor)
            .rev()
            .map(|i| {
                let from: Vec<String> = (self.sources(i).iter())
                    .map(|s| format!("#{}", s + 1))
                    .collect();
                let current = i + 1 == self.cursor;
                let mark = if current { "▶" } else { " " };
                let text = format!("{mark}#{:<2} {}", i + 1, self.describe_at(i));
                let text = match from.is_empty() {
                    true => text,
                    false => format!("{text}  ← {}", from.join(",")),
                };
                styled(text, current)
            })
            .collect()
    }

    fn footer(&self) -> String {
        match &self.edit {
            Some(EditState {
                error: Some(err), ..
            }) => {
                format!("✗ {err} · Enter retry · Esc cancel · Del default")
            }
            Some(e) => {
                let off = match self.keys()[e.field] == OverrideKey::ReqDPs {
                    true => " or off",
                    false => "",
                };
                format!("type 0-9 . -{off} · ↑↓/Tab field · Enter apply · Esc cancel · Del default")
            }
            None if self.run_to => "Run to: 1 next merge · 2 first violation · 3 selected pin update · 4 first A/B divergence · Esc cancel".into(),
            None => {
                let note = self.note.as_ref().map_or(String::new(), |n| format!("{n} · "));
                let sources = if self.dag.is_none() && self.snapshot().is_synthetic_combo() {
                    "1/2 sources · "
                } else {
                    ""
                };
                format!(
                    "{note}n/→ step · p/← back · r rewind · R reset · m mode · e edit · w why · {sources}y why-not · c compare · a pin A · b diff · d 1st diff · g run to · P predict · [ ] tab · ↑↓ pin · Tab focus · q quit"
                )
            }
        }
    }

    /// Formula, substitution and result of one step.
    fn describe(&self, ev: &TraceEvent) -> String {
        let tag = |state: usize| {
            let p = &self.run.last().states[state];
            match p.arrival_src == p.slew_src {
                true => format!("[{}]", self.name(p.arrival_src)),
                false => format!(
                    "[arr {}, slew {}]",
                    self.name(p.arrival_src),
                    self.name(p.slew_src)
                ),
            }
        };
        match ev.kind {
            EventKind::Input(ref c) => format!(
                "{} ↑ reaches merge: arrival {} ps, slew {} ps (input)",
                c.name,
                ps(c.arrival_ps),
                ps(c.slew_ps)
            ),
            EventKind::Select(ref d) => {
                let what = match (d.field, self.run.mode) {
                    (Field::Arrival, AnalysisMode::PbaWorstArrivalOnly) => "worst-arrival subset",
                    (f, _) => field_name(f),
                };
                let args: Vec<String> = d
                    .operands
                    .iter()
                    .map(|&(id, v)| format!("{} {}", self.name(id), ps(v)))
                    .collect();
                let mut text = format!(
                    "{what} = max({}) = {} ps ← {}",
                    args.join(", "),
                    ps(d.value_ps()),
                    self.name(d.winner)
                );
                for &(id, o) in &d.outcomes {
                    match o {
                        FieldOutcome::TiedNotRepresentative => {
                            text += &format!(" [=] {} tied", self.name(id))
                        }
                        FieldOutcome::ExcludedFromSubset => {
                            text += &format!(" [x] {} excluded by subset", self.name(id))
                        }
                        _ => {}
                    }
                }
                text
            }
            EventKind::Forward {
                state,
                arrival_ps,
                slew_ps,
                ..
            } => {
                let syn = if self.run.last().is_real_pair(arrival_ps, slew_ps) {
                    ""
                } else {
                    " SYNTHETIC"
                };
                format!(
                    "{} merge → INV: ({}, {}){syn}",
                    tag(state),
                    ps(arrival_ps),
                    ps(slew_ps)
                )
            }
            EventKind::InvDelay {
                state,
                slew_ps,
                delay_ps,
            } => {
                format!(
                    "{} INV delay = 20 + 0.5 × slew = 20 + 0.5 × {} = {} ps",
                    tag(state),
                    ps(slew_ps),
                    ps(delay_ps)
                )
            }
            EventKind::OutArrival {
                state,
                arrival_ps,
                delay_ps,
                out_ps,
            } => {
                format!(
                    "{} out ↓ arrival = arrival + delay = {} + {} = {} ps",
                    tag(state),
                    ps(arrival_ps),
                    ps(delay_ps),
                    ps(out_ps)
                )
            }
            EventKind::Required {
                state,
                required_out_ps,
                delay_ps,
                required_ps,
            } => format!(
                "{} R(merge) = R(out) − delay = {} − {} = {} ps",
                tag(state),
                ps(required_out_ps),
                ps(delay_ps),
                ps(required_ps)
            ),
            EventKind::Slack {
                state,
                required_ps,
                arrival_ps,
                slack_ps,
            } => format!(
                "{} slack = R − arrival = {} − {} = {}",
                tag(state),
                ps(required_ps),
                ps(arrival_ps),
                slack_text(slack_ps)
            ),
        }
    }

    /// A step's first words, for `Why?` hints.
    fn short(&self, event: usize) -> String {
        let text = self.describe_at(event);
        text.split(" =")
            .next()
            .unwrap_or_default()
            .split(':')
            .next()
            .unwrap_or_default()
            .to_string()
    }

    fn name(&self, id: CandidateId) -> &'static str {
        self.run.last().candidate(id).map_or("?", |c| c.name)
    }
}

/// The `prop-dag` and `nldm` panes.
impl PlaygroundApp {
    fn dag_graph_lines(&self, d: &DagRun, s: &DagSnapshot) -> Vec<Line<'static>> {
        let arg = |k| self.arg(k);
        let mut lines: Vec<String> = match self.scenario.id {
            "prop-dag" => {
                let (op, slack) = match d.check {
                    Check::Setup => ("max", "R − A"),
                    Check::Hold => ("min", "A − R"),
                };
                vec![
                    "S ─200→ A ─300→ B ─300─┐".into(),
                    format!("└────800────→ C ─{:─<6}┴→ D", arg(OverrideKey::CdDelayPs)),
                    format!(
                        "{} at D: R(D) {} · slack = {slack}",
                        d.mode_label,
                        arg(OverrideKey::ReqDPs)
                    ),
                    format!("max = min delay: only the operator ({op}) differs"),
                ]
            }
            _ => {
                let (s1, l1) = (arg(OverrideKey::InSlewPs), arg(OverrideKey::Load1Ff));
                match d.pins.len() {
                    2 => vec![
                        format!("IN ─NLDM(slew {s1}, load {l1})→ OUT"),
                        format!("{}: one lookup, 4 corners, 1 arc_eval", d.mode_label),
                    ],
                    _ => vec![
                        format!(
                            "IN ─NLDM(load1 {l1})→ N1 ─NLDM(load2 {})→ OUT",
                            arg(OverrideKey::Load2Ff)
                        ),
                        "IN ─fixed 50 ps──────────────→ OUT".into(),
                        format!("in.slew {s1}: N1's out slew feeds stage 2"),
                    ],
                }
            }
        };
        lines.push(String::new());
        let mut lines: Vec<Line> = lines.into_iter().map(Line::from).collect();
        for (i, pin) in d.pins.iter().enumerate() {
            let text = format!(
                "{} {:<4}{}",
                sel(i == self.selection),
                pin.name,
                dag_pin_summary(&s.pins[i])
            );
            lines.push(styled(text, i == self.selection));
        }
        let queue: Vec<&str> = s
            .ready_queue
            .iter()
            .map(|p| d.pins[p.index()].name)
            .collect();
        lines.push(format!("ready [{}] · arc_evals {}", queue.join(" "), s.arc_evals).into());
        let end = endpoint(d);
        for st in &s.pins[end].states {
            let Some(path) = &st.path else { continue };
            let mut text = format!("{} path {}", d.pins[end].name, path_text(d, path));
            for &tie in st.arrival_pick.iter().flat_map(|p| &p.ties) {
                let c = &s.pins[end].candidates[usize::from(tie.0)];
                text += &format!(" [=] {}", path_text(d, &c.path));
            }
            lines.push(text.into());
        }
        lines
    }

    fn dag_inspector_lines(&self, d: &DagRun, s: &DagSnapshot) -> Vec<Line<'static>> {
        let mut out = self.step_lines();
        out.push(String::new());
        let (pin, view) = (&d.pins[self.selection], &s.pins[self.selection]);
        out.push(format!(
            "Pin {} ({:?}): {}",
            pin.name,
            pin.kind,
            dag_pin_summary(view)
        ));
        let event = |p: &Option<FieldDecision>| {
            let c = p
                .as_ref()
                .map(|p| &view.candidates[usize::from(p.winner.0)]);
            c.map_or(String::new(), |c| {
                format!(" ← {} (step {})", path_text(d, &c.path), c.event + 1)
            })
        };
        for (st, edge) in view.states.iter().zip(Edge::ALL) {
            if st.arrival_pick.is_some() {
                out.push(format!(
                    "  {} arrival{} · slew {}",
                    arrow(edge),
                    event(&st.arrival_pick),
                    vs(st.slew)
                ));
            }
        }
        out.extend(nldm_lines(d, view));
        if self.show_why_not {
            for c in &view.candidates {
                let pick = &view.states[c.edge as usize].arrival_pick;
                let Some((p, o)) = pick.as_ref().and_then(|p| Some((p, p.outcome(c.id)?))) else {
                    continue;
                };
                let name = |id: CandidateId| path_text(d, &view.candidates[usize::from(id.0)].path);
                out.push(format!(
                    "Why not {}? {} {}",
                    path_text(d, &c.path),
                    mark(Some(o)),
                    reason(p, c.id, o, name)
                ));
            }
        } else {
            out.push("y: Why not? per-candidate drop reasons".into());
        }
        out.into_iter().map(Line::from).collect()
    }

    fn dag_candidate_lines(&self, d: &DagRun, s: &DagSnapshot) -> Vec<Line<'static>> {
        let view = &s.pins[self.selection];
        let mut lines = vec![Line::from(format!(
            "candidates at {}: in arrival + delay = arrival · slew",
            d.pins[self.selection].name
        ))];
        if view.candidates.is_empty() {
            lines.push("  none yet (a launch pin, or its fan-in is not settled)".into());
        }
        for c in &view.candidates {
            let st = &view.states[c.edge as usize];
            let m = |p: &Option<FieldDecision>| mark(p.as_ref().and_then(|p| p.outcome(c.id)));
            let what = match c.active {
                false => "inactive under the fixed condition: not evaluated".into(),
                true => format!(
                    "{} + {} = {}{} · slew {}{}",
                    vs(c.in_arrival),
                    vs(c.delay),
                    m(&st.arrival_pick),
                    vs(c.arrival),
                    m(&st.slew_pick),
                    vs(c.slew)
                ),
            };
            let head = format!(
                "{} {}→{}",
                path_text(d, &c.path),
                arrow(c.from_edge),
                arrow(c.edge)
            );
            lines.push(format!("  {head}: {what}").into());
        }
        lines
    }

    /// Endpoint results of every mode over the current inputs.
    fn dag_compare_lines(&self, d: &DagRun) -> Vec<Line<'static>> {
        let id = self.scenario.id;
        let mut lines = vec![Line::from("final results at the endpoint, every mode:")];
        for (m, label) in modes(id).iter().enumerate() {
            let Some(r) = dag_run(id, m, &d.overrides) else {
                continue;
            };
            let end = &r.last().pins[endpoint(&r)];
            let st = (end.states.iter()).find(|s| s.arrival != ValueState::NoPath);
            let st = st.unwrap_or(&end.states[0]);
            let star = if *label == d.mode_label { "[*]" } else { "" };
            let path = st.path.as_ref().map_or("—".into(), |p| path_text(&r, p));
            lines.push(Line::from(format!(
                "{star}{label}: arr {} · R {} · slack {} · {path} · arc_evals {}",
                vs(st.arrival),
                vs(st.required),
                slack_vs(st.slack),
                r.last().arc_evals
            )));
        }
        lines
    }

    fn diff_lines(&self) -> Vec<Line<'static>> {
        let Some(report) = self.diff() else {
            return vec![
                "no Pin A: a pins the active run; then e edit or m mode, and B is the active run"
                    .into(),
            ];
        };
        let mut lines = Vec::new();
        if let Some((a, b)) = report.mode {
            lines.push(format!("mode differs: A {a} · B {b}"));
        }
        let step = |s: Option<EventId>| s.map_or("—".into(), |s| format!("#{}", s + 1));
        match report.entries.first() {
            None => lines.push("A and B agree: 0 differences".into()),
            Some(e) => lines.push(format!(
                "{} differences · First Divergence (d): {}",
                report.entries.len(),
                self.entry_text(e)
            )),
        }
        for e in &report.entries {
            let (a, b) = (step(e.a_step), step(e.b_step));
            lines.push(format!(
                "{:?} · {} · A {a} B {b}",
                e.phase,
                self.entry_text(e)
            ));
        }
        lines.into_iter().map(Line::from).collect()
    }

    /// `site field: A value → B value`, each side named from its own run.
    fn entry_text(&self, e: &DiffEntry) -> String {
        let (b, Some(a)) = (self.active(), &self.pinned_a) else {
            return String::new();
        };
        let run = if e.b_value.is_some() { &b } else { a };
        let site = match &e.site {
            Site::Input(k) => k.label().to_string(),
            Site::Candidate { pin, key } => {
                format!("{} {}", pin_name(run, *pin), key_text(run, key))
            }
            Site::Pin { pin, edge, check } => {
                format!("{} {} {check:?}", pin_name(run, *pin), arrow(*edge))
            }
        };
        let a_text = diff_value(a, &e.a_value);
        format!(
            "{site} {:?}: {a_text} → {}",
            e.field,
            diff_value(&b, &e.b_value)
        )
    }
}

/// The pin `prop-dag` and `nldm` check and open on.
fn endpoint(d: &DagRun) -> usize {
    d.topo_order.last().map_or(d.pins.len() - 1, |p| p.index())
}

fn dag_pin_summary(v: &PinView) -> String {
    if !v.settled && v.states[0].arrival == ValueState::Uncomputed {
        return match v.remaining {
            0 => format!("ready · {} cand", v.candidates.len()),
            n => format!("waits for {n}"),
        };
    }
    let parts: Vec<String> = (v.states.iter().zip(Edge::ALL))
        .filter(|(st, _)| st.arrival != ValueState::NoPath)
        .map(|(st, edge)| match st.required {
            ValueState::Uncomputed => format!("{} {}", arrow(edge), vs(st.arrival)),
            r => format!(
                "{} {} R {} {}",
                arrow(edge),
                vs(st.arrival),
                vs(r),
                slack_vs(st.slack)
            ),
        })
        .collect();
    match parts.is_empty() {
        true => "NO PATH".into(),
        false => parts.join(" · "),
    }
}

/// `S→A→B→D`, with any arc condition.
fn path_text(d: &DagRun, path: &PathId) -> String {
    let mut text = d.pins[path.origin.index()].name.to_string();
    for &(arc, _, cond) in &path.hops {
        text += "→";
        text += d.pins[d.arcs[usize::from(arc.0)].to.index()].name;
        if let Some(c) = cond {
            text += &format!("(cond {c})");
        }
    }
    text
}

fn pin_name(run: &ScenarioRun, pin: PinId) -> &'static str {
    match run {
        ScenarioRun::Merge(_) => PINS[pin.index()],
        ScenarioRun::Dag(d) => d.pins[pin.index()].name,
    }
}

fn key_text(run: &ScenarioRun, key: &CandKey) -> String {
    match (key, run) {
        (CandKey::Merge { arrival, slew }, _) if arrival == slew => {
            format!("[{}]", PINS[usize::from(arrival.0)])
        }
        (CandKey::Merge { arrival, slew }, _) => format!(
            "[arr {}, slew {}]",
            PINS[usize::from(arrival.0)],
            PINS[usize::from(slew.0)]
        ),
        (CandKey::Path(p), ScenarioRun::Dag(d)) => path_text(d, p),
        (CandKey::Path(_), ScenarioRun::Merge(_)) => "?".into(),
    }
}

fn diff_value(run: &ScenarioRun, v: &Option<DiffValue>) -> String {
    match v {
        None => "absent".into(),
        Some(DiffValue::State(s)) => vs(*s),
        Some(DiffValue::Active(on)) => (if *on { "active" } else { "inactive" }).into(),
        Some(DiffValue::Coords { row, col, u, v }) => {
            format!("row {row} col {col} u {} v {}", ps(*u), ps(*v))
        }
        Some(DiffValue::Winner { winner, ties }) => {
            let tied: Vec<String> = ties
                .iter()
                .map(|t| format!(" [=] {}", key_text(run, t)))
                .collect();
            format!("{}{}", key_text(run, winner), tied.concat())
        }
    }
}

/// The selected pin's latest NLDM lookup: the table with its 4 bracketing
/// corners in `[ ]`, then the interpolation.
fn nldm_lines(d: &DagRun, v: &PinView) -> Vec<String> {
    let found = v
        .candidates
        .iter()
        .rev()
        .find_map(|c| Some((c, c.nldm.as_ref()?)));
    let Some((c, e)) = found else {
        return Vec::new();
    };
    let Some(DelaySpec::Nldm(t)) = &d.arcs[usize::from(c.arc.0)].delay else {
        return Vec::new();
    };
    let cell = |x: f64, hit: bool| match hit {
        true => format!("{:>7}", format!("[{}]", ps(x))),
        false => format!("{:>7}", ps(x)),
    };
    let loads: String = t.load_axis_ff.iter().map(|&l| cell(l, false)).collect();
    let mut out = vec![
        format!(
            "NLDM {}: slew {} (rows) × load {} (cols)",
            path_text(d, &c.path),
            ps(e.slew_ps),
            ps(e.load_ff)
        ),
        format!("{:>9}{loads}", "slew\\load"),
    ];
    for (r, row) in t.delay_ps.iter().enumerate() {
        let near = |i: usize, lo: usize| i == lo || i == lo + 1;
        let cells: String = (row.iter().enumerate())
            .map(|(k, &x)| cell(x, near(r, e.row) && near(k, e.col)))
            .collect();
        out.push(format!("{:>9}{cells}", ps(t.slew_axis_ps[r])));
    }
    let (s, l) = (&t.slew_axis_ps, &t.load_axis_ff);
    let [c00, c01, c10, c11] = e.corners.map(ps);
    out.extend([
        format!(
            "u = ({} − {}) / ({} − {}) = {} · v = ({} − {}) / ({} − {}) = {}",
            ps(e.slew_ps),
            ps(s[e.row]),
            ps(s[e.row + 1]),
            ps(s[e.row]),
            ps(e.u),
            ps(e.load_ff),
            ps(l[e.col]),
            ps(l[e.col + 1]),
            ps(l[e.col]),
            ps(e.v)
        ),
        format!(
            "row lo = {c00} + v × ({c01} − {c00}) = {} · row hi = {c10} + v × ({c11} − {c10}) = {}",
            ps(e.row_lo),
            ps(e.row_hi)
        ),
        format!(
            "delay = row lo + u × (row hi − row lo) = {} ps · out slew {}",
            ps(e.delay_ps),
            vs(e.out_slew)
        ),
    ]);
    out
}

/// Formula, substitution and result of DAG event `i`.
fn dag_describe(d: &DagRun, i: usize) -> String {
    let name = |p: PinId| d.pins[p.index()].name;
    let after = &d.snapshots[i + 1];
    match &d.events[i].kind {
        DagEventKind::Input {
            key,
            value,
            overridden,
        } => {
            let from = if *overridden {
                "override"
            } else {
                "scenario default"
            };
            format!("{} = {} ({from})", key.label(), vs(*value))
        }
        DagEventKind::ArcEval { pin, cand: c } => {
            let from = name(d.arcs[usize::from(c.arc.0)].from);
            let head = format!(
                "{from}→{} {}→{}",
                name(*pin),
                arrow(c.from_edge),
                arrow(c.edge)
            );
            match (&c.nldm, c.active) {
                (_, false) => format!("{head}: inactive under the fixed condition: not evaluated"),
                (Some(e), _) => format!(
                    "{head}: delay = NLDM(slew {}, load {}) = {} · arrival = {} + {} = {} · slew {}",
                    ps(e.slew_ps),
                    ps(e.load_ff),
                    ps(e.delay_ps),
                    vs(c.in_arrival),
                    ps(e.delay_ps),
                    vs(c.arrival),
                    vs(c.slew)
                ),
                (None, _) => format!(
                    "{head}: arrival = {} + {} = {}",
                    vs(c.in_arrival),
                    vs(c.delay),
                    vs(c.arrival)
                ),
            }
        }
        DagEventKind::Settle { pin, states } => {
            let op = if d.check == Check::Setup {
                "max"
            } else {
                "min"
            };
            let cands = &after.pins[pin.index()].candidates;
            let via =
                |id: CandidateId| name(d.arcs[usize::from(cands[usize::from(id.0)].arc.0)].from);
            let parts: Vec<String> = (states.iter().zip(Edge::ALL))
                .filter(|(st, _)| st.arrival != ValueState::NoPath)
                .map(|(st, edge)| match &st.arrival_pick {
                    Some(p) if p.operands.len() > 1 => {
                        let args: Vec<String> = (p.operands.iter())
                            .map(|&(id, v)| format!("{} {}", via(id), ps(v)))
                            .collect();
                        let tied: String = p
                            .ties
                            .iter()
                            .map(|&t| format!(" [=] {} tied", via(t)))
                            .collect();
                        format!(
                            "{} arrival = {op}({}) = {} ← {}{tied}",
                            arrow(edge),
                            args.join(", "),
                            vs(st.arrival),
                            via(p.winner)
                        )
                    }
                    _ => format!("{} arrival = {}", arrow(edge), vs(st.arrival)),
                })
                .collect();
            match parts.is_empty() {
                true => format!("{} settles: NO PATH reaches it", name(*pin)),
                false => format!("{} settles: {}", name(*pin), parts.join(" · ")),
            }
        }
        DagEventKind::Required {
            pin,
            edge,
            terms,
            required,
            slack,
            ..
        } => {
            let arrival = after.pins[pin.index()].states[*edge as usize].arrival;
            let r = match (d.pins[pin.index()].required_ps, terms.as_slice()) {
                (None, [_, ..]) => {
                    let op = if d.check == Check::Setup {
                        "min"
                    } else {
                        "max"
                    };
                    let args: Vec<String> = (terms.iter())
                        .map(|t| format!("R({}) − {}", name(t.pin), ps(t.delay_ps)))
                        .collect();
                    format!("{op}({}) = {}", args.join(", "), vs(*required))
                }
                (Some(_), _) => format!("{} (constraint)", vs(*required)),
                (None, []) => vs(*required),
            };
            let s = match (*required, arrival) {
                (ValueState::Value(r), ValueState::Value(a)) if d.check == Check::Setup => {
                    format!(
                        "slack = R − A = {} − {} = {}",
                        ps(r),
                        ps(a),
                        slack_vs(*slack)
                    )
                }
                (ValueState::Value(r), ValueState::Value(a)) => {
                    format!(
                        "slack = A − R = {} − {} = {}",
                        ps(a),
                        ps(r),
                        slack_vs(*slack)
                    )
                }
                _ => format!("slack {}", slack_vs(*slack)),
            };
            format!("R({}) {} = {r} · {s}", name(*pin), arrow(*edge))
        }
        DagEventKind::Unscheduled { pins, reason } => {
            let names: Vec<&str> = pins.iter().map(|&p| name(p)).collect();
            format!("{} never ready: {reason}, UNSUPPORTED", names.join(", "))
        }
    }
}

/// The pin an event's result belongs to.
fn pin_of(kind: &EventKind) -> usize {
    match kind {
        EventKind::Input(c) => usize::from(c.id.0),
        EventKind::Select(d) if d.field != Field::OutArrival => 2,
        EventKind::Forward { .. } | EventKind::Required { .. } | EventKind::Slack { .. } => 2,
        _ => OUT_PIN,
    }
}

fn pane(frame: &mut Frame, area: Rect, title: &str, focused: bool, lines: Vec<Line<'static>>) {
    let (title, border) = match focused {
        true => (
            format!("▶{title}"),
            Style::new().add_modifier(Modifier::BOLD),
        ),
        false => (title.to_string(), Style::new()),
    };
    let block = Block::new()
        .borders(Borders::ALL)
        .border_style(border)
        .title(title);
    let text = Paragraph::new(lines).block(block);
    frame.render_widget(text.wrap(Wrap { trim: false }), area);
}

fn styled(text: String, selected: bool) -> Line<'static> {
    let line = Line::from(text);
    if selected {
        line.style(Style::new().add_modifier(Modifier::REVERSED))
    } else {
        line
    }
}

fn sel(selected: bool) -> &'static str {
    if selected { ">" } else { " " }
}

fn field_name(field: Field) -> &'static str {
    match field {
        Field::Arrival => "merge arrival",
        Field::Slew => "merge slew",
        Field::OutArrival => "worst out arrival",
        Field::Required => "required",
    }
}

/// Why candidate `id` got `outcome` in choice `d`.
fn reason(
    d: &FieldDecision,
    id: CandidateId,
    outcome: FieldOutcome,
    name: impl Fn(CandidateId) -> String,
) -> String {
    let mine = (d.operands.iter())
        .find(|(c, _)| *c == id)
        .map_or(f64::NAN, |&(_, v)| v);
    let (best, winner) = (ps(d.value_ps()), name(d.winner));
    match outcome {
        FieldOutcome::Selected => format!("selected: {} is the worst", ps(mine)),
        FieldOutcome::TiedNotRepresentative => {
            format!("tied at {best}; {winner} represents (lower id)")
        }
        FieldOutcome::NotWorstMax => format!("not worst: {} < max {best} ({winner})", ps(mine)),
        FieldOutcome::NotWorstMin => format!("not worst: {} > min {best} ({winner})", ps(mine)),
        FieldOutcome::ExcludedFromSubset => {
            "excluded by input-arrival subset (never forwarded)".into()
        }
        FieldOutcome::InactiveCondition => "inactive: its condition is not the fixed one".into(),
    }
}

/// What the Compare and A↔B Diff tabs show while `P` hides a result.
const HIDDEN: &str = "??? hidden while predicting: P reveals";

/// A step's text up to its result, which becomes `???`.
fn mask(text: &str) -> String {
    match (text.find(" = "), text.find(": ")) {
        (Some(i), _) => format!("{}???", &text[..i + 3]),
        (None, Some(i)) => format!("{}???", &text[..i + 2]),
        (None, None) => format!("{text} ???"),
    }
}

fn arrow(edge: Edge) -> &'static str {
    match edge {
        Edge::Rise => "↑",
        Edge::Fall => "↓",
    }
}

fn unit(key: OverrideKey) -> &'static str {
    match key {
        OverrideKey::Load1Ff | OverrideKey::Load2Ff => "fF",
        _ => "ps",
    }
}

/// `[*]` worst, `[=]` tied, `[x]` dropped: never colour alone.
fn mark(outcome: Option<FieldOutcome>) -> &'static str {
    match outcome {
        None => "",
        Some(FieldOutcome::Selected) => "[*]",
        Some(FieldOutcome::TiedNotRepresentative) => "[=]",
        Some(_) => "[x]",
    }
}

/// `v` in ps, at most three decimals, trailing zeros dropped.
fn ps(v: f64) -> String {
    let text = format!("{:.3}", normalize(v));
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn vs(v: ValueState) -> String {
    match v {
        ValueState::Value(x) => ps(x),
        ValueState::Uncomputed => "—".into(),
        ValueState::NoPath => "NO PATH".into(),
        ValueState::Unconstrained => "UNCONSTRAINED".into(),
        ValueState::OutOfRange {
            axis,
            value,
            min,
            max,
        } => format!(
            "OUT OF RANGE {axis} {} ∉ [{}, {}]",
            ps(value),
            ps(min),
            ps(max)
        ),
        ValueState::Unsupported(why) => format!("UNSUPPORTED ({why})"),
    }
}

/// Met only for a slack that is not below zero, however small.
fn slack_text(v: f64) -> String {
    match v >= 0.0 {
        true => format!("+{} MET", ps(v)),
        false => format!("{} VIOLATED", ps(v)),
    }
}

fn slack_vs(v: ValueState) -> String {
    v.get().map_or_else(|| vs(v), slack_text)
}
