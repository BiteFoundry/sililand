//! `sililand play`: steps through one built-in STA playground [`Run`] event by
//! event. Everything drawn comes from `cursor` (`run.snapshots[cursor]` and
//! `run.events[..cursor]`), so stepping back and forth redraws the same screens.

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use sililand_playground::{
    AnalysisMode, CandidateId, EventKind, Field, FieldDecision, FieldOutcome, Override,
    OverrideKey, Overrides, Run, Scenario, Snapshot, TraceEvent, ValueState, input_value,
    merge_run, normalize,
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
}

const TABS: [BottomTab; 3] = [BottomTab::Candidates, BottomTab::Compare, BottomTab::Trace];

/// An input being typed after `e`.
#[derive(Clone, Debug, PartialEq)]
pub struct EditState {
    /// Index into [`OverrideKey::ALL`].
    pub field: usize,
    pub text: String,
    /// Why the last `Enter` was refused.
    pub error: Option<String>,
}

/// The playground's whole state, drivable without a terminal.
pub struct PlaygroundApp {
    pub scenario: &'static Scenario,
    pub run: Run,
    /// Events applied, `0..=run.events.len()`.
    pub cursor: usize,
    pub focus: PlayFocus,
    pub bottom_tab: BottomTab,
    /// Index of the selected pin: `A`, `B`, `merge`, `out`.
    pub selection: usize,
    pub show_why_not: bool,
    pub edit: Option<EditState>,
    pub should_quit: bool,
}

impl PlaygroundApp {
    pub fn new(scenario: &'static Scenario) -> Self {
        Self {
            scenario,
            run: merge_run(AnalysisMode::default(), &Overrides::new()),
            cursor: 0,
            focus: PlayFocus::Graph,
            bottom_tab: BottomTab::Candidates,
            selection: OUT_PIN,
            show_why_not: false,
            edit: None,
            should_quit: false,
        }
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.run.snapshots[self.cursor]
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
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.should_quit = true;
        } else if self.edit.is_some() {
            self.edit_key(key.code);
        } else {
            self.command_key(key.code);
        }
    }

    fn command_key(&mut self, code: KeyCode) {
        let tab = TABS.iter().position(|&t| t == self.bottom_tab).unwrap_or(0);
        match code {
            KeyCode::Char('n') | KeyCode::Right => {
                self.cursor = (self.cursor + 1).min(self.run.events.len());
            }
            KeyCode::Char('p') | KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Char('r') => self.cursor = 0,
            KeyCode::Char('R') => self.rebuild(self.run.mode, Overrides::new()),
            KeyCode::Char('m') => self.rebuild(self.run.mode.next(), self.run.overrides.clone()),
            KeyCode::Char('c') => self.bottom_tab = BottomTab::Compare,
            KeyCode::Tab => {
                self.focus = match self.focus {
                    PlayFocus::Graph => PlayFocus::Inspector,
                    PlayFocus::Inspector => PlayFocus::Bottom,
                    PlayFocus::Bottom => PlayFocus::Graph,
                }
            }
            KeyCode::Char('[') => self.bottom_tab = TABS[(tab + TABS.len() - 1) % TABS.len()],
            KeyCode::Char(']') => self.bottom_tab = TABS[(tab + 1) % TABS.len()],
            KeyCode::Up => self.selection = (self.selection + PINS.len() - 1) % PINS.len(),
            KeyCode::Down => self.selection = (self.selection + 1) % PINS.len(),
            KeyCode::Char('w') => {
                let step = self.cursor.checked_sub(1).map(|i| &self.run.events[i]);
                if let Some(&source) = step.and_then(|e| e.sources.first()) {
                    self.jump(source);
                }
            }
            KeyCode::Char(c @ ('1' | '2')) => {
                let state = self.snapshot().selected_state();
                let src = state.map(|s| if c == '1' { s.arrival_src } else { s.slew_src });
                let from = src.and_then(|id| self.run.last().candidate(id));
                if let Some(event) = from.map(|c| c.from_event) {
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
        self.selection = pin_of(&self.run.events[event].kind);
    }

    fn rebuild(&mut self, mode: AnalysisMode, overrides: Overrides) {
        self.run = merge_run(mode, &overrides);
        self.cursor = 0;
    }

    fn open_edit(&mut self, field: usize) {
        let value = input_value(&self.run.overrides, OverrideKey::ALL[field]);
        self.edit = Some(EditState {
            field,
            text: value.to_string(),
            error: None,
        });
    }

    /// Every key but `Ctrl+C` goes to the value being typed.
    fn edit_key(&mut self, code: KeyCode) {
        let Some(edit) = self.edit.as_mut() else {
            return;
        };
        let field = edit.field;
        let key = OverrideKey::ALL[field];
        let mut overrides = self.run.overrides.clone();
        match code {
            KeyCode::Char(c) if c.is_ascii_digit() || c == '.' || c == '-' => {
                edit.text.push(c);
                edit.error = None;
            }
            KeyCode::Backspace => _ = edit.text.pop(),
            KeyCode::Up => {
                self.open_edit((field + OverrideKey::ALL.len() - 1) % OverrideKey::ALL.len())
            }
            KeyCode::Down | KeyCode::Tab => self.open_edit((field + 1) % OverrideKey::ALL.len()),
            KeyCode::Esc => self.edit = None,
            KeyCode::Delete => {
                overrides.remove(&key);
                self.edit = None;
                self.rebuild(self.run.mode, overrides);
            }
            KeyCode::Enter => match edit.text.trim().parse::<f64>() {
                Ok(v) if v.is_finite() => {
                    overrides.insert(key, Override::Value(normalize(v)));
                    self.edit = None;
                    self.rebuild(self.run.mode, overrides);
                }
                _ => edit.error = Some(format!("`{}` is not a finite number of ps", edit.text)),
            },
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
        let lines = match self.bottom_tab {
            BottomTab::Candidates => self.candidate_lines(),
            BottomTab::Compare => self.compare_lines(),
            BottomTab::Trace => self.trace_lines(),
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
        let run = &self.run;
        let status = format!(
            "{} [MODEL] · {} · step {}/{} · ps / fF / Ω",
            self.scenario.id,
            run.mode.label(),
            self.cursor,
            run.events.len()
        );
        let inputs = match &self.edit {
            Some(e) => {
                let fields: Vec<String> = OverrideKey::ALL
                    .iter()
                    .enumerate()
                    .map(|(i, &k)| match i == e.field {
                        true => format!("{} [{}▌]", k.label(), e.text),
                        false => format!("{} {}", k.label(), ps(input_value(&run.overrides, k))),
                    })
                    .collect();
                format!("edit: {}", fields.join(" · "))
            }
            None if run.overrides.is_empty() => "overrides: none (scenario defaults)".into(),
            None => {
                let set: Vec<String> = run
                    .overrides
                    .iter()
                    .map(|(k, &Override::Value(v))| format!("{}={}", k.label(), ps(v)))
                    .collect();
                format!("overrides ({}): {}", set.len(), set.join(" · "))
            }
        };
        let question = format!("Q: {}", self.scenario.question);
        vec![status.into(), inputs.into(), question.into()]
    }

    fn graph_lines(&self) -> Vec<Line<'static>> {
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

    fn inspector_lines(&self) -> Vec<Line<'static>> {
        let s = self.snapshot();
        let mut out: Vec<String> = Vec::new();
        match self.cursor.checked_sub(1).map(|i| &self.run.events[i]) {
            None => out.push(format!(
                "Step 0/{}: nothing computed yet (n steps)",
                self.run.events.len()
            )),
            Some(ev) => {
                out.push(format!(
                    "Step {}/{}: {}",
                    self.cursor,
                    self.run.events.len(),
                    self.describe(ev)
                ));
                match ev.sources.first() {
                    Some(&src) => {
                        out.push(format!("  Why? w → step {} ({})", src + 1, self.short(src)))
                    }
                    None => out.push("  Why? scenario input: nothing earlier".into()),
                }
            }
        }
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
        out.push(format!(
            "fwd / inv_evals: {}/{} · full-example worst {} ps (reference, not counted)",
            s.forwarded_states,
            s.inv_evals,
            ps(self.run.reference_worst_ps)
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
            let reasons: Vec<String> = s
                .decisions
                .iter()
                .filter_map(|d| {
                    d.outcome(id).map(|o| {
                        format!(
                            "  {}: {} {}",
                            field_name(d.field),
                            mark(Some(o)),
                            self.reason(d, id, o)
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

    fn reason(&self, d: &FieldDecision, id: CandidateId, outcome: FieldOutcome) -> String {
        let mine = d
            .operands
            .iter()
            .find(|(c, _)| *c == id)
            .map_or(f64::NAN, |&(_, v)| v);
        let (best, winner) = (ps(d.value_ps()), self.name(d.winner));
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
        }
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
                let ev = &self.run.events[i];
                let from: Vec<String> = ev.sources.iter().map(|s| format!("#{}", s + 1)).collect();
                let current = i + 1 == self.cursor;
                let mark = if current { "▶" } else { " " };
                let text = format!("{mark}#{:<2} {}", i + 1, self.describe(ev));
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
            Some(_) => {
                "type 0-9 . - · ↑↓/Tab field · Enter apply · Esc cancel · Del default".into()
            }
            None => {
                let sources = if self.snapshot().is_synthetic_combo() {
                    "1/2 sources · "
                } else {
                    ""
                };
                format!(
                    "n/→ step · p/← back · r rewind · R reset · m mode · e edit · w why · {sources}y why-not · c compare · [ ] tab · ↑↓ pin · Tab focus · q quit"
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
        let text = self.describe(&self.run.events[event]);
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
    v.get().map_or("—".into(), ps)
}

/// Met only for a slack that is not below zero, however small.
fn slack_text(v: f64) -> String {
    match v >= 0.0 {
        true => format!("+{} MET", ps(v)),
        false => format!("{} VIOLATED", ps(v)),
    }
}

fn slack_vs(v: ValueState) -> String {
    v.get().map_or("—".into(), slack_text)
}
