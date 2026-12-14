//! Search (`/`): the RTL hierarchy and the layout's own cells and nets by name.

use crossterm::event::KeyCode;
use smol_str::SmolStr;

use super::app::{App, ViewMode};
use super::modals::Modal;
use crate::ir::{DesignRef, HierarchyPath};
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

#[derive(Debug, Clone)]
pub struct Search {
    pub query: String,
    pub cursor: usize,
    entries: Vec<SearchHit>,
    /// The lowercased label of each entry, and the entries matching `query`.
    keys: Vec<String>,
    hits: Vec<usize>,
    /// `LayoutState::overview_gen` of the layout the physical entries come from.
    layout_gen: u64,
}

impl Search {
    pub(super) fn new(entries: Vec<SearchHit>, layout_gen: u64) -> Self {
        Self {
            query: String::new(),
            cursor: 0,
            layout_gen,
            keys: entries.iter().map(|e| e.label.to_lowercase()).collect(),
            hits: (0..entries.len()).collect(),
            entries,
        }
    }

    /// Entries whose label contains the query, ignoring case.
    pub fn matches(&self) -> Vec<&SearchHit> {
        self.hits.iter().map(|&i| &self.entries[i]).collect()
    }

    /// Matches the edited query again, from the first hit.
    fn refilter(&mut self) {
        let query = self.query.to_lowercase();
        self.hits = (0..self.keys.len())
            .filter(|&i| self.keys[i].contains(&query))
            .collect();
        self.cursor = 0;
    }
}

impl App {
    /// Search rows: the RTL hierarchy, then the cells and nets of a layout on
    /// screen that have no RTL match, as the others are found by RTL name.
    pub(super) fn search_entries(&self) -> Vec<SearchHit> {
        let mut out = if self.design.is_some() {
            self.rtl_entries()
        } else {
            Vec::new()
        };
        let Some(phys) = self.layout.phys.as_ref().filter(|_| self.layout_shown()) else {
            return out;
        };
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
        out.extend(
            phys.components
                .iter()
                .filter(|c| unmatched(PhysRef::Component(c.id)))
                .map(|c| hit("cell", &c.inst_name, DesignRef::PhysicalCell(c.id))),
        );
        out.extend(
            phys.nets
                .iter()
                .filter(|n| unmatched(PhysRef::Net(n.id)))
                .map(|n| hit("net", &n.net_name, DesignRef::PhysicalNet(n.id))),
        );
        out
    }

    /// A flow stage replaced the layout under an open Search: list the new
    /// layout's items for the same query, so no row names an old item.
    pub(super) fn refresh_search(&mut self) {
        let Some(Modal::Search(search)) = &self.modal else {
            return;
        };
        if search.layout_gen == self.layout.overview_gen {
            return;
        }
        let query = search.query.clone();
        let mut fresh = Search::new(self.search_entries(), self.layout.overview_gen);
        fresh.query = query;
        fresh.refilter();
        self.modal = Some(Modal::Search(fresh));
    }

    fn rtl_entries(&self) -> Vec<SearchHit> {
        let top = self.rtl().module(self.top);
        let mut out = vec![SearchHit {
            kind: "module",
            label: top.name.to_string(),
            path: HierarchyPath::default(),
            target: None,
        }];
        for path in self.hierarchy() {
            if let Some(inst) = self.instance_at(&path) {
                let parent = &path[..path.len() - 1];
                out.push(SearchHit {
                    kind: "inst",
                    label: format!("{} : {}", inst.name, inst.module_name),
                    path: HierarchyPath(parent.to_vec()),
                    target: Some(DesignRef::Instance(self.module_at(parent), inst.id)),
                });
            }
            let id = self.module_at(&path);
            let module = self.rtl().module(id);
            if module.kind.is_leaf() {
                continue;
            }
            for port in &module.ports {
                out.push(SearchHit {
                    kind: "port",
                    label: port.name.to_string(),
                    path: HierarchyPath(path.clone()),
                    target: Some(DesignRef::Port(id, port.id)),
                });
            }
            for net in &module.nets {
                out.push(SearchHit {
                    kind: "net",
                    label: net.name.to_string(),
                    path: HierarchyPath(path.clone()),
                    target: Some(DesignRef::Net(id, net.id)),
                });
            }
        }
        out
    }

    pub(super) fn search_key(&mut self, code: KeyCode) {
        self.refresh_search();
        let Some(Modal::Search(search)) = &mut self.modal else {
            return;
        };
        match code {
            KeyCode::Esc => self.modal = None,
            KeyCode::Enter => {
                if let Some(&i) = search.hits.get(search.cursor) {
                    let hit = search.entries[i].clone();
                    self.modal = None;
                    match hit.target {
                        // A layout item: select it and centre the layout on it
                        // when it has an extent; the RTL level stays.
                        Some(target) if hit.physical() => {
                            self.select_ref(Some(target), false);
                            self.center_pane(self.view_mode == ViewMode::Split, target);
                        }
                        _ => self.goto(hit.path, hit.target),
                    }
                }
            }
            KeyCode::Up => search.cursor = search.cursor.saturating_sub(1),
            KeyCode::Down => {
                search.cursor = (search.cursor + 1).min(search.hits.len().saturating_sub(1));
            }
            KeyCode::Backspace => {
                search.query.pop();
                search.refilter();
            }
            KeyCode::Char(c) => {
                search.query.push(c);
                search.refilter();
            }
            _ => {}
        }
    }
}
