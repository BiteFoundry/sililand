# `sililand` Phase D 상세 구현 계획서 (v2.0): Learning Studio 3.0

```text
Goal: Phase C+(I/O·진행률·패키징 후속)와 병렬로 D1(Lab 9–10 확장) · D2(VCD/단면 SVG 내보내기) · D3(docs/assets 쇼케이스 자산 & README 최신화)를 신규 의존성 없이 구현한다.
Size (Core + 배선·가드 기준 — 테스트·문서·생성 자산 제외):
  - D1 (Lab 9 rv32i + Lab 10 pnr + 80×24 HUD 공존 + 1-9, 0 피커): core ~160줄 (3x 중단선 480줄)
  - D2-core (VCD 라이터 + 단면 SVG 라이터 + 레이어 필터 추출): core ~220줄 (3x 중단선 660줄)
  - D2-wire (CLI export --cross-section + sim/mod.rs VCD 이스케이프 + TUI e/팔레트/도움말/create_unique): core ~150줄 (3x 중단선 450줄)
  - D3 (docs/assets 6종 생성 및 README.md 갱신; 생성기는 tests/doc_assets.rs #[ignore]): 제품 코드 0줄 (테스트/생성기 ~200줄)
Don't:
  - 신규 Cargo 의존성 추가 금지 (기준 커밋 7e91d03 대비 git diff -- Cargo.lock 비어 있음; Cargo.toml은 Phase C+의 exclude 1줄만 허용; 0.7.0 버전 인상은 별도 릴리스 커밋으로 분리)
  - unsafe 코드 금지 ([lints.rust] unsafe_code = "forbid")
  - 기존 공개 구조체(Design, Module, Instance, Net, VcdData, VcdSignal, SignalSeries, LogicVal, CrossSection, CrossSpan, StackLayer, ViewerOptions, LabGuide, LabMission, LabLesson, LessonPayload, LoadedLesson, DieMap)의 외부 필드·기존 함수 시그니처 파괴 금지
    (단, 공개 enum MissionGoal은 #[non_exhaustive]가 아니므로 신규 5개 변형 추가를 0.7.0 minor 변경으로 명시한다, RD01)
  - 재실행 가능한 로컬 파일 저장(SVG/VCD)에 임시 파일·원자적 rename·락·영수증·확인 모달 추가 금지 (기존 파일 덮어쓰기 방지는 신규 두 TUI 출력의 File::create_new 번호 부여만 적용, FD10)
  - 요구되지 않은 길이/개수/크기 상한, 비활성 플래그, 단위/SDF 지연 신호 전파 애니메이션(§5 Left Out) 추가 금지
  - 기존 키바인딩 및 Save view as <module>.svg 도움말 위치(T + 1) 파괴 금지
  - Wave 1에서 타 트랙 독점 파일 편집 금지 (§1 소유표 준수)
Done when:
  - 각 Wave 1 브랜치 독립 게이트(cargo fmt --check / cargo clippy --locked --all-targets -- -D warnings / cargo test --locked) 통과
  - Wave 2 통합 후: fmt / clippy / cargo test --locked / cargo bench --locked --no-run / cargo build --release --locked / cargo package --locked --list(SPEC·계획·검수 0개, docs/assets 10개) / cargo package --locked 통과
  - 10개 Lab 레슨이 120×40·80×24에서 로드·렌더·반응형 미션 완료([4/4])하고, 외부 fixtureless 디렉터리에서 CLI --list/슬러그 로딩 및 빌드된 headless 테스트 바이너리 실행이 통과(FD02)
  - Sandbox·VCD 저장 결과가 원본 파일을 덮어쓰지 않고 parse_vcd로 왕복 일치하며, export --cross-section(Dark/Light/Plotter, --layers, --drc, .svg.gz) 및 TUI e/팔레트가 동작
  - docs/assets/ 신규 6종이 실제 sililand 출력으로 생성·커밋되고, README.md의 모든 docs/assets/ 링크가 존재·비어 있지 않으며, C4/C5/D1/D2 변경 문구가 모두 반영됨(FCP06, RD07)
Objections: 본 문서 §5(Added Guards / Left Out / For the Owner) 및 §6(Codex 검수 반영 추적표 FD01–FD13, RD01–RD07, FCP05–FCP06, RCP02) 참조
```

- **문서 버전**: **v2.0** (Codex `gpt-6.3-astra` `xhigh` 독립 검수 필수 13건 + 보완 7건 + 짝 계획서 교차 3건 전건 반영 완료)
- **독립 검수 보고서**: [REVIEW_D_LEARNING_V3.md](file:///C:/Users/user/source/sililand/docs/REVIEW_D_LEARNING_V3.md) (검수 대상 v1.0 blob `b724df43`)
- **짝 계획서 (병렬 진행)**: [PHASE_C_PLUS_IO_PLAN.md](file:///C:/Users/user/source/sililand/docs/PHASE_C_PLUS_IO_PLAN.md)
- **기준 커밋**: `main` `7e91d03` (`v0.6.0`, Rust Edition 2024, `rustc 1.99.1`, `unsafe_code = "forbid"`, 기존 테스트 72개 스위트 871 passed / 0 failed / 9 ignored)
- **목표 릴리스**: Phase D + Phase C+ 통합 후 **`v0.7.0`**

---

## 0. Search-First 요약

- **요구 & 하드 제약**: 순수 Rust(`unsafe_code = "forbid"`), Windows/macOS/Linux(`musl`) 오프라인 동작, 신규 Cargo 의존성 0개, 기존 `Scene`/`VcdData`/`CrossSection`/`LabGuide` 계약 유지.
- **탐색 채널**: 저장소 루트 `.codegraph/` 미존재 → CodeGraph 생략. `git grep` 및 직접 읽기로 `Cargo.toml`, `Cargo.lock`, `src/`, `fixtures/`, `tests/`, `README.md`를 전수 확인. 내부 유틸과 기존 의존성으로 전 항목이 해결되므로 외부 레지스트리/웹 검색은 생략.
- **결정(Reuse / Wrap / Build)**:
  - **다중 파일 인메모리 Verilog 파싱 (`D1`)**: [src/verilog.rs:176-210](file:///C:/Users/user/source/sililand/src/verilog.rs#L176-L210)의 `parse_str_meta`를 `&[(&str, &str)]` 슬라이스로 **확장(Wrap)** — 파일명별 `SourceSpan`과 줄 번호를 디스크 로딩과 1:1 유지.
  - **Lab 9·10 데이터 (`D1`)**: [04_rv32i_mini](file:///C:/Users/user/source/sililand/fixtures/verilog/04_rv32i_mini)(4개 파일, 6.7 KB, 사용자 모듈 11개 + BlackBox 2개)와 이미 내장된 `ALU_SYN_VG` + `MINI_STDCELL_LIB`(`alu_gate()`, 셀 인스턴스 27 + assign 1 = 28셀, 배선 대상 28넷)를 **재사용(Reuse)**.
  - **VCD 라이터 (`D2`)**: 자식 모듈 `src/vcd/writer.rs`에서 부모의 비공개 `LogicVal::bit_char`([src/vcd/mod.rs:346](file:///C:/Users/user/source/sililand/src/vcd/mod.rs#L346), 가시성 변경 불필요, `FD07`)를 직접 재사용해 **직접 구현(Build)**.
  - **단면 SVG 라이터 (`D2`)**: [src/export/svg.rs](file:///C:/Users/user/source/sililand/src/export/svg.rs)의 `background`(108), `ink`(436), `Num1`(962), `Hex`(991), `TextPaint`(1050), `Escaped`(1063) — 튜플 구조체 4개의 **타입과 모든 필드**를 `pub(super)`로 승격(`FD07`, `FCP05`)해 **재사용(Reuse)**, [src/phys/hier.rs:143](file:///C:/Users/user/source/sililand/src/phys/hier.rs#L143) `export_scene`의 레이어 필터를 `PhysicalLayout::filter_layers`로 **추출·재사용**.
  - **쇼케이스 PNG/SVG (`D3`)**: `Cargo.lock:2713-2723`에 기본 활성화된 `tiny-skia = "0.12"`(`png-format`)의 `IntSize`/`Pixmap::from_vec`/`encode_png()`를 **재사용(Reuse)**(`rasterize_scene` 출력은 불투명 `a == 255`, [src/render/raster.rs:85-92](file:///C:/Users/user/source/sililand/src/render/raster.rs#L85-L92)). TUI 화면은 `tests/doc_assets.rs` 내부의 결정론적 `ratatui::Buffer → SVG` 헬퍼로 **생성(Build)**.

---

## 1. Phase D + Phase C+ 병렬 실행 매트릭스 (Wave 1 → Merge → Wave 2, FD01 · FD05 · FD12 · FCP05)

Wave 1의 3개 브랜치는 총 33개 파일(12 + 8 + 13)의 소유권 교집합이 **공집합**이며, 각자 독립적으로 `cargo fmt --check` · `cargo clippy --locked --all-targets -- -D warnings` · `cargo test --locked`를 통과한다.

| 시점 | 트랙 | 브랜치 | 독점 소유 파일 | 비고 |
|---|---|---|---|---|
| **Wave 1** | **C4+C5+C6** *(짝 계획서)* | `feat/c-plus-io` | `src/io.rs`, `src/verilog/fast.rs`, `src/liberty.rs`, `src/phys/{def_lef,gds,oasis,spef}.rs`, `src/vcd/parser.rs`, `src/tui/loading.rs`, `src/main.rs`(import 정리·export 2곳·104행 주석·표시 예상 바이트), `Cargo.toml`(`exclude` 1줄), `tests/gzip_io.rs` *(12개)* | `MaybeGzFile` enum 무변경; `CountingFile` `pub(crate)` |
| **Wave 1** | **D2-core** | `feat/d2-export-core` | `src/vcd/writer.rs`(신규), `src/vcd/mod.rs`, `src/export/cross_section.rs`(신규), `src/export/svg.rs`(2함수 + 4튜플 구조체·필드 `pub(super)`), `src/export/mod.rs`, `src/phys/hier.rs`(`filter_layers` 추출), `tests/vcd_writer.rs`(신규), `tests/cross_section_svg.rs`(신규) *(8개)* | `vcd/parser.rs`·`sim/mod.rs`·`main.rs` 미편집 |
| **Wave 1** | **D1** | `feat/d1-lab-10` | `src/verilog.rs`, `src/lab.rs`, `src/tui/app/{mod,navigation,tests}.rs`, `src/tui/{pnr_session,view,modals,input}.rs`, `tests/{lab_loader,tui_lab,l3_lab_e2e,a3_palette_lab}.rs` *(13개)* | `modals.rs`는 `render_lab_picker` 1줄만 |
| **통합** | **Merge** | `main` | `C4+C5+C6 → D2-core → D1` 순서 병합 | 파일 겹침 0건 |
| **Wave 2** | **D2-wire + D3** | `feat/d-wire-assets` | `src/main.rs`(`Lab` 주석 + `export --cross-section`), `src/sim/mod.rs`(`FD05` 선행 `\` 보존), `src/tui/app/mod.rs`(`create_unique`), `src/tui/{sandbox,cross_section,palette,input,modals}.rs`, `tests/{a3_palette_lab,vcd_writer,tui_lab,tui_bc_analysis,tui_labels,synopsys_tui,tui_sta,tui_spef_rc,tui_drc}.rs`, `tests/d2_export_tui_cli.rs`(신규), `tests/doc_assets.rs`(신규), `docs/assets/*`(신규 6종), `README.md` | `--release` 빌드 후 자산 6종 생성 → 전체 게이트 재실행 |

---

## 2. Track D1 — Lab 9 (`rv32i`) · Lab 10 (`pnr`) 확장

### D1.1 다중 파일 인메모리 Verilog 파서 (`src/verilog.rs`, RD01)
- **근거**: [04_rv32i_mini](file:///C:/Users/user/source/sililand/fixtures/verilog/04_rv32i_mini)는 4개 파일(`ex_stage.v`, `id_stage.v`, `if_stage.v`, `rv32i_top.v`)이며, 문자열 단순 연결 시 `SourceSpan.file`과 줄 번호가 디스크 로드와 달라진다.
- **추가 공개 함수** (기존 `parse_verilog_str(src, name, lib)` / `parse_verilog_str_with_sim_meta(src, name, lib, meta)` 서명·인자 순서·동작 100% 유지):
  - `pub fn parse_verilog_strs(files: &[(&str, &str)], lib: Option<Arc<CellLibrary>>) -> Result<Design>`
  - `pub fn parse_verilog_strs_with_sim_meta(files: &[(&str, &str)], lib: Option<Arc<CellLibrary>>, meta: &mut SimMetadata) -> Result<Design>`
  - *(주의: `files` 원소 순서는 `(name, src)`이며 기존 단일 함수 `(src, name)`과 반대임을 rustdoc에 명시한다.)*
- **구현**:
  - 기존 내부 `fn parse_str(src, name, lib, fast)`는 `src/verilog/fast.rs:1062,1083-1094,1589-1590`에서 직접 호출하므로 **유지**하고, `parse_verilog_str`도 이를 통해 `dead_code` 경고를 피한다.
  - `parse_strs_meta(files: &[(&str, &str)], lib, fast, behavioral)`로 일반화한다. `Sources`, `Defines`, `wildcards`, `behavioral`, `used_sv_parser`는 루프 바깥에 둔다.
  - 각 `&(name, src)`마다 `start = design.modules.len()`을 저장하고 `fast && defines.is_empty()`일 때만 `fast::try_parse_str(src, path, &mut design.modules)`를 시도한다. `Parsed`면 `continue`, `Fallback`이면 **`design.modules.truncate(start)`** (앞 파일 모듈 보존) 후 `used_sv_parser = true`, `sources.insert_str(path, src)`, `note_sv_parser_run()`, `sv_parser::parse_sv_str(src, path, &defines, &[] as &[PathBuf], true, false)`로 파싱해 `defines = file_defines`를 다음 파일에 전달하고 `extract_modules`를 호출한다(`ignore_include = true`, 디스크 읽기 0회).
  - 하나라도 `sv_parser` 오류면 `diagnostic` 생성 후 `clear_packrat_cache()`를 호출하고 즉시 `bail!`. 성공 시 루프 끝에서 `tree`가 스코프를 벗어난 뒤 `used_sv_parser`일 때만 `clear_packrat_cache()`를 1회 호출.
  - `files`가 비었거나 `design.modules.is_empty()`이면 입력 파일명을 담아 `bail!`, 이후 `link_instances` → `design.cell_lib = lib` → `select_tops(&design, None)?`.

### D1.2 카탈로그·로더·메타데이터 (`src/lab.rs`, RD01 · RD07)
- **임베드 상수**: `collect_sources` 정렬 순서(`ex → id → if → rv32i_top`)대로 4개 `include_str!`를 공유 상수 `RV32I_FILES: [(&str, &str); 4]`로 묶는다. Lab 10은 이미 임베드된 `alu_gate()`(`ALU_SYN_VG` + `MINI_STDCELL_LIB`, 27셀 인스턴스 + 1 assign = 28셀, 배선 대상 28넷)를 재사용한다.
- **`LAB_LESSONS: [LabLesson; 10]` 추가 항목**:
  - **Lab 9**: `id: 9`, `slug: "rv32i"`, `title: "RV32I Mini CPU"` (14열 ≤ 29), `summary: "4-level RTL hierarchy"` (21열 ≤ 26), `prefers_color_surface: false`, `try_keys: &[("n → Enter", "Drill core"), ("u", "Up a level"), ("/", "Search RTL"), ("n → B/F", "Logic cone")]`.
  - **Lab 10**: `id: 10`, `slug: "pnr"`, `title: "Mini Place & Route"` (18열 ≤ 29), `summary: "Live SA place & A* route"` (24열 ≤ 26), `prefers_color_surface: true`, `try_keys: &[("Space", "Play / pause"), (".", "Step frame"), ("t", "Congestion"), ("v", "Split / RTL")]`.
- **`MissionGoal` 5개 추가** (`src/lab.rs:65-88`): `GoUp`, `OpenSearch`, `PnrTogglePlay`, `PnrStep`, `PnrHeatmap`.
- **`MISSIONS: [&[LabMission]; 10]` 추가 항목** (모든 `key_hint ≤ 6`열, `label ≤ 16`열):
  - **Lab 9**: `("Enter", "Drill into core", G::DrillDown)`, `("u", "Go up a level", G::GoUp)`, `("/", "Search design", G::OpenSearch)`, `("B/F", "Build a cone", G::MakeCone)`.
  - **Lab 10**: `("Space", "Play / pause run", G::PnrTogglePlay)`, `(".", "Step one frame", G::PnrStep)`, `("t", "Congestion layer", G::PnrHeatmap)`, `("v", "Cycle the view", G::CycleView)`.
- **`load_lesson` (`1..=10`)**: `9 => (LessonPayload::Schematic(rv32i_rtl()?), ViewerOptions::default())`, `10 => (LessonPayload::Schematic(alu_gate()?), ViewerOptions::default())`.
- **`lesson_sim_metadata` (`src/lab.rs:456-467`)**: `9 => _ = parse_verilog_strs_with_sim_meta(&RV32I_FILES, None, &mut meta)` (`pc_reg`, `rv_regfile` 기록), `2..=4 | 6 | 7 | 10 =>` 기존 `MINI_STDCELL_LIB` `seq_cells` 공유.
- **`format_lesson_list` (`src/lab.rs:338-352`)**: 기존 `"  [{}] {:<8} {:<29} {}"` 포맷 유지, `Run:` 예시에 `sililand lab rv32i` / `sililand lab pnr` 2줄 추가.
- **문서 주석 (`RD07`)**: `src/lab.rs:3,108,164,190,315,337,354`의 개수(`8` → `10`)와 `prefers_color_surface` 대상(`4-6, 8, 10`) 갱신.

### D1.3 TUI 연결 · `80×24` HUD 공존 · `LabPicker` 10번 키 (FD02–FD04 · RD02)
- **`src/tui/app/mod.rs`**:
  - `from_lab_lesson` (`454-474`): `10 => { app.open_pnr(42, true); app.status = "Mini P&R: Space play/pause  . step  [/] speed  t heatmap  r replay".into(); }` (`cycle_view`를 거치지 않아 `lab_missions_done == 0` 유지; 전환 시 이전 `PnrSession::drop`이 `cancel` 설정).
  - `file_stem` (`794`): `fn` → `pub(in crate::tui) fn` (Wave 2 `export_vcd`·`export_cross_section` 재사용).
- **미션 트리거** (실제 변화 시점, borrow 해제 후 호출, `RD02`):
  - `src/tui/app/navigation.rs:513` (`go_up`): `if let Some(id) = path.pop()` 내부에 `self.mark_mission(MissionGoal::GoUp);`.
  - `src/tui/input.rs:352` (`open_search`): 모달 설정 직후 `self.mark_mission(MissionGoal::OpenSearch);`.
  - `src/tui/input.rs:651-680` (`toggle_layer`): `layers` 가변 대여 전 `let is_pnr_heat = self.pane_view(right) == ViewMode::Pnr && index == 2;`를 읽고, `layers.get_mut(index)`가 실제로 반전됐을 때만 대여 종료 후 `self.mark_mission(MissionGoal::PnrHeatmap);`.
  - `src/tui/pnr_session.rs:222-253` (`playback_key`): `let moved = s.cursor != cursor;`를 `s`의 마지막 사용으로 두고 `show_frame()` 뒤 `KeyCode::Char(' ')`면 `PnrTogglePlay`, `KeyCode::Char('.') && moved`면 `PnrStep` 호출.
- **`LabPicker` 10번 키 (`src/tui/input.rs:126`, `src/tui/modals.rs:222`)**:
  - `input.rs:126`: `KeyCode::Char(c @ '1'..='9') => (c as u8) - b'0', KeyCode::Char('0') => 10,` (피커 안에서만 `0` = 10; CLI는 `lab 10` / `lab pnr`).
  - `modals.rs:222`: `.title_bottom(" 1-9, 0 / j k Enter: Open  Esc: Close ")` (`74×17` 모달 → `80×24`에 10개 전체 표시).
- **`80×24` Lab P&R HUD / Lab Guide 공존 (`src/tui/view.rs:338-350`, RD02)**:
  - **근거**: `80×24`에서 `Lab 3` `Split`(`v` 2회)은 2행 푸터(86열 > 80)라 `body.height = 21`, `card = 9`(제목 2 + 요약 1 + 미션 4 + `M` 1 + 빈 줄 1)일 때 고정 `HUD_HEIGHT = 12`를 쓰면 Inspector 내부가 7행으로 줄어 `M` 줄이 잘린다. Lab 10(`body.height = 22`, `card = 9`, 내부 26열에서 제목 `"Lab 10/10 [0/4] Mini Place"` / `" & Route"`)에서도 여유 빈 줄까지 온전히 확보한다.
  - **수정**: `render_info`에서 `let card = self.lab_card_rows(info.width.saturating_sub(2));`를 HUD 블록 앞으로 옮기고, `self.lab_guide.is_some()`이면 `let avail = info.height.saturating_sub(card + 2); let hud_h = if avail >= 9 { HUD_HEIGHT.min(avail) } else { 0 };` (`80×24` Lab 10에서 HUD 11행 = 통계 7 + spark 2 + 테두리 2, Inspector 11행; `Lab 3 Split`에서 HUD 10행 + Inspector 11행). `self.lab_guide.is_none()`이면 기존 `HUD_HEIGHT = 12` 유지.
- **기존 테스트 갱신 및 신규 (`D1` 브랜치, FD02–FD04 · FCP05)**:
  - `src/tui/app/tests.rs:1328-1330`: `switch_lab_lesson(9)` → `11`.
  - `tests/lab_loader.rs:237-300`: `1-8` → `1-10`, `1..=8` → `1..=10`, `"9"`/`9` → `"11"`/`11`, 슬러그 10종, `Run:` 예시 갱신; Lab 9 디스크(`04_rv32i_mini`, `virtual_spans` 포함) 일치 + `lesson_sim_metadata(9).behavioral_modules`에 `pc_reg`·`rv_regfile` 포함; Lab 10 `alu_gate()` 일치 + `lesson_sim_metadata(10).seq_cells` 비어 있지 않음; `parse_verilog_strs` 매크로 전파·부분 파싱 폴백·빈 슬라이스 오류 검증.
  - `tests/tui_lab.rs`: `74-146` `lesson(id)`에 9(4파일 디렉터리)·10(GATE+LIB) 추가, `232` 잘못된 번호 `9` → `11`, `275` `Down` 횟수 `LAB_LESSONS.len()`, `285·291·317` 인덱스 **`7`**(기존 5), `288` `" 1-9, 0 / j k Enter"`, `290` `[8] xsec` 유지 + `[9] rv32i`·`[10] pnr`, `303` `'9'` → `'x'`, `356·366·406·412` `[Lab N/10]`, `362-366` `id == 10`이면 `'0'` 전송, `570-582` 범위 `1..=10u8` 및 **Box = `1..=3 | 7 | 9`**, **HalfBlock = `4..=6 | 8 | 10`**.
  - `tests/l3_lab_e2e.rs`: `55-61` `id == 10` → `'0'`, `75` 함수명 및 `81-338` `[Lab N/10]` 갱신;
    - **Lab 9 (`FD03`)**: `80×24`/`120×40`, `u_core`→`u_if` 드릴다운→`u`, `S` 입력 시 `Sandbox: not simulatable:`과 미지원 `+` 진단 및 파형 미생성 확인(`if_stage`의 `assign pc_plus4 = pc + 32'd4`가 자식 `pc_reg`보다 먼저 평가됨; `pc_reg`/`rv_regfile` behavioral 진단은 해당 모듈 ID로 `SimSession::build` 직접 호출해 별도 확인).
    - **Lab 10 (`FD04`)**: `HalfBlock`, `ViewMode::Pnr`. `open_pnr(42, true)`는 `follow=false, cursor=0`으로 시작하므로 `wait_pnr()` 뒤 `frames.last().unwrap().routing.as_ref().unwrap()`에서 `routed_nets == total_nets == 28`을 확인하고, HUD에 `28/28`을 표시할 때는 `while app.needs_tick() { app.tick(); }` 후 재렌더한다. `80×24`에서 HUD + `M     Switch lesson` 동시 노출(및 `Lab 3 Split`에서도 `M` 줄 노출) 확인.
  - `tests/a3_palette_lab.rs`: `37-42` `H::picked`에서 `id == 10` → `'0'`, `260` `[Lab 5/10]`, `513` `Lab {}/10`; Lab 9(`H::select("u_core")`, 최상위 `u` 무반응, 검색 `Esc` 후 `B`/`F`) 및 Lab 10(`FD04`: `wait_pnr()` → `while needs_tick() { tick(); }`로 마지막 프레임 도달 → `.` 무반응 `0000` → `Space` 재시작 `0001` → `.` 실제 전진 `0011` → `t` `0111` → `v` `1111`, 별도 첫 프레임 `Space` 일시정지 확인).

---

## 3. Track D2 — VCD 저장 & Cross-Section SVG 내보내기

### D2.1 VCD 라이터 (`src/vcd/writer.rs`, `src/vcd/mod.rs`, FD05–FD07 · RD03)
- **공개 API** (`src/vcd/mod.rs`에 `pub mod writer; pub use writer::{export_vcd, write_vcd};`):
  - `pub fn write_vcd(data: &VcdData, mut w: impl io::Write) -> io::Result<()>`
  - `pub fn export_vcd(data: &VcdData) -> String`
  - *(가시성: `writer`는 `vcd`의 자식이므로 부모의 비공개 `LogicVal::bit_char`를 그대로 호출한다 — `bit_char` 가시성 변경 금지, `FD07`.)*
- **정합 전제 및 포맷 규칙** (자체 `parse_vcd`와의 무손실 왕복 범위; rustdoc에 `SignalSeries.changes` 오름차순·유효 `SignalSeriesId` 전제를 명시, `RD03`):
  - **식별자 코드**: `SignalSeriesId(n)` → 출력 가능 ASCII `'!'`(33)..=`'~'`(126) 전단사 94진법 (`0 → !`, `93 → ~`, `94 → !!`, `95 → !"` — 몫이 양수일 때 1을 빼고 다음 자리 계산 후 역순). 별칭 `$var`는 같은 코드를 출력.
  - **헤더**:
    - `$version sililand $end`
    - `(data.timescale_num, data.timescale_unit.as_str()) != (1, "")`일 때만 `$timescale {}{}` `$end` 출력(`timescale_num.max(1)` 변조 가드 **제거**, `FD06`).
    - `data.signals`를 선언 순서대로 순회하며 `cur_scope`와 LCP만 `$upscope $end` / `$scope module {s} $end`로 닫고 연다(스코프별 정렬 금지 — `parse_vcd`의 첫 등장 ID 배정 순서 보존, `RD03`).
    - **`width == 0` 선언을 생략하지 않고** 모든 신호에 `$var wire {sig.width} {code} {sig.name}` (+ `bit_range`가 `Some(r)`이면 ` {r}`) + ` $end`를 출력(`FD06`). `scope`·`name`은 토큰 원문 그대로 쓴다. 끝에서 남은 `cur_scope`를 닫고 `$enddefinitions $end`.
  - **본문 (스트리밍 병합, `RD03`)**:
    - 전체 변화를 `Vec`에 복사·정렬하지 않고, 각 `series`의 다음 변화 인덱스를 `BinaryHeap<Reverse<(u64, usize, usize)>>`(시간 `t`, `series` 인덱스, 변화 인덱스)에 넣어 `data.timestamps`와 병합한다(`O(E log S)` 시간, `O(S)` 추가 메모리). 별칭 수만큼 본문을 중복 출력하지 않는다.
    - 시각 합집합의 각 `t`마다 `#{t}\n`을 1회 출력(변화가 없는 시각 및 `trim_vcd` 이후 `start_time() > 0` 보존, `$dumpvars` 강제 삽입 없음).
    - **값 포맷은 `series.width`가 아니라 `val.width()` 기준 (`FD06`)**:
      - `val.width() == 0`: `b0 {code}\n` (`parse_vcd`에서 `from_bits("0", 0)`으로 0폭 복원).
      - `val.width() == 1`: `{val.bit_char(0)}{code}\n` (스칼라 — 128비트 선언 위의 `#3 1!` 패닉 방지).
      - `val.width() > 1`: `b` + `(0..val.width()).rev()`의 `val.bit_char(b)` + ` {code}\n` (`LogicVal::Wide` 포함).
- **테스트 (`tests/vcd_writer.rs`)**:
  - **Wave 1 (`D2-core`)**: `fixtures/synopsys/alu_sim.vcd` 완전 일치(`assert_eq!`), `LogicVal::Wide`(128비트 `0/1/x/z` 혼합), **128비트 선언 + 스칼라 `1!`**(`FD06`), **`width == 0` 선언 + 뒤따르는 신호 ID/별칭 보존**(`FD06`), **`$timescale 10 $end`**(`FD06`), **96개 서로 다른 series**(코드 `0/93/94/95` = `!/~/!!/!"`), `trim_vcd` 후 `#1024`, 교차 스코프, 빈 변화 시각, `SimSession` ALU 파형(값·링크·정규화 이름 일치).
  - **Wave 2 (`FD05` 반영 후)**: `SimSession::build_seeded` (`alu_syn.vg`, 구동·펄스·리셋) → `export_vcd` → `parse_vcd` → **`assert_eq!(parsed, original)`** 완전 일치 추가.

### D2.2 Cross-Section SVG 라이터 (`src/export/cross_section.rs`, `src/export/svg.rs`, `src/phys/hier.rs`, FD07–FD08 · FCP05 · RD04)
- **`src/export/svg.rs`**:
  - 함수 2개(`background`, `ink`)와 튜플 구조체 4개 **및 그 모든 튜플 필드**를 `pub(super)`로 승격(`Num1(pub(super) f64)`, `Hex(pub(super) Rgba)`, `TextPaint(pub(super) Hex, pub(super) SvgTheme)`, `Escaped<'a>(pub(super) &'a str)`). 동작 변경 0건.
- **`src/phys/hier.rs`**:
  - `export_scene` (`144-163`)의 레이어 이름 검증·가시성 복제를 **`pub fn filter_layers(&self, names: &[String]) -> Result<Vec<Layer>>`**(`PhysicalLayout` 공개 메서드)로 추출한다. `export_scene(None)`(원본 유지)과 `Some(&[])`(모두 숨김)의 차이를 보존한다.
- **공개 API (`src/export/cross_section.rs`, `src/export/mod.rs`에 `pub mod cross_section;`)**:
  - `pub fn export_cross_section_svg(section: &CrossSection, theme: SvgTheme, show_drc: bool) -> String`
  - `pub fn write_cross_section_svg(section: &CrossSection, theme: SvgTheme, show_drc: bool, mut w: impl io::Write) -> io::Result<()>`
- **레이아웃 & 렌더링 (`FD08`, `RD04`)**:
  - 고정 좌표계: `LEFT_W = 88.0`, `PLOT_W = 800.0`, `RIGHT_W = 32.0` (`total_w = 920.0`), `TOP_H = 44.0`, `BOT_H = 40.0`, `ROW_H = 28.0`, `SLAB_H = 14.0`, `SI_H = 24.0`, `total_h = TOP_H + stack.len() * ROW_H + SI_H + BOT_H`. (빈 `stack`이면 높이 `108.0`.)
  - 중심 `y_center(k) = TOP_H + (n - 1 - k) as f64 * ROW_H + 14.0`; 슬랩 `y = y_center(k) - 7.0`, `h = 14.0`.
  - `section.a`/`b`는 이미 칩 좌표(`+Y` 위)이므로 다시 뒤집지 않는다. 제목 `Cross-Section ({a.x:.2}, {a.y:.2}) -> ({b.x:.2}, {b.y:.2}) µm  L={length_um:.2} µm`과 축 라벨은 `Escaped` + `TextPaint(Hex(ink(...)), theme)`으로 출력.
  - **고유 그룹 ID (`FD08`)**: `<g id="layer-phys-{}">`에 `layer.id.0` 사용(`L99/0`·`L99/1`·`met1`·`metal1` 및 `layer-drc`와 충돌 없음). 축 라벨에는 `Escaped(&layer.short)` 사용.
  - **수평 `<rect>` 끝점 클램프 (`RD04`)**: 빈 구간은 버린 뒤 `w = ((b - a) * PLOT_W).max(1.0)`, `x = (LEFT_W + a * PLOT_W).min(LEFT_W + PLOT_W - w)` (`t0 = t1 = 1.0`도 `888.0` 안에 유지).
  - **`StackRole::Cut` 연속 3구간 교집합 브리징 (`RD04`)**:
    - `spans_by_layer`는 소유자별로만 병합되어 있으므로, `connects_below`(`lo`)와 `connects_above`(`hi`) 층 각각의 정렬·비중첩 **합집합**을 구한다.
    - 각 `Cut` 스팬 `[c0, c1]`에 자체 슬랩을 먼저 그리고, `lo`·`hi`가 모두 `section.stack`에 존재하면 `[c0, c1] ∩ union(lo) ∩ union(hi)`의 각 닫힌 교집합 구간(허용 오차 `1e-9`로 뒤집힌 구간은 점으로 처리)에 수직 플러그 `<rect>`를 `y = y_center(hi) + 7.0`, `h = (hi - lo) as f64 * ROW_H - 14.0`(예: `M1/VIA/M2` = `42.0`)로 그린다.
  - **`Plotter` 테마 (`RD04`)**: 종이 배경만 `background(SvgTheme::Plotter)`(`#ffffff`), 플롯·`Si` 기판·슬랩·플러그·문자·DRC는 **전부 `fill="none"`**과 `stroke="#111111"`(DRC는 점선 테두리). `Dark`/`Light`의 DRC는 `<g id="layer-drc">`에 `#ef4444` `fill-opacity="0.22"` 띠 + 하단 축 `!DRC`.
- **테스트 (`tests/cross_section_svg.rs`)**:
  - Lab 8 `alu_icc2.def` 컷라인 `(56.0, 14.125) → (32.0, 40.375)`(`chip_to_world` 변환, `L ≈ 35.57 µm`, `--layers met1,via,met2` vs `met2` 숨김) Dark/Light/Plotter 출력(Plotter는 배경 1개 외 `fill="none"` 전수 확인).
  - 연속 교집합 반례: `cut=[0.1,0.9]`, `lo=[0.1,0.35]∪[0.55,0.8]`, `hi=[0.2,0.4]∪[0.6,0.95]` → 플러그 `[0.2,0.35]`(`x=248, w=120`)·`[0.6,0.8]`(`x=568, w=160`) 2개만; `lo=[0.1,0.45]`, `hi=[0.55,0.9]` → 플러그 0개.
  - `t0 = t1 = 1.0` (`x + w <= 888.0`), 빈 `stack`(높이 108), `show_drc` on/off 및 교차 0건, 동일 `short` 두 층(`layer-phys-*` 고유 ID), `short`에 `<>&"'` 5문자 이스케이프.

### D2.3 Wave 2 CLI · 시뮬레이터 이스케이프 · TUI 배선 (FD05 · FD09–FD12 · RCP02)
- **시뮬레이터 VCD 이스케이프 보존 (`src/sim/mod.rs:143-155`, `tests/a3_palette_lab.rs:175`, FD05)**:
  - `by_path`를 원래 이름(`"u_rf/regs[0][0]"`)으로 만든 **뒤**(`net_value` 및 `tests/sim_sandbox.rs:329` 불변), `signals`의 각 `s`에서 `s.bit_range.is_none() && !s.name.starts_with('\\') && s.name.ends_with(']') && s.name.contains('[')`이면 `s.name` 앞에 `\`를 붙인다(`parse_vcd:77-84`의 `[0]` 분리 방지, `vcd/link.rs:157` `norm_signal_name`은 이미 선행 `\`를 제거하므로 매칭 불변).
  - `tests/a3_palette_lab.rs:175`의 조회를 `at("\\u_rf/regs[0][0]")`, `at("\\u_rf/regs[1][0]")`로 갱신.
- **CLI (`src/main.rs`, FD09 · RCP02 · RD07)**:
  - `Command::Lab` (`96`행 `"eight lessons"` → `"ten lessons"`) 및 `LabArgs` doc 주석(`147`, `151`, `155`행): `1-10`, 슬러그 `..., rv32i, pnr`, `10 built-in`, P&R 색상 폴백.
  - `Command::Export`에 `--cross-section <X0,Y0,X1,Y1>` 추가 (`allow_hyphen_values = true`, `value_parser = parse_cut_line` → `Option<(Point, Point)>`).
  - `parse_cut_line`: 쉼표 구분 정확히 4개의 유한(`is_finite()`) `f64`, 길이 `(x1 - x0).hypot(y1 - y0) >= 1e-9`.
  - **사전 검사 순서 (`FD09`)**: 기존 `500–564`행(`--vcd-time`, OASIS, 동일 입력 경로, 레이아웃/비레이아웃 `reject`)을 그대로 유지하면서:
    - 비레이아웃(`536`행 목록): `("--cross-section", cross_section.is_some())` 추가.
    - 레이아웃(`525`행 블록 뒤 `if cross_section.is_some()`): `sta.given().into_iter().chain(activity.given()).chain([("--spef", spef.is_some())])` 6종 거부(`"with --cross-section"`).
  - `669–673`행 `ThemeArg → SvgTheme` 변환을 `565`행 앞으로 당긴다.
  - `if let (Some(file), Some((a, b))) = (layout, cross_section)`일 때 일반 `Scene` 생성 전에 레이아웃 1회 로드(`index = false`) → `!layers.is_empty()`일 때만 `phys.layers = phys.filter_layers(&layers)?;` → `drc` 로드 → `chip_to_world`로 `phys.slice_cross_section` → `create_maybe_gz(&output)` → `write_cross_section_svg(..., &mut out)` → `out.finish()?` → stdout 성공 출력 → **`return Ok(())`** (하단 SVG 생성부로 낙하 금지!).
- **TUI 고유 파일 생성 & 저장 (`src/tui/app/mod.rs`, `sandbox.rs`, `cross_section.rs`, FD10)**:
  - `src/tui/app/mod.rs`에 `pub(in crate::tui) fn create_unique(dir: &Path, stem: &str, ext: &str) -> io::Result<(PathBuf, File)>` 추가: `"{stem}.{ext}"`, `"{stem}_1.{ext}"`, `"{stem}_2.{ext}"`, … 순으로 `File::create_new` 시도(`ErrorKind::AlreadyExists`만 반복). 기존 `App::export`는 변경하지 않고 신규 두 저장에만 적용해 원본 `--vcd` 덮어쓰기를 방지한다.
  - `sandbox.rs`: `sandbox_key`에 `KeyCode::Char('e') => self.export_vcd(),` 추가(편집 중 `sandbox_edit_key`의 `'e'`는 기존대로 16진수 입력). `pub(super) fn export_vcd(&mut self)`:
    - `self.vcd`가 있을 때만 실행. `self.rtl()` 직접 호출 금지!
    - Compare Gate 샌드박스(`sandbox.gate == true` && `self.compare.is_some()`): `compare.design.module(compare.top).name` + `.gate` 접미사(`{stem}.gate.vcd`).
    - 그 외: `self.design.as_ref().map_or("waveform", |d| d.module(self.top).name.as_str())` (`{stem}.vcd`).
    - `create_unique` → `BufWriter::new(file)` → `write_vcd(&vcd.data, &mut out)?` → `out.flush()?` → `self.status = format!("Saved {}", path.display())` (오류 시 `"Export failed: {}: {err}"`).
  - `cross_section.rs`: `xsec_key`에 `KeyCode::Char('e') => self.export_cross_section(),` 추가(`cs` borrow와 겹치지 않는 arm). `pub(super) fn export_cross_section(&mut self)`: `self.xsec_slice();` 먼저 호출 후 `(self.layout.phys.as_ref(), self.cross_section.as_ref().and_then(CrossSectionState::section))`이 모두 있을 때 `file_stem(&phys.title)` + `create_unique(&self.export_dir, &stem, "xsec.svg")` → `BufWriter` + `write_cross_section_svg(section, SvgTheme::Dark, self.layout.drc_visible, &mut out)?` → `out.flush()?` → `Saved <path>`.
- **팔레트 · 입력 · 도움말 (`FD11`, `FD12`)**:
  - `palette.rs`: `Needs::CrossSection` (`app.cross_section.is_some()`, `"open the cross-section (X) first"`). `COMMANDS: [CommandSpec; 43]`:
    - `C::CrossSection` 바로 뒤: `cmd(C::SaveCrossSection, "Export", "Save Cross-Section as SVG", "", "export xsec cutline svg", N::CrossSection)`.
    - `C::Waveform` 바로 뒤: `cmd(C::SaveVcd, "Export", "Save Waveform as VCD", "", "export vcd dump", N::Vcd)` (**`sandbox` 키워드 제외!** — `"SANDBOX"` 쿼리가 `Toggle Live Logic Sandbox`를 유지하도록, `FD11`; `C::ClockStep` 앞이라 Lab 5 마지막 항목도 유지).
  - `input.rs`: `execute_command`에 `SaveCrossSection` / `SaveVcd` 추가.
  - `modals.rs`: `HELP: [(&str, &str); 53]` — `("Waveform focus", ...)` 바로 뒤에 `("Sandbox focus", "e save VCD")`와 `("X-Section focus", "e save SVG")` 2줄 추가(`T+1` `Save view as <module>.svg`, `z+1` `M`, `80×24` `End` 페이지의 `P`(인덱스 33) 모두 보존).
- **테스트 갱신 & 신규 (`FD11`, `FD12`, `RCP02`)**:
  - `HELP` 53/54행 갱신 **6개 파일**:
    - `tests/tui_lab.rs:603-620,640-646` (높이 `54→56`, `53→55`, 차이 `51→53`, `50→52`, 함수명 갱신)
    - `tests/tui_labels.rs:128-145` (`80×53 → 80×55`, 차이 `50→52`, 함수명 갱신)
    - `tests/synopsys_tui.rs:471-482` (`160×53 → 160×55`, 주석 갱신)
    - `tests/tui_sta.rs:583-596` (`120×53 → 120×55`)
    - `tests/tui_spef_rc.rs:506-517` (`120×53 → 120×55`)
    - `tests/tui_drc.rs:476-492` (`120×53 → 120×55`, `0..53 → 0..55`)
  - `tests/tui_bc_analysis.rs:427,436`: 함수명 `41 → 43`, 끝 커서 `40 → 42`.
  - `tests/d2_export_tui_cli.rs`: CLI `--cross-section`(음수 좌표·`=` 표기, `--layers`, `--drc`, `--theme dark/light/plotter`, `-o *.xsec.svg.gz` 해제 비교, 비레이아웃/분석 6종/기존 거부 조합/`NaN`/동일점 거부 시 기존 파일 보존), TUI Lab 7 `e`·팔레트 VCD 저장(원본 `alu_top.vcd` sentinel 보존 → `alu_top_1.vcd` 생성 및 `parse_vcd` 일치), Lab 8 `e`·팔레트 단면 SVG 저장(두 번 저장 시 `_1`), Lab 2 Compare Gate 샌드박스 `e` 저장(`.gate.vcd`), 단독 `App::new_layout` + `set_vcd` 팔레트 저장(`waveform.vcd`, 무패닉), 편집 중 `e` 16진수 유지, `Canvas`/`Waveform` `e` 기존 SVG 유지.

---

## 4. Track D3 — 쇼케이스 자산 & `README.md` 최신화 (Wave 2, FD13 · FCP06 · RD05–RD07)

- **생성기 & 검증 테스트 (`tests/doc_assets.rs`)**:
  - **상시 실행 테스트** (생성기 미호출): `docs/assets/` 10개 파일(기존 4 + 신규 6) 존재·비어 있지 않음, `.svg`는 `starts_with("<svg")` **및 `trim_end().ends_with("</svg>")`**(Windows CRLF 대응, `FD13`), `.png`는 바이트 `\x89PNG\r\n\x1a\n`, `README.md`의 모든 `docs/assets/...` 경로(기존 4 + 신규 6) 존재 검증.
  - **`#[ignore = "regenerate docs/assets: cargo test --release --test doc_assets -- --ignored"]` 생성기**:
    - `alu_xsec.svg`: `alu_icc2.def` + `alu_sky130.lef` + `mini_pdk.tf` + `alu_drc.rve`, `chip_to_world` `(56, 14.125) → (32, 40.375)`, `export_cross_section_svg(..., SvgTheme::Dark, true)`.
    - `alu_power_sta.svg`: `Command::new(env!("CARGO_BIN_EXE_sililand"))`로 저장소 루트에서 `export fixtures/synopsys/alu_syn.vg --lib fixtures/synopsys/mini_stdcell.lib --power fixtures/synopsys/alu_power.rpt --timing fixtures/synopsys/alu_cts_timing.rpt --sdc fixtures/synopsys/alu.sdc -o docs/assets/alu_power_sta.svg` 실행 및 종료 상태 확인(`FCP06`, `FD13`).
    - `alu_die_optical.png`: `load_def_with_stack`으로 로드(인덱스+`DieMap`), `Camera::fit_to(phys.bounds, 80.0, 48.0)`, `phys.query_viewport(phys.bounds, camera.zoom, None, None)`(`export_scene` 금지), `scene.die_map.is_some()` 및 `die_blend == 1.0` 확인 후 `rasterize_scene(&scene, &camera, None, Rect::new(0, 0, 80, 48), (10, 10))` → `into_rgba8().into_raw()` → `tiny_skia::Pixmap::from_vec(..., IntSize::from_wh(800, 480)?)?` → `encode_png()` 저장(`RD05`).
    - `tui_sandbox.svg`: `App::from_lab_lesson(load_lesson(7), ...)` `120×34` — **최초 render → `j` → `Enter` → `"0x20042001"` → `Enter` → `.` → render**(`FD13`) 후 `buffer_to_svg`.
    - `tui_palette.svg`: `App::from_lab_lesson(load_lesson(6), ...)` `120×34` — **최초 render → `:` → render** 후 `buffer_to_svg`.
    - `tui_analysis.svg`: `App::layout_with_surface(phys, None, TerminalCaps::default(), Box::<HalfBlockSurface>::default())` + `apply_analysis(ViewerAnalysis { saif: None, power: Some(load_report_power(...)?), cts: Some(parse_timing_with_cts(...)?.1) })`, `120×34` 최초 render → `C` → `A` → `Y` → render(`show_congestion()`, `ActivityMode::Power`, `show_cts_skew()` 확인, `RD05`) 후 `buffer_to_svg`.
    - `buffer_to_svg` (`RD06`): `Color::Reset`을 기본 전경/`#11151c` 배경으로 먼저 푼 뒤 `Modifier::REVERSED` 적용; `Rgb` 그대로, 기본 16색·`Indexed(0..=15)` 동일 표, `16..=231` 6³ 큐브, `232..=255` 회색 매핑; 배경 `<rect>`(인접 동일 색 run 병합, 공백 셀 배경 포함); `▀` 셀은 배경 위 전경색 상단 절반 `<rect>`로 렌더링(폰트 틈 방지); 텍스트는 `xml:space="preserve"` + XML escape + 셀 좌표 유지.
- **`README.md` 갱신 (`RD07`, `FCP06`)**:
  - `5, 9, 11–16, 20–30`행: 10개 슬러그, VCD writer·단면 SVG, `Previews` 신규 6개 2열 표(CLI SVG 4개와 생성기 PNG/TUI/단면 6개의 생성 방법 구분).
  - `78–91, 130–151`행: 피커 `1–9, 0`, `lab rv32i`·`lab pnr`, `export --cross-section`(칩 좌표·µm·음수·`--layers`/`--drc`) 예시, `149`행 거부 조합, **`151`행 `Output is never compressed` 문구 제거** 후 일반 SVG·`--mode pnr` DEF·단면 SVG의 실제 gzip 압축 출력 및 C5의 **읽기 바이트 예상 진행률**(100% 이후 파싱·인덱싱 지속 가능) 명시.
  - `186, 231, 259–261, 276–286`행: 일반 `e` vs `Sandbox`/`Cross-Section` 포커스 `e`(Compare `.gate.vcd`, 기존 파일 번호 부여), `Waveform` 기존 `e`, 팔레트 `save vcd`·`save xsec`, `53/54`행·`43`커맨드.
  - `325–340`행: `10 in-memory lessons`, `export/{svg,cross_section}`, `vcd/{parser,writer}`, 자산 재생성 명령.

---

## 5. 가드·과설계 감사 (Anti-Defensive Build)

### Added Guards
| Guard | 정상 도달 조건 | 사용자 결과 |
|---|---|---|
| `parse_cut_line` 4개 유한 `f64` + 길이 `>= 1e-9` | 잘못된 `--cross-section` 인자(음수 허용) | 파일 읽기·출력 생성 전에 CLI 오류 반환 |
| `--cross-section` 사전 `reject`(비레이아웃 및 6개 분석 옵션) | 미지원 플래그 조합 입력 | 묵시적 무시 없이 지원 불가 이유 안내(기존 검사 유지) |
| `filter_layers` 알 수 없는 레이어 거부 | 오타 `--layers foo` | 기존 `export_scene`과 동일한 오류·가능한 레이어 목록 |
| `file_stem` + `create_unique`(`File::create_new`) | Yosys 특수명·Windows 예약어·기존 `alu_top.vcd` 재저장 | 디렉터리 이탈 및 원본 파형 덮어쓰기 방지, 실제 저장 경로 표시 |
| `render_info` Lab 모드 `hud_h` 클램프 (`avail >= 9`) | `80×24`에서 `Lab 10`·`Lab 3 Split` | 9행 이상이면 HUD+Lab 카드 `M` 줄 동시 표시, 미달 시 카드 우선 |
| `mark_mission` 실제 변화 조건(`pop`, `get_mut(2)`, `s.cursor != cursor`) | 최상위 `u`, 마지막 프레임 `.` | 무반응 키로 미션 오체크 방지 |
| `src/sim/mod.rs` 선행 `\` 보존 (`bit_range.is_none()` + `[..]`) | `alu_syn.vg`의 이스케이프 스칼라 7개 | `parse_vcd` 왕복 시 `[0]` 분리 방지, 링크 정규화 유지 |
| `write_vcd` 기본 `(1, "")`만 생략, `val.width()` 기준 출력 | `$timescale 10`, `width == 0`, 128비트 위 스칼라 `1!` | 무손실 왕복 및 시프트 패닉 방지(`max(1)`·0폭 생략 가드는 v2.0에서 **제거**) |

### Left Out, and the result
- **단위/SDF 지연 신호 전파 펄스 애니메이션**: `SimSession`은 0-지연 델타 시뮬레이터이며 `Scene`에 펄스 프리미티브가 없다. 샌드박스는 즉시 정착 결과를 보여 준다.
- **TUI `Focus::Waveform`의 `e` 키 및 파일명 입력 모달**: VCD 저장은 `Focus::Sandbox`의 `e`와 `:` 팔레트 `Save Waveform as VCD`로 고정 이름(충돌 시 `_1`, `_2`, …)에 저장한다. 다른 파일명이 필요하면 저장 후 이름을 바꾼다(단면 SVG는 CLI `export --cross-section -o <파일>` 지원; CLI VCD 출력은 없음).
- **TUI 단면/VCD의 자동 `.gz` 출력 및 `Cross-Section` CLI `--spef` 컬러링**: TUI `e`는 항상 비압축 `.xsec.svg`/`.vcd`를 쓰고, CLI `--cross-section`은 `--spef`를 거부한다.
- **`docs/assets/`의 CI 자동 재생성 및 애니메이션 GIF**: CI는 `tests/doc_assets.rs`로 10개 파일 존재·헤더·`README.md` 링크만 검증한다.
- **`LabPicker`의 1–9 대 10번 1칸 정렬 패딩**: `[1] rtl-sim` 기존 문자열 계약을 유지해 `[10] pnr`만 슬러그 시작이 1열 오른쪽에 놓인다.

### For the Owner
- **Lab 10 디자인**: 이미 내장된 `alu_syn.vg` + `mini_stdcell.lib`(28셀, 28/28 배선)을 유지합니다.

---

## 6. Codex 독립 검수 반영 추적표

| ID | 반영 위치 | 핵심 해결 요약 |
|---|---|---|
| **FD01** | §1 | `CountingFile` `pub(crate)`, `main.rs` import 정리, `gzip_io` `fs::read` 기반 검증, Wave 1 33개 교집합 0건·병합 순서 확정 |
| **FD02 / FCP05** | §2 (D1.3), Header | `tests/tui_lab.rs` `lesson(9|10)`·CLI `11`·인덱스 `7`·Box `1..=3\|7\|9`, 세 곳의 `id==10 → '0'`, 외부 cwd headless 테스트 실행 명시 |
| **FD03** | §2 (D1.3) | Lab 9 `S`는 `if_stage` `+` 미지원이 먼저 실패; `pc_reg`/`rv_regfile` behavioral 진단은 `lesson_sim_metadata` 및 직접 `SimSession::build`로 분리 검증 |
| **FD04** | §2 (D1.3) | Lab 10 `open_pnr(42, true)`는 `follow=false` → `frames.last()` 28/28 + `while needs_tick() { tick(); }` 후 HUD·마지막 `.` 무반응→`Space`→`.` 순서로 검증 |
| **FD05** | §1, §3 (D2.1, D2.3) | `src/sim/mod.rs`에서 `by_path` 생성 후 첨자형 리터럴 신호에 선행 `\` 보존 + `a3_palette_lab.rs:175` 갱신(Wave 2 배치로 D1/D2-core 비충돌) |
| **FD06** | §3 (D2.1), §5 | `timescale_num.max(1)` 및 `width==0` 생략 제거; 본문은 `val.width()` 기준(`0→b0`, `1→스칼라`, `>1→벡터`); `(1,"")`만 생략 |
| **FD07 / FCP05** | §0, §3 (D2.1, D2.2) | `svg.rs` 4개 튜플 구조체의 **모든 필드** `pub(super)` 승격, `TextPaint(Hex(ink(...)), theme)` 교정; `LogicVal::bit_char` 가시성 변경 제거 |
| **FD08** | §3 (D2.2) | SVG 그룹 ID를 `layer-phys-{layer.id.0}`으로 고유화, 축 라벨 `short`의 `<>&"'` 5문자 이스케이프 검증 |
| **FD09 / RCP02** | §3 (D2.3) | `500–564`행 사전 검사 유지 + 6종 분석 거부, `ThemeArg→SvgTheme` 선행 변환, `create_maybe_gz` 후 `return Ok(())` 조기 반환 |
| **FD10** | §3 (D2.3), §5 | `create_unique`(`File::create_new`)로 원본 `--vcd` 덮어쓰기 방지, Compare `.gate.vcd`, `self.design.as_ref()`(`rtl()` 패닉 방지), `xsec_slice()` 선행 |
| **FD11** | §3 (D2.3) | `SaveVcd` 키워드에서 `sandbox` 제거(`"export vcd dump"`) — `"SANDBOX"` 쿼리 순위·Lab 5 마지막 항목 `Step Sandbox Clock` 보존 |
| **FD12** | §1, §3 (D2.3) | Wave 2 소유표에 `HELP` 53행 영향 테스트 5개(`tui_labels`, `synopsys_tui`, `tui_sta`, `tui_spef_rc`, `tui_drc`) 추가 |
| **FD13 / FCP06** | §4 (D3) | `alu_power_sta.svg`에 필수 `-o docs/assets/alu_power_sta.svg` 추가, SVG `trim_end().ends_with("</svg>")`(CRLF), Lab 7 `render→j→Enter→0x20042001→Enter→.→render` |
| **RD01** | §2 (D1.1, D1.2) | `parse_str` 유지(`dead_code` 방지), `(name, src)` 순서 문서화, `MissionGoal` 신규 변형 명시, `RV32I_FILES` 공유 상수 |
| **RD02** | §2 (D1.3) | `80×24` `M` 잘림 근거를 `Lab 3 Split`(2행 푸터)으로 교정, `toggle_layer`·`playback_key` 대여 해제 순서 명시 |
| **RD03** | §3 (D2.1) | `BinaryHeap` 스트리밍 병합(`O(S)` 추가 메모리), 96개 series 경계, 선언 순서 LCP·정합 전제 문서화 |
| **RD04** | §3 (D2.2) | 연속 3구간 교집합(`[c0,c1]∩union(lo)∩union(hi)`), `y_center`/플러그 높이 42, 오른쪽 끝 888 클램프, Plotter 전 도형 `fill="none"` |
| **RD05–06** | §4 (D3) | `load_def_with_stack`+`query_viewport`+`die_blend==1.0`, `tui_analysis` `C`/`A`/`Y` 공개 경로, `buffer_to_svg` `REVERSED`/`Indexed`/`▀`/`xml:space` |
| **RD07** | §2, §3, §4, §5 | `src/lab.rs`·`src/main.rs` doc 주석, `README.md` 전 행 체크리스트, "CLI VCD 출력 없음" 문구 교정 |
