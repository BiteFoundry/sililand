# `sililand` Phase H — Scaling, Viewport LoD & ORFS Correctness Plan (v2.0)

```text
Goal: Cut `sililand` `SREF 10M` zoomed-out TUI `zoom+` frame latency to <= 33 ms, `SREF 10M` / `jpeg` GDS XSec peak commit to <= 300 MiB / <= 30 MiB, `jpeg` `--timing --sdc` overlay delta to <= +10 ms / <= +2 MiB, shrink DEF/GDS allocation overhead, and fix the 6 verified ORFS dogfood issues (#4, #8, #9, #10, #11, #13) plus the DEF `DIEAREA` +30 nm readout.
Size: Wave H1 core about 720 lines (stop line 2,160); Wave H2-1 core about 880 lines (stop line 2,640); optional Wave H2-2 core about 120 lines (stop line 360) — tests excluded. (If §3 safety/correctness or requested tests exceed the stop line, finish the required fix and report the overage.)
Don't: introduce `unsafe` (`unsafe_code = "forbid"`); read or copy `OpenSTA` / `Xyce` GPLv3 source code (clean-room — consume generated reports only); add a `mmap` sidecar cache; add a Tcl interpreter; add a parallel DEF chunker; edit `crates/sililand-timing/src/{timing,cts,sdc,sdf}.rs`; mutate the root checkout (`main @ 758a859`) from Phase H workers; add limits/caps the request did not set; or run `rm -rf` / `Remove-Item -Recurse` in shell commands.
Done when: every selected wave's automated gates (§4.1) pass, `Cargo.lock` external `(name, version, source)` tuple set matches `758a859` (352/352, empty symmetric difference), default `cargo tree` has 0 `cc`/`psm`/`stacker`, and the 5 real/synthetic acceptance benchmarks (§4.2) pass on `target/release/sililand.exe` (H2-1 gates #2 and #3; H1 gates #1, #4, #5).
Objections: one section in each worker report, with `file:line` evidence.
```

- **Base commit:** `main @ 758a8598526a9518db7ab0a2dbb643dd49ca0f20` (`v0.9.0`, Rust edition `2024`, resolver `3`, `rustc 1.99.1`, `unsafe_code = "forbid"`).
- **Source inputs:** `sililand-0.9.0-perf-and-scaling-memo.md`, `sililand-0.8.1-dogfood-issues.md`, `silista-ecosystem-roadmap.md` (Draft v0.1), live codebase audit at `758a859`, and independent review `docs/REVIEW_H_SCALE.md` (`gpt-6.3-astra xhigh` + `anti-defensive-build`, `FH 24 · RH 6`).
- **Target version:** keep `0.9.0` until release approval (`0.9.1` if H1 only; `0.10.0` or `1.0.0` if H2 lands, per `H-D1`).

---

## 0. Policy Decisions (`H-D1` – `H-D5`)

| ID | Question | Options | Recommendation |
|---|---|---|---|
| **H-D1** | Wave scope & SemVer tag | **A:** H1 only (`0.9.1`, non-breaking `sililand-phys`; leaves `SREF 10M` and `jpeg` GDS above #2/#3 targets because `CellRef` stays 96 B). **B:** H1 → H2-1 (hits all 5 §4.2 targets via `sililand-phys` breaking compact storage; tag `0.10.0` or `1.0.0` per `silista-ecosystem-roadmap.md` §3). **C:** H1 → H2-1 → H2-2 (also shares DEF defined `VIAS`: saves `4.19 MB` on `jpeg` / `1.68 GiB` extrapolated to 20M stdcells; ~120 core LOC). | **B** (`H1 → H2-1`) — covers all 5 memo §7 targets while avoiding `H2-2`'s extra via-traversal complexity for a modest `1.68 GiB` saving (`FH-20`). Confirm release tag `0.10.0` vs `1.0.0` at release time. |
| **H-D2** | Issue `#10` worst-slack ordering | **A:** Stable sort in `sililand-timing::read_timing` (changes shared crate file-order contract; breaks parser/CTS/lab/TUI tests such as `tests/sta_parsers.rs:51-56,362-376`, `tests/lab_loader.rs:384-387`). **B1:** File order in `sililand-timing`; pick `worst_path_index()` for initial `active_path` (opens `jpeg` at `21/60`, missing #5's `1/60`). **B2:** File order in `sililand-timing`; sort `StaState` + reorder fresh `cts.path_skews` via saved permutation inside `sililand` TUI, and pick first minimum-slack index in `src/main.rs:617,665` (updates `tui_sta.rs`, `l3_lab_e2e.rs`, `sta_e2e.rs`; opens `jpeg` at `[STA: 1/60 slack -0.484 ns VIOLATED]`). | **B2** — satisfies §4.2 #5 (`1/60`) while keeping `sililand-timing`'s public contract untouched for parallel `silista` v0.1. |
| **H-D3** | Dogfood scope included in H1 | **A:** Memo P2-2 only (`#10` + `DIEAREA`). **B:** `#10` + `DIEAREA` + `#8` (SDC hint), `#9` (OpenSTA `report_power`), `#11` (cross-section `PWELL`/`L64`), `#13` (`field()`/`README`), `#4` (TUI `e` `create_unique`). | **B** — all 5 are small, isolated fixes; `#1`–`#3`, `#5`–`#7`, `#12` stay deferred (§6). |
| **H-D4** | `mmap` sidecar cache & DEF parallel chunker (`P1-2`) | **A:** Defer both (`mmap` via `memmap2` requires `unsafe`, violating `Cargo.toml:11-12`; parallel DEF chunker is pure-safe-possible but deferred until after H2 memory reduction is measured). **B:** Wait for `unsafe` exemption for `mmap`. | **A** — keep `unsafe_code = "forbid"` in Phase H. |
| **H-D5** | DEF `DIEAREA` `+30 nm` (`P2-2`) | **A:** Change `PhysicalLayout.bounds` to `DIEAREA` (clips straddling pins from `die_map`/`fit_to`; breaks `tests/phys_def_xprobe.rs:160,334`, and `src/pnr/def_export.rs:216` would also need updating for `tests/pnr_def_bridge.rs:355` parity). **B:** Keep `PhysicalLayout.bounds` as full geometry bbox; display unowned `prBoundary` `Rect`/`Polygon` bbox in `"Die"` UI readout (`inspector.rs:1104`, `view.rs:613`). | **B** — zero breaking changes, exact `877.100 × 877.100 μm` readout, keeps overhanging pins/wires inside `fit_to` and `die_map`. |

---

## 1. Parallel Isolation Contract (`sililand` ↔ `silista` v0.1)

`silista` v0.1 reads `../sililand/crates/sililand-{core,liberty,netlist,spef,timing}` from the root `sililand` checkout while Phase H executes.

1. **Root checkout frozen during `silista` v0.1:** keep the main checkout on `main @ 758a859` untouched (and keep its `target/` separate) until `silista` v0.1 finishes.
2. **Isolated worktrees:** all Batch H1-A workers run in separate Git worktrees (`--isolation worktree`) off `758a859`, then merge into a dedicated integration worktree/branch `phase-h/integration` (for Batch H1-B, then H2). Note that untracked `docs/PHASE_H_SCALE_PLAN.md` and `docs/REVIEW_H_SCALE.md` are not auto-copied into new `758a859` worktrees; worker briefs pass their absolute paths.
3. **`sililand-timing` & `sililand-core` compatibility:**
   - `crates/sililand-timing/src/{timing,cts,sdc,sdf}.rs` are **not modified** in Phase H. Only `crates/sililand-timing/src/power/report_power.rs` changes in `H1-5` (still compiled by `silista`; keep its `pub` API unchanged and verify `cargo test -p sililand-timing --no-default-features`).
   - `crates/sililand-core/src/name.rs` receives only **additive** helpers (`plain_into`, `hier_name_into`).
   - `sililand-phys` changes (including H2) are not depended on by `silista` v0.1.
4. **Post-merge sync:** after both `silista` v0.1 and `phase-h/integration` pass their gates, fast-forward `main` to `phase-h/integration` and run `cargo test` once in `silista` against updated `main`.
5. **Windows temp-dir cleanup rule:** Rust tests create unique per-test temp directories and remove them via a `Drop` guard (`std::fs::remove_dir_all`). Workers do **not** run `rm -rf` or `Remove-Item -Recurse` in shell commands.

---

## 2. Verified Root Causes & Measured Baselines (`758a859`)

Notation: `phys/`, `core/`, `scene/`, `timing/` abbreviate `crates/sililand-<name>/src/`.

**Real ORFS `sky130hd` GDS record counts (`6_final.gds`):**
- `gcd`: `3,277 / 3,277` `PATH` 2-pt Manhattan even DBU width (100%); `4,050` `SREF` (`404` `STRANS`, `0` `MAG`, `0` `ANGLE`); `6,353` `BOUNDARY` (`5,585` 5-pt).
- `aes`: `138,862 / 138,863` `PATH` 2-pt Manhattan even width (99.999%); `175,148` `SREF` (`19,241` `STRANS`, `0` `MAG`, `0` `ANGLE`).
- `jpeg`: `276,480 / 276,483` `PATH` 2-pt Manhattan even width (99.999%); `400,298` `SREF` (`52,989` `STRANS`, `0` `MAG`, `0` `ANGLE`); `13,670` `BOUNDARY` (`12,039` 5-pt); `1,968` `TEXT`.

**Verified 64-bit struct sizes (`smol_str 0.3.7` is `24 B`, inline `<= 23 B`):**
`PhysShape = 56 B`, `CellRef = 96 B`, `RawRef = 72 B`, `PhysComponentMeta = 128 B`, `PhysNetMeta = 96 B`, `BvhNode = 28 B`, `SceneItem = 64 B`, `Primitive = 48 B`, `PhysLabel = 56 B` (heap-boxed, ~64 B allocator bin assumed).

**Root-cause summary:**
1. **`P0-1` (`SREF 10M` TUI `zoom+` 883–1,239 ms):**
   - `phys/hier.rs:546-548`: `cell.ref_tree.query(0, v, &|_| true, ...)` ignores `BvhNode.max_extent`, grows `ref_hits` to `2^24` `u32` (`64 MiB`), and runs `sort_unstable()` on all 10M refs.
   - `phys/hier.rs:824,833` + `phys/lib.rs:848-849`: `Affine2d::from_gds` calls `sin_cos()` unconditionally and recomputes `inst.apply_aabb` even when `identity == true`.
   - `phys/hier.rs:897-905`: `summary_box` checks `budget.admit` only when `b.all == true`; `query_viewport_budgeted_into` (`:82`) sets `all = false`, pushing 10M `summary_box` items (`640 MB` payload, `1 GiB` `Vec` cap) into `scene.items`.
   - `phys/congestion.rs:190-196`: `apply_congestion_overlay(scene, None)` runs `scene.items.retain(...)` before returning on `None`.
   - `src/render/halfblock.rs:1-3,23-31,119-129` + `src/render/pixel.rs:22`: emits `' '` with colored `bg` when stacked pixels match, and fills empty canvas cells with `BACKGROUND = RGB(14, 16, 22)` (not terminal default).
2. **`P0-2` (`SREF` 224.6 B, `PATH` ~231 B) & `P2-1` (`Flat BOUNDARY` 90.4 → 141.6 B):**
   - `phys/gds.rs` has two separate `SREF` peaks on `load_gds_unindexed`: Phase C conversion (`raw.refs` `2^24 × 72 B = 1,208 MB` + `placed` `10M × 96 B = 960 MB` = `216.8 B/SREF`) and Phase E eager `components` (`960 MB` + `10M × 128 B = 1,280 MB` = `224.0 B/SREF`, `gds.rs:215-231`, 20M `format!()` calls). `children` (`:170-181`) stores 10M duplicate `usize`s (`80 MB`), freed before Phase C. Note that even with `RawRef` shrunk to `56 B`, exact-capacity `(56 + 96) × 10M = 1,449.58 MiB` (`FH-01`), so H1 cannot hit `<= 300 MiB` — in-place `16 B` `PackedRef` in `H2-1` is required.
   - `phys/gds.rs:648-652` (`ribbon_polygon`, shared only with `phys/oasis.rs:975`): allocates a 4-`Point` heap `Box<[Point]>` (`64 B` payload, ~80 B chunk) even for 2-pt Manhattan segments (`99.999%` of ORFS `PATH`s).
   - `boundary_geom` (`phys/gds.rs:595-610`) already converts 4/5-pt axis-aligned `BOUNDARY` to inline `PhysGeom::Rect`; `90.4 → 141.6 B/rect` is `Vec<PhysShape>` `realloc` overlap `(2^22 + 2^23) × 56 B = 672 MiB` (matches `676.6 MiB`).
3. **`P1-1` (`jpeg` `--sdc` +57.9 ms / +13.3 MiB, `--timing` +51.5 ms / +18.0 MiB, both +111.8 ms / +18.4 MiB):**
   - `src/main.rs:609,612` and `src/tui/app/overlays.rs:313,315` build and drop two separate `Phys` instances (plus a third in `src/sta/cts_overlay.rs:89`).
   - `src/sta/overlay.rs:1011-1032` (`Phys::names()`) eagerly allocates 4 zero-capacity full-chip `HashMap`s (`plain`, `exact`, `ports`, and `pins: HashMap<(Cow, &str), Vec<u32>>` = 65 B/slot + one `Vec` alloc per pin). `Phys::find` (`:1049-1057`) misses `comp("u/Y")`, calls `net("u/Y")`, and triggers `Phys::names()` before hitting `comp("u")`. `Phys::port_nets` (`:1137-1156`) is `O(|targets| × total_net_pins)` and scans even for `AllInputs`/`AllOutputs` when `rtl.is_none()`.
   - `src/power/overlay.rs:125-128` builds `Vec<String>` (`hier_name`) + SipHash `HashSet<&str>` over all `layout.nets` even when `map.net_toggles.is_empty()`. `src/main.rs:604-623` calls non-`_clean` wrappers and invokes `apply_layout_activity_overlay` even when `activity_map` is `None`.
4. **`P1-2` (`DEF+LEF` `1,123 B/inst` `jpeg`, `1,904 B/inst` `aes`):**
   - `phys/def_lef.rs:624` does not reserve `self.refs` on `COMPONENTS`; `net.pins` (`:964`) uses `MIN_NON_ZERO_CAP = 4` (`192 B` total slots for 1–4 pin nets; slack `144/96/48 B` for 1–3 pins) and builds fresh unshared `SmolStr`s when `len > 23` (same duplication in `PhysLabel.text` at `:785,1264`).
   - `net_ids: FastMap<SmolStr, u32>` (`:582`) uses 33 B bucket+ctrl (before load factor); `resolve_def` runs per component (`:782`) and per shape of every `ViaDef` (`:1029`); `PdkStack::def_map`/`def_exact` (`phys/pdk.rs:81-83`) use SipHash.
   - Real ORFS `DEF` counts (`FH-20`):
     - `jpeg`: `106,678` total inst (`46,445` stdcell), `43,637` nets, `129,225` pin pairs, `260,660` undefined via markers (`PhysGeom::Via`, `56 B`), `32,960` defined `VIAS` placements (`201,920` flattened shapes), `277,179` wire segments+patches.
     - `aes`: `38,387` total inst (`18,339` stdcell), `15,535` nets, `53,648` pin pairs, `127,360` undefined via markers, `9,401` defined `VIAS` placements (`57,613` shapes), `139,963` wire segments+patches.
5. **`P2-2` (`DIEAREA` +30 nm on `jpeg`):**
   - `phys/def_lef.rs:22,944-955` expands wires by `DEFAULT_WIRE_WIDTH_UM = 0.2` (`±100 nm`); `orfs-jpeg/6_final.def:580007` routes `met1` to `y = 877030`, yielding `877030 + 100 = 877130` (`877.130 µm`) in `local_bbox` / `bounds`, whereas `DIEAREA` (`:6`) is `877.100 × 877.100 µm`.
6. **Dogfood `#4`, `#8`, `#9`, `#10`, `#11`, `#13`:**
   - `#4`: `src/tui/app/navigation.rs:696` uses `File::create` instead of `create_unique` (`src/tui/app/mod.rs:971-988`).
   - `#8`: `timing/sdc.rs:320` exact string is pinned by `tests/sta_parsers.rs:796` and `timing/sdc.rs:682`.
   - `#9`: `timing/power/report_power.rs:198` rejects `"power group"` but accepts OpenSTA `"group"`, inserting `Sequential`..`Pad` as fake cells; `UNITS` (`:20-26`) is a 5-element case-sensitive array lacking `"Watts"`; closing dashed rule (`:94-100`) skips `Total`; `src/tui/analysis.rs:180-188` prints `"Activity: Power (max 0 toggles)"`.
   - `#10`: `StaState::from_bundle` (`src/tui/sta_state.rs:44`) sets `active_path = 0`; `src/main.rs:617,665` pass `0`; CTS is attached at 4 sites (`app/mod.rs:476,578-583,698-706`, `sidecar.rs:198 → sta_state.rs:90-100`).
   - `#11`: `phys/presets/sky130.toml` omits `pwell` (assigning `z >= 160` above `met5`), omits `nwell` pin/label pairs (`64/16`, `64/5`), and leaves `orfs-gcd` auxiliary pairs (`78/44` `hvtp`, `81/4` `areaid`, `83/44` `text`, `236/0` `outline`, `66/15` `poly_short`) unmapped. `phys/cross_section.rs:81` slices on `'/'` before `role_of` and `short_name` (`L64/5`, `L64/16`, `L64/59` → `L64`).
   - `#13`: `src/tui/view.rs:924-929` `field()` uses `"{name:<10}"` (0 spaces for `len >= 10`); ~30 tests assert exact 10-col padding for `len <= 9`. `README.md:14`, `src/sta/cts_overlay.rs:287`, and `src/tui/analysis.rs:474` cite only PrimeTime `-path_type full_clock_expanded`.

---

## 3. Work Breakdown & File Ownership

### Wave H1 — Non-Breaking (`0.9.1`-ready, ~720 LOC core)

All 4 workers in **Batch H1-A** touch strictly disjoint files (28 files total, 0 overlap) and run in parallel in separate worktrees off `758a859`. **Batch H1-B** (`H1-5`) runs sequentially after merging H1-A into `phase-h/integration`.

| Task | Batch | Owned Files (disjoint within batch) | Est. Core LOC |
|---|---|---|---:|
| **H1-1** Viewport BVH-LOD (`P0-1`) | H1-A | `crates/sililand-phys/src/{lib,hier,congestion}.rs`, `tests/perf_h1_viewport.rs` | ~130 |
| **H1-2** Target-driven STA/Power overlay (`P1-1`) | H1-A | `crates/sililand-core/src/name.rs`, `src/sta/{mod,overlay,cts_overlay}.rs`, `src/power/overlay.rs`, `src/phys/spef.rs`, `tests/perf_h1_overlay.rs` | ~230 |
| **H1-3** Non-breaking DEF/GDS/OASIS/PDK (`P0-2`/`P1-2`) | H1-A | `Cargo.lock`, `crates/sililand-phys/Cargo.toml`, `crates/sililand-phys/src/{def_lef,gds,oasis,pdk}.rs`, `tests/{phys_gds,perf_f3_phys,phys_oasis,asic_learning_lab,perf_h1_phys_io}.rs` | ~160 |
| **H1-4** Cross-section Z-order & datatype (`#11`) | H1-A | `crates/sililand-phys/src/cross_section.rs`, `crates/sililand-phys/src/presets/sky130.toml`, `src/export/cross_section.rs`, `src/tui/cross_section.rs`, `tests/{cross_section,phys_hier_perf}.rs` | ~60 |
| **H1-5** Dogfood `#4,#8,#9,#10,#13`, `DIEAREA`, pick & wiring | H1-B | `crates/sililand-timing/src/power/report_power.rs`, `src/phys/mod.rs`, `src/main.rs`, `src/sta/cts_overlay.rs`, `src/tui/{sta_state,view,inspector,analysis,sidecar,input}.rs`, `src/tui/app/{mod,overlays,navigation}.rs`, `README.md`, `tests/{tui_sta,l3_lab_e2e,sta_e2e,congestion_power,d2_export_tui_cli,vcd_e2e,perf_h1_dogfood}.rs` | ~140 |

#### `H1-1` — Viewport BVH-LOD, Click-Pick & `Affine2d` Fast-Path (`FH-02`, `FH-03`, `FH-04`)
1. `phys/lib.rs`:
   - `Affine2d::from_gds` (`:847`): exact fast-paths for `angle_deg == 0.0`, `90.0`, `180.0`, `270.0`, skipping `to_radians().sin_cos()`.
   - In `build_index_on` (`:306-310`): skip empty refs (`has_geometry == Some(false)` or empty `parent_bbox`) when indexing `ref_tree` so empty refs cannot produce ghost collapsed outlines.
   - Add `pub(crate) fn query_lod(&self, root: u32, view: Aabb, min_item_extent: f64, collapse_box: f64, on_collapse: &mut impl FnMut(Aabb), on_hit: &mut impl FnMut(u32))` on `FlatBvh`. Use `u32` node indices (`count == 0` → inner node, children `root + 1` and `n.start`), and widen `Aabb32`'s four `f32` fields to `f64` explicitly (matching `query_by:691-696`; `Aabb32` has no `width`/`height`/`Into<Aabb>`). When an intersecting node satisfies `f64::from(n.max_extent) < min_item_extent`, `max_x - min_x < collapse_box`, and `max_y - min_y < collapse_box`, call `on_collapse(node_aabb)` and do not descend. (No separate `count == 1` branch.)
   - Re-export `pub use congestion::apply_congestion_overlay_clean;` at `phys/lib.rs:22`.
2. `phys/hier.rs`:
   - In `Walk::cell` (`:542-554`): compute `scale = (xform.a.abs() + xform.b.abs()).max(xform.c.abs() + xform.d.abs())` (matching `hier.rs:514-524,577`). When `self.budget.is_some()`, `let Some(z) = self.zoom`, and every distinct child cell referenced by `cell` that has geometry draws under the active layer filter (or all physical layers are visible — preventing ghost outlines when a subset of layers is hidden), call `cell.ref_tree.query_lod(0, v, SHAPE_LOD_CELLS / (scale * z), CELL_LOD_CELLS / (scale * z), ...)` and invoke `self.summary_box(chip_bbox, None)` directly (converting `if identity { b } else { xform.apply_aabb(b) }` once to chip coords; `summary_box` calls `chip_aabb_to_world` at `:906`, no temporary `collapsed: Vec<Aabb>`). Keep `ref_hits` sorted by index for determinism. Leave unbudgeted `query_viewport` unchanged (`tests/phys_v1_compact.rs:144,197-214`).
   - In `Walk::summary_box` (`:897-905`): when `self.budget` is `Some` and `comp.is_none()`, apply `budget.admit` to the new unowned summary candidate even when `!b.all`. (Scattered leaf hits and selectable `comp_id` items remain unbudgeted, preserving `hier.rs:1472-1484` and `overview_scene` at `hier.rs:132,1366,1455-1469`.)
   - In `Walk::cell_ref` (`:832-833`): when `identity && !r.is_array()`, reuse `r.parent_bbox`.
   - Add `pub fn pick_component_at(&self, world_pt: Point, max_depth: Option<usize>) -> Option<u32>` on `PhysicalLayout`: converts `world_pt` to chip coords, queries `ref_tree` with the point AABB `Aabb::new(x, y, x, y)` in original `refs` order (skipping empty refs), and returns the last matching `comp_id` (matching `scene/scene.rs:787-800` last-wins semantics so clicking a collapsed summary box still selects the exact component).
3. `phys/congestion.rs`: add `pub fn apply_congestion_overlay_clean(scene: &mut Scene, map: &CongestionMap)` sharing the paint body of `apply_congestion_overlay` without `retain` (keep `apply_congestion_overlay` stripping unchanged).
4. `tests/perf_h1_viewport.rs`: 100K flat `SREF` zoomed-out budgeted query produces far fewer items than 100K (e.g. `< 5,000` on `140×40`), unbudgeted count preserved, empty child refs produce no ghost box, `pick_component_at` returns the last `comp_id` matching `scene.pick_at`, `Affine2d::from_gds` 0/90/180/270° parity, and `sililand_phys::apply_congestion_overlay_clean` parity.

#### `H1-2` — Target-Driven STA/SDC/CTS/Power Overlay (`FH-04`, `FH-05`)
1. `core/name.rs`: add `pub fn plain_into<'a>(name: &'a str, buf: &'a mut String) -> &'a str` (preserving `trim()` and stripping all `\`) and `pub fn hier_name_into<'a>(name: &'a str, divider: char, buf: &'a mut String) -> &'a str` (preserving `trim()` and once-per-segment unescaping), returning a borrowed slice when no `\` and `divider == '/'`.
2. `src/sta/{mod,overlay,cts_overlay}.rs`:
   - Replace eager 4-map `Phys::names()` + `Phys::comps` with a two-stage target-driven `Phys::resolve`:
     - **Stage 1 (nets & pins):** collect exact finite net queries (including iterative `strip_bus_bit` prefixes), `Port`/`Bare` 1–3 candidates (`s`, `split_once('[').map(|(b,_)| b)`, `rsplit_once('/').map(|(i,_)| i)`), and `Pin` `(plain(comp), raw_pin)` pairs (via `rsplit_once(divider_char)`). Skip `AllInputs`/`AllOutputs` when `rtl.is_none()`. For `Port`/`Bare`, match **only** actual `rtl` ports (first dir wins via `entry().or_insert()`) or DEF `("PIN", p)` entries — never an unrelated internal net sharing the name. Scan `phys.nets` once with a reusable `plain_into` buffer.
     - **Stage 2 (components):** collect component queries from timing/SDC `Cell`/`find` targets, **pins of the resolved clock nets** when `rtl` Liberty is present (`overlay.rs:321-329,1118-1193`), active CTS pins (`cts_overlay.rs:89`), and standalone SDF cells/pins (`overlay.rs:1198-1218`). Scan `phys.components` once (skipped only when combined component query set is empty).
   - Preserve exact precedence: `find(name)` `comp(name) > net(name, longest stripped prefix) > comp(&name[..last]) (ExactLeaf) > comp(&name[..first]) (ProjectedOwner)` via `cuts(name, d)`; `port_net` `first exact (among matched port names) > first ("PIN", port) > first xprobe (only when rtl.is_some())`; sorted deduplicated port matches per target; layout order with consecutive dedup for `Pin(s)`.
   - Expose **`pub fn apply_sta_to_layout_clean`** (re-exported in `src/sta/mod.rs` so `src/main.rs` — a separate crate from `src/lib.rs` — can call it and `-D warnings` does not flag it unused) accepting `sdf: Option<(&SdfData, Option<&SdfIndex>)>` (building `SdfIndex` once when `None`) and optional CTS input so one `Phys` resolution + one `wires()` scan serves clocks, timing, SDF, and CTS together. Keep existing public `apply_*` functions delegating to the target-driven `Phys`.
   - Fix `clock_ink` (`overlay.rs:602-605`) to avoid rebuilding `clocks(sdc)` per `io_delay`. Reduce `Primitive` cloning at `overlay.rs:1078-1080` (do not add a duplicate empty-set check in `wires()`; `:1091-1094` already has it).
3. `src/power/overlay.rs`:
   - Make `apply_layout_activity_overlay_clean` `pub` (keeping `Option<&ActivityMap>` signature so `src/main.rs` can call it directly).
   - At `:73-90,122-147,155-166`, skip **only** the `nets: Vec<String>` and `wrapper()` build when `map.net_toggles.is_empty()` (keep cell power and VCD lookup intact). Use `foldhash::fast::RandomState` with `with_capacity`, `hier_name_into`, and skip `format!("{wrap}{}")` when `wrap.is_empty()`. Because `paint` (`:251-264`) takes `Fn`, keep the scratch buffer inside the closure or change `paint` to `FnMut`.
4. `src/phys/spef.rs`:
   - Make `apply_layout_rc_overlay_clean` `pub`.
   - At `:125-156`, narrow `item.design_ref` to `Net | Port | PhysicalNet` **before** inserting into `memo` so `PhysicalCell` rects/polygons are not cached as `None`.
5. `tests/perf_h1_overlay.rs`: parity tests for escaped dividers, `ProjectedOwner` vs `ExactLeaf`, bus-bit longest-prefix, `AllInputs`/`AllOutputs` (`rtl = None` / `Some`), `Port`/`Bare` rejecting same-name internal net without `PIN`/`rtl` port, `Net` clock driving Liberty clocked cell, `SdcTarget::Pin`, standalone SDF, `xprobe` fallback, and empty `net_toggles` power overlay.

#### `H1-3` — Non-Breaking DEF/GDS/OASIS/PDK Wins (`FH-01`, `FH-06`, `FH-07`, `FH-08`, `FH-14`, `RH-01`)
1. `crates/sililand-phys/Cargo.toml` + root `Cargo.lock`: add `hashbrown.workspace = true` and `memchr.workspace = true` (already in `Cargo.lock:932,1273`; updates only `sililand-phys`'s dependency edge list at `Cargo.lock:2427-2438`, 0 new external tuples).
2. `phys/gds.rs` & `phys/oasis.rs`:
   - **2-pt Manhattan `PATH` → `PhysGeom::Rect`** in `ribbon_polygon` (`gds.rs:648-652`, keeping `segment(pts)` duplicate-point handling at `:708-713`): when `ends = (a, b)` is finite, axis-aligned (`a.x == b.x || a.y == b.y`), `hw > 0.0`, and **not inverted** by negative `begin_ext_um`/`end_ext_um` (`start_ext <= end_ext` along the axis), return `PhysGeom::Rect(aabb)`. Keep the existing `Polygon` path for inverted segments (preserving `tests/phys_gds.rs:880-903` winding checks), `hw <= 0.0`, diagonal, and multi-point paths. Update the affected tests (`tests/phys_gds.rs:511-528`, `tests/perf_f3_phys.rs:264-291`, `tests/phys_oasis.rs:124-129,249-275,1410-1417`, `tests/asic_learning_lab.rs:219-224`) to verify exact counts, widths, extensions, and `Rect` bounds. *(Note on hit-testing `phys/hier.rs:740-762,778-781` → `scene/scene.rs:504-522`: `Rect` checks interior only, matching DEF routed wires at `def_lef.rs:955`; inverted/zero-width paths remain `Polygon`.)*
   - **Intern `RawRef` cell names** (private `pub(crate)`): store `name_id: u32` into `ref_names: Vec<SmolStr>` (via `hashbrown::HashTable<u32>`), shrinking `RawRef` from `72 B` to `56 B`. In `build_physical_layout`, resolve **`name_id → by_name → raw_idx → cell_of[raw_idx]`** (never index `cell_of` directly with `name_id`!), deduplicate `children` (`:170-181`) preserving first-seen order, and keep undefined reachable cell errors unchanged (`tests/phys_gds.rs:974`). Update `phys/oasis.rs:13,769-789,1055-1082` (repeated placement names, forward-referenced `CELLNAME`, `TEXTSTRING` position adjustment) to use the same interned `RawRef`.
   - **Skip throwaway `file_len` 4,096-sample estimator (`RH-01`):** `H2-1` replaces `RawCell.refs`/`shapes` with `SegVec`, so omit the estimator in `H1-3`.
   - **Cross-section-only component-meta skip (`FH-06`):** keep `load_gds_unindexed*` / `load_oasis_unindexed*` unchanged (regular `export` at `src/main.rs:597` may attach STA/power overlays). Add `pub fn load_gds_without_components_with_stack` / `load_oasis_without_components_with_stack` in `gds` and `oasis` (called only at `src/main.rs:575` in `H1-5`) that **still assign `r.comp_id = Some(id)`** (`tests/phys_gds.rs:309-333`) while leaving `components` empty. When `components` is populated, reuse one scratch `String` for `{macro_name}_{id}` and `SmolStr::new_static` for exact orthogonal orientations (`"R0"`, `"R90"`, `"R180"`, `"R270"`, `"MX R0"`, `"MX R90"`, `"MX R180"`, `"MX R270"`).
3. `phys/def_lef.rs` & `phys/pdk.rs`:
   - `def_lef.rs:624`: `self.refs.try_reserve(n)` on `COMPONENTS` when `lef` is non-empty; call `shrink_to_fit()` on `shapes` and `refs` at end of `parse_def` (skip `components`/`nets` if already exact).
   - Collect each net's pins into one reusable scratch `Vec<(SmolStr, SmolStr)>` on `DefBuilder` and freeze/append with exact capacity, accumulating across `NETS`/`SPECIALNETS` sharing a `net_id` and keeping `MUSTJOIN` separate (`:873-881,959-965`).
   - Share `SmolStr` via `.clone()` when `len > 23`: `PhysLabel.text` clones `inst_name` when `unescape_def` returns `Cow::Borrowed` (`:785,791,797`); `net.pins` `c` looks up `components` in a temporary `HashTable<u32>` indexing only `inst_name.len() > 23`; bare `macro_name` (`:792`) uses a small local `FastSet<SmolStr>`.
   - Replace `net_ids: FastMap<SmolStr, u32>` (`:321,582,622-627,660-666`) with `hashbrown::HashTable<u32>` indexing `self.nets` (bucket+ctrl `33 → 5 B` before load factor). Reuse one name hash function for find/insert/rehash, and handle `HashTable::try_reserve(n, hasher)` separately from `Vec::try_reserve` (different `TryReserveError` type; do not chain via `.and(...)`).
   - Cache `boundary_layer: LayerId` on `DefBuilder`; store `(LayerId, PhysGeom)` in `ViaDef` (`:596-618,1193-1205`) while marking layers as used **only** when a via is actually instantiated (`tests/def_icc2.rs:339-346`).
   - `Scan::plain` (`:1333-1339`) checks 4 delimiters (`"`, `\`, `#`, `;`): scan with `memchr3` for three + `memchr` on the prefix `..hit` for the fourth (preserving `tests/phys_def_stream.rs:186-239`), or keep the existing loop if benchmarking shows no gain.
   - Switch private `PdkStack::def_map` and `def_exact` (`phys/pdk.rs:81-83`) to `std::collections::HashMap<_, _, foldhash::fast::RandomState>`.
4. Tests: inline `#[cfg(test)]` in `phys/gds.rs` for private `RawRef` interning & `children` dedup; `tests/perf_h1_phys_io.rs` for public 2-pt `PATH` → `Rect` (incl. inverted/diagonal/multi-pt staying `Polygon`), `load_gds_without_components_with_stack` leaving `components` empty while preserving `comp_id`, `load_gds` preserving `components`, and DEF `SmolStr` sharing + exact `net.pins` capacity.

#### `H1-4` — Cross-Section `PWELL`, SKY130 Auxiliary Layers & Datatype (`FH-09`, `FH-10`)
1. `phys/presets/sky130.toml`:
   - Following `sky130.toml:1-3` (`drawing 20, pin 16, label 5`), extend `nwell` (`:14`) to `gds = [[64, 20], [64, 16], [64, 5]]`.
   - **Append at the end** of `sky130.toml` (preserving existing `LayerId`s `0..20` for `tests/phys_hier_perf.rs:143-189,452-464`) with distinct `z` and colors:
     - `pwell`: `gds = [[122, 16], [64, 59]]`, `z = 5` (distinct from `nwell`'s `10`), `color = [95, 130, 150]` (comment: SkyWater PDK `pwell.pin` & `pwell.label`; standard `sky130hd` has no `pwell.drawing`, and `64/44` is absent; DEF/LEF matches by name `pwell`).
     - `hvtp`: `gds = [78, 44]`, `z = 18`, `color = [145, 100, 160]` (SkyWater high-Vt LVPMOS implant mask).
     - Non-physical marker/text layers (verify exact `orfs-gcd` record types before editing `tests/phys_hier_perf.rs`): `areaid` (`[81, 4]`, `z = 1`), `text` (`[83, 44]`, `z = 2`), `outline` (`[236, 0]`, `z = 3`), `poly_short` (`[66, 15]`, `z = 31`).
2. `phys/cross_section.rs`:
   - Inspect the original `l.name` **before** splitting on `'/'` (`:81`).
   - `StackRole` has 5 variants (`Well`, `Feol`, `Metal`, `Cut`, `Mask`). Return `None` from `role_of` for `"prboundary" | "rows" | "areaid" | "text" | "outline" | "poly_short"` and `*blockage`; return `StackRole::Mask` for `"npc" | "hvtp"`. **Do not** globally drop unmapped `L<n>/<d>` layers so custom user PDKs keep their unmapped metals in cross-section and congestion (`FH-10`).
   - Sort `stack` (`:95`) by `(u8::from(s.role != StackRole::Well), s.z_order, s.id.0)` so `Well` layers (including DEF `pwell` under `sg13g2`/`generic` with `z >= 160`) always sit below `Feol` while keeping `z_order` strictly monotone on `sky130` (`tests/cross_section.rs:514-546`) and leaving `PdkStack::next_z` unchanged (`tests/phys_hier_perf.rs:427,441`).
   - Preserve `/{datatype}` in `short_name` (`:81,86,132-148`) when `l.name` is an unmapped `L<digits>/<digits>` layer.
3. `src/export/cross_section.rs:13,96`: render `&layer.name` when it fits `LEFT_W = 88.0` (e.g. up to 10 chars, covering `L99/12`, `L236/0`) instead of 5-char truncated `&layer.short`.
4. `src/tui/cross_section.rs:25,527,555,573-576`: account for the 1-column selection arrow inside `LABEL_W = 6` (5 chars max, truncating with `…` only when longer, or widen `LABEL_W` consistently across all 4 lines).
5. Tests (`tests/cross_section.rs`, `tests/phys_hier_perf.rs`): assert `pwell` sits below `nwell`/`met1`–`met5`, `hvtp` is `Mask` (excluded from `congestion` metal count and `connects_above`), `areaid`/`text`/`outline`/`poly_short` do not appear above `met5`, kept unmapped pairs (`L99/7` vs `L99/12`) retain distinct datatype labels without collapsing to `L99`, and `nwell` drawing/pin/label counts are verified.

#### `H1-5` — Dogfood `#4, #8, #9, #10, #13`, `DIEAREA` Display, Pick & Wiring (Batch H1-B) (`FH-03`, `FH-04`, `FH-05`, `FH-06`, `FH-11`, `FH-12`, `FH-13`, `RH-05`)
1. **`#10` Worst-slack ordering (B2, `FH-11`):**
   - `timing/timing.rs` stays untouched.
   - In `src/tui/sta_state.rs`: store `path_order: Vec<usize>` (stable permutation of `0..n` sorted by `slack_ns.total_cmp`) in the two places that accept a new `TimingReport` (`from_bundle` and `merge_timing_with_cts`), reorder `timing.paths` in place, and reset `active_path = 0`.
   - Route **all** 4 CTS attachment sites (`src/tui/app/mod.rs:476`, `578-583`, `698-706`, and `src/tui/sidecar.rs:198 → sta_state.rs:90-100`) through `App::set_cts_report` (`src/tui/analysis.rs:82-99`), which applies `self.sta.path_order` **once** to each fresh incoming raw `CtsReport.path_skews` (no `cts_reordered` flag, do not erase `path_order`). Keep `set_sta` (`src/tui/app/overlays.rs:85-89`) clearing `self.cts = None`. Preserve hidden state, tie order, and empty skews.
   - In `src/main.rs:617,665`: pick the first minimum-slack index (`slack_ns.total_cmp`) instead of literal `0`.
   - Update `tests/tui_sta.rs:425-446,565-569` (2nd = hold `-0.050`, 3rd = `MET 0.850`, keeping wrap and green assertions), `tests/l3_lab_e2e.rs:200-205`, and `tests/sta_e2e.rs:239-246`. Add a test checking `[Some, None, Some]` → `[Some, Some, None]` for `alu_timing.rpt` (`[0, 2, 1]`).
2. **`P2-2` `DIEAREA` display (`RH-05`):**
   - Add `pub fn die_area_bounds(phys: &PhysicalLayout) -> Aabb` in `src/phys/mod.rs`: inspect `phys.cells[phys.top_cell]` for an **unowned** (`ref_id.is_none()`) `prBoundary` `Rect` **or** `Polygon` (`phys/def_lef.rs:742-746`, `tests/phys_def_xprobe.rs:395-403`), convert its bbox via `chip_aabb_to_world`, and fall back to `phys.bounds`. Use at `src/tui/inspector.rs:1104` and `src/tui/view.rs:613`.
3. **`#9` OpenSTA `report_power` group summary (`FH-12`):**
   - In `timing/power/report_power.rs`: widen `UNITS` (`:20-26`) from 5 to 6 entries adding `("Watts", 1.0)` (case-sensitive match for `gcd_power.rpt:2`). When `header()` (`:194-214`) sees OpenSTA's `"Group"` two-line header with 4 power columns and unit, switch into a `group_summary_unit: Option<f64>` mode (do not return `None` early, which loses unit and closing rule): skip group rows (`Sequential`..`Pad`), detect the closing dashed rule, and parse the immediately following `Total <int> <sw> <leak> <tot>` (4 floats, ignoring trailing `%`) into `sum[..4]`, incrementing `found` (`:139`). `cell_power_w` stays empty. Expected on `gcd_power.rpt`: `5.9277e-3, 3.3645e-3, 2.2758e-9, 9.2922e-3 W`, `0` cells.
   - In `src/main.rs:623,671`: when `--power` is supplied and `painted == 0`, emit one `eprintln!` distinguishing group-summary-only (`cell_power_w.is_empty() && summary.total_w.is_some()` → print total watts and that no per-instance rows exist) from 0 visible matched instances (`power/overlay.rs:257-265`). Keep `exit 0` and `tests/congestion_power.rs:772,828,1025-1030`.
4. **`#8` Expanded-SDC hint:**
   - Keep `timing/sdc.rs:320` unchanged. In `src/main.rs:339` and `src/tui/sidecar.rs:77`, when the error contains `"no supported SDC constraints found"`, append the hint (`\nhint: ...` in CLI; single-line `; hint: ...` in TUI status per `sidecar.rs:183-215`): `sililand reads expanded static SDC (e.g. write_sdc / 6_final.sdc), not Tcl-variable SDC`.
5. **`#13` Inspector `field()` spacing & `-format full_clock_expanded`:**
   - `src/tui/view.rs:924-929`: `let mut label = format!("{name:<10}"); if !label.ends_with(' ') { label.push(' '); }`.
   - `README.md:14`, `src/sta/cts_overlay.rs:287`, `src/tui/analysis.rs:474`: list both PrimeTime `-path_type full_clock_expanded` and OpenSTA `-format full_clock_expanded`.
6. **`#4` TUI `e` non-destructive export (`FH-13`):**
   - `src/tui/app/navigation.rs:687-701`: use `create_unique` (`src/tui/app/mod.rs:971-988`, preserving `Result<PathBuf>` and `flush`) after scene generation succeeds, with `ext` = `"gate.svg"` / `"rtl.svg"` / `"svg"`. Keep `pane_too_large` / `export_scene(None)` before `create_unique` (`tests/perf_f5a_tui.rs:247-255`).
   - Update all 3 double-export tests: `tests/tui_sta.rs:727-750` (also isolate its reused temp dir per run), `tests/vcd_e2e.rs:480-494` (read and clean both pane files), and `tests/d2_export_tui_cli.rs:373-387` (verify both files and that the first copy is preserved).
7. **Wiring & collapsed click-pick (`FH-03`, `FH-04`, `FH-05`, `FH-06`):**
   - `src/phys/mod.rs:12-19`: re-export `apply_congestion_overlay_clean`.
   - `src/tui/analysis.rs:321`: `if let Some(map) = self.congestion() { apply_congestion_overlay_clean(scene, map); }`.
   - `src/main.rs:575`: route `--cross-section` to `load_gds_without_components_with_stack` / `load_oasis_without_components_with_stack`.
   - `src/main.rs:604-623`: call `apply_layout_rc_overlay_clean`, combined `apply_sta_to_layout_clean` (with `sdf.map(|s| (s, None))`), and `if activity_map.is_some() { apply_layout_activity_overlay_clean(...); }`.
   - `src/tui/app/navigation.rs:313-316,676-680` & `overlays.rs:305-324`: call combined `apply_sta_to_layout_clean`, passing CTS only when `self.show_cts_skew` and drawing CTS **at most once** while preserving CTS-only (`sta.is_none()`) and hidden-CTS (`tests/tui_bc_analysis.rs:298-314`).
   - `src/tui/input.rs:620-629`: when `scene.pick_at` returns `None` in Layout view, fall back to `phys.pick_component_at(world_pt, self.layout.max_depth)` and wrap in `DesignRef::PhysicalCell`.

---

### Wave H2 — Breaking `sililand-phys` Compact Storage (`0.10.0` / `1.0.0`)

Runs sequentially after Wave H1 passes on `phase-h/integration`.

#### `H2-1` — `SegVec`, `PackedRef` (16 B), `PackedRect` (20 B) & Lazy GDS Components (~880 LOC core)
- **Owned files (`FH-18`):** `crates/sililand-phys/src/{seg_vec.rs (new, pub(crate)),lib.rs,gds.rs,oasis.rs,def_lef.rs,hier.rs,cross_section.rs,congestion.rs,die_map.rs,cross_probe.rs}`, `src/phys/mod.rs`, `src/pnr/def_export.rs`, `src/sta/overlay.rs`, `src/tui/{inspector,search,flow_session}.rs`, `src/tui/app/{mod,tests}.rs`, `src/phys/budgeted_lesson_tests.rs`, plus 20 `tests/*.rs` files (`asic_learning_lab`, `congestion_power`, `cross_section`, `def_icc2`, `gzip_io`, `lab_loader`, `label_placer`, `perf_f3_phys`, `perf_g3_phys_oasis`, `perf_g4_parallel_phys`, `perf_h1_phys_io`, `phys_def_stream`, `phys_def_xprobe`, `phys_die_map`, `phys_drc`, `phys_gds`, `phys_hier_perf`, `phys_oasis`, `phys_v1_compact`, `pnr_def_bridge`). *(Do not touch `src/power/overlay.rs:131` or `src/tui/cross_section.rs:142`.)*
- **Exact layouts (64-bit, pure safe Rust, `unsafe_code = "forbid"`):**
  1. `pub(crate) struct SegVec<T>` (`~45` LOC, `RH-03`): private chunked backing store for large streams (`CHUNK_LEN = 65_536`, `SHIFT = 16`). Chunk 0 starts empty and grows naturally up to `65_536` (so small master cells pay minimal memory); subsequent chunks allocate exact `Vec::with_capacity(65_536)` (`1 MiB` for 16 B, `1.25 MiB` for 20 B; note 65,537 items leaves 65,535 unused slots in chunk 1, and only chunk 0 and the outer `Vec` reallocate).
  2. `#[repr(C)] pub struct PackedRef { pub cell_idx: u32, pub x_dbu: i32, pub y_dbu: i32, pub tag: u32 }` — **`size_of == 16 B`**, align `4`.
     - `tag` bits: `0..=1` = `rot90` (`0/90/180/270°`), bit `2` = `reflect_x`, bit `3` = `has_extra`, bits `4..32` = `extra_idx` (`0..2^28`, **`2^28` entries**, indexing `PhysCellDef::ref_extras: Vec<RefExtra>`; check `extra_idx < (1 << 28)` right before pushing, `FH-16`).
     - `RefExtra { origin_um: Point, angle_deg: f64, reflect_x: bool, mag: f64, array: Option<Box<ArrayGrid>>, explicit_bbox: Option<Aabb> }` — allocated only for `AREF`, non-90° angle, `mag != 1.0`, coordinates outside lossless `i32` DBU, or standalone `PhysCellDef::new` calls lacking `um_per_dbu` (`FH-15`).
     - `CompIds`: `None | Identity | Dense(Vec<u32>)` (`u32::MAX` sentinel = `None`; spill `comp_id == u32::MAX` into `RefExtra` or parallel sparse map so it cannot collide with `None`, `FH-16`). GDS/OASIS top uses `Identity` (`0 B/ref`).
     - Keep `CellRef` (`size_of <= 96 B`) as the public unpacked value descriptor returned by `layout.ref_at(cell, i)` / `cell.decode_ref(i, &cells, um_per_dbu)` and accepted by `PhysCellDef::new`.
  3. `#[repr(C)] pub struct PackedRect { pub min_x: i32, pub min_y: i32, pub max_x: i32, pub max_y: i32, pub layer: u32 }` — **`size_of == 20 B`**, align `4` (`layer` is a full 32-bit `u32`, `FH-16`).
     - `RectRefs`: `Empty | Packed(SegVec<u32>)` (bit `31`: `0 = Component`, `1 = Net`; `u32::MAX` = `None`). To avoid `Net(0x7fff_ffff)` colliding with `u32::MAX`, spill `Net(id)` with `id >= 0x7fff_ffff` to `shapes` (`FH-16`). When transitioning `Empty → Packed` mid-cell, pad the preceding `rects.len()` entries with `u32::MAX`.
     - Any non-`Rect` shape, `Net(id >= 0x7fff_ffff)`, or coordinate/half-width/extension (computed in `i64`/`i128` first) that does not round-trip losslessly to `i32` DBU spills to `shapes: Vec<(u32, PhysShape)>`, storing its **original insertion index** `orig_idx` (sorted ascending, `FH-17`). A 2-pointer merge preserves exact original draw/pick order on mixed cells (cost: `4 B` per exception shape; `0 B` when `shapes.is_empty()`). `ShapeIndex` and `cross_section.rs:287-303` / `hier.rs:461-496,525-539,584-588` share the same unified logical length and order.
  4. **DBU direction & bbox reconstruction (`FH-15`):** `PhysicalLayout::um_per_dbu: f64` (`gds.rs:283` passes `um_per_dbu`; `oasis.rs:560` passes `1.0 / unit`; **`def_lef.rs:350-356` stores `DBU/µm`, so pass `1.0 / dbu`** and verify parity with `x / dbu`). Loaders compute `local_bbox` and `ref_tree` bottom-up when `&cells` and `um_per_dbu` are in scope; standalone `PhysCellDef::new` preserves caller-supplied `CellRef` bboxes via `RefExtra` without inventing a default DBU that alters coordinates. Update `H1-1`'s `identity && !r.is_array()` bbox path to compute directly from `child.local_bbox` + `(x_dbu, y_dbu, rot90, reflect_x)`.
  5. **In-place `RawRef → PackedRef` (`FH-14`):** `RawCell.refs` is `SegVec<PackedRef>` storing interned `name_id: u32` in `cell_idx` (both `gds.rs` and `oasis.rs`, avoiding full-length temp `RawRef` `Vec`s). Resolve `name_id → by_name → raw_idx → cell_of[raw_idx]` **in place** — zero second allocation. Check `u32::try_from` separately for cell, name, comp, and shape IDs; keep unindexed traversal for oversized arrays (`phys/lib.rs:296-307,394-397`).
  6. **Lazy synthetic `components` (`FH-18`):** `build_physical_layout` leaves `components` empty for **both** `index == false` and `index == true`, setting `synthetic_components: bool = true` (removing `load_*_without_components_with_stack` from `H1-3`). Add `component_count(&self) -> usize`, `component(&self, id: u32) -> Option<Cow<'_, PhysComponentMeta>>` (preserving existing orientation string format including arbitrary float angles, `FH-21`), and `iter_components(&self)`. Update `phys/cross_probe.rs:80,102`, `src/sta/overlay.rs:999-1008`, `src/tui/{inspector.rs:1106, flow_session.rs:440-442, search.rs:334-362}` (keeping `Cow` alive while reading `.inst_name` and offsetting net search indices by `component_count()`), preserving sparse ID lookup (`phys/lib.rs:780-786`). Verify `tests/phys_oasis.rs:1350-1354`, `tests/lab_loader.rs:173-196,411-422`, `tests/gzip_io.rs:568`, and `tests/perf_h1_phys_io.rs` check logical counts and decoded values (not empty slices).
  7. **Keep `FlatBvh` `f64` build precision (`FH-17`):** do **not** convert temporary `boxes: Vec<Aabb>` to `Vec<Aabb32>` (`phys/lib.rs:309,398-409,534-563,996-1003,1052-1080,1089-1119`).
  8. Add `size_of::<PackedRef>() == 16` and `size_of::<PackedRect>() == 20` assertions in `tests/phys_hier_perf.rs`.
  9. **Storage arithmetic vs peak (`RH-03`):**
     - `SREF 10M` GDS XSec: `153 × 1 MiB` chunks (`153 MiB`) + `~1.3 MiB` floor + `~0.25 MiB` `BufReader` (plus small assembly/master overhead; target `<= 300 MiB` total Commit).
     - `jpeg` GDS XSec: `7` ref chunks (`7.0 MiB`) + `5` rect chunks (`6.25 MiB`) + remaining 3 `PATH`, 13,670 `BOUNDARY`, 1,968 `TEXT`, and per-master slack (target `<= 30 MiB` total Commit).
     - `Flat BOUNDARY 5M`: `77 × 1.25 MiB = 96.25 MiB` chunk storage (vs `676.6 MiB` `0.9.0` realloc peak).
     - `20M` stdcells GDS XSec (2 arrays only, `172–191M` `SREF` + `119–151M` `PATH`): `4.78–5.66 GiB` storage (full peak and indexed TUI with BVH + `die_map` are measured separately). Synthetic metadata eliminated when top-level: `1.19 GiB` at `10M`, `20.50–22.77 GiB` at `172–191M`.

#### `H2-2` — Optional DEF Shared Defined `VIAS` Only (`H-D1 = C`, ~120 LOC core, `FH-19`–`FH-22`)
- **Scope (`FH-21`, `FH-22`):** `PhysOrient` enum and `net.pins` CSR are **cut** (keep `SmolStr` on `PhysComponentMeta` and H1's exact-capacity `Vec<(SmolStr, SmolStr)>`). `H2-2` covers **only** sharing defined `VIAS` (`def_lef.rs:1020-1035`).
- **Owned files:** `crates/sililand-phys/src/{lib,def_lef,hier,cross_section,congestion,die_map}.rs`, `src/pnr/def_export.rs`, `src/sta/overlay.rs`, `src/tui/app/mod.rs`, `tests/{def_icc2,lab_loader,phys_def_xprobe,phys_def_stream,pnr_def_bridge}.rs`.
- **Contract (`FH-19`):** extend `CompIds` → `RefIds` (`None | IdentityComp | Dense(SegVec<u32>)`, spilling `Net(0x7fff_ffff)` / `Comp(u32::MAX)` to inline `shapes`). Store defined `VIAS` as shared synthetic via definitions marked distinctly from hierarchy cells so traversal walks them at the **original depth** as net-owned shapes (preserving rotation, array, `net_id`, net bbox, `max_depth`, `congestion.rs:359-361` power-net exclusion, `overlay.rs:1095-1113` wire highlight, and excluding them from `src/tui/app/mod.rs:1029-1035` hierarchy depth and chip cell count). Undefined via markers (`def_lef.rs:1036`, `260,660` on `jpeg`) stay `PhysGeom::Via`.
- **Expected `H2-2` delta (`FH-20`):** saves `4.19 MB` on `jpeg` (`1.68 GiB` @ 20M stdcells) and `1.19 MB` on `aes` (`1.21 GiB` @ 20M stdcells). Partial 20M DEF storage before labels, heap strings, indices, and transient allocations is `19.41 GiB` (`jpeg` ratio) / `20.74 GiB` (`aes` ratio) — do **not** claim `12–18 GiB`.

---

## 4. Verification & Acceptance Criteria

### 4.1 Automated Workspace Gates (run after merging each wave to `phase-h/integration`, `FH-23`)

Run in PowerShell inside the integration worktree with `$env:RUSTC_WRAPPER = ''` and check `if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }` after each Cargo command:

```powershell
$env:RUSTC_WRAPPER = ''
cargo fmt --all -- --check; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo clippy --workspace --all-targets -- -D warnings; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo test --workspace; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo test -p sililand-netlist --no-default-features; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo test -p sililand-timing --no-default-features; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo bench --no-run; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo build --release --locked --bin sililand; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo package --locked --offline --list | Out-Null; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } # run on clean commit (use --allow-dirty only mid-flight)

$tree = cargo tree --locked --offline -e normal --prefix none
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$bad = $tree | Select-String -Pattern '^(cc|psm|stacker) '
if ($bad.Count -ne 0) { $bad; exit 1 }

$u = git grep -n "unsafe" -- crates/ src/ ':!Cargo.toml' ':!*.md'
if ($LASTEXITCODE -gt 1) { exit $LASTEXITCODE }
if ($LASTEXITCODE -eq 0) { $u; exit 1 }
Select-String -LiteralPath Cargo.toml -SimpleMatch 'unsafe_code = "forbid"' -Quiet | ForEach-Object { if (-not $_) { exit 1 } }
```

Plus **lockfile symmetric-difference check**: parse all external `(name, version, source)` tuples in `Cargo.lock` vs `git show 758a859:Cargo.lock` — require count `352` and empty symmetric difference `|A ^ B| == 0` (only `sililand-phys`'s internal dependency edge list changes in `H1-3`).

### 4.2 Real & Synthetic Performance Acceptance Benchmarks (`FH-01`, `FH-24`, `RH-04`)

Run against the integration worktree's freshly built `target/release/sililand.exe` via a temporary Python wrapper that overrides `EXE` and `WORKDIR` in `<SCRATCH_ROOT>\sililand-scale\bench.py` and `bench_real.py` (do **not** mutate those scripts; delete generated `tmp*.gds`/`.svg` artifacts afterward).

| # | Benchmark | `0.9.0` Baseline | H1 Target | H2-1 Target (memo §7) |
|---|---|---:|---:|---:|
| 1 | `SREF 10M` TUI `zoom+` (zoomed out, `140×40` `halfblock`, input → **first changed complete frame**; also log first-byte & settle separately; fail on timeout/missing/`<= 0`) + interior canvas pixel count != `RGB(14,16,22)` (excl. chrome/cursor) & `Box`/`Braille` non-blank check | `883–1,239 ms` (`px=25`) | **`<= 33 ms`**, non-blank density | **`<= 33 ms`**, non-blank density |
| 2 | `SREF 10M` GDS XSec Peak Commit (`PeakPagefileUsage`; also log net `B/SREF` minus floor per `bench.py:303`, where `30 B/SREF = 286.10 MiB` net) | `2,143 MiB` (`224.6 B/SREF`) | record intermediate (not gated; ~1.45–1.82 GiB floor, `FH-01`) | **`<= 300 MiB`** total (`<= 286.10 MiB` net if enforcing `30 B/SREF`) |
| 3 | `jpeg` GDS XSec Peak Commit | `148.3 MiB` | record intermediate (not gated) | **`<= 30 MiB`** |
| 4 | `jpeg` `DEF+LEF` (`--layers met5`) delta for `+ --timing sta_max.rpt --sdc 6_final.sdc` (warmup + 3-run median, same build/DEF/LEF/`met5`, assert `rc == 0` on **every** run and verify overlay primitives emitted) | `+111.8 ms / +18.4 MiB` | **`<= +10 ms / <= +2 MiB`** *(measure & report; still scans 106K comp / 43.6K net / top shapes)* | **`<= +10 ms / <= +2 MiB`** |
| 5 | `jpeg` `TUI DEF+LEF+ALL` default STA badge & `Die` readout | `[STA: 1/60 slack 3.115 ns MET]`, `877.100 × 877.130 μm` | **`[STA: 1/60 slack -0.484 ns VIOLATED]`**, **`877.100 × 877.100 μm`** | same |

*(Spot-check on `orfs-gcd`: `--power gcd_power.rpt` emits stderr warning + `total 9.2922e-3 W` equivalent; `--sdc 1_2_yosys.sdc` exits 1 with expanded-SDC hint; `6_finish.rpt` defaults to `-1.40 ns`; `6_final.gds`/`6_final.def` `--cross-section` puts `pwell` below `nwell`/`met1` with 0 auxiliary layers above `met5` and no duplicate `L64`.)*

---

## 5. Added Guards

| Guard | What the user does, in ordinary use, that reaches it | User sees |
|---|---|---|
| `FlatBvh::query_lod` collapse + empty-ref skip + all-child-draws gate | Opens a chip with millions of `SREF`s zoomed out in TUI | Single summary box per `< 2`-cell cluster, no ghost boxes on hidden/empty cells |
| `summary_box` `budget.admit` for `comp.is_none()` | Opens a zoomed-out layout with densely stacked sub-pixel refs | New unowned summary candidates stay bounded by `VIEWPORT_ITEM_BUDGET` |
| `pick_component_at` fallback on click (`src/tui/input.rs:620-629`) | Clicks inside a collapsed zoomed-out cell cluster | Selects the last matching `comp_id` in original `refs` order |
| Two-stage net-then-comp `Phys::resolve` + `Port`/`Bare` strict match + `AllInputs`/`AllOutputs` skip when `rtl.is_none()` | Runs STA/SDC/CTS/SDF overlay on DEF (with or without `--rtl`) | Same overlay highlights (incl. Liberty clocked cells on `Net` clocks), without building 4 full-chip maps |
| `map.net_toggles.is_empty()` skip in `power/overlay.rs` | Opens layout with `--power` or `--vcd` | Same cell power/VCD overlay, without allocating 43K net `String`s per frame |
| Non-inverted `hw > 0` check in `ribbon_polygon` | Loads GDS/OASIS `PATH` (incl. inverted negative extension) | Normal 2-pt Manhattan becomes `Rect`; inverted/zero-width stays `Polygon` with original winding |
| `report_power` `Group` mode + `"Watts"` + `Total` row parse | Passes OpenSTA `report_power` (`gcd_power.rpt`) via `--power` | Total power shown in TUI (`A`); 0 fake cells; `export` prints 1 stderr warning distinguishing group-only vs 0 visible matches (`exit 0`) |
| `load_sdc` expanded-SDC hint (`src/main.rs`, `sidecar.rs`) | Passes ORFS input `1_2_yosys.sdc` with Tcl `$var` | Existing `exit 1` (CLI) or status line (TUI) plus expanded-SDC hint |
| `field()` trailing space when `!label.ends_with(' ')` | Views Inspector row with label length `>= 10` (`Components 813`) | Single space separating label and value; short labels unchanged |
| `create_unique` on TUI `e` | Presses `e` twice in the same directory | Saves `<stem>_1.svg` instead of silently overwriting user data (§3) |
| `PackedRef` → `RefExtra` & `PackedRect` → `shapes` spill (incl. `Net(0x7fff_ffff)` / `Comp(u32::MAX)` / `i64` overflow) | Loads `AREF`, non-90° angle, `mag != 1.0`, odd half-width `PATH`, or out-of-range ID/coord | Exact geometry and IDs preserved without truncation or sentinel collision |
| `extra_idx < (1 << 28)` & per-domain `u32::try_from` at parse ingress | Opens a file hitting 28-bit extra or `u32` ID limits | Plain load error instead of wrapping indices |
| `path_order` applied once per incoming `CtsReport` in `set_cts_report` | Opens/reloads TUI with out-of-order `--timing` + CTS skew | Path `1/N` is worst slack paired with its own skew |

---

## 6. Left Out, and the Result

- **`mmap` binary sidecar cache (`P1-2`):** Excluded under `unsafe_code = "forbid"`. Re-opening a large GDS/DEF re-parses from disk each run.
- **Parallel DEF `NETS`/`COMPONENTS` chunk parser (`P1-2`):** Pure-safe-possible, deferred until after H2 memory reduction is measured. DEF parses single-threaded.
- **`PhysOrient` enum & `net.pins` CSR (`FH-21`, `FH-22`):** Cut from `H2-2`. `PhysComponentMeta.orient` stays `SmolStr` (preserves arbitrary float angles); `PhysNetMeta.pins` stays exact-capacity `Vec<(SmolStr, SmolStr)>` (preserves `"*"`, unregistered pins, `MUSTJOIN`, and raw escapes).
- **Omitting per-component `PhysGeom::Label` (`56 B` + `~64 B` box = `~120 B/inst`, `~2.24 GiB` per 20M instances, larger with filler ratio):** Deferred to a future pass; all 106K component labels remain on `top_cell`.
- **`FlatBvh` `f32` temporary build boxes (`FH-17`):** Cut; preserves `f64` split centroids, ties, and bit-exact tests.
- **`.tlef` `LAYER WIDTH` parsing for DEF wire rendering:** `def_lef.rs:22` keeps `DEFAULT_WIRE_WIDTH_UM = 0.2`. `"Die"` readout is exact via `prBoundary` (`H-D5`), while rendered `met1` width stays `0.2 µm`.
- **Tcl `$var` / `[expr ...]` SDC evaluator (`#8`):** Scheduled as `silista-ecosystem-roadmap.md` `v0.1.5` upstream in `sililand-timing`.
- **Dogfood `#1`–`#3`, `#5`–`#7`, `#12` and `asap7` `--pdk` preset:** Deferred to a separate UX pass.
- **Gate Verilog / GDS full-chip SVG ceiling:** Unchanged.

---

## 7. For the Owner

- Confirm `H-D1` (**`B`** recommended: `H1 → H2-1`; choose tag `0.10.0` vs `1.0.0` at release), `H-D2` (**`B2`**), `H-D3` (**`B`**), `H-D4` (**`A`**), and `H-D5` (**`B`**).
- Note that `silista-ecosystem-roadmap.md` §1/§3 targets `siliir` `mmap` direct loading in `v0.3` alongside `unsafe_code = "forbid"`. Because `memmap2` requires `unsafe` in Rust, Phase H stays strictly safe and leaves the `v0.3` `mmap` vs pure-safe-read policy decision for `v0.3` planning.

---

## 8. Traceability (v1.0 → v2.0)

| Review ID | Resolution in v2.0 |
|---|---|
| `FH-01` | Moved `#2` (`<= 300 MiB`) and `#3` (`<= 30 MiB`) gates strictly to `H2-1`; removed unreachable `1,150 / 75 MiB` H1 gates and noted exact `(56 + 96) × 10M = 1,449.58 MiB` peak (`§2`, `§4.2`). |
| `FH-02` | Fixed `query_lod` to `root: u32`, explicit `f32 → f64` widening on `Aabb32`, `count == 0` children `root + 1`/`n.start`, and row-sum `scale` formula matching `hier.rs:514-524,577` (`§3 H1-1`). |
| `FH-03` | Skipped empty refs in `ref_tree`, gated subtree collapse on all-child-draws, added `pick_component_at` fallback in `src/tui/input.rs:620-629`, emitted `summary_box` inline without temp `collapsed` `Vec`, and scoped `budget.admit` accurately (`§3 H1-1`, `H1-5`). |
| `FH-04` | Exposed `pub fn apply_sta_to_layout_clean` (via `src/sta/mod.rs`), `pub` `_clean` RC/activity wrappers, `pub` `apply_congestion_overlay_clean` re-export, and `sdf: Option<(&SdfData, Option<&SdfIndex>)>` across the `lib.rs` / `main.rs` crate boundary (`§3 H1-1, H1-2, H1-5`). |
| `FH-05` | Split `Phys::resolve` into net-then-comp stages (incl. Liberty clocked-cell pins on `Net` clocks, CTS pins, standalone SDF), restricted `Port`/`Bare` to actual `rtl` ports / DEF `PIN`, preserved CTS-only/hidden once-only draw, narrowed `spef.rs` memo to `Net\|Port\|PhysicalNet`, and noted `paint` `FnMut`/scratch scoping (`§3 H1-2, H1-5`). |
| `FH-06` | Kept `load_{gds,oasis}_unindexed*` unchanged; added dedicated `load_*_without_components_with_stack` preserving `comp_id` for `src/main.rs:575` `--cross-section` only (`§3 H1-3, H1-5`). |
| `FH-07` | Separated `HashTable::try_reserve(n, hasher)` from `Vec::try_reserve`, deferred `ViaDef` used-layer marking to instantiation, preserved `NETS`/`SPECIALNETS` pin accumulation & `MUSTJOIN`, fixed `Scan::plain` 4-delimiter search, split unit vs integration tests, and added `Cargo.lock` to `H1-3` (`§3 H1-3`). |
| `FH-08` | Kept `Polygon` path for negative-extension-inverted and `hw <= 0.0` `PATH` segments (preserving `tests/phys_gds.rs:880-903`) and documented `Rect` interior hit-test parity with DEF wires (`§3 H1-3`). |
| `FH-09` | Replaced nonexistent `64/44` with verified SkyWater `pwell` `[[122, 16], [64, 59]]` (`z = 5`) appended at end of `sky130.toml`, plus `nwell` `[[64, 20], [64, 16], [64, 5]]` (`§3 H1-4`). |
| `FH-10` | Parsed `l.name` before `/` split, handled all 5 `StackRole` variants (`hvtp` → `Mask`, `areaid`/`text`/`outline`/`poly_short` → `None` in `sky130.toml` without globally dropping unmapped `L*` metals), fixed TUI `LABEL_W` arrow accounting, and tested datatype on kept `L99/7` vs `L99/12` (`§3 H1-4`). |
| `FH-11` | Corrected `set_cts_report` path to `src/tui/analysis.rs:82-99`, routed all 4 CTS attachment sites through it, removed `cts_reordered` flag, and added `[0, 2, 1]` skew permutation test (`§3 H1-5`). |
| `FH-12` | Widened `UNITS` to 6 entries adding `"Watts"`, added `group_summary_unit` mode preserving closing rule and `Total` row parsing (`9.2922e-3 W`, 0 cells), and distinguished group-only vs 0-visible warning (`§3 H1-5`). |
| `FH-13` | Switched to `create_unique` (preserving `Result<PathBuf>` and `flush`) and included all 3 double-export tests plus `tui_sta.rs` dir isolation (`§3 H1-5`). |
| `FH-14` | Fixed `name_id → by_name → raw_idx → cell_of[raw_idx]` resolution, first-seen `children` dedup, and `phys/oasis.rs:769-789,1055-1082` updates in H1 and H2 (`§3 H1-3, H2-1`). |
| `FH-15` | Fixed DEF DBU direction (`um_per_dbu = 1.0 / dbu`), `i64`/`i128` intermediate math, bottom-up loader bbox construction, and standalone `PhysCellDef::new` bbox preservation via `RefExtra` (`§3 H2-1`). |
| `FH-16` | Spilled `Net(0x7fff_ffff)` / `Comp(u32::MAX)` to avoid `u32::MAX` `None` collision, padded `Empty → Packed` `RectRefs`, removed bogus 31-bit `layer` limit, fixed `2^28` `extra_idx` check, and checked ID domains separately (`§3 H2-1`). |
| `FH-17` | Added `orig_idx` to `shapes: Vec<(u32, PhysShape)>` for 2-pointer exact-order merge; cut `FlatBvh` `f32` temporary `boxes` conversion (`§3 H2-1`). |
| `FH-18` | Added `tests/{lab_loader,gzip_io,perf_h1_phys_io}.rs` and `phys/cross_probe.rs` to `H2-1`, documented `Cow` lifetime & net offset in `search.rs`, and guarded `phys_oasis.rs` against empty-slice comparisons (`§3 H2-1`). |
| `FH-19` | Specified original-depth net-owned traversal for `H2-2` shared `VIAS`, excluded synthetic via cells from `app/mod.rs:1029-1035` counts, and added `tests/{def_icc2,lab_loader}.rs` (`§3 H2-2`). |
| `FH-20` | Replaced erroneous `13.6 MB / 5.8 GiB` and `12–18 GiB` DEF estimates with exact ORFS counts (`32,960` defined vs `260,660` undefined on `jpeg`, `4.19 MB / 1.68 GiB` saving, `19.41 / 20.74 GiB` partial 20M baseline); switched `H-D1` recommendation to `B` (`§0`, `§2`, `§3 H2-2`). |
| `FH-21` | Cut `PhysOrient` enum (preserved `SmolStr` and arbitrary float angles; corrected `112 B` alignment note) (`§3 H2-2`, `§6`). |
| `FH-22` | Cut `net.pins` CSR (kept exact-capacity `Vec<(SmolStr, SmolStr)>`; noted `"*"`/unregistered/`MUSTJOIN` and `1.18 GiB` saving) (`§3 H2-2`, `§6`). |
| `FH-23` | Fixed `git grep` exit-code `0/1/>1` handling, separate `cargo tree` exit-code + `Select-String` count check, `Cargo.toml` `forbid` check, symmetric-difference `Cargo.lock` check, and clean-commit `cargo package` rule (`§4.1`). |
| `FH-24` | Added explicit `cargo build --release --locked --bin sililand`, defined #1 as input → first changed complete frame (failing on `<= 0`/timeout), fixed `HalfBlock` background comparison against `RGB(14, 16, 22)`, and added `src/sta/cts_overlay.rs` & `src/tui/input.rs` to `H1-5` (`§3 H1-5`, `§4.1`, `§4.2`). |
| `RH-01` | Dropped throwaway 4,096-sample `file_len` estimator in `H1-3` (`§3 H1-3`). |
| `RH-02` | Distinguished `PhysLabel` 56 B vs ~64 B bin, 1–3 pin slack, bucket+ctrl vs load factor, and `2.24 GiB` (`120 B × 20M`) (`§2`, `§6`). |
| `RH-03` | Separated chunk storage from peak in `H2-1` and restricted `SegVec` to `pub(crate)` large streams (`§3 H2-1`). |
| `RH-04` | Pinned `#4` to warmup + 3-run median, `rc == 0` every run, overlay emission check, and `PeakPagefileUsage` delta (`§4.2`). |
| `RH-05` | Restricted `die_area_bounds` to unowned `prBoundary` `Rect` or `Polygon` on `top_cell` (`§3 H1-5`). |
| `RH-06` | Removed draft/self-contradictory prose and corrected `overview_scene`, `phys_v1_compact.rs:144`, and `phys_def_xprobe.rs` citations (`§3`, `§6`). |
| Roadmap | Added `OpenSTA`/`Xyce` GPLv3 clean-room rule, `0.10.0` vs `1.0.0` tag choice in `H-D1`, and `v0.3` `siliir` `mmap` vs `unsafe_code = "forbid"` note (`§0`, `§7`). |
