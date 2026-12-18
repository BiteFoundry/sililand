//! The Help, Search, command palette, timing path and lab lesson picker
//! modals drawn over the panes.

use std::time::Instant;

use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, List, ListItem, ListState, Paragraph};

use super::app::{App, Scroll};
use super::palette;
use super::search::Search;
use super::sta_state::StaState;
use super::view::{ACCENT, MUTED};
use crate::lab::LAB_LESSONS;
use crate::sta::TimingPath;

#[derive(Debug, Clone)]
pub enum Modal {
    Help,
    Search(Search),
    /// The built-in lab lessons, `cursor` on the highlighted one.
    LabPicker {
        cursor: usize,
    },
    /// The command palette, `cursor` on the highlighted match of `query`.
    CommandPalette {
        query: String,
        cursor: usize,
    },
    /// The timing paths worst first, `cursor` on the highlighted match of
    /// `query`.
    PathPicker {
        query: String,
        cursor: usize,
    },
}

const HELP: [(&str, &str); 55] = [
    ("h j k l, arrows", "Pan (k pans up)"),
    ("H J K L", "Fast pan"),
    ("+ = / -", "Zoom in / out"),
    ("f", "Fit to view"),
    ("mouse", "Click select, drag pan, wheel zoom"),
    ("Enter", "Drill into selected instance"),
    ("Backspace, u", "Up one level"),
    ("Tab, Shift+Tab", "Cycle focus"),
    ("j k Enter", "Move / open in Hierarchy focus"),
    ("n / N", "Next / previous item"),
    ("/", "Search modules, instances, ports, nets"),
    ("1-9", "Toggle layer"),
    ("j k Space", "Move / toggle in Layers focus"),
    ("o / O", "Layers focus: lower / raise opacity"),
    ("< / >", "Layout: less / more cell depth"),
    ("d", "Ruler: click two points (d / Esc ends)"),
    ("c", "Center the other pane on the selection"),
    ("v", "Switch Schematic / P&R view, Split, Layout"),
    ("Space", "P&R: play / pause, replay at the end"),
    (".", "P&R: pause and step one frame"),
    ("[ / ]", "P&R: slower / faster playback"),
    ("[ / ]", "Flow: previous / next stage"),
    ("r", "P&R: replay from the first frame"),
    ("t", "P&R: toggle congestion heatmap"),
    ("X", "Layout: cross-section stack view"),
    ("S", "Schematic: live logic sandbox"),
    (":, Ctrl+P", "Command palette"),
    ("C", "Layout: toggle congestion map"),
    ("A", "Activity overlay: Off/Power/SAIF/VCD"),
    ("Y", "Toggle CTS clock skew overlay"),
    ("g", "Cycle surface (Box, Braille, HalfBlock, ...)"),
    ("i", "Schematic: isolate path / cone / SPICE"),
    ("m", "Toggle minimap"),
    ("B / F", "Schematic: toggle fanin / fanout logic cone"),
    ("P", "Schematic: toggle PG pins"),
    ("t", "Schematic/Layout: toggle timing overlay"),
    ("{ / }", "STA: previous / next timing path"),
    ("p", "STA: open timing path list"),
    ("x", "STA: toggle SDC clock overlay"),
    ("w", "Toggle SPEF parasitic RC heatmap"),
    ("V", "Layout: toggle DRC violation overlay"),
    ("( / )", "Layout: prev / next DRC violation"),
    ("D", "Layout: toggle optical die / CAD view"),
    ("T", "Cycle label visibility (Auto / All / Off)"),
    ("e", "Save view as <module>.svg"),
    ("Esc", "Close modal / clear selection"),
    ("q, Ctrl+C", "Quit"),
    ("z / Z", "Undo / redo a view change"),
    ("j k PgUp PgDn", "Scroll Inspector focus and this help"),
    ("W", "Toggle VCD waveform panel"),
    (", / ;", "VCD: prev / next timestamp"),
    ("Waveform focus", "h/l step, j/k sig, +/- zoom, Space, f, r"),
    ("Sandbox focus", "e save VCD"),
    ("X-Section focus", "e save SVG"),
    ("/ on a layout", "Search its cells and nets"),
];

/// The lab-only key, listed after `z / Z` in a lab session.
const LAB_HELP_ROW: (&str, &str) = ("M", "Lab: open lesson picker");

impl App {
    pub(super) fn render_search(&self, frame: &mut Frame, search: &Search) {
        let area = centered(frame.area(), 72, 20);
        let block = Block::bordered()
            .title(" Search ")
            .border_style(Style::new().fg(ACCENT));
        let inner = block.inner(area);
        frame.render_widget(Clear, area);
        frame.render_widget(block, area);
        let [input, list] =
            Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(inner);
        let mut prompt = vec![Span::raw(format!("/{}", search.query))];
        if let Some(error) = &search.error {
            prompt.push(Span::styled(
                format!("  {error}"),
                Style::new().fg(Color::Red),
            ));
        }
        if self.search_wait(Instant::now()).is_some() {
            prompt.push(Span::styled("  searching…", Style::new().fg(MUTED)));
        }
        frame.render_widget(Paragraph::new(Line::from(prompt)), input);
        // Only the rows on screen, scrolled so the cursor's row is the last.
        let height = usize::from(list.height);
        let offset = (search.cursor + 1).saturating_sub(height);
        let hits = search.visible(offset, height);
        let items: Vec<ListItem> = hits
            .iter()
            .map(|hit| {
                ListItem::new(Line::from(vec![
                    Span::styled(format!("{:<7}", hit.kind), Style::new().fg(MUTED)),
                    Span::raw(hit.title()),
                    Span::styled(
                        if hit.physical() {
                            String::new()
                        } else {
                            format!("  {}", self.path_label(&hit.path.0))
                        },
                        Style::new().fg(MUTED),
                    ),
                ]))
            })
            .collect();
        let mut state = ListState::default()
            .with_selected((!hits.is_empty()).then_some(search.cursor.saturating_sub(offset)));
        frame.render_stateful_widget(
            List::new(items).highlight_style(Style::new().reversed()),
            list,
            &mut state,
        );
    }

    /// The timing paths matching `query`, `cursor` on one: the active mark,
    /// rank, report number, slack, verdict and parity first, so a narrow
    /// list keeps them, then the group and end points.
    pub(super) fn render_path_picker(&self, frame: &mut Frame, query: &str, cursor: usize) {
        let Some(sta) = &self.sta else { return };
        let paths = sta.bundle.timing.as_ref().map_or(&[][..], |t| &t.paths);
        let ranks = sta.path_filter(query);
        let len = ranks.as_ref().map_or(paths.len(), Vec::len);
        let area = centered(frame.area(), 100, 24);
        let block = Block::bordered()
            .title(" Timing Paths ")
            .border_style(Style::new().fg(ACCENT));
        let inner = block.inner(area);
        frame.render_widget(Clear, area);
        frame.render_widget(block, area);
        let [input, list, legend] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .areas(inner);
        let count = Span::styled(format!("  {len}/{}", paths.len()), Style::new().fg(MUTED));
        frame.render_widget(
            Paragraph::new(Line::from(vec![Span::raw(format!("> {query}")), count])),
            input,
        );
        let keys = " ok: parity clean  PT!n: n errors  ·: not checked  Enter: Show  Esc: Close";
        frame.render_widget(Paragraph::new(keys).fg(MUTED), legend);
        let height = usize::from(list.height);
        if len == 0 {
            frame.render_widget(Paragraph::new(" No matching path").fg(MUTED), list);
            return;
        }
        if height == 0 {
            return;
        }
        let cursor = cursor.min(len - 1);
        let offset = (cursor + 1).saturating_sub(height);
        let items: Vec<ListItem> = (offset..len.min(offset + height))
            .map(|i| {
                let rank = ranks.as_ref().map_or(i, |r| r[i]);
                ListItem::new(path_row(sta, rank, &paths[rank]))
            })
            .collect();
        let mut state = ListState::default().with_selected(Some(cursor - offset));
        frame.render_stateful_widget(
            List::new(items).highlight_style(Style::new().reversed()),
            list,
            &mut state,
        );
    }

    /// `p`: the timing paths, the active one highlighted.
    pub(super) fn open_path_picker(&mut self) {
        if let Some(sta) = &self.sta {
            self.modal = Some(Modal::PathPicker {
                query: String::new(),
                cursor: sta.active_path,
            });
        }
    }

    /// A key in the path list: every character filters, `Enter` shows the
    /// highlighted path.
    pub(super) fn path_picker_key(&mut self, code: KeyCode) {
        let (Some(Modal::PathPicker { query, cursor }), Some(sta)) = (&self.modal, &self.sta)
        else {
            return;
        };
        let (mut query, mut cursor) = (query.clone(), *cursor);
        let ranks = sta.path_filter(&query);
        let last = ranks
            .as_ref()
            .map_or(sta.path_count(), Vec::len)
            .checked_sub(1);
        // A page of the list as last drawn: less its borders, filter and legend.
        let page = usize::from(centered(self.area, 100, 24).height.saturating_sub(4)).max(1);
        match code {
            KeyCode::Esc => {
                self.modal = None;
                return;
            }
            KeyCode::Enter => {
                let Some(last) = last else { return };
                let i = cursor.min(last);
                let rank = ranks.as_ref().map_or(i, |r| r[i]);
                self.modal = None;
                self.select_timing_path(rank);
                return;
            }
            KeyCode::Up => cursor = cursor.saturating_sub(1),
            KeyCode::Down => cursor += 1,
            KeyCode::PageUp => cursor = cursor.saturating_sub(page),
            KeyCode::PageDown => cursor += page,
            KeyCode::Home => cursor = 0,
            KeyCode::End => cursor = usize::MAX,
            KeyCode::Backspace => {
                query.pop();
                cursor = 0;
            }
            KeyCode::Char(c) => {
                query.push(c);
                cursor = 0;
            }
            _ => return,
        }
        let cursor = cursor.min(last.unwrap_or(0));
        self.modal = Some(Modal::PathPicker { query, cursor });
    }

    /// The palette: the query, then `[Category] Title [State] Key` rows,
    /// those that cannot run here dimmed, scrolled to keep the cursor's row.
    pub(super) fn render_palette(&self, frame: &mut Frame, query: &str, cursor: usize) {
        let area = centered(frame.area(), 76, 22);
        let block = Block::bordered()
            .title(" Command Palette ")
            .title_bottom(" ↑↓ Ctrl+P/N: Move  Enter: Run  Esc: Close ")
            .border_style(Style::new().fg(ACCENT));
        let inner = block.inner(area);
        frame.render_widget(Clear, area);
        frame.render_widget(block, area);
        let [input, list] =
            Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(inner);
        frame.render_widget(Paragraph::new(format!(": {query}")), input);
        let hits = palette::matches(self, query);
        if hits.is_empty() {
            frame.render_widget(Paragraph::new(" No matching command").fg(MUTED), list);
            return;
        }
        let height = usize::from(list.height);
        if height == 0 {
            return;
        }
        let cursor = cursor.min(hits.len() - 1);
        let offset = (cursor + 1).saturating_sub(height);
        let items: Vec<ListItem> = (hits.iter().skip(offset).take(height))
            .map(|c| {
                let badge = c.state_badge(self).unwrap_or_default();
                let row = format!(
                    " {:<11}{:<33}{badge:<12}{}",
                    format!("[{}]", c.category),
                    c.title,
                    c.shortcut
                );
                let style = if c.available(self) {
                    Style::new()
                } else {
                    Style::new().fg(MUTED)
                };
                ListItem::new(Line::styled(row, style))
            })
            .collect();
        let mut state = ListState::default().with_selected(Some(cursor - offset));
        frame.render_stateful_widget(
            List::new(items).highlight_style(Style::new().reversed()),
            list,
            &mut state,
        );
    }
}

/// A path of the list: `◀` on the active one, its rank, `#` report number,
/// slack, verdict, parity errors once checked, group and end points.
fn path_row(sta: &StaState, rank: usize, p: &TimingPath) -> Line<'static> {
    let mark = if rank == sta.active_path { "◀" } else { " " };
    let (verdict, color) = sta.verdict_at(rank, p);
    let (parity, checked) = match sta.parity_errors.get(rank).copied().flatten() {
        Some(0) => ("ok".to_string(), Color::Green),
        Some(n) => (format!("PT!{n}"), Color::Red),
        None => ("·".to_string(), MUTED),
    };
    let group = (p.path_group.as_ref()).map_or(String::new(), |g| format!("[{g}] "));
    Line::from(vec![
        Span::styled(mark, Style::new().fg(Color::Yellow)),
        Span::raw(format!(
            "{:>5} {:<7}{:>9.3} ns ",
            rank + 1,
            format!("#{}", p.index + 1),
            p.slack_ns
        )),
        Span::styled(format!("{verdict:<9}"), Style::new().fg(color)),
        Span::styled(format!("{parity:<6}"), Style::new().fg(checked)),
        Span::raw(format!("{group}{} → {}", p.startpoint, p.endpoint)),
    ])
}

pub(super) fn render_help(frame: &mut Frame, scroll: &mut Scroll, lab_mode: bool) {
    let mut rows = HELP.to_vec();
    if lab_mode {
        let at = rows
            .iter()
            .position(|(keys, _)| *keys == "z / Z")
            .map_or(rows.len(), |i| i + 1);
        rows.insert(at, LAB_HELP_ROW);
    }
    let area = centered(frame.area(), 66, rows.len() as u16 + 2);
    scroll.fit(rows.len(), area.height.saturating_sub(2));
    let lines: Vec<Line> = rows[scroll.shown(rows.len())]
        .iter()
        .map(|(keys, what)| {
            Line::from(vec![
                Span::styled(format!(" {keys:<18}"), Style::new().fg(ACCENT)),
                Span::raw(*what),
            ])
        })
        .collect();
    let mut block = Block::bordered()
        .title(" Keys ")
        .border_style(Style::new().fg(ACCENT));
    if scroll.max > 0 {
        block = block.title_bottom(" j/k: Scroll ");
    }
    frame.render_widget(Clear, area);
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

/// The lesson list, `cursor` highlighted and the lesson shown marked, over
/// the highlighted lesson's summary and keys to try.
pub(super) fn render_lab_picker(frame: &mut Frame, cursor: usize, active_id: Option<u8>) {
    let area = centered(frame.area(), 74, LAB_LESSONS.len() as u16 + 7);
    let block = Block::bordered()
        .title(" ASIC Learning Lab [DEMO] ")
        .title_bottom(" 1-9, 0 / j k Enter: Open  Esc: Close ")
        .border_style(Style::new().fg(ACCENT));
    let inner = block.inner(area);
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);
    let [list, _, about] = Layout::vertical([
        Constraint::Length(LAB_LESSONS.len() as u16),
        Constraint::Length(1),
        Constraint::Length(3),
    ])
    .areas(inner);
    let items: Vec<ListItem> = LAB_LESSONS
        .iter()
        .map(|lesson| {
            let g = &lesson.guide;
            let mut spans = vec![Span::raw(format!(" [{}] {:<8} {}", g.id, g.slug, g.title))];
            if active_id == Some(g.id) {
                spans.push(Span::styled("  ◀", Style::new().fg(Color::Yellow)));
            }
            ListItem::new(Line::from(spans))
        })
        .collect();
    let mut state = ListState::default().with_selected(Some(cursor));
    frame.render_stateful_widget(
        List::new(items).highlight_style(Style::new().reversed()),
        list,
        &mut state,
    );
    if let Some(lesson) = LAB_LESSONS.get(cursor) {
        let keys: Vec<&str> = lesson.guide.try_keys.iter().map(|(k, _)| *k).collect();
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(format!(" {}", lesson.guide.summary)).fg(MUTED),
                Line::from(format!(" Try: {}", keys.join("   "))).fg(ACCENT),
            ]),
            about,
        );
    }
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let (w, h) = (width.min(area.width), height.min(area.height));
    Rect::new(
        area.x + (area.width - w) / 2,
        area.y + (area.height - h) / 2,
        w,
        h,
    )
}
