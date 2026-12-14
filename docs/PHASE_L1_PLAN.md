# `sililand` Phase L1 구현 계획서 (v2.0)

본 문서는 `v0.3.0` (`f7306c9`, Phase V1–V3 완료) 직후 수행하는 **Phase L1 (Quick Wins 1 · Fanin/Fanout 로직 콘 엔진 `B`/`F` · RTL ↔ 합성 게이트레벨 비교 Split `--compare`)** 병렬 실행 계획서다.  
`v2.0`은 독립 아키텍처·품질 검토(`docs/REVIEW_L1.md` 필수 수정 12건·보완 권고 5건 및 `REVIEW_L2.md` #1/#5/#7, `REVIEW_L3.md` #1/#3 교차 계약)를 전수 반영한 실행 확정판이다.

제품 방향은 **RTL 설계에서 합성 게이트 넷리스트로 이어지는 논리 경로와 구현 대응을 터미널에서 즉시 추적하기**다 — *"임의의 인스턴스·포트·넷에서 `B`/`F` 한 번으로 조합 논리 콘과 순차 경계(`DFF`/`Latch`)를 색으로 분리해 추적하고, `sililand <RTL> --compare <GATE> --lib <.lib>`로 RTL 블록과 합성된 표준셀 클러스터(셀 수·순차/조합 비율·Liberty 면적·게이트 구성)를 좌우 Split 화면에서 양방향 교차 탐색하기"*.

- **기준 커밋**: `main` (`f7306c9`, `v0.3.0`, Rust Edition 2024, `[lints.rust] unsafe_code = "forbid"`)
- **신규 런타임 의존성**: **0건** (`Cargo.toml`·`Cargo.lock` 의존성 불변, `unsafe_code = "forbid"` 유지, 정적 Linux `musl` / AlmaLinux 8 빌드 호환)

---

## 1. L1 목표 / 교차 계약 / 규모 예산 / 완료 조건 (Done when)

### 1.1 목표 (Goal)
1. **Quick Wins 1 · `LayerId` 공간 정비 · 오버레이 톤 정합 (`L1.0`, `main`)**:
   - `src/phys/flow.rs::tcl_outputs`를 단일 `fs::read_dir` 패스 + 후행 단계 관측 시 비어 있는 선행 DEF 고정 슬롯 1회 보완 조회로 교체해, 산출자가 순서대로 rename해 게시할 때 같은 스캔에서 선행 DEF를 놓쳐 발생하는 `tests/flow_synopsys.rs:153` Linux CI 순서 역전 경합을 해소한다.
   - `Cargo.toml:8`의 중복 `homepage` 필드(`repository`와 동일)를 제거하고, `.github/workflows/release.yml`에서 Node 24 액션 3종(5곳)을 최신 핀 SHA로 갱신하며 아직 `node20`인 `mlugg/setup-zig`를 Ubuntu 빌드용 공식 Zig 0.13.0 직접 다운로드 + 고정 SHA-256 검증 설치로 대체해 **워크플로 내 Node 20 액션 0건**을 달성한다.
   - `src/scene.rs`에 `LayerId::LOGIC_CONE = LayerId(9)`를 추가하고 `is_pnr`·`is_layout`·`is_overlay` 경계를 정비해 L2 `LayerId::WAVEFORM = LayerId(20)` 대역(`20..=29`)을 비워 둔다.
   - `src/render/box_tui.rs:216`의 오버레이 톤 판별을 `pixel.rs:85-88`·`labels.rs:336`과 동일하게(`Tone::Dim if item.layer.is_overlay() => Tone::Normal`) 맞춰 기본 `BoxSurface`에서도 선택 중 `LOGIC_CONE` 및 기존 분석 오버레이가 어두워지지 않게 한다.
2. **Fanin / Fanout 로직 콘 엔진 (`Track L1-A`, `src/schematic/cone.rs`, `tests/logic_cone.rs`)**:
   - `Module` 내부의 $O(V + E)$ 사전 구축 인접 리스트 + **0–1 BFS**(`AssignEdge` 비용 0, 조합 셀 비용 1, 순차 정지 셀은 조합 깊이 미산입)로 선택된 인스턴스·포트·넷의 Fanin(`B`)·Fanout(`F`)·양방향(`Both`) 조합 논리 콘을 산출한다.
   - PG 핀(`is_pg_pin`)·내부 전원(`!net.is_port && Supply0|Supply1`)과 클록 핀(`CellPinMeta.is_clock` 또는 무-Liberty `GateKind::Dff`의 `C`/`CLK`/`CK`)을 일반 `PortDir::InOut` 신호 간선보다 **먼저** 분류해 `show_pg` 상태와 무관하게 전원 레일 단락·클록 역추적을 원천 차단하고, 순차 경계(`CellMeta.seq.is_some()` 또는 `GateKind::Dff`) 정지 및 시드 FF 자기 피드백 재도달 정지를 정확히 처리한다.
   - `apply_cone_overlay` / `strip_cone_overlay`로 가시 기저 레이어(`BLOCKS`/`PORTS`/`WIRES`/`BUSES`)에만 `LayerId::LOGIC_CONE` (`z_order = 910.max(max_base_z + 15)`, `design_ref: None`) 오버레이(Fanin 시안 `#4dd0ff`, Fanout 앰버 `#ffaa33`, 양방향 바이올렛 `#d070ff`, 순차 경계 `[FF]` `#ff60a8`)를 그린다.
3. **RTL ↔ 합성 게이트레벨 비교 엔진 (`Track L1-B`, `src/schematic/compare.rs`, `tests/rtl_gate_compare.rs`)**:
   - `phys::cross_probe::{cuts, plain, strip_bus_bit}`를 재사용해 좌측 RTL 모듈과 우측 합성 게이트레벨 모듈 간 인스턴스(`1 RTL → N Gate`, `1 Gate → 1 RTL`)·포트·넷을 양방향 매핑(`CompareMap`, `Default` 파생 제거)한다. 계층 첫 구분자는 `'/'`와 `'.'` 중 최소 유효 위치를 이스케이프 원문에서 먼저 구한 뒤 조각을 정규화하고, 1패스(정확·첫 세그먼트 1→N) 확정 후 2패스에서 양쪽 모두 유일하며 RTL이 아직 비어 있는 접미사만 1:1 결합한다.
   - `CompareSummary`로 개별 RTL 인스턴스 또는 전체 모듈의 대응 게이트 수, 순차/조합 개수, Liberty 총 면적(`total_area`, `area_cells`), 결정적 정렬된 `GateKind`별 내역을 집계한다.
   - 1개 RTL 인스턴스가 다수(`>= 2`) 게이트에 대응할 때 `RenderSurface::render` 시그니처를 변경하지 않고 우측 씬의 가시 기저 도형 위에 `LayerId::LOGIC_CONE` 금색(`#ffd600`) 이중 테두리·굵은 넷 오버레이를 추가하는 `append_compare_highlights`를 제공한다.
4. **TUI 통합 · CLI `--compare` · Inspector · 도움말 (`Track L1-C`, `src/tui/*`, `src/main.rs`, `tests/tui_cone_compare.rs`)**:
   - 포커스된 회로도 팬(단일 Schematic, Layout/P&R Split 좌측, Compare Split 좌/우 및 단독 Gate)에서 `B`(Fanin)·`F`(Fanout) 토글을 지원하며, `App.cone`/`CompareState.cone`(`Option<ConeResult>`) 단일 진실 원천으로 배지·오버레이·Inspector `Logic Cone` 섹션을 동기화한다.
   - 기본 명령 및 `schematic`에 `--compare <PATH>...`, `--compare-top <MOD>`를 추가하고(STA/SPEF 로드 전 선제 검증, JSON 단독 강제, 다중 Verilog 파싱 진단 실패 승격, 비리프 동명 top 우선 선택), `ViewerOptions.compare` / `App::set_compare`로 `ViewMode::Split`에 진입한다.
   - 선택 소속(`selected_is_gate`)과 화면 위치(`is_gate_pane(right)`)를 전 경로(클릭·`n`/`N`·`c`·`v`·`pane_highlight`·`goto`·`go_up`·`search`·`pnr_shown`)에서 엄격히 분리하고, 씬 오버레이(STA/SPEF/RC/Cone/Compare)에는 표시 팬의 `(design, mod_id, path)`를, Inspector 전 헬퍼에는 선택 소속의 `(design, mod_id, is_top)`을 사용하며, Compare 모드 SVG 내보내기(`<stem>.rtl.svg` / `<stem>.gate.svg`)와 `HELP` 42행을 통합한다.

### 1.2 L1 교차 정렬 계약 (동결)

| 항목 | L1 동결 계약 | 적용 및 후속 Phase(L2/L3) 연계 상세 |
|---|---|---|
| **`LayerId` 공간 및 판별식** (`src/scene.rs:130-169`) | `LOGIC_CONE = LayerId(9)`, `is_pnr = DIE..=PNR_LABELS (10..=18)`, `is_physical = >= PHYS_BASE (100+)`, `is_layout = is_pnr \|\| is_physical`, `is_overlay = 5..=9` | `20..=29` 대역이 P&R/Layout/Overlay 어디에도 속하지 않아 Phase L2 `LayerId::WAVEFORM = LayerId(20)`가 무충돌 수용된다. |
| **`LOGIC_CONE` z-order & 비선택 규칙** | `z_order = 910i32.max(scene.max_base_z().saturating_add(15))`, 모든 아이템 `design_ref: None`, `scene.items.push(...)` 직투입(`scene.bounds` 불변) | 표준 회로도(`max_base_z = 50`)에서 `PARASITIC_RC(45) < CLOCK_TREE(900) < LOGIC_CONE(910) < (L2 WAVEFORM 920) < TIMING_PATH(950)` 순서를 유지하고, 클릭·`n`/`N`·`fit` 카메라를 방해하지 않는다. |
| **구조체 크기 & `RenderSurface` 시그니처 불변** | `size_of::<SceneItem>() <= 64 B`, `size_of::<Primitive>() <= 48 B` (`tests/phys_hier_perf.rs:39-40`), `RenderSurface::render(..., highlight: Option<DesignRef>, ...)` 무변경 | `SceneItem`·`Primitive`·`RenderSurface`·`FrameContext`를 1줄도 변경하지 않는다. 1→N Compare 다중 하이라이트는 `LayerId::LOGIC_CONE` 오버레이(`append_compare_highlights`)로, 1→1 매칭은 네이티브 `highlight: Option<DesignRef>`로 처리한다. |
| **`BoxSurface` 오버레이 톤 정합** (`src/render/box_tui.rs:216`) | `Tone::Dim if item.layer.is_overlay() => Tone::Normal` (`pixel.rs:86`·`labels.rs:336`과 동일) | 기본 `BoxSurface`에서 시드 선택 중에도 `LOGIC_CONE` 시안/앰버 프레임·와이어와 금색 Compare 다중 하이라이트(및 L2 `WAVEFORM`)가 1/3 디밍 없이 선명하게 표시된다. |
| **공개 `ViewMode` 비파괴 & `ViewerOptions` 기본값 패턴** | `ViewMode::{Schematic, Pnr, Layout, Split}` 4변형 유지(`CompareState.solo_gate: bool`로 3순환); `ViewerOptions`에 `pub compare: Option<(Design, ModuleId)>` 추가 및 전 리터럴 `..ViewerOptions::default()`화 | `ViewMode` 외부 호환은 100% 보존된다. `ViewerOptions`는 공개 필드 추가로 전 필드 리터럴에 영향을 주므로 저장소 내 4곳(`src/main.rs:575,591,642`, `tests/asic_learning_lab.rs:341-346`)을 `..ViewerOptions::default()`로 전환해 L2(`vcd`)·L3 추가 시 재파괴를 막는다. |
| **이중 `Design` 소속·위치 분리 & L2/L3 재사용 훅** | 선택 소속 `CompareState.selected_is_gate`, 표시 위치 `is_gate_pane(right)`, 단일 선택 진입점 `select_ref(target, is_gate)`, 단일 9번 레이어 재구성 `sync_cone_layer(right)`, `App::set_compare(gate, gate_top)` | Phase L2는 `select_ref`·`is_gate_pane`·`selected_is_gate`를 그대로 재사용해 Compare에서 RTL/Gate별 VCD 링크를 충돌 없이 구동한다(`REVIEW_L2.md #5`). Phase L3 Lesson 2는 별도 생성자나 중복 맵 없이 `App::with_surface` + `ViewerOptions { compare: Some((gate, gate_top)), ..ViewerOptions::default() }` / `apply_options`로 진입한다(`REVIEW_L3.md #1`). |
| **TUI 키바인딩 & 교차-Phase `HELP` 정합 계약** (`input.rs`, `modals.rs`) | `B`/`F` 비반복 키 추가; `HELP` 41행 → **42행**(`B / F`를 인덱스 `26`, 즉 `m(25)` 뒤·`P(27)` 앞에 삽입; 모달 폭 `66` 유지) | `P(27)`~`e(36)` 연속 상대 순서와 24행 `End` 페이지 공존을 보존한다. `tests/tui_labels.rs:143` 정확 차는 단계별로 **`40(V3) → 41(L1-C) → 44(L2-C) → 비-Lab 44 / Lab 45(L3-B)`** 등식을 엄격 유지하며 `>= 40`으로 완화하지 않는다. |

### 1.3 규모 예산 (Size)
*(테스트·문서 제외 새로 쓰거나 수정한 제품 코드 기준 — 트랙별 개별 중단선, 삭제분 상계 금지, 이월 금지)*

| 단계 / 트랙 | Core 추정 (`N`) | 3× 중단선 (`3 × N`) | 산정 기준 |
|---|---:|---:|---|
| **L1.0** (Quick Wins + 계약·스텁 고정) | ~210줄 | 630줄 | `flow.rs` `tcl_outputs` 단일 패스 + 선행 빈 DEF 보완 (~35) + `Cargo.toml`·`release.yml` Zig 직접 SHA-256 설치·Node 24 액션 3종 (~18) + `scene.rs` `LayerId` (~10) + `box_tui.rs` 오버레이 톤 (~4) + `schematic/mod.rs` (~4) + `schematic/cone.rs` 공개 계약·`ConeDir`·`strip` 스텁 (~75) + `schematic/compare.rs` 공개 계약 스텁 (~64) |
| **Track L1-A** (Fanin/Fanout Logic Cone 엔진) | ~280줄 | 840줄 | `src/schematic/cone.rs`: $O(V + E)$ 인접 리스트·PG/내부 전원·클록(`is_clock`/`C`/`CLK`/`CK`) 선행 분류·`PortDir`/`AssignEdge`/순차 판별 (~105) + 0–1 BFS Fanin/Fanout(할당 0·조합 1·시드 FF 자기 피드백·클록 Fanout 종료 ~95) + `apply_cone_overlay`(4대 기저 레이어 가시성 준수·시안/앰버/바이올렛 프레임·굵은 폴리라인·`[FF]` 마커 ~80) |
| **Track L1-B** (RTL ↔ Gate Compare 엔진) | ~245줄 | 735줄 | `src/schematic/compare.rs`: `CompareMap::build`(원문 `'/'`/`.` 최소 첫 구분자→`plain`→배열 제거 1패스 + 미점유·양측 유일 접미사 2패스 + 포트/넷 분리 ~135) + `CompareSummary`(`summary_for_rtl`/`module_summary`/`area_cells`/`format_breakdown` ~65) + `append_compare_highlights`(가시 기저 레이어 준수 금색 이중 테두리·굵은 폴리라인 ~45) |
| **Track L1-C** (TUI `B`/`F` · `--compare` Split · CLI) | ~480줄 | 1,440줄 | `tui/mod.rs` (~10) + `tui/app.rs` (`CompareState` 단일 `cone`·`select_ref`·표시 팬 기반 STA/SPEF/RC·통합 `sync_cone_layer`·`touch(right)`·Inspector 전용 `overlay_gen` 갱신·`c` 합집합/RTL top 복귀·`v` 재구축/센터링·`goto`/`go_up`·`reload` 정리·Compare SVG 분리 ~205) + `tui/input.rs` (`is_gate_pane(right)`·`B`/`F`·`v`·`c`·`Esc`·`1-9` 양팬 `schematic_layers` 동기화 ~58) + `tui/search.rs` (~3) + `tui/view.rs` (2×2 `pane_highlight`·단독 Gate 제목·`[Cone: ...]`·`COMPARE_LEGEND` ~60) + `tui/inspector.rs` (`InspectorKey`·4항목 `same_item`·전 헬퍼 선택 소속 조회·단독 Gate 개요·`cone_lines`·`compare_lines` ~100) + `tui/modals.rs` (~2) + `tui/pnr_session.rs` (~2) + `main.rs` (4곳 `ViewerOptions` 리터럴·STA/SPEF 전 선제 거부·Compare JSON/다중 Verilog 엄격 검증·비리프 `gate_top` ~40) |
| **Wave L1.2** (통합·E2E·문서·게이트) | ~15줄 | 45줄 | 병합 정합 보정 전용 *(E2E 테스트 `tests/l1_cone_compare_e2e.rs`, `README.md` 갱신 별도)* |

### 1.4 완료 조건 (Done when)
1. **Quick Wins 1 & `LayerId` 정비**:
   - `src/phys/flow.rs::tcl_outputs`가 단일 `fs::read_dir` 패스 + 후행 단계 관측 시 비어 있는 선행 DEF 고정 경로 1회 보완 조회로 `Floorplan → Place → Cts → Route → Gds`를 정규 방출한다.
   - `Cargo.toml`에서 중복 `homepage`가 삭제되고, `.github/workflows/release.yml`에서 3개 Node 24 액션이 핀 SHA로 갱신되고 `mlugg/setup-zig`가 고정 SHA-256 검증 직접 설치로 교체되어 워크플로 내 Node 20 액션이 **0건**이다.
   - `LayerId::LOGIC_CONE == LayerId(9)`, `is_pnr`/`is_layout`/`is_overlay`가 L2 대역(`20..=29`)을 침범하지 않으며 `size_of::<SceneItem>() <= 64`, `size_of::<Primitive>() <= 48`이 유지되고, `CompareMap`이 `Default` 파생 없이 경고 0건으로 컴파일된다.
2. **Logic Cone 엔진 (`Track L1-A`)**:
   - `alu_syn.vg` + `mini_stdcell.lib`에서 실측 표(`zero_flag` B = 19셀/19넷·깊이 7, `clk` F = 2셀/1넷·깊이 0, `R0` B = 22셀/22넷·깊이 6·ALU 9셀, `R1` B = 21셀/21넷·ALU 9셀, `R0`/`R1` F 각 18셀/17넷)가 정확히 일치한다.
   - `show_pg = true`에서도 PG 핀·내부 `Supply0`/`Supply1`을 가로지르지 않으며(`zero_flag` B 19/19 불변, FA 자기 전원 루프 없음), 무-Liberty Yosys `$dff.CLK` 및 `$_DFF_P_.C`가 클록으로 분류되고, `02_alu_hier.v` 피드백 순환과 `AssignEdge`가 정상 종료된다.
   - `apply_cone_overlay`/`strip_cone_overlay`가 가시 `BLOCKS`/`PORTS`/`WIRES`/`BUSES`에만 시안/앰버/바이올렛/`[FF]` 오버레이를 `z_order = 910`·`design_ref: None`·`scene.bounds` 불변으로 적용/제거한다.
3. **RTL ↔ Gate Compare 엔진 (`Track L1-B`)**:
   - `02_alu_hier.v` ↔ `alu_syn.vg` + `mini_stdcell.lib`에서 4개 포트·12개 최상위 넷이 양방향 매칭되고, 인스턴스가 정확히 `u_dec → 6` (0 seq, 면적 `4.788`, `6 CELL`), `u_rf → 9` (2 seq, 7 comb, 면적 `20.748`, `4 MUX, 2 AND, 2 DFF, 1 INV`), `u_alu → 11` (`u_alu/u_add/0` 포함, 0 seq, 11 comb, 면적 `15.694`, `3 INV, 3 MUX, 2 CELL, 1 ADD, 1 NAND, 1 XOR`), 미매칭 `1`(`U_OBUF_0`), 전체 `27` (2 seq, 25 comb, 면적 `42.028`)으로 매핑된다(수치 단언은 오차 허용 `1e-6`, 문자열은 `{:.3}`).
   - `u_alu.u_add/0` 혼합 구분자 및 모호 접미사(`a/u_rf`, `b/u_rf`) 비오매칭이 검증되고, `append_compare_highlights`가 가시 기저 도형에만 `LayerId::LOGIC_CONE` 금색 이중 테두리를 추가하며 기존 9번 항목과 공존한다.
4. **TUI & CLI (`Track L1-C`)**:
   - `B`/`F` 토글·미선택 안내·선택 변경 자동 재계산·`Esc` 일괄 해제·상단 `[Cone: ...]` 배지·Inspector `Logic Cone` 섹션이 전 회로도 팬에서 동작하고, 물리 검색(`search.rs`)·성공 `reload`가 이전 콘을 남기지 않는다.
   - `sililand <RTL> --compare <GATE> [--compare-top <MOD>] [--lib <.lib>]`가 STA/SPEF 로드 전 잘못된 조합과 혼합 JSON·파싱 실패 다중 Verilog를 거부하고, Split 진입 후 좌/우 클릭·`n`/`N`·`c`(합집합 및 RTL top 복귀)·`v` 3순환(`Split → Gate → RTL → Split`)·단독 Gate의 STA/SPEF/Inspector/제목·양팬 `schematic_layers` 동기화·1→N `touch(right)`(물리 재질의 없음)·Compare SVG 분리(`<stem>.rtl.svg`/`<stem>.gate.svg`)·`HELP` 42행(`tests/tui_labels.rs:143 == 41`)이 모두 통과한다.
5. **최종 검증 게이트**: `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, `cargo bench --locked --no-run`이 모두 통과하고 `unsafe_code = "forbid"`가 유지된다.

---

## 2. L1 병렬 실행 구조 & 기술 계약 · 충돌 선행 해소

### 2.1 전수 대조 및 기술 세부 계약

#### 1. L1.0 Quick Wins 1 · `LayerId` 정비 · `BoxSurface` 오버레이 톤 · 공용 계약 동결 (`main`, Orchestrator)

- **Quick Wins 1 (`src/phys/flow.rs:970-995`, `Cargo.toml:8`, `.github/workflows/release.yml`)**:
  - **`src/phys/flow.rs::tcl_outputs`**:
    - 기존 4회 `path.is_file()` 후 `fs::read_dir(dir)` 방식은 백그라운드 셸이 `route.def`와 `alu_top.gds`를 연속 `rename`하는 찰나 `route.def`를 놓친 뒤 `alu_top.gds`만 먼저 읽어 `["Floorplan", "GDS", "Route", "Done"]`으로 뒤집히는 경합(`tests/flow_synopsys.rs:153` Linux CI flake)을 유발한다.
    - **단일 `fs::read_dir(dir)` 패스 + 후행 단계 관측 시 비어 있는 선행 DEF 보완**:
      - 고정 DEF 슬롯 표: `const DEFS: [(FlowStage, &str); 4] = [(Floorplan, "floorplan.def"), (Place, "place.def"), (Cts, "cts.def"), (Route, "route.def")];`
      - `let mut defs: [Option<PathBuf>; 4] = [None, None, None, None];`
      - `let mut newest_gds: Option<(Option<SystemTime>, PathBuf)> = None;` (기존 소문자 변환 `extension(p)` ∈ `"gds" | "gds2" | "gdsii" | "oas" | "oasis"`, `path.is_file()`, 최신 `modified()` 유지)
      - 1회 `fs::read_dir(dir)` 순회로 `defs[slot]`과 `newest_gds`를 동시에 수집한다(디렉터리 제외).
      - 관측된 최후 단계 인덱스 `highest` (`newest_gds.is_some()`이면 `4`, 아니면 채워진 `defs`의 최대 인덱스)를 구해 `0..highest.min(4)` 범위에서 **아직 `None`인 선행 DEF 슬롯만** `dir.join(name)`의 `is_file()`을 1회 확인해 채운다. (POSIX `readdir` 스캔 시작 직후 rename되어 열거에서 빠진 선행 DEF를 같은 폴링에서 포착한다.)
      - 마지막으로 `Floorplan → Place → Cts → Route → Gds` 정규 순서로 방출한다.
    - **정확한 보장 범위**: 산출자가 스테이지를 순서대로 rename해 게시할 때 후행 단계(`Route`·`Gds`)가 보인 같은 폴링에서 이미 rename된 선행 DEF를 함께 포착해 정규 순서로 방출한다. 존재하지 않는 중간 단계(`Place`·`Cts`)를 기다리지 않으며, 산출자가 역순으로 쓰거나 선행 파일 파싱에 실패한 경우까지 전역 재정렬하지 않는다. `tests/flow_runner.rs:990-1013,1266-1275,1301-1314`와 `src/phys/flow.rs:1146-1186,1206-1230,1247-1290`(Route 단독, 재읽기, 디렉터리 제외, 대소문자 확장자, 최신 OASIS 선택) 동작을 100% 보존한다.
  - **`Cargo.toml:8`**: `repository`와 동일한 중복 라인 `homepage = "https://github.com/BiteFoundry/sililand"` 삭제.
  - **`.github/workflows/release.yml`** (**Node 20 액션 0건 달성**):
    - **Line 107-112 (`mlugg/setup-zig` 제거 → 공식 Zig 0.13.0 직접 SHA-256 검증 설치)**: `mlugg/setup-zig@v2.2.1`도 `action.yml`이 여전히 `runs.using: node20`이므로, Ubuntu 정적 musl 빌드(`if: matrix.os == 'ubuntu-latest'`)에서 액션을 제거하고 직접 셸 단계로 교체한다:
      ```yaml
      - name: Install Zig 0.13.0 (for static Linux musl builds)
        if: matrix.os == 'ubuntu-latest'
        shell: bash
        run: |
          set -euo pipefail
          ZIG_TARBALL="zig-linux-x86_64-0.13.0.tar.xz"
          ZIG_SHA256="d45312e61ebcc48032b77bc4cf7fd6915c11fa16e4aad116b66c9468211230ea"
          curl -fsSL "https://ziglang.org/download/0.13.0/${ZIG_TARBALL}" -o "/tmp/${ZIG_TARBALL}"
          echo "${ZIG_SHA256}  /tmp/${ZIG_TARBALL}" | sha256sum -c -
          sudo mkdir -p /usr/local/zig
          sudo tar -xJf "/tmp/${ZIG_TARBALL}" --strip-components=1 -C /usr/local/zig
          rm -f "/tmp/${ZIG_TARBALL}"
          echo "/usr/local/zig" >> "$GITHUB_PATH"
      ```
    - **Node 24 액션 3종(5곳) 핀 SHA 갱신**:
      - Lines 179, 186: `actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9 # v7.0.2`
      - Lines 211, 306: `actions/download-artifact@9000827ccba6bdab643e8b6fd33ac0654aef8333 # v8.0.2` (해시 불일치 시 실패 기본값 유지)
      - Line 328: `softprops/action-gh-release@76df9a0d4636bcedaa4271df5a97749b18adabf5 # v3.0.6`

- **`src/scene.rs:130-169` `LayerId` 정비**:
  ```rust
  // Analysis overlays (disjoint from schematic 0..=4, P&R 10..=18, waveform 20..=29, physical 100+)
  pub const TIMING_PATH: LayerId = LayerId(5);
  pub const CLOCK_TREE: LayerId = LayerId(6);
  pub const PARASITIC_RC: LayerId = LayerId(7);
  pub const DRC_MARKERS: LayerId = LayerId(8);
  pub const LOGIC_CONE: LayerId = LayerId(9);
  ```
  ```rust
  pub fn is_pnr(self) -> bool {
      self.0 >= Self::DIE.0 && self.0 <= Self::PNR_LABELS.0
  }

  pub fn is_physical(self) -> bool {
      self.0 >= Self::PHYS_BASE.0
  }

  pub fn is_layout(self) -> bool {
      self.is_pnr() || self.is_physical()
  }

  pub fn is_overlay(self) -> bool {
      matches!(self.0, 5..=9)
  }
  ```

- **`src/render/box_tui.rs:216` 오버레이 톤 정합**:
  - `pixel.rs:85-88`(Braille/HalfBlock/Kitty/Sixel) 및 `labels.rs:336`(전 서피스 라벨)과 일치시켜 기본 `BoxSurface`에서도 `highlight == Some(seed)`일 때 `item.layer.is_overlay()` 도형이 `Tone::Dim`으로 어두워지지 않게 한다:
    ```rust
    let tone = match Tone::of(item.design_ref, highlight) {
        Tone::Dim if item.layer.is_overlay() => Tone::Normal,
        t => t,
    };
    ```

- **동결되는 `src/schematic/mod.rs` 재노출 & `cone.rs` / `compare.rs` 공개 계약**:
  - `src/schematic/mod.rs` 상단에 `pub mod compare; pub mod cone;` 추가 및 `pub use compare::{CompareMap, CompareSummary, append_compare_highlights}; pub use cone::{ConeDir, ConeResult, apply_cone_overlay, compute_cone, strip_cone_overlay};` 재노출.
  - **`src/ir.rs` 불변**: `ModuleId`에 `Default`를 추가하지 않는다(`ModuleId(0)` 오용 방지).
  - **`src/schematic/cone.rs` 동결 공개 API** (L1.0에서 `ConeDir` 메서드·`ConeResult::empty`·`strip_cone_overlay` 실구현; `compute_cone`은 `ConeResult::empty(module_id, seed, dir)` 반환 스텁, `apply_cone_overlay`는 `strip_cone_overlay` 후 `cone.dir.is_active() && scene.module_id == cone.module_id`일 때 `LOGIC_CONE` 레이어만 등록하는 스텁; 미사용 스텁 매개변수에는 `_` 접두를 붙여 경고 0건 유지):
    ```rust
    #[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum ConeDir {
        #[default]
        Off,
        Fanin,
        Fanout,
        Both,
    }

    impl ConeDir {
        pub fn toggle_fanin(self) -> Self { /* Off<->Fanin, Fanout<->Both */ }
        pub fn toggle_fanout(self) -> Self { /* Off<->Fanout, Fanin<->Both */ }
        pub fn has_fanin(self) -> bool { matches!(self, Self::Fanin | Self::Both) }
        pub fn has_fanout(self) -> bool { matches!(self, Self::Fanout | Self::Both) }
        pub fn is_active(self) -> bool { self != Self::Off }
        pub fn badge(self) -> Option<&'static str> {
            match self {
                Self::Off => None,
                Self::Fanin => Some("[Cone: In]"),
                Self::Fanout => Some("[Cone: Out]"),
                Self::Both => Some("[Cone: In+Out]"),
            }
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ConeResult {
        pub module_id: ModuleId,
        pub seed: DesignRef,
        pub dir: ConeDir,
        pub fanin_instances: HashSet<InstanceId>,
        pub fanin_ports: HashSet<PortId>,
        pub fanin_nets: HashSet<NetId>,
        pub fanin_seq_stops: HashSet<InstanceId>,
        pub fanin_depth: usize,
        pub fanout_instances: HashSet<InstanceId>,
        pub fanout_ports: HashSet<PortId>,
        pub fanout_nets: HashSet<NetId>,
        pub fanout_seq_stops: HashSet<InstanceId>,
        pub fanout_depth: usize,
    }

    impl ConeResult {
        pub fn empty(module_id: ModuleId, seed: DesignRef, dir: ConeDir) -> Self { ... }
    }

    pub fn compute_cone(
        design: &Design,
        module_id: ModuleId,
        seed: DesignRef,
        dir: ConeDir,
        show_pg: bool,
    ) -> ConeResult

    pub fn apply_cone_overlay(scene: &mut Scene, cone: &ConeResult)
    pub fn strip_cone_overlay(scene: &mut Scene)
    ```
  - **`src/schematic/compare.rs` 동결 공개 API** (`CompareMap`에서 `Default` 파생 제거 → `#[derive(Debug, Clone)]`만 유지하고 두 `ModuleId`로 명시 생성; `CompareSummary`는 `Default` 유지 + 부분 Liberty 면적 구분용 `area_cells: usize` 포함; L1.0에서 `gate_matches`/`rtl_owner`/`format_breakdown` 및 빈 `CompareMap` 반환 스텁 제공, 미사용 매개변수 `_` 접두로 경고 0건):
    ```rust
    #[derive(Debug, Clone, Default, PartialEq)]
    pub struct CompareSummary {
        pub gate_count: usize,
        pub seq_count: usize,
        pub comb_count: usize,
        pub total_area: Option<f64>,
        pub area_cells: usize,
        pub by_kind: Vec<(GateKind, usize)>,
    }

    impl CompareSummary {
        pub fn format_breakdown(&self) -> String { ... }
    }

    #[derive(Debug, Clone)]
    pub struct CompareMap {
        pub rtl_module: ModuleId,
        pub gate_module: ModuleId,
        pub rtl_to_gate: HashMap<DesignRef, Vec<DesignRef>>,
        pub gate_to_rtl: HashMap<DesignRef, DesignRef>,
        pub unmatched_rtl: usize,
        pub unmatched_gate: usize,
    }

    impl CompareMap {
        pub fn empty(rtl_module: ModuleId, gate_module: ModuleId) -> Self {
            Self {
                rtl_module,
                gate_module,
                rtl_to_gate: HashMap::new(),
                gate_to_rtl: HashMap::new(),
                unmatched_rtl: 0,
                unmatched_gate: 0,
            }
        }
        pub fn build(
            rtl: &Design,
            rtl_module: ModuleId,
            gate: &Design,
            gate_module: ModuleId,
        ) -> Self
        pub fn gate_matches(&self, rtl_ref: DesignRef) -> &[DesignRef]
        pub fn rtl_owner(&self, gate_ref: DesignRef) -> Option<DesignRef>
        pub fn summary_for_rtl(&self, rtl_ref: DesignRef, gate: &Design) -> CompareSummary
        pub fn module_summary(&self, gate: &Design) -> CompareSummary
    }

    pub fn append_compare_highlights(scene: &mut Scene, targets: &[DesignRef])
    ```

---

#### 2. Track L1-A — Fanin / Fanout Logic Cone 엔진 (`src/schematic/cone.rs`, `tests/logic_cone.rs`)

- **모듈 그래프 구축 규칙 (핀 우선 분류 + 사전 인접 리스트 $O(V + E)$)**:
  - **순차 셀 판별 (`is_sequential`)**:
    `design.cell_meta(inst.module_id).is_some_and(|c| c.seq.is_some()) || matches!(design.module(inst.module_id).kind, ModuleKind::PrimitiveGate(GateKind::Dff))`
    → Liberty `DFFR_X1`(`FlipFlop`)·`DLATCH_X1`(`Latch`)와 무-Liberty Yosys `$dff`·`$_DFF_P_` 모두 정확히 인식. (Liberty 없는 `BlackBox`는 임의로 순차 판정하지 않는다.)
  - **1순위 — 전원/내부 공급 제외 (`PortDir::InOut`보다 먼저 판별; `show_pg`와 무관하게 논리 콘은 공급망을 건너지 않음)**:
    - `is_pg = name.is_some_and(|n| design.is_pg_pin(inst.module_id, n))`: Liberty에서 `pg_pin`의 기본 방향은 `InOut`이다(`src/liberty.rs:357-372`). `show_pg`는 회로도 상 PG 도형·핀 표시를 제어하며, **논리 콘 탐색은 `show_pg == true`일 때도 PG 핀을 통해 전원 레일(`VDD`/`VSS`)로 전파하지 않는다**(`alu_syn.vg`에서 `zero_flag` B가 19넷에서 21넷으로 새거나 FA가 전원 레일을 타고 자기 자신으로 루프하는 것을 원천 차단).
    - 내부 공급 넷 `is_internal_supply(net) = !net.is_port && matches!(net.kind, NetKind::Supply0 | NetKind::Supply1)`: 포트 연결(`conn.net_ids`)의 혼합 연결과 `AssignEdge` 양쪽 모두에서 내부 공급 넷을 필터링한다(`.RN(VDD)` tie-off 차단). 외부 포트인 공급선은 기존 `!net.is_port` 조건을 따른다.
  - **2순위 — 클록 핀 분류 (`PortDir::InOut` 및 일반 `in_nets`보다 먼저 판별)**:
    1. `design.cell_meta(inst.module_id).and_then(|c| c.find_pin(pin_name)).is_some_and(|p| p.is_clock)` (Liberty `clock : true`, 예: `DFFR_X1.CK`, `DLATCH_X1.G`).
    2. Liberty가 없는 `ModuleKind::PrimitiveGate(GateKind::Dff)` 폴백: `pin_name.eq_ignore_ascii_case("CLK") || pin_name.eq_ignore_ascii_case("CK") || pin_name.eq_ignore_ascii_case("C")` — Yosys `$dff.CLK`(`01_alu_gates.json`)와 Yosys 내부 게이트 `$_DFF_P_.C`(`src/yosys.rs:476-505,529-536`, `tests/yosys_netlist.rs:450-451,481-482`) 모두 포착하며, 조합 셀의 일반 핀 이름 `C`에는 적용하지 않는다.
    - 클록 핀은 **`clk_nets`에만** 넣고 `in_nets`·`out_nets`에는 절대 넣지 않는다.
  - **3순위 — 일반 신호 핀 방향 해석**:
    - 자식 모듈 포트(`conn.port_name` 또는 `conn.port_index`)의 `PortDir` 조회:
      - `PortDir::Input` → `in_nets` (비클록 신호 입력 전체 — 예: `02_counter_rtl.json`의 `SRST` 포함; `alu_syn.vg`의 `R0`/`R1`에서 `D`만 남는 것은 `R0.RN(1'b1)` 무넷 상수와 `R1.RN(VDD)` 내부 공급 제외 때문)
      - `PortDir::Output` → `out_nets`
      - `PortDir::InOut` 또는 미정의 BlackBox 핀 → 양방향(`in_nets`와 `out_nets` 모두 포함)
  - **`AssignEdge` (`ir.rs:236-241`)**: 내부 공급 넷을 제외한 `rhs_nets` ↔ `lhs_nets` (`Fanout: rhs → lhs`, `Fanin: lhs → rhs`).
  - **모듈 포트 (`port.net_id.or_else(|| module.find_net(&port.name))`)**:
    - `PortDir::Input` → 드라이버 포트(`fanin_ports` 기록; 시드일 때 Fanout 시작)
    - `PortDir::Output` → 로드 포트(`fanout_ports` 기록; 시드일 때 Fanin 시작)
    - `PortDir::InOut` → 양쪽 모두 참여.
  - **사전 인접 리스트 구축 ($O(V + E)$)**: `compute_cone` 호출 시 `module.nets.len()` 크기의 `Vec`으로 `net_drivers`, `net_signal_loads`, `net_clk_loads`, `net_assign_lhs`, `net_assign_rhs`, `net_driver_ports`, `net_load_ports`를 1회 패스로 구축한다(넷마다 전체 인스턴스/할당 배열을 재스캔하지 않음).

- **0–1 BFS 탐색 규칙 (깊이 단일 정의 · 순환 안전 · $O(V + E)$)**:
  - **깊이 정의**: `fanin_depth` / `fanout_depth`는 해당 방향에서 도달한 **최단 조합 논리 깊이(combinational stages)의 최댓값**이다.
    - `AssignEdge` 간선 비용 = **`0`** (`VecDeque::push_front`), 조합 셀(`!is_sequential`) 간선 비용 = **`1`** (`VecDeque::push_back`).
    - **순차 정지 셀(`is_sequential`)은 조합 깊이에 산입하지 않는다**(`clk` Fanout → `fanout_depth == 0`, `zero_flag` Fanin → `fanin_depth == 7`, `R0` Fanin → `fanin_depth == 6`).
  - `dir == ConeDir::Off`이거나 `seed`가 `module_id` 소속 `Instance`/`Port`/`Net`이 아니면 `ConeResult::empty(module_id, seed, dir)` 반환.
  - **방향별 독립 상태**: Fanin과 Fanout은 각각 `net_dist: Vec<usize>`(초기 `usize::MAX`), `cell_expanded: Vec<bool>`, `assign_expanded: Vec<bool>`을 별도로 유지한다. 0–1 BFS는 거리 비감소 순으로 pop하므로 stale 항목(`d != net_dist[n]`)을 건너뛰면 각 넷·할당·조합 셀이 방향당 **최대 1회**만 전개되어 정확한 최단 거리와 $O(V + E)$를 동시에 만족한다.
  - **시드 FF 자기 피드백 규칙**: `seed == Instance(_, id)`일 때 `id`를 사전 방문/차단 처리하지 않고 초기 넷만 큐에 넣는다. 피드백 경로(`R0.D ← u_rf/n0 ← u_rf/U3 ← R0.Q`)를 거쳐 `id`에 다시 도달하면 일반 순차 경계와 동일하게 `*_instances` 및 `*_seq_stops`에 기록하고 정지한다.
  - **Fanin 0–1 BFS (`dir.has_fanin()`)**:
    - 초기 큐(`d = 0`):
      - `seed == Instance(_, id)`: `id`의 **비클록 신호 입력(`in_nets`, `clk_nets` 제외)** 넷들.
      - `seed == Port(_, pid)`: `Output`/`InOut` 포트이면 해당 포트 넷(`Input`이면 빈 집합).
      - `seed == Net(_, nid)`: 내부 공급 넷이 아니면 `nid`.
    - 넷 `n` 전개(`d == net_dist[n]`):
      - `fanin_nets.insert(n)`, `net_driver_ports[n]` → `fanin_ports`.
      - `net_assign_lhs[n]`의 미전개 `assign_idx`를 1회 전개: `rhs_nets`에 `d < net_dist[m]`이면 `net_dist[m] = d; queue.push_front((m, d))`.
      - `net_drivers[n]`의 각 인스턴스 `u`:
        - `fanin_instances.insert(u)`.
        - `is_sequential(u)` → `fanin_seq_stops.insert(u)`만 기록하고 전개 정지(깊이 미증가).
        - `!is_sequential(u)` & `!cell_expanded[u]` → `cell_expanded[u] = true; next_d = d + 1; fanin_depth = fanin_depth.max(next_d);` 후 `u`의 `in_nets`에 `next_d < net_dist[m]`이면 `net_dist[m] = next_d; queue.push_back((m, next_d))`.
  - **Fanout 0–1 BFS (`dir.has_fanout()`)**:
    - 초기 큐(`d = 0`):
      - `seed == Instance(_, id)`: `id`의 출력 핀(`out_nets`) 넷들(시드 FF이면 `Q`에서 출발).
      - `seed == Port(_, pid)`: `Input`/`InOut` 포트이면 해당 포트 넷(`Output`이면 빈 집합).
      - `seed == Net(_, nid)`: 내부 공급 넷이 아니면 `nid`.
    - 넷 `n` 전개(`d == net_dist[n]`):
      - `fanout_nets.insert(n)`, `net_load_ports[n]` → `fanout_ports`.
      - `net_assign_rhs[n]`의 미전개 `assign_idx`를 1회 전개: `lhs_nets`에 `d < net_dist[m]`이면 `net_dist[m] = d; queue.push_front((m, d))`.
      - **`net_clk_loads[n]`의 각 인스턴스 `u`** (클록 핀 수신):
        - `fanout_instances.insert(u)`.
        - `is_sequential(u)`이면 `fanout_seq_stops.insert(u)`도 기록.
        - **클록 핀 경로에서는 `u`의 출력(`out_nets`)을 전개하지 않는다**(정지 FF 여부와 독립 조건; `cell_expanded[u]`를 건드리지 않아 비순차 셀이 데이터 핀으로도 도달하면 정상 전개 가능).
      - **`net_signal_loads[n]`의 각 인스턴스 `u`** (일반 비클록 입력):
        - `fanout_instances.insert(u)`.
        - `is_sequential(u)` → `fanout_seq_stops.insert(u)` 기록 후 전개 정지(깊이 미증가).
        - `!is_sequential(u)` & `!cell_expanded[u]` → `cell_expanded[u] = true; next_d = d + 1; fanout_depth = fanout_depth.max(next_d);` 후 `u`의 `out_nets`에 `next_d < net_dist[m]`이면 `net_dist[m] = next_d; queue.push_back((m, next_d))`.

- **실제 픽스처 검산 기준표 (`fixtures/synopsys/alu_syn.vg` + `mini_stdcell.lib`, `show_pg = false` 및 `true` 동일)**:
  *(셀 수에 정지 FF 포함; `R0 = u_rf/U_REG_0`, `R1 = u_rf/U_REG_1`; ALU 9셀 = `u_alu/{U0,U1,U2,U3,U4,U5,U_MUX_0,U_MUX_1,u_add/0}`, 즉 `u_alu/U6`·`u_alu/U7` 제외)*

  | 시드와 방향 | 셀 / 넷 | 조합 깊이 | 정지 FF | 도달 포트 | 검산한 경로 |
  |---|---:|---:|---|---|---|
  | `zero_flag` B | **19 / 19** | **7** | `R0`, `R1` | `instr` | ALU 11셀, RF `U5`·`U6` + `R0`/`R1`, DEC `U0..U3`. `clk`, RF `U0..U4`, DEC `U4..U5`, `U_OBUF_0` 제외 |
  | `clk` F | **2 / 1** | **0** | `R0`, `R1` | 없음 | `CK` 두 핀에서 종료. `Q` 미전개 |
  | `R0` B | **22 / 22** | **6** | `R0`, `R1` | `instr` | `D ← u_rf/n0 ← U3`. RF `U0, U1, U3, U5, U6` + `R0`/`R1`, DEC 6셀, ALU **9셀**(`U6`·`U7`·`U_OBUF_0` 제외) |
  | `R1` B | **21 / 21** | **6** | `R0`, `R1` | `instr` | `D ← u_rf/n1 ← U4`. RF `U2, U4, U5, U6` + `R0`/`R1`, DEC 6셀, ALU **9셀** |
  | `R0` F / `R1` F 각각 | **18 / 17** | **6** | `R0`, `R1` | `zero_flag`, `result_out` | 각 `Q` → `U5`/`U6`·자기 유지 MUX → ALU 11셀 → 양쪽 쓰기 MUX(`U3`/`U4`)·`R0`/`R1`·`U_OBUF_0` |

- **시각화 오버레이 (`apply_cone_overlay` / `strip_cone_overlay`)**:
  - 색상 상수:
    - `CONE_FANIN: Rgba = Rgba::rgb(77, 208, 255)` (`#4dd0ff`, 시안)
    - `CONE_FANOUT: Rgba = Rgba::rgb(255, 170, 51)` (`#ffaa33`, 앰버)
    - `CONE_BOTH: Rgba = Rgba::rgb(208, 112, 255)` (`#d070ff`, 바이올렛)
    - `CONE_SEQ_STOP: Rgba = Rgba::rgb(255, 96, 168)` (`#ff60a8`, 순차 경계 `[FF]`)
  - 동작:
    1. `strip_cone_overlay(scene)` 호출. `!cone.dir.is_active() || scene.module_id != cone.module_id`이면 즉시 반환(빈 레이어 미추가).
    2. `!it.layer.is_overlay() && scene.layer_visible(it.layer)`인 기저 아이템만 순회(**4개 기저 레이어 `BLOCKS`/`PORTS`/`WIRES`/`BUSES`의 가시성을 모두 존중해 숨긴 도형 위에 고아 프레임/선이 남지 않게 함**):
       - `LayerId::BLOCKS` / `LayerId::PORTS`의 `Instance`/`Port`/`Assign`(`DesignRef::Net`)이 콘 집합에 속하면 `try_bounds()`로 `Primitive::Rect { min, max, fill: None, stroke: color, double_border: is_seq_stop }` 생성 (`fill: None`으로 `BoxSurface` 내부 글자 보존).
       - `is_seq_stop`이면 해당 박스 우상단 `(b.max_x, b.min_y)`에 `Primitive::Label { pos, text: "[FF]".into(), anchor: Anchor::Right, color: CONE_SEQ_STOP }` 추가 (`LabelTier::Overlay`로 자동 최상위 배치).
       - `LayerId::WIRES` / `LayerId::BUSES`의 `Primitive::Polyline`이 콘 넷 집합에 속하면 `Primitive::Polyline { points: points.clone(), is_bus: true, stroke: color }` 생성(굵은 이중선/2.5× 선폭으로 경로 강조).
    3. `z_order = 910i32.max(scene.max_base_z().saturating_add(15))`로 `Layer { id: LayerId::LOGIC_CONE, name: "LogicCone".into(), z_order, visible: true, color, opacity: 255 }`를 `scene.layers`에, 생성 아이템 전부를 `design_ref: None`으로 `scene.items`에 직접 추가(`scene.bounds` 불변).

---

#### 3. Track L1-B — RTL ↔ Synthesized Gate-Level Compare 엔진 (`src/schematic/compare.rs`, `tests/rtl_gate_compare.rs`)

- **이름·계층 매칭 규칙 (`CompareMap::build`, `phys::cross_probe::{cuts, plain, strip_bus_bit}` 재사용)**:
  - 대상: `rtl.module(rtl_module)` ↔ `gate.module(gate_module)`. 초기 상태는 `CompareMap::empty(rtl_module, gate_module)`.
  - **인스턴스 매칭 (2패스 — `1 RTL → N Gate` 직접/접두 확정 후 유일 1:1 접미사 결합)**:
    - RTL 인스턴스 맵 구축: `rtl_insts: HashMap<Cow<'_, str>, InstanceId>` (`plain(&r.name)` 키).
    - **Pass 1 (정확 일치 및 첫 계층 세그먼트 일치, 1→N 허용)**:
      - 각 게이트 인스턴스 `g`:
        1. **정확 일치**: `rtl_insts.get(plain(&g.name).as_ref())`
        2. **첫 계층 세그먼트 일치**: **이스케이프된 원문 `&g.name`에서 먼저** `'/'`와 `'.'` 각각의 첫 유효 구분자 위치 `cuts(&g.name, '/').next()`와 `cuts(&g.name, '.').next()` 중 **더 작은 위치(`min`)**를 구한다(`u_alu.u_add/0` → `u_alu` 추출, 이스케이프 문자 건너뜀 유지). 잘라낸 첫 조각 `&g.name[..cut]`을 `plain(...)`으로 정규화한 뒤 `rtl_insts.get(seg.as_ref())` 조회, 없으면 배열 인스턴스 인덱스 제거(`strip_bus_bit(seg.as_ref(), ('[', ']'))`, 예: `u_lane[0]/U1` → `u_lane`)로 조회.
      - 매칭 시 즉시 `rtl_to_gate` / `gate_to_rtl`에 등록.
    - **Pass 2 (미매칭 게이트 대상 양측 유일 1:1 접미사 폴백, `src/phys/cross_probe.rs:51-77` 정합)**:
      - Pass 1에서 매칭되지 않은 게이트 인스턴스들만 순회하며, 원문 `&g.name`의 **마지막 유효 `'/'` 또는 `'.'` 구분자**(`cuts(&g.name, '/').last()`와 `cuts(&g.name, '.').last()` 중 최댓값) 뒤 조각을 `plain(...)`으로 정규화해 `rtl_insts`와 대조한다.
      - 해당 RTL 인스턴스가 **Pass 1 이후에도 아직 비어 있는(`!rtl_to_gate.contains_key(&rtl_ref)`)** 경우에만 후보로 수집한다.
      - 수집이 끝난 뒤, **특정 미점유 RTL 인스턴스에 매칭된 미매칭 게이트 후보가 정확히 1개일 때만** 1:1 결합한다(`a/u_rf`와 `b/u_rf`처럼 모호하거나 이미 `u_rf/U0`로 점유된 RTL에는 절대 오매칭하지 않음).
    - 미매칭 집계: `unmatched_rtl` = `rtl_to_gate`에 없는 RTL 인스턴스 수, `unmatched_gate` = `gate_to_rtl`에 없는 게이트 인스턴스 수.
  - **포트 매칭 (`Port ↔ Port`, 이름 공간 분리)**:
    - 각 게이트 포트 `gp`: `plain(&gp.name)` 정확 일치 우선, 없으면 `strip_bus_bit(&cur, ('[', ']'))` 반복으로 RTL 버스 포트(`instr[0]` → `instr`) 매칭 → `DesignRef::Port(rtl_module, rp.id)` ↔ `DesignRef::Port(gate_module, gp.id)` 양방향 등록.
  - **넷 매칭 (`Net ↔ Net`, 이름 공간 분리)**:
    - 각 게이트 넷 `gn`: `plain(&gn.name)` 정확 일치 우선, 없으면 `strip_bus_bit(&cur, ('[', ']'))` 반복으로 RTL 버스 넷(`op_a[0]` → `op_a`, `alu_result[0]` → `alu_result`) 매칭 → `DesignRef::Net(rtl_module, rn.id)` ↔ `DesignRef::Net(gate_module, gn.id)` 양방향 등록.

- **`CompareSummary` 집계 & `GateKind` 포맷**:
  - `summary_for_rtl(rtl_ref, gate)`는 `gate_matches(rtl_ref)` 중 `DesignRef::Instance(m, id)`만 집계하고, `module_summary(gate)`는 `gate.module(self.gate_module).instances` 전체를 집계한다.
  - 순차 판별: `gate.cell_meta(inst.module_id).is_some_and(|c| c.seq.is_some()) || matches!(gate.module(inst.module_id).kind, ModuleKind::PrimitiveGate(GateKind::Dff))`.
  - `total_area` & `area_cells`: `CellMeta.area`가 `Some(a)`인 셀 개수(`area_cells`)와 합계를 집계해 `area_cells > 0`이면 `Some(sum)`, 없으면 `None`. (부분 Liberty 커버리지 시 Inspector가 `12.345 (3/5 cells)`처럼 알려진 면적 합계임을 명확히 표기한다.)
  - `by_kind`: `GateKind`별 개수(`cell_meta.gate_kind` 우선, 없으면 `PrimitiveGate(k)` → `k`, 그 외 `GateKind::Other`), **개수 내림차순 → `GateKind` 짧은 이름 오름차순**으로 결정적 정렬.
  - `format_breakdown()`: 짧은 라벨(`Dff=>"DFF"`, `Mux=>"MUX"`, `Not=>"INV"`, `And=>"AND"`, `Or=>"OR"`, `Xor=>"XOR"`, `Nand=>"NAND"`, `Nor=>"NOR"`, `Xnor=>"XNOR"`, `Add=>"ADD"`, `Sub=>"SUB"`, `Eq=>"EQ"`, `Cmp=>"CMP"`, `Mem=>"MEM"`, `Other=>"CELL"`)로 `"4 MUX, 2 AND, 2 DFF, 1 INV"` (`AND`가 `DFF`보다 앞) 형태 문자열 반환.
  - **실제 번들 픽스처 기대 수치 (`02_alu_hier.v` ↔ `alu_syn.vg` + `mini_stdcell.lib`)**:
    *(IEEE-754 `f64` 누적 순서로 `u_rf = 20.748000000000005`, 전체 = `42.02800000000002`가 나오므로 테스트에서 수치 단언은 `(area - expected).abs() < 1e-6`, 표시 단언은 `format!("{area:.3}")` 사용)*
    - `u_dec`: `6` gates (`0` seq, `6` comb), area `4.788` (`6/6`), `6 CELL`
    - `u_rf`: `9` gates (`2` seq, `7` comb), area `20.748` (`9/9`), `4 MUX, 2 AND, 2 DFF, 1 INV`
    - `u_alu`: `11` gates (`0` seq, `11` comb), area `15.694` (`11/11`), `3 INV, 3 MUX, 2 CELL, 1 ADD, 1 NAND, 1 XOR`
    - 전체 모듈: `27` gates (`2` seq, `25` comb), area `42.028` (`27/27`), `9 CELL, 7 MUX, 4 INV, 2 AND, 2 DFF, 1 ADD, 1 NAND, 1 XOR`, `unmatched_rtl == 0`, `unmatched_gate == 1` (`U_OBUF_0`), 포트 4/4·최상위 넷 12/12 매칭.

- **1→N Compare 다중 하이라이트 오버레이 (`append_compare_highlights`)**:
  - `COMPARE_HIGHLIGHT: Rgba = Rgba::rgb(255, 214, 0)` (`box_tui::HIGHLIGHT_RGBA`와 동일).
  - `targets`가 비어 있으면 즉시 반환.
  - `!it.layer.is_overlay() && scene.layer_visible(it.layer)`인 아이템 중 `design_ref`가 `targets`에 속하는(**4개 기저 레이어 가시성 모두 존중**):
    - `LayerId::BLOCKS` / `LayerId::PORTS` → `Primitive::Rect { min, max, fill: None, stroke: COMPARE_HIGHLIGHT, double_border: true }`
    - `LayerId::WIRES` / `LayerId::BUSES`의 `Primitive::Polyline` → `Primitive::Polyline { points: points.clone(), is_bus: true, stroke: COMPARE_HIGHLIGHT }`
  - 생성된 아이템이 1개 이상일 때 `scene.layers`에 `LayerId::LOGIC_CONE`이 아직 없으면 `z_order = 910i32.max(scene.max_base_z().saturating_add(15))`로 추가하고, 아이템 전부를 `layer: LayerId::LOGIC_CONE, design_ref: None`으로 `scene.items`에 **추가(기존 9번 콘 항목과 공존)**한다(`scene.bounds` 불변).

---

#### 4. Track L1-C — TUI 통합 (`B`/`F` 콘 + `--compare` Split) & CLI (`src/tui/*`, `src/main.rs`, `tests/tui_cone_compare.rs`)

- **상태 구조 — 단일 진실 원천 (`src/tui/mod.rs`, `src/tui/app.rs`, `src/tui/pnr_session.rs`)**:
  - `ViewerOptions` (`src/tui/mod.rs:77-86`): `pub compare: Option<(Design, ModuleId)>` 추가. 저장소 내 전체 리터럴 4곳(`src/main.rs:575-580,591-596,642-647`, `tests/asic_learning_lab.rs:341-346`)에서 생략 가능한 기본 필드를 `..ViewerOptions::default()`로 대체(`clippy::needless_update` 없이 향후 L2/L3 필드 추가 호환).
  - `CompareState` (`src/tui/app.rs`, `pub use app::CompareState` in `tui/mod.rs`) — 별도 `cone_dir` 중복 필드를 제거하고 `Option<ConeResult>`만 보관:
    ```rust
    #[derive(Debug)]
    pub struct CompareState {
        pub design: Design,
        pub top: ModuleId,
        pub map: CompareMap,
        /// `true` when `App::selected` refers to `compare.design` (Gate pane).
        pub selected_is_gate: bool,
        /// `true` during the middle step of `v` cycling (`Split -> Gate -> RTL -> Split`).
        pub solo_gate: bool,
        /// Active logic cone for the Gate schematic (`None` == `ConeDir::Off`).
        pub cone: Option<ConeResult>,
    }
    ```
  - `App` 추가 필드:
    - `pub cone: Option<ConeResult>` (좌측 RTL 회로도용; `None` == `ConeDir::Off`)
    - `pub compare: Option<CompareState>`
    - 헬퍼 `pub fn cone_dir(&self, is_gate: bool) -> ConeDir`: 해당 `Option<ConeResult>`의 `map_or(ConeDir::Off, |c| c.dir)` 반환(배지와 결과 간 불일치 원천 제거).
  - `App::set_compare(&mut self, gate: Design, gate_top: ModuleId)` (및 `apply_options` 배선):
    - `CompareMap::build(self.rtl(), self.top, &gate, gate_top)` 구축, `self.compare = Some(CompareState { ..., selected_is_gate: false, solo_gate: false, cone: None })`, `self.set_view(ViewMode::Split)`로 즉시 좌측 RTL / 우측 Gate Split 진입.

- **선택 소속(`selected_is_gate`) vs 표시 위치(`is_gate_pane`) 완전 분리**:
  - `pane_view(right)`:
    ```rust
    (ViewMode::Split, false) => ViewMode::Schematic,
    (ViewMode::Split, true) if self.layout.phys.is_some() || self.flow.is_some() => ViewMode::Layout,
    (ViewMode::Split, true) if self.compare.is_some() => ViewMode::Schematic,
    (ViewMode::Split, true) => ViewMode::Pnr,
    (mode, _) => mode,
    ```
  - `pnr_shown()` (`src/tui/pnr_session.rs:231-264`): **`ViewMode::Split` 분기**에만 `&& self.compare.is_none()` 추가(`ViewMode::Pnr` 경로 보존) → P&R 스레드 기동(`app.rs:1133-1144`)과 P&R HUD(`view.rs:201-207`) 동시 차단.
  - `is_gate_pane(&self, right: bool) -> bool`:
    - `ViewMode::Split` → `right && self.compare.is_some() && self.layout.phys.is_none() && self.flow.is_none()`
    - `ViewMode::Schematic` → `!right && self.compare.as_ref().is_some_and(|c| c.solo_gate)`
    - 그 외 → `false`
  - **2×2 대응 매핑 규칙** (`pane_highlight`, `c`, `v` 자동 센터링, `n`/`N` 현재 위치 탐색에 동일 규칙 적용):

    | 표시할 설계 (`is_gate_pane(right)`) | RTL 소속 선택 (`selected_is_gate == false`) | Gate 소속 선택 (`selected_is_gate == true`) |
    |---|---|---|
    | RTL (`false`) | 원본 `Some(sel)` | `cmp.map.rtl_owner(sel)` (0 또는 1개) |
    | Gate (`true`) | `cmp.map.gate_matches(sel)` (0 / 1 / N개) | 원본 `Some(sel)` |

  - **`pane_highlight(&self, right: bool) -> Option<DesignRef>` (`src/tui/view.rs:137-147`)**:
    - 기존 Layout Split `Port → Net` 변환 보존.
    - `self.compare` 활성 시 `(self.is_gate_pane(right), cmp.selected_is_gate)` 패턴 매칭:
      - `(false, false)` | `(true, true)` → `Some(sel)`
      - `(false, true)` → `cmp.map.rtl_owner(sel)`
      - `(true, false)` → `matches = cmp.map.gate_matches(sel)`: `if matches.len() == 1 { Some(matches[0]) } else { None }` (0개·`>= 2`개는 `None`; `>= 2`개는 `append_compare_highlights`가 금색 이중 테두리로 밝게 표시).

- **표시 팬 기반 씬 재구축 & 통합 `LayerId::LOGIC_CONE` 동기화 (STA/SPEF 패닉 방지 + 캐시 정합)**:
  - **표시 팬 매개변수화 (`src/tui/app.rs:581-675`)**:
    - `schematic_rc_for(scene, design, mod_id, prefix)`, `schematic_overlays_for(scene, design, mod_id, path)`를 **표시 팬의 `(design, module_id, path)`**를 받도록 일반화한다(Gate 팬은 `(&cmp.design, cmp.top, &HierarchyPath::default())`, 빈 접두).
    - `put_schematic_pane(right, scene)`가 `is_gate_pane(right)`에 따라 알맞은 `(design, mod_id, path)`로 RC·STA·`sync_cone_layer_on`을 적용하고 `put_scene(right, scene)`을 호출한다.
    - `reapply_schematic_overlays()` 및 `set_show_pg()`는 화면에 표시 중인 **모든** 회로도 팬(`left`, 그리고 Compare Split의 `right`)에 동일 경로를 적용한다(Gate 단독에서 `w`/`t`/`x`/`{`/`}`/`P` 입력 시 RTL top으로 Gate `NetId`를 잘못 인덱싱하는 `len is 12, index is 12` 패닉 원천 제거). 양쪽 팬에 분석을 적용할 때 공유 `sta.schematic_summary`는 기준 팬(단독 Gate면 Gate, Split이면 좌측 RTL) 결과를 보존한다.
  - **통합 9번 레이어 재구성 (`sync_cone_layer(&mut self, right: bool)`)**:
    - 선택 변경·`B`/`F`·`Esc`·`P`·`v`·`1-9` 가시성 토글·STA/SPEF 갱신 모두 동일한 2단계 순서를 수행:
      1. 해당 팬에 활성 콘(`Some(cone)`)이 있으면 `apply_cone_overlay(&mut scene, cone)`, 없으면 `strip_cone_overlay(&mut scene)`.
      2. `is_gate_pane(right)`이고 `self.selected`가 RTL 소속(`!selected_is_gate`)이며 `gate_matches.len() >= 2`이면 `append_compare_highlights(&mut scene, matches)`.
    - 씬이 변경된 팬에 **`self.touch(right)`**를 호출해 `scene_gen`을 올린다(`u_alu` → `u_rf`처럼 1→N에서 다른 1→N으로 바꿀 때 `pane_highlight(true)`가 연속 `None`이어도 `GfxSurface` 캐시가 즉시 갱신됨).
  - **물리 재질의 없는 Inspector 갱신**:
    - `bump_overlay()` (`app.rs:457-460`)는 `self.layout.last_query = None`을 동반하므로 **선택·콘 전용 갱신에서는 호출하지 않는다**.
    - 대신 `overlay_gen`만 증가시키는 내부 헬퍼(`bump_inspector_overlay()`)를 사용해, 같은 항목에서 `B`/`F`/`Esc`를 눌러도 물리 뷰포트 재질의 없이 Inspector 스크롤 위치를 유지한 채 `Logic Cone` 섹션만 갱신한다.
  - **통일된 선택 진입점 `select_ref(target: Option<DesignRef>, is_gate: bool)`**:
    - 마우스 클릭(`input.rs:391-397`, `is_gate_pane(right)` 전달), `n`/`N`(`input.rs:481-515`, `is_gate_pane(right)` 기준 현재 위치 매칭 및 전달), `goto`(`app.rs:997-1014`), `go_up`(`app.rs:1238-1244`, 부모 인스턴스 참조를 `goto`에 한 번에 전달해 콘 조기 소실 방지), **물리 검색(`src/tui/search.rs:183-186`, `select_ref(Some(target), false)`)** 전부를 단일 `select_ref`로 통일한다.
    - 새 `target`이 활성 회로도 팬의 현재 모듈 소속 `Instance`/`Port`/`Net`이 아니면(예: 미매칭 `PhysicalCell`/`PhysicalNet` 검색, 모듈 이동) 해당 팬의 이전 콘을 정리(`None`)한다.
    - 활성 콘이 켜져 있으면 새 시드(`Some(sel)`)로 즉시 `compute_cone`을 재계산하고, 화면에 보이는 회로도 팬에 `sync_cone_layer` + `touch(right)`를 수행한다.

- **키 입력 · `c` · `v` · `1-9` · `goto` · `reload` · SVG (`src/tui/input.rs`, `app.rs`, `search.rs`)**:
  - `KeyCode::Char('B')` / `KeyCode::Char('F')`: 비반복(`repeats` 미포함), `pane_view(right) == ViewMode::Schematic`일 때 `toggle_cone(right, fanin)`.
    - 현재 팬의 유효 시드(2×2 표 기준으로 해당 팬에 대응하는 단일 `DesignRef`, 0개나 1→N 모호 선택이면 없음)가 없을 때: 이미 콘이 켜져 있으면 끄고, 꺼져 있으면 `self.status = "Select an instance, port, or net first".to_string();`.
    - 시드 있음: `next_dir = cur_dir.toggle_fanin()` / `toggle_fanout()`. `Off`면 `cone = None`, 활성이면 `compute_cone(design, mod_id, seed, next_dir, self.show_pg)` 저장 → `sync_cone_layer(right)` + `touch(right)` + `bump_inspector_overlay()` + 상태바(`Logic cone: Fanin (N cells, depth D)` / `Fanout ...` / `In A / Out B cells` / `off`).
  - `KeyCode::Char('v')` (`cycle_view`):
    - `self.compare.is_some()`: `Split → (solo_gate=true, Schematic) → (solo_gate=false, Schematic) → (solo_gate=false, Split)` 순환.
    - 같은 `ViewMode::Schematic`이 연속되는 `Gate 단독 → RTL 단독` 전환에서도 `solo_gate` 변경 후 반드시 좌측 씬을 재구축(`show_module()`)한다. 전환 후 자동 센터링(`app.rs:1110-1129`)도 무조건 원본 `self.selected` 대신 2×2 표로 새 표시 팬의 대응 대상(합집합 `Aabb`)을 구해 이동한다.
  - `KeyCode::Char('c')`:
    - Compare Split(`self.view_mode == ViewMode::Split && self.compare.is_some()`): 반대 팬 `target_right = !right`에 2×2 표를 적용한다.
    - `target_right`가 RTL이고 `rtl_owner(sel)`이 최상위 RTL(`self.top`) 소속인데 현재 좌측 RTL이 하위 모듈(`!self.path.is_empty()`)에 들어가 있으면 `self.path.clear(); self.rebuild_schematic();`로 최상위로 복귀해 소유자를 표시한다.
    - 대응 참조들의 `try_bounds()` 합집합 `Aabb`를 구해 `record(false)` + `place`를 1회 실행한다. 실제 대응이 없을 때만 `"No match in opposite pane"`을 표시한다.
  - `KeyCode::Esc`: `self.ruler.is_some()`이면 기존처럼 ruler 해제; 아니면 `clear_selection_and_cones()`로 선택·양쪽 콘·9번 오버레이 일괄 해제 + 변경된 팬 `touch` + `bump_inspector_overlay()`.
  - `1`–`9` (`toggle_layer`, `input.rs:437-462`):
    - Compare Split(양쪽 모두 회로도)에서는 공용 `schematic_layers` 토글을 **좌우 두 회로도 씬에 동시 적용**한다.
    - 선택한 인덱스가 `LayerId::LOGIC_CONE`이면 활성 팬의 콘을 해제한 뒤 `sync_cone_layer`를 호출해(RTL 1→N 선택 중이면 금색 강조는 복원) 정리한다.
    - `BLOCKS | PORTS | WIRES | BUSES` 중 어느 하나라도 토글되면 영향받은 회로도 팬마다 `sync_cone_layer` + `touch`를 재실행한다.
    - *(참고: 숫자키는 `scene.layers` 목록 위치 기반이며, 다수 분석 레이어가 공존해도 `B`/`F`로 콘을 항상 직접 토글할 수 있다.)*
  - `goto` (`app.rs:997-1014`): 일반 검색(`/`)·계층 트리는 RTL 기준이다. Gate 단독(`solo_gate == true`) 상태에서 호출되면 `solo_gate = false` + `ViewMode::Split`으로 전환하고 좌측 RTL 캔버스에 포커스를 둔 뒤 `select_ref(target, false)`를 실행한다.
  - `drill_down` (`Enter`): `selected_is_gate == true`이면 `cmp.design` 기준 리프 안내 반환(`self.rtl()` 잘못 인덱싱 금지; 사용자 모듈을 리프라고 오표기하지 않음).
  - `reload` (`--watch`, `app.rs:1029-1106`): 성공 시 새 RTL `top`/`path` 결정 → `CompareState`가 있으면 `CompareMap::build(&design, top, &cmp.design, cmp.top)` 재구축 → 양쪽 콘(`self.cone = None`, `cmp.cone = None`)·선택(`self.selected = None`, `cmp.selected_is_gate = false`)·검색 캐시·`inspector_cache` 모두 정리 후 `relayout`. 오류/진단 발생 시 기존 화면 그대로 유지. (Gate 설계 자체는 시작 시 읽은 버전을 유지한다.)
  - `export` (`e`, `app.rs:1261-1282`):
    - 비-Compare 모드(일반 Schematic, P&R, Layout, Layout Split): 기존 `<stem>.svg` 경로 **100% 불변**.
    - Compare 모드(`self.compare.is_some()`): `is_gate_pane(right)`가 참이면 `<stem>.gate.svg`, 거짓이면 `<stem>.rtl.svg`로 저장해 좌우 연속 `e` 입력 시 `alu_top.svg` 덮어쓰기를 방지한다.

- **상단 배지 · Inspector · 도움말 (`src/tui/view.rs`, `inspector.rs`, `modals.rs`)**:
  - **`top_line()` (`src/tui/view.rs:248-283`)**:
    - 모듈 제목: `is_gate_pane(false) && self.view_mode == ViewMode::Schematic`(Gate 단독)일 때 RTL `breadcrumb()` 대신 Gate 모듈명(`cmp.design.module(cmp.top).name`) 표시.
    - 뷰 태그: Compare Split → `" ─ [Compare] "`, Gate 단독 → `" ─ [Gate] "`, 나머지 기존 동일.
    - 콘 배지(`show_pg` 뒤, `Zoom:` 앞): 활성 팬의 `cone_dir(self.is_gate_pane(right)).badge()`가 `Some(b)`일 때만 ` ─ [Cone: In]`(Cyan bold) / ` ─ [Cone: Out]`(Yellow bold) / ` ─ [Cone: In+Out]`(Magenta bold) 출력(`Off` 시 출력 0자 → 기존 테스트 불변).
    - `canvas_block()` 제목: Compare 모드일 때 `" <mod> [RTL] "` / `" <mod> [Gate] "` 구분 표기.
    - `status_line()`: Compare 모드에서 `COMPARE_LEGEND` 사용(기존 4개 범례 불변).
  - **`Inspector` (`src/tui/inspector.rs`)**:
    - `let inspect_gate = self.compare.as_ref().is_some_and(|c| if self.selected.is_some() { c.selected_is_gate } else { self.is_gate_pane(self.right_active()) });`
    - `InspectorKey = (Option<DesignRef>, bool /* inspect_gate */, HierarchyPath, u64 /* overview_gen */, u64 /* overlay_gen */)`.
    - `same_item` 비교(`inspector.rs:61-62`): **`(k.0, k.1, &k.2, k.3) == (key.0, key.1, &key.2, key.3)`** 4항목으로 갱신해 `overview_gen` 및 RTL↔Gate 소속 전환을 모두 감지하면서 같은 항목의 콘 토글 시 스크롤 위치를 보존한다.
    - 공통 조회 헬퍼 `inspected_design(&self, inspect_gate: bool) -> (&Design, ModuleId, bool /* is_top */)`를 만들어 **`item_lines`, `rc_lines`, `sta_target`, `net_pins`, `hier_prefix_by`, `hier_name`, `cell_pin`, `m == top`** 판별(`inspector.rs:95-109,153-199,210-241,264-271,354-364,387-469`) 전부가 일관된 설계를 조회하게 한다(Gate 선택 시 `NetId(12)` 등의 `net_pins` 인덱스 패닉 원천 제거, Gate 단독 무선택 개요에 Gate 모듈 정보 표시).
    - `cone_lines()`: 활성 팬(또는 선택 소속 팬)의 `Option<ConeResult>`가 `Some(cone)`일 때 `Logic Cone` 섹션(Fanin/Fanout 셀·넷 수, 조합 깊이, 순차 경계 `[FF]` 수·이름, 도달 포트) 추가.
    - `compare_lines()`: `CompareState`가 있을 때 RTL 인스턴스 선택 시 `Compare (RTL → Gate)` (`Matched: N gates (S seq, C comb)`, `Area: {:.3}` — 부분 커버리지 시 `({area_cells}/{gate_count} cells)` 병기, `Gates` breakdown), Gate 선택 시 `Compare (Gate → RTL)` (`Mapped RTL: u_alu` 또는 `unmatched`), 모듈 개요 시 전체 게이트 집계 추가.
  - **`HELP` (`src/tui/modals.rs:19-61`)**:
    - 41행 → **42행**, 폭 `66` 유지(내부 64열).
    - 인덱스 `26`(`m` `25` 뒤·`P` `27` 앞)에 `("B / F", "Schematic: toggle fanin / fanout logic cone")` 삽입(`19 + 43 = 62 <= 64`).
    - `tests/tui_labels.rs:143`의 정확 행 차 단언을 `40 → 41`로 1줄 갱신(후속 `L2-C`는 `44`, `L3-B`는 비-Lab `44` / Lab `45` 유지).

- **CLI (`src/main.rs:45-67, 560-598, 642-647`)**:
  - `ViewArgs`에 `--compare <PATH>...` (`num_args = 1..`) 및 `--compare-top <MOD>` 추가(기본 명령 및 `sililand schematic` 공유; `pnr`/`layout`/`flow`/`export`에는 미노출).
  - `open(view: ViewArgs)` **선제 검증 (STA/SPEF·주 설계 로드보다 먼저 실행)**:
    1. 주 입력이 레이아웃(`layout_file(&view.load).is_some()`)이면 `("--compare", !view.compare.is_empty())`, `("--compare-top", view.compare_top.is_some())` 거부.
    2. `view.compare.is_empty() && view.compare_top.is_some()`이면 `--compare-top` 거부.
    3. `view.compare.iter().any(|p| is_layout(p))`이면 `"--compare takes a Verilog or Yosys JSON netlist, not a physical layout (use `sililand layout <FILE> --rtl <RTL>`)"` 오류 반환.
    4. **엄격한 `--compare` 넷리스트 로드 (`load_compare_design`)**:
       - `.json` 파일이 포함됐는데 경로가 2개 이상이면 `"--compare accepts a single Yosys JSON netlist file (cannot mix with other files)"` 오류 반환(단독 `.json`만 Yosys 로더 사용).
       - 디렉터리·명시적 Verilog 파일에 새 확장자 화이트리스트를 두지 않고 기존 `LoadConfig { paths: view.compare, top: view.compare_top.clone(), include_dirs: view.load.include_dirs.clone(), defines: view.load.defines.clone(), yosys: false, lib: view.load.lib.clone() }.load()?`로 로드하되, **`gate.diagnostics`에 파싱 오류가 1건이라도 있으면**(예: `alu_syn.vg`에 `mini_stdcell.lib`나 잘못된 파일 혼입) 실패 파일·진단 내용을 포함한 비교 입력 오류로 실패한다(`src/main.rs:849-855`의 주 입력 경고 정책은 유지).
    5. **`gate_top` 결정**:
       - `--compare-top` 지정 시: 파서가 검증한 top(`gate.primary_top()`).
       - 미지정 시: 라이브러리 리프를 제외하고 `gate.top_modules` 또는 `ModuleKind::UserModule` 중에서 `m.name == rtl_top_name`인 설계 모듈을 먼저 찾고(`Design::find_module`은 Liberty 셀 리프까지 검색하므로 직접 필터링), 없으면 `gate.primary_top()` 폴백 → `ViewerOptions { show_pg: view.show_pg, sta, spef, compare: Some((gate, gate_top)), ..ViewerOptions::default() }`.

---

#### 5. Wave L1.2 — 통합 E2E 검증 · `README.md` 갱신 · 릴리스 게이트 (`main`, Orchestrator)

- **통합 E2E 테스트 (`tests/l1_cone_compare_e2e.rs`)** — **씬 데이터 검증과 버퍼 픽셀 검증을 명확히 분리**:
  1. **실제 `alu_syn.vg` + `mini_stdcell.lib` Logic Cone E2E (`BoxSurface` & `HalfBlockSurface`)**:
     - `zero_flag` 포트 선택 후 `B` 입력:
       - **데이터/씬 검증**: `[Cone: In]` 배지, `app.cone` 19셀/19넷·깊이 7·`R0`/`R1` 정지·`clk` 미포함, `LayerId::LOGIC_CONE` z=910·`design_ref: None`·`[FF]` 라벨 2건, Inspector `Logic Cone` 섹션 확인.
       - **버퍼 검증**: `BoxSurface`에 디밍 없는 시안(`Rgb(77, 208, 255)`) 셀 출력, `LabelMode::All` + 마커가 뷰포트 내에 들어오는 카메라에서 버퍼 텍스트 `"[FF]"` 존재 확인; `HalfBlockSurface`에서 전경 또는 배경(`fg == cyan || bg == cyan`) 색상 확인.
     - `F` 추가 입력 → `[Cone: In+Out]`, `Esc` → 콘·선택·`LOGIC_CONE` 레이어 완전 제거.
     - `P` 토글(`show_pg = true`) 후에도 `zero_flag` B가 19셀/19넷을 유지함을 검증.
  2. **실제 `02_alu_hier.v` ↔ `alu_syn.vg` + `mini_stdcell.lib` Compare Split E2E**:
     - `ViewerOptions { compare: Some((gate, gate_top)), ..ViewerOptions::default() }`로 `App` 기동 → `ViewMode::Split`, `[Compare]` 상단 표시, P&R HUD 미표시.
     - 좌측 `u_alu` 클릭 → **씬 검증**: 우측 `LayerId::LOGIC_CONE`에 11개 `u_alu/*` 게이트 범위와 일치하는 금색(`Rgb(255, 214, 0)`) `double_border` `Rect` 11건 생성; **버퍼 검증**: `BoxSurface`에 금색 이중 테두리 셀 출력; Inspector `11 gates (0 seq, 11 comb)`·`15.694`·`ADD`/`MUX`/`INV`; `c` 입력 시 우측 카메라가 11개 게이트 합집합 중심으로 이동.
     - 이어서 좌측 `u_rf` 클릭(1→N에서 다른 1→N으로 전환) → 우측 `scene_gen` 증가 및 9개 `u_rf/*` 금색 프레임으로 교체 검증.
     - 우측 `u_rf/U_REG_0` 및 내부 넷 `NetId(12)`(`\u_rf/regs[0][0]`) 클릭 → 좌측 `u_rf` 네이티브 하이라이트 + Inspector `DFFR_X1`/`Area 5.320`/`Seq FlipFlop`/`Mapped RTL u_rf` 및 `net_pins` 패닉 0건; `c` 입력 시 좌측 카메라 `u_rf` 중심 이동.
     - 우측 포커스 `zero_flag` 선택 후 `B` 입력 → 우측 Gate 콘과 좌측 Compare 공존.
     - `v` 3회 순환(`Split → Gate → RTL → Split`): 단독 Gate에서 `alu.spef` / `alu_timing.rpt`(`w`/`t`) 적용 시 패닉 0건, 단독 Gate 무선택 시 Gate 개요·제목 표시, `e` 내보내기 시 `<mod>.rtl.svg` / `<mod>.gate.svg` 분리 저장(`CARGO_TARGET_TMPDIR`) 검증.
  3. **CLI 서브프로세스 검증**:
     - `sililand --help` / `schematic --help`에서 옵션 토큰 경계를 구분(`--compare `와 `--compare-top ` 분리 카운트해 중복 집계 방지)해 각 1회 노출, `pnr`/`layout`/`flow`/`export`에는 0회 노출.
     - 잘못된 조합(`sample_chip.gds --compare alu_syn.vg`, `02_alu_hier.v --compare-top alu_top`, `02_alu_hier.v --compare sample_chip.gds`, `02_alu_hier.v --compare alu_syn.vg mini_stdcell.lib`, `02_alu_hier.v --compare alu_syn.vg 01_alu_gates.json`) 비정상 종료 + 명확한 오류 메시지 검증.
- **`README.md` 갱신**:
  - `Features`에 Fanin/Fanout 로직 콘(`B`/`F`) 및 RTL ↔ 게이트레벨 비교 Split(`--compare`) 추가.
  - `Keybindings` 표(`README.md:199-240`)에 `B / F` 행(`m` 뒤·`P` 앞) 1줄 추가해 `modals.rs::HELP`와 동기화하고, Compare 모드의 `c`(반대 팬 대응 합집합 중앙 이동)·`v`(`Split → Gate → RTL → Split`)·`e`(`<mod>.rtl.svg` / `<mod>.gate.svg`) 예외 동작을 해당 행(`README.md:217-218,226-227,236`)에 간결히 병기한다.
  - CLI 사용 예시(`sililand fixtures/verilog/02_alu_hier.v --compare fixtures/synopsys/alu_syn.vg --lib fixtures/synopsys/mini_stdcell.lib`) 추가.
- **최종 게이트**:
  - `cargo fmt --check`
  - `cargo clippy --locked --all-targets -- -D warnings`
  - `cargo test --locked`
  - `cargo bench --locked --no-run`

---

### 2.2 파일 소유권 표 (Wave L1.1 파일 중복 = ∅)

| 단계 / 트랙 | 브랜치 | 독점 소유 파일 | 읽기 전용 참조 |
|---|---|---|---|
| **L1.0** (Quick Wins + 계약 고정) | `main` | `src/phys/flow.rs`, `Cargo.toml`, `.github/workflows/release.yml`, `src/scene.rs`, `src/render/box_tui.rs`, `src/schematic/mod.rs`, `src/schematic/cone.rs` *(계약 스텁)*, `src/schematic/compare.rs` *(계약 스텁)* | 전체 코드베이스 |
| **Track L1-A** (Logic Cone 엔진) | `feat/l1-logic-cone` | `src/schematic/cone.rs`, `tests/logic_cone.rs` | `src/ir.rs`, `src/scene.rs`, `src/schematic/{mod,route}.rs`, `src/render/box_tui.rs`, `fixtures/verilog/02_alu_hier.v`, `fixtures/synopsys/{alu_syn.vg,mini_stdcell.lib}`, `fixtures/yosys/{01_alu_gates.json,02_counter_rtl.json}` |
| **Track L1-B** (RTL ↔ Gate Compare 엔진) | `feat/l1-rtl-gate-compare` | `src/schematic/compare.rs`, `tests/rtl_gate_compare.rs` | `src/ir.rs`, `src/scene.rs`, `src/phys/cross_probe.rs`, `src/schematic/mod.rs`, `fixtures/verilog/02_alu_hier.v`, `fixtures/synopsys/{alu_syn.vg,mini_stdcell.lib}` |
| **Track L1-C** (TUI `B`/`F` + `--compare` + CLI) | `feat/l1-tui-cone-compare` | `src/tui/mod.rs`, `src/tui/app.rs`, `src/tui/input.rs`, `src/tui/search.rs`, `src/tui/view.rs`, `src/tui/inspector.rs`, `src/tui/modals.rs`, `src/tui/pnr_session.rs`, `src/main.rs`, `tests/tui_cone_compare.rs`, `tests/tui_labels.rs` *(143행 `40 → 41`)*, `tests/asic_learning_lab.rs` *(341-346행 `..ViewerOptions::default()`)* | `src/schematic/{mod,cone,compare}.rs`, `src/scene.rs`, `src/ir.rs`, `tests/cli_validation.rs`, `tests/synopsys_tui.rs`, `tests/tui_{sta,spef_rc,drc,smooth_camera,integration}.rs`, `tests/phase4_integration.rs` |
| **Wave L1.2** (통합 · E2E · 문서) | `main` | `tests/l1_cone_compare_e2e.rs`, `README.md` *(병합 보정 시만 최소 수정)* | 전 트랙 병합 결과, `fixtures/verilog/02_alu_hier.v`, `fixtures/synopsys/{alu_syn.vg,mini_stdcell.lib,alu.spef,alu_timing.rpt}` |

- **Wave L1.1 교집합 검증**: A(2파일) ∩ B(2파일) = ∅, A ∩ C(12파일) = ∅, B ∩ C = ∅ (합집합 **16파일**, 겹침 0건).
- **트랙별 독립 검증 경계**:
  - `L1-A`: `ir.rs`·`scene.rs`만으로 0–1 BFS와 오버레이를 완전 검증(B 불필요).
  - `L1-B`: 사전에 투입한 식별 가능한 9번 레이어 도형 위에 `append_compare_highlights`를 호출해 공존 검증(A 완성본 불필요; 실제 콘 프레임과의 결합은 L1.2에서 검증).
  - `L1-C`: 합성 `CompareMap`으로 `CtxSpy` 양방향 하이라이트(`1:1`, `1:N`→`None`, 역방향)·`c`/`v`·`selected_is_gate`·단독 Gate STA/SPEF/Inspector를 검증하고, L1.0 스텁 콘으로는 배지·시드·레이어·해제·`search`/`reload` 정리를 검증한다(실제 19셀·11프레임·면적은 L1.2에서 검증).

> **워커 위생 규칙 (전 단계 필수)**: 모든 Orchestrator와 트랙 워커는 작업 디렉터리·임시 경로·worktree 어디서도 **`rm -rf`를 절대 실행하지 않는다 (NEVER run `rm -rf`)**. 임시 테스트 파일은 **`CARGO_TARGET_TMPDIR`**(`env!("CARGO_TARGET_TMPDIR")` 또는 PID 태그 파일 후 `fs::remove_file`)만 사용한다(`tempfile` 크레이트는 `Cargo.toml`/`Cargo.lock`에 없으므로 추가 금지).

---

### 2.3 3단계 실행 흐름

```text
[L1.0 Quick Wins + LayerId + BoxSurface 톤 + 공용 계약 고정 (main, Orchestrator)]
  - src/phys/flow.rs: tcl_outputs 단일 fs::read_dir + 후행 관측 시 빈 선행 DEF 1회 보완 (Floorplan->Place->Cts->Route->Gds)
  - Cargo.toml: 중복 homepage 제거
  - .github/workflows/release.yml: Node 24 액션 3종(5곳) 핀 SHA 갱신 + mlugg/setup-zig → 공식 Zig 0.13.0 SHA-256 직접 설치 (Node 20 액션 0건)
  - src/scene.rs: LayerId::LOGIC_CONE = LayerId(9), is_pnr(10..=18), is_layout, is_overlay(5..=9)
  - src/render/box_tui.rs: is_overlay() Tone::Normal 정합 (pixel.rs/labels.rs와 일치)
  - src/schematic/{mod,cone,compare}.rs: 공개 API 동결(CompareMap Default 미파생, CompareSummary.area_cells) + 경고 0건 최소 스텁
  - 게이트(fmt / clippy --locked -D warnings / test --locked / bench --locked --no-run) 통과 후 분기
        │
        ├──▶ [Wave L1.1 / Track L1-A] feat/l1-logic-cone        (src/schematic/cone.rs, tests/logic_cone.rs)
        ├──▶ [Wave L1.1 / Track L1-B] feat/l1-rtl-gate-compare  (src/schematic/compare.rs, tests/rtl_gate_compare.rs)
        └──▶ [Wave L1.1 / Track L1-C] feat/l1-tui-cone-compare  (src/tui/* + search.rs, src/main.rs, tests/tui_cone_compare.rs, 2개 기존 테스트 정합)
        │
        ▼ (3개 브랜치 main 순차 병합 + cargo test --locked 통과)
[Wave L1.2 통합 E2E · README · 릴리스 게이트 (main, Orchestrator)]
  - tests/l1_cone_compare_e2e.rs: 실제 픽스처 E2E (씬/버퍼 분리 검증, B/F 콘, Compare 1->11 & 1->9 & 1->1, c/v/e SVG 분리, 단독 Gate STA/SPEF, CLI 토큰·거부)
  - README.md: Features, --compare 예시, Keybindings(B / F 행 및 Compare c/v/e 노트)
  - 최종 게이트: fmt + clippy(--locked -D warnings) + test(--locked) + bench(--locked --no-run)
```

---

## 3. 가드·과설계 감사 반영 (Added Guards & Left Out)

### Added Guards

| Guard | 일상적 사용에서 도달하는 조건 | 사용자가 보는 결과 |
|---|---|---|
| `flow.rs::tcl_outputs` 단일 `fs::read_dir` + 빈 선행 DEF 1회 보완 *(관측 결함 — `tests/flow_synopsys.rs:153`)* | Synopsys/OpenROAD Tcl 셸이 `route.def`와 `*.gds`를 순서대로 `rename`할 때 폴링 스캔이 겹침 | 후행 단계가 보인 같은 스캔에서 이미 게시된 선행 DEF를 놓치지 않고 `Floorplan → Place → Cts → Route → Gds` 순으로 보고함 |
| `.github/workflows/release.yml` Zig SHA-256 검증 & Node 24 액션 핀 | 릴리스 워크플로의 Ubuntu 정적 Linux musl 빌드 및 아티팩트/릴리스 발행 | Node 20 액션 0건을 달성하고, 해시 불일치 산출물·Zig 바이너리 배포를 차단함 |
| `box_tui.rs:216` 오버레이 `Tone::Normal` 유지 | 기본 `BoxSurface`에서 노드를 선택한 채 `B`/`F` 로직 콘 또는 Compare 다중 하이라이트를 볼 때 | 선택 외 회로가 어두워져도 `LOGIC_CONE` 프레임·와이어·`[FF]` 마커와 금색 Compare 프레임이 선명한 원색을 유지함 |
| PG/내부 공급 & 클록 핀(`is_clock`/`C`/`CLK`/`CK`) 선행 분류 + 순차 정지 (`cone.rs`) | `alu_syn.vg` + `mini_stdcell.lib`(`P` 켬 포함) 또는 Yosys `$dff`/`$_DFF_P_`에서 `B`/`F`를 추적할 때 | 전원 레일(`VDD`/`VSS`)이나 클록 트리로 논리 콘이 새지 않고 순차 경계 `[FF]`에서 정확히 멈춤 |
| 0–1 BFS `net_dist` / `cell_expanded` / `assign_expanded` (`cone.rs`) | `02_alu_hier.v`(`u_rf ↔ u_alu`) 또는 자기 피드백 레지스터(`U_REG_0 → U3 → U_REG_0`) 회로에서 콘을 켤 때 | 피드백 루프가 무한 순회 없이 $O(V + E)$로 종료되고 최단 조합 깊이와 자기 피드백 `[FF]` 정지가 정확히 보고됨 |
| `CompareMap` 2패스 매칭(1패스 exact/최소 첫 구분자 → 2패스 양측 유일 미점유 접미사) (`compare.rs`) | `u_alu.u_add/0` 혼합 구분자 또는 `a/u_rf`·`b/u_rf` 같은 동일 접미사 게이트를 비교할 때 | 모호한 셀은 미매칭으로 남고 다른 RTL 블록을 잘못 강조하지 않음 |
| `CompareState.selected_is_gate` vs `is_gate_pane(right)` 분리 + 표시 팬 STA/SPEF + 선택 소속 Inspector 전 헬퍼 (`app.rs`, `view.rs`, `inspector.rs`) | `--compare` Split 또는 단독 Gate(`v`)에서 게이트 셀·`NetId(12)` 클릭, `n`/`N`, `c`, `w`/`t`/`x`, `Enter` 실행 시 | 두 `Design`의 같은 숫자 ID(`ModuleId(0)`, `Port(0,0)`, `NetId(12)`) 충돌로 인한 인덱스 패닉과 잘못된 메타 표시를 원천 차단함 |
| 통합 `sync_cone_layer` + 4대 기저 레이어 가시성 검사 + `touch(right)` + Inspector 전용 `overlay_gen` (`app.rs`, `input.rs`) | Compare Split에서 1→N 선택 전환, `1-9` 레이어 숨김/복원, `B`/`F`·`Esc` 토글 시 | 숨긴 도형 위에 고아 프레임/선이 남지 않고, `GfxSurface`가 1→N 전환을 즉시 다시 그리며, 물리 레이아웃을 불필요하게 재질의하지 않음 |
| `pnr_shown()` `Split` 분기 `&& self.compare.is_none()` (`pnr_session.rs`) | `--compare` Split 뷰로 앱을 열었을 때 | 우측 팬이 P&R 스레드/HUD로 덮어씌워지지 않고 합성 게이트 회로도를 유지함 |
| 물리 `search.rs` → `select_ref` 통일 & 성공 `reload` 시 양쪽 콘·선택 정리 (`search.rs`, `app.rs`) | 콘이 켜진 상태에서 `/` 물리 검색 또는 `--watch` 주 파일 저장 시 | 이전 콘·금색 프레임 잔상이 남지 않고 재로드 실패 시 기존 화면을 보존함 |
| CLI `--compare` / `--compare-top` 선제 거부 + 혼합 JSON·파싱 실패 진단 거부 (`main.rs`) | 레이아웃 파일에 `--compare`, 고아 `--compare-top`, `--compare`에 `.gds`/`.lib` 혼입 시 | STA/SPEF 로드 전 또는 비교 진입 전에 실패 원인을 한 줄로 출력하고 종료함 |

### Left Out, and the Result

- **하위 `UserModule` 내부를 가로지르는 계층 관통 로직 콘**: 콘은 현재 표시된 `Module` 내부 그래프만 추적한다. 하위 모듈 내부 경로를 보려면 `Enter`로 드릴다운한 뒤 `B`/`F`를 누른다.
- **`RenderSurface::render` 다중 선택(`&[DesignRef]`) 시그니처 변경**: 5개 렌더 서피스·외부 API 깨짐을 피하기 위해 `highlight: Option<DesignRef>`를 유지한다. 1→1 매칭은 네이티브 하이라이트를 쓰고, 1→N Compare 매칭은 `LayerId::LOGIC_CONE` 금색 이중 테두리 오버레이로 표시한다.
- **형식 동치 검증(SAT/BDD) 및 구조 동형 매칭**: `CompareMap`은 이름·계층 규칙(`cuts`, `plain`, `strip_bus_bit`)으로만 대응시킨다. 계층 접두사가 없는 최상위 글루 셀(`U_OBUF_0`)이나 리타이밍으로 이름이 바뀐 셀은 미매칭(`unmatched_gate`)으로 표시된다.
- **신규 공개 `ViewMode` 변형(`ViewMode::Compare` / `ViewMode::Gate`)**: `CompareState.solo_gate`로 처리해 공개 `enum ViewMode`를 4변형 그대로 유지한다. 단독 Gate 보기 중 `app.view_mode()`는 `ViewMode::Schematic`이며 상단 바 `[Gate]`와 `app.compare`로 구분한다.
- **우측 Gate 팬 독립 검색/계층 드릴다운 및 `--watch`의 `--compare` 파일 감시**: 우측 Compare 팬은 지정된 게이트 최상위 모듈(`--compare-top` 또는 RTL top 동명 비리프 모듈)을 고정 표시하고, `--watch`는 주 RTL 변경 시 재로드하며 `CompareMap`을 재구축한다(게이트 설계는 시작 시 읽은 버전을 유지).
- **CLI `--cone` 플래그·`export --compare` 및 인위적 콘 노드/깊이 상한**: 로직 콘은 인터랙티브(`B`/`F`) 전용이며 활성 상태에서 `e`를 누르면 `LayerId::LOGIC_CONE`이 그대로 SVG에 포함된다(비-Compare는 `<stem>.svg`, Compare는 `<stem>.rtl.svg` / `<stem>.gate.svg`). 0–1 BFS는 $O(V + E)$이므로 요청되지 않은 깊이·노드 상한을 두지 않는다.
- **신규 Cargo 의존성(`tempfile` 등) 및 `ModuleId: Default`**: 런타임·개발 의존성 추가 0건을 유지하고 `ModuleId`에 `Default`를 추가하지 않는다.

---

## 4. 트랙별 워커 Brief

### Brief L1.0 — Orchestrator (`main`, Wave L1.1 분기 전 선행 1커밋)
```text
Goal: Land Quick Wins 1 (single-pass `tcl_outputs` with empty predecessor DEF backfill, redundant `Cargo.toml` homepage removal, 0 Node-20 actions in `release.yml` via 3 Node-24 SHA pins + direct SHA-256-verified Zig 0.13.0 install), add `LayerId::LOGIC_CONE = LayerId(9)` with clean `is_pnr`/`is_layout`/`is_overlay` bounds, align `box_tui.rs` overlay tone with pixel surfaces, and freeze the public `schematic::{cone, compare}` contract stubs (without `Default` on `CompareMap`) so Tracks L1-A, L1-B, and L1-C build and test independently with zero file overlap.
Size: core about 210 lines; stop and report if new/rewritten product code reaches 630 lines
Don't: add any Cargo dependency; add `Default` to `ModuleId` or `CompareMap`; change `size_of::<SceneItem>()` (> 64 B), `size_of::<Primitive>()` (> 48 B), or `RenderSurface::render`; implement full BFS cone traversal or full CompareMap matching in L1.0; touch `src/tui/*` or `src/main.rs`; add `#[allow(dead_code)]`; NEVER run `rm -rf`
Done when:
  - `src/phys/flow.rs::tcl_outputs` uses a single `fs::read_dir(dir)` pass collecting `floorplan.def`/`place.def`/`cts.def`/`route.def` and newest `gds`/`gds2`/`gdsii`/`oas`/`oasis` (preserving lowercase `extension()`, directory skip, and `modified()` tie-break), checks only earlier empty DEF slots once when a later stage is observed, and emits in canonical `Floorplan -> Place -> Cts -> Route -> Gds` order.
  - `Cargo.toml` removes redundant `homepage = "https://github.com/BiteFoundry/sililand"`.
  - `.github/workflows/release.yml` replaces `mlugg/setup-zig` on `ubuntu-latest` with a direct bash step downloading `zig-linux-x86_64-0.13.0.tar.xz`, verifying SHA-256 `d45312e61ebcc48032b77bc4cf7fd6915c11fa16e4aad116b66c9468211230ea`, unpacking to `/usr/local/zig`, and adding `/usr/local/zig` to `$GITHUB_PATH`, AND pins `actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9 # v7.0.2`, `actions/download-artifact@9000827ccba6bdab643e8b6fd33ac0654aef8333 # v8.0.2`, and `softprops/action-gh-release@76df9a0d4636bcedaa4271df5a97749b18adabf5 # v3.0.6` (achieving 0 Node-20 actions).
  - `src/scene.rs` adds `pub const LOGIC_CONE: LayerId = LayerId(9);`, sets `is_pnr` to `DIE..=PNR_LABELS`, `is_layout` to `is_pnr() || is_physical()`, and `is_overlay` to `matches!(self.0, 5..=9)` (leaving `20..=29` unassigned for L2 waveforms).
  - `src/render/box_tui.rs:216` preserves `Tone::Normal` when `Tone::Dim && item.layer.is_overlay()`.
  - `src/schematic/mod.rs` exposes `pub mod cone;` and `pub mod compare;` with frozen public types/signatures (`ConeDir`, `ConeResult`, `compute_cone`, `apply_cone_overlay`, `strip_cone_overlay`, `CompareMap` with `#[derive(Debug, Clone)]` and `CompareMap::empty(rtl_module, gate_module)`, `CompareSummary` with `area_cells: usize`, `append_compare_highlights`) and warning-free stubs (prefix unused stub params with `_`).
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, and `cargo bench --locked --no-run` pass.
Objections: one section in the report, with file:line evidence
```

### Brief L1-A — Track L1-A (`feat/l1-logic-cone`, Fanin / Fanout Logic Cone 엔진)
```text
Goal: Implement O(V + E) 0-1 BFS Fanin/Fanout combinational logic cone traversal with sequential-boundary stops and `LayerId::LOGIC_CONE` overlay rendering in `src/schematic/cone.rs`, verified in `tests/logic_cone.rs` against real RTL, Synopsys Liberty gate-level, and Yosys fixtures.
Size: core about 280 lines; stop and report if new/rewritten product code reaches 840 lines
Don't: change any frozen L1.0 public type or function signature in `src/schematic/cone.rs`; touch `src/schematic/mod.rs`, `src/schematic/compare.rs`, `src/scene.rs`, `src/render/*`, `src/tui/*`, or `src/main.rs`; add artificial depth/node caps or `unsafe`; let PG pins or internal `Supply0`/`Supply1` nets bridge logic cones even when `show_pg == true`; apply clock fallback `"C"` to combinational cells; pre-mark a seed FF as blocked so it misses self-feedback; draw overlays over hidden base layers; mutate `scene.bounds` or set `design_ref: Some(...)` on overlay items; NEVER run `rm -rf`
Done when:
  - `compute_cone(design, module_id, seed, dir, show_pg)` pre-builds O(V + E) net adjacency lists and classifies pins strictly in order: (1) exclude PG pins (`is_pg_pin`) and internal supply nets (`!net.is_port && matches!(net.kind, Supply0 | Supply1)` including in mixed connections and `AssignEdge`) regardless of `show_pg`, (2) classify clock pins (`CellPinMeta.is_clock` OR Liberty-less `PrimitiveGate(GateKind::Dff)` pins `C`/`CLK`/`CK`) into `clk_nets` only, (3) classify remaining signal pins by `PortDir` (`Input` -> `in_nets` covering all non-clock inputs such as `SRST`, `Output` -> `out_nets`, `InOut`/unknown BlackBox -> both).
  - Traversal uses per-direction 0-1 BFS (`AssignEdge` cost 0 pushed to front, combinational cell cost 1 pushed to back, sequential stop excluded from combinational depth; each net, assign, and comb cell expanded at most once): Fanin starts from non-clock `in_nets` (never expanding `clk_nets`), Fanout starts from `out_nets` and records clock-pin receivers without expanding their outputs through that clock edge (independent of `is_sequential`), sequential cells (`CellMeta.seq.is_some()` or `GateKind::Dff`) stop in `*_seq_stops`, and seed FFs start by seeding their nets without blocking self-feedback re-entry.
  - `apply_cone_overlay(scene, cone)` strips prior `LayerId::LOGIC_CONE` and emits `design_ref: None` items directly into `scene.items` without mutating `scene.bounds` at `z_order = 910i32.max(scene.max_base_z().saturating_add(15))` ONLY for visible (`scene.layer_visible(it.layer)`) `BLOCKS`/`PORTS`/`WIRES`/`BUSES` items: `fill: None` frames (`double_border: true` + `"[FF]"` right-anchored label on sequential stops), `is_bus: true` polylines, colored `#4dd0ff` (Fanin), `#ffaa33` (Fanout), `#d070ff` (Both), `#ff60a8` (`[FF]`).
  - `tests/logic_cone.rs` verifies exact `alu_syn.vg` + `mini_stdcell.lib` reachability and depth: `zero_flag` B (19 cells / 19 nets / depth 7, stops R0 & R1, port `{instr}`, no `clk`/`U_OBUF_0`), `clk` F (2 cells / 1 net / depth 0, stops R0 & R1), `R0` B (22 cells / 22 nets / depth 6, ALU 9 cells excluding `U6`/`U7`, self-feedback stop includes R0 & R1), `R1` B (21 cells / 21 nets / depth 6, ALU 9 cells), `R0`/`R1` F (18 cells / 17 nets each, ports `{zero_flag, result_out}`), `show_pg = true` does not bridge across `VDD`/`VSS` (19/19 unchanged & FA seed has no power self-loop), `02_alu_hier.v` RTL cycles + `AssignEdge`, Yosys `$dff.CLK` (`01_alu_gates.json`), `$_DFF_P_.C` (synthetic/inline Yosys JSON), `SRST` non-clock input (`02_counter_rtl.json`), `Both` overlap coloring, `apply_cone_overlay` base-layer visibility/z-order/bounds invariance/`design_ref: None`, and `strip_cone_overlay`.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked` pass.
Objections: one section in the report, with file:line evidence
```

### Brief L1-B — Track L1-B (`feat/l1-rtl-gate-compare`, RTL ↔ Synthesized Gate-Level Compare 엔진)
```text
Goal: Implement 2-pass `CompareMap::build`, `CompareSummary` aggregation/formatting, and visibility-respecting `append_compare_highlights` in `src/schematic/compare.rs`, verified in `tests/rtl_gate_compare.rs` against the real bundled `02_alu_hier.v` <-> `alu_syn.vg` + `mini_stdcell.lib` pair and separator/ambiguity edge cases.
Size: core about 245 lines; stop and report if new/rewritten product code reaches 735 lines
Don't: change any frozen L1.0 public type or function signature in `src/schematic/compare.rs`; touch `src/schematic/mod.rs`, `src/schematic/cone.rs`, `src/phys/cross_probe.rs`, `src/scene.rs`, `src/tui/*`, or `src/main.rs`; duplicate unescape/separator helpers instead of reusing `crate::phys::cross_probe::{cuts, plain, strip_bus_bit}`; strip existing `LOGIC_CONE` items inside `append_compare_highlights`; draw overlays over hidden base layers; mutate `scene.bounds` or set `design_ref: Some(...)` on overlay items; NEVER run `rm -rf`
Done when:
  - `CompareMap::build(rtl, rtl_module, gate, gate_module)` constructs `CompareMap::empty(rtl_module, gate_module)` and maps instances in 2 passes: Pass 1 binds exact matches (`plain(&g.name)`) and first-segment prefix matches using the minimum valid first cut across `cuts(&g.name, '/').next()` and `cuts(&g.name, '.').next()` on the raw name before `plain` unescaping and `strip_bus_bit` (allowing 1->N); Pass 2 collects suffix candidates (after the maximum last `'/'`/`.` cut) for remaining unmatched gate instances against still-empty RTL owners and binds ONLY unambiguous 1-to-1 suffixes. Ports and Nets match independently in their own namespaces (exact then repeated `strip_bus_bit`).
  - `CompareMap::summary_for_rtl` and `CompareMap::module_summary` compute exact `gate_count`, `seq_count` (`CellMeta.seq.is_some()` or `GateKind::Dff`), `comb_count`, `total_area: Option<f64>`, `area_cells: usize`, and deterministically sorted `by_kind: Vec<(GateKind, usize)>` (count desc, short label asc — `AND` before `DFF`) with `CompareSummary::format_breakdown()`.
  - `append_compare_highlights(scene, targets)` appends gold (`#ffd600`) `double_border: true` `fill: None` frames for visible `BLOCKS`/`PORTS` and `is_bus: true` polylines for visible `WIRES`/`BUSES` onto `LayerId::LOGIC_CONE` (`z_order = 910i32.max(scene.max_base_z().saturating_add(15))`, `design_ref: None`, preserving `scene.bounds` and any existing `LOGIC_CONE` items).
  - `tests/rtl_gate_compare.rs` verifies `02_alu_hier.v` <-> `alu_syn.vg` + `mini_stdcell.lib` exact counts, epsilon (`1e-6`) + `{:.3}` Liberty areas and breakdowns (`u_dec`: 6/0/4.788 `6 CELL`, `u_rf`: 9/2/20.748 `4 MUX, 2 AND, 2 DFF, 1 INV`, `u_alu`: 11/0/15.694 `3 INV, 3 MUX, 2 CELL, 1 ADD, 1 NAND, 1 XOR`, total 27/2/42.028, `unmatched_rtl == 0`, `unmatched_gate == 1` `U_OBUF_0`, 4/4 ports, 12/12 top nets), mixed separator `u_alu.u_add/0` -> `u_alu`, ambiguous suffix rejection (`a/u_rf`, `b/u_rf`) and already-claimed RTL non-pollution, scalarized bus bits (`op_a[0]` -> `op_a`), Liberty-less (`total_area == None`, `area_cells == 0`) & partial-Liberty summary, and `append_compare_highlights` visibility respect + coexistence with pre-populated `LOGIC_CONE` items.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked` pass.
Objections: one section in the report, with file:line evidence
```

### Brief L1-C — Track L1-C (`feat/l1-tui-cone-compare`, TUI `B`/`F` 콘 + `--compare` Split + CLI)
```text
Goal: Wire interactive Logic Cone (`B`/`F`) and RTL-vs-Gate Compare Split (`--compare` / `--compare-top`, `ViewerOptions.compare`, `App::set_compare`) across `src/tui/*` (including `search.rs`) and `src/main.rs` with strict selection-ownership vs pane-display separation, safe dual-`Design` STA/SPEF/Inspector/navigation, unified `LayerId::LOGIC_CONE` sync, `c` union centering, `v` 3-step cycling, Compare SVG separation, and 42-row `HELP`, verified independently against L1.0 contracts in `src/tui/app.rs` `#[cfg(test)]` and `tests/tui_cone_compare.rs`.
Size: core about 480 lines; stop and report if new/rewritten product code reaches 1,440 lines
Don't: modify `src/schematic/*`, `src/scene.rs`, `src/render/*`, `src/phys/*`, or `README.md`; add a new `ViewMode` enum variant (keep 4 variants using `CompareState.solo_gate`); duplicate `cone_dir` fields alongside `Option<ConeResult>`; let `pnr_shown()` return `true` in Compare Split (preserve `ViewMode::Pnr`); pass raw `right` instead of `is_gate_pane(right)` to `select_ref`; pass RTL `(design, mod_id, path)` when applying STA/SPEF to a Gate scene or inspecting a Gate item; clear `layout.last_query` on selection/cone-only updates; weaken `tests/tui_labels.rs:143` to `>= 40` (keep exact `41`); add `..ViewerOptions::default()` to a struct literal that still names every field; depend on Track L1-A/L1-B traversal/matching internals in tests; NEVER run `rm -rf`
Done when:
  - `src/tui/mod.rs` adds `pub compare: Option<(Design, ModuleId)>` to `ViewerOptions` and re-exports `CompareState`; all 4 exhaustive `ViewerOptions` literals (`src/main.rs:575,591,642`, `tests/asic_learning_lab.rs:341-346`) omit defaulted fields and use `..ViewerOptions::default()`.
  - `src/tui/app.rs` & `src/tui/pnr_session.rs` add `CompareState { design, top, map, selected_is_gate, solo_gate, cone }`, `App.{cone, compare}`, `App::cone_dir(is_gate)`, `App::set_compare`, `is_gate_pane`, `pane_view(true) == ViewMode::Schematic` in Compare Split, `pnr_shown()` checking `&& self.compare.is_none()` on the `Split` branch, displayed-pane parameterized STA/SPEF/RC schematic overlay application, unified `sync_cone_layer(right)` (cone apply/strip first, then Compare >=2 highlights) with `touch(right)` and Inspector-only `overlay_gen` bump (not clearing `layout.last_query`), unified `select_ref`, `toggle_cone`, `clear_selection_and_cones`, Compare `c` union centering (returning RTL to top if owner is at top while drilled down), `v` 3-way cycling with `Gate -> RTL` rebuild & mapped centering, `goto` switching from Gate solo to Split on RTL search/tree, `go_up` passing parent ref directly to `goto`, safe `drill_down` on gate cells, clean `reload` (rebuilding `CompareMap` and clearing both cones/selection/search/Inspector cache on success), and Compare-only SVG naming (`<stem>.rtl.svg` / `<stem>.gate.svg`, non-Compare `<stem>.svg` unchanged).
  - `src/tui/search.rs` routes physical search selection (`search.rs:183-186`) through `select_ref(Some(target), false)` so stale schematic cones clear cleanly.
  - `src/tui/input.rs` binds non-repeating `B`/`F`, `v` 3-way cycling in Compare mode, `c` opposite-pane centering, `Esc` clearing both cones and selection (preserving ruler-first), `1-9` syncing `schematic_layers` to both schematic panes in Compare Split and re-running `sync_cone_layer` on `LOGIC_CONE`/`BLOCKS`/`PORTS`/`WIRES`/`BUSES` toggles, and routes click/`n`/`N` through `select_ref(..., self.is_gate_pane(right))` with mapped current-item lookup.
  - `src/tui/view.rs` implements 2x2 `pane_highlight`, solo Gate top-bar module title, `[Cone: In]`/`[Cone: Out]`/`[Cone: In+Out]` badge (0 chars when `Off`), `[Compare]`/`[Gate]` top-bar tags, `[RTL]`/`[Gate]` pane titles, and `COMPARE_LEGEND`.
  - `src/tui/inspector.rs` adds `inspect_gate: bool` to `InspectorKey`, updates `same_item` to 4 elements `(k.0, k.1, &k.2, k.3)`, routes ALL helpers (`item_lines`, `rc_lines`, `sta_target`, `net_pins`, `hier_prefix_by`, `hier_name`, `cell_pin`, `m == top`) through the inspected design/module, shows Gate module overview when solo Gate has no selection, and renders `Logic Cone` and `Compare` (including partial Liberty `area_cells`) sections.
  - `src/tui/modals.rs` expands `HELP` to 42 entries inserting `("B / F", "Schematic: toggle fanin / fanout logic cone")` at index 26 (between `m` and `P`), and `tests/tui_labels.rs:143` updates exact diff `40 -> 41`.
  - `src/main.rs` adds `--compare <PATH>...` and `--compare-top <MOD>` to `ViewArgs`, rejects invalid combinations BEFORE STA/SPEF loading (layout primary input, orphan `--compare-top`, layout path in `--compare`), rejects mixed JSON+other files and parse-diagnostic failures in multi-Verilog `--compare` inputs, shares `--lib`, and selects `gate_top` via `--compare-top` else matching non-leaf design module by RTL top name else `primary_top()`.
  - `src/tui/app.rs` `#[cfg(test)]` dual-pane `CtxSpy` tests verify 2x2 `pane_highlight` (`1:1`, `1:N` -> `None`, Gate->RTL reverse), `touch(right)` on 1->N switch without clearing `layout.last_query`, and solo Gate STA/SPEF safety; `tests/tui_cone_compare.rs` verifies `B`/`F` cycle/repeat/empty-seed/recompute/`Esc`, `search`/`reload` cone cleanup, `HELP` 42-row placement & pagination, Compare Split/`v`/`c`/`selected_is_gate` Inspector (`NetId(12)` safety)/Compare SVG naming, and CLI `--compare` help tokens & upfront refusals.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked` pass.
Objections: one section in the report, with file:line evidence
```

### Brief Wave L1.2 — Orchestrator (`main`, Wave L1.1 전 트랙 병합 후)
```text
Goal: Merge Tracks L1-A, L1-B, and L1-C onto `main`, add end-to-end tests on the real `02_alu_hier.v` <-> `alu_syn.vg` + `mini_stdcell.lib` (+ `alu.spef` / `alu_timing.rpt`) fixtures in `tests/l1_cone_compare_e2e.rs`, update `README.md` (Features, `--compare` example, Keybindings `B / F` row and Compare `c`/`v`/`e` notes), and pass the full verification gate.
Size: core about 15 product code lines (merge alignment only; tests and README.md excluded); stop and report if new/rewritten product code reaches 45 lines
Don't: weaken or skip any existing test; add CLI `--cone` flags or `export --compare`; use `tempfile` (use `CARGO_TARGET_TMPDIR`); judge specific label text solely from a single color-matched cell; double-count `--compare-top` as `--compare` in CLI help checks; NEVER run `rm -rf`
Done when:
  - `tests/l1_cone_compare_e2e.rs` verifies:
    (a) `alu_syn.vg` + `mini_stdcell.lib` TUI `B`/`F` on `zero_flag`: scene/data assertions (19 cells/19 nets/depth 7, `R0`/`R1` stops, no `clk`, `show_pg = true` preserves 19/19, `LOGIC_CONE` z=910 & `design_ref: None`, Inspector `Logic Cone`) separated from buffer assertions (un-dimmed Cyan `Rgb(77, 208, 255)` on `BoxSurface` and fg/bg Cyan on `HalfBlockSurface`, `"[FF]"` text under explicit camera + `LabelMode::All`), `F` -> `[Cone: In+Out]`, `Esc` clears cleanly.
    (b) `02_alu_hier.v` <-> `alu_syn.vg` + `mini_stdcell.lib` Compare Split: opens in `[Compare]` Split with no P&R HUD; clicking `u_alu` on left creates 11 gold (`Rgb(255, 214, 0)`) double-border frames matching all 11 `u_alu/*` bounds on right + renders gold double-border cells in `BoxSurface`, Inspector shows `11 gates (0 seq, 11 comb)` and `15.694` area, `c` centers right on their union bbox; switching to `u_rf` updates right to 9 frames and bumps `scene_gen`; clicking `u_rf/U_REG_0` and `NetId(12)` on right highlights `u_rf` on left and displays `DFFR_X1`/`Area 5.320`/`Mapped RTL` with zero panic; Gate-pane `B` cone coexists with Compare; `v` cycles `Split -> Gate -> RTL -> Split` with solo Gate STA/SPEF (`alu.spef`, `alu_timing.rpt`) and solo Gate overview/title working with zero panic; `e` exports distinct `<mod>.rtl.svg` and `<mod>.gate.svg` under `CARGO_TARGET_TMPDIR`.
    (c) `sililand` CLI `--compare` / `--compare-top` distinct option-token placement and upfront refusals (including layout input, orphan `--compare-top`, layout in `--compare`, mixed JSON, and multi-Verilog parse failure).
  - `README.md` matches `modals.rs::HELP` (`B / F` row between `m` and `P`), documents Logic Cone and `--compare`, and notes Compare `c`/`v`/`e` behavior.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, and `cargo bench --locked --no-run` all pass.
Objections: one section in the report, with file:line evidence
```

---

## 5. 기존 테스트 전수 대조표 (Zero Regression Verification Matrix)

| 테스트 파일 · 위치 | 검증 내용 | L1 보존 근거 |
|---|---|---|
| `tests/flow_synopsys.rs:122-165` & `tests/flow_runner.rs:990-1013,1266-1275,1301-1314` & `src/phys/flow.rs:1146-1290` | 스트리밍 단계 순서 `["Floorplan", "Route", "GDS", "Done"]`, Route 단독, 재읽기, 디렉터리 제외, 대소문자·최신 OASIS 선택 | `flow.rs::tcl_outputs`를 단일 `fs::read_dir` + 빈 선행 DEF 1회 보완 조회로 교체해 Linux CI 순서 역전을 해소하며 기존 계약을 모두 보존 |
| `tests/phys_hier_perf.rs:35-44` | `size_of::<SceneItem>() <= 64`, `size_of::<Primitive>() <= 48` | `SceneItem`·`Primitive` 무변경(0바이트 변화) |
| `tests/render_export.rs:306-324` & `tests/v3_label_e2e.rs:406-446` | 선택 하이라이트 시 일반 도형 디밍, 오버레이 라벨 원색 유지 | `box_tui.rs:216`은 `item.layer.is_overlay()` 도형만 `Tone::Normal` 유지(`pixel.rs:86`과 동일) — 일반 블록/배선 디밍 테스트 불변 |
| `tests/tui_sta.rs:287-293,481-495,581-597` & `tests/tui_spef_rc.rs:281,504-532` & `tests/sta_overlay.rs:619-702` | 오버레이 레이어 순서(`[PARASITIC_RC, CLOCK_TREE]`), `HELP` `P+1..3` 및 `w == x+1`, 비선택성·고z·포화·제거 | 기본 `ConeDir::Off`에서는 `LOGIC_CONE` 레이어를 추가하지 않아 기존 오버레이 순서 100% 동일; `HELP`의 `B / F`는 `P` 앞(인덱스 26)에 삽입해 `P..Search` 블록 상대 위치 불변 |
| `tests/tui_drc.rs:298-300,474-502` & `tests/tui_smooth_camera.rs:378-405` | `DRC_MARKERS` 최상위 z-order, `HELP` `w+1=V`, `w+2=()`, `()<D<e`, `D` 비레이아웃 무동작 | `LOGIC_CONE` z-order `910 < DRC_MARKERS(1000)`; `HELP`의 `w..e` 상대 간격 및 24행 `End` 페이지 `[20..42)` 공존 불변 |
| `tests/synopsys_tui.rs:469-493` & `tests/tui_integration.rs:652-688` & `tests/pnr_integration.rs:471-474` | `HELP` `m < P < e < Search`, 24행 첫 페이지(`Pan` 있고 `P`/`Search` 없음) 및 `End` 페이지(`P`와 `Search` 공존), `v` 문구 | `m(25) < B/F(26) < P(27) < e(36) < Search(41)`: 첫 페이지 `[0..22)`와 `End` 페이지 `[20..42)` 조건 모두 만족, `v` 설명 문구 불변 |
| `tests/tui_labels.rs:70-162` | `T` 배지(` ─ Labels: All ─ Surface: Box`), `HELP` `D+1=T`, `e=T+1`, 총 행 수 정확 차(`143행`) | `ConeDir::Off` 시 상단 배지 0자 추가; `D(34)+1 == T(35)`·`e(36) == T+1` 불변; 교차-Phase 계약(`V3: 40 → L1-C: 41 → L2-C: 44 → L3-B: 비-Lab 44 / Lab 45`)에 따라 `tests/tui_labels.rs:143`을 `40 → 41` 정확 등식으로 갱신 |
| `tests/asic_learning_lab.rs:341-346,359-398` | `ViewerOptions` 리터럴 생성(4대 오버레이 공존) | `src/main.rs:575,591,642` 및 `tests/asic_learning_lab.rs:341-346` 4곳을 `..ViewerOptions::default()` 패턴으로 일괄 갱신(향후 L2/L3 필드 추가 호환) |
| `tests/phase4_integration.rs:522-532` & `tests/tui_sta.rs:738-750` & `tests/tui_spef_rc.rs:535-548` | `e` SVG 내보내기 파일명 `<stem>.svg` | Compare 모드(`self.compare.is_some()`)에서만 `<stem>.rtl.svg` / `<stem>.gate.svg`로 분리하고 비-Compare 모드는 `<stem>.svg` 100% 보존 |
| `tests/cli_validation.rs:94-160,488-515,662-685,830-852` | 서브커맨드별 `--help` 옵션 배치 및 레이아웃 입력 거부 | `--compare`/`--compare-top`은 `ViewArgs`(기본·`schematic`)에만 배치해 `pnr`/`layout`/`flow`/`export` `--help`에 0영향; 레이아웃 입력 거부는 STA/SPEF 로드 전 `reject(..., not_verilog(file))` 규약 일치 |
