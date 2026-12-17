//! Search (`/`): the RTL hierarchy and the layout's own cells and nets by name.
//!
//! The list is walked by a [`SearchCursor`] kept on the [`App`]: headless,
//! each key walks it at once; in the terminal viewer it waits for a pause in
//! typing and then walks in slices between frames, so input stays live on a
//! large design.
//!
//! A query is text anywhere in a row, a `*` / `?` glob over a whole name (over
//! the path when it holds `/`), a `/regex/` over ASCII bytes, or a report path
//! (`u_rf/U_REG_0/Q`) read by exact names, down to an instance's pin.

use std::borrow::Cow;
use std::time::{Duration, Instant};

use crossterm::event::KeyCode;
use regex::bytes::{Regex, RegexBuilder};
use smol_str::SmolStr;

use super::app::{App, ViewMode};
use super::modals::Modal;
use crate::ir::{Design, DesignRef, HierarchyPath, Instance, InstanceId, ModuleId, ModuleKind};
use crate::name::{cuts, hier_name, hier_name_into, plain, strip_bus_bit, unescape_def};
use crate::phys::{CrossProbeMap, PhysRef, PhysicalLayout};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub kind: &'static str,
    pub label: String,
    /// Hierarchy level to show; `target` is selected in that level's scene.
    pub path: HierarchyPath,
    pub target: Option<DesignRef>,
    /// The pin a report path names on `target`, an instance or a cell.
    pub pin: Option<SmolStr>,
    /// Whether the instance's ports or Liberty pins list `pin`; a layout's
    /// cells list none.
    pub pin_verified: bool,
}

impl SearchHit {
    /// A row of the walk, without a pin.
    fn row(
        kind: &'static str,
        label: String,
        path: HierarchyPath,
        target: Option<DesignRef>,
    ) -> Self {
        Self {
            kind,
            label,
            path,
            target,
            pin: None,
            pin_verified: false,
        }
    }

    /// A cell or net of the layout, found by its own name.
    pub fn physical(&self) -> bool {
        matches!(
            self.target,
            Some(DesignRef::PhysicalCell(_) | DesignRef::PhysicalNet(_))
        )
    }

    /// The label, then the pin a report path names on it.
    pub(in crate::tui) fn title(&self) -> String {
        match &self.pin {
            Some(pin) if self.pin_verified => format!("{} (pin {pin})", self.label),
            Some(pin) => format!("{} (pin {pin}, unverified)", self.label),
            None => self.label.clone(),
        }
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
    /// Why nothing is listed: a `/pattern/` that does not compile.
    pub error: Option<String>,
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
            error: None,
            hits: Vec::new(),
            truncated: false,
            limit: SEARCH_PAGE,
            layout_gen,
            generation: 0,
        }
    }

    /// Entries the query matches, as far as they have been found.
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
    query: Query,
    /// When the next slice may run: the end of the typing pause.
    due: Instant,
    at: At,
    /// The modules open from the top down, each with the next child to visit.
    frames: Vec<(ModuleId, usize)>,
    path: Vec<InstanceId>,
    /// `path` by plain names, each ending in `/`, while the query matches
    /// paths; `marks` holds its length before each step down.
    hier: String,
    marks: Vec<usize>,
    /// An instance row's label, written in place.
    label: String,
    /// The match after a full page, listed once a `Down` asks for more.
    pending: Option<SearchHit>,
    /// The row a key asked for before it was found.
    target: Option<usize>,
}

impl SearchCursor {
    /// A walk of `query` from the top, due at `due`, moving to row `target`
    /// once found; a query that lists nothing ends at once.
    fn new(generation: u64, query: Query, due: Instant, target: Option<usize>) -> Self {
        let at = match query {
            Query::Nothing => At::End,
            _ => At::Top,
        };
        Self {
            generation,
            query,
            due,
            at,
            frames: Vec::new(),
            path: Vec::new(),
            hier: String::new(),
            marks: Vec::new(),
            label: String::new(),
            pending: None,
            target,
        }
    }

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

/// What a Search query asks for, read once when its walk starts.
enum Query {
    /// Lowercased text anywhere in a row's label.
    Text(String),
    /// `*` / `?` over a whole name, or over the whole path when `true`.
    Glob(String, bool),
    /// `/pattern/`: ASCII bytes, any case, in a name or in its path.
    Regex(Regex),
    /// A report path: one RTL object, or an instance and its pin, by exact
    /// names; else the layout's cells and nets.
    Path(PathQuery),
    /// An open `/pattern`, or one that does not compile.
    Nothing,
}

/// A report path as typed, and as the layout's names read in `/` form with
/// its bus brackets: whole, and cut at its last divider into cell and pin.
struct PathQuery {
    text: String,
    phys: String,
    cell_pin: Option<(String, SmolStr)>,
}

impl Query {
    /// The trimmed query: a `/regex/` only between two slashes, then a glob,
    /// then a path when it holds `/` or the layout's divider, else text.
    fn parse(query: &str, phys: Option<&PhysicalLayout>) -> Result<Self, String> {
        let q = query.trim();
        if let Some(open) = q.strip_prefix('/') {
            let Some(pat) = open.strip_suffix('/') else {
                return Ok(Self::Nothing);
            };
            let pat = pat.replace("\\/", "/");
            let re = RegexBuilder::new(&pat)
                .unicode(false)
                .case_insensitive(true)
                .build();
            return re.map(Self::Regex).map_err(|e| {
                let e = e.to_string();
                format!("regex {}", e.lines().last().unwrap_or_default().trim())
            });
        }
        if q.contains(['*', '?']) {
            return Ok(Self::Glob(q.to_owned(), q.contains('/')));
        }
        let (div, bus) = phys.map_or(('/', ('[', ']')), |p| (p.divider_char, p.bus_bit_chars));
        if !q.contains(['/', div]) {
            return Ok(Self::Text(q.to_lowercase()));
        }
        // Typed with the layout's divider, or with `/` as a report writes it.
        let d = if q.contains(div) { div } else { '/' };
        let to_phys = |s: &str| -> String {
            (hier_name(s, d).chars())
                .map(|c| match c {
                    '[' => bus.0,
                    ']' => bus.1,
                    c => c,
                })
                .collect()
        };
        let cell_pin = cuts(q, d).last().map(|c| {
            let pin = unescape_def(&q[c + d.len_utf8()..]);
            (to_phys(&q[..c]), SmolStr::from(pin))
        });
        Ok(Self::Path(PathQuery {
            text: q.to_owned(),
            phys: to_phys(q),
            cell_pin,
        }))
    }

    /// Whether matching reads a row's path from the top.
    fn wants_path(&self) -> bool {
        matches!(self, Self::Glob(_, true) | Self::Regex(_))
    }

    /// Whether a row of the walk matches: `label` as listed, `name` its own,
    /// in the module whose path `scope` holds while [`Self::wants_path`].
    fn hits(&self, label: &str, name: &str, scope: &mut String) -> bool {
        let name = match self {
            Self::Text(needle) => return contains_folded(label, needle),
            Self::Path(_) | Self::Nothing => return false,
            Self::Glob(..) | Self::Regex(_) => plain(name),
        };
        let start = scope.len();
        scope.push_str(&name);
        let hit = match self {
            Self::Glob(pat, true) => glob(pat.as_bytes(), scope.as_bytes()),
            Self::Glob(pat, false) => glob(pat.as_bytes(), name.as_bytes()),
            Self::Regex(re) => re.is_match(name.as_bytes()) || re.is_match(scope.as_bytes()),
            _ => false,
        };
        scope.truncate(start);
        hit
    }
}

/// Whether `hay` lowercased contains `needle`, itself lowercase; ASCII
/// labels are compared in place.
pub(in crate::tui) fn contains_folded(hay: &str, needle: &str) -> bool {
    if hay.is_ascii() {
        needle.is_ascii()
            && (needle.is_empty()
                || (hay.as_bytes().windows(needle.len()))
                    .any(|w| w.eq_ignore_ascii_case(needle.as_bytes())))
    } else {
        hay.to_lowercase().contains(needle)
    }
}

/// Whether `pat` matches all of `hay`, ASCII case ignored: `*` any run of
/// bytes, `?` any one.
fn glob(pat: &[u8], hay: &[u8]) -> bool {
    let (mut p, mut h) = (0, 0);
    // The last `*` seen, and the byte of `hay` it is matched up to.
    let mut star = None;
    while h < hay.len() {
        match pat.get(p) {
            Some(b'*') => {
                star = Some((p, h));
                p += 1;
            }
            Some(&c) if c == b'?' || c.eq_ignore_ascii_case(&hay[h]) => {
                p += 1;
                h += 1;
            }
            _ => {
                let Some((s, at)) = star else {
                    return false;
                };
                star = Some((s, at + 1));
                (p, h) = (s + 1, at + 1);
            }
        }
    }
    pat[p..].iter().all(|&c| c == b'*')
}

/// Whether `name` read plainly, its `\` escapes dropped as [`plain`] does, is `want`.
fn plain_is(name: &str, want: &str) -> bool {
    let name = name.trim();
    if name.contains('\\') {
        name.chars().filter(|&c| c != '\\').eq(want.chars())
    } else {
        name == want
    }
}

/// Steps `path` out of its innermost instance, and `hier` with it.
fn leave(path: &mut Vec<InstanceId>, marks: &mut Vec<usize>, hier: &mut String) {
    path.pop();
    if let Some(len) = marks.pop() {
        hier.truncate(len);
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
    /// after `delay`, headless at once. A query that lists nothing, an open
    /// or broken `/regex/`, ends its walk at once.
    pub(super) fn start_search(&mut self, mut search: Search, delay: Duration) {
        self.search_gen += 1;
        search.generation = self.search_gen;
        search.hits.clear();
        search.truncated = false;
        let phys = self.layout.phys.as_ref().filter(|_| self.layout_shown());
        let query = Query::parse(&search.query, phys);
        search.error = query.as_ref().err().cloned();
        let query = query.unwrap_or(Query::Nothing);
        let target = Some(std::mem::take(&mut search.cursor));
        let cur = SearchCursor::new(self.search_gen, query, Instant::now() + delay, target);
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
        let walk = self.walk();
        let mut visits = 0;
        while !cur.done() {
            if visits == SLICE_VISITS {
                if !more() {
                    return;
                }
                visits = 0;
            }
            visits += 1;
            if let Some(hit) = walk.visit(cur) {
                if search.hits.len() < search.limit {
                    search.hits.push(hit);
                } else {
                    cur.pending = Some(hit);
                    search.truncated = true;
                }
            }
        }
    }
}

/// What a Search walks: the RTL design below `top`, then the cells and nets
/// of a layout on screen, read against `xprobe`; the viewer's, or a design
/// alone for [`search_design`].
#[derive(Clone, Copy)]
struct Walk<'a> {
    design: Option<&'a Design>,
    top: ModuleId,
    phys: Option<&'a PhysicalLayout>,
    xprobe: Option<&'a CrossProbeMap>,
}

impl<'a> Walk<'a> {
    /// `design` alone, without a layout.
    fn design(design: &'a Design, top: ModuleId) -> Self {
        Self {
            design: Some(design),
            top,
            phys: None,
            xprobe: None,
        }
    }

    fn rtl(&self) -> &'a Design {
        self.design.expect("RTL rows have a design")
    }

    /// Steps `cur` past the next entry and offers it, `None` when it does
    /// not match or the list ended: the top, then for each path of
    /// [`App::hierarchy`] in its order, its instance and the ports and nets
    /// of a module it opens, unless a leaf; then the cells and nets of a
    /// layout on screen that have no RTL match, as the others are found by
    /// RTL name. A report path is looked up from the top instead, and the
    /// layout's every cell and net is read only when the RTL has none.
    fn visit(&self, cur: &mut SearchCursor) -> Option<SearchHit> {
        let SearchCursor {
            query,
            at,
            frames,
            path,
            hier,
            marks,
            label,
            ..
        } = cur;
        loop {
            match *at {
                At::Top if self.design.is_none() => *at = At::Phys(0),
                At::Top => {
                    if let Query::Path(q) = query {
                        let hit = self.find_path(&q.text);
                        *at = if hit.is_some() { At::End } else { At::Phys(0) };
                        return hit;
                    }
                    let top = self.rtl().module(self.top);
                    frames.push((self.top, 0));
                    *at = At::Items(self.top, 0, false);
                    return (query.hits(&top.name, &top.name, hier)).then(|| {
                        SearchHit::row(
                            "module",
                            top.name.to_string(),
                            HierarchyPath::default(),
                            None,
                        )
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
                            leave(path, marks, hier);
                        }
                        *at = At::Tree;
                        continue;
                    };
                    return (query.hits(name, name, hier)).then(|| {
                        let path = HierarchyPath(path.clone());
                        SearchHit::row(kind, name.to_string(), path, Some(target))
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
                        leave(path, marks, hier);
                        continue;
                    };
                    *next += 1;
                    label.clear();
                    label.push_str(&inst.name);
                    label.push_str(" : ");
                    label.push_str(&inst.module_name);
                    let hit = (query.hits(label, &inst.name, hier)).then(|| {
                        let target = Some(DesignRef::Instance(parent, inst.id));
                        SearchHit::row("inst", label.clone(), HierarchyPath(path.clone()), target)
                    });
                    path.push(inst.id);
                    marks.push(hier.len());
                    if query.wants_path() {
                        hier.push_str(&plain(&inst.name));
                        hier.push('/');
                    }
                    // A module already open above it is listed, not opened again.
                    let open = frames.iter().any(|(m, _)| *m == inst.module_id);
                    if !open {
                        frames.push((inst.module_id, 0));
                    }
                    *at = At::Items(inst.module_id, 0, open);
                    return hit;
                }
                At::Phys(i) => {
                    let Some(phys) = self.phys else {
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
                    let pin = if let Query::Path(q) = query {
                        // Any cell or net of that name, an RTL one's too: the
                        // RTL had none.
                        let full = hier_name_into(&name, phys.divider_char, hier);
                        let cell_pin = (q.cell_pin.as_ref())
                            .filter(|(cell, _)| kind == "cell" && full == cell);
                        let pin = (full == q.phys)
                            .then_some(None)
                            .or_else(|| cell_pin.map(|(_, pin)| Some(pin.clone())));
                        hier.clear();
                        pin
                    } else {
                        let unmatched = self.xprobe.is_none_or(|x| {
                            matches!(
                                x.resolve(item),
                                DesignRef::PhysicalCell(_) | DesignRef::PhysicalNet(_)
                            )
                        });
                        (unmatched && query.hits(&name, &name, hier)).then_some(None)
                    };
                    return pin.map(|pin| SearchHit {
                        kind,
                        label: name.to_string(),
                        path: HierarchyPath::default(),
                        target: Some(target),
                        pin,
                        pin_verified: false,
                    });
                }
                At::End => return None,
            }
        }
    }

    /// The RTL object a report path names from the top (`u_alu/n1`), or an
    /// instance and a pin its cell lists (`u_rf/U_REG_0/Q`): as typed, then
    /// without a leading `top/`, then without a last bus bit.
    fn find_path(&self, q: &str) -> Option<SearchHit> {
        let top = self.rtl().module(self.top).name.as_str();
        let tries = [
            Some(q),
            q.strip_prefix(top).and_then(|r| r.strip_prefix('/')),
        ];
        let bases = tries.map(|t| t.and_then(|t| strip_bus_bit(t, ('[', ']'))));
        tries.into_iter().chain(bases).flatten().find_map(|t| {
            let mut path = Vec::new();
            let (target, pin) = self.find_below(self.top, t, &mut path)?;
            let named = match pin {
                Some(_) => &t[..cuts(t, '/').last()?],
                None => t,
            };
            let kind = match target {
                DesignRef::Port(..) => "port",
                DesignRef::Net(..) => "net",
                _ => "inst",
            };
            Some(SearchHit {
                kind,
                label: hier_name(named, '/'),
                path: HierarchyPath(path),
                target: Some(target),
                pin_verified: pin.is_some(),
                pin,
            })
        })
    }

    /// [`Self::find_path`] below module `id`, which `path` leads to: the whole
    /// rest as an instance, a port or else a net (flattened names have `/`);
    /// an instance and its pin; else down into a module instance its first
    /// names name.
    fn find_below(
        &self,
        id: ModuleId,
        rest: &str,
        path: &mut Vec<InstanceId>,
    ) -> Option<(DesignRef, Option<SmolStr>)> {
        let design = self.rtl();
        let m = design.module(id);
        let inst = |name: &str| m.instances.iter().find(|i| plain_is(&i.name, name));
        let whole = unescape_def(rest);
        if let Some(i) = inst(&whole) {
            return Some((DesignRef::Instance(id, i.id), None));
        }
        if let Some(p) = m.ports.iter().find(|p| plain_is(&p.name, &whole)) {
            return Some((DesignRef::Port(id, p.id), None));
        }
        if let Some(n) = m.nets.iter().find(|n| plain_is(&n.name, &whole)) {
            return Some((DesignRef::Net(id, n.id), None));
        }
        let last = cuts(rest, '/').last()?;
        if let Some(i) = inst(&unescape_def(&rest[..last]))
            && let Some(pin) = self.listed_pin(i, &unescape_def(&rest[last + 1..]))
        {
            return Some((DesignRef::Instance(id, i.id), Some(pin)));
        }
        for cut in cuts(rest, '/') {
            let head = unescape_def(&rest[..cut]);
            let below = (m.instances.iter()).filter(|i| {
                plain_is(&i.name, &head)
                    && matches!(design.module(i.module_id).kind, ModuleKind::UserModule)
            });
            for i in below {
                path.push(i.id);
                if let Some(found) = self.find_below(i.module_id, &rest[cut + 1..], path) {
                    return Some(found);
                }
                path.pop();
            }
        }
        None
    }

    /// `pin` of `inst` as its Inspector row names it, when the child's ports
    /// or Liberty pins list it as typed (`D[0]`), else by its bus (`A[3]` is `A`).
    fn listed_pin(&self, inst: &Instance, pin: &str) -> Option<SmolStr> {
        let design = self.rtl();
        let child = design.module(inst.module_id);
        let cell = design.cell_meta(inst.module_id);
        let listed = |name: &&str| {
            child.find_port(name).is_some() || cell.is_some_and(|c| c.find_pin(name).is_some())
        };
        ([Some(pin), strip_bus_bit(pin, ('[', ']'))]
            .into_iter()
            .flatten())
        .find(listed)
        .map(SmolStr::from)
    }
}

/// Search's matches of `query` below `top` without a viewer, its walk run
/// to the end: the first `limit` (all for `None`), and whether more match.
/// The error is the one Search shows for a `/pattern/` that does not compile.
pub(crate) fn search_design(
    design: &Design,
    top: ModuleId,
    query: &str,
    limit: Option<usize>,
) -> Result<(Vec<SearchHit>, bool), String> {
    let walk = Walk::design(design, top);
    let mut cur = SearchCursor::new(0, Query::parse(query, None)?, Instant::now(), None);
    let mut hits = Vec::new();
    while !matches!(cur.at, At::End) {
        if let Some(hit) = walk.visit(&mut cur) {
            if limit == Some(hits.len()) {
                return Ok((hits, true));
            }
            hits.push(hit);
        }
    }
    Ok((hits, false))
}

/// The object a report path names exactly below `top`, as Search reads it
/// (`u_alu/n1`, `u_rf/U_REG_0/Q`): never a substring match or an owner.
pub(crate) fn find_design_path(design: &Design, top: ModuleId, path: &str) -> Option<SearchHit> {
    Walk::design(design, top).find_path(path)
}

impl App {
    /// The viewer's walk: its RTL, and its layout while a pane shows it.
    fn walk(&self) -> Walk<'_> {
        Walk {
            design: self.design.as_ref(),
            top: self.top,
            phys: self.layout.phys.as_ref().filter(|_| self.layout_shown()),
            xprobe: self.layout.xprobe.as_ref(),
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
                        _ => self.goto(hit.path.clone(), hit.target),
                    }
                    if let Some(pin) = &hit.pin {
                        self.status = format!("Selected {}", hit.title());
                        self.selected_pin = Some((pin.clone(), hit.pin_verified));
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
            assert_eq!(app.walk().visit(&mut cur).is_some(), own, "item {i}");
            assert!(matches!(cur.at, At::Phys(j) if j == i + 1));
        }
        assert!(mapped > 0);
        assert!(app.walk().visit(&mut cur).is_none() && matches!(cur.at, At::End));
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

    #[test]
    fn search_design_lists_what_search_does_without_a_viewer() {
        let src = "module leaf (input wire a, output wire y);\n  assign y = a;\nendmodule\n\
            module mid (input wire a, output wire y);\n  wire n0;\n\
            leaf u_l0 (.a(a), .y(n0));\n  leaf \\u_l1/x  (.a(n0), .y(y));\nendmodule\n\
            module top (input wire a, output wire y);\n  wire [3:0] bus;\n  wire \\esc/net ;\n\
            mid u_m (.a(a), .y(y));\n  mid u_n (.a(a), .y());\nendmodule\n";
        let queries = [
            "u_",
            "u_*",
            "*",
            "u_m/*",
            "/u_.*l/",
            "u_m/u_l0/y",
            "top/u_m/n0",
            "u_m/u_l1\\/x/a",
            "bus[2]",
            "esc/net",
            "/[x/",
            "/open",
            "zz",
        ];
        for q in queries {
            let mut app = App::new(parse_verilog_str(src, "q.v", None).unwrap());
            keys(&mut app, "/");
            keys(&mut app, q);
            let s = search(&app);
            match search_design(app.rtl(), app.top, q, Some(SEARCH_PAGE)) {
                Ok((hits, truncated)) => {
                    assert_eq!(s.matches(), hits.iter().collect::<Vec<_>>(), "{q}");
                    assert_eq!(s.truncated(), truncated, "{q}");
                }
                Err(e) => assert_eq!((s.error.as_ref(), s.hits.len()), (Some(&e), 0), "{q}"),
            }
        }
        // A page is the first 200 of every match, the 201st marking it cut.
        let mut app = page(250, 3, 0);
        keys(&mut app, "/m");
        let (page, cut) = search_design(app.rtl(), app.top, "m", Some(SEARCH_PAGE)).unwrap();
        let (all, whole) = search_design(app.rtl(), app.top, "m", None).unwrap();
        assert_eq!(search(&app).matches(), page.iter().collect::<Vec<_>>());
        assert!(cut && search(&app).truncated() && !whole);
        assert_eq!((page.len(), all.len()), (SEARCH_PAGE, 250));
        assert_eq!(page[..], all[..SEARCH_PAGE]);
        let pin = find_design_path(app.rtl(), app.top, "a").unwrap();
        assert_eq!((pin.kind, pin.target.is_some()), ("port", true));
        assert!(find_design_path(app.rtl(), app.top, "m").is_none());
    }
}
