# Phase P3 계획 독립 검수

## 핵심 판정

**v1.0은 수정 후 착수한다.** P3.0 → A·B·C·D 병렬 → Wave 3.2 순서는 유지한다. 먼저 `FrameContext`의 `Clone` 누락과 `App::pane` 이름 충돌을 고친다. 분기 전에는 C의 `Export` 인자 중복과 Flow의 합성·표시용 top 선택을 정리하고, D의 완료 조건을 P1 공간 인덱스와 실제 DEF 좌표·연결 기준으로 바꾼다. 현재 조건대로면 빌드가 막히고, 셀이 한 행 높이만큼 밀리거나 연결이 빠진 DEF도 개수 검사에 통과한다. (`docs/PHASE_P3_PLAN.md:31-35`, `docs/PHASE_P3_PLAN.md:88-93`)

검수 기준은 `main`의 `99cd741`이다. P0~P3는 작업 트리의 계획서 4개이며 P0~P2 변경은 아직 소스에 없다. 아래에서 **현행**은 이 커밋의 코드와 실행 결과, **병합 후**는 선행 계획의 명시적 변경을 가리킨다. Cargo 메타데이터는 라이브러리 1개·바이너리 1개·통합 테스트 타깃 17개·벤치 1개다. P3의 ‘단일 바이너리·통합 테스트 15종’ 설명을 고치고 공개 trait과 필드 경로 변경을 README에 짧게 남긴다. (`docs/PHASE_P3_PLAN.md:3-7`, `docs/PHASE_P3_PLAN.md:105`, `src/lib.rs:1-10`, `src/main.rs:6-15`)

**기준선 검증**은 Windows에서 `cargo fmt --check`, `cargo clippy --locked --offline --all-targets -- -D warnings`, `cargo test --locked --offline`, `cargo bench --locked --offline --no-run` 모두 통과했다. 테스트 174개 성공, 기존 `#[ignore]` 2개다. `flow_runner`는 `#![cfg(unix)]`로 실행 0건이다. P0의 Windows 모의 실행기 반영 후에는 해당 타깃에서 실제 실행된 테스트 이름과 수를 확인한다. 성능 수치는 P3 병합 시점에 측정한다. (`tests/phys_gds.rs:213-216`, `tests/yosys_netlist.rs:553-554`, `tests/flow_runner.rs:1-4`, `docs/PHASE_P0_PLAN.md:161`)

## 착수 전에 고칠 항목

### P3.0 · 렌더 계약

1. **10은 파일 수다. 직접 호출 6곳, 구현 5개, trait 선언 1개를 분리해 인계한다.** 현재 열거한 10개 파일에 누락은 없다. 계획 표의 `#[derive(Default, Copy, PartialEq, Eq)]`를 그대로 쓰면 `Copy`의 선행 조건인 `Clone`이 빠진다. `rustc --edition 2024` 최소 예제에서 E0277을 재현했다. `src/render/mod.rs`에 `pub struct FrameContext`를 직접 두고 `Clone`을 함께 파생하면 `sililand::render::FrameContext`가 된다. 같은 모듈에서 재수출할 필요가 없다. (`docs/PHASE_P3_PLAN.md:47-49`, `docs/PHASE_P3_PLAN.md:88`, `docs/PHASE_P3_PLAN.md:144`)

| 전환 대상 | 현행 위치와 처리 |
|---|---|
| trait·구현 | `src/render/mod.rs:58-76`의 계약과 Box `:82-96`, `src/render/braille.rs:75-89`, `src/render/halfblock.rs:46-65`, `src/render/gfx.rs:80-106`, `src/tui/app.rs:1241-1259`의 `Spy`. 텍스트 3종은 문맥을 소비하지 않아도 된다. `Spy`는 `render`에서 받은 쌍을 기록하고 생성부 `src/tui/app.rs:1273`도 정리한다. |
| TUI 2곳 | `src/tui/view.rs:109`와 `src/tui/view.rs:121`에 좌우 각각의 세대와 모달 상태를 넘긴다. P2에서 대기 문구가 덮는 창은 렌더를 건너뛰며 Split 왼쪽 RTL은 계속 그린다. |
| 테스트 3곳 | `tests/render_surfaces.rs:186`, `tests/phys_hier_perf.rs:750`, `tests/pnr_integration.rs:149`. 보통은 `FrameContext::default()`로 세대 0을 전달한다. Kitty는 `transmits → draw → render` 전체로 문맥을 보내야 한다. `tests/render_surfaces.rs:174-190`, `tests/render_surfaces.rs:662-690`의 setter만 지우면 항상 미스로 측정된다. |
| 벤치 1곳 | `benches/sililand_bench.rs:316-319`. P1의 스크래치를 쓰는 `HalfBlockSurface::default()`는 버퍼처럼 `b.iter` 밖에서 한 번 만들고 반복 안에서 `render`만 호출한다. `rasterize_scene`과 미니맵은 자체 시그니처를 유지한다. (`docs/PHASE_P1_PLAN.md:63-67`, `docs/PHASE_P1_PLAN.md:231-236`, `src/render/minimap.rs:35-44`) |

2. **P2-B의 캐시 조회와 저장 조건을 분리해 이식한다.** 없앨 것은 `GfxSurface`에 보관한 다음 프레임용 두 값과 생성자·`Debug`·setter다. `GfxFrameKey.scene_gen`, `last`, P2의 `active_kitty_id`와 ID 교체·`Drop` 삭제 경로는 남긴다. 세대 0은 매번 전송한다. 세대가 0이 아니고 키가 같으면 모달 아래에서도 재사용한다. 모달 아래 키가 달라지면 공유 메모리와 새 캐시 저장을 끄고, 가려지지 않은 다음 프레임에서 다시 전송한다. 현행 `cacheable` 하나로 조회와 저장을 함께 막으면 검색어를 한 글자 칠 때마다 이미지가 재전송된다. P2가 갱신한 히트·미스 테스트와 Picker·폰트 보정·Kitty 삭제 테스트를 기준으로 삼는다. (`src/render/gfx.rs:22-44`, `src/render/gfx.rs:46-76`, `src/render/gfx.rs:96-146`, `docs/PHASE_P2_PLAN.md:44`, `docs/PHASE_P2_PLAN.md:70`, `docs/PHASE_P2_PLAN.md:154-155`)

### P3-A · TUI 상태와 분해

3. **기존 `App::pane(focus, title)`과 새 `App::pane(right)`가 충돌한다.** 다른 파일의 `impl App`으로 옮겨도 중복 정의다. 두 시그니처의 최소 예제에서 E0592를 재현했다. 테두리 생성기를 `pane_block`으로 바꾸고 호출 6곳을 갱신한다. 기존 `pane_mut`는 튜플을 돌려주므로 `.0`·`.1`과 구조 분해 호출을 `scene`·`camera`로 함께 전환한다. 형제 모듈에서 호출하는 `receive_flow`, `Ruler::click` 등만 필요한 범위로 열고, `ViewMode`·`SPEEDS_MS`·검색·룰러·세션 타입의 기존 재수출 경로를 유지한다. (`docs/PHASE_P3_PLAN.md:89`, `src/tui/view.rs:181-206`, `src/tui/view.rs:294-299`, `src/tui/view.rs:335`, `src/tui/view.rs:367`, `src/tui/app.rs:72`, `src/tui/app.rs:331`, `src/tui/app.rs:365-371`, `src/tui/app.rs:723-727`, `src/tui/live.rs:178-181`, `src/tui/live.rs:354`, `src/tui/mod.rs:21-22`)

4. **테스트 5개 파일은 맞고 현행 필드 접근은 111곳이다.** `tests/*.rs`에서 `\bapp\s*\.\s*(scene|camera|right_scene|right_camera|phys|xprobe|max_depth|layer_cursor)\b`를 줄바꿈을 포함해 출현 횟수로 세고 각 수신자를 대조했다. `scene`은 30회다. P3의 36회·총 117회와 파일별 추정치를 완료 조건에서 뺀다. (`docs/PHASE_P3_PLAN.md:50-54`, `docs/PHASE_P3_PLAN.md:154-155`)

| 테스트 파일 | scene | camera | right_scene | right_camera | phys | xprobe | max_depth | layer_cursor | 합계 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `tests/flow_runner.rs:163-638` | 1 | 2 | 0 | 5 | 7 | 4 | 0 | 3 | 22 |
| `tests/phase2_integration.rs:186-425` | 3 | 7 | 0 | 0 | 0 | 0 | 0 | 0 | 10 |
| `tests/phase4_integration.rs:64-564` | 11 | 10 | 7 | 4 | 5 | 0 | 3 | 2 | 42 |
| `tests/pnr_integration.rs:280-506` | 12 | 4 | 0 | 0 | 0 | 0 | 0 | 0 | 16 |
| `tests/tui_integration.rs:120-398` | 3 | 18 | 0 | 0 | 0 | 0 | 0 | 0 | 21 |
| **합계** | **30** | **41** | **7** | **9** | **12** | **4** | **3** | **5** | **111** |

`scene/camera`는 `app.left`, `right_scene/right_camera`는 `app.right`, 나머지 4개는 `app.layout` 아래로 이동한다. `tests/flow_runner.rs:546-548`의 대입과 `tests/phase4_integration.rs:564`의 한 줄 두 접근을 보존한다. 내부 단위 테스트도 `src/tui/app.rs:1280-1292`, `src/tui/mod.rs:337-355`에 있다. P2-A·B의 신규 단언까지 병합한 후 다시 검색하고, 기존 테스트 변경은 경로 치환에서 끝낸다. (`docs/PHASE_P2_PLAN.md:69-70`)

5. **P2에서 생긴 상태의 소유자를 정한다.** 현행 `App`은 41필드다. 계획의 좌우 5개씩과 물리 8개를 세 필드로 묶으면 `41 − 10 − 8 + 3 = 26`이다. P2 이후에는 이 수도 달라진다. ‘42→24’와 ‘분기 16곳 이상 제거’는 삭제한다. `left_fitted/right_fitted`와 좌우 `CameraHistory`는 각 `PaneState`로, `last_canvas_right`와 `inspector_cache`·스크롤은 선택 및 포커스를 공유하는 `App`에 둔다. 레이아웃 쿼리 키·오버스캔과 overview는 `LayoutState`에 두고 `next_gen`은 양쪽과 overview가 공유한다. 창마다 세대를 1부터 다시 발급하면 같은 크기의 미니맵에 다른 창의 그림을 재사용할 수 있다. (`src/tui/app.rs:137-202`, `src/tui/app.rs:314-335`, `src/tui/app.rs:671-692`, `src/tui/view.rs:163-176`, `src/render/minimap.rs:45-53`, `docs/PHASE_P1_PLAN.md:236`, `docs/PHASE_P2_PLAN.md:69`)

6. **Flow 단계 이동은 P2의 소유권 이동을 그대로 옮긴다.** 활성 레이아웃은 `app.layout.phys` 한 곳, 비활성 실물은 `FlowStageEntry.layout` 최대 한 곳이다. 현행 `show_stage`의 `expect("a stage off screen keeps its layout")`는 퇴거된 단계를 열 때 깨진다. P2의 LEF·PDK·사용자 레이어 맵으로 재로드한 뒤에만 커서와 실물을 바꾸고 실패하면 현재 단계와 오류를 보여준다. 첫 도착의 fit, 이후 카메라·레이어·선택 보존, 대응표·overview·깊이 갱신을 기존 교체 경로에 둔다. `tick`은 회로도에서도 Flow를 먼저 수신해야 한다. 연결 종료·도구 종료·P&R 재생 처리를 두 세션에 복제하지 않는다. (`src/tui/live.rs:157-205`, `src/tui/live.rs:273-300`, `src/tui/live.rs:438-491`, `tests/flow_runner.rs:394-399`, `tests/flow_runner.rs:600-642`, `docs/PHASE_P2_PLAN.md:57-60`, `docs/PHASE_P2_PLAN.md:156-157`)

### P3-B · 게이트와 마커

7. **공유할 수치와 백엔드별 변환을 구분한다.** 리드 폭만 다르다는 설명대로 하나의 식으로 바꾸면 도형이 바뀐다. `GateBox`는 몸체 경계·중심·폭·높이와 공통 비율의 단일 출처로 둔다. 백엔드별 곡선과 좌표 변환은 아래 기준을 보존한다. P0의 폐곡선 끝점·폭 0 처리와 P1의 `span` 높이 0 처리 및 스트리밍 출력도 유지한다. (`docs/PHASE_P3_PLAN.md:90`, `docs/PHASE_P3_PLAN.md:106`, `docs/PHASE_P0_PLAN.md:174`, `docs/PHASE_P1_PLAN.md:235`, `docs/PHASE_P1_PLAN.md:251-256`)

| 대상 | 현행 차이와 완료 기준 |
|---|---|
| 리드·문자 | 터미널 픽셀 경로는 전 종류에 폭 0.15를 인셋한다. SVG는 And·Or·Xor·Not·Mux만 0.20이고 Dff·Add 등은 0이다. `has_curved_leads`를 문자 생략 조건으로 쓰면 MUX 글자도 사라진다. P2-D의 Nand·Nor·Xnor·Cmp는 사각형과 `NAND/NOR/XNOR/CMP`를 유지한다. (`src/render/geom.rs:19-22`, `src/export/svg.rs:211-231`, `src/export/svg.rs:437-445`, `src/render/pixel.rs:351-370`, `src/render/raster.rs:142-149`, `docs/PHASE_P2_PLAN.md:124`, `tests/svg_plotter.rs:134-138`, `tests/svg_plotter.rs:171-179`) |
| OR·XOR | 터미널의 0.25는 2차 베지어 제어점이다. 중앙의 실제 깊이는 폭의 0.125다. SVG는 XOR 간격을 뺀 몸체 폭의 0.25가 타원 반경이다. `outline`·`span`·`pin_x`가 같은 경계를 쓰게 하고, XOR 시작 28.2·입력 끝 31.2와 AND 해칭 범위 301~349를 유지한다. (`src/render/geom.rs:35-39`, `src/render/geom.rs:62-83`, `src/export/svg.rs:446-465`, `src/export/svg.rs:528-568`, `tests/svg_plotter.rs:181-185`, `tests/svg_plotter.rs:312-317`) |
| NOT·DFF | 터미널 NOT 반경은 `min(0.125w, 0.25h)`에 세로 종횡비 0.5를 적용한다. SVG는 `0.10w`다. DFF는 터미널 y 비율 0.6/0.7/0.8과 x 폭 0.15w, SVG y 비율 0.6/0.75/0.9와 x 폭 0.15h다. 기존 값을 유지하는 작은 변환만 남긴다. 통일하면서 터미널 모양까지 바꾸려면 그 차이를 Brief에 명시한다. (`src/render/geom.rs:11-13`, `src/render/geom.rs:40-55`, `src/export/svg.rs:193-208`, `src/export/svg.rs:467-470`) |
| 마커 | 7종의 단위 좌표·채움만 공용화한다. Via 변 길이는 `2 × 0.8 × 배율`, PortIn은 빈 삼각형이다. Junction은 터미널 반경 0.3과 세로 보정, SVG 반경 3.5를 두고 Plotter는 채우지 않는다. (`src/scene.rs:293-301`, `src/render/geom.rs:128-148`, `src/export/svg.rs:291-318`, `tests/render_export.rs:411-415`) |

현행 `svg_plotter`의 종류 표는 7종이고 `render_surfaces`의 고정 좌표는 Mux·And·Or 중심이다. P2 이후 15종의 분류와 네 새 문자를 `geom.rs` 단위 테스트로 확인하고, B는 P3.0 병합본의 세 테스트 파일을 그대로 실행한다. `pixel.rs`와 `raster.rs`는 이미 같은 세 함수를 호출하므로 함수 경계를 유지하면 편집할 필요가 없다. (`src/ir.rs:155-167`, `docs/PHASE_P2_PLAN.md:185`, `tests/svg_plotter.rs:111-115`, `tests/render_surfaces.rs:303-305`, `tests/render_surfaces.rs:415-427`, `src/render/pixel.rs:11`, `src/render/raster.rs:11`)

### P3-C · CLI 입구와 Flow

8. **`Export`에는 `LoadConfig + PdkArgs`만 펼친다.** P3 §2는 `RtlArgs`를 Layout·Flow만 공유한다고 하고 §3 표는 Export까지 포함한다. 후자를 그대로 적용하면 기존 `LoadConfig`와 `include_dirs/-I`, `defines/-D`, `yosys/--yosys`가 중복되고 Export에 소비처 없는 `--rtl`·`--rtl-top`이 생긴다. Layout·Flow에만 `RtlArgs + PdkArgs`를 두고 기존 개별 필드를 대체한다. `--top`은 명령별 의미가 달라 바깥에 둔다. `export --help`도 검증하면 clap 등록 오류를 즉시 잡는다. (`docs/PHASE_P3_PLAN.md:57`, `docs/PHASE_P3_PLAN.md:91`, `src/main.rs:58-79`, `src/main.rs:93-119`, `src/main.rs:144-162`, `src/tui/mod.rs:34-55`, `Cargo.lock:352-353`)

9. **디렉터리는 Flow 도구 판별과 Split 설계 선택 양쪽에서 같은 파일 목록으로 바꾼다.** P0-A가 `verilog::collect_files`를 이미 `pub(crate)`로 열고 Yosys에도 연결한다. 이 함수는 라이브러리 내부에서만 보이며 바이너리 `main.rs`에서 직접 부를 수 없다. `Input::classify`만 고치면 `flow_setup`의 확장자 검사에서 디렉터리가 탈락해 왼쪽 RTL이 비거나 `--rtl-top`을 잘못 거부한다. 반대로 CLI만 고치면 `FlowRun::start` 직접 사용자가 빠진다. (`docs/PHASE_P0_PLAN.md:145-146`, `docs/PHASE_P3_PLAN.md:108`, `src/verilog.rs:81-115`, `src/main.rs:323-356`, `src/phys/flow.rs:49-54`, `src/phys/flow.rs:156-188`)

   `phys::flow`의 기존 입력 분류를 두 진입점이 공유할 수 있게 하고, RTL 묶음에만 수집기를 적용한다. CLI는 펼친 목록을 `LoadConfig.paths`와 `FlowConfig.inputs`에 함께 넘긴다. `FlowRun::start`에 이미 파일만 왔다면 디렉터리를 다시 훑지 않는다. config·Tcl 단독 입력과 도구 불일치 검사를 보존한다. `flow fixtures/verilog/03_uart_multi -I fixtures/verilog/03_uart_multi/inc`는 현행에서 `cannot run`으로 끝난다. 수정 후 Split과 생성 config의 정렬된 3개 `.v`, include·define, `DESIGN_NAME`을 비교한다. (`src/phys/flow.rs:232-243`, `src/phys/flow.rs:604-638`, `tests/flow_runner.rs:282-307`, `tests/flow_runner.rs:492-498`, `README.md:71`)

10. **Flow의 `--top`과 `--rtl-top` 목적지를 정하고 기존 정상 호출을 보존한다.** `flow_setup`은 현재 `args.top`을 표시 설계에도 전달한다. `flow missing-config.json --rtl fixtures/verilog/02_alu_hier.v --top not_a_module`은 모듈 오류, 같은 명령의 `--top alu_core`는 config 열기까지 진행했다. `config/Tcl + --rtl + --top`은 동작 중인 Split 선택이다. 이 조합 전체를 거부하는 가드는 축소한다. (`docs/PHASE_P3_PLAN.md:91`, `docs/PHASE_P3_PLAN.md:122`, `src/main.rs:144-158`, `src/main.rs:339-357`, `src/main.rs:431-452`)

| 입력 | 도구에 보낼 top | Split에 쓸 설계와 top |
|---|---|---|
| Verilog 파일·디렉터리 | 명시한 `--top` 우선. 같은 입력·같은 top이면 한 번 파싱한 결과 재사용 | 기본은 입력 RTL, `--rtl-top`을 주면 표시만 바꾼다. 예를 들어 `--rtl-top alu_core`만 줬을 때 도구의 자동 top은 `alu_top`을 유지한다. |
| Verilog + 별도 `--rtl` | `--top` 또는 원본에서 추론 | 별도 RTL은 `--rtl-top` 또는 자체 top을 쓴다. 별도 설계의 이름을 `DESIGN_NAME`으로 복사하지 않는다. |
| config·Tcl + `--rtl` | 원본 config·스크립트를 따른다 | `--rtl-top`을 쓰고 기존 단독 `--top`도 표시용으로 수용한다. 두 값이 실제로 다를 때만 하나를 고르도록 안내한다. |
| config·Tcl 단독 | 원본을 따른다 | Split이 없으므로 RTL 전용 옵션만 입구에서 거부한다. |

`--yosys`는 Split의 Verilog 로더에 전달하고 LibreLane에는 원본 소스를 준다. top이 갈리면 `FlowConfig.top = None`으로 기존 `rtl_config`의 원본 추론 경로를 쓸 수 있다. 단일 Yosys JSON은 `LoadConfig::load`가 직접 읽는 경로를 보존한다. (`src/tui/mod.rs:57-79`, `src/main.rs:346-354`, `src/phys/flow.rs:604-622`, `src/yosys.rs:500-508`)

11. **P2 Wave 2 배선을 한 번만 소유한다.** `PdkArgs.pdk`는 `Option<PdkArg>`로 유지하고 표시 단계에서만 Sky130 기본값을 채운다. 미지정 시 LibreLane으로 `--pdk`를 보내지 않는다. 명시한 Sky130·Sg13g2만 각각 `sky130A`·`ihp-sg13g2`로 변환하고 Generic은 표시용으로 둔다. `--layer-map`은 표시 스택을 선택하며 최초 Flow 로드와 퇴거 후 재로드가 같은 스택을 본다. Export는 P2의 `load_def_unindexed_with_stack`·`load_gds_unindexed_with_stack`을 사용한다. `extra_args`는 Flow에만 `last = true`로 남겨 `-- --dockerized --pdk sky130B`가 바깥 옵션으로 소비되거나 기본 PDK로 덮이지 않게 한다. (`docs/PHASE_P2_PLAN.md:54-61`, `docs/PHASE_P2_PLAN.md:156-157`, `docs/PHASE_P2_PLAN.md:169`, `src/main.rs:237-241`, `src/main.rs:386-408`, `src/phys/flow.rs:449-453`)

12. **거부 테스트가 실제 분기까지 가도록 한다.** P3 완료 예시 두 `export` 명령에는 필수 `-o`가 없다. 현행에서 `export fixtures/verilog/02_alu_hier.v --layers met1`은 `--output` 누락으로 종료 2다. `-o NUL`을 주면 같은 명령과 `export fixtures/layout/sample_chip.gds --mode pnr -o NUL` 모두 종료 0으로 각각 109개·73개 항목을 기록했다고 출력한다. 실제 fixture와 임시 출력 경로, 해당 플래그가 적힌 stderr, 출력 미생성 또는 기존 내용 보존을 함께 본다. `layout fixtures/verilog/01_counter.v`도 현재 `RecordLen(28015)`로 이미 실패하므로 확장자 진단을 확인한다. (`docs/PHASE_P3_PLAN.md:34`, `docs/PHASE_P3_PLAN.md:174`, `src/main.rs:61-62`, `src/main.rs:237-265`, `tests/phase4_integration.rs:653-669`)

### P3-D · Mini P&R → DEF와 PhysicalLayout

13. **완료 조건의 R-tree를 P1의 인덱스와 실제 쿼리로 바꾼다.** P1.2가 `rstar`를 제거한다. `PhysCellDef::new` 또는 `new_unindexed` 후 `build_index` 한 번으로 `ShapeIndex/FlatBvh`를 만든다. P1의 `PhysShape`는 `bbox()`를 쓰며 `bbox` 리터럴이 사라지고 라벨·다각형은 박싱된다. Mini P&R은 단일 모듈이므로 top 한 셀에 `Rect/Via/Label`과 `PhysRef`를 직접 붙여도 충분하다. P2의 `divider_char: '/'`와 `bus_bit_chars: ('[', ']')`를 직접 생성 경로에도 채운다. (`docs/PHASE_P3_PLAN.md:35`, `docs/PHASE_P3_PLAN.md:92`, `docs/PHASE_P3_PLAN.md:184`, `docs/PHASE_P1_PLAN.md:89`, `docs/PHASE_P1_PLAN.md:194-198`, `docs/PHASE_P2_PLAN.md:171`, `src/phys/mod.rs:117-130`)

   계층 참조를 택하면 `CellRef`는 `inst_name` 없이 `array: None`, `comp_id`, 칩 좌표의 `origin/parent_bbox`를 쓰고, 자식부터 인덱싱해 top을 마지막에 둔다. `Block` 하나로 매크로를 재사용하면 `u_dec/u_rf/u_alu` 폭 18/22/16이 같아진다. 공유 여부는 실제 크기를 반영해야 한다. 뷰포트는 좁은 영역에서 대상 셀만 잡히고 `export_scene(None)`은 화면 밖 배선까지 나오는지 본다. 인덱스를 비워 둬도 전체 내보내기는 성공할 수 있다. (`tests/pnr_floorplan.rs:147-158`, `src/phys/hier.rs:35-46`, `src/phys/hier.rs:58-81`, `src/phys/hier.rs:175-190`, `tests/phys_hier_perf.rs:385-418`)

14. **셀과 점의 Y 변환이 다르다.** P&R의 `cell_pos`는 화면 위쪽 모서리다. `H = fp.die_h`, 셀 높이 `h`, 폭 `w`일 때 방향 N인 DEF `PLACED`와 `origin_um`의 좌하단은 `(x, H-y-h)`다. 핀·배선 끝점·비아에는 `(x, H-y)`를 쓴다. 예를 들어 `H=30, y=6, h=4`이면 셀의 칩 y 범위는 20~24, DEF 원점은 20000 DBU다. 계획의 점 공식만 쓰면 24000 DBU에 놓인다. `PhysGeom`은 μm 단위의 칩 좌표로, 컴포넌트·넷·전체 bounds는 `chip_aabb_to_world`로 한 번 변환한다. 셀의 world 범위는 `[x, y-H, x+w, y+h-H]`다. (`docs/PHASE_P3_PLAN.md:92`, `src/pnr/scene.rs:68-83`, `src/pnr/cell_lib.rs:7-10`, `src/pnr/mod.rs:197-209`, `src/phys/def_lef.rs:363-372`, `src/phys/mod.rs:168-198`, `src/phys/mod.rs:229-232`)

15. **DEF의 연결 정보를 명시한다.** P0의 새 렉서는 `END DESIGN`이 빠진 파일을 거부한다. 현행 파서는 섹션 수와 `( component pin )` 내용을 건너뛴다. 따라서 재로드 성공만으로 핀 연결과 헤더 개수를 검사할 수 없다. 저장소 예제처럼 `VERSION 5.8`, `DIVIDERCHAR "/"`, `BUSBITCHARS "[]"`, `DESIGN`, 양수 `UNITS DISTANCE MICRONS 1000`, `DIEAREA`, 각 섹션의 실제 개수와 종료 행, 마지막 `END DESIGN`을 쓴다. 핀은 `+ NET`·방향·상대 LAYER 사각형·배치점을 포함한다. NETS의 `( PIN 이름 )`과 셀 연결은 출력 문자열에서도 대표 한 건씩 확인한다. (`docs/PHASE_P0_PLAN.md:107`, `docs/PHASE_P0_PLAN.md:159`, `fixtures/layout/alu_sky130.def:1-20`, `fixtures/layout/alu_sky130.def:29-58`, `src/phys/def_lef.rs:252-266`, `src/phys/def_lef.rs:404-433`, `src/phys/def_lef.rs:477-480`, [LEF/DEF 5.8의 Pins·Nets 문법](https://coriolis.lip6.fr/doc/lefdef/lefdefref/DEFSyntax.html))

   `Terminal::CellPin`에는 셀 인덱스와 오프셋만 있고 원본 포트명은 수집 중 소실된다. 현행 API를 유지하려면 가상 셀의 핀 이름을 예컨대 `P{offset_x}_{offset_y}`로 결정하고 출력 범위를 Mini P&R의 가상 셀·핀으로 명시한다. 원본 RTL 핀명 복원이 목표라면 D의 소유 파일과 입력 계약부터 달라진다. `IoPin`은 `pin_idx`로 실제 소속 넷에 연결한다. `01_counter.v`는 핀 5개 중 배선 대상 넷이 2개뿐이다. 나머지 3개도 핀을 보존하려면 동명 단독 핀 넷으로 내보내고 두 경로에서 같은 집합을 만든다. 이 경우 물리 넷 수는 5, 배선 대상 수는 2다. (`src/pnr/mod.rs:98-133`, `src/pnr/netlist.rs:18-30`, `src/pnr/netlist.rs:36-49`, `src/pnr/netlist.rs:84-97`, `src/pnr/netlist.rs:119-135`, `tests/pnr_floorplan.rs:313-331`, `src/phys/def_lef.rs:300-311`, `src/phys/def_lef.rs:427`)

16. **배선은 실제 넷·층·좌표로 비교한다.** 세그먼트와 비아는 별도 배열이며 수평·수직 정렬도 따로 한다. 두 배열을 `net` 인덱스로 묶어 첫 경로는 `+ ROUTED`, 이후 독립 경로는 `NEW`로 시작한다. `layer=0..2`는 `metal1..3`, `lower_layer=0..1`은 아래 금속층 위 해당 점의 `via1..2`다. 직전 세그먼트 끝에 임의로 붙이면 비아가 옮겨진다. `routing: None`과 P2의 부분 배선 `unrouted_nets` 모두 연결 목록은 남기고 실제로 존재하는 배선만 쓴다. 화면의 플라이라인과 혼잡도는 가공하지 않는다. (`src/pnr/mod.rs:155-195`, `src/pnr/route.rs:384-427`, `src/pnr/scene.rs:95-156`, `docs/PHASE_P2_PLAN.md:72`, `src/phys/def_lef.rs:442-489`, [DEF 5.8의 Regular Wiring](https://coriolis.lip6.fr/doc/lefdef/lefdefref/DEFSyntax.html))

   `load_def(path, None, pdk)`는 셀 원점에도 `PhysGeom::Via`를 만든다. ALU의 4개 컴포넌트가 모두 배선 비아로 잘못 집계될 수 있다. `PhysRef::Net`이 붙은 비아만 넷 이름·정규 층·위치별로 비교한다. PINS가 NETS보다 먼저 ID를 발급하므로 배열 순서를 맞출 필요가 없다. 3종 TOML을 대소문자 무시로 대조한 결과 아래 매핑은 맞다. 미등록명도 자동 레이어가 생기므로 로드 성공 외에 정규 이름을 본다. (`src/phys/def_lef.rs:386-400`, `tests/phys_def_xprobe.rs:268-303`, `src/phys/pdk.rs:72-74`, `src/phys/pdk.rs:90-119`)

| DEF 이름 순서 | 프리셋에서 해석되는 이름 | 근거 |
|---|---|---|
| `metal1, metal2, metal3, via1, via2` | Sky130 → `met1, met2, met3, via, via2` | `src/phys/presets/sky130.toml:49-82` |
| 동일 | SG13G2 → `Metal1, Metal2, Metal3, Via1, Via2` | `src/phys/presets/sg13g2.toml:32-60` |
| 동일 | Generic → `metal1, metal2, metal3, via1, via2` | `src/phys/presets/generic.toml:37-65` |

17. **Cross-Probe는 실명과 방향을 고정한다.** `02_alu_hier.v`의 `alu_top`은 실제 인스턴스 3개와 `assign_0` 한 개, 넷 12개다. `CrossProbeMap::build(&design, netlist.module_id, &layout)`로 양쪽 결과에서 `u_alu ↔ DesignRef::Instance(top, id)`, `alu_result ↔ DesignRef::Net(top, id)` 및 `bounds_of`를 확인한다. `assign_0`은 `result_out`을 대표하는 가상 셀로 이름 기반 인스턴스 매칭 대상에서 뺀다. 이름은 DEF 렉서의 이스케이프 규칙으로 보존하며 Yosys의 `$and_0`도 왕복한다. LEF 없는 재로드는 원점과 이름, 직접 생성은 `has_lef_size: true`와 실제 사각형을 검증한다. (`fixtures/verilog/02_alu_hier.v:47-92`, `tests/pnr_floorplan.rs:152-193`, `tests/pnr_floorplan.rs:218`, `docs/PHASE_P0_PLAN.md:31`, `docs/PHASE_P2_PLAN.md:171-172`, `src/phys/cross_probe.rs:25-42`, `src/phys/hier.rs:86-104`, `tests/phys_def_xprobe.rs:414-453`)

### Wave 3.2 · 출력 통합

18. **입력과 모드를 검증한 뒤 출력 파일을 연다.** 물리 입력 또는 회로도 모드의 `-o *.def`는 P1의 `File::create`보다 먼저 거부해야 기존 DEF가 보존된다. 유효한 RTL·Yosys P&R은 `run_pnr`을 한 번 실행해 얻은 세 값을 바로 `export_def`로 넘긴다. SVG 경로의 `frame_to_scene`·`write_svg`와 출력 통계는 그대로 둔다. DEF 성공 메시지는 설계명과 실제 배선 수를 사용한다. `tests/cli_validation.rs`에서 P&R 성공 후 재로드, 비-P&R·물리 입력 거부 시 기존 출력 내용 보존을 본다. (`docs/PHASE_P1_PLAN.md:252`, `docs/PHASE_P3_PLAN.md:93`, `src/main.rs:237-270`, `src/pnr/mod.rs:285-294`, `tests/pnr_integration.rs:555-596`)

## 가드·상태·플래그·과설계 감사

`anti-defensive-build` §3·§7에 따라 실제 입력에서 생기는 실패, 데이터 보호와 요청된 검증은 유지한다. 아래 ①~⑤는 P3 §5.1의 다섯 행이다. (`docs/PHASE_P3_PLAN.md:114-132`)

| 항목 | 일반 사용에서 닿는 조건 | 판정과 사용자 결과 |
|---|---|---|
| ① 물리 파일에 `--watch/-I/-D` | `sililand chip.gds --watch`, `chip.def -I inc` 또는 물리 export에 전처리 옵션 사용 | **수정** · 물리 단일 파일을 먼저 식별하고 소비할 수 없는 옵션을 한 번 안내한다. 현행 `!load.yosys`가 판별을 우회하므로 `chip.gds --yosys`도 외부 합성 전에 처리한다. `layout chip.gds --rtl a.v -I inc`는 정상이다. (`src/main.rs:285-305`, `src/main.rs:369-381`) |
| ② Export 입력·출력 조합 | RTL/JSON에 `--layers/--lef/--layer-map`, 물리에 `--mode pnr`, 비-P&R에 DEF 출력 | **유지** · 잘못된 옵션과 적용 대상을 알리고 파일은 그대로 둔다. 기본 `mode=schematic` 때문에 정상 GDS SVG가 막히지 않게 한다. C는 입력 조합, Wave 3.2는 출력 확장자를 맡는다. (`src/main.rs:58-80`, `tests/phase4_integration.rs:621-639`) |
| ③ Layout·Flow에 RTL 대상 없음 | `layout chip.def -D X`, `flow config.json --top m`, `flow chip.tcl --yosys` | **축소** · 대상 없는 `-I/-D/--yosys/--rtl-top`과 config·Tcl 단독의 `--top`만 거부한다. GDS `--top`, Flow 원본 Verilog 디렉터리, 명시적 `--rtl`은 유효한 대상을 가진다. 10번의 기존 top 선택을 살린다. |
| ④ 레이아웃 확장자 | `layout foo.v` 또는 `chip.GDSII`, OpenROAD가 `.gdsii` 게시 | **수정** · 명시적 Layout에만 허용 확장자를 안내한다. 자동 열기·export·OpenROAD 수집은 대소문자 무관 `gds/gds2/gdsii/def`를 해당 경로에서 판별한다. 기존 디렉터리 RTL은 확장자만 보고 파일로 돌리지 않는다. (`src/main.rs:368-408`, `src/phys/flow.rs:580-599`) |
| ⑤ 빈 Verilog 디렉터리 | 소스 디렉터리 전체를 펼쳐도 `.v/.sv`가 0개 | **유지** · 빈 목록일 때만 실행 전에 경로와 이유를 알린다. 파일과 빈 하위 디렉터리가 섞인 정상 입력은 실행된다. (`src/verilog.rs:81-115`) |
| `.expect` 두 곳의 `.context` 교체 | 정상 파서는 빈 설계를 이미 거부한다 | **축소** · 요청한 두 곳만 바꾼다. 사용자 입력 검사를 더 쌓거나 `Done.routing`까지 바꿀 근거는 없다. (`src/main.rs:244-253`, `src/main.rs:306`, `src/ir.rs:274-279`, `src/verilog.rs:64-78`, `src/yosys.rs:105-107`) |
| `RtlArgs/PdkArgs`, `--yosys/--rtl-top`, `--layer-map`, `extra_args` | 같은 RTL을 합성·표시하거나 사용자 레이어 맵과 도구 옵션을 같이 지정 | **수정** · 8~11번대로 소비처만 공유한다. P0 수집기 재개방과 P2 플래그 재등록은 **제거**한다. 사용자 config와 도구 환경이 유지된다. |
| `FrameContext`, 세대 0, 모달·대기 처리, 이전 setter | 검색·좌우 분할·첫 단계 대기·서피스 전환 | **유지** · 문맥 한 개와 P2 캐시·삭제 조건을 보존한다. setter와 호환 메서드는 **제거**한다. 대기 중에도 RTL은 보이고 검색할 때 이미지가 반복 전송되지 않는다. |
| `PaneState/LayoutState`, 히스토리·캐시·LRU-2 | 창 전환, 리사이즈·되돌리기, 과거 Flow 단계 열기 | **유지** · 소유자만 이동한다. P2의 창별 이력·포커스와 단계 재로드를 유지하고 레이아웃 복사본·새 상태 열거형은 만들지 않는다. |
| 11개 서브모듈, 520줄·24필드·16분기 목표 | 파일 길이만 초과해도 추가 분할을 요구 | **축소** · 열거한 것은 `mod.rs` 포함 11개 파일, 하위 모듈 10개다. 두 세션·입력·Inspector·검색·룰러·모달 분리는 응집력이 있다. 독립 소비처가 없는 `render_hud`는 `view.rs`에 남겨도 화면이 같다. 숫자 할당량은 **제거**한다. (`src/tui/view.rs:566-631`, `docs/PHASE_P3_PLAN.md:89`) |
| `GateBox`·마커 표·리드 상수 | 동일 회로를 터미널과 SVG에서 조회 | **수정** · 마커 표와 공통 치수는 한 번 정의한다. 7번의 경계·글자·종횡비가 유지되면 기존 그림과 해칭이 보존된다. |
| DEF 문자열·메모리 변환 두 API | 파일로 다시 열거나 앱 안에서 실제 크기로 조회 | **유지** · 두 결과가 필요한 좌표·레이어·핀별 넷 대응만 공유한다. 임시 DEF 재파싱, 별도 인덱스, 가상 LEF, 변환용 중간 모델과 출력 상태 추적은 **제거**한다. (`docs/PHASE_P3_PLAN.md:92`, `docs/PHASE_P3_PLAN.md:131`) |
| `-o *.def` 분기와 기존 SVG 기본 경로 | Mini P&R 결과를 저장 | **유지** · `.def`는 DEF, 그 외는 기존 SVG다. 별도 `--format`이나 확장자별 재확인 단계는 **제거**한다. 잘못된 조합에서 파일을 열지 않는 검증은 §3에 따라 남긴다. |

## 병렬 소유권·규모·Brief 점검

**파일 교집합은 순서를 지키면 비어 있다.** P3.0에서 P0~P2 병합본의 실제 렌더 호출·필드 접근·로더 시그니처를 한 번 대조하고, `fmt`·Clippy·테스트·벤치 빌드가 통과한 커밋에서 네 트랙을 분기한다. 특히 P2의 사용자 맵 재로드 경로가 `live.rs`에 반영됐는지 먼저 본다. 누락된 배선은 분기 전에 한 소유자가 마쳐야 C와 A가 같은 세션 코드를 수정하지 않는다. (`docs/PHASE_P3_PLAN.md:64-79`, `docs/PHASE_P3_PLAN.md:144`, `docs/PHASE_P2_PLAN.md:57-61`)

| 단계 | 코어 추정 / 3배 중단선 | 소유권과 Brief 수정 |
|---|---:|---|
| P3.0 | 50 / 150 | 1번의 10개 파일과 `geom` 가시성만 담당한다. ‘10개 호출부’를 ‘기본 문맥·좌우 세대·P2 모달 히트와 미스가 통과’로 바꾼다. `Spy`·테스트 헬퍼는 테스트 분량이다. (`docs/PHASE_P3_PLAN.md:141-145`) |
| A | 180 / 540 | `src/tui/*`와 기존 5개 통합 테스트의 경로만 담당한다. 파일 이동을 제외한 상태·초기화·접근자·가시성 변경에 쓰는 추정으로 적절하다. 열거한 분량 합은 2,305줄로 현행 세 파일 2,714줄보다 409줄 작다. P2 추가분까지 줄 수를 맞추려고 동작을 삭제하지 않는다. `117`을 보고하고 중단하는 대안은 빼고 기존 단언을 유지한다. (`docs/PHASE_P3_PLAN.md:89`, `docs/PHASE_P3_PLAN.md:151-155`) |
| B | 110 / 330 | `geom.rs`·`svg.rs` 중심으로 배정한다. 기존 함수 시그니처가 유지되면 `pixel.rs/raster.rs`는 검증만 한다. `tests/render_surfaces.rs`의 편집권은 P3.0에서 끝내고 B의 추가 테스트는 `geom.rs`에 둔다. (`docs/PHASE_P3_PLAN.md:71`, `docs/PHASE_P3_PLAN.md:161-165`) |
| C | 170 / 510 | `main.rs`·`phys/flow.rs`·신규 `tests/cli_validation.rs`를 소유한다. P0 완료 시 `verilog.rs` 편집은 뺀다. ‘모든 조합’ 대신 ①~⑤, top 선택표, `.gdsii`·맵·추가 인자 전달을 종료점으로 둔다. `flow_setup` 결과는 기존 `main.rs` 단위 테스트에서, 출력·종료 코드는 CLI 테스트에서 확인한다. (`docs/PHASE_P3_PLAN.md:171-175`) |
| D | 200 / 600 | `pnr/def_export.rs`·`pnr/mod.rs`·신규 `tests/pnr_def_bridge.rs`만 맡는다. 110+90줄은 단일 top과 공통 좌표 계산을 쓸 때의 하한이다. 13~17번의 양쪽 출력, 3종 PDK, 결정론과 미배선 검사를 유지한다. `mod def_export`와 함수 두 개의 `pub use`로 공개 경로가 충분하다. (`docs/PHASE_P3_PLAN.md:181-185`) |
| Wave 3.2 | 25 / 75 | C·D 병합 후 `main.rs`와 `tests/cli_validation.rs`를 인계받는다. 같은 P&R 결과의 출력 선택·요약에만 쓴다. README·도움말은 실제 모달 위치, `--pdk` 전달 조건과 새 인덱스까지 맞춘다. (`docs/PHASE_P3_PLAN.md:191-195`, `README.md:111`, `README.md:196-202`) |

6개 추정치의 3배 산술은 정확하다. **중단선은 트랙별로 적용한다.** 테스트·문서·순수 이동을 제외하고 새로 쓰거나 재작성한 제품 코드를 센다. 삭제 줄로 재작성량을 상쇄하지 않는다. 초과 시 중복 배선과 변환 계층부터 덜어내며, §3의 기존 테스트·데이터 보호·요청된 검증은 보존한다. 여섯 Brief의 Goal·Size·Don't·Done when·Objections 구성은 유지하고 이견은 `file:line`과 함께 한 곳에 모은다. (`docs/PHASE_P3_PLAN.md:19-28`, `docs/PHASE_P3_PLAN.md:136-196`)

## 이견과 누락 리스크

- **호환성의 범위**는 `tui` 재수출과 `App` 공개 메서드, `LoadConfig` 5필드다. 외부 Rust 호출자는 새 `render` 인자와 8개 공개 필드 경로로 바꿔야 한다. README의 이동 예시 한 줄로 충분하다. 별도 호환 trait·`Deref`·이벤트 버스는 생략한다. (`src/tui/mod.rs:21-22`, `src/tui/mod.rs:34-55`, `docs/PHASE_P3_PLAN.md:53-57`)
- **브리지 범위**는 가상 셀의 배치와 실제 배선이다. 별도 LEF를 만들지 않으므로 파일을 다시 열면 셀 원점과 이름이 보이고, 직접 변환에서만 내장 셀 크기가 보인다. 실제 LEF를 Mini P&R 격자에 끼워 맞추는 경로는 생략한다. (`tests/phase4_integration.rs:321-328`, `docs/PHASE_P3_PLAN.md:129-131`)
- **성능 주장은 측정한 만큼만 남긴다.** `Primitive::Segment` 제외는 타당하다. 물리 쿼리는 이 선분을 만들지 않고 현행 벤치는 파이프라인 전체를 측정한다. ‘절약 <5 µs’ 수치는 삭제한다. 병합 후 `cargo bench --bench sililand_bench -- --quick`으로 Criterion 표를 갱신한다. README의 프레임·메모리 표는 별도 `cargo test --release --test phys_hier_perf -- --nocapture` 결과를 쓰며 `VmHWM`은 `/proc/self/status`를 읽을 수 있을 때만 기입한다. (`docs/PHASE_P3_PLAN.md:103`, `src/phys/hier.rs:210-246`, `benches/sililand_bench.rs:243-256`, `tests/phys_hier_perf.rs:737-742`, `tests/phys_hier_perf.rs:811-830`, `README.md:168-188`)
