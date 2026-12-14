# `sililand` Phase V3 구현 계획서 (v2.0)

본 문서는 Phase V1·V2 병합 완료 후 수행하는 **Phase V3 (스마트 라벨 가시성 · 2D 충돌 회피 · 박스 클리핑 · 픽셀 백드롭 · 인터랙티브 `T` 토글)** 병렬 실행 계획서다.  
제품 방향은 **축소·고밀도 회로도와 물리 레이아웃에서도 읽히는 선명한 시각화**다 — *"`README.md:36-38`처럼 53% 줌에서 `[31:0]`·핀 라벨·모듈 제목이 뒤엉키고(`u_dec : decoder:0]`, `insalu_op`, `clrdata1`), 다중 도형/다층 DEF 포트가 동일 라벨을 겹쳐 찍거나 레이어 필터에 의해 라벨을 잃으며, 밝은 메탈·V2 무지개빛 다이(optical die) 위에서 글자가 뭉개지는 문제를 렌더 파이프라인 단일 엔진(`LabelPlacer`)으로 해소하기"*.

- **기준 커밋**: `main` (`858af30` + Phase V1·V2 병합본, Rust Edition 2024, `[lints.rust] unsafe_code = "forbid"`)
- **신규 런타임 의존성**: **0건** (`Cargo.toml`·`Cargo.lock` 불변, `unsafe_code = "forbid"` 유지, 정적 `musl` 빌드 영향 없음)

---

## v2.0 개정 이력 (`docs/REVIEW_V3.md` 전수 반영)

| 검토 항목 | v1.0 문제 | v2.0 확정 변경 |
|---|---|---|
| **필수 #1** (Clippy 게이트) | V3.0 미사용 스텁 `dead_code`, V3-C `needless_update`, `draw_scene`/`draw_placed_labels` 8인자 `too_many_arguments` | V3.0에서 `BoxScratch`에 `LabelPlacer` 스텁과 `LabelMode::Off`를 즉시 배선(미사용 V3-A 내부 필드·티어는 V3.0에 두지 않음); V3-C는 5필드 모두 채운 `view.rs` 리터럴 2곳에서 `..FrameContext::default()` 제거; `PixelScratch`/`RasterScratch` 도입으로 모든 렌더·라벨 함수 `<= 7`인자 유지; `Painter::label`/`draw_label` 삭제 시점을 V3-B로 명시 |
| **필수 #2** (트랙 독립 검증) | `mod labels`가 비공개라 `tests/label_placer.rs`가 내부 타입 접근 불가(`E0603`), `tests/tui_labels.rs`가 오른쪽 `Spy` 주입 불가 | `LabelPlacer` 단위 테스트(티어·충돌·클리핑·선택·광학 조건·단일 열)는 `src/render/labels.rs` `#[cfg(test)]`에 배치하고 `tests/label_placer.rs`는 공개 DEF 로드/내보내기·`render_box`에 집중; 양쪽 팬 `FrameContext` + Split `Port↔Net` `Spy` 테스트는 V3-C 소유의 `src/tui/app.rs` `#[cfg(test)]`에 배치; 전 서피스·픽셀 결합 E2E는 Wave V3.2 `tests/v3_label_e2e.rs`에서 검증 |
| **필수 #3** (V1↔V2↔V3 캐시·래스터 계약) | `GfxFrameKey`에 `interactive` 포함 모순, `GfxSurface`의 V1 `visible` 스크래치 재사용과 공개 6인자 `rasterize_scene_with_context` 불일치 | `GfxFrameKey = { scene_gen, camera, highlight, area, font_size, die_view, label_mode }` 고정(**`interactive` 제외**, 압축 선택 전용); 공용 내부 본문 `rasterize_scene_into(..., ctx, &mut RasterScratch { visible, placer })` 1개를 5인자 `rasterize_scene`, 6인자 `rasterize_scene_with_context`, `GfxSurface::render`가 공유 |
| **필수 #4** (4대 선택 승격 & 숨김 레이어 분리) | 버스 폭 `[31:0]`·P&R 외곽 핀·Split `Port↔Net` 선택 승격 누락, `Blocks` 레이어 숨김 시 제목이 버스로 오인 | 4대 선택 원천 모두 처리(① 회로도 `PORTS`/`BLOCKS`/`Symbol`/`assign` `Aabb::contains`, ② `[31:0]` 접점 `(pos.x-1, pos.y+1)`로 드라이버 박스·`BUSES` 넷 연결, ③ P&R `PNR_LABELS` 직전 `PINS` 마커 `Port` 참조 연결, ④ `view.rs::pane_highlight`로 Split 물리 팬 `Port→Net` 해석); 소유권·역할 판별을 `scene.items` 기준으로 분리해 레이어 숨김 오분류 및 `!boxes.is_empty()` 예외 제거 |
| **필수 #5** (`OwnerBox` 비용 & 물리 외곽 선택) | 단일 열 회로도 $O(N^2)$·`partition_point` 경계 `i == len` 오류, LEF `OBS`/배선 사각형 오매칭 | 회로도/P&R 방출 순서 $O(1)$ 직전-박스 고속 경로 + 축-적응(`min_x`/`min_y`) `prefix_max` 이진탐색(`i > 0; i -= 1` 경계 수정, 정직한 $O(\log N + k)$ 계약·긴 단일 열 테스트); 물리 박스는 `PhysicalCell`/`Instance`만 등록하고 `prBoundary` 외곽(차선 `fill: None` 요약 박스)만 사용하며 LEF `OBS`·핀 내부 사각형·배선 사각형 제외, LEF 없는 좌측 라벨은 원앵커 무절단 유지 |
| **필수 #6** (부호 언더플로 & 축소 화면 컬링) | `0_i32.saturating_sub(1) == -1` 언더플로, `visible_items_into` 월드 폭 선컬링으로 축소 시 좌/우 걸친 라벨 탈락 | 행 범위 검사 및 가시 열 교집합 `[col.max(0), (col+len).min(w))` 산출 **후** `usize` 변환, 그다음 `c0.saturating_sub(1)..(c1+1).min(w)` 여백 검사 및 `[c0..c1)` 기록; 가시 레이어 `Primitive::Label` 후보는 `scene.items`에서 **화면 셀 범위**로 수집(`All`은 현재 `Scene`의 질의 후보 대상임을 명시) |
| **필수 #7** (박스 내부 높이 & `MUX` 충돌) | 53% 줌에서 내부 높이 미검사로 테두리 덮어쓰기, 선택 핀이 박스 이탈·`MUX` 반쪽 훼손 | 내부 폭(`inner_w >= 1`) **및** 내부 높이(`inner_h >= 1`) 동시 검사(제목 행이 `by0`에 닿으면 `inner_h >= 1`일 때 `by0 + 1`로 보정); 고정 `inner < 6`·`bh < 3` 컷 삭제; 선택 핀은 줌 숨김만 우회하고 박스 경계·2D 충돌 유지; `Symbol` 텍스트 셀을 `Overlay` 뒤·`Selected` **앞**에 예약해 `MUX` 훼손 차단 |
| **필수 #8** (재현 가능한 E2E 좌표 & `TEXT`/래스터 검증) | `120×40`(캔버스 `54×36`) 전체 fit `0.53`에서 `u_dec` 화면 밖, DEF에 없는 `TEXT` 검증, `rasterize_scene`에 `T`/`D` 인자 부재 | `02_alu_hier.v` E2E를 `u_dec` 중심 `(32.5, 6.0)` · `zoom = 0.53` (`54×36` 캔버스)에 명시 고정해 생존 라벨(`"u_dec : d…"` + 선택 시 `"instr"`, `0.75`에서 `"instr"`·`"alu_op"` 공존) 양성/음성 검증; 물리 `TEXT`는 `alu_top.oas` / `sample_chip.gds`로 검증; 래스터 `T`/`D`는 `rasterize_scene_with_context` 픽셀·백드롭 대조 |
| **필수 #9** (다층 DEF `+ PORT` 레이어 필터 보존) | 첫 도형 레이어 고정 시 `met1` 숨김 때 `met3` 포트 이름 소실 | 박싱된 `PhysLabel`(`src/phys/mod.rs`)에 `pub(crate) port_id: Option<u32>` 추가(**`PhysShape == 56 B` 변화 0 B!**); `def_lef.rs::DefBuilder::port`가 포트가 걸친 고유 레이어마다 `union_bbox.center()`에 동일 `port_id` 라벨 방출; `hier.rs::Walk`가 `port_id`로 첫 가시 레이어 1회만 방출(둘 다 켜면 1개, 하나만 켜면 1개, 모두 끄면 0개, 별개 `+ PORT`는 `["b","b"]` 유지); `src/phys/{mod,hier}.rs`를 Track V3-A 독점 소유에 추가 |
| **필수 #10** (래스터 필 셀 사각형 한정) | `±2px`/`±1px` 바깥 여백이 인접 비라벨 셀·배선을 어둡게 침범 | 어두운 반투명 필(`Rgba(10,12,18,185)`)을 정확히 `[col*fw .. (col+len)*fw) × [row*fh .. (row+1)*fh)` 라벨 셀 사각형 안으로 한정(바깥 여백 0px), 공백 전용 라벨 생략, 글리프 직전 도색 |
| **권고 #1–#5 & 가드 감사** | 근거 없는 물리 `1/8` 과밀·`0.25` 일괄 컷, 동률 규칙·오버레이 색 모호, 전각/도움말/문서·성능 과장, `tempfile` 미설치 | 물리 `1/8` 과밀 컷·`0.25` 컷 삭제(실제 광학 배경을 그리는 `HalfBlock`/`Raster`의 `ctx.die_view && die_blend > 0.35` 억제 + 전 배율 2D 셀 충돌만 유지); `Overlay > Selected` 동률 우위 및 오버레이 고유색 유지; 1 `char` = 1 셀 규약·`'…'` `[0x40,0,0x40,0,0x40]` 명시; `HELP` 41행(`D=33, T=34, e=35, ..., Search=40`, 폭 `66`)·실제 테스트 열 폭·`README.md` 5필드 `FrameContext` 및 `D` 중복 금지; "0 ns"/"0 alloc"/"23프레임" 과장 삭제; `CARGO_TARGET_TMPDIR` 사용 및 현실적 트랙 규모 예산 조정 |

---

## 1. V3 목표 / V1–V3 교차 계약 / 규모 예산 / 완료 조건 (Done when)

### 1.1 목표 (Goal)
1. **4단계 우선순위 라벨 배치기 & 다층 DEF 포트 중복 제거 (`src/render/labels.rs`, `src/phys/{mod,def_lef,hier}.rs`)**:
   - `Primitive::Label`과 `SceneItem` 공개 구조체를 **무변경(0 breaking changes)**으로 유지하면서 `LabelPlacer`가 `scene.items`에서 소유 박스·접점·마커를 도출해 `Overlay > Selected > Title > Port > Detail` 우선순위로 2D 화면 공간 배치를 수행한다.
   - `DefBuilder::port`(`src/phys/def_lef.rs`) + `PhysLabel.port_id`(`src/phys/mod.rs`, `size_of::<PhysShape>() == 56 B` 불변) + `Walk` 중복 제거(`src/phys/hier.rs`)로 단일 `+ PORT` 내부 다중 도형/다층 포트가 레이어 필터 상태와 무관하게 **가시 레이어 중 첫 번째에 합집합 중심(`union_bbox.center()`) 1개 라벨만** 방출되게 한다(별개 `+ PORT` 블록은 각각 1개 유지).
2. **4대 서피스 통합 배치 · 박스 클리핑 · 픽셀 백드롭 · `GfxFrameKey` (`src/render/{box_tui,pixel,braille,halfblock,raster,gfx}.rs`)**:
   - 프레임 간 재사용되는 2D 셀 점유 비트셋(`LabelPlacer`, `Vec<u64>`)으로 1셀 수평 여유 간격 충돌 회피, 박스 내부 폭·높이 기준 `…` 말줄임, 회로도 `zoom < 0.75` 비선택 핀·`[31:0]` 자동 숨김(선택 시 `Selected` 티어로 줌 숨김 우회, 박스 경계·2D 충돌·`Symbol` 예약 유지), 픽셀 서피스(`HalfBlock`/`Raster`)의 V2 광학 다이 활성(`ctx.die_view && die_blend > 0.35`) 시 비선택 `PhysPin`/`PhysText` 억제를 `Auto` 모드에서 수행한다.
   - `raster.rs`(Kitty/Sixel)는 배치된 라벨 셀 사각형 안쪽에만 어두운 반투명 필(`Rgba(10, 12, 18, 185)`)과 5×7 `'…'` 글리프를 그리고, `halfblock.rs`는 라벨 문자 셀에만 어두운 배경(`BACKGROUND`)을 적용한다.
   - `GfxSurface`는 `GfxFrameKey`에 `label_mode`를 추가(V1 계약에 따라 `interactive`는 제외)하고 `RasterScratch { visible, placer }`를 프레임 간 재사용한다.
3. **인터랙티브 `T` 라벨 모드 토글 · Split `Port↔Net` 하이라이트 · 도움말 (`src/tui/{app,input,view,modals}.rs`, `README.md`)**:
   - `LabelMode::{Auto, All, Off}`(기본 `Auto`)를 `FrameContext.label_mode`로 양쪽 팬에 전달하고, `T` 키로 `Auto → All → Off → Auto`를 추가 물리 질의·씬 세대 증가 없이 즉시 순환하며 상태바·상단 배지(`All`/`Off` 시)·`?` 도움말(41행, 폭 66)·`README.md`에 반영한다.
   - Split 뷰에서 왼쪽 회로도 `Port` 선택 시 오른쪽 물리 레이아웃 팬의 하이라이트 참조를 `CrossProbeMap`으로 해석(`pane_highlight`)해 대응 DEF `Net` 도형과 라벨이 함께 승격되도록 한다.

### 1.2 V1–V3 교차 정렬 계약 (동결)

| 항목 | V1–V3 통합 계약 (동결) | V3 적용 상세 |
|---|---|---|
| **공개 `Scene` / `Primitive::Label` / `PhysShape` 크기 불변** (`src/scene.rs`, `src/phys/mod.rs`) | V1 고정: `size_of::<SceneItem>() <= 64 B`, `size_of::<Primitive>() <= 48 B`(`Primitive::Symbol(Box<SymbolData>)`), `size_of::<PhysShape>() <= 56 B`, `size_of::<CellRef>() <= 96 B`. 기존 테스트 4개 파일이 `Primitive::Label { pos, text, anchor, color }` 리터럴 직접 생성. | `Primitive::Label`과 `SceneItem`은 1줄도 수정하지 않는다. 다층 DEF 포트 중복 제거용 `pub(crate) port_id: Option<u32>`는 박싱된 `PhysLabel`(`PhysGeom::Label(Box<PhysLabel>)`) 내부에 추가해 `PhysShape` 크기 변화 **0 B**(`56 B` 유지)와 공개 `PhysGeom::label(...)` 시그니처 불변을 보장한다. |
| **통합 `FrameContext`** (`src/render/mod.rs`) | 5필드 동결: `scene_gen: u64` (`0`), `obscured: bool` (`false`), `interactive: bool` (`false`, V1), `die_view: bool` (`false`, V2), `label_mode: LabelMode` (`Auto`, V3). | V3.0이 `pub label_mode: LabelMode` 1필드를 추가한다. V3.0 단계의 `src/tui/view.rs`(4/5 필드)와 `tests/render_surfaces.rs`(부분 리터럴)는 `..FrameContext::default()`를 사용하고, Track V3-C가 `src/tui/view.rs` 2곳에 `label_mode`까지 5필드를 모두 채우면서 `..FrameContext::default()`를 제거한다(`clippy::needless_update` 방지). |
| **동결 `GfxFrameKey` & 단일 래스터 본문** (`src/render/{gfx,raster}.rs`) | **`GfxFrameKey = { scene_gen, camera, highlight, area, font_size, die_view, label_mode }`** (**`interactive` 미포함**: V1 계약상 무손실 압축 선택 전용이므로 정지 프레임 즉시 캐시 적중; `obscured`는 가림/복구 처리 전용; `scene_gen == 0`은 매번 전송). | 5인자 `rasterize_scene`(기본 문맥에 `die_view: true` 덮어씀)과 6인자 `rasterize_scene_with_context(..., ctx: FrameContext)`(호출 단위 스크래치), `GfxSurface::render`(영구 `self.scratch: RasterScratch { visible, placer }` 재사용)가 **단일 내부 함수 `rasterize_scene_into`**를 공유한다(중복 래퍼 0건). |
| **V2 `D` 광학 다이뷰 연동** (`labels.rs`, `gfx.rs`, `README.md`) | V2가 `DieViewMode::{Auto, Cad}`(`D` 키), `Scene.die_map: Option<Arc<DieMap>>`, `phys::die_blend(bounds, camera, area) -> f32`, `FrameContext.die_view: bool` 제공. | `LabelPlacer::reset(area, optical_surface)`로 실제 광학 배경을 그리는 픽셀 서피스(`HalfBlock`/`Raster`: `true`, `Box`/`Braille`: `false`)를 구분한다. `Auto` 모드에서 `optical_surface && ctx.die_view && scene.die_map.as_ref().is_some_and(|d| die_blend(d.bounds, camera, area) > 0.35)`일 때만 비선택 `PhysPin`/`PhysText`를 억제한다(확대해 `die_blend == 0.0`이 되면 자동 복원). |
| **직접 렌더 API 하위 호환** (`box_tui.rs`, `raster.rs`) | `render_box(&Scene, &Camera, Option<DesignRef>, Rect, &mut Buffer)`와 `rasterize_scene(&Scene, &Camera, Option<DesignRef>, Rect, (u16, u16)) -> DynamicImage` 공개 시그니처 불변. | 전자는 `FrameContext::default()`, 후자는 `FrameContext { die_view: true, ..FrameContext::default() }`로 위임한다(`label_mode`는 기본 `Auto`). |
| **TUI 키바인딩 & `HELP` 41행** (`input.rs`, `modals.rs`) | 고정 인덱스(0-based): `g=24, m=25, P=26, t=27, { / }=28, x=29, w=30, V=31, ( / )=32`, V2 `D=33`. | 미사용 대문자 `T`(반복 입력 비허용)를 추가하고, `HELP`에 `T=34` 삽입(`e=35, Esc=36, q=37, z=38, j=39, Search=40`, 총 41행). 24행 터미널 `End` 페이지 `[19..41)`에 `P(26)`와 `Search(40)` 공존. 모달 폭 `60 → 66`. |

### 1.3 규모 예산 (Size)
*(테스트·문서 제외 새로 쓰거나 수정한 제품 코드 기준 — 트랙별 개별 중단선, 삭제분 상계 금지, 이월 금지)*

| 단계 / 트랙 | Core 추정 (`N`) | 3× 중단선 (`3 × N`) | 산정 기준 |
|---|---:|---:|---|
| **V3.0** (계약·시그니처 고정 + `Box` 실사용 배선) | ~115줄 | 345줄 | `src/render/labels.rs` (`LabelMode`·`PlacedLabel`·`'static LabelPlacer` 가시 화면 컬링 + `Off` 패스스루 스텁, ~65) + `src/render/mod.rs` (`LabelMode` 재노출·`FrameContext.label_mode`·`BoxSurface` `ctx` 전달, ~10) + `src/render/box_tui.rs` (`BoxScratch.placer`·`Symbol` 예약·기하 후 `draw_placed_label` 실사용 배선, ~35) + `src/tui/view.rs` 리터럴 정합 (~5) |
| **Track V3-A** (라벨 엔진 & 다층 DEF 포트 보존) | ~270줄 | 810줄 | `src/render/labels.rs` (4대 선택 원천 + 직전-박스 $O(1)$ / 축-적응 `prefix_max` `OwnerBox` ~70, `Overlay > Selected > Title > Port > Detail` 분류·고유색/톤 승격 ~55, 회로도 줌 `< 0.75`/박스 내 폭·높이 `…` 클리핑/광학 다이 억제 ~60, 안전 `usize` 1셀 여백 2D 비트셋·`Symbol` 예약 순서 ~40) + `src/phys/mod.rs` (`PhysLabel.port_id`·`port_label`, ~10) + `src/phys/def_lef.rs` (`DefBuilder::port` union bbox + 고유 레이어 방출, ~25) + `src/phys/hier.rs` (`Walk.emitted_ports` 중복 제거, ~10) |
| **Track V3-B** (잔여 서피스 배선 · 백드롭 · `RasterScratch` · `GfxFrameKey`) | ~195줄 | 585줄 | `box_tui.rs` (`draw_placed_label` `backdrop: Option<Rgba>` 공용화 + 미사용 `draw_label`/`Painter::label` 정리, ~25) + `pixel.rs`/`braille.rs`/`halfblock.rs` (`PixelScratch` 묶음·`Symbol` 클립/예약·HalfBlock 문자 셀 `BACKGROUND` 백드롭, ~75) + `raster.rs` (단일 `rasterize_scene_into` + `RasterScratch`·셀 사각형 한정 다크 필·`'…'` 5×7 글리프, ~75) + `gfx.rs` (`GfxFrameKey.label_mode`·`RasterScratch` 재사용·`interactive` 비키 유지, ~20) |
| **Track V3-C** (TUI `T` 토글 · Split `Port↔Net` · 배지 · 도움말) | ~48줄 | 144줄 | `src/tui/app.rs` (`label_mode`·`cycle_label_mode`, ~12) + `src/tui/input.rs` (`T` 키, ~2) + `src/tui/view.rs` (`pane_highlight` Split `Port→Net` 해석·5필드 완전 리터럴·상단 `Labels: All/Off` 배지, ~28) + `src/tui/modals.rs` (`HELP` 41행·폭 `60 → 66`, ~6) |
| **Wave V3.2** (통합·E2E·문서·게이트) | ~15줄 | 45줄 | 병합 정합 보정 전용 *(E2E 테스트 `tests/v3_label_e2e.rs`, `README.md` 갱신 별도)* |

### 1.4 완료 조건 (Done when)
1. `src/render/labels.rs`의 `LabelPlacer`(재사용 비트셋, `'static`, `unsafe` 0건)가 `Overlay > Selected > Title > Port > Detail` 우선순위, 4대 선택 원천(회로도 박스/포트/심볼/assign, `[31:0]` 출력 접점, P&R 인접 `PINS` 마커, Split `Port→Net`), 안전한 `usize` 1셀 수평 여백 2D 충돌 회피, 박스 내부 폭·높이 `…` 클리핑, `Symbol` 중앙 텍스트 예약(`Overlay` 뒤·`Selected` 앞), 회로도 `zoom < 0.75` 비선택 핀·`[31:0]` 숨김(선택 시 줌 숨김만 우회하고 경계·충돌 유지), 픽셀 서피스 V2 광학 다이 활성(`die_blend > 0.35`) 시 비선택 `PhysPin`/`PhysText` 억제를 `Auto`에서 수행하고, `All`은 현재 `Scene`의 화면 교차 가시 라벨 전체 원문 표시, `Off`는 모든 `Primitive::Label`을 숨긴다.
2. `src/phys/{mod,def_lef,hier}.rs`가 `size_of::<PhysShape>() == 56 B`를 유지하면서 단일 `+ PORT`의 다중 도형/다층 포트에 대해 합집합 중심 1개 라벨만 첫 가시 레이어에 방출(예: `met1`+`met3` 포트에서 둘 다 표시 → 1개, `met1` 숨김 → `met3`에 1개, 둘 다 숨김 → 0개)하고, 별개 `+ PORT` 핀(`tests/phys_def_xprobe.rs:1066-1102`의 `["b", "b"]`)과 기존 `tests/def_icc2.rs`·`tests/phys_def_xprobe.rs` 전 항목이 무변경 통과한다.
3. 4대 인터랙티브 서피스(`Box`, `Braille`, `HalfBlock`, `Kitty`/`Sixel`)가 모두 `LabelPlacer`와 `FrameContext.label_mode`를 경유하고, `raster.rs`가 라벨 셀 사각형 안쪽에만 어두운 반투명 필(공백 전용 생략) + 5×7 `'…'` 글리프를, `halfblock.rs`가 라벨 문자 셀에만 `BACKGROUND` 배경을 적용하며, `GfxFrameKey`가 `T`/`D` 토글 시 캐시를 무효화하고 `interactive` 변경에서는 캐시를 유지한다.
4. `fixtures/verilog/02_alu_hier.v`를 `120×40` 터미널(`54×36` 캔버스)에서 `u_dec` 중심 `(32.5, 6.0)`, `zoom = 0.53`으로 렌더할 때 `Auto`에서 `"u_dec : d…"`가 테두리 안쪽에 정상 표시되고 `[31:0]`/핀 겹침(`u_dec : decoder:0]`, `insalu_op`, `clrdata1`)이 0건이며, `u_dec` 선택 시 `"u_dec : d…"`와 `"instr"`가 충돌 없이 표시되고 `zoom = 0.75`에서 `"instr"`과 `"alu_op"`가 1칸 간격으로 공존한다. 물리 `TEXT`는 `fixtures/synopsys/alu_top.oas` / `fixtures/layout/sample_chip.gds`에서, 래스터 필·글리프는 `rasterize_scene_with_context` 픽셀 대조로 검증한다.
5. TUI에서 `T` 키가 `Auto → All → Off → Auto`를 순환하고 상태바(`Labels: Auto / All / Off`), 상단 배지(`All`/`Off` 시), `?` 도움말(`HELP.len() == 41`, 폭 `66`), `README.md`(V2 `D` 비중복 + V3 `T` + 5필드 `FrameContext` + 깔끔한 TUI 캡처)가 일치한다.
6. `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, `cargo bench --no-run`, `cargo test --release --locked --test phys_hier_perf -- --nocapture`(최악 프레임 `< 33 ms`, overview `< 33 ms`, Linux `VmHWM < 250 MB`)가 모두 통과하며 `unsafe_code = "forbid"`가 유지된다.

---

## 2. V3 병렬 실행 구조 & 기술 계약 · 충돌 선행 해소

### 2.1 전수 대조 및 기술 세부 계약

#### 1. V3.0 공용 계약 고정 및 `BoxSurface` 즉시 배선 (`src/render/labels.rs`, `src/render/mod.rs`, `src/render/box_tui.rs`, `src/tui/view.rs`, `tests/render_surfaces.rs`)

- **Clippy `-D warnings` 선제 충족 설계 (검토 #1 해소)**:
  - `mod labels`는 `src/render` 내부 비공개 모듈이고 `LabelMode`만 `pub use`한다. V3.0에서 스텁만 두고 호출하지 않으면 `dead_code`·`unused_variables`로 V3.0 자체 게이트가 실패한다.
  - 따라서 **V3.0에서 `BoxScratch`에 `LabelPlacer`와 `LabelMode::Off`를 즉시 실사용 배선**하고, Track V3-A 전용 내부 필드(`occ`, `boxes`, `symbols`, `optical_surface`, `LabelTier`)는 V3.0에 넣지 않는다.
  - `src/render/box_tui.rs`의 기존 `pub(super) fn draw_label`과 `Painter::label`은 V3.0 시점에 `pixel.rs::draw_texts`가 여전히 호출하므로 경고 없이 유지되며, Track V3-B가 `pixel.rs`를 `draw_placed_label`로 전환한 직후 함께 삭제한다.

- **동결되는 `src/render/labels.rs` `pub` / `pub(crate)` 계약**:
  ```rust
  #[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
  pub enum LabelMode {
      #[default]
      Auto,
      All,
      Off,
  }

  impl LabelMode {
      pub fn next(self) -> Self { ... }           // Auto -> All -> Off -> Auto
      pub fn label(self) -> &'static str { ... }  // "Auto" / "All" / "Off"
  }

  #[derive(Debug, Clone)]
  pub(crate) struct PlacedLabel {
      /// Unclipped starting column in area-local coordinates (may be negative for left-edge clipping).
      pub col: i32,
      /// Row in area-local coordinates (`0..area.height`).
      pub row: i32,
      /// Index into `scene.items` for zero-copy text borrowing.
      pub item_idx: usize,
      /// `Some(s)` only when box-inner clamping truncated the label with `…`.
      pub truncated: Option<SmolStr>,
      /// Final RGBA color (layer opacity preserved; overlays keep native color without selection dim).
      pub color: Rgba,
      pub bold: bool,
  }

  impl PlacedLabel {
      pub(crate) fn text<'a>(&'a self, scene: &'a Scene) -> &'a str { ... }
  }
  ```
  - 동결되는 `'static` `LabelPlacer` `pub(crate)` 메서드 3개(모두 V3.0 `box_tui.rs`에서 실제 호출 → **경고 0건**, 인자 최대 **6개 `<= 7`**):
    1. `pub(crate) fn reset(&mut self, area: Rect, optical_surface: bool)`: `area`(및 V3-A에서 `optical_surface`) 저장, 내부 버퍼 `clear()`(용량 재사용). `Box`/`Braille`은 `false`, `HalfBlock`/`Raster`는 `true` 전달. *(V3.0 스텁은 `_optical_surface: bool`로 받아 미사용 경고를 막고, V3-A가 필드에 저장해 광학 억제에 사용한다.)*
    2. `pub(crate) fn reserve_symbol_text(&mut self, col_start: i32, col_end: i32, row: i32)`: `Primitive::Symbol` 중앙 텍스트(`MUX`, `DFF`, `&`, `≥1`, `~`)가 실제로 그린 area-local 셀 범위를 예약. *(V3.0 스텁은 `_`-접두 인자 빈 본문, V3-A가 기록해 비트셋에 반영.)*
    3. `pub(crate) fn place(&mut self, scene: &Scene, layers: &LayerLookup, camera: &Camera, highlight: Option<DesignRef>, ctx: FrameContext) -> &[PlacedLabel]`:
       - `LabelMode::Off` → 즉시 `&[]` 반환.
       - `LabelMode::All`(및 V3.0 스텁의 `Auto`): `scene.items`에서 가시 레이어(`layers.visible(item.layer)`)의 `Primitive::Label`을 **정확한 화면 셀 범위**(`0 <= row < h && col < w && col + len > 0`)로 수집하고, `(layers.z_order(item.layer), item_idx)` 순서를 유지해 원문 `PlacedLabel`을 반환한다(오버레이 레이어 `item.layer.is_overlay()`는 `highlight` 유무와 무관하게 `Tone::Normal` 고유색 유지).
       - **라벨 소유 박스를 `push_box`로 렌더러 3곳에서 중복 밀어넣지 않는 이유**: `place`가 `&Scene`을 직접 받으므로 (a) `box_tui`/`pixel`/`raster` 3곳의 박스 필터 중복이 사라지고, (b) `1` 키로 `Blocks` 레이어를 숨겨도 `scene.items`의 원래 박스를 참조해 라벨 역할이 변질되지 않으며, (c) 화면에 라벨이 0건인 104k 평면 GDS에서는 박스 인덱스를 아예 구축하지 않는다.

- **`src/render/mod.rs` · `box_tui.rs` · `tui/view.rs` · `tests/render_surfaces.rs` V3.0 정렬**:
  - `src/render/mod.rs`: `mod labels; pub use labels::LabelMode;`, `FrameContext`에 `pub label_mode: LabelMode` 추가(기존 `scene_gen`, `obscured`, V1 `interactive`, V2 `die_view` 보존), `BoxSurface::render`가 `self.scratch.render(scene, camera, highlight, area, buf, ctx)` 전달.
  - `src/render/box_tui.rs`: `BoxScratch`에 `placer: LabelPlacer` 추가; `BoxScratch::render(..., ctx: FrameContext)`에서 `self.placer.reset(area, false)` 호출, `draw_items`에서 `Primitive::Label`은 건너뛰고 `Primitive::Symbol`은 기존 `.take(inner)` 텍스트를 그린 뒤 area-local 범위를 `placer.reserve_symbol_text(...)`로 등록; 기하 루프 종료 후 `self.placer.place(scene, &layers, camera, highlight, ctx)` 결과를 `draw_placed_label(area, buf, placed, text)`로 출력. `render_box`는 `FrameContext::default()` 전달.
  - `src/tui/view.rs` (2곳) & `tests/render_surfaces.rs` (7곳): 모든 부분 `FrameContext { ... }` 리터럴이 `..FrameContext::default()`를 사용하도록 정합.

---

#### 2. Track V3-A 코어 라벨 엔진 & 다층 DEF 포트 보존 (`src/render/labels.rs`, `src/phys/{mod,def_lef,hier}.rs`, `tests/label_placer.rs`)

- **안전한 화면 셀 좌표·교집합·1셀 여유 간격 규칙 (검토 #6 해소)**:
  - 모든 서피스 공통 투영 규칙: `(sx, sy) = camera.world_to_screen(pos)`, `x = sx.floor() as i32`, `row = sy.floor() as i32`, `len = text.chars().count() as i32`(1 `char` = 1 셀, UTF-8 문자 경계 절단), `col = match anchor { Left => x, Center => x - len / 2, Right => x - len }` (`Right`의 `x`는 끝 열 미포함).
  - `Scene::visible_items_into`는 월드 폭 `text.len()`으로 선컬링하므로 `zoom < 1.0`에서 좌/우 경계에 걸친 라벨(`Left(-7, "abcdef")` at `zoom=0.5, w=10` → 화면 `[-4..2)` `"ef"`, `Right(27, "abcdef")` → 화면 `[7..13)` `"abc"`)을 빠뜨릴 수 있다. 따라서 `LabelPlacer::place`는 `scene.items`에서 `layers.visible(item.layer)`인 `Primitive::Label`을 **화면 셀 범위**로 직접 수집한다(`All` 모드도 현재 `Scene`에 질의된 가시 후보에 대해서만 동작하며 숨긴 레이어나 `hier.rs` LOD에서 이미 빠진 항목을 되살리지 않는다).
  - **부호 언더플로 차단 순서**:
    1. `let (w, h) = (i32::from(self.area.width), i32::from(self.area.height));`
    2. 행 검사: `if row < 0 || row >= h { continue; }`
    3. `i32` 가시 열 교집합: `let vis_start = col.max(0); let vis_end = (col + len).min(w); if vis_start >= vis_end { continue; }`
    4. **`usize` 변환 후 여백 검사** (`0 <= vis_start < vis_end <= w` 보장):
       - `let (r, c0, c1, wu) = (row as usize, vis_start as usize, vis_end as usize, w as usize);`
       - 충돌 검사 범위: `[c0.saturating_sub(1) .. (c1 + 1).min(wu))` (첫 열 `c0 == 0`에서도 `0`, `-1` 언더플로 원천 불가능!).
       - 점유 기록 범위: 실제 문자 셀 `[c0 .. c1)`만 비트 설정(이중 여백 없음: `[5..10)`+`[10..15)` 드롭, `[5..10)`+`[11..16)` 공존).
    5. `PlacedLabel.col`에는 **클립 전 원본 `col`**을 보존해 좌측 경계 걸침(`tests/render_export.rs:241` `"cdef"`)을 그대로 출력한다.
    6. `reserve_symbol_text(col_start, col_end, row)`도 동일하게 행·열 클립 후 `usize` `[c0..c1)`에 기록한다.

- **4대 선택 원천 & 숨김 레이어 독립 `OwnerBox` 탐색 (검토 #4·#5 해소)**:
  - `OwnerBox` 인덱스는 화면에 수집된 후보 중 박스가 필요한 라벨(회로도 `LABELS`, P&R `PNR_LABELS`, 물리 `PhysicalCell`/`Instance` 라벨)이 **1개 이상 있을 때만** `scene.items`에서 구축한다(라벨이 없거나 `design_ref: None` GDS `TEXT`만 있는 104k 씬에서는 박스 인덱스 구축 0건).
  - **박스 수집 필터 (`scene.items` 전수 — 숨긴 레이어 포함해 라벨 역할 보존)**:
    - 회로도 `LayerId::BLOCKS` (`Rect` / `Symbol`) → `OwnerKind::SchBlock`
    - 회로도 `LayerId::PORTS` (`Rect`) → `OwnerKind::SchPort`
    - P&R `LayerId::STD_CELLS` (`Rect`) → `OwnerKind::PnrCell`
    - 물리 `layer.is_physical()` ∧ `Primitive::Rect` ∧ `matches!(design_ref, Some(DesignRef::PhysicalCell(_) | DesignRef::Instance(..)))`:
      - `prBoundary` 레이어(`scene.layers`에서 `name.eq_ignore_ascii_case("prBoundary")` 조회) 사각형만 최우선(`priority = 2`), 차선으로 `fill.is_none()` 축약 요약 박스(`hier.rs::summary_box`, `priority = 1`)만 등록한다.
      - **LEF `OBS`·핀 내부 사각형(`fill.is_some()` 비-boundary 레이어)과 배선 사각형(`PhysicalNet`/`Net`/`Port`)은 절대 등록하지 않는다.**
      - LEF 없는 DEF 컴포넌트(`def_lef.rs:563-566`)는 `Via`+`Anchor::Left` 라벨만 있고 사각형이 없으므로 `OwnerBox`가 없으며 원래 앵커로 무절단 배치한다.
      - 여러 물리 셀이 동일 RTL `Instance`를 공유하는 경우(`tests/def_icc2.rs:193-198`) `b.design_ref == item.design_ref && b.bounds.contains(pos)`로 해당 위치의 개별 외곽만 매칭한다(전체 합집합 금지).
  - **탐색 알고리즘 및 정직한 비용 계약**:
    1. **직전-박스 $O(1)$ 고속 경로**: 회로도(`schematic/mod.rs:715-798`)와 P&R(`pnr/scene.rs:85-115`)은 각 `Rect`/`Symbol` 직후에 자신의 제목·핀/셀 라벨을 방출한다. `scene.items` 전방 스캔 시 각 아이템 인덱스에 대응하는 직전 소유 박스가 `contains(pos)`이면 즉시 매칭($O(1)$).
    2. **축-적응 정렬 + `prefix_max` 이진탐색 (버스 접점·물리 매크로·임의 씬 폴백)**:
       - `boxes`의 `x` 평균 폭 대비 전체 `x` 범위 비율과 `y` 비율을 비교해 겹침이 적은 축(`X` 또는 `Y`, 단일 열 회로도는 자동으로 `Y` 축 선택!)으로 정렬하고 `prefix_max`를 누적한다.
       - `let mut i = boxes.partition_point(|b| b.lo <= coord); while i > 0 { i -= 1; if prefix_max[i] < coord { break; } ... }` — `i == len` 경계에서도 안전하게 `i - 1`부터 역스캔한다.
       - **비용 계약**: 최악 상한은 $O(\log N + k)$ (`k`는 선택 축에서 `coord`를 포함하는 박스 수). 비겹침 단일 열 1,000블록 회로도에서도 `Y` 축 선택 + 직전-박스 고속 경로로 사실상 $O(1)$~$\log N$에 수렴하며 단위 테스트로 검증한다.
  - **4대 선택 원천 해결**:
    1. **회로도 `PORTS` / `BLOCKS` / `Symbol` / `assign`**: `OwnerBox`의 `Aabb::contains(pos)`로 `(x, y)` 양축 확인 후 `owner_ref = owner_box.design_ref`.
    2. **회로도 버스 폭 `[31:0]` (`src/schematic/route.rs:258-309`)**: `LayerId::LABELS` ∧ `owner_box.is_none()` ∧ `anchor == Anchor::Left`일 때 출력 접점 `contact = Point::new(pos.x - 1.0, pos.y + 1.0)`을 검사해:
       - `contact`가 `SchBlock`/`SchPort` 우측 경계(`|max_x - contact.x| <= 0.5 && min_y <= contact.y <= max_y`)에 닿거나 `LayerId::BUSES` 폴리라인 끝점(`first`/`last`, 오차 `1e-6`)과 일치하면 **`SchematicBus`**로 분류한다(임의의 단독 `Primitive::Label`은 `SchematicBus`로 오인하지 않음 — v1.0의 `!boxes.is_empty()` 예외 삭제!).
       - `highlight.is_some()`일 때 `driver_box.design_ref == highlight` **또는** `contact`에 연결된 `LayerId::BUSES` 폴리라인의 `design_ref == highlight`이면 `Selected` 티어로 승격한다!
    3. **P&R 외곽 핀 (`src/pnr/scene.rs:187-216`)**: `LayerId::PNR_LABELS` ∧ `owner_box.is_none()`일 때 `scene.items.get(item_idx - 1)`이 `LayerId::PINS` `Primitive::Marker { pos: mpos, .. }`이고 맨해튼 거리 `(pos.x - mpos.x).abs() + (pos.y - mpos.y).abs() <= 1.5`이면 해당 마커의 `design_ref`(`Port`)를 `effective_ref`로 사용한다.
    4. **Split 뷰 `Port ↔ Net` 교차 프로브**: Track V3-C(`src/tui/view.rs::pane_highlight`)가 물리 레이아웃 팬에 `CrossProbeMap` 해석 결과(`Port → Net`)를 `highlight`로 전달하므로 `LabelPlacer`가 별도 매핑 테이블 없이도 `zero_flag` 등 포트 넷 라벨을 정확히 `Selected`로 승격한다.

- **5단계 내부 티어(4개념 계층) & 배치 순서 (검토 #7 · 권고 #2 해소)**:

  | 내부 티어 (`LabelTier`) | 판별 조건 (`item.layer`, `role`, `effective_ref`, `highlight`) | 색 / 굵기 규칙 |
  |---|---|---|
  | **0: `Overlay`** *(Critical 상위)* | `item.layer.is_overlay()` (`DRC_MARKERS`, `TIMING_PATH`, `CLOCK_TREE`) | **고유 경고색 유지** (`Tone::Normal` + 레이어 불투명도; 선택 중 디밍·금색 덮어쓰기 제외) |
  | **1: `Selected`** *(Critical 하위)* | 비오버레이 ∧ `highlight.is_some()` ∧ `effective_ref == highlight` | `HIGHLIGHT_RGBA` + `bold = true` (소유 박스·접점·마커 경유 선택도 승격) |
  | **2: `Title`** | 회로도 `SchBlock` 중앙 제목, P&R `PnrCell` 라벨, 물리 `PhysicalCell`/`Instance` | 기존 `Tone::of(effective_ref, highlight)` |
  | **3: `Port`** | 회로도 `SchPort` 라벨, P&R 외곽 `PnrPin`, 물리 `PhysicalNet`/`Net`/`Port` | 기존 `Tone::of(effective_ref, highlight)` |
  | **4: `Detail`** | 회로도 `SchBlock` 좌/우 핀, `SchematicBus`(`[31:0]`), 물리 `design_ref: None` (`TEXT`), 기타 단독 라벨 | 기존 `Tone::of(effective_ref, highlight)` |

  - **배치 순서 (`Auto`)**: 후보를 `(tier, z_order, item_idx)` 순으로 안정 정렬(`sort_by_key`)한 뒤:
    1. **`Overlay` (Tier 0)** 배치 (점유 검사·표시).
    2. **`reserve_symbol_text` 셀 예약**: `Symbol` 중앙 텍스트(`MUX`, `DFF`, `&`, `≥1`, `~`)가 그린 실제 셀을 비트셋에 표시 → 이후 단계의 선택 핀·제목이 `MUX`의 일부를 지우는 현상 원천 차단!
    3. **`Selected` (Tier 1) → `Title` (Tier 2) → `Port` (Tier 3) → `Detail` (Tier 4)** 순으로 배치.

- **`LabelMode::Auto` 가시성·박스 내부 폭/높이 클리핑 규칙 (검토 #7 · 권고 #1 해소)**:
  1. **박스 내부 폭·높이 검사 (`SchBlock`, `SchPort`, `PnrCell`, `PhysComp`)**:
     - 소유 박스 화면 경계 `(bx0, bx1)`, `(by0, by1)`에서 `inner_w = (bx1 - bx0 - 1).max(0)`, `inner_h = (by1 - by0 - 1).max(0)`.
     - **`inner_w == 0 || inner_h == 0`이면 내부 공간이 없으므로 모든 박스 종속 라벨을 생략**(테두리 덮어쓰기 방지).
     - `Anchor::Center` 제목(`SchematicTitle`, `PnrCell`, `PhysMacro`):
       - `SchematicTitle`의 투영 행 `row`가 `by0`에 닿으면(53% 축소에서 `y0`와 `y0 + 1`이 같은 행으로 반올림될 때) `inner_h >= 1`이므로 `by0 + 1`로 1행 보정하고, 그 외에 `(by0 + 1 .. by1).contains(&row)`가 아니면 생략한다.
       - `chars().count() > inner_w`이면 `truncate_ellipsis(text, inner_w)`(`1` → 첫 1글자, `>= 2` → 앞 `inner_w - 1`글자 + `'…'`, 문자 경계 절단)로 잘라 `col = bx0 + 1 + (inner_w - len) / 2`에 배치한다.
     - `SchematicPort`(`Anchor::Left`): `row`가 `(by0 + 1 .. by1)` 밖이면 `by0 + 1` 보정(포트 `y`는 중심행), `start = col.max(bx0 + 1)`, `avail = (bx1 - start).max(0)`. `avail == 0`이면 생략, 초과 시 `truncate_ellipsis(text, avail)` (`zoom >= 1.0`에서는 `Node::new` 폭 보장으로 무절단; 단 작은 P&R 셀이나 물리 매크로에 대해서는 `zoom >= 1.0` 일괄 무절단 예외를 두지 않고 실제 `inner_w`를 적용한다).
     - `SchematicPin`:
       - 비선택(`tier != Selected`): `camera.zoom < 0.75`이면 생략(고정 `inner < 6` / `bh < 3` 컷은 삭제하고 실제 경계·충돌로 처리).
       - 선택(`tier == Selected`): **`zoom < 0.75` 숨김만 우회**하고, 여전히 `(by0 + 1 .. by1).contains(&row)` 및 핀 전체 구간 `[col .. col + len)`이 `[bx0 + 1 .. bx1)` 박스 안쪽에 들어오는지 검사 + 2D 충돌(`Symbol` 예약 포함)을 적용한다.
     - `SchematicBus`(`tier != Selected`): `camera.zoom < 0.75`이면 생략(`tier == Selected`면 복원).
  2. **물리 레이아웃 광학 다이뷰 억제 (과설계 제거 — 권고 #1)**:
     - 추측성 전역 `1/8` 과밀 컷(`PHYS_CROWD_RATIO`)과 별도 `zoom < 0.25` 일괄 컷을 **제거**한다.
     - **오직 두 메커니즘만 사용**:
       - (a) 실제 광학 다이 배경을 그리는 픽셀 서피스(`self.optical_surface == true`, 즉 `HalfBlock`/`Raster`)에서 `ctx.die_view && scene.die_map.as_ref().is_some_and(|d| crate::phys::die_blend(d.bounds, camera, self.area) > 0.35)`가 참이면 비선택 `PhysPin`·`PhysText`를 억제한다(`Overlay`, `Selected`, 박스 안에 맞는 `PhysMacro` 제목은 유지; 확대해 `die_blend <= 0.35`가 되거나 `D`로 CAD 전환하면 해제).
       - (b) 전 배율·전 서피스에서 2D 셀 점유 비트셋 충돌 회피로 겹치는 핀·텍스트만 자연스럽게 솎아낸다.

- **다층 DEF `+ PORT` 라벨 보존 & 중복 제거 (`src/phys/{mod,def_lef,hier}.rs` — 검토 #9 해소)**:
  - **`src/phys/mod.rs`**:
    - `PhysLabel` 내부에 `pub(crate) port_id: Option<u32>` 추가 (`PhysGeom::Label(Box<PhysLabel>)`이므로 `size_of::<PhysShape>() == 56 B` **0바이트 증가**).
    - 기존 `pub fn PhysGeom::label(...)`은 `port_id: None`으로 시그니처 불변 유지; `pub(crate) fn PhysGeom::port_label(pos: Point, text: impl Into<SmolStr>, anchor: Anchor, port_id: u32) -> Self` 추가.
  - **`src/phys/def_lef.rs`**:
    - `DefBuilder`에 `next_port_id: u32` 추가.
    - `DefBuilder::port`에서 `shapes.drain(..)`를 순회하며 변환된 도형을 `self.push(layer, r, geom)`하고, 동시에 `union_bbox: Option<Aabb>`와 이 `+ PORT`가 걸친 **고유 레이어 목록** `port_layers: Vec<&str>`(중복 제외, 등장 순)을 수집한다.
    - 루프 종료 후 `if let Some(bbox) = union_bbox`: `let pid = self.next_port_id; self.next_port_id += 1;`를 할당해 `port_layers`의 각 고유 레이어에 `self.push(layer, r, PhysGeom::port_label(bbox.center(), pin, Anchor::Center, pid))`를 1회씩 푸시한다.
      - 단일 레이어 다중 도형 포트: 고유 레이어 1개 → `PhysLabel` **1개** (합집합 중심).
      - 다층 포트(`met1` + `met3`): 고유 레이어 2개 → `met1`·`met3`에 동일 `pid`·합집합 중심 `PhysLabel` 각 1개.
      - 별개 `+ PORT` 2개(`tests/phys_def_xprobe.rs:1066-1102` 핀 `b`): 별개 `pid` 2개 → `["b", "b"]` 유지.
  - **`src/phys/hier.rs`**:
    - `Walk`에 `emitted_ports: HashSet<u32>` 추가(GDS/OASIS 등 `port_id: None`인 레이아웃에서는 원소 0개 → **힙 할당 0건**).
    - `Walk::shape`에서 `PhysGeom::Label(l)` 처리 시 `if let Some(pid) = l.port_id && !self.emitted_ports.insert(pid) { return; }`.
    - 결과(`query_viewport`, `query_viewport_into`, `overview_scene`, `export_scene` 및 `--layers` 필터 공통): `met1`+`met3` 둘 다 켜짐 → **1개**, `met1` 숨김·`met3` 표시 → **`met3`에 1개**, 둘 다 숨김 → **0개**.

- **독립 테스트 배치 (검토 #2 해소)**:
  - **`src/render/labels.rs` `#[cfg(test)]`**: 비공개 `LabelPlacer` 직접 검증 — 5단계 티어(`Overlay > Selected > Title > Port > Detail`), 오버레이 고유색 보존, 4대 선택 원천(회로도 박스·`[31:0]` 접점·P&R `PINS` 마커·직접 참조), 숨긴 `Blocks` 레이어에서도 제목/버스 비오분류, 1,000블록 단일 열 탐색, 첫 열(`col == 0`) 및 좌측 클립(`col < 0`) 무언더플로, 1셀 여유 간격 vs 맞닿음 드롭, 축소 좌/우 걸침 라벨 수집, 박스 내부 폭·높이 클리핑 및 `Symbol` `MUX` 예약 충돌 방지, 픽셀 서피스 광학 다이(`die_blend > 0.35` vs `<= 0.35` vs `optical_surface == false`), `Auto`/`All`/`Off`.
  - **`tests/label_placer.rs`**: 공개 API 통합 테스트 — `load_def` + `query_viewport` + `export_scene` 기반 단일 레이어 다중 도형 DEF `+ PORT` 1라벨화, 다층(`met1`+`met3`) `+ PORT` 레이어 필터 전환(`met1`+`met3` → 1, `met3` only → 1, none → 0), 별개 `+ PORT` `["b", "b"]` 유지, 공개 `render_box`로 `02_alu_hier.v` `u_dec` 중심 `(32.5, 6.0)` `zoom = 0.53` / `0.75` 검증.

---

#### 3. Track V3-B 잔여 서피스 배선 · 픽셀 가독성 백드롭 · `RasterScratch` · `GfxFrameKey` (`src/render/{box_tui,pixel,braille,halfblock,raster,gfx}.rs`, `tests/render_surfaces.rs`)

- **`src/render/box_tui.rs`**:
  - V3.0에서 추가한 `draw_placed_label`을 `pub(super) fn draw_placed_label(area: Rect, buf: &mut Buffer, placed: &PlacedLabel, text: &str, backdrop: Option<Rgba>)`로 확장(`BoxSurface`는 `backdrop: None`으로 기존 채움 셀 배경 유지; `backdrop: Some(bg)`일 때는 실제 문자를 찍는 셀에만 `.bg(rgb(bg))` 설정, `text.trim().is_empty()`면 배경 생략).
  - `pixel.rs` 전환 후 더 이상 호출되지 않는 `draw_label`과 `Painter::label`을 제거해 `dead_code` 경고 0건 유지.

- **`src/render/pixel.rs`, `braille.rs`, `halfblock.rs` (인자 수 `<= 7` 유지 — 검토 #1 해소)**:
  - `pixel.rs`에 프레임 간 재사용 스크래치 묶음 도입:
    ```rust
    pub(super) struct SymbolText {
        col: i32,
        row: i32,
        text: SmolStr, // clipped to inner width with `.take(inner)`
        style: Style,
    }

    #[derive(Debug, Default)]
    pub(super) struct PixelScratch {
        pub visible: Vec<(i32, usize)>,
        pub pen: PenScratch,        // V1 PenScratch 통합
        pub placer: LabelPlacer,
        symbols: Vec<SymbolText>,
    }
    ```
  - `BrailleSurface`와 `HalfBlockSurface`가 `scratch: PixelScratch`를 보유한다.
  - `pixel::draw_scene(scene, camera, highlight, area, (sx, sy), canvas, scratch: &mut PixelScratch) -> LayerLookup` (**7인자 `<= 7`**! 만약 V2가 `draw_scene`에 `die_blend` 등 추가 인자를 넣었다면 `DrawArgs` 구조체로 묶어 `<= 7`인자 유지):
    - 기하를 `canvas`에 그리되 `Primitive::Label`은 건너뛴다(`placer.place`가 화면 셀 범위로 수집).
    - `Primitive::Symbol` 중앙 텍스트는 `box_tui.rs`와 동일하게 `inner = (bx1 - bx0 - 1).max(0)` 폭으로 `.take(inner as usize)` 절단해 `scratch.symbols`에 넣고 `scratch.placer.reserve_symbol_text(start, start + len, row)`를 호출한다(`"  │MU│"` 등 기존 심볼 절단 규칙 불변).
  - `draw_texts`를 두 소형 헬퍼(`<= 5`인자)로 교체:
    - `draw_symbol_texts(area: Rect, buf: &mut Buffer, symbols: &[SymbolText], backdrop: Option<Rgba>)`
    - `draw_placed_labels(scene: &Scene, area: Rect, buf: &mut Buffer, placed: &[PlacedLabel], backdrop: Option<Rgba>)`
  - 서피스별 설정:
    - `BrailleSurface`: `scratch.placer.reset(area, false)`, `backdrop = None`.
    - `HalfBlockSurface`: `scratch.placer.reset(area, true)`, `backdrop = Some(BACKGROUND)` — 문자 셀에만 `.bg(rgb(BACKGROUND))` 적용해 밝은 메탈·V2 무지개빛 다이 위 가독성을 확보하고 주변 비문자 셀(`tests/render_surfaces.rs:386-403` `FILL`/`BLOCK`/`BUS`)은 무변경.

- **`src/render/raster.rs` (단일 래스터 본문 · 셀 사각형 한정 백드롭 필 · 5×7 `'…'` 글리프 — 검토 #3·#10 해소)**:
  - **공용 스크래치 & 단일 본문 (`<= 7`인자)**:
    ```rust
    #[derive(Debug, Default)]
    pub(super) struct RasterScratch {
        pub visible: Vec<(i32, usize)>,
        pub placer: LabelPlacer,
    }
    ```
    - `pub fn rasterize_scene(scene, camera, highlight, area, font_size) -> DynamicImage` → `rasterize_scene_with_context(..., FrameContext { die_view: true, ..FrameContext::default() })` (공개 5인자 불변).
    - `pub fn rasterize_scene_with_context(scene, camera, highlight, area, font_size, ctx: FrameContext) -> DynamicImage` → 호출 단위 `RasterScratch::default()` 생성 후 `rasterize_scene_into` 호출 (공개 6인자 불변).
    - `pub(super) fn rasterize_scene_into(scene, camera, highlight, area, font_size, ctx: FrameContext, scratch: &mut RasterScratch) -> DynamicImage` (**7인자 `<= 7`**): V1의 `rasterize_scene_with_visible`을 대체하는 유일한 래스터 본문.
  - **렌더 순서**:
    1. `scratch.placer.reset(area, true)` 호출 후 V2 광학 다이 배경 패스 + `scratch.visible` 기하 패스 실행(`Primitive::Label`은 건너뛰고, `Primitive::Symbol`은 기존 `!matches!(kind, And | Or | Xor | Not)` 규칙 유지·`inner = (bx1 - bx0 - 1).max(0)` `.take(inner)` 클립 텍스트를 별도 목록에 기록하며 `scratch.placer.reserve_symbol_text(...)` 호출).
    2. 기하 루프 완료 후 `scratch.placer.place(scene, &layers, camera, highlight, ctx)` 실행.
    3. 기록된 `Symbol` 텍스트와 배치된 `PlacedLabel`을 기하 위에 도색.
  - **셀 사각형 한정 어두운 반투명 필 (`LABEL_PILL_BG = Rgba { r: 10, g: 12, b: 18, a: 185 }`, 검토 #10 해소)**:
    - `!text.trim().is_empty()`일 때만 글리프 도색 직전 `r.blend_box(px0, py0, px1, py1, LABEL_PILL_BG)` 호출:
      - `px0 = f64::from(col) * fw`
      - `px1 = f64::from(col + len) * fw`
      - `py0 = f64::from(row) * fh`
      - `py1 = f64::from(row + 1) * fh`
    - **바깥 여백 `±2px`/`±1px` 완전 제거**: `one_label("A")` `(5,5)` 8×16 셀 `[40,48)×[80,96)` 밖의 인접 셀과 배선은 1픽셀도 어두워지지 않으며, 불투명 `BACKGROUND` 위 블렌딩이라 알파 `255`와 불투명 `TEXT` 글리프가 유지되고 공백 전용 문자열(`tests/sta_overlay.rs:986`)에는 필이 그려지지 않는다.
  - **5×7 `'…'` 말줄임 글리프 (`raster.rs::glyph`)**:
    - `'★'` 바로 아래에 `if ch == '…' { return &[0x40, 0x00, 0x40, 0x00, 0x40]; }` 추가(최하단 세 점; `'é' == '?'` 폴백 불변).

- **`src/render/gfx.rs` (`GfxFrameKey` 동결 & `RasterScratch` 재사용 — 검토 #3 해소)**:
  - `GfxFrameKey`를 정확히 7필드로 고정: `{ scene_gen, camera, highlight, area, font_size, die_view, label_mode }` (**`interactive` 미포함!** `ctx.interactive`는 Kitty 전송 시 `self.compress && !ctx.interactive` 압축 선택에만 사용).
  - `GfxSurface`가 V1의 `visible` 대신 `scratch: RasterScratch`를 보유하고 `rasterize_scene_into(scene, camera, highlight, area, self.font_size, ctx, &mut self.scratch)`를 호출한다.
  - **`tests/render_surfaces.rs` 독립 테스트 (V3.0 스텁만으로 완결)**:
    - `LabelMode::Off`가 `Box`/`Braille`/`HalfBlock`/`Kitty` 4서피스 모두에서 라벨을 제거함을 검증.
    - `HalfBlockSurface`에서 밝은 채움 위 라벨 문자 셀만 `BACKGROUND` 배경을 갖고 인접 비라벨 셀은 보존됨을 검증.
    - `rasterize_scene_with_context`에서 리터럴 `"u_dec…"`의 `'…'` 글리프(`'?'`·`'.'`와 상이), 셀 사각형 안쪽 다크 필 대비 + **셀 사각형 1px 밖 인접 픽셀 무침범**, 공백 전용 `" "` 필 생략을 검증.
    - `GfxSurface` Kitty에서 `scene_gen = 1` 고정 시 `label_mode` 변경(`T`)·`die_view` 변경(`D`)에 각각 1회 재전송 후 동일 키 캐시 재적중, `interactive: true → false` 전환 시 **캐시 적중(재전송 0회)**을 검증.

---

#### 4. Track V3-C 인터랙티브 `T` 토글 · Split `Port↔Net` · 상단 배지 · 도움말 (`src/tui/{app,input,view,modals}.rs`, `tests/tui_labels.rs`)

- **`src/tui/app.rs`**:
  - `App`에 `pub label_mode: LabelMode` 추가(`App::blank`에서 `LabelMode::Auto`).
  - `pub(crate) fn cycle_label_mode(&mut self)`:
    ```rust
    pub(crate) fn cycle_label_mode(&mut self) {
        self.label_mode = self.label_mode.next();
        self.status = format!("Labels: {}", self.label_mode.label());
    }
    ```
  - 모드 전환만으로 추가 물리 질의·회로도 재구축·`scene_gen` 증가를 일으키지 않는다(`handle_key`의 공통 `requery()`는 같은 뷰·키면 기존 결과를 재사용하므로 `T` 전용 예외 분기를 추가하지 않는다).
  - **`src/tui/app.rs` `#[cfg(test)]` 내부 Spy 테스트 (검토 #2 해소)**:
    - `PaneState.surface`가 `pub(super)`이므로 `app.rs` 내부 테스트에서 `left.surface`와 `right.surface` 양쪽에 `CtxSpy`를 주입해 (a) Split 양쪽 팬이 `T` 순환 시 정확한 `ctx.label_mode`를 수신함, (b) Split에서 왼쪽 `zero_flag` `Port` 선택 시 왼쪽은 `DesignRef::Port`, 오른쪽 물리 레이아웃 팬은 `CrossProbeMap`으로 해석된 `DesignRef::Net`을 `highlight`로 수신함을 직접 검증한다.

- **`src/tui/input.rs`**:
  - `command_key`에 `KeyCode::Char('T') => self.cycle_label_mode(),` 추가(Schematic / P&R / Layout / Split 공통, `repeats()` 미포함으로 `KeyEventKind::Repeat` 수신 시 1회만 전환; 검색·도움말 모달에서는 기존 입력 처리 유지).

- **`src/tui/view.rs`**:
  - **Split `Port ↔ Net` 하이라이트 해석 (`pane_highlight`)**:
    ```rust
    fn pane_highlight(&self, right: bool) -> Option<DesignRef> {
        let sel = self.selected?;
        if self.pane_view(right) == ViewMode::Layout
            && matches!(sel, DesignRef::Port(..))
            && let Some(xprobe) = self.layout.xprobe.as_ref()
            && let Some(&phys) = xprobe.rtl_to_phys.get(&sel).and_then(|v| v.first())
        {
            return Some(xprobe.resolve(phys));
        }
        Some(sel)
    }
    ```
    좌/우 `surface.render`에 각각 `self.pane_highlight(false)` / `self.pane_highlight(true)`를 전달한다.
  - **완전한 `FrameContext` 리터럴 2곳 (검토 #1 해소)**: 5개 필드(`scene_gen`, `obscured`, `interactive`, `die_view`, `label_mode`)를 모두 명시하고 **`..FrameContext::default()`를 제거**한다(`clippy::needless_update` 0건).
  - **`top_line(&self)` 상단 배지**: `Zoom:` / `Depth:` / `DRC:` 뒤, ` ─ Surface:` 바로 앞에 비기본 모드일 때만 출력(`Auto`: 출력 없음, `All`: ` ─ Labels: All` 노란 굵게, `Off`: ` ─ Labels: Off` `MUTED`). 80열 좁은 터미널에서는 긴 상태 정보 뒤의 상단 배지가 잘릴 수 있으나 전환 직후 상태바 앞부분에 `Labels: All/Off`가 항상 표시된다. 하단 범례는 늘리지 않는다.

- **`src/tui/modals.rs` (41행 인덱스 검증 — 권고 #4 해소)**:
  - `HELP` 배열을 40행(V2) → **41행**으로 확장해 `D`(`33`) 바로 다음·`e`(`35`) 바로 앞에 `("T", "Cycle label visibility (Auto / All / Off)")`(`34`)를 삽입한다.
    - 0-based 인덱스: `g=24, m=25, P=26, t=27, { / }=28, x=29, w=30, V=31, ( / )=32, D=33, T=34, e=35, Esc=36, q=37, z=38, j=39, Search=40`.
    - 24행 터미널(내부 22행): 첫 페이지 `[0..22)`, `End` 페이지 `[19..41)` → 기존 Help 테스트(`tui_integration.rs` 120열, `tui_sta.rs`, `tui_spef_rc.rs`, `tui_drc.rs`, `synopsys_tui.rs` 160열, `phase2_integration.rs` 200열, `pnr_integration.rs` 240열)의 모든 상대 행·스크롤 단언 100% 보존.
  - `render_help` 모달 폭 `60 → 66`(내부 64열: 키 19 + `T` 설명 41 = 60열, 기존 `g` 행 63열까지 80열 터미널에서 우측 잘림 없이 온전히 표시).
  - **`tests/tui_labels.rs`**: `T` 순환, `KeyEventKind::Repeat` 무시, 상태바·상단 배지(`Auto` 부재, `All`/`Off` 표시), `BoxSurface`에서 `T → Off` 시 캔버스 라벨 소거(V3.0 배선으로 즉시 검증 가능!), `?` 도움말 `T` 항목 및 24행 스크롤 검증.

---

#### 5. Wave V3.2 통합 E2E 검증 · `README.md` 갱신 · 릴리스 게이트 (`main`, Orchestrator)

- **통합 E2E 테스트 (`tests/v3_label_e2e.rs` — 검토 #8 해소)**:
  1. **`02_alu_hier.v` 재현 가능 좌표 회귀 검증 (`120×40` `TestBackend` → `54×36` 단일 캔버스, `Box`/`Braille`/`HalfBlock`/`rasterize_scene_with_context`)**:
     - 최초 렌더 후 카메라를 `u_dec` 중심 `(32.5, 6.0)`, `zoom = 0.53`에 명시 고정한다(클릭 시 `canvas.x`/`canvas.y` 오프셋 적용).
     - `Auto` 비선택: `"u_dec : d…"`가 `u_dec` 내부 열(`[22..32)`, 15행)에 실제로 표시되고(빈 화면 통과 방지!), 겹침 문자열(`"u_dec : decoder:0]"`, `"insalu_op"`, `"clrdata1"`, `"[31:0]"`)이 0건이며 테두리 훼손이 없음을 확인.
     - `u_dec` 클릭/선택(`zoom = 0.53`): `"u_dec : d…"`와 16행 `"instr"`이 생존하고, 15행 제목과 겹치는 `"alu_op"`·16행 `"instr"`에 맞닿는 `"rs1"`은 깔끔히 탈락함을 확인.
     - `zoom = 0.75` (`u_dec` 중심): `"instr"`과 `"alu_op"`가 1칸 간격으로 공존하며, 버스 채널 중심 뷰에서 `"[31:0]"`이 충돌 없이 표시됨을 확인.
     - `T` 3회 입력(`All` → `Off` → `Auto`)으로 라벨 수·상태바·상단 배지 전환 확인.
  2. **물리 레이아웃 + `TEXT` + DRC/STA + V2 광학 다이뷰 + Split `Port↔Net` + 다층 DEF 포트 + 래스터 픽셀 E2E**:
     - **실제 `TEXT` 검증**: `fixtures/synopsys/alu_top.oas`(`met1` `TEXT`: `clk`, `instr`, `alu_result[0]`, `zero_flag`) 및 `fixtures/layout/sample_chip.gds`(`VDD`, `VSS`, `IN`, `OUT`)에 `DieMap`을 붙여 `HalfBlock`과 `rasterize_scene_with_context`에서 V2 광학 다이뷰(`die_view: true`, `die_blend > 0.35`) 시 비선택 `TEXT` 억제 → `T → All` 또는 `die_view: false` (`D`) 또는 확대(`die_blend == 0.0`) 시 복원 검증.
     - **DEF + DRC/STA + Split**: `fixtures/synopsys/alu_icc2.def` + `alu_drc.rve`(위반 선택 시 라벨 생성) + `alu_timing.rpt`(슬랙·매치 단계 라벨)에서 `Overlay` 라벨이 `Selected`/하위 라벨보다 우선 배치되고 고유 경고색을 유지함을 확인; `02_alu_hier.v` + `alu_sky130.def` Split에서 왼쪽 `zero_flag` `Port` 선택 시 오른쪽 물리 `zero_flag` `Net` 라벨이 `Selected`로 승격됨을 확인.
     - **다층 DEF `+ PORT`**: `met1`+`met3` 2층 포트가 양층 표시 시 1개, `met1` 숨김 시 `met3`에 1개, 양층 숨김 시 0개로 렌더·SVG 출력됨을 확인.
     - **래스터 픽셀 & Kitty 캐시**: `rasterize_scene_with_context`로 고정 셀의 `'…'` 글리프 픽셀과 셀 사각형 내부 다크 필(외부 인접 셀 무침범)을 픽셀 대조하고, `GfxSurface` Kitty가 `T`/`D` 변경에 재전송·재적중하고 `interactive` 변경에는 캐시 적중함을 확인.
- **`README.md` 갱신 (권고 #4 해소)**:
  - `Features`: 스마트 라벨 충돌 회피·박스 내부 `…` 클리핑·픽셀 가독성 백드롭·`T` 모드 순환 요약 반영.
  - `Keybindings` 표(`README.md:195-239`, 현행 38행 — `/: Search` 통합): V2가 추가한 `D`를 중복하지 않고 `D` 다음·`e` 앞에 `T` 행 1줄 추가.
  - `Library API note`(`README.md:290`): `FrameContext`의 5개 필드(`scene_gen`, `obscured`, `interactive`, `die_view`, `label_mode`)와 기본값을 정확히 명시.
  - `Terminal TUI Capture`(`README.md:29-50`): V3 적용된 실제 `sililand fixtures/verilog/02_alu_hier.v --surface box` 출력으로 갱신.
- **최종 검증 게이트**:
  - `cargo fmt --check`
  - `cargo clippy --locked --all-targets -- -D warnings`
  - `cargo test --locked`
  - `cargo bench --no-run`
  - `cargo test --release --locked --test phys_hier_perf -- --nocapture` (104k array/flat 최악 프레임 `< 33 ms`, overview `< 33 ms`, Linux `VmHWM < 250 MB` 유지)

---

### 2.2 파일 소유권 표 (Wave V3.1 파일 중복 = ∅)

| 단계 / 트랙 | 브랜치 | 독점 소유 파일 | 읽기 전용 참조 |
|---|---|---|---|
| **V3.0** (선행 고정) | `main` | `src/render/labels.rs` *(계약 + `Off`/화면-컬링 스텁)*, `src/render/mod.rs`, `src/render/box_tui.rs` *(`BoxScratch.placer` 실사용 배선)*, `src/tui/view.rs` *(`..Default` 정합)*, `tests/render_surfaces.rs` *(`..Default` 정합)* | 전체 코드베이스 |
| **Track V3-A** (라벨 엔진 & 다층 DEF 포트) | `feat/v3-label-placer` | `src/render/labels.rs`, `src/phys/mod.rs`, `src/phys/def_lef.rs`, `src/phys/hier.rs`, `tests/label_placer.rs` | `src/scene.rs`, `src/render/mod.rs`, `src/schematic/{mod,route}.rs`, `src/phys/{drc,cross_probe}.rs`, `src/sta/overlay.rs`, `src/pnr/scene.rs`, `tests/def_icc2.rs`, `tests/phys_def_xprobe.rs`, `tests/phys_hier_perf.rs` |
| **Track V3-B** (잔여 서피스 · 백드롭 · Gfx 캐시) | `feat/v3-render-surfaces` | `src/render/box_tui.rs`, `src/render/pixel.rs`, `src/render/braille.rs`, `src/render/halfblock.rs`, `src/render/raster.rs`, `src/render/gfx.rs`, `tests/render_surfaces.rs` | `src/render/labels.rs`, `src/render/mod.rs`, `tests/render_export.rs`, `tests/sta_overlay.rs` |
| **Track V3-C** (TUI `T` 토글 · Split · Help) | `feat/v3-tui-labels` | `src/tui/app.rs`, `src/tui/input.rs`, `src/tui/view.rs`, `src/tui/modals.rs`, `tests/tui_labels.rs` | `src/render/mod.rs`, `src/render/labels.rs`, `src/phys/cross_probe.rs`, `tests/tui_drc.rs`, `tests/tui_sta.rs`, `tests/tui_spef_rc.rs`, `tests/synopsys_tui.rs`, `tests/tui_integration.rs` |
| **Wave V3.2** (통합 · E2E · 문서) | `main` | `tests/v3_label_e2e.rs`, `README.md` *(병합 보정 시만 해당 파일 최소 수정)* | 전 트랙 병합 결과, `fixtures/verilog/02_alu_hier.v`, `fixtures/synopsys/*`, `fixtures/layout/*` |

- **Wave V3.1 교집합 검증**: A(5파일) ∩ B(7파일) = ∅, A ∩ C(5파일) = ∅, B ∩ C = ∅ (합집합 17파일, 겹침 0건).

> **워커 위생 규칙 (전 단계 필수)**: 모든 Orchestrator와 트랙 워커는 작업 디렉터리·임시 경로·worktree 어디서도 **`rm -rf`를 절대 실행하지 않는다 (NEVER run `rm -rf`)**. 임시 테스트 파일은 **`CARGO_TARGET_TMPDIR`**(`env!("CARGO_TARGET_TMPDIR")` 또는 기존 테스트 패턴의 PID 태그 파일 후 `fs::remove_file`)만 사용한다(`tempfile` 크레이트는 `Cargo.toml`/`Cargo.lock`에 없으므로 추가 금지).

---

### 2.3 3단계 실행 흐름

```text
[V3.0 계약·FrameContext·Box 실사용 배선 고정 (main, Orchestrator)]
  - src/render/labels.rs: LabelMode, PlacedLabel, 'static LabelPlacer (화면 컬링 + Off 스텁, 미사용 내부 필드 0)
  - src/render/mod.rs: pub use labels::LabelMode, FrameContext.label_mode 추가 (V1 interactive / V2 die_view 보존), BoxSurface ctx 전달
  - src/render/box_tui.rs: BoxScratch.placer + Symbol 예약 + 기하 후 draw_placed_label 실사용 배선 (dead_code 0건)
  - src/tui/view.rs & tests/render_surfaces.rs: 부분 FrameContext 리터럴 ..FrameContext::default() 정합
  - 게이트(fmt / clippy --locked -D warnings / test --locked / bench --no-run) 통과 후 Wave V3.1 분기
        │
        ├──▶ [Wave V3.1 / Track V3-A] feat/v3-label-placer    (labels.rs + 단위테스트, phys/{mod,def_lef,hier}.rs, tests/label_placer.rs)
        ├──▶ [Wave V3.1 / Track V3-B] feat/v3-render-surfaces (box_tui, pixel, braille, halfblock, raster, gfx, tests/render_surfaces.rs)
        └──▶ [Wave V3.1 / Track V3-C] feat/v3-tui-labels      (tui/{app(+Spy테스트),input,view,modals}.rs, tests/tui_labels.rs)
        │
        ▼ (3개 브랜치 main 순차 병합 + cargo test --locked 통과)
[Wave V3.2 통합 E2E · README · 성능 게이트 (main, Orchestrator)]
  - tests/v3_label_e2e.rs: 02_alu_hier.v u_dec(32.5,6.0) 0.53/0.75, alu_top.oas/sample_chip.gds TEXT + V2 다이뷰,
                           alu_icc2.def+DRC/STA, Split Port↔Net, 다층 DEF 포트 필터, raster 필/글리프, GfxFrameKey(T/D/interactive)
  - README.md: Keybindings(V2 D 비중복 + V3 T), Features, Library API note(5필드 FrameContext), 깔끔한 TUI 캡처 갱신
  - 최종 게이트: fmt + clippy(--locked -D warnings) + test(--locked) + bench(--no-run) + release phys_hier_perf 확인
```

---

## 3. 가드·과설계 감사 반영 (Added Guards & Left Out)

### Added Guards

| Guard | 일상적 사용에서 도달하는 조건 | 사용자가 보는 결과 |
|---|---|---|
| 2D 점유 비트셋 충돌 회피 + 1셀 수평 여백 (`labels.rs`) | 축소·고밀도 회로도나 물리 레이아웃에서 같은 행의 인접 라벨이 맞닿거나 겹칠 때 | `Overlay > Selected > Title > Port > Detail` 순으로 상위 라벨만 남고 충돌하는 하위 라벨은 생략됨(`T → All`로 전체 확인) |
| `Symbol` 중앙 텍스트 사전 예약 (`labels.rs`, `box_tui/pixel/raster.rs`) | 게이트(`MUX`/`DFF` 등) 선택 시 핀 라벨이나 제목이 중앙 기호 행과 겹칠 때 | `Overlay`를 제외한 라벨이 `MUX`의 일부를 지우지 않고 온전한 기호 또는 비중첩 핀만 표시됨 |
| 박스 내부 폭·높이 검사 + `…` 클리핑 (`labels.rs`) | `camera.zoom < 1.0`이나 좁은 셀에서 박스 내부 폭/높이가 부족할 때 | 내부 행이 없으면 생략하고, 폭이 부족하면 `u_dec : d…` 형태로 잘라 테두리·와이어·인접 블록을 덮지 않음 |
| 회로도 핀·`[31:0]` `zoom < 0.75` 숨김 (`labels.rs`) | 일반 터미널 크기에서 회로도를 75% 미만으로 축소해 볼 때 | 비선택 핀과 버스 폭이 숨겨져 블록도가 깔끔히 읽힘; 선택 시 줌 숨김만 우회해 경계 내 비중첩 핀 표시, `>= 0.75` 확대 시 전체 후보 복원 |
| 픽셀 서피스 V2 광학 다이 활성 시 비선택 `PhysPin`/`PhysText` 억제 (`labels.rs`) | `HalfBlock`/`Kitty`/`Sixel`에서 V2 광학 다이뷰가 활성(`ctx.die_view && die_blend > 0.35`)일 때 | 무지개빛 다이 배경 위에서 `Overlay`·선택 항목·맞는 매크로 제목만 남고 나머지 핀/텍스트는 확대(`die_blend <= 0.35`)·`D` CAD 전환·`T → All` 전까지 숨겨짐 |
| 라벨 셀 사각형 한정 백드롭(`raster.rs`, `halfblock.rs`) + 공백 전용 생략 | 밝은 메탈·광학 다이 위에 글자를 그리거나 공백 전용 라벨이 있을 때 | 문자 셀 안쪽만 어둡게 대비를 높여 이웃 배선·픽셀을 침범하지 않으며 공백 문자열에 어두운 얼룩이 생기지 않음 |
| 다층 DEF `+ PORT` `port_id` 중복 제거 (`phys/{mod,def_lef,hier}.rs`) | 단일 `+ PORT`에 다중 도형이나 복수 레이어(`met1`+`met3`)가 있고 레이어 필터를 바꿀 때 | 가시 레이어가 하나라도 켜져 있으면 합집합 중심에 1개 라벨이 유지되고 모두 끄면 0개(별개 `+ PORT`는 각각 1개 유지) |
| Split `Port → Net` 하이라이트 해석 (`tui/view.rs`) | Split 뷰에서 왼쪽 회로도 포트를 클릭해 오른쪽 물리 레이아웃을 볼 때 | 왼쪽 `Port`와 짝지어진 오른쪽 DEF `Net` 배선·핀 라벨이 함께 강조·승격됨 |
| `T` 키 반복 입력 제외 (`tui/input.rs`) | 사용자가 `T` 키를 길게 눌러 `KeyEventKind::Repeat`가 들어올 때 | 1회만 전환(`Auto → All`)되어 모드가 깜빡이지 않음 |

### Left Out, and the Result

- **물리 전역 `1/8` 과밀 컷(`PHYS_CROWD_RATIO`) 및 별도 `zoom < 0.25` 일괄 컷**: 관측 근거 없는 전역 일괄 숨김으로 반대편 고립 핀까지 지우는 과설계를 제거했다. 대형 칩 CAD 보기에서는 2D 셀 충돌만 적용되므로 희소한 핀은 유지되고 겹치는 클러스터만 솎아진다.
- **고정 `inner < 6` / `bh < 3` 핀 컷 및 `!boxes.is_empty()` 버스 예외**: 실제 박스 내부 폭·높이 검사와 출력 접점(`contact`) 판별로 대체했다. 좁은 박스의 짧은 핀이 불필요하게 사라지거나 단독 테스트 라벨이 박스 유무에 따라 숨겨지지 않는다.
- **`Primitive::Label` / `SceneItem` 구조체 필드 추가**: 공개 API·기존 테스트 리터럴·V1 `64 B`/`48 B` 크기를 지키기 위해 우선순위와 소유권은 `LabelPlacer`에서 도출한다.
- **`LabelMode::All`의 비가시 레이어·물리 LOD 강제 복원**: `All`은 현재 `Scene`에 질의된 가시 레이어 라벨만 충돌 회피 없이 원문 출력한다. 숨긴 레이어나 `hier.rs` LOD에서 이미 제외된 도형은 복원되지 않는다.
- **SVG 내보내기(`src/export/svg.rs`)의 화면 충돌 컬링·말줄임**: 벡터 SVG는 임의 배율 확대용이므로 화면 셀 생략을 적용하지 않는다(다층 DEF `+ PORT` 중복 제거만 공통 적용).
- **다방향 오프셋 시프트·리더선 재배치, CLI `--labels` 플래그, 라벨 종류별 세부 토글 모달**: 패닝 중 라벨 튐과 설정 복잡도를 피하기 위해 기본 `Auto` + `T` 3상태 순환만 제공한다.
- **`unicode-width` 기반 동아시아 전각(2셀) 폭 계산**: 신규 의존성 0건과 현행 1 `char` = 1 셀 규약을 유지한다. 전각·결합 문자가 포함된 식별자는 실제 터미널 폭과 1셀 이상 차이가 날 수 있고, `raster.rs`에서 `'★'`·`'…'` 외 비ASCII 문자는 `'?'`로 표시된다.

---

## 4. 트랙별 워커 Brief

### Brief V3.0 — Orchestrator (`main`, Wave V3.1 분기 전 선행 1커밋)
```text
Goal: Freeze `LabelMode`, `PlacedLabel`, and `'static LabelPlacer` in `src/render/labels.rs`, add `pub label_mode: LabelMode` to `FrameContext`, wire `BoxScratch` to call `LabelPlacer` (supporting `LabelMode::Off` and screen-cell label collection right away), and align `FrameContext` literals so Wave V3.1 tracks build and pass Clippy independently with zero file overlap.
Size: core about 115 lines; stop and report if new/rewritten product code reaches 345 lines
Don't: add any dependency to `Cargo.toml`; add unused V3-A internal fields/tiers or `#[allow(dead_code)]` in `labels.rs`; add fields to `Primitive::Label` or `SceneItem`; remove `draw_label` yet (still used by `pixel.rs` until V3-B); change public signatures of `render_box`, `rasterize_scene`, or `rasterize_scene_with_context`; drop/rename V1 `interactive` or V2 `die_view`; touch `src/phys/*` or `src/tui/{app,input,modals}.rs`; NEVER run `rm -rf`
Done when:
  - `src/render/labels.rs` defines `pub enum LabelMode { #[default] Auto, All, Off }` (`next()`, `label()`), `pub(crate) struct PlacedLabel { col, row, item_idx, truncated: Option<SmolStr>, color, bold }` + `text(&Scene) -> &str`, and `'static` `#[derive(Debug, Default)] pub(crate) struct LabelPlacer` with frozen methods `reset(area, optical_surface)`, `reserve_symbol_text(col_start, col_end, row)`, and `place(scene, layers, camera, highlight, ctx) -> &[PlacedLabel]` (stub returns `&[]` on `Off`, collects visible-layer labels by screen-cell bounds in `(z_order, item_idx)` order on `Auto`/`All`, keeps native overlay colors).
  - `src/render/mod.rs` exports `pub use labels::LabelMode;`, adds `pub label_mode: LabelMode` to `FrameContext` (preserving `scene_gen`, `obscured`, `interactive`, `die_view`), and forwards `ctx` in `BoxSurface::render`.
  - `src/render/box_tui.rs` stores `placer: LabelPlacer` in `BoxScratch`, calls `reset(area, false)` and `reserve_symbol_text(...)` on `Primitive::Symbol`, skips `Primitive::Label` inside `draw_items`, and draws `placer.place(...)` afterwards via `draw_placed_label` (`render_box` forwards `FrameContext::default()`).
  - Partial `FrameContext` literals in `src/tui/view.rs` and `tests/render_surfaces.rs` compile with `..FrameContext::default()`.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, and `cargo bench --no-run` pass.
Objections: one section in the report, with file:line evidence
```

### Brief V3-A — Track V3-A (`feat/v3-label-placer`, 코어 라벨 엔진 & 다층 DEF 포트 보존)
```text
Goal: Implement full `Auto` priority/collision/clamping/selection/optical-die placement in `src/render/labels.rs` with unit tests inside `labels.rs`, and preserve multi-shape/multi-layer DEF `+ PORT` labels across layer filters via `PhysLabel.port_id` + `Walk` deduplication in `src/phys/{mod,def_lef,hier}.rs` and `tests/label_placer.rs`.
Size: core about 270 lines; stop and report if new/rewritten product code reaches 810 lines
Don't: change `LabelPlacer`'s frozen V3.0 `pub(crate)` method signatures; add lifetimes to `LabelPlacer` or use `unsafe`; grow `size_of::<PhysShape>()` past 56 B or change `PhysGeom::label` public signature; add global `1/8` crowding cuts, separate `0.25` zoom cuts, `inner < 6`/`bh < 3` magic cuts, or `!boxes.is_empty()` hacks; register LEF `OBS`/pin inner rects or routed wire rects as `OwnerBox`; suppress labels on `optical_surface == false`; touch `src/scene.rs`, `src/render/{mod,box_tui,pixel,braille,halfblock,raster,gfx}.rs`, or `src/tui/*`; use `tempfile` (use `CARGO_TARGET_TMPDIR`); NEVER run `rm -rf`
Done when:
  - `LabelPlacer::place` (`src/render/labels.rs`):
    - Collects visible-layer `Primitive::Label` candidates from `scene.items` by screen-cell bounds; skips owner-box indexing, sorting, and occupancy bitset clearing when no candidates need them.
    - Builds `OwnerBox` from `scene.items` (decoupled from layer visibility so hiding `Blocks` never turns titles into buses), using O(1) preceding-box fast path + axis-adaptive (`X`/`Y`) sorted `prefix_max` scan (`while i > 0 { i -= 1; ... }`, honest O(log N + k) bound); on physical layouts registers only `PhysicalCell`/`Instance` `Rect`s preferring `prBoundary` (fallback `fill: None` collapsed `summary_box`), leaving LEF-less left-aligned component labels unclipped.
    - Handles selection promotion for schematic `PORTS`/`BLOCKS`/`Symbol`/`assign` (`Aabb::contains`, `highlight.is_some()`), schematic `[31:0]` bus labels via contact `(pos.x - 1.0, pos.y + 1.0)` matching driver box edge or `BUSES` net polyline, P&R outer `PNR_LABELS` linked to preceding `PINS` marker within Manhattan distance 1.5, and direct `item.design_ref` matches.
    - Places in order: `Overlay` (native warning colors, no selection dim) -> `reserve_symbol_text` cells (`MUX` etc. protected from selected pins) -> `Selected` (bypasses zoom-hide/optical-suppress only; keeps box bounds & 2D collision) -> `Title` -> `Port` -> `Detail` (stable `(tier, z_order, item_idx)` order).
    - Checks row bounds and visible column intersection `[col.max(0), (col+len).min(w))` BEFORE converting `c0`/`c1` to `usize`, then tests `[c0.saturating_sub(1)..(c1+1).min(w))` and marks `[c0..c1)` while keeping unclipped `PlacedLabel.col`.
    - Enforces both `inner_w >= 1` and `inner_h >= 1` for box-owned labels (nudging `SchematicTitle` from `by0` into `by0 + 1` when `inner_h >= 1`, clamping `SchematicPort` start to `bx0 + 1`), truncates overflowing titles/ports on char boundaries with `'…'`, hides non-selected schematic pins & bus labels when `zoom < 0.75`, and suppresses non-selected `PhysPin`/`PhysText` only when `optical_surface && ctx.die_view && scene.die_map.as_ref().is_some_and(|d| die_blend(d.bounds, camera, area) > 0.35)`.
  - `src/phys/mod.rs` adds `pub(crate) port_id: Option<u32>` inside boxed `PhysLabel` (`size_of::<PhysShape>() == 56 B`) + `PhysGeom::port_label`; `src/phys/def_lef.rs::DefBuilder::port` emits 1 centered label per distinct layer touched by a `+ PORT` with a shared `port_id`; `src/phys/hier.rs::Walk` deduplicates by `port_id` (0 alloc when unused) so a `met1`+`met3` port renders/exports 1 label with both on, 1 label on `met3` when `met1` is hidden, 0 with both off, and separate `+ PORT`s preserve `["b", "b"]`.
  - Unit tests inside `src/render/labels.rs` `#[cfg(test)]` cover all 5 tiers, overlay native colors, 4 selection sources, hidden-Blocks role preservation, 1,000-block single-column lookup, col-0/left-clip unsigned safety, 1-cell breathing margin, zoomed-out edge collection, inner-height/MUX reservation, and optical die `> 0.35` vs `<= 0.35` vs `optical_surface == false`.
  - `tests/label_placer.rs` covers public DEF multi-shape and multi-layer `+ PORT` filtering (`query_viewport` & `export_scene`), `["b", "b"]`, `size_of::<PhysShape>() <= 56`, and `render_box` on `02_alu_hier.v` at `u_dec (32.5, 6.0)` `zoom = 0.53` and `0.75`.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked` pass.
Objections: one section in the report, with file:line evidence
```

### Brief V3-B — Track V3-B (`feat/v3-render-surfaces`, 잔여 서피스 배선 · 백드롭 · `RasterScratch` · `GfxFrameKey`)
```text
Goal: Wire `LabelPlacer` across `Braille`, `HalfBlock`, and `Kitty`/`Sixel` (`raster.rs` + `gfx.rs`) using `<= 7`-argument functions (`PixelScratch`, `RasterScratch`), confine dark backdrops strictly inside label character cell rects, add the 5x7 `'…'` glyph, and freeze `GfxFrameKey` (`label_mode` + `die_view`, NO `interactive`).
Size: core about 195 lines; stop and report if new/rewritten product code reaches 585 lines
Don't: modify `src/render/labels.rs`, `src/render/mod.rs`, `src/scene.rs`, `src/tui/*`, or `tests/render_export.rs`; depend on private fields/methods of Track V3-A; put `interactive` into `GfxFrameKey`; change public signatures of `render_box`, `rasterize_scene`, or `rasterize_scene_with_context`; replace `Primitive::Symbol`'s `.take(inner)` clipping with `'…'`; bleed raster pills outside `[col*fw..(col+len)*fw) x [row*fh..(row+1)*fh)` or paint backdrops on whitespace-only labels; leave `draw_label`/`Painter::label` as dead code; NEVER run `rm -rf`
Done when:
  - `src/render/box_tui.rs` extends `draw_placed_label` with `backdrop: Option<Rgba>` (skipping backdrop on whitespace-only text and passing `None` from `BoxScratch`), and removes now-unused `draw_label` / `Painter::label`.
  - `src/render/pixel.rs`, `braille.rs`, and `halfblock.rs` bundle `PixelScratch { visible, pen, placer, symbols }` so `draw_scene` and label helpers stay `<= 7` args; `Symbol` text is `.take(inner)`-clipped and reserved via `reserve_symbol_text`; `BrailleSurface` uses `reset(area, false)` + `backdrop: None` and `HalfBlockSurface` uses `reset(area, true)` + `backdrop: Some(BACKGROUND)` on label character cells only.
  - `src/render/raster.rs` shares ONE internal `rasterize_scene_into(..., ctx, &mut RasterScratch { visible, placer })` (`<= 7` args) across `rasterize_scene`, `rasterize_scene_with_context`, and `GfxSurface::render`; draws V2 die background & geometry, reserves `Symbol` text (`!matches!(kind, And | Or | Xor | Not)`), paints `LABEL_PILL_BG = Rgba(10, 12, 18, 185)` strictly inside `[col*fw..(col+len)*fw) x [row*fh..(row+1)*fh)` BEFORE glyphs (skipping `text.trim().is_empty()`), and adds `'…'` -> `[0x40, 0x00, 0x40, 0x00, 0x40]` in `glyph()`.
  - `src/render/gfx.rs` freezes `GfxFrameKey = { scene_gen, camera, highlight, area, font_size, die_view, label_mode }` (NO `interactive`), keeps `compress && !ctx.interactive`, and reuses `self.scratch: RasterScratch` via `rasterize_scene_into`.
  - `tests/render_surfaces.rs` verifies `LabelMode::Off` across all 4 surfaces, `HalfBlock` cell backdrop over bright fills without touching adjacent cells, `rasterize_scene_with_context` `'…'` glyph (distinct from `'?'`/'.'), confined pill contrast + adjacent-cell pixel invariance + whitespace pill skip, and Kitty cache invalidation on `label_mode`/`die_view` flips plus cache hit on `interactive` flip.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked` pass.
Objections: one section in the report, with file:line evidence
```

### Brief V3-C — Track V3-C (`feat/v3-tui-labels`, 인터랙티브 `T` 토글 · Split `Port↔Net` · 도움말)
```text
Goal: Add interactive `T` label-mode cycling (`Auto -> All -> Off -> Auto`), Split `Port -> Net` layout highlight resolution, exhaustive `FrameContext` wiring, compact top-bar badges (`All`/`Off`), and 41-row `HELP` across `src/tui/{app,input,view,modals}.rs`, with dual-pane `Spy` tests in `src/tui/app.rs` and headless integration tests in `tests/tui_labels.rs`.
Size: core about 48 lines; stop and report if new/rewritten product code reaches 144 lines
Don't: modify `src/render/*`, `src/main.rs`, `src/tui/mod.rs`, or `README.md`; leave `..FrameContext::default()` on the 2 exhaustive `FrameContext` literals in `src/tui/view.rs` (`clippy::needless_update`); add a `T`-specific `requery()` bypass or bump `scene_gen` on `T`; repeat `T` on `KeyEventKind::Repeat`; show a top-bar `Labels:` badge in default `Auto`; break existing Help row ordering or 24-row pagination tests; NEVER run `rm -rf`
Done when:
  - `App` holds `pub label_mode: LabelMode` (default `Auto`) and `pub(crate) fn cycle_label_mode(&mut self)` advancing `Auto -> All -> Off -> Auto` and setting `self.status = format!("Labels: {}", self.label_mode.label())`.
  - `src/tui/input.rs` binds `KeyCode::Char('T') => self.cycle_label_mode()` (non-repeating, active across Schematic, P&R, Layout, and Split).
  - `src/tui/view.rs` resolves `DesignRef::Port` through `CrossProbeMap` (`pane_highlight`) for physical layout panes, passes all 5 `FrameContext` fields explicitly to both panes (no `..FrameContext::default()`), and shows ` ─ Labels: All` (yellow bold) / ` ─ Labels: Off` (muted) right before ` ─ Surface:` only when `label_mode != LabelMode::Auto`.
  - `src/tui/modals.rs` expands `HELP` from 40 to 41 entries (`D=33`, `T=34` `"Cycle label visibility (Auto / All / Off)"`, `e=35`, ..., `Search=40`) and widens `render_help` modal from 60 to 66 columns.
  - `src/tui/app.rs` `#[cfg(test)]` injects a dual-pane `Spy` verifying exact `ctx.label_mode` on both Split panes and Split `Port -> Net` `highlight` resolution (`zero_flag`) on the physical layout pane.
  - `tests/tui_labels.rs` verifies `T` cycling, `KeyEventKind::Repeat` ignore, status text, top-bar badge absence in `Auto` and presence in `All`/`Off`, `LabelMode::Off` clearing `BoxSurface` canvas labels, and `HELP` 41-row pagination.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked` pass.
Objections: one section in the report, with file:line evidence
```

### Brief Wave V3.2 — Orchestrator (`main`, Wave V3.1 전 트랙 병합 후)
```text
Goal: Merge Tracks V3-A, V3-B, and V3-C onto `main`, add reproducible cross-surface/pixel end-to-end tests in `tests/v3_label_e2e.rs`, update `README.md` (Features, Keybindings without duplicating `D`, 5-field `FrameContext` Library API note, and clean `02_alu_hier.v` TUI capture), and pass the full verification and release performance gate.
Size: core about 15 product code lines (merge alignment only; tests and README.md excluded); stop and report if new/rewritten product code reaches 45 lines
Don't: add CLI `--labels` flags or `ViewerOptions` fields; test GDS/OASIS `TEXT` on a DEF without `TEXT`; assert `02_alu_hier.v` without centering `u_dec` into the `54x36` canvas; weaken or skip any existing test; use `tempfile` (use `CARGO_TARGET_TMPDIR`); NEVER run `rm -rf`
Done when:
  - `tests/v3_label_e2e.rs` verifies:
    (a) `02_alu_hier.v` on `120x40` (`54x36` canvas) centered at `u_dec (32.5, 6.0)` with `zoom = 0.53`: `"u_dec : d…"` appears inside `u_dec`'s border (no border overwrite, no `u_dec : decoder:0]` / `insalu_op` / `clrdata1` / `[31:0]`); selecting `u_dec` reveals `"u_dec : d…"` + `"instr"` cleanly; `zoom = 0.75` shows `"instr"` and `"alu_op"` separated by 1 cell and channel `[31:0]` cleanly; `T` cycles `Auto -> All -> Off -> Auto`.
    (b) `fixtures/synopsys/alu_top.oas` and/or `fixtures/layout/sample_chip.gds` verify real physical `TEXT` suppression under active V2 optical die (`HalfBlock` & `rasterize_scene_with_context`, `die_blend > 0.35`) and restoration on `T -> All` / `D` CAD / zoom-in (`die_blend == 0.0`).
    (c) `fixtures/synopsys/alu_icc2.def` + `alu_drc.rve` (selected violation) + `alu_timing.rpt` verify `Overlay` priority & native colors; `02_alu_hier.v` + `alu_sky130.def` Split verifies `zero_flag` `Port -> Net` label promotion; multi-layer DEF `+ PORT` verifies layer-filter preservation (both on -> 1, `met1` off -> 1 on `met3`, both off -> 0).
    (d) `rasterize_scene_with_context` verifies `'…'` glyph pixels and cell-confined dark pill (adjacent non-label cell untouched); `GfxSurface` Kitty invalidates on `T`/`D` and hits cache on `interactive` change.
  - `README.md` matches `modals.rs::HELP` (including `T`, no duplicate `D`), documents all 5 `FrameContext` fields & defaults, and refreshes the `02_alu_hier.v --surface box` capture.
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, `cargo bench --no-run`, and `cargo test --release --locked --test phys_hier_perf -- --nocapture` (worst frame `< 33 ms`, overview `< 33 ms`, Linux `VmHWM < 250 MB`) all pass.
Objections: one section in the report, with file:line evidence
```

---

## 5. 기존 테스트 전수 대조표 (Zero Regression Verification Matrix)

| 테스트 파일 · 위치 | 검증 내용 | V3 보존 근거 |
|---|---|---|
| `tests/render_export.rs:89,151,235,306` | `Primitive::Label` 리터럴 생성, `box_render_snapshot`, 5행 멀티바이트/좌측 클립(`-2.0`), 하이라이트/디밍 | `Primitive::Label` 무변경; `render_box`가 `Auto`로 동작하나 `zoom = 1.0` 비중첩 씬이며 `PlacedLabel.col` 원본 유지 및 `usize` 안전 여백 검사로 스냅샷·`"cdef"`·`"ünï→"`·`"right"`(0열) 100% 동일 |
| `tests/render_surfaces.rs:83,249-295,370-469,628-696,993-1160` | `Primitive::Label` 리터럴, `"  │MU│"` 좁은 심볼 절단, `HalfBlock` `FILL`/`BLOCK`/`BUS` 픽셀 & `"u_alu"`, `one_label("[31:0]")`/`'é' == '?'`, `FrameContext` Kitty/Sixel 캐시 | `Symbol` `.take(inner)` 불변; `HalfBlock`은 문자 셀에만 `.bg(BACKGROUND)` 적용; `raster` 필은 셀 사각형 내부 한정 + 불투명 `TEXT` 글리프·`a == 255` 보존; `FrameContext` 부분 리터럴 7곳 `..FrameContext::default()` 유지; `GfxFrameKey`는 `interactive` 제외·`scene_gen == 0` 매회 전송 유지 |
| `tests/phys_hier_perf.rs:697-720,890-1063` | `query_viewport` `"VDD"` 라벨 존재, `size_of::<PhysShape>() <= 56` / `CellRef <= 96` (및 V1 `SceneItem <= 64`), 104k array/flat `HalfBlock` pan/zoom 최악 `< 33 ms`·overview `< 33 ms`·Linux `VmHWM < 250 MB` | `PhysLabel.port_id` 박싱으로 `PhysShape == 56 B` 불변; `Walk.emitted_ports`는 GDS에서 0할당; 104k 평면 GDS는 라벨 0건이므로 `LabelPlacer`가 박스 인덱스·정렬·비트셋 초기화를 생략(200×60 연속 비트셋 `1,504 B` / 188 `u64` 워드, 원문 무복제) |
| `tests/def_icc2.rs:227-239,610-637` & `tests/phys_def_xprobe.rs:185-209,523-539,1059-1104` | 단일 도형 핀 라벨 `["result_out"]`, `["p1"]`, 2개 `+ PORT` 블록 핀 `b`의 `["b", "b"]`, net bbox, `zero_flag` cross-probe | `DefBuilder::port`는 `+ PORT`당 고유 `port_id` 부여 → 단일 레이어·단일 도형 동일, 2개 `+ PORT`는 여전히 `["b", "b"]`, 다층 단일 `+ PORT`는 `Walk`에서 첫 가시 레이어 1개만 방출 |
| `tests/sta_overlay.rs:306-308,964-990` & `tests/svg_plotter.rs:259-268,319-339` | `design_ref` 합집합 박스, `raster_surface_draws_the_star_glyph`(`★`/`?`/`" "`/`*`), `Primitive::Label` 리터럴, 벡터 SVG | `Primitive::Label`·`design_ref` 무변경; 공백 전용 문자열은 필 생략해 `star != blank` 유지; SVG는 화면 충돌 컬링 미적용 |
| `tests/tui_integration.rs:60-65,201-260,402-405,652-688` | `render_box` `zoom=1.0`, `[Schematic] rv32i_top ─ Zoom:`, `320×100`(fit ≈ 1.40) `u_core`/`u_imem`/`u_dmem`, 24행 Help 스크롤 | 기본 `Auto`는 상단 배지 미출력; `zoom >= 1.0` 회로도 `Node::new` 폭 보장으로 무절단; Help 첫/마지막 페이지 불변 |
| `tests/tui_sta.rs:581-596`, `tests/tui_spef_rc.rs:504-531`, `tests/tui_drc.rs:474-501`, `tests/synopsys_tui.rs:265,469-492`, `tests/phase2_integration.rs:57,134-135`, `tests/pnr_integration.rs:256,471-473` | `HELP` 항목 상대 행 순서(`pg+1..3`, `x+1=w`, `w+1..2`, `m<P<e<Search`), 24행 `End` 시 `P`와 `Search` 공존 (터미널 폭 120/160/200/240열) | `T(34)`를 `D(33)` 뒤·`e(35)` 앞에 삽입 → 모든 상대 행 단언과 `End` 페이지 `[19..41)`의 `P(26)`/`Search(40)` 공존 조건 보존 |
