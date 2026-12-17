use super::*;

impl App {
    /// Selects `target`, an item of the Gate netlist when `is_gate`. Each
    /// active cone follows it as its seed, and ends where there is none.
    pub(in crate::tui) fn select_ref(&mut self, target: Option<DesignRef>, is_gate: bool) {
        self.selected = target;
        self.selected_pin = None;
        let mut redraw = (self.compare.as_mut())
            .map(|c| c.selected_is_gate = is_gate)
            .is_some();
        for gate in [false, true] {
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
            self.path = path;
            self.reset_history();
            self.relayout();
            self.fit();
        }
        self.select_ref(target, false);
        if centre && let Some(target) = target {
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

    /// Lays the left pane's schematic out again, and Compare's Gate pane,
    /// with the kept layer visibility, PG setting and overlays; the cameras stay.
    pub(in crate::tui) fn rebuild_schematic(&mut self) {
        for right in [false, true] {
            if right && !self.schematic_shown(true) {
                continue;
            }
            let (design, module) = self.design_of(self.is_gate_pane(right));
            let scene = if too_large(design.module(module)) {
                summary_scene(design, module)
            } else {
                let mut scene = layout_module_with_pg(design, module, self.show_pg);
                for (layer, &visible) in scene.layers.iter_mut().zip(&self.schematic_layers) {
                    layer.visible = visible;
                }
                scene
            };
            self.put_schematic(right, scene);
        }
    }

    /// Shows or hides Liberty PG pins, which cones follow. A schematic on
    /// screen is laid out again; other views take the setting when the
    /// schematic next shows.
    pub fn set_show_pg(&mut self, show: bool) {
        self.show_pg = show;
        self.cone_graphs = Default::default();
        for gate in [false, true] {
            if let Some((seed, dir)) = self.cone_of(gate).map(|c| (c.seed, c.dir)) {
                let cone = self.pane_cone(gate, seed, dir);
                *self.cone_slot(gate) = Some(cone);
            }
        }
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
            (_, ViewMode::Schematic) if self.pane_too_large(right) => {
                let (design, module) = self.design_of(self.is_gate_pane(right));
                anyhow::bail!(
                    "{} has more than {MAX_SCHEMATIC_NODES} instances, assigns and ports to lay out",
                    design.module(module).name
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
        let stem = file_stem(&scene.title);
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

    /// Whether a pane's schematic is a module too large to lay out, shown
    /// by its summary card.
    pub(in crate::tui) fn pane_too_large(&self, right: bool) -> bool {
        self.design.is_some() && self.pane_view(right) == ViewMode::Schematic && {
            let (design, module) = self.design_of(self.is_gate_pane(right));
            too_large(design.module(module))
        }
    }
}

/// Kitty and Sixel draw images the terminal keeps until it is cleared.
fn graphic(kind: SurfaceKind) -> bool {
    matches!(kind, SurfaceKind::Kitty | SurfaceKind::Sixel)
}
