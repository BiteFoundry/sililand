//! Search (`/`): the RTL hierarchy and the layout's own cells and nets by name.
//!
//! The list is walked by a [`SearchCursor`] kept on the [`App`]: headless,
//! each key walks it at once; in the terminal viewer it waits for a pause in
//! typing and then walks in slices between frames, so input stays live on a
//! large design.

use std::borrow::Cow;
use std::time::{Duration, Instant};

use crossterm::event::KeyCode;

use super::app::{App, ViewMode};
use super::modals::Modal;
use crate::ir::{DesignRef, HierarchyPath, InstanceId, ModuleId};
use crate::phys::PhysRef;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub kind: &'static str,
    pub label: String,
    /// Hierarchy level to show; `target` is selected in that level's scene.
    pub path: HierarchyPath,
    pub target: Option<DesignRef>,
}

impl SearchHit {
    /// A cell or net of the layout, found by its own name.
    pub fn physical(&self) -> bool {
        matches!(
            self.target,
            Some(DesignRef::PhysicalCell(_) | DesignRef::PhysicalNet(_))
        )
    }
}

/// Matches Search lists before `Down` past the last one finds more.
const SEARCH_PAGE: usize = 200;
/// The pause after a typed key before the viewer looks for its matches.
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(50);
/// How long the viewer looks for matches before it reads input again.
const SEARCH_SLICE: Duration = Duration::from_millis(3);
/// Entries visited, matching or not, between looks at the clock.
const SLICE_VISITS: usize = 256;

#[derive(Debug, Clone)]
pub struct Search {
    pub query: String,
    pub cursor: usize,
    /// The first matches, in list order.
    hits: Vec<SearchHit>,
    /// Whether an entry past `hits` matches too.
    truncated: bool,
    /// How many matches `hits` holds at most.
    limit: usize,
    /// `LayoutState::overview_gen` of the layout the physical entries come from.
    layout_gen: u64,
    /// The [`SearchCursor`] that fills `hits`, by its `App::search_gen`.
    generation: u64,
}

impl Search {
    pub(super) fn new(layout_gen: u64) -> Self {
        Self {
            query: String::new(),
            cursor: 0,
            hits: Vec::new(),
            truncated: false,
            limit: SEARCH_PAGE,
            layout_gen,
            generation: 0,
        }
    }

    /// Entries whose label contains the query, ignoring case, as far as
    /// they have been found.
    pub fn matches(&self) -> Vec<&SearchHit> {
        self.hits.iter().collect()
    }

    /// Whether more entries match than [`Self::matches`] lists.
    pub fn truncated(&self) -> bool {
        self.truncated
    }

    /// The matches from `offset`, at most `len` of them.
    pub(in crate::tui) fn visible(&self, offset: usize, len: usize) -> &[SearchHit] {
        let start = offset.min(self.hits.len());
        &self.hits[start..(start + len).min(self.hits.len())]
    }
}

/// Where a Search's walk of the list stands, in ids and owned values, so it
/// goes on from there after a frame or a `Down`.
pub(super) struct SearchCursor {
    /// `App::search_gen` of the Search it fills.
    generation: u64,
    needle: String,
    /// When the next slice may run: the end of the typing pause.
    due: Instant,
    at: At,
    /// The modules open from the top down, each with the next child to visit.
    frames: Vec<(ModuleId, usize)>,
    path: Vec<InstanceId>,
    /// An instance row's label, written in place.
    label: String,
    /// The match after a full page, listed once a `Down` asks for more.
    pending: Option<SearchHit>,
    /// The row a key asked for before it was found.
    target: Option<usize>,
}

impl SearchCursor {
    /// Whether the page and the match after it, or the end, are found.
    fn done(&self) -> bool {
        self.pending.is_some() || matches!(self.at, At::End)
    }
}

/// The next entry of the list order.
#[derive(Debug, Clone, Copy)]
enum At {
    /// The top module's own row.
    Top,
    /// The ports, then the nets, of a module from this index; `true` drops
    /// the last step of the path after them.
    Items(ModuleId, usize, bool),
    /// The next child of the innermost open module.
    Tree,
    /// The layout's cells, then its nets, from this index.
    Phys(usize),
    End,
}

/// Whether `hay` lowercased contains `needle`, itself lowercase; ASCII
/// labels are compared in place.
fn contains_folded(hay: &str, needle: &str) -> bool {
    if hay.is_ascii() {
        needle.is_ascii()
            && (needle.is_empty()
                || (hay.as_bytes().windows(needle.len()))
                    .any(|w| w.eq_ignore_ascii_case(needle.as_bytes())))
    } else {
        hay.to_lowercase().contains(needle)
    }
}

/// Moves the cursor to the row a key asked for once it is found, or to the
/// last row once the list ends.
fn aim(cur: &mut SearchCursor, search: &mut Search) {
    if let Some(row) = cur.target
        && (row < search.hits.len() || cur.done())
    {
        search.cursor = row.min(search.hits.len().saturating_sub(1));
        cur.target = None;
    }
}

impl App {
    /// Lists `search`'s query from the first entry, its old rows dropped at
    /// once and its cursor's row kept for the rows to come; the viewer looks
    /// after `delay`, headless at once.
    pub(super) fn start_search(&mut self, mut search: Search, delay: Duration) {
        self.search_gen += 1;
        search.generation = self.search_gen;
        search.hits.clear();
        search.truncated = false;
        let cur = SearchCursor {
            generation: self.search_gen,
            needle: search.query.to_lowercase(),
            due: Instant::now() + delay,
            at: At::Top,
            frames: Vec::new(),
            path: Vec::new(),
            label: String::new(),
            pending: None,
            target: Some(std::mem::take(&mut search.cursor)),
        };
        self.put_search(cur, search);
    }

    /// Opens `search` with its cursor; headless, the walk runs to its end.
    fn put_search(&mut self, mut cur: SearchCursor, mut search: Search) {
        if !self.search_sliced {
            self.advance(&mut cur, &mut search, || true);
        }
        aim(&mut cur, &mut search);
        self.modal = Some(Modal::Search(search));
        self.search_cursor = Some(cur);
    }

    /// How long until the open Search walks on: the rest of the typing
    /// pause, zero while it walks, `None` once done or closed.
    pub(super) fn search_wait(&self, now: Instant) -> Option<Duration> {
        let cur = self.search_cursor.as_ref().filter(|c| !c.done())?;
        let open = matches!(&self.modal, Some(Modal::Search(s)) if s.generation == cur.generation);
        open.then(|| cur.due.saturating_duration_since(now))
    }

    /// Walks the open Search for one slice once its typing pause is over;
    /// whether its rows changed.
    pub(super) fn tick_search(&mut self, now: Instant) -> bool {
        self.refresh_search();
        if self.search_wait(now) != Some(Duration::ZERO) {
            return false;
        }
        let (Some(mut cur), Some(Modal::Search(mut search))) =
            (self.search_cursor.take(), self.modal.take())
        else {
            return false;
        };
        let (rows, end) = (search.hits.len(), now + SEARCH_SLICE);
        self.advance(&mut cur, &mut search, || Instant::now() < end);
        let changed = search.hits.len() != rows || cur.done();
        self.put_search(cur, search);
        changed
    }

    /// Lists matches from where `cur` stands until `search` holds its limit
    /// and the match after it is kept back, or the list ends; every
    /// [`SLICE_VISITS`] entries, `more` says whether to go on.
    fn advance(&self, cur: &mut SearchCursor, search: &mut Search, mut more: impl FnMut() -> bool) {
        let mut visits = 0;
        while !cur.done() {
            if visits == SLICE_VISITS {
                if !more() {
                    return;
                }
                visits = 0;
            }
            visits += 1;
            if let Some(hit) = self.visit(cur) {
                if search.hits.len() < search.limit {
                    search.hits.push(hit);
                } else {
                    cur.pending = Some(hit);
                    search.truncated = true;
                }
            }
        }
    }

    /// Steps `cur` past the next entry and offers it, `None` when it does
    /// not match or the list ended: the top, then for each path of
    /// [`Self::hierarchy`] in its order, its instance and the ports and nets
    /// of a module it opens, unless a leaf; then the cells and nets of a
    /// layout on screen that have no RTL match, as the others are found by
    /// RTL name.
    fn visit(&self, cur: &mut SearchCursor) -> Option<SearchHit> {
        let SearchCursor {
            needle,
            at,
            frames,
            path,
            label,
            ..
        } = cur;
        loop {
            match *at {
                At::Top if self.design.is_none() => *at = At::Phys(0),
                At::Top => {
                    let top = self.rtl().module(self.top);
                    frames.push((self.top, 0));
                    *at = At::Items(self.top, 0, false);
                    return contains_folded(&top.name, needle).then(|| SearchHit {
                        kind: "module",
                        label: top.name.to_string(),
                        path: HierarchyPath::default(),
                        target: None,
                    });
                }
                At::Items(id, i, pop) => {
                    *at = At::Items(id, i + 1, pop);
                    let module = self.rtl().module(id);
                    let entry = if module.kind.is_leaf() {
                        None
                    } else if let Some(p) = module.ports.get(i) {
                        Some(("port", &p.name, DesignRef::Port(id, p.id)))
                    } else {
                        (module.nets.get(i - module.ports.len()))
                            .map(|n| ("net", &n.name, DesignRef::Net(id, n.id)))
                    };
                    let Some((kind, name, target)) = entry else {
                        if pop {
                            path.pop();
                        }
                        *at = At::Tree;
                        continue;
                    };
                    return contains_folded(name, needle).then(|| SearchHit {
                        kind,
                        label: name.to_string(),
                        path: HierarchyPath(path.clone()),
                        target: Some(target),
                    });
                }
                At::Tree => {
                    let Some((parent, next)) = frames.last_mut() else {
                        *at = At::Phys(0);
                        continue;
                    };
                    let parent = *parent;
                    let Some(inst) = self.rtl().module(parent).instances.get(*next) else {
                        frames.pop();
                        path.pop();
                        continue;
                    };
                    *next += 1;
                    label.clear();
                    label.push_str(&inst.name);
                    label.push_str(" : ");
                    label.push_str(&inst.module_name);
                    let hit = contains_folded(label, needle).then(|| SearchHit {
                        kind: "inst",
                        label: label.clone(),
                        path: HierarchyPath(path.clone()),
                        target: Some(DesignRef::Instance(parent, inst.id)),
                    });
                    path.push(inst.id);
                    // A module already open above it is listed, not opened again.
                    let open = frames.iter().any(|(m, _)| *m == inst.module_id);
                    if !open {
                        frames.push((inst.module_id, 0));
                    }
                    *at = At::Items(inst.module_id, 0, open);
                    return hit;
                }
                At::Phys(i) => {
                    let Some(phys) = (self.layout.phys.as_ref()).filter(|_| self.layout_shown())
                    else {
                        *at = At::End;
                        continue;
                    };
                    *at = At::Phys(i + 1);
                    // Synthetic components list nothing: component `i` is reference `i`.
                    let comp = match phys.components.get(i) {
                        Some(c) => Some(Cow::Borrowed(c)),
                        None if phys.synthetic_components => phys.component(i as u32),
                        None => None,
                    };
                    let (kind, name, target, item) = if let Some(c) = comp {
                        let id = c.id;
                        (
                            "cell",
                            c.inst_name.clone(),
                            DesignRef::PhysicalCell(id),
                            PhysRef::Component(id),
                        )
                    } else if let Some(n) = phys.nets.get(i - phys.component_count()) {
                        (
                            "net",
                            n.net_name.clone(),
                            DesignRef::PhysicalNet(n.id),
                            PhysRef::Net(n.id),
                        )
                    } else {
                        *at = At::End;
                        continue;
                    };
                    let unmatched = self.layout.xprobe.as_ref().is_none_or(|x| {
                        matches!(
                            x.resolve(item),
                            DesignRef::PhysicalCell(_) | DesignRef::PhysicalNet(_)
                        )
                    });
                    return (unmatched && contains_folded(&name, needle)).then(|| SearchHit {
                        kind,
                        label: name.to_string(),
                        path: HierarchyPath::default(),
                        target: Some(target),
                    });
                }
                At::End => return None,
            }
        }
    }

    /// A flow stage replaced the layout under an open Search: list the new
    /// layout's items for the same query and place, so no row names an old item.
    pub(super) fn refresh_search(&mut self) {
        let stale = matches!(&self.modal, Some(Modal::Search(s)) if s.layout_gen != self.layout.overview_gen);
        if !stale {
            return;
        }
        let Some(Modal::Search(mut search)) = self.modal.take() else {
            return;
        };
        search.layout_gen = self.layout.overview_gen;
        self.start_search(search, Duration::ZERO);
    }

    pub(super) fn search_key(&mut self, code: KeyCode) {
        self.refresh_search();
        if !matches!(self.modal, Some(Modal::Search(_))) {
            return;
        }
        let (Some(Modal::Search(mut search)), Some(mut cur)) =
            (self.modal.take(), self.search_cursor.take())
        else {
            return;
        };
        match code {
            KeyCode::Esc => return,
            KeyCode::Enter => {
                // The row asked for is found first, however far the walk was.
                let row = cur.target.unwrap_or(search.cursor);
                while search.hits.len() <= row && !cur.done() {
                    self.advance(&mut cur, &mut search, || false);
                }
                aim(&mut cur, &mut search);
                if let Some(hit) = search.hits.get(search.cursor).cloned() {
                    match hit.target {
                        // A layout item: select it and centre the layout on it
                        // when it has an extent; the RTL level stays.
                        Some(target) if hit.physical() => {
                            self.select_ref(Some(target), false);
                            self.center_pane(self.view_mode == ViewMode::Split, target);
                        }
                        _ => self.goto(hit.path, hit.target),
                    }
                    return;
                }
            }
            KeyCode::Up => {
                let from = cur.target.take().unwrap_or(search.cursor);
                search.cursor = from
                    .saturating_sub(1)
                    .min(search.hits.len().saturating_sub(1));
            }
            KeyCode::Down => {
                // Past the last match found, a full page lists the match it
                // kept back and finds the next page; the cursor moves there
                // once that row is found.
                let row = cur.target.unwrap_or(search.cursor) + 1;
                if row >= search.limit && !matches!(cur.at, At::End) {
                    search.limit += SEARCH_PAGE;
                    if let Some(hit) = cur.pending.take() {
                        search.hits.push(hit);
                        search.truncated = false;
                    }
                }
                cur.target = Some(row);
            }
            KeyCode::Backspace | KeyCode::Char(_) => {
                if let KeyCode::Char(c) = code {
                    search.query.push(c);
                } else {
                    search.query.pop();
                }
                search.cursor = 0;
                search.limit = SEARCH_PAGE;
                self.start_search(search, SEARCH_DEBOUNCE);
                return;
            }
            _ => {}
        }
        self.put_search(cur, search);
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::{Duration, Instant};

    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use super::*;
    use crate::phys::{CrossProbeMap, PdkPreset, load_def};
    use crate::verilog::{ParseOptions, parse_verilog, parse_verilog_str};

    /// `top` with ports `a` and `y`, then one net per name, in order.
    fn wide(names: impl IntoIterator<Item = String>) -> App {
        let mut src = String::from("module top (input wire a, output wire y);\n");
        for name in names {
            src.push_str(&format!("  wire {name};\n"));
        }
        src.push_str("  assign y = a;\nendmodule\n");
        App::new(parse_verilog_str(&src, "wide.v", None).unwrap())
    }

    /// Nets `m0`..`m{n-1}`, then `tail` nets without an `m`, then `more`
    /// `m` nets.
    fn page(n: usize, tail: usize, more: usize) -> App {
        let hits = |r: std::ops::Range<usize>| r.map(|i| format!("m{i}"));
        wide(
            hits(0..n)
                .chain((0..tail).map(|i| format!("x{i}")))
                .chain(hits(n..n + more)),
        )
    }

    fn keys(app: &mut App, text: &str) {
        for c in text.chars() {
            press(app, KeyCode::Char(c));
        }
    }

    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn search(app: &App) -> &Search {
        match &app.modal {
            Some(Modal::Search(s)) => s,
            _ => panic!("Search is open"),
        }
    }

    /// A time past the typing pause, with no time left for a slice, so each
    /// slice walks [`SLICE_VISITS`] entries.
    fn past(app: &mut App) -> Instant {
        let t = Instant::now() - Duration::from_secs(1);
        app.search_cursor.as_mut().unwrap().due = t;
        t
    }

    /// Runs the open Search's slices until it is done; how many ran.
    fn finish(app: &mut App) -> usize {
        let t = past(app);
        let mut slices = 0;
        while app.search_wait(t).is_some() {
            app.tick_search(t);
            slices += 1;
        }
        slices
    }

    fn at(app: &App) -> At {
        app.search_cursor.as_ref().unwrap().at
    }

    #[test]
    fn a_typed_key_drops_the_rows_and_walks_after_the_pause() {
        let mut app = page(10, 0, 0);
        assert!(!app.search_sliced, "headless Search walks at once");
        app.search_sliced = true;
        keys(&mut app, "/");
        let typed = Instant::now();
        keys(&mut app, "m");
        let due = app.search_cursor.as_ref().unwrap().due;
        assert!(due >= typed + SEARCH_DEBOUNCE);
        assert!(search(&app).matches().is_empty());
        let early = due - Duration::from_millis(20);
        assert_eq!(app.search_wait(early), Some(Duration::from_millis(20)));
        assert!(!app.tick_search(early));
        assert!(search(&app).matches().is_empty() && matches!(at(&app), At::Top));
        assert_eq!(app.search_wait(due), Some(Duration::ZERO));
        assert!(app.tick_search(due));
        assert_eq!(search(&app).matches().len(), 10);
        assert_eq!(app.search_wait(due), None);
        // A key starts over; Esc drops the walk and its timer.
        keys(&mut app, "1");
        assert!(app.search_wait(due).is_some() && search(&app).matches().is_empty());
        press(&mut app, KeyCode::Esc);
        assert!(app.modal.is_none() && app.search_cursor.is_none());
        assert_eq!(app.search_wait(due), None);
    }

    #[test]
    fn a_slice_walks_256_entries_matching_or_not_inside_one_module() {
        let name = |i: usize| format!("{}{i}", if i.is_multiple_of(3) { 'm' } else { 'x' });
        let mut app = wide((0..2000).map(name));
        app.search_sliced = true;
        keys(&mut app, "/m");
        let t = past(&mut app);
        app.tick_search(t);
        // The top's row, then 255 of its ports and nets.
        assert!(
            matches!(at(&app), At::Items(_, 255, false)),
            "{:?}",
            at(&app)
        );
        app.tick_search(t);
        assert!(
            matches!(at(&app), At::Items(_, 511, false)),
            "{:?}",
            at(&app)
        );
        let found = search(&app).matches().len();
        assert!(found > 0 && found < SEARCH_PAGE, "{found}");
        assert!(finish(&mut app) > 0);
        assert_eq!(search(&app).matches().len(), SEARCH_PAGE);
    }

    #[test]
    fn layout_items_with_an_rtl_match_are_each_one_visit() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures");
        let phys = load_def(&root.join("layout/alu_sky130.def"), None, PdkPreset::Sky130).unwrap();
        let design = parse_verilog(&ParseOptions {
            paths: vec![root.join("verilog/02_alu_hier.v")],
            ..Default::default()
        })
        .unwrap();
        let xprobe = CrossProbeMap::build(&design, design.primary_top().unwrap(), &phys);
        let mut app = App::new_layout(phys, Some((design, xprobe)));
        app.search_sliced = true;
        // An empty query matches every item the walk lists.
        keys(&mut app, "/");
        let mut cur = app.search_cursor.take().unwrap();
        cur.at = At::Phys(0);
        let (phys, xprobe) = (
            app.layout.phys.as_ref().unwrap(),
            app.layout.xprobe.as_ref(),
        );
        let items = (phys.iter_components().map(|c| PhysRef::Component(c.id)))
            .chain(phys.nets.iter().map(|n| PhysRef::Net(n.id)));
        let mut mapped = 0;
        for (i, item) in items.enumerate() {
            let own = matches!(
                xprobe.unwrap().resolve(item),
                DesignRef::PhysicalCell(_) | DesignRef::PhysicalNet(_)
            );
            mapped += usize::from(!own);
            assert_eq!(app.visit(&mut cur).is_some(), own, "item {i}");
            assert!(matches!(cur.at, At::Phys(j) if j == i + 1));
        }
        assert!(mapped > 0);
        assert!(app.visit(&mut cur).is_none() && matches!(cur.at, At::End));
    }

    #[test]
    fn a_page_is_truncated_only_by_a_201st_match_listed_once() {
        for sliced in [false, true] {
            // 200 matches, then a long stretch without one, to the end.
            let mut app = page(SEARCH_PAGE, 3000, 0);
            app.search_sliced = sliced;
            keys(&mut app, "/m");
            if sliced {
                let t = past(&mut app);
                app.tick_search(t);
                assert_eq!(search(&app).matches().len(), SEARCH_PAGE);
                assert!(!search(&app).truncated() && app.search_wait(t).is_some());
                finish(&mut app);
            }
            let s = search(&app);
            assert_eq!((s.matches().len(), s.truncated()), (SEARCH_PAGE, false));

            // One more match after that stretch.
            let mut app = page(SEARCH_PAGE, 3000, 1);
            app.search_sliced = sliced;
            keys(&mut app, "/m");
            if sliced {
                finish(&mut app);
            }
            let s = search(&app);
            assert_eq!((s.matches().len(), s.truncated()), (SEARCH_PAGE, true));
            for _ in 0..SEARCH_PAGE {
                press(&mut app, KeyCode::Down);
            }
            // The kept match is listed at once, and only once.
            let s = search(&app);
            assert_eq!(
                (s.cursor, s.matches()[SEARCH_PAGE].label.as_str()),
                (200, "m200")
            );
            if sliced {
                finish(&mut app);
            }
            let s = search(&app);
            assert_eq!((s.matches().len(), s.truncated()), (SEARCH_PAGE + 1, false));
        }
    }

    #[test]
    fn a_down_past_the_rows_found_moves_there_once_found() {
        let name = |i: usize| format!("{}{i}", if i.is_multiple_of(10) { 'm' } else { 'x' });
        let mut app = wide((0..3000).map(name));
        app.search_sliced = true;
        keys(&mut app, "/m");
        let t = past(&mut app);
        app.tick_search(t);
        let found = search(&app).matches().len();
        assert!(
            found > 1 && found < 50 && app.search_wait(t).is_some(),
            "{found}"
        );
        for _ in 0..found + 4 {
            press(&mut app, KeyCode::Down);
        }
        assert_eq!(search(&app).cursor, found - 1);
        finish(&mut app);
        let s = search(&app);
        assert_eq!(
            (s.cursor, s.matches().len(), s.truncated()),
            (found + 4, SEARCH_PAGE, true)
        );
        // Up goes back from the row asked for.
        press(&mut app, KeyCode::Up);
        assert_eq!(search(&app).cursor, found + 3);
    }

    #[test]
    fn enter_finds_its_row_first_and_without_one_keeps_search_open() {
        let mut app = page(0, 3000, 1);
        app.search_sliced = true;
        keys(&mut app, "/m0");
        assert!(search(&app).matches().is_empty() && app.search_wait(Instant::now()).is_some());
        press(&mut app, KeyCode::Enter);
        let (top, m0) = (app.top, app.rtl().module(app.top).find_net("m0").unwrap());
        assert!(app.modal.is_none());
        assert_eq!(app.selected, Some(DesignRef::Net(top, m0)));

        keys(&mut app, "/zz");
        press(&mut app, KeyCode::Enter);
        assert!(search(&app).matches().is_empty() && search(&app).query == "zz");
        assert_eq!(app.search_wait(Instant::now()), None);
    }

    #[test]
    fn a_new_layout_restarts_the_walk_over_its_items() {
        let mut app = App::new_layout(
            load_def(
                &Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/layout/alu_sky130.def"),
                None,
                PdkPreset::Sky130,
            )
            .unwrap(),
            None,
        );
        app.search_sliced = true;
        keys(&mut app, "/u_");
        finish(&mut app);
        let (rows, generation) = (search(&app).matches().len(), search(&app).generation);
        assert!(rows > 0);
        // What a flow stage does to the layout on screen.
        app.layout.overview_gen = app.fresh_gen();
        let t = Instant::now();
        app.tick_search(t);
        assert!(search(&app).matches().is_empty() && search(&app).generation > generation);
        assert!(matches!(at(&app), At::Top));
        finish(&mut app);
        assert_eq!(search(&app).matches().len(), rows);
    }

    #[test]
    fn a_lesson_switch_keeps_sliced_search_and_drops_the_walk() {
        let mut app = page(10, 0, 0);
        app.search_sliced = true;
        keys(&mut app, "/m");
        assert!(app.search_cursor.is_some());
        app.apply_loaded_lesson(crate::lab::load_lesson(1).unwrap());
        assert!(app.search_sliced && app.search_cursor.is_none());
        keys(&mut app, "/");
        assert!(
            app.search_wait(Instant::now()).is_some(),
            "the new lesson's Search is sliced"
        );
    }
}
