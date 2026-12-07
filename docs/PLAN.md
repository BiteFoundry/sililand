# `sililand` 구현 계획서 (Implementation Plan & Roadmap)

본 문서는 [SPEC.md](./SPEC.md) (v2.0)를 **매 단계마다 실행 가능하고 검증 가능한 결과물(Vertical Slice)**이 나오도록 구현하기 위한 실행 계획서다.  
- **문서 버전**: v2.0 (`REVIEW_ANTI_DEFENSIVE.md` 및 `anti-defensive-build` 기준 반영)

---

## 1. 개발 원칙 및 품질 기준

1. **Vertical Slice 우선**: 모든 Phase 종료 시 `cargo run -- ...`으로 실제 동작하는 결과를 터미널에서 확인한다.
2. **단계에 맞는 경계만 유지**: 파서는 `Design`을 만들고 배치기는 `Scene`을 만든다. Phase 1에서는 Box 화면과 SVG 출력이 같은 `Scene`의 포트·선을 그리면 된다. 크레이트 분리, `RenderSurface` 트레이트, R-tree는 실제로 필요한 단계에서 도입한다.
3. **결정론적 테스트 & 골든 스냅샷**:
   - Verilog 파싱 → IR 구조 단위 테스트 (`fixtures/verilog/01~04`)
   - Schematic 배치/배선 좌표 결정론 테스트
   - `ratatui::backend::TestBackend` 기반 Box 화면 스냅샷 테스트
   - SVG 출력 스냅샷 및 XML 유효성 테스트
4. **Rust 품질 게이트**: 매 마일스톤 완료 시 아래 명령을 통과한다.
   ```bash
   cargo fmt --check
   cargo clippy --all-targets -- -D warnings
   cargo test
   ```

---

## 2. 마일스톤 로드맵 요약

| Phase | 목표 | 핵심 산출물 |
|---|---|---|
| **Phase 0** | 단일 크레이트 & 테스트 픽스처 부트스트랩 | `sililand` 단일 바이너리 크레이트, 샘플 `.v` 픽스처 4종, 테스트 골격 |
| **Phase 1 (MVP)** | **Pure Rust Verilog → TUI 구조도(Box) + 기본 SVG** | `.v/.sv` 파싱, 계층/포트/버스 구조도, 팬/줌/드릴다운/검색/강조/SVG |
| **Phase 2** | **게이트 회로도(Yosys) & 멀티 서피스 렌더링** | Yosys JSON 로더, Braille/Half-block, Kitty/Sixel, 플로터 SVG, `--watch` |
| **Phase 3** | **내장 미니 P&R & 실시간 레이아웃 애니메이션** | 가상 표준셀 매핑, 초기 배치 + SA Placement, A* Routing, 라이브 재생 TUI |
| **Phase 4** | **실제 GDSII/DEF 뷰어 & Cross-Probing** | `gds21` + DEF/LEF 로더, R-tree/LOD, 레이어 스택, **Schematic ↔ Layout Split View** |
| **Phase 5** | **OpenROAD/LibreLane 연동 & 릴리스 폴리싱** | 백그라운드 실행기, 100k+ 폴리곤 벤치마크, 문서화, 릴리스 패키징 |

---

## 3. 상세 단계별 실행 계획

### Phase 0: 프로젝트 부트스트랩 (예상: 0.5일)
단일 크레이트 골격과 테스트용 Verilog 픽스처를 준비한다.

- **작업 항목**:
  - [ ] `/home/clouddesk/projects/sililand` Git 초기화 및 단일 바이너리 크레이트 `Cargo.toml` 생성 (`edition = "2024"`).
  - [ ] `src/` 내부 모듈 골격 생성: `main.rs`, `ir.rs`, `verilog.rs`, `schematic/mod.rs`, `scene.rs`, `render/mod.rs`, `export/mod.rs`, `tui/mod.rs`.
  - [ ] 테스트 픽스처 (`fixtures/verilog/`) 작성:
    - `01_counter.v`: 단일 모듈 + 파라미터 + 비트폭 포트
    - `02_alu_hier.v`: Top → Submodule 3개(Decoder, ALU, RegFile) + 버스/단일선/피드백 루프
    - `03_uart_multi/`: 다중 파일 + `` `include `` + `` `define `` 매크로 + BlackBox 인스턴스
    - `04_rv32i_mini/`: 3~4단계 깊이의 계층 구조 (드릴다운·검색·배선 검증용)
- **완료 기준 (DoD)**: `cargo test` 통과, `cargo run -- --help` 실행 가능.

---

### Phase 1: 구조도 MVP — Pure Rust Verilog → TUI Schematic (예상: 1~1.5주)
외부 도구 없이 `.v`/`.sv` 파일만으로 구조도를 탐색하고 SVG로 저장하는 첫 실사용 버전.

#### M1.1: Design IR & Pure Rust Verilog 프론트엔드 (`src/ir.rs`, `src/verilog.rs`)
- [ ] `src/ir.rs`: `Design`, `Module`, `ModuleKind(UserModule | BlackBox)`, `Port`, `Instance`, `Net`, `BitRange`, `HierarchyPath`, `DesignRef(Module | Instance | Port | Net)`, `Diagnostic` 구현 (`Vec` + `u32` Newtype ID).
- [ ] `src/verilog.rs`: `sv-parser` 기반 추출기 구현.
  - 다중 파일/디렉터리 로딩, `-I`(include path), `-D`(macro define) 지원.
  - ANSI / Non-ANSI 포트 선언, 비트 범위(`[31:0]`, `[WIDTH-1:0]`), `wire`/`logic`/`reg` 추출.
  - 서브모듈 인스턴스화(Named `.port(sig)` 및 Positional 매핑), 슬라이스·결합식(`{a, b}`), `assign` 연속 할당 처리.
  - 미정의 모듈은 `BlackBox`로 등록하고, 파싱 실패 파일은 `Diagnostic`으로 수집한 뒤 정상 파싱된 모듈을 계속 반환(모듈이 0개면 오류 반환).
  - Top 모듈 자동 추론 및 `--top` 지정.
- [ ] 단위 테스트: `fixtures/verilog/01~04` 전수의 모듈·포트·넷·인스턴스 수와 연결 무결성 검증.

#### M1.2: 구조도 자동 배치 & 직교 배선 (`src/schematic/`)
- [ ] 모듈 내부 연결 그래프를 `petgraph`로 구성 (입력 포트 → 서브모듈 → 출력 포트).
- [ ] **Sugiyama 계층 배치**:
  - 피드백 루프(Cycle) 탐지 및 역방향 엣지 분리.
  - Longest-path 기반 열(Column) 할당.
  - Barycenter 휴리스틱으로 열 내 블록 순서와 블록 내 포트 순서 정렬.
- [ ] **직교 채널 라우팅**:
  - 열 사이 수직 채널 트랙 할당, 수평 스텁 연결, 분기 정션 계산, 비연결 교차점 구분.
  - 피드백 엣지는 상단/하단 외곽 채널로 우회.
- [ ] 배치/배선 결과를 `scene::Scene`으로 변환. 블록·포트·배선을 선택하면 해당 인스턴스·포트·넷을 찾을 수 있게 `DesignRef`를 달고, 배경과 장식은 생략한다.
- [ ] 결정론 테스트: 동일 입력 두 번 실행 시 모든 좌표·트랙이 동일함을 검증.

#### M1.3: 2D 씬, Box-Drawing 렌더러 & 기본 SVG (`src/scene.rs`, `src/render/box_tui.rs`, `src/export/svg.rs`)
- [ ] `src/scene.rs`: `Layer`, `Primitive(Rect | Polyline | Marker | Label)`, `Aabb`, `Camera`(월드↔스크린 변환, 팬/줌/Fit), 뷰포트 AABB 필터링 및 클릭 히트 테스트.
- [ ] `src/render/box_tui.rs`: `render_box(&Scene, &Camera, ...)` 구현. 유니코드 박스(`┌─┐│└┘`), 단일선(`─│`), 버스 이중선(`═║`), 화살표(`▶◀`), 텍스트 라벨 클리핑, 24-bit TrueColor, 선택 Net 강조 및 나머지 Dimming.
- [ ] `src/export/svg.rs`: `export_svg(&Scene, ...)` 구현 (`sililand export design.v -o out.svg --theme dark|light`), 레이어별 `<g>` 구조 출력.
- [ ] 스냅샷 테스트: `TestBackend` Box 출력 스냅샷 및 SVG XML 유효성/스냅샷 테스트.

#### M1.4: 인터랙티브 TUI 앱 (`src/tui/`, `src/main.rs`)
- [ ] `ratatui` + `crossterm` 메인 루프 및 패널 레이아웃 (좌: Hierarchy Tree + Layer 토글, 중앙: Viewport Canvas, 우: Inspector, 상단: Breadcrumb, 하단: Keybind/Status).
- [ ] 인터랙션 구현:
  - 팬/줌 (`h/j/k/l`, 화살표, `H/J/K/L`, `+/-`, `f` Fit, 마우스 클릭/드래그/휠).
  - 계층 드릴다운 (`Enter`) / 상위 복귀 (`Backspace`/`u`), 사이드바 트리 동기화.
  - 블록/포트/넷 선택 시 연결된 전체 Net 경로 강조 + Inspector 상세 정보(타입, 포트, 연결 넷, 소스 위치) 표시.
  - `/` 검색 모달 (모듈·인스턴스·넷 검색 및 포커스 이동).
  - `1`~`9` 레이어 토글, `e` 현재 뷰 SVG 저장, `?` 단축키 도움말, `q` 종료.
- **Phase 1 완료 기준 (DoD)**:
  - `sililand fixtures/verilog/04_rv32i_mini/`를 열어 하위 인스턴스에 들어갔다 돌아온다.
  - 이름으로 넷을 검색해 연결 경로를 강조하고, 같은 구조도를 SVG로 저장한다.
  - `04_rv32i_mini/` 파싱·배치·첫 프레임 실측 시간을 테스트/노트에 기록한다.

---

### Phase 2: 게이트 회로도(Yosys) & 멀티 서피스 렌더링 (예상: 1.5~2주)

#### M2.1: Yosys JSON 넷리스트 연동 (`src/yosys.rs`)
- [ ] `ModuleKind::PrimitiveGate` 및 `Primitive::Symbol` 추가.
- [ ] Yosys JSON(`modules`, `ports`, `cells`, `netnames`) → `ir::Design` 변환기 구현.
- [ ] `$and`, `$or`, `$xor`, `$not`, `$mux`, `$dff`, `$sdff`, `$add`, `$eq` 심볼 렌더링.
- [ ] `--yosys` 플래그: `yosys` 실행 가능 시 `read_verilog ...; prep -top ...; write_json` 자동 실행(미설치 시 설치 안내와 함께 종료).

#### M2.2: 멀티 서피스 & `RenderSurface` 추출 (`src/render/`)
- [ ] 두 번째 대화형 서피스 도입 시점에 공통 `RenderSurface` 트레이트 추출.
- [ ] **Braille 서피스 (`2×4`)**: Bresenham 직선, 사각형/윤곽선, 줌아웃 회로도 및 우측 하단 미니맵(`m` 토글).
- [ ] **Half-Block 서피스 (`1×2` 듀얼 RGB)**: `▀`/`▄` 알파 블렌딩.
- [ ] **Kitty / Sixel 서피스**: `tiny-skia` CPU 래스터라이저 + `ratatui-image` 출력.
  - `--surface auto`는 지원 여부 감지 실패 시 `box`로 연다.
  - `--surface kitty|sixel` 명시 실패 시 실패 원인과 `--surface box` 명령을 출력한다.
  - `g` 키로 지원 서피스 순환 전환.
- [ ] `--watch` 모드 (`notify` 연동, 파일 저장 시 재파싱 후 카메라 유지 리로드).

#### M2.3: 플로터 SVG (`src/export/svg.rs`)
- [ ] `--theme plotter`: 레이어별 해칭, 단일 스트로크 윤곽선, 상위 블록 마스크(숨은선 제거).
- **Phase 2 완료 기준 (DoD)**: Yosys JSON 샘플 게이트 회로도 표시, 4종 서피스 전환, 플로터 SVG 생성, `--watch` 리로드 확인.

---

### Phase 3: 내장 미니 P&R & 실시간 레이아웃 애니메이션 (예상: 2주)

#### M3.1: 경량 기술 매핑 & Floorplan (`src/pnr/`)
- [ ] `ModuleKind::StdCell`, `DesignRef::PhysicalCell` 추가.
- [ ] 가상 표준 셀 라이브러리(`INV`, `NAND2`, `NOR2`, `XOR2`, `MUX2`, `DFF`, `BLOCK`) 정의 및 `Design` → P&R 넷리스트 매핑.
- [ ] Floorplan 생성: Utilization 기반 Core 크기, Standard Cell Row, 외곽 I/O 핀 배치.

#### M3.2: Placement 엔진 & 라이브 스냅샷
- [ ] 단일 기본 경로: 초기 배치(Force-Directed) + Row Legalization → **Simulated Annealing** 상세 배치 (HPWL + 밀도 페널티, `--seed` 결정론).
- [ ] 백그라운드 스레드에서 채널로 `PnrFrame`(셀 위치, Flyline, 온도/HPWL/Iteration) 스트리밍.

#### M3.3: 다층 그리드 라우팅
- [ ] Metal1(수평 선호) / Metal2(수직 선호) / Metal3(전역 우회) + Via 그리드에서 **A* Maze Routing + Rip-up & Reroute**.
- [ ] 생성된 셀·메탈 배선·Via를 `scene::Scene`으로 변환하며 원본 `DesignRef`를 그대로 유지.

#### M3.4: 라이브 P&R TUI 컨트롤러
- [ ] `Space`(재생/일시정지), `.`(단일 스텝), `[`/`]`(속도), `r`(재실행), `h`(Congestion 히트맵 토글), HPWL Sparkline HUD.
- **Phase 3 완료 기준 (DoD)**: `sililand pnr fixtures/verilog/02_alu_hier.v --animate` 실행 시 배치·배선 과정을 실시간 재생하고, 결과를 레이어드 SVG로 저장한다.

---

### Phase 4: 실제 GDSII / DEF 물리 레이아웃 뷰어 & Cross-Probing (예상: 2주)
*(이 시점에 필요하면 물리 엔진/파서를 별도 워크스페이스 크레이트로 분리한다.)*

#### M4.1: GDSII / DEF / LEF 로더 & 공간 인덱스 (`src/phys/`, `src/scene.rs`)
- [ ] `rstar` R-tree 공간 인덱스 및 줌 배율 기반 LOD(화면상 1px 미만 도형 생략) 도입.
- [ ] `gds21` 기반 GDSII 로더(`Boundary`/`Path`/`SRef`/`ARef`/`Text`) + 계층 지연 인스턴싱.
- [ ] Pure Rust `LEF` / `DEF` 파서 (`DIEAREA`, `COMPONENTS`, `PINS`, `NETS`, `SPECIALNETS`).
- [ ] PDK 레이어 스택 프리셋 (`sky130.toml`, `sg13g2.toml`, `generic.toml`).

#### M4.2: 레이아웃 탐색 UX
- [ ] 숫자키(`1`~`9`) 및 레이어 패널 가시성/불투명도 제어, `d` 키 거리 측정 도구(μm 단위 dx/dy/Manhattan), 셀 계층 깊이 제한.

#### M4.3: Unified Split View & Cross-Probing
- [ ] `v` 키로 `Schematic` / `Layout` / `Split View` 전환.
- [ ] `CrossProbeMap`: Phase 3는 생성 시 보존한 `DesignRef`로 직접 연결하고, Phase 4는 DEF 컴포넌트·넷 이름과 RTL 계층 경로·넷 이름을 매칭한다.
- [ ] 양방향 선택 하이라이트 및 `c` 키 반대편 카메라 자동 센터링.
- **Phase 4 완료 기준 (DoD)**: 100k+ 폴리곤 SKY130 샘플 `.gds`/`.def`를 30 FPS 이상·RSS 250MB 미만으로 팬/줌하고, RTL+DEF 대응 샘플에서 Split View 양방향 선택과 카메라 동기화를 확인한다.

---

### Phase 5: OpenROAD / LibreLane 연동 & 릴리스 폴리싱 (예상: 1~1.5주)
- [ ] 로컬에 설치된 Yosys + OpenROAD/LibreLane을 백그라운드로 실행하고 단계별 DEF 스냅샷 로드.
- [ ] `criterion` 벤치마크(파싱, Sugiyama 배치, 100k+ 폴리곤 컬링·래스터라이징).
- [ ] `README.md`(키바인딩 표, 사용 예시, 스크린샷) 및 정적 바이너리 릴리스 패키징.

---

## 4. Phase 0~1 가드 목록 (Added Guards)

| Guard | 일반 사용에서 발동하는 조건 | 사용자가 보는 결과 |
|---|---|---|
| 파일별 파싱 진단 수집 & 계속 진행 | 다중 Verilog 프로젝트 중 한 파일에 문법 오류나 미해결 include가 있을 때 | 읽힌 모듈 구조도를 먼저 표시하고, 진단 목록에 실패 파일 경로와 라인 번호를 보여준다 |
| 읽힌 모듈 0개 오류 반환 | 잘못된 파일 경로나 전체 파싱 실패로 표시할 모듈이 없을 때 | 원인 파일·라인과 함께 stderr에 오류를 출력하고 비정상 종료한다 |
| 미정의 서브모듈 `BlackBox` 처리 | 외부 IP나 라이브러리 셀 정의 파일 없이 상위 RTL만 열었을 때 | 해당 인스턴스를 `BlackBox` 블록으로 표시하고 포트 연결선을 유지한다 |
| Cycle breaking (피드백 루프 분리) | 상태 머신·파이프라인 등 순환 신호가 있는 일반 RTL을 열 때 | 배치가 무한 루프에 빠지지 않고 역방향 신호가 상단/하단 채널로 우회 표시된다 |

---

## 5. 의도적으로 뺀 항목과 결과 (Left Out, and the Result)

- **초기 7개 워크스페이스 크레이트 분리**: Phase 0~1은 단일 바이너리 크레이트로 시작한다. 사용자 입장에서 실행 파일과 기능 차이는 없다.
- **Phase 1 `rstar` R-tree 및 LOD 컬링**: Phase 1 구조도는 화면 AABB 선형 순회로 그린다. 수천 개 이상 매우 밀집된 구조도에서는 팬/줌이 다소 느려질 수 있으며, 병목이 관측되거나 Phase 4 대형 레이아웃에서 도입한다.
- **Phase 1 `RenderSurface` 공통 트레이트**: Box 렌더러와 SVG 내보내기를 각각 함수로 둔다. Phase 1에서는 차이가 없고, Phase 2에서 두 번째 대화형 서피스를 붙일 때 추출한다.
- **두 번째 Verilog 파서용 `VerilogFrontend` 플러그인 트레이트**: `sv-parser` 단일 경로만 유지한다. `sv-parser`가 해석하지 못하는 비표준 문법 파일은 진단 메시지로 표시되며 자동 폴백 파싱은 되지 않는다.
- **임시 공개 명령 `sililand inspect`**: CLI에서 파서 텍스트 덤프를 뽑는 별도 명령은 없다. 연결 검증은 픽스처 단위 테스트와 구조도 화면에서 확인한다.
- **Phase 1 전역선(`clk`/`rst`) 자동 접기 (`k` 키 충돌 제거)**: `k` 키는 Vim 위로 팬으로만 동작하며, Phase 1에서는 클럭·리셋 배선도 일반 신호와 함께 펼쳐 표시된다(넷 선택 강조로 추적).
- **Phase 3 `--algo sa|force` 선택 플래그**: 미니 P&R은 초기 배치 후 SA 상세 배치 한 경로로 실행된다. 알고리즘 비교 옵션은 제공하지 않는다.
- **명시적 `--surface kitty|sixel` 실패 시 자동 대체 출력**: 사용자가 그래픽 서피스를 명시했는데 터미널이 지원하지 않으면 다른 화면으로 바꾸지 않고 실패 원인과 `--surface box` 명령을 안내한다.

---

## 6. 즉시 착수 가이드 (Phase 0 + M1.1)

1. `/home/clouddesk/projects/sililand`에 Git 저장소와 단일 바이너리 크레이트 `Cargo.toml` + `src/` 모듈 골격 생성.
2. `fixtures/verilog/`에 4종 테스트 픽스처(`01_counter.v`, `02_alu_hier.v`, `03_uart_multi/`, `04_rv32i_mini/`) 작성.
3. `src/ir.rs` + `src/verilog.rs`(`sv-parser`) 구현 및 4종 픽스처 IR 단위 테스트 통과.
4. 바로 M1.2(Sugiyama 배치 + 직교 채널 라우팅)로 진입.
