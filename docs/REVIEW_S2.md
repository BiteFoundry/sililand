# Phase S2 계획 독립 검수

## 핵심 판정

검수를 완료했다. **v1.0은 수정 후 착수한다.** 지적은 **16건**이다. 1번은 컴파일 오류이고 2~16번은 S1 인계, 지연 해석, 표시·선택, 실행 조합에서 사용자에게 다른 결과를 주는 계약 문제다. 레이어 번호 5·6과 S2.0 → A~D 병렬 → S2.2 순서는 유지한다. 분기 전에 입력 자료별로 어떤 값을 어느 도형에 표시할지 확정해야 한다.

검수 기준은 Windows의 `main` **`28e1c5d`**와 작업 트리의 계획서 4개다. 이 글에서 S2 행 번호는 `docs/PHASE_S2_PLAN.md`를 가리킨다. 현행에는 `src/sta/`와 `fixtures/synopsys/`가 없다. S1 병합 후 검증할 항목과 현행에서 재현한 결과를 구분했다.

| 미결 사항 | 권고 |
|---|---|
| `export --mode pnr --timing` | SVG·DEF 모두 STA 세 옵션을 입력 읽기 전에 거부한다. 물리 오버레이는 DEF 입력으로 연다. 16번 참조. |
| `show_clocks` | 표시할 클럭 또는 I/O 지연이 있으면 처음부터 켠다. 리포트도 주면 첫 경로와 함께 켠다. 타이밍 파일만 준 경우 클럭 그룹을 만들지 않는다. |
| `alu_syn.vg` 리프 이름 | S1이 만든 실제 인스턴스·셀 타입·핀·비트 연결을 S2.0에서 확인한다. A·B·C가 같은 launch → 조합 셀 → capture 예시를 사용한다. `U_ADD_0/COUT`은 예시다. |

**현행 검증**에서 `cargo fmt --check`, `cargo clippy --locked --offline --all-targets -- -D warnings`, `cargo test --locked --offline --quiet`가 통과했다. 315건 성공, 0건 실패, 기존 제외 3건이다. 기본 및 서브커맨드 5개의 `--help`가 성공했다. 기존 ALU의 Mini P&R SVG는 98개 항목과 12/12 라우팅, DEF+LEF Plotter SVG는 57개 항목을 출력했다. 현행 CLI는 물리 입력의 `--mode pnr`와 미구현 `--timing`을 거부한다. (`tests/flow_runner.rs:1406`, `tests/phys_gds.rs:214`, `tests/yosys_netlist.rs:728`)

## 착수 전에 고칠 항목

### S2.0 · 동결할 타입과 실행 경로

1. **`StaState.gen`은 Rust 2024에서 컴파일되지 않는다.** `struct StaState { gen: u64 }`를 표준 입력으로 `rustc --edition 2024 --crate-type lib --emit=metadata`에 주어 `expected identifier, found reserved keyword` 오류를 재현했다. 필드명을 `generation` 또는 `sta_gen`으로 통일한다. `edition = "2024"`와 `unsafe_code = "forbid"`는 맞다. (S2 6, 61, 196행, `Cargo.toml:4`, `Cargo.toml:51-52`)

   S2 59~60행의 두 위치는 맞지만 표기한 튜플 길이는 **추가 후** 기준이다. `QueryKey`는 현재 4개(우측 여부·줌 비트·깊이·overview 세대)에서 5개로, `InspectorKey`는 3개(선택·경로·overview 세대)에서 4개로 늘린다. 두 생성부에도 끝에 한 번만 붙인다. (`src/tui/app.rs:56-59`, `src/tui/app.rs:484-500`, `src/tui/inspector.rs:24-25`, `src/tui/inspector.rs:44-49`)

2. **S1 이후의 API를 기준으로 고정하고 S2~S4가 한 번에 열리는 경로를 만든다.** 현행 `LoadConfig`는 5필드다. S1은 `lib`를 추가해 6개로 만들고 `run`·`run_layout`·`run_flow` 끝에 `show_pg`를 붙인다. S2와 S3의 ‘5개 유지’를 ‘S1 병합본 유지, STA·SPEF는 별도 전달’로 바꾼다. S2의 `run_with_sta`·`run_layout_with_sta`와 S3의 `run_with_spef`·`run_layout_with_spef`를 각자 전용 자료만 받게 만들면 `--timing --spef`를 함께 넘길 호출 경로가 없다. (S2 68, 194~196, 209행, `src/tui/mod.rs:42-65`, `src/tui/mod.rs:101-147`, `docs/PHASE_S1_PLAN.md:65-74`, `docs/PHASE_S3_PLAN.md:108-112`)

   **권고안**은 S1 공개 함수와 `App` 생성자를 유지하고, RTL·Layout별 옵션을 받는 진입점을 한 쌍만 두는 것이다. 기존 함수는 기본 옵션으로 위임한다. 작은 `ViewOptions`에 S2 시점의 `show_pg`와 `StaBundle`만 두고 S3·S4가 도착할 때 각 자료를 추가한다. 앱을 만들고 옵션을 한 번 적용한 뒤 기존 `run_app`으로 들어간다. RTL 감시기와 물리용 표면 선택은 현재 경로에 둔다. CLI와 헤드리스 테스트가 같은 적용 코드를 사용해야 한다. (`src/main.rs:383-428`, `src/tui/mod.rs:103-114`, `src/tui/mod.rs:129-136`, `docs/PHASE_S4_PLAN.md:163-167`)

### S2-A · 리포트와 정적 SDC

3. **두 표 형식에서 경로와 요약의 경계를 먼저 자른다.** OpenSTA 사용 예는 `report_checks -format full`이다. Synopsys의 `report_timing`은 설명이 앞에, OpenSTA는 숫자가 앞에 있다. [PrimeTime 예제](https://picture.iczhiku.com/resource/eetop/WYIeejIrAFgpIxNm.pdf#page=42)에서는 도착 시간이 1.87 뒤에 −1.87로 다시 나오며, [OpenSTA 실제 출력](https://github.com/The-OpenROAD-Project/OpenSTA/blob/107f9ea3c265af7cb2429e192fa8476a442b77b7/search/test/search_path_delay_output.ok#L2-L26)도 0.10 뒤에 −0.10을 출력한다. 마지막 값을 채택하면 도착 시간의 부호가 뒤집힌다. (S2 33, 143, 157~160행)

   `Startpoint`마다 새 경로를 시작하고, 첫 도착 합계로 데이터 구간을 닫는다. 이후 capture 클럭·검사·요약을 단계에 넣지 않는다. launch 쪽의 클럭 버퍼도 시작점 기준으로 분리한다. slack의 값과 보고서의 MET/VIOLATED 판정은 함께 보존한다. 감싸진 포인트의 다음 행은 같은 표의 숫자 행일 때만 잇는다. 다음 경로 또는 EOF까지 slack이 없는 조각으로 정상 경로를 만들지 않는다. [OpenSTA 전파 클럭 예](https://github.com/The-OpenROAD-Project/OpenSTA/blob/107f9ea3c265af7cb2429e192fa8476a442b77b7/search/test/search_crpr_data_checks.ok#L1-L30)

4. **`max(Incr)`의 의미를 ‘데이터 단계 중 최대 증가분’으로 제한한다.** [OpenSTA 상세 출력](https://github.com/The-OpenROAD-Project/OpenSTA/blob/107f9ea3c265af7cb2429e192fa8476a442b77b7/search/test/search_report_path_detail.ok#L35-L52)은 Fanout·Cap·Slew가 앞에 오며 `(net)` 행에는 숫자가 없다. [Synopsys의 입력 핀 옵션 설명](https://picture.iczhiku.com/resource/eetop/SyKEetYtKuHgfmnm.pdf#page=249)처럼 입력 핀까지의 증가분이 배선 지연일 수 있다. 출력 핀만 보이는 표에서는 셀과 배선이 합쳐진다. 헤더로 열을 고르고 `*` 등의 주석·빈 열을 처리한다. 숫자 없는 넷 이름은 매칭에 남기고 지연 0을 만들지 않는다. 분리할 수 있는 아크만 `cell_vs_net_totals()`로 분해한다. (S2 57, 143, 157, 184, 200행)

   홀드 경로에서 가장 느린 셀이 위반 원인이라고 가르치면 틀린다. 별은 최대 증가분의 위치로 설명한다. [OpenSTA의 recovery·removal 예](https://github.com/The-OpenROAD-Project/OpenSTA/blob/107f9ea3c265af7cb2429e192fa8476a442b77b7/search/test/search_path_end_types.ok#L1-L86)에도 max/min이 찍힌다. 확인한 setup/hold에만 해당 이름을 붙이고 나머지는 원문을 쓴다. [OpenSTA 단위 규칙](https://github.com/The-OpenROAD-Project/OpenSTA/blob/master/doc/Examples.md)에 따라 리포트·SDC 숫자의 단위를 SDF에서 가져오지 않는다. 실습 자료는 ns로 맞추고 근거 없는 주파수 변환은 생략한다.

5. **정적 SDC 6종은 명령 경계와 대상 종류를 보존해야 한다.** 줄 단위로 `#`·`;`를 잘라내면 따옴표 안의 이름이 손상되고, 여러 줄의 `if {0} { ... }` 안에 있는 `create_clock`이 실행된 제약처럼 나타난다. 연속 줄을 접고 따옴표·중괄호·대괄호·이스케이프를 추적해 최상위 명령을 나눈다. 주석은 명령 시작에서 인식한다. 동적 명령은 본문 전체를 한 번 건너뛴다. `[get_ports {instr[0] instr[1]}]`의 내부 `]`는 래퍼 끝이 아니다. (S2 117, 123, 144, 155~160행, [Tcl 구문 규칙](https://www.tcl-lang.org/man/tcl8.6.13/TclCmd/Tcl.html))

   래퍼를 문자열로 평탄화하면 같은 이름의 핀·포트·클럭이 섞인다. `all_inputs`·`all_outputs`는 설계의 포트 방향으로 펼치고, 생성 클럭은 source와 target을 구분한다. 음수 I/O 지연, `-min/-max`, 예외의 `-from/-through/-to`, multicycle 횟수·setup/hold를 보존한다. 정적인 master와 배수가 분명할 때만 파생 주기를 표시한다. 조회에 필요한 방향과 연결 정보는 `src/ir.rs:89-103`, `src/ir.rs:117-140`에 있다. Tcl 평가기는 필요 없다.

### S2-B · SDF의 단위와 지연 귀속

6. **생략한 `DIVIDER`의 기본값은 `.`이다.** S2 170행의 `/`를 적용하면 `(INSTANCE u_alu.U1)`이 하나의 토큰으로 남는다. 명시한 `/`와 `.`를 모두 받고 이스케이프되지 않은 구분자만 나눈다. 빈 `(INSTANCE)`는 현재 범위이며 그 아래 `INTERCONNECT`를 잃어서는 안 된다. 숫자·인용문·주석의 점은 바꾸지 않는다. `TIMESCALE` 생략 시 1 ns, `100 ps`와 `100ps`에서 값 2는 모두 0.2 ns다. 1·10·100과 소수 표기, s·ms·us·ns·ps·fs의 배율을 입력에서 한 번만 적용한다. (S2 166~173행, [IEEE 1497 §5.2.7](https://picture.iczhiku.com/resource/eetop/SHidrtZqOypfRmVv.pdf#page=23), [§5.2.11](https://picture.iczhiku.com/resource/eetop/SHidrtZqOypfRmVv.pdf#page=24), [§5.3](https://picture.iczhiku.com/resource/eetop/SHidrtZqOypfRmVv.pdf#page=27))

7. **삼중값·출력 전이·조건을 따로 읽는다.** `(IOPATH (posedge CK) Q (1:2:3) (4:5:6))`은 입력 에지 하나에 출력 상승·하강 지연 두 개를 준다. typ은 각각 2와 5이며 합산하지 않는다. `(::0.15)`, `(0.1::0.2)`, `(0.1::)`, `()`의 빈 칸은 0과 구별한다. 단일 값은 그대로 쓰고 `typ_or_max()`에서 둘 다 빠지면 남은 min의 의미를 보존한다. 조건별 IOPATH와 fanout별 배선 아크도 별도 행이다. 일치하는 조건·전이·코너를 특정할 수 있을 때만 경로 합계를 낸다. (S2 145, 166~173행, [IEEE 1497 §5.4.1](https://picture.iczhiku.com/resource/eetop/SHidrtZqOypfRmVv.pdf#page=29), [§5.4.5](https://picture.iczhiku.com/resource/eetop/SHidrtZqOypfRmVv.pdf#page=35))

   범위는 `DELAY/ABSOLUTE` 아래의 명시한 아크로 고정한다. 괄호 깊이와 인용·주석을 구분해 `COND` 안의 조건식과 IOPATH를 분리하고 `INCREMENT`·`TIMINGCHECK`를 통째로 넘긴다. 파일 전체에서 키워드를 재귀 검색하면 증분까지 절대 지연에 들어간다. 완전한 SDF 문법 트리나 조건식 평가기는 생략한다.

8. **`SdfData`만으로 임의의 넷 이름을 받는 `interconnects_for_net()`은 구현할 수 없다.** [IEEE 1497 §5.4.11](https://picture.iczhiku.com/resource/eetop/SHidrtZqOypfRmVv.pdf#page=40)의 INTERCONNECT는 드라이버 핀과 부하 핀을 준다. 예를 들어 `u_rf/rdata1 → u_alu/a`에 `op_a` 문자열은 없다. DEF에는 이 연결이 있어도 로더가 `( component pin )`을 건너뛰고 `PhysNetMeta`에는 이름·ID·범위만 남는다. 이 제약은 DEF 단독의 클럭 수신 셀 판정에도 적용된다. (S2 17~18, 145, 171, 185, 200행, `fixtures/layout/alu_sky130.def:29-32`, `fixtures/layout/alu_sky130.def:45-48`, `src/phys/def_lef.rs:637-649`, `src/phys/mod.rs:367-401`)

   B는 INSTANCE 기준으로 정규화한 양 끝 핀과 지연을 반환한다. C가 `PortConn.net_ids`와 이름·위치 기반 포트, 또는 리포트의 명시적 넷과 양 끝 핀으로 결합한다. S1의 CLK 메타데이터와 실제 연결로 수신 셀을 정하고 전체 팬아웃을 클럭 셀로 추정하지 않는다. 예시의 RTL은 `clk → u_rf.clk`다. DEF 단독에서도 연결을 표시하려면 S2.0에서 `src/phys/def_lef.rs`와 `src/phys/mod.rs`를 맡아 넷별 핀 쌍을 남긴다. 클럭 핀이라는 근거가 없으면 루트·연결 핀까지만 표시한다. (`src/ir.rs:117-140`, `src/tui/inspector.rs:314-323`, `fixtures/verilog/02_alu_hier.v:62-90`, `docs/PHASE_S1_PLAN.md:76`)

### S2-C · 계층, 물리 도형과 선택

9. **상위 박스로의 투영과 실제 리프 매칭을 구분한다.** S1이 명시한 것은 `alu_top`, 이스케이프 이름의 예, 셀 종류다. S2의 `u_alu/U_ADD_0/COUT (sky130_fd_sc_hd__fa_1)`이나 포트 4개·소유자 3개가 S1에서 확정됐다는 근거는 없다. S2.0에서 실제 합성 넷리스트와 Liberty에 존재하는 이름·핀·넷 조합을 골라 리포트·SDC·SDF에 맞춘다. 표준셀 예시 `FA_X1`의 핀 이름도 원본에서 확인한다. (S2 8, 52~57, 74, 147, 159, 172, 186행, `docs/PHASE_S1_PLAN.md:32`, `docs/PHASE_S1_PLAN.md:168-171`)

   RTL의 `u_alu` 내부는 `assign` 두 개뿐이다. drill-down 성공 예는 `u_alu/a[0]` 또는 `u_alu/y[0]`로 두고, 존재하지 않는 합성 게이트는 안쪽에서 매칭하지 않는다. `HierarchyPath`는 ID 벡터다. 인스턴스 이름으로 현재 경로를 복원해 세그먼트 경계를 맞추고, 다른 분기의 동명 포트는 제외한다. 평탄화된 이름은 전체 이름, 마지막 핀을 뺀 이름, 상위 소유자 순으로 찾는다. `u_rf → u_alu → u_rf`에서 별과 라벨은 박스별로 묶되 단계 표와 왕복 연결 순서는 보존한다. (`fixtures/verilog/02_alu_hier.v:36-45`, `fixtures/verilog/02_alu_hier.v:72-92`, `src/ir.rs:246-266`, `src/tui/app.rs:403-425`)

10. **물리 조회 키와 Scene의 선택 키가 다르다.** `CrossProbeMap`은 이름 검색기가 아니다. `rtl_to_phys`에는 `DesignRef`가 필요하므로 C의 물리 함수에 선택적 RTL 문맥이나 이미 해석한 참조를 전달한다. Split의 `query_viewport`는 `xprobe.resolve` 결과를 쓰고 `export_scene`은 맵 없이 `PhysicalCell/PhysicalNet`을 쓴다. `clk`는 RTL Net으로 매칭되면서 Port 역조회도 가능하다. 활성 장면의 키에 맞춰 도형을 찾고 원래 비트명은 보존한다. 동일 버스로 축약된 모든 비트를 자동으로 같은 경로에 넣지 않는다. (S2 53~55, 146, 183~186행, `src/phys/hier.rs:35-47`, `src/phys/hier.rs:81-106`, `src/phys/hier.rs:162-168`, `src/phys/cross_probe.rs:8-18`, `src/phys/cross_probe.rs:115-121`, `tests/phys_def_xprobe.rs:514-539`, `tests/phys_def_xprobe.rs:642-650`)

    `plain`·`cuts`·`Scope::bus`는 비공개다. 현재 매핑은 정확 이름, 이스케이프되지 않은 구분자, 모호하지 않은 접미사, 한 번 쓰인 하위 모듈, 설정된 괄호의 숫자 비트를 구별한다. `u_dec\/x`를 `u_dec` 아래로 보내거나 `alu_result[31]`을 DEF의 유일한 `alu_result[0]`로 보내면 안 된다. 같은 규칙이 필요한 최소 함수만 S2.0에서 공유하고 C에 별도 매핑 엔진을 만들지 않는다. (`src/phys/cross_probe.rs:44-111`, `src/phys/cross_probe.rs:197-235`, `tests/phys_def_xprobe.rs:589-650`, `docs/PHASE_S3_PLAN.md:96-105`)

    도형은 스키매틱의 게이트 `Symbol`·블록 `Rect`·넷 `Polyline`과 DEF의 배선 `Rect/Polygon`을 구별한다. 물리 셀 `bbox`는 이미 Y를 뒤집은 월드 좌표다. LEF가 없으면 점이므로 기본 `sililand file.def`에서는 원점 마커·라벨로 표시하고 박스 검증은 `--lef`를 준다. `result_out`의 핀과 `alu_result[0]` 배선은 DEF에서 이름이 다르다. (`src/schematic/mod.rs:723-764`, `src/schematic/route.rs:258-269`, `src/phys/hier.rs:245-315`, `src/phys/mod.rs:368-386`, `tests/phys_def_xprobe.rs:291-308`, `fixtures/layout/alu_sky130.def:18`, `fixtures/layout/alu_sky130.def:49-53`)

11. **강조 사각형에 `Some(r)`를 붙이면 내부 배선 클릭을 빼앗는다.** 채움이 없어도 `SceneItem::hits`는 `Rect` 내부 전체를 클릭 대상으로 본다. `hit_test`가 보이는 대상 중 가장 큰 `(z, index)`를 고른다. 예를 들어 DEF+LEF의 `u_rf` 박스 안 월드 좌표 `(28.05, -16.5)`에는 폭 0.2 μm인 `clk`의 met2 세로선이 있다. z=90 배선 위에 z=950의 셀 참조를 얹으면 넷 대신 셀이 선택된다. (S2 56, 184행, `src/scene.rs:397-405`, `src/scene.rs:566-579`, `fixtures/layout/alu_sky130.def:30-32`, `tests/phys_def_xprobe.rs:171-181`, `src/phys/def_lef.rs:18-19`, `src/phys/def_lef.rs:637-665`, `src/phys/presets/sky130.toml:66-70`)

    기존 대상 위에 그리는 장식은 사각형까지 `design_ref: None`으로 둔다. 대상은 원래 도형으로 선택된다. 마우스와 `n/N` 모두 켜기 전후 같은 선택을 돌려주는지, 숨긴 레이어의 셀이 다시 선택되지 않는지 확인한다. (`src/tui/input.rs:372-378`, `src/tui/input.rs:435-449`, `tests/schematic_layout.rs:644-669`)

### S2-C · 레이어와 렌더러

12. **SVG 그룹이 생겨도 Plotter가 배선을 자르고 물리 SVG가 방향을 잃을 수 있다.** `Groups::new`가 보이는 레이어를 z순으로 정렬하고 소문자 이름으로 그룹을 여는 설명은 맞다. 빈 그룹도 출력되므로 문자열 존재만으로는 테스트가 통과한다. Light는 선·글자의 RGB를 절반으로 낮추고 채움 불투명도도 조정한다. Plotter는 단색이다. (S2 36, 50, 129, 186, 213행, `src/export/svg.rs:117-159`, `src/export/svg.rs:434-441`, `src/export/svg.rs:975-995`)

    - **스키매틱 Plotter**에서 5·6의 `is_layout()`은 false다. 보이는 강조 Rect도 전역 마스크에 들어가고 무채움이어도 해칭된다. 강조 박스가 원본과 같으면 가려지는 구간도 같다. 테두리를 넓히거나 원본 레이어를 끄면 강조 박스가 원래 보이던 배선까지 자를 수 있다. 오버레이 선도 마스크 안에서 잘린다. 장식 Rect를 마스크 수집과 해칭에서 제외하고 기존 블록 가림은 유지한다. 선을 핀 경계에 잇고 필요하면 경로선에만 마스크를 면제한다. (`src/export/svg.rs:63-95`, `src/export/svg.rs:178-201`, `src/export/svg.rs:309-331`, `tests/svg_plotter.rs:188-231`)
    - **물리 SVG**는 `isotropic_svg`가 켜져 위 마스크를 거치지 않는다. 대신 모든 테마가 `double_border`를 버리고 모든 Marker를 비아 사각형으로 쓴다. 물리 출력에서 화살표와 이중선을 구분하도록 하거나 C가 직접 짧은 선으로 방향과 안쪽 테두리를 만든다. Plotter에는 색 없이도 읽을 수 있게 상태·슬랙을 라벨에 넣는다. SVG 수정이 필요하면 현재 금지한 파일을 한 트랙에 배정한다. (`src/phys/hier.rs:153-159`, `src/export/svg.rs:46-49`, `src/export/svg.rs:816-865`, `src/export/svg.rs:883-911`, S2 80~85, 139, 181행)

13. **고정 z와 별 문자만으로 모든 표면에서 같은 표시를 얻을 수 없다.** 5·6은 빈 번호다. `is_pnr`는 10 이상 100 미만, `is_physical`은 100 이상, `is_layout`은 10 이상이다. 셋 모두 그대로 둔다. 기본 레이어는 스키매틱 5개, P&R 9개이고 조회 표는 가장 큰 ID에 맞춰 잡힌다. S2 49행이 인용한 테스트는 첫 행과 다섯째 행을 검사한다. 정확히 5개라는 단언은 없다. (S2 32, 45~49행, `src/scene.rs:120-155`, `src/scene.rs:169-289`, `src/scene.rs:522-563`, `tests/tui_integration.rs:257-260`)

    기본 Sky130·SG13G2·Generic의 z 최댓값은 각각 150·130·130이다. 사용자 TOML의 z는 그대로 들어오고 미지 레이어의 z는 10씩 커진다. 기본값 900·950은 유지하되 물리 장면에서는 실제 바탕 레이어의 최댓값을 기준으로 RC → Clock → Timing → DRC 순서를 지킨다. RC의 `max_layer_z + 10`이 이미 붙은 Timing까지 읽으면 순서가 뒤집힌다. (`src/phys/presets/sky130.toml:111`, `src/phys/presets/sg13g2.toml:98`, `src/phys/presets/generic.toml:95`, `src/phys/pdk.rs:106-112`, `src/phys/pdk.rs:152-175`, `src/phys/pdk.rs:194-204`, `docs/PHASE_S3_PLAN.md:93`, `docs/PHASE_S4_PLAN.md:80`)

| 표면 | 실제 동작과 처리 |
|---|---|
| Box | 실제 파일은 `src/render/box_tui.rs`다. 새 레이어가 layout일 때만 선 버퍼를 비우므로 5·6의 교차선이 원 배선과 합쳐져 접속처럼 보일 수 있다. 오버레이 진입 시에도 분리한다. 사선은 L자로 꺾이며 채운 Rect는 내부 문자를 지운다. 무채움으로 원래 텍스트를 살린다. (`src/render/box_tui.rs:181-211`, `src/render/box_tui.rs:335-375`, `src/render/box_tui.rs:404-418`) |
| Braille·HalfBlock | 공통 `draw_scene`에 ID 제한이 없다. 점·픽셀 뒤 텍스트가 올라온다. Braille은 같은 칸의 점을 합치고 마지막 잉크를 쓴다. HalfBlock은 알파를 섞는다. 선택 시 장식의 색도 어두워지므로 별·수치와 Inspector를 함께 확인한다. (`src/render/braille.rs:78-85`, `src/render/braille.rs:110-120`, `src/render/halfblock.rs:35-46`, `src/render/halfblock.rs:105-130`, `src/render/pixel.rs:330-391`, `src/render/box_tui.rs:60-104`) |
| Kitty·Sixel | 래스터는 z순으로 그리며 작은 박스는 이중선을 생략한다. 폰트에 없는 `★`는 `?`가 된다. 해당 글리프 하나를 추가하거나 래스터 전용 `*`로 매핑한다. (`src/render/gfx.rs:124-143`, `src/render/raster.rs:40-65`, `src/render/raster.rs:253-256`, `src/render/raster.rs:331-338`) |

### S2-D · 첫 화면, 키와 갱신

14. **초기 주입과 리로드에서 두 팬을 새 데이터로 그리는 순서를 정한다.** `with_surface`는 `show_module`을 거치지 않고 즉시 첫 장면을 만든다. `layout_with_surface`도 `set_view`까지 마친다. 따라서 `with_sta`가 상태만 저장하면 첫 화면에 표시가 빠진다. 로드·경로 변경 때 S1의 PG 설정과 기본 가시성을 반영한 새 스키매틱에 한 번 붙이고 `put_scene`을 거친다. 물리는 캐시 미스 때 `query_viewport` 결과에 한 번 붙여 `put_scene`으로 교체한다. 이때 동일 카메라도 `scene_gen`이 바뀌어야 Kitty가 이전 프레임을 재사용하지 않는다. 카메라 재설정과 P&R 재시작은 필요 없다. (S2 59~61, 196~201행, `src/tui/app.rs:207-225`, `src/tui/app.rs:239-260`, `src/tui/app.rs:305-324`, `src/tui/app.rs:471-517`, `src/tui/app.rs:708-722`, `src/render/gfx.rs:124-143`)

    `reload` 위치 608은 맞다. 실패·진단 시 기존 화면을 유지하고 성공 시 경로를 이름으로 복원하고 선택·캐시를 지운다. 현행은 `relayout` 후에 새 `CrossProbeMap`을 만든다. 왼쪽은 새 RTL만 참조하거나 맵 재생성을 앞당긴다. 물리는 새 맵과 비운 `last_query`로 재조회한다. 활성 경로·토글은 유지하고 ID가 들어간 해석 결과는 남기지 않는다. 재정렬·경로 삭제·실패는 기존 테스트를 확장할 수 있다. (`src/tui/app.rs:608-682`, `tests/phase2_integration.rs:330-367`, `tests/phase4_integration.rs:839-884`)

    `--watch`는 RTL 뷰에서만 제공한다. Split 재로드는 `App::reload`를 직접 호출하는 시험이다. 파일의 상위 폴더도 감시하므로 같은 폴더의 `.rpt/.sdc/.sdf` 저장이 RTL 재로드를 **유발할 수 있다**. 로더가 다시 읽는 것은 `LoadConfig`다. 리포트 변경을 반영하려면 다시 실행한다. (S2 127행, `src/main.rs:383-415`, `src/tui/mod.rs:103-114`, `src/tui/mod.rs:343-381`)

15. **숫자키는 인덱스로 찾은 레이어의 ID로 분기하고 Inspector 조기 반환을 처리한다.** `1`은 인덱스 0이다. 스키매틱에서 SDC만 로드하면 `6`이 ClockTree이고 Timing부터 둘 다 붙이면 `6`은 TimingPath, `7`은 ClockTree다. 해당 ID일 때 전용 토글을 호출하고 바로 반환한다. 기본 벡터나 Scene까지 다시 반전하면 다음 화면에서 되돌아간다. 물리의 목록·숫자키·불투명도는 `phys.layers`만 쓴다. `phys/hier.rs`에 `is_layout()`·`is_physical()` 검사는 없다. 5·6은 물리 조회가 끝난 Scene에만 붙인다. (S2 66, 197행, `src/tui/input.rs:154-156`, `src/tui/input.rs:265-284`, `src/tui/input.rs:403-416`, `src/tui/view.rs:330-375`, `src/phys/hier.rs:126-159`)

    `src/tui/input.rs:64`의 Ctrl·Alt·Repeat 필터는 Shift를 통과시킨다. `src/tui/input.rs:156`의 P&R `t`가 먼저이고 `{`·`}`·`x`는 비어 있다. RTL 단독도 `v`로 P&R과 Split에 진입한다. 우측 P&R의 `t`는 혼잡도를 바꾸고 좌측은 타이밍을 바꿔야 한다. 경로 순환은 timing을 켜고 `x`는 클럭 표시만 바꾼다. 모달·기존 `[`·`]`·키 반복 규칙은 유지한다. (`src/tui/input.rs:53-107`, `src/tui/input.rs:112-123`, `src/tui/input.rs:154-164`, `src/tui/input.rs:210-224`, `src/tui/app.rs:331-358`)

    `item_lines`는 PhysicalCell·PhysicalNet·단독 Chip에서 일찍 반환한다. 공통 STA 행은 결과를 받은 뒤 캐시 안에서 합친다. Split에서 하위 모듈을 보고 있어도 선택의 `mod_id`가 top일 수 있다. 기존 하단 범례는 스키매틱 125칸, Layout 121칸이라 끝에 덧붙인 키가 80~120열에서 잘린다. 활성 힌트와 상단 슬랙을 앞쪽에 두고 고정 길이 배열 `HELP`의 항목 수도 갱신한다. 새 행은 `m` 다음부터 마지막 검색 행 전에 넣는다. (S2 199~201행, `src/tui/inspector.rs:44-81`, `src/tui/view.rs:19-22`, `src/tui/view.rs:112-135`, `src/tui/view.rs:245-300`, `src/tui/view.rs:418-434`, `src/tui/modals.rs:19-52`, `tests/phase2_integration.rs:134-135`, `tests/tui_integration.rs:682-684`)

### Wave S2.2 · CLI와 출력 보호

16. **`--mode pnr`의 SVG 분기와 세 플래그의 단독 효과를 확정한다.** 물리 입력의 `--mode pnr`은 이미 거부된다. RTL + `--mode pnr`은 별도의 `frame_to_scene`을 호출하므로 계획한 스키매틱·물리 함수 어느 쪽도 거치지 않는다. S3의 `--spef`와 같이 SVG·DEF 모두에서 세 STA 옵션을 `reject`로 검사한다. `.DEF`까지 포함하고 DEF 전용 설명을 우선한다. DEF와 SVG를 여는 곳은 각각 339행과 361행이다. 옵션 검사와 유효 입력의 파싱·장면 생성을 모두 먼저 끝낸다. (S2 36, 69~72, 115, 209~213행, `src/main.rs:289-362`, `src/main.rs:525-535`, `tests/cli_validation.rs:422-451`, `docs/PHASE_S3_PLAN.md:117`)

    `StaArgs`의 세 필드는 각각 단일 값 `Option<PathBuf>`로 두고 `ViewArgs`·`LayoutArgs`·`Command::Export`에만 한 번씩 펼친다. 루트 옵션과 서브커맨드는 충돌하므로 `sililand --timing a.rpt top.v`와 `sililand schematic --timing a.rpt top.v`를 각각 검사한다. `--rtl`·`--lef`는 가변 인자다. `layout file.def --rtl top.v --lib cells.lib --timing a.rpt`처럼 파일을 먼저 둔다. `open`의 단일 물리 파일과 `open_layout`의 RTL 유무 양쪽으로 자료를 넘긴다. `RtlArgs::given`에 STA 플래그를 넣으면 단독 레이아웃이 거부된다. (`src/main.rs:22-103`, `src/main.rs:139-199`, `src/main.rs:246-261`, `src/main.rs:372-428`, `tests/cli_validation.rs:94-135`)

| 입력 | TUI 및 SVG에서 확인할 결과 |
|---|---|
| `--timing`만 | 첫 경로부터 시작한다. `layer-timingpath` 안에 실제 지연·상태·연결을 확인한다. S2 36행의 두 그룹 동시 단언은 두 입력을 준 경우로 옮긴다. |
| `--sdc`만 | 클럭·I/O 지연이 있으면 `layer-clocktree`를 켠다. 예외만 있으면 대상 제약을 Inspector에 표시한다. 가짜 경로나 슬랙은 만들지 않는다. |
| `--sdf` | 현재 146행의 함수 네 개 중 SDF를 소비한다고 명시한 함수가 없다. 단독 TUI에서는 선택한 셀·넷의 아크 지연을 표시한다. SVG에서는 `layer-timingpath`의 지연 라벨 생성부에 SDF를 넘겨 매칭된 셀·배선에 출처와 ns 값을 붙이도록 권한다. 리포트가 있으면 해당 단계에 병기하고 slack은 보존한다. |
| `--timing` + `--sdc` + `--sdf` | 두 그룹의 개수·비어 있지 않은 도형·라벨 값을 확인한다. 같은 단계가 스키매틱 리프와 물리 소유자에 대응해야 한다. TUI `e`는 활성 경로·토글, CLI는 기본값을 따른다. |
| `--layers`, `e` | `--layers`는 PDK 레이어만 고른다. CLI는 필터를 거친 전체 장면에, TUI의 물리 `e`는 현재 보이는 레이어로 만든 전체 장면에 다시 그린다. 화면의 잘린 뷰포트를 저장하지 않는다. (`src/phys/hier.rs:58-83`, `src/tui/app.rs:813-829`, `src/main.rs:316-320`) |

## 가드·과설계 감사

검수 문서는 예상 약 160줄, 작성 160줄이다. 추가한 제품 가드·코드·테스트는 각각 0건·0줄·0줄이다. 아래는 S2 109~129행의 명시적 가드와 Brief에 흩어진 상태·폴백·표·플래그를 함께 평가한 결과다.

| 검사·상태·선택 | 통상 도달 조건 | 처리와 사용자에게 보이는 결과 |
|---|---|---|
| `--timing`과 경로 0건 | 다른 파일, 잘린 표 또는 지원하지 않는 출력 형식 | 유지. 경로와 지원하는 두 표의 명령을 한 번 알린다. 누락된 slack을 MET로 채우지 않는다. |
| `--sdc`와 `ignored_commands` | 정적·동적 제약이 섞이거나 지원 명령이 전혀 없음 | 유효한 제약은 표시하고 생략 수를 한 번 보여준다. 공백·주석은 명령에서 빼고, 실제 명령이 전부 미지원이면 파일명과 원인을 표시한다. 빈 파일은 토글을 만들지 않는다. |
| `--sdf`와 루트·단위 | 형식이 다른 파일, 괄호가 닫히지 않은 DELAYFILE, 잘못된 배율 | 유지. 읽는 곳에서 파일과 원인을 알린다. 유효한 생략값과 없는 아크를 0 ns로 바꾸지 않는다. |
| 출력 보호·명령 범위 | `-o *.def`, `--mode pnr`, `pnr`·`flow` | 앞의 두 조합은 16번처럼 한 번 거부해 기존 파일을 보존한다. 뒤의 두 명령에는 STA 플래그를 등록하지 않는다. 추가 확인·재시도 상태는 불필요하다. |
| 이름·핀·비트·소유자 폴백과 `ResolvedPoint` | 계층형 RTL, 평탄화된 게이트, 다른 깊이의 DEF | 정확한 매칭을 우선한다. 상위 박스에 투영했을 때도 원 핀과 미매칭 단계는 표에 남긴다. 비슷한 이름으로 임의 선택하지 않는다. |
| `OverlaySummary`·단계 표·병목 | 리포트와 다른 설계를 열거나 여러 단계가 같은 박스에 모임 | 단계는 원래 순서를 유지하고 강조만 병합한다. 대응이 없을 때는 매칭 수와 대상 이름을 보여준다. 같은 내용을 별도 상태표로 복제하지 않는다. |
| `StaBundle`·`is_empty`·기본 레이어 | 옵션 없이 열거나 SDF만 읽음 | 미로드 화면과 기존 SVG를 보존한다. 로드 여부와 그릴 경로·클럭의 유무를 구분한다. |
| `active_path`·`show_timing`·`show_clocks` | `t`, `{`·`}`, `x`, 숫자키 | 자료가 있을 때만 순환·토글한다. 숫자키는 같은 상태를 사용한다. P&R의 `t`는 혼잡도다. 전용 CLI 표시 플래그는 추가하지 않는다. |
| 세대와 캐시·리로드 | 선택과 카메라를 그대로 두고 경로를 바꾸거나 RTL을 저장 | 세대 한 개로 두 캐시를 갱신한다. 새 장면은 기존 세대 발급 경로로 교체한다. 같은 토글에서 세대 증가와 수동 캐시 삭제를 중복하지 않는다. |
| 레이어·`is_overlay`·시작 옵션 | Box 선 분리, Plotter 가림, 여러 자료 동시 로드 | 실제 분기에서만 `is_overlay`를 사용한다. 조건부 레이어와 2번의 옵션 전달만 두고 레이어 등록기, 범용 플러그인, 조합별 실행 함수는 생략한다. |

### 규모와 병렬 소유권

S2 20~29행의 핵심 추정치는 **1,200줄**이고 트랙별 중단선의 합은 3,600줄이다. 각 트랙의 한도는 독립적이다. 3배를 목표 작업량으로 삼지 않는다. 현재 외부 런타임 의존성을 늘릴 이유는 없다. (`Cargo.toml:23-41`)

| 트랙 | 핵심 / 중단선 | 인계할 내용 |
|---|---:|---|
| S2.0 | 140 / 420 | 6~10번에 필요한 원본 이름·선택적 수치·아크·RTL 문맥과 반환값만 먼저 고정한다. S2 145행의 SDF 조회 구현과 171행 B의 구현 책임을 나눠 같은 함수를 두 번 만들지 않는다. |
| A·B | 300 / 900, 200 / 600 | 두 표의 판독부가 하나의 경로 모델을 채운다. 정적 SDC 토큰 처리, SDF 괄호 탐색까지만 맡긴다. 시뮬레이터나 범용 문법 프레임워크를 넣지 않는다. |
| C·D | 260 / 780, 240 / 720 | S2 80~85행의 병렬 파일 집합은 서로 다르다. 다만 SVG·Box·래스터 수정 담당이 없다. 렌더 변경은 C에 명시하고 139·181행의 금지 범위를 맞춘다. 공유할 DEF 이름 처리 변경은 분기 전 S2.0이 맡는다. |
| S2.2 | 60 / 180 | 출력 검증과 기존 진입점 연결에 집중한다. 실제 fixture를 읽는 통합 검증은 병합 후 실행한다. |

**병렬 검증**에서 D는 A·B 파서나 C의 실제 도형이 없어도 동작해야 한다. S2.0 스텁은 레이어만 추가한다. D는 공개 타입을 직접 만들어 가시성·선택 고정 상태의 Inspector·키 입력을 시험하고, 실제 경로선 교체와 첫 화면·Split·`e`·CLI SVG의 내용 검증은 S2.2에서 한다. 비공개 `last_query`를 테스트용으로 공개할 필요가 없다. 최종 E2E에서는 스텁이 만든 빈 레이어만으로 통과할 수 없도록 실제 지연값과 대상 도형을 함께 확인한다. (S2 91~104, 146, 181, 201, 213행, `src/tui/app.rs:106-108`)

## 크로스-페이즈 정합성

| 단계 | 이어받을 계약과 확인할 결과 |
|---|---|
| S1 → S2 | `--lib`·`--show-pg` 전달과 `P` 재구성 경로를 보존한다. PG 핀을 켰다 끈 뒤에도 같은 STA 경로와 배선이 새 위치에 한 벌씩 남아야 한다. (`docs/PHASE_S1_PLAN.md:64-76`, `docs/PHASE_S1_PLAN.md:207-210`) |
| S2 → S3 | 5·6 뒤의 7은 RC다. 숫자키로 RC도 토글할 때는 `w`와 같은 상태에 위임한다. S3가 RC를 끌 때 레이어를 제거하는 점까지 고려해 인덱스를 고정하지 않는다. SPEF의 추정 ps와 SDF의 ns를 구분한다. `alu_result[0]`과 이스케이프된 같은 비트의 선택을 함께 검증한다. (`docs/PHASE_S3_PLAN.md:31-34`, `docs/PHASE_S3_PLAN.md:62-67`, `docs/PHASE_S3_PLAN.md:89-93`, `docs/PHASE_S3_PLAN.md:156-161`) |
| S2·S3 → S4 | 8은 DRC다. S4의 `InspectorKey` 예시에는 S2 세대가 빠져 있다. 공통 오버레이 세대를 그대로 두고 RC·DRC 변경도 같은 갱신 경로를 사용한다. 물리의 `overview_gen`은 유지한다. 한 번의 `layout --rtl` 실행에서 `}` → `w` → `)` 후에도 선택·경로·배지·출력이 함께 남는지 검사한다. (`docs/PHASE_S4_PLAN.md:50`, `docs/PHASE_S4_PLAN.md:141-153`, `docs/PHASE_S4_PLAN.md:160-167`, `docs/PHASE_S4_PLAN.md:316`) |

### 제외한 범위와 결과

- **Tcl 실행·STA 재계산·조건 평가**를 생략한다. 사용자는 입력에 명시된 정적 제약, 보고된 slack과 구분된 지연 아크를 본다.
- **SDF TIMINGCHECK·증분 적용과 SPEF 추출**은 S2에서 생략한다. S3의 RC 추정치는 별도 자료로 표시한다.
- **보조 파일 실시간 재파싱**을 추가하지 않는다. 리포트·제약·지연 파일을 갱신하면 다시 열어야 한다.
- **GDS에서 회로 연결을 복원하는 기능**은 생략한다. 현행 GDS 로더는 합성한 참조 이름과 빈 넷 목록을 반환한다. 동일 이름이 연결되는 DEF+LEF를 물리 E2E 기준으로 쓴다. (`src/phys/gds.rs:188-219`)
- **미병합 코드 실행과 상용 도구별 호환 판정**은 이번 검수에서 제외했다. OpenSTA 회귀 출력, Synopsys 공개 예제와 IEEE 문법을 대조했다. S1의 실제 리프, S2 파서·TUI·SVG 동작 및 ICC2 고유 출력은 해당 입력과 구현이 들어올 때 검증한다.
