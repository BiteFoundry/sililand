**판정은 수정 후 착수 권고입니다. 필수 수정 13건(FD01–FD13), 보완 권고 7건(RD01–RD07)입니다.**

# Phase D Learning Studio 3.0 계획 독립 검수

먼저 **Lab 7의 파형이 어떤 이름으로 저장되고 다시 읽히는지** 확정해야 한다. 실제 ALU의 신호 7개는 그대로 쓰면 마지막 첨자가 별도 필드로 이동한다. 이 문제를 어느 브랜치에서 고치는지에 따라 독립 테스트의 배치도 달라진다. 기존 3개 브랜치와 병합 순서는 유지할 수 있다.

| 범위 | 필수 수정 | 보완 권고 | 먼저 확인할 결과 |
|---|---|---|---|
| 병렬 작업과 통합 | FD01 | — | Wave 1 소유 경로 12 + 8 + 13개, 교집합 0건 |
| D1 파서·카탈로그·레슨 | FD02–04 | RD01–02 | 9번에서 먼저 실패하는 연산, 10번에서 실제로 표시하는 프레임 |
| D2-core VCD | FD05–06 | RD03 | 시뮬레이션 신호명, 선언·값 폭과 시간축 |
| D2-core 단면 SVG | FD07–08 | RD04 | 생성자 접근, 고유 그룹 ID, 구간별 도체 겹침 |
| D2-wire CLI·TUI | FD09–12 | — | 검증 순서, 기존 파형 보호, 검색 순위, Help 테스트 5파일 추가 |
| D3 자산·README | FD13 | RD05–07 | 필수 출력 인자, SVG 줄 끝, 렌더링 조건과 문서 |

## 검수 기준과 확인 범위

- `main 7e91d03`의 작업 트리에 있는 [D v1.0](PHASE_D_LEARNING_V3_PLAN.md)와 [C+ v1.0](PHASE_C_PLUS_IO_PLAN.md)을 검수했다. 두 파일은 미추적 상태이며 `git hash-object`의 Git blob 앞 8자는 각각 **`b724df43`**, **`d3f3c1a5`**다. D와 C+ 뒤 숫자는 각 문서의 1부터 시작하는 행이다. 팔레트·Help 인덱스는 0부터 센다.
- `Cargo.toml:1-41,51-52`, `Cargo.lock:2342-2343,2713-2725`에서 0.6.0, Edition 2024, unsafe 금지, 기존 의존성을 확인했다. `src/` 89개와 `tests/` 70개의 Rust 파일을 검색하고 해당 구현·단언, Verilog·Synopsys·LEF fixture, 기존 SVG 4개, README와 로컬 tiny-skia 소스를 대조했다. 행 분할·명령 순위·소유 경로·넷 단자·절단선·카메라는 메모리에서 계산했다.
- 공동 작업 트리에서 Cargo와 파일 출력 명령을 실행하지 않았다. 기존 `target/release/sililand.exe --version`은 **0.5.0**이다. D:29의 테스트 집계, D:40의 81 items와 배선 성공 수, 신규 이미지 크기·실행 시간은 구현 후 해당 커밋에서 재는 값이다. 이번 산출물은 검수 문서 1개이며 제품 코드와 테스트 변경은 각각 0줄이다.

## 병렬 작업과 독립 게이트

### FD01 · 파일 경계는 맞지만 C+의 내부 타입과 import를 정리해야 독립 게이트가 성립한다

**근거** D:11-20,49-59, C+:44-69,75-103,118-125,130-149. `src/io.rs:5-23,54-81`, `src/main.rs:2-3,652-656,674-677`, `tests/gzip_io.rs:79-94,437-439`.

**반례·재현** C+:95–96대로 비공개 `CountingFile`을 `pub(crate) enum TrackedFile`의 공개 변형 필드에 노출하면 `private_interfaces`가 `-D warnings`에서 걸린다. 두 출력부를 교체하면 `File`과 `BufWriter`의 마지막 사용도 사라진다. 기존 `export_svg` 테스트 헬퍼는 실행 직후 `fs::read_to_string(out)`을 호출하므로 gzip 매직 바이트 검사까지 갈 수 없다.

**수정** 내부 enum을 유지한다면 `CountingFile`도 `pub(crate)`로 맞추고 필드는 비공개로 둔다. `main.rs`에는 `std::io::Write`를 남긴다. 압축본은 기존 `sililand` 헬퍼로 실행해 종료 상태와 `fs::read` 결과를 확인하고, 해제한 바이트를 평문과 비교한다. TLS 복원 검사는 비공개 슬롯을 볼 수 있는 `io.rs` 단위 테스트에서 한다.

| 순서 | 대조 결과와 책임 |
|---|---|
| Wave 1 C4+C5+C6 | D:53과 C+:139–148의 12개 경로가 같다. C6의 `Cargo.toml` exclude 1줄도 이 브랜치다. `src/verilog/fast.rs`는 파일 입력만, `src/vcd/parser.rs`는 읽기 래퍼만 변경한다. |
| Wave 1 D2-core | D:54의 8개 중 신규 4개는 두 라이터와 두 테스트다. `src/lib.rs:1-17`에 부모 모듈은 이미 있다. `src/vcd/mod.rs:4-6,20`에서 writer 등록·함수 재노출, `src/export/mod.rs:1`에서 단면 모듈 등록까지 이 브랜치다. FD05의 전체 시뮬레이터 비교는 통합 위치를 명시한다. |
| Wave 1 D1 | D:55의 13개 경로다. `src/verilog.rs`와 `src/verilog/fast.rs`, `src/tui/modals.rs`와 `src/tui/loading.rs`는 별도 파일이다. `parse_str` 테스트 연결은 RD01, 로더·피커는 FD02에서 처리한다. CLI help의 새 문자열 검사는 `main.rs`가 바뀌는 Wave 2에 둔다. |
| 병합 → Wave 2 | C+ → D2-core → D1 순서다. 세 쌍의 경로 교집합은 각각 공집합이다. 병합 뒤 `main.rs`의 세 번째 출력과 Lab 설명, `input.rs`의 미션과 저장 분기, `modals.rs`의 피커와 Help를 함께 본다. D:57에 FD05의 시뮬레이터·테스트와 FD12의 5파일을 추가한다. |
| 통합 확인 | C+:19-22,124-126의 gzip·진행률·두 ignored 실측, D:19-23의 각 브랜치 검사와 통합 벤치 컴파일·release·자산 생성·일반 테스트·패키징 순서를 구분한다. 새 자산을 반영한 뒤 패키지에 `docs/assets/`가 있고 `docs/SPEC*.md`가 빠지는지 확인한다. 0.7.0 버전 변경은 D:11의 잠금 파일 불변 조건과 분리한다. |

## D1 · Lab 9와 Lab 10

### FD02 · 9번을 오류로 보는 CLI 테스트와 디스크 로더, 피커의 남은 5번 인덱스

**근거** D:78-99,110-123. `src/lab.rs:52-59,65-109,190-192,315-355,442-465`, `src/tui/input.rs:116-135`, `src/tui/modals.rs:218-260`, `tests/tui_lab.rs:73-152,168-170,217-264,268-329,352-367,399-435,569-588`.

**반례·재현** `tests/tui_lab.rs:232`에서 `lab 9`가 성공 경로로 들어가면 unknown 오류 단언이 깨진다. `Lab::lesson`은 자체 `lesson(id)`를 쓴다. 400행의 전체 순회가 9에 도달하면 146행에서 panic한다. 570행의 범위만 확장해도 576행은 9를 HalfBlock으로 분류한다. 피커 끝 인덱스 9에서 Up과 k를 누르면 7이다. 285행만 고치면 291행은 여전히 레슨 6 요약을 찾고 317행은 `Some(5)`를 요구한다.

**수정** 다음 위치를 한 묶음으로 갱신한다. 기존 8번 레슨의 ID와 슬러그는 그대로 둔다.

| 파일과 행 | 갱신 내용 |
|---|---|
| `tests/tui_lab.rs:74-146,232-239,570-582` | 9에 4파일 디렉터리, 10에 GATE+LIB를 읽는 Schematic과 기본 옵션을 추가한다. 잘못된 번호는 `11`과 `0`, Box는 1–3·7·9, HalfBlock은 4–6·8·10이다. 명시적 Braille 검사를 유지한다. |
| `tests/tui_lab.rs:275-317,356-366,406-412` | Down 횟수는 카탈로그 길이, 285·291·317은 전부 인덱스 7로 맞춘다. `[8] xsec`을 유지하고 `[9] rv32i`와 `[10] pnr`를 확인한다. 303행의 무반응 키는 `x`로 바꾼다. 배지와 카드 분모를 10으로 바꾼다. |
| `tests/tui_lab.rs:362-366`, `tests/l3_lab_e2e.rs:55-61`, `tests/a3_palette_lab.rs:37-42` | `b'0' + 10`은 `:`이다. 세 진입점에서 10만 `'0'`으로 보낸다. 피커 안에서만 0이 10이고 CLI에서는 `lab 10` 또는 `lab pnr`다. |
| `src/tui/app/tests.rs:1328-1330`, `tests/lab_loader.rs:237-300` | 실패 검사용 9를 11로 교체한다. 숫자·대소문자 슬러그, 오류의 10개 슬러그와 `1-10`·`1..=10`, Run 예시를 갱신한다. `find_lesson`과 목록·오류의 길이 계산은 이미 동적이다. |
| `tests/l3_lab_e2e.rs:75,81-83,113-115,146-153,186-189,218-221,255-257,306-324,333-338`, `tests/a3_palette_lab.rs:260,513,542-546` | `all_eight_…` 함수명도 맞춘다. 상단과 Inspector, 진행 중 `[2/4]`, 완료 카드, 팔레트 배지를 모두 바꾼다. `src/tui/view.rs:483`, `inspector.rs:1083-1089`, `palette.rs:253`은 길이를 이미 읽는다. |

`74×17` 피커의 내부는 `72×15`다. 목록 10행, 간격 1행, 설명 3행의 요청 합은 14행이다. 실제 설명은 요약·Try 두 줄이고 새 Try는 각각 33·23열이다. `1-9, 0` 안내가 들어간다. `tests/l3_lab_e2e.rs:465-497`의 외부 디렉터리 검사는 목록과 각 슬러그의 로딩 뒤 Kitty 검사까지만 간다. D:21의 외부 디렉터리 렌더·미션까지 판정하려면 빌드한 headless 통합 테스트 실행 파일을 fixture 없는 cwd에서도 실행한다. 프로세스 전체의 cwd를 병렬 테스트 안에서 바꾸지 않는다.

### FD03 · Lab 9의 S는 behavioral 진단보다 덧셈을 먼저 만난다

**근거** D:97,122. `fixtures/verilog/04_rv32i_mini/rv32i_top.v:35,44,58,70,95,107,113`, `if_stage.v:7,25-28`, `id_stage.v:15,52`. `src/tui/sandbox.rs:51-74`, `src/sim/circuit.rs:180-181,282-295,320-325,338-341,387-389,412`, `src/sim/expr.rs:1-4,61-65,185-187`.

**반례·재현** `S`는 드릴다운한 모듈에서도 `self.top`부터 회로를 만든다. `rv32i_top → u_core → u_if` 순서로 들어가 `if_stage`의 assign을 자식보다 먼저 읽는다. `pc_plus4 = pc + 32'd4`에서 `+`가 지원되지 않아 `u_pc_reg`의 behavioral 검사까지 가지 않는다. `u_imem`과 `u_dmem`은 그 뒤에 온다. 이 둘을 실패 원인으로 단언해도 맞지 않는다.

**수정** TUI에서는 `Sandbox: not simulatable:`, 지원하지 않는 `+`와 파형 미생성을 확인한다. `lesson_sim_metadata(9).behavioral_modules`의 `pc_reg`·`rv_regfile`은 별도 단언한다. behavioral 진단 자체는 해당 모듈 ID로 `SimSession::build`를 호출해 검사할 수 있다. 시뮬레이터 연산이나 순서를 바꿀 이유가 없다.

### FD04 · 재생 중인 Lab 10에서 wait_pnr는 마지막 프레임을 표시하지 않는다

**근거** D:103,109,122-123. `src/pnr/mod.rs:200-205`, `src/tui/pnr_session.rs:26-47,53-84,116-152,179-220,222-262,276-292`, `src/tui/input.rs:261-266,402-431`, `src/tui/view.rs:800-847`.

**반례·재현** `open_pnr(42, true)`는 `playing=true`, `follow=false`, `cursor=0`으로 시작한다. `wait_pnr()`는 남은 프레임을 받지만 `follow`일 때만 커서를 옮긴다. 따라서 직후 HUD는 초기 배치의 `-/28`을 표시한다. 이때 `.`은 실제로 한 프레임 전진한다. 정상 스텝을 이미 마친 뒤 마지막 `.`을 눌러도 OR로 설정된 비트는 잘못된 재체크를 검출하지 못한다.

**수정** `wait_pnr()` 후 `app.pnr().unwrap().frames.last().unwrap().routing.as_ref().unwrap()`에서 `routed_nets`와 `total_nets`를 확인한다. HUD에서 `28/28`을 읽을 때는 `while app.needs_tick() { app.tick(); }`으로 끝까지 간 뒤 다시 그린다. 그때 `.`으로 마스크 0 유지 → Space로 처음부터 재생 `0001` → `.`으로 실제 전진 `0011` → t로 `0111` → v로 Split `1111`을 검증한다. 독립적으로 첫 프레임 Space의 일시정지도 확인한다.

`fixtures/synopsys/alu_syn.vg:16-35,38-84`의 셀 인스턴스 27개와 assign 1개가 28셀이다. `src/pnr/netlist.rs:19-31,48-59,75-102`대로 IO를 더하고 PG 핀·상수·빈 연결을 제외하면 연결된 이름 29개 중 VDD만 단자 1개다. 배선 대상은 28개다. 라우터가 28개 모두 성공했는지는 최종 프레임이 판정한다.

## D2-core · 파형과 단면

### FD05 · 내장 ALU의 이스케이프 신호 7개가 완전 동등성 검사를 깨뜨린다

**근거** D:134-149,193. `fixtures/synopsys/alu_syn.vg:29-31`, `src/verilog/fast.rs:497-503`, `src/verilog.rs:387-409`, `src/sim/circuit.rs:303-310`, `src/sim/mod.rs:143-179`, `src/vcd/parser.rs:73-84`, `tests/a3_palette_lab.rs:166-176`, `tests/vcd_parser.rs:149-171`.

**반례·재현** Verilog 파싱 중 선행 `\`가 제거된다. 시뮬레이터의 `(name, bit_range)`는 `("u_rf/regs[0][0]", None)`이다. D:140대로 출력하면 재파싱 결과는 `("u_rf/regs[0]", Some("[0]"))`다. writer에서만 `\`를 붙이면 파서는 그 문자까지 이름에 남긴다. 두 레지스터와 `u_alu/{sum,and,xor,nor,or}[0]` 전부에 해당한다. `src/vcd/link.rs:155-161`의 조회는 양쪽을 맞출 수 있지만 `VcdData`의 파생 `Eq`는 필드를 직접 비교한다.

**수정** D:148의 완전 일치를 유지하려면 시뮬레이터가 VCD용으로 신호를 넘길 때 이름 표기를 확정한다. `by_path`를 원래 이름으로 만든 뒤, 독립된 범위가 없는 첨자형 리터럴 이름에는 VCD의 선행 `\`를 보존한다. 실제 버스의 `[31:0]`은 별도 `bit_range`로 유지한다. `tests/a3_palette_lab.rs:167-176`은 VCD 표기와 두 레지스터 값을 함께 검사하고 `tests/sim_sandbox.rs:329`의 기존 경로 조회도 유지한다. 일반 `parse_vcd`가 `bar[2]`와 `\foo[3:0]`을 구별하는 규칙은 바꾸지 않는다.

이 선택은 D:54의 범위를 넘는다. D2-core에서는 `alu_sim.vcd`의 전체 동등성과 기존 ALU 시뮬레이션의 신호별 값·링크를 먼저 검사한다. `src/sim/mod.rs`, `tests/a3_palette_lab.rs`의 이름 검사, `tests/vcd_writer.rs`의 seeded 완전 일치와 TUI 재파싱 검사를 Wave 2에 함께 넣으면 D1과 편집이 겹치지 않는다. 이미 파싱한 VCD의 scope·name은 토큰 원문을 써야 한다. `parser.rs:214-218,238-259`는 공백으로 토큰을 나누고 range의 토큰을 붙인다. 공백이 든 임의 문자열은 이 문법으로 원형 복원할 수 없다.

### FD06 · 선언을 생략하면 별칭이 재번호화되고 값 폭을 선언 폭으로 강제하면 데이터가 달라진다

**근거** D:135-146,229. `src/vcd/mod.rs:100-107,189-195,346-360,364-405`, `src/vcd/parser.rs:42-54,67-101,128-150`.

**반례·재현** 아래는 모두 현재 파서에 넣어 볼 수 있는 경계다. `$var` 예시는 뒤에 `$enddefinitions $end`를 붙인다.

| 입력 | 현재 파서와 계획의 차이 |
|---|---|
| `$var wire 0 ! empty $end` 뒤 `$var wire 1 " q $end` | 0폭 선언도 series 0을 받는다. 생략하면 q의 ID가 1에서 0으로 바뀐다. 같은 코드의 0폭 별칭만 지워도 signals가 줄어든다. |
| `$var wire 128 ! bus $end` 뒤 본문 `#3 1!` | scalar 경로는 폭 1의 Bits64를 만든다. series 폭으로 127번째 비트를 시프트하면 debug에서 실패한다. 폭 4였어도 재파싱하면 폭 4 벡터로 바뀐다. |
| `$timescale 10 $end` | 숫자 10과 빈 단위가 저장된다. 헤더를 생략하면 기본값 1과 빈 단위로 바뀐다. `$timescale 0ns $end`는 파서가 이미 거부한다. |

**수정** 이 파서와의 무손실 범위에서는 선언 순서와 선언별 폭을 보존한다. 본문은 series당 한 번만 내고 값 자체가 scalar면 scalar로, 나머지는 그 값의 실제 폭으로 쓴다. 폭 0의 빈 벡터를 보존할 때는 `b0 <code>`가 `from_bits(_, 0)`을 거쳐 빈 값으로 돌아온다. 시간 배율은 기본 쌍 `(1, "")`만 생략한다. `max(1)`로 내부 데이터를 바꾸는 분기는 제거한다. 이 경계는 자체 파서의 수용 범위로 적고 표준 VCD 호환 주장과 구분한다.

### FD07 · SVG 헬퍼 4개의 튜플 생성자도 형제 모듈에서 보여야 한다

**근거** D:42,54,152-162. `src/export/svg.rs:8-16,39-48,108-112,436-441,962-966,991-997,1050-1079`, `src/phys/mod.rs:26-28`.

**반례·재현** `pub(super) struct Num1(f64)`에서 필드는 여전히 private이다. 형제 모듈의 `Num1(x)` 호출은 E0423으로 막힌다. `Hex`, `TextPaint`, `Escaped`도 같다. `TextPaint(ink(...), theme)`는 첫 인자가 Rgba라서 맞지 않는다.

**수정** 두 함수와 네 타입, **네 타입의 모든 튜플 필드**를 `pub(super)`로 맞춘다. 예를 들어 `pub(super) struct TextPaint(pub(super) Hex, pub(super) SvgTheme)`로 두고 `TextPaint(Hex(ink(layer.color, theme)), theme)`로 쓴다. `SvgTheme`은 이미 공개돼 있다. µm 두 자리 제목과 축은 `{:.2}`로 충분하다. `Num3`·`Pt`·hatch 헬퍼 승격이 필요 없다. 반대로 `vcd::writer`는 `vcd`의 자식이므로 부모의 비공개 `LogicVal::bit_char`를 직접 부를 수 있다.

### FD08 · 단면의 짧은 층명은 SVG 그룹의 고유 ID가 될 수 없다

**근거** D:161-166,171. `src/phys/pdk.rs:193-201,244-251`, `src/phys/cross_section.rs:77-96,130-148`, `src/export/svg.rs:1063-1079`.

**반례·재현** 미매핑 GDS의 같은 층에 datatype이 두 개면 `L99/0`과 `L99/1`이 만들어진다. `classify_stack`은 `/` 앞부분만 쓰므로 둘 다 `short="L99"`다. 두 그룹이 `id="layer-l99"`를 공유한다. 5자 절단이나 `met1`·`metal1` 축약도 같은 문제가 있다. `name`만 특수문자로 바꾸고 `short`를 그대로 두면 D:171의 escape 시험은 출력 경로를 건드리지 않는다.

**수정** ID에는 고유한 `layer.id.0`을 사용하고, 짧은 이름은 축에 쓴다. 예를 들어 `layer-phys-<번호>`는 `layer-drc`와도 겹치지 않는다. 표시 라벨과 제목을 `Escaped`로 감싸고, 실제 사용하는 `short`의 `<>&"'` 다섯 문자와 동일 short인 두 층을 확인한다. 전역 중복 검사 테이블은 필요 없다.

## D2-wire · CLI와 TUI

### FD09 · 단면 분기가 기존 사전 검사와 테마 변환을 함께 지나도록 위치를 지정한다

**근거** D:175-181,193,225-227, C+:58-66. `src/main.rs:105-142,312-318,356-361,468-479,484-573,669-684,1073-1117,1122-1140`, `src/phys/hier.rs:143-173`.

**반례·재현** `if let Some(file) = layout`에서 D:181의 실행을 먼저 반환하면 앞쪽 검사 중 어디를 통과했는지에 따라 `--mode pnr`나 `-o old.def.gz`가 단면 출력에 잘못 쓰일 수 있다. 565행 앞에서는 `theme`이 아직 `ThemeArg`여서 `SvgTheme` 인자에 직접 전달할 수 없다. `out.finish()` 뒤 본래 출력부로 계속 내려가면 두 번째 생성이 방금 쓴 파일을 비운다.

**수정** 기존 500–564행의 검사를 보존하고 layout 분기 안에서만 새 조합을 추가한다. 테마 변환을 한 번 앞당긴다. 검사 완료 뒤 일반 Scene 생성 전에 단면을 만들어 C4의 `create_maybe_gz` → `write_cross_section_svg(..., &mut out)` → `out.finish()?` → 성공 메시지 → `return Ok(())`로 끝낸다.

| 입력·옵션 | 판정과 확인 위치 |
|---|---|
| `--cross-section -1,0,2,-3`, `--cross-section=-1,0,2,-3` | `allow_hyphen_values=true`로 하나의 문자열을 받는다. `sililand::scene::Point`로 바꿔 유한한 좌표 4개, 길이 `>=1e-9`를 검사한다. 개수 오류, NaN, ±Inf, 같은 점은 로딩 전에 실패한다. 값이 빠져 다음 옵션을 값으로 읽어도 4좌표 검사에서 끝난다. |
| Verilog·Yosys JSON·여러 경로 | `layout_file`은 단일 물리 파일만 인정한다. 536행의 `--layers/--lef/--layer-map/--drc` 목록에 `--cross-section`을 추가한다. |
| 물리 입력 + `--mode pnr`, `--show-pg`, `--vcd`, `--vcd-time`, `-o *.def[.gz]` | 기존 501–503,525–534행이 거부한다. 시간만 주면 requires 오류가 우선이다. `--mode schematic`은 기본값과 구분되지 않으며 기존 물리 입력처럼 허용한다. 명시적 지정까지 구별하는 새 상태는 필요 없다. |
| `-o *.oas`·`*.OASIS.GZ`, 입력과 같은 경로 | 504–521행의 `effective_extension`과 입력 경로·canonical 비교를 유지한다. 기존 오류와 출력물 미변경을 함께 검사한다. |
| 단면 + `--timing`·`--sdc`·`--sdf`·`--saif`·`--power`·`--spef` | `sta.given().into_iter().chain(activity.given()).chain([("--spef", spef.is_some())])`로 6종을 검사한다. `--sta`·`--activity`는 옵션명이 아니어서 clap에서 먼저 실패한다. 일반 물리 SVG의 분석 지원은 유지한다. |
| `--layers`, `--drc`, `--theme dark/light/plotter`, `out.xsec.svg.gz` | 허용한다. 레이어 미지정은 원본, 지정 시에만 `let mut phys`의 `layers`를 교체한다. 미지의 층·DRC 읽기 오류는 입력을 읽은 뒤, 출력 생성 전에 난다. gzip 해제본을 같은 조건의 평문 단면과 비교한다. |

`pub fn filter_layers(&self, names: &[String]) -> Result<Vec<Layer>>`는 `PhysicalLayout`의 메서드여야 바이너리에서도 호출된다. 기존 `export_scene(None)`은 가시성을 복제하고 `Some(&[])`은 모두 숨긴다. `--layers`가 없을 때 빈 목록으로 호출하면 층이 사라진다. 이름 대소문자 무시와 오류의 available 목록, 숨겨진 층의 ID·순서는 유지한다.

### FD10 · TUI 저장이 입력 파형을 덮어쓸 수 있고 layout-only에서 rtl()이 panic한다

**근거** D:104,183-185,193,228,235. `src/tui/app/mod.rs:141-150,190-201,559-579,602-605,794-819`, `src/tui/app/navigation.rs:552-564`, `src/tui/sandbox.rs:51-104,181-225`, `src/tui/waveform.rs:32-33,400-435`, `src/tui/palette.rs:101-103`.

**반례·재현** 작업 폴더의 `alu_top.vcd`를 `--vcd`로 읽은 뒤 ALU Gate에서 `S`, `e`를 누르면 원본은 메모리에 잠시 보관되고, 같은 경로를 `File::create`가 잘라 버린다. Lab 2에서는 RTL과 Gate가 모두 `alu_top`이다. `file_stem`은 장치명과 경로 문자를 처리하지만 이미 있는 파일이나 `a/b`·`a_b` 충돌을 가려내지 않는다. CLI의 단독 layout은 `--vcd`를 거부해도(`src/main.rs:903-911`), 공개 `App::new_layout(phys, None)`에 `set_vcd`를 호출하면 `Needs::Vcd`가 참이다. 이때 `rtl()`의 expect가 먼저 실행되면 `"waveform"` 대체 이름을 쓸 기회가 없다.

**수정** 현재 `vcd.data`를 저장한다. 아래 표대로 대상을 정한 뒤 `app::file_stem`을 적용한다. 기존 자동 저장 이름을 우선하고 이미 쓰인 이름은 `File::create_new`의 `AlreadyExists`일 때만 번호를 붙여 빈 이름을 선택하는 방법이 있다. 신규 두 출력에 적용하고 실제 저장 경로를 알린다. 원본 sentinel과 두 번 저장한 결과를 함께 읽어 확인한다. `write_vcd`에는 `&mut BufWriter<File>`을 넘기고 `flush()?`까지 성공해야 Saved를 표시한다. 새 확인 모달이나 잠금은 필요 없다.

| 상황 | 사용할 정보와 회귀 검사 |
|---|---|
| Compare Split·solo Gate에서 Sandbox | `sandbox.gate`가 참이면 `compare.design.module(compare.top)`이다. 좌측이 활성화돼도 Gate 파형이다. 기존 SVG의 `.gate`·`.rtl` 구분을 적용할 수 있다. solo RTL만 보일 때 Compare Sandbox는 시작되지 않는다. |
| 비Compare Sandbox·외부 VCD | `self.design.as_ref()`가 있을 때만 `module(self.top)`을 읽는다. 드릴다운해도 파일명은 top을 따른다. `S` 종료 뒤에는 복원된 VCD를 저장한다. design이 없으면 `waveform`을 쓴다. |
| Lab 8과 일반 물리 단면 | `self.xsec_slice()`를 먼저 끝내고 `layout.phys`의 `title`과 `cross_section.as_ref().and_then(CrossSectionState::section)`을 얻는다. Lab 8은 `DESIGN alu_top`이어서 기본 이름은 `alu_top.xsec.svg`다. `self.rtl()`을 호출할 수 없다. |
| 단면의 캐시와 포커스 | `src/tui/cross_section.rs:67-94,148-159,197-209,251-259,404-429`. 처음에는 캐시가 없고, 레이아웃과 단면이 있으면 호출 직후 채워진다. 뷰 전환 시 `app/navigation.rs:353-356`에서 닫힌다. 레이아웃 없이 남은 캐시를 쓰지 않는다. 도크가 가려져도 열린 단면은 팔레트로 저장하며 현재 depth·가시성과 `drc_visible`을 따른다. |
| 기존 e | `src/tui/input.rs:84-101,137-174,273`과 `sandbox.rs:216-225`에서 편집 중 `e`는 16진수다. 두 포커스의 일반 match arm만 저장을 소비한다. Canvas·Waveform은 기존 SVG 경로다. `tests/tui_waveform.rs:584-600`, `tests/vcd_e2e.rs:390-398,480-488`, `tests/l1_cone_compare_e2e.rs:487-494`, `tests/tui_bc_analysis.rs:282`의 SVG 단언을 보존한다. |

`file_stem`은 `pub(in crate::tui)`면 충분하다. 형제 모듈에서는 `super::app::file_stem`으로 가져온다. `sandbox_key`는 match 뒤 `sb`를 다시 빌리므로 기존 `sandbox_pulse`와 같은 arm으로 호출할 수 있다. `xsec_key`도 `cs`를 나중에 재사용하지 않는 arm에서 호출한다. `xsec_slice(&mut self)` 전에 `&self.cross_section`을 보관해 두면 가변 대여와 겹친다.

### FD11 · 저장 명령이 기존 sandbox 검색을 가로챈다

**근거** D:185-188,192-193. `src/tui/palette.rs:15-80,82-129,165-207,259-313,336-345,374-411`, `src/tui/input.rs:293-339`, `tests/a3_palette_lab.rs:246-279,290-318`, `tests/tui_bc_analysis.rs:426-478`.

**반례·재현** `matches`는 가용 여부 → 단어별 최고 tier 합 → 정확한 키 대소문자 → 테이블 인덱스 순이다. D:186–187을 41개 테이블에 삽입해 재계산했다. **Lab 5의 SANDBOX는 모두 비활성인 세 후보가 3점 동점**이다. SaveVcd(35)가 Sandbox(38)와 ClockStep(39)보다 먼저 온다. 263행의 제목과 275–279행의 실패 이유가 바뀐다. Lab 7에서는 같은 검색으로 토글 대신 저장을 실행한다.

| 쿼리 | v1.0 배치의 결과 |
|---|---|
| `xsec` | Toggle(23) 4점, SaveCrossSection(24) 3점이다. Lab 8에서 둘 다 활성이어도 Toggle이 앞선다. |
| `save` | 세 제목 모두 4점이다. Lab 5는 Save View(41), 7은 SaveVcd(35), 8은 SaveCrossSection(24)이 1위다. 둘 다 가능한 Lab 6 단면에서는 단면이 먼저다. |
| `e` | 정확한 단축키 Save View 5점이 1위다. 두 저장 명령은 keywords의 export로 4점이다. |
| 빈 검색 | Lab 5의 첫 항목은 Fit, 마지막 비활성 항목은 Step Sandbox Clock이다. Lab 6의 전체 끝 커서는 42다. `palette_tiers_and_filter_time`은 41을 고정하지 않고 2,000회 × 10개 검색의 결과와 평균 시간(debug 2 ms, release 0.1 ms 미만)을 검사한다. |

**수정** SaveVcd 키워드에서 `sandbox`만 빼고 `export vcd dump`를 쓴다. 명령 수와 위치, 기존 SANDBOX 테스트를 모두 유지할 수 있다. 두 `CommandId`, `Needs::CrossSection`의 `met/reason`, `execute_command`의 두 arm까지 연결한다. 실제 저장 시험은 해당 데이터가 있는 화면에서 `save vcd`, `save xsec`로 실행한다. `tests/tui_bc_analysis.rs:427,436`의 함수명과 끝 커서를 함께 갱신한다.

### FD12 · Help 53행 변경이 Wave 2 소유표 밖의 5개 테스트를 깨뜨린다

**근거** D:16,57,189-192. `src/tui/modals.rs:31-86,183-214`. 모달 높이는 `min(화면 높이, rows.len()+2)`이며 양쪽 테두리로 세로 2행을 쓴다.

**반례·재현** 일반 Help가 51→53행이면 높이 53 화면에는 본문 51행만 보인다. 전체 페이지에서 찾던 마지막 `Search its cells and nets`는 인덱스 52로 밀린다. 아래 다섯 테스트는 End를 보내기 전부터 이 줄을 찾는다.

| Wave 2 추가 소유 파일 | 수정할 값 |
|---|---|
| `tests/tui_labels.rs:128-145` | 80×53 → 80×55, 마지막 줄과 첫 줄의 차 50 → 52. T 다음 e의 상대 위치는 유지 |
| `tests/synopsys_tui.rs:471-482` | 160×53 → 160×55, 설명의 51/53도 갱신 |
| `tests/tui_sta.rs:583-596` | 120×53 → 120×55 |
| `tests/tui_spef_rc.rs:506-517` | 120×53 → 120×55 |
| `tests/tui_drc.rs:476-492` | 120×53 → 120×55와 버퍼 수집 `0..53` → `0..55`를 함께 수정 |

**수정** 위 5개와 `tests/tui_lab.rs:603-620,640-646`의 높이 56/55와 차이 53/52를 함께 바꾼다. `tui_labels.rs:128`과 `tui_lab.rs:640`의 `45_rows`라는 기존 이름도 새 행 수에 맞춘다. 80×24의 본문 22행에서 End는 일반 `31..=52`, Lab `32..=53`이다. B/F=32, P=33, T=41, e=42, z=45, Lab 전용 M=46이 모두 들어간다. `tests/tui_cone_compare.rs:366-393`, `tui_labels.rs:147-161`, `tui_lab.rs:622-635`, `tui_smooth_camera.rs:376-389`의 순서·가시성 단언은 유지한다.

## D3 · 자산 생성과 검증

### FD13 · SVG 생성 명령에 필수 출력이 없고 기존 자산 4개가 줄 끝 검사에서 탈락한다

**근거** D:199-209. `src/main.rs:105-110,598-629,669-684`, `tests/gzip_io.rs:79-94`, `tests/pnr_integration.rs:598`, `tests/a3_palette_lab.rs:178-184,340-360`. `docs/assets/{alu_plotter,alu_pnr,alu_sky130_layout,rv32i_schematic}.svg`를 직접 읽었다.

**반례·재현** D:203 명령에는 필수 `-o`가 없어 clap이 종료한다. 기존 네 SVG는 모두 이 작업 트리에서 `</svg>\r\n`으로 끝난다. 원문에 `ends_with("</svg>")`를 쓰면 네 개가 동시에 실패한다. Lab 7에서 j 다음 숫자를 그대로 보내면 `0`·`1`·`x`가 즉시 비트를 구동한다.

**수정** 생성기에서 `Command::new(env!("CARGO_BIN_EXE_sililand"))`와 패키지 루트를 써서 D:203에 `-o docs/assets/alu_power_sta.svg`를 추가하고 종료 상태를 확인한다. SVG는 `starts_with("<svg")`와 `trim_end().ends_with("</svg>")`로 검사한다. PNG는 바이트로 읽는다. Lab 7은 최초 render → j → Enter → `0x20042001` → Enter → `.` → render 순서로 Q0·Q1이 1·1인 프레임을 만든다. Lab 6은 최초 render 뒤 `:`를 연다. 일반 테스트는 생성기를 호출하지 않고 10개 경로와 README 링크를 검사한다. 생성 후 일반 게이트를 다시 돌린다.

## 보완 권고

### RD01 · 다중 파일 경로의 fast 스위치와 가상 파일명을 고정한다

- D:67-74의 `parse_verilog_strs(files, lib)`와 `parse_verilog_strs_with_sim_meta(files, lib, meta)`는 `src/lib.rs:16`의 `pub mod verilog`로 노출할 수 있다. `files: &[(&str, &str)]`를 `for &(name, src) in files`로 받아 `Path::new(name)`을 쓴다. 기존 `parse_verilog_str(src, name, lib)`은 인자 순서가 반대다. `src/verilog.rs:157-182`의 내부 `parse_str(src, name, lib, fast)`는 `src/verilog/fast.rs:1062,1083-1094,1589-1590`에서 직접 부른다. 정상 단일 문자열 경로에서도 이 함수를 통하게 해 dead_code를 피한다.
- `fast && defines.is_empty()`일 때만 `fast::try_parse_str(src, path, &mut design.modules)`를 호출한다. Parsed면 continue, Fallback이면 **해당 파일 시작 길이까지만** truncate한다. `Sources`·`Defines`·wildcards·behavioral은 루프 바깥이다. 폴백마다 `insert_str`와 `note_sv_parser_run()`을 수행하고 `parse_sv_str(..., true, false)`의 file_defines를 다음 파일에 전달한다. 이전 파일에서 정의한 매크로와 부분 파싱 후 always가 나오는 파일을 묶으면 두 경로가 구별된다(`src/verilog.rs:83-150,185-239,302-332`, `fast.rs:26-60,1457-1468`).
- 오류는 기존 문자열 API처럼 해당 파일 진단 생성 → `clear_packrat_cache()` → 즉시 반환이다. 성공은 tree가 범위를 벗어난 뒤 한 번만 정리한다. fast 전용이면 정리 호출도 생략한다. 디스크 API가 불량 파일을 diagnostics에 남기고 계속하는 동작과 구분한다. 빈 입력 오류, 가상 파일 줄·열, include 무시의 `tests/lab_loader.rs:481-530`을 유지한다.
- `collect_sources`의 정렬(`src/verilog.rs:249-263`)대로 ex → id → if → rv32i_top 네 basename을 공유 상수 `RV32I_FILES: [(&str, &str); 4]`에 묶는다. `tests/lab_loader.rs:67-102`의 `virtual_spans`는 디스크의 모듈·인스턴스 경로만 basename으로 바꾼다. line·col까지 포함한 구조 비교가 가능하다. 사용자 모듈 수는 3+3+2+3=11이다. 전체 파일 뒤 `link_instances`를 한 번 호출하면 imem_ip와 dmem_ip는 BlackBox이고 유일한 `primary_top`은 rv32i_top이다(`src/verilog.rs:519-569,1026-1068,1186-1218`, `src/ir.rs:373-377`, `tests/verilog_fixtures.rs:299-336`).
- `LAB_LESSONS: [LabLesson; 10]`, `MISSIONS: [&[LabMission]; 10]`과 D:81의 5개 목표를 추가하면 기존 u8의 하위 4비트로 충분하다. 공개 `MissionGoal`은 `#[non_exhaustive]`가 없어 외부에서 모든 변형을 열거한 match를 갱신해야 한다(`src/lab.rs:62-88`). 9의 always 두 건, 10의 `alu_gate()`와 `seq_cells`는 `src/lab.rs:456-476`의 경로를 사용한다. Lab 10에서 S로 확인하려면 v 한 번은 Split, 두 번은 Schematic이다. `src/tui/mod.rs:334-343`의 Auto와 `prefers_color_surface`가 이미 연결돼 있다.

### RD02 · 80×24에서 실제 잘리는 줄과 미션을 구분한다

`src/tui/view.rs:24-36,202-227,270-274,338-353,692-706,735-795,800-857,891-896`, `src/tui/inspector.rs:51-59,84-100,1076-1163`을 따라 계산했다. 상태 메시지와 legend tail은 높이에서 빠진다. Split은 가운데만 나눈다. 새 미션은 `4+6+최대 16=26`열로 맞는다.

| 화면 | footer 판정에 쓰이는 열 → 행 | 본문·카드 | 기존 HUD 12행 뒤 Inspector 내부 | D:116 적용 후 HUD / Inspector 외곽 |
|---|---|---|---|---|
| Lab 10 Pnr 80×24 | M 7 → 1 | 22·9 | 8행, M까지 보임 | 11 / 11 |
| Lab 10 Split 80×24 | M 7 + PG 6 + head 37 + cone 10 = 60 → 1 | 22·9 | 8행, M까지 보임 | 11 / 11 |
| Lab 3에서 v 두 번으로 Split 80×24 | 위 60 + Timing 10 + Path 9 + Clk 7 = 86 → 2 | 21·9 | 7행, M이 잘림 | 10 / 11 |
| Lab 10 Pnr·Split 120×40 | 7 또는 60 → 1 | 38·8 | 24행, 미니맵 전 | 12 / 26, 미니맵 사용 시 Inspector 16 |

- 내부 26열에서 제목 첫 행은 정확히 `Lab 10/10 [0/4] Mini Place`다. 다음 문자가 공백이라 wrap은 직전 공백으로 돌아가지 않고 둘째 행을 ` & Route`로 시작한다. Lab 9는 `Lab 9/10 [0/4] RV32I Mini `와 `CPU`다. 34열에서는 둘 다 한 줄이다. 80열의 9행은 제목 2 + 요약 1 + 미션 4 + M 1 + **빈 줄 1**이다. 따라서 D:114의 M 누락 근거를 Lab 3 Split으로 바꾼다. D:116을 적용하면 Lab 10 HUD는 통계 7 + spark 2 + 테두리 2다. Inspector 포커스에서는 기존처럼 HUD와 미니맵을 비운다.
- 시작 시 `app/mod.rs:423-450,478-489`의 마스크는 0이다. `open_pnr` → `set_view` → `layout_canvases` → `show_module/show_pnr` → `fit`은 `cycle_view`를 거치지 않는다. 빈 캔버스의 fit은 보류되고 최초 `render`가 재시도한다. 피커 전환은 `apply_loaded_lesson`에서 area·smooth_camera·export_dir을 옮기고 교체 후 다시 fit한다. 기존 세션은 Drop에서 cancel을 설정한다(`app/navigation.rs:248-291,347-389`, `app/mod.rs:509-551`, `view.rs:54-59,309-318`).
- `go_up`은 복제한 path의 pop 성공 후, `open_search`는 modal 대입 후 체크한다. 검색창을 Esc로 닫고 선택이 있는 상태에서 B/F를 검사한다. 드릴 대상은 `H::select("u_core")`, `H::select("u_if")`로 고정할 수 있다. `n`은 뷰포트 내 첫 인스턴스 순서에 좌우된다(`app/navigation.rs:502-518`, `input.rs:352-355,727-763`, `app/overlays.rs:427-470`, `tests/a3_palette_lab.rs:156-164`).
- `toggle_layer`는 가변 layers를 빌리기 전에 `pane_view(right)`를 읽고 `get_mut(index)`에서 실제 반전됐는지 남긴다. 대여 종료 후 Pnr·index 2에만 체크한다. Split 왼쪽의 3은 제외하며 오른쪽 t와 3은 같은 동작이다. `playback_key`는 `let moved = s.cursor != cursor`를 마지막 `s` 사용으로 두고 `show_frame()`과 `mark_mission`을 호출한다. Space의 재시작과 `.`의 전진을 구별한다. 이후 다시 `s`를 읽으면 `&mut self`와 대여가 겹친다(`input.rs:231-235,651-707`, `app/navigation.rs:71-104`, `pnr_session.rs:222-252`).

### RD03 · VCD 동등성의 기준을 선언 순서와 정규화된 시간축으로 적는다

| 경계 | 판정·검사 방법 |
|---|---|
| 94진법 | 0 → `!`, 93 → `~`, 94 → `!!`, 95 → `!"`다. 94로 나눈 몫이 양수일 때 1을 빼고 다음 자리를 구한 뒤 역순으로 쓴다. 95번까지 보려면 **96개 서로 다른 series**가 필요하다. |
| alias·계층 | `parser.rs:56-105`는 처음 등장한 코드부터 ID를 배정한다. `0,1,0`은 유지되지만 임의로 재정렬한 `1,0,1`은 `0,1,0`이 된다. 스코프별 정렬은 피하고 선언 순서대로 LCP만 닫고 연다. `fixtures/synopsys/alu_sim.vcd:31-58`과 `tests/vcd_parser.rs:367-369`의 14개 코드 및 별칭을 사용한다. 같은 코드의 선언 폭이 다르면 첫 선언이 series 폭을 정한다. 각 선언의 폭은 그 신호에서 쓴다. |
| 본문·trim | `src/vcd/parser.rs:114-125,158-194`는 `$dumpvars` 없이 `#t` 뒤 값을 읽는다. 첫 시간표시보다 값이 앞서면 0을 삽입한다. `src/sim/mod.rs:63-64,274-310`은 2,048개 초과 시 1,024개를 버리고 각 값을 첫 보존 시각에 고정한다. `0..=2048`이면 첫 줄은 `#1024`다. VDD 같은 정적 값과 값 변경이 없는 마지막 시각도 보존한다. |
| 정렬·중복 | 정상 자료는 이미 정렬돼 있다. 시각 합집합에 `#t`를 한 번 쓰고 같은 series의 같은 시각은 원순서를 유지한다. `#8 0! #3 1! #8 1! #9`는 시각 `[3,8,9]`, 변화 `[(3,1)]`이 된다. 파서는 마지막 쓰기 우선·연속 같은 값 제거를 수행한다. 수제 자료에만 변화 시각 5가 timestamps에서 빠져 있으면 왕복 후 5가 추가된다. |
| 값·인덱스 | `LogicVal::Wide`는 소문자 MSB-first다. `bit_char`를 역비트 순으로 읽어 128비트 혼합값의 첫·끝 비트를 확인한다. 같은 series 본문은 별칭 수만큼 복제하지 않는다. 없는 인덱스를 참조하거나 아무도 선언하지 않은 series는 파서·시뮬레이터가 만들지 않는다. 공개 함수 문서에 정합 조건을 적고 가짜 신호·자동 재배정·전수 유효성 검사기는 제외한다. |

D:142의 모든 변경을 임시 벡터에 모아 정렬하면 `io::Write`에 쓰더라도 피크 메모리는 전체 변화 수에 비례한다. 큰 외부 VCD를 고려한다면 정렬된 각 series의 다음 변화와 timestamps를 병합하는 방법으로 충분하다. 신규 크기 제한은 두지 않는다.

### RD04 · 비아 플러그의 좌표를 세 구간의 교집합으로 검증한다

- `src/phys/mod.rs:562-570`, `src/phys/cross_section.rs:61-71,150-184,211-247,268-299`. CLI와 자산은 칩 좌표에서 `chip_to_world`를 각각 한 번 쓴다. `slice_cross_section`은 내부에서 `world_to_chip`을 수행한다. `section.a/b`는 칩 좌표라 SVG에서 다시 뒤집지 않는다. `src/tui/app/mod.rs:466-471`과 `cross_section.rs:197-204`도 같은 변환을 한다. 비인덱스 셀은 shape를 직접 훑는다.
- Lab 8은 `x=56−24t`, `y=14.125+26.25t`, 길이 **35.567717 µm**다. `t=1/6`에서 (52,18.5), `5/6`에서 (36,36)을 지나고 `M2.W.1`의 y=29..29.1에서 `t=0.566667..0.570476`이다(`fixtures/synopsys/alu_icc2.def:92-97,111-116`, `alu_drc.rve:13-21`). `--layers met1,via,met2`와 met2를 숨긴 경우를 구분하고 DRC는 별도 플래그로 확인한다.
- `src/tui/cross_section.rs:717-763`의 격자 열을 재사용하면 서로 떨어진 두 구간이 한 열에서 붙는다. 연속 좌표에서 cut=[.1,.9], lo=[.1,.35]∪[.55,.8], hi=[.2,.4]∪[.6,.95]라면 플러그는 **[.2,.35], [.6,.8]**뿐이다. x=248·568, 폭=120·160이다. lo가 .45에서 끝나고 hi가 .55에서 시작하면 cut과 각각 만나도 플러그는 0개다. 소유자별로 겹친 구간은 층별 합집합으로 본다. 빈 구간을 버린 뒤에만 최소 폭을 적용한다.
- `stack`은 아래부터, SVG y는 아래로 증가한다. 중심 `y(k)=44+(n−1−k)×28+14`, 플러그 위쪽 `y(hi)+7`, 높이 `(hi−lo)×28−14`다. M1/VIA/M2는 42, 일반 slab은 14다. 한 도체가 숨으면 ID가 가리키는 층이 없어 자체 slab만 남는다. `t0=t1=1`이면 x=888에서 폭 1이 밖으로 나가므로 오른쪽 끝을 888에 맞춘다. D:164의 근접 허용치로 뒤집힌 구간은 점으로 처리한다.
- Plotter의 흰 종이 배경은 기존 `background`다. 플롯·기판·슬랩·플러그·문자·DRC의 내부 채움과 빨간 반투명 띠가 없어야 한다. `fill="none"` 한 번만 찾으면 다른 도형의 채움을 놓친다. 빈 stack은 높이 108, Si와 축을 남긴다. `show_drc` on/off, 교차 0건을 구분한다.

### RD05 · Optical PNG와 분석 화면은 공개 API로 생성 가능하다

- `Cargo.toml:27,29,36`, `Cargo.lock:2713-2725`와 로컬 `tiny-skia-0.12.0/Cargo.toml:36-43`, `tiny-skia-0.12.0/src/lib.rs:68`, `tiny-skia-0.12.0/src/pixmap.rs:62,174-176`에서 기본 `png-format`, `IntSize` 재노출, `Pixmap::from_vec(Vec<u8>, IntSize) -> Option<Self>`, `encode_png()`의 Result를 확인했다. image의 PNG 피처를 켤 필요가 없다. `src/render/mod.rs:18-23`의 `rasterize_scene(&scene, &camera, None, area, (10,10))`는 DynamicImage를 반환한다. `into_rgba8().into_raw()`로 1,536,000바이트를 가져와 `IntSize::from_wh(800,480)`와 결합한다. 두 Option을 먼저 풀고 PNG를 쓴다. 불투명 배경으로 alpha는 255다(`src/render/raster.rs:41-60,85-92`).
- `load_def_with_stack`은 인덱스와 DieMap을 만든다. CLI용 unindexed 로더, `export_scene(None)` 또는 깊이 제한이 있는 장면을 PNG에 쓰면 맵이 없다. `phys.query_viewport(phys.bounds, camera.zoom, None, None)`을 사용한다(`src/phys/def_lef.rs:228-243,278-284,387-402,824-840`, `src/phys/hier.rs:40-50,94-104,164-170`). `scene.die_map.is_some()`, 모든 물리층의 visible 및 opacity 255, 기본 die_view=true가 함께 필요하다(`src/render/pixel.rs:29-42`, `src/phys/pdk.rs:257-268`).
- ICC2의 DIEAREA는 80×50 µm다. 양쪽 포트 사각형까지 포함한 월드 경계는 x=−0.5..80.5, y=−50..0이다(`fixtures/synopsys/alu_icc2.def:9-12,50-53,67-83`, `src/phys/mod.rs:102-115,228-238`). `Camera::fit_to(phys.bounds,80.0,48.0)`의 zoom은 `min(80/89.1,48/55)=0.872727…`, offset은 `(−5.833333…,−52.5)`다. `max(81×zoom/80,50×zoom/48)=0.909091≤1.4`이므로 **`die_blend == 1.0`**이다. 계산에는 셀 수를 넣는다(`src/scene.rs:815-848`, `src/phys/die_map.rs:80-101`).
- LEF는 `fixtures/layout/alu_sky130.lef`에 있고 DEF·TF·RVE와 두 보고서는 `fixtures/synopsys/`에 있다. `App::layout_with_surface(phys, None, TerminalCaps::default(), Box::<HalfBlockSurface>::default())`에 `ViewerAnalysis { saif: None, power: Some(load_report_power(path)?), cts: Some(parse_timing_with_cts(&src, name)?.1) }`를 적용한다. `src/tui/app/mod.rs:336-356`, `src/tui/analysis.rs:48-86,120-206,269-284`, `src/tui/input.rs:282-284`에서 공개 경로가 이어진다. timing 본체만으로는 Y가 켜지지 않는다. `C`는 표시 중인 routing metal, `A`는 ReportPower, `Y`는 CtsReport가 필요하다. 이 fixture는 met1–4, 셀 전력, clk의 두 레지스터 지연을 포함한다(`alu_icc2.def:39-46,67-83,87-121`, `alu_power.rpt:37,64-65`, `alu_cts_timing.rpt:26-42,62-71`).
- 먼저 120×34에 그린 뒤 C·A·Y를 차례로 보내고 다시 그린다. `tests/tui_bc_analysis.rs:297-319`처럼 `show_congestion()`과 실제 map, `ActivityMode::Power`, `show_cts_skew()`와 세 scene layer를 확인한다. `src/power/overlay.rs:96-129,183-198`은 하위 전력을 모으고 `src/sta/overlay.rs:849-857`, `src/sta/cts.rs:302-326,349-372`는 두 sink를 상위 u_rf에 투영할 수 있다. 작은 화면에서 두 개의 분리된 dot이나 160×70 전용 Inspector 문구를 요구하지 않는다.

### RD06 · 팔레트 선택과 HalfBlock의 상하 색을 캡처에 남긴다

`src/tui/modals.rs:157-176`, `src/tui/sandbox.rs:357`, `tests/a3_palette_lab.rs:133-140`에서 선택 표시는 `Modifier::REVERSED`다. `Color::Reset`을 기본 전경과 `#11151c` 배경으로 먼저 풀고 뒤집는다. Rgb는 그대로, 기본 16색과 Indexed 0–15는 같은 고정 표, 16–231은 6³ 색상 큐브, 232–255는 회색으로 변환한다. `src/render/halfblock.rs:117-130`의 공백도 배경색이 있다. `▀`는 배경 위에 전경색 상단 절반을 직사각형으로 그리면 폰트에 따른 틈을 없앨 수 있다. 일반 텍스트는 Buffer의 셀 좌표와 전체 `symbol()`을 유지하고 결합 문자·넓은 문자·`✓`·Braille·테두리·공백을 보존한다. XML escape, `xml:space="preserve"`, 동일 스타일 run 병합은 생성기 내부로 한정한다. 용량은 생성 후 합계를 기록하고 임의로 잘라내지 않는다.

### RD07 · README의 기존 예외와 예시도 새 경로에 맞춘다

| README.md | 바꿀 내용 |
|---|---|
| 5,9,11-16,20-30 | 10개 슬러그, VCD writer와 단면 SVG, 분석 레이어가 반영되는 일반 뷰 e의 범위. 기존 CLI SVG 4개와 별도 생성한 PNG·TUI·단면 등 6개의 생성 방법을 구별한다. |
| 78-91,130-151 | picker 1–9·0, `lab rv32i`·`lab pnr`, 칩 좌표·µm·음수와 `--layers/--drc` 예시, 149행의 거부 조합과 151행의 분석 예외·실제 gzip·진행률을 함께 갱신한다. C5는 읽은 바이트 기준이라 100% 뒤에도 파싱·인덱싱이 이어질 수 있다. |
| 186,231,259-261,276-286 | 일반 e와 포커스별 e, Compare 이름과 충돌 시 경로, Waveform의 기존 e, 팔레트의 `save vcd`·`save xsec`, 53/54행과 43명령을 명시한다. D:235의 “다른 파일명은 export CLI”는 VCD에 적용되지 않는다. `--vcd`는 입력이고 이 계획에는 CLI VCD 출력이 없다. |
| 325-340 | 10 lessons, `export/{svg,cross_section}`, `vcd/{parser,writer}`, 생성 명령과 자산 링크를 맞춘다. `src/main.rs:96,147-155`, `src/lab.rs:3,108,164,190,315,337,354`의 개수·Auto 설명도 소유 브랜치에서 함께 고친다. |

## 가드·과설계 감사

D:10-23,65-123,129-215,220-241의 새 조건과 재사용 경계를 실제 사용 경로별로 묶었다. C+의 내부 카운터는 짝 계획서 소유다. 여기서는 D가 직접 호출하는 gzip 경계만 포함했다.

| 조건·상태·표 | 정상 사용에서 도달하는 경우 | 판정과 사용자 결과 |
|---|---|---|
| `fast`·빈 defines, Fallback·truncate, 공유 Sources·defines·wildcards | RTL·구조 넷리스트가 섞인 여러 소스 | 유지. 앞 파일의 모듈·매크로·위치가 보존된다. |
| `ignore_include=true`, 오류·모듈 0개, `used_sv_parser`·캐시 정리 | 내장 소스, 문법 오류, 비어 있는 입력 | 유지. 디스크 include 없이 해당 파일의 진단을 받고 slow 파서 사용 후 캐시를 놓는다. 파일마다 추가 초기화하지 않는다. |
| RV 파일 표, 카탈로그·미션 배열, 5개 목표와 완료 비트 | 레슨 조회·교체·실제 조작 | 유지. 기존 u8 마스크로 4개 진행 상황이 보인다. 별도 완료 상태나 레슨별 플래그는 추가하지 않는다. |
| `lesson_sim_metadata`의 재파싱·기존 기본값, `prefers_color_surface` | Lab 9·10의 S와 Auto | 기존 경로 유지. 임베드 오류는 로더·메타 테스트에서 찾고 별도 성공 대체 설계를 만들지 않는다. |
| `open_pnr(42,true)`·기존 Drop cancel, 동일 레슨 재선택 | 10번 시작, 다른 레슨 전환, 현재 레슨 다시 선택 | 유지. 같은 실행은 보존하고 떠난 실행은 정지한다. 추가 worker 상태는 불필요하다. |
| pop 성공·Search 열림·Pnr index 2 반전·Space·cursor 변경 | 최상위 u, 빈 선택, Split, 마지막 프레임 | 유지. 실제 행동만 체크한다. 키 처리부에 동일 검사를 한 번 더 두지 않는다. |
| 피커의 1–9·0 및 17행, CLI 잘못된 ID | M을 열어 10번 선택, CLI `lab 0` | 유지. 피커에서만 0이 10이다. 두 자리 입력 대기나 타임아웃은 제외한다. |
| Lab 카드 선계산, `avail>=9`, HUD 상한 12, 비Lab의 기존 크기 | Lab 3 Split과 좁은 창, Inspector 읽기 | 유지. 9행은 통계 7개와 테두리의 합이다. 미달하면 카드 우선, 80×24 Lab 10에서는 spark 두 줄이 보인다. |
| `timescale_num.max(1)` | 기본값은 1, 정상 parser·sim 출력에는 0이 없다 | **제거**. 임의의 0을 1로 바꾸지 않는다. 기본 쌍 생략만 유지한다. |
| `width==0` 선언·본문 건너뛰기 | 파서가 받아들인 0폭 선언 | **제거**. 선언과 별칭 ID를 보존한다. 값 표기는 FD06을 따른다. |
| 94진 코드·scope LCP·선택 range·series 단위 본문·동일 시각 묶기 | 별칭, 버스, 빈 시각, trim, Wide | 유지. 실제 시간과 값이 남는다. `$dumpvars` 강제 삽입이나 별도 초기 시각은 제외한다. |
| 잘못된 series 인덱스 복구·미선언 신호 생성, `bit_char` 범위 확대 | 정상 parser·sim에서는 도달하지 않음 | **제외**. 데이터 재작성이나 가시성 확대 없이 기존 타입 계약을 사용한다. |
| 층명 검증, 가시성 복제·None 구별 | 기본 내보내기, 층 선택, 오타 | 유지. 기존 SVG의 필터와 같은 결과·가능한 이름을 제공한다. |
| 고정 치수·폭 최소 1·빈 stack | 점 접촉, 표시할 물질 층이 없는 필터 | 유지. 끝점 안에서 얇은 도형과 Si·축을 보여 준다. 빈 단면 거부는 추가하지 않는다. |
| Cut의 두 ID·닫힌 교집합·허용 오차 | 부분 겹침, 숨긴 금속, 끝점 접촉 | 유지. 실제로 겹치는 곳만 연결한다. 숨긴 도체를 건너뛰어 다음 층에 연결하지 않는다. |
| Dark·Light·Plotter, DRC 표시·비어 있지 않음, XML escape | 테마 선택, V 토글, 특수문자 라벨 | 유지. 펜 출력은 선으로, DRC가 없는 단면은 경고 띠 없이 그린다. |
| `--cross-section`·음수 허용·좌표 개수·유한성·길이 | 음수 좌표 또는 오입력 | 유지. 길이 하한은 `phys/cross_section.rs:182`와 같다. 칩 밖을 지나는 선도 허용한다. |
| 비레이아웃 거부, 6개 분석 옵션, 기존 mode·확장자·VCD·동일 입력 검사 | 잘못된 입력·출력 조합 | FD09처럼 유지. 기존 검사의 중복 분기와 가상의 `--sta/--activity` 플래그는 **제외**한다. |
| C4 gzip 판별·finish, VCD flush, 저장 성공·실패 status | 디스크·압축 파일 저장 | 유지. 버퍼 또는 트레일러 기록에 실패하면 경로와 오류가 보인다. 영수증·재시도 상태는 제외한다. |
| `file_stem`·Compare 대상·waveform 대체 이름, 기존 파일 충돌 | 장치명·같은 top·단독 layout에 주입한 VCD·재저장 | 유지하고 FD10의 기존 데이터 보호를 반영한다. 저장한 파일 경로를 표시한다. |
| `Needs::Vcd`·`Needs::CrossSection`·포커스 e·편집 우선 | 데이터 미로드, 도크 전환, hex 편집 | 유지. 팔레트는 비활성 이유를 보여 주고 편집 중 e는 입력된다. 도크가 앞에 있을 때만 저장하는 가드는 **제외**한다. |
| `xsec_slice` 캐시 갱신, section·layout 확인 | 첫 렌더 전 또는 층·깊이·절단선 변경 직후 | 기존 계산 한 번과 결과 추출로 충분하다. 별도 재시도·이전 캐시 폴백은 **제외**한다. |
| 43개 명령, Help 53/54행, 스크롤 | 검색, 작은 화면의 마지막 페이지 | 유지. FD11의 중복 키워드를 제거하고 기존 명령과 설명을 찾을 수 있게 한다. |
| ignored 생성기, 10개 파일·헤더·링크 검사, 색상표·run 병합 | 문서 재생성, CI의 깨진 링크, TUI 캡처 | 유지. 150–400 KB와 패키지 2 MiB는 실측 목표다. 하드 실패 기준이나 신규 의존성은 추가하지 않는다. |

### 제외 범위와 완료 기준

- D:6-9의 제품 코드 추정은 160 + 220 + 130 = 510줄이다. 중단선은 각 480·660·390줄이다. D3는 테스트 내부 생성기로 두고 별도 제품 렌더러를 만들지 않는다.
- 지연 애니메이션과 GIF, TUI 파일명 모달·자동 gzip, 단면 SPEF 색상화, CI 자동 재생성은 제외한다. 사용자는 즉시 정착한 파형과 현재 단면을 비압축 파일로 저장하고, 압축 단면은 CLI에서 만든다. `[10]` 한 칸 차이는 유지한다.
- 구현 후에는 수정한 독립 게이트, 통합 후 10개 레슨의 두 화면 크기·외부 cwd 미션, 원본을 남긴 VCD 재파싱, 단면의 좌표·비아·압축 해제본, 신규 6종의 내용과 패키지 포함 여부를 차례로 확인한다. 기존 단언을 빼거나 시간 한도를 늘려 통과시키지 않는다.
