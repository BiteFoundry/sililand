# `sililand` Phase 2 구현 계획서 (v2.0)

본 문서는 [SPEC.md](./SPEC.md)와 [PLAN.md](./PLAN.md)의 **Phase 2 (Yosys 게이트 회로도 · 멀티 서피스 · 플로터 SVG · `--watch`)** 상세 실행 계획서다.  
[REVIEW_PHASE2.md](./REVIEW_PHASE2.md)의 실제 Phase 1 코드 대조 검수 결과 10건을 모두 반영했다.

- **문서 버전**: v2.0 (`REVIEW_PHASE2.md` 반영)
- **기준 커밋**: `main` (`f31e469`, 38 tests passing)
- **목표 (Goal)**: Yosys JSON 게이트/RTL 회로도, 4종 대화형 터미널 서피스(`Box`, `Braille`, `HalfBlock`, `Kitty`/`Sixel`), Braille 미니맵, `--watch` 핫 리로드, `drawland` 스타일 플로터 SVG를 `sililand`에 통합한다.
- **규모 예산 (Size)**: 테스트 제외 코어 추정은 트랙 A/B/C/D 각각 **350 / 750 / 250 / 300줄** (합계 약 1,650줄). 변경량이 할당 코어의 3배에 닿으면 멈추고 줄일 부분과 필수 동작을 보고한다.
- **완료 조건 (Done when)**:
  1. `fixtures/yosys/{01_alu_gates.json, 02_counter_rtl.json}`을 외부 `yosys` 바이너리 없이 열어 게이트 심볼 회로도를 표시한다.
  2. TUI에서 `g` 키로 `Box → Braille → HalfBlock`(및 지원 터미널에서 `Kitty`/`Sixel`)를 전환하고, `m` 키로 우측 하단 Braille 미니맵을 토글한다.
  3. 터미널 기능은 시작 시 한 번 조회해 공유한다. `--surface auto`는 미지원/tmux 환경에서 `box`로 열고, `--surface kitty|sixel` 명시 실패 시 원인과 `--surface box` 실행 명령을 출력하고 종료한다.
  4. `sililand export ... --theme plotter`가 해칭·단선 스트로크·블록 숨은선 제거가 적용된 유효한 SVG를 출력한다.
  5. `--watch` 모드에서 `.v`/`.json` 파일 저장 시 키 입력 없이 자동 리로드하며 카메라 위치를 유지한다(문법 오류 진단 시 직전 씬·카메라 유지).
  6. `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`가 경고 없이 통과한다.

---

## 1. Phase 2.0 공통 계약 선행 작업 (Orchestrator)

공유 타입과 그 타입을 열거하는 기존 분기를 한 커밋에서 함께 빌드해 `main`이 깨지지 않게 한 뒤 Wave 1 병렬 트랙을 분기한다.

1. **`Cargo.toml` 의존성 추가 (오케스트레이터 단독 관리)**:
   - `serde = { version = "1.0", features = ["derive"] }`
   - `serde_json = "1.0"`
   - `notify = "9.0"`
   - `tiny-skia = "0.12"`
   - `image = { version = "0.25", default-features = false }`
   - `ratatui-image = { version = "12.0", default-features = false, features = ["crossterm"] }`
2. **`src/ir.rs` 확장 (`Copy` 유지)**:
   - `GateKind` (`#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]`): `And`, `Or`, `Xor`, `Not`, `Mux`, `Dff`, `Add`, `Sub`, `Eq`, `Mem`, `Other` *(값 없는 유닛 variant로 유지하여 `ModuleKind: Copy` 보존; 원래 셀 타입명은 `Instance::module_name`에 보존됨)*
   - `ModuleKind::PrimitiveGate(GateKind)` 추가 + `ModuleKind::is_leaf(self) -> bool` (`BlackBox`와 `PrimitiveGate`는 내부 드릴다운 불가)
3. **`src/scene.rs` 확장 (`Layer: Eq` 유지)**:
   - `Layer.opacity`는 Phase 2에 불투명도 UI가 없으므로 추가하지 않고 Phase 4로 지연한다(Half-block 합성은 기존 `Rgba.a` 활용).
   - `Primitive::Symbol { min: Point, max: Point, kind: GateKind, pin_ys_left: Vec<f64>, pin_ys_right: Vec<f64>, stroke: Rgba, fill: Option<Rgba> }` 추가 (`bounds()`/`hits()` 포함). `pin_ys_left`/`pin_ys_right`는 좌·우 경계의 핀 접속 y좌표로, 기울어진 게이트(MUX/OR/XOR/NOT) 렌더링 시 경계에서 실제 윤곽까지 짧은 핀 선을 잇는 데 사용한다.
4. **기존 소비자 분기 동시 반영 (컴파일 보장)**:
   - `src/render/box_tui.rs`, `src/export/svg.rs`, `src/schematic/mod.rs`, `src/tui/app.rs`에서 새 `ModuleKind::PrimitiveGate`와 `Primitive::Symbol` 분기를 실제 동작하는 기본 형태로 연결해 `cargo clippy`·`cargo test`가 즉시 통과하도록 한다.
5. **`src/render/mod.rs` 서피스 계약**:
   - `SurfaceKind { Box, Braille, HalfBlock, Kitty, Sixel }`
   - `SurfaceArg { Auto, Box, Braille, HalfBlock, Kitty, Sixel }`
   - `RenderSurface` 트레이트 (`fn kind(&self) -> SurfaceKind; fn render(&mut self, scene: &Scene, camera: &Camera, highlight: Option<DesignRef>, area: Rect, buf: &mut Buffer);`)
6. **Phase 2 테스트 픽스처 (`fixtures/yosys/`)**:
   - `01_alu_gates.json`: Yosys 표준 JSON(`creator`, `modules`, `ports`, `cells`, `netnames`), `$and`/`$or`/`$xor`/`$not`/`$mux`/`$add`/`$eq`/`$dff` 셀, 포트·넷 별칭, 상수 비트(`"0"`, `"1"`), 멀티비트 버스.
   - `02_counter_rtl.json`: Top → 서브모듈 인스턴스 + 내부 `$dff`/`$add`/`$mux`/`$eq` 게이트 계층.

---

## 2. 병렬 실행 계획 (Wave 1 → Wave 2)

P2.0 커밋 이후 A는 입력·배치, B는 터미널 서피스, C는 SVG, D는 CLI·TUI를 맡는다.

### Wave 1: 3개 독립 worktree 병렬 구현 (`claude-opus-5-5`, `xhigh`)

| 워커 / 브랜치 | 소유 파일 | 목표 및 핵심 구현 | Core 예산 |
|---|---|---|---|
| **Track A (`claude-yosys`)**<br>`feat/p2-yosys` | `src/yosys.rs`<br>`src/schematic/mod.rs`<br>`tests/yosys_netlist.rs` | **M2.1 Yosys JSON 로더 & 게이트 심볼 배치**<br>• Yosys JSON → `ir::Design`: 모듈 내 **정수 비트 ID**로 연결을 맞추고, 포트와 동명 넷의 연결을 보존한다. `port_directions`로 셀 핀 방향을 정확히 채우고, 상수(`"0"`/`"1"`/`"x"`/`"z"`)와 부분 선택을 포함한 순서 있는 `PortConn.expr`를 보존한다.<br>• Top 모듈이 반드시 1개 이상 반환되도록 검증(비어 있으면 오류).<br>• `$and`/`$or`/`$xor`/`$not`/`$mux`/`$dff`/`$sdff`/`$adff`/`$add`/`$sub`/`$eq`/`$mem*` → `ModuleKind::PrimitiveGate(GateKind)` 매핑(그 외는 `GateKind::Other`, 원래 셀명은 `module_name` 유지).<br>• `run_yosys_verilog(opts)`: 공백 포함 경로·정의를 인수 경계에 맞게 전달해 임시 JSON 생성 후 파싱하고 자신이 만든 임시 파일만 삭제. `yosys` 미설치/실패 시 한 번에 명확한 오류 반환(순수 Rust 파서로 대체하지 않음).<br>• `schematic/mod.rs`: `PrimitiveGate` 인스턴스는 `Primitive::Symbol`(좌·우 핀 접속 y좌표 포함)을 방출하고 기존 핀 배치·직교 라우팅·`DesignRef::Instance`를 유지. | ~350줄 |
| **Track B (`claude-surfaces`)**<br>`feat/p2-surfaces` | `src/render/*`<br>`tests/render_surfaces.rs` | **M2.2 멀티 서피스 & Braille 미니맵**<br>• 카메라 뷰포트는 캔버스 셀 크기로 계산하며, Braille `2×4`·Half-block `1×2`·그래픽 셀당 픽셀 배율은 그릴 때만 적용한다(같은 셀 클릭 = 같은 인스턴스 선택).<br>• `BoxSurface`: 기존 `render_box` 래핑 + `Primitive::Symbol`에 게이트 기호(`&`, `≥1`, `=1`, `~`, `MUX`, `DFF`, `+`, `-`, `==`, `MEM`) 표시.<br>• `BrailleSurface` (`2×4`): Bresenham 직선·사각형·게이트 외곽·마커·TrueColor·하이라이트/디밍.<br>• `HalfBlockSurface` (`1×2` `▀`/`▄`): `2H×W` RGBA 버퍼에 `Rgba.a` 알파 블렌딩 후 출력.<br>• `raster.rs` (`tiny-skia`) + `gfx.rs` (`ratatui-image`): `Scene`을 RGBA로 매 프레임 래스터화(프레임 캐시 지연) → `Kitty`/`Sixel` 출력. 게이트 외곽(AND/OR/XOR/NOT/MUX/DFF 등) + 경계에서 윤곽까지 짧은 핀 선 연결 + 설치 불필요 내장 글리프로 두 픽스처의 인스턴스명·핀명·버스 폭 판독 가능(지원 밖 문자 `?`).<br>• `TerminalCaps::probe()`로 시작 시 한 번만 기능 조회. `Auto`는 tmux/미지원 시 `Box`; 명시적 `Kitty`/`Sixel`은 프로토콜 가용성에 따라 열거나 원인과 `--surface box` 안내.<br>• `render_minimap`: 전체 씬 Braille 축소도 + 현재 `Camera::viewport_aabb` 강조 사각형. | ~750줄 |
| **Track C (`claude-plotter-svg`)**<br>`feat/p2-plotter-svg` | `src/export/svg.rs`<br>`tests/svg_plotter.rs` | **M2.3 게이트 SVG 심볼 & 플로터 SVG**<br>• `SvgTheme::Plotter` 추가.<br>• `Dark`/`Light`/`Plotter` 전 테마에서 `Primitive::Symbol`을 표준 게이트 경로(AND/OR/XOR/NOT/MUX/DFF/ADD/SUB/EQ/MEM)로 렌더링하고, 경계에서 기울어진 윤곽까지 짧은 핀 선을 연결.<br>• **플로터 모드 (`--theme plotter`)**: 흰 배경, 단선 스트로크, 보이는 블록/심볼 경계를 먼저 수집해 버스·와이어의 **내부 구간만 클리핑**(Liang–Barsky, 핀 끝점 보존; 블록 레이어를 숨기면 전체 선 복원), 게이트/블록 윤곽 내부 45°/크로스해치 선 생성. | ~250줄 |

### Wave 2: 통합 CLI · TUI · `--watch` (`claude-opus-5-5`, `xhigh`)

Wave 1 3개 브랜치를 `main`에 병합하고 `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test` 통과 후 실행한다.

| 워커 | 소유 파일 | 목표 및 핵심 구현 | Core 예산 |
|---|---|---|---|
| **Track D (`claude-phase2-tui`)**<br>`main` | `src/main.rs`<br>`src/tui/*`<br>`tests/phase2_integration.rs` | **M2.4 통합 CLI · 서피스 전환 · 미니맵 · `--watch`**<br>• `main.rs`: 기본 명령·`schematic`·`export`가 동일한 입력 선택기(`LoadConfig`: `.json` 자동 감지, `--yosys`, `--top`, `-I`, `-D`)를 사용. `--surface auto\|box\|braille\|halfblock\|kitty\|sixel`, `--watch`, `export --theme dark\|light\|plotter` 추가.<br>• `tui/`: 시작 시 `TerminalCaps::probe()` 1회 실행 결과를 `Auto` 해석과 `g` 전환이 공유. 상단 바에 활성 서피스 표시, 우측 하단 Braille 미니맵(`m` 토글), `PrimitiveGate`는 캔버스·트리·검색에서 리프 노드로 취급(드릴다운 차단). `e` 저장 시 Yosys 모듈명(`$`, `/` 등)을 안전한 단일 파일명으로 변환.<br>• `--watch`: `LoadConfig` 보관 + `notify` 워처 채널 + `event::poll`(100ms) 루프로 키 입력 없이 갱신. 같은 디렉터리의 `.svg` 쓰기는 무시. 리로드 시 **파일 파싱 진단이 1건이라도 있거나 오류면 직전 씬·카메라 유지**하고 상태바에 원인 표시. 깨끗한 파싱 성공 시 인스턴스 **이름 경로**로 현재 계층을 다시 찾고(사라진 경우에만 새 Top 복귀), 오래된 숫자 ID 기반 선택·검색을 초기화하며 기존 `Camera`를 유지(`canvas != self.canvas` 자동 `fit()` 회피).<br>• `tests/phase2_integration.rs`: Yosys JSON 픽스처 2종 E2E, `g`/`m` 전환 스냅샷, 명시적 `--surface kitty` 비지원 오류 검증, `--watch` 정상 수정 → 문법 오류 → 복구 수정 흐름(카메라 유지 확인), CLI `export --theme plotter` 검증. | ~300줄 |

---

## 3. 가드 목록 (Added Guards)

| Guard | 일반 사용에서 발동하는 조건 | 사용자가 보는 결과 |
|---|---|---|
| `--yosys` 미설치/실패 오류 | `yosys`가 없거나 합성 오류 발생 시 | 순수 Rust 파서로 대체하지 않고 원인과 설치/해결 안내를 출력하고 종료한다 |
| 명시적 `--surface kitty\|sixel` 가용성 검사 | 미지원 터미널에서 사용자가 그래픽 서피스를 직접 지정했을 때 | 다른 화면으로 대체하지 않고 원인과 `--surface box` 실행 명령을 안내한다 |
| `--watch` 파싱 오류·진단 시 직전 씬 유지 | 에디터에서 Verilog를 편집·저장하는 중 문법 오류가 발생했을 때 | 직전 구조도와 카메라를 유지한 채 상태바에 오류를 표시한다(Top으로 튕기지 않음) |
| `--watch` 이름 기반 경로 재탐색 & `.svg` 무시 | 리로드 중 인스턴스 순서 변경·삭제 또는 `e`로 SVG 저장 시 | 이름 경로로 같은 서브모듈을 유지(삭제 시에만 Top 복귀)하고, `.svg` 저장으로 무한 리로드되지 않는다 |
| `PrimitiveGate` 드릴다운 차단 & `e` 파일명 안전화 | Yosys 게이트에서 `Enter`를 누르거나 `$`/`/`가 든 모듈명에서 `e`를 누를 때 | 빈 게이트 내부로 들어가지 않고 리프 안내를 띄우며, SVG 파일이 지정 폴더 안에 안전하게 저장된다 |

---

## 4. 의도적으로 뺀 항목과 결과 (Left Out, and the Result)

- **그래픽 프레임 캐시**: 매 프레임 현재 씬을 래스터화한다(`--watch` 변경 시 오래된 그림 잔존 방지). 프레임 지연이 실측되면 씬 교체 때 폐기하는 1프레임 캐시만 추가한다.
- **`Layer.opacity` 필드 및 불투명도 UI**: Phase 2에서는 숫자키(`1`~`9`)로 레이어 켜기/끄기만 제공하며, Half-block 합성은 `Rgba.a`를 사용한다.
- **시스템 폰트 로더 (`fontdue`/`ab_glyph`)**: 그래픽 모드는 설치가 필요 없는 내장 글리프를 사용하며 지원 밖 문자는 `?`로 표시한다.
- **일반 다각형 숨은선 연산**: 플로터 마스킹은 축 정렬 `Rect`/`Symbol` 경계 대비 선분 클리핑만 수행한다(둥근 게이트 모서리 바깥 선도 일부 잘릴 수 있음).
- **Yosys 실행 결과 디스크 캐시**: `--yosys`는 매 실행마다 임시 JSON을 생성하고 종료 시 자신이 만든 파일만 정리한다.
- **tmux 패스스루 강제 우회 플래그**: `--surface auto`는 tmux에서 `box`로 열고, 패스스루 설정 사용자는 `--surface kitty|sixel`로 직접 선택한다.
