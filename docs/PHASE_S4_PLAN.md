# `sililand` Phase S4 구현 계획서 (v2.0)

본 문서는 S1·S2·S3 (v2.0) 병합 완료 후 수행하는 **Phase S4 (순수 Rust OASIS `.oas` 스트리밍 리더 · ASCII DRC 위반 오버레이 · Synopsys Tcl Flow 러너 · All-in-One ASIC Learning Lab)** 병렬 실행 계획서다.  
제품 방향은 **시각화 기반 ASIC/EDA 학습 도구**다 — *"GDSII vs OASIS 테이프아웃 차이, DRC 위반이 레이아웃 어디에 찍히는지, 그리고 RTL → 합성 → 타이밍(STA) → 기생 RC → 물리 배치·배선 → OASIS/DRC 전 과정을 하나의 내장 학습 랩(`alu_top`)으로 체험하기"*.

- **기준 커밋**: `main` (`28e1c5d` + S1·S2·S3 v2.0 병합본, Rust Edition 2024, `[lints.rust] unsafe_code = "forbid"`)
- **승인된 신규 런타임 의존성 (S4 전용 1개)**:
  ```toml
  flate2 = { version = "1", default-features = false, features = ["rust_backend"] }
  ```
  - **의존성·안전성·정적 빌드 판정 (`REVIEW_S4.md` 검증 반영)**:
    - `flate2 1.1.11`은 이미 `png`/`ratatui-image` 경로로 `Cargo.lock`에 포함되어 있으며, 직접 의존성 1건을 선언해 lock의 `sililand` 의존 목록만 갱신한다(OASIS `C-BLOCK` RFC 1951 raw DEFLATE 해제 전용).
    - Cargo 기능 합산(feature unification)으로 `png`/`ratatui-image` 경로의 `default` 기능도 유지되나, Windows 및 Linux `musl` 대상 빌드 그래프는 `rust_backend → miniz_oxide`를 선택하며 `libz-sys`/`zlib-rs`는 활성화되지 않는다(`Cargo.lock` 항목과 실제 빌드 그래프 구분).
    - `sililand` 패키지 자체는 `[lints.rust] unsafe_code = "forbid"`를 그대로 유지하고 압축 백엔드 `miniz_oxide`도 `#![forbid(unsafe_code)]`이지만, `flate2` 크레이트 내부 `mem.rs`에는 내부 `unsafe`가 존재한다 — 문서와 안내에 Rust 압축 백엔드와 `sililand` 자체 `unsafe_code = "forbid"` 정책을 정확히 표기한다.
    - `flate2`는 `x86_64-unknown-linux-musl` 및 `aarch64-unknown-linux-musl` 양쪽에서 깨끗이 빌드되며, `#![forbid(unsafe_code)]` + `DeflateDecoder` 최소 바이너리가 `rust-lld`로 정적 ELF(`PT_INTERP` 없음, `DT_NEEDED == 0`)를 생성함을 확인했다. 통합 릴리스 바이너리는 기존 `.github/workflows/release.yml`의 `cargo zigbuild --release --locked`로 검증한다.

---

## 1. S4 목표 / S1–S4 교차 계약 / 규모 예산 / 완료 조건 (Done when)

### 1.1 목표 (Goal)
1. **`src/phys/oasis.rs` (순수 Rust 스트리밍 SEMI P39 OASIS 리더)**: `.oas`/`.oasis` 파일을 스트리밍 로드해 기존 GDSII/DEF와 동일한 `PhysicalLayout`(지연 `CellRef` + `ArrayGrid` + 레이어별 `FlatBvh`/`ShapeIndex` + `PdkStack` 해소)을 생성하고, `.gds`/`.def`가 쓰이는 모든 진입점(기본 열기, `layout`, `export`, `flow` 단계 감시)에서 대소문자 무관하게 자동 인식한다.
2. **`src/phys/drc.rs` (ASCII DRC 파서 & 오버레이)**: **Calibre RVE 호환 ASCII 부분집합**(`p` 폴리곤 / `e` 엣지 쌍 / `CN` 셀 좌표 변환 / `PV` 속성 스킵 / 단위 스케일 / 다중 행 설명)과 **학습용 rule-box 텍스트** 두 포맷을 읽고, 예약 레이어 `LayerId::DRC_MARKERS = LayerId(8)` 오버레이, TUI `V` 토글·`(` / `)` 순차 점프+센터링, Inspector 규칙 상세·μm 좌표, `--drc <FILE>` CLI 플래그(`layout`, `export`)를 연결한다.
3. **`src/phys/flow.rs` (Synopsys Tcl Flow 러너 & OASIS 단계 감시)**: `FlowTool::{FcShell, Icc2Shell, DcShell}`(`--tool` 선택, `[extra_args..., "-f", script]` 실행)과 `$SILILAND_RUN_DIR` 기반 `.def`/`.gds`/`.oas`/`.oasis` 원자적 단계 감시를 추가하고 크로스플랫폼 mock 실행파일로 검증한다.
4. **All-in-One ASIC Learning Lab (`fixtures/synopsys/` 12종 + 공용 `fixtures/layout/alu_sky130.lef`)**: S1~S4 전체 산출물(S1 2종 `mini_stdcell.lib`·`alu_syn.vg`, S2 3종 `alu_timing.rpt`·`alu.sdc`·`alu.sdf`, S3 4종 `mini_pdk.tf`·`mini_pdk.map`·`alu_icc2.def`·`alu.spef`, S4 3종 `alu_top.oas`·`alu_drc.rve`·`fc_flow.tcl`)과 기존 `fixtures/layout/alu_sky130.lef`를 단일 `alu_top` 학습 랩으로 묶어 통합 E2E(`tests/asic_learning_lab.rs`)와 `README.md` 실습 가이드로 완결한다.

### 1.2 S1–S4 교차 정렬 계약 (S1/S2/S3 v2.0과 정확히 일치)

| 항목 | S1–S4 통합 계약 | S4 적용 상세 |
|---|---|---|
| **통합 `ViewerOptions`** (`src/tui/mod.rs`) | S1: 6필드 `LoadConfig`(`lib`) + `ViewerOptions { pub show_pg: bool }` + `run*_with_options` → S2: `+ pub sta: Option<StaBundle>` → S3: `+ pub spef: Option<SpefSummary>` | S4는 `ViewerOptions`에 `pub drc: Option<DrcReport>` 1필드만 추가하고 `run_layout_with_options` 단일 경로에서 `show_pg` + `sta` + `spef` + `drc`를 동시 전달한다. **조합별 진입점 신설 0건.** |
| **통합 `overlay_gen` & 캐시 키** (`src/tui/{app,inspector}.rs`) | S2: `App::overlay_gen: u64` + `App::bump_overlay(&mut self)`를 `QueryKey`·`InspectorKey`에 배선 → S3: `set_spef`/`toggle_rc_heatmap`이 `bump_overlay()` 호출 | S4는 `App::set_drc(&mut self, drc: DrcReport)`·`toggle_drc`·`step_drc`에서 `self.bump_overlay()`를 호출한다. **S2/S3 `QueryKey`/`InspectorKey` 선행 필드를 덮어쓰거나 삭제하지 않는다.** |
| **예약 `LayerId` & `is_overlay`** (`src/scene.rs`) | `5`=`TIMING_PATH`, `6`=`CLOCK_TREE`, `7`=`PARASITIC_RC`, `8`=`DRC_MARKERS` | `LayerId::is_overlay(self)`를 `matches!(self.0, 5 \| 6 \| 7 \| 8)`로 확장(`is_pnr`/`is_physical`/`is_layout`은 `8`에서 모두 `false`). |
| **물리 씬 오버레이 Z-순서** (overflow-safe) | 적용 순서: **RC → Clock → Timing → DRC** | `DRC_MARKERS`의 `z_order = 1000.max(max_base_z.saturating_add(40))` (`max_base_z`는 `!l.id.is_overlay()`인 기본 레이어의 최대 `z_order`, 없으면 `0`). 사용자 PDK `z > 1000`에서도 최상단 보장 + `i32` 오버플로 안전. |
| **TUI 키바인딩** (`src/tui/input.rs`) | S1: `P`, S2: `t`/`{`/`}`/`x`, S3: `w`, 기존 소문자 `v` | S4: `V`(DRC 오버레이 토글), `(` / `)`(이전/다음 DRC 위반 점프) — 전 페이즈 무충돌. |
| **학습 랩 파일** (`fixtures/synopsys/`) | 총 **12파일** + 기존 `fixtures/layout/alu_sky130.lef` 공유 (`alu_icc2.lef` 미생성) | S4 추가 3종: `alu_top.oas`, `alu_drc.rve`, `fc_flow.tcl`. |

### 1.3 규모 예산 (Size)
*(테스트·픽스처·문서 제외 새로 쓰거나 수정한 제품 코드 기준 — 트랙별 개별 중단선, 삭제분 상계 금지)*

| 단계 / 트랙 | Core 추정 (`N`) | 3× 중단선 (`3 × N`) | 산정 기준 |
|---|---:|---:|---|
| **S4.0** (의존성·계약 고정) | ~80줄 | 240줄 | `Cargo.toml` `flate2` + `scene.rs` `DRC_MARKERS`·`is_overlay` + `gds.rs` `RawCell`/`RawRef` 전 필드 `pub(crate)`·`build_physical_layout`·`ribbon_polygon` + `phys/mod.rs` + `drc.rs` 타입·overflow-safe Z `append_to_scene`·스텁 + `oasis.rs` 스텁 |
| **Track S4-A** (OASIS 리더) | ~560줄 | 1,680줄 | 원시 타입·1/2/3/g-delta·point-list `0..=5`·repetition `0..=11` (~190) + 매직/START/256B END/레코드/모달/전방 이름표/`C-BLOCK`/PROPERTY·XGEOMETRY (~230) + TRAPEZOID `23..=25`·CTRAPEZOID `26`(`0..=25`)·기하/계층 조립 (~140) *(학습+KLayout/GDSTK 기하 전체 부분집합 현실 예산)* |
| **Track S4-B** (DRC ASCII 파서) | ~180줄 | 540줄 | Calibre RVE 호환 ASCII 부분집합(`CN` 좌표 변환·`PV` 스킵·`p`/`e`·설명 물리 행 계수, ~110) + 학습용 rule-box 텍스트 + 비재시도 포맷 자동 판별 (~70) |
| **Track S4-C** (Synopsys Tcl Flow) | ~70줄 | 210줄 | `FlowTool::{FcShell,Icc2Shell,DcShell}` + `is_tcl` + OpenROAD/Synopsys 인자 분리 + LibreLane 전용 `check_extra_args`/`docker` 제한 + `.oas`/`.oasis` 감시·`tcl_outputs`·`load_stage`·오류 문구 |
| **Track S4-D** (TUI DRC 오버레이) | ~125줄 | 375줄 | `LayoutState` DRC 상태·`set_drc`/`toggle_drc`/`step_drc`·`bump_overlay`·`requery`/`export`·Split 포커스/줌 보존 (~50) + `input.rs` 위임 (~10) + `inspector_lines` 합류·상단 배지·HELP (~65) |
| **Wave S4.2** (CLI·학습 랩 통합) | ~65줄 | 195줄 | `main.rs` `.oas`/`.oasis`·`--drc`·`-o *.oas/*.oasis` 차단·`ToolArg`·선행 검증 + `tui/mod.rs` `ViewerOptions.drc` 배선 *(E2E 테스트·`README.md` 별도)* |

### 1.4 완료 조건 (Done when)
1. `src/phys/oasis.rs`가 `%SEMI-OASIS\r\n`, `START`/256바이트 `END`(KLayout 다중 바이트 0패딩 포함), `u-int`/`s-int`/`real`(`0..=7`), `1-delta`/`2-delta`/`3-delta`/`g-delta`, `point-list` `0..=5`, `repetition` `0..=11`(정규 2D/1D `PLACEMENT`는 지연 `ArrayGrid`), `offset_flag` `0`/`1` 양쪽 테이블 위치와 전방 `CELLNAME`/`TEXTSTRING` 해소, 정확한 모달 규칙, `CELL`, `PLACEMENT`(`17`/`18`), `RECTANGLE`, `POLYGON`, `PATH`, `TRAPEZOID`(`23..=25`), `CTRAPEZOID`(`26`, 타입 `0..=25`), `TEXT`, `PROPERTY`/`XGEOMETRY` 모달 소비, `C-BLOCK`(RFC 1951 raw DEFLATE 입출력 길이 이중 검증)을 스트리밍 로드해 `PhysicalLayout`(`FlatBvh`/`ShapeIndex` + `PdkStack`)을 생성한다.
2. `src/phys/drc.rs`가 **Calibre RVE 호환 ASCII 부분집합**(`CN` 좌표 변환, `PV` 스킵, `p`/`e`, 0건·헤더-EOF)과 **학습용 rule-box 텍스트**를 파싱해 `DrcReport`를 만들고, `LayerId::DRC_MARKERS = LayerId(8)`에 overflow-safe Z-order로 박스/폴리곤/독립 선분 폴리라인/라벨을 렌더하며, TUI `V` 토글·`(` / `)` 순차 점프(Split 시 우측 포커스 전환 + 현재 줌 유지 + `z` 복원 + `e` 물리 SVG)·Inspector 규칙 설명+μm 좌표·SVG 실제 마커 좌표/선분 내보내기가 동작한다.
3. `src/phys/flow.rs`와 `sililand flow --tool fc_shell|icc2_shell|dc_shell`이 `[extra_args..., "-f", script]`과 `$SILILAND_RUN_DIR`로 Tcl 스크립트를 실행하고 원자적 `.tmp`→rename으로 발행된 `.def`/`.gds`/`.oas`/`.oasis` 단계를 라이브 스트리밍하며, LibreLane 전용 `check_extra_args`/`docker` 검사가 Synopsys 인자에 간섭하지 않고, 기존 `tests/flow_runner.rs`가 무변경 통과한다.
4. `tests/asic_learning_lab.rs`가 `fixtures/synopsys/` 12종 + 공용 `fixtures/layout/alu_sky130.lef`를 대상으로 (a) `alu_syn.vg` ↔ `alu_icc2.def` + SDC/STA/SDF/SPEF 정합, (b) `alu_top.oas` + `mini_pdk.map`의 top 셀명·다이 경계 기하·`met1 68:20` 배선·배열/변환 좌표·`alu_drc.rve` 다이 내부 좌표, (c) 전 플래그 CLI 검증 및 별도 `TestBackend` 다중 오버레이(`show_pg`+STA+SPEF+DRC) 공존·점프·되돌리기, (d) `alu_top.oas`+`alu_drc.rve` SVG 실제 마커 좌표, (e) mock `fc_shell`의 `.def`+`alu_top.oas` 스트리밍을 종단간 검증한다.
5. `README.md`가 OASIS/DRC/Synopsys Tcl 기능, 키바인딩(`modals.rs::HELP` 대조), 2종 실행 예제(DEF+`.tf` 풀스택 / OASIS+`.map`+DRC 테이프아웃), 최종 `GDS` 슬롯 안내, 상용 셸 전제 조건, `fc_flow.tcl` 역할이 포함된 **ASIC Learning Lab** 가이드를 반영한다.
6. `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, `cargo bench --no-run`, 그리고 release 빌드 `sililand export`의 `alu_top.oas` + `alu_drc.rve` → SVG 검증이 모두 통과하고 `unsafe_code = "forbid"`가 유지된다.

---

## 2. S4 병렬 실행 구조 & 기술 계약 · 충돌 선행 해소

### 2.1 전수 대조 및 기술 세부 계약

1. **S4.0 의존성·공용 계약 고정 (`Cargo.toml`, `Cargo.lock`, `src/scene.rs`, `src/phys/gds.rs`, `src/phys/mod.rs`, `src/phys/drc.rs`, `src/phys/oasis.rs`)**:
   - `Cargo.toml`: `flate2 = { version = "1", default-features = false, features = ["rust_backend"] }` 1건 추가(`Cargo.lock` 갱신).
   - `src/scene.rs`:
     - `pub const DRC_MARKERS: LayerId = LayerId(8);` 추가.
     - `LayerId::is_overlay(self) -> bool`을 `matches!(self.0, 5 | 6 | 7 | 8)`로 확장.
   - `src/phys/gds.rs` (공개 API·GDSII 동작 100% 불변):
     - `RawCell` 구조체와 **모든 필드** `pub(crate) name: SmolStr`, `pub(crate) shapes: Vec<PhysShape>`, `pub(crate) refs: Vec<RawRef>`, `pub(crate) elems: usize`를 `pub(crate)`로 동결(`elems`는 반복 전개 전 원소 레코드당 1회 계수).
     - `RawRef` 구조체와 **모든 필드** `pub(crate) name: SmolStr`, `pub(crate) origin: Point`, `pub(crate) strans: (f64, bool, f64)` (`(angle_deg, reflect_x, mag)`), `pub(crate) array: Option<Box<ArrayGrid>>`를 `pub(crate)`로 동결.
     - `read_gds` 본문(`src/phys/gds.rs:134-220`)에서 `pub(crate) fn build_physical_layout(raw: Vec<RawCell>, path: &Path, top: Option<&str>, stack: PdkStack, index: bool, format: &str) -> Result<PhysicalLayout>` 추출. `format` (`"GDSII"` / `"OASIS"`)을 `select_top`(빈 파일 오류)과 `post_order`(순환 참조 오류) 양쪽 문구에 전달한다. 명시 `top` 우선 → 미참조 셀 중 `elems` 최댓값 첫 셀 선택, 도달 셀만 bottom-up `PhysCellDef::assemble`, 순환 경로 포맷 유지, 그리고 `index == true` 경로에서만 `PhysCellDef::assemble` 후 `build_index`를 **1회** 호출한다.
     - `path_geom`(`src/phys/gds.rs:565-624`)에서 GDS 전용 기본 폭/`PATHTYPE` 해석 이후를 `pub(crate) fn ribbon_polygon(pts: &[Point], hw_um: f64, begin_ext_um: f64, end_ext_um: f64) -> Option<PhysGeom>`으로 추출해 μm 중심선·반폭·양끝 연장을 받고 연속 중복점 제거 및 2점 미만 `None` 처리를 공유한다.
   - `src/phys/drc.rs` (Wave S4.1의 Track S4-B와 Track S4-D 병렬화용 동결 계약):
     ```rust
     #[derive(Debug, Clone, PartialEq)]
     pub enum DrcGeom {
         Box(Aabb),                     // 칩 좌표 (+Y up, μm)
         Polygon(Vec<Point>),           // 칩 좌표 (+Y up, μm)
         Edges(Vec<(Point, Point)>),    // 칩 좌표 (+Y up, μm)
     }
     #[derive(Debug, Clone, PartialEq)]
     pub struct DrcViolation {
         pub rule_idx: usize,
         pub geom: DrcGeom,
         pub bbox_um: Aabb,             // 칩 좌표 (+Y up, μm)
     }
     #[derive(Debug, Clone, PartialEq)]
     pub struct DrcRule {
         pub name: SmolStr,
         pub description: String,
     }
     #[derive(Debug, Clone, Default, PartialEq)]
     pub struct DrcReport {
         pub cell_name: SmolStr,
         pub rules: Vec<DrcRule>,
         pub violations: Vec<DrcViolation>,
     }
     ```
     - `DrcViolation::world_bbox(&self) -> Aabb` (`chip_aabb_to_world(self.bbox_um)`, 칩 Y 반전 1회).
     - `DrcReport::append_to_scene(&self, scene: &mut Scene, view_world: Option<Aabb>, selected: Option<usize>)`:
       - `max_base_z = scene.layers.iter().filter(|l| !l.id.is_overlay()).map(|l| l.z_order).max().unwrap_or(0);`
       - `z_order = 1000i32.max(max_base_z.saturating_add(40));`
       - `LayerId::DRC_MARKERS`(`name: "DRC"`, `z_order`, `visible: true`, `color: Rgba::rgb(255, 64, 128)`, `opacity: 255`)가 `scene.layers`에 없으면 추가.
       - `view_world`가 `Some(area)`이면 `world_bbox.intersects(area)`인 위반만 추가(`None`이면 SVG 내보내기용으로 화면 밖 포함 전체 추가).
       - 모든 DRC `SceneItem`은 **`design_ref: None`**(클릭·선택·크로스프로브 비간섭), `scene.items`에 직접 push해 **`scene.bounds`(칩 외곽) 불변**, `DrcGeom::Edges`는 **선분마다 독립 `Primitive::Polyline`**으로 방출(유령 연결선 금지), 좌표는 칩→월드 Y 반전 1회만 적용.
       - 일반 위반은 선홍색 테두리+반투명 채움(`alpha 64`), 선택 위반(`selected == Some(i)`)은 밝은 노란색(`Rgba::rgb(255, 240, 80)`) + `#<i+1> <rule_name>` 라벨로 강조한다(물리 SVG 렌더러는 `double_border`/`is_bus`를 사용하지 않으므로 색·라벨로 선택을 구분).
       - `query_viewport` 뒤 `put_scene` 전에 직접 호출되어 `SHAPE_LOD_CELLS` (`0.35`) 및 계층 깊이 컬링에서 자연히 제외된다.
     - `parse_drc(text: &str) -> Result<DrcReport>`와 `load_drc(path: &Path) -> Result<DrcReport>`는 S4.0에서 스텁으로 두고 Track S4-B가 구현한다.
   - `src/phys/oasis.rs`: 4종 로더 시그니처 스텁.
   - `src/phys/mod.rs`: `pub mod drc; pub mod oasis;` 선언 및 `DrcGeom`, `DrcReport`, `DrcRule`, `DrcViolation`, `load_drc`, `parse_drc`, `load_oasis`, `load_oasis_unindexed`, `load_oasis_with_stack`, `load_oasis_unindexed_with_stack` 재노출.

2. **Track S4-A SEMI P39 OASIS 스트리밍 리더 (`src/phys/oasis.rs`) 정밀 계약**:
   - **공개 진입점 4종** (`gds.rs`와 1:1 대칭): `load_oasis`, `load_oasis_unindexed`, `load_oasis_with_stack`, `load_oasis_unindexed_with_stack`.
   - **매직, `START` & 256바이트 `END`**:
     - 매직 13바이트 `%SEMI-OASIS\r\n` 엄격 확인.
     - `START`(1): `version: a-string` (`"1.0"`), `unit: real` (DBU per μm, 양의 유한값만 허용) → **`dbu_um = 1.0 / unit`** (예: `unit = 1000`이면 1000 DBU = 1 μm이므로 `dbu_um = 0.001`; GDSII의 `meters_per_dbu * 1e6`과 구별), `offset_flag: u-int` (`0` 또는 `1`).
     - `offset_flag`는 6개 `(strict, offset)` 쌍(`CELLNAME`, `TEXTSTRING`, `PROPNAME`, `PROPSTRING`, `LAYERNAME`, `XNAME` 순)의 위치만 결정한다(`0`이면 `START`, `1`이면 `END`에서 소비). 실제 이름 레코드는 `END` 앞에 위치하며 양쪽 모두 전방 참조가 가능하다.
     - `END`(2): ID 포함 **총 256바이트**를 끝까지 소비해 절단을 검출한다(`offset_flag == 1`이면 6쌍 `(strict, offset)` → 패딩 문자열 → 검증 방식 바이트 `0/1/2` → 선택적 4바이트 서명). **중요**: KLayout은 0길이 패딩을 `0x80 ... 0x00` 다중 바이트로 기록하므로 **일반 `u-int`의 10바이트 상한을 `END` 패딩에 적용하지 않는다** (체크섬 재계산은 생략).
   - **원시 인코딩 & 정확한 델타 명칭**:
     - `u-int`: 7-bit LEB128 (`u64`, 64비트/10바이트 초과 시 오류 — 단 `END` 패딩 예외).
     - `s-int`: **부호-크기(sign-magnitude)** (`sign = u & 1; mag = u >> 1; if sign == 1 { -(mag as i64) } else { mag as i64 }`, ZigZag 아님).
     - `real`: 타입 `0..=7` 전체 지원 (`+u`, `-u`, `+1/u`, `-1/u`, `+u1/u2`, `-u1/u2`, IEEE-754 `f32` LE, `f64` LE; 분모 0 거부).
     - **`1-delta`**: 부호 있는 단일 축 변위(교대 점 목록 0/1 및 `TRAPEZOID` 델타용).
     - **`2-delta`**: 하위 2비트 4방위(`0=E, 1=N, 2=W, 3=S`) + `mag = u >> 2`.
     - **`3-delta`**: 하위 3비트 8방위(`0=E, 1=N, 2=W, 3=S, 4=NE, 5=NW, 6=SW, 7=SE`) + `mag = u >> 3`.
     - **`g-delta`**: `u & 1 == 0` → 1정수 8방위(`dir = (u >> 1) & 7`, `mag = u >> 4`); `u & 1 == 1` → 2정수(`dx_sign = (u >> 1) & 1`, `dx_mag = u >> 2`, 이어서 `dy: s-int`).
     - **`point-list` (`0..=5`, 시작점 `(0, 0)` 상대 좌표)**:
       - `0` / `1`: H-우선 / V-우선 교대 `1-delta` (**`POLYGON`만 마지막 직교 꼭짓점을 보충해 닫고**, `PATH`는 보충하지 않음).
       - `2`: `2-delta` 목록.
       - `3`: `3-delta` 목록.
       - `4`: `g-delta` 목록(위치에 직접 누적).
       - `5`: 이중 델타 `g-delta` 목록(각 `g-delta`를 변위 벡터에 누적한 뒤 변위를 위치에 누적).
   - **레코드, 정확한 바이트 순서 & 모달 규칙**:
     - `0` `PAD`, `1` `START`, `2` `END`, `3/4` `CELLNAME`(표별 0부터 증가하는 암묵 번호 / 별도 명시 번호), `5/6` `TEXTSTRING`(암묵 / 명시), `7..=12` `PROPNAME`/`PROPSTRING`/`LAYERNAME`(페이로드 소비), `13/14` `CELL`(ref-num / name — **진입 시 `xy_mode = Absolute`, placement·text·geometry 원점 `(0,0)`, 미정의 모달 전부 재설정**), `15/16` `XYABSOLUTE`/`XYRELATIVE`.
     - `17` `PLACEMENT` (`CNXYRAAF`): `[cell] [x] [y] [rep]`; 각도 `((info>>1)&3)*90°`, X축 반사(`y → -y`) `info & 1 != 0`.
     - `18` `PLACEMENT` (`CNXYRMAF`): `[cell] [mag: real] [angle: real] [x] [y] [rep]` (**`mag`/`angle`이 `x`/`y`보다 선행**); 변환 순서는 `Affine2d::from_gds`와 동일.
     - `19` `TEXT` (`0CNXYRTL`): `[text] [textlayer] [texttype] [x] [y] [rep]`.
     - `20` `RECTANGLE` (`SWHXYRDL`): `[layer] [datatype] [w] [h (H && !S)] [x] [y] [rep]`. **`S=1` 정사각형은 `h = w`로 설정하며 `height` 모달도 `w`로 갱신한다** (예: 높이 7 직사각형 → 폭 3 정사각형 → 높이 생략 직사각형의 최종 높이는 `3`).
     - `21` `POLYGON` (`00PXYRDL`): `[layer] [datatype] [point-list] [x] [y] [rep]` (4꼭짓점 축정렬 시 `PhysGeom::Rect` 축약; `polygon_point_list` 모달은 `PATH`와 독립).
     - `22` `PATH` (`EWPXYRDL`): `[layer] [datatype] [half-width] [ext-scheme (+start/end s-int)] [point-list] [x] [y] [rep]` → `gds::ribbon_polygon` 호출(`path_point_list` 모달은 `POLYGON`과 독립). `E=1`일 때 `ext-scheme` 상위 2비트는 시작, 하위 2비트는 끝 연장: `0`=모달 재사용, `1`=연장 없음(`0`), `2`=반폭(`+hw`), `3`=명시적 `s-int`(모달 갱신).
     - `23/24/25` `TRAPEZOID` (`OWHXYRDL`): `[layer] [datatype] [w] [h] [delta_a (23/24)] [delta_b (23/25)] [x] [y] [rep]` (`O=0` 수평 평행변, `O=1` 수직 평행변, 중복 꼭짓점 제거).
     - `26` `CTRAPEZOID` (`TWHXYRDL`): `[layer] [datatype] [type 0..=25] [w] [h] [x] [y] [rep]` — 26종 전체 지원(`0..=15` 45° 사다리꼴, `16..=19` `h=w` 삼각형, `20..=21` `w=2h` 삼각형, `22..=23` `h=2w` 삼각형, `24` 직사각형, `25` 정사각형). **생략 치수를 계산해 폭·높이 모달에 되돌린다.**
     - `27` `CIRCLE`: 임의 바운딩 박스 대체 금지(지원 범위 제외 — 레코드 종류와 바이트 오프셋을 포함한 명시적 오류 반환).
     - `28/29` `PROPERTY`: 값 종류 바이트별 페이로드를 정확히 소비. `30/31` `XNAME`·`32` `XELEMENT`: 페이로드 소비. `33` `XGEOMETRY`: 페이로드 소비 시 **`layer`/`datatype`/`x`/`y`/`repetition` 모달을 갱신**해 후속 도형 정합 유지.
     - `34` `C-BLOCK`: `comp_type` (`0` = RFC 1951 raw DEFLATE, 그 외 거부), `uncomp_len`, `comp_len`, `comp_bytes`.
       - `DeflateDecoder`가 다음 레코드까지 미리 읽지 않도록 **`reader.by_ref().take(comp_len)`**으로 입력을 엄격 한정.
       - **실제 소비 압축 바이트 == `comp_len`** AND **실제 해제 바이트 == `uncomp_len`** 양쪽을 모두 검증.
       - 블록 EOF 시 바깥 스트림으로 복귀하며 **동일한 `CELL`, 모달 변수, 이름 테이블을 그대로 이어 쓴다**(중첩 `C-BLOCK` 및 블록 내부 `END`는 거부).
   - **전방 이름 해소**: 스트리밍 중 셀/배치/텍스트 식별자를 `NameRef::Inline(SmolStr) | NameRef::RefNum(u64)`로 보관하고 `END` 도달 후 `CELLNAME`/`TEXTSTRING` 표로 1회 일괄 해소해 `RawCell`/`RawRef`의 `SmolStr`과 라벨을 채운다.
   - **Repetition (`0..=11`)**:
     - `R=0`: 단일 배치/도형. `R=1`이고 `rep_type == 0`: 직전 반복 모달 재사용.
     - 차원 수: 타입 `1`/`8`은 각 축 `n + 2`, 타입 `2`/`3`/`9`는 한 축 `n + 2`와 다른 축 `1`. **`u32` 변환 전에 `n + 2` 표현 가능성을 체크드 연산으로 확인**한다.
     - 정규 배치(`1`, `2`, `3`, `8`, `9`)의 `PLACEMENT`는 지연 **`ArrayGrid`**(`CellRef.array`)로 직접 매핑한다. 간격(`1..=3`)과 `g-delta`(`8`, `9`)는 **부모 좌표계의 한 칸 벡터**이므로 `dbu_um`만 곱한다(GDS `AREF`의 전체 길이 나눗셈이나 자식 회전 재적용 금지!).
     - 비정규 반복(`4..=7`, `10`, `11`)은 기준 원점을 포함해 `n + 1`개 델타를 누적 전개한다(`5`, `7`, `11`은 명시 `grid` 배수). 도형 반복(`RECTANGLE`..`TEXT`)은 기준 도형 1회를 포함해 오프셋별 전개한다.
   - **레이어 해소**: `(i16::try_from(layer), i16::try_from(datatype))`가 `Ok`이면 `stack.resolve_gds(l, d)`, `i16` 범위 초과 시 `stack.resolve_def(&format!("L{layer}/{datatype}"))`.
   - **검증 & 픽스처 생성 (`tests/phys_oasis.rs`)**:
     - 자체 테스트 인코더와 오류를 공유하지 않도록 **독립 raw 바이트 벡터**로 `s-int`, `1/2/3/g-delta`, `point-list 0..=5`, `S=1` 높이 모달 갱신, `CTRAPEZOID` 생략 치수 모달, `XGEOMETRY` 모달, `C-BLOCK` 경계 전후 모달 재사용 + 뒤따르는 평문 도형, KLayout 스타일 다중 바이트 `0x80..0x00` END 패딩을 검증한다.
     - 테스트 내부 경량 인코더와 `#[ignore] fn regenerate_alu_top_oasis_fixture()`로 `fixtures/synopsys/alu_top.oas`(`alu_top`, `mini_pdk.map` `met1 68:20` 등 레이어, 다이 경계 도형, 대표 배선, `ArrayGrid` 배치, 변환 배치, `C-BLOCK` 압축)를 결정론적으로 생성한다.

3. **Track S4-B ASCII DRC 파서 (`src/phys/drc.rs`) 계약**:
   - **지원 2대 포맷 (정확한 명칭 사용 — ICV 전체 / `.db` 호환 표기 금지)**:
     1. **Calibre RVE 호환 ASCII 부분집합** (`.rve`, `.rpt`, `.drc`):
        - 헤더: `<cell_name> <precision>` (`precision > 0.0 && precision.is_finite()`, 좌표 `/ precision` → μm). 헤더 직후 EOF는 유효한 0건 `DrcReport`.
        - 규칙 블록: `<rule_name>` → `<count> <orig_count> <comment_lines> [<timestamp...>]` → 정확히 `<comment_lines>` 물리 행의 설명(**설명 안의 빈 줄과 `#`/`//` 줄도 행 수에 포함**) → `<count>`개 항목(`count == 0` 규칙은 정상 허용):
          - 선택적 `CN <child> <c> <m11> <m12> <m21> <m22> <dx> <dy>` 셀 변환 행 해석: 자식 좌표를 top 기준 μm 좌표로 변환(`x' = (m11*x + m12*y + dx) / precision`, `y' = (m21*x + m22*y + dy) / precision`, 예: precision `1000`에서 `CN child c 1 0 0 1 1000 0`의 자식 `(0,0)` → top `(1.0, 0.0)` μm). 단순 `PV` 속성 줄은 안전하게 건너뜀.
          - `p <idx> <n_verts>` + `n_verts`개 `(x, y)` (4꼭짓점 축정렬 사각형은 `DrcGeom::Box`, 나머지는 `DrcGeom::Polygon`).
          - `e <idx> <n_edges>` + `n_edges`개 `(x1, y1, x2, y2)` → **`n_edges`개 선분을 담은 1건의 `DrcViolation`**(`DrcGeom::Edges`, 예: `e 1 2` = 2선분 위반 1건).
     2. **학습용 rule-box 텍스트**:
        - `#`/`//` 주석·빈 줄 무시, 선택적 `UNITS <n>` / `PRECISION <n>` (기본 `1.0`, μm 직접 표기).
        - 프로젝트 문법 `RULE <name> [: <desc>]`, `BOX <x0> <y0> <x1> <y1> [<rule>]`, `EDGE <x1> <y1> <x2> <y2> [<rule>]`, `POLYGON <x0> <y0> ...` 및 KLayout 값 직렬화 스타일 `box: (x0,y0;x1,y1)` / `edge: (x1,y1;x2,y2)` / `<rule>: (x0,y0;x1,y1)` 지원.
   - **비재시도 포맷 자동 판별**:
     - 완전 빈 입력(공백만 포함) → 유효한 0건(clean) `DrcReport`.
     - 첫 비어있지 않은 비주석 줄이 `UNITS`/`PRECISION`/`RULE`/`BOX`/`EDGE`/`POLYGON` 또는 `:` 값 문법이면 **학습용 rule-box 파서**로 먼저 분기.
     - 그 외 첫 비어있지 않은 줄이 `<cell> <pos_finite_num>`이면 **Calibre RVE 파서**로 분기(셀 헤더 + EOF, `count == 0` 규칙 모두 clean 통과).
     - 파서가 확정된 뒤 손상·절단된 `p`/`e`·숫자 오류·비양수 단위가 나오면 **절대 다른 파서로 재시도하지 않고** `<path>:<line>: <사유>` 1회 오류로 종료한다.
   - **학습용 픽스처 (`fixtures/synopsys/alu_drc.rve`)**:
     - `fixtures/synopsys/alu_icc2.def` 및 `alu_top.oas`의 `alu_top` 실제 다이·배선 좌표 안에 위치하는 Calibre RVE 호환 ASCII 리포트 **4규칙 4건**:
       1. `M1.S.1` — `e 1 2` (2선분 spacing 위반 **1건**)
       2. `M2.W.1` — `p` (width 위반 **1건**)
       3. `VIA1.E.1` — `p` (enclosure 위반 **1건**)
       4. `POLY.D.1` — `e` (density/spacing 위반 **1건**)
     - 동일 규칙에 `p`와 `e`가 섞인 경우는 `tests/phys_drc.rs` 인라인 테스트로 별도 검증한다. `CN` 셀 좌표 변환, 빈/0건 리포트, 작은 위반의 축소 화면 표시, 화면 밖 위반의 SVG 실제 좌표·선분 수(`layer-drc` 태그만 검사 금지!), OFF 시 제거도 `tests/phys_drc.rs`에서 검증한다.

4. **Track S4-C Synopsys Tcl Flow 러너 (`src/phys/flow.rs`) 계약**:
   - `FlowTool` 확장 (**`Copy` 및 `exe(self) -> &'static str` 불변** → `flow_session.rs`/`view.rs`/`inspector.rs` 무변경):
     - `LibreLane` (`"librelane"`), `OpenRoad` (`"openroad"`), `FcShell` (`"fc_shell"`), `Icc2Shell` (`"icc2_shell"`), `DcShell` (`"dc_shell"`).
     - `auto` 추론 규칙 유지: `.tcl` → `OpenRoad`, 나머지 → `LibreLane`.
     - `pub fn is_tcl(self) -> bool` (`OpenRoad | FcShell | Icc2Shell | DcShell`) — 입력 확장자 검증(`.tcl` 외 `"cannot run"` 거부, `tests/flow_runner.rs:435` 보존) 및 Tcl 감시/스캐너 분기에만 사용.
   - **도구별 실행 인자 및 진단 분리**:
     - `OpenRoad`: 기존 `["-exit", script]` 및 `extra_args` 거부 문구(`"go to LibreLane only"`, `tests/flow_runner.rs:893`) **완전 보존**.
     - `FcShell | Icc2Shell | DcShell`: `[extra_args..., "-f", script]` + 환경변수 `SILILAND_RUN_DIR=<plain run_dir>`.
     - **`check_extra_args`(폴더 옵션 검사)와 `docker` 감지는 `FlowTool::LibreLane`에만 적용**한다(Synopsys 추가 인자에 LibreLane 진단이 오발동하는 것을 원천 차단).
     - `dc_shell`도 Flow가 인식할 수 있는 레이아웃(`.def`/`.gds`/`.oas`)을 발행해야 성공하며 `.vg`만 쓰면 기존대로 단계 출력 없음으로 처리된다.
   - **OASIS 단계 감시·수집·로드·재로드**:
     - `Watch::new` (모든 `tool.is_tcl()`), `tcl_outputs(dir)` (기존 `openroad_outputs` 개명 및 확장), `load_stage`(최초 로드 + 퇴거 후 재로드, 기본/사용자 `PdkStack` 분기), 빈 결과 오류 문구 모두 `.oas`/`.oasis`(대소문자 무관)를 지원한다.
     - 4개 DEF 이름(`floorplan.def`, `place.def`, `cts.def`, `route.def`)은 고정하고, `gds|gds2|gdsii|oas|oasis` 중 최신 일반 파일 1개를 `FlowStage::Gds`에 담는다(**`FlowStage::Gds.label()`은 `"GDS"` 유지**, `tests/flow_runner.rs:784,1314` 보존).
     - **미검증 `StepState.oas` 필드는 추가하지 않는다** — LibreLane 상태 형식은 `gds` 키를 사용하며, 해당 경로가 `.oas`/`.oasis` 확장자이면 `load_stage`의 확장자 분기로 자연히 로드한다.
   - **픽스처 & 테스트 배치**:
     - `fixtures/synopsys/fc_flow.tcl`: `$::env(SILILAND_RUN_DIR)`와 원자적 `.tmp`→rename을 사용해 `floorplan.def`, `place.def`, `cts.def`, `route.def`, `alu_top.oas`를 발행하는 학습용 Fusion Compiler / ICC2 Tcl 스크립트.
     - 비공개 `tcl_outputs` 단위 테스트(`.oas`/`.OASIS` 감지 + 기존 `openroad_outputs` 호출 2곳 개명)는 **`src/phys/flow.rs` 내부 `#[cfg(test)]`**에 두고, **`tests/flow_synopsys.rs`**는 공개 `FlowRun` + 크로스플랫폼 `rustc` mock(`fc_shell`/`icc2_shell`/`dc_shell`)으로 `-f <script>`, `extra_args`(LibreLane 진단 미발생 포함), `$SILILAND_RUN_DIR` 원자적 스트리밍, 누락 도구 안내, 비-`.tcl` 거부를 검증한다.

5. **Track S4-D TUI DRC 오버레이 (`src/tui/{app,input,inspector,view,modals}.rs`) 계약**:
   - `LayoutState` 추가 필드 (`#[derive(Default)]` 유지):
     - `pub drc: Option<DrcReport>`
     - `pub drc_visible: bool`
     - `pub drc_cursor: Option<usize>`
   - **상태 변경·캐시 무효화 단일화 (`src/tui/app.rs`, S2/S3 `overlay_gen` 계승)**:
     - `pub fn set_drc(&mut self, report: DrcReport)`: `drc_visible = true`, `drc_cursor = (!report.violations.is_empty()).then_some(0)`, `drc = Some(report)`, **`self.bump_overlay()`**, `self.requery()`(보고서 교체 시 같은 0번 커서라도 `overlay_gen` 증가로 뷰포트·Inspector 모두 즉시 갱신).
     - `pub(crate) fn toggle_drc(&mut self)`: `layout_shown()`이고 `drc`가 있을 때 `drc_visible` 반전, `self.bump_overlay()`, `self.requery()`, 상태바 `"DRC overlay: ON (N violations)"` / `"DRC overlay: OFF"`.
     - `pub(crate) fn step_drc(&mut self, delta: isize)`: `layout_shown()`이고 `drc`가 있을 때:
       - `0`건이면 상태바 `"DRC: 0 violations"` 후 반환(0 나눗셈 방지).
       - 순환 이동(`selected=Some(0)`에서 `)` → `2/4`, `(` → `4/4`), `drc_visible = true`.
       - **`ViewMode::Split`이면 `self.set_focus(Focus::RightCanvas)`** 호출 후 오른쪽 팬, `Layout`이면 기본 팬에서 `record(false)` + **`place((violation.world_bbox().center(), camera.zoom))`**로 **현재 배율을 유지**하며 센터링(이후 `z`가 오른쪽 팬 중심·줌을 복원하고 `e`가 물리 SVG를 저장!).
       - `self.bump_overlay()`, `self.requery()`, 상태바 `"DRC 1/4: M1.S.1 — <설명 첫 줄>"`.
     - `App::requery()` & `App::export()`: 물리 씬에 RC → Clock → Timing 오버레이 적용 후 `self.layout.drc_visible`이고 `Some(drc)`가 있으면 `drc.append_to_scene(&mut scene, Some(area), self.layout.drc_cursor)` (`export`는 `None`으로 전체 포함). `requery`에서 `query_viewport` 뒤 `put_scene` 전에 붙여 `SHAPE_LOD_CELLS`에서 자연 제외.
     - **`QueryKey`와 `InspectorKey`의 S2/S3 선행 필드(`overlay_gen` 포함)를 모두 보존**한다(덮어쓰기 금지!).
   - **입력 위임 (`src/tui/input.rs`)**:
     - `V` → `self.toggle_drc()`, `(` → `self.step_drc(-1)`, `)` → `self.step_drc(1)` (`input.rs`는 비공개 `last_query`/`place`에 직접 접근하지 않고 `app.rs` 메서드에만 위임).
   - **Inspector (`src/tui/inspector.rs`)**:
     - `item_lines`는 물리 셀·넷·단독 칩에서 조기 반환하므로, **`inspector_lines`에서 `item_lines` 결과 뒤에 `drc_lines(...)`를 합류**시켜 어떤 대상을 선택해도 DRC 요약(총 위반/규칙 수)과 활성 위반(`#idx/N`, 규칙명, 설명, `Box`/`Polygon`/`Edges`, 칩 좌표 `(x0, y0)..(x1, y1) μm` 및 크기)이 항상 표시되게 한다.
   - **상단 배지 & 도움말 (`src/tui/view.rs`, `src/tui/modals.rs`)**:
     - `view.rs`: 상단바에 DRC 배지(` ─ DRC: 1/4` / ` ─ DRC: 4 (off)` / ` ─ DRC: 0 clean`) 추가.
     - `modals.rs`: `HELP` 배열에 `("V", "Layout: toggle DRC violation overlay")`와 `("( / )", "Layout: prev / next DRC violation")` 2행 추가(기존 스크롤 단언 유지).
   - **헤드리스 검증 (`tests/tui_drc.rs`)**:
     - Split 첫 렌더 뒤 **왼쪽 포커스**에서 `)` → 오른쪽 포커스 전환 + 오른쪽만 이동 + 줌 유지 → `z`로 오른쪽 중심·줌 복원 → `e`로 물리 SVG 출력(실제 마커 좌표·선분 수 확인).
     - 같은 뷰에서 `V`/`)` + `}`(STA) + `w`(SPEF RC)를 연속 입력해 세 오버레이가 서로 지워지지 않고 공존하는지 확인.
     - 0건 리포트, `V` OFF 시 마커 제거, Inspector의 규칙 설명·μm 좌표 표시 검증.

6. **Wave S4.2 CLI 통합 & All-in-One ASIC Learning Lab (`src/main.rs`, `src/tui/mod.rs`, `tests/cli_validation.rs`, `tests/asic_learning_lab.rs`, `README.md`)**:
   - **통합 `ViewerOptions` 배선 (`src/tui/mod.rs`)**:
     - `ViewerOptions`에 `pub drc: Option<DrcReport>` 1필드 추가(`#[derive(Default)]` 유지).
     - `run_layout_with_options`가 단일 경로에서 `show_pg` → `sta` → `spef` → `drc`(`if let Some(drc) = opts.drc { app.set_drc(drc); }`)를 순차 적용한 뒤 `run_app`으로 넘긴다.
   - **확장자 자동 감지 & 원본 OASIS 보호 (`src/main.rs`)**:
     - `is_layout` / `layout_file`: `["gds", "gds2", "gdsii", "oas", "oasis", "def"]` (대소문자 무관).
     - `load_layout`: `def` → `load_def*`, `oas|oasis` → `load_oasis*`, 그 외 → `load_gds*` (top, 사용자 스택 유무, 화면용 indexed / 내보내기용 unindexed 4조합 전달).
     - **원본 OASIS 보호**: `Command::Export`에서 `-o *.oas` / `-o *.oasis`(대소문자 무관)를 **`File::create` 이전에 거부**하고 SVG 출력 경로를 안내한다(`sililand export chip.oas -o chip.oas`가 원본을 덮어쓰는 사고 차단).
     - **기존 `tests/cli_validation.rs` 오류 문구 100% 보존**:
       - `not_verilog`·`export` 거부: `"GDSII/DEF/OASIS"` (`tests/cli_validation.rs:160`의 `"GDSII/DEF"` 단언 보존).
       - `open_layout` 거부: `"GDSII (.gds, .gds2, .gdsii), OASIS (.oas, .oasis) or DEF (.def)"` (`tests/cli_validation.rs:221`의 `01_counter.v is not a layout`, **`:222`의 `".gdsii"`**, `:223`의 `RecordLen` 부재, `:195-197`의 RTL 거부 접두사 전부 보존).
   - **`--drc <FILE>` 플래그**:
     - `LayoutArgs`와 `Command::Export`에만 `#[arg(long, value_name = "FILE")] drc: Option<PathBuf>` 추가(`PdkArgs`에 넣지 않아 `flow`에 미지원 `--drc` 미노출).
     - `Command::Export`: RTL/Yosys JSON 입력에 `--drc` 지정 또는 손상된 `--drc` 파일 입력 시 **`File::create` 이전에 거부**(기존 출력 파일 보존). 물리 입력에 유효한 `--drc` 지정 시 RC → Clock → Timing → DRC 순으로 오버레이를 적용하고 `drc.append_to_scene(&mut scene, None, None)`으로 실제 마커 좌표 포함 SVG 출력.
   - **`ToolArg` 확장**: `FcShell` (`fc_shell`, 별칭 `fc-shell`, `synopsys`), `Icc2Shell` (`icc2_shell`, 별칭 `icc2-shell`), `DcShell` (`dc_shell`, 별칭 `dc-shell`).
   - **All-in-One Learning Lab E2E (`tests/asic_learning_lab.rs`)**:
     - 소유된 **12종 `fixtures/synopsys/` 파일 + 공용 `fixtures/layout/alu_sky130.lef`**만 사용(`alu_icc2.lef` 참조 제거):
       - **DEF + RTL/STA/SPEF/DRC 정합**: `alu_syn.vg` ↔ `alu_icc2.def` (`--lef fixtures/layout/alu_sky130.lef`, `--layer-map fixtures/synopsys/mini_pdk.tf`)에서 인스턴스 및 `alu_result[0]` 크로스프로브와 `alu.sdc` / `alu_timing.rpt` / `alu.sdf` / `alu.spef` 수치 확인.
       - **OASIS + `.map` + DRC 정합**: `alu_top.oas` (`--layer-map fixtures/synopsys/mini_pdk.map`)는 GDS 공용 조립기 특성(`inst_name = "{macro}_{id}"`, `nets = []`)에 맞춰 `alu_syn.vg`와의 합성 인스턴스/넷 이름 일치를 요구하지 않고, `alu_top` 셀명·명시 다이 경계 기하(도형 합집합 `PhysicalLayout.bounds`와 구분)·대표 `met1 68:20` 배선·배열/변환 좌표·`alu_drc.rve` 4건의 다이 내부 위치를 검증한다.
       - **CLI + 헤드리스 `TestBackend` 이중 검증**: 전 플래그 통합 CLI 실행(`--surface kitty`로 뷰어 직전 도달 확인)에 더해, 별도 `TestBackend`에서 동일 입력의 매칭·4종 오버레이(`show_pg`+STA+SPEF+DRC) 공존·`V`/`)`/`z` 동작을 검증한다.
       - **SVG & Flow E2E**: `alu_top.oas` + `--drc fixtures/synopsys/alu_drc.rve` + `--layer-map fixtures/synopsys/mini_pdk.map` SVG 내보내기(비어있지 않은 DRC 마커·좌표·선분 수 확인) 및 mock `fc_shell`의 `fc_flow.tcl` → `.def` + `alu_top.oas` 스트리밍 검증.
   - **`README.md` 학습 랩 가이드**:
     - **ASIC Learning Lab (`fixtures/synopsys/`)** 섹션 신설: (1) DEF + `.tf` + `--lef fixtures/layout/alu_sky130.lef` + `--rtl`/`--lib`/`--sdc`/`--timing`/`--sdf`/`--spef`/`--drc` 풀스택 명령, (2) OASIS(`alu_top.oas`) + `.map` + `--drc alu_drc.rve` 테이프아웃/SVG 명령, (3) 키바인딩(`V`, `( / )` — `modals.rs::HELP`와 일치), (4) Flow 최종 `GDS` 슬롯의 실제 파일 확장자(Inspector 확인), (5) 상용 Synopsys 셸 사전 설치 조건 및 `fc_flow.tcl` 학습용 역할 명시.

---

### 2.2 파일 소유권 표 (Wave S4.1 파일 중복 = ∅)

| 단계 / 트랙 | 브랜치 | 독점 소유 파일 | 읽기 전용 참조 |
|---|---|---|---|
| **S4.0** (선행 고정) | `main` | `Cargo.toml`, `Cargo.lock`, `src/scene.rs`, `src/phys/gds.rs`, `src/phys/mod.rs`, `src/phys/drc.rs` *(타입+overflow-safe Z `append_to_scene`+스텁)*, `src/phys/oasis.rs` *(스텁)* | 전체 코드베이스 |
| **Track S4-A** (OASIS) | `feat/s4-oasis` | `src/phys/oasis.rs`, `tests/phys_oasis.rs`, `fixtures/synopsys/alu_top.oas` | `src/phys/{mod,gds,pdk}.rs`, `fixtures/synopsys/mini_pdk.map`, `alu_icc2.def` |
| **Track S4-B** (DRC) | `feat/s4-drc` | `src/phys/drc.rs`, `tests/phys_drc.rs`, `fixtures/synopsys/alu_drc.rve` | `src/scene.rs`, `src/phys/mod.rs`, `fixtures/synopsys/alu_icc2.def` |
| **Track S4-C** (Flow) | `feat/s4-flow` | `src/phys/flow.rs`, `tests/flow_synopsys.rs`, `fixtures/synopsys/fc_flow.tcl` | `src/phys/mod.rs`, `tests/flow_runner.rs` |
| **Track S4-D** (TUI) | `feat/s4-tui-drc` | `src/tui/app.rs`, `src/tui/input.rs`, `src/tui/inspector.rs`, `src/tui/view.rs`, `src/tui/modals.rs`, `tests/tui_drc.rs` | `src/phys/drc.rs`, `src/scene.rs`, `src/tui/mod.rs` |
| **Wave S4.2** (통합) | `main` | `src/main.rs`, `src/tui/mod.rs`, `tests/cli_validation.rs`, `tests/asic_learning_lab.rs`, `README.md` | 전 트랙 병합 결과, `fixtures/layout/alu_sky130.lef`, `fixtures/synopsys/*` (12종) |

> **워커 위생 규칙 (전 단계 필수)**: 모든 Orchestrator와 트랙 워커는 작업 디렉터리·임시 경로·worktree 어디서도 **`rm -rf`를 절대 실행하지 않는다 (NEVER run `rm -rf`)**. 임시 테스트 디렉터리는 `tempfile::TempDir` 등 RAII로 자동 정리하고, 브랜치·worktree 정리는 지정된 `git` 명령만 사용한다.

---

### 2.3 3단계 실행 흐름

```text
[S4.0 인터페이스·의존성 고정 (main, Orchestrator)]
  - Cargo.toml/Cargo.lock: flate2 = { version = "1", default-features = false, features = ["rust_backend"] }
  - src/scene.rs: LayerId::DRC_MARKERS = LayerId(8), is_overlay() => matches!(self.0, 5 | 6 | 7 | 8)
  - src/phys/gds.rs: pub(crate) RawCell/RawRef (+전 필드) / build_physical_layout(..., format) / ribbon_polygon(...)
  - src/phys/drc.rs: DrcReport/DrcRule/DrcViolation/DrcGeom + overflow-safe Z append_to_scene + parse_drc/load_drc 스텁
  - src/phys/oasis.rs: load_oasis* 4개 시그니처 스텁 + src/phys/mod.rs 배선
  - 게이트(fmt / clippy --locked / test --locked / bench --no-run) 통과 후 Wave S4.1 분기
        │
        ├──▶ [Wave S4.1 / Track S4-A] feat/s4-oasis   (src/phys/oasis.rs, tests/phys_oasis.rs, alu_top.oas)
        ├──▶ [Wave S4.1 / Track S4-B] feat/s4-drc     (src/phys/drc.rs, tests/phys_drc.rs, alu_drc.rve)
        ├──▶ [Wave S4.1 / Track S4-C] feat/s4-flow    (src/phys/flow.rs, tests/flow_synopsys.rs, fc_flow.tcl)
        └──▶ [Wave S4.1 / Track S4-D] feat/s4-tui-drc (src/tui/{app,input,inspector,view,modals}.rs, tests/tui_drc.rs)
        │
        ▼ (4개 브랜치 main 순차 병합 + cargo test --locked 통과)
[Wave S4.2 CLI · 학습 랩 통합 & 문서화 (main, Orchestrator)]
  - src/tui/mod.rs: ViewerOptions.drc 추가 + run_layout_with_options 단일 경로(show_pg→sta→spef→drc)
  - src/main.rs: .oas/.oasis 자동 감지, --drc (layout/export), -o *.oas/*.oasis 차단, --tool fc_shell|icc2_shell|dc_shell
  - tests/cli_validation.rs 확장 + tests/asic_learning_lab.rs (12종 + alu_sky130.lef E2E, TestBackend 공존, fc_shell .oas 스트리밍)
  - README.md: OASIS/DRC/Synopsys Tcl 반영 + 인터랙티브 ASIC Learning Lab 가이드
  - 최종 게이트: fmt + clippy(--locked -D warnings) + test(--locked) + bench(--no-run) + release OASIS→SVG 검증
```

---

## 3. 가드·과설계 감사 반영 (Added Guards & Left Out)

### Added Guards

| Guard | 일상적 사용에서 도달하는 조건 | 사용자가 보는 결과 |
|---|---|---|
| OASIS 매직·`unit`·LEB128·`C-BLOCK` 입출력 길이 검증 (`oasis.rs`) | 비-OASIS 파일, 잘못된 단위/압축 블록(과소·초과 바이트), 절단된 256B `END`, 미정의 참조·순환 참조·미지원 `CIRCLE` 입력 | `failed to read OASIS file <path>: <오프셋/구체 사유>` 1줄 오류(`END` KLayout `0x80..0x00` 패딩은 정상 허용) |
| DRC ASCII 비재시도 입구 검증 (`drc.rs`) | 0 이하·비유한 precision, 좌표 누락/비숫자, 절단된 `p`/`e` 항목 입력 | `<path>:<line>: <구체 사유>` 1줄 오류(다른 포맷으로 재해석 금지; 빈 입력·헤더-EOF·0건 규칙은 clean 통과) |
| `-o *.oas/*.oasis` 및 RTL/손상 `--drc` 사전 거부 (`main.rs`) | `sililand export chip.oas -o chip.oas` 또는 RTL/Yosys JSON/손상 `--drc`로 `export` 실행 | `File::create` 이전에 오류 출력, 원본 OASIS 및 기존 출력 파일 100% 보존 |
| Synopsys Tcl 입력 조합·누락 도구 거부 및 LibreLane 진단 격리 (`flow.rs`) | `--tool fc_shell`에 `.v`/`.json` 전달, `PATH`에 도구 부재, 또는 Synopsys 전용 `extra_args` 전달 | TUI 진입 전 `fc_shell cannot run ...` / `` `fc_shell` was not found on PATH `` 출력; LibreLane `check_extra_args`/`docker` 진단은 LibreLane에만 적용 |
| 빈 DRC / 미로드 상태 TUI 키 방어 (`tui/app.rs`, `tui/input.rs`) | `--drc` 없이 또는 0건 위반 리포트에서 `V`/`(`/`)` 입력 | 패닉·0 나눗셈 없이 무동작 또는 상태바 `DRC: 0 violations` 안내 |

### Left Out, and the Result

- **제품용 OASIS 라이터(`write_oasis`) 및 `sililand export -o *.oas`**: `sililand`는 OASIS 읽기·시각화·SVG 내보내기만 제공하며 `-o *.oas/*.oasis`는 원본 보호를 위해 거부한다. 테스트·픽스처 생성은 `tests/phys_oasis.rs` 내부 인코더로 자족한다.
- **OASIS `CIRCLE` 임의 박스 대체, strict 오프셋 검증기·seek 인덱스, 벤더 `PROPERTY` 의미 해석, `END` 체크섬 재계산**: `CIRCLE`은 거짓 박스로 왜곡하지 않고 명시적으로 거부하며, 속성과 `XGEOMETRY`는 모달만 유지한 채 도형·계층을 정확히 표시한다.
- **KLayout XML `.lyrdb` 및 ICV PYDB 바이너리 파서**: 추가 XML/바이너리 의존성 없이 **Calibre RVE 호환 ASCII 부분집합**과 **학습용 rule-box 텍스트**만 읽는다.
- **임의 실행파일 경로 `--tool <custom_exe>`, 미검증 `StepState.oas` 필드, 신규 Flow 단계, 자동 줌 플래그**: `FlowTool: Copy`와 `GDS` 슬롯을 유지하고(실제 확장자는 Inspector 확인), 점프 시 현재 배율을 보존한다.
- **DRC 규칙별 필터·숨김 모달 및 웨이브(waiver) 편집**: 오버레이 일괄 토글(`V`), 위반 순차 점프(`(`/`)`), Inspector 상세 표시만 제공한다.

---

## 4. 트랙별 워커 Brief

### Brief S4.0 — Orchestrator (`main`, Wave S4.1 분기 전 선행 1커밋)
```text
Goal: Add `flate2 = { version = "1", default-features = false, features = ["rust_backend"] }`, reserve `LayerId::DRC_MARKERS = LayerId(8)` and extend `LayerId::is_overlay` to `5..=8`, expose `pub(crate)` hierarchy/ribbon helpers and ALL `RawCell`/`RawRef` fields in `src/phys/gds.rs`, and freeze the `phys::oasis` / `phys::drc` public contract and overflow-safe `DrcReport::append_to_scene` so all 4 Wave S4.1 tracks build in parallel without file overlap.
Size: core about 80 lines; stop and report if new/rewritten product code reaches 240 lines
Don't: enable C `zlib` features on `flate2`; change any public signature or behavior in `src/phys/gds.rs`; leave `RawCell`/`RawRef` fields private; touch `src/tui/*` or `src/main.rs`; NEVER run `rm -rf`
Done when:
  - `Cargo.toml` adds `flate2 = { version = "1", default-features = false, features = ["rust_backend"] }`, `Cargo.lock` is updated, and `sililand` keeps `unsafe_code = "forbid"`.
  - `src/scene.rs` defines `pub const DRC_MARKERS: LayerId = LayerId(8);` and extends `LayerId::is_overlay` to `matches!(self.0, 5 | 6 | 7 | 8)`.
  - `src/phys/gds.rs` exposes `pub(crate)` `RawCell` (all fields `name`, `shapes`, `refs`, `elems`), `RawRef` (all fields `name`, `origin`, `strans`, `array`), `build_physical_layout(..., format: &str)` (passing `format` into both `select_top` and `post_order` error strings, calling `build_index` once only on `index == true` after `PhysCellDef::assemble`), and `ribbon_polygon(pts, hw_um, begin_ext_um, end_ext_um)` (with duplicate-point dedup and `< 2` points handling), with zero behavior change to GDSII loading.
  - `src/phys/drc.rs` defines `DrcGeom`, `DrcViolation`, `DrcRule`, `DrcReport` (`world_bbox`, `append_to_scene` on `LayerId::DRC_MARKERS` using `z_order = 1000.max(max_base_z.saturating_add(40))` where `max_base_z` excludes overlay layers via `!l.id.is_overlay()`, `design_ref: None`, unchanged `scene.bounds`, single chip Y-flip, independent `Polyline` per edge, color + `#<i+1> <rule>` selection highlight) plus `parse_drc`/`load_drc` stubs; `src/phys/oasis.rs` defines the 4 `load_oasis*` stubs; `src/phys/mod.rs` re-exports both modules cleanly.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, and `cargo bench --no-run` pass.
Objections: one section in the report, with file:line evidence
```

### Brief S4-A — Track S4-A (`feat/s4-oasis`, 순수 Rust SEMI P39 OASIS 스트리밍 리더)
```text
Goal: Implement the pure-Rust streaming SEMI P39 OASIS reader in `src/phys/oasis.rs` producing the same indexed `PhysicalLayout` as `gds.rs`, plus comprehensive tests (including independent raw byte vectors) and the `fixtures/synopsys/alu_top.oas` fixture generator in `tests/phys_oasis.rs`.
Size: core about 560 lines; stop and report if new/rewritten product code reaches 1,680 lines
Don't: use `unsafe` or C zlib; decode `s-int` as ZigZag (use sign-magnitude); misname 1/2/3-delta; forget `S=1` updating `height` modal or `CTRAPEZOID` writing omitted dims back to modals; apply 10-byte `u-int` cap to 256-byte `END` padding; apply GDS `AREF` count-division or child rotation to OASIS repetition vectors; fake-box `CIRCLE` (refuse record 27 cleanly); edit any file outside `src/phys/oasis.rs`, `tests/phys_oasis.rs`, and `fixtures/synopsys/alu_top.oas`; NEVER run `rm -rf`
Done when:
  - `load_oasis`, `load_oasis_unindexed`, `load_oasis_with_stack`, and `load_oasis_unindexed_with_stack` stream `%SEMI-OASIS\r\n`, `START` (`unit=1000` => `dbu_um = 1.0 / unit = 0.001`), full 256-byte `END` (including KLayout `0x80..0x00` zero-padding, validation scheme, optional 4-byte signature, truncation check), both `offset_flag` positions (`0` in START / `1` in END, 6 `(strict, offset)` pairs), forward & inline `CELLNAME`/`TEXTSTRING`, `u-int`/`s-int`/`real` (`0..=7`), `1-delta`/`2-delta`/`3-delta`/`g-delta`, `point-list` (`0..=5`, POLYGON closing orthogonal lists 0/1, independent PATH/POLYGON point-list modals), `repetition` (`0..=11`, `R=0` vs `R=1 type=0`, checked `n+2` before `u32`, per-step parent-coord `ArrayGrid` for 1/2/3/8/9, accumulated `n+1` deltas for 4..=7/10/11 with `grid` on 5/7/11).
  - Supports `CELL` (resetting absolute mode, origins, modals), `XYABSOLUTE`/`XYRELATIVE`, `PLACEMENT` (17 & 18 reading `mag`/`angle` before `x`/`y`), `TEXT`, `RECTANGLE` (`S=1` also updates `height` modal), `POLYGON`, `PATH` (ext bits `0` reuse / `1` flush / `2` half-width / `3` explicit `s-int`, via `gds::ribbon_polygon`), `TRAPEZOID` (`23..=25`), `CTRAPEZOID` (`26`, types `0..=25` writing omitted dims back to width/height modals), `PROPERTY` typed value consumption, `XGEOMETRY` modal updates, and `C-BLOCK` (`reader.by_ref().take(comp_len)` verifying BOTH consumed compressed == `comp_len` AND decoded == `uncomp_len`, returning to outer stream with same CELL/modals/tables, rejecting nested `C-BLOCK` / inner `END`).
  - Assembly reuses `gds::build_physical_layout(..., "OASIS")`, producing lazy `CellRef` + `ArrayGrid`, single `build_index` on indexed path, and `PdkStack` resolution (`L{layer}/{datatype}` fallback above `i16::MAX`).
  - `tests/phys_oasis.rs` verifies independent raw byte vectors (not only self-generated files) for all primitives/deltas/modals/CTRAPEZOID/XGEOMETRY/KLayout END padding/`C-BLOCK` cross-boundary modal reuse + trailing plaintext shapes, error cases, GDSII-vs-OASIS equivalence, and `#[ignore] fn regenerate_alu_top_oasis_fixture()` generating `fixtures/synopsys/alu_top.oas` (`alu_top`, die boundary, `met1 68:20` wires, `ArrayGrid` + transform placements, `C-BLOCK`).
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked` pass.
Objections: one section in the report, with file:line evidence
```

### Brief S4-B — Track S4-B (`feat/s4-drc`, ASCII DRC 위반 리포트 파서 & 픽스처)
```text
Goal: Implement `parse_drc` and `load_drc` in `src/phys/drc.rs` supporting the Calibre RVE-compatible ASCII subset (including `CN` cell transforms, `PV` skip, `p`/`e`, blank lines in descriptions) and learning rule-box text format, plus tests in `tests/phys_drc.rs` and `fixtures/synopsys/alu_drc.rve` (4 rules / 4 violations).
Size: core about 180 lines; stop and report if new/rewritten product code reaches 540 lines
Don't: change `DrcReport`/`DrcRule`/`DrcViolation`/`DrcGeom` fields or `append_to_scene` signature frozen in S4.0; silently retry malformed `p`/`e` in the other parser; claim full ICV / `.db` compatibility; add an XML parser dependency; edit any file outside `src/phys/drc.rs`, `tests/phys_drc.rs`, and `fixtures/synopsys/alu_drc.rve`; NEVER run `rm -rf`
Done when:
  - `parse_drc` detects empty input as clean `DrcReport`, routes `UNITS`/`PRECISION`/`RULE`/`BOX`/`EDGE`/`POLYGON` or `:` value-style lines to learning rule-box parser first, routes `<cell> <pos_finite_num>` to Calibre RVE-compatible ASCII parser (accepting cell-header + EOF and `count == 0` rules as clean `DrcReport`), and fails once with `<path>:<line>` on malformed/truncated input without silent fallback.
  - Calibre RVE parser supports `CN <child> <c> <m11> <m12> <m21> <m22> <dx> <dy>` transforming child coordinates into top-cell μm space, skips `PV` attributes, counts blank/comment lines inside `<comment_lines>`, parses `p` (4-vertex axis-aligned => `DrcGeom::Box`, else `Polygon`) and `e` (`e 1 2` => 1 violation with 2 edges).
  - `fixtures/synopsys/alu_drc.rve` contains 4 rules / 4 violations inside `fixtures/synopsys/alu_icc2.def`'s `alu_top` die bounds (`M1.S.1` as 1 violation with `e 1 2`, `M2.W.1` as `p`, `VIA1.E.1` as `p`, `POLY.D.1` as `e`).
  - `tests/phys_drc.rs` tests both formats, `CN` transform accuracy, mixed `p`+`e` under one rule (inline), empty/header-EOF/0-count clean reports, non-retry error diagnostics, `append_to_scene` viewport filtering / zoomed-out small violation visibility / independent edge polylines / non-empty SVG marker coordinates (not only `layer-drc` tag) / overflow-safe Z-order, and loading `fixtures/synopsys/alu_drc.rve`.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked` pass.
Objections: one section in the report, with file:line evidence
```

### Brief S4-C — Track S4-C (`feat/s4-flow`, Synopsys Tcl Flow 러너 & OASIS 단계 감시)
```text
Goal: Extend `src/phys/flow.rs` to run Synopsys Tcl shells (`FlowTool::{FcShell, Icc2Shell, DcShell}` via `[extra_args..., "-f", script]` and `$SILILAND_RUN_DIR`) and watch/scan/load `.oas`/`.oasis` stage outputs alongside `.def`/`.gds`, with unit tests in `src/phys/flow.rs`, public `FlowRun` mock tests in `tests/flow_synopsys.rs`, and `fixtures/synopsys/fc_flow.tcl`.
Size: core about 70 lines; stop and report if new/rewritten product code reaches 210 lines
Don't: break `FlowTool: Copy`, `FlowTool::exe(self) -> &'static str`, `auto` inference (`.tcl` => OpenROAD, else LibreLane), `FlowStage::Gds.label() == "GDS"`, or `OpenRoad`'s `extra_args` refusal (`"go to LibreLane only"`); run LibreLane `check_extra_args`/`docker` checks on Synopsys tools; add an unverified `StepState.oas` field; edit `src/main.rs`, `src/tui/*`, or `tests/flow_runner.rs`; NEVER run `rm -rf`
Done when:
  - `FlowTool` adds `FcShell` (`"fc_shell"`), `Icc2Shell` (`"icc2_shell"`), and `DcShell` (`"dc_shell"`) with `is_tcl()` covering `OpenRoad` and all three Synopsys shells; OpenROAD keeps `["-exit", script]` and rejects `extra_args`, Synopsys tools pass `[extra_args..., "-f", script]` with `SILILAND_RUN_DIR`, and `check_extra_args` + `docker` detection apply ONLY to `FlowTool::LibreLane`.
  - `Watch::new`, `tcl_outputs` (renamed from `openroad_outputs`, updating both existing unit test call sites in `src/phys/flow.rs`), `load_stage` (default & custom stack, initial & eviction reload), and empty-result messages handle `.oas`/`.oasis` (case-insensitive) alongside `.def`/`.gds`/`.gds2`/`.gdsii`, mapping latest GDS/OASIS file to `FlowStage::Gds`.
  - `fixtures/synopsys/fc_flow.tcl` uses `$::env(SILILAND_RUN_DIR)` and atomic `.tmp`->rename to emit layout outputs (`floorplan.def`..`route.def`, `alu_top.oas`).
  - Unit tests inside `src/phys/flow.rs` verify `tcl_outputs` on `.oas`/`.OASIS`; `tests/flow_synopsys.rs` uses public `FlowRun` + cross-platform `rustc` mocks (`fc_shell`/`icc2_shell`/`dc_shell`) to verify `-f <script>`, `extra_args` (without LibreLane diagnostics), `$SILILAND_RUN_DIR` atomic streaming, missing-tool error, and non-`.tcl` refusal.
  - Existing `tests/flow_runner.rs`, `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked` pass.
Objections: one section in the report, with file:line evidence
```

### Brief S4-D — Track S4-D (`feat/s4-tui-drc`, TUI DRC 오버레이·점프·Inspector)
```text
Goal: Add DRC violation overlay toggling (`V`), prev/next jumping with layout centering (`(` / `)`), Inspector rule description & μm coordinate display, top-bar DRC badge, and Help entries across `src/tui/{app,input,inspector,view,modals}.rs`, preserving all S2/S3 `overlay_gen` cache keys and verifying headlessly in `tests/tui_drc.rs`.
Size: core about 125 lines; stop and report if new/rewritten product code reaches 375 lines
Don't: modify `src/phys/drc.rs`, `src/tui/mod.rs`, or `src/main.rs`; overwrite or drop S2/S3 `QueryKey`/`InspectorKey` fields (`overlay_gen`); reach into private `last_query` or `PaneState::place` from `input.rs`; shift physical layer `1`–`9` indices by inserting `DRC_MARKERS` into `phys.layers`; collide with existing or S1..S3 keys; NEVER run `rm -rf`
Done when:
  - `LayoutState` holds `pub drc: Option<DrcReport>`, `pub drc_visible: bool`, and `pub drc_cursor: Option<usize>`; `App::set_drc(&mut self, drc: DrcReport)` initializes overlay visibility & cursor (`Some(0)` if non-empty), calls `self.bump_overlay()`, and calls `self.requery()`.
  - `requery()` applies overlays in order RC -> Clock -> Timing -> DRC (`Some(area)`, after `query_viewport` before `put_scene`, naturally bypassing `SHAPE_LOD_CELLS`), and `App::export()` appends all visible DRC markers (`None`) to the exported physical SVG.
  - `input.rs` delegates `V`, `(`, `)` to `App::toggle_drc` and `App::step_drc`; in Split view `(` / `)` calls `set_focus(Focus::RightCanvas)` and centers via `record(false)` + `place((world_bbox.center(), camera.zoom))` inside `app.rs` preserving current zoom (so `z` restores right pane center & zoom and `e` exports physical SVG).
  - `inspector_lines` appends `drc_lines(...)` after `item_lines` early returns so DRC summary, active rule description, geometry kind, and chip μm bounds display regardless of selection; top bar shows a compact DRC badge; `modals.rs::HELP` lists `V` and `( / )` while preserving existing scroll tests.
  - `tests/tui_drc.rs` exercises headless `TestBackend` in Layout & Split views: starting from LeftCanvas focus in Split, `)` switches focus to RightCanvas, moves only right pane keeping zoom, `z` restores center & zoom, `e` exports physical SVG with actual marker coords; `V`/`)` + `}` + `w` coexist cleanly; `V` OFF removes markers; 0-violation report handled cleanly.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked` pass.
Objections: one section in the report, with file:line evidence
```

### Brief Wave S4.2 — Orchestrator (`main`, Wave S4.1 전 트랙 병합 후)
```text
Goal: Extend `ViewerOptions` with `pub drc: Option<DrcReport>` in `src/tui/mod.rs`, wire `.oas`/`.oasis` auto-detection, `--drc <FILE>` (`layout`, `export`), `-o *.oas/*.oasis` overwrite protection, and `--tool fc_shell|icc2_shell|dc_shell` into `src/main.rs`, add CLI validation & full S1..S4 `alu_top` ASIC Learning Lab E2E tests (`tests/asic_learning_lab.rs`), and update `README.md`.
Size: core about 65 code lines (excluding tests and README.md); stop and report if new/rewritten product code reaches 195 lines
Don't: add combinatorial `run_layout_with_*` entry points (use the single `ViewerOptions` + `run_layout_with_options`); open/truncate `-o <file>` before rejecting `-o *.oas/*.oasis`, RTL `--drc`, or malformed `--drc`; break existing `tests/cli_validation.rs` assertions (line 160 `"GDSII/DEF"`, line 221 `01_counter.v is not a layout`, line 222 `".gdsii"`, line 223 no `RecordLen`, lines 195–197 RTL prefixes); reference unowned `alu_icc2.lef` or demand synthetic GDS/OASIS `inst_name` matching with `alu_syn.vg`; NEVER run `rm -rf`
Done when:
  - `src/tui/mod.rs` adds `pub drc: Option<DrcReport>` to `ViewerOptions` and applies `show_pg -> sta -> spef -> drc` inside the single `run_layout_with_options` path.
  - `src/main.rs` auto-detects `.oas`/`.oasis` (any case) in default open, `layout`, and `export`, wires `--drc` on `LayoutArgs` & `Command::Export` (rejecting `-o *.oas/*.oasis`, `--drc` on RTL/JSON, and malformed `--drc` before `File::create`), wires `ToolArg` (`fc_shell`/`fc-shell`/`synopsys`, `icc2_shell`/`icc2-shell`, `dc_shell`/`dc-shell`), and passes `ViewerOptions { show_pg, sta, spef, drc }` to `run_layout_with_options`.
  - `tests/cli_validation.rs` covers `.oas`/`.OASIS` open/export, `-o *.oas/*.oasis` protection, `--drc` valid & RTL/malformed-refused (preserving existing output files), and `--tool fc_shell/icc2_shell/dc_shell`.
  - `tests/asic_learning_lab.rs` verifies the 12 `fixtures/synopsys/` files + shared `fixtures/layout/alu_sky130.lef`: (a) `alu_syn.vg` <-> `alu_icc2.def` + SDC/STA/SDF/SPEF (`mini_pdk.tf`), (b) `alu_top.oas` (`mini_pdk.map`) top name, die boundary geometry, `met1 68:20` wires, array/transform coords, and `alu_drc.rve` die-bound coords, (c) full-flag CLI check + headless `TestBackend` E2E with all overlays (`show_pg`+STA+SPEF+DRC) coexisting, (d) `alu_top.oas` + `alu_drc.rve` SVG export with non-empty DRC markers & coordinates, and (e) mock `fc_shell` running `fc_flow.tcl` streaming `.def` + `alu_top.oas`.
  - `README.md` documents OASIS, DRC overlay, Synopsys Tcl flow, keybindings (`V`, `( / )` matching `modals.rs::HELP`), two learning-lab commands (DEF+`.tf` & OASIS+`.map`+DRC), final `GDS` slot note, commercial shell prerequisites, and `fc_flow.tcl`'s role.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, `cargo bench --no-run`, and release `sililand export` (`alu_top.oas` + `alu_drc.rve` -> SVG) all pass.
Objections: one section in the report, with file:line evidence
```

---

## 5. v2.0 개정 이력 (`REVIEW_S4.md` 반영)

| 구분 | 반영 내용 |
|---|---|
| **의존성 판정** | `flate2`(`rust_backend`) 채택 근거를 정확화(`Cargo.lock` 기존 포함, 기능 합산·`miniz_oxide` `#![forbid(unsafe_code)]` vs `flate2/src/mem.rs` 내부 `unsafe` 구분, `x86_64`/`aarch64-unknown-linux-musl` 정적 ELF `PT_INTERP` 없음·`DT_NEEDED == 0` 검증, 릴리스 통합은 `cargo zigbuild --release --locked`). |
| **교차 정렬 (S1–S4)** | `ViewerOptions`에 `pub drc: Option<DrcReport>` 추가(조합 진입점 0건), `App::overlay_gen` + `bump_overlay()` 통일(S2/S3 캐시 키 보존), `LayerId::is_overlay` `5..=8` 확장, overflow-safe Z-order `1000.max(max_base_z.saturating_add(40))` 및 RC→Clock→Timing→DRC 적용 순서 고정. |
| **#1 S4.0 공용 계약** | `RawCell`/`RawRef`의 모든 필드 `pub(crate)` 동결, `select_top`/`post_order` 오류에 `format` 전달, `ribbon_polygon` 공유(중복점·`<2`점 포함), indexed 경로 `build_index` 1회 호출 명시. |
| **#2 S4-A 예산·범위** | Track S4-A 코어 예산을 현실화(~560줄 / 3× 중단선 1,680줄), 학습+KLayout/GDSTK 기하 부분집합 명시, `CIRCLE` 임의 박스 대체·strict 검증기·체크섬·제품 라이터 제외. |
| **#3–#6 OASIS 정밀 규칙** | `1/2/3/g-delta` 명칭 및 `point-list 0..=5` 교정, `S=1` `height` 모달 갱신·`CELL` 초기화·`PATH`/`POLYGON` 모달 분리·`PATH` ext 비트 명시; `unit=1000 => dbu_um=0.001` 통일·`offset_flag` 양 위치·256B `END`(KLayout `0x80..0x00` 패딩 예외); `C-BLOCK` `take(comp_len)` 입출력 길이 이중 검증·경계 전후 테스트; 반복 `R=0`/`R=1 type=0`·`n+2` 체크드 변환·부모 좌표 스텝·비정규 누적·`CTRAPEZOID` 26종 모달 환원·`PROPERTY`/`XGEOMETRY` 모달·독립 raw 바이트 벡터 검증. |
| **#7–#9 DRC 파서·장면** | Calibre RVE `CN` 셀 좌표 변환·`PV` 스킵·`e 1 2`=1건 2선분·설명 빈 행 계수 추가; 명칭을 **Calibre RVE 호환 ASCII 부분집합** / **학습용 rule-box 텍스트**로 정직화(ICV `.db` 과장 제거) 및 비재시도 자동 판별·0건/헤더-EOF 허용; `alu_drc.rve` 4규칙 4건 확정, `query_viewport` 뒤 삽입(`SHAPE_LOD_CELLS` 자연 제외)·독립 선분 폴리라인·실제 마커 좌표 검증 추가. |
| **#10–#11 Tcl Flow** | `FlowTool: Copy`/`auto` 유지, OpenROAD(`-exit`) vs Synopsys(`[extra_args..., "-f", script]`) 분리, `check_extra_args`/`docker`를 LibreLane 전용으로 제한; `fc_flow.tcl` 명칭 통일, `.oas`/`.oasis` 전 경로 반영, `tcl_outputs` 단위 테스트는 `flow.rs` 내부·공개 mock 테스트는 `tests/flow_synopsys.rs`로 배치, 미검증 `StepState.oas` 필드 제거. |
| **#12–#13 TUI 탐색·캐시** | Split `(` / `)` 시 `set_focus(Focus::RightCanvas)` + `app.rs` 내 `place`로 현재 줌 유지(`z`/`e` 일관성), `input.rs`→`app.rs` 위임, `inspector_lines`에 DRC 합류, `V`/`)`+`}`+`w` 공존 테스트 추가. |
| **#14–#15 CLI·학습 랩** | `export -o *.oas/*.oasis` 사전 차단(원본 OASIS 보호), `tests/cli_validation.rs:222` 행 번호 수정; 학습 랩을 `fixtures/synopsys/` 12종(`alu_top.oas`·`alu_drc.rve`·`fc_flow.tcl` 포함) + 공용 `fixtures/layout/alu_sky130.lef`로 통일(`alu_icc2.lef` 제거), 형식별 비교 대상 정합화, `TestBackend` 다중 오버레이·release OASIS→SVG 게이트·전 단계 `NEVER run rm -rf` 위생 규칙 추가. |
