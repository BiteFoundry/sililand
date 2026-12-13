# `sililand` Phase P1 구현 계획서: Wave 2 성능 최적화 (v2.0 — 독립 검수 반영본)

본 문서는 **Phase P0**(스트리밍 GDSII 리더, 스트리밍 DEF/LEF 렉서, `DesignRef::Instance(ModuleId, InstanceId)`) 병합 이후 수행하는 **Phase P1 (Wave 2 성능 최적화)** 상세 실행 계획서다.  
기준 커밋 `99cd741`의 실측 Criterion 베이스라인·`size_of` 실측·배선 모의실험·독립 검수([REVIEW_P1.md](REVIEW_P1.md)) 지적 16건을 모두 반영했으며, `anti-defensive-build` · `search-first` 원칙을 따른다.

---

## 1. P1 목표 · 벤치마크 목표치 · 규모 예산 · 완료 조건

- **기준 상태**: P0 병합 직후 `main` (Rust Edition 2024, `Cargo.toml` `[lints.rust] unsafe_code = "forbid"`; P0 병합본에서 동일 release 설정·기본 seed 42로 기준 수치와 회로도 10개 다이제스트를 재고정)
- **목표 (Goal)**: 미니 P&R 엔진(배치·배선·씬 생성), 물리 레이아웃 100k–1M 스케일(공간 인덱스·메모리·계층/LOD 쿼리·DEF 매크로), 씬/터미널 렌더러(`raster`/`HalfBlock`/`Braille`/`Box`/`Minimap`), 스트리밍 SVG 출력 및 프론트엔드/회로도 핫스팟의 알고리즘·할당 병목을 제거한다.
- **의존성 변화**: 신규 외부 런타임 의존성 **0개**. Wave 2 병합 후 P1.2 정리 단계에서 미사용 직접 의존성 **`rstar = "0.14"`** 및 **`petgraph = "0.8"`** 2개를 `Cargo.toml`에서 제거하고 `Cargo.lock`을 갱신한다(P0의 `gds21` dev 이동 유지; 판정은 직접 의존성과 실제 빌드 그래프 기준).

### 벤치마크 목표치 표 (`cargo bench --bench sililand_bench -- --quick`, release)

> **판정 규칙**: `--quick`의 정상 종료만으로 시간 통과를 판정하지 않는다. `target/criterion/*/*/new/estimates.json`의 `slope.point_estimate`(P0 병합본 기준 재측정 포함)로 시간 기준을 판정하며, 동일 입력에서 배선 수·길이·출력 동치성을 함께 검증한다.

| 벤치마크 | 현재 실측 (`99cd741`) | P1 목표치 | 핵심 레버 및 측정 조건 |
|---|---:|---:|---|
| `pnr_pipeline/synth_200_cells` | **1,011.96 ms** | **`< 30 ms`** | P1-A: 분리형 SA(증분 `i64` ΔHPWL + 에폭당 1회 합법화), 압축 배선 그리드, 나눗셈 제거, 고팬아웃 Prim 평가(`prepare` 분리 및 배선 수·길이·비아·HPWL 병행 확인) |
| `phys_100k/flat_raster_1800x1008` | **48.29 ms** | **`< 16 ms`** | P1-C: 축정렬 `Rect` 직접 픽셀 채우기/1px 스트로크(AA hairline·경계 보존), 5×7 텍스트 블릿, 단일 `visible_items_into` *(이미지 생성 시간; 쿼리·인코딩 별도)* |
| `phys_100k/flat_raster_480x320` | **26.57 ms** | **`< 8 ms`** | P1-C: 16k `Rect`의 `PathBuilder` + `stroke_path` 제거(비어 있는 화면 회귀 검증 포함) |
| `phys_100k/flat_halfblock_120x40` | **1.392 ms** | **`< 0.8 ms`** | P1-C: `Canvas::fill_span` + 불투명 fast-path + `HalfBlockSurface::default()`를 `b.iter` 바깥 생성해 스크래치 재사용 |
| `phys_100k/flat_query_full` | **2.644 ms** | **`< 0.7 ms`** | P1-B: 레이어별 `FlatBvh` + 보수적 `max_extent`(`f64` 또는 상향 반올림) O(1) 서브트리 LOD 가지치기 + `IDENTITY` fast-path *(확대·가려진 층·혼합 크기 병행 확인)* |
| `phys_100k/flat_overview` | **2.257 ms** | **`< 0.6 ms`** | P1-B: 80k `via`·8k `poly` 레이어 루트 비교로 일괄 스킵 + 컴포넌트 bbox LOD(전역 라벨 상한 없음) |
| `phys_100k/load_flat_gds` *(빌드·메모리)* | **67.25 ms** *(P0 전)* | **P0 대비 `build_index` ≥2× 단축, `PhysShape` 96→56B·`CellRef` 152→96B** | P1-B: `load_gds_unindexed` 준비 후 `build_index` 별도 측정; OS별 제품 `load_gds` 단독 프로세스 피크(Linux `VmHWM` / Windows `PeakWorkingSet64`) 실측 |
| `parse_verilog/flat_2k_netlist` | **276.49 ms** | **AST 추출+링크 단축 기록** *(전체 시간 중 `sv-parser` 본체 제외 구분)* | P1-D: 단일 패스 AST 수집(P0 스코프·순서 보존), `text()`/`eval()` fast-path, `HashSet`, 파일별 `Arc<Path>` 공유 |
| `schematic_layout/fanout_2k` | **5.765 ms** | **`< 3.0 ms`** | P1-D: `Port::net_id`, 자식 포트 캐시, `petgraph`/핀별 `BTreeSet` 제거, 위상 기반 직접 Junction, 세그먼트 병합 |
| *(신규 — P1.0 준비)* `svg_export_100k` | P1.0 측정 | 104k `write_svg` 스트리밍·바이트 수 검증 | P1-D: `BufWriter` 스트리밍, O(N) 레이어 버킷, 무할당 `Display` 포매터 |
| *(신규 — P1.0 준비)* `def_lef_load` / `pnr_synth_200_place_vs_route` | P1.0 측정 | 반복 매크로 셀 정의/참조 수 & 배치/배선 분리 측정 | P1-B + P1-A: LEF 매크로 공유 `PhysCellDef` + `CellRef`, `place` vs `route`(고정 배치 포함) 분리 비교 |

### 규모 예산 (Size)

테스트·벤치마크·생성 `Cargo.lock` 제외 순수 프로덕션 코어 추정(트랙별 개별 중단선, 삭제분 상계 금지):
- **P1.0 공통 준비 (Orchestrator)**: **~35줄** (3× 중단선: 105줄)
- **Track P1-A (Mini P&R)**: **~380줄** (`netlist` ~40 + `place` ~180 + `route` ~130 + `scene` ~30 / 3× 중단선: 1,140줄)
- **Track P1-B (Physical Scale 100k–1M)**: **~460줄** (`FlatBvh`·압축 `PhysShape`/`CellRef` ~210 + `def_lef` ~90 + `gds` 정합 ~25 + `hier` ~95 + `pdk` ~25 + `cross_probe` ~15 / 3× 중단선: 1,380줄)
- **Track P1-C (Scene & Terminal Renderers)**: **~320줄** (`scene` ~60 + `raster` ~130 + `pixel`/`halfblock`/`braille`/`box_tui`/`geom`/`minimap` ~130 / 3× 중단선: 960줄)
- **Track P1-D (SVG Streaming & Frontend/Schematic)**: **~410줄** (`export/svg`+`main` ~170 + `schematic` ~110 + `verilog` ~80 + `yosys` ~50 / 3× 중단선: 1,230줄)
- **P1.2 후처리 정리 (Orchestrator)**: **~5줄** (3× 중단선: 15줄 — `Cargo.toml` 2줄 삭제 + `Cargo.lock` 갱신)
- **총합**: 1,610줄. 각 트랙이 3배에 닿으면 추가 최적화부터 덜어내고 근거를 보고한다(§3 기존 검사·데이터 보호 유지).

### 완료 조건 (Done when)

1. `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` 및 `cargo test --lib schematic::route`가 100% 통과한다(`unsafe_code = "forbid"` 유지).
2. `cargo bench --bench sililand_bench -- --quick`이 신규 3개 벤치를 포함해 모두 통과하고, `estimates.json` 실측에서 `pnr_pipeline/synth_200_cells < 30 ms`, `flat_raster_1800x1008 < 16 ms`, `flat_raster_480x320 < 8 ms`를 달성한다(트랙별 추가 목표 `flat_halfblock_120x40 < 0.8 ms`, `flat_query_full < 0.7 ms`, `flat_overview < 0.6 ms`, `fanout_2k < 3.0 ms`는 동일 표에 실측 기록).
3. `cargo test --release --test phys_hier_perf -- --nocapture`가 33ms/250MB 검사를 통과하고, 제품 `load_gds` 단독 프로세스 피크 메모리(Linux `VmHWM` / Windows `PeakWorkingSet64`)를 P0 대비 실측 기록한다.
4. `Cargo.toml`에서 `rstar`와 `petgraph`가 제거되어 직접 의존성이 2개 줄어든 상태로 빌드·테스트·벤치가 통과한다.
5. P1.0 생성자/필드 기계적 정합과 섹션 4에 명시된 핀 테스트만 문서화된 절차대로 갱신되고, 나머지 기존 테스트는 무변경으로 통과한다.

---

## 2. 실행 계획: P1.0 공통 준비 → Wave 2 (4트랙 병렬) → P1.2 정리

### Phase P1.0: 공통 준비 (Orchestrator, Wave 2 분기 전 `main`에 1회 반영)

4개 트랙이 컴파일·Clippy·벤치 충돌 없이 병렬 개발할 수 있도록 공유 타입·Surface 정의·신규 벤치 기준선을 선반영한다(**P1.0 단독 게이트**: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo bench --no-run` 모두 통과 필수):

1. **`src/ir.rs`**:
   - `Port`에 `pub net_id: Option<NetId>` 추가 (포트가 속한 모듈에서 만든 넷을 가리킴).
   - `BitRange::label(&self) -> SmolStr` 반환 타입 변경(기존 `format_smolstr!` 재사용).
   - `SourceSpan.file: Arc<Path>`로 변경(`Diagnostic.file`은 `PathBuf` 유지).
2. **`src/ir.rs` 호출부 및 `Port.net_id` 정확 초기화** (`src/verilog.rs`, `src/yosys.rs`, `src/schematic/route.rs`, `src/tui/view.rs`, `tests/schematic_layout.rs`, `benches/sililand_bench.rs`):
   - `verilog.rs`: `add_net` 반환값을 `Port.net_id`에 저장(비ANSI 헤더 재정렬 시 `PortId`만 변경); 넷 없는 BlackBox·primitive 리프 및 P0-A 내장 게이트 리프는 `None`.
   - `yosys.rs`: `nets.add`를 포트 생성 앞으로 옮겨 출력 별칭도 자기 `net_id`를 갖게 초기화; 리프 포트는 `None`.
   - 수동 테스트·벤치: `add_net` 결과를 `net_id`로 설정(벤치 4번째 포트 `w199`는 `PortId(3)`/`NetId(202)`, `w1999`도 동일 규칙).
   - `src/schematic/route.rs:251`: `range.label().into()`의 `.into()` 제거(Clippy `useless_conversion` 선행 해소).
   - `src/verilog.rs:145`: `Arc::from(file.as_path())` *(P1-D에서 `Sources` 파일별 `Arc<Path>` 캐시로 공유)*; `src/tui/view.rs:817` `s.file.as_ref()`, `:824` `|r| r.label().to_string()`.
3. **Surface 구조체 정의 및 `::default()` 통일 (Clippy `default_constructed_unit_structs` 차단)**:
   - `src/render/mod.rs:79-80` (`BoxSurface {}`), `src/render/braille.rs:72-73` (`BrailleSurface {}`), `src/render/halfblock.rs:43-44` (`HalfBlockSurface {}`)를 **단위 구조체에서 빈 중괄호 구조체로 함께 변경**한 뒤 전체 호출부를 `::default()`(박스는 `Box::<BoxSurface>::default()` 등)로 전환:
     - `src/render/mod.rs:178-180`, `src/tui/app.rs:206,236`, `src/tui/live.rs:311`, `src/tui/mod.rs:143`
     - `tests/phase4_integration.rs:372`, `tests/phys_hier_perf.rs:750`, `tests/pnr_integration.rs:170-171`, `tests/render_surfaces.rs:220-387`, `benches/sililand_bench.rs:316-319` (`HalfBlockSurface::default()`를 `b.iter` 바깥으로 이동)
4. **`benches/sililand_bench.rs` 신규 3개 벤치 선행 추가 & P0 기준선 기록**:
   - 기존 공개 API로 `svg_export_100k`, `def_lef_load`(반복 매크로 배치), `pnr_synth_200_place_vs_route`(`prepare`와 `route`용 placement 분리)를 P1.0에 먼저 추가해 P0 병합본 기준 수치를 기록한다. Wave 2에서는 D가 `benches/sililand_bench.rs`를 단독 소유한다.
5. *(제외)* `Scene::set_items`와 길이 기반 `item_bounds` 캐시는 P1.0에 넣지 않는다(아래 P1-C 참조).

---

### Wave 2: 4개 독립 worktree 병렬 구현 (파일 소유권 완전 무중첩)

| 트랙 / 브랜치 | 독점 담당 파일 (교집합 0) | 목표 및 핵심 구현 | Core 예산 |
|---|---|---|---|
| **Track P1-A**<br>`feat/p1-pnr` | `src/pnr/mod.rs`<br>`src/pnr/netlist.rs`<br>`src/pnr/place.rs`<br>`src/pnr/route.rs`<br>`src/pnr/scene.rs`<br>`tests/pnr_place.rs`<br>`tests/pnr_route.rs`<br>`tests/pnr_integration.rs` | **Mini P&R 엔진 (`1,012 ms → < 30 ms`)**<br>• **`netlist.rs`**: 밀집 `Vec<Vec<Terminal>>`(길이 `module.nets.len()`); `Port::net_id` 우선 + `None` 리프에 한정된 이름 폴백(전 모듈 이름 맵 선구축 생략); `ModuleId`별 자식 포트 맵 캐시; `ends` 스크래치 재사용; P0의 `DesignRef::Instance(module_id, inst.id)` 유지.<br>• **`place.rs`**:<br>  - `nets.is_empty()`면 합법 Floorplan 프레임 1장 후 즉시 반환(셀이 없어도 I/O 간 배선은 상위 실행기에서 진행; P0 빈 행 처리 유지).<br>  - `initial_slots`: O(P) 1패스 + `1/(deg - 1)` 정규화(유효 이웃 0개 위치 보존). `nearest_row` O(1) 산술 계산(등거리 시 앞 행 선택 보존).<br>  - **분리형 SA**: 셀→네트 CSR + `net_stamp` 스크래치로 두 셀 인접 넷 합집합을 한 번씩만 평가(`i64` 차분, 핀 오프셋·동일 셀 복수 단자 제외 규칙 유지). 거절 시 좌표·행 부하·비용 전부 복원(폭 다른 스왑도 오른쪽 경계 준수). 에폭 끝 합법화 복사본의 `total_hpwl`로 `best`·표시값 계산(페널티 HUD 미노출; 합법 좌표로 다음 에폭 시작 시 행·넷 캐시 재동기화).<br>• **`route.rs`**:<br>  - `owner: Vec<u32>`(`UNOWNED = u32::MAX`) + **layer-0 전용 `pin: Vec<u32>`(길이 `w * h`)**: BFS와 A* **모두** `j < plane`일 때만 `pin[j]` 검사(위층 OOB 차단), 가장자리에서 `i-1`/`i-w`/`i-plane` 선계산 금지. 고정 배열 156B → 76B(약 2.05×).<br>  - pop당 1회 `coords` + 스택 `[_; 6]` 나눗셈 없는 이웃 생성. 4096 pop마다 `cancel` 확인 및 **`search(None)` 두 번째 탐색 전 취소 반환**으로 `Done`까지 차단.<br>  - **Prim과 조기 종료 분리 (독립 모의실험 반영)**: **동률 조기 종료(`>= best_failed`) 금지**(`>` 유지해 `random_pins(7959, 40, 24, 40)` 40번째 넷 보존) + `ripped == 0`(실제 철거 0건) 시에만 조기 종료. 2~4핀 기존 순서 보존, **고팬아웃 넷부터** Prim MST 평가(부모 연결 순서 유지, **기존 트리 bbox 하한 유지** + `u` 방향은 동점 정렬에 사용 — `distance(j, u)` 과대추정 차단). 혼잡 6건은 **각 seed 기존 수(19, 17, 18, 16, 20, 20) 이상을 하한으로 보장**.<br>  - 경로 커밋 시 1회 병합 캐시(고유 노드·병합 결과만 보관, 중복 단위 간선 해제; 전체 수평 → 전체 수직 → 정렬·중복제거 비아 순서 유지) + 커밋 시 1회 가산/rip-up 시 1회 감산 증분 `congestion`/`wirelength`; 최선 패스 독립 결과 보존.<br>• **`scene.rs`**: 9개 레이어 색상 호이스팅, `scene.items` 용량 사전 할당, `SmolStr` 직접 클론/`new_static`, flyline 임시 `pts` Vec 제거. | ~380줄<br>(1,140줄) |
| **Track P1-B**<br>`feat/p1-phys-scale` | `src/phys/mod.rs`<br>`src/phys/def_lef.rs`<br>`src/phys/gds.rs` *(정합만)*<br>`src/phys/hier.rs`<br>`src/phys/pdk.rs`<br>`src/phys/cross_probe.rs`<br>`tests/phys_hier_perf.rs`<br>`tests/phys_def_xprobe.rs`<br>`tests/phys_gds.rs` *(정합만)* | **물리 레이아웃 100k–1M 스케일**<br>• **`mod.rs`**: `rstar` import 전면 제거. 레이어별 `ShapeIndex` + `FlatBvh` (`BvhNode` 48B, `indices: Vec<u32>`로 원본 `shapes` 순서 불변, `size()` 유지). **`max_extent`는 `f64` 또는 상향 반올림**(`f32` 반올림 시 `0.7 * 0.5 = 0.349999994 < 0.35` 거짓 탈락 차단; `Via`는 배율 무관 `0.72` 조건 보존; `Label` `INFINITY`로 루트 전체 LOD가 막히지 않게 처리; 동일 중심은 원본 인덱스로 tie-break해 z·클릭 우선순위 보존).<br>  - `PhysShape` 중복 `bbox` 제거(`pub fn bbox(&self) -> Aabb`) + `Polygon`/`Label` 박싱(**96B → 56B**). `CellRef` `inst_name` 제거(SREF 이름은 `PhysComponentMeta` 유지) + `Option<Box<ArrayGrid>>` 박싱(**152B → 96B**, 3×1 AREF 행 벡터 보존). `refs.len() > 64`일 때 `ref_tree: FlatBvh` 구축(작은 셀 선형 순회). P3-D가 crate 내부에서 쓸 생성자·타입(`pub(crate)`) 노출.<br>• **`def_lef.rs`**:<br>  - **DEF `cells[0]` 가정 제거**: `load_def`는 GDS처럼 **모든 셀(자식 매크로 + top)**의 형상·참조를 1회 인덱싱, `load_def_unindexed`는 전부 스킵(내보내기는 64개 초과 참조도 원본 순서 순회).<br>  - LEF 매크로를 공유 `PhysCellDef`로 1회 생성(자식 외곽·핀·OBS의 **`ref_id: None`** 유지해 부모 `comp_id` 상속, `UsedLayers`에 핀·OBS 등록). 배치별 컴포넌트 이름은 top에 `Component(id)` 라벨 1회(LEF 없는 컴포넌트는 원점 마커+좌측 라벨 유지). DEF 8방향(`N/W/S/E` 반사 없음 `0/90/180/270°`, `FN/FS/FW/FE` X축 반사 후 `180/0/90/270°`), `ref_origin`은 배치점에서 회전한 `SIZE` 외곽 최솟값 차감, `origin_um`은 입력 배치점, `parent_bbox`는 외곽 밖 핀 포함 전체, `PhysComponentMeta.bbox`는 화면 좌표 외곽.<br>  - `tests/phys_def_xprobe.rs`: `tagged()`가 소유된 변환 결과를 반환하고 `rects/vias/labels`/`die` 및 LEF 유무 indexed/unindexed 동치·8방향 `1e-9`·Split 클릭 일치를 모두 검증.<br>• **`hier.rs`**: `IDENTITY`·단일 참조 fast-path(변환·배열 계산만 생략; 화면 교차·깊이·상속 ID 판정 유지; `summary_box`는 개별 셀 크기로 합친 배열 상자를 지우지 않음). 컴포넌트 라벨은 **크기가 알려진 컴포넌트 투영 크기 LOD만 적용하고 전역 512 상한 제거**(export 무제한). `array_range` 공선 2D는 한 축 고정 잔여 범위 또는 후보 확장 후 교차 판정. **P0의 0/비유한 `invert`와 `overview_scene` 가드 유지(`1e-12` 추가 금지)**.<br>• **`pdk.rs`**: `OnceLock`은 **불변 내장 프리셋 원본**만 공유(미등록 동적 레이어는 파일별 분리; 직전 캐시는 반복 조회 이득 확인 시에만 유지).<br>• **`cross_probe.rs`**: `nets` 맵 값에 `(DesignRef, Option<PortId>)` 저장해 선형 `find_port` 제거; 양방향 표 용량 예약(물리 ID 희소성 보존). | ~460줄<br>(1,380줄) |
| **Track P1-C**<br>`feat/p1-render-scene` | `src/scene.rs`<br>`src/render/mod.rs`<br>`src/render/box_tui.rs`<br>`src/render/braille.rs`<br>`src/render/halfblock.rs`<br>`src/render/pixel.rs`<br>`src/render/raster.rs`<br>`src/render/geom.rs`<br>`src/render/minimap.rs`<br>`tests/render_surfaces.rs`<br>`tests/render_export.rs` | **Scene & 터미널/래스터 렌더러 (`48.29 ms → < 16 ms`)**<br>• **`scene.rs`**:<br>  - `visible_items_into(&self, view, out: &mut Vec<(i32, usize)>) -> LayerLookup` 추가(`visible` 체크 선행, z·원순번 정렬, `visible_items_in` 내부 위임).<br>  - **길이 기반 `item_bounds` 파생 캐시 제거**(공개 `items[i]` 변형 시 오컬링 및 `Scene` 파생 `Debug`→회로도 다이제스트 파손 방지; export 장면에 항목당 32B 미부담). **사각형·심벌 클릭 `tolerance` 확대 제거**(축소 화면 오선택 방지). 빈 경로는 생성처에서 제외하고 `try_bounds`는 첫 유효 도형 기준 합집합.<br>• **`raster.rs`**:<br>  - `visible_items_into` 단일 호출.<br>  - 축정렬 `Primitive::Rect` 채우기·1px 외곽선(및 P0 정규화·이중 테두리 여백 유지)을 `pixmap.pixels_mut()` 직접 픽셀 스팬 블렌딩으로 전환: **4변을 각각 클립**(화면 밖 사각형의 뷰포트 테두리 왜곡 차단)하고, 0.08~0.17px 가는 금속선의 기존 AA hairline 밝기·부분 픽셀 면적·`fill_rgba`/`rgba`/레이어 알파 보존.<br>  - `Raster::text`: 화면 셀 앵커·글리프 오프셋(`fw=4` 시 `ox=-0.5`)·좌우 잘림·`?` 대체·비강조색 유지한 채 `pixels_mut()` 5×7 직접 블릿.<br>  - **연속 동일색 `Polyline`/`Polygon` 배칭 보류**(반투명 교차 이중 합성 차이 및 다음 Polygon 채움 순서 역전 방지).<br>• **`pixel.rs` / `halfblock.rs` / `braille.rs` / `box_tui.rs` / `geom.rs` / `minimap.rs`**:<br>  - 각 Surface에 스크래치 버퍼 내장(프레임 시작 시 사용 영역 초기화; `BoxSurface` `wires_dirty`는 실제 그린 후 초기화만 제어).<br>  - `PenScratch`로 `Pen::fill` 스캔라인 할당 제거; `polygon_outline`으로 닫기 `.clone()` 제거(닫는 변 1회만 그림).<br>  - `Canvas::fill_span` + 불투명 `a == 255` fast-path + `HalfBlockSurface` 단색(`top == bottom`) 시 `" "` + `bg(bottom)`(재사용 Buffer 잔상 초기화). **`tests/render_surfaces.rs:331-339, 355, 358, 370`** 단색 공백/경계 `▀` 픽셀 복원 검증으로 갱신(`:357, 369, 392` 및 `phase2_integration` 반블록 유지).<br>  - `geom.rs:28` `box_` 선할당을 해당 분기로 이동.<br>  - `minimap.rs`: `scratch: Dots` + `visible` 재사용 우선(전환 비용 실측 시에만 2슬롯 추가; 세대 0 미스 규칙 유지). | ~320줄<br>(960줄) |
| **Track P1-D**<br>`feat/p1-svg-frontend` | `src/export/svg.rs`<br>`src/verilog.rs`<br>`src/yosys.rs`<br>`src/schematic/mod.rs`<br>`src/schematic/route.rs`<br>`src/main.rs` *(export 쓰기만)*<br>`benches/sililand_bench.rs`<br>`tests/schematic_layout.rs`<br>`tests/svg_plotter.rs` | **SVG 스트리밍 & 프론트엔드/회로도 핫스팟**<br>• **`export/svg.rs` + `main.rs`**:<br>  - `pub fn write_svg(&Scene, SvgTheme, impl io::Write) -> io::Result<()>` 추가(`export_svg` 및 일반·등방성 경로 모두 동일 writer 사용, 기존 `let _ = writeln!` 오류 삼킴 제거). `main.rs:264`는 `BufWriter<File>`로 쓰고 **`out.flush()?`까지 경로 문맥을 붙여 전파한 뒤** `Exported` 메시지 출력(`e` 키 TUI 경로는 기존 유지).<br>  - 1패스 `O(N)` 레이어 버킷팅(보이는 빈 그룹·z 동률 순서·소수 1/2/3자리·이스케이프·금속 마스크 제외·Plotter 텍스트 구멍 보존), 무할당 `Display` 헬퍼(`Num1`/`Num3`/`Hex`/`Escaped`/`FillAttr`).<br>  - **XML `id` 일괄 치환 제거**(`L999/7`→`L999-7` 충돌 및 바이트 동치 파손 방지 — 기존 ID 정책 유지). `Gate::span` 실제 `hh <= 0`·역전 double-border만 건너뜀. Plotter `cut()` AABB 사전 필터링 + 0.5px 격자 보존 해칭(필요 시 독립 생략 가능).<br>• **`schematic/{mod,route}.rs` + `tests/schematic_layout.rs`**:<br>  - **1단계(P0 직후 10개 다이제스트 100% 무변경 확인)**: `Port::net_id` + 자식 포트 캐시, `driven: Vec<bool>`, 핀별 `BTreeSet` 제거, `petgraph` 전면 제거 및 정렬·중복제거 유향 `out_adj` 역순(`iter().rev()`) DFS(`:309` 무향 이웃 유지), **`len <= 1`에서는 정렬만 생략**(`order_pins`의 `node.y + first_row` 부여, `pack` 단일 `([0], 1)`·빈 `([], 0)`, 빈 모듈 `columns.len()-1` 안전 보존), 위상 기반 직접 Junction 계산(`cargo test --lib schematic::route`의 `junction_sweep_matches_scan`/`pack_matches_first_fit` 통과).<br>  - **2단계(병합 적용 및 재고정)**: `emit_net`에서 같은 넷·층·버스·색의 **실제 공유 끝점만** 병합(분기와 핀은 정점으로 남기고 T자 내부 차수 2·접점 좌표 순 보존). 병합 전후 `windows(2)`로 넷별 선분·마커와 `tests/yosys_netlist.rs:185` `assert_gate_pins` 대조 후 실제 변경된 다이제스트만 재고정.<br>• **`verilog.rs`**: `SourceText` 최상위 모듈 선택 + 내부 1패스 수집(P0의 스코프 Enter/Leave·열린 단자·와일드카드·선언 할당·내장 게이트 보존; 선언 뒤 처리할 인스턴스·assign은 원래 순서 재생으로 암시적 `NetId` 순서 보존). `text()`/`eval()` 단순 fast-path 실패 시 P0 괄호·단항 부호로 폴백. 블랙박스 `HashSet`은 중복 판정용(최초 포트 순서 `Vec` 유지). `Sources` 파일별 `Arc<Path>` 공유.<br>• **`yosys.rs`**: `Copy` `Bit { Id(u64), Const(u8) }`(`0/1/x/z` 경계 처리, LSB 우선 상수 묶음 및 묶음 순서 역전 보존), `JsonPortDir(PortDir)`. **희소 비트 ID(`1 << 40`) 과할당 차단**: `dense` 길이는 기존 `bit_count + 2` 상한 이내의 최댓값만 사용하고 그 밖은 기존 `sparse`에 유지.<br>• **`benches/sililand_bench.rs`**: P1.0에 추가한 3개 벤치 및 `HalfBlock` 바깥 생성 유지·최종 수치 확인. | ~410줄<br>(1,230줄) |

---

### Phase P1.2: 통합 및 의존성 정리 (Orchestrator, Wave 2 머지 후 `main`)

1. 4개 브랜치 머지 (`feat/p1-pnr`, `feat/p1-phys-scale`, `feat/p1-render-scene`, `feat/p1-svg-frontend`).
2. `Cargo.toml`에서 `rstar = "0.14"`와 `petgraph = "0.8"` 제거 후 `Cargo.lock` 갱신(P0의 `gds21` `[dev-dependencies]` 유지).
3. 전체 검증 게이트 실행 및 실측 기록:
   - `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo test --lib schematic::route`
   - `cargo bench --bench sililand_bench -- --quick` (`estimates.json` 실측 대조)
   - `cargo test --release --test phys_hier_perf -- --nocapture` + 제품 `load_gds` 단독 프로세스 피크 메모리(Linux `VmHWM` / Windows `PeakWorkingSet64`)

---

## 3. Search-First 결정

- **공간 인덱스 (`rstar` → 자체 레이어별 `FlatBvh` + `ShapeIndex`)**: `PhysCellDef`는 로드 후 읽기 전용 불변 데이터다. 레이어별 루트 + 보수적 `max_extent`(`f64` 또는 상향 반올림)로 숨긴 층과 서브트리 LOD를 O(1) 가지치기하고 직접 의존성 `rstar`를 제거한다. (`rstar` 레이어별 분리 비교는 선택 참고이며 P1 직접 의존성 제거 목표에 따라 자체 `FlatBvh` 채택.) `PhysShape` 96→56B, `CellRef` 152→96B, `BvhNode` 48B(`rustc 1.99.1` `x86_64-pc-windows-msvc` `size_of` 실측).
- **회로도 그래프 (`petgraph` 제거)**: `src/schematic/mod.rs:14` 한 곳에서만 `DiGraph`를 수동 스택 DFS에 사용하므로 정렬·중복제거 유향 `out_adj` + `iter().rev()` DFS로 대체해 직접 의존성 `petgraph`를 제거한다.

---

## 4. 기존 핀 테스트 영향 및 처리 절차

| 테스트 파일 · 함수 | 처리 절차 |
|---|---|
| **`tests/schematic_layout.rs`** (`fixture_scenes_match_pinned_digests`) | P0 병합 직후 10건을 기준선으로 고정 → P1-D 1단계(병합 전)에서 10건 무변경 확인 → 2단계(실제 공유 끝점 병합)에서 병합 전후 넷별 선분·마커·`assert_gate_pins` 대조 후 실제 변경된 값만 재고정. (`Scene`에 파생 `Debug`를 바꾸는 필드를 두지 않는다.) |
| **`tests/phys_def_xprobe.rs`** (`L58-68`, `L132`, `L259`) | 매크로 3 + top 1(`cells.len() == 4`, `top.refs.len() == 3`), `cells[top_cell].shapes`, 소유 변환 결과를 모으는 `tagged()` 갱신 + LEF 유무 indexed/unindexed 동치·8방향 `1e-9`·Split 클릭 대상 일치 유지. |
| **`tests/phys_gds.rs`** & **`tests/phys_hier_perf.rs`** | `s.bbox()`, 박싱된 `Polygon`/`Label`, `CellRef` 배열 접근자 정합. `ShapeIndex::size()` 및 `phys_hier_perf` 33ms/250MB 유지(전역 라벨 상한 제거로 라벨 누락 없음). |
| **`tests/pnr_route.rs`** (`L376`, `L395`) | 동률 조기 종료 미적용, 2~4핀 순서 유지·고팬아웃 Prim 평가. 완전 배선 4건(40,40,80,80)·노드 배타·비아·최대 직선·결정론 보존 및 혼잡 6건 **각 seed 하한(19, 17, 18, 16, 20, 20) 이상** 확인 후 경로 표현 차이만 재고정. |
| **`tests/render_surfaces.rs`** (`L331-339, 355, 358, 370`) | 단색 셀(`" " + bg`)과 경계 셀(`"▀" + (fg, bg)`) 두 픽셀 복원 검증으로 갱신(`L357, 369, 392` 및 `phase2_integration` 유지). |

---

## 5. 후속 Phase 인계 계약

- **→ P2-A/B**: 25% 오버스캔 조회에서 라벨이 임의로 잘리지 않고(전역 512 상한 제거), DEF 매크로 도입으로 `ref_levels`가 `0 → 1`이 되므로 `<` 깊이 0 제한에서도 배치별 상자·선택을 유지한다. 미니맵은 세대 0 미스 규칙 공유.
- **→ P2-C**: `OnceLock`에 사용자 동적 레이어를 섞지 않는다. `PhysicalLayout.{divider_char, bus_bit_chars}`와 `_with_stack` 4종은 P2-C가 추가한다. `cross_probe.rs` `insert_phys` 역방향 갱신과 포트 별칭 동기화를 P2-C로 인계한다.
- **→ P2-D**: `petgraph` 제거 상태 위에 P2-D 반복 Tarjan SCC를 올린다. `unrouted_nets` 추가 시 P1-A의 스냅샷 규약을 따른다. `yosys.rs` 리프는 `net_id: None`·`Arc<Path>`를 보존한다.
- **→ P3.0/P3-D**: P1은 `render(&mut self, ...)` 시그니처를 유지하고 P3.0에서 `FrameContext`로 일괄 전환한다. P3-D `to_physical_layout`은 `rstar` 없이 P1-B의 `PhysCellDef::new`/`build_index`(`FlatBvh`)와 `pub(crate)` 형상 생성자를 사용한다.

---

## 6. 트랙별 워커 Brief (Wave 2 병렬 투입용)

### Track P1-A Worker Brief (`feat/p1-pnr`)
```text
Goal: Make `pnr_pipeline/synth_200_cells` finish in under 30 ms while preserving deterministic, legal placement, 100%-routed complete fixtures, and >= baseline routed counts on all 6 congested seeds (19, 17, 18, 16, 20, 20).
Size: core about 380 lines; stop and report if new/rewritten product code reaches 1,140 lines
Don't: introduce tie early-stop (`>= best_failed`); over-estimate A* heuristic with `distance(j, u)` when targeting whole net tree; touch files outside src/pnr/{mod,netlist,place,route,scene}.rs and tests/pnr_{place,route,integration}.rs; add flags or receipts
Done when:
  - `netlist.rs`: dense `Vec<Vec<Terminal>>`, `Port::net_id` fast-path (fallback only for `None` leaves), child port map cache, `ends` reuse, P0 `DesignRef::Instance(module_id, inst.id)` intact.
  - `place.rs`: empty-net fast Floorplan exit (keeping P0 empty-row handling & I/O routing), O(P) `1/(deg-1)` `initial_slots`, O(1) `nearest_row` (front row on ties), decoupled SA with CSR + `net_stamp` incremental `i64` delta HPWL, full rollback on reject, epoch-end legalized `best`/display (no penalty in HUD; resync caches if starting next epoch from legalized coords).
  - `route.rs`: `owner: Vec<u32>` + layer-0 `pin: Vec<u32>` (`j < plane` check in both BFS & A*, no boundary underflow), division-free `[_; 6]` neighbors, 4096-pop `cancel` check (and stop before fallback `search(None)`), `>` kept + `ripped == 0` exit, high-fanout Prim evaluation keeping 2-4 pin order & tree bbox heuristic, cached per-net routes & incremental congestion/wirelength (horiz->vert->sorted unique vias preserved, independent best pass).
  - `cargo test --test pnr_place --test pnr_route --test pnr_integration --test pnr_floorplan`, `cargo clippy --all-targets -- -D warnings`, and `cargo bench --bench sililand_bench -- pnr_pipeline --quick` pass with `synth_200_cells < 30 ms` and all 6 congested seeds >= (19, 17, 18, 16, 20, 20).
Objections: one section in the report, with file:line evidence
```

### Track P1-B Worker Brief (`feat/p1-phys-scale`)
```text
Goal: Replace `rstar` with per-layer `FlatBvh` (`ShapeIndex`), shrink `PhysShape` (96->56B) and `CellRef` (152->96B), share DEF LEF macros as `PhysCellDef` + `CellRef`, and speed up 100k–1M physical queries (`flat_query_full < 0.7 ms`, `flat_overview < 0.6 ms`).
Size: core about 460 lines; stop and report if new/rewritten product code reaches 1,380 lines (if tight, trim 1-entry PDK cache before core index/DEF sharing)
Don't: edit Cargo.toml/Cargo.lock (rstar removal is P1.2); add global 512 label cap or `1e-12` `invert` threshold; mutate shared `OnceLock` preset with per-file dynamic layers; touch files outside src/phys/{mod,def_lef,gds,hier,pdk,cross_probe}.rs and tests/{phys_hier_perf,phys_def_xprobe,phys_gds}.rs
Done when:
  - `mod.rs`: zero `rstar` imports; `ShapeIndex`/`FlatBvh` with `f64` or rounded-up `max_extent` (preserving Via 0.72 and original-index tie-break), `size()` kept; `PhysShape::bbox()` + boxed Polygon/Label; `CellRef` without `inst_name` + boxed `ArrayGrid` (3x1 row vector preserved); `ref_tree` for `refs.len() > 64`; `pub(crate)` constructors for P3-D.
  - `def_lef.rs`: indexes ALL cells in `load_def` (skips all in `load_def_unindexed`, exports >64 refs in original order); shared macro `PhysCellDef` keeps child `ref_id: None` (inheriting parent `comp_id`), registers pin/OBS layers in `UsedLayers`, keeps per-instance labels on top cell and 8-orient + `ref_origin` + `origin_um` + `parent_bbox` + `PhysComponentMeta.bbox` exact (`1e-9` + LEF indexed/unindexed equivalence + Split click equivalence).
  - `hier.rs`: `IDENTITY` & single-ref fast-paths (preserving clip/depth/id checks and `summary_box` aggregate bounds), component-bbox label LOD only (no global cap, export unlimited), collinear 2D `array_range` fix, P0 0/non-finite `invert` & `overview_scene` kept.
  - `pdk.rs` immutable preset `OnceLock` + `cross_probe.rs` `(DesignRef, Option<PortId>)` & pre-sized maps.
  - `cargo test --test phys_hier_perf --test phys_def_xprobe --test phys_gds --test phase4_integration --test flow_runner`, `cargo clippy --all-targets -- -D warnings`, and `cargo bench --bench sililand_bench -- phys_100k --quick` pass with `flat_query_full < 0.7 ms` and `flat_overview < 0.6 ms` (plus `build_index` & single-process peak RAM measured).
Objections: one section in the report, with file:line evidence
```

### Track P1-C Worker Brief (`feat/p1-render-scene`)
```text
Goal: Reuse scratch buffers across same-size rerenders and replace per-rect `tiny-skia` path overhead with direct pixel spans so `flat_raster_1800x1008 < 16 ms`, `flat_raster_480x320 < 8 ms`, and `flat_halfblock_120x40 < 0.8 ms`.
Size: core about 320 lines; stop and report if new/rewritten product code reaches 960 lines
Don't: add length-only `item_bounds` cache or change `Scene`'s `Debug` output; expand `Rect`/`Symbol` hit-test tolerance; batch translucent `Polyline`/`Polygon` strokes (preserves draw order); break `render_box`/`visible_items_in`; touch files outside src/scene.rs, src/render/{mod,box_tui,braille,halfblock,pixel,raster,geom,minimap}.rs, and tests/render_{surfaces,export}.rs
Done when:
  - `scene.rs`: `visible_items_into` (visible check before `intersects`, z + original-index sort), `try_bounds` starting union on first valid item.
  - `raster.rs`: single `visible_items_into`; direct `pixels_mut()` fill & 1px stroke for axis-aligned `Rect` preserving 4-edge clipping (no off-screen border artifacts), thin-wire AA brightness, alpha, and P0 rect/double-border guards; `Raster::text` direct 5x7 blit preserving cell anchor/offset/`?`/dim color.
  - `pixel.rs`/`halfblock.rs`/`braille.rs`/`box_tui.rs`/`geom.rs`/`minimap.rs`: embedded reusable scratch buffers cleared per frame, `wires_dirty` gating clears only after drawing, `PenScratch`, `polygon_outline` (single closing edge), `Canvas::fill_span` + opaque fast-path, `HalfBlockSurface` `" " + bg` on solid cells (updating `tests/render_surfaces.rs:331-339,355,358,370` to reconstruct pixel colors while keeping `:357,369,392` and `phase2_integration`), `geom.rs:28` deferred `box_`, `MinimapCache` scratch reuse (gen-0 miss preserved).
  - `cargo test --test render_surfaces --test render_export --test tui_integration --test phase2_integration --test schematic_layout`, `cargo clippy --all-targets -- -D warnings`, and `cargo bench --bench sililand_bench -- phys_100k --quick` pass with `flat_raster_1800x1008 < 16 ms`, `flat_raster_480x320 < 8 ms`, and `flat_halfblock_120x40 < 0.8 ms`.
Objections: one section in the report, with file:line evidence
```

### Track P1-D Worker Brief (`feat/p1-svg-frontend`)
```text
Goal: Stream CLI SVG export without building a giant `String` or per-item temp strings, remove `petgraph` and quadratic hotspots from schematic/Verilog/Yosys frontends, and finalize P1 scale benchmarks.
Size: core about 410 lines (excluding benches); stop and report if new/rewritten product code reaches 1,230 lines (hatching/direct-junction are independently droppable if budget tightens)
Don't: edit Cargo.toml/Cargo.lock (petgraph removal is P1.2); rewrite XML layer IDs (`L999/7` stays unchanged); allocate Yosys `dense` by raw `max_bit_id` (breaks `1 << 40` sparse test); swallow `io::Write` errors; touch files outside src/export/svg.rs, src/verilog.rs, src/yosys.rs, src/schematic/{mod,route}.rs, src/main.rs, benches/sililand_bench.rs, and tests/{schematic_layout,svg_plotter}.rs
Done when:
  - `export/svg.rs` + `main.rs`: `write_svg` (used by `export_svg` and both normal/isotropic paths) streams to `BufWriter<File>` in `main.rs`, propagates `write_svg()?` and `out.flush()?` with path context BEFORE printing `Exported`; O(N) layer bucketing + zero-alloc `Display` formatters + AABB mask pre-filter preserving byte-for-byte snapshot (`svg_snapshot_of_a_small_scene`), empty visible groups, z-tie order, and 0.5px hatch grid; guard only real `hh <= 0` / inverted double-border.
  - `schematic/{mod,route}.rs`: Stage 1 removes `petgraph` (sorted deduped directed `out_adj` + `.iter().rev()` DFS, keeping undirected `:309` neighbors), adds `Port::net_id`/child port cache/`driven: Vec<bool>`, skips only sorting on `len <= 1` (preserving single-pin y-offset & `pack` `([0],1)`/`([],0)`), passes `cargo test --lib schematic::route` and all 10 P0-baseline digests unchanged; Stage 2 merges only truly endpoint-sharing collinear segments per net/layer/bus/color (keeping T-junctions & pin vertices), verifies net segments & `assert_gate_pins`, and re-pins only actually changed digests.
  - `verilog.rs`: single-pass module collection preserving P0 scopes/open ports/wildcards/decl assigns/gates & original `NetId` order, fast-path `text()`/`eval()` falling back to P0 parser, blackbox `HashSet` keeping insertion order, shared per-file `Arc<Path>`.
  - `yosys.rs`: `Copy` `Bit { Id(u64), Const(u8) }` (LSB-first const ordering preserved), `JsonPortDir`, `dense` capped at `bit_count + 2` (keeping `sparse` for `1 << 40`).
  - `cargo test --test schematic_layout --test svg_plotter --test verilog_fixtures --test yosys_netlist --test render_export`, `cargo test --lib schematic::route`, `cargo clippy --all-targets -- -D warnings`, and `cargo bench --bench sililand_bench -- --quick` pass (`fanout_2k` and `svg_export_100k`/`def_lef_load`/`pnr_synth_200_place_vs_route` recorded).
Objections: one section in the report, with file:line evidence
```
