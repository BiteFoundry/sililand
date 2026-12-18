use super::*;
use crate::ir::PinSource;
use crate::tui::view::cone_scope;

impl App {
    /// Whether a pane shows the layout as the optical die: Auto, all cell
    /// levels, a pixel surface, and a die map under every physical layer
    /// shown in full. Otherwise it shows the CAD layers.
    pub(in crate::tui) fn pane_optical_active(&self, right: bool) -> bool {
        let pane = self.pane(right);
        let scene = &pane.scene;
        self.pane_view(right) == ViewMode::Layout
            && self.layout.die_view == DieViewMode::Auto
            && self.layout.max_depth.is_none()
            && matches!(
                pane.surface.kind(),
                SurfaceKind::HalfBlock | SurfaceKind::Kitty | SurfaceKind::Sixel
            )
            && scene.die_map.is_some()
            && (scene.layers.iter())
                .filter(|l| l.id.is_physical())
                .all(|l| l.visible && l.opacity == 255)
    }

    /// `D`: switches a layout between Auto and the CAD layers, and says
    /// which one shows.
    pub(in crate::tui) fn toggle_die_view(&mut self) {
        self.layout.die_view = match self.layout.die_view {
            DieViewMode::Auto => DieViewMode::Cad,
            DieViewMode::Cad => DieViewMode::Auto,
        };
        self.mark_mission(MissionGoal::ToggleDie);
        let optical = self.pane_optical_active(self.view_mode == ViewMode::Split);
        self.status = match (self.layout.die_view, optical) {
            (DieViewMode::Cad, _) => "Die view: CAD",
            (DieViewMode::Auto, true) => "Die view: Auto (optical)",
            (DieViewMode::Auto, false) => "Die view: Auto (CAD active)",
        }
        .to_string();
    }

    /// `T`: cycles the labels of both panes through Auto, All and Off.
    pub(crate) fn cycle_label_mode(&mut self) {
        self.label_mode = self.label_mode.next();
        self.status = format!("Labels: {}", self.label_mode.label());
    }

    /// Advances the shared analysis-overlay generation and invalidates the
    /// cached layout viewport query so both panes and Inspector refresh.
    pub(in crate::tui) fn bump_overlay(&mut self) {
        self.overlay_gen = self.overlay_gen.wrapping_add(1);
        self.layout.last_query = None;
    }

    /// A new overlay generation for the Inspector alone: the layout's last
    /// query still serves, as selections and cones do not change it.
    pub(in crate::tui) fn bump_inspector_overlay(&mut self) {
        self.overlay_gen = self.overlay_gen.wrapping_add(1);
        if let Some((key, _)) = &mut self.layout.last_query {
            key.4 = self.overlay_gen;
        }
    }

    /// Attaches a SPEF summary (`--spef`) to the viewer and shows its RC
    /// heatmap on the panes on screen, from the first frame.
    pub fn set_spef(&mut self, spef: SpefSummary) {
        self.spef = Some(spef);
        self.show_rc_heatmap = true;
        self.analyze_spice();
        self.redraw_slot(LayerId::SPICE_CUT);
        self.refresh_slot(LayerId::PARASITIC_RC);
        self.refresh_focus(false);
    }

    /// `w` and the ParasiticRC layer key: shows or hides the RC heatmap.
    pub(in crate::tui) fn toggle_rc_heatmap(&mut self) {
        self.show_rc_heatmap = !self.show_rc_heatmap;
        let state = if self.show_rc_heatmap {
            "shown"
        } else {
            "hidden"
        };
        self.status = format!("RC heatmap: {state}");
        self.mark_mission(MissionGoal::ToggleRc);
        self.refresh_slot(LayerId::PARASITIC_RC);
    }

    /// Attaches an STA bundle (`--timing` / `--sdc` / `--sdf`) to the viewer
    /// and draws its overlays on the panes on screen, from the first frame.
    pub fn set_sta(&mut self, sta: StaBundle) {
        self.sta = (!sta.is_empty()).then(|| StaState::from_bundle(sta));
        self.close_path_picker();
        // Clock latencies belong to the timing report they came with.
        self.cts = None;
        self.refresh_overlays();
        self.refresh_focus(true);
        self.bump_inspector_overlay();
    }

    /// Attaches a DRC report (`--drc`) to the layout and shows its markers
    /// from the first frame, the first violation picked.
    pub fn set_drc(&mut self, report: DrcReport) {
        self.layout.attach_drc(report);
        if let Some(cs) = &mut self.cross_section {
            cs.invalidate();
        }
        self.bump_overlay();
        self.requery();
    }

    /// `V`: shows or hides the DRC markers of a layout on screen.
    pub(crate) fn toggle_drc(&mut self) {
        let Some(drc) = self.layout.drc.as_ref().filter(|_| self.layout_shown()) else {
            return;
        };
        let n = drc.violations.len();
        self.layout.drc_visible = !self.layout.drc_visible;
        self.status = match (self.layout.drc_visible, n) {
            (false, _) => "DRC overlay: OFF".to_string(),
            (true, 0) => "DRC overlay: ON (clean)".to_string(),
            (true, 1) => "DRC overlay: ON (1 violation)".to_string(),
            (true, n) => format!("DRC overlay: ON ({n} violations)"),
        };
        self.mark_mission(MissionGoal::ToggleDrc);
        self.bump_overlay();
        self.requery();
    }

    /// `(` / `)`: the previous or next DRC violation, shown and centred at
    /// the current zoom on the layout pane, which takes focus in Split.
    pub(crate) fn step_drc(&mut self, delta: isize) {
        let Some(drc) = self.layout.drc.as_ref().filter(|_| self.layout_shown()) else {
            return;
        };
        let n = drc.violations.len();
        if n == 0 {
            self.status = "DRC: 0 violations".to_string();
            return;
        }
        let at = self.layout.drc_cursor.unwrap_or(0) as isize;
        let next = (at + delta).rem_euclid(n as isize) as usize;
        let v = &drc.violations[next];
        let center = v.world_bbox().center();
        let (name, desc) = drc.rule(v).map_or(("DRC", ""), |r| {
            (
                r.name.as_str(),
                r.description.lines().next().unwrap_or("").trim(),
            )
        });
        self.status = if desc.is_empty() {
            format!("DRC {}/{n}: {name}", next + 1)
        } else {
            format!("DRC {}/{n}: {name} — {desc}", next + 1)
        };
        self.layout.drc_visible = true;
        self.layout.drc_cursor = Some(next);
        let right = self.view_mode == ViewMode::Split;
        if right {
            self.set_focus(Focus::RightCanvas);
        }
        let pane = self.pane_mut(right);
        pane.record(false);
        pane.place((center, pane.camera.zoom));
        self.mark_mission(MissionGoal::JumpDrc);
        self.bump_overlay();
        self.requery();
    }

    /// The DRC markers on a layout scene while they show, over the other
    /// overlays; `view` keeps those meeting a queried area, `None` all.
    pub(super) fn layout_drc(&self, scene: &mut Scene, view: Option<Aabb>) {
        let layout = &self.layout;
        if let (Some(drc), Some(index)) = (&layout.drc, &layout.drc_index)
            && layout.drc_visible
        {
            index.append_to_scene(drc, scene, view, layout.drc_cursor);
        }
    }

    /// After the STA or SPEF state changed: a new overlay generation, the
    /// schematic on screen with its overlays again, and the layout queried again.
    pub(in crate::tui) fn refresh_overlays(&mut self) {
        self.bump_overlay();
        self.reapply_schematic_overlays();
        self.requery();
    }

    /// [`Self::refresh_overlays`] for the one overlay `id`: the schematics
    /// on screen keep their other overlays.
    pub(in crate::tui) fn refresh_slot(&mut self, id: LayerId) {
        self.bump_overlay();
        self.redraw_slot(id);
        self.requery();
    }

    /// The schematics on screen with every overlay drawn again.
    pub(in crate::tui) fn reapply_schematic_overlays(&mut self) {
        for right in [false, true] {
            if self.schematic_shown(right) {
                let mut scene = std::mem::replace(&mut self.pane_mut(right).scene, Scene::empty());
                scene.items.retain(|it| !it.layer.is_overlay());
                scene.layers.retain(|l| !l.id.is_overlay());
                self.put_schematic(right, scene);
            }
        }
    }

    /// Overlay `id` of each schematic on screen drawn again in its slot.
    pub(in crate::tui) fn redraw_slot(&mut self, id: LayerId) {
        for right in [false, true] {
            self.redraw_pane_slot(right, id);
        }
    }

    /// Overlay `id` of one pane's schematic drawn again, its other layers and
    /// items kept, in the order [`Self::put_schematic`] draws them.
    pub(in crate::tui) fn redraw_pane_slot(&mut self, right: bool, id: LayerId) {
        if !self.schematic_shown(right) || self.pane(right).is_summary {
            return;
        }
        let mut scene = std::mem::replace(&mut self.pane_mut(right).scene, Scene::empty());
        scene.items.retain(|it| it.layer != id);
        scene.layers.retain(|l| l.id != id);
        // The overlays drawn after it wait aside, so it sees what a whole
        // redraw shows it.
        let rank = overlay_rank(id);
        let at = (scene.items).partition_point(|it| overlay_rank(it.layer) <= rank);
        let later = scene.items.split_off(at);
        self.draw_slot(&mut scene, right, id);
        scene.items.extend(later);
        order_overlays(&mut scene);
        self.pane_mut(right).scene = scene;
        self.touch(right);
    }

    /// `t` / `x`: shows or hides overlay `id` where it is drawn, Split's
    /// and Compare's panes alike; a schematic without it draws it.
    pub(in crate::tui) fn show_overlay(&mut self, id: LayerId, visible: bool) {
        for right in [false, true] {
            let schematic = self.schematic_shown(right);
            let layout = self.layout_shown()
                && self.pane_view(right) == ViewMode::Layout
                && (!right || self.view_mode == ViewMode::Split);
            let layer = (self.pane_mut(right).scene.layers.iter_mut()).find(|l| l.id == id);
            match layer {
                Some(layer) if schematic || layout => {
                    layer.visible = visible;
                    self.touch(right);
                }
                None if schematic => self.redraw_pane_slot(right, id),
                _ => {}
            }
        }
        self.bump_inspector_overlay();
    }

    /// The RC heatmap on a pane's schematic while it shows.
    fn schematic_rc(&self, scene: &mut Scene, right: bool) {
        let Some(spef) =
            (self.spef.as_ref()).filter(|_| self.show_rc_heatmap && self.design.is_some())
        else {
            return;
        };
        let gate = self.is_gate_pane(right);
        let (design, module) = self.design_of(gate);
        let prefix = if gate {
            String::new()
        } else {
            self.path_names(spef.divider)
        };
        apply_schematic_rc_overlay_clean(scene, design, module, &prefix, spef);
    }

    /// The RC heatmap on a layout scene while it shows.
    pub(super) fn layout_rc(&self, scene: &mut Scene) {
        if let (Some(spef), Some(phys)) = (&self.spef, &self.layout.phys)
            && self.show_rc_heatmap
        {
            apply_layout_rc_overlay_clean(scene, phys, self.layout.xprobe.as_ref(), spef);
        }
    }

    /// The SDC clock overlay on a pane's schematic.
    fn schematic_clocks(&self, scene: &mut Scene, right: bool) {
        if let Some(sta) = self.sta.as_ref().filter(|_| self.design.is_some())
            && let Some(sdc) = &sta.bundle.sdc
        {
            let (design, module) = self.design_of(self.is_gate_pane(right));
            apply_clocks_to_schematic_clean(scene, design, module, sdc, sta.show_clocks);
        }
    }

    /// The timing overlay on a pane's schematic, and what it matched.
    fn schematic_timing(&self, scene: &mut Scene, right: bool) -> Option<OverlaySummary> {
        let sta = self.sta.as_ref().filter(|_| self.design.is_some())?;
        let gate = self.is_gate_pane(right);
        let (design, module) = self.design_of(gate);
        Some(crate::sta::overlay::schematic_timing(
            scene,
            design,
            module,
            &self.hier_path(gate),
            sta.bundle.timing.as_ref(),
            sta.active_path,
            sta.sdf(),
            sta.show_timing,
            self.pane(right).is_compact,
        ))
    }

    /// The SDC clock overlay, the timing overlay and, while `Y` shows it,
    /// the clock skew on a layout scene, from one name resolution; what the
    /// timing overlay matched while STA is loaded.
    pub(super) fn layout_overlays(&self, scene: &mut Scene) -> Option<OverlaySummary> {
        let phys = self.layout.phys.as_ref()?;
        let cts = self.cts.as_ref().filter(|_| self.show_cts_skew);
        let sta = self.sta.as_ref();
        if sta.is_none() && cts.is_none() {
            return None;
        }
        let rtl = (self.design.as_ref())
            .zip(self.layout.xprobe.as_ref())
            .map(|(design, xprobe)| (design, self.top, xprobe));
        let summary = apply_sta_to_layout_clean(
            scene,
            phys,
            rtl,
            sta.and_then(|s| s.bundle.sdc.as_ref()),
            sta.and_then(|s| s.bundle.timing.as_ref()),
            sta.map_or(0, |s| s.active_path),
            sta.and_then(|s| s.sdf()).map(|(f, index)| (f, Some(index))),
            cts,
            sta.is_some_and(|s| s.show_clocks),
            sta.is_some_and(|s| s.show_timing),
        );
        sta.is_some().then_some(summary)
    }

    /// Shows a schematic in a pane with its RC, clock, VCD, timing, cone, then
    /// activity and clock skew overlays, keeping the pane's timing summary.
    /// Cluster cards take none.
    pub(super) fn put_schematic(&mut self, right: bool, mut scene: Scene) {
        self.ensure_vcd_activity();
        if let Some(sta) = &mut self.sta {
            *sta.summary_mut(right) = None;
        }
        if !self.pane(right).is_summary {
            for id in OVERLAY_SLOTS {
                self.draw_slot(&mut scene, right, id);
            }
        }
        self.put_scene(right, scene);
    }

    /// Draws overlay `id` onto a pane's schematic that has none.
    fn draw_slot(&mut self, scene: &mut Scene, right: bool, id: LayerId) {
        match id {
            LayerId::PARASITIC_RC => self.schematic_rc(scene, right),
            LayerId::CLOCK_TREE => self.schematic_clocks(scene, right),
            LayerId::WAVEFORM => self.schematic_vcd(scene, right),
            LayerId::TIMING_PATH => {
                let summary = self.schematic_timing(scene, right);
                if let Some(sta) = &mut self.sta {
                    *sta.summary_mut(right) = summary;
                }
            }
            LayerId::LOGIC_CONE => self.cone_overlay(right, scene),
            LayerId::ACTIVITY_POWER => self.schematic_activity(scene, right),
            LayerId::CLOCK_SKEW => self.schematic_cts(scene, right),
            LayerId::SPICE_CUT => self.schematic_spice(scene, right),
            _ => {}
        }
    }

    /// The SPICE deck's cut on a pane's schematic of its module, with the
    /// items it leaves off in a `SpiceDeck { show_context: true }` focus.
    fn schematic_spice(&self, scene: &mut Scene, right: bool) {
        let gate = self.is_gate_pane(right);
        if let (Some(spice), Some(report)) = (&self.spice, self.spice_report(gate)) {
            let context =
                self.schematic_focus == (SchematicFocus::SpiceDeck { show_context: true });
            apply_spice_cut_to_schematic_clean(scene, report, context, spice.show_cut);
        }
    }

    /// The SPICE cut layer's key: shows or hides the deck's cut.
    pub(in crate::tui) fn toggle_spice_cut(&mut self) {
        if let Some(spice) = &mut self.spice {
            spice.show_cut = !spice.show_cut;
            self.refresh_slot(LayerId::SPICE_CUT);
        }
    }

    /// A pane's `LayerId::LOGIC_CONE` items: its design's cone, then the
    /// frames of an RTL selection that matches several gates.
    fn cone_overlay(&self, right: bool, scene: &mut Scene) {
        let gate = self.is_gate_pane(right);
        if let Some(cone) = self.cone_of(gate) {
            apply_cone_overlay_clean(scene, cone);
        }
        if gate
            && let (Some(cmp), Some(sel)) = (&self.compare, self.selected)
            && !cmp.selected_is_gate
        {
            let matches = cmp.map.gate_matches(sel);
            if matches.len() >= 2 {
                append_compare_highlights(scene, matches);
            }
        }
    }

    /// Draws a pane's cone layer again, and the pane with it.
    pub(in crate::tui) fn sync_cone_layer(&mut self, right: bool) {
        self.redraw_pane_slot(right, LayerId::LOGIC_CONE);
    }

    /// Direction of the RTL schematic's logic cone, or of the Gate one.
    pub fn cone_dir(&self, is_gate: bool) -> ConeDir {
        self.cone_of(is_gate).map_or(ConeDir::Off, |c| c.dir)
    }

    pub(in crate::tui) fn cone_of(&self, gate: bool) -> Option<&ConeResult> {
        if gate {
            self.compare.as_ref()?.cone.as_ref()
        } else {
            self.cone.as_ref()
        }
    }

    pub(in crate::tui) fn cone_slot(&mut self, gate: bool) -> &mut Option<ConeResult> {
        match &mut self.compare {
            Some(cmp) if gate => &mut cmp.cone,
            _ => &mut self.cone,
        }
    }

    /// The design and module a schematic shows: the Gate netlist's top, or
    /// the RTL module at the current path.
    pub(in crate::tui) fn design_of(&self, gate: bool) -> (&Design, ModuleId) {
        match &self.compare {
            Some(cmp) if gate => (&cmp.design, cmp.top),
            _ => (self.rtl(), self.module_id()),
        }
    }

    /// Whether a pane shows the Gate netlist: Compare's right pane, or the
    /// main pane while the Gate shows alone.
    pub(in crate::tui) fn is_gate_pane(&self, right: bool) -> bool {
        let Some(cmp) = &self.compare else {
            return false;
        };
        match self.view_mode {
            ViewMode::Split => right && self.layout.phys.is_none() && self.flow.is_none(),
            ViewMode::Schematic => !right && cmp.solo_gate,
            _ => false,
        }
    }

    /// Whether a pane on screen shows a schematic.
    pub(in crate::tui) fn schematic_shown(&self, right: bool) -> bool {
        self.design.is_some()
            && (!right || self.view_mode == ViewMode::Split)
            && self.pane_view(right) == ViewMode::Schematic
    }

    /// Whether either pane on screen shows a schematic.
    pub(in crate::tui) fn any_schematic_shown(&self) -> bool {
        self.schematic_shown(false) || self.schematic_shown(true)
    }

    /// The designs the schematics on screen draw: the RTL, the Gate netlist
    /// beside or instead of it, or both.
    fn visible_designs(&self) -> impl Iterator<Item = &Design> {
        let rtl = self.schematic_shown(false) && !self.is_gate_pane(false);
        let gate = self.is_gate_pane(false) || self.is_gate_pane(true);
        let gate = self.compare.as_ref().map(|c| &c.design).filter(|_| gate);
        self.design.as_ref().filter(|_| rtl).into_iter().chain(gate)
    }

    /// Whether a schematic on screen draws a design with Liberty cells, or
    /// leaf cells given power pins by LEF or inference, so `P` has PG pins
    /// to show.
    pub(in crate::tui) fn has_visible_pg_library(&self) -> bool {
        self.visible_designs().any(|d| {
            d.cell_lib.as_ref().is_some_and(|lib| !lib.cells.is_empty()) || adopts_pg_hint(d)
        })
    }

    /// Whether a design on screen takes pins from LEF, and from inference.
    pub(in crate::tui) fn visible_pin_hints(&self) -> (bool, bool) {
        self.visible_designs()
            .fold((false, false), |(lef, est), d| {
                let (l, e) = d.pin_hint_counts();
                (lef || l > 0, est || e > 0)
            })
    }

    /// Whether the layout has an optical die map for `D`.
    pub(in crate::tui) fn layout_has_die_map(&self) -> bool {
        self.layout
            .phys
            .as_ref()
            .is_some_and(|p| p.die_map.is_some())
    }

    /// What the selection stands for in the design of a pane: itself in its
    /// own design, its RTL owner, or every gate it matches.
    pub(in crate::tui) fn pane_targets(&self, gate: bool) -> Vec<DesignRef> {
        let Some(sel) = self.selected else {
            return Vec::new();
        };
        match &self.compare {
            Some(cmp) if gate != cmp.selected_is_gate => {
                if gate {
                    cmp.map.gate_matches(sel).to_vec()
                } else {
                    cmp.map.rtl_owner(sel).into_iter().collect()
                }
            }
            _ => vec![sel],
        }
    }

    /// The one item the selection stands for in a pane's design, if one.
    pub(in crate::tui) fn pane_selection(&self, gate: bool) -> Option<DesignRef> {
        match self.pane_targets(gate).as_slice() {
            [one] => Some(*one),
            _ => None,
        }
    }

    /// A pane's selection when it is an instance, port or net of the module shown.
    pub(super) fn cone_seed(&self, gate: bool) -> Option<DesignRef> {
        let seed = self.pane_selection(gate)?;
        in_module(seed, self.design_of(gate).1).then_some(seed)
    }

    /// The cone of `seed` in a pane's design, walked on the connectivity
    /// kept for its module.
    pub(super) fn pane_cone(&mut self, gate: bool, seed: DesignRef, dir: ConeDir) -> ConeResult {
        let module_id = self.design_of(gate).1;
        let options = self.cone_options;
        let design = match &self.compare {
            Some(cmp) if gate => &cmp.design,
            _ => self.design.as_ref().expect("RTL views have a design"),
        };
        let module = design.module(module_id);
        if !dir.is_active() || !in_module(seed, module_id) {
            return ConeResult::empty_with_options(module_id, seed, dir, options);
        }
        let slot = &mut self.cone_graphs[usize::from(gate)];
        if slot.as_ref().is_none_or(|(m, _)| *m != module_id) {
            *slot = Some((module_id, Graph::new(design, module)));
        }
        let (_, graph) = slot.as_mut().expect("filled above");
        graph.cone_with_options(module, module_id, seed, dir, options)
    }

    /// The cones on screen walked again from their seeds for new
    /// [`App::cone_options`], on the graphs already built: the layout is
    /// not queried again. A cone whose seed left the module shown ends.
    pub(in crate::tui) fn refresh_cones(&mut self) {
        self.rewalk_cones();
        self.cones_changed();
    }

    /// The active cones walked again from their seeds; one whose seed left
    /// the module shown ends.
    pub(super) fn rewalk_cones(&mut self) {
        // Without Compare, `cone_of(true)` is none: the RTL cone is not its slot.
        for gate in [false, true] {
            if let Some((seed, dir)) = self.cone_of(gate).map(|c| (c.seed, c.dir)) {
                let cone = (in_module(seed, self.design_of(gate).1))
                    .then(|| self.pane_cone(gate, seed, dir));
                *self.cone_slot(gate) = cone;
            }
        }
    }

    /// The cones changed: a Cone focus lays its cone out again, and ends
    /// with it; otherwise the cone layers on screen are drawn again.
    pub(in crate::tui) fn cones_changed(&mut self) {
        if matches!(self.schematic_focus, SchematicFocus::Cone { .. }) {
            self.refocus();
            self.requery();
        } else {
            for right in [false, true] {
                if self.schematic_shown(right) {
                    self.sync_cone_layer(right);
                }
            }
        }
        self.bump_inspector_overlay();
    }

    /// A palette cone control: `edit` changes [`App::cone_options`] and the
    /// cones on screen follow.
    pub(in crate::tui) fn set_cone_options(&mut self, edit: impl FnOnce(&mut ConeOptions)) {
        edit(&mut self.cone_options);
        let assign_only = if self.cone_options.max_depth == Some(0) {
            " (assign only)"
        } else {
            ""
        };
        let scope = cone_scope(self.cone_options);
        self.status = format!("Cone scope: {scope}{assign_only}");
        self.refresh_cones();
    }

    /// `B` / `F`: turns the fanin or fanout side of a schematic pane's
    /// logic cone on or off, from the pane's selection.
    pub(in crate::tui) fn toggle_cone(&mut self, right: bool, fanin: bool) {
        let gate = self.is_gate_pane(right);
        let cur = self.cone_dir(gate);
        let next = match self.cone_seed(gate) {
            Some(seed) => {
                let dir = if fanin {
                    cur.toggle_fanin()
                } else {
                    cur.toggle_fanout()
                };
                if dir.is_active() {
                    Some(self.pane_cone(gate, seed, dir))
                } else {
                    None
                }
            }
            None if cur.is_active() => None,
            None => {
                self.status = "Select an instance, port, or net first".to_string();
                return;
            }
        };
        self.status = match &next {
            None => "Logic cone: off".to_string(),
            Some(c) if c.dir == ConeDir::Fanin => format!(
                "Logic cone: Fanin ({} cells, depth {})",
                c.fanin_instances.len(),
                c.fanin_depth
            ),
            Some(c) if c.dir == ConeDir::Fanout => format!(
                "Logic cone: Fanout ({} cells, depth {})",
                c.fanout_instances.len(),
                c.fanout_depth
            ),
            Some(c) => format!(
                "Logic cone: In {} / Out {} cells",
                c.fanin_instances.len(),
                c.fanout_instances.len()
            ),
        };
        if next.is_some() {
            self.mark_mission(MissionGoal::MakeCone);
            if gate {
                self.mark_mission(MissionGoal::GateCone);
            }
        }
        *self.cone_slot(gate) = next;
        self.cones_changed();
    }
}

/// Whether `seed` is an instance, port or net of `module`.
fn in_module(seed: DesignRef, module: ModuleId) -> bool {
    matches!(seed, DesignRef::Instance(m, _) | DesignRef::Port(m, _) | DesignRef::Net(m, _) if m == module)
}

/// Whether a leaf cell of `design` takes a power pin from LEF or inference.
fn adopts_pg_hint(design: &Design) -> bool {
    let hinted = |m: &Module, p: &crate::ir::Port| {
        let source = design.is_effective_pg_pin(m.id, &p.name);
        matches!(source, Some(PinSource::Lef | PinSource::Inferred))
    };
    design.pin_hints.is_some()
        && (design.modules.iter())
            .filter(|m| m.kind.is_leaf())
            .any(|m| m.ports.iter().any(|p| hinted(m, p)))
}
