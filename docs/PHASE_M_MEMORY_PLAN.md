# `sililand` Phase M 구현 계획서 (v2.0): 메모리·파서 효율화

```text
Goal: 3개 순차 단계(M1 대형 평면 레이아웃 예산·지연 오버뷰 → M2 Pixmap 재사용·저메모리 Sixel·Kitty 무보존 캐시 → M3 선언 선행 구조적 Verilog 스트리밍 패스트패스)로 sililand의 상주·피크 메모리를 구조적으로 절감한다.
Size: M1 Core ~150줄 (3x 중단선 450줄) / M2 Core ~320줄 (3x 중단선 960줄) / M3 Core ~420줄 (3x 중단선 1,260줄)
Don't: 신규 Cargo 의존성 추가 금지; unsafe 코드 금지; 요청받지 않은 CLI 플래그·환경변수·설계상 임의 제한 추가 금지; 기존 공개 API 시그니처 및 기존 744개 테스트 훼손 금지
Done when: 각 단계의 재현 가능 실측 게이트(§6) 달성 + cargo fmt/clippy/test/bench --no-run 전수 통과 + 신규 회귀·오라클 테스트 통과
Objections: 본 문서 §5(Added Guards / Left Out)에 근거 파일:줄과 함께 기록
```

- **문서 버전**: **v2.0** (`docs/REVIEW_M_MEMORY.md`의 필수 수정 **F01–F15** 및 보완 권고 **R01–R08** 전수 반영)
- **기준 커밋**: `main` `03ea9b1` (`v0.4.1`, Rust Edition 2024, `rustc 1.99.1`, `[lints.rust] unsafe_code = "forbid"`)
- **신규 Cargo 의존성**: **0건** (`Cargo.toml` · `Cargo.lock` 무변경, 정적 Linux `musl` / AlmaLinux 8 GLIBC 2.28 호환 유지)
- **선행 `search-first` 검토 요약**:
  - **M1**: 내부 BVH·TUI 상태(`src/phys/hier.rs`, `src/tui/`) → 기존 코드 확장(**Extend**).
  - **M2**: `ratatui-image 12.0.0` (`protocol/sixel.rs:38-48`, `protocol/kitty.rs:33-71`) 및 `icy_sixel 0.5.1` (`encoder.rs:130-178`) 실사 근거: `to_rgba8()` 무조건 복제 + `quantette` Oklab/Floyd-Steinberg 임시 버퍼가 Sixel 일시 피크(`+20–31 MiB`)·인코딩 지연(`42 ms`)의 원인이며, `KittyProtoState.transmit_str`이 첫 전송 이후에도 해제되지 않고 `GfxSurface.last`에 잔류한다. → `ratatui-image`는 `Picker`·Kitty 1회 전송에 유지(**Wrap/Reuse**)하고, Sixel 인코딩만 내부 재사용 스크래치 인코더(`src/render/sixel.rs`)로 대체(**Build**), Kitty는 1회 전송 직후 폭-1 클리핑으로 첫 열 행 심볼만 추출해 보관하고 `Protocol::Kitty`를 즉시 해제(**F08**).
  - **M3**: 외부 크레이트(`sverilogparse`, `verilog-netlist-parser`, `sv-netlist`/`slang`, `tree-sitter-verilog`)는 C/C++ FFI(`unsafe_code = "forbid"`·`musl` 위배) 또는 `assign`/`supply`/이스케이프/`SourceSpan` 불일치로 기각. → 기존 `sv-parser`를 완전 폴백으로 유지하면서 선언 선행 구조적 넷리스트용 스트리밍 패스트패스(`src/verilog/fast.rs`)를 내부 구축(**Build + Fallback**).

---

## 1. 진행 순서 및 정량 목표 (재현 가능 실측 기준 · F15)

각 단계는 독립 커밋·검증 가능하며 **M1 → M2 → M3** 순으로 진행한다. 모든 실측은 **동일 Windows x64 머신에서 기준 커밋 `03ea9b1`과 각 단계 완료 커밋의 `release` 바이너리를 격리 OS 프로세스로 비교**한다(§6 고정 측정 조건 참조).

| 순서 | 단계 | 핵심 대상 | 변경 파일 | 선행 이유 |
|---:|---|---|---|---|
| **1** | **Phase M1** | 대형 평면 레이아웃 비선택 도형 예산 · 지연 `overview` | `src/phys/hier.rs`, `src/tui/{app,view,input,flow_session}.rs` | 가장 작은 변경으로 500k 평면 GDS 상주 힙 `-70+ MiB` 절감. 후속 M2 실측 기준 정리. |
| **2** | **Phase M2** | `Pixmap` 재사용 · 저메모리 Sixel · Kitty 무보존 캐시 · `FrameSink` 버퍼 회수 | `src/render/{mod,raster,sixel,gfx}.rs`, `src/tui/mod.rs` | 모든 TUI 세션(`lab`·스키매틱·레이아웃)의 Sixel 피크·인코딩 지연·Kitty 상주 힙 동시 개선. |
| **3** | **Phase M3** | 선언 선행 구조적 Verilog 스트리밍 패스트패스 | `src/verilog.rs` (`mod fast;`), `src/verilog/fast.rs` | 기존 `src/verilog.rs` 이동 없이(`R08`) 대형 `.vg`/평면 넷리스트 피크 `-84%+`·속도 `10×+` 개선. |

### 단계별 정량 목표표 (`03ea9b1` Windows x64 격리 프로세스 실측 대비 · F15)

| 측정 항목 (고정 조건: §6) | `03ea9b1` 실측 | 목표 | 검증 단계 |
|---|---:|---:|---|
| 500k 평면 사각형 GDS (`Sixel 160×45`, 라벨 없음) 첫 렌더·정착 Private | `116.60 / 117.99 MiB` | **`≤ 48 MiB`** (산술 추정 `~44.2 MiB`, R02) | **M1** (M2 후 재측정) |
| 500k 평면 사각형 GDS (`Sixel 160×45`) 프로세스 전체 PeakWS (로드 포함) | `133.76 MiB` | **`≤ 62 MiB`** | **M1 + M2** |
| `lab 5` OASIS Die (`Sixel 160×45`) 프로세스 PeakWS | `26.78 MiB` | **`≤ 15 MiB`** | **M2** |
| `lab 5` OASIS Die (`Sixel 200×50`) 프로세스 PeakWS | `37.91 MiB` | **`≤ 18 MiB`** | **M2** |
| `lab 5` OASIS Die (`Sixel 150×45` 캔버스) 인코딩 단독 / 전체 `draw` 중앙값 (33 ms 대기 제외) | `41.91 ms` (전체 draw) | 인코더 **`≤ 10 ms`**, 전체 `draw` **`≤ 14 ms`** | **M2** |
| `lab 5` OASIS Die (`Kitty 160×45`) 2회 적중 정착 후 Private (`TestBackend` / `FrameSink`) | `14.91 MiB` (`TestBackend`) | **`≤ 6.5 MiB`** (첫 전송·1회 적중·정착 분리 기록, F09) | **M2** |
| 5k 셀 평면 Verilog (`283.8 KiB`) 파싱 PeakWS / PeakCommit | `156.03 / 152.34 MiB` | **`≤ 25 / ≤ 20 MiB`** | **M3** |
| 5k 셀 평면 Verilog (`283.8 KiB`) 파싱 시간 | `925.2 ms` | **`≤ 80 ms`** | **M3** |
| 실 CLI `sililand export 5k_flat.v -o ...` PeakWS | `157.57 MiB` | **`≤ 30 MiB`** | **M3** |
| `alu_syn.vg` 단독 파싱 시 `sv-parser` 호출 횟수 / WS | `1회 / ~15 MiB` | **`0회` / `≤ 8 MiB`** | **M3** |
| 기존 자동화 게이트 (`fmt`, `clippy`, `test`, `bench --no-run`) | 744 passed / 0 failed | **전수 통과 + 신규 회귀·오라클 테스트** | **M1–M3** |

---

## 2. Phase M1 상세 설계 — 대형 평면 레이아웃 비선택 도형 예산 & 지연 오버뷰

### 2.1 범위 고정 (F01 · F03 반영)
- **핵심 원칙**: M1 뷰포트 예산은 **선택 불가능한 비식별 도형(`s.ref_id.is_none() && comp.is_none()`)**에만 적용한다(예: 평면 GDSII의 50만 배선·폴리·비아).
- **100% 보존 대상 (간축 금지, F03)**:
  - 컴포넌트·넷 식별자가 있는 모든 도형(`s.ref_id.is_some() || comp.is_some()`, 예: DEF 컴포넌트/라우팅 넷, 최상위 GDS `SREF` 컴포넌트)
  - 모든 `PhysGeom::Label` (기존 컴포넌트 `2.0` LOD 및 `named_ports` 중복 제거 그대로 유지)
  - 모든 `CellRef` 요약 상자(`summary_box`) 및 STA/RC/DRC 분석 오버레이
  - → DEF의 클릭 최상위 히트, `n`/`N` 선택 순환, Search 이동·강조, `apply_layout_rc_overlay`가 단 한 건도 유실되지 않는다! *(계층 `AREF` 및 DEF 메타데이터 상한은 별도 과제로 남기며, 본 계획에서는 계층/DEF 상한을 주장하지 않는다 — F01·F03.)*
- **`overview_scene()` 예외**: 미니맵은 클릭·선택·RC 분석에 쓰이지 않는 순수 표시용이므로(라벨 제외, 한 점 레이아웃 `tests/phys_gds.rs:1081` 보존), `overview_scene()`에 한해 `OVERVIEW_ITEM_BUDGET = 16_384`를 **단일 `Walk` 공유 예산**으로 적용한다.

### 2.2 구현 설계 (`src/phys/hier.rs`, `src/tui/{app,view,input,flow_session}.rs`)
1. **단일 `Walk` 공유 예산 · 레이어별 최소 몫 비례 배분 (`src/phys/hier.rs`, F01 · F02)**:
   - 상수:
     - `const OVERVIEW_ITEM_BUDGET: usize = 16_384;` (`~1.0 MiB`)
     - `pub(crate) const VIEWPORT_ITEM_BUDGET: usize = 65_536;` (`~4.0 MiB`)
   - 공개 API 시그니처 불변:
     - `PhysicalLayout::query_viewport`, `PhysicalLayout::query_viewport_into`는 기존과 동일하게 예산 없음(`None`, 100% 전수 방출) 유지.
   - 내부 API 추가:
     - `pub(crate) fn query_viewport_budgeted_into(&self, view_world: Aabb, zoom: f64, max_depth: Option<usize>, xprobe: Option<&CrossProbeMap>, max_items: usize, scene: &mut Scene)`
   - **공유 필터 술어 (F02)**:
     - 계수 패스와 방출 패스가 정확히 동일한 헬퍼 `shape_passes(s, xform, identity, local_view, zoom, colors) -> Option<LayerId>`를 호출한다(가시 레이어, `s.bbox().intersects(local_view)`, 변환 후 world AABB의 두 축 `SHAPE_LOD_CELLS = 0.35`, Via의 배율 무관 `VIA_MARKER * zoom >= 0.35`).
     - 계수 패스는 `named_ports`나 `self.items`를 일절 변경하지 않는다.
   - **단일 `Walk` 사전 계수 + 레이어별 몫 배분 (F01 · F02)**:
     - **빠른 단축 조건**: `budget`이 지정된 경우에도 레이아웃 전체의 비선택(또는 overview 시 전체) `Sized`/`Via` 도형 수 합계 `layout.total_shapes <= budget`이면 사전 계수를 생략하고 기존 1패스 정확 방출을 그대로 실행한다(중소 설계·계층 104k `AREF`에서 추가 비용 0!).
     - `total_shapes > budget`일 때만 `Walk` 1회 사전 계수 패스로 **이번 `Walk` 전체에서 실제로 방출될 간축 대상 후보 수**를 레이어별 카운터 `per_layer_hits: Vec<usize>`에 집계한다(확장되는 모든 자식 셀의 비선택 `Sized`/`Via` 포함, overview 시 요약 상자 별도 카운트).
     - `total_hits = per_layer_hits.iter().sum() <= budget`이면(예: 500k 평면 칩 코너 줌인 시 `3,000 <= 65,536`) 간축 없이 **100% 정확 방출**(순서·항목 수 전수 쿼리와 동일).
     - `total_hits > budget`이면:
       - 후보가 1개 이상인 모든 가시 레이어에 최소 몫 `1`을 먼저 보장하고(후보 레이어 수가 `budget` 이하일 때, 희소 1개짜리 레이어 절대 탈락 방지!), 남은 예산을 각 레이어의 `hits - 1`에 비례 배분(`quotas[layer]`, 합계 `<= budget`).
       - 방출 시 레이어별 카운터 `seen[layer]`와 결정적 브레젠험 누적기 `emitted[layer] * hits[layer] <= seen[layer] * quotas[layer]` (또는 정수 비율 판정 `((seen + 1) * quota) / hits > (seen * quota) / hits`, `u128`로 오버플로 차단)을 사용해 기존 `ShapeIndex.roots` 순서를 보존하면서 정확히 `quotas[layer]`개만 균등 방출한다!
       - `overview_scene()`은 `die_map: None`, `Some(1)`, `span == 0` 처리(`tests/phys_die_map.rs:322`, `tests/phys_hier_perf.rs:775`, `tests/phys_gds.rs:1081`)를 유지하며, 간축이 실제 발동된 대형 오버뷰에만 `scene.items.shrink_to_fit()`을 적용한다(작은 미니맵 매 재생성 시 불필요한 재할당 방지, F04).
2. **지연 `overview` 생성 & 세대 불변식 (`src/tui/{app,view,input,flow_session}.rs`, R01)**:
   - `src/tui/app.rs:336`, `src/tui/flow_session.rs:368`, `src/tui/input.rs:348`: 즉시 `overview_scene()` 호출 제거 → `self.layout.overview = None`으로 무효화만 수행.
     - `overview_gen`은 기존과 동일하게 **새 레이아웃 로드 및 레이어 가시성 토글 시점에만** 갱신(불투명도 편집·첫 지연 생성·미니맵 재표시 시 변경 금지, `MinimapCache`·`Search` 동기화 보존).
   - `src/tui/view.rs:281-296` (`render_info` 미니맵 분기):
     - 대여 충돌 방지(R01): `let right = self.right_active(); let is_layout = self.pane_view(right) == ViewMode::Layout;`를 값으로 먼저 구한 뒤, `if is_layout && self.layout.overview.is_none() && let Some(phys) = &self.layout.phys { self.layout.overview = Some(phys.overview_scene()); }`로 1회 채우고 이어서 `left`/`right`와 `layout.overview`, `minimap_cache`를 분리 필드로 대여한다.
3. **`App::requery()` 예산 배선 & 팬/줌 무축소 원칙 (`src/tui/app.rs`, F04)**:
   - `App::requery()`(`src/tui/app.rs:1308`): `phys.query_viewport_budgeted_into(area, camera.zoom, self.layout.max_depth, self.layout.xprobe.as_ref(), VIEWPORT_ITEM_BUDGET, &mut scene)` 호출.
   - **일반 팬/줌 중 `shrink_to` 제거(F04)**: `requery()`에서는 벡터 용량을 줄이지 않아 줌인↔줌아웃 반복 시 재할당·재성장 스래싱을 방지하고 V1 재사용 계약(`tests/phys_hier_perf.rs:86-122`)을 100% 지킨다. 대신 **새 레이아웃/Flow 스테이지/Lab 레슨 교체 시에만** 기존 `pane.scene`을 `Scene::empty()`로 교체해 이전 파일의 대형 용량을 즉시 회수한다.
   - 정확성 경계 명시(F04): 정확성 기준은 `requery()`가 실제로 질의하는 `area`(사방 25% overscan 포함 영역)의 후보 수가 `<= VIEWPORT_ITEM_BUDGET`인 구간이다.

### 2.3 M1 규모 예산 & 테스트
- **Core 추정**: ~150줄 (`3× 중단선`: 450줄)
- **신규 단위·통합 테스트**:
  1. `budgeted_query_exact_boundary_and_sparse_layer_preservation`: 경계 `65,535 / 65,536 / 65,537` 도형, 희소 1개 레이어 + 65,537개 레이어, 회전·확대, 숨긴 레이어, 다층 동일 포트, 확장 SREF 2개 × 40,000개(`Walk` 공유 예산 검증)에서 정확 구간은 전수 쿼리와 순서까지 100% 일치하고 초과 구간은 모든 가시 레이어 보존 및 `<= budget`임을 단언(F01·F02).
  2. `budgeted_query_never_drops_selectable_refs_or_rc_targets`: `ref_id.is_some()` / `comp.is_some()` 도형과 라벨은 65,536 초과 배경 평면 도형과 섞여도 100% 유지되고 클릭/`n`/`N`/RC 오버레이가 무손실임을 검증(F03).
  3. `lazy_overview_builds_only_on_minimap_render_and_preserves_gen`: `minimap=false` / Inspector 포커스 / 좁은 창 / Split 왼쪽 활성 시 `overview.is_none()`, `m` 토글 후 실제 `render()` 시 1회 생성, 생성·재표시·불투명도 변경 시 `overview_gen` 불변, 레이어 가시성 토글·새 레이아웃 시 `None` + `overview_gen` 갱신 검증(R01).
  4. `requery_keeps_capacity_across_zoom_cycles_and_releases_on_layout_swap`: 큰 장면 ↔ 작은 장면 줌 반복 시 예열 후 `items`/`layers` 포인터·용량 불변 및 새 레이아웃 교체 시 해제 검증(F04).

---

## 3. Phase M2 상세 설계 — `Pixmap` 재사용 · 저메모리 Sixel · Kitty 무보존 캐시

### 3.1 `Pixmap` 소유권 단일 경로 (`src/render/raster.rs`, R03)
- `RasterScratch`에 `pixmap: Option<Pixmap>` 추가.
- 내부 공용 함수 `pub(super) fn rasterize_to_pixmap(..., pixmap: Option<Pixmap>, scratch: &mut RasterScratch) -> Pixmap`:
  - `pixmap`이 있고 `(p.width(), p.height()) == (width, height)`이면 `p.fill(color(BACKGROUND))`로 재사용. 불일치하면 기존 `Pixmap`을 먼저 `drop`한 뒤 `Pixmap::new(width, height)` 할당(피크 2배 겹침 방지!).
  - 그리기 완료 후 완성된 `Pixmap` 소유권을 반환한다(`Raster` 중복 구현 0건).
- 호출부별 소유권 흐름:
  - 공개 `rasterize_scene` / `rasterize_scene_with_context`: `rasterize_to_pixmap(..., None, &mut RasterScratch::default())` → `pixmap.take()`를 `RgbaImage::from_raw`로 **무복사 이동**(기존 0축 `max(1)` 유지).
  - `GfxSurface` Sixel: `let pm = rasterize_to_pixmap(..., self.scratch.pixmap.take(), &mut self.scratch);` → `self.scratch.pixmap = Some(pm);` → `pm.data()` `&[u8]`를 Sixel 인코더에 **무복사 대여**(`DynamicImage`·`to_rgba8()` 완전 생략!).
  - `GfxSurface` Kitty: `let pm = rasterize_to_pixmap(..., self.scratch.pixmap.take(), &mut self.scratch);` → `RgbaImage::from_raw(w, h, pm.take())`로 **무복사 이동**해 `Kitty::new`에 전달(`Pixmap` 1개만 생성, 복제 0건!).
- `GfxSurface::clear_graphics()`(`src/render/gfx.rs:399`): `self.scratch.pixmap = None`, `self.sixel_scratch.release()`(히스토그램·밴드 마스크·DCS·emit 버퍼 해제)로 숨긴 Split 오른쪽 표면·표면 전환 시 대형 버퍼를 즉시 OS에 반환(R03).

### 3.2 내부 재사용 스크래치 Sixel 인코더 (`src/render/sixel.rs` 신규, F05 · F06 · F07)
- **외부 의존성 0건 · `unsafe` 0건**.
- **`SixelScratch` 재사용 버퍼 구조**:
  - `exact_table: Vec<u32>` (512 슬롯, `0xFFFF_FFFF` 빈 표지, 하위 24비트에 `0x00RRGGBB` 저장 → 검정 `0x000000` 정상 저장! **F05**)
  - `exact_indices: Vec<u8>` (512 슬롯, 팔레트 인덱스 `0..=255`)
  - `palette: Vec<[u8; 3]>` (최대 256색, 개수 `usize`로 관리해 256번째 색 유실 방지 — **F05**)
  - `hist: Vec<[u64; 4]>` (`32,768 × 32 B = 1.0 MiB`, `>256`색 진입 시 1회 지연 할당 — `(count, r_sum, g_sum, b_sum)` 전 필드 `u64`로 6K+ 초대형 화면에서도 오버플로 0건! **F05**)
  - `lut: Vec<u8>` (`32,768 B = 32 KiB`, RGB555 → 팔레트 인덱스)
  - `band_masks: Vec<u8>` (`256 × width` 바이트 — 폭 1,500에서 `375 KiB`, **F06**: `O(W)` 단일 패스 OR 기록 + 사용 색 행만 `fill(0)` 초기화해 최악 256색 밴드에서도 3억 회 비교를 완전 제거!)
  - `used_colors: Vec<u8>` (최대 256)
  - `dcs_body: String` (ESC 제외 순수 DCS 본문 `P9;1;0q"1;1;{w};{h}...` 보관, 캐시 미스 시 `clear()`로 **기존 용량 재사용** — **F06**)
  - `emit_buf: String` (최종 셀 문자열 조립 버퍼, `clear()`로 **기존 용량 재사용**)
- **2단계 결정적 팔레트 양자화 (F05)**:
  1. **Fast Exact 경로 (`unique_rgb <= 256`)**: 전체 `rgba`를 스캔하며 512슬롯 테이블에 고유 24비트 RGB 수집. 끝까지 `<= 256`색이면 **무손실 정확 RGB 팔레트** 사용.
  2. **RGB555 Median-Cut 경로 (257번째 새 색 발견 시)**:
     - `hist`를 초기화(`fill([0; 4])`)하고 **0번 픽셀부터 전체 `rgba`를 다시 스캔**해 이전 픽셀 빈도까지 100% 반영(**F05**).
     - `count > 0`인 점유 버킷 인덱스만 `occupied: Vec<u16>`에 수집.
     - 상자(box) 분할: 가장 큰 채널 범위(`max - min`, 동률 시 고정 축 순서 `R → G → B`)를 가진 **점유 버킷 2개 이상인** 상자를 골라 해당 축으로 정렬하고, 가중 픽셀 수의 절반 지점에서 분할하되 **양쪽 모두 점유 버킷 `>= 1`이 되도록** `mid.clamp(1, len - 1)` 강제(빈 상자·0 나눗셈 원천 차단!). 분할 가능한 상자가 없거나 상자 수가 256에 도달하면 즉시 종료.
     - 각 상자의 평균 RGB(`(sum + count/2) / count`)를 팔레트에 기록하고, 해당 상자의 모든 점유 버킷에 대해 `lut[bucket] = palette_idx` 기록.
- **6행 밴드 `O(W)` RLE 인코딩 (F06)**:
  - 각 6행 밴드 `by = 0, 6, 12, ...`:
    - `rows = (height - by).min(6)` (`y < height` 실제 행만 포함; 하단 미존재 행은 0비트, `P2=1` 투명 배경 유지).
    - `dy in 0..rows`, `x in 0..width`: 픽셀 색 인덱스 `c` 조회 → `used_mask` 비트 기록 + `band_masks[c * width + x] |= 1 << dy`.
    - `used_colors`를 인덱스 오름차순으로 순회하며:
      - `#c` 출력 후 `row = &band_masks[c * width .. (c+1) * width]`에서 **마지막 비영(non-zero) 열까지만** 스캔해(뒤쪽 빈 열 `?` 생략으로 대역폭 절감, 단 해당 색이 등장하므로 최소 1열 이상 존재) `0x3F + bits` 문자로 길이 `>= 4`는 `!{run}{ch}`, 미만은 문자 반복 출력.
      - 밴드 내 다음 색 전에 `$`, 밴드 종료 후 `-` 출력(기존과 동일한 Sixel 문법), 직후 `row.fill(0)`으로 다음 밴드 준비.
  - Sixel 팔레트 정의: `#i;2;R;G;B`에서 `0..=100` 스케일은 `(u32::from(v) * 100 + 127) / 255` 반올림 사용(`v=0→0`, `v=128→50`, `v=255→100`).
- **정확한 바이트 프레이밍 & V4 상태 기계 100% 보존 (`src/render/gfx.rs`, F07 · R04)**:
  - `Parser::tmux_start_escape_end(self.in_tmux)`로 `(start, esc, end)`를 구하고 다음 정확 포맷으로 `emit_buf`에 조립(기존 `strip_sixel_clear` 문자열 탐색 제거):
    ```text
    {start}[clear_area(esc, W, H)]{esc}{dcs_body}{esc}\{end}\x1b[{area.y as u32 + 1};{area.x as u32 + 2}H
    ```
    - `clear_area(esc, W, H)`: `H == 1`이면 `{esc}[{W}X`, `H > 1`이면 `({esc}[{W}X{esc}[1B) × H` + `{esc}[{H}A`.
    - **`CUP`는 항상 tmux 래퍼 `end` 바깥**에서 1회만 출력(**F07**).
    - 원점 셀: `set_symbol(&emit_buf)` + `CellDiffOption::ForcedWidth(NonZeroU16::MIN)` + `set_sixel_origin_fg`; 나머지 이미지 셀: `CellDiffOption::Skip`.
  - **V4 분기 순서 완전 유지 (R04)**: `overlay_now` 조기 소비 → `frozen_sixel` 최우선 판정(`prev_overlay`·`last_sixel_stripped`·`fg` 유지 후 즉시 반환) → `uncovered || overlay_changed` 단일 `origin_mark` 토글 → `scene_gen == 0` 비저장·비적중·비동결 → `needs_clear` 시에만 `clear_area` 포함.
  - **할당 계약 명시 (F06)**: 예열 후 **인코더/래스터라이저 내부 스크래치(`Pixmap`, `hist`, `lut`, `band_masks`, `dcs_body`, `emit_buf`)의 프레임당 재할당 0회**를 목표로 하며(`ratatui` `Cell::set_symbol`의 `CompactString` 복제와 `visible` 정렬은 별도 측정 항목으로 분리 기록).

### 3.3 Kitty 무보존 플레이스홀더 캐시 & `FrameSink` 버퍼 회수 (`src/render/gfx.rs`, `src/tui/mod.rs`, F08 · F09 · R05)
1. **폭-1 클리핑 기반 무테이블 Kitty 플레이스홀더 캐시 (`src/render/gfx.rs`, F08 · R05)**:
   - `DIACRITICS` 297자 표를 중복 복사하지 않는다!
   - `GfxCache::Kitty { key: GfxFrameKey, id: u32, size: Size, fg: Color, col0_rows: Vec<SmolStr> }` (`~1–2 KiB`, `Protocol::Kitty` 미보관!).
   - **Kitty 캐시 미스 시**:
     1. 기존과 동일하게 `Kitty::new(image, size, kitty_id, self.in_tmux, compress, shm)` 호출 + `Image::new(&protocol).render(area, buf)`로 1회 전송(기존 `stale_ids` 삭제 전치, `obscured`, `interactive` 압축, `shm && !obscured`, `in_tmux` 로직 100% 보존 — **R05**).
     2. `!ctx.obscured && ctx.scene_gen != 0`이면, **이미 `transmitted == true`가 된 동일 `protocol` 인스턴스**를 `Rect::new(0, 0, 1, size.height.min(297))` 임시 1열 버퍼에 `Image::new(&protocol).allow_clipping(true).render(...)`로 그려 첫 열 각 행의 `(fg, symbol)`만 `col0_rows`에 복사한다(전송 문자열 없음, `y = 0..min(height, 297)` 및 `id_extra`가 `ratatui-image`와 100% 자동 일치!).
     3. **`protocol` 즉시 `drop`** → 10–12 MiB `transmit_str` 즉시 해제!
   - **Kitty 캐시 적중 시**:
     - `area.width < size.width || area.height < size.height`이면 기존 `Image::new`와 동일하게 생략(단, 내부 클램프 `min(area, size, 297)` 일치 확인).
     - `y in 0..col0_rows.len().min(usize::from(area.height))`:
       - `x == 0`: `col0_rows[y]` + `fg` + `ForcedWidth(1)`
       - `x in 1..usize::from(size.width.min(area.width)).min(297)`: `"\u{10EEEE}"` + `fg` + `ForcedWidth(1)`
2. **`FrameSink` 대형 일시 버퍼 회수 (`src/tui/mod.rs`, F09)**:
   - `FrameBuffer::flush_batch` 직후, `self.buf.capacity() > 512 * 1024 && self.buf.capacity() > written.saturating_mul(4)`이면 `self.buf.shrink_to(256 * 1024)`를 호출한다.
   - 효과: Kitty 4–10 MiB 비압축 전송 직후 평상시 소형 diff 프레임으로 돌아오면 `FrameSink`가 수 MiB 배치 버퍼를 영구 보유하지 않고 `256 KiB`로 정리한다(기존 V4 `DECSET 2026` 단일 쓰기·유휴 0 write 계약 100% 보존).

### 3.4 M2 규모 예산 & 테스트
- **Core 추정**: ~320줄 (`sixel.rs` ~220 + `raster.rs` ~30 + `gfx.rs` ~65 + `tui/mod.rs` ~5, `3× 중단선`: 960줄)
- **신규 단위·통합 테스트**:
  1. `sixel_quantizer_edge_cases_and_roundtrip_decode`: 1색(검정 포함), 255/256/257색, 한 RGB555 버킷에 257색 몰림, 편중 분포, 1×1(`@`)·1×7(`~`/`@`)·5/6/7행 하단 마스킹·폭 1·길이 3/4/긴 런 RLE를 자체 DCS 디코더로 복원 검증 + 연속 프레임 스크래치 용량 재사용 검증(F05·F06).
  2. `sixel_tmux_and_non_tmux_framing_and_cup_outside_passthrough`: 비영점 `(4, 2)`에서 tmux 안/밖 전체 바이트 구조(`start`, `clear_area`, `esc+P`, `esc+\`, `end`, 외부 `CUP`)와 인접 첫 행 룰러 표식 위치 검증(F07).
  3. `kitty_placeholder_cache_matches_protocol_second_render_across_boundaries`: 동일 `Protocol::Kitty` 2회차 렌더 vs `GfxCache::Kitty` 렌더를 `1×1`, `2×2`, `297/298` 경계, `id_extra` 0/255, 비영점 원점 이동에서 전 셀(`symbol`/`fg`/`diff_option`) 완전 일치 검증(F08·R05).
  4. `frame_sink_shrinks_after_large_burst_and_keeps_idle_zero_write`: 대형 2 MiB 프레임 후 소형 프레임에서 `FrameSink` 용량 축소 + 유휴 0 write 유지 검증(F09).
  5. 기존 V4 Sixel/Kitty 회귀 테스트 전부 무수정 통과 + Windows Terminal 1.25 실화면 육안 확인(마지막 밴드 아래 UI, 첫 행 룰러, 리사이즈 잔상, Optical Die 색감).

---

## 4. Phase M3 상세 설계 — 선언 선행 구조적 Verilog 스트리밍 패스트패스

### 4.1 모듈 배치 & `sv-parser` 폴백 계약 (`src/verilog.rs`, `src/verilog/fast.rs`, R06 · R08)
- 기존 `src/verilog.rs` 파일을 이동하지 않고(`R08` diff 최소화) `mod fast;`를 선언해 `src/verilog/fast.rs`를 추가한다.
- 공개 API(`ParseOptions`, `parse_verilog`, `parse_verilog_with_lib`, `parse_verilog_str`, `collect_files`) 시그니처 불변.
- `parse_verilog_with_lib` / `parse_verilog_str` 실행 흐름(R06):
  - `let mut used_sv_parser = false;`
  - 각 파일 처리 시 `defines.is_empty()`이면 먼저 `fast::try_parse_file(&path, &mut design.modules)` (64 KiB `BufReader<File>`) 시도(`parse_verilog_str`은 `fast::try_parse_str(src, path, &mut design.modules)`, 디스크 읽기 0회).
  - `FastOutcome::Parsed`: 해당 파일 완료(`sv-parser` 미호출!).
  - `FastOutcome::Fallback`: `design.modules.truncate(saved_module_len)`으로 **해당 파일에서 추가된 모듈만** 롤백(이전 파일의 `modules`·`wildcards` 보존!), `used_sv_parser = true` 설정 후 기존 `sv-parser` 경로 실행(실패·IO·UTF-8 오류 진단 100% 동일).
  - 루프 종료 후 `if used_sv_parser { clear_packrat_cache(); }` — 모든 파일이 패스트패스로 끝나면 `sv-parser`를 단 한 번도 호출하지 않는다(R06).
  - *(참고: 앞 파일이 `always` 등으로 `sv-parser`에 폴백하면 `sv-parser`가 기본 `SV_COV_*` 매크로를 `defines`에 넣어 반환하므로 후속 파일은 안전하게 `sv-parser`로 진행한다 — R06.)*

### 4.2 선언 선행 & 정확 동등성 규칙 (`src/verilog/fast.rs`, F10 · F11 · F12 · F13 · R07)
1. **선언 선행 불변식 (`seen_connection`, F10)**:
   - 모듈마다 `seen_connection: bool = false`를 유지한다.
   - `assign`, `wire w = expr;` 선언 할당, 내장 게이트, 모듈/셀 인스턴스가 1건이라도 나오면 `seen_connection = true`.
   - `seen_connection == true` 상태에서 **어떤 선언 키워드(`input`/`output`/`inout`/`wire`/`tri*`/`supply0`/`supply1`/`reg`/`logic`/`parameter`/`localparam`)라도 다시 나오면 즉시 `Fallback`**!
   - 또한 `wire a = b, b = 1'b0;`처럼 선언 할당(`=`) 뒤에 같은 문장에 쉼표로 추가 선언이 이어지면 즉시 `Fallback`(선언 선행 `NetId` 순서와 RHS 연결 100% 일치 보장!).
2. **선언 의미론 정확 일치 (F11)**:
   - `src/verilog.rs`에서 트리 비의존 공용 헬퍼 `add_net`, `add_port`, `order_ports`, `eval`을 분리해 양쪽 파서가 **동일한 병합 규칙**을 공유한다.
   - **`parameter` vs `localparam`**: `parameter`만 `module.params` + `consts`에 추가, `localparam`은 **`consts`에만** 추가(`module.params` 제외!).
   - **`wire` vs `reg`/`logic` 초기화**: `wire w = expr;`만 `AssignEdge` 방출, `reg`/`logic` 뒤에 `=`가 오면 `Fallback`.
   - **ANSI / Non-ANSI 포트 & 범위**:
     - ANSI: 헤더 없는 쉼표 항목만 직전 `(dir, range, kind)` 상속; 새 방향 키워드가 나오면 `range = None, kind = Wire` 초기화 후 파싱.
     - Non-ANSI: 헤더 포트 목록 순서로 `order_ports` 재정렬(`PortId` 갱신, `NetId`는 선언 순서 유지).
     - `signed` 스킵, 1개 packed 범위 `[msb:lsb]`만 허용(`eval`로 숫자/심볼릭 혼합 처리 일치). 다중 packed `[1:0][7:0]` 또는 unpacked 배열 `mem [0:3]` 발견 시 `Fallback`.
3. **표시 문자열과 넷 추출의 완전 분리 (F12)**:
   - 표현식 파싱 시 **원문 바이트 구간(`[start..end]`)**을 보존해 첫·끝 유효 토큰 사이 텍스트에 `src/verilog.rs:252-289`와 동일한 `text`/`ident` 정규화를 적용한다(파라미터 기본값·범위는 `text`, 식·이름은 `ident`; 이스케이프 끝 공백은 `, ) } ] [ .` 앞에서만 제거). 표현식 내부에 주석 `/* */`이나 문자열 리터럴 `"..."`이 있으면 `Fallback`.
   - 넷 ID는 **정규화 전 렉서 식별자 토큰**을 방문 순으로 수집하되:
     - 숫자 리터럴(`32'hFF`, `8'shF_F`, `'0`, `'1`, `1'bx`, `1'bz`, 10진 정수) 통째 소비(넷 제외).
     - `consts` 제외, **식 하나 안에서만** 첫 `NetId` 중복 제거.
     - `implicit` 플래그 정확 일치: `assign` LHS=`true` · RHS=`false`, 포트 연결 식=`true`, `.clk` 무괄호 암묵 연결=`false`, `.a()` 빈 괄호=빈 식·빈 ID, 빈 위치 슬롯 `u(a,,b)` 및 빈 괄호 `u()`는 `sv-parser` 오라클과 대조(모호 시 `Fallback`).
4. **엄격한 문법 완결성 & `SourceSpan` 바이트 정확도 (F13 · R07)**:
   - 파일 끝(EOF)까지 모듈이 완결되고 잔여 토큰이 없을 때만 `Parsed` 반환(빈 모듈 목록이면 `Fallback`).
   - `` `timescale ``은 정확히 `<num><unit> / <num><unit>` 토큰만 소비하고 줄 끝까지 버리지 않는다(형식 불일치 시 `Fallback`; 그 외 모든 백틱은 `Fallback`).
   - `(* ... *)` 속성은 따옴표 문자열 안의 `*)`를 무시하며 닫히지 않으면 `Fallback`.
   - 예약어(`endmodule`, `input`, `wire`, `assign` 등)가 비이스케이프 식별자 자리에 오거나, 수식 문법 오류(`assign y = a + ;`), `macromodule`, `and g();`(단자 `< 2`), `.*`, `#(...)`, `always`/`generate`/`enum`/`genvar`/`interface`/`function`/`task`/중첩 `module`/계층 점 `a.b`/인스턴스 배열 발견 시 즉시 `Fallback`.
   - **`SourceSpan` (R07)**: `LF('\n')` 직후에만 `line += 1`, `col`은 줄 시작 기준 1-based 바이트 오프셋(`Arc<Path>` 파일별 공유). 모듈은 `module` 키워드 시작, 인스턴스는 `inst_name`(이스케이프 시 `\` 포함) 시작, 게이트는 이름 있으면 이름 시작·무명이면 `(` 시작을 기록해 `sv-parser`와 바이트 단위 일치.

### 4.3 M3 규모 예산 & 테스트 (F14 · R06 · R07)
- **Core 추정**: ~420줄 (`src/verilog/fast.rs` ~390 + `src/verilog.rs` 배선·공용 헬퍼 ~30, `3× 중단선`: 1,260줄)
- **신규 단위·통합 테스트**:
  1. **내부 패스트패스 성공 + 오라클 완전 동등성 (`Parsed` 단언 + `sv_parser` 호출 0회 + `fast == sv_parser`, F14)**:
     - `fixtures/synopsys/alu_syn.vg` (Liberty 유/무 양쪽), `2k`·`5k` 평면 넷리스트, ANSI/Non-ANSI 혼용, `localparam`/`parameter`, `supply0`/`supply1`/`tri*`, 이스케이프 식별자(`\u/a[0] `, `{\n/1 , \q[0] }`), 내장 게이트(유명·무명·`buf`/`not`), `wire w = a & b;`, `.clk`/`.a()`/빈 위치 슬롯, `` `timescale 1ns/1ps module t; endmodule ``, `(* attr *)`, `SourceSpan` CRLF/탭/UTF-8 주석/64 KiB 청크 경계(R07).
  2. **내부 폴백 단언 + 오라클 동등성 (`Fallback` 단언 + `design == sv_parser`, F10–F14 · R06)**:
     - `fixtures/verilog/01_counter.v`, `fixtures/verilog/02_alu_hier.v`, 후행 선언 4종(F10), `logic w = a;`, unpacked 배열, `.*`, `#(WIDTH=8)`, `` `include ``/`` `define ``/`` `ifdef ``, 문법 오류 파일(`assign y = a + ;`, `and g();`, `wire endmodule;`), 다중 파일(`.*` 있는 1번 파일 + 정상/깨진 2번 파일 부분 롤백 검증, R06).
  3. 기존 `verilog_fixtures`, `synopsys_netlist`, `synopsys_schematic`, `lab_loader`, `tui_lab`, `l3_lab_e2e` 전수 통과.

---

## 5. 가드·과설계 감사 (Anti-Defensive Build · R08 반영)

### Added Guards
| Guard | 일상적 사용에서 도달하는 조건 | 사용자가 보는 결과 |
|---|---|---|
| `total_shapes > budget` 단축 + 비선택 도형만 간축 + 레이어별 최소 몫 1 (`src/phys/hier.rs`) | 500k 평면 칩 풀칩 줌아웃 vs 줌인·DEF 설계 | 풀칩 메모리 `4 MiB` 상한, 희소 레이어·라벨·DEF 선택/RC 100% 보존 |
| 지연 `overview` 생성 (`layout.overview = None`, 기존 `overview_gen` 재사용, `src/tui/view.rs`) | 미니맵 숨김(`m`), Inspector 포커스, 좁은 창, Flow 단계 대기 | 미니맵이 보일 때만 1회 생성, 불필요한 초기 RAM·시간 절약 |
| Sixel 512슬롯 빈 표지 분리 + 257색 시 전체 재스캔 + `u64` 히스토그램 + 점유 버킷 분할 종료 (`src/render/sixel.rs`) | 검정 단색, 256/257색 경계, 광학 다이 그라디언트, 4K+ 화면 | 색 유실·오버플로·빈 상자 패닉 0건 |
| Sixel `clear_graphics()` 시 `Pixmap`/히스토그램/밴드 마스크 해제 (`src/render/gfx.rs`) | Split 닫기, 표면 전환, 레슨 전환 | 유휴 대형 버퍼 즉시 반환 |
| Kitty 폭-1 클리핑 행 추출 후 `Protocol` 즉시 `drop` + `FrameSink` `> 512 KiB && > 4×` 시 `256 KiB` 축소 (`src/render/gfx.rs`, `src/tui/mod.rs`) | Kitty 1회 전송 직후 정지·캐시 적중 | 10+ MiB 전송 문자열·배치 버퍼 장기 점유 제거 |
| Verilog 패스트패스 `defines.is_empty()` · `seen_connection` 후행 선언 차단 · 미지원 구문/오류 시 파일 단위 `Fallback` (`src/verilog/fast.rs`) | `-D`/매크로, 복잡 RTL, 후행 선언, 구문 오류 파일 | 기존 `sv-parser`와 100% 동일한 `Design`·`NetId`·오류 진단 유지 |

### Left Out, and the Result
- **일반 팬/줌 중 `scene.items.shrink_to` (F04에 따라 제거)**: 줌인↔줌아웃 반복 시 재할당 스래싱을 막고 V1 재사용 계약을 지킨다. 대신 레이아웃/스테이지 교체 시 용량을 회수한다.
- **신규 CLI 플래그 / 환경변수 노브**: 기본값만으로 자동 최적화한다.
- **계층 `AREF`·DEF 선택 컴포넌트 강제 간축 (F01·F03에 따라 제외)**: DEF의 클릭·`n`/`N`·Search·RC 정확성을 훼손하지 않는다.
- **`DIACRITICS` 297자 표 수동 복제 (F08에 따라 제외)**: 폭-1 클리핑 추출로 `ratatui-image`와 100% 자동 동기화를 유지한다.
- **`sv-parser` 크레이트 완전 제거 및 DEF 메타 인터닝**: 복잡 SV 호환성 유지; 순수 구조 넷리스트에서는 수요 페이징으로 `sv-parser` `.text`가 올라오지 않는다.

---

## 6. 재현 가능 실측 및 단계별 완료 게이트 (F15)

각 단계 완료 시 다음 고정 프로토콜로 기준 커밋 `03ea9b1`과 동일 Windows x64 머신에서 비교 측정한다:
1. **고정 입력 생성 조건**:
   - `gds_500k_flat`: `50×50` 타일 × `(met1 100개 + met2 100개)` = `500,000` 평면 사각형(`30.52 MiB`, 라벨 없음) — 별도 생성 프로세스로 파일 출력 후 격리 로드.
   - `gds_104k_flat` / `gds_104k_hier`: `tests/common/gds_gen.rs` 그대로.
   - `def_50k_routed`: `50,000` 컴포넌트 + `50,000` 2세그먼트 라우팅 넷(`8.53 MiB`, LEF 없음 — 라벨 포함 사례 별도 기록, R02).
   - `verilog_5k_flat`: `benches/sililand_bench.rs:211-227` 형식 `5,000`셀 평면 Verilog(`283.8 KiB`).
   - `lab 1`–`lab 6`: 내장 `load_lesson(1..=6)` 그대로.
2. **고정 렌더 조건**:
   - `TestBackend` 창 `160×45` 및 `200×50`, 폰트 `10×20 px`, `in_tmux = false`, `compress = false`(로컬 비압축), 미니맵 표시, 모달 닫힘.
   - 체크포인트 분리 기록: `start` / `after_load` / `after_render1`(첫 전송) / `after_hit2`(2회 캐시 적중 정착) / `after_30_glides`(연속 글라이드, `33 ms` 대기 제외 인코더 단독 ms 및 전체 `draw` ms 분리).
   - Kitty는 `TestBackend`와 실제 `FrameSink` 버퍼 용량을 함께 기록(F09).
   - 각 시나리오마다 프로세스 `WorkingSet64`, `PrivateMemorySize64`, `PeakWorkingSet64`, `PeakPagefileUsage`를 Win32 `GetProcessMemoryInfo`로 수집.
3. **공통 코드 게이트**:
   - `cargo fmt --check`
   - `cargo clippy --locked --all-targets -- -D warnings`
   - `cargo test --locked`
   - `cargo bench --locked --no-run`
   - `git diff -- Cargo.toml Cargo.lock` 비어 있음 확인
   - 로컬 `main` 단계별 커밋 (M1–M3 완료 후 Windows Terminal 1.25 실화면 확인 및 릴리스 결정)
