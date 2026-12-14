//! The Help and Search modals drawn over the panes.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, List, ListItem, ListState, Paragraph};

use super::app::{App, Scroll};
use super::search::Search;
use super::view::{ACCENT, MUTED};

#[derive(Debug, Clone)]
pub enum Modal {
    Help,
    Search(Search),
}

const HELP: [(&str, &str); 45] = [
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
    ("g", "Cycle surface (Box, Braille, HalfBlock, ...)"),
    ("m", "Toggle minimap"),
    ("B / F", "Schematic: toggle fanin / fanout logic cone"),
    ("P", "Schematic: toggle PG pins"),
    ("t", "Schematic/Layout: toggle timing overlay"),
    ("{ / }", "STA: previous / next timing path"),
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
    ("/ on a layout", "Search its cells and nets"),
];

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
        frame.render_widget(Paragraph::new(format!("/{}", search.query)), input);
        let hits = search.matches();
        // Only the rows on screen, scrolled so the cursor's row is the last.
        let height = usize::from(list.height);
        let offset = (search.cursor + 1).saturating_sub(height);
        let items: Vec<ListItem> = hits
            .iter()
            .skip(offset)
            .take(height)
            .map(|hit| {
                ListItem::new(Line::from(vec![
                    Span::styled(format!("{:<7}", hit.kind), Style::new().fg(MUTED)),
                    Span::raw(hit.label.clone()),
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
}

pub(super) fn render_help(frame: &mut Frame, scroll: &mut Scroll) {
    let area = centered(frame.area(), 66, HELP.len() as u16 + 2);
    scroll.fit(HELP.len(), area.height.saturating_sub(2));
    let lines: Vec<Line> = HELP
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
    frame.render_widget(
        Paragraph::new(lines).scroll((scroll.at, 0)).block(block),
        area,
    );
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
