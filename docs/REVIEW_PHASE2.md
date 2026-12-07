# Phase 2 계획 검수

## 핵심 판정

**Phase 2의 기능 규모와 Wave 1의 로더(A)·렌더러(B)·SVG(C), Wave 2의 TUI 통합(D) 분할은 적절하다. 병렬 착수 전에 P2.0의 병합 경계를 수정해야 한다.** 트랙별 코어 추정은 350 + 750 + 250 + 300 = 1,650줄로 계획의 약 1,600줄과 맞는다. 공통 타입과 기존 배치·Box·SVG의 호출부를 함께 빌드하고, 프레임 캐시와 레이어 불투명도는 사용처가 생길 때로 미룬다. 기준 커밋 `f31e469`에서 `cargo fmt --check`, `cargo clippy --locked --offline --all-targets -- -D warnings`, `cargo test --locked --offline`을 실행해 기존 테스트 38개 통과를 확인했다.

## 과설계와 실제 코드 대조

| 위치(file:line) | 항목 | 일반 사용에서 발동 조건 | 유지 vs 제거·수정 시 사용자가 보는 결과 | 권장 조치 |
|---|---|---|---|---|
| `docs/PHASE2_PLAN.md:30`, `src/ir.rs:154`, `src/schematic/mod.rs:41`, `src/schematic/mod.rs:168` | `Other(SmolStr)`가 `ModuleKind`까지 전파됨 | P2.0 빌드, 미지원 셀 표시 | 문자열을 소유하면 현재의 `Copy` 파생과 빌린 `child.kind` 이동이 깨진다. 셀 원명은 이미 인스턴스 제목에 남는다(`src/schematic/mod.rs:180`). | **단순화** · `Other`는 값 없는 분류로 두고 기존 제목으로 원명을 표시한다. |
| `docs/PHASE2_PLAN.md:34`, `docs/PHASE2_PLAN.md:55`, `src/scene.rs:220`, `src/scene.rs:254`, `src/render/box_tui.rs:121`, `src/export/svg.rs:62` | `Symbol`을 생산자와 소비자보다 먼저 추가 | 기존 TUI와 SVG 내보내기를 빌드 | 두 출력의 열거형 분기가 빠져 빌드가 멈춘다. 와일드카드로 넘기면 게이트가 화면이나 파일에서 사라진다. | **수정** · 경계·선택 판정, 배치에서의 방출, Box·SVG의 실제 그리기 분기를 같은 변경으로 병합한다. |
| `docs/PHASE2_PLAN.md:33`, `src/scene.rs:85`, `src/scene.rs:117`, `src/tui/app.rs:217` | 기본값 1.0인 `Layer.opacity: f32` | 현재 레이어 키는 가시성만 바꾼다. | 화면은 그대로인데 `Layer: Eq` 파생이 깨진다. 기존 `Rgba.a`로 Half-block의 픽셀 합성을 구현할 수 있다. | **지연** · 레이어별 불투명도 조절 시점에 필드를 추가한다(`docs/PLAN.md:157`). |
| `docs/PHASE2_PLAN.md:37`, `docs/PHASE2_PLAN.md:68`, `docs/PHASE2_PLAN.md:86`, `docs/PHASE2_PLAN.md:98`, `src/tui/mod.rs:38` | 서피스 선택과 tmux 차단 | tmux에서 자동으로 열거나 패스스루가 켜진 터미널에서 Kitty를 명시 | 환경명으로 일괄 거부하면 명시 선택까지 막힌다. 자동은 계획대로 Box, 명시는 지정 프로토콜의 가용성에 따라 열거나 원인과 Box 실행 명령을 안내할 수 있다. | **단순화** · 터미널 기능은 첫 입력 전에 한 번 조회한다. CLI의 `Auto` 해석과 `g` 전환이 그 결과를 공유한다. [Picker 소스](https://docs.rs/crate/ratatui-image/12.0.0/source/src/picker.rs) |
| `docs/PHASE2_PLAN.md:68`, `src/scene.rs:288`, `src/scene.rs:366`, `src/tui/mod.rs:37` | 그래픽 프레임 캐시 키 | 같은 모듈·카메라에서 파일 내용만 바꿔 저장 | 제안한 키는 그대로여서 배선 변경 후에도 예전 그림을 재사용할 수 있다. 캐시를 빼면 다시 그릴 때 래스터화 비용이 든다. | **지연** · 우선 현재 씬을 그린다. 프레임 지연이 실측되면 씬 교체 때 폐기하는 마지막 프레임부터 검토한다. |
| `docs/PHASE2_PLAN.md:53`, `docs/PHASE2_PLAN.md:67`, `src/ir.rs:115`, `src/schematic/mod.rs:115`, `src/schematic/mod.rs:146`, `src/schematic/mod.rs:159` | 버스의 별칭·부분 선택, 상수, 핀 방향 | 같은 비트에 포트명과 넷 별칭이 있거나 상수와 버스 일부를 한 핀에 연결 | 이름만 따라가면 포트 선이 끊길 수 있고 `NetId` 집합만으로는 비트 순서를 복원할 수 없다. 셀 포트 방향이 비면 배치기가 입출력을 추정한다. | **수정** · A가 모듈 안에서 비트 ID로 연결을 맞추고, 포트와 동명 넷의 연결을 보존한다. 핀 방향과 순서 있는 `expr`(상수 `0/1/x/z` 포함)은 기존 IR에 채운다. [Yosys JSON 형식](https://yosyshq.readthedocs.io/projects/yosys/en/0.28/cmd/write_json.html) |
| `docs/PHASE2_PLAN.md:34`, `docs/PHASE2_PLAN.md:67`, `docs/PHASE2_PLAN.md:69`, `src/schematic/route.rs:196`, `src/schematic/mod.rs:384` | 게이트 외곽과 기존 핀 끝점 | MUX처럼 옆면이 기울어진 게이트를 그래픽 화면이나 SVG로 봄 | 배선은 사각 경계에서 끝나고 실제 외곽은 안쪽에 있어 핀이 떠 보인다. | **수정** · A가 심볼과 함께 핀 접속 위치를 전달한다. B·C는 경계에서 윤곽까지 짧은 핀 선을 잇는다. |
| `docs/PHASE2_PLAN.md:69`, `docs/PHASE2_PLAN.md:95`, `src/scene.rs:132`, `src/scene.rs:139`, `src/scene.rs:146`, `src/export/svg.rs:44`, `src/schematic/mod.rs:471` | 플로터 숨은선의 앞뒤 순서 | 버스나 와이어가 블록을 가로지르는 씬을 내보냄 | Blocks(10)가 Buses(20)·Wires(30)보다 먼저 그려진다. 상위 z 또는 채움이 있는 블록만 마스크로 삼으면 선이 내부를 관통한다. | **수정** · 플로터에서 보이는 블록 경계를 먼저 모아 버스·와이어의 내부 구간만 빼고 핀 끝점은 살린다. 해칭은 게이트 외곽 안에 둔다. |
| `docs/PHASE2_PLAN.md:77`, `src/main.rs:105`, `src/tui/mod.rs:18`, `src/tui/mod.rs:38` | 감시 채널과 블로킹 입력 | TUI를 그대로 두고 에디터에서 저장 | `event::read()`가 키·마우스를 기다리므로 채널에 알림이 와도 화면이 멈춰 있다. 현재 `run(Design)`에는 재로딩할 경로·옵션도 없다. | **수정** · D가 초기 로드와 같은 입력·옵션을 보관하고 감시 중에는 `event::poll`과 채널 수신으로 키 입력 없이 갱신한다. |
| `docs/PHASE2_PLAN.md:87`, `docs/PHASE2_PLAN.md:88`, `src/verilog.rs:49`, `tests/verilog_fixtures.rs:373`, `src/tui/app.rs:117`, `src/tui/app.rs:435` | 부분 파싱 성공과 이전 설계의 로컬 ID | 여러 파일 중 하나를 잘못 저장하거나, 검색창·하위 인스턴스를 연 채 인스턴스 순서를 변경 | 파싱이 `Ok`여도 모듈이 빠질 수 있다. 예전 경로·선택·검색 결과의 숫자 ID를 재사용하면 다른 항목을 열거나 범위를 벗어난다. | **수정** · 감시 재로드에서 파일 파싱 진단이 있으면 직전 씬과 카메라를 유지한다. 성공 시 이름으로 인스턴스 경로를 다시 찾고 선택·검색을 초기화한다. 경로가 사라지면 새 Top으로 복귀한다. |

## 과구현을 유발하는 문구와 대체안

- `docs/PHASE2_PLAN.md:7` “각 워커는 할당 Core의 3배 이내 유지” → “테스트를 제외한 코어 추정은 A/B/C/D 각각 350/750/250/300줄이다. 변경량이 코어의 3배에 닿으면 멈춰 줄일 부분과 필수 동작을 보고한다.”
- `docs/PHASE2_PLAN.md:61` “파일 소유권을 완전히 분리” → “공유 타입과 그 타입을 열거하는 기존 분기를 한 커밋에서 빌드한다. 이후 A는 입력·배치, B는 터미널, C는 SVG, D는 CLI·TUI를 맡는다.”
- `docs/PHASE2_PLAN.md:68`, `docs/PHASE2_PLAN.md:94` “내장 5×7 비트맵 글꼴” → “그래픽 화면에서 두 픽스처의 인스턴스명·핀명·버스 폭을 읽을 수 있어야 한다. 설치가 필요 없는 글리프를 재사용하고, 지원 밖 문자는 `?`로 표시한다.”
- `docs/PHASE2_PLAN.md:99` “모든 서피스가 동일한 `Camera`와 월드 좌표계를 쓰므로” → “카메라의 뷰포트는 캔버스 셀 크기로 계산한다. Braille의 2×4, Half-block의 1×2, 그래픽의 셀당 픽셀 배율은 그릴 때만 적용한다. 같은 셀을 클릭하면 같은 인스턴스가 선택된다.” (`src/render/box_tui.rs:112`, `src/tui/app.rs:229`)

## 유지해야 할 것

- **요청한 출력과 오류 동작.** JSON 파일은 Yosys 설치 없이 열고, 명시한 `--yosys`가 실패하면 원인을 한 번 알린다. Box·Braille·Half-block·Kitty·Sixel 전환, 미니맵, 플로터의 해칭과 숨은선 처리는 완료 조건이다. `RenderSurface`는 두 번째 대화형 구현에서 기존 `render_box` 서명을 바탕으로 추출하고 SVG는 같은 `Scene`을 받는다. (`docs/PHASE2_PLAN.md:9`, `docs/PHASE2_PLAN.md:85`, `docs/PLAN.md:111`, `src/render/box_tui.rs:105`)
- **입력과 사용자 파일의 경계.** JSON 로더가 반환할 때 열 수 있는 Top이 있어야 한다. TUI와 export는 이 조건을 전제로 한다. Yosys에는 공백이 있는 경로·정의값을 인수 경계에 맞게 전달하고 작업이 만든 임시 JSON만 정리한다. TUI의 `e` 저장은 JSON 모듈명을 파일명 한 구성요소로 바꿔 지정한 디렉터리에 쓴다. (`src/main.rs:89`, `src/tui/app.rs:81`, `src/tui/app.rs:457`, `docs/PHASE2_PLAN.md:97`)
- **기존 테스트와 실패 복구.** 정상 파일을 살리는 최초 Verilog 로드, 기존 `export -I/-D`, Box·SVG 테스트와 품질 게이트를 유지한다. 감시 중 문법 오류·수정·다음 저장은 한 흐름으로 확인한다. (`tests/verilog_fixtures.rs:373`, `tests/tui_integration.rs:469`, `docs/PHASE2_PLAN.md:14`, `docs/PHASE2_PLAN.md:87`)

## 착수 순서와 생략 시 사용자 결과

1. **P2.0** — 조정자가 공통 게이트 타입과 두 JSON 픽스처를 맡고, 기존 파일까지 걸치는 첫 `Symbol` 변경은 A/B/C의 실제 분기를 모아 한 번에 빌드한다. `Cargo.toml`·`Cargo.lock` 병합 담당도 한 명으로 정한다. A는 `serde/serde_json`과 `src/lib.rs`의 로더 등록, B는 `tiny-skia/ratatui-image`와 픽셀 변환에 직접 쓰는 `image`, D는 `notify`를 맡는다. 빈 스텁은 생략한다. `ratatui-image 12.0.0`에는 계획에 적힌 `crossterm` feature가 있다. (`docs/PHASE2_PLAN.md:22`, `docs/PHASE2_PLAN.md:55`, `Cargo.toml:7`, `Cargo.lock:1502`, `src/lib.rs:1`, [crates.io 배포 색인](https://index.crates.io/ra/ta/ratatui-image))
2. **Wave 1** — 같은 픽스처의 핀·버스·상수를 A의 IR, B의 화면, C의 SVG에서 따라간다. 숨은선은 교차 선분의 양쪽 바깥 조각이 남고 블록을 숨기면 전체 선이 돌아오는지 확인한다. 일반 다각형 연산은 생략한다. 계획의 AABB 마스크에서는 둥근 게이트 모서리 바깥의 선도 일부 잘릴 수 있다. (`docs/PHASE2_PLAN.md:53`, `docs/PHASE2_PLAN.md:69`, `docs/PHASE2_PLAN.md:95`)
3. **Wave 2** — 기본 명령·`schematic`·`export`가 같은 입력 선택을 쓰고, 감시는 같은 `--top/-I/-D`와 로더로 다시 연다. 입력 파일의 저장·교체를 받고 같은 디렉터리의 SVG 출력은 건너뛴다. 같은 경로의 재로드에는 현재 캔버스·카메라를 넘겨 자동 `fit()`을 피한다(`src/tui/app.rs:273`, `src/tui/view.rs:54`). 게이트는 캔버스·트리·검색에서 부모 씬의 선택 항목으로 취급한다. 지금은 세 경로가 `BlackBox`만 구별해 빈 게이트 내부로 들어갈 수 있다. (`docs/PHASE2_PLAN.md:77`, `src/main.rs:83`, `src/verilog.rs:19`, `src/tui/app.rs:307`, `src/tui/app.rs:328`, `src/tui/app.rs:405`)

**Left out, and the result.** 그래픽 캐시 생략 → 다시 그릴 때 래스터화한다. Yosys 디스크 캐시 생략 → 재실행 때 다시 합성한다. 불투명도 UI 지연 → 숫자키로 레이어를 켜고 끈다. tmux 우회 플래그 생략 → 자동은 Box로 열고 패스스루 사용자는 기존 명시 옵션으로 선택한다. (`docs/PHASE2_PLAN.md:68`, `docs/PHASE2_PLAN.md:97`, `docs/PHASE2_PLAN.md:98`, `src/tui/app.rs:217`)

## 이견 (Objections)

- **병렬 분기의 선결 조건은 실제 빌드다.** P2.0이 먼저 통과한다고 적힌 상태에서 Box·SVG의 필수 분기를 Wave 1로 넘길 수 없다. 첫 심볼을 두 출력에 연결하는 커밋까지를 공통 작업으로 잡는다. (`docs/PHASE2_PLAN.md:55`, `src/render/box_tui.rs:121`, `src/export/svg.rs:62`)
- **리로드 실패와 Top 복귀는 별개다.** 한 파일의 문법 오류로 하위 모듈이 잠시 빠졌을 때 Top으로 보내면 편집하던 위치를 잃는다. 파싱이 성공한 새 설계에서 경로가 실제로 사라졌을 때만 Top으로 돌아간다. (`docs/PHASE2_PLAN.md:87`, `docs/PHASE2_PLAN.md:88`, `tests/verilog_fixtures.rs:378`)
