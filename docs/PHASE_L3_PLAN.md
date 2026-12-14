# `sililand` Phase L3 구현 계획서 (v2.0)

본 문서는 Phase L1(로직 콘 `B`/`F` · RTL↔Gate 비교 분할 `--compare`)과 Phase L2(VCD 파형 도크 `W` · `,`/`;` 스텝 · 회로도 실시간 신호 오버레이 `--vcd` · `fixtures/synopsys/alu_sim.vcd`) 병합 완료 후 수행하는 **Phase L3 (원클릭 내장 학습 스튜디오 `sililand lab` · 순수 인메모리 내장 픽스처 로더 · 인-TUI 레슨 피커/가이드 카드 · 동적 컨텍스트 푸터 힌트)** 병렬 실행 계획서다.  
제품 방향은 **설치 직후 저장소나 샘플 파일 없이 단 한 줄로 ASIC 풀스택을 체험하는 무마찰 학습 경험**이다 — *"`npm install -g sililand` 또는 `cargo install` 직후 어떤 작업 디렉터리에서든 `sililand lab` 한 줄만 치면 6단계 커리큘럼(RTL+VCD → RTL↔Gate 비교 → STA/SDC/SDF → StarRC SPEF RC+DEF → OASIS 테이프아웃+DRC → 풀스택 ASIC 오버레이)이 임시 파일이나 외부 `fixtures/` 디렉터리 없이 즉시 열리고, Inspector 상단 가이드 카드와 하단 동적 컨텍스트 푸터 힌트가 현재 활성 기능 키를 80×24 첫 화면에서도 잘림 없이 안내하며, 터미널을 나가지 않고 `M` 키로 레슨을 오갈 수 있게 하기"*.

- **기준 커밋**: `main` (`f7306c9` `v0.3.0` + Phase L1·L2 병합본, Rust Edition 2024, `[lints.rust] unsafe_code = "forbid"`)
- **신규 런타임 의존성**: **0건** (`Cargo.toml`·`Cargo.lock` 불변, `unsafe_code = "forbid"` 유지, 정적 `x86_64-unknown-linux-musl` / AlmaLinux 8 빌드 호환, `npm install -g sililand` / `cargo install` 단일 바이너리 독립 실행)
- **v2.0 개정 요약** (`docs/REVIEW_L3.md` 필수 7건 · 권고 4건 및 `REVIEW_L1` #12 · `REVIEW_L2` #1/#11 전수 반영):
  1. **Compare·VCD·단일 진실 공급원 정합**: Lesson 2는 `LessonPayload::Schematic(rtl)` + `options.compare = Some((gate, gate_top))`로 `App::with_surface` + `apply_options` → L1 `set_compare`를 1회만 호출(중복 `CompareMap::build` 제거), `LessonPayload::Layout.phys`를 `Box<PhysicalLayout>`로 감싸 `clippy::large_enum_variant` 차단, L2 VCD는 `crate::vcd::parse_vcd(ALU_SIM_VCD.as_bytes())?` 사용, `ViewerOptions` 변경 없이 `App::from_lab_lesson`이 `loaded.lesson.guide`를 직접 주입.
  2. **인메모리 DEF/Verilog 파서 보강**: `parse_def_with_stack` 내부 `DefError` 변환 + 셀 인덱스/`die_map` 구축, `parse_verilog_str`에 `ignore_include = true`(단일 파일 디스크 읽기 0건 계약 명시)·지역 `wildcards`·성공/실패 공용 packrat 캐시 정리·빈 모듈 오류 반환·`design.cell_lib = lib`·`design.top_modules = select_tops(&design, None)?` 대입, `phys::techmap::{from_tf, from_map}` 자유 함수 명시.
  3. **`HELP` 조건부 Lab 행**: 비-Lab `HELP`는 45행(`tests/tui_labels.rs:143` 차 `44` 무변경 유지), Lab 모드에서만 `z / Z` 뒤에 `("M", "Lab: open lesson picker")` 1행 삽입(46행, 차 `45`, 24행 `End`에서 `P`·`M`·`Search` 공존).
  4. **80×24 첫 화면 푸터 & 조건 병합**: 중복 시작 `status` 제목 제거, Lab에서 활성 힌트가 1줄을 넘으면(`Lesson 6` 등) `regions`/`layout_canvases`/`render` 공용 2줄 푸터로 줄바꿈해 모든 활성 키를 첫 화면에 노출(비-Lab 단일 줄 100% 보존), Compare 분기를 일반 Layout 분기보다 먼저 배치, 보이는 Gate 기준 `P:PG` 판정, L2 단일 `W:Wave` 재사용(P&R 제외), DRC 0건 시 `():Jump` 생략, 회로도 표시 시에만 `B/F:Cone` 표시.
  5. **콤팩트 Inspector Lab Guide 카드**: 모든 레슨의 제목(2행)·1줄 요약(1행)·Try 키 4행(키/설명 사이 공백 명시 및 `n → Enter`·`n → B/F`·`Tab → n → B/F`·`n → c` 선행 동작 반영)·`M Switch lesson`(1행)·구분선(1행)이 `80×24` Inspector 내부(`26×9..10`)에 잘림 없이 완수되도록 설계.
  6. **피커 입력 불변식**: `Some(Modal::LabPicker { ref mut cursor })`로 `*cursor` 영속 갱신, 선택 ID 복사 후 대여 종료·전환, 피커 오픈 중 모든 키 조기 반환(캔버스·레이어·종료 누수 0건), `M` 비반복 유지.
  7. **그래픽 전환 버퍼 무효화**: 새 `App` 구성 성공 후 기존 양쪽 `clear_graphics()` 호출, `(area, smooth_camera, export_dir)` 이관 및 `*self = next` 교체, `Kitty`/`Sixel` 전환 프레임에 한해 1회성 `needs_terminal_clear` 플래그로 `src/tui/mod.rs` 다음 `draw` 직전 `terminal.clear()?` 수행(Sixel·Kitty 원점 스킵 방지).
  8. **수치·문구·독립 테스트 정합**: 기존 13개 픽스처 `~69 KiB`(+ `alu_sim.vcd`, 릴리스 바이너리 증가량은 병합 후 실측), `README.md` 실행 명령(`sililand lab`, `sililand lab 1`, `sililand lab full`) 및 Lesson 6(사전 로드 오버레이) vs `sililand flow` 구분, Lesson 1(RTL 기능 자극) vs Lesson 6(게이트 공용 포트·이스케이프 넷 매칭) VCD 설명 일치, 내부 `apply_loaded_lesson(LoadedLesson)` 분리로 Track L3-B 독립 전환 검증 지원.

---

## 1. L3 목표 / 교차 계약 / 규모 예산 / 완료 조건 (Done when)

### 1.1 목표 (Goal)
1. **순수 인메모리 내장 학습 랩 레지스트리 & 6레슨 로더 (`src/lab.rs`, `src/verilog.rs`, `src/phys/{def_lef,oasis,mod}.rs`, `tests/lab_loader.rs`)**:
   - 14개 교육용 픽스처(기존 13개 **~69 KiB** — 작업 트리 `69,275 B` / Git blob `67,321 B` — + L2 `alu_sim.vcd`, 정확한 바이너리 증가량은 Wave L3.2 병합 후 실측)를 `include_str!`/`include_bytes!`로 바이너리에 정적 내장한다.
   - 14개 중 9개(현행 8개 + L2 `alu_sim.vcd` 1개)는 이미 공개 인메모리 파서를 보유하며, 나머지 5개(Verilog 2건·LEF 1건·DEF 1건·OASIS 1건)에 기존 내부 파서(`sv_parser::parse_sv_str`, `def_lef::{parse_lef,parse_def}`, `oasis::Reader`)를 감싸는 얇은 공개 함수 4개(~65줄)만 추가해 **임시 디렉터리·디스크 I/O 0건(Zero-Temp-File)**으로 6개 레슨을 파싱한다.
   - 1-based 번호(`1..=6`)와 슬러그(`rtl-sim`, `compare`, `sta`, `rc`, `tapeout`, `full`)로 조회·로드하는 정적 카탈로그(`LAB_LESSONS: [LabLesson; 6]`)와 각 레슨의 `LabGuide`(`id`, `slug`, `title`, `summary`, `try_keys` 4개) 및 `load_lesson(id) -> Result<LoadedLesson>`을 제공한다.
2. **`sililand lab` CLI · 인-TUI `Modal::LabPicker` · `M` 무중단 레슨 전환 · Inspector 가이드 카드 (`src/main.rs`, `src/tui/{mod,app,input,inspector,modals,view}.rs`, `tests/tui_lab.rs`)**:
   - `sililand lab [LESSON] [--list] [--surface <SURFACE>]` 하위 명령을 추가한다: `--list`는 6레슨 목록을 출력 후 종료 코드 `0`, `sililand lab <1..6|slug>`는 해당 레슨을 즉시 실행, 인자 없는 `sililand lab`은 Lesson 1(`rtl-sim`) 위에 `Modal::LabPicker`를 열어 `1`–`6` 또는 `j`/`k`+`Enter`로 즉시 선택(`Esc`로 Lesson 1 바로 시작)할 수 있게 한다.
   - Lab 모드(`self.lab_guide.is_some()`)에서 미사용 키 **`M`**(반복 입력 비허용)으로 `Modal::LabPicker`를 열고, 다른 레슨 선택 시 새 `App` 구성 성공 후 기존 그래픽 정리(`clear_graphics()`)·통째 교체(`*self = next`)·그래픽 전환 시 1회성 `terminal.clear()?`로 **터미널을 종료하지 않고 잔여 오버레이·이미지 아티팩트 0건으로 전환**한다.
   - Lab 모드에서 Inspector 최상단에 `80×24` 내부(`26×9..10`)에 완수되는 콤팩트 **Lab Guide 카드**(제목·1줄 요약·Try 키 4개·`M Switch lesson`)와 상단 `[Lab N/6]` 배지를 표시한다.
3. **동적 컨텍스트 푸터 힌트 & `README.md` 제로-프릭션 퀵스타트 (`src/tui/view.rs`, `src/tui/modals.rs`, `README.md`)**:
   - `src/tui/view.rs::status_line`에 현재 활성 기능에 맞춘 동적 키 힌트 6종(`M:Lab`, `V:DRC` / `():Jump`, `W:Wave  ,;:Step`, `P:PG`, `B/F:Cone`, `D:Die`)을 기존 `w:RC` / `t:Timing` / `{}:Path` / `x:Clk` 및 기존 테스트 불변식(`tui_sta.rs`, `tui_spef_rc.rs`, `tui_labels.rs`, `tui_drc.rs`)과 **충돌 0건**으로 배치하고, Lab 모드에서 1줄을 넘을 때(예: Lesson 6) 2줄 푸터로 깔끔히 줄바꿈해 첫 화면에서 모든 활성 키가 보이게 한다.
   - `README.md` Quickstart 최상단에 `sililand lab` / `sililand lab --list` / `sililand lab 1` / `sililand lab full`을 배치하고 `Features`와 `Keybindings` 표(`M`)를 갱신한다.

### 1.2 교차 단계 정렬 계약 (L1·L2·S1–S4·V1–V3 → L3 동결 기준)

| 항목 | 선행 단계 계약 | L3 적용 상세 |
|---|---|---|
| **L1 계약 (로직 콘 + RTL↔Gate 비교)** | L1이 `B`/`F` 로직 콘(`LayerId::LOGIC_CONE`), `--compare` CLI, `ViewerOptions.compare: Option<(Design, ModuleId)>`, `App::set_compare(&mut self, gate: Design, gate_top: ModuleId)`(내부에서 `CompareMap::build` 1회 호출 + `set_view(Split)`), `CompareState`, `COMPARE_LEGEND`, `is_gate_pane`을 `main`에 병합. | Lesson 2(`compare`)는 `LessonPayload::Schematic(rtl)` + `options.compare = Some((gate, gate_top))`을 반환한다(`gate_top`은 L1 규칙과 동일하게 RTL top과 이름이 같은 `UserModule`, 없으면 `gate.primary_top()` — 두 설계 모두 `alu_top`). `App::from_lab_lesson`은 `App::with_surface` 후 `apply_options`를 1회 호출해 `set_compare`를 단일 실행한다(별도 `Compare` payload나 중복 `CompareMap::build` 없음). `status_line`에서 `self.compare.is_some()` 분기를 일반 Layout 분기보다 먼저 처리해 `COMPARE_LEGEND`를 살리고, `P:PG`는 현재 **보이는** RTL/Gate 설계의 `cell_lib`로 판정한다. |
| **L2 계약 (VCD 파형 + 실시간 신호 오버레이)** | L2가 `fixtures/synopsys/alu_sim.vcd`, `src/vcd/mod.rs` 재노출 `pub fn parse_vcd<R: BufRead>(reader: R) -> Result<VcdData>`, `ViewerOptions.vcd: Option<VcdData>`, `App::set_vcd`, `W` 파형 도크 토글, `,`/`;` 스텝, `status_line`의 `W:Wave  ,;:Step  ` 힌트(P&R 제외)를 `main`에 병합. | `src/lab.rs`가 `crate::vcd::parse_vcd(ALU_SIM_VCD.as_bytes())?`를 호출해 Lesson 1(`rtl-sim`)과 Lesson 6(`full`)의 `options.vcd`에 넣는다. `alu_sim.vcd`는 외부 초기 레지스터 자극을 부여한 RTL 교육용 파형(`REVIEW_L2` #11)이므로 Lesson 1은 RTL 하위 스코프와 기능 값을, Lesson 6은 게이트 top의 공용 포트·이스케이프 넷 매칭을 검증한다. 푸터의 `W:Wave  ,;:Step  `는 L2의 기존 단일 조건(`self.vcd.is_some() && self.view_mode != ViewMode::Pnr`)을 그대로 재사용한다. |
| **`ViewerOptions` 무변경 & 단일 진실 공급원** (`src/tui/mod.rs:76-86`) | `ViewerOptions`는 `show_pg`, `sta`, `spef`, `drc` + L1 `compare` + L2 `vcd`를 보유. | **L3는 `ViewerOptions`에 필드를 추가하지 않는다.** `App::from_lab_lesson`이 `loaded.lesson.guide`를 `app.lab_guide = Some(&loaded.lesson.guide)`로 직접 설정해 배지·피커·가이드 카드·`M` 게이트가 하나의 `LabLesson` 출처를 공유하며, 기존 `ViewerOptions` 리터럴과 일반 CLI·테스트를 전혀 건드리지 않는다. |
| **기존 `status_line` 테스트 불변식** (`tests/tui_sta.rs:544-577`, `tests/tui_spef_rc.rs:317-344`, `tests/tui_labels.rs:82-99`, `tests/tui_drc.rs:302-336`) | 80×24 비-Lab 화면의 23행이 `t:Timing  {}:Path  x:Clk  hjkl:Pan`, `t:Timing  hjkl:Pan`, `w:RC  hjkl:Pan`, `w:RC  x:Clk  hjkl:Pan`, `w:RC  Tab:Pane`으로 시작해야 하며 P&R에서는 `w:RC`·`t:Timing`·`W:Wave` 부재, 상태 메시지가 최우선. | **비-Lab 모드**는 기존과 동일한 단일 1행 푸터를 유지한다. 접두 힌트에는 선택적 로드·모드 전용 키(`w:RC`, `t:Timing`/`{}:Path`/`x:Clk`, `V:DRC` + 위반 `> 0`일 때 `():Jump`, L2 `W:Wave  ,;:Step`, 보이는 `cell_lib`가 있을 때 `P:PG`)만 배치하고, 기본 씬에서도 참인 `B/F:Cone`(회로도 표시 시)과 `D:Die`(레이아웃 + `die_map` 시)는 범례 머리(`hjkl:Pan  +/-:Zoom  f:Fit  ` / `Tab:Pane  hjkl:Pan  +/-:Zoom  f:Fit  `) **바로 뒤**에 `ACCENT`로 삽입해 기존 5개 `starts_with` 단언과 상태 우선 규칙을 100% 보존한다. **Lab 모드**는 중복 시작 제목 상태를 제거하고, 활성 힌트가 폭을 넘을 때만(예: Lesson 6) 공용 2줄 푸터로 줄바꿈한다. |
| **`HELP` 모달 행 수 & 조건부 Lab 행** (`src/tui/modals.rs:19-61`, `tests/tui_labels.rs:140-145`, `tests/synopsys_tui.rs:478-492`) | V3 41행 → L1(+1, `m` 뒤 `B / F`) **42행**(차 `41`) → L2(+3, `Search` 앞 VCD 3행) **45행**(차 `44`, `P=27`, `D=34`, `T=35`, `e=36`, `z / Z=39`, `j k PgUp PgDn=40`, VCD `41..43`, `Search=44`). 50행 테스트 창 내부 48행이 상한. | **비-Lab 모드**는 정확히 **45행**(차 `44`)을 유지해 `tests/tui_labels.rs:143`을 무변경 보존한다. **Lab 모드**에서만 `z / Z`(39) 뒤·`j k PgUp PgDn` 앞에 `("M", "Lab: open lesson picker")` 1행을 조건부 삽입해 **46행**(차 `45`, `M=40`, `Search=45`, `<= 48`)으로 렌더하며, 모달 높이·`scroll.fit`·본문 모두 활성 행 슬라이스 길이로 계산한다. 24행 `End` 페이지(`[24, 46)`)에 `P(27)`·`M(40)`·`Search(45)`가 공존한다. |
| **서피스 자동 선택 규칙** (`src/tui/mod.rs:150-230`) | `resolve_surface(Auto)`: tmux 밖에서 Kitty/Sixel 지원 시 해당 그래픽 서피스, 아니면 `Box`. `resolve_pnr_surface(Auto)`: 위 결과의 `Auto`+`Box` 조합만 `HalfBlock`으로 승격. 명시적 `--surface`는 그대로 유지(미지원 Kitty/Sixel은 오류 반환). | `LabLesson.prefers_color_surface`(`false`: 레슨 1–3, `true`: 레슨 4–6)로 `resolve_lab_surface(arg, prefers_color, caps)`가 `prefers_color`일 때 `resolve_pnr_surface`, 아닐 때 `resolve_surface`를 호출한다. 헤드리스 `TerminalCaps::default()`의 `Auto`는 레슨 1–3 `Box`, 레슨 4–6 `HalfBlock`으로 전환되며, 명시적 `--surface <kind>`는 전 레슨에서 유지된다. |
| **패키지·빌드·런타임 무의존성** (`Cargo.toml:12-21`) | `fixtures/`는 크레이트 패키지에 포함, `unsafe_code = "forbid"`, 신규 크레이트 0건. | `src/lab.rs`가 컴파일 타임 `include_str!`/`include_bytes!`로 14개 픽스처(기존 13개 ~69 KiB + `alu_sim.vcd`)를 바이너리에 내장하므로 `npm install -g sililand` / `cargo install` 바이너리가 `fixtures/` 없는 임의 작업 디렉터리에서 100% 동작한다. |

### 1.3 규모 예산 (Size)
*(테스트·`README.md` 제외 새로 쓰거나 수정한 제품 코드 기준 — 트랙별 개별 중단선, 삭제분 상계 금지, 이월 금지)*

| 단계 / 트랙 | Core 추정 (`N`) | 3× 중단선 (`3 × N`) | 산정 기준 |
|---|---:|---:|---|
| **L3.0** (계약 고정 · `parse_verilog_str` · `lab.rs` 스텁) | ~140줄 | 420줄 | `src/lib.rs` (~1) + `src/verilog.rs` (`index_text`·`Sources::insert_str`·`clear_packrat_cache`·`parse_verilog_str`, ~35) + `src/lab.rs` (`LabGuide`·`LabLesson`·`LessonPayload`(2변형, `Box<PhysicalLayout>`)·`LoadedLesson`·`LAB_LESSONS[6]`·`find_lesson`·`format_lesson_list`·`load_lesson` 스텁, ~104) |
| **Track L3-A** (인메모리 LEF/DEF/OASIS 래퍼 & 6레슨 실제 내장 로더) | ~150줄 | 450줄 | `src/phys/def_lef.rs` (`parse_lef_str`·`parse_def_with_stack`+`DefError` 변환, ~22) + `src/phys/oasis.rs` (`parse_oasis_with_stack`, ~14) + `src/phys/mod.rs` (재노출, ~4) + `src/lab.rs` (14개 `include_str!`/`include_bytes!` 상수 + 6개 레슨 실제 조립 헬퍼, ~110) |
| **Track L3-B** (`sililand lab` CLI · `Modal::LabPicker` · 그래픽 버퍼 클리어 · Inspector 카드 · 2줄 Lab 푸터 · 조건부 Help) | ~320줄 | 960줄 | `src/main.rs` (`Command::Lab`·`LabArgs`·`open_lab`, ~32) + `src/tui/mod.rs` (`resolve_lab_surface`·`run_lab`·`take_terminal_clear`→`terminal.clear()`, ~22) + `src/tui/app.rs` (`lab_guide`·`lab_surface_arg`·`needs_terminal_clear`·`from_lab_lesson`·`open_lab_picker`·`apply_loaded_lesson`·`switch_lab_lesson`·푸터 헬퍼, ~85) + `src/tui/input.rs` (`LabPicker { ref mut cursor }` 조기 반환·`M` 바인딩, ~30) + `src/tui/modals.rs` (`Modal::LabPicker`·`render_lab_picker`·조건부 Lab `HELP` 행, ~55) + `src/tui/inspector.rs` (콤팩트 `lab_guide_lines`, ~24) + `src/tui/view.rs` (`[Lab N/6]` 배지·`LabPicker` 렌더·`footer_height`·동적 푸터 힌트 및 Lab 2줄 줄바꿈, ~72) |
| **Wave L3.2** (통합 E2E · 무픽스처 CWD 검증 · `README.md` · 최종 게이트) | ~15줄 | 45줄 | 병합 정합 보정 전용 *(E2E 테스트 `tests/l3_lab_e2e.rs` 및 `README.md` 갱신 별도)* |

### 1.4 완료 조건 (Done when)
1. `src/lab.rs`가 14개 교육용 픽스처(`02_alu_hier.v`, `alu_syn.vg`, `mini_stdcell.lib`, `alu_sim.vcd`, `alu_timing.rpt`, `alu.sdc`, `alu.sdf`, `alu.spef`, `alu_icc2.def`, `alu_sky130.lef`, `mini_pdk.tf`, `mini_pdk.map`, `alu_top.oas`, `alu_drc.rve`, 기존 13개 ~69 KiB + `alu_sim.vcd`)를 컴파일 타임 내장하고, **디스크 임시 파일 0건**으로 6개 레슨(`1..=6` 및 `rtl-sim`/`compare`/`sta`/`rc`/`tapeout`/`full`)을 순수 인메모리로 로드하며, 디스크 픽스처 로드 결과와 모듈·셀·넷·타이밍 경로·SPEF·DRC·VCD·교차 프로브가 일치한다. `parse_verilog_str`는 빈 입력·구문 오류를 명료한 오류로 반환하고 `ignore_include = true`로 단일 파일 디스크 읽기 0건을 보장한다.
2. `sililand lab --list`가 6레슨 번호·슬러그·제목·예시 명령(`sililand lab`, `sililand lab 1`, `sililand lab full`)을 출력하고 종료 코드 `0`으로 종료하며, `sililand lab <1..6|slug>`가 해당 레슨을 즉시 열고, 인자 없는 `sililand lab`이 Lesson 1(`rtl-sim`) 위에 `Modal::LabPicker`를 연다. 잘못된 레슨 인자는 허용 목록과 `--list` 안내를 담은 1줄 오류로 실패한다.
3. TUI Lab 모드에서 `M` 키(비반복)로 `Modal::LabPicker`를 열고 `j`/`k`/`Up`/`Down`(커서 영속 갱신, 모든 키 소비·조기 반환), `1`–`6`, `Enter`로 다른 레슨으로 전환할 때:
   - 동일 레슨 재선택은 모달만 닫고 줌·선택·스크롤을 유지한다.
   - 로드·서피스 실패 시 기존 화면을 유지하고 `status`에 오류만 표시한다.
   - 전환 성공 시 이전 양쪽 `clear_graphics()` 호출 후 `(area, smooth_camera, export_dir)`만 이관해 `*self = next`로 통째 교체하고, `Kitty`/`Sixel` 전환 프레임에서는 `needs_terminal_clear`로 다음 `draw` 직전 `terminal.clear()?`를 1회 호출해 잔여 오버레이·이미지 아티팩트 0건으로 전환한다.
   - `80×24` 첫 화면에서 Inspector 최상단 `Lab Guide` 카드(제목·1줄 요약·Try 키 4개·`M Switch lesson`까지 전부 가시)가 표시되며, 비-Lab 모드에서는 `M`이 무동작이고 Lab UI(`Lab Guide`, `[Lab N/6]`, `M` Help 행)가 전혀 나타나지 않는다.
4. `src/tui/view.rs::status_line`이 활성 기능에 따라 `M:Lab`, `V:DRC` / `():Jump`(위반 `> 0` 시), `W:Wave  ,;:Step`(L2 단일 경로, P&R 제외), `P:PG`(보이는 설계에 `cell_lib` 보유 시), `B/F:Cone`(회로도 표시 시), `D:Die`(레이아웃 + `die_map` 시)를 표시하고, Lab 모드에서 1줄을 초과할 때(Lesson 6 등) 2줄 푸터로 모든 활성 키를 80×24·120×40 첫 화면에 노출한다. 비-Lab 모드는 단일 1행 푸터와 45행 `HELP`(차 `44`)를 유지해 기존 `tui_sta.rs`·`tui_spef_rc.rs`·`tui_labels.rs`·`tui_drc.rs`·`synopsys_tui.rs`가 무변경 통과한다.
5. `fixtures/` 디렉터리가 없는 임의 작업 디렉터리(`CARGO_TARGET_TMPDIR`)에서 `sililand lab --list` 및 `sililand lab [1..=6] --surface kitty` 실행 시 내장 자산 로딩이 오류 없이 통과하고(Kitty 미지원 지점에서만 정지), `README.md` Quickstart 최상단에 `sililand lab` / `sililand lab 1` / `sililand lab full`이, `Keybindings`에 `M`이 반영된다.
6. `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, `cargo bench --locked --no-run`, `cargo test --release --locked --test phys_hier_perf -- --nocapture`가 모두 통과하며 `unsafe_code = "forbid"`와 신규 의존성 0건이 유지된다.

---

## 2. L3 병렬 실행 구조 & 기술 계약 · 충돌 선행 해소

### 2.1 전수 대조 및 기술 세부 계약

#### 0. 파서 인메모리 전수 대조표 & 무임시파일(Zero-Temp-File) 아키텍처 결정

14개 내장 파일에 대응하는 현행 코드베이스 로더를 전수 조사한 결과(크기는 현 작업 트리 기준; 기존 13개 합계 `69,275 B` / Git blob `67,321 B`):

| 내장 픽스처 | 작업 트리 크기 | 현행 코드베이스 파서 위치 | 인메모리 API 보유 여부 | L3 조치 |
|---|---:|---|---|---|
| `fixtures/synopsys/mini_stdcell.lib` | 21,823 B | `src/liberty.rs:28` | **보유 (`pub fn parse_liberty_str(&str, &str)`)** | `Arc::new`로 감싸 무변경 재사용 |
| `fixtures/synopsys/alu_timing.rpt` | 9,710 B | `src/sta/timing.rs:133` | **보유 (`pub fn parse_timing(&str, &str)`)** | 무변경 재사용 |
| `fixtures/synopsys/alu.sdc` | 1,630 B | `src/sta/sdc.rs:181` | **보유 (`pub fn parse_sdc(&str, &str)`)** | 무변경 재사용 |
| `fixtures/synopsys/alu.sdf` | 6,010 B | `src/sta/sdf.rs:187` | **보유 (`pub fn parse_sdf(&str, &str)`)** | 무변경 재사용 |
| `fixtures/synopsys/alu.spef` | 5,448 B | `src/phys/spef.rs:133` | **보유 (`pub fn parse_spef(impl BufRead)`)** (`&[u8]` 지원) | `phys/mod.rs` 재노출(선택) 후 재사용 |
| `fixtures/synopsys/alu_drc.rve` | 1,296 B | `src/phys/drc.rs:165` | **보유 (`pub fn parse_drc(&str)`)** | 무변경 재사용 |
| `fixtures/synopsys/mini_pdk.tf` | 6,657 B | `src/phys/techmap.rs:25` | **보유 (자유 함수 `pub fn phys::techmap::from_tf(&str)`)** | 무변경 재사용 |
| `fixtures/synopsys/mini_pdk.map` | 1,677 B | `src/phys/techmap.rs:117` | **보유 (자유 함수 `pub fn phys::techmap::from_map(&str)`)** | 무변경 재사용 |
| `fixtures/synopsys/alu_sim.vcd` | *(L2 병합 후 실측)* | `src/vcd/mod.rs` *(L2)* | **보유 (`pub fn crate::vcd::parse_vcd<R: BufRead>(R)`)** | `parse_vcd(ALU_SIM_VCD.as_bytes())?` 재사용 |
| `fixtures/verilog/02_alu_hier.v` | 2,112 B | `src/verilog.rs:40,70` | `sv_parser::parse_sv_str` 이미 호출 중, 공개 래퍼 부재 | **L3.0**: `parse_verilog_str` (~35줄) |
| `fixtures/synopsys/alu_syn.vg` | 4,146 B | `src/verilog.rs:40,70` | 위와 동일 (자체 완결 단일 파일, `` `include `` 0건) | 위와 동일 |
| `fixtures/layout/alu_sky130.lef` | 2,161 B | `src/phys/def_lef.rs:58` | `fn parse_lef(&str, &mut LefLibrary)` 이미 존재(비공개) | **L3-A**: `parse_lef_str` (~6줄) |
| `fixtures/synopsys/alu_icc2.def` | 5,592 B | `src/phys/def_lef.rs:281` | `fn parse_def(impl BufRead, ...) -> Result<_, DefError>`(비공개) | **L3-A**: `parse_def_with_stack` (~16줄, `DefError` 변환) |
| `fixtures/synopsys/alu_top.oas` | 1,013 B | `src/phys/oasis.rs:495-529` | `Reader::new(impl Read, &mut PdkStack).read()`(비공개) | **L3-A**: `parse_oasis_with_stack` (~14줄) |

- **결정: 임시 디렉터리(`temp_dir`)를 사용하지 않고 100% 순수 인메모리로 로드한다.**
  - 근거: (1) 14개 중 9개(L2 포함)가 이미 공개 인메모리 파서이고 나머지 5개도 내부 파서가 `&str`/`BufRead`/`Read`를 그대로 받아 얇은 래퍼 ~65줄이면 끝난다. (2) 임시 디렉터리 방식이 유발하는 Windows 파일 잠금(`ERROR_SHARING_VIOLATION`), 읽기 전용 컨테이너(`/tmp` 쓰기 불가) 실패, `Ctrl+C`/`SIGKILL` 시 잔여 임시 폴더 누수, 락/원자적 rename 보일러플레이트를 근본적으로 제거한다(`anti-defensive-build` §2). (3) `Sources::insert_str`로 가상 파일명(`"02_alu_hier.v"`, `"alu_syn.vg"`)과 개행 오프셋을 등록하고 `ignore_include = true`로 호출하면 디스크 읽기 0건으로 Inspector에 실제 `02_alu_hier.v:47` / `alu_syn.vg:16` 줄 번호를 정확히 표시한다.
  - **범위 구분**: 레슨 로딩의 무디스크 보장은 파싱·표시 경로에 적용되며, 사용자가 직접 `e`를 눌러 요청하는 SVG 내보내기(`src/tui/app.rs:1261-1281`, CWD에 `<module>.svg` 저장; 여러 레슨의 top이 `alu_top`이라 같은 디렉터리에서 재저장 시 `alu_top.svg` 덮어씀)는 기존 동작을 유지한다.

---

#### 1. L3.0 공용 계약 고정 (`src/lib.rs`, `src/verilog.rs`, `src/lab.rs`)

- **`src/verilog.rs` (`parse_verilog_str` & `Sources::insert_str`)**:
  - `fn index_text(path: &Path, text: &str) -> (Arc<Path>, Vec<usize>, usize)`와 `fn clear_packrat_cache()`(기존 `src/verilog.rs:70-77`의 빈 `parse_sv_str` 호출 추출)를 공용 내부 헬퍼로 둔다.
  - `Sources::insert_str(&mut self, path: &Path, text: &str)` 추가: `self.0.insert(path.to_path_buf(), index_text(path, text))` — 이후 `Sources::file(path)`가 `contains_key` 적중으로 `fs::read_to_string`을 호출하지 않는다.
  - `pub fn parse_verilog_str(src: &str, name: &str, lib: Option<Arc<CellLibrary>>) -> Result<Design>` 추가:
    - **문서화된 단일 파일 무디스크 계약**: `sv_parser::parse_sv_str`의 다섯째 인자 `ignore_include = true`를 전달해 `` `include `` 파일 탐색·열기를 원천 차단한다(디스크 읽기 0건).
    - 구현 절차:
      1. `let mut design = Design::default(); let mut sources = Sources::default(); let mut wildcards = Vec::new();`
      2. `let path = Path::new(name); sources.insert_str(path, src);`
      3. `let parsed = sv_parser::parse_sv_str(src, path, &HashMap::new(), &[] as &[PathBuf], true, false);`
      4. `match parsed`:
         - `Ok((tree, _))` → `extract_modules(&tree, &mut sources, &mut design.modules, &mut wildcards); drop(tree); clear_packrat_cache();`
         - `Err(err)` → `let diag = diagnostic(path, err, &mut sources); clear_packrat_cache(); bail!("{}", describe(&diag));`
      5. 빈 설계 차단(패닉 방지 — `App::with_surface`가 `primary_top().expect(...)` 호출):
         ```rust
         if design.modules.is_empty() {
             bail!("no Verilog modules could be parsed from {name}");
         }
         ```
      6. `link_instances(&mut design, &wildcards, lib.as_deref());`
      7. `design.cell_lib = lib;`
      8. **`design.top_modules = select_tops(&design, None)?;`** *(반환값을 반드시 대입해 RTL이 `ModuleId(0)` `decoder`가 아닌 `alu_top`에서 열리게 한다!)*
      9. `Ok(design)`

- **동결되는 `src/lab.rs` 공개 계약 (`src/lib.rs`에 `pub mod lab;` 추가)**:
  ```rust
  use crate::ir::Design;
  use crate::phys::{CrossProbeMap, PhysicalLayout};
  use crate::tui::ViewerOptions;

  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub struct LabGuide {
      pub id: u8,
      pub slug: &'static str,
      pub title: &'static str,
      pub summary: &'static str,
      pub try_keys: &'static [(&'static str, &'static str)],
  }

  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub struct LabLesson {
      pub guide: LabGuide,
      /// `true` for physical-layout lessons (4-6) so `--surface auto` uses `HalfBlock`
      /// instead of monochrome `Box` when Kitty/Sixel is unavailable.
      pub prefers_color_surface: bool,
  }

  /// Ready-to-launch scene domain for one lesson.
  /// Lesson 2 (`compare`) uses `Schematic(rtl)` + `options.compare = Some((gate, gate_top))`
  /// so `App::with_surface` + `apply_options` calls L1's `set_compare` once (zero duplicate
  /// `CompareMap::build`). `PhysicalLayout` is boxed to avoid `clippy::large_enum_variant`.
  pub enum LessonPayload {
      Schematic(Design),
      Layout {
          phys: Box<PhysicalLayout>,
          rtl: Option<(Design, CrossProbeMap)>,
      },
  }

  pub struct LoadedLesson {
      pub lesson: &'static LabLesson,
      pub payload: LessonPayload,
      pub options: ViewerOptions,
  }

  pub const LAB_LESSONS: [LabLesson; 6] = [ ... ];
  pub fn find_lesson(spec: &str) -> Result<&'static LabLesson>;
  pub fn format_lesson_list() -> String;
  pub fn load_lesson(id: u8) -> Result<LoadedLesson>;
  ```
  - **6개 커리큘럼 정적 테이블 (`LAB_LESSONS`, `80×24` Inspector 내부 `26×9` 완수 검증 완료)**:
    - 각 항목의 `title`은 `Lab N/6 ` 접두(8열)를 붙여도 26열에서 **정확히 2행**, `summary`는 **1행(`<= 24`열)**, `try_keys` 4개는 `format!(" {key:<7} ")` + `desc`로 **각 1행(`<= 25`열, 키와 설명 사이 공백 항상 보장)**, `M Switch lesson` 1행 + 빈 줄 1행 = 총 **9행**으로 `80×24`의 가장 좁은 Lesson 6(2줄 푸터 시 Inspector 내부 `26×9`)에서도 마지막 조작까지 100% 가시!

    | `id` | `slug` | `title` (2행 @ 26열) | `summary` (1행 @ 26열) | `prefers_color_surface` | 내장 픽스처 조합 | `try_keys` 4개 (선행 선택/포커스 포함, 각 `<= 25`열) |
    |---:|---|---|---|---:|---|---|
    | `1` | `rtl-sim` | `RTL Schematic & Live VCD` | `RTL hierarchy + VCD sim` | `false` | `02_alu_hier.v` + `alu_sim.vcd` | `("W", "Toggle wave dock")`, `(", / ;", "Step VCD time")`, `("n → B/F", "Select & cone")`, `("n → Enter", "Drill down")` |
    | `2` | `compare` | `RTL ↔ Gate-Level Compare` | `RTL vs synthesized gates` | `false` | `02_alu_hier.v` vs `alu_syn.vg` + `mini_stdcell.lib` | `("n / N", "Step & match")`, `("P", "Toggle PG pins")`, `("Tab → n → B/F", "Gate cone")`, `("v", "Cycle Split/Gate")` |
    | `3` | `sta` | `Static Timing (STA/SDC/SDF)` | `STA paths, SDC & SDF` | `false` | `alu_syn.vg` + `mini_stdcell.lib` + `alu_timing.rpt` + `alu.sdc` + `alu.sdf` | `("{ / }", "Cycle STA paths")`, `("t", "Toggle crit path")`, `("x", "Toggle clock net")`, `("P", "Toggle PG pins")` |
    | `4` | `rc` | `Parasitic RC (SPEF + DEF)` | `DEF + LEF + SPEF RC heat` | `true` | `alu_icc2.def` + `alu_sky130.lef` + `mini_pdk.tf` + `alu_syn.vg` + `mini_stdcell.lib` + `alu.spef` | `("w", "Toggle RC heat")`, `("n → c", "Select & center")`, `("D", "Toggle die / CAD")`, `("v", "Split/Layout/RTL")` |
    | `5` | `tapeout` | `OASIS Tapeout & DRC Check` | `OASIS + .map + DRC rules` | `true` | `alu_top.oas` + `mini_pdk.map` + `alu_drc.rve` | `("( / )", "Jump DRC error")`, `("V", "Toggle DRC layer")`, `("D", "Toggle die / CAD")`, `("< / >", "Step cell depth")` |
    | `6` | `full` | `Full-Stack ASIC Overlays` | `DEF+RTL+STA+RC+DRC+VCD` | `true` | `alu_icc2.def` + `alu_sky130.lef` + `mini_pdk.tf` + `alu_syn.vg` + `mini_stdcell.lib` + `alu_timing.rpt` + `alu.sdc` + `alu.sdf` + `alu.spef` + `alu_drc.rve` + `alu_sim.vcd` | `("W , ;", "Wave & time step")`, `("{ } w", "STA & RC heatmap")`, `("( ) V", "Jump/toggle DRC")`, `("P D T", "PG, die & labels")` |

  - **`find_lesson(spec: &str)`**: `spec.trim()`을 받아 `1`..=`6` 숫자 또는 대소문자 무시 슬러그로 `LAB_LESSONS`에서 직접 검색하고(별도 슬러그 목록 문자열 중복 금지), 미일치 시 허용 번호·슬러그 목록과 `sililand lab --list` 안내를 담은 1줄 오류 반환.
  - **`format_lesson_list()`**: 6개 레슨의 번호·슬러그·제목·요약과 실행 예시(`sililand lab`, `sililand lab 1`, `sililand lab full`)를 정렬된 텍스트로 반환.
  - **L3.0 `load_lesson(id)` 스텁 (Wave L3.1 독립 빌드 보장)**: `id`가 `1..=6` 범위 밖이면 즉시 `bail!`; 유효 `id`에 대해 `include_str!("../fixtures/verilog/02_alu_hier.v")`를 `parse_verilog_str`로 파싱해 `LoadedLesson { lesson: &LAB_LESSONS[usize::from(id - 1)], payload: LessonPayload::Schematic(design), options: ViewerOptions::default() }`를 반환한다.
  - **`ViewerOptions` 무변경**: `src/tui/mod.rs`, `src/main.rs`, `tests/asic_learning_lab.rs`는 L3.0에서 수정하지 않는다!

---

#### 2. Track L3-A 내장 6레슨 레지스트리 & 순수 인메모리 로더 (`src/lab.rs`, `src/phys/{def_lef,oasis,mod}.rs`, `tests/lab_loader.rs`)

- **`src/phys/def_lef.rs`**:
  - `pub fn parse_lef_str(text: &str) -> Result<LefLibrary>`: `let mut lib = LefLibrary::default(); parse_lef(text, &mut lib)?; Ok(lib)`.
  - `pub fn parse_def_with_stack(text: &str, stem: &str, lef: Option<&LefLibrary>, stack: &PdkStack) -> Result<PhysicalLayout>`:
    - 기존 `parse_def(text.as_bytes(), stem, lef, stack.clone())`는 `Result<PhysicalLayout, DefError>`를 반환하므로 내부에서 `DefError`를 `anyhow::Error`로 변환한다(`.map_err(|e| match e { DefError::Read(e) | DefError::Syntax(e) => e })?`; 기존 `read_def`의 파일 경로별 오류 문구는 유지).
    - 성공 후 각 셀의 `c.build_index()`와 `layout.build_die_map()`을 1회씩 수행해 `Ok(layout)` 반환.
- **`src/phys/oasis.rs`**:
  - `pub fn parse_oasis_with_stack(bytes: &[u8], name: &str, top: Option<&str>, stack: &PdkStack) -> Result<PhysicalLayout>`: `let mut stack = stack.clone(); let raw = Reader::new(bytes, &mut stack).read()?; build_physical_layout(raw, Path::new(name), top, stack, true, "OASIS")`.
- **`src/phys/mod.rs`**:
  - `pub use def_lef::{..., parse_def_with_stack, parse_lef_str};`
  - `pub use oasis::{..., parse_oasis_with_stack};`
  - `pub use spef::{NetParasitics, SpefSummary, load_spef, parse_spef};`
- **`src/lab.rs` (실제 6레슨 로더)**:
  - 14개 정적 내장 상수(`include_str!("../fixtures/...")` 13건 + `include_bytes!("../fixtures/synopsys/alu_top.oas")` 1건).
  - 중복 없는 소형 내부 헬퍼 5개:
    - `alu_rtl() -> Result<Design>`: `parse_verilog_str(ALU_RTL_V, "02_alu_hier.v", None)`
    - `alu_gate() -> Result<Design>`: `Arc::new(parse_liberty_str(MINI_STDCELL_LIB, "mini_stdcell.lib")?)` → `parse_verilog_str(ALU_SYN_VG, "alu_syn.vg", Some(lib))`
    - `alu_sta() -> Result<StaBundle>`: `parse_timing(ALU_TIMING_RPT, "alu_timing.rpt")` + `parse_sdc(ALU_SDC, "alu.sdc")` + `parse_sdf(ALU_SDF, "alu.sdf")`
    - `alu_def_split() -> Result<(PhysicalLayout, Design, CrossProbeMap)>`: `crate::phys::techmap::from_tf(MINI_PDK_TF)?` + `parse_lef_str(ALU_SKY130_LEF)?` + `parse_def_with_stack(ALU_ICC2_DEF, "alu_icc2", Some(&lef), &stack)?` + `alu_gate()?` + `CrossProbeMap::build(&design, top, &phys)`
    - `alu_vcd() -> Result<VcdData>`: `crate::vcd::parse_vcd(ALU_SIM_VCD.as_bytes())`
  - `load_lesson(id: u8) -> Result<LoadedLesson>` 6개 분기(`id` 범위 `1..=6` 선행 검사 후 `lesson = &LAB_LESSONS[usize::from(id - 1)]`):
    - `1` (`rtl-sim`): `LessonPayload::Schematic(alu_rtl()?)`, `options = ViewerOptions { vcd: Some(alu_vcd()?), ..ViewerOptions::default() }`
    - `2` (`compare`): `rtl = alu_rtl()?`, `gate = alu_gate()?`, `gate_top`은 `rtl`의 top 이름과 일치하는 `gate`의 `UserModule`(없으면 `gate.primary_top()`), `LessonPayload::Schematic(rtl)`, `options = ViewerOptions { compare: Some((gate, gate_top)), ..ViewerOptions::default() }`
    - `3` (`sta`): `LessonPayload::Schematic(alu_gate()?)`, `options = ViewerOptions { sta: Some(alu_sta()?), ..ViewerOptions::default() }`
    - `4` (`rc`): `(phys, design, xprobe) = alu_def_split()?`, `LessonPayload::Layout { phys: Box::new(phys), rtl: Some((design, xprobe)) }`, `options = ViewerOptions { spef: Some(parse_spef(ALU_SPEF.as_bytes())?), ..ViewerOptions::default() }`
    - `5` (`tapeout`): `stack = crate::phys::techmap::from_map(MINI_PDK_MAP)?`, `phys = parse_oasis_with_stack(ALU_TOP_OAS, "alu_top.oas", None, &stack)?`, `LessonPayload::Layout { phys: Box::new(phys), rtl: None }`, `options = ViewerOptions { drc: Some(parse_drc(ALU_DRC_RVE)?), ..ViewerOptions::default() }`
    - `6` (`full`): `(phys, design, xprobe) = alu_def_split()?`, `LessonPayload::Layout { phys: Box::new(phys), rtl: Some((design, xprobe)) }`, `options = ViewerOptions { show_pg: false, sta: Some(alu_sta()?), spef: Some(parse_spef(ALU_SPEF.as_bytes())?), drc: Some(parse_drc(ALU_DRC_RVE)?), vcd: Some(alu_vcd()?), ..ViewerOptions::default() }` *(사전 로드된 풀스택 오버레이 Split 뷰; 외부 `FlowRun`을 시작하지 않으며 `show_pg: false`로 첫 화면을 깔끔하게 두고 `P:PG` 힌트로 즉시 토글 체험)*
- **`tests/lab_loader.rs` (독립 검증)**:
  - 6개 레슨 모두 `load_lesson(1..=6)` 성공, `find_lesson` 숫자/슬러그/대소문자/공백/오류 메시지, `load_lesson(0)`/`load_lesson(7)` 거부, `format_lesson_list` 6개 항목 + `sililand lab` / `sililand lab 1` / `sililand lab full` 검증.
  - 각 레슨의 핵심 내용물과 디스크 로더 정합성 비교(`SourceSpan.file`·STA `source` 경로 차이는 구분 비교):
    - Lesson 1: RTL 4모듈(`alu_top` = `primary_top()`), 3인스턴스, 12넷 + VCD RTL 하위 스코프 매칭.
    - Lesson 2: RTL + `options.compare = Some((gate, gate_top))`(둘 다 `alu_top`), `CompareMap::build(&rtl, rtl_top, &gate, gate_top)` 양방향 매칭 대조.
    - Lesson 3: Gate 10모듈/27인스턴스/30넷 + Liberty 18셀 + STA 3경로(`-0.420`, `+1.150`, `-0.080 ns`) + SDC + SDF(11셀).
    - Lesson 4: DEF `(alu_top, 4 cells, 5 components, 14 nets, 13 layers, die_map: true)` + SPEF 12넷 + `CrossProbeMap` (`u_alu/u_add\/0` → `u_alu/u_add/0`, `alu_result\[0\]` → `alu_result`).
    - Lesson 5: OASIS `(alu_top, 5 cells, 6 components, 0 nets, 6 layers, die_map: true, 30×6 ArrayGrid)` + DRC 4규칙/4위반.
    - Lesson 6: DEF Split + STA + SPEF + DRC + VCD 동시 존재(`show_pg == false`), 게이트 top 공용 포트·이스케이프 넷 VCD 매칭 확인(RTL과 전체 매칭 수가 같을 필요 없음).
  - `parse_verilog_str` 검증: (a) 디스크에 없는 가상 파일명 `"virtual_lab.v"`로 `02_alu_hier.v` 파싱 시 `alu_top` 라인 `47` 및 `primary_top() == alu_top` 보존, (b) 빈 문자열 `""` 입력 시 오류 반환(`primary_top() == None` 설계 미생성), (c) 구문 오류 입력 시 가상 파일명·줄/열 진단 반환, (d) `` `include "nonexistent.vh" `` 포함 입력이 디스크를 열지 않고 무시됨(`ignore_include = true`).

---

#### 3. Track L3-B `sililand lab` CLI · `Modal::LabPicker` · 그래픽 클리어 · Inspector 카드 · 동적 푸터 (`src/main.rs`, `src/tui/{mod,app,input,view,inspector,modals}.rs`, `tests/tui_lab.rs`)

- **`src/main.rs`**:
  - `Command::Lab(LabArgs)` 추가:
    ```rust
    #[derive(Debug, Args)]
    struct LabArgs {
        /// Lesson number (1-6) or slug (rtl-sim, compare, sta, rc, tapeout, full); opens the picker when omitted
        #[arg(value_name = "LESSON")]
        lesson: Option<String>,

        /// Print the 6 built-in learning lessons and exit
        #[arg(long, conflicts_with = "lesson")]
        list: bool,

        /// Canvas drawing surface (`auto` picks Box for schematics and HalfBlock for physical layouts)
        #[arg(long, value_enum, default_value_t = SurfaceArg::Auto)]
        surface: SurfaceArg,
    }
    ```
  - `open_lab(args: LabArgs) -> Result<()>`:
    1. `if args.list { print!("{}", lab::format_lesson_list()); return Ok(()); }`
    2. `let (id, open_picker) = match args.lesson.as_deref() { Some(spec) => (lab::find_lesson(spec)?.guide.id, false), None => (1, true) };`
    3. `let loaded = lab::load_lesson(id)?;`
    4. `tui::run_lab(loaded, args.surface, open_picker)`

- **`src/tui/mod.rs`**:
  - `pub fn resolve_lab_surface(arg: SurfaceArg, prefers_color: bool, caps: &TerminalCaps) -> Result<Box<dyn RenderSurface>>`: `prefers_color`면 `resolve_pnr_surface(arg, caps)`, 아니면 `resolve_surface(arg, caps)`.
  - `pub fn run_lab(loaded: LoadedLesson, surface: SurfaceArg, open_picker: bool) -> Result<()>`:
    - `let caps = TerminalCaps::for_surface(surface);`
    - `let mut app = App::from_lab_lesson(loaded, caps, surface)?;`
    - `if open_picker { app.open_lab_picker(); }`
    - `run_app(app, None)`
  - **`event_loop` 그래픽 전환 버퍼 무효화** (`src/tui/mod.rs:321-323`):
    ```rust
    if redraw {
        if app.take_terminal_clear() {
            terminal.clear()?;
        }
        terminal.draw(|frame| app.render(frame))?;
    }
    ```
    - `needs_terminal_clear`는 그래픽 서피스(`Kitty`/`Sixel`)가 관련된 레슨 전환이 실제로 성공한 프레임에서만 `true`가 되어 1회 소비된다. Ratatui back buffer를 비워 Sixel·Kitty 원점 셀이 이전 프레임과 같아 전송이 생략되는 현상(`REVIEW_L3.md` §7)을 매 프레임 삭제나 새 프로토콜 계층 없이 차단한다.

- **`src/tui/app.rs`**:
  - `App` 필드 3개 추가 (`App::blank`에서 `None` / `SurfaceArg::Auto` / `false`):
    - `pub lab_guide: Option<&'static LabGuide>`
    - `lab_surface_arg: SurfaceArg`
    - `needs_terminal_clear: bool`
  - `pub(super) fn take_terminal_clear(&mut self) -> bool { std::mem::take(&mut self.needs_terminal_clear) }`
  - `pub fn from_lab_lesson(loaded: LoadedLesson, caps: TerminalCaps, surface_arg: SurfaceArg) -> Result<Self>`:
    - `let surface = super::resolve_lab_surface(surface_arg, loaded.lesson.prefers_color_surface, &caps)?;`
    - `loaded.payload` 분기(2변형):
      - `LessonPayload::Schematic(design)` → `App::with_surface(design, caps, surface)`
      - `LessonPayload::Layout { phys, rtl }` → `App::layout_with_surface(*phys, rtl, caps, surface)`
    - `app.lab_guide = Some(&loaded.lesson.guide);` *(단일 출처: `ViewerOptions` 미경유)*
    - `app.lab_surface_arg = surface_arg;`
    - `app.apply_options(loaded.options);` *(Lesson 2의 `options.compare` → L1 `set_compare` 1회 호출, Lesson 1/6의 `options.vcd` → L2 `set_vcd` 호출 포함)*
    - **중복 시작 상태 제목 미설정**: `app.status`는 비워 두어(파싱 진단이 없는 한) 80×24 첫 화면 하단 푸터가 제목으로 밀리지 않게 한다.
  - `pub fn open_lab_picker(&mut self)`: 현재 레슨의 0-based 인덱스(`usize::from(g.id - 1)`)로 `self.modal = Some(Modal::LabPicker { cursor })` 설정.
  - **내부 교체 헬퍼 `pub(super) fn apply_loaded_lesson(&mut self, loaded: LoadedLesson)` & `pub(super) fn switch_lab_lesson(&mut self, id: u8)`**:
    - `switch_lab_lesson(&mut self, id: u8)`:
      1. 이미 같은 `id`면 `self.modal = None; return;` (줌·선택·스크롤 유지, 재파싱 및 그래픽 정리 생략).
      2. `let loaded = match crate::lab::load_lesson(id) { Ok(l) => l, Err(e) => { self.status = format!("Lab load failed: {e}"); self.modal = None; return; } };`
      3. `self.apply_loaded_lesson(loaded);`
    - `apply_loaded_lesson(&mut self, loaded: LoadedLesson)`:
      1. **새 `App`을 먼저 구성**: `let mut next = match Self::from_lab_lesson(loaded, self.caps.clone(), self.lab_surface_arg) { Ok(a) => a, Err(e) => { self.status = format!("Lab load failed: {e}"); self.modal = None; return; } };` *(실패 시 기존 장면과 그래픽 유지!)*
      2. 그래픽 전환 여부 판정:
         ```rust
         let is_gfx = |k: SurfaceKind| matches!(k, SurfaceKind::Kitty | SurfaceKind::Sixel);
         let needs_clear = is_gfx(self.left.surface.kind())
             || is_gfx(self.right.surface.kind())
             || is_gfx(next.left.surface.kind())
             || is_gfx(next.right.surface.kind());
         ```
      3. 기존 양쪽 그래픽 정리: `self.left.surface.clear_graphics(); self.right.surface.clear_graphics();`
      4. 세션 환경만 이관: `next.area = self.area; next.smooth_camera = self.smooth_camera; next.export_dir = self.export_dir.clone(); next.needs_terminal_clear = needs_clear;`
      5. `*self = next; self.layout_canvases(); self.fit();`
    - **장점**: 모든 분석/오버레이/선택/도크/콘/비교/캐시 필드를 수동 초기화할 때 생기는 누수를 구조적으로 차단하며, `apply_loaded_lesson`을 통해 Track L3-B 내부 단위 테스트가 L3.0 스텁 단계에서도 `Schematic`↔`Compare`↔`Layout` 실전환과 `clear_graphics`·`needs_terminal_clear`를 직접 검증할 수 있다.
  - 푸터 힌트용 소형 헬퍼 3개 (`pub(super)`):
    - `schematic_shown(&self) -> bool`: `(self.design.is_some() || self.compare.is_some()) && (self.pane_view(false) == ViewMode::Schematic || (self.view_mode == ViewMode::Split && self.pane_view(true) == ViewMode::Schematic))`
    - `has_visible_pg_library(&self) -> bool`:
      - 보이는 RTL 회로도(`self.pane_view(false) == ViewMode::Schematic && !self.is_gate_pane(false)`)가 있고 `self.design.as_ref().and_then(|d| d.cell_lib.as_ref()).is_some_and(|l| !l.cells.is_empty())`이거나,
      - 보이는 Gate 회로도(`self.is_gate_pane(false) || (self.view_mode == ViewMode::Split && self.is_gate_pane(true))`)가 있고 `self.compare.as_ref().and_then(|c| c.design.cell_lib.as_ref()).is_some_and(|l| !l.cells.is_empty())`일 때 `true`! *(RTL 단독 뷰에서 숨은 Gate의 Liberty만으로 `P:PG`를 띄우지 않는다!)*
    - `layout_has_die_map(&self) -> bool`: `self.layout.phys.as_ref().is_some_and(|p| p.die_map.is_some())` *(중복 `scene.die_map` OR 제거)*.

- **`src/tui/modals.rs`**:
  - `Modal` 열거형에 `LabPicker { cursor: usize }` 변형 1개 추가.
  - `render_lab_picker(frame: &mut Frame, cursor: usize, active_id: Option<u8>)`:
    - `let area = centered(frame.area(), 74, 13);` (80×24 터미널에서도 여백 확보, 별도 `Scroll` 불필요).
    - 상단 6행: `LAB_LESSONS` `List` (`[1] rtl-sim   RTL Schematic & Live VCD` + 현재 레슨 `◀`, `cursor` 행 `.reversed()`).
    - 하단 3행: 강조된 레슨의 `summary` (1행, `MUTED`) + `try_keys` 키 요약 (1행, `ACCENT`).
    - 테두리 제목 `" ASIC Learning Lab "`, 하단 `" 1-6 / j k Enter: Open  Esc: Close "`.
  - **조건부 `HELP` 모달 (`render_help(frame: &mut Frame, scroll: &mut Scroll, lab_mode: bool)`)**:
    - 기존 45행 `const HELP: [(&str, &str); 45]`는 **무변경 유지** (`tests/tui_labels.rs:143`의 차 `44` 100% 보존).
    - `const LAB_HELP_ROW: (&str, &str) = ("M", "Lab: open lesson picker");`
    - `render_help`가 활성 행 목록을 구성: `lab_mode == false`이면 `HELP` 45행 그대로, `lab_mode == true`이면 `"z / Z"` 행 직후(인덱스 `40`)에 `LAB_HELP_ROW` 1행을 삽입한 **46행**(차 `45`, 최장 63열 `<= 64`, 24행 `End` `[24, 46)`에 `P(27)`·`M(40)`·`Search(45)` 공존).
    - 모달 높이(`rows.len() as u16 + 2`), `scroll.fit(rows.len(), area.height.saturating_sub(2))`, 본문 출력 모두 동일한 활성 행 슬라이스로부터 계산한다.

- **`src/tui/input.rs`**:
  - `apply_key`의 `match self.modal`에 `Some(Modal::LabPicker { ref mut cursor })` 분기 추가:
    - `KeyCode::Up | KeyCode::Char('k')`: `*cursor = cursor.saturating_sub(1); return true;`
    - `KeyCode::Down | KeyCode::Char('j')`: `*cursor = (*cursor + 1).min(crate::lab::LAB_LESSONS.len() - 1); return true;`
    - `KeyCode::Char(c @ '1'..='6')`: 선택 ID 복사 → 대여 종료 후 `self.switch_lab_lesson((c as u8) - b'0'); return true;`
    - `KeyCode::Enter`: `let id = (*cursor as u8) + 1;` 복사 → 대여 종료 후 `self.switch_lab_lesson(id); return true;`
    - `KeyCode::Esc | KeyCode::Char('M' | 'q')`: `self.modal = None; return true;`
    - `_ => return cleared;` *(피커가 열린 동안 모든 키를 소비하고 조기 반환해 캔버스 팬·레이어·종료로 절대 누수되지 않음!)*
  - `command_key`에 `KeyCode::Char('M') if self.lab_guide.is_some() => self.open_lab_picker(),` 추가 (`repeats()` 미포함 → 길게 눌러도 1회만 반응; 비-Lab 모드에서는 `false` 반환, 검색창 `Modal::Search`의 `'M'` 입력은 그대로 유지).
  - 마우스 차단(`input.rs:338`), 카메라 일괄 처리 제외(`input.rs:45`), `Ctrl+C`, `Release` 무시, 그래픽 `obscured` 플래그(`view.rs:68`)는 기존 공용 분기 그대로 재사용.

- **`src/tui/inspector.rs`**:
  - `inspector_lines`에서 `self.item_lines()` **앞**에 `if let Some(guide) = self.lab_guide { lines.extend(lab_guide_lines(guide)); }` 삽입.
  - `lab_guide_lines(g: &LabGuide) -> Vec<Line<'static>>`:
    - `heading(&format!("Lab {}/6", g.id), g.title)` (26열에서 2행)
    - `Line::from(g.summary).fg(MUTED)` (26열에서 1행)
    - `g.try_keys` 4행: `Span::styled(format!(" {key:<7} "), Style::new().fg(ACCENT).bold())` + `Span::raw(*desc)` *(키 길이가 7을 넘더라도 항상 명시적 공백 1칸 확보, 모든 행 `<= 25`열)*
    - `Span::styled(" M       ", Style::new().fg(Color::Yellow).bold())` + `Span::raw("Switch lesson")` (1행, 22열)
    - `Line::default()` (빈 구분선 1행 → 총 **9행**, 80×24 Inspector 내부 `26×9..10`에 100% 가시).

- **`src/tui/view.rs`**:
  - `render`:
    - `Some(Modal::Help) => render_help(frame, &mut self.help_scroll, self.lab_guide.is_some())`
    - `Some(Modal::LabPicker { cursor }) => render_lab_picker(frame, *cursor, self.lab_guide.map(|g| g.id))`
    - 하단 푸터: `frame.render_widget(Paragraph::new(self.footer_lines(bottom.width)), bottom);`
  - `top_line`: `if let Some(g) = self.lab_guide`, 모드 태그 바로 뒤에 `[Lab {}/6] ` (`Color::Yellow` bold) 삽입(비-Lab 시 0자 → 기존 테스트 불변). *(좁은 80열의 Lesson 6에서는 상단에 `[Lab 6/6]`·`[STA: ...]`·`[RC: ON]`이 우선 노출되며 VCD 시각은 하단 Waveform 도크 헤더에서도 즉시 확인 가능.)*
  - **공용 푸터 높이 (`footer_height(&self, width: u16) -> u16`) — `regions`·`layout_canvases`·`render` 동일 적용**:
    - **비-Lab 모드 (`self.lab_guide.is_none()`)**: 항상 `1` (기존 1행 레이아웃과 100% 동일).
    - **Lab 모드 (`self.lab_guide.is_some()`)**: 정적 활성 힌트(접두 힌트 + 범례 머리 + 뷰 동적 힌트)의 합산 폭이 `usize::from(width)`를 초과하면 `2`, 아니면 `1`. *(일시적 `self.status` 메시지에 따라 높이가 흔들리지 않도록 정적 활성 힌트 폭으로 결정! 예: Lesson 1–5 @ 80열 = 1행, Lesson 6 @ 80열 및 @ 120열 = 2행.)*
    - `regions(area)`: `Constraint::Length(self.footer_height(area.width))` 사용 → `layout_canvases()`와 `render()`가 항상 같은 `bottom` 높이를 공유.
  - **동적 컨텍스트 푸터 힌트 (`footer_lines(&self, width: u16) -> Vec<Line<'static>>`, 기존 `status_line` 확장)**:
    1. **접두(Prefix) 활성 기능 힌트** (`Vec<Span<'static>>`):
       - `self.lab_guide.is_some()` → `"M:Lab  "` (`Color::Yellow` bold)
       - `self.spef.is_some() && self.view_mode != ViewMode::Pnr` → `"w:RC  "` (`ACCENT`) *(기존)*
       - `self.sta` && `self.view_mode != ViewMode::Pnr` → `"t:Timing  "` / `"{}:Path  "` / `"x:Clk  "` (`ACCENT`) *(기존)*
       - `if let Some(drc) = &self.layout.drc && self.layout_shown()`:
         - `"V:DRC  "` (`ACCENT`)
         - `if !drc.violations.is_empty()` → `"():Jump  "` (`ACCENT`) *(0건 시 생략)*
       - `self.vcd.is_some() && self.view_mode != ViewMode::Pnr` → `"W:Wave  ,;:Step  "` (`ACCENT`) *(L2 기존 단일 힌트 재사용, 중복·P&R 노출 0건)*
       - `self.has_visible_pg_library() && self.schematic_shown()` → `"P:PG  "` (`ACCENT`)
    2. **범례 머리 + 뷰 동적 힌트 + 범례 꼬리** (Compare 분기를 일반 Layout/Split 분기 **앞**에 배치!):
       - `ViewMode::Pnr` → 기존 `PNR_LEGEND` 무변경(뷰 동적 힌트 없음).
       - `self.compare.is_some()` → L1 `COMPARE_LEGEND` 머리(`ViewMode::Split`이면 `"Tab:Pane  hjkl:Pan  +/-:Zoom  f:Fit  "`, 단독이면 `"hjkl:Pan  +/-:Zoom  f:Fit  "`) + (`if self.schematic_shown()` → `"B/F:Cone  "` `ACCENT`) + `COMPARE_LEGEND` 꼬리.
       - `ViewMode::Schematic` → `"hjkl:Pan  +/-:Zoom  f:Fit  "` + (`if self.schematic_shown()` → `"B/F:Cone  "` `ACCENT`) + `LEGEND` 꼬리.
       - `ViewMode::Layout | ViewMode::Split` → 머리(`self.flow.is_some()`이면 `"[/]:Stage  Tab:Pane  hjkl:Pan  +/-:Zoom  f:Fit  "`, 아니면 `"Tab:Pane  hjkl:Pan  +/-:Zoom  f:Fit  "`) + (`if self.schematic_shown()` → `"B/F:Cone  "` `ACCENT`) + (`if self.layout_shown() && self.layout_has_die_map()` → `"D:Die  "` `ACCENT`) + `LAYOUT_LEGEND` 꼬리.
    3. **1줄 vs 2줄 조합**:
       - `footer_height == 1` (전 비-Lab 화면 + Lab Lessons 1–5 @ 80열):
         - `[status badge]` (있으면 맨 앞) + `prefix_hints` + `legend_head` + `view_hints` + `legend_tail` — 단일 `Line` 반환 (`tests/tui_sta.rs`, `tests/tui_spef_rc.rs`, `tests/tui_labels.rs`, `tests/tui_drc.rs` 100% 보존!).
       - `footer_height == 2` (Lab Lesson 6 @ 80열 / 120열 등 활성 힌트가 1줄을 초과할 때):
         - **Line 1**: `prefix_hints` (`M:Lab  w:RC  t:Timing  {}:Path  x:Clk  V:DRC  ():Jump  W:Wave  ,;:Step  P:PG` = 76열, 80열 첫 화면에 전 접두 키 무잘림 표시!).
         - **Line 2**: `[status badge]` (있으면 맨 앞 — 범례 꼬리에 묻히지 않음!) + `view_hints` (`B/F:Cone  D:Die  `) + `legend_head` + `legend_tail`.

- **Track L3-B 독립 검증 (`src/tui/app.rs` 단위 테스트 + `tests/tui_lab.rs`)**:
  - **스텁 기반 검증 (`tests/tui_lab.rs`)**:
    - CLI `--list` / 잘못된 레슨 오류 / `--list` + `<LESSON>` 충돌 거부 / `sililand lab --help`.
    - `Modal::LabPicker` 초기 오픈, `j`/`k`/`Up`/`Down` 커서 영속 이동 및 양끝 클램프, `1`–`6` 직접 전환, `Enter` 전환, `Esc`/`M`/`q` 닫기, 피커 열린 중 미바인딩 키(`h`/`l`/`7`/`q`)가 뒷화면 팬·레이어·종료로 누수되지 않음, `M` 재오픈 시 현재 레슨 커서, `KeyEventKind::Repeat` 무시, 비-Lab `App::new`에서 `M` 무동작(빈 `status`에서 `false` 반환 + 피커/전환 없음).
    - `80×24` 첫 화면 Inspector에서 전 6개 `LAB_LESSONS`의 Lab Guide 카드 마지막 줄(`M       Switch lesson`)까지 잘림 없이 가시 + 키/설명 사이 공백 확인 + 비-Lab Inspector 부재 확인.
    - `HELP` 모달: Lab 모드 46행(차 `45`, `z / Z` 뒤 `M`, 24행 `End`에서 `P`·`M`·`Search` 공존) vs 비-Lab 모드 45행(차 `44`, `M` 부재).
    - 합성 `LoadedLesson` / 기존 디스크 픽스처 로더로 구성한 `App`으로 동적 푸터 힌트 6종 검증: Lesson 6 형태(80×24·120×40 2줄 푸터에서 12개 활성 키 전부 가시 + `status` 노출), Compare Split `COMPARE_LEGEND` 유지 + RTL 단독 시 `P:PG` 미표시, DRC 0건 시 `():Jump` 생략, P&R에서 `W:Wave`·`w:RC`·`t:Timing`·`B/F:Cone` 미표시, `Auto` 서피스 `prefers_color_surface` 분기(`Box`↔`HalfBlock`).
  - **내부 상태·그래픽 단위 테스트 (`src/tui/app.rs` `#[cfg(test)]`)**:
    - `apply_loaded_lesson`으로 `Layout(STA+SPEF+DRC+VCD)` → `Schematic(VCD)` → `Layout(DRC)` → `Compare Split` 실전환 시 이전 상태 누수 0건 검증.
    - 스파이 서피스로 다른 레슨 전환 시 양쪽 `left`/`right` `clear_graphics()` 호출 횟수 검증, 동일 ID 재선택 시 호출 0회 및 줌·선택·스크롤 보존 검증, 로드/서피스 실패 시 호출 0회 및 기존 장면 + `status` 오류 유지 검증.
    - `Kitty`/`Sixel` `GfxSurface` 전환 시 `needs_terminal_clear == true`(1회 소비 후 `false`) 및 빈 백버퍼 대조 시 `LabPicker` 뒤 Sixel/Kitty 이미지 원점 재전송 확인(`Box`/`HalfBlock` 간 전환에서는 `false`).

---

#### 4. Wave L3.2 통합 E2E 검증 · `README.md` 갱신 · 최종 게이트 (`main`, Orchestrator)

- **통합 E2E 테스트 (`tests/l3_lab_e2e.rs`)**:
  1. **전 6레슨 실전 헤드리스 렌더 & 상호작용 E2E (`120×40` · `80×24`)**:
     - `load_lesson(1..=6)` → `App::from_lab_lesson`으로 각 레슨을 열고 첫 프레임 렌더 후:
       - Lesson 1 (`rtl-sim`): `[Lab 1/6]`, `Box`, Inspector `Lab 1/6` + `M       Switch lesson`, 푸터 `M:Lab`·`W:Wave`·`,;:Step`·`B/F:Cone`, `W` 파형 도크 토글 및 `;` 타임스텝으로 RTL 신호 값 변화 확인.
       - Lesson 2 (`compare`): `[Lab 2/6]`, `Box`, Compare Split 활성(`app.compare.is_some()`), 푸터 `M:Lab`·`P:PG`·`B/F:Cone`, `n` 양방향 매칭, `P` 게이트 PG 핀 토글, `v` RTL 단독 전환 시 `P:PG` 미표시.
       - Lesson 3 (`sta`): `[Lab 3/6]`, `Box`, `[STA: 1/3 slack -0.420 ns VIOLATED]`, 푸터 `M:Lab`·`t:Timing`·`{}:Path`·`x:Clk`·`P:PG`·`B/F:Cone`, `}` 다음 경로(`+1.150 ns`) 순환.
       - Lesson 4 (`rc`): `[Lab 4/6]`, Split 뷰(`HalfBlock` 자동 선택), `[RC: ON]`, 푸터 `M:Lab`·`w:RC`·`P:PG`·`B/F:Cone`·`D:Die`, `w` RC 토글.
       - Lesson 5 (`tapeout`): `[Lab 5/6]`, Layout 뷰(`HalfBlock` 자동 선택), `DRC: 1/4`, 푸터 `M:Lab`·`V:DRC`·`():Jump`·`D:Die` (`B/F:Cone` 부재), `)` `2/4` 점프.
       - Lesson 6 (`full`): `[Lab 6/6]`, Split 뷰(`HalfBlock`, `FlowRun` 미기동), 2줄 푸터에서 `80×24`·`120×40` 모두 전 활성 힌트(`M:Lab`, `w:RC`, `t:Timing`, `{}:Path`, `x:Clk`, `V:DRC`, `():Jump`, `W:Wave`, `,;:Step`, `P:PG`, `B/F:Cone`, `D:Die`) 및 Inspector `M       Switch lesson` 무잘림 가시, 좌측 게이트 VCD 매칭 + 우측 물리 RC·STA·DRC 공존 확인.
     - **무누수 순환 전환**: 단일 `App`에서 `M`으로 `6 → 1 → 5 → 2 → 3` 및 `6 → 4` 순환:
       - `6 → 1`: STA/SPEF/DRC/Layout 모두 `None`, `Box` 복귀, VCD 커서 `0`·`playing == false`·선택 `None` 초기 상태 확인.
       - `1 → 5`: VCD 제거(`None`), `design.is_none()`, DRC 존재, `HalfBlock` 전환.
       - `5 → 2`: DRC·물리 레이아웃 제거(`None`), `compare.is_some()`, `Box` 복귀.
       - `2 → 3`: `compare.is_none()`, STA 활성.
       - `6 → 4`: STA/DRC/VCD 제거(`None`), DEF+SPEF Split 유지.
       - 동일 ID 재선택 시 줌·선택·스크롤 유지.
  2. **무픽스처(`fixtures/` 부재) 작업 디렉터리 독립 실행 검증**:
     - `Command::new(env!("CARGO_BIN_EXE_sililand")).current_dir(env!("CARGO_TARGET_TMPDIR"))`로 실행:
       - `sililand lab --list` → 종료 `0`, 6레슨 슬러그·제목·`sililand lab 1`/`sililand lab full` 출력.
       - `sililand lab --surface kitty` 및 `sililand lab <slug> --surface kitty` (6개 모두) → 외부 `fixtures/` 없이 내장 자산 로딩 완료 후 `did not report Kitty graphics support` 오류 지점에서만 정지(파일 미발견/파싱 오류 0건).
       - `sililand lab nope` → 비정상 종료 + 허용 슬러그·`--list` 안내.
- **`README.md` 갱신**:
  - `Quickstart` 최상단에 **#0 Zero-Setup Built-in Learning Studio** 배치: `sililand lab`, `sililand lab --list`, `sililand lab 1`, `sililand lab full` 구체 명령 명시(`npm install -g sililand` / `cargo install` 직후 저장소 클론 없이 즉시 실행 가능). Lesson 6(`full`)은 사전 로드된 오버레이 체험이며 외부 툴을 실행하는 `sililand flow`와 구분됨을 명확히 서술.
  - `Features`에 내장 6레슨 학습 스튜디오(`sililand lab`) 및 동적 컨텍스트 푸터 힌트 반영.
  - `Keybindings` 표에 `M` (`Lab: open lesson picker`) 행 추가(`modals.rs::HELP`와 1:1 일치, 중복 0건).
- **최종 검증 게이트 & 바이너리 크기 실측**:
  - `cargo fmt --check`
  - `cargo clippy --locked --all-targets -- -D warnings`
  - `cargo test --locked`
  - `cargo bench --locked --no-run`
  - `cargo test --release --locked --test phys_hier_perf -- --nocapture`
  - 병합 완료 후 릴리스 바이너리 크기 증가량과 `alu_sim.vcd` 실측 바이트를 완료 보고서에 기록.

---

### 2.2 파일 소유권 표 (Wave L3.1 파일 중복 = ∅)

| 단계 / 트랙 | 브랜치 | 독점 소유 파일 | 읽기 전용 참조 |
|---|---|---|---|
| **L3.0** (선행 고정) | `main` | `src/lib.rs`, `src/verilog.rs` *(`parse_verilog_str`)*, `src/lab.rs` *(계약·`LAB_LESSONS`·스텁)* | 전체 코드베이스 (병합된 L1/L2 포함) |
| **Track L3-A** (내장 6레슨 레지스트리 & 순수 인메모리 로더) | `feat/l3-lab-loader` | `src/lab.rs`, `src/phys/def_lef.rs`, `src/phys/oasis.rs`, `src/phys/mod.rs`, `tests/lab_loader.rs` | `src/verilog.rs`, `src/liberty.rs`, `src/sta/*`, `src/phys/{spef,drc,techmap,cross_probe}.rs`, `src/vcd/*` *(L2)*, `src/schematic/compare.rs` *(L1)*, `fixtures/*`, `tests/asic_learning_lab.rs` |
| **Track L3-B** (`sililand lab` CLI · 피커 · 그래픽 클리어 · 가이드 · 동적 푸터) | `feat/l3-lab-tui` | `src/main.rs`, `src/tui/mod.rs`, `src/tui/app.rs`, `src/tui/input.rs`, `src/tui/view.rs`, `src/tui/inspector.rs`, `src/tui/modals.rs`, `tests/tui_lab.rs` | `src/lab.rs`, `tests/tui_sta.rs`, `tests/tui_spef_rc.rs`, `tests/tui_drc.rs`, `tests/tui_labels.rs`, `tests/synopsys_tui.rs`, `tests/cli_validation.rs`, `tests/render_surfaces.rs` |
| **Wave L3.2** (통합 E2E · `README.md` · 게이트) | `main` | `tests/l3_lab_e2e.rs`, `README.md` *(병합 보정 시만 해당 파일 최소 수정)* | 전 트랙 병합 결과, `fixtures/*` |

- **Wave L3.1 교집합 검증**: L3-A(5파일) ∩ L3-B(8파일) = ∅ (합집합 13파일, 겹침 0건). `ViewerOptions`와 `tests/tui_labels.rs`는 L3 전 단계에서 무수정.

> **워커 위생 규칙 (전 단계 필수)**: 모든 Orchestrator와 트랙 워커는 작업 디렉터리·임시 경로·worktree 어디서도 **`rm -rf`를 절대 실행하지 않는다 (NEVER run `rm -rf`)**. 임시 경로가 필요한 테스트는 **`CARGO_TARGET_TMPDIR`**(`env!("CARGO_TARGET_TMPDIR")`)만 사용한다(`tempfile` 크레이트는 `Cargo.toml`/`Cargo.lock`에 없으므로 추가 금지).

---

### 2.3 3단계 실행 흐름

```text
[L3.0 계약 · 인메모리 Verilog 고정 (main, Orchestrator)]
  - L1(ViewerOptions.compare / set_compare / CompareMap / B·F) 및 L2(crate::vcd::parse_vcd / alu_sim.vcd / W·,·;) 심볼 확인
  - src/verilog.rs: index_text + Sources::insert_str + clear_packrat_cache + parse_verilog_str
                    (ignore_include=true, 빈 모듈 오류, wildcards, cell_lib, top_modules = select_tops)
  - src/lab.rs & src/lib.rs: LabGuide, LabLesson, LessonPayload(Schematic / Layout{phys: Box<PhysicalLayout>}),
                             LoadedLesson, LAB_LESSONS[6], find_lesson, format_lesson_list, load_lesson(스텁)
  - ViewerOptions 무변경! 게이트(fmt / clippy --locked -D warnings / test --locked / bench --no-run) 통과 후 분기
        │
        ├──▶ [Wave L3.1 / Track L3-A] feat/l3-lab-loader
        │      src/phys/{def_lef,oasis,mod}.rs (parse_lef_str, parse_def_with_stack[DefError 변환], parse_oasis_with_stack)
        │      src/lab.rs (14개 include_str!/include_bytes! + 6레슨 실제 인메모리 로더;
        │                  Lesson 2는 Schematic + options.compare, techmap::from_tf/from_map, vcd::parse_vcd)
        │      tests/lab_loader.rs (6레슨 디스크 정합성 + parse_verilog_str 경계/가상 SourceSpan 검증)
        │
        └──▶ [Wave L3.1 / Track L3-B] feat/l3-lab-tui
               src/main.rs (sililand lab [LESSON] [--list] [--surface])
               src/tui/{mod,app,input,view,inspector,modals}.rs
                 (run_lab, from_lab_lesson[lab_guide 직접 주입], apply_loaded_lesson / switch_lab_lesson,
                  clear_graphics + *self=next + 1회성 needs_terminal_clear -> terminal.clear(),
                  Modal::LabPicker{ref mut cursor} 조기 반환, M 비반복, 9행 콤팩트 Inspector Lab Guide 카드,
                  [Lab N/6] 배지, 공용 footer_height + Lab 2줄 푸터 + 동적 컨텍스트 힌트 6종, 조건부 46행 Lab HELP)
               src/tui/app.rs 단위 테스트 + tests/tui_lab.rs (CLI/피커/전환/그래픽 클리어/카드/동적 힌트/HELP 검증)
        │
        ▼ (2개 브랜치 main 순차 병합 + cargo test --locked 통과)
[Wave L3.2 통합 E2E · 무픽스처 CWD · README · 성능 게이트 (main, Orchestrator)]
  - tests/l3_lab_e2e.rs: 전 6레슨 실전 TUI 렌더/키 동작/순환 전환(6->1->5->2->3, 6->4) 무누수 + CARGO_TARGET_TMPDIR 무픽스처 CLI
  - README.md: Quickstart #0 sililand lab / lab 1 / lab full, Features, Keybindings M 갱신
  - 최종 게이트: fmt + clippy(--locked -D warnings) + test(--locked) + bench(--locked --no-run) + release phys_hier_perf
```

---

## 3. 가드·과설계 감사 반영 (Added Guards & Left Out)

### Added Guards

| Guard | 일상적 사용에서 도달하는 조건 | 사용자가 보는 결과 |
|---|---|---|
| `find_lesson` 입력 검증 및 `load_lesson` ID 범위 검사 (`src/lab.rs`) | 사용자가 `sililand lab 9`, 오타 슬러그, 공백·대문자 인자를 입력하거나 라이브러리 호출자가 `0`/`7`을 전달할 때 | 유효 입력은 즉시 열리고, 무효 입력은 `LAB_LESSONS` 기반 허용 목록과 `sililand lab --list` 안내를 담은 1줄 오류로 즉시 실패 |
| `--list`와 `<LESSON>` 상호 배타 (`conflicts_with = "lesson"`, `src/main.rs`) | 사용자가 `sililand lab 3 --list`처럼 상반된 인자를 함께 줄 때 | clap이 충돌을 즉시 알려 의도와 다른 실행을 방지 |
| `parse_verilog_str` `ignore_include = true` · 빈 모듈 거부 · packrat 캐시 정리 (`src/verilog.rs`) | 내장 단일 파일 파싱, 빈 입력/구문 오류 입력, 또는 반복 레슨 전환 시 | 디스크 파일 열기 0건, 빈 설계로 인한 `App` 패닉 차단, 160 MB 파서 캐시 누적 방지 |
| `M` 키 Lab 한정·비반복 및 `Modal::LabPicker` 조기 반환 소비 (`src/tui/input.rs`) | 일반 파일 세션에서 `M`을 누르거나, Lab에서 `M`을 길게 누르거나, 피커 열린 중 `h`/`l`/`7`/`q`를 누를 때 | 비-Lab에서 피커가 열리지 않고, Lab에서 깜빡이지 않으며, 피커 조작이 뒷화면 팬·레이어·종료로 새지 않음(검색창 `'M'` 입력은 유지) |
| 동일 레슨 재선택 조기 반환 (`src/tui/app.rs`) | `sililand lab` 직후 열린 피커에서 `Enter`/`1`로 현재 레슨을 확정할 때 | 재파싱·그래픽 정리 없이 모달만 닫아 현재 줌·선택·스크롤을 그대로 유지 |
| 새 `App` 선행 구성 실패 경로 통합 (`src/tui/app.rs`) | 레슨 전환 중 로드 또는 명시적 서피스 생성이 실패할 때 | 기존 화면·그래픽을 유지한 채 `status`에 원인만 1줄 표시하고 모달을 닫음 |
| 레슨 전환 시 양쪽 `clear_graphics()` + `*self = next` + `Kitty`/`Sixel` 1회성 `needs_terminal_clear` (`src/tui/{app,mod}.rs`) | Lab 모드에서 다른 레슨으로 전환할 때(특히 `Kitty`/`Sixel` 터미널에서 그래픽 레슨 간 전환 시) | 이전 STA/SPEF/DRC/VCD/Compare 상태가 0건 남고, Ratatui 백버퍼 무효화로 Sixel·Kitty 원점 재전송이 보장되어 피커 잔상 0건 |
| `prefers_color_surface` 자동 서피스 분기 (`src/tui/mod.rs`) | `--surface auto`로 `sililand lab` 실행 후 회로도(1–3)와 물리 레이아웃(4–6)을 오갈 때 | 명시적 `--surface`를 유지하면서, `Auto`에서는 Kitty/Sixel 미지원 시 회로도 `Box`·물리 레이아웃 `HalfBlock`으로 자동 전환 |
| Lab 전용 2줄 푸터 줄바꿈 + 조건부 46행 Lab `HELP` (`src/tui/{view,modals}.rs`) | `80×24`·`120×40`에서 Lesson 6처럼 다수 오버레이가 동시 활성일 때, 또는 비-Lab vs Lab에서 `?` 도움말을 열 때 | 비-Lab 1행 푸터·45행 `HELP`는 1글자도 변하지 않으며, Lab에서는 첫 화면에서 모든 활성 키가 무잘림 표시되고 `?`에 `M`이 함께 보임 |

### Left Out, and the Result

- **임시 디렉터리 추출/캐시 계층(`temp_dir`, 버전 캐시 디렉터리, 파일 락, 종료 시 정리 훅)**: 4개의 얇은 인메모리 파서 래퍼(~65줄)로 대체했다. 사용자가 `sililand lab`을 여러 터미널에서 동시에 실행하거나 읽기 전용 환경에서 실행해도 디스크 쓰기나 잔여 임시 파일이 생기지 않는다.
- **`ViewerOptions.lab_guide` 필드 및 `LessonPayload::Compare` 변형**: `App::from_lab_lesson`이 `loaded.lesson.guide`를 직접 설정하고 Lesson 2는 `Schematic(rtl)` + `options.compare`를 사용해 기존 `ViewerOptions` 리터럴 변경과 중복 `CompareMap::build`를 제거했다.
- **학습 진도 저장(`~/.config/sililand/progress.json`), 체크리스트/퀴즈 채점 엔진, 단계별 강제 튜토리얼 팝업**: 사용자는 6개 레슨을 원하는 순서로 자유롭게 탐색하고 Inspector의 Lab Guide 카드로 키를 바로 시도할 수 있으며, 홈 디렉터리에 설정 파일이 생성되지 않는다.
- **내장 픽스처 추출 CLI(`sililand lab --extract <dir>`) 및 사용자 정의 커스텀 레슨 매니페스트**: 요청 범위 밖이므로 제외했다. 자체 파일을 열 때는 기존 `sililand <file>` / `sililand layout`을 그대로 사용한다.
- **Lab 모드에서 `e`(SVG 내보내기) 경로 변경 또는 제한**: 기존 `e` 동작(CWD `<module>.svg` 저장)을 유지한다. 여러 레슨의 top이 `alu_top`이므로 같은 디렉터리에서 다시 내보내면 기존 `alu_top.svg`를 덮어쓴다.
- **고정 6레슨 `Modal::LabPicker` 내부 스크롤 상태(`Scroll`)**: 모달 높이가 13행 고정이라 `80×24` 터미널에서도 6개 레슨과 선택 요약이 한 화면에 모두 들어간다. 터미널 높이가 13행 미만인 극단적 크기에서는 하단 요약 행이 Ratatui 클리핑으로 잘릴 수 있다.

---

## 4. 트랙별 워커 Brief

### Brief L3.0 — Orchestrator (`main`, L1+L2 병합 완료 후 Wave L3.1 분기 전 선행 1커밋)
```text
Goal: Add single-file zero-disk-read `parse_verilog_str` to `src/verilog.rs` and freeze the `src/lab.rs` public catalog and 2-variant `LessonPayload` contract (aligned with merged L1 `ViewerOptions.compare` and L2 `crate::vcd::parse_vcd`, without modifying `ViewerOptions`) so Tracks L3-A and L3-B build and test in parallel with zero file overlap.
Size: core about 140 lines; stop and report if new/rewritten product code reaches 420 lines
Don't: add any dependency to `Cargo.toml`; add fields to `ViewerOptions`; create temp directories or read/write files on disk in `parse_verilog_str`; embed the remaining 13 fixtures yet (leave full 6-lesson loading to L3-A); modify `src/phys/*`, `src/main.rs`, `src/tui/*`, or `tests/asic_learning_lab.rs`; NEVER run `rm -rf`
Done when:
  - `src/verilog.rs` adds `index_text`, `Sources::insert_str`, `clear_packrat_cache`, and `pub fn parse_verilog_str(src: &str, name: &str, lib: Option<Arc<CellLibrary>>) -> Result<Design>` using `sv_parser::parse_sv_str(..., ignore_include = true, false)` with virtual `SourceSpan`s, local `wildcards`, packrat cache cleanup on both `Ok` and `Err`, empty-module rejection (`bail!` before `primary_top()`), `describe(&diagnostic(...))` error formatting, `design.cell_lib = lib`, and `design.top_modules = select_tops(&design, None)?`.
  - `src/lib.rs` exports `pub mod lab;`.
  - `src/lab.rs` freezes `LabGuide`, `LabLesson` (`guide`, `prefers_color_surface`), `LessonPayload` (`Schematic(Design)` and `Layout { phys: Box<PhysicalLayout>, rtl: Option<(Design, CrossProbeMap)> }`, zero `clippy::large_enum_variant`), `LoadedLesson`, `pub const LAB_LESSONS: [LabLesson; 6]` (compact titles/summaries/try_keys fitting 26×9 Inspector), `find_lesson(&str) -> Result<&'static LabLesson>`, `format_lesson_list() -> String` (showing `sililand lab`, `sililand lab 1`, `sililand lab full`), and a working stub `load_lesson(id: u8) -> Result<LoadedLesson>` that rejects IDs outside `1..=6` and parses embedded `02_alu_hier.v` in-memory for `1..=6` with `ViewerOptions::default()`.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, and `cargo bench --locked --no-run` pass.
Objections: one section in the report, with file:line evidence
```

### Brief L3-A — Track L3-A (`feat/l3-lab-loader`, 순수 인메모리 파서 래퍼 & 6레슨 내장 로더)
```text
Goal: Add thin in-memory parsers (`parse_lef_str`, `parse_def_with_stack`, `parse_oasis_with_stack`) in `src/phys/{def_lef,oasis,mod}.rs`, embed all 14 educational fixtures in `src/lab.rs` via `include_str!`/`include_bytes!`, implement all 6 curated lessons in `load_lesson(1..=6)` with zero disk I/O, and verify them in `tests/lab_loader.rs`.
Size: core about 150 lines; stop and report if new/rewritten product code reaches 450 lines
Don't: create temp files or touch `std::env::temp_dir()`; change the frozen L3.0 public types/signatures in `src/lab.rs`; build a duplicate `CompareMap` inside `src/lab.rs`; modify `src/verilog.rs`, `src/main.rs`, `src/tui/*`, `Cargo.toml`, or `README.md`; add a custom caching framework or duplicate existing parser logic; use `unsafe`; NEVER run `rm -rf`
Done when:
  - `src/phys/def_lef.rs` exports `parse_lef_str(&str) -> Result<LefLibrary>` and `parse_def_with_stack(&str, &str, Option<&LefLibrary>, &PdkStack) -> Result<PhysicalLayout>` converting `DefError` via `.map_err(|e| match e { DefError::Read(e) | DefError::Syntax(e) => e })?`, calling `build_index()` per cell and `layout.build_die_map()`, while preserving `read_def`'s file-path error messages.
  - `src/phys/oasis.rs` exports `parse_oasis_with_stack(&[u8], &str, Option<&str>, &PdkStack) -> Result<PhysicalLayout>`, reusing existing `Reader` and `build_physical_layout`.
  - `src/phys/mod.rs` re-exports `parse_lef_str`, `parse_def_with_stack`, `parse_oasis_with_stack`, and `parse_spef`.
  - `src/lab.rs` embeds all 14 fixtures (`02_alu_hier.v`, `alu_syn.vg`, `mini_stdcell.lib`, `alu_sim.vcd`, `alu_timing.rpt`, `alu.sdc`, `alu.sdf`, `alu.spef`, `alu_icc2.def`, `alu_sky130.lef`, `mini_pdk.tf`, `mini_pdk.map`, `alu_top.oas`, `alu_drc.rve`), calls `crate::phys::techmap::{from_tf, from_map}` and `crate::vcd::parse_vcd(ALU_SIM_VCD.as_bytes())?`, and implements `load_lesson(1..=6)`:
    1 (`rtl-sim`): `Schematic(alu_rtl)` + `options.vcd`
    2 (`compare`): `Schematic(alu_rtl)` + `options.compare = Some((alu_gate, gate_top))` (`gate_top` matching RTL top `UserModule` else `gate.primary_top()`)
    3 (`sta`): `Schematic(alu_gate)` + `options.sta`
    4 (`rc`): `Layout { phys: Box::new(phys), rtl: Some((alu_gate, xprobe)) }` + `options.spef`
    5 (`tapeout`): `Layout { phys: Box::new(phys), rtl: None }` + `options.drc`
    6 (`full`): `Layout { phys: Box::new(phys), rtl: Some((alu_gate, xprobe)) }` + `options { show_pg: false, sta, spef, drc, vcd }`
  - `tests/lab_loader.rs` verifies all 6 lessons match disk-loaded counts/titles/cross-probes/rules/paths/VCD matching (Lesson 1 RTL scopes vs Lesson 6 gate top ports & escaped nets), Lesson 2 `CompareMap::build` parity, invalid ID/slug errors, and `parse_verilog_str` virtual `SourceSpan` / empty-input rejection / syntax-error reporting / `ignore_include = true`.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked` pass.
Objections: one section in the report, with file:line evidence
```

### Brief L3-B — Track L3-B (`feat/l3-lab-tui`, `sililand lab` CLI · 피커 · 그래픽 클리어 · Inspector 카드 · 동적 푸터)
```text
Goal: Wire `sililand lab [LESSON] [--list] [--surface]` in `src/main.rs`, add `Modal::LabPicker` with `M` in-TUI lesson switching (with graphics `clear_graphics()` + one-shot `terminal.clear()` on Kitty/Sixel transitions), render the compact 9-row Lab Guide card in Inspector and `[Lab N/6]` badge in top bar, add dynamic context footer hints (wrapping to 2 lines in Lab mode when active hints exceed width while keeping non-Lab single-line untouched), add conditional Lab-only `M` row to `HELP`, and verify in `src/tui/app.rs` unit tests + `tests/tui_lab.rs`.
Size: core about 320 lines; stop and report if new/rewritten product code reaches 960 lines
Don't: modify `src/lab.rs`, `src/phys/*`, `src/verilog.rs`, `Cargo.toml`, `README.md`, or `tests/tui_labels.rs`; add fields to `ViewerOptions`; set a redundant long startup title in `self.status`; insert `B/F:Cone` or `D:Die` ahead of `hjkl:Pan` / `Tab:Pane` in non-Lab single-line footer; show `M` in non-Lab `HELP` or activate `M` outside Lab mode or repeat `M`; leak keys from `Modal::LabPicker` to canvas/layers/quit; manually reset individual `App` fields on lesson switch instead of `apply_loaded_lesson` (`clear_graphics()` + `*self = next`); NEVER run `rm -rf`
Done when:
  - `src/main.rs` adds `Command::Lab(LabArgs)` (`lesson: Option<String>`, `--list` with `conflicts_with = "lesson"`, `--surface`), prints `lab::format_lesson_list()` and exits 0 on `--list`, opens picker on Lesson 1 when `lesson` is omitted, and opens the chosen lesson directly when given.
  - `src/tui/mod.rs` adds `resolve_lab_surface` (`prefers_color` -> `resolve_pnr_surface`, else `resolve_surface`), `run_lab(loaded, surface, open_picker)`, and consumes `app.take_terminal_clear()` before `terminal.draw` in `event_loop` to call `terminal.clear()?`.
  - `src/tui/app.rs` adds `lab_guide`, `lab_surface_arg`, `needs_terminal_clear`, `take_terminal_clear`, `App::from_lab_lesson` (setting `app.lab_guide = Some(&loaded.lesson.guide)` directly, handling `Schematic` and boxed `Layout`, calling `apply_options` once, leaving `status` empty), `open_lab_picker`, `apply_loaded_lesson`, `switch_lab_lesson` (same-ID closes modal preserving zoom/selection/scroll; failure keeps existing scene and sets `status`; success builds `next` first, clears both old surfaces, carries over `area`/`smooth_camera`/`export_dir`, sets `needs_terminal_clear` when old or new surface is `Kitty`/`Sixel`, swaps `*self = next`, layouts & fits), and helpers `schematic_shown`, `has_visible_pg_library` (checks visible RTL/Gate designs only), `layout_has_die_map`.
  - `src/tui/modals.rs` adds `Modal::LabPicker { cursor }`, renders a fixed 74×13 centered picker modal, and updates `render_help(frame, scroll, lab_mode)` to keep non-Lab at 45 rows (unchanged `HELP`) and insert `("M", "Lab: open lesson picker")` right after `z / Z` in Lab mode (46 rows), computing modal height, `scroll.fit`, and rows from the active row slice.
  - `src/tui/input.rs` matches `Some(Modal::LabPicker { ref mut cursor })`, mutates `*cursor` in place, copies the chosen lesson ID before ending the borrow and switching, returns early on every key so nothing leaks, and binds non-repeating `M` only when `self.lab_guide.is_some()`.
  - `src/tui/inspector.rs` prepends the compact `lab_guide_lines` card (`format!(" {key:<7} ")` ensuring explicit space between key and description, fitting title + summary + 4 try_keys + `M Switch lesson` + separator in 26×9 on 80×24) when `self.lab_guide.is_some()`.
  - `src/tui/view.rs` adds `[Lab N/6]` top-bar badge in Lab mode, dispatches `LabPicker` and `render_help(..., lab_mode)`, shares `footer_height(width)` across `regions`/`layout_canvases`/`render` (1 for non-Lab; 2 in Lab only when static active hints exceed width), preserves `COMPARE_LEGEND` ahead of general Layout branch, reuses L2's single `W:Wave  ,;:Step  ` (P&R excluded), omits `():Jump` when DRC has 0 violations, checks `has_visible_pg_library()` for `P:PG`, and places `B/F:Cone` / `D:Die` without breaking any existing `tui_sta.rs`/`tui_spef_rc.rs`/`tui_labels.rs`/`tui_drc.rs` assertion.
  - Internal `src/tui/app.rs` unit tests verify `apply_loaded_lesson` multi-payload transitions, left/right `clear_graphics()` call counts, same-ID preservation, error-path non-destruction, and `Kitty`/`Sixel` `needs_terminal_clear` + cleared back-buffer origin redraw.
  - `tests/tui_lab.rs` verifies CLI `--list`/errors, `LabPicker` cursor persistence & key consumption, `M` gating/non-repeat, 80×24 full visibility of `M Switch lesson` across all 6 guide cards, all 6 dynamic footer hints (including 2-line Lesson 6 at 80×24 & 120×40, solo RTL vs Gate `P:PG`, 0-violation DRC), and both 46-row Lab Help (`P` + `M` + `Search` on 24-row `End`) and 45-row non-Lab Help.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked` pass.
Objections: one section in the report, with file:line evidence
```

### Brief Wave L3.2 — Orchestrator (`main`, Wave L3.1 전 트랙 병합 후)
```text
Goal: Merge Tracks L3-A and L3-B onto `main`, add full-stack 6-lesson + fixtureless-CWD end-to-end tests in `tests/l3_lab_e2e.rs`, update `README.md` (placing `sililand lab`, `sililand lab --list`, `sililand lab 1`, `sililand lab full` at the top of Quickstart, distinguishing Lesson 6 pre-loaded overlays from `sililand flow`, and syncing `Features` & `Keybindings`), measure the release binary delta, and pass the complete verification gate.
Size: core about 15 product code lines (merge alignment only; tests and README.md excluded); stop and report if new/rewritten product code reaches 45 lines
Don't: weaken or skip any existing test; add temp-file fallback code or new dependencies; use `tempfile` (use `CARGO_TARGET_TMPDIR`); write placeholder CLI ranges like `sililand lab 1..6` in README; duplicate keys in `README.md` `Keybindings`; NEVER run `rm -rf`
Done when:
  - `tests/l3_lab_e2e.rs` verifies:
    (a) All 6 real embedded lessons (`load_lesson(1..=6)` -> `App::from_lab_lesson`) render cleanly on `120×40` and `80×24` with expected mode, overlays, `[Lab N/6]` badge, full Inspector Lab Guide card (including `M Switch lesson`), all active dynamic footer hints (including 2-line Lesson 6), and primary interactive keys (`W`/`;`, `n`/`P`/`v`, `{}`/`t`/`x`, `w`/`D`, `)`/`V`, full-stack coexistence without `FlowRun`).
    (b) In-TUI lesson switching `6 -> 1 -> 5 -> 2 -> 3` and `6 -> 4` via `M` leaves zero leaked overlays/design/VCD/DRC/Compare state, resets VCD cursor/playing/selection on `6 -> 1`, adapts `SurfaceArg::Auto` (`Box` <-> `HalfBlock`), and preserves state on same-ID re-select.
    (c) Running `sililand lab --list`, `sililand lab --surface kitty`, `sililand lab <slug> --surface kitty` (all 6), and `sililand lab nope` from `CARGO_TARGET_TMPDIR` (no `fixtures/` directory present) exits 0 / stops only at `did not report Kitty graphics support` / reports invalid-lesson error.
  - `README.md` places `sililand lab`, `sililand lab --list`, `sililand lab 1`, `sililand lab full` at the top of `Quickstart`, distinguishes Lesson 6 pre-loaded overlays from `sililand flow`, updates `Features`, and adds `M` (`Lab: open lesson picker`) to `Keybindings` matching `src/tui/modals.rs::HELP`.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, `cargo bench --locked --no-run`, and `cargo test --release --locked --test phys_hier_perf -- --nocapture` all pass, and exact embedded VCD size + release binary delta are recorded in the completion report.
Objections: one section in the report, with file:line evidence
```

---

## 5. 기존 테스트 전수 대조표 (Zero Regression Verification Matrix)

| 테스트 파일 · 위치 | 검증 내용 | L3 보존 근거 |
|---|---|---|
| `tests/tui_sta.rs:544-597` | 80×24 하단 23행 `starts_with("t:Timing  {}:Path  x:Clk  hjkl:Pan")` 및 `starts_with("t:Timing  hjkl:Pan")`, `HELP` `pg+1..3` 순서 | 비-Lab 모드는 1행 푸터를 유지하고, `02_alu_hier.v`는 `lab_guide`/`drc`/`vcd`/`cell_lib`가 모두 `None`이며 `B/F:Cone`을 `hjkl:Pan  +/-:Zoom  f:Fit  ` **뒤**에 배치하므로 두 `starts_with` 단언 100% 보존. 비-Lab `HELP` 45행 무변경. |
| `tests/tui_spef_rc.rs:317-344,504-532` | 80×24 하단 23행 `starts_with("w:RC  hjkl:Pan")`, `starts_with("w:RC  x:Clk  hjkl:Pan")`, `starts_with("w:RC  Tab:Pane")`, P&R `w:RC` 부재, `HELP` `x+1==w` | 비-Lab 1행 푸터에서 `B/F:Cone`·`D:Die`를 `hjkl:Pan` / `Tab:Pane` 뒤에 배치하고, `P:PG`·`V:DRC`·`W:Wave`·`M:Lab`은 해당 데이터 로드 시에만 접두 출력하며 P&R에서는 제외하므로 4개 단언 모두 100% 보존. |
| `tests/tui_drc.rs:285-336,474-502` | 다중 배지·상태·0건·회로도 무동작, `HELP` `w+1==V`, `w+2==(/)`, 24행 `End` 시 `(/)`와 `Search` 공존 | 비-Lab 1행 푸터·상태 우선 규칙 및 비-Lab `HELP` 45행 무변경으로 100% 보존. |
| `tests/tui_labels.rs:82-99,128-162` & `tests/tui_smooth_camera.rs:378-405` | 상태 우선, `HELP` `D+1==T`, `T+1==e`, `P < T < Search`, **총 행 수 차 `== 44`(L2 갱신값)**, 24행 `End` 스크롤 | `M` 행을 Lab 모드에서만 조건부 삽입하므로 비-Lab `HELP`는 정확히 45행(차 `44`)으로 유지되어 `tests/tui_labels.rs` 무변경 통과(Lab 46행·차 `45`는 `tests/tui_lab.rs`에서 별도 검증). |
| `tests/synopsys_tui.rs:469-493` & `tests/tui_integration.rs:652-688` | `HELP` `m < P < e < Search`, 24행 `End` 시 `P(27)`와 `Search(last)` 공존, 120×16 Inspector 스크롤 | 비-Lab 45행(24행 `End` `[23, 45)`) 및 Lab 46행(24행 `End` `[24, 46)`) 모두 `P(27)`·`Search` 공존 및 50행 창(48행) 이내 충족. |
| `tests/cli_validation.rs:94-135,488-514,662-684,830-851` | `--help` 및 `schematic`/`pnr`/`layout`/`flow`/`export` 각 `--help`의 옵션 중복·배치 검증 | `Command::Lab`은 `Commands:` 목록에 1행만 추가하며 루트 및 타 하위 명령 플래그를 1개도 변경하지 않으므로 전 항목 무변경 통과. |
| `tests/asic_learning_lab.rs:102-399` | `fixtures/synopsys/` 12파일 + `alu_sky130.lef` 전체 정렬, `ViewerOptions` 4오버레이 공존(`show_pg: true`), OASIS+DRC SVG, 모의 `fc_shell` | L3는 `ViewerOptions`를 변경하지 않고 기존 픽스처·로더·오버레이 동작을 건드리지 않으므로 무변경 100% 통과. |
| `tests/render_surfaces.rs:1300-1443` | `Kitty`/`Sixel` 모달 가림 및 해제 후 원점 재전송 | 기존 동일 서피스 모달 복구 동작 무변경 + 그래픽 레슨 전환 시 `needs_terminal_clear`로 새 서피스 원점 재전송까지 확장 검증. |
| `tests/phys_hier_perf.rs:35-45,697-720,890-1150` | `PhysShape <= 56 B`, `CellRef <= 96 B`, `SceneItem <= 64 B`, `Primitive <= 48 B`, 104k GDS 최악 프레임 `< 33 ms`, overview `< 33 ms`, Linux `VmHWM < 250 MB` | L3는 렌더 핫패스·물리 지오메트리 구조체를 전혀 변경하지 않으므로 프레임 성능·메모리 0% 영향(내장 바이너리 증가량은 Wave L3.2에서 실측). |
