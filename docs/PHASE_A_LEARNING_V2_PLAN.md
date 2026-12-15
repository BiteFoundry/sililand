# `sililand` Phase A 상세 구현 계획서 (v2.0): Visual Learning Studio 2.0

```text
Goal: 확정 스펙(docs/SPEC_LEARNING_V2.md)과 독립 검수(docs/REVIEW_A_LEARNING_V2.md, 필수 28 + 보완 7 전건 반영)에 따라 A1(물리 수직 단면 뷰) → A2(라이브 게이트 로직 샌드박스) → A3(Command Palette + Lab 7/8 및 반응형 미션)를 순차 구현한다.
Size (Core / 3x 중단선 — 배선·테스트 별도 집계, R07 반영):
  - A1: Core ~650줄 (배선 ~120줄, 3x 중단선 1,950줄)
  - A2: Core ~1,250줄 (배선 ~150줄, 3x 중단선 2,400줄 — 중복 식 파서·VCD 렌더 금지로 억제)
  - A3: Core ~500줄 (배선 ~140줄, 3x 중단선 1,500줄)
Don't:
  - 신규 Cargo 의존성 추가 금지 (Cargo.toml / Cargo.lock 무변경)
  - unsafe 코드 금지 ([lints.rust] unsafe_code = "forbid")
  - 신규 CLI 플래그·환경변수 추가 금지 (확정 결정 §5)
  - 기존 공개 구조체(CellMeta, CellLibrary, Design, Module, Instance, ViewerOptions, LabGuide) 필드 파괴 금지 (F10·F28)
  - 기존 키바인딩 변경 및 중복 VCD/오버레이 렌더 파이프라인 생성 금지
  - 단면 교차의 임의 탈락 상한 금지 (R07)
Done when:
  - 각 단계 완료 시: fmt / clippy(-D warnings) / cargo test --locked 전수 통과 + release 실측 성능·메모리 기준 충족 + Cargo.toml/Cargo.lock 무변경
  - A1–A3 완료 후: Windows Terminal 실기(Sixel/Kitty/Box) 잔상·깜빡임 0건 확인
Objections: 본 문서 §5(Added Guards / Left Out) 및 §7(Codex 검수 반영 추적표)에 근거 파일:줄과 함께 기록
```

- **문서 버전**: **v2.0** (Codex `gpt-6.3-astra` `xhigh` 독립 검수 필수 28건 + 보완 7건 전건 반영 완료)
- **확정 스펙**: [docs/SPEC_LEARNING_V2.md](file:///C:/Users/user/source/sililand/docs/SPEC_LEARNING_V2.md)
- **독립 검수 보고서**: [docs/REVIEW_A_LEARNING_V2.md](file:///C:/Users/user/source/sililand/docs/REVIEW_A_LEARNING_V2.md)
- **기준 커밋**: `main` `d047371` (`v0.4.2`, Rust Edition 2024, `rustc 1.99.1`, `[lints.rust] unsafe_code = "forbid"`)
- **신규 Cargo 의존성**: **0건** (정적 Linux `musl` / AlmaLinux 8 GLIBC 2.28 호환 유지)

---

## 1. 단계별 로드맵 및 고정 교차 계약 (Frozen Cross-Phase Contracts)

각 단계는 독립 커밋·검증·실측 가능한 단위로 **A1 → A2 → A3** 순차 진행한다.

| 순서 | 단계 | 핵심 모듈 (신규 / 수정) | 단축키 | 선행 계약 |
|---:|---|---|---|---|
| **1** | **Phase A1** | `src/phys/cross_section.rs` (신규), `src/tui/cross_section.rs` (신규), `src/phys/mod.rs`, `src/tui/{app,view,input,ruler,modals,inspector}.rs`, `src/render/gfx.rs`(필요 시 최소 범위) | `X` | 하단 단일 도크(`Waveform`↔`CrossSection`), `Focus::CrossSection`, `set_text_overlay` 투영 기반 세대 키, `Help` 46/47행 |
| **2** | **Phase A2** | `src/sim/mod.rs` (신규), `src/sim/liberty_eval.rs` (신규), `src/tui/sandbox.rs` (신규), `src/liberty.rs`, `src/verilog.rs`, `src/yosys.rs`, `src/vcd/mod.rs`, `src/tui/{mod,app,view,input,waveform,inspector,modals}.rs`, `src/main.rs` | `S` | `SimMetadata` 사이드카(F10), `Focus::Sandbox`, 도크 위 `sandbox_bar`(3→1행 축약), `VcdData` 증분·트림·보관/복구, `Help` 47/48행 |
| **3** | **Phase A3** | `src/tui/palette.rs` (신규), `src/lab.rs`, `src/tui/{app,view,input,modals,inspector}.rs`, `src/main.rs`, `README.md` | `:`, `Ctrl+P` | `Modal::CommandPalette`, `LAB_LESSONS: [LabLesson; 8]`(`7: sandbox`, `8: xsec`), `LabGuide::missions()` + 레슨 내 인덱스 비트마스크(`u8`), `Help` 48/49행 |

### 1.1 공개 API 호환 범위 확정 (F10 · F28)
1. **100% 구조체 필드 무변경 유지 (리터럴·외부 호출부 파괴 0건)**:
   - `CellMeta`, `CellLibrary`, `Design`, `Module`, `Instance` (`src/ir.rs`): **필드 추가 없음**. 순차 셀 정보(`SeqMeta`), 행위 RTL 마커, Yosys 셀 파라미터는 별도 사이드카 구조체 `SimMetadata`와 `*_with_seq` / `*_with_sim_meta` 로드 경로로 전달한다(기존 `load_liberty`, `parse_liberty_*`, `parse_verilog_*`, `parse_yosys_json`, `LoadConfig::load` 시그니처 100% 보존).
   - `ViewerOptions` (`src/tui/mod.rs`): **필드 추가 없음**(`pub(crate)` 포함 금지 — `..ViewerOptions::default()` 호환 유지). Lab 7/8 자동 활성화는 `App::from_lab_lesson` 내부에서 레슨 ID로 후처리한다.
   - `LabGuide` (`src/lab.rs`): 기존 5개 공개 필드(`id`, `slug`, `title`, `summary`, `try_keys`) **무변경**. 미션 목록은 `impl LabGuide { pub fn missions(&self) -> &'static [LabMission] }` 메서드로 제공한다.
   - `RenderSurface::set_text_overlay(&mut self, _key: Option<[u64; 4]>)`: 시그니처 **무변경**.
2. **명시적 `v0.5.0` 마이너 버전 스펙 확장 (3건 한정, 기존 통합 테스트에 완전 매칭 없음 확인)**:
   - `Focus::{CrossSection, Sandbox}` 추가 (`L2`의 `Focus::Waveform` 추가와 동일 패턴).
   - `Modal::CommandPalette { query: String, cursor: usize }` 추가 (`L3`의 `Modal::LabPicker` 추가와 동일 패턴).
   - `pub const LAB_LESSONS: [LabLesson; 6]` → `[LabLesson; 8]` 확장 (확정 스펙 §3.2·§5 요구사항; 영향 테스트 전수 목록은 §4.3에 명시).

### 1.2 하단 도크 · `sandbox_bar` 레이아웃 & 포커스 순환 계약 (F06)
1. **기존 `W` 단독 테스트 완전 보존**: `tests/tui_waveform.rs:312-357`의 `main.height = 10 → waveform 6행(내부 2행)` 동작은 `sandbox_bar`가 없는 `Waveform` 단독 상태에서 그대로 유지한다.
2. **조합 레이아웃 우선순위 (`src/tui/view.rs`)**:
   - `Regions`는 `dock: Rect` + `sandbox_bar: Rect`를 보유한다(`waveform` 도크와 `cross_section` 도크는 `enum BottomDock { Waveform, CrossSection }` 단일 슬롯을 공유, 중복 `visible` 플래그 최소화).
   - `X` 단독 또는 `sandbox_bar + dock` 조합에서는 **캔버스 외곽 최소 4행**을 먼저 확보한다.
   - `sandbox_bar` 활성 시: `main.height >= 12`이고 도크 여유가 있으면 3행(테두리 포함), 부족하면 1행 축약(테두리 없음).
   - 남는 높이로 단일 `dock`을 결정한다:
     - `CrossSection`: 큰 창(`main.height >= 28` 등 여유 충분 시) `12..=16`행, 중간 창은 남는 높이(`>= 6`행)에서 축 라벨 포함 스크롤 가능한 밴드 표시, `< 6`행이면 도크 숨김.
     - `Waveform`(+ `sandbox_bar`): 남는 높이 `>= 6`행이면 `6..=12`행, 아니면 도크 숨김.
   - 도크나 스트립이 숨겨져 `area.height == 0`이 되면 히트 영역·`Tab` 순환·현재 포커스를 즉시 함께 해제(`Focus::Canvas` 복귀)한다.
   - `App::waveform_shown()`은 `vcd.visible && active_dock == Some(BottomDock::Waveform)`까지 확인한다. `W`가 없는 상태(VCD 미로드)에서 `W`를 눌러도 열린 `X` 도크를 닫지 않는다.
   - `W`와 `X`가 둘 다 가능한 화면(`lab 6` 등)에서는 활성 도크 제목에 `[X: Cross-Section | W: Waveform]` 힌트를 표시한다.
3. **`Focus` 순환 순서**:
   - 기존 순서 **`Canvas → RightCanvas → Hierarchy → Layers → Inspector → Waveform`** 을 유지하고, 실제 화면에 표시 중인(`area.height > 0`) `CrossSection` / `Sandbox`만 `Waveform` 자리에 동적 편입한다(예: `Inspector → Sandbox → Waveform/CrossSection`). 비활성·숨김 패널은 순환에서 제외한다.

### 1.3 `Modal::Help` 행 수·배치 계약 (F26)
- 현재 일반/Lab 실제 행: **45 / 46행** (`last_y - first_y = 44 / 45`).
- 단계별 추가(매 단계 +1행):
  - **A1**: `("X", "Layout: cross-section stack view")` → **46 / 47행** (`diff 45 / 46`)
  - **A2**: `("S", "Schematic: live logic sandbox")` → **47 / 48행** (`diff 46 / 47`)
  - **A3**: `(":, Ctrl+P", "Command palette")` → **48 / 49행** (`diff 47 / 48`)
- **배치 위치**: 세 항목 모두 **`g` ("Cycle render surface") 바로 앞**에 삽입한다.
  - 이를 통해 기존 모든 상대 순서 단언(`minimap → B/F → P`, `P → t → {} → x → w → V → ()`, `D → T → e`, `z/Z → Lab M → Scroll`, 마지막 행 `"Search its cells and nets"`, 24행 터미널 마지막 페이지의 `B/F`·`P`·`Search` 가시성)을 100% 보존한다.
  - A3에서 Lab 전체 행이 49행 + 테두리 2행 = **51행**이 되므로, `tests/tui_lab.rs`의 1화면 전체 행 검증 높이를 `51`행 이상으로 갱신하고, `50`행·`24`행에서 `End` 스크롤을 별도 검증한다.

---

## 2. Phase A1 상세 설계 — 물리 레이아웃 수직 단면 뷰 (`Cross-Section`)

### 2.1 데이터 모델 · 스택 분류 · 기하 교차 엔진 (`src/phys/cross_section.rs`, `src/phys/mod.rs`)

#### 1. 수직 스택 역할 분류 (`StackRole`, `StackLayer`, F04)
```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackRole {
    Well,   // 기판 매립층
    Feol,   // 확산·폴리
    Mask,   // 비접속 공정 마스크 (sky130 npc 등 — Cut 접속 후보 제외)
    Cut,    // Contact / Via
    Metal,  // 배선층
}

#[derive(Debug, Clone)]
pub struct StackLayer {
    pub id: LayerId,
    pub name: SmolStr,
    pub short: SmolStr, // 좌측 5자 축약 라벨 (예: "M1", "V1", "TM1", "PO", "DF")
    pub z_order: i32,
    pub color: Rgba,
    pub role: StackRole,
    /// Cut 층의 상·하 접속 대상 레이어 ID (가시성 필터 이전 전체 스택에서 결정!)
    pub connects_below: Option<LayerId>,
    pub connects_above: Option<LayerId>,
}
```
- **이름 정규화 및 분류 규칙** (대소문자 무시, 콜론/슬래시 앞 기본명 기준, `id.is_physical()`만 대상):
  - **제외(비물질 가이드)**: `prboundary`, `rows`, `*blockage` (예: `placementBlockage`, `routingBlockage`), 라벨 전용 비물질 층.
  - **`Well`**: `nwell`, `pwell`, `nsdm`, `psdm`, `nsd`, `psd`.
  - **`Feol`**: `diff`, `active`, `activ`, `tap`, `poly`, `gatpoly`.
  - **`Mask`** (비접속 예외): `npc` (`sky130` `z=35`). Cut의 상/하 접속 후보에서 명시적으로 제외한다.
  - **`Cut`**: `licon*`, `mcon*`, `cont*`, `via*`, `topvia*`, `v1`..`v9`, `*m*_pr*`.
  - **`Metal`**: `li1`, `li`, `met*`, `metal*`, `m1`..`m9`, `topmetal*`, 및 위 예외 외 물리 층.
- **Cut 상대층 결정 규칙 (F04 핵심)**:
  1. **가시성 필터 적용 전** 전체 물리 레이어를 `(z_order, LayerId)` 오름차순으로 정렬한다.
  2. 각 `Cut` 층에 대해 자신보다 아래에서 가장 가까운 `Metal | Feol` 층을 `connects_below`로, 자신보다 위에서 가장 가까운 `Metal | Feol` 층을 `connects_above`로 기록한다(`Well`·`Mask`·다른 `Cut`은 건너뜀).
     - 검증 결과:
       - `sky130`: `licon(40)` → `poly(30, Feol)` ↔ `li1(50, Metal)` (`npc(35)` 제외!), `mcon(60)` → `li1(50)` ↔ `met1(70)`, `via..via4` → `met1..met5`.
       - `sg13g2`: `Cont` → `GatPoly` ↔ `Metal1`, `Via1..4` (`Via4=105`) → `Metal1..5`, `TopVia1` → `Metal5` ↔ `TopMetal1`, `TopVia2` → `TopMetal1` ↔ `TopMetal2`.
       - `generic`: `contact` → `poly` ↔ `metal1`, `via1..4` → `metal1..5`.
       - `mini_pdk.tf`/`.map`: `via..via3` → `met1..met4` (존재하지 않는 `licon`/`mcon`은 생성하지 않음).
  3. **그 다음** `l.visible == true` 필터를 적용해 표시 스택을 구성한다.
  4. 렌더링 시 `Cut` 구간 `[t0, t1]`은 `connects_below`와 `connects_above`가 **모두 현재 표시 스택에 존재하고 같은 열(또는 겹치는 `t` 범위)에 실제 도형이 있을 때**만 아래층 상단↔위층 하단을 잇는 수직 기둥으로 연결한다. 상대층이 숨겨졌거나 누락되었거나 해당 `t`에 금속이 없으면 **다른 층으로 건너뛰어 거짓 연결하지 않고 Cut 밴드 자체만** 그린다!

#### 2. 좌표 기준 · 계층 순회 · 정확한 1D 교차 (F01 · F02 · F03 · R01)
```rust
#[derive(Debug, Clone, PartialEq)]
pub struct CrossSpan {
    pub layer: LayerId,
    pub t0: f64, // [0.0, 1.0]
    pub t1: f64, // [0.0, 1.0], t0 <= t1
    pub ref_id: Option<PhysRef>,
    pub design_ref: Option<DesignRef>,
}
```
- **단일 좌표 기준 (F01)**:
  - UI·카메라·`bounds_of`·`CrossSectionState.{a, b}`는 **월드 좌표**(`+Y` down).
  - `PhysicalLayout::slice_cross_section(&self, a_world, b_world, max_depth, xprobe, drc)` 입구에서 `(a_world, b_world)` 두 점만 `world_to_chip`으로 변환해 `(a_chip, b_chip)`(`+Y` up, μm)을 얻는다.
  - **`DrcViolation.bbox_um`는 이미 칩 좌표(`+Y` up, μm)** 이므로 절대 `world_to_chip`을 재적용하지 않고 `(a_chip, b_chip)`과 직접 Liang-Barsky 교차한다!
  - 퇴화 선분(`length_um < 1e-9`)은 `spans_by_layer = vec![Vec::new(); stack.len()]`(층 수 일치 보장) + 빈 `drc_spans`를 반환한다.
- **BVH 확장 & 계층 변환 순회 (F01 · F02 · R01)**:
  - 상수 `VIA_HALF_UM: f64 = 0.15` (최상위 **칩 단위** μm).
  - 선분 AABB를 상하좌우 `VIA_HALF_UM`만큼 확장한 `query_chip`을 만들고 이를 `ref_tree` · `AREF` · `shape_tree`까지 보수적으로 전달한다(점 `PhysGeom::Via`가 BVH에서 탈락하지 않음!).
  - **역변환 로컬 교차**: 각 셀 방문 시 현재 누적 `xform: Affine2d`의 `inv = xform.invert()` (`src/phys/hier.rs:646,722`의 기존 `pub(crate)` `invert`·`array_range` 재사용)로 두 끝점 `(a_local, b_local) = (inv.apply(a_chip), inv.apply(b_chip))`을 구한다. 선분 파라미터 `t ∈ [0, 1]`은 아핀 변환에서 불변이므로 `Rect`와 `Polygon` 모두 로컬 좌표에서 그대로 교차하면 45° 회전·반사·배율에서도 거짓 교차 없이 정확한 `[t0, t1]`을 얻는다!
  - **`AREF` 격자 처리**: `array_range`에 부모 로컬 질의 bbox와 0번 배치 bbox를 넘겨 후보 `(ix, iy)` 범위를 얻고, 부모 축의 격자 이동 `offset = ix * col_step + iy * row_step`을 더한 뒤 `child_xform.then(parent_xform)`으로 합성한다(부호 있는 스텝, 공선 격자, 중첩 회전/반사/배율, 소수 참조 선형 순회 전부 처리).
  - **`depth` 규칙**: `depth = 0`에서 최상위 셀의 실제 도형을 먼저 처리하고, `max_depth == Some(d)`에 도달하면 자식 `SREF`/`AREF` 재귀만 생략한다. 화면 LOD나 요약 상자(`cell.bbox`)는 단면에 절대 넣지 않는다.
  - **미인덱스 폴백 (R01)**: `PhysicalLayout` 공개 unindexed 로더 결과처럼 `ref_tree`/`shape_tree`가 비어 있으나 `shapes`/`refs`가 존재하는 경우, 매번 인덱스를 새로 짓지 않고 선형 순회로 안전하게 폴백하며 doc comment에 `build_index()` 전제를 명시한다.
- **도형별 1D 교차 (F02 · F03)**:
  - `PhysGeom::Rect(b)`: `(a_local, b_local)`에 대해 Liang-Barsky 교차 `[t0, t1] ⊆ [0, 1]` (경계 포함).
  - `PhysGeom::Polygon(pts)`:
    - 무한 직선 `P(t) = a_local + t * d`와 다각형 각 변의 교차를 계산한다.
    - 직선 기준 부호(`cross(d, v - a_local)`)가 바뀌는 변은 **반개구간 규칙**(`[s0, s1)` 형태)으로 꼭짓점을 정확히 1번만 카운트하고, 직선 위 **공선 변**과 **접촉 꼭짓점**을 분리 처리한다.
    - 무한 직선 전체에서 parity로 내부 구간 `[t_in, t_out]`들을 구성하고 공선 경계 구간과 합집합한 뒤 `[0.0, 1.0]`으로 클리핑한다(양 끝점이 모두 내부인 경우, U자 오목 다각형 2구간, 마름모 꼭짓점 관통, 사각형 한 변 접선, 역방향 선분 `[1-t1, 1-t0]` 모두 정확 처리; `O(V + k log k)`).
  - `PhysGeom::Via(p)`:
    - 점 `p_chip = xform.apply(p)`에서 유한 선분 `AB`까지 최단거리 `dist <= VIA_HALF_UM` (또는 로컬 반경 `VIA_HALF_UM / mag`)인지 판정한다.
    - 조건 충족 시 투영 `t_proj`에 대해 `[t_proj - VIA_HALF_UM / length_um, t_proj + VIA_HALF_UM / length_um]`을 **`[0.0, 1.0]`과 교집합**해 방출한다(`.min(0.5)` 클램프 제거 — 짧은 선분에서도 잘리지 않음! 최소 1열 보장은 렌더링 시점에만 적용).
    - DEF 정의 Via의 실제 `Rect` 도형들은 일반 `Rect` 경로로 교차한다.
  - `PhysGeom::Label`: 무시.
- **소유자 보존 & 구간 병합 (F03 · F08)**:
  - 각 도형의 물리 참조는 `shape.ref_id.or(current_component_ref)`로 보존하고, `xprobe`로 `design_ref`를 함께 해석한다.
  - 병합 시 층별로 `(ref_id, design_ref)` 소유자별 구간을 **먼저** `t0` 정렬·합집합(`next.t0 <= cur.t1 + 1e-9`)한 뒤, 최종적으로 층 전체를 `t0` 오름차순 정렬한다(중간에 다른 넷 `B[.2,.3]`가 끼어든 `A[.1,.5]` + `A[.4,.6]`도 정확히 `A[.1,.6]`으로 병합!).

### 2.2 TUI 상태 · Sixel 오버레이 · 인터랙션 · Inspector (F05 · F06 · F07 · F08 · F09 · R02)

1. **소유 패널 & 3상태 편집 머신 (`src/tui/cross_section.rs`, F05 · F07)**:
   ```rust
   #[derive(Debug, Clone, Copy, PartialEq, Eq)]
   pub enum CutPick {
       Idle,
       PickA,
       PickB(Point),
   }

   #[derive(Debug, Clone)]
   pub struct CrossSectionState {
       pub a: Point,             // 월드 좌표
       pub b: Point,             // 월드 좌표
       pub pick: CutPick,        // 3상태 명시
       pub cursor_t: f64,        // [0.0, 1.0], 초기 0.5
       pub scroll_row: usize,    // 소형 창 세로 밴드 스크롤
       pub area: Rect,
       pub plot_area: Rect,
       /// 기하 캐시 키: (a_bits, b_bits, max_depth, overview_gen, visible_layer_hash) — overlay_gen 제외! (R02)
       cached: Option<(CrossCacheKey, CrossSection)>,
   }
   ```
   - **`right: bool` 복사본 제거 (F07)**: 단면선의 소유 패널은 매번 `self.layout_shown()`과 현재 `pane_view`(Split이면 우측 Layout, 단일 Layout이면 좌측)에서 산출한다.
   - **전환/리로드 일관성 (F07)**:
     - `P&R` 우측 패널이나 첫 `Flow` 대기 화면에서는 `X`를 허용하지 않는다.
     - 같은 칩의 `Split ↔ Layout` 패널 이동은 선 `(a, b)`를 유지하고 이전 표면의 `set_text_overlay(None)`을 해제한다.
     - `Layout`을 떠나거나(`Schematic` 단독 등) `Flow`에서 칩이 교체되면 `cross_section`·편집·캐시·이전 ID를 폐기하고 포커스를 정리한다.
     - `--watch` reload로 `xprobe`만 바뀐 경우 캐시 무효화 및 `design_ref` 재매핑.
     - `M`으로 같은 레슨 재선택 시 유지, 다른 레슨 교체는 새 `App` 경로로 초기화.
2. **기하 캐시 분리 (R02)**:
   - 캐시 키는 `(a_bits, b_bits, max_depth, overview_gen, visible_mask_hash)`로 구성한다(`overlay_gen` 제외!).
   - 따라서 로직 콘(`B`/`F`), RC 히트맵(`w`), 불투명도(`o`/`O`), 커서 이동(`h`/`l`) 시 BVH를 재순회하지 않고, DRC 마커·RC 수치·커서 하이라이트는 렌더링 시점에만 얹는다.
3. **자동 초기 단면선 정책 (`App::toggle_cross_section`, F05 · F24)**:
   - 이미 활성 시: 닫기(`BottomDock` 해제, `pick = Idle`, 포커스 `Canvas` 복귀).
   - 새로 열 때 (프리셋 좌표가 주어진 Lab 8은 §4.2의 칩 좌표 직접 적용):
     1. 같은 레이아웃 패널에 **완성된** 룰러 `(Some(a), Some(b))`가 있으면 채택하고 `self.ruler = None` 정리(미완성 룰러는 무시).
     2. 아니면 `self.selected`의 물리 bbox(`phys.bounds_of(sel, xprobe)`)가 있으면 중심 `y`, `[min_x - 0.2*w, max_x + 0.2*w]`(최소 폭 `2.0 µm`) 배치.
     3. 아니면 실제 `fit` 완료된 현재 레이아웃 캔버스 뷰포트 중앙 `y`, 가로 `20%..80%` 수평선 배치.
4. **마우스/키보드 우선순위 & `Esc`/`X` (F05)**:
   - **마우스 소비 순서 (단 1곳만 소비)**: `Modal` → `Dock / SandboxBar Down` → `CrossSection 편집 중(PickA/PickB) 소유 레이아웃 패널의 이동 없는 클릭 Up` → `Ruler` → `일반 선택`.
   - `PickA`/`PickB` 중 소유 레이아웃 패널 `MouseDown`에서는 포커스를 캔버스로 빼앗지 않고 유지하며, 드래그·다른 패널 `Up`·취소 시 점을 확정하지 않는다.
   - `d`(룰러)와 `p`(단면 편집)는 서로의 대기 상태를 상호 해제한다.
   - 두 점이 동일(`dist < 1e-9`)하면 기존 유효 단면선 `(a, b)`를 보존하고 상태바에 안내 후 재입력을 받는다.
   - `Focus::CrossSection`에서 **`Esc`와 `X` 모두** 단면선·편집 상태·하단 도크를 함께 닫고 `Focus::Canvas`로 복귀한다(`PickA`/`PickB` 도중 `Esc`는 먼저 편집만 취소하고 기존 유효 선으로 복귀).
   - 키 조작(`Focus::CrossSection`): `h`/`l`(`←`/`→`) 커서 ±1열(`H`/`L` ±5열), `j`/`k`(`↓`/`↑`) 법선 방향 평행 이동(`J`/`K` 5배; `length_um < 1e-9` 가드), `r` 중심 기준 90° 회전, `p` 2점 찍기(`pick = PickA`), `PgUp`/`PgDn`(또는 소형 창 세로 스크롤), `Enter` 커서 위치 최상위 식별 가능 도형에 **`self.select_ref(target)`** 호출(F08 — 콘·파형 동기화 유지, 미식별 도형을 다른 넷으로 대체하지 않음!).
5. **HalfBlock 렌더링 & 소형 창 대응 (F06 · F08)**:
   - 좌측 6열에 층 약어(`short`), 우측 `plot_area`에 HalfBlock(`▀`/`▄`/`█`) 2배 세로 해상도.
   - 열 매핑: `col = ((t * (w - 1) as f64).round() as usize).min(w - 1)` (`t = 1.0`이 마지막 열에 안전 매핑, `w <= 1` 안전 처리). `Cut` 기둥만 렌더링 시 `c0..=c1.max(c0)` 최소 1열 보장.
   - 소형 창에서 전체 층이 가용 행을 넘으면 축 라벨 포함 스크롤 가능한 밴드(`scroll_row` + 상/하 `▲`/`▼` 표시)를 사용해 한 행에 두 라벨이 겹치지 않게 한다.
   - **하단 눈금자**: `0.0 µm` · `{L/2:.2} µm` · `{L:.2} µm` + `V` 활성 시 교차 `drc_spans` 위치에 빨간 `!DRC` 마커.
   - **상단 도크 헤더**: `Cross-Section (L={L:.2}µm) | {pos:.2}µm: {요약}` + `w` 활성 시 커서 아래 넷의 SPEF `R(Ω) / C(fF) / Elmore(ps)` 표시 + `W` 가용 시 `[X|W]` 힌트.
   - **Inspector 연동 (F08)**: 단면이 활성일 때 Inspector에 커서 `t`와 겹치는 **모든** 교차 구간의 `(층, 넷/컴포넌트명, 단면 폭 (t1-t0)*L µm)` 목록을 표시한다. `InspectorKey`(또는 단면 라이브 섹션)에 `xsec 활성 · (a,b) · max_depth · cursor_t`를 반영해 선택을 유지한 채 `h`/`l`만 눌러도 즉시 갱신된다!
6. **Sixel / Kitty 오버레이 세대 키 & 0-cell 정지 diff (F09)**:
   - 9개 값을 4워드로 손실 해싱하지 않는다! pane별로 `render_camera`로 **실제 화면 좌표에 투영된** `(ruler_screen, cutline_screen, cursor_screen)` 상태를 정확 비교하는 `PaneOverlayTracker`를 둔다.
   - 룰러 단독 활성 시 기존 `[ax, ay, bx, by]` 키와 `AlwaysUpdate` 계약(및 원점 diff 0)을 100% 보존한다.
   - 단면선(또는 룰러+단면선 복합) 활성 시: 투영 화면 상태가 이전 프레임과 **달라졌을 때만** 단조 증가하는 구별 가능한 `[u64; 4]` 세대 키를 `set_text_overlay(Some(key))`로 전달하고, 비활성화 시 `set_text_overlay(None)`을 보낸다(프레임당 표면마다 렌더 직전 1회 호출).
   - 송신 원점 셀은 비워 두고 단면선·커서는 캔버스 내부로만 클리핑해 그린다.
   - 동일 면적 모달 표시 중에는 그래픽 배경과 함께 텍스트 오버레이 위치도 동결하고, 모달 닫힘·크기 변경 시 최신 상태로 복원한다.
   - **`X` 단독 정지 프레임은 전체 diff 0**이 되도록 그래픽 배경 재송신 때만 마크를 강제한다(이동·제거·모달 닫힘 프레임에는 `ECH` 포함 원점 1회, 다음 프레임에는 0회; Kitty 이전 위치 placeholder 복원 유지).

### 2.3 A1 검증 & 실측 게이트
- **단위·통합 테스트**:
  1. `cross_section_geometry_and_hierarchy`: `Rect`, 45° 회전/반사/배율, U자 오목 `Polygon`(2구간), 마름모 꼭짓점, 변 접선, 역방향 `[1-t1, 1-t0]`, `AREF`(부호 있는 스텝·공선 격자·중첩 변환), 칩 단위 `0.15 µm` 점 `Via`(BVH 경계 밖 & 짧은 선분 `< 0.1 µm`), 끼어든 동일 소유자 병합(`A[.1,.5], B[.2,.3], A[.4,.6] → A[.1,.6]`), `DrcViolation.bbox_um` 직접 교차, `depth=0` 및 `max_depth` 요약 상자 제외, 미인덱스 폴백, 퇴화 선분.
  2. `cross_section_stack_classification`: `sky130`(`npc` 제외, `licon` FEOL↔`li1`, `mcon` `li1`↔`met1`), `sg13g2`(`nSD`/`pSD` Well, `Via4=105`, `TopVia1/2`), `generic`, `mini_pdk.tf`/`.map`, M2 숨김 시 V1/V2 거짓 연결 방지.
  3. `cross_section_tui_interaction_and_inspector`: 3상태 `CutPick`(드래그/다른 패널/동일점 무시, `d`↔`p` 상호 해제, `Esc`/`X` 닫기), `d` 룰러 채택, `h/l`·`j/k`·`r`·`Enter`(`select_ref` 동기화), Inspector 전 층 폭 + SPEF RC 갱신, `W`↔`X` 도크 전환 및 80×24 소형 창 스크롤, `Split ↔ Layout ↔ Schematic` 및 `P&R`/`Flow` 소유 패널 정리, 콘 변경 시 BVH 캐시 히트(R02).
  4. `cross_section_sixel_and_kitty_zero_idle_diff`: `X` 단독 정지 0-cell diff, 커서/카메라 이동·제거·모달 닫힘 시 `ECH` 1회 후 0회, 룰러 병행 기존 계약 유지, Kitty placeholder 복원.
- **Release 실측 성능 (R07)**: 104k 평면/배열 및 500k DEF/GDS에서 좁은 수평선·긴 대각선·조밀 교차를 분리 측정해 대표 질의 `< 1 ms` / 전체 슬라이스 `≤ 2 ms` / 스크래치 메모리 `< 1 MiB`(출력 `CrossSpan` 벡터 제외) 확인.

---

## 3. Phase A2 상세 설계 — 인터랙티브 게이트 로직 샌드박스 (`Live Step Simulator`)

### 3.1 `SimMetadata` 사이드카 · Liberty 확장 · 4상태 평가 (F10 · F12 · F13)

1. **`SeqMeta` & `SimMetadata` (`src/ir.rs` 또는 `src/liberty.rs` + `src/sim/mod.rs`, F10 · F13)**:
   ```rust
   #[derive(Debug, Clone, PartialEq, Eq)]
   pub struct ClearPresetAction {
       pub var1: Option<SmolStr>, // Liberty clear_preset_var1: "L" | "H" | "N" | "T" | "X"
       pub var2: Option<SmolStr>, // Liberty clear_preset_var2
   }

   #[derive(Debug, Clone, PartialEq, Eq)]
   pub struct SeqMeta {
       pub kind: SeqKind,
       pub state_var: SmolStr,            // 예: "IQ"
       pub state_inv_var: Option<SmolStr>,// 예: Some("IQN")
       pub clocked_on: Option<SmolStr>,   // ff: "CK", "!CK" 등
       pub next_state: Option<SmolStr>,   // ff: "D" 등 임의 불리언 식
       pub enable: Option<SmolStr>,       // latch: "G", "!G" 등
       pub data_in: Option<SmolStr>,      // latch: "D" 등
       pub clear: Option<SmolStr>,        // 비동기 0 리셋 식 (예: "!RN")
       pub preset: Option<SmolStr>,       // 비동기 1 셋 식 (예: "!SN")
       pub clear_preset: ClearPresetAction,
   }

   #[derive(Debug, Clone, Default, PartialEq, Eq)]
   pub struct SimMetadata {
       pub seq_cells: HashMap<SmolStr, SeqMeta>,
       pub behavioral_modules: HashSet<SmolStr>,
       pub yosys_cell_params: HashMap<(SmolStr, SmolStr), HashMap<SmolStr, SmolStr>>,
   }
   ```
   - **`src/liberty.rs` 수정 (F10 · F13)**:
     - `Stmt::Group(String, Vec<String>)`로 그룹 인자(`ff (IQ, IQN)` / `latch (IQ, IQN)` / `ff_bank` / `latch_bank`)를 렉서 단계부터 보존한다(기존 `ff_bank`/`latch_bank` 분류 및 `pin.is_clock` 100% 보존).
     - `load_liberty_with_seq`, `parse_liberty_str_with_seq`, `parse_liberty_reader_with_seq`를 추가하고 기존 공개 함수 3개는 이를 호출해 `CellLibrary`만 반환한다(후속 `.lib` 파일이 같은 이름의 순차 셀을 조합 셀로 덮어쓰면 `seq_cells`에서도 제거!).
   - **`src/verilog.rs` & `src/yosys.rs` 수정 (F11 · F15)**:
     - 기존 공개 함수 시그니처 무변경.
     - `parse_verilog_with_sim_meta`: `sv-parser` AST에서 `AlwaysConstruct`/`InitialConstruct`가 포함된 모듈명을 `behavioral_modules`에 기록한다(`fast.rs`는 `always`/`initial` 존재 시 이미 전체 파서로 폴백).
     - `parse_yosys_json_with_sim_meta` / `load_yosys_json_with_sim_meta`: 내부 `JsonCell`에 `#[serde(default)] parameters: BTreeMap<String, Value>`를 추가해 `CLK_POLARITY`, `ARST_POLARITY`, `ARST_VALUE`, `EN_POLARITY`, `A_SIGNED`, `B_SIGNED`, `SRST_POLARITY`, `SRST_VALUE` 및 필요한 포트 `offset`/`upto` 정보를 `yosys_cell_params`에 보존한다.
     - `LoadConfig::load_with_sim_meta(&self)` (`pub(crate)`): CLI, Compare, `--watch` reload가 `SimMetadata`를 설계와 함께 전달한다.
2. **4상태 Liberty 불리언 식 평가기 (`src/sim/liberty_eval.rs`, F12)**:
   - **우선순위 일치 (F12 핵심)**: `src/liberty.rs:567-664`의 기존 `truth_table`과 **정확히 동일한 우선순위**를 공유한다:
     `후위 '` > `전위 !` > **`^` (XOR)** > `&` · `*` · 인접 공백 암묵 AND (`A B`, `A(B+C)`) > `|` · `+` (OR).
   - 상수 `0`/`1`, 괄호, 미지 식별자(`X`), **임의 입력 개수**(기존 `u64` 6-변수 열 제한을 4상태 AST에 옮기지 않음)를 지원하며 셀·출력 핀별로 1회 컴파일한다.
   - `Bit4` (`Zero`, `One`, `X`, `Z`) 4상태 연산:
     - `not(0)=1, not(1)=0, not(X|Z)=X`
     - `and`: 어느 한쪽이 `0`이면 `0` (지배값!), 둘 다 `1`이면 `1`, 그 외 `X`
     - `or`: 어느 한쪽이 `1`이면 `1` (지배값!), 둘 다 `0`이면 `0`, 그 외 `X`
     - `xor`: 둘 다 `0|1`이면 `a ^ b`, 그 외 `X`
     - 단일 식별자 직접 전달(`BUF`: `Y = A`, `Q = IQ`)과 논리 연산의 `Z` 처리를 구분한다(논리 연산에 들어간 `Z`는 `X`, 단일 버퍼 전달은 4상태 정책 일관 유지).

### 3.2 계층 평탄화 · 연결식 해석 · 프리미티브 · 4상태 수렴/순차 엔진 (`src/sim/mod.rs`)

1. **도달 가능 전 모듈 컴파일 & 행위 RTL 거부 (F11)**:
   - 진입 시 대상 `top`에서 도달 가능한 **모든** `UserModule`의 `assign`·인스턴스·연결식을 먼저 컴파일한다.
   - 다음 중 하나면 `Err(NotSimulatable(reason))`을 반환하고 **원본 정적 VCD와 화면을 그대로 유지**한 채 상태바에 1줄 안내한다:
     1. 도달 가능한 모듈이 `sim_meta.behavioral_modules`에 포함됨(예: `02_alu_hier.v`의 `regfile` `always` 블록).
     2. `assign` 우변에 지원하지 않는 행위 연산/메모리 인덱싱(`==`, `+`, `-`, `*`, `regs[rs1]` 등 — `02_alu_hier.v`의 `alu_core`/`regfile`)이 포함됨.
     3. 출력 포트가 있는데 도달 가능 구조(인스턴스·`assign`)가 전무함.
     4. 모듈 인스턴스화 순환 참조(`A → B → A`)가 현재 재귀 스택에 존재함(같은 하위 모듈을 두 번 인스턴스화하는 정상 회로는 인스턴스별 독립 상태로 허용!).
   - 순수 조합 `assign` 모듈과 미모델 `BlackBox` 셀은 허용한다.
2. **연결식 · 비트 순서 · LHS/RHS 공통 해석 (F14)**:
   - 포트 연결은 이름(`.PORT(expr)`) 또는 위치(`port_index`)로 매핑한다.
   - 식별자 해석 시 **`PortConn.net_ids` 후보와 모듈 내 전체 넷명 일치를 최우선**으로 검사한 뒤 비트 슬라이스를 파싱한다(`\u_rf/regs[0][0] ` 같은 이스케이프 단일 넷명이 2중 슬라이스로 오인되지 않음!).
   - 복합 연결식(`{a, b}`, `{3{a[7]}}`, 상수 `1'b0`/`31'b0`/`4'b10xz`, 빈 연결 `.CO()`)의 이름 경계와 폭을 정확히 계산한다.
   - 버스 범위 `[msb:lsb]`(내림차순 `[7:0]`·오름차순 `[0:7]` 모두 지원): 선언 인덱스 `idx`의 범위 검사 후 내부 비트 오프셋은 `offset = idx.abs_diff(lsb)`(우측 피연산자·범위 오른쪽 끝이 LSB `bit 0`). 미해결 폭은 1비트로 강제하지 않고 컴파일 오류로 거부한다.
   - **LHS 부분 쓰기**: `assign result_out[31:1] = 31'b0`은 `[31:1]` 비트에만 드라이버를 등록해 `result_out[0]`의 별도 `BUF` 드라이버와 절대 충돌하지 않는다!
   - Verilog `assign` 연산자(`~`, `&`, `|`, `^`, `?:`)는 표준 Verilog 우선순위를 적용하고, `sel == X`인 `sel ? a : b`는 비트별로 `a[i] == b[i]`(둘 다 `0` 또는 둘 다 `1`)이면 해당 값을 보존한다.
   - Sandbox 입력 UI와 VCD 비트 인덱싱 모두 실제 선언 `[msb:lsb]` 순서를 동일하게 사용한다.
3. **셀·프리미티브 명시적 디스패치 (F15)**:
   - `GateKind` 하나로 묶지 않고 **원래 셀/모듈 타입명 + 핀명·방향·폭 + `yosys_cell_params`** 를 함께 본다:
     1. **Liberty 셀 (`CellMeta` + `SeqMeta`)**:
        - 조합: 각 출력 핀의 `pin.function`을 `liberty_eval`로 평가(`HA`/`FA`의 `S`와 `CO` 각각 정확 평가, 입력 없는 `TIEH`/`TIEL`은 `1`/`0`).
        - 순차 (`SeqMeta`, F13): `state`와 `state_inv`를 독립 보관할 수 있게 하여 `clear`/`preset` 단독(0/1)·동시 활성(`clear_preset_var1`/`var2` 규칙, 미정의 시 `X`)을 정확히 적용하고, **모든 출력 핀은 핀 이름이 아니라 실제 `pin.function`**(`IQ`, `IQN`, `!IQ` 등)을 평가한다!
     2. **Verilog 내장 게이트**: `and`, `nand`, `or`, `nor`, `xor`, `xnor` (1출력 N입력), `buf`, `not` (N출력 1입력).
     3. **Yosys 1비트 프리미티브**: `$_AND_`, `$_NAND_`, `$_OR_`, `$_NOR_`, `$_XOR_`, `$_XNOR_`, `$_NOT_`, `$_BUF_`, `$_MUX_`, `$_DFF_P_`, `$_DFF_N_`, `$_DFF_PP0_`, `$_DFF_PN0_`, `$_DLATCH_P_`, `$_DLATCH_N_` (`C/D/Q/R`, `E/D/Q`, `CLK/D/Q` 핀 정확 구분).
     4. **Yosys JSON 벡터 셀 (`fixtures/yosys/01_alu_gates.json` 포함)**: `$and`, `$or`, `$xor`, `$not`, `$add`, `$sub`, `$mux`, `$eq`, `$dff`, `$adff`, `$dlatch` (`CLK_POLARITY`, `ARST_POLARITY`, `ARST_VALUE`, `EN_POLARITY`, `A_SIGNED`, `B_SIGNED` 반영, 폭 확장·패딩 정규화).
     5. **연속 할당 (`Assign`)**: 정확한 비트 타깃 드라이버.
     6. **`BlackBox`**: 알려진 `Output` 핀과 방향을 모르는 `InOut`/미구동 연결 중 외부/공급/타 드라이버가 없는 비트에만 `X`를 구동해 알려진 입력·공급 넷을 오염시키지 않으며, `blackbox_count > 0`이면 상태바에 `"{N} blackbox cell(s) driven X"` 1줄 안내한다.
4. **비트별 다중 드라이버 해소 & SCC 기반 64-델타 수렴 (F16)**:
   - 모든 넷의 각 비트에 기여하는 드라이버(`Supply0`/`Supply1`, `PrimaryInput`, `InOut` 외부/내부 구동, 열린 출력 제외, PG 핀 구분, 셀 출력, `Assign`, `BlackBox`)를 매 평가에서 수집해 4상태 해소한다:
     - `Z`는 양보, 동일 `0`/`0`→`0`, 동일 `1`/`1`→`1`, 상반(`0`/`1`) 또는 `X`→`X`, 무구동→`Z`.
   - **DAG vs 순환 분리**: 비순환 조합 구간(DAG)은 토폴로지 순서로 완료까지 평가하고, 조합 피드백(SCC)에만 `MAX_DELTA_CYCLES = 64` 고정점 제한을 적용한다. 64회 후에도 계속 변하는 피드백 비트만 `Bit4::X`로 마킹(`oscillating = true`)한 뒤 **하류 조합 논리를 1회 재평가**해 `0 & q == 0` 같은 지배값 결과를 정확히 유지한다!
5. **단일 순차 평가 경로 — 수동 `clk` 토글과 자동 `.` 펄스 통일 (F17)**:
   - 초기 조합·비동기·래치 안정화 후 각 FF의 실제 `clocked_on` 식 평가 결과를 `prev_clk`로 저장한다.
   - **모든 입력 변경(수동 `clk` 토글 포함)과 `.`의 각 반주기**가 동일한 `step_event()` 경로를 탄다:
     1. 비동기 `clear`/`preset`과 투명 `Latch`를 포함해 조합 안정화(`eval_comb_and_async_latches`).
     2. 모든 FF의 현재 `clocked_on` 식 값을 평가해 `prev_clk` 대비 실제 유효 에지(`0 → 1`) 발생 여부를 판정하고, **동일한 직전 상태**에서 `next_state`를 임시 벡터에 일괄 샘플링한다.
     3. 비동기 `clear`/`preset` 우선 규칙을 적용해 모든 FF 상태를 동시 커밋하고 `prev_clk`를 갱신한다.
     4. 커밋된 새 FF 상태로 다시 `eval_comb_and_async_latches`를 재수렴한다(FF 출력이 다른 셀의 `clear`나 투명 래치를 구동하는 연쇄도 정확히 반영!).
   - **클럭 감지 (FF vs Latch 분리)**: 자동 펄스(`.`) 대상 클럭 포트는 `SeqKind::FlipFlop`의 `clocked_on`에 연결된 포트(또는 해당 셀 없을 때 포트명 `clk`/`clock`/`ck`)로 한정한다 — **`SeqKind::Latch`의 `enable`(`G`)은 절대 자동 펄스하지 않는다!**
   - `.` 누를 때 현재 `clk`가 이미 `1`이면 완전한 에지를 만들도록 `1 → 0(+5) → 1(+5)` 또는 `0 → 1(+5) → 0(+5)`로 상승 에지를 보장한다.
6. **초기값 & Lab 7 학습 시드 정책 (F18)**:
   - 일반 `S` 진입과 `r` 리셋: 모든 입력 `0`(단, active-low 리셋 포트는 `1`), 모든 FF `0` (`R`은 모든 FF `X`).
   - `SimSession`은 `initial_ff_seed: Vec<(SmolStr, Bit4)>`를 갖는다(일반 회로는 빈 벡터).
   - **Lab 7 (`sandbox`)** 은 `alu_syn.vg`에서 `(0,0)`이 64개 제어 조합 모두 `0`만 내는 특성 때문에 `u_rf` 레지스터 0 FF를 `1`로 시드(`(Q0, Q1) = (1, 0)`)하고 상태/카드에 명시하며, Lab 7에서 `r`은 해당 시드 `(1, 0)`으로 재시작, `R`은 모든 FF를 `X`로 초기화한다.

### 3.3 `VcdData` 증분 브리지 · 트림 · 소유권 · TUI 조작 (F19 · F20 · F21 · F22 · R03 · R04)

1. **시간·트림·커서 불변식 (F19)**:
   - 세션의 단조 증가 시각 `sim_time: u64`를 표시 커서 `vcd.cursor_idx`와 완전히 분리한다(`,`로 되감은 상태에서 입력을 바꿔도 시간이 역행하지 않음!).
   - `t = 0`에 모든 고유 시리즈의 초기 전체 스냅샷을 기록한다. 일반 입력 변경 `+10`, 클럭 반주기 `+5` · `+5`, 무클럭 스텝 `+10`. 타임스탬프는 항상 추가하고, 각 `series.changes`만 직전 값과 다를 때 추가한다.
   - **정확한 `MAX_SANDBOX_STEPS = 2_048` 트림 (`t = 0` 포함 타임스탬프 수)**:
     - 새 타임스탬프 추가로 길이가 `2_048`을 초과하면, 앞 `1_024`개 타임스탬프를 제거하기 **직전**에 모든 고유 `series`의 첫 보존 시각 `t_keep = timestamps[1_024]`에서의 값을 평가해 `t_keep`에 정확히 1회 앵커를 남긴다(이미 `t_keep`에 기록이 있으면 중복 삽입하지 않음 — `t=0`에 한 번 기록된 `VDD` 같은 상수가 절대 `X`로 사라지지 않음!).
   - 스텝 추가 직후 `cursor_idx = timestamps.len() - 1`로 이동하고, 전체 보기 중이면 `view_start..=view_end`를 전체 범위로 확장(fit), 확대 중이면 새 범위 안에 폭을 유지하며 최신 시각이 보이도록 시프트해 항상 `start <= view_start <= cursor_time <= view_end <= end`를 보장한다.
2. **성능 최적화 (R03)**:
   - `.`의 2개 반주기(`+5`, `+5`)는 두 시점을 모두 `VcdData`에 기록하되, 캔버스 시각 갱신은 마지막에 **`apply_vcd_step` 1회**만 호출한다(전체 `reapply_schematic_overlays`는 진입·종료·계층 이동 시에만 호출).
3. **Compare · Split · 계층 소유권 (F20)**:
   - **Compare 모드 (`Lab 2` 등)**: 소유자를 `compare.design / compare.top`으로 고정하고 `gate_link`만 채우며 RTL 쪽 기존 VCD 오버레이는 제거한다. 캔버스 포커스가 좌/우로 바뀌어도 `active_is_gate = true`를 유지한다. Compare/Gate 단독에서 RTL 단독으로 뷰가 전환되면 샌드박스를 깔끔히 종료·복구한다.
   - **Layout Split (`Lab 6`) 및 일반 스키매틱**: `rtl_link`에 바인딩한다.
   - 시뮬레이션 상태는 **인스턴스 계층 경로별**로 보관하고, `Enter`/`u`로 하위 모듈에 드릴다운·상위 복귀 시 시뮬레이션을 초기화하지 않고 현재 경로의 포트·넷만 재링크(`rebuild_index` + `clamp_signals`)한다.
4. **원본 정적 VCD 보관·복구 · Inspector · Reload (F21)**:
   - `SimCircuit::build`가 **성공한 후에만** 기존 `App::vcd`를 `stashed_vcd`로 move한다(커서, 줌, 재생, 오버레이, 측면, 행 선택 전부 보존).
   - `S` 종료 시: `stashed_vcd`가 없으면 라이브 오버레이와 `vcd`를 깨끗이 제거; 있으면 복원하되 경로·설계가 바뀐 경우만 재링크하고 현재 하단 도크(`X`와 충돌하지 않도록 1개로 조정)·영역·포커스를 재계산한다.
   - 진입·스텝·리셋(`r`/`R`)·복원 시 `inspector_cache`를 즉시 무효화해 `t=0` 동일 시각에서도 Inspector가 갱신되게 한다.
   - Inspector의 `pin_value`는 단일 이름·인덱스뿐 아니라 `.RN(1'b1)`, 부분 범위, 연결식(`{a, b}`)도 컴파일된 매핑 + 커서 시각 값으로 정확히 평가한다.
   - `e` SVG 내보내기 시 활성 스키매틱 측의 현재 라이브 값 배지가 포함됨을 검증한다.
   - `--watch` reload: 성공한 reload는 기존 샌드박스를 종료(또는 재빌드)해 구 ID 잔류를 막고, 실패한 reload는 활성 샌드박스를 보존한다.
5. **입력 우선순위 & 좁은 드라이버 스트립 (F22 · R04)**:
   - **엄격한 키 우선순위**:
     1. `Release` 무시 & `Ctrl+C` 종료.
     2. 모달 / Sandbox 인라인 값 편집(`Enter` 진입): 숫자·`0x`/`0b`·`a-f`/`A-F`·`x`/`X`·`_`·`Backspace`·`Enter`·`Esc`를 독점 소비(전역 `1..9` 레이어·`x` 클럭으로 절대 누수 금지! 잘못된 입력은 이전 값과 시각 보존).
     3. `Focus::Sandbox`: `j`/`k` 포트 선택, `h`/`l` 비트 이동, `Space`/`0`/`1`/`x` 변경, `Enter` 값 편집, `.`/`s` 클럭 펄스, `r`/`R` 리셋. **`Tab`/`BackTab`은 항상 패널 순환 전용**.
     4. 소유 스키매틱 `Canvas`/`RightCanvas`: 현재 소유 설계·경로의 **실제 Primary Input**이 선택된 경우에만 `Space`/`0`/`1`을 소비(드라이버와 동일 비트 변경 함수 호출; 반대쪽 매칭 항목이나 하위 출력은 직접 구동하지 않음). `Schematic + P&R Split`에서는 P&R `Space`에 우선권을 두고(또는 P&R 진입 시 샌드박스 복구 종료) 충돌을 없앤다.
     5. 기존 전역 키(`1..9`, `x`, P&R `Space`/`.`/`r`, Waveform `Space`/`r`, Layers `Space`, `S`와 `s` 분리).
   - **좁은 80열 스트립 (R04)**: 30열 폭에서도 선택된 포트명·실제 선언 비트 인덱스·현재 값을 최우선 표시하고 좌우 스크롤이 선택 포트를 따라간다. 65비트 이상 넓은 벡터(`Vec<Bit4>` 2/10/16진 파싱)와 입력이 0개인 TIE 전용 회로에서도 `.`과 `S` 종료가 정상 동작한다.

### 3.4 A2 검증 & 실측 게이트
- **단위·통합 테스트**:
  1. `liberty_4state_eval_and_seq_meta`: `mini_stdcell.lib` 전 18셀 진리표(`A & B ^ C` 우선순위, 지배값 `0 & X/Z = 0`, `1 | X/Z = 1`, `MUX2`/`MUX4`, `HA`/`FA` 양 출력, `TIEH`/`TIEL`), 별도 인메모리 셀로 `QN`/`!IQ` 출력·양극성 `clear`/`preset`·동시 활성 `clear_preset_var1/2` 검증.
  2. `sim_alu_syn_vg_and_yosys_fixtures`: `alu_syn.vg`에서 `(Q0,Q1)=(1,0)` 시드 주입 후 ADD/AND/OR/XOR·`0x20042001 → (1,1)`·`0x00000001 → (0,0)`·쓰기 금지·에지 전후 검증; `fixtures/yosys/01_alu_gates.json` 벡터 셀(`a=1,b=2 → sel=1: y=3, sel=0: y=11, is_zero=0`; `a=b=0,sel=1 → y=0, is_zero=1`)과 Yosys 1비트 프리미티브(`$_BUF_`, `$_DFF_*`, `$_DLATCH_*`) 분리 검증.
  3. `sim_edge_cases_drivers_feedback_rtl_and_hier`: 다중 드라이버 충돌 해소, `BlackBox` 비오염 + 카운트 안내, `q = en ? ~q : 0` 발진 64-델타 후 `X` 및 하류 `0 & q == 0`, 수동 `clk` 0→1 / 수동 high 후 `.` 펄스 / 래치 `G` 비펄스, 두 동일 하위 모듈 독립 상태, `[0:7]` 오름차순 버스, 부분 LHS 슬라이스, `02_alu_hier.v` (`Lab 1`) 행위 RTL 거부 및 정적 VCD 보존, `A→B→A` 순환 거부.
  4. `sandbox_vcd_trim_compare_restore_and_input`: `2,047/2,048/2,049` 트림 경계 + `VDD` 상수 보존, 되감기 후 스텝, 재생 중 스텝, Compare(`Lab 2`) Gate 전용 링크, `S → X → 리사이즈 → S` 원본 VCD 복구, Inspector `t=0` 무효화 및 복합 핀 표시, 65비트 값 편집 및 `0x10` 비누수, 0-입력 TIE 회로.
- **Release 실측 성능 (R07)**: `alu_syn.vg` (27셀) 및 `5k` synthetic 평면 넷리스트 1클럭 주기 `≤ 2 ms` + 트림 경계 시간 확인.

---

## 4. Phase A3 상세 설계 — Command Palette & `lab` 7/8 레슨 · 반응형 미션

### 4.1 Command Palette (`src/tui/palette.rs`, `src/tui/{modals,input,view,app}.rs`, F23 · R05)

1. **모달 & 입력 분리 (F23)**:
   - `Modal::CommandPalette { query: String, cursor: usize }`.
   - `src/tui/input.rs` 키 진입 순서:
     1. `KeyEventKind::Release` 무시, `Ctrl+C` 종료.
     2. **Ctrl 필터 조정**: `Ctrl+P` (소/대문자, `ALT` 없음)는 모달과 값 편집이 모두 닫혀 있을 때 `CommandPalette`를 연다(이미 팔레트가 열려 있으면 재진입하지 않고 목록 위로 이동!).
     3. 모달 분기 내부 `Modal::CommandPalette`:
        - `Esc`: 닫기.
        - `Enter`: 선택된 실행 가능 항목이 있으면 모달을 먼저 닫고 실행(결과가 비어 있으면 아무것도 하지 않거나 닫지 않음/커서 `0` 유지; 가용하지 않으면 모달 닫고 상태바에 1줄 이유 표시).
        - `Up` / `Ctrl+P`: 위 이동, `Down` / `Ctrl+N`: 아래 이동.
        - `Backspace`: 쿼리 1문자 삭제 + `cursor = 0`.
        - **모든 일반 출력 문자(`j`, `k`, `q`, `:`, 공백 등 포함)** 를 쿼리에 입력!
     4. 전역 `:` 진입: 모달·값 편집이 닫혀 있을 때 `Char(':')`(Shift 유무 무관) **및** Windows `crossterm`의 `SHIFT + Char(';')`를 모두 Command Palette 열기로 처리하고, 무수식 `;`(VCD 전진), `P`(PG 핀), 기타 `Ctrl`/`Alt` 단축키는 100% 보존한다.
2. **명령 레지스트리 & 실행 공유 (R05)**:
   - `src/tui/palette.rs`는 ~36–40개 핵심 명령의 정적 메타데이터(`CommandId`, `category`, `title`, `shortcut`, `keywords`)와 동적 `available(&App) -> bool` · `state_badge(&App) -> Option<Cow<'static, str>>` (`[ON]`, `[OFF]`, `[Auto]`, `[Sixel]`, `[Lab 5/8]`, `[n/a]`) · 퍼지 스코어링을 제공한다.
   - 실제 명령 실행 `App::execute_command(&mut self, id: CommandId)`는 **`src/tui/input.rs`** 에 두어 private `cycle_view`·`cycle_selection` 등을 포커스 의존 없이 직접 호출한다(키 재주입 금지!).
   - 퍼지 매칭: 대소문자 무시 토큰 매칭(접두사 > 단어 시작 > 연속 부분문자열 > 부분수열, 실행 가능 명령 우선, 단축키 대소문자 동점 처리 — `"sixel"`, `"xsec"`, `"sim"`, `"die"`, `"cone"`, `"drc"` 등 즉시 매칭). 빈 결과 시 `cursor = 0` 고정, `76×22` 및 소형 창 스크롤 지원.

### 4.2 `lab` 7/8 레슨 & 반응형 미션 (`src/lab.rs`, `src/tui/{app,inspector,modals,input}.rs`, F24 · F27 · F28 · R06)

1. **`LabMission` & 공개 API 무변경 확장 (F27 · F28)**:
   - `LabGuide` 기존 5개 공개 필드(`id`, `slug`, `title`, `summary`, `try_keys`)를 그대로 유지하고, `impl LabGuide { pub fn missions(&self) -> &'static [LabMission] }`를 제공한다.
   - `App`에 `pub(super) lab_missions_done: u8`을 추가하고, 비트 인덱스는 `MissionGoal` 열거값이 아니라 **현재 레슨 내 미션 배열 인덱스 `0..missions.len()`** 을 사용한다!
   - **전 8개 레슨의 관찰 가능한 성공 조건 (3–4개/레슨, 실패·무동작·자동 활성 제외, 키·마우스·팔레트 공통 액션 완료 지점에서만 체크)**:
     - **Lab 1 (`rtl-sim`)**: (0) Waveform 열기(`W`), (1) VCD 시각 실제 변경(`,`/`;`/클릭), (2) Logic Cone 실제 생성(`B`/`F`), (3) 하위 모듈 드릴다운(`Enter`).
     - **Lab 2 (`compare`)**: (0) 항목 선택 이동(`n`/`N`), (1) PG 핀 토글(`P`), (2) Gate 쪽 Logic Cone 생성(`B`/`F`), (3) 뷰 모드 전환(`v`).
     - **Lab 3 (`sta`)**: (0) STA 경로 변경(`{`/`}`), (1) STA 오버레이 토글(`t`), (2) SDC 클럭 토글(`x`), (3) PG 핀 토글(`P`).
     - **Lab 4 (`rc-def`)**: (0) RC 히트맵 토글(`w`), (1) 반대편 캔버스 중심 이동(`c`), (2) Optical Die 토글(`D`), (3) 뷰 모드 전환(`v`).
     - **Lab 5 (`tapeout-drc`)**: (0) DRC 위반 점프(`(`/`)`), (1) DRC 오버레이 토글(`V`), (2) Optical Die 토글(`D`), (3) 셀 깊이 변경(`<`/`>`).
     - **Lab 6 (`full-stack`)**: (0) VCD 시각 실제 변경(`,`/`;`), (1) STA 경로 변경(`{`/`}`), (2) DRC 위반 점프(`(`/`)`), (3) PG 핀 토글(`P`).
     - **Lab 7 (`sandbox`)**: (0) 입력 비트/값 실제 변경(`Space`/`0`/`1`/`Enter`), (1) 클럭 스텝(`.`), (2) Logic Cone 생성(`B`/`F`), (3) PG 핀 토글(`P`).
     - **Lab 8 (`xsec`)**: (0) 단면 커서 이동(`h`/`l`/클릭), (1) 단면선 평행 슬라이드(`j`/`k`), (2) 단면선 90° 회전(`r`), (3) RC 히트맵 토글(`w`).
   - 같은 레슨을 `M`으로 재선택하면 `lab_missions_done` 유지, 다른 레슨으로 성공 전환 시에만 `0` 초기화.
   - **80×24 Inspector 공간 확보 (F27)**:
     - `InspectorKey`에 `self.lab_missions_done`을 포함한다.
     - 카드 본문은 26열 폭 안에 들어가는 짧은 체크박스 라벨(`[ ]`/`[✓]` + 짧은 힌트, 중복 힌트 출력 금지)과 헤더 `Lab 7/8 [2/4]`를 사용한다.
     - Lab 카드가 표시될 때 80×24에서 요약·전체 미션·`M` 힌트가 스크롤 없이 첫 화면에 모두 보이도록 미니맵 높이를 양보(축소/생략)한다. 기존 푸터 앞부분은 유지한다.
2. **신규 내장 레슨 2종 (`LAB_LESSONS: [LabLesson; 8]`, F24)**:
   - **Lesson 7 (`sandbox`) — `Live Gate-Level Sandbox`**:
     - `alu_gate()`(`alu_syn.vg` + `mini_stdcell.lib`, `prefers_color_surface: false`) + `lab::sim_metadata_for_lesson(7)` (`SeqMeta` 포함).
     - `App::from_lab_lesson`에서 `apply_options` 후 Live Logic Sandbox를 `(Q0, Q1) = (1, 0)` 학습 시드로 1회 활성화하고, `vcd.visible = true`를 **직접 설정**(토글 호출 금지!)한다.
   - **Lesson 8 (`xsec`) — `3D Metal Stack Cross-Section`**:
     - `alu_icc2.def` + `alu_sky130.lef` + `mini_pdk.tf` + `alu.spef` + `alu_drc.rve`를 **`rtl: None` (단독 Layout, `prefers_color_surface: true`)** 로 로드한다(DEF·LEF·TF 로더만 공유, `alu_def_split` 그대로 쓰지 않음!).
     - `App::from_lab_lesson`에서 캔버스 크기(`0×0`)에 의존하지 않는 **검증된 칩 좌표 프리셋 단면선**으로 `CrossSection`을 1회 활성화한다:
       - **`a_chip = (56.0, 14.125) µm` → `b_chip = (32.0, 40.375) µm`** (월드 좌표 저장 시 `y`만 부호 반전)
       - 초기 커서 **`cursor_t = 5.0 / 6.0`**
       - 첫 프레임 검증 보장 교차: `t = 1/6`에서 `(52, 18.5)` `alu_op` M1↔`VIA12_CUSTOM`↔M2, `y = 29..29.1` (`x ≈ 42.40..42.31`)에서 `M2.W.1` DRC bbox, `t = 5/6`에서 `(36, 36)` `alu_result[0]` M2↔`via2`↔M3 + SPEF RC!
   - `LabPicker`: `'1'..='8'` 숫자 단축키, 높이 `LAB_LESSONS.len() as u16 + 7` (`15`행; 120×40에서 `(29,2)` 원점 비침범, 80×24에서 목록 8+간격 1+설명 3=12행으로 안쪽 13행에 맞춤), 긴 설명 72열 이내, 하단 힌트 `1-8`.
3. **진입 안내 문서 동기화 (R06)**:
   - `src/main.rs` (`lab --help` 안내), `src/lab.rs` doc/list 출력, `README.md`의 6레슨 언급을 8레슨 및 `sandbox`·`xsec` slug·실행 예제로 동시 갱신한다(신규 CLI 옵션 없음).

### 4.3 A3 회귀 테스트 갱신 전수 목록 & 신규 테스트 (F25 · F26 · R05)
- **기존 테스트 정합 갱신 (`6 → 8` 및 `Help 48/49`)**:
  - `tests/lab_loader.rs:238-289`: 잘못된 번호 `7 → 9`, `7`/`8` 및 `sandbox`/`xsec` 성공, `1-8`·`1..=8` 검증(`52`행의 `6`은 옵션 수이므로 유지).
  - `tests/tui_lab.rs:70-129,248-289,327,365-397,531-545,564-595`: 생성기 payload 분기(7/8 실제 로드), 피커 하단 wrap 인덱스 `3 → 5`, 비누수 키 `7 → 9`, `7`/`8` 열기 단언, 배지 분모 `6 → 8`, Auto 서피스 `1/2/3/7` Box vs `4/5/6/8` HalfBlock(명시적 Braille 유지), Help 전체 행 높이 `>= 51` + 50행/24행 `End` 스크롤.
  - `tests/l3_lab_e2e.rs:81-83,113-115,146-153,186-189,218-221,255-257,392-413`: 1~6 상단·카드 분모 12곳 `6 → 8` + Lab 7/8 E2E 추가.
  - `tests/phase4_integration.rs:1112`: 기존 `(29,2)` 원점 단언 유지, `13 → 15`행 주석만 갱신.
  - `tests/tui_labels.rs:128-160`: Help 행 수 정합 갱신 및 `D → T → e`·첫/끝 페이지 분리 유지.
- **신규 테스트**:
  1. `command_palette_input_fuzzy_dispatch_and_scroll`: `:` / `Shift+;` / `Ctrl+P` 열기, `j/k/q/:` 문자 입력, `Ctrl+P`/`Ctrl+N`/`↑`/`↓` 이동, `"sixel"`/`"xsec"`/`"sim"`/동점 단축키/동적 배지 `[Lab 5/8]`, 실행 후 닫힘, 문맥 불가 사유 안내, 빈 결과 `cursor=0`, `76×22` 및 소형 창 스크롤, 평상시 `;`/`P` 비파괴.
  2. `lab_7_and_8_initial_state_and_direct_vs_picker`: `sililand lab 7`·`M→7`(Sandbox+Waveform 활성, `(Q0,Q1)=(1,0)` 시드), `sililand lab 8`·`M→8`(단독 Layout + 프리셋 단면선 `t=1/6`/`5/6` Via + `M2.W.1` DRC + `alu_result[0]` RC 첫 프레임 검증).
  3. `lab_missions_reactive_real_actions_and_80x24_fit`: 8개 레슨 전수에서 실패/무동작/자동 활성 미체크, 실제 동작(키·마우스·팔레트) 시 레슨 내 인덱스 비트 체크, 같은 레슨 유지 / 다른 레슨 리셋, 80×24 Inspector 첫 화면 전체 미션·`M` 힌트 가시성 검증.
- **Release 실측 성능 (R07)**: 40개 명령 Command Palette 필터링 `< 0.1 ms` 확인.

---

## 5. 가드·과설계 감사 (Anti-Defensive Build)

### Added Guards
| Guard | 일상적 사용에서 도달하는 조건 | 사용자가 보는 결과 |
|---|---|---|
| 퇴화 단면선(`length_um < 1e-9`) 빈 결과 + 동일점 재클릭 시 기존 선 보존 (`phys/cross_section.rs`, `tui/cross_section.rs`) | 사용자가 같은 점을 두 번 클릭하거나 `j/k` 입력 | 0 나눗셈/NaN 패닉 없이 기존 유효 단면선 보존 및 재입력 안내 |
| `Cut` 상대층 사전 결정 + 최소 1열 렌더 + 소형 창 스크롤 밴드 (`phys/cross_section.rs`, `tui/cross_section.rs`) | M2 숨김, 넓은 칩 위 0.3 µm 비아, 80×24 소형 창 | 누락층 거짓 연결 없음, 얇은 비아 소실 없음, 라벨 겹침 없음 |
| 단일 하단 도크(`Waveform`↔`CrossSection`) + 캔버스 4행 우선 보장 (`tui/view.rs`) | `lab 6`·`lab 7`에서 `W`/`X`/`S` 병행 또는 창 축소 | 캔버스가 눌리지 않고 숨은 도크는 클릭·Tab에서 제외 |
| 투영 화면 상태 완전 비교 기반 `set_text_overlay` 세대 키 (`tui/view.rs`, `tui/ruler.rs`) | 카메라/커서 이동, 모달 열기·닫기 | 화면 좌표가 바뀔 때만 1회 ECH 갱신, `X` 단독 정지 0-cell diff |
| 전 모듈 컴파일 기반 행위 RTL 거부 + 순환 인스턴스 스택 가드 + `BlackBox` 비오염 `X` (`sim/mod.rs`) | `lab 1` RTL에서 `S` 누름, 미모델 셀 포함 넷리스트 | 거짓 시뮬레이션 없이 1줄 안내 후 원본 VCD 유지, BlackBox 개수 표시 |
| SCC 한정 `MAX_DELTA_CYCLES = 64` 후 `X` 마킹 + 하류 재평가 (`sim/mod.rs`) | 링 오실레이터 등 조합 피드백 루프 | TUI 무한 루프 없이 발진 비트만 `X` 마킹, `0 & q == 0` 보존 |
| `MAX_SANDBOX_STEPS = 2_048` 앵커 보존 트림 + 원본 VCD 보관/복구 (`sim/mod.rs`, `tui/sandbox.rs`) | 장시간 클럭 스텝, `lab 6`에서 `S` 진입 후 종료 | 앞 `1_024`개 제거 시 `VDD` 등 상수 유지, 종료 시 원본 VCD 무손실 복구 |
| Command Palette 단일 레지스트리 + 문맥 불가 사유 안내 (`tui/palette.rs`, `tui/input.rs`) | 스키매틱 단독에서 레이아웃 명령 검색/실행 | 별도 실패 표 없이 상태 배지(`[n/a]`)와 1줄 사유 표시 |

### Left Out, and the Result
- **신규 CLI 플래그 (`--sandbox`, `--cross-section`)**: 확정 결정 §5에 따라 제외. TUI에서 `X`·`S`·`sililand lab 7/8`로 진입한다.
- **실제 공정 두께(nm) 물리 단면 DB**: 비공개 파운드리 두께를 추측하지 않고 교육용 균등 비례 스택(`z_order` + 역할 기반)으로 일관되게 표시한다.
- **행위 수준 Verilog(`always`) RTL 인터프리터 및 동적 SDF 지연 시뮬레이터**: 게이트 레벨/Liberty/Yosys 4상태 시뮬레이션에 집중한다.
- **미션 달성 기록의 디스크 영속화(`~/.sililand/progress.json`)**: 파일·잠금·마이그레이션 없이 세션 메모리 `u8` 비트마스크만으로 동작한다.
- **단면 교차 결과의 임의 탈락 상한**: 모든 실제 교차 구간을 정확히 반환하고, 메모리 목표는 임시 스크래치 버퍼(`< 1 MiB`)에 적용한다.

---

## 6. 단계별 완료 게이트 (R07 반영)

각 단계(**A1 → A2 → A3**)마다:
1. `cargo fmt --check`
2. `cargo clippy --locked --all-targets -- -D warnings`
3. `cargo test --locked` (신규 단위·통합 회귀 테스트 포함 전수 통과)
4. **Release 실측 성능/메모리 검증**: 각 단계의 핵심 경로(A1 104k/500k 슬라이스, A2 27셀/5k셀 1클럭 & 트림 경계, A3 40명령 필터)를 `--release`에서 실제 실행해 수치 기록 (`cargo bench --locked --no-run` 병행)
5. `git diff -- Cargo.toml Cargo.lock` 비어 있음 확인 및 Core / 배선 / 테스트 줄 수 분리 집계
6. 로컬 `main` 단계별 커밋 (`push`는 전체 검증 후 사용자 승인 시 실행)

**최종 실기 확인 (A1–A3 완료 후)**:
- Windows Terminal에서 실제 `Sixel` / `Kitty` / `Box` 서피스로 `sililand lab 7`, `sililand lab 8`, `sililand lab 6`(`X`↔`W`·`S`·`:`)을 구동해 잔상·깜빡임 0건 확인 후 `v0.5.0` 릴리스 여부를 결정한다.

---

## 7. Codex 독립 검수 반영 추적표 (`docs/REVIEW_A_LEARNING_V2.md`)

| ID | 분류 | v2.0 반영 위치 | 핵심 해결 요약 |
|---|---|---|---|
| **F01** | A1 필수 | §2.1 #2 | `DrcViolation.bbox_um` 이중 변환 제거, 로컬 역변환 양끝점, `AREF` 격자 합성, `depth=0` 실제 도형 |
| **F02** | A1 필수 | §2.1 #2 | 칩 단위 `0.15 µm` BVH 사전 확장, 유한 선분 거리, `[0,1]` 교집합(`.min(0.5)` 제거), 렌더 시 1열 보장 |
| **F03** | A1 필수 | §2.1 #2 | 반개구간 parity + 공선/접촉 분리 + `[0,1]` 클리핑, 소유자별 선합집합 후 층별 정렬 |
| **F04** | A1 필수 | §2.1 #1, 스펙 §1.3 | `TopVia1/2`·`Via4=105`·`nSD/pSD` 반영, `npc` 비접속 예외, 가시성 전 상대층 결정(거짓 연결 금지) |
| **F05** | A1 필수 | §2.2 #1·#4 | 3상태 `CutPick`, 마우스 1회 소비 우선순위, `d`↔`p` 상호 해제, 동일점 보존, `Esc`/`X` 닫기 |
| **F06** | A1 필수 | §1.2, §2.2 #5 | `W` 단독 `10→6` 유지, 캔버스 4행 우선, `3→1` 스트립 축약, 소형 창 스크롤 밴드, 기존 `Focus` 순서 유지 |
| **F07** | A1 필수 | §2.2 #1 | `right` 복사본 제거(동적 소유 패널), 패널 이동·이탈·Flow·reload 정리, P&R/Flow 대기 `X` 금지 |
| **F08** | A1 필수 | §2.1 #2, §2.2 #4·#5 | `shape.ref_id.or(comp)` 보존, Inspector 전 층 폭 표시·캐시 갱신, `Enter → select_ref`, SPEF Ω/fF/ps |
| **F09** | A1 필수 | §2.2 #6 | `render_camera` 투영 완전 비교 세대 키, 모달 동결, `X` 단독 정지 0-cell diff, 룰러 `AlwaysUpdate` 보존 |
| **R01–R02** | A1 보완 | §2.1 #2, §2.2 #2 | 미인덱스 선형 폴백·문서화, `overlay_gen` 제외 기하 캐시 |
| **F10** | A2 필수 | §1.1, §3.1 #1 | `CellMeta`/`CellLibrary`/`Design` 필드 무변경 + `SimMetadata` 사이드카 & `*_with_seq` 로더 |
| **F11** | A2 필수 | §3.1 #1, §3.2 #1 | 도달 가능 전 모듈 컴파일 + `behavioral_modules` 기록으로 `Lab 1` 거부 & 순환 스택 가드 |
| **F12** | A2 필수 | §3.1 #2 | `liberty.rs` 우선순위(`'` > `!` > `^` > `&`/`*`/인접 > `|`/`+`) 100% 공유, >64입력 지원 |
| **F13** | A2 필수 | §3.1 #1, §3.2 #3 | `Stmt::Group` 인자 보존, `clear_preset_var1/2`, 독립 `state`/`state_inv`, `pin.function` 평가 |
| **F14** | A2 필수 | §3.2 #2 | 전체 넷명 우선 매칭(`\u_rf/regs[0][0] `), `[0:7]` 오름차순, 부분 LHS 쓰기, 반복 연결, 미해결 폭 거부 |
| **F15** | A2 필수 | §3.1 #1, §3.2 #3 | 원래 타입명·핀·`yosys_cell_params` 디스패치, Verilog 다중 출력 `buf`/`not`, Yosys 1비트·JSON 벡터 8종 |
| **F16** | A2 필수 | §3.2 #3·#4 | 비트별 다중 드라이버 해소, `BlackBox` 비오염, DAG/SCC 분리 64-델타 후 `X` + 하류 재평가 |
| **F17** | A2 필수 | §3.2 #5 | 수동 `clk`·자동 `.` 단일 `step_event()` 경로, 동시 샘플/커밋, FF 클럭과 Latch `G` 엄격 분리 |
| **F18** | A2 필수 | §3.2 #6, §4.2 #2, 스펙 §2.4 | 일반/`r`=0 유지, Lab 7만 명시적 `(Q0,Q1)=(1,0)` 학습 시드 적용(`r` 시드 복귀, `R`=`X`) |
| **F19** | A2 필수 | §3.3 #1 | 세션 시각/커서 분리, `2_048` 트림 시 `t_keep` 앵커 보존(`VDD` 유지), `view` 범위 불변식 |
| **F20** | A2 필수 | §3.3 #3 | Compare `compare.design/top` + `gate_link` 고정, 계층 경로별 상태 & `Enter`/`u` 비초기화 재링크 |
| **F21** | A2 필수 | §3.3 #4 | 빌드 성공 후 VCD move, 도크·포커스 정리 복구, `inspector_cache` 무효화, 복합 핀 평가, reload 정리 |
| **F22** | A2 필수 | §3.3 #5 | 모달/편집 → `Focus::Sandbox` → 소유 캔버스 Primary Input → 전역 키 우선순위, `Tab` 순환 보장, P&R 공존 |
| **R03–R04** | A2 보완 | §3.3 #2·#5 | `.` 2반주기 후 `apply_vcd_step` 1회 갱신, 30열 좁은 스트립·>64비트·0-입력 TIE 대응 |
| **F23** | A3 필수 | §4.1 #1 | `Ctrl+P` 필터 조정, `Char(':')` + `Shift+;` 지원, 팔레트 내 `j/k/q/:` 입력 및 `Ctrl+P/N` 이동 |
| **F24** | A3 필수 | §4.2 #2, 스펙 §3.2 | Lab 7 `vcd.visible=true` 직접 설정, Lab 8 `rtl: None` + 칩 좌표 `(56,14.125)→(32,40.375) µm`, `cursor_t=5/6` |
| **F25** | A3 필수 | §4.3 | `tests/{lab_loader,tui_lab,l3_lab_e2e,phase4_integration}` 전수 갱신 지점 명시 |
| **F26** | A3 필수 | §1.3, §4.3 | `Help` 45/46→48/49 `g` 앞 삽입으로 전 상대 순서·24행 마지막 페이지 보존, Lab 51행+ 검증 |
| **F27** | A3 필수 | §4.2 #1 | 전 8레슨 실제 성공 조건 정의, 레슨 내 인덱스 비트, 80×24 미니맵 양보로 첫 화면 가시성 보장 |
| **R05–R06** | A3 보완 | §4.1 #2, §4.2 #3 | `input.rs` 실행 공유, `main.rs`/`lab.rs`/`README.md` 8레슨 안내 동기화 |
| **F28** | 공통 필수 | §1.1, 스펙 서두 | 구조체 7종 필드 무변경 확정 + `Focus`/`Modal`/`LAB_LESSONS[8]` 3건 `v0.5.0` 예외 명시 |
| **R07** | 공통 보완 | 상단 헤더, §6 | Core/배선/테스트 분리 집계, `--release` 실측 게이트 전환, 자동 회귀 vs 실기 확인 시점 분리 |
