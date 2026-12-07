# Phase 4 계획 검수

## 핵심 판정

**범위와 두 Wave는 적정하다. P4.0은 좌표·레이어·선택의 의미를 먼저 정하고 공통 구현은 줄여야 한다.** 1,850줄은 네 트랙만 합한 값이다. P4.0의 렌더러·SVG 작업량이 빠졌고 B/C 예산도 본문과 표에서 뒤바뀐다. A(계층 조회), B(GDSII), C(DEF/LEF·이름 대응)는 같은 셀을 입력·조회하는 예제로 계약을 맞춘 뒤 병렬화한다. D(Split·CLI)의 담당 파일에 전체 레이아웃을 내보내는 SVG 경로를 포함한다. (`docs/PHASE4_PLAN.md:9`, `docs/PHASE4_PLAN.md:31`, `docs/PHASE4_PLAN.md:58`, `docs/PHASE4_PLAN.md:59`, `docs/PHASE4_PLAN.md:60`, `docs/PHASE4_PLAN.md:68`)

기준 커밋 `0109354`에서 `cargo fmt --check`, `cargo clippy --locked --offline --all-targets -- -D warnings`, `cargo test --locked --offline` 통과. 기존 테스트 113개가 성공했고, 외부 Yosys가 필요한 1개는 저장소의 지정대로 제외됐다. (`tests/yosys_netlist.rs:554`)

## 과설계와 실제 코드 대조

| 위치(file:line) | 항목 | 일반 사용에서 발동 조건 | 유지 vs 제거·수정 시 사용자가 보는 결과 | 권장 조치 |
|---|---|---|---|---|
| `docs/PHASE4_PLAN.md:27`, `src/main.rs:107`, `src/main.rs:146`, `src/tui/app.rs:111`, `src/tui/view.rs:229`, `src/scene.rs:382` | 물리 파일 단독 열기에도 RTL top이 필요함 | RTL 없이 `layout chip.gds` 또는 `export chip.def` 실행 | 기존 로더로 보내면 Verilog 파싱을 시도한다. 빈 Design은 초기화에서 멈추고 Inspector도 선택 전에 RTL 모듈을 읽는다. | **수정** · 물리 top·메타데이터로 진입하고 동반 RTL만 `LoadConfig`로 연다. 혼합 입력의 물리 `--top`과 RTL top은 독립적으로 해석한다. |
| `docs/PHASE4_PLAN.md:32`, `docs/PHASE4_PLAN.md:39`, `docs/PHASE4_PLAN.md:58`, `src/scene.rs:380`, `src/scene.rs:424`, `src/scene.rs:439` | 셀별 R-tree에 더해 팬할 때마다 임시 Scene까지 재색인 | 큰 배열을 연속 팬하거나 겹친 도형을 클릭 | 렌더러의 `visible_items_in` 선형 순회에 트리 생성 비용이 더해진다. 조회 순서대로 그리면 위층과 클릭 대상이 달라진다. `RTree`를 필드로 넣으면 기존 `Scene`의 `PartialEq` 파생도 깨진다. | **지연** · 셀별 인덱스를 로드 때 구성한다. 가시 후보만 기존 순서(레이어 z, 원본 순번)로 그리며 히트는 허용 오차 안에서 최상단을 고른다. 두 번째 트리는 클릭 병목이 실측되면 추가한다. [rstar 0.14의 RTree 구현](https://docs.rs/rstar/0.14.0/rstar/struct.RTree.html#trait-implementations) |
| `docs/PHASE4_PLAN.md:41`, `docs/PHASE4_PLAN.md:58`, `docs/PHASE4_PLAN.md:68`, `src/tui/app.rs:306`, `src/tui/app.rs:473`, `src/render/minimap.rs:25` | 가시 장면과 칩 전체 경계 혼용 | 반대 창 밖의 `u_alu`를 선택해 `c`를 누르거나 확대 뒤 `f`를 누름 | 가시 Scene만 주면 `center_on`이 화면 밖 셀을 못 찾고 긴 넷의 보이는 부분만 센터링한다. Fit과 미니맵도 잘린다. | **수정** · 셀·넷별 전체 월드 bbox(넷은 선분 합집합)와 칩 bounds를 물리 모델에서 얻는다. `c`는 반대 창만 옮겨 재조회하고, 미니맵은 칩 경계에 저배율 개요와 현 뷰포트를 그린다. |
| `docs/PHASE4_PLAN.md:37`, `docs/PHASE4_PLAN.md:60`, `src/ir.rs:235`, `src/ir.rs:249`, `src/verilog.rs:407`, `src/tui/view.rs:255` | 공유 셀의 도형에 배치별 RTL 참조 기록 | 같은 매크로를 두 번 놓거나 서로 다른 계층의 `u_alu`를 선택 | 공유 도형을 수정하면 두 배치가 함께 밝아질 수 있다. `InstanceId`는 모듈 내 번호이고 Inspector는 넷의 모듈 ID도 무시한다. | **수정** · 원본 물리 ID를 보존하고 배치 경로별로 RTL 경로와 참조를 연결한다. 정확한 경로·이름을 먼저 찾고 접미·버스 기본명은 대응이 유일할 때 쓴다. 가시 배치에만 선택 참조를 붙인다. |
| `docs/PHASE4_PLAN.md:31`, `docs/PHASE4_PLAN.md:59`, `src/render/minimap.rs:44`, `src/render/box_tui.rs:295`, `src/render/pixel.rs:136`, `src/scene.rs:278` | 빠진 Polygon 소비자와 폭 있는 PATH | 회전한 셀, L자 경계 또는 굵은 배선을 확대 | 미니맵의 match에 Polygon 분기가 빠져 빌드가 막힌다. Box의 기존 선은 대각선을 ㄱ자로 꺾고, `Polyline`은 물리 폭을 잃는다. 넓은 면의 화면 밖까지 색칠하면 확대 시 느려진다. | **수정** · 물리 PATH를 폭 있는 다각형으로 변환하고 같은 닫힌 경계로 그리기·범위·선택을 처리한다. 미니맵은 윤곽을 쓰고, 텍스트 렌더러의 선·채움 반복은 캔버스에서 자른다. |
| `docs/PHASE4_PLAN.md:29`, `docs/PHASE4_PLAN.md:30`, `docs/PHASE4_PLAN.md:58`, `src/scene.rs:127`, `src/scene.rs:418`, `src/render/box_tui.rs:145`, `src/export/svg.rs:96` | 레이어 ID·패널 순번·가시성/불투명도 배열 | 첫 물리층(ID 100)을 숨기거나 패널에서 불투명도를 바꾼 뒤 팬 | ID를 배열 첨자로 쓰면 첫 키부터 빗나간다. 새 Scene에만 설정하면 다음 프레임에 되돌아간다. 기존 `is_pnr()`는 ID 10 이상을 이미 포함한다. | **단순화** · 가시성과 알파는 물리 레이어 목록에 저장하고 숫자키·패널 행을 해당 ID에 대응시킨다. 물리층의 Plotter 마스크 제외와 층간 Box 선 분리에 같은 판정을 쓴다. |
| `docs/PHASE4_PLAN.md:29`, `src/render/halfblock.rs:24`, `src/render/raster.rs:214`, `src/render/braille.rs:39`, `src/render/box_tui.rs:108`, `src/export/svg.rs:326` | 출력별 알파 처리 | 겹친 두 층에서 `o`를 누르고 서피스를 전환하거나 SVG 저장 | HalfBlock·래스터는 알파를 합성하지만 Box·Braille의 RGB 변환은 알파를 버린다. SVG도 채움에만 알파가 반영돼 획이 그대로 남는다. | **수정** · 도형 알파와 레이어 알파를 한 번 결합한다. 문자 셀은 밑색과 합성한 표시색, 픽셀은 기존 혼합, SVG는 채움·획의 opacity를 쓴다. 기존 Light 채움과 Plotter 윤곽을 보존한다. |
| `docs/PHASE4_PLAN.md:15`, `docs/PHASE4_PLAN.md:58`, `src/export/svg.rs:18`, `src/export/svg.rs:58`, `src/export/svg.rs:320`, `src/export/svg.rs:650` | SVG가 뷰포트 LOD와 회로도 셀 축척을 상속 | `export chip.gds --layers met1,via`로 작은 비아와 정사각형을 저장 | 화면용 쿼리로 출력하면 작은 비아가 사라진다. 기존 10×20 배율과 반 셀 오프셋은 도형을 늘이고 옮긴다. 소수 한 자리 출력은 작은 좌표를 합칠 수 있다. | **수정** · 선택한 물리 top 전체를 화면 LOD 없이 순회하고 이름을 해석한 층만 기존 z 순서로 출력한다. 물리 viewBox와 도형에는 동일한 원점·등방 배율을 쓰고 DBU 단위의 차이를 보존한다. |
| `docs/PHASE4_PLAN.md:68`, `src/tui/app.rs:236`, `src/tui/app.rs:249`, `src/tui/app.rs:277`, `src/tui/live.rs:129`, `src/render/gfx.rs:62` | Split에서 키·마우스·재생·그래픽 출력의 대상 | 오른쪽 창에서 두 점을 찍거나 패널에서 `j`/Space를 누름. 재생 중 Split 진입 | 현재 마우스 원점과 카메라는 하나다. 패널 조작이 팬·재생으로 새고, P&R은 Split에서 tick을 못 받는다. Kitty는 두 캔버스가 같은 이미지 ID를 덮어쓴다. | **수정** · Tab 순서에 두 캔버스와 레이어 패널을 넣는다. 패널 키·측정 클릭을 먼저 처리하고 창별 내부 Rect·카메라를 쓴다. 표시 중인 P&R에 tick을 보내고 Kitty ID는 창별로 둔다. |
| `docs/PHASE4_PLAN.md:58`, `docs/PHASE4_PLAN.md:68`, `docs/PHASE4_PLAN.md:77`, `docs/PHASE4_PLAN.md:80`, `docs/SPEC.md:184`, `docs/SPEC.md:217` | `--pdk-file` 오버라이드와 LEF 없는 기본 박스 | 기본 프리셋으로 열거나 LEF 없이 배치 좌표를 조사 | 기본 프리셋 사용자는 오버라이드를 쓰지 않는다. 임의 크기 박스는 실제 셀 외곽처럼 보인다. | **지연 / 수정** · 사용자 TOML 병합은 실제 요청까지 미룬다. DEF 단독에서는 배치 원점·이름·알려진 배선을 보이고 LEF가 있으면 실치수 외곽과 핀을 그린다. |

## 과구현을 유발하는 문구와 대체안

- `docs/PHASE4_PLAN.md:22` “기존 113개 테스트를 깨지 않고” → “기존 회귀 검사를 실행한다. RTL의 두 번째 `v`는 Split, 세 번째는 Schematic을 기대하도록 바꾸고 선택·모드별 레이어 보존 검사는 두 전환에서 확인한다.” 현재 테스트는 두 번째 키에서 Schematic을 단언한다. (`tests/pnr_integration.rs:394`)
- `docs/PHASE4_PLAN.md:32` “인덱스 보유 시 O(log N + k) 쿼리 및 히트 테스트” → “뷰포트와 겹치는 후보를 셀 인덱스에서 찾는다. 가시층·도형 선택·그리기 순서를 적용한 최종 프레임을 100k+ 샘플에서 잰다.”
- `docs/PHASE4_PLAN.md:60` “기존 Option<DesignRef> 하이라이트만으로 양쪽 창이 즉시 동기화” → “대응하는 배치를 클릭하면 두 창에서 같은 인스턴스 또는 넷이 밝아진다. 반대 창 밖의 대상도 `c` 한 번으로 보인다.”
- `docs/PHASE4_PLAN.md:76` “오류/경고를 표시한다” → “선택한 top 전개 중 순환을 발견하면 로더가 순환 셀 이름을 담은 오류 한 건을 반환한다.” 뷰포트마다 경고하거나 부분 결과 상태를 추가할 필요가 없다.

## 유지해야 할 것 (스킬 §3)

- GDSII의 BOUNDARY·PATH·TEXT·SREF·AREF, DEF/LEF의 배치·핀·일반/특수 배선, 세 PDK 프리셋, 불투명도·깊이·거리 도구, Split 양방향 선택·센터링, 레이어 SVG는 완료 조건이다. 미니 P&R은 이미 셀과 넷에 부여한 원본 참조를 쓴다. (`docs/PHASE4_PLAN.md:11`, `docs/PHASE4_PLAN.md:13`, `docs/PHASE4_PLAN.md:15`, `src/pnr/netlist.rs:50`)
- AREF의 가시 행·열 제한은 큰 배열을 확대하는 데 필요하다. 미등록 층은 이름·색을 부여해 표시하고, 잘못된 top·레이어명·파일은 로드 시 한 번 설명한다. 기존 테스트와 SVG의 XML 이스케이프·저장 파일명 처리를 유지한다. (`docs/PHASE4_PLAN.md:59`, `docs/PHASE4_PLAN.md:78`, `docs/PHASE4_PLAN.md:79`, `src/export/svg.rs:654`, `src/tui/app.rs:659`)

## 착수 순서와 생략 시 사용자 결과

1. **P4.0 — 좌표계를 고정한다.** GDS 정수 좌표에 DBU당 미터 × 10⁶을 곱하고 DEF 정수 좌표는 DBU/μm로 나눈다. LEF 실수 길이는 이미 μm다. 칩의 +Y 위 좌표에서 셀 회전·반사·배열 이동을 합성하고 화면 변환에서 Y를 한 번 뒤집는다. 클릭·눈금자는 같은 변환의 역을 쓴다. 이 경계가 빠지면 핀 위치와 dy 부호가 틀린다. 물리 Fit은 칩과 창 크기로 계산한다. 기존 최소 줌 0.15로는 폭 100칸에 1,000μm가 들어가지 않는다. (`docs/PHASE4_PLAN.md:34`, `docs/PHASE4_PLAN.md:38`, `src/scene.rs:481`, `src/scene.rs:516`) [GDSII 단위](https://docs.rs/gds21/0.2.0/gds21/struct.GdsUnits.html) · [LEF·DEF 거리 단위](https://github.com/The-OpenROAD-Project/OpenROAD/blob/master/docs/contrib/DatabaseMath.md)
2. **Wave 1 — A·B·C의 입출력을 맞춘다.** 의존성은 실제 로드 예제로 한 버전을 고정하고 모듈은 구현과 함께 등록한다. 두 로더는 공통 프리셋을 읽고 미등록 층은 파일별로 등록한다. 항상 μm인 `unit_label`과 표시처 없는 `CrossProbeStats`는 뺀다. 2.0/0.35셀은 조정 가능한 내부 LOD 값으로 두고 좁고 긴 배선은 길이까지 고려한다. 사용자는 배율·깊이만 조절해 배선을 추적할 수 있다. (`Cargo.toml:7`, `docs/PHASE4_PLAN.md:24`, `docs/PHASE4_PLAN.md:42`, `docs/PHASE4_PLAN.md:58`, `docs/PHASE4_PLAN.md:60`)
3. **Wave 2 — 양방향 선택과 출력을 실제 조작으로 확인한다.** 회로도에서 반대 창 밖의 셀·넷을 골라 `c`로 이동하고, 레이아웃을 클릭해 회로도 하이라이트를 확인한다. 두 번째 창에서 잰 두 점의 dx·dy와 화면 LOD가 생략한 비아의 SVG 출력을 확인한다. LVS는 생략한다. 대응 이름이 모호한 GDS 라벨은 물리 Inspector에서 읽을 수 있다. (`docs/PHASE4_PLAN.md:14`, `docs/PHASE4_PLAN.md:68`, `docs/PHASE4_PLAN.md:88`)

## 이견 (Objections)

- **성능 판정은 실제 파일을 여는 경로에서 한다.** 메모리에서 만든 도형만 재면 파싱 중 RSS를 놓친다. release에서 100k+ 폴리곤 GDSII·DEF를 읽고 창 크기를 고정해 전체 보기와 밀집 영역을 팬·줌한다. 쿼리+렌더 < 33 ms와 로딩 중 최대 RSS < 250 MB를 기록한다. 순간 `VmRSS` 한 번은 피크를 놓친다. Linux 성능 실행과 macOS·debug의 기능 테스트를 분리한다. (`docs/PHASE4_PLAN.md:12`, `docs/PHASE4_PLAN.md:58`, `docs/PLAN.md:163`, `docs/SPEC.md:273`, `docs/SPEC.md:274`)
- **줄 수를 줄일 때는 중복 인덱스와 프리셋 오버라이드부터 덜어낸다.** 폭 있는 배선, 등방 SVG, `v` 전환 후 선택 보존은 사용자가 확인할 수 있는 결과다. Plotter의 회로도 가림과 셀 위 메탈 보존도 기존 테스트로 계속 검증한다. (`docs/PHASE4_PLAN.md:9`, `src/export/svg.rs:73`, `tests/svg_plotter.rs:189`, `tests/pnr_integration.rs:170`, `tests/pnr_integration.rs:367`)
