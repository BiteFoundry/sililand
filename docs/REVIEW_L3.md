# Phase L3 v1.0 독립 검토

**수정 후 착수 권고. 필수 수정 7건, 보완 권고 4건.** 6레슨을 메모리에서 조립하고 전환 때 새 `App`을 만드는 구조는 유지할 수 있다. 분기 전에 비교 화면의 생성 경로와 HELP 행 수를 확정해야 한다. 현재 안으로는 DEF 래퍼와 피커 입력이 그대로 컴파일되지 않고, 80열 첫 화면과 그래픽 전환에서 사용자가 안내나 그림을 잃는다.

검토 기준은 `main@f7306c9`의 v0.3.0, 같은 작업 트리의 세 계획서다. 이하 `L3:94`는 `docs/PHASE_L3_PLAN.md:94`를 뜻하며 L1·L2도 같은 규칙을 쓴다. L3 1–502행을 읽고 §7에 따라 요구 동작과 기존 기능을 깨는 항목만 필수로 분류했다. 검토 시점의 트리에 L1·L2 구현, `src/lab.rs`, `alu_sim.vcd`가 없어 선행 계약과 두 브랜치의 빌드 가능성은 계획 기준으로 판정했다.

- 현행 코드에서 `cargo test --locked --offline`으로 라이브러리 78개, 관련 통합 테스트 9개 파일 77개, `render_surfaces` 40개를 실행했다. 별도 release `phys_hier_perf` 16개를 포함해 **211개 통과**했다. 중복 실행은 제외했다.
- Rust 1.99.1, Clippy 0.1.99 및 잠긴 의존성을 사용했다. 표준 입력으로 컴파일한 별도 검증 코드에서 기존 파서 본문과 공개 타입, Ratatui 버퍼를 사용해 가상 소스 위치, DEF·OASIS 조립, 표시 폭, 이미지 재전송을 확인했다. 화면 관련 실측은 헤드리스 버퍼와 프로토콜 출력 차이를 기준으로 했다.
- 검수 산출물은 이 문서 한 개다. 제품 코드와 테스트 추가는 각각 0줄이고 계획서는 그대로 두었다.

## 필수 수정

### 1. L3.0에서 Lesson 2의 비교 맵을 만드는 주체와 L2 파서 호출을 고정한다

`L3:30-31,76,116-135,180-183,238,353,423-430`은 미리 만든 `CompareMap`을 비교 생성자에 넘긴다. `L1:119,194-215,340-362,440,451`에서 공개하는 진입점은 `ViewerOptions.compare: Option<(Design, ModuleId)>`와 `App::set_compare(&mut self, gate: Design, gate_top: ModuleId)`다. 후자가 `CompareMap::build(&rtl, rtl_top, &gate, gate_top) -> Self`를 호출하고 `set_view(Split)`까지 맡는다. `App::compare_with_surface`나 외부 맵을 받는 계약이 없다. L3-A가 맵을 만들어도 L3-B가 그대로 받을 수 없다.

- **수정** — Lesson 2에는 RTL을 `Schematic(rtl)`로, 게이트 설계와 top을 `options.compare = Some((gate, gate_top))`로 싣는다. `gate_top`은 L1처럼 RTL top과 이름이 같은 모듈을 먼저 찾고 `gate.primary_top()`을 사용한다. 이 쌍은 모두 `alu_top`이다. B는 `App::with_surface` 후 `apply_options`를 한 번 호출한다. A는 테스트에서 두 설계로 맵을 대조하고 B와 통합 단계는 `app.compare`의 양방향 매칭과 Split을 검사한다. `L3:118-129,183,238,429,446,469`를 같은 계약으로 맞춘다.
- 이 수정에서 2변형 enum을 그대로 두면 현행 타입으로 `Schematic` 80 B, `Layout` 424 B라 `clippy::large_enum_variant`가 발생했다. `Layout.phys: Box<PhysicalLayout>`로 옮기고 생성자에서 `*phys`로 소비한 형태는 해당 경고를 통과했다. 원안의 3변형 자체에서는 이 경고가 없었다. 별도로 `L1:194-197`의 `CompareMap`에 `Default`를 파생하면 `src/ir.rs:7-23`의 두 `ModuleId`에서 E0277이 난다. L1에서 실제 두 ID로 초기화하고 불필요한 파생을 빼면 된다.
- **L2 계약** — `L2:146-154,175-176,184-185,203-213,245,262-265`에 따라 `src/vcd/mod.rs`가 `parser.rs`의 `parse_vcd<R: BufRead>(reader: R) -> Result<VcdData>`를 재노출한다. `crate::vcd::parse_vcd(ALU_SIM_VCD.as_bytes())?`를 1·6의 `ViewerOptions.vcd`에 넣는다. `src/vcd.rs`와 `parse_vcd_str`는 선행 계약에 없다. `App`은 `set_vcd`에서 링크와 커서를 가진 상태로 바꾼다. 1은 RTL의 하위 스코프, 6은 게이트 top의 공통 포트와 이스케이프된 넷을 확인한다. 두 설계의 전체 매칭 수가 같을 필요는 없다.

### 2. DEF에서 전용 오류를 변환하고 Verilog의 빈 설계 반환을 막는다

`L3:165-168,441-443`의 `parse_def` 인자 순서는 맞다. 반환형은 `Result<PhysicalLayout, DefError>`다. `src/phys/def_lef.rs:238-286`에 정의된 두 `From`은 모두 `DefError`를 만드는 방향이다. `anyhow::Result<PhysicalLayout>` 래퍼 안에서 `parse_def(...)?`를 컴파일하니 `DefError: StdError`가 없어 E0277이 났다.

- **수정** — 같은 모듈 안에서 `.map_err(|e| match e { DefError::Read(e) | DefError::Syntax(e) => e })?`로 내부 오류를 꺼낸다. 파일 로더의 기존 경로별 오류 문구는 유지한다. 성공 후 각 셀의 `build_index()`, 이어 `layout.build_die_map()`을 한 번씩 수행한다. 이 형태로 두 물리 픽스처의 디스크 대조를 통과했다.
- **Verilog** — `L3:90-95,427`에는 현재 로더의 `src/verilog.rs:78-89`가 빠졌다. 빈 문자열도 문법 파싱에 성공하며 `select_tops`는 빈 벡터를 반환한다. 검증 코드에서 `primary_top() == None`을 재현했다. 이 설계로 `App::with_surface`를 호출하면 `src/tui/app.rs:265`에서 패닉이 난다. 공개 문자열 파서 역시 추출된 모듈이 없으면 파일명과 함께 한 번 실패하게 한다. 내장 두 파일에 추가 검사는 필요 없다.
- `src/verilog.rs:52-93,172-207,348-353,813-817,970-1003`처럼 지역 `wildcards`를 전달하고, 실패는 `describe(&diagnostic(...))`로 표현한다. 성공·실패 모두 빈 문자열로 캐시를 정리한 뒤 반환한다. `link_instances(&mut design, &wildcards, lib.as_deref())` 후 `design.cell_lib = lib`와 **`design.top_modules = select_tops(&design, None)?`**를 대입한다. 마지막 값을 버리면 `src/ir.rs:373-378`이 첫 모듈로 돌아가 RTL이 `decoder`에서 열린다.

### 3. HELP 페이지는 맞지만 고정 행 간격과 비-Lab 표시 조건이 맞지 않는다

`L3:33,51-52,264,314,460,465,495-499`의 L1 1–2행, L2 2행 가정과 `P=26`은 병합 뒤 값이 아니다. `src/tui/modals.rs:19-61,108-131`의 실제 행에 `L1:41,428-431`, `L2:43,289-294`, `L3:264`를 순서대로 적용해 렌더했다. 인덱스는 0부터 센다.

| 단계 | 행 수 | P | D / T / e | Search | 24행 End에서 보이는 범위 |
|---|---:|---:|---|---:|---|
| 현행 | 41 | 26 | 33 / 34 / 35 | 40 | [19, 41) |
| L1에서 m 뒤에 B / F 삽입 | 42 | 27 | 34 / 35 / 36 | 41 | [20, 42) |
| L2에서 Search 앞에 3행 삽입 | 45 | 27 | 34 / 35 / 36 | 44 | [23, 45) |
| L3에서 z / Z 뒤에 M 삽입 | 46 | 27 | 34 / 35 / 36 | 45 | [24, 46) |

최종 `M=40`, 스크롤 안내 41, VCD 42–44다. 66열 모달 내부 64열에서 가장 긴 행은 63열이다. 24행 End에서 화면 y=4에 P, 17에 M, 22에 Search가 함께 나왔다. `tests/synopsys_tui.rs:478-492`는 유지된다. P만 고려하면 49행까지 가능하며 50행 화면의 내부 높이 48이 더 강한 상한이다.

`tests/tui_labels.rs:140-145`는 마지막과 첫 설명의 차를 정확히 40으로 고정한다. L1이 41로 바꾸면 `L2:294,431`의 ‘아직 40이면’ 조건이 실행되지 않아 L2부터 44와 충돌한다. L2에서 44로 고쳐도 전역 M을 추가하면 45가 된다. `L3:354`에서 해당 테스트는 읽기 전용이다.

**수정** — L2에서 44로 정확히 갱신한다. L3는 `L3:51`의 비-Lab UI 부재를 지켜 Lab에서만 M 행을 넣고, 같은 표시 목록의 길이로 모달 높이·`scroll.fit`·행 출력을 계산한다. 일반 화면의 간격은 44로 유지하고 `tests/tui_lab.rs`에서 Lab 45와 End 공존을 검증한다. `>= 40`으로 완화하지 않는다. 전역 M을 택하려면 비-Lab 요구와 B의 쓰기 소유권, 고정값 45까지 함께 바꿔야 한다.

### 4. 기존 범례 접두사는 유지되지만 Lab의 첫 프레임은 80열을 넘는다

`L3:32,242,288-307,313,321-328,407,468,481`은 같은 하단 한 행에 상태, 활성 힌트, 범례 머리, 추가 힌트를 모두 둔다. `src/tui/view.rs:121-128,151-161,507-545`는 상태 앞 1칸·뒤 2칸까지 렌더하고 한 행에서 잘라낸다. `src/tui/input.rs:73-75`는 첫 유효 입력 때에야 상태를 지운다. 인자 직접 실행과 다른 레슨 전환은 긴 제목이 붙은 상태에서 시작한다.

계획의 제목·공백과 `Paragraph`를 사용해 마지막 필수 힌트의 끝 열을 쟀다. 1부터 세며 범례 꼬리는 제외했다. 2번은 L3가 제시한 Schematic 머리를 적용한 경우다.

| 레슨 | 제목 상태 포함 | 상태 제거 | 80열 첫 화면에서 잘리는 예 |
|---|---:|---:|---|
| 1 rtl-sim | 106 | 59 | B/F:Cone 전체 |
| 2 compare | 84 | 48 | B/F:까지만 보임 |
| 3 sta | 126 | 74 | x: 다음부터, 120열에서도 B/F가 잘림 |
| 4 rc | 116 | 71 | B/F:Cone, D:Die |
| 5 tapeout | 109 | 65 | D:Die |
| 6 full | 177 | 130 | x 다음부터, 120열에서도 P:PG가 잘림 |

6번은 상태·범례 머리를 모두 빼도 힌트만 93열이며 구분을 한 칸씩으로 줄여도 82열이다. `L2:257-258`의 상단 시각 배지도 주의가 필요하다. `src/tui/view.rs:268-317,341-369`에 모드 직후 Lab, STA·RC 뒤 `[VCD: 0 ns]`를 넣으면 6번의 80열은 `[VCD:`에서 끝난다. 5번의 `DRC: 1/4`와 3번의 STA 배지는 들어간다. 6번의 활성 여부는 상태와 양쪽 장면에서도 확인해야 한다.

- **수정** — 중복된 시작 상태 제목을 빼고 배지와 카드에 제목 역할을 맡긴다. Lab에서 한 줄을 초과하면 하단을 두 줄로 배치한다. 6번의 첫 줄은 `M:Lab  w:RC  t:Timing  {}:Path  x:Clk  V:DRC  ():Jump  W:Wave  ,;:Step  P:PG` 76열, 다음 줄은 `B/F:Cone  D:Die` 15열과 실제 동작 결과를 우선 배치하고 남는 곳에 일반 조작을 둔다. `regions`와 `layout_canvases`에 같은 높이를 적용한다. 상태나 오류가 범례 꼬리에 묻히지 않게 한다. 6번의 시각은 짧은 상단 표기나 이미 있는 도크 헤더에서 읽을 수 있게 한다.
- **일반 UI** — `tests/tui_sta.rs:32-38,544-577`, `tests/tui_spef_rc.rs:28-44,317-344`의 테스트 설계는 Liberty가 없고 신규 선택 데이터도 없다. 이 다섯 접두 단언은 L3가 제시한 순서로 유지된다. `tests/tui_labels.rs:82-99`의 상태 우선, `tests/tui_drc.rs:302-336`의 상단 배지와 실제 상태도 유지한다. 일반 화면까지 상태를 옮기면 회귀한다.
- **조건 병합** — `L1:364-381,401-407,419-422`의 Compare는 `ViewMode::Split`이다. 일반 Layout 분기 전에 `self.compare`를 구분해 `COMPARE_LEGEND`를 살리고, 보이는 Gate의 Liberty로 P를 판정한다. RTL 단독에 숨은 Gate만 보고 P를 띄우지 않는다. `L2:258,268-269`의 W 힌트는 기존 한 곳을 사용해 P&R 예외를 유지한다. `L3:294`처럼 단순 추가하면 중복되거나 P&R에서도 나온다. 실제 콘 키는 활성 팬이 회로도일 때 동작하므로 오른쪽 물리 팬에서는 초점을 옮길 키도 안내한다.

### 5. Inspector 카드의 마지막 조작과 일부 첫 동작이 가려진다

`L3:146-151,276-283,312,467,481`의 네 줄 설명을 `src/tui/inspector.rs:37-79,807-846`의 실제 `wrap`에 통과시켰다. `src/tui/view.rs:26-29,158-161,199-237`에 따라 80×24의 정보 열은 28칸, 본문 22행에서 기본 미니맵 10행과 테두리를 빼면 내부는 **26열 × 10행**이다. 요약이 한 줄이어도 `M Switch lesson`은 1·2·3·4·6에서 12행, 5에서 11행에 나온다. 6번의 9자 키는 구분 공백까지 소진해 `P / D / TPG, die view`로 붙는다. 120×40의 내부는 34열 × 26행으로 여유가 있다.

**수정** — 긴 정식 제목은 피커와 목록에 남기고 카드의 설명을 한 줄씩 읽히게 줄인다. 예를 들어 키와 설명 사이에 공백을 명시하고 `n → Enter`, `n → B/F`, `Tab → n → B/F`, `n → c`처럼 선택과 초점을 먼저 알려 준다. `src/tui/app.rs:323-330,1213-1236`에서 초기 선택은 비어 있고 Enter는 인스턴스가 있어야 열린다. `src/tui/input.rs:305-325,479-515`의 Tab은 여러 패널을 순회하고 n은 인스턴스부터 고른다. 2번의 게이트 콘과 4번의 ‘Select net’ 설명을 이 동작에 맞춘다. 6번에서 하단이 두 줄이면 내부는 9행이다. 제목 2행, 짧은 요약 1행, Try 4행, M 1행과 구분선으로 맞출 수 있다. 카드의 마지막 조작까지 첫 프레임 안에서 검사한다.

### 6. 피커의 커서 변경을 실제 모달에 기록하고 이벤트를 소비한다

`L3:243,267-274,311,466`의 `match self.modal`에서 `Some(Modal::LabPicker { cursor })`로 꺼낸 `usize`는 복사된 불변 값이다. 제시된 대입은 E0384를 내며 `mut cursor`로만 바꾸면 다음 키에서 원래 값으로 돌아간다. `src/tui/input.rs:55-109,128-153`에서 기존 두 모달은 모두 조기 반환한다. 새 분기가 아래로 흘러가면 j/k는 카메라, 숫자는 레이어, q는 종료까지 실행할 수 있다.

**수정** — `self.modal.as_mut()` 또는 `ref mut cursor`로 빌려 `*cursor`를 갱신한다. Enter는 ID를 값으로 얻은 뒤 대여를 끝내고 전환한다. 모든 피커 키는 한 번만 처리하고 변경 여부를 반환한다. M은 `repeats`에 넣지 않는다. `src/tui/input.rs:44-51,55-72,114-125,336-341`의 카메라 일괄 처리 제외, Ctrl+C, 반복·마우스 처리를 재사용한다. `src/tui/search.rs:169-203`의 검색창 M은 문자 입력이다. 일반 화면의 미바인딩 키도 기존 상태를 지울 수 있어 비-Lab 무동작은 ‘피커·레슨 전환 없음’으로 검사하고, 반환값 false 단언은 상태가 빈 경우에 둔다.

### 7. 그래픽 전환에서 이전 터미널 버퍼를 무효화해야 한다

`L3:20,51,244-251,274,329,404,464,482`의 양쪽 `clear_graphics()`와 새 `App`만으로는 같은 그림 아래에 남은 피커를 지우지 못하는 경우가 있다. `src/tui/view.rs:68-101`의 `obscured` 값은 맞다. `src/render/gfx.rs:144-152,165-195,207-241`에서 Sixel은 **같은 표면**이 가림 해제를 관찰해야 원점 색을 바꾼다. `clear_graphics()`는 캐시와 Kitty ID를 정리한다. Ratatui가 이전 프레임으로 기억하는 셀은 터미널이 소유한다.

- **재현** — 6번에서 W로 도크를 접은 것과 같은 높이를 사용하고 t·x·V를 꺼서 오른쪽 DEF+RC를 4번과 같게 맞췄다. 현행 두 Split 장면을 fit하고, `GfxSurface`로 74×13 피커를 겹친 버퍼와 새 표면의 4번 버퍼를 비교했다. 80×24의 오른쪽 원점 (38, 2)과 120×40의 (57, 2)는 피커 위에 있다. Sixel은 같은 표면으로 닫으면 양쪽 크기 모두 원점이 갱신되고, 새 표면으로 바꾸면 두 경우 모두 원점 갱신이 0회였다. 나머지 이미지 셀은 Skip이라 원점 재전송이 필요하다.
- **Kitty** — 종전 그림이 캐시에 있을 때는 새 표면의 전송 문자열이 달라 재전송됐다. 마지막 토글과 M이 한 입력 묶음으로 들어가 피커 프레임에서 그림을 처음 인코딩한 경우도 검사했다. 두 원점의 전송 문자열이 같아 새 프레임에서 전송이 생략됐다. 실제 TTY에서 이전 ID를 삭제하면 같은 ID를 다시 보내야 한다. 입력 묶음 경로는 `src/tui/mod.rs:284-293,321-323,390-428`이다.
- **근거 및 수정** — `ratatui-image-12.0.0/src/protocol/sixel.rs:91-106`, `ratatui-image-12.0.0/src/protocol/kitty.rs:62-69,192-210`, `ratatui-core-0.1.2/src/buffer/diff.rs:129-141`에서 동일 원점 셀의 생략을 확인했다. 새 앱 생성에 성공한 뒤 기존 두 표면을 정리하고, 그래픽 레슨을 실제로 교체한 프레임에서만 `src/tui/mod.rs`의 다음 draw 전에 `terminal.clear()?`로 이전 버퍼를 비운다. `ratatui-core-0.1.2/src/terminal/buffers.rs:147-173`에서 back buffer도 초기화한다. 빈 버퍼와의 대조에서는 두 프로토콜 모두 원점이 갱신됐다. 입력 묶음 안에 교체가 있었는지 전달하면 되고 매 프레임 삭제나 새 프로토콜 계층은 필요 없다.
- `src/tui/app.rs:89-100,2063-2073`의 표면 필드는 `pub(super)`다. B가 소유한 `app.rs` 내부에서 좌우 clear 횟수를 확인하고 `tests/render_surfaces.rs:1300-1327,1345-1407,1409-1443`의 방식으로 전환 전후 버퍼를 대조한다. 기존 검사는 같은 표면의 모달 복구까지 다룬다.

## 보완 권고

1. **상태의 출처를 한 곳으로 줄인다.** `L3:99-114,131-135,157,230-241`은 `lesson.guide`와 `options.lab_guide`를 각각 저장한다. `from_lab_lesson`에서 `loaded.lesson.guide`를 새 앱에 직접 넣으면 가이드와 배지가 같은 레슨을 가리키며 일반 `ViewerOptions`도 그대로 둔다. 이 경우 L3.0에서 리터럴 일괄 수정이 필요 없다. `prefers_color_surface`는 실데이터에서 `Layout` 여부와 같으므로 실제 payload가 완성되면 파생할 수 있다. 스텁으로도 4–6의 색상 전환을 확인하려면 현재 불리언을 유지하는 편이 간단하다.
2. **인메모리 보장의 범위를 분명히 한다.** `L3:77-84,94,330-334`의 두 파일에는 include 지시문이 없다. 현재 호출의 다섯째 인자 `false`는 include 처리를 허용한다. `sv-parser-pp-0.13.5/src/preprocess.rs:146-154,609,677-696`에 파일 탐색과 열기 경로가 있다. 공개 API 전체에 읽기 0건을 약속하려면 `ignore_include=true`의 의미를 명시하거나 내장 단일 파일 전용으로 범위를 좁힌다. 무픽스처 CWD 실행은 상대 경로 의존을 잡는다. 파일 접근 횟수는 로더 호출 경로로 따로 확인한다.
3. **예시와 수치의 기준을 통일한다.** `L3:15,36,49,336,389,476,502`의 용량은 원본 바이트 추정치다. 이 작업 트리의 13개가 69,275 B, 같은 Git blob 합은 67,321 B다. VCD 크기와 바이너리 증가량은 병합 후 측정한다. `README.md:7-15,73-82,119-154,195-240`의 첫 명령을 `sililand lab`으로 통일하고 `sililand lab 1..6` 대신 실제 입력인 `sililand lab 1`, `sililand lab full`을 적는다. 6번은 미리 읽은 산출물을 함께 보여 주므로 외부 툴을 시작하는 `flow`와 구분해 설명한다.
4. **로더 실패와 재선택의 결과를 짧게 확인한다.** `L3:245-250,329,464`에서는 같은 ID를 고르면 모달만 닫혀 현재 확대·선택·스크롤을 유지하고, 다른 ID의 로드나 표면 생성 실패 때는 현재 화면에 오류를 표시한다. 순서는 상세 계약처럼 새 앱 구성 성공 후 정리로 통일한다. 실제 순환에서 6→1은 VCD 자체가 양쪽에 있어 커서·재생·선택이 첫 상태인지도 본다. 1→5에서 VCD 제거, 5→2에서 DRC·물리 상태 제거, 2→3에서 비교 해제를 구분하면 원인이 바로 드러난다.

## 순수 인메모리 로더 대조

`Cargo.toml:2-4,12-21,23-42,52-53`과 `Cargo.lock:2463-2464,2513-2514`에서 2024 edition, unsafe 금지, `sv-parser`와 전처리기 0.13.5를 확인했다. `cargo package --list --allow-dirty --locked --offline`에 현재 13개가 모두 있다. `src/lib.rs:1-12`에는 아직 lab·vcd 모듈이 없다. 아래 각 파일명은 `fixtures/synopsys/` 기준이고 RTL과 LEF만 별도 경로를 적었다. 크기는 현 작업 트리 기준이다.

| L3 | 내장 파일 · 바이트 | 실제 선언과 대조 결과 |
|---|---|---|
| 68,177 | mini_stdcell.lib · 21,823 | `src/liberty.rs:16-35`의 `parse_liberty_str(src: &str, name: &str) -> Result<CellLibrary>`를 `Arc::new`로 감싼다. 18셀 모두 PG 핀이 있다. |
| 69,178 | alu_timing.rpt · 9,710 | `src/sta/timing.rs:133,170,441`의 `parse_timing(src: &str, name: &str) -> Result<TimingReport>`. 실제 3경로 slack은 −0.420, +1.150, −0.080 ns다. |
| 70,178 | alu.sdc · 1,630 | `src/sta/sdc.rs:181-184,427`의 `parse_sdc(src: &str, name: &str) -> Result<SdcConstraints>`. 기본 clock 1개다. |
| 71,178 | alu.sdf · 6,010 | `src/sta/sdf.rs:187-190,219`의 `parse_sdf(src: &str, name: &str) -> Result<SdfData>`. 11셀이다. `src/sta/mod.rs:14-45`에서 timing·sdc·sdf를 각각 Some으로 감싼다. |
| 72,172,185 | alu.spef · 5,448 | `src/phys/spef.rs:133,193`의 `parse_spef(reader: impl BufRead) -> Result<SpefSummary>`. 바이트 슬라이스 입력, 12넷이다. `src/phys/mod.rs:13,38`에서 `phys::spef::parse_spef`는 이미 공개이고 짧은 경로만 새 재노출이다. |
| 73,186 | alu_drc.rve · 1,296 | `src/phys/drc.rs:165-174`, `src/phys/mod.rs:28`의 `parse_drc(text: &str) -> Result<DrcReport>`. 4규칙, 4위반이다. |
| 74,179 | mini_pdk.tf · 6,657 | `src/phys/techmap.rs:25,108-109`의 자유 함수 `phys::techmap::from_tf(&str) -> Result<PdkStack>`. |
| 75,186 | mini_pdk.map · 1,677 | `src/phys/techmap.rs:117,165-169`의 `phys::techmap::from_map(&str) -> Result<PdkStack>`. `src/phys/mod.rs:14,37`, `src/phys/pdk.rs:174-185`에서 `PdkStack`의 파일 진입점은 `from_layer_map_file`이다. `PdkStack::from_tf`와 `::from_map`은 없다. |
| 76,180 | alu_sim.vcd · L2 예정 | `L2:175-176,184-185,211-213`의 `parse_vcd`를 사용한다. 기존 인메모리 파서 보유 수는 현재 8파일, L2 병합 후 9파일이다. |
| 77,176,191 | fixtures/verilog/02_alu_hier.v · 2,112 | `src/verilog.rs:40-43,57-77`의 40행은 파일 로더, 70행은 빈 입력으로 캐시를 비우는 호출이다. 가상 `virtual_lab.v:47:1`, 4모듈, top 인스턴스 3개, 넷 12개를 얻었다. |
| 78,177 | alu_syn.vg · 4,146 | 같은 경로에서 Liberty와 함께 `alu_syn.vg:16:1`, 10모듈, top 인스턴스 27개, 넷 30개를 얻었다. `fixtures/verilog/02_alu_hier.v:47,63,73,84`, `fixtures/synopsys/alu_syn.vg:16`과 일치한다. |
| 79,165 | fixtures/layout/alu_sky130.lef · 2,161 | `src/phys/def_lef.rs:39-58`의 `parse_lef(&str, &mut LefLibrary) -> Result<()>`와 `LefLibrary::default()`로 충분하다. |
| 80,166 | alu_icc2.def · 5,592 | `src/phys/def_lef.rs:221-258,281-286`의 `parse_def(impl BufRead, &str, Option<&LefLibrary>, PdkStack)`에 `"alu_icc2"`와 복제한 stack을 준다. 계획의 공개 이름은 `parse_def_with_stack`이다. 오류 변환은 필수 2번을 따른다. |
| 81,168 | alu_top.oas · 1,013 | `src/phys/oasis.rs:35-62,495-529`의 `Reader<'a, R: Read>::new(R, &'a mut PdkStack).read() -> Result<Vec<RawCell>>`와 `src/phys/gds.rs:138-145,188-194,218-233`의 `build_physical_layout(raw, path, top, stack, true, "OASIS")`가 맞다. 공개 이름은 `parse_oasis_with_stack`이다. |

`parse_def_str`와 `parse_oasis_bytes`는 위 두 신규 래퍼의 용도를 가리킨다. 같은 동작을 하는 별칭을 추가할 이유가 없다. `src/phys/mod.rs:22-38,245,485-507`에서 재노출과 색인·다이맵 메서드를 확인했다.

**SourceSpan 확인** — `sv-parser-0.13.5/src/lib.rs:73-75,240-257`의 선언은 `parse_sv_str<T: AsRef<Path>, U: AsRef<Path>, V: BuildHasher>(s: &str, path: T, pre_defines: &Defines<V>, include_paths: &[U], ignore_include: bool, allow_incomplete: bool) -> Result<(SyntaxTree, Defines), Error>`다. `L3:94`의 여섯 인자가 그대로 컴파일된다. `sv-parser-pp-0.13.5/src/preprocess.rs:45,70,332-349`에서 원본 경로와 오프셋을 보존한다.

`Sources::insert_str`는 신규 메서드다. `src/verilog.rs:136-169,389,675,753`의 같은 경로에 `(Arc<Path>, [0, 각 LF 직후 바이트 위치…], text.len())`을 미리 등록하면 `contains_key`가 참이어서 파일을 다시 열지 않는다. `line_col`은 길이로 오프셋을 한정하고 `partition_point`로 1부터 세는 행·바이트 열을 구한다. `src/ir.rs:25-30`의 위치를 `src/tui/inspector.rs:126,212,848-856`이 파일명과 행으로 표시한다. 두 입력 모두 등록 경로가 한 개로 유지됐다. 같은 경로명을 준 메모리 파싱 결과는 파일 로더의 전체 `Design`과 같았다. 오류 입력도 `bad.v:2:6: syntax error`로 나왔다.

**물리 조립 확인** — 메모리와 디스크의 `(title, cells, components, nets, layers, die_map 존재)`를 대조했다. DEF는 `(alu_top, 4, 5, 14, 13, true)`, OASIS는 `(alu_top, 5, 6, 0, 6, true)`였고 OASIS에 30×6 배열이 남았다. `src/phys/cross_probe.rs:37-55`, `src/main.rs:631-636`의 `CrossProbeMap::build(&design, top_id, &phys) -> Self`로 DEF의 `u_alu/u_add\/0`과 `alu_result\[0\]`가 각각 `u_alu/u_add/0`과 `alu_result`로 해석됐다. 경로가 다른 디스크 대조에서는 `SourceSpan.file`과 STA의 `source`를 구분해 비교한다.

## 6레슨과 세션 상태 대조

`L3:142-151,181-190,322-329,444-451`의 조합을 대조했다. 아래 Auto 결과는 `TerminalCaps::default()`인 헤드리스 기준이다. 명시적 표면과 그래픽 지원 터미널의 결과는 아래의 공통 규칙을 따른다.

| 레슨 | 입력 및 초기 뷰 | 첫 상태와 실제 조작 |
|---|---|---|
| 1 rtl-sim | RTL + VCD, Schematic, Box | `L2:245,256,263-274`에 따라 도크·값 표시 켜짐, 재생 정지, 첫 시각. W와 ;로 표시·시간을 바꾼다. 무인자 실행만 피커가 위에 열린다. |
| 2 compare | RTL과 VG + LIB, Compare Split, Box | `L1:340-381,406-407`에 따라 왼쪽 RTL, 오른쪽 Gate, P&R 없음, PG 꺼짐. n으로 대응 항목을 선택하고 P로 게이트 핀을 보인다. |
| 3 sta | VG + LIB + RPT + SDC + SDF, Schematic, Box | `src/tui/sta_state.rs:22-64,87-94`에서 timing·clocks 켜짐, 경로 0. 첫 배지는 `[STA: 1/3 slack -0.420 ns VIOLATED]`다. 다음 경로는 실제 픽스처 +1.150 ns다. `tests/tui_sta.rs:565-569`의 +0.850은 합성 데이터다. |
| 4 rc | DEF + LEF + TF + VG + LIB + SPEF, Split, HalfBlock | `src/tui/app.rs:291-312,478-495`의 RTL 슬롯에 게이트 설계와 xprobe가 들어가고 RC는 켜진다. w로 토글, v는 Split → Layout → Schematic 순서다. |
| 5 tapeout | OAS + MAP + RVE, Layout, HalfBlock | `design`과 xprobe가 없고 `src/tui/app.rs:505-544`에서 DRC 표시, 커서 0, 첫 배지 1/4다. )로 2/4로 이동한다. 깊이를 제한하면 광학 다이 표시는 꺼진다. |
| 6 full | 4번 + RPT + SDC + SDF + RVE + VCD, Split, HalfBlock | PG는 꺼지고 STA·RC·DRC와 VCD가 켜진다. 오른쪽 물리 장면은 RC·STA·DRC, 왼쪽 게이트 장면은 VCD 링크와 값을 확인한다. `App::layout_with_surface` 경로이며 외부 `FlowRun`은 시작하지 않는다. |

- **초기화와 표면** — `src/tui/mod.rs:141-159,183-193,218-248`, `src/render/mod.rs:48-58,121-180,192-225`를 따르면 최초 한 번 `TerminalCaps::for_surface`를 구하고 `run_app(app, None)`을 호출한다. Auto는 tmux 밖에서 보고된 프로토콜과 picker가 있으면 Kitty, 다음 Sixel을 택한다. tmux 안이거나 지원이 없으면 Box이고 `resolve_pnr_surface`가 이 Auto·Box 조합만 HalfBlock으로 바꾼다. 명시 Box·Braille·HalfBlock은 그대로, 지원되지 않는 명시 Kitty·Sixel은 메시지와 함께 실패한다. `L3:35,51,222-227,463`의 기대값에 이 조건을 붙인다.
- **이관** — `src/tui/app.rs:186-249,260-278,316-369,927-955,963-982,1172-1189`의 필드와 접근 범위를 확인했다. `self.caps.clone()`과 원래 `lab_surface_arg`는 생성자에, `area`·`smooth_camera`·`export_dir`는 교체 전에 새 앱에 전달한다. 이어 `layout_canvases()`와 `fit()`이 현재 크기로 양쪽 카메라를 즉시 맞추고 재질의한다. 실행 중 g로 바꾼 표면은 다음 레슨에서 원래 CLI 선택으로 돌아간다. `run_app`을 다시 호출하지 않는다.
- **초기화 범위** — `blank`의 Canvas·선택 없음·빈 path·PG off·미니맵 on·라벨 Auto, 새 장면·history·drag·ruler·layout·오버레이·세대와 양쪽 스크롤을 유지한다. 이전 `inspector_cache`와 미니맵·물리 쿼리 캐시를 이관하지 않는다. `src/tui/inspector.rs:52-79`는 새 항목에서 스크롤을 0으로 되돌린다. 같은 레슨에서는 그 위치를 보존한다. `src/tui/ruler.rs:12-19`, `src/tui/pnr_session.rs:43-47,231-236`, `src/tui/flow_session.rs:104-124`상 기존 P&R 세션은 drop 시 취소되며 Lab이 Flow 세션을 만들 이유가 없다. `L3:251`의 콘 필드명은 `L1:343-360`의 `cone_dir`·`cone`과 `compare` 내부 필드다.
- **표시 조건** — `src/tui/app.rs:417-447,716-730`에서 `layout_shown()`과 광학 다이 활성은 다르다. D는 레이아웃에서 모드를 바꾸고 픽셀 표면·깊이 전체·다이맵·레이어 조건이 맞아야 광학 표현이 보인다. `src/phys/hier.rs:64-69`가 장면의 다이맵을 물리 원본에서 복제하거나 깊이 제한 때 비운다. `src/tui/app.rs:588-615,640-669,848-923`과 `src/sta/overlay.rs:65-88,123-136`은 회로도와 물리 장면에 각 오버레이를 별도로 적용한다.

## 트랙 소유권과 독립 빌드

`L3:348-357`의 독점 소유 열을 경로로 나누어 집합을 계산했다. **A 5개, B 8개, 교집합 ∅, 합집합 13개**다. `L3:352,355,363-390`의 선행·통합 작업은 순차 실행이다. 파일 충돌 조건은 충족한다. 독립 빌드는 필수 1–3·6번의 계약을 먼저 맞추는 조건으로 가능하다.

| 단계 | 소유 범위와 Core / 중단선 | 독립적으로 완료할 범위 |
|---|---|---|
| L3.0 | `src/lib.rs`, `src/verilog.rs`, `src/lab.rs`, `src/tui/mod.rs`, `src/main.rs`, `tests/asic_learning_lab.rs` · 155 / 465 | L1·L2를 실제 병합한 뒤 API와 옵션을 고정한다. ID별 가이드와 공통 RTL을 반환하는 스텁으로 빌드·테스트한다. |
| L3-A | `src/lab.rs`, `src/phys/{def_lef,oasis,mod}.rs`, `tests/lab_loader.rs` · 150 / 450 | 공개 파서와 xprobe, STA·SPEF·DRC·VCD 데이터, 두 설계의 맵을 B 없이 검사한다. TUI용 가이드 표시나 키 전환에 의존하지 않는다. |
| L3-B | `src/main.rs`, `src/tui/{mod,app,input,view,inspector,modals}.rs`, `tests/tui_lab.rs` · 250 / 750 | 스텁으로 CLI·커서·현재 ID·가이드와 같은 ID 닫기를 검증한다. 합성 payload와 기존 디스크 로더로 각 시작 장면을 별도 구성해 힌트·전환 시 이전 상태 제거를 검증한다. 내부 필드는 소유 파일의 단위 테스트에서 본다. |
| L3.2 | `tests/l3_lab_e2e.rs`, `README.md`와 최소 병합 보정 · 15 / 45 | 실데이터로 6→1→5→2와 물리 6→4 전환, 실제 매칭·키·무픽스처 CWD를 검증한다. `L3:339-344,485`의 fmt, all-targets Clippy, 전체 테스트, bench 컴파일, release 성능 검사를 병합본에서 실행한다. |

`L3:155,309-314,429,460,469`의 스텁은 1–6 전부 `Schematic`을 돌려준다. B가 합성 Layout을 출발점으로 만들어도 `switch_lab_lesson(id)`는 새 목적지를 다시 스텁에서 읽는다. B 단독으로 실제 5번의 설계 부재나 2번의 Compare 진입까지 증명한다는 문구를 고친다. 목적지까지 합성 전환이 필요하면 실제 교체 부분만 `LoadedLesson`을 받게 분리해 내부 테스트에서 호출할 수 있다. 로더 주입 프레임워크는 필요 없다. `L3:41-46`의 3배 중단선 산술은 맞다. 문서·테스트는 예산에서 제외하며 B의 화면 보정과 그래픽 무효화는 병합 보정 45줄로 미루지 않는다.

## 가드·상태·플래그·과설계 감사

`anti-defensive-build` §7에 따라 `L3:399-407`의 7개 행과 본문·Brief에만 있는 조건을 함께 분류했다. ‘유지’는 정상 사용에서 도달하거나 §3에 해당하는 경우다. ‘통합’과 ‘제외’는 기존 기능이나 검사를 약화하지 않는 범위다.

| 계획의 가드·상태·표·플래그 | 정상 사용에서 도달하는 조건 | 판정과 사용자에게 보이는 결과 |
|---|---|---|
| 15–17, 97–114, 137–154 · 6개 카탈로그와 3–4개 Try 키 | 목록·피커·카드를 차례로 볼 때 | 유지. 같은 번호·제목·키를 공유한다. 6과 4는 콘텐츠 수로 두고 별도 길이 검사를 추가하지 않는다. |
| 153, 401 · trim, 대소문자 무시, 번호·슬러그 검증 | 공백·대문자·오타가 있는 인자 | 유지. 맞는 값은 즉시 열리고 오타에는 허용 목록과 `--list`가 나온다. 목록을 별도 문자열 표로 중복 관리하지 않는다. |
| 155, 181, 429 · u8 범위와 1→0 기반 변환 | 공개 로더에 0·7이 들어오거나 첫 항목을 고를 때 | 유지. 뺄셈 전에 잘못된 ID를 한 번 거부한다. 이미 유효한 가이드 ID의 반복 포화 연산은 생략한다. |
| 197–219, 402 · 선택 인자, `--list` 조기 종료와 충돌 | 목록만 요청하거나 번호와 목록을 함께 줄 때 | 유지. 목록은 TTY 탐색 없이 성공하고 서로 다른 실행 의도는 clap이 한 번 설명한다. |
| 217–227 · 무인자 분기와 `open_picker` | 첫 실행 또는 지정한 레슨 직접 실행 | 유지. 무인자만 1번 위에 피커가 열리고 Esc가 1번을 시작한다. 별도 지속 플래그가 필요 없다. |
| 90–95 · 가상 이름·행 시작표, 원본 캐시 적중 | 소스 위치를 표시할 때 | 유지. 없는 파일을 열지 않고 실제 행을 읽는다. 기존 파일 인덱스 계산식을 공유한다. |
| 94–95 · 진단, 빈 모듈, packrat 정리 | 파싱 실패·내용 없는 입력·여러 레슨 반복 | 유지 및 필수 2 반영. 한 번의 오류 또는 정상 설계를 반환하고 파서 캐시를 남기지 않는다. |
| 164–172 · LEF 병합, DEF 오류와 색인, 가변 PDK 복제, OAS top 선택 | 4–6번의 물리 레이아웃 로드 | 유지. 파일 로더와 같은 칩·교차 선택·다이맵을 얻는다. SPEF의 짧은 경로 재노출은 선택 사항이다. |
| 174–187 · 내장 상수 14개와 조립 함수 5개 | 둘 이상의 레슨이 같은 라이브러리·파서 조합을 사용할 때 | 유지. `alu_rtl`, `alu_gate`, `alu_sta`, `alu_def_split`, `alu_vcd`로 재사용하고 결과 캐시·임시 파일은 만들지 않는다. |
| 118–135, 182–187 · payload, 비교 맵, 선택적 RTL·옵션 | 2번 비교, 4·6번 분할, 5번 단독 레이아웃 | 통합. L1이 맵을 한 번 만들고, RTL 부재 시 단독 화면이 열린다. 중복 맵을 제거한다. |
| 131–135, 157, 230–241 · 가이드 참조와 Lab 여부 | 레슨별 배지·피커·가이드·힌트 표시 | 같은 레슨 정보에서 가져온다. 일반 앱에는 Lab 장식이 없다. `apply_options` 방식이면 가이드 변경 시 캐시를 비운다. |
| 155, 429 · 전 ID 공통 RTL 스텁 | 병렬 개발 단계의 B 테스트 | 통합 전 제거. 정식 로더 실패 시 다른 레슨을 대신 열지 않는다. |
| 187 · `show_pg: false` | 6번 첫 화면 | 기본값을 사용한다. P를 눌러야 PG 핀이 보인다. |
| 35, 222–235, 406 · 색상 선호, Auto, 원래 CLI 표면, caps | 회로도와 레이아웃을 왕복하거나 표면을 지정할 때 | 유지. 같은 능력 정보로 다시 선택한다. 명시 표면 실패를 다른 표면으로 숨기지 않는다. |
| 243, 258–263, 268–272 · 활성 ID·커서·양끝 제한·숫자·닫기 키 | 탐색, 첫 행 위·끝 행 아래, 직접 열기, 취소 | 유지. 현재 항목 표시와 탐색 강조를 분리한다. 한 번의 입력으로 한 항목만 움직이고 q는 피커만 닫는다. |
| 260, 415 · 74×13, 중앙 정렬·클리핑, 별도 Scroll 없음 | 80×24 또는 더 작은 터미널 | 유지. 내부 72×11에 6개 선택지와 요약·키를 넣고 `Clear`로 배경을 지운다. 13행 미만에서 하단 설명이 잘릴 수 있다. |
| 273–274, 403 · Lab일 때 M, 반복·릴리스·마우스·카메라 차단 | 키를 길게 누르거나 피커 위에서 마우스를 움직일 때 | 기존 모달 분기 유지. 피커가 깜빡이거나 뒷화면이 움직이지 않는다. 검색 입력은 유지한다. |
| 245, 405 · 같은 ID 조기 반환 | 이미 열린 항목을 Enter로 확정할 때 | 유지. 선택·줌을 잃지 않고 바로 복귀한다. |
| 246–247 · 로드·새 앱 생성 실패 | 대상 레슨을 준비하지 못했을 때 | 두 실패를 같은 오류 경로로 통합한다. 기존 레슨에서 원인을 보고 다시 시도한다. 중간 상태·자동 재시도는 없다. |
| 248–251, 404 · 양쪽 정리, 환경 이관, 전체 교체, fit | 다른 레슨으로 이동할 때 | 유지 및 필수 7 반영. 세션 설정은 남고 이전 선택·도크·장면·이미지는 사라진다. |
| 277–287 · 캐시된 안내와 상단 배지 | Lab 시작·전환·Inspector 스크롤 | 유지. 카드가 내용과 함께 스크롤되고 새 레슨에서는 처음부터 보인다. 별도 카드 스크롤은 제외한다. |
| 289–292 · 상태, M, w, t, 경로와 x 분기 | Lab, RC, timing 또는 SDF, 경로, SDC가 각각 있을 때 | 유지. 일반 상태 메시지가 먼저 나오며 SDF만 있으면 t, SDC만 있으면 x가 나온다. 기존 P&R 예외를 유지한다. |
| 293–295 · V와 점프, W와 스텝, P | DRC 레이아웃·VCD·표시 중인 Liberty 설계 | 통합. 기존 W 한 번, DRC와 PG는 해당 화면에서 안내한다. 위반이 0개면 점프는 `DRC: 0 violations`만 내므로 점프 안내를 생략할 수 있다. |
| 253–255, 296–307 · 회로도·PG·다이맵 검사와 다섯 범례 | Split의 초점·Compare 단독 뷰·Flow 단계가 달라질 때 | 기존 팬 판정과 라이브러리 `is_empty()`를 재사용한다. 물리 원본과 장면 다이맵의 중복 OR은 제거해도 실제 로드 상태를 판정할 수 있다. |
| 288–307, 407 · 접두·머리·꼬리 순서와 화면 폭 | 80열에 여러 기능이 동시에 있을 때 | 수정. 기존 일반 접두사를 보존하고 Lab에서는 전체 활성 키를 먼저 읽을 수 있게 한다. |
| 33, 264 · M 행, HELP 폭·높이 제한 | 도움말을 열고 End로 이동할 때 | 48은 테스트 화면의 수용량이다. 표시 항목을 강제로 자르지 않고 필수 3처럼 표시 행 수로 계산한다. |
| 330–334, 359, 478 · 격리된 CWD, 명시 Kitty 중단, 의존성·작업 경로 제약 | 저장소 밖 실행과 패키징 검사 | 유지. 무픽스처 경로에서 `Command::output()`으로 실행해 `--list`는 종료 0, 일반 호출에 `--surface kitty`를 붙이면 비정상 종료와 `did not report Kitty graphics support`를 함께 확인한다. `tests/asic_learning_lab.rs:80-87,263-311`과 같은 방식이다. |
| 39–46, 339–344 · 트랙별 중단선, 변경 제한, 기존 테스트·성능 게이트 | 구현 검토와 릴리스 전 | 유지. 제품 입력에 별도 상한이나 확인 단계를 넣지 않는다. |

**의도적으로 뺀 것과 결과** — `L3:409-415`대로 추출·잠금·진도 파일·채점·강제 순서가 없어 설치 후 원하는 항목을 바로 열 수 있다. 사용자 파일은 기존 CLI로 연다. `e`는 `src/tui/app.rs:1261-1281`에서 현재 장면 제목으로 SVG를 저장한다. 여러 레슨의 top이 `alu_top`이라 같은 디렉터리에서 다시 저장하면 기존 `alu_top.svg`를 덮어쓴다. 레슨 로더의 무디스크 범위와 사용자가 직접 요청한 내보내기를 구분한다.

## 기존 코드·테스트 인용 대조표

| 계획서 위치 | 실제 확인 위치와 판정 |
|---|---|
| L3:34, 156–158, 430 · 옵션 | `src/tui/mod.rs:75-86`의 Debug·Default와 4필드, `src/main.rs:575-580,591-596,642-647`, `tests/asic_learning_lab.rs:341-346`의 전 필드 리터럴이 맞다. `src/main.rs:661-664`, `tests/tui_sta.rs:281-284,326-329`, `tests/tui_spef_rc.rs:194-196`, `tests/s3_e2e.rs:146-148`, `tests/sta_e2e.rs:225-228`은 이미 기본값을 쓴다. `L1:340,589`, `L2:262,431` 반영 후 남은 전 필드 리터럴만 정합한다. |
| L3:197–227, 257–287 · 진입점 | `src/main.rs:20,26,29-51,69-80,369-372,541-557`에서 Lab 변형과 dispatch를 함께 추가한다. `src/tui/mod.rs:29-41,232-248`에서 App·Modal 재노출과 같은 모듈의 `run_app` 호출이 가능하다. `src/tui/modals.rs:13-17,64-73,133-141`에서 enum과 비공개 `centered`를 같은 파일에서 사용한다. `src/tui/view.rs:10,129-134,641-646`에 렌더 분기·import가 필요하며 `src/tui/inspector.rs:18,66`에서 `ACCENT`를 가져오고 가이드 뒤에 기존 item 행을 이어야 한다. |
| L3:495 · STA | `tests/tui_sta.rs:544-577`은 80×24 y=0의 모드·경로·이름·색과 y=23의 `t:Timing  {}:Path  x:Clk  hjkl:Pan`, `t:Timing  hjkl:Pan`을 본다. `:581-597`은 P 뒤 t, { / }, x가 연속이고 Search가 그 뒤임을 본다. |
| L3:496 · SPEF | `tests/tui_spef_rc.rs:317-344`의 y=23은 `w:RC  hjkl:Pan`, `w:RC  x:Clk  hjkl:Pan`, `w:RC  Tab:Pane`으로 시작하며 P&R에 w가 없다. `:504-532`는 x 바로 다음 w, 키 열의 w, 24행 첫 페이지와 End의 w·Search를 본다. |
| L3:497 · DRC | `tests/tui_drc.rs:474-502`는 w 다음 V와 ( / )의 순서·키 열, 첫 페이지의 DRC 부재와 End의 점프·Search를 본다. 푸터 접두 단언은 없다. `:285-306,310-336,370-383,394-409`에서 다중 배지, 토글 상태, 0건, 회로도에서 무동작을 확인한다. |
| L3:498 · 라벨·다이 | `tests/tui_labels.rs:128-162`의 D→T→e, T 키 열, 전체 간격, 긴 g 설명, End의 P·T·Search와 Pan 부재 중 고정 간격만 충돌한다. `tests/tui_smooth_camera.rs:378-405`는 점프 < D < 저장과 비레이아웃 D 무동작을 본다. 이 테스트에는 End 단언이 없다. |
| L3:499 · PG·스크롤 | `tests/synopsys_tui.rs:469-493`은 m < P < 저장 < Search, 첫 페이지 P 부재, End의 P·Search, Pan 부재다. `tests/tui_integration.rs:652-688`은 120×16 Inspector 스크롤 끝·Home과 120×24 HELP의 첫 화면·End·Esc를 본다. |
| L3:500 · CLI | `tests/cli_validation.rs:94-135`는 export·layout·flow의 옵션 유무를 검사한다. `:488-514,662-684,830-851`은 루트와 기존 5개 명령의 Liberty·PG, STA, DRC 옵션 등장 횟수를 본다. 기존 플래그와 분리된 Lab 인자는 충돌하지 않는다. 새 명령의 도움말·오타·목록 충돌은 B가 맡는다. |
| L3:501 · 학습 픽스처 | `tests/asic_learning_lab.rs:32-63,102-190`의 12개에는 `fc_flow.tcl`이 들어가며 공용 LEF를 별도로 쓴다. L3의 기존 13개는 Tcl을 빼고 RTL을 넣은 집합이다. `:193-260`이 prBoundary·배열·DRC, `:263-399`가 CLI의 Kitty 오류와 PG 켜짐·오버레이·점프·undo를 본다. SVG는 `:402`부터, 모의 fc_shell은 `:471`부터다. 6번에서 PG를 끄더라도 기존 테스트의 true는 유지한다. |
| L3:502 · 크기·성능 | `tests/phys_hier_perf.rs:697-720`은 회전 도형, `:890-958`은 경계와 ID 조회다. 실제 크기 단언은 `:35-45`, 104,000개는 `:1085`, 시간·메모리는 `:1042-1048,1050-1063,1135-1150`이다. Windows release에서 PhysShape 56 B, CellRef 96 B, SceneItem 64 B, Primitive 48 B, 최악 프레임 2.05 ms, overview 0.88 ms였다. `VmHWM`은 Linux에서만 측정된다. 이 검사는 전체 Lab 화면이나 바이너리 증가율을 측정하지 않는다. |

**착수 순서** — L1·L2에서 비교 생성 경로와 HELP 간격을 확정한다. L3.0에서 문자열 파서와 경고 없는 공용 타입을 고정한 뒤 A와 B를 분기한다. A는 DEF 전용 오류를 변환하고 B는 첫 화면·모달 입력·이미지 전환을 담당한다. 통합 단계에서는 실제 여섯 목적지와 무픽스처 CWD를 검증한다.
