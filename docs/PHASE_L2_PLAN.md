# `sililand` Phase L2 구현 계획서 (v2.0)

본 문서는 Phase L1(로직 콘 트레이싱 · RTL↔게이트 Compare Split) 병합 완료 후 수행하는 **Phase L2 (순수 Rust 스트리밍 VCD 파서 · 실시간 회로도 신호 값 오버레이 · 인터랙티브 하단 웨이브폼 TUI 패널 · SVG 내보내기 연동)** 병렬 실행 계획서다.  
v2.0은 `docs/REVIEW_L2.md`의 **필수 수정 12건과 보완 권고 5건**, 그리고 `docs/REVIEW_L1.md`(#11·#12) 및 `docs/REVIEW_L3.md`(#1·#3·#4)의 교차 계약을 전수 반영해 L2.0 선행 계약, 3개 병렬 트랙(`L2-A`/`L2-B`/`L2-C`), 통합 E2E 검증 기준을 동결한다.

제품 방향은 **RTL/게이트 회로도와 시뮬레이션 파형을 한 화면에서 즉시 대조하는 학습·디버깅 환경**이다 — *"외부 웨이브폼 뷰어를 별도로 띄우지 않고 `sililand fixtures/verilog/02_alu_hier.v --vcd fixtures/synopsys/alu_sim.vcd` 한 줄로 타임스탬프를 넘기며 각 포트·와이어·인스턴스 핀의 `0`/`1`/`X`/`Z`/버스 값이 회로도 위에서 실시간 색·배지로 변하고, 하단 도킹 웨이브폼 패널과 양방향으로 선택이 동기화되며, 임의 시각의 스냅샷을 SVG로 바로 내보내기"*.

- **기준 커밋**: `main` (`0.3.0` + Phase L1 병합본, Rust Edition 2024, `[lints.rust] unsafe_code = "forbid"`)
- **신규 런타임 의존성**: **0건** (`Cargo.toml`·`Cargo.lock` 불변, `unsafe_code = "forbid"` 유지, 정적 Linux `musl` / AlmaLinux 8 빌드 영향 없음)

---

## 1. L2 목표 / Search-First 결정 / 교차 계약 / 규모 예산 / 완료 조건 (Done when)

### 1.1 목표 (Goal)
1. **순수 Rust 스트리밍 IEEE 1364-2005 VCD 파서 · 압축 4상태 타임스토어 · 계층 스코프 매처 (`src/vcd/{mod,parser,link}.rs`, `fixtures/synopsys/alu_sim.vcd`, `tests/vcd_parser.rs`)**:
   - `std::io::BufRead` 재사용 줄 버퍼 기반 스트리밍 상태 머신 파서(`load_vcd(&Path)`, `parse_vcd<R: BufRead>`)로 줄바꿈·한 줄 다중 명령이 섞인 헤더(`$timescale`, `$scope`/`$upscope`, `$var`, `$enddefinitions`; `$date`/`$version`/`$comment` 스킵)와 본문(`#<timestamp>`, 스칼라 `[01xXzZ]<id>`, 벡터 `[bB]<bits> <id>`, 4종 덤프 블록 `$dumpvars`/`$dumpon`/`$dumpoff`/`$dumpall`, `real`/`realtime` 선언 제외 + `[rR]<float> <id>` 소비)을 읽는다. 동일 `id_code` 별칭은 하나의 `SignalSeriesId`로 통합 저장한다.
   - 64비트 이하 신호는 인라인 24바이트 4상태 `LogicVal::Bits64 { val: u64, xz: u64, width: u32 }` (`0=(0,0)`, `1=(1,0)`, `X=(0,1)`, `Z=(1,1)`), 64비트 초과는 `LogicVal::Wide(Arc<str>)`로 저장한다(`size_of::<LogicVal>() == 24 B`, 전이 엔트리 `(u64, LogicVal) == 32 B`). 개별 시리즈 시점 조회(`value_at`, `prev_change`, `next_change`)는 `partition_point` 기반 $O(\log T)$로 수행한다.
   - `VcdDesignLink::match_module(vcd, design, root_top, path)`가 명시적 `root_top: ModuleId`와 `HierarchyPath`로 루트→하위 모듈과 인스턴스 이름을 함께 구해 루트 직속 일치(`alu_top.clk`), 테스트벤치 래퍼 동점 해소(`tb_alu.dut.clk`), 드릴다운 하위 경로(`u_dec`/`u_rf`/`u_alu`), 다중 인덱스 이스케이프 게이트 넷(`\u_rf/regs[0][0]` ↔ `u_rf/regs[0][0]`), 단일 비트 인덱스(`[0]`)와 버스 범위(`[31:0]`)를 정확 매칭하고 $O(1)$ 참조 조회 테이블(`by_ref`)을 구축한다.
   - `fixtures/verilog/02_alu_hier.v`의 실제 연산(`op == 0 ? a + b : a ^ b`)과 비트필드(`instr[31:28]`, `[27:23]`, `[22:18]`, `[17:13]`, `[0]`)를 전수 검산한 8클록 사이클 교육용 피처 `fixtures/synopsys/alu_sim.vcd`(외부 테스트벤치 초기 레지스터 프리로드 명시)를 제공한다. `alu_syn.vg`에서는 동일 피처의 포트·넷·이스케이프 넷 이름 대응과 단일 비트 핀 슬라이스를 검증한다.
2. **실시간 회로도 신호 값 오버레이 · 부분 절단 방지 · SVG 내보내기 연동 (`src/vcd/overlay.rs`, `src/render/labels.rs`, `tests/vcd_overlay.rs`)**:
   - `LayerId::WAVEFORM = LayerId(20)` (`z_order = 920i32.max(scene.max_base_z().saturating_add(20))`, `design_ref: None`, `scene.bounds` 불변)에 가시 기저 레이어(`PORTS`, `WIRES`, `BUSES`)의 매칭 도형을 5색 팔레트(`1` 녹색, `0` 슬레이트블루, `X`/`BusX` 적색, `Z`/`BusZ` 호박색, 정상 버스 청록색)로 덧그린다.
   - 신호당 대표 값 배지 `Primitive::Label` (`=1`, `=0`, `=X`, `=Z`, `=0x2A`)을 **포트 상자 우선 → 가시 수평 와이어 중점 → 첫 비어 있지 않은 점** 순으로 최대 1개 생성하며, SVG 2단위 여백 안에 들도록 앵커를 선택한다.
   - `src/render/labels.rs`에서 `Auto` 모드의 `LayerId::WAVEFORM` 값 배지가 뷰포트 가장자리에 걸려 `=0x2A → =0x2`처럼 다른 숫자로 잘려 보이는 것을 방지(안쪽 이동 후 충돌/폭 초과 시 통째로 생략)한다. `src/export/svg.rs`는 기존 `is_overlay()` 경로 그대로 `<g id="layer-waveform">`을 출력한다.
3. **인터랙티브 하단 도킹 웨이브폼 TUI 패널 · Compare 이중 링크 · Inspector 라이브 값 · 독립 틱 · CLI (`src/tui/waveform.rs`, `src/tui/{app,view,input,inspector,modals,pnr_session,mod}.rs`, `src/main.rs`, `tests/tui_waveform.rs`)**:
   - `--vcd <FILE>`을 기본/`schematic`, `layout`(`--rtl` 없으면 거부), `export`(`--vcd-time <u64>` 원시 VCD tick 추가, 생략 시 `vcd.start_time()`)에 연결한다.
   - `W`로 토글하는 하단 도킹 웨이브폼 패널(`regions` 단일 계산, `main.height >= 10` 시 `6..=12`행, 축소 시 `Rect` 초기화 및 포커스 복귀)에 `▁`/`‾`/`╱`/`╲`/`▒`/`─` 1비트 파형(열 내부 전이 표시 포함), `╡ 0x2A ╞` 버스 로젠지, 수직 커서, 양방향 선택 동기화(Compare 모드에서 단일 `VcdData`·공유 커서 + `rtl_link`/`gate_link` 독립 유지), 마우스 행/트랙 클릭, `Focus::Waveform` 키(`h`/`l`/`H`/`L`/`j`/`k`/`+`/`=`/`-`/`f`/`Space`/`r`), 전역 스텝 키(`,`/`;`), P&R/Flow와 독립된 `250 ms` 재생 타이머를 구현한다.
   - Inspector에 포트/넷 라이브 값 및 인스턴스 핀별 라이브 값(자식 덤프 핀 → 전체 이스케이프 넷 → 직접 넷 → `BitRange` 방향 반영 단일 비트 상수 슬라이스)을 표시하고, `InspectorKey`에 VCD 시각을 포함하되 `same_item`에서 제외해 재생/스텝 중 Inspector 스크롤을 유지한다.
   - 80열 터미널에서도 잘리지 않는 `[VCD: ...]` 상단 배지 및 도크 제목 우선순위, `HELP` 정확 45행(`tests/tui_labels.rs:143` `41 → 44`)을 반영한다.

### 1.2 Search-First 결정 (crates.io 검증 완료)

| 후보 | 평가 결과 | 채택 여부 |
|---|---|---|
| `wellen` (`0.25.6`) | FST/VCD/GHW를 지원하나 `Cargo.toml`에 직접 의존성 12건(`memmap2`·`rayon` 등 포함; 일부 이름은 기존 `Cargo.lock`에 이미 존재하나 다수 신규 크레이트 및 `unsafe` 코드 유입)을 추가 — `sililand`의 신규 의존성 0건·`unsafe_code = "forbid"`·경량 정적 `musl` 바이너리 원칙에 부적합 | **미채택** |
| `vcd` (`0.7.0`) | 스칼라 `Value`와 `Vector`를 구분하는 스트림 명령 리더를 제공하나, 시점별 $O(\log T)$ 인덱스 타임스토어·별칭 `SignalSeriesId` 공유·24 B 인라인 4상태 압축·계층 스코프 매처를 별도로 직접 구축해야 함 | **미채택** |
| **자체 순수 Rust 스트리밍 VCD 리더 (`src/vcd/`)** | 기존 `src/phys/spef.rs`·`def_lef.rs`와 동일한 `std::io::BufRead` 스트리밍 패턴으로 중간 명령 AST 없이 24 B 인라인 `LogicVal::Bits64` + 별칭 공유 + $O(\log T)$ `partition_point` 저장소를 직접 구축; **신규 의존성 0건**, `unsafe` 0건 | **채택** |

### 1.3 Phase L1 ↔ L2 ↔ L3 교차 정렬 계약 (동결)

| 항목 | L1–L2–L3 통합 계약 (동결) | L2 적용 상세 |
|---|---|---|
| **`LayerId` 대역 및 판별식** (`src/scene.rs:123-169`) | L1.0 고정: `LayerId::LOGIC_CONE = LayerId(9)`, `is_pnr = 10..=18`, `is_physical = >= 100`, `is_layout = is_pnr \|\| is_physical`, `is_overlay = 5..=9`. | **L2.0 추가**: `pub const WAVEFORM: LayerId = LayerId(20);`, `is_overlay()` → `matches!(self.0, 5..=9 \| 20)`, `Layer::waveform(visible)`. `WAVEFORM`은 `is_pnr()==false`, `is_physical()==false`, `is_layout()==false`, `is_overlay()==true`. |
| **오버레이 `z_order` & 레이어 목록 순서** (`src/scene.rs`, `src/sta/overlay.rs`, `src/tui/input.rs:437-462`) | 표준 회로도(`max_base_z = 50`) 기준: `PARASITIC_RC(45)` < `CLOCK_TREE(900)` < `LOGIC_CONE(910)` < **`WAVEFORM(920)`** < `TIMING_PATH(950)`. 물리 씬은 `RC`/`Clock`/`Timing` < `DRC_MARKERS(1000)`이며 `WAVEFORM` 부재. 모든 오버레이 `design_ref: None`, `scene.bounds` 불변. *(임의 고층 base=5000에서는 Clock과 Waveform이 모두 `base+20`이므로 물리 고층 테스트를 회로도 엄격 순서 근거로 쓰지 않는다.)* | `z = 920i32.max(scene.max_base_z().saturating_add(20))`. `scene.push` 대신 `scene.items.extend`로 `bounds` 불변 보장. 숫자키 `1`–`9`가 인덱스하는 `scene.layers` 순서를 고정(`0..4` 기본 5층 → `RC` → `Clock` → **`Waveform`** → `Timing` → `Cone`)해 10개 동시 활성 시에도 `Waveform`이 항상 `1`–`9` 안에 들고(10번째 `Cone`은 전용 `B`/`F`·Layers `Space`로 토글), VCD 미로드 시 기존 `6`/`7` 순서(`tui_sta`/`tui_spef_rc`)가 100% 보존된다. |
| **메모리 레이아웃 불변 & 전이 비용** (`src/scene.rs:356-394`, `tests/phys_hier_perf.rs:39-40`) | `size_of::<SceneItem>() <= 64 B`, `size_of::<Primitive>() <= 48 B`. | `SceneItem`·`Primitive` 무변경. `LogicVal`은 `width: u32`(`src/ir.rs:64` 정합)를 써도 `size_of::<LogicVal>() == 24 B`, `(u64, LogicVal) == 32 B` 고정(1,000만 전이 기준 전이 배열 ~305 MiB + 전역 시각·`Wide` 본문·정렬 임시 공간 별도; 힙 할당 0건은 `<= 64`비트 인라인 값에 한정). |
| **포트↔포트넷 이중 참조 & 이중 설계 소속** (`src/ir.rs:97-103,346-354`, L1 `CompareState`) | `DesignRef`에는 설계 구분자가 없다(`02_alu_hier.v` top=`ModuleId(3)`, `alu_syn.vg` top=`ModuleId(0)` → `Port(0,0)`이 RTL `u_dec.instr` vs Gate `alu_top.clk`). 포트와 동명 포트넷은 동일 신호다. | `MatchedSignal`이 `design_ref` + `net_ref: Option<DesignRef>`를 보관해 도크 1행·`by_ref` $O(1)$ 양쪽 조회를 제공한다. `VcdState`는 **단일 `VcdData` + 공유 커서** 아래 **`rtl_link`와 `gate_link` 두 개**를 독립 보유하고 L1의 `is_gate_pane`, `selected_is_gate`, `select_ref(target, is_gate)`, `rebuild_gate_schematic`, `reapply_gate_overlays`를 그대로 재사용한다. |
| **L3 파서 공개 진입점** (`docs/REVIEW_L3.md` #1) | L3는 `src/vcd/mod.rs`가 재노출하는 `parse_vcd`를 호출한다(`crate::vcd::parse_vcd(ALU_SIM_VCD.as_bytes())?`). | `src/vcd/mod.rs`가 `pub use parser::{load_vcd, parse_vcd};`를 동결 유지한다(별도 `src/vcd.rs`나 `parse_vcd_str` 래퍼 불필요). |
| **TUI 키바인딩 & `HELP` 정확 45행** (`src/tui/modals.rs`, `tests/tui_labels.rs:143`, `REVIEW_L1` #12, `REVIEW_L3` #3) | L1 병합 후 42행(`m=25`, `B/F=26`, `P=27`, `D/T/e=34/35/36`, `j k PgUp PgDn=40`, `Search=41`, `Search-Pan=41`), 폭 `66`(내부 64칸 = 키 19 + 설명 45). 50행 화면 내부 48행이 상한. | L2-C가 VCD 3행을 `j k PgUp PgDn`(40) 바로 뒤·`Search` 바로 앞(인덱스 41–43)에 삽입 → 총 **45행**, `Search=44`, 24행 `End` 범위 `[23, 45)`(`P(27)`·`D/T/e`·VCD·`Search(44)` 공존). `tests/tui_labels.rs:143`을 `41`에서 정확 **`44`**로 갱신(절대 `>= 40`으로 완화 금지). *(이후 L3는 Lab 전용 1행으로 46행/간격 45를 유지한다.)* |
| **독립 재생 틱 · 레이아웃 재질의 차단 · 스크롤 보존** (`src/tui/mod.rs`, `pnr_session.rs`, `inspector.rs`) | P&R(`250/120/60/30/15 ms`, 수신 `33 ms`), Flow(`100 ms`), 카메라 글라이드(`16 ms`)가 공존하며 `bump_overlay()`는 물리 `last_query`를 무효화한다. | VCD `250 ms` 타이머는 P&R/Flow와 **별도 경과 시각·`restarted` 판별**을 유지하고 가장 빠른 기한에 깨어나 기한이 된 쪽만 독립 진행한다. VCD 스텝은 기존 링크로 `WAVEFORM`만 교체(`touch(right)`)해 RC/STA/Cone 재계산과 물리 `last_query` 무효화를 건너뛰며, `InspectorKey`에 VCD 시각을 포함(단 `same_item` 제외)해 스크롤을 보존한다. |

### 1.4 규모 예산 (Size)
*(테스트·피처·문서 제외 새로 쓰거나 수정한 제품 코드 기준 — 트랙별 개별 중단선, 삭제분 상계 금지, 이월 금지)*

| 단계 / 트랙 | Core 추정 (`N`) | 3× 중단선 (`3 × N`) | 산정 기준 |
|---|---:|---:|---|
| **L2.0** (계약·타입·`LayerId::WAVEFORM`·스텁 고정) | ~210줄 | 630줄 | `src/lib.rs` (1) + `src/scene.rs` (`WAVEFORM`, `is_overlay`, `Layer::waveform`, ~12) + `src/vcd/mod.rs` (`LogicVal` `width: u32` 24 B 비트팩·`bit_at`·포맷·`VcdData` `u128` 시간 포맷/$O(\log T)$ 조회·`VcdDesignLink` `by_ref` $O(1)$ 인덱스/`target_scope`, ~150) + `src/vcd/{parser,link,overlay}.rs` 무경고 스텁(`link.rs` 정확-이름 매처·`overlay.rs` `logic_color`+최소 레이어 추가/제거 포함, ~47) |
| **Track L2-A** (스트리밍 VCD 파서 & 계층 스코프 매처) | ~280줄 | 840줄 | `src/vcd/parser.rs` (재사용 줄 버퍼 다중행/다중명령 상태 머신·`$timescale` 0 거부·ASCII 33..=126 ID 위치 인식·단일 비트 인덱스/이스케이프 보존·`real` 선언 제외+`r` 소비·4종 덤프·3단계 정규화, ~175) + `src/vcd/link.rs` (`root_top`+`path` 순회·직속 고유 매칭 수/top 이름/자식 인스턴스/DUT 동점 해소·직속 우선/상대 경로 보조·다중 인덱스 이스케이프 보존·`by_ref` 구축, ~105) *(피처 `alu_sim.vcd`·테스트 제외)* |
| **Track L2-B** (실시간 회로도 오버레이 & 배지 절단 방지) | ~130줄 | 390줄 | `src/vcd/overlay.rs` (`logic_color`, `strip_vcd_overlay`, `apply_vcd_with_link` $O(1)$ 조회·포트 우선→수평 와이어 중점→첫 점 배지·SVG 2단위 여백 앵커·숨김 기하 배지 0건, ~105) + `src/render/labels.rs` (`Auto` 모드 `LayerId::WAVEFORM` 값 배지 가장자리 안쪽 이동/통째 생략으로 부분 숫자 절단 방지, ~25) |
| **Track L2-C** (웨이브폼 TUI · Compare 이중 링크 · Inspector · 독립 틱 · CLI) | ~440줄 | 1,320줄 | `src/tui/waveform.rs` (`VcdState` 이중 링크·`u128` 투영/스냅·열 내부 전이 표시·1비트/버스 렌더·80열 도크 제목 우선, ~205) + `app.rs` (`Focus::Waveform`·이중 링크 재매칭·`reapply_vcd_only`·고정 레이어 순서·`e` 활성 설계 내보내기·축소 포커스 복귀, ~75) + `view.rs` (`regions` 통합 수직 분할·80열 `[VCD: t]` 우선 배치·상태바, ~35) + `input.rs` (`W`/`,`/`;`·`waveform_key`·드래그 전 패널 마우스·`2`/`3`/`4` 레이어 재적용·선택 훅, ~50) + `inspector.rs` (자식 핀/이스케이프 넷/`BitRange` 단일 비트 슬라이스·스크롤 보존 `InspectorKey`, ~40) + `modals.rs` (`HELP` 3행, ~3) + `pnr_session.rs`/`mod.rs` (독립 VCD 틱·`restarted`·`ViewerOptions.vcd`, ~20) + `main.rs` (`--vcd`/`--vcd-time` CLI·선행 거부, ~25) *(합계 반올림 조정)* |
| **Wave L2.2** (병합 보정 · 통합 E2E · CLI 검증 · 문서) | ~20줄 | 60줄 | 병합 정합 보정 전용 *(테스트 `tests/vcd_e2e.rs`·`tests/cli_validation.rs`·`README.md` 제외)* |

### 1.5 완료 조건 (Done when)
1. `src/vcd/{mod,parser,link}.rs`가 외부 크레이트 없이(`Cargo.toml`/`Cargo.lock` 불변, `unsafe` 0건) IEEE 1364-2005 §18.2.2/§18.2.3 준수 스트리밍 파싱(줄바꿈·다중 명령·`$timescale 0` 거부·ASCII 33..=126 ID·단일 비트 인덱스/이스케이프 보존·`real` 선언 제외+`r` 소비/잘림 오류·4종 덤프·3단계 전이 정규화)을 수행하고, `size_of::<LogicVal>() == 24 B`(`width: u32`)·별칭 `SignalSeriesId` 공유·$O(\log T)$ 시리즈 조회·명시 `root_top` 기반 동점 해소 스코프 매칭을 통과하며 `fixtures/synopsys/alu_sim.vcd`가 `02_alu_hier.v`(전 8사이클 검산 일치)와 `alu_syn.vg`(포트/넷/이스케이프 넷 매칭)에 매칭된다.
2. `src/vcd/overlay.rs`와 `src/render/labels.rs`가 `LayerId::WAVEFORM`(`z = 920.max(max_base_z + 20)`, `design_ref: None`, `scene.bounds` 불변)에 5색(`1`/`0`/`X`/`Z`/버스) 가시 도형 오버레이와 포트 우선 1개 값 배지(SVG 2단위 여백 준수, 숨김 시 배지 0건, `Auto` 가장자리 부분 숫자 절단 0건)를 생성하고, `sililand export fixtures/verilog/02_alu_hier.v --vcd fixtures/synopsys/alu_sim.vcd --vcd-time 130 -o <tmp>.svg`가 `<g id="layer-waveform">`와 실시간 값 배지를 포함한 유효 SVG를 출력한다.
3. TUI에서 `--vcd` 로드 시 하단 웨이브폼 도크(`regions` 단일 계산, `main.height >= 10` → `6..=12`행, 축소 시 `Rect`·포커스 안전 정리)가 기본 표시(`W` 토글)되며 1비트/버스 파형·수직 커서·80열 가시 `[VCD: ...]` 배지·Compare 이중 링크(`rtl_link`/`gate_link` 독립, `e` 활성 설계 저장)·양방향 선택 동기화·마우스 행/트랙 클릭·`,`/`;` 전역 스텝·`Focus::Waveform` 키·P&R/Flow와 독립된 `250 ms` 자동 재생·`2`/`3`/`4` 레이어 즉시 재적용·Inspector 핀 비트 슬라이스 및 스크롤 유지·`HELP` 45행(`tests/tui_labels.rs:143 == 44`)이 동작하고, VCD 스텝 시 물리 `scene_gen`과 `last_query`가 유지된다.
4. CLI 검증: `sililand` / `schematic` / `layout --rtl` / `export`에서 `--vcd`가 동작하고, 레이아웃 단독 입력, `--rtl` 없는 `layout`, `--mode pnr`(실제 `.def` 경로 포함)의 `export`, `--vcd` 없는 `--vcd-time`, VCD 파싱 실패 시 출력 파일을 생성·훼손하지 않고 선행 거부된다.
5. `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, `cargo bench --no-run`이 모두 통과하고 기존 테스트 회귀가 0건이다.

---

## 2. L2 병렬 실행 구조 & 기술 계약 · 충돌 선행 해소

### 2.1 전수 대조 및 기술 세부 계약

#### 1. L2.0 공용 계약 고정 (`src/lib.rs`, `src/scene.rs`, `src/vcd/{mod,parser,link,overlay}.rs`)

- **Clippy `-D warnings` & Wave L2.1 독립 테스트 선제 충족**:
  - `src/lib.rs`에 `pub mod vcd;`를 추가해 모든 공개 계약 타입·함수를 라이브러리 공개 API로 노출한다. 스텁의 미사용 매개변수는 `_` 접두어로 경고 0건을 보장한다.
  - `src/vcd/parser.rs` 스텁은 `load_vcd`에서 실제 `File::open(path)?`를 수행하고 `parse_vcd`는 `Ok(VcdData::default())`를 반환해 L2-C의 CLI 파일 누락 오류 검증을 지원한다.
  - `src/vcd/link.rs` 스텁은 `root_top`→`path` 순회 후 현재 모듈의 정확-이름 포트/넷 매칭(포트넷 중복 제거 + `by_ref` 맵 구축)을 제공해 L2-B와 L2-C가 합성 `VcdData`로 오버레이·도크·Inspector를 독립 검증하게 한다.
  - `src/vcd/overlay.rs` 스텁은 실제 5색 상수·`logic_color(BitState) -> Rgba`·`strip_vcd_overlay`·최소 `LayerId::WAVEFORM` 레이어 등록(`visible`, `z_order = 920.max(base+20)`)을 포함해 L2-C가 숫자키 레이어 토글과 Compare 이중 씬 갱신을 스텁 단계에서 즉시 검증하게 한다.

- **동결되는 `src/scene.rs` 추가 계약**:
  ```rust
  impl LayerId {
      pub const WAVEFORM: LayerId = LayerId(20);
      // is_pnr(): 10..=18 (L1.0), is_physical(): >= 100, is_layout(): is_pnr() || is_physical()
      pub fn is_overlay(self) -> bool {
          matches!(self.0, 5..=9 | 20)
      }
  }

  impl Layer {
      pub fn waveform(visible: bool) -> Self {
          Self {
              id: LayerId::WAVEFORM,
              name: SmolStr::new_static("Waveform"),
              z_order: 920,
              visible,
              color: Rgba::rgb(74, 222, 128),
              opacity: 255,
          }
      }
  }
  ```

- **동결되는 `src/vcd/mod.rs` 공개 데이터 모델 & 조회 API**:
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
  pub struct SignalSeriesId(pub u32);
  impl SignalSeriesId {
      pub fn index(self) -> usize { self.0 as usize }
  }

  #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
  pub enum BitState { Zero, One, X, Z, BusKnown, BusX, BusZ }

  /// Compact 4-state logic value (`size_of::<LogicVal>() == 24 B`, `(u64, LogicVal) == 32 B`).
  /// For `width <= 64`: per-bit encoding `0=(0,0)`, `1=(1,0)`, `X=(0,1)`, `Z=(1,1)` with bit 0 = LSB.
  /// For `width > 64`: normalized MSB-first ASCII string of length `width` (`'0'|'1'|'x'|'z'`).
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub enum LogicVal {
      Bits64 { val: u64, xz: u64, width: u32 },
      Wide(Arc<str>),
  }
  ```
  - `LogicVal` 메서드:
    - `pub fn scalar(bit: char) -> Self` (`width = 1`)
    - `pub fn from_bits(bits: &str, width: u32) -> Self`:
      - `_` 구분자 무시, 대소문자 정규화(`'0'|'1'|'x'|'z'`; 미지 문자는 `'x'`).
      - **IEEE Std 1364-2005 §18.2.2 Table 18-1 & Table 18-2 좌측 확장 규칙**: 선두 유효 비트가 `'0'`/`'1'`이면 `'0'`으로 좌측 확장, `'x'`이면 `'x'` 확장, `'z'`이면 `'z'` 확장(빈 문자열은 전체 `'x'`). `bits`가 `width`보다 길면 하위 `width`비트 절단(L2 자체 과폭 처리 규칙).
      - `width <= 64`: 임시 `String` 할당 없이 직접 `val`/`xz` 비트 누적; 마스크는 `if width >= 64 { u64::MAX } else { (1u64 << width) - 1 }`로 `1u64 << 64` 시프트 오버플로 차단.
      - `width > 64`: 동일한 좌측 확장·하위 절단 규칙으로 길이 `width`의 소문자 정규화 `Arc<str>` 생성.
    - `pub fn x(width: u32) -> Self`
    - `pub fn width(&self) -> u32`
    - `pub fn bit_at(&self, bit_from_lsb: u32) -> Option<Self>`: `bit_from_lsb < self.width()`일 때 해당 1비트 스칼라 `LogicVal` 반환(Inspector의 `instr[28]`·`op_a[0]` 상수 비트 슬라이스 조회용).
    - `pub fn bit_state(&self) -> BitState`: 멀티비트에서 X와 Z가 공존하면 경고 우선으로 `BusX`.
    - `pub fn format_compact(&self) -> SmolStr`: 1비트 `"0"`/`"1"`/`"X"`/`"Z"`; 정상 멀티비트 `"0x{:X}"`; 전체 X `"X"`, 전체 Z `"Z"`; 혼합 X/Z는 `width <= 8`이면 `"{width}'b{bits}"`, `width > 8`이면 니블 단위 `"0x..."`(알려진 니블 `0..F`, X 포함 `'X'`, Z 포함 `'Z'`, 선행 `0` 니블 축약).
    - `pub fn format_binary(&self) -> String`: Inspector용 `"{width}'b..."`.
  - `VcdSignal`, `SignalSeries`, `VcdData`:
    ```rust
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct VcdSignal {
        pub scope: Vec<SmolStr>,
        pub name: SmolStr,
        /// Optional bus slice (`"[31:0]"`) or single-bit index (`"[0]"`) preserved from `$var`.
        pub bit_range: Option<SmolStr>,
        pub width: u32,
        pub series: SignalSeriesId,
    }

    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct SignalSeries {
        /// Normalized: strictly ascending timestamps, adjacent duplicate values removed.
        pub changes: Vec<(u64, LogicVal)>,
        pub width: u32,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct VcdData {
        pub timescale_num: u32, // `Default` sets `1` (parser rejects explicit `$timescale 0`)
        pub timescale_unit: SmolStr,
        pub signals: Vec<VcdSignal>,
        pub series: Vec<SignalSeries>,
        /// Normalized: strictly ascending unique timestamps. May be empty if VCD has none.
        pub timestamps: Vec<u64>,
    }
    ```
    - `VcdData` 메서드 (경계 계약 L2.0 고정 + 단위 테스트):
      - `start_time(&self) -> u64`: `self.timestamps.first().copied().unwrap_or(0)`
      - `end_time(&self) -> u64`: `self.timestamps.last().copied().unwrap_or(0)`
      - `value_at(&self, id: SignalSeriesId, time: u64) -> LogicVal`: `partition_point(|&(t, _)| t <= time)` 기반 마지막 `<= time` 엔트리 반환; 그 이전 값이 없으면 `LogicVal::x(series.width)`(단일 시리즈 $O(\log T)$).
      - `prev_change(&self, id: SignalSeriesId, time: u64) -> Option<u64>`: `partition_point(|&(t, _)| t < time)` 기반 엄격 `< time` 마지막 시각.
      - `next_change(&self, id: SignalSeriesId, time: u64) -> Option<u64>`: `partition_point(|&(t, _)| t <= time)` 기반 엄격 `> time` 첫 시각.
      - `has_transition_in(&self, id: SignalSeriesId, lo: u64, hi: u64) -> bool`: 웨이브폼 트랙의 좁은 열에서 구간 `(lo, hi]` 내부 전이 유무를 $O(\log T)$로 판정.
      - `format_time(&self, time: u64) -> String`: `u128::from(time) * u128::from(self.timescale_num)` (`Default`가 `timescale_num = 1`을 설정하고 파서가 `$timescale 0`을 거부하므로 `.max(1)` 보정 불필요); `timescale_unit`이 비어 있으면 숫자만, 있으면 `"{scaled} {unit}"` 반환.
      - `timestamp_index_at(&self, time: u64) -> usize`: `timestamps.is_empty()`이면 `0`, 아니면 `partition_point(|&t| t <= time).saturating_sub(1)`(직전/일치 실제 타임스탬프 인덱스).
  - `MatchedSignal`, `VcdDesignLink`:
    ```rust
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct MatchedSignal {
        pub design_ref: DesignRef,
        /// Companion `DesignRef::Net` when `design_ref` is a `Port` backed by a port net.
        pub net_ref: Option<DesignRef>,
        pub display_name: SmolStr,
        pub series: SignalSeriesId,
    }

    impl MatchedSignal {
        pub fn is_port(&self) -> bool {
            matches!(self.design_ref, DesignRef::Port(..))
        }
    }

    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct VcdDesignLink {
        pub matched: Vec<MatchedSignal>,
        pub root_scope: Vec<SmolStr>,
        /// Full VCD scope matching the current drilled-down module (`root_scope + inst_names`).
        pub target_scope: Vec<SmolStr>,
        /// O(1) lookup from either `design_ref` or companion `net_ref` to index in `matched`.
        pub by_ref: HashMap<DesignRef, usize>,
    }
    ```
    - `VcdDesignLink` 메서드:
      - `pub fn match_module(vcd: &VcdData, design: &Design, root_top: ModuleId, path: &HierarchyPath) -> Self` (`link::match_module` 위임)
      - `pub fn matched_for(&self, r: DesignRef) -> Option<&MatchedSignal>` (`self.by_ref.get(&r).map(|&i| &self.matched[i])` — $O(1)$)
      - `pub fn series_for(&self, r: DesignRef) -> Option<SignalSeriesId>` ($O(1)$)
      - `pub fn index_of(&self, r: DesignRef) -> Option<usize>` ($O(1)$)
      - `pub fn rebuild_index(&mut self)`: `matched`로부터 `by_ref`를 구축(포트 `design_ref`와 `net_ref` 양쪽 등록).
  - `pub use` 재노출 (`src/vcd/mod.rs`):
    - `pub use parser::{load_vcd, parse_vcd};` *(L3 `crate::vcd::parse_vcd(bytes.as_slice())` 호환)*
    - `pub use overlay::{COLOR_BUS_KNOWN, COLOR_ONE, COLOR_X, COLOR_Z, COLOR_ZERO, apply_vcd_to_schematic, apply_vcd_with_link, logic_color, strip_vcd_overlay};`

---

#### 2. Track L2-A — 스트리밍 IEEE 1364-2005 VCD 파서 · 계층 스코프 매처 · 피처 (`src/vcd/parser.rs`, `src/vcd/link.rs`, `fixtures/synopsys/alu_sim.vcd`, `tests/vcd_parser.rs`)

- **스트리밍 VCD 파서 (`src/vcd/parser.rs`)**:
  - `load_vcd(path: &Path) -> Result<VcdData>`: `BufReader::new(File::open(path)?)`로 열어 `parse_vcd` 호출(오류 시 파일 경로 컨텍스트 부착).
  - `parse_vcd<R: BufRead>(reader: R) -> Result<VcdData>`:
    - 단일 `String` 줄 버퍼를 `read_line(&mut line)`으로 재사용해 스트리밍 토큰화하되, **명령 상태를 줄 경계를 넘어 유지**하고 **한 줄에 여러 명령이 나열된 입력**도 정확히 처리한다(`read_to_string` 전체 적재 금지). 각 토큰은 줄 번호(`line_no`)를 동반한다.
    - **헤더 (IEEE 1364-2005 §18.2.3.1–7)**:
      - `$timescale ... $end`: 단일 토큰(`100ps`, `1ns`)과 분리 토큰(`100 ps`, `1 ns`, 줄바꿈 포함) 모두 파싱한다. **배율 `0`은 명시적 오류로 거부**한다(`max(1)`로 조용히 정상화 금지). 숫자만 있고 단위가 없는 경우 `timescale_unit = ""` 허용.
      - `$scope <type> <name> $end` → `scope_stack.push(name)`, `$upscope $end` → `scope_stack.pop()`(언더플로 시 줄 번호 포함 오류).
      - `$var <type> <width> <id_code> <ref> [bit_range] $end` (§18.2.3.7 문법 18-15):
        - `real` / `realtime` (및 비디지털 `string`) 선언은 `$end`까지 소비하고 **디지털 `signals`·`id_to_series`에 등록하지 않는다**(대신 `ignored_ids: HashSet<SmolStr>`에 기록하거나 `r`/`R` 본문 소비 시 무시해 가짜 `X` 행 및 점수 오염 원천 차단).
        - `id_code`: 인쇄 가능 ASCII `33..=126` (`'!'..='~'`) 문자열을 대소문자·기호(`#`, `$end` 포함) 그대로 보존한다. 동일 `id_code` 별칭은 기존 `SignalSeriesId`를 재사용(전이 중복 저장 0건).
        - `<ref>` 및 선택 `[bit_range]` 처리:
          - `<ref>`가 `\`로 시작하는 Verilog 이스케이프 식별자이면 공백 전까지 한 토큰을 통째로 `name`에 보존하고 내부 괄호(`\foo[3:0]`, `\u_rf/regs[0][0]`)를 절대 자르지 않는다.
          - 비이스케이프 `<ref>` 뒤에 `$end` 전 별도 토큰 `[...]`이 있으면 `bit_range = Some(tok)`으로 저장한다(단일 비트 인덱스 `[0]`과 버스 범위 `[31:0]` 모두 보존).
          - 별도 토큰이 없고 비이스케이프 `<ref>` 자체가 `[...]`로 끝나면: 콜론 `:` 포함 버스 범위(`instr[31:0]`)는 `name = "instr"`, `bit_range = Some("[31:0]")`로 분리하고, 단일 비트 인덱스(`sig[0]`)도 `name = "sig"`, `bit_range = Some("[0]")`로 **인덱스를 보존**해 `sig [0]`과 `sig [1]`이 같은 `sig`로 덮어쓰이지 않게 한다.
      - `$date`, `$version`, `$comment` 등 기타 `$... $end` 헤더 블록은 `$end`까지 스킵한다.
      - `$enddefinitions $end` 도달 전 EOF이면 줄 번호와 원인을 담아 오류 반환.
    - **본문 (IEEE 1364-2005 §18.2.2)**:
      - `$comment ... $end`: 본문에서도 `$end`까지 완전히 스킵(`$comment` 내부의 `#`·값 변경 무시).
      - `$dumpvars`, `$dumpon`, `$dumpoff`, `$dumpall`, `$end`: 네 덤프 블록의 키워드와 닫는 `$end`만 소비하고 내부의 모든 값 변경(`$dumpoff`의 `X` 포함)을 `current_time`에 기록한다.
      - `#<u64>`: 명시 타임스탬프 기록(`seen_time = true`, `current_time = t`). `timestamps`에 푸시하고 이전 시각보다 작으면 `timestamps_unordered = true` 플래그 표시.
      - 첫 명시 `#<t>` 이전(`!seen_time`)에 값 변경(예: `$dumpvars`)이 기록되면 `current_time = 0`을 사용하고 `timestamps`에 `0`을 1회 포함한다. 파일이 곧바로 `#50`으로 시작하면 불필요한 `0`을 주입하지 않는다.
      - **토큰 위치 기반 값 변경 파싱** (줄 끝으로 잘림 판정 금지; ID 위치에서는 `#`·`$end`도 유효한 ID):
        - 스칼라: 첫 문자가 `'0'|'1'|'x'|'X'|'z'|'Z'`이고 길이 >= 2이면 `id = &tok[1..]` 전체를 대소문자 그대로 읽어 `LogicVal::scalar(c)` 기록(길이 1 단독 스칼라 문자는 오류).
        - 벡터: 첫 문자가 `'b'|'B'`이면 `bits = &tok[1..]`, 다음 토큰 `id`를 읽어 `LogicVal::from_bits(bits, series.width)` 기록(`id`가 EOF로 누락되면 줄 번호 포함 오류).
        - 실수: 첫 문자가 `'r'|'R'`이면 다음 토큰 `id`까지 두 토큰을 소비한 뒤 무시(`id`가 EOF로 누락되면 줄 번호 포함 오류!).
      - **종료 단계 정규화 (3단계 고정 순서)**:
        1. 전역 `timestamps`: `timestamps_unordered`이면 `sort_unstable()`, 그 후 **항상 `dedup()`** 실행(연속 `#5 #5` 중복 제거).
        2. 각 `SignalSeries::changes`: 파싱 중에는 도착 순서를 보존하고(선제 인접 동값 축약 금지 — `#10 0! #30 0! #20 1!` 손상 방지!), 종료 시:
           - 해당 시리즈에 시간 역행이 있었으면 **`sort_by_key(|(t, _)| *t)` 안정 정렬**(동일 시각 도착 순서 보존)
           - **동일 시각의 마지막 기록만 유지**(`#5 1! #5 0!` → `(5, 0)`)
           - **인접 동값 축약**(`#0 0! #5 0!` → `(5, 0)` 제거, `prev_change`/`next_change`가 실제 변화만 가리키게 함).
        3. 명시 타임스탬프와 변경이 전혀 없는 VCD는 `timestamps = []` 빈 정상 데이터로 반환.

- **설계 계층 스코프 매처 (`src/vcd/link.rs`)**:
  - `pub fn match_module(vcd: &VcdData, design: &Design, root_top: ModuleId, path: &HierarchyPath) -> VcdDesignLink`:
    1. **루트→현재 모듈 & 인스턴스 경로 해석**: `root_top`에서 `path.0`의 `InstanceId`들을 따라가며 `(current_mod_id, inst_names: Vec<SmolStr>)`를 동시에 구한다(`design.primary_top()`에 의존하지 않아 Compare의 `cmp.top`이나 `--top` 지정 모듈도 정확히 매칭).
    2. **최적 `root_scope` 점수화 & 동률 해소**:
       - `top_mod = design.module(root_top)`의 정규화 포트·넷 이름 집합(`top_names`)과 자식 인스턴스 이름 집합(`top_insts`)을 구축한다.
       - `vcd.signals`의 모든 고유 스코프 `s`에 대해, `s` 직속 신호 중 `top_names`와 일치하는 **서로 다른** 정규화 이름 개수(`distinct_hits`)를 계산한다.
       - 비교 키 (높을수록 우선, 깊이보다 의미 근거 우선):
         1. `distinct_hits` (직속 고유 매칭 신호 수)
         2. `exact_top_name`: `s.last().map(|n| n.as_str()) == Some(top_mod.name.as_str())`
         3. `child_inst_hits`: `vcd.signals`의 스코프 중 `s`의 직계 자식 이름이 `top_insts`에 속하는 고유 개수 (예: `tb_alu`와 `tb_alu.dut`가 4포트로 동점일 때 `tb_alu.dut`는 자식 `u_dec`/`u_rf`/`u_alu` 3개 일치 → `tb_alu`의 0개를 확실히 제침!)
         4. `is_dut_name`: `s.last()`가 `"dut" | "uut" | "u_dut" | "top"` (대소문자 무시)
         5. 완전 동률 시 VCD 선언 순서(최초 출현 스코프) 우선.
    3. **`target_scope` 계산 & 이름 정규화**:
       - `target_scope = [root_scope..., inst_names...]`.
       - `norm_signal_name(sig)`:
         - `sig.name`의 선행 `\` 제거(이스케이프 내부의 `[0][0]`·`/`·`[3:0]`은 보존).
         - `sig.bit_range`가 단일 비트 인덱스(`"[0]"` 등 콜론 없음)인 경우: `name`과 `bit_range`를 합친 `"{name}[0]"`으로 키를 유지해 `sig [0]`·`sig [1]`이 전체 버스 `sig`를 덮어쓰지 않게 한다! (단, `module`의 실제 1비트 넷 이름 자체가 `"sig[0]"`이면 정확 매칭되고, 버스 `"sig"`에는 버스 범위 `None` 또는 `Some("[msb:lsb]")`만 매칭된다.)
       - **직속 우선 · 상대 경로 보조**: `target_scope` 직속 신호 맵(`direct_map`)을 먼저 조회하고, 없을 때만 `target_scope` 하위 스코프의 상대 경로(`sub/sig`, `u_rf/regs[0][0]` 등) 맵(`rel_map`)을 조회한다.
    4. **포트 우선 · 중복 제거 · $O(1)$ `by_ref` 구축**:
       - `current_mod.ports` 선언 순으로 매칭 → `DesignRef::Port(current_mod_id, port.id)` + `net_ref: port.net_id.or_else(|| current_mod.find_net(&port.name)).map(|n| DesignRef::Net(current_mod_id, n))`, 해당 `NetId` 방문 표시.
       - 미방문 `current_mod.nets` 선언 순으로 매칭 → `DesignRef::Net(current_mod_id, net.id)`, `net_ref: None`.
       - `link.rebuild_index()`로 `by_ref` 완성.

- **교육용 피처 `fixtures/synopsys/alu_sim.vcd` (전수 검산 기준표)**:
  - `$comment` 헤더에 출처를 명시: *"`fixtures/verilog/02_alu_hier.v` (`op == 0 ? a + b : a ^ b`, 리셋 포트 없음) 대상 교육용 수작업 RTL 자극. `#10`에서 테스트벤치 `tb_alu`가 초기 레지스터(`regs[0]=0x0, regs[1]=0x5, regs[2]=0x3, regs[3]=0x14, regs[4]=0x16`)를 프리로드한다. `alu_syn.vg`에서는 동일 피처의 포트·넷·이스케이프 넷 이름 매핑과 단일 비트 핀 표시를 검증한다."*
  - 스코프 구성: `$timescale 1 ns $end`, `$scope module tb_alu $end` → `$scope module dut $end` 아래 `alu_top` 전 포트(`clk`, `instr[31:0]`, `result_out[31:0]`, `zero_flag`), 전 내부 넷(`alu_op[3:0]`, `rs1[4:0]`, `rs2[4:0]`, `rd[4:0]`, `reg_we`, `op_a[31:0]`, `op_b[31:0]`, `alu_result[31:0]`), 이스케이프 레지스터 비트 넷(`\u_rf/regs[0][0]`, `\u_rf/regs[1][0]`)을 선언하고, 하위 스코프 `u_dec`/`u_rf`/`u_alu` 포트를 부모와 동일 `id_code`로 별칭 선언해 드릴다운 및 ID 앨리어싱을 동시 검증한다(또한 `tb_alu` 상위에 4개 테스트벤치 포트 별칭을 함께 두어 동점 해소 규칙까지 실증 가능).
  - **8클록 사이클 전수 검산표** (`clk` 20 ns 주기: 상승 `#10, #30, #50, #70, #90, #110, #130, #150`, 하강 `#20, #40, #60, #80, #100, #120, #140, #160`; `instr`는 하강 에지 셋업 → 상승 에지 레지스터 래치):

    | 시각 (ns) | `clk` | `instr` (hex) | `alu_op / rs1 / rs2 / rd / we` | `op_a` | `op_b` | `alu_result` = `result_out` | `zero_flag` | 비고 / 레지스터 갱신 |
    |---:|---:|---|---|---|---|---|---:|---|
    | `#0` | `0` | `0x0000_0000` | `0 / 0 / 0 / 0 / 0` | `X` | `X` | `X` | `X` | 전원 인가 초기 미지 상태 (`\u_rf/regs[0..1][0] = X`) |
    | `#10` | `1` | `0x0000_0000` | `0 / 0 / 0 / 0 / 0` | `0x0` | `0x0` | `0x0` | `1` | TB 초기 프리로드 (`r0=0, r1=5, r2=3, r3=0x14, r4=0x16`), `X→0`, `regs[0][0]=0, regs[1][0]=1` |
    | `#20–#30` | `0→1` | `0x0088_A001` | `0(ADD) / 1 / 2 / 5 / 1` | `0x5` | `0x3` | `0x8` | `0` | `#30` posedge: `regs[5] <= 0x8` |
    | `#40–#50` | `0→1` | `0x0084_C001` | `0(ADD) / 1 / 1 / 6 / 1` | `0x5` | `0x5` | `0xA` | `0` | `#50` posedge: `regs[6] <= 0xA` |
    | `#60–#70` | `0→1` | `0x0304_0001` | `0(ADD) / 6 / 1 / 0 / 1` | `0xA` | `0x5` | `0xF` | `0` | `#70` posedge: `regs[0] <= 0xF` (**`\u_rf/regs[0][0]` `0→1`**) |
    | `#80–#90` | `0→1` | `0x1008_E001` | `1(XOR) / 0 / 2 / 7 / 1` | `0xF` | `0x3` | `0xC` | `0` | `#90` posedge: `regs[7] <= 0xC` (`0xF ^ 0x3 = 0xC`) |
    | `#100–#110` | `0→1` | `0x3305_0001` | `3(XOR) / 6 / 1 / 8 / 1` | `0xA` | `0x5` | `0xF` | `0` | `#110` posedge: `regs[8] <= 0xF` (`0xA ^ 0x5 = 0xF`) |
    | `#120–#130` | `0→1` | `0x1319_2001` | `1(XOR) / 6 / 6 / 9 / 1` | `0xA` | `0xA` | `0x0` | **`1`** | `#130` posedge: `regs[9] <= 0x0`, **`zero_flag = 1`** |
    | `#140–#160` | `0→1→0` | `0x0191_4001` | `0(ADD) / 3 / 4 / 10 / 1` | `0x14` | `0x16` | **`0x2A`** | **`0`** | `#150` posedge: `regs[10] <= 0x2A`, `#160` negedge 완료 |

---

#### 3. Track L2-B — 실시간 회로도 신호 값 오버레이 · 배지 절단 방지 · SVG 연동 (`src/vcd/overlay.rs`, `src/render/labels.rs`, `tests/vcd_overlay.rs`)

- **신호 색상 팔레트 (`src/vcd/overlay.rs`)**:
  ```rust
  pub const COLOR_ONE: Rgba = Rgba::rgb(74, 222, 128);       // 1: vivid green
  pub const COLOR_ZERO: Rgba = Rgba::rgb(96, 165, 250);      // 0: cool slate-blue
  pub const COLOR_X: Rgba = Rgba::rgb(248, 113, 113);        // X / BusX: alert red
  pub const COLOR_Z: Rgba = Rgba::rgb(251, 191, 36);         // Z / BusZ: amber
  pub const COLOR_BUS_KNOWN: Rgba = Rgba::rgb(56, 217, 210); // known multi-bit bus: bright teal
  ```
- **오버레이 적용 계약 (`<= 7`인자, $O(I)$ 단일 씬 순회)**:
  - `pub fn strip_vcd_overlay(scene: &mut Scene)`: `LayerId::WAVEFORM` 아이템·레이어 제거.
  - `pub fn apply_vcd_to_schematic(scene: &mut Scene, design: &Design, root_top: ModuleId, path: &HierarchyPath, vcd: &VcdData, time: u64, visible: bool) -> usize`: `VcdDesignLink::match_module(vcd, design, root_top, path)` 호출 후 `apply_vcd_with_link` 위임.
  - `pub fn apply_vcd_with_link(scene: &mut Scene, link: &VcdDesignLink, vcd: &VcdData, time: u64, visible: bool) -> usize`:
    - **반환값 정의**: 가시 기하가 1개 이상 매칭되어 오버레이가 그려진 **고유 매칭 신호 수**(`usize`).
    1. `strip_vcd_overlay(scene)` 수행. `link.matched.is_empty()`이면 조기 반환 `0`.
    2. 매칭 신호별 `(color, badge_text)`를 1회 계산하고, 신호별 최적 배지 앵커 후보 슬롯 `badge_anchor: Vec<Option<(u8 /* priority: 0=port, 1=horiz, 2=fallback */, Point, Anchor)>>`과 `drawn: Vec<bool>`을 준비한다.
    3. `scene.items`를 **1회 선형 순회**하며 `link.index_of(r)` ($O(1)$ 해시 조회!)로 매칭 신호 인덱스 `idx`를 얻는다(`!scene.layer_visible(it.layer)`이면 건너뜀):
       - `LayerId::PORTS`의 `Primitive::Rect { min, max, .. }`:
         - 동일 사각형 테두리(`fill: None, stroke: color, double_border: false`) 추가, `drawn[idx] = true`.
         - **우선순위 0 (포트 상자 최우선)**: SVG `PAD = 2.0` 여백(`src/export/svg.rs:23,50`)을 넘지 않도록, 포트 상자가 `scene.bounds.max_x` 우측 끝에 가까우면 `(Point::new(max.x, min.y - 1.0), Anchor::Right)`, 좌측 끝에 가까우면 `(Point::new(min.x, min.y - 1.0), Anchor::Left)`, 그 외는 중앙 `(Point::new((min.x + max.x) * 0.5, min.y - 1.0), Anchor::Center)`로 우선순위 0 앵커 확정(기존 우선순위 1·2를 덮어써 `src/schematic/mod.rs:151-160`의 배선 선행 순서를 올바르게 역전!).
       - `LayerId::WIRES | LayerId::BUSES`의 `Primitive::Polyline { points, is_bus, .. }`:
         - `points.is_empty()`이면 무시. 아니면 `Primitive::Polyline { points: points.clone(), is_bus: *is_bus, stroke: color }` 추가, `drawn[idx] = true`.
         - 아직 우선순위 `0`·`1` 배지 앵커가 없으면 첫 수평 세그먼트(`(a.y - b.y).abs() < 1e-6 && (a.x - b.x).abs() >= 1.0`) 중점 `(mid_x, a.y - 1.0)`, `Anchor::Center`를 우선순위 1로 기록; 아직 어떤 앵커도 없으면 `points.first()` 위치 `(p.x, p.y - 1.0)`, `Anchor::Center`를 우선순위 2로 기록(빈 `points`에서 패닉 없음).
    4. `drawn`이 참인 신호가 0개면(예: `PORTS`·`WIRES`·`BUSES`가 모두 숨겨진 상태) 배지도 0개 생성하고 조기 반환 `0` (또는 `visible` 레이어만 유지할 필요 없이 빈 상태로 종료).
    5. `drawn[idx] == true`인 각 신호의 최종 선택된 앵커 1곳에 `Primitive::Label` 배지를 추가한다(기저 기하가 모두 숨겨진 신호에는 배지 0건).
    6. `let z = 920i32.max(scene.max_base_z().saturating_add(20));`로 `Layer { z_order: z, ..Layer::waveform(visible) }`를 추가하고, 모든 오버레이 아이템을 `SceneItem { layer: LayerId::WAVEFORM, design_ref: None, primitive }`로 `scene.items.extend(...)`에 추가(**`scene.bounds` 무변경**).
    7. SVG 내보내기(`src/export/svg.rs:94-105`)는 `LayerId::WAVEFORM.is_overlay() == true`를 자동 인식해 `<g id="layer-waveform">`을 출력한다(`src/export/svg.rs` 무수정).

- **뷰포트 가장자리 부분 숫자 절단 방지 (`src/render/labels.rs`, Track L2-B 독점 소유)**:
  - 현행 `LabelPlacer::place` (`src/render/labels.rs:505-513,589-610`)는 화면 밖 일부가 잘리는 후보도 그대로 통과시켜 `box_tui.rs:292-320`이 `=0x2A`를 `=0x2`로 잘못 자를 수 있다(`REVIEW_L2.md` #8 실측).
  - `Auto` 모드에서 `item.layer == LayerId::WAVEFORM`인 값 배지는:
    1. `len > w`이면 온전한 값을 표시할 수 없으므로 생략한다.
    2. `col < 0` 또는 `col + len > w`이면 `col = col.clamp(0, w - len)`으로 뷰포트 안쪽으로 이동한 뒤 일반 `is_free` 충돌 검사를 수행한다.
    3. 이동 후에도 충돌하면 생략한다(전체 원본 값은 하단 웨이브폼 도크와 Inspector에서 항상 열람 가능).
  - `All` 모드는 기존대로 충돌 검사 생략, `Off` 모드는 모든 라벨 숨김 유지. 모든 렌더 서피스(`box_tui`, `braille`, `halfblock`, `raster`)가 동일 `LabelPlacer`를 공유하므로 전 서피스 일관 동작한다.

---

#### 4. Track L2-C — 하단 도킹 웨이브폼 TUI · Compare 이중 링크 · Inspector · 독립 틱 · CLI (`src/tui/waveform.rs`, `src/tui/{app,view,input,inspector,modals,pnr_session,mod}.rs`, `src/main.rs`, `tests/asic_learning_lab.rs`, `tests/tui_labels.rs`, `tests/tui_waveform.rs`)

- **`VcdState` & 유니코드 웨이브폼 위젯 (`src/tui/waveform.rs`)**:
  - `pub const VCD_PLAY_MS: u64 = 250;`
  - `VcdState`:
    - `pub data: VcdData` (단일 사본)
    - `pub rtl_link: VcdDesignLink` (`self.rtl()` + `self.top` + `self.path`)
    - `pub gate_link: VcdDesignLink` (`cmp.design` + `cmp.top` + 빈 경로)
    - `pub active_is_gate: bool` (도크가 현재 표시·조작하는 설계 소속)
    - `pub cursor_idx: usize`, `pub signal_cursor: usize`, `pub signal_scroll: usize`
    - `pub view_start: u64`, `pub view_end: u64`
    - `pub visible: bool` (사용자 표시 의도, 기본 `true`), `pub overlay_visible: bool` (기본 `true`), `pub playing: bool`
    - `pub area: Rect`, `pub track_area: Rect` (실제 렌더된 비어 있지 않은 영역만 보관; 숨김/축소 시 `Rect::default()`로 초기화)
  - **시간 ↔ 트랙 열 공용 투영 & 스냅 (`u128` 산술)**:
    - `pub fn col_to_time(col: u16, width: u16, view_start: u64, view_end: u64) -> u64`: `width <= 1 || view_end <= view_start`이면 `view_start` 반환; 그 외 `view_start + (((view_end - view_start) as u128 * col as u128) / (width - 1) as u128) as u64` (양 끝이 정확히 `view_start`/`view_end`에 정합).
    - `pub fn time_to_col(time: u64, width: u16, view_start: u64, view_end: u64) -> u16`: `width <= 1 || view_end <= view_start`이면 `0`; 그 외 `u128` 비율로 `0..width` 클램프.
    - 마우스 클릭 스냅 규칙: `target_t = col_to_time(...)` → `data.timestamp_index_at(target_t)`(직전/일치 실제 타임스탬프 1개 규칙 통일).
    - 스텝(`h`/`l`/`H`/`L`/`,`/`;`/재생) 시 `cursor_time()`이 `[view_start, view_end]`를 벗어나면 줌 폭을 유지한 채 창을 슬라이드해 커서가 항상 보이게 유지한다.
    - 단일 타임스탬프(`start == end`) 또는 빈 타임스탬프 VCD에서 `Space`·`r`·줌·트랙 클릭 모두 안전 동작(0 나눗셈 없음, 단일/빈 시점에서는 재생 즉시 `false`).
  - **렌더링 (`render_waveform`)**:
    - 테두리 제목(80열 중앙 30칸 우선순위): 시각과 재생 여부를 맨 앞에 배치(`" Wave {cur} [{▶|‖}] / {end} [{div}/div] "`, Compare 활성 시 `[RTL]`/`[Gate]` 표시 포함)해 좁은 화면에서도 현재 시각과 재생 상태가 잘리지 않게 한다.
    - 좌측 열(`18..=22`열, `inner.width / 2` 상한): 활성 링크(`active_link()`)의 신호명(말줄임) + 우측 정렬 현재 컴팩트 값, 신호 상태 색상, 선택 행 반전 강조.
    - 우측 트랙 열(`track_area`): `[view_start, view_end]`를 공용 `col_to_time` 구간 `[t_lo, t_hi]`로 투영:
      - 1비트: 직전 열 말단 상태 vs 현재 열 말단 상태 + `has_transition_in(series, t_lo, t_hi)`를 함께 판정해 상승 `╱`(녹), 하강 `╲`(청), 열 내부 다중 전이/짧은 펄스 `╳`/`╱` 강조, 유지 `1`→`‾`(녹), 유지 `0`→`▁`(청), `X`→`▒`(적), `Z`→`─`(호박)로 표시(좁은 열 안의 짧은 펄스 누락 방지).
      - 멀티비트: 값 구간을 `╡ <compact_val> ╞` 로젠지 형태로 표시(경계 `╳`/`╡`/`╞`, 공간 허용 시 값 텍스트 출력, `BusKnown` 청록 / `BusX` 적색 / `BusZ` 호박색).
      - 활성 커서 열(`time_to_col(cursor_time())`): 전 행 커서 배경 강조 + 상단 `▼`.
    - 활성 링크의 매칭 신호가 0건이면 `" No VCD signals matched this module"` 1줄 표시.

- **통합 화면 분할 · 80열 배지 우선순위 · 축소 시 포커스 복귀 (`src/tui/view.rs`, `src/tui/app.rs`)**:
  - `Regions`에 `waveform: Rect` 추가. `App::regions(&self, area: Rect)` 단일 함수에서:
    - `dock_h`: `self.vcd.as_ref().is_some_and(|v| v.visible) && self.design.is_some() && main.height >= 10`일 때 `((main.height as usize * 30) / 100).clamp(6, 12) as u16` (`main.height = 9/10/22/48` → `0/6/6/12`; `10`에서 캔버스 4행(테두리 포함, 내부 2행) 확보), 그 외 `0`.
    - `main`을 먼저 수직 분할해 `[canvas_area, waveform]`을 만들고, `canvas_area`만 Split 시 좌우 분할해 `[left, right]`를 생성한다.
  - `layout_canvases()` 및 `render()`에서 `r.waveform.is_empty()`이면:
    - `vcd.area = Rect::default()`, `vcd.track_area = Rect::default()`로 즉시 비운다(`vcd.visible` 사용자 의도는 보존).
    - `self.focus == Focus::Waveform`이면 `Focus::Canvas`로 자동 복귀시킨다.
  - `self.waveform_shown(&self) -> bool`: `self.regions(self.area).waveform.height > 0` (단, `self.area`가 아직 `Rect::default()`인 헤드리스 초기화 직후에는 `vcd.visible && self.design.is_some()`로 판단하지 않고 첫 `render`/`layout_canvases`에서 실제 영역으로 확정). `focus_order()`는 실제 표시 중인(`!r.waveform.is_empty()`) 경우에만 맨 뒤에 `Focus::Waveform`을 포함한다.
  - `top_line(&self)`: VCD 로드 시 `[VCD: <time>] ` 배지를 **모드 태그(`[Schematic] ` / `[Split] ` / `[Compare] ` / `[Gate] `) 바로 뒤(STA/RC 배지 앞)**에 배치한다. VCD 미로드 시 출력 0자이므로 기존 STA/SPEF/DRC 테스트 100% 불변이며, VCD + STA + RC 동시 로드 시에도 80열 터미널의 24~40열 구간에 `[VCD: 130 ns]`가 온전히 표시된다.
  - `status_line(&self)`: VCD 로드 ∧ `self.view_mode != ViewMode::Pnr` 시 `W:Wave  ,;:Step  ` 힌트를 `ACCENT` 색으로 1회만 출력한다(L3 Lab에서도 동일 분기 재사용).

- **Compare 이중 링크 · 레이어 순서 · 빠른 스텝 · 키/마우스 (`src/tui/{app,input}.rs`)**:
  - `ViewerOptions` (`src/tui/mod.rs:77-86`)에 `pub vcd: Option<VcdData>` 추가(`src/main.rs`의 로드 지점에 `vcd` 전달; L1에서 이미 `..ViewerOptions::default()`로 정리되지 않은 리터럴이 `tests/asic_learning_lab.rs` 등에 남아 있으면 함께 정합). `App::apply_options`가 `opts.vcd`를 `self.set_vcd(vcd)`로 연결.
  - `App::set_vcd(&mut self, vcd: VcdData)`: `rtl_link` (`self.top + self.path`)와 Compare 시 `gate_link` (`cmp.top + 빈 경로`)를 구축하고 양쪽 가시 회로도에 VCD 적용.
  - **설계별 링크 갱신 & 재적용 분리**:
    - 설계/모듈/경로/PG 변경(`put_schematic`, `rebuild_gate_schematic`, `set_compare`, `drill_down`, `go_up`, `reload`, `P`, `v`): 해당 설계의 링크(`rtl_link` 또는 `gate_link`)를 재매칭하고 `signal_cursor`/`signal_scroll`을 새 길이에 클램프한다.
    - **고정 레이어 적용 순서**: 회로도 오버레이 전체 재적용(`put_schematic` / `reapply_gate_overlays`)에서 **`RC` → `Clock` → `Waveform` → `Timing` → `Cone`(+ Compare 다중 강조)** 순으로 적용한다(VCD 미로드 시 `Waveform` 스킵 → 기존 `6`/`7` 순서 불변; 10층 동시 활성 시 `Waveform`은 `1`–`9` 안에, `Cone`은 10번째).
    - **순수 VCD 시각 스텝 (`step_vcd` / `apply_vcd_step`)**: 기존 `rtl_link`/`gate_link`를 재사용해 보이는 각 회로도 팬(좌측 회로도, Compare Split 우측 Gate 회로도)의 `LayerId::WAVEFORM`만 `apply_vcd_with_link`로 교체하고 **변경한 팬에만 `self.touch(right)`**를 호출한다. RC·STA·Cone 재계산, `select_ref`, `bump_overlay()`, `layout.last_query` 무효화를 절대 실행하지 않는다! (레이어 목록 순서를 유지하려면 기존 `WAVEFORM` 레이어 슬롯 위치를 제자리 갱신하거나 위치 보존 삽입을 사용한다.)
  - **포커스 · `e` 내보내기 · 선택 동기화**:
    - `right_active()`는 `Focus::Waveform`일 때 `false` 고정 대신, Compare Split에서 `vcd.active_is_gate`이면 `true`(우측 Gate), 그 외 `false`(좌측 회로도)를 반환하거나, `export()`가 `Focus::Waveform`에서 도크의 `active_is_gate`에 해당하는 회로도 팬을 내보내도록 한다(Layout Split에서는 항상 좌측 회로도). `W`는 도크만 숨기며 SVG 포함 여부는 `vcd.overlay_visible`로 결정한다.
    - 도크에서 `j`/`k` 이동 또는 행 클릭 시 반드시 L1의 `self.select_ref(Some(matched.design_ref), vcd.active_is_gate)`를 호출한다(`self.selected = ...` 직접 대입 금지).
    - 회로도 포커스 전환(클릭, `Tab`으로 좌/우 캔버스 전환, `v`로 Gate 단독 진입) 시 `vcd.active_is_gate`를 해당 회로도 소속(`is_gate_pane`)으로 맞추고 `signal_cursor`/`signal_scroll`을 클램프한다.
    - 기존 선택 변경 경로(`select_ref` 내부 끝, 시간 스텝 제외)에서 `self.sync_waveform_selection()`을 1회 호출해 현재 선택 소속과 일치하는 링크 행으로 도크 커서·스크롤을 동기화한다.
  - **키바인딩 (`src/tui/input.rs`)**:
    - 전역 `command_key`:
      - `W`: `self.vcd.is_some() && self.design.is_some()`일 때 `visible` 토글(숨김 시 `Focus::Waveform → Focus::Canvas`). 비반복.
      - `,` / `;`: `self.vcd.is_some()`일 때 이전/다음 타임스탬프 1스텝(`repeats()` 포함).
    - `Focus::Waveform` 전용 `waveform_key(code)` (`apply_key`에서 `pan_step`·P&R `Space`/`r` 이전 분기):
      - `h`/`Left` (-1), `l`/`Right` (+1), `H` (-10), `L` (+10) 스텝
      - `j`/`Down`, `k`/`Up` 신호 선택 이동 → `select_ref(Some(matched.design_ref), active_is_gate)`
      - `+`/`=` 줌인(`×0.5`), `-` 줌아웃(`×2.0`), `f` 전체 시간 피트
      - `Space` 재생/일시정지(끝 시각이면 `0`으로 되감아 재생, 단일/빈 시점이면 정지 유지), `r` 첫 타임스탬프로 되감기(재생 중지)
    - `toggle_layer` (`input.rs:437-462`):
      - `Some(LayerId::WAVEFORM) => return self.toggle_vcd_overlay()`.
      - `LayerId::BUSES | LayerId::WIRES | LayerId::PORTS` 토글 시: `self.vcd.is_some()`이면 해당 회로도 팬(Compare Split이면 양쪽)의 VCD 오버레이를 즉시 재적용해 숨긴 도형의 색 복사본과 배지가 남지 않게 한다.
  - **마우스 (`src/tui/input.rs:336-410`)**:
    - 모달 차단 뒤, **캔버스 `Drag` 시작 전**에 `Down(Left)`가 `!vcd.area.is_empty() && vcd.area.contains(pos)`인지 먼저 검사한다.
    - 해당 시 `self.drag = None`, `self.set_focus(Focus::Waveform)`:
      - `inner = Block::bordered().inner(vcd.area)` 내부의 유효 행(`row_idx = signal_scroll + (row - inner.y) < active_link.matched.len()`)이면 신호 선택 + `select_ref(..., active_is_gate)`. 테두리·제목·빈 하단 행은 기존 선택 유지.
      - `vcd.track_area.contains(pos)`이면 `col_to_time` + `timestamp_index_at`으로 커서 이동 + `apply_vcd_step()`.
      - 즉시 `return true`로 캔버스 드래그/클릭 차단.

- **독립 자동 재생 틱 (`src/tui/pnr_session.rs`, `src/tui/mod.rs`)**:
  - `App` 메서드:
    - `pub fn vcd(&self) -> Option<&VcdState>`
    - `pub fn vcd_playing(&self) -> bool` (`self.vcd.as_ref().is_some_and(|v| v.playing)`)
    - `pub fn needs_pnr_flow_tick(&self) -> bool`: 기존 `needs_tick()` 로직 그대로(P&R/Flow 전용).
    - `pub fn pnr_flow_tick_interval(&self) -> Duration`: 기존 `tick_interval()` 로직 그대로(`250/120/60/30/15 ms`, `100 ms`, `33 ms`).
    - `pub fn tick_pnr_flow(&mut self) -> bool`: 기존 `tick()` 로직 그대로.
    - `pub fn tick_vcd(&mut self) -> bool`: `playing`이면 다음 타임스탬프로 1스텝(`apply_vcd_step()`), 끝 시각 도달 시 `playing = false`.
    - 공개 호환 `needs_tick(&self)` = `self.needs_pnr_flow_tick() || self.vcd_playing()`.
    - 공개 호환 `tick_interval(&self)`: 양쪽 활성 시 `self.pnr_flow_tick_interval().min(Duration::from_millis(VCD_PLAY_MS))`, VCD만 활성 시 `Duration::from_millis(VCD_PLAY_MS)`, P&R/Flow만 활성 시 `self.pnr_flow_tick_interval()` (기존 P&R 테스트 100% 동일).
    - 공개 호환 `tick(&mut self) -> bool`: `let a = self.tick_pnr_flow(); let b = self.tick_vcd(); a | b` (조기 반환·단락 금지!).
  - 이벤트 루프 (`src/tui/mod.rs:256-343`):
    - `last_tick` (P&R/Flow 전용)과 `last_vcd_tick` (VCD 전용) **두 개의 독립 `Instant`**를 유지한다.
    - `before_pnr = playback(app)`과 `before_vcd = vcd_playback(app)`을 **독립** 기록한다(Schematic으로 돌아와 `self.pnr`가 남아 있어도 VCD의 첫 `Space` 재개를 놓치지 않음!).
    - 대기 시간은 `anim_wait`(16 ms), `pnr_wait`(P&R/Flow 기한, 최대 33 ms), `vcd_wait`(VCD `250 ms` 기한, 최대 33 ms), `reloads`(200 ms) 중 **최솟값**을 택한다.
    - 기한 도래 시 `last_tick.elapsed() >= app.pnr_flow_tick_interval()`이면 `tick_pnr_flow()`만, `last_vcd_tick.elapsed() >= Duration::from_millis(VCD_PLAY_MS)`이면 `tick_vcd()`만 각각 실행한다(16 ms 카메라 글라이드나 30 ms P&R 프레임이 VCD를 앞당기지 않으며, VCD 250 ms가 P&R 33 ms 수신을 늦추지 않는다!).
    - `restarted_pnr`는 `last_tick`만, `restarted_vcd`는 `last_vcd_tick`만 초기화해 각 재생기의 첫 프레임 유지가 서로 간섭하지 않는다.

- **Inspector 라이브 값 & 스크롤 보존 (`src/tui/inspector.rs`)**:
  - `InspectorKey` (L1의 5-튜플 확장):
    `(Option<DesignRef>, bool /* selected_is_gate */, HierarchyPath, u64 /* overview_gen */, u64 /* overlay_gen */, Option<u64> /* vcd_time */)`.
  - `same_item` 비교는 `(k.0, k.1, &k.2, k.3) == (key.0, key.1, &key.2, key.3)`로 유지(`overlay_gen`과 `vcd_time` 제외!) → VCD 스텝/재생 시 라인은 즉시 갱신되지만 **`inspector_scroll.at`은 0으로 초기화되지 않는다**! (`set_vcd`로 VCD 데이터 자체를 교체할 때만 `self.inspector_cache = None`.)
  - 선택 소속(`selected_is_gate`)에 따라 `(design, link)`를 결정한다:
    - `Port` / `Net` 선택: `link.matched_for(sel)`이 있으면 `Value @ {time}` 필드(1비트는 `0`/`1`/`X`/`Z`, 멀티비트는 `{compact} ({binary})`, 신호 상태 색상) 출력.
    - `Instance(mod_id, id)` 선택: 각 연결 `conn`에 대해 다음 우선순위로 핀 값을 해석해 기존 핀 줄(`dir_glyph`, `conn_label`, `conn.expr`, `[CLK]`/`[PG]`/`Cap`) 뒤에 `  ={compact}` 스팬(신호 상태 색상)을 덧붙인다:
      1. **자식 스코프 덤프 핀 우선**: `vcd.signals`에서 스코프 `link.target_scope + [inst.name]`의 직속 신호 중 `conn_label(child, conn)`과 일치하는 신호가 있으면 그 `series` 값 사용.
      2. **전체 이스케이프 넷 이름 확인**: `expr = conn.expr.trim()` (선행 `\` 제거) 자체가 `module`의 실제 넷 이름(예: `u_rf/regs[0][0]`)과 일치하면 그 넷의 `series` 값 사용.
      3. **직접 넷 연결**: `conn.net_ids.len() == 1`이고 `expr`가 해당 넷 이름 자체(인덱스/연산자 없음)이면 그 넷의 `series` 값 사용.
      4. **상수 단일 비트 슬라이스**: `expr`가 `<net_name>[<const_idx>]` 형태이고 `conn.net_ids.len() == 1`이면, `net.range`의 `(msb, lsb)` 방향을 반영해 `bit_from_lsb = if msb >= lsb { idx - lsb } else { lsb - idx }` (범위 내일 때만)로 `val.bit_at(bit_from_lsb)`의 1비트 값만 표시(예: `op_a = 0xA`일 때 `op_a[0]`은 `=0`, 절대 `=0xA` 금지!).
      5. 상수(`1'b1`), 빈 핀(`.CO()`), 범위 외/복합 식: 값 스팬 생략, 기존 식과 Liberty 메타데이터 보존.
    - `Module` 기본 화면: 하단에 `VCD` 요약(`Time`, `Matched` 신호 수) 추가.

- **Help 모달 (`src/tui/modals.rs`, `tests/tui_labels.rs`)**:
  - L1 병합본 42행에서 인덱스 `40`(`j k PgUp PgDn`) 바로 뒤, 마지막 `"/ on a layout"`(`Search its cells and nets`) 바로 앞에 VCD 3행(인덱스 `41..=43`)을 삽입 → 총 **45행**, 폭 `66` 유지:
    1. `("W", "Toggle VCD waveform panel")` *(19 + 25 = 44 <= 64)*
    2. `(", / ;", "VCD: prev / next timestamp")` *(19 + 26 = 45 <= 64)*
    3. `("Waveform focus", "h/l step, j/k sig, +/- zoom, Space, f, r")` *(19 + 40 = 59 <= 64)*
  - 인덱스 검증: `P = 27`, `D/T/e = 34/35/36`, `j k PgUp PgDn = 40`, VCD = `41..43`, `Search = 44`; 24행 `End` 범위 `[23, 45)`에 `P(27)`와 `Search(44)` 공존; 50행(내부 48행)에 전 45행 표시.
  - `tests/tui_labels.rs:143`: L1의 `41`을 정확 **`44`**로 갱신하고 테스트 함수명도 `45_rows`로 정합(절대 `>= 40`으로 완화 금지).

- **CLI 플래그 & 거부 검사 (`src/main.rs`)**:
  - `ViewArgs` (기본/`schematic`): `--vcd <FILE>`. 주 입력이 레이아웃(DEF/GDS/OASIS)이면 `--show-pg`/`--watch`/`--compare`와 함께 로드 전에 `reject()` 거부.
  - `LayoutArgs` (`layout`, `FlowArgs`/`PnrArgs`에는 미노출): `--vcd <FILE>`. `rtl.rtl.is_empty()`이면 `rtl.given().into_iter().chain([("--vcd", vcd.is_some())])`로 로드 전 거부(`"without --rtl naming the RTL to show beside the layout"`).
  - `Command::Export`: `--vcd <FILE>` + `--vcd-time <u64>` (도움말에 원시 VCD tick 단위 명시, 예: `Raw VCD timestamp tick to sample (requires --vcd)`).
    - 적용 불가 조합은 VCD/설계 로드 및 출력 파일 열기 전에 선행 거부:
      - 레이아웃 파일 입력(`not_verilog(file)`): `--vcd`, `--vcd-time` 거부.
      - `--vcd-time` 단독(`--vcd` 없음): `bail!("--vcd-time requires --vcd")`.
      - `--mode pnr` / `-o *.def`: `--vcd`, `--vcd-time` 거부.
    - VCD 파싱(`load_vcd`) 실패도 출력 SVG 파일을 열거나 자르기 전에 오류 반환.
    - `ModeArg::Schematic`: `vcd_time.unwrap_or_else(|| vcd.start_time())` 시각으로 `apply_vcd_to_schematic(&mut scene, &design, top, &HierarchyPath::default(), &vcd, time, true)` 호출 후 `write_svg`.

---

### 2.2 파일 소유권 표 (Wave L2.1 파일 중복 = ∅)

| 단계 / 트랙 | 브랜치 | 독점 소유 파일 | 읽기 전용 참조 |
|---|---|---|---|
| **L2.0** (선행 계약 고정) | `main` | `src/lib.rs`, `src/scene.rs`, `src/vcd/mod.rs`, `src/vcd/parser.rs` *(스텁)*, `src/vcd/link.rs` *(정확-이름 스텁)*, `src/vcd/overlay.rs` *(최소 레이어 스텁)* | 전체 코드베이스 |
| **Track L2-A** (스트리밍 VCD 파서 · 매처 · 피처) | `feat/l2-vcd-parser` | `src/vcd/parser.rs`, `src/vcd/link.rs`, `fixtures/synopsys/alu_sim.vcd`, `tests/vcd_parser.rs` | `src/vcd/mod.rs`, `src/ir.rs`, `fixtures/verilog/02_alu_hier.v`, `fixtures/synopsys/alu_syn.vg`, `tests/synopsys_netlist.rs` |
| **Track L2-B** (실시간 회로도 오버레이 · 배지 절단 방지 · SVG) | `feat/l2-vcd-overlay` | `src/vcd/overlay.rs`, `src/render/labels.rs`, `tests/vcd_overlay.rs` | `src/vcd/mod.rs`, `src/scene.rs`, `src/schematic/{mod,route}.rs`, `src/sta/overlay.rs`, `src/phys/spef.rs`, `src/export/svg.rs`, `src/render/box_tui.rs` |
| **Track L2-C** (웨이브폼 TUI · Compare 이중 링크 · Inspector · 독립 틱 · CLI) | `feat/l2-tui-waveform` | `src/tui/waveform.rs`, `src/tui/app.rs`, `src/tui/view.rs`, `src/tui/input.rs`, `src/tui/inspector.rs`, `src/tui/modals.rs`, `src/tui/pnr_session.rs`, `src/tui/mod.rs`, `src/main.rs`, `tests/asic_learning_lab.rs` *(리터럴 정합 필요 시)*, `tests/tui_labels.rs` *(143행 `41 → 44`)*, `tests/tui_waveform.rs` | `src/vcd/mod.rs`, `src/scene.rs`, `src/tui/sta_state.rs`, `tests/tui_sta.rs`, `tests/tui_spef_rc.rs`, `tests/tui_drc.rs`, `tests/synopsys_tui.rs`, `tests/pnr_integration.rs` |
| **Wave L2.2** (통합 E2E · CLI 검증 · 문서) | `main` | `tests/vcd_e2e.rs`, `tests/cli_validation.rs`, `README.md` *(병합 보정 시만 최소 수정)* | 전 트랙 병합 결과, `fixtures/verilog/02_alu_hier.v`, `fixtures/synopsys/alu_syn.vg`, `fixtures/synopsys/alu_sim.vcd` |

- **Wave L2.1 교집합 검증**: A(4파일) ∩ B(3파일) = ∅, A ∩ C(12파일) = ∅, B ∩ C = ∅ (합집합 19파일, 겹침 0건).

> **워커 위생 규칙 (전 단계 필수)**: 모든 Orchestrator와 트랙 워커는 작업 디렉터리·임시 경로·worktree 어디서도 **`rm -rf`를 절대 실행하지 않는다 (NEVER run `rm -rf`)**. 임시 테스트 파일은 `env!("CARGO_TARGET_TMPDIR")` (또는 기존 테스트 패턴의 PID 태그 파일 후 `fs::remove_file`)만 사용한다(`tempfile` 크레이트 추가 금지).

---

### 2.3 3단계 실행 흐름

```text
[L2.0 계약 · LayerId::WAVEFORM · src/vcd 공개 모델 고정 (main, Orchestrator)]
  - src/scene.rs: LayerId::WAVEFORM = LayerId(20), is_overlay() = 5..=9 | 20, Layer::waveform()
  - src/lib.rs: pub mod vcd;
  - src/vcd/mod.rs: LogicVal (width: u32, == 24 B, bit_at, IEEE 1364 §18.2.2 left-extension), BitState,
                    VcdData (u128 format_time, O(log T) queries, has_transition_in, single/empty guards),
                    MatchedSignal, VcdDesignLink (root_top, target_scope, by_ref O(1) lookup), 단위 테스트
  - src/vcd/{parser,link,overlay}.rs: 경고 0건 스텁 (link.rs 정확-이름 + by_ref, overlay.rs 색+최소 레이어)
  - 게이트(fmt / clippy --locked --all-targets -D warnings / test --locked / bench --no-run) 통과 후 분기
        │
        ├──▶ [Wave L2.1 / Track L2-A] feat/l2-vcd-parser   (vcd/{parser,link}.rs, alu_sim.vcd, tests/vcd_parser.rs)
        ├──▶ [Wave L2.1 / Track L2-B] feat/l2-vcd-overlay  (vcd/overlay.rs, render/labels.rs, tests/vcd_overlay.rs)
        └──▶ [Wave L2.1 / Track L2-C] feat/l2-tui-waveform (tui/{waveform,app,view,input,inspector,modals,pnr_session,mod}.rs,
                                                            main.rs, tests/{asic_learning_lab,tui_labels,tui_waveform}.rs)
        │
        ▼ (3개 브랜치 main 순차 병합 + cargo test --locked 통과)
[Wave L2.2 통합 E2E · CLI 검증 · README · 릴리스 게이트 (main, Orchestrator)]
  - tests/vcd_e2e.rs: (a) 02_alu_hier.v + alu_sim.vcd 전 8사이클(ADD/XOR/zero_flag/0x2A)·u_alu 드릴다운·Inspector·SVG,
                      (b) alu_syn.vg + mini_stdcell.lib + alu_sim.vcd 포트/넷/이스케이프 넷 매칭·단일 비트 핀 슬라이스,
                      (c) Compare Split(02_alu_hier.v + --compare alu_syn.vg + alu_sim.vcd) 이중 링크 독립·`e` 저장·스크롤 유지,
                      (d) Layout Split(alu_icc2.def + --rtl alu_syn.vg + alu_sim.vcd + STA/SPEF/DRC) 좌/우 씬 분리 z-order 검증
  - tests/cli_validation.rs: --vcd / --vcd-time --help 배치·거부 규칙(실제 .def 경로 포함)·export SVG (ALU 상수 경로) 검증
  - README.md: Features, CLI 예시, Keybindings(HELP 45행과 일치), Architecture 갱신
  - 최종 게이트: fmt + clippy(--locked --all-targets -D warnings) + test(--locked) + bench(--no-run)
```

---

## 3. 가드·과설계 감사 반영 (Added Guards & Left Out)

### Added Guards

| Guard | 일상적 사용에서 도달하는 조건 | 사용자가 보는 결과 |
|---|---|---|
| `LayerId::WAVEFORM`의 `is_overlay() == true`, `design_ref: None`, `scene.bounds` 무변경 (`scene.rs`, `vcd/overlay.rs`) | VCD 타임스탬프를 넘기거나 회로도의 포트·와이어·인스턴스를 클릭할 때 | 카메라 피트가 움직이지 않고 기존 객체 선택·`n`/`N` 순환 및 `LabelPlacer` 오버레이 우선순위가 유지됨 |
| 파일 열기·UTF-8 읽기·`$timescale 0`·`$enddefinitions` 누락·잘린 스칼라/벡터/실수 ID 오류 반환 (`vcd/parser.rs`) | 존재하지 않는 경로, 바이너리 파일, 불완전한 VCD를 `--vcd`로 열었을 때 | 패닉 없이 파일 경로·줄 번호·원인이 담긴 오류 메시지를 1회 출력하고 종료 |
| 전역 `timestamps` 역행 정렬+중복 제거 및 시리즈별 3단계 정규화(안정 정렬→동시각 최종값→인접 동값 축약) (`vcd/parser.rs`) | `$dumpvars` 직후 `#0`, 연속 `#5 #5`, 비단조 타임스탬프가 있는 VCD를 읽을 때 | 전역 스텝은 시각당 1회만 이동하고 `value_at`/`prev_change`/`next_change`가 실제 변화만 정확히 반환 |
| 단일/빈 타임스탬프 및 0폭 트랙 분기 (`vcd/mod.rs`, `tui/waveform.rs`) | `#0`만 있는 VCD나 아주 좁은 창에서 `Space`·`r`·줌·트랙 클릭을 할 때 | 0 나눗셈·인덱스 패닉 없이 단일 시점에 정지 상태로 안전하게 표시 |
| `VcdState` 이중 링크(`rtl_link`/`gate_link`) 및 `selected_is_gate` 분리 (`tui/{waveform,app,inspector}.rs`) | Compare Split에서 `ModuleId`·`PortId` 번호가 겹치는 RTL과 Gate를 번갈아 클릭하거나 `v`로 전환할 때 | RTL `u_dec.instr`과 Gate `alu_top.clk`가 뒤섞이지 않고 각 설계의 올바른 값·도크 행·SVG가 표시됨 |
| Inspector 핀 값 해석 우선순위(자식 덤프 핀 → 전체 이스케이프 넷 → 직접 넷 → `BitRange` 단일 비트 슬라이스) (`tui/inspector.rs`) | `alu_syn.vg`에서 `instr[28]`·`op_a[0]`이나 `\u_rf/regs[0][0]`에 연결된 셀을 선택할 때 | 1비트 슬라이스 핀에 32비트 버스 전체 값 대신 해당 1비트 값이 표시되고, 이스케이프 넷은 원 넷 그대로 조회됨 |
| `2`/`3`/`4`(`PORTS`/`BUSES`/`WIRES`) 토글 시 VCD 즉시 재적용 & 숨긴 신호 배지 0건 (`tui/input.rs`, `vcd/overlay.rs`) | VCD 오버레이가 켜진 상태에서 기저 배선이나 포트를 끌 때 | 숨긴 도형의 색 복사본이나 떠 있는 값 배지가 남지 않음 |
| `Auto` 모드 `LayerId::WAVEFORM` 배지 가장자리 안쪽 이동/통째 생략 (`render/labels.rs`) | 80×24 도크 적용 등 좁은 캔버스에서 `=0x2A` 같은 값 배지가 화면 끝에 걸릴 때 | `=0x2`처럼 다른 숫자로 잘려 보이지 않고 안쪽으로 이동하거나 통째로 생략되며 원값은 도크·Inspector에 유지됨 |
| 통합 `regions` 기반 `main.height < 10` 도크 숨김 + `area`/`track_area` 초기화 + `Focus::Waveform → Canvas` 복귀 (`tui/{view,app,input}.rs`) | 터미널 높이를 10행 미만으로 줄이거나 `W`로 도크를 닫을 때 | 캔버스 최소 높이가 유지되고 보이지 않는 도크로 `Tab`이나 마우스 클릭이 새지 않음 |
| 독립 VCD vs P&R/Flow 틱 기한 및 `restarted` 판별 (`tui/{mod,pnr_session}.rs`) | P&R과 VCD가 동시에 재생되거나 P&R에서 돌아와 VCD를 `Space`로 재개할 때 | VCD는 정확히 `250 ms` 간격·첫 프레임 유지로 동작하고 P&R `33..250 ms`·카메라 `16 ms`와 서로 간섭하지 않음 |
| CLI 적용 불가 조합 선행 거부 (`main.rs`) | 레이아웃 단독 입력, `--rtl` 없는 `layout`, `--mode pnr`의 `export`, `--vcd` 없는 `--vcd-time`, 손상 VCD를 실행할 때 | 기존 출력 파일을 생성·수정하지 않고 적용 불가 옵션명과 원인을 즉시 출력 |
| `W`/`Space`/`f`/`r` 비반복, `,`/`;`·방향키 반복 허용 (`tui/input.rs`) | 토글 키를 길게 누르거나 `,`/`;`로 파형을 연속 스크럽할 때 | 토글·재생은 1회만 전환되고 스텝은 누른 채 부드럽게 이동 |

### Left Out, and the Result

- **FST / LXT2 / GHW / FSDB 바이너리 웨이브폼 포맷**: 순수 Rust 무의존성 IEEE 1364-2005 VCD만 지원한다. 바이너리 파일을 전달하면 UTF-8 읽기 또는 `$enddefinitions` 누락 오류로 거부된다.
- **물리 레이아웃(`DEF`/`GDSII`/`OASIS`) 위 VCD 신호 오버레이**: VCD 실시간 오버레이는 RTL/게이트 회로도(`Schematic`, Compare 양쪽, Layout Split 좌측)에만 그려진다. `--rtl` 없는 `sililand layout --vcd`는 거부된다.
- **`real` / `realtime` / `string` VCD 변수 값 저장·표시**: 선언 단계에서 디지털 신호 목록에서 제외하고 본문 `r`/`R<float> <id>`는 소비 후 무시한다. 디지털 4상태(`0`/`1`/`X`/`Z`) 신호만 타임스토어와 도크에 표시된다.
- **임의 Verilog 표현식 평가기(결합·산술·부분 범위 슬라이스)**: Inspector 핀 라이브 값은 자식 덤프 핀·직접 넷·상수 단일 비트 슬라이스(`[i]`)만 해석한다. 복합 식·상수·빈 핀은 기존 식 원문과 Liberty 메타데이터만 표시한다.
- **radix 수동 전환, 아날로그 파형, 다중 마커(A/B 델타), 신호 그룹 접기, VCD 자동 리로드**: 자동 hex/binary 표시와 단일 커서만 제공한다. `--watch`는 VCD 데이터를 다시 읽지 않으므로(같은 디렉터리의 `.vcd` 저장이 설계 재로드 이벤트를 일으킬 수는 있음) VCD 파일이 바뀌면 다시 열어 반영한다.
- **인위적 VCD 파일 크기/신호 수 제한 캡, `memmap2`, `rayon` 병렬 파싱**: 요청되지 않은 제한과 외부 크레이트를 배제한다. 대형 VCD의 로드 시간과 메모리는 전이 수(엔트리당 32 B + 시각/`Wide`/정렬 임시 공간)에 비례한다.
- **VCD 재생 속도 가변(`[ / ]`)**: P&R/Flow의 `[ / ]`와 혼동을 막기 위해 고정 `250 ms` 간격 재생과 수동 스텝(`h`/`l`/`H`/`L`/`,`/`;`)만 제공한다.

---

## 4. 트랙별 워커 Brief

### Brief L2.0 — Orchestrator (`main`, Wave L2.1 분기 전 선행 1커밋)
```text
Goal: Freeze `LayerId::WAVEFORM = LayerId(20)` in `src/scene.rs`, expose `pub mod vcd` in `src/lib.rs` with the 24 B `LogicVal` (`width: u32`, `bit_at`, IEEE 1364-2005 §18.2.2 left-extension), `VcdData` (`u128` time scaling, `O(log T)` queries, `has_transition_in`, single/empty-timestamp safety), `MatchedSignal`, and `VcdDesignLink` (`root_top` signature, `target_scope`, O(1) `by_ref` lookup) in `src/vcd/mod.rs`, plus warning-free stubs in `src/vcd/{parser,link,overlay}.rs` so Wave L2.1 tracks build and test independently with zero file overlap.
Size: core about 210 lines; stop and report if new/rewritten product code reaches 630 lines
Don't: add any dependency to `Cargo.toml`; use `unsafe`; grow `size_of::<SceneItem>()` past 64 B, `size_of::<Primitive>()` past 48 B, or `size_of::<LogicVal>()` past 24 B; touch `src/render/*`, `src/tui/*`, `src/main.rs`, or `src/export/*`; leave `dead_code` or `unused_variables` warnings (prefix unused stub params with `_`); NEVER run `rm -rf`
Done when:
  - `src/scene.rs` defines `LayerId::WAVEFORM = LayerId(20)`, updates `LayerId::is_overlay()` to `matches!(self.0, 5..=9 | 20)` (keeping `is_pnr()==false`, `is_physical()==false`, `is_layout()==false`), and adds `Layer::waveform(visible)` with `z_order: 920`.
  - `src/lib.rs` exports `pub mod vcd;`.
  - `src/vcd/mod.rs` defines `SignalSeriesId`, `BitState`, `LogicVal` (`Bits64 { val: u64, xz: u64, width: u32 }` + `Wide(Arc<str>)`, `scalar`, `from_bits` with `_` stripping, IEEE 1364-2005 §18.2.2 Table 18-1/18-2 left-extension, safe 64-bit mask without `1u64 << 64`, `x`, `width`, `bit_at`, `bit_state`, `format_compact`, `format_binary`), `VcdSignal`, `SignalSeries`, `VcdData` (`start_time`, `end_time`, `value_at` returning last `<= t` or `LogicVal::x(width)`, `prev_change` `< t`, `next_change` `> t`, `has_transition_in`, `u128` `format_time`, `timestamp_index_at`), `MatchedSignal` (`design_ref`, `net_ref`, `display_name`, `series`, `is_port()`), and `VcdDesignLink` (`matched`, `root_scope`, `target_scope`, `by_ref: HashMap<DesignRef, usize>`, `match_module(vcd, design, root_top, path)`, `matched_for`, `series_for`, `index_of`, `rebuild_index`), plus `pub use parser::{load_vcd, parse_vcd};` and `pub use overlay::{...};`.
  - `src/vcd/parser.rs` stub opens the file in `load_vcd` and returns `Ok(VcdData::default())` in `parse_vcd`; `src/vcd/link.rs` stub walks `root_top`->`path`, matches exact port/net names in the resolved module, and populates `by_ref`; `src/vcd/overlay.rs` defines color constants, real `logic_color`, `strip_vcd_overlay`, and minimal `apply_vcd_with_link`/`apply_vcd_to_schematic` (`<= 7` args each) that register `LayerId::WAVEFORM` with `z_order = 920.max(base+20)` when `matched` is non-empty so Track L2-C can test digit-key toggling immediately.
  - Unit tests in `src/vcd/mod.rs` verify `size_of::<LogicVal>() == 24`, 4-state encoding/64-bit mask/`Wide` >64-bit/IEEE 1364 §18.2.2 left-extension/`bit_at`/formatting, `O(log T)` `value_at`/`prev_change`/`next_change`/`has_transition_in`, single-timestamp (`#0`) & empty-timestamp edge cases, `u128` `format_time`, and `LayerId::WAVEFORM` predicates.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, and `cargo bench --no-run` pass.
Objections: one section in the report, with file:line evidence
```

### Brief L2-A — Track L2-A (`feat/l2-vcd-parser`, 스트리밍 VCD 파서 · 스코프 매처 · 교육용 피처)
```text
Goal: Implement the IEEE 1364-2005 streaming VCD parser (`src/vcd/parser.rs`), explicit-`root_top` hierarchical/escaped-name design scope matcher (`src/vcd/link.rs`), verified 8-cycle RTL fixture (`fixtures/synopsys/alu_sim.vcd`), and parser/matcher integration tests (`tests/vcd_parser.rs`).
Size: core about 280 lines (excluding fixture & tests); stop and report if new/rewritten product code reaches 840 lines
Don't: modify `src/vcd/mod.rs`, `src/vcd/overlay.rs`, `src/scene.rs`, `src/render/*`, `src/tui/*`, or `src/main.rs`; add Cargo dependencies or use `unsafe`; read the entire VCD into one `String` (reuse a line buffer via `BufRead::read_line`); coerce `$timescale 0` via `.max(1)` (reject it); drop adjacent equal values before out-of-order sorting; collapse `$var` single-bit indices `sig [0]`/`sig [1]` into `sig` or split escaped names like `\foo[3:0]`; register `real`/`realtime` declarations as fake `X` signals; let shorter `tb_alu` beat `tb_alu.dut` on a tie; add arbitrary file-size/signal-count caps; use `tempfile` (use `CARGO_TARGET_TMPDIR`); NEVER run `rm -rf`
Done when:
  - `src/vcd/parser.rs` streams via reusable `BufRead::read_line` buffer with cross-line & multi-command-per-line state machine: parses `$timescale` (`100ps`/`100 ps`, rejects factor 0), `$scope`/`$upscope`, `$var` (preserves single-bit `[0]` and escaped names `\foo[3:0]`, full ASCII 33..=126 case-sensitive multi-char IDs including `#`/`$end` in ID position, shares `SignalSeriesId` across aliases, skips `real`/`realtime` declarations), `$enddefinitions`, skips `$date`/`$version`/`$comment` (also in body); handles `#<t>` (injects `0` only if changes precede first `#`, never if file starts at `#50`; sorts if non-monotonic and always dedups), all 4 dump blocks (`$dumpvars`/`$dumpon`/`$dumpoff`/`$dumpall` preserving `$dumpoff` X), scalar `[01xXzZ]<id>`, vector `[bB]<bits> <id>` (`_` stripped before width calc), consumes `r`/`R<float> <id>` (errors on truncated `r` missing `<id>`), and normalizes each series via stable sort by time -> keep last write at equal time -> adjacent same-value dedup.
  - `src/vcd/link.rs::match_module(vcd, design, root_top, path)` walks `root_top`->`path` to obtain `current_mod` and instance names, scores candidate root scopes by distinct matched direct-child signal names first, breaking ties by exact `top_mod.name` > matching child instance scopes > DUT heuristic > declaration order, prefers direct `target_scope` match over relative `sub/sig`, preserves multi-index escaped nets (`\u_rf/regs[0][0]` -> `u_rf/regs[0][0]`), preserves per-scope names of aliased child signals, orders ports before internal nets with `net_ref` deduplication, and builds O(1) `by_ref` + `target_scope`.
  - `fixtures/synopsys/alu_sim.vcd` is a hand-verified 8-cycle IEEE 1364 VCD matching `fixtures/verilog/02_alu_hier.v` (`op==0 ? a+b : a^b`, `$comment` documenting `#10` testbench preload of `regs[0..4]`, exact verified `instr` words, ADD/XOR transitions, `\u_rf/regs[0][0]` `0->1` at `#70`, `zero_flag=1` at `#130`, `result_out=0x2A` at `#150`, plus aliased `u_dec`/`u_rf`/`u_alu` child scopes).
  - `tests/vcd_parser.rs` tests multi-line/multi-cmd headers, `$timescale 0` rejection, `#`/`$end` as IDs, `sig [0]` vs `sig [1]` & `\foo[3:0]` preservation, `real` declaration skip + `r` ignore + truncated `r` error, all 4 dump blocks, out-of-order `#10 0! #30 0! #20 1!` & `#0 0! #5 1! #5 0!` & `#5 #5` normalization, `#50` start (no synthetic `0`), `#0`-only & empty-timestamp VCDs, `>64`-bit `Wide`, root tie-break (`tb_alu` vs `tb_alu.dut`), flat `[]`, drilled `u_dec`/`u_rf`/`u_alu`, and `alu_syn.vg` escaped nets (`\u_rf/regs[0][0]`, `\u_rf/regs[1][0]`).
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked` pass.
Objections: one section in the report, with file:line evidence
```

### Brief L2-B — Track L2-B (`feat/l2-vcd-overlay`, 실시간 회로도 오버레이 · 배지 절단 방지 · SVG 연동)
```text
Goal: Implement live 4-state/bus schematic signal coloring and priority-ordered value badge placement on `LayerId::WAVEFORM` in `src/vcd/overlay.rs`, prevent partially clipped numeric `WAVEFORM` badges in `Auto` mode in `src/render/labels.rs`, and verify geometry, bounds invariance, rendering, and SVG export in `tests/vcd_overlay.rs`.
Size: core about 130 lines (`overlay.rs` ~105, `labels.rs` ~25); stop and report if new/rewritten product code reaches 390 lines
Don't: modify `src/vcd/{mod,parser,link}.rs`, `src/scene.rs`, `src/export/svg.rs`, `src/tui/*`, or `src/main.rs`; mutate `scene.bounds` (never use `scene.push` for overlay items); attach `design_ref: Some(_)` to any `LayerId::WAVEFORM` item; emit duplicate badges per signal or any badge when all base geometry for a signal is hidden; index empty `Polyline.points` unchecked; add `#[allow(clippy::too_many_arguments)]` (keep all functions `<= 7` args); NEVER run `rm -rf`
Done when:
  - `src/vcd/overlay.rs` implements `logic_color`, `strip_vcd_overlay`, `apply_vcd_with_link` (O(1) lookup via `link.index_of`, single pass over `scene.items`, returning count of matched signals with visible geometry drawn), and `apply_vcd_to_schematic(scene, design, root_top, path, vcd, time, visible)`.
  - Matched visible `LayerId::PORTS` rects and `LayerId::WIRES`/`LayerId::BUSES` polylines are cloned onto `LayerId::WAVEFORM` with live 5-color strokes; each drawn signal gets at most one `Primitive::Label` badge with strict priority: Port box first (with Left/Center/Right anchor keeping the badge inside `scene.bounds.expand(2.0)` SVG padding) > visible horizontal wire midpoint > first non-empty point; signals whose base layers are all hidden emit zero primitives and zero badges.
  - `LayerId::WAVEFORM` is added with `z_order = 920i32.max(scene.max_base_z().saturating_add(20))`, `visible`, `design_ref: None`, and bit-for-bit unchanged `scene.bounds`.
  - `src/render/labels.rs` ensures `LayerId::WAVEFORM` badges in `Auto` mode never render partially clipped numbers (e.g., `=0x2` for `=0x2A`) at viewport edges: shifts inward to `[0, width - len]` when it fits without collision, else drops the badge whole (while `All` and `Off` preserve their existing semantics).
  - `tests/vcd_overlay.rs` tests `02_alu_hier.v` with synthetic `VcdData`: all 5 colors (`1`/`0`/`X`/`Z`/bus), Port-before-Wire badge priority (even though wires appear earlier in `scene.items`), hidden base layers producing 0 badges, empty-polyline safety, `scene.bounds` invariance, `hit_test` still returning underlying `Port`/`Net` refs, `z_order` on standard schematic (`CLOCK_TREE < WAVEFORM < TIMING_PATH`), `render_box` on a tight 28x14 docked canvas confirming zero partially clipped `=0x2` badges, and `export_svg` emitting `<g id="layer-waveform">` with live hex colors and value badges inside the SVG viewBox.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked` pass.
Objections: one section in the report, with file:line evidence
```

### Brief L2-C — Track L2-C (`feat/l2-tui-waveform`, 하단 웨이브폼 TUI · Compare 이중 링크 · Inspector · 독립 틱 · CLI)
```text
Goal: Build the interactive docked bottom waveform TUI panel (`src/tui/waveform.rs`), Compare dual-link (`rtl_link`/`gate_link`) support, Inspector pin bit-slice & scroll-preserving live readouts, deterministic layer order & `2`/`3`/`4` resync, unified `regions` shrink/focus recovery, independent VCD vs P&R/Flow playback timers, 80-col `[VCD: ...]` badge, exact 45-row Help, and `--vcd` / `--vcd-time` CLI wiring across `src/tui/{app,view,input,inspector,modals,pnr_session,mod}.rs` and `src/main.rs`, with tests in `tests/tui_waveform.rs`, `tests/tui_labels.rs`, and internal `src/tui/app.rs`.
Size: core about 440 lines; stop and report if new/rewritten product code reaches 1,320 lines
Don't: modify `src/vcd/*`, `src/scene.rs`, `src/render/*`, or `src/export/*`; add Cargo dependencies; invalidate `self.layout.last_query` or recompute RC/STA/Cone or call `select_ref`/`bump_overlay` when stepping VCD timestamps; assign `self.selected = ...` directly (always go through L1's `select_ref(target, is_gate)`); duplicate `VcdData` for Compare mode (share one `VcdData` + cursor with independent `rtl_link`/`gate_link`); show a full 32-bit bus value on a 1-bit slice pin (`instr[28]`, `op_a[0]`); keep `Focus::Waveform` in `focus_order()` or retain stale `area`/`track_area` when `main.height < 10`; couple VCD `250 ms` playback ticks to P&R/Flow or 16 ms camera frames; weaken `tests/tui_labels.rs:143` to `>= 40` (set exact `44`); expose `--vcd` on `flow`/`pnr`; use `tempfile` (use `CARGO_TARGET_TMPDIR`); NEVER run `rm -rf`
Done when:
  - `src/tui/waveform.rs` implements `VcdState` (one `VcdData`, `rtl_link` & `gate_link`, `active_is_gate`, shared cursor/zoom/play, `visible`, `overlay_visible`, `area`, `track_area`), `u128` `col_to_time`/`time_to_col` projection (zero-width/zero-span safe), auto-panning cursor into zoom window, and `render_waveform` (80-col-safe title prioritizing time & play state, 1-bit `▁`/`‾`/`╱`/`╲`/`▒`/`─` with `has_transition_in` narrow-pulse indicator, multi-bit `╡ <val> ╞`, cursor highlight).
  - `src/tui/view.rs` & `app.rs` compute dock height in `regions()` (`main.height >= 10` -> `6..=12`, else `0`), clear `area`/`track_area` and return `Focus::Waveform -> Focus::Canvas` on shrink, place `[VCD: <time>] ` immediately after the mode tag in `top_line()` so it stays visible on 80-col terminals with STA+RC, and show `W:Wave  ,;:Step` when `view_mode != Pnr`.
  - `src/tui/app.rs` & `input.rs` wire `ViewerOptions.vcd`, `App::set_vcd`, Compare dual-link relink & `e` export of focused/dock-active design, fixed layer order (`RC -> Clock -> Waveform -> Timing -> Cone`, preserving existing `6`/`7` when VCD absent), fast `reapply_vcd_only()` on time step touching only changed schematic pane(s), `2`/`3`/`4` (`PORTS`/`BUSES`/`WIRES`) immediate VCD resync, `W` toggle (non-repeating), `,`/`;` global step (repeating), `Focus::Waveform` keys (`h`/`l`/`H`/`L`/`j`/`k`/`+`/`=`/`-`/`f`/`Space`/`r`), panel `Down(Left)` mouse handling BEFORE canvas drag, and `sync_waveform_selection()` hook.
  - `src/tui/pnr_session.rs` & `mod.rs` track independent deadlines & `restarted()` state for P&R/Flow vs VCD `250 ms` playback (waking on earliest due timer, advancing due side(s) without short-circuiting, keeping `needs_tick`/`tick_interval`/`tick` backward-compatible).
  - `src/tui/inspector.rs` resolves pin live values via child dumped pin > full escaped net (`u_rf/regs[0][0]`) > direct net > `BitRange`-aware constant 1-bit slice (`instr[28]`, `op_a[0]`), and adds VCD time to `InspectorKey` (excluded from `same_item`) so stepping/playback preserves Inspector scroll.
  - `src/tui/modals.rs` inserts 3 VCD rows after `j k PgUp PgDn` and before `"/ on a layout"` (exact 45 rows, width 66); `tests/tui_labels.rs:143` asserts exact `44`; any remaining full `ViewerOptions` literal in `tests/asic_learning_lab.rs` is aligned.
  - `src/main.rs` wires `--vcd` on `ViewArgs`, `LayoutArgs` (rejected before load without `--rtl`), and `Command::Export` (with raw-tick `--vcd-time <u64>`, refusing layout/pnr/`.def`/`--vcd-time`-without-`--vcd` and VCD parse errors before creating/truncating output).
  - `tests/tui_waveform.rs` + internal `src/tui/app.rs` test verify docked layout (`W` toggle, `main.height` 9/10/22/48 shrink & focus recovery), 1-bit/bus/narrow-pulse rendering, Compare dual-link isolation & `e` export, `2`/`3`/`4` resync, mouse row/track clicks (no canvas drag), independent P&R vs VCD tick intervals & `Space` resume after P&R, Inspector bit-slice values & scroll preservation during stepping, 80-col `[VCD: ...]` visibility with STA+RC, and stationary-camera Layout Split VCD step leaving physical `right.scene_gen` and `layout.last_query` unchanged.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked` pass.
Objections: one section in the report, with file:line evidence
```

### Brief Wave L2.2 — Orchestrator (`main`, Wave L2.1 전 트랙 병합 후)
```text
Goal: Merge Tracks L2-A, L2-B, and L2-C onto `main`, add end-to-end tests in `tests/vcd_e2e.rs` and CLI validation cases in `tests/cli_validation.rs`, update `README.md`, and pass the full verification gate.
Size: core about 20 product code lines (merge alignment only; tests and README.md excluded); stop and report if new/rewritten product code reaches 60 lines
Don't: weaken or skip any existing test; add Cargo dependencies; use `tempfile` (use `CARGO_TARGET_TMPDIR`); NEVER run `rm -rf`
Done when:
  - `tests/vcd_e2e.rs` verifies:
    (a) `fixtures/verilog/02_alu_hier.v` + `fixtures/synopsys/alu_sim.vcd` across all 8 cycles: `#0` X -> `#10` preload `0x0`/`zero_flag=1` -> ADD/XOR transitions -> `#70` `\u_rf/regs[0][0]` `0->1` -> `#130` `XOR` `zero_flag=1` -> `#150` `ADD` `result_out=0x2A`, drilling into `u_alu` re-links `op`/`a`/`b`/`y`/`zero`, Inspector Port/Net/Instance live values & scroll preservation across steps, and `export_svg` at `#0` vs `#130` vs `#150`.
    (b) `fixtures/synopsys/alu_syn.vg` + `mini_stdcell.lib` + `alu_sim.vcd`: verifies top port/net & escaped net (`\u_rf/regs[0][0]`, `\u_rf/regs[1][0]`) name mapping and single-bit slice pin values (`instr[28]`, `op_a[0]`) without claiming identical 32-bit ALU arithmetic on the 1-bit gate fixture.
    (c) Compare Split (`02_alu_hier.v` + `--compare alu_syn.vg` + `mini_stdcell.lib` + `alu_sim.vcd`): verifies independent `rtl_link`/`gate_link` (no `Port(0,0)` cross-contamination), simultaneous step updates on both panes, dock row switching, and `e` SVG export of each active design.
    (d) Layout Split (`alu_icc2.def` + `--rtl alu_syn.vg` + `mini_stdcell.lib` + `alu_sim.vcd` + STA/SPEF/DRC): asserts **Left (schematic)** has `RC`/`Clock` < (active `Cone`) < `Waveform` < `Timing` and NO `DRC_MARKERS`, while **Right (physical)** has `RC`/`Clock`/`Timing` < `DRC_MARKERS` and NO `WAVEFORM`, plus active-pane `e` export.
  - `tests/cli_validation.rs` verifies `--vcd` help placement (present on default/`schematic`/`layout`/`export`, absent on `pnr`/`flow`), `--vcd-time` placement (`export` only), refusals before touching outputs (layout without `--rtl`, layout file directly, `--mode pnr -o <tmp>.def` using a real `.def` path preserving existing bytes, `--vcd-time` without `--vcd`, malformed VCD), and real `sililand export fixtures/verilog/02_alu_hier.v --vcd fixtures/synopsys/alu_sim.vcd --vcd-time 130 -o <tmp>.svg` (using repo `ALU` path constant) emitting `<g id="layer-waveform">`.
  - `README.md` documents VCD waveform & live schematic overlay features, CLI examples (including raw-tick `--vcd-time`), new keybindings (matching `modals.rs::HELP` 45 rows), and Architecture diagram update.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, and `cargo bench --no-run` all pass.
Objections: one section in the report, with file:line evidence
```

---

## 5. 기존 테스트 전수 대조표 (Zero Regression Verification Matrix)

| 테스트 파일 · 위치 | 검증 내용 | L2 보존 근거 |
|---|---|---|
| `tests/phys_hier_perf.rs:35-45, 1085-1150` | `size_of::<SceneItem>() <= 64 B`, `size_of::<Primitive>() <= 48 B`, 104k GDS 성능 | `SceneItem`·`Primitive` 무변경; VCD 미로드 시 오버헤드 0건. 물리 조회 생략 자체는 L2-C의 `src/tui/app.rs` 내부 테스트에서 `right.scene_gen`과 `layout.last_query` 불변으로 직접 입증 |
| `tests/asic_learning_lab.rs:341-346, 351-398` | `ViewerOptions` 생성, 오른쪽 물리 장면의 RC·STA·DRC 공존 및 `DRC_MARKERS` 최상위 `z_order` | `ViewerOptions` 리터럴 정합; VCD `WAVEFORM`은 왼쪽 회로도에만 적용되어 오른쪽 물리 장면의 레이어·순서·DRC 점프를 건드리지 않음 |
| `tests/sta_overlay.rs:619-702`, `tests/tui_sta.rs:287-293, 481-514`, `tests/tui_spef_rc.rs:258-314` | `LayerId::is_overlay()` 분류, 오버레이 제거/적용, VCD 미로드 시 `6`/`7` 레이어 순서 | `LayerId::WAVEFORM = LayerId(20)`이 `is_overlay() == true`로 `max_base_z()`에서 제외되며, VCD 미로드 시 `Waveform` 레이어가 추가되지 않아 기존 `6`/`7` 인덱스와 STA/SPEF 동작 100% 동일 |
| `tests/tui_integration.rs:630-688`, `src/tui/app.rs:1948-1974` | 기본 캔버스 `Rect` 크기, `Tab`/`BackTab` 포커스 순환, 24행 Help 스크롤 | VCD 미로드·`main.height < 10` 시 `waveform = Rect::default()`, `focus_order()` 무변경; 24행 Help 첫/마지막 페이지 계약 유지 |
| `tests/tui_labels.rs:128-162`, `tests/synopsys_tui.rs:469-493`, `tests/tui_sta.rs:544-597`, `tests/tui_spef_rc.rs:317-344, 504-532`, `tests/tui_drc.rs:474-502`, `tests/tui_smooth_camera.rs:387-389` | `HELP` 상대 순서(`m < B/F < P`, `P+1..3`, `x+1=w`, `w+1..2`, `( / ) < D < e`, `D+1=T`, `T+1=e`, `e < Search`), 24행 `End` 시 `P(27)`와 `Search(44)` 공존, 50행 전행 표시, VCD 미로드 80열 범례 접두사 | VCD 3행을 `j k PgUp PgDn`(40) 뒤·`Search`(44) 앞에 삽입해 모든 상대 위치 보존 + 총 45행(`<= 48`) 유지, `tests/tui_labels.rs:143`은 `41 → 44`로 정확 갱신(약화 금지); VCD 미로드 시 상단/하단 배지 0자 |
| `tests/pnr_integration.rs:313-371`, `tests/flow_runner.rs:1237-1239`, `src/tui/mod.rs:691-708` | `needs_tick()`, `tick_interval()` (`33`/`60`/`30`/`250 ms`), `restarted()` 판별 | VCD 미로드·정지 시 `needs_tick()`·`tick_interval()`·`tick()` 결과 100% 동일; 이벤트 루프는 P&R/Flow와 VCD의 경과 시각·`restarted()`를 독립 추적 |
| `tests/cli_validation.rs:49-84, 94-239, 488-515, 662-685, 830-855` | 서브커맨드별 `--help` 플래그 배치, 선행 거부, 출력 파일 보존 | `--vcd`는 `flow`/`pnr` 미노출, `--vcd-time`은 `export` 전용, `layout`의 `--rtl` 누락·`export`의 레이아웃/`pnr`(`.def` 포함)/파싱 실패가 출력 열기 전에 거부되며 `ALU` 상수 경로로 실제 export 검증 |
| `tests/synopsys_netlist.rs:261-288` | `alu_syn.vg` 파싱 후 이스케이프 넷 이름 `"u_rf/regs[0][0]"`·`"u_rf/regs[1][0]"` | `src/vcd/link.rs`가 VCD `\u_rf/regs[0][0]`의 선행 `\`만 제거하고 `[0][0]`을 보존해 `"u_rf/regs[0][0]"`과 정확 매칭 |
