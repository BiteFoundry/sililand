# `sililand` Phase V2 구현 계획서 (v2.0)

본 문서는 Phase S4(`0.2.0`) 및 **Phase V1 병합본** 이후 수행하는 **Phase V2 (부드러운 카메라 전환 · 줌 적응형 선 두께 및 외곽선 감쇄 · 광학 무지갯빛 실리콘 다이 뷰)** 병렬 실행 계획서다.  
v2.0은 `docs/REVIEW_V2.md`의 **필수 수정 11건(#1–#11), 보완 권고 5건(#1–#5), 가드·과설계 감사 결과**와 동결된 **V1↔V2↔V3 교차 계약**을 전면 반영한 실행 확정판이다.

제품 방향은 **터미널에서도 현대적 IC 뷰어 수준의 시각적 품격과 즉각적 조작감을 제공하는 ASIC/EDA 시각화 도구**다 — *"팬·줌·점프가 60fps 마감 주기로 미끄러지듯 이어지고, 축소 시 네온 와이어프레임 떡짐 대신 실리콘 다이 현미경 사진 같은 광학 무지갯빛 질감으로 매크로·표준셀·배선 채널·파워 그리드가 한눈에 읽히며, 확대하거나 레이어를 필터링하면 개별 배선과 셀 CAD 레이어로 정확하게 전환되기"*.

- **기준 커밋**: `main` (S1–S4 `0.2.0` + **Phase V1 병합본**, Rust Edition 2024, `[lints.rust] unsafe_code = "forbid"`)
- **신규 런타임 의존성**: **0건** (`Cargo.toml`·`Cargo.lock` 무변경, 순수 Rust 표준 라이브러리 + 기존 `tiny-skia` / `ratatui` / `image` 활용, `unsafe_code = "forbid"` 유지)

---

## 1. V2 목표 / V1–V2–V3 교차 계약 / 규모 예산 / 완료 조건 (Done when)

### 1.1 목표 (Goal)
1. **부드러운 카메라 전환 엔진 (`src/tui/{app,input,ruler,mod,view,modals}.rs`)**:
   - `pane.camera`를 **즉시 반영되는 권위(authoritative) 목표 및 히스토리 카메라**로 유지해 `z`/`Z` 이력, `f`, `c`, `(`, `)`, `/` 및 기존 헤드리스 테스트를 그대로 보존한다.
   - `PaneState.display_camera` + `App.smooth_camera`(기본 `false`, `run_app`에서 `set_smooth_camera(true)` 활성화, 테스트에서 `advance_camera(dt)`로 결정론적 구동)와 단일 조회 메서드 `App::render_camera(right)`를 도입한다.
   - 렌더링, 마우스 클릭 `hit_test` 및 허용치 분모, `n`/`N` 화면 범위, `ruler.rs`의 `Enter` 측정에 모두 `render_camera(right)`를 사용해 이동 중에도 화면에 보이는 도형과 입력 좌표가 일치하게 한다.
   - 프레임레이트 독립 지수 감속(`tau = 0.055s`), **로그 공간 줌 보간**, **표시 카메라 기준 앵커 재고정 휠/키 줌**(`exp_m1` 공식, `ln_r == 0.0` 순수 팬 분기), 표시 위치 기준 1:1 드래그를 구현한다.
   - `event_loop`가 `CAMERA_FRAME.saturating_sub(last_anim.elapsed())` 마감 기한과 P&R/Flow/watch 잔여 시간의 최솟값으로 60fps 틱을 구동하고, 수렴 즉시 카메라 타이머를 해제해 유휴 CPU 0%로 복귀한다.
   - V1의 `FrameContext.interactive = pane_animating(right)`과 `requery()` **줌 LOD 히스테리시스(`[0.65×, 1.60×]`)**를 연결하고, 모든 스냅·수렴 경로 직후 정확한 `QueryKey` 검사를 실행한다.
2. **줌 적응형 선 두께, 외곽선 감쇄, 박선 보존 및 오버레이 분리 (`src/render/{raster,pixel,halfblock,braille,gfx}.rs`)**:
   - 물리 채움 도형(`item.layer.is_physical() && fill.is_some() && tone != Tone::Bright`)의 투영 최소 변이 `raster.rs`에서 `< 2.0 px`(`HalfBlock`에서 `< 1.2 dots`)이면 1px 외곽선을 제거하고 `2.0..6.0 px`(`1.2..3.6 dots`) 구간에서 선형 페이드인한다.
   - 외곽선 감쇄 중 가느다란 물리 배선(`0.1 µm` `Rect` 및 GDS/OASIS 리본 `Polygon`)의 서브픽셀/서브도트 채움이 0으로 반올림·누락될 때는 `raster.rs`와 `HalfBlockSurface` 양쪽에서 내부 색의 최소 1px/1-dot 저알파 흔적을 중심선/원래 경로에 남겨 배선이 사라지지 않게 한다.
   - `raster.rs`의 줌 비례 선폭 조정은 회로도 `LayerId::BUSES`, `LayerId::WIRES`, `Primitive::Symbol` 외곽에만 한정한다(P&R 레이어·`is_overlay()` 제외). `zoom == 1.0`에서는 기존 출력과 일치하고, 1-bit 배선은 `zoom > 1.0`에서 연속적으로 굵어지며 `HalfBlock` 2-dot 버스는 무변경이다.
   - `raster.rs`·`pixel.rs`에서 `is_overlay()` 아이템(STA/Clock/RC/DRC)을 선택 `Tone::Dim`에서 제외해 셀을 선택한 상태에서도 분석 오버레이가 고유 RGB와 원래 알파(RC 210, DRC 채움 64/96)를 유지한다.
3. **광학 무지갯빛 실리콘 다이 뷰 (`src/phys/{die_map,mod,gds,def_lef,hier}.rs`, `src/scene.rs`, `src/render/*`, `src/tui/*`)**:
   - 칩당 고정 해상도(긴 축 최대 `256`, 타일 버퍼 `<= 256×256×4 B = 262,144 B`)의 **`DieMap`**을 indexed 로드(GDSII·OASIS·DEF) 시 구축해 `Arc<DieMap>`으로 `Scene.die_map`에 제로-카피 공유한다.
   - 투영 크기·배열 피치 기준의 계층 누적(20×20 등 채널 분해 가능 배열 구조 보존, 조밀 대형 배열은 역격자 기반 O(타일) 점유율 스플랫, `u64` 축 곱셈, 굽은 폴리곤 실면적 가중, 합성 변환 이방성, 단일 Beer-Lambert 정규화)과 깊은 실리콘 기판(`#0d111a`)·`density` 기반 박막 간섭/회절 셰이더 + 렌더러 다이 베벨을 구현한다.
   - Auto 광학 다이 뷰는 (a) `die_map.is_some()`, (b) 씬의 모든 물리 레이어가 `visible && opacity == 255`, (c) `max_depth.is_none()`, (d) 레이아웃 팬 표면이 `HalfBlock | Kitty | Sixel`일 때만 활성화된다. 레이어 숨김/불투명도 변경/깊이 제한/Box·Braille 전환 시 유령 금속이나 잘못된 `[Die]` 배지 없이 즉시 정확한 CAD를 표시하고 원복 시 자동 복귀한다.
   - TUI **`D` 키 토글**(`DieViewMode::{Auto, Cad}`), 상단바 배지(` ─ [Die]` / ` ─ [CAD]`), `modals.rs::HELP` 항목, `FrameContext.die_view: bool` 및 `GfxFrameKey.die_view` 캐시 무효화를 완결한다.

### 1.2 V1–V2–V3 및 기존 S1–S4 동결 교차 계약

| 항목 | V1 / S1–S4 동결 계약 | V2 적용 상세 & V3 정합 |
|---|---|---|
| **`FrameContext`** (`src/render/mod.rs`) | S4: `{ scene_gen: u64, obscured: bool }` → V1: `+ pub interactive: bool` (`..FrameContext::default()` 적용 완료) | V2.0이 `+ pub die_view: bool` (`Default = false`) 1필드만 추가한다. V3.0은 이후 `+ pub label_mode: LabelMode`만 추가한다. `App::render`는 좌/우 `render_camera(right)`와 `FrameContext { scene_gen, obscured, interactive: pane_animating(right), die_view: pane_optical_active(right) }`를 먼저 값으로 계산한 뒤 `surface.render`에 넘긴다. |
| **`GfxFrameKey`** (`src/render/gfx.rs`) | V1 고정: `scene_gen`, `camera`, `highlight`, `area`, `font_size` — **`interactive`는 절대 키에 넣지 않는다** (전송 인코딩만 달라 픽셀 동일 → 정지 프레임 캐시 적중 유지) | V2-C가 **`die_view: bool` 1필드만** 추가한다(이후 V3-B가 `label_mode`만 추가). `scene_gen == 0`, 가림 중 미스·복귀, Sixel 원점 마크, Kitty `stale_ids` 삭제를 그대로 유지한다. |
| **래스터 호출 체인 & 스크래치 재사용** (`src/render/{raster,gfx,pixel}.rs`) | V1-C: `pub(crate) fn rasterize_scene_with_visible(..., visible: &mut Vec<(i32, usize)>)`, `GfxSurface`가 `&mut self.visible` 재사용; `pixel.rs::draw_scene` `<= 7`인자(`PixelScratch` 묶음) | **V2.0**: V1의 `rasterize_scene_with_visible` 시그니처를 그대로 유지해 **`gfx.rs`를 수정하지 않는다**. 공개 5인자 `rasterize_scene` → 공개 6인자 `rasterize_scene_with_context(..., _ctx: FrameContext)` → `rasterize_scene_with_visible`로 연결한다.<br>**V2-C**(`raster.rs`+`gfx.rs` 동시 소유): 단일 내부 본문 `rasterize_scene_with_visible`에 `ctx: FrameContext`를 추가해 공개 5인자, 공개 6인자, `GfxSurface::render(..., ctx, &mut self.visible)` 모두가 **하나의 본문**을 공유한다(V3도 이 본문을 확장). `pixel.rs::draw_scene`은 V1 `PixelScratch` + `ctx: FrameContext`로 `<= 7`인자를 유지한다. |
| **씬 생성·재사용 경로** (`src/scene.rs`, `src/phys/{mod,hier}.rs`) | V1: `Scene::empty()` 도입(`Scene::new`가 `..Self::empty()` 상속), `PhysicalLayout::query_viewport_into(..., scene: &mut Scene)`로 TUI 재질의 재사용, `size_of::<SceneItem>() <= 64`, `size_of::<Primitive>() <= 48`, `PhysShape <= 56`, `CellRef <= 96`, `Scene: PartialEq` | **V2.0**: `PhysicalLayout`과 `Scene`에 `pub die_map: Option<Arc<DieMap>>` 추가(`Scene::empty()`에서 `None` → `Scene::new()` 자동 상속; `PhysicalLayout` 리터럴 전수 — 기존 5곳 + V1-A 신규 테스트 리터럴 포함 — 에 `die_map: None`).<br>**V2-B**: `query_viewport_into`의 씬 초기화 지점에서 매 호출마다 `scene.die_map = if max_depth.is_none() { self.die_map.clone() } else { None };`을 수행해 `Some(A) → Some(B) → None`을 깨끗이 덮어쓴다(`export_scene`은 `die_map: None` 유지, `export_svg`는 `die_map` 미사용). |
| **권위 카메라 vs 표시 카메라** (`src/tui/{app,input,ruler,view}.rs`) | 헤드리스 테스트, `CameraHistory`, `f`/`c`/`(`/`)`/`/`가 `pane.camera`를 목표·이력으로 사용 | `pane.camera`는 목표 및 히스토리 유지(`smooth_camera` 기본 `false`). 렌더링(`view.rs`), 클릭 `hit_test`·허용치 분모, `n`/`N` 화면 범위(`input.rs`), `Enter` 자 측정(`ruler.rs`)은 모두 `App::render_camera(right)`를 사용한다. |
| **`needs_tick()` / `tick_interval()`** (`src/tui/{mod,pnr_session,flow_session}.rs`) | P&R `SPEEDS_MS`(250/120/60/30/15ms)·수신 33ms, Flow 100ms, watch 200ms 및 `restarted` 첫 프레임 리셋 | 카메라 60fps는 `event_loop`의 전용 `last_anim` 시계와 `App::camera_animating()`으로 분리해 마감 잔여 시간의 최솟값만 대기한다. |
| **`QueryKey` & `overlay_gen`** (`src/tui/app.rs:65`) | `(right, zoom_bits, max_depth, overview_gen, overlay_gen)` | 5-튜플 전체 유지. `pane_animating(right)`일 때만 마지막 **실제 조회 줌**(`f64::from_bits(k.1)`) 대비 `[0.65×, 1.60×]` 히스테리시스 + `inside(area)` 적용. 정지·스냅 시 정확한 `k == key` 검사로 복귀(`bump_overlay()`는 `last_query`를 비우므로 `)` DRC 점프는 항상 씬을 재구축). |
| **TUI 키바인딩 & `HELP`** (`src/tui/{input,modals}.rs`) | S1 `P`, S2 `t`/`{`/`}`/`x`, S3 `w`, S4 `V`/`(`/`)` (39행) | 미사용 대문자 `D`(비반복, `layout_shown()`일 때 동작) 추가. `HELP`는 `("( / )", ...)` 바로 다음·`("e", ...)` 앞에 1행 삽입(40행). V3가 `D`와 `e` 사이에 `T`를 삽입하므로 테스트는 영구 인접 대신 상대 순서 `"( / )" < "D" < "e"`를 검증한다. |

### 1.3 규모 예산 (Size)
*(테스트·문서 제외 새로 쓰거나 수정한 제품 코드 기준 — 트랙별 개별 중단선, 삭제분 상계 금지. `3 × N`은 중단선이며 배정량이 아니다.)*

| 단계 / 트랙 | Core 추정 (`N`) | 3× 중단선 (`3 × N`) | 산정 기준 |
|---|---:|---:|---|
| **V2.0** (공용 계약 고정) | ~85줄 | 255줄 | `phys/die_map.rs` 타입·`die_blend`·스텁 (~48) + `phys/mod.rs`·`scene.rs` `Arc<DieMap>` 필드 (~12) + `PhysicalLayout` 리터럴 `die_map: None` (~7) + `render/{mod,raster}.rs` `FrameContext.die_view`·`rasterize_scene_with_context` (~18) |
| **Track V2-A** (부드러운 카메라·입력·`D` 토글) | ~235줄 | 705줄 | `tui/app.rs` `DieViewMode`·`display_camera`·`step_display`·독립 양창 진행·스냅/정밀 `requery`·히스테리시스·`pane_optical_active`·`toggle_die_view` (~135) + `tui/mod.rs` 마감 기반 60fps `event_loop` (~40) + `tui/{input,ruler}.rs` 표시 카메라 클릭/선택/자·앵커 재고정 휠·1:1 드래그·`D` 키 (~32) + `tui/{view,modals}.rs` 배지·HELP·`render_camera`/`FrameContext` 배선 (~28) |
| **Track V2-B** (`DieMap` 빌더 & 실리콘 셰이더) | ~340줄 | 1,020줄 | `phys/die_map.rs` `LayerId` z-가중치·3상태 `Memo` 순환 안전 선형 요약·합성 변환 이방성·투영 크기/피치 분해 및 역격자 O(타일) 스플랫·굽은 폴리곤 실면적 가중·단일 Beer-Lambert 정규화·`density` 혼합 이중선형 박막 간섭/회절 셰이더 (~325) + `gds.rs`/`def_lef.rs`/`hier.rs` 배선 (~15) |
| **Track V2-C** (적응형 선 두께·박선 보존·광학 렌더) | ~260줄 | 780줄 | `render/raster.rs` 단일 `rasterize_scene_with_visible(ctx)`·광학 배경/베벨/CAD 감쇄·물리 외곽선 감쇄·박선 1px 리본/중심선 보존·회로도 전용 줌 선폭(연속 1× 램프)·오버레이 dim 분리 (~135) + `render/{pixel,halfblock,braille}.rs` `draw_scene` `<= 7`인자·HalfBlock 광학 배경/베벨·외곽선 감쇄·박선 1-dot 보존·오버레이 dim 분리 (~110) + `render/gfx.rs` `GfxFrameKey.die_view`·`&mut self.visible` 유지·원격 SSH 압축 유지 (~15) |
| **Wave V2.2** (통합·E2E·릴리스 검증·문서) | ~20줄 | 60줄 | 병합 후 최소 통합 정합 전용 *(E2E 테스트 `tests/v2_visual_e2e.rs` 및 `README.md` 별도)* |

### 1.4 완료 조건 (Done when)
1. **부드러운 카메라·입력 일치·60fps 마감 루프**:
   - `App::new*`/`blank` 기본 `smooth_camera == false`로 기존 전체 테스트 통과.
   - `set_smooth_camera(true)` + `advance_camera(dt)`에서 양쪽 활성 창 독립 진행(단락 없음), 로그 공간 줌 + `exp_m1` 팬(`ln_r == 0.0`만 `β = α`), 휠·`+`/`-` 연타 및 커서 이동 후 휠 재고정 시 앵커 오차 `< 1e-6` 셀, 표시 카메라 기준 클릭 `hit_test`·`n`/`N`·`ruler.rs` `Enter` 측정·1:1 드래그, 수렴·비활성화·구조 변경·리사이즈 스냅 직후 정확한 `requery()` 키 검사, 애니메이션 중 히스테리시스(`[0.65×, 1.60×]`, `inside(area)` 우선) 재사용, 마감 기반 `event_loop`와 수렴 후 카메라 타이머 해제(유휴 시 블로킹 대기)가 검증된다.
2. **줌 적응형 선 두께 · 박선 보존 · 오버레이 분리**:
   - `raster.rs`와 `HalfBlockSurface`에서 물리 채움 도형의 `< 2px` / `< 1.2 dots` 외곽선 제거 및 `2..6px` / `1.2..3.6 dots` 선형 페이드가 동작한다.
   - 가느다란 물리 `Rect` 및 직선/꺾인 리본 `Polygon`(가로·세로·반도트 이동·`Auto`/`Cad`)이 외곽선 감쇄 시에도 최소 1px/1-dot 내부 색 흔적으로 배경과 구별된다.
   - `raster.rs` 가변 선폭은 `LayerId::BUSES`, `LayerId::WIRES`, `Primitive::Symbol` 외곽에만 적용되며 `zoom == 1.0`은 기존과 동일하고 1-bit 배선은 `zoom > 1.0`에서 급변 없이 연속 상승한다. `HalfBlock` 2-dot 버스와 `Braille` 윤곽은 무변경이다.
   - 선택(`highlight.is_some()`) 중에도 `is_overlay()`(STA/Clock/RC/DRC)는 `Tone::Dim`으로 어두워지지 않으며 원래 알파(RC 210, DRC 채움 64/96)를 유지한다.
3. **광학 실리콘 다이 뷰 · 필터 정확성 · `D` 토글**:
   - indexed GDSII(`sample_chip.gds`)·DEF(`alu_icc2.def`)·OASIS(`alu_top.oas`)·104k flat/20×20 `AREF`·`1000×1000` 조밀 `AREF`에서 `<= 256×256` `DieMap`(타일 버퍼 `<= 262,144 B`)이 생성되고 `query_viewport_into`가 `max_depth.is_none()`일 때 `Arc::ptr_eq` 공유, `max_depth.is_some()` 또는 미보유 시 `None` 덮어쓰기(`Some(A) → Some(B) → None`)를 수행한다.
   - 20×20 배열의 배선 채널 구조, 합성 변환 회전/반사 이방성, `density` 기판 혼합, 40-dot `HalfBlock`에서도 보이는 다이 베벨, `die_blend: 1.0 → 0.0` 크로스페이드가 검증된다.
   - Auto 광학 뷰는 `die_map.is_some()` ∧ 모든 물리층 `visible && opacity == 255` ∧ `max_depth.is_none()` ∧ 표면 ∈ `{HalfBlock, Kitty, Sixel}`일 때만 활성된다. 레이어 숨김/불투명도 변경/`<` 깊이 제한/`g`로 `Box`·`Braille` 전환 시 즉시 정확한 CAD를 보이고 `[Die]` 배지를 숨기며, 조건 복원 시 자동 복귀한다.
   - `D` 토글(`Auto ↔ Cad`) 시 상단바 배지(` ─ [Die]` / ` ─ [CAD]`), 상태바, `GfxSurface` 캐시 무효화(`GfxFrameKey.die_view`만 추가, `interactive` 미포함, 원격 SSH 압축 유지)가 검증된다.
4. **회귀 · 릴리스 광학 성능 · 안전 게이트**:
   - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, `cargo test --release --locked --test phys_hier_perf`, `cargo test --release --locked --test phys_die_map --test v2_visual_e2e`, `cargo bench --no-run`(컴파일 검사)이 모두 통과하고, 신규 런타임 의존성 0건 및 `unsafe_code = "forbid"`가 유지된다.

---

## 2. V2 병렬 실행 구조 & 기술 계약 · 충돌 선행 해소

### 2.1 전수 대조 및 기술 세부 계약

#### 1. V2.0 공용 계약 고정 (`src/phys/{die_map,mod,gds,def_lef}.rs`, `src/pnr/def_export.rs`, `src/scene.rs`, `src/render/{mod,raster}.rs`, `tests/{phys_hier_perf,phys_v1_compact}.rs`)
- **`src/phys/die_map.rs` (신규, 동결 공개 계약)**:
  ```rust
  use ratatui::layout::Rect;
  use crate::phys::PhysicalLayout;
  use crate::scene::{Aabb, Camera, Rgba};

  /// Maximum tile count along the longer die axis (`256 * 256 * 4 B = 262,144 B` tile payload cap).
  pub const DIE_MAP_MAX_DIM: u16 = 256;

  /// Optical properties of one silicon die tile.
  #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
  pub struct DieTile {
      /// Total metal/poly/active coverage density (`0` = bare silicon, `255` = saturated).
      pub density: u8,
      /// Height-weighted metal stack level (`0` = lower poly/M1, `255` = top metal).
      pub stack_height: u8,
      /// Horizontal (`+127`) vs vertical (`-127`) routing anisotropy (`0` = isotropic).
      pub anisotropy: i8,
      /// Fine-feature diffraction grating strength (`0..=255`).
      pub grating: u8,
  }

  /// Compact fixed-resolution optical density & diffraction map of a physical die.
  #[derive(Debug, Clone, PartialEq)]
  pub struct DieMap {
      /// Die bounds in screen-world coordinates (`+Y` down, matching `PhysicalLayout.bounds`).
      pub bounds: Aabb,
      pub width: u16,
      pub height: u16,
      /// Row-major `width * height` tiles (`row = 0` maps to `bounds.min_y`).
      pub tiles: Vec<DieTile>,
  }
  ```
  *(가드 감사 반영: 제품 소비자가 없는 `typical_feature_um` 필드와 `DieMap::shade_world` 이중 API는 동결 전 제거한다.)*
  - **`pub fn die_blend(bounds: Aabb, camera: &Camera, area: Rect) -> f32`** (V2.0에서 최종 구현 고정 — Track V2-A 배지, Track V2-C 렌더러, 이후 V3 라벨 억제가 공유):
    - `area.is_empty()`이면 `0.0` 반환(빈 캔버스에서 그리지 않음).
    - `cw = f64::from(area.width).max(1.0)`, `ch = f64::from(area.height).max(1.0)`.
    - `ratio = (bounds.width() * camera.zoom / cw).max(bounds.height() * camera.zoom / ch)`.
    - `t = ((ratio - 1.4) / (4.5 - 1.4)).clamp(0.0, 1.0) as f32`, Hermite smoothstep `1.0 - t * t * (3.0 - 2.0 * t)` 반환.
    - **수치 특성**: 줌 한도에 걸리지 않는 `fit_to` 비율은 `1 / 1.1 ≈ 0.909`다. 따라서 `100%` 광학(`1.0`) 구간은 `fit`의 `1.54×`까지(`ratio <= 1.4`), 순수 CAD(`0.0`) 구간은 `fit`의 `4.95×`부터(`ratio >= 4.5`) 시작한다(최단 경로 기준 휠 12회 또는 `+` 8회).
  - **`DieMap::build(_layout: &PhysicalLayout) -> Option<Self>`**: V2.0에서는 `None` 스텁(Track V2-B가 본 구현으로 교체).
  - **`DieMap::shade_uv(&self, u: f32, v: f32) -> Rgba`**: V2.0에서는 기판 색(`#0d111a`) + `density` 비례 임시 음영을 반환해 Track V2-C가 V2-B 완료 전에도 배경 합성·CAD 감쇄·`D` 캐시 무효화를 독립 검증하게 한다(Track V2-B가 최종 박막 간섭/회절 셰이더로 교체).
- **`src/phys/mod.rs`**: `pub mod die_map;`, `pub use die_map::{DIE_MAP_MAX_DIM, DieMap, DieTile, die_blend};`, `PhysicalLayout`에 `pub die_map: Option<Arc<DieMap>>` 추가 + `pub fn build_die_map(&mut self) { self.die_map = DieMap::build(self).map(Arc::new); }` 헬퍼.
- **모든 `PhysicalLayout` 리터럴 정합**: `git grep "PhysicalLayout {"`로 전수 확인해 `src/phys/gds.rs`, `src/phys/def_lef.rs`, `src/pnr/def_export.rs`, `tests/phys_hier_perf.rs`(2곳) 및 **V1-A가 추가한 `tests/phys_v1_compact.rs` 등의 모든 테스트 리터럴**에 `die_map: None` 초기화.
- **`src/scene.rs`**: `Scene`에 `pub die_map: Option<Arc<DieMap>>` 추가. V1의 **`Scene::empty()`**에서 `die_map: None` 초기화(`Scene::new()`는 V1에서 `..Self::empty()`로 상속하므로 두 생성자 모두 자동 `None`).
- **`src/render/mod.rs` & `src/render/raster.rs`**:
  - `FrameContext`에 `pub die_view: bool` 추가(`#[derive(Default)]` → `false`). V1.0이 이미 `src/tui/view.rs`와 `tests/render_surfaces.rs`의 모든 `FrameContext` 리터럴에 `..FrameContext::default()`를 적용했으므로 중복 편집하지 않는다(혹시 누락된 리터럴만 정합).
  - `src/render/mod.rs`에서 `rasterize_scene_with_context` 재노출.
  - **`src/render/raster.rs` (V1 스크래치 보존 & `gfx.rs` 무수정 원칙)**:
    - V1의 `pub(crate) fn rasterize_scene_with_visible(..., visible: &mut Vec<(i32, usize)>) -> DynamicImage` 시그니처는 **V2.0에서 건드리지 않아 `src/render/gfx.rs`를 100% 무수정 유지**한다.
    - 신규 공개 6인자 `pub fn rasterize_scene_with_context(scene, camera, highlight, area, font_size, _ctx: FrameContext) -> DynamicImage`를 추가해 `rasterize_scene_with_visible(..., &mut Vec::new())`를 호출한다(`_ctx` 명명으로 `-D warnings` 통과).
    - 기존 공개 5인자 `pub fn rasterize_scene(...)`는 시그니처를 100% 보존하고 `rasterize_scene_with_context(..., FrameContext { die_view: true, ..FrameContext::default() })`로 위임한다(API 주석에 "직접 5인자 호출은 Auto 광학 기본, `FrameContext::default()`는 `die_view: false`"를 명시).

#### 2. Track V2-A 부드러운 카메라 · 표시 좌표 입력/자 · 60fps 마감 루프 · `D` 토글 (`src/tui/{app,input,ruler,mod,view,modals}.rs`, `tests/tui_smooth_camera.rs`)
- **권위 목표 카메라 vs 표시 카메라 (`src/tui/app.rs`)**:
  - `PaneState`에 `display_camera: Camera` 추가(`PaneState::new`에서 `Camera::default()`). 별도 공개 `PaneState::display_camera()`는 두지 않고(꺼졌을 때 낡은 값 노출 방지), `App::render_camera(&self, right: bool) -> Camera`를 유일한 공개 접근자로 제공한다(`if self.smooth_camera { self.pane(right).display_camera } else { self.pane(right).camera }`). 내부 헬퍼 `snap_display(&mut self)`와 `camera_differs(&self) -> bool`만 둔다.
  - `App`에 `smooth_camera: bool` 추가(**`App::blank` 기본값 `false`** → 기존 헤드리스 테스트 0% 간섭).
  - 공개 API:
    - `pub fn set_smooth_camera(&mut self, enabled: bool)`: `self.smooth_camera = enabled;` 후 양쪽 팬 `snap_display()`, 그리고 레이아웃 표시 중이면 정확한 `self.requery()` 키 검사 실행(이동 중 `false` 전환 시 빈 화면/저LOD 잔류 방지!).
    - `pub fn camera_animating(&self) -> bool`: `self.smooth_camera && (self.left.camera_differs() || (self.view_mode == ViewMode::Split && self.right.camera_differs()))`.
    - `pub fn pane_animating(&self, right: bool) -> bool`: `self.smooth_camera && self.pane(right).camera_differs()`.
    - `pub fn render_camera(&self, right: bool) -> Camera`.
    - `pub fn advance_camera(&mut self, dt: Duration) -> bool`:
      - `if !self.smooth_camera { return false; }`
      - **단락 금지(`||` 버그 방지)**: 왼쪽 팬 `let left_step = self.left.step_display(dt);`과 Split 오른쪽 팬 `let right_step = self.view_mode == ViewMode::Split && self.right.step_display(dt);`를 **반드시 각각 독립 실행**한다.
      - 레이아웃 팬(`let layout_right = self.view_mode == ViewMode::Split;`)이 이동했거나 막 수렴해 `pane_animating(layout_right)`가 `false`로 확정된 즉시 `self.requery()`를 호출한다(오른쪽이 수렴했을 때 왼쪽이 아직 움직인다고 오른쪽 정밀 키 검사를 미루지 않는다!).
      - 수렴으로 스냅된 마지막 프레임도 `true`를 반환해 최종 프레임 redraw를 보장한다.
- **구조적 즉시 스냅 지점 및 스냅 후 정밀 `requery()`**:
  - 아래 모든 비애니메이션 전환에서는 `display_camera`와 `pane_animating`을 확정한 **뒤** 레이아웃 표시 중이면 `self.requery()`의 정확한 키 검사를 수행한다:
    1. `fit_pane`: `let was_fitted = pane.fitted;`를 `pane.fitted = true;` 대입(`app.rs:800`) **이전에** 읽어 `!was_fitted`이면 즉시 `snap_display()`(최초 화면 및 Flow 첫 단계는 즉시 맞춤, 이미 맞춰진 뒤 사용자가 `f`를 누르면 부드럽게 글라이드).
    2. `set_canvases`: 매 `render`에서 호출되므로 **크기가 실제로 변경되고 비어 있지 않은(`!area.is_empty()`) 팬에서만** 중심 복원 후 `snap_display()`하고, 레이아웃 팬이 바뀌었을 때만 `requery()` 실행.
    3. `set_view`: 뷰 모드 전환(`v`) 시 양쪽 `snap_display()` 후 `requery()`.
    4. `goto` (`path != self.path`): 하위/상위 모듈 전환 시 양쪽 `snap_display()` 후 `requery()`.
    5. `reload` (상위 복귀 포함): 스냅 후 `requery()`.
- **로그 공간 줌 & `exp_m1` 팬 수학 (`PaneState::step_display`)**:
  - 상수: `const CAMERA_TAU_SECS: f64 = 0.055;` (100셀 팬은 `0.02`셀 수렴까지 약 `0.47s`, 작은 스텝은 더 짧음), 수렴 임계치 `SETTLE_CELLS = 0.02`, `SETTLE_ZOOM_REL = 0.001`.
  - `dt`에 불필요한 하한(`0.0`)이나 인위적 상한(`0.25s`) 클램프를 두지 않는다(`Duration::as_secs_f64()`는 비음수이며, `Ctrl+Z` 일시 정지 후 긴 `dt`가 들어오면 `(-dt/tau).exp() -> 0`으로 자연스럽게 목표에 즉시 정착한다).
  - 수식:
    ```rust
    let dt = dt.as_secs_f64();
    let alpha = 1.0 - (-dt / CAMERA_TAU_SECS).exp();
    let ln_r = (target.zoom / cur.zoom).ln();
    let (zoom, beta) = if ln_r == 0.0 {
        (target.zoom, alpha)
    } else {
        let zoom = cur.zoom * (alpha * ln_r).exp();
        let beta = (-alpha * ln_r).exp_m1() / (-ln_r).exp_m1();
        (zoom, beta)
    };
    let next = Camera {
        offset_x: cur.offset_x + (target.offset_x - cur.offset_x) * beta,
        offset_y: cur.offset_y + (target.offset_y - cur.offset_y) * beta,
        zoom,
    };
    ```
  - 순수 팬(`cur.zoom == target.zoom`, 즉 `ln_r == 0.0`)에서만 `β = α`를 사용하고, 그 외 모든 `ln_r != 0.0`은 `exp_m1`을 사용해 줌과 팬의 진행률 불일치를 제거한다(양수 줌에서 `beta`는 수학적으로 `[0, 1]` 범위이므로 별도 clamp 불필요).
  - 수렴 판정: `(target.offset_x - next.offset_x).abs() * target.zoom < SETTLE_CELLS && (target.offset_y - next.offset_y).abs() * target.zoom < SETTLE_CELLS && (target.zoom / next.zoom - 1.0).abs() < SETTLE_ZOOM_REL`이면 `self.display_camera = target`으로 스냅.
- **표시 카메라 기준 입력, 앵커 재고정 휠/키 줌, 1:1 드래그 (`src/tui/{input,ruler}.rs`)**:
  - **클릭 & 선택 순환 & 자 (`input.rs`, `ruler.rs`)**:
    - `MouseEventKind::Up(MouseButton::Left)` 클릭 (`input.rs:381-394`): `let cam = self.render_camera(right); let world = cam.screen_to_world(sx, sy); let hit = pane.scene.hit_test(world, 0.75 / cam.zoom);` — 룰러 클릭과 셀 선택 모두 현재 화면에 보이는 좌표·배율로 검사한다.
    - `cycle_selection` (`n`/`N`, `input.rs:464-478`): `let view = self.render_camera(right).viewport_aabb(w, h);`로 현재 표시 화면 안의 항목을 수집한다.
    - `App::ruler_at_center` (`src/tui/ruler.rs:53-60`): `let cam = self.render_camera(ruler.right); ruler.click(cam.screen_to_world(w / 2.0, h / 2.0));`로 현재 화면 정중앙을 찍는다.
  - **앵커 재고정 휠 줌 & `+`/`-` 줌 (`input.rs:130-136, 396-404`)**:
    - `const WHEEL_ZOOM_STEP: f64 = 1.15;` (`ZOOM_STEP = 1.25`, `PAN_X = 4.0`, `PAN_Y = 2.0` 유지; `1.15² = 1.3225 > 1.25`로 기존 `tests/tui_integration.rs:359-368` 보존).
    - 휠(`sx, sy`) 또는 `+`/`-`(창 중앙 `w/2, h/2`) 입력 시:
      1. **현재 표시 카메라**에서 커서 아래 월드 점 `P = self.render_camera(right).screen_to_world(sx, sy)`를 읽는다.
      2. 기존 목표 줌 `pane.camera.zoom`에 배율 `factor`를 곱하고 `[MIN_ZOOM, MAX_ZOOM]`으로 클램프해 `z1`을 구한다.
      3. 목표 카메라를 `Camera { offset_x: P.x - sx / z1, offset_y: P.y - sy / z1, zoom: z1 }`로 설정한다.
    - **동작 정책**: 같은 점에서의 연속 연타는 목표 배율을 누적하며 전 중간 프레임에서 `P`가 `< 1e-6` 셀 이내로 고정된다. 이동 중 커서를 옮겨 휠을 돌리거나 팬 직후 휠을 돌리면 **새 줌 앵커가 미완료 잔여 팬을 대체**해 새 커서 아래 점을 즉시 고정한다. 의도적 팬·점프 중에는 기존 점이 이동한다.
  - **1:1 표시 기준 마우스 드래그 (`input.rs:349-379`)**:
    - `MouseEventKind::Drag(MouseButton::Left)`에서 `(x, y) != (mouse.column, mouse.row)`인 첫 실제 이동부터 `pane.record(true)`로 이력을 기록하고(기존 드래그 병합·클릭 구분·`skip_drag` 완전 보존), 잡은 창의 `base = self.render_camera(drag.right)` 기준으로 `(dx / base.zoom, dy / base.zoom)`만큼 이동한 좌표를 `pane.camera`에 반영하고 `pane.snap_display()`로 동기화해 화면이 마우스 손을 1:1로 지연 없이 따라가게 한다(`smooth_camera == false`에서는 기존과 비트 단위 동일).
  - **`pane.camera` 이력·점프 불변**: `CameraHistory` 팬 병합·redo 제거·64단계 한도, `z`/`Z` 목표 이력 이동(중간 프레임 미기록), `f`(활성 창), `c`(Split 반대 창), `(`/`)`(레이아웃 창 목표 줌), `/` 검색 센터링은 모두 `pane.camera`를 목표로 사용한다.
- **Zoom LOD 히스테리시스 (`App::requery`, `src/tui/app.rs:725-782`)**:
  - `let camera = self.render_camera(right);` 기준으로 `view`와 `key` 계산.
  - 상수: `const ZOOM_HYSTERESIS_LO: f64 = 0.65;`, `const ZOOM_HYSTERESIS_HI: f64 = 1.60;`.
  - 메타 일치(`k.0 == key.0 && k.2 == key.2 && k.3 == key.3 && k.4 == key.4`) 및 `inside(area)` 확인 후:
    - `self.pane_animating(right)`가 `true`이면 마지막 **실제 조회 줌**(`f64::from_bits(k.1)`) 대비 `r = camera.zoom / queried_zoom`이 `[0.65, 1.60]` 안일 때 캐시 재사용(`OVERSCAN = 0.25`에서 중앙 축소는 `~0.667`, 가장자리 앵커는 `0.8` 부근에서 `area`를 벗어나므로 `inside(area)` 이탈 시 즉시 재조회).
    - `self.pane_animating(right)`가 `false`(정지·수렴·스냅·`smooth_camera == false`)이면 정확한 `k.1 == key.1` 비교로 복귀.
  - **정확한 키 검사 vs BVH 재구축 구분**: 순수 소폭 팬은 정지 후에도 `k == key`와 `inside(area)`가 모두 맞아 기존 오버스캔 씬을 재사용하는 것이 정상이다(`app.rs:1352-1370`). 반면 `bump_overlay()`는 `last_query`를 비우고 `overlay_gen`을 증가시키므로 `)` DRC 점프는 항상 씬을 재구축하며 RC → STA/Clock → DRC 순서를 유지한다.
- **마감 기반 60fps `event_loop` & 유휴 CPU 0% (`src/tui/mod.rs`)**:
  - `run_app`에서 `event_loop` 진입 직전 `app.set_smooth_camera(true);` 실행.
  - 전용 `const CAMERA_FRAME: Duration = Duration::from_millis(16);`와 `let mut last_anim: Option<Instant> = None;` 추가(기존 `last_tick`·`needs_tick()`·`tick_interval()` 및 P&R 250/120/60/30/15ms·수신 33ms, Flow 100ms, watch 200ms, `restarted` 리셋 보존).
  - 매 반복:
    - `anim_wait`: `if app.camera_animating()`이면 `last_anim.map_or(Duration::ZERO, |t| CAMERA_FRAME.saturating_sub(t.elapsed()))`, 아니면 `None`.
    - `work_wait`: 기존 `needs_tick()`의 남은 시간(`tick_interval().saturating_sub(last_tick.elapsed()).min(33ms)`) 또는 `reloads`의 `200ms`.
    - `wait = min_some(anim_wait, work_wait)` — 그리기 시간을 주기에 더하는 고정 `16ms` 대기를 금지한다! `wait == None`이면 `event::read()` 블로킹(유휴 CPU 0%).
    - 이벤트 배치(`handle_events`): 연속 입력(드래그/휠/키 반복)이 쌓여도 `camera_animating()` 마감 또는 `tick` 마감에 도달하면 현재 이미 읽은 이벤트를 잃지 않고 배치를 종료해 프레임·틱·리로드가 굶지 않게 한다.
    - 카메라 진행: 폴링 타임아웃만으로는 전진하지 않으며 임의의 `4ms` 조건도 두지 않는다. `app.camera_animating()`이 `true`이고 `last_anim`이 `None`이면(새 제스처 시작) 즉시 `app.advance_camera(CAMERA_FRAME)` + `last_anim = Some(Instant::now())`, `Some(prev)`이고 `prev.elapsed() >= CAMERA_FRAME`이면 `app.advance_camera(prev.elapsed())` + `last_anim = Some(Instant::now())`를 실행한다. `!app.camera_animating()`이면 즉시 `last_anim = None`으로 해제한다.
    - 같은 반복 안에서 `reloads`, `restarted`, `app.tick()`을 기존 순서대로 실행한다.
- **`DieViewMode`, 통합 광학 활성 판정, 상단바 배지, `HELP` (`src/tui/{app,input,view,modals,mod}.rs`)**:
  - `DieViewMode`:
    ```rust
    #[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
    pub enum DieViewMode {
        #[default]
        Auto,
        Cad,
    }
    ```
    (`tui/mod.rs`에서 재노출, `LayoutState`에 `pub die_view: DieViewMode` 추가; 불필요한 `is_auto()` 헬퍼 대신 `== DieViewMode::Auto` 직접 비교).
  - **단일 통합 광학 활성 판정 (`App::pane_optical_active(&self, right: bool) -> bool`)**:
    - 다음 4가지가 **모두** 참일 때만 `true`:
      1. `self.pane_view(right) == ViewMode::Layout && self.layout.die_view == DieViewMode::Auto`,
      2. `self.layout.max_depth.is_none()` (깊이 제한 없음),
      3. `matches!(self.pane(right).surface.kind(), SurfaceKind::HalfBlock | SurfaceKind::Kitty | SurfaceKind::Sixel)` (`Box`·`Braille`에서는 절대 `false`!),
      4. `let scene = &self.pane(right).scene; scene.die_map.is_some() && scene.layers.iter().filter(|l| l.id.is_physical()).all(|l| l.visible && l.opacity == 255)` (분석 오버레이 레이어의 `opacity`는 검사 제외!).
    - 결과: 사용자가 `1`–`9`로 `met1`을 숨기거나 `o`/`O`로 물리층 불투명도를 바꾸거나 `<`로 깊이를 제한하거나 `g`로 `Box`/`Braille`로 전환하면 유령 금속과 `[Die]` 배지가 즉시 사라지고 정확한 CAD가 출력되며, 조건을 복원하면 `D`를 다시 누르지 않아도 광학 다이 뷰로 자동 복귀한다.
  - **`App::toggle_die_view`** (`input.rs` `KeyCode::Char('D')`, 비반복, `layout_shown()`일 때만 동작):
    - `Auto ↔ Cad` 전환. 상태바는 Auto 설정과 현재 출력을 구분한다:
      - `Cad` → `"Die view: CAD"`,
      - `Auto` + `self.pane_optical_active(layout_right)` → `"Die view: Auto (optical)"`,
      - `Auto` + `!self.pane_optical_active(layout_right)` → `"Die view: Auto (CAD active)"`.
    - `QueryKey`를 무효화하거나 BVH를 재구축하지 않는다(`handle_key`의 기존 `requery()` 호출은 키 일치로 캐시 적중).
  - **`src/tui/view.rs`**:
    - 좌/우 `render_camera`, `FrameContext { scene_gen, obscured: modal, interactive: self.pane_animating(right), die_view: self.pane_optical_active(right) }`를 먼저 값으로 계산한 뒤 `self.left.surface.render` / `self.right.surface.render` 호출(차용 충돌 방지). `draw_ruler`, `minimap_cache.render`, `top_line`의 `Zoom:`에도 `render_camera` 사용.
    - `top_line` (`if self.layout_shown()` 내부, `Depth:` 뒤, `DRC:` 우선 보존):
      - `let layout_right = self.view_mode == ViewMode::Split;`
      - `self.layout.die_view == DieViewMode::Cad`이면 ` ─ [CAD]`(`MUTED`, 8열),
      - `self.pane_optical_active(layout_right)`이고 `let Some(die) = &self.pane(layout_right).scene.die_map`에서 `die_blend(die.bounds, &self.render_camera(layout_right), self.pane(layout_right).canvas) > 0.05`이면 ` ─ [Die]`(`ACCENT`, 8열),
      - 그 외(`Box`/`Braille`, 레이어 필터, 깊이 제한, CAD 줌 구간, `die_map == None`)는 배지 생략.
  - **`src/tui/modals.rs`**: `HELP`를 40행으로 확장해 `("( / )", "Layout: prev / next DRC violation")` 바로 다음·`("e", ...)` 앞에 `("D", "Layout: toggle optical die / CAD view")` 1행 삽입(테스트는 `"( / )" < "D" < "e"` 상대 순서 검증).

#### 3. Track V2-B `DieMap` 정확 계층 빌더 & 실리콘 다이 셰이더 (`src/phys/{die_map,gds,def_lef,hier}.rs`, `tests/phys_die_map.rs`)
- **그리드 & 레이어 광학 가중치 (`DieMap::build`)**:
  - `let top = layout.cells.get(layout.top_cell)?;` + `if layout.bounds.width() <= 0.0 || layout.bounds.height() <= 0.0 { return None; }` 한 곳에서 빈 `cells`·잘못된 `top_cell`·비양수 경계를 통합 방어.
  - `width`, `height`: 긴 축 `DIE_MAP_MAX_DIM` (`256`), 짧은 축 `((short / long) * 256.0).round().clamp(1.0, 256.0) as u16`.
  - 경계·가이드 레이어(`prBoundary`, `rows`, `placementBlockage`, `routingBlockage`, 대소문자 무시)는 가중치 `0.0` 제외(`def_lef.rs` 매크로 외곽 `prBoundary` 포함).
  - 남은 물리 레이어들의 `z_order`를 `f64`로 변환해 `[z_min, z_max]`를 구하고 레이어당 1회 `h_norm = if z_max > z_min { (z - z_min) / (z_max - z_min) } else { 0.5 }`, `weight = (0.45 + 0.55 * h_norm) as f32`를 **`LayerId` 키 테이블**에 저장한다(`pdk.rs` 정렬 순과 `LayerId` 인덱스가 다르므로 반드시 `LayerId`로 조회).
- **순환 안전 Bottom-Up 선형 `CellOpticalSummary`**:
  - 단일 3상태 메모 테이블 `enum Memo { Visiting, Done(CellOpticalSummary) }` 사용(별도 `visiting` 벡터 불필요). 요약 중 `Memo::Visiting`을 만나면 `DieMap::build` 전체를 즉시 `None`으로 반환해 하향 재귀에 진입하지 않는다.
  - `CellOpticalSummary`는 **면적당 선형 물리량**만 보관한다(`cov_per_area: f32, height_weighted: f32, aniso_weighted: f32, grating_per_area: f32`; 중복 `has_geometry: bool` 제거 — `cov_per_area == 0.0`이 곧 광학 기여 없음). 빈 셀·라벨만 있는 셀·가이드만 있는 셀은 전부 `0.0`을 반환해 격자 보너스도 0이다.
  - **단일 비선형 변환**: Beer-Lambert 포화(`1 - exp(-...)`)는 최종 타일 정규화 시 타일당 딱 1회만 수행한다(요약 단계 이중 압축 금지).
- **정확한 좌표 변환 계약 & 굽은 폴리곤 실면적 가중**:
  - `r.parent_bbox`에는 이미 참조 자체 변환 `(origin, angle_deg, reflect_x, mag)`가 적용돼 있다(`src/phys/gds.rs:519-549`). 따라서:
    - `r.parent_bbox`를 최상위 칩 좌표로 옮길 때는 **부모 변환 `parent`만** 적용한다(`parent.apply_aabb(r.parent_bbox)`).
    - 자식 도형·단일 인스턴스 크기·이방성에는 합성 변환 **`let child_xform = Affine2d::from_gds(r.origin, r.angle_deg, r.reflect_x, r.mag).then(parent);`**를 사용한다.
    - 배열 스텝 `(col_step, row_step)`은 부모 칩 좌표에서 선형 변환해 더하고, 타일 인덱스로 매핑하기 직전 **`chip_aabb_to_world`로 Y축을 단 한 번만 반전**한다.
    - 합성 변환의 2×2 선형 행렬에서 가로/세로 축 스왑 여부로 이방성 부호를 판정한다(순수 X 반사는 부호 유지, 90°/270° 회전은 부호 반전, 중첩 참조는 합성 행렬로 일괄 판정).
  - **직접 도형(`cell.shapes`)**:
    - `Label`과 `weight == 0.0` 레이어 스킵.
    - `Via`(점형)는 고정 소면적으로 단일 타일 O(1) 누적(박스형 cut은 일반 사각형으로 유지).
    - `Rect`: `wbox` 면적이 양수일 때 겹친 타일 `(c0..=c1, r0..=r1)`에 `(overlap_area / tile_area) * weight` 누적(양의 면적만 처리하므로 `1e-9` 분모 상수 불필요).
    - `Polygon`: 외접 상자 근사만으로 L자·꺾인 배선이 80% 이상 과대평가(`5 µm²` 실면적 vs `9 µm²` bbox)되지 않도록, shoelace 실면적 비율 `(poly_area / bbox_area).clamp(0.0, 1.0)`을 적용하거나 여러 타일에 걸친 꺾인 배선은 스캔라인/세그먼트 커버리지로 실제 금속이 지나는 타일에만 누적한다.
    - **비정방 타일 격자 기여**: `(sw < tile_w * 0.5) || (sh < tile_h * 0.5)`로 각 축 기준 미세 패턴을 판단해 `grating_sum`에 누적한다(임의의 `cols * rows >= 4` 배열 격자 보너스 삭제 → 동일 도형의 flat과 계층 파일이 일관된 광학 응답 생성).
- **투영 크기·피치 기반 `SREF`/`AREF` 처리 (104k 20×20 채널 보존 + 1M O(타일) 스플랫)**:
  - **금지**: `cols * rows > 256` 개수 한도 삭제! `u32` 축 곱셈 시 반드시 `u64::from(r.cols()) * u64::from(r.rows())` 사용(OASIS `65536²` `u32` 오버플로 방지).
  - `child_summary.cov_per_area == 0.0`이면 즉시 스킵.
  - 단일 인스턴스 크기 `(inst_w, inst_h)`를 `child_xform`으로 계산:
    - **단일 참조(`!r.is_array()`)**: `inst_w <= 1.5 * tile_w && inst_h <= 1.5 * tile_h`이면 `chip_aabb_to_world(parent.apply_aabb(r.parent_bbox))` 타일에 `CellOpticalSummary` 스플랫; 그보다 크면 자식 재귀.
    - **배열 참조(`r.is_array()`)**:
      - `parent`의 선형부로 변환한 피치 벡터 `(step_c, step_r)`의 타일 단위 크기와 인스턴스 크기를 확인한다.
      - **분해 가능한 큰 셀 배열**(`inst_w > 1.5 * tile_w || inst_h > 1.5 * tile_h`, 예: 104k 20×20 벤치마크의 11.81타일 셀 + 1.04타일 채널): 각 인스턴스로 재귀해 내부 배선과 빈 채널을 그대로 보존한다.
      - **성긴 소형 셀 배열**(셀은 `<= 1.5`타일이나 피치가 `> 1.5`타일로 빈 채널이 존재): 전체 `parent_bbox`를 균일하게 칠하지 않고 각 실제 인스턴스 위치의 타일에만 `CellOpticalSummary`를 스플랫한다.
      - **조밀한 소형 셀 배열**(셀과 피치 모두 서브-타일/밀집, 예: `1000×1000` SRAM 비트셀 배열): **인스턴스 수를 순회하지 않는다!** `hier.rs:367-384, 441-454`의 역격자 범위 계산으로 회전·사선 격자의 빈 모서리를 제외하고, 격자가 덮는 타일 범위 `(c0..=c1, r0..=r1)`에 대해 타일당 1회 격자 점유율(`(inst_area / lattice_cell_area).min(1.0)`) × `CellOpticalSummary`를 O(덮힌 타일)로 직접 누적한다.
- **최종 타일 정규화 & 메모리·비용 특성**:
  - `cov == 0.0`인 빈 타일은 `DieTile::default()` 유지(`cov.max(1e-6)` 왜곡 제거).
  - `cov > 0.0`일 때만 공유 분모 `cov`로 정규화:
    - `density = ((1.0 - (-cov * 1.35).exp()) * 255.0).round() as u8`
    - `stack_height = ((height_sum / cov).clamp(0.0, 1.0) * 255.0).round() as u8`
    - `anisotropy = ((aniso_sum / cov).clamp(-1.0, 1.0) * 127.0).round() as i8`
    - `grating = ((1.0 - (-grating_sum * 0.85).exp()) * 255.0).round() as u8`
  - **정직한 메모리·시간 계상**: 타일 데이터 상한은 `256 × 256 × 4 B = 262,144 B` (`256 KiB`)이며 여기에 `DieMap` 헤더(~72 B)·`Arc` 카운터·할당기 비용이 더해진다. 빌드 중 `TileAccum` 임시 버퍼(`<= 1,048,576 B`)와 완성 `Vec<DieTile>`이 잠시 공존해 빌드 일시 피크는 약 `1.25 MiB` + 셀 메모/레이어 표이며 반환 즉시 해제된다(Flow 다단계는 로드된 단계별 `Arc<DieMap>`을 각각 유지). 소요 시간은 도형 정점 수·방문 배치 수·건드린 타일 수의 합에 비례한다(OASIS는 `Grid`만 지연 보관하고 점 목록·도형 반복은 로드 시 전개되며, DEF는 공유 LEF 매크로와 직접 배선을 따로 순회한다).
- **실리콘 다이 무지갯빛 셰이더 (`DieMap::shade_uv`)**:
  - `u, v ∈ [0.0, 1.0]`에 대해 4개 이웃 타일을 이중선형 보간한다(`1×N` / `N×1`에서는 끝 이웃을 `min(dim - 1)`로 재사용).
  - **기판 기본색 및 `density` 연결**: `SILICON_BASE = Rgba::rgb(13, 17, 26)` (`#0d111a`). 빈 타일(`d == 0.0`)은 정확히 `SILICON_BASE`를 반환하고, 금속이 있는 영역은 `d = density / 255.0`으로 `SILICON_BASE`에서 금속/회절 색 `metal_color`로 혼합한다(`mix(SILICON_BASE, metal_color, d)`).
  - **박막 간섭 + 회절 격자 위상**:
    - `angle_shift = u * 0.55 + v * 0.35 - 0.45`
    - `phase = (h * 0.72 + angle_shift * (0.25 + 0.55 * g) + aniso * 0.16).rem_euclid(1.0)`
  - **절제된 반도체 현미경 4-스톱 순환 팔레트** (표의 색 선택 자체로 네온 과포화 방지 — 별도 런타임 채널 상한 클램프 불필요):
    1. `0.00..0.30`: 딥 실리콘 스틸블루 `(34, 86, 110)` → 틸/시안 `(56, 148, 156)`
    2. `0.30..0.62`: 틸/시안 → 실버-골드 `(186, 168, 124)`
    3. `0.62..0.85`: 실버-골드 → 소프트 바이올렛 `(138, 98, 152)`
    4. `0.85..1.00`: 소프트 바이올렛 → 딥 실리콘 스틸블루 `(34, 86, 110)`
  - 저격자(`g ≈ 0`) 영역은 차분한 브러시드 실버-브론즈 메탈릭 톤으로 탈채도하고, 고격자(`g → 1`) 영역은 무지갯빛 회절 채도를 살려 최상위 칩 줌에서 매크로·표준셀·채널·파워 그리드가 구별되게 한다.
  - *(다이 베벨 위치)*: 256타일 중 1타일 베벨은 40-dot `HalfBlock`에서 `0.156` dot이라 샘플링에 누락되므로, 다이 외곽 1px / 1-dot 베벨(`#263044`)은 Track V2-C 렌더러의 다이 배경 패스에서 투영 경계 픽셀/도트에 직접 그린다.
- **로더 & V1 재사용 씬 배선 (`src/phys/{gds,def_lef,hier}.rs`)**:
  - `gds.rs::build_physical_layout`: `if index { layout.build_die_map(); }` (GDSII·OASIS 공용, `unindexed` 경로 0% 오버헤드).
  - `def_lef.rs::read_def`: V1-D 스트리밍 리팩터 이후 **`if index { layout.build_index(); layout.build_die_map(); }`**처럼 `build_index()` 직후에 앵커링(행 번호 의존 금지!).
  - **`hier.rs::PhysicalLayout::query_viewport_into`**: 씬의 `title`/`layers`/`bounds`를 갱신하는 초기화 지점에서 매번 실행:
    ```rust
    scene.die_map = if max_depth.is_none() {
        self.die_map.clone()
    } else {
        None
    };
    ```
    - 재사용 씬에서 `Some(A) → Some(B) → None`을 깨끗이 덮어쓰고, `<` 깊이 제한 시 직접 API 호출에서도 하위 숨김 도형이 `die_map`으로 누출되지 않게 차단한다. `export_scene`은 `die_map: None`을 유지한다.

#### 4. Track V2-C 줌 적응형 선 두께 · 박선 보존 · 오버레이 분리 · 광학 렌더 통합 (`src/render/{raster,pixel,halfblock,braille,gfx}.rs`, `tests/render_v2_visuals.rs`)
- **공통 광학 활성 혼합 계산 (`effective_die_mix`)**:
  - `raster.rs`와 `halfblock.rs` 모두 다음 판정으로 `die_mix`를 계산한다:
    ```rust
    let all_phys_full = scene.layers.iter()
        .filter(|l| l.id.is_physical())
        .all(|l| l.visible && l.opacity == 255);
    let die_mix = if ctx.die_view && all_phys_full {
        scene.die_map.as_ref().map_or(0.0, |d| die_blend(d.bounds, camera, area))
    } else {
        0.0
    };
    ```
    → TUI를 거치지 않는 직접 5인자 `rasterize_scene` 호출에서도 물리 레이어가 숨겨지거나 불투명도가 낮아지면 유령 금속 없이 정확한 CAD를 그린다!
- **광학 다이 배경 패스 & 1px/1-dot 다이 베벨 (`raster.rs`, `halfblock.rs`)**:
  - `die_mix > 0.0`일 때 아이템 루프 직전에 실행(`die_mix == 0.0`이면 패스 완전 생략 → 확대 CAD 오버헤드 0%).
  - `die.bounds`의 **원래 미클립 투영 사각형** `(raw_x0..raw_x1, raw_y0..raw_y1)`를 구한 뒤, 루프 범위만 캔버스 `[0..w) × [0..h)`로 클리핑한다.
  - 각 픽셀/도트 중심 `(x + 0.5, y + 0.5)`에서 원래 다이 기준 `(u, v) = ((x + 0.5 - raw_x0) / (raw_x1 - raw_x0), (y + 0.5 - raw_y0) / (raw_y1 - raw_y0))`를 선형 증분 계산해 `die.shade_uv(u, v)`를 평가하고 `die_mix` 비율로 `BACKGROUND` 위에 블렌딩한다(화면 밖으로 일부 잘린 팬 상태에서도 UV가 틀어지지 않는다!).
  - **다이 외곽 베벨**: 투영된 다이 경계 변(1px on `raster.rs`, 1-dot on `halfblock.rs`, 캔버스 안에 보이는 변에 한해)에 `#263044`를 `die_mix` 비율로 블렌딩해 어두운 캔버스(`#0e1016`)와 빈 실리콘 기판(`#0d111a`)이 40-dot `HalfBlock`에서도 선명히 구분되게 한다.
- **오버레이 `Tone::Dim` 분리 & `die_mix` CAD 감쇄 (`raster.rs`, `pixel.rs`)**:
  - **오버레이 톤 분리**:
    ```rust
    let tone = match Tone::of(item.design_ref, highlight) {
        Tone::Dim if item.layer.is_overlay() => Tone::Normal,
        t => t,
    };
    ```
    → 다른 셀을 선택(`highlight.is_some()`)해도 STA/Clock/RC/DRC 오버레이가 1/3로 어두워지지 않으며, RC `a = 210`·DRC 채움 `a = 64/96` 등 원래 알파를 강제로 255로 올리지 않고 그대로 보존한다.
  - **`die_mix > 0.0` 아이템 알파 감쇄**:
    - `item.layer.is_overlay()`, `tone == Tone::Bright`, `Primitive::Label`, 비물리 레이어(`!item.layer.is_physical()`): 감쇄 없음(`1.0`).
    - `item.layer.is_physical() && fill.is_some()`: 채움·외곽선 알파에 `(1.0 - 0.85 * die_mix)` 곱(최대 축소 시 15% CAD 틴트 — 채움이 있는 LEF 매크로 외곽도 이 경로를 따르며 `summary_box`와 구별한다).
    - `item.layer.is_physical() && fill.is_none()` (축약 `summary_box` 등): 외곽선 알파에 `(1.0 - 0.55 * die_mix)` 곱(최소 45% 유지해 매크로·계층 경계를 선명히 보존).
- **물리 외곽선 감쇄 & 가는 배선(`Rect`/`Polygon`) 1px/1-dot 보존 (`raster.rs`, `pixel.rs`)**:
  - **대상**: `item.layer.is_physical() && fill.is_some() && tone != Tone::Bright`.
  - **`raster.rs` (Kitty/Sixel)**:
    - `min_px = (b.0 - a.0).min(b.1 - a.1)` (`Polygon`은 투영 점 bbox의 짧은 변).
    - 외곽선 계수: `stroke_scale = ((min_px - 2.0) / 4.0).clamp(0.0, 1.0)` (`< 2.0` → `0.0` 생략, `2.0..6.0` 선형 페이드인, `>= 6.0` → `1.0`).
    - **박선 보존**: `stroke_scale == 0.0`이고 서브픽셀 채움이 반올림으로 0이 될 수 있는 얇은 도형(`min_px < 1.0` 또는 `min_px * fill_c.a < 0.5`이고 원본 `fill.a > 0 && layer_op > 0`)이면, 채움 대신(중복 합성 방지) 내부 채움 색(`fill_c`, 단 최종 알파가 0이 되지 않도록 저알파 하한 예: `fill_c.a.max(24)` 적용)으로 1px `HAIRLINE` 흔적을 그린다:
      - `Rect`: 긴 축을 따르는 중심선(`(a.0..b.0, mid_y)` 또는 `(mid_x, a.1..b.1)`).
      - `Polygon`: 꺾인 GDS/OASIS 리본의 실제 경로(`points`를 따라가는 닫힌/열린 윤곽의 1px 저알파 스트로크 — 절대 bbox 대각선으로 잇지 않는다!).
  - **`pixel.rs` (`HalfBlockSurface`, `C::FILLS == true`)**:
    - `draw_scene`은 V1의 `PixelScratch` + `ctx: FrameContext`를 받아 **인자 `<= 7`개**를 유지한다(`halfblock.rs`와 `braille.rs` 호출부 함께 갱신).
    - `min_dots = (x1 - x0).min(y1 - y0)` (dot 단위, 1셀 = `1 × 2` dots).
    - 외곽선 계수: `stroke_scale = ((min_dots - 1.2) / 2.4).clamp(0.0, 1.0)` (`< 1.2` → 생략, `1.2..3.6` 선형 페이드인, `>= 3.6` → `1.0`).
    - **박선 보존 (임의의 `max_dots >= 1.2` 제한 삭제)**: `stroke_scale == 0.0`인 물리 `Rect` 또는 `Polygon`에서 `fill_rect` / `fill`이 중심점 샘플링으로 **단 1개 도트도 찍지 못한 경우**(물리 패스 전용 헬퍼로 실제 도트 기록 여부 반환; 기존 일반 `Pen` 채움 규칙 `pixel.rs:467-503`은 불변!), 내부 `fill_ink`로 최소 1-dot 흔적을 그린다:
      - `Rect`: 긴 축 중심선(`(x0..x1, mid_y)` 또는 `(mid_x, y0..y1)`),
      - `Polygon`: 실제 정점 세그먼트 경로(꺾인 리본도 원래 경로 추종, bbox 대각선 금지, 중복 합성 없음).
    - **`BrailleSurface` (`C::FILLS == false`)**: 채움이 없으므로 외곽선 감쇄 및 광학 배경을 적용하지 않아 기존 윤곽·단일 잉크 대비를 그대로 유지한다.
- **회로도 전용 줌 적응형 선 두께 (`src/render/raster.rs` 전용)**:
  - **엄격한 대상 제한**: `matches!(item.layer, LayerId::BUSES | LayerId::WIRES)`인 `Primitive::Polyline`과 `Primitive::Symbol(sym)`(V1 박싱 `SymbolData` 매치) 외곽선에만 적용한다. P&R(`LayerId` 10–99)과 `is_overlay()`(선택된 DRC Edge의 `is_bus: true` 포함)는 기존 고정 굵기를 유지한다.
  - `let zoom_scale = (camera.zoom as f32).sqrt().clamp(0.55, 2.2);`
  - `LayerId::BUSES` (`is_bus`): `width = r.line * 2.5 * zoom_scale` (`r.line >= 1.0`이므로 이미 `1.375 ..= 5.5 * r.line`, 중복 clamp 삭제; **`zoom == 1.0`에서 정확히 `r.line * 2.5`**).
  - `LayerId::WIRES` (`!is_bus`, 1-bit): `if camera.zoom <= 1.0 { HAIRLINE } else { let target = (r.line * 0.85 * zoom_scale).max(1.0); 1.0 + (target - 1.0) * ((camera.zoom as f32 - 1.0) / 1.5).clamp(0.0, 1.0) }` — `zoom <= 1.0`에서는 기존 `HAIRLINE`을 그대로 유지하고, `zoom > 1.0`에서는 1px에서 연속적으로 굵어져 큰 폰트(28px 등)의 급변을 없앤다(중복 상한 clamp 삭제).
  - `Primitive::Symbol`: `width = (r.line * 1.5 * zoom_scale).max(1.0)` (**`zoom == 1.0`에서 정확히 `r.line * 1.5`**, 중복 상한 clamp 삭제).
  - `Primitive::Rect` double-border inset(`r.line * 3.0`) 및 `pixel.rs` 2-dot 버스 두께는 무변경.
- **`src/render/gfx.rs` & 단일 내부 래스터 본문 통합**:
  - `raster.rs`의 단일 내부 `pub(crate) fn rasterize_scene_with_visible(..., ctx: FrameContext, visible: &mut Vec<(i32, usize)>) -> DynamicImage`에 `ctx: FrameContext`를 추가한다. 공개 5인자 `rasterize_scene`, 공개 6인자 `rasterize_scene_with_context`, `GfxSurface::render(..., ctx, &mut self.visible)` 모두가 이 단일 본문을 호출해 V1의 `&mut self.visible` 재사용을 100% 유지한다.
  - `GfxFrameKey`에 **`die_view: bool`만 추가**한다(**`interactive` 절대 미추가**!).
  - **로컬 vs 원격 비-SHM Kitty 전송 예산 분리 (권고 #3)**:
    - `1800×1008` 무압축 RGBA base64는 프레임당 약 `9.68 MB`(`100 Mbps`에서 전송만 ~`0.77s`, HD raster 중앙값 `13.82 ms`).
    - `GfxSurface::new`에서 `remote: std::env::var_os("SSH_CONNECTION").is_some() || std::env::var_os("SSH_TTY").is_some()`을 1회 감지하고, Kitty 전송에서 `let compress = self.compress && (self.remote || !ctx.interactive);`를 사용한다. 로컬 비-SHM 세션에서는 V1의 `interactive: true` 압축 생략 이점을 유지하고, 원격 SSH 세션에서는 지원하는 zlib 압축을 유지해 링크 포화를 피한다(새 CLI 플래그나 전송 엔진 없음).

#### 5. Wave V2.2 통합 · 입력별 분리 E2E · 릴리스 광학 성능 게이트 · 문서화 (`tests/v2_visual_e2e.rs`, `README.md`)
- Wave V2.1의 3개 브랜치(`feat/v2-smooth-camera`, `feat/v2-die-map`, `feat/v2-adaptive-render`)를 `main`에 순차 병합하고 충돌 0건 및 `cargo test --locked` 통과 확인.
- **`tests/v2_visual_e2e.rs` (입력·픽스처별 명확한 분리 검증)**:
  1. **휠 줌·앵커 고정·LOD 히스테리시스·크로스페이드 (`sample_chip.gds` / `alu_top.oas`)**:
     - `set_smooth_camera(true)` 후 연속 휠 줌 및 커서 이동 재고정에서 `< 1e-6` 셀 앵커 고정, 이동 중 `interactive == true`·히스테리시스 `scene_gen` 재사용, 수렴 후 `interactive == false`·정밀 `requery()`, 확대에 따른 `die_blend: 1.0 → 중간 → 0.0` 순수 CAD 전환 검증.
  2. **레이어 필터·불투명도·깊이·표면 전환·`D` 토글 (`alu_icc2.def` + `alu_sky130.lef`)**:
     - 초기 맞춤에서 `die_blend == 1.0`, ` ─ [Die]`, `HalfBlock` 셀 배경색(`.bg(...)`)에 실리콘/무지갯빛 색·다이 베벨 출력 확인.
     - `met1` 숨김, `o`/`O` 물리층 불투명도 조정, `<` 깊이 제한 시 유령 금속과 `[Die]`가 즉시 사라지고, 원복 시 자동 복귀 확인.
     - `g`로 `Box`/`Braille` 전환 시 `[Die]` 미표시 확인.
     - `D` 토글 시 ` ─ [CAD]`, 상태바 문구 구분, Kitty `GfxSurface` 재전송(`GfxFrameKey.die_view`), 정지 시 캐시 재적중 확인.
  3. **오버레이·선택·크로스프로브 공존 (`alu_icc2.def` + LEF + RTL + STA/SPEF/DRC, `tests/tui_drc.rs:25-35,257-307`·`tests/asic_learning_lab.rs:193-251` 패턴)**:
     - `Auto`/`Cad` 양쪽 모드와 셀 선택 중에도 STA·SPEF RC·DRC 오버레이가 `Tone::Dim` 없이 선명히 유지됨을 검증.
     - `)` DRC 점프가 `bump_overlay()`로 씬을 재구축하고 부드럽게 글라이드함을 검증(GDS/OASIS는 `nets: Vec::new()`이므로 RC 매칭 대상에서 분리).
  4. **계층 GDS/OASIS & 104k 채널 보존 (`sample_chip.gds`, `alu_top.oas`)**:
     - 실제 indexed 로드에서 `die_map.is_some()`, `query_viewport_into` `Arc::ptr_eq` 공유 및 `max_depth: Some(0)`에서 `die_map.is_none()` 확인.
- **실제 릴리스 광학 성능 게이트**:
  - 기존 `tests/phys_hier_perf.rs`는 읽기 전용 보존(`cargo test --release --locked --test phys_hier_perf`: `< 33 ms`, Linux `VmHWM < 250 MiB`; Windows에서는 `VmHWM` 미측정).
  - Track V2-B가 `tests/phys_die_map.rs`에 `tests/common/gds_gen.rs`의 104k flat + 104k 20×20 `AREF` 두 생성기를 재사용하는 **실제 광학 경로 릴리스 시험**을 추가하고, Wave V2.2에서 **`cargo test --release --locked --test phys_die_map --test v2_visual_e2e`**를 실행한다:
    - 실제 indexed 로더의 `die_map.is_some()` + `Arc::ptr_eq`,
    - 동일 데이터를 unindexed로 읽어 `DieMap::build` 단독 시간 계측(중복 빌드 피크 부풀림 방지),
    - `die_view: true`의 `fit`·중간·CAD 프레임 렌더 시간(104k flat과 `AREF` 분리 기록),
    - `1000×1000` 조밀 `AREF` `< 5 ms` 게이트는 `#[cfg(not(debug_assertions))]`(릴리스 빌드)에 한정 적용.
  - `cargo bench --no-run`은 컴파일 확인 용도이며, `benches/sililand_bench.rs`는 기존 `FrameContext::default()` 경로를 유지한다.
- **`README.md`**: Smooth Camera 전환, Zoom-Adaptive Strokes, Optical Iridescent Silicon Die View 및 `D` 키바인딩(`modals.rs::HELP`와 일치) 반영.

---

### 2.2 파일 소유권 표 (Wave V2.1 파일 중복 = ∅, 총 18개 분리 파일)

| 단계 / 트랙 | 브랜치 | 독점 소유 파일 | 읽기 전용 참조 |
|---|---|---|---|
| **V2.0** (선행 고정) | `main` | `src/phys/die_map.rs` *(계약·`die_blend`·스텁)*, `src/phys/mod.rs`, `src/phys/gds.rs` *(`die_map: None`)*, `src/phys/def_lef.rs` *(`die_map: None`)*, `src/pnr/def_export.rs` *(`die_map: None`)*, `src/scene.rs` *(`Scene::empty`)*, `src/render/mod.rs` *(`FrameContext.die_view`)*, `src/render/raster.rs` *(`rasterize_scene_with_context` 래퍼; `gfx.rs` 무수정)*, `tests/phys_hier_perf.rs` *(`die_map: None`)*, V1-A 신규 `PhysicalLayout` 테스트 리터럴 파일 *(해당 시)* | 전체 코드베이스 |
| **Track V2-A** (카메라·입력·TUI · 7개) | `feat/v2-smooth-camera` | `src/tui/app.rs`, `src/tui/input.rs`, **`src/tui/ruler.rs`**, `src/tui/mod.rs`, `src/tui/view.rs`, `src/tui/modals.rs`, `tests/tui_smooth_camera.rs` | `src/phys/die_map.rs`, `src/render/mod.rs`, `src/tui/{pnr_session,flow_session}.rs` |
| **Track V2-B** (광학 `DieMap` · 5개) | `feat/v2-die-map` | `src/phys/die_map.rs`, `src/phys/gds.rs`, `src/phys/def_lef.rs`, `src/phys/hier.rs`, `tests/phys_die_map.rs` | `src/phys/{mod,pdk,oasis}.rs`, `src/scene.rs`, `tests/common/gds_gen.rs`, `fixtures/layout/*`, `fixtures/synopsys/*` |
| **Track V2-C** (적응형 렌더 · 6개) | `feat/v2-adaptive-render` | `src/render/raster.rs`, `src/render/pixel.rs`, `src/render/halfblock.rs`, `src/render/braille.rs`, `src/render/gfx.rs`, `tests/render_v2_visuals.rs` | `src/phys/die_map.rs`, `src/render/{mod,box_tui}.rs`, `src/scene.rs`, `tests/render_surfaces.rs` |
| **Wave V2.2** (통합·검증) | `main` | `tests/v2_visual_e2e.rs`, `README.md` *(필요 시 최소 통합 정합)* | 전 트랙 병합 결과, `tests/phys_hier_perf.rs`, `benches/sililand_bench.rs` |

- **트랙별 독립 테스트 전제**:
  - **V2-A**: V2.0의 `DieMap::build`가 `None`이므로, 외부 `tests/tui_smooth_camera.rs`는 초기 렌더 후 합성 `DieMap`을 `app.left.scene.die_map`에 직접 주입해 `[Die]`/`[CAD]` 배지와 재조회 없는 `D` 토글을 검증하고, pixel-surface(`SurfaceKind::HalfBlock`) 및 `Box`/`Braille` 기록용 서피스를 `App::layout_with_surface`에 전달해 `FrameContext`를 검증한다. 좌/우 양쪽 팬의 `FrameContext`(`interactive`·`die_view`) 동시 캡처는 `PaneState.surface`/`scene_gen`이 `pub(super)`이므로 A가 소유한 `src/tui/app.rs` 내부 `#[cfg(test)]`에서 기존 `Spy` 패턴(`app.rs:1278-1297`)으로 검증한다(시험 전용 공개 접근자 추가 금지).
  - **V2-B**: V2.0 공개 타입·시그니처를 구현하고 V1 `query_viewport_into`에 연결해 A·C 없이 독립 검증한다.
  - **V2-C**: V2.0 공개 `DieMap`/`DieTile`로 1×1·2×2 테스트 맵을 직접 구성해 V2.0 스텁 색 차이·합성·베벨·박선 보존·`GfxFrameKey.die_view`를 독립 검증한다(최종 무지갯빛 팔레트는 B와 V2.2에서 검증).

> **워커 위생 규칙 (전 단계 필수)**: 모든 Orchestrator와 트랙 워커는 작업 디렉터리·임시 경로·worktree 어디서도 **`rm -rf`를 절대 실행하지 않는다 (NEVER run `rm -rf`)**. 임시 파일은 `std::env::temp_dir()`의 테스트별 개별 파일 정리 또는 RAII로 처리하고, 브랜치·worktree 정리는 지정된 `git` 명령만 사용한다.

---

### 2.3 3단계 실행 흐름

```text
[V2.0 공용 계약 고정 (main, Orchestrator)]
  - src/phys/die_map.rs: DieMap(bounds, width, height, tiles), DieTile, DIE_MAP_MAX_DIM(256),
    die_blend(), build() 스텁, shade_uv() 임시 기판+밀도
  - src/phys/mod.rs & src/scene.rs: PhysicalLayout.die_map & Scene.die_map(Scene::empty -> None)
  - 모든 PhysicalLayout 리터럴(기존 5곳 + V1-A 신규 테스트 포함): die_map: None
  - src/render/{mod,raster}.rs: FrameContext.die_view + rasterize_scene_with_context
    (V1 rasterize_scene_with_visible 시그니처 불변 -> gfx.rs 무수정!)
  - 게이트(fmt / clippy --locked -D warnings / test --locked / bench --no-run) 통과 후 Wave V2.1 분기
        │
        ├──▶ [Wave V2.1 / Track V2-A] feat/v2-smooth-camera
        │      (src/tui/{app,input,ruler,mod,view,modals}.rs, tests/tui_smooth_camera.rs)
        │      - display_camera + render_camera(입력/클릭/n·N/ruler/렌더 일원화)
        │      - 로그 줌 + exp_m1(ln_r==0.0 분기) + 표시 기준 앵커 재고정 휠/1:1 드래그
        │      - 양창 독립 진행 + 전 스냅 경로 정밀 requery + 마감 기반 60fps event_loop
        │      - 통합 pane_optical_active(레이어/불투명도/깊이/픽셀 표면) + D 토글/배지/HELP
        │
        ├──▶ [Wave V2.1 / Track V2-B] feat/v2-die-map
        │      (src/phys/{die_map,gds,def_lef,hier}.rs, tests/phys_die_map.rs)
        │      - LayerId z-가중치, 3상태 Memo 순환 방어, 합성 변환 이방성, 굽은 폴리곤 실면적
        │      - 투영 크기·피치 분해(20x20 채널 보존) + 역격자 O(타일) 조밀 AREF + u64 곱셈
        │      - density 혼합 실리콘 박막 간섭/회절 셰이더 + query_viewport_into(max_depth) 연결
        │      - 104k flat/AREF & 1M AREF 릴리스 광학 벤치마크 테스트(tests/phys_die_map.rs)
        │
        └──▶ [Wave V2.1 / Track V2-C] feat/v2-adaptive-render
               (src/render/{raster,pixel,halfblock,braille,gfx}.rs, tests/render_v2_visuals.rs)
               - 단일 rasterize_scene_with_visible(ctx, visible) 통합 + GfxFrameKey.die_view(interactive 미추가) + SSH 압축 유지
               - pixel::draw_scene <= 7인자(V1 PixelScratch + ctx) + 물리 외곽선 감쇄 + 1px/1-dot 박선 보존(Rect/Polygon)
               - 회로도 전용 줌 선폭(연속 1x 램프) + 오버레이 Tone::Dim 분리 + 광학 배경/베벨/CAD 감쇄
        │
        ▼ (3개 브랜치 main 순차 병합 — 파일 중복 0건 + cargo test --locked 통과)
[Wave V2.2 통합 E2E · 릴리스 광학 성능 검증 & 문서화 (main, Orchestrator)]
  - tests/v2_visual_e2e.rs: 입력/픽스처별 분리 E2E(휠 앵커/LOD, 레이어·깊이·표면·D 토글, STA/RC/DRC 공존, 계층 GDS/OASIS)
  - README.md: Smooth Camera, Zoom-Adaptive Strokes, Optical Die View, D 키바인딩(HELP 대조) 반영
  - 최종 게이트: fmt + clippy(--locked -D warnings) + test(--locked) +
    release phys_hier_perf + release phys_die_map & v2_visual_e2e + bench(--no-run)
```

---

## 3. 가드·과설계 감사 반영 (Added Guards & Left Out)

### Added Guards

| Guard | 일상적 사용에서 도달하는 조건 | 사용자가 보는 결과 |
|---|---|---|
| `smooth_camera` 기본 `false` + 구조적 즉시 스냅 (`tui/app.rs`, `tui/mod.rs`) | 터미널 앱(`run_app`) 최초 칩 열기·실제 창 리사이즈·뷰/모듈 전환·복귀 시, 그리고 헤드리스 테스트 구동 시 | 첫 프레임·모듈 전환·리사이즈는 즉시 정착하고 탐색 조작만 60fps 글라이드; 기존 헤드리스 테스트 100% 호환 |
| 수렴 임계치 스냅 (`0.02`셀 / `0.001` 상대 줌) (`tui/app.rs`) | 팬·줌·센터링 애니메이션이 목표에 충분히 근접했을 때 | 무한 미세 이동을 끝내고 정확히 목표에 스냅해 60fps 타이머를 중단(유휴 CPU 0%) |
| `ln_r == 0.0` 순수 팬 분기 (`tui/app.rs`) | 줌 변화가 정확히 0인 `hjkl`/센터링 팬 시 | `exp_m1`의 `0/0` 나눗셈 없이 정확한 선형 지수 감속 적용 |
| 통합 광학 활성 게이트 (`pane_optical_active` + `all_phys_full` + `max_depth.is_none()`) | 레이어 숨김(`1`–`9`), 불투명도 조정(`o`/`O`), `<` 깊이 제한, 또는 `g`로 `Box`/`Braille` 전환 시 | 숨긴 금속이 유령으로 남거나 미지원 표면에 `[Die]`가 뜨지 않고 즉시 정확한 CAD를 표시하며, 조건 복원 시 자동 복귀 |
| 원격 SSH 세션 Kitty 압축 유지 (`render/gfx.rs`) | SSH(`SSH_CONNECTION`/`SSH_TTY`)로 원격 접속해 Kitty 그래픽으로 부드러운 줌을 조작할 때 | 로컬 비-SHM에서는 압축을 생략해 지연을 줄이고, 원격에서는 기존 zlib 압축을 유지해 9.68 MB/프레임 전송 정체를 방지 |
| `cells.get(top_cell)?`, 양의 경계, 3상태 `Memo` 순환 차단 (`phys/die_map.rs`) | 빈/퇴화 레이아웃, 또는 직접 구성 순환 그래프 테스트 시 | `DieMap::build`가 즉시 `None`을 반환해 하향 재귀에 진입하지 않고 일반 CAD로 안전 표시 |
| 경계/가이드 4종 레이어 제외 (`phys/die_map.rs`) | `DIEAREA`(`prBoundary`)·`ROW`·`BLOCKAGES` 포함 DEF/LEF 파일 열기 | 외곽 박스가 칩 전체를 금속으로 덮지 않음 |
| 물리 박선 1px/1-dot 보존 (`render/{raster,pixel}.rs`) | 축소 화면에서 `0.1 µm` 직선/꺾인 배선의 외곽선이 감쇄되고 채움이 0으로 반올림·누락될 때 | 살아 있는 가느다란 배선이 사라지지 않고 내부 색 저알파 흔적으로 유지 |
| 오버레이 `Tone::Dim` 분리 및 `D` 레이아웃 전용 (`render/{raster,pixel}.rs`, `tui/input.rs`) | 광학·CAD 모드에서 셀을 선택한 채 STA/RC/DRC를 함께 볼 때, 또는 Schematic/P&R 단독 뷰에서 `D`를 누를 때 | 분석 오버레이는 고유 색·알파로 선명 유지; 레이아웃 미표시 시 `D`는 무동작 |

### 감사에서 제거한 불필요한 가드·필드·API
- `DieMap.typical_feature_um` 및 `DieMap::shade_world`: 제품 호출처가 없어 동결 전 삭제.
- `PaneState::display_camera()` 공개 메서드 및 `DieViewMode::is_auto()`: `App::render_camera` 및 직접 비교로 통합.
- `dt` 하한(`0.0`)·상한(`0.25s`) 클램프, `ln_r.abs() < 1e-7` 줌 조기 스냅, `beta.clamp(0.0, 1.0)`: 불필요하거나 줌-팬 불일치·정지 지연 유발 → 삭제.
- `event_loop`의 `4ms` 조건 및 폴링 타임아웃 기반 진행: 250fps 폭주 및 무관한 틱 오발동 유발 → 마감 기한 판정으로 교체.
- `GfxFrameKey.interactive`: 정지 프레임 캐시 미스 유발 → 금지(V1 계약 준수).
- `CellOpticalSummary.has_geometry` bool, `cols * rows > 256` 개수 한도, `cols * rows >= 4` 임의 격자 보너스, `cov.max(1e-6)` 분모: 중복·왜곡·104k 채널 소실 유발 → 삭제.
- `HalfBlock` 박선 보존의 `max_dots >= 1.2` 길이 제한 및 `raster.rs` 회로도 선폭의 중복 2차 clamp, 셰이더 채널 `195` 강제 런타임 클램프: 삭제.

### Left Out, and the Result
- **CLI `--no-smooth-camera` / `--no-die-view` 플래그, 설정 파일(`.toml`), 신규 원격 전송 엔진**: TUI는 기본 부드러운 카메라·`DieViewMode::Auto`·원격 SSH 기존 압축을 사용하며 사용자는 `D` 키로 `CAD`와 전환한다(헤드리스 테스트는 `App::set_smooth_camera`로 제어).
- **3D PBR 법선/동적 커서 광원 추적 및 사용자 정의 다이 팔레트 편집기**: 고정된 상부 사광 기반 2D 박막 간섭·회절 팔레트 1종만 제공해 마우스 이동만으로 픽스맵을 재래스터화하지 않는다.
- **`1`–`9` 레이어 토글 시 `DieMap` 층별 재빌드 캐시**: `DieMap`은 레이아웃 로드 시 1회 불변 `Arc<DieMap>`으로 생성하고, 레이어 필터·불투명도·깊이 제한 중에는 자동으로 정확한 CAD를 보여 주므로 별도 재빌드 캐시 없이도 숨긴 금속이 즉시 사라진다.
- **SVG 내보내기(`e` / `sililand export`)에 광학 다이 래스터 임베딩**: SVG 출력은 기존과 동일하게 순수 벡터 CAD 도형만 내보내 `tests/render_export.rs`와 무한 확대 인쇄 품질을 유지한다.
- **`Box`/`Braille` 광학 다이 배경 및 `HalfBlock`/`Braille` 회로도 줌 비례 선 두께**: `Box`·`Braille`은 기존 글리프·외곽선을 유지하고 `[Die]` 배지를 표시하지 않으며, `HalfBlock`은 2-dot 버스 계약을 유지한다(`tests/render_surfaces.rs:533`).
- **카메라 관성(플릭/모멘텀) 및 키프레임 큐**: 무상태 지수 감속(`tau = 0.055s`)만 사용해 방향 전환 시 즉각 반응하고 오버슈트가 없다.

---

## 4. 트랙별 워커 Brief

### Brief V2.0 — Orchestrator (`main`, Wave V2.1 분기 전 선행 1커밋)
```text
Goal: Freeze the Phase V2 shared contracts (`DieMap`, `DieTile`, `DIE_MAP_MAX_DIM`, `die_blend`, `PhysicalLayout.die_map`, `Scene.die_map` in `Scene::empty`, `FrameContext.die_view`, and `rasterize_scene_with_context`) while keeping V1's `rasterize_scene_with_visible` and `gfx.rs` untouched so all three Wave V2.1 tracks build and test independently with zero file overlap.
Size: core about 85 lines (excluding test struct-literal updates); stop and report if new/rewritten product code reaches 255 lines
Don't: add any Cargo dependency; use `unsafe`; add unused `typical_feature_um` or `shade_world`; change `PhysShape`/`CellRef`/`SceneItem`/`Primitive` sizes; modify `src/render/gfx.rs` or V1's `rasterize_scene_with_visible` signature; change the public 5-argument signature of `rasterize_scene`; touch `src/tui/{app,input,ruler,mod,modals}.rs`, `src/phys/hier.rs`, or `src/render/{pixel,halfblock,braille}.rs`; add states, receipts or flags for re-runnable actions or checks not in Done when; NEVER run `rm -rf`
Done when:
  - `src/phys/die_map.rs` defines `DIE_MAP_MAX_DIM = 256`, `DieTile` (`density: u8, stack_height: u8, anisotropy: i8, grating: u8`), `DieMap` (`bounds: Aabb, width: u16, height: u16, tiles: Vec<DieTile>` deriving `Debug, Clone, PartialEq`), final `die_blend(bounds: Aabb, camera: &Camera, area: Rect) -> f32` (returns `0.0` on empty area; smoothstep `1.0` at `ratio <= 1.4` to `0.0` at `ratio >= 4.5`), `DieMap::build(&PhysicalLayout) -> Option<Self>` stub returning `None`, and minimal non-background `DieMap::shade_uv(&self, u: f32, v: f32) -> Rgba` placeholder (`#0d111a` substrate + density tint).
  - `src/phys/mod.rs` exports `die_map` and `{DIE_MAP_MAX_DIM, DieMap, DieTile, die_blend}`, adds `pub die_map: Option<Arc<DieMap>>` and `pub fn build_die_map(&mut self)` to `PhysicalLayout`; EVERY `PhysicalLayout` struct literal in the repository (verified via `git grep "PhysicalLayout {"`, including `gds.rs`, `def_lef.rs`, `pnr/def_export.rs`, `tests/phys_hier_perf.rs`, and any V1-A test literals) initializes `die_map: None`.
  - `src/scene.rs` adds `pub die_map: Option<Arc<DieMap>>` to `Scene` and initializes `die_map: None` in `Scene::empty()` (inherited by `Scene::new()`).
  - `src/render/mod.rs` adds `pub die_view: bool` to `FrameContext` (`#[derive(Default)]` -> `false`) and re-exports `rasterize_scene_with_context`; `src/render/raster.rs` adds `pub fn rasterize_scene_with_context(..., _ctx: FrameContext) -> DynamicImage` delegating to V1's untouched `rasterize_scene_with_visible(..., &mut Vec::new())`, with public 5-arg `rasterize_scene` delegating to `rasterize_scene_with_context(..., FrameContext { die_view: true, ..FrameContext::default() })` (documenting the default difference).
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, and `cargo bench --no-run` pass.
Objections: one section in the report, with file:line evidence
```

### Brief V2-A — Track V2-A (`feat/v2-smooth-camera`, 부드러운 카메라 · 표시 좌표 입력/자 · 60fps 마감 루프 · `D` 토글)
```text
Goal: Implement the frame-rate-independent smooth camera engine with display-camera-consistent input/ruler/rendering, anchor-stable consecutive wheel/key zoom and 1:1 drag, complete settle requery paths, deadline-based 60fps `event_loop`, zoom LOD hysteresis, unified pixel-surface/layer-aware optical activation, and the `D` toggle across `src/tui/{app,input,ruler,mod,view,modals}.rs`, verified in `tests/tui_smooth_camera.rs` and internal `app.rs` tests.
Size: core about 235 lines; stop and report if new/rewritten product code reaches 705 lines
Don't: default `smooth_camera` to `true` in `App::new*`/`blank`; expose a separate stale public `PaneState::display_camera()`; add test-only public accessors; add `dt` lower/upper clamps, `< 1e-7` zoom-snap mismatch, `beta.clamp`, or fixed 16ms/4ms/poll-timeout camera advances; short-circuit left/right pane updates with `||`; modify P&R/Flow `needs_tick()`/`tick_interval()`/`tick()`; change `PAN_X`, `PAN_Y`, `OVERSCAN`, or `ZOOM_STEP`; insert `HELP` between `P`..`( / )`; edit any file outside `src/tui/{app,input,ruler,mod,view,modals}.rs` and `tests/tui_smooth_camera.rs`; add states, receipts or flags for re-runnable actions or checks not in Done when; NEVER run `rm -rf`
Done when:
  - `PaneState` holds `display_camera: Camera` with internal `snap_display()`, `camera_differs()`, and `step_display(dt)` (`tau = 0.055s`, pure pan `beta = alpha` ONLY when `ln_r == 0.0`, otherwise log-zoom `cur.zoom * (alpha * ln_r).exp()` + `beta = (-alpha * ln_r).exp_m1() / (-ln_r).exp_m1()`, settle snap at `< 0.02` cells and `< 0.001` relative zoom).
  - `App` defaults `smooth_camera = false`, exposes `set_smooth_camera(bool)`, `camera_animating() -> bool`, `pane_animating(bool) -> bool`, `render_camera(bool) -> Camera`, and `advance_camera(Duration) -> bool` (advancing both active panes independently without short-circuiting, returning `true` on the final settle frame).
  - Exact `requery()` key check runs after finalizing `display_camera` and `pane_animating(right)` on EVERY settle/snap path: `advance_camera` settle (even if the other pane still animates), `set_smooth_camera(false)`, `goto`, `set_view`, `reload`, actual non-empty resize in `set_canvases`, and first valid `fit_pane` (`was_fitted` read before assigning `fitted = true`). While `pane_animating(right)` is true, `requery()` reuses cached overscanned `Scene` when metadata matches, `inside(area)` holds, and `camera.zoom / last_queried_zoom` is in `[0.65, 1.60]`; when settled, exact key check applies (still reusing overscanned `Scene` on small pure pans).
  - Interactive input matches display pixels: `self.render_camera(right)` is used for mouse click `hit_test` + tolerance denominator `0.75 / cam.zoom` and ruler clicks (`input.rs`), `n`/`N` viewport bounds (`input.rs`), and `ruler_at_center` (`ruler.rs`). Wheel zoom (`WHEEL_ZOOM_STEP = 1.15`) and `+`/`-` anchor world point `P = render_camera.screen_to_world(sx, sy)` and set target `offset = P - s / z1` (where `z1` multiplies target zoom clamped to `[MIN_ZOOM, MAX_ZOOM]`, superseding unfinished pan). Left-mouse drag rebases from `render_camera` on first actual movement (`pane.record(true)` preserved) and tracks 1:1 with `snap_display()`. `pane.camera` keeps target & `CameraHistory` semantics intact.
  - `run_app` calls `app.set_smooth_camera(true)`. `event_loop` runs an immediate first step on gesture start, sleeps for `min(CAMERA_FRAME.saturating_sub(last_anim.elapsed()), next_work_remaining)` (never fixed 16ms after draw), caps event batching at deadlines without dropping read events, advances camera by actual elapsed `dt` only when the deadline arrives, runs reloads/`restarted`/`tick()` in the same iteration, and clears `last_anim = None` on settle (blocking wait when idle).
  - `DieViewMode` (`#[default] Auto`, `Cad`, re-exported from `tui/mod.rs`) lives on `LayoutState`. `App::pane_optical_active(right)` is true ONLY when `pane_view(right) == ViewMode::Layout`, `die_view == DieViewMode::Auto`, `max_depth.is_none()`, surface is `HalfBlock | Kitty | Sixel`, `scene.die_map.is_some()`, and all physical layers (`id.is_physical()`) in `scene.layers` have `visible && opacity == 255`.
  - `D` (non-repeating, when `layout_shown()`) toggles `Auto <-> Cad` with status distinguishing `"Die view: Auto (optical)"`, `"Die view: Auto (CAD active)"`, and `"Die view: CAD"`. `view.rs` computes left/right cameras and `FrameContext` values before borrowing surfaces, renders canvas/ruler/minimap/`Zoom:` via `render_camera`, passes `interactive: pane_animating(right)` and `die_view: pane_optical_active(right)`, and shows 8-col ` ─ [Die]` (only when `pane_optical_active(layout_right)` and `die_blend > 0.05`) or ` ─ [CAD]` (when `Cad`) in `top_line` without hiding `DRC:`. `modals.rs::HELP` inserts `("D", "Layout: toggle optical die / CAD view")` after `("( / )", ...)` and before `("e", ...)`.
  - `tests/tui_smooth_camera.rs` + internal `app.rs` test verify: log-zoom & `< 1e-6` anchor stability across chained and cursor-moved wheel zooms, 1:1 drag & display-camera click/ruler/`n`/`N`, independent two-pane settle & all snap requery paths, zoom LOD hysteresis vs exact settle check, `FrameContext.{interactive, die_view}` on both panes (pixel surface vs `Box`/`Braille`), injected `DieMap` `[Die]`/`[CAD]` badge + layer-hide/opacity/depth auto-suspension/resume, relative `HELP` order `"( / )" < "D" < "e"`, and `D` no-op outside Layout/Split.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked` pass.
Objections: one section in the report, with file:line evidence
```

### Brief V2-B — Track V2-B (`feat/v2-die-map`, `DieMap` 정확 계층 빌더 · 실리콘 셰이더 · 릴리스 광학 벤치마크)
```text
Goal: Implement the resolution-aware `DieMap::build` and silicon micrograph iridescent `DieMap::shade_uv` in `src/phys/die_map.rs`, build `die_map` on indexed GDSII/OASIS/DEF loads, attach/clear `scene.die_map` in `PhysicalLayout::query_viewport_into`, and verify correctness + release 104k/1M benchmarks in `tests/phys_die_map.rs`.
Size: core about 340 lines; stop and report if new/rewritten product code reaches 1,020 lines
Don't: add any Cargo dependency or `unsafe`; use a naive `cols * rows > 256` cutoff, `u32` axis multiplication, arbitrary `cols * rows >= 4` grating boost, redundant `has_geometry` bool, or `cov.max(1e-6)` on empty tiles; double-transform `r.parent_bbox`; iterate million-instance dense `AREF` loops per instance; change `Scene.items` or `summary_box` output in `hier.rs`; build `DieMap` on `index == false` or `export_scene`; exceed `256 x 256` tile grid; edit any file outside `src/phys/{die_map,gds,def_lef,hier}.rs` and `tests/phys_die_map.rs`; add states, receipts or flags for re-runnable actions or checks not in Done when; NEVER run `rm -rf`
Done when:
  - `DieMap::build` checks `layout.cells.get(layout.top_cell)?` and positive bounds, builds an aspect-fitted grid (`max(width, height) == 256` max, each `>= 1`), excludes `prBoundary`/`rows`/`placementBlockage`/`routingBlockage` (case-insensitive), normalizes layer `z_order` in `f64` once per layer indexed by `LayerId`, and computes linear per-area bottom-up `CellOpticalSummary` using a single 3-state `Memo::{Visiting, Done(CellOpticalSummary)}` (returning `None` immediately on cycle without entering top-down recursion; empty/label-only/guide-only cells contribute `0.0`).
  - Top-down accumulation respects the transform contract: `parent.apply_aabb(r.parent_bbox)` for ref bounding boxes, `Affine2d::from_gds(...).then(parent)` for child shapes/single-instance size/anisotropy (pure X reflection keeps H/V sign, 90°/270° flips sign, nested refs decided from composed matrix), parent-space array steps, single `chip_aabb_to_world` Y-flip before tiling, non-square per-axis grating check, and real-area weighting/coverage for bent `Polygon` ribbons (avoiding 80% L-shape bbox overestimate).
  - Array handling uses `u64` axis counts (`u64::from(r.cols()) * u64::from(r.rows())`) and projected tile size/pitch: large-cell arrays (e.g. 104k 20×20 benchmark with 11.8-tile cells and 1.04-tile channels) recurse to preserve channels; sparse small-cell arrays splat only onto occupied instance tiles; dense tiny arrays splat tile-wise in O(covered tiles) using inverse-lattice bounds (no filled empty corners on skewed arrays) and lattice occupancy fraction. Beer-Lambert normalization runs once per tile only where `cov > 0.0`.
  - `DieMap::shade_uv(u, v)` bilinearly samples tiles (clamping `1×N`/`N×1` neighbors), outputs `#0d111a` for bare silicon (`density == 0`), mixes toward the 4-stop iridescent silicon micrograph palette (modulated by `stack_height`, `anisotropy`, `grating`, and grazing angle `(u, v)`) by normalized `density`.
  - `gds.rs::build_physical_layout` (`index == true`, covering GDSII & OASIS) and `def_lef.rs::read_def` (right after `build_index()` when `index == true`) call `layout.build_die_map()`; `hier.rs::PhysicalLayout::query_viewport_into` sets `scene.die_map = if max_depth.is_none() { self.die_map.clone() } else { None };` on every query (`export_scene` keeps `die_map: None`).
  - `tests/phys_die_map.rs` verifies: `sample_chip.gds`, `alu_icc2.def`, `alu_top.oas`; empty/degenerate/label-only/guide-only/cyclic layouts; `query_viewport` and `query_viewport_into` `Arc::ptr_eq` sharing + `Some(A) -> Some(B) -> None` overwrite + `max_depth: Some(0) -> None`; 20×20 `AREF` channel preservation vs flat layout; pure X reflection vs 90°/270° anisotropy rotation; H-vs-V sign & stack-height ordering; `1×N`/`N×1` bilinear shading & `density == 0` -> `#0d111a`; `1000×1000` (1M) dense `AREF` (`<= 262,144 B` tiles and `< 5 ms` under `#[cfg(not(debug_assertions))]`); and real release 104k flat + 20×20 `AREF` tests (reusing `tests/common/gds_gen.rs`) measuring unindexed `DieMap::build` separately from indexed load + `die_view: true` render across `fit`, mid-zoom, and CAD frames.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, and `cargo test --release --locked --test phys_die_map` pass.
Objections: one section in the report, with file:line evidence
```

### Brief V2-C — Track V2-C (`feat/v2-adaptive-render`, 적응형 선 두께 · 박선 보존 · 오버레이 분리 · 광학 렌더 & Gfx 통합)
```text
Goal: Unify `raster.rs` + `gfx.rs` around one internal `rasterize_scene_with_visible(ctx, visible)` body, add `GfxFrameKey.die_view` (NEVER `interactive`) and remote SSH compression retention, implement zoom-adaptive physical outline attenuation with 1px/1-dot thin-wire preservation (`Rect` & `Polygon`), schematic-only zoom-scaled strokes (smooth 1x ramp), overlay `Tone::Dim` separation, and `DieMap` optical background + die-edge bevel + CAD attenuation across `src/render/{raster,pixel,halfblock,braille,gfx}.rs`, verified in `tests/render_v2_visuals.rs`.
Size: core about 260 lines; stop and report if new/rewritten product code reaches 780 lines
Don't: add `interactive` to `GfxFrameKey`; drop V1's `&mut self.visible` reuse in `GfxSurface::render`; exceed 7 arguments on `pixel.rs::draw_scene`; scale stroke width on P&R or `is_overlay()` layers; force overlay native alpha (RC 210, DRC 64/96) to 255; alter schematic `zoom == 1.0` raster output, `HalfBlock` 2-dot bus width, general `Pen` fill tests (`pixel.rs:467-503`), or Braille outlines (`!C::FILLS`); restrict thin-wire fallback by `max_dots >= 1.2` or draw bbox diagonals for bent ribbons; edit `src/phys/*`, `src/tui/*`, or `src/render/mod.rs`; add states, receipts or flags for re-runnable actions or checks not in Done when; NEVER run `rm -rf`
Done when:
  - `src/render/raster.rs` extends the single internal `rasterize_scene_with_visible(..., ctx: FrameContext, visible: &mut Vec<(i32, usize)>) -> DynamicImage` shared by 5-arg `rasterize_scene`, 6-arg `rasterize_scene_with_context`, and `GfxSurface::render` (preserving `&mut self.visible` reuse).
  - Both `raster.rs` and `halfblock.rs` compute `die_mix` only when `ctx.die_view && all_physical_layers_full(scene) && scene.die_map.is_some()`. When `die_mix > 0.0`, they evaluate unclipped-die-relative pixel/dot-center `(u, v)` incrementally over clipped viewport bounds via `die.shade_uv(u, v)`, blend over `BACKGROUND` by `die_mix`, draw a visible 1px / 1-dot die-edge bevel (`#263044`) along visible die perimeter edges, attenuate filled physical CAD shapes by `(1.0 - 0.85 * die_mix)` and unfilled physical outlines (`summary_box`, `fill: None`) by `(1.0 - 0.55 * die_mix)`, and leave `is_overlay()`, `Tone::Bright`, labels, and non-physical items unattenuated.
  - Both `raster.rs` and `pixel.rs` exclude `item.layer.is_overlay()` from `Tone::Dim` (`Tone::Dim if item.layer.is_overlay() => Tone::Normal`) while preserving native overlay alpha.
  - Physical outline attenuation applies to `item.layer.is_physical() && fill.is_some() && tone != Tone::Bright` (`< 2.0 px` skip / `2..6 px` linear ramp on `raster.rs`; `< 1.2 dots` skip / `1.2..3.6 dots` linear ramp on `HalfBlock`; untouched on `Braille`). Whenever a live thin physical `Rect` or `Polygon` (straight or bent ribbon) would otherwise vanish to 0 coverage on `raster.rs` or `HalfBlock`, a minimum 1px / 1-dot low-alpha interior-color trace is drawn along the `Rect` centerline or actual `Polygon` path (no duplicate overdraw, no bbox diagonal).
  - `raster.rs` scales strokes ONLY for schematic `LayerId::BUSES` (`r.line * 2.5 * zoom_scale`), `LayerId::WIRES` (`HAIRLINE` for `zoom <= 1.0`, smooth continuous ramp from `1.0` above `zoom == 1.0`), and `Primitive::Symbol` outlines (`(r.line * 1.5 * zoom_scale).max(1.0)`), matching existing `zoom == 1.0` output exactly.
  - `pixel.rs::draw_scene` stays `<= 7` arguments (reusing V1 `PixelScratch` + `ctx: FrameContext`), updated in `halfblock.rs` and `braille.rs`.
  - `src/render/gfx.rs` adds ONLY `die_view: bool` to `GfxFrameKey`, calls `rasterize_scene_with_visible(..., ctx, &mut self.visible)`, detects remote SSH (`SSH_CONNECTION` / `SSH_TTY`) in `GfxSurface::new`, and keeps `compress = self.compress && (self.remote || !ctx.interactive)`.
  - `tests/render_v2_visuals.rs` verifies: physical outline skip & fade on `raster` and `HalfBlock` (checking `HalfBlock` cell `.bg(...)` colors); thin-wire visibility for `Rect` & straight/bent `Polygon` (horizontal, vertical, half-dot shifted, `Auto` & `Cad`); schematic-only zoom stroke scaling (confirming P&R and `is_bus` DRC Edge unchanged, `zoom == 1.0` parity, smooth 1-bit ramp); overlay non-dimming during selection with native alpha preserved; `DieMap` optical background + visible bevel (including 40-dot `HalfBlock`) + hidden/faded physical layer optical bypass + off-screen clipped UV continuity + `die_view: false` CAD bypass; and `GfxSurface` retransmission on `die_view` flip + cache hit on `interactive` transition + SSH compression retention.
  - All existing `tests/render_surfaces.rs`, `tests/render_export.rs`, `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked` pass.
Objections: one section in the report, with file:line evidence
```

### Brief Wave V2.2 — Orchestrator (`main`, Wave V2.1 전 트랙 병합 후)
```text
Goal: Merge `feat/v2-smooth-camera`, `feat/v2-die-map`, and `feat/v2-adaptive-render` sequentially into `main`, add input-separated end-to-end tests in `tests/v2_visual_e2e.rs`, update `README.md`, and run the full verification + release optical performance gates.
Size: core about 20 product-code lines (integration glue only, excluding tests and README.md); stop and report if new/rewritten product code reaches 60 lines
Don't: loosen any existing test or performance threshold (`< 33 ms` / `< 250 MiB` in `tests/phys_hier_perf.rs`); modify `tests/phys_hier_perf.rs`; add runtime dependencies or `unsafe`; break SVG determinism (`tests/render_export.rs`); lump contradictory pan/zoom/DRC assertions into one test; NEVER run `rm -rf`
Done when:
  - All three Wave V2.1 branches merge cleanly into `main` with zero file conflicts.
  - `tests/v2_visual_e2e.rs` verifies split scenarios:
    (1) wheel zoom & smooth glide on `sample_chip.gds`/`alu_top.oas` (`< 1e-6` anchor stability across chained & cursor-moved zooms, `interactive` transitions, LOD hysteresis reuse & settle requery, `die_blend` 1.0 -> mid -> 0.0 cross-fade);
    (2) layer hide (`met1`), opacity (`o`/`O`), depth (`<`), surface switch (`Box`/`Braille` hides `[Die]`), and `D` toggle (` ─ [Die]` <-> ` ─ [CAD]`, Kitty `GfxSurface` retransmission, `HalfBlock` `.bg(...)` + bevel inspection) on `alu_icc2.def` + LEF;
    (3) STA + SPEF RC + DRC overlay coexistence in `Auto`/`Cad` and while selecting a cell, plus `)` DRC jump rebuilding scene via `bump_overlay()` (`alu_icc2.def` + LEF + RTL + STA/SPEF/DRC);
    (4) real indexed GDS/OASIS `DieMap` build, `query_viewport_into` `Arc::ptr_eq`, and `max_depth: Some(0)` clearing `die_map`.
  - `README.md` documents Smooth Camera transitions, Zoom-Adaptive Strokes, Optical Iridescent Silicon Die View, and the `D` keybinding matching `modals.rs::HELP`.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, `cargo test --release --locked --test phys_hier_perf`, `cargo test --release --locked --test phys_die_map --test v2_visual_e2e`, and `cargo bench --no-run` all pass.
Objections: one section in the report, with file:line evidence
```

---

## 5. 기존 테스트 호환성 매트릭스 (회귀 방어 참조표)

Wave V2.1 워커들이 구현 중 실수로 깨뜨리기 쉬운 기존 단언과 V2의 방어 계약을 한눈에 대조한다.

| 기존 테스트 (`file:line`) | 핵심 단언 | V2 보존 계약 |
|---|---|---|
| `src/tui/app.rs:1352-1370` (`small_pans_reuse_the_overscanned_query_until_the_view_leaves_it`) | `PAN_X`·`OVERSCAN` 스텝 수 일치, `press('+')` 직후 `scene_gen` 즉시 갱신 | `PAN_X`/`OVERSCAN` 불변; `smooth_camera == false`이면 `pane_animating == false` → 정확한 키 비교로 순수 소폭 팬 재사용 & `+` 즉시 재조회 |
| `tests/tui_integration.rs:359-391` | `+`, `-`, `-`, `ScrollUp`×2 후 `camera.zoom > z`, 드래그 방향, `fit` 표시 | `ZOOM_STEP = 1.25`, `WHEEL_ZOOM_STEP = 1.15` (`1.15² = 1.3225 > 1.25`), 드래그 기록/방향 보존 |
| `tests/pnr_integration.rs:313-371` & `tests/flow_runner.rs:1237-1239` | P&R/Flow `needs_tick()` 및 `tick_interval()` (`15..250ms`/`33ms`/`100ms`) | 카메라 60fps 틱은 `event_loop` 전용 `last_anim` 시계와 마감 잔여 시간으로 완전 분리 |
| `tests/render_surfaces.rs:533-574` (`zoomed_in_diagonal_keeps_its_slope_through_the_screen`) | `zoom = 1e8`에서 `HalfBlock` 버스가 정확히 2-dot 폭 | `pixel.rs`의 회로도 `is_bus` 2-dot 폭 무변경(줌 비례 두께는 `raster.rs` 회로도 전용) |
| `tests/render_surfaces.rs:604-620, 746-810` | `raster` `double_border` 안쪽 테두리 유무, `LayerId::BLOCKS` `0.1px` 사각형의 `tiny-skia` 픽셀 일치(`<= 4`) | 외곽선 감쇄는 `item.layer.is_physical()`만 대상, `zoom == 1.0` 회로도 선 두께·inset 불변 |
| `tests/render_surfaces.rs:993-1160` | Kitty/Sixel 세대 0·캐시 적중·가림 미스·이전 ID 삭제·Sixel 원점 복귀 | `GfxFrameKey`에 `die_view`만 추가(`interactive` 금지), `scene_gen == 0`·가림·Sixel 처리 무변경 |
| `src/render/pixel.rs:467-503` | 일반 `Pen::fill_rect`/`Pen::fill` 중심 샘플링 규칙 | 박선 1-dot 보존은 물리 아이템 패스에만 국한해 일반 `Pen` 채움 규칙 무변경 |
| `tests/phys_hier_perf.rs:27-36, 570-592, 1005-1064` | `SceneItem <= 64 B`, `Primitive <= 48 B`, `PhysShape <= 56 B`, `CellRef <= 96 B`, `tiny_array` 1개 `summary_box`, 릴리스 `< 33 ms` / Linux `VmHWM < 250 MiB` | `DieMap`은 `PhysicalLayout`/`Scene`에만 `Arc`(타일 `<= 262,144 B`), `hier.rs` 아이템 불변, 릴리스 광학 게이트는 `tests/phys_die_map.rs`에 별도 구축 |
| `tests/synopsys_tui.rs:469`, `tui_sta.rs:581`, `tui_spef_rc.rs:504`, `tui_drc.rs:474`, `tui_integration.rs:652` | `P`→`t`→`{/}`→`x`→`w`→`V`→`(/)` 인접 행 번호 및 24행 `End` 스크롤 | `("D", ...)`를 `("( / )", ...)` 직후·`("e", ...)` 전에 배치(총 40행, `End` `18..40`에 `P`와 `D` 공존); 테스트는 상대 순서 `"( / )" < "D" < "e"` 검증(V3 `T` 호환) |
| `tests/tui_drc.rs:187-307`, `tests/phase4_integration.rs:214-277`, `tests/render_export.rs` | Split 점프(`)`/`z`/`e`), STA+RC+DRC 공존, 160열 배지, 레이어 편집 세대, 결정론적 SVG 출력 | `pane.camera` 즉시 갱신 유지, ` ─ [Die]`/` ─ [CAD]` 8열 배지(`DRC:` 우선), 레이어 편집 시 세대·항목 유지, `export_svg`는 `die_map` 미사용 |
