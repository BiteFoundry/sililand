# sililand

**Silicon + Land** — a terminal EDA schematic, built-in mini P&R, and physical IC layout (`GDSII` / `OASIS` / `DEF` / `LEF`) viewer in pure Rust by default (`unsafe_code = "forbid"` in `sililand`; gzip input/output and OASIS `C-BLOCK` DEFLATE use `flate2`'s pure-Rust `zlib-rs` backend — no C toolchain or `build.rs` in the default build; prebuilt static Linux `musl` release binaries enable the opt-in `mimalloc` C allocator feature, tunable via `MIMALLOC_ALLOW_THP=0` for minimal RSS).

Inspired by [`piLeoni/drawland`](https://github.com/piLeoni/drawland), `sililand` renders schematics, gate netlists, live place-and-route runs, and 100k+ polygon physical layouts through one layered 2D `Scene` pipeline onto Box-Drawing, Braille, Half-Block, Kitty/Sixel terminal graphics, layered/plotter and metal-stack cross-section SVG, and DEF 5.8, and writes simulated waveforms back out as VCD.

## Features

- **Zero-Setup Built-In ASIC Learning Studio (`sililand lab`)**: Ten curated lessons embedded purely in memory with zero temporary files or external `fixtures/` directory (`rtl-sim`, `compare`, `sta`, `rc`, `tapeout`, `full`, `sandbox`, `xsec`, `rv32i`, `pnr`) — launch immediately after `npm install -g sililand` or `cargo install`, switch lessons live inside the TUI with `M` (`Modal::LabPicker`, keys `1`–`9` and `0` for Lesson 10), save the sandbox waveform as VCD and the cut line as SVG with `e`, follow the compact Inspector **Lab Guide** card with checkable `[ ]`/`[✓]` missions that tick off as you actually perform them, run any action by name from the `:` / `Ctrl+P` command palette, and see active-feature keys in a dynamic context footer (wrapping cleanly to 2 lines in Lab mode when multiple overlays coexist).
- **Pure-Rust Verilog / SystemVerilog & Synopsys Gate-Level Schematic Viewer**: Multi-file & directory parsing (`sv-parser`, `-I` includes, `-D` defines, `.vg` gate-level netlists), streaming Liberty (`.lib`) parser (`--lib`, repeatable) with truth-table `GateKind` classification (`INV`/`NAND`/`NOR`/`XOR`/`MUX`/`HA`/`FA`/`DFF`/`LATCH`), PG pin hiding & live `P` / `--show-pg` toggle, learning Inspector (`Area`, `Function`, `Seq`, `Cell Area`, `Load Cap`, `[CLK]`/`[PG]`/`Cap`), interactive combinational **Fanin / Fanout Logic Cone** tracing (`B` / `F`, stopping cleanly at sequential `[FF]` boundaries without bridging power/clock rails), Sugiyama hierarchical placement, orthogonal channel routing, drill-down hierarchy, `/` search, `z`/`Z` camera history, `--watch` live reload, and optional `--yosys` / Yosys JSON gate symbols.
- **Multi-Surface Terminal Rendering & Streaming SVG Export**: `Box`, `Braille` (2×4 + minimap), `HalfBlock` (1×2 dual RGB alpha blending), `Kitty` / `Sixel` (`tiny-skia` + `ratatui-image` with modal cache reuse, interactive low-latency local transmission, and graphics lifecycle cleanup), smooth 60 fps frame-rate-independent camera transitions (log-space cursor-anchored wheel/key zoom, 1:1 mouse drag, zoom LOD hysteresis), zoom-adaptive schematic strokes and physical outline attenuation with thin-wire preservation, smart 2D collision-avoiding label placement (`Overlay > Selected > Title > Port > Detail`, box-inner `…` clipping, cell-confined dark pixel readability backdrops, and interactive `T` toggle between `Auto` / `All` / `Off`), and deterministic streaming SVG (`--theme dark | light | plotter` with hatching and hidden-line removal), gzip-compressed when `-o` ends in `.gz`.
- **Pure-Rust Streaming VCD Waveform Viewer & Live Schematic Signal Overlay**: Zero-dependency IEEE 1364-2005 VCD reader (`--vcd` on schematic, Compare Split, Layout Split with `--rtl`, and `export --vcd-time <RAW_TICK>`), compact 24 B inline 4-state `LogicVal` (`0`/`1`/`X`/`Z` + arbitrary-width `Wide`), hierarchy/testbench-wrapper scope matcher (`alu_sim.vcd`), bottom docked Unicode waveform panel (`W` toggle, `,`/`;` global step, `Focus::Waveform` `h`/`l`/`j`/`k`/`+`/`-`/`Space`/`f`/`r`, independent 250 ms playback), live 5-color wire/port overlays with whole-or-hidden value badges, Compare dual-link isolation, live pin bit-slice values in the Inspector, and a streaming VCD writer (`e` in Sandbox focus or `:` → `Save Waveform as VCD`) whose dumps the reader reads back value for value, flattened bits such as `\u_rf/regs[0][0]` kept as escaped names.
- **Dual-Domain Static Timing Analysis (STA) Learning Overlays**: Pure-Rust parsers for PrimeTime/DC/ICC2 `report_timing` and OpenSTA `report_checks -format full` (`--timing`), static SDC 6-command constraints (`--sdc`), and IEEE 1497 SDF `DELAY/ABSOLUTE` cell/interconnect delays (`--sdf`). Projects critical paths (Setup/Hold slack, `★ max Incr` stage, directional arrows, SDF ns annotations) and SDC clock domains onto both Schematic and Physical Layout (`DEF`/`LEF`) views without intercepting underlying cell/wire selection (`t`, `{`/`}`, `x`, and `p` for a filterable timing path list).
- **Scoped Export, PNG & Headless Query (`v0.12.0`)**: `export --fit a4|a3|letter[:portrait|:landscape]|WxHmm|WxHpx` page sizing, direct PNG output (`-o *.png`, `--dpi` for mm pages, 4096 px long side by default), `--scope all|path|cone|selection` with `--path N` / `--select REF` and cone filters (`--cone-dir in|out|both`, `--max-depth`, `--exclude-clock`/`--exclude-scan`/`--exclude-reset`, `--through-flops`), `--lef` and `--infer-pins` pin directions for netlist cells no Liberty describes, `/` search by wildcard (`*`/`?`), `/regex/` or a pasted PrimeTime hierarchical pin path (`u_rf/U_REG_0/Q`), and `sililand query` (`--cone`, `--search`, `--stats`, `--info`; `--format text|json`; exits 1 when the `--cone`/`--info` object is not there, 2 on a usage or read error).
- **Path-Centric Sub-Schematics & SPICE Cut-Boundary View (Phase L, unreleased — after `v0.12.0`)**: `export --scope path|cone|selection|spice` lays the subset out on its own as a compact left-to-right sub-schematic, also in modules over the 50,000-node schematic limit (up to 3 one-hop side loads per path net plus a `+N more` stub; `--no-side-loads` drops them, `--keep-coords` cuts the subset out of the whole module's layout instead); modules too large to draw open as clickable block/prefix cluster summary cards (`Enter` drills in, `:Toggle Cluster Summary View` on any module); `i` isolates the active timing path, logic cone or SPICE deck (`i` / `Esc` returns, 7 palette focus commands); and the clean-room `crates/sililand-spice` reads SPICE3/HSPICE path decks (`.SUBCKT`, `X`/`R`/`C`/`V`/`I`, `.PARAM`, `+` continuations, `.sp.gz`; `.INCLUDE`/`.LIB` listed, never opened) to show which nets a deck cuts out of the netlist (`[CUT]`: excluded drivers, loads and ports, with the Liberty pin capacitance left out) and how its capacitance compares with SPEF (`ΔC`: `missing_cap` / `under_extracted` / `over_extracted` / `ok` within a relative `0.15`, which `query --cap-tol` changes) — through `--spice` in the schematic and `layout --rtl` viewers, `export --spice [--scope spice]`, and `query --spice-cut`.
- **Routing Congestion, Activity / Power & CTS Clock Skew Overlays**: GCell metal-density congestion map on any physical layout (`C`, max % and hotspots in the Inspector), switching activity and power from a PrimeTime PX `report_power` (`--power`), a backward SAIF (`--saif`) or the loaded VCD / live sandbox window (`A` cycles `Power` → `SAIF` → `VCD` → `OFF` over what is loaded) on schematics, Compare and layouts, and CTS clock latencies / launch-capture skew read from the same `--timing` report (PrimeTime `report_timing -path_type full_clock_expanded` or OpenSTA `report_checks -format full_clock_expanded`; `Y`). All three are independent of `--sdc`/STA, sit above the other overlays, and follow every zoom, reload and `e` export.
- **Zero-Dependency Mini P&R Studio & DEF 5.8 Bridge**: Built-in virtual standard-cell mapper, floorplanner, Force-Directed + Row Legalization + Simulated Annealing placer, and 3-layer A* maze router with live TUI playback (`Space`/`.`/`[`/`]`/`r`/`t`), HPWL sparkline HUD, DEF 5.8 export (`-o *.def`), and direct indexed `PhysicalLayout` conversion (`pnr::to_physical_layout`).
- **High-Speed Physical Layout Viewer (`GDSII` / `OASIS` / `DEF` / `LEF` / Synopsys `.tf` & `.map` / StarRC `SPEF` / ASCII `DRC`)**: Pure-Rust streaming GDSII (`.gds`, `.gds2`, `.gdsii`), SEMI P39 OASIS (`.oas`, `.oasis` with `C-BLOCK` raw DEFLATE, lazy `ArrayGrid` repetitions, `TRAPEZOID`/`CTRAPEZOID` 0–25), and streaming DEF 5.8 (`BufRead` scanner, `VIAS`/`VIARULE`, `BLOCKAGES`, `ROW`/LEF `SITE`, `SPECIALNETS` stripes/extensions, all 8 orientations) readers; lazy hierarchical `SREF`/`AREF` traversal with compact 28 B `FlatBvh` spatial index and LOD; **Optical Iridescent Silicon Die View** (`DieMap` fixed-resolution density/diffraction map with automatic cross-fade on zoomed-out top chips and `D` toggle between `Auto` and `CAD`); built-in PDK presets (`sky130`, `sg13g2`, `generic`), custom `--layer-map` (`.toml`, Synopsys `.tf`, Milkyway `.map`), streaming StarRC SPEF (`--spef`) RC heatmap (`w`) and Inspector readout (`Cap`, `ΣR`, `0.5ΣR·C`, Top-3 hot nets), ASCII DRC violation overlay (`--drc`, Calibre RVE-compatible ASCII subset with `CN` cell transforms + learning rule-box text; `V` toggle & `(`/`)` jump with Inspector μm coordinates), layer opacity (`o`/`O`), cell depth limit (`<`/`>`), μm distance ruler (`d`), isotropic `--layers` SVG export, and metal-stack cross-section SVG under any cut line (`X` then `e` in the viewer, `export --cross-section X0,Y0,X1,Y1` on the command line).
- **Unified Split View & Bidirectional Cross-Probing**: Side-by-side `Schematic | Layout`, `Schematic | P&R`, and **RTL ↔ Synthesized Gate-Level Compare** (`--compare <GATE>` with `--lib`) views (`v`) with shared selection, 1→N gold multi-cell gate highlights, per-block gate/area breakdown in Inspector, bus/hierarchy matching, layout cell/net search (`/`), and off-screen opposite-pane centering (`c`).
- **Background LibreLane, OpenROAD & Synopsys Tcl Flow Runner**: Streams `Floorplan → Place → CTS → Route → GDS` stage snapshots (`.def`, `.gds`/`.gds2`/`.gdsii`, `.oas`/`.oasis`) into the TUI live (`sililand flow --tool auto|librelane|openroad|fc_shell|icc2_shell|dc_shell`, including Verilog directory inputs) with `[`/`]` stage stepping, bounded stage memory with async reload, and clean process-group / Windows job-tree teardown on exit.

## Previews

### Real SVG Exports (generated by `sililand export`)

| RV32I `cpu_core` Schematic (Dark) | Yosys Gate Netlist (Plotter) |
|---|---|
| ![RV32I Schematic](docs/assets/rv32i_schematic.svg) | ![ALU Plotter SVG](docs/assets/alu_plotter.svg) |

| Built-in Mini P&R (`alu_top`, 12/12 routed) | SKY130 Physical DEF/LEF (`alu_top`) |
|---|---|
| ![ALU Mini P&R](docs/assets/alu_pnr.svg) | ![SKY130 Physical Layout](docs/assets/alu_sky130_layout.svg) |

### Generated Showcase (`cargo test --release --test doc_assets -- --ignored`)

Regenerated by the ignored tests of `tests/doc_assets.rs`: `alu_power_sta.svg` runs `sililand export` itself, the cross-section and die PNG come from the library (`export_cross_section_svg`, `rasterize_scene`), and the three TUI frames are headless `120×34` renders converted cell by cell to SVG.

| Metal-Stack Cross-Section (Lab 8 cut line, DRC marker) | Power + CTS Timing Overlays (`export --power --timing --sdc`) |
|---|---|
| ![ALU Cross-Section](docs/assets/alu_xsec.svg) | ![ALU Power and STA](docs/assets/alu_power_sta.svg) |

| Optical Die View (`DieMap`, `800×480` PNG) | TUI: Live Gate-Level Sandbox (Lab 7, ADDI + one clock) |
|---|---|
| ![ALU Optical Die](docs/assets/alu_die_optical.png) | ![TUI Sandbox](docs/assets/tui_sandbox.svg) |

| TUI: Command Palette (Lab 6, `:`) | TUI: Congestion + Power + CTS Skew (`C`, `A`, `Y`) |
|---|---|
| ![TUI Command Palette](docs/assets/tui_palette.svg) | ![TUI Analysis Overlays](docs/assets/tui_analysis.svg) |

### Terminal TUI Capture (`sililand fixtures/verilog/02_alu_hier.v --surface box`)

```text
 sililand ─ [Schematic] alu_top ─ Zoom: 36% ─ Surface: Box
┌ Hierarchy ───────────────┐┌ alu_top ───────────────────────────────────────────────────────────────┐┌ Inspector ───────────────────────┐
│▾ alu_top ◀               ││                                                                        ││Module alu_top                    │
│  • u_dec                 ││                                                                        ││Source    02_alu_hier.v:47        │
│  • u_rf                  ││                                                                        ││Ports     2 in / 2 out / 0 inout  │
│  • u_alu                 ││        ┌───────────╦╤════════════╗                                     ││Instances 3                       │
│                          ││   ┌──┐ │  ╔══════╗ ║│  ╔══════╗  ║                                     │└──────────────────────────────────┘
│                          ││   ▷──┘─┘╔═▶u_dec…══╣└──▶u_rf …═══╬╗ ╔═════════╗ ┌─────────┐  ╔▶┌───▶   │┌ Minimap ─────────────────────────┐
│                          ││         ║ ║      ══╬╤╦─▶      ║  ╠╬▶═u_alu…───╢ │result_o…═══╝         ││⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒│
└──────────────────────────┘│   ┌──┐  ║ ║      ══╩╪╬═▶      ║  ╚╩▶═      ║  ╠═▶─────────┘            ││         ⣀⣀⣀⣀⣀⣀⣀                  │
┌ Layers ──────────────────┐│   ▷──┘══╝ ╚══════───┘╚═▶      ║     ╚══════╝  ║              ┌▶┌───▶   ││⣀⡀⢰⠒⡶⠶⠶⢶⠒⡇ ⡤⠤⠤⡄⢸                  │
│[1]■ Blocks               ││                    ╔═══▶══════╝               ║              │         ││⠓⠋⠉⡖⡇  ⢸⣛⣷⠶⡇  ⡟⠻⣷⢼⠉⠉⠉⣗⣲⡀⡖⠒⠒⠒⠒⣆⣰⠚⠛⠛│
│[2]■ Buses                ││                    ╚══════════════════════════╩──────────────┘         ││⠶⠦⠤⠇⣇⣀⣀⣸⠭⠟⠿⡇  ⡇ ⠙⠻⠤⠤⠤⠇⢸⡏⠉⠉⠉⠉⠉⠁⢠⢤⣤⣤│
│[3]■ Wires                ││                                                                        ││         ⠯⠭⠷⠶⠶⠧⠤⠤⠤⠤⠤⠤⠤⠼⡇      ⢸   │
│[4]■ Ports                ││                                                                        ││                       ⠉⠉⠉⠉⠉⠉⠉⠉   │
│[5]■ Labels               ││                                                                        ││⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤│
└──────────────────────────┘└────────────────────────────────────────────────────────────────────────┘└──────────────────────────────────┘
hjkl:Pan  +/-:Zoom  f:Fit  Enter:Dive  u:Up  /:Search  n:Next  1-9:Layers  v:P&R  g:Surface  m:Minimap  e:SVG  ?:Help  q:Quit
```

## Installation

### Via npm (prebuilt native binaries for Windows, macOS, and Linux)

```bash
npm install -g sililand
# or run without installing globally:
npx sililand --version
```

### From source (Rust 1.85+, Edition 2024)

```bash
# Install from source
cargo install --path .

# Build a static zero-dependency Linux x86_64 binary (musl)
rustup target add x86_64-unknown-linux-musl
cargo build --release --target x86_64-unknown-linux-musl
```

## Quickstart

### Zero-Setup Built-In Learning Studio (`sililand lab`)

Run immediately after `npm install -g sililand` or `cargo install` from **any working directory** — no git clone, external `fixtures/`, or temporary files required:

```bash
sililand lab         # Open Lesson 1 with the interactive 10-lesson picker (M inside TUI to switch anytime; 1-9, 0 = Lesson 10)
sililand lab --list  # List all 10 built-in lessons (rtl-sim, compare, sta, rc, tapeout, full, sandbox, xsec, rv32i, pnr)
sililand lab 1       # Jump straight to Lesson 1: RTL Schematic & Live VCD
sililand lab full    # Jump straight to Lesson 6: Full-Stack ASIC Overlays (DEF + RTL + STA + RC + DRC + VCD)
sililand lab sandbox # Lesson 7: drive inputs and step the clock of a live 4-state gate-level sandbox (S; e saves alu_top.vcd)
sililand lab xsec    # Lesson 8: slide a cutline through the M1-Via-M2-Via2-M3 metal stack (X) with SPEF RC (e saves alu_top.xsec.svg)
sililand lab rv32i   # Lesson 9: drill through the 4-level RV32I mini CPU RTL hierarchy and its logic cones
sililand lab pnr     # Lesson 10: watch the built-in mini P&R place (SA) and route (A*) alu_top live
```

> **Note**: Lesson 6 (`full`) opens a pre-loaded full-stack Split view with embedded DEF/RTL/STA/SPEF/DRC/VCD overlays for instant exploration; to run an external EDA tool (`librelane`, `openroad`, `fc_shell`, `icc2_shell`, `dc_shell`) live in the background, use `sililand flow` below.

### STA Algorithm Playground (`sililand play`)

Separate from the `lab` lessons: step through a built-in `[MODEL]` timing scenario (ps / fF / Ω) one trace event at a time, rewind, ask why each number is what it is, and edit its inputs — no files needed:

```bash
sililand play --list      # List the built-in scenarios (merge, prop-dag, nldm)
sililand play merge       # GBA vs PBA at one merge pin: GBA's 160 ps pairs A's arrival with B's slew, a path no real input takes (default scenario)
sililand play prop-dag    # Kahn order: arrival forward, required backward; setup picks S→C→D, hold picks S→A→B→D
sililand play nldm        # NLDM bilinear lookup on a 3×4 table, one stage or two chained against a fixed 50 ps arc
```

Keys: `n`/`p` step, `r` rewind, `R` reset inputs, `m` cycle modes (GBA / PBA all / PBA worst-arrival; setup / hold; single / delay-only / chained), `w` Why? (jump to the operand's step), `1`/`2` arrival/slew source, `y` Why not?, `e` edit the scenario's inputs (`R(D)` also takes `off`; `Del` restores the default), `[`/`]` Candidates / Compare / Trace / A↔B Diff, `c` Compare, `Tab` focus, `q` quit.

Compare two runs: `a` pins the active run as A, then change an input or the mode; `b` opens the A↔B Diff (facts in causal order) and `d` jumps to B's step of the First Divergence. `g` then `1`–`4` runs to the next merge, first violation, selected pin's next update, or next A/B divergence after the cursor. `P` hides the latest step's result as `???` until you predict it and press `P` again.

### Working with Local Files & Bundled `fixtures/`

All commands below work directly with the repository's `fixtures/` directory:

```bash
# 1. Verilog / SystemVerilog schematic viewer (pure Rust, no external tools)
sililand fixtures/verilog/04_rv32i_mini/
sililand schematic fixtures/verilog/03_uart_multi/ -I fixtures/verilog/03_uart_multi/inc -D BAUD_DIV=16 --watch

# 2. Yosys JSON, Synopsys gate-level netlist (`--lib` / STA), RTL vs. Gate-Level Compare (`--compare`), or VCD live waveforms (`--vcd`)
sililand fixtures/yosys/01_alu_gates.json --surface braille
sililand fixtures/verilog/02_alu_hier.v --vcd fixtures/synopsys/alu_sim.vcd
sililand fixtures/verilog/02_alu_hier.v --compare fixtures/synopsys/alu_syn.vg --lib fixtures/synopsys/mini_stdcell.lib --vcd fixtures/synopsys/alu_sim.vcd
sililand export fixtures/verilog/02_alu_hier.v --vcd fixtures/synopsys/alu_sim.vcd --vcd-time 130 -o alu_t130.svg
sililand fixtures/synopsys/alu_syn.vg --lib fixtures/synopsys/mini_stdcell.lib \
  --timing fixtures/synopsys/alu_timing.rpt --sdc fixtures/synopsys/alu.sdc --sdf fixtures/synopsys/alu.sdf
sililand export fixtures/synopsys/alu_syn.vg --lib fixtures/synopsys/mini_stdcell.lib \
  --timing fixtures/synopsys/alu_timing.rpt --sdc fixtures/synopsys/alu.sdc -o alu_sta.svg

# 3. Built-in mini P&R with live placement & 3-layer A* routing animation
sililand pnr fixtures/verilog/02_alu_hier.v --animate --seed 42

# 4. Physical GDSII (.gds / .gds2 / .gdsii), OASIS (.oas / .oasis) or DEF+LEF layout viewer
sililand fixtures/layout/sample_chip.gds
sililand fixtures/synopsys/alu_top.oas
sililand layout fixtures/layout/alu_sky130.def \
  --lef fixtures/layout/alu_sky130.lef \
  --pdk sky130 \
  --layer-map custom_layers.toml

# 5. Unified Split View (Schematic | Physical Layout) with Synopsys `.tf` PDK & StarRC SPEF RC heatmap
sililand layout fixtures/synopsys/alu_icc2.def \
  --lef fixtures/layout/alu_sky130.lef \
  --layer-map fixtures/synopsys/mini_pdk.tf \
  --rtl fixtures/verilog/02_alu_hier.v --rtl-top alu_top \
  --spef fixtures/synopsys/alu.spef

# 6. Layered SVG, Plotter SVG, and Mini P&R DEF 5.8 export
sililand export fixtures/verilog/04_rv32i_mini --top cpu_core -o rv32i.svg
sililand export fixtures/yosys/01_alu_gates.json --theme plotter -o alu_plotter.svg
sililand export fixtures/verilog/02_alu_hier.v --mode pnr -o alu_pnr.svg
sililand export fixtures/verilog/02_alu_hier.v --mode pnr -o alu_pnr.def
sililand export fixtures/layout/sample_chip.gds --layers met1,via -o chip_m1.svg
sililand export fixtures/synopsys/alu_top.oas --layer-map fixtures/synopsys/mini_pdk.map \
  --drc fixtures/synopsys/alu_drc.rve -o alu_tapeout_drc.svg

# 7. Metal-stack cross-section SVG under a cut line in chip µm (negatives allowed; --layers / --drc / --theme apply)
sililand export fixtures/synopsys/alu_icc2.def --lef fixtures/layout/alu_sky130.lef \
  --layer-map fixtures/synopsys/mini_pdk.tf --drc fixtures/synopsys/alu_drc.rve \
  --cross-section 56,14.125,32,40.375 -o alu_xsec.svg
sililand export fixtures/layout/sample_chip.gds --layers met1,via --theme plotter \
  --cross-section=-2,5,60,5 -o chip_xsec.svg.gz

# 8. Activity / power (A), CTS skew (Y) and routing congestion (C); gzip-compressed inputs read as-is
sililand fixtures/synopsys/alu_syn.vg --lib fixtures/synopsys/mini_stdcell.lib \
  --power fixtures/synopsys/alu_power.rpt --saif fixtures/synopsys/alu.saif \
  --timing fixtures/synopsys/alu_cts_timing.rpt --vcd fixtures/synopsys/alu_sim.vcd
sililand layout fixtures/synopsys/alu_icc2.def --lef fixtures/layout/alu_sky130.lef \
  --layer-map fixtures/synopsys/mini_pdk.tf --power fixtures/synopsys/alu_power.rpt
sililand export fixtures/synopsys/alu_syn.vg --lib fixtures/synopsys/mini_stdcell.lib \
  --saif fixtures/synopsys/alu.saif --power fixtures/synopsys/alu_power.rpt -o alu_power.svg

# 9. Check a timing report: its sums and slacks, its names in a netlist, and (--ref) its rows against another report; exits 1 on a mismatch
sililand verify --timing fixtures/synopsys/alu_timing.rpt fixtures/synopsys/alu_syn.vg --lib fixtures/synopsys/mini_stdcell.lib

# 10. Page fit, PNG and a scoped export: report path 2, or the fan-in cone of a register (v0.12.0)
sililand export fixtures/synopsys/alu_syn.vg --lib fixtures/synopsys/mini_stdcell.lib \
  --timing fixtures/synopsys/alu_timing.rpt --scope path --path 2 --fit a4 -o alu_path2.svg
sililand export fixtures/synopsys/alu_syn.vg --lib fixtures/synopsys/mini_stdcell.lib \
  --scope cone --select u_rf/U_REG_0 --cone-dir in --max-depth 3 --fit a4:landscape --dpi 300 -o alu_cone.png
# Pin directions of a netlist without Liberty: from LEF, else guessed from pin and cell names
sililand export fixtures/synopsys/alu_syn.vg --lef fixtures/layout/alu_sky130.lef --infer-pins -o alu_pins.svg

# 11. Headless answers without the viewer: a logic cone, Search's matches, counts, one object (v0.12.0)
sililand query fixtures/synopsys/alu_syn.vg --lib fixtures/synopsys/mini_stdcell.lib --cone u_rf/U_REG_0 --cone-dir in --format json
sililand query fixtures/synopsys/alu_syn.vg --lib fixtures/synopsys/mini_stdcell.lib --search 'u_alu/*' --limit 5
sililand query fixtures/synopsys/alu_syn.vg --lib fixtures/synopsys/mini_stdcell.lib --stats
sililand query fixtures/synopsys/alu_syn.vg --lib fixtures/synopsys/mini_stdcell.lib --info u_alu/u_add/0
```

Options that do not apply to the chosen input or output (such as `-I`/`-D`/`--yosys`/`--watch`/`--lib`/`--show-pg`/`--vcd`/`--spice` on a GDSII/DEF/OASIS file, `--lef` on a GDSII/OASIS file (only a DEF reads LEF), the RTL options, `--vcd` and `--spice` on `layout` without `--rtl`, `--layers`/`--layer-map`/`--drc` on RTL/Yosys JSON export, `-o *.oas`/`-o *.oasis` overwrite attempts, `--lef`/`--timing`/`--sdc`/`--sdf`/`--spef`/`--saif`/`--power`/`--vcd`/`--spice`/`--show-pg`/`--infer-pins`/`--scope` on `export --mode pnr`, `--cross-section` on RTL/Yosys JSON input or with `--timing`/`--sdc`/`--sdf`/`--saif`/`--power`/`--spef`, a cut line that is not four finite numbers or whose two points coincide, `--scope path`/`--path` without `--timing`, `--scope cone|selection` without `--select`, `--scope spice` without `--spice`, `--keep-coords` with `--scope all`, `--no-side-loads` without `--scope path|spice`, `--dpi` without `-o *.png`, or `-o *.def` without `--mode pnr`) are rejected upfront before reading inputs or modifying any output file. `--lef` is read on RTL/Yosys JSON export, as in the viewer, for the leaf-cell pin directions of a netlist; only `--mode pnr` refuses it. `--watch` watches the folders of the RTL sources and `-I` directories and reloads the design (with `--compare` and `--lib`) when a file there changes, binding the analysis already loaded to the new design; `--timing`/`--sdc`/`--sdf`/`--spef`/`--spice`/`--vcd`/`--saif`/`--power`/`--drc` files are read once, so reopen `sililand` to load changed ones.

`--path N` (in `export` and `query --spice-cut`, as in `verify`) is the path's 1-based number in the order the `--timing` report lists it, the worst slack by default. The viewer ranks the same paths worst slack first: `{`/`}` step through them in that order, and the `p` path list shows each path's rank beside its report `#`.

`--saif` and `--power` apply to the schematic, Compare and layout viewers and to `export`; when both are given, `export` draws `--power` (the viewer cycles them with `A`). Every input also reads gzip-compressed files by their inner extension (`.v.gz`, `.vg.gz`, `.json.gz` as Yosys JSON without `--yosys`, `.def.gz`, `.gds.gz`, `.vcd.gz`, `.rpt.gz`, `.saif.gz`, …); `--compare` still takes a single Yosys JSON file. `export` output is gzip-compressed (one gzip member, read back by every input above) when `-o` ends in `.gz`: `-o out.svg.gz` for any SVG, `--mode pnr -o out.def.gz` for the P&R DEF, and `--cross-section ... -o out.svg.gz`. Viewer inputs of 4 MiB or more in total load behind a spinner card showing the bytes read so far against an estimate of what loading reads (`3.0 / 6.0 MiB (50%)` and a bar); because files can be re-opened and directories or includes add to it, the estimate can reach 100% while parsing and indexing go on, with the elapsed time and spinner still moving (`Esc` / `q` / `Ctrl+C` cancels).

In the viewer, the Inspector shows the same check for the active timing path (`PT Parity`, `[PT !n]` in the top bar when it finds `n` errors), marks each stage `✓` exact / `~` projected / `?` unmatched / `✗` error, and gives the report line of every value; `Enter` on the Inspector shows a stage's raw report lines. Lessons, the sandbox and the mini P&R are labelled `[DEMO]`, `[SIM: …]` and `[MODEL]`. `SILILAND_SURFACE=braille` (or `box`, `halfblock`, …) sets the default `--surface` for every command.

### Path & SPICE Cut-Boundary Debugging (Phase L, unreleased)

Not in a release yet (the version stays `0.12.0`): scoped exports lay their subset out on its own, and a SPICE path deck is checked against the netlist it was cut from and against its SPEF. `fixtures/synopsys/alu_path.sp` is a synthetic deck cut out of `alu_syn.vg` around report path 2:

```bash
# What the deck cuts out of alu_top, its capacitance against SPEF, and how much of report path 2 it holds
sililand query fixtures/synopsys/alu_syn.vg --lib fixtures/synopsys/mini_stdcell.lib \
  --spice-cut fixtures/synopsys/alu_path.sp --spef fixtures/synopsys/alu.spef \
  --timing fixtures/synopsys/alu_timing.rpt --path 2

# The deck's cells and their neighbours on its cut nets, with the [CUT] and ΔC badges, as their own sub-schematic
sililand export fixtures/synopsys/alu_syn.vg --lib fixtures/synopsys/mini_stdcell.lib \
  --spice fixtures/synopsys/alu_path.sp --spef fixtures/synopsys/alu.spef --scope spice -o alu_spice.svg

# The same in the viewer (i isolates the deck; :Toggle SPICE Cut Context adds its neighbours), alone or beside the DEF
sililand fixtures/synopsys/alu_syn.vg --lib fixtures/synopsys/mini_stdcell.lib \
  --spice fixtures/synopsys/alu_path.sp --spef fixtures/synopsys/alu.spef --timing fixtures/synopsys/alu_timing.rpt
sililand layout fixtures/synopsys/alu_icc2.def --lef fixtures/layout/alu_sky130.lef \
  --layer-map fixtures/synopsys/mini_pdk.tf --rtl fixtures/synopsys/alu_syn.vg \
  --lib fixtures/synopsys/mini_stdcell.lib --spice fixtures/synopsys/alu_path.sp --spef fixtures/synopsys/alu.spef

# Compact scopes: the worst path without its side loads, or one net's cells cut from the whole module's layout
sililand export fixtures/synopsys/alu_syn.vg --lib fixtures/synopsys/mini_stdcell.lib \
  --timing fixtures/synopsys/alu_timing.rpt --scope path --no-side-loads -o alu_worst.svg
sililand export fixtures/synopsys/alu_syn.vg --lib fixtures/synopsys/mini_stdcell.lib \
  --scope selection --select 'op_a[0]' --keep-coords -o alu_op_a.svg
```

The query names the deck's 5 cells and the 11 nets it cuts, each with the drivers, loads and ports it leaves out and their Liberty pin capacitance (`op_a[0] (missing pin cap 4.8 fF)`: the inputs of `u_alu/U0`, `u_alu/U2` and `u_alu/U3`), then 6 capacitance rows against the SPEF (`op_a[0] spef 26 fF, deck 18 fF, delta 8 fF: under_extracted`; `--cap-tol` sets the relative difference still called `ok`, `0.15` by default and in the viewer and `export`) and the path's coverage (`cells 3 of 4 in the deck`, `missing u_dec/U0`); `--format json` gives the same as one document. Pass the `--lib` the netlist was synthesized with: without it the cells have no pin directions or capacitance, and only the port the deck cuts shows. The `.INCLUDE`/`.LIB` files a deck names are listed with their line and never opened. In the viewer the Inspector shows the same cut, each row with its `alu_path.sp:` and `alu.spef:` line, and `e` saves a deck focus as `<module>_spice.svg`.

### ASIC Learning Lab (`fixtures/synopsys/`)

`fixtures/synopsys/` bundles a complete 12-file educational ASIC flow around `alu_top` (sharing `fixtures/layout/alu_sky130.lef`) so learners can trace **Synthesis → STA → Parasitic RC → P&R → OASIS Tapeout → DRC** side by side with zero external tools:

| Stage | Bundled Files |
|---|---|
| Synthesis & Liberty (S1) | `mini_stdcell.lib`, `alu_syn.vg` |
| Timing & Constraints (S2) | `alu.sdc`, `alu_timing.rpt`, `alu.sdf` |
| Physical PDK, DEF & RC (S3) | `mini_pdk.tf`, `mini_pdk.map`, `alu_icc2.def`, `alu.spef` (+ `fixtures/layout/alu_sky130.lef`) |
| Tapeout, DRC & Tcl Flow (S4) | `alu_top.oas`, `alu_drc.rve`, `fc_flow.tcl` |

```bash
# A. Full-stack Split View: gate netlist + Liberty PG + STA/SDC/SDF + SPEF RC + DEF/TF + DRC
sililand layout fixtures/synopsys/alu_icc2.def \
  --lef fixtures/layout/alu_sky130.lef \
  --layer-map fixtures/synopsys/mini_pdk.tf \
  --rtl fixtures/synopsys/alu_syn.vg \
  --lib fixtures/synopsys/mini_stdcell.lib --show-pg \
  --timing fixtures/synopsys/alu_timing.rpt \
  --sdc fixtures/synopsys/alu.sdc \
  --sdf fixtures/synopsys/alu.sdf \
  --spef fixtures/synopsys/alu.spef \
  --drc fixtures/synopsys/alu_drc.rve

# B. Tapeout OASIS + Milkyway `.map` + Calibre RVE ASCII DRC (interactive & SVG export)
sililand layout fixtures/synopsys/alu_top.oas \
  --layer-map fixtures/synopsys/mini_pdk.map \
  --drc fixtures/synopsys/alu_drc.rve
sililand export fixtures/synopsys/alu_top.oas \
  --layer-map fixtures/synopsys/mini_pdk.map \
  --drc fixtures/synopsys/alu_drc.rve -o alu_top_drc.svg
```

Inside the viewer, toggle PG pins (`P`), cycle STA critical paths (`t`, `{`/`}`), overlay SDC clocks (`x`), toggle SPEF RC heatmaps (`w`), and step through DRC violations (`V`, `(`/`)` — pressing `)` in Split view shifts focus to the physical pane, centers the violation while keeping zoom, and lets `z` undo or `e` export the physical SVG). `e` saves the focused view as `<module>.svg` (Waveform focus included) except in two docks: Sandbox focus (`S`) saves the waveform as `<module>.vcd` (Compare's Gate sandbox: `<module>.gate.vcd`), and the cross-section dock (`X`) saves the cut line as `<chip>.xsec.svg`; both take the next free name (`_1`, `_2`, …) rather than replace a file, and the `:` palette runs them as `save vcd` and `save xsec`.

### Background Flow Runner (`sililand flow`)

When `librelane`, `openroad`, or a licensed Synopsys Tcl shell (`fc_shell`, `icc2_shell`, `dc_shell`) is installed on `PATH`, `sililand flow` runs it in the background and streams completed stages (`Floorplan → Place → CTS → Route → GDS`) into the viewer:

```bash
# LibreLane from an existing config (unique run tag; never overwrites prior runs)
sililand flow config.json --lef cells.lef --rtl rtl/*.v --pdk sky130

# LibreLane directly from a Verilog file or directory (auto-opens Split View with cross-probing)
sililand flow fixtures/verilog/03_uart_multi -I fixtures/verilog/03_uart_multi/inc \
  --lef cells.lef -- --dockerized --pdk sky130B

# OpenROAD Tcl script (preserves caller working directory; passes $SILILAND_RUN_DIR)
sililand flow scripts/pnr.tcl --run-dir ./or_run --lef cells.lef --rtl rtl/*.v --rtl-top alu_top

# Synopsys Fusion Compiler / ICC2 / Design Compiler Tcl shell (requires licensed shell + NDM libs)
sililand flow --tool fc_shell fixtures/synopsys/fc_flow.tcl --layer-map fixtures/synopsys/mini_pdk.map
sililand flow --tool icc2_shell fixtures/synopsys/fc_flow.tcl -- -output_log_file alu.log
```

Notes:
- `--pdk` selects `sililand`'s display palette (`sky130` by default, `sg13g2`, `generic`). When explicitly passed to `sililand flow` for LibreLane, `--pdk sky130` also forwards `--pdk sky130A` and `--pdk sg13g2` forwards `--pdk ihp-sg13g2`; when omitted, LibreLane's PDK comes from the design config, trailing `-- <args>`, or environment. Use `--layer-map <file.toml|.tf|.map>` to override display colors and GDS/OASIS/DEF layer mappings.
- `--tool` accepts `auto` (`.tcl` → `openroad`, else `librelane`), `librelane`, `openroad`, `fc_shell` (aliases `fc-shell`, `synopsys`), `icc2_shell` (`icc2-shell`), and `dc_shell` (`dc-shell`). Synopsys shells run `[extra_args..., "-f", script]` with `$SILILAND_RUN_DIR`; LibreLane-only flags/container diagnostics never interfere with Synopsys extra args.
- `fixtures/synopsys/fc_flow.tcl` is an educational reference template illustrating `$::env(SILILAND_RUN_DIR)` and atomic `.tmp` → `file rename -force` publishing; running it live requires an installed, licensed Synopsys shell and site NDM cell libraries.
- `--rtl`, `-I`, `-D`, `--yosys`, and `--rtl-top` configure the Split view's RTL (in `flow`, Verilog inputs double as the Split view's RTL unless `--rtl` is given; `--top` sets LibreLane's `DESIGN_NAME` for Verilog inputs).
- `--run-dir` must be a new or empty directory so earlier results are never deleted or mixed into a new run.
- For OpenROAD and Synopsys Tcl scripts, publish each stage atomically into `$::env(SILILAND_RUN_DIR)` as `floorplan.def`, `place.def`, `cts.def`, `route.def`, and `*.gds` / `*.gds2` / `*.gdsii` / `*.oas` / `*.oasis` (both GDSII and OASIS stream-outs occupy the final `GDS` slot — check the Inspector panel for the exact loaded file name/extension):

```tcl
proc publish_stage {name} {
    set dst [file join $::env(SILILAND_RUN_DIR) "${name}.def"]
    write_def "${dst}.tmp"
    file rename -force "${dst}.tmp" $dst
}
# After each stage:
publish_stage floorplan
publish_stage place
publish_stage cts
publish_stage route
```

## Keybindings

Matches the in-app `?` help modal (`src/tui/modals.rs::HELP`, 55 rows; 56 in a Lab with `M`); the `:` / `Ctrl+P` palette runs 57 commands by name, `Save Waveform as VCD`, `Save Cross-Section as SVG`, the cone filters (`Exclude Scan/Clock/Reset from Cone`, `Stop Cone at Flops`, cone max depth) and the focus commands (`Focus Timing Path Sub-Schematic`, `Toggle Path Side-Load Stubs`, `Focus Logic Cone Sub-Schematic`, `Focus SPICE Deck Sub-Schematic`, `Toggle SPICE Cut Context`, `Toggle Cluster Summary View`) included:

| Key | Action |
|---|---|
| `h j k l`, arrows | Pan (`k` pans up) |
| `H J K L` | Fast pan |
| `+ =` / `-` | Zoom in / out |
| `f` | Fit to view |
| Mouse | Click select, drag pan, wheel zoom |
| `Enter` | Drill into selected instance |
| `Backspace`, `u` | Up one level |
| `Tab`, `Shift+Tab` | Cycle focus (Canvas, Right Canvas, Hierarchy, Layers, Inspector) |
| `j` / `k` / `Enter` | Move / open in Hierarchy focus |
| `n` / `N` | Next / previous item |
| `/` | Search modules, instances, ports, nets (and cells/nets on a layout): a name, a `*`/`?` wildcard, a `/regex/`, or a pasted PrimeTime hierarchical pin path (`u_rf/U_REG_0/Q`) |
| `1`–`9` | Toggle layer visibility |
| `j` / `k` / `Space` | Move / toggle in Layers focus |
| `o` / `O` | Layers focus: lower / raise layer opacity |
| `<` / `>` | Layout: less / more GDSII cell depth |
| `d` | Ruler: click two points in μm (`d` / `Esc` ends) |
| `c` | Center the other pane on the selection (Compare: union of matched gates / RTL owner) |
| `v` | Switch Schematic / P&R view, Split, Layout (Compare: `Split` → `Gate` → `RTL` → `Split`) |
| `Space` | P&R: play / pause, replay at the end |
| `.` | P&R: pause and step one frame |
| `[` / `]` | P&R: slower / faster playback |
| `[` / `]` | Flow: previous / next completed stage |
| `r` | P&R: replay from the first frame |
| `t` | P&R: toggle congestion heatmap |
| `X` | Layout: cross-section stack view (`e` saves it as SVG) |
| `S` | Schematic: live logic sandbox (`e` saves its waveform as VCD) |
| `:`, `Ctrl+P` | Command palette: run any action by name |
| `C` | Layout: toggle routing congestion map |
| `A` | Activity overlay: `OFF` / `Power` / `SAIF` / `VCD` |
| `Y` | Toggle CTS clock skew overlay (needs clock latencies from `--timing`) |
| `g` | Cycle render surface (`Box`, `Braille`, `HalfBlock`, `Kitty`, `Sixel`) |
| `i` | Schematic: isolate the active timing path (with side loads), else the logic cone, else the `--spice` deck, as a compact sub-schematic; `i` or `Esc` returns to the whole module |
| `m` | Toggle Braille minimap |
| `B` / `F` | Schematic: toggle fanin / fanout logic cone |
| `P` | Schematic: toggle PG pins |
| `t` | Schematic/Layout: toggle timing path overlay (P&R: congestion heatmap) |
| `{` / `}` | STA: previous / next timing path (worst slack first) |
| `p` | STA: open the timing path list (filter by text, `Enter` shows the path) |
| `x` | STA: toggle SDC clock domain overlay |
| `w` | Toggle SPEF parasitic RC heatmap |
| `V` | Layout: toggle DRC violation overlay |
| `( / )` | Layout: prev / next DRC violation |
| `D` | Layout: toggle optical die / CAD view |
| `T` | Cycle label visibility (`Auto` / `All` / `Off`) |
| `e` | Save current view as `<module>.svg` (Compare: `<module>.rtl.svg` / `<module>.gate.svg`) |
| `Esc` | Close modal / exit ruler / leave an `i` focus / clear selection |
| `q`, `Ctrl+C` | Quit (stops any running `sililand flow` process group) |
| `z` / `Z` | Undo / redo a view change |
| `M` | Lab: open lesson picker (available in `sililand lab`; `1`–`9`, `0` for Lesson 10) |
| `j k PgUp PgDn` | Scroll Inspector focus and the `?` help modal |
| `W` | Toggle VCD waveform panel |
| `,` / `;` | VCD: previous / next timestamp |
| Waveform focus | `h`/`l` step, `j`/`k` signal, `+`/`-` zoom, `Space` play/pause, `f` fit, `r` rewind |
| Sandbox focus | `e` save VCD (`<module>.vcd`, Compare Gate `<module>.gate.vcd`; numbered `_1`, `_2`, … beside an existing file) |
| X-Section focus | `e` save SVG (`<chip>.xsec.svg`, numbered the same way) |
| `/` on a layout | Search its cells and nets |

## Benchmarks

Measured on **AMD Ryzen 9 9950X (16C/32T)**, **Windows `x86_64`**, **`rustc 1.99.1`**, release profile (`lto = "thin"`, `strip = true`).

### Criterion Benchmarks (`cargo bench --locked --bench sililand_bench -- --quick`)

| Benchmark | Median | Notes |
|---|---:|---|
| `parse_verilog/rv32i_mini` | 18.19 ms | Multi-file 4-level RV32I RTL (`sv-parser`) |
| `parse_verilog/alu_gates_yosys` | 41.57 µs | Yosys JSON gate netlist |
| `parse_verilog/flat_2k_netlist` | 262.07 ms | 2,000-cell flat structural Verilog |
| `schematic_layout/rv32i_cpu_core` | 16.31 µs | Sugiyama layout + orthogonal routing (`cpu_core`) |
| `schematic_layout/alu_gates` | 12.11 µs | Gate-level schematic layout |
| `schematic_layout/fanout_2k` | 2.02 ms | High-fanout 2,000-cell schematic layout |
| `pnr_pipeline/alu_top` | 495.90 µs | Full mini P&R (floorplan + SA place + 3-layer A* route) |
| `pnr_pipeline/synth_200_cells` | 26.18 ms | 200-cell synthetic P&R (`place` 17.65 ms, `route` 8.48 ms) |
| `def_lef_load/repeated_3k_macros` | 890.91 µs | Zero-copy DEF/LEF load with 3,000 repeated macro instances |
| `phys_100k/load_flat_gds` | 19.84 ms | Pure-Rust streaming load of 104k-polygon 6.6 MiB GDSII |
| `phys_100k/array_query_full` | 204.79 ns | 104k-polygon `AREF` GDSII at fit zoom (1 LOD outline box) |
| `phys_100k/array_query_zoomed` | 1.26 µs | 104k-polygon `AREF` GDSII zoomed (2 cells/μm, 34 items) |
| `phys_100k/flat_query_full` | 537.15 µs | 104k-polygon flat GDSII at fit zoom (`FlatBvh`, 16,000 items) |
| `phys_100k/flat_query_zoomed` | 1.72 µs | 104k-polygon flat GDSII zoomed (2 cells/μm, 34 items) |
| `phys_100k/flat_overview` | 540.03 µs | 104k-polygon flat GDSII minimap overview (16,000 items) |
| `phys_100k/flat_halfblock_120x40` | 690.93 µs | `HalfBlock` render of full flat scene (`120×40` cells) |
| `phys_100k/flat_raster_480x320` | 4.92 ms | `tiny-skia` rasterization of full flat scene (`480×320` px) |
| `phys_100k/flat_raster_1800x1008` | 13.82 ms | `tiny-skia` rasterization of full flat scene (`1800×1008` px) |
| `svg_export_100k/dark` | 72.63 ms | Streaming SVG export of 104k-polygon scene (`write_svg`: 58.48 ms, `plotter`: 54.27 ms) |

### 104,000-Polygon Release Frame Test (`cargo test --release --locked --test phys_hier_perf -- --nocapture`)

| 104k-Polygon GDSII Case | Load | Overview | Worst Frame (`120×40` HalfBlock, 23 pan/zoom frames) | Peak `VmHWM` |
|---|---:|---:|---:|---:|
| Hierarchical `AREF` (16 KiB `.gds`) | 4.6 ms | 0.91 ms | **1.42 ms** (zoomed: 0.07–0.08 ms) | n/a (Windows; `/proc/self/status` is Linux-only) |
| Flat (6.6 MiB `.gds`) | 51.5 ms | 0.88 ms | **1.57 ms** (target `< 33 ms`) | n/a (Windows; `/proc/self/status` is Linux-only) |

Compact geometry layout: `size_of::<PhysShape>() == 56 B`, `size_of::<CellRef>() == 96 B`.

## Architecture

```text
Built-in lab/ (10 in-memory lessons) ──┐
Verilog/SV/VG + Liberty (.lib) ────────┤
Yosys JSON / --yosys           ────────┼──▶ ir::Design ──┬──▶ schematic/ (+ cone/compare/compact/cluster) ──┐
STA (.rpt/.sdc/.sdf) + SPEF    ────────┤   ▲             └──▶ pnr/ ─────────────────────────────────────────┼──▶ scene::Scene ──▶ render/ (Box, Braille, HalfBlock, Kitty, Sixel)
VCD (crates/sililand-vcd)      ────────┤   │                                                                │                  └──▶ export/{svg,png,scope,cross_section}.rs (Dark, Light, Plotter, Isotropic)
SPICE (crates/sililand-spice)  ────────┘   │                                                                │
GDSII / OASIS / DEF+LEF + DRC  ────────────┴──▶ phys/ (FlatBvh + DieMap + LOD + flow) ──────────────────────┘
                                                  ▲  └─ CrossProbeMap ◀──▶ DesignRef
                                                  └── pnr::export_def / to_physical_layout
```

`export/png.rs` rasterizes `-o *.png`, `export/scope.rs` resolves `--scope`/`--select` for `export` and `query`, `schematic/compact.rs` lays out the path/subset sub-schematics and `schematic/cluster.rs` the cluster summary cards, `query.rs` answers `sililand query` (text or JSON), and `spice.rs` joins a `crates/sililand-spice` cut report to SPEF and draws it on `LayerId::SPICE_CUT`; `crates/sililand-spice` itself parses decks and analyzes their cut boundary without the timing, SDF or power parsers.

Cargo workspace: the `sililand` library + binary crate over ten `crates/sililand-*` libraries (`core`, `scene`, `liberty`, `netlist`, `spef`, `vcd`, `timing`, `phys`, `playground`, and Phase L's `spice`; `unsafe_code = "forbid"`), verified with `cargo fmt --check`, `cargo clippy --workspace --locked --all-targets -- -D warnings`, `cargo test --workspace --locked`, and `cargo bench --workspace --locked --no-run`. `cargo test --test doc_assets` checks that every `docs/assets/` image is whole and linked here; `cargo test --release --test doc_assets -- --ignored` regenerates the six generated ones.

> **Library API note**: `RenderSurface::render` takes an explicit 5-field `FrameContext { scene_gen: 0, obscured: false, interactive: false, die_view: false, label_mode: LabelMode::Auto }` (`Default` values shown; 5-argument `rasterize_scene` defaults to `die_view: true` while 6-argument `rasterize_scene_with_context` takes an explicit `FrameContext`), `Primitive::Symbol(Box<SymbolData>)` keeps `SceneItem <= 64 B`, and `App` groups per-pane and layout state under `app.left` / `app.right` (`PaneState`) and `app.layout` (`LayoutState`). A die map is built with the free function `sililand::phys::build_die_map(&layout) -> Option<DieMap>` (formerly `DieMap::build`); `PhysicalLayout::build_die_map()` still caches it in `layout.die_map`.

## License

MIT — see [LICENSE](LICENSE).
