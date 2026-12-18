//! The command palette (`:` / `Ctrl+P`): the viewer's actions by name,
//! fuzzy matched, each with whether it can run here and its state. The
//! actions themselves run in [`App::execute_command`], beside the keys.

use std::borrow::Cow;
use std::cmp::Reverse;

use crossterm::event::KeyCode;

use super::app::{App, DieViewMode, SchematicFocus, ViewMode};
use super::modals::Modal;
use crate::lab::LAB_LESSONS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CommandId {
    CycleView,
    Fit,
    Minimap,
    Labels,
    Surface,
    Help,
    NextItem,
    PrevItem,
    DrillDown,
    UpLevel,
    Search,
    Center,
    Undo,
    Redo,
    Timing,
    NextPath,
    PrevPath,
    PathPicker,
    Clock,
    Rc,
    Drc,
    NextDrc,
    PrevDrc,
    Die,
    CrossSection,
    SaveCrossSection,
    LessDepth,
    MoreDepth,
    Congestion,
    Activity,
    CtsSkew,
    Pg,
    Fanin,
    Fanout,
    ExcludeConeScan,
    ExcludeConeClock,
    ExcludeConeReset,
    ToggleConeStopFlop,
    DecreaseConeDepth,
    IncreaseConeDepth,
    Isolate,
    FocusPath,
    PathSideLoads,
    FocusCone,
    FocusSpice,
    SpiceContext,
    ClusterView,
    Ruler,
    Waveform,
    SaveVcd,
    VcdNext,
    VcdPrev,
    Sandbox,
    ClockStep,
    Lab,
    Export,
    Quit,
}

/// What a command needs of the viewer to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Needs {
    Nothing,
    Design,
    Searchable,
    Instance,
    Submodule,
    Selection,
    Schematic,
    Layout,
    Measurable,
    Timing,
    Paths,
    Clocks,
    Spef,
    Spice,
    Drc,
    CrossSection,
    Vcd,
    Wave,
    Sandbox,
    Lab,
}

impl Needs {
    fn met(self, app: &App) -> bool {
        let right = app.right_active();
        let sta = app.sta.as_ref();
        match self {
            Self::Nothing => true,
            Self::Design => app.design.is_some(),
            Self::Searchable => app.design.is_some() || app.layout_shown(),
            Self::Instance => matches!(app.selected, Some(crate::ir::DesignRef::Instance(..))),
            Self::Submodule => !app.path.0.is_empty(),
            Self::Selection => app.selected.is_some(),
            Self::Schematic => app.design.is_some() && app.pane_view(right) == ViewMode::Schematic,
            Self::Layout => app.layout_shown(),
            Self::Measurable => matches!(app.pane_view(right), ViewMode::Layout | ViewMode::Pnr),
            Self::Timing => sta.is_some_and(|s| s.has_timing()),
            Self::Paths => sta.is_some_and(|s| s.path_count() > 0),
            Self::Clocks => sta.is_some_and(|s| s.has_clocks()),
            Self::Spef => app.spef.is_some(),
            Self::Spice => app.spice.is_some(),
            Self::Drc => app.layout.drc.is_some() && app.layout_shown(),
            Self::CrossSection => app.cross_section.is_some(),
            Self::Vcd => app.vcd.is_some(),
            Self::Wave => app.vcd.is_some() && app.design.is_some(),
            Self::Sandbox => app.sandbox.is_some() && !app.pnr_shown(),
            Self::Lab => app.lab_guide.is_some(),
        }
    }

    fn reason(self) -> &'static str {
        match self {
            Self::Nothing => "",
            Self::Design => "needs a schematic design",
            Self::Searchable => "needs a design or a layout on screen",
            Self::Instance => "select an instance first",
            Self::Submodule => "already at the top level",
            Self::Selection => "select an item first",
            Self::Schematic => "needs a schematic in the active pane",
            Self::Layout => "needs a layout on screen",
            Self::Measurable => "needs a layout or P&R pane",
            Self::Timing => "needs a timing report or SDF (--timing / --sdf)",
            Self::Paths => "needs timing paths (--timing)",
            Self::Clocks => "needs SDC clocks (--sdc)",
            Self::Spef => "needs a SPEF (--spef)",
            Self::Spice => "needs a SPICE deck (--spice)",
            Self::Drc => "needs a DRC report (--drc) on a layout on screen",
            Self::CrossSection => "open the cross-section (X) first",
            Self::Vcd => "needs a VCD (--vcd) or the sandbox (S)",
            Self::Wave => "needs a VCD (--vcd) on a schematic design",
            Self::Sandbox => "start the sandbox (S) first",
            Self::Lab => "only in `sililand lab`",
        }
    }
}

pub(super) struct CommandSpec {
    pub id: CommandId,
    pub category: &'static str,
    pub title: &'static str,
    /// The key that runs it outside the palette.
    pub shortcut: &'static str,
    /// More words it is found by.
    pub keywords: &'static str,
    needs: Needs,
}

const fn cmd(
    id: CommandId,
    category: &'static str,
    title: &'static str,
    shortcut: &'static str,
    keywords: &'static str,
    needs: Needs,
) -> CommandSpec {
    CommandSpec {
        id,
        category,
        title,
        shortcut,
        keywords,
        needs,
    }
}

use CommandId as C;
use Needs as N;

#[rustfmt::skip]
pub(super) const COMMANDS: [CommandSpec; 57] = [
    cmd(C::CycleView, "View", "Cycle View Mode", "v", "schematic split layout p&r gate rtl", N::Design),
    cmd(C::Fit, "View", "Fit to View", "f", "zoom whole reset", N::Nothing),
    cmd(C::Minimap, "View", "Toggle Minimap", "m", "overview braille", N::Nothing),
    cmd(C::Labels, "View", "Cycle Label Visibility", "T", "names text auto all off", N::Nothing),
    cmd(C::Surface, "View", "Cycle Render Surface", "g", "graphics sixel kitty box braille halfblock", N::Nothing),
    cmd(C::Help, "View", "Show Key Help", "?", "keys shortcuts bindings", N::Nothing),
    cmd(C::NextItem, "Navigate", "Select Next Item", "n", "cycle instance port net", N::Nothing),
    cmd(C::PrevItem, "Navigate", "Select Previous Item", "N", "cycle instance port net", N::Nothing),
    cmd(C::DrillDown, "Navigate", "Drill Into Instance", "Enter", "open submodule descend hierarchy", N::Instance),
    cmd(C::UpLevel, "Navigate", "Up One Level", "u", "parent ascend back hierarchy", N::Submodule),
    cmd(C::Search, "Navigate", "Search Design", "/", "find instance port net cell module", N::Searchable),
    cmd(C::Center, "Navigate", "Center Other Pane on Selection", "c", "opposite match compare", N::Selection),
    cmd(C::Undo, "Navigate", "Undo View Change", "z", "back camera history", N::Nothing),
    cmd(C::Redo, "Navigate", "Redo View Change", "Z", "forward camera history", N::Nothing),
    cmd(C::Timing, "Analysis", "Toggle Timing Path Overlay", "t", "sta critical slack sdf", N::Timing),
    cmd(C::NextPath, "Analysis", "Next Timing Path", "}", "sta critical slack", N::Paths),
    cmd(C::PrevPath, "Analysis", "Previous Timing Path", "{", "sta critical slack", N::Paths),
    cmd(C::PathPicker, "Analysis", "Open Timing Path Picker", "p", "sta critical slack list filter", N::Paths),
    cmd(C::Clock, "Analysis", "Toggle SDC Clock Overlay", "x", "sta clk domain", N::Clocks),
    cmd(C::Rc, "Analysis", "Toggle RC Heatmap", "w", "spef parasitic resistance capacitance", N::Spef),
    cmd(C::Drc, "Analysis", "Toggle DRC Overlay", "V", "violation rule tapeout", N::Drc),
    cmd(C::NextDrc, "Analysis", "Next DRC Violation", ")", "jump rule error", N::Drc),
    cmd(C::PrevDrc, "Analysis", "Previous DRC Violation", "(", "jump rule error", N::Drc),
    cmd(C::Die, "Analysis", "Toggle Optical Die / CAD", "D", "chip photo view", N::Layout),
    cmd(C::CrossSection, "Analysis", "Toggle Cross-Section Cutline", "X", "xsec stack metal via slice 3d", N::Layout),
    cmd(C::SaveCrossSection, "Export", "Save Cross-Section as SVG", "", "export xsec cutline svg", N::CrossSection),
    cmd(C::LessDepth, "Analysis", "Less Cell Depth", "<", "hierarchy gds level", N::Layout),
    cmd(C::MoreDepth, "Analysis", "More Cell Depth", ">", "hierarchy gds level", N::Layout),
    cmd(C::Congestion, "Analysis", "Toggle Routing Congestion Map", "C", "congestion gcell routing density utilization", N::Layout),
    cmd(C::Activity, "Analysis", "Cycle Activity / Power Overlay", "A", "power activity saif vcd toggle switching", N::Searchable),
    cmd(C::CtsSkew, "Analysis", "Toggle CTS Clock Skew Overlay", "Y", "cts skew clock tree latency", N::Searchable),
    cmd(C::Pg, "Analysis", "Toggle PG Pins", "P", "power ground vdd vss", N::Design),
    cmd(C::Fanin, "Analysis", "Fanin Logic Cone", "B", "trace backward drivers", N::Schematic),
    cmd(C::Fanout, "Analysis", "Fanout Logic Cone", "F", "trace forward loads", N::Schematic),
    cmd(C::ExcludeConeScan, "Analysis", "Exclude Scan from Cone", "", "dft test filter skip", N::Schematic),
    cmd(C::ExcludeConeClock, "Analysis", "Exclude Clock from Cone", "", "clk filter skip", N::Schematic),
    cmd(C::ExcludeConeReset, "Analysis", "Exclude Reset from Cone", "", "rst set clear preset filter skip", N::Schematic),
    cmd(C::ToggleConeStopFlop, "Analysis", "Stop Cone at Flops", "", "register sequential through ff", N::Schematic),
    cmd(C::DecreaseConeDepth, "Analysis", "Decrease Cone Max Depth", "", "levels limit fewer", N::Schematic),
    cmd(C::IncreaseConeDepth, "Analysis", "Increase Cone Max Depth", "", "levels limit more", N::Schematic),
    cmd(C::Isolate, "Analysis", "Isolate Path / Cone / SPICE", "i", "focus sub-schematic subset whole", N::Nothing),
    cmd(C::FocusPath, "Analysis", "Focus Timing Path Sub-Schematic", "", "isolate sta critical slack", N::Paths),
    cmd(C::PathSideLoads, "Analysis", "Toggle Path Side-Load Stubs", "", "focus isolate neighbours more", N::Paths),
    cmd(C::FocusCone, "Analysis", "Focus Logic Cone Sub-Schematic", "", "isolate trace subset", N::Schematic),
    cmd(C::FocusSpice, "Analysis", "Focus SPICE Deck Sub-Schematic", "", "isolate netlist cut boundary", N::Spice),
    cmd(C::SpiceContext, "Analysis", "Toggle SPICE Cut Context", "", "focus excluded boundary neighbours", N::Spice),
    cmd(C::ClusterView, "Analysis", "Toggle Cluster Summary View", "", "focus group prefix block cards", N::Schematic),
    cmd(C::Ruler, "Analysis", "Measure Distance (Ruler)", "d", "measure um length", N::Measurable),
    cmd(C::Waveform, "Simulate", "Toggle Waveform Panel", "W", "vcd wave signals dock", N::Wave),
    cmd(C::SaveVcd, "Export", "Save Waveform as VCD", "", "export vcd dump", N::Vcd),
    cmd(C::VcdNext, "Simulate", "Next VCD Timestamp", ";", "time step forward", N::Vcd),
    cmd(C::VcdPrev, "Simulate", "Previous VCD Timestamp", ",", "time step back", N::Vcd),
    cmd(C::Sandbox, "Simulate", "Toggle Live Logic Sandbox", "S", "sim simulate gate inputs 4-state", N::Design),
    cmd(C::ClockStep, "Simulate", "Step Sandbox Clock", ".", "sim pulse cycle tick", N::Sandbox),
    cmd(C::Lab, "Lab", "Switch Lab Lesson…", "M", "lesson picker learn", N::Lab),
    cmd(C::Export, "Export", "Save View as SVG", "e", "export file image", N::Nothing),
    cmd(C::Quit, "App", "Quit", "q", "exit close", N::Nothing),
];

impl App {
    /// Whether the command `id` can run here; its key checks the same.
    pub(super) fn can_run(&self, id: CommandId) -> bool {
        COMMANDS.iter().any(|c| c.id == id && c.available(self))
    }
}

impl CommandId {
    /// The focus commands, which also need a schematic on screen.
    fn focuses(self) -> bool {
        matches!(
            self,
            C::Isolate
                | C::FocusPath
                | C::PathSideLoads
                | C::FocusCone
                | C::FocusSpice
                | C::SpiceContext
                | C::ClusterView
        )
    }
}

impl CommandSpec {
    pub(super) fn available(&self, app: &App) -> bool {
        self.needs.met(app) && (!self.id.focuses() || app.any_schematic_shown())
    }

    /// Why it cannot run here.
    pub(super) fn reason(&self, app: &App) -> &'static str {
        match self.needs.met(app) {
            true => "needs a schematic on screen",
            false => self.needs.reason(),
        }
    }

    /// `[n/a]` where it cannot run, else the state it toggles or cycles.
    pub(super) fn state_badge(&self, app: &App) -> Option<Cow<'static, str>> {
        if !self.available(app) {
            return Some("[n/a]".into());
        }
        let on = |b: bool| Some(Cow::Borrowed(if b { "[ON]" } else { "[OFF]" }));
        match self.id {
            C::Minimap => on(app.minimap),
            C::Pg => on(app.show_pg),
            C::Timing => on(app.sta.as_ref().is_some_and(|s| s.show_timing)),
            C::Clock => on(app.sta.as_ref().is_some_and(|s| s.show_clocks)),
            C::Rc => on(app.show_rc_heatmap),
            C::Congestion => on(app.show_congestion),
            C::Activity => Some(format!("[{}]", app.activity_mode.label()).into()),
            C::CtsSkew => on(app.show_cts_skew),
            C::Drc => on(app.layout.drc_visible),
            C::CrossSection => on(app.cross_section.is_some()),
            C::Waveform => on(app.vcd.as_ref().is_some_and(|v| v.visible)),
            C::Sandbox => on(app.sandbox.is_some()),
            C::Ruler => on(app.ruler.is_some()),
            C::ExcludeConeScan => on(app.cone_options.exclude_scan),
            C::ExcludeConeClock => on(app.cone_options.exclude_clock),
            C::ExcludeConeReset => on(app.cone_options.exclude_reset),
            C::ToggleConeStopFlop => on(app.cone_options.stop_at_flop),
            C::Isolate => on(app.schematic_focus != SchematicFocus::Full),
            C::PathSideLoads => {
                on(app.schematic_focus == SchematicFocus::Path { side_loads: true })
            }
            C::SpiceContext => {
                on(app.schematic_focus == SchematicFocus::SpiceDeck { show_context: true })
            }
            C::ClusterView => on(matches!(
                app.schematic_focus,
                SchematicFocus::Cluster { .. } | SchematicFocus::ClusterSubset { .. }
            )),
            C::DecreaseConeDepth | C::IncreaseConeDepth => Some(match app.cone_options.max_depth {
                None => "[All]".into(),
                Some(n) => format!("[d≤{n}]").into(),
            }),
            C::Die => Some(match app.layout.die_view {
                DieViewMode::Auto => "[Auto]".into(),
                DieViewMode::Cad => "[CAD]".into(),
            }),
            C::Labels => Some(format!("[{}]", app.label_mode.label()).into()),
            C::Surface => Some(format!("[{}]", app.left.surface.kind().label()).into()),
            C::Lab => {
                (app.lab_guide).map(|g| format!("[Lab {}/{}]", g.id, LAB_LESSONS.len()).into())
            }
            _ => None,
        }
    }

    /// How well `query` matches: each word of it must match the key, the
    /// title, the keywords or the category, and adds its best tier. Also
    /// whether a word is the key in its exact case, to break ties of keys
    /// that differ only in case (`d` and `D`).
    fn score(&self, query: &str) -> Option<(u32, bool)> {
        let (mut total, mut exact) = (0, false);
        for word in query.split_whitespace() {
            let tier = if self.shortcut.eq_ignore_ascii_case(word) {
                exact |= self.shortcut == word;
                5
            } else {
                tier(self.title, word)
                    .max(tier(self.keywords, word))
                    .max(tier(self.category, word).min(1))
            };
            if tier == 0 {
                return None;
            }
            total += tier;
        }
        Some((total, exact))
    }
}

/// `word` in `text`, ignoring ASCII case: `4` as its prefix, `3` at the
/// start of a later word, `2` anywhere, `1` as a subsequence, else `0`.
fn tier(text: &str, word: &str) -> u32 {
    let (t, w) = (text.as_bytes(), word.as_bytes());
    let at = |i: usize| t.len() >= i + w.len() && t[i..i + w.len()].eq_ignore_ascii_case(w);
    if at(0) {
        return 4;
    }
    if (1..t.len()).any(|i| !t[i - 1].is_ascii_alphanumeric() && at(i)) {
        return 3;
    }
    if (1..t.len()).any(at) {
        return 2;
    }
    let mut rest = t.iter();
    let sub = w.iter().all(|c| rest.any(|b| b.eq_ignore_ascii_case(c)));
    u32::from(sub)
}

/// The commands matching `query`: those that can run first, then the best
/// matches, a key's exact case, and the table's order.
pub(super) fn matches(app: &App, query: &str) -> Vec<&'static CommandSpec> {
    let mut hits: Vec<_> = (COMMANDS.iter().enumerate())
        .filter_map(|(i, c)| {
            let (score, exact) = c.score(query)?;
            Some(((!c.available(app), Reverse(score), !exact, i), c))
        })
        .collect();
    hits.sort_unstable_by_key(|(key, _)| *key);
    hits.into_iter().map(|(_, c)| c).collect()
}

impl App {
    /// `:` / `Ctrl+P`: the palette, empty.
    pub(super) fn open_palette(&mut self) {
        self.modal = Some(Modal::CommandPalette {
            query: String::new(),
            cursor: 0,
        });
    }

    /// A key in the palette: every character types, `Enter` runs the
    /// highlighted command or says why it cannot run here.
    pub(super) fn palette_key(&mut self, code: KeyCode) {
        let Some(Modal::CommandPalette { query, cursor }) = &self.modal else {
            return;
        };
        let (mut query, mut cursor) = (query.clone(), *cursor);
        match code {
            KeyCode::Esc => {
                self.modal = None;
                return;
            }
            KeyCode::Enter => {
                let Some(spec) = matches(self, &query).get(cursor).copied() else {
                    return;
                };
                self.modal = None;
                if spec.available(self) {
                    self.execute_command(spec.id);
                } else {
                    self.status = format!("{}: {}", spec.title, spec.reason(self));
                }
                return;
            }
            KeyCode::Up => cursor = cursor.saturating_sub(1),
            KeyCode::Down => {
                cursor = (cursor + 1).min(matches(self, &query).len().saturating_sub(1))
            }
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
        self.modal = Some(Modal::CommandPalette { query, cursor });
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::render::{SurfaceArg, TerminalCaps};

    #[test]
    fn palette_tiers_and_filter_time() {
        assert_eq!(tier("Toggle Optical Die / CAD", "die"), 3);
        assert_eq!(tier("sim simulate", "sim"), 4);
        assert_eq!(tier("Fanin Logic Cone", "ogic"), 2);
        assert_eq!(tier("Drill Into Instance", "die"), 1);
        assert_eq!(tier("Fit to View", "zz"), 0);
        let lesson = crate::lab::load_lesson(6).unwrap();
        let app = App::from_lab_lesson(lesson, TerminalCaps::default(), SurfaceArg::Box).unwrap();
        let queries = [
            "",
            "sixel",
            "xsec",
            "sim",
            "die",
            "cone",
            "drc",
            "toggle rc",
            "d",
            "zq",
        ];
        let runs = 2_000;
        let start = Instant::now();
        let mut found = 0;
        for _ in 0..runs {
            for q in queries {
                found += matches(&app, q).len();
            }
        }
        let per = start.elapsed().as_secs_f64() / f64::from(runs * queries.len() as u32);
        println!(
            "palette filter: {:.2} µs per query over {} commands",
            per * 1e6,
            COMMANDS.len()
        );
        assert!(found > 0);
        // A debug build is several times slower than the release target of 0.1 ms.
        let limit = if cfg!(debug_assertions) { 2e-3 } else { 1e-4 };
        assert!(per < limit, "{per} s per query");
    }
}
