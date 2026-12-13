# `sililand` Phase P0 구현 계획서 (v2.0 — 독립 검수 반영본)

본 문서는 `sililand`의 **Phase P0 (크래시 · 정확성 · 실전 호환성 수정)** 병렬 실행 계획서다.  
기준 커밋 `99cd741` (Rust Edition 2024, `Cargo.toml` `[lints.rust] unsafe_code = "forbid"`)의 실제 소스·테스트·의존성(`gds21 0.2.0`, `sv-parser 0.13.5`, `ratatui-core 0.1.2`, `ratatui-image 12.0.0`) 대조와 독립 검수([REVIEW_P0.md](REVIEW_P0.md)) 지적 사항을 모두 반영했다. `anti-defensive-build`와 `search-first` 원칙을 따른다.

- **기준 커밋**: `99cd741` (Windows 기준선: 기존 테스트 174건 통과, `#[ignore]` 2건, `tests/flow_runner.rs` Unix 전용 0건)
- **목표 (Goal)**: 실전 Verilog/SystemVerilog·Yosys·GDSII·LEF/DEF·LibreLane/OpenROAD 입력과 Windows/고배율 줌/Split 드릴다운 환경에서 관측·재현된 패닉·프리즈·오파싱·오표시·스크립트 주입을 해소하고, `gds.rs`와 `def_lef.rs`를 스트리밍/zero-copy 구조로 한 번에 정비해 P1 이중 재작성을 막는다.
- **의존성 변경**: 신규 외부 크레이트 추가 0개. `Cargo.toml`에서 `gds21 = "0.2"`를 `[dependencies]` → `[dev-dependencies]`로 이동해 운영 의존성 트리(`cargo tree -e normal`)에서 `gds21` 경로를 완전히 제거한다(`[lints.rust] unsafe_code = "forbid"` 유지).
- **규모 예산 (Size, 테스트 제외 새로 쓰거나 교체한 제품 코드 기준 — 삭제분 상계 금지)**:
  - **P0.0 공통 선행**: ~30줄 (3× 중단선: 90줄)
  - **Track P0-A (Frontend)**: ~300줄 (3× 중단선: 900줄)
  - **Track P0-B (Physical & Flow)**: ~720줄 (3× 중단선: 2,160줄 — GDS/DEF/Flow 각 단위 완료 시 변경량 중간 점검)
  - **Track P0-C (P&R & Render Numerics)**: ~100줄 (3× 중단선: 300줄)
  - **Track P0-D (TUI Split · Ruler · Windows Export)**: ~105줄 (3× 중단선: 315줄)
  - 연결 코드 포함 변경량이 해당 트랙의 3배에 닿으면 확장을 멈추고 줄일 항목을 보고한다(§3 보안·소유권·데이터 보호·재현 실패 수정·기존 테스트는 감축 제외).
- **완료 조건 (Done when)**:
  1. **P0.0**: `DesignRef::Instance(ModuleId, InstanceId)`와 `BitRange::width` 오버플로 안전 계산이 반영되고, `tests/schematic_layout.rs:590-630`의 장면 차이를 검증해 영향받은 해시 7건만 갱신하며 10건 전체가 통과한다.
  2. **P0-A**: `verilog.rs`가 최상위 선언 필터링·스코프 격리·`.clk` vs `.clk()` vs `.*`·`wire w = expr;`·내장 게이트 8종(전용 기호 없는 4종은 원명 보존 + `PrimitiveGate(Other)`)·`genvar`/`enum` 상수·비ANSI 폭 동기화·ANSI 인터페이스 포트 초기화·음수/괄호 `eval()`을 처리하고, `yosys.rs`가 `--top` 주입 차단(역슬래시 포함)·경로 분리 전달·디렉터리 확장·부분 비트 별칭·넷 이름 충돌 회피를 처리한다.
  3. **P0-B**: `Cargo.toml` 운영 트리에서 `gds21`이 제거되고, `gds.rs` 순수 Rust 스트리밍 리더가 실전 선택 레코드·0-날짜·빈 `STRING`·멀티 `XY`·음수 연장 `PATH`·bevel miter limit·회전 `BOX`·도달 가능 셀 한정 미정의 참조 검사·빈 자식 경계 비오염을 통과한다. `def_lef.rs` zero-copy `Lexer<'a>`가 LEF/DEF 실전 구문·`UNITS <= 0`·`END DESIGN`을 처리한다. `flow.rs`가 Windows(`taskkill /T /F /PID`, 외부 인자용 `VerbatimDisk`/`VerbatimUNC` 접두사 제거)·Unix(리더 조기 회수 없는 그룹 종료)·`loaded`/`states` 길이/파일 판별·LibreLane 단계 매핑·상대 경로 정규화를 처리하며, `tests/flow_runner.rs`가 Windows에서도 실제 `.exe` 모의 실행 파일로 CLI·모의 실행·프로세스 트리 정리를 검증한다.
  4. **P0-C**: P&R(`utilization` 비유한, `spread` `i64`, 빈 `row_ys`, 과밀 `legalize` 좌측 경계·비겹침) 및 렌더러(`f64` 도트 공간 클리핑·버스 방향, `Pen::rect` 역전 정규화, `And`/`Not`/`Junction` 정확 폐합, `Not` `w == 0`, `raster.rs` 이중 테두리 여백) 회귀 테스트가 통과한다.
  5. **P0-D**: Split 하위 모듈 드릴다운 후 상위 물리 항목 선택 시 패닉·오표시(`clk`→`op`) 없이 원본 모듈 이름·끝점을 표시하고 `Enter` 뒤 경로를 보존한다. 빈 `reload()` 비패닉 및 유효 `reload()` 후 `xprobe`·오른쪽 물리 조회 키 재갱신, `draw_ruler` 뷰포트 클리핑·그래픽 `CellDiffOption::AlwaysUpdate`(전송 원점 보호 및 실제 버퍼 차이·해제 검증), `edit_phys_layer` 안전 조회, 순환 `hierarchy()`/`ref_levels()` 종료, Windows 예약어 `file_stem` 보호가 통과한다.
  6. **통합 게이트**: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo bench --no-run` 통과(Windows 및 Unix 각각의 `flow_runner` 실행 수 기록).

---

## 1. P0.0 공통 선행 작업 (Integration Branch, 병렬 분기 전 1회 수행)

4개 병렬 트랙이 `DesignRef::Instance` 시그니처 불일치로 충돌하지 않도록 통합 브랜치에서 먼저 반영하고 전체 검증을 통과한 **단일 커밋**에서 4개 워크트리를 분기한다.

### 1.1 핵심 시그니처 및 로직 변경 (`src/ir.rs`)
1. `DesignRef::Instance(InstanceId)` → **`DesignRef::Instance(ModuleId, InstanceId)`** (`src/ir.rs:251`). 첫 ID는 **인스턴스를 담은 부모 모듈 ID**다(대상 셀의 `inst.module_id`와 혼동 금지).
2. `BitRange::width(&self) -> Option<u32>` (`src/ir.rs:62-67`):
   - `m.abs_diff(l).checked_add(1)`로 교체.
   - `is_bus`(`src/ir.rs:45-53`)가 수치 끝점이 모두 있고 서로 다를 때 `width()`가 `None`(예: `(i32::MAX, i32::MIN)`)이어도 버스로 인식하는지 단위 테스트로 함께 확인.

### 1.2 전수 확인된 영향 파일 목록 (총 `src/` 6개 + `tests/` 14개 = 20개 파일, 직접 사용 소스 11곳 + 테스트 34곳, `benches/` 0개)

| 구분 | 파일 | 변경 지점 (줄 번호 · 정확한 값) |
|---|---|---|
| **IR** | `src/ir.rs` | L64 `BitRange::width` (`m.abs_diff(l).checked_add(1)`), L251 `DesignRef::Instance(ModuleId, InstanceId)` + 경계 단위 테스트 |
| **Src (5개)** | `src/phys/cross_probe.rs` | L41, L52 → `DesignRef::Instance(module_id, id)` (`build` 인자 `module_id`) |
| | `src/pnr/netlist.rs` | L50 → `DesignRef::Instance(module_id, inst.id)` (`from_module` 인자) |
| | `src/schematic/mod.rs` | L484, L499 → `DesignRef::Instance(module_id, id)` (`emit_nodes` 인자) |
| | `src/tui/app.rs` | L990 `DesignRef::Instance(_, id)` *(P0-D에서 소유자 검증)*, L1014 `DesignRef::Instance(self.module_id(), id)`, L1024 `DesignRef::Instance(self.module_at(parent), *last)`, L1057 `DesignRef::Instance(..) => 0`, L1092 `instance_at` 성공 분기 안에서 `DesignRef::Instance(self.module_at(&path[..path.len() - 1]), inst.id)` |
| | `src/tui/view.rs` | L418 `Some(DesignRef::Instance(_, id))` *(P0-D에서 `self.rtl().module(mod_id)` 조회로 교체)* |
| **Tests (14개)** | `tests/flow_runner.rs` | L514 → `DesignRef::Instance(top, ...)` (512행 `top`; Unix 컴파일 확인 포함) |
| | `tests/phase2_integration.rs` | **L91** `Harness::search_select`: `selected.map(\|i\| DesignRef::Instance(self.app.module_id(), i.id))`, L176 `DesignRef::Instance(..)` |
| | `tests/phase4_integration.rs` | L388, L389 → `DesignRef::Instance(top, id(...))` (384행 `top`) |
| | `tests/phys_def_xprobe.rs` | L425, L518 → `DesignRef::Instance(top_id, ...)`; L465, L466 → `DesignRef::Instance(ModuleId(0), InstanceId(...))` (`ModuleId` import) |
| | `tests/phys_hier_perf.rs` | L432, L435, L605 → `DesignRef::Instance(ModuleId(0), InstanceId(...))` (`ModuleId` import) |
| | `tests/pnr_floorplan.rs` | L165 → `DesignRef::Instance(nl.module_id, inst.id)` |
| | `tests/pnr_integration.rs` | L398 `DesignRef::Instance(..)`, L483/L507 `DesignRef::Instance(top, u_core)` |
| | `tests/pnr_place.rs` | L18 → `DesignRef::Instance(ModuleId(0), InstanceId(i as u32))` |
| | `tests/pnr_route.rs` | L42 → `DesignRef::Instance(M, InstanceId(i))` |
| | `tests/render_export.rs` | L19, L20 → `DesignRef::Instance(ModuleId(0), InstanceId(...))` |
| | `tests/render_surfaces.rs` | L27, L28, L29, L104 → `DesignRef::Instance(ModuleId(0), InstanceId(...))` |
| | `tests/schematic_layout.rs` | L444, L501, L512, L554, L557 → `DesignRef::Instance(ModuleId(0), InstanceId(...))`, L679 `DesignRef::Instance(..)`; **L621-627 해시 7건**: `DesignRef::Instance`의 새 `ModuleId`가 소유 모듈과 일치하고 그 표기 외 도형·순서·라벨이 동일함을 대조한 뒤 영향받은 7건(인덱스 1..=7)만 갱신(620·628·629행 무변경, 전체 10건 비교 유지) |
| | `tests/tui_integration.rs` | L117 → `DesignRef::Instance(self.app.module_id(), inst.id)`, L428 `DesignRef::Instance(..)` |
| | `tests/yosys_netlist.rs` | L89 → `DesignRef::Instance(m.id, id)`, L192 → `DesignRef::Instance(m.id, id)`(소유자까지 비교) |

---

## 2. P0 병렬 트랙 표 (4개 독립 Worktree — 파일 소유권 100% 상호 배타)

> **교집합 검증**: `P0-A ∩ P0-B = P0-A ∩ P0-C = P0-A ∩ P0-D = P0-B ∩ P0-C = P0-B ∩ P0-D = P0-C ∩ P0-D = ∅`.  
> `src/ir.rs`는 P0.0 이후 어떤 트랙도 수정하지 않는다. 비공개 함수 검증은 소유 모듈의 `#[cfg(test)]`에 두고 테스트 전용 `pub` API를 만들지 않는다. `src/render/mod.rs`의 `geom`·`pixel`은 P0에서 비공개 유지(P0-C와 P0-D는 각자 영역 클리핑을 처리).

| 트랙 / 브랜치 | 담당 파일 (배타적 소유) | 핵심 변경 사항 | Core 예산 (3× 중단선) | 테스트 계획 |
|---|---|---|---|---|
| **Track P0-A**<br>`fix/p0-frontend` | `src/verilog.rs`<br>`src/yosys.rs`<br>`tests/verilog_fixtures.rs`<br>`tests/yosys_netlist.rs` | **Verilog/SV 파서 & Yosys 프런트엔드 정확성·보안**<br>• **`src/verilog.rs`**:<br>  - `collect_files`를 `pub(crate)`로 공개(`yosys.rs` 재사용).<br>  - 외부 `extract_modules` 순회에서도 `node.into_iter().event()`(`NodeEvent::Enter`/`Leave`)로 최상위 모듈 선언만 등록(중첩 모듈이 전역 모듈 목록·최상위 선택을 오염시키지 않게 차단). 내부 선언/연결 두 순회에서는 루트 모듈 통과 후 `FunctionDeclaration`/`TaskDeclaration`/`AlwaysConstruct`/`InitialConstruct`/`FinalConstruct`/중첩 `ModuleDeclarationAnsi`/`Nonansi`의 `Enter`~짝 `Leave` 구간만 건너뜀(`generate`는 원문 1회 유지).<br>  - SV 암시적 포트 `.clk` → 동명 넷 연결, 명시적 빈 포트 `.clk()` → 열린 단자 유지. `NamedPortConnection::Asterisk`(`.*`)는 파일 연결 완료 시까지 임시 표(인스턴스별 명시 포트명 집합 + 와일드카드 목록)로 유지해 `link_instances`에서 `UserModule` 대상의 **명시되지 않은 포트** 중 부모 동명 넷만 연결(`.clk(), .*`와 `.en(1'b0), .*`가 덮어쓰이지 않게 보장; 기존 `iter_mut` 대여 충돌 방지용 임시 목록 사용).<br>  - `RefNode::NetDeclAssignment`의 RHS가 있을 때만 `AssignEdge` 1회 추출(`wire w = expr;`).<br>  - `RefNode::GateInstantiation` (`NInput`: `and`/`nand`/`or`/`nor`/`xor`/`xnor`, 첫 단자 `Output`·나머지 `Input`; `NOutput`: `buf`/`not`, 마지막 단자 `Input`·나머지 `Output`) 파싱. `(gate_name, arity)`별 `ModuleKind::PrimitiveGate` 리프 생성: `and`/`or`/`xor`/`not`은 대응 `GateKind`, **현행 `GateKind`에 없는 `nand`/`nor`/`xnor`/`buf`는 반전을 잃지 않도록 원명 보존 + `GateKind::Other`**로 둠(P2-D에서 `Nand`/`Nor`/`Xnor`로 전환). 익명·한 문장 복수 게이트·다중 출력 `buf`/`not` 지원.<br>  - `GenvarIdentifier`·`EnumNameDeclaration`을 해당 모듈 `consts`에만 등록.<br>  - 비ANSI 포트·넷 폭을 선언 순서 양방향으로 동기화(포트 순서 유지). ANSI에서 명시적 `InterfacePortHeader`일 때만 `ansi_dir = PortDir::InOut`, `ansi_range = None` 초기화.<br>  - `eval()`을 단항 `+/-`·괄호·덧뺄셈(`i64` checked → `i32`, 전체 입력 소비 검증) 재귀 하강으로 교체(지원 밖 식은 일부 확정 금지).<br>• **`src/yosys.rs`**:<br>  - `opts.top` 검증을 임시 파일 생성·실행 전에 수행: 빈 값, 선두 `-`, 공백, 제어문자, `;`, `"`, `'`, `\` 포함 시 즉시 `bail!`. 이번 실행이 확보한 임시 파일만 정리.<br>  - 출력 JSON은 Yosys CLI `-b json -o <경로>`로 경로 인자를 분리 전달(또는 `write_json` 유지 시 Windows에서만 구분자 변환·Unix 역슬래시 보존).<br>  - 입력 경로를 `crate::verilog::collect_files(&opts.paths)?`로 확장하고 빈 결과 시 오류 보고.<br>  - 출력/입출력 포트 부분 비트 별칭: 비트를 LSB부터 순회해 연속한 외부 소유 구간마다 좌변 슬라이스(`y[hi:lo]`)와 우변 식·넷 목록을 같이 잘라 자가 참조 제거(전체 별칭·상수는 기존 유지).<br>  - `Nets`에 `used_names: HashSet<SmolStr>`를 두어 실명·포트·합성 `n<bit>`·`n<bit>_1` 연쇄 충돌까지 고유화. | ~300줄<br>(900줄) | • `tests/verilog_fixtures.rs`: `.clk` vs `.clk()` vs `.clk(), .*` vs `.en(1'b0), .*`, `wire w = a & b;`, 내장 게이트 8종(익명·다중·다중 출력, `nand`/`nor`/`xnor` 원명+`Other`), `genvar`/`enum` 비넷화, `function`/`task`/`always`/중첩 `module` 포트·넷·전역 목록 비누출, 비ANSI 양방향 폭, ANSI `InterfacePortHeader`, `eval()` 음수/괄호.<br>• `tests/yosys_netlist.rs`: 부분 비트 별칭(`y=[2,9,"1",3]`→`y[0]=a[0]`, `y[3:2]={a[1],1'b1}`), `n2`+`n2_1` 충돌 회피, `opts.top` 주입(`"top; shell"`, `"a\\b"`, `"-x"`)이 바이너리 없어도 먼저 거부되는지 검증, 디렉터리 확장 및 공백 포함 Windows 출력 경로 전달 테스트.<br>*(통합 시 `tests/schematic_layout.rs` 해시 영향 여부 오케스트레이터 확인)* |
| **Track P0-B**<br>`fix/p0-phys-flow` | `Cargo.toml`<br>`src/phys/gds.rs`<br>`src/phys/def_lef.rs`<br>`src/phys/flow.rs`<br>`src/phys/mod.rs`<br>`src/phys/hier.rs`<br>`tests/phys_gds.rs`<br>`tests/phys_def_xprobe.rs`<br>`tests/flow_runner.rs` | **스트리밍 GDSII · Zero-Copy LEF/DEF · 크로스플랫폼 Flow**<br>• **`Cargo.toml`**: `gds21 = "0.2"`를 `[dev-dependencies]`로 이동(`src/` 내 `gds21` import 0건, `cargo tree -e normal`에서 `gds21` 제거).<br>• **`src/phys/gds.rs`**:<br>  - 순수 Rust 스트리밍 GDSII 리더(`BufReader<File>`, 4B 빅엔디안 헤더, 4바이트 이상 짝수 길이·완전 페이로드·XY 8바이트 배수 검사, IBM excess-64 `real8` 디코더 `×1e6`, 요소 내 멀티 `XY` 이어붙이기·`ENDEL` 비우기·무시된 `NODE` 좌표 비오염).<br>  - `FONTS`/`GENERATIONS`/`REFLIBS`/`STRCLASS` 등 선택 메타 안전 스킵, `BGNLIB`/`BGNSTR` 0-날짜 허용, 0바이트 `STRING` 빈 라벨 처리 및 끝 `0x00` 패딩 제거, 중간 EOF·종결자 누락 오류.<br>  - `BOUNDARY`/`BOX`/`PATH`/`TEXT`는 스트리밍 중 즉시 `PhysShape` 생성(`SREF`/`AREF`만 `RawRef` 보관). 명시적 top / 미참조 후보 중 원래 요소 수 최다 셀 / 동률 순서 / 자식 우선 저장 / 순환 경로 진단 / 도달 가능 셀 한정 미정의 참조 검사 및 사용 레이어 수집(`UsedLayers`) 유지.<br>  - `AREF` 간격은 전체 벡터÷열·행 수(배열 미전개), `BOX`는 축정렬 `Rect`·회전 `Polygon`, 빈 `xy` 스킵, `TEXT`/`SREF` 위치·`AREF` 3점 검증.<br>  - `path_geom`: 중복점 제거 원선의 방향을 연장 전 계산해 음수 연장에서도 유지; `MITER_LIMIT = 2.0`(반폭 대비) 초과 시 바깥쪽 두 점의 진짜 bevel join + 안쪽 스파이크 검사.<br>  - 단위·`mag`·`angle_deg` 로드 경계 1회 검증(생략 `mag`=1.0, 명시된 비유한/비양수 값은 오류 — 기존 `0.001` 폴백 변경 명시).<br>• **`src/phys/mod.rs` & `src/phys/hier.rs`**:<br>  - 빈 자식 셀·멀리 옮긴 빈 배열이 부모 `local_bbox`를 `(0,0)`으로 오염시키거나 `hier.rs` 요약 도형에 가짜 상자를 만들지 않도록 조립·요약 경계 유무를 내부 전파(원점의 실제 점 라벨·비아는 유효 경계로 보존; 공개 구조체 리터럴 호환 유지).<br>  - `overview_scene` `span == 0.0` 가드; `invert`는 **임의 `1e-18` 기준 제거**하고 0·비유한 역변환일 때만 기존 셀 경계 조회로 폴백.<br>• **`src/phys/def_lef.rs`**:<br>  - 원문 `&'a str` 대여 + 1토큰 미리보기 zero-copy `Lexer<'a>`(`(`·`)`·`;` 따옴표·이스케이프 밖에서만 분리, UTF-8 경계 안전, `\[0\]` 유지, `#` 따옴표 밖 주석, `PROPERTYDEFINITIONS ... END PROPERTYDEFINITIONS` 블록 스킵, 항목은 `;`에서 종결해 `UNPLACED` 등이 다음 항목을 침범하지 않게 보장).<br>  - LEF `MASK`·`ITERATE`·`RECT/POLYGON ... DO nx BY ny STEP sx sy` 사본별 Aabb + 기존 `ORIGIN` 보정.<br>  - DEF `PINS` 암시적 첫 그룹 + `+ PORT`별 누적 후 다음 `PORT`/`;`에서 확정(배치-선행 `PLACED` + `POLYGON` 꼭짓점 전체 회전·이동, 넷 ID·라벨·bbox 보존).<br>  - DEF `NETS`의 `RECT ( dx1 dy1 dx2 dy2 )`(직전 점 기준 상대) vs `SPECIALNETS`의 `+ RECT`/`+ POLYGON`(레이어 포함 절대, DBU 1회 변환), 비아 뒤 방향(`N..FW`)·`DO BY STEP` 배열 소비, `NEW` 시 직전 점 초기화, `MUSTJOIN (comp pin)` 무명 엔트리 비병합(일반 동명 핀·넷 병합 유지).<br>  - `UNITS` 유한 양수 검사, `END <section>`과 최상위 `END DESIGN` 구분(`flow.rs:719` 테스트 예문에 `END DESIGN` 추가).<br>• **`src/phys/flow.rs`**:<br>  - 취소·트리 종료: 감독 스레드만 `Child` 회수. Windows는 실행 중 확인 후 `taskkill`에 `/T` `/F` `/PID` `<pid>` 개별 인자 전달(실행·종료 코드 모두 확인, 필요 시 직접 자식 `kill` + `wait`, 손자 잔존 가능 안내). Unix는 `/bin/kill`→`/usr/bin/kill`→`kill`로 `["-TERM", "-<pid>"]` 후 **그룹 신호 완료 전 리더 조기 `try_wait` 금지**로 손자까지 `KILL` 도달 보장.<br>  - `strip_verbatim`: 내부 파일 접근·빈 폴더 판정·임시 파일 정리는 원래 경로 유지; 외부 도구 인자·환경·설정에 넘기는 경로만 `Prefix::VerbatimDisk`/`VerbatimUNC` 해제(`OsStr`·루트 보존, 장치 경로·끝 공백/점 변형 금지).<br>  - `Scanner`: `loaded`·`states` 키에 `len: u64` 포함, GDS 최신 선택 **전**에 `meta.is_file()` 필터; `END DESIGN` 누락 DEF 오류는 `broken`에 기록하고 경로·mtime·len 변경 시 재시도(주석 `flow.rs:465` 정정).<br>  - `step_stage`: 구체 규칙 우선(`ioplacement`/`generatepdn`→Floorplan, `globalplacementskipio`→Place, `cts`/`resizertimingpostcts`→Cts, `fillinsertion`→Route; `*placement`가 `CustomIOPlacement` 포함).<br>  - `librelane_outputs`: 상대 경로를 단계 디렉터리 기준 해석·정규화 비교, 미지 단계도 경로 갱신, `def`/`gds` 빠진 쪽만 직전 값 유지, 미존재 파일 `canonicalize` 실패 미캐시. | ~720줄<br>(2,160줄) | • `tests/phys_gds.rs`: 기존 `gds21` 생성 테스트 전량 유지 + raw GDSII 바이트 빌더로 `FONTS`/`GENERATIONS`/`REFLIBS`/`STRCLASS`·0-날짜·빈 `STRING`·멀티 `XY`·무시 `NODE` 비오염·음수 연장 `PATH`·bevel/안쪽 스파이크·회전 `BOX`·미도달 불량 참조 허용·빈 손자/빈 배열 vs 원점 점 라벨 구분 검증.<br>• `tests/phys_def_xprobe.rs`: 따옴표 `#`·붙은 `(0 0)`·`PROPERTYDEFINITIONS`·LEF `DO STEP`/`POLYGON`·배치-선행 DEF `PINS`/`POLYGON`·`NETS RECT` vs `SPECIALNETS + RECT/+ POLYGON`/비아 방향/`DO STEP`/`MUSTJOIN`·`UNITS 0`·`END DESIGN` 누락 검증.<br>• `src/phys/flow.rs` 단위 테스트 + `tests/flow_runner.rs`: 상단 `#![cfg(unix)]` 제거, Unix 전용(`sh`/`ps`/권한)만 `#[cfg(unix)]` 분리. **Windows에서는 임시 디렉터리에 작은 `.exe` 모의 도구를 컴파일해 실행**(확장자 없는 `Command::new`는 `.cmd`를 못 찾음) — CLI·모의 실행·자식+손자 시작 확인 후 취소 종료·`loaded`/`states` 동시각 길이 변경·`*.gds` 디렉터리 건너뛰기·`A→None→다른 표기 A` 비중복 검증. |
| **Track P0-C**<br>`fix/p0-pnr-render` | `src/pnr/floorplan.rs`<br>`src/pnr/place.rs`<br>`src/render/pixel.rs`<br>`src/render/geom.rs`<br>`src/render/raster.rs`<br>`tests/pnr_place.rs`<br>`tests/pnr_floorplan.rs`<br>`tests/render_surfaces.rs` | **P&R · 렌더 수치 안정성 및 기하 정확성**<br>• **`src/pnr/floorplan.rs`**: `utilization.is_finite()` 아닐 때 `0.6` 폴백 후 `clamp(0.2, 0.85)`; `spread()` `i64` 곱셈.<br>• **`src/pnr/place.rs`**: 빈 `fp.row_ys`에서 폭 누적 좌표·실제 HPWL·step 0 `Floorplan` 프레임 1개 반환(다음 step은 1). 과밀 행 `legalize` 후 `xs[0] < fp.core_x`면 행 전체를 우측 시프트해 왼쪽 경계·비겹침 보장(폭 합 > 코어 시 오른쪽 한계 초과 불가 명시; 정상 FFD 양쪽 경계 유지).<br>• **`src/render/pixel.rs`**: 도트 좌표를 `i32`로 포화시키기 **전에** `f64` 도트 공간에서 비유한 검사 + Liang-Barsky 클리핑 완료 후 `i32` 변환(버스 방향 차분도 `f64` 선행, 원래 내림 규칙·마지막 행/열 소수 좌표 보존). `Pen::rect` 역전 좌표 정규화 + `f64` 이중 테두리 여백 검사.<br>• **`src/render/geom.rs` & `src/render/raster.rs`**: `And` 본체·`Not` 버블·`Junction` 닫힌 호의 마지막 표본을 `pts[0]`과 정확히 일치시켜 `raster.rs:132` 폐합(열린 곡선 유지, 부동소수점 잔차·중복 짧은 선분 회피). `Not` `w <= 0.0` 0나눗셈 방지. `raster.rs:52-81` `Rect` 정규화 + `x1 - x0 > 2.0 * inset && y1 - y0 > 2.0 * inset` 이중 테두리 가드. | ~100줄<br>(300줄) | • `tests/pnr_floorplan.rs`: `NaN`/`INFINITY` utilization, 큰 `die_h`+다수 핀 `spread`.<br>• `tests/pnr_place.rs`: 빈 `fp.row_ys`(step 0 프레임 1개·좌표·HPWL), 과밀 FFD에서 `x >= fp.core_x`·비겹침(정상 FFD 양쪽 경계 유지).<br>• `src/render/geom.rs` 단위 테스트: 닫힌 윤곽 `first == last`, `w == 0` `Not` 비-NaN.<br>• `tests/render_surfaces.rs`: 화면 밖을 가로지르는 고배율(`zoom = 1e8`) 대각선 교점·기울기 유지, 역전 `Rect`, 축소 `rasterize_scene` 이중 테두리 미역전 검증. |
| **Track P0-D**<br>`fix/p0-tui-xprobe` | `src/tui/app.rs`<br>`src/tui/view.rs`<br>`src/tui/live.rs`<br>`src/phys/cross_probe.rs`<br>`tests/tui_integration.rs`<br>`tests/phase4_integration.rs` | **TUI Split 크래시/오표시 · 룰러 · 안전성 · Windows 내보내기**<br>• **Split Cross-Probe (`view.rs:418,441,463`, `app.rs:989-1007`, `app.rs:812-874`)**:<br>  - `view.rs::item_lines`: `DesignRef::Instance(mod_id, id)` · `Net(mod_id, id)` · `Port(mod_id, id)` 세 분기 모두 `self.rtl().module(mod_id)`에서 조회.<br>  - `app.rs::drill_down`: `DesignRef::Instance(mod_id, id)`에서 `mod_id != self.module_id()`이면 즉시 반환해 현재 모듈 경로 보존.<br>  - `app.rs::reload`: `primary_top().is_none()`(빈 `Design`)이면 기존 설계·선택·카메라를 바꾸기 전에 오류 표시 후 반환. 유효 `reload` 시 `self.phys.is_some()`이면 새 최상위로 `self.xprobe` 재구축 + **물리 조회 키 무효화 및 오른쪽 장면 재조회**.<br>• **`draw_ruler` (`view.rs:133-142, 632-649`)**:<br>  - 해당 패인의 서피스 전달, 빈 영역 즉시 반환, `f64` Liang-Barsky로 반열린 `[0, w) × [0, h)`에 클리핑한 뒤에만 `steps` 계산(경계 교차점에 가짜 끝점 `◆` 금지, 실제 끝점·측정값 유지).<br>  - 폐기 예정이며 `ratatui-core 0.1.2`에서 diff 0셀을 내는 `set_skip(false)` 대신, 그래픽 패인의 **실제 룰러 셀에만 `set_diff_option(CellDiffOption::AlwaysUpdate)`** 적용(Kitty/Sixel 전송 원점 `(area.x, area.y)` 보호; 이동·해제 시 잔상 미잔존 및 Sixel 복원 필요 시 해당 이미지 캐시 갱신).<br>• **`app.rs` 기타 안전/Windows 가드**:<br>  - `edit_phys_layer` (L641): 물리층 갱신 유지 + 대응 장면층만 `layers.iter_mut().find(|l| l.id == layer_id)`로 안전 갱신.<br>  - `hierarchy()` (L419): 경로별 조상 `ModuleId` 집합으로 순환 가지만 중단(형제 경로 보존).<br>  - `ref_levels()` (L1209): 빈 `cells`/`top_cell` 범위 검사 + 함수 내부 3-상태 방문으로 순환 간선 건너뜀.<br>  - `file_stem` (L1174): 첫 `.` 앞 베이스명이 Windows 예약 장치명(`CON`, `PRN`, `AUX`, `NUL`, `COM1`~`COM9`, `LPT1`~`LPT9`, 대소문자 무관; `COM10` 제외)이면 `_` 접두사 부여. | ~105줄<br>(315줄) | • `tests/phase4_integration.rs`: Split에서 `u_alu` 드릴다운 후 상위 `u_dec`(패닉 방지·원본 모듈 표시·`Enter` 뒤 경로 보존), `alu_result[0]`(상위 넷 이름·끝점), `clk`(`Net op`가 아닌 `Net clk` 오표시 회귀 검출), `Port` 직접 선택 검증; 같은 뷰에서 ID 순서를 바꾼 새 설계 `reload` 후 오른쪽 선택이 새 이름을 가리키는지 검증; 고배율 룰러 즉시 렌더(실제 줌 범위 긴 선분 + 단위 수치 검사); 그래픽 패인 룰러의 실제 `Buffer::diff` 출력·전송 원점 보존·해제 후 소거 검증.<br>• `src/tui/app.rs` 단위 테스트: `ref_levels()` 순환, `file_stem` 예약어(`CON`, `aux.v`, `COM1`, `LPT9`, `COM10` 유지), 장면 사본 불일치 시 `edit_phys_layer` 검증.<br>• `tests/tui_integration.rs`: 순환 모듈 `/` 검색 종료, 빈 `Design` `reload()` 비패닉·기존 뷰 유지 검증. |

---

## 3. Search-First 결정

### 3.1 GDSII 스트리밍 리더 (`src/phys/gds.rs`)
1. **요구사항과 제약**: Rust Edition 2024, `[lints.rust] unsafe_code = "forbid"`, MIT 호환, 실전 GDSII 선택 레코드(`FONTS`/`GENERATIONS`/`REFLIBS`/`STRCLASS`)·0-날짜·빈 `STRING`·멀티 `XY` 지원, `GdsLibrary` 전체 DOM 미생성.
2. **탐색 채널**: 로컬 `Cargo.toml`/`Cargo.lock`·`gds21 0.2.0` 소스 및 실측 재현(`gds21-0.2.0/src/read.rs:36-50,170,451-461,772`, `lib.rs:189-202`), crates.io/docs.rs 웹 검색(`.codegraph/` 미존재).
3. **판정**: `gds21 0.2.0`은 실전 파일 패닉/거부로 프로덕션 Hard gate 탈락 → `[dev-dependencies]` 이동. `gdsii 0.3.0`은 `&[u8]` 슬라이스 전제로 `BufReader` 스트리밍 불가, `laykit`은 뷰어에 과대 → **자체 순수 Rust 스트리밍 리더 (`src/phys/gds.rs`) 채택(Build)**. 피크 메모리 감소 수치는 P0 병합 후 `benches/sililand_bench.rs` 실제 `load_gds` 경로에서 실측해 기록한다.

### 3.2 Windows `\\?\` Verbatim Prefix 제거 (`src/phys/flow.rs`)
- **결정**: 표준 라이브러리 `std::path::{Component, Prefix}` 15줄 헬퍼(**Build**). 외부 크레이트(`dunce`) 미추가. **외부 도구 인자·환경·설정에 넘기는 경로**에서만 `Prefix::VerbatimDisk`/`VerbatimUNC`를 풀어 `OsStr`·루트를 보존하며, 내부 파일 접근·빈 디렉터리 판정·임시 파일 정리에는 원래 경로를 유지해 장치 경로·끝 공백/점의 대상 변질을 방지한다.

---

## 4. 가드 목록 (Added Guards) & 의도적으로 뺀 항목 (Left Out, and the Result)

### Added Guards

| Guard | 일반 사용에서 발동하는 조건 | 사용자가 보는 결과 |
|---|---|---|
| `yosys.rs` `opts.top` 검증(역슬래시 포함) + 경로 분리 전달 | `--yosys --top`에 공백·`;`·따옴표·`\`·선두 `-` 등 전달, 공백 포함 Windows 출력 경로 | 명령 주입·경로 깨짐 없이 임시 파일 생성 전 즉시 오류 또는 정상 전달 (§3 보안) |
| `gds.rs` 레코드 경계·단위/배율 검증·빈 `xy`/AREF 점 수·bevel miter 2.0 | 분할 `XY`·미완성 파일·손상 `UNITS`/`MAG`·급각 `PATH` 열기 | 절단된 파일·무한 스파이크·오치수 표시 없이 오류 보고 또는 깔끔한 모서리 표시 |
| `gds.rs` 도달 가능 셀 한정 미정의 참조 검사 & 빈 자식 경계 비오염 | `--top` 지정 또는 빈 자식 셀이 포함된 PDK GDSII 열기 | 무관한 셀 때문에 열기가 실패하거나 빈 참조로 화면이 축소되지 않음 |
| `def_lef.rs` `UNITS` 유한 양수 & 최상위 `END DESIGN` 검사 | `UNITS 0` 또는 쓰기 미완료 DEF 열기 | 무한 좌표·절반짜리 화면 대신 오류를 기록하고 파일(경로·mtime·len)이 바뀔 때 다시 읽음 |
| `flow.rs` 소유 프로세스 트리 종료(Windows `taskkill` / Unix 그룹 신호) + `meta.is_file()` + 출력 디렉터리 소유 | 실행 중 `q`/`Ctrl+C`, `.gds` 이름의 하위 디렉터리 혼재, 비어 있지 않은 출력 폴더 지정 | 자신이 띄운 프로세스만 정리하고 기존 산출물 보호(§3 소유권·데이터 보호) |
| `pnr/{floorplan,place}.rs` 비유한 이용률·`i64` `spread`·빈 행·과밀 우측 시프트 | 외부 API의 비정상 이용률·빈 행·과밀 플로어플랜 | 패닉이나 좌측 이탈 없이 유효한 좌표와 비겹침 유지 |
| `render/{pixel,geom,raster}.rs` `f64` 클리핑·역전 `Rect`·`Not` `w == 0`·이중 테두리 여백 | 고배율 줌인·극축소·`w == 0` 단위 입력 | 기울기 왜곡·`i32` 오버플로·`NaN`·역전 테두리 없이 렌더링 |
| `tui/{app,view}.rs` Split 모듈 ID 조회·`drill_down` 소유자 확인·빈 `reload`·`edit_phys_layer` 안전 조회·순환 `hierarchy`/`ref_levels`·Windows 예약어 `file_stem` | Split 드릴다운 후 상위 선택, watch 빈 설계, 순환 RTL, Windows `con`/`aux` 내보내기 | 패닉·오표시(`clk`→`op`)·무한루프·Windows 장치명 쓰기 실패 방지 |
| `tui/view.rs` `draw_ruler` 뷰포트 클리핑 + 그래픽 `CellDiffOption::AlwaysUpdate` + 원점 보호 | 고배율 줌 룰러 또는 Kitty/Sixel 위 측정선 표시 | 프리즈 없이 측정선이 실제 버퍼에 출력되며 전송 원점이 유지되고 해제 시 깔끔히 사라짐 |

*(제거된 과잉 가드: `hier.rs` `invert`의 임의 `1e-18` 임계값 제거 — 0·비유한 역변환만 폴백; `def_lef.rs` 40바이트 고정 조건 제거; `draw_ruler` 폐기 예정 `set_skip(false)` 제거.)*

### Left Out, and the Result

- **Verilog `eval()`의 곱셈/나눗셈/비트연산/파라미터 치환**: 정수 `+/-`와 괄호만 수치 평가하고 나머지는 심볼릭 `BitRange::expr`로 유지한다.
- **SystemVerilog `modport` 방향 해석 및 `generate` 루프 언롤링**: 인터페이스 포트는 `InOut`, `generate` 내부는 원문 1회 추출.
- **신규 `GateKind` 추가 (`Nand`/`Nor`/`Xnor`/`Buf`)**: P0에서는 `src/ir.rs` 소유권 경계를 지켜 `PrimitiveGate(Other)` + 원명 보존으로 두고, P2-D에서 `Nand`/`Nor`/`Xnor`/`Cmp`로 승격한다.
- **GDSII 쓰기 · OASIS · `PROPATTR` UI · LEF 비직사각형 `POLYGON` 정밀 저장 · Win32 `Job Object` FFI**: 읽기 전용 스트리밍 로더, LEF `Aabb` 호환, `taskkill` + `child.kill()`(직접 자식만 종료 시 손자 잔존 가능성 1회 안내)을 유지한다.
- **P1 성능 작업(BVH 공간 인덱스, 래스터 직접 픽셀, SVG 스트리밍)**: P0에서는 스트리밍 GDS 리더와 zero-copy DEF/LEF 렉서로 재작성 중복만 제거한다.

---

## 5. 후속 Phase 인계 계약

- **→ P1.0**: `Port.net_id` 초기화 목록에 P0-A가 만든 내장 게이트 리프 포트(`net_id: None`)를 포함한다. `tests/schematic_layout.rs`의 10개 다이제스트 기준은 **P0 병합 직후**로 고정한다.
- **→ P1-B**: `src/phys/gds.rs` 스트리밍 경로와 `def_lef.rs` 렉서에서 P1-B가 `PhysShape::bbox()`, 박싱, `CellRef`, `FlatBvh`를 정합한다. `invert`는 0·비유한 폴백만 유지한다(P1에서 `1e-12` 추가 금지).
- **→ P2-B**: Windows `.exe` 모의 실행 추가 후 `FlowConfig` 리터럴 목록을 갱신한다. P0의 감독 스레드 소유권·`loaded`/`states` 길이 키·Windows 경로 변환을 P2-B가 이어받는다.
- **→ P2-C**: P0 `Lexer<'a>`가 `DIVIDERCHAR`/`BUSBITCHARS`와 백슬래시 이스케이프(`\[0\]`)를 보존하므로 P2-C가 이 토큰을 그대로 소비한다.
- **→ P2-D**: P0-A의 `nand`/`nor`/`xnor` `PrimitiveGate(Other)` 분류를 P2-D가 `src/verilog.rs` 소유권을 받아 `GateKind::{Nand, Nor, Xnor}`로 전환한다.

---

## 6. 트랙별 워커 Brief

### 6.1 P0.0 오케스트레이터 Brief (Integration Branch)
```text
Goal: Change `DesignRef::Instance(InstanceId)` to `DesignRef::Instance(ModuleId, InstanceId)` across `src/` (6 files, 11 sites) and `tests/` (14 files, 34 sites), and fix `BitRange::width` overflow using `m.abs_diff(l).checked_add(1)`.
Size: core about 30 lines (excluding test updates); stop and report if core reaches 90 lines
Don't: touch parser, renderer, or TUI behavior beyond attaching the owning parent ModuleId; add new `DesignRef` variants or helper methods
Done when:
  - Every `DesignRef::Instance` carries its owning parent `ModuleId` (not `inst.module_id`); `tests/phase2_integration.rs:91` uses `self.app.module_id()`; `tests/yosys_netlist.rs:192` checks the owning module too.
  - `tests/schematic_layout.rs:590-630` confirms scene geometry/order/labels are unchanged except for the new `ModuleId` Debug representation, updates only the 7 affected hashes, and keeps all 10 digest assertions.
  - `src/ir.rs` unit tests cover `BitRange::width` overflow (`(MAX,-1)`, `(MAX,MIN)`, equal bounds) and `is_bus` on distinct numeric bounds.
  - `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, and `cargo bench --no-run` pass.
Objections: one section in the report, with file:line evidence
```

### 6.2 Track P0-A 워커 Brief (`fix/p0-frontend`)
```text
Goal: Fix SystemVerilog/Verilog extraction bugs in `src/verilog.rs` and Yosys path/injection/aliasing/collision bugs in `src/yosys.rs` without modifying `src/ir.rs`.
Size: core about 300 lines; stop and report if new/rewritten product code reaches 900 lines
Don't: edit `src/ir.rs` or files outside `{src/verilog.rs, src/yosys.rs, tests/verilog_fixtures.rs, tests/yosys_netlist.rs}`; add full SV expression evaluation (`*`/`/`, parameter substitution), `modport` resolution, `generate` loop unrolling, or new `GateKind` variants; add persistent states, receipts, or CLI flags
Done when:
  - `verilog.rs`: `collect_files` is `pub(crate)`; top-level module registration and both inner passes skip `Function`/`Task`/`Always`/`Initial`/`Final`/nested `Module` scopes via `NodeEvent::Enter/Leave`; `.clk` connects while `.clk()` stays open; `.*` expands for `UserModule` targets using temporary link-time tables without overwriting explicitly named empty/constant ports; `NetDeclAssignment` with RHS emits `AssignEdge` once; built-in 8 gate types preserve gate names and port directions (`NInput` out-first, `NOutput` in-last; `nand`/`nor`/`xnor`/`buf` use `PrimitiveGate(Other)`); `genvar`/`enum` enter module `consts`; non-ANSI port/net widths sync in both declaration orders; ANSI `InterfacePortHeader` resets `ansi_dir = InOut` and `ansi_range = None`; `eval()` handles unary `+/-`, parens, and full-input checked `i64`->`i32`.
  - `yosys.rs`: validates `opts.top` (rejecting empty, leading `-`, whitespace, control chars, `;`, `'`, `"`, `\`) before touching temp files or spawning; separates output JSON path cleanly (or escapes Windows path without corrupting Unix backslashes); expands dirs via `verilog::collect_files`; slices only externally-owned contiguous bit spans for partial bit-aliased outputs; deduplicates colliding net names including `n<bit>_1` chains.
  - `tests/verilog_fixtures.rs`, `tests/yosys_netlist.rs`, unit tests, `cargo fmt --check`, and `cargo clippy --all-targets -- -D warnings` pass.
Objections: one section in the report, with file:line evidence
```

### 6.3 Track P0-B 워커 Brief (`fix/p0-phys-flow`)
```text
Goal: Replace `gds21` in production `src/phys/gds.rs` with a safe streaming GDSII reader, replace `Tokens` in `src/phys/def_lef.rs` with a zero-copy streaming lexer plus real-world LEF/DEF fixes, fix empty-child bounds/overview guards in `src/phys/{mod,hier}.rs`, and fix cross-platform process/path/stage handling in `src/phys/flow.rs`.
Size: core about 720 lines (checkpoint size after GDS, after DEF/LEF, and after Flow); stop and report if new/rewritten product code reaches 2,160 lines
Don't: add new runtime dependencies or `unsafe` code; edit files outside `{Cargo.toml, src/phys/gds.rs, src/phys/def_lef.rs, src/phys/flow.rs, src/phys/mod.rs, src/phys/hier.rs, tests/phys_gds.rs, tests/phys_def_xprobe.rs, tests/flow_runner.rs}`; add arbitrary `1e-18` `invert` thresholds or 40-byte lexer size assertions; break `LefMacro::pins`/`obs` or `PhysCellDef::local_bbox` types; implement GDS writing, OASIS, or Win32 Job Objects; delete or weaken existing tests (only add `END DESIGN` to `flow.rs:719` snippet)
Done when:
  - `Cargo.toml` moves `gds21` to `[dev-dependencies]`; `cargo tree -e normal` has no `gds21` path; `src/` has zero `gds21` imports.
  - `gds.rs` streams from `BufReader<File>` preserving selected top cell, reachable-only undefined ref/layer collection, cycle diagnostics, AREF steps, rotated `BOX`, multi-record `XY` (cleared on `ENDEL`/skipped `NODE`), `FONTS`/`GENERATIONS`/`REFLIBS`/`STRCLASS`/zero-date/empty `STRING`, truncated EOF error, pre-extension `path_geom` directions + 2-point bevel at `MITER_LIMIT = 2.0`, valid-at-boundary units/mag/angle, and empty-child/empty-array bounds exclusion (while keeping real origin point shapes).
  - `def_lef.rs` borrows `&'a str` per statement (`;` boundary), handles quotes/escapes/standalone `(`/`)`/`;`/`#`/UTF-8/`PROPERTYDEFINITIONS`, LEF `MASK`/`ITERATE`/`DO BY STEP`/`POLYGON` with `ORIGIN`, DEF placement-before-layer `PINS`/`POLYGON`, `NETS` relative `RECT` vs `SPECIALNETS` absolute `+ RECT`/`+ POLYGON`/via orient/`DO BY STEP`/`MUSTJOIN`, positive finite `UNITS`, and top-level `END DESIGN`.
  - `flow.rs` kills owned process trees on Windows (`taskkill /T /F /PID`, falling back to direct `child.kill` + `wait`) and Unix (group signal without reaping leader before `KILL`), strips `VerbatimDisk`/`VerbatimUNC` only on external args/env/config paths, tracks `len` + `is_file()` in `Scanner::loaded`/`states` (filtering non-files before latest GDS pick), maps LibreLane stages with specific rules first, normalizes relative `state_out.json` paths, and preserves missing `prev_def`/`prev_gds`.
  - `tests/phys_gds.rs`, `tests/phys_def_xprobe.rs`, and `tests/flow_runner.rs` (running real compiled `.exe` mock CLI/cancel/tree-kill tests on Windows too, with Unix-only `sh`/`ps` tests under `#[cfg(unix)]`) plus `cargo fmt --check` / `cargo clippy --all-targets -- -D warnings` pass.
Objections: one section in the report, with file:line evidence
```

### 6.4 Track P0-C 워커 Brief (`fix/p0-pnr-render`)
```text
Goal: Fix numerical overflow, NaN, clipping distortion, and geometry closure defects in `src/pnr/{floorplan,place}.rs` and `src/render/{pixel,geom,raster}.rs`.
Size: core about 100 lines; stop and report if new/rewritten product code reaches 300 lines
Don't: edit files outside `{src/pnr/floorplan.rs, src/pnr/place.rs, src/render/pixel.rs, src/render/geom.rs, src/render/raster.rs, tests/pnr_place.rs, tests/pnr_floorplan.rs, tests/render_surfaces.rs}`; change `Scene`/`Primitive` definitions or unrelated render surfaces; add extra fallback modes or numeric limits
Done when:
  - `pnr/floorplan.rs`: non-finite `utilization` falls back to `0.6` before `clamp(0.2, 0.85)`; `spread()` uses `i64` arithmetic.
  - `pnr/place.rs`: empty `fp.row_ys` returns width-stacked coordinates, real HPWL, and one step-0 `Floorplan` frame; overfilled FFD `legalize` guarantees `x >= fp.core_x` and non-overlap (preserving both bounds on normal FFD).
  - `render/pixel.rs`: clips segments in `f64` dot space before `i32` conversion (and bus thickness direction in `f64`), preserving floor rules and boundary decimals; `Pen::rect` normalizes inverted `min > max` and checks `f64` inset margin.
  - `render/geom.rs` & `render/raster.rs`: closed `And`/`Not`/`Junction` loops end at exact `pts[0]` (`first == last`, open curves untouched); `Not` handles `w <= 0.0` without `NaN`; `raster.rs` normalizes rect and skips double border when inset exceeds rect size.
  - Unit tests in `src/render/geom.rs` plus `tests/pnr_floorplan.rs`, `tests/pnr_place.rs`, `tests/render_surfaces.rs`, `cargo fmt --check`, and `cargo clippy --all-targets -- -D warnings` pass.
Objections: one section in the report, with file:line evidence
```

### 6.5 Track P0-D 워커 Brief (`fix/p0-tui-xprobe`)
```text
Goal: Fix Split View cross-probe panic/wrong-net display, high-zoom/graphic ruler rendering, unchecked layer indexing, cyclic hierarchy/layout recursion, empty reload panic, and Windows reserved SVG filenames in `src/tui/`.
Size: core about 105 lines; stop and report if new/rewritten product code reaches 315 lines
Don't: edit files outside `{src/tui/app.rs, src/tui/view.rs, src/tui/live.rs, src/phys/cross_probe.rs, tests/tui_integration.rs, tests/phase4_integration.rs}` (do not touch `tests/phys_def_xprobe.rs`, owned by P0-B); use deprecated `set_skip(false)` or add test-only `pub` APIs; redesign keybindings or Inspector layout; add config flags or new view states
Done when:
  - `view.rs::item_lines` looks up `Instance`/`Net`/`Port` in `self.rtl().module(mod_id)`; `app.rs::drill_down` returns early when `mod_id != self.module_id()`; Split drilldown tests verify parent `u_dec`, `alu_result[0]`, `clk` (renders `Net clk`, not `Net op`), `Enter` path preservation, and `Port` selection.
  - `app.rs::reload` rejects empty `Design` (`primary_top().is_none()`) before mutating state; on valid reload with `self.phys.is_some()`, rebuilds `self.xprobe`, invalidates the physical query key, and requeries the right pane so same-view clicks resolve new IDs.
  - `view.rs::draw_ruler` returns early on empty area, clips in `f64` to half-open viewport before stepping (no fake `◆` at viewport clip edges), applies `CellDiffOption::AlwaysUpdate` only on actual ruler cells in graphic panes while protecting the transmission origin cell `(area.x, area.y)`, and tests verify real `Buffer::diff` output, origin preservation, and clean removal after clear.
  - `app.rs`: `edit_phys_layer` safely finds scene layer by `LayerId`; `hierarchy()` stops only cyclic branches (keeping sibling paths); `ref_levels()` checks bounds and skips cycle edges via 3-state traversal inside the function; `file_stem` prefixes Windows reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`-`COM9`, `LPT1`-`LPT9`, case-insensitive before first `.`; `COM10` unchanged) with `_`.
  - Unit tests in `src/tui/app.rs` plus `tests/tui_integration.rs`, `tests/phase4_integration.rs`, `cargo fmt --check`, and `cargo clippy --all-targets -- -D warnings` pass.
Objections: one section in the report, with file:line evidence
```
