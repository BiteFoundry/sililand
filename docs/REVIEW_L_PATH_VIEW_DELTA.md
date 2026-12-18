# Phase L 경로 뷰 구현 계획 v2.0 변경점 재검토

**판정 — 소폭 수정 후 착수 가능 · DFL 10건 · DRL 3건**

두 병렬 구간 모두 계획상 파일 교집합은 0개다. 분기 순서와 다섯 정책은 유지해도 된다. 먼저 Prep 0의 `BitKey::net` 가시성, Prep 1의 미사용 상태, L2의 실패 반환형을 바로잡는다. 나머지는 각 트랙의 입력·출력 조건을 v2.1에 명시하면 별도 재검수 없이 착수할 수 있다.

- `sililand` v0.12.0 `407e9d8ab903a97a92a2496e0bccd98727331191`, 소비자 `silista` `5b675dfe5ba557a2fb120f4e18715adbec78c13b` 기준이다.
- `v1`은 보관본 `PHASE_L_PATH_VIEW_PLAN_v1.md` 275행, `v2`는 `docs/PHASE_L_PATH_VIEW_PLAN.md` 310행, `검토`는 `docs/REVIEW_L_PATH_VIEW.md`의 행 번호다.
- SHA-256은 v1 `C099000F0EE74A79B7414D8AAF39D678473B820102E1D863309C99BAC24B5540`, v2 `A71584AB6AC111A7E3C48575843367BB1E366064DB9F66FF550C2EFDB15C6209`로 지정값과 일치한다.
- `git diff --no-index -U0` 31개 구간의 추가 233행·삭제 198행을 양쪽 원문과 대조했다. `git grep`과 소스 판독으로 검토했다. 구현 전 계획이므로 빌드·Clippy·테스트·벤치마크는 실행하지 않았다. 코드와 테스트 변경은 각각 0행이다.

## 필수 수정

### DFL-01. Prep 0에서 기존 호출자가 쓰는 메서드까지 공개한다

`v2:41,87,105-106`의 공개 목록에는 `net()`이 빠졌다. 지금은 비공개다(`src/schematic/mod.rs:1035-1040`). 그대로 옮기면 assign 분할과 그룹 조회가 막힌다(`src/schematic/mod.rs:289,1258`). `:1385-1415`는 선택 테스트다. 겹침 비교는 `:1440-1446`의 테스트 안에만 있다.

**수정** core에 `pub mod bit`, `pub fn net(self) -> NetId`, 같은 망의 Whole과 닫힌 구간을 비교하는 `pub fn overlaps`를 둔다. `order/select/declared`는 내부에 남긴다. 루트의 `Net` import는 이동 후 테스트에서만 쓰므로 `src/schematic/mod.rs:27-30,1353-1374`의 테스트 모듈로 옮긴다.

### DFL-02. 빈 키와 비트 선택을 끝까지 구별한다

`v2:105,129-130,158-160,196-197,209`대로 빈 벡터를 곧바로 교차하면 스칼라·전체 버스가 사라진다. 기존 `bit_keys`의 빈 결과는 전체 망을 뜻하고 범위 밖 선택도 `select`에서 `Whole`이 될 수 있다(`src/schematic/mod.rs:69-75,1051-1059,1134-1168`). 또 `--select instr[28]`은 포트 ID로 축약되고 현재 cone은 그 포트의 모든 비트에서 출발한다(`src/sta/overlay.rs:269-297`, `src/schematic/cone.rs:577-586,647-649`, `fixtures/synopsys/alu_syn.vg:17,38-43`).

**수정** 정렬·중복 제거한 전체 연결을 해석하고 빈 키는 각 `Whole(n)`으로 펼친 뒤 교차한다(`src/schematic/cone.rs:378-385`). 외부 이름은 `u_rf/regs[0][0]` 그대로 먼저 찾고 선언 밖·없는 선택은 `None`으로 둔다(`fixtures/synopsys/alu_syn.vg:29,49,54`). 비트를 지정한 cone은 `select_expr`에서 얻은 키로 시작 그룹을 좁히고 방문 범위도 `layout_subset`까지 넘긴다. 기존 공개 cone API는 유지한다.

### DFL-03. Prep 1에서 아직 읽지 않는 상태를 만들지 않는다

`v2:68-72,91,181-184,223,234,294-295`에서 `rtl_report/gate_report/show_cut`의 첫 소비자는 L4다. 외부에 공개되지 않은 `SpiceState`의 필드를 초기화만 하면 일반 라이브러리 타깃에서 `dead_code`가 `-D warnings`에 걸린다. `Debug` 파생이나 테스트에서만 읽는 방법으로는 해결되지 않는다. `app`과 `sidecar`는 형제여서 비공개 `set_spice`도 호출할 수 없다(`src/tui/mod.rs:4-5,18`, `src/tui/sidecar.rs:208-217`).

**수정** L4의 `spice_lines()` 중 덱 제목·설계별 매칭 수를 보여 주는 부분만 Prep 1로 당겨 `src/tui/inspector.rs:247-258`을 순차 인계한다. `show_cut`은 첫 표시·토글이 생기는 L4에서 넣는다. `set_spice`는 `pub(in crate::tui)`로 열고 상태는 app 내부 도우미로 읽는다. `App.spice`를 형제에 직접 노출하면 `SpiceState`의 가시성도 맞춘다.

### DFL-04. 두 배치 함수의 실패 표현과 실제 호출을 통일한다

`v2:154,156,161-164,199,231`의 `Option<CompactLayout>`은 장면 없이 `meta.exceeded_limit=true`를 반환할 수 없다. `Pin.bit_keys`는 메서드이고 저장 필드는 `keys`다. `BitGroups::new`도 인자가 두 개다(`src/schematic/mod.rs:51-76,307-310,1193-1197`).

**수정** 두 함수 모두 `Result<CompactLayout, CompactError>`로 두고 `Empty`와 `TooLarge`를 실패 이유로만 사용한다. `exceeded_limit`은 뺀다. 로컬 `Pin.nets/keys`로 `BitGroups::new(m, split.copied())`를 호출한다. 실패 시 CLI는 파일 생성 전 종료하고 TUI는 해당 pane만 미매칭이면 Full, 초과면 요약과 사유를 보인다.

### DFL-05. 설계 망 비트와 Liberty 핀 번호를 분리한다

`v2:128-130,150-151`에서 `pin[k]`의 `k`를 신호 인덱스로 쓰면 `D[1:0]`에 연결한 `instr[29:28]`에서 `D[28]`을 찾는다. `bit_keys`는 연접 순서를 정렬·병합한다(`src/schematic/mod.rs:1113-1133`). PG도 OR하면 한 멤버만 전원이어도 핀 전체가 사라진다(`crates/sililand-core/src/ir.rs:525-541`, `src/schematic/mod.rs:220-248`, `src/schematic/cone.rs:413-416,776-779`).

**수정** 원래 `PortConn.expr`과 형식 핀 범위로 대응이 확인된 멤버의 용량만 한 번 더한다. 대응 불명은 기존 `None`을 쓴다. 형식 핀을 zip한 후에도 실제 노드의 RC 집합이 해당 설계 비트와 맞아야 포함한다. 버스 전체 PG는 비어 있지 않고 모두 PG일 때만 인정하고, 혼합 버스는 확인된 PG 비트만 뺀다.

### DFL-06. 미평가 C에 다섯 번째 판정과 수치 순위를 붙이지 않는다

v1:106의 네 판정에 `v2:133`이 `CapStatus::Unvalued`를 추가했다. `v2:124,129,132-138,209,282`에는 이미 원소 값과 미평가 여부가 있다. 미완성 합계로 `S-D`를 계산하면 과소 추출 상위에 잘못 올라간다(`검토:71,262`).

**수정** 비교 가능한 행만 네 상태와 수치 정렬에 넣는다. 미평가 C의 출처는 남기고 합계·차이·판정은 `null`/`-`로 둔다. 저항만 남는 행도 같은 방식으로 표시한다. 어댑터에서 `net_has_res(i)`를 한 번 적용해 `total_res_ohm: Option<f64>`로 전달하고 중복 `has_res`는 뺀다(`crates/sililand-spef/src/lib.rs:183-187`).

### DFL-07. 기타 카드의 구성원을 다음 요약 호출에 전달한다

`v2:166-174,218,231`의 `Other(Vec<SmolStr>)`는 접두사·셀 종류·실제 인스턴스의 구별을 잃는다. 25개 이상 그룹에서 접두사 둘 이상을 합친 기타 카드가 500셀을 넘으면 단일 `active_prefix: Option<&str>`로 재진입할 수 없다. 실제 인스턴스 카드에도 필수 `key`를 채울 변형이 없다(`crates/sililand-core/src/ir.rs:127-134,415-423`).

**수정** 실카드는 `Instance(InstanceId)`로 식별하고 중복 `drill_inst`는 생략한다. 기타는 원래 그룹 키 또는 멤버 ID를 보존한다. 스택에서 구한 대상 ID 집합과 현재 깊이를 다음 요약에 넘겨 같은 범위를 다시 열지 않게 한다. 더 나눌 수 없으면 500셀을 넘어도 subset을 연다.

### DFL-08. 좌표 유지와 compact에서 같은 SPICE 문맥을 남긴다

`v2:193,198,202-203`에서 crop만 `excluded_ports`를 빼므로 좌표 옵션을 바꾸면 경계 포트까지 사라진다. 또 `All`에는 `Subset`이 없어 단독 `--spice`에서 `Subset::finish`를 부를 수 없다(`src/main.rs:966-985,1033-1035`, `src/export/scope.rs:21-35,99-108`).

**수정** 두 경로에서 켜진 문맥은 동일한 cut의 드라이버·부하·포트만 남긴다. `filter`는 명시적 비전체 crop에서만, `finish`는 실제 subset에만 쓴다. `All`과 TUI 저장에서는 배지를 기존 bounds 안에 두거나 `Scene::push`로 반영한다(`crates/sililand-scene/src/scene.rs:639-653`, `src/export/svg.rs:1063-1068`).

### DFL-09. 초점 전환과 경로 선택의 표시 조건을 분리한다

`v2:217-224,238-240`의 `self.show_timing`은 `App` 필드가 아니다. 기존 `Needs::Paths`는 물리 단독 화면에서도 참이다(`src/tui/app/mod.rs:285-293`, `src/tui/palette.rs:103-108,193-195`, `tests/cli_validation.rs:710`). v1:175의 초점 저장 위치도 v2에는 enum 선언만 남았다.

**수정** `App`에 요청 초점을 보존하고 실제 적용 여부는 pane 메타에서 읽는다. 새 집중 명령만 `any_schematic_shown()`과 결합한다. 다시 그릴 때는 `sta.show_timing`을 전달하고, 사용자가 경로를 바꾸면 기존대로 표시를 켠다(`src/tui/app/overlays.rs:290-305,437-445`, `src/tui/sta_state.rs:426-447`, `tests/tui_sta.rs:432-443`).

### DFL-10. 파일 도착과 카드 전환 때 화면·Inspector를 함께 갱신한다

`v2:224,230,234-235`는 경로가 정상 도착할 때의 요약 갱신과 카드 A→B의 캐시 무효화를 빠뜨렸다. 요약은 `redraw_pane_slot`을 건너뛰며 두 합성 카드 모두 `selected=None`이다. 스크롤만 초기화하면 이전 통계가 재사용된다(`src/tui/sta_state.rs:219-241`, `src/tui/app/overlays.rs:213-219`, `src/tui/inspector.rs:215-242`).

**수정** `set_sta/merge_timing` 성공 시에도 활성 Path와 요약을 갱신한다. 덱 도착·SPEF 교체 시 설계별 보고서와 해당 슬롯을 갱신하고 `set_compare`로 Gate를 교체하면 새 top에 다시 묶는다. 초점·카드 변경 시 `bump_inspector_overlay()`를 호출한다. 새 카드만 스크롤·미리보기를 초기화한다(`src/tui/app/overlays.rs:55-70`, `src/tui/app/navigation.rs:37-52`).

## 기존 25개 항목의 반영 여부

**해결 9건 · 부분 해결 16건 · 미해결 0건**이다. `해결`은 계획에서 필요한 조건과 결과가 일치한다는 뜻이다. 정책은 채택 조건까지, 구현 항목은 후속 트랙에서 그대로 호출할 수 있는지까지 판정했다.

| 항목 | 판정 | v2 근거와 남은 차이 |
|---|---|---|
| FL-01 | 부분 해결 | `v2:68-72,91,118,181-184,217-219`에 전체 리터럴·Debug·pane 도우미·재공개가 들어갔다. 선행 커밋의 미사용 필드는 DFL-03. `src/tui/app/pane.rs:11-26,93-104` |
| FL-02 | 부분 해결 | `v2:90,164,220`의 9인자 진입점과 pane별 cut은 맞다. visible 소유자만 DFL-09대로 고친다. `src/sta/overlay.rs:356-401`, `src/tui/app/overlays.rs:290-305` |
| FL-03 | 해결 | `v2:118-125,263,282,306`에 첫 행·연속행·중첩 범위·단위·위치 제외·양쪽 gzip 종료가 명시됐다. `crates/sililand-core/src/io.rs:34,104-112,245-249` |
| FL-04 | 부분 해결 | `v2:105,129-130,158-163,196-197,264`에서 전체 식을 먼저 읽는다. 빈 키·엄격한 선택·cone 시작 비트는 DFL-01·02. `src/schematic/mod.rs:1051-1059,1134-1139`, `src/schematic/cone.rs:111-122` |
| FL-05 | 부분 해결 | `v2:127-130,265,306`에 X 동률, 형식 핀·외부 노드, 전원 제외, R 합집합 후 C 집계와 포트만 상쇄하는 V/I가 들어갔다. 재배선과 핀별 용량은 DFL-05. `fixtures/synopsys/alu_syn.vg:54-70` |
| FL-06 | 부분 해결 | `v2:131-142,266,306`의 정확 조회·0.5 fF·허용 오차·저항·출처는 맞다. 미평가값의 비교·정렬은 DFL-06. `crates/sililand-spef/src/lib.rs:178-187,200-234` |
| FL-07 | 부분 해결 | `v2:154-155,163,267`의 tie-off 선판정과 원본 ID 복원 순서는 맞다. 실제 필드와 생성자 인자는 DFL-04. `src/schematic/mod.rs:253-275,307-310,848-855` |
| FL-08 | 해결 | `v2:155-160,267-268,307`에서 순서 있는 방문과 상자 중복 제거, 양쪽 핀·assign, 고정 y, 마지막 채널, 부하 병합·생략 수를 분리했다. `fixtures/synopsys/alu_timing.rpt:35-53`, `src/schematic/route.rs:81-103,161-178` |
| FL-09 | 해결 | `v2:170-174,269,307`에서 카드 확정 뒤 쌍별로 센다. 카운터의 Rust 타입은 `[[u32; 32]; 32]`다. 2·3개 그룹의 연결을 보존하고 동질 반복을 먼저 처리한다. `src/schematic/mod.rs:557-564,1358-1364,1452-1484,1502-1515` |
| FL-10 | 부분 해결 | `v2:166-174,217-218,229-232,272`에 subset·클릭·복귀·검색이 들어갔다. 기타 재진입과 카드 갱신은 DFL-07·10. `src/tui/app/navigation.rs:576-605,608-645`, `src/tui/search.rs:806-819` |
| FL-11 | 부분 해결 | `v2:191-204,308`에서 전체 배치를 분기 뒤로 옮기고 입력 경로를 보호한다. 초과 반환·crop 포트·All 마무리는 DFL-04·08. `src/main.rs:768-776,963-985,1033-1035` |
| FL-12 | 해결 | `v2:192,205-209,308`에 다섯 모드, 역방향 limit 충돌, timing 요구, 파일 순서, coverage·중첩 정렬·원래 요청명·종료 코드가 있다. `src/main.rs:192-225,1803-1810,1847-1882`, `src/query.rs:411-439` |
| FL-13 | 부분 해결 | `v2:169,173,183,223-224,228,234,250`에서 RTL/Gate 분석과 reload·spinner를 분리했다. 정상 STA 도착·Gate 교체는 DFL-10. `src/tui/app/mod.rs:858-881,901-952`, `src/tui/sta_state.rs:219-241` |
| FL-14 | 부분 해결 | `v2:217-228,238-240,309`에 pane별 맞춤·고정 cone·Esc·저장 규칙이 있다. 새 명령의 실행 조건은 DFL-09. `src/tui/app/navigation.rs:6-28,343-355,390-397,672-710`, `src/tui/app/pane.rs:31-38,120-122` |
| RL-01 | 해결 | `v2:303-304`에서 두 규모의 최초·재사용 측정과 일반 CI의 호출 수·노드 수를 구분했다. 이름 해석을 재면 최초 색인 비용도 들어간다. `src/sta/overlay.rs:1384-1407` |
| RL-02 | 부분 해결 | `v2:149-151,307`의 정확 일치 우선과 혼합 방향 추론 제외는 맞다. PG 역할 OR와 혼합 핀 보존은 충돌한다. DFL-05. `src/tui/mod.rs:183-217,266-276`, `tests/pin_infer_cone.rs:1183-1186,1210-1230` |
| RL-03 | 부분 해결 | `v2:140-141,230,233-235,309`에 단일 슬롯·바탕 가시성·줄바꿈 순서가 있다. 선택 없는 카드 간 전환은 DFL-10. `src/tui/analysis.rs:531-555`, `src/tui/inspector.rs:187-201,215-258` |
| RL-04 | 해결 | `v2:94,237-241,273,309`의 6개 파일 7건 수정·4건 유지와 등록 순서가 맞다. `src/tui/modals.rs:42-100,340-367`, `src/tui/palette.rs:177-228,331-342` |
| RL-05 | 부분 해결 | `v2:249-254,310`이 LEF·경로 번호·watch·건수·예제를 고쳤다. 현행판과 개발판 구분, 존재하지 않는 배지 지시는 DRL-02. `README.md:1-5,192,276,375-385` |
| RL-06 | 부분 해결 | `v2:118,278-285,303-304`에서 범위와 측정 구간을 좁혔다. `v2:29,204,274`의 지연 제거·모든 실패·일괄 종료 코드 단정은 DRL-02. `src/main.rs:727-732,1063-1080` |
| TL-D1 | 해결 | A. `v2:28,89,113-116,141,209`의 새 로컬 crate와 루트 어댑터·직렬화 분리가 맞다. `Cargo.toml:1-24,72-82`, `scripts/sync-version.mjs:43-79` |
| TL-D2 | 부분 해결 | A. `v2:29,193-204`의 compact 기본값과 좌표 유지 선택은 일치한다. 실패와 문맥의 동등성은 DFL-04·08. `src/export/scope.rs:38-82` |
| TL-D3 | 해결 | A. `v2:30,226,238-241`은 Full에서 Path → 활성 Cone → 매칭 SPICE 중 하나를 고르고 재입력하면 Full이다. `src/tui/input.rs:149-196,231-244,311-312` |
| TL-D4 | 부분 해결 | 수정 A. `v2:31,170-171,231,270`에서 500은 재요약 기준이다. 기타 카드의 다음 범위만 DFL-07대로 보완한다. `src/tui/app/mod.rs:216-220` |
| TL-D5 | 해결 | A. `v2:32,149-152,192,201-209,249-254`에 비동기 입력·export·query·K 정리 3건·버전 유지가 반영됐다. `Cargo.toml:6`, `src/main.rs:70-111,339-375,1365-1381` |

## 병렬 작업과 함수 계약

### 단독·병합 경계

| 시점 | 정적 확인 결과 |
|---|---|
| Prep 0 | `src/schematic/mod.rs:21,206,225,1060-1066`은 `std::collections::HashMap`이다. core의 `crate::ir::{Module, Net, NetId}`와 표준 라이브러리면 충분하다. `crates/sililand-core/Cargo.toml:9-14`에 foldhash를 추가할 이유가 없다. 루트 → core, spice → core 방향을 유지한다. DFL-01 반영 후 `src/schematic/cone.rs:14`는 부모의 import를 계속 쓸 수 있다. |
| L1 ∥ L2 | `v2:87-90`의 파일 교집합 0개. L1의 방향·PG·정확 핀 조회는 이미 `crates/sililand-core/src/ir.rs:241-245,472-499,540-542`에 있다. L1은 `bus_pins`를 부르지 않고 L2는 SPICE 타입을 받지 않는다. 병합하면 기존 유효 방향 함수의 결과가 바뀌므로 버스별 용량과 PG는 통합 시 다시 본다. |
| L2 단독 | `Graph::cone`은 `src/schematic/cone.rs:494-506,1099`와 `src/tui/app/overlays.rs:533-538`에서 정리한다. `:507`의 `cone_with_options`는 남긴다. `v2:307`의 `fan`과 `summary_scene` 직접 비교는 `src/schematic/mod.rs:1291,1353-1356,1452,1502-1515`의 내부 단위 테스트에 둔다. 외부 테스트에서는 비공개 함수를 부를 수 없다. 새 배치·요약 함수와 반환형은 통합 테스트가 접근할 수 있게 `pub`로 내보낸다. |
| Prep 1 → L4 | `src/tui/mod.rs:116-130`의 `ViewerOptions`는 Debug·Default다. 생성 39곳 모두 `..ViewerOptions::default()`를 쓴다. `src/tui/app/mod.rs:442-449`는 전체 분해다. `:453-491,724-743`에서 Compare와 SPEF를 먼저 결합하고 `:495-498`에서 빈 상태를 초기화한다. `src/tui/sidecar.rs:63-101,208-217,293-306`의 분해·작업 배열 8→9·match·순서 기대값은 `--spef` 바로 뒤에 `--spice`를 넣어 한 번에 바꾼다. `src/main.rs:1372-1381`에는 `spice: None`이 필요하다. |
| L3 ∥ L4 | `v2:92-96`의 파일 교집합 0개. L3는 `src/main.rs:658-663,732-754,966-983,1866-1880`의 enum·전체 분해·기본 분기, `src/query.rs:21-32,61-84,614-615`의 분기를 소유한다. L4는 `Scope::Spice` 없이 L1·L2를 호출한다. `src/tui/app/mod.rs:55`의 import 교체는 L4 몫이다. 기존 clean 함수는 `src/sta/overlay.rs:341`에서도 호출하므로 남겨도 된다. |
| L5 | `src/main.rs:1255-1263`은 `..`가 있고 `:1473-1484`는 전체 분해다. `:1365-1381`에 인자를 추가하고 `:1263`은 `None`, `:1302-1311`은 `view.spice.take()`, `:1522`는 `spice`, `:1990`은 테스트 인자를 넘긴다. `:1244,1491-1495`의 거절은 유지한다. `:1354-1362,1511-1523,1998-2035`의 동기 바이트 합계는 그대로 두고 작업 수만 1 늘린다(`src/tui/sidecar.rs:126-145`, `src/tui/view.rs:517-527`). |

### 트랙 사이에서 맞출 형식

아래는 v2가 생략한 타입을 채운 **v2.1 권고안**이다. `schematic_timing`은 HEAD의 실제 시그니처에서 가시성만 바꾼다. 바이너리와 외부 테스트가 호출하는 함수는 `pub`, 라이브러리 내부 전용은 `pub(crate)`다.

| 소유자 → 호출자 | 함수와 전달값 |
|---|---|
| L1 → 루트 | `pub fn analyze_cut(&SpiceDeck, &Design, ModuleId, impl Fn(&str, Option<i32>) -> Option<RefNetCap>, f64) -> SpiceCutReport`. v1:106의 인자 순서에 `v2:131`의 조회 함수를 적용한다. 범위는 확인된 개별 비트로 조회한다. `None`은 원래 이름 자체를 조회할 때만 쓴다. |
| L1 → L3·L4 | `pub fn analyze_cut_with_spef(&SpiceDeck, &Design, ModuleId, Option<&SpefSummary>, f64) -> SpiceCutReport`. v1:109의 인자 순서를 `v2:141`에 복원한다. 실제 원소는 `NetParasitics`다(`crates/sililand-spef/src/lib.rs:21-33,62-67`, `src/phys/mod.rs:57`). |
| L1 → L3·L4 | `pub fn apply_spice_cut_to_schematic_clean(&mut Scene, &SpiceCutReport, bool, bool)`. 순서는 `show_context, visible`이다(`v2:141,203,223,234`). 단일 끝점에는 L2가 실제 망 참조가 있는 짧은 선을 남기면 L1이 바탕 도형에서 위치를 찾을 수 있다(`src/schematic/route.rs:101-104,303-314`). |
| L2 → L3·L4 | `pub fn layout_subset(&Design, ModuleId, &[InstanceId], &[PortId], &[BitKey], bool, &str) -> Result<CompactLayout, CompactError>`. 마지막 두 인자는 `show_pg, title`이다(`v2:162-163`). 집합은 설계 순서로 넘긴다. |
| L2 → L3·L4 | `pub fn layout_timing_path(&Design, ModuleId, &HierarchyPath, &TimingPath, bool, CompactPathOptions) -> Result<CompactLayout, CompactError>`. `v2:156-161,195,209`의 방문 목록·연결 비트 추출은 query도 재사용한다. 별도 배치나 부하 제한 없이 coverage를 센다. |
| L2 → L4 | `pub fn cluster_summary_scene(&Design, ModuleId, &HierarchyPath, Option<&[InstanceId]>, usize, Option<&TimingReport>, Option<&SpefSummary>) -> ClusterSummary`. DFL-07의 대상·깊이를 쓴다. Gate는 루트, RTL은 실제 경로를 전달한다. TUI 보고서는 이미 최악순이다(`src/tui/sta_state.rs:19-25,465-473`). |
| L2 → L4 | `pub(crate) fn schematic_timing(&mut Scene, &Design, ModuleId, &HierarchyPath, Option<&TimingReport>, usize, Option<(&SdfData, &SdfIndex)>, bool, bool) -> OverlaySummary`. 끝은 `sta.sdf(), sta.show_timing, pane.is_compact`다(`src/sta/overlay.rs:391-401`, `src/tui/sta_state.rs:106-109`). `self.schematic_timing(scene, right)`은 기존 App 메서드다. |
| L3 → 바이너리 | `pub fn layout_compact(&Design, ModuleId, Scope<'_>, Option<&str>, bool, bool) -> anyhow::Result<(Scene, Subset)>`. 끝은 `select_expr, show_pg, side_loads`다. `Subset::new`를 다시 부르면 경로·cone을 재탐색한다(`src/export/scope.rs:38-61`). compact 결과로 직접 구성하고, 기존 STA가 별도로 행을 해석하는 구간(`src/sta/overlay.rs:405-419`)과 구분한다. |
| L3 → export·query | `pub(crate) fn resolve_exact(&Design, ModuleId, &str) -> Result<DesignRef, String>`. `pub fn select`만 `--select`를 덧붙인다. query는 원래 요청명과 `r == target`을 지킨다(`src/export/scope.rs:124-143`, `src/query.rs:236-238,368-375,411-439`). `Scope`와 `Query`가 Copy를 유지하려면 보고서를 빌리고 JSON 자료형은 루트에 둔다. |

## 가드·상태와 사용자에게 보이는 결과

`anti-defensive-build` §7 기준으로 기존 입력 보호와 테스트는 유지한다. v2:258-274에 빠진 상태와 한도도 함께 대조했다.

| 조건·선택 | 유지하거나 덜어낼 동작과 결과 |
|---|---|
| 제목·주석·연속행·중첩 정의·외부 참조·압축 파일 | 첫 소자와 시작 행은 유지하고 내부 X는 분리한다. include는 목록만 보여 주고 잘린 gzip은 오류로 돌린다. 값만 다른 경우와 위치만 다른 경우를 구별한다. |
| 숫자·배수·전원·R/C·X 동률·BlackBox | 계산 불가 값은 비워 두고 미평가 R도 연결한다. 전원 단락과 중복 C를 피한다. 매칭 동률·셀 불일치는 원문과 행을 보이고 불확실한 InOut은 확정 부하에서 뺀다. |
| 버스·PG·유효 방향·제외 핀 | 전체 이름 우선과 멤버 일치 조건을 유지한다. `op_a[0]`에서 NAND A, XOR A, AOI A1만 빠지면 3 × 0.0016 pF = 4.8 fF다(`fixtures/synopsys/mini_stdcell.lib:30,171,251,291`). |
| SPEF·`--cap-tol`·`missing_res` | 기준 없음·0.5 fF 미만은 C 판정을 생략한다. 명시적 0 Ω과 저항 기록 부재는 구별한다. 별도 미평가 판정은 뺀다. `op_a[0]`은 26 fF, `alu_result[0]`은 typ 185 fF로 15% 양끝 157.25와 212.75 fF를 포함한다(`fixtures/synopsys/alu.spef:29-30,44-46,152,175`). |
| 로컬 번호·열·재방문·1단계 부하·`--no-side-loads` | 한 FF와 복귀선을 그린다. 비트별 부하 3개와 생략 수만 그림에 적용한다. 분석량은 그대로다. 별도 sparse 분기와 실패 bool은 뺀다. |
| 자동·수동 요약·80% wrapper·24장·32비트·500셀·5만 노드 | 형제 그룹과 작은 그룹 간 선을 남긴다. 24장 안에 기타를 포함한다. 동질 반복은 기존 요약, 소규모 수동 요약 불가 시 기존 화면을 유지한다. 500셀은 재분할에만 쓰고 실제 부분집합이 5만을 넘을 때만 초과 처리한다. |
| Full·Path·Cone·SpiceDeck·Cluster·ClusterSubset·검색·저장 | 같은 seed를 중복 저장하지 않는다. 오른쪽 물리 카메라는 유지하고 검색한 셀·핀으로 이동한다. 실제 요약 화면에서만 회로도 저장을 막고 나머지는 기존 고유 이름으로 저장한다. |
| 비동기 덱·Compare·reload·`show_cut/show_context` | 덱은 Loading 한 건이다. 설계별로 다시 매칭하고 reload 실패 시 기존 화면을 유지한다. 레이어를 끄면 장식만, 문맥을 끄면 제외 이웃까지 사라진다. 덱 없이는 빈 슬롯을 만들지 않는다. |
| `i`·Esc·팔레트·도움말·Inspector | 편집·모달·ruler 우선순위를 지킨다. 같은 객체는 스크롤을 유지하고 다른 카드로 옮길 때만 처음부터 읽는다. footer는 유지한다. |
| `--scope`·`--keep-coords`·`--spice`·`--select`·`--path`·`-o` | 덱 누락·호환되지 않는 물리/P&R/DEF/단면·입출력 경로 충돌·빈 결과를 쓰기 전에 알린다. 직접·정규 경로 모두 원본을 보존한다. |
| `--spice-cut`·모드 충돌·`--limit`·부속 인자 | 잘못된 조합·음수·비유한 오차·timing 없는 번호는 query에서 stderr와 2다. 정상 미매칭 X는 결과와 0, 기존 cone/info 대상 누락은 1이다. |

## 보완 권고

- **DRL-01. 검증 위치와 빠진 사례를 명시한다.** `v2:254,306-310`에서 도착 검증은 `src/tui/sidecar.rs:269-279,317-335`처럼 실제 worker를 기다리는 Prep 1 내부 테스트에 둔다. `:289-315`는 순서만 본다. L5는 CLI·headless 흐름을 연결한다. v1:271-272의 네 C 판정, 제외 clk/rst 무배선, STA/SPEF 카드 값도 검증 목록에 다시 적는다.
- **DRL-02. 문구를 확인 가능한 범위에 맞춘다.** `v2:29,32,204,252,274`에서 지연 해소는 측정으로 확인하고, `--rtl` 요구는 layout에만 붙인다. 종료 2는 query 사용·읽기 오류와 clap에, 출력 불변은 생성 전 검증·파싱 실패에 한정한다(`src/main.rs:727-732,1063-1080,1687-1696,1847-1855`, `crates/sililand-core/src/io.rs:123-127`). README에는 0.12.0과 개발 중 Phase L을 구분한다. 현재 서두에 버전 배지는 없다(`README.md:1-5`).
- **DRL-03. 분기별 기준값과 측정 범위를 나눈다.** `v2:13,291-304`의 Prep 0·L2 단독은 패키지 362개, L1 포함 시 363개다. 새 crate 목록 확인도 L1 포함 시점부터다. `resolve_net_bit`가 노드마다 선형 `Module::find_net`을 쓰는지는 대형 덱 측정에서 확인한다(`crates/sililand-core/src/ir.rs:397-399`). 측정 전에 전역 캐시를 추가할 필요는 없다.

## 수치와 회귀 기준 대조

- `Cargo.lock:2360-2481`을 포함한 전체 블록은 362개다. 로컬 10개와 외부 고유 튜플 352개를 확인했다. `Cargo.toml:54-64`의 패키지 제외 규칙은 두 계획·검토 문서 패턴을 포함한다. 소비자 저장소의 `Cargo.toml:8-13`, `src/check.rs:9-14`는 다섯 경로 의존성을 사용한다. 정적 집계로 테스트 13건이다. 별도 worktree의 통합 검증 때 경로가 가리키는 checkout을 확인한다.
- `LayerId(24)`는 비어 있다. `20..=24`, z=940과 8번째 슬롯은 양립한다(`crates/sililand-scene/src/scene.rs:144-167,185-187`, `src/vcd/overlay.rs:162`, `src/sta/overlay.rs:426`, `src/tui/app/overlays.rs:339-368`). 장식의 `design_ref: None`은 선택을 가로채지 않는다(`crates/sililand-scene/src/scene.rs:787-800`). 덱 없는 기존 두 레이어 순서와 단일·전체 재그리기 비교는 유지한다(`tests/tui_bc_analysis.rs:241-255`, `tests/perf_f5a_tui.rs:122-151`).
- HELP의 `g=30` 뒤에 `i=31`을 넣으면 일반 55행·Lab 56행이다. 80×24 본문 22행에서 End 시작은 33(B/F)·34(P)이다. Lab의 M은 z/Z 뒤다(`tests/tui_lab.rs:614-658`, `tests/tui_cone_compare.rs:364-391`). 팔레트는 50+7=57개, 마지막 인덱스 56이다. 새 제목은 최장 31자다. Fanin 뒤·ClockStep 앞에 넣고 제목·키워드의 cone 접두사를 피한다(`tests/tui_bc_analysis.rs:427-478`, `tests/pin_infer_cone_tui.rs:170-183`).
- 기존 export 16건·CLI 검증 19건·단면/TUI 6건과 회로도 digest 10개를 유지한다. 특히 생략 단계 단선과 파일 순서 2번의 1.15 ns, 5만 초과 요약 저장 거절을 확인 대상으로 둔다(`tests/export_fit_scope_png.rs:471-519,586-623`, `tests/schematic_layout.rs:719-740`, `tests/perf_f5a_tui.rs:247-255`).
- README의 자산 링크 10개는 실제 파일과 일치한다. `tests/doc_assets.rs:55-85`는 링크와 파일 형식을 검사한다. LEF 허용 여부는 `README.md:192`, `src/main.rs:791-799,946-951`, `tests/cli_validation.rs:1172-1189`를 대조했다. RTL schematic export에서 허용하며 해당 RTL 입력의 P&R 모드에서 거절한다.
