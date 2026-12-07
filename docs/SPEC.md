# `sililand` 제품 및 기술 명세서 (Specification)

> **Silicon + Land** — Verilog RTL에서 구조도(Schematic)를 거쳐 물리 레이아웃(Physical Layout)까지, 하나의 제품으로 탐색·시각화·내보내기하는 Rust 기반 터미널 EDA 뷰어 & 미니 P&R 스튜디오.  
> ([piLeoni/drawland](https://github.com/piLeoni/drawland)의 "레이어드 2D 벡터 지도 → 멀티 서피스 렌더링" 철학에 영감을 받아 설계됨)

- **문서 버전**: v2.0 (`REVIEW_ANTI_DEFENSIVE.md` 검수 반영)
- **언어 / 런타임**: Rust (Edition 2024, `rustc` 1.85+)
- **프로젝트 경로**: `/home/clouddesk/projects/sililand`

---

## 1. 비전 및 목표

### 1.1 해결하려는 문제
1. **원격 SSH 환경의 GUI 병목**: ASIC/FPGA 설계자는 리눅스 서버에 SSH로 접속해 작업하지만, X11/VNC 포워딩으로 GUI EDA 도구(Vivado, Verdi, KLayout 등)를 띄우는 것은 느리고 번거롭다.
2. **도구 단절**: 구조도 뷰어, 넷리스트 탐색기, P&R 도구, GDSII 레이아웃 뷰어가 분리되어 있어 RTL의 모듈/신호가 물리 레이아웃 어디에 배치되었는지 바로 오가기 어렵다.
3. **시각화·학습 장벽**: 외부 PDK 설치 없이 RTL이 셀 배치(Placement)와 메탈 배선(Routing)으로 변환되는 과정을 터미널에서 관찰할 수 있는 가벼운 도구가 부족하다.

### 1.2 제품 방향
- **하나의 통합 제품**: 구조도(Schematic)와 물리 레이아웃(Physical Layout)을 별개 앱으로 나누지 않고, 공통 `Design → Scene` 데이터 흐름 위에서 제공한다.
- **제로 의존성 우선**: Phase 1(Verilog 구조도)과 Phase 3(내장 미니 P&R)은 외부 도구(Yosys/OpenROAD) 없이 단일 Rust 바이너리만으로 실행된다. Yosys, OpenROAD/LibreLane, GDSII/DEF 파일 지원은 각 단계에서 선택 기능으로 결합한다.
- **멀티 서피스 출력 (`drawland` 영감)**: 하나의 2D 씬을 단계적으로 **Box-drawing**, **Braille/Half-block**, **Kitty/Sixel 고해상도 그래픽**, **레이어드 SVG(플로터 모드 포함)**로 출력한다.

### 1.3 단계적 확장 범위
| 단계 | 핵심 기능 | 외부 의존성 |
|---|---|---|
| **Stage 1 (MVP)** | Pure Rust `.v`/`.sv` 파싱 → 모듈 계층/포트/버스 구조도 TUI(Box) + 기본 SVG 출력 | 없음 |
| **Stage 2** | Yosys JSON 넷리스트 게이트/RTL 회로도 + Braille/Half-block + Kitty/Sixel 서피스 + 플로터 SVG + `--watch` | 선택 (Yosys) |
| **Stage 3** | 내장 경량 미니 P&R (Floorplan → SA Placement → Multi-layer A* Routing 실시간 TUI 애니메이션) | 없음 |
| **Stage 4** | 실제 `DEF`/`LEF`/`GDSII` 고속 공간 뷰어 + **Schematic ↔ Layout Cross-Probing** | 없음 (파일 입력) |
| **Stage 5** | Yosys + OpenROAD/LibreLane 원스톱 RTL→GDSII 백그라운드 실행기 | 선택 (OpenROAD 등) |

---

## 2. 통합 시스템 아키텍처

핵심 파이프라인은 **입력 파서 → `Design` → 배치/레이아웃 엔진 → `Scene` → 화면/파일 출력**이다.

```mermaid
flowchart LR
    subgraph Inputs["입력"]
        V["Verilog / SV<br/>(Pure Rust: sv-parser)"]
        YJ["Yosys JSON (Phase 2)"]
        GD["GDSII / DEF / LEF (Phase 4)"]
    end

    subgraph Core["sililand 코어"]
        IR["ir::Design<br/>(Module / Instance / Port / Net)"]
        SCH["schematic<br/>(Sugiyama + Orthogonal Routing)"]
        PNR["pnr (Phase 3)<br/>(Floorplan + SA Place + A* Route)"]
        PHYS["phys (Phase 4~5)<br/>(GDSII/DEF Loader + OpenROAD Runner)"]
        SCENE["scene::Scene<br/>(2D Layers + Primitives + DesignRef)"]
    end

    subgraph Outputs["출력"]
        BOX["Box-Drawing TUI (Phase 1)"]
        SVG["Layered SVG Export (Phase 1 / Plotter Phase 2)"]
        SUB["Braille / Half-Block TUI (Phase 2)"]
        GFX["Kitty / Sixel Graphics (Phase 2)"]
    end

    V --> IR
    YJ --> IR
    IR --> SCH --> SCENE
    IR --> PNR --> SCENE
    GD --> PHYS --> SCENE
    IR -. "이름/생성 참조 매칭" .-> PHYS

    SCENE --> BOX
    SCENE --> SVG
    SCENE --> SUB
    SCENE --> GFX
```

### 2.1 패키지 및 모듈 구조
**Phase 0~1은 단일 바이너리 크레이트(`sililand`)로 시작한다.** 크레이트 경계가 실제로 필요해지는 시점(외부 라이브러리 재사용 또는 Phase 3~4 이후 컴파일 시간 분리 필요 시)에만 워크스페이스 하위 크레이트로 분리한다.

```text
sililand/
├── Cargo.toml                  # 단일 바이너리 크레이트 (`sililand`)
├── docs/
│   ├── SPEC.md                 # 본 명세서 (v2.0)
│   ├── PLAN.md                 # 단계별 구현 계획서 (v2.0)
│   └── REVIEW_ANTI_DEFENSIVE.md
├── fixtures/
│   ├── verilog/                # 01_counter.v, 02_alu_hier.v, 03_uart_multi/, 04_rv32i_mini/
│   └── layout/                 # (Phase 4) 샘플 DEF/LEF/GDS 파일
└── src/
    ├── main.rs                 # CLI 진입점 (`clap`)
    ├── ir.rs                   # Design, Module, Port, Instance, Net, HierarchyPath
    ├── verilog.rs              # Pure Rust Verilog/SV 파서 (`sv-parser`)
    ├── schematic/              # Sugiyama 계층 배치 + 직교 채널 라우팅 → Scene
    ├── scene.rs                # 2D Layer, Primitive, Aabb, Camera (Phase 4에서 R-tree/LOD 추가)
    ├── render/                 # Phase 1: box_tui.rs / Phase 2+: braille, halfblock, gfx
    ├── export/                 # svg.rs (Phase 1 기본 테마 / Phase 2 플로터 테마)
    └── tui/                    # Ratatui 앱 상태, 이벤트 루프, 트리/인스펙터/검색 위젯
    # (Phase 2+) yosys.rs
    # (Phase 3+) pnr/
    # (Phase 4+) phys/
```

---

## 3. 핵심 데이터 모델 명세

### 3.1 Design IR (`src/ir.rs`)
Phase 1에서는 `Vec` 기반 저장소와 `u32` 로컬 인덱스 Newtype(`ModuleId`, `InstanceId`, `PortId`, `NetId`)으로 단순하게 구성한다.

```rust
pub struct Design {
    pub top_modules: Vec<ModuleId>,
    pub modules: Vec<Module>,
    pub diagnostics: Vec<Diagnostic>, // 파일 경로, 라인/컬럼, 메시지
}

pub struct Module {
    pub id: ModuleId,
    pub name: SmolStr,
    pub kind: ModuleKind,             // Phase 1: UserModule | BlackBox
                                      // (Phase 2: PrimitiveGate, Phase 3: StdCell 추가)
    pub params: Vec<Parameter>,
    pub ports: Vec<Port>,             // 방향(In/Out/InOut), 비트폭(BitRange), 이름
    pub instances: Vec<Instance>,     // 하위 모듈 인스턴스 및 포트 연결식
    pub nets: Vec<Net>,               // wire/logic/reg 및 포트 연결 네트워크
    pub source_span: Option<SourceSpan>,
}

pub struct BitRange {
    pub msb: Option<i32>,
    pub lsb: Option<i32>,
    pub expr: Option<SmolStr>,        // 파라미터식(예: WIDTH-1) 원문 보존
}
```

- **계층 경로 (`HierarchyPath`)**: `Vec<InstanceId>`로 표현하여 동일 모듈이 여러 번 인스턴스화되어도 각 인스턴스를 구별한다.
- **선택 참조 (`DesignRef`)**:
  ```rust
  #[derive(Clone, Copy, PartialEq, Eq, Hash)]
  pub enum DesignRef {
      Module(ModuleId),
      Instance(InstanceId),
      Port(ModuleId, PortId),
      Net(ModuleId, NetId),
      // Phase 3~4 물리 뷰 도입 시 PhysicalCell(u32) 추가
  }
  ```
  선택 가능한 도형(블록·포트·배선)만 `Option<DesignRef>`를 가진다. 배경 프레임이나 장식 선은 생략한다.

### 3.2 통합 2D 레이어드 씬 (`src/scene.rs`)
Schematic과 Physical Layout이 동일한 `Scene` 구조를 사용한다.

- **좌표계**: `f64` 월드 좌표계 (Schematic: 논리 그리드 단위, Layout: 마이크로미터 또는 DBU 정규화 좌표).
- **레이어 (`Layer`)**:
  - `id: LayerId`, `name: String`, `z_order: i32`, `visible: bool`, `color: Rgba` (Phase 2~4에서 `opacity`, `fill_pattern` 추가).
  - **Schematic 기본 레이어 (Phase 1)**: `Blocks`, `Buses`, `Wires`, `Ports`, `Labels`.
  - **Physical Layout 기본 레이어 (Phase 3~4)**: `DieBoundary`, `Active/Diff`, `Poly`, `Contact`, `StdCells`, `Metal1`, `Via1`, `Metal2`, `Via2`, `Metal3`, `Pins`, `Labels`.
- **프리미티브 (`Primitive`)**:
  - Phase 1: `Rect`, `Polyline { points, width, is_bus }`, `Marker { pos, kind }` (Junction/Arrow/PortPin), `Label { pos, text, anchor }`.
  - Phase 2 추가: `Symbol { bounds, kind }` (AND/OR/XOR/NOT/MUX/DFF 등).
  - Phase 3~4 추가: `Polygon { points }`, `MarkerKind::Via`.
- **뷰포트 필터링 & 공간 인덱스**:
  - **Phase 1**: 각 프리미티브의 AABB가 현재 카메라 뷰포트와 교차하는지 선형 검사로 걸러 그린다.
  - **Phase 4 (또는 구조도 병목 실측 시)**: `rstar::RTree` 공간 인덱스와 줌 배율 기반 LOD(화면상 1px 미만 도형 생략)를 도입한다.

---

## 4. 기능 명세

### 4.1 CLI 인터페이스
```bash
# Phase 1: 통합 TUI 실행 (.v/.sv → Schematic) 및 기본 SVG 내보내기
sililand top.v sub/*.v [--top MODULE] [-I DIR]... [-D NAME[=VAL]]...
sililand export design.v -o schematic.svg [--top MODULE] [--theme dark|light]

# Phase 2 추가: Yosys 게이트 회로도, 멀티 서피스, 플로터 SVG, 파일 감시
sililand schematic design.v [--top MODULE] [--yosys] [--surface auto|box|braille|halfblock|kitty|sixel] [--watch]
sililand export design.v -o schematic.svg [--theme dark|light|plotter]

# Phase 3 추가: 내장 미니 P&R 실행 및 라이브 애니메이션
sililand pnr design.v [--top MODULE] [--animate] [--seed 42]
sililand export design.v -o pnr.svg --mode pnr [--theme dark|light|plotter]

# Phase 4 추가: 물리 레이아웃 뷰어 (GDSII / DEF+LEF)
sililand layout chip.gds [--pdk sky130|sg13g2|generic]
sililand layout chip.def --lef cells.lef
sililand export chip.gds -o layout.svg [--layers metal1,metal2,via1] [--theme dark|light|plotter]
```

### 4.2 Schematic Mode (구조도 & 회로도)
1. **Pure Rust Verilog/SV 프론트엔드 (Phase 1)**
   - 단일 파서 `sv-parser`를 사용해 외부 도구 없이 `.v`/`.sv` 파일을 읽는다.
   - 다중 파일 입력과 디렉터리 스캔을 지원하며, 인스턴스화되지 않은 모듈을 Top 후보로 자동 추정한다(`--top`으로 지정 가능).
   - `-I`, `-D` 옵션으로 `include`와 매크로를 해석한다(`03_uart_multi/` 픽스처로 검증).
   - **추출 대상**: 모듈 선언, ANSI/Non-ANSI 포트 및 비트폭(`BitRange`), 파라미터, 서브모듈 인스턴스화(Named `.port(sig)` 및 Positional 매핑), `wire`/`logic`/`reg` 선언, 슬라이스/결합식(`{a, b}`), `assign` 연속 할당.
   - **진단 및 외부 IP 처리**: 정의가 없는 서브모듈은 `BlackBox`로 등록해 연결을 유지한다. 일부 파일에 문법 오류가 있으면 해당 파일 경로·라인 진단을 수집하고 읽힌 모듈을 계속 표시한다. 읽을 수 있는 모듈이 하나도 없으면 파일과 오류 위치를 stderr에 출력하고 비정상 종료한다.
2. **자동 배치 & 직교 배선 (`src/schematic/`)**
   - **Sugiyama 계층 배치**: Top 모듈의 입력 포트는 좌측, 출력 포트는 우측에 배치하고 내부 인스턴스는 신호 흐름(좌→우)에 따라 위상 정렬 기반 열(Column)에 배치한다. 피드백 루프(Cycle)는 역방향 엣지로 탐지해 상단/하단 외곽 채널로 우회한다.
   - **교차 최소화**: Barycenter 휴리스틱으로 열 내 블록 순서와 블록 내 포트 순서를 정렬한다.
   - **직교 채널 라우팅**: 열 사이 채널에 수직 트랙을 할당해 배선 겹침을 피하고, 분기점에는 정션(`●`/`┼`), 비연결 교차점에는 브리지/색상 구분을 적용한다.
   - **버스 vs 단일 비트**: 1-bit 신호는 단일선(`─`/`│`), 멀티비트 버스(`[31:0]`)는 이중선(`═`/`║`)과 비트폭 라벨로 표시한다.
3. **계층 탐색**
   - 좌측 Hierarchy Tree에서 모듈을 선택하거나, 캔버스에서 서브모듈 블록을 선택한 뒤 `Enter`로 하위 계층에 들어간다.
   - 상단 Breadcrumb(`top > core > alu`) 표시 및 `Backspace`로 상위 계층 복귀.
4. **게이트 레벨 확장 (Phase 2 — Yosys JSON)**
   - `yosys -p "read_verilog ...; prep; write_json ..."` 출력 JSON을 읽어 게이트(`AND`/`OR`/`XOR`/`NOT`), `MUX`, `DFF`, `ADDER`, `MEM` 심볼을 렌더링한다.

### 4.3 Physical Layout Mode (Phase 3~5)
1. **내장 경량 미니 P&R (`src/pnr/`, Phase 3)**
   - 외부 PDK 없이 가상 표준 셀 라이브러리(고정 높이 Row 기반 `INV`, `NAND2`, `NOR2`, `XOR2`, `MUX2`, `DFF`, `BLOCK`)로 매핑한다.
   - **Floorplan**: 목표 Utilization(기본 60%)에 맞춰 Die/Core 영역, Standard Cell Row, 외곽 I/O 핀을 배치한다.
   - **Placement**: 초기 배치(Force-Directed) + Row Legalization 후 **Simulated Annealing**으로 HPWL을 최소화하는 단일 기본 경로를 제공한다. 각 Epoch 스냅샷을 채널로 보내 TUI에서 라이브 애니메이션으로 재생한다.
   - **Routing**: 2~3개 메탈 레이어(M1 수평 선호, M2 수직 선호, M3 전역 우회 + Via) 그리드에서 **A* Maze Routing + Rip-up & Reroute**를 수행하고, 생성된 셀·배선에 원본 `DesignRef`를 그대로 보존한다.
   - **재생 컨트롤**: `Space`(재생/일시정지), `.`(단일 스텝), `r`(재실행), `[`/`]`(속도 조절), `h`(Congestion 히트맵 토글).
2. **실제 GDSII / DEF / LEF 뷰어 (`src/phys/`, Phase 4)**
   - `gds21`으로 바이너리 `.gds`를 읽고, 순수 Rust 파서로 `.def`/`.lef`를 읽는다.
   - **지연 인스턴싱**: GDSII의 반복 셀 참조(`SREF`, `AREF`)를 평탄화하지 않고 계층 바운딩 박스로 컬링한 뒤 가시 영역만 전개한다.
   - **PDK 레이어 프리셋**: `SKY130`, `IHP SG13G2`, `Generic CMOS` 기본 색상·레이어 매핑을 TOML 설정으로 제공한다.
   - **OpenROAD / LibreLane 실행기 (Phase 5)**: 로컬에 툴체인이 설치된 경우 백그라운드에서 실행하고 Floorplan → Place → CTS → Route 단계별 DEF 스냅샷을 로드한다.
3. **Schematic ↔ Layout Cross-Probing (Phase 3~4)**
   - `v` 키로 `Schematic` / `Layout` / `Split View(좌: Schematic, 우: Layout)`를 전환한다.
   - **대응 근거**:
     - Phase 3(내장 미니 P&R)은 생성 시점부터 물리 셀과 배선에 원본 `DesignRef`를 직접 부여한다.
     - Phase 4(외부 DEF/GDS + RTL 동시 열기)는 DEF의 컴포넌트·넷 이름과 RTL 계층 경로·넷 이름을 매칭하는 인덱스(`CrossProbeMap`)를 구성하고, 대응 관계가 확인된 샘플 픽스처로 양방향 선택과 `c` 키 카메라 포커스를 검증한다.

### 4.4 멀티 서피스 출력
Phase 1에서는 `render_box(&Scene, &Camera, ...)`와 `export_svg(&Scene, ...)` 두 함수가 같은 `Scene`을 공유한다. Phase 2에서 두 번째 대화형 서피스를 추가할 때 공통 연산을 `RenderSurface` 트레이트로 추출한다.

| 서피스 | 도입 시점 | 해상도 (셀당) | 주요 용도 및 실행 환경 |
|---|---|---|---|
| **Box-Drawing (`box`)** | Phase 1 | 1×1 문자 + UTF-8 선문자 | Schematic 기본 모드. UTF-8 선문자로 블록·버스를 표시하며 SSH 세션에서 그래픽 프로토콜 없이 열린다. |
| **SVG Export (`svg`)** | Phase 1 (플로터: Phase 2) | 벡터 | 문서화·포스터·펜 플로터 출력(`--theme dark\|light\|plotter`) |
| **Braille (`braille`)** | Phase 2 | 2×4 서브픽셀 (`⠀`~`⣿`) | 줌아웃 Schematic, 고밀도 와이어프레임·레이아웃 윤곽, 미니맵 |
| **Half-Block (`halfblock`)** | Phase 2 | 1×2 듀얼 RGB (`▀`/`▄`) | 다층 메탈 알파 블렌딩 폴리곤 레이아웃 (TrueColor 터미널) |
| **Graphics (`kitty` / `sixel`)** | Phase 2 | 네이티브 픽셀 (`tiny-skia`) | 픽셀 정밀도의 레이아웃·안티앨리어싱 회로도 (Kitty/Ghostty/WezTerm/Foot/iTerm2 등) |

- **서피스 선택 및 실패 규칙 (Phase 2)**:
  - `--surface auto`(기본값): 터미널 환경(`TMUX`/`TERM`/기능 쿼리)으로 그래픽 지원 여부를 감지하고, 감지 실패 시 `box`로 연다.
  - `--surface kitty` 또는 `--surface sixel`을 사용자가 명시했는데 현재 터미널에서 사용할 수 없으면, 다른 화면으로 대체하지 않고 실패 원인과 `--surface box` 실행 명령을 안내한다.
  - 실행 중 `g` 키로 지원되는 서피스를 순환 전환한다.
- **플로터 SVG (`--theme plotter`, Phase 2)**: 채우기 대신 레이어별 해칭과 단일 스트로크 윤곽선을 생성하고, 상위 블록이 하위 선을 가리는 마스크 처리를 적용한다.

### 4.5 TUI 레이아웃 및 키바인딩
```text
┌─ sililand ─ [Schematic] top > core > alu ─────────────── Surface: Box ── Zoom: 120% ─┐
│ Hierarchy / Layers │                                           │ Inspector / Info    │
│ ▾ top              │    ┌──────────┐       ╔═════════╗         │ Selected: u_alu     │
│   ▸ u_fetch        │ ──▶│ u_decode │══[32]═▶║  u_alu  ║──[32]──▶│ Type: alu_32bit     │
│   ▾ u_core         │    └──────────┘       ╚═════════╝         │ Ports: 5 in / 2 out │
│     • u_alu  ◀     │          │                 ▲              │ Nets: 14 connected  │
│     • u_regfile    │          └──── ctrl[3:0] ──┘              │                     │
│                    │                                           │ (Phase 2: Minimap)  │
│ [1]■ Blocks        │                                           │                     │
│ [2]■ Buses         │                                           │                     │
├────────────────────┴───────────────────────────────────────────┴─────────────────────┤
│ hjkl:Pan  +/-:Zoom  Enter:Dive  /:Search  e:SVG  1-9:Layers  ?:Help  q:Quit          │
└──────────────────────────────────────────────────────────────────────────────────────┘
```

#### 키바인딩
- **네비게이션 (Phase 1)**: `h/j/k/l` 또는 화살표(팬 — `k`는 위로 팬 전용), `H/J/K/L`(고속 팬), `+`/`=` / `-` 또는 마우스 휠(줌), `f`(Fit to view), 마우스 좌클릭 선택 / 드래그 팬.
- **계층 & 선택 (Phase 1)**: `Enter`(서브모듈 드릴다운), `Backspace`/`u`(상위 계층), `n`/`N`(선택 Net의 드라이버/로드 이동), `Tab`(패널 포커스 이동).
- **검색 & 출력 (Phase 1)**: `/`(모듈·인스턴스·넷 검색), `1`~`9`(레이어 토글), `e`(현재 뷰 SVG 저장), `?`(도움말), `q`(종료).
- **확장 뷰 (Phase 2~4)**: `g`(렌더 서피스 전환, Phase 2), `m`(미니맵 토글, Phase 2), `Space`/`.`/`r`/`[`/`]`/`h`(P&R 애니메이션 제어 및 히트맵, Phase 3), `v`/`c`/`d`(Split View / Cross-Probe 센터링 / 거리 측정, Phase 4).

---

## 5. 비기능 요구사항 및 단계별 검증 기준

| 항목 | 적용 단계 | 기준 |
|---|---|---|
| **결정론 (Determinism)** | Phase 1~ | 동일 입력 파일 및 시드(`--seed`)에 대해 동일한 배치·배선·SVG 출력 생성 |
| **Phase 1 응답성 기록** | Phase 1 | `04_rv32i_mini/` 파싱·배치·첫 프레임 렌더링 실측 시간을 벤치마크/테스트 로그에 기록 |
| **대형 레이아웃 성능** | Phase 4~ | 100k+ 폴리곤 GDSII/DEF 샘플 팬/줌 시 **≥ 30 FPS**, 로딩 RSS **< 250MB** (지연 인스턴싱 + R-tree/LOD 적용) |
| **이식성** | Phase 1~ | Linux(x86_64/aarch64), macOS. SSH 환경에서 그래픽 프로토콜 없이 `box` 모드로 실행 가능 |
| **코드 품질** | Phase 1~ | `#![deny(unsafe_code)]`, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` 통과 |

---

## 6. 기술적 리스크 및 대응 전략

1. **SystemVerilog 전처리 및 문법 오류**
   - *리스크*: 현업 RTL에는 `` `include ``/`` `define `` 매크로나 미완성 문법이 섞여 있다.
   - *대응*: `sv-parser`로 `03_uart_multi/` 수준의 include와 매크로를 `-I`/`-D`로 해석한다. 파일을 읽지 못하거나 문법 오류가 나면 해당 파일 경로와 진단 위치를 표시하고, 읽힌 나머지 모듈은 계속 표시한다.
2. **직교 배선의 시각적 밀집**
   - *리스크*: 포트와 연결이 많아지면 선이 겹쳐 신호 추적이 어려워진다.
   - *대응*: Phase 1에서 Net 선택 시 연결된 전체 경로를 강조하고 나머지를 흐리게(Dim) 표시한다. 실제 도면에서 클럭/리셋 선 때문에 가독성이 떨어지는 사례가 확인되면 별도 단축키(`k` 제외)로 전역선 접기를 추가한다.
3. **터미널 그래픽 프로토콜 호환성 (Phase 2)**
   - *리스크*: tmux/SSH 환경에서는 Kitty/Sixel 패스스루가 꺼져 있어 화면이 깨질 수 있다.
   - *대응*: `--surface auto`는 `TMUX`/`TERM` 환경을 검사해 불확실하면 `box`로 연다. 사용자가 `--surface kitty|sixel`을 명시했는데 지원되지 않으면 실패 원인과 `--surface box` 명령을 출력하고 종료한다.
4. **대규모 GDSII 계층 전개 (Phase 4)**
   - *리스크*: 칩 전체 GDSII를 평탄화하면 메모리가 폭증한다.
   - *대응*: 셀 정의별 로컬 R-tree를 두고 뷰포트와 교차하는 인스턴스만 재귀 전개하며, 화면상 1px 미만 셀은 바운딩 박스(LOD)로 대체한다.

---

## 7. 핵심 외부 크레이트 선정 (도입 시점별)

| 도입 시점 | 역할 | 크레이트 | 선정 이유 |
|---|---|---|---|
| **Phase 1** | Verilog/SV 파싱 | `sv-parser` | Pure Rust, IEEE 1800-2017 및 전처리기 지원 |
| **Phase 1** | 그래프 알고리즘 | `petgraph` | 계층 DAG, 순환 탐지, 위상 정렬 |
| **Phase 1** | TUI & CLI | `ratatui`, `crossterm`, `clap` | 표준 Rust TUI·터미널 이벤트·CLI 파서 |
| **Phase 1** | 문자열 & 에러 | `smol_str`, `thiserror`, `anyhow` | 식별자 메모리 절감 및 명확한 오류 전파 |
| **Phase 2** | Yosys JSON & 감시 | `serde`, `serde_json`, `notify` | Yosys 넷리스트 로딩 및 `--watch` 리로드 |
| **Phase 2** | 고해상도 터미널 출력 | `tiny-skia`, `ratatui-image` | Pure Rust CPU 래스터라이저 + Kitty/Sixel 프로토콜 |
| **Phase 4** | 공간 인덱스 & GDSII & 설정 | `rstar`, `gds21`, `toml` | 100k+ 폴리곤 R*-tree, Pure Rust GDSII 리더, PDK 프리셋 |
