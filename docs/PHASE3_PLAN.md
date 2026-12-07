# `sililand` Phase 3 구현 계획서 (v2.0)

본 문서는 [SPEC.md](./SPEC.md)와 [PLAN.md](./PLAN.md)의 **Phase 3 (내장 경량 미니 P&R 엔진 및 실시간 TUI 레이아웃 시각화)** 상세 실행 계획서다.  
[REVIEW_PHASE3.md](./REVIEW_PHASE3.md)의 실제 Phase 2 코드 대조 검수 결과 10건과 이견 2건을 모두 반영했다.

- **문서 버전**: v2.0 (`REVIEW_PHASE3.md` 반영)
- **기준 커밋**: `main` (`f5e8de6`, 80 tests passing)
- **목표 (Goal)**: 외부 PDK·OpenROAD 없이 Verilog/Yosys 입력에서 `Floorplan → Force-Directed 초기 배치 + Simulated Annealing 상세 배치 → 3층 메탈 A* 라우팅`을 수행하고, 진행 과정을 TUI 실시간 애니메이션(HPWL Sparkline·Congestion 히트맵 포함)과 레이어드 SVG로 출력한다.
- **외부 의존성 추가**: **없음** (`std::collections::BinaryHeap`, `std::thread`/`mpsc`, 자체 `SplitMix64` 결정론 PRNG, 기존 `ratatui::widgets::Sparkline` 사용).
- **규모 예산 (Size)**: 테스트 제외 코어 추정은 트랙 A/B/C/D 각각 **350 / 350 / 450 / 350줄** (합계 약 1,500줄). 변경량이 할당 코어의 3배에 닿으면 멈추고 줄일 부분과 필수 동작을 보고한다.
- **완료 조건 (Done when)**:
  1. `sililand pnr fixtures/verilog/02_alu_hier.v --animate` 및 `fixtures/yosys/01_alu_gates.json` 실행 시 셀 배치와 3층 메탈 배선(M1/M2/M3 + Via)이 실시간 재생되고, `Space`(재생/일시정지)·`.`(1프레임 스텝)·`[`/`]`(속도)·`r`(프레임 0부터 다시 재생)·`t`(Congestion 히트맵)·`v`(Schematic↔P&R 전환)가 동작한다.
  2. 동일 입력과 `--seed`에서 배치 좌표, HPWL, 라우팅 세그먼트/비아, SVG 출력이 결정론적으로 일치한다.
  3. 최종 SA 배치의 HPWL이 초기 배치 이하(단일 HPWL 정의 사용)이며 셀 간 겹침 및 Core 경계 이탈이 0이다. 모든 라우팅 세그먼트는 직교(수평/수직)이고 서로 다른 넷이 같은 `(x, y, layer)` 격자점을 점유하지 않는다. 지정 데모(`02_alu_hier.v`, `01_alu_gates.json`)에서는 배선 대상 넷의 모든 단자가 연결된다(`routed_nets == total_nets`).
  4. `sililand export ... --mode pnr --theme dark|light|plotter -o out.svg`가 P&R 레이어별 `<g>`로 분리된 유효한 SVG를 출력하며, 표준셀 위를 지나는 메탈 선분의 양 끝과 중간 구간이 Plotter SVG에서도 잘리지 않고 이어져 있다(기존 플로터 테스트 유지).
  5. `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`가 경고 없이 통과한다.

---

## 1. Phase 3.0 공통 계약 선행 작업 (Orchestrator)

기존 `DesignRef`와 `ModuleKind`의 값 의미(`Copy`)를 보존하고 `Layer`는 현재처럼 `Clone`/`Eq`로 유지하면서, 모든 Wave 1 트랙이 동일한 단자 좌표·레이어 ID·프레임 계약을 컴파일할 수 있도록 오케스트레이터가 아래 변경을 `main`에 먼저 커밋한다.

1. **`src/scene.rs` 확장 (회로도 레이어 ID와 완전 분리)**:
   - `MarkerKind::Via` 추가 + 기존 소비자 3곳 동시 반영:
     - `src/render/box_tui.rs`: `MarkerKind::Via => "◈"`
     - `src/render/geom.rs`: `MarkerKind::Via` 채워진 정사각형 윤곽(Braille·HalfBlock·`tiny-skia` 래스터 공용)
     - `src/export/svg.rs`: `MarkerKind::Via` 정사각형 마커
   - P&R 전용 `LayerId` 상수(회로도 `0..=4`와 ID를 겹치지 않게 `10..=18` 배정) 및 `Layer::default_pnr_layers()` 추가 (숫자키 `1`~`9`는 `scene.layers`의 위치 인덱스에 대응하므로 ID 분리와 무관하게 그대로 동작):
     - `DIE(10, z=5)`, `STD_CELLS(11, z=10)`, `CONGESTION(12, z=15, visible=false)`, `METAL1(13, z=20)`, `METAL2(14, z=30)`, `METAL3(15, z=40)`, `VIAS(16, z=50)`, `PINS(17, z=60)`, `PNR_LABELS(18, z=70)`.
2. **`src/render/box_tui.rs` & `src/export/svg.rs` 최소 보강**:
   - `box_tui.rs`: P&R 메탈 레이어(`METAL1`→`METAL2`→`METAL3`) 경계에서는 셀별 선 방향 병합 맵(`wires`)을 초기화해 비아 없는 다른 층 교차가 `┼` 접속으로 합쳐지지 않게 한다(회로도 `BUSES`/`WIRES` 병합은 기존 그대로 유지).
   - `svg.rs`:
     - Plotter 숨은선 마스크는 회로도 레이어(`BLOCKS`/`PORTS`)의 사각형·심볼만 수집하고 회로도 배선(`BUSES`/`WIRES`)에만 적용한다. P&R 메탈(`METAL1..3`)에는 빈 마스크를 적용해 표준셀 위 메탈 배선이 잘리지 않게 한다(라벨 영역 해칭 회피는 그대로 유지).
     - Dark/Light SVG의 `Rect` 채움에서 `Rgba.a < 255`이면 `fill-opacity`를 반영해 반투명 `StdCells`·`Congestion` 타일이 자연스럽게 보이도록 한다.
3. **`src/pnr/mod.rs` 확정 계약 (단자 좌표·원본 참조·2단계 스트리밍)**:
   - **준비와 실행 분리**: 첫 배치 프레임부터 즉시 그릴 수 있도록 준비 단계와 스트리밍 실행을 분리한다.
     ```rust
     pub fn prepare(design: &Design, module_id: ModuleId, cfg: PnrConfig) -> (PnrNetlist, Floorplan);
     pub fn run_steps(
         netlist: &PnrNetlist,
         floorplan: &Floorplan,
         cfg: PnrConfig,
         emit: impl FnMut(PnrFrame),
     ) -> PnrFrame;
     pub fn run_pnr(design: &Design, module_id: ModuleId, cfg: PnrConfig) -> (PnrNetlist, Floorplan, PnrFrame);
     pub fn frame_to_scene(netlist: &PnrNetlist, floorplan: &Floorplan, frame: &PnrFrame) -> Scene;
     ```
   - **단자 좌표 단일 진실 원천 (B·C 공용)**:
     ```rust
     #[derive(Debug, Clone, Copy, PartialEq, Eq)]
     pub enum Terminal {
         IoPin { pin_idx: usize },
         CellPin { cell_idx: usize, offset_x: i32, offset_y: i32 },
     }
     pub fn terminal_pos(t: Terminal, fp: &Floorplan, placement: &Placement) -> (i32, i32);
     pub fn total_hpwl(netlist: &PnrNetlist, fp: &Floorplan, placement: &Placement) -> f64;
     ```
   - **핵심 구조체**:
     - `PnrConfig { pub seed: u64, pub utilization: f64 }` (내부 기본값: `seed = 42`, `utilization = 0.60`)
     - `PnrCell { pub name: SmolStr, pub template: CellKind, pub width: i32, pub height: i32, pub color: Rgba, pub design_ref: DesignRef }`
     - `PnrPin { pub name: SmolStr, pub dir: PortDir, pub design_ref: DesignRef }`
     - `PnrNet { pub original_net: NetId, pub name: SmolStr, pub is_bus: bool, pub design_ref: DesignRef, pub terminals: Vec<Terminal> }`
     - `Floorplan { pub die_w: i32, pub die_h: i32, pub core_x: i32, pub core_y: i32, pub core_w: i32, pub core_h: i32, pub row_ys: Vec<i32>, pub row_h: i32, pub io_pos: Vec<(i32, i32)> }`
     - `Placement { pub cell_pos: Vec<(i32, i32)>, pub hpwl: f64 }`
     - `RouteSegment { pub net: usize, pub layer: u8 /* 0=M1, 1=M2, 2=M3 */, pub x0: i32, pub y0: i32, pub x1: i32, pub y1: i32 }`
     - `ViaPoint { pub net: usize, pub lower_layer: u8 /* 0=M1↔M2, 1=M2↔M3 */, pub x: i32, pub y: i32 }`
     - `RoutingResult { pub segments: Vec<RouteSegment>, pub vias: Vec<ViaPoint>, pub routed_nets: usize, pub total_nets: usize, pub wirelength: u32, pub congestion: Vec<u16>, pub cong_cols: usize, pub cong_rows: usize, pub cong_tile: i32 }`
     - `PnrFrame { pub stage: PnrStage, pub step: u32, pub temperature: f64, pub placement: Placement, pub routing: Option<RoutingResult> }` *(프레임마다 과거 HPWL 이력을 복사하지 않고 현재 프레임의 `placement.hpwl`만 담는다; UI가 `frames[..=cursor]`로 Sparkline을 구성)*
4. **`src/lib.rs`에 `pub mod pnr;` 등록**, `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test` 통과 후 `main` 커밋.

---

## 2. 병렬 실행 계획 (Wave 1 → Wave 2)

A·B·C는 각각 매핑/Floorplan·배치·라우팅/씬을 맡아 독립 worktree에서 병렬 구현하고, 병합·검증 후 Wave 2에서 TUI/CLI를 통합한다.

### Wave 1: 3개 독립 worktree 병렬 구현 (`claude-opus-5-5`, `xhigh`)

| 워커 / 브랜치 | 담당 파일 | 목표 및 핵심 구현 | Core 예산 |
|---|---|---|---|
| **Track A (`claude-pnr-floorplan`)**<br>`feat/p3-floorplan` | `src/pnr/cell_lib.rs`<br>`src/pnr/netlist.rs`<br>`src/pnr/floorplan.rs`<br>`tests/pnr_floorplan.rs` | **M3.1 가상 표준셀 매핑 & Floorplan**<br>• `cell_lib.rs`: 고정 행 높이(`row_h = 4`, 행 간격 `6`) 가상 표준셀(`INV`, `AND2`, `OR2`, `XOR2`, `MUX2`, `DFF`, `ALU`, `CMP`, `MEM`, `BUF`, `BLOCK`)의 폭·핀 오프셋(셀 좌/우/상/하 경계 격자점)·반투명 채움색(`Rgba { a: 90 }`) 정의.<br>• `netlist.rs`: `PnrNetlist::from_module(design, module_id)`.<br>  - 이름 인수(`.port(sig)`)와 위치 인수(`02_alu_hier.v` `u_dec`) 모두 대상 모듈 포트로 정확히 매핑해 핀 오프셋에 연결한다.<br>  - `PortConn.net_ids`가 비어 있는 상수 전용 핀(예: Yosys `4'b1000`)은 가짜 넷을 만들지 않고 건너뛴다.<br>  - `assign` 셀은 회로도(`src/schematic/mod.rs:463`)와 동일한 대표 출력 넷을 `DesignRef::Net`으로 사용한다.<br>  - 단자가 2개 이상인 넷만 배선 대상 `PnrNet`에 넣고 원본 `NetId`와 `DesignRef::Net`을 보존한다. 셀 0개 모듈(`pc_reg` 등)도 안전 처리.<br>• `floorplan.rs`: 총 셀 면적과 최대 단일 셀 폭을 함께 반영해 Core 폭·행 수(Utilization 기본 60%, 종횡비 ~1.4:1)·Die 외곽을 계산하고, I/O 핀을 좌(Input)·우(Output/InOut) 경계(혼잡 시 상·하단 분산)에 결정론적으로 배치. | ~350줄 |
| **Track B (`claude-pnr-place`)**<br>`feat/p3-place` | `src/pnr/place.rs`<br>`tests/pnr_place.rs` | **M3.2 결정론 배치 엔진 (Force-Directed + SA)**<br>• 자체 `SplitMix64` PRNG(`seed: u64`)로 결정론 보장(넷·동점 후보 순서 고정).<br>• **초기 배치 + 행 합법화 (`legalize`)**: 고정 I/O 핀 기준 Force-Directed/Barycenter 반복 후 각 셀을 가장 가까운 행에 배정해 좌→우 패킹한다. 한 행의 셀 폭 합이 행 용량을 넘으면 여유 행으로 넘기고, 전체 면적이 부족하면 행 폭/수를 확장해 **Core 경계 이탈·셀 겹침 0**을 보장한다.<br>• **Simulated Annealing 상세 배치**:<br>  - 비용 함수 = 공용 `total_hpwl` 단일 정의(초기값·최적해·HUD 일치).<br>  - 셀 수에 맞는 유효 이동만 생성(셀 0개는 즉시 종료, 셀 1개는 슬롯/행 이동만, 2개 이상은 스왑+이동).<br>  - 기하 냉각 + 최적해(`best`) 보존으로 최종 HPWL ≤ 초기 HPWL.<br>  - 진행 중 중간 `PnrFrame`(stage `Floorplan`, `Placing`)을 콜백으로 방출. | ~350줄 |
| **Track C (`claude-pnr-route`)**<br>`feat/p3-route` | `src/pnr/route.rs`<br>`src/pnr/scene.rs`<br>`tests/pnr_route.rs` | **M3.3 3층 메탈 A* 라우터 & Scene 변환기**<br>• **3층 격자 A* 라우팅** (`0=M1` 수평 선호, `1=M2` 수직 선호, `2=M3` 전역 우회):<br>  - 공용 `terminal_pos`로 단자 좌표 계산, 짧은 HPWL 넷 우선 정렬(동점은 `original_net` 고정 정렬).<br>  - 멀티핀 넷은 첫 두 단자를 잇고 다음 단자를 이미 배선된 같은 넷 격자 트리에 A*로 연결한다.<br>  - **엄격한 점유 배제**: 서로 다른 넷은 같은 `(x, y, layer)` 격자점을 점유할 수 없다. 인접층 전환 시 `ViaPoint { net, lower_layer, x, y }`를 기록한다.<br>  - **Rip-up & Reroute**: 미배선 넷이 있으면 혼잡 이력 비용을 올리고 차단 넷을 철거 후 재배선한다. 모든 단자가 연결된 넷만 `routed_nets`에 집계한다.<br>  - 진행 중 `PnrFrame`(stage `Routing`, 최종 `Done`)을 콜백으로 방출하고 타일별 `congestion`을 계산한다.<br>• **Scene 변환기 (`frame_to_scene`)**: `Layer::default_pnr_layers()` 사용. Die 경계·행 안내는 닫힌 `Polyline`, `StdCells`는 반투명 `Rect`, 타일 데이터가 있는 프레임은 항상 `CONGESTION` 레이어에 타일을 생성(가시성은 레이어 상태로 제어). `Floorplan`/`Placing`에서는 핀 간 Flyline, `Routing`/`Done`에서는 `METAL1..3` 세그먼트 + `MarkerKind::Via` + `PINS` + `PNR_LABELS` 방출(모든 셀·핀·배선·비아에 원본 `DesignRef` 부착). | ~450줄 |

### Wave 2: TUI 라이브 컨트롤러 & CLI 통합 (`claude-opus-5-5`, `xhigh`)

Wave 1 3개 브랜치를 `main`에 병합하고 `src/pnr/mod.rs`에서 `prepare`/`run_steps`/`run_pnr`/`frame_to_scene`를 연결해 전체 테스트 통과 후 실행한다.

| 워커 | 담당 파일 | 목표 및 핵심 구현 | Core 예산 |
|---|---|---|---|
| **Track D (`claude-pnr-tui`)**<br>`main` | `src/main.rs`<br>`src/tui/*`<br>`tests/pnr_integration.rs` | **M3.4 `sililand pnr` · `export --mode pnr` · 라이브 P&R TUI**<br>• **CLI (`main.rs`)**:<br>  - `sililand pnr <PATH>... [--top] [-I] [-D] [--yosys] [--surface auto\|box\|braille\|halfblock\|kitty\|sixel] [--animate] [--seed 42]`. `pnr`에서 `--surface auto`는 그래픽 미지원/tmux 시 텍스트 기본값으로 `HalfBlock`을 선택한다(기존 `schematic`의 tmux/Box 기본값 보존; 명시 `--surface box` 등 존중).<br>  - `sililand export ... [--mode schematic\|pnr] [--seed 42] [--theme dark\|light\|plotter]`. P&R 내보내기 출력 줄에 `routed X/Y nets`를 함께 표시한다.<br>• **TUI 라이브 컨트롤러 (`src/tui/`)**:<br>  - `ViewMode { Schematic, Pnr }` 추가(기존 `App::new`는 `Schematic` 유지). 상단 바 모드명(`[Schematic]` / `[P&R]`)과 도움말(`?`)·하단 범례를 모드에 맞게 표시한다.<br>  - `prepare()`로 `netlist`/`floorplan`을 즉시 얻은 뒤 백그라운드 스레드(`run_steps`)에서 `PnrFrame`을 `mpsc::channel`로 수신한다. 수신 스냅샷(`frames`)과 재생 위치(`cursor`)를 분리해: `--animate`는 틱당 1프레임 재생(속도 `[`/`]`), 정지 중 `.`은 1프레임 전진, `Space`는 재생/일시정지, `r`은 프레임 0부터 다시 재생, 비애니메이션 `pnr`은 최종 프레임 표시.<br>  - `event_loop`: 감시(`--watch`) 또는 P&R 수신·재생 활성 시 `event::poll`을 돌리고 입력이 준비됐을 때만 `event::read()`를 호출한다(키 입력 없이 부드러운 재생).<br>  - **모드별 레이어 가시성 분리**: `schematic_layers`와 `pnr_layers`를 별도로 유지해 프레임 교체·`v` 전환 시 설정이 섞이지 않게 한다. `t`와 레이어 숫자키 `3`은 동일한 `CONGESTION` 가시성을 토글한다(`h`는 Vim 좌측 팬 유지).<br>  - **계층 이동 안전성**: P&R 모드에서 `Enter`/`Backspace`/트리/검색으로 모듈을 바꾸면 이전 백그라운드 수신기를 즉시 폐기하고 새 모듈의 P&R을 시작한다. 같은 모듈에서 `v` 전환 시 선택 `DesignRef`를 유지하고 카메라를 맞춘다.<br>  - **P&R HUD**: 우측 사이드바 상단에 Stage/Frame, HPWL(현재/최적), Routed `X/Y`, Wirelength, Vias, Seed와 `frames[..=cursor]` 기반 `ratatui::widgets::Sparkline` 표시.<br>• **통합 테스트 (`tests/pnr_integration.rs`)**: `02_alu_hier.v`, `01_alu_gates.json`, `04_rv32i_mini`(`rv32i_top`→`u_core` 계층 이동 포함), `01_counter.v`, `pc_reg`(셀 0개) 실행 검증; 데모 2종(`02_alu_hier.v`, `01_alu_gates.json`) `routed_nets == total_nets` 확인; TUI 재생(`Space`/`.`/`[`/`]`/`r`/`t`/`v` 선택 유지, `h` 좌측 팬 비충돌, 계층 이동 시 stale 프레임 차단) 및 CLI `export --mode pnr --theme dark|light|plotter` 출력 검증. | ~350줄 |

---

## 3. 가드 목록 (Added Guards)

| Guard | 일반 사용에서 발동하는 조건 | 사용자가 보는 결과 |
|---|---|---|
| 셀 0개 / 1개 모듈 처리 | `pc_reg` 같은 빈 구조 모듈이나 `01_counter.v`(assign 셀 1개)에서 `sililand pnr` 실행 시 | 스왑/0나눗셈 패닉 없이 Die·I/O 핀(및 단일 셀) 레이아웃과 HUD를 정상 표시한다 |
| 행 합법화 시 여유 행 분산 및 Core 확장 | 여러 셀이 같은 행에 몰리거나 대형 매크로가 Core 폭을 넘을 때 | 셀이 Core 밖으로 벗어나거나 겹치지 않고 인접 행/확장된 Core 안에 배치된다 |
| 계층 이동 시 이전 P&R 수신기 폐기 | 애니메이션 재생 중 `Enter`/`Backspace`/검색으로 다른 모듈로 이동했을 때 | 부모 모듈의 늦은 프레임이 자식 화면을 덮어쓰거나 `InstanceId` 범위 오류를 일으키지 않는다 |
| 부분 배선 허용 + CLI/HUD `X/Y` 표시 | 극도로 혼잡한 회로에서 일부 넷이 탐색 한도 내에 연결되지 못했을 때 | 크래시 없이 배선된 경로와 `Routed: X/Y`를 HUD와 `export --mode pnr` 출력에 정직하게 알린다 |
| `h` 좌측 팬 보존 (`t`/레이어 `3` 분리) | P&R 캔버스에서 Vim 키 `h`로 좌측 팬할 때 | `h`는 항상 좌측 팬으로 동작하고 Congestion 히트맵은 `t` 또는 `3`으로 토글한다 |

---

## 4. 의도적으로 뺀 항목과 결과 (Left Out, and the Result)

- **외부 `rand` 크레이트**: 자체 `SplitMix64` PRNG로 `--seed` 결정론을 구현한다.
- **`DesignRef::PhysicalCell` 및 `ModuleKind::StdCell`**: 모듈 단위 P&R로 기존 `DesignRef(Instance/Port/Net)`를 재사용한다. 계층 평탄화는 하지 않으며 하위 모듈은 드릴다운해서 본다(`PhysicalCell`은 외부 GDSII/DEF를 읽는 Phase 4에서 도입).
- **별도 알고리즘 플래그(`--algo`) 및 영구 재생 캐시**: 같은 seed에서 초기 배치→SA 단일 경로를 실행하고, 재실행 시 다시 계산한다.
- **고정 2-핀 Prim MST 사전 분해**: 멀티핀 넷은 첫 두 단자를 잇고 후속 단자를 이미 배선된 동일 넷 트리에 A*로 직접 연결한다. 실제 미배선 사례가 나타날 때만 별도 토폴로지 비교를 검토한다.
- **Timing-driven / CTS / 공정 DRC / 좌우 Split View**: Phase 3은 단일 캔버스 `v` 전환(선택 유지)까지만 제공하며, Split View는 Phase 4, 실제 공정 P&R은 Phase 5 OpenROAD 연동에서 다룬다.
