# Phase L1 v1.0 독립 아키텍처·품질 검토

**수정 후 착수 권고. 필수 수정 12건, 보완 권고 5건.** L1.0의 공개 타입이 컴파일되지 않고 Zig 액션 교체로는 Node 20 선언이 남는다. L1-A의 레지스터 기대 집합과 L1-C의 단독 Gate 분석 경로에도 실제 픽스처로 재현되는 문제가 있다. 모듈 분리, 기존 렌더 API, 레이어 번호, 세 트랙의 파일 소유권은 유지할 수 있다.

검토 기준은 `main@f7306c9` (`v0.3.0`)과 작업 트리의 계획서 3개다. `L1:194`는 `docs/PHASE_L1_PLAN.md:194`를 뜻한다. L2·L3도 같은 표기를 쓴다. L1 전체 630행을 대조하고 지정된 `anti-defensive-build` §7에 따라 목표 달성이나 기존 동작을 막는 결함과 보완 의견을 분리했다.

- Windows에서 현행 라이브러리를 연결한 `rustc 1.99.1` 표준 입력 예제로 타입 오류를 확인했다. `LoadConfig::load`로 읽은 실제 IR의 연결·방향·Liberty 메타데이터를 추출해 도달 집합과 집계를 독립 계산했다. Gate 씬에 잘못된 설계를 전달하는 SPEF 호출도 별도로 재현했다.
- 기준 코드 검증 결과는 아래에 정리했다. L1 브랜치 구현과 원격 릴리스 실행은 검증 대상에 포함하지 않았다. 소스·테스트·계획서 변경은 0건이다.

## 필수 수정

### 1. L1.0에서 `CompareMap`의 `Default` 파생을 제거한다

`L1:194-202,542-552`의 구조체를 현행 `sililand::ir`과 컴파일하면 `rtl_module`과 `gate_module` 각각에서 `E0277: the trait bound ModuleId: Default is not satisfied`가 난다. `src/ir.rs:7-23`의 ID 매크로에 `Default`가 없다. 기존 `CrossProbeMap`은 `Option<ModuleId>`다(`src/phys/cross_probe.rs:7-10`).

`CompareMap`만 `#[derive(Debug, Clone)]`으로 두고 스텁과 합성 맵에 전달받은 두 ID, 빈 맵 둘, 카운트 둘을 명시한다. 공통 ID에 기본값을 추가하면 RTL top이 3인 예제에서 0을 잘못 쓰기 쉽다. `CompareSummary`의 `Vec`·`Option`과 `ConeDir::Off`의 기본값은 유효하다. 경고 차단 게이트에서는 스텁의 미사용 매개변수에만 `_`를 붙인다.

### 2. Zig의 버전 갱신과 Node 20 제거 조건을 일치시킨다

`L1:16,76-80,492,542,548`과 `.github/workflows/release.yml:109-112,179-190,211-215,306-310,328-331`의 **4종 6곳**을 대조했다. `git ls-remote`로 태그가 가리키는 전체 커밋을 확인하고 교체 전후 커밋의 `action.yml`을 비교했다. 네 SHA가 모두 맞고 현재 전달하는 입력 키는 모두 유효하다.

| 제안 버전과 고정 커밋 | 이 워크플로의 입력과 동작 | 판정 |
|---|---|---|
| [mlugg/setup-zig v2.2.1](https://github.com/mlugg/setup-zig/blob/d1434d08867e3ee9daa34448df10607b98908d29/action.yml#L3-L30) · `d1434d08867e3ee9daa34448df10607b98908d29` | `version: 0.13.0`과 `use-cache: false` 유지. 새 `cache-size-limit`은 기본 2048. 28행의 `runs.using`은 여전히 `node20`이다. | 입력 호환. Node 20 제거 목표 미달 |
| [actions/upload-artifact v7.0.2](https://github.com/actions/upload-artifact/blob/cf430e030ddbb5b0abf93d22962f4752f3646cd9/action.yml#L4-L75) · `cf430e030ddbb5b0abf93d22962f4752f3646cd9` | `name`, `path`, `if-no-files-found: error` 유지. `archive` 기본값은 `true`라 `staging` 디렉터리와 `release-staging/*`가 기존 이름으로 묶인다. [v7의 단일 파일 제한](https://github.com/actions/upload-artifact/releases/tag/v7.0.0)은 `archive: false`에 적용된다. | Node 24, 입력 변경 불필요 |
| [actions/download-artifact v8.0.2](https://github.com/actions/download-artifact/blob/9000827ccba6bdab643e8b6fd33ac0654aef8333/action.yml#L11-L53) · `9000827ccba6bdab643e8b6fd33ac0654aef8333` | `path`, `pattern`, `merge-multiple: true` 유지. `skip-decompress: false` 기본값으로 외부 ZIP을 풀어 `dist/<package>`와 `release-assets/*`를 유지한다. [v8의 호환성 변경](https://github.com/actions/download-artifact/releases/tag/v8.0.0)으로 해시 불일치는 경고에서 실패(`digest-mismatch: error`)로 바뀐다. | Node 24, 무결성 기본값 유지 |
| [softprops/action-gh-release v3.0.6](https://github.com/softprops/action-gh-release/blob/76df9a0d4636bcedaa4271df5a97749b18adabf5/action.yml#L27-L79) · `76df9a0d4636bcedaa4271df5a97749b18adabf5` | `files: release-assets/*`와 `generate_release_notes: true` 유지. 주석 태그 객체 `ceb6a26…`를 역참조한 커밋이 계획의 SHA다. | [Node 24](https://github.com/softprops/action-gh-release/releases/tag/v3.0.0), 기존 권한·입력 유지 |

[GitHub 러너의 Node 24 전환](https://github.blog/changelog/2025-09-19-deprecation-of-node-20-on-github-actions-runners/)과 액션 메타데이터의 선언을 구분한다. 위 결과로 Zig 실행 실패를 단정할 수는 없다. 확인 시점에 `mlugg/setup-zig`의 `HEAD`와 `v2`도 같은 SHA였다. **Node 20 선언 제거가 완료 조건이면** Ubuntu 두 빌드에서 [Zig 공식 배포 목록](https://ziglang.org/download/index.json)의 호스트용 0.13.0 압축 파일을 고정 SHA-256으로 검증해 설치하는 단계로 바꾸고, 완료 조건을 액션 3종 갱신과 Zig 설치로 고친다. x86_64 Linux 호스트용 `zig-linux-x86_64-0.13.0.tar.xz`의 값은 `d45312e61ebcc48032b77bc4cf7fd6915c11fa16e4aad116b66c9468211230ea`다. 지정 SHA 네 개를 모두 유지하는 결정을 내리면 Zig는 버전만 갱신한 것으로 기록한다.

### 3. `tcl_outputs`의 한 번의 열거와 이벤트 순서를 구분한다

`L1:15,69-74,517,546,622`가 지적한 구간은 정확하다. `src/phys/flow.rs:970-995`의 네 DEF 조회와 뒤따르는 GDS 열거 사이에 `tests/flow_synopsys.rs:47-52,131-155`의 연속 rename이 들어갈 수 있다. 한 번의 열거와 고정 슬롯 방출은 그 구간을 없애고 **같이 발견한 파일들**을 정렬한다. [POSIX readdir 규약](https://man7.org/linux/man-pages/man3/readdir.3p.html)에 따르면 열거를 시작한 뒤 추가한 항목이 이번 결과에 포함될지는 미정이다. `src/phys/flow.rs:504-539,777-823`은 발견 즉시 이벤트를 보내고 다음 스캔에서 이미 보낸 키를 건너뛴다. 첫 스캔에서 GDS만 관측하면 뒤늦게 찾은 Route를 앞에 끼울 수 없다.

단일 `read_dir`는 유지한다. 가장 뒤 단계가 관측되면 그보다 앞선 **비어 있는 DEF 슬롯만** 고정 경로로 확인해 채운 뒤 방출한다. 이러면 먼저 rename되어 유지되는 파일을 같은 스캔에서 잡을 수 있다. 없는 Place·Cts를 기다리거나 앞선 단계가 나중에 다시 저장될 때 무시하지 않는다. 산출자가 역순으로 쓰거나 선행 파일 파싱에 실패한 경우까지 전역 정렬한다고 쓰지 않는다. `tests/flow_runner.rs:990-1013,1266-1275,1301-1314`의 Route 단독·연속 게시와 `src/phys/flow.rs:1146-1186,1206-1230,1247-1290`의 재읽기·디렉터리 제외·대소문자·최신 OASIS 선택을 보존한다. `extension`은 `src/phys/flow.rs:1114-1119`의 소문자 변환을 그대로 쓴다.

### 4. 레지스터 시드의 기대 집합을 실제 배선에 맞춘다

`L1:56,273-279,564` 중 `zero_flag` 19개와 `clk` 2개는 맞는다. `L1:279`의 `U_REG_0` Fanin에 `u_alu/*` 전부를 요구하면 실패한다. `fixtures/synopsys/alu_syn.vg:49-61,64-84`에서 `U3.B`가 읽는 `alu_result`의 드라이버는 `u_alu/U5`다. `U6 → U7 → zero_flag`와 `U_OBUF_0 → result_out`은 이 넷의 부하라서 역방향으로 갈 수 없다.

아래는 `mini_stdcell.lib` 적용, `show_pg=false`, 신호의 비트별 표현을 현재 IR의 `NetId`로 합친 결과다. 셀 수에 정지 FF도 포함한다. `R0/R1`은 각각 `u_rf/U_REG_0`과 `u_rf/U_REG_1`이다.

| 시드와 방향 | 셀 / 넷 | 정지 | 도달 포트 | 검산한 경로 |
|---|---:|---|---|---|
| `zero_flag` B | 19 / 19 | R0·R1 | `instr` | ALU 11개, RF의 U5·U6 및 두 FF, DEC의 U0–U3. `clk`, RF U0–U4, DEC U4·U5, 출력 버퍼 제외 |
| `clk` F | 2 / 1 | R0·R1 | 없음 | CK 두 핀에서 종료. Q 미전개 |
| R0 B | 22 / 22 | R0·R1 | `instr` | D ← `u_rf/n0` ← U3. RF U0·U1·U3·U5·U6 및 두 FF, DEC 6개, ALU 9개 |
| R1 B | 21 / 21 | R0·R1 | `instr` | D ← `u_rf/n1` ← U4. RF U2·U4·U5·U6 및 두 FF, DEC 6개, ALU 9개 |
| R0 F / R1 F 각각 | 18 / 17 | R0·R1 | `zero_flag`, `result_out` | 각 Q → U5·U6와 자기 유지 MUX → ALU → 양쪽 쓰기 MUX 및 출력. RF U3–U6 및 두 FF, ALU 11개, 출력 버퍼 |

두 B 행의 ALU 9개는 `u_alu/{U0,U1,U2,U3,U4,U5,U_MUX_0,U_MUX_1,u_add/0}`로 명시한다. 시드 FF를 방문 완료 처리한 뒤 출발하면 자기 피드백 정지를 잃는다. 처음에는 D 또는 Q의 넷만 넣고, 돌아온 FF는 셀 집합과 정지 집합에 함께 넣는다. R0의 `RN(1'b1)`은 넷이 없고 R1의 `RN(VDD)`는 내부 공급 넷이다.

### 5. 클록과 전원 핀은 신호 InOut보다 먼저 분류한다

- `L1:225-238,251,269-272,519,562`의 Liberty 분기와 `$dff.CLK`는 맞는다. 단, `tests/yosys_netlist.rs:450-451,481-482`의 `$_DFF_P_`도 `GateKind::Dff`이며 클록 입력은 `C`다(`src/yosys.rs:476-505,529-536`). 현재 폴백은 이 입력을 데이터로 전개한다. Liberty 없는 해당 내부 FF 형식의 `C`를 클록으로 처리한다. 이름만 같은 일반 조합 핀에는 적용하지 않는다. `clk_nets`로 들어온 Fanout은 클록 수신 셀까지 기록하고 그 경로로 출력을 전개하지 않는다. 정지 FF 여부와 클록 핀 여부는 독립 조건이다.
- `src/liberty.rs:357-372`와 `tests/synopsys_netlist.rs:248-249,262-263`에서 PG 핀의 기본 방향은 `InOut`이다. `alu_syn.vg:34-35,54-57,64-65`의 두 FF와 FA가 같은 VDD·VSS를 쓴다. `P`를 켠 뒤 L1 규칙대로 일반 양방향 간선을 만들면 `zero_flag` B가 19넷에서 21넷으로 늘고, FA 시드에서는 전원 레일을 통해 FA 자신까지 다시 들어온다. `RN` tie-off 제거만으로는 막을 수 없다.
- `show_pg`는 PG 도형과 핀 표시를 제어하고, 논리 경로는 공급망을 건너지 않도록 고정한다. 켠 상태에서 전원 연결도 강조하려면 해당 단자에서 끝낸다. 내부 공급 넷은 혼합 연결과 `AssignEdge`에서도 신호와 분리하고 외부 포트인 공급선은 기존 `!net.is_port` 조건을 따른다. `P`를 누르면 표시 중인 양쪽 씬과 활성 콘을 같은 설정으로 다시 만든다.
- `fixtures/yosys/02_counter_rtl.json:35-44`에는 `SRST`도 있다. **비클록 입력 전체**와 **D만**은 여기서 달라진다. L1의 일반 규칙은 비클록 신호 입력으로 통일하고, D만 남는다는 설명은 위 두 tie-off 사례로 한정한다.

### 6. 계층 매칭의 첫 구분자와 유일성 판정을 바로잡는다

`L1:299-313,575`의 `cuts(..., '/').next().or_else(...)`는 `u_alu.u_add/0`에서 `u_alu.u_add`를 고른다. 두 구분자의 첫 유효 위치 중 작은 값을 쓴다. `src/phys/cross_probe.rs:222-262`의 `cuts`는 이스케이프를 건너뛰지만 `plain`은 역슬래시를 모두 지운다. 입력이 아직 이스케이프돼 있으면 경계부터 찾고 비교할 조각을 정규화한다. Verilog 파서가 이미 처리한 이름은 `src/verilog.rs:222`를 따른다.

`src/phys/cross_probe.rs:51-77`은 정확 일치와 첫 세그먼트 매칭을 먼저 확정하고, 접미사 후보가 **양쪽에서 유일하며** 그 RTL이 비어 있을 때만 연결한다. 게이트 순회 중 즉시 배정하면 `a/u_rf`와 `b/u_rf` 중 먼저 나온 셀이 이기거나 뒤에 나온 `u_rf/U0`에 오매칭이 섞인다. 접미사 후보만 모아 마지막에 확정한다. 직접·접두 매칭은 1→N을 허용한다. 포트와 넷의 정확 일치 후 숫자 인덱스 반복 제거는 각 이름 공간에서만 수행한다.

### 7. `ViewerOptions` 리터럴 네 곳과 Gate 로딩을 함께 고친다

`L1:340,433-440,478,587-595,629`에 명시한 테스트 한 곳 외에도 `src/main.rs:575-580,591-596,642-647`은 모든 필드를 열거한다. 한 곳이라도 누락하면 `E0063`이다. 새 값을 넣는 `:591`은 `compare`를 명시하고 `drc: None`은 `..ViewerOptions::default()`로 대체한다. `:575,642`와 `tests/asic_learning_lab.rs:341-346`은 나머지를 기본값으로 둔다. 모든 필드를 이미 쓴 곳에 다시 기본값을 붙이지 않는다. L2의 `vcd`와 L3의 `lab_guide`를 추가해도 같은 리터럴을 다시 고칠 필요가 없다. 외부의 전체 리터럴도 영향을 받으므로 공개 `ViewMode` 호환과 구분한다.

`L1:29,435-440`은 비넷리스트 거부를 명시하지만 `is_layout`은 6개 물리 확장자만 감지한다(`src/main.rs:787-801`). `LoadConfig::load`는 단일 JSON만 Yosys로 처리하고 Verilog는 일부 파일 파싱 실패를 진단으로 남긴 채 다른 모듈을 돌려준다(`src/tui/mod.rs:88-123`, `src/verilog.rs:30-33,56-93,96-109`). `alu_syn.vg`에 `mini_stdcell.lib` 또는 `01_alu_gates.json`을 두 번째 경로로 넣어 각각 **진단 1건, 27셀 성공**을 재현했다. `.load()?`로 끝내면 잘못된 비교 입력이 가려진다.

물리 입력·고아 옵션 거부는 `open`에서 STA/SPEF 로드 전에 수행한다. 비교용 JSON은 단독 경로로 받고, 다중 Verilog의 실패 진단은 파일명과 함께 비교 입력 오류로 전달한다. 디렉터리와 명시적 Verilog 파일에 새 확장자 제한을 두지 않는다. `src/main.rs:849-855`의 주 입력 경고 정책은 유지한다. `--compare-top`은 파서가 검증한 top을 쓰고 미지정 시 동명 설계 모듈과 `primary_top()` 순으로 고른다. `find_module`은 라이브러리 리프까지 검색한다(`src/ir.rs:369-378`, `src/verilog.rs:970-1003`, `src/yosys.rs:543-558`).

### 8. 선택 소속과 화면 위치를 분리해 `c`·`v`·탐색에 같은 규칙을 쓴다

`L1:39-40,361-415,521-522`의 `selected_is_gate`와 `solo_gate`는 각각 선택 소속과 현재 표시를 나타낸다. `right`는 캔버스 위치다. `src/tui/app.rs:699-725`에서 패널 포커스는 마지막 캔버스를 따르며, 단독 Gate는 `right=false`다. 클릭이나 `n/N`에 `right`를 그대로 넘기면 단독 Gate 선택이 RTL이 된다. 실제 RTL은 top `ModuleId(3)`, `ModuleId(0)`은 인스턴스 0개인 `decoder`다. Gate는 top `ModuleId(0)`, 인스턴스 27개다. `Port(0,0)`은 각각 `instr`와 `clk`로 **같은 ID가 다른 신호**다.

| 표시할 설계 | RTL 소속 선택 | Gate 소속 선택 |
|---|---|---|
| RTL | 원본 | `rtl_owner(sel)` 한 개 또는 없음 |
| Gate | `gate_matches(sel)` 0·1·N개 | 원본 |

- `src/tui/input.rs:350-355,391-397,481-515`에서 클릭·순환은 `is_gate_pane(right)`를 전달한다. `current`를 찾을 때도 소속을 먼저 맞춘다. `src/tui/view.rs:137-147`에서 1개만 네이티브로 강조하고 0·N개는 `None`을 전달한다. Layout의 Port→Net 변환은 보존한다. `L1:396,398`의 RTL 행은 실제 패턴 `(false, false)`와 `(false, true)`로 쓴다.
- `c`는 포커스의 반대편, `v`의 자동 센터링은 전환 후 실제 표시하는 팬에 표를 적용한다. `src/tui/app.rs:1110-1129,1194-1211`의 무조건 좌측 원본 ID 센터링을 남기면 Gate 단독 또는 RTL 단독에서 엉뚱한 객체로 이동한다. `try_bounds` 합집합을 구해 기존 `record(false)`·줌·`place` 처리를 한 번만 수행한다. 대응 객체가 현재 RTL 하위 모듈 밖에 있으면 `c`가 해당 top으로 돌아가 소유자를 보여 주도록 정한다. 실제 미매칭일 때만 안내한다.
- 같은 `Schematic` 값이 연속되는 Gate→RTL도 `solo_gate` 변경 후 씬을 다시 만든다. `pane_view(true)`의 Layout/Flow 우선순위와 `is_gate_pane`·`show_module`을 같은 조건으로 맞춘다. `src/tui/pnr_session.rs:231-264`의 **Split 분기**에 `compare.is_none()`을 두고 `ViewMode::Pnr` 경로는 유지한다. `src/tui/app.rs:1133-1144`의 스레드 시작과 `src/tui/view.rs:201-207`의 HUD가 함께 차단된다.
- `src/tui/search.rs:72-109,126-187`의 일반 검색은 RTL 목록이다. 단독 Gate에서 검색 결과나 계층 트리를 열면 `goto`가 RTL을 보이게 Split으로 전환하고 좌측에 포커스를 둔 뒤 선택한다. `go_up`은 `goto(path,None)` 후 재선택하면 콘이 먼저 꺼지므로 부모의 최종 참조를 한 번에 넘긴다(`src/tui/app.rs:997-1014,1213-1256`). Gate 독립 검색이나 하위 Gate 탐색을 새로 만들 필요는 없다.

### 9. Gate 단독의 STA·SPEF 적용과 Inspector의 간접 조회를 바로잡는다

`L1:377-391,423-427,593`대로 최상위 세 함수만 바꾸면 두 경로가 남는다.

1. `v`로 Gate 단독에 들어가 `w`를 다시 켜거나 `t/x/{/}`를 누르면 `refresh_overlays → reapply_schematic_overlays → put_schematic`이 좌측 Gate 씬에 RTL과 RTL 경로를 넘긴다(`src/tui/input.rs:155-167`, `src/tui/sta_state.rs:70-103`, `src/tui/app.rs:487-495,581-605,619-636,662-669`). `src/phys/spef.rs:435-456`은 씬의 `NetId`로 전달된 모듈을 바로 인덱싱한다. 실제 Gate 씬과 `fixtures/synopsys/alu.spef`에 RTL top을 넘겨 `src/ir.rs:321`에서 `len is 12 but the index is 12`를 재현했다. Gate top을 넘기면 정상 처리된다.
2. Gate `NetId(12)`는 `u_rf/regs[0][0]`이다. `sta_target`만 고치고 `net_pins`를 두면 `self.rtl().module(ModuleId(0))`의 6개 넷으로 이 ID를 찾는다. 같은 인덱스 연산에서 길이 6, 인덱스 12의 오류를 재현했다. `src/tui/inspector.rs:95-109,153-199,264-271,354-364,387-469`의 `net_pins`, `hier_prefix_by`, `hier_name`, `m == self.top` 및 `cell_pin` 호출까지 같은 설계를 사용한다. `InspectorKey`에 bool을 두 번째로 넣으면 `:61-62`의 `same_item` 비교도 네 항목으로 옮겨 `overview_gen`을 유지한다.

씬 갱신에는 **표시 팬의 설계·모듈·경로**, 항목 조회에는 **선택 소속의 설계와 참조 모듈**을 쓴다. Gate top은 빈 계층 경로를 쓴다. `P`·STA·SPEF 갱신 및 단독 전환 모두 같은 경로로 재적용한다. 양쪽에 분석을 그리면 공유 `sta.schematic_summary`는 기준 팬 결과를 보존한다. Gate 단독 무선택 개요와 상단 제목도 `self.module()`·`breadcrumb()`이 가리키는 RTL을 그대로 표시하지 않는다(`src/tui/inspector.rs:210-241`, `src/tui/view.rs:248-283`).

### 10. 콘과 다중 강조가 공유하는 9번 레이어를 한 번에 재구성한다

`L1:288-293,327-333,387-391,413,563,577`에서 `apply_cone_overlay`가 기존 9번을 모두 지우고 `append_compare_highlights`는 추가만 한다. RTL 1→N 선택 후 Gate에 활성 콘이 없는 상태에서 `WIRES/BUSES`를 끄면 계획의 ‘활성 콘이 있으면’ 조건은 거짓이다. 평탄화된 다중 넷의 금색 선만 계속 보인다. `BLOCKS/PORTS`도 숨긴 도형에 프레임이 남을 수 있다.

- 씬 변경마다 활성 콘이면 `apply_cone_overlay`, 비활성이면 `strip_cone_overlay` 중 하나만 수행한다. 그 후 현재 Gate 팬의 2개 이상 매칭을 한 번 추가한다. `Esc`·선택 변경·`P`·`v`·숨김/복원·분석 갱신에서도 이 순서를 유지한다. 원본 레이어가 보여야 프레임과 선을 덧그린다. `LOGIC_CONE`에 배정된 숫자키로 콘만 끄는 경우에도 선택에서 유도되는 다중 강조를 복원한다.
- `src/tui/input.rs:437-462`는 공용 `schematic_layers`만 바꾸고 실제 씬 한 쪽만 토글한다. 양쪽이 회로도인 Split에서 이대로 두면 다음 재배치 때 반대쪽 표시가 바뀐다. 기존 공용 설정을 쓸 경우 두 회로도에 동시에 반영한다. 숫자키는 레이어 **목록 위치**다(`src/scene.rs:614-618`, `src/tui/view.rs:419-433`). 기본 5개와 RC·Clock·Timing 뒤의 콘은 9번째, L2 파형까지는 10개다. 기존 단축키로도 분석을 켜고 끌 수 있게 한다.
- `src/tui/app.rs:457-460,671-689`의 `bump_overlay`는 `scene_gen`을 바꾸지 않는다. 1→N에서 다른 1→N으로 바꾸면 오른쪽의 네이티브 강조는 연속 `None`이다. `put_scene` 또는 변경한 팬의 `touch`가 빠지면 `src/render/gfx.rs:130-150`와 `src/tui/view.rs:219-233`의 캐시가 이전 프레임을 재사용한다. 선택 전용 갱신에 물리 레이아웃 재질의를 붙이지 않는다.

### 11. 검색과 리로드가 이전 콘을 남기지 않게 한다

`L1:384-391,415,532,587`의 선택 경로에서 물리 검색이 빠졌다. Layout Split 좌측에서 콘을 켜고 `/`로 미매칭 물리 항목을 고르면 `src/tui/search.rs:181-187`이 `self.selected`에 직접 쓴다. 좌측에는 이전 콘이 남는다. C에 `src/tui/search.rs`의 해당 한 곳을 허용하고 `select_ref(Some(target), false)`를 거치게 한다. 새 선택이 현재 회로도 모듈의 인스턴스·포트·넷이 아니면 콘을 끈다. `src/tui/flow_session.rs:363,386-409`는 물리 참조만 재배정하고 RTL 참조는 그대로 보존하므로 별도 수정이 필요 없다.

`src/tui/app.rs:1029-1106`의 성공한 `reload`는 선택을 지운다. 맵 재구축과 `selected_is_gate=false`만으로는 Gate 콘·금색 프레임이 남을 수 있다. 새 top·경로를 정한 뒤 맵을 교체하고 양쪽 콘·선택·검색·Inspector 캐시를 정리한 다음 `relayout`한다. 오류와 진단이 있으면 기존 화면을 그대로 둔다. `src/tui/mod.rs:152-159,431-475`는 주 입력 디렉터리 이벤트에 주 `LoadConfig`만 다시 읽는다. 같은 폴더에 있는 Gate 저장도 이벤트를 일으킬 수 있지만 Gate 자체는 시작 시 읽은 설계를 유지한다.

L2도 `L2:264-277,284-286`의 신호 키·클릭에서 `self.selected = …` 대신 RTL 소속 선택 경로를 사용한다. Gate를 고른 직후 RTL 파형을 클릭하면 이전 소속 비트가 잘못 남을 수 있다. Gate 단독 씬에는 RTL용 VCD 링크를 직접 적용하지 않는다.

### 12. HELP의 실제 스크롤은 맞고 다음 단계의 테스트 갱신 계약은 어긋난다

`src/tui/modals.rs:19-61,108-134` 및 `src/tui/app.rs:161-183`을 적용해 현재 배열에 각 계획의 행을 순서대로 삽입했다. 폭 66, 내부 64열에 L1 행은 19+43=62열이다. 24행의 첫 페이지 범위는 전 단계에서 `[0,22)`이다.

| 단계 | 행 수 | P | D / T / e | Search | 24행 End 범위 | `tests/tui_labels.rs:143`의 정확한 차 |
|---|---:|---:|---|---:|---|---:|
| V3 | 41 | 26 | 33 / 34 / 35 | 40 | `[19,41)` | 40 |
| L1, m 뒤 B/F | 42 | 27 | 34 / 35 / 36 | 41 | `[20,42)` | 41 |
| L2, Search 앞 3행 | 45 | 27 | 34 / 35 / 36 | 44 | `[23,45)` | 44 |
| L3, z/Z 뒤 M | 46 | 27 | 34 / 35 / 36 | 45 | `[24,46)` | 45 |

`tests/synopsys_tui.rs:491`의 P와 Search는 최종 페이지에도 공존한다. 50행 테스트의 내부 48행에도 모두 들어간다. `L2:43,290-294,314,431`의 ‘아직 40이면’은 L1 이후 실행되지 않는다. `L3:33,264,354,498-499`는 L2 증가분을 2행으로 적고 L3-B가 보정할 테스트를 읽기 전용으로 뒀다. **L1-C 41 → L2-C 44 → L3-B 45**로 등식과 소유권을 명시한다. `>= 40`으로 완화하지 않는다. `L1:596`의 새 테스트는 B/F 위치와 스크롤 동작을 맡기고 전체 길이 등식은 기존 한 곳에서 유지한다.

## 보완 권고

1. **깊이의 의미를 한 가지로 정한다.** `L1:247-272,405,426`의 최초 방문 규칙은 최장 조합 경로 길이를 주지 않는다. 예를 들어 `zero_flag` B에서 `op_a`는 FA 경유와 U4·U3 경유의 단수가 다르다. 할당 비용 0, 셀 비용 1의 최소 거리 중 최댓값으로 정하면 0–1 BFS에서 할당은 큐 앞, 셀은 뒤로 넣고 더 짧은 거리를 반영한다. 정지 셀도 1로 세면 `zero_flag` B는 7, `clk` F는 1이다. 이를 조합 깊이라고 부르려면 FF를 단계 수에서 제외한다. 방향별로 넷과 셀을 따로 방문 처리하고 동일 할당의 반대편 벡터는 한 번만 펼친다. 넷마다 전체 셀·할당 목록을 다시 훑으면 `O(V+E)`가 성립하지 않는다.
2. **집계는 표시 정밀도와 순서를 분리한다.** `L1:318-325,578`의 면적은 세 자리 표시 기준으로 맞다. IR 순서의 `f64` 합은 RF `20.748000000000005`, 전체 `42.02800000000002`였다. 수치 단언에는 오차 허용, 표시 단언에는 `{:.3}`을 사용한다. 동률은 짧은 이름 오름차순이므로 `L1:320`의 예시는 `:323`처럼 AND가 DFF보다 먼저다. 라이브러리가 일부 셀만 덮으면 알려진 면적 합계로 표기한다.
3. **Compare에서 두 SVG 경로를 구별한다.** `L1:533`의 활성 씬 내보내기는 동작한다. `src/schematic/mod.rs:151`에서 두 제목 모두 `alu_top`이므로 좌우에서 연속 `e`를 누르면 `src/tui/app.rs:1261-1281,1397-1422`가 같은 `alu_top.svg`를 덮어쓴다. Compare에서만 `alu_top.rtl.svg`·`alu_top.gate.svg`로 분리하는 방안을 권한다. 기존 단독·Layout 파일명은 `tests/phase4_integration.rs:522-532`, `tests/tui_sta.rs:738-750`, `tests/tui_spef_rc.rs:535-548`과 일치시킨다. 씬에 들어간 9번은 SVG에 남고 렌더 인자인 1→1 강조는 SVG에 들어가지 않는다.
4. **E2E에서 화면과 데이터 검증을 나눈다.** `L1:447-458,608-610`의 11개 프레임은 씬의 개수·범위와 버퍼의 금색 이중선으로 각각 대조한다. `src/render/labels.rs:526,579-609`의 Off·충돌·클리핑이 있으므로 마커 좌표가 캔버스에 드는 카메라와 라벨 모드를 지정한다. HalfBlock의 단색은 배경으로도 그려진다(`src/render/halfblock.rs:114-139`). `tests/v3_label_e2e.rs:438-446`의 동일 색 한 칸만으로 특정 문자열을 판정하지 않는다. CLI는 `--compare-top`을 `--compare`로 중복 집계하지 않게 옵션 토큰을 구분한다.
5. **연계 계약은 지금 있는 API를 조합한다.** `L3:30,119-124,183,238`의 생성자는 예시다. `App::with_surface` 후 `set_compare(gate, top)`를 쓰면 `L1:361-362`에서 이미 맵을 만든다. L3의 payload에 맵을 따로 보관해 두 번 계산하지 않는다. `L3:32,147,264`의 `B/F:Cone` 힌트는 기존 STA·RC 접두사를 유지하고 실제로 회로도가 보이는 때에만 둔다. `README.md:217-218,226-227,236`에 Compare의 `c/v/e` 예외도 적는다.

## 가드·과설계 감사

`anti-defensive-build` §3·§7을 적용했다. ‘통합’은 같은 조건을 한 곳에서 처리한다는 뜻이다. 시험·사용자 데이터 보호·릴리스 무결성은 유지한다.

| 가드·상태·표·폴백 | 일반 사용에서 도달하는 조건 | 유지·수정·제거 시 사용자가 보는 결과 |
|---|---|---|
| 4개 DEF 슬롯, 최신 GDS 후보, 파일·확장자·mtime 검사 (L1:70-74) | Tcl이 중간 단계를 생략하거나 여러 결과와 임시 파일을 씀 | 유지. 존재하는 단계와 최신 레이아웃만 보인다. 선행 슬롯 보완은 3번 범위로 한정한다. |
| `homepage` 삭제, 액션 SHA와 해시 검사 (75-80) | 패키지 정보 열람·릴리스 빌드 | 유지. 저장소 링크가 남고 무결성 오류가 난 산출물은 배포되지 않는다. Zig는 2번을 따른다. |
| 레이어 구간·z 하한·포화 덧셈·`design_ref: None`·bounds 보존 (35-38,82-116) | 콘·STA를 켜고 선택·핏·내보내기 | 유지. 오버레이가 클릭이나 카메라를 빼앗지 않고 기본색을 유지한다. |
| `ConeDir` 4값, 토글·방향 질의·배지 (122-145) | B 또는 F를 다시 누르거나 둘을 함께 사용 | 유지. 꺼짐·입력·출력·양쪽이 실제 표시 상태와 일치한다. |
| `ConeResult`의 소속·시드·방향·방향별 집합·정지·깊이 (147-174) | 같은 셀이 양쪽 경로에 속하거나 피드백을 형성 | 유지. 교집합만 보라색으로 보이며 정지와 도달 수를 중복 없이 읽는다. |
| Off·다른 모듈·미지원 참조·비활성 오버레이 (248,288,404) | 빈 공간 선택, 물리 항목 선택, 계층 이동 | 통합. 유효 시드가 없으면 기존 강조를 지우고 키 입력 때 한 번만 안내한다. 무효 ID에 대한 반복 범위 검사는 추가하지 않는다. |
| 핀 이름·위치, 포트 넷 이름 폴백, InOut·BlackBox 양방향 (234-245) | 위치 연결 `u_dec` 또는 방향 없는 외부 셀 | 유지. 양방향 탐색을 허용하되 Liberty 없는 미지의 셀을 임의의 FF로 판정하지 않는다. |
| PG 표시·내부 supply·상수·클록·순차 정지 (225-233,251-272) | P 전환, FF·Latch·클록 포트 선택 | 수정. 전원은 보이더라도 논리 콘의 지름길이 되지 않는다. CK로 가는 F는 FF에서 멈춘다. |
| 넷·셀 방문, 할당 방향, 포트 방향, 시드 FF 재도달 (239-279) | 피드백·연속 할당·InOut·입출력 끝점 | 유지. 반복 없이 끝나며 출력 포트 F 등 실제 경로가 비는 경우에도 선택은 유지된다. |
| `strip`, 같은 모듈, 비오버레이·가시성, 빈 대상, 기존 9번 재사용 (288-293,329-333) | 선택 변경·Esc·레이어 토글·화면 재구성 | 통합. 이중 삭제와 중첩 추가를 없애고 숨긴 도형의 잔상을 지운다. |
| `CompareMap` 두 방향 표·두 모듈·미매칭 수 (194-217) | RTL 하나와 여러 게이트를 왕복하거나 출력 버퍼 선택 | 유지. 1→N과 역방향 소유자가 일치한다. 사용처 없는 `Default` 파생만 제거한다. |
| exact·첫 세그먼트·배열 인덱스·유일 접미사·포트/넷 분리 (299-313) | 평탄화된 이름 또는 같은 접미사의 여러 셀 | 수정. 모호한 연결은 미매칭으로 남고 다른 회로를 잘못 강조하지 않는다. |
| `CompareSummary`, `Option<f64>`, 종류 폴백·정렬 (315-325) | 무-Liberty·부분 라이브러리·모듈 개요 | 유지. 면적 없음과 0을 구분하며 미분류는 CELL로 표시한다. |
| 0·1·N 분기, `LOGIC_CONE` 공유·금색 프레임 (327-333,392-399) | 출력 버퍼·포트·RTL 클러스터 선택 | 유지. 무관한 강조가 사라지고 1개는 기본 강조, 여러 개는 모두 금색으로 보인다. |
| `ViewerOptions.compare`, `CompareState.design/top/map`·`App.compare` (340-362) | 비교 파일을 지정하거나 일반 파일만 열 때 | 유지. 비교할 때만 두 번째 설계를 보유하며 일반 실행은 그대로다. |
| `selected_is_gate`와 Inspector 키, `solo_gate`·`is_gate_pane`·`pnr_shown` (348-380,424) | 두 설계의 ID가 겹치거나 v로 단독 보기 | 유지. 소속과 위치를 구분하고 게이트 뷰에 P&R이 뜨지 않는다. 추가 모드 플래그는 필요 없다. |
| 양쪽 `cone_dir`와 `Option<ConeResult>` (353-360) | 콘을 끄거나 시드가 바뀜 | 중복 축소 권고. `None`을 Off로 보고 활성 방향은 결과의 `dir`에서 읽으면 켜진 배지와 빈 결과가 서로 어긋나지 않는다. |
| `select_ref`·재적용·세대·Inspector·물리 캐시 (384-391) | 클릭·n/N·검색·하위 모듈 이동 | 통합. 바뀐 팬만 갱신하고 선택마다 물리 칩을 다시 조회하지 않는다. |
| 비반복·회로도 전용·미선택 안내·ruler 우선 Esc (402-412) | 길게 누르기·빈 화면·자 사용 | 기존 `repeats`와 모달 처리 재사용. 키당 한 번 토글하고 첫 Esc는 자를 닫는다. |
| `v` 순환·`c` 대상 표·미매칭 안내·Gate Enter (406-414) | 반대 팬을 보거나 고정된 Gate top의 셀 선택 | 유지. 대응 영역 전체를 중앙에 놓고 대상이 없을 때만 알린다. 사용자 모듈까지 리프라고 표시하지 않는다. |
| `P`·숫자키·리로드·검색 선택 정리 (381,413-415) | 전원·배선을 숨기거나 주 입력 갱신 | 수정. 재배치 후에도 켜진 강조가 남고 성공한 재로드에서는 오래된 선택이 사라진다. |
| 태그·제목·범례·Inspector 두 섹션·HELP 폭·행 수 (417-431) | Compare, 콘, 도움말을 열 때 | 유지. 비활성 배지는 공간을 차지하지 않는다. 48행은 현재 테스트의 화면 조건이며 런타임 잘라내기를 추가하지 않는다. |
| `--compare`·`--compare-top`·입력 조합 검사·동명 top 폴백 (433-440) | 물리 파일·고아 옵션·잘못된 경로·서로 다른 top | 수정. 입력 단계에서 잘못된 파일을 짚거나 실제 비교를 연다. 고아 옵션용 추가 모드는 없다. |
| 계약 스텁·금지 명령·임시 경로·개별 3배 중단선 (43-52,120,179,483) | 병렬 개발과 테스트 | 유지. 작업 파일을 격리하며 사용자 실행에 영향이 없다. 최종 병합본에는 빈 엔진이 남지 않는다. |

**제외 범위와 결과.** `L1:526-534`의 현재 모듈 경계, 이름 기반 매칭, Gate top 고정, 주 입력만 재로드, 인터랙티브 콘 및 기존 렌더 시그니처를 유지한다. 하위 RTL은 Enter로 들어가며 이름이 사라진 게이트는 미매칭으로 보인다. 노드·깊이 상한, 파일 잠금, 대기 타이머, 확인 대화상자, 별도 복구 상태나 새 의존성을 추가할 근거는 없다.

## 트랙별 규모와 병렬 검증

`L1:475-481`의 독점 경로를 추출해 쌍별로 대조했다. A는 `cone.rs`와 테스트, B는 `compare.rs`와 테스트, C는 TUI 7개·`main.rs`·테스트 3개다. **2+2+11=15개, 세 쌍의 교집합 모두 ∅**다. 11번에 따라 C에 `src/tui/search.rs`를 넣으면 16개이고 여전히 모두 ∅다. L1.0과 A·B는 같은 두 파일을 순차로 인계한다.

| 단계 | Core / 중단선 (제품 줄) | 독립 검증에 필요한 경계 |
|---|---:|---|
| L1.0 | 200 / 600 | 1번 해결 후 `src/lib.rs:8`의 공개 `schematic` 아래에서 재노출한다. 스텁도 요청한 `module_id/seed/dir`과 양쪽 모듈 ID를 유지한다. |
| L1-A | 260 / 780 | `src/ir.rs`와 `src/scene.rs`만으로 순회·도형 구현 가능. B에 의존하지 않는다. |
| L1-B | 235 / 705 | `L1:120,179,578`에서 A 스텁은 레이어만 만든다. 공존 검사는 사전에 넣은 식별 가능한 9번 도형과 레이어가 append 뒤 남는지 대조한다. 실제 콘 도형 생성은 병합 후 확인한다. |
| L1-C | 415 / 1,245 | `src/tui/app.rs:1575-1603,2106-2123`의 `CtxSpy`는 문맥과 단일 강조만 기록한다. 합성 맵으로 1→N의 `None`, 역방향·1→1의 `Some`, 양쪽 중심과 선택 소속을 검사한다. 스텁 콘은 시드·배지·레이어·해제, 빈 summary는 섹션 배선까지 검증한다. |
| L1.2 | 15 / 45 | 실제 19개 셀·FF 마커·11개 금색 프레임·면적·SVG와 STA/SPEF 동시 조작은 세 구현 병합 후 검증한다. 스텁 때문에 실패하는 테스트를 무시하거나 약화하지 않는다. |

세 분기 모두 **현재 L1.0의 E0277에 막힌다**. 위 경계를 적용하면 다른 트랙의 완성 코드 없이 각각 빌드·단위 검증할 수 있다. L1-C가 스텁의 빈 결과를 실제 계산값처럼 단언하거나 L1-B가 A의 프레임 생성을 요구하면 그 독립성이 깨진다. 계획의 제품 Core 합계는 1,125줄이며 중단선은 트랙별로 적용한다. 이번 검수의 제품 코드·테스트 추가는 각각 0줄이다.

## 코드·픽스처 대조표

| 계획 근거 | 실제 선언·소비 지점 및 대조 결과 |
|---|---|
| L1:3-7,16,75,483 | `Cargo.toml:2-8,23-42,52-53`은 0.3.0, Edition 2024, unsafe 금지다. `homepage` 키는 한 번이며 `repository`와 URL이 같다. 8행 삭제로 충분하다. `scripts/sync-version.mjs:19-23`은 버전을 읽는다. `tempfile`은 manifest·lock에 없다. |
| L1:35-38,82-116 | `src/scene.rs:121-169,204-245,249-320`에서 현재 P&R 판별은 10–99, layout은 10 이상, overlay는 5–8이다. 내장 P&R은 10–18뿐이며 물리는 100 이상이다. L1에서 9만 overlay에 추가하고 19–99를 분리하면 L2:39-40,81-83의 20만 overlay로 편입할 수 있다. 자체 정의한 19–99의 기존 layout 분류는 바뀐다. |
| L1:36,288-293,333 | `src/scene.rs:591-612,640-668,707-720`의 최대 기본 z, 정렬, 클릭과 `src/tui/input.rs:488-495`의 참조 필터가 맞는다. 표준 회로도 최대 50에서 RC 45 → Clock 900 → Cone 910 → L2 Wave 920 → Timing 950 순이다. DRC 1000은 물리 씬이다(`src/phys/spef.rs:468,533-534`, `src/sta/overlay.rs:123,218`, `src/phys/drc.rs:67`). 높은 사용자 z에서는 base+15가 Clock의 base+20보다 낮다. 표준 회로도에 한정한 순서로 읽는다. |
| L1:37-38,109-116,328,529 | `src/render/mod.rs:60-89`의 `render(&mut self, &Scene, &Camera, Option<DesignRef>, Rect, &mut Buffer, FrameContext)`를 유지할 수 있다. `src/render/box_tui.rs:11,62-75,199-216,378-407`의 기본 강조색은 `#ffd600`이며 `HIGHLIGHT_RGBA`는 렌더 내부 전용이다. 216행에서 도형의 Dim만 예외 처리한다. `src/render/pixel.rs:79-90`, `src/render/labels.rs:336,404-405`는 이미 보존한다. |
| L1:290-293,330-333,533 | `src/scene.rs:172-179,338-436`에서 이름·텍스트는 `SmolStr`이므로 리터럴에 `.into()`가 필요하다. `try_bounds() -> Option<Aabb>`는 Symbol도 포함한다. `src/schematic/mod.rs:731-788`에서 Gate는 Symbol, 포트는 Rect, assign은 첫 출력 넷이다. `src/schematic/route.rs:195-197,258-268`의 선분은 Net 참조다. `src/render/raster.rs:212-225`의 overlay 버스 폭은 고정 2.5배이고 `src/export/svg.rs:69-101,124-165,191,311-320`은 보이는 레이어를 z순으로 묶어 `layer-logiccone`을 마스킹·해칭 없이 내보낸다. SVG 선폭은 2.5 대 1.2다. |
| L1:147-177,224-245 | `src/ir.rs:89-103,117-155,174-185,220-241,285-309,346-354,380-395`의 포트·방향·넷·셀·할당·참조 타입이 일치한다. `src/schematic/mod.rs:164-228`의 이름/위치·PG·공급 처리와 맞는다. 그 뒤 도면용 InOut 좌우 배치는 논리 방향의 근거로 쓰지 않는다. `src/verilog.rs:810-888`의 알 수 없는 핀은 InOut이다. |
| L1:21,56,226-230,564 | `fixtures/synopsys/mini_stdcell.lib:510-523,529-530,545-556,600-610`은 FF의 CK, Latch의 G를 클록으로 선언한다. `src/liberty.rs:375-397,422,480-484`가 seq·clock·Dff를 제공한다. `fixtures/yosys/01_alu_gates.json:83-92`와 `tests/yosys_netlist.rs:292-307`의 `$dff_0`은 CLK F에서 하나만 정지하고 시드 B는 `a,b,sel`에 도달했다. Liberty 없는 `alu_syn.vg`의 DFFR은 BlackBox라서 같은 정지 결과를 기대하면 안 된다. |
| L1:56-57,239-245,321-325 | `fixtures/verilog/02_alu_hier.v:47-92`의 top 포트 4개와 넷 12개는 `fixtures/synopsys/alu_syn.vg:16-35`의 포트 4개와 넷 30개 중 각 4·12개에 대응한다. `result_out ← alu_result` B는 위치 연결 `u_dec`과 피드백 `u_alu ↔ u_rf`를 거쳐 세 인스턴스와 `instr,clk`에서 끝난다. RTL의 `regfile`은 UserModule이다. Gate의 `:84`는 상수 할당이라 RHS 넷이 없다. |
| L1:179-217,299-320 | `src/phys/mod.rs:4`가 공개한 `cross_probe`의 `cuts(&str,char) → Iterator<Item=usize>`, `plain(&str) → Cow<str>`, `strip_bus_bit(&str,(char,char)) → Option<&str>`은 모두 `pub(crate)`라 B에서 재사용 가능하다. `src/ir.rs:243-283`의 GateKind 15종은 열거가 맞고 `symbol_text`는 일부 기호를 반환하므로 집계의 짧은 이름은 따로 맞춘다. |
| L1:339-440 | `src/tui/mod.rs:29-35,49-86,141-159`의 재노출·로드 필드·옵션 적용, `src/tui/app.rs:65-72,186-248,463-476`의 4개 모드·필드·초기화, `src/tui/input.rs:55-124,142-153,178-182,215-221`의 키와 Esc 우선순위가 맞는다. `src/main.rs:35-80,560-598,757-801`에서 기본 명령·schematic만 ViewArgs를 공유한다. |
| L1:340,589,629 | 전체 리터럴 4곳은 7번 참조. `src/main.rs:661`, `tests/tui_sta.rs:281,326`, `tests/tui_spef_rc.rs:194`, `tests/sta_e2e.rs:225`, `tests/s3_e2e.rs:146`은 이미 `..ViewerOptions::default()`를 쓴다. |

### 실측한 CompareMap 기준값

`L1:57,315-325,452-453,576-578`을 `fixtures/synopsys/alu_syn.vg:38-83` 및 `fixtures/synopsys/mini_stdcell.lib:82-83,147-148,166-167,206-207,246-247,286-287,328-329,437-438,510-511`과 대조했다. 분류는 `src/liberty.rs:480-533`이 반환한 `GateKind`를 썼다.

| RTL 소유자 | 셀 수 | 순차 / 조합 | 면적 | 종류별 개수 |
|---|---:|---:|---:|---|
| `u_dec` | 6 | 0 / 6 | 4.788 | 6 CELL |
| `u_rf` | 9 | 2 / 7 | 20.748 | 4 MUX, 2 AND, 2 DFF, 1 INV |
| `u_alu` | 11 | 0 / 11 | 15.694 | 3 INV, 3 MUX, 2 CELL, 1 ADD, 1 NAND, 1 XOR |
| 소유자 없는 `U_OBUF_0` | 1 | 0 / 1 | 0.798 | 1 CELL |
| Gate 모듈 전체 | 27 | 2 / 25 | 42.028 | 9 CELL, 7 MUX, 4 INV, 2 AND, 2 DFF, 1 ADD, 1 NAND, 1 XOR |

인스턴스 미매칭은 RTL 0개, Gate 1개다. `u_alu/u_add/0`은 ADD, `u_rf/U_REG_0`은 `InstanceId(11)`, `DFFR_X1`, `FlipFlop`, 면적 5.320이다. `BUF_X1`과 `AOI21_X1`은 `Other`로 분류되어 CELL에 포함된다. Liberty 없이 같은 VG를 읽어도 이름 매칭은 유지되고 `total_area`는 `None`이다.

## 기존 테스트 단언과 실행 결과

| L1 §5 | 원문 단언 대조 |
|---|---|
| 622 | `tests/flow_synopsys.rs:122-165`에서 세 셸이 `Floorplan, Route, GDS, Done` 순서와 인자·실행 디렉터리를 함께 검사한다. Place·Cts는 이 입력에 없다. |
| 623 | `tests/phys_hier_perf.rs:35-44`의 상한은 SceneItem 64 B, Primitive 48 B다. 현행 x64 실측도 각각 64 B, 48 B다. |
| 624 | `tests/render_export.rs:306-324`는 선택 버스의 굵기·색과 일반 테두리 감광, `tests/v3_label_e2e.rs:406-446`은 오버레이 라벨 원색과 같은 색의 비공백 셀을 검사한다. 새 Box 도형 예외는 일반 테두리를 바꾸지 않는다. |
| 625 | `tests/tui_sta.rs:254-262`는 필터 헬퍼다. 실제 Clock→Timing 순서는 `:287-290,481-495`, P+1~3은 `:581-597`이다. `tests/tui_spef_rc.rs:154-177`은 헬퍼, `:281`은 RC→Clock, `:504-532`는 x+1=w 및 End다. `tests/sta_overlay.rs:619-656,659-702`는 비선택성·고z·포화·제거를 검증한다. 기본 Off일 때 9번 레이어를 만들지 않는다. |
| 626 | `tests/tui_drc.rs:298-300,474-502`는 DRC 최상위, w+1=V, w+2=괄호, End에서 괄호와 Search를 확인한다. `tests/tui_smooth_camera.rs:378-405`는 괄호 < D < e와 비레이아웃 D 무동작을 검사한다. |
| 627 | `tests/synopsys_tui.rs:469-493`은 m < P < e < Search와 End에서 P·Search, `tests/tui_integration.rs:652-688`은 Inspector 스크롤과 도움말 처음·끝, `tests/pnr_integration.rs:471-474`는 congestion과 `Switch Schematic / P&R view` 부분 문자열을 검사한다. |
| 628 | `tests/tui_labels.rs:70-162`는 T 반복 무시, 배지·상태·Off 캔버스·D/T/e 연속성, 전체 간격 및 End를 검사한다. L1의 41은 맞다. |
| 629 | `tests/asic_learning_lab.rs:341-346,359-398`의 옵션 생성과 RC·STA·DRC 공존, DRC 최상위 및 포커스·카메라 검사를 보존한다. |
| 630 | `tests/cli_validation.rs:94-134`는 옵션 존재·부재, `:138-160`은 물리 입력 거부다. `:488-515,662-685,830-852`는 각각 lib/PG·STA·DRC 횟수다. 새 Compare 거부와 정확한 횟수는 L1-C의 별도 검사 대상이다. |

현행 `f7306c9`에서 `cargo fmt --check`, `cargo clippy --offline --locked --all-targets -- -D warnings`, `cargo test --locked --offline`, `cargo bench --offline --locked --no-run`이 통과했다. 전체 Rust 테스트 **618개 통과, 0개 실패, 기존 제외 4개**다. 제외 사유는 외부 실행 도구 2건(`tests/flow_runner.rs:1406`, `tests/yosys_netlist.rs:723`)과 픽스처 덮어쓰기 2건(`tests/phys_gds.rs:214`, `tests/phys_oasis.rs:1325`)이다. `node scripts/sync-version.mjs --check`는 0.3.0 일치, `node --test scripts/npm.test.mjs`는 3개 통과다. 이번 Windows 실행에서 Linux의 간헐적인 이벤트 역전은 재현하지 않았다.
