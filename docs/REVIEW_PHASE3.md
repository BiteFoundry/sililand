# Phase 3 계획 검수

## 핵심 판정

**미니 P&R과 라이브 TUI에 코어 약 1,500줄을 잡은 규모와 엔진 → TUI의 두 Wave는 타당하다. Wave 1의 세 트랙은 아직 독립적으로 착수하기 어렵다.** A가 만드는 핀의 좌표와 넷의 단자를 B·C가 함께 써야 하는데 P3.0에는 타입 이름만 있다. 반대로 프레임마다 넘길 이력과 라우팅 통계의 필드까지 먼저 고정했고, 첫 프레임을 그리는 데 필요한 넷리스트와 Floorplan은 실행 종료 후에야 돌려준다. P3.0에서 단자와 프레임 전달 순서를 먼저 정하고 공개 API는 실제 호출부와 함께 연결하는 것이 우선이다. (`docs/PHASE3_PLAN.md:9`, `docs/PHASE3_PLAN.md:34`, `docs/PHASE3_PLAN.md:41`, `docs/PHASE3_PLAN.md:62`)

기준 커밋 `f5e8de6`에서 `cargo fmt --check`, `cargo clippy --locked --offline --all-targets -- -D warnings`, `cargo test --locked --offline` 통과. 기존 테스트 80개 성공, 외부 Yosys가 필요한 1개는 저장소에 지정된 대로 제외됐다. (`tests/yosys_netlist.rs:554`)

## 과설계와 실제 코드 대조

| 위치(file:line) | 항목 | 일반 사용에서 발동 조건 | 유지 vs 제거·수정 시 사용자가 보는 결과 | 권장 조치 |
|---|---|---|---|---|
| `docs/PHASE3_PLAN.md:39`, `docs/PHASE3_PLAN.md:41`, `docs/PHASE3_PLAN.md:43` | 실시간 프레임에 필요한 입력이 반환값에만 있음 | `pnr --animate`에서 첫 배치 프레임 수신 | 현재 서명으로는 준비 계산을 반복하거나 라우팅이 끝날 때까지 첫 그림을 기다린다. | **수정** · 넷리스트와 Floorplan을 한 번 준비해 첫 프레임 전에 TUI에 제공한다. 동일 엔진의 마지막 프레임을 CLI가 내보낸다. |
| `docs/PHASE3_PLAN.md:34`, `src/ir.rs:115`, `src/schematic/mod.rs:146`, `fixtures/verilog/02_alu_hier.v:63` | 단자를 어느 핀 좌표에 연결할지 미정 | 위치 인수인 `u_dec`, 이름 인수인 `u_rf`, 상수만 물린 Yosys 핀을 배선 | 핀 순서를 추측하면 다른 핀에서 선이 출발하고, 빈 `net_ids`에 선을 만들면 상수가 가짜 넷이 된다. | **수정** · A가 배선 대상 넷마다 원본 NetId와 단자(고정 I/O 좌표 또는 셀 인덱스·핀 오프셋)를 넘긴다. 필터링 후의 배열 인덱스는 원본 NetId와 다를 수 있다. 이름·위치 인수와 실제 `net_ids`를 쓰고 B의 HPWL과 C의 A*가 같은 접점을 쓴다. (`tests/yosys_netlist.rs:304`) |
| `docs/PHASE3_PLAN.md:26`, `docs/PHASE3_PLAN.md:28`, `src/scene.rs:105`, `src/export/svg.rs:70`, `src/schematic/mod.rs:418` | `DIE(0) == BLOCKS`이며 회로도 포트도 마스크용 사각형임 | 셀 위 메탈을 Plotter로 저장하거나 포트 사각형을 가로지르는 회로도를 출력 | 기존 exporter에 셀 1개와 가로 메탈 1개를 넣자 Dark의 x=5→85 선이 Plotter에서 5→25와 65→85로 잘렸다. `BLOCKS`만 수집하면 회로도 포트의 기존 가림도 빠진다. | **수정** · P&R ID를 회로도와 분리한다. 회로도 배선에는 기존 마스크를, 물리 배선에는 빈 마스크를 전달한다. 해칭용 텍스트 수집은 별도로 유지한다. (`src/export/svg.rs:74`, `src/export/svg.rs:94`, `src/export/svg.rs:236`) |
| `docs/PHASE3_PLAN.md:43`, `docs/PHASE3_PLAN.md:77`, `src/scene.rs:334`, `src/tui/app.rs:242`, `src/tui/app.rs:307` | `show_congestion`, 레이어 가시성, 매 프레임 새 Scene | `3`으로 히트맵을 켠 뒤 한 스텝 진행하거나 `v`로 전환 | 생성 때 타일을 빼면 레이어를 켜도 빈 화면이다. 가시성을 인덱스로 복사하면 회로도의 Wires와 P&R의 Congestion이 설정을 물려받는다. | **단순화** · 타일 데이터가 있는 프레임은 타일을 생성하고, 모드별 레이어 가시성을 프레임 교체 뒤에도 적용한다. `t`와 세 번째 레이어 키는 같은 값을 뒤집는다. 숫자키는 목록 순서에 대응하므로 ID 재사용이 필요 없다. |
| `docs/PHASE3_PLAN.md:30`, `src/verilog.rs:407`, `src/tui/app.rs:292`, `src/tui/app.rs:305`, `src/tui/view.rs:209` | `InstanceId`는 모듈 안의 인덱스이고 `relayout`은 항상 회로도를 생성 | 재생 중 `rv32i_top > u_core`로 진입하거나 검색으로 다른 계층 이동 | 부모의 늦은 프레임을 자식 경로에 붙이면 클릭한 셀과 Inspector가 다르거나 인덱스를 벗어난다. 기존 경로로 재배치하면 화면이 회로도로 돌아간다. | **수정** · 경로 변경 시 현재 모드의 Scene으로 교체하고 이전 수신기를 버린다. 같은 모듈에서 `v`는 선택을 보존하고 새 좌표에서 맞춘다. assign은 기존 회로도와 같은 대표 출력 넷을 고른다. (`src/schematic/mod.rs:463`) |
| `docs/PHASE3_PLAN.md:39`, `docs/PHASE3_PLAN.md:57`, `docs/PHASE3_PLAN.md:66`, `src/tui/mod.rs:118`, `src/tui/mod.rs:128` | 프레임마다 누적 데이터를 복사하는 계약과 입력 대기 | 키 없이 재생, 일시정지 뒤 `.` 또는 `r` | 기존 `event::read`는 입력까지 막힌다. 도착한 프레임을 한 번에 표시하면 중간 배치가 건너뛰어지고, 누적 HPWL·경로를 매번 보관하면 과거 샘플과 선분이 반복 저장된다. | **단순화** · UI는 수신한 스냅샷과 재생 위치를 구분한다. 재생 시각에 한 장, 정지 중 `.`에 한 장을 표시하고 현재 위치까지의 HPWL로 Sparkline을 그린다. 프레임 수신·재생이나 기존 watch가 활성일 때 poll하고 입력이 준비됐을 때만 read한다. |
| `docs/PHASE3_PLAN.md:13`, `docs/PHASE3_PLAN.md:37`, `docs/PHASE3_PLAN.md:58`, `docs/PHASE3_PLAN.md:76`, `src/main.rs:80` | 비아의 층 정보 누락, 점유 페널티와 완료 판정 | 다핀 넷이 층을 바꾸거나 혼잡한 배치를 SVG로 저장 | `(net,x,y)`만으로는 M1↔M2와 M2↔M3를 구별할 수 없다. 빈 경로도 직교·교차 0을 만족하고 CLI의 기존 저장 메시지에는 미배선 수가 없다. | **수정** · 인접층 전환의 하위 층을 남긴다. 서로 다른 넷은 같은 격자점·층을 점유할 수 없게 하고, 모든 단자가 이어진 넷만 X/Y에 센다. 부분 결과를 저장할 때 CLI에도 X/Y를 표시한다. |
| `docs/PHASE3_PLAN.md:58`, `docs/PHASE3_PLAN.md:66`, `src/render/box_tui.rs:317`, `tests/render_export.rs:171` | Box가 화면 좌표 하나에 모든 선 방향을 합침 | 명시적 `--surface box`에서 비아 없는 M1·M2 교차를 봄 | 서로 다른 층의 선이 한 `┼`로 합쳐져 접속처럼 읽힌다. | **수정** · P&R에서는 메탈층 경계에서 Box의 방향 누적을 끊어 위층 선을 표시하고 실제 접속에 Via 글리프를 찍는다. 기존 회로도의 교차 글리프는 기존 테스트로 확인한다. |
| `docs/PHASE3_PLAN.md:56`, `docs/PHASE3_PLAN.md:57`, `docs/PHASE3_PLAN.md:75`, `tests/verilog_fixtures.rs:136` | 개별 셀 폭만 검사하는 Core 확장 | 여러 셀이 한 행을 선호하거나 `01_counter.v`의 assign 셀 하나를 배치 | 왼쪽부터 밀기만 하면 행 끝의 셀이 Core를 벗어날 수 있다. 셀 하나로 서로 다른 두 셀을 뽑는 스왑도 성립하지 않는다. | **수정** · 셀 폭의 합이 행 용량을 넘으면 여유 행으로 보내고 필요하면 행을 늘린다. 가능한 이동만 고르고, 이동이 없어도 현재 배치를 라우터에 넘긴다. |
| `docs/PHASE3_PLAN.md:8`, `docs/PHASE3_PLAN.md:32`, `docs/PHASE3_PLAN.md:57`, `docs/PHASE3_PLAN.md:58` | PRNG 15줄, 100ms, 20~40장, Prim MST, 재시도 4회 | 같은 seed로 실행하거나 혼잡한 넷에서 재배선 | PRNG 줄 수는 결과에 영향이 없다. 같은 배치도 기기에 따라 100ms를 넘을 수 있고, 재시도 상한에 걸리면 미배선 넷이 남는다. | **제거·지연** · 줄 수와 시간 합격선을 제거한다. 프레임 간격·반복 횟수·60% 사용률은 내부 기본값으로 둔다. 처음에는 다핀의 다음 단자를 기존 트리에 잇고, 실제 미배선 사례가 있을 때 MST의 효과를 비교한다. |

## 과구현을 유발하는 문구와 대체안

- `docs/PHASE3_PLAN.md:21` “기존 타입의 Copy/Eq” → “기존 `DesignRef`와 `ModuleKind`의 값 의미를 보존하고 `Layer`는 현재처럼 Clone/Eq로 쓴다.” `Layer`는 이름을 소유하며 Copy가 아니다. (`src/scene.rs:117`)
- `docs/PHASE3_PLAN.md:28` “5개 테스트를 100% 유지…원천 차단” → “기존 플로터 테스트를 통과하고, 표준셀 위를 지나는 메탈 선분의 두 끝과 중간 구간이 SVG에 이어져 있다.”
- `docs/PHASE3_PLAN.md:54` “소유 파일 (Strict)” → “A·B·C는 각각 매핑·배치·라우팅을 맡는다. 공통 타입과 모듈 등록은 통합 담당자가 해당 구현과 함께 빌드한다.”
- `docs/PHASE3_PLAN.md:66` “전수 P&R…100% 호환” → “열거한 네 입력은 각각 한 번 통합 경로로 실행한다. 엔진 테스트에서 동일 seed 결과와 기하 조건을 비교하고, TUI에서 계층 이동·재생·선택을, CLI에서 세 테마의 출력을 확인한다.”

## 유지해야 할 것

- **요청한 동작과 검증.** 외부 PDK 없는 매핑, Floorplan, 초기 배치와 SA, 3층 A*와 rip-up/reroute, 라이브 재생·HPWL·혼잡도, 레이어드 SVG 및 기존 테스트를 유지한다. 동일 seed 비교에는 넷·동점 후보의 순서도 고정한다. 최종 best, 초기값, HUD에는 같은 HPWL 정의를 쓴다. (`docs/PHASE3_PLAN.md:7`, `docs/PHASE3_PLAN.md:12`, `docs/PLAN.md:138`)
- **실제 입력과 조작.** `pc_reg`는 구조 IR에 셀이 없어 핀과 Die만 그리는 정상 입력이다. 배선 대상도 0이면 HUD에 개수만 표시한다. `h`의 좌측 팬, `t`의 히트맵, 명시적 서피스 선택을 살린다. P&R 자동 선택의 텍스트 기본값만 HalfBlock으로 지정하면 기존 회로도의 tmux/Box 동작을 보존할 수 있다. (`fixtures/verilog/04_rv32i_mini/if_stage.v:1`, `src/tui/app.rs:607`, `src/render/mod.rs:145`, `tests/render_surfaces.rs:551`)

## 착수 순서와 생략 시 사용자 결과

1. **P3.0** — 단자 좌표·원본 참조·프레임 순서를 정하고 Via를 Box, 공용 픽셀 윤곽, SVG에 함께 연결한다. 픽셀 윤곽은 HalfBlock·Braille·그래픽이 공유한다. 별도 물리 렌더러와 레이어 불투명도 설정은 생략한다. 사용자는 HalfBlock에서 알파 혼합, Braille에서 색 있는 윤곽, Plotter에서 획을 본다. Dark SVG는 알파를 무시하고 Light는 0.2를 고정한다. SVG에도 셀의 반투명을 적용하려면 `paint`에서 채움 알파를 반영한다. (`src/render/geom.rs:128`, `src/render/pixel.rs:203`, `src/render/raster.rs:82`, `src/render/halfblock.rs:29`, `src/render/braille.rs:50`, `src/export/svg.rs:329`)
2. **Wave 1** — A의 넷리스트·Floorplan과 단계별 호출 형식을 먼저 컴파일한다. 그 예제로 B·C를 병렬 검증하고, 첫 배치와 최종 배치의 Core 경계·비겹침, 대표 다핀 넷의 실제 연결을 확인한다. 별도 알고리즘 플래그와 평탄화는 생략한다. 사용자는 같은 seed의 한 경로를 재현하고 자식 모듈은 드릴다운해서 본다. (`docs/PHASE3_PLAN.md:13`, `docs/PHASE3_PLAN.md:84`, `docs/PHASE3_PLAN.md:85`)
3. **Wave 2** — 기존 `LoadConfig`와 `export_svg`를 재사용한다. 제안하는 기본 동작은 `pnr`에서 최종 배치 열기, `--animate`에서 첫 프레임부터 재생, `export --mode pnr`에서 최종 Scene 저장이다. 새 파서·영구 재생 캐시는 생략한다. `--top`·`-I`·`-D`·JSON을 같은 방식으로 열고, 앱을 다시 열면 같은 seed로 재계산한다. 상단 모드명과 도움말도 함께 전환해야 P&R 사용자가 현재 뷰와 키를 찾을 수 있다. (`src/main.rs:72`, `src/tui/mod.rs:53`, `src/tui/view.rs:22`, `src/tui/view.rs:118`)

## 이견 (Objections)

- **부분 배선의 수치만으로 데모를 통과시키지 않는다.** 임의의 혼잡 입력에는 X/Y가 유용하다. 지정 데모에서는 배선 대상으로 만든 넷의 모든 단자가 연결됐는지 검증해야 빈 SVG가 합격하는 일을 막는다. 4회는 조정할 탐색값으로 두고, 실제 미배선 넷을 기준으로 바꾼다. (`docs/PHASE3_PLAN.md:11`, `docs/PHASE3_PLAN.md:13`, `docs/PHASE3_PLAN.md:76`)
- **상위 계획과 다른 동작은 한쪽으로 정한다.** 상위 계획의 `r`은 재실행이고 Phase 3안은 다시 재생한다. 현재 입력·seed에서 `r`은 저장된 프레임의 처음으로, `h`는 기존 팬으로 정하면 사용자 동작이 명확해진다. 상위 계획의 밀도 페널티와 새 안의 가중 HPWL도 구분해, SA 비용을 바꾸더라도 완료 판정에 표시하는 HPWL의 정의는 하나로 정한다. (`docs/PLAN.md:134`, `docs/PLAN.md:142`, `docs/PHASE3_PLAN.md:57`, `docs/PHASE3_PLAN.md:66`)
