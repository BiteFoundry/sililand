# `sililand` Phase S1 구현 계획서 (v2.0)

본 문서는 **Phase S1: Liberty (`.lib`) 표준셀 라이브러리 파서 & Synopsys DC/FC 게이트-레벨 넷리스트 시각화 (학습 중심)** 병렬 실행 계획서다.  
제품 방향은 **시각화 기반 ASIC/EDA 학습 도구**("내 Verilog 코드가 실제 어떤 표준셀 게이트로 합성됐는지 눈으로 이해하기")이며, 후속 S2~S4(SDC/Timing·SPEF·OASIS/DRC)가 바로 올라탈 수 있는 공용 IR·TUI(`ViewerOptions`)·학습 픽스처(`alu_top`) 계약을 0 의존성으로 고정한다.

- **기준 커밋**: `main` (`28e1c5d`, Rust Edition 2024, `[lints.rust] unsafe_code = "forbid"`)
- **신규 외부 의존성**: **0개** (`Cargo.toml` 의존성 불변)
- **판본 상태**: **v2.0** (`docs/REVIEW_S1.md` 12건 + S1~S4 공용 `ViewerOptions` 계약 전량 반영)

---

## 1. S1 목표 / 규모 예산 / 완료 조건 (Done when)

- **목표 (Goal)**:
  1. **Zero-dep 스트리밍 Liberty 파서 (`src/liberty.rs`)**: `BufRead` 청크 스캔(`fill_buf`/`consume`)으로 `cell`·`area`·`pin`(`direction`/`clock`/`function`/`capacitance`)·`bus`·`pg_pin`·`ff`/`latch`·`capacitive_load_unit`을 추출하고, 거대 NLDM/CCS `{ ... }` LUT 블록을 중괄호 카운팅으로 건너뛰어 O(셀+핀) 메모리로 스트리밍 파싱한다. 불리언 `function` 진리표(≤6입력 `u64` 비트마스크)와 `ff`/`latch` 유무로 파운드리 명명 규칙에 무관하게 `GateKind`를 분류한다.
  2. **IR 확장 & Synopsys DC/FC 게이트-레벨 Verilog 지원 (`src/ir.rs`, `src/verilog.rs`, `src/phys/flow.rs`)**: `Design.cell_lib: Option<Arc<CellLibrary>>`와 `NetKind`(`Wire`/`Supply0`/`Supply1`/`Tri`)를 도입해 미정의 표준셀을 정확한 `PortDir`과 `ModuleKind::PrimitiveGate(GateKind)`로 승격한다. DC/FC 넷리스트 특유의 `\escaped ` 식별자 정규화, `supply0`/`supply1`/`tri` 선언·포트 상속, 상수 타이오프(`1'b0`/`1'b1`), `.vg` 수집 및 Flow 분류를 처리하고, S2~S4 공용 학습 픽스처(`fixtures/synopsys/mini_stdcell.lib`, `fixtures/synopsys/alu_syn.vg`)를 고정한다.
  3. **가독성 중심 스키매틱·Mini P&R PG/타이오프 처리 (`src/schematic/mod.rs`, `src/pnr/netlist.rs`)**: `layout_module_with_pg(design, id, show_pg)`로 Liberty `pg_pin`을 기본 숨김(`show_pg = false`)하고 `show_pg = true`일 때는 PG 넷을 유지해 전원 배선을 그린다. 일반 신호 입력이 비포트 `supply0`/`supply1`이나 상수(`1'b0`/`1'b1`)에 묶인 경우에는 양 모드 모두 좌측 인라인 타이오프로 표시하고, Mini P&R 넷리스트에서는 PG 핀과 비포트 공급 넷(`assign` 경로 포함)을 셀 폭 계산 전에 제외한다.
  4. **학습용 TUI 인스펙터·`P` 토글·`ViewerOptions` & 충돌 없는 CLI (`src/tui/*`, `src/main.rs`)**: 기존 공개 `tui::{run, run_layout, run_flow, run_pnr}` 시그니처를 100% 보존하면서 `ViewerOptions { pub show_pg: bool }` + `*_with_options` 진입점을 도입한다. Inspector에 셀 `Function`·`Area`·`Seq`·`Cell Area`·`NetKind`·`Load Cap`·핀 `[CLK]`/`[PG]`/`Cap` 배지를 표시하고, `P` 키로 스키매틱 PG 표시를 토글하며, `--lib <FILE>`(반복 가능)과 `--show-pg`를 clap 충돌 없이 전 진입점에 배선하고 비적용 조합을 I/O 전에 거부한다.

- **규모 예산 (Size)** *(테스트·픽스처 `.lib`/`.vg`·문서 제외, 새로 쓰거나 재작성한 제품 코드 기준 — 트랙별 개별 중단선, 삭제분 상계·통합 풀링 금지)*:

| 단계 / 트랙 | Core 추정 (`N`) | 3× 중단선 (`3 × N`) | 산정 기준 |
|---|---:|---:|---|
| **S1.0** (공용 IR·`ViewerOptions`·스텁 고정) | ~135줄 | 405줄 | `NetKind`·`SeqKind`·`CellPinMeta`(`is_pg`)·`CellMeta`·`CellLibrary`(`Eq`)·`Design` 확장 + `ViewerOptions`/`*_with_options` + 스텁 + 리터럴/`yosys.rs` 문구 갱신 |
| **Track S1-A** (`src/liberty.rs`) | ~300줄 | 900줄 | `BufRead` 단일 토크나이저·주석/인용/줄연속/고속 중괄호 스키퍼 + `cell`/`pin`/`bus`/`pg_pin`/`ff`/`latch`/`capacitive_load_unit` 추출 + `u64` 비트마스크 `classify_gate_kind` |
| **Track S1-B** (`src/verilog.rs`, `src/phys/flow.rs` + 픽스처) | ~95줄 | 285줄 | 전 식별자 위치 `\escaped ` 정규화 + `NetDeclaration`/`PortDeclaration`/`AnsiPortDeclaration` `NetKind` 상속 + `parse_verilog_with_lib`/`link_instances` + `.vg`(`verilog.rs`·`flow.rs`) |
| **Track S1-C** (`src/schematic/mod.rs`, `src/pnr/netlist.rs`) | ~65줄 | 195줄 | `layout_module_with_pg` PG vs 타이오프 우선순위 + 기존 `starts` 재사용 + 상수/공급 좌측 타이오프 + `pnr/netlist.rs` PG 및 `add_cell` 공급 넷 사전 필터 |
| **Track S1-D** (`src/tui/*`) | ~115줄 | 345줄 | `LoadConfig::load` Liberty/Yosys 연결 + `ViewerOptions` 적용 + `App::show_pg`/`set_show_pg`/`toggle_pg`/`rebuild_schematic` + `input.rs` `P` + `inspector.rs` + `modals.rs`/`view.rs` |
| **Wave S1.2** (CLI 통합 · E2E · 문서) | ~55줄 | 165줄 | `main.rs` `RtlArgs`(`given` 4→6)/`ViewArgs`/`Export`/`verilog_options`(3→4)/`pnr` 물리 거부 + `ViewerOptions` 배선 + `FlowArgs` 도움말 *(테스트·README 제외)* |

- **완료 조건 (Done when)**:
  1. `src/liberty.rs`가 작은 버퍼 경계(`BufReader::with_capacity(8..=32)`)에서 주석(`/* */`/`//`), 이스케이프 따옴표(`\"`/`\\`), 줄 연속(`\`), 중첩 NLDM `{ ... }` 블록이 갈라져도 뒤따르는 셀과 1-based 오류 줄 번호를 정확히 유지하며, 메모리 내 테스트로 `INV`/`BUF`/`AND`/`NAND`(드모르간 포함)/`OR`/`NOR`/`XOR`(SOP 포함)/`XNOR`/`MUX2`/`MUX2I`/`MUX4`/`HA`/`FA`/`AOI21`/`DFF`/`LATCH`/`TIEH`/`TIEL` 및 다중 파일 병합을 검증한다. (실측 처리 속도는 release 빌드에서 입력 바이트·시간·매체를 측정한 뒤 기록하며 CI 시간 제한은 두지 않는다.)
  2. `fixtures/synopsys/alu_syn.vg`를 `--lib fixtures/synopsys/mini_stdcell.lib`와 함께 로드하면 모든 표준셀이 `PrimitiveGate`와 정확한 `PortDir`을 갖고, `\u_alu/u_add/0 ` 등 이스케이프 이름이 원시 IR 문자열에서 `u_alu/u_add/0`으로 정규화되어 전체 이름 DEF 컴포넌트(`u_alu/u_add\/0`)와 `CrossProbeMap` 매칭되며, `supply0`/`supply1`/`tri`·`1'b0`/`1'b1`·`.vg`(`walk_dir` 및 `FlowInput::classify` 단일/폴더 재분류)가 통과한다.
  3. 스키매틱 기본 렌더링(`show_pg = false`)에서 Liberty `pg_pin`과 배선이 숨겨지고, `show_pg = true` 또는 TUI `P` 토글 시 ≥2셀에 연결된 `VDD`/`VSS` 핀과 배선(`DesignRef::Net`)이 나타나며 `FrameContext.scene_gen`이 갱신된다. 비포트 공급 넷에 묶인 일반 신호 입력(`SE=VSS`)과 상수 핀(`.A(1'b0)`)은 양 모드 모두 좌측 인라인 타이오프로 표시되고, `pnr::netlist::from_module`은 PG 핀과 `assign` 포함 비포트 공급 넷을 단자 폭 계산 전에 제외한다.
  4. TUI Inspector가 `conn_port`로 명명·위치 핀을 모두 해소해 `Area`, `Function`, `Seq`, `Cell Area`, `Kind`, `Load Cap`(알려진 입력 핀 용량 합), `[CLK]`/`[PG]`/`Cap` 배지를 표시하고 누락된 면적·용량은 0으로 출력하지 않고 생략한다. `P` 키는 `pane_view(false) == ViewMode::Schematic`일 때만 좌측 씬을 재구성하며 `modals.rs::HELP`(길이 33)는 기존 스크롤·도움말 테스트를 무변경 통과한다.
  5. 6개 CLI 진입점의 `--help`에서 `--lib`가 각 1회, `--show-pg`가 `pnr` 0회·나머지 5개 각 1회 등장하고, `sililand --lib mini.lib alu_syn.vg`가 정상 파싱되며, Section 2.1 #8 거부표의 비적용 조합이 `File::create` 2곳 및 Flow 실행 디렉터리 생성 전에 거부된다(`export --mode pnr --lib`와 `flow top.v --lib --show-pg`는 정상 허용).
  6. `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo bench --no-run`이 전부 통과한다.

---

## 2. S1 병렬 실행 구조 & 계약·충돌 선행 해소

### 2.1 전수 대조 및 확정 기술 계약

1. **IR `Default`/`Eq` 유지 & `CellLibrary`·핀 순서 계약 (`src/ir.rs`, S1.0 고정)**:
   - 현행 `Design`은 `#[derive(Debug, Clone, Default, PartialEq, Eq)]`, `Module`·`Net`·`Port`는 `#[derive(Debug, Clone, PartialEq, Eq)]`다.
   - `NetKind`는 `#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]`로 정의하고 `#[default] Wire` 외에 `Supply0`, `Supply1`, `Tri`를 둔다.
   - `CellPinMeta`(`name`, `dir: PortDir`, `is_pg: bool`, `is_clock: bool`, `function: Option<SmolStr>`, `capacitance_pf: Option<f64>`)와 `CellMeta`(`name`, `area: Option<f64>`, `gate_kind: GateKind`, `seq: Option<SeqKind>`, `pins: Vec<CellPinMeta>`)는 모든 필드를 비교하되 `Option<f64>`에 `.map(f64::to_bits)`를 적용하는 수동 `PartialEq` + `Eq`를 구현한다(`+0.0`/`-0.0` 비트 정밀 구분). `CellLibrary`는 `#[derive(Debug, PartialEq, Eq)]`를 파생한다(`Option<Arc<CellLibrary>>`는 `Arc` 복제·`None` 기본값으로 `Design: Clone + Default + PartialEq + Eq` 충족).
   - **핀 순서 규약**: `CellMeta.pins`는 **외부 신호 `pin`(선언 순서)을 앞에, `pg_pin`을 뒤에** 배치한다(`VDD, VSS, A, Y` 순서의 `.lib`에서도 위치 연결 `INV_X1 u(a, y)`가 신호 핀에 매칭되도록 보장). `direction : internal` 핀은 추가하지 않으며, `pg_pin`은 `is_pg = true`이고 방향 미지정 시 `PortDir::InOut`을 기본값으로 쓴다.
   - `Design::cell_meta(&self, id)`와 `Design::is_pg_pin(&self, child_id, port_name)`는 동일한 리프 모듈 조회 기준을 공유한다. `Design::apply_cell_library(&mut self, lib: Arc<CellLibrary>)`는 **미정의 리프 `ModuleKind::BlackBox` 셀만** `ModuleKind::PrimitiveGate(cell.gate_kind)`로 승격한다(`ModuleKind::UserModule` — `attributes.blackbox = "1"` 빈 모듈 포함 — 은 덮어쓰지 않음). 기존 리프의 포트 폭·추가 핀은 보존하고 이름 일치 포트의 `PortDir`만 갱신한다.
   - S1.0 리터럴 갱신 전수 목록: `Net` 4파일 7곳(`src/verilog.rs:521`, `src/yosys.rs:333`, `tests/schematic_layout.rs:34`, `benches/sililand_bench.rs:103,109,115,131`), `Design` 2파일 8곳(`tests/schematic_layout.rs:200,216,295,806,840,885,986`, `benches/sililand_bench.rs:197`), `LoadConfig` 1곳(`src/main.rs:175-181`, S1.0에서는 `lib: Vec::new()`, S1.2에서 `lib: self.lib.clone()`).

2. **공용 `ViewerOptions` & `LoadConfig` 6필드 호환 계약 (`src/tui/mod.rs`, S1~S4 정렬)**:
   - `LoadConfig`는 반복 단일 값 옵션 `#[arg(long, value_name = "FILE")] pub lib: Vec<PathBuf>`를 추가해 **6필드**로 확정한다(나머지 6곳 리터럴은 `..Default::default()`이므로 무변경 컴파일).
   - **기존 공개 함수 시그니처 100% 하위 호환**: `tui::run`, `tui::run_layout`, `tui::run_flow`, `tui::run_pnr` 및 `App::new*` / `*_with_surface`의 인자 목록은 변경하지 않는다.
   - 대신 `src/tui/mod.rs`에 **S1 전용 필드만 담은** 구조체와 `*_with_options` 진입점을 도입한다(S2~S4의 `sta`/`spef`/`drc` 선행 투기 필드 금지 — 후속 Phase에서 같은 `ViewerOptions`에 확장):
     ```rust
     #[derive(Debug, Default)]
     pub struct ViewerOptions {
         pub show_pg: bool,
     }
     ```
     - `pub fn run_with_options(design: Design, config: &LoadConfig, surface: SurfaceArg, watch: bool, opts: ViewerOptions) -> Result<()>`
     - `pub fn run_layout_with_options(phys: PhysicalLayout, rtl: Option<(Design, CrossProbeMap)>, surface: SurfaceArg, opts: ViewerOptions) -> Result<()>`
     - `pub fn run_flow_with_options(config: FlowConfig, rtl: Option<Design>, surface: SurfaceArg, opts: ViewerOptions) -> Result<()>`
     - 기존 `run` / `run_layout` / `run_flow`는 `ViewerOptions::default()`로 위임한다. 헤드리스 테스트용으로 `App::set_show_pg(&mut self, show: bool)`를 제공한다.

3. **스트리밍 Liberty 파서 & `u64` 비트마스크 분류기 (`src/liberty.rs`, Track S1-A)**:
   - 단일 `BufRead` 스캐너(`fill_buf`/`consume`)가 토큰 읽기와 미사용 그룹(`timing`/`internal_power`/`leakage_power`/`lu_table_template`/`power_lut_template`/`operating_conditions`/`receiver_capacitance*`/`ccsn_*` 등)의 중괄호 스킵에서 동일한 `"..."`(`\"`/`\\` 포함)·`/* ... */`·`// ...\n`·`\` 줄 연속·줄 번호 추적 규칙을 공유한다(`def_lef.rs`의 전체 문자열 렉서를 억지로 일반화하지 않음).
   - 파일마다 `capacitive_load_unit` 기본값을 `1.0 pF`로 초기화하고(`pf`/`ff`/`nf`), 다중 `--lib` 파일은 `load_lef`와 동일하게 순서대로 병합(후행 셀 우선)한다.
   - `pin (A, B) { ... }` 다중 인자와 `bus (D) { ... }`를 지원한다. `bus (D)` 안에 하위 `pin (D[0])` 등이 선언된 경우 하위 핀만 등록해 버스 그룹과 하위 핀이 이중 등록되지 않게 한다(하위 `pin`이 없으면 `D` 1개만 등록).
   - **`classify_gate_kind(&CellMeta) -> GateKind`**:
     1. `cell.seq.is_some()` → `GateKind::Dff`.
     2. 신호 출력 핀의 `function`을 재귀 하강 파서(`'` > `!` > `^` > `*`/`&`/공백-AND > `+`/`|`, `0`/`1`, `()`)로 파싱하며, **최대 6개 입력 변수에 `u64` 비트마스크 패턴을 부여해 식을 한 번 읽으며 즉시 평가**한다(별도 AST·64회 재파싱·순열표 불필요; 6변수 유효 마스크는 `u64::MAX`, `1u64 << 64` 시프트 금지; PG 핀 수는 세지 않음).
     3. 출력 2개(공통 변수 순서로 합=XOR 패리티, 캐리=2입력 AND 또는 3입력 다수결) → `GateKind::Add`(HA/FA).
     4. 단일 출력·1..=6입력: 1변수 직결(`a`)은 `Other`로 먼저 구분한 뒤 `Not`(`!a`), `And`, `Nand`, `Or`, `Nor`, `Xor`(SOP 포함), `Xnor`, `Mux`(선택선 후보 고정 시 각 분기가 데이터 입력 1개와 일치하는 MUX2/MUX2I/MUX4)를 판별. 7입력 이상·버퍼·AOI/OAI·타이셀(`0`/`1`)·미지원 수식은 `GateKind::Other`(원본 `function` 보존).

4. **`sv-parser` AST→IR 매핑 & `.vg` 전 경로 통일 (`src/verilog.rs`, `src/phys/flow.rs`, Track S1-B)**:
   - `NetDeclaration::NetType`(`nodes.0`)에서 `Supply0`/`Supply1`/`Tri*`(표시용 `Tri` 통합)를 추출하고, 비ANSI `PortDeclaration`(`inout tri \foo[0] `)과 ANSI `AnsiPortDeclaration`(`input tri a, b`)에서도 방향·폭과 함께 `NetKind`를 상속한다. 후속 별도 넷 선언이 기존 포트 넷을 찾으면 `kind`를 채운다.
   - `EscapedIdentifier` 선행 `\` 제거를 **모든 식별자 위치**(모듈·포트·선언·비ANSI 정렬·인스턴스·셀명·핀명·`nets_in` 조회 키)에 동일하게 적용한다. 복합 식(`PortConn.expr`·`AssignEdge`)은 `\`가 없을 때 추가 할당을 생략하고, `\`가 있을 때만 식별자 토큰 단위로 선행 `\`와 구두점 앞 종료 공백을 제거한다(S1은 Verilog 선행 `\`만 처리, DEF `Name` 포매터·`unescape_def`는 S3 담당).
   - `.A(1'b0)`/`.B(1'b1)`은 `sv-parser`가 `BinaryNumber`로 주며 `net_ids = []`, `expr = "1'b0"`/`"1'b1"`을 그대로 유지한다(가상 넷·상수 파서 불필요, 기존 `.en(1'b0)` 단언 보존).
   - `parse_verilog_with_lib`는 `link_instances`에서 기존 `UserModule`/내장 게이트 우선순위를 유지한 채 미정의 셀을 `CellLibrary`에서 찾아 `ModuleKind::PrimitiveGate(cell.gate_kind)`와 `cell.pins` 순서의 `Port`로 생성한다. 범위 내 위치 연결은 기존 슬롯(방향·폭 보존)을 쓰고, 초과 위치 연결·미정의 명명 핀만 `PortDir::InOut`으로 보강한다. `.*` 확장은 현행대로 `UserModule`에만 유지한다.
   - **`.vg` 전 경로 확장**: `src/verilog.rs::walk_dir`와 **`src/phys/flow.rs::FlowInput::classify`**(및 오류 문구 `src/phys/flow.rs:186,193,198`)를 같은 트랙(S1-B)에서 `"v" | "sv" | "vg"`로 확장해 `flow alu_syn.vg`와 혼합 `.v`/`.vg` 디렉터리 재분류(`FlowRun::start`) 회귀를 차단한다. `src/yosys.rs:592,648` 문구는 S1.0에서, `src/main.rs:107` 도움말은 S1.2에서 맞춘다.

5. **S2~S4 정렬용 `fixtures/synopsys/` 정규 `alu_top` 계약 (Track S1-B 고정)**:
   - 두 픽스처는 MIT-클린 자체 학습 파일이며 아래 이름·핀 철자를 고정한다(S2 타이밍/SDC/SDF·S3 SPEF/ICC2 DEF·S4 OASIS/DRC/Learning Lab과 1:1 정합):
     - **탑 인터페이스 (`alu_syn.vg`)**: 모듈 `alu_top`, 포트 `input clk`, `input [31:0] instr`, `output [31:0] result_out`, `output zero_flag`.
     - **핵심 신호**: `alu_op`(`alu_op[0]` 실제 핀 연결), `rs1`, `rs2`, `op_a`, `op_b`, `alu_result`(`alu_result[0]` 실제 핀 연결 및 `u_rf` 피드백 — `alu_res[0]` 사용 금지), `supply1 VDD; supply0 VSS;`(**2개 이상 셀에 `.VDD(VDD), .VSS(VSS)` 명시 연결**), `tri` 넷, `1'b0`/`1'b1` 상수 타이오프.
     - **평탄화 이스케이프 인스턴스**: `\u_dec/U0 `(→ IR `u_dec/U0`), `\u_rf/U_REG_0 `(→ IR `u_rf/U_REG_0`), `\u_alu/u_add/0 `(→ IR `u_alu/u_add/0` ↔ DEF `u_alu/u_add\/0`), `\u_alu/U_MUX_0 `(→ IR `u_alu/U_MUX_0`).
     - **`fixtures/synopsys/mini_stdcell.lib` 필수 표준셀 및 정규 핀명** *(각 셀에 `pg_pin (VDD)`·`pg_pin (VSS)`, `capacitive_load_unit`, 샘플 NLDM `timing`/`internal_power`, 주석·줄연속 포함)*:
       - `INV_X1(A, Y)`, `NAND2_X1(A, B, Y)`, `NOR2_X1(A, B, Y)`, `AND2_X1(A, B, Y)`, `OR2_X1(A, B, Y)`, `XOR2_X1(A, B, Y)`, `MUX2_X1(A, B, S, Y)`, `MUX4_X1(D0, D1, D2, D3, S0, S1, Y)`, `HA_X1(A, B, S, CO)`, `FA_X1(A, B, CI, S, CO)`, `AOI21_X1(A1, A2, B, Y)`, `DFFR_X1(CK, D, RN, Q)`, `DLATCH_X1(G, D, Q)` *(추가 학습 셀로 `BUF_X1(A, Y)`, `XNOR2_X1(A, B, Y)`, `OAI21_X1(A1, A2, B, Y)`, `TIEH_X1(Y)`, `TIEL_X1(Y)` 포함 가능)*.
     - **교차 탐색 검증 규칙**: `CrossProbeMap::plain`이 양쪽의 `\`를 모두 지우므로 매칭 성공만으로 IR 정규화를 판정하지 않고 **원시 IR 문자열(`u_alu/u_add/0`)을 직접 단언**하며, 전체 이름 물리 컴포넌트(`u_alu/u_add\/0`)로 `Instance` 매칭을 확인한다.

6. **스키매틱 PG vs 타이오프 우선순위 & P&R `assign` 필터 (`src/schematic/mod.rs`, `src/pnr/netlist.rs`, Track S1-C)**:
   - **연결 해소 우선순위 (`layout_module_with_pg`)**:
     1. 명명·위치 연결을 실제 자식 `Port`로 먼저 해소한다.
     2. **Liberty PG 핀**(`design.is_pg_pin(inst.module_id, port_name)`): `!show_pg`이면 생략, `show_pg`이면 **넷을 그대로 유지**해 `VDD`/`VSS` 배선이 실제로 그려지게 한다(`--lib` 없이 핀 이름으로 PG 추측 금지).
     3. **일반 신호 핀**: 비포트 `Supply0`/`Supply1` 넷에만 묶였으면 `show_pg`와 무관하게 양 모드 모두 `nets`를 비우고 좌측(`Some(true)`) 인라인 라벨(`SE=VSS`)로 표시한다. 상수 핀(`nets.is_empty() && !conn.expr.is_empty()`, 예 `.A(1'b0)`)도 `--lib` 유무와 무관하게 좌측(`Some(true)`)에 둔다. 빈 연결(`.A()`), 포트 넷(`net.is_port`), 신호가 섞인 연결은 보존한다.
     4. **기존 비-Liberty 출력 불변 원칙의 명시적 예외**: 위 상수·비포트 공급 핀 좌측 배치 변경만 예외로 허용한다(기존 10개 픽스처 장면 해시는 불변). DFF 피드백은 기존 SCC 순서 계산만 끊고 배선은 유지한다.
   - **인덱스 정합**: 별도 `pin_counts` 벡터를 추가하지 않고 수집 루프에서 기존 `starts` 벡터에 인스턴스마다 `pins.len()`을 기록(`starts = [0, ...]`)해 `side_unknown_pins`와 노드 생성 루프가 동일한 `starts[i]..starts[i + 1]` 슬라이스를 읽게 한다.
   - **Mini P&R (`src/pnr/netlist.rs`)**: 인스턴스 루프의 `ends` 삽입 전 `design.is_pg_pin`으로 PG 핀을 제외하고, **인스턴스와 `assign`이 함께 지나는 `add_cell` 내부의 단자·폭(`fit_width`)·핀 오프셋 계산 전**에 비포트 `Supply0`/`Supply1` 넷을 필터링한다(`original_net`과 I/O 포트 넷은 유지).

7. **TUI `LoadConfig::load`·`P` 토글·Inspector (`src/tui/*`, Track S1-D)**:
   - **`LoadConfig::load`**: `!self.lib.is_empty()`이면 `liberty::load_liberty(&self.lib)`를 로드해 Verilog 직접 파싱은 `parse_verilog_with_lib`로 넘기고, **단일 Yosys JSON(`src/tui/mod.rs:71-78`)과 `--yosys`(`:85-89`) 두 분기 모두** `design.apply_cell_library(lib)`를 적용한다(Verilog 직접 파싱 결과에는 이중 적용 금지; `--lib`는 Yosys 합성 명령 `hierarchy; prep -run coarse`를 바꾸지 않음).
   - **`ViewerOptions` 연결**: `run_with_options`/`run_layout_with_options`/`run_flow_with_options`는 `opts.show_pg`가 `true`일 때 `app.set_show_pg(true)`를 호출한다.
   - **`P` 키 & 스키매틱 전용 재구성**: `KeyCode::Char('P') if self.design.is_some()`(비반복)은 `self.show_pg`를 반전하고 **`self.pane_view(false) == ViewMode::Schematic`일 때만** 좌측 씬을 재구성한다(`Pnr`·`Layout` 단독 뷰에서는 덮어쓰지 않고 다음 스키매틱 진입 시 반영). `show_module`의 레이어 가시성 복원 + `put_scene(false, scene)` 부분만 `rebuild_schematic(&mut self)` 헬퍼로 분리해 토글·계층 이동·리로드가 공용으로 쓰며 카메라·Split 우측 팬은 보존한다.
   - **`scene_gen` 관찰**: `PaneState.scene_gen`은 `pub(super)`를 유지하고, 통합 테스트(`tests/synopsys_tui.rs`)는 `App::with_surface`에 `Spy` `RenderSurface`를 주입해 `FrameContext.scene_gen` 전후를 비교하거나 `app.rs` 내부 단위 테스트로 확인한다.
   - **Inspector & `HELP`**: `inspector.rs`는 기존 `conn_port`를 재사용해 위치 핀의 `[CLK]`/`[PG]`/`Cap`(`< 0.1 pF`→`fF`, 이상→`pF`)도 표시하며, `Load Cap`은 알려진 입력 핀 용량만 합산하고(S3 SPEF 추출 `Cap`과 별개), 누락된 `Area`/`Cell Area`/`Cap`/`Load Cap`은 0으로 출력하지 않고 생략한다. `[PG]` 배지는 정적 메타데이터이므로 `InspectorKey`는 변경하지 않는다. `modals.rs::HELP` 배열 길이를 `32 → 33`으로 늘리고 `"m"` 다음(27번째, `"Search its cells and nets"` 이전)에 `("P", "Schematic: toggle PG pins")`를 삽입한다.

8. **CLI 플래그 배치 & 사전 거부표 (`src/main.rs`, Wave S1.2)**:
   - **`--lib <FILE>`**: 반복 단일 값 옵션(`#[arg(long, value_name = "FILE")]`, `num_args = 1..` 금지)으로 `LoadConfig`와 `RtlArgs`에 배치한다(하위 명령 옵션은 하위 명령 뒤에 작성; 기본 명령 `sililand --lib mini.lib alu_syn.vg`는 위치 인자를 삼키지 않음).
   - **`--show-pg`**: `ViewArgs`(기본/`schematic`), `RtlArgs`(`layout`/`flow`), `Command::Export`에 배치(`PnrArgs` 미등록).
   - **거부표 (I/O·`File::create` 2곳(`:339`, `:361`)·Flow `run_dir` 생성 전 선행 검증)**:

| 호출 조합 | `--lib` | `--show-pg` |
|---|---|---|
| 기본 / `schematic` / `export --mode schematic`의 RTL·JSON 회로도 | 허용 | 허용 |
| `pnr` (RTL·JSON 입력) | 허용 (방향·PG 필터) | 옵션 미등록 |
| `pnr` (단독 GDS/DEF 등 물리 입력) | `load_design` 전 거부 | 옵션 미등록 |
| `export --mode pnr`의 RTL·JSON → SVG 또는 DEF | 허용 | `File::create` 전 거부 |
| 기본 / `schematic` / `export`의 단독 GDS/DEF, `layout` 단독(`--rtl` 없음) | 거부 | 거부 |
| `layout --rtl …`, `flow --rtl …`, 소스 표시 `flow top.v` | 표시 설계에 적용 | 회로도에 적용 |
| `flow chip.tcl`·`flow config.json` 단독 (`flow_setup` `(false, true)`) | 도구 시작·디렉터리 생성 전 거부 | 도구 시작·디렉터리 생성 전 거부 |

   - 구현 포인트: `RtlArgs::given` 배열 길이 `4 → 6`, `verilog_options` 배열 길이 `3 → 4`, `open_layout`에서 `rtl` 튜플 가리기 전·`open_flow`에서 `args` 이동 전에 `show_pg` bool 추출, `open`/`Export`의 물리 분기에서 `show_pg` 개별 결합, `Command::Pnr`에서 `layout_file(&args.load)` 물리 입력 사전 거부.

### 2.2 3단계 실행 흐름 & 파일 소유권 표 (Wave S1.1 중복 = ∅)

```text
[S1.0 인터페이스 & 스텁 고정 (main, Orchestrator — 선행 1커밋)]
  - src/ir.rs: NetKind(Default), SeqKind, CellPinMeta(is_pg), CellMeta(to_bits Eq), CellLibrary(Debug+Eq), Design.cell_lib + apply_cell_library(BlackBox 전용)
  - src/lib.rs + src/liberty.rs (pub 시그니처 스텁), src/verilog.rs (parse_verilog_with_lib 스텁 + NetKind)
  - src/schematic/mod.rs (layout_module_with_pg 스텁), src/tui/mod.rs (LoadConfig::lib + ViewerOptions + *_with_options 스텁)
  - src/yosys.rs (NetKind + .vg 문구), src/main.rs:175-181 (lib: Vec::new()), tests/schematic_layout.rs, benches/sililand_bench.rs 리터럴 갱신
  - 게이트(fmt/clippy/test/bench --no-run) 통과 후 Wave S1.1 4트랙 병렬 분기
        │
        ├──▶ [Wave S1.1 / Track S1-A] feat/s1-liberty       (src/liberty.rs, tests/liberty_parser.rs)
        ├──▶ [Wave S1.1 / Track S1-B] feat/s1-verilog       (src/verilog.rs, src/phys/flow.rs, fixtures/synopsys/*, tests/synopsys_netlist.rs)
        ├──▶ [Wave S1.1 / Track S1-C] feat/s1-schematic-pg  (src/schematic/mod.rs, src/pnr/netlist.rs, tests/synopsys_schematic.rs)
        └──▶ [Wave S1.1 / Track S1-D] feat/s1-tui-liberty   (src/tui/{mod,app,input,inspector,modals,view}.rs, tests/synopsys_tui.rs)
        │
        ▼ (4개 브랜치 main 순차 병합 + cargo test 통과)
[Wave S1.2 CLI 통합 · E2E · 문서화 (main, Orchestrator)]
  - src/main.rs (--lib/--show-pg 배선, 사전 거부표, ViewerOptions 호출, FlowArgs 도움말)
  - tests/cli_validation.rs (6명령 옵션 횟수·위치인자·거부표·SVG/DEF 왕복) + tests/synopsys_e2e.rs (실제 픽스처 4트랙 통합)
  - README.md 현행화 (--lib/--show-pg, P 키, Synopsys 학습 픽스처)
  - 최종 게이트: fmt + clippy(-D warnings) + test + bench(--no-run)
```

| 트랙 | 브랜치 | 배타적 쓰기 파일 (Wave S1.1 중복 = ∅) |
|---|---|---|
| **S1-A** | `feat/s1-liberty` | `src/liberty.rs`, `tests/liberty_parser.rs` |
| **S1-B** | `feat/s1-verilog` | `src/verilog.rs`, `src/phys/flow.rs`, `fixtures/synopsys/mini_stdcell.lib`, `fixtures/synopsys/alu_syn.vg`, `tests/synopsys_netlist.rs` |
| **S1-C** | `feat/s1-schematic-pg` | `src/schematic/mod.rs`, `src/pnr/netlist.rs`, `tests/synopsys_schematic.rs` |
| **S1-D** | `feat/s1-tui-liberty` | `src/tui/mod.rs`, `src/tui/app.rs`, `src/tui/input.rs`, `src/tui/inspector.rs`, `src/tui/modals.rs`, `src/tui/view.rs`, `tests/synopsys_tui.rs` |
| **Wave S1.2** | `main` (병합 후) | `src/main.rs`, `tests/cli_validation.rs`, `tests/synopsys_e2e.rs`, `README.md` |

### 2.3 병렬 워커 공통 규칙

- **파괴적 명령 금지**: **NEVER run `rm -rf`** (워크트리·임시 파일 정리에도 금지).
- **독립 검증**: Wave S1.1의 A·C·D는 형제 브랜치의 `fixtures/synopsys/*`에 의존하지 않고 메모리 문자열·합성 IR·합성 `CellLibrary`로 검증한다. 실제 두 픽스처를 함께 읽는 4트랙 통합 시험은 Wave S1.2에서 수행한다.
- **소유권·중단선 준수**: 자기 배타적 쓰기 파일 외 수정 금지, 트랙별 3× 중단선 도달 시 중단 후 보고, `unsafe` 금지, 기존 테스트 단언 완화 금지.

---

## 3. 가드·과설계 감사 반영 (Added Guards & Left Out)

### Added Guards

| Guard | What the user does, in ordinary use, that reaches it | User sees |
|---|---|---|
| Liberty 구문/미닫힘 오류 진단 (`src/liberty.rs`) | `--lib`에 잘못된 파일(`.lef`/`.v`)이나 손상·절단된 `.lib`를 넘김 | 최초 로드 시 파일 경로와 1-based 줄 번호 평문 오류 출력 후 종료(재로드 실패 시 기존 화면 유지) |
| 비적용 `--lib`/`--show-pg` 사전 거부 (`src/main.rs`) | 단독 GDS/DEF(`default`/`schematic`/`pnr`/`export`), `--rtl` 없는 `layout`, 설정·스크립트 단독 `flow chip.tcl`, `export --mode pnr --show-pg` 전달 | 파싱·`-o` 파일 생성/덮어쓰기·Flow 디렉터리 생성 전에 거부 안내 (`export --mode pnr --lib`과 `flow top.v --lib --show-pg`는 정상 실행) |
| 불리언 6변수 상한 및 `Other` 폴백 (`src/liberty.rs`) | 7입력 이상 매크로·복합 게이트·비표준 `function` 포함 `.lib` 로드 | 패닉·지수 폭발 없이 `GateKind::Other`로 표시하고 정확한 핀 방향·`area`·원본 `function` 유지 |
| `.lib` 미정의 추가 핀 `InOut` 보강 (`src/verilog.rs`) | 간략 `.lib`에 없는 웰/백바이어스 핀(예: `.VNW`)이 연결된 넷리스트 로드 | 연결 누락이나 패닉 없이 해당 핀만 `PortDir::InOut`으로 추가해 정상 표시 |
| 일반 신호 비포트 공급 타이오프 & P&R 사전 필터 (`src/schematic/mod.rs`, `src/pnr/netlist.rs`) | 신호 입력을 내부 `supply0`/`supply1`에 묶거나 `assign`에 공급 넷 사용 | 스키매틱은 좌측 인라인 타이오프(`SE=VSS`), PG 표시 시 PG 핀만 배선, P&R은 단자 폭 계산 전 제외 |

### Left Out, and the Result

- **NLDM/CCS 타이밍·전력 LUT 수치 파싱 및 STA**: `{ ... }` 스킵으로 O(셀+핀) 메모리를 유지하며, 셀 지연·임계 경로 시각화는 후속 Phase(S2/S3)에서 처리한다.
- **`--lib` 없는 상태의 PG 핀 이름 추측(`VDD`/`VSS` 휴리스틱 숨김)**: `--lib` 없이 열면 미정의 셀 핀이 그대로 보이며, `--lib`의 `pg_pin` 선언 기준으로만 숨긴다.
- **`--watch`의 외부 `.lib` 전용 워처 추가**: 기존 감시 디렉터리 안의 변경은 재로드 시 `LoadConfig::lib`로 반영되며, 외부 읽기 전용 PDK 디렉터리에는 별도 OS 워처를 추가하지 않는다.
- **Liberty `statetable`·`scaled_cell`·`wire_load`·`operating_conditions`·`define(...)` 디코딩**: 스킵되므로 `ff`/`latch` 없이 `statetable`만 가진 특수 순차셀은 `GateKind::Other`(핀 방향·면적은 유지)로 표시된다.
- **Yosys `attributes.blackbox = "1"` 빈 `UserModule` 승격 및 `.*` Liberty 확장**: 이름만으로 `UserModule`을 바꾸지 않으며, `.*`는 기존 `UserModule` 전용 규칙을 유지한다.
- **RTL↔게이트 비교 분할 뷰 및 Fanin/Fanout 콘 추적**: S1 범위 밖이며 후속 작업으로 넘긴다.

---

## 4. 트랙별 워커 Brief

### Brief S1.0 — Orchestrator (`main`, Wave S1.1 분기 전 선행 1커밋)
```text
Goal: Lock Phase S1 shared IR types (`NetKind`, `SeqKind`, `CellPinMeta`, `CellMeta`, `CellLibrary`, `Design.cell_lib`, `Design::apply_cell_library`), `ViewerOptions` + `*_with_options` backward-compatible TUI entry points, and compile-clean stubs across `liberty`, `verilog`, `schematic`, `tui`, `yosys`, and `main` so Wave S1.1 tracks S1-A..S1-D run in parallel with zero file overlap.
Size: core about 135 lines; stop and report if new/rewritten product code reaches 405 lines
Don't: implement the Liberty parser, Verilog unescaping, schematic PG filtering, or Inspector UI here; break `Design: Default + Eq` or change existing `Module`/`Port`/`App::new*`/`tui::{run,run_layout,run_flow,run_pnr}` signatures; add speculative S2-S4 fields to `ViewerOptions`; NEVER run `rm -rf`
Done when:
  - `src/ir.rs` defines `NetKind` (`#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]`, `#[default] Wire`), `SeqKind`, `CellPinMeta` (with explicit `pub is_pg: bool`), `CellMeta` (manual `PartialEq`+`Eq` comparing all fields with `.map(f64::to_bits)` on `Option<f64>`), `CellLibrary` (`#[derive(Debug, PartialEq, Eq)]`, pins ordered signal pins first in declaration order then `pg_pin`s), `Net.kind`, `Design.cell_lib: Option<Arc<CellLibrary>>`, `Design::cell_meta`, `Design::is_pg_pin` (unified leaf lookup), and `Design::apply_cell_library` (strictly undefined `ModuleKind::BlackBox` leaves only; never overwrite `UserModule`; preserve existing ranges/extra pins).
  - `src/lib.rs` exports `pub mod liberty;`; `src/liberty.rs` stubs `load_liberty`, `parse_liberty_str`, `parse_liberty_reader`, `classify_gate_kind`; `src/verilog.rs` stubs `parse_verilog_with_lib`; `src/schematic/mod.rs` stubs `layout_module_with_pg`.
  - `src/tui/mod.rs` adds `#[arg(long, value_name = "FILE")] pub lib: Vec<PathBuf>` to `LoadConfig` (6 fields total), adds `#[derive(Debug, Default)] pub struct ViewerOptions { pub show_pg: bool }` plus `run_with_options`/`run_layout_with_options`/`run_flow_with_options`, and keeps existing `run`/`run_layout`/`run_flow` signatures unchanged delegating with `ViewerOptions::default()`.
  - Existing literals are updated with defaults: `Net` 7 sites (`src/verilog.rs:521`, `src/yosys.rs:333`, `tests/schematic_layout.rs:34`, `benches/sililand_bench.rs:103,109,115,131`), `Design` 8 sites (`tests/schematic_layout.rs:200,216,295,806,840,885,986`, `benches/sililand_bench.rs:197`), `LoadConfig` 1 site (`src/main.rs:175-181` -> `lib: Vec::new()`); `src/yosys.rs:592,648` descriptions/messages mention `.vg`.
  - `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, and `cargo bench --no-run` all pass.
Objections: one section in the report, with file:line evidence
```

### Brief S1-A — Track S1-A (`feat/s1-liberty`, 스트리밍 Liberty 파서 & `u64` 분류기)
```text
Goal: Implement the zero-dependency streaming Liberty (`.lib`) parser and `u64` truth-table + sequential `GateKind` classifier in `src/liberty.rs`, with comprehensive in-memory tests in `tests/liberty_parser.rs`.
Size: core about 300 lines (excluding tests); stop and report if new/rewritten product code reaches 900 lines
Don't: allocate the whole `.lib` file in RAM when streaming; parse NLDM/CCS LUT numbers; classify gates by cell-name prefixes; read sibling `fixtures/synopsys/*`; add external crates or wall-clock CI timeouts; edit any file outside `src/liberty.rs` and `tests/liberty_parser.rs`; NEVER run `rm -rf`
Done when:
  - `parse_liberty_reader` streams `impl BufRead` via `fill_buf()`/`consume()` with one shared quote/comment/continuation/line-counter scanner for both normal tokens and brace-counting LUT skip (`timing`/`internal_power`/LUT/template groups). Handles `capacitive_load_unit` (reset to `1.0 pF` per file, normalized to pF), `cell`, `area`, `pin` (comma-separated names, skipping `direction : internal`), `bus` (expands sub-pins cleanly without duplicating the bus group), `pg_pin` (`is_pg = true`, default `PortDir::InOut`, placed after signal `pin`s in `CellMeta.pins`), and `ff`/`ff_bank`/`latch`/`latch_bank` (`clocked_on`/`next_state`/`enable`/`data_in`).
  - `load_liberty` merges multiple `.lib` files in order (later cell overrides earlier) with clear file-path + 1-based line-number errors on malformed or non-Liberty input.
  - `classify_gate_kind` maps `ff`/`latch` -> `Dff`, HA/FA 2-output pairs (shared var order) -> `Add`, and 1..=6-var boolean expressions (`'`, `!`, `^`, `*`, `&`, space-AND, `+`, `|`, `0`, `1`, `()`) directly onto `u64` truth-table bitmasks (no `1u64 << 64`, 1-var identity -> `Other`, PG pins not counted) -> `Not`/`And`/`Nand`/`Or`/`Nor`/`Xor`/`Xnor`/`Mux` (MUX2/MUX2I/MUX4), falling back to `Other` for buffers, AOI/OAI, tie cells, >6-input functions, or unrecognized syntax while preserving raw `function`.
  - `tests/liberty_parser.rs` uses in-memory strings to test all gate kinds (incl. SOP XOR, De Morgan NAND, MUX2/MUX2I/MUX4, HA/FA, DFF, Latch, AOI21, BUF, TIE), signal-before-PG pin ordering, `bus(D)` concrete port list without duplication, multi-file merge, error diagnostics, and tiny-buffer streaming (`BufReader::with_capacity(8..=32)` splitting comments, escaped quotes, `\` continuations, and nested LUTs with exact post-LUT cells and line numbers); `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` pass.
Objections: one section in the report, with file:line evidence
```

### Brief S1-B — Track S1-B (`feat/s1-verilog`, DC/FC Verilog 특이점 · `.vg` Flow · 정규 픽스처)
```text
Goal: Support Synopsys DC/FC gate-level Verilog netlists in `src/verilog.rs` (`\escaped ` identifiers across all sites, `NetKind` declaration/port inheritance, constant tie-offs, `.vg`, Liberty-aware `parse_verilog_with_lib`), enable `.vg` in `src/phys/flow.rs`, create the canonical S1-S4 learning fixture pair `fixtures/synopsys/{mini_stdcell.lib,alu_syn.vg}`, and test them in `tests/synopsys_netlist.rs`.
Size: core about 95 lines across `src/verilog.rs` and `src/phys/flow.rs` (excluding fixtures and tests); stop and report if new/rewritten product code reaches 285 lines
Don't: include proprietary foundry IP in `fixtures/synopsys/*`; add `.*` expansion for Liberty cells; modify `ParseOptions` or break existing `tests/verilog_fixtures.rs` assertions (incl. `.en(1'b0)`); touch `src/ir.rs`, `src/liberty.rs`, `src/schematic/*`, `src/tui/*`, or `src/main.rs`; NEVER run `rm -rf`
Done when:
  - `src/verilog.rs` extracts `NetKind` from `NetDeclaration::NetType` (`Supply0`/`Supply1`/`Tri*`->`Tri`) and inherits `NetKind` across `PortDeclaration` / `AnsiPortDeclaration` (updating existing nets on later declarations); unescapes `\escaped ` identifiers across module/port/net/non-ANSI/instance/cell/pin/`nets_in` sites and per-token in `PortConn.expr`/`AssignEdge` (skipping extra allocation when no `\` is present); preserves `.A(1'b0)` as `net_ids=[]`, `expr="1'b0"`; collects `.vg` in `walk_dir`.
  - `parse_verilog_with_lib` binds undefined cells found in `CellLibrary` inside `link_instances` (keeping `UserModule`/built-in gate priority) to `ModuleKind::PrimitiveGate(cell.gate_kind)` with `cell.pins` order and exact `PortDir` (positional connections preserve range/direction; only extra unrecognized/out-of-range pins append `PortDir::InOut`), and sets `design.cell_lib`.
  - `src/phys/flow.rs` accepts `.vg` in `FlowInput::classify` (direct file and directory expansion/re-classification) and updates error wording accordingly.
  - `fixtures/synopsys/mini_stdcell.lib` (MIT-clean, `capacitive_load_unit`, sample NLDM `timing`/`internal_power`, `pg_pin(VDD/VSS)`, comments/continuations) defines canonical cells and pins: `INV_X1(A,Y)`, `NAND2_X1(A,B,Y)`, `NOR2_X1(A,B,Y)`, `AND2_X1(A,B,Y)`, `OR2_X1(A,B,Y)`, `XOR2_X1(A,B,Y)`, `MUX2_X1(A,B,S,Y)`, `MUX4_X1(D0,D1,D2,D3,S0,S1,Y)`, `HA_X1(A,B,S,CO)`, `FA_X1(A,B,CI,S,CO)`, `AOI21_X1(A1,A2,B,Y)`, `DFFR_X1(CK,D,RN,Q)`, `DLATCH_X1(G,D,Q)` (plus optional `BUF_X1`/`XNOR2_X1`/`OAI21_X1`/`TIEH_X1`/`TIEL_X1`).
  - `fixtures/synopsys/alu_syn.vg` defines `alu_top` (`input clk`, `input [31:0] instr`, `output [31:0] result_out`, `output zero_flag`), signals `alu_op` (`alu_op[0]` connected), `rs1`, `rs2`, `op_a`, `op_b`, `alu_result` (`alu_result[0]` connected and fed back into `u_rf`), `supply1 VDD; supply0 VSS;` wired via `.VDD(VDD), .VSS(VSS)` on >=2 cells, a `tri` net, `1'b0`/`1'b1` tie-offs, and escaped instances `\u_dec/U0 `, `\u_rf/U_REG_0 `, `\u_alu/u_add/0 `, `\u_alu/U_MUX_0 ` using exact cell/pin names from `mini_stdcell.lib`.
  - `tests/synopsys_netlist.rs` verifies `alu_syn.vg` with/without a synthetic `CellLibrary`, raw unescaped IR strings (`u_alu/u_add/0`), full-name physical sample (`u_alu/u_add\/0`) `CrossProbeMap` matching, per-connection pin name & `PortDir`, `NetKind` inheritance, constant tie-offs, extra-pin `InOut` fallback, and `FlowInput::classify` on `.vg` file + mixed `.v`/`.vg` dir; `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` pass.
Objections: one section in the report, with file:line evidence
```

### Brief S1-C — Track S1-C (`feat/s1-schematic-pg`, 스키매틱·Mini P&R PG/타이오프 처리)
```text
Goal: Implement `schematic::layout_module_with_pg` (PG vs signal tie-off priority, `starts` slice alignment, constant/supply left-siding) and filter PG pins and non-port supply nets (including `assign` paths) out of `pnr::netlist::from_module`.
Size: core about 65 lines (excluding tests); stop and report if new/rewritten product code reaches 195 lines
Don't: change `layout_module(design, id)`'s signature or break existing 10 fixture scene hashes (only constant-only and non-port supply signal pins move left); guess PG pins by name without `CellLibrary`; read sibling `fixtures/synopsys/*`; touch `src/schematic/route.rs`, `src/ir.rs`, `src/verilog.rs`, `src/tui/*`, or `src/main.rs`; NEVER run `rm -rf`
Done when:
  - `layout_module_with_pg(design, module_id, show_pg)` resolves each connection to its child `Port` first:
    - If `design.is_pg_pin(inst.module_id, port_name)`: skip when `!show_pg`; KEEP `nets` intact when `show_pg` so PG wires route between >=2 cells.
    - Otherwise (regular signal pin): if connected exclusively to non-port `Supply0`/`Supply1` net(s), clear `nets` and render as left-sided (`Some(true)`) inline tie-off (`pin=expr`) in BOTH modes; if constant-only (`nets.is_empty() && !conn.expr.is_empty()`), side left (`Some(true)`) even without `.lib`; preserve `.A()`, port nets, and mixed nets.
  - Reuse `starts: Vec<usize>` populated with `pins.len()` per instance during collection, passing `&starts` into both `side_unknown_pins` and the node-building loop (`starts[i]..starts[i + 1]`).
  - `pnr::netlist::from_module` skips PG pins (`design.is_pg_pin`) before pushing to `ends`, and filters non-port `Supply0`/`Supply1` nets inside `add_cell` (covering both instances and `assign` statements) BEFORE computing terminal sides, `fit_width`, and `pin_offset`, preserving `original_net` and I/O port nets.
  - `tests/synopsys_schematic.rs` uses synthetic IR/`CellLibrary` to verify PG-hidden vs PG-shown pin & `DesignRef::Net` wire/label counts (>=2 cells wired to `VDD`/`VSS`), an instance with 0 kept pins followed by a signal cell, non-port supply signal tie-offs in both modes, `.A(1'b0)` left-siding without `.lib`, DFF feedback cut on Liberty `Dff`, and P&R exclusion of PG pins + `assign` supply nets; `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` pass.
Objections: one section in the report, with file:line evidence
```

### Brief S1-D — Track S1-D (`feat/s1-tui-liberty`, TUI 학습 Inspector · `ViewerOptions` · `P` 토글)
```text
Goal: Wire Liberty loading in `LoadConfig::load` (Verilog + both Yosys paths), connect `ViewerOptions::show_pg`, add `App::show_pg` with live schematic-only `P` toggle (`modals.rs::HELP` + `[PG]` badge), and enrich `src/tui/inspector.rs` with learning metadata.
Size: core about 115 lines (excluding tests); stop and report if new/rewritten product code reaches 345 lines
Don't: alter existing `App::new*` / `*_with_surface` or `tui::{run,run_layout,run_flow,run_pnr}` signatures; make `PaneState.scene_gen` `pub`; break `tests/tui_integration.rs` or `tests/phase2_integration.rs` Help assertions; read sibling `fixtures/synopsys/*`; touch `src/main.rs`, `src/ir.rs`, `src/liberty.rs`, `src/verilog.rs`, or `src/schematic/*`; NEVER run `rm -rf`
Done when:
  - `LoadConfig::load` loads `CellLibrary` via `liberty::load_liberty(&self.lib)` when `!self.lib.is_empty()`, passes it to `verilog::parse_verilog_with_lib` (no double apply), and calls `design.apply_cell_library(lib)` on BOTH direct Yosys JSON (`src/tui/mod.rs:71-78`) and `--yosys` (`:85-89`) paths; `run_with_options`/`run_layout_with_options`/`run_flow_with_options` call `app.set_show_pg(true)` when `opts.show_pg` is true.
  - `App` adds `pub show_pg: bool` (default `false`), `pub fn set_show_pg(&mut self, show: bool)`, extracted `rebuild_schematic(&mut self)` (layer-vis preserve + `put_scene(false, scene)` shared by `show_module`/`toggle_pg`), and `KeyCode::Char('P') if self.design.is_some()` (non-repeating) that toggles `show_pg`, rebuilds ONLY when `self.pane_view(false) == ViewMode::Schematic` (preserving camera and Split right pane), and updates status (`PG pins: shown/hidden`). `view.rs::top_line` displays `─ [PG]` only when `self.show_pg` is true.
  - `inspector.rs` reuses `conn_port` to resolve both named and positional pins for `[CLK]`/`[PG]`/`Cap` (`<0.1pF` in `fF`, else `pF`), shows `Area`/`Function`/`Seq` on standard cells, `Cell Area` on module view, and `Kind`/`Load Cap` (known input-pin caps only) on nets, omitting missing area/cap instead of printing `0`; `modals.rs::HELP` updates length `32 -> 33` and inserts `("P", "Schematic: toggle PG pins")` right after `"m"` (`Toggle minimap`) before `"Search its cells and nets"`.
  - `tests/synopsys_tui.rs` uses synthetic `CellLibrary`/`Design` to verify Inspector rendering (incl. missing-area omission and positional pin lookup), `P` toggle in Schematic vs non-Schematic views, `[PG]` badge, `FrameContext.scene_gen` bump observed via `App::with_surface` `Spy` surface (keeping `left.scene_gen` `pub(super)`), and `HELP` entry; `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` pass.
Objections: one section in the report, with file:line evidence
```

### Brief Wave S1.2 — Orchestrator (`main`, Wave S1.1 전 트랙 병합 후)
```text
Goal: Wire `--lib` and `--show-pg` across `src/main.rs` using `ViewerOptions` with zero clap collisions and pre-I/O rejections, add CLI & full 4-track real-fixture Synopsys E2E tests (`tests/cli_validation.rs`, `tests/synopsys_e2e.rs`), and refresh `README.md`.
Size: core about 55 lines in `src/main.rs` (excluding tests and README.md); stop and report if new/rewritten product code reaches 165 lines
Don't: use `num_args = 1..` on `--lib`; open `-o` (`File::create` at `:339` or `:361`) or create Flow run dirs before rejecting invalid `--lib`/`--show-pg` combinations; weaken any existing test; NEVER run `rm -rf`
Done when:
  - `ViewArgs` and `Command::Export` add `#[arg(long)] show_pg: bool`; `RtlArgs` adds repeatable `#[arg(long, value_name = "FILE")] lib: Vec<PathBuf>` and `#[arg(long)] show_pg: bool`, updating `RtlArgs::given` (4->6), `RtlArgs::load` (`lib: self.lib.clone()`), `verilog_options` (3->4), and `FlowArgs::inputs` help (`.vg`).
  - `open`, `open_layout` (extract `show_pg` before shadowing `rtl`), and `open_flow` (extract `show_pg` before moving `args`) pass `ViewerOptions { show_pg }` to `tui::{run_with_options, run_layout_with_options, run_flow_with_options}`; `Export` calls `schematic::layout_module_with_pg(&design, top, show_pg)`.
  - Pre-I/O rejections match Section 2.1 #8 exactly: allow `export --mode pnr --lib` (reject `--show-pg` before `File::create`), allow `flow top.v --lib --show-pg`, reject `--lib`/`--show-pg` on script/config-only `flow chip.tcl` (`flow_setup` `(false, true)`) and standalone physical inputs, and reject physical input in `pnr` before `load_design`.
  - `tests/cli_validation.rs` checks exact `--lib`/`--show-pg` occurrence counts in all 6 `--help` outputs, `--lib` before positional path, every refusal case leaving existing `-o` untouched, and `export` SVG (`--show-pg` on/off) + `--mode pnr --lib ... -o out.def` round-trip on `fixtures/synopsys/{alu_syn.vg,mini_stdcell.lib}`.
  - `tests/synopsys_e2e.rs` runs the full S1-A + S1-B + S1-C + S1-D pipeline on `fixtures/synopsys/{mini_stdcell.lib,alu_syn.vg}` (Liberty parse -> gate classification -> raw IR unescaping & CrossProbe -> PG-hidden vs PG-shown wire counts -> P&R -> headless TUI Inspector & `P` toggle).
  - `README.md` documents `--lib`, `--show-pg`, `P` key, and the Synopsys learning fixture workflow; `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, and `cargo bench --no-run` all pass.
Objections: one section in the report, with file:line evidence
```

---

## 5. v2.0 개정 이력 (`REVIEW_S1.md` 반영)

| 항목 | v1.0 문제 | v2.0 반영 내용 |
|---|---|---|
| **Cross-Phase `ViewerOptions` (#4)** | `tui::{run,run_layout,run_flow}`에 `show_pg` 인자 추가로 공개 API 파괴 및 S2~S4 `run_with_*` 난립 우려 | `LoadConfig` 6필드(`src/main.rs:175-181` 갱신 명시) + 기존 `run*` 100% 보존, `ViewerOptions { pub show_pg: bool }` + `*_with_options` 신설 |
| **CLI 거부표 정비 (#1)** | `export --mode pnr --lib`·`flow top.v --lib` 과잉 거부, `pnr` 물리 입력 누락 | 허용/거부표 통일, `RtlArgs::given`(4→6)·`verilog_options`(3→4)·`pnr` 입구 거부·`File::create` 2곳 및 `run_dir` 선행 검증 명시 |
| **`.vg` Flow 일관성 (#2)** | `walk_dir`만 고쳐 `flow alu_syn.vg`·혼합 폴더 회귀 | `src/phys/flow.rs`를 S1-B 소유권에 추가, `src/yosys.rs`(S1.0)·`src/main.rs`(S1.2) 문구 동기화 |
| **PG vs 타이오프 우선순위 (#3)** | 비포트 공급 넷 일괄 제거로 `P` 토글 시 `VDD`/`VSS` 배선 소실, `pin_counts` 중복 | 자식 `Port` 선해소 → Liberty PG는 `show_pg` 시 넷 유지, 일반 신호 공급 타이오프는 양 모드 좌측 인라인, 기존 `starts` 재사용 |
| **`alu_top` 정규 이름 고정 (#5)** | `alu_res[0]` 오타 및 S2~S4 셀/인스턴스/핀 불일치 위험 | `alu_top` 포트·`alu_result[0]`·이스케이프 인스턴스 4종·`mini_stdcell.lib` 13종+ 정규 핀명 및 원시 IR 단언 고정 |
| **핀 순서·위치 연결 계약 (#6)** | `CellMeta.pins` 내 PG 위치 및 `bus(D)` 중복 모호 | 신호 `pin` 선행·`pg_pin`(`is_pg: bool`, 기본 `InOut`) 후행, `direction: internal` 제외, `bus` 비중복, `.*` 미확장 고정 |
| **Yosys 승격 범위 (#7)** | `UserModule` 덮어쓰기 및 JSON/Verilog 경로 누락·이중 적용 위험 | 미정의 `BlackBox` 리프 전용 승격, JSON + `--yosys` 양 분기 연결(Verilog 이중 적용 금지) |
| **병렬 브랜치 검증 분리 (#8)** | Wave S1.1에서 형제 픽스처 의존 위험 | A(메모리 문자열)·B(합성 `CellLibrary`)·C/D(합성 IR/`CellLibrary`) 분리, 실제 픽스처 교차 검증은 S1.2로 고정 |
| **`sv-parser` AST→IR 상세 (#9)** | `PortDeclaration`/`AnsiPortDeclaration` 상속·전 식별자 위치 누락 위험 | `NetType` + 포트 상속, 전 식별자 위치 언이스케이프, `.A(1'b0)` `net_ids=[]` 유지 명시 |
| **P&R `assign` 필터 & 예외 (#10)** | `assign` 공급 넷이 폭·핀 오프셋에 반영, 비-Lib 출력 불변 모순 | `add_cell` 단자 계산 전 비포트 공급 넷 필터링, 상수/공급 핀 좌측 배치 예외 명시 |
| **TUI `P` 범위·`scene_gen`·Inspector (#11)** | 비-회로도 덮어쓰기, `pub(super)` E0616, 누락값 0 표기 위험 | `pane_view(false) == Schematic` 가드·`rebuild_schematic` 추출, `Spy` 표면 `FrameContext.scene_gen` 관찰, `conn_port`·누락값 생략 |
| **스트리밍 검증·코드 대조 (#12)** | 미실측 속도 단정, `Design: Default`/`HELP` 32→33 누락 | 작은 버퍼 경계 분할 테스트·release 실측 기준 전환, `Design: Default`·`NetKind: Default`·`to_bits` `Eq`·`HELP` 33·`NEVER run rm -rf` 반영 |
