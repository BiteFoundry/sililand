# Phase L 경로 뷰 구현 계획 검토

**판정 — 수정 후 착수 권고 · 필수 수정 FL 14건 · 보완 권고 RL 6건**

- 검토 기준은 `sililand` `v0.12.0`의 HEAD `407e9d8ab903a97a92a2496e0bccd98727331191`이다.
- 대상은 `docs/PHASE_L_PATH_VIEW_PLAN.md` v1.0이다. SHA-256은 `C099000F0EE74A79B7414D8AAF39D678473B820102E1D863309C99BAC24B5540`이다. 아래 ‘계획’ 뒤 숫자는 이 파일의 행 번호다.
- 소비자는 `../silista` `v0.1.0`의 `5b675dfe5ba557a2fb120f4e18715adbec78c13b`이다. 검토 시작 시 추적 파일은 깨끗했고 계획서가 미추적 상태였다.
- `TL-D1`–`TL-D5`는 모두 A를 전제로 검토했다. 다섯 방향을 유지하되, 병렬 작업 전에 아래 계약을 확정한다. 코드와 테스트 변경은 각각 0행이다.

가장 먼저 고칠 곳은 Wave 2의 컴파일 경계다. 다음으로 버스 비트를 잃지 않는 연결 정보와 실제로 그린 장면의 종류를 L1–L4가 공유해야 한다. 이 두 값이 사라지면 잘못된 부하가 표시되거나, 5만 셀을 넘는 모듈에서 검색한 셀을 볼 수 없거나, 사용자가 요청한 경로 대신 요약도가 파일로 저장된다.

## 정책 결정

| 결정 | 권고 | 적용 조건 |
|---|---|---|
| TL-D1 | A 유지 | 새 로컬 crate에 파서와 분석을 둔다. ‘외부 의존성 0’은 ‘외부 패키지 튜플 추가 0’으로 고친다. `anyhow`, `foldhash`, `smol_str`는 기존 외부 의존성이다. SPEF 어댑터와 JSON 변환은 루트에 둔다. |
| TL-D2 | A 유지 | compact를 기본으로 하고 `--keep-coords`는 원본 좌표를 자른다. `--scope all`은 그대로 둔다. 부분집합이 실제로 그려지지 않으면 출력 전에 실패한다. |
| TL-D3 | A 유지 | `i`는 Full에서 Path → 활성 Cone → 매칭된 SPICE 순으로 **한 가지를 선택**한다. 다시 누르면 Full이다. 모드 순환으로 읽히는 계획 30을 201에 맞춘다. |
| TL-D4 | A 수정 적용 | 자동 요약과 수동 요약 모두 유지한다. 500셀은 요약을 한 단계 더 보여 줄 판단 기준으로만 쓴다. 더 나눌 수 있는지와 실제 배치 가능 여부가 진입을 결정한다. |
| TL-D5 | A 유지 | CLI·TUI·query와 K 정리 세 건을 유지한다. `--spice`는 비동기 분석 입력이다. 문서에는 현재 버전과 개발 중 동작을 구분하고 릴리스 승인 전 버전은 유지한다. |

## 필수 수정

### FL-01. L4 단독 빌드가 가능한 순서로 SidecarPlan과 PaneState를 묶는다

계획 75–79, 176, 194–197대로면 L4가 `SidecarPlan.spice`를 추가할 때 `src/main.rs:1372-1381`의 전체 리터럴에 필드가 빠진다. L3 브랜치의 변경은 L4 단독 빌드에 보이지 않는다. 또 `src/tui/app/pane.rs:11-26`의 `pub(super)`는 `app` 하위까지만 열려 있다. 형제 모듈인 `input.rs`, `inspector.rs`, `view.rs`, `sta_state.rs`가 직접 새 필드나 `history`를 읽고 쓰면 컴파일되지 않는다.

**최소 수정** L1+L2 병합 뒤 L4의 작은 선행 커밋에서 `SidecarPlan`, `jobs`, `Sidecar::Spice`, 도착 처리·순서 테스트, `main.rs:1372`의 `spice: None`까지 함께 넣고 그 커밋에서 L3와 나머지 L4를 분기한다. L5가 실제 경로를 전달한다. `SpiceDeck`과 `SpiceCutReport`에는 소비자가 요구하는 `Debug`를 둔다. `app` 안에 카드 선택·현재 장면 조회·해당 pane 맞춤 메서드를 두고 `pub(in crate::tui)`로 노출한다. 외부 테스트가 보는 `SchematicFocus`는 `src/tui/mod.rs:46-58`에서 다시 공개한다. L4a의 `SpiceDeck` 분기는 필요한 상태가 생긴 커밋에 넣는다.

### FL-02. L2에서 실제로 호출 가능한 STA 진입점을 완성한다

계획 131은 `apply_timing_to_filtered_schematic_at`을 추가하지만 187은 다른 함수에 `cut`을 넘긴다. `src/sta/overlay.rs:329-386,391-400`에서 `apply_timing_to_schematic_clean`은 8인자에 `cut=false`를 고정한다. 6인자 export 함수는 기존 레이어를 제거하고 SDF 색인을 생성하며 표시를 강제한다. `src/tui/app/overlays.rs:290-305`는 현재 계층, 캐시한 SDF 색인과 `show_timing`을 보낸다. L4 소유 파일에 `src/sta/overlay.rs`가 없다.

**최소 수정** L2에서 기존 호출 두 곳(`src/sta/overlay.rs:341`, `src/tui/app/overlays.rs:296`)을 유지한다. 내부 `schematic_timing`을 `pub(crate)`로 열거나 같은 역할의 단일 진입점에 현재 계층·기존 SDF 색인·visible·cut을 전달한다. L4는 `src/tui/app/mod.rs:55`의 import와 호출만 바꾼다. `cut`은 **해당 pane이 실제 compact일 때** 참이다. 반대편 Full과 숨긴 `t`를 보존한다. `src/sta/overlay.rs:940-956`의 생략된 단계에서 끊는 동작은 `tests/export_fit_scope_png.rs:471-519`로 확인한다.

### FL-03. 파서에서 제목·범위·수치 누락을 구별한다

계획 93–101의 필수 `f64` 값과 250의 ‘계산할 수 없는 식은 값 없이 남긴다’는 동시에 성립하지 않는다. `RC path` 같은 제목과 첫 줄 `R1 a b 1k`를 첫 글자만으로 가르면 소자를 버리거나 제목에서 실패한다. 하위 회로의 `.ENDS`를 `.END`로 처리하면 뒤쪽의 실제 X가 사라진다.

**최소 수정**

- 첫 물리행에서 지시문과 지원 소자의 문법이 맞는 행을 우선한다. 제목 없는 `.SUBCKT`, X/R/C/V/I, 별표 주석 제목, 일반 제목을 각각 고정한다. 따옴표·중괄호 안의 `;`·`$`와 `n$1`은 남긴다. 행 끝 주석은 다음 `+` 본문을 삼키지 않게 제거한다. 중간 `*`는 대기 중인 논리행을 끝내지 않는다. 출처는 시작 행이다.
- 지시문은 대소문자를 접은 **전체 토큰**으로 판별한다. `.SUBCKT`마다 범위를 열고 `.ENDS [name]`에서 한 단계만 닫는다. 내부 X/R/C와 지역 파라미터를 최상위로 올리지 않는다. X의 끝에서 인자 대입과 `PARAMS:`를 떼고 셀명 앞의 독립된 `/`만 구분자로 취급한다. `Xu_alu/U5` 내부의 슬래시는 보존한다. `.INC`·`.INCLUDE`·`.LIB`는 이름·코너·행만 기록한다.
- `.PARAM` 상수와 1단 별칭, 공백 있는 대입, `'p'`, `{p}`, `r=`, `c=`, `m=`를 같은 값 판독기로 처리한다. 병렬 배수는 양의 유한값에 대해 `R/m`, `C×m`으로 정한다. 지수 뒤 가장 긴 접미사부터 읽는다. `1meg`와 `1m`, `mil`, `1fF`, `1pF`, `1.5e-15`의 fF 환산을 고정한다. 지원 밖 수식은 행과 함께 미평가로 남기고 해당 합계를 확정값으로 비교하지 않는다. 미평가 R도 연결 자체는 유지한다.
- `open_buf_tracked` 뒤 `.END` 조기 종료와 `.END` 없는 EOF 모두 마지막 논리행을 처리하고 읽기 오류를 전파한다. 공통 성공 경로에서 `finish_gz(reader, is_gz(path))`를 호출한다(`crates/sililand-core/src/io.rs:34,104-112,245-249`). 이미 EOF까지 읽었다면 추가 소비량은 0이다. 두 경로 모두 잘린 trailer를 테스트한다. 덱·하위 정의·include·소자에 중첩된 위치도 동등성에서 뺀다(`crates/sililand-timing/src/lib.rs:5-17`, 매크로는 해당 crate 내부용).

### FL-04. 비트 선택을 분석부터 배치와 query까지 유지한다

계획 105의 ‘양쪽이 단일 비트일 때만 문자열 비교’는 `instr[28]`에 `instr[3:0]`이나 `{instr[29], b}`도 연결할 수 있다. `fixtures/synopsys/alu_syn.vg:17,38-43,83-84`에는 실제로 같은 버스의 다른 비트와 부분 assign이 있다. `PortConn`은 표현식과 net 목록을 갖지만 `DesignRef::Net`은 비트를 저장하지 않는다(`crates/sililand-core/src/ir.rs:120-125,416-423`). `Sch`도 버스의 객체로 해석한다(`src/sta/overlay.rs:269-297`). 계획 128–130의 `NetId` 집합만 넘기면 뒤에서 복구할 수 없다.

**최소 수정** 합성 이름 전체가 실제 망인지 먼저 찾고, 그다음 선언된 버스의 비트·구간으로 해석한다. 잘못 분리하기 쉬운 `u_rf/regs[0][0]`은 실제 스칼라 망이다. `src/schematic/mod.rs:1027-1176,1385-1415`의 `BitKey`·상수 선택·연접 해석을 공통으로 쓴다. 독립 crate가 루트의 비공개 함수를 역참조할 수 없으므로 Wave 1 전에 이 순수 부분만 `sililand-core`로 옮기고 기존 호출과 테스트를 유지하는 방법을 권한다. 이때 L1과 L2는 같은 선행 커밋에서 분기한다.

`net_ids` 전체를 정렬·중복 제거해 식을 먼저 해석한 뒤 허용 범위와 교차한다. 먼저 잘라 내면 `{a[1], b}`의 `b`를 못 찾아 ‘전체 망’으로 되돌아간다. 원래 비트 키를 cut·부하 한도·assign·선택·경로 포함 여부·SPEF 조회까지 전달한다. `route.rs:84-103`은 한 `NetId`의 끝점을 합치므로 한 버스의 여러 비트를 함께 그릴 때는 핀별 범위를 유지하고, 선을 묶어 그리면 배지에 대상 비트를 적는다. `DesignRef`는 원래 ID를 유지한다.

### FL-05. 덱의 단자와 설계의 핀을 연결한 뒤 cut을 판정한다

계획 103–105는 X를 인스턴스에 매칭하는 규칙만 준다. 포함 셀의 실제 연결을 전부 포함 핀으로 간주하면 덱에서 잘린 단자, 다른 노드에 재연결된 핀, R/C가 없는 입력을 구별할 수 없다. `fixtures/synopsys/alu_syn.vg:54-65,77-83`에는 전원 핀·상수·미연결 CO·다중 부하가 같이 있다.

**최소 수정** 원문 그대로의 정확 일치 → X 제거 → `X_`/`X/` 제거 → 대소문자 무시 순으로 후보를 만든다. 각 단계에서 구분자를 해석한 뒤 escape를 푼다(`crates/sililand-core/src/name.rs:15-62`). 복수 후보는 subckt와 셀명이 일치하는 후보가 하나일 때만 채택한다. 끝내 동률이면 unmatched에 원문·행을 둔다. 유일한 이름의 셀명 불일치는 `cell_mismatch`로 남긴다.

`.SUBCKT`의 형식 핀 순서와 X 실제 노드를 대응한다. 정의가 외부에만 있으면 연결된 설계 망과 이름으로 확인되는 노드만 대응한다. Liberty 선언 순서를 외부 subckt 순서로 가정하지 않는다. 이름·위치 연결은 `src/schematic/cone.rs:403-432`처럼 읽고 유효 방향·PG·내부 supply를 반영한다. `--lib` 없는 BlackBox의 `InOut`을 확정 부하로 단정하지 않는다. 수치는 대응된 제외 입력 핀별로 한 번만 합산한다. `fixtures/synopsys/mini_stdcell.lib:30,171,251,291`에서 `op_a[0]`의 NAND A, XOR A, AOI A1 세 입력을 제외하면 합계는 **4.8 fF**다. 라이브러리 값이 없으면 `-`/`null`이다.

X와 V/I에만 나온 노드도 등록한다. `0`, 대소문자·느낌표를 반영한 계획 100의 전원명과 `.GLOBAL`을 수집한 뒤 비전원 R의 양 끝만 합친다. `:숫자`·`:핀`은 원래 이름 확인 후 별칭으로 쓴다. `u_alu/u_add/0:A`의 접두부는 셀이므로 핀 A의 망으로 해석한다. 모든 union이 끝난 뒤 R과 C를 집계한다. rail–신호 C는 신호에 한 번, 서로 다른 신호 사이 C는 각 쪽에 한 번, 같은 집합 내부 C는 외부 결합에서 제외한다. 전원끼리는 제외한다. V/I의 `has_source`도 최종 집합에 붙여 해당 포트 누락만 상쇄한다. 제외된 드라이버나 부하는 여전히 cut이다.

### FL-06. SPEF 비교 집합과 임계값을 수식으로 고정한다

계획 106, 167, 271만으로는 C가 전혀 없는 망의 `MissingCap`, 비교 기준 부재, 경계값과 저항 누락의 결과가 달라진다. `crates/sililand-spef/src/lib.rs:61-78,178-187,200-234`의 `lookup_index`는 버스명에 최악 비트, 개별 비트에 기본명도 돌려준다. 첫 조회가 버스 색인을 만들 수도 있다.

**최소 수정** 비교 대상은 포함 핀으로 확인한 망과 덱에서 설계에 대응한 망의 합집합으로 정한다. SPEF 구분자와 버스 괄호로 변환해 조회하고 반환된 실제 이름과 비트가 맞는지 확인한다. 기본명으로 다른 비트 값을 빌리지 않는다. `net_has_res(i)`로 `*RES` 부재와 명시적 0을 나눈다. `missing_res`는 확인된 SPEF 저항이 양수이고 덱 저항 합이 0일 때만 참이다.

권장 규칙은 `S = SPEF fF`, `D = deck fF`, `delta_ff = S - D`다. 기준이 없거나 `S < 0.5`이면 C 판정 행을 생략한다. 기준이 있고 C가 없거나 0이면 MissingCap, `abs(S-D) <= cap_tol × S`이면 Ok, 나머지는 부호에 따라 UnderExtracted 또는 OverExtracted다. 작은 C에서 저항 누락이 있으면 별도로 유지한다. 과소량 내림차순, 실제 비트명·행 오름차순으로 동률을 푼다. 관측한 양쪽 파일명과 첫 기여 행을 담고 소자 행이 없으면 대응한 X의 행임을 구별한다. `fixtures/synopsys/alu.spef:29-30,44-46,152,175`는 `op_a[0]` 26 fF, `alu_result[0]` typ 185 fF다. 후자는 15% 허용 시 157.25와 212.75 fF가 경계다.

### FL-07. compact 핀 생성과 로컬 ID 변환의 경계를 정한다

계획 118–121, 130이 가리키는 `src/schematic/mod.rs:216-280`은 아직 노드를 만들지 않는다. `310-359`에서 assign·포트·구동 상태를 합치고 `361-380`에서 좌우를 고른다. 허용 망을 먼저 지우면 `259-269`에서 제외된 `clk`가 `CLK=clk`라는 상수처럼 보인다. `Pin::bit_keys`는 키가 비면 `Pin.nets`에서 원래 번호를 복원한다(`69-75`). `BitGroups::each`에 그 번호를 넘기면 M개짜리 배열을 벗어나거나 틀린 그룹을 읽는다(`1241-1265`).

**최소 수정** 공통 추출 단위는 핀과 방향 후보로 한다. 원래 tie-off 판정을 끝낸 뒤 제외된 핀은 이름만 남긴다. 원본 `NetId`의 정렬된 목록과 역매핑으로 **모든** 핀·키·포트·assign을 일시적으로 로컬 번호로 바꾼다. `side_unknown_pins`, `signal_edges`, `order_pins`까지 로컬로 실행하고 `route`와 `emit_nodes` 전에 원본 번호를 복원한다. 그러면 기존 밀집 `order_pins`의 `i128` 누적·자기 기여 제거·안정 정렬(`848-898`)을 그대로 쓸 수 있다. 별도 sparse 방식이라면 해시 순회를 배치 순서로 쓰지 않는다. Full의 연결 순서와 `tests/schematic_layout.rs:719-740`의 10개 digest를 유지한다.

### FL-08. 경로 방문 순서, 실제 배치 열과 부하의 끝점을 따로 계산한다

계획 123–130에서 먼저 중복을 없애면 `fixtures/synopsys/alu_timing.rpt:35-53`의 마지막 `U3/Y → U_REG_0/D`가 사라진다. `lhs_nets.first()`는 다중 LHS의 두 번째 망을 놓치고 `result_out[0]`에는 엉뚱한 `[31:1]` 상수 assign을 끌어온다. `place_rows`는 열을 수직 중앙에 맞추므로 모든 주 경로가 같은 y에 놓이지 않는다(`src/schematic/mod.rs:830-844`).

**최소 수정**

1. `Sch::resolve`의 순서 있는 방문 목록은 끝까지 남긴다. 그림의 인스턴스·포트만 첫 방문 순으로 중복 제거한다. 중간 net 행이 없으면 연속 단계의 **해당 출력 핀과 입력 핀**에서 겹치는 비트를 구한다. 같은 셀의 입력→출력, 여러 셀이 공유하는 clock/reset을 이웃 간 연결로 오인하지 않는다. 포트는 `net_id` 또는 이름으로 연결하고 현재 계층의 경계 포트만 더한다(`src/sta/verify.rs:822-875,973-996`, `src/sta/overlay.rs:1220-1230`).
2. assign 양쪽의 모든 비트 범위에서 두 단계 사이를 잇는 사슬만 찾아 중복 없이 열에 넣는다. 제외된 신호를 반대편에서 되살리지 않는다. `src/schematic/mod.rs:978-984`의 assign 상자는 첫 구동 망을 참조하므로 ‘모든 DesignRef 유일’ 조건은 인스턴스·포트 상자에 한정한다. 실제 전선 조각은 같은 망 참조를 공유한다.
3. 주 경로의 상단 y를 고정하고 열 안에서 높이와 간격을 누적한다. 입력 전용 0열과 K개의 내부 열 뒤에 **실제 오른쪽 핀이 있는 마지막 열보다 한 열 더** 둔다. K+1에 출력과 왼쪽 수신 핀뿐인 부하는 같이 둘 수 있다. 오른쪽 연결이 하나라도 남으면 K+2를 확보한다. `src/schematic/route.rs:83,161-178,238`에서 왼쪽은 `col-1`, 오른쪽은 `col`, 채널 수는 `columns.len()-1`이다. 마지막 부하 자체가 항상 패닉을 만드는 것은 아니다.
4. 부하는 경로 밖 실제 수신 셀을 설계 순으로 세고 같은 셀이 두 망을 받으면 한 상자에 핀을 합친다. cap과 `+N more`는 해당 비트별로 센다. 단순 생략 카드는 핀 없는 `Stub`으로 만들고 `emit_nodes`의 assign 기본 분기와 구별한다. 피드백과 여러 망을 받는 부하는 일반 라우팅을 허용한다. `sch_marks`가 같은 셀의 상자를 합치는 점(`src/sta/overlay.rs:1125-1141`)과 복귀 화살표를 함께 검증한다.

### FL-09. 소규모 클러스터에서 연결이 전부 지워지는 조건을 없앤다

계획 136–140의 `(drv | rcv).count_ones() > C / 2`는 C가 2나 3이면 서로 다른 두 카드 사이의 **모든** 망을 버린다. `fixtures/synopsys/alu_syn.vg:37-80`의 상위 접두사 `u_dec`, `u_rf`, `u_alu`가 대표적이다. 상위 24개와 기타 그룹을 정하기 전에는 어떤 비트가 어느 카드를 뜻하는지도 확정할 수 없다.

**최소 수정** 첫 순회에서 그룹 수·크기·순차 셀 수와 공통 wrapper를 집계한다. 상위 23개+기타 1개 또는 24개 전부로 표시 대상을 고정하고 동률은 이름·ID순으로 푼다. 두 번째 순회에서 최종 번호로 `net_drv/net_rcv`를 채운다. 공급망·PG는 빼고, 전역망은 확인된 의미로만 뺀다. 동일 카드 쌍의 같은 망은 한 번, 자기 간선은 0번 센다. C≤24면 번호 0–23은 `u32`에 들어가며 32×32 카운터도 충분하다. 표시 대상 선정에 전체 그룹 정렬 대신 고정 크기 상위 집합을 쓴다. 카드 수가 작으므로 기존 `order_columns`의 순환 절단·열 배치(`src/schematic/mod.rs:557-677`)를 활용하고 간선 수를 표시한다.

`fan(50_001,0)`의 자식은 비어 있어도 `UserModule`이다(`src/schematic/mod.rs:1358-1364,1452-1484`, `crates/sililand-core/src/ir.rs:344-353`). `!kind.is_leaf()`만으로 개별 카드를 먼저 만들면 50,001개가 된다. 자식 인스턴스·assign이 없는 동질 반복을 먼저 묶어 기존 `summary_scene`에 위임한다. `mod.rs:1502-1515`는 기존 함수만 직접 호출하고 `tests/perf_f5a_tui.rs:247-255`는 저장 실패만 검사한다. 새 진입점에서 `cards.is_empty()`와 원래 장면의 일치까지 검사해야 한다.

### FL-10. 평탄화된 접두사에 들어간 뒤의 장면을 표현한다

계획 175–183에는 `Full/Path/Cone/SpiceDeck/Cluster`만 있다. 194의 `cell_count <= 500`인 접두사에는 cone의 seed도 방향도 없다. `Cluster`로 다시 그리면 같은 카드로 돌아간다. `ClusterCard.prefix=None`만으로는 셀 종류·기타 그룹의 구성원을 복원할 수도 없다.

**최소 수정** `Cluster`에 소유 설계(`gate`)와 ‘요약/선택 그룹의 subset’ 구별을 두거나 `ClusterSubset { gate }`을 추가한다. 가변 길이 경로와 그룹 키는 설계 쪽별로 보존하고, 사각형·선택 인덱스는 그린 장면에만 둔다. `Copy` enum에 문자열 스택을 넣지 않는다. 다음 전이를 계획에 추가한다.

| 동작 | 관측 결과 |
|---|---|
| 합성 카드 클릭 | `Scene::hit_test`는 실제 참조만 반환한다(`crates/sililand-scene/src/scene.rs:787-800`). 기존 단면 선택·ruler가 먼저 처리하고, 남은 클릭에서 보이는 카드의 bounds를 검사한다(`src/tui/input.rs:652-670`). 이전 객체·핀 선택을 지우고 Inspector에 그룹 통계와 최악 경로를 표시한다. |
| Enter | 실제 RTL UserModule은 기존 `drill_down`을 쓴다. Gate는 현재 top 고정이다(`src/tui/app/navigation.rs:608-634`). 평탄 그룹은 접두사 경계로 구성원을 구하고 더 나눌 수 있으면 다음 단계, 작은 그룹 또는 마지막 단계는 `layout_subset`으로 연다. 타입·기타 카드도 같은 구성원 규칙을 쓴다. 같은 접두사를 다시 쌓지 않는다. |
| subset 표시 | `is_summary=false`, 원래 `ModuleId`와 실제 멤버 ID, `[그룹명]` 제목·Inspector·해당 pane의 `e`용 `_cluster` stem을 쓴다. 자동 요약에서도 첫 drill부터 명시적 초점 상태를 둔다. |
| `u`/Backspace, Esc, `v`, reload | `u`는 그룹 스택부터 한 단계, Esc는 Full로 한 번에 돌아간다. `v`로 Gate가 왼쪽으로 옮겨도 소유 설계를 따른다. 성공한 reload는 그룹 키·선택과 도형을 지우고 Full에서 다시 계산한다. 반대편 Compare는 Full을 유지한다. |

계획 189, 239의 검색도 연결한다. `src/tui/search.rs:806-819`에서 물리 hit는 그대로 두고, 같은 레벨의 숨은 RTL hit는 Full로 돌아간 뒤 `center_pane_on`의 결과를 본다. 큰 모듈의 Full은 다시 요약이어서 실제 객체 bounds가 없다(`navigation.rs:501-516,576-605`). 이때는 해당 그룹을 열거나 검색 결과만 담은 작은 subset으로 이동한다. `selected_pin`과 검색한 객체를 보존한다.

### FL-11. export에서 보존할 객체와 실제로 그릴 장면을 명시한다

계획 152–163과 달리 `Subset`은 현재 `keep`과 `cone`만 갖는다(`src/export/scope.rs:19-62`). 경로 순서와 선택한 비트, SPICE 문맥을 이 집합에서 복원할 수 없다. `src/main.rs:963`은 분기 전에 전체 배치를 실행한다. CLI에는 TUI의 5만 제한이 걸려 있지 않아 큰 입력에서도 이 비용을 그대로 낸다.

**최소 수정** `chosen_path`와 정확한 선택, 덱 분석을 먼저 끝낸다. 빌린 scope를 유지한다면 `Subset<'a>`의 생성자까지 수명을 연결한다. 또는 compact 분기에 scope를 직접 전달하고 crop에만 `keep`을 만든다. 경로를 두 번 해석하지 않는다. `main.rs`에서 부르는 함수는 `pub`, 라이브러리 내부용 `resolve_exact`는 `pub(crate)`로 둔다.

| 경우 | 계약 |
|---|---|
| all / `--keep-coords` | all은 기존 전체 배치다. 명시적 비전체 scope+keep만 원본 배치 후 `Subset::filter`를 호출한다. Path는 종전 crop, Spice는 대응 셀·망과 켜진 문맥의 실제 참조만 유지한다. crop에서 새 stub을 만들지 않는다. `--keep-coords --no-side-loads`는 Path에서 종전 crop과 같고 Spice에서는 이웃을 뺀다. |
| compact selection / cone | 인스턴스·포트는 단독으로도 그리고, 망은 드라이버·실제 포트·assign과 설계 순으로 제한한 수신 셀을 포함한다. `--select bus[bit]`는 원래 선택명을 함께 넘긴다. cone은 양방향 결과와 seed를 합친다. 망의 끝이 하나면 원래 라우터는 선을 만들지 않는다(`src/schematic/route.rs:101-104`). 실제 핀에 망 이름이나 짧은 선을 남겨 선택을 식별한다. |
| compact spice | `deck_instances/deck_nets`와 cut 망을 항상 둔다. 기본 context에서 제외 드라이버와 부하를 더하고 끄면 제외 셀과 황색 장식을 함께 뺀다. 단일 끝점이 된 cut에도 포함 핀 근처에 빨간 `[CUT]`가 남아야 한다. 원격 망의 부하까지 따라가지 않는다. |
| 비어 있음 / 한도 초과 | 빈 keep 또는 대응 0개에 요약·장식만으로 성공하지 않는다. 부분집합의 인스턴스·포트·assign·stub을 센다. 한도 초과는 TUI에서 요약과 이유를 보여 주고 CLI에서는 범위를 줄이라는 한 줄 오류로 끝낸다. 파일은 만들지 않는다. |

`src/main.rs:984-1035`의 공통 overlay 순서를 보존하고 SPICE 장식까지 그린 뒤 `Subset::finish`로 배너·배지의 bounds를 합친다(`src/export/scope.rs:99-121`, `src/export/svg.rs:1060-1068`). `--spice` 단독과 TUI `e`도 배지를 잘라 내지 않게 기존 bounds 안에 놓는다. `-o` 비교는 `src/main.rs:768-776`의 입력 목록에 덱을 넣어 직접·정규 경로를 검사한다. `.gz` 유효 확장자와 layout·P&R·DEF·단면 거절을 `889`의 첫 생성보다 앞에 둔다. 잘못된 옵션과 파싱 실패 모두 새 파일 0개, 기존 바이트 동일이 기준이다.

### FL-12. query에서 경로 없는 성공과 잘못된 옵션을 분리한다

계획 166–167은 `--path`만 주고 `--timing`을 빠뜨린 경우를 막지 못한다. `src/main.rs:1803-1810`의 `chosen_path(Some(n), None)`은 0을 반환한다. `--limit`의 충돌 목록도 지금은 기존 세 모드뿐이다(`192-225`).

**최소 수정**

- `mode`에 `spice_cut`을 넣고 `limit`의 충돌에도 추가한다. `spef/timing/path/cap_tol`은 각각 `spice_cut`을 요구하고 `cone/search/stats/info`와 충돌하게 한다. `path`는 `timing`도 요구한다. 명시된 `cap_tol`만 유한·0 이상으로 검사하고 기본 0.15는 이 모드 안에서 적용한다. `parse_tol`의 ns 문구(`305-310`)를 비율에 쓰지 않는다. clap과 `reject`로 동일 조건을 중복 검사하지 않는다.
- 기존 `args.load.paths.iter().any(|p| is_layout(p))`와 cone 전용 필터 검사 뒤 같은 `LoadConfig`로 읽는다(`1847-1882`). timing 미지정이면 coverage는 `null`, 지정하고 경로 번호가 없으면 최소 slack, 지정한 번호는 **파일 순서 1부터**다. 0·범위 밖·timing 누락·파싱·I/O·혼합 layout은 2, 정상 분석은 미매칭 X가 있어도 0이다. 기존 `--cone/--info`의 `NotFound`만 1이다.
- `on_timing_path`와 coverage의 기준을 정한다. 권장값은 선택한 경로에서 해석된 서로 다른 셀 중 덱에 포함된 수/전체 수와 해당 비트 망의 포함 여부다. 재방문 FF는 한 번 세고 net 행이 없어도 FL-08 결과를 쓴다. 제외 포트만으로 생긴 cut의 이유를 JSON에서도 알 수 있게 `excluded_ports`를 넣는다. `src/query.rs:55-84,614`의 직렬화용 자료형과 text 분기를 모두 추가한다. 덱 순서·동률 키로 중첩 배열까지 고정하고 한 번에 stdout에 쓴다.
- `resolve_exact`는 실패 시 원인만 돌려준다. export는 `anyhow!("--select {name}: {why}")`로 한 번 감싸며 `Context`를 붙이지 않는다. `src/query.rs:236-237,368-375,411-439`는 엄격한 경로 재검증과 `r == target`을 유지하고 원래 `--cone`/`--info` 요청명으로 `NotFound`를 만든다. `tests/export_fit_scope_png.rs:729,734,737-740`은 포함 여부만 검사하므로 ‘한 줄, Caused by: 없음’도 따로 확인한다.

### FL-13. SPICE와 클러스터 통계를 현재 설계에 다시 연결한다

계획 135, 183, 190, 196–198의 `App.spice.cut_report` 하나는 Compare의 두 설계에 공용으로 사용할 수 없다. `DesignRef`에는 설계 식별자가 없고 `is_gate_pane`은 `v`에 따라 달라진다(`src/tui/app/overlays.rs:414-441`). 같은 숫자 ID가 다른 셀을 가리킬 수 있다. `set_spef`와 `merge_timing`은 현재 overlay만 갱신하고 summary는 이를 건너뛴다(`overlays.rs:66-70,213-216`, `src/tui/sta_state.rs:219-241`).

**최소 수정** 덱 하나에 대해 대상 설계와 top을 확정한다. Compare에서는 매칭된 설계별로 따로 분석하거나 한쪽에만 결합하고 반대편을 Full로 둔다. 권장은 양쪽에서 독립 해석 후 매칭이 있는 pane만 집중하는 방식이다. RTL 하위 계층에서 top ID를 재사용하지 않는다. 하위 경로로 투영하지 않는 범위라면 덱 집중을 실행할 때 해당 설계 top으로 이동한다. `show_cut`은 레이어 표시, `show_context`는 배치 대상이다. context 토글을 Full에서 실행하면 해당 상태로 덱 뷰를 열어 효과를 보인다.

`apply_startup`, `apply_options`, `apply_sidecar` 모두 같은 결합 경로를 쓴다(`src/tui/app/mod.rs:441-491,724-743`, `src/tui/sidecar.rs:208-217`). SPEF 교체 시 델타를 갱신하고 STA/SPEF 도착 시 summary의 카드도 다시 계산한다. STA는 보고서 원본 순서와 TUI rank를 구분해 최악 slack을 선택한다. 실제 계층 경로도 `cluster_summary_scene`에 전달해 같은 모듈의 두 인스턴스를 구별한다. SPEF는 `cuts`로 구분한 세그먼트 단위로 매칭하고 `net_has_res`가 있는 적합한 첫 값을 쓴다(`src/tui/inspector.rs:699-715,725-745`). 일치하지 않는 그룹은 빈 값으로 둔다.

`reload_with_sim_meta` 성공 시 기존 그래프·선택을 버리는 구간(`src/tui/app/mod.rs:858-962`)에서 옛 분석 ID도 폐기한다. 저장된 덱과 Path를 새 설계에 다시 해석한 뒤 최초 relayout을 한다. 실패한 reload는 기존 화면을 유지한다. `--watch`는 RTL만 다시 읽는다. 계획 220의 초기 spinner 바이트 추가는 삭제한다. `src/main.rs:1354-1362,1511-1523,1998-2035`는 초기 설계만 세며 `src/tui/sidecar.rs:126-145`는 별도 worker에서 파일별로 읽는다. 새 덱은 `Loading n/total`의 작업 한 건이다.

### FL-14. 초점 전환을 실제 pane과 기존 cone의 생명주기에 맞춘다

계획 177, 185–192, 201의 전역 상태만 검사하면 Split의 물리 카메라와 반대쪽 Compare까지 바뀐다. `reset_history`와 `snap_displays`는 양쪽에 작용하며 `history.size`를 잃으면 다음 중심 계산이 틀린다(`src/tui/app/navigation.rs:331-355,367-397`, `src/tui/app/pane.rs:86-89,110-121,157-165`).

**최소 수정**

- `rebuild_schematic`에서 좌우 모두 `schematic_shown(right)`을 먼저 확인한다. 현재 `navigation.rs:502-505`는 왼쪽을 항상 처리한다. `Needs::Paths`만으로는 RTL 없는 layout의 timing도 통과한다(`src/tui/palette.rs:93-116`, `tests/cli_validation.rs:710`). 표시할 schematic이 있을 때만 집중한다. 두 pane의 성공 여부를 따로 계산하고 한쪽 미매칭으로 다른 쪽까지 Full로 돌리지 않는다.
- `put_schematic` **전에** 해당 pane의 `is_summary`와 메타를 설정한다. `navigation.rs:507`은 생성 분기이고 `:677`, `overlays.rs:214,344`가 세 사용처다. `navigation.rs:718-723`은 제거한다. `overlays.rs:525`에서 크기만 빼고 seed·방향 검사는 둔다. 작은 수동 요약에서도 `e`가 ‘5만 초과’라고 잘못 말하지 않게 한다.
- `{`, `}`, `p`의 Enter를 `select_timing_path`에 모은다(`src/tui/modals.rs:236-242`, `sta_state.rs:418-448`). 바뀐 schematic의 undo/redo/panning만 초기화하고 `fit_pane`과 `snap_display`를 호출한다. STA·CTS 변경의 `bump_overlay` 및 `requery`는 유지한다. Split Layout의 카메라·이력·진행 중인 glide를 그대로 둔다. `set_sta`/`merge_timing`도 0개·매칭 실패 시 명시적으로 Full을 다시 그린다.
- `select_ref`에서는 고정된 쪽의 재탐색만 건너뛴다. 선택·핀 해제·반대쪽 일대다 강조·waveform 동기화를 유지한다(`navigation.rs:6-28`, `overlays.rs:373-386`, `src/tui/input.rs:800-837`). `refresh_cones`, B/F, PG 변경, Layers에서 cone 끄기(`overlays.rs:544-625`, `navigation.rs:523-535`, `input.rs:727-730`)도 같은 전이를 쓴다. 옵션 변경은 저장한 seed로, B/F는 현재 선택으로 다시 계산한다. 꺼지면 Full로 복귀한다. `ConeResult`와 초점에 seed·dir을 이중 보관하지 않아도 된다.
- `open_level`의 레벨 변경과 `center_opposite`의 top 복귀는 relayout 전에 초기화한다. `v`는 소유 설계 쪽에 유지한다. Esc는 모달·편집·ruler 처리 뒤 한 번에 Full, 이미 Full이면 기존 선택 해제다(`input.rs:153-196,311-312`). `e`는 실제 집중한 쪽에만 `_path{rank+1}`, `_cone`, `_spice`, `_cluster`를 붙인 뒤 기존 `.rtl.svg`·`.gate.svg`와 고유 파일명 처리를 유지한다(`navigation.rs:695-710`, `app/mod.rs:967-1009`).

## 보완 권고

### RL-01. 성능 목표에 입력과 측정 구간을 붙인다

계획 4, 42, 119, 138–139, 235, 272의 0.5/1/50/100 ms는 서로 다른 작업이다. `Sch::new` 자체는 가볍지만 처음 이름을 찾을 때 모듈 전체를 색인한다(`src/sta/overlay.rs:1153-1200,1384-1409`). 현재 scope 생성과 timing overlay도 각각 새 `Sch`를 만든다(`src/export/scope.rs:40-44`, `src/sta/overlay.rs:405`). `Graph::new`도 모든 연결을 읽는다(`src/schematic/cone.rs:365-444`). 로컬 핀 표로 줄이는 것은 최대 망 번호가 백만일 때 약 32 MB인 `order_pins` 배열이다. 전체 할당량이 그만큼에 그치지는 않는다.

**권고** 5만 초과의 10셀 경로와 100만 셀 요약을 나눠 release에서 첫 실행과 재사용 실행을 기록한다. 파싱을 제외하되 이름 해석·부하 탐색·배치·overlay 포함 여부를 표시한다. 일반 테스트에서는 전체 배치 호출 0회, 실제 노드 수와 동일 결과를 확인한다. 클러스터 비용은 셀·핀·망·STA 방문 행·실제 읽은 SPEF 행의 합으로 쓴다. 두 bitmask 배열은 망당 8 B다. 일치가 없는 그룹에서는 SPEF 끝까지 간다. `fixtures/synopsys/alu.spef:36-51`에도 인스턴스 접두사가 없는 신호명이 많다. 측정 전 고정 시간 초과를 일반 CI 실패로 만들지 않는다.

### RL-02. Liberty 버스의 방향과 역할을 같은 기준으로 읽는다

`CellMeta::find_pin`은 정확 일치를 유지한다(`crates/sililand-core/src/ir.rs:241-246`, `tests/liberty_parser.rs:269-276`). 실패했을 때만 `bus_pins`에서 숫자 인덱스 `[]`/`<>`를 찾는다. 비어 있으면 기존 우선순위를 따른다. 방향은 모든 멤버가 일치할 때만 Liberty로 채택하고 역할은 멤버별 OR로 합친다. 혼합 방향 버스에서 추론이 단방향으로 덮지 않게 `inferred_pin_hints`의 제외 기준까지 맞춘다. `is_pg_pin`과 `effective_pin_roles`의 PG 판단을 일치시킨다. PG와 신호가 섞인 버스에서는 전체 핀이 사라지지 않게 비트 단위 확인이 가능한지 검증한다.

`ir.rs:462-541,573-590,623-638`, `src/tui/mod.rs:183-217,266-276`을 함께 본다. Verilog는 `crates/sililand-netlist/src/verilog.rs:1349-1359,1382-1399`에서 라이브러리의 비트 핀과 별도로 `D`를 InOut으로 추가할 수 있다. Yosys는 `apply_cell_library`를 거친다. 두 입력의 유효 방향을 비교하고 `tests/pin_infer_cone.rs:43-53,1183-1186,1210-1230`의 `BANK2_X1.D`를 Input/Liberty, 출처 집계를 `(1,1)`로 바꾼다. `SCANBUS_X1.T/U`, 기존 `D[0]`, 추론 유무에 따른 원본 모듈 동일성도 남긴다. 비트별 용량이 다른 경우 합계 전체를 한 비트에 더하지 않는다.

### RL-03. SPICE 장식을 한 곳에서 그리고 Inspector의 행 계산을 유지한다

`LayerId(24)`는 비어 있다. `crates/sililand-scene/src/scene.rs:135-187,667-699`의 overlay 범위를 `20..=24`로 늘리고 z=940을 쓴다. `LayerId`는 숫자 래퍼다. P&R 10–18, 물리 100 이상과 겹치지 않는다. `src/vcd/overlay.rs:162-171`의 920과 `src/sta/overlay.rs:426`의 950 사이이며 슬롯 순서와 z 순서는 별개다.

- `src/tui/analysis.rs:528-555`에서 7→8 슬롯으로 늘려 끝에 추가한다. `src/tui/app/overlays.rs:193-228,339-368`의 실제 분기는 `draw_slot`이다. `rebuild_schematic`에서 중복해 그리지 않는다. 덱이 없으면 빈 레이어도 만들지 않는다. `src/tui/input.rs:711-772`에서 해당 레이어 토글과 바탕 Blocks/Ports/Wires/Buses 가시성 변경 시 다시 그린다. 숫자 범위를 넘는 레이어는 Layers 목록으로 접근한다.
- `design_ref: None`인 장식은 하부 선택을 가로채지 않는다. 바탕 도형만 읽는다(`src/phys/spef.rs:42-86`, `src/power/overlay.rs:283-288,325-350`, `src/sta/cts_overlay.rs:126-141`). `src/render/box_tui.rs:288,306`, `pixel.rs:111`, `labels.rs:369`, `raster.rs:208-213,300`, `gfx.rs:326-368`, `src/export/svg.rs:89-115,142-148`, `png.rs:57`은 기존 분류·가시성·장면 세대를 쓴다. 별도 렌더러 분기는 필요 없다. `touch`와 전체/단일 재그리기 일치(`tests/perf_f5a_tui.rs:122-152`), 덱 없는 기존 마지막 두 레이어(`tests/tui_bc_analysis.rs:241-255`)를 확인한다.
- `src/tui/inspector.rs:187-201,215-258`에서 `focus_lines`를 cone 앞에 넣은 **뒤** `at=lines.len()`을 구한다. `spice_lines`는 analysis 뒤, 전체를 `wrap_marked`에 한 번 넘긴다. `overlay_gen`은 같은 객체의 스크롤을 유지한다. 합성 카드 A→B는 둘 다 `selected=None`이므로 클릭 때만 새 카드의 스크롤을 처음으로 돌리고 이전 preview를 지운다. `Enter`는 보이는 첫 stage를 계속 가리켜야 한다(`:270-295`, `tests/trust_p0_tui.rs:519-584`). 출처는 basename과 실제 행, 값 부재는 `-`로 표시한다.

### RL-04. HELP의 11개 테스트와 팔레트의 실제 정렬 기준을 구별한다

`src/tui/modals.rs:42-100,340-367`에서 0부터 세면 g=30, 새 i=31, m=32, B/F=33, P=34다. Lab의 M은 z/Z 뒤에 삽입된다. 80×24에서 본문은 22행이므로 End 시작은 일반 `55-22=33`, Lab `56-22=34`다. 새 설명은 본문 폭 64에서 키 칸 19를 빼고도 들어간다. 계획의 ‘6개 테스트’는 **6개 파일의 7개 테스트**다.

| HELP 검증 지점(`tests/` 아래) | 필요한 조치 |
|---|---|
| `tui_lab.rs:614-649,652-659` 두 건 | Lab 높이 57→58, 차이 54→55. 일반 높이 56→57, 차이 53→54. M과 앞뒤 행 검증 유지 |
| `tui_labels.rs:128-161`, `tui_drc.rs:474-502` | 높이 56→57, labels 차이 53→54, DRC 버퍼 반복 범위 `0..57` |
| `tui_sta.rs:602-619`, `tui_spef_rc.rs:506-534`, `synopsys_tui.rs:471-497` | 높이 56→57, 기존 키 상대 순서와 End 유지 |
| `tui_smooth_camera.rs:57,378-390`, `tui_cone_compare.rs:364-392` | 50행의 본문 48행 안에 D·저장 행, m/B/F/P 모두 남는다. 후자의 24행 End도 수정 없이 유지 |
| `tui_integration.rs:654-690`, `pnr_integration.rs:450-474` | 첫 쪽과 마지막 검색 행, 앞쪽 P&R 키 검증 유지 |

`src/tui/palette.rs:177-227,292-342`는 실행 가능 여부를 먼저, 점수·대소문자·등록 순서를 다음으로 쓴다. `ClockStep` 뒤에도 Lab/Export/Quit이 있으나 Lesson 5에서는 사용 불가능한 마지막 항목이 ClockStep이다. 새 7개는 Fanin 뒤, ClockStep 앞에 두고 **제목과 키워드** 모두 `cone`으로 시작하지 않게 한다. 새 제목 길이는 순서대로 27/31/27/30/30/24/27이다. 배지는 11자 이내(`modals.rs:291-297`)로 둔다. `tests/tui_bc_analysis.rs:427-478`의 49→56, `tests/a3_palette_lab.rs:295-318`의 60회와 `tests/pin_infer_cone_tui.rs:170-183`의 최상위 Fanin을 유지한다.

`src/tui/view.rs:412-436,497-572,974-988`에서는 `name_at`을 보존해 다음 위치에만 배지를 넣는다. `fit_top`이 이름과 cone 상세만 줄이므로 좁은 화면에서 초점의 긴 표시는 canvas 제목으로 보낸다. Full의 기존 제목·배지와 footer는 유지한다. `tests/pin_infer_cone_tui.rs:365-397`, `tests/trust_p0_tui.rs:226-243`, `tests/l3_lab_e2e.rs:191-197,466`에서 Lab 3·10의 한 줄과 HUD 9행 이상을 검사한다.

### RL-05. README와 실행 예제를 실제 CLI에 맞춘다

`README.md:5,10-16,128-192,276-333,372-385`에서 PNG·fit·scope·query·핀 추론·LEF·검색·`p`·`i`·덱 연결을 동기화한다. 192의 RTL schematic export에서 `--lef`를 거절한다는 문구는 `src/main.rs:791-799,947-951` 및 `tests/cli_validation.rs:1074-1190`과 어긋난다. `--mode pnr`에서만 그 조합을 거절한다. 경로 번호 예제에는 CLI 파일 순서와 TUI 최악순을 같이 적는다. `--watch`에서 보조 파일을 바꿨을 때는 다시 연다.

현재는 HELP 54/55, 명령 50, 하위 crate 9개다. 통합 후 55/56, 57, 10개로 맞춘다. `tests/doc_assets.rs:55-85`는 이미지와 링크만 확인한다. `docs/assets/` 링크 10개를 유지하고 플래그·개수는 별도로 대조한다. 덱 예제에 `--lib fixtures/synopsys/mini_stdcell.lib`를 넣어 누락 부하 용량까지 재현할 수 있게 한다.

### RL-06. 지시문을 검증 가능한 결과로 줄인다

계획 4, 12, 29, 47, 119, 127, 139, 198, 235에는 구현 전부터 ‘zero break’, ‘zero global wire cross-clutter’, ‘스크롤 보존’, 고정 시간 달성을 단정하는 표현이 있다. ‘부하 3개와 생략 수가 표시되고 귀환선이 원래 FF로 연결된다’, ‘양쪽 경로 변경 후에도 Layout의 카메라와 undo가 같다’처럼 작업자가 확인할 결과로 바꾼다. 계획 248–253의 범위 제외는 한곳에 유지한다. 외부 파일 해석·시뮬레이터 실행·다중 모듈 동시 전개·SPEF 전체 캐시는 추가하지 않는다. 파서 이름도 지원하는 지시문과 소자 목록으로 한정한다.

## 소유권·컴파일 충돌 점검표

| 범위 | HEAD에서 확인한 소비 지점과 판정 |
|---|---|
| Wave 1, L1 ∥ L2 | 계획 72–74의 기존 파일 교집합은 없다. L1의 `is_effective_pg_pin`과 `effective_pin_dir`은 이미 존재한다. L1이 L2의 새 `bus_pins`를 직접 호출하거나 루트 비공개 `bit_keys`를 import하면 단독 빌드는 불가능하다. FL-04의 공통 코드만 먼저 반영한 뒤 각자 빌드한다. L2는 SPICE 타입을 받지 않고 선택 ID와 범위만 받는다. |
| LayerId / NodeKind | `LayerId`의 기존 숫자 리터럴 변경 0개, 24 신규 1개. RL-03의 분류와 TUI 슬롯은 순차 인계한다. `NodeKind`는 `src/schematic/mod.rs:80,105-118,137,356-385,666-672,921,951-986`에 국한된다. 와일드카드가 있어도 Stub은 별도 출력한다. `place_rows/order_pins/route`는 핀 없는 상자를 허용한다. |
| Graph / STA | `src/schematic/cone.rs:494-507,1099`와 `src/tui/app/overlays.rs:533-538`이 `Graph::cone`의 정의·두 호출이다. 테스트는 기본 옵션을 명시하고 `Self::cone` 문서 링크도 고친다. 공개 `compute_cone`는 유지한다. STA는 FL-02대로 L2가 완료한다. |
| Wave 2, L3 ∥ L4 | 원안은 파일 교집합이 없어도 FL-01 때문에 L4 단독 빌드가 깨진다. 선행 커밋 뒤 L3가 `main.rs`를 단독 소유한다. L4는 L3의 새 `Scope::Spice`를 호출하지 않고 L1의 overlay와 L2의 layout을 직접 사용한다. |
| Scope / Query | `src/export/scope.rs:21-61`의 match와 `src/main.rs:658,966-983`의 기본 분기를 함께 바꾼다. 다른 crate의 동명 Scope는 별개다. `tests/export_fit_scope_png.rs:413,443,481`의 생성은 유지한다. `src/query.rs:22-32,61-65,79-84,614`의 Query·Answer·text 분기를 모두 갱신한다. |
| ViewerOptions / App | 선언은 `src/tui/mod.rs:117`이다. 계획 196의 104행을 고친다. 명시적 생성 39개 모두 `..ViewerOptions::default()`를 쓴다(`src/lab.rs` 7, `src/main.rs` 3, `src/tui/app/tests.rs` 5, `tests/` 24). 전체 구조 분해는 `app/mod.rs:442-449` 한 곳이다. `blank:498`, `apply_options:724`도 갱신한다. 외부 소비자가 전 필드를 나열한 리터럴은 새 필드를 넣어야 한다. |
| SidecarPlan / Sidecar | `main.rs:1372`, `src/tui/sidecar.rs:293`은 전체 생성, `:307,320,365`는 Default 보충이다. `:63-73`의 Self 분해와 8→9 배열, `:43-51,208-217`의 enum과 match, `:289-315` 순서 테스트를 함께 바꾼다. `--spef` 뒤에 `--spice`를 놓으면 기존 상대 순서를 지킨다. |
| PaneState / CommandId | `src/tui/app/pane.rs:93-104`의 Self 생성과 FL-01의 가시성을 처리한다. `palette.rs:15-70,93-140,177-228,248-285`의 ID·Needs·met/reason·배열·badge와 `input.rs:319`의 전체 match가 L4 소유다. `benches/`에는 이 변경을 요구하는 리터럴이나 match가 없다. |
| Wave 3, L5 | `main.rs:70-111,339-375,1244,1493`의 필드·거절에 더해 `:1473-1484`의 LayoutArgs 전체 분해를 갱신한다. ViewArgs 분해 `:1255-1262`는 `..`가 있다. `sidecar_plan` 인자를 늘리면 `:1263,1302,1522,1990`도 함께 바꾼다. `:1933-1934`의 clap 검증은 바이너리 내부에 둔다. |

### 패키지와 소비자

- `Cargo.toml:1-23,54-64,72-81,112-113`의 `crates/*`, 버전 상속, workspace lint와 기존 의존성을 쓴다. 루트 workspace 의존성은 버전이 들어간 한 줄, 루트 dependencies는 `workspace = true` 한 줄이다. `scripts/sync-version.mjs:43-79,100-107`은 새 manifest를 발견하고 이미 존재하는 inline 버전을 맞춘다. 누락한 의존성 행을 작성해 주지는 않는다.
- HEAD는 로컬 10 + 외부 352 = 362개다. 통합 후 로컬 11 + 외부 352 = 363개를 기대한다. 계획 91의 lock 갱신은 구현 단계에서 새 로컬 패키지와 루트 의존선만 바뀌었는지 확인한다. 튜플 개수가 같아도 원소가 바뀔 수 있으므로 기준 집합과 양방향 차이를 비교한다.
- `.github/workflows/ci.yml:44-58`, `release.yml:45-50,132-140,228-236`은 workspace 검사와 루트 바이너리 빌드를 쓴다. 하위 crate 열거 수정은 없다. 배포용 musl은 `--features mimalloc`을 쓴다. 루트 `cargo package --locked --offline --list`는 파일 목록 검사다. 새 crate의 소스 목록은 통합 후 `-p sililand-spice`로 별도 확인한다. 목록만으로 레지스트리 배포 여부를 판단하지 않는다.
- `../silista/Cargo.toml:8-13`, `../silista/src/check.rs:9-14`는 core/liberty/netlist/spef/timing만 참조한다. 새 필수 필드나 직접 SPICE 의존성이 없다. 경로 의존성은 옆의 `sililand`를 고정해 가리킨다. 통합 worktree 이름이 다르면 그 checkout의 다섯 manifest와 metadata 결과가 같은지 확인한 후 13개 테스트와 clippy를 실행한다.

## 현실적 LOC·분할 재추정

기준은 rustfmt 이후 테스트를 제외한 Rust **추가 행**이다. 교체한 줄의 새 쪽, 주석과 빈 줄을 포함한다. 코어 N과 3N 중단선은 계획 6–11을 그대로 둔다. 아래 구간은 실제 구현 전 추정치다.

| 트랙 | N | 계획 예상 | 재추정 | 점검 / 중단 | 검토 가능한 분할 |
|---|---:|---:|---:|---:|---|
| L1 | 820 | 980–1,320 | 1,350–1,760 | 1,640 / 2,460 | 파서·위치 → 단자·RC·cut·델타 → 어댑터·overlay |
| L2 | 740 | 900–1,200 | 1,280–1,700 | 1,500 / 2,220 | 비트 공통화·버스·cone 정리 → compact·STA → cluster |
| L3 | 420 | 520–720 | 740–1,010 | 900 / 1,260 | scope·출력 보호 → query 인자·직렬화 |
| L4 | 620 | 760–1,020 | 1,230–1,690 | 1,300 / 1,860 | sidecar 선행 → 초점·카메라 → 카드·검색 → Inspector·키·팔레트 |
| L5 | 120 | 140–220 | 55–105 | 300 / 360 | CLI 전달 한 번. README·E2E는 수치에서 제외 |
| 합계 | 2,720 | 3,300–4,480 | **4,655–6,265** | 트랙별 적용 | 선행 커밋은 원래 트랙에서 한 번만 센다. |

산정 근거는 `docs/PHASE_J_TRUST_P0_PLAN.md:5-9`, `docs/PHASE_K_USABILITY_PLAN.md:5-11`의 N과 해당 구현 커밋의 `git diff -U0`이다. `src/`·`crates/`의 Rust 파일에서 `tests.rs`와 파일 끝의 `mod tests {` 구간을 제외해 집계했다.

| 단계 | 구현 커밋과 추가 행 | 합계 / 코어 |
|---|---|---|
| J | T1 `23cbeb6` 1,030 · T3 `07cafec` 475 · T2A `ec4e6d7` 2,153 · T2B `c608e25` 997 | 4,655 / 3,150 ≈ 1.48배 |
| K | K1A `f10c571` + `3d3fa61` 1,210 · K2 `40476cc` + `710b031` 728 · K1B `8c904fb` 301 · K3 `e659493` + `f3d10d2` 867 · K4 `326a53c` 934 | 4,040 / 3,160 ≈ 1.28배 |

K4 하나만 934행으로 N의 2.22배였다. L3는 기존 출력기를 재사용하되 비교 결과의 중첩 배열과 CLI 행렬이 추가된다. L4는 J의 T2B 규모에 카드·Compare·카메라 전환이 더해진다. L1·L2·L4를 먼저 분할하고, 점검선을 넘으면 별도 sparse 경로, 반복 색인, 중복 상태부터 덜어낸다. 중단선을 넘으면 해당 트랙에서 재검토한다. 입력 보호·검증·기존 테스트는 남기고 L5의 여유분은 빌리지 않는다.

## 가드·한도·상태별 판정

`anti-defensive-build` §7에 따라 계획 §2–§3에서 실제로 조건을 만나는 사람과 결과를 대조했다. §3의 입력 보호, 자격·권한 경계, 소유자가 지정한 검증과 기존 테스트는 유지한다.

| 대상 | 보통의 사용 상황 | 남기거나 덜어낼 동작과 화면 결과 |
|---|---|---|
| 제목·주석·연속행·범위·위치 | 발췌 덱이나 하위 셀이 있는 덱을 연다 | 유지. 첫 소자와 원래 행이 남고 내부 X는 포함 셀에서 빠진다. 위치만 다른 덱은 같은 값이다. |
| 외부 참조·gzip·수치 | 모델이 없는 환경에서 압축 덱을 연다 | 외부 열기 금지와 EOF 오류 전파 유지. 참조는 목록에 보인다. 계산하지 못한 값을 0으로 넣지 않는다. |
| 전원·별칭·X 동률·불일치 | 전원과 RC tap, 대소문자가 섞인 셀을 비교한다 | 유지. 전원 단락과 중복 합산을 피하고 다른 셀명·미매칭을 원문으로 보여 준다. |
| 비트·Liberty·누락 cap·SPEF 상태 | 버스의 한 비트나 일부 추출만 비교한다 | 유지. 정확한 핀·유효 방향과 미포함 용량을 표시한다. 0.5 fF는 기본 임계값 하나로 두고 새 옵션을 만들지 않는다. |
| `--cap-tol`, `missing_res`, 네 가지 C 판정 | 같은 덱을 다른 허용 오차로 비교한다 | 유지. 비교 가능한 값에만 판정을 붙인다. 별도 ‘판정 대기’ 상태를 추가하지 않는다. |
| 좌표·중복 FF·로컬 표·희소 분기 | 큰 설계에서 짧은 피드백 경로를 연다 | 열·한 상자·로컬 표는 유지한다. 로컬 ID를 쓰면 `nodes.len()*8` 분기를 덜어내도 같은 순서다. |
| 한 단계·망당 3개·`+N more`·`--no-side-loads` | 큰 fanout에서 경로만 보거나 부하를 확인한다 | 표시 한도와 실제 생략 수 유지. 배치가 생략해도 분석 합계와 query 목록은 줄이지 않는다. |
| `MAX_SCHEMATIC_NODES`·빈 결과·`exceeded_limit` | 5만 초과 모듈에서 작은 부분만 연다 | 실제 부분집합에만 한도를 적용한다. 초과 때 장면과 별도 bool을 서로 다르게 유지하지 않는다. TUI는 요약, CLI는 파일 생성 전 실패다. |
| 자동·수동 요약·동질 fallback | 1만 셀의 뒤엉킨 회로나 5만 초과 모듈을 본다 | 유지. 유효 그룹 2개 미만이면 작은 모듈은 현재 그림, 큰 모듈은 기존 요약을 유지한다. |
| wrapper 80%·상위 24·32비트·전역망·500셀 | 한 접두사 아래에 그룹이 몰리거나 큰 카드에 들어간다 | 단일 공통 wrapper를 건너뛰고, 80% 규칙을 쓰면 나머지 접두사도 보존한다. 기타를 포함한 카드 예산과 내부 bitmask만 둔다. 절반 초과 일괄 삭제와 500셀 진입 거절은 제거한다. |
| STA·SPEF 배지와 조기 종료 | 일부 그룹에만 보조 데이터가 있다 | 일치 그룹의 최악값만 표시한다. 모두 찾으면 끝내고 누락 카드를 위해 별도 캐시를 만들지 않는다. |
| `--scope spice`, `--spice`, `--keep-coords`, `--select`, `--path` | 원본 좌표나 분석 입력을 조합한다 | 유지. 덱 없는 spice, all+keep, path/spice 밖의 부하 옵션, 잘못된 선택·경로를 입력 경계에서 한 번 설명한다. |
| 출력 충돌·물리·P&R·DEF·단면 거절 | 원본을 출력으로 지목하거나 호환되지 않는 뷰를 고른다 | 유지. 덱까지 보호하고 오류 시 파일을 그대로 둔다. 기존 고유 이름 저장도 유지한다. |
| `--spice-cut`·모드·부속 옵션 | query 모드를 섞거나 timing 없이 번호를 준다 | 유지. 잘못된 호출은 stderr와 2, 정상 비교는 stdout과 0이다. |
| `Full/Path/Cone/SpiceDeck/Cluster`·그룹 subset·`is_summary` | 클릭·다음 셀·재검색·전환·저장을 반복한다 | 실제 장면별 표시와 고정 seed는 유지한다. 실패한 쪽만 복귀한다. 중복 seed·dir·별도 복구 상태는 덜어낸다. |
| `i`, Esc, 팔레트 7개, HELP, 배지 | 키 또는 검색으로 뷰와 문맥을 바꾼다 | 유지. 입력 중에는 글자를 받고, 명령을 쓸 수 없으면 기존 이유 한 줄을 쓴다. footer와 추가 단축키는 늘리지 않는다. |
| `show_cut`·`show_context`·overlay 세대·스크롤 | 배지만 끄거나 주변 셀을 숨기고 원문을 읽는다 | 두 효과는 구분한다. 같은 선택은 스크롤을 유지하며 새 카드만 맨 위로 간다. |
| 비동기 덱·reload·layout의 `--rtl` | RTL 옆에 덱을 열고 파일을 다시 저장한다 | `--rtl` 없는 물리 단독 거절 유지. 초기 spinner 중복 계수는 제거한다. 도착 건수와 기존 실패 알림만 쓴다. |

## 누락된 게이트/계약

아래는 구현 후 통과할 항목이다. 기존 테스트를 삭제하거나 기대값을 완화할 항목은 없다.

- [ ] **분기별 빌드** 공통 비트 처리 직후, L1·L2 단독, Sidecar 선행 직후, L3·L4 단독, 통합 L5에서 바이너리와 라이브러리의 가시성·전체 리터럴·경고를 확인한다. 계획 260–269의 workspace, musl, 최소 기능, 벤치, npm, lock, 개인정보 및 소비자 게이트는 유지한다.
- [ ] **L1** 첫 행 발췌·중첩 정의·미평가 식·양쪽 gzip 종료, 외부 참조 0회, `X_`/`X/`·동률, 같은 RC 집합의 C와 다른 집합의 C, V/I가 있는 포트, SPEF 기본명·명시적 0 Ω·`*RES` 부재, 양쪽 행과 4.8 fF를 검증한다. 합성 덱에서 예상 cut 명단과 델타 명단을 별도로 고정한다.
- [ ] **L2** net 행 생략, 같은 FF 복귀, 여러 LHS·assign 사슬, 자식 경계, 마지막 K열 부하와 출력, 높은 원본 NetId, 서로 다른 비트·같은 셀의 중복 부하, 2/3/24/25개 그룹, 동질 fallback과 깊은 wrapper를 검증한다. 기본 digest와 버스 테스트를 함께 실행한다.
- [ ] **L3** `tests/export_fit_scope_png.rs` 16건 전부를 유지한다. `:151-339`의 fit, `:409-581`의 crop·seed·단선·정확 선택, `:586-624`의 파일 순서 2번 `u_dec/U0` 포함·`u_rf/U_REG_1` 제외·1.15 ns·선택 경고 없음, `:628-753`의 거절, `:803-985`의 PNG·watch를 확인한다. 현재 테스트는 compact 좌표나 망 선택 CLI를 고정하지 않는다. 네 scope의 SVG/PNG, `spice + keep`, context off, 입력 교차 덮어쓰기와 배지 bounds를 추가한다.
- [ ] **CLI 공통** `tests/cli_validation.rs` 19건은 도움말·물리/RTL·flow·P&R/DEF·라이브러리·STA·OASIS·DRC·VCD·LEF 조합에서 기존 동작을 유지한다. `tests/d2_export_tui_cli.rs` 6건은 단면 SVG와 gzip·오류 순서(`:98-228`), Sandbox·단면·Gate·Layout의 번호 저장(`:341-452`)을 유지한다. 새 옵션을 주지 않으면 기존 거절 문구와 플래그 나열 순서를 바꾸지 않는다.
- [ ] **query** `tests/query_cli.rs:314-381,435-552`의 기존 0/1/2와 출력 분리를 유지한다. 네 기존 모드 각각에 새 부속 옵션을 섞은 경우, 역방향 `--limit`, 혼합 layout, `--path 0`·초과·timing 없음, NaN/음수, SPEF·timing 유무별 반복 JSON 바이트를 검사한다.
- [ ] **L4** `tests/phase_l_tui.rs`에서 Path 선택과 `v`·`c`·검색·Esc·reload, Compare 한쪽 미매칭, 클릭·`n/N`·옵션 재탐색·레이어 끄기, 자동 요약→그룹→subset→고유 SVG, 80×24에서 Inspector 줄바꿈 후 원문 미리보기와 기존 HELP·HUD를 검증한다. `src/tui/app/tests.rs:1004-1202`, `tests/l1_cone_compare_e2e.rs:488-495`, `tests/tui_cone_compare.rs:576-592`, `tests/search_pathpicker_spef.rs:564-653,914-994`의 계약을 유지한다.
- [ ] **L5** 기본·schematic·layout+RTL·export에 `--spice`가 한 번씩, query에는 `--spice-cut`만 노출되는지 확인한다. `tests/cli_validation.rs:57-69`는 Kitty 진입 전까지만 확인한다. 실제 파일 도착은 `src/tui/sidecar.rs:269-315`의 내부 테스트로, `i`→문맥 변경→Inspector→`e`는 headless App으로 확인한다. CLI 인자에서 실제 키까지 한 프로세스로 확인하려면 가상 터미널에서 도착 후 키를 보내는 검증을 별도로 둔다. `tests/doc_assets.rs:55-85`와 README 예제도 실행한다.

## 검토 시 실행한 확인

- `git rev-parse`, `git describe`, `git status`, `Get-FileHash`로 기준과 원본을 확인했다. 양쪽에 `.codegraph/`가 없어 `git grep`과 행별 소스 대조를 사용했다. `crates/`·`src/`·`tests/`·`benches/`에서 타입 생성, 구조 분해, match, 레이어와 기존 테스트를 추적했다.
- `Cargo.lock`의 package 블록 362개, source가 있는 고유 튜플 352개를 읽어 집계했다. `cargo metadata --locked --offline --no-deps --format-version 1`은 workspace 10개를 반환했다. `../silista`의 잠긴 오프라인 metadata에서 다섯 의존성 모두 현재 검토 트리의 `0.12.0`을 가리켰다.
- `node scripts/sync-version.mjs --check`와 `cargo package --locked --offline --list`는 기준 버전에서 성공했다. 루트 목록은 225개, 계획·검토 파일 0개였다. README에 연결된 자산 10개와 실제 파일을 대조했다. Cargo 명령에는 빈 `RUSTC_WRAPPER`를 적용했다.
- J/K 12개 구현 커밋의 추가 행을 읽기 전용으로 집계했다. 이번 작업은 계획 검토여서 구현·빌드·테스트·벤치마크·릴리스는 실행하지 않았다. 363개 패키지와 실행시간은 통합 후 검증 대상이다. 검토 문서 외의 파일은 수정하지 않았다.
