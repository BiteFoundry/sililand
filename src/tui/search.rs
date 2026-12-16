//! Search (`/`): the RTL hierarchy and the layout's own cells and nets by name.

use crossterm::event::KeyCode;
use smol_str::SmolStr;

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

/// The matches of one query, entry by entry, up to a limit.
struct Finder {
    needle: String,
    limit: usize,
    hits: Vec<SearchHit>,
    truncated: bool,
}

impl Finder {
    /// Takes the entry labelled `label` when it matches; `false` once a
    /// match past the limit shows that more entries match.
    fn offer(&mut self, label: &str, hit: impl FnOnce() -> SearchHit) -> bool {
        if !contains_folded(label, &self.needle) {
            return true;
        }
        if self.hits.len() == self.limit {
            self.truncated = true;
            return false;
        }
        self.hits.push(hit());
        true
    }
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

impl App {
    /// Lists the matches of `search`'s query: the RTL hierarchy, then the
    /// cells and nets of a layout on screen that have no RTL match, as the
    /// others are found by RTL name.
    pub(super) fn fill_search(&self, search: &mut Search) {
        let mut find = Finder {
            needle: search.query.to_lowercase(),
            limit: search.limit,
            hits: Vec::new(),
            truncated: false,
        };
        if (self.design.is_none() || self.find_rtl(&mut find))
            && let Some(phys) = (self.layout.phys.as_ref()).filter(|_| self.layout_shown())
        {
            let unmatched = |r: PhysRef| {
                self.layout.xprobe.as_ref().is_none_or(|x| {
                    matches!(
                        x.resolve(r),
                        DesignRef::PhysicalCell(_) | DesignRef::PhysicalNet(_)
                    )
                })
            };
            let hit = |kind, label: &SmolStr, target| SearchHit {
                kind,
                label: label.to_string(),
                path: HierarchyPath::default(),
                target: Some(target),
            };
            let cells = (phys.components.iter())
                .filter(|c| unmatched(PhysRef::Component(c.id)))
                .map(|c| ("cell", &c.inst_name, DesignRef::PhysicalCell(c.id)));
            let nets = (phys.nets.iter())
                .filter(|n| unmatched(PhysRef::Net(n.id)))
                .map(|n| ("net", &n.net_name, DesignRef::PhysicalNet(n.id)));
            for (kind, label, target) in cells.chain(nets) {
                if !find.offer(label, || hit(kind, label, target)) {
                    break;
                }
            }
        }
        search.hits = find.hits;
        search.truncated = find.truncated;
    }

    /// The RTL rows of [`Self::fill_search`]: the top, then for each path of
    /// [`Self::hierarchy`] in its order, its instance and the ports and nets
    /// of a module it opens; `false` once the limit is passed.
    fn find_rtl(&self, find: &mut Finder) -> bool {
        let top = self.rtl().module(self.top);
        let found = find.offer(&top.name, || SearchHit {
            kind: "module",
            label: top.name.to_string(),
            path: HierarchyPath::default(),
            target: None,
        });
        if !found || !self.find_ports_and_nets(find, &[], self.top) {
            return false;
        }
        // The modules open from the top down, each with the next child to visit.
        let mut frames = vec![(self.top, 0)];
        let mut path: Vec<InstanceId> = Vec::new();
        let mut label = String::new();
        while let Some((module_id, next)) = frames.last_mut() {
            let module = self.rtl().module(*module_id);
            let Some(inst) = module.instances.get(*next) else {
                frames.pop();
                path.pop();
                continue;
            };
            *next += 1;
            let parent = *module_id;
            label.clear();
            label.push_str(&inst.name);
            label.push_str(" : ");
            label.push_str(&inst.module_name);
            let found = find.offer(&label, || SearchHit {
                kind: "inst",
                label: label.clone(),
                path: HierarchyPath(path.clone()),
                target: Some(DesignRef::Instance(parent, inst.id)),
            });
            path.push(inst.id);
            if !found || !self.find_ports_and_nets(find, &path, inst.module_id) {
                return false;
            }
            // A module already open above it is listed, not opened again.
            if frames.iter().any(|(m, _)| *m == inst.module_id) {
                path.pop();
            } else {
                frames.push((inst.module_id, 0));
            }
        }
        true
    }

    /// The ports and nets of module `id` at `path`, unless it is a leaf.
    fn find_ports_and_nets(&self, find: &mut Finder, path: &[InstanceId], id: ModuleId) -> bool {
        let module = self.rtl().module(id);
        if module.kind.is_leaf() {
            return true;
        }
        let at = || HierarchyPath(path.to_vec());
        let ports = (module.ports.iter()).map(|p| ("port", &p.name, DesignRef::Port(id, p.id)));
        let nets = (module.nets.iter()).map(|n| ("net", &n.name, DesignRef::Net(id, n.id)));
        ports.chain(nets).all(|(kind, label, target)| {
            find.offer(label, || SearchHit {
                kind,
                label: label.to_string(),
                path: at(),
                target: Some(target),
            })
        })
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
        self.fill_search(&mut search);
        search.cursor = search.cursor.min(search.hits.len().saturating_sub(1));
        self.modal = Some(Modal::Search(search));
    }

    pub(super) fn search_key(&mut self, code: KeyCode) {
        self.refresh_search();
        if !matches!(self.modal, Some(Modal::Search(_))) {
            return;
        }
        let Some(Modal::Search(mut search)) = self.modal.take() else {
            return;
        };
        match code {
            KeyCode::Esc => return,
            KeyCode::Enter => {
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
            KeyCode::Up => search.cursor = search.cursor.saturating_sub(1),
            KeyCode::Down => {
                // Past the last match found, the next ones are found.
                if search.cursor + 1 >= search.hits.len() && search.truncated {
                    search.limit += SEARCH_PAGE;
                    self.fill_search(&mut search);
                }
                search.cursor = (search.cursor + 1).min(search.hits.len().saturating_sub(1));
            }
            KeyCode::Backspace | KeyCode::Char(_) => {
                if let KeyCode::Char(c) = code {
                    search.query.push(c);
                } else {
                    search.query.pop();
                }
                search.cursor = 0;
                search.limit = SEARCH_PAGE;
                self.fill_search(&mut search);
            }
            _ => {}
        }
        self.modal = Some(Modal::Search(search));
    }
}
