# Phase J — Roadmap P0: Trust, Provenance, PT Parity & Remote Terminal Stability (v2.0)

```text
Goal: Make `sililand` trustworthy when STA engineers open real PrimeTime/OpenSTA reports on VTE/X/remote terminals by (1) pinning persistent `DEMO`/`SIM`/`MODEL` badges and labeling derived/defaulted/missing values, (2) recording `file:line` source spans on timing, SPEF, SDC, and SDF IOPATH records (+0 B on 7 verified hot structs) with explicit on-demand raw-line preview, (3) adding shared-verdict PT parity checks + `--ref` diff (`sililand verify` CLI and TUI Inspector/badge) with row-kind-aware projection, and (4) fixing terminal surface detection (`VTE_VERSION=5204`, SSH+kitty, mux, `SILILAND_SURFACE`), non-truecolor 256-color downgrade, and `ratatui-image` raw-mode restore.
Size: Recommended lean scope (rustfmt-formatted non-test code, tests/docs excluded; stop line = 3 × core N, ceiling not target):
  - T1: core N = 800 → est. 1,100–1,550 (stop 2,400) [timing/audit/units 480; SPEF/SDC/SDF/missing 320]
  - T3: core N = 400 → est. 540–800 (stop 1,200) [env/probe/CLI surface 220; color/sync/mouse 180]
  - T2A: core N = 1,100 → est. 1,500–2,150 (stop 3,300) [math/CLI 360; projection 450; ref align/diff 290]
  - T2B: core N = 850 → est. 1,170–1,700 (stop 2,550) [badges/labels 260; pane/parity 330; async preview 260]
Don't: commit or copy internal study-group test cases, `write_spice_deck` dumps, logs, or proprietary PT outputs into `sililand` or `silista` (public/synthetic fixtures only); read or copy `OpenSTA`/`Xyce` GPLv3 source; introduce `unsafe` (`unsafe_code = "forbid"`); add external crates to `Cargo.lock` (keep 352/352 external tuples, 362 total); break `../silista v0.1` (`load_*`/`parse_*` signatures, 2-variant `SlackStatus::{Met, Violated}`, and `ns`-normalized public fields stay intact); add private fields to all-`pub` structs (`SdfData`, `SdcConstraints`, `ActivityMap` — breaks `..Default::default()` E0451); include pure location fields (`line`, `source_path`, `sources`) in `PartialEq`; add fields to `TerminalCaps` (use separate `TerminalEnv`); add `--ascii`/`SILILAND_ASCII`, `SILILAND_NO_SYNC`, per-key `ActivitySpans`, `SdfData` `interconnect_lines`, `CellLibrary.sources/file_idx`, or cross-section default-width footnotes in this phase (deferred per RJ-01/02/05/06); touch `sililand play`, mini P&R features, or Roadmap P1–P4; bump version before release approval; push to origin; or run `rm -rf` / `Remove-Item -Recurse` in shell commands.
Done when: All 4 tracks merge cleanly (`T1 ‖ T3 → T2A → T2B`) with `cargo fmt --check`, `cargo clippy --workspace --locked --all-targets -D warnings`, `cargo test --workspace --locked`, `cargo bench --workspace --locked --no-run`, `--no-default-features` crates, `cargo package --locked --offline --list`, `Cargo.lock` 352/352 external tuples, `unsafe` 0, leak scan 0, `sililand verify` fixture checks (exit 0/1/2), and `../silista` smoke check (13 tests + clippy) all green.
Objections: one section in each worker report, with `file:line` evidence.
```

- **Baseline:** `sililand` local `main` at **`628253703f49d169bba35d267ea2faa643091e08`** (`v0.10.0 @ bff0506` + `Playground P0` `2a409b8`, `6282537`; unpushed). Separate CLI `../silista v0.1.0` at `bdd22a5310c22f22354990ae6ae773e7289697ab`.
- **Revision basis:** Independent Codex (`gpt-6.3-astra xhigh` + `anti-defensive-build`) review `docs/REVIEW_J_TRUST_P0.md` — **FJ-01–FJ-15 (15 must-fix)** and **RJ-01–RJ-06 (6 recommended trims)** all addressed (see §7 traceability).
- **Package exclusion:** `Cargo.toml:61-62` excludes `docs/PHASE*.md` and `docs/REVIEW_*.md` from `sililand`'s crate tarball.
- **Target next release:** **`v0.11.0`** (additive `pub` fields on `sililand-timing`/`sililand-spef` structs break external complete struct literals; keep `0.10.0` during implementation and document the breaking literals in `v0.11.0` notes; `../silista v0.1` has zero direct literals/destructurings and needs zero source changes).
- **Observed `vde` terminal (2026-12-17):** `TERM=xterm-256color`, `COLORTERM=truecolor`, `TERM_PROGRAM=`, `LC_CTYPE=LANG=en_US.UTF-8` (`UTF-8`), `TMUX=`, `STY=`, `SSH_CONNECTION=`, `DISPLAY=:1`, `VTE_VERSION=5204` (`VTE 0.52.4`), `VTE_CJK_WIDTH=`. User confirmed `--surface box` looks identical to `auto` (no Sixel/Kitty; `1×1` thin lines, no escape garbage) and **`Braille` (`g`) renders cleanly and looks noticeably better** (`SILILAND_SURFACE=braille` solves the persistent default).

---

## 0. Policy Decisions (`TJ-D1` – `TJ-D6`)

| ID | Decision | Confirmed Choice & Boundary |
|---|---|---|
| **TJ-D1** | Source-line storage & SemVer | **A:** Inline `pub line: u32` (1-based; `0 = unknown / derived / >u32::MAX`) on verified `+0 B` structs (`rustc 1.99.1` x86_64 MSVC: `NetParasitics` 56 B, `TimingPoint` 88 B, `IoDelay` 64 B, `SdfIoPath` 176 B, `ClockDomainSkew` 96 B) and small-count structs (`TimingPath`, `ClockDef`, `GeneratedClockDef`, `TimingException`, `PathSkew`, `ClockSink`, `ClockEdge`). Public `source_path: Option<Arc<Path>>` on all-`pub` roots (never private, avoiding E0451). Release as **`v0.11.0`** (no `0.10.x` non-breaking claim). *(Note: `T1` does not touch `CellMeta`/`CellPinMeta` per `RJ-02`.)* |
| **TJ-D2** | `report_timing` `Fanout`/`Cap`/`Trans` | **A:** Preserve column positions in `Header` only; defer storing/displaying/diffing `Fanout`/`Cap`/`Trans` to Roadmap P2. Never conflate PT `Cap` with SPEF or Liberty `Pin Load`. |
| **TJ-D3** | Raw source-line preview | **A:** Inline `basename:line` on timing/SPEF/SDC/SDF-IOPATH metrics **plus** explicit `Enter`-triggered raw-line preview on the highlighted first visible `Stages` row when Inspector is focused, backed by an async reader (1 in-flight request + latest cached result; never reloads on draw/scroll). |
| **TJ-D4** | Top-bar PT parity badge | **B:** Append `[PT !n]` immediately after `[STA: ...]` **only when `n > 0`** (using `FJ-09`'s confirmed-error count shared with CLI). Inspector always prints the explicit `PT Parity` verdict, inspected scope, and projected/missing counts. Keep `tests/tui_sta.rs:554` `80×24` string intact on clean paths. |
| **TJ-D5** | `--ascii` / `SILILAND_ASCII` | **B (revised per `RJ-06`):** Defer full ASCII mode to a separate follow-up. Observed `vde` is UTF-8 + Braille-capable, and Unicode also appears in 7+ other TUI modules (`view`, `inspector`, `cross_section`, `waveform`, `modals`, `palette`, `playground`). Focus P0 on probe-free `Auto`, `SILILAND_SURFACE=braille`, and non-truecolor 256-color downgrade. |
| **TJ-D6** | Clean-room fixtures | **A (mandatory):** Public/synthetic fixtures only in repo tests (`fixtures/synopsys/*` + synthetic tests). Run `sililand verify` on internal study-group cases / PT dumps strictly on the user's work machine; never import dumps, raw text, or logs. |

---

## 1. Wave Structure & Strict Disjoint File Ownership (`FJ-01`)

```text
Wave 1 (Parallel, isolated worktrees off 6282537):
    T1 (Parsers, Spans, Units & TimingAudit)   ‖   T3 (Terminal Env, Probe, Color/Sync/Mouse & CLI --surface)
                                    │                                  │
                                    └──────────────┬───────────────────┘
                                                   ▼ (merge into phase-j/integration)
Wave 2 (Sequential):            T2A (Row-Kind Projection, Arithmetic/Ref Diff & `sililand verify` CLI)
                                                   │
                                                   ▼
Wave 3 (Sequential):            T2B (`DEMO`/Derived Labels, Inspector Spans/Async Preview & TUI Parity)
```

- **Wave 1 disjointness (`T1` ∩ `T3` = ∅):** `T3` leaves `TerminalCaps` (its 4 `pub` fields) completely untouched and injects a separate `TerminalEnv`, so `T3` never touches `tests/cross_section.rs` or any other `TerminalCaps` literal outside `T3`'s own files. `T1` does not touch `crates/sililand-core/src/ir.rs` or `crates/sililand-liberty/src/lib.rs` (per `RJ-02`), nor `src/main.rs` or `src/tui/mod.rs`.
- **Single-owner sequential handoffs:**
  - `src/main.rs`: `T3` owns `--surface` (`Option<SurfaceArg>` + `SILILAND_SURFACE`) → `T2A` adds `Command::Verify` and `export` stderr warning.
  - `src/tui/app/navigation.rs`: **`T2B` sole owner** (both Sixel/Kitty exit `needs_terminal_clear` and hidden-pane summary invalidation).
  - `src/sta/mod.rs`, `src/sta/overlay.rs`, `src/sta/cts_overlay.rs`: `T2A` owns re-exports, `verify_projection`, overlay unit display, flightline break, and any `cts_overlay.rs:57,113,280` update required by `ResolvedPoint`/`MatchKind` (never leave an orphaned variant or broken `MatchKind::ExactLeaf` caller). `T2B` owns the CTS `observed` text tweak (`cts_overlay.rs:308`).
  - `tests/tui_sta.rs`, `tests/perf_h1_overlay.rs`, `tests/sta_overlay.rs`, `tests/cts_skew.rs`, `tests/cross_section.rs`, `tests/tui_spef_rc.rs`, `tests/pnr_integration.rs`: `T1`/`T3` update only struct literals & parser/surface contract expectations in Wave 1; `T2A`/`T2B` update parity/UI expectations in Waves 2–3.

---

## 2. Track Specifications

### Track `T1` — Parsers, Spans, Units & `TimingAudit` (core 800 → est. 1,100–1,550 LOC, stop 2,400)
**Owned files:**
- Crates: `crates/sililand-timing/src/{lib,timing,sdc,sdf,cts}.rs`, `crates/sililand-timing/src/power/{mod,report_power,saif}.rs`, `crates/sililand-spef/src/lib.rs`, `crates/sililand-phys/src/def_lef.rs`, `src/phys/mod.rs`.
- Existing test struct literals & parser tests (`FJ-01` exact inventory, excluding `CellLibrary`/`CellMeta`/`CellPinMeta` per `RJ-02`): `tests/cross_section.rs:1131`, `tests/perf_f2_spef_overlays.rs:194,480+,541+`, `tests/tui_spef_rc.rs:47,77+,79`, `tests/cts_skew.rs:151`, `tests/congestion_power.rs:731-746,846-878,1128+`, `tests/perf_h1_overlay.rs:153-280+`, `tests/sta_overlay.rs:112-201,766+`, `tests/sta_parsers.rs:545-603,745-753`, `tests/vcd_overlay.rs:434-454`, `tests/tui_sta.rs:83-188` (plus `src/tui/analysis.rs:636+` & `power/activity.rs:53` only if `..Default` breaks — keep `pub` fields + `Default` so both remain untouched).
- New test: `tests/trust_p0_parsers.rs`.

1. **Source spans & `PartialEq` separation (`FJ-01`, `FJ-02`, `RJ-01`, `RJ-02`):**
   - Root paths (16 B `Option<Arc<Path>>`; `None` for `parse_*`, `Some(Arc::from(path))` for `load_*` on **both** normal and large-file early-return paths like `spef/src/lib.rs:309-325`):
     - `SpefSummary`: private `source_path` + `pub fn source_path(&self) -> Option<&Path>` (keeps `SpefSummary` private layout).
     - `TimingReport`, `SdcConstraints`, `SdfData`, `CtsReport`, `ActivityMap`: **`pub source_path: Option<Arc<Path>>`** (`Default = None`; never private on all-`pub` structs). Keep `pub source: SmolStr` unchanged. `CtsReport` clones `Arc` from `TimingReport`.
   - Inline `pub line: u32` (1-based; `0 = unknown / derived / >u32::MAX`):
     - Zero-byte padding structs (pin with `#[cfg(target_pointer_width = "64")] const _: () = assert!(size_of::<T>() == ...);` tests!): `NetParasitics` (`56 B`), `TimingPoint` (`88 B`), `IoDelay` (`64 B`), `SdfIoPath` (`176 B`), `ClockDomainSkew` (`96 B`).
     - Small-count structs: `TimingPath` (`line`, `arrival_line`, `required_line`, `slack_line`, `raw_path_index: usize` or `u32` counting dropped `Startpoint:` blocks? Store `dropped_before` or `source_block_index` in `TimingAudit` so `TimingPath.index` stays the accepted 0-based index), `ClockDef`/`GeneratedClockDef`/`TimingException` (`line`), `PathSkew` (`launch_line`, `capture_line`), `ClockSink` (`min_line`, `max_line` — update when extremum changes at `cts.rs:195-217`), `ClockEdge` (`line`).
   - **Manual `PartialEq` (`FJ-02`):** Keep comparing `source: SmolStr` and all numeric/semantic fields (incl. `time_unit`, `has_res`, `defaulted_units`, `used_triplet_typ`), and **exclude** `source_path` and **all pure `*_line` fields** from `PartialEq` on `TimingReport`, `TimingPath`, `TimingPoint`, `SdcConstraints`, `ClockDef`, `GeneratedClockDef`, `IoDelay`, `TimingException`, `SdfData`, `SdfIoPath`, `CtsReport`, `ClockDomainSkew`, `ClockSink`, `ClockEdge`, `PathSkew`, `SpefSummary`, `NetParasitics`. (Preserves `tests/perf_f2_spef_overlays.rs:333-340`, `sdc.rs:642-684`, `tests/gzip_io.rs:162-191`, `tests/lab_loader.rs:137-155,403`, `tests/perf_g1_timing.rs:119-135`, `tests/perf_g1_sdf_drc.rs:91`.)
   - **Deferred (`RJ-01`, `RJ-02`):** Do NOT add `SdfData.interconnect_lines`, `SdfCell.line`, `ActivitySpans`, or `CellLibrary.sources/file_idx`. `ActivityMap` gains only `pub source_path: Option<Arc<Path>>` (stays without `PartialEq`).
2. **SPEF (`FJ-03`, `crates/sililand-spef/src/lib.rs`):**
   - Set `NetParasitics.line` from `start = lx.line` (`:437`).
   - Add private `has_res: Vec<u64>` bitset on `SpefSummary` (1 bit/net, `1.25 MB` at 10M nets) + `pub fn net_has_res(&self, idx: usize) -> bool` + index-returning lookup helper `pub fn lookup_index(&self, name: &str) -> Option<usize>` (so TUI avoids re-searching by name on duplicates/buses).
   - Set the `has_res` bit **only when an actual `*RES` record is parsed** (both `fast_line` and multiline fallback, **including explicit `0 Ω`**; empty `*RES` section or missing `*RES` leaves bit `0`). Empty lines return `0` without setting the bit.
   - Permute `has_res` using the exact same `nets.swap(k, from)` permutation inside `sort_worst_first` (`:75-114`) before discarding the permutation (or rebuild bits from final order). Existing `from_nets` sets all bits `true`.
   - Record `pub fn used_triplet_typ(&self) -> bool` (detecting triplets at `:455, 492, 538-549`) and `pub fn defaulted_units(&self) -> (bool, bool)` (distinguishing omitted `*C_UNIT`/`*R_UNIT` from explicit `1 FF`/`1 OHM`), and compare `has_res`, `used_triplet_typ`, and `defaulted_units` in `SpefSummary::PartialEq`.
   - Set `source_path` in **both** the large-file early return and normal path of `load_spef` (`:309-325`).
3. **Timing parser, units & `TimingAudit` (`FJ-05`, `FJ-06`, `FJ-07`, `crates/sililand-timing/src/timing.rs`):**
   - Read optional `Design :` and `Time_unit` / `Time Units` banner lines before the first path (`pub design: Option<SmolStr>`, `pub time_unit: Option<SmolStr>` on `TimingReport`). Normalize recognized units (`fs`, `ps`, `ns`, `us`, `ms`, `s`, with optional numeric multiplier like `1ps`/`10ps`) to `ns` **once in the parser** so `*_ns`, CTS, `--tol`, `--ref`, and `../silista` all share `ns`. For unknown explicit units, record a `ParseAnomaly` and do not scale or mislabel as `ns`.
   - **Header & column parsing (`FJ-05`):** Identify PT standalone `Incr`/`Path` vs OpenSTA `Description`-format `Delay`/`Time`; group known two-word headers (`Delta Delay`, `Arrival Time`) into a single `Col::Other` column preserving right-edge position so a blank `Incr` never steals `Delta Delay`.
   - **Row wrapping & trailing tokens (`FJ-05`):** Merge 3-line wrapped PT points (name → `(CELL)` → numbers) and OpenSTA wrapped `Description` (numbers → continuation text), terminating on the next normal row/rule/summary. Preserve `(net)`-only lines and `clock clk (rise edge)`. Strip/record trailing `<-`, `H`, `(opt)` after `(CELL)`/`(net)` without breaking type extraction, and record standalone or suffixed `*` (SDF) / `&` (RC) delay markers. Record both `start_line` and `value_line` when wrapped (in `TimingAudit`; `TimingPoint.line` holds `start_line`).
   - **Slack status (`FJ-05`):** Keep `SlackStatus::{Met, Violated}` (so `../silista/src/model.rs:43-47` compiles unchanged). Match exact `VIOLATED`/`MET` token case-insensitively; for any other label (e.g. `UNTESTED`), store the raw label + `ParseAnomaly` in `TimingAudit` and derive the fallback `SlackStatus` from slack sign (never showing `UNTESTED` as green `MET` in TUI/CLI).
   - **Single-pass `TimingAudit`:** Add `load_timing_with_audit` / `parse_timing_with_audit` returning `(TimingReport, CtsReport, TimingAudit)` (keeping `load_timing*` / `parse_timing*` untouched). Per path: `capture_clock_points: Vec<TimingPoint>`, per-point audit metadata (`value_line: u32`, `port_dir: Option<PortTag>` for `(in)`/`(out)`/`(inout)`, `delay_markers`, `incr_q_ns: Option<f64>`, `path_q_ns: Option<f64>` — where `q_i` is the least-significant displayed decimal step converted to `ns`!), `arrival_q_ns`, `required_q_ns`, `slack_q_ns`, `repeat_required_ns: Option<(f64, f64)>`, `repeat_arrival_ns: Option<(f64, f64)>` (with `q_i`), `explicit_check_kind: bool`, `raw_slack_label: Option<SmolStr>`, `source_block_index: usize` (counting dropped `Startpoint:` blocks). Report-level: `anomalies: Vec<ParseAnomaly>` (dropped incomplete `Startpoint:` blocks with line numbers, missing `Endpoint:`, column collisions/fallbacks, summary `path.or(incr)` fallbacks, `unwrap_or(0)` launch/data split fallbacks, unknown `time_unit`, non-standard `slack` label, slack sign vs label mismatch). *(Note: `diff_timing_reports` lives in `T2A`, not `T1`, so it consumes both audits cleanly.)*
4. **SDC, SDF, SAIF, Power & DEF (`FJ-04`, `FJ-05`, `FJ-06`, `RJ-03`):**
   - `sdc.rs`: add `set_units` (with value option `-time`) to supported commands; add `pub time_unit: Option<SmolStr>` on `SdcConstraints`; convert `period`/`waveform`/`delay` using the active unit at each command (`ns` default when omitted). Keep unit-only SDC failing with the existing unsupported/no-constraints error (`:785-796`). Update `tests/sta_parsers.rs:745-753` ignored count `7 → 6`. Track 1-based starting `line` on `ClockDef`, `GeneratedClockDef`, `IoDelay`, `TimingException`.
   - `sdf.rs`: fix `Build::cond` (`:779-827`) by capturing the opening-paren line of the last top-level item before re-lexing and injecting it before `arc.next()`; capture normal `IOPATH` opening-paren line before closing `)`.
   - `power/saif.rs` (`FJ-04`): **keep existing `t0 + t1 + tx` denominator** (do NOT include `TZ`; preserves `tests/congestion_power.rs:731-746` `0.6` and `tests/perf_g1_timing.rs:177-185` `0.6`). Only skip inserting `net_duty` when `t0.is_none()` (still preserve `TC`/`IG`!) or denominator `== 0.0`. Explicit `T0=0` is valid.
   - `power/report_power.rs` (`FJ-04`): keep reported `Total` first; when absent, sum **only when all 3 components are complete (non-`N/A`)** — drop partial-sum `u_c/U1` (update `tests/congestion_power.rs:846-878` and its independent reference parser: length `4 → 3`, `u_a/u_b` kept). Always keep updating the hierarchy stack for sum-less parents so child paths stay intact. Record `pub total_derived: bool` on `PowerSummary` (`Default = false`) and `pub derived_cell_totals: bool` (or flag per derived design/cell total) on `ActivityMap`.
   - `crates/sililand-phys/src/def_lef.rs` (`RJ-03`, `:38-44, 110-128, 859-887, 913`): record `saw_size: bool` when a `MACRO` `SIZE` is completely parsed and set `has_lef_size` via `is_some_and`, preserving pin/OBS (`:694-709`).
   - `src/phys/mod.rs:61-71` (`RJ-03`): add `pub fn die_area_bounds_with_kind(phys: &PhysicalLayout) -> (Aabb, bool)` (`true` = explicit `DIEAREA`/`prBoundary`, `false` = `phys.bounds` fallback), delegating `die_area_bounds` to it.

### Track `T3` — Terminal Env, Probe Safety, Color/Sync/Mouse & CLI `--surface` (core 400 → est. 540–800 LOC, stop 1,200)
**Owned files:** `src/render/mod.rs`, `src/render/gfx.rs`, `src/tui/mod.rs`, `src/main.rs` (`--surface` args only), `tests/render_surfaces.rs`, `tests/pnr_integration.rs`, and new `tests/terminal_fallback.rs`. *(Does NOT modify `TerminalCaps` fields, `src/tui/app/navigation.rs`, `src/render/box_tui.rs`, `src/tui/loading.rs`, or `tests/cross_section.rs`.)*

1. **Pure `TerminalEnv` & `from_env_with` (`FJ-11`, `src/render/mod.rs`):**
   - Keep `TerminalCaps`'s 4 existing `pub` fields and `Default` unchanged; keep `TerminalCaps::default()` behavior untouched in existing pure resolver tests so host env never leaks into tests.
   - Treat **empty strings** (`""`, e.g. `SSH_CONNECTION=`, `TMUX=`, `STY=`, `TERM_PROGRAM=`) as **unset** (`filter(|s| !s.is_empty())`).
   - Distinguish **Windows unset `TERM`** from explicit `TERM=dumb` (unset `TERM` is `basic_term = false` on Windows, `true` on Unix).
   - Fields on `TerminalEnv`: `in_mux` (`TMUX`, `STY`, `TERM` starts with `tmux`/`screen`, `TERM_PROGRAM == "tmux"`), `remote` (`SSH_CONNECTION`, `SSH_TTY`, `SSH_CLIENT`), `vte_version: Option<u32>` (parsed from `VTE_VERSION`), `is_dumb: bool`, `basic_term: bool` (Unix unset `TERM`, `dumb`, `vt100`, `vt102`, `vt220`, `linux`, `ansi`, `cons25`, prefix `rxvt`/`putty`/`dtterm`), `truecolor: bool` (`!basic_term` and Windows/`WT_SESSION` or `COLORTERM` `truecolor`/`24bit` or known-truecolor `TERM`/`TERM_PROGRAM`/`KITTY_WINDOW_ID`/`GHOSTTY_RESOURCES_DIR`/`KONSOLE_VERSION`/`WEZTERM_EXECUTABLE`/`ITERM_SESSION_ID`/`ALACRITTY_SOCKET`/`vte_version >= Some(3600)`), `allow_auto_gfx: bool` (**exclusions checked FIRST**: `false` if `in_mux || remote || basic_term || vte_version.is_some()` or `TERM_PROGRAM` is `WezTerm`/`Konsole` — so `SSH + TERM=xterm-kitty` is `false`!; then positive local allowlist: Windows/`WT_SESSION`, or `KITTY_WINDOW_ID`/`TERM == "xterm-kitty"`/`GHOSTTY_RESOURCES_DIR`/`TERM == "xterm-ghostty"`/`TERM_PROGRAM` in `ghostty|kitty|contour|rio|foot|mlterm|mintty`/`TERM` starts with `foot`), `sync_update: bool` (`true` for Windows Terminal / Kitty / Ghostty / WezTerm / Alacritty / iTerm2 / `vte_version >= Some(7800)`; `false` for `VTE 5204`, `basic_term`, `screen`, `remote`, unidentified `xterm-256color`).
   - `SILILAND_SURFACE` precedence (`FJ-11`): change the 5 `--surface` CLI fields in `src/main.rs:68-69,171-172,221-222,250-251,473-474` to `Option<SurfaceArg>` (removing implicit default `Auto` so omitted vs explicit `--surface auto` are distinguishable). Resolution order: **explicit CLI (incl. `--surface auto`) → valid `SILILAND_SURFACE` → `Auto`**. Invalid `SILILAND_SURFACE` prints **one** warning to stderr and falls back to `Auto`; invalid CLI `--surface` stays a clap error. Do not apply `SILILAND_SURFACE` to `--list`, `export`, `verify`, or `play`. Resolve `flow` before starting the session (`src/tui/mod.rs:434-436`).
   - Inject `TerminalEnv` once at the live entrypoints (`Screen::probe`, `run_pnr`, `run_flow_with_options`, `run_lab`) and store it on `App` (or pass through) so lab lesson switches preserve the same injected env (`src/tui/mod.rs:237-244,351-352,435-436,445-477`). *(If storing on `App` in `src/tui/app/mod.rs` is needed, keep it minimal — 2 lines — and `T2B` receives it sequentially.)*
2. **Probe safety & `ratatui-image 12.0.0` leak guard (`FJ-12`, `src/render/mod.rs`, `src/render/gfx.rs`):**
   - `Auto` calls `probe()` only when `tty && env.allow_auto_gfx` (which already excludes `in_mux`, `remote`, `basic_term`, `VTE`). Explicit `Kitty`/`Sixel` probes only when `tty && !env.basic_term`.
   - When `probe()` runs: set `kitty_shared_memory_object = None` when `env.remote` (and reuse the exact same `remote` predicate in `src/render/gfx.rs:138-140,382-386`). Keep `ratatui-image`'s default `timeout_ms` (`2000`, per `RJ` — avoid untested `300 ms` false timeouts since `Auto` no longer probes uncertain terminals). Reject Kitty capability if `TERM_PROGRAM` contains `WezTerm`/`Konsole`.
   - Wrap `Picker::from_query_stdio_with_options` with a `Drop` guard that calls `crossterm::terminal::enable_raw_mode()` **only if `!crossterm::terminal::is_raw_mode_enabled()`** (if `enable_raw_mode()` fails, abort probe without calling `Picker`!) and calls `disable_raw_mode()` on drop **only if this probe enabled it** (protects Unix `termios` on `NoStdinResponse` early `?` without breaking an already-raw caller; note on Windows `crossterm`'s `disable_raw_mode` re-enables all 3 standard bits — separate arbitrary mixed-mode restoration from completion criteria).
3. **Fallback surface, RGB downgrade, sync update & mouse (`FJ-11`, `FJ-12`, `RJ-06`):**
   - Physical/P&R `Auto` upgrade `Box → HalfBlock` requires `env.truecolor && !env.basic_term` (otherwise stays `Box`). On `VTE 5204` (`truecolor = true`, `allow_auto_gfx = false`), schematic `Auto` is `Box`, layout/P&R `Auto` is `HalfBlock`, and `SILILAND_SURFACE=braille` yields `Braille` for both.
   - `draw_frame` (`src/tui/mod.rs:628`): inside the draw closure (after `app.render(frame)`, before diff), when `!env.truecolor`, convert `cell.fg`/`cell.bg` `Color::Rgb(r,g,b)` to nearest xterm-256 `Color::Indexed` (6³ cube + 24 grayscale; `Color::Reset` when `env.is_dumb`). **Skip `cell.fg` when `cell.symbol().contains('\u{10EEEE}')`** (because a preceding delete escape may be prepended).
   - `FrameSink`: gate **both** `BeginSynchronizedUpdate` and `EndSynchronizedUpdate` on `env.sync_update` (omitting both on `VTE 5204`, empty frames, and failure paths). Track `SYNC_ENABLED` / `MOUSE_ENABLED` / `ALT_SCREEN_ENABLED` `AtomicBool`s so `restore_terminal()` sends **only** disable sequences for features actually enabled (no stray `EndSynchronizedUpdate`/`DisableMouseCapture` on `play` exit or loading cancel).
   - Mouse capture (`src/tui/mod.rs:698`): skip entirely on `dumb`/`vt100`. On Unix, enable `?1000h ?1002h ?1006h` (dropping unused `?1003h` all-motion and `?1015h`) and disable those exact 3 in reverse order (`?1006l ?1002l ?1000l`). On Windows, keep `crossterm`'s WinAPI `EnableMouseCapture`/`DisableMouseCapture` pair.

### Track `T2A` — PT Parity Engine, `--ref` Diff & `sililand verify` CLI (core 1,100 → est. 1,500–2,150 LOC, stop 3,300)
**Owned files:** `src/sta/mod.rs`, `src/sta/overlay.rs`, `src/sta/verify.rs` (new), `src/sta/cts_overlay.rs` (only if `ResolvedPoint`/`MatchKind` callers at `:57,113,280` change), `src/main.rs` (`Command::Verify` + `export` stderr warning), `tests/sta_overlay.rs`, `tests/perf_h1_overlay.rs` (only if expectations adjust cleanly), and new `tests/pt_parity.rs`.

1. **Per-token arithmetic parity (`FJ-07`):**
   - For any relation with independently rounded time tokens `q_i` (ns), default tolerance is `Σ(q_i / 2) + 1e-12` across **both sides** (`(k+1)q/2` for `k` increments vs total, `3q/2` for `prev + incr = path` and slack). `--tol` (finite `>= 0.0` ns; `0.0` allowed) overrides the default for each equation.
   - Sum `launch_clock_points` + `data_points` continuously; restart running sum at `capture_clock_points`. Include `input external delay` rows in arithmetic (not in pin projection). `(net)` rows with missing `incr` (Fanout/Cap-only) do not break the running sum; genuine missing `incr` gaps pause and resume at the next `path_ns` without filling `0.0`, recording coverage.
   - `Max`: `required − arrival == slack`; `Min`: `arrival − required == slack`. Repeat rows invert `arrival` (`Max`) / `required` (`Min`). Do not fail `-0.00` on sign alone. `--include-clock` must never alter arithmetic results. Flag unknown `raw_slack_label` (e.g. `UNTESTED`) and label-vs-sign contradictions.
2. **Shared row-kind-aware projection (`FJ-08`, `src/sta/overlay.rs`, `src/sta/verify.rs`):**
   - Share per-row resolution between CLI `verify`, Inspector, and overlay drawing (scene-free helper works even when `instances + assigns + ports > 50_000`).
   - If `is_net == true`, look up nets first; if only a parent instance/component matches, record `ProjectedOwner` (never `ExactLeaf`!). Distinguish ports from same-named nets by role (`port_dir`). Apply `cuts()` before stripping escapes. Flag duplicate `plain()` collisions between **distinct objects of the same kind** as `Ambiguous`.
   - Validate pins against `PortConn.port_name`, positional child ports, or `CellMeta` pins (`ir.rs:117-132,183-186`). Treat same-instance `CK→Q` / `A→Y` as cell arcs (not broken nets). Check pin-to-pin connectivity only when driver, load, and bit are determined (do not mark output-only tables or whole-bus `NetId`s as broken, `tests/sta_overlay.rs:442-452`). Flag edge flips (`r → f`) across the same net.
   - DEF port aliases: register `result_out[0]` and base port in `Phys::ask_find` for timing alone (without requiring SDC). On `alu_sky130.def:18,49`, prefer actual `( PIN ... )` binding in `NETS` over a same-named net and report the conflict, leaving SDC `port_net` behavior untouched. *(Supported scope: aliases present in `NETS`; PINS-only connections without `NETS` are out of scope unless noted.)*
   - Break flightlines (`overlay.rs:616-623`) at genuinely unmatched stages while passing through anchorless valid nets. Keep `matched_stages` as total name-resolved count and break out `exact`, `projected`, `missing`, and `undrawn` separately (scene-less CLI does not judge `undrawn`). Keep existing `MatchKind::ExactLeaf` callers compiling (add detail enum `ResolveDetail` / `ResolveKind` rather than breaking `tests/sta_overlay.rs` needlessly).
   - Update `overlay.rs:594,641-644,702-719` time formatting to respect `time_unit` (explicit `ps` shown with unit; implicit `ns` keeps short `ns` + single SVG legend note `unit assumed ns`, `FJ-06`).
3. **Unified `n` verdict table (`FJ-09`, shared by CLI & TUI):**
   - **Default errors (`n`):** required parse loss (dropped incomplete `Startpoint:` blocks, missing `Endpoint:`, unknown explicit `time_unit`), arithmetic/status contradiction outside tol, `--ref` confirmed diff, confirmed-leaf wrong pin / wrong cell (same library context — see `alu_icc2.def` note below) / wrong bit connectivity / same-net edge flip (no cascading double-count from a single root cause; **`VIOLATED` is NOT an error**).
   - **Informational projection (not counted in default `n`):** RTL owner projection, cross-probe owner, bus-bit strip, confirmed DEF alias, unmapped row (e.g. `U_OBUF_0` absent from RTL/DEF, CTS buffers), ambiguous/incomplete DEF pin, undrawn object, and macro-name mismatch on `alu_icc2.def` (`sky130_fd_sc_hd__fa_1` vs `FA_X1`). Result: `alu_timing.rpt` on `alu_syn.vg`, `02_alu_hier.v`, `alu_icc2.def`, `alu_sky130.def` and `alu_cts_timing.rpt` all report default **`n = 0`** with inspected scope + projected/missing counts!
   - **`--strict`:** elevates projected, bus-stripped, ambiguous, unmapped, and macro-name diff to failures (keeps confirmed DEF alias passing; ignores `undrawn` in scene-less CLI).
   - **`--include-clock`:** reports launch and capture actual clock pins/nets/ports separately (excluding prose rows like `input external delay`, `clock network delay`).
   - TUI counts distinct errors of the **active path** (never double-counting arithmetic across Split/Compare; report-level dropped blocks counted once). CLI counts across the selected scope.
4. **`--ref` diff & `sililand verify` CLI (`FJ-10`, `src/main.rs`, `src/sta/verify.rs`):**
   - `diff_timing_reports(a, a_audit, b, b_audit, tol_override)`: pair in original order by `(startpoint, endpoint, path_group, path_type, check_kind)` + ordinal **before** `--path N` filtering; count added/removed paths. Align stages by name + row kind, stripping common prefix/suffix and running bounded LCS only on the differing middle. Compare cell, pin, edge, `incr`, `path`, `arrival`, `required`, `slack`, status, and missingness (ignore filename/line shifts).
   - `Command::Verify(VerifyArgs)`: `--timing <FILE>`, optional `paths: Vec<PathBuf>` (do **not** flatten `LoadConfig` directly since `LoadConfig.paths` is `required = true` at `src/tui/mod.rs:75-99`; construct `LoadConfig` only when non-empty), `-I`, `-D`, `--top`, `--lib`, `--yosys`, `--layout <DEF>`, `--lef <LEF>` (requires `--layout`), `--ref <FILE>`, `--path <all|N>` (original 1-based `#N`, default `all`), `--tol <NS>`, `--format text|json` (1 JSON doc to stdout, diagnostics to stderr; never truncate by `LIST_ROWS`), `--strict`, `--include-clock`.
   - Exit codes (explicit `ExitCode` mapping on `Verify` branch only; preserve existing commands): **`0`** = match, **`1`** = confirmed mismatch or partial dropped block, **`2`** = CLI/I/O/total parse failure.
   - `export` (`src/main.rs:630-642, 686-698, 1317-1336`): print one stderr warning line only when worst-path `matched_stages < total_stages` (preserving stdout and SVG).

### Track `T2B` — `DEMO`/Derived Labels, Inspector Spans/Async Preview & TUI Parity (core 850 → est. 1,170–1,700 LOC, stop 2,550)
**Owned files:** `src/tui/{inspector,view,sta_state,analysis,sidecar,modals,waveform,cross_section,palette,input}.rs`, `src/tui/app/{mod,overlays,navigation}.rs`, `src/sta/cts_overlay.rs:308`, `src/lab.rs`, `README.md`, `tests/{tui_sta,tui_lab,a3_palette_lab,l3_lab_e2e,tui_sandbox,tui_spef_rc,cts_skew,cross_section,synopsys_tui,phase4_integration,tui_drc,tui_waveform}.rs` (only affected assertions), and new `tests/trust_p0_tui.rs`.

1. **Persistent badges (`FJ-15`):**
   - `view.rs:494`: `[Lab {id}/10 DEMO]`.
   - `inspector.rs:69`: pinned `" Inspector [DEMO] "` when `lab_guide.is_some()`. **Do NOT add a 2-line sentence inside `lab_guide_lines`** (80×24 Lab 3 Split inner width is 26 cols; 2 extra lines shrink HUD from 10 to 8 rows `< 9` min, hiding HUD!). `[Lab N/10 DEMO]` + pinned `" Inspector [DEMO] "` suffice (or keep any card addition strictly `<= 1` line).
   - `modals.rs:224`: add `[DEMO]`.
   - `sandbox` (`sandbox.is_some()`): label `[SIM: ...]` / `Sandbox VCD (ideal)` / `Sim Wave` across `view.rs:490`, `inspector.rs:309`, `waveform.rs:196`, `analysis.rs:186-193,375-380` (keep normal VCD, keys, and save format untouched).
   - Mini P&R HUD (`view.rs:845-868`): `" P&R HUD [MODEL] "` and append `grid` after numbers (preserving `"P&R HUD"` search token); also show `[MODEL]` in P&R mode top bar when HUD is hidden.
   - `view.rs:443-508`: keep clean `80×24` `[Schematic] [STA: 1/3 slack -0.420 ns VIOLATED] alu_top` intact; when `n > 0` (`TJ-D4 = B`), append `[PT !n]` visibly alongside `DEMO`/`SIM`.
2. **Derived/defaulted labels & bug fixes (`FJ-03`, `FJ-04`, `FJ-06`, `RJ-03`, `RJ-04`, `RJ-05`, `RJ-06`):**
   - SPEF: use `lookup_index` across `inspector.rs:442-461,528,1084-1094` and `cross_section.rs:644-650`. Replace stray Korean `"배선 0.5ΣR·C 근사 "` (`inspector.rs:458`) with `0.5ΣR·C est `; label `Hottest (0.5ΣRC est)` and cross-section `ΣR {:.1}Ω C {:.1}fF ~{:.1}ps (0.5ΣRC)`. When `!spef.net_has_res(idx)`, display `-` instead of `0.0 Ω / 0.0 ps` (and do not describe missing-R nets as measured 0 in rank/heatmap). Append `(typ)` when `used_triplet_typ()` and `(default unit)` when `defaulted_units()`.
   - Units (`FJ-06`): display explicit `ps` (in source unit or `ns` with unit tag) and print `(unit assumed ns)` once in Inspector when `time_unit.is_none()`.
   - SDF (`RJ-04`): call `DelayTriplet::corner_label()` (`sdf.rs:25`) and label `Cell max ({corner})` / `Wire max ({corner})` (never bare `Cell max`, which reads like max corner). Fix `inspector.rs:979-1010` to check actual arc & aggregate presence instead of `out.len() == 2` on cells.
   - Partial sums & fallbacks: `Cell Area` shows `(k/n cells)` (all instances); `Load Cap` → `Pin Load` with `(k/n)` (known input pins); CTS appends `observed` (`analysis.rs:212`, `cts_overlay.rs:308`); congestion status bar appends `rel. density`; SAIF duty notes `(T0+T1+TX)` (and omits when absent); `report_power` distinguishes design total derived vs reported and fixes `max 0 toggles` fallback when power total is missing (`analysis.rs:189-193`); `Die` → `Bounds` in both `inspector.rs:1104` and `view.rs:613` when `die_area_bounds_with_kind` is `false`; GDS/OASIS synthetic names add `(ref)`. *(Deferred: cross-section default-width footnote per `RJ-05`, `μ→µ` mass rename per `RJ-06` unless trivial — skip `μ→µ` to avoid touching `tui_drc`/`phase4_integration` for zero width-bug fix.)*
3. **Inline `basename:line` & explicit async raw-line preview (`FJ-13`):**
   - Reuse `inspector.rs:1243-1251` (`basename:line`) on timing path (`start`/`arrival`/`required`/`slack`/stage), SPEF (`*D_NET` line for net & C; mark ΣR/RC/rank derived), SDC (`ClockDef`/`GeneratedClockDef`/`IoDelay`/`TimingException`), and SDF `IOPATH`. Omit line when `line == 0`. Display basename only in `Timing Path` heading (`inspector.rs:824`) + sorted/original index `Timing Path 1/60 (#14)`.
   - Raw-line preview (`FJ-13`): when Inspector is focused, mark the **first visible stage** (mapping wrapped display rows back to stage index; updates as user scrolls). Pressing `Enter` in Inspector expands/collapses its raw source line (and wrapped value line if different); `Enter` outside Inspector keeps ruler/drill-down (`input.rs:157-159,224-225`).
   - Never open files on draw/scroll. On explicit `Enter` request, spawn/use a background reader calling `sililand_core::io::open_buf_maybe_gz` (actual API at `io.rs:59-72`), reading only up to the requested line, keeping **at most 1 in-flight request + latest cached result**, and discarding stale responses on reload/file switch. For `source_path == None`: if `lab_guide.is_some()`, read directly from the embedded fixture string (`src/lab.rs:35`); otherwise display name + line only. Escape control characters in rendered lines; missing disk file fails only the preview line.
4. **State sync, parity rendering & graphics clear (`FJ-14`, `T2B` sole owner of `navigation.rs`):**
   - `sidecar.rs:43-49,73-75,207-215`: send `(TimingReport, CtsReport, TimingAudit)` together. Unify Lab 3/6 double parsing (`src/lab.rs:576-589`) into one audit parse. Permute `audit` **once** with `path_order`. On paths loaded without audit (`set_sta` / `merge_timing_with_cts`), run value-based checks and never claim "parse verified".
   - Store Compare mode's right-pane schematic summary separately (`app/overlays.rs:209-211,335-357`) and read per focus/selection (`inspector.rs:658-662`). Invalidate hidden-pane summaries and Inspector cache on `set_view`, path change, re-merge, hierarchy move, and successful reload (without recomputing arithmetic on camera pan/zoom). When `instances + assigns + ports > 50_000`, still feed scene-free projection summary to Inspector.
   - Render `PT Parity` line (`match` or `N mismatches (parse/math/proj/conn)` + inspected scope), split `Matched` (`exact / projected / miss`, plus `undrawn`), per-stage marker in `Stages` from `OverlaySummary::resolved` (`✓`/`~`/`?`/`✗`), and `Mismatches (n)` capped by `LIST_ROWS = 200` (display cap only; never changes `n`). Never paint unknown `raw_slack_label` (e.g. `UNTESTED`) as green `MET`.
   - Set `self.needs_terminal_clear = true` when exiting Kitty/Sixel in `cycle_surface` (`navigation.rs:539-554`) and leaving `Split` (`navigation.rs:448-451`) only when the exited pane was using a graphics surface.
   - Fix `tests/tui_sta.rs:93-132` hand-built `Min` path `required = arrival - slack` sign bug (`FJ-09`), and update only the exact label assertions changed above (`tests/tui_lab.rs`, `tests/a3_palette_lab.rs`, `tests/l3_lab_e2e.rs`, `tests/tui_sta.rs`, `tests/synopsys_tui.rs`, `tests/tui_spef_rc.rs`, `tests/cross_section.rs`, `tests/cts_skew.rs`, `tests/tui_sandbox.rs`, `tests/pnr_integration.rs`).

---

## 3. Verification Gates

Run with `$env:RUSTC_WRAPPER = ''`, `$env:CARGO_BUILD_JOBS = '12'`, checking `$LASTEXITCODE` after each:
1. Per-Wave-1 worktree: `cargo check --workspace --locked --all-targets` before merging.
2. `cargo fmt --all -- --check`
3. `cargo clippy --workspace --locked --all-targets -- -D warnings`
4. `cargo test --workspace --locked` (incl. `trust_p0_parsers`, `terminal_fallback`, `pt_parity`, `trust_p0_tui`, 64-bit `size_of` asserts for all 5 modified `+0 B` structs, SPEF sort/tie/dup/64-bit-boundary/explicit-0/no-res/`from_nets`, `COND` opening-paren line, `perf_f2_spef_overlays` repeated report, wrap value line, and 80×24 Lab 3 Split HUD visibility).
5. `cargo bench --workspace --locked --no-run`
6. `cargo test --locked -p sililand-timing --no-default-features`, `cargo test --locked -p sililand-netlist --no-default-features`, `cargo test --locked -p sililand-playground --no-default-features`.
7. `cargo package --locked --offline --list -p sililand` (confirm `docs/PHASE_J_*` & `docs/REVIEW_J_*` excluded).
8. `Cargo.lock` external `(name, version, source)` symmetric difference == `0` vs `6282537` (`352/352`, total `362`).
9. `git grep -n "unsafe" -- crates/ src/ ':!Cargo.toml' ':!*.md'` (exit 1).
10. Privacy leak scan on both `git diff 6282537..HEAD` and untracked/docs files (0 local username / private IP / email matches).
11. `sililand verify` CLI smoke on `fixtures/synopsys/`: all 5 paths (`alu_timing.rpt` P0–P2, `alu_cts_timing.rpt` P0–P1), `alu_syn.vg`, `02_alu_hier.v`, `alu_icc2.def`, `alu_sky130.def` (default `n = 0`, `--strict` flags projected/missing/macro diff, `--include-clock` separates clock), `--ref` self-diff (exit 0), mutated/inserted/deleted row (exit 1), truncated/bad file/bad `--path N` (exit 2), JSON stdout + diagnostics stderr, `export` stderr warning only on unmapped stages.
12. Post-merge `../silista` smoke check (pointing at the updated `../sililand` `main`): `cargo test --offline` (13/13) and `cargo clippy --offline --all-targets -- -D warnings` (0 warnings).
13. *(Platform boundary noted honestly)* Windows runs verify TUI/CLI/env-injection/WinAPI mouse; Unix PTY raw-mode probe timeout recovery and real `vde` `VTE 5204` visual confirmation cannot execute natively on Windows and are verified by the Linux CI run (`--locked` tests) plus user check on `vde` with `SILILAND_SURFACE=braille`.

---

## 4. Added Guards

| Guard | Ordinary user action that reaches it | User sees |
|---|---|---|
| `[Lab N/10 DEMO]` + pinned `" Inspector [DEMO] "` | Runs `sililand lab` and scrolls Inspector (incl. 80×24 Lab 3 Split) | Persistent `DEMO` label without squeezing out the P&R HUD |
| `[SIM: ...]` / `" P&R HUD [MODEL] "` + `grid` | Opens sandbox (`S`) or mini P&R (`v`) | Distinguishes synthetic sim/grid from real VCD/DEF |
| `0.5ΣR·C est`, `(typ)`, `Cell max ({corner})`, `Bounds`, `(ref)`, `-` for missing `*RES` | Opens SPEF/SDF/DEF/GDS in Inspector or cross-section | Never mistakes an approximation, corner, or missing `*RES` for measured `0.0` or PT delay |
| Unit normalization + `(unit assumed ns)` / unknown-unit anomaly | Opens a `ps`-unit, unitless, or unknown-unit report/SDC | Consistent `ns` math/diff with explicit unit cue |
| `TimingAudit` + `verify_projection` + `[PT !n]` | Loads a timing report or runs `sililand verify` | `[PT !n]` on confirmed errors only; Inspector shows `PT Parity`, scope, projected/missing, and `Mismatches` with `file:line` |
| `allow_auto_gfx` (exclusions first) + `probe()` owned `Drop` guard | Opens on `VTE 5204`, SSH+kitty, `screen`/`tmux`, `dumb` | Zero `Auto` stdio probe; explicit probe restores raw mode only if it enabled it |
| `Color::Rgb → 256` downgrade (skip `U+10EEEE` fg) | Opens on non-truecolor terminal | Readable 256-color (or `Reset` on `dumb`) without SGR corruption |
| Conditional `DECSET 2026` + matched mouse disable + graphics clear | Runs on `VTE 5204` / exits `play` / leaves Sixel via `g` or `Split` | No unused disable sequences, no `?1003h` flood, no Sixel ghost pixels |
| Async single-in-flight `Enter` preview | Presses `Enter` on an Inspector stage row (incl. `.gz`) | UI stays responsive; stale reads discarded; control chars escaped |

---

## 5. Left Out, and the Result

- **Full ASCII mode (`--ascii` / `SILILAND_ASCII`, `TJ-D5 = B` / `RJ-06`) & `μ → µ` rename:** Deferred; Unicode box-drawing/symbols remain (verified UTF-8 + Braille on `vde`).
- **`SILILAND_NO_SYNC` & `300 ms` probe timeout:** Omitted; `sync_update` is gated automatically by `TerminalEnv`, and `probe()` retains default `2000 ms` (only runs on allowlisted local terminals or explicit `--surface kitty/sixel`).
- **Per-key `ActivitySpans`, `SdfData.interconnect_lines`, `SdfCell.line`, `CellLibrary.sources/file_idx` (`RJ-01`, `RJ-02`):** Deferred; those views show file/derived labels and `(k/n)` coverage until a follow-up.
- **Cross-section default-width footnote (`RJ-05`):** Deferred (chord length differs from wire width).
- **SAIF `TZ` in duty denominator (`FJ-04`):** Kept as `T0 + T1 + TX` (labeled; omits duty if `T0` absent).
- **`TimingPoint` `Fanout`/`Cap`/`Trans` (`TJ-D2 = A`), `SlackStatus::Unknown`, PINS-only DEF aliases (without `NETS`), `SIGTERM`/`SIGHUP` restore, Roadmap P1–P4, `sililand play` P1:** Deferred.

---

## 6. Remote `vde` Quick Tip (Immediate & Post-P0)

- **Now (`v0.10.0`):** run with `--surface braille` (or press `g` to cycle to `Braille`).
- **After Phase J (`v0.11.0`):** add `export SILILAND_SURFACE=braille` to shell rc on `vde` (auto skips stdio probe, disables `DECSET 2026`, preserves truecolor).

---

## 7. Codex Review Traceability (`docs/REVIEW_J_TRUST_P0.md`)

| ID | Summary | Reflected In |
|---|---|---|
| **FJ-01** | Exact literal inventory (48+17), keep `TerminalCaps` unchanged, no private fields on all-`pub` structs, `v0.11.0` | Header, §0 `TJ-D1`, §1, §2 `T1`/`T3` |
| **FJ-02** | Exclude `source_path` and all `*_line` from `PartialEq` (incl. `CtsReport`/`PathSkew`) | Header, §2 `T1` #1 |
| **FJ-03** | SPEF `has_res` bitset permuted in `sort_worst_first`, real `*RES` only (incl. `0 Ω`), `load_spef` both paths, `lookup_index` | §2 `T1` #2, `T2B` #2 |
| **FJ-04** | Keep SAIF `T0+T1+TX` denominator (omit if `T0` absent); `report_power` full-component sum only (`u_c/U1` `4→3`), stack preserved, fix `max 0 toggles` | §2 `T1` #4, `T2B` #2, §5 |
| **FJ-05** | Group two-word headers (`Delta Delay`/`Arrival Time`), 3-line/OpenSTA wrap, `<-`/`H`/`(opt)`, unknown slack label, `sdf.rs` `COND` opening-paren line | §2 `T1` #3–#4 |
| **FJ-06** | Normalize units to `ns` once in parser; `sdc.rs` `set_units -time` (`7→6`); update `overlay.rs` SVG formatting | §2 `T1` #3–#4, `T2A` #2, `T2B` #2 |
| **FJ-07** | Per-token `q_i` (`ns`) & `Σ(q_i/2)` tolerance across both sides; `--tol >= 0`; launch+data continuous; `-0.00` safe; `--include-clock` math-invariant | §2 `T1` #3, `T2A` #1 |
| **FJ-08** | Shared row-kind resolution; `is_net` first; same-instance cell arc; DEF `PINS` alias timing-only + `alu_sky130` conflict; break flightlines on missing | §2 `T2A` #2 |
| **FJ-09** | Unified `n` table (confirmed errors vs informational projection; `n=0` on clean public fixtures; `VIOLATED` not error); fix `tests/tui_sta.rs` Min sign | §0 `TJ-D4`, §2 `T2A` #3, `T2B` #4 |
| **FJ-10** | Optional `paths` in `VerifyArgs` (don't flatten `LoadConfig`), `ExitCode` 0/1/2, JSON stdout, `--ref` pre-filter pairing + bounded LCS in `T2A`, `export` stderr | §2 `T2A` #4 |
| **FJ-11** | Empty string = unset; Windows unset `TERM` vs `dumb`; exclusions before allowlist (block `SSH+kitty`); `Option<SurfaceArg>` CLI → env → Auto; inject env at entrypoints | §2 `T3` #1 |
| **FJ-12** | `probe()` Drop guard only disables if it enabled; shared `remote` in `gfx.rs`; matched 3-code Unix mouse disable; `restore_terminal` only disables enabled; `U+10EEEE` `contains` | §2 `T3` #2–#3 |
| **FJ-13** | `open_buf_maybe_gz`; highlight first visible `Stages` row in Inspector focus + `Enter` async 1-in-flight preview; lab `include_str!` vs `None`; escape ctrl chars; basename | §2 `T2B` #3 |
| **FJ-14** | Permute `audit` once with `path_order`; unify Lab 3/6 parse; separate Compare right summary; clear stale hidden-pane caches; `>50,000` scene-free summary | §2 `T2B` #4 |
| **FJ-15** | 80×24 Lab 3 Split HUD height guard (no 2-line card text); `P&R HUD [MODEL]` + hidden-HUD badge; `tui_sandbox.rs` verification | §2 `T2B` #1 |
| **RJ-01–06** | Defer `ActivitySpans`, `interconnect_lines`, `CellLibrary.sources/file_idx`, cross-section width footnote, `--ascii` (`TJ-D5=B`), `SILILAND_NO_SYNC`, `300 ms`; `Cell max ({corner})`; keep `has_lef_size`/`Bounds` | Header, §0, §2, §5 |
