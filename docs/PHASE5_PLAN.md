# `sililand` Phase 5 구현 계획서 (v2.0)

본 문서는 [SPEC.md](./SPEC.md)와 [PLAN.md](./PLAN.md)의 **Phase 5 (OpenROAD / LibreLane 백그라운드 실행기 · Criterion 벤치마크 · README 및 정적 바이너리 릴리스 패키징)** 상세 실행 계획서다.  
[REVIEW_PHASE5.md](./REVIEW_PHASE5.md)의 실제 코드·LibreLane 3.0.17·OpenROAD·Edition 2024 대조 검수 결과 15건과 가드 감사를 모두 반영했다.

- **문서 버전**: v2.0 (`REVIEW_PHASE5.md` 15건 반영)
- **기준 커밋**: `main` (`e8d2556`, 149 tests passing)
- **목표 (Goal)**: 로컬 `librelane` 또는 `openroad`를 백그라운드로 실행하며 `Floorplan → Place → CTS → Route → GDS` 완료 스냅샷을 TUI(단독 Layout 또는 RTL 동반 Split View)에 실시간 로드하고, `criterion` 벤치마크 스위트·실제 출력 SVG/화면 기반 `README.md`·검증된 Linux 정적(`musl`) 릴리스 바이너리를 완성한다.
- **신규 외부 의존성**: `[dev-dependencies]`에 `criterion = "0.5"` 추가(운영 바이너리 의존성 증가 0개, `unsafe_code = "forbid"` 유지).
- **규모 예산 (Size)**: 테스트·문서 제외 코어 추정은 P5.0 공통 ~20줄 + Track A(실행기·TUI·CLI) **~500줄** + Track B(`criterion` 벤치마크) **~180줄**(공용 GDS 생성기 이동분 ~100줄 제외). 할당 코어의 3배에 닿으면 멈추고 축소 항목을 보고한다.
- **완료 조건 (Done when)**:
  1. `sililand flow <INPUT>...` (`--tool auto|librelane|openroad`, `--run-dir`, `--lef`, `--rtl`, `-I`, `-D`, `--top`, `--pdk`, `--surface`)가 실행 파일 부재·혼합 입력·비어 있지 않은 `--run-dir`을 TUI 진입 전에 원인과 대안(`sililand pnr` 등)과 함께 출력하고 종료한다.
  2. 임시 `PATH` 스크립트로 실제 자식 프로세스를 띄워(Rust 2024 `set_var` 미사용) 첫 스냅샷 전 대기 프레임 렌더·단계별 DEF/GDS 순차 로드·`[`/`]` 단계 왕복(카메라/레이어 설정 보존, `PhysicalLayout` 무복사 슬롯 교체)·RTL Split View 양방향 Cross-Probing 갱신(DEF→GDS 전환 시 물리 선택 안전 정리)·`q`/Ctrl+C/Drop 시 프로세스 그룹 단위 종료 및 비정상 종료 오류 표시를 검증한다.
  3. `cargo bench --no-run` 및 `cargo bench --bench sililand_bench -- --quick`으로 `parse_verilog`, `schematic_layout`, `pnr_pipeline`, `phys_100k`(제품 `load_gds` + 쿼리 + `HalfBlock` + `rasterize_scene`) 4개 그룹이 통과한다.
  4. `.gitignore`에 `!docs/assets/*.svg`를 반영해 실제 릴리즈 CLI로 뽑은 SVG 4종과 TUI 화면 예시, `HELP`와 일치하는 키바인딩 표, 실측 표(Criterion 평균과 `phys_hier_perf` release 최악 프레임·`VmHWM` 분리 표기)를 `README.md`에 수록하고 `cargo package --list`로 포함 목록을 확인한다.
  5. `cargo build --release --target x86_64-unknown-linux-musl`로 정적 바이너리를 실제 빌드해 `readelf`(`PT_INTERP`/`DT_NEEDED` 부재)와 `--version`을 확인하고 버전·타깃 아카이브를 생성한다.
  6. `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`가 통과한다.

---

## 1. Phase 5.0 공통 준비 (Orchestrator)

Wave 1 분기 전에 두 트랙 모두를 막지 않는 항목만 `main`에 1회 반영한다(`[[bench]]`와 `readme`는 실제 파일이 생기는 트랙에서 등록한다).

1. **`Cargo.toml` 갱신**:
   - 메타데이터: `license = "MIT"`, `keywords = ["eda", "verilog", "gdsii", "tui", "rtl"]`, `categories = ["command-line-utilities", "visualization"]`.
   - `exclude`: 내부 계획·리뷰 문서(`docs/PLAN.md`, `docs/PHASE*.md`, `docs/REVIEW_*.md`)만 제외하고 `fixtures/`, `src/phys/presets/`, `docs/assets/`는 유지.
   - `[profile.release]`: `lto = "thin"`, `strip = true`.
2. **`LICENSE` 추가**: 프로젝트 루트에 MIT 라이선스 파일 생성.

---

## 2. 실행 계획 (Wave 1 병렬 → Wave 2 문서·정적 릴리스)

### Wave 1: 2개 독립 worktree 병렬 구현 (`claude-opus-5-5`, `xhigh`)

| 워커 / 브랜치 | 담당 파일 | 목표 및 핵심 구현 | Core 예산 |
|---|---|---|---|
| **Track A (`claude-p5-flow`)**<br>`feat/p5-flow` | `src/phys/flow.rs`<br>`src/phys/mod.rs`<br>`src/tui/live.rs`<br>`src/tui/app.rs`<br>`src/tui/view.rs`<br>`src/tui/mod.rs`<br>`src/main.rs`<br>`tests/flow_runner.rs` | **M5.1 OpenROAD / LibreLane 백그라운드 실행기 · TUI 스트리밍 · CLI**<br>• **`src/phys/flow.rs`**:<br>  - `FlowTool { LibreLane, OpenRoad }`, `FlowStage { Floorplan, Place, Cts, Route, Gds }`.<br>  - `FlowConfig`: `tool`, `inputs`, `top`, `include_dirs`, `defines`, `run_dir: Option<PathBuf>`, `lef: Vec<PathBuf>`, `pdk: PdkPreset`, `path_env: Option<OsString>`(테스트 전용 CLI 플래그 없이 Rust 2024에서 안전하게 자식 `PATH` 주입).<br>  - **입력 판별 & 안전한 run 경로(기존 결과·설정 삭제 금지)**:<br>    • `auto`: 단일 `.tcl` → `OpenRoad`, 단일 `.json`/`.yaml`/`.yml` 또는 `.v`/`.sv` 묶음 → `LibreLane`. 서로 다른 형식 혼합 입력은 입구에서 1회 오류 반환.<br>    • **LibreLane config 입력**: 기본은 고유 태그(`sililand-<epoch>-<pid>`)로 `librelane --run-tag <tag> <abs_config>` 실행(`--overwrite` 미사용) 및 `<config_dir>/runs/<tag>` 감시. `--run-dir <dir>` 지정 시 새 빈 디렉터리만 허용하고 `librelane --force-run-dir <abs_dir> <abs_config>`로 원본 config의 `dir::` 기준을 유지하며 `<abs_dir>` 감시.<br>    • **LibreLane RTL(`.v`/`.sv`) 입력**: 새 빈 실행 디렉터리(미지정 시 `temp_dir/sililand-flow-<tag>`)에 `sililand_config.json` 작성(`DESIGN_NAME`은 `--top` 또는 파서가 고른 primary top, `VERILOG_FILES`·`VERILOG_INCLUDE_DIRS`·`VERILOG_DEFINES`를 화면 RTL 파서와 동일하게 전달) 후 `librelane --run-tag <tag> <sililand_config.json>` 실행.<br>    • **OpenROAD `.tcl` 입력**: 호출자 작업 디렉터리를 유지해 내부 상대 `read_lef`/`source`가 깨지지 않게 하고, `openroad -exit <abs_script.tcl>`에 `SILILAND_RUN_DIR=<abs_run_dir>` 환경변수 전달.<br>  - **TUI 진입 전 스폰 확인 & 프로세스 그룹 정리 (`unsafe_code = "forbid"` 준수)**:<br>    • `stdin(Stdio::null())`, `stdout/stderr(Stdio::piped())`, Unix `CommandExt::process_group(0)`으로 TUI 진입 전 `spawn`. `NotFound`면 실행 파일명·설치 안내·(RTL 입력 시) `sililand pnr` 대안을 stderr에 출력하고 종료.<br>    • 스폰 직후 stdout/stderr 각각 독립 리더 스레드가 공유 링 버퍼(`Arc<Mutex<VecDeque<String>>>`, 최근 40줄 + stderr 꼬리)로 비워 파이프 교착 및 UI 채널 적체 방지.<br>    • 단일 감시·감독 스레드가 `Child`를 독점 소유하며 `try_wait`와 `cancel: Arc<AtomicBool>`을 확인. 취소 시 아직 회수되지 않은 자식의 프로세스 그룹(`kill -TERM -<pid>` 후 `child.kill()` + `child.wait()`)을 정리해 하위 도구 고아화 및 `q` 멈춤 방지.<br>  - **단일 스캔 경로 & 완료 게시 규약**:<br>    • 초기 스캔 → 실행 중 250 ms 주기 스캔 → 종료 후 최종 스캔을 한 경로로 수행하고 마지막 `Stage` 전달 뒤 `Done`/`Failed` 전송(`0`개 산출물 정상 종료 시 기대 경로/파일명 안내).<br>    • **LibreLane**: 이번 run의 숫자 접두 단계 폴더(`NN-<step>/state_out.json`)가 유효 JSON으로 파싱될 때만 `def`/`gds` 경로를 읽고, 실제 LibreLane 단계명(`openroad-floorplan`, `*placement*`, `openroad-cts`, `*routing*`, `*-streamout` / `gds` 변경)으로 분류. 이전 단계에서 그대로 물려받은 경로는 건너뛰고 같은 단계에서는 더 큰 단계 번호로 교체.<br>    • **OpenROAD**: `SILILAND_RUN_DIR`의 명시 파일명(`floorplan.def`, `place.def`, `cts.def`, `route.def`, `*.gds`/`.gds2`, `*.tmp` 제외)만 대응. 지정 `--lef`는 시작 시 1회 로드하고, 미지정이면 run 폴더 내 임의 LEF를 합치지 않고 기존 DEF 원점·이름 표시를 사용.<br>• **TUI 통합 (`src/tui/`)**:<br>  - **첫 스냅샷 전 안전 렌더**: `flow.is_some() && phys.is_none()`일 때 단독 Flow는 `ViewMode::Layout` 대기 화면+로그를 그리고(`breadcrumb`/`render_tree`/`module` 미호출), RTL 동반 Split은 `pane_view(true)`가 `ViewMode::Layout`을 유지해 미니 P&R을 잘못 시작하지 않으며 왼쪽 회로도를 즉시 표시.<br>  - **`[`/`]` 및 `tick()`**: Flow가 Layout/Split에 보일 때만 `[`/`]`로 완료 단계를 이동(기존 P&R·RTL Split 속도 키 보존). `needs_tick()`은 `v`로 회로도를 보는 중에도 Flow 실행 중이면 `true`를 유지하고, 이벤트 루프는 연속 입력 중에도 주기 경과 시 `tick()` 호출.<br>  - **무복사 슬롯 교체 & 상태 보존**: `FlowSnapshot.layout: Option<PhysicalLayout>`과 `App.phys`를 소유권 스왑해 100k R-tree 깊은 복사 제거. 정규 레이어명별 `(visible, opacity)` 기억·재적용, `layer_cursor` 이름 추적, 첫 스냅샷에만 물리 창 `fit`, 이후 단계 갱신·`[`/`]` 전환 시 두 카메라 보존 및 `overview`/`phys_levels`/`max_depth` 갱신.<br>  - **대응표 & 선택 정합성**: 현재 표시 중인 단계와 RTL 모듈로 `CrossProbeMap::build` 재구성(과거 단계 열람 중에는 새 백그라운드 단계 지도로 덮지 않음). RTL 선택은 유지하되 `PhysicalCell`/`PhysicalNet`은 유일 이름으로 재매핑하거나 해제해 Inspector 패닉 방지.<br>  - 상단 바 `[Flow: Running|Done|Failed | Stage i/n]` 배지, Inspector 단계 목록+로그 꼬리+선택 정보 공존, `HELP`/`LAYOUT_LEGEND` 갱신, 루트 CLI `about` 현행화.<br>• **테스트 (`tests/flow_runner.rs`)**:<br>  - CLI 바이너리 `Command::env("PATH", ...)`로 `NotFound`·혼합 입력·비어 있지 않은 `--run-dir` 거부 검증.<br>  - `FlowConfig.path_env` 임시 셸 스크립트로 지연 스냅샷(첫 스냅샷 전 `draw` 및 `q` 종료)·LibreLane `state_out.json` 단계 교체(`globalrouting`→`detailedrouting`)·OpenROAD atomic rename·`[`/`]` 왕복(카메라/레이어 유지)·RTL Split View Cross-Probing(DEF→GDS 선택 정리)·하위 프로세스 포함 `Drop` 프로세스 그룹 정리·도구 비정상 종료 오류 검증.<br>  - 실제 로컬 `librelane`/`openroad`용 `#[ignore]` 스모크 테스트 1건. | ~500줄 |
| **Track B (`claude-p5-bench`)**<br>`feat/p5-bench` | `Cargo.toml` *(dev-dep + `[[bench]]`)*<br>`Cargo.lock`<br>`tests/common/gds_gen.rs`<br>`tests/phys_hier_perf.rs` *(생성기 공유)*<br>`benches/sililand_bench.rs` | **M5.2 `criterion` 벤치마크 스위트**<br>• `Cargo.toml`에 `[dev-dependencies] criterion = "0.5"` 및 `[[bench]] name = "sililand_bench" harness = false` 추가.<br>• `tests/phys_hier_perf.rs`의 104,000 폴리곤 AREF/flat `.gds` 작성 함수만 `tests/common/gds_gen.rs`로 분리해 `tests/phys_hier_perf.rs`와 `benches/sililand_bench.rs`가 `#[path]`로 공유(기존 11개 테스트 무변경 통과, 공개 `src/` API 오염 없음).<br>• `benches/sililand_bench.rs` 4개 그룹:<br>  1. `parse_verilog`: `04_rv32i_mini/` 다중 Verilog 파싱 + `01_alu_gates.json` Yosys JSON 파싱.<br>  2. `schematic_layout`: `04_rv32i_mini`의 `cpu_core`(자식 모듈 명시) + `01_alu_gates.json` Sugiyama 배치·배선.<br>  3. `pnr_pipeline`: `02_alu_hier.v` (`alu_top`) 미니 P&R 전체 실행.<br>  4. `phys_100k`: 두 104k `.gds` 파일을 제품 `load_gds`로 루프 밖에서 1회 로드한 뒤 전체/확대 `query_viewport`, `overview_scene`, `HalfBlockSurface::render`, `rasterize_scene` 측정.<br>• `cargo bench --no-run` 및 `cargo bench --bench sililand_bench -- --quick` 통과 검증. | ~180줄 |

### Wave 2: 문서화 · 실제 SVG/TUI 프리뷰 · 정적 `musl` 릴리스 (`main`)

Wave 1 병합 및 전체 테스트·벤치마크 통과 후 `main`에서 수행한다.

| 항목 | 담당 파일 | 목표 및 핵심 구현 |
|---|---|---|
| **M5.3 README & 정적 바이너리 패키징** | `.gitignore`<br>`Cargo.toml` *(`readme = "README.md"`)*<br>`README.md`<br>`docs/assets/*.svg` | • `.gitignore`에 `!docs/assets/*.svg` 추가.<br>• `./target/release/sililand export`로 실제 SVG 4종 생성(`docs/assets/rv32i_schematic.svg`, `alu_plotter.svg`, `alu_pnr.svg`, `alu_sky130_layout.svg`) + `TestBackend` 실제 TUI 화면 캡처(Split View) 텍스트 스니펫 수록.<br>• `README.md`: 소개, SVG 프리뷰 및 TUI 화면, 설치(`cargo install --path .`, Linux `musl` 정적 빌드), 모드별 CLI 퀵스타트(`schematic`, `pnr`, `layout`, `flow` OpenROAD atomic `write_def`+`rename` 예시 포함, `export`), `src/tui/view.rs::HELP`와 일치하는 키바인딩 표, 실측 벤치마크 표(하드웨어·타깃·캔버스·단위 명시; Criterion 평균과 `phys_hier_perf` release 최악 프레임·`VmHWM` 구분 표기), 아키텍처 요약.<br>• 정적 바이너리 실제 빌드 및 검증: `cargo build --release --target x86_64-unknown-linux-musl` → `readelf -l`(`PT_INTERP` 없음)·`readelf -d`(`DT_NEEDED` 없음)·`--version` 확인 → `target/sililand-0.1.0-x86_64-unknown-linux-musl.tar.gz` 아카이브 생성 및 `cargo package --list` 대조. |

---

## 3. 가드 목록 (Added Guards)

| Guard | 일반 사용에서 발동하는 조건 | 사용자가 보는 결과 |
|---|---|---|
| TUI 진입 전 실행 파일 `NotFound` 오류 | `librelane` 또는 `openroad`가 설치되지 않은 머신에서 `sililand flow` 실행 | 화면 깜빡임 없이 stderr에 누락 실행 파일명, 설치 안내, (RTL 시) `sililand pnr` 대안을 출력하고 종료 |
| 비어 있지 않은 `--run-dir` 거부 및 고유 `--run-tag` | 사용자가 기존 결과/설정이 있는 디렉터리를 `--run-dir`로 지정하거나 같은 설계를 재실행 | 이전 run 결과나 `config.json`이 삭제되지 않고, 새 run 태그 또는 빈 디렉터리 안내를 받는다 (§3 사용자 데이터 보호) |
| 입력 형식 혼합 거부 | `sililand flow`에 `.tcl`과 `.v`를 섞거나 `--tool openroad`에 `.v`를 지정 | 실행 전 입구에서 허용되는 입력 형식과 도구 선택을 한 번 안내 |
| 프로세스 그룹 단위 종료 (`FlowHandle::drop`) | 장시간 실행 중 `q` 또는 `Ctrl+C`로 TUI를 종료 | 자신이 띄운 자식 및 하위 도구까지 정리해 고아 프로세스를 남기지 않는다 (§3 소유권) |
| 게시 시점 기준 파싱 & 깨진 파일 보고 | 외부 도구가 산출물을 쓰는 도중 스캔이 겹치거나 최종 파일이 손상됨 | LibreLane은 유효 `state_out.json` 뒤, OpenROAD는 atomic rename된 파일만 읽으며 실행 중 미완성 파일은 다음 주기에 재시도하고 종료 시 남은 손상 파일은 경로·원인을 보고 |
| 공유 링 버퍼(최근 40줄) | 대용량 로그를 출력하는 실제 P&R 실행을 모니터링 | 파이프가 막히지 않고 TUI 메모리 증가 없이 Inspector에 최신 로그를 표시 |

---

## 4. 의도적으로 뺀 항목과 결과 (Left Out, and the Result)

- **내장 OpenROAD Tcl 스크립트 자동 생성기 및 PDK 경로 탐색**: `--tool openroad`는 사용자가 준비한 `.tcl` 스크립트를 직접 실행하며, 자동 플로우는 `--tool librelane`을 사용한다.
- **Docker / Nix 컨테이너 래퍼 내장**: `PATH`의 로컬 실행 파일만 호출한다. 컨테이너 사용자는 래퍼 스크립트를 `PATH`에 두거나 생성된 `.def`/`.gds`를 `sililand layout`으로 연다.
- **플로우 재개(Resume)·작업 큐·상태 DB**: 한 번에 하나의 로컬 실행을 스트리밍하며, 수정 후 새로 실행하면 새 run 태그로 시작한다.
- **임의 LEF 폴더 자동 병합**: `--lef`를 주지 않은 DEF는 run 폴더 안의 임의 LEF를 긁어 모으지 않고 기존 원점 마커·인스턴스명·실제 배선으로 표시한다.
- **테스트 전용 `--bin` CLI 플래그 및 OS별 배포 패키지(Homebrew/deb/RPM/CI 매트릭스)**: 테스트는 자식 `PATH` 주입(`Command::env` / `FlowConfig.path_env`)을 쓰고, 배포는 `cargo install --path .`와 정적 Linux `musl` 아카이브를 제공한다.
