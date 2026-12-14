# `sililand` Phase S2 구현 계획서 (v2.0 — Synopsys PrimeTime / DC / ICC2 / OpenSTA Timing Path · SDC · SDF 시각화)

본 문서는 **Phase S1** 병합 완료 후 수행하는 **Phase S2 (Synopsys PrimeTime / Design Compiler / ICC2 / OpenSTA `report_timing`·`report_checks` · 정적 SDC · IEEE 1497 SDF 파서 및 스키매틱·물리 레이아웃 이중 도메인 타이밍 학습 시각화)** 병렬 실행 계획서다.  
제품 방향은 **시각화 기반 ASIC/EDA 학습 도구**다 — *"왜 Setup/Hold 위반이 났고, 어느 데이터 단계·셀·배선이 지연 병목인지 스키매틱과 물리 레이아웃 양쪽에서 눈으로 따라가기"*.

- **기준 커밋**: `main` (`28e1c5d` + Phase S1 병합본, Rust Edition 2024, `[lints.rust] unsafe_code = "forbid"`)
- **신규 외부 의존성**: **0개** (`Cargo.toml` 런타임 의존성 불변)
- **선행 S1 및 픽스처 정합**: S1 병합본의 `fixtures/synopsys/alu_syn.vg`·`mini_stdcell.lib`(`alu_top`), 기존 `fixtures/verilog/02_alu_hier.v`(`alu_top`) 및 `fixtures/layout/alu_sky130.def` + `fixtures/layout/alu_sky130.lef`와 정합한다. S1–S4 전체 `fixtures/synopsys/` 예산은 **12개 파일**을 유지하며(S2는 `alu_timing.rpt`, `alu.sdc`, `alu.sdf` 3종 추가), `fixtures/layout/alu_sky130.lef`를 재사용한다.

---

## 1. S2 목표 / S1–S4 교차 계약 / 규모 예산 / 완료 조건 (Done when)

### 1.1 목표 (Goal)

1. `src/scene.rs`에 예약 레이어 `LayerId::TIMING_PATH = LayerId(5)`·`LayerId::CLOCK_TREE = LayerId(6)`와 `LayerId::is_overlay()`·오버플로 안전 Z-order 헬퍼를 고정하고, `src/phys/{mod,def_lef,cross_probe}.rs`에 DEF 넷 핀 쌍 수집 및 공용 이름 매칭 헬퍼를, `src/tui/{mod,app,inspector}.rs`에 공용 `ViewerOptions`(`sta: Option<StaBundle>`)·`overlay_gen: u64`·`bump_overlay()`·`QueryKey`(4→5)·`InspectorKey`(3→4) 계약을 고정한다.
2. `src/sta/timing.rs`(PrimeTime/DC/ICC2 `report_timing` 및 OpenSTA `report_checks -format full` 다중 경로 파서), `src/sta/sdc.rs`(균형 토큰 기반 정적 SDC 6종 파서), `src/sta/sdf.rs`(IEEE 1497 SDF `TIMESCALE`/`DIVIDER`(기본 `.`)/`DELAY/ABSOLUTE` 스코프 `IOPATH`/`INTERCONNECT` 삼중값 파서)를 외부 크레이트 없이 구현한다.
3. `src/sta/overlay.rs`에서 타이밍 경로·SDC 클럭·SDF 아크 지연을 **`ir::Design` 스키매틱과 `phys::PhysicalLayout`(`CrossProbeMap` + 선택적 RTL 문맥 + DEF 넷 핀 쌍) 양쪽**에 해석해 `design_ref: None` 장식 오버레이를 생성하고, `src/export/svg.rs`(Plotter 마스크·해칭 제외, 물리 SVG 이중선·화살표·단색 라벨)·`src/render/box_tui.rs`(오버레이 선 버퍼 분리)·`src/render/raster.rs`(`★` 글리프 처리)를 정합한다.
4. TUI에 무충돌 키바인딩(`t` 비-P&R 타이밍 토글, `{`/`}` 이전/다음 경로, `x` 클럭 도메인 토글, `LayerId` 기반 숫자키 위임)과 전면 배치 슬랙/힌트 배지·Inspector 학습 패널(경로 요약, `max(Incr)` 최대 증가 단계 `★`, 단계별 지연 표, 선택 대상의 SDC 제약 및 SDF 셀 vs 배선 지연 분해)을 추가하고, CLI 기본/`schematic`·`layout`·`export`에 `--timing`·`--sdc`·`--sdf`를 연결한다.

### 1.2 S1–S4 교차 계약 (불변)

| 영역 | S2 확정 계약 (S1/S3/S4 v2.0 완전 일치) | 교차 호환 근거 |
|---|---|---|
| **예약 `LayerId`** (`src/scene.rs`) | `TIMING_PATH = LayerId(5)`, `CLOCK_TREE = LayerId(6)`, `LayerId::is_overlay(self) -> bool` (`matches!(self.0, 5 \| 6)`) | `0..=4`(스키매틱)·`10..=18`(P&R)·`100+`(물리)와 분리; S3 `PARASITIC_RC = LayerId(7)`·S4 `DRC_MARKERS = LayerId(8)` 확장 시 `is_overlay()`만 확장 |
| **오버레이 Z-Order & 적용 순서** | `max_base_z`를 **`!l.id.is_overlay()` 레이어에서만** 산출 → `ClockTree = 900.max(max_base_z.saturating_add(20))`, `TimingPath = 950.max(max_base_z.saturating_add(30))`; 항상 **`Clock → Timing`** 순서 적용 | 사용자 TOML 고 Z-order에서도 오버플로·역전 방지; S3 RC(`max_base_z.saturating_add(10)`, Clock 이전)·S4 DRC(`1000.max(max_base_z.saturating_add(40))`, Timing 이후) 자리 확보 |
| **히트테스트·선택** | 강조 `Rect`·폴리라인·플라이라인·화살표·라벨 등 **모든 오버레이 장식 항목 `design_ref: None`** | `Scene::hit_test`와 `n`/`N` 순환이 원래 셀/배선(예: `u_rf` 내부 `clk` met2) 클릭을 가로채지 않음 |
| **`ViewerOptions` & 진입점** (`src/tui/mod.rs`) | S1의 6필드 `LoadConfig`(`lib: Vec<PathBuf>`) + `ViewerOptions { pub show_pg: bool }`에 **`pub sta: Option<StaBundle>`** 확장; `run_with_options`/`run_layout_with_options`/`run_flow_with_options` 공용 유지, `App::set_sta(&mut self, StaBundle)` 추가 | **`run_with_sta`/`run_layout_with_sta` 금지**; 기존 `run`/`run_layout`/`run_flow` 및 `App::new*`/`*_with_surface` 불변; `--timing --spef --drc` 동시 실행 단일 경로 확보 |
| **공통 오버레이 세대** (`src/tui/app.rs`, `inspector.rs`) | `StaState.gen` 제거(Rust 2024 예약어!) → `App.overlay_gen: u64` + `App::bump_overlay(&mut self)`(`overlay_gen` 증가 + `layout.last_query = None`); `QueryKey` **4→5**, `InspectorKey` **3→4** | S2 STA·S3 SPEF·S4 DRC가 세대 필드 1개를 공유; S1 `P` 토글·S3 `w`·S4 `V`/`)` 변경이 동일 캐시 무효화 경로 사용 |
| **S1/S3/S4 연동** | S1 `P`(PG 토글) 재구성 시 활성 STA 오버레이 1벌 보존; S1 Liberty `CLK` 메타데이터로 클럭 셀 판정; 숫자키는 고정 인덱스가 아닌 실제 `LayerId`로 분기; SDF(ns)와 S3 SPEF 추정(ps) 구분 | S3 RC 동적 삽입/제거와 S4 DRC 공존 시 인덱스·단위·캐시 충돌 0건 |

### 1.3 규모 예산 (Size)
*(테스트·픽스처·문서 제외, 신규/재작성 제품 코드 기준 — 트랙별 개별 중단선, 삭제분 상계 금지)*

| 단계 / 트랙 | Core 추정 (`N`) | 3× 중단선 (`3 × N`) | 산정 기준 |
|---|---:|---:|---|
| **S2.0** (공용 계약·DEF 핀·`ViewerOptions`·`overlay_gen`) | ~190줄 | 570줄 | `scene.rs` `LayerId`/`is_overlay`/`max_base_z`(~25) + `lib.rs`·`sta/{mod,timing,sdc,sdf,overlay}.rs` 타입·순수 조회·스텁(~105) + `phys/{mod,def_lef,cross_probe}.rs` DEF 넷 핀·이름 매칭 헬퍼(~40) + `tui/{mod,app,inspector}.rs` `ViewerOptions.sta`·`overlay_gen`·`QueryKey`/`InspectorKey`(~20) |
| **Track S2-A** (`timing.rs` + `sdc.rs` 파서) | ~320줄 | 960줄 | 헤더 기반 다중 경로 PrimeTime/DC/ICC2/OpenSTA 파서 + launch/data/capture 경계 분리(~165) + 균형 토큰·타입 보존 정적 SDC 6종 파서(~155) |
| **Track S2-B** (`sdf.rs` IEEE 1497 파서) | ~220줄 | 660줄 | 주석/인용/이스케이프 S-expr 렉서 + `DELAY/ABSOLUTE` 스코프 + 기본 `.` `DIVIDER`·빈 `(INSTANCE)`·단발 `TIMESCALE`·상승/하강 삼중값·`COND`·양 끝 핀 `INTERCONNECT` |
| **Track S2-C** (`overlay.rs` + SVG/Box/Raster 정합) | ~310줄 | 930줄 | 이중 도메인 해석·SDF 조인·`design_ref: None` `TIMING_PATH`/`CLOCK_TREE` 생성(~245) + `export/svg.rs` Plotter/물리 SVG(~45) + `render/box_tui.rs` 선 버퍼 분리(~10) + `render/raster.rs` `★` 글리프(~10) |
| **Track S2-D** (TUI 학습 UX·키바인딩·Inspector) | ~250줄 | 750줄 | `sta_state.rs`(~65) + `app.rs`/`mod.rs` 초기 주입·리로드·`e` 내보내기(~55) + `input.rs` `t`/`{`/`}`/`x`/`LayerId` 숫자키(~40) + `view.rs`/`modals.rs` 전면 배지/힌트·`HELP`(~30) + `inspector.rs` 조기반환 후 STA/SDC/SDF 병합(~60) |
| **Wave S2.2** (CLI 배선·E2E·문서) | ~70줄 | 210줄 | `main.rs` `StaArgs` + `--mode pnr` SVG/DEF 선행 거부 + `ViewerOptions`·SVG 내보내기 배선 *(테스트·`README.md` 별도)* |

### 1.4 완료 조건 (Done when)

1. `LayerId::TIMING_PATH == LayerId(5)`·`LayerId::CLOCK_TREE == LayerId(6)`·`LayerId::is_overlay()`가 `0..=4`·`10..=18`·`100+`와 분리되고 `Layer::default_schematic_layers()`·`default_pnr_layers()`는 불변이어서 기존 스키매틱/P&R/물리 테스트가 무변경 통과한다. 물리 장면 Z-order가 `max_base_z` 기반으로 `ClockTree < TimingPath`를 오버플로 없이 유지한다.
2. `fixtures/synopsys/alu_timing.rpt`(Setup VIOLATED / Setup MET / Hold VIOLATED 3경로), `fixtures/synopsys/alu.sdc`, `fixtures/synopsys/alu.sdf`가 S2.0에서 확인한 S1 `alu_syn.vg`·`mini_stdcell.lib` 실제 리프 이름과 `02_alu_hier.v`·`alu_sky130.def`에 정합되며, PrimeTime/DC/ICC2 `report_timing`과 OpenSTA `report_checks -format full`(부정 arrival 중복 행·Fanout/Cap/Slew 열·숫자 없는 `(net)` 행·잘린 경로 거부 포함), 정적 SDC 6종(동적 블록 `if {0} { ... }` 통스킵·음수 지연·대상 종류 보존), IEEE 1497 SDF(기본 `.` 구분자·빈 `(INSTANCE)`·`100 ps`/`100ps`·부분 삼중값·상승/하강 분리·`COND`·`INCREMENT`/`TIMINGCHECK` 스킵)가 모두 통과한다.
3. `sta::overlay`가 스키매틱과 물리 레이아웃(Split `xprobe` + 단독 DEF/DEF+LEF, LEF 미제공 점 컴포넌트 포함) 양쪽에 `design_ref: None` 장식 오버레이를 생성하고, 클릭·`n`/`N` 선택 결과가 오버레이 전후 100% 동일하며, Plotter SVG가 배선을 자르거나 오버레이 박스를 해칭하지 않고, 물리 SVG·Box·Kitty/Sixel 래스터에서 방향·이중선·`★` 표기가 깨지지 않는다.
4. TUI에서 `ViewerOptions`로 전달한 STA가 첫 화면부터 즉시 반영되고, `t`(비-P&R 타이밍 토글, P&R 팬은 혼잡도 유지)·`{`/`}`(경로 순환)·`x`(클럭 토글, 클럭/I/O 지연 존재 시 기본 ON)·`LayerId` 기반 `1-9` 숫자키가 단일 상태로 동작하며, `overlay_gen` 1개로 `QueryKey`(5-튜플)·`InspectorKey`(4-튜플) 캐시 및 `--watch` `reload()`(맵 선갱신)가 갱신되고, Inspector가 `PhysicalCell`/`PhysicalNet`/단독 `Chip` 조기 반환 이후에도 공통 STA·SDC·SDF 정보를 표시한다.
5. `sililand`, `sililand schematic`, `sililand layout`, `sililand export`에서 `--timing`, `--sdc`, `--sdf`가 S1 `--lib`/`--show-pg`와 충돌 없이 동작하며, `--mode pnr`의 SVG·DEF 출력 모두 파일 생성 전에 거부되고, 단독(`--timing`만 / `--sdc`만 / `--sdf`만) 및 조합(`--timing --sdc --sdf`)의 TUI/SVG 결과가 계약 매트릭스(2.1.9)와 일치한다.
6. `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`가 전부 통과한다.

---

## 2. S2 병렬 실행 구조 & 기술 계약 · 충돌 선행 해소

### 2.1 전수 대조 및 기술 세부 계약

#### 1. 예약 `LayerId` · 오버플로 안전 Z-Order · `design_ref: None` 계약 (`src/scene.rs`)
- `LayerId::TIMING_PATH = LayerId(5)`(이름 `"TimingPath"`, 기본 `z_order: 950`), `LayerId::CLOCK_TREE = LayerId(6)`(이름 `"ClockTree"`, 기본 `z_order: 900`), `LayerId::is_overlay(self) -> bool { matches!(self.0, 5 | 6) }`.
- `is_pnr` (`10..100`), `is_physical` (`>= 100`), `is_layout` (`>= 10`)은 모두 변경하지 않으며 `5`/`6`에 대해 `false`를 반환한다. `Layer::default_schematic_layers()`·`default_pnr_layers()`는 불변이며 STA/SDC가 로드되고 그릴 대상이 있을 때만 오버레이 레이어를 추가한다(참고: `tests/tui_integration.rs:257-260`은 첫째·다섯째 행을 검증하며 미로드 장면을 그대로 보존).
- **오버플로 안전 Z-Order (`Scene::max_base_z(&self) -> i32`)**: `scene.layers.iter().filter(|l| !l.id.is_overlay()).map(|l| l.z_order).max().unwrap_or(0)`로 바탕 최댓값만 구한다(이미 추가된 오버레이의 z를 읽지 않음).
  - `ClockTree`: `900.max(max_base_z.saturating_add(20))`
  - `TimingPath`: `950.max(max_base_z.saturating_add(30))`
  - 적용 순서는 항상 **`Clock → Timing`**으로 고정한다(S3 RC는 `max_base_z.saturating_add(10)`로 Clock 앞, S4 DRC는 `1000.max(max_base_z.saturating_add(40))`로 Timing 뒤에 배치).
- **히트테스트 불침범**: 강조 `Rect`를 포함한 **모든** 오버레이 `SceneItem`(강조 박스, 경로 `Polyline`, 플라이라인, 화살표/마커, 지연·클럭 `Label`)은 **`design_ref: None`**으로 생성한다. `SceneItem::hits`는 무채움 `Rect`도 내부 전체를 적중 판정하고 `Scene::hit_test`가 가장 큰 `(z, index)`를 고르므로, 강조 `Rect`에 `Some(r)`를 실으면 DEF+LEF `u_rf` 박스 내부 `(28.05, -16.5)`의 `clk` met2 배선 클릭을 빼앗는다. `design_ref: None`으로 두면 마우스 클릭과 `n`/`N` 순환이 원래 도형을 그대로 선택하고 숨긴 레이어의 셀이 재선택되지 않는다.

#### 2. 공용 `ViewerOptions` · `overlay_gen` · 6필드 `LoadConfig` 계약 (`src/tui/{mod,app,inspector}.rs`)
- **Rust 2024 예약어 및 중복 세대 제거**: `StaState`에 `gen` 필드를 두지 않는다(`gen`은 Rust 2024 예약어로 컴파일 오류). 대신 **S2.0**에서 `App`에 단일 필드 `pub(super) overlay_gen: u64`와 헬퍼 `pub(super) fn bump_overlay(&mut self)`(`self.overlay_gen = self.overlay_gen.wrapping_add(1); self.layout.last_query = None;`)를 추가해 S2(STA)·S3(SPEF)·S4(DRC)가 공통으로 사용한다.
- **정확한 캐시 키 확장 (끝에 1회만 추가)**:
  - `QueryKey` (`src/tui/app.rs:59`): 기존 4필드 `(bool, u64, Option<usize>, u64)` → **5필드** `(bool, u64, Option<usize>, u64, u64)` (말미 `self.overlay_gen`, `requery()` 생성부 1곳).
  - `InspectorKey` (`src/tui/inspector.rs:25`): 기존 3필드 `(Option<DesignRef>, HierarchyPath, u64)` → **4필드** `(Option<DesignRef>, HierarchyPath, u64, u64)` (말미 `self.overlay_gen`, `inspector_lines()` 생성부 1곳).
- **S1 기반 `ViewerOptions` 통합 (진입점 난립 금지)**:
  - S1이 확정한 **6필드 `LoadConfig`**(`paths`, `top`, `include_dirs`, `defines`, `yosys`, `lib: Vec<PathBuf>`)와 `ViewerOptions { pub show_pg: bool }` + `run_with_options` / `run_layout_with_options` / `run_flow_with_options`를 기준으로 삼는다.
  - S2는 `ViewerOptions`에 **`pub sta: Option<StaBundle>`** 1개만 추가하고, `App::set_sta(&mut self, sta: StaBundle)`를 제공한다. `run_with_sta` / `run_layout_with_sta`는 만들지 않는다.
  - 기존 `tui::{run, run_layout, run_flow}` 및 `App::{new, with_surface, new_layout, layout_with_surface}` 시그니처는 무변경 유지하며, CLI와 헤드리스 테스트 모두 동일한 `App::apply_options(&mut self, opts: ViewerOptions)` 경로를 거친다.

#### 3. `report_timing` & OpenSTA `report_checks -format full` 파서 (`src/sta/timing.rs`)
- **경로 경계 및 데이터 구간 절단**:
  - `Startpoint`마다 새 경로를 시작한다.
  - 표 본문에서 **첫 번째 `data arrival time`** 행을 만나는 즉시 데이터 구간을 닫아 `data_arrival_ns`를 기록한다. PrimeTime과 OpenSTA 모두 이후 요약부에서 부호가 뒤집힌 `data arrival time  -1.87` / `-0.10`을 다시 출력하므로, 마지막 값을 덮어쓰는 버그를 원천 차단한다.
  - 첫 `data arrival time` 이후의 capture 클럭 네트워크·library setup/hold check·요약 행은 데이터 단계(`data_points`)에 넣지 않고 `data_required_ns`·`slack_ns`·`SlackStatus`(`Met`/`Violated`)만 추출한다.
  - launch 측 클럭 네트워크 버퍼(Startpoint 이전 행)는 `launch_clock_points`로 분리해 데이터 단계와 섞지 않는다.
  - 2줄 감싸진(wrapped) 포인트 행은 **다음 행이 같은 표의 숫자 행일 때만** 결합한다.
  - 다음 `Startpoint` 또는 EOF까지 `slack` 행이 없는 잘린(truncated) 경로 조각은 정상 경로로 채택하지 않고 거부한다(`MET`로 채우지 않음).
- **헤더 기반 열 해석 · `max(Incr)` 의미 · 단위 및 검사명**:
  - 헤더 행(`Point ... Incr Path` 또는 `Delay Time Description`)에서 열 위치를 판별해 앞선 `Fanout`/`Cap`/`Slew` 열, `*`/`&` 주석 기호, 빈 열을 허용한다.
  - 숫자가 없는 `(net)` 행은 `incr: Option<f64>` / `path: Option<f64>`를 **`None`**으로 보존해 넷 이름 매칭에는 활용하되 `0.0 ns`를 날조하지 않는다.
  - `max_incr_stage()`(병목 `★` 대상)는 **데이터 단계(`data_points`) 중 `incr` 최댓값 위치**로 의미를 명확히 한정한다. Hold 경로에서는 "가장 느린 셀이 Hold 위반 원인"이라고 오도하지 않고 "최대 증가 단계(`max Incr`)"로 표기한다.
  - `cell_vs_net_totals()`는 입력 핀/명시적 `(net)` 아크로 셀·배선 지연을 실제로 분리할 수 있는 경로에서만 `Some((cell_ns, net_ns))`를 반환하고, 출력 핀만 남아 셀+배선이 합쳐진 표에서는 `None`을 반환한다.
  - 검사 종류는 `PathType`(`Max`/`Min`)과 함께 원문 검사 라벨(`check_kind: SmolStr`, 예: `setup`/`hold`/`recovery`/`removal`)을 보존해 확인된 setup/hold만 해당 이름으로 표시하고 나머지는 원문을 그대로 쓴다.
  - 리포트·SDC 숫자 단위는 SDF `TIMESCALE`에서 빌려오지 않고 독립 유지한다(실습 픽스처는 ns 통일, 단위 근거 없는 주파수 변환 생략).

#### 4. 정적 SDC 6종 파서 (`src/sta/sdc.rs`)
- **명령 경계 토크나이저 (Tcl 평가기 미도입)**:
  - `\` 줄바꿈 연속을 먼저 접고, 따옴표(`"..."`)·중괄호(`{...}`)·대괄호(`[...]`)·백슬래시 이스케이프를 추적해 최상위 명령을 `;`와 비인용 개행으로 분할한다. `#` 주석은 명령 시작 위치에서만 인식한다.
  - `if {0} { ... }`·`foreach`·`proc`·`set`·`source` 등 동적/미지원 명령은 **중괄호 본문 전체를 1건의 스킵(`ignored_commands += 1`)**으로 통째로 건너뛰어 비활성 분기 내부의 `create_clock`이 파싱되지 않게 한다.
  - `[get_ports {instr[0] instr[1]}]` 같은 중첩 대괄호에서 내부 `]`를 래퍼 끝으로 오인하지 않는다.
- **대상 종류(Target Kind) 보존 및 6종 명령 세부**:
  - 래퍼를 단순 문자열로 평탄화하지 않고 `SdcTarget` 열거형(`Port(SmolStr)` / `Pin(SmolStr)` / `Net(SmolStr)` / `Cell(SmolStr)` / `Clock(SmolStr)` / `AllInputs` / `AllOutputs` / `Bare(SmolStr)`)으로 보존한다. `AllInputs`·`AllOutputs`는 오버레이·Inspector에서 `ir::Design`의 포트 방향(`PortDir::Input`/`Output`)으로 전개한다.
  - 6종 지원:
    1. `create_clock`: `-name`, `-period`, `-waveform`, 대상 타깃.
    2. `create_generated_clock`: `-name`, **`source`와 `target` 분리 보존**, `-master_clock`, `-divide_by`/`-multiply_by`. 파생 주기는 정적인 master와 배수가 분명할 때만 계산한다.
    3. `set_input_delay` / 4. `set_output_delay`: `-clock`, **음수 지연값 허용**, `-min`/`-max` 보존, 대상 타깃.
    5. `set_false_path` / 6. `set_multicycle_path`: `-from`/`-through`/`-to` 타깃 리스트, multicycle 횟수(`u32`) 및 `-setup`/`-hold` 보존.
  - **빈 파일 vs 미지원 파일 구분**: 공백·주석만 있는 빈 SDC는 오류 없이 빈 `SdcConstraints`를 반환(토글 미생성)하고, 실제 명령이 있는데 지원 제약이 0건인 파일만 `<path>: no supported SDC constraints found` 평문 오류로 거부한다. 유효 제약 + 동적 명령 혼재 파일은 유효 제약을 표시하고 `ignored_commands` 수를 한 번 안내한다.

#### 5. IEEE 1497 SDF 파서 (`src/sta/sdf.rs`)
- **헤더·스코프·단위 정규화**:
  - 루트 `(DELAYFILE ...)` 검증 및 주석(`//`, `/* ... */`)·인용문·이스케이프 식별자 처리.
  - **`DIVIDER` 기본값은 `.`**(IEEE 1497 §5.2.7, `/` 아님). 명시된 `.`·`/`를 모두 지원하며 숫자·인용문·주석 내부의 점은 건드리지 않고, 이스케이프되지 않은 구분자만 파싱 시 정규화한다.
  - **빈 `(INSTANCE)`**를 최상위/현재 범위로 지원해 그 아래 `INTERCONNECT`가 유실되지 않게 한다.
  - **`TIMESCALE`**: 생략 시 `1.0 ns`. `(TIMESCALE 100 ps)`와 `(TIMESCALE 100ps)` 모두 지원(계수 `1`/`10`/`100` 및 소수, 단위 `s`/`ms`/`us`/`ns`/`ps`/`fs`)하며 **파싱 시 1회만 ns로 환산**한다.
- **엄격한 `DELAY/ABSOLUTE` 스코프 & 삼중값·조건·양 끝 핀**:
  - 괄호 깊이 추적으로 `(CELL ... (DELAY (ABSOLUTE ...)))` 내부만 추출하고 `(INCREMENT ...)`과 `(TIMINGCHECK ...)` 블록은 통째로 건너뛴다(파일 전체 키워드 재귀 검색 금지).
  - `DelayTriplet { pub min: Option<f64>, pub typ: Option<f64>, pub max: Option<f64> }`: `(::0.15)`, `(0.1::0.2)`, `(0.1::)`, `()`의 빈 슬롯을 `None`으로 보존해 `0.0`과 구별한다. 단일 값은 그대로 쓰고, 대표값 조회(`representative()`)는 `typ.or(max).or(min)`(및 어떤 코너인지 식별 가능)으로 `min` 단독 값의 의미를 잃지 않는다.
  - **`IOPATH` 상승/하강 분리**: `(IOPATH (posedge CK) Q (1:2:3) (4:5:6))`에서 `rise: DelayTriplet`과 `fall: Option<DelayTriplet>`을 **분리 저장하고 절대 합산하지 않는다**. `(COND <expr> (IOPATH ...))`는 `cond: Option<SmolStr>`로 조건식을 분리해 별도 행으로 유지한다(일치하는 조건·전이·코너가 특정될 때만 합계 계산).
  - **양 끝 핀 기반 `INTERCONNECT` (가짜 `interconnects_for_net(&str)` 금지)**: IEEE 1497 `INTERCONNECT`는 `(from_pin, to_pin)`만 제공하므로 `SdfData`에 임의의 넷 이름을 받는 `interconnects_for_net`을 두지 않는다. `SdfData`는 `(INSTANCE)` 기준으로 정규화된 양 끝 핀 기반 조회(`cell_delays_for(inst)`, `interconnects_for_inst(inst)`, `interconnects_matching_pins(pins)`, `cell_vs_wire_ns(...)`)만 제공하고, **넷과의 결합은 S2-C/Inspector가 IR `PortConn`·리포트 명시 넷·DEF 넷 핀 쌍을 통해 수행**한다.
  - **S2.0 vs S2-B 구현 분담**: S2.0은 정규화된 `SdfData` 필드 위의 순수 타입·조회 메서드와 `parse_sdf`/`load_sdf` 스텁을 고정하고, S2-B는 `parse_sdf`/`load_sdf`(렉싱·정규화·추출) 구현에 집중해 동일 함수를 중복 작성하지 않는다.

#### 6. 이중 도메인 계층·물리 해석, DEF 넷 핀 & `alu_syn.vg` 정합 (`src/phys/*`, `src/sta/overlay.rs`)
- **S2.0 선행 확인 (S1 `alu_syn.vg` 리프 이름 동결)**:
  - S2.0 착수 시 `main`에 병합된 `fixtures/synopsys/alu_syn.vg`와 `fixtures/synopsys/mini_stdcell.lib`에서 실제 존재하는 인스턴스·셀 타입(`FA_X1` 등 핀명 포함)·넷·비트 연결을 전수 확인해 Track S2-A/B/C 착수 노트에 고정한다(v1.0의 `u_alu/U_ADD_0/COUT (sky130_fd_sc_hd__fa_1)`은 예시일 뿐 전제하지 않는다).
- **S2.0 물리 확장 2건 (분기 전 선행 고정)**:
  1. **DEF 넷 핀 쌍 수집 (`src/phys/def_lef.rs`, `src/phys/mod.rs`)**: 현재 `def_lef.rs:646-648`이 건너뛰는 `( component pin )` 연결을 `PhysNetMeta.pins: Vec<(SmolStr, SmolStr)>`로 수집한다(특수 넷 포함, 기존 테스트 불변). 이를 통해 단독 DEF에서도 SDF `INTERCONNECT` 양 끝 핀 매칭과 실제 클럭 핀 연결 판정이 가능하다.
  2. **공용 DEF 이름 매칭 헬퍼 (`src/phys/cross_probe.rs`)**: 기존 비공개 `plain`/`cuts`/`Scope::bus`의 핵심 규칙(이스케이프되지 않은 `divider` 분할, `u_dec\/x` 미분할, 설정된 `bus_bit_chars` 숫자 비트 정합, 모호하지 않은 접미사, 1회 사용 하위 모듈)을 최소 `pub(crate)` 헬퍼로 개방해 S2-C가 재사용한다(별도 매핑 엔진 중복 금지).
- **상위 박스 투영 vs 실제 리프 매칭 분리**:
  - `ResolvedPoint`는 매칭 수준(`ExactLeaf` vs `ProjectedOwner`)과 원본 핀 문자열을 함께 보관한다.
  - `HierarchyPath`(`Vec<InstanceId>`)에서 실제 인스턴스 이름 경로를 복원해 **세그먼트 경계**로 매칭하고, 다른 분기의 동명 포트는 제외한다.
  - 계층 RTL `02_alu_hier.v`의 `u_alu` 내부는 `assign` 두 개뿐이므로 drill-down 성공 검증은 `u_alu/a[0]`·`u_alu/y[0]` 등 실제 내부 포트/넷으로 수행하고 존재하지 않는 합성 게이트를 억지 매칭하지 않는다.
  - 평탄화 이름은 `전체 이름 → 마지막 /pin 제거 → 상위 소유자` 순으로 찾고, `u_rf → u_alu → u_rf`처럼 동일 박스를 재방문하면 박스 강조·별표·라벨은 박스별로 병합하되 **단계 표 행과 왕복 플라이라인 순서는 그대로 보존**한다.
- **물리 조회 키 vs Scene 선택 키 & LEF 유무**:
  - 물리 오버레이 함수는 `rtl_ctx: Option<(&Design, ModuleId, &CrossProbeMap)>`를 받아 Split(`query_viewport`의 `xprobe.resolve` 결과 키)과 단독 Layout/`export_scene`(`PhysicalCell`/`PhysicalNet` 키) 양쪽의 실제 Scene 키로 도형을 찾는다(`clk`의 RTL `Net`↔`Port` 역조회 포함).
  - 원래 비트명을 보존하며 `alu_result[31]`을 DEF의 유일한 `alu_result[0]`로 오매칭하거나 동일 버스 전체 비트를 자동으로 경로에 넣지 않는다.
  - 도형은 스키매틱의 `Symbol`/블록 `Rect`/넷 `Polyline`과 DEF의 배선 `Rect`/`Polygon`을 구별한다. LEF가 없는 점 컴포넌트(`!comp.has_lef_size`)는 원점 마커·라벨로 표시하고 박스 강조 테스트는 `--lef`를 제공한다.
- **클럭 수신 셀 판정 (팬아웃 추측 금지)**:
  - S1 Liberty `CLK` 핀 메타데이터와 실제 핀 연결(RTL `PortConn` / DEF `PhysNetMeta.pins`)로 수신 셀을 판정한다. 클럭 핀 근거가 없으면 클럭 루트·연결 핀 표시까지만 수행하고 전체 팬아웃을 클럭 셀로 추정하지 않는다.
- **SDF 오버레이 결합**:
  - `apply_timing_to_schematic` / `apply_timing_to_layout`는 `report: Option<&TimingReport>`와 `sdf: Option<&SdfData>`를 모두 받는다. `--timing + --sdf`에서는 매칭된 단계 라벨에 SDF 출처·ns 값을 병기하고 리포트 `slack`을 보존하며, 단독 `--sdf`에서는 가짜 경로나 슬랙 없이 매칭된 셀·배선 아크에 SDF ns 라벨을 `LayerId::TIMING_PATH`로 표기한다.

#### 7. 렌더러·SVG·Box·Raster 정합 (`src/export/svg.rs`, `src/render/box_tui.rs`, `src/render/raster.rs` — Track S2-C 전담)
- **`src/export/svg.rs`**:
  - **스키매틱 Plotter**: `item.layer.is_overlay()`인 `Rect`를 전역 마스크 수집(`masks`)과 `hatch(...)` 호출에서 제외해 오버레이 강조 박스가 기존 배선을 자르거나 셀 위를 해칭하지 않게 한다(기존 블록 가림은 100% 유지). 오버레이 경로선(`layer.id.is_overlay()`)에는 블록 마스크를 면제한다.
  - **물리 SVG (`write_physical_svg` / `phys_primitive`)**: `double_border == true`일 때 안쪽 테두리를 그리고, 방향 화살표/마커가 일반 비아 사각형과 구분되게 처리한다(또는 S2-C가 짧은 방향 선분으로 화살표 생성).
  - **단색 Plotter 가독성**: 색 없이도 읽히도록 상태(`VIOLATED`/`MET`), 슬랙(ns), `max(Incr)` 표시(`★`/`*`), 클럭 주기를 라벨 텍스트에 포함한다.
- **`src/render/box_tui.rs`**:
  - `item.layer.is_layout() || item.layer.is_overlay()` 전환 시 `painter.wires` 버퍼를 비워(`wires.fill(WireCell::default())`) 오버레이 경로선이 기존 배선과 접속(`┼`/`┬`)으로 합쳐지지 않게 한다. 오버레이 강조 `Rect`는 `fill: None`으로 두어 내부 문자를 살린다.
- **`src/render/raster.rs`**:
  - 5×7 비트맵 폰트에 `★` 글리프를 추가하거나 래스터 출력 시 `*`로 매핑해 Kitty/Sixel에서 `?`로 깨지지 않게 한다.

#### 8. TUI 초기 주입 · 리로드 · 키바인딩 · 숫자키 · Inspector · 범례 · `HELP` (`src/tui/*` — Track S2-D 전담)
- **초기 주입 & `scene_gen` 갱신**:
  - `App::with_surface`는 `show_module`을 거치지 않고 첫 장면을 만들고, `layout_with_surface`는 이미 `set_view`를 끝낸다. 따라서 `App::set_sta(&mut self, sta: StaBundle)`는 `sta` 상태를 설정(`show_timing = sta.timing.is_some() || sta.sdf.is_some()`, `show_clocks = sta.sdc.as_ref().is_some_and(|s| s.has_clock_overlay())`)하고 `bump_overlay()`를 호출한 뒤, 현재 스키매틱/레이아웃 장면에 즉시 오버레이를 적용하고 `put_scene`을 거쳐 `scene_gen`을 갱신한다(동일 카메라라도 Kitty 이전 프레임 재사용 차단, 카메라 리셋·P&R 재시작 불필요).
  - S1의 `P` 토글(`toggle_pg` → 스키매틱 재구성) 시에도 활성 STA 오버레이를 재적용해 PG 핀 표시 전환 전후 동일한 STA 경로·클럭이 한 벌씩 유지되게 한다.
- **`App::reload()` 순서 수정**:
  - `src/tui/app.rs:668-675`에서 현재 `relayout()` 뒤에 `CrossProbeMap::build`가 오던 순서를 조정해, 물리 레이아웃이 있으면 새 `Design`에 대해 **`CrossProbeMap`을 먼저 재생성**한 뒤 스키매틱 `relayout()`과 물리 `requery()`(`last_query = None`)를 실행한다. `StaState`는 이름 기반 `StaBundle`과 인덱스/토글만 보관하고 `InstanceId`/`NetId`를 캐시하지 않으므로 댕글링 ID가 생기지 않는다.
  - **`--watch` 감시 주의사항**: `--watch`는 RTL 뷰 전용이며 입력 파일의 상위 디렉터리를 감시하므로 같은 폴더의 `.rpt`/`.sdc`/`.sdf` 저장이 RTL 재로드(`LoadConfig::load`)를 유발할 수 있으나, 보조 STA 파일 자체를 재파싱하지는 않는다(갱신된 STA 반영은 재실행 필요).
- **키바인딩 & `LayerId` 기반 숫자키**:
  - `t`: `self.pane_view(right) == ViewMode::Pnr` 분기를 우선 유지(RTL 단독에서 `v`로 진입한 P&R/Split 우측 팬 포함)해 혼잡도 히트맵을 보존하고, 스키매틱/레이아웃 팬에서 타이밍 리포트 또는 SDF가 로드된 경우 `toggle_timing_overlay()`를 실행한다.
  - `{` / `}`: 타이밍 리포트가 로드된 경우 `active_path`를 래핑 순환하고 `show_timing = true`로 켠 뒤 `bump_overlay()` + 양쪽 팬 갱신(`[`/`]`·모달·키 반복 규칙 무변경).
  - `x`: 클럭/I/O 지연이 있는 SDC가 로드된 경우 `show_clocks`를 토글하고 `bump_overlay()` + 양쪽 팬 갱신.
  - **숫자키 `1-9`**: 고정 인덱스 `5`/`6`을 가정하지 않고, 선택된 인덱스(`digit - 1`)에 놓인 레이어의 **실제 `LayerId`**를 확인해 `LayerId::TIMING_PATH` → `toggle_timing_overlay()`, `LayerId::CLOCK_TREE` → `toggle_clock_overlay()`로 위임하고 **즉시 반환**한다(`schematic_layers` 벡터나 `Scene`을 이중 반전 금지). 물리 뷰의 레이어 목록·숫자키·불투명도는 기존대로 `phys.layers`만 다루며 `5`/`6`은 조회 후 Scene에만 덧붙인다.
- **Inspector 조기 반환 처리 · 범례 잘림 방지 · `HELP` 배열**:
  - `inspector_lines()`는 `item_lines()`가 `PhysicalCell`·`PhysicalNet`·단독 `Chip`에서 조기 반환한 결과 뒤에, **동일 `inspector_cache` 항목 안에서** 공통 STA 요약(경로 Startpoint→Endpoint, Path Group, Check 종류 원문/Setup/Hold, Slack, `★ Max Incr` 단계, 단계별 지연 표) 및 선택 대상(Split에서 하위 모듈을 보며 top `mod_id`를 선택한 경우 포함)의 매칭 SDC 제약·SDF 셀 vs 배선 아크 분해를 덧붙인다.
  - `view.rs`: 기존 스키매틱/레이아웃 하단 범례가 125/121칸이라 끝에 붙이면 80~120열에서 잘린다. 활성 STA 키 힌트(`t` `{}` `x`)는 **범례 앞쪽**에 배치하고, 상단바 슬랙 배지(`[STA: 1/3 -0.42ns VIOLATED]`)도 잘리지 않게 우선 배치한다.
  - `modals.rs::HELP`: 고정 길이 배열 크기를 새 항목 3개(`t`, `{ / }`, `x`)만큼 정확히 증가시키고, 기존 테스트(`tests/phase2_integration.rs:135`, `tests/tui_integration.rs:682-684`) 보존을 위해 `"m"` 다음·`"Search its cells and nets"` 이전에 삽입한다.
- **인터랙티브 `e` SVG 내보내기**: `ViewMode::Layout`의 `phys.export_scene(visible_filter)` 결과(잘린 뷰포트가 아닌 현재 보이는 레이어 기준 전체 장면)에도 활성 STA/SDC/SDF 오버레이를 적용한 뒤 저장한다.

#### 9. CLI 배선 · `--mode pnr` 전면 거부 · 단독/조합 검증 매트릭스 (`src/main.rs` — Wave S2.2 전담)
- **`StaArgs` 배치 및 충돌 차단**:
  - `#[derive(Debug, Clone, Default, clap::Args)] struct StaArgs { #[arg(long, value_name = "FILE")] timing: Option<PathBuf>, #[arg(long, value_name = "FILE")] sdc: Option<PathBuf>, #[arg(long, value_name = "FILE")] sdf: Option<PathBuf> }`를 `ViewArgs`, `LayoutArgs`, `Command::Export`에 **각 1회** flatten한다. `LoadConfig`와 `RtlArgs::given`에는 절대 넣지 않는다(단독 레이아웃 오거부 방지).
  - `open()`(RTL 및 단일 물리 파일 분기 양쪽)과 `open_layout()`(RTL 유무 양쪽) 모두 `ViewerOptions { show_pg, sta }`를 통해 `run_with_options` / `run_layout_with_options`로 전달한다.
  - 루트 옵션(`sililand --timing a.rpt top.v`), 서브커맨드(`sililand schematic --timing a.rpt top.v`), 가변 인자 앞 배치(`sililand layout file.def --rtl top.v --lib cells.lib --timing a.rpt`)를 모두 검증한다.
- **출력 파일 보호 및 `--mode pnr` 전면 거부**:
  - `Command::Export`에서 입력 파싱 및 `File::create` 전에, `--mode pnr`(**SVG와 `.def`/`.DEF` 출력 모두**)에 `--timing`/`--sdc`/`--sdf`가 하나라도 주어지면 `reject(...)`로 즉시 거부한다(`-o *.def`의 경우 DEF 전용 설명 우선). 물리 오버레이 내보내기는 DEF 입력으로 실행한다.
- **입력 조합별 TUI · SVG 검증 매트릭스**:

| 입력 조합 | TUI 및 SVG에서 검증할 필수 결과 |
|---|---|
| `--timing`만 | 경로 0번으로 시작. `layer-timingpath`에 실제 지연·상태·연결 도형 존재. **`layer-clocktree` 그룹 미생성**. |
| `--sdc`만 | 클럭 또는 I/O 지연 존재 시 `layer-clocktree` 기본 ON. 예외(`false_path`/`multicycle`)만 있으면 `layer-clocktree` 없이 Inspector에 대상 제약 표시. 가짜 경로·슬랙 생성 금지. |
| `--sdf`만 | TUI Inspector에서 선택 셀·넷의 SDF 아크 지연 표시. SVG는 `layer-timingpath`에 매칭 셀·배선 SDF 출처/ns 라벨 표기(가짜 슬랙 생성 금지). |
| `--timing` + `--sdc` + `--sdf` | `layer-timingpath`·`layer-clocktree` 두 그룹 모두 비어 있지 않은 도형과 실제 지연·슬랙·SDF 값 포함. 동일 단계가 스키매틱 리프와 물리 소유자에 대응. TUI `e`는 활성 경로/토글, CLI는 기본값 적용. |
| `--layers` + `e` | `--layers`는 PDK 레이어만 필터링. CLI는 필터된 전체 장면에, TUI 물리 `e`는 현재 보이는 레이어의 전체 장면에 오버레이를 올려 저장(잘린 뷰포트 저장 금지). |

---

### 2.2 파일 소유권 표 (Wave S2.1 파일 중복 = ∅) & 3단계 실행 흐름

> **워커 위생 규칙 (전 트랙 필수)**: 모든 워커와 오케스트레이터는 **절대 `rm -rf`를 실행하지 않는다(NEVER run `rm -rf`)**. 임시 파일 정리가 필요하면 `tests` 내부 `tempfile`/고유 임시 파일 단건 삭제만 사용한다.

| 단계 / 트랙 | 브랜치 | 배타적 편집 파일 (Write Set) | 비고 |
|---|---|---|---|
| **S2.0** (계약·DEF 핀·`ViewerOptions`·`overlay_gen`) | `main` (분기 전) | `src/scene.rs`, `src/lib.rs`, `src/sta/{mod,timing,sdc,sdf,overlay}.rs`, `src/phys/{mod,def_lef,cross_probe}.rs`, `src/tui/{mod,app,inspector}.rs` | 선행 1커밋; S1 `alu_syn.vg` 리프 확인 + 게이트 통과 후 분기 |
| **Track S2-A** (Timing + SDC) | `feat/s2-timing-sdc` | `src/sta/timing.rs`, `src/sta/sdc.rs`, `fixtures/synopsys/alu_timing.rpt`, `fixtures/synopsys/alu.sdc`, `tests/sta_parsers.rs` | `sta/{mod,sdf,overlay}.rs`·`tui/*`·`phys/*` 미접촉 |
| **Track S2-B** (SDF) | `feat/s2-sdf` | `src/sta/sdf.rs`, `fixtures/synopsys/alu.sdf`, `tests/sta_sdf.rs` | `sta/{mod,timing,sdc,overlay}.rs`·`tui/*`·`phys/*` 미접촉 |
| **Track S2-C** (이중 오버레이 + 렌더러) | `feat/s2-overlay` | `src/sta/overlay.rs`, `src/export/svg.rs`, `src/render/box_tui.rs`, `src/render/raster.rs`, `tests/sta_overlay.rs` | S2.0 공개 타입 직접 생성해 독립 검증; `tui/*`·`sta/{mod,timing,sdc,sdf}.rs` 미접촉 |
| **Track S2-D** (TUI 학습 UX) | `feat/s2-tui` | `src/tui/sta_state.rs`, `src/tui/{mod,app,input,view,inspector,modals}.rs`, `tests/tui_sta.rs` | S2.0 공개 타입으로 독립 검증; `main.rs`·`scene.rs`·`sta/*`·`export/*`·`render/*` 미접촉 |
| **Wave S2.2** (CLI·E2E·문서) | `main` (병합 후) | `src/main.rs`, `tests/cli_validation.rs`, `tests/sta_e2e.rs`, `README.md` | 4개 트랙 병합 후 최종 배선·실제 픽스처 E2E·게이트 |

```text
[S2.0 공용 계약 고정 (main, Orchestrator — 선행 1커밋)]
  - src/scene.rs: LayerId::TIMING_PATH(5), CLOCK_TREE(6), is_overlay(), Layer::timing_path/clock_tree, Scene::max_base_z()
  - src/lib.rs + src/sta/{mod,timing,sdc,sdf,overlay}.rs: 공용 타입·순수 조회 메서드·파서/오버레이 시그니처 스텁
  - src/phys/{mod,def_lef,cross_probe}.rs: PhysNetMeta.pins (DEF `( comp pin )` 수집) + 공용 DEF 이름 매칭 헬퍼
  - src/tui/{mod,app,inspector}.rs: ViewerOptions.sta, App.overlay_gen + bump_overlay(), set_sta() 스텁, QueryKey(4→5), InspectorKey(3→4)
  - 병합된 S1 fixtures/synopsys/{alu_syn.vg,mini_stdcell.lib} 실제 리프·핀명 확인 기록 + 게이트 통과 후 분기
        │
        ├──▶ [Wave S2.1 / Track S2-A] feat/s2-timing-sdc  (timing.rs, sdc.rs, alu_timing.rpt, alu.sdc, tests/sta_parsers.rs)
        ├──▶ [Wave S2.1 / Track S2-B] feat/s2-sdf         (sdf.rs, alu.sdf, tests/sta_sdf.rs)
        ├──▶ [Wave S2.1 / Track S2-C] feat/s2-overlay     (overlay.rs, export/svg.rs, render/{box_tui,raster}.rs, tests/sta_overlay.rs)
        └──▶ [Wave S2.1 / Track S2-D] feat/s2-tui         (tui/sta_state.rs + tui/{mod,app,input,view,inspector,modals}.rs, tests/tui_sta.rs)
        │
        ▼ (4개 브랜치 main 순차 병합 — 파일 충돌 0건 + cargo test 통과)
[Wave S2.2 CLI 통합 & E2E 검증 (main, Orchestrator)]
  - src/main.rs: StaArgs(--timing/--sdc/--sdf) → ViewerOptions + --mode pnr(SVG/DEF) 선행 거부 + Export 오버레이 배선
  - tests/sta_e2e.rs + tests/cli_validation.rs: 실제 픽스처 E2E (단독/조합 매트릭스, 비어 있지 않은 도형·지연·슬랙, Split, `e` 내보내기)
  - README.md: S2 CLI 플래그, 키바인딩(t, {/}, x), 학습 워크플로 현행화
  - 최종 게이트: cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
```

---

## 3. 가드·과설계 감사 반영 (Added Guards & Left Out)

### Added Guards

| Guard | 일반 사용 시 도달 조건 | 사용자가 보는 결과 |
|---|---|---|
| **`--mode pnr`(SVG·DEF 모두)에 STA 플래그 거부 (`main.rs`)** | `sililand export ... --mode pnr --timing rpt -o out.svg` 또는 `-o out.def`(`.DEF` 포함) 실행 | 입력 파싱 및 `File::create` 전에 거부되어 기존 파일이 보존되고, DEF 출력은 DEF 전용 안내, P&R SVG는 `--mode pnr` 미적용 안내를 출력 |
| **경로 0건 또는 잘린 타이밍 리포트 거부 (`timing.rs`)** | `--timing`에 다른 파일(`.v`/`.sdc`)이나 `slack`이 누락된 잘린 리포트 전달 | `<path>: no complete timing paths found (expected PrimeTime/DC/ICC2 report_timing or OpenSTA report_checks -format full)` 오류로 종료(누락 slack을 `MET`로 채우지 않음) |
| **지원 제약 0건 비어 있지 않은 SDC 거부 (`sdc.rs`)** | `--sdc`에 명령이 들어 있으나 지원 6종 제약이 0건인 파일 전달 | `<path>: no supported SDC constraints found` 오류로 종료(공백·주석만 있는 빈 파일은 토글 없는 빈 제약으로 처리; 혼재 파일은 `ignored_commands` 1회 안내) |
| **`(DELAYFILE ...)` 헤더·괄호·단위 오류 거부 (`sdf.rs`)** | `--sdf`에 IEEE 1497 SDF가 아닌 파일, 미닫힘 괄호, 잘못된 `TIMESCALE` 전달 | `<path>: expected IEEE 1497 SDF (DELAYFILE ...)` 등 파일·원인 포함 평문 오류로 종료(생략 삼중값·없는 아크를 `0 ns`로 바꾸지 않음) |
| **P&R 뷰 `t` 키 분기 유지 (`input.rs`)** | P&R 뷰(또는 Split의 P&R 팬)에서 타이밍 리포트 로드 상태로 `t` 입력 | 기존대로 P&R 혼잡도 히트맵이 토글되고, 스키매틱/레이아웃 팬에서만 타이밍 오버레이가 토글됨 |

### Left Out, and the Result

- **Tcl 제어 흐름·변수 평가 (`if`/`foreach`/`proc`/`set`/`source`/`$var`)**: `sdc.rs`는 정적 SDC 6종만 파싱한다. 동적 명령은 블록 전체를 건너뛰며(`ignored_commands` 집계), 동적 생성 제약은 표시하지 않는다.
- **내장 STA 지연 계산 / 슬랙 재계산 엔진 / SDF 조건식 평가**: `sililand`는 외부 도구가 생성한 `report_timing`/`report_checks`와 SDF를 시각화할 뿐 `.lib` 기반 슬랙 재계산이나 `COND` 불리언 평가를 수행하지 않는다.
- **SDF `TIMINGCHECK` 및 `INCREMENT` 적용**: `sdf.rs`는 `DELAY/ABSOLUTE` 아래의 `IOPATH`·`INTERCONNECT`만 파싱하며 `TIMINGCHECK`·`INCREMENT` 블록은 괄호 깊이로 통째로 건너뛴다.
- **SPEF 기생 RC 파싱 및 배선 세그먼트별 RC 히트맵**: Phase S2는 SDF `INTERCONNECT` 아크와 물리 플라이라인·넷 강조까지만 제공하며, SPEF 기생 RC는 Phase S3(`LayerId::PARASITIC_RC = LayerId(7)`)가 맡는다.
- **GDS에서 회로 연결 복원**: 현행 GDS 로더는 합성 참조명과 빈 넷 목록을 반환하므로, 물리 넷/핀 연결 E2E 기준은 DEF+LEF(`alu_sky130.def` + `alu_sky130.lef`)를 사용한다.
- **`--watch`의 `--timing`/`--sdc`/`--sdf` 자동 재파싱**: `--watch`는 RTL 뷰 전용이며 입력 파일의 상위 디렉터리를 감시하므로 같은 폴더의 `.rpt`/`.sdc`/`.sdf` 저장이 RTL 재로드(`LoadConfig::load`)를 유발할 수는 있으나, STA 보조 파일 자체를 다시 읽지는 않는다. 갱신된 리포트·제약·지연을 보려면 명령을 다시 실행한다.
- **`pnr`·`flow` 서브커맨드의 `--timing`/`--sdc`/`--sdf` 플래그**: Phase S2 CLI 플래그는 기본/`schematic`, `layout`, `export`에만 연결한다.

---

## 4. 트랙별 워커 Brief

### Brief S2.0 — Orchestrator (`main`, Wave S2.1 분기 전 선행 1커밋)
```text
Goal: Lock all shared Phase S2 contracts on `main` before branching Tracks S2-A..S2-D: reserve `LayerId::TIMING_PATH(5)` and `LayerId::CLOCK_TREE(6)` with `is_overlay()` and overflow-safe `Scene::max_base_z()`, capture DEF `( comp pin )` pairs in `PhysNetMeta.pins`, expose the minimal shared DEF name-matching helper from `src/phys/cross_probe.rs`, freeze `src/sta/` types + pure lookup helpers + stub signatures, and wire `ViewerOptions.sta: Option<StaBundle>`, `App.overlay_gen: u64` + `bump_overlay()`, `App::set_sta` stub, `QueryKey` (4→5), and `InspectorKey` (3→4).
Size: core about 190 lines; stop and report if new/rewritten product code reaches 570 lines
Don't: add `TIMING_PATH`/`CLOCK_TREE` to `Layer::default_schematic_layers()` or `default_pnr_layers()`; add runtime dependencies to `Cargo.toml`; add `gen` field on any struct (Rust 2024 reserved keyword); add `run_with_sta`/`run_layout_with_sta`; add `interconnects_for_net(&str)` on `SdfData`; implement full parsers, overlay geometry, or renderer changes here; touch `src/main.rs`, `src/export/svg.rs`, or `src/render/*`; NEVER run `rm -rf`.
Done when:
  - `src/scene.rs` defines `LayerId::TIMING_PATH = LayerId(5)`, `LayerId::CLOCK_TREE = LayerId(6)`, `LayerId::is_overlay(self) -> bool` (`matches!(self.0, 5 | 6)`), `Layer::timing_path(visible: bool)` (`z_order: 950`), `Layer::clock_tree(visible: bool)` (`z_order: 900`), and `Scene::max_base_z(&self) -> i32` (computing max `z_order` over `!l.id.is_overlay()` only).
  - `src/phys/mod.rs` and `src/phys/def_lef.rs` add `pub pins: Vec<(SmolStr, SmolStr)>` to `PhysNetMeta` capturing DEF `( comp pin )` connections (existing tests pass unmodified); `src/phys/cross_probe.rs` exposes minimal `pub(crate)` DEF name-matching helper(s) preserving unescaped divider splitting and configured `bus_bit_chars`.
  - `src/lib.rs` exports `pub mod sta;`; `src/sta/mod.rs` defines `StaBundle` (`load`, `is_empty`) and re-exports all public types from `timing`, `sdc`, `sdf`, `overlay`.
  - `src/sta/timing.rs` defines `TimingReport`, `TimingPath` (separating `launch_clock_points` and `data_points`, preserving `check_kind: SmolStr`, `path_type`, `slack_ns`, `status`, optional `incr`/`path` on `TimingPoint`, pure `max_incr_stage()`, `is_violated()`, `data_path_points()`, `cell_vs_net_totals() -> Option<(f64, f64)>`), `TimingPoint`, `PathType`, `SlackStatus`, `EdgeDir`, and stub `parse_timing`/`load_timing`.
  - `src/sta/sdc.rs` defines `SdcConstraints` (with `ignored_commands`, `has_clock_overlay()`, `clocks_for_port()`, `io_delays_for_port()`, `exceptions_for()`), `SdcTarget` (`Port`/`Pin`/`Net`/`Cell`/`Clock`/`AllInputs`/`AllOutputs`/`Bare`), `ClockDef`, `GeneratedClockDef` (separate `source` & `target`), `IoDelay` (signed `delay_ns`, `min`/`max`), `IoDelayKind`, `TimingException` (`from`/`through`/`to`, `multicycle`, `setup`/`hold`), `ExceptionKind`, and stub `parse_sdc`/`load_sdc`.
  - `src/sta/sdf.rs` defines `SdfData` (endpoint-pin normalized `cells`/`interconnects`, pure `cell_delays_for()`, `interconnects_for_inst()`, `interconnects_matching_pins()`, `cell_vs_wire_ns()`), `SdfCell`, `SdfIoPath` (separate `rise` & `fall: Option<DelayTriplet>`, `cond: Option<SmolStr>`), `SdfInterconnect` (`from_pin`, `to_pin`, `rise`, `fall`), `DelayTriplet` (`min`/`typ`/`max: Option<f64>`, `representative()`), and stub `parse_sdf`/`load_sdf`.
  - `src/sta/overlay.rs` defines `ResolvedPoint` (distinguishing exact leaf vs owner projection + raw pin), `OverlaySummary`, and stub `apply_timing_to_schematic`, `apply_timing_to_layout` (accepting `Option<&TimingReport>`, `Option<&SdfData>`, and `rtl_ctx: Option<(&Design, ModuleId, &CrossProbeMap)>` on layout), `apply_clocks_to_schematic`, `apply_clocks_to_layout` (stubs only ensure the layer exists with `visible` and overflow-safe Z-order so S2-D can test toggles independently).
  - `src/tui/{mod,app,inspector}.rs` extends S1's `ViewerOptions` with `pub sta: Option<StaBundle>`, adds `App.overlay_gen: u64` + `App::bump_overlay(&mut self)` + `App::set_sta(&mut self, StaBundle)` stub, appends `overlay_gen` once to `QueryKey` (4→5) and `InspectorKey` (3→4) while preserving S1's 6-field `LoadConfig` and all existing `run*`/`App::new*` signatures.
  - Exact leaf instance names, cell types, pin names, and net/bit connections in merged S1 `fixtures/synopsys/alu_syn.vg` and `fixtures/synopsys/mini_stdcell.lib` are verified and recorded in the Track S2-A/B/C kickoff note; `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` pass.
Objections: one section in the report, with file:line evidence
```

### Brief S2-A — Track S2-A (`feat/s2-timing-sdc`, Timing Report & Static SDC Parsers)
```text
Goal: Implement Synopsys PrimeTime/DC/ICC2 `report_timing` and OpenSTA `report_checks -format full` parsing in `src/sta/timing.rs` and balanced-token static SDC 6-command parsing in `src/sta/sdc.rs`, plus canonical learning fixtures `fixtures/synopsys/alu_timing.rpt` and `fixtures/synopsys/alu.sdc`.
Size: core about 320 lines (excluding tests and fixtures); stop and report if new/rewritten product code reaches 960 lines
Don't: build a Tcl evaluator or execute `$var`/`foreach`/`if`/`proc`/`set`/`source`; fabricate `0.0 ns` for numeric-less `(net)` rows or `MET` for truncated paths; borrow SDF `TIMESCALE` for report/SDC units; change public struct definitions or signatures locked in S2.0; edit `src/sta/{mod,sdf,overlay}.rs`, `src/phys/*`, `src/tui/*`, `src/export/*`, `src/render/*`, or `src/main.rs`; NEVER run `rm -rf`.
Done when:
  - `parse_timing` splits paths on `Startpoint`, closes the data section at the FIRST `data arrival time` (ignoring subsequent negated `-1.87`/`-0.10` summary duplicates), excludes capture clock/check/summary lines from `data_points`, separates launch clock buffers before startpoint into `launch_clock_points`, parses columns from table headers (handling `Fanout`/`Cap`/`Slew`, `*`/`&` annotations, 2-line wrapped rows joined only when followed by a numeric table row), keeps numeric-less `(net)` rows with `None` delays, computes `cell_vs_net_totals()` only on separable arcs, preserves both `slack_ns` + `SlackStatus` (`MET`/`VIOLATED`) and verbatim non-setup/hold check names (`recovery`/`removal`), and rejects truncated paths lacking `slack` or 0-path files with a plain actionable error.
  - `parse_sdc` folds `\` line continuations, splits top-level commands while tracking quotes/braces/brackets/escapes (`#` comments only at command start), skips entire dynamic/unknown blocks (including multi-line `if {0} { ... }`) as single `ignored_commands` entries, handles nested brackets like `[get_ports {instr[0] instr[1]}]`, preserves `SdcTarget` kinds (`Port`/`Pin`/`Net`/`Cell`/`Clock`/`AllInputs`/`AllOutputs`), preserves `source` vs `target` on `create_generated_clock` (computing derived period only when master & static factor are known), preserves negative I/O delays, `-min`/`-max`, `-from`/`-through`/`-to`, and multicycle count + `-setup`/`-hold`. Empty/comment-only SDC returns empty constraints; non-empty files with 0 supported constraints return a plain error.
  - `fixtures/synopsys/alu_timing.rpt` (3 paths in ns: Setup VIOLATED with clear max-`Incr` stage, Setup MET, Hold VIOLATED) and `fixtures/synopsys/alu.sdc` use the exact S2.0-verified leaf/cell/pin/net names from S1 `alu_syn.vg` + `mini_stdcell.lib` while aligning with `02_alu_hier.v` and `alu_sky130.def`.
  - `tests/sta_parsers.rs` verifies PrimeTime + OpenSTA `report_checks -format full` (including negated arrival repeat, Fanout/Cap/Slew, numeric-less `(net)`, launch clock separation, wrapped rows, recovery/removal verbatim check, truncated-path rejection), all 6 SDC commands (including multi-line `if {0} { ... }` skip, nested `[get_ports {a[0] a[1]}]`, negative I/O delay, `-min`/`-max`, multicycle, empty vs unsupported error); `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` pass.
Objections: one section in the report, with file:line evidence
```

### Brief S2-B — Track S2-B (`feat/s2-sdf`, IEEE 1497 SDF Parser)
```text
Goal: Implement an IEEE 1497 SDF delay parser (`TIMESCALE`, `DIVIDER`, `CELL`/`CELLTYPE`/`INSTANCE`, `DELAY`/`ABSOLUTE`, `IOPATH` with `(posedge|negedge)` and `(COND ...)`, `INTERCONNECT`, and `min:typ:max` triplets) in `src/sta/sdf.rs`, plus `fixtures/synopsys/alu.sdf`.
Size: core about 220 lines (excluding tests and fixtures); stop and report if new/rewritten product code reaches 660 lines
Don't: default `DIVIDER` to `/` (IEEE 1497 default is `.`); sum rise + fall delays; treat empty triple slots `(::0.15)`/`()` as `0.0`; recursively extract `IOPATH`/`INTERCONNECT` outside `DELAY/ABSOLUTE` (skip `INCREMENT` and `TIMINGCHECK` wholesale by balanced parens); add `interconnects_for_net(&str)` or duplicate S2.0 query methods; add external dependencies; change public struct definitions or signatures locked in S2.0; edit `src/sta/{mod,timing,sdc,overlay}.rs`, `src/phys/*`, `src/tui/*`, `src/export/*`, `src/render/*`, or `src/main.rs`; NEVER run `rm -rf`.
Done when:
  - `parse_sdf` lexes S-expressions with `//` and `/* ... */` comments, quoted strings, and escaped identifiers; validates the `(DELAYFILE ...)` root and balanced parens (plain error otherwise); defaults `DIVIDER` to `.` (accepting explicit `.` or `/`, splitting only unescaped dividers and leaving numbers/quotes/comments untouched); supports empty `(INSTANCE)` scope without dropping its `INTERCONNECT` entries; parses `TIMESCALE` (default `1 ns`, accepting both `100 ps` and `100ps`, multipliers `1`/`10`/`100`/decimals, units `s`..`fs`) and scales values to ns ONCE on parse.
  - Strictly scopes extraction under `(CELL ... (DELAY (ABSOLUTE ...)))`, skipping `(INCREMENT ...)` and `(TIMINGCHECK ...)` cleanly; separates `IOPATH` rising and falling `DelayTriplet`s (preserving `None` for empty slots in `(::0.15)`, `(0.1::0.2)`, `(0.1::)`, `()` and preserving `min`-only semantics); keeps `COND` expressions separate from `IOPATH` pins/triplets; stores `(INSTANCE)`-normalized endpoint pin pairs (`from_pin`, `to_pin`) for `INTERCONNECT`.
  - `fixtures/synopsys/alu.sdf` annotates `alu_top` cells and endpoint interconnects using the exact S2.0-verified leaf/pin names from S1 `alu_syn.vg` + `mini_stdcell.lib` and `02_alu_hier.v`/`alu_sky130.def`.
  - `tests/sta_sdf.rs` verifies `alu.sdf`, default `.` divider vs explicit `/`, empty `(INSTANCE)`, `100 ps` vs `100ps` scaling, partial/empty triplets, separate rise/fall `IOPATH`, `(posedge ...)`/`(COND ...)`, `INCREMENT` & `TIMINGCHECK` skipping, endpoint pin queries, and invalid-file/unclosed-paren rejection; `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` pass.
Objections: one section in the report, with file:line evidence
```

### Brief S2-C — Track S2-C (`feat/s2-overlay`, Dual-Domain Overlay & Renderer Alignment)
```text
Goal: Implement timing-path, SDF annotation, and SDC clock-domain resolution and overlay primitive generation for both `ir::Design` schematics and `phys::PhysicalLayout` views in `src/sta/overlay.rs`, and align `src/export/svg.rs`, `src/render/box_tui.rs`, and `src/render/raster.rs` with overlay layers.
Size: core about 310 lines (excluding tests); stop and report if new/rewritten product code reaches 930 lines
Don't: emit `design_ref: Some(...)` on ANY overlay decorative item (highlights, polylines, flightlines, arrows, labels must ALL use `design_ref: None`); duplicate `cross_probe.rs`'s mapping engine (use S2.0's shared helper); fabricate clocked cells from all fanout without Liberty `CLK`/pin evidence; pull all bus bits into a path or map `alu_result[31]` to a lone `alu_result[0]`; edit `src/scene.rs`, `src/phys/*`, `src/schematic/*`, `src/tui/*`, `src/main.rs`, or other `src/sta/*.rs`; depend on S2-A/S2-B parsers in tests (construct S2.0 structs directly); NEVER run `rm -rf`.
Done when:
  - Hierarchical & physical resolution distinguishes exact leaf matches from top-box projections, restores `HierarchyPath` IDs to instance-name segments cleanly (excluding sibling-branch port collisions and nonexistent synthesized gates inside `02_alu_hier.v`'s `u_alu`), uses S2.0's shared DEF name helper (keeping `u_dec\/x` unsplit), matches active Scene selection keys (`xprobe.resolve` in Split vs `PhysicalCell`/`PhysicalNet` in standalone Layout, plus `clk` port reverse lookup), joins `SdfData` interconnects via IR `PortConn`/report nets/DEF `PhysNetMeta.pins`, handles LEF-less point components cleanly with origin markers/labels, and merges repeated box highlights (`u_rf → u_alu → u_rf`) while preserving stage order and flightline sequence.
  - `apply_timing_to_schematic` and `apply_timing_to_layout` append `LayerId::TIMING_PATH` at `z_order = 950.max(scene.max_base_z().saturating_add(30))`, emit `design_ref: None` unfilled highlight boxes (red VIOLATED / green MET, distinct amber double-border + `★` label on the max-`Incr` data stage — never claiming slowest cell caused a Hold violation), matched net polylines or inter-stage flightlines, directional arrows, and delay/status/slack labels (annotating matched SDF ns values alongside timing stages or standalone `--sdf` without fabricating slack).
  - `apply_clocks_to_schematic` and `apply_clocks_to_layout` append `LayerId::CLOCK_TREE` at `z_order = 900.max(scene.max_base_z().saturating_add(20))` ONLY when clocks or I/O delays exist, assign deterministic per-clock colors, expand `AllInputs`/`AllOutputs` via `ir::Design` port directions, highlight clock roots/connected pins (and clocked cells only when Liberty `CLK`/pin evidence exists), and emit period/I/O delay badges with `design_ref: None`.
  - `src/export/svg.rs` excludes `layer.is_overlay()` `Rect`s from Plotter mask collection and hatching (preserving existing block masking), exempts overlay path lines from block masks, and renders physical SVG double borders / distinct directional arrows cleanly with status/slack in labels for monochrome Plotter readability.
  - `src/render/box_tui.rs` flushes `painter.wires` on `layer.is_overlay()` transitions so overlay lines do not fuse with underlying wires as junctions; `src/render/raster.rs` adds a `★` 5×7 glyph or maps `★` → `*` so Kitty/Sixel never renders `?`.
  - `tests/sta_overlay.rs` verifies resolution (exact leaf vs projection, `02_alu_hier.v` top + `u_alu` drill-down on `u_alu/a[0]`/`y[0]`, `alu_sky130.def` with & without `--lef`/`CrossProbeMap`, S1 `alu_syn.vg`), hit-testing & `n`/`N` non-interference (including clicking `clk` met2 inside `u_rf`), custom high-Z PDK overflow-safe ordering (`ClockTree < TimingPath`), Plotter/physical SVG output with non-empty `layer-timingpath`/`layer-clocktree`, Box line isolation, and Raster `★` rendering; `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` pass.
Objections: one section in the report, with file:line evidence
```

### Brief S2-D — Track S2-D (`feat/s2-tui`, TUI Learning UX, Keybindings & Inspector)
```text
Goal: Complete TUI integration of `StaBundle` in `src/tui/sta_state.rs` and `src/tui/{mod,app,input,view,inspector,modals}.rs` using S2.0's `ViewerOptions`, `overlay_gen`, `bump_overlay()`, `QueryKey` (5-tuple), and `InspectorKey` (4-tuple).
Size: core about 250 lines (excluding tests); stop and report if new/rewritten product code reaches 750 lines
Don't: add a `gen` field on `StaState` (use `App.overlay_gen` + `bump_overlay()`); add `run_with_sta`/`run_layout_with_sta`; break S1's 6-field `LoadConfig` or existing `App::new*`/`*_with_surface`/`tui::run*` signatures; override `t` in P&R view (including Split right P&R pane); bind `[`/`]`; hardcode number-key indices `5`/`6` (dispatch by actual `LayerId`); touch `src/main.rs`, `src/scene.rs`, `src/sta/*`, `src/export/*`, or `src/render/*`; cache `InstanceId`/`NetId` across `--watch` reloads; expose private `last_query` just for tests; NEVER run `rm -rf`.
Done when:
  - `src/tui/sta_state.rs` holds `StaState` (`bundle`, `active_path`, `show_timing`, `show_clocks` — NO `gen` field). `App::set_sta(&mut self, sta: StaBundle)` enables `show_timing` when timing/SDF exists and defaults `show_clocks = true` when clocks/I/O delays exist, calls `bump_overlay()`, and immediately applies overlays (`Clock → Timing`) to the initial schematic and layout scenes via `put_scene` (advancing `scene_gen` even with unchanged camera). `App::apply_options` wires `ViewerOptions { show_pg, sta }` identically for CLI (`run*_with_options`) and headless tests.
  - `src/tui/input.rs` binds `t` (non-P&R views when timing/SDF loaded; P&R view/pane keeps congestion heatmap) to toggle timing overlay, `{`/`}` (when timing report loaded) to wrap-cycle `active_path` and ensure `show_timing = true`, and `x` (when SDC has clocks/I/O delays) to toggle `show_clocks`. Number keys `1-9` inspect the actual `LayerId` at `digit - 1`, delegate `TIMING_PATH`/`CLOCK_TREE` to the `t`/`x` toggles, and return immediately without double-flipping `schematic_layers`.
  - `App::show_module`, S1's `toggle_pg` schematic rebuild, `App::requery` (using 5-tuple `QueryKey`), and `App::export` (layout `e` full-scene visible-layer SVG export) apply active overlays in `Clock → Timing` order. `App::reload` rebuilds `CrossProbeMap` BEFORE `relayout()`/`requery()` so overlays cleanly rebind to the reloaded design without stale IDs.
  - `src/tui/view.rs` places the colored top-bar `[STA: i/N | slack ... VIOLATED/MET]` badge and active STA key hints (`t` `{}` `x`) near the FRONT of the status/legend line so 80–120 col terminals do not truncate them; `src/tui/modals.rs::HELP` updates its fixed array length (+3) and inserts `t`, `{ / }`, and `x` after `m` and before `"Search its cells and nets"`.
  - `src/tui/inspector.rs` uses 4-tuple `InspectorKey` and appends STA sections AFTER `item_lines()` returns (covering `PhysicalCell`, `PhysicalNet`, and lone `Chip` early returns, as well as top-module selection from a drilled-down Split pane): active path `Startpoint → Endpoint`, `Path Group`, check kind (`Setup`/`Hold` or verbatim), `Slack`, `★ Max Incr` stage (never blaming slowest cell for Hold), step-by-step delay table, and matched SDC constraints + SDF cell-vs-interconnect delay breakdown for the selected item.
  - `tests/tui_sta.rs` constructs S2.0 types directly to verify initial `set_sta` rendering, `t` (schematic + layout vs P&R unchanged), `{`/`}` cycling + `InspectorKey`/`QueryKey` refresh, `x` + default-ON `show_clocks`, `LayerId`-based `1-9` toggling (SDC-only key `6` vs Timing+SDC keys `6`/`7`), S1 `P` toggle overlay preservation, top-bar badge & non-truncated 80-col hints, `PhysicalCell`/`PhysicalNet` Inspector STA/SDF text, and `reload()` with rebuilt `CrossProbeMap`; all existing TUI tests, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` pass.
Objections: one section in the report, with file:line evidence
```

### Brief Wave S2.2 — Orchestrator (`main`, Wave S2.1 전 트랙 병합 후)
```text
Goal: Wire `--timing`, `--sdc`, `--sdf` (`StaArgs`) into default/`schematic`, `layout`, and `export` in `src/main.rs` via `ViewerOptions`, enforce pre-open `--mode pnr` (SVG & DEF) rejection, add cross-track E2E tests in `tests/sta_e2e.rs` and CLI checks in `tests/cli_validation.rs`, and update `README.md`.
Size: core about 70 code lines (excluding tests and README.md); stop and report if new/rewritten code reaches 210 lines
Don't: put `--timing`/`--sdc`/`--sdf` in `LoadConfig` or `RtlArgs::given`; open/truncate `-o *.def` or `-o *.svg` before rejecting `--mode pnr` + STA flags; add STA flags to `pnr` or `flow`; duplicate `run_with_sta` entrypoints; pass empty-group SVG assertions as E2E proof; NEVER run `rm -rf`.
Done when:
  - `StaArgs` (`--timing <FILE>`, `--sdc <FILE>`, `--sdf <FILE>`, each single `Option<PathBuf>`) is flattened once onto `ViewArgs`, `LayoutArgs`, and `Command::Export` with zero clap collisions (`--help` verified for root and all subcommands, including root `--timing` vs `schematic --timing` and `layout file.def --rtl ... --lib ... --timing ...`).
  - `open()` (RTL & single physical file) and `open_layout()` (with & without `--rtl`) pass `ViewerOptions { show_pg, sta }` to `run_with_options` / `run_layout_with_options`. `Command::Export` rejects any STA flag on `--mode pnr` (both SVG and `.def`/`.DEF`, DEF message taking precedence) BEFORE input parsing and `File::create`, and applies active overlays (`Clock → Timing`, wiring `--sdf` into timing annotations) on schematic and physical SVG exports (`--layers` filtering PDK layers only).
  - `tests/sta_e2e.rs` runs end-to-end with real `fixtures/synopsys/{alu_timing.rpt,alu.sdc,alu.sdf}` against `02_alu_hier.v`, `alu_sky130.def` + `alu_sky130.lef`, and S1 `alu_syn.vg` + `mini_stdcell.lib`: verifies single-flag (`--timing` only → no `layer-clocktree`; `--sdc` only → `layer-clocktree` ON, exception-only Inspector; `--sdf` only → Inspector + SVG SDF ns labels without fake slack) and combined (`--timing --sdc --sdf` → non-empty shapes + real delay/slack/SDF values on schematic leaves & physical owners, TUI headless first frame, Split, `e` full-scene export, Plotter SVG).
  - `tests/cli_validation.rs` verifies `--mode pnr` SVG & `.def`/`.DEF` rejection without touching existing output files, root vs `schematic` vs `layout` flag placement, and invalid-file errors.
  - `README.md` documents `--timing`/`--sdc`/`--sdf`, keybindings (`t`, `{`/`}`, `x`), `--watch` auxiliary-file caveat, and the learning workflow; `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and full `cargo test` pass.
Objections: one section in the report, with file:line evidence
```

---

## 5. v2.0 개정 이력 (`REVIEW_S2.md` 반영)

| `REVIEW_S2.md` 항목 | v1.0 문제 | v2.0 해결 반영 위치 |
|---|---|---|
| **#1** `StaState.gen` 예약어 & 키 길이 | Rust 2024 컴파일 오류(`gen`); `QueryKey`/`InspectorKey` 추가 전 길이 오표기 | `StaState.gen` 제거 → `App.overlay_gen: u64` + `bump_overlay()`; `QueryKey` 4→5, `InspectorKey` 3→4 (S1–S4 공유, §1.2·§2.1.2·S2.0) |
| **#2** S1 API 정합 & 진입점 통합 | `LoadConfig` 5필드 가정, `run_with_sta` 난립으로 `--timing --spef` 공존 불가 | S1 6필드 `LoadConfig` + `ViewerOptions { show_pg, sta }` + `run*_with_options` + `App::set_sta` 통합 (§1.2·§2.1.2·S2.0/S2-D) |
| **#3** 타이밍 리포트 경계·중복 arrival | 마지막 arrival 채택 시 `-1.87`/`-0.10` 부호 반전, 잘린 경로·launch 클럭 혼입 | `Startpoint` 분할, 첫 `data arrival time` 절단, launch/capture 분리, wrapped 행 숫자 검증, slack 누락 거부 (§2.1.3·S2-A) |
| **#4** `max(Incr)` 의미·헤더 열·단위 | Hold 원인 오설명, `(net)` 0 ns 날조, Fanout/Cap/Slew 미고려, SDF 단위 혼용 | `max_incr_stage()` 의미 한정, 헤더 기반 열 해석, `Option<f64>` 보존, 분리 가능 아크만 `cell_vs_net_totals`, 검사명 원문·단위 독립 (§2.1.3·S2-A) |
| **#5** 정적 SDC 토큰 경계·대상 종류 | 줄별 `#`/`;` 절단, `if {0} { ... }` 오실행, 대상 평탄화, 음수·옵션 유실 | 균형 따옴표/중괄호/대괄호 토크나이저, 동적 블록 통스킵, `SdcTarget` 열거형, `source`/`target`·음수 지연·`-min/-max`·multicycle 보존 (§2.1.4·S2-A) |
| **#6** SDF `DIVIDER`·빈 `INSTANCE`·`TIMESCALE` | 기본 `/` 오류, 빈 `(INSTANCE)` 유실, `100 ps` vs `100ps` 혼선 | IEEE 1497 기본 `.` 구분자, 빈 `(INSTANCE)` 지원, `TIMESCALE` 파싱 시 1회 ns 정규화 (§2.1.5·S2-B) |
| **#7** SDF 삼중값·상승/하강·`COND`·스코프 | rise+fall 합산 위험, 빈 슬롯 0 오인, `INCREMENT` 혼입 | `rise`/`fall` 분리, `Option<f64>` 빈 슬롯 보존, `COND` 분리, `DELAY/ABSOLUTE` 엄격 스코프 및 `INCREMENT`/`TIMINGCHECK` 통스킵 (§2.1.5·S2-B) |
| **#8** `SdfData` 양 끝 핀 & DEF 넷 핀 | `SdfData::interconnects_for_net(&str)` 구현 불가, DEF `( comp pin )` 미수집 | `SdfData` 양 끝 핀 조회로 교체; S2.0에서 `PhysNetMeta.pins` 수집 및 IR/DEF 조인; Liberty `CLK`/핀 근거 기반 클럭 판정 (§2.1.5–6·S2.0/S2-B/S2-C) |
| **#9** `alu_syn.vg` 리프·투영 vs 리프 | 미확정 리프명 전제, `u_alu` 내부 `assign` 오매칭, `HierarchyPath` ID→이름 미명시 | S2.0에서 S1 `alu_syn.vg`/`mini_stdcell.lib` 실명 동결, `ExactLeaf` vs `ProjectedOwner` 구분, `HierarchyPath` 이름 복원, 왕복 순서 보존 (§2.1.6·S2.0/S2-C) |
| **#10** 물리 조회 키·공용 매칭·LEF-less | `CrossProbeMap` 문자열 조회 오해, 매핑 중복, 버스 비트 오매칭, LEF-less 미처리 | 물리 함수에 `rtl_ctx` 전달, Scene 실제 키 매칭, S2.0 `cross_probe.rs` 최소 헬퍼 공유, LEF-less 원점 마커 처리 (§2.1.6·S2.0/S2-C) |
| **#11** 강조 `Rect` 클릭 가로채기 | 강조 `Rect` `Some(r)`가 `u_rf` 내부 `clk` 배선 클릭 차단 | **모든** 오버레이 장식 항목 `design_ref: None` 의무화 및 클릭·`n`/`N` 회귀 검증 (§1.2·§2.1.1·S2-C) |
| **#12/#13** SVG·Box·Raster·오버플로 안전 Z | Plotter 배선 절단/해칭, 물리 SVG 화살표/이중선 유실, Box 접속 오병합, `★`→`?`, 고정 z 역전 | S2-C에 `export/svg.rs`·`render/box_tui.rs`·`render/raster.rs` 배타 배정; `max_base_z` 기반 `Clock(900/+20)`·`Timing(950/+30)` 고정 (§1.2·§2.1.1·§2.1.7·S2-C) |
| **#14** 초기 주입·리로드·`scene_gen`·`--watch` | 첫 화면 누락, `reload` 맵 순서 역전, Kitty 캐시 미갱신, `--watch` 서술 부정확 | `set_sta` 즉시 적용+`put_scene`(`scene_gen` 갱신), `reload` `CrossProbeMap` 선갱신, `--watch` 상위 폴더 감시 주의 명시 (§2.1.8·§3·S2-D) |
| **#15** 숫자키·`show_clocks`·Inspector·범례·`HELP` | 고정 인덱스 `5`/`6` 충돌, `item_lines` 조기 반환 누락, 80열 범례 잘림, `HELP` 길이 미갱신 | 실제 `LayerId` 분기·즉시 반환, `show_clocks` 기본 ON(클럭/I/O 존재 시), `item_lines` 이후 STA 병합, 힌트 전면 배치, `HELP` 길이 갱신 (§2.1.8·S2-D) |
| **#16** `--mode pnr` SVG·`--sdf` SVG·매트릭스·픽스처 수 | `--mode pnr` SVG 미거부, `--sdf` SVG 미연결, 단독/조합 단언 혼선, 픽스처 예산 | `--mode pnr` SVG·DEF 모두 `File::create` 전 거부, `--sdf` SVG 라벨 배선, 5행 검증 매트릭스 확정, `fixtures/synopsys/` 12파일 유지 (§2.1.9·Wave S2.2) |
