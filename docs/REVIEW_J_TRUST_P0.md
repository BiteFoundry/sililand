# Phase J Trust P0 계획 독립 검토

| 항목 | 결과 |
|---|---|
| 대상 | `docs/PHASE_J_TRUST_P0_PLAN.md` v1.0, 작업 트리의 미추적 문서 |
| 검토한 HEAD | `628253703f49d169bba35d267ea2faa643091e08` |
| 판정 | **수정 후 착수 권고** |
| 건수 | **필수 수정 FJ 15건 · 보완 권고 RJ 6건** |
| 호환성 대조 | `../silista` v0.1.0, `bdd22a5310c22f22354990ae6ae773e7289697ab` |

기존 파서와 투영 코드를 재사용할 수 있다. 착수 전에 **동일한 입력을 CLI와 TUI가 같은 기준으로 판정하도록** 정하고, 첫 병합부터 컴파일이 되는 파일 소유권을 확정해야 한다. 특히 보고서의 음수 slack, 합성 후 사라진 RTL 이름, DEF의 다른 라이브러리 이름을 모두 PT 오류로 세면 정상 학습 경로에도 경고가 뜬다.

이하 ‘계획’은 위 v1.0 문서의 행 번호다. `timing.rs`, `sdc.rs`, `sdf.rs`, `cts.rs`와 `power/`는 `crates/sililand-timing/src/` 기준이다. fixture 파일명만 쓴 곳은 `fixtures/synopsys/` 기준이다.

## 필수 수정

### FJ-01. T1과 T3의 실제 수정 범위를 고정한다

계획 53, 75, 78, 88, 110의 ‘약 17개’와 ‘7개’로는 독립 빌드가 어렵다. T1 대상과 `CellLibrary`를 합쳐 통합 테스트에 완전한 이름 명시 리터럴 **48개**, 구조체 갱신식 **17개**가 있다. `TerminalCaps`는 **15개 중 완전한 리터럴 9개**다. `tests/cross_section.rs:1131,1262`에는 양쪽이 함께 있다.

- T3는 이미 `Default`인 `TerminalCaps`의 네 필드를 유지하고 실제 터미널 정책을 별도 `TerminalEnv`로 전달한다. T1은 아래 목록의 리터럴과 같은 단계에서 바뀌는 테스트를 맡는다. 그러면 Wave 1 병렬 작업이 가능하다.
- `SdfData`는 전 필드가 공개돼 있다(`sdf.rs:95-115`). 비공개 `interconnect_lines`를 넣으면 `..Default::default()`도 외부에서 E0451이다(`tests/perf_h1_overlay.rs:221-236`, `tests/sta_overlay.rs:193-220`, `tests/tui_sta.rs:183-204`). 유지할 경우 선택 로더가 별도 벡터를 반환하도록 한다. `SdcConstraints`·`ActivityMap`도 갱신식에서 비공개 필드를 추가하면 같은 문제다.
- 새 공개 필드도 기존 완전 리터럴에는 호환성 변경이다. 차기 `0.11.0` 변경 목록에 넣고 `0.10.x` 무중단 호환 주장을 뺀다. B안도 공개 구조체 안에 private 필드를 넣으면 깨진다.

### FJ-02. 출처와 값의 동등성을 분리한다

계획 81–88은 루트 경로만 제외한다. `cts.rs:62-83`의 `PathSkew`에 행을 넣고 `PartialEq`를 그대로 파생하면 같은 보고서를 두 번 이어 붙인 뒤 뒤쪽 행만 달라져 `tests/perf_f2_spef_overlays.rs:333-340`이 실패한다. `sdc.rs:642-684`의 기준 파서도 줄바꿈을 먼저 접는다.

- 기존 `source` 문자열 비교는 유지한다. 신규 `source_path`·`sources`·파일 인덱스와 순수 위치 정보는 값 비교에서 빼고 전용 단언으로 검증한다. 특히 `CtsReport`와 하위 skew·sink·edge, `CellLibrary`를 빠뜨리지 않는다. `CellMeta`·`CellPinMeta`에는 수동 비교가 이미 있다(`crates/sililand-core/src/ir.rs:160-204`). `ActivityMap`에는 현재 `PartialEq`가 없다(`power/mod.rs:37-55`).
- `tests/gzip_io.rs:162-191`, `tests/lab_loader.rs:137-155,403`, `tests/perf_g1_timing.rs:119-135`, `tests/perf_g1_sdf_drc.rs:91`, `tests/perf_g2_liberty_yosys.rs:167-180`의 비교를 유지한다. 단위·결측처럼 수치 해석이 달라지는 정보는 비교한다.

### FJ-03. SPEF 결측 비트가 정렬된 넷을 따라가야 한다

`crates/sililand-spef/src/lib.rs:75-114,190-210,282-296`에서 파서가 `from_nets`에 넘긴 뒤 순열을 소비하며 `nets.swap(k, from)`을 호출한다. 입력 순서 비트를 그대로 붙이면 다른 넷의 저항이 사라진다. `:451-493`의 `in_res`는 현재 섹션이다. 빈 행도 빠른 경로에서 0을 반환한다.

- 실제 저항 레코드를 읽었을 때만 존재 비트를 세운다. 빠른 경로와 여러 줄 경로 양쪽에서 **명시적 0 Ω**도 포함한다. 빈 `*RES`와 누락은 `-`로 표기한다. 순열이 살아 있을 때 같은 swap을 적용하거나 최종 순서로 비트를 만든다. `load_spef`의 대형 파일 조기 반환과 보통 경로(`:309-325`) 모두에 출처를 붙인다. 기존 `from_nets`는 호출자가 제공한 합계를 모두 유효로 취급한다.
- `:50-59`의 수동 비교에 결측과 단위·typ 의미를 반영한다. `:120-150`의 `lookup`은 참조만 돌려준다. 같은 탐색에서 인덱스를 얻어 선택·상위 3개·단면에 전달한다(`src/tui/inspector.rs:442-461,528,1084-1094`, `src/tui/cross_section.rs:644-650`). 이름 재검색은 중복명·버스에서 틀릴 수 있다. 결측 넷의 순위·열지도도 측정된 0으로 소개하지 않는다(`src/phys/spef.rs:57-62,113-134`).
- `*D_NET` 시작 행(`:437`)은 넷과 C의 출처다. ΣR·RC·순위에는 계산값 표시를 붙인다. 단위 기본값은 배수 1과 구분하고 triplet 감지는 `:455,492,538-549` 모두에 적용한다. 1천만 넷의 비트셋은 1,250,000 B다.

### FJ-04. SAIF와 전력 합계 변경은 기존 계약을 직접 바꾼다

| 입력과 근거 | 필요한 결정 |
|---|---|
| `power/mod.rs:44`, `power/saif.rs:309-311,397-427`, `tests/congestion_power.rs:731-746` | 기존 `T0=2,T1=3,TZ=5`는 0.6을 요구한다. 계획 101대로면 0.3이다. P0에서는 기존 분모를 명시하고 유지하는 편이 작다. TZ 포함을 선택하면 슬롯·키워드·공개 문서·기대값을 함께 바꾼다. |
| `T1`만 있거나 0인 경우 | `T1`만으로 전체 시간의 100%를 단정하지 않는다. T0가 생략된 실제 기록도 TC·IG를 보존하고 분모가 불명확하면 duty만 생략한다. `T0=0` 명시, TX 생략, 합 0도 각각 검증한다. `tests/perf_g1_timing.rs:177-185`의 0.6은 TX가 없어도 유지된다. |
| `power/report_power.rs:337-386,503-524,529-574`, `tests/congestion_power.rs:846-878` | 보고된 Total 우선, 없으면 완전한 구성값만 합산한다. `u_a/u_b`는 유지하고 `u_c/U1`의 부분합 기대와 길이 4를 각각 누락과 3으로 바꾼다. 독립 기준 파서도 동기화한다. 합계 없는 부모도 계층 스택을 갱신해야 자식 경로가 보존된다. |

설계 합계(`power/report_power.rs:170-184`)와 개별 셀 합계는 별개다. 셀 합계를 계산한다면 요약 플래그 하나로는 어느 셀이 계산값인지 알 수 없다. `src/tui/analysis.rs:189-193,384-416`에 각각 표시한다. 전력 합계가 없을 때 `max 0 toggles`로 바뀌는 분기도 함께 고친다.

### FJ-05. 표와 행의 경계를 먼저 확정한다

- `timing.rs:257-320`의 문제는 열 이름의 중복과 숫자의 최근접 열 매핑 두 가지다. 오른쪽 값 우선만으로는 실제 Incr가 빈 행에서 Delta 값이 들어간다. PT의 독립 `Incr/Path`와 Description 형식의 `Delay/Time`을 먼저 식별하고 `Delta Delay`·`Arrival Time`은 한 열로 묶어 위치를 보존한다. 누락 숫자는 그대로 둔다.
- `timing.rs:361-389,483-497,510-522`는 이름 다음 숫자 한 줄만 합친다. 이름 → 종류 → 수치, 숫자 → 이어진 Description을 각각 한 레코드로 묶고 다음 정상 행·요약에서 종료한다. `(net)` 단독 행, `clock clk (rise edge)`를 보존하며 종류 뒤의 `<-`·`H`·`(opt)`, 독립·접미 `*`·`&`를 분리한다(`tests/sta_parsers.rs:241-264,394-445`). 시작 행과 실제 수치 행이 다르면 preview에 둘 다 나온다.
- `timing.rs:397-425,439-469`의 첫 요약값을 유지하고 반복 부호·fallback·기본 check를 audit에 남긴다. 상태는 정확한 토큰을 대소문자 무시로 읽는다. 미지의 라벨은 원문과 이상을 표시하고 기존 2종 상태가 꼭 필요한 곳만 slack 부호로 유도한다. `UNTESTED`가 초록색 MET로 보이면 안 된다. `SlackStatus` 증설은 `../silista/src/model.rs:43-47`의 전수 match를 깨뜨린다.
- `sdf.rs:394,441-465,779-827,884-901`의 COND는 공백을 재구성한다. 마지막 최상위 항목의 여는 괄호 행을 그 시점에 저장해 `arc.next()` 전에 주입한다. 재구성 후의 끝 행은 사용하지 않는다. 일반 IOPATH도 괄호를 닫기 전에 시작 행을 잡는다.

### FJ-06. 단위 변환을 파서에서 한 번 수행한다

계획 93, 99, 133, 136, 152는 원문 단위와 `*_ns`의 관계가 비어 있다. `1000 ps`와 `1 ns`가 reference diff, CTS, `--tol`, `../silista/src/model.rs:102-128`에서 같은 시간이어야 한다.

1. `Design`과 단위 배너를 첫 경로 전에 읽는다(`timing.rs:179-198`). 배율을 포함해 시간을 ns로 정규화하고 원문 단위·표시 자릿수를 보존한다. 원문 `Time_unit`과 `Time Units` 두 표기를 같은 규칙으로 읽는다. SDC도 각 명령 당시 단위로 period·waveform·delay를 변환한다. SDF는 이미 ns다(`sdf.rs:100-101,992`).
2. `sdc.rs:326-333,394-446,469-506`의 지원 명령과 값 옵션에 `set_units`와 `time`을 등록한다. `tests/sta_parsers.rs:745-753`의 무시 수는 7→6이다. 단위 선언은 제약이 아니므로 `:785-796`의 미지원 전용 오류는 유지한다.
3. 배너가 없는 기존 fixture는 `alu_timing.rpt:17`, `alu.sdc:6`의 설명만 ns다. 기존 짧은 ns 표기와 상단 문자열은 유지하고 Inspector·CLI와 독립 SVG 범례에 단위 가정을 한 번 표시한다. 명시된 ps는 원단위로 역환산해 표시하거나 변환된 ns와 원단위를 함께 쓴다. 알려지지 않은 명시 단위를 ns로 오인하지 않는다.
4. 표시 경로는 `src/tui/inspector.rs:831-846,861-883,902-942`, `view.rs:468`, `sta_state.rs:170`, `analysis.rs:212,487-505`, `src/sta/overlay.rs:594,641-644,702-719`, `cts_overlay.rs:179,250-252,308`이다. T2A가 overlay도 맡아야 SVG와 화면의 단위가 일치한다.

### FJ-07. 산술 검증의 합산 항목과 허용오차를 정의한다

계획 97, 133의 `digits: u8` 하나로는 `alu_timing.rpt:35-38`의 2자리 시간과 4자리 Cap을 구별하기 어렵다. 각 시간 토큰의 마지막 표시 자리 크기를 ns로 바꿔 `qᵢ`로 둔다. 기본 오차는 식 **양변의 독립적으로 반올림된 값**에 대해 `Σ(qᵢ/2)`와 부동소수점 계산 오차다. 동일 정밀도에서 k개 증분과 표시 합계의 비교는 `(k+1)q/2`, `prev + incr = path`와 slack 식은 `3q/2`다. 예컨대 소수 둘째 자리 2개와 합계는 0.015 ns다. `--tol`은 유한한 0 이상 ns로 각 식의 기본 허용오차를 대체한다. 0도 허용한다.

- launch와 data를 이어서 합산하고 capture에서 누계를 새로 연다. `alu_timing.rpt:78-81`의 외부 지연 0.20은 산술에는 포함되지만 핀 투영 대상은 아니다. `(net)`의 Fanout·Cap만 있는 행은 누계를 끊지 않는다. 실제 증분이 빠진 구간은 차이를 0으로 채우지 않고 이용 가능한 누계부터 재개하며 검사 범위를 표시한다(`tests/sta_parsers.rs:247,257`).
- Max는 required−arrival, Min은 arrival−required다. 반복행은 Max의 arrival, Min의 required를 반전해 비교한다(`alu_timing.rpt:61-66,133-138`). 반올림된 `-0.00`은 부호만으로 실패시키지 않는다. `--include-clock` 유무로 산술 결과가 달라지면 안 된다.

### FJ-08. 검증과 그림이 같은 행을 같은 객체로 해석해야 한다

`src/sta/overlay.rs:139-148,345-372,411-422,663-680`은 문자열만 조회하고 그릴 수 있는 hit와 이름을 찾은 found를 따로 센다. `:892-902,1297-1304`는 마지막 구분자 앞 인스턴스를 정확 일치로 인정한다. `src/`에 `.resolved` 소비자는 없다.

- `Sch`와 `Phys`의 행별 해석 결과를 CLI·Inspector·그림이 공유한다. `is_net`이면 넷을 먼저 찾고 부모만 있으면 소유자 투영으로 기록한다. 포트와 같은 이름의 넷은 역할로 구분한다. `plain` 충돌은 같은 종류의 별개 객체일 때 모호함으로 기록한다. `cuts`를 이스케이프 제거 전에 적용한다(`crates/sililand-core/src/name.rs:7-22,40-46`, `overlay.rs:810-815,865-887`).
- 핀은 `PortConn.port_name` 또는 위치 인수의 자식 포트, Liberty 핀으로 확인한다(`ir.rs:117-132,183-186`, `overlay.rs:905-910`). 동일 인스턴스 내부의 CK→Q나 A→Y는 셀 아크다. 서로 다른 핀의 연결은 구동·부하와 비트가 확정될 때만 검사한다. 명시 넷을 사이에 두면 양쪽 핀을 해당 넷과 비교한다. 출력만 이어진 표나 버스 전체의 `NetId`만으로 단선을 판정하지 않는다(`tests/sta_overlay.rs:442-452`).
- `Phys::ask_find`는 포트 조회를 등록하지 않는다(`overlay.rs:1139-1148,1183-1193,1209-1213,1227-1267,1414-1416`). timing 단독으로도 `result_out[0]`과 기저 포트를 등록하고 스캔한다. `alu_icc2.def:52,111`은 `alu_result[0]`의 `( PIN result_out )`으로 풀린다. `alu_sky130.def:18,49`는 PINS의 동명 넷과 NETS 연결이 다르다. 현재 `port_net`은 동명 넷 우선이다. timing에서는 실제 PIN 연결을 우선하고 충돌을 표시하되 기존 SDC 해석은 유지한다.
- `crates/sililand-phys/src/def_lef.rs:927-944,968-985,1089-1108`에서 PINS는 도형·레이블을 만들고 `PhysNetMeta.pins`는 NETS에서 채운다. 이 수정의 지원 범위는 NETS에 PIN이 있는 alias다. PINS만 있는 입력까지 요구하면 T1에서 명시적인 연결을 보존해야 한다.
- `matched_stages`는 기존 이름 해석 수로 유지하고 정확·투영·미해결, mark 유무를 구분한다. `:616-623`은 실패 행을 제거한 뒤 양끝을 잇는다. 실제 누락에서 선을 끊고 anchor 없는 정상 넷은 통과시킨다. `:1332-1349`의 물리 mark는 전체 top 기준이므로 화면 밖을 오류로 세지 않는다.

### FJ-09. `[PT !n]`에는 확인한 불일치만 센다

계획 56, 127-136, 163-164에서 `n`의 범위가 없다. 다음은 fixture 원문으로 재계산한 기본 판정이다. P0·P1·P2는 파일 순서이며 TUI 순서는 P0·P2·P1이다.

| 경로와 행 | data 행 / 그중 net | arrival / required / slack (ns) | `alu_syn.vg` 기본 판정 |
|---|---:|---|---|
| `alu_timing.rpt:35-66` P0 | 19 / 6 | 2.33 / 1.91 / −0.42 | 위반 경로, n=0 |
| `:81-104` P1 | 13 / 3 | 0.67 / 1.82 / +1.15 | n=0 |
| `:119-138` P2 | 7 / 2 | 0.23 / 0.31 / −0.08 | hold 위반, n=0 |
| `alu_cts_timing.rpt:35-80,91-136` | 각 19 / 6 | 2.35 / 1.93 / −0.42, 0.63 / 0.16 / +0.47 | 기본 n=0. CTS 버퍼는 `:16-20`에 따라 별도 집계 |

- **기본 오류**는 필수 행 파싱 손실, 허용오차 밖 산술·상태 모순, `--ref`의 확인된 차이, 확정 leaf의 잘못된 핀·셀·비트 연결·동일 넷 전이 반전이다. 예를 들어 `alu_syn.vg:49-59,64,73-83`에서 `u_rf/U_REG_0/NO_SUCH_PIN`은 오류다. 같은 원인으로 연결 검사까지 연쇄 가산하지 않는다. `VIOLATED` 자체는 오류가 아니다.
- **투영 정보**는 RTL 소유자, 교차 탐색, 버스 축약, DEF alias, 대응 대상이 없는 행, 모호하거나 불완전한 DEF 핀, 그려지지 않은 객체다. `fixtures/verilog/02_alu_hier.v:47-92`와 두 DEF의 P0에서 `:37,43,46,52` 네 넷은 부모만 보인다. P1의 `:87`, P2의 `:121,124`도 같다. P1의 `U_OBUF_0/A,Y`는 이들 설계에 없다. ICC2 P1의 기존 10/13에서 alias로 1개를 회복해도 두 행은 남는다. 부모 hit를 빼면 분자도 달라진다.
- `alu_icc2.def:39-46,120`의 adder는 이름이 같아도 `sky130_fd_sc_hd__fa_1/SUM`만 보인다. `alu_timing.rpt:41-42`의 `FA_X1/A,S`와 차이를 보여 주고 기본 n에는 넣지 않는다. 위 RTL·DEF 모두 원본으로는 기본 n=0, Inspector에는 **검사한 범위와 투영/누락 수**를 같이 남긴다. `--strict`는 투영·버스 축약·불명확한 대응·누락·매크로 차이를 실패로 올린다. 확정 alias는 유지하고 scene 없는 CLI에서 `undrawn`은 판정하지 않는다. `--include-clock`은 launch와 capture의 실제 clock 핀·넷·포트를 별도 집계하도록 제안하며 계산 설명 행을 제외한다.
- TUI는 선택 경로의 고유 오류 수, CLI는 선택 범위 전체를 센다. 보고서 단위로 버린 블록은 한 번만 보고한다. Split·Compare에서 산술 오류를 두 번 더하지 않는다. `src/lab.rs:451-453,485-496,561-564,601-604`의 Lab 3은 gate, 6은 gate+ICC2다. `tests/tui_sta.rs:93-132,548-575`는 수제 경로다. 해당 테스트의 80열 첫 줄은 `[Schematic] [STA: 1/3 slack -0.420 ns VIOLATED] alu_top`을 그대로 포함해야 한다. 첫 경로의 `u_alu/y → u_rf/wdata`는 연결되지만 Min 예제의 `required=arrival+slack`은 부호가 틀리므로 Min만 `arrival−slack`으로 고친다.

### FJ-10. report-only CLI, 종료 코드, reference 비교를 실행 가능한 계약으로 바꾼다

- `src/tui/mod.rs:75-99`의 `LoadConfig.paths`는 `required = true`다. 그대로 flatten하면 계획 184의 `verify --timing FILE`이 거부된다. Verify에 선택 PATH를 두고 있을 때만 기존 로더를 구성한다. `--layout` 단독과 PATH 동시 입력, `--lef`의 선행 조건, `--lib`·`--top` 적용 대상을 명시한다. `--path all` 기본, N은 원본 1-based 경로 번호로 정해 TUI의 `#N`과 맞춘다.
- `src/main.rs:498-501`의 `Result<()>`는 일반 오류를 1로 내보낸다. verify 분기에서 결과를 `ExitCode`로 명시 매핑한다. 일치 0, 확인된 차이 또는 일부 블록 손실 1, 인자·I/O·전체 파싱 실패 2다(`timing.rs:202-208`, `tests/sta_parsers.rs:497-512`). 기존 명령의 종료 동작은 보존한다. JSON은 stdout에 문서 한 개, 진단은 stderr로 분리한다.
- `--ref`는 원본 순서에서 계획 98의 `(startpoint, endpoint, path_group, path_type, check_kind)`와 동일 키 내 순번으로 먼저 짝짓고 추가·삭제도 센다. `--path N`으로 좁히기 전에 짝을 정한다. stage는 이름·행 종류를 기준으로 정렬해 한 행 삽입이 이후 전체 차이로 번지지 않게 한다. 공통 prefix/suffix 제거 후 달라진 구간에만 LCS를 쓰고 긴 경로에 전체 제곱 표를 할당하지 않는다. 셀·핀·edge·incr·path·arrival·required·slack·상태와 결측 여부를 비교한다. 파일명·행 이동은 차이에서 뺀다. 캡처와 자동 오차에는 두 audit이 필요하므로 `tol: f64`만 받는 공개 함수를 먼저 고정하지 않는다.
- `src/main.rs:630-642,686-698,1317-1336`의 두 export에서 최악 경로의 summary를 받아 누락이 있을 때만 한 줄을 stderr에 쓴다. `tests/sta_e2e.rs:32-44`와 `tests/perf_h1_dogfood.rs:281-314`는 성공한 timing export의 빈 stderr를 요구하지 않는다. `:203-223`의 경고 1개는 power 단독이다. 기존 stdout과 SVG를 보존한다.

### FJ-11. 터미널 분류와 surface 우선순위를 한 번만 결정한다

계획 111–116은 `TERM` 미설정을 basic으로도, Windows를 허용 대상으로도 둔다. 또한 SSH가 `xterm-kitty`를 전달하면 원격에서도 허용식이 참이 될 수 있다. `src/render/mod.rs:142-201,229-258`에는 현재 TMUX와 tty 외의 판별이 없다.

| 입력 | 권고 동작 |
|---|---|
| 계획 220–228의 VTE 5204, 빈 SSH·TMUX·STY | 빈 문자열은 미설정으로 처리. Auto probe 0회, sync 끔, truecolor 유지. 회로도 Box, 물리·P&R HalfBlock, `SILILAND_SURFACE=braille`면 둘 다 Braille |
| 일반 xterm, VTE, 미식별 원격, mux, basic, 비 TTY | Auto의 허용 목록보다 제외 조건 먼저. SSH+kitty TERM도 자동 probe 없음. 색 능력은 별도 판정. 미확인 truecolor에서 물리 Auto도 Box |
| 로컬 Windows Terminal, 검증된 로컬 그래픽 터미널 | Windows의 TERM 없음과 명시적 dumb을 구분. 양쪽 tty일 때만 Auto probe. Kitty → Sixel → 텍스트 순서 유지 |
| 명시 텍스트 / Kitty·Sixel | 텍스트는 probe 0회. 그래픽은 tty이고 basic이 아닐 때만 시도하고 실패하면 기존 `--surface box` 안내 유지. WezTerm·Konsole의 잘못된 Kitty 결과 제외 |

CLI 명시값(`--surface auto` 포함) → 유효한 환경값 → Auto 순서로 권고한다. `src/main.rs:68-69,171-172,221-222,250-251,473-474`가 모두 Auto를 기본 주입하므로 생략과 명시를 구분해야 한다. 선택값으로 받은 뒤 기존 `SurfaceArg` 파서로 환경값을 한 번 해석한다. 잘못된 환경값은 경고 한 번 후 Auto로 진행하고 명시 CLI 오류는 기존 clap 오류로 남긴다. `flow`는 실행 시작 전 결정한다(`src/tui/mod.rs:434-436`). `--list`·export·verify·play에는 적용하지 않는다.

`Screen::probe`, `run_pnr`, `run_flow_with_options`, `run_lab`와 레슨 전환에 동일한 정책이 필요하다(`src/tui/mod.rs:237-244,351-352,435-436,445-477`, `src/tui/app/mod.rs:560-574,661-684`). 기존 순수 resolver와 `TerminalCaps::default()` 호출의 결과를 고정하고 실제 진입점에서만 환경을 주입하면 테스트가 호스트 환경을 읽지 않는다. 레슨 전환에도 주입값을 보존한다.

### FJ-12. probe 복구와 화면 복구를 나눠 플랫폼별로 검증한다

- 캐시의 `ratatui-image 12.0.0/src/picker.rs:59,133-140,166-176,388-405,539-584,597-602`에서 기본 2,000 ms, Unix의 ICANON/ECHO 변경과 양 플랫폼의 조기 `?` 반환을 확인했다. `NoStdinResponse`가 바깥에서 기본 picker 성공으로 바뀔 수 있다. 성공 여부와 무관하게 probe 범위를 끝낼 때 복원한다. `cap_parser.rs:115-118`은 이름만 만들고 실제 SHM 쓰기는 `:196-211`이다. 원격은 옵션 자체를 `None`으로 하고 `src/render/gfx.rs:138-140,382-386`의 송신도 같은 원격 판정을 사용한다.
- Unix `crossterm 0.29.0/src/terminal/sys/unix.rs:126-139,160-168`은 최초 상태만 저장한다. 같은 tty에서 먼저 raw로 바꾸면 Picker가 같은 두 비트를 다시 끌 뿐이다. 정상 반환에는 내부 복원, 타임아웃에는 외부 guard가 유효하다. **이번 probe가 활성화한 경우만** Drop에서 해제한다. 이미 raw인 호출자가 있으면 중복 해제로 세션을 깨뜨린다. 활성화 실패 시 보호 없이 probe하지 않는다.
- Windows `picker.rs:423-447`은 원래 모드를 캡처하지만 `terminal/sys/windows.rs:18-50`의 disable은 LINE·ECHO·PROCESSED 세 비트를 전부 켠다. 통상 콘솔 복구와 임의 원래 비트의 정확한 복구를 구분한다. 기존 raw 진입은 유지하고 혼합 모드의 완전 복원은 완료 조건에서 분리한다.
- `crossterm/src/event.rs:321-375`의 ANSI enable은 1000/1002/1003/1015/1006이고 disable은 역순이다. Unix에서 1000/1002/1006만 켜면 해제도 그 셋만 역순으로 보낸다. Windows는 WinAPI enable/disable 쌍을 유지한다. `src/tui/mod.rs:665-674,694-713`의 복구는 실제 활성화한 기능만 해제한다. dumb·vt100에서는 마우스 시퀀스를 아예 보내지 않는다. 로딩 취소나 play 종료에 불필요한 해제열을 쓰지 않는다.
- `FrameSink`의 begin과 end 모두 같은 조건으로 묶고 빈 프레임·실패 경로에는 미전송 begin의 end를 남기지 않는다(`src/tui/mod.rs:550-578,1531-1564,1594`). RGB 변환은 `:628`의 draw 클로저 안에서 render 후 diff 전에 fg/bg에 적용한다. `!truecolor`에서 256색은 6³ 색상과 24단계 회색 중 가까운 값으로, dumb은 Reset으로 보낸다. VTE 5204에서는 DECSET 2026 양쪽 모두 생략한다. `U+10EEEE`는 삭제 escape가 앞에 붙을 수 있어 `contains`로 fg만 제외한다(`src/render/gfx.rs:29,285-302,424,538-544`). `loading.rs:285-288,396-405`는 별도 draw이지만 현재 `view.rs:21-22`의 Cyan/DarkGray를 쓴다. 별도 RGB 변환은 필요 없다. `g`와 Split 이탈 시 그래픽을 쓰던 pane만 clear한다(`navigation.rs:448-451,539-554`).

### FJ-13. 원문 보기의 선택 방법과 I/O 경계를 정한다

계획 55, 159의 `sililand_core::io::open_buf`는 없다. `crates/sililand-core/src/io.rs:59-72,230-247`에 `open_buf_maybe_gz`와 `open_buf_tracked`가 있다. `src/tui/inspector.rs:58-87,106-136,861-885`의 Stages는 줄바꿈된 텍스트다. 선택 커서가 없고 `src/tui/input.rs:157-159,224-225`의 Enter는 ruler 또는 drill-down으로 간다.

1. Inspector 포커스에서만 현재 보이는 첫 단계에 표시를 두고 Enter로 해당 원문을 펼치도록 제안한다. 스크롤로 첫 단계가 바뀌면 표시도 옮긴다. 줄바꿈 후 화면 행과 stage 인덱스를 연결하고 다른 영역의 Enter는 보존한다. 접힌 행과 연속행의 숫자 모두 확인할 수 있어야 한다. `LIST_ROWS=200`은 불일치 **표시**에만 적용한다.
2. draw·스크롤마다 파일을 다시 열지 않는다. gzip은 뒤쪽 한 줄에도 앞부분 전체를 해제한다. 명시 요청 시 기존 백그라운드 읽기 흐름을 사용해 필요한 구간까지만 읽고, 한 번에 진행 중인 요청과 최근 결과만 유지한다. 동일 경로 재로딩·다른 경로 전환 때 오래된 응답을 버린다. 대형 입력에서 연속 요청마다 전량 재해제하거나 원문 전체를 캐시하지 않는다.
3. `source_path=None`은 모든 메모리 파싱에 해당한다. `lab_guide`가 있는 경우만 내장 예제로 표시하고 가능하면 `src/lab.rs:35`의 내장 문자열에서 그대로 보여 준다. 일반 메모리 입력은 제공된 이름과 행만 남긴다. 파일이 사라졌을 때 해당 preview만 실패시키고 제어문자는 화면에 문자로 이스케이프한다. `timing.rs:530-540`의 `source`에는 전체 경로가 올 수 있으므로 제목도 `inspector.rs:1243-1251`처럼 basename만 쓴다.

### FJ-14. 경로 순서·활성 pane·요약 캐시를 함께 갱신한다

- `src/tui/sta_state.rs:38-52,96-108,164-198`은 경로 벡터 자체를 정렬한다. `analysis.rs:83-89`는 CTS 순서를 한 번 맞춘다. `tests/perf_h1_dogfood.rs:230-265`의 `[0,2,1]`에서 두 번째는 원본 #3이다. audit도 이 매핑을 한 번만 적용한다. `timing.rs:161,457`의 index는 **수락된 경로** 번호다. 탈락한 Startpoint까지 세는 번호가 필요하면 별도로 기록한다.
- `src/tui/sidecar.rs:43-49,73-75,207-215`의 Timing에 audit을 함께 전달한다. 그 외에도 `app/mod.rs:453-455,573-580`, `app/overlays.rs:86`, `src/lab.rs:576-589`가 진입점이다. Lab 3·6의 중복 파싱을 한 번의 audit 파싱으로 묶고, 기존 `set_sta`·`merge_timing_with_cts`로 받은 경로도 값으로 가능한 검사는 수행한다. audit 없는 경로에 ‘parse까지 전부 일치’라고 쓰지 않는다.
- `app/overlays.rs:209-211,335-357`은 오른쪽 schematic 결과를 버린다. Compare의 Gate 요약을 따로 보관하고 `inspector.rs:658-662`의 선택/포커스 규칙으로 읽는다. `set_view`·경로 변경·재결합·계층 이동·성공한 reload에서 숨긴 pane과 Inspector 캐시를 무효화한다. `app/navigation.rs:218-228,314-325,448-474`의 layout 재질의 생략과 `app/mod.rs:872-924`의 재연결을 고려한다. 같은 화면에서 카메라만 움직일 때 산술을 다시 계산하지 않는다.
- `src/schematic/mod.rs:1283`, `src/tui/app/mod.rs:216-220`의 기준은 instances+assigns+ports **합계 > 50,000**이다. 요약 카드에서 overlay가 생략돼도 scene 없는 해석 결과를 Inspector에 공급한다. 빈 summary는 0건 일치가 아니다.

### FJ-15. 학습·시뮬레이션 표지가 실제로 남는 지점을 고른다

- `src/tui/view.rs:209-225,338-355`와 `inspector.rs:1147-1190,1196-1235` 기준으로 80열에서 카드 안쪽은 26열이다. Lab 3 Split은 본문 21행, 기존 카드 9행, 테두리 2행이라 HUD에 10행이 남는다. 계획 147의 영어 문구가 2행을 쓰면 8행이 되어 최소 9행인 HUD가 사라진다(`tests/l3_lab_e2e.rs:190-197,459-468`). `[Lab N/10 DEMO]`와 고정 `Inspector [DEMO]`만으로 충분하다. 카드에 추가할 때는 한 줄 이내로 한다.
- `src/tui/view.rs:443-508`은 매번 2번 위치에 배지를 삽입한다. 좁은 창에서 정상 STA 문자열을 유지하고 실제 오류 시 PT 수와 DEMO/SIM을 먼저 보인다. HUD가 포커스나 폭 때문에 숨을 때도 P&R 모드에 MODEL 표시가 남아야 한다. `:845-868`은 `P&R HUD [MODEL]`과 숫자 뒤 `grid`로 기존 검색 문자열을 살릴 수 있다.
- `src/tui/sandbox.rs:115-126,139-151`은 VCD를 교체·복원한다. 상단, Inspector, Wave, Activity의 표시만 `sandbox.is_some()`에 따라 바꾼다(`view.rs:490`, `inspector.rs:309`, `waveform.rs:196`, `analysis.rs:186-193,375-380`). 일반 VCD·단축키·저장 형식은 유지한다. `tests/sim_sandbox.rs:327,586`은 엔진과 파형 내용 검사다. 실제 화면은 `tests/tui_sandbox.rs:118-151`과 Lab 7로 검증한다.

## 보완 권고와 범위 조정

| 번호 | 권고와 근거 | 제외·유지 시 사용자가 보는 결과 |
|---|---|---|
| **RJ-01** | 메일 P0의 첫 완료 범위를 timing 원문·산술·투영·reference, DEMO/SIM/MODEL, 실제 결측·단위, 원격 안정화로 명시한다. 계획 4–7, 88, 157의 ‘모든 값’을 유지하면 별도 후속 작업까지 완료해야 한다. | 첫 단계에서는 timing·SPEF 중심으로 출처를 추적한다. SAIF·power의 키별 `ActivitySpans`, SDF interconnect별 줄은 후속으로 빼면 해당 항목은 파일/계산 표지만 보인다. `Vec` 자체도 루트 공간이 필요하며 선택 로더가 절약하는 것은 원소 할당이다. |
| **RJ-02** | `CellLibrary.sources/file_idx`는 여러 라이브러리의 채택 위치까지 보여 줄 때 추가한다. `crates/sililand-liberty/src/lib.rs:43-65,552-562,591-598,706-709`에서 병렬 파싱 뒤 순서대로 덮어쓴다. 유지 시 최종 채택 셀과 핀에 같은 파일을 연결하고 `u16` 축소로 다른 파일을 가리키지 않게 한다. | 단일 파일만 지원할 때 다중 입력의 출처를 첫 파일로 단정하지 않는다. `inspector.rs:233-245,297-304`의 Pin Load는 확인된 입력 핀 중 cap 있는 수, Cell Area는 전체 instance 중 area 있는 수를 표시한다. |
| **RJ-03** | `crates/sililand-phys/src/def_lef.rs:38-44,110-128,859-887,913`의 `has_lef_size` 수정은 유지한다. MACRO에 SIZE를 끝까지 읽은 기록을 남기고 `is_some_and`로 판정한다. `:694-709`의 pin·OBS는 보존한다. | 미기재는 `no LEF size`와 원점 표시가 된다. `crates/sililand-phys/src/hier.rs:850-856`, `src/sta/overlay.rs:1322`, `src/tui/inspector.rs:1124`가 실제 소비자다. `src/phys/mod.rs:61-71`의 fallback은 `inspector.rs:1104`와 `view.rs:613` 양쪽에서 Bounds로 표시한다. |
| **RJ-04** | `sdf.rs:20-35,48-59,80-90`은 typ→max→min 대표값의 최댓값을 구한다. `Cell max`만 쓰면 max corner로 읽힌다. `inspector.rs:979-1010`의 길이 2 조건은 빈 net에서는 살아 있고 cell에서는 두 필드를 먼저 넣어 도달하지 못한다. 명시적으로 실제 arc와 두 집계의 유무를 검사한다. | 대표 corner와 집계 범위를 구별하고 빈 선택에만 안내한다. `SdfCell` 자체는 계획에 line이 없으므로 IOPATH 행만 약속하거나 CELL 시작 행도 별도 지정한다. |
| **RJ-05** | 단면 기본 폭 각주는 보류한다. `def_lef.rs:26,1112-1120`의 기본 폭과 `src/tui/cross_section.rs:670-675`의 절단 길이는 다르다. `crates/sililand-phys/src/cross_section.rs:53-59`에 폭 출처도 없다. | 사선 단면이나 명시적인 0.200 µm를 기본값으로 잘못 표시하지 않는다. RC 추정·결측 표시는 유지한다. GDS/OASIS 합성 이름은 `crates/sililand-phys/src/lib.rs:1389,1458-1472`의 기존 플래그로 `(ref)`를 붙인다. |
| **RJ-06** | `TJ-D5=B`로 줄인다. 계획 57의 자동 ASCII와 229의 opt-in도 서로 다르다. `src/render/box_tui.rs:24-39,122,477`, `minimap.rs:13`, `src/tui/loading.rs:46,362-367,396-405`만 바꿔도 `view.rs:446-451,833`, `inspector.rs:825,841,1166`, `cross_section.rs:567-583,827-832`, `waveform.rs:312-379`, `modals.rs:105,144,242`, `palette.rs:211`, `playground.rs:1590-1598`에 Unicode가 남는다. | 관측된 VTE에서는 UTF-8과 Braille을 그대로 쓴다. 비 UTF-8·모호 폭 2 환경을 위한 전면 ASCII 지원은 별도 범위다. `μ→µ` 치환만으로 폭 문제가 해결됐다고 판정하지 않는다. |

## 정책 결정 평가

| 결정 | 권고 | 적용 경계 |
|---|---|---|
| TJ-D1 | A 조건부 | 필드별 64비트 크기와 공개 리터럴 변경을 함께 명시하고 0.11.0에서 배포한다. 지금 버전은 유지한다. |
| TJ-D2 | A | Fanout·Cap·Trans 열 위치만 보존한다. PT의 해당 수치를 SPEF·Liberty 값과 같은 측정으로 취급하지 않는다. |
| TJ-D3 | A 조건부 | 원문 열기 동작과 비동기 읽기까지 포함한다. 행 번호만 제공하는 B는 즉시 원문 확인 요구를 남긴다. |
| TJ-D4 | B 조건부 | FJ-09의 판정표를 CLI와 공유한다. 상단 PT 배지에는 오류만, Inspector에는 검사 범위·누락도 표시한다. |
| TJ-D5 | B | 확인된 VTE의 핵심은 무탐침 Auto와 영구 Braille 선택이다. |
| TJ-D6 | A 필수 | 공개·합성 fixture만 사용한다. 내부 자료는 사용자의 업무 환경에서만 실행하고 원문·덤프·로그를 반입하지 않는다. |

## 소유권·컴파일 충돌 점검표

`+`는 `..Default`나 `..clone()` 등 갱신식이다. 아래 행은 정의·함수 반환형을 제외한 이름 명시 리터럴이다. `tests/` 안의 T1 완전 리터럴 48개 중 3개는 `CellLibrary`다. `benches/`에는 대상 리터럴이 없다.

| 소유 | 파일과 행 | 생성 대상 |
|---|---|---|
| T1 | `crates/sililand-core/src/ir.rs:478,484,492,500,511` · `crates/sililand-liberty/src/lib.rs:552,591,706+` | CellMeta, CellPinMeta, CellLibrary |
| T1 | `crates/sililand-spef/src/lib.rs:498` · `timing.rs:208,456,489` | NetParasitics, TimingReport, TimingPath, TimingPoint |
| T1 | `sdc.rs:299+,469,494,506,529,644+` · `sdf.rs:324+,887` | SdcConstraints, ClockDef, GeneratedClockDef, IoDelay, TimingException, SdfData, SdfIoPath. `sdf.rs:108`의 Self도 갱신 |
| T1 | `cts.rs:150,175,203,258` · `power/report_power.rs:173+,176` · `power/saif.rs:66+` | PathSkew, ClockDomainSkew, ClockSink, ClockEdge, ActivityMap, PowerSummary. CtsReport는 builder의 Default 사용 |
| T1 | `tests/cross_section.rs:1131` · `tests/perf_f2_spef_overlays.rs:194,480+,541+` · `tests/tui_spef_rc.rs:47,77+,79` | NetParasitics, ActivityMap, SdcConstraints, ClockDef |
| T1 | `tests/cts_skew.rs:151` · `tests/congestion_power.rs:1128+` · `src/tui/analysis.rs:636+` · `power/activity.rs:53`(Self 갱신) | ClockEdge, ActivityMap. 공개 필드와 Default 유지 시 마지막 둘은 편집 불필요 |
| T1 | `tests/perf_h1_overlay.rs:153,163+,173,181,183,212,221+,240,246,251,253,272,280+` | ClockDef, SdcConstraints, TimingPoint/Report/Path, SdfIoPath/Data, ClockSink/Edge, CtsReport, ClockDomainSkew, IoDelay |
| T1 | `tests/sta_overlay.rs:112,122,124,147+,151,160,193+,201,766+,767` | TimingPoint/Report/Path, SdcConstraints, ClockDef, IoDelay, SdfData/IoPath, TimingException |
| T1 | `tests/sta_parsers.rs:545,554,564,581,594,603` · `tests/vcd_overlay.rs:434+,436,444,452,454` | ClockDef, GeneratedClockDef, IoDelay, TimingException, SdcConstraints, TimingPoint/Report/Path |
| T1 | `tests/synopsys_netlist.rs:77,96,105` · `tests/synopsys_schematic.rs:26,36,59` · `tests/synopsys_tui.rs:23,34+,41+,53,66+,101` | CellPinMeta, CellMeta, CellLibrary |
| T1 → T2B | `tests/tui_sta.rs:83,94,125,136+,138,144,158,167+,183+,188` | TimingPoint/Path/Report, SdcConstraints, ClockDef, IoDelay, TimingException, SdfData/IoPath. T1에서 생성부를 먼저 고친다. |
| T3 | `src/render/mod.rs:273+,280+` · `src/tui/app/tests.rs:1366+` · `src/tui/mod.rs:1718` · `tests/pnr_integration.rs:521+` · `tests/render_surfaces.rs:1066,1475+` | TerminalCaps. `src/render/mod.rs:162,174`의 Self도 확인 |
| T3 확장 시 추가 충돌 | `tests/cross_section.rs:1262` · `tests/perf_f4_render_svg.rs:201+` · `tests/perf_g4_parallel_io.rs:191` · `tests/phase4_integration.rs:950,1085` · `tests/render_v2_visuals.rs:744` · `tests/v2_visual_e2e.rs:110` · `tests/v3_label_e2e.rs:656` | TerminalCaps. 권고안에서는 모두 유지 |

| 파일 경계 | 단일 책임과 순서 |
|---|---|
| `src/main.rs` · `src/tui/mod.rs` | T2A가 main의 verify·export·명시 surface 구분을 맡는다. T3는 tui/mod의 Screen·resolver·FrameSink·복구를 맡는다. 환경변수까지 완료되는 시점은 main 연결 후다. T3만으로 완료하려면 main의 surface 부분을 T3에 먼저 배정한다. |
| `src/tui/app/mod.rs` · `src/tui/app/navigation.rs` | Lab 환경 보존은 필요 시 T3 → T2B 순차 인계다. navigation은 **T2B 단독**으로 두고 계획 123의 조건부 소유를 삭제한다. T3 단독 완료 조건에서 `g`·Split clear는 통합 시점으로 옮긴다. |
| `src/sta/mod.rs` · `src/sta/overlay.rs` · `src/sta/cts_overlay.rs` | T1은 crate API, T2A는 앱 재노출·해석·단위·diff, T2B는 CTS 문구와 소비부다. `Sch::find`와 `Phys::find`를 사용하는 CTS·SDC는 행 종류를 모르는 기존 호출로 유지할 수 있다. 기존 `find`와 `ResolvedPoint`를 바꾸면 `cts_overlay.rs:57,113,280` 수정도 **T2A**에서 끝낸다. `MatchKind::ExactLeaf` 사용처를 남겨 두고 variant를 지우면 중간 빌드가 깨진다. |
| 테스트 | T1 → T2A의 `perf_h1_overlay`·`sta_overlay`, T1 → T2B의 `cts_skew`·`cross_section`·`synopsys_tui`, T3 → T2B의 `pnr_integration`·Lab 3종은 순차 인계한다. 기능 변경과 기대값은 같은 단계에 둔다. |

## 데이터 배치와 하위 소비자

x86_64 MSVC용 rustc 1.99.1에 기존 필드와 제안 필드를 각각 입력해 컴파일 시간 크기 단언을 확인했다. `SmolStr`·`Option<SmolStr>`은 각 24 B, `Option<DelayTriplet>`은 48 B였다.

| 타입 | 기존 → 제안(B) | 근거 |
|---|---:|---|
| NetParasitics | 56 → 56 | `24+24+4+4`로 가득 찬다. bool을 더할 공간은 없다. |
| TimingPoint | 88 → 88 | 문자열 두 개 48, 선택 실수 두 개 32, bool·edge·행 |
| IoDelay | 64 → 64 | SmolStr·Vec·f64와 kind·min·max·행 |
| SdfIoPath | 176 → 176 | 문자열 세 개 72, triplet 두 개 96, edge·행 |
| CellMeta / CellPinMeta | 각각 72 → 72 | CellMeta는 `line:u32`와 `file_idx:u16` 모두 포함 |
| ClockDomainSkew | 96 → 96 | 문자열과 두 Vec, 선택 실수, 종류·edge·ideal·행 |

이 결과는 해당 타깃의 필드 배치다. 실제 crate의 크기 게이트는 64비트에서 실행하고 별도 벡터·audit·해시 테이블까지 0 B로 계산하지 않는다. `cts.rs:195-217,258-266`의 min/max는 극값이 바뀔 때 행도 함께 바꾼다. 차로 복원한 delay와 skew는 계산값이며 clock 행은 근거로만 표기한다.

`../silista/Cargo.toml:9-13`은 경로 의존성이고 timing과 netlist의 기본 기능을 끈다. `../silista/src/check.rs:63-74,101-103,193,240`, `diff.rs:70-71`, `summary.rs:39`, `explain.rs:101-105,300-301`, `hotspots.rs:45-46,157`, `model.rs:43-47,114-128,185-186,322-323`에서 load/parse·field read·2종 상태 match를 사용한다. 대상 구조체 직접 리터럴·완전 분해·`from_nets`·대상 전체 동등성 단언은 찾지 못했다. 기존 반환형과 단위 의미를 유지하면 소스 수정 없이 연결할 수 있다. 별도 worktree에서 상대 경로가 원래 checkout을 보지 않는지 smoke 전에 확인한다.

## 현실적 LOC·분할 재추정

Playground P0-A는 예상 650–900행에서 실제 1,579행, P0-B는 900–1,350행에서 2,303행이었다. 중간값 대비 각각 2.04배, 2.05배다. 계획 5의 상한에 일괄 배수를 곱하면 resolver·preview의 누락 작업과 줄일 기능이 섞인다. 아래는 **rustfmt 후 제품 코드 추가·수정 행** 추정이며 테스트·문서는 별도다. 중단선은 권고 범위 핵심 N의 3배다. 초과 시 기능을 더 분리한다.

| 트랙 | v1.0 예상 / 기존 중단선 | 원안 전체 재추정 | 권고 핵심 N → 통합 예상 | 분할별 핵심과 중단선 |
|---|---:|---:|---:|---|
| T1 | 550–800 / 1,900 | 1,650–2,400 | 800 → 1,100–1,550 | timing·audit·단위 480 / 1,440, SPEF·SDC·결측 320 / 960 |
| T3 | 350–550 / 1,300 | 900–1,450 | 400 → 540–800 | 환경·probe 220 / 660, 색·sync·마우스 180 / 540. ASCII 제외 |
| T2A | 500–750 / 1,800 | 1,750–2,650 | 1,100 → 1,500–2,150 | 산술·CLI 360 / 1,080, 투영 450 / 1,350, ref 정렬·diff 290 / 870 |
| T2B | 550–850 / 2,000 | 1,600–2,450 | 850 → 1,170–1,700 | 표지·수치 260 / 780, pane·parity 330 / 990, preview 260 / 780 |

추천 순서는 `T1 ∥ T3 → T2A → T2B`를 유지한다. 표의 세부 작업은 같은 파일을 순차 인계하는 검토 단위다. T1의 공개 diff를 T2A로 옮긴 비용은 한 번만 반영했다. 계획 7의 전 범위를 그대로 채택할 경우 RJ-01·02의 후속 출처 작업을 별도 병합 단위로 복원하고 원안 전체 열로 산정한다.

## 추가 검사·상태·옵션의 필요성

| 판정 | 일상 사용에서 만나는 조건 | 화면 또는 명령 결과 |
|---|---|---|
| 유지 | 보고서 열 충돌·누락·wrap·단위·반올림·상태 모순 | 한 번의 audit에서 원문 위치와 오류를 보여 준다. 재시도 상태나 별도 영수증은 만들지 않는다. |
| 유지 | `--timing` 단독, 설계/`--layout`·`--lef` 추가, `--path`·`--include-clock`·`--strict`·`--tol`·`--ref`·`--format` 선택 | 선택한 범위와 차이를 텍스트나 JSON으로 출력한다. `LIST_ROWS`로 CLI 결과·오류 수를 자르지 않는다. |
| 유지 | Lab·sandbox·P&R, 실제 입력의 결측·모델값·부분합 | 고정 표지, 근거 행, 계산값·관측 범위·가정 단위·`-`를 구분한다. |
| 유지 | 경로 이동·화면 교체·대형 회로·원문 펼치기 | 현재 pane 결과만 읽고 큰 gzip에서도 키 입력을 유지한다. |
| 유지 | 알 수 없는 tty, 원격 SHM, sync 미지원, 마우스 이동 폭주, Kitty 전환 | 자동 질의를 생략하고 텍스트 선택·색상·복구를 지원한다. 명시한 그래픽이 불가능하면 한 번 안내한다. |
| 축소 | 계획 111, 114의 터미널 제품별 추정, `SILILAND_NO_SYNC`, 300 ms 고정 | 실제 VTE·mux·SSH·로컬 그래픽 분기부터 검증한다. 추가 환경 스위치는 보류하고 300 ms는 느린 정상 응답을 놓치는지 측정한 뒤 채택한다. |
| 후속 | ASCII 두 옵션, 전체 키별 출처 테이블, 단면 폭 각주 | RJ-01·02·05·06의 제한을 완료 기준에 반영한다. |

## 누락된 게이트/계약

기존 계획 173–185의 빌드·테스트·clippy·bench·패키지·비공개 자료 제외 게이트는 유지한다. 다음은 구현 후 확인할 항목이다.

- [ ] **독립 빌드** — 각 Wave 1 worktree에서 `cargo check --workspace --locked --all-targets` 후 통합한다. `Cargo.toml:61-62`가 계획·리뷰 제외 줄이다. `git diff 6282537..HEAD`가 놓치는 미추적·미커밋 파일도 검사한다.
- [ ] **값과 출처** — 일곱 실타입 크기, parse/load·gzip·CRLF·동일 보고서 반복, wrap 수치 행, COND 내부 여는 행, 중복 Liberty 최종 채택을 검증한다. SPEF는 정렬 반전·동률·중복 이름·64비트 경계·명시 0·무저항·양 파싱 루트·`from_nets`를 구분한다.
- [ ] **실제 회귀** — `tests/congestion_power.rs:731-746,835-878`, `tests/sta_parsers.rs:745-796`, `tests/cts_skew.rs:151-156`의 의미를 명시한다. 없는 SIZE와 명시 SIZE의 원점·bbox·Inspector를 비교한다.
- [ ] **verify** — FJ-09의 다섯 경로, gate·RTL과 두 DEF, SDC 없는 DEF alias, 잘못된 pin·net·edge, 회로도 없는 검사, `--strict`와 `--include-clock` 조합을 검증한다. 혼합 정밀도·ps/ns·정확한 오차 경계·참조 자기 비교·중복 키·한 행 삽입·삭제·변조·잘린 파일·잘못된 N·JSON·종료 0/1/2와 export stderr를 고정한다.
- [ ] **기존 overlay** — `tests/sta_overlay.rs:345-357,399-410,491-494,516-538,571-588`와 `tests/perf_h1_overlay.rs:312-330,428-437,491-492`는 버스·투영·CTS·화살표·통합 장면을 검사한다. `ExactLeaf` 세분화 시 객체와 단계 순서를 그대로 단언한다.
- [ ] **터미널** — 주입한 env로 VTE 5204와 빈 변수, SSH+kitty, screen·tmux, Windows TERM 없음, 비 TTY, 강제 텍스트·잘못된 환경값을 검증한다. `src/render/mod.rs:269-294`, `tests/render_surfaces.rs:1081-1139,1462-1488`, `tests/pnr_integration.rs:521-542`, `tests/tui_lab.rs:581-604`, `tests/a3_palette_lab.rs:255-267`, `tests/l3_lab_e2e.rs:233,265,300,379,447,512-567`의 기존 성공·거부 조건과 레슨 전환을 유지한다.
- [ ] **복구** — Unix PTY에서 무응답·정상 응답·기존 raw의 전후 tty 설정, Windows 콘솔의 입력과 마우스를 비교한다. sync 양쪽·유휴 0회 쓰기·RGB fg/bg·Kitty 첫 셀/캐시·Sixel 이탈·로딩 취소를 확인한다.
- [ ] **TUI** — 80×24와 120×40에서 Lab 1–10, 카드 스크롤·HUD·SIM 종료 후 VCD 복원을 확인한다. `tests/tui_lab.rs:296,367-378,411-448`, `tests/a3_palette_lab.rs:260,351`, `tests/l3_lab_e2e.rs:169-204,287-300,338-345,461-468`, `tests/pnr_integration.rs:413,438,460-469`, `tests/phase4_integration.rs:555`, `tests/tui_waveform.rs:857-875`를 함께 대조한다.
- [ ] **문자열과 단위** — `tests/tui_sta.rs:433-446,554-575,628-672`, `tests/sta_e2e.rs:244`, `tests/perf_h1_dogfood.rs:312-313,351-355`, `tests/cts_skew.rs:551-554,654`, `tests/synopsys_tui.rs:374-406`, `tests/cross_section.rs:1143-1147`, `tests/tui_spef_rc.rs:364-378,468-470`의 수치·단위 검증을 유지한다. `tests/tui_sta.rs:646`의 rise/fall 사이에 corner가 끼거나 `tests/synopsys_tui.rs:378-396`의 Load Cap이 Pin Load가 되면 양쪽 기대값도 함께 갱신한다. `μ`를 치환하면 `tests/phase4_integration.rs:183,296,344,514`, `tests/tui_drc.rs:429-459`까지 포함한다. 기존 문자열이 없어야 통과하는 검사도 새 표기로 갱신한다.
- [ ] **상태 전환** — `[0,2,1]` 정렬, Split→단일→경로 변경→복귀, Compare 우측 선택, reload 성공·실패, 50,000/50,001, gzip 뒤쪽 원문·동일 파일 교체·Enter 복귀를 검증한다. `../silista`의 경로 의존성이 통합본을 가리킨 뒤 13개 테스트와 clippy를 실행한다.

## 검토 시 실행한 확인

- 작업 위치·Git 루트·HEAD·상태와 지침, `anti-defensive-build` 본문과 두 참고 문서를 확인했다. 두 저장소 모두 CodeGraph 인덱스가 없어 `git grep`과 파일별 행 대조, 다중행 리터럴 검색을 사용했다.
- `Cargo.lock`을 TOML로 읽어 HEAD와 비교했다. 전체 **362개**, 외부 `(name, version, source)` **352개**, 대칭차 **0개**다. 계획 180의 `unsafe` 검색은 종료 1이었다. `../silista/src`의 테스트 표시는 13개다.
- 기존 타입 필드와 캐시의 `smol_str 0.3.7` 표현을 표준입력으로 조합해 `rustc --emit=mir=-`의 크기 단언을 통과했다. 두 공개 timing fixture의 증분 합·누계·slack과 `alu_syn.vg`의 명명 핀 연결을 메모리에서 독립 대조했다. 터미널 동작은 잠긴 버전의 캐시 소스를 추적했다.
- 검토 산출물은 이 문서 한 개다. 제품 코드·테스트 추가 0행, 추가 실행 가드 없음. Cargo 빌드·테스트, 실제 PTY·Windows 콘솔 실험, 미구현 verify와 내부 데이터 실행은 하지 않았다. 위 체크박스는 구현 후의 검증 항목이다.
