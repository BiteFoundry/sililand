use super::*;

impl App {
    /// Selects `target`, an item of the Gate netlist when `is_gate`. Each
    /// active cone follows it as its seed, and ends where there is none.
    pub(in crate::tui) fn select_ref(&mut self, target: Option<DesignRef>, is_gate: bool) {
        self.selected = target;
        self.selected_pin = None;
        for pane in [&mut self.left, &mut self.right] {
            pane.focus_meta
                .iter_mut()
                .for_each(|m| m.selected_card = None);
        }
        let mut redraw = (self.compare.as_mut())
            .map(|c| c.selected_is_gate = is_gate)
            .is_some();
        for gate in [false, true] {
            // A Cone focus keeps its cone pinned while items in it are picked.
            if self.schematic_focus == (SchematicFocus::Cone { gate }) {
                continue;
            }
            if let Some(dir) = self.cone_of(gate).map(|c| c.dir) {
                let cone = (self.cone_seed(gate)).map(|seed| self.pane_cone(gate, seed, dir));
                *self.cone_slot(gate) = cone;
                redraw = true;
            }
        }
        if redraw {
            for right in [false, true] {
                if self.schematic_shown(right) {
                    self.sync_cone_layer(right);
                }
            }
            self.bump_inspector_overlay();
        }
        self.sync_waveform_selection();
    }

    /// `Esc`: no selection, so no cone on either pane.
    pub(in crate::tui) fn clear_selection_and_cones(&mut self) {
        self.select_ref(None, false);
    }

    /// Shows the gate-level netlist `gate` beside the RTL in a Compare
    /// Split, its `gate_top` matched to the RTL top.
    pub fn set_compare(&mut self, gate: Design, gate_top: ModuleId) {
        let map = CompareMap::build(self.rtl(), self.top, &gate, gate_top);
        self.compare = Some(CompareState {
            design: gate,
            top: gate_top,
            map,
            selected_is_gate: false,
            solo_gate: false,
            cone: None,
        });
        self.cone_graphs = Default::default();
        if let Some(vcd) = &mut self.vcd {
            vcd.root_scopes[1] = None;
        }
        self.cluster_stack[1].clear();
        self.analyze_spice();
        self.set_view(ViewMode::Split);
    }

    /// `c` in Compare's Split: centres the other pane on what the selection
    /// stands for there, the RTL back at its top for an owner there.
    pub(in crate::tui) fn center_opposite(&mut self, right: bool) {
        let other = !right;
        let gate = self.is_gate_pane(other);
        let targets = self.pane_targets(gate);
        let top = self.top;
        let at_top = |r: &DesignRef| matches!(r, DesignRef::Instance(m, _) | DesignRef::Port(m, _) | DesignRef::Net(m, _) if *m == top);
        if !gate && !self.path.0.is_empty() && targets.iter().any(at_top) {
            self.path = HierarchyPath::default();
            self.cone = None;
            self.reset_focus();
            self.relayout();
        }
        if self.center_pane_on(other, &targets) {
            self.mark_mission(MissionGoal::CenterOpposite);
        } else {
            self.status = "No match in opposite pane".to_string();
        }
    }

    /// Whether keys act on the right pane in Split: its canvas or the layout's
    /// Layers have focus, or a side panel entered from the right canvas.
    pub(in crate::tui) fn right_active(&self) -> bool {
        self.view_mode == ViewMode::Split
            && match self.focus {
                Focus::Canvas => false,
                Focus::RightCanvas | Focus::Layers => true,
                Focus::Hierarchy | Focus::Inspector => self.last_canvas_right,
                // The panel acts on the schematic of the design it lists.
                Focus::Waveform | Focus::Sandbox => {
                    self.vcd.as_ref().is_some_and(|v| v.active_is_gate) && self.is_gate_pane(true)
                }
                // The cut line is over the layout, the right pane of Split.
                Focus::CrossSection => true,
            }
    }

    pub(in crate::tui) fn set_focus(&mut self, focus: Focus) {
        self.focus = focus;
        if matches!(focus, Focus::Canvas | Focus::RightCanvas) {
            self.last_canvas_right = focus == Focus::RightCanvas;
            self.sync_vcd_side();
        }
    }

    /// What the main pane, or the right pane of Split, shows.
    pub(in crate::tui) fn pane_view(&self, right: bool) -> ViewMode {
        match (self.view_mode, right) {
            (ViewMode::Split, false) => ViewMode::Schematic,
            (ViewMode::Split, true) if self.layout.phys.is_some() || self.flow.is_some() => {
                ViewMode::Layout
            }
            (ViewMode::Split, true) if self.compare.is_some() => ViewMode::Schematic,
            (ViewMode::Split, true) => ViewMode::Pnr,
            (mode, _) => mode,
        }
    }

    /// Every instance path under the top, depth first, starting with the top.
    /// An instance of a module already open above it on its path is listed
    /// but not opened again, so recursive modules end.
    pub fn hierarchy(&self) -> Vec<Vec<InstanceId>> {
        let mut out = Vec::new();
        // Each path with the modules from the top down to the one it opens.
        let mut stack = vec![(Vec::new(), vec![self.top])];
        while let Some((path, modules)) = stack.pop() {
            let (&module, ancestors) = modules.split_last().expect("the top is on every path");
            if !ancestors.contains(&module) {
                for inst in self.rtl().module(module).instances.iter().rev() {
                    let mut child = path.clone();
                    child.push(inst.id);
                    let mut chain = modules.clone();
                    chain.push(inst.module_id);
                    stack.push((child, chain));
                }
            }
            out.push(path);
        }
        out
    }

    /// Sidebar rows: the top plus the children of every level on the current
    /// path, depth first; only the levels on the path are expanded.
    pub fn tree_rows(&self) -> Vec<Vec<InstanceId>> {
        let mut out = Vec::new();
        let mut stack = vec![Vec::new()];
        while let Some(path) = stack.pop() {
            if self.path.0.starts_with(&path) {
                let module = self.rtl().module(self.module_at(&path));
                for inst in module.instances.iter().rev() {
                    let mut child = path.clone();
                    child.push(inst.id);
                    stack.push(child);
                }
            }
            out.push(path);
        }
        out
    }

    /// How many rows [`Self::tree_rows`] has: the top, then the children of
    /// each module on the current path.
    pub fn tree_row_count(&self) -> usize {
        let path = &self.path.0;
        let children = (0..=path.len()).map(|k| {
            self.rtl()
                .module(self.module_at(&path[..k]))
                .instances
                .len()
        });
        1 + children.sum::<usize>()
    }

    /// The rows of [`Self::tree_rows`] from `offset`, at most `len` of them,
    /// skipping the others without listing them.
    pub(in crate::tui) fn tree_rows_slice(&self, offset: usize, len: usize) -> Vec<TreeRow> {
        let path = &self.path.0;
        let modules: Vec<&Module> = (0..=path.len())
            .map(|k| self.rtl().module(self.module_at(&path[..k])))
            .collect();
        // Each level lists its children up to the next instance on the path,
        // the levels below it, then its other children.
        let split: Vec<usize> = (0..path.len())
            .map(|k| {
                let at = modules[k].instances.iter().position(|i| i.id == path[k]);
                at.map_or(0, |at| at + 1)
            })
            .collect();
        let deepest = (path.len(), 0..modules[path.len()].instances.len());
        let segments = (0..path.len())
            .map(|k| (k, 0..split[k]))
            .chain([deepest])
            .chain(
                (0..path.len())
                    .rev()
                    .map(|k| (k, split[k]..modules[k].instances.len())),
            );
        let mut out = Vec::new();
        let mut skip = offset;
        if skip == 0 && len > 0 {
            out.push(TreeRow { path: Vec::new() });
        } else {
            skip -= 1;
        }
        for (k, range) in segments {
            if out.len() >= len {
                break;
            }
            if skip >= range.len() {
                skip -= range.len();
                continue;
            }
            for i in range.skip(std::mem::take(&mut skip)) {
                if out.len() >= len {
                    break;
                }
                let mut row = path[..k].to_vec();
                row.push(modules[k].instances[i].id);
                out.push(TreeRow { path: row });
            }
        }
        out
    }

    /// Rebuilds the layout pane's scene for its camera, layers and depth.
    pub(in crate::tui) fn requery(&mut self) {
        let right = match self.view_mode {
            ViewMode::Layout => false,
            ViewMode::Split => true,
            _ => return,
        };
        // A canvas without area lists the layout's layers; its query and
        // overlays wait for the canvas's first size.
        let (w, h) = self.pane(right).canvas_size();
        if w == 0.0 || h == 0.0 {
            let Some(phys) = &self.layout.phys else {
                return;
            };
            let pane = if right {
                &mut self.right
            } else {
                &mut self.left
            };
            let mut scene = std::mem::replace(&mut pane.scene, Scene::empty());
            scene.items.clear();
            scene.module_id = ModuleId(0);
            scene.title.clone_from(&phys.title);
            scene.layers.clone_from(&phys.layers);
            scene.bounds = phys.bounds;
            scene.isotropic_svg = true;
            // A depth limit hides the cells below it; the whole-die map would show them.
            scene.die_map = if self.layout.max_depth.is_none() {
                phys.die_map.clone()
            } else {
                None
            };
            return self.put_scene(right, scene);
        }
        self.ensure_congestion();
        self.ensure_vcd_activity();
        let Some(phys) = &self.layout.phys else {
            return;
        };
        let camera = self.render_camera(right);
        let view = camera.viewport_aabb(w, h);
        let key = (
            right,
            camera.zoom.to_bits(),
            self.layout.max_depth,
            self.layout.overview_gen,
            self.overlay_gen,
        );
        // The last query still serves while the whole viewport is inside it.
        let inside = |area: Aabb| {
            area.contains(Point::new(view.min_x, view.min_y))
                && area.contains(Point::new(view.max_x, view.max_y))
        };
        // A gliding pane keeps a scene queried at a nearby zoom; a settled
        // one needs its exact zoom.
        let animating = self.pane_animating(right);
        let serves = |k: QueryKey| {
            let ratio = camera.zoom / f64::from_bits(k.1);
            (k.0, k.2, k.3, k.4) == (key.0, key.2, key.3, key.4)
                && if animating {
                    (ZOOM_HYSTERESIS_LO..=ZOOM_HYSTERESIS_HI).contains(&ratio)
                } else {
                    k.1 == key.1
                }
        };
        if self
            .layout
            .last_query
            .is_some_and(|(k, area)| serves(k) && inside(area))
        {
            return;
        }
        let (mx, my) = (view.width() * OVERSCAN, view.height() * OVERSCAN);
        let area = Aabb::new(
            view.min_x - mx,
            view.min_y - my,
            view.max_x + mx,
            view.max_y + my,
        );
        let pane = if right {
            &mut self.right
        } else {
            &mut self.left
        };
        // Exact while the queried area, overscan included, holds at most
        // `VIEWPORT_ITEM_BUDGET` unselectable shapes. Zooming in keeps the
        // capacity a zoomed-out chip grew, which the budget bounds.
        let mut scene = std::mem::replace(&mut pane.scene, Scene::empty());
        phys.query_viewport_budgeted_into(
            area,
            camera.zoom,
            self.layout.max_depth,
            self.layout.xprobe.as_ref(),
            VIEWPORT_ITEM_BUDGET,
            &mut scene,
        );
        self.layout_rc(&mut scene);
        let summary = self.layout_overlays(&mut scene);
        self.layout_analysis(&mut scene);
        self.layout_drc(&mut scene, Some(area));
        // What the overlay matched depends on the area queried.
        if let Some(sta) = &mut self.sta
            && sta.layout_summary != summary
        {
            sta.layout_summary = summary;
            self.inspector_cache = None;
        }
        self.put_scene(right, scene);
        self.layout.last_query = Some((key, area));
    }

    /// Fits every pane on screen to its whole scene, a layout to the whole
    /// chip, at once: a new view or module does not glide in.
    pub fn fit(&mut self) {
        self.fit_pane(false);
        if self.view_mode == ViewMode::Split {
            self.fit_pane(true);
        }
        self.snap_displays();
        self.requery();
    }

    /// Fits one pane; an empty canvas, or a flow's layout before its first
    /// stage, is fitted once it has room and something to show. That first
    /// fit shows at once; later ones glide.
    pub(in crate::tui) fn fit_pane(&mut self, right: bool) {
        let (w, h) = self.pane(right).canvas_size();
        let view = self.pane_view(right);
        let pending =
            w == 0.0 || h == 0.0 || (view == ViewMode::Layout && self.layout.phys.is_none());
        let was_fitted = self.pane(right).fitted;
        self.pane_mut(right).fitted = !pending;
        if pending {
            return;
        }
        let bounds = match (&self.layout.phys, view) {
            (Some(phys), ViewMode::Layout) => phys.bounds,
            _ => self.pane(right).scene.bounds,
        };
        let pane = self.pane_mut(right);
        pane.camera.fit_to(bounds, w, h);
        if !was_fitted {
            pane.snap_display();
        }
    }

    /// Takes the canvases of a new frame layout. A pane gets its first fit
    /// once it has room; after that a resize keeps the world point at its
    /// centre and its zoom, and a hidden pane keeps both until it returns.
    pub(in crate::tui) fn set_canvases(&mut self, canvas: Rect, right_canvas: Rect) {
        let mut changed = false;
        for (right, rect) in [(false, canvas), (true, right_canvas)] {
            let pane = self.pane_mut(right);
            if std::mem::replace(&mut pane.canvas, rect) == rect || rect.is_empty() {
                continue;
            }
            let view = pane.view();
            pane.history.size = (f64::from(rect.width), f64::from(rect.height));
            if pane.fitted {
                pane.place(view);
                pane.snap_display();
            } else {
                self.fit_pane(right);
            }
            changed = true;
        }
        if changed {
            self.requery();
        }
    }

    /// Forgets the `z` steps of both panes when what they show changes.
    pub(super) fn reset_history(&mut self) {
        for pane in [&mut self.left, &mut self.right] {
            let history = &mut pane.history;
            history.undo.clear();
            history.redo.clear();
            history.panning = false;
        }
    }

    /// Shows the module at `path` (fitted, when the level changes) and selects
    /// `target` in it, centred on screen. Search and the hierarchy find RTL
    /// items, so the Gate shown alone gives way to Compare's Split.
    pub fn goto(&mut self, path: HierarchyPath, target: Option<DesignRef>) {
        self.open_level(path, target, true);
    }

    /// [`Self::goto`], centred on `target` only when `centre`.
    fn open_level(&mut self, path: HierarchyPath, target: Option<DesignRef>, centre: bool) {
        if (self.compare.as_mut()).is_some_and(|c| std::mem::take(&mut c.solo_gate)) {
            self.set_focus(Focus::Canvas);
            self.set_view(ViewMode::Split);
        }
        let level = path != self.path;
        if level {
            self.reset_focus();
            self.path = path;
            self.reset_history();
            self.relayout();
            self.fit();
        }
        self.select_ref(target, false);
        if centre
            && let Some(target) = target
            && !self.center_pane_on(false, &[target])
            && self.reveal(target)
        {
            self.center_pane(false, target);
        }
        // Another level shows where it ends up, without a glide.
        if level {
            self.snap_displays();
            self.requery();
            self.invalidate_timing_views();
        }
    }

    /// Shows the module at `self.path` in the current view.
    pub(super) fn relayout(&mut self) {
        self.show_module();
        // Each level's row comes after the rows of its parent's earlier children.
        let path = &self.path.0;
        self.tree_cursor = (0..path.len())
            .map(|k| {
                let parent = self.rtl().module(self.module_at(&path[..k]));
                1 + parent
                    .instances
                    .iter()
                    .position(|i| i.id == path[k])
                    .unwrap_or(0)
            })
            .sum();
    }

    /// Shows the current module in `mode`, fitted and centred on the
    /// selection, which is kept.
    pub(in crate::tui) fn set_view(&mut self, mode: ViewMode) {
        if self.view_mode == ViewMode::Split && mode != ViewMode::Split {
            self.right.surface.clear_graphics();
            // An image the pane leaves behind is wiped with the terminal.
            self.needs_terminal_clear |= graphic(self.right.surface.kind());
        }
        self.view_mode = mode;
        self.ruler = None;
        // The cut line moves with the layout between Split and Layout.
        if !self.layout_shown() {
            self.close_cross_section();
        }
        if (self.sandbox.as_ref()).is_some_and(|sb| !self.sandbox_owner_shown(sb.gate)) {
            self.exit_sandbox();
        }
        if !self.focus_order().contains(&self.focus) {
            self.set_focus(Focus::Canvas);
        }
        self.sync_vcd_side();
        self.reset_history();
        // Fit and centre on the canvases of the new view, not the old one.
        self.layout_canvases();
        self.show_module();
        self.fit();
        // What the selection stands for in the design now shown.
        let targets = self.pane_targets(self.is_gate_pane(false));
        self.center_pane_on(false, &targets);
        self.snap_displays();
        self.requery();
        self.forget_parity();
        self.invalidate_timing_views();
    }

    /// Builds the current module's scenes in the current view; the layout is
    /// queried by [`App::requery`].
    fn show_module(&mut self) {
        self.relink_vcd();
        for pane in [&mut self.left, &mut self.right] {
            (pane.is_summary, pane.is_compact, pane.focus_meta) = (false, false, None);
        }
        match self.view_mode {
            ViewMode::Layout => {}
            ViewMode::Pnr => self.show_pnr(),
            ViewMode::Schematic | ViewMode::Split => {
                self.rebuild_schematic();
                if self.pnr_shown() {
                    self.show_pnr();
                }
            }
        }
    }

    /// Lays the schematics on screen out again for [`App::schematic_focus`],
    /// with the kept layer visibility, PG setting and overlays; the cameras stay.
    pub(in crate::tui) fn rebuild_schematic(&mut self) {
        for right in [false, true] {
            if !self.schematic_shown(right) {
                continue;
            }
            let gate = self.is_gate_pane(right);
            let focused = match self.schematic_focus {
                SchematicFocus::Path { side_loads } => self.path_scene(gate, side_loads),
                SchematicFocus::Cone { gate: g } if g == gate => self.cone_scene(gate),
                SchematicFocus::SpiceDeck { show_context } => self.spice_scene(gate, show_context),
                SchematicFocus::Cluster { gate: g } | SchematicFocus::ClusterSubset { gate: g }
                    if g == gate =>
                {
                    self.cluster_scene(gate)
                }
                _ => None,
            };
            let (scene, summary, meta) = focused.unwrap_or_else(|| self.full_scene(gate));
            let pane = self.pane_mut(right);
            pane.is_compact = !summary && meta.is_some();
            (pane.is_summary, pane.focus_meta) = (summary, meta);
            self.put_schematic(right, scene);
        }
        // A focus no pane shows gives way to the whole module.
        if self.focus_label().is_none() {
            self.reset_focus();
        }
    }

    /// A design's whole module, or the cluster cards of one too large to lay out.
    fn full_scene(&self, gate: bool) -> Shown {
        let (design, module) = self.design_of(gate);
        if too_large(design.module(module)) {
            return shown_cards(self.cluster_cards(gate, None, 0), String::new());
        }
        let scene = layout_module_with_pg(design, module, self.show_pg);
        (self.with_layers(scene), false, None)
    }

    /// A design's cluster cards, of `subset` cut at prefix `depth`.
    fn cluster_cards(
        &self,
        gate: bool,
        subset: Option<&[InstanceId]>,
        depth: usize,
    ) -> ClusterSummary {
        let (design, module) = self.design_of(gate);
        let timing = self.sta.as_ref().and_then(|s| s.bundle.timing.as_ref());
        let path = self.hier_path(gate);
        cluster_summary_scene(
            design,
            module,
            &path,
            subset,
            depth,
            timing,
            self.spef.as_ref(),
        )
    }

    /// A design's cluster cards in a Cluster focus, of the card opened last:
    /// its members laid out in a ClusterSubset focus, or once they make
    /// fewer than two cards, unless they are too many to lay out.
    fn cluster_scene(&mut self, gate: bool) -> Option<Shown> {
        let (design, module) = self.design_of(gate);
        let frame = self.cluster_stack[usize::from(gate)].last();
        let label = frame.map_or_else(
            || "Clusters".to_string(),
            |f| match &f.key {
                ClusterKey::Instance(id) => design.module(module).instance(*id).name.to_string(),
                ClusterKey::Prefix(p) => format!("{p}/"),
                ClusterKey::CellType(t) => t.to_string(),
                ClusterKey::Other(_) => "(other)".to_string(),
            },
        );
        let (members, depth) = frame.map_or((None, 0), |f| (Some(f.members.clone()), f.depth));
        let cards = (self.schematic_focus == SchematicFocus::Cluster { gate })
            .then(|| self.cluster_cards(gate, members.as_deref(), depth));
        let members = match (cards, members) {
            (Some(s), _) if s.cards.len() >= 2 => return Some(shown_cards(s, label)),
            (_, None) => {
                self.status = format!("{}: no clusters to show", design.module(module).name);
                return None;
            }
            (_, Some(members)) => members,
        };
        let m = design.module(module);
        let nets = (members.iter())
            .flat_map(|&i| &m.instance(i).connections)
            .flat_map(|c| c.net_ids.iter().copied());
        let laid = layout_subset(
            design,
            module,
            &members,
            &[],
            &whole(nets.collect()),
            self.show_pg,
            &m.name,
        );
        if let Err(CompactError::TooLarge { nodes, limit }) = laid {
            self.status = format!("{label}: {nodes} boxes, over {limit}; its clusters show");
            self.schematic_focus = SchematicFocus::Cluster { gate };
            return Some(shown_cards(
                self.cluster_cards(gate, Some(&members), depth),
                label,
            ));
        }
        self.schematic_focus = SchematicFocus::ClusterSubset { gate };
        self.compact(gate, laid, label)
    }

    /// `scene` with the schematic layers shown as the viewer shows them.
    fn with_layers(&self, mut scene: Scene) -> Scene {
        for (layer, &visible) in scene.layers.iter_mut().zip(&self.schematic_layers) {
            layer.visible = visible;
        }
        scene
    }

    /// A compact layout titled by its module, or `None` with a notice.
    fn compact(
        &mut self,
        gate: bool,
        laid: Result<CompactLayout, CompactError>,
        label: String,
    ) -> Option<Shown> {
        let (design, module) = self.design_of(gate);
        let name = design.module(module).name.clone();
        match laid {
            Ok(mut c) => {
                c.scene.title = name;
                let meta = FocusMeta {
                    label,
                    compact: Some(c.meta),
                    ..FocusMeta::default()
                };
                Some((self.with_layers(c.scene), false, Some(meta)))
            }
            Err(err) => {
                self.status = match err {
                    CompactError::Empty => format!("{label}: nothing of it in {name}"),
                    CompactError::TooLarge { nodes, limit } => {
                        format!("{label}: {nodes} boxes in {name}, over {limit}")
                    }
                };
                None
            }
        }
    }

    /// The active timing path in a design's module, its side loads with `side_loads`.
    fn path_scene(&mut self, gate: bool, side_loads: bool) -> Option<Shown> {
        let sta = self.sta.as_ref()?;
        let label = format!("Path {}/{}", sta.active_path + 1, sta.path_count());
        let opts = CompactPathOptions {
            show_side_loads: side_loads,
            ..CompactPathOptions::default()
        };
        let (design, module) = self.design_of(gate);
        let path = self.hier_path(gate);
        let laid = layout_timing_path(
            design,
            module,
            &path,
            sta.active_timing_path()?,
            self.show_pg,
            opts,
        );
        self.compact(gate, laid, label)
    }

    /// A design's pinned cone: its cells, ports and nets, the seed among them.
    fn cone_scene(&mut self, gate: bool) -> Option<Shown> {
        let Some(cone) = self.cone_of(gate) else {
            self.status = "No logic cone to focus: B / F traces one".to_string();
            return None;
        };
        let (design, module) = self.design_of(gate);
        let mut insts: Vec<InstanceId> =
            (cone.fanin_instances.iter().chain(&cone.fanout_instances))
                .copied()
                .collect();
        let mut ports: Vec<PortId> = (cone.fanin_ports.iter().chain(&cone.fanout_ports))
            .copied()
            .collect();
        let mut nets: Vec<NetId> = (cone.fanin_nets.iter().chain(&cone.fanout_nets))
            .copied()
            .collect();
        match cone.seed {
            DesignRef::Instance(_, i) => insts.push(i),
            DesignRef::Port(_, p) => ports.push(p),
            DesignRef::Net(_, n) => nets.push(n),
            _ => {}
        }
        let name = &design.module(module).name;
        let laid = layout_subset(
            design,
            module,
            &insts,
            &ports,
            &whole(nets),
            self.show_pg,
            name,
        );
        self.compact(gate, laid, "Cone View".to_string())
    }

    /// The cells and nets a design's SPICE deck holds, with `context` the
    /// drivers, loads and ports it cuts off.
    fn spice_scene(&mut self, gate: bool, context: bool) -> Option<Shown> {
        let report = self.spice_report(gate)?;
        let (design, module) = self.design_of(gate);
        if report.module != module {
            return None;
        }
        let mut insts: Vec<InstanceId> = report.instances.iter().map(|m| m.inst).collect();
        let bits: Vec<BitKey> = report.nets.iter().map(|n| n.key).collect();
        let mut ports = Vec::new();
        for n in report.nets.iter().filter(|_| context) {
            insts.extend(
                n.excluded_drivers
                    .iter()
                    .chain(&n.excluded_loads)
                    .map(|p| p.inst),
            );
            ports.extend_from_slice(&n.excluded_ports);
        }
        let name = &design.module(module).name;
        let laid = layout_subset(design, module, &insts, &ports, &bits, self.show_pg, name);
        let label = if context { "SPICE+Ctx" } else { "SPICE" };
        self.compact(gate, laid, label.to_string())
    }

    /// The cut report of a design's SPICE deck.
    pub(in crate::tui) fn spice_report(&self, gate: bool) -> Option<&SpiceCutReport> {
        let spice = self.spice.as_ref()?;
        if gate {
            spice.gate_report.as_ref()
        } else {
            spice.rtl_report.as_ref()
        }
    }

    /// The instance path to the module a design's schematic shows.
    pub(super) fn hier_path(&self, gate: bool) -> HierarchyPath {
        if gate {
            HierarchyPath::default()
        } else {
            self.path.clone()
        }
    }

    /// [`Self::rebuild_schematic`], each pane whose focus or summary changed
    /// fitted afresh: its `z` steps go, its canvas size stays, and a layout
    /// beside it keeps its camera.
    pub(in crate::tui) fn refocus(&mut self) {
        let was = [false, true].map(|right| self.pane(right).focus_meta.is_some());
        self.rebuild_schematic();
        for right in [false, true] {
            if self.schematic_shown(right)
                && (was[usize::from(right)] || self.pane(right).focus_meta.is_some())
            {
                let history = &mut self.pane_mut(right).history;
                (history.undo, history.redo, history.panning) = (Vec::new(), Vec::new(), false);
                self.fit_pane(right);
                self.pane_mut(right).snap_display();
            }
        }
        self.bump_inspector_overlay();
    }

    /// Shows `focus` on the schematics on screen, the SPICE deck's from the
    /// RTL top; a focus no pane on screen can show ends at once.
    pub fn set_schematic_focus(&mut self, focus: SchematicFocus) {
        if matches!(focus, SchematicFocus::SpiceDeck { .. }) && !self.path.0.is_empty() {
            self.open_level(HierarchyPath::default(), None, false);
        }
        self.reset_focus();
        self.schematic_focus = focus;
        self.refocus();
        if let Some(label) = self.focus_label() {
            self.status = format!("Focus: {label} (Esc: whole module)");
        } else if focus == SchematicFocus::Full {
            self.status.clear();
        } else if !self.any_schematic_shown() {
            self.schematic_focus = SchematicFocus::Full;
            self.status = "Focus needs a schematic on screen".to_string();
        }
        self.requery();
    }

    /// `i`: the whole module from a focus, else the first of the active
    /// timing path, the active pane's cone and the SPICE deck's cells.
    pub(in crate::tui) fn toggle_focus(&mut self) {
        let gate = self.is_gate_pane(self.right_active());
        let matched = |r: &SpiceCutReport| !(r.instances.is_empty() && r.nets.is_empty());
        let focus = if self.schematic_focus != SchematicFocus::Full {
            SchematicFocus::Full
        } else if self.sta.as_ref().is_some_and(|s| s.path_count() > 0) {
            SchematicFocus::Path { side_loads: true }
        } else if self.cone_of(gate).is_some() {
            SchematicFocus::Cone { gate }
        } else if [false, true]
            .into_iter()
            .any(|g| self.spice_report(g).is_some_and(matched))
        {
            SchematicFocus::SpiceDeck {
                show_context: false,
            }
        } else {
            self.status =
                "Nothing to isolate: no timing path, logic cone or SPICE deck".to_string();
            return;
        };
        self.set_schematic_focus(focus);
    }

    /// The label of the focus a pane on screen shows.
    fn focus_label(&self) -> Option<String> {
        [false, true].into_iter().find_map(|right| {
            let meta = self.focus_meta(right)?;
            (!meta.label.is_empty()).then(|| meta.label.clone())
        })
    }

    /// The whole module again, with no cluster opened.
    pub(super) fn reset_focus(&mut self) {
        self.schematic_focus = SchematicFocus::Full;
        self.cluster_stack = Default::default();
    }

    /// A click over no item of a pane: nothing selected, or the cluster card
    /// there, read from the top when it is another.
    pub(in crate::tui) fn select_card(&mut self, right: bool, world: Point) {
        let meta = self.pane(right).focus_meta.as_ref();
        let was = meta.and_then(|m| m.selected_card);
        let at = meta.and_then(|m| m.cards.iter().position(|c| c.bounds.contains(world)));
        self.select_ref(None, self.is_gate_pane(right));
        let Some(at) = at else { return };
        if let Some(meta) = &mut self.pane_mut(right).focus_meta {
            meta.selected_card = Some(at);
        }
        if was != Some(at) {
            (self.inspector_scroll.at, self.preview) = (0, None);
        }
        self.bump_inspector_overlay();
    }

    /// `Enter` on cluster card `at` of a pane: its members as cards again
    /// when there are over 500 of them, else laid out; `false` when they
    /// are all of the card opened last.
    pub(in crate::tui) fn open_card(&mut self, right: bool, at: usize) -> bool {
        let gate = self.is_gate_pane(right);
        let Some(meta) = self.focus_meta(right) else {
            return false;
        };
        let (key, depth) = (meta.cards[at].key.clone(), meta.depth);
        let (design, module) = self.design_of(gate);
        let top = self.cluster_stack[usize::from(gate)].last();
        let members = cluster_members(design, module, top.map(|f| &f.members[..]), depth, &key);
        if top.is_some_and(|f| f.members.len() == members.len()) {
            self.status = format!("{}: no smaller clusters", meta.cards[at].label);
            return false;
        }
        self.schematic_focus = if members.len() > 500 {
            SchematicFocus::Cluster { gate }
        } else {
            SchematicFocus::ClusterSubset { gate }
        };
        let frame = ClusterDrillFrame {
            key,
            members,
            depth: depth + 1,
        };
        self.cluster_stack[usize::from(gate)].push(frame);
        self.refocus();
        true
    }

    /// `u`: the cluster cards the opened card was among; `false` when none is open.
    fn close_card(&mut self) -> bool {
        let (SchematicFocus::Cluster { gate } | SchematicFocus::ClusterSubset { gate }) =
            self.schematic_focus
        else {
            return false;
        };
        if self.cluster_stack[usize::from(gate)].pop().is_none() {
            return false;
        }
        self.schematic_focus = SchematicFocus::Cluster { gate };
        self.refocus();
        true
    }

    /// Search found `target` where the RTL schematic hides it: the whole
    /// module shows, then each cluster card holding it opens; `false` when
    /// nothing was hidden.
    fn reveal(&mut self, target: DesignRef) -> bool {
        let hidden = self.schematic_focus != SchematicFocus::Full || self.left.is_summary;
        if !hidden || !self.schematic_shown(false) || self.is_gate_pane(false) {
            return false;
        }
        self.reset_focus();
        self.refocus();
        if let DesignRef::Instance(_, inst) = target {
            while let Some(at) = self.card_holding(inst)
                && self.open_card(false, at)
            {}
        }
        true
    }

    /// The RTL cluster card on screen holding instance `inst`.
    fn card_holding(&self, inst: InstanceId) -> Option<usize> {
        let meta = self.focus_meta(false).filter(|_| self.left.is_summary)?;
        let (design, module) = self.design_of(false);
        let top = self.cluster_stack[0].last().map(|f| &f.members[..]);
        (meta.cards.iter())
            .position(|c| cluster_members(design, module, top, meta.depth, &c.key).contains(&inst))
    }

    /// Timing, SPEF or a SPICE deck arrived: a Path focus (`timing`) or a
    /// SPICE one is found again, the whole module where it no longer
    /// applies, and cluster cards are counted again.
    pub(in crate::tui) fn refresh_focus(&mut self, timing: bool) {
        let focus = self.schematic_focus;
        match focus {
            _ if !self.any_schematic_shown() => {}
            SchematicFocus::Path { .. } if timing => self.set_schematic_focus(focus),
            SchematicFocus::SpiceDeck { .. } if !timing => self.set_schematic_focus(focus),
            _ if [false, true]
                .iter()
                .any(|&r| self.schematic_shown(r) && self.pane(r).is_summary) =>
            {
                self.rebuild_schematic();
            }
            _ => {}
        }
    }

    /// What a pane on screen shows of a focus, or of a module too large to lay out.
    pub(in crate::tui) fn focus_meta(&self, right: bool) -> Option<&FocusMeta> {
        (self.pane(right).focus_meta.as_ref()).filter(|_| self.schematic_shown(right))
    }

    /// Shows or hides Liberty PG pins, which cones follow. A schematic on
    /// screen is laid out again; other views take the setting when the
    /// schematic next shows.
    pub fn set_show_pg(&mut self, show: bool) {
        self.show_pg = show;
        self.cone_graphs = Default::default();
        self.rewalk_cones();
        if self.schematic_shown(false) {
            self.rebuild_schematic();
        }
    }

    /// `P`: flips [`App::show_pg`] and says which way.
    pub(in crate::tui) fn toggle_pg(&mut self) {
        self.set_show_pg(!self.show_pg);
        let state = if self.show_pg { "shown" } else { "hidden" };
        self.status = format!("PG pins: {state}");
        self.mark_mission(MissionGoal::TogglePg);
    }

    pub(in crate::tui) fn cycle_surface(&mut self) {
        let kinds = available_surfaces(&self.caps);
        let next = kinds
            .iter()
            .position(|k| *k == self.left.surface.kind())
            .map_or(0, |i| (i + 1) % kinds.len());
        // Each pane draws through its own surface, so Kitty image ids differ.
        let open = || create_surface(kinds[next], &self.caps);
        match open().and_then(|left| Ok((left, open()?))) {
            Ok((left, right)) => {
                self.left.surface.clear_graphics();
                self.right.surface.clear_graphics();
                // Images a text surface would draw around are wiped first.
                self.needs_terminal_clear |=
                    graphic(self.left.surface.kind()) && !graphic(kinds[next]);
                self.left.surface = left;
                self.right.surface = right;
                self.status = format!("Surface: {}", kinds[next].label());
            }
            Err(err) => self.status = err.to_string(),
        }
    }

    /// Centres one pane on `target`: a layout on the target's whole extent,
    /// on screen or not; other views on its items in their scene.
    pub(in crate::tui) fn center_pane(&mut self, right: bool, target: DesignRef) {
        self.center_pane_on(right, &[target]);
    }

    /// [`Self::center_pane`] on the union of `targets`; `false` when none
    /// of them shows there.
    pub(in crate::tui) fn center_pane_on(&mut self, right: bool, targets: &[DesignRef]) -> bool {
        let bounds = match (&self.layout.phys, self.pane_view(right)) {
            (Some(phys), ViewMode::Layout) => (targets.iter())
                .filter_map(|t| phys.bounds_of(*t, self.layout.xprobe.as_ref()))
                .reduce(Aabb::union),
            _ => {
                let set: foldhash::HashSet<DesignRef> = if targets.len() > 16 {
                    targets.iter().copied().collect()
                } else {
                    foldhash::HashSet::default()
                };
                let hit = |r: &DesignRef| {
                    if set.is_empty() {
                        targets.contains(r)
                    } else {
                        set.contains(r)
                    }
                };
                (self.pane(right).scene.items.iter())
                    .filter(|i| i.design_ref.as_ref().is_some_and(hit))
                    .filter_map(|i| i.try_bounds())
                    .reduce(Aabb::union)
            }
        };
        let Some(b) = bounds else { return false };
        let pane = self.pane_mut(right);
        pane.record(false);
        pane.place((b.center(), pane.camera.zoom));
        self.requery();
        true
    }

    pub(in crate::tui) fn drill_down(&mut self) {
        let right = self.right_active();
        if let Some(at) = self.focus_meta(right).and_then(|m| m.selected_card) {
            self.open_card(right, at);
            return;
        }
        let Some(DesignRef::Instance(mod_id, id)) = self.selected else {
            return;
        };
        let gate = self.compare.as_ref().is_some_and(|c| c.selected_is_gate);
        let (design, module) = self.design_of(gate);
        // An instance of another level, selected on the layout of Split.
        if mod_id != module {
            return;
        }
        let inst = design.module(mod_id).instance(id);
        self.status = match design.module(inst.module_id).kind {
            ModuleKind::BlackBox => format!("{} is a BlackBox", inst.name),
            ModuleKind::PrimitiveGate(_) => format!("{} is a primitive gate", inst.name),
            ModuleKind::UserModule if gate => {
                format!(
                    "{} is a gate-level module; the Gate pane shows its top",
                    inst.name
                )
            }
            ModuleKind::UserModule => {
                let mut path = self.path.clone();
                path.push(id);
                self.goto(path, None);
                return self.mark_mission(MissionGoal::DrillDown);
            }
        };
    }

    pub(in crate::tui) fn go_up(&mut self) {
        if self.close_card() {
            return;
        }
        let mut path = self.path.clone();
        if let Some(id) = path.pop() {
            // The parent stays fitted, its cone following the instance left.
            let parent = DesignRef::Instance(self.module_at(&path.0), id);
            self.open_level(path, Some(parent), false);
            self.mark_mission(MissionGoal::GoUp);
        }
    }

    /// Opens a hierarchy path; a BlackBox instance is selected in its parent.
    pub(in crate::tui) fn open_path(&mut self, path: Vec<InstanceId>) {
        match path.split_last() {
            Some((last, parent)) if self.rtl().module(self.module_at(&path)).kind.is_leaf() => {
                self.goto(
                    HierarchyPath(parent.to_vec()),
                    Some(DesignRef::Instance(self.module_at(parent), *last)),
                );
            }
            _ => self.goto(HierarchyPath(path), None),
        }
    }

    /// Saves the active pane as SVG: a layout as its whole top cell on the
    /// visible layers, with the RC, STA and every shown DRC marker.
    pub(in crate::tui) fn export(&mut self) {
        let right = self.right_active();
        self.status = match self.write_export(right) {
            Ok(path) => format!("Saved {}", path.display()),
            Err(err) => format!("Export failed: {err:#}"),
        };
    }

    /// Writes [`Self::export`]'s SVG and names it; a scene that cannot be
    /// made fails before any file is created.
    fn write_export(&mut self, right: bool) -> Result<PathBuf> {
        self.ensure_congestion();
        self.ensure_vcd_activity();
        let whole;
        let scene = match (&self.layout.phys, self.pane_view(right)) {
            (_, ViewMode::Schematic) if self.pane(right).is_summary => {
                let (design, module) = self.design_of(self.is_gate_pane(right));
                let module = design.module(module);
                if !too_large(module) {
                    anyhow::bail!(
                        "{} shows cluster cards: Esc returns to its schematic",
                        module.name
                    );
                }
                anyhow::bail!(
                    "{} has more than {MAX_SCHEMATIC_NODES} instances, assigns and ports to lay out",
                    module.name
                );
            }
            (Some(phys), ViewMode::Layout) => {
                let mut scene = phys.export_scene(None)?;
                self.layout_rc(&mut scene);
                self.layout_overlays(&mut scene);
                self.layout_analysis(&mut scene);
                self.layout_drc(&mut scene, None);
                whole = scene;
                &whole
            }
            _ => &self.pane(right).scene,
        };
        // Compare's panes have one title, so each names its design.
        let ext = match &self.compare {
            Some(_) if self.is_gate_pane(right) => "gate.svg",
            Some(_) => "rtl.svg",
            None => "svg",
        };
        // A focused pane names what it isolates.
        let suffix = match self.schematic_focus {
            _ if !self.pane(right).is_compact => String::new(),
            SchematicFocus::Path { .. } => {
                format!(
                    "_path{}",
                    self.sta.as_ref().map_or(1, |s| s.active_path + 1)
                )
            }
            SchematicFocus::Cone { .. } => "_cone".to_string(),
            SchematicFocus::SpiceDeck { .. } => "_spice".to_string(),
            _ => "_cluster".to_string(),
        };
        let stem = file_stem(&scene.title) + &suffix;
        // A file already there is kept: the export takes the next free name.
        let (path, file) = create_unique(&self.export_dir, &stem, ext).map_err(|err| {
            let path = self.export_dir.join(format!("{stem}.{ext}"));
            anyhow::anyhow!("{}: {err}", path.display())
        })?;
        let write = || -> io::Result<()> {
            let mut out = BufWriter::new(file);
            write_svg(scene, SvgTheme::Dark, &mut out)?;
            out.flush()
        };
        write().map_err(|err| anyhow::anyhow!("{}: {err}", path.display()))?;
        Ok(path)
    }
}

/// A pane's scene, whether it shows cluster cards, and what it focuses.
type Shown = (Scene, bool, Option<FocusMeta>);

/// Cluster cards shown under `label`.
fn shown_cards(s: ClusterSummary, label: String) -> Shown {
    let meta = FocusMeta {
        label,
        cards: s.cards,
        depth: s.depth,
        ..FocusMeta::default()
    };
    (s.scene, true, Some(meta))
}

/// Whole nets, each once, as the bits a compact layout keeps.
fn whole(mut nets: Vec<NetId>) -> Vec<BitKey> {
    nets.sort_unstable();
    nets.dedup();
    nets.into_iter().map(BitKey::Whole).collect()
}

/// Kitty and Sixel draw images the terminal keeps until it is cleared.
fn graphic(kind: SurfaceKind) -> bool {
    matches!(kind, SurfaceKind::Kitty | SurfaceKind::Sixel)
}
