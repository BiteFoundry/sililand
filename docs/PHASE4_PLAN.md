# `sililand` Phase 4 구현 계획서 (v2.0)

본 문서는 [SPEC.md](./SPEC.md)와 [PLAN.md](./PLAN.md)의 **Phase 4 (실제 GDSII / DEF·LEF 물리 레이아웃 고속 뷰어 · R-tree/LOD · Unified Split View Cross-Probing)** 상세 실행 계획서다.  
[REVIEW_PHASE4.md](./REVIEW_PHASE4.md)의 실제 Phase 3 코드 대조 검수 결과 10건과 이견 2건을 모두 반영했다.

- **문서 버전**: v2.0 (`REVIEW_PHASE4.md` 반영)
- **기준 커밋**: `main` (`0109354`, 113 tests passing)
- **목표 (Goal)**: 바이너리 `GDSII(.gds)`와 텍스트 `DEF`/`LEF` 물리 레이아웃을 터미널에서 고속(100k+ 폴리곤 실파일 로딩·팬/줌 ≥ 30 FPS, 피크 `VmHWM` < 250 MB)으로 탐색하고, PDK 프리셋(`sky130`/`sg13g2`/`generic`)·레이어 불투명도(`o`/`O`)·μm 거리 측정(`d`)·셀 계층 깊이 제한(`<`/`>`)·등방 레이어 SVG 내보내기(`--layers`)·**Unified Split View (`Schematic | Layout` 및 `Schematic | P&R`) 양방향 Cross-Probing (`v`, `c`)**을 구현한다.
- **신규 외부 의존성**: `rstar = "0.14"`, `gds21` (P4.0에서 실제 빌드·로드 검증 후 1개 버전 확정), `toml = "1.2"`.
- **규모 예산 (Size)**: 테스트 제외 코어 추정은 P4.0 공통 ~250줄 + 트랙 A/B/C/D 각각 **450 / 450 / 500 / 500줄**. 변경량이 할당 코어의 3배에 닿으면 멈추고 줄일 부분과 필수 동작을 보고한다.
- **완료 조건 (Done when)**:
  1. `sililand layout fixtures/layout/sample_chip.gds --pdk sky130` 및 `sililand layout fixtures/layout/alu_sky130.def --lef fixtures/layout/alu_sky130.lef`가 RTL 없이 단독 열려 GDSII(`BOUNDARY`/`PATH` 폭 보존/`TEXT`/`SREF`/`AREF`)와 DEF/LEF(`DIEAREA`/`COMPONENTS` 8방향/`PINS`/`NETS`/`SPECIALNETS`)를 μm 좌표계로 표시한다.
  2. 실제 100k+ 폴리곤 `.gds` 파일을 디스크에서 열어 release 빌드에서 전체 보기·확대 팬/줌 쿼리+`HalfBlock` 렌더 **< 33 ms (≥ 30 FPS)** 및 Linux `/proc/self/status` **`VmHWM` < 250 MB**를 실측 검증한다.
  3. Layout 모드에서 `1`~`9` 및 레이어 패널(`j`/`k`/`Space`/`o`·`O` 불투명도), `<`/`>` 계층 깊이 제한, `d` 두 점 거리 측정(μm 단위 `dx`/`dy`/`Manhattan`/`Euclidean`, 칩 `+Y` 위 부호 일치)이 동작한다.
  4. `sililand layout fixtures/layout/alu_sky130.def --lef fixtures/layout/alu_sky130.lef --rtl fixtures/verilog/02_alu_hier.v` 및 RTL+미니 P&R에서 `v` 키로 Split View에 진입하고, 반대 창 밖의 `u_alu`·`alu_result`를 선택해 `c` 한 번으로 반대편 카메라를 센터링하며 양방향 하이라이트를 확인한다.
  5. `sililand export sample_chip.gds --layers met1,via -o out.svg` 및 `export alu_sky130.def --lef alu_sky130.lef -o out.svg`가 화면 LOD 없이 전체 top을 등방 좌표·지정 레이어로 출력한다.
  6. `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`가 통과한다(RTL의 3상태 `v` 순환 `Schematic → Pnr → Split → Schematic`에 맞춰 기존 `tests/pnr_integration.rs` 단언 갱신).

---

## 1. Phase 4.0 공통 계약 선행 작업 (Orchestrator)

좌표계, 레이어 알파, `Polygon` 소비처, `Camera` 줌 범위, 물리 모델을 한 커밋에서 확정해 `main`에 올린 뒤 Wave 1 3개 트랙을 병렬 분기한다.

1. **`Cargo.toml` 의존성 확정**: `rstar = "0.14"`, `gds21` (실제 로드 컴파일 확인된 단일 버전), `toml = "1.2"`.
2. **`src/ir.rs` 확장 (`Copy` 유지)**:
   - `DesignRef`에 `PhysicalCell(u32)`, `PhysicalNet(u32)` 추가(단독 `.gds`/`.def` 선택 및 Inspector용).
3. **`src/scene.rs` 확장 (`Layer: Eq`, `Scene: PartialEq` 유지 — 임시 `Scene`에는 `RTree` 미추가!)**:
   - `Layer`에 `pub opacity: u8` (0..=255, 기본 `255`) 추가 + `Rgba::with_layer_opacity(self, opacity: u8) -> Rgba` 공용 알파 결합 헬퍼.
   - `LayerId::PHYS_BASE = 100` (`is_physical(self) -> bool`: `self.0 >= 100`; 기존 `is_pnr()`는 `10..100`, Plotter 회로도 마스크 제외와 Box 층간 선 분리는 `is_layout()` = `is_pnr() || is_physical()`로 통일).
   - `Primitive::Polygon { points: Vec<Point>, fill: Option<Rgba>, stroke: Rgba }` 추가 (`bounds()` + 레이캐스팅 `hits()`).
   - `Camera::fit_to` 및 `zoom_at`의 줌 하한/상한을 물리 μm 스케일(예: 1,000μm 칩 ↔ 0.1μm 확대)을 수용하도록 `1e-4..=1000.0`으로 확장.
   - `Scene`에 `pub isotropic_svg: bool` (기본 `false`; 물리 레이아웃 `Scene`에서 `true`로 설정해 SVG가 10×20 셀 왜곡 없이 등방 1:1 μm 축척과 고정밀 좌표를 쓰도록 구분).
4. **모든 출력 소비처에 `Polygon` + `Layer.opacity` + Kitty 창별 ID 동시 반영**:
   - `box_tui.rs`, `pixel.rs`, `braille.rs`, `halfblock.rs`, `raster.rs`, `minimap.rs`, `svg.rs`에 `Primitive::Polygon` 분기 추가(텍스트 렌더러의 선·채움 스캔라인은 캔버스 범위 `[0..w, 0..h]`로 클램핑해 초대형 면 확대 시 성능 저하 차단).
   - 결합 알파 적용: `HalfBlock`/`raster`는 픽셀 알파 혼합, `Box`/`Braille`는 `BACKGROUND`와 혼합한 표시색, `SVG`는 채움·획 opacity 반영(기존 Light `0.2` 및 Plotter 단선 윤곽 유지).
   - `GfxSurface`(`src/render/gfx.rs`): Split View에서 좌·우 Kitty 그래픽 창이 서로 이미지 ID를 덮어쓰지 않도록 창별 고유 ID 지원.
5. **좌표계 규약 (단일 진실 원천)**:
   - GDSII 정수 좌표 × `(dbu_in_meters * 1e6)` → μm, DEF 정수 좌표 / `dbu_per_micron` → μm, LEF 실수는 그대로 μm.
   - **모든 셀 아핀 변환(회전·X반사·배율·`AREF` 스텝·DEF 8방향)은 칩 고유 좌표계(`+Y` 위쪽, μm)에서 합성**한다.
   - 화면 월드 좌표 변환 시에만 `world_y = -chip_y`로 Y를 1회 반전하고, 클릭 히트 및 거리 눈금자(`d`)는 역변환(`chip_y = -world_y`)을 사용해 핀 위치와 `dy` 부호가 일치하게 한다.
6. **`src/phys/mod.rs` 공유 물리 모델 계약**:
   - `PdkPreset { Sky130, Sg13g2, Generic }`, `PdkStack`
   - `PhysGeom { Rect(Aabb), Polygon(Vec<Point>), Label { pos: Point, text: SmolStr, anchor: Anchor }, Via(Point) }` *(GDSII 폭 있는 `PATH`와 DEF 배선 폭은 로드 시 닫힌 `Polygon` 또는 폭 있는 사각형으로 변환해 물리 폭을 보존한다!)*
   - `PhysShape { pub layer: LayerId, pub ref_id: Option<PhysRef>, pub geom: PhysGeom, pub bbox: Aabb }` (`PhysRef { Component(u32), Net(u32) }`)
   - `CellRef { pub cell_idx: usize, pub inst_name: Option<SmolStr>, pub comp_id: Option<u32>, pub origin: Point, pub angle_deg: f64, pub reflect_x: bool, pub mag: f64, pub cols: u32, pub rows: u32, pub col_step: Point, pub row_step: Point, pub world_bbox: Aabb }`
   - `PhysCellDef { pub name: SmolStr, pub local_bbox: Aabb, pub shapes: Vec<PhysShape>, pub shape_tree: RTree<IndexedShape>, pub refs: Vec<CellRef> }` *(셀별 R-tree는 로드 시 1회 구축)*
   - `PhysComponentMeta { pub id: u32, pub inst_name: SmolStr, pub macro_name: SmolStr, pub bbox: Aabb, pub origin: Point, pub orient: SmolStr, pub has_lef_size: bool }`
   - `PhysNetMeta { pub id: u32, pub net_name: SmolStr, pub bbox: Option<Aabb> }` *(넷의 모든 세그먼트 합집합 전체 월드 bbox 저장 — 화면 밖 `c` 센터링 지원!)*
   - `PhysicalLayout { pub title: SmolStr, pub top_cell: usize, pub bounds: Aabb, pub layers: Vec<Layer>, pub cells: Vec<PhysCellDef>, pub components: Vec<PhysComponentMeta>, pub nets: Vec<PhysNetMeta> }`
7. **Phase 4 테스트 픽스처 (`fixtures/layout/`)**:
   - `alu_sky130.lef` + `alu_sky130.def`: `fixtures/verilog/02_alu_hier.v` (`alu_top`: `u_dec`, `u_rf`, `u_alu`, 포트 4개, 라우팅된 `met1`/`met2`/`met3` 넷 `alu_result`, `op_a`, `op_b`, `alu_op` 등)와 1:1 대응.
   - `sample_chip.gds`: SKY130 레이어(`diff`/`poly`/`met1`/`via`/`met2`), L자형 `BOUNDARY`, 폭 있는 `PATH`, `TEXT`, 계층 `SREF`+`AREF` 포함 바이너리 GDSII 파일.

---

## 2. 병렬 실행 계획 (Wave 1 → Wave 2)

### Wave 1: 3개 독립 worktree 병렬 구현 (`claude-opus-5-5`, `xhigh`)

| 워커 / 브랜치 | 담당 파일 | 목표 및 핵심 구현 | Core 예산 |
|---|---|---|---|
| **Track A (`claude-phys-pdk-hier`)**<br>`feat/p4-pdk-hier` | `src/phys/pdk.rs`<br>`src/phys/hier.rs`<br>`src/phys/presets/*.toml`<br>`tests/phys_hier_perf.rs` | **M4.1a PDK 프리셋 · 계층형 R-tree/LOD 조회 · 전체 SVG 변환**<br>• `pdk.rs`: `sky130.toml`, `sg13g2.toml`, `generic.toml` 내장(`include_str!`). `(gds_layer, datatype)`와 DEF 레이어명 매핑, 미등록 층은 파일별로 결정론적 색상·이름(`"L{layer}/{dt}"`) 자동 등록.<br>• `hier.rs`:<br>  - `query_viewport(&self, view: Aabb, zoom: f64, max_depth: Option<usize>, xprobe: Option<&CrossProbeMap>) -> Scene`: 셀별 R-tree와 `AREF` 가시 행·열 범위 계산으로 뷰포트 교차 분기만 재귀 전개, 가시 레이어·알파 적용. **배치별 `CrossProbeMap` 참조를 조회 시점에 부착**(공유 `PhysCellDef` 미변조!). LOD는 화면상 작은 셀을 바운딩 박스로 축약하고 좁고 긴 배선은 길이를 함께 고려해 보존.<br>  - `overview_scene(&self) -> Scene`: 미니맵용 칩 전체 저배율 개요.<br>  - `export_scene(&self, layer_filter: Option<&[String]>) -> Result<Scene>`: **화면 LOD 없이** 전체 top을 순회해 등방 SVG(`isotropic_svg = true`)용 씬 생성(잘못된 레이어명은 사용 가능 목록과 함께 오류).<br>  - `bounds_of(&self, target: DesignRef, xprobe: Option<&CrossProbeMap>) -> Option<Aabb>`: 화면 밖 셀·넷 전체 월드 bbox 조회(`c` 센터링용).<br>• `tests/phys_hier_perf.rs`: 실제 디스크의 100k+ 폴리곤 `.gds` 파일을 열어 release 모드에서 전체 보기·확대 팬/줌 쿼리+`HalfBlock` 렌더 **< 33 ms** 및 Linux `/proc/self/status` **`VmHWM` < 250 MB** 측정 검증(debug에서는 기능 검증). | ~450줄 |
| **Track B (`claude-phys-gds`)**<br>`feat/p4-gds` | `src/phys/gds.rs`<br>`tests/phys_gds.rs` | **M4.1b `gds21` 바이너리 GDSII 로더**<br>• `load_gds(path: &Path, top: Option<&str>, pdk: &PdkPreset) -> Result<PhysicalLayout>`:<br>  - `gds21` 파싱 + `units` → μm 변환(칩 `+Y` 위쪽에서 변환 합성).<br>  - `BOUNDARY` → 축 정렬 4점은 `Rect`, 임의 다각형(L자 등)은 `Polygon`.<br>  - `PATH` → 실제 물리 폭을 반영한 닫힌 `Polygon`으로 변환(폭 0이면 최소 가시 선폭).<br>  - `TEXT` → `Label`, `SREF`/`AREF` → 지연 `CellRef`로 보존.<br>  - 선택한 top 전개 중 순환 참조 발견 시 순환 셀 이름을 담은 오류 한 건을 반환.<br>  - 셀별 `local_bbox` 및 `shape_tree` 1회 구축, 미지정 시 최상위 미참조 Struct를 top으로 선택(잘못된 `--top`은 셀 목록과 함께 오류).<br>• `tests/phys_gds.rs`: `fixtures/layout/sample_chip.gds` + `gds21`로 생성한 회전/반전 `SREF`/`AREF`·폭 있는 `PATH`·순환 참조 오류·미존재 `--top` 오류 검증. | ~450줄 |
| **Track C (`claude-phys-def-xprobe`)**<br>`feat/p4-def-xprobe` | `src/phys/def_lef.rs`<br>`src/phys/cross_probe.rs`<br>`tests/phys_def_xprobe.rs` | **M4.1c Pure Rust DEF/LEF 파서 & `CrossProbeMap`**<br>• `def_lef.rs`:<br>  - `load_lef(paths: &[PathBuf]) -> Result<LefLibrary>`: `UNITS DATABASE MICRONS`, `MACRO`(`SIZE w BY h`, `PIN` 사각형/레이어, `OBS`).<br>  - `load_def(path: &Path, lef: Option<&LefLibrary>, pdk: &PdkPreset) -> Result<PhysicalLayout>`: `DESIGN`, `UNITS DISTANCE MICRONS`, `DIEAREA`, `COMPONENTS`(8종 방향 `N/S/E/W/FN/FS/FE/FW`를 칩 `+Y` 좌표계에서 정확히 변환), `PINS`, `NETS`/`SPECIALNETS`(`ROUTED`/`FIXED` 폭 있는 배선·비아). **LEF 없이 단독 `.def`를 열 때는 임의 크기 가짜 박스 대신 배치 원점 마커·인스턴스명·실제 배선만 정직하게 표시**하고, LEF 제공 시 실치수 외곽과 핀을 그린다.<br>  - 컴포넌트별 `bbox`와 넷별 전체 세그먼트 합집합 `bbox`를 `PhysicalLayout`에 정확히 기록.<br>• `cross_probe.rs`:<br>  - `CrossProbeMap::build(design: &Design, module_id: ModuleId, layout: &PhysicalLayout) -> Self`: 공유 도형을 변조하지 않고 `PhysRef(Component/Net)` ↔ `DesignRef(Instance/Net/Port)` 양방향 매핑 테이블 구축(정확한 이름/경로 우선, 접미·버스 기본명 `alu_result[0]`→`alu_result`은 대응이 유일할 때만 매칭).<br>• `tests/phys_def_xprobe.rs`: `alu_sky130.lef`+`alu_sky130.def`+`02_alu_hier.v` 매칭(`u_dec`/`u_rf`/`u_alu`, `alu_result`/`op_a`/`op_b`), 모호한 이름 비매칭, LEF 생략 단독 DEF(원점·이름·배선), 8방향 변환 검증. | ~500줄 |

### Wave 2: 레이아웃 UX · Unified Split View · CLI 통합 (`claude-opus-5-5`, `xhigh`)

Wave 1 3개 브랜치를 `main`에 병합하고 `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test` 통과 후 실행한다.

| 워커 | 담당 파일 | 목표 및 핵심 구현 | Core 예산 |
|---|---|---|---|
| **Track D (`claude-phys-tui`)**<br>`main` | `src/main.rs`<br>`src/tui/*`<br>`tests/phase4_integration.rs`<br>`tests/pnr_integration.rs` *(3상태 `v` 단언 1곳 갱신)* | **M4.2~M4.3 단독 물리 모드 · 레이아웃 UX · Split View · Cross-Probing · CLI**<br>• **CLI (`main.rs`)**:<br>  - 루트 명령 `.gds`/`.gds2`/`.def` 자동 감지.<br>  - `sililand layout <FILE> [--lef <FILE>...] [--rtl <PATH>...] [-I DIR] [-D DEF] [--yosys] [--top <CELL>] [--rtl-top <MOD>] [--pdk sky130\|sg13g2\|generic] [--surface auto\|box\|braille\|halfblock\|kitty\|sixel]` (`layout`에서 `Auto` 텍스트 기본값은 `HalfBlock`).<br>  - `sililand export <FILE> -o <OUT.svg> [--lef ...] [--top ...] [--pdk ...] [--layers met1,via] [--theme dark\|light\|plotter]` (`.gds`/`.def` 자동 감지 → `PhysicalLayout::export_scene` 등방 전체 출력).<br>• **단독 물리 모드 & 레이아웃 UX (`src/tui/`)**:<br>  - `App`의 `design`을 `Option<Design>`으로 확장(`App::new(design)` 호환 유지 + `App::new_layout(phys, rtl_opt, xprobe)`). 물리 단독 모드에서는 Inspector가 `PhysicalCell`/`PhysicalNet`/칩 요약(셀·넷·레이어 수, 크기 μm)을 표시.<br>  - 레이어 패널(`Tab` 포커스): `j`/`k` 선택, `Space`/`Enter` 가시성 토글, `o`/`O` 불투명도(`255/191/128/64`) 조절 — `PhysicalLayout.layers`에 직접 저장해 팬/줌 재조회 시 유지.<br>  - `<` / `>` 키: GDSII `max_depth` 증감(상단 바 `Depth: All|N`).<br>  - `d` 키 **μm 거리 측정(Ruler)**: 클릭한 두 점(Split 오른쪽 창 포함!) 사이 오버레이 선 + 칩 `+Y` 위 기준 `dx`, `dy`, `Manhattan`, `Euclidean` μm 표시(`d`/`Esc` 종료).<br>  - `f` Fit과 미니맵은 `PhysicalLayout.bounds`와 `overview_scene()` 사용.<br>• **Unified Split View & Cross-Probing**:<br>  - `ViewMode`: `Schematic`, `Pnr`, `Layout`, `Split` (좌: Schematic, 우: Layout 또는 Mini P&R).<br>  - `v` 순환: RTL 단독 `Schematic → Pnr → Split(Schematic|Pnr) → Schematic`, RTL+물리 동시 `Split → Layout → Schematic`, 물리 단독 `Layout`.<br>  - 좌·우 창 각각의 `Rect`, 독립 `Camera`, 독립 `RenderSurface`(Kitty 이미지 ID 분리) 보유. `Tab` 순서에 좌/우 캔버스와 레이어 패널 포함, 패널 키·측정 클릭 우선 소비. Split에서 P&R이 보일 때도 `tick()` 유지!<br>  - `c` 키: 현재 선택 `DesignRef`의 반대 창 전체 월드 bbox(화면 밖 대상 포함!)로 **반대편 창 카메라만** 센터링 및 재조회.<br>• **통합 테스트 (`tests/phase4_integration.rs`)**:<br>  - `sample_chip.gds` 단독 열기 → `<`/`>` 깊이, `o`/`O` 불투명도, `d` 두 점 μm 거리 측정.<br>  - `alu_sky130.def`+`alu_sky130.lef`+`02_alu_hier.v` Split View → 반대 창 밖 `u_alu`·`alu_result` 선택 후 `c` 센터링, Layout 클릭 → Schematic 하이라이트, 오른쪽 창 `d` 측정.<br>  - RTL + Mini P&R Split View(`v`) + 애니메이션 `tick()` 동작 확인.<br>  - CLI `export sample_chip.gds --layers met1,via` 등방 SVG(작은 비아 보존) 및 `export alu_sky130.def --lef alu_sky130.lef` 검증. | ~500줄 |

---

## 3. 가드 목록 (Added Guards)

| Guard | 일반 사용에서 발동하는 조건 | 사용자가 보는 결과 |
|---|---|---|
| GDSII 순환 `SREF` 오류 | 선택한 top 전개 중 셀 A → B → A 순환 참조가 있을 때 | 무한 재귀 없이 순환 셀 이름을 담은 오류 한 건을 반환한다 |
| LEF 없는 단독 `.def` 정직 표시 | 사용자가 `--lef` 없이 `.def`만 열었을 때 | 임의 크기 가짜 박스 대신 배치 원점 마커·인스턴스명·실제 배선만 표시한다 |
| 미등록 GDS/DEF 층 자동 등록 | 선택한 `--pdk` 프리셋에 없는 레이어 번호/이름이 있을 때 | 도형을 버리지 않고 파일별로 결정론적 색상·이름(`"L{layer}/{dt}"`)을 부여해 표시한다 |
| `AREF` 가시 행·열 범위 클램프 | 대형 배열(`AREF`)의 일부만 확대해 볼 때 | 전체 배열 대신 뷰포트와 교차하는 행·열 범위만 계산해 즉시 그린다 |
| 잘못된 `--top` / `--layers` 오류 | 존재하지 않는 셀명이나 오타가 있는 레이어명을 지정했을 때 | 빈 화면 대신 원인과 사용 가능한 셀/레이어 목록을 한 번 출력하고 종료한다 |

---

## 4. 의도적으로 뺀 항목과 결과 (Left Out, and the Result)

- **임시 뷰포트 `Scene`의 2차 `RTree`**: 셀별 R-tree를 로드 시 1회만 구축한다. 팬할 때마다 트리를 다시 만들지 않으며 `Scene: PartialEq`를 유지한다.
- **`--pdk-file` 사용자 TOML 병합 오버라이드**: Phase 4는 내장 3종 프리셋(`sky130`, `sg13g2`, `generic`)과 미등록 층 자동 팔레트만 제공한다. 사용자 TOML 병합은 실제 커스텀 PDK 요구 시 추가한다.
- **OASIS(`.oas`), KLayout `.lyp`, GDSII 불리언/DRC, LVS 역추출**: GDSII·DEF·LEF와 이름 기반 `CrossProbeMap`(및 미니 P&R 직접 참조)만 제공한다. 모호한 GDS 라벨은 물리 Inspector에서 읽는다.
- **별도 워크스페이스 크레이트 분리**: 단일 크레이트(`src/phys/`)를 유지한다.
