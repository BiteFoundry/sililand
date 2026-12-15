# Phase A 구현 계획 독립 검수

**판정은 수정 후 착수 권고입니다. 필수 수정 28건, 보완 권고 7건입니다.**

| 단계 | 필수 수정 | 보완 권고 | 먼저 확정할 사항 |
|---|---:|---:|---|
| A1 | 9 | 2 | 칩 좌표 교차, 실제 층 연결, 도크와 Sixel 갱신 |
| A2 | 13 | 2 | 시뮬레이션 가능한 IR, 게이트 평가, 시간·설계 소유권 |
| A3 | 5 | 2 | 모달 입력, 레슨 초기 상태, 미션 및 Help 회귀 |
| 공통 | 1 | 1 | 공개 API 호환 범위, 규모와 측정 기준 |

가장 먼저 **F10·F28의 공개 API 제약**과 **F18의 Lab 7 초기값**을 결정해야 한다. 현 계획대로라면 기존 Rust 호출부가 깨지고, Lab 7에서 어떤 정상 입력을 넣어도 두 레지스터가 계속 0이다. 기존 BVH, 셀 파서, 파형 렌더러와 모달은 재사용할 수 있다.

## 검수 기준과 확인 범위

- `main d047371`, `Cargo.toml:1-4,22-41,51-52`의 0.4.2, Edition 2024, 기존 의존성과 unsafe 금지 조건을 기준으로 삼았다. 아래 **P**는 `docs/PHASE_A_LEARNING_V2_PLAN.md` v1.0, **S**는 `docs/SPEC_LEARNING_V2.md`이며 숫자는 파일의 1부터 시작하는 줄 번호다. F는 확정 스펙이나 기존 동작과 충돌하는 항목, R은 보완 제안이다.
- `src/`, `tests/`, `benches/`의 구조체 생성부와 입력·렌더·파서 경로를 대조했다. 기존 `target/debug/deps`에서 각 대상의 최신 테스트 실행 파일 17개로 **관련 테스트 43개 통과**를 확인했다. 물리 계층 5, 그래픽·룰러 4, 파서·넷리스트 8, 파형 5, Lab 로더·E2E 10, Lab·Help UI 11개다. 재빌드나 전체 765개 실행은 하지 않았다.
- `mini_stdcell.lib`의 18개 셀 출력식과 `alu_syn.vg`의 27개 인스턴스를 메모리에서 별도 추출했다. 조합 16셀의 이진 입력 130조합을 평가하고, 실제 배선에서 레지스터 상태별 유효 제어 입력 64조합을 열거했다. 아래의 신규 기능 재현은 구현 후 돌릴 검증 절차다. Phase A 제품 코드, 실제 터미널 출력과 성능은 아직 검증 대상이다.

## A1 · 물리 단면

### F01 · DRC 좌표와 계층 변환의 기준을 한 곳으로 통일

**근거** [P:97-107](PHASE_A_LEARNING_V2_PLAN.md#L97), [S:58-68](SPEC_LEARNING_V2.md#L58), `src/phys/mod.rs:48-55,527-545,575-602`, `src/phys/drc.rs:23-34`, `src/phys/hier.rs:345-389,465-489,544-580,646-650,722-737`.

**재현** `fixtures/synopsys/alu_drc.rve:5-12`의 첫 위반은 칩 y=24..24.1이다. 월드 (18,−24.05)→(28,−24.05)로 자르면 t=0.2..0.8이다. `bbox_um`에 월드→칩 변환을 또 하면 빠진다. 45° 회전 사각형은 변환한 AABB 모서리를 지나는 선에 거짓 교차가 생긴다.

**수정** UI와 `bounds_of`는 월드, 엔진 입구에서 두 점만 `world_to_chip`으로 변환하고 DRC는 `bbox_um` 그대로 비교한다. `world_bbox()`는 화면용이다. 각 배치의 누적 변환을 역변환해 **두 끝점**을 로컬에 놓고 Rect와 Polygon을 판정한다. t는 그대로 보존된다. `array_range`에 부모 로컬 질의와 0번 배치 bbox를 주고 부모 축의 격자 이동을 더한 뒤 `then(parent)`로 합성한다. 부호 있는 스텝·공선 격자·중첩 회전/반사/배율과 소수 참조 선형 순회도 포함한다. `depth=0`에서 최상위 실제 도형부터 처리하고 깊이 한계에서는 자식만 생략한다. 화면 LOD와 요약 상자는 사용하지 않는다.

### F02 · 점 비아가 BVH에서 탈락하고 짧은 선에서 잘린다

**근거** [P:100-104](PHASE_A_LEARNING_V2_PLAN.md#L100), [S:63](SPEC_LEARNING_V2.md#L63), `src/phys/mod.rs:96-108,228-232,290-308`, `src/phys/hier.rs:26-27,421-423,536-568`, `src/phys/def_lef.rs:987-1002`, `src/phys/die_map.rs:28-29`.

**재현** (0,0)→(1,0) 옆 (0.5,0.1)의 Via는 거리 조건을 만족해도 점 bbox가 선 AABB 밖이다. 길이 0.1 µm인 선의 시작점에 비아가 있으면 `min(0.5)` 때문에 절반만 남는다. 배율 2인 참조의 로컬 거리 0.1은 칩에서 0.2다.

**수정** 스펙의 0.15 µm를 **최상위 칩 단위**로 둔다. 먼저 선 bbox를 그만큼 확장해 ref_tree·AREF·shape_tree까지 보수적으로 전달한다. 점을 칩으로 올려 유한 선분의 최단거리로 판정한다. 로컬에서 검사한다면 반경은 `0.15 / 누적 |mag|`다. 투영 구간 `t_proj ± 0.15/L`을 [0,1]과 교집합하고 최소 한 열은 그릴 때만 적용한다. 정의된 DEF via의 실제 Rect는 별도로 교차한다. 화면 마커 0.72와 die map 한 변 0.2는 다른 용도다.

### F03 · 꼭짓점·공선·오목부와 서로 끼어든 동일 넷 구간

**근거** [P:91-106](PHASE_A_LEARNING_V2_PLAN.md#L91), [S:60-65](SPEC_LEARNING_V2.md#L60), `src/phys/mod.rs:41-55,114-123`, `src/phys/hier.rs:504-507`.

**재현** 마름모의 좌우 꼭짓점을 잇는 선은 각 꼭짓점을 두 변에서 집계한다. 사각형의 한 변을 따라가거나 U자 홈을 가로지르면 단순 페어링이 경계 구간을 잃거나 빈 홈을 채운다. 같은 층에 A[.1,.5], B[.2,.3], A[.4,.6]이면 t순 인접 병합도 A를 놓친다.

**수정** 직선 기준 부호가 바뀌는 변은 반개구간 규칙으로 한 번만 세고 접촉점과 공선 투영 구간을 구별한다. 직선 전체에서 parity를 구하고 [0,1]로 잘라 양 끝이 모두 내부인 경우까지 처리한다. 경계 포함·점 접촉 표시는 Rect와 통일한다. 같은 소유자끼리 먼저 합집합을 만든 뒤 층별로 t를 정렬한다. U자 2구간, 접선, 역방향 `[1−t1,1−t0]`, 중첩 넷을 검증한다. k개 교점 정렬 비용은 `O(V + k log k)`다.

### F04 · 이름 분류와 보이는 층만으로 Cut의 상대층을 정하면 잘못 연결된다

**근거** [P:49-72,137-139](PHASE_A_LEARNING_V2_PLAN.md#L49), [S:49-57](SPEC_LEARNING_V2.md#L49), `src/phys/pdk.rs:208-221,248-258`, `src/phys/def_lef.rs:26-28,395`, `src/phys/techmap.rs:82-97,143-151,175-180`.

**재현** sg13g2의 `TopVia1/2`는 `via*`에 걸리지 않는다. sky130의 `npc`를 기본 Metal로 그리면 licon의 하단이 npc에 붙는다. M2를 숨기면 V1과 V2 모두 M1↔M3를 잇는 것처럼 보인다. 원본 `PhysicalLayout.layers`도 사용된 층만 남긴다.

**수정** 대소문자와 별칭을 정규화하고 `(z_order, LayerId)` 순으로 아래 결과를 검증한다. 표에서 W는 기판 매립, F는 FEOL, C는 Cut, M은 배선이다. 모든 행에서 `prBoundary`를 제외하고 DEF의 `rows`와 두 `*Blockage`도 제외한다.

| 자료와 근거 | 낮은 z부터의 순서와 분류 |
|---|---|
| `src/phys/presets/sky130.toml:7-113,116-137` | nwell·nsdm·psdm(W), diff·tap·poly(F), npc(35, 아래 참조), licon(C), li1(M), mcon(C), met1(M), via(C), met2(M), via2(C), met3(M), via3(C), met4(M), via4(C), met5(M). tap=25, licon=40, li1=50, mcon=60이다. |
| `src/phys/presets/sg13g2.toml:6-99,103-137` | NWell·nSD·pSD(W 권고), Activ·GatPoly(F), Cont(C), Metal1..5(M) 사이 Via1..4(C), TopVia1(C), TopMetal1(M), TopVia2(C), TopMetal2(M). **Metal4=100, Via4=105, Metal5=110으로 Via4 정의는 있다.** |
| `src/phys/presets/generic.toml:5-97` | nwell(W), active·poly(F), contact(C), metal1..5(M) 사이 via1..4(C). |
| `fixtures/synopsys/mini_pdk.tf:113-218`, `fixtures/synopsys/mini_pdk.map:25-40` | diff·poly(F), li1·met1(M), via(C), met2(M), via2(C), met3(M), via3(C), met4(M). map의 met1:pin/label은 한 층이다. 두 파일에 licon·mcon은 없다. |

[S:56](SPEC_LEARNING_V2.md#L56)의 미분류 Metal 규칙에 `npc`와 `nSD/pSD` 예외를 명시한다. npc는 별도 마스크로 표시하거나 최소한 접속 후보에서 뺀다. licon은 해당 위치의 FEOL과 li1, mcon은 li1과 met1에 대응한다. 가시성 필터 전에 상대층을 정하고, 누락·숨김 또는 같은 t에 상대 금속이 없으면 다른 층으로 건너뛰지 말고 Cut 자체만 그린다. 실제 데이터에 없는 Via를 생성하지 않는다.

### F05 · 두 점 찍기와 일반 클릭·룰러·Esc가 같은 경로를 쓴다

**근거** [P:99,117,127-132,142-150](PHASE_A_LEARNING_V2_PLAN.md#L99), [S:30-43](SPEC_LEARNING_V2.md#L30), `src/tui/input.rs:112-134,169-170,220-230,262-263,399-465`, `src/tui/mod.rs:703-725`, `src/tui/ruler.rs:44-60`.

**재현** `picking=None`은 평상시와 첫 점 대기를 구분하지 못한다. `p → 우측 Down`에서 Canvas로 포커스가 바뀌고 Up은 룰러나 선택으로 간다. 같은 점 두 번 후 `j`는 길이 0으로 나눈다. 계획의 Esc는 포커스만 바꿔 단면이 남는다.

**수정** 편집 안 함·A 대기·B 대기(A)를 구별한다. 모달 → 도크/스트립 Down → 편집 중 해당 레이아웃의 이동 없는 클릭 → 룰러 → 일반 선택 순으로 한 번만 소비한다. Down에서 편집 포커스를 보존하고 드래그·다른 패널 Up·취소에는 점을 확정하지 않는다. `d`와 `p`는 동시 입력 대기를 해제하고 완성된 같은 패널 룰러만 채택한다. 동일점은 기존 선을 유지해 다시 찍도록 하며 엔진도 빈 결과와 층별 벡터 길이를 일치시킨다. `Esc`와 `X`는 단면 포커스에서 선·편집·도크를 함께 닫는다. 두 점 클릭이면 [S:38](SPEC_LEARNING_V2.md#L38)의 대안 중 하나를 충족한다.

### F06 · 도크 합산 높이와 포커스·히트 영역

**근거** [P:32-39,132-145](PHASE_A_LEARNING_V2_PLAN.md#L32), [S:44-46,70-76](SPEC_LEARNING_V2.md#L44), `src/tui/view.rs:185-257`, `src/tui/input.rs:365-388`, `src/tui/waveform.rs:491-500,601-618`, `tests/tui_waveform.rs:312-357`.

**재현** main=10에 X 8행이면 캔버스 내부가 0행이다. main=12에 스트립 3행과 X 8행이면 테두리 포함 1행만 남는다. 80×24의 중앙 폭은 30열이고 8행 도크에서 테두리와 눈금 한 행을 빼면 10서브행이다. sky130 전체는 한 층 한 서브행으로도 넘치며 글자 라벨은 한 행에 두 개를 붙일 수 없다.

**수정** 기존 W 단독의 10→6행, 내부 2행 테스트는 유지한다. 새 조합에서는 캔버스 외곽 4행을 먼저 남기고 스트립 3→1행 축약 후 남는 높이로 단일 도크를 결정한다. 부족하면 도크를 숨기고 면적·클릭·Tab·포커스를 함께 해제한다. 큰 창 X는 12–16행, 작은 창은 축 라벨을 포함해 스크롤 가능한 밴드를 쓴다. `t=1`은 마지막 열에 매핑하고 폭 0/1에서도 안전하게 처리한다. W가 없으면 X를 유지한다. `W ↔ X` 전환 힌트는 도크에, `0,L/2,L`은 하단에 둔다. `waveform_shown()`은 도크 종류까지 확인한다. 현재 순환은 Canvas → RightCanvas → Hierarchy → Layers → Inspector → Waveform 순이며 조건에 따라 생략된다. 일반 순서는 그대로 두고 표시된 새 패널만 넣는다.

### F07 · 뷰·Flow 전환 뒤 단면의 소유 패널과 물리 ID가 낡는다

**근거** [P:114-123,126-132](PHASE_A_LEARNING_V2_PLAN.md#L114), `src/tui/app.rs:452-477,1098-1135,1507-1521,1535-1554`, `src/tui/input.rs:271-299,342-359`, `src/tui/flow_session.rs:364-385`, `src/scene.rs:138-165`.

**재현** Lab 6에서 X를 켜고 `v`로 Split→Layout→Schematic을 돌리면 right가 계속 true일 수 있다. Flow는 `set_view` 없이 물리 데이터와 xprobe를 교체한다. P&R 오른쪽도 룰러를 허용하지만 칩 단위 레이아웃이 아니다.

**수정** `layout_shown()`과 현재 `pane_view`로 소유 패널을 산출한다. 같은 칩의 패널 이동은 선을 옮기고 이전 표면 키를 해제한다. Layout을 떠나거나 Flow 칩 교체 시 편집·캐시·이전 ID를 폐기하고 포커스를 정리한다. reload로 xprobe만 바뀌어도 다시 매핑한다. Lab 교체는 새 App 경로를 쓰고 같은 레슨 재선택은 유지한다. P&R 및 첫 Flow 대기 화면에는 X를 열지 않는다.

### F08 · Inspector에 모든 층의 폭과 RC가 나타나지 않는다

**근거** [P:140-148](PHASE_A_LEARNING_V2_PLAN.md#L140), [S:40-43,67-68](SPEC_LEARNING_V2.md#L40), `src/phys/hier.rs:178-196,345-350,504-507,544`, `src/phys/cross_probe.rs:118-123`, `src/tui/app.rs:966-987`, `src/tui/inspector.rs:38-88,378-391`, `src/phys/spef.rs:17-24,80-96`.

**재현** 선택을 유지하고 `h/l`만 누르면 현재 InspectorKey가 같다. ID 없는 LEF 도형은 상위 component를 잃을 수 있다. `self.selected`에 직접 대입하면 콘과 파형 선택 동기화가 빠진다.

**수정** `shape.ref_id.or(comp)`에서 물리 이름을 보존하고 xprobe 또는 물리 참조로 변환한다. 커서와 겹치는 **모든** 구간의 층·이름·단면 폭 `(t1−t0)L`을 Inspector에, 헤더에는 공간에 맞춘 요약과 `w`가 켜진 넷의 Ω·fF·Elmore ps를 표시한다. X 상태·선·깊이·커서 변화를 캐시 키에 넣거나 해당 표시만 재계산한다. Enter는 위에서 첫 식별 가능 대상에 `select_ref`를 호출한다. 미식별 도형을 다른 넷으로 대체하지 않는다.

### F09 · Sixel 키 합성과 정지 diff 조건이 서로 다르다

**근거** [P:29-31,141,157](PHASE_A_LEARNING_V2_PLAN.md#L29), [S:186-188](SPEC_LEARNING_V2.md#L186), `src/tui/ruler.rs:65-69,88-105`, `src/tui/view.rs:77-119,126-139,157-166`, `src/render/gfx.rs:182-204,233-251,308-333,418-431`, `tests/phase4_integration.rs:969-1009,1124-1176`, `tests/render_surfaces.rs:1556-1623`.

**재현** 선을 고정한 채 카메라만 움직이면 월드 좌표 키는 그대로다. 4개 룰러 좌표와 4개 단면 좌표 및 cursor_t를 4워드로 해시해 충돌 없음을 보장할 수 없다. `AlwaysUpdate`는 정지 프레임에도 마크를 재전송하며 기존 테스트가 그 동작을 요구한다. 동일 영역 모달 중 Gfx 배경만 동결하면 이동하는 텍스트가 모달 바깥에 남을 수 있다.

**수정** pane별 `render_camera`로 투영한 룰러·단면·커서와 유무를 완전 비교한다. 룰러 단독은 현 키를 유지하고 복합 상태는 이전과 다를 때만 바뀌는 구별 가능한 세대 키를 전달한다. 프레임당 표면마다 렌더 직전 한 번 호출하고 해제 시 `None`도 보낸다. 송신 원점은 비워 두고 선은 화면 안만 그린다. 동일 면적 모달 중에는 텍스트 위치도 동결하고 닫힘·크기 변경 시 최신 상태로 복원한다. **X 단독 정지는 전체 diff 0**이 되도록 배경 재송신 때만 마크를 강제하고, 룰러 병행 시 기존 마크 재전송과 **원점 diff 0**을 구분한다. 이동·제거·모달 닫힘에는 ECH 포함 원점 1회, 다음 프레임에는 0회다. Kitty의 이전 위치 placeholder 복원도 유지한다.

### 보완 권고

- **R01 · 인덱스 전제** — [P:97-100](PHASE_A_LEARNING_V2_PLAN.md#L97), `src/phys/mod.rs:195-209,245-253`, `src/phys/def_lef.rs:218-242,247-260`. 공개 unindexed 로더 결과를 직접 자르면 roots가 비어 있다. 뷰어는 기존 인덱스를 쓰고 공개 질의에는 `build_index` 전제를 명시하거나 비어 있는 트리만 선형 순회한다. 새 인덱스를 매번 만들 필요가 없다.
- **R02 · 슬라이스 캐시** — [P:122-123](PHASE_A_LEARNING_V2_PLAN.md#L122), `src/tui/app.rs:577-589,1253-1271`, `src/tui/input.rs:342-359`. 콘을 바꿔도 overlay_gen이 증가하고 불투명도만 바꾸면 overview_gen은 그대로다. 선·깊이·배치·가시성이 바뀔 때 기하를 갱신하고 DRC 표시·색·커서·RC는 그리기 단계에서 반영한다. 콘 변경이나 커서 이동마다 BVH를 다시 돌지 않는지 확인한다.

## A2 · 게이트 샌드박스

### F10 · CellMeta 공개 필드 추가로 기존 리터럴 5곳이 깨진다

**근거** [P:165-182](PHASE_A_LEARNING_V2_PLAN.md#L165), [S:6-8,91-93](SPEC_LEARNING_V2.md#L6), `src/ir.rs:174-204,357-362`, `src/liberty.rs:16-34,375-400`. `src/`·`tests/`·`benches/` 전체의 중괄호 사용처를 분류했다.

| 생성 위치 | 현재 사용 |
|---|---|
| `src/liberty.rs:394-400` | 파서의 반환값 |
| `src/ir.rs:443-448` | IR 유닛 테스트 |
| `tests/synopsys_netlist.rs:96-102` | 수동 셀 라이브러리 |
| `tests/synopsys_schematic.rs:36-42` | 심벌 테스트 |
| `tests/synopsys_tui.rs:53-59` | TUI 테스트 |

**재현** 다섯 곳 모두 나머지 필드를 채우는 구문이 없다. `Option`이나 `derive(Default)`를 붙여도 기존 생성식은 필드 누락으로 컴파일되지 않는다. `tests/liberty_parser.rs:28-46`은 반환형과 파서 호출이다. `CellMeta::eq`도 직접 구현되어 있다. 필드를 CellLibrary나 Design으로 옮겨도 `tests/synopsys_schematic.rs:59,166`, `tests/synopsys_tui.rs:101,221` 등의 리터럴이 깨진다.

**수정** 공개 구조체를 유지하고 같은 파서의 내부 결과에서 셀 이름별 순차 정보를 함께 넘긴다. 기존 공개 함수는 원래 결과를 돌려주고, CLI/Compare/Lab은 설계별 메타데이터를 보존하는 내부 로드 경로를 쓴다(`src/tui/mod.rs:107-137`, `src/lab.rs:302-314`). 동일 이름 셀 덮어쓰기와 reload도 동일한 순서로 처리한다. 기존 공개 `Design`만으로 소실된 식은 복원할 수 없으므로 추가 생성 경로를 명시한다. 공개 필드 변경을 택할 경우 F28의 호환 범위를 먼저 바꾸고 리터럴과 동등성도 함께 갱신해야 한다.

### F11 · 최상위 개수 검사로는 Lab 1을 거부할 수 없다

**근거** [P:193-205,246](PHASE_A_LEARNING_V2_PLAN.md#L193), [S:99-103](SPEC_LEARNING_V2.md#L99), `fixtures/verilog/02_alu_hier.v:1-14,16-34,36-45,47-93`, `tests/verilog_fixtures.rs:164-217`, `src/verilog.rs:488-517,712-732,1125-1130`, `src/ir.rs:299-309`.

**재현** `alu_top`에는 u_dec·u_rf·u_alu와 `assign result_out = alu_result`가 있다. decoder는 assign 5개, regfile은 `regs[rs1]`·`regs[rs2]` 읽기와 posedge always 쓰기, alu_core는 `==`·`+`·`^`를 쓰는 assign 2개다. **세 자식이 모두 always 전용이라는 전제도 틀리다.** IR 추출 시 AlwaysConstruct 내부를 제외하므로 최상위 검사나 자식별 개수 검사 모두 통과한다.

**수정** 진입 전에 도달 가능한 UserModule 전체의 식·대상·드라이버를 컴파일한다. procedural 쓰기나 지원하지 않는 메모리 읽기·연산은 소스 추출 시점의 정보 또는 컴파일 오류로 구별해 Lab 1은 안내하고 정적 VCD를 유지한다. 조합 assign만 있는 모듈과 미모델 BlackBox는 허용한다. `A→B→A` 같은 모듈 참조는 현재 재귀 경로의 재진입만 차단한다. 같은 하위 모듈을 두 번 인스턴스화한 정상 회로는 인스턴스마다 별도 상태를 가진다.

### F12 · Liberty 우선순위가 기존 truth_table과 반대다

**근거** [P:183-189,244](PHASE_A_LEARNING_V2_PLAN.md#L183), `src/liberty.rs:567-664`, `tests/liberty_parser.rs:79-85,130-148`.

**재현** `A & B ^ C`에 A=0,B=0,C=1이면 기존 `and()`가 `xor()`를 호출해 결과가 0이다. 계획의 AND 우선이면 1이다. 같은 셀이 심벌 분류와 샌드박스에서 다르게 동작한다.

**수정** 강한 순서로 후위 `'`, 전위 `!`, `^`, `&`·`*`·인접 AND, `|`·`+`를 공유한다. `A B`와 `A(B+C)`, 상수, 괄호, 미지 이름을 포함한다. 기존 u64 진리표의 열 개수 제한은 4상태 평가로 옮기지 않는다. 식은 셀/출력별로 한 번 컴파일한다. Verilog 연산 순서는 별도로 적용한다.

| 실제 함수 확인 범위 | 이진 검증과 4상태 추가 사례 |
|---|---|
| `fixtures/synopsys/mini_stdcell.lib:82-275` | INV, BUF, NAND2, NOR2, AND2, OR2, XOR2, XNOR2. 0 AND X/Z, 1 OR X/Z, Z의 직접 전달과 논리 연산 구별 |
| `fixtures/synopsys/mini_stdcell.lib:286-379` | AOI21, OAI21, MUX2, MUX4. 선택되지 않은 입력이 X인 경우와 4방향 선택 |
| `fixtures/synopsys/mini_stdcell.lib:396-504` | HA·FA의 S와 CO 각각, 입력 없는 TIEH·TIEL의 1/0. `GateKind::Add` 하나로 두 출력을 대체할 수 없다. |
| `fixtures/synopsys/mini_stdcell.lib:510-556,600-622` | DFFR은 CK, D, !RN, Q=IQ이고 DLATCH는 G, D, Q=IQ다. 둘 다 IQN을 선언하지만 실제 QN 핀이나 preset 검증은 별도 작은 셀이 필요하다. |

### F13 · 순차 셀 그룹 인자·동시 제어·출력 함수가 유실된다

**근거** [P:168-182,200,208-216](PHASE_A_LEARNING_V2_PLAN.md#L168), [S:91-93,113](SPEC_LEARNING_V2.md#L91), `src/liberty.rs:273-287,375-396,440-453`, `tests/liberty_parser.rs:156-196`.

**재현** `Stmt::Group(n, _)`에서 이미 IQ/IQN을 버린다. `seq()`만 고쳐서는 두 상태 이름을 얻지 못한다. 임의 이름의 출력이 `IQN` 또는 `!IQ`일 수 있고, clear와 preset 동시 활성 시 두 상태가 항상 상보라는 가정은 깨진다.

**수정** 그룹을 받는 곳부터 이름과 식을 전달하고 기존 ff_bank/latch_bank의 분류와 clock 표시는 보존한다. clear 단독은 0, preset 단독은 1로 정상 샘플링보다 우선한다. 동시 활성은 `clear_preset_var1/2` 지시를 상태별로 적용하고, 정의 없는 충돌은 X로 처리한다. 필요할 때 두 상태를 독립 보관하고 출력은 핀 이름 대신 `pin.function`을 평가한다. reset/preset 양극성·동시 활성·해제와 IQ·IQN·!IQ 출력을 별도 인메모리 셀로 검증한다.

### F14 · 연결식과 비트 순서를 핀·assign·계층 경계에서 동일하게 해석해야 한다

**근거** [P:194-203,234-236](PHASE_A_LEARNING_V2_PLAN.md#L194), [S:97-100](SPEC_LEARNING_V2.md#L97), `src/ir.rs:41-70,97-103,118-132,236-241`, `src/verilog.rs:307-334,725-732,791-804`, `src/verilog/fast.rs:994-1010`, `src/yosys.rs:220-234,388-462`, `src/tui/inspector.rs:334-352`.

**재현** 두 Verilog 경로가 역슬래시와 끝 공백을 제거한다. `\u_rf/regs[0][0] `는 슬라이스 두 개가 붙은 버스처럼 보이는 단일 이름이다. `1'b1`과 빈 `.CO()`는 모두 net_ids가 비어 있다. `result_out[31:1]`을 `result_out` 전체 쓰기로 처리하면 [0]의 BUF와 충돌한다. `[0:7]`에서 선언 인덱스 0은 내부 bit 7이다. Yosys는 `{3{a[7]}}`도 생성한다.

**수정** 포트 이름 또는 위치를 연결하고 원래 net_ids를 후보로 **전체 넷명 일치부터** 확인한다. 복합식은 이름의 경계를 보존하고 양쪽 식을 공통 비트 매핑으로 낮춘다. 인덱스 범위 검사 후 내부 오프셋은 `abs(index−lsb)`, 우측 피연산자·범위 오른쪽 끝부터 LSB로 둔다. LHS 슬라이스·연결의 정확한 위치에만 쓴다. 폭 지정 상수의 패딩·절단·X/Z, 반복 연결, `~ & | ^ ?:`, 미지 선택자의 동일 비트 보존을 검증한다. 범위 미해결을 1비트로 간주하지 않는다. 입력창과 VCD도 같은 순서와 실제 선언 인덱스를 사용한다.

### F15 · GateKind만으로 Yosys 및 Verilog 프리미티브를 실행할 수 없다

**근거** [P:201-203,246](PHASE_A_LEARNING_V2_PLAN.md#L201), [S:94-98](SPEC_LEARNING_V2.md#L94), `src/verilog.rs:1059-1095`, `src/yosys.rs:47-70,248-270,308-310,476-539`, `fixtures/yosys/01_alu_gates.json:16-103`, `tests/yosys_netlist.rs:280-321,467-475`.

**재현** Verilog buf는 Other이고 buf/not은 출력이 여럿일 수 있다. `$_BUF_`도 Other로 떨어지고 `$_DLATCH_P_`·`$_DLATCH_N_`과 FF는 같은 Dff 분류를 쓴다. 실제 JSON은 `$and $xor $add $or $not $mux $dff $eq`의 벡터 연산이다. `JsonCell`에는 parameters가 없어 CLK_POLARITY가 사라진다. JSON 범위도 폭 기준 내림차순으로 재구성한다.

**수정** 원래 타입명·핀명·방향·폭을 함께 보고 `$_AND_`, `$_NAND_`, `$_OR_`, `$_NOR_`, `$_XOR_`, `$_XNOR_`, `$_NOT_`, `$_BUF_`, `$_MUX_`, `$_DFF_P_`, `$_DFF_N_`, `$_DFF_PP0_`, `$_DFF_PN0_`, 두 극성의 DLATCH를 명시적으로 매핑한다. C/D/Q/R, E/D/Q, CLK/D/Q를 구별한다. JSON fixture의 8종도 구현하고 필요한 극성·offset/upto는 로드 시 보존하거나 정규화한다. 예컨대 a=1,b=2이면 상승 후 sel=1에서 y=3, sel=0에서 y=11이고 모두 is_zero=0이다. a=b=0,sel=1이면 y=0, is_zero=1이다. fixture와 단일 비트 프리미티브 테스트를 분리한다.

### F16 · 드라이버 충돌 해소와 피드백 종료 규칙이 빠졌다

**근거** [P:194-209,246](PHASE_A_LEARNING_V2_PLAN.md#L194), [S:101-111](SPEC_LEARNING_V2.md#L101), `src/ir.rs:90-103,135-142`, `src/verilog.rs:979-1018`, `src/yosys.rs:476-480,493-505`, `fixtures/synopsys/alu_syn.vg:32-35,79-84`.

**재현** 같은 tri 비트에 1과 0을 서로 다른 순서로 쓰면 마지막 값이 남을 수 있다. `mystery(.A(a),.Y(y))`는 Liberty가 없으면 두 핀 모두 InOut이므로 Output만 찾으면 y를 놓치고 모두 X로 몰면 입력까지 오염된다. X에서 시작한 `q=~q`는 즉시 X로 수렴해 발진 경고 테스트가 성립하지 않는다.

**수정** 비트별 모든 기여를 모아 Z는 양보, 동일값은 유지, 충돌·X는 X, 무구동은 Z로 해소한다. supply, InOut의 외부 구동과 내부 구동, 열린 출력, PG 핀을 구분한다. BlackBox는 알려진 출력과 방향을 모르는 미구동 연결의 처리 기준을 나눠 정의하고 인스턴스 수를 한 줄로 알린다. 예를 들어 입력과 공급의 알려진 구동은 보존하고 방향 미상의 연결 중 구동원이 없는 비트에만 X를 둔다. 정상 DAG는 전파 완료까지 평가하고 되먹임 부분에만 64델타를 적용한다. `q = en ? ~q : 0`에서 en=0으로 수렴 후 1로 바꿔 발진을 재현한다. 미수렴 비트를 X로 만든 뒤 하류를 재평가해 `0 & q`는 0을 유지한다.

### F17 · 수동 클럭과 비동기·래치 전파가 자동 스텝과 달라진다

**근거** [P:195-197,208-216](PHASE_A_LEARNING_V2_PLAN.md#L195), [S:110-116,127-138](SPEC_LEARNING_V2.md#L110), `src/liberty.rs:390-392,440-448`, `fixtures/synopsys/mini_stdcell.lib:515-522,605-609`.

**재현** 입력에서 직접 clk를 0→1로 바꾸면 현재 계획은 조합 평가만 한다. clk가 이미 1일 때 `.`을 누르면 상승이 생기지 않는다. `pin.is_clock`은 래치 G에도 붙는다. G=1에서 D를 바꾸거나, FF 출력이 다른 셀의 clear를 구동할 때 한 번만 반영하면 이전 상태가 남는다.

**수정** 모든 입력 이벤트와 반주기에 같은 순차 처리 경로를 쓴다. 초기 조합 안정 후 실제 `clocked_on` 식의 값을 prev로 저장하고, 입력 변화마다 비동기 조건·열린 래치를 안정화한 후 실제 에지를 검출한다. FF는 동일한 이전 상태에서 샘플한 뒤 동시 커밋·재수렴한다. 하강·반전 클럭, reset 해제, 수동 high 후 다음 완전한 펄스, 두 FF 직렬 전달을 검증한다. 자동 펄스 대상은 FF 클럭과 래치 enable을 구분하고 이름만으로 G를 펄스하지 않는다.

### F18 · Lab 7의 기본 초기값으로는 레지스터에 1을 쓸 수 없다

**근거** [P:225-229,238,245,308-311](PHASE_A_LEARNING_V2_PLAN.md#L225), [S:135-138,164-166](SPEC_LEARNING_V2.md#L135), `fixtures/synopsys/alu_syn.vg:16-35,38-61,64-84`, `tests/synopsys_netlist.rs:202-216,240-285`.

**재현** 실제로 연결된 instr 비트는 [29:28] 연산, [23]·[18] 읽기 주소, [13] 쓰기 주소, [0] 쓰기 허용이다. 두 Q가 0이면 op_a와 op_b가 모두 0이고 FA의 CI도 0이다. 네 연산이 전부 0을 돌려준다. RN은 각각 `1'b1`과 VDD에 묶였다. 아래 결과는 추출한 조합식·배선으로 다음 상승 직전 출력과 다음 Q를 계산한 것이다.

| 시작 (Q0,Q1) | 64개 제어 조합에서 얻은 (result_out[0], zero_flag, 다음 Q0, 다음 Q1) |
|---|---|
| (0,0) | 0100 × 64 |
| (1,0) | 1010 × 24, 0110 × 24, 0100 × 8, 1011 × 8 |

**수정** 일반 시작과 `r`은 0을 유지한다. Lab 7만 사용자가 알 수 있는 예시 초기 상태 (1,0)를 허용할지 스펙에 명시하거나, 로드 후 학습자가 해당 상태를 만들 수 있는 초기화 동작을 정한다. 테스트에서는 초기 상태를 주입한다. (1,0)에서 두 읽기 주소를 모두 0으로 하면 ADD/AND/OR/XOR의 결과는 0/1/1/0, 서로 다르게 하면 1/0/1/1이다. 같은 초기 상태에서 `instr=0x20042001`은 OR, rs1=0, rs2=1, rd=1, we=1이므로 다음 Q는 (1,1)이다. `0x00000001`은 ADD로 Q0를 지워 (0,0)이 된다. 상위 31비트는 항상 0이며 쓰기 금지·두 레지스터의 독립 보존과 에지 전후를 따로 단언한다. 1비트 ADD의 하위 비트와 XOR는 같으므로 carry는 FA 단위 테스트에서 확인한다.

### F19 · VCD 트림이 상수·현재 시간·확대 창을 깨뜨린다

**근거** [P:217-222](PHASE_A_LEARNING_V2_PLAN.md#L217), [S:114-122,135-136,191](SPEC_LEARNING_V2.md#L114), `src/vcd/mod.rs:375-391,407-426`, `src/tui/waveform.rs:57-73,90-130,155-159,180-188,209-212`.

**재현** t=0만 넣고 `seek(last)`하면 초기 창 폭 0이 계속 유지된다. cursor_idx만 바꾸면 커서가 창 밖이다. 앞 절반의 changes를 버리면 t=0에만 기록된 VDD가 X가 된다. `,`로 되감고 입력을 바꾸면 커서 시간으로부터 새 시각을 만들 경우 시간이 역행한다.

**수정** 세션 시각은 표시 커서와 분리한다. 0에서 전체 스냅샷을 만들고 일반 입력은 +10, 클럭은 +5·+5, 무클럭은 +10이다. 값이 같아도 시각은 넣고 changes만 중복 제거한다. **2,048개 타임스탬프** 기준과 초기 0 포함 여부를 고정한다. 초과하면 앞 1,024개를 지우기 전 각 고유 series의 첫 보존 시각 값을 구해 그 시각에 한 번 남긴다. 기존 동일 시각 기록과 중복시키지 않는다. 전체 보기라면 fit, 확대 중이면 새 범위 안에 폭을 제한해 최신 시각을 보이게 한다. `start ≤ view_start ≤ cursor_time ≤ view_end ≤ end`, `cursor_idx=len−1`을 추가 직후 보장한다. 2,047/2,048/2,049, 반주기 경계, 되감기 후 추가, 재생 중 입력, `r/R` 후 단일 t=0을 검증한다.

### F20 · Compare의 Gate 전용 파형과 계층 링크가 섞인다

**근거** [P:193-194,218-222](PHASE_A_LEARNING_V2_PLAN.md#L193), [S:99-100,125-127](SPEC_LEARNING_V2.md#L99), `src/tui/app.rs:880-896,1098-1117,1412-1432,1559-1568,1662-1696`, `src/tui/waveform.rs:398-447,513-528`, `src/vcd/link.rs:25-53,56-91`, `tests/tui_waveform.rs:550-600`.

**재현** Lab 2의 두 top은 모두 alu_top이다. 일반 `set_vcd`는 두 설계에 이름 매칭하고 RTL 캔버스로 돌아가면 `active_is_gate`도 바꾼다. `v`와 드릴다운은 `show_module → relink_vcd`로 수동 링크를 덮어쓴다. 반면 Lab 6은 우측이 Layout이고 좌측 gate netlist가 내부적으로 `rtl_link`를 쓴다.

**수정** Compare 세션은 `compare.design/top`을 소유자로 고정하고 live 중에는 gate_link만 채운다. RTL 쪽 기존 파형 레이어를 제거하며 캔버스 포커스가 바뀌어도 패널은 Gate로 둔다. Gate 단독→RTL 단독 전환의 종료·복구 시점을 명시한다. Layout Split/일반 스키매틱은 rtl_link를 쓴다. 비트와 상태는 인스턴스 경로별로 보관하고 현재 경로의 포트/넷 별칭만 링크해 `rebuild_index`와 `clamp_signals`를 호출한다. 일반 `Enter/u`는 재초기화 없이 표시 scope만 바꾼다. 기존 Compare Gate는 top 고정이라 Gate 하위 탐색까지 요구한다면 RTL 경로와 별도 경로가 필요하다. 두 동일 모듈 인스턴스를 서로 다른 입력으로 검증한다.

### F21 · 정적 VCD 복구와 같은 시각 Inspector가 낡는다

**근거** [P:218-222,238,247](PHASE_A_LEARNING_V2_PLAN.md#L218), [S:118-122](SPEC_LEARNING_V2.md#L118), `src/tui/inspector.rs:38-88,305-353,594-600`, `src/tui/app.rs:1445-1471,1507-1523,1714-1739`, `src/tui/waveform.rs:398-429,491-500,601-615`, `src/vcd/overlay.rs:64-79`.

**재현** t=0에서 정적 VCD→S→R→S를 반복해도 시간 기반 InspectorKey는 같다. `pin_value`의 기본 경로는 단일 이름과 단일 인덱스만 처리하므로 `.RN(1'b1)`, 부분 범위, 연결식은 표시가 빌 수 있다. `S → X → 창 크기 변경 → S`에서는 보관한 도크 좌표와 visible이 현재 X와 충돌한다. 성공한 watch reload 후에는 구 설계 ID가 남을 수 있다.

**수정** 빌드 성공 후에만 원본 상태를 move해 시간·줌·재생·오버레이·측면·행 선택을 보관한다. 종료 시 원본이 없으면 live 레이어를 제거한다. 있으면 새 경로·설계일 때만 재링크하고 현재 도크를 하나로 정리해 면적·포커스를 다시 계산한다. 진입·리셋·복원 시 Inspector 캐시를 무효화한다. 연결식의 현재/과거 핀 값은 컴파일한 매핑과 커서 시점 값으로 구하거나 기존 하위 scope 핀 경로를 채운다. `e`가 올바른 쪽의 현재 배지를 저장하는지 확인한다. 정상 reload는 세션을 종료하거나 새로 빌드하고 실패한 reload는 그대로 유지한다.

### F22 · Canvas 단축키와 편집 입력의 우선순위

**근거** [P:231-239](PHASE_A_LEARNING_V2_PLAN.md#L231), [S:124-138,182-185](SPEC_LEARNING_V2.md#L124), `src/tui/input.rs:55-75,112-134,169-201,204-211,303-316,505-530,579-615`, `src/tui/pnr_session.rs:222-263`, `src/tui/waveform.rs:555-595`, `src/tui/app.rs:927-956,1098-1117`.

**재현** 스키매틱 + P&R Split은 좌측을 보고 있어도 `pnr_shown()`이 참이다. `1`은 첫 레이어를 토글하고 `x`는 SDC 클럭을 바꾼다. 드라이버의 `0x10` 입력이 전역으로 새면 레이어와 클럭까지 바뀐다. `Tab`을 포트 이동에도 쓰면 포커스가 갇힌다.

| 문맥 | 실행 범위 |
|---|---|
| 기존 모달·값 입력 중 | Ctrl+C와 Release 처리를 보존한다. 값 편집은 숫자·접두사·Backspace·Enter·Esc를 먼저 소비하며 편집 도중에는 다른 동작으로 넘기지 않는다. |
| `Focus::Sandbox` | j/k 포트, h/l 비트, Space·0·1·x 변경, Enter 편집, `.`/s 펄스, r/R 리셋. Tab/BackTab은 패널 순환에만 쓴다. |
| 소유 스키매틱 Canvas/RightCanvas | 현재 설계·경로의 실제 Primary Input을 선택한 경우만 Space·0·1을 소비한다. 버스는 표시된 비트를 바꾼다. 반대쪽 매칭 항목과 하위 출력은 직접 구동하지 않는다. |
| 나머지 | `1..9` 레이어, `x` STA, P&R Space·`.`·r, Waveform Space·r, Layers Space를 유지한다. 기존 전역 `0`과 소문자 `s`는 미지정이다. `S`와 `s`를 분리한다. |

**수정** 모달·편집 → 포커스별 처리 → 캔버스의 선택 입력 예외 → 기존 pan/command 순서로 확정한다. P&R가 함께 보일 때 Space의 겹침은 P&R에 우선권을 주고 스트립에서 전환할 수 있게 하거나, 그 뷰에 들어갈 때 live 세션을 복구 종료한다. 드라이버와 캔버스 모두 동일한 비트 변경 함수를 사용한다.

### 보완 권고

- **R03 · 변경당 렌더 비용** — [P:219-221](PHASE_A_LEARNING_V2_PLAN.md#L219), `src/tui/app.rs:723-730,810-819,2991-2998`, `src/tui/waveform.rs:453-469`. 5k셀에서 두 반주기마다 전체 STA·RC·콘을 다시 적용하면 2 ms 예산을 잠식한다. 두 시점은 모두 기록하고 화면은 마지막에 `apply_vcd_step`으로 한 번만 갱신한다. 전체 재적용은 부착·해제 등에 둔다.
- **R04 · 스트립의 실제 입력 폭** — [P:225-237](PHASE_A_LEARNING_V2_PLAN.md#L225), `src/tui/view.rs:192-210`, `src/vcd/mod.rs:100-107,189-205,331-346`. 80열에서는 30열만 남아 예시의 값과 bit 위치가 잘린다. 선택 포트·실제 인덱스·값을 우선 표시하고 좌우로 목록을 따라간다. 입력은 폭에 맞춘 2/10/16진수로 한 번 변환하며 실패 시 이전 값·시각을 보존한다. 65비트 이상 값과 입력 없는 TIE 회로에서도 `.`과 종료가 가능한지 본다.

## A3 · Command Palette와 Lab

### F23 · Ctrl 필터와 문자 입력을 먼저 분리해야 한다

**근거** [P:253-266](PHASE_A_LEARNING_V2_PLAN.md#L253), [S:148-160](SPEC_LEARNING_V2.md#L148), `src/tui/input.rs:55-111,139-152,198-200,251`, `src/tui/search.rs:169-204`, `src/tui/app.rs:2366-2405`. `Cargo.toml:25`, `Cargo.lock:508-510`의 로컬 의존성 `crossterm-0.29.0/src/event/sys/windows/parse.rs:81-91,193-201,258-279`도 확인했다.

**재현** 지금은 Ctrl+C 이외의 Ctrl/Alt가 modal 분기 전에 반환된다. 기존 LabPicker의 j/k를 복사하면 `clock`의 k와 `jump`의 j가 검색되지 않는다. 콜론 처리가 늦으면 Shift+세미콜론을 `;`로 수신하는 입력 경로에서 VCD가 전진할 수 있다.

**수정** Release 무시와 Ctrl+C를 먼저 유지한다. Ctrl 단독 p/P는 모달·값 편집이 없을 때 열고, 팔레트 안에서는 Ctrl+P/N과 ↑/↓만 목록을 이동한다. Windows 파서는 제어 문자를 키보드 문자로 복원하고 일반 문자는 Unicode 값으로 전달한다. `Char(':')`의 Shift 유무를 모두 허용하고 `Shift+Char(';')` 형태도 별도 시험한다. 무수식 `;`, `P`, 다른 Ctrl/Alt는 보존한다. 기존 Search와 팔레트 안에서는 j/k/q/:도 문자로 입력한다. Backspace, 반복 입력, 빈 결과의 Enter, Esc, 긴 결과 스크롤을 76×22 및 축소 창에서 시험한다. 전역 열기 반복으로 모달을 재진입하지 않는다.

### F24 · 첫 프레임 전의 캔버스 및 중앙선으로 Lab 8의 교차를 보장할 수 없다

**근거** [P:307-315](PHASE_A_LEARNING_V2_PLAN.md#L307), [S:164-169](SPEC_LEARNING_V2.md#L164), `src/lab.rs:242-253,302-305,325-334`, `src/tui/app.rs:327-346,385,407-423,452-476,1348-1366,1745-1759`, `src/tui/view.rs:50-55`.

**재현** `from_lab_lesson` 단계의 캔버스는 0×0이고 fit은 보류된다. 80×50 µm die를 fit한 뒤에도 중앙 y=25는 `rd` 배선만으로 목표 Via와 DRC를 충족하지 못한다. `alu_def_split()`을 그대로 쓰면 설계를 붙인 Split이 열린다.

**수정** Lab 7은 `alu_gate()`와 F10의 메타데이터를 준비하고 `apply_options` 뒤 S를 한 번 켠다. W는 토글하지 말고 visible=true를 설정한다. Lab 8은 DEF·LEF·TF 로드 부분만 공유해 `rtl: None`인 Layout에 SPEF/DRC를 부착한다. 다음 칩 좌표를 사용하면 캔버스 없이도 프리셋을 계산할 수 있다.

| 시작 A → 끝 B (µm) | 확인할 교차 |
|---|---|
| (56,14.125) → (32,40.375) | t=1/6에서 (52,18.5)의 alu_op M1↔VIA12_CUSTOM↔M2, t=5/6에서 (36,36)의 alu_result[0] M2↔via2↔M3 |
| 같은 선의 y=29..29.1 | x≈42.40..42.31로 M2.W.1 bbox에 진입한다. 초기 커서를 t=5/6에 두면 SPEF의 alu_result[0]을 읽을 수 있다. |

`fixtures/synopsys/alu_icc2.def:10-12,23-28,92-103,111-116`, `fixtures/synopsys/alu_drc.rve:13-21`, `fixtures/synopsys/alu.spef:46,175-193`에서 계산했다. 월드 저장 시 y만 반전한다. `lab 8` 직접 시작과 `M→8` 모두 첫 렌더에서 구간·DRC 인덱스·RC·활성 포커스를 확인한다. 일반 X의 뷰포트 기반 초기선만 실제 fit 뒤에 계산한다.

### F25 · 레슨 6→8 전환 시 실패하는 테스트가 목록보다 많다

**근거** [P:40-42,316,322-324](PHASE_A_LEARNING_V2_PLAN.md#L40), `src/lab.rs:81-83,174-205,213-216,286-295`, `src/tui/input.rs:89-108`, `src/tui/modals.rs:155-206`.

| 재현 근거 | 구체적 수정 |
|---|---|
| `tests/lab_loader.rs:238-255,262-271,278-289` | find_lesson과 load_lesson 모두 7을 잘못된 번호로 쓴다. 9를 실패 사례로 바꾸고 7/8 성공, 두 slug, `1-8` 및 `1..=8`을 검증한다. `tests/lab_loader.rs:52`의 6은 옵션 개수다. |
| `tests/tui_lab.rs:70-129,248-262,274-289` | 테스트 생성기의 `_`가 7/8을 Lab 6으로 조립한다. 실제 payload별 분기를 넣는다. 끝까지 내리고 두 번 올린 인덱스는 3→5이며 요약 참조도 같이 바꾼다. 배경에 새지 않을 키는 7→9로 바꾸고 7/8 열기는 따로 단언한다. |
| `tests/tui_lab.rs:327,365-397,531-545` | 배지 분모를 8로 바꾸고 Auto는 1/2/3/7 Box, 4/5/6/8 HalfBlock을 검증한다. 명시적 Braille 유지도 확인한다. |
| `tests/l3_lab_e2e.rs:81-83,113-115,146-153,186-189,218-221,255-257,392-413` | 1~6 전체의 상단·카드 분모 12곳을 바꾸고 7/8도 두 화면에서 시험한다. 목록·slug 순회는 이미 동적이다. |

**피커 높이 자체는 안전하다.** `tests/phase4_integration.rs:1092-1116`의 120×40에서 74×15는 x=[23,97), y=[12,27)로 원점 (29,2)를 덮지 않는다. 80×24에서는 x=[3,77), y=[4,19)이며 안쪽 13행에 목록 8+간격 1+설명 3이 들어간다. 기존 원점 단언은 유지하고 13행 주석만 갱신한다. 긴 설명은 72열 안에 둔다.

### F26 · Help의 행 수와 마지막 페이지를 동시에 맞춰야 한다

**근거** [P:24-26,41,324](PHASE_A_LEARNING_V2_PLAN.md#L24), `src/tui/modals.rs:24-73,120-149`, `tests/tui_lab.rs:564-595`, `tests/tui_labels.rs:128-160`.

**재현** 현 일반/Lab은 45/46행이다. 테스트가 재는 값은 마지막과 첫 행의 차이다. A3 Lab은 49행에 테두리 2행을 더한 51행이 필요해 `120×50`의 한 화면에서는 마지막 줄을 못 찾는다.

| 구분 | 현재 | A1 | A2 | A3 |
|---|---:|---:|---:|---:|
| 일반/Lab 실제 행 | 45/46 | 46/47 | 47/48 | 48/49 |
| 일반/Lab 마지막−첫 행 | 44/45 | 45/46 | 46/47 | 47/48 |

**수정** 새 세 행은 예컨대 `g` 앞에 넣고 마지막 Search와 `z/Z → Lab M → Scroll`을 유지한다. Lab 전체 행 검증을 51행 이상에서 하고 50행 및 24행에서는 End 스크롤을 별도 확인한다. 24행은 본문 22행이므로 마지막 페이지에 B/F·P가 남아야 한다.

| 지켜야 할 순서와 표시 | 회귀 근거 |
|---|---|
| minimap → B/F → P, 끝 페이지의 cone·PG·Search | `tests/tui_cone_compare.rs:367-394`, `tests/synopsys_tui.rs:469-491` |
| P → t → { } → x → w → V → ( ) | `tests/tui_sta.rs:581-596`, `tests/tui_spef_rc.rs:504-531`, `tests/tui_drc.rs:474-500` |
| D → T → e, 첫/끝 페이지 분리 | `tests/tui_labels.rs:139-160`, `tests/tui_integration.rs:677-687` |

### F27 · 미션의 성공 조건과 80×24 카드 공간이 빠졌다

**근거** [P:269-315](PHASE_A_LEARNING_V2_PLAN.md#L269), [S:171-176](SPEC_LEARNING_V2.md#L171), `src/lab.rs:83-170`, `src/tui/app.rs:435-441,996-1013`, `src/tui/inspector.rs:64-88,1072-1088,1091-1129`, `src/tui/view.rs:34-35,192-209,262-306,613-651`, `tests/tui_lab.rs:364-397,423-447,476-495`.

**재현** 선택 없이 B를 눌러도 안내만 나오며, 마지막 시점에서 다음을 눌러도 시각은 그대로다. 키 입력만 기록하면 거짓 완료가 된다. Lab 6의 복합 힌트에는 `T`까지 있으나 MissionGoal에 대응이 없다. 80열의 Inspector 본문 폭은 26열이다. `[ ] ` 접두사를 기존 키·설명 앞에 더하면 `Tab → n → B/F` 등 긴 행이 감긴다. 하단 힌트가 2줄이면 본문 높이도 24−1−2−10−2=9행이다.

**수정** 레슨별 3~4개의 실제 성공 조건을 지정한다. 예를 들어 1은 W·시각 변경·콘 생성·하위 진입, 2는 선택·PG·Gate 콘·뷰 전환, 3은 경로·타이밍·클럭·PG, 4는 RC·반대편 중심 이동·Die·뷰 전환, 5는 DRC 이동·표시·Die·깊이, 6은 시각·경로·DRC 이동·PG로 분리한다. 7/8은 계획의 네 동작이 실제로 일어났을 때 같은 액션 완료 지점에서 키·마우스·팔레트 모두 체크한다. 자동 활성과 실패는 제외하고 같은 레슨은 유지, 다른 레슨 성공 시에만 초기화한다. bit는 goal 열거값 대신 레슨 내 인덱스를 사용한다. InspectorKey에 mask를 추가하고 체크박스·짧은 카운터·힌트를 한 번만 표시한다. 공간이 모자라면 미니맵 높이를 양보해 8개 카드 모두 요약·전체 미션·M을 첫 화면에서 읽게 한다. 기존 푸터 앞부분은 유지한다.

### 보완 권고

- **R05 · 명령 정의 공유** — [P:257-266](PHASE_A_LEARNING_V2_PLAN.md#L257), `src/tui/input.rs:155-221,271-289,579-615`, `src/tui/modals.rs:24-69`. 별도 모듈에서 private `cycle_view`·`cycle_selection`을 직접 부를 수 없고 키 재주입은 포커스에 따라 다른 동작을 부른다. 실행부를 input 쪽에 두고 공통 액션과 가용성만 공유한다. 검색어 sixel·xsec·sim 및 단축키 대소문자 동점, `[Lab 5/8]` 같은 동적 배지도 확인한다. 결과 없는 검색은 커서를 0으로 유지한다.
- **R06 · 진입 안내** — [P:316-324](PHASE_A_LEARNING_V2_PLAN.md#L316), `src/main.rs:87,135-136,622-632`, `src/lab.rs:196-210`, `README.md:9,82-85,308`. 새 번호가 열려도 `lab --help`와 README는 여전히 6개라고 안내한다. 8개와 두 slug 및 직접 실행 예를 같은 변경에서 갱신한다. 신규 옵션은 필요 없다.

## 공통 · 공개 API와 가드 감사

### F28 · LabGuide·ViewerOptions·Focus·Modal의 호환 범위를 확정해야 한다

**근거** [P:6,24-26,36-39,255,303-310](PHASE_A_LEARNING_V2_PLAN.md#L6), [S:7,18,148,163,185](SPEC_LEARNING_V2.md#L7), `src/lib.rs:2-4,11`, `src/tui/mod.rs:37-44,86-101`, `src/tui/app.rs:59-70,215-217`, `src/tui/modals.rs:14-22`, `src/lab.rs:40-56,80-83`.

**재현과 수정**

- `LabGuide` 리터럴은 `src/lab.rs:83,98,113,128,143,158`의 6개다. tests에는 직접 생성이 없다. `tests/lab_loader.rs:30,238-246,278-285`는 동등성과 메타데이터, `tests/tui_lab.rs:128-132,365-385`는 기존 guide와 try_keys, `tests/l3_lab_e2e.rs:81-83,392-405`는 카드와 카탈로그를 사용한다. `pub missions`를 추가하면 6개와 외부 리터럴은 깨진다. `try_keys`를 유지하고 `LabGuide::missions()` 또는 ID별 목표 슬라이스로 기존 텍스트와 결합한다.
- `pub(crate) auto_sandbox`를 공개 ViewerOptions에 넣으면 외부에서 `..ViewerOptions::default()`로도 만들 수 없다. `src/main.rs:654-658,693-700`의 별도 바이너리와 `tests/tui_waveform.rs:167-170,179-183`, `tests/tui_lab.rs:77-80`에서 재현된다. `App::from_lab_lesson` 안에서 레슨 ID로 후처리한다. auto_cross_section도 같은 원칙이다.
- 공개 `Focus`·`Modal`의 새 variant는 기존 완전 매칭을 깨뜨린다. `LAB_LESSONS: [LabLesson; 6]`의 길이도 공개 타입의 일부다. 스펙에서 새 variant와 8레슨을 동시에 요구한다. **소스 호환을 그대로 지키려면** 기존 공개 상태를 유지하고 새 포커스·모달은 App 내부 상태로 처리하며 구 카탈로그와 확장 카탈로그의 진입점을 구분해야 한다. **스펙의 타입을 그대로 구현하려면** 이 세 변경을 명시적 호환 예외로 합의하고 외부 match·배열 사용처의 변경점을 적는다. F10의 리터럴 문제와 분리해 결정한다. 뒤늦게 `non_exhaustive`를 붙여도 기존 완전 매칭은 복구되지 않는다.

### R07 · Core 산정과 완료 게이트를 실제 작업량에 맞춘다

**근거** [P:5-8,153-158,242-247,319-324,349-356](PHASE_A_LEARNING_V2_PLAN.md#L5), [S:59,189-192](SPEC_LEARNING_V2.md#L59), `Cargo.toml:39-45`, `benches/sililand_bench.rs:64-89,302-325`, `tests/phys_hier_perf.rs:1073-1085,1130`.

**재현** `cargo bench --locked --no-run`은 실행 시간을 재지 않는다. 500k 도형이 모두 서로 다른 비병합 교차를 만들면 t0/t1 두 f64만으로도 8,000,000바이트다. 추가 메모리 1 MiB를 모든 입력의 반환 벡터까지 포함하는 절대값으로 두면 정확한 전체 구간 반환과 양립하지 않는다. `array_range`가 대각선 AABB로 거르는 격자도 후보가 전체에 가까울 수 있다.

**수정** 기존 104k 평면·배열 생성기와 5k synthetic_netlist를 재사용하고 500k DEF/GDS, 긴 대각선, 좁은 수평선, 조밀한 교차를 분리해 release에서 실행한다. 후보·교차 수와 출력·임시 메모리를 구분하고 [S:59](SPEC_LEARNING_V2.md#L59)의 질의 <1 ms와 [S:190](SPEC_LEARNING_V2.md#L190)의 전체 슬라이스 ≤2 ms를 나눠 측정한다. 출력 포함 범위와 대표 입력을 명시한다. 임의 탈락 상한은 추가하지 않는다. Sandbox는 27셀/5k셀의 1주기와 트림 경계, 팔레트는 40명령 필터 <0.1 ms를 측정한다. [P:7](PHASE_A_LEARNING_V2_PLAN.md#L7)과 [P:356](PHASE_A_LEARNING_V2_PLAN.md#L356)의 실화면 검증 시점도 단계별 자동 회귀와 최종 실기 확인으로 정리한다.

| 단계 | 계획 Core / 3배 중단선 | 리뷰 추정 Core (테스트·연결부 제외) | 큰 작업과 절감 지점 |
|---|---:|---:|---|
| A1 | 480 / 1,440 | 600–850 | 계층 교차·병합 300–420, 스택·그리기·편집 300–430. `array_range`·`invert`는 이미 `pub(crate)`다(`src/phys/hier.rs:646,722`). |
| A2 | 680 / 2,040 | 1,150–1,650 | 식·핀·평탄화 450–650, 평가·수렴 350–500, VCD·드라이버 350–500. 기존 Liberty 식 처리와 Yosys의 식 출력만 합쳐도 167줄이다(`src/liberty.rs:573-664`, `src/yosys.rs:388-462`). 연결부 포함 시 중단선 초과 위험이 가장 크다. |
| A3 | 380 / 1,140 | 450–650 | 명령·검색·모달 240–350, 가이드·레슨·미션 210–300. `src/tui/search.rs:169-205`와 `src/tui/modals.rs:76-117`의 입력·목록 패턴을 재사용한다. |

계획은 배선까지 Core에 산입했다. 위 수치는 검수 추정이며 중단선을 자동으로 늘리지 않는다. 단계별로 실효 코드와 연결부를 분리 집계하고 3배를 넘기 전에 중복 경로부터 줄인다. 이번 산출물은 검수 문서 한 개이며 제품 코드·테스트 추가는 각각 0줄이다.

### 가드·상태·테이블별 결정

[P:330-339](PHASE_A_LEARNING_V2_PLAN.md#L330)의 7개 가드와 본문에 흩어진 상태·대체 경로를 묶었다. 아래 표는 위 지적의 실행 기준이며 건수에 중복 산입하지 않는다.

| 근거와 결정 | 일상 사용에서 도달하는 조건 | 사용자가 보는 결과 |
|---|---|---|
| [P:69-72,100-106](PHASE_A_LEARNING_V2_PLAN.md#L69) 유지 | 가이드·숨김층·라벨, 깊이 제한, 가는 비아 | 현재 깊이의 실제 물질만 보이고 얇은 Cut도 한 열은 보인다. 누락층은 가짜로 연결하지 않는다. |
| [P:99,117,129-131,147](PHASE_A_LEARNING_V2_PLAN.md#L99) 수정 | 같은 점 재클릭, 룰러·선택 없음, 새 선 편집 | 유효한 기존 선을 보존한다. 룰러→선택→뷰포트 순으로 배치하고 편집 중에만 클릭을 소비한다. |
| [P:32-39,119-123,139](PHASE_A_LEARNING_V2_PLAN.md#L32) 유지·단순화 | W/X 교대, 창 축소, Sandbox 병행 | 한 도크만 열리고 숨은 영역은 클릭·Tab 대상에서 빠진다. 중복 visible 플래그와 right 복사본은 줄인다. |
| [P:29-31,141](PHASE_A_LEARNING_V2_PLAN.md#L29) 수정 | 커서·카메라 이동, 모달 닫힘 | 화면 좌표가 바뀔 때만 갱신한다. 별도 Sixel 렌더러나 확률적 충돌 회피 장치를 두지 않는다. |
| [P:194-205](PHASE_A_LEARNING_V2_PLAN.md#L194) 수정 | 입력·공급·리셋, 미모델 셀, 행위 RTL | 유효 입력은 바로 동작하고 BlackBox는 X와 개수를 표시한다. 구조 해석 불가 시 한 번 안내하고 원래 화면을 유지한다. |
| [P:209,212-216](PHASE_A_LEARNING_V2_PLAN.md#L209) 유지 | 피드백, 동시 FF와 무클럭 회로 | 64델타 후 불안정한 부분만 X로 표시한다. FF는 동시 전이하고 무클럭도 기록한다. |
| [P:218-222](PHASE_A_LEARNING_V2_PLAN.md#L218) 유지·수정 | 긴 실행, 원본 VCD, 되감기 | 2,048개 범위에서 오래된 기록을 비우고 새 기록은 계속 쌓는다. 원본 상태는 종료 시 복귀한다. 기록 중단 대안은 제거한다. |
| [P:231-239](PHASE_A_LEARNING_V2_PLAN.md#L231) 유지 | 다중 입력, 값 편집·취소, r/R | 선택한 입력만 바뀐다. 취소하면 값과 시간이 유지되고 리셋은 0/X를 구별한다. |
| [P:255-266](PHASE_A_LEARNING_V2_PLAN.md#L255) 유지·단순화 | 명령 검색과 현재 문맥에서 실행 불가 | 한 목록과 실행 경로에서 상태와 사유를 보여준다. 별도 실패 상태표는 만들지 않는다. |
| [P:269-316](PHASE_A_LEARNING_V2_PLAN.md#L269) 수정 | 레슨 진입·재선택·교체, 미션 성공 | 자동 활성은 레슨 초기화에서 한 번 처리한다. 한 레슨의 진행만 보이며 별도 공개 플래그나 파일은 없다. |

**제외 유지** [P:341-345](PHASE_A_LEARNING_V2_PLAN.md#L341), [S:78-80,140-142,176,196-200](SPEC_LEARNING_V2.md#L78)에 따라 CLI 플래그, 공정 두께 DB, 행위 RTL·SDF 동적 실행, 진행 파일을 추가하지 않는다. 사용자는 TUI에서 균등 스택과 게이트 동작을 실험하고 레슨을 바꾸면 새 미션을 시작한다. 의존성·unsafe·기존 테스트 완화는 필요 없다.
