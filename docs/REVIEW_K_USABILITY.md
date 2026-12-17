# Phase K 사용성 계획 v1.0 독립 검토

**판정 — 수정 후 착수 권고**  
**필수 수정 FK 15건 · 보완 권고 RK 7건**  
**검토 HEAD** `30a26654489e907a30b978f63fd75a41d57bee19` (`sililand` 0.11.0)  
**대상** [PHASE_K_USABILITY_PLAN.md](PHASE_K_USABILITY_PLAN.md) v1.0 · TK-D1–D5 전부 A 기준 · 아래 ‘계획’은 이 파일의 행 번호다.  
**연동 기준** `../silista` 0.1.0 · `c96cd5b94bb70807309f39b080caf07e94725f42`

두 병렬 단계와 마지막 Query 단계는 유지할 수 있다. 먼저 그래프 호출 규약, 검색 결과의 정확성, 모듈 공개 범위, CLI 검증 위치를 확정해야 한다. 현재 문구대로라면 기존 호출부가 깨지거나, 실재하는 PT 경로가 검색에서 사라지거나, 틀린 핀 이름으로도 다른 대상을 내보낼 수 있다. 아래 FK는 해당 단계에 들어가기 전에 계획에 반영할 사항이다.

## 정책 결정

| 결정 | 판단 | 구현 기준 |
|---|---|---|
| TK-D1 | A 유지 | Wave 3에서 K2의 탐색과 K3의 옵션을 소비한다. `query`는 설계 객체, `verify`는 보고서 검증을 담당한다. `--format text\|json`, `--cone-dir`로 통일한다. |
| TK-D2 | A 유지 | 루트 일반 의존성에 잠긴 `regex`를 연결한다. ASCII 바이트 정규식과 기존 일반 부분문자열 검색을 분리한다. |
| TK-D3 | A 유지, 출처 계약 수정 | `Design.pin_hints`에만 추가 정보를 둔다. 명시한 양방향 핀과 방향을 모르는 핀을 구별하고 방향과 역할의 근거를 섞지 않는다. |
| TK-D4 | A 유지, 메모리 설명 수정 | 기존 배치를 잘라 SVG·PNG로 출력한다. 4096과 150 dpi는 기본값, 16,384와 67,108,864는 승인할 출력 크기 정책이다. 실제 메모리는 장면과 인코딩 비용도 포함한다. |
| TK-D5 | A 유지 | 기본 cone 동작, 팔레트 전용 여섯 명령, `p` 한 줄을 유지한다. 0.12.0은 릴리스 승인 시점에만 적용한다. 새 필드와 `Modal` 변형은 외부의 완전 초기화·패턴 일치에 영향을 준다. |

## FK — 필수 수정

### FK-01. K1A의 타입 선언과 실제 초기화 지점을 바로잡는다

계획 94–104는 모든 새 타입에 `Default`를 요구하고 ICG를 `SeqKind`로 분류한다. `crates/sililand-core/src/ir.rs:89-94,144-148`의 `PortDir`에는 기본값이 없고 `SeqKind`에는 `FlipFlop`, `Latch`만 있다. 출처 enum도 기본 변형이 없다. 이대로 일괄 derive하면 컴파일할 수 없다.

- `Default`는 빈 컬렉션을 갖는 `CellHint`, `PinHintLibrary`에만 두고 핀과 출처는 생성할 때 지정한다. ICG는 셀 이름 분류 중의 클록 문맥으로만 사용한다. ICG를 순차 경계나 `[FF]`로 세지 않는다.
- `CellPinMeta` 비교는 수동이다(`ir.rs:160-171`). 두 비트를 비교에 넣고 기존 부동소수점 비트 비교를 보존한다. `CellMeta:189-199`는 `pins`를 통째로 비교한다. `Design:356-362`는 파생 비교이므로 두 로드 경로의 힌트 순서까지 같아야 한다.
- `src/sta/verify.rs:98`은 `Target::Design` 변형 선언이다. 여기는 건드리지 않는다. 실제 `Design` 생성 13곳 중 12곳, `CellPinMeta` 11곳 중 7곳이 필수 변경이다. 아래 전수표를 작업 목록으로 사용한다.

### FK-02. 방향, 역할, 출처를 구분하고 실제 포트마다 우선순위를 적용한다

계획 98–115, 233에서 미해결을 `(InOut, Declared)`로 반환하면 Query의 `unknown`을 복원할 수 없다. `crates/sililand-netlist/src/yosys.rs:917-945`는 같은 셀명에 방향·폭이 다른 여러 모듈을 만들며, 방향 생략도 `InOut`으로 저장한다. `verilog.rs:1343-1362,1382-1398`은 Liberty로 결합한 셀의 추가 핀도 `InOut`으로 만든다. 셀명으로 한 번 결정한 방향을 모든 인스턴스에 적용하면 선언이 덮인다.

**수정** 셀명별 핀 합집합은 이름 추론의 문맥으로만 쓴다. 각 `child_id`와 실제 핀에서 Liberty의 해당 핀, 사용자 선언·내장 primitive·명시된 단방향, LEF 방향, 허용한 추론 순으로 고른다. 미해결 출처는 `None`으로 두고 JSON에서만 `unknown`으로 출력한다. 명시한 Liberty·LEF `INOUT`은 끝까지 유지한다. Yosys의 명시 `inout`과 누락은 현재 IR에서 같으므로 계획 101대로 일반 BlackBox의 비양방향 값만 선언 우선으로 처리한다. 사용자 모듈과 내장 게이트를 같은 이름의 라이브러리로 바꾸지 않는다(`tests/synopsys_netlist.rs:528-548,567-603`).

`classify_pin_role(cell_name, pin_name, is_seq)`만으로는 같은 셀의 `SN/SET`, 가산기 핀 조합을 알 수 없다. 합집합을 만들 때 문맥을 한 번 산출해 재사용한다. 방향이 이미 결정돼도 `USE CLOCK/POWER/GROUND`의 역할을 따로 판정하고, Liberty의 명시 역할이 이름으로 바뀌지 않게 한다. 방향과 역할의 출처가 다르면 `PinHint.source` 한 칸으로는 표시할 수 없다. LEF와 추론 결과를 따로 보관해 유효 방향과 역할별 출처를 조회한다. 힌트 개수는 실제 채택한 셀 종류를 출처별로 한 번씩 센다.

### FK-03. LEF와 Liberty 입력에서 빠진 정보와 명시한 값을 보존한다

계획 117–118의 필수 `dir: PortDir`는 `DIRECTION` 없는 `PIN`과 명시한 `INOUT`을 합친다. `USE CLOCK`만 있는 핀이 이름 추론까지 막을 수 있다. `crates/sililand-phys/src/def_lef.rs:74-108,136-154`는 지금 기하만 기록하고, 350–357의 `BUSBITCHARS` 처리는 DEF용이다.

- 핀 블록 안에서 `Option<PortDir>`와 `USE`를 모아 핀의 `END`에서 한 번 반영한다. `Stmt::drop`이 남은 `TRISTATE ;`를 소비한다(1674–1681,1704–1720). `PORT` 0개·여러 개 모두 메타데이터 한 건, 기하 `pins`는 기존 사각형 수 그대로다. 이스케이프를 한 번 풀고 정확한 이름을 먼저 찾는다. LEF 파일별 버스 구분자로 비트 표기를 대응시키며 서로 다른 비트를 합치지 않는다. 동일 이름 중복은 기존 매크로 교체 순서(78–80)에 맞춰 마지막 블록을 채택한다.
- `crates/sililand-liberty/src/lib.rs:641-694`의 `want_seq=false` 경로는 `attrs[..2]`만 읽는다. 두 모드 모두 `clear/preset`을 읽고 682의 조기 `continue` 전에 식의 핀명을 수집한다. `ff_bank/latch_bank`도 포함해 핀 수집 후 적용한다(569–590). `pin`의 허용 속성(607)에 `signal_type`을 넣고 `test_scan_clock`은 두 역할을 유지한다. 뒤따르는 `clock : false`와 `bus` 내부 멤버 복제 순서(620–630) 때문에 역할이 사라지지 않게 병합한다.
- `name::strip_bus_bit`는 숫자 하나만 처리한다(`crates/sililand-core/src/name.rs:7-13`). 반복해도 `[7:0]`은 남는다. 명시 핀 조회 뒤에만 추론용 범위 제거를 적용한다.

### FK-04. CLI에서 받아 놓고 사라지는 옵션과 LEF 중복 로드를 없앤다

계획 120–126은 `apply_cell_library` 뒤에 힌트를 붙이라고 한다. `src/tui/mod.rs:145-175`에서 직접 JSON은 161에서 반환하고 Verilog 두 갈래는 `with_lib`를 거치지 않는다. `src/main.rs:976-1001`의 기본 레이아웃은 `PdkArgs::default()`를 넘긴다. `--lef` 필드를 추가해도 DEF가 그 값을 받지 못한다.

**수정** 각 공개 로더는 LEF를 한 번 준비하고, JSON·Yosys 실행·Verilog가 동일한 후처리로 나오게 한다. 이미 읽은 `&LefLibrary`를 받는 내부 경로를 두고 Compare는 같은 LEF로 별도 gate 설계의 힌트를 만든다. core는 phys 타입을 참조하지 않는다(`crates/sililand-core/Cargo.toml:9-11`, `crates/sililand-phys/Cargo.toml:9-10`). CLI가 호출할 로더는 라이브러리의 공개 진입점을 통한다.

| 호출 | 확정할 동작과 근거 |
|---|---|
| 기본·`schematic --lef a.lef top.vg` | `ViewArgs`에서 한 값씩 반복 수집해 `open` 진입 즉시 `load.lef`에 복사한다. `--yosys` 선로드, `rtl_bytes`, watch용 clone보다 앞이다(`src/main.rs:1025-1028,1087-1092,1638-1675`). `--compare`의 Verilog·JSON 양쪽도 처리한다(1135–1177,1694–1716). |
| `chip.def --lef a.lef`, `chip.gds --lef a.lef` | 기본 DEF는 실제 PDK 인자로 전달한다. 기본 GDS/OASIS 단독은 소비자가 없어 입력 단계에서 `--lef`를 지목한다. 물리 단독 `--infer-pins`는 `verilog_options`의 4→5번째 항목으로 거른다(1410–1417,1446–1483). |
| `layout chip.def --rtl …`, GDS/OASIS + RTL | DEF의 물리·RTL 양쪽, GDS/OASIS의 RTL에 같은 파싱 결과를 쓴다. `--yosys` 선로드와 읽기 진행량도 반영한다(1215–1255). `layout`에는 `--watch`가 없다(`tests/cli_validation.rs:110-114`). |
| `flow` | `RtlArgs::given` 6→7. 소스 자체나 `--rtl`이 있을 때만 추론을 허용한다(`src/main.rs:1317-1347`). `pdk.lef`는 현재 `FlowConfig`로만 간다(1360–1370). `src/phys/flow.rs:253-255,383-411`에서 읽은 `run.lef`를 `src/tui/mod.rs:442-446`에서 표시 설계에 병합하면 재파싱을 피한다. |
| `pnr top.vg --infer-pins`, `export --mode pnr` | `PnrArgs`도 `LoadConfig`를 펼친다(548–550,837–847). 대화형 P&R은 같은 설계로 회로도 전환이 가능하다(`src/tui/input.rs:445-455`). 힌트를 회로도에만 쓴다. P&R 전용 export는 `--infer-pins`와 `--lef`를 거절한다. 기존 `--lef` 오류 문구(`tests/cli_validation.rs:179-199`)를 보존한다. |
| `export` 회로도, `verify`, `query` | export는 `PdkArgs.lef`의 `num_args=1..`를 유지하고 경로를 먼저 쓴다. `LoadConfig.lef`는 `#[arg(skip)]`로 중복 등록을 막는다. `verify`는 기존 `--layout`에만 LEF를 적용하고 설계에는 빈 힌트 설정을 준다(`src/main.rs:195-200,881-897`). Query는 View처럼 반복 단일값이다. |

`--watch`의 현재 계약은 RTL 입력 변화에 따른 재로드다. `src/tui/mod.rs:340-344,1118-1119,1257-1275`는 경로와 include 디렉터리만 감시한다. `src/tui/app/mod.rs:895-911`은 기존 gate 설계를 유지한다. RTL 재로드 때 LEF를 다시 읽고 gate를 새로 읽었다고 표시하지 않는다. LEF 파일 단독 변경 감시까지 약속하려면 감시 목록과 Compare 갱신이 함께 필요하다.

### FK-05. K1A가 독립 컴파일할 수 있게 그래프 진입점을 고정한다

계획 76–78,129–136,182는 공개 `compute_cone`만 고정한다. 기존 `Graph::cone(module, id, seed, dir)`는 `src/tui/app/overlays.rs:519`와 `src/schematic/cone.rs:574,778`이 직접 부른다. K1A에서 인자를 늘리면 K2 소유 파일까지 고쳐야 한다. `walk`의 `let Self { … }`도 완전 분해다(`cone.rs:449-460`).

**수정** K1A에서 기존 호출을 기본 옵션으로 위임하고 옵션을 받는 내부 메서드를 추가한다. K1B가 519만 새 메서드로 옮긴다. `ConeResult::empty`의 `Self` 생성(89–104), 조기 반환(566–574, `overlays.rs:511-513`), `Graph` 생성과 분해, `counts`와 `len(list)`(353–369)를 같이 맞춘다. `CELL_*` 오프셋은 인스턴스 수 기준이다. 기본 호출도 새 구현을 타게 해 wide/narrow·재사용 비교(783–801)를 유지한다.

`src/schematic/mod.rs:213-231`은 이름 조회표 외에도 위치 연결에서 `p.dir`를 다시 읽고, 미등록 이름에서 `is_pg_pin`을 부른다. 세 갈래 모두 같은 유효값을 쓴다. `order_columns`(170,551–578)는 설계 인자가 없다. 노드 생성(350–369)에서 순차 경계 여부를 넘기고 원래 `ModuleKind`와 색(949–974)은 보존한다.

### FK-06. cone에서 역할별 양방향 연결과 건너뛴 근거를 보존한다

계획 131–136의 17개 목록만으로는 약속한 카운터를 계산할 수 없다. 현재 `Role::Clock`은 `(CLOCKS, None)`이고 인스턴스 seed는 `CELL_IN/OUT`만 본다(`src/schematic/cone.rs:223-236,321-332,412-419`). 또 `RESET_LOADS`만 있으면 기본 `InOut`인 미추론 BlackBox의 구동 방향이 사라진다. 전체 그래프에 이름 추정 한 건이 있다는 사실로 특정 탐색의 `used_name_filter`를 정할 수도 없다.

**수정** 기존 방향 연결에 역할과 출처를 붙여 접근한 연결에서만 판정한다. 데이터 입력·출력, 그룹→셀과 셀→그룹, 인스턴스 seed 모두 같은 필터를 사용한다. 클록은 별도 종단으로 유지하고 인스턴스 입력에서 제외 횟수를 셀 수 있게 원본 핀별 정보를 남긴다. `test_scan_clock`은 어느 필터로도 제외하되 둘 다 켜면 클록 한 번으로 집계한다. `used_name_filter`는 이름 추정으로 실제 제외했을 때, `used_inferred_hints`는 그 탐색의 seed·방향·경계 판정에 추론이 쓰였을 때만 참이다.

| 진입 | 기대 결과 |
|---|---|
| 기본·클록 | fanin은 클록을 역추적하지 않는다. fanout은 클록 핀에서 끝나며 `--through-flops`로 CK→Q를 만들지 않는다. `exclude_clock`은 그 종단도 빼고 센다. 같은 망의 조합 입력 C는 남는다(`tests/logic_cone.rs:166-180,432-477`). |
| 깊이 0·1·무제한 | seed 망·포트와 비용 0인 assign 연쇄를 먼저 처리한다. 제외 후 `d >= m`이면 일반 셀·순차 셀·클록 모두 `reach` 전에 멈춘다. 이미 도달한 셀과 깊이 경계는 겹치지 않는다. `seq_stops`는 현재처럼 `instances`의 부분집합이다. |
| 플롭 통과·순환 | 데이터로 진입한 순차 셀은 통과 시 한 단계로 계산하고 `seq_stops`에 넣지 않는다. `cell_mark`, `assign_mark`, 더 짧은 거리 갱신을 유지한다(`cone.rs:463-519`). 기본 SRST와 피드백은 `tests/logic_cone.rs:185-228,369-405,481-498`과 같아야 한다. |

### FK-07. PT 경로는 평탄화된 이름과 실제 계층을 모두 해석한다

계획 152–157의 구분자별 RTL 순회는 배포 픽스처에서 바로 실패한다. `fixtures/synopsys/alu_syn.vg:54,64`의 `u_rf/U_REG_0`, `u_alu/u_add/0`은 각각 최상위 인스턴스 **한 개**다. `fixtures/synopsys/alu_timing.rpt:36,41`의 `u_rf/U_REG_0/Q`, `u_alu/u_add/0/A`를 붙이면 `u_rf`, `u_alu`라는 하위 모듈을 먼저 찾는 방식으로는 도착하지 못한다.

**수정** 각 범위에서 남은 이름 전체의 정확한 객체와 마지막 구분자 앞의 정확한 인스턴스+핀을 먼저 찾는다. 다음으로 실제 사용자 모듈을 내려간다. 원문을 우선하고 선두 top 생략, 버스 기본명 순으로 재시도한다. 동일 이름 포트·망은 포트 우선으로 정한다. 핀 결과는 부모 `HierarchyPath`, 부모 안의 `Instance`, 연결 행과 같은 정규 핀명을 담는다. `cuts`로 분리한 뒤 이스케이프를 푼다(`name.rs:16-47`). RTL의 `/`와 물리 `divider_char`, `bus_bit_chars`는 각 영역에서 해석한다.

RTL 정확 일치가 없는 경로만 물리 전체 이름, 그다음 셀+핀 순으로 찾는다. `i_srcmux/U123`을 `i_srcmux`의 임의 핀으로 먼저 채택하면 실제 셀이 가려진다. 물리 이름에 핀 검증 자료가 없으면 입력된 핀명을 검색 문맥으로만 표시한다. `src/tui/search.rs:328-371`의 합성 component와 건별 방문을 유지하고 이 경로에만 `xprobe` 억제를 해제한다. 일반 `u_alu` 입력은 단일 RTL 결과다(`tests/phase4_integration.rs:1059-1079`).

### FK-08. 선택 핀이 변하면 Inspector의 캐시와 표시도 바뀌어야 한다

계획 145,158대로 `select_ref` 뒤 필드만 바꾸면 `U/Q → U/D → U`에서 첫 강조가 남는다. `src/tui/inspector.rs:49-57,213-240`의 캐시 키는 핀을 모르며 `src/tui/app/navigation.rs:6-26,406-426`은 Compare·cone·계층 변화가 없을 때 세대를 갱신하지 않는다. 물리 셀은 `inspector.rs:319,1549-1573`에서 바로 반환하므로 RTL 포트 행 코드까지 오지 않는다.

**수정** `selected_pin`을 키와 비교에 넣고 일반 선택·해제·성공한 reload(`app/mod.rs:927`)에서 지운다. 이동 완료 후 핀과 상태를 기록한다. 연결 행에서는 `conn_label`과 같은 이름으로 `◀` 및 굵은 글씨를 붙인다. 연결 행이 없는 라이브러리 핀과 물리 셀은 짧은 `Pin` 행으로 표시한다. Split의 `PhysicalCell(id)`는 해당 셀 경계로 센터링된다(`navigation.rs:574-578`, `crates/sililand-phys/src/hier.rs:202-213`). 화면 도형은 `xprobe.resolve`로 RTL 소유자에 매핑된다(`hier.rs:545-547`). 여러 셀이 한 소유자를 공유하므로 소유자 전체를 단일 핀으로 강조하지 않는다.

### FK-09. PathPicker의 선택 변경과 검증 대상 교체를 분리한다

계획 163,264는 방문 기록을 남기면서 `invalidate_timing_views()` 때 지우라고 한다. `src/tui/sta_state.rs:352-373`은 경로 순환 때마다 이 함수를 부른다. 벡터에 `clear()`만 하면 다음 인덱스 기록에서 범위를 벗어난다.

- `from_bundle`, `set_sta`, `merge_timing`에서는 새 경로 수만큼 `None`으로 초기화한다(48–66,176–197, `app/overlays.rs:85-91`). 보고서 교체 시 picker를 닫고 이전 미리보기도 지운다. audit·설계·보이는 검증 대상 변경 때는 기존 길이를 유지해 초기화한다(224–251, `app/mod.rs:946`, `app/navigation.rs:478`).
- 단순 경로 이동은 활성 `parity`와 preview만 비우고 방문 기록은 유지한다. `ensure_parity`에서 중복 제거와 보고서 이상 추가까지 끝낸 `errors.len()`을 저장한다(255–320). `0`은 `ok`, 양수는 `PT!n`, 미방문은 `·`다. 검사 대상은 현재 보이는 pane별로 다르다(`tests/trust_p0_tui.rs:585-636`).
- `worst_first`와 `sorted_audit`는 같은 순위로 재배열한다(378–399). `verdict_at(rank, p)`는 해당 순위의 원문 slack 표기를 읽고, 보고서 번호는 `p.index+1`이다. 필터 안의 커서 위치를 **원래 rank**로 변환한 뒤 Enter와 `{ }`가 같은 선택 처리를 쓴다. `StepStaPath`, timing 표시, skew 재그리기, 재조회도 유지한다. 빈 필터 결과의 Enter는 선택을 바꾸지 않는다.

### FK-10. 팔레트는 마지막 선언이 아니라 비활성 명령의 순서까지 고정한다

계획 80,179는 `43→49`, 86,167,194는 `43→44→50`이다. 후자가 맞고 `tests/tui_bc_analysis.rs:427-438`의 0 기반 마지막 커서는 `42→43→49`다. `src/tui/palette.rs:311-319`는 사용 가능 여부부터 정렬한다. Lesson 5에는 RTL과 timing이 없다(`src/lab.rs:472-483`). `Quit` 직전에 새 비활성 명령을 넣으면 마지막 행이 `Step Sandbox Clock`에서 바뀐다(`tests/tui_bc_analysis.rs:470-478`, `tests/a3_palette_lab.rs:292-306`).

**수정** `PathPicker`는 `PrevPath` 뒤, 여섯 제어는 `Fanout` 뒤에 둔다. 둘 다 `ClockStep`보다 앞이다(`palette.rs:185-213`). 제목과 검색 키워드 모두 `cone`으로 시작하지 않게 한다. `p/P`는 둘 다 가능할 때 정확한 대소문자가 우선이고, 하나만 가능할 때 가용 명령이 우선이다(270–299,315). `Ctrl+P/N`은 `input.rs:79-100`의 modifier 차단 전에 picker로 보내고 `repeats`(200–215)에 포함한다. `Focus::CrossSection`의 `p`는 기존 `PickA`를 유지한다(`cross_section.rs:308-314`). Sandbox 값 편집 중에도 명령 키로 새지 않게 한다(`input.rs:146-149,174-184`).

### FK-11. 라이브러리와 바이너리 사이의 호출 경계를 작업표에 넣는다

계획 157,201–215,227–233은 `src/main.rs`가 라이브러리의 내부 함수에 접근할 수 있다고 가정한다. `main.rs:13-46`은 `sililand` 라이브러리의 외부 사용자다. `src/sta/overlay.rs:148-166,181-185,1124-1137,1180`의 `Sch`, `RowRef`, `Found`와 `src/schematic/cone.rs:593`의 clean 함수는 `pub(crate)`다. `src/tui/mod.rs:17,55`는 비공개 `search` 모듈에서 두 타입만 내보낸다.

**수정** K3가 `src/export/mod.rs` 안에서 경로 해석·필터·cone 표시를 처리하고 main에 필요한 작은 함수만 공개한다. `src/sta/mod.rs:6`에서 `overlay` 모듈은 이미 공개돼 있어 라이브러리 안에서 접근 가능하다. `src/query.rs`는 K4에서 `src/lib.rs`를 통해 main에 결과를 주고, 검색 함수는 K4에서 `src/tui/mod.rs`에 `pub(crate) use search::search_design`으로 연결한다. K2는 실제로 사용하는 공통 탐색부를 먼저 나누고 K4 전용 수집기는 K4가 추가해 중간 `dead_code`를 피한다. `src/tui/search.rs`와 `src/tui/mod.rs`를 K4 순차 소유 목록에 포함한다.

`write_cross_section_svg`의 4인자 호출이 `src/export/cross_section.rs:34-49`, `src/tui/cross_section.rs:338`, `src/main.rs:687`에 있다. 기존 함수를 옵션 없는 경로로 남기고 fit용 진입점을 분리한다. `rasterize_to_pixmap`도 `src/render/gfx.rs:216,367`이 사용하므로 기존 시그니처 아래 공통 그리기 본체를 둔다.

### FK-12. 공용 cone 옵션에서 명령별 제약을 분리한다

계획 208–209,229–234에서 `requires = "cone"`을 공용 필드에 쓰면 Export에는 그 ID가 없다. `--scope cone`의 `cone`은 값이다. 잠긴 `clap_builder` 4.6.10의 `src/builder/debug_asserts.rs:154-169`는 존재하지 않는 대상 ID를 검사한다. 명시하지 않은 기본값 `both`, `150`을 값만으로 검사해도 일반 export가 실패할 수 있다.

**수정** 공용 `ConeFilterArgs`에는 값만 두고 `cone_dir`, `dpi`는 명시 여부를 구분한 후 기본값을 적용한다. 여섯 필드는 조합 가능해야 한다. Query의 별도 필수·단일 `ArgGroup`에는 `cone/search/stats/info` 네 ID만 넣는다. `--limit`은 `--search`에만 결합한다. 각 명령 입구에서 한 번만 제약을 검사한다.

| 입력 | 파일을 열기 전에 확정할 결과 |
|---|---|
| 회로도 `--scope all` 또는 생략 | 기존 전체 출력. `--path N`은 timing이 있을 때 전체 장면 위의 활성 경로도 바꾼다. |
| 회로도 `path / cone / selection` | `path`에는 timing, `cone/selection`에는 유일한 `--select`가 필요하다. 다른 범위의 `--select`, cone 이외의 명시적 필터, 모듈 선택, 해석 불가·그릴 항목 없음은 오류다. |
| 물리·P&R·단면 | 기본 `all`만 허용한다. 물리 timing의 `--path`도 같은 보고서 번호를 적용한다. P&R·단면의 기존 분석 거절을 유지한다. DEF 출력에는 페이지가 없어 `--fit`을 받지 않는다. |
| SVG 및 SVG.gz | Dark·Light·Plotter, 단면과 fit을 지원한다. 명시 `--dpi`는 PNG 전용이다. 기존 OASIS 거절, 입력 경로 보호와 gzip 종료를 유지한다. |
| PNG | Dark·Light만 허용한다. Plotter, 단면, `.png.gz`, 잘못된 치수·dpi는 출력 전 오류다. 대소문자·gzip 판정에는 `crates/sililand-core/src/io.rs:34-56`을 쓴다. |
| Query | cone 옵션은 `--cone`일 때만 허용한다. `layout_file`은 단일 경로만 판별한다(`src/main.rs:1437-1442`). 혼합 경로의 물리 입력도 upfront로 거절하려면 `paths.iter().any(is_layout)`로 검사한다. |

`src/main.rs:612-620,686,805,821`과 `crates/sililand-core/src/io.rs:125-127`을 기준으로 세 출력 지점보다 먼저 검증한다. `-o`가 추가 입력인 `--lef` 자체를 가리킬 때도 원본을 지킨다. PNG는 인코딩 후 쓴다. 새 파일 미생성과 기존 파일 내용 보존을 함께 본다(`tests/cli_validation.rs:73-83`, `tests/d2_export_tui_cli.rs:172-223`).

### FK-13. 명시한 객체 조회와 timing 투영의 성공 조건을 나눈다

계획 209–210,230–234대로 `Sch::resolve`에서 `obj.is_some()`만 보면 `U/NO_SUCH_PIN`도 `U`로 성공한다. `src/sta/overlay.rs:225-266`은 `MissingPin`, `ProjectedOwner`, `WrongKindNetToCell`, `Ambiguous`에도 객체를 줄 수 있다. `match_kind`도 `Ambiguous`를 `ExactLeaf`로 묶는다(84–92). `has_pin`은 `[` 앞의 이름만 본다(1377–1389).

**수정** `--select`, `query --cone`, `--info`에는 정확한 인스턴스·포트·망 및 검증한 핀만 허용한다. 실제 핀명 우선, 유효한 버스 비트만 기본명으로 대응한다. `--info`는 소유자 투영을 채택하기 전에 FK-07의 정확한 계층 탐색을 수행한다. `--cone`은 `--top` 한 모듈의 객체로 제한하되 이름 자체에 `/`가 든 평탄화 객체는 인정한다. `--info`에 부분문자열 검색 첫 결과를 쓰지 않는다. 해석 불가 시 Query는 1, export는 쓰기 전 오류다. timing 경로는 기존 `RowRef::of`와 투영 규칙을 유지한다.

### FK-14. 필터에서 포트 마커를 살리고 실제 도형이 남는지 검사한다

계획 211은 `PORTS + None`에서도 `last_kept=false`로 만든다. 실제 포트는 **참조 있는 사각형 → 참조 없는 PORTS 마커 → 참조 없는 LABELS 이름** 순이다(`src/schematic/mod.rs:918-945`). 선택된 포트의 두 장식이 모두 사라진다.

| 생성 순서 | 정확한 보존 규칙 |
|---|---|
| `mod.rs:184-186`, `route.rs:101-104,233-237,303-327` | 초기값 false. 배선이 노드보다 먼저 나온다. `WIRES/BUSES`의 각 `Some(Net)` 폴리라인에서 소유 여부를 갱신한다. |
| `route.rs:328-355` | 접점·화살표는 같은 배선 레이어의 `None`, 범위 표시는 `LABELS + None`이다. 모두 직전 소유 여부를 상속한다. |
| `mod.rs:930-945,949-974,991-998` | `Some(Port/Instance)`에서 갱신한다. 마커·제목·핀 라벨은 상속한다. 선행 소유자가 없는 장식은 버린다. |
| `mod.rs:975-989` | assign은 첫 구동 망으로 소유자가 정해진다. **참조 없는 BLOCKS 사각형**만 새 무소유 블록으로 초기화한다. 연결 없는 assign과 그 라벨이 앞 블록에 붙지 않는다. |

`keep`에는 명시한 `cone.seed`와 양방향 결과를 합친다. 끝점이 두 개 미만인 망은 배선 자체가 없다. 참조 집합이 비어 있지 않아도 필터 후 `try_bounds`의 합집합이 없으면 출력하지 않는다(`crates/sililand-scene/src/scene.rs:466-499,640-652`). 수평·수직 선처럼 한 축의 길이만 0인 정상 도형은 여백을 주어 살린다.

### FK-15. 지정한 timing 경로와 잘린 화면의 표시 범위를 한 번에 맞춘다

`src/main.rs:718,777`은 양쪽에서 최악 경로를 고정 사용하고 1509의 경고에도 `worst path`가 고정돼 있다. 계획 208–212에서 보고서 번호를 필터에만 반영하면 다른 경로의 배너가 그려진다. 또 `src/sta/overlay.rs:903-916`은 `key`가 있지만 `mark`가 빠진 중간 단계를 지나 다음 도형에 화살표를 연결한다. 예컨대 `A→B→C` 중 cone에 A와 C만 남으면 원래 없던 직결 표시가 생긴다.

**수정** 원본 보고서에서 `1..=len`을 확인해 `N-1`로 한 번 변환하고 미지정 때만 `worst_path`를 쓴다(`src/main.rs:871-878,1487-1492`, `crates/sililand-timing/src/timing.rs:440`). 필터·두 overlay·경고가 같은 인덱스를 쓴다. 경고 문구는 지정 번호를 반영한다. 잘린 export에서 중간에 제외된 실제 단계가 있으면 화살표 연결을 끊는다. 이 경우를 위해 `src/sta/overlay.rs`의 K3 소유를 확정한다. 기존 전체 장면과 비설계 텍스트 행 처리는 유지한다.

배너 좌표는 잘린 본체의 좌상단 위다(`overlay.rs:370,868-877`). overlay는 `scene.bounds`를 늘리지 않는다(312–323). 작은 선택과 긴 배너, 단위 안내가 페이지 밖으로 나가지 않도록 잘린 본체에 overlay를 붙인 뒤 내보내기용 범위에 표시 라벨을 포함한다. 기존 무옵션 SVG의 범위는 그대로 둔다.

## RK — 보완 권고

### RK-01. 추론 표는 배포 예제와 팀이 실제 쓰는 이름에 맞춘다

계획 103–115의 긴 접두사 목록은 출처가 다른 규칙을 한곳에 모았다. `FA_X1.S`는 출력, `MUX2_X1.S`는 입력, 명시한 순차 문맥에서만 `R/SD`는 reset, `SCD`는 scan, `SO`는 scan 출력, `S0`은 선택 입력으로 고정한다. 순차 셀의 `S`는 `SN/SET`과 mux·adder 조건을 적용한다. 조합 셀 `C/G`는 데이터, ICG의 `C/G`는 클록 문맥이다. `X`는 이름 추정의 마지막 출력 후보로만 써서 선언된 입력을 유지한다. `fixtures/synopsys/mini_stdcell.lib:335-338,403,445,518`과 합성 테스트로 검사한다. 근거 없는 단문자·벤더 변형은 우선표에서 빼고 실제 예가 생길 때 추가한다. 셀별 분류를 캐시해 연결마다 대문자 문자열을 만들지 않는다.

### RK-02. 17개 CSR을 완료 조건에서 빼고 탐색 비용으로 평가한다

`src/schematic/cone.rs:153-167,202-207,359-364,728-735`는 빈 목록의 최종 힙을 비우지만 빌드 중에는 목록마다 `len+1`개의 `usize`를 먼저 할당한다. 계획대로 여섯 개를 늘리면 64비트에서 추가 계수 배열만 `8 × (3G + 3I + 6)` 바이트다(G는 비트 그룹, I는 인스턴스). 각각 백만 개면 약 48 MB다. 기존 양방향 연결에 필요한 역할·출처를 좁게 기록하는 방식을 먼저 비교한다. 옵션 변경 시 그래프 재생성 0회, 결과 일치, 피크 메모리로 선택한다. `0 B`는 빈 목록에 남는 힙에 한정한다.

### RK-03. 검색은 모드별 후보와 비용을 명시한다

`src/tui/search.rs:46-59,95-110,163-179`에서 `Search`는 `Debug + Clone`, 커서는 파생 없음이다. 잠긴 bytes Regex도 두 trait을 제공한다. 정규식은 원문을 쓰고 일반 검색만 기존 소문자화를 유지한다. `\D`를 `\d`로 바꾸면 의미가 반대가 된다. 양끝 `/`가 있을 때만 정규식으로 보고 `\/`만 풀어 나머지 역슬래시는 보존한다. 열린 정규식·잘못된 식·수정 후 재검색에서 이전 오류와 pending을 초기화한다. `search.rs:397-401`은 모달과 커서를 함께 꺼낸다. 컴파일 실패 때도 종료 상태의 커서를 두어 Backspace로 오류를 고칠 수 있게 한다.

일반 질의는 기존 `inst : module` 부분문자열, glob은 이름 또는 구분자를 넣은 전체 경로에 고정, regex는 이름과 경로에서 검색한다. `At::Items`의 재귀 차단 복귀(284–287)와 `At::Tree`의 정상 복귀(303–306) 양쪽에서 경로 버퍼를 되돌린다. 단순 `frames.pop()`만 추적하면 순환 모듈 다음 형제의 이름이 오염된다. 50 ms·3 ms·256회·200+1개 계약을 유지하고 명시 경로의 대형 물리 검색도 타이핑 중 동기 전체 순회를 피한다. 미리 컴파일한 glob/regex를 후보마다 다시 만들 필요가 없다.

### RK-04. 옵션 변경은 기존 overlay 슬롯만 갱신한다

`src/tui/app/navigation.rs:6-26`처럼 활성 RTL·gate 각각의 `seed, dir`를 복사해 `pane_cone`로 계산하고 유효 seed가 없으면 슬롯을 비운다. Compare가 없을 때 `cone_slot(true)`는 RTL을 가리킨다(`app/overlays.rs:396-409`). 빈 gate 슬롯에 무조건 `None`을 쓰지 않는다. 양쪽 결과를 확정한 뒤 보이는 **화면 위치**별로 `sync_cone_layer`를 호출한다. gate 단독은 왼쪽이다. `redraw_pane_slot`은 기존 항목·레이어를 제거하고 1:N 비교 표시도 다시 만든다(210–226,370–389,422–439). 끝에서 `bump_inspector_overlay()`를 한 번 호출한다. `set_show_pg`(navigation.rs:521–533)의 그래프 초기화나 전체 레이아웃 재조회를 복제하지 않는다.

`has_visible_pg_library`의 기존 Liberty 판정에 보이는 설계가 실제 사용한 PG 힌트만 더한다. 상단은 한 줄을 지키고 긴 경로를 먼저 줄인다. 필수 Lab·STA·PT 표시와 기본 `[Cone: In]` 등의 문구·색을 유지하고 좁으면 옵션 상세는 Inspector에 둔다(`src/tui/view.rs:200-225,336-354,436-480,543-558`). 기본 옵션에서도 추론을 사용했다면 `Scope`에 근거를 보인다. `[FF]`, `[Depth]`는 기존 200행 이름 정렬을 재사용하고 `Skipped`는 방향별 건수를 보인다. 전원과 클록 태그는 출처가 있는 역할에만 붙인다. `All → 1 → 0 → All` 순환에서는 `0`이 assign만 추적한다는 설명을 한 번 둔다.

### RK-05. 필터 전 경고 전용 순회와 중복 검증을 덜어낸다

`src/sta/overlay.rs:369-384,957-979,1079-1100`에서 해석은 설계를 보고, 그릴 위치만 장면을 본다. `matched_stages`는 `key.is_some()`을 세고 마크 누락은 `undrawn`으로 분리한다. `--scope path`의 `keep`을 만들 때만 먼저 해석하고 경고는 필터 후 반환된 summary로 한 번 낸다. 경고용 전체 장면을 따로 만들 필요가 없다. `src/phys/spef.rs:65-81`, `src/vcd/overlay.rs:98-140`, `src/power/overlay.rs:285`도 남은 도형을 소비한다. 다른 범위에서 일부러 뺀 항목을 입력 오류로 알리지 않는다.

### RK-06. PNG는 픽셀 경계와 글자 격자를 분리하고 밝은 테마를 실제 색으로 검증한다

`src/render/raster.rs:107-149,331-338,504-516`은 터미널 `Rect`에서 픽셀 크기와 viewport를 얻는다. 본체에 정확한 `width, height, fw, fh`를 주고 viewport는 `width/fw, height/fh` 실수로 계산한다. `Rect`는 라벨 격자에만 올림해 쓴다. `src/render/labels.rs:535-555`의 정수 경계와 `pixel.rs:35-43`의 die 혼합을 구분한다. 물리 export는 `isotropic_svg=true`이고 `die_map` 없는 CAD 장면이다(`crates/sililand-phys/src/hier.rs:153-173`).

- 여백을 포함해 물리 `10:10`, 회로도·P&R `10:20`을 적용한 폭·높이로 preset 방향을 정한다. 명시 `WxH`는 순서를 보존한다. SVG는 짧은 축의 `viewBox`를 양쪽으로 늘려 배경도 같은 좌표로 그린다. 물리의 4% 여백, 단면의 `920 × (108+28n)`도 각각 보존한다(`src/export/svg.rs:56-74,901-920`, `cross_section.rs:50-64`).
- PNG는 여백을 포함한 두 축의 비율 중 작은 값을 zoom으로 쓰고 그 값으로 중심 offset을 다시 계산한다. `Camera::fit_to`의 `1e-4` 하한과 `1e3` 상한은 TUI에 남긴다(`crates/sililand-scene/src/scene.rs:874-894`). 기본 긴 변 4096에서 극단적으로 얇은 장면의 짧은 변은 최소 1픽셀로 잡는다. 명시 크기는 반올림 후 검증한다.
- Light는 흰 배경과 밝은 라벨 바탕, 어두운 선·문자·기호를 함께 적용한다. 배선 RGB `(140,220,160)`, 버스 `(250,200,90)`도 변환한다(`src/schematic/route.rs:18-20`, `raster.rs:199,253,258,266,306-308`). `svg::ink`는 `pub(super)`이고 새 RGB의 불투명도가 바뀔 수 있다(540–544). 레이어 알파를 보존한다. `labels.rs:680-691`의 어두운 배경 선합성은 Light 픽셀 검사에 포함한다.
- 67,108,864픽셀에서 RGBA 하나는 256 MiB다. `tiny-skia` 0.12.0의 `src/pixmap.rs:410-425`가 복사본과 PNG 출력 벡터를 함께 보유한다. 537 MB는 RGBA 두 장의 합이다. `hier.rs:165-172`의 전체 물리 장면, 압축 버퍼가 더해진다. 픽셀 상한의 효과는 출력 버퍼 크기 제한으로 설명한다.

### RK-07. 완료 조건과 명령 이름을 한 가지로 정리한다

계획 163,264의 `O(1)`은 빈 필터에서 전체 rank 벡터를 만들지 않을 때의 선택 준비와 행별 캐시 조회에만 쓴다. 필터 변경은 경로 수에 비례하고 그리기는 보이는 행만 한다. 164의 ‘닫기 또는 clamp’는 **보고서 교체 시 닫기**, 207의 ‘svg 또는 schematic’은 **export 모듈 소유**로 고정한다. 205의 ‘untouched’는 **기존 함수 시그니처와 기본 출력 바이트 유지**로 바꾼다. 243의 시뮬레이션 문구는 **힌트 유무로 시뮬레이션과 verify 결과가 바뀌지 않는다**로 한정한다. 261의 붙여넣기 설명은 일치할 때만 Enter가 이동한다고 적는다(`search.rs:404-423`).

`--cone-dir`는 Export와 Query에서 동일한 뜻이고 `--format json`은 `verify`와 같다. `../silista/src/check.rs:39,76`의 `--json`에 익숙한 사용자를 위해 도움말에 한 예를 둔다. 별칭 `--dir`, `--json`을 추가하면 같은 기능의 조합만 늘어난다.

## 소유권·컴파일 충돌 점검표

### 생성·분해 전수 대조

`crates/`, `src/`, `tests/`, `benches/`에서 이름 뒤 중괄호를 찾고 반환형·선언·`impl`·`Target::Design`과 구조체 갱신 구문을 구분했다. 별도 완전 패턴 분해는 일곱 타입에서 발견되지 않았다. `Graph`의 `Self` 분해는 FK-05에 포함했다.

| 타입 | 실제 생성과 수정 지점 | 담당 |
|---|---|---|
| `Design` | 13곳. 필수 12곳은 `crates/sililand-core/src/ir.rs:551`, `src/schematic/mod.rs:1478`, `benches/sililand_bench.rs:201`, `tests/perf_f1_schematic_netlist.rs:131`, `tests/schematic_layout.rs:201,218,298,809,844,890,992`, `tests/synopsys_schematic.rs:166`이다. `tests/synopsys_tui.rs:221-225`는 기본값 상속이다. | K1A |
| `CellPinMeta` | 11곳. 필수 7곳은 `ir.rs:484,492,500`, `crates/sililand-liberty/src/lib.rs:552`, `tests/synopsys_netlist.rs:77`, `tests/synopsys_schematic.rs:26`, `tests/synopsys_tui.rs:23`이다. Liberty 706과 TUI 34,41,66은 복제·갱신으로 상속한다. | K1A |
| `CellMeta` | `ir.rs:478`, Liberty 591, `tests/synopsys_netlist.rs:96`, `tests/synopsys_schematic.rs:36`, `tests/synopsys_tui.rs:53`의 5곳. 필드 추가 없음. | 변경 없음 |
| `LoadConfig` | 48곳 중 `src/main.rs:389,881`만 완전 초기화다. 46곳은 기본값 상속이다. `given`과 `verilog_options`의 배열 길이도 갱신한다. | K1A |
| `ConeResult` | 명시 타입명 생성 0곳, `src/schematic/cone.rs:89-104`의 `Self` 1곳. `empty`와 옵션 포함 조기 반환을 맞춘다. | K1A → K1B |
| `SearchHit` | `src/tui/search.rs:265,290,313,366` 네 곳 모두 `pin`이 필요하다. | K2 |
| `LefMacro` | `crates/sililand-phys/src/def_lef.rs:114-117` 한 곳은 `..LefMacro::default()`다. 추가 벡터는 자동으로 빈 값이다. | K1A |

### 병렬 단계와 순차 인계

| 단계 | 정적 판정 | 최소 인계 조건 |
|---|---|---|
| Wave 1 K1A ∥ K2 | 현재 문구로 독립 컴파일을 전제할 수 없다. FK-01·05·11 적용 후 동일 HEAD에서 분리 가능하다. | K1A는 `src/tui/mod.rs`, `src/main.rs`, core·phys·Liberty·schematic과 위 필수 생성자만 맡는다. K2는 루트 manifest·lock, TUI 검색·모달·상태·화면·입력, `app/{mod,navigation,overlays}.rs`를 맡는다. K2 테스트는 기존 파서로 설계를 만든다. `tests/synopsys_tui.rs`는 23 대 472 한 줄씩으로 충분하다. |
| Wave 2 K1B ∥ K3 | FK-11의 API를 지키면 파일 교집합은 공집합이다. | K2→K1B는 `src/tui/{view,inspector,palette,input}.rs`, `app/{mod,overlays}.rs`, `tests/tui_bc_analysis.rs`다. K3는 `src/export/`, `src/render/raster.rs`, `src/sta/overlay.rs`, `src/main.rs`, `src/tui/mod.rs` 및 export 테스트를 맡는다. 밝은 라벨 선합성을 수정하면 `src/render/labels.rs`도 K3에 명시한다. K1B는 `src/tui/app/tests.rs` 내부 검증도 맡는다. cone 타입과 엔진은 변경하지 않는다. |
| Wave 3 K4 | K2·K3 통합 후 단독으로 진행한다. | `src/main.rs`는 K1A→K3→K4, `src/tui/mod.rs`도 같은 순서다. `search.rs`는 K2→K4, `src/sta/overlay.rs`는 K3 구현 후 K4가 내부 조회만 재사용한다. `src/lib.rs`, `src/query.rs`, `tests/query_cli.rs`는 K4 소유다. |

### 핀 정보 소비 범위

| 경계 | 읽어야 할 값 |
|---|---|
| 회로도·cone·Inspector·Query | `src/schematic/mod.rs:213-235,570-578`, `cone.rs:297-332`, `src/tui/inspector.rs:342-388,479-493`, `app/overlays.rs:448-457`에 유효 방향·PG·순차 근거를 적용한다. Inspector의 면적·함수·부하(343–355,410–427,1747–1749)는 Liberty만 쓴다. 최상위 포트 방향은 선언값이다. |
| 시뮬레이션·P&R | `src/sim/circuit.rs:190-195,407,456,573,656-657`, `src/tui/sandbox.rs:332`, `src/pnr/netlist.rs:26,54-57`은 기존 포트·Liberty를 유지한다. `P`로 PG를 보여도 cone은 PG를 통과하지 않는다. |
| STA·검증·비교 | `src/sta/overlay.rs:482,1231,1244-1252,1383-1388,1515,1843-1855`, `src/sta/verify.rs:788-798`, `src/schematic/compare.rs:350-376`은 기존 출처를 유지한다. 새 Liberty `test_scan_clock` 표시는 실제 라이브러리 정보이므로 클록 overlay에 반영될 수 있다. 힌트 유무 비교는 동일 Liberty로 한다. |

## 현실적 LOC·분할 재추정

테스트·문서 제외, `rustfmt` 후 추가·교체할 제품 코드 기준의 **추정**이다. Phase J의 계획 core(`docs/PHASE_J_TRUST_P0_PLAN.md:6-9`) 대비 과제에 제시된 실적은 T1 800→1,030, T3 400→475, T2A 1,100→1,872, T2B 850→1,002로 약 1.18–1.70배다. 이번에는 작은 핵심 기능 여럿이 한 트랙에 묶여 있어 먼저 해당 핵심량을 다시 산정했다.

| 트랙 | 산정한 핵심 작업(행) | core N | 예상 비테스트 LOC | 계획 중단선 → 3N | 권고 |
|---|---|---:|---:|---:|---|
| K1A | IR·추론 340, 파서 140, 로드·CLI 170, 회로도·cone 300 | 950 | 1,300–1,620 | 1,950 → 2,850 | 핀·로드 650과 그래프·표시 300을 같은 담당자의 순차 변경으로 분할한다. |
| K2 | 매칭·계층·선택 400, picker·검증·키 300, SPEF 80 | 780 | 1,050–1,330 | 1,560 → 2,340 | 검색과 picker를 별도 검토 단위로 나누고 SPEF는 Inspector 변경에 붙인다. |
| K1B | 상태·갱신 65, 표시 100, 팔레트 85 | 250 | 320–425 | 600 → 750 | 단일 변경. 상단 재배치와 새 키는 제외한다. |
| K3 | 페이지·단면 170, 범위·경로 200, 래스터·색 260, 인자·출력 130 | 760 | 1,040–1,300 | 1,650 → 2,280 | SVG·범위와 PNG·테마를 순차 분리한다. 같은 `main.rs`를 동시에 편집하지 않는다. |
| K4 | 인자·종료 90, 조회·통계 150, DTO·표시 180 | 420 | 550–715 | 1,080 → 1,260 | 기존 탐색을 사용한다. 새 검색기나 두 번째 CLI 문법이 생기면 중단한다. |
| 합계 | 다섯 트랙 | 3,160 | 4,260–5,390 | 6,840 → 9,480 | 다른 트랙의 여유분을 전용하지 않는다. |

3N은 재산정한 중단선이다. 기존 중단선 안에서도 각 예상 상한을 수용하므로 한도 증액 없이 시작할 수 있다. 예상 상한을 넘기면 먼저 새 호환층·문구 표·중복 순회를 덜어낸다. 사용자 데이터 보호와 기존 테스트는 유지한다.

## 일상적인 사용에서 필요한 보호 조건과 제외 범위

`anti-defensive-build` §7에 따라 계획 §2–3을 사용자 행동과 관찰 가능한 결과로 대조했다. §3의 보호 목적은 모두 유지한다. 같은 목적의 검사·상태는 합치고 근거가 없는 규칙은 뺀다.

| 일상적인 입력·조작 | 사용자가 확인할 결과와 판단 |
|---|---|
| 라이브러리 없이 열기, `--infer-pins`, `--lef`, `--lib` 조합 | 기본 방향 유지, 힌트 선택 시에만 배지·화살표·PG 노출. 시뮬레이션·검증 결과 보존을 위해 별도 저장과 출처를 유지한다. `arg(skip)`과 단일값 반복은 help 중복과 위치 인자 흡수를 막는다. FK-02–04대로 처리한다. |
| mux·adder·ICG·스캔 셀 탐색 | 짧은 핀명의 역할 충돌을 피하고 추정으로 생략한 연결을 구별한다. 명시 역할과 문맥이 있는 보조 표만 남긴다. `--infer-pins` 없이도 명시한 reset·scan 제외 필터의 이름 보조 판정은 허용하되 방향·순차 여부는 바꾸지 않는다. |
| 기본 fanin/out, 양방향, `--exclude-clock`, `--exclude-reset`, `--exclude-scan`, `--through-flops`, `--max-depth` | 기본 플롭 정지·PG 제외, 깊이 0·1·무제한, 피드백 종료와 방향별 경계·제외 수를 보존한다. 카운터는 실제 건너뛴 연결 횟수다. 동일 연결의 중복 역할은 한 번 센다. 전체 그래프 추정 플래그와 고정 CSR 개수는 뺀다. |
| Compare 중 팔레트 여섯 명령과 PG 전환 | 회로도에서만 활성화하고 옵션·상태 표시는 한 벌만 둔다. 그래프는 재사용하고 결과와 Inspector만 갱신한다. 이름 200개는 화면용 한도이고 합계와 Query는 전체다. 31자 제한은 열 맞춤용으로만 쓴다. 단축키와 새 모달은 추가하지 않는다. |
| 연속 입력, `*`, `?`, `i_srcmux/U123/`, 닫힌 정규식 편집 | 기존 지연·시간 분할·200개 표시와 다음 한 건 확인을 유지한다. glob은 후보 전체, 일반식은 부분 일치다. 잘못된 정규식은 본문 오류와 0건, Enter 이동 없음으로 처리한다. 계층 버퍼는 필요한 모드에서만 쓴다. |
| Split에서 PT 경로를 붙이고 다른 핀으로 이동 | 정확한 경로에서만 물리 하위 셀을 찾고, 일반 검색의 중복 억제는 유지한다. 핀 선택과 캐시 키를 함께 바꾼다. 별도 붙여넣기 모드는 보류한다. |
| timing 없이 `p`, 경로 필터·반복 이동·보고서 교체 | 경로가 있을 때만 연다. 필터가 비거나 창이 작으면 빈 슬라이스를 그린다. 교체 때 닫고 검증 기록을 새로 잡는다. 행마다 재검증하는 비용과 별도 전체 순위 복사본을 없앤다. |
| SPEF를 붙여 RTL 진입·복귀, layout 단독과 gate 전환 | RTL 하위에서만 접두 경로를 대조한다. 원래 저항 인덱스·정렬로 상위 3개와 전체 건수를 보인다. 기존 경로 키가 있어 별도 필터 캐시와 전체 보기 키는 뺀다. |
| `--fit`, `--scope`, `--path`, `--select`, `--cone-dir`와 필터 조합 | 사용자가 지정한 용지·번호·대상을 지킨다. FK-12의 무효 조합·누락·빈 장면을 쓰기 전에 거절한다. 배경 빈띠와 장식 소실은 실제 잘라내기에서 발생한다. 경고 전용 복제 장면은 뺀다. |
| `-o` PNG, 큰 데이터나 잘못된 단위·치수 | 형식·테마·단면·gzip·`--dpi` 거절 조건을 유지한다. 150 dpi는 mm 환산에만 적용한다. px 명시와 기본 4096에서는 dpi가 치수를 바꾸지 않는다고 help에 적는다. 축 16,384·면적 67,108,864 제한은 할당 전에 검사한다. 생성한 `.png`는 감시에서 제외한다. |
| 스크립트에서 Query 모드 누락·중복·물리 입력, 검색 제한 변경 | 필수 단일 모드와 `--format`, 공통 로더를 유지한다. 검색만 기본 200개, `--limit 0`은 전체다. 잘못된 입력과 미발견은 종료 코드로 구별한다. 중복 별칭과 별도 필터 파서를 뺀다. |

계획 258–269의 제외 범위는 타당하다. 잘라도 기존 좌표의 빈 공간과 긴 화면비는 남고, SPEF는 전량 로드된다. 계층을 넘는 cone, Compare gate 검색, TUI `e`의 추가 설정, PNG의 단면·Plotter·추가 글꼴은 이 단계에서 다루지 않는다. 이 결과를 사용 설명에 구체적으로 남기고 성능·정확도 보장은 측정한 범위로 한정한다.

## 누락된 게이트/계약

다음은 계획 273–289에 **추가할 인수 조건**이다. 체크박스는 구현 후 검증용이다.

### K1A

- [ ] 동일 Liberty에서 `load_inner(true).0 == load_inner(false).0`을 reset·scan·bus·bank가 있는 예로 검사한다. 두 새 비트만 다른 값의 불일치, sidecar 유무에 따른 원본 포트·라이브러리 불변, LEF의 방향 없는 핀·명시 INOUT·TRISTATE·PORT 0/2개·중복·대체 버스 구분자를 넣는다.
- [ ] Yosys의 동명 모듈 다중 서명과 위치 연결, 선언과 추정이 충돌하는 핀, LEF 역할만 유효한 핀을 검사한다. 기본 회귀는 `tests/synopsys_netlist.rs:335-352`, `tests/synopsys_schematic.rs:455-468`에서 유지한다.
- [ ] 모든 하위 명령의 clap 정의를 검사하고 help에서 `--lef`와 `--infer-pins`의 허용 위치와 등록 횟수를 센다. `tests/cli_validation.rs:94-135`는 노출 여부, 488–533은 다른 플래그의 횟수를 본다. FK-04의 각 경우에 실제 로드·거절, `--lef a.lef --lef b.lef top.vg`, DEF와 RTL의 동일 LEF 사용, RTL 변경 후 재로드까지 추가한다.
- [ ] 양방향 seed와 인스턴스 seed에서 clock·reset·scan이 데이터와 같은 망을 쓸 때 정상 경로는 남는다. 방문하지 않은 추론 핀은 결과 배지를 바꾸지 않는다. assign 연쇄·플롭 순환·짧은 우회 경로·옵션 순서 변경을 `tests/logic_cone.rs:257-331` 및 `tests/perf_f1_schematic_netlist.rs:232,301,359`와 대조한다.

### K2

- [ ] 기존 `src/tui/search.rs:533-749`의 단계별 진행·재귀·취소 테스트와 `tests/tui_integration.rs:569-581`의 `inst : module`을 보존한다. 일반 검색 비용은 `tests/perf_g4_search.rs:53,79,94,116` 및 `tests/perf_f5a_tui.rs:203`으로 비교한다. `/`가 검색창을 여는 키이므로 실제 키 입력 `//pat/`과 검색창 안의 `/pat/`을 구별한다. 열린 식, 잘못된 식, 수정, Enter, glob의 시작·끝 고정, 계층 버퍼 복귀, 선두 top, 이스케이프·비트·물리 구분자를 검사한다.
- [ ] 같은 객체에서 `Q → D → 핀 없는 선택`을 각각 그려 강조와 상태가 바뀌는지 확인한다. 실제 계층과 평탄화 PT 경로, layout 단독·Split의 하위 셀, 기존 일반 검색을 함께 검사한다. 물리 핀 이름만 있는 결과에 검증 완료 표시를 붙이지 않는다.
- [ ] Picker는 `centered`가 100×24를 실제 크기로 줄인다(`src/tui/modals.rs:265-272`). 60×12와 본문 0행에서 테두리·필터·범례를 뺀 높이로 스크롤한다. 좁을 때 순위·보고서 번호·slack·판정·검증 결과를 먼저 보인다. 공백 토큰 AND, `#N`, 순위와 보고서 번호 불일치, PageUp·PageDown·Home·End·반복·Ctrl 이동, Esc, 미방문 표시, 같은 경로 재방문, 경로 수 감소·증가와 설계 교체를 검사한다.
- [ ] 도움말은 일반 53→54행, Lab은 M을 더해 54→55행이다(`src/tui/modals.rs:33-87,189-199`). `{ / }` 바로 아래에 `p`를 넣으면 80×24의 End에서 내부 22행의 시작 인덱스가 일반 32(B/F), Lab 33(P)이다. `tests/tui_cone_compare.rs:364-391`과 `tests/tui_lab.rs:634-648`의 작은 화면 단언은 유지한다.

| 도움말 테스트 | 바꿀 값 |
|---|---|
| `tests/tui_lab.rs:616,632,653,657` | Lab 높이 56→57, 첫·끝 행 차 53→54. 일반 높이 55→56, 차 52→53. 테스트 이름과 주석도 동기화한다. |
| `tests/tui_labels.rs:128-143` | 55→56, 52→53 |
| `tests/tui_sta.rs:604,614-617` | 55→56, `p`를 `pg+3`에 확인하고 `x`는 `pg+4`, 마지막 검색 행은 `> pg+4`로 검사한다. |
| `tests/tui_spef_rc.rs:508` | 55→56 |
| `tests/tui_drc.rs:476,480` | 높이 55→56과 수집 범위 `0..56`을 함께 바꾼다. |
| `tests/synopsys_tui.rs:472` | 55→56. K1A의 필수 변경은 23행뿐이다. |

- [ ] SPEF는 `src/tui/inspector.rs:624-640,860-864,1504-1524`의 개요 분기에서만 `design.is_some() && !inspect_gate() && !path.0.is_empty()`를 검사한다. 선택한 Net·Port·PhysicalNet은 개별 조회를 유지한다. `src/tui/app/mod.rs:759-760,805-826`의 인스턴스 이름을 각각 얻는다. 합친 문자열을 다시 쪼개면 `u_dec\/x`가 깨진다.
- [ ] SPEF 이름은 `cuts(divider)` 뒤에 각 조각을 `unescape_def`하고 RTL의 `plain`과 비교한다. 마지막 조각 다음에도 구분자가 있어야 한다. `u_alu/n1`, `u_dec\/x/n1`은 해당 부모에서 보인다. 동명 최상위 망 `u_alu`와 `u_alu_2/n1`은 제외한다. `enumerate` 후 필터해 원래 인덱스로 `net_has_res`를 읽고, 처음 3개만 저장하되 끝까지 세어 0·1·4건을 확인한다(`crates/sililand-spef/src/lib.rs:185-186,272-302,548-558`). `InspectorKey`에 경로가 이미 있다(213–235). 진입·복귀, 최상위·gate·layout 원문은 `tests/tui_spef_rc.rs:453-475`, `tests/trust_p0_tui.rs:321-329`와 비교한다.

### K1B

- [ ] 내부 `cone_graphs` 재사용은 통합 테스트에 공개 필드를 추가하지 말고 `src/tui/app/tests.rs:999-1023` 옆에서 검증한다. 이 파일도 K1B에 배정한다. 동일 그래프·레이아웃 조회 유지, `overlay_gen` 변경, 결과 0건·옵션 원복에서 낡은 경계 및 색 제거를 검사한다. Compare 양쪽 활성, gate 단독, 다시 Split에서 `tests/tui_cone_compare.rs:209-249,520-557`, `tests/l1_cone_compare_e2e.rs:262-304`의 독립성과 1:N 강조를 보존한다.
- [ ] `P:PG`와 추론 배지는 보이는 설계 기준으로만 갱신한다. 80×24 Lab Split의 HUD는 현재 배치 계산상 10행, 최소 9행이다. 상단과 푸터를 늘리지 않고 수업 카드·진도·검증 배지까지 확인한다(`tests/l3_lab_e2e.rs:190-197,459-468`의 Lab 3·10, `tests/trust_p0_tui.rs:226-237`). `tests/a3_palette_lab.rs:318`의 `top("cone")`, FK-10의 Lesson 5 마지막 항목과 깊이 증가·감소·0·All을 함께 확인한다.

### K3

- [ ] `a4`, `a3`, `letter`의 auto·portrait·landscape, 명시 mm·px, 물리·회로도·단면 모두 페이지 비율과 배경 끝을 검사한다. `tests/render_export.rs:346-352`의 기본 바이트 비교, `tests/d2_export_tui_cli.rs:134,172-223,403-411`, `tests/gzip_io.rs:456-459`의 기존 거절·출력 계약을 보존한다.
- [ ] 각 레이어의 소유자와 장식을 검사하는 작은 장면에 선두 무소유 항목·빈 assign·단독 포트·경계 seed·배선 없는 망을 넣는다. 보고서 순서가 slack 순서와 다른 입력에서 경고·배너·화살표까지 확인한다. 일부 단계 제외와 실제 미해석 단계는 구분한다.
- [ ] PNG는 매직 바이트와 실제 치수 외에 803×601, mm 반올림, 비유한 값·0·폭만 초과·면적만 초과, 두 한도와 같은 값, 거대·가느다란 장면에서 양 끝 포함 여부를 검사한다. 큰 크기는 계산 함수에서 검증한다. Dark·Light에서 글자·배선·핀·라벨을 배경 픽셀과 비교한다. 거절 조합마다 출력 경로 부재와 기존 파일 보존을 각각 확인한다.
- [ ] `src/tui/mod.rs:1285-1289,1455-1479`는 파일 이름의 소문자 **접미사**를 검사한다. 계획 221의 `"png"`를 `".png"`로 고쳐 `a.PNG`는 제외하고 `fooapng`와 실제 소스가 포함된 rename은 감지한다.

### K4

- [ ] `search_design`은 `App` 없이 K2와 같은 순회·매칭·오류를 쓴다. `None`은 전체, CLI 0도 `None`으로 변환한다. 기본 200개가 전체 순회 결과의 같은 접두 목록인지 확인한다. `HierarchyPath(pub Vec<InstanceId>)`에는 표시 구현이 없다(`crates/sililand-core/src/ir.rs:333-345`). top에서 ID를 한 단계씩 풀어 구분자를 이스케이프한 경로와 실제 leaf 이름, 객체 종류, 선택 핀을 직렬화한다. 화면용 `label`을 파싱하지 않는다.
- [ ] `--info`는 FK-13의 정확한 대상을 찾고 `declared/liberty/lef/inferred/unknown`을 구분한다. `--stats`에서 `pins`는 해당 모듈의 인스턴스 연결 항목 수, `seq_count`는 유효 순차 인스턴스 수, `seq_inferred_count`는 그중 추정 수로 정의할 것을 권한다. 하위 모듈 히스토그램은 이름순, `total_modules`는 설계 전체로 고정한다. `both`는 방향별 깊이·경계·제외 수를 보존하고 집합은 이름과 안정적인 보조 키로 정렬한다. 두 프로세스에서 출력 바이트가 같아야 한다.
- [ ] `src/main.rs:856-865,914-926`처럼 Query 진입부에서 성공·미발견·오류를 분기한다. 검색 0건은 0, cone/info 미발견은 1, 잘못된 정규식·인자·물리 파일·로드·출력 실패는 2다. `main`까지 `?`로 전파하면 일반 실패 코드 1이 된다. stdout 쓰기 결과도 받아서 처리하고 진단은 stderr로 보낸다. JSON stdout에 진행 문구를 섞지 않는다.

### 통합·릴리스

- [ ] 계획 12,277,283의 clippy 명령에 인자 구분자 `--`를 넣는다(`.github/workflows/ci.yml:47,53`). `cargo fmt --all -- --check`, `cargo clippy --workspace --locked --all-targets -- -D warnings`, `cargo test --workspace --locked`, `cargo bench --workspace --locked --no-run`, netlist·timing 각각의 `cargo check --locked --no-default-features`를 분리 브랜치와 통합본에서 돌린다. Windows의 `RUSTC_WRAPPER`는 비운다.
- [ ] `cargo package --locked --offline --list`에서 계획서와 검토서를 모두 제외한다(`Cargo.toml:61-62`). 외부 튜플 집합 차집합 양방향 0, 총 362개, 루트 의존선 한 개 외 lock 변경 없음, `unsafe`·비공개 정보 유입 0을 확인한다. 공개·합성 픽스처만 쓰고 GPL 소스 비참조 원칙을 유지한다.
- [ ] `../silista/Cargo.toml:8-13`은 다섯 라이브러리를 상대 경로로 참조한다. 분리 worktree에서는 원래 checkout을 보고도 통과할 수 있다. 먼저 metadata의 실제 경로가 검증할 통합본인지 확인한다. `../silista/Cargo.lock:258-301`은 0.11.0을 고정한다. 현재 버전에서 `cargo test --locked` 13건과 `cargo clippy --locked --all-targets -- -D warnings`를 확인한다. 경로 의존 패키지를 0.12.0으로 올리는 릴리스에는 소비자 lock 정합 작업과 재검증을 별도로 배정한다.

## 검토 시 실행한 확인

**정적 검토 범위** 두 저장소에서 `git rev-parse HEAD`, `git status`, `git grep -nE`와 행 단위 원문 대조를 사용했다. Phase J 계획과 커밋의 변경 통계도 대조했다. 대상 초안은 HEAD에 포함되지 않은 파일이다. 검토한 파일의 SHA-256은 `46FE4232E592A139400D1B5B07D36D4DDB9FE934B096919E87E936612D40054A`다.

| 확인 | 실제 관찰과 한계 |
|---|---|
| Cargo 기준 | `RUSTC_WRAPPER`를 비우고 두 저장소에서 `cargo metadata --locked --offline --format-version 1`이 성공했다. 현재 sililand lock의 전체 패키지는 362개, 외부 항목은 352개, 고유 `(name, version, source)`도 352개다. `git diff --exit-code HEAD -- Cargo.toml Cargo.lock`은 차이 없음이다. |
| TK-D2 | `Cargo.lock:2136-2162,2360-2390`에 `regex 1.13.2`, `regex-automata 0.4.19`, `regex-syntax 0.8.12`와 필요한 하위 패키지가 있다. `cargo tree --locked --offline -i regex -e normal`의 현재 일반 의존 경로는 비었다. build에는 `sv-parser-syntaxtree 0.13.5`, dev에는 `criterion 0.5.1`이 있다. `Cargo.toml:2`의 resolver 3은 build 기능을 일반 대상과 분리한다. 루트 `default-features=false`, `std,perf`는 기존 외부 집합으로 구성 가능하다. 일반 바이너리에는 엔진 코드가 새로 들어간다. 변경 후 일반·테스트별 `cargo tree -e features`와 release 크기 차이를 비교한다. |
| 정규식 API | 로컬 잠금 버전의 `regex/src/builders.rs:87-94,1463,1492`, `regex/src/regex/bytes.rs:151,164`, `regex-syntax/src/hir/translate.rs:1103-1126`을 확인했다. bytes + `unicode(false)`는 UTF-8이 아닌 바이트도 받을 수 있고 대소문자 무시는 ASCII 기준이다. `[^a]`에 B와 `0xFF`는 일치하고 A는 제외되는지, `\d`, `\w`, `\s`와 대문자 부정형, 이스케이프한 슬래시가 보존되는지 새 구성에서 테스트한다. |
| TK-D4 | `cargo tree --locked --offline -i tiny-skia -e features --depth 2`로 기본 `png-format` 활성화를 확인했다. `Cargo.toml:40,94`, `Cargo.lock:1810-1811,2839-2851`의 `tiny-skia 0.12.0`과 `png 0.18.1` 조합이다. 기능 활성화는 tree에서 확인할 수 있다. `tests/doc_assets.rs:150-157`이 이미 `Pixmap::encode_png()`를 호출한다. |
| 타입 크기 | `rustc 1.99.1`, `x86_64-pc-windows-msvc`에서 기존 release 메타데이터와 표준입력으로 `size_of`를 대조했다. `--emit=metadata=-`와 길이가 다른 배열의 컴파일러 진단으로 읽은 값이다. 기존 `CellPinMeta` 72 B, 같은 필드에 bool 두 개를 추가한 모형도 72 B다. `Port` 80 B, `Instance` 112 B, `PortConn` 80 B는 필드 변경이 없어 증가량 0이다. `Design`은 현재 80 B, 선택적 Arc 한 개 추가 시 88 B 예상이다. 힌트 본체의 힙은 별도다. Rust 레이아웃은 대상과 컴파일러에 따라 달라져 실제 변경 후 동일 대상에서 다시 비교해야 한다. |
| 소비자 | `../silista/src/main.rs:25-61`은 보고서 `summary/diff/explain/hotspots/check`를 제공한다. `../silista/src/check.rs:9-14`는 IR에서 `Module`, `PortDir`를 직접 가져오며 새 필드가 필요한 초기화나 Query와 같은 설계 탐색 명령은 찾지 못했다. 성공 0·처리 오류 1·diff 기준 위반 2의 의미는 sililand와 다르다. lock 항목은 45개, 테스트 선언은 13개다. |

이번 검토에서는 계획을 구현하거나 의존성을 변경하지 않았다. 새 기능 조합의 오프라인 빌드, 브랜치별 컴파일·병합, 테스트·벤치·화면 렌더링·메모리 측정은 실행하지 않았다. 병렬 가능성, 수치 예측과 체크리스트는 코드 대조에 따른 판단이며 실제 통과 결과는 구현 단계에서 기록해야 한다.
