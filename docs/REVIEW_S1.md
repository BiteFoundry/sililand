# Phase S1 계획 독립 검수

## 핵심 판정

**검수를 마쳤다. v1.0은 수정 후 착수한다.** 발견 사항은 **12건**이다. 1~5번은 완료 조건끼리 충돌하거나 기존 입력·공개 계약·후속 실습을 깨뜨릴 수 있어 분기 전에 고친다. 6~12번은 구현 범위와 검증 방법을 명확히 하는 권고다. S1.0 → A·B·C·D 병렬 → S1.2 순서는 유지한다.

기준은 Windows의 `main` `28e1c5d`다. S1 계획서 213행과 S2~S4의 교차 지점을 대조했다. 네 계획서는 작업 트리에 있고 `src/liberty.rs`와 `fixtures/synopsys/`는 아직 없다. 따라서 아래의 실측은 현행 코드와 메모리에서 구성한 최소 입력·선언에 관한 결과다. 실제 두 픽스처의 이름·내용·라이선스와 S1 통합 결과는 병합 때 확인한다. (`docs/PHASE_S1_PLAN.md:3-7`, `Cargo.toml:4`, `Cargo.toml:25-34`, `Cargo.toml:51-52`, `Cargo.lock:342-343`, `Cargo.lock:2462-2463`, `Cargo.lock:2495-2496`)

**기준선 통과** — `cargo fmt --check`, `cargo clippy --locked --offline --all-targets -- -D warnings`, `cargo test --locked --offline --quiet`, `cargo bench --locked --offline --no-run`. 테스트 315개 성공, 실패 0개, 기존 `#[ignore]` 3개다. 벤치는 빌드까지만 확인했다. 추가 실험은 현재 소스와 빌드된 의존성을 `rustc --edition=2024` 표준 입력으로 연결해 실행했다. (`tests/flow_runner.rs:1406`, `tests/phys_gds.rs:214`, `tests/yosys_netlist.rs:728`)

## 착수 전에 고칠 항목

### 1. CLI 거부표에서 유효한 P&R과 Flow 입력을 살린다

`docs/PHASE_S1_PLAN.md:118`대로 `export --mode pnr`에서 두 플래그를 모두 거부하면 같은 계획의 `--lib … --mode pnr -o out.def` 왕복이 실패한다. `:35`의 ‘`--rtl` 없는 flow’도 너무 넓다. `flow top.v`는 소스가 곧 Split에 표시할 설계다. `flow_setup`의 `(false, true)`만 설정·스크립트에 표시할 RTL이 없는 경우다. `:70`, `:208-210`을 기준으로 다음처럼 통일한다. (`src/main.rs:289-339`, `src/main.rs:383-421`, `src/main.rs:459-493`, `src/main.rs:626-647`)

| 실제 호출 | `--lib` | `--show-pg` |
|---|---|---|
| 기본·`schematic`·`export`의 RTL/JSON 회로도 | 허용 | 허용 |
| `pnr` | 셀 방향과 PG 필터에 사용 | 옵션 미등록 |
| `export --mode pnr`의 RTL/JSON → SVG 또는 DEF | 허용 | 출력 전에 거부 |
| 기본·`schematic`·`export`의 단독 GDS/DEF, `layout` 단독 | 거부 | 거부 |
| `layout --rtl …`, `flow --rtl …`, 소스 자체를 표시하는 `flow top.v` | 표시용 설계에 적용 | 회로도에 적용 |
| `flow chip.tcl`·`flow config.json` 등 설정·스크립트 단독 | 도구 시작 전에 거부 | 도구 시작 전에 거부 |

`RtlArgs::given`의 고정 길이는 4→6, `verilog_options`는 3→4로 맞춘다. `show_pg`는 `ViewArgs`와 `Export` 소유이므로 각 물리 분기에서 따로 합친다. `open_layout`에서 `rtl`이 튜플로 가려지기 전, `open_flow`에서 `args`를 이동하기 전에 bool을 꺼낸다. `pnr`는 `open`을 거치지 않으므로 `pnr chip.gds --lib …`까지 입구 거부 대상으로 적을 경우 `load_design` 앞에서 같은 판정을 사용한다. `File::create` 두 곳과 실행 디렉터리 생성보다 검증이 앞서야 한다. (`src/main.rs:164-181`, `src/main.rs:336-342`, `src/main.rs:360-377`, `src/main.rs:418-436`, `src/main.rs:525-544`, `tests/cli_validation.rs:71-83`, `tests/cli_validation.rs:261-287`)

### 2. `.vg` 수집과 Flow 재검사를 같은 변경에 넣는다

단일 파일은 이미 확장자와 무관하게 파서로 간다. 디렉터리만 `walk_dir`의 `"v" | "sv"`에 걸린다. 이 한 곳만 고치면 `flow alu_syn.vg`는 별도 확장자 검사에서 실패한다. 더 큰 회귀는 `flow <폴더>`다. `flow_setup`이 폴더에서 꺼낸 `.vg`를 `config.inputs`에 싣고 `FlowRun::start`가 파일 목록을 다시 검사하므로 기존 `.v`와 `.vg`가 섞인 폴더도 실패한다. 현재 `FlowInput::classify`에 `alu_syn.vg` 한 개를 넘겨 `cannot run alu_syn.vg`를 재현했다. (`docs/PHASE_S1_PLAN.md:59`, `docs/PHASE_S1_PLAN.md:164-169`, `src/verilog.rs:46-51`, `src/verilog.rs:85-116`, `src/main.rs:453-463`, `src/main.rs:506-509`, `src/phys/flow.rs:181-201`, `src/phys/flow.rs:217-218`)

S1-B 소유권에 `src/phys/flow.rs`의 허용 확장자와 오류 문구를 추가한다. 파일 직접 입력과 디렉터리 확장 후 재분류 두 가지를 검사한다. S1.2에서 `src/main.rs:107`의 도움말도 고친다. Yosys는 이미 `collect_files`를 공유하므로 S1.0에서 손대는 `src/yosys.rs:592`, `src/yosys.rs:645-648`의 설명·빈 폴더 메시지만 맞추면 된다. `flow chip.tcl --rtl alu_syn.vg`의 `--rtl`은 도구 입력과 별도다.

### 3. PG 표시와 신호 타이오프의 우선순위를 정한다

`docs/PHASE_S1_PLAN.md:33`은 `P`를 누르면 PG 핀과 배선이 나타나야 한다. 그런데 `:62`와 `:181-184`는 비포트 공급 넷에 연결된 모든 핀의 `nets`를 비운다. `:170`의 `supply1 VDD`·`supply0 VSS`에 이 규칙을 적용하면 표시를 켜도 선이 없다. 라우터는 같은 넷에 실제 끝점이 둘 이상 있어야 선을 만든다. Liberty에 핀을 선언하는 것만으로는 인스턴스 연결도 생기지 않는다. (`src/schematic/mod.rs:166-197`, `src/schematic/route.rs:61-83`)

- 먼저 명명·위치 연결을 실제 자식 `Port`로 해석한다. Liberty PG이면 숨김 시 건너뛰고 표시 시 넷을 유지한다. 두 셀 이상에 `.VDD(VDD)`와 `.VSS(VSS)`를 명시해 토글 전후에 해당 `DesignRef::Net`의 선과 라벨을 각각 센다.
- 일반 신호 입력이 내부 공급 넷에만 묶였을 때는 두 모드 모두 `SE=VSS`로 둔다. `.A(1'b0)`도 왼쪽에 둔다. `.A()`, 포트 넷, 신호가 섞인 연결은 보존한다. 라이브러리가 없으면 핀 이름으로 PG를 추측하지 않는다. (`docs/PHASE_S1_PLAN.md:121-126`)
- `:251`과 `:303`의 인덱스 지적은 맞다. 핀 수 벡터를 하나 더 만든 뒤 다시 누적하기보다 수집 시 기존 `starts`에 인스턴스마다 `pins.len()`을 넣는다. `side_unknown_pins`와 노드 생성이 같은 구간을 읽게 하고, 남은 핀이 0개인 인스턴스 뒤에 신호 셀을 두어 확인한다. (`src/schematic/mod.rs:245-257`, `src/schematic/mod.rs:295-345`)

### 4. `LoadConfig`와 공개 `run*`의 호환 기준을 하나로 고정한다

**직접 깨지는 다섯 필드 리터럴은 `src/main.rs:175-181` 한 곳이다.** 현행 선언에 `lib`만 추가한 컴파일 실험에서 E0063이 났다. 계획대로 필드를 추가한다면 S1.0에 `lib: Vec::new()`, S1.2에 `lib: self.lib.clone()`을 명시한다. `src/tui/mod.rs:546-550`, `tests/phase2_integration.rs:22-25`·`:301-304`·`:407-410`, `tests/cli_validation.rs:391-396`, `tests/schematic_layout.rs:686-690`의 여섯 곳은 모두 `..Default::default()`라서 그대로 컴파일할 수 있다. (`docs/PHASE_S1_PLAN.md:67-72`, `docs/PHASE_S1_PLAN.md:142-145`)

`run`·`run_layout`·`run_flow`의 저장소 내 직접 호출은 `src/main.rs:391`·`:394`·`:428`·`:436` 네 곳이 맞다. 별도의 `run_pnr`는 `:377` 한 곳이다. 세 함수와 `LoadConfig`는 라이브러리 외부에도 공개되어 있다. S1의 여섯 필드와 끝 인자 `show_pg`를 병합 후 기준으로 명시하고 S2·S3의 ‘5필드 유지’를 그 기준에 맞추는 방안을 권한다. 외부 Rust 호출자는 완전 리터럴과 호출 인자를 갱신해야 한다. 기존 다섯 필드를 고정해야 한다면 S1에서 CLI로 `lib`를 분리하고 재로드에도 경로를 전달해야 한다. 두 안을 동시에 구현할 이유는 없다. (`src/lib.rs:8`, `src/tui/mod.rs:42-65`, `src/tui/mod.rs:103-147`, `docs/PHASE_S2_PLAN.md:68`, `docs/PHASE_S2_PLAN.md:194`, `docs/PHASE_S2_PLAN.md:209`, `docs/PHASE_S3_PLAN.md:108`, `docs/PHASE_S3_PLAN.md:252`)

### 5. `alu_top` 이름과 경로가 실제로 만나는 지점을 S1-B에 인계한다

`docs/PHASE_S1_PLAN.md:32`·`:58`·`:170-171`에는 `alu_top`과 셀 종류, 일부 이스케이프 예시만 있다. 특히 `alu_res[0]`은 후속 실습에서 RC 지연이 큰 넷 `alu_result[0]`과 철자가 다르다. 아래 이름을 두 파일의 샘플과 테스트에 고정한다. 경로 문자열이 같아도 셀의 핀에 그 넷이 연결되어 있어야 타이밍 지점과 RC 배선이 함께 보인다.

| 대상 | S1에서 맞출 값 | 근거 |
|---|---|---|
| 탑 인터페이스 | `alu_top`, 입력 `clk`·`instr[31:0]`, 출력 `result_out[31:0]`·`zero_flag` | `fixtures/verilog/02_alu_hier.v:47-52`, `fixtures/layout/alu_sky130.def:4-20` |
| 논리 경로 | `u_dec/…`·`u_rf/…`·`u_alu/…`. 가산기 예시는 Verilog `\u_alu/u_add/0 ` → IR `u_alu/u_add/0` → DEF `u_alu/u_add\/0` | `fixtures/verilog/02_alu_hier.v:62-90`, `docs/PHASE_S2_PLAN.md:51-55`, `docs/PHASE_S3_PLAN.md:161` |
| 신호 | `alu_op`·`rs1`·`rs2`·`op_a`·`op_b`·`alu_result`. `alu_op[0]`과 `alu_result[0]`을 실제로 연결하고 `alu_result`가 `u_rf`로 돌아가도록 한다. | `fixtures/verilog/02_alu_hier.v:53-60`, `fixtures/verilog/02_alu_hier.v:72-92`, `fixtures/layout/alu_sky130.def:35-55`, `docs/PHASE_S3_PLAN.md:156-161` |
| 라이브러리 | `docs/PHASE_S1_PLAN.md:32`의 8종은 `DFFR_X1`부터 `FA_X1`까지 `.lib` 키·`.vg` 모듈명과 핀 철자를 일치시킨다. `AOI21_X1`은 `PrimitiveGate(Other)`여도 출력 함수와 방향을 보존한다. | `docs/PHASE_S1_PLAN.md:31-32`, `docs/PHASE_S1_PLAN.md:53-56`, `docs/PHASE_S1_PLAN.md:170` |

**교차 탐색 실측** — 평탄화한 `\u_alu/u_add/0 ` 인스턴스에 기존 DEF의 `u_alu`는 `PhysicalCell(2)`로 남았다. 같은 컴포넌트명을 메모리에서 `u_alu/u_add\/0`으로 바꾸면 `Instance(0, 0)`로 연결됐다. 물리 세부 경로에서 RTL 상위 인스턴스로 가는 규칙은 반대 방향으로 확장되지 않는다. `alu_result[0]`은 일치했다. S1-B는 대응하는 전체 이름의 물리 샘플로 검사하고, 기존 DEF의 상위 블록 찾기는 S2의 첫 세그먼트 규칙으로 검증한다. `plain`이 양쪽에서 모든 역슬래시를 지우므로 매칭 성공만으로 IR 정규화를 판정할 수 없다. 원시 IR 문자열도 비교한다. (`src/phys/cross_probe.rs:50-75`, `src/phys/cross_probe.rs:83-103`, `src/phys/cross_probe.rs:172-194`, `src/phys/cross_probe.rs:217-235`, `src/tui/search.rs:126-163`, `src/pnr/def_export.rs:282-297`, `tests/phys_def_xprobe.rs:629-635`)

## 구현·검증 권고

### 6. 위치 연결 순서와 메타데이터의 최소 계약을 S1.0에서 정한다

`cell.pins` 순서가 `pg_pin`까지 포함하는지 모호하다. `VDD, VSS, A, Y` 순서인 셀에 `INV_X1 u(a, y)`를 앞에서부터 연결하면 신호 두 개가 PG로 숨는다. S1의 위치 연결 규약은 외부 신호 `pin`의 선언 순서를 앞에 두고 PG를 뒤에 두는 방식을 권한다. 명명 연결은 이름으로 찾는다. 라이브러리 순서와 Verilog 모듈의 위치 순서가 다르면 예제에서 명명 연결을 쓴다. `direction: internal`은 제외한다. `pg_pin`에는 별도의 PG 표시를 두고 방향 정보가 없으면 `InOut`으로 둔다. `bus(D)`는 그룹과 하위 핀을 이중으로 넣지 않도록 한 예제의 기대 포트 목록을 고정한다. (`docs/PHASE_S1_PLAN.md:51`, `docs/PHASE_S1_PLAN.md:59`, `docs/PHASE_S1_PLAN.md:142-143`, `src/ir.rs:88-102`, `src/ir.rs:116-122`)

`link_instances`의 명명 핀 집합은 라이브러리 핀으로 먼저 채운다. 범위 내 위치 연결은 기존 슬롯을 쓰고 초과분만 `InOut`으로 보강한다. `assert_connected`는 이름 존재와 인덱스 범위만 보므로 각 연결의 실제 핀명·방향도 비교한다. 기존 사용자 정의 모듈과 내장 게이트의 우선순위를 유지한다. 현재 `.*` 확장은 `UserModule`에만 적용된다. S1의 명시적 연결 범위에 맞춰 `.*` 확장을 더 만들지 않는다. (`src/verilog.rs:741-805`, `tests/verilog_fixtures.rs:62-79`, `src/schematic/mod.rs:169-186`, `src/pnr/netlist.rs:48-55`, `src/tui/inspector.rs:314-323`)

### 7. Yosys 승격 범위를 미정의 셀로 명시한다

`docs/PHASE_S1_PLAN.md:47`의 한 줄 적용은 JSON에 정의가 없는 셀에 맞는다. 같은 `INV_X1`을 메모리에서 두 방식으로 읽었다. `modules`에 정의가 없으면 `BlackBox`이고 방향 미지정 핀은 `InOut`이다. `modules.INV_X1.attributes.blackbox = "1"`을 둔 정의가 있으면 현행 빌더는 `UserModule`로 만든다. `is_leaf()`는 거짓이고 그 속성은 IR에 남지 않는다. 빈 사용자 모듈을 이름만으로 바꾸지 말고 S1의 범위를 전자에 맞춘다. 동일 셀명이 여러 핀 폭·서명으로 나올 수 있으므로 모든 대상 리프의 기존 범위와 추가 핀은 살리고 방향은 이름으로 적용한다. (`src/yosys.rs:139-157`, `src/yosys.rs:175-184`, `src/yosys.rs:255-269`, `src/yosys.rs:464-510`, `src/ir.rs:198-209`, `tests/yosys_netlist.rs:628-653`)

단일 JSON은 `src/tui/mod.rs:71-78`에서 바로 반환한다. 이 분기와 `:85-89`의 `--yosys` 결과를 모두 적용 경로로 잇고 Verilog 직접 파싱 결과에는 두 번 적용하지 않는다. 현행 외부 명령은 `hierarchy`와 `prep -run coarse`를 쓴다. `--lib`는 결과의 매칭 셀을 표시하며 합성 도구의 기술 매핑을 바꾸지 않는다. (`src/yosys.rs:650-660`, `docs/PHASE_S1_PLAN.md:194`)

### 8. 병렬 브랜치의 입력과 통합 시점의 검증을 구분한다

`docs/PHASE_S1_PLAN.md:31`의 목록 중 `MUX4`와 `HA`는 `:170`의 파일 목록에 없다. A의 `:158`에는 `MUX2I`·SOP XOR·드모르간 NAND도 있다. B의 파일을 기다리지 않고 A는 메모리 문자열로 이 식들을 검사한다. 두 셀을 실제 파일에서도 검증할 계획이면 B 목록에 추가한다. C의 `.A(1'b0)`와 DFF 루프는 합성 IR로, D의 `P`와 Inspector는 합성 `CellLibrary`와 `Design`으로 확인한다. C의 구현 전 D에 실제 PG 배선 변화까지 요구하지 않는다. 두 파일을 함께 읽는 시험은 `:209-210`의 S1.2에 둔다. (`docs/PHASE_S1_PLAN.md:81-107`, `docs/PHASE_S1_PLAN.md:171`, `docs/PHASE_S1_PLAN.md:184`, `docs/PHASE_S1_PLAN.md:197`)

### 9. `sv-parser`가 주는 정보와 IR에 옮길 정보를 나눈다

`sv-parser` 0.13.5의 `parse_sv_str`에 파일명 `input.vg`를 주고 현재 `extract_modules`·`link_instances`를 실행했다. 문법 지원 주장은 맞다. 이름은 `text()`만 사용해도 역슬래시가 남으며 `Net`에는 종류를 담을 필드가 없다. (`docs/PHASE_S1_PLAN.md:58-59`, `docs/PHASE_S1_PLAN.md:168`, `src/ir.rs:134-140`, `src/verilog.rs:195-206`)

| 실험 입력 | 실제 AST·IR | S1-B 반영 |
|---|---|---|
| `supply0 VSS; supply1 VDD; tri t;` 및 `triand/trior/trireg/tri0/tri1` | 모든 `NetType`이 각각 나오고 현재 IR에는 일반 넷으로 들어간다. | `NetDeclaration::NetType`의 `nodes.0`을 사용한다. `tri*`를 `Tri`로 묶는 것은 표시용 분류다. (`sv-parser-parser-0.13.5/src/declarations/net_and_variable_types.rs:343-357`, `sv-parser-syntaxtree-0.13.5/src/declarations/type_declarations.rs:73-89`, `src/verilog.rs:447-454`) |
| 비 ANSI `inout tri \foo[0] `, ANSI `input tri a,b` | 앞은 `PortDeclaration`, 뒤는 `AnsiPortDeclaration` 경로다. `b`에는 별도 `NetType`이 없다. | 포트 헤더의 종류도 반영하고 방향·폭과 함께 상속한다. 후속 별도 선언이 기존 넷을 찾은 경우에도 `kind`를 채운다. (`src/verilog.rs:393-451`, `src/verilog.rs:492-527`) |
| `\u_alu/U1 `, `\alu_result[0] `, `.\A (…)`, `{a, \q[0] }` | `EscapedIdentifier`가 선행 `\`를 보존한다. 단독 식과 `AssignEdge`의 넷 ID는 같고 복합 식에는 종료 공백도 남는다. | 모듈·포트·선언·비 ANSI 정렬·인스턴스·핀·`nets_in`의 키를 같이 바꾼다. 복합 식은 식별자 토큰 단위로 처리한다. `text`가 이미 `SmolStr`를 만들므로 ‘무복사’는 추가 정규화 할당 생략까지만 해당한다. (`sv-parser-parser-0.13.5/src/general/identifiers.rs:142-158`, `src/verilog.rs:325`, `src/verilog.rs:530-543`, `src/verilog.rs:557-599`, `src/verilog.rs:621-627`, `src/verilog.rs:662-668`, `src/verilog.rs:701-733`) |
| `.A(1'b0), .B(1'b1)` | 둘 다 `BinaryNumber`다. `expr`은 각각 `1'b0`·`1'b1`, `net_ids=[]`다. | 상수 파서나 가상 넷이 필요 없다. 기존 `.en(1'b0)` 단언을 유지한다. (`src/verilog.rs:687-720`, `tests/verilog_fixtures.rs:452-486`) |

### 10. P&R에서 `assign` 경로까지 공급 넷을 뺀다

인스턴스 PG 연결을 모두 지운 메모리 예제에서 `assign result_out[0]=VSS; assign result_out[1]=VSS;`만으로 `VSS`에 `CellPin` 두 개가 남아 라우팅 대상이 됐다. `ends`에 넣기 전에는 자식 포트명으로 PG를 제외하고, 인스턴스와 `assign`이 함께 지나는 `add_cell`의 단자 계산 전에는 비포트 공급 넷을 제외한다. 마지막 `t.len() >= 2`에서만 거르면 셀 폭과 신호 핀 오프셋에 공급 핀이 이미 반영된다. `original_net`과 I/O 포트 넷은 유지한다. (`docs/PHASE_S1_PLAN.md:183-184`, `src/pnr/netlist.rs:19-29`, `src/pnr/netlist.rs:48-68`, `src/pnr/netlist.rs:71-104`, `src/pnr/netlist.rs:128-154`)

현행 회로도에서 라이브러리 없는 두 상수 핀은 이미 `A=1'b0`·`A=1'b1` 라벨을 가지며 둘 다 오른쪽이었다. 메모리에서 상수만 `Some(true)`로 둔 경우 기존 10개 설계의 장면 해시가 모두 일치했다. `driven`은 넷을 비운 핀의 면을 정할 수 없다. 명시적 입력 방향과 방향 미상의 상수 입력을 구분하고 빈 연결은 그대로 둔다. ‘기존 비 Liberty 출력 불변’에는 요청한 상수·공급 핀 변경을 예외로 적는다. DFF 피드백은 기존 SCC 내부 순서 계산만 끊고 실제 선은 남긴다. (`docs/PHASE_S1_PLAN.md:179-182`, `src/schematic/mod.rs:187-196`, `src/schematic/mod.rs:329-337`, `src/schematic/mod.rs:393-408`, `tests/schematic_layout.rs:683-734`, `tests/schematic_layout.rs:919-940`)

### 11. `P`가 회로도만 바꾸게 하고 세대는 공개 렌더 경로에서 관찰한다

`design.is_some()`은 P&R 단독 화면과 RTL을 동반한 Layout 화면에서도 참이다. 그때 왼쪽에 회로도를 덮어쓰지 않는다. `pane_view(false) == ViewMode::Schematic`일 때만 왼쪽을 교체하고 다른 모드에서는 다음 회로도 진입 때 설정을 적용한다. `v` 순서는 P&R → Split → Schematic이다. `rebuild_schematic`은 현재 없는 함수다. `show_module` 안의 레이어 복원과 `put_scene(false, scene)` 부분만 분리해 토글·계층 이동·리로드에 공용으로 쓴다. `set_view`는 카메라를 다시 맞추고 `show_module` 전체는 Split 오른쪽 P&R도 갱신한다. (`docs/PHASE_S1_PLAN.md:71-76`, `src/tui/app.rs:305-324`, `src/tui/app.rs:349-359`, `src/tui/app.rs:596-603`, `src/tui/app.rs:661-674`, `src/tui/app.rs:687-723`, `src/tui/input.rs:210-223`)

`tests/synopsys_tui.rs`에서 `app.left.scene_gen`을 읽으면 E0616이다. `pub(super)`를 유지하고 `App::with_surface`에 기존 `Spy` 방식의 표면을 넣어 `FrameContext.scene_gen`을 전후 비교하거나 `app.rs` 내부 테스트에서 직접 확인한다. `P`는 기존 명령·반복 키와 충돌하지 않는다. Inspector는 `conn_port`를 재사용해 위치 핀도 찾고 입력 핀의 알려진 용량만 합한다. 면적·용량 누락을 측정값 0으로 표시하지 않는다. PG 배지가 토글과 무관한 메타데이터라면 캐시 키를 늘릴 이유도 없다. (`src/tui/app.rs:62-70`, `src/tui/app.rs:207-225`, `src/tui/app.rs:985-1004`, `src/render/mod.rs:58-80`, `src/tui/view.rs:67-90`, `src/tui/view.rs:245-281`, `src/tui/input.rs:54-87`, `src/tui/input.rs:112-123`, `src/tui/inspector.rs:44-50`, `src/tui/inspector.rs:77-124`, `src/tui/inspector.rs:314-323`)

### 12. 스트리밍의 완료 조건과 속도 목표를 구분한다

`docs/PHASE_S1_PLAN.md:14`·`:125`의 ‘100MB 이상 수십 ms’는 `:31`·`:158`의 수 MB 메모리 파싱과 `bench --no-run`으로 측정할 수 없다. 예를 들어 100 MB에 50 ms면 초당 2 GB를 읽고 해석해야 한다. 수치는 release에서 입력 바이트·시간·입력 매체를 측정한 뒤 적는다. 작은 버퍼에서 주석 경계·이스케이프 따옴표·줄 연속·중첩 괄호가 갈라져도 LUT 뒤의 다음 셀과 오류 줄 번호가 맞는지 확인한다. CI 시간 제한은 두지 않는다. `load_lef`의 파일 순서와 후행 이름 우선은 재사용할 규칙이다. 그 렉서는 전체 문자열과 `#` 주석을 전제하므로 `BufRead`용으로 억지로 일반화하지 않는다. (`src/phys/def_lef.rs:38-56`, `src/phys/def_lef.rs:755-769`, `src/phys/def_lef.rs:798-838`)

## 코드·행 번호 대조

- **타입과 비교** — `Design`은 `Debug, Clone, Default, PartialEq, Eq`, `Module`·`Net`·`Port`는 `Debug, Clone, PartialEq, Eq`다. `docs/PHASE_S1_PLAN.md:45`에서 빠진 것은 `Design: Default`다. `assert_eq!` 자체는 `PartialEq`와 `Debug`를 사용한다. `Eq`는 현행 공개 파생 계약이다. `Option<f64>`의 `Eq` 파생에서 E0277을 재현했다. 두 메타 타입이 모든 필드를 비교하고 실수에만 `map(f64::to_bits)`를 적용하면 유지할 수 있다. `+0.0`과 `-0.0`도 구분하는 정책이다. `Option<Arc<CellLibrary>>` 때문에 `CellLibrary`에 필요한 파생은 `Debug, PartialEq, Eq`다. `Design` 복제는 `Arc`를 복제하고 기본값은 `None`이다. `CellLibrary: Clone + Default`까지 강제하지 않는다. `#[default] Wire`에는 `NetKind: Default` 파생이 필요하다. `GateKind`와 `PortDir` 모두 `Copy`이고 `Default`는 없다. (`src/ir.rs:88-102`, `src/ir.rs:134-140`, `src/ir.rs:156-174`, `src/ir.rs:211-222`, `src/ir.rs:269-274`, `tests/yosys_netlist.rs:818-824`)
- **리터럴** — `Net` 4파일 7곳은 정확하다. `src/verilog.rs:521`, `src/yosys.rs:333`, `tests/schematic_layout.rs:34`, `benches/sililand_bench.rs:103`·`:109`·`:115`·`:131`이다. 별개로 `Design`은 `tests/schematic_layout.rs:200`·`:216`·`:295`·`:806`·`:840`·`:885`·`:986`과 `benches/sililand_bench.rs:197`의 8곳이다. 파서 둘은 `Design::default()`를 쓴다. `:184`의 기존 테스트 무변경은 S1.0의 필드 보완 이후 단언·해시 유지로 읽는다. (`docs/PHASE_S1_PLAN.md:46`, `docs/PHASE_S1_PLAN.md:144`, `src/verilog.rs:42`, `src/yosys.rs:150`)
- **clap 재현** — 현재 인자 선언에 제안 필드를 메모리로 더해 4.6.10에서 검사했다. 6개 도움말 모두 `--lib` 1회, `--show-pg`는 `pnr`만 0회이고 나머지는 1회다. `--lib mini.lib alu_syn.vg`는 경로 하나를 남기고 `alu_syn.vg --lib a.lib --lib b.lib`는 두 값을 순서대로 받았다. `num_args=1..`를 준 대조군은 `MissingRequiredArgument`였다. 옵션은 하위 명령 뒤에 쓴다. `--lib mini.lib schematic alu_syn.vg`는 `schematic`도 경로로 읽었다. 기존 `help_lists_each_option_once`는 3개 명령의 포함·부재만 보므로 새 옵션은 실제 등장 횟수도 검사한다. (`docs/PHASE_S1_PLAN.md:65-71`, `src/main.rs:22-80`, `src/main.rs:84-160`, `src/main.rs:246-262`, `tests/cli_validation.rs:57-69`, `tests/cli_validation.rs:93-133`)
- **HELP 재현** — 고정 배열 길이 32를 33으로 바꾸고 `m` 다음 27번째에 `P`를 넣어 현행 `render_help`·`Scroll`을 `TestBackend`로 실행했다. 120×24는 본문 22행, `End` 오프셋 11이다. 첫 페이지에는 Pan, 마지막 페이지에는 PG와 Search가 보였다. 200×60에서는 Cycle surface와 Toggle minimap이 함께 보였다. 기존 테스트를 건드릴 이유가 없다. (`docs/PHASE_S1_PLAN.md:75`, `src/tui/modals.rs:19-52`, `src/tui/modals.rs:99-121`, `src/tui/app.rs:113-146`, `tests/tui_integration.rs:402-405`, `tests/tui_integration.rs:652-687`, `tests/phase2_integration.rs:57`, `tests/phase2_integration.rs:134-135`)

## 가드·과설계 감사

검수에서 추가한 제품 가드는 없다. 아래 표는 계획의 검사·상태·플래그·우회 경로와 일반 사용 시 결과다. (`docs/PHASE_S1_PLAN.md:44-76`, `docs/PHASE_S1_PLAN.md:113-130`)

| 항목과 판정 | 사용 상황 | 사용자가 보는 결과 |
|---|---|---|
| 반복 `--lib`, 빈 목록 분기, 후행 셀 우선 유지 | 미지정 또는 같은 셀이 있는 두 파일을 순서대로 지정 | 미지정은 기존 로더를 쓰고 중복 셀은 마지막 파일의 메타데이터를 본다. 단위 기본값은 파일마다 1 pF로 다시 시작한다. |
| 파일 경계 오류 유지 | 잘못된 파일, 닫히지 않은 문자열·주석·그룹 | 최초 로드 시 파일과 1부터 시작하는 줄 번호로 실패한다. 재로드 실패 시 현행 화면이 남는다. (`src/tui/app.rs:608-626`) |
| 미사용 그룹 건너뛰기, 내부 핀 제외 유지 | 대형 LUT나 `direction: internal`이 섞인 셀 | 외부 핀·함수·면적만 보인다. 스킵과 일반 토큰 처리의 인용·주석 규칙은 공유한다. |
| 6변수 진리표와 `Other` 유지 | SOP XOR, 드모르간 NAND, MUX4, HA/FA 또는 미지원 식 | 표현이 달라도 같은 심볼을 쓰고, 미지원 식·버퍼·타이셀·AOI/OAI는 일반 셀과 원문을 본다. 6은 MUX4에 필요한 변수 수다. PG 개수는 세지 않는다. |
| `ff/latch → Dff`, `SeqKind` 유지 | 순차셀 선택 | 기존 DFF 심볼·피드백 처리를 쓰고 Inspector에서 FF와 Latch를 구별한다. (`src/ir.rs:176-194`, `src/pnr/cell_lib.rs:26-40`) |
| `cell_lib` 단일 소유와 리프 조회 유지, 별도 매핑 캐시 생략 | 같은 셀이 반복되거나 RTL과 셀명이 같음 | 메타데이터를 공유하고 사용자 모듈의 계층은 유지한다. `cell_meta`와 `is_pg_pin`의 이름 조회 기준을 통일한다. |
| 미정의 셀·추가 핀 보강 유지 | 파일에 셀 또는 연결된 웰 핀이 없음 | 없는 셀은 기존 블랙박스로, 추가 핀은 `InOut`으로 보인다. 숨길 PG를 이름만으로 정하지 않는다. |
| `--show-pg`·`P`와 표시 상태 하나 유지 | 전원 핀 확인, Split 이동, 키를 길게 누름 | 기본 숨김에서 회로도만 전환한다. 반복 이벤트로 되돌아가지 않는다. `[PG]`는 표시 설정이며 PG 메타데이터가 없으면 핀 변화가 없다. |
| 공급·상수 인라인 처리와 P&R 필터 유지 | 입력을 전원에 묶거나 `assign`에 공급 넷 사용 | 신호 타이오프는 왼쪽 라벨, 표시한 PG는 회로도 배선, P&R에는 신호 배선만 남는다. |
| Inspector 조건부 합계·단위 유지 | 셀·모듈·넷 선택 | 인스턴스별 면적 합계와 수신 입력 용량 합계를 보여 준다. 0.1 pF 미만은 fF로 표시한다. 별도 합계 상태는 두지 않는다. |
| 과도한 거부 두 가지 삭제 | `export --mode pnr --lib …` 또는 `flow top.v --lib …` | 두 경우는 실행한다. 실효 없는 조합만 1번 표에 따라 기존 `reject`로 거부해 원래 출력 파일을 보존한다. |
| 공개 `layout_module`·`parse_verilog` 유지, 중복 파이프라인 생략 | 옵션 없이 기존 API를 호출 | 기본값으로 동일 본문을 실행한다. 문자열 파서도 리더를 재사용한다. 스텁은 트랙 병합 때 실제 본문으로 교체한다. |

**분류기 판단** — `GateKind`를 셀명이나 연산자 한 글자로 정하면 같은 XOR의 SOP 표현, 출력 순서가 바뀐 가산기, 복합 게이트가 섞인다. 요구 범위에는 작은 진리표가 적절하다. 입력 변수에 `u64` 패턴을 부여해 식을 한 번 읽고 출력 마스크를 비교하면 별도 AST 저장·64회 재파싱·모든 순열 표가 필요 없다. 1변수 직결은 `Other`로 먼저 구분하고 HA/FA의 두 출력은 같은 변수 순서로 평가한다. MUX는 선택선 후보를 고정했을 때 남은 출력이 데이터 입력 하나인지 검사한다. 6변수는 유효 행이 64개이므로 `1u64 << 64`를 만들지 않는다. (`docs/PHASE_S1_PLAN.md:52-56`, `docs/PHASE_S1_PLAN.md:155-158`)

## 병렬 소유권·규모·Brief 점검

**Wave S1.1의 기재된 쓰기 파일 교집합은 비어 있다.** A 2개, B 4개, C 3개, D 7개다. S1.0에 `ir.rs`의 핀 순서·타입·함수 반환형과 기본값을 고정한다. 2번의 Flow 파일을 B에 추가해도 겹치지 않는다. S1.2가 `main.rs`를 다시 받으므로 S1.0~S1.1의 스텁 상태를 CLI 완료로 취급하지 않는다. 실제 파일을 읽는 E2E와 출력 보존 검사는 이때 실행한다. (`docs/PHASE_S1_PLAN.md:78-107`, `docs/PHASE_S1_PLAN.md:136-146`, `docs/PHASE_S1_PLAN.md:201-212`)

| 단계 | Core / 3배 중단선 | 현실성·먼저 줄일 항목 |
|---|---:|---|
| S1.0 | 120 / 360 | 타입·동등성·리프 승격만으로 하한에 가깝다. 포트 구성 규칙을 B와 중복하지 않는다. 기본값 배선과 스텁도 제품 코드에 센다. |
| A | 280 / 840 | 가장 빠듯하다. 기존 메모리 기반 LEF 렉서만 약 90행이다. 연속 행·경계 처리·진단까지 120행, 추출 70행, MUX4·두 출력까지 90행은 낙관적이다. 두 번째 렉서와 범용 불리언 엔진부터 뺀다. |
| B | 85 / 255 | 하한이다. 이름 사용처 전환·포트 종류 상속·위치 연결·Flow까지 포함한다. 기존 AST와 `link_instances`를 재사용한다. |
| C | 60 / 180 | 기존 `starts`를 옮기고 두 경로에 같은 공급 넷 판정을 쓰면 가능하다. 라우터나 별도 PG 레이어는 건드리지 않는다. |
| D | 110 / 330 | Inspector·단위·합계까지 보면 하한이다. 기존 끝점 순회와 `put_scene`을 쓰고 토글용 상태 복제와 별도 캐시를 뺀다. |
| S1.2 | 45 / 135 | 기존 `given`·`verilog_options`·`reject`와 CLI 테스트 보조 함수를 쓰면 가능하다. `--lib`를 전역 인자로 다시 등록하지 않는다. |

계획의 **Core 합계는 700행**이고 여섯 중단선의 산술은 맞다. 2,100행을 공동 예산으로 쓰지 않는다. 새로 쓰거나 다시 쓴 제품 코드만 트랙별로 세고 테스트·픽스처·문서는 분리한다. 중단선에 이르면 중복을 덜어낸다. 기존 테스트와 출력 파일 보호는 유지한다. (`docs/PHASE_S1_PLAN.md:19-28`)

## 크로스-페이즈 정합성

- **S2** — S1.2에서 실제 인스턴스·핀·넷을 대조하고 S2.0에서 같은 이름을 timing·SDF에 쓴다. `StaArgs`는 별도라 이름 충돌이 없다. `run_with_sta` 경로도 `show_pg`와 이미 로드한 설계를 보존하고, PG 토글 뒤 동일한 회로도 생성 경로에 오버레이를 붙인다. (`docs/PHASE_S2_PLAN.md:68-74`, `docs/PHASE_S2_PLAN.md:147`, `docs/PHASE_S2_PLAN.md:159`, `docs/PHASE_S2_PLAN.md:172`)
- **S3** — `Load Cap`은 라이브러리 입력 핀 합계다. SPEF `Cap`은 추출 넷 값으로 별도 표기한다. `w`와 `P`는 겹치지 않는다. DEF 토큰의 이스케이프 보존과 조회용 해제는 S3에서 다룬다. S1은 Verilog 선행 기호만 처리하고 `Name` 포매터는 그대로 둔다. (`docs/PHASE_S3_PLAN.md:90-93`, `docs/PHASE_S3_PLAN.md:95-112`, `tests/pnr_def_bridge.rs:458-472`)
- **S4** — 통합 호출은 `layout … --rtl alu_syn.vg --lib mini_stdcell.lib`를 사용해야 셀 메타데이터까지 검증된다. `--drc`·`V`·괄호 키는 S1과 겹치지 않는다. S4 목록의 `alu_icc2.lef`는 S3의 생성 목록에 없다. S3 예시는 `fixtures/layout/alu_sky130.lef`를 쓴다. S4에서 실제 매크로와 맞는 LEF 경로 또는 생성 담당을 확정한다. S1의 `.lib`는 물리 치수용 LEF 역할을 하지 않는다. (`docs/PHASE_S3_PLAN.md:10-14`, `docs/PHASE_S3_PLAN.md:154-161`, `docs/PHASE_S4_PLAN.md:21`, `docs/PHASE_S4_PLAN.md:160-167`, `docs/PHASE_S4_PLAN.md:302`, `docs/PHASE_S4_PLAN.md:316`)

### 제외한 작업과 사용자 영향 (Left Out)

- NLDM/CCS 수치·전력·STA 계산과 `statetable` 해석은 생략한다. S1은 셀 함수·방향·면적·핀 용량을 보여 주며 `statetable`만 있는 셀은 순차 동작을 해석하지 않는다.
- 별도 `.lib` 감시 디렉터리를 추가하지 않는다. 기존 감시 폴더 안의 `.lib` 변경은 현재 이벤트 필터를 통과한다. 외부 PDK만 바꾸면 다음 설계 재로드 때 반영된다. (`src/tui/mod.rs:108-114`, `src/tui/mod.rs:343-380`)
- RTL↔게이트 분할 비교와 콘 추적은 S1에서 생략한다. S2~S4의 명시된 범위는 타이밍·RC·물리 실습이다. 두 기능의 납품 시점은 이 계획들에 정해져 있지 않다. (`docs/PHASE_S1_PLAN.md:4`, `docs/PHASE_S1_PLAN.md:129`, `docs/PHASE_S2_PLAN.md:3`, `docs/PHASE_S3_PLAN.md:25`, `docs/PHASE_S4_PLAN.md:21`)

검수 산출물은 이 보고서 한 파일이다. 제품 코드 Core 추정 0행, 실제 0행, 추가 코드 0행, 추가 테스트 파일 0개다. 계획서와 기존 단언은 변경하지 않았다.
