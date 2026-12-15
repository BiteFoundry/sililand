# `sililand` Visual Learning Studio 2.0 스펙 (Phase A: A1 · A2 · A3)

- **기준 버전**: `v0.4.2` (`main` `d047371`)
- **제품 방향**: **시각화를 통한 반도체·ASIC 학습 도구** — 외부 시뮬레이터·상용 EDA 툴 없이 터미널에서 *회로 동작(신호 전파) → 물리 구현(수직 메탈 스택) → 탐색 UX(명령 팔레트·가이드 미션)*를 하나의 흐름으로 체득한다.
- **공통 제약**:
  - 신규 Cargo 의존성 **0건** (`Cargo.toml` · `Cargo.lock` 무변경), `[lints.rust] unsafe_code = "forbid"`, 정적 Linux `musl` / AlmaLinux 8 (GLIBC 2.28) 호환.
  - 기존 키바인딩·765개 테스트의 동작 계약을 보존한다. 기존 공개 구조체(`CellMeta`, `CellLibrary`, `Design`, `ViewerOptions`, `LabGuide`)의 필드 구성을 유지하고, 스펙이 요구하는 `Focus`·`Modal` variant 추가 및 `LAB_LESSONS` 6→8 확장만 `v0.5.0` 마이너 버전 호환 예외로 명시한다.
  - 신규 기능은 모두 기존 `Scene` · `FlatBvh` · `Liberty` · `VcdData` · `Modal` 파이프라인 위에 얹어 중복 렌더링 경로를 만들지 않는다.

---

## 전체 구성 및 권장 진행 순서

| 순서 | 단계 | 기능 | 단축키 | 기존 인프라 재사용 |
|---:|---|---|---|---|
| **1** | **Phase A1** | 물리 레이아웃 수직 단면 뷰 (Cross-Section) | `X` (레이아웃 활성 시) | `FlatBvh` 계층 질의, `PdkStack` `z_order`/색상, `ruler` Sixel 오버레이, 하단 도크 레이아웃 |
| **2** | **Phase A2** | 인터랙티브 게이트 로직 샌드박스 (Live Simulator) | `S` (게이트/구조 스키매틱) | `liberty.rs` 불리언 파서·`ff`/`latch`, `VcdData`·`vcd/overlay.rs`·`waveform.rs`·Inspector 라이브 핀 값 |
| **3** | **Phase A3** | Command Palette + `lab` 인터랙티브 미션 & 레슨 확장 | `:` 또는 `Ctrl+P` | `Modal` 프레임, `LabGuide`·`LabPicker`, A1/A2 기능 통합 |

> **왜 `A1 → A2 → A3` 순서인가**: A1(물리 단면)과 A2(로직 샌드박스)가 먼저 완성되어야, A3의 Command Palette에 모든 명령을 누락 없이 등록하고 신규 `lab` 레슨·인터랙티브 미션에 단면 뷰와 샌드박스를 바로 태울 수 있다. *(단, Command Palette를 가장 먼저 쓰고 싶다면 `A3-1(Palette) → A1 → A2 → A3-2(Lab 확장)` 순으로 앞당길 수도 있다.)*

---

## 1. Phase A1 스펙 — 물리 레이아웃 수직 단면 뷰 (`Cross-Section`)

### 1.1 학습 목표
2D 평면(Top-Down) 레이아웃만 볼 때 가장 이해하기 어려운 **“웨이퍼 수직 적층 구조(Substrate → Diff/Poly → Contact → M1 → Via1 → M2 … M5)”**, **“왜 Via가 두 메탈층을 수직으로 잇는가”**, **“DRC 간격 위반이나 SPEF 기생 커패시턴스가 물리적으로 어디서 생기는가”**를 임의의 단면선(Cutline)으로 잘라 실시간으로 보여준다.

### 1.2 사용자 동선 및 인터랙션
1. **진입 (`X`, `self.layout_shown()`일 때 활성 — 소문자 `x`는 기존 STA 클럭 토글 유지)**:
   - **즉시 가시화(빈 화면 없음)**:
     - 이미 `d` 룰러 `(a, b)`가 놓여 있으면 → 그 두 점을 즉시 단면선으로 채택.
     - 룰러는 없고 컴포넌트/넷이 선택(`self.selected`)되어 있으면 → 선택 대상 bbox 중심을 가로지르는 수평 단면선(좌우 20% 여백 포함)을 자동 배치.
     - 아무것도 없으면 → 현재 보이는 레이아웃 캔버스 중앙(가로 20%~80%)에 수평 단면선을 자동 배치.
   - 다시 `X`를 누르거나 `Esc`(단면선 포커스 중)를 누르면 하단 단면 도크를 닫고 단면선을 해제한다.
2. **단면선 편집 & 탐색**:
   - **캔버스 위 표시**: 시안(`Color::Cyan`) 점선 `◆ A ··· ◆ B` + 현재 커서 위치 마커 `▲` (기존 `ruler.rs`와 동일한 `set_text_overlay` 경로를 공유해 Sixel 잔상 0건).
   - **마우스**: 단면선 편집 모드에서 클릭 2회로 새 `A → B` 지정(또는 `Shift+클릭`으로 단면선 끝점 즉시 재배치).
   - **키보드 (`Focus::CrossSection`, `Tab`으로 포커스 순환)**:
     - `h` / `l` (`←` / `→`): 단면선 위 수직 커서 이동 → 커서가 교차하는 모든 층의 **넷/컴포넌트명·레이어·폭(μm)**을 단면 헤더 및 Inspector에 표시, 2D 캔버스에도 해당 위치 마커 표시.
     - `j` / `k` (`↓` / `↑`): 단면선 자체를 수직 법선 방향으로 평행 이동(칩을 슬라이스하며 스캔!).
     - `r`: 단면선 방향 회전(수평 ↔ 수직 90° 토글, 중심 유지).
     - `Enter`: 현재 커서 아래 도형의 컴포넌트/넷을 선택(`self.selected`)해 2D 캔버스·Split 반대쪽과 크로스 프로빙.
3. **하단 도크 공존 규칙 (`W` Waveform과 공존)**:
   - 터미널 높이가 충분하면(`>= 44`행) `Waveform`과 `Cross-Section` 중 활성 도크 1개를 하단(`Constraint::Length(12..16)`)에 표시한다(소형 창에서 캔버스 압박 방지).
   - Split + VCD + Layout 동시 활성(`lab 6`) 시 `W`와 `X`가 하단 도크 탭을 전환하며, 푸터/도크 제목에 `[X: Cross-Section | W: Waveform]` 힌트를 표시한다.

### 1.3 수직 스택 모델 & 기하 교차 엔진 (`src/phys/cross_section.rs`)
1. **레이어 수직 역할 분류 (PDK 하드코딩 없이 자동 동작)**:
   - `PhysicalLayout.layers` 중 가시(`visible == true`) 레이어를 `z_order` 오름차순으로 정렬.
   - 비물질 가이드 레이어(`prBoundary`, `rows`, `*Blockage`)는 단면에서 제외.
   - 레이어 이름 휴리스틱으로 4종 역할 + 비접속 마스크 예외를 부여(`sky130`, `sg13g2`, `generic`, Synopsys `.tf`/`.map` 전부 자동 대응):
     - `Substrate / Well`: `nwell`, `pwell`, `nsdm`, `psdm`, `nsd`, `psd` (기판 상단 매립층)
     - `Feol`: `diff`, `active`, `activ`, `tap`, `poly`, `gatpoly`
     - `Cut (Via/Contact)`: `licon*`, `mcon*`, `cont*`, `via*`, `topvia*`, `v1`–`v9`, `*m*_pr*`
     - `Mask (비접속 예외)`: `npc` (`sky130` `z=35` — `Metal` 접속 후보에서 제외해 `licon`이 `FEOL ↔ li1`, `mcon`이 `li1 ↔ met1`을 정확히 잇도록 함)
     - `Metal`: `li1`, `li`, `met*`, `metal*`, `m1`–`m9`, `topmetal*` 및 위 예외를 제외한 기타 물리 층
   - 맨 아래에 고정 **Si Substrate** 베이스 바를 배치하고, `Metal`/`Feol` 사이에 절연층(배경 어두운 톤) 간격을 둔다. `Cut(Via/Contact)`의 상·하 상대층은 가시성 필터 적용 전 전체 물리 스택에서 결정하며, 상대층이 숨겨졌거나 해당 `t` 위치에 없으면 다른 층으로 건너뛰지 않고 Cut 기둥 자체만 그린다.
2. **정확 선분-도형 교차 질의 (`PhysicalLayout::slice_cross_section`)**:
   - 단면선 `AB`의 칩 좌표(`+Y` up, μm) AABB로 기존 `FlatBvh` (`shape_tree`, `ref_tree`, `AREF` 격자 클리핑)를 계층 순회(104k–500k 칩에서도 `< 1 ms`).
   - 기하별 1D 파라미터 교차 구간 `t ∈ [0.0, 1.0]` 산출:
     - `PhysGeom::Rect`: Liang-Barsky 선분-박스 교차 `[t0, t1]`
     - `PhysGeom::Polygon`: 다각형 변 교차점 정렬 후 짝수-홀수 페어링 `[t0, t1]`
     - `PhysGeom::Via` (점 비아): 점-선분 최단거리 `<= 0.15 µm`일 때 투영 위치 `t ± 0.15/L` 구간으로 방출(표시 시 최소 1열 보장해 얇은 비아가 사라지지 않게 함)
     - `PhysGeom::Label`: 무시
   - 같은 `(LayerId, PhysRef)`의 겹치는/인접 구간은 병합하고, 단면선의 `max_depth`는 현재 `self.layout.max_depth`를 따른다.
3. **분석 오버레이 연동**:
   - **DRC (`V` 활성 시)**: 단면선이 교차하는 `DrcViolation` bbox 구간을 단면 상단 눈금자에 빨간 마커(`!DRC`)로 표시.
   - **SPEF RC (`w` 활성 시)**: 커서 아래 넷의 `R / C / Elmore` 값을 단면 헤더에 함께 표시.

### 1.4 단면 도크 렌더링 (`src/tui/cross_section.rs`)
- **서피스 독립 렌더링**: `HalfBlock` (`▀` / `▄` / `█`) RGB 셀로 그려 **Box · Braille · HalfBlock · Sixel · Kitty 모든 터미널에서 동일하게 선명**하며 Sixel 메인 캔버스와 충돌하지 않는다.
- **레이아웃**:
  - 상단 테두리: ` Cross-Section (A → B, L=12.40 µm) | cursor 4.20 µm: met2 (alu_result[0]) `
  - 좌측 레이어 축(6열): `M4`, `V3`, `M3`, `V2`, `M2`, `V1`, `M1`, `PO`, `DF`, `Si` (실제 레이아웃에 존재하는 층만 표시해 세로 공간 효율 극대화)
  - 본문: 층별 색상 슬랩 + Via 수직 기둥 + 1열 반전/노랑 세로 커서선
  - 하단 눈금자: `0.0 µm` · `L/2` · `L µm`

### 1.5 비범위 (A1 Left Out)
- 실제 공정 나노미터 두께(nm) 물리 시뮬레이션(실측 PDK 두께는 비밀·비공개이므로 교육용 균등 비례 스택 사용).
- 단면도 단독 SVG 내보내기 CLI 옵션(`--cross-section`) — v1은 TUI 인터랙티브 학습에 집중하고 필요 시 후속 확장.

---

## 2. Phase A2 스펙 — 인터랙티브 게이트 로직 샌드박스 (`Live Step Simulator`)

### 2.1 학습 목표
정적 파형(VCD)을 수동으로 감상하는 수준을 넘어, 사용자가 직접 회로 입력 비트를 `0`/`1`로 바꾸고 클럭을 한 박자씩 밟으며 **“조합 논리가 게이트를 타고 전파되는 순간”**과 **“클럭 상승 에지에서 FF가 값을 래치하는 순간”**을 회로 색 변화와 실시간 파형으로 직접 실험한다.

### 2.2 지원 회로 범위 및 정직한 경계
- **지원 대상 (100% 결정적 4상태 `0`/`1`/`X`/`Z` 시뮬레이션)**:
  1. **Liberty `.lib` 표준셀** (`CellLibrary` 연동, `mini_stdcell.lib` 전 셀 및 임의 표준 `.lib`):
     - 조합 셀: `pin.function` 불리언 식 (`!`, `'`, `&`, `*`, `|`, `+`, `^`, `0`, `1`, 괄호 — `INV`, `BUF`, `NAND`, `NOR`, `AND`, `OR`, `XOR`, `XNOR`, `AOI21`, `OAI21`, `MUX2`, `MUX4`, `HA`, `FA`, `TIEH`, `TIEL` 등 전부 지원).
     - 순차 셀: `src/liberty.rs` `SeqMeta` 확장으로 `ff (IQ, IQN)` / `latch (IQ, IQN)`의 `clocked_on`, `next_state`, `clear`, `preset`, `enable`, `data_in` 파싱(`DFFR_X1`, `DLATCH_X1` 포함, 상승/하강 에지 및 비동기 active-high/low 리셋·프리셋 지원).
  2. **Verilog 내장 게이트 & Yosys 프리미티브**:
     - `and`/`nand`/`or`/`nor`/`xor`/`xnor`/`buf`/`not`
     - Yosys `$_AND_`, `$_NAND_`, `$_OR_`, `$_NOR_`, `$_XOR_`, `$_XNOR_`, `$_NOT_`, `$_BUF_`, `$_MUX_`, `$_DFF_P_`, `$_DFF_N_`, `$_DFF_PP0_`, `$_DFF_PN0_`, `$_DLATCH_P_`, `$_DLATCH_N_`
  3. **연속 할당(`assign`) & 상수**:
     - 비트/부분 슬라이스(`instr[28]`, `result_out[31:1]`), 연결(`{a, b}`), 상수 리터럴(`1'b0`, `1'b1`, `31'b0`, `1'bx`), `supply0`(`0`), `supply1`(`1`), 단항/이항 비트 연산(`~`, `&`, `|`, `^`, `?:`).
  4. **계층적 구조 넷리스트**:
     - 하위 `UserModule` 인스턴스를 재귀적으로 평탄화해 시뮬레이션(현재 보고 있는 계층 모듈 및 드릴다운한 하위 모듈 모두 실시간 값 표시).
- **비지원 대상 (조용히 틀린 값을 내지 않고 명확히 안내)**:
  - 행위 수준 RTL (`always` 블록으로만 기술된 순수 RTL 모듈, 예: `02_alu_hier.v` 단독): `S`를 누르면 상태바에 `"Sandbox needs gate-level netlist (try Compare/Lesson 2 or Lesson 7)"` 안내 후 진입하지 않음.
  - 미모델 `BlackBox` 인스턴스가 포함된 경우: 샌드박스 진입은 허용하되 해당 `BlackBox` 출력 핀은 `X`로 고정하고 상태바에 `"{N} blackbox cell(s) driven X"` 1줄 표시.

### 2.3 4상태 평가 엔진 (`src/sim/mod.rs`)
1. **비트 단위 상태 모델**:
   - 각 평탄화된 넷을 폭 `W`의 4상태 비트 벡터(`Bit4::{Zero, One, X, Z}`)로 보관.
   - 4상태 지배값(controlling value) 준수: `0 & X = 0`, `1 | X = 1`, `MUX(S=0, A=1, B=X) = 1` → 미초기화 레지스터가 있어도 제어 신호가 확정되면 논리가 정확히 전파된다.
   - 다중 드라이버 충돌 해소: `Z`는 양보, 동일 값(`0`/`0` 또는 `1`/`1`)은 유지, 상반(`0`/`1`) 또는 `X`는 `X`.
2. **조합 수렴 & 순차 업데이트**:
   - 조합 논리: 토폴로지 정렬 순 평가 + 피드백 루프 대비 최대 64 델타 사이클 고정점 반복(미수렴 넷은 `X` 마킹 + 상태바 경고, 무한 루프 0건).
   - 클럭 에지 평가:
     - `eval_comb()` → 이전 클럭값과 비교해 상승/하강 에지가 발생한 모든 `FF`의 `next_state` 샘플링(동시 업데이트, 시뮬레이션 순서 의존성 제거!) → 비동기 `clear`/`preset` 우선 적용 → `eval_comb()` 재수렴.
3. **기존 `VcdData` · `Waveform` · `Inspector`와 100% 무중복 연동**:
   - 샌드박스 시작 시 `SimSession`이 현재 모듈(및 하위 계층)의 모든 포트·넷에 대응하는 인메모리 `VcdData` + `VcdLink`를 생성하고 `t = 0` 초기 스냅샷을 기록한다.
   - 입력 토글 또는 클럭 스텝마다 `t += 10` (단위 `1ns`) 타임스탬프로 변경된 신호만 `VcdData`에 추가(`MAX_SANDBOX_STEPS = 2_048` 링/상한으로 장기 세션 메모리 상한 고정)하고 `vcd.cursor`를 최신 시점으로 이동!
   - **결과**:
     - 기존 5색 회로 와이어/포트 오버레이(`src/vcd/overlay.rs`) 자동 작동!
     - 기존 하단 웨이브폼 도크(`W`, `src/tui/waveform.rs`)에 파형이 실시간으로 쌓이며 `,` / `;`로 과거 시점 되감기도 그대로 가능!
     - 기존 Inspector 핀별 실시간 비트 슬라이스 값 표시 자동 작동!
     - `e` SVG 내보내기 시 현재 샌드박스 값 배지가 그대로 포함!
   - 기존 정적 `--vcd`가 열려 있었다면 샌드박스 진입 시 임시 보관(`stashed_vcd`)했다가 `S`로 샌드박스 종료 시 원본 정적 VCD를 그대로 복구한다.

### 2.4 사용자 동선 및 인터랙션 (`S`, `Focus::Sandbox`)
1. **진입/종료**: 스키매틱 또는 Compare Split(Gate 패널)에서 `S` → 샌드박스 활성 + 하단 웨이브폼(`W`)이 꺼져 있으면 자동 열기(또는 상단/우측 드라이버 표시).
2. **입력 제어 방식 (2가지 직관 경로)**:
   - **경로 1 — 캔버스 직접 조작**: 스키매틱에서 입력 포트(`clk`, `instr`, `a`, `b`)를 클릭하거나 `n`/`N`으로 선택한 상태에서 `0` / `1` / `Space`(1비트 반전)로 즉시 토글!
   - **경로 2 — Sandbox 입력 드라이버 (`Focus::Sandbox` 또는 Inspector 상단 드라이버 섹션)**:
     - 모든 Primary Input 포트 목록과 현재 값 표시:
       ```text
       [Sim t=40ns]  clk:0  ▶instr:0x1000_0001 (op=00 ADD)  reset_n:1
       ```
     - `j`/`k`: 입력 포트 선택, `h`/`l`: 멀티비트 버스의 비트 위치 이동, `Space`: 해당 비트 `0↔1` 토글, `Enter`: 16진수/2진수 직접 입력(예: `0x30000001`), `x`: `X`로 설정.
3. **클럭 스텝 & 리셋**:
   - `.` (마침표) 또는 `s`: **1클럭 사이클 자동 펄스** (클럭 포트 감지 시 `clk: 0 → 1(래치) → 0`을 2스텝으로 기록해 파형에 깔끔한 사각 클럭 펄스 생성; 클럭 없는 순수 조합 회로는 현재 입력으로 1스텝 스냅샷 기록).
   - `r`: 모든 FF를 `0`(또는 `Shift+R`로 `X`)으로 초기화하고 트레이스를 `t = 0`으로 리셋.
4. **초기값 정책**:
   - 일반 샌드박스 시작과 `r` 리셋은 모든 입력 포트를 `0`(단, `RN`/`rst_n`/`reset_n` 등 active-low 리셋 포트는 `1` 또는 Liberty `clear: "!RN"` 비활성 레벨), 모든 FF를 `0`으로 초기화한다(`R`은 모든 FF를 `X`로 초기화).
   - **Lab 7 (`sandbox`, `alu_syn.vg`) 학습 프리셋 예외**: `alu_syn.vg`는 두 1비트 레지스터 `(Q0, Q1)`이 `(0, 0)`이면 외부 데이터 입력 없이 모든 64개 제어 조합이 `0`만 출력하므로, Lab 7은 학습자가 즉시 ADD/AND/OR/XOR 및 쓰기백을 관찰할 수 있도록 초기 레지스터 시드를 **`(Q0, Q1) = (1, 0)`**으로 명시해 시작하고 상태/카드에 표시한다(`r`은 Lab 7 세션의 시드 `(1, 0)`으로 재시작, `R`은 모든 FF를 `X`로 초기화).

### 2.5 비범위 (A2 Left Out)
- 행위 수준 Verilog(`always @(posedge clk) if (...)`) RTL 인터프리터 구현 — 게이트 레벨/구조 넷리스트 학습에 집중.
- SDF 타이밍 기반 이벤트 드리븐 지연 시뮬레이션(글리치/셋업 위반 동적 시뮬레이션) — 정적 지연은 기존 STA/SDF 오버레이(`t`/`{`/`}`)가 담당.

---

## 3. Phase A3 스펙 — Command Palette & `lab` 학습 경험 확장

### 3.1 Command Palette (`Modal::CommandPalette`, `:` 또는 `Ctrl+P`)
- **목적**: 단축키가 45개 이상으로 늘어난 상황에서 입문자가 `?` 도움말을 뒤지거나 키를 외우지 않아도 원하는 시각화·분석 기능을 즉시 찾아 실행한다.
- **UI 사양 (`src/tui/modals.rs`, `src/tui/palette.rs`)**:
  - 중앙 모달(`width = 76`, `height = 22`), 상단 입력줄 `: <query>`, 하단 필터된 명령 목록.
  - 각 행 표시 형식: `[Category]  Command Title              [State]   Key`
    - 예: `[Analysis]  Toggle Cross-Section Cutline   [OFF]     X`
    - 예: `[Simulate]  Toggle Live Logic Sandbox      [ON]      S`
    - 예: `[Overlay]   Toggle Optical Die / CAD       [Auto]    D`
    - 예: `[Lab]       Switch Lab Lesson…             [Lab 5/8] M`
  - **퍼지 매칭**: 대소문자 무시 부분문자열 + 단어 경계/접두사 우선 점수화(단축키 문자열·카테고리명·영문 제목 모두 검색 대상 — 예: `"sixel"`, `"die"`, `"cone"`, `"drc"`, `"xsec"`, `"sim"` 입력 시 즉시 매칭).
  - **문맥 인식**: 현재 열려 있는 뷰에서 실행 불가능한 명령(예: 스키매틱 단독 뷰에서의 `Toggle DRC`)은 목록 하단으로 밀고 흐리게(`[n/a]`) 표시하거나 실행 시 이유 1줄을 상태바에 안내.
  - **조작**: `↑`/`↓` 또는 `Ctrl+P`/`Ctrl+N` 이동, `Enter` 실행 후 닫기, `Esc` 닫기.
  - **단일 명령 테이블**: 실제 TUI 액션 디스패치와 연결해, `?` Help의 과도한 수동 동기화 부담을 줄인다.

### 3.2 `lab` 인터랙티브 체크리스트 미션 & 신규 레슨 (`src/lab.rs`)
1. **신규 내장 레슨 2종 추가 (총 6 → 8 레슨, 여전히 외부 파일 0개 · 순수 인메모리)**:
   - **Lesson 7 (`sandbox`) — `Live Gate-Level Sandbox`**:
     - `alu_syn.vg` + `mini_stdcell.lib`를 **Live Logic Sandbox(`S`) + Waveform(`W`) 활성 상태**와 학습 시드 **`(Q0, Q1) = (1, 0)`**으로 즉시 오픈.
     - 학습자가 `instr`의 `alu_op` 비트(`instr[29:28]` = `00 ADD / 01 AND / 10 OR / 11 XOR`), 읽기/쓰기 주소(`instr[23]/[18]/[13]`), `reg_we`(`instr[0]`)를 직접 토글하고 `.`으로 클럭을 밟아 `u_dec → u_rf → u_alu` 전파와 레지스터 쓰기백(예: `0x20042001` → `(1,1)`, `0x00000001` → `(0,0)`)을 직접 체험.
   - **Lesson 8 (`xsec`) — `3D Metal Stack Cross-Section`**:
     - `alu_icc2.def` + `alu_sky130.lef` + `mini_pdk.tf` + `alu.spef` + `alu_drc.rve`를 **수직 단면 뷰(`X`)가 `(56, 14.125) → (32, 40.375) µm` 프리셋 단면선(M1↔VIA12_CUSTOM↔M2, M2.W.1 DRC, M2↔via2↔M3 + SPEF RC `alu_result[0]` 관통, 초기 커서 `t = 5/6`)으로 열린 상태**로 즉시 오픈.
     - 학습자가 `h`/`l`로 단면 커서를 훑고 `j`/`k`로 칩을 수직 슬라이스하며 M1↔Via↔M2↔Via2↔M3 층간 구조와 기생 RC·DRC를 한눈에 연결.
   - `Modal::LabPicker`의 숫자 단축키를 `'1'..='8'`로 확장(`src/tui/input.rs:99`), 모달 높이 동적 계산.
2. **반응형 체크리스트 미션 (`LabGuide` 확장)**:
   - 기존 `LabGuide.try_keys`를 3~4개 **관찰 가능한 학습 목표(Mission)**로 승격:
     - Inspector 상단 `Lab Guide` 카드에 `[ ]` / `[✓]` 진행 상태와 `2/4` 카운터 표시.
     - 예 (Lesson 7): `[ ] Toggle an input bit (Space)` · `[ ] Step clock once (.)` · `[ ] Trace fanin cone of result (B)` · `[ ] Inspect a DFF pin value`.
     - 예 (Lesson 8): `[ ] Scrub cross-section cursor (h/l)` · `[ ] Slide cutline across die (j/k)` · `[ ] Rotate cutline 90° (r)` · `[ ] Toggle RC heatmap (w)`.
   - **비침투적 설계**: 완료 팝업·강제 순서 잠금·진행 저장 파일(디스크 쓰기) 없음! 메모리 내 비트마스크(`u8`)만으로 현재 세션 중 달성 항목에 조용히 `[✓]`를 체크한다.

---

## 4. 공통 아키텍처 & 품질 계약

1. **키바인딩 충돌 0건 검증표**:
   - `X` (Cross-Section, `layout_shown()`), `S` (Sandbox, 스키매틱/Compare), `:` & `Ctrl+P` (Command Palette, 전역).
   - 기존 45개 단축키(`d`, `W`, `x`, `t`, `w`, `V`, `D`, `T`, `P`, `B`, `F`, `M`, `/`, `?` 등) 무변경.
   - `Focus` 순환 순서: 기존 `Canvas → RightCanvas → Hierarchy → Layers → Inspector → Waveform` 순서를 유지하고, 표시 중인 `CrossSection` / `Sandbox`만 동적으로 편입한다(비활성·숨김 시 포커스 순환에서 제외).
2. **Sixel / Kitty / Box 전 서피스 호환**:
   - 단면선 오버레이(`X`)는 기존 `ruler.rs`의 `set_text_overlay` 키 경로를 공유해 Sixel에서 단면선 이동 시 잔상 0건 · `X` 단독 정지 시 0-cell diff 유지(룰러 단독 기존 `AlwaysUpdate` 계약 보존).
   - 하단 Cross-Section 도크와 Sandbox 드라이버는 표준 ratatui 셀/HalfBlock으로 그려 `FrameSink` `DECSET 2026` 단일 출력 안에서 깜빡임 0건.
3. **성능 및 메모리 상한**:
   - Cross-Section 1회 슬라이스 (대표 104k–500k GDS/DEF 수평/좁은 단면): BVH 질의 `< 1 ms`, 전체 슬라이스 **`≤ 2 ms`**, 임시 스크래치 메모리 `< 1 MiB` (반환되는 `CrossSpan` 출력 벡터 제외, 임의 탈락 상한 없음).
   - Sandbox 1클럭 스텝 (`alu_syn.vg` 27셀 ~ `5k`셀 평면 넷리스트): **`≤ 2 ms`**, `MAX_SANDBOX_STEPS = 2_048` 타임스탬프 상한으로 장기 세션 메모리 고정.
   - Command Palette 필터링 (~40개 명령): **`< 0.1 ms`**.

---

## 5. 확정된 결정 사항 (Confirmed Decisions)

1. **진행 순서**: **`A1 (수직 단면 뷰) → A2 (라이브 로직 샌드박스) → A3 (Command Palette + Lab 7/8 & 미션)`**
2. **신규 내장 레슨 2종**: **`Lesson 7: Live Gate-Level Sandbox (alu_syn.vg)` + `Lesson 8: 3D Metal Stack Cross-Section (alu_icc2.def)`** (총 8레슨)
3. **CLI 범위**: **TUI 전용(`X`, `S`, `:`, `Ctrl+P`, `sililand lab 7/8`)**, 신규 CLI 플래그 추가 **0건** (`anti-defensive-build`)
