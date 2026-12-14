# `sililand` Phase S3 구현 계획서 (v2.0)

본 문서는 S1·S2 병합 완료 후 수행하는 **Phase S3: Synopsys Physical PDK (`.tf`/`.map`), StarRC SPEF RC 히트맵 & ICC2 DEF 5.8 확장 (학습 중심)** 병렬 실행 계획서다.  
목표는 터미널 한 화면에서 **"긴 배선의 기생 RC가 왜 타이밍을 깎는지, 파운드리 기술 파일(`.tf`/`.map`)과 칩 바닥(`ROW`/`BLOCKAGE`/PG 스트라이프)은 어떻게 구성되는지 눈으로 이해하기"**를 0개 신규 런타임 의존성으로 구현하는 것이다.

- **기준 커밋**: `main` (`28e1c5d` + S1 + S2 병합본, Rust Edition 2024, `[lints.rust] unsafe_code = "forbid"`)
- **신규 런타임 의존성**: **0개** (`Cargo.toml` 불변)
- **대표 학습 명령 (Split 뷰 한 번에 실행 — 기존 `alu_sky130.lef` 공용 재사용)**:
  ```bash
  sililand layout fixtures/synopsys/alu_icc2.def \
    --lef fixtures/layout/alu_sky130.lef \
    --layer-map fixtures/synopsys/mini_pdk.tf \
    --rtl fixtures/verilog/02_alu_hier.v \
    --spef fixtures/synopsys/alu.spef
  ```

---

## 1. S3 목표 / S1–S4 교차 계약 / 규모 예산 / 완료 조건 (Done when)

### 1.1 목표 (Goal)
1. **Synopsys `.tf` & Milkyway `.map` PDK 로더 (`src/phys/techmap.rs`)**: `.tf` Tech File 서브셋(`Layer`, `Color`)과 Milkyway `.map`(`D/T/A MW_Layer[:dt] StreamLayer[:dt]`)을 기존 `PdkStack`으로 직접 변환하고, 기존 `--layer-map <FILE>`의 확장자(`.toml` | `.tf` | `.map`) 자동 분기로 연결한다(`PdkStack::from_toml_file` 직접 호출 동작 100% 유지).
2. **스트리밍 IEEE 1481 SPEF 파서 & RC 히트맵 (`src/phys/spef.rs`)**: `BufRead` 줄 버퍼 재사용 + 주석(`//`, `/* ... */`)·줄 경계 인식 토큰 스트림으로 헤더(`*DESIGN`, `*DIVIDER`, `*DELIMITER`, `*BUS_DELIMITER`, `*C_UNIT`, `*R_UNIT`), `*NAME_MAP`, `*D_NET` 총 커패시턴스와 `*RES` 레코드 합만 추출하고(`*CONN`/`*CAP`/`*INDUC`/`*R_NET` 상세 배열 미할당), `SpefSummary`(fF, Ω, `배선 0.5ΣR·C 근사` `elmore_ps`, 백분위 순위)와 `LayerId::PARASITIC_RC = LayerId(7)` 히트맵 오버레이를 Schematic·Physical Layout(DEF)·Split 및 SVG Export에 제공한다.
3. **ICC2 / Fusion Compiler DEF 5.8 확장 (`src/phys/def_lef.rs`, `src/phys/cross_probe.rs`)**: `VIAS` 커스텀(`+ RECT`/`+ POLYGON`)·생성(`+ VIARULE` `ROWCOL` 컷 배열 + 회전/`DO`), `BLOCKAGES`(`PLACEMENT`/`ROUTING` 분리 레이어, 다중 도형), 선택적 `DO`/`STEP` 지원 표준셀 배치 `ROW` 가이드(LEF `SITE` + 피치 폴백), `SPECIALNETS` 끝단별 `(x y ext)`·`STRIPE`/`FOLLOWPIN`·폭 0 비아 세그먼트, 그리고 원문 키를 보존하는 단일 패스 이스케이프 처리를 기존 40개 회귀 테스트 무변경으로 추가한다.
4. **통합 `ViewerOptions` 기반 TUI `w` 토글, Inspector RC 판독 & `alu_top` 학습 픽스처**: S1·S2의 통합 `ViewerOptions`와 `App::overlay_gen`/`bump_overlay()`를 확장해 `w` 키(및 스키매틱 숫자키 위임)로 RC 히트맵을 토글하고, Inspector에서 선택 넷(`Net`/`Port`/`PhysicalNet`)의 `Cap`/`ΣR`/`배선 0.5ΣR·C 근사`/`Rank` 및 미선택(`Module`/Chip 조기 반환 포함) 시 상위 3개 핫넷 요약을 표시한다.

### 1.2 S1–S4 교차 계약 (불변)

| 항목 | S3 계약 (S1·S2·S4 v2.0 정렬) | 충돌 방지 근거 |
|---|---|---|
| 예약 `LayerId` (`src/scene.rs`) | `LayerId::PARASITIC_RC = LayerId(7)`, `LayerId::is_overlay()` → `matches!(self.0, 5 \| 6 \| 7)` | Schematic `0..=4`, S2 `5..=6`, S3 `7`, S4 `8`, P&R `10..=18`, Physical `100+` 완전 분리; `is_pnr`/`is_physical`/`is_layout` 불변 |
| 오버레이 Z-order 스택 | 기본 물리층 → `ParasiticRC` (`max_base_z.saturating_add(10)`, 스키매틱 `z = 45`) → `ClockTree(900)` → `TimingPath(950)` → `DRC(1000)` | `max_base_z`는 `!l.id.is_overlay()` 층만 집계해 오버플로·재적용 순서 역전 방지 |
| TUI 통합 진입 경로 (`src/tui/mod.rs`) | `ViewerOptions`에 `pub spef: Option<SpefSummary>` 추가 + `App::set_spef(&mut self, spef: SpefSummary)` (**`run_with_spef` / `run_layout_with_spef` 생성 금지**) | S1(`show_pg`)·S2(`sta`)·S3(`spef`)·S4(`drc`)를 조합 래퍼 폭발 없이 단일 `run*_with_options` 경로로 동시 전달; S1의 6필드 `LoadConfig`(`lib` 포함)는 SPEF로 변경하지 않음 |
| TUI 캐시 무효화 (`src/tui/app.rs`, `inspector.rs`) | S2의 통합 `App::overlay_gen: u64` + `App::bump_overlay(&mut self)` 재사용 (`QueryKey`·`InspectorKey` 필드 추가 0개) | Rust 2024 예약어 `gen` 회피 + 중복 세대 카운터 제거 |
| CLI 플래그 (`src/main.rs`) | `--spef <FILE>` (`ViewArgs`, `LayoutArgs`, `Command::Export` — `LoadConfig` 제외); `--layer-map`은 단일 파일 `.toml`/`.tf`/`.map` 자동 분기 | `pnr`/`flow`와 무충돌; S1(`--lib`/`--show-pg`)·S2(`--timing`/`--sdc`/`--sdf`)와 동시 사용 가능; 신규 레이어맵 플래그 0개 |
| TUI 키바인딩 (`src/tui/input.rs`) | `w` (SPEF 로드 시 RC 히트맵 토글) + 스키매틱 `1`–`9`가 실제 `LayerId::PARASITIC_RC`를 `w` 토글로 위임 | 기존 키 및 S1·S2(`t`/`{`/`}`/`x`)·S4 키와 무충돌 |
| 학습 픽스처 (`fixtures/synopsys/`) | 4종: `alu.spef`, `mini_pdk.tf`, `mini_pdk.map`, `alu_icc2.def` (LEF는 기존 `fixtures/layout/alu_sky130.lef` 공용 재사용, `alu_icc2.lef` 미생성) | S1–S4 합계 `fixtures/synopsys/` **12파일** 유지; `02_alu_hier.v`(`alu_top`) 및 S1·S2·S4와 설계명·인스턴스·넷·stream 쌍 일치 |

### 1.3 규모 예산 (Size)
*(테스트·픽스처·문서 제외, 새로 쓰거나 재작성한 제품 코드 기준 — 트랙별 개별 중단선, 삭제분 상계 금지)*

| 단계 / 트랙 | Core 추정 (`N`) | 3× 중단선 (`3 × N`) | 산정 기준 |
|---|---:|---:|---|
| **S3.0** (공용 계약 동결) | ~150줄 | 450줄 | `LayerId::PARASITIC_RC` + `is_overlay` 확장, `PdkStack::{LayerSpec, from_specs, auto_color, resolve_def_with_default, from_layer_map_file}`(실사용 배선 포함), `spef.rs` 공개 타입/조회/색상/확정 오버레이 시그니처 스텁, `techmap.rs` 스텁 |
| **Track S3-A** (`.tf`/`.map` PDK) | ~230줄 | 690줄 | `techmap.rs` `.tf` 파서(`Color` 숫자·이름 참조, 본명 우선 `maskName`, 무가짜 0/0)(~145줄) + `.map` `D/T/A` 파서·충돌 검사·`auto_color`(~70줄) + 파일 래퍼(~15줄) |
| **Track S3-B** (스트리밍 SPEF & 오버레이) | ~310줄 | 930줄 | `spef.rs` 주석/줄경계 인식 스트리밍 토크나이저·섹션 스코프 `*NAME_MAP`·단위/삼중값·구조화 `*RES`·줄번호 오류·순위(~210줄) + Schematic/Layout/Split 오버레이(~100줄) |
| **Track S3-C** (ICC2 DEF 5.8 확장) | ~290줄 | 870줄 | `def_lef.rs` `VIAS`(+`ROWCOL`/회전/`DO`, ~110줄)·`BLOCKAGES`(다중 도형, ~50줄)·`ROW`(선택 `DO`/`STEP`+LEF `SITE`, ~65줄)·`SPECIALNETS` 끝단별 `ext`/폭0(~45줄) + `cross_probe.rs` 단일 패스 `unescape_def`(~20줄) |
| **Track S3-D** (TUI RC 히트맵 & Inspector) | ~195줄 | 585줄 | `tui/mod.rs` `ViewerOptions.spef`(~8줄) + `app.rs`(~75줄) + `input.rs` `w`/`1`–`9` 위임/`2`·`3` 재동기화(~20줄) + `inspector.rs`(~75줄) + `view.rs`/`modals.rs`(~17줄) |
| **Wave S3.2** (CLI 배선 & 최종 게이트) | ~55줄 | 165줄 | `main.rs` `--spef` 3곳(`ViewerOptions` 전달, `open` 물리 조기반환+RTL, `open_layout` 단독+Split, `Export` 사전 검증+오버레이) + `PdkArgs::layer_stack` 1줄 교체 |

### 1.4 완료 조건 (Done when)
1. `PdkStack::from_layer_map_file`이 `.toml`(기존 `from_toml_file` 동작 100% 보존)·`.tf`·`.map`을 자동 분기한다. `fixtures/synopsys/mini_pdk.tf`와 `fixtures/synopsys/mini_pdk.map` 모두 `sample_chip.gds`의 5개 페어(`65/20 diff`, `66/20 poly`, `68/20 met1`, `68/44 via`, `69/20 met2`)를 이름·색상 누락 없이 매핑하고(`.map`은 `68/16`·`68/5`도 동일 `met1` ID로 매핑), `alu_sky130.def`·`alu_icc2.def`·`sample_chip.gds`가 조용한 `L65/20` 폴백 없이 열린다.
2. `load_spef("fixtures/synopsys/alu.spef")`가 주석·줄경계 인식 스트리밍 토크나이저로 상세 `*CAP`/`*RES` 행 수에 비례하는 배열 없이 파싱하여 `*NAME_MAP`, 단위 배수+삼중값 가운데 값(`1 PF × 0.185 = 185 fF`, `1 KOHM × 1.12 = 1120 Ω` → `103.6 ps`), `rank_pct`를 계산하고, 오류 입력(미정의 `*N`, 잘린 레코드, 누락 `*END`, 단위 오류, 0 `*D_NET`)에 줄 번호와 원인을 보고하며, Schematic·Layout(DEF)·Split 및 어두운 테마 SVG `<g id="layer-parasiticrc">`에 실제 선·면과 열색을 출력한다.
3. `load_def("fixtures/synopsys/alu_icc2.def", ...)`가 `VIAS`(`+ RECT`/`+ POLYGON`/`+ VIARULE` `ROWCOL` 2×2=6도형+회전/`DO`), `BLOCKAGES`(다중 `RECT`/`POLYGON`, `placementBlockage`/`routingBlockage`), 선택 `DO`/`STEP` `ROW`(LEF `SITE` + 피치 폴백), `SPECIALNETS` 끝단별 `(x y ext)`·`STRIPE`/`FOLLOWPIN`·폭 0 비아 세그먼트를 정확히 렌더링하고, 기존 40개 회귀 테스트(`tests/phys_def_xprobe.rs` 19 + `tests/pnr_def_bridge.rs` 9 + `tests/phase4_integration.rs` 12)가 무변경 통과한다.
4. TUI에서 `ViewerOptions.spef` 및 `App::set_spef`로 RC 히트맵이 켜지고 `w` 및 스키매틱 숫자키(`LayerId::PARASITIC_RC` 위임)로 양쪽 팬과 배지가 일관 토글되며, Wires/Buses(`2`/`3`) 숨김 시 유령 RC가 남지 않고, Inspector(`PhysicalNet`/Chip 조기 반환 포함)에 `Cap`/`ΣR`/`배선 0.5ΣR·C 근사`/`Rank` 및 상위 3개 핫넷이 표시되며, `w` 토글 시 Inspector 스크롤이 유지되고, 상태줄 앞쪽에 `w:RC`와 `?` 도움말에 `w`가 노출된다.
5. `sililand <FILE> --spef <SPEF>`, `sililand schematic <FILE> --spef <SPEF>`, `sililand layout <DEF> --spef <SPEF> --layer-map *.tf|*.map`, `sililand export <FILE> --spef <SPEF> -o out.svg`가 S1/S2 옵션과 동시 동작하고, 비적용 조합(`sililand export fixtures/verilog/02_alu_hier.v --mode pnr --spef fixtures/synopsys/alu.spef -o out.svg`, `sililand export fixtures/verilog/02_alu_hier.v --mode pnr --spef fixtures/synopsys/alu.spef -o out.def`, 잘못된 SPEF/미지원 `--layer-map` 확장자)이 `File::create` 전에 기존 출력 파일을 보존하며 평문 오류로 거부된다.
6. `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo bench --no-run`이 전부 통과한다.

---

## 2. S3 병렬 실행 구조, 선행 설계 대조 & 파일 소유권 표

### 2.1 코드베이스 전수 대조 및 선행 설계 결정

1. **S3.0 계약 동결 (`src/scene.rs`, `src/phys/pdk.rs`, `src/phys/mod.rs`, `src/phys/spef.rs`·`techmap.rs` 헤더)**:
   - **예약 `LayerId::PARASITIC_RC = LayerId(7)` & `is_overlay` (`src/scene.rs`)**:
     - `pub const PARASITIC_RC: LayerId = LayerId(7);` 추가.
     - S2의 `LayerId::is_overlay(self) -> bool`을 `matches!(self.0, 5 | 6 | 7)`로 확장(`TIMING_PATH | CLOCK_TREE | PARASITIC_RC`). `is_pnr`/`is_physical`/`is_layout` 및 `Layer::default_schematic_layers()`/`default_pnr_layers()`는 불변.
     - `Scene::layer_lookup()`(`src/scene.rs:523`)은 O(1) 인덱스 조회를 유지하고, `src/export/svg.rs:73`의 Plotter 마스킹은 Schematic `Polyline` 및 `isotropic_svg == true` 물리 SVG에 오발동하지 않는다.
     - 오버레이 `SceneItem`은 모두 **`design_ref: None`**으로 방출해 `Scene::hit_test`(`src/scene.rs:572`)와 `cycle_selection`(`src/tui/input.rs:447`)을 간섭하지 않는다.
   - **`PdkStack` 공용 빌더 & 무경고(`-D warnings`) 실배선 (`src/phys/pdk.rs`)**:
     - `pub(crate) struct LayerSpec { pub name: SmolStr, pub gds: Vec<(i16, i16)>, pub z: i32, pub color: Rgba, pub aliases: Vec<SmolStr> }`와 **`PdkStack::from_specs(specs: Vec<LayerSpec>, preset: PdkPreset) -> Result<Self>`** 추가(`strict_aliases` 플래그 제거 — `.tf`의 `maskName` 본명 우선 필터링은 S3-A가 수행하며, `from_specs`는 전달된 모든 본명/별칭·GDS 페어에 대해 타 층 충돌 시 두 층 이름을 명시해 오류, 동일 층 중복은 허용).
     - `from_toml`은 빈 목록·층별 빈 GDS 페어 검사를 수행한 뒤 **S3.0 시점에 바로 `Self::from_specs(specs, preset)`을 호출**해 기존 `from_toml`/`from_toml_file`(`PdkPreset::Generic`, 경로 포함 오류, `tests/phys_hier_perf.rs:290`) 동작을 100% 유지하면서 `dead_code` 경고를 없앤다.
     - `pub(crate) fn auto_color(name: &str) -> Rgba`를 공개하고, `pub(crate) fn resolve_def_with_default(&mut self, name: &str, default_z: i32, default_color: Rgba) -> LayerId`를 추가한다. **S3.0 시점에 기존 `resolve_def`의 미등록 경로가 `resolve_def_with_default`를 실제로 호출**하도록 연결해 `#[allow(dead_code)]` 없이 `-D warnings`를 통과한다(fast-path `def_exact` 히트 경로 보존).
     - `pub fn from_layer_map_file(path: &Path) -> Result<Self>`이 확장자(대소문자 무관) `.toml` → `from_toml_file`, `.tf` → `techmap::from_tf_file`, `.map` → `techmap::from_map_file`로 분기하고, 그 외 확장자는 지원 목록(`.toml`, `.tf`, `.map`)을 안내하며 실패한다(CLI의 `--layer-map` 확장자 규칙이며, 직접 `from_toml_file` 호출은 변경하지 않음).
   - **`spef.rs` 공개 계약 및 동결된 오버레이 시그니처 (`src/phys/spef.rs`)**:
     - `pub struct NetParasitics { pub net_name: SmolStr, pub total_cap_ff: f64, pub total_res_ohm: f64, pub elmore_ps: f64, pub rank_pct: f32 }`
     - `pub struct SpefSummary`: 공개 필드 `pub design: SmolStr`, `pub divider: char`, `pub bus_delimiters: (char, char)`, `pub nets: Vec<NetParasitics>` + 비공개 인덱스 `by_name: HashMap<SmolStr, usize>`, `by_bus: HashMap<SmolStr, usize>`(정렬된 `nets`의 `usize` 인덱스만 보관해 `NetParasitics` 중복 복사 금지; `*DELIMITER`는 파서 내부 전용이므로 공개 구조체에 보관하지 않음).
     - S3.0에서 확정 구현: `SpefSummary::from_nets(design: impl Into<SmolStr>, divider: char, bus_delimiters: (char, char), nets: Vec<NetParasitics>) -> Self`, `SpefSummary::lookup(&self, name: &str) -> Option<&NetParasitics>`, `SpefSummary::top_nets(&self, n: usize) -> &[NetParasitics]`, `rc_heat_color(rank_pct: f32) -> Rgba`.
     - **S3.0에서 동결하는 파서·오버레이 시그니처(반환형·인자 확정, S3-B 구현, S3-D 호출)**:
       ```rust
       pub fn parse_spef(reader: impl BufRead) -> Result<SpefSummary>
       pub fn load_spef(path: &Path) -> Result<SpefSummary>
       pub fn apply_schematic_rc_overlay(
           scene: &mut Scene,
           design: &Design,
           module_id: ModuleId,
           hier_prefix: &str, // 탑은 "", 서브모듈은 divider 연결 인스턴스 경로 (예: "u_alu")
           spef: &SpefSummary,
       )
       pub fn apply_layout_rc_overlay(
           scene: &mut Scene,
           phys: &PhysicalLayout,
           xprobe: Option<&CrossProbeMap>,
           spef: &SpefSummary,
       )
       pub fn strip_rc_overlay(scene: &mut Scene)
       ```
     - S3.0의 `parse_spef`/`load_spef`/`from_tf`/`from_map` 스텁은 `bail!(...)`, `apply_*`/`strip_rc_overlay` 스텁은 안전한 no-op(`let _ = ...;`)으로 컴파일되며 `#[allow(dead_code)]` 없이 `-D warnings`를 통과한다.

2. **Track S3-A Synopsys `.tf` & Milkyway `.map` (`src/phys/techmap.rs`)**:
   - **단일 파일 형식별 계약** (`--layer-map` 단일 파일 유지, `.tf`+`.map` 동시 병합 제외):
     - **`.toml`**: `from_toml_file` 그대로 유지(Generic 표기, 경로 오류, 빈 목록·층별 빈 GDS 거부).
     - **`.tf`**: `/* ... */`·`//` 주석, 선택적 `;`, 중첩 `{ ... }` 비대상 블록(DRC/Tile/Stipple/ContactCode 등) 깊이 스킵 지원.
       - `Color <id|"name"> { name = "..."; redIntensity = r; greenIntensity = g; blueIntensity = b; }` → **숫자 ID 참조(`color = 12`, `color = "12"`)와 이름 참조(`color = "blue"`) 모두 동일한 RGB**로 매핑. 미정의 색 이름은 소규모 기본 색 이름 + `#RRGGBB` → `pdk::auto_color`로 해석(인위적 16색 할당량 없음).
       - `Layer "NAME" { [layerNumber = N;] [dataType = D;] [maskName = "metal1";] [color = ...;] ... }` → 선언 순서 `z = idx * 10`(`prBoundary` = `0`). `layerNumber`가 없으면 DEF/LEF 이름·색·별칭으로만 등록하고 `gds`는 빈 벡터 유지(**가짜 `0/0` GDS 페어 생성 금지**). `layerNumber`가 있으면 `(layerNumber, dataType.unwrap_or(0))`을 등록(학습용 `.tf`에서는 `layerNumber == stream` 번호, `dataType` 생략 시 `0` 규칙 명시).
       - **본명 우선 별칭 규칙**: 1차 패스에서 모든 `Layer`의 본명(대소문자 무시)을 먼저 수집·충돌 검사한 뒤, 2차 패스에서 `maskName`이 본명 집합이나 앞서 선점된 `maskName`에 없을 때만 최초 선언 층의 `aliases`에 추가한다(앞선 `maskName`이 뒤의 본명을 가로채지 못함).
     - **`.map`**: `#`/`//`/`;` 주석과 빈 줄 스킵, `D|T|A  MW_Layer[:dt]  StreamLayer[:dt]` 및 공백 분리 `D|T|A MW_Layer[:dt] StreamLayer Datatype` 파싱(`D`/`T`/`A` 지원 부분집합).
       - 이름형 `MW_Layer`는 `:` 앞 기본명(예: `met1:pin` → `met1`)으로 그룹화해 drawing/pin/label GDS 페어를 한 `LayerSpec`에 누적하고 최초 등장 순서로 `z = idx * 10`(`prBoundary` = `0`) 부여. 숫자형 MW 층만 있으면 숫자 문자열을 이름으로 그대로 사용하며 대응 DEF 이름을 추측하지 않는다.
       - GDS 로더(`src/phys/gds.rs:344-370`)는 도형 종류(`D/T/A`)가 아닌 `(layer, datatype)`만 키로 쓰므로, **서로 다른 MW 층이 같은 `(stream, dt)` 페어를 요구하면 두 층 이름을 명시해 오류**를 반환한다(동일 층 반복은 허용/중복 제거).
       - 색상은 소규모 금속/비아/폴리/확산/경계 기본 팔레트 후 `pdk::auto_color` 폴백 사용.
   - 모든 형식에서 빈 파일(레이어 0개)·잘못된 행/숫자·타 층 충돌은 경로/줄 번호·충돌 두 층 이름을 포함한 오류를 반환한다.

3. **Track S3-B 스트리밍 SPEF & 양쪽 팬 RC 오버레이 (`src/phys/spef.rs`)**:
   - **주석·줄경계 인식 스트리밍 토크나이저**:
     - `BufRead::read_line`으로 단일 `String` 버퍼를 재사용하며, 따옴표(`"..."`)·백슬래시 이스케이프 밖의 `//` 행 주석과 `/* ... */` 블록 주석(여러 줄 포함)을 제거한 토큰을 줄 경계 너머까지 스트리밍 소비한다(행 끝 토큰 오집계 `1 *7:1 *7:2 0.56 // metal 4`, 줄바꿈 분할 레코드, 한 줄 다중 저항 레코드 모두 정확 처리).
     - **메모리 계약**: **상세 `*CAP`/`*RES` 행 수에 비례하는 배열을 할당하지 않는다.** 최대 메모리는 넷 요약(`nets`), 조회 인덱스(`by_name`/`by_bus`), `*NAME_MAP` 테이블·문자열, 가장 긴 입력 줄 길이에 비례하며, 순위 정렬은 넷 수 `N`에 대해 `O(N log N)`이다.
     - **섹션 스코프 & 구분자**:
       - `*DIVIDER`, `*DELIMITER`, `*BUS_DELIMITER`를 파싱해 각각 계층·노드·버스 비트 구분에 쓰며, 백슬래시 이스케이프된 구분자는 분할하지 않는다.
       - `*NAME_MAP` 구간에서만 `*<id> <name>`을 저장한다(다른 구간의 `*7:1`은 노드이며 이름표 항목이 아님).
       - `*D_NET <net> <total_cap>`: `<net>`이 `*<id>`이면 `*NAME_MAP`에서 조회(미정의 `*<id>`는 줄 번호+원인 오류). `<total_cap>`에 `*C_UNIT` 배수와 삼중값 가운데 값(`typ`) 적용(`*CAP` 항목은 재합산 금지).
       - `*CONN`/`*CAP`/`*INDUC` 및 `*R_NET`/미사용 섹션은 다음 섹션 키워드 또는 `*END`까지 배열 할당 없이 건너뛴다.
       - `*RES` 내부에서는 `<id> <node1> <node2> <val>` 4필드 레코드를 구조화 파싱해 `<val>`만 `*R_UNIT` 배수+삼중값 가운데 값으로 합산하고 선택적 `*SC <coeff>`는 무시한다. 선택 섹션 `*RES`가 없는 `*D_NET`은 `total_res_ohm = 0.0`이다.
       - `*END`에서 넷을 확정한다. 잘린 `*D_NET`/`*RES` 레코드, 누락된 `*END`, 미지원 단위, `*D_NET` 0건은 **줄 번호와 원인**을 명시해 오류 반환.
     - **단위 환산, 배선 지연 근사 & 순위 공식**:
       - 표준 IEEE 1481 단위: `*C_UNIT <n> FF|PF` (`1.0` / `1e3` → fF), `*R_UNIT <n> OHM|KOHM` (`1.0` / `1e3` → Ω). S3 확장 단위: `NF`(`1e6`), `UF`(`1e9`), `F`(`1e15`), `MOHM`(`1e6` Ω — 대문자 `M`을 메가옴으로 해석 명시).
       - 삼중값 `min:typ:max`는 가운데 `typ` 선택(단일 값은 그대로), C·R 모두 선언 배수 × 값 적용. 검산 기준: `1 PF × 0.185 = 185 fF`, `1 KOHM × (0.56 + 0.56) = 1120 Ω` → `elmore_ps = 0.5 × 1120 × 185 × 1e-3 = 103.6 ps` (`1 FF`/`1 OHM` 동일 값 동치 검증).
       - 정렬: `(elmore_ps 내림차순, total_cap_ff 내림차순, net_name 오름차순)`. 순위 공식: 정렬 인덱스 `i ∈ 0..N`에 대해 **`N == 1`이면 `100.0`, `N > 1`이면 `100.0 * (N - 1 - i) as f32 / (N - 1) as f32`**.
     - **`SpefSummary::lookup` 3단계 조회 우선순위 (이웃 비트 오폴백 금지)**:
       1. 정규화된 정확 이름 일치(`by_name`).
       2. 버스 기본명 일치(`by_bus` → 정렬된 `nets` 중 최악 비트 인덱스, 예: RTL 버스 `alu_result` → `alu_result[0]`).
       3. 요청 이름의 끝 숫자 `[digits]`(`bus_delimiters` 기준) 제거 후 **정확 이름표(`by_name`)만** 재조회(버스 단위 넷 `foo`에 `foo[3]` 매칭; 단, 누락 비트 `alu_result[99]`가 이웃 비트 `alu_result[0]`으로 오매칭되지 않도록 `by_bus`로 폴백하지 않음).
   - **양쪽 팬 오버레이 (Z-order 오버플로 방지 · Split/`e` 정합 · 가시 배선 한정)**:
     - `strip_rc_overlay(scene)`: `LayerId::PARASITIC_RC` 항목과 레이어만 제거(원본 장면 사본 보관 금지). 두 `apply_*` 함수는 시작 시 `strip_rc_overlay`를 호출해 멱등성을 보장한다.
     - **Schematic (`apply_schematic_rc_overlay`)**:
       - `scene.layers`에서 `LayerId::WIRES`/`LayerId::BUSES`가 **현재 `visible == true`인 원본 `Polyline`만** 복제한다(숨겨진 Wires/Buses의 유령 RC 잔류 방지).
       - `hier_prefix`가 비어 있지 않으면 `format!("{hier_prefix}{}{net_name}", spef.divider)`로 우선 조회 후 기본명 조회.
       - 레이어 이름 `"ParasiticRC"` 고정, `z_order = 45`(`Ports=40` 위·`Labels=50` 아래·`ClockTree=900` 아래), `design_ref: None`.
     - **Physical Layout (`apply_layout_rc_overlay`)**:
       - 희소 ID 안전을 위해 반드시 `phys.net(id)` 사용(직접 인덱싱 금지).
       - `DesignRef` 해석:
         - `DesignRef::Net` / `DesignRef::Port`: `xprobe`의 `rtl_to_phys`에 연결된 모든 `PhysRef::Net(id)`를 `phys.net(id)` → `spef.lookup`으로 조회해 최악 RC(`elmore_ps` 최대) 선택.
         - `DesignRef::PhysicalNet(id)`: **`xprobe`가 주어지면(Split `e` export 포함) `xprobe.resolve(PhysRef::Net(id))` → `rtl_to_phys`로 화면과 동일한 최악 대표를 선택**하고, 미매칭 또는 `xprobe == None`(단독 DEF / CLI 물리 SVG)일 때만 `phys.net(id)` 개별 비트를 사용.
       - GDSII는 넷 테이블과 도형별 넷 참조가 없으므로 물리 RC 적용 범위는 넷이 있는 DEF로 한정한다(GDS+RTL Split에서는 회로도 오버레이와 Inspector 요약만 정상 동작).
       - `Primitive::Rect`/`Polygon`만 복제(`Label`/`Marker` 덮지 않음), `design_ref: None`.
       - **Z-order 오버플로 방지**: `strip_rc_overlay` 후 **`!l.id.is_overlay()`인 비오버레이 층만의 최대 `z_order`**를 구해 **`max_base_z.saturating_add(10)`**을 부여한다(사용자 맵 `z = 2_147_483_640`/`i32::MAX` 패닉 방지 및 `Phys → RC → ClockTree(900) → TimingPath(950) → DRC(1000)` 고정). 레이어 이름 `"ParasiticRC"`, `opacity = 210`.

4. **Track S3-C ICC2 DEF 5.8 확장 & 기존 40개 회귀 테스트 보존 (`src/phys/def_lef.rs`, `src/phys/cross_probe.rs`)**:
   - **원문 이름 · 넷 동일성 · 화면 표기 분리 (기존 테스트 단언 완화 금지)**:
     - `PhysNetMeta.net_name`, `PhysComponentMeta.inst_name`은 원본 DEF 토큰을 그대로 유지한다(`tests/phys_def_xprobe.rs:49-54, 986-1009`의 `data\[0\]` 정확 조회 및 `tests/pnr_def_bridge.rs:465-472` 보존). `MUSTJOIN`은 계속 건별로 `add_net` 발급.
     - **`DefBuilder::net_id` 키는 원본 DEF 문자열을 유지한다**(`unescape_def` 결과를 키로 써서 `u_alu\/y`와 `u_alu/y` 또는 `BUSBITCHARS "[]"` 아래 리터럴 `a\[0\]`과 버스 비트 `a[0]`을 합치지 않음). `alu_icc2.def`는 `PINS`와 `NETS`에 동일한 원문 토큰을 사용한다.
     - `cross_probe.rs`는 기존 홀짝 이스케이프 인식 `cuts(name, divider)`로 **원문에서 먼저 계층을 분할**한 뒤, 각 DEF 조각과 화면 `PhysGeom::Label` 텍스트에만 단일 패스 `pub(crate) fn unescape_def(&str) -> Cow<'_, str>`(`\c` → `c`: `\/`→`/`, `\[`→`[`, `\]`→`]`, `\\`→`\`)를 1회 적용한다(RTL 이름에는 S1 정규화를 중복 적용하지 않음).
     - 보존 필수 매칭 결과: `u_dec\/x` → `PhysicalCell`, `u_alu/u_add\/0` → `u_alu`(상위 소유자, `alu_core`에 `u_add/0` 없음), `u_alu/y\[0\]` → `alu_core.y`(서로 다른 물리 비트가 같은 RTL 버스에 매칭돼도 물리 ID 분리 유지).
   - **`SPECIALNETS` 끝단별 `(x y ext)` 정확 규칙**:
     - `DefBuilder::point`가 `(Point, Option<f64>)`을 반환(선택 3번째 값 `ext / dbu`). 배선에서만 `last: Option<(Point, Option<f64>)>` 보관; `*`는 좌표만 재사용하고 `ext`는 재사용하지 않음; `NEW`·새 배선 시작 시 초기화.
     - 세그먼트 `a(ext_a)` → `b(ext_b)`, 폭 `w`:
       - `width == 0.0`: 0폭 사각형을 생성하지 않고 `last`만 갱신해 비아/배열만 배치.
       - 일반 `NETS`: 생략 끝단 = `w / 2.0`, 명시 값 = exact `ext`.
       - `SPECIALNETS`: **양끝 생략 `(None, None)` = 양쪽 `w / 2.0`**(기존 호환: `[-0.24, 0.76, 10.24, 1.24]`), **한 끝만 명시 시 생략된 끝 = `0.0`**(DEF 5.8 special wiring 기본), **명시 `0` 또는 양수 = 정확 값**(`(0,1)→(10,1)` 양끝 `0` → `[0.0, 0.76, 10.0, 1.24]`). 역방향(오른쪽→왼쪽)·수직(위↔아래) 모두 각 점의 `ext`가 자기 끝을 따라 확장되며 직교 축은 `± w / 2.0`.
       - 기존 `+ SHAPE` (`STRIPE`/`FOLLOWPIN`/`RING`), `+ MASK`, 절대 `+ RECT`/`+ POLYGON`, 상대 패치 `RECT` 처리 재사용.
   - **`ROW`, `BLOCKAGES`, `VIAS` 정확 기하 & 지연 층 등록**:
     - 선언이 없는 기존 DEF 파일에는 추가 층·도형을 생성하지 않는다(지연 등록: 실제 도형을 그릴 때만 `resolve_def_with_default` + `push`로 `used`에 편입).
     - **`ROW`**(최상위 단수 문장): `Stmt::array`는 `STEP` 필수이므로 재사용하지 않고 선택적 `DO nx BY ny`와 선택적 `STEP sx sy`를 분리 파싱한다. `LefLibrary`에 `sites: HashMap<SmolStr, (f64, f64)>` (`SITE <name> SIZE w BY h`) 추가. 수평 행 길이는 `(nx - 1) * sx + site_w`(수직은 Y 방향, `STEP` 생략 시 `site` 크기, `SITE` 미제공 시 인접 `ROW` 최소 비영 Y 피치·단일 행은 `1.0 μm` 가이드 및 반복점 범위 가이드). `"rows"`(`z = 2`, 슬레이트색, `ref_id: None`)에 생성. 기존 `alu_sky130.lef`에는 `SITE`가 없으므로 인라인 LEF `SITE`+DEF 테스트로 μm/DBU 및 `N`/`FS`를 별도 검증한다.
     - **`BLOCKAGES`**(`section` 대상): 한 항목 안의 **여러 `RECT`/`POLYGON`을 모두 소비**한다. `- PLACEMENT [...]` → `"placementBlockage"`(`z = 4`, 산호색, `ref_id: None`; `PLACEMENT POLYGON`은 S3 확장), `- LAYER <m> [...]` → `"routingBlockage"`(`z = 5`, 자홍-호박색, `ref_id: None`).
     - **`VIAS`**(`section` 대상): `+ RECT`/`+ POLYGON` 로컬 기하와 `+ VIARULE` 생성형(`CUTSIZE`, `LAYERS bot cut top`, `CUTSPACING`, `ENCLOSURE bx by tx ty`, `ROWCOL rows cols`, `ORIGIN ox oy`)을 `DefBuilder.vias`에 저장. 생성형은 **`cols`가 X, `rows`가 Y**, 컷 피치 `cut + spacing`, 배열 중심 기준 `bot`/`top` 외곽에 `ENCLOSURE` 가산(`ROWCOL 2 2` = 컷 4 + 금속 2 = 6도형). 배치 시 **`ORIGIN` 이동 → `orientation(orient)` 변환 → 배치점 및 `DO` 오프셋**을 적용하고 모든 전개 도형을 같은 `PhysRef::Net`으로 `push`해 넷 `bbox`에 반영한다. 미사용 `VIAS` 정의는 그리지 않으며, 미정의 비아 참조만 기존 `PhysGeom::Via` 마커를 유지한다.

5. **Track S3-D TUI SPEF 통합 (`src/tui/*`)**:
   - **통합 `ViewerOptions` & 무중복 API (`src/tui/mod.rs`)**:
     - S1이 만든 6필드 `LoadConfig`(`lib` 포함) 및 기존 `App::new`/`with_surface`/`new_layout`/`layout_with_surface`·`tui::run`/`run_layout`/`run_flow` 시그니처를 100% 보존한다.
     - **`run_with_spef`/`run_layout_with_spef`를 만들지 않는다.** S1·S2의 `ViewerOptions`에 `pub spef: Option<SpefSummary>` 1필드만 추가하고 `run_with_options`/`run_layout_with_options`가 `if let Some(spef) = options.spef { app.set_spef(spef); }`를 호출하도록 연결한다.
   - **상태, 통합 `overlay_gen` 캐시 무효화 & 재적용 (`src/tui/app.rs`)**:
     - `App`에 `pub spef: Option<SpefSummary>`, `pub show_rc_heatmap: bool`, `pub fn set_spef(&mut self, spef: SpefSummary)` 추가.
     - `set_spef`: `self.spef = Some(spef)`, `self.show_rc_heatmap = true`, **`self.bump_overlay()`** 호출 후 현재 스키매틱/레이아웃 활성 장면에 즉시 오버레이 적용(`touch`/`requery`). `QueryKey`·`InspectorKey`에 별도 필드를 추가하지 않고 S2의 `overlay_gen`을 그대로 재사용한다.
     - **모든 장면 재구성 지점에서 활성 오버레이 재적용**: `show_module`(뷰 전환/드릴다운/상위 이동), `requery`(물리 뷰포트), `export`(`e` 키 SVG 저장 — Split이면 `xprobe.as_ref()` 전달해 화면과 일치), `reload`(`--watch` 리로드 시 이름 기반 재매칭, RTL ID 미보관), S1 PG 토글, S2 STA 경로/클럭 토글(`t`/`{`/`}`/`x`) 뒤 `Phys → RC → ClockTree → TimingPath` 순서를 유지한다.
     - **`w` 토글 시 Inspector 스크롤 유지 (`src/tui/inspector.rs`)**: `inspector_lines`는 `overlay_gen` 변화로 캐시를 재계산하되, `(self.selected, self.path, self.layout.overview_gen)`이 동일하면 `self.inspector_scroll.at`을 `0`으로 초기화하지 않고 유지한다(수치가 계속 보인 채 스크롤 위치 보존; 렌더링 시 `fit()`이 범위 클램프).
   - **키바인딩, 숫자키 위임 & 가시 배선 동기화 (`src/tui/input.rs`)**:
     - `KeyCode::Char('w') if self.spef.is_some() => self.toggle_rc_heatmap()` (SPEF 미로드 시 무동작; 검색 입력·키 반복 유지).
     - **`1`–`9` 숫자키(`toggle_layer`)**: 스키매틱 팬에서 `self.pane(right).scene.layers.get(index)`의 **실제 `LayerId`**를 먼저 검사해 `LayerId::PARASITIC_RC`이면 `self.toggle_rc_heatmap()`으로 위임한다(STA 유무에 따라 인덱스가 달라져도 배지·양쪽 팬이 절대 어긋나지 않음). **`phys.layers`에는 `PARASITIC_RC`를 절대 넣지 않는다.**
     - 스키매틱에서 `2`(`Buses`, index 1) 또는 `3`(`Wires`, index 2)를 토글할 때 `self.show_rc_heatmap`이 켜져 있으면 스키매틱 RC 오버레이를 즉시 재동기화해 숨긴 배선의 유령 RC를 제거한다.
   - **Inspector, 상단 배지, 범례 & 도움말 (`src/tui/{inspector,view,modals}.rs`)**:
     - `inspector.rs`:
       - 선택 넷(`Net`, `Port`, **`PhysicalNet` 조기 반환 경로 포함**): `Cap (fF)`, `ΣR (Ω — *RES 미기재 시 0 Ω 표기)`, **`배선 0.5ΣR·C 근사` (`elmore_ps`)**, `Rank (%)` 표시(버스 대표 비트 매칭 시 비트명 병기). 하위 모듈에서는 `App.path` 인스턴스명 + `spef.divider`로 접두어 구성, Split에서 상위 넷을 클릭한 경우 선택된 `DesignRef`의 `mod_id` 기준으로 접두어 결정.
       - 미선택 Overview(`Module` 및 **단독 레이아웃 `chip_lines` 조기 반환 경로 포함**): 추출 넷 수 및 상위 3개 핫넷 요약 표시.
     - `view.rs`: 상단바 `[RC: ON]`/`[RC: OFF]` 배지(SPEF 로드 시), 상태줄 범례 **`w:RC`를 긴 기본 범례 앞쪽에 배치**(좁은 터미널 잘림 방지, SPEF 로드 및 비-P&R 뷰에서 표시).
     - `modals.rs`: `HELP` 배열의 기존 표면/미니맵 항목 뒤·마지막 검색 행 앞에 `("w", "Toggle SPEF parasitic RC heatmap")` 1행 추가(S1·S2 병합본 배열 길이에 +1 갱신).

6. **Wave S3.2 CLI 배선 (`src/main.rs`)**:
   - `PdkArgs::layer_stack`을 `PdkStack::from_toml_file` → `PdkStack::from_layer_map_file`로 교체하고 `--layer-map` 도움말을 `.toml/.tf/.map`으로 갱신(`layout`·`flow`·`export` 자동 전파).
   - `ViewArgs`, `LayoutArgs`, `Command::Export`에 `#[arg(long, value_name = "FILE")] spef: Option<PathBuf>` 추가(`LoadConfig`에 넣지 않아 `pnr` 미노출).
   - `open()`의 **단일 물리 파일 조기 반환 분기**와 **RTL 분기**, `open_layout()`의 **단독·Split 양쪽** 모두 `ViewerOptions { spef, .. }`로 전달한다(S1 `show_pg`, S2 `sta`와 함께 단일 옵션 구조체 전달).
   - `Command::Export`: `def_out` 판정 직후(`File::create` 이전!) `--spef` + `--mode pnr` 또는 `--spef` + `-o *.def` 조합을 거부하고, 유효한 조합에서는 **출력 파일 열기 전에 `load_spef`까지 먼저 검증·완료**해 잘못된 SPEF라도 기존 `.svg`/`.def` 파일을 손상시키지 않는다. Schematic·Layout SVG Export에서 각각 `apply_schematic_rc_overlay` / `apply_layout_rc_overlay` 호출 후 `write_svg`.

### 2.2 3단계 실행 흐름, 병렬 테스트 경계 & 워커 위생 규칙

> **워커 위생 규칙 (전 트랙 필수)**: 작업 디렉터리·테스트 임시 경로·빌드 산출물을 막론하고 **`rm -rf` 명령을 절대 실행하지 않는다.** 테스트 임시 파일은 `std::env::temp_dir()`의 고유 경로 또는 `tempfile` 패턴으로 만들고 필요 시 개별 파일만 제거한다.

```text
[S3.0 인터페이스 동결 (main, Orchestrator)]
  - src/scene.rs: LayerId::PARASITIC_RC = LayerId(7), is_overlay() -> matches!(self.0, 5 | 6 | 7)
  - src/phys/pdk.rs: LayerSpec, from_specs(무 strict_aliases), from_toml->from_specs,
                     auto_color, resolve_def_with_default(resolve_def 실호출), from_layer_map_file
  - src/phys/mod.rs: pub mod spef; pub mod techmap; + pub use
  - src/phys/spef.rs (공개 타입/lookup/from_nets/top_nets/rc_heat_color + 확정 시그니처 스텁)
  - src/phys/techmap.rs (컴파일 스텁)
  - 게이트(fmt/clippy --all-targets -- -D warnings/test) 통과 후 4개 병렬 브랜치 분기
        │
        ├──▶ [Wave S3.1 / Track S3-A] feat/s3-techmap
        │      독립 테스트: mini_pdk.{tf,map} + sample_chip.gds(5페어 이름·색) + 기존 alu_sky130.def
        ├──▶ [Wave S3.1 / Track S3-B] feat/s3-spef
        │      독립 테스트: alu.spef + 02_alu_hier.v + 기존 alu_sky130.def 실제 도형/열색/SVG 그룹 검증
        ├──▶ [Wave S3.1 / Track S3-C] feat/s3-def58
        │      독립 테스트: alu_icc2.def + 인라인 LEF SITE/DEF + 기존 40개 회귀 테스트 무변경 통과
        └──▶ [Wave S3.1 / Track S3-D] feat/s3-tui-rc
               독립 테스트: SpefSummary::from_nets 기반 상태/배지/1-9 위임/Inspector(조기반환·스크롤)/도움말
        │
        ▼ (4개 브랜치 main 순차 병합 + cargo test 통과)
[Wave S3.2 CLI 배선 & 통합 E2E 게이트 (main, Orchestrator)]
  - src/main.rs: --spef 3곳 + ViewerOptions 전달 + Export 사전 검증/오버레이 + PdkArgs::layer_stack 교체
  - tests/s3_e2e.rs: 실제 4파일(alu_icc2.def + alu_sky130.lef + mini_pdk.{tf,map} + 02_alu_hier.v + alu.spef)
                     통합 Split TUI 양쪽 팬 w 토글·2/3 재동기화·Dark SVG <g id="layer-parasiticrc"> 실선/실면 검증·거부 케이스
  - 최종 게이트: cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test && cargo bench --no-run
```

### 2.3 파일 소유권 표 (Zero Overlap Matrix)

| 단계 / 트랙 | 독점 소유 파일 (수정·생성) | 타 트랙과 중복 |
|---|---|---|
| **S3.0** (`main`, 선행) | `src/scene.rs`, `src/phys/pdk.rs`, `src/phys/mod.rs`, `src/phys/spef.rs`*(초기 헤더)*, `src/phys/techmap.rs`*(초기 스텁)* | Wave S3.1 분기 전 완료 |
| **Track S3-A** (`feat/s3-techmap`) | `src/phys/techmap.rs`, `fixtures/synopsys/mini_pdk.tf`, `fixtures/synopsys/mini_pdk.map`, `tests/techmap_integration.rs` | **∅** |
| **Track S3-B** (`feat/s3-spef`) | `src/phys/spef.rs`, `fixtures/synopsys/alu.spef`, `tests/spef_integration.rs` | **∅** |
| **Track S3-C** (`feat/s3-def58`) | `src/phys/def_lef.rs`, `src/phys/cross_probe.rs`, `fixtures/synopsys/alu_icc2.def`, `tests/def_icc2.rs` | **∅** |
| **Track S3-D** (`feat/s3-tui-rc`) | `src/tui/mod.rs`, `src/tui/app.rs`, `src/tui/input.rs`, `src/tui/inspector.rs`, `src/tui/modals.rs`, `src/tui/view.rs`, `tests/tui_spef_rc.rs` | **∅** |
| **Wave S3.2** (`main`, 통합) | `src/main.rs`, `tests/s3_e2e.rs` | Wave S3.1 전량 병합 후 수행 |

---

## 3. 학습용 픽스처 설계 (`fixtures/synopsys/*` + `alu_sky130.lef` 공용)

모든 픽스처는 `fixtures/verilog/02_alu_hier.v` (`alu_top`: 인스턴스 `u_dec`, `u_rf`, `u_alu`; 포트 `clk`, `instr`, `result_out`, `zero_flag`; 내부 넷 `alu_op`, `rs1`, `rs2`, `rd`, `reg_we`, `op_a`, `op_b`, `alu_result`) 및 S1·S2·S4 픽스처와 정합한다. LEF는 기존 **`fixtures/layout/alu_sky130.lef`**를 공용으로 재사용해 `fixtures/synopsys/` 전체를 12파일로 유지한다.

- **`fixtures/synopsys/mini_pdk.tf`**: 숫자·이름 `Color` 블록 + `sample_chip.gds` **5개 페어 전부**(`65/20 diff`, `66/20 poly`, `68/20 met1`, `68/44 via`, `69/20 met2`) + `prBoundary`, `li1`, `via2`, `met3`, `via3`, `met4` 정의(`maskName = "metal1"` 등 및 DRC `pitch`/`minWidth` 포함; `layerNumber == stream` 번호, `dataType` 생략 시 `0` 규칙 준수, 이름·색상 검증 통과).
- **`fixtures/synopsys/mini_pdk.map`**: 동일 스택의 Milkyway `D/T/A MW_Layer[:dt] StreamLayer[:dt]` 매핑 — `sample_chip.gds` **5개 페어 전부**(`diff 65:20`, `poly 66:20`, `met1 68:20`, `via 68:44`, `met2 69:20`)에 더해 `met1:pin 68:16`·`met1:label 68:5`(동일 `met1` `LayerId` 병합) 및 `li1`/`via2`/`met3`/`via3`/`met4` 포함.
- **`fixtures/synopsys/alu.spef`**: `*DESIGN "alu_top"`, `*DIVIDER /`, `*DELIMITER :`, `*BUS_DELIMITER []`, **`*C_UNIT 1 PF`**, **`*R_UNIT 1 KOHM`**, `*NAME_MAP`, `alu_top` 주요 넷(`clk`, `instr[0]`, `alu_op[0]`, `rs1[0]`, `rs2[0]`, `rd[0]`, `reg_we`, `op_a[0]`, `op_b[0]`, `alu_result[0]`, `result_out[0]`, `zero_flag`)의 `*D_NET` (`*CONN` + `*CAP` 결합 커패시턴스 + `*RES` 세그먼트 저항, 주석·삼중값 예시 포함). 짧은 로컬 배선(`rs1[0]`, `zero_flag`: ~8 fF / ~18 Ω / <0.1 ps)과 긴 우회 피드백 배선(`alu_result[0]`: `0.185 PF = 185 fF`, `*RES` `0.56 + 0.56 = 1.12 KOHM = 1120 Ω` → **`103.6 ps`**, `rank_pct = 100.0`)의 명확한 대비 제공.
- **`fixtures/synopsys/alu_icc2.def`**: `alu_top` 기반 DEF 5.8 (`--lef fixtures/layout/alu_sky130.lef`와 함께 실행) — 교대 방향(`N`/`FS`) `ROW` 6행, `VIAS`(`+ RECT` 커스텀 `VIA12_CUSTOM` + `+ VIARULE` 2×2 PG 비아 `VIA34_PG`), `BLOCKAGES`(`PLACEMENT` 채널 다중 `RECT` + `LAYER met2` 라우팅 블록키지), `SPECIALNETS` `VDD`/`VSS`(`+ SHAPE STRIPE` `(x y 0)` 2.4 μm 수직 스트라이프 + `+ SHAPE FOLLOWPIN` 0.48 μm 레일 + `VIA34_PG` 배열), `COMPONENTS`·`PINS`·`NETS`(원문 키 일관 이스케이프 `alu_result\[0\]`, 상위 소유자 매칭 `u_alu/u_add\/0`, 서브모듈 버스 매칭 `u_alu/y\[0\]` 포함).

---

## 4. 가드·과설계 감사 (Added Guards & Left Out)

### Added Guards

| Guard | What the user does, in ordinary use, that reaches it | User sees |
|---|---|---|
| `--layer-map` 확장자 분기 (`pdk.rs::from_layer_map_file`) | `.toml`/`.tf`/`.map` 외 파일(예: `.json`)을 `--layer-map`에 전달 | 지원 확장자(`.toml`, `.tf`, `.map`) 안내와 함께 실패 (직접 `from_toml_file` API는 확장자 제한 없음 유지) |
| 빈/손상/충돌 `.tf`·`.map` 검사 (`techmap.rs`, `pdk.rs`) | 레이어 0개, 잘못된 `D/T/A`·숫자 행, 타 층 동일 이름/GDS 페어 전달 | 경로·줄 번호 또는 충돌 두 층 이름을 명시해 실패 (스택 생성 후 중복 재검증 없음) |
| `.tf` 본명 우선 `maskName` & `auto_color` (`techmap.rs`) | drawing/pin이 동일 `maskName`을 공유하거나 색/`layerNumber`가 빠진 `.tf` 로드 | 본명 우선 확보 후 남는 `maskName`만 최초 층에 배정; 가짜 `0/0` 미생성; 미정의 색은 `auto_color`로 안정 표시 (16색 할당량·`strict_aliases` 생략) |
| SPEF 문법·단위·빈 요약 검사 (`spef.rs`) | 미정의 `*N` 넷 참조, 잘린 `*RES`, 누락 `*END`, 미지원 단위, `*D_NET` 0건 파일 전달 | 줄 번호·원인과 함께 실패; 선택 `*RES` 부재 시 `0 Ω`으로 처리하며 측정 저항으로 과장하지 않음 |
| `export` 비적용/손상 `--spef` 사전 거부 (`main.rs`) | `export ... --mode pnr --spef` / `-o *.def --spef` 또는 손상 SPEF로 기존 파일에 저장 시도 | `File::create` 전에 검증·로드를 완료해 기존 `.svg`/`.def` 보존 및 신규 파일 미생성 후 평문 오류 |
| `DEF` 미정의 비아 / `SITE` 미제공 폴백 (`def_lef.rs`) | `VIAS`에 없는 표준 비아 또는 `--lef`/`SITE` 없이 `ROW` 포함 DEF 열기 | 미정의 비아는 기존 `Via` 마커, `ROW`는 인접 피치(단일 행 `1.0 μm`) 가이드; 새 층은 도형이 있을 때만 등록 |
| SPEF 미로드 시 `w` 무시 & 스크롤 보존 (`tui/*`) | `--spef` 없이 `w` 입력, 또는 SPEF 로드 상태에서 `w`로 히트맵만 숨김 | 미로드 시 무동작·배지 없음; 끄면 캔버스 열색만 사라지고 Inspector 수치와 스크롤 위치 유지 |

### Left Out, and the Result
- **상세 `*CAP` 결합 행렬 파싱 및 전체 RC 트리 정밀 Elmore 솔버(AWE/Penfield-Rubinstein)**: 상세 `*CAP`/`*RES` 행 수에 비례하는 배열 없이 스트리밍 파싱한다. Inspector는 `*D_NET` 총 C·합산 `*RES`와 **`배선 0.5ΣR·C 근사`** 및 백분위 순위를 표시한다.
- **멀티 코너 `--spef-corner` 선택 및 `*R_NET` 축약 모델**: `min:typ:max` 삼중값은 가운데 `typ`을 사용하며 `*R_NET`은 건너뛴다.
- **`.tf` DRC 규칙 테이블·`Stipple`·`ContactCode` 파싱 및 `.tf`+`.map` 동시 병합**: 단일 `--layer-map <FILE>`에서 선택한 파일의 표시/매핑 정보만 읽으며, 별도 `--tf`/`--mw-map` 플래그와 자동 병합은 생략한다.
- **조합별 TUI 시작 래퍼(`run_with_spef`/`run_layout_with_spef`), 원본 장면 사본, 별도 로딩 상태**: S1–S4 공용 `ViewerOptions`와 `overlay_gen`을 공유하고, 조회 색인은 정렬된 `nets`의 `usize`만 참조한다.
- **DEF 5.8 `TRACKS`/`GCELLGRID`/`REGIONS`/`GROUPS`/`FILLS`/`SCANCHAINS`**: S3는 바닥 구조 학습 핵심(`ROW`, `BLOCKAGES`, `VIAS`, `SPECIALNETS` PG 스트라이프/`FOLLOWPIN`)만 렌더링한다.
- **`--watch` 중 SPEF 파일 재감시 / `flow` 자동 SPEF 탐색 / 인터랙티브 RC 임계값 슬라이더**: RTL 리로드 시 기존 `SpefSummary`를 이름 기반으로 재매칭하고, `w` 단일 토글과 4단 고정 열색상 팔레트만 제공한다.

---

## 5. 트랙별 워커 Brief

### Brief S3.0 — Orchestrator (`main`, Wave S3.1 분기 전 선행 1커밋)
```text
Goal: Freeze the S3 shared contract on `main` with zero `dead_code` warnings under `-D warnings`: `LayerId::PARASITIC_RC = LayerId(7)` + `is_overlay` extension, `PdkStack` shared builder/extension dispatch wired into existing methods, and frozen `phys::spef` / `phys::techmap` contract headers.
Size: core about 150 lines; stop and report if new/rewritten product code reaches 450 lines
Don't: states, receipts or flags for re-runnable actions; limits the request did not set; checks the acceptance criteria did not ask for; add `#[allow(dead_code)]` or `strict_aliases`; alter `PdkStack::from_toml_file` behavior or any existing `LayerId` value; touch `src/tui/*`, `src/main.rs`, or `src/phys/def_lef.rs`; NEVER run `rm -rf`
Done when:
  - `src/scene.rs` defines `pub const PARASITIC_RC: LayerId = LayerId(7);` and updates `LayerId::is_overlay()` to `matches!(self.0, 5 | 6 | 7)` without altering `is_pnr`/`is_physical`/`is_layout` or `default_schematic_layers`/`default_pnr_layers`.
  - `src/phys/pdk.rs` adds `pub(crate) struct LayerSpec`, `PdkStack::from_specs(specs, preset)` (called right away by `from_toml`, preserving TOML's empty-list and per-layer GDS checks), `pub(crate) fn auto_color`, `pub(crate) fn resolve_def_with_default` (called right away by `resolve_def`'s miss path), and `pub fn from_layer_map_file(path: &Path) -> Result<Self>` dispatching `.toml`/`.tf`/`.map` (case-insensitive).
  - `src/phys/mod.rs` exports `pub mod spef; pub mod techmap;` and `pub use spef::{NetParasitics, SpefSummary, load_spef};`.
  - `src/phys/spef.rs` defines `NetParasitics` (`net_name`, `total_cap_ff`, `total_res_ohm`, `elmore_ps`, `rank_pct`), `SpefSummary` (`design`, `divider`, `bus_delimiters`, `nets`, `from_nets`, `lookup` [exact -> bus worst-bit -> stripped-bit exact `by_name` only], `top_nets`, using `usize` indices), `rc_heat_color(rank_pct: f32) -> Rgba`, and compiling stubs with exact frozen signatures: `parse_spef(impl BufRead)`, `load_spef(&Path)`, `apply_schematic_rc_overlay(&mut Scene, &Design, ModuleId, &str, &SpefSummary)`, `apply_layout_rc_overlay(&mut Scene, &PhysicalLayout, Option<&CrossProbeMap>, &SpefSummary)`, `strip_rc_overlay(&mut Scene)`.
  - `src/phys/techmap.rs` defines compiling stubs for `from_tf`, `from_tf_file`, `from_map`, `from_map_file`.
  - `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` pass cleanly.
Objections: one section in the report, with file:line evidence
```

### Brief S3-A — Track S3-A (`feat/s3-techmap`, Synopsys `.tf` & Milkyway `.map`)
```text
Goal: Implement Synopsys `.tf` Tech File and Milkyway `.map` parsers in `src/phys/techmap.rs` producing `PdkStack`, plus learning fixtures `fixtures/synopsys/mini_pdk.{tf,map}` (covering all 5 `sample_chip.gds` pairs) and integration tests.
Size: core about 230 lines (excluding tests and fixtures); stop and report if new/rewritten product code reaches 690 lines
Don't: states, receipts or flags for re-runnable actions; limits the request did not set; checks the acceptance criteria did not ask for; fabricate fake `(0, 0)` GDS pairs when `layerNumber` is absent; add a 16-color quota; parse DRC/stipple tables; touch `src/phys/pdk.rs`, `src/phys/mod.rs`, `src/main.rs`, or any file outside Track S3-A ownership; NEVER run `rm -rf`
Done when:
  - `from_tf` / `from_tf_file` parse `Color` blocks (numeric ID and named references mapping to the exact same RGB) and `Layer "NAME"` (`/* ... */` & `//` comments, optional `;`, nested `{...}` skipping, omitted `dataType` = 0, no fake `0/0` when `layerNumber` omitted, `auto_color` fallback). Primary layer names are claimed first so an earlier layer's `maskName` never hijacks a later layer's primary name; duplicate `maskName` across drawing/pin stays non-fatal.
  - `from_map` / `from_map_file` parse Milkyway `D/T/A MW_Layer[:dt] StreamLayer[:dt]` (and space-separated datatype), grouping stream pairs per base `MW_Layer` (keeping numeric MW names literal), rejecting cross-layer `(stream, dt)` collisions naming both layers, and assigning deterministic z-order and `auto_color`-backed colors.
  - Empty/malformed `.tf`/`.map` return actionable errors with line/cause; `PdkStack::from_layer_map_file` works end-to-end on `.toml`, `.tf`, and `.map`.
  - BOTH `fixtures/synopsys/mini_pdk.tf` and `fixtures/synopsys/mini_pdk.map` define all 5 `sample_chip.gds` pairs (`65/20 diff`, `66/20 poly`, `68/20 met1`, `68/44 via`, `69/20 met2`) plus `alu_sky130.lef` layers, and `mini_pdk.map` maps extra `68/16` and `68/5` to `met1`.
  - `tests/techmap_integration.rs` verifies all 5 `sample_chip.gds` layers by exact name & color (no silent `L65/20`), `68/16` & `68/5` -> `met1` ID match, `load_def_with_stack` on existing `fixtures/layout/alu_sky130.def`, numeric & named `Color` equivalence, primary-name-first `maskName` handling, cross-layer `.map` collision error, and invalid inputs.
  - `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` pass.
Objections: one section in the report, with file:line evidence
```

### Brief S3-B — Track S3-B (`feat/s3-spef`, Streaming StarRC SPEF & RC Overlay)
```text
Goal: Implement the comment-aware multi-line streaming IEEE 1481 SPEF parser and overflow-safe `LayerId::PARASITIC_RC` heatmap overlay for Schematic and Physical Layout scenes in `src/phys/spef.rs`, plus `fixtures/synopsys/alu.spef` and integration tests.
Size: core about 310 lines (excluding tests and fixtures); stop and report if new/rewritten product code reaches 930 lines
Don't: states, receipts or flags for re-runnable actions; limits the request did not set; checks the acceptance criteria did not ask for; use a naive "last token on line" rule for `*RES`; allocate arrays proportional to detailed `*CAP`/`*RES` line counts; put `Some(...)` in `design_ref` on overlay items; fall back from a missing bit to a sibling bit in `lookup`; touch `src/scene.rs`, `src/tui/*`, `src/main.rs`, or any file outside Track S3-B ownership; NEVER run `rm -rf`
Done when:
  - `parse_spef(impl BufRead)` / `load_spef(&Path)` reuse a line buffer with a streaming comment-aware (`//`, `/* ... */` outside quotes/escapes) multi-line tokenizer: `*DESIGN`, `*DIVIDER`, `*DELIMITER`, `*BUS_DELIMITER` (escaped separators not split), `*C_UNIT` (FF/PF standard + NF/UF/F ext -> fF), `*R_UNIT` (OHM/KOHM standard + MOHM=1e6 ext -> Ohm), section-scoped `*NAME_MAP` (never confusing `*7:1` nodes), `*D_NET <net> <total_cap>` (applying unit multiplier & triplet `typ` without re-summing `*CAP`), structured `*RES <id> <n1> <n2> <val>` (ignoring optional `*SC`), clean skipping of `*CONN`/`*CAP`/`*INDUC`/`*R_NET`, finalizing on `*END`, and line+cause errors on undefined `*N` net refs, truncated records, missing `*END`, bad units, or 0 `*D_NET`.
  - `elmore_ps = 0.5 * total_res_ohm * total_cap_ff * 1e-3` and `rank_pct` (`100.0` for `N == 1`, else `100.0 * (N - 1 - i) / (N - 1)` after `(elmore_ps desc, cap desc, name asc)` sort); `lookup` resolves exact -> bus worst-bit -> stripped-bit exact `by_name` only.
  - `apply_schematic_rc_overlay` strips first, clones ONLY `Polyline` items from currently visible `Wires`/`Buses`, uses layer `"ParasiticRC"` (`z = 45`, `design_ref: None`); `apply_layout_rc_overlay` strips first, uses `phys.net(id)` (sparse-ID safe), resolves `PhysicalNet` via `xprobe.resolve` -> `rtl_to_phys` when `xprobe.is_some()` (Split `e` consistency) or directly when `None`, computes `max_base_z` over `!l.id.is_overlay()` ONLY with `saturating_add(10)`, and emits `"ParasiticRC"` (`opacity = 210`, `design_ref: None`).
  - `fixtures/synopsys/alu.spef` (`*C_UNIT 1 PF`, `*R_UNIT 1 KOHM`, `alu_result[0]` = `0.185 PF` / `1.12 KOHM` -> `185 fF` / `1120 Ω` / `103.6 ps`) matches `alu_top`, and `tests/spef_integration.rs` verifies unit/triplet math (`1 PF`/`1 KOHM` == `1 FF`/`1 OHM`), inline/block comments & multi-line `*RES`, large synthetic `*CAP` streaming, missing-bit non-fallback, overflow-safe `i32::MAX` z-order, Schematic + Layout + Split overlays on `02_alu_hier.v` & existing `alu_sky130.def`, `hit_test` stability, and Dark-theme SVG `<g id="layer-parasiticrc">` containing real `<polyline>`/`<rect>` primitives with heat hex colors.
  - `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` pass.
Objections: one section in the report, with file:line evidence
```

### Brief S3-C — Track S3-C (`feat/s3-def58`, ICC2/FC DEF 5.8 Extensions)
```text
Goal: Extend `src/phys/def_lef.rs` and `src/phys/cross_probe.rs` with ICC2/FC DEF 5.8 `VIAS`, `BLOCKAGES`, `ROW` (+ LEF `SITE`), per-endpoint `SPECIALNETS` `(x y ext)` / `STRIPE` / `FOLLOWPIN`, and clean DEF escape handling, plus `fixtures/synopsys/alu_icc2.def` and tests.
Size: core about 290 lines (excluding tests and fixtures); stop and report if new/rewritten product code reaches 870 lines
Don't: states, receipts or flags for re-runnable actions; limits the request did not set; checks the acceptance criteria did not ask for; weaken or modify any of the 40 existing regression tests (`tests/phys_def_xprobe.rs`, `tests/pnr_def_bridge.rs`, `tests/phase4_integration.rs`); unescape `DefBuilder::net_id` keys or `PhysNetMeta.net_name`/`PhysComponentMeta.inst_name`; create `alu_icc2.lef`; touch `src/phys/pdk.rs`, `src/tui/*`, or `src/main.rs`; NEVER run `rm -rf`
Done when:
  - `VIAS` parses `+ RECT`, `+ POLYGON`, and `+ VIARULE` (`CUTSIZE`, `LAYERS`, `CUTSPACING`, `ENCLOSURE`, `ROWCOL` [`cols`=X, `rows`=Y], `ORIGIN`) and expands placed vias onto real cut/metal PDK layers with `ORIGIN` -> `orientation(orient)` -> placement + `DO` (each shape pushed with `PhysRef::Net` updating net `bbox`; `2x2` = 4 cuts + 2 metals); unused definitions draw nothing; undefined via refs keep `PhysGeom::Via` markers.
  - `BLOCKAGES` consumes multiple `RECT`/`POLYGON` per entry, lazily registering `"placementBlockage"` (`z = 4`, `ref_id: None`) and `"routingBlockage"` (`z = 5`, `ref_id: None`) only when shapes exist.
  - `ROW` parses optional `DO`/`STEP` (not `Stmt::array`), reads LEF `SITE <name> SIZE w BY h` when present or falls back to adjacent row pitch / `1.0` μm guide, lazily registering `"rows"` (`z = 2`, `ref_id: None`).
  - `SPECIALNETS` tracks `(Point, Option<f64>)` within a wire (`*` reuses coords only, reset on `NEW`/new wire): both omitted = half-width (existing compat), one omitted = `0.0`, explicit `0`/positive = exact value; handles reverse/vertical segments and width `0` (via-only).
  - Raw `net_name`/`inst_name`/`net_id` and per-item `MUSTJOIN` are preserved; `cross_probe.rs` splits hierarchy on raw strings via `cuts` first then applies single-pass `pub(crate) fn unescape_def` (`\\` -> `\`) per DEF segment and display label without double-normalizing RTL names (`u_dec\/x` -> `PhysicalCell`, `u_alu/u_add\/0` -> `u_alu`, `u_alu/y\[0\]` -> `alu_core.y`).
  - `fixtures/synopsys/alu_icc2.def` (paired with existing `fixtures/layout/alu_sky130.lef`) demonstrates all 5 extensions on `alu_top`, and `tests/def_icc2.rs` verifies `VIAS` (including asymmetric rotated via), multi-shape `BLOCKAGES`, inline LEF `SITE` + DEF `ROW` (μm/DBU, `N`/`FS`, optional `STEP`), `SPECIALNETS` per-endpoint `ext` (forward/reverse/vertical/width-0), and escapes alongside all 40 unmodified existing tests; `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` pass.
Objections: one section in the report, with file:line evidence
```

### Brief S3-D — Track S3-D (`feat/s3-tui-rc`, TUI SPEF RC Heatmap & Inspector)
```text
Goal: Integrate `SpefSummary` RC heatmap (`w` toggle, `1`–`9` delegation, `ViewerOptions.spef`, `App::set_spef`) and Inspector RC readout into `src/tui/*` using S1/S2's unified `ViewerOptions` and `overlay_gen` without breaking existing or S1/S2 APIs.
Size: core about 195 lines (excluding tests); stop and report if new/rewritten product code reaches 585 lines
Don't: states, receipts or flags for re-runnable actions; limits the request did not set; checks the acceptance criteria did not ask for; add `run_with_spef`/`run_layout_with_spef`; alter S1's 6-field `LoadConfig` or existing `App`/`tui::run*` signatures; add extra fields to `QueryKey`/`InspectorKey` (use S2's `overlay_gen`); insert `PARASITIC_RC` into `phys.layers`; reset Inspector scroll on `w`; touch `src/phys/*` or `src/main.rs`; NEVER run `rm -rf`
Done when:
  - `src/tui/mod.rs` extends `ViewerOptions` with `pub spef: Option<SpefSummary>` and invokes `app.set_spef(spef)` in the unified `run*_with_options` path.
  - `App` holds `pub spef: Option<SpefSummary>` and `pub show_rc_heatmap: bool`, exposes `pub fn set_spef(&mut self, spef: SpefSummary)` (calling `self.bump_overlay()` and refreshing active panes), and re-applies active overlays on `show_module`, `requery`, `export` (`e`, passing `xprobe.as_ref()`), `reload`, PG toggle, and STA path/clock changes.
  - `w` toggles `show_rc_heatmap` when `spef.is_some()` (no-op otherwise); schematic `1`–`9` inspects actual `LayerId` and delegates `LayerId::PARASITIC_RC` to `toggle_rc_heatmap()` (never desyncing badge vs panes); toggling schematic `2`/`3` (Buses/Wires) immediately resyncs RC overlay; `phys.layers` never contains `PARASITIC_RC`.
  - `inspector.rs` displays `Cap`, `ΣR`, `"배선 0.5ΣR·C 근사"`, and `Rank` on `Net`, `Port`, AND `PhysicalNet` (early-return path!), plus extracted net count & top-3 hot nets on `Module` AND lone-layout Chip overview (early-return path!), while preserving `inspector_scroll.at` when `w` toggles and `(selected, path, overview_gen)` is unchanged.
  - `view.rs` shows `[RC: ON]`/`[RC: OFF]` in `top_line` and places `w:RC` early in `status_line` legend before truncation; `modals.rs::HELP` adds `w` right before the final search-on-layout row (updating array length by +1).
  - `tests/tui_spef_rc.rs` (testing independently via `SpefSummary::from_nets`, without needing S3-B overlay shapes) verifies `set_spef`, `w` toggle/no-op, `1`–`9` `LayerId::PARASITIC_RC` delegation, `[RC: ON/OFF]` badge, early `w:RC` legend, Inspector lines (selected `Net`/`Port`/`PhysicalNet`, bus worst-bit, `Module` & Chip overview top-3, scroll preservation on `w`), `HELP` entry, and `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` pass.
Objections: one section in the report, with file:line evidence
```

### Brief Wave S3.2 — Orchestrator (`main`, Wave S3.1 전 트랙 병합 후)
```text
Goal: Wire `--spef <FILE>` (default/schematic, `layout`, `export`) via unified `ViewerOptions` and `PdkStack::from_layer_map_file` (`.toml`/`.tf`/`.map`) in `src/main.rs`, add integrated 4-file CLI & TUI E2E tests in `tests/s3_e2e.rs`, and run the final merge gate.
Size: core about 55 code lines (excluding tests); stop and report if new/rewritten product code reaches 165 lines
Don't: states, receipts or flags for re-runnable actions; limits the request did not set; checks the acceptance criteria did not ask for; add `--spef` to `LoadConfig`; add `--tf`/`--mw-map` flags; truncate `-o` output before rejecting invalid `--spef` combinations or loading `--spef`; disturb S1/S2 CLI flags; NEVER run `rm -rf`
Done when:
  - `PdkArgs::layer_stack` calls `PdkStack::from_layer_map_file` so `--layer-map` accepts `.toml`, `.tf`, and `.map` on `layout`, `flow`, and `export`.
  - `--spef <FILE>` works on default/`schematic` (both single-file layout early return and RTL via `ViewerOptions`), `layout` (both standalone and Split via `ViewerOptions`), and `export` (applying `apply_schematic_rc_overlay` / `apply_layout_rc_overlay` before `write_svg`).
  - `export --mode pnr --spef` (SVG or DEF), `export -o *.def --spef`, and malformed `--spef` all fail plainly BEFORE `File::create`, preserving existing output files and creating no new files.
  - `tests/s3_e2e.rs` verifies `--help` zero-collision across all subcommands, integrated 4-file Split TUI (`alu_icc2.def` + `alu_sky130.lef` + `mini_pdk.tf` + `02_alu_hier.v` + `alu.spef`) where `w` (and `1`–`9` on `PARASITIC_RC`) toggles real `LayerId::PARASITIC_RC` items on BOTH panes + `2`/`3` wire/bus hide resyncs RC + Inspector RC values match `185 fF` / `1120 Ω` / `103.6 ps`, Dark-theme SVG export containing real `<polyline>`/`<rect>` heat colors inside `<g id="layer-parasiticrc">` for both `02_alu_hier.v` and `alu_icc2.def`, `export --layer-map mini_pdk.{tf,map}`, and rejection tests preserving existing `.svg`/`.def` files.
  - `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, and `cargo bench --no-run` all pass.
Objections: one section in the report, with file:line evidence
```

---

## 6. v2.0 개정 이력 (`REVIEW_S3.md` 반영)

| 검수 항목 | v2.0 반영 요약 |
|---|---|
| **#1 통합 진입 경로 & `LoadConfig`** | `run_with_spef`/`run_layout_with_spef` 삭제; S1·S2 통합 `ViewerOptions { pub spef: Option<SpefSummary>, .. }` + `App::set_spef`로 통일; S1의 6필드 `LoadConfig` 보존(`--spef` 미포함). |
| **#2 S3.0 무경고 컴파일 & 테스트 경계** | `from_toml`→`from_specs`, `resolve_def`→`resolve_def_with_default`를 S3.0에서 즉시 실호출(`#[allow(dead_code)]` 0건); 오버레이 시그니처 동결; S3-D(상태/Inspector) · S3-B(`alu_sky130.def` 실도형) · S3.2(4파일 통합 토글) 테스트 분리. |
| **#3 단일 파일 `--layer-map` 계약** | `.toml` 제약 보존, `.tf` 가짜 `0/0` 금지·숫자/이름 `Color` 동치·본명 우선 `maskName`(`strict_aliases` 삭제), `.map` 타 층 페어 충돌 오류·`auto_color` 폴백(16색 할당량 삭제). |
| **#4 `sample_chip.gds` 5페어 완비** | `mini_pdk.tf`·`mini_pdk.map` 양쪽에 `65/20 diff`, `66/20 poly`, `68/20 met1`, `68/44 via`, `69/20 met2` 전부 명시(`.map`은 `68/16`·`68/5`→`met1` 추가) 및 이름·색상 검증. |
| **#5 스트리밍 SPEF 토크나이저** | `*RES` 마지막 토큰 규칙 폐기; 주석(`//`, `/* ... */`)·줄경계 인식 스트리밍 토크나이저, 구조화 4필드 `*RES`(`*SC` 무시), 섹션 한정 `*NAME_MAP`, 구분자 이스케이프, 줄 번호+원인 오류 도입. |
| **#6 메모리 계약·단위 산술·UI 라벨·순위** | 메모리 계약 정확화(상세 `*CAP`/`*RES` 배열 미할당, 정렬 `O(N log N)`), `1 PF × 0.185 = 185 fF` / `1 KOHM × 1.12 = 1120 Ω` → `103.6 ps`·`MOHM = 10⁶ Ω`·`배선 0.5ΣR·C 근사`·`100 × (N−1−i)/(N−1)`(단일=100) 명시. |
| **#7 원문 이름·넷 ID·표시 분리** | `PhysNetMeta.net_name`/`inst_name`/`net_id` 원문 키 및 `MUSTJOIN` 건별 발급 보존; 원문 `cuts` 선분할 후 단일 패스 `unescape_def`(`\\`→`\`); `u_dec\/x`·`u_alu/u_add\/0`·`u_alu/y\[0\]` 계약 고정. |
| **#8 `SPECIALNETS` 끝단별 `ext`** | 양끝 생략=반폭, 한 끝 생략=0, 명시 `0`/양수=정확값; 배선 내 `(Point, Option<f64>)` 추적(`*` 좌표만 재사용, `NEW` 초기화), 역방향·수직·폭 0 비아 전용 처리. |
| **#9 `ROW`/`BLOCKAGES`/`VIAS` 기하·등록** | `ROW` 선택 `DO`/`STEP`+LEF `SITE`(인라인 테스트), `BLOCKAGES` 다중 도형·지연 층 등록(`ref_id: None`), `VIAS` `ROWCOL`(`cols`=X/`rows`=Y)·`ORIGIN`→회전→배치+`DO`·미사용 생략·미정의 마커 유지. |
| **#10 Split/`e` 정합·조회·조기 반환** | `phys.net(id)` 희소 ID 안전, Split `e`의 `PhysicalNet → xprobe.resolve → rtl_to_phys` 통일, GDS 범위 명시, 누락 비트 이웃 폴백 금지, `PhysicalNet`/Chip 조기 반환 Inspector 첨부. |
| **#11 Z-order 오버플로 & 실도형 SVG** | `LayerId::is_overlay` → `5\|6\|7`, 비오버레이 층만 `max_base_z.saturating_add(10)`(`Phys→RC→Clock→Timing→DRC`), `design_ref: None`, Dark SVG `<g id="layer-parasiticrc">` 내 실선/실면+열색 검증. |
| **#12 `overlay_gen` 캐시 무효화 & 스크롤** | S2 통합 `bump_overlay()` 재사용, PG/STA/드릴다운/리로드 재적용, `w` 토글 시 Inspector 스크롤 유지. |
| **#13 숫자키 위임·가시 배선·범례·도움말** | 스키매틱 `1`–`9`의 `LayerId::PARASITIC_RC` → `w` 위임, `phys.layers` 무오염, 가시 `Wires`/`Buses`만 복제+`2`/`3` 재동기화, `w:RC` 범례 앞쪽 배치, `HELP` 길이 갱신. |
| **교차 정렬 & 워커 위생** | `fixtures/layout/alu_sky130.lef` 공용 재사용(`fixtures/synopsys/` 12파일 유지), 규모 예산 현실화(합계 1,230줄), 전 트랙 **`rm -rf` 금지** 규칙 추가. |
