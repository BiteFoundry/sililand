# `sililand` Phase V1 구현 계획서 (v2.0)

본 문서는 `sililand 0.2.0` (Phase S1–S4 완료) 이후 수행하는 **Phase V1 (메모리 점유 및 프레임 지연 최적화 — Memory Footprint & Frame Latency Optimization)** 병렬 실행 계획서다.  
제품 방향은 **대형 GDSII/OASIS/DEF 레이아웃과 고해상도 터미널 그래픽(Kitty/Sixel/HalfBlock) 탐색에서 메모리 발자국과 프레임당 지연을 구조적으로 줄여, 후속 Phase V2(부드러운 카메라·다이 뷰)와 V3(적응형 라벨)의 저지연 기반을 확립하는 것**이다.

- **문서 버전**: **v2.0** (`docs/REVIEW_V1.md`의 필수 수정 M1–M11, 보완 권고 R1–R6 및 가드·규모 감사 전수 반영)
- **기준 커밋**: `main` (`858af30`, `sililand 0.2.0`, Rust Edition 2024, `rustc 1.99.1`, `[lints.rust] unsafe_code = "forbid"`)
- **신규 런타임·개발 의존성**: **0건** (`Cargo.toml` / `Cargo.lock` 변경 없음; `tempfile` 크레이트 미추가, 파일 테스트는 기존 `std::env::temp_dir()` + 개별 `remove_file` 패턴 유지)
  - `sililand` 패키지 전역 `[lints.rust] unsafe_code = "forbid"`를 유지한다.
  - 정적 Linux `musl` (`x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`) 및 AlmaLinux 8 배포 바이너리 호환성을 그대로 유지한다.

---

## 1. V1 목표 / V1–V3 교차 계약 / 규모 예산 / 정량 목표 · 완료 조건 (Done when)

### 1.1 목표 (Goal)
1. **컴팩트 자료구조 (`src/scene.rs`, `src/phys/mod.rs`, `src/phys/hier.rs`, `src/phys/gds.rs`)**:
   - `Primitive::Symbol` 본문을 `Box<SymbolData>`로 분리해 `size_of::<Primitive>()`를 `96 B → 48 B`(-50.0%), `size_of::<SceneItem>()`을 `112 B → 64 B`(-42.9%, `align_of == 8`)로 축소한다.
   - `FlatBvh`의 `BvhNode`를 `48 B`(`f64` AABB + `f64 max_extent`)에서 `28 B`(`f32` 보수적 `Aabb32` + `f32 max_extent`, `f32::next_down`/`f32::next_up` 외접 반올림)로 압축(-41.7%)하면서, 트리 분할 위상은 `f64`로 유지하고 리프의 정확한 `f64` 도형/참조 필터와 결합해 최종 질의 결과의 누락 0건을 유지한다.
   - `PhysCellDef`에 `pub(crate) has_geometry: Option<bool>`을 저장한다. 자식 정보를 보유한 bottom-up 로더(GDSII, OASIS, DEF, P&R)는 조립 시점에 정확한 `Some(draws)`를 확정해 $O(1)$ 조회하고, 자식 목록이 없는 공개 생성자(`PhysCellDef::new` / `new_unindexed`)의 참조 전용 셀(`shapes.is_empty() && !refs.is_empty()`)만 `None`으로 두어 `Walk`가 순회당 1회 지연 해석·메모이제이션함으로써 `top → mid → empty` DAG의 유령 박스 0건과 $O(2^d)$ 재귀 `draws()` 제거를 동시에 달성한다.
2. **원순서 보존 무재할당 뷰포트 질의 & 고속 가시 아이템 정렬 (`src/scene.rs`, `src/phys/hier.rs`, `src/tui/app.rs`)**:
   - `PhysicalLayout::query_viewport_into(&self, ..., scene: &mut Scene)`를 추가해 `App::requery()`가 줌·팬 캐시 미스마다 새 `Vec<SceneItem>`/`Vec<Layer>`를 재할당하지 않고 기존 `pane.scene`의 `items`·`layers` 용량을 재사용하게 한다.
   - **`scene.items` 방출 순서는 기존과 동일하게 보존한다**(M6: `ShapeIndex.roots`나 `scene.items`를 z-order로 재정렬하지 않음). 이로써 `n`/`N` 선택 순환 순서(`src/tui/input.rs`)와 `apply_layout_rc_overlay`의 겹침 색 순서(`src/phys/spef.rs`)가 그대로 유지된다.
   - 그리기 z-정렬은 전적으로 `Scene::visible_items_into`가 담당한다. 첫 패스는 기존 `layer_lookup()` + 가시성/조기 수락 `intersects_aabb` + `prev_z` 단조성 검사만 수행해 이미 정렬된 씬에서는 추가 랭크·카운트 할당 없이 즉시 반환하고, z 역전이 검출된 씬에서만 `usize` 밀집 `z_rank`(미등록 `z=0`의 실제 정렬 순위 포함) 기반 안정 카운팅 정렬을 수행해 `out.copy_from_slice(&sorted)`로 `out`의 기존 할당을 유지한다. `hit_test`는 추가 랭크 계산 비용을 내지 않는다.
3. **렌더 스크래치 재사용 & 대화형 Kitty 전송 (`src/render/{mod,raster,gfx,pixel,halfblock,braille,minimap}.rs`)**:
   - `src/render/raster.rs`의 단일 내부 함수 `pub(super) fn rasterize_scene_with_visible(..., visible: &mut Vec<(i32, usize)>) -> DynamicImage`를 통해 공개 `rasterize_scene`(5인자)과 `GfxSurface::render`가 단일 래스터 경로를 공유하고 `GfxSurface`는 `visible` 버퍼를 프레임 간 재사용한다.
   - `FrameContext`에 `pub interactive: bool`(`Default = false`)을 추가해 `GfxSurface`가 비-SHM 압축 Kitty 경로에서 `let compress = self.compress && !ctx.interactive;`로 동작하도록 한다. `interactive`는 픽셀을 바꾸지 않으므로 **`GfxFrameKey`에서 제외**한다.
   - `src/render/pixel.rs`에 `pub(super) struct PixelScratch { pub visible: Vec<(i32, usize)>, pub pen: PenScratch }`를 도입해 `draw_scene`을 **7인자 이하**(`clippy::too_many_arguments` 회피)로 유지하면서 `HalfBlockSurface`와 `BrailleSurface`가 `visible`과 `PenScratch`를 프레임 간 재사용한다.
4. **스트리밍 DEF 로더 (`src/phys/def_lef.rs`)**:
   - `read_def`의 `fs::read_to_string(path)`(DEF 전문 RAM 상주)를 `BufRead::fill_buf`/`consume` 증분 스캐너 기반 `DefStream<R: BufRead>`(64 KiB `BufReader`)로 교체한다. 64 KiB를 넘는 단일 `NETS`/`SPECIALNETS` 문장과 한 줄 다중 문장 모두 $O(N)$ 스캔과 $O(64\text{ KiB} + \text{최대 단일 미완성 문장})$ 작업 메모리로 처리하며, 세미콜론 없는 제어 구문(`END <SECTION>`, `END DESIGN`, `PROPERTYDEFINITIONS ... END PROPERTYDEFINITIONS`)을 정확히 프레이밍하고 `read_def` 경계에서 읽기·UTF-8 오류(`cannot read DEF file`)와 구문 오류(`invalid DEF file`) 문맥을 엄격히 분리한다. 기존 `Stmt`와 `DefBuilder` 의미 메서드(~530줄)는 무수정 재사용한다.

### 1.2 V1–V3 교차 정렬 계약 (Frozen Cross-Phase Contracts)

| 항목 | V1 고정 계약 | V2 / V3 확장 방식 |
|---|---|---|
| **`FrameContext`** (`src/render/mod.rs`) | `pub scene_gen: u64`, `pub obscured: bool`, **`pub interactive: bool`** (`#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]`, 기본값 `false`). V1에서 생략 필드가 있는 기존 리터럴 9곳(`src/tui/view.rs:75,88`, `tests/render_surfaces.rs:999,1003,1027,1031,1066,1070,1133`)에 `..FrameContext::default()`를 적용한다. *(주의: 모든 필드를 명시하는 리터럴에는 `..FrameContext::default()`를 붙이지 않는다 — `clippy::needless_update` 방지.)* | **V2**: `pub die_view: bool` 추가 (`Default = false`) + 카메라 이동 중 `interactive: true` 설정.<br>**V3**: `pub label_mode: LabelMode` 추가 (`#[default] Auto`).<br>생략 필드가 있는 기존 리터럴 수정 **0건**. |
| **`GfxFrameKey`** (`src/render/gfx.rs`) | `{ scene_gen, camera, highlight, area, font_size }` 유지. **`interactive`는 V1·V2·V3 전 단계에서 키에서 제외**한다(무손실 전송 인코딩 선택일 뿐 픽셀 출력이 동일하므로 정지 시 캐시 히트 유지). | **V2**: 픽셀이 달라지는 `die_view: bool`만 추가.<br>**V3**: 픽셀이 달라지는 `label_mode: LabelMode`만 추가.<br>*(V2·V3 모두 `interactive`를 키에 넣지 않는다.)* |
| **래스터라이저 내부 단일 경로** (`src/render/raster.rs`, `gfx.rs`) | 공개 5인자 `pub fn rasterize_scene(...)`과 `GfxSurface::render`가 **하나의 내부 함수** `pub(super) fn rasterize_scene_with_visible(..., visible: &mut Vec<(i32, usize)>) -> DynamicImage`를 호출한다. | **V2**: 공개 6인자 `rasterize_scene_with_context(..., ctx)` 추가(`rasterize_scene`은 `die_view: true` 기본값으로 위임), `GfxSurface::render`와 두 공개 함수 모두 동일 내부 `rasterize_scene_with_visible(..., ctx, &mut self.visible)`를 호출한다.<br>**V3**: 동일 내부 함수에 `&mut LabelPlacer`(또는 7인자 이하 유지를 위한 `&mut RasterScratch { visible, placer }`)를 추가한다. 추가 공개 래스터 함수 **0건**. |
| **`draw_scene` / `PixelScratch`** (`src/render/pixel.rs`) | `PixelScratch { visible, pen }`으로 묶어 `draw_scene` 인자를 **7개**로 고정(`clippy::too_many_arguments` 원천 차단). | V2/V3에서 픽셀 서피스 스크래치나 옵션을 확장할 때도 `PixelScratch` 또는 `FrameContext`로 전달해 7인자 상한 유지. |
| **`Scene::empty()` & `Walk` 직접 기록** (`src/scene.rs`, `src/phys/hier.rs`) | `Scene::empty()`는 힙 할당 0건의 기본 씬을 반환하고 `Scene::new`가 `..Self::empty()`로 나머지 필드를 상속한다. `Walk`는 호출자가 준비한 `&mut scene.items`에 직접 기록하며 `Walk::into_scene` 소유권 이동은 제거한다. `query_viewport_into`는 `scene`의 모든 메타데이터(`module_id`, `title`, `layers`, `items`, `bounds`, `isotropic_svg`)를 매 호출 덮어쓴다. | **V2.0**: `Scene::empty()`에 `die_map: None`을 추가(`Scene::new` 자동 상속).<br>**V2-B**: `query_viewport_into` 초기화에서 `scene.die_map.clone_from(&self.die_map)`을 수행해 재사용 씬의 `Some → None` 전환 시 잔존 맵을 방지.<br>*(참고: V1-A `tests/phys_v1_compact.rs`에 직접 `PhysicalLayout { ... }` 리터럴을 추가하면 V2.0의 `PhysicalLayout.die_map` 갱신 목록에 포함한다.)* |
| **`Primitive::Symbol`** (`src/scene.rs`) | `pub struct SymbolData` 신설 + `Primitive::Symbol(Box<SymbolData>)`. `SceneItem == 64 B` (`align_of == 8`). | V2/V3 씬 아이템 추가·변환 시 64 B 인라인 크기 혜택 자동 승계. |
| **`PhysCellDef.has_geometry`** (`src/phys/mod.rs`) | `pub(crate) has_geometry: Option<bool>`. bottom-up 로더(GDSII/OASIS/DEF/P&R)는 `Some(draws)` 확정, 공개 생성자의 참조 전용 셀은 `None` → `Walk`가 순회당 1회 지연 메모이제이션. | V2 다이 뷰/LOD 쿼리가 재귀 `draws()` 없이 로드된 칩에서 $O(1)$ 빈 셀 스킵 유지, 직접 생성 DAG에서도 유령 박스 0건. |
| **공개 API 호환성 구분** | **함수 시그니처 불변**: `Scene::visible_items_into`, `LayerLookup::{visible,opacity,z_order}`, `PhysicalLayout::{query_viewport,overview_scene,export_scene}`, `PhysCellDef::{new,new_unindexed,build_index}`, `rasterize_scene`, `GfxSurface::new`, `TerminalCaps` 전부 시그니처 불변.<br>**소스 호환성 변경(명시적 공지)**: `Primitive::Symbol(Box<SymbolData>)` 생성·패턴 매칭, `FrameContext`에 `pub interactive: bool` 추가(외부 전필드 리터럴). | `PhysicalLayout::query_viewport_into`만 신규 공개 메서드로 추가. |

### 1.3 규모 예산 (Size)
*(테스트·벤치마크·문서 제외 새로 쓰거나 수정한 제품 코드 기준 — 트랙별 개별 중단선, 삭제분 상계 금지)*

| 단계 / 트랙 | Core 추정 (`N`) | 3× 중단선 (`3 × N`) | 산정 기준 |
|---|---:|---:|---|
| **V1.0** (계약·레이아웃 고정) | ~95줄 | 285줄 | `scene.rs` `SymbolData`·`Box<SymbolData>`·`Scene::empty()`·`Scene::new(..Self::empty())` (~30) + `render/mod.rs` `FrameContext.interactive` (~4) + `phys/mod.rs` `pub(crate) has_geometry: Option<bool>` (~10) + `phys/gds.rs` `bounded` 제거 (~4) + 제품 7파일 + 테스트 도우미 `geom.rs` `Symbol` 패턴 및 `view.rs` `FrameContext` 갱신 (~47) |
| **Track V1-A** (컴팩트 BVH + 원순서 무재할당 쿼리) | ~110줄 | 330줄 | `phys/mod.rs` `Aabb32`·`floor_f32`/`ceil_f32`·28 B `BvhNode`·`FlatBvh::query`/`query_node` 분리 (~50) + `phys/hier.rs` `Walk` `&mut Vec<SceneItem>`·지연 `draws_cache`·`query_viewport_into`·`export_scene` 배선 및 비메모이제이션 `draws()` 삭제 (~60) |
| **Track V1-B** (`visible_items_into` 고속 정렬) | ~100줄 | 300줄 | `scene.rs` `SceneItem::intersects_aabb` (~30) + `visible_items_into` 1패스 `is_sorted` 단축 + 역전 시 `usize` `z_rank` 수집·인플레이스 오프셋 안정 카운팅 정렬·`copy_from_slice` (~70) |
| **Track V1-C** (렌더 스크래치 + 대화형 Kitty) | ~65줄 | 195줄 | `raster.rs` `rasterize_scene_with_visible` (~15) + `gfx.rs` `visible` 재사용 & `self.compress && !ctx.interactive` (~15) + `pixel.rs` `PixelScratch`·`PenScratch`·`draw_scene`(7인자 유지) + `halfblock.rs`/`braille.rs`/`minimap.rs` (~35) |
| **Track V1-D** (스트리밍 DEF 로더) | ~185줄 | 555줄 | `phys/def_lef.rs` 공용 토큰 경계 스캐너(~35) + `DefStream<R: BufRead>` `fill_buf`/`consume` 증분 프레이밍·세미콜론 없는 `END`/`PROPERTYDEFINITIONS` 블록 처리(~100) + `DefError` 읽기/구문 문맥 분리·`read_def`/`parse_def`/`section` 수명 분리·탑 셀 `assemble` 배선(~50) |
| **Wave V1.2** (TUI 통합 & 게이트) | ~20줄 | 60줄 | `tui/app.rs` `requery()` 분리 필드 차용 `std::mem::replace(..., Scene::empty())` + `query_viewport_into` + `reapply_schematic_overlays` `Scene::empty()` *(테스트·벤치마크 별도)* |

### 1.4 정량 목표 및 완료 조건 (Metrics & Done when)

#### 정량 Before / After 목표표
*(Criterion 기준선: `target/criterion/<그룹>/<ID>/new/estimates.json`의 `median.point_estimate` 실측값; 타입 크기: `rustc 1.99.1` 64비트 실측값)*

| 측정 항목 | Before (v0.2.0 실측) | V1 목표 (검증 방식) |
|---|---|---|
| `size_of::<SceneItem>()` | `112 B` | **`<= 64 B` (정확히 `64 B`, `align_of == 8`, -42.9%)** — `tests/phys_hier_perf.rs` 단언 |
| `size_of::<Primitive>()` | `96 B` | **`<= 48 B` (정확히 `48 B`, -50.0%)** — `tests/phys_hier_perf.rs` 단언 |
| `size_of::<BvhNode>()` | `48 B` | **`<= 28 B` (정확히 `28 B`, -41.7%)** — `src/phys/mod.rs` 단위 테스트 단언 |
| `size_of::<PhysShape>()` / `CellRef` | `56 B` / `96 B` | **`<= 56 B` / `<= 96 B` 유지** — 기존 `tests/phys_hier_perf.rs` 단언 보존 |
| 빈 셀 판정 (`hier.rs`) | 매 `CellRef` 비메모이제이션 DFS (DAG 최악 $O(2^d)$) | **로드된 칩 $O(1)$ `Some(bool)` 조회**; 직접 생성 30단 다이아몬드 빈 DAG **유령 박스 0건** + $O(V+E)$ 메모이제이션 완료 |
| `App::requery()` 씬 벡터 재할당 | 매 줌/팬 미스마다 신규 `Vec<SceneItem>` + `Vec<Layer>` | **캐시 미스 재질의 시 `scene.items`·`scene.layers` 용량 유지** (`as_ptr()`/`capacity()` 보존) + 캐시 히트 시 무교체·세대 유지 |
| `Scene::visible_items_into` 정렬 | 매 프레임 `sort_by_key` ($O(V \log V)$ + `V/2` 버퍼) | **정렬된 씬 1패스 $O(D+N)$ (랭크·카운트 할당 0건)**; 비정렬 씬 $O(D + L \log L + N + V + K)$ 안정 카운팅 정렬(`out` 할당 보존, 비교 0회); `hit_test` 추가 비용 0건 |
| `HalfBlock`/`Braille`/`Gfx` 스크래치 | 프레임마다 `PenScratch`·`GfxSurface.visible` 신규 할당 | **정상 상태 재할당 0회**; Kitty(`compress=true, shm=false`) 3단계 검증(이동 미스 `o=z,` 생략 → 정지 히트 무전송 → 정지 미스 `o=z,` 복원) |
| DEF 로드 텍스트 작업 메모리 | `fs::read_to_string` (DEF 파일 전체 100% 상주) | **`O(64 KiB + 최대 단일 미완성 문장)`** (`BufRead::fill_buf`/`consume`, 64 KiB 초과 단일 `NETS`/`SPECIALNETS` 정상 로드) |
| `phys_100k/flat_query_full` (Criterion) | `0.530375 ms` | 동일 환경 전후 비교 회귀 없음 + 신규 `flat_query_full_into`(버퍼 외부 준비) 실측 |
| `phys_100k/flat_halfblock_120x40` (Criterion) | `0.687530 ms` | 동일 환경 전후 비교 단축 또는 동등 + 신규 `visible_items_into_sorted`/`unsorted` 실측 |
| `phys_100k/flat_raster_480x320` / `1800x1008` | `4.934647 ms` / `13.835300 ms` | 동일 환경 전후 비교 회귀 없음 *(공개 5인자 벤치는 `GfxSurface.visible` 재사용 미경유, 64 B `SceneItem` + 고속 `visible_items_into` 효과 반영)* |
| `def_lef_load/repeated_3k_macros` (Criterion) | `0.888573 ms` | 동일 환경 전후 비교 회귀 없음 |
| `phys_hier_perf` 릴리스 게이트 | `worst < 33.0 ms`, `overview < 33.0 ms`, Linux `VmHWM < 250.0 MB` | 기존 임계값 전부 유지·통과 + 개선 전후 실측 기록 |

#### 완료 조건 (Done when)
1. `size_of::<SceneItem>() <= 64`, `size_of::<Primitive>() <= 48`, `size_of::<BvhNode>() <= 28`, `size_of::<PhysShape>() <= 56`, `size_of::<CellRef>() <= 96`이 테스트로 고정되고, V1.0 선행 커밋 단독으로 `cargo clippy --locked --all-targets -- -D warnings`가 경고 0건으로 통과한다(`Scene::empty` `dead_code` 없음).
2. `FlatBvh`의 `Aabb32` 보수적 외접 반올림(`floor_f32`/`ceil_f32`)이 정확값·서브노멀·`f32::MAX` 초과·비정확 경계값 불변식을 검증하고, 리프 크기(`> 16`)와 참조 트리 임계(`> 64`)를 초과하는 테스트 레이아웃에서 최종 질의 결과가 전수 스캔과 도형 단위 일치함을 검증한다. 30단 다이아몬드 빈 셀 DAG(`top → mid → empty`)에서 방출 아이템 **0건**(유령 박스 0건)으로 즉시 종료함을 검증한다.
3. `PhysicalLayout::query_viewport_into`가 `scene.items` 방출 순서를 변경하지 않은 채 `scene.items`·`scene.layers` 용량을 재사용하고 `query_viewport`와 동일한 결과를 생성하며, `App::requery()`가 `phys`와 `self.left`/`self.right` 분리 필드 차용으로 캐시 미스 시에만 교체·재질의하고 기존 오버레이(`layout_rc → layout_overlays → layout_drc`)·`n`/`N` 선택 순서·세대 갱신 테스트를 모두 통과한다.
4. `Scene::visible_items_into`가 정렬된 입력에서 1패스 즉시 반환하고, 비정렬 입력에서 `usize` `z_rank`(음수 z 공존 시 미등록 `z=0`의 실제 정렬 순위 포함) 기반 안정 카운팅 정렬로 `out.copy_from_slice(&sorted)`를 수행하며, 반전 `Rect`/`Symbol`·빈 경로·일부/전체 NaN 경로·다중 꼭짓점 폴리곤·Y-선행 UTF-8/ASCII 라벨·`> 64`개 고유 z·직접 변이 씬 모두에서 기준 오라클과 동일한 `(z, idx)` 순서를 반환한다.
5. `FrameContext.interactive: bool`(`Default = false`)가 V2/V3 계약과 일치하고, `GfxSurface`가 내부 `rasterize_scene_with_visible`로 `visible`을 재사용하며 `GfxFrameKey`에서 `interactive`를 제외한 3단계 Kitty 테스트(`compress=true, shm=false`: 이동 미스 `a=T` & `!o=z,` → 정지 히트 `!a=T` → 정지 미스 `a=T` & `o=z,`)가 통과한다. `PixelScratch { visible, pen }`으로 `draw_scene` 7인자 이하를 유지하며 `HalfBlockSurface`(채운 폴리곤)와 `BrailleSurface`(채운 Via 마커)에서 반복 렌더 픽셀 동일성과 스크래치 재사용을 검증한다.
6. `src/phys/def_lef.rs`의 `DefStream<R: BufRead>`가 `fill_buf`/`consume` 증분 스캐너로 64 KiB 초과 단일 `NETS`/`SPECIALNETS`, 한 줄 다중 문장, 이스케이프(`\"`/`\\`/`\/`/`\;`)·한글 UTF-8·CRLF 청크 경계 분할, 세미콜론 없는 `END <SECTION>`/`END DESIGN`, `PROPERTYDEFINITIONS` 블록 스킵, 읽기/UTF-8(`cannot read DEF file`) vs 구문(`invalid DEF file`) 오류 문맥 분리, `fixtures/layout/alu_sky130.def`·`fixtures/synopsys/alu_icc2.def` 결과 동등성(이름·배치·넷·도형·내보내기 순서)을 모두 통과한다.
7. `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, `cargo test --release --locked --test phys_hier_perf -- --nocapture`, 동일 환경 전후 Criterion 비교(`cargo bench --bench sililand_bench`)가 통과하고 `Cargo.toml`/`Cargo.lock` 변경 0건, `unsafe_code = "forbid"`가 유지된다.

---

## 2. V1 병렬 실행 구조 & 기술 계약 · 충돌 선행 해소

### 2.1 전수 대조 및 기술 세부 계약

1. **V1.0 계약·레이아웃 고정 (`src/scene.rs`, `src/render/mod.rs`, `src/phys/mod.rs`, `src/phys/gds.rs` 및 호출부)**:
   - **`SceneItem` 112 B → 64 B (`src/scene.rs`)**:
     - `rustc 1.99.1` 64비트 실측: `DesignRef = 12 B`, `Option<DesignRef> = 12 B`, `LayerId = 4 B`, 현재 `Primitive = 96 B` → `SceneItem = 112 B`.
     - 핀 배열만 `Box<SymbolPins>`로 분리하면 `Primitive = 56 B`, `SceneItem = 72 B`로 `<= 64 B` 목표에 미달한다.
     - **`Primitive::Symbol(Box<SymbolData>)` 채택**: `Symbol` 변형이 8 B 포인터가 되어 최대 변형은 `Rect`(42 B)와 `Label`(45 B)이 되고, **`size_of::<Primitive>() == 48 B`**, **`size_of::<SceneItem>() == 64 B`**(`align_of == 8` — 64 B 간격 배치이며 64 B 캐시 라인 경계 정렬을 단정하지 않는다)를 달성한다.
     - 메모리 효과 구분(R3): 104,000개 **인라인 `SceneItem` 원소**는 `11,648,000 B → 6,656,000 B`(-42.9%)로 줄어든다(폴리곤 점 배열·벡터 여유 용량은 별도). 스키매틱 게이트(`Symbol`)당 96 B `SymbolData` 힙 객체 1개와 깊은 복제 비용이 추가된다.
     - 동결 정의 (`src/scene.rs`):
       ```rust
       #[derive(Debug, Clone, PartialEq)]
       pub struct SymbolData {
           pub min: Point,
           pub max: Point,
           pub kind: GateKind,
           pub pin_ys_left: Vec<f64>,
           pub pin_ys_right: Vec<f64>,
           pub stroke: Rgba,
           pub fill: Option<Rgba>,
       }
       // Primitive::Symbol(Box<SymbolData>)
       ```
     - 호출부 전수 갱신 (제품 7파일 + 테스트 도우미 1파일 + 통합 테스트 6파일):
       - `src/`: `src/scene.rs:372-380,399,431`, `src/schematic/mod.rs:747-761`, `src/render/box_tui.rs:245-273`, `src/render/pixel.rs:393-424`, `src/render/raster.rs:104-134`, `src/render/minimap.rs:93-98`, `src/render/geom.rs:363-373`(테스트 도우미), `src/export/svg.rs:73-77,208-239,849-878`. *(참고: `src/pnr/scene.rs`는 `Symbol` 미사용.)*
       - `tests/`: `tests/render_surfaces.rs:93-102,257-270,638-650`, `tests/svg_plotter.rs:21-33`, `tests/schematic_layout.rs:314`, `tests/synopsys_schematic.rs:216,240-244,304-308`, `tests/verilog_fixtures.rs:641-643`, `tests/yosys_netlist.rs:71-82,104`.
   - **`Scene::empty()` 및 `dead_code` 선행 해소 (M1, M11)**:
     - `pub(crate) fn empty() -> Self` 추가(힙 할당 0건): `module_id: ModuleId(0)`, `title: SmolStr::new_static("")`, `layers: Vec::new()`, `items: Vec::new()`, `bounds: Aabb::new(0.0, 0.0, 0.0, 0.0)`, `isotropic_svg: false`.
     - `Scene::new`가 `..Self::empty()`로 위임해 V1.0 첫 커밋부터 사용되게 한다(`empty`에서 `new`를 역호출하지 않는다):
       ```rust
       pub fn new(module_id: ModuleId, title: impl Into<SmolStr>) -> Self {
           Self {
               module_id,
               title: title.into(),
               layers: Layer::default_schematic_layers(),
               ..Self::empty()
           }
       }
       ```
   - **`FrameContext.interactive` (`src/render/mod.rs`, `src/tui/view.rs`, `tests/render_surfaces.rs`)**:
     - `FrameContext`에 `pub interactive: bool` 추가(`Default = false`).
     - 기존 9개 struct 리터럴(`src/tui/view.rs:75,88`, `tests/render_surfaces.rs:999,1003,1027,1031,1066,1070,1133`)은 `interactive`를 생략하고 `..FrameContext::default()`를 추가한다. 모든 필드를 명시하는 새 리터럴에는 `..FrameContext::default()`를 쓰지 않는다(`clippy::needless_update` 방지).
   - **`PhysCellDef.has_geometry: Option<bool>` (M5, `src/phys/mod.rs`, `src/phys/gds.rs`)**:
     - `PhysCellDef`에 `pub(crate) has_geometry: Option<bool>`을 추가한다(비공개 크레이트 가시성으로 외부 공개 API 파괴 0건).
     - `PhysCellDef::assemble(name, shapes, refs, bounded)`는 bottom-up 자식 정보를 전달받으므로 `let has_geometry = Some(local_bbox.is_some());`으로 확정한다(`!shapes.is_empty() || refs.iter().any(|r| bounded(r))`와 동치; 원점 라벨도 `Some(Aabb)`를 반환하므로 점/라벨 포함).
     - 공개 `PhysCellDef::new_unindexed`(및 이를 호출하는 `PhysCellDef::new`)는 자식 슬라이스가 없으므로:
       ```rust
       let mut cell = Self::assemble(name, shapes, refs, |_| true);
       cell.has_geometry = if !cell.shapes.is_empty() {
           Some(true)
       } else if cell.refs.is_empty() {
           Some(false)
       } else {
           None // 참조 전용 셀: Walk가 실제 layout.cells로 1회 해석·메모이제이션
       };
       cell
       ```
       로 설정한다. 이로써 DEF 매크로(항상 외곽 `Rect` 보유 → `Some(true)`), P&R 단일 셀(`refs=[]` → `Some(!shapes.is_empty())`), 빈 단독 셀(`Some(false)`)은 즉시 확정되고, 직접 생성된 `top → mid → empty`의 참조 전용 셀만 `None`으로 남는다.
     - `src/phys/gds.rs:167,185-189`의 `build_physical_layout`(GDSII·OASIS 공용)에서 중복 `bounded: Vec<bool>`을 제거하고 `PhysCellDef::assemble(name, shapes, placed, |r| cells[r.cell_idx].has_geometry == Some(true))`를 호출한다.

2. **Track V1-A 컴팩트 `BvhNode` + 원순서 보존 무재할당 `query_viewport_into` + `has_geometry` 해석 (`src/phys/mod.rs`, `src/phys/hier.rs`)**:
   - **28 B `BvhNode` 및 보수적 외접 변환 (`src/phys/mod.rs:285-374`, R1)**:
     ```rust
     #[derive(Debug, Clone, Copy)]
     struct Aabb32 {
         min_x: f32,
         min_y: f32,
         max_x: f32,
         max_y: f32,
     }

     #[derive(Debug, Clone, Copy)]
     struct BvhNode {
         bbox: Aabb32,    // 16 B
         max_extent: f32, // 4 B
         start: u32,      // 4 B
         count: u32,      // 4 B
     }                    // 합계 28 B (align 4), 기존 48 B 대비 -41.7%
     ```
     - 보수적 외접 반올림(`f32::next_down`/`f32::next_up`, Rust 1.86 안정화):
       ```rust
       #[inline]
       fn floor_f32(x: f64) -> f32 {
           let f = x as f32;
           if f64::from(f) > x { f.next_down() } else { f }
       }
       #[inline]
       fn ceil_f32(x: f64) -> f32 {
           let f = x as f32;
           if f64::from(f) < x { f.next_up() } else { f }
       }
       ```
     - 경계값 검증 표(NaN 제외):

       | 입력 | `floor_f32` | `ceil_f32` |
       |---|---|---|
       | 정확 표현값, `+0.0`, `-0.0`, `±∞` | 원래 값과 부호 유지 | 원래 값과 부호 유지 |
       | `+1e-50` / `-1e-50` | `+0.0` / `-f32::from_bits(1)` | `f32::from_bits(1)` / `-0.0` |
       | 유한 `x > f32::MAX` / `x < -f32::MAX` | `f32::MAX` / `-∞` | `+∞` / `-f32::MAX` |
       | 비정확 유한값 | `x` 이하의 가장 가까운 `f32` | `x` 이상의 가장 가까운 `f32` |

     - `FlatBvh::node` 구축 시 분할 축(`along_x`), 중앙값(`centre`), `max_extent = max(width, height)` 누적은 기존 `boxes: &[Aabb]`(`f64`)를 그대로 유지해 트리 위상을 100% 보존하고, `BvhNode` 기록 시에만 `Aabb32::enclosing(bbox)`와 `ceil_f32(max_extent)`를 저장한다.
     - `FlatBvh::query`는 진입 시 `let view32 = Aabb32::enclosing(view);`를 **1회만** 변환한 뒤 비공개 재귀 도우미 `query_node(&self, root: u32, view32: Aabb32, big: &impl Fn(f64) -> bool, item: &mut impl FnMut(u32))`로 위임한다(닫힌 경계 `<=`/`>=` 교차 + `big(f64::from(n.max_extent))`). 리프에서는 `hier.rs`가 개별 도형·참조의 정확한 `f64` 박스(`s.bbox().intersects(view)`)와 Via/Label 예외를 적용하므로 최종 질의 결과의 거짓 음성(누락)은 **0건**이다.
     - 검증 분리(R1): `BvhNode` 크기 단언(`<= 28 B`)과 `FlatBvh` 직접 후보 포함성·경계값 불변식은 `src/phys/mod.rs` 내부 `#[cfg(test)]`에서 검증하고, `tests/phys_v1_compact.rs`에서는 리프 크기 `LEAF_MAX (16)` 및 참조 트리 임계 `REF_TREE_MIN (64)`를 초과하는 레이아웃으로 공개 `query_viewport`/`query_viewport_into`의 전수 스캔 동등성을 검증한다.
   - **원순서 보존 `query_viewport_into` & `has_geometry` 해석 (`src/phys/hier.rs`, M5, M6, M11)**:
     - 비메모이제이션 재귀 함수 `fn draws(layout: &PhysicalLayout, idx: usize) -> bool` (`hier.rs:520-523`)를 삭제한다.
     - `Walk<'a>`에 `items: &'a mut Vec<SceneItem>`과 `draws_cache: Vec<Option<bool>>`(초기 `Vec::new()`, 0바이트)를 두고 `Walk::cell_draws(&mut self, idx: usize) -> bool`을 구현한다:
       - `if let Some(d) = self.layout.cells[idx].has_geometry { return d; }` (로드된 칩 전체에서 $O(1)$, `draws_cache` 미할당).
       - `None`일 때만 `draws_cache`를 `self.layout.cells.len()`으로 1회 지연 초기화해 재귀 결과를 메모이제이션(같은 순회 내 재방문 $O(1)$, DAG 전체 $O(V+E)$).
     - `Walk::into_scene`을 제거한다. `query_viewport_into`와 `export_scene`이 직접 `Scene`을 준비하고 `&mut scene.items`를 `Walk`에 전달한다(M11).
     - **원순서 보존(M6)**: `Walk::indexed_shapes`의 `index.roots` 순회 순서와 `scene.items` 방출 순서를 변경하지 않는다(`z_orders`, `last_z`, `z_sorted` 상태 및 `roots` 복사·정렬·질의 종료 `sort_by_key` 모두 추가하지 않음).
     - `PhysicalLayout::query_viewport_into(&self, view_world, zoom, max_depth, xprobe, scene: &mut Scene)`:
       - `scene.module_id = ModuleId(0); scene.title.clone_from(&self.title); scene.layers.clone_from(&self.layers); scene.items.clear(); scene.bounds = self.bounds; scene.isotropic_svg = true;`로 기존 `items`·`layers` 용량을 재사용한다. *(참고: `Walk` 내부 `colors`·`ref_tree` `hits` 등 순회 임시 버퍼는 기존과 동일하게 존재한다 — M8.)*
     - 기존 `query_viewport`는 `let mut scene = Scene::empty(); self.query_viewport_into(..., &mut scene); scene`으로 위임한다. `export_scene`은 기존 `local_view = None` 전체 순회와 레이어 필터·방출 순서를 그대로 유지한다.

3. **Track V1-B 고속 `Scene::visible_items_into` (`src/scene.rs`, M7, M8, R2)**:
   - **캐시 필드 무추가 & `LayerLookup` 무오버헤드 원칙**: `Scene` 구조체 크기 증가 0 B, `Scene::layer_lookup()`과 `LayerLookup` 공개 메서드(`visible`, `opacity`, `z_order`)는 그대로 유지해 **`hit_test`와 정렬된 프레임에 `zs` 정렬·랭크 계산 비용을 전가하지 않는다**(M8).
   - **`SceneItem::intersects_aabb(&self, view: Aabb) -> bool` (R2)**:
     - `Rect` / `Symbol(_)`: 기존 `self.bounds().intersects(view)`를 그대로 사용해 뒤집힌 모서리(예: `(12,6)→(2,1)`)의 축별 정규화 의미를 100% 유지한다.
     - `Marker { pos, .. }`: `view.contains(*pos)`.
     - `Label { pos, text, anchor, .. }`: Y축(`pos.y <= view.max_y && pos.y + 1.0 >= view.min_y`)을 먼저 탈락시키고, Y가 교차할 때만 `let len = text.chars().count() as f64;`로 X 구간을 검사한다(`str::is_ascii()` 자체가 바이트 스캔이므로 별도 ASCII 분기를 두지 않는다).
     - `Polygon` / `Polyline`: 빈 `points`는 `Aabb::new(0.0, 0.0, 0.0, 0.0).intersects(view)` 판정. 비어있지 않으면 `first = points[0]`에서 시작해 `view.contains(p)`가 참인 첫 꼭짓점에서 즉시 `true` 반환(화면 내 폴리곤 조기 수락), 아니면 `Aabb::from_point(first)`에 `Aabb::union`과 동일한 규칙으로 누적해 최종 `acc.intersects(view)` 반환(일부/전체 NaN 좌표에서도 `item.bounds().intersects(view)`와 동일).
   - **`visible_items_into` 1패스 단축 + 역전 시에만 `usize` 안정 카운팅 정렬 (M7, M8)**:
     - **Pass 1 (항상 실행)**: `let layers = self.layer_lookup(); out.clear(); let mut prev_z = i32::MIN; let mut is_sorted = true;`로 `self.items`를 1회 순회하며 단일 `let p = layers.props(item.layer);` 조회로 `p.visible && item.intersects_aabb(view)`를 검사한다. 통과 시 `if p.z_order < prev_z { is_sorted = false; } prev_z = p.z_order; out.push((p.z_order, idx));`.
     - **고속 경로 (`is_sorted || out.len() <= 1`)**: 추가 할당·랭크 구축·정렬 없이 즉시 `return layers;` (비용: $O(D + N)$, `D = max_layer_id + 1`).
     - **비정렬 경로 (`!is_sorted`)**:
       1. `layers.0`의 모든 유효 `z_order`와 기본값 `0`(미등록 `LayerId`용)을 모아 정렬·중복 제거한 `zs: Vec<i32>`(길이 `K`)를 만든다. `default_rank: usize = zs.binary_search(&0).unwrap()`로 계산하므로 음수 z가 있어도 미등록 `z=0`이 0번 버킷이 아닌 **실제 정렬 순위**에 배치된다(예: `[-5, 0, 9]` → `default_rank == 1`).
       2. `layers.0`의 각 슬롯(빈칸 포함 — 이미 `z_order == 0` 보유)을 `rank_of_id: Vec<usize>`에 `zs.binary_search(&p.z_order).unwrap()`로 사상한다(**`usize` 사용, `u16` 축소 금지** → 65,536개 초과 고유 z에서도 충돌 0건). 중복 `LayerId`는 기존 `layer_lookup()`의 역순 덮어쓰기(첫 원소 우선)를 그대로 승계한다.
       3. 버킷 빈도 집계(`K <= 64`이면 스택 `[0usize; 64]`, 초과 시 `vec![0usize; K]`로 상한 없음) 후 동일 배열을 제자리 누적합(`offsets`)으로 변환해 별도 오프셋 표를 피한다.
       4. 임시 분산 버퍼 `let mut sorted = vec![(0i32, 0usize); out.len()];`(`16 * V` B 임시 할당)에 `out`을 앞부터 순회하며 `rank = rank_of_id.get(self.items[idx].layer.index()).copied().unwrap_or(default_rank)` 버킷에 기록(`offsets[rank] += 1`)해 동일 `z_order` 내 원본 인덱스 순서를 안정 보존한다.
       5. **`out.copy_from_slice(&sorted);`**로 복사해 반환한다(용량 분기 없이 항상 기존 `out`의 할당·포인터 보존).
       - 비정렬 경로 전체 비용(도형 점/라벨 스캔 제외): **$O(D + L \log L + N + V + K)$** (`D`: 조회 테이블 길이, `L`: 레이어 수, `N`: 전체 아이템, `V`: 가시 아이템, `K`: 고유 `z_order` 수; 비교 0회).

4. **Track V1-C 렌더 스크래치 재사용 & 대화형 Kitty 전송 (`src/render/{raster,gfx,pixel,halfblock,braille,minimap}.rs`, M1, M9, M10, R5)**:
   - **`ratatui-image 12.0.0` 소스 실사 및 `Pixmap` 영구 보관 보류 근거**:
     - `ratatui-image-12.0.0/src/protocol/kitty.rs:52,81-90`와 `sixel.rs:27-33,38-41`은 소유 `DynamicImage`를 소비하고 내부 `image-0.25.10/src/images/dynimage.rs:304-308`에서 `to_rgba8()`로 픽셀 버퍼를 한 번 더 복제한다.
     - 별도 1800×1008(7,257,600 B = 6.92 MiB RGBA) 100회 릴리스 마이크로 실험(Criterion 벤치마크 외 단독 측정): 현재(`Pixmap::new` + `fill` + `pixmap.take()` 래스터→이미지 단계 0-복사 이동) `1.278 ms/frame`, 상주 추가 RSS `0 MiB` vs 영구 `Pixmap` + `pixmap.data().to_vec()` `1.216 ms/frame`(-0.06 ms), 상주 추가 RSS `+6.92 MiB`(Split `+13.84 MiB`).
     - 따라서 `GfxSurface`는 영구 `Pixmap`을 보관하지 않고 `visible: Vec<(i32, usize)>`만 재사용한다.
   - **래스터라이저 단일 내부 경로 (`src/render/raster.rs`, M10)**:
     - `pub(super) fn rasterize_scene_with_visible(scene: &Scene, camera: &Camera, highlight: Option<DesignRef>, area: Rect, font_size: (u16, u16), visible: &mut Vec<(i32, usize)>) -> DynamicImage` 추출(6인자).
     - 공개 `pub fn rasterize_scene(...)`은 로컬 `let mut visible = Vec::new();`로 `rasterize_scene_with_visible`에 위임한다. `GfxSurface::render`도 동일 내부 함수에 `&mut self.visible`을 넘긴다. (V2·V3 확장 계약은 §1.2 준수.)
   - **대화형 Kitty 압축 제어 (`src/render/gfx.rs:146-152`, M9, R5)**:
     - `GfxSurface::render`에서 `let compress = self.compress && !ctx.interactive;`를 `Kitty::new`에 전달한다. (`self.compress`와 `self.shm`은 터미널 역량 응답으로 결정되며 로컬/SSH 자동 감지는 V1에 넣지 않는다.)
     - **`GfxFrameKey`에 `interactive`를 넣지 않는다**: 압축(`o=z,`)과 비압축 모두 무손실 동일 RGBA 픽셀을 전송하므로, 카메라 정지 시 같은 키면 재전송 없이 캐시 히트한다. 압축은 다음 정지 상태의 캐시 미스에서 복원된다.
     - `src/render/gfx.rs` 내부 `#[cfg(test)]` 3단계 검증(`compress = true, shm = false`):
       1. 이동 중 미스(`interactive: true`, `scene_gen: 1`): 버퍼에 `a=T` 포함 & `o=z,` **부재**.
       2. 동일 키 정지(`interactive: false`, 동일 `scene_gen: 1`·카메라): 버퍼에 `a=T` **부재**(캐시 히트, 무재전송).
       3. 정지 상태 미스(`interactive: false`, 카메라 이동 또는 `scene_gen: 2`): 버퍼에 `a=T` **및** `o=z,` 동시 포함(압축 복원).
     - *(SSH 대역폭 계산 정정, R5)*: 1,800×1,008 RGBA는 `7,257,600 B` (6.92 MiB), 비압축 base64 본문은 **`9,676,800 B` (~9.23 MiB)**로 100 Mbps 회선에서 전송만 **~774 ms** 소요된다. V1 TUI는 항상 `interactive: false`를 전달해 기존 동작과 동일하며, V2에서 `interactive: true` 활성화 시 원격 세션 정책을 결정한다.
   - **`PixelScratch` 및 `PenScratch` 재사용 (`src/render/{pixel,halfblock,braille,minimap}.rs`, M1, R5)**:
     - `PenScratch`에 `#[derive(Debug, Default)]` 추가, `Pen<'a, C>`의 `scratch` 필드를 `&'a mut PenScratch`로 변경.
     - `src/render/pixel.rs`에 `#[derive(Debug, Default)] pub(super) struct PixelScratch { pub visible: Vec<(i32, usize)>, pub pen: PenScratch }` 추가.
     - `draw_scene`의 7번째 인자를 `visible: &mut Vec<(i32, usize)>`에서 `scratch: &mut PixelScratch`로 교체해 **인자 수 7개 유지**(`clippy::too_many_arguments` 방지).
     - `HalfBlockSurface`와 `BrailleSurface`의 `visible` 필드를 `scratch: PixelScratch`로 교체(`#[derive(Debug, Default)]` 유지).
     - `src/render/minimap.rs:82-88,129-135`와 `src/render/pixel.rs:454-463`의 직접 `Pen` 생성은 로컬 `let mut scratch = PenScratch::default();`에 대한 `&mut scratch`로 갱신한다.
     - `tests/render_surfaces.rs` 반복 렌더 검증(R5): `HalfBlockSurface`(`FILLS = true`)는 채운 폴리곤/심볼로, `BrailleSurface`(`FILLS = false`)는 **`Pen::fill`을 실제 호출하는 채운 Via `Marker`**를 포함한 씬으로 연속 프레임 픽셀 동일성과 스크래치 재사용을 검증한다.

5. **Track V1-D 스트리밍 DEF 로더 (`src/phys/def_lef.rs`, M2, M3, M4, R4)**:
   - **설계 근거**: `DefBuilder`의 모든 메서드(~530줄: `component`, `pin`, `net`, `via_def`, `blockage`, `row`, `die_area`)를 전수 대조한 결과, `&'a str` 차용은 단일 문장(`Stmt`) 내부에만 국한되며 장기 저장 키 중 `macro_cells: HashMap<&'l str, usize>`는 `&'l LefLibrary`에서 차용한다. 따라서 `Stmt`와 `DefBuilder`는 수정 없이 유지하고 앞단의 입력 프레이밍만 스트리밍화한다.
   - **공용 토큰 경계 규칙 & `DefStream<R: BufRead>` 증분 스캐너 (M2, M3)**:
     - `Lexer::cut`(`def_lef.rs:1046-1085`)과 동일한 토큰/구분자 규칙(ASCII 공백, **토큰 시작 위치의 `#`만** `\n`까지 주석 — `net#0`은 단일 토큰, 인용 밖의 단독 `(`, `)`, `;`, `\` 다음 바이트 이스케이프, `"..."` 따옴표)을 공용 스캔 로직으로 공유한다. *(LEF `load_lef`/`parse_lef`는 기존 `Lexer<'a>` 그대로 유지.)*
     - **`BufRead::fill_buf` / `consume` 증분 프레이밍 (M2)**:
       - `read_line`과 64 KiB 고정 보충 캡 / 8 KiB 압축 임계값을 **사용하지 않는다**.
       - `DefStream<R: BufRead>`는 내부 `BufReader::with_capacity(64 * 1024, file)`(또는 임의 `R: BufRead`)에서 `fill_buf()`로 받은 슬라이스를 증분 스캔하고 소비한 바이트만큼 `consume(n)`한다.
       - 문장/프레임 누적 버퍼 `frame: Vec<u8>`와 청크 경계를 넘는 스캔 상태(`in_quote: bool`, `escaped: bool`, `in_comment: bool`, `at_tok_start: bool`)를 유지해, 64 KiB를 넘는 단일 `NETS`/`SPECIALNETS` 문장도 처음부터 재탐색하지 않고 끝(`;`)까지 증분 누적한다 → 총 스캔 $O(N)$, 작업 메모리 **$O(64\text{ KiB} + \text{최대 단일 미완성 문장})$**.
       - UTF-8 검증은 개별 원시 청크가 아니라 ASCII 경계에서 완결된 프레임(또는 주석/공백 버림 구간) 단위로 수행해 한글 등 다바이트 UTF-8 문자가 청크 경계에 걸려도 절대 깨지지 않는다.
     - **세미콜론 없는 제어 구문 프레이밍 & 수명 스코프 (M3)**:
       1. **제어 위치의 첫 토큰 판별**: 공백·`#` 주석을 건너뛰고 첫 토큰을 읽는다.
       2. **`END` 제어 구문**: 첫 토큰이 `"END"`이면 `;`를 찾지 않고 바로 뒤의 **다음 토큰 1개**까지만 소비한다(예: `END COMPONENTS` 직후 `PINS 4 ;` 보존, `END DESIGN` 뒤 `;`·개행 없음 정상 종료).
       3. **`PROPERTYDEFINITIONS` 블록**: 첫 토큰이 `"PROPERTYDEFINITIONS"`이면 내부 토큰(`DESIGN` 등 속성명 포함)을 스트리밍으로 건너뛰고 `"END"` 바로 뒤에 `"PROPERTYDEFINITIONS"`가 오는 쌍을 소비한 뒤 다음 토큰을 남긴다(`Lexer::skip_block`과 동일 의미).
       4. **일반 문장·섹션 건수·`-` 항목**: 인용·이스케이프·주석 밖의 `;`까지 소비해 1개 문장 프레임(`&str`)으로 반환한다. 같은 줄 연속 구문과 개행 없는 EOF도 동일하게 처리한다.
       5. **로컬 수명 스코프**: 각 프레임(`&str`)마다 로컬 `Lexer<'s>`와 `Stmt<'_, 's>`를 생성하고 `Stmt::drop`이 끝난 뒤에야 `DefStream`을 다음 프레임으로 진행한다. `section`은 `for<'s> FnMut(Stmt<'_, 's>) -> Result<()>`를 받고, `"NETS" | "SPECIALNETS"`는 `let special = tok == "SPECIALNETS";`를 먼저 `bool`로 복사한다.
   - **오류 문맥 분리 & 기존 오류 문자열 보존 (M4, R4)**:
     - 내부 오류를 `DefError::Read(anyhow::Error)`(파일 열기, `fill_buf` I/O, 비-UTF-8 디코딩 오류)와 `DefError::Syntax(anyhow::Error)`(DEF 문법·의미 오류)로 구분해 `read_def` 경계에서 **한 번만** 최상위 문맥을 부여한다:
       - `DefError::Read` → `cannot read DEF file {path}`
       - `DefError::Syntax` → `invalid DEF file {path}`
     - `END DESIGN` 도달 후 파일 잔여 바이트는 파싱 없이 스트리밍으로 UTF-8·I/O 유효성만 검증해 `END DESIGN` 뒤의 깨진 UTF-8이 조용히 통과하지 않도록 한다.
     - 기존 내부 오류 원문 보존: 최상위 토큰 대기 중 EOF → `"the file ends before END DESIGN"`, `word()` 중도 EOF → `"unexpected end of file"`, `Stmt::word()` 중도 종료 → `"unexpected end of statement"`, `UNITS` 검증 → `"UNITS gives {dbu} database units per micron"`. *(참고: `src/phys/flow.rs:792-805,824-830,853-854`는 오류 문구 매칭이 아니라 실패 시 `(path, mtime, len)`을 기록해 파일이 바뀌면 재시도한다.)*
   - `parse_def` 종료 시 탑 셀 생성은 `PhysCellDef::assemble(title.clone(), b.shapes, b.refs, |r| cells[r.cell_idx].has_geometry == Some(true))`로 통일한다.

6. **Wave V1.2 TUI 통합 & 성능/크기 검증 게이트 (`src/tui/app.rs`, `tests/phys_hier_perf.rs`, `benches/sililand_bench.rs`, M1, R6)**:
   - **`src/tui/app.rs` (M1)**:
     - `App::requery()` (`app.rs:725-782`): 기존 `let Some(phys) = &self.layout.phys else { return; };`와 `last_query` 캐시 히트 조기 반환을 그대로 유지해 **캐시 히트 시 `pane.scene`을 절대 교체하지 않는다**.
     - 캐시 미스 시 `self.pane_mut(right)` 호출(E0502 유발) 대신 분리 필드 차용으로 기존 씬을 꺼낸다:
       ```rust
       let pane = if right { &mut self.right } else { &mut self.left };
       let mut scene = std::mem::replace(&mut pane.scene, Scene::empty());
       phys.query_viewport_into(
           area,
           camera.zoom,
           self.layout.max_depth,
           self.layout.xprobe.as_ref(),
           &mut scene,
       );
       ```
     - 이어서 기존 순서를 **한 줄도 바꾸지 않고** 실행한다: `self.layout_rc(&mut scene)` → `self.layout_overlays(&mut scene)` → `self.layout_drc(&mut scene, Some(area))` → `sta.layout_summary` 비교 및 `inspector_cache` 무효화 → `self.put_scene(right, scene)` → `self.layout.last_query = Some((key, area))`.
     - `App::reapply_schematic_overlays` (`app.rs:467`)도 `Scene::new(ModuleId(0), "")` 대신 `Scene::empty()`로 교체해 5개 기본 레이어 낭비 할당을 제거한다.
   - **`tests/phys_hier_perf.rs` (R6)**:
     - `shapes_and_references_stay_small`에 `("SceneItem", size_of::<SceneItem>(), 64)`, `("Primitive", size_of::<Primitive>(), 48)` 단언 추가(기존 `PhysShape <= 56`, `CellRef <= 96` 유지).
     - TUI 통합 테스트(또는 `App::requery()` 직접 검증)에서 실제 캐시 미스를 2회 발생시켜 `items`와 `layers` 두 벡터의 용량·포인터 보존을 확인하고, 별도로 캐시 히트 시 `scene_gen`이 증가하지 않음을 확인한다.
     - 기존 릴리스 게이트(`worst < 33.0 ms`, `overview < 33.0 ms`, Linux `VmHWM < 250.0 MB`) 임계값을 그대로 유지한다.
   - **`benches/sililand_bench.rs` (R6)**:
     - `phys_100k` 그룹에 `flat_query_full_into`(측정 루프 밖에서 `Scene` 버퍼 생성)와 `visible_items_into_sorted` / `visible_items_into_unsorted`(여러 `z_order`가 실제 교차하는 입력 확인) 벤치마크를 추가한다(기존 벤치마크 ID 전부 유지).

---

### 2.2 파일 소유권 표 (Wave V1.1 파일 중복 = ∅)

| 단계 / 트랙 | 브랜치 | 독점 소유 파일 | 읽기 전용 참조 |
|---|---|---|---|
| **V1.0** (선행 고정) | `main` | `src/scene.rs` *(`SymbolData`·`Scene::empty`/`new`)*, `src/render/mod.rs` *(`FrameContext.interactive`)*, `src/phys/mod.rs` *(`PhysCellDef.has_geometry`)*, `src/phys/gds.rs`, `src/schematic/mod.rs`, `src/render/{box_tui,pixel,raster,minimap,geom}.rs`, `src/export/svg.rs`, `src/tui/view.rs`, `tests/{render_surfaces,svg_plotter,schematic_layout,synopsys_schematic,verilog_fixtures,yosys_netlist}.rs` | 전체 코드베이스 |
| **Track V1-A** (BVH + 원순서 쿼리) | `feat/v1-bvh-hier` | `src/phys/mod.rs`, `src/phys/hier.rs`, `tests/phys_v1_compact.rs` | `src/scene.rs`, `src/phys/gds.rs`, `tests/phys_hier_perf.rs` |
| **Track V1-B** (씬 정렬) | `feat/v1-scene-order` | `src/scene.rs`, `tests/scene_v1_order.rs` | `src/phys/{drc,spef}.rs`, `src/sta/overlay.rs`, `src/render/box_tui.rs` |
| **Track V1-C** (렌더 스크래치) | `feat/v1-render-scratch` | `src/render/raster.rs`, `src/render/gfx.rs`, `src/render/pixel.rs`, `src/render/halfblock.rs`, `src/render/braille.rs`, `src/render/minimap.rs`, `tests/render_surfaces.rs` | `src/render/mod.rs`, `src/scene.rs`, `src/render/box_tui.rs` |
| **Track V1-D** (DEF 스트리밍) | `feat/v1-def-stream` | `src/phys/def_lef.rs`, `tests/phys_def_stream.rs` | `src/phys/mod.rs`, `tests/phys_def_xprobe.rs`, `tests/def_icc2.rs` |
| **Wave V1.2** (통합·게이트) | `main` | `src/tui/app.rs`, `tests/phys_hier_perf.rs`, `benches/sililand_bench.rs` | 전 트랙 병합 결과 |

*(Wave V1.1 쓰기 파일: 3 + 2 + 7 + 2 = 14개 전부 고유, 6쌍 교집합 = ∅. 각 트랙은 V1.0 기준 위에서 단독 빌드·`clippy -D warnings`·`cargo test --locked` 통과가 보장된다.)*

> **워커 위생 규칙 (전 단계 필수)**: 모든 Orchestrator와 트랙 워커는 작업 디렉터리·임시 경로·worktree 어디서도 **`rm -rf`를 절대 실행하지 않는다 (NEVER run `rm -rf`)**. 임시 파일 테스트는 기존 패턴(`std::env::temp_dir()` + 고유 파일명 + 개별 `std::fs::remove_file`)으로 정리하고, 브랜치·worktree 정리는 지정된 `git` 명령만 사용한다.

---

### 2.3 3단계 실행 흐름

```text
[V1.0 계약·레이아웃 고정 (main, Orchestrator)]
  - src/scene.rs: SymbolData + Primitive::Symbol(Box<SymbolData>) (SceneItem 112B -> 64B),
                  Scene::empty() + Scene::new(..Self::empty()) (dead_code 0건)
  - src/render/mod.rs: FrameContext.interactive: bool (Default = false)
  - src/phys/mod.rs & gds.rs: PhysCellDef.has_geometry: pub(crate) Option<bool>
                              (assemble=Some(draws), new_unindexed 참조 전용=None), gds.rs bounded 제거
  - 전 호출부 Symbol 패턴 갱신 + 기존 9곳 FrameContext `..FrameContext::default()` 적용
  - 게이트(fmt / clippy --locked --all-targets -D warnings / test --locked / bench --no-run) 통과 후 분기
        │
        ├──▶ [Wave V1.1 / Track V1-A] feat/v1-bvh-hier      (src/phys/{mod,hier}.rs, tests/phys_v1_compact.rs)
        ├──▶ [Wave V1.1 / Track V1-B] feat/v1-scene-order   (src/scene.rs, tests/scene_v1_order.rs)
        ├──▶ [Wave V1.1 / Track V1-C] feat/v1-render-scratch (src/render/{raster,gfx,pixel,halfblock,braille,minimap}.rs, tests/render_surfaces.rs)
        └──▶ [Wave V1.1 / Track V1-D] feat/v1-def-stream    (src/phys/def_lef.rs, tests/phys_def_stream.rs)
        │
        ▼ (4개 브랜치 main 순차 병합 + cargo test --locked 통과)
[Wave V1.2 TUI 통합 & 성능/벤치마크 게이트 (main, Orchestrator)]
  - src/tui/app.rs: App::requery() 분리 필드 차용 + Scene::empty() + query_viewport_into
                    (캐시 히트 무교체, 오버레이·세대 순서 보존), reapply_schematic_overlays Scene::empty()
  - tests/phys_hier_perf.rs: SceneItem <= 64 / Primitive <= 48 단언 + requery 미스 용량 재사용·히트 세대 검증
  - benches/sililand_bench.rs: flat_query_full_into + visible_items_into_sorted/unsorted 추가
  - 최종 게이트: fmt + clippy(--locked --all-targets -D warnings) + test(--locked)
                + release phys_hier_perf + 동일 환경 Criterion 전후 비교
```

---

## 3. 가드·과설계 감사 반영 (Added Guards & Left Out)

### Added Guards

| Guard | 일상적 사용에서 도달하는 조건 | 사용자가 보는 결과 |
|---|---|---|
| `PhysCellDef.has_geometry: Option<bool>` + `Walk` 지연 `draws_cache` (`phys/mod.rs`, `phys/hier.rs`) | 로드된 칩의 빈 셀 또는 공개 API로 직접 조립한 `top → mid → empty` 계층 줌·축소 | 로드된 칩은 $O(1)$으로 빈 셀을 건너뛰고, 직접 생성 계층에서도 유령 박스 0건으로 빠르게 렌더됨 |
| `Aabb32` 외접 반올림(`floor_f32`/`ceil_f32` `next_down`/`next_up`) (`phys/mod.rs`) | `f32`로 정확히 표현되지 않는 좌표(예: 0.001 μm 그리드·대형 칩 모서리)에 걸친 뷰포트 확대·팬 | 노드 박스가 항상 실제 `f64` 도형과 최대 반경을 포함해 줌·팬 경계에서 도형이 사라지지 않음 |
| `Scene::visible_items_into` `is_sorted` 단축 + 역전 시 `usize` `z_rank`(기본 `z=0` 실제 순위 포함) 및 `K > 64` 힙 폴백 (`scene.rs`) | 멀티레이어 물리·P&R·스키매틱·오버레이 직접 변이·미등록 `LayerId`·65개 이상 레이어 PDK 씬 렌더 | 정렬된 씬은 추가 할당 없이 즉시 그려지고, 비정렬·음수 z·임의 레이어 수 씬도 정확한 z·인덱스 순서로 패닉 없이 렌더됨 |
| `DefStream` `DefError::{Read, Syntax}` 문맥 분리, `END DESIGN` 후 잔여 UTF-8 검증, `END`/`PROPERTYDEFINITIONS` 프레이밍 (`phys/def_lef.rs`) | Flow가 쓰는 중인 불완전 DEF, 깨진 UTF-8 DEF, 64 KiB 초과 단일 `NETS`/`SPECIALNETS` DEF 로드 | 열기/읽기/UTF-8 실패는 `cannot read DEF file`, 구문·절단 실패는 `invalid DEF file`로 정확히 구분되고 대형·연속 문장 DEF가 정상 로드됨 |

### Left Out, and the Result

- **`Walk`/`query_viewport_into` 내 물리 아이템 z-order 사전 정렬 (`Walk.z_orders`/`last_z`/`z_sorted`, `roots` 복사·정렬, 질의 종료 `sort_by_key`)**: 사전 정렬 시 `n`/`N` 선택 순서와 `apply_layout_rc_overlay` 겹침 색 순서가 바뀌므로 제거했다. `query_viewport_into`는 기존 방출 순서를 보존하고 그리기 순서는 `visible_items_into`가 선형 안정 카운팅 정렬로 처리한다.
- **`LayerLookup` 내 무조건 `z_rank` 전처리**: 매 호출(`hit_test`·이미 정렬된 프레임 포함)에 $O(L \log L)$ 비용을 전가하므로 제거하고, `visible_items_into`에서 z 역전이 감지된 경우에만 `z_rank`를 계산한다.
- **`visible_items_into`의 `out.capacity()` 분기 교체 (`*out = sorted`)**: 분산 시점의 `out`은 이미 길이 `V`를 담고 있으므로 항상 `out.copy_from_slice(&sorted)`만 수행해 원래 할당·포인터를 유지한다.
- **`DefStream`의 `read_line` 행 버퍼링 및 8 KiB 재충전/64 KiB 보충 상한 규칙**: 64 KiB 초과 단일 문장 정지와 한 줄 다중 문장 RAM 폭증을 없애기 위해 제거하고 `BufRead::fill_buf`/`consume` 증분 스캐너로 대체했다.
- **`DefStream` 구문 오류 시 EOF까지 후행 읽기 선행 검사**: 스트리밍 중 만난 첫 구문 오류에서 즉시 `invalid DEF file`을 반환한다(`END DESIGN`까지 정상 파싱된 뒤의 잔여 바이트만 UTF-8/I/O 검증).
- **`GfxSurface` 내 영구 `Pixmap` 보관 + `pixmap.data().to_vec()`**: `ratatui-image 12.0.0`의 `Kitty::new`/`Sixel::new`가 소유 `DynamicImage`를 요구하고 내부에서 `to_rgba8()`로 다시 복제하므로, 영구 `Pixmap`은 ~0.06 ms 개선에 비해 팬당 6.92 MiB(Split 13.84 MiB) 상주 RSS를 늘린다. 대신 `GfxSurface`는 `visible`만 재사용하고 `pixmap.take()`로 이동한다.
- **`Primitive::Symbol` 핀 배열만 박싱 및 `Primitive::Label` 박싱**: 핀 배열만 박싱하면 `SceneItem`이 `72 B`로 목표에 미달하고, `Box<SymbolData>`만으로 `64 B`에 도달하므로 `Label` 박싱은 추가 힙 할당만 만들 뿐 크기 이득이 없다.
- **`Scene` 내부 캐시 필드(`OnceLock`/`RefCell`)**: 공개 `scene.items`/`scene.layers`를 직접 변이하는 경로와 스테일 충돌을 피하고 `Scene` 크기를 유지하기 위해 생략했다.
- **`load_lef` / `parse_lef` 스트리밍화**: LEF는 작고 중첩 `END <name>` 구문을 가지므로 대형 파일이 발생하는 DEF만 스트리밍화한다.
- **`GfxSurface` 내 `SSH_CONNECTION` 자동 감지 및 `TerminalCaps` 확장**: V1 TUI는 항상 `interactive: false`를 전달하므로 기존 동작이 유지되며, V2에서 원격 세션 정책을 명시적으로 결정한다.
- **`DefStream` 문장 길이 거부 및 임의 용량 축소 상한**: 초대형 단일 `NETS`도 끝까지 읽을 수 있으며 `parse_def` 반환 직후(`build_index` 전) 버퍼가 해제된다.

### For the Owner (설계 확인·제안 사항)

1. **`GfxSurface` `Pixmap` 재사용의 근본 제약 (`ratatui-image-12.0.0/src/protocol/kitty.rs:52,81-90`, `sixel.rs:27-33,38-41`)**: `Pixmap`을 0.051 ms 수준으로 재사용하려면 `DynamicImage` 소유권/복제 없이 `&[u8]` RGBA 슬라이스를 직접 인코더에 넘겨야 한다. V1은 신규 의존성 0건과 메모리 절감을 우선해 `visible` 재사용 + `pixmap.take()`를 선택했다.
2. **V2에서 `FrameContext.interactive = true` 활성화 시 원격 세션 정책 (`src/render/gfx.rs:146-152`, `src/render/mod.rs:114-140`)**: 1,800×1,008 비압축 base64 본문은 `9,676,800 B`(~9.23 MiB, 100 Mbps에서 전송만 ~774 ms)다. V2에서 `pane_animating`으로 `interactive: true`를 켤 때 SSH 등 원격 비-SHM 세션에서는 zlib 압축을 유지하거나 해상도 축소를 우선하는 적용 범위를 명시하고 전송 시간을 비교할 것을 권장한다.
3. **공개 API 소스 호환성 변경 안내 (`src/lib.rs:4-7`)**: `Primitive::Symbol(Box<SymbolData>)` 및 `FrameContext.interactive` 추가는 외부 크레이트 소비자의 패턴 매칭·전필드 리터럴에 소스 호환성 변경이 발생한다(공개 함수 시그니처는 모두 보존). 릴리스 노트에 명시한다.

---

## 4. 트랙별 워커 Brief

### Brief V1.0 — Orchestrator (`main`, Wave V1.1 분기 전 선행 1커밋)
```text
Goal: Freeze Phase V1 cross-cutting contracts with zero Clippy warnings by boxing `Primitive::Symbol(Box<SymbolData>)` (`SceneItem` 112 B -> 64 B), adding `Scene::empty()` wired into `Scene::new(..Self::empty())`, adding `FrameContext.interactive: bool` (`Default = false`), and adding `pub(crate) has_geometry: Option<bool>` on `PhysCellDef` wired in `gds.rs`.
Size: core about 95 product code lines (excluding test call-site mechanical updates); stop and report if new/rewritten product code exceeds 285 lines
Don't: leave `Scene::empty()` unused (causes `dead_code` under `-D warnings`); put `..FrameContext::default()` on any literal that already specifies all fields (`clippy::needless_update`); expose `has_geometry` as `pub bool` (public `PhysCellDef::new` cannot know child geometry for ref-only cells); box `Primitive::Label` or pin arrays alone; add any Cargo dependency or `unsafe`; modify `FlatBvh`, `Scene::visible_items_into`, `def_lef.rs`, or `tui/app.rs`; NEVER run `rm -rf`
Done when:
  - `src/scene.rs` defines `pub struct SymbolData` and `Primitive::Symbol(Box<SymbolData>)`, updates `SceneItem::{try_bounds, hits}`, adds `pub(crate) fn empty() -> Self` (zero allocations) and updates `Scene::new` to delegate trailing fields via `..Self::empty()`, and all `Primitive::Symbol` sites across `src/` (7 product files + `src/render/geom.rs` test helper) and `tests/` (6 files) compile with identical behavior.
  - `src/render/mod.rs` adds `pub interactive: bool` (`Default = false`) to `FrameContext`, and the 9 existing struct literals omitting `interactive` (`src/tui/view.rs:75,88`, `tests/render_surfaces.rs:999,1003,1027,1031,1066,1070,1133`) include `..FrameContext::default()`.
  - `src/phys/mod.rs` adds `pub(crate) has_geometry: Option<bool>` on `PhysCellDef`: `assemble` sets `Some(local_bbox.is_some())`, while `new_unindexed` sets `Some(true)` if `!shapes.is_empty()`, `Some(false)` if `refs.is_empty()`, and `None` if `shapes.is_empty() && !refs.is_empty()`. `src/phys/gds.rs` drops `bounded: Vec<bool>` and passes `|r| cells[r.cell_idx].has_geometry == Some(true)` to `assemble`.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, and `cargo bench --no-run` pass.
Objections: one section in the report, with file:line evidence
```

### Brief V1-A — Track V1-A (`feat/v1-bvh-hier`, 컴팩트 28 B `BvhNode` + 원순서 무재할당 `query_viewport_into` + `has_geometry`)
```text
Goal: Compact `BvhNode` in `src/phys/mod.rs` from 48 B to 28 B using conservative `f32` bounds (`floor_f32`/`ceil_f32` via `next_down`/`next_up`) with exact final query parity, replace unmemoized recursive `draws()` in `src/phys/hier.rs` with `has_geometry` O(1) fast path + per-walk lazy memoization for `None` cells, and add `PhysicalLayout::query_viewport_into` reusing `Scene` `items`/`layers` capacity while preserving exact `scene.items` emission order.
Size: core about 110 product code lines; stop and report if new/rewritten product code exceeds 330 lines
Don't: sort or reorder `ShapeIndex.roots` or `scene.items` by `z_order` (breaks `n`/`N` cycling and RC overlap order); add `Walk.z_orders`/`last_z`/`z_sorted` state; expose `BvhNode` or `Aabb32` as `pub`; alter BVH split topology or `max_extent` accumulation (`f64` during build, `ceil_f32` only on node store); leave `Walk::into_scene` ownership transfer; edit any file outside `src/phys/mod.rs`, `src/phys/hier.rs`, and `tests/phys_v1_compact.rs`; NEVER run `rm -rf`
Done when:
  - `src/phys/mod.rs` replaces `BvhNode`'s `f64` `Aabb` + `f64 max_extent` with `Aabb32` (`4 x f32`) + `f32 max_extent` using `floor_f32`/`ceil_f32`, converts `view` once via `Aabb32::enclosing(view)` in `FlatBvh::query` before recursing into `query_node`, and verifies `size_of::<BvhNode>() <= 28`, boundary/subnormal/overflow rounding invariants, and direct `FlatBvh` candidate inclusion in `#[cfg(test)]`.
  - `src/phys/hier.rs` deletes recursive `draws(layout, idx)` and adds `Walk::cell_draws(&mut self, idx)` (O(1) on `Some(bool)` with zero allocation, lazy `draws_cache` memoization on `None`), writes directly into `items: &'a mut Vec<SceneItem>` (removing `Walk::into_scene`), adds `pub fn query_viewport_into(&self, view_world: Aabb, zoom: f64, max_depth: Option<usize>, xprobe: Option<&CrossProbeMap>, scene: &mut Scene)` resetting all `Scene` fields while reusing `items`/`layers` capacity and preserving original emission order, and delegates `query_viewport` to `query_viewport_into` on `Scene::empty()`.
  - `tests/phys_v1_compact.rs` verifies final exact shape parity against brute-force scan across sub-ULP `f32` boundary rectangles and LOD extents (with `> 16` shapes and `> 64` refs exercising internal BVH nodes), verifies 0 emitted items (zero ghost boxes) on a 30-level diamond `top -> mid -> empty` DAG constructed via `PhysCellDef::new`, and verifies `query_viewport_into` `items`/`layers` capacity reuse and exact emission-order equivalence with `query_viewport`.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked` pass.
Objections: one section in the report, with file:line evidence
```

### Brief V1-B — Track V1-B (`feat/v1-scene-order`, `Scene::visible_items_into` 1패스 단축 + `usize` 안정 카운팅 정렬)
```text
Goal: Eliminate per-frame O(V log V) `sort_by_key` and redundant polygon/label work in `Scene::visible_items_into` (`src/scene.rs`) using a 1-pass `is_sorted` fast path (zero extra rank/count work or allocation), a lazy `usize`-rank stable counting sort only when a z-inversion occurs, and exact-semantics `intersects_aabb`, without adding cached fields to `Scene` or slowing down `hit_test`.
Size: core about 100 product code lines; stop and report if new/rewritten product code exceeds 300 lines
Don't: compute `z_rank` inside `Scene::layer_lookup()` (adds overhead to `hit_test` and already-sorted frames); truncate `z_rank` to `u16` (must be `usize`); hardcode default/unlisted `z=0` to rank `0` (must map to its true rank among negative/positive layers, including internal holes in `LayerLookup`); replace `Rect`/`Symbol` bounds with unnormalized 4-field compares (breaks reversed rects); add an `is_ascii()` branch for labels; swap `*out = sorted` (use `out.copy_from_slice(&sorted)` to keep `out`'s allocation); add cached fields (`OnceLock`/`RefCell`) to `Scene`; edit any file outside `src/scene.rs` and `tests/scene_v1_order.rs`; NEVER run `rm -rf`
Done when:
  - `SceneItem::intersects_aabb(&self, view: Aabb) -> bool` reuses `self.bounds().intersects(view)` for `Rect`/`Symbol`, uses `view.contains(*pos)` for `Marker`, checks Y before `text.chars().count()` for `Label`, and short-circuits non-empty `Polygon`/`Polyline` on the first vertex inside `view` while matching `item.bounds().intersects(view)` on empty paths, crossings, and partial/all-NaN coordinates.
  - `Scene::visible_items_into` runs Pass 1 (`visible && intersects_aabb` + `prev_z` starting at `i32::MIN` tracking `is_sorted`) and returns immediately when `is_sorted || out.len() <= 1`; only when `!is_sorted`, builds sorted unique `zs` (including `0`), maps `layers.0` (preserving first-wins duplicate-id precedence and default rank for holes/out-of-range) to `usize` ranks, counts in `[0usize; 64]` (or `Vec` when `K > 64`), converts counts in-place to offsets, stably scatters into `sorted`, and writes back via `out.copy_from_slice(&sorted)`.
  - `tests/scene_v1_order.rs` (using public `Scene::new`) tests exact `(z, idx)` parity against a reference `sort_by_key` + `bounds().intersects()` oracle for sorted, reverse-sorted, interleaved, equal-`z_order`, unlisted-layer (`z=0` with negative and positive layers, plus internal `LayerId` holes), duplicate-`LayerId`, `> 64` distinct `z_order`s, direct `scene.items`/`scene.layers` mutation between calls, `out` pointer/capacity preservation on unsorted frames, reversed `Rect`/`Symbol`, empty/multi-vertex/NaN polygons, and multi-byte UTF-8/ASCII labels.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked` pass.
Objections: one section in the report, with file:line evidence
```

### Brief V1-C — Track V1-C (`feat/v1-render-scratch`, 렌더 스크래치 재사용 & 대화형 Kitty 전송)
```text
Goal: Reuse `visible: Vec<(i32, usize)>` in `GfxSurface` via a single internal `rasterize_scene_with_visible`, skip Kitty CPU zlib compression when `ctx.interactive == true` (`compress = self.compress && !ctx.interactive`) without putting `interactive` in `GfxFrameKey`, and reuse `PixelScratch { visible, pen }` in `HalfBlockSurface` and `BrailleSurface` while keeping `draw_scene` at <= 7 arguments.
Size: core about 65 product code lines; stop and report if new/rewritten product code exceeds 195 lines
Don't: add an 8th parameter to `draw_scene` (`clippy::too_many_arguments`); put `interactive` in `GfxFrameKey`; store a persistent `Pixmap` in `GfxSurface`; change `rasterize_scene`, `GfxSurface::new`, or `TerminalCaps` public signatures; add `SSH_CONNECTION` checks in V1; put `..FrameContext::default()` on a literal that specifies all fields (`clippy::needless_update`); edit files outside `src/render/{raster,gfx,pixel,halfblock,braille,minimap}.rs` and `tests/render_surfaces.rs`; NEVER run `rm -rf`
Done when:
  - `src/render/raster.rs` extracts `pub(super) fn rasterize_scene_with_visible(..., visible: &mut Vec<(i32, usize)>) -> DynamicImage` and `pub fn rasterize_scene(...)` delegates to it with a local `Vec::new()`.
  - `src/render/gfx.rs` stores `visible: Vec<(i32, usize)>` on `GfxSurface`, calls `rasterize_scene_with_visible`, passes `compress = self.compress && !ctx.interactive` to `Kitty::new` while keeping `interactive` out of `GfxFrameKey`, and verifies in `#[cfg(test)]` with `compress = true, shm = false` the 3-step sequence: (1) interactive miss has `a=T` and no `o=z,`, (2) settled same-key hit has no `a=T`, (3) settled miss (changed camera or `scene_gen`) has both `a=T` and `o=z,`.
  - `src/render/pixel.rs` derives `Debug` on `PenScratch`, changes `Pen.scratch` to `&'a mut PenScratch`, introduces `pub(super) struct PixelScratch { pub visible: Vec<(i32, usize)>, pub pen: PenScratch }` (`#[derive(Debug, Default)]`), and updates `draw_scene` to take `scratch: &mut PixelScratch` (7 arguments total); `HalfBlockSurface` and `BrailleSurface` store `scratch: PixelScratch`; `minimap.rs:82-88,129-135` and `pixel.rs:454-463` borrow a local `PenScratch::default()` (`&mut scratch`).
  - `tests/render_surfaces.rs` verifies pixel-identical repeated renders on `HalfBlockSurface` (filled polygons/symbols) and `BrailleSurface` (including a filled Via `Marker` so `Pen::fill`/`PenScratch` actually executes), plus repeated `GfxSurface` renders across frames.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked` pass.
Objections: one section in the report, with file:line evidence
```

### Brief V1-D — Track V1-D (`feat/v1-def-stream`, 스트리밍 DEF 로더)
```text
Goal: Replace `fs::read_to_string` in `src/phys/def_lef.rs::read_def` with a `BufRead::fill_buf`/`consume` incremental-scanning `DefStream<R: BufRead>` (64 KiB `BufReader`) feeding local per-statement `Lexer`/`Stmt` and untouched `DefBuilder` methods, preserving exact semicolon-less `END`/block framing and `cannot read DEF file` vs `invalid DEF file` error separation, and assemble the DEF top cell via `PhysCellDef::assemble(..., |r| cells[r.cell_idx].has_geometry == Some(true))`.
Size: core about 185 product code lines; stop and report if new/rewritten product code exceeds 555 lines
Don't: use `read_line` or a fixed 64 KiB refill cap / 8 KiB compaction rule (stalls on >64 KiB single `NETS`/`SPECIALNETS` statements or buffers huge single-line DEFs); rescan long statements from byte 0 on each chunk; rewrite `DefBuilder` semantic methods or `Stmt`; stream `load_lef`/`parse_lef`; merge I/O/UTF-8 read errors into `"invalid DEF file"`; drop UTF-8 validation of trailing bytes after `END DESIGN`; add arbitrary statement-size caps or shrink thresholds; add `tempfile` to `Cargo.toml`; edit any file outside `src/phys/def_lef.rs` and `tests/phys_def_stream.rs`; NEVER run `rm -rf`
Done when:
  - `src/phys/def_lef.rs` shares the token-boundary scanning rules between `Lexer::cut` and `DefStream` (whitespace, token-start `#` comments only so `net#0` stays one token, standalone `(` `)` `;`, `\` escapes, single/multi-line `"..."` strings).
  - `DefStream<R: BufRead>` frames statements incrementally via `fill_buf`/`consume` with `O(64 KiB + largest incomplete statement)` working memory: `;`-terminated normal/count/`-` statements, semicolon-less control `END` consuming exactly 1 following token (`END COMPONENTS`, `END DESIGN`), `PROPERTYDEFINITIONS ... END PROPERTYDEFINITIONS` skipping inner `DESIGN` tokens, consecutive statements on one line, and EOF without trailing newline.
  - Each statement frame constructs a scoped local `Lexer`/`Stmt` (dropped before advancing `DefStream`); `section` uses a HRTB callback (`for<'s> FnMut(Stmt<'_, 's>) -> Result<()>`); `let special = tok == "SPECIALNETS";` is copied before framing; `macro_cells` keeps borrowing `&'l LefLibrary`; top cell uses `PhysCellDef::assemble(..., |r| cells[r.cell_idx].has_geometry == Some(true))`.
  - `read_def` separates read/UTF-8 failures (including trailing bytes after `END DESIGN` -> `"cannot read DEF file {path}"`) from syntax failures (`"invalid DEF file {path}"`) and preserves `"the file ends before END DESIGN"`, `"unexpected end of file"`, and `"unexpected end of statement"`.
  - Internal `#[cfg(test)]` (with tiny-chunk `BufRead` mocks) and `tests/phys_def_stream.rs` (using `std::env::temp_dir()` + individual `remove_file`) verify: >64 KiB single `SPECIALNETS` statements, single-line multi-statement DEFs, chunk splits inside `\"`/`\\`/`\/`/`\;`, multi-byte UTF-8 (Korean), and `\r\n`, `#` comments containing `;`/`"`, mid-token `#`, `END <SECTION>` followed by next section, `END DESIGN` without trailing newline, `PROPERTYDEFINITIONS` across chunks, read/UTF-8 vs syntax error context separation (both mid-file and trailing after `END DESIGN`), and exact name/placement/net/shape/export-order equivalence on `fixtures/layout/alu_sky130.def` and `fixtures/synopsys/alu_icc2.def`.
  - All existing DEF/Flow tests (`tests/phys_def_xprobe.rs`, `tests/def_icc2.rs`, `tests/flow_runner.rs`, `tests/asic_learning_lab.rs`), `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked` pass.
Objections: one section in the report, with file:line evidence
```

### Brief Wave V1.2 — Orchestrator (`main`, Wave V1.1 전 트랙 병합 후)
```text
Goal: Wire `App::requery()` in `src/tui/app.rs` to reuse `pane.scene` via disjoint field borrow + `Scene::empty()` + `PhysicalLayout::query_viewport_into` (never swapping on cache hit), add `SceneItem <= 64` / `Primitive <= 48` size assertions and `requery()` miss capacity-reuse + hit generation checks in `tests/phys_hier_perf.rs`, add `flat_query_full_into` and `visible_items_into_{sorted,unsorted}` benchmarks in `benches/sililand_bench.rs`, and run the full release & benchmark gate.
Size: core about 20 product code lines in `src/tui/app.rs` (excluding tests and benchmarks); stop and report if new/rewritten product code exceeds 60 lines
Don't: call `self.pane_mut(right)` while `phys = &self.layout.phys` is borrowed (E0502) or re-lookup `phys` with `.unwrap()`; swap `pane.scene` on a `last_query` cache hit; change `App::requery()` overlay/inspector/generation order (`layout_rc -> layout_overlays -> layout_drc -> sta.layout_summary/inspector_cache -> put_scene -> last_query`); weaken any existing threshold in `tests/phys_hier_perf.rs`; rename or remove existing Criterion benchmark IDs; modify `Cargo.toml` or `Cargo.lock`; NEVER run `rm -rf`
Done when:
  - `src/tui/app.rs::requery()` keeps `let Some(phys) = &self.layout.phys`, returns early on `last_query` hit without swapping, borrows `let pane = if right { &mut self.right } else { &mut self.left };`, swaps `pane.scene` with `Scene::empty()`, calls `phys.query_viewport_into(...)`, runs RC -> STA -> DRC overlays and `sta.layout_summary`/`inspector_cache` check in existing order, and restores via `self.put_scene(right, scene)` + `self.layout.last_query = Some((key, area))`; `reapply_schematic_overlays` also swaps with `Scene::empty()`.
  - `tests/phys_hier_perf.rs` asserts `size_of::<SceneItem>() <= 64`, `size_of::<Primitive>() <= 48`, `size_of::<PhysShape>() <= 56`, `size_of::<CellRef>() <= 96`, verifies `App::requery()` preserves both `scene.items` and `scene.layers` capacity across two real cache misses, and verifies `scene_gen` does not bump on a cache hit.
  - `benches/sililand_bench.rs` adds `phys_100k/flat_query_full_into` (buffer allocated outside `b.iter`) and `visible_items_into_sorted` / `visible_items_into_unsorted` (genuinely interleaved z-orders) alongside all existing benchmarks.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, `cargo test --release --locked --test phys_hier_perf -- --nocapture`, and same-machine Criterion before/after comparison pass with numbers reported.
Objections: one section in the report, with file:line evidence
```

---

## 5. v2.0 개정 이력 (`docs/REVIEW_V1.md` 전수 반영 매트릭스)

| 검토 항목 | 핵심 변경 내용 (v1.0 → v2.0) | 반영 위치 |
|---|---|---|
| **M1** | V1.0 `Scene::new`가 `..Self::empty()` 호출(`dead_code` 해소); V1-C `PixelScratch { visible, pen }` 도입으로 `draw_scene` 7인자 유지(`too_many_arguments` 회피) + `minimap.rs`/`pixel.rs` 직접 생성 갱신; V1.2 `let pane = if right { &mut self.right } else { &mut self.left }` 분리 필드 차용(E0502·`unwrap` 제거, 캐시 히트 무교체) | §1.1, §1.2, §2.1 #1/#4/#6, Brief V1.0/V1-C/V1.2 |
| **M2** | `DefStream`에서 `read_line` 및 64 KiB 보충 상한·8 KiB 압축 규칙 제거 → `BufRead::fill_buf`/`consume` 증분 스캐너(`O(64 KiB + 최대 미완성 문장)`, 64 KiB 초과 단일 `NETS`/`SPECIALNETS` 정상 처리, O(N²) 재탐색 제거) | §1.1 #4, §1.4, §2.1 #5, §3, Brief V1-D |
| **M3** | 세미콜론 없는 제어 `END`(다음 1토큰 소비)·`PROPERTYDEFINITIONS ... END PROPERTYDEFINITIONS` 블록 스킵·연속 구문/개행 없는 EOF 프레이밍 명시; 문장별 로컬 `Lexer`/`Stmt` 수명 스코프·HRTB `section`·`special` 선복사·`Lexer::cut` 규칙 공용화 명시(`Stmt`·`DefBuilder` 무수정) | §1.1 #4, §2.1 #5, Brief V1-D |
| **M4** | `DefError::{Read, Syntax}`로 `read_def` 경계에서 `cannot read DEF file`(열기/읽기/UTF-8 + `END DESIGN` 후 잔여 UTF-8 검증) vs `invalid DEF file` 문맥 1회 분리; 내부 오류 원문 3종 및 Flow 재시도 방식 명시 | §1.1 #4, §2.1 #5, §3, Brief V1-D |
| **M5** | `PhysCellDef.has_geometry`를 `pub(crate) Option<bool>`로 변경: bottom-up 로더(GDS/OASIS/DEF/P&R)는 `Some(draws)` $O(1)$ 확정, 공개 생성자 참조 전용 셀만 `None` → `Walk` 지연 `draws_cache` 메모이제이션(유령 박스 0건) | §1.1 #1, §1.2, §2.1 #1/#2, §3, Brief V1.0/V1-A |
| **M6** | `query_viewport_into`의 `ShapeIndex.roots`·`scene.items` z-order 사전 정렬 완전 제거(`Walk.z_orders`/`last_z`/`z_sorted` 삭제), `n`/`N` 선택 순서 및 `apply_layout_rc_overlay` 겹침 색 순서 보존, 그리기 z-정렬은 `visible_items_into`로 단일화 | §1.1 #2, §1.4, §2.1 #2, §3, Brief V1-A |
| **M7** | `z_rank`를 `usize`로 확장(`u16` 축소 제거), 음수 z 공존 시 미등록 `z=0`이 0번 버킷이 아닌 `zs.binary_search(&0)` 실제 순위(`default_rank`)로 사상(조회 테이블 내부 빈칸 포함) | §1.1 #2, §2.1 #3, §3, Brief V1-B |
| **M8** | `LayerLookup`에 랭크 전처리 미추가(`hit_test`·정렬 프레임 0오버헤드); 역전 시에만 랭크·카운팅 정렬 실행 및 `out.copy_from_slice(&sorted)`로 용량 분기 제거·할당 보존; 비용(`O(D+N)` / `O(D+L log L+N+V+K)`)과 임시 버퍼 범위 정직 기술; `DefStream z_ranks` 오기 수정 | §1.1 #2, §1.4, §2.1 #2/#3, §3, Brief V1-B |
| **M9** | V1–V3 전 단계에서 `GfxFrameKey`로부터 `interactive` 제외 동결; `compress=true, shm=false` 3단계 Kitty 테스트(이동 미스 → 정지 히트 → 정지 미스) 명시; `FrameContext` `clippy::needless_update` 주의 명시 | §1.2, §1.4, §2.1 #1/#4, Brief V1.0/V1-C |
| **M10** | `rasterize_scene`(5인자), V2 `rasterize_scene_with_context`(6인자), `GfxSurface::render`가 단일 내부 `pub(super) fn rasterize_scene_with_visible`를 공유하고 V2-C(`ctx`)·V3-B(`LabelPlacer`)로 확장하는 교차 계약 동결 | §1.1 #3, §1.2, §2.1 #4, Brief V1-C |
| **M11** | `Walk::into_scene` 제거 및 `&mut scene.items` 직접 기록 명시; V2.0 `Scene::empty()` `die_map: None` 상속 및 V2-B `query_viewport_into` `scene.die_map.clone_from(&self.die_map)` 계약 고정 | §1.2, §2.1 #1/#2, Brief V1-A |
| **R1–R6 & 규모·가드 감사** | `floor_f32`/`ceil_f32` 검증 표 & `FlatBvh::query`/`query_node` 분리(R1); 반전 `Rect`/`Symbol`·NaN·Y-선행 라벨(`is_ascii` O(1) 오기 삭제)(R2); `align_of == 8`·인라인 원소 절감·공개 API 변경 공지·P&R 오기 제거(R3); 청크 분할 경계 테스트·`tempfile` 미추가 명시(R4); 9,676,800 B / ~774 ms 정정·Braille 채운 Via 마커 테스트(R5); Criterion 정밀 중앙값·전후 동일 환경 비교·`App::requery` 미스/히트 검증·빈 DAG 0-박스 우선 검증(R6); Track V1-A/C/D Core 현실화(110/65/185) 및 Brief 중단선 문구 통일 | 전 절 및 §3–§4 |
