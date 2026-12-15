# `sililand` Phase C 상세 구현 계획서 (v2.0): 릴리스 위생 · 성능 마무리 · 구조 정리

```text
Goal: Phase B(분석·압축 로더)와 병렬로 C1(Quick-Win 정비) · C2(DieMap 래스터 가속 + 비동기 로딩) · C3(app.rs 모듈 분리)를 파일 충돌 없이 구현한다.
Size (Core + 배선·가드 기준 — 테스트·순수 이동 별도 집계, RC06/RB06):
  - C1: 목표 ~60줄 (3x 중단선 180줄)
  - C2: 목표 ~240줄 (3x 중단선 720줄; 배선 포함 3배 초과 전 중복 축소)
  - C3: 신규 로직 0줄 (원본 3,423줄 순수 이동 — 동작 변경 0건, 29개 단위 테스트 보존)
Don't:
  - 신규 Cargo 의존성 추가 금지 (기준 커밋 dfaf22e 대비 git diff -- Cargo.toml Cargo.lock 비어 있음)
  - unsafe 코드 금지 ([lints.rust] unsafe_code = "forbid")
  - 기존 공개 구조체(CellMeta, CellLibrary, Design, Module, Instance, ViewerOptions, LabGuide, DieMap, DieTile) 외부 필드·리터럴·시그니처 파괴 금지
  - 기존 키바인딩 및 792개(Windows) / 794개(Ubuntu) 기존 테스트 동작 변경 금지
  - Wave 1에서 타 트랙 독점 파일 편집 금지 (아래 §1 표 준수)
Done when:
  - 각 브랜치 독립 게이트(fmt / clippy -D warnings / cargo test --locked) 통과
  - 통합 후: cargo bench --locked --no-run + cargo build --release --locked + RC06 실측(5k 인터리브 Verilog 폴백 0회·중앙값 < 30 ms, 1500×900 DieMap 동조건 실측·정확성 검증)
  - 실제 터미널에서 스피너 취소/에러 후 프롬프트·stderr 복구 확인
Objections: 본 문서 §5(Added Guards / Left Out) 및 §6(Codex 검수 반영 추적표 FC01–FC12, RC01–RC06) 참조
```

- **문서 버전**: **v2.0** (Codex `gpt-6.3-astra` `xhigh` 독립 검수 필수 12건 + 보완 6건 전건 반영 완료)
- **독립 검수 보고서**: [docs/REVIEW_C_HYGIENE.md](file:///C:/Users/user/source/sililand/docs/REVIEW_C_HYGIENE.md)
- **짝 계획서 (병렬 진행)**: [docs/PHASE_B_ANALYSIS_PLAN.md](file:///C:/Users/user/source/sililand/docs/PHASE_B_ANALYSIS_PLAN.md)
- **기준 커밋**: `main` `dfaf22e` (`v0.5.0`, Rust Edition 2024, `rustc 1.99.1`, `unsafe_code = "forbid"`)

---

## 1. Phase C + Phase B 병렬 실행 매트릭스 (Wave 0 → Wave 1 → Merge → Wave 2, FC01 · FC02 · FC06 · FB01)

`C3`가 `src/tui/app.rs`를 분리하므로, `app` 배선은 **Wave 2**로 몰고, **Wave 0**에서 공용 `LayerId` 3종을 먼저 확정해 **Wave 1의 6개 worktree 브랜치가 모두 독립적으로 컴파일·테스트 통과**하도록 한다.

| 시점 | 트랙 | 브랜치 | 독점 소유 파일 (빈 스텁 없음) | 비고 |
|---|---|---|---|---|
| **Wave 0** *(선행 커밋)* | **Base** | `main` | `src/scene.rs` (`LayerId` 21..=23, `is_overlay()`, `Layer` 3생성자) | B2·B3 독립 빌드 기반(실제 상수만, B2 LOC 귀속) |
| **Wave 1** | **C1** | `feat/c1-hygiene` | `.github/workflows/release.yml`, `src/tui/cross_section.rs`, `src/verilog/fast.rs`, `tests/a3_palette_lab.rs` | `open_cross_section_at` 서명 유지, `try_parse_reader` 노출 |
| **Wave 1** | **C2** | `feat/c2-perf-load` | `src/phys/die_map.rs`, `src/render/{pixel,raster}.rs`, `src/tui/{loading,mod}.rs`, `tests/die_map_perf.rs` | `tui/mod.rs`에 `pub use loading::{run_with_spinner, LoadOutcome, ASYNC_LOAD_MIN_BYTES};` |
| **Wave 1** | **C3** | `feat/c3-app-split` | `src/tui/app.rs` → `src/tui/app/{mod,overlays,navigation,pane,tests}.rs` | `src/tui/mod.rs` 무변경! |
| **Wave 1** | **B1** | `feat/b1-gzip` | `src/io.rs`, `src/lib.rs`(+`pub mod io;`), `src/{liberty,yosys,verilog}.rs`, `src/phys/{def_lef,gds,oasis,spef,drc,pdk,techmap,flow}.rs`, `src/sta/{sdc,sdf}.rs`, `src/sta/timing.rs`(**442행 `load_timing`만**), `src/vcd/parser.rs`, `src/main.rs`(확장자·출력 보호), `tests/gzip_io.rs` | `fast.rs`·`tui/mod.rs` 미편집 |
| **Wave 1** | **B2-core** | `feat/b2-analysis-core` | `src/phys/congestion.rs`, `src/phys/mod.rs`(+`pub mod congestion;`), `src/power/{mod,saif,report_power,activity,overlay}.rs`, `src/lib.rs`(+`pub mod power;`), `fixtures/synopsys/{alu.saif,alu_power.rpt}`, `tests/congestion_power.rs` | `PhysRef::Component`/`Net` 사용 |
| **Wave 1** | **B3-core** | `feat/b3-cts-core` | `src/sta/cts.rs`, `src/sta/timing.rs`(**`parse_timing_with_cts`만, 442행 제외**), `src/sta/overlay.rs`(기존 이름 해석기 `pub(crate)`만), `src/sta/mod.rs`(+`pub mod cts;`), `fixtures/synopsys/alu_cts_timing.rpt`, `tests/cts_skew.rs` | `timing.rs` `load_timing` 미편집 |
| **통합** | **Merge** | `main` | `C3 → C1 → C2 → B1 → B2-core → B3-core` 병합 + `src/lib.rs` 1줄 병합 + `src/verilog/fast.rs` `File::open` → `crate::io::open_maybe_gz` **1회 교체** (기존 64 KiB `BufReader` 유지) | 미사용 `File` import 제거 |
| **Wave 2** | **BC-TUI** | `feat/bc-tui-wiring` | `src/tui/app/{mod,overlays,navigation}.rs`, `src/tui/{mod,input,view,inspector,modals,palette,waveform,sandbox}.rs`, `src/main.rs`(`--saif`/`--power`·단일 읽기 `--timing`·대형 파일 스피너), `src/lab.rs`(Lab 3·6 CTS 연계), `README.md`, `tests/{tui_lab,tui_labels,tui_sta,tui_drc,tui_spef_rc,synopsys_tui,a3_palette_lab,tui_bc_analysis}.rs` | `.json.gz` `tui/mod.rs:135` + Help 51/52 + 팔레트 41 |

> **릴리스 단위**: 기본안은 Wave 2까지 완료 후 **`v0.6.0`** 1회 릴리스. *(만약 C1–C3만 먼저 `v0.5.1` 태그를 찍으면 C2 스피너의 CLI `main.rs` 연결은 아직 미포함 상태임을 명시한다.)*

---

## 2. Track C1 — Quick-Win 정비

### C1.1 `.github/workflows/release.yml` Action 버전 통일 (RC01)
- [release.yml](file:///C:/Users/user/source/sililand/.github/workflows/release.yml#L206)은 이미 `id-token: write` + Node 24 + `npm >= 11.5.1` + 토큰 미주입으로 npm Trusted Publishing(OIDC) 조건을 충족하므로 인증 설정은 변경하지 않는다. `ci.yml`과 `release.yml`의 나머지 고정 액션 SHA(`checkout`, `rust-cache`, `setup-node`, `upload-artifact`, `attest-build-provenance`/`attest`, `action-gh-release`)는 모두 Node 24임을 확인했다.
- **수정**: [release.yml:313](file:///C:/Users/user/source/sililand/.github/workflows/release.yml#L313)의 `actions/download-artifact@d3f86a106a0bac45b974a628896c90dbdf5c8093 # v4` SHA·주석만 218행과 동일한 **`actions/download-artifact@9000827ccba6bdab643e8b6fd33ac0654aef8333 # v8.0.2`** 로 교체한다(`path: release-assets`, `pattern: binary-*`, `merge-multiple: true`, digest 불일치 기본 오류 유지). 다음 릴리스 태그에서 6개 아카이브 + `SHA256SUMS.txt` + 증명을 확인한다.

### C1.2 `80×24` Lab 8 (`xsec`) 단면 도크 초기 커서 자동 스크롤 (FC03)
- **실측 구조 (`80×24`, Lab 8 `alu_icc2.def`)**: 도크 높이 8, 테두리 안 28×6, `plot` 22×5 (`rows = shown = 5`). 재료 9층 + Si = `total = 10`. `met2`/`via2`/`met3`의 아래부터 센 행은 `5`/`6`/`7` (`scroll_row = 아래쪽 숨긴 수`, `first = total - shown - scroll_row`).
  - `scroll_row = 0` (`first = 5`): `VIA, M1, LI1, POLY, Si` (기존)
  - `scroll_row = 4` (`first = 1`): `V3, M3, V2, M2, VIA` (목표)
  - `PgDn` 후 `scroll_row = 3` (`first = 2`): `M3, V2, M2, VIA, M1`
- **수정 (`src/tui/cross_section.rs`)**:
  - `CrossSectionState`에 비공개 `center_cursor_layer: bool` 추가(`open_cross_section_at`에서만 `true`, `CrossSectionState::new`는 `false`; 이미 비공개 `cached` 필드가 있어 외부 리터럴 무영향).
  - `render_cross_section`에서 `cached` 확인 및 `inner.height >= 2` 크기 검사 통과 후 `plot_area`를 설정한 직후(`plot.height == 0` 중복 검사 불필요), `center_cursor_layer`가 `true`이면 `false`로 소비하고 `cursor_range()`의 닫힌 구간과 겹치는 `section.spans_by_layer`의 행(`stack_idx + 1`) 최솟값 `lo`·최댓값 `hi`를 구한다.
  - 공식: `cs.scroll_row = ((lo + hi) / 2).saturating_sub(shown / 2).min(total - shown);` (겹침 없으면 `0`).
  - 빈 도크·좁은 첫 프레임(조기 반환)에서는 플래그를 소비하지 않는다.
- **테스트 (`tests/a3_palette_lab.rs`)**:
  - 직접 실행(`H::lesson(8, 80, 24)`)과 `M→8` 직후 렌더 버퍼의 **도크 축 열(`plot.x - 6`부터 5열)** 에서 `M3`, `V2`, `M2` **세 행이 모두** 보임(`scroll_row == 4`)을 확인(Inspector 텍스트와 혼동 금지!).
  - `PgDn` 후 두 번 연속 그려도 `scroll_row == 3` 유지 확인.
  - `0×0 → 80×24` 전환 시 `scroll_row == 4` 확인과 재포커스 후 `PgDn` 검증을 분리(`0×0`에서 숨은 도크가 `Canvas`로 포커스를 돌리므로). 일반 `X`의 `tests/cross_section.rs:818-845` 동작 보존.

### C1.3 `src/verilog/fast.rs` — 인터리브 비포트 넷 선언 허용 (FC04 · FC05 · FC06 · RC06)
- **근거**: [src/verilog/fast.rs:597-602](file:///C:/Users/user/source/sililand/src/verilog/fast.rs#L597-L602). 현재 `tests/sim_sandbox.rs:671-676`의 5k 인터리브 넷리스트는 release에서 `756–764 ms`(`sv-parser` 폴백)가 걸린다.
- **핵심 반례 반영 (`FC04`, `FC05`)**:
  - **NetId 순서 역전 (`FC04`)**: `module m; X u(.A(b)); wire a; endmodule`처럼 `a != b`여도 암시적 넷 `b`가 이미 생성된 뒤 `wire a;`를 허용하면 `nets = [b, a]`가 되어 `sv-parser`(`[a, b]`)와 `NetId`가 뒤집힌다!
  - **암시적 미생성 참조 (`FC05`)**: `module m; wire w = b; wire b; endmodule`, `module m; X u(.clk); wire clk; endmodule`, `assign` RHS는 암시적 넷을 만들지 않으므로 미해결 이름을 별도 기록해야 한다.
- **수정**:
  - 모듈마다 2개 상태만 유지(모듈 진입 시 초기화):
    1. `created_implicit: bool` — `implicit = true` 해석(`assign` LHS, 게이트 단자, 명명/위치 포트 식 — `.A()`/빈 슬롯/타입명/인스턴스명/포트 라벨 제외)으로 **암시적 넷이 1개라도 생성되면 `true`**.
    2. `unresolved_refs: HashSet<SmolStr>` — `implicit = false` 해석(`assign` RHS, 선언 초기화 RHS, 축약 포트 `.clk` — `m.consts` 제외, `\a `==`a` 정규화, 대소문자 구분)에서 아직 선언되지 않은 이름 기록.
  - `seen_connection |= self.declaration(...)?`로 연결 사실을 유지(**`||` 단락 금지!**).
  - `seen_connection == true` 이후 새 선언 규칙:
    - `created_implicit == true`이면 **즉시 `return None` (폴백)**.
    - `port == true` 또는 `parameter`/`localparam` 또는 허용 목록(`wire`, `tri`, `supply0`, `supply1`, `reg`, `logic` — `wand`/`wor`/`uwire`/`tri*` 등 기존 `net_type` 허용 여부 명시) 밖이면 `return None`.
    - 새로 여는 구간(`seen_connection == true`)의 선언 초기화(`wire w = expr;`)와 중복 선언(이미 존재하는 넷명)은 `return None` (기존 `seen_connection == false` 구간의 `inout p; tri p;`, `output y; reg [3:0] y;`, `wire x, w = a & b;` 동작은 100% 유지!).
    - 선언하려는 각 이름이 `unresolved_refs`에 있으면 `return None`.
  - 기존 `parse(impl BufRead, &Path, &mut Vec<Module>) -> FastOutcome`을 `pub(super) fn try_parse_reader`로 노출(`try_parse_file`·`try_parse_str` 공용). `File::open → open_maybe_gz` 교체는 **Wave 1→2 통합 단계에서 1회만** 수행(`FC06`).
- **테스트 & 실측**: `module m; X u(.A(b)); wire a;`, `assign y=1'b0; wire a;`, `wire w=b; wire b;`, `X u(.clk); wire clk;`, `wire a; X u(a); wire a;` 전부 `falls_back`, 선언 후 연결 인터리브 5k 축소본 `parsed_alike` + 폴백 호출 0회 확인. `--release`에서 `sandbox_release_timing` 반복 중앙값 `< 30 ms` + 폴백 0회 확인.

---

## 3. Track C2 — Optical Die 고해상도 래스터 가속 & 비동기 로딩

### C2.1 `DieMap` 행 단위 셰이딩 & 픽셀 블렌드 가속 (FC07 · RC03 · RC04 · RC06)
- **수치 반례 반영 (`FC07`)**: 256칸 최근접 `PALETTE_LUT`는 최대 **2 LSB 오차**(`(133,97,150)`→`(135,98,151)`)로 기존 HalfBlock `assert_eq!`까지 깨고, `f32` `u` 누적도 1500열에서 2 LSB 드리프트가 난다.
- **수정**:
  - 공개 `pub fn shade_uv(&self, u: f32, v: f32) -> Rgba`는 시그니처와 연산 순서를 100% 유지한다.
  - **`pub(crate)` 행 셰이더 (`src/phys/die_map.rs`)**:
    - 외부에 길이 불일치 위험이 있는 raw 슬라이스 API를 공개하지 않는다.
    - 좌표 진행은 **`f64` 시작점·증분**을 유지해 열마다 `as f32` 변환한다.
    - `u`/`v` clamp는 타일 축 인덱스에만 적용하고 `angle = u * 0.55 + v * 0.35 - 0.45`에는 원래 `u`/`v`를 유지한다. `d == 0.0`이면 즉시 `SILICON_BASE` 반환.
    - `shade_uv`와 동일한 4구간 팔레트 식을 분기 없이 직접 선택하고(역수 상수 사전 계산, `phase`는 `phase - phase.floor()`로 음수·`1.0` 경계 처리; 만약 LUT를 쓴다면 반드시 인접 값 선형 보간 + 마지막 구간 닫힘 + 256 인덱스 방어 후 `shade_uv`와 동일 오차 검증!), 행당 `r0, r1, fy` 1회 계산 후 수직 보간을 타일 행 버퍼(최대 `256`타일 = 4 KiB 스택 배열; `width > 256` 공개 `DieMap`은 기존 `shade_uv` 스칼라 경로로 폴백, `RC04`)에 1회 적재한다.
  - **베젤 호이스팅 & 스크래치 (`src/render/pixel.rs`, `src/render/raster.rs`, `RC03 · RC04`)**:
    - 중심 기준 `ceil(a - 0.5)`와 반열린 `[c0, c1)`·`[r0, r1)` 유지. 빈 교집합 스킵.
    - 위/아래 베젤 행(`y == r0`, `y == r1 - 1`)은 전체를 **한 번만** 처리(1행/1열/1×1 다이 중복 블렌드 금지!).
    - 중간 행은 화면에 보이는 원래 양끝(`x == c0`, `x == c1 - 1`)과 내부 열 범위를 분리해 처리(클리핑되어 `c0 < 0`이면 0열은 내부 픽셀!).
    - **무할당 고정 폭 청크(예: 128 또는 256픽셀 스택 버퍼)** 로 `u` 열 표와 `Rgba` 행을 처리해 `PixelScratch`/`RasterScratch` 상주 메모리를 늘리지 않고 `5.4 MB` 전체 복사본도 만들지 않는다(또는 scratch 재사용 시 상주량 실측). `gfx.rs` 무변경.
- **검증 (`tests/die_map_perf.rs`)**:
  - `0/0.30/0.62/0.85/1` 위상 경계, 급격한 `2×2` 경계, 클리핑·`1×N`·`N×1`·`1×1`·화면 밖·`mix=1`/중간 `mix`에서 기존 `shade_uv`와 비교(기존 HalfBlock `assert_eq!` 100% 통과, 전 픽셀 오차 `<= 1` LSB).
  - `--release` 동조건 실측(`RC06`): `Rect::new(0, 0, 150, 45)`, 글꼴 `(10, 20)`, 기본 카메라, `bounds (0,0)–(150,45)`, 빈 scene + 밀도 높은 `256×256` `DieMap`, `die_view = true`, `mix = 1` (준비·정답 비교·인코딩 제외, 예열 후 반복 중앙값, 변경 전 기준값과 비교 기록).

### C2.2 대형 파일 비동기 로딩 & 스피너 (`src/tui/loading.rs`, `src/tui/mod.rs`, FC08 · FC09 · FC10 · RC05)
- **공개 진입점 고정 (`FC08`)**:
  - `src/tui/mod.rs`에 `mod loading; pub use loading::{ASYNC_LOAD_MIN_BYTES, LoadOutcome, run_with_spinner};` 재노출(`main.rs`는 별도 바이너리 크레이트).
  - 기존 5개 공개 `run*` 시그니처와 `ViewerOptions` 유지. 내부 본문을 공유해 주 스레드가 **최초 대체 화면 진입 전** `TerminalCaps::for_surface`와 `resolve_surface`/`resolve_pnr_surface`를 1회만 실행한다.
  - 작업 스레드(`Send + 'static`)에는 소유한 경로/설정만 넘기고 `Send`인 설계·레이아웃·분석 데이터만 반환한다(`App`·`Box<dyn RenderSurface>`·`watcher` 생성은 주 스레드; `--watch`용 `LoadConfig` 보존).
- **스피너 상태 머신 & 터미널 복구 (`FC09`)**:
  - `ASYNC_LOAD_MIN_BYTES = 4 * 1024 * 1024` (Wave 2에서 대화형 RTL·자동 물리·명시적 layout/Split 세 경로의 직접 지정 주 파일 + compare/RTL/lib/LEF/layer-map/분석 입력 디스크 크기 합산으로 판정; `.gz`는 저장 크기 기준이며 이중 순회·사전 해제 없음, `RC05`).
  - `stdin` **또는** `stdout` 중 한쪽이라도 non-TTY이면 화면/raw/이벤트를 생략하고 `rx.recv()`로 대기.
  - **150 ms 유예 기간**: `rx.recv_timeout(150 ms)`에서 `Ok(result)`는 오류여도 화면 진입 없이 즉시 `Ready(result)` 반환; `Timeout`일 때만 대체 화면 진입; `Disconnected`는 즉시 `join()`해 panic 재전파 또는 오류 반환.
  - **100 ms 루프**: `TryRecvError::Disconnected`를 반드시 `Empty`와 분리해 `join()` 처리.
  - **부분 진입·복구 `Drop` 가드**: `enable_raw_mode()` 성공 직후 즉시 가드 생성(정상·오류·취소·unwind 모두 커서 표시→대체 화면 이탈→raw 해제 순서로 실행, 앞 실패가 뒤 복구를 막지 않음). 기존 `restore_terminal`과 단일 panic hook을 공유하되 비활성·non-TTY에 제어 문자를 보내거나 hook을 중첩하지 않는다.
  - **취소**: `KeyEventKind::Press`의 `Esc`, `q`, `Ctrl+C`만 취소(`Release`/`Repeat` 무시). 취소 시 `join()`으로 대기하지 않고 터미널 복구 후 `LoadOutcome::Cancelled` 반환(워커 `send` 실패 `.unwrap()` 금지; CLI 종료 코드 `0` 통일).
- **외부 프로세스·진단 격리 (`FC10`)**:
  - 외부 **`--yosys`** 합성은 자식 프로세스·임시 JSON 정리 보존을 위해 **기존 동기 실행 유지**.
  - `design.diagnostics` 경고 출력은 터미널 복구 후 주 스레드에서 1회 실행(대체 화면 위에 `eprintln!` 금지).
  - 공유 `load_layout`·`load_design` 내부에는 스피너를 넣지 않아 `lab`·`export`·`flow`·`pnr`·`--watch`에 일절 간섭하지 않는다.
- **테스트**: 준비된 채널과 짧은 유예 시간으로 즉시 성공/실패, Timeout 후 성공/실패, 양 시점 `Disconnected`, 부분 진입 실패, `Press`/`Release`, 빈 카드 영역 검증.

---

## 4. Track C3 — `src/tui/app.rs` (3,423줄) 모듈 분리 (FC11 · FC12)

- **순수 구조 이동 — 동작·공개 API 변경 0건, `src/tui/mod.rs` 무변경**.
- 원본 `src/tui/app.rs` (`1–2028` 제품 + `2029–3423` 테스트 1,395줄 = 3,423줄)을 `src/tui/app/` 아래 5개 파일로 옮기고 이전 `src/tui/app.rs`를 삭제한다:
  - `src/tui/app/mod.rs`: `mod pane; mod overlays; mod navigation; #[cfg(test)] mod tests; pub use pane::PaneState;` + `Focus`, `ViewMode`, `DieViewMode`, `LayoutState`, `CompareState`, `Scroll`, `App` 구조체, 생성자, `apply_options`, `reload`/`reload_with_sim_meta`, 단순 getter/setter.
  - `src/tui/app/pane.rs`: `PaneState`, `CameraHistory`, `advance_camera`, `render_camera`, `snap_display`, `record`, `step_history` (내부 헬퍼 `camera_differs`/`step_display`/`display_camera` 동반 이동해 비공개 유지).
  - `src/tui/app/overlays.rs`: `set_spef`/`toggle_rc_heatmap`, `set_sta`, `set_drc`/`toggle_drc`/`step_drc`, `toggle_die_view`, `cycle_label_mode`, `refresh_overlays`, `reapply_schematic_overlays`, `cone_*`/`toggle_cone`, `bump_overlay`, `layout_rc`/`layout_overlays`/`layout_drc`.
  - `src/tui/app/navigation.rs`: `select_ref`, `clear_selection_and_cones`, `set_compare`, `center_opposite`, `set_view`, `rebuild_schematic`, `toggle_pg`, `cycle_surface`, `fit`/`fit_pane`/`set_canvases`/`center_pane*`, `goto`/`drill_down`/`go_up`/`open_path`, `hierarchy`/`tree_rows`, `requery`, `export`, `pane_view`/`right_active`/`set_focus`.
  - `src/tui/app/tests.rs`: 기존 **2031–3422행 본문만** 이동(중복 `mod tests { ... }` 금지! 2043행 및 중첩 lab의 `use super::*` 유지; `use crate::tui::*` 일괄 치환 금지).
- **가시성 규칙 (`FC11`, `FC12`)**:
  - `app/*.rs`로 내려간 항목 중 `src/tui/{mod,input,view,palette,cross_section,sta_state,...}.rs` 등 `tui` 형제가 호출하는 필드·메서드(`surface`, `canvas`, `scene_gen`, `record`, `step_history`, `snap_display`, `pane_optical_active`, `set_canvases`, `set_focus`, `canvas_size`, `refresh_overlays` 등)는 **`pub(in crate::tui)`** 로 승격(`pub(super)`는 `app`까지만 보임!).
  - `app` 내부 자식 간 공유(`PaneState::new`/`place`/`fitted`/`history`, `CameraHistory`, `layout_rc`/`layout_overlays`/`layout_drc`, `put_schematic`, `cone_seed`/`pane_cone`, `snap_displays`, `relayout`/`reset_history`, `file_stem`)만 `pub(super)`로 제한.
  - 검증: `tui::app::tests` 29개 통과 + 공개 re-export·외부 import 무변경 + 추적 파일 누락 없음.

---

## 5. 가드·과설계 감사 (Anti-Defensive Build)

### Added Guards
| Guard | 정상 도달 조건 | 사용자 결과 |
|---|---|---|
| `download-artifact@v8.0.2` digest 검사 + 기존 OIDC | 릴리스 아카이브 다운로드·게시 | 손상 시 증명 생성 중단, 별도 토큰·재시도 없음 |
| `center_cursor_layer` 1회 소비 | Lab 8 첫 유효 도크 렌더(좁은 창 지연) | `M3/V2/M2` 표시 후 수동 스크롤 방해 없음 |
| `fast.rs` `created_implicit` + `unresolved_refs` + 연결 뒤 제한 | 인터리브 `wire`, 전방 참조, 늦은 포트/중복/초기화 | 모호한 입력은 동일 IR을 만드는 `sv-parser`로 폴백 |
| `die_map` `width > 256` 스칼라 폴백 + `d==0` + 단일 블렌드 베젤 | 공개 `DieMap`, 1×1/클리핑 다이, `mix < 1` | 기존 색과 오차 계약 유지, 5.4 MB 복사본 없음 |
| 4 MiB + 150 ms 유예 + non-TTY + `Disconnected` join + `Drop` 복구 | 작은 파일, 빠른 대용량, 파이프, 취소, 워커 panic | 깜빡임·행·터미널 깨짐·stderr 손실 없음 |
| `--yosys` 동기 유지 + 복구 후 `diagnostics` 출력 | 외부 Yosys 합성, 경고 포함 RTL | 자식 프로세스·임시 파일 누수 및 화면 오염 없음 |

### Left Out
- **npm OIDC 인증 및 `ci.yml` 변경**: 이미 조건 충족.
- **파서 내부 취소 토큰·범용 스레드 풀·로드 영수증**: CLI 취소는 터미널 복구 후 프로세스 종료로 회수.
- **`C3` 내 로직 변경·상태 통합**: 순수 이동만 수행.

---

## 6. Codex 독립 검수 반영 추적표 (`docs/REVIEW_C_HYGIENE.md`)

| ID | 반영 위치 | 핵심 해결 요약 |
|---|---|---|
| **FC01** | §1 | Wave 0 `scene.rs` 선행 커밋, 브랜치별 자체 `pub mod`, `PhysRef::Component` 교정 |
| **FC02** | §1 | Wave 2 소유표에 `waveform.rs`·`sandbox.rs` 추가(실제 범위/데이터 변경 시만 재집계) |
| **FC03** | §2 (C1.2) | 정확한 `scroll_row` 중앙 공식, 좁은 창 비소비, 도크 축 `plot.x-6`에서 `M3/V2/M2` 3행 및 `PgDn` 검증 |
| **FC04** | §2 (C1.3) | 암시적 넷 1개라도 생성 시 이후 선언 전체 폴백(`NetId` 순서 보존) |
| **FC05** | §2 (C1.3) | `implicit=false` 미해결 참조(`assign` RHS, 초기화 RHS, `.clk`) 추적, `\|=` 비단락, 기존 선언 구간 보존 |
| **FC06** | §1, §2 (C1.3) | `try_parse_reader(impl BufRead)` 노출, 통합 시 `File::open` 1회 교체(64 KiB `BufReader` 유지), 원본 경로 진단 |
| **FC07** | §3 (C2.1) | 최근접 LUT·`f32` 누적 배제, `f64→f32` 좌표 + 정확 4구간/선형 보간 + HalfBlock `assert_eq!` 보존 |
| **FC08** | §3 (C2.2) | `tui/mod.rs` `pub use`, 주 스레드 선행 `for_surface`, `Send` 데이터만 반환, 내부 본문 공유 |
| **FC09** | §3 (C2.2) | 150 ms 전후 `Disconnected` `join()`, stdin/stdout 모두 TTY 검사, raw 직후 `Drop` 가드, `Press`만 취소(exit 0) |
| **FC10** | §3 (C2.2) | `--yosys` 동기 유지, `diagnostics` 복구 후 출력, 공유 `load_*` 비간섭 |
| **FC11** | §4 (C3) | `app/*.rs`의 `tui` 형제 가시성 `pub(in crate::tui)` 적용, `pub use pane::PaneState;` |
| **FC12** | §4 (C3) | `app` 내부 경계 가시성 표기, `tests.rs` 2031–3422 본문만 이동(중복 `mod tests` 방지), `use super::*` 유지 |
| **RC01–06** | §1–§4 | `release.yml:313` 단일 교체, Help/팔레트 순서, 단일 블렌드 베젤, 무할당 청크/`width>256` 폴백, 4 MiB 합산, 동조건 release 실측 |
