# `sililand` Phase P3 구현 계획서 (v2.0 — 독립 검수 반영본)

본 문서는 P0·P1·P2 병합 완료 후 수행하는 **Phase P3 (TUI 모듈 분해 · 렌더러 계약 및 게이트 기하 단일화 · CLI 일관성 및 검증 · Mini P&R ↔ Physical Layout/DEF 브리지)** 병렬 실행 계획서다.  
기준 커밋 `99cd741`(Edition 2024, `Cargo.toml` `[lints.rust] unsafe_code = "forbid"`, 라이브러리 1개 + 바이너리 1개 + 통합 테스트 타깃 17개 + 벤치 1개) 및 독립 검수([REVIEW_P3.md](REVIEW_P3.md)) 지적 18건과 P0~P2 최종 계약을 모두 반영했다.

- **기준 커밋**: `main` (`99cd741` + P0/P1/P2 병합본)
- **신규 외부 의존성**: **0개** (`Cargo.toml` 의존성 불변, `[lints.rust] unsafe_code = "forbid"` 유지)

---

## 1. P3 목표 / 규모 예산 / 완료 조건 (Done when)

- **목표 (Goal)**:
  1. `src/tui/{app,view,live}.rs`를 `PaneState`·`LayoutState`와 응집 서브모듈로 분해하고, `src/tui/mod.rs`의 공개 `pub use` 경로·`App` 공개 메서드·`LoadConfig` 5개 필드를 유지한다.
  2. `RenderSurface`의 상태성 setter(`set_scene_generation`, `set_overlay_obscured`)를 명시적 `FrameContext` 인자로 교체하고, `src/render/geom.rs`와 `src/export/svg.rs`의 공통 `GateBox` 치수·마커 단위 좌표를 단일 출처로 정리한다.
  3. CLI의 RTL/PDK 플래그(`RtlArgs`는 Layout·Flow만, `PdkArgs`는 Layout·Flow·Export 공유), Verilog 디렉터리 `flow` 입력 공유, 확장자 검증(`.gdsii` 포함), 비적용 플래그 거부를 기존 정상 호출(`config/Tcl + --rtl + --top` 등)을 보존하며 통일한다.
  4. Mini P&R 결과를 표준 DEF 5.8(`pnr::export_def`) 및 P1 `FlatBvh` 인덱스를 갖춘 인메모리 `PhysicalLayout`(`pnr::to_physical_layout`)으로 내보내고 `sililand export ... --mode pnr -o out.def`로 연결한다.

- **규모 예산 (Size)** *(테스트·문서·순수 코드 이동 제외 새로 쓰거나 재작성한 제품 코드 기준 — 트랙별 개별 중단선, 삭제분 상계 금지)*:

| 단계 / 트랙 | Core 추정 (`N`) | 3× 중단선 (`3 × N`) | 산정 기준 |
|---|---:|---:|---|
| **P3.0** (`FrameContext` 고정) | ~50줄 | 150줄 | `FrameContext` 타입(`Clone` 포함)·`RenderSurface` 시그니처·구현 5개·직접 호출 6곳·`geom` 가시성 |
| **Track P3-A** (TUI 분해) | ~180줄 | 540줄 | `PaneState`/`LayoutState`·`pane_block` 개명·접근자·모듈 배선 (파일 간 순수 이동 제외) |
| **Track P3-B** (게이트 기하 단일화) | ~110줄 | 330줄 | `geom.rs` 공용 `GateBox`·마커 테이블 + `svg.rs` 연결 (`pixel.rs`/`raster.rs` 시그니처 유지 시 검증만) |
| **Track P3-C** (CLI 검증·통일) | ~170줄 | 510줄 | `RtlArgs`/`PdkArgs`·비적용 플래그 거부·확장자 검증·`flow` 디렉터리 분류 공유·P2 배선 정리 |
| **Track P3-D** (P&R ↔ DEF/Layout 브리지) | ~200줄 | 600줄 | `export_def` (~110줄) + `to_physical_layout` (~90줄, 단일 top + 공통 좌표 변환) |
| **Wave 3.2** (CLI `.def` 연결 & README) | ~25줄 | 75줄 | `main.rs` `Command::Export` 검증 선행 `-o *.def` 분기 (문서 갱신 별도) |

- **완료 조건 (Done when)**:
  1. `src/tui/live.rs`가 `pnr_session.rs`/`flow_session.rs`로 대체되고 응집 서브모듈(임의 줄 수/필드 수 할당량 없음)로 정리되며, `src/tui/mod.rs` 기존 `pub use`·`App` 공개 메서드·`LoadConfig` 5필드와 P2 상태(fit·히스토리·캐시·Flow LRU-2 비동기 재로드)가 보존된다.
  2. `RenderSurface`에 레거시 setter가 없고 `FrameContext { pub scene_gen: u64, pub obscured: bool }` (`Default, Clone, Copy, PartialEq, Eq`)가 모든 서피스·TUI·테스트·벤치에서 동작하며, P2-B의 모달 아래 캐시 조회/저장 분리·Sixel 복원·Kitty 삭제 수명주기가 보존된다.
  3. `src/render/geom.rs`와 `src/export/svg.rs`가 공용 `GateBox`·마커 단위 좌표를 소비하면서 백엔드별 곡선/종횡비/문자를 보존해 기존 `tests/svg_plotter.rs`, `tests/render_export.rs`, `tests/render_surfaces.rs`가 무변경 통과한다.
  4. 실제 fixture와 임시 `-o <temp>` 경로에서 비적용/충돌 플래그 거부(기존 파일 미생성/보존)와 기존 정상 호출(`config/Tcl + --rtl + --top`, `flow <verilog_dir>`, `.gdsii`, `--layer-map`, `extra_args` `-- --dockerized --pdk ...`)가 모두 통과한다.
  5. `sililand export fixtures/verilog/02_alu_hier.v --mode pnr -o <temp>.def`가 유효한 DEF 5.8(셀 원점 `(x, H-y-h)`, 핀/배선 `(x, H-y)`, `+ NET`/핀 연결/배선·비아/`END DESIGN`)을 쓰고, `load_def`(3종 PDK 정규 레이어명) 라운드트립·`CrossProbeMap::build`(`u_alu`, `alu_result`, `bounds_of`)·`pnr::to_physical_layout`(`FlatBvh` 좁은 뷰포트 쿼리 + `export_scene`)이 모두 통과한다.
  6. `README.md`가 P0~P3 변경분(공개 `RenderSurface`/필드 이동 안내 한 줄, CLI 플래그/`--pdk` 의미, `modals.rs::HELP` 대조, `FlatBvh` 인덱스, 병합 후 실측 벤치/프레임 표)과 일치한다.
  7. `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo bench --no-run`, `cargo bench --bench sililand_bench -- --quick`이 전부 통과한다.

---

## 2. P3 병렬 실행 구조 & 충돌·오류 선행 해소

### 2.1 전수 대조 및 선행 수정 사항

1. **P3.0 `FrameContext` — 파일 10개 = trait 1 + 구현 5 + 직접 호출 6 (`Clone` 필수)**:
   - `#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)] pub struct FrameContext { pub scene_gen: u64, pub obscured: bool }`를 `src/render/mod.rs`에 직접 정의(`sililand::render::FrameContext`, 중복 `pub use` 불필요; `Clone` 누락 시 `E0277` 컴파일 오류).
   - **trait·구현 5개**: `src/render/mod.rs` trait + `BoxSurface`, `src/render/braille.rs`, `src/render/halfblock.rs`, `src/render/gfx.rs`, `src/tui/app.rs` `Spy`(생성부 포함, `render`에서 받은 `(scene_gen, obscured)` 기록).
   - **직접 호출 6곳**: `src/tui/view.rs` 좌/우 2곳(P2 대기 문구 덮는 창 렌더 생략 유지, Split 왼쪽 RTL 계속 렌더), `tests/render_surfaces.rs` (Kitty는 `transmits → draw → render` 전체에 `FrameContext` 전달해 미스 오측정 방지), `tests/phys_hier_perf.rs`, `tests/pnr_integration.rs`, `benches/sililand_bench.rs` (`HalfBlockSurface::default()` `b.iter` 바깥 생성 유지; `rasterize_scene`·`minimap` 시그니처 불변).
   - **`GfxSurface` P2-B 이식**: 제거 대상은 `GfxSurface`의 다음 프레임용 임시 2필드·setter뿐이다. `GfxFrameKey.scene_gen`, `last`, P2의 **모달 아래 조회 vs 저장 분리**(세대≠0 & 키 일치 시 재사용, 가린 미스 시 SHM 생략·무효화), Sixel 모달 닫기 복원, `active_kitty_id` 삭제 수명주기는 그대로 보존한다.
2. **P3-A `App::pane` 이름 충돌(`E0592`) 해소 & P2 상태 소유권 배정**:
   - 기존 `view.rs:192`의 테두리 생성기 `App::pane(&self, focus, title)`과 새 `App::pane(&self, right: bool) -> &PaneState`는 같은 `impl App` 내 중복 정의(`E0592`)다 → 테두리 헬퍼를 **`pane_block`**으로 개명하고 호출 6곳을 갱신한다. 기존 `pane_mut` 튜플(`.0`/`.1`/구조 분해)도 `.scene`/`.camera`로 전환한다.
   - **P2 상태 소유자**: `left_fitted`/`right_fitted`·좌우 `CameraHistory` → 각 `PaneState`; `last_canvas_right`·`inspector_cache`·스크롤·**공유 `next_gen`**(양쪽 팬과 overview가 공유해 미니맵 키 충돌 방지) → `App`; 쿼리 키·오버스캔·overview → `LayoutState`.
   - **Flow 소유권 이동 보존**: 활성 레이아웃 `app.layout.phys` 1곳 + 비활성 실물 `FlowStageEntry.layout` 최대 1곳. P2의 퇴거 단계 비동기 재로드(공유 LEF·표시 `PdkStack`, 성공 시에만 커서 확정, 실패 시 현재 화면+오류)와 `tick`의 Flow 우선 수신을 그대로 `flow_session.rs`로 옮긴다.
   - **서브모듈 응집성**: `mod.rs` 포함 하위 모듈 분리 시 임의의 `520줄 / 24필드 / 16분기` 숫자 할당량 제거. 독립 소비처 없는 `render_hud`는 `view.rs`에 남겨도 무방(또는 `hud.rs` 분리).
   - **기존 테스트 필드 경로**: 현행 기준선 5개 파일 **111곳**(`flow_runner` 22, `phase2` 10, `phase4` 42, `pnr` 16, `tui` 21; 내부 단위 테스트 `app.rs`·`mod.rs` 포함) + P2 추가 단언을 병합 후 재검색해 기계적 경로 치환만 수행(단언 완화 금지).
3. **P3-B 게이트·마커 백엔드 보존**:
   - `GateBox`는 몸체 경계·중심·폭·높이·공통 비율의 단일 출처로 두고 백엔드별 차이를 보존한다:
     - **리드·문자**: 터미널은 전 종류 `0.15`, SVG는 `And/Or/Xor/Not/Mux`만 `0.20`(`Dff`/`Add` 등 0). `has_curved_leads`를 문자 생략 조건으로 쓰지 않음(`MUX` 글자 및 P2-D `NAND/NOR/XNOR/CMP` 사각형·문자 유지).
     - **OR/XOR**: 터미널 `0.25` 2차 베지어(중앙 깊이 `0.125`) vs SVG 타원 반경 `0.25 × (w - gap)`. XOR `28.2`/`31.2` 및 AND 해칭 `301..349` 유지.
     - **NOT/DFF**: 터미널 NOT `min(0.125w, 0.25h)` + 세로 0.5 vs SVG `0.10w`; DFF 터미널 `0.6/0.7/0.8`, `0.15w` vs SVG `0.6/0.75/0.9`, `0.15h` 작은 변환 유지.
     - **마커**: 7종 단위 좌표·채움만 공용화(Via `2×0.8×배율`, PortIn 빈 삼각형, Junction 터미널 `0.3`+세로 보정 vs SVG `3.5`·Plotter 미채움).
   - `geom.rs` 단위 테스트로 P2 포함 15종 `GateKind`와 7종 마커를 검증하고, `pixel.rs`/`raster.rs` 함수 경계가 유지되면 편집 없이 검증만 수행한다(`tests/render_surfaces.rs` 편집권은 P3.0에서 종료).
4. **P3-C `Export` 인자 중복 제거 & Flow `--top`/디렉터리 공유**:
   - **`Export`는 `LoadConfig + PdkArgs`만 flatten**(`RtlArgs` 제외 — `LoadConfig`의 `-I`/`-D`/`--yosys` 중복 및 미소비 `--rtl`/`--rtl-top` 방지; `export --help` 테스트 필수). **`Layout`·`Flow`만 `RtlArgs + PdkArgs` flatten**(`--top`은 명령별 의미가 달라 바깥 유지).
   - **디렉터리 공유**: P0-A가 이미 `verilog::collect_files`를 `pub(crate)`로 공개했으므로 **P3-C는 `src/verilog.rs`를 소유하지 않는다**. `phys::flow`의 입력 분류를 CLI와 `FlowRun::start`가 공유하되 RTL 묶음에만 수집기 적용(이미 파일만 오면 재탐색 생략; `flow fixtures/verilog/03_uart_multi -I ...`에서 Split과 생성 config의 3개 `.v`·include·define·`DESIGN_NAME` 일치 검증).
   - **Flow `--top` / `--rtl-top` 목적지**:
     - Verilog 입력: 도구 `--top` 우선(같으면 1회 파싱 재사용), Split은 `--rtl-top` 우선(`--rtl-top alu_core`만 줄 때 도구 자동 top `alu_top` 유지).
     - Verilog + 별도 `--rtl`: 도구는 `--top`/원본 추론, Split은 별도 RTL의 `--rtl-top`/자체 top(별도 설계명을 `DESIGN_NAME`에 복사 금지).
     - **config/Tcl + `--rtl`**: 도구는 원본 따름, Split은 `--rtl-top` 우선이되 **기존 단독 `--top`도 표시용으로 수용**(둘이 실제로 다를 때만 안내).
     - config/Tcl 단독: RTL 전용 옵션(`--top`/`-I`/`-D`/`--yosys`/`--rtl-top`)만 입구 거부.
   - **물리 단일 파일 판별**: `chip.gds --watch`/`-I`/`-D`/`--yosys`를 `!load.yosys` 우회 전에 식별해 거부(`layout chip.gds --rtl a.v -I inc` 정상). 명시 `layout`만 확장자 진단(`foo.v` 거부), 자동 열기·export·OpenROAD 수집은 대소문자 무관 `gds/gds2/gdsii/def`.
   - **P2 Wave 2 배선 단일 소유**: `PdkArgs.pdk: Option<PdkArg>`·`--layer-map`·`extra_args`(`last = true` Flow 전용)를 P2 Wave 2에서 이미 배선한 계약 그대로 묶기만 한다(중복 등록 금지).
5. **P3-D P1 `FlatBvh` 계약 & DEF 정확한 Y 변환/연결/배선**:
   - **`rstar` 언급 전면 제거**: `to_physical_layout`은 P1-B의 `PhysCellDef::new` / `build_index`(`FlatBvh`/`ShapeIndex`)와 `PhysShape` 생성자, P2-C의 `divider_char: '/'`·`bus_bit_chars: ('[', ']')`를 사용한다. 단일 모듈이므로 top 한 셀에 `Rect`/`Via`/`Label`+`PhysRef`를 직접 붙이거나, 계층 참조 사용 시 크기별 매크로 구분 + 자식 우선 인덱싱을 지킨다.
   - **셀 vs 점 Y 변환 분리**: `H = fp.die_h`, 셀 `(x, y, w, h)`에 대해 **방향 `N` DEF `PLACED` 및 `origin_um` 좌하단은 `(x, H - y - h)`**, **핀·배선 끝점·비아는 `(x, H - y)`**다. `PhysGeom`은 μm 칩 좌표, 컴포넌트·넷·전체 bounds는 `chip_aabb_to_world`로 1회 변환(셀 world `[x, y-H, x+w, y+h-H]`).
   - **DEF 5.8 완결성 및 연결**: `VERSION 5.8`, `DIVIDERCHAR "/"`, `BUSBITCHARS "[]"`, `DESIGN`, `UNITS DISTANCE MICRONS 1000`, `DIEAREA`, 각 섹션 정확한 개수·`END <SECTION>`, 마지막 `END DESIGN`. 핀은 `+ NET`·방향·상대 `LAYER` 사각형·배치점 포함. `Terminal::CellPin`은 가상 셀 핀명(예: `P{ox}_{oy}`)으로 결정론적 출력. 미배선 단독 I/O 핀(예: `01_counter.v` 5핀 중 3개)도 동명 단독 핀 넷으로 보존해 두 경로의 넷 집합 일치.
   - **배선·비아 검증**: 세그먼트와 비아를 `net` 인덱스로 묶어 첫 경로 `+ ROUTED`, 독립 경로 `NEW`, `layer 0..2`→`metal1..3`, `lower_layer 0..1`→아래 금속층 위 해당 점의 `via1..2` 출력(직전 세그먼트 끝에 임의 부착 금지, `routing: None`·P2 `unrouted_nets`는 연결만 남기고 플라이라인/혼잡도 미기록). `load_def(..., None, pdk)`가 셀 원점에도 `PhysGeom::Via`를 만드므로 **`PhysRef::Net`이 붙은 비아만** 넷명·정규 층명(3종 프리셋 대조)·좌표로 비교한다.
   - **Cross-Probe 검증**: `02_alu_hier.v` `alu_top`에서 `u_alu ↔ DesignRef::Instance(top, id)`, `alu_result ↔ DesignRef::Net(top, id)` 및 `bounds_of` 확인(`assign_0`은 가상 셀로 제외, Yosys `$and_0` 이스케이프 왕복). 직접 변환은 `has_lef_size: true` + 좁은 뷰포트 쿼리(대상 셀만) + `export_scene(None)`(화면 밖 배선 포함) 확인.
6. **Wave 3.2 출력 파일 보호**:
   - `Command::Export`에서 입력·모드·확장자 검증을 P1의 `File::create` **이전에** 수행해 비-PnR 또는 물리 입력 `-o existing.def` 거부 시 기존 파일 내용이 손상되지 않게 보호한다. 유효 P&R은 `run_pnr` 1회 결과를 그대로 `export_def`로 넘긴다.

### 2.2 3단계 실행 흐름 (파일 중복 = ∅)

```text
[P3.0 인터페이스 고정 (main, Orchestrator)]
  - FrameContext (Default, Clone, Copy, PartialEq, Eq) + RenderSurface::render 전환 (구현 5 + 호출 6)
  - GfxSurface P2-B 캐시 조회/저장 분리·Sixel 복원·Kitty 삭제 수명주기 보존
  - src/render/mod.rs: `pub(crate) mod geom;` 개방
  - P0~P2 병합본의 live.rs 재로드·로더 시그니처 확인, 게이트(fmt/clippy/test/bench --no-run) 통과 후 분기
        │
        ├──▶ [Wave 3.1 / Track P3-A] feat/p3-tui      (src/tui/* + 기존 5개 테스트 필드 경로)
        ├──▶ [Wave 3.1 / Track P3-B] feat/p3-geom     (src/render/geom.rs, src/export/svg.rs)
        ├──▶ [Wave 3.1 / Track P3-C] feat/p3-cli      (src/main.rs, src/phys/flow.rs, tests/cli_validation.rs)
        └──▶ [Wave 3.1 / Track P3-D] feat/p3-pnr-def  (src/pnr/def_export.rs, src/pnr/mod.rs, tests/pnr_def_bridge.rs)
        │
        ▼ (4개 브랜치 main 순차 병합 + cargo test 통과)
[Wave 3.2 통합 & 문서화 (main, Orchestrator)]
  - src/main.rs Command::Export: 검증 선행 `-o *.def` → `pnr::export_def` (~25줄) + `tests/cli_validation.rs` E2E
  - README.md 현행화 (라이브러리/바이너리/17테스트, API 이동 안내 1줄, CLI/`--pdk`/HELP, `FlatBvh`, 병합 후 실측 표)
  - 최종 게이트: fmt + clippy(-D warnings) + test + bench(--quick) + release phys_hier_perf
```

---

## 3. 가드·과설계 감사 반영 (Added Guards & Left Out)

### Added Guards
1. **물리 단일 파일에 `--watch`/`-I`/`-D`/`--yosys` 거부 (`main.rs`)**: 물리 파일 선식별 후 1회 안내(`layout chip.gds --rtl a.v -I inc` 정상).
2. **`export` 입력·출력 조합 거부 (`main.rs`)**: RTL에 `--layers`/`--lef`/`--layer-map`, 물리에 `--mode pnr`, 비-PnR/물리에 `-o *.def`를 `File::create` 전에 거부해 기존 파일 보존(기본 `mode=schematic`이 정상 GDS SVG를 막지 않음).
3. **대상 없는 RTL 플래그 거부 (`main.rs`)**: `--rtl` 없는 `layout`의 `-I`/`-D`/`--yosys`/`--rtl-top`, config/Tcl 단독의 `--top`/RTL 플래그 거부(단 `config/Tcl + --rtl + --top`은 수용하고 `--top != --rtl-top`일 때만 안내).
4. **명시 `layout` 확장자 안내 (`main.rs`)**: `layout foo.v`를 평문 안내로 거부; 자동 열기·export·OpenROAD 수집은 대소문자 무관 `gds/gds2/gdsii/def`.
5. **빈 Verilog 디렉터리 거부 (`phys/flow.rs`)**: 전체 확장 결과가 0개일 때만 경로·이유 안내.
6. **`.expect` 2곳 `.context` 교체 (`main.rs:244, 306`)**: 요청 2곳만 교체(`Done.routing` 등 추가 확대 없음).

### Left Out, and the Result
- **`Primitive::Segment` 2점 스택 변형**: 물리 100k 핫패스가 생성하지 않으며 기존 다이제스트·5개 테스트를 깨므로 제외(미측정 절약 수치 주장 삭제).
- **LEF → Mini P&R (`sililand pnr --lef`) & 가상 LEF 생성(`export_lef`)**: `export_def`는 가상 셀 배치·실제 배선 DEF 1개만 출력(재로드 시 원점·이름·배선, 직접 변환 `to_physical_layout`에서 내장 셀 크기 제공).
- **`--format svg|def` 플래그·호환 `RenderSurface` trait/`Deref`/이벤트 버스·임의 줄 수/필드 할당량**: 추가 간접 계층 없이 구조체 묶음과 `-o *.def` 확장자 분기만 사용한다.

---

## 4. 트랙별 워커 Brief

### Brief P3.0 — Orchestrator (`main`, Wave 3.1 분기 전 선행 1커밋)
```text
Goal: Replace `RenderSurface::set_scene_generation` / `set_overlay_obscured` with explicit `FrameContext` on `RenderSurface::render` and expose `pub(crate) mod geom` in `src/render/mod.rs`.
Size: core about 50 lines (excluding Spy/test helpers); stop and report if new/rewritten product code reaches 150 lines
Don't: keep legacy setter methods or a compatibility shim; collapse P2-B's modal cache lookup vs store separation or drop `active_kitty_id`/Sixel restoration; touch gate geometry
Done when:
  - `pub struct FrameContext { pub scene_gen: u64, pub obscured: bool }` derives `Debug, Default, Clone, Copy, PartialEq, Eq` directly in `src/render/mod.rs` (no redundant re-export); `pub(crate) mod geom;` is set.
  - All 5 impls (`BoxSurface`, `BrailleSurface`, `HalfBlockSurface`, `GfxSurface`, `Spy`) and all 6 direct call sites (`tui/view.rs` left/right, `tests/render_surfaces.rs` threading `FrameContext` through Kitty `transmits->draw->render`, `tests/phys_hier_perf.rs`, `tests/pnr_integration.rs`, `benches/sililand_bench.rs` keeping `HalfBlockSurface::default()` outside `b.iter`) compile and pass.
  - Default context, left/right scene_gen, and P2-B modal cache-hit/cache-miss/Sixel-close/Kitty-delete tests all pass alongside `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, and `cargo bench --no-run`.
Objections: one section in the report, with file:line evidence
```

### Brief P3-A — Track P3-A (`feat/p3-tui`, TUI 분해)
```text
Goal: Decompose `src/tui/{app,view,live}.rs` into cohesive submodules (`app`, `input`, `search`, `ruler`, `view`, `inspector`, `modals`, `pnr_session`, `flow_session`, optional `hud`) using `PaneState` and `LayoutState` while preserving all `src/tui/mod.rs` re-exports, `App` public methods, `LoadConfig` 5 fields, and all P2 behavior.
Size: core about 180 net structural lines (excluding pure moves); stop and report if new/rewritten structural product code reaches 540 lines
Don't: delete features to chase line/field quotas; introduce event-bus traits, `Deref` hacks, or duplicate layout copies; alter `LoadConfig`'s 5 pub fields; touch `src/main.rs`, `src/render/*`, `src/export/*`, `src/phys/*`, or `src/pnr/*`
Done when:
  - Existing border helper `App::pane(focus, title)` is renamed to `pane_block` (6 call sites updated) so `App::pane(&self, right: bool) -> &PaneState` and `pane_mut` compile cleanly without `E0592`.
  - `PaneState` owns per-pane `scene`, `camera`, `surface`, `canvas`, `scene_gen`, `fitted`, `CameraHistory`; `LayoutState` owns `phys`, `xprobe`, `max_depth`, `layer_cursor`, `overview`, `overview_gen`, `last_query_key`, `phys_levels`; `App` keeps shared `next_gen`, `last_canvas_right`, `inspector_cache`, scroll state.
  - `src/tui/live.rs` is split into `pnr_session.rs` and `flow_session.rs` preserving P2's single-owner active+1-offscreen layout ownership, async evicted-stage reload (with shared LEF & `PdkStack`), and Flow-first `tick`.
  - All existing integration tests (`flow_runner`, `phase2_integration`, `phase4_integration`, `pnr_integration`, `tui_integration`) and unit tests have only mechanical field-path updates (re-grepped after P2; zero weakened assertions), and `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` pass.
Objections: one section in the report, with file:line evidence
```

### Brief P3-B — Track P3-B (`feat/p3-geom`, 게이트·마커 기하 단일화)
```text
Goal: Extract canonical `GateBox` body bounds/center/ratios and the 7-kind unit marker table into `src/render/geom.rs` and consume them from `src/export/svg.rs` while preserving every backend-specific lead/curve/aspect/text rule and all existing tests unmodified.
Size: core about 110 lines; stop and report if new/rewritten product code reaches 330 lines
Don't: alter `tests/render_surfaces.rs` (owned by P3.0), `tests/svg_plotter.rs`, or `tests/render_export.rs`; drop `MUX`/`NAND`/`NOR`/`XNOR`/`CMP` labels; change terminal vs SVG NOT radius/aspect, DFF clock ratios, OR/XOR curves, or Junction fill/radius; touch `src/tui/*` or `src/main.rs`
Done when:
  - `src/render/geom.rs` defines canonical `GateBox` and unit marker table consumed by both terminal outlines (`pixel.rs`/`raster.rs` untouched if function boundaries stay identical) and `src/export/svg.rs` (removing duplicated marker tables & proportion formulas).
  - Unit tests in `src/render/geom.rs` verify all 15 `GateKind`s (including P2-D `Nand`/`Nor`/`Xnor`/`Cmp` boxes/labels) and all 7 `MarkerKind`s, preserving P0 closure/zero-width and P1 `hh <= 0`/streaming SVG behavior.
  - Unmodified `tests/svg_plotter.rs`, `tests/render_export.rs`, `tests/render_surfaces.rs`, full `cargo test`, `cargo fmt --check`, and `cargo clippy --all-targets -- -D warnings` pass.
Objections: one section in the report, with file:line evidence
```

### Brief P3-C — Track P3-C (`feat/p3-cli`, CLI 검증·플래그 통일)
```text
Goal: Unify `RtlArgs` (Layout/Flow only) and `PdkArgs` (Layout/Flow/Export) in `src/main.rs`, share Verilog directory classification between `main.rs` and `src/phys/flow.rs`, reject inapplicable flags and bad explicit layout extensions with clear diagnostics, and replace `main.rs:244,306` `.expect` with `.context`.
Size: core about 170 lines; stop and report if new/rewritten product code reaches 510 lines
Don't: flatten `RtlArgs` into `Export` (keep `Export` as `LoadConfig + PdkArgs`); break existing `config/Tcl + --rtl + --top` Split selection; edit `src/verilog.rs` (P0 already exposed `collect_files`) or `src/tui/*` or `src/pnr/*`; re-register P2's `--layer-map`/`extra_args`; add `--format`
Done when:
  - `export --help`, `layout --help`, `flow --help` succeed with zero duplicate clap flags; `PdkArgs.pdk` stays `Option<PdkArg>` (never forcing `--pdk` into LibreLane when omitted); Flow keeps `extra_args` (`last = true`) and P2 `--layer-map` across initial load, reload, and unindexed export.
  - `main.rs` and `phys::flow` share directory input expansion (applying `verilog::collect_files` only to RTL bundles without rescanning file-only inputs); `flow fixtures/verilog/03_uart_multi -I fixtures/verilog/03_uart_multi/inc` produces matching sorted `.v` list, includes, defines, and `DESIGN_NAME` in Split and generated config.
  - Flow `--top`/`--rtl-top` preserves existing `config/Tcl + --rtl + --top` (only erroring when both `--top` and `--rtl-top` disagree) and keeps tool auto-top when only `--rtl-top` is given on Verilog inputs.
  - Rejection tests in `tests/cli_validation.rs` pass real fixtures AND temp `-o <path>` (verifying actual validation stderr + output not created/overwritten) for: physical `--watch`/`-I`/`-D`/`--yosys`, export RTL `--layers`/`--lef`/`--layer-map`, export physical `--mode pnr`, layout/flow missing RTL target, `layout foo.v` extension diagnosis, empty Verilog dir, and `.gdsii` everywhere; `main.rs:244,306` use `.context(...)`.
  - `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` pass.
Objections: one section in the report, with file:line evidence
```

### Brief P3-D — Track P3-D (`feat/p3-pnr-def`, Mini P&R ↔ DEF/Layout 브리지)
```text
Goal: Implement deterministic DEF 5.8 export (`pnr::export_def`) and direct P1-indexed `PhysicalLayout` conversion (`pnr::to_physical_layout`) in `src/pnr/def_export.rs` with exact coordinate transforms, pin/net wiring, and Cross-Probe compatibility.
Size: core about 200 lines; stop and report if new/rewritten product code reaches 600 lines
Don't: mention or depend on `rstar` (P1 uses `FlatBvh`/`ShapeIndex`); re-parse temp DEF inside `to_physical_layout`; generate virtual LEFs or modify `src/main.rs`, `src/phys/*`, `src/pnr/cell_lib.rs`, or `tests/pnr_integration.rs`
Done when:
  - `export_def` emits valid DEF 5.8 (`VERSION 5.8`, `DIVIDERCHAR "/"`, `BUSBITCHARS "[]"`, `DESIGN`, `UNITS DISTANCE MICRONS 1000`, `DIEAREA`, section counts, `END <SEC>`, `END DESIGN`) using `(x, H - y - h)` for cell `PLACED` origin and `(x, H - y)` for pins/route endpoints/vias; writes `+ NET`/dir/rect/placed pins, deterministic virtual cell pin names (`P{ox}_{oy}`), standalone single-pin nets for unrouted I/Os (matching `to_physical_layout` net set), grouped `+ ROUTED`/`NEW` segments & `via1..2` on lower metal layer (omitting flylines/congestion and handling `routing: None` & P2 `unrouted_nets`).
  - `to_physical_layout` builds a single-top (or size-distinct) `PhysicalLayout` with `divider_char: '/'`, `bus_bit_chars: ('[', ']')`, `has_lef_size: true`, `chip_aabb_to_world` bounds, and P1 `FlatBvh` index via `PhysCellDef::new`/`build_index`.
  - `src/pnr/mod.rs` exports `pub use def_export::{export_def, to_physical_layout};`.
  - `tests/pnr_def_bridge.rs` verifies: DEF text pin/net connections + `load_def` round-trip across Sky130/SG13G2/Generic checking canonical layer names & `PhysRef::Net` route vias by net/layer/coord; `CrossProbeMap::build` on `02_alu_hier.v` (`u_alu`, `alu_result`, `bounds_of`, skipping virtual `assign_0`, escaping `$and_0`); unrouted & partial-routed frames; determinism; and `to_physical_layout` narrow `query_viewport` (only target cell) + `export_scene(None)` (includes off-viewport routes).
  - `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` pass.
Objections: one section in the report, with file:line evidence
```

### Brief Wave 3.2 — Orchestrator (`main`, Wave 3.1 전 트랙 병합 후)
```text
Goal: Wire `pnr::export_def` into `sililand export --mode pnr -o *.def` in `src/main.rs` (validating before opening output file), add CLI E2E tests in `tests/cli_validation.rs`, and refresh `README.md` with post-P0..P3 facts and measurements.
Size: core about 25 code lines (excluding tests and README.md); stop and report if new/rewritten code reaches 75 lines
Don't: open/truncate `-o out.def` before rejecting physical inputs or non-PnR mode; add a `--format` flag; copy pre-P0..P3 benchmark numbers or fabricate `VmHWM` on Windows
Done when:
  - Invalid `-o existing.def` (schematic mode or physical input) fails plainly while preserving existing file contents; valid RTL/Yosys `--mode pnr -o out.def` runs `run_pnr` once, writes `export_def`, reports design name & routed net count, and round-trips through `load_def`.
  - `README.md` matches current CLI flags, `--pdk` semantics, `modals.rs::HELP`, `FlatBvh` index, public `RenderSurface`/field migration note, and newly measured Criterion (`sililand_bench -- --quick`) & release `phys_hier_perf` numbers (`VmHWM` only where `/proc/self/status` exists).
  - `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo bench --no-run`, and `cargo bench --bench sililand_bench -- --quick` all pass.
Objections: one section in the report, with file:line evidence
```
