# `sililand` Phase E 상세 구현 계획서 (v2.0): 루트 패키지 워크스페이스 & 공용 크레이트 분해

```text
Goal: `sililand`를 `crates/*` 루트 패키지 Cargo 워크스페이스(Edition 2024, `sililand-*` 잠정 네이밍)로 분해해 STA용 핵심 헤드리스 크레이트 5종(`core`, `liberty`, `netlist`, `spef`, `timing`)과 공용 3종(`scene`, `vcd`, `phys`)을 독립 조합 가능하게 만들고, 기존 `sililand` 바이너리·파사드 동작을 유지한다.
Size (순수 코드 이동·`git mv`·자동 생성 lockfile·테스트 제외, 신규/수정 글루·매니페스트·가드 기준):
  - Stage 0 (단일 크레이트 내 경계 정리): core ~180줄 (3x 중단선 540줄; 별도 테스트 수정 ~45–75줄)
  - Stage 1A (워크스페이스 전환 + `sililand-core` / `sililand-scene` + CI/스크립트): core ~150줄 (3x 중단선 450줄)
  - Stage 1B (L1 6개 크레이트 추출 + 루트 파사드 + feature 게이트): core ~300줄 (3x 중단선 900줄; 별도 테스트·경로 수정 ~25–45줄)
Don't:
  - 신규 외부 Cargo 의존성 추가 금지 (`176c144:Cargo.lock` 대비 `source`가 있는 외부 패키지 `(name, version, source, checksum)` 집합 차이 0건; 허용 diff는 루트 `sililand` 의존 목록 변경(`thiserror`·`sv-parser`·`toml` 제거, 멤버 8개 추가)과 신규 워크스페이스 멤버 8개 엔트리 추가뿐)
  - `0.8.0` 버전 인상 금지 (전 패키지 `0.7.0` 유지; 릴리스 커밋은 별도)
  - `unsafe` 코드 금지 (`[workspace.lints.rust] unsafe_code = "forbid"`)
  - Stage 2 대상(`render`, `export`, `sim`, `pnr`, `flow`, `schematic`, `lab`, `tui`, `bitefoundry-media` 수렴, `bitefoundry-eda` 별도 저장소 이관, `anyhow` → `thiserror` 전환, `%TEMP%` 테스트 27개 정리, 미사용 `[profile.ci]`) 구현 금지 (§5 Left Out)
  - 요구되지 않은 feature 플래그 추가 금지 (`sililand-core`의 `gzip`, `sililand-phys`의 `toml`/`serde` 금지 — 허용 feature는 §2의 3개뿐)
  - `PhysicalLayout::{query_viewport, query_viewport_into, overview_scene, export_scene, build_die_map}` / `DrcReport::append_to_scene` / `die_blend` 시그니처 변경 금지
  - 런타임 로직·사용자 에러 메시지에 `sililand-*` 크레이트명 하드코딩 금지 (추후 `silista-*` 등 개명 비용 최소화)
  - 재실행 가능한 로컬 작업에 영수증·락·임시파일-rename·새 상태 enum 추가 금지
  - `git status` clean 판정 시 미추적 계획서·검수서(`docs/PHASE_E_*`, `docs/REVIEW_E_*`)를 임의로 삭제하거나 구현 커밋에 일괄 스테이징 금지 (문서 커밋과 분리)
  - `git push`, `rm -rf`, `crates.io` 퍼블리시 금지
Done when:
  - Stage 0 → 1A → 1B 각 커밋이 개별 빌드되며, 최종 커밋 후 §4의 모든 명령이 exit 0으로 통과 (`fmt`, `--workspace` `clippy`/`test`/`bench`, `build --release -p sililand`, 8개 크레이트 단독 `check`·`test` 및 `netlist` 4조합 · `timing` 2조합의 `check`·`test` 전부)
  - `cargo tree` 두 검사 명령이 모두 exit 0이고 금지 의존성 매치가 0건
  - `176c144:Cargo.lock` 대비 외부 패키지 `(name, version, source, checksum)` 차이 0건
  - `node scripts/sync-version.mjs --check` 및 `node --test scripts/npm.test.mjs` 통과, 커밋 후 `cargo package --locked --list -p sililand`에서 `docs/{SPEC,PLAN,PHASE,REVIEW_}*` 0건, `die_map_perf` 릴리스 중앙값 `< 8.0 ms` 유지, `size_of` 불변식 7종(+ `BvhNode` 28 B) 유지
  - `crates/*` 8개 + 루트 `sililand` = 9개 패키지, 구현 커밋 후 작업 트리 clean
Objections: 본 문서 §5(Added guards / Left out, and the result / For the owner) 및 §6(Codex 검수 반영 추적표 FE01–FE10, RE01–RE04) 참조
```

---

## 1. 기준선 · 확정 결정 · 네이밍 정책

- **기준 커밋**: `main @ 176c144` (`v0.7.0`, `rustc 1.99.1`, `cargo 1.99.1`, Rust Edition 2024, `unsafe_code = "forbid"`, MIT).
- **기존 테스트 기준선**: `src/` 91파일 / 50,531줄, `tests/*.rs` 73개 + `benches/sililand_bench.rs` 1개 = 74개 대상(공용 `tests/common/gds_gen.rs` 별도). Windows debug 기준 `76개 스위트, 902 passed / 0 failed / 16 ignored`.
- **확정 결정 (2026-12-16)**:
  1. **배치 위치**: `sililand` 내부의 **루트 패키지 Cargo 워크스페이스**(`Cargo.toml`에 `[workspace]` + `[package] name = "sililand"`, 하위 `crates/*`). 향후 신규 STA 저장소(예: `silista`)는 `git = "https://github.com/BiteFoundry/sililand", tag = "v..."` 또는 로컬 `path`로 소비한다.
  2. **Edition & 네이밍**: Rust **Edition `2024`** 유지, 크레이트 접두사는 일단 **`sililand-*`**로 유보(추후 `silista` 등으로 개명 가능).
     - 모든 내부 크레이트 의존성은 `crates/*/Cargo.toml`에서 `{ workspace = true }`만 참조하고, 경로·버전은 루트 `[workspace.dependencies]` 한 곳에만 적는다.
     - 사용자 노출 에러·도움말·진단 문자열에는 크레이트명을 적지 않는다(예: ``enable `sv-parser` for RTL``).
  3. **`sililand-spef` 분리**: 향후 STA용 전체 RC 트리 파서로 확장하므로 `sililand-timing`과 별도 크레이트로 둔다.
- **8개 라이브러리 크레이트 채택 이유 (`sililand-scene` 포함)**:
  - 조사 단계의 7개 헤드리스 크레이트에 **`sililand-scene`**(외부 직접 의존성 `smol_str` 1개)을 둔다.
  - `PhysicalLayout::{query_viewport, query_viewport_into, overview_scene, export_scene}`(`src/phys/hier.rs:40–150`)와 `DrcReport::append_to_scene`(`src/phys/drc.rs:61`)가 `tests/`·`benches/`·`src/` 전반에서 **120곳** 호출된다. Rust 고아 규칙(E0116)상 `sililand-phys`가 `Scene`에 접근해야 이 고유 메서드를 유지할 수 있다.
  - `Scene`을 `sililand-core`에 넣으면 순수 STA 소비자에게 `Camera`·`DieMap`·`Primitive`가 노출되고, `sililand-scene`으로 떼면 `sililand-core`가 **순수 디지털 EDA IR + gzip I/O**(~950줄)로 남으면서 `sililand-phys`의 고유 메서드 120곳도 그대로 유지된다.
  - 대신 `DieMap::build`만 `sililand-phys`의 자유 함수 `build_die_map(layout: &PhysicalLayout) -> Option<DieMap>`으로 바꾼다. 실제 호출식은 **16곳**(`src/phys/mod.rs:542` 1곳 + `tests/phys_die_map.rs:215,235,237,244,268,284,341,433,454,544,565,577,594,629,690` 15곳)이다. 기존 `PhysicalLayout::build_die_map(&mut self)`(`src/phys/mod.rs:541–542`, 호출 4곳)와 `DieMap { bounds, width, height, tiles }` 공개 필드 리터럴은 그대로 유지한다. 이는 이번 단계의 유일한 `0.x` 공개 라이브러리 API 변경이다.

---

## 2. 워크스페이스 구조 · 의존성 · Feature 표

### 2.1 패키지 및 의존성 그래프 (총 9개 패키지)

| 계층 | 경로 / 패키지명 | 포함 소스 | 대략 줄수 | workspace 내부 의존 | 외부 직접 의존 | 허용 feature |
|---|---|---|---:|---|---|---|
| **L0** | `crates/sililand-core` | `io.rs`, `ir.rs`(+`ClearPresetAction`/`SeqMeta`/`SimMetadata`), `name.rs`(헬퍼 5종) | ~950 | *(없음)* | `smol_str`, `flate2` | *(없음)* |
| **L1** | `crates/sililand-scene` | `scene.rs` 전체, `die_map.rs`(데이터+셰이딩), `rc_heat_color` | ~1,200 | `sililand-core` | `smol_str` | *(없음)* |
| **L1** | `crates/sililand-liberty` | `liberty.rs` | ~760 | `sililand-core` | `anyhow`, `smol_str` | *(없음)* |
| **L1** | `crates/sililand-netlist` | `verilog.rs`, `verilog/fast.rs`, `yosys.rs` | ~3,718 | `sililand-core` *(dev: `sililand-liberty`)* | `anyhow`, `smol_str` *(opt: `sv-parser`, `serde`, `serde_json`; dev: `flate2`)* | `default = []`, `sv-parser = ["dep:sv-parser"]`, `yosys = ["dep:serde", "dep:serde_json"]` |
| **L1** | `crates/sililand-spef` | `phys/spef.rs` 파서부(`1..=435`, `rc_heat_color` 제외) | ~420 | `sililand-core` | `anyhow`, `smol_str` | *(없음)* |
| **L1** | `crates/sililand-vcd` | `vcd/{mod,parser,writer,link}.rs` | ~1,200 | `sililand-core` | `anyhow`, `smol_str` | *(없음)* |
| **L1** | `crates/sililand-timing` | `sta/{sdc,sdf,timing}.rs`, `sta/cts.rs`(파서부), `StaBundle`, `power/{mod,saif,report_power,activity}.rs` | ~2,350 | `sililand-core` *(opt: `sililand-vcd`)* | `anyhow`, `smol_str` | `default = []`, `vcd = ["dep:sililand-vcd"]` |
| **L1** | `crates/sililand-phys` | `phys/{mod,hier,gds,oasis,def_lef,drc,techmap,pdk,presets/*,cross_probe,cross_section,congestion}.rs`, `die_map.rs`(`build_die_map`) | ~8,050 | `sililand-core`, `sililand-scene` | `anyhow`, `flate2`, `serde`, `smol_str`, `toml` | *(없음)* |
| **App** | `.` (`sililand`) | `src/lib.rs`(파사드), `src/main.rs`, 오버레이(`phys/spef.rs`, `sta/{cts_overlay.rs,overlay.rs}`, `power/overlay.rs`, `vcd/overlay.rs`), `phys/{mod.rs,flow.rs}`, `export`, `render`, `schematic`, `sim`, `pnr`, `lab`, `tui` | ~31,900 | 위 8개 전부(`netlist`=`["sv-parser","yosys"]`, `timing`=`["vcd"]`) | `anyhow`, `clap`, `crossterm`, `image`, `notify`, `ratatui`, `ratatui-image`, `serde`, `serde_json`, `smol_str`, `tiny-skia` *(dev: `flate2`, `criterion`, `gds21`)* | *(없음)* |

> **STA 최소 조합**: `sililand-core` + `sililand-liberty` + `sililand-netlist(default-features=false)` + `sililand-spef` + `sililand-timing(default-features=false)` → 외부 직접 의존성은 **`smol_str`, `flate2`, `anyhow` 3개**뿐이다.
> **optional 선언 규칙 (FE05)**: `sililand-netlist`의 `sv-parser`·`serde`·`serde_json`과 `sililand-timing`의 `sililand-vcd` **4항목에만** `{ workspace = true, optional = true }`를 지정한다. 루트 `sililand`에서는 8개 멤버를 직접 상속하며 `sililand-netlist`에 `features = ["sv-parser", "yosys"]`, `sililand-timing`에 `features = ["vcd"]`를 붙인다(`default-features = false`와 명시 feature는 양립).

### 2.2 루트 `Cargo.toml` 공통 설정 (Stage 1B 최종 기준)

```toml
[workspace]
resolver = "3"
members = ["crates/*"]

[workspace.package]
version = "0.7.0"
edition = "2024"
license = "MIT"
repository = "https://github.com/BiteFoundry/sililand"

[workspace.lints.rust]
unsafe_code = "forbid"

[workspace.dependencies]
sililand-core = { path = "crates/sililand-core", version = "0.7.0" }
sililand-scene = { path = "crates/sililand-scene", version = "0.7.0" }
# 아래 6개는 Stage 1B에서 디렉터리 생성과 함께 추가한다 (Stage 1A에 미리 넣지 않음, FE05)
sililand-liberty = { path = "crates/sililand-liberty", version = "0.7.0" }
sililand-netlist = { path = "crates/sililand-netlist", version = "0.7.0", default-features = false }
sililand-spef = { path = "crates/sililand-spef", version = "0.7.0" }
sililand-vcd = { path = "crates/sililand-vcd", version = "0.7.0" }
sililand-timing = { path = "crates/sililand-timing", version = "0.7.0", default-features = false }
sililand-phys = { path = "crates/sililand-phys", version = "0.7.0" }
# 외부 의존성 14개 (기존 Cargo.toml:24–38에서 미사용 `thiserror = "2.0"` 제외, 버전 범위·feature 동일)
```

- 모든 `crates/*/Cargo.toml`과 루트 `[package]`는 `version.workspace = true`, `edition.workspace = true`, `license.workspace = true`, `repository.workspace = true`, `[lints] workspace = true`를 상속한다(각 멤버에 `description` 명시).
- 루트 `[package]`의 기존 `exclude` **9개 항목**(`Cargo.toml:11–21`)을 그대로 유지한다. Cargo는 하위 `Cargo.toml`이 있는 `crates/*`를 자동 제외하므로 `"crates/"`는 넣지 않는다.
- `[profile.release]`(`lto = "thin"`, `strip = true`)는 변경하지 않는다. `[profile.ci]`는 워크플로 사용처가 없으므로 추가하지 않는다(RE02).

---

## 3. 단계별 상세 작업 명세

각 단계는 단독 커밋으로 분리하며, 커밋마다 빌드가 통과해야 한다(bisectable). 파일 이동은 `git mv`를 사용한다.

### 3.1 Stage 0 — 단일 크레이트 내 경계 정리 (Commit 1)

*목표: 새 `Cargo.toml`이나 `crates/`를 만들지 않고, 순환 참조·의존성 누수·파서/오버레이 혼재·가시성만 먼저 정리한다. 루트에서 기존 공개 경로를 보존하고 이동 대상 모듈에서는 앱 참조를 제거한다.*

1. **`ClearPresetAction` / `SeqMeta` / `SimMetadata` 이동 (`FE01`)**
   - `src/sim/mod.rs:26–59`의 세 타입만 `src/ir.rs`로 이동한다(**60–64행의 `MAX_SANDBOX_STEPS`, `TRIM_STEPS`는 `src/sim/mod.rs`에 남긴다**).
   - `src/ir.rs:1`에 `HashSet` import 추가. `src/sim/mod.rs:12–17`에서 `SeqKind` import만 제거하고 `HashSet`은 유지한다.
   - `src/sim/mod.rs`에 `pub use crate::ir::{ClearPresetAction, SeqMeta, SimMetadata};`를 추가해 기존 `sililand::sim::SimMetadata` 경로 유지.
   - `src/liberty.rs:15`, `src/verilog.rs:21`, `src/yosys.rs:27`의 import를 `crate::ir::{...}`로 변경.
2. **이름 정규화 헬퍼 이동 (`src/name.rs` 고정, `FE01`, `RE02`)**
   - 새 파일 `src/name.rs`와 루트 `src/lib.rs`의 `mod name;`(비공개; Stage 1A에서 `use sililand_core::name;`로 교체)을 만든다.
   - `src/phys/cross_probe.rs:222–262`의 `strip_bus_bit`, `cuts`, `unescape_def`, `plain`(`Cow` import 포함)과 `src/power/mod.rs:64–76`의 `hier_name`을 `src/name.rs`로 옮기고 `pub`으로 공개.
   - 모든 호출부 import를 `crate::name::{...}`로 변경:
     - `src/phys/cross_probe.rs:1,53–105,216` (`Cow` 미사용 시 제거)
     - `src/phys/congestion.rs:17,100`
     - `src/phys/def_lef.rs:12,837,1211`
     - `src/phys/spef.rs:13,66,85,99,114–120` (`unescape_def` + 동일 본문인 `strip_one_bus_bit`를 `crate::name::strip_bus_bit`으로 통합)
     - `src/sta/overlay.rs:15,633–670`
     - `src/power/mod.rs:17,64–76`, `src/power/overlay.rs:10,16`, `src/power/report_power.rs:15`, `src/power/saif.rs:9`
     - `src/schematic/compare.rs:9`
3. **`die_map.rs` 3분할 (`src/scene_die_map.rs` 고정, `FE02`, `RE04`)**
   - 새 파일 `src/scene_die_map.rs`(루트 `src/lib.rs`에 `pub(crate) mod scene_die_map;` 또는 `scene.rs` 재노출)에 데이터·셰이딩을 옮긴다: `DIE_MAP_MAX_DIM`, `#[doc(hidden)] pub const ROW_CHUNK`, `SILICON_BASE`, 팔레트·행 상수, `DieTile`, `DieMap`, `#[doc(hidden)] pub struct DieColumns`, `DieMap::shade_uv`, `#[doc(hidden)] pub fn columns`, `DieColumns::shade` 및 `lerp`까지(와 셰이딩 단위 테스트 `src/phys/die_map.rs:731–869`). `src/scene.rs:6`은 `crate::scene_die_map::DieMap`을 참조한다.
   - `src/phys/die_map.rs`에는 `GUIDE_LAYERS`·`VIA_SIDE`·`SPLAT_TILES`(27–31행), `area/lean/span`(343–355행), 359–729행 빌더만 남기고, `DieMap::build`(99–131행)를 자유 함수 `pub fn build_die_map(layout: &PhysicalLayout) -> Option<DieMap>`(`Some(DieMap { ... })` 반환)으로 바꾼다. `ratatui::layout::Rect`와 `Camera` import를 제거한다.
   - `src/phys/mod.rs:541–542`의 기존 `PhysicalLayout::build_die_map(&mut self)` 내부에서 `die_map::build_die_map(self).map(Arc::new)`을 호출한다.
   - `src/phys/mod.rs:33`에서 `DIE_MAP_MAX_DIM, DieMap, DieTile, build_die_map, die_blend`를 재노출하고 `src/phys/die_map.rs`에서도 `scene_die_map::{DIE_MAP_MAX_DIM, DieMap, DieTile, ROW_CHUNK}`를 재노출한다.
   - `die_blend(bounds: Aabb, camera: &Camera, area: Rect) -> f32`(`src/phys/die_map.rs:85–95`)를 `src/phys/mod.rs`로 옮겨 `phys::die_blend`로 공개한다(`src/phys/die_map.rs`에는 `super::die_blend`를 넣지 않거나 1B 이동 시 제거). 호출부 8파일 16곳 수정 0줄.
   - `DieMap::build(` 호출 15곳(`tests/phys_die_map.rs:215,235,237,244,268,284,341,433,454,544,565,577,594,629,690`)을 `build_die_map(`으로 바꾸고 `tests/phys_die_map.rs:11–15`에 `build_die_map`을 import한다. 문서 링크 `src/phys/die_map.rs:3`·`src/phys/congestion.rs:11`과 출력 문자열 `tests/phys_die_map.rs:546,719,744`도 맞춘다.
4. **`rc_heat_color` 이동 & `spef.rs` 분리 (`FE03`)**
   - `src/phys/spef.rs:124–134`의 `rc_heat_color`를 `src/scene.rs`로 이동(`pub fn rc_heat_color`).
   - `src/phys/spef.rs:437–568`(`RC_LAYER_NAME`, `RC_FILL_ALPHA`, `apply_schematic_rc_overlay`, `apply_layout_rc_overlay`, `strip_rc_overlay`, `push_rc_layer` 및 `scene`/`ir` import)을 `src/phys/spef_overlay.rs`로 분리한다. 순수 파서는 `1..=435`행에서 끝난다.
   - `src/phys/mod.rs`에 `mod spef_overlay;`를 선언하고, `src/phys/spef.rs`에서 `pub use crate::scene::rc_heat_color;`와 `pub use super::spef_overlay::{apply_layout_rc_overlay, apply_schematic_rc_overlay, strip_rc_overlay};`를 재노출한다(`tests/spef_integration.rs:9–13` 보존).
   - `src/phys/congestion.rs:19`와 `src/power/overlay.rs:11`이 `crate::scene::rc_heat_color`를 직접 참조한다.
5. **`sta/cts.rs` 파서/오버레이 분리 (`FE03`, `RE02`)**
   - `src/sta/cts.rs`의 오버레이 상수 `EARLY`/`MID`/`LATE`/`TREE`, `HashMap`, `fmt::Write`, 화면·`overlay` import(`13–30`행), `apply_cts_to_schematic`/`apply_cts_to_layout` 및 오버레이 헬퍼(`278–516`행)를 `src/sta/cts_overlay.rs`로 분리한다.
   - `src/sta/cts_overlay.rs`는 `ClockSink`/`ClockDomainSkew`/`CtsReport`를 `super::cts`에서, `PathType`/`EdgeDir`를 `super::timing`에서, `Mark`/`MatchKind`/`Phys`/`ResolvedPoint`/`Sch`/`sch_mark`를 `super::overlay`에서 가져온다.
   - `src/sta/cts.rs`(`1..=277`행 파서부)는 `ir`/`phys`/`scene`/`overlay` import 0건이며, `CtsReport::record`(`118`행)는 `timing.rs:146`만 호출하므로 **`pub(crate)` 그대로 둔다**.
   - `src/sta/mod.rs`에 `mod cts_overlay;`를 선언하고, `src/sta/cts.rs`와 `src/sta/mod.rs`에서 `apply_cts_to_schematic`, `apply_cts_to_layout`을 재노출해 기존 `sta::cts::*`·`sta::*` 경로를 보존한다.
6. **크로스-크레이트 단위 테스트 분리 (`FE04`)**
   - `src/vcd/mod.rs:544,550–554`의 `use crate::scene::LayerId;`와 `LayerId` 단언 **5개 전부**(`LayerId(20)`, `is_overlay`, `!is_pnr`, `!is_physical`, `!is_layout`)를 `src/vcd/overlay.rs`의 `#[cfg(test)]` 모듈로 이동한다. `src/vcd/mod.rs`에는 `size_of` 단언 2개(`548–549`행)만 남긴다.
   - `src/phys/hier.rs:991–1054` `budgeted_query_never_drops_selectable_refs_or_rc_targets`에서 Lesson 4 + `apply_layout_rc_overlay` 검증 부분을 `src/phys/mod.rs`의 별도 테스트 모듈(`#[cfg(test)] mod budgeted_lesson_tests;` — 기존 `659–667`행 `mod tests`와 이름 충돌 회피)로 옮긴다. 비공개 `hier::tests` 헬퍼(`rect`/`full`/`budgeted`/`kept_by`/`dropped`/`label`/`ordered_subset`) 대신 공개 `PhysShape` 리터럴과 두 viewport 호출(`query_viewport`, `query_viewport_budgeted_into`), 지역 필터·순서 헬퍼를 직접 둔다. 말미의 70,000개 매크로 단언과 기존 헬퍼는 `src/phys/hier.rs`에 남기고 `756–757`행의 `lab`·`spef` import를 제거한다.
7. **가시성 승격 (`FE01`, `RE02`)**
   - `src/io.rs:85–93,160–231`: `ReadCounterGuard`, `install_read_counter`, `read_counter`, `open_tracked`, `open_buf_tracked`를 `#[doc(hidden)] pub`으로 승격. `TrackedFile`을 불투명 구조체 `#[doc(hidden)] pub struct TrackedFile(TrackedInner);`로 감싸 `CountingFile`·`TrackedInner`·`MultiGzDecoder`를 비공개로 유지한다. **`src/io.rs:85`의 `TrackedFile::Plain(f)`를 `TrackedInner::Plain(f) = &file.0`으로**, `Read` 구현을 `&mut self.0`으로, `open_tracked`의 반환을 `TrackedFile(...)`로 갱신한다. `pub enum MaybeGzFile`은 건드리지 않는다.
   - `src/scene.rs:603`: `Scene::empty` → `#[doc(hidden)] pub fn empty() -> Self`.
   - `src/liberty.rs:662,672`: `LibExpr`, `parse_lib_expr` → `#[doc(hidden)] pub`.
   - `src/verilog.rs:275`: `collect_files` → `pub fn collect_files`.
   - `src/phys/hier.rs:35,70`: `VIEWPORT_ITEM_BUDGET`, `query_viewport_budgeted_into` → `#[doc(hidden)] pub`.
   - *(주의: `CtsReport::record`와 `phys/mod.rs`·`phys/hier.rs`의 내부 `FlatBvh`/`ShapeKind`/`REF_TREE_MIN`/`array_range`/`invert` 등은 `pub(crate)` 그대로 둔다.)*
8. **미사용 직접 의존성 제거**
   - `Cargo.toml:36` `thiserror = "2.0"` 삭제 후 `RUSTC_WRAPPER="" cargo update --workspace --offline` 실행(`Cargo.lock:2359`의 `sililand` → `thiserror` 간선 1개만 제거됨을 확인).
9. **Stage 0 커밋 전 게이트**
   - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked --quiet`.
   - 커밋 예: `refactor: untangle module cycles and overlay seams before workspace split (Phase E Stage 0)`.

### 3.2 Stage 1A — 루트 패키지 워크스페이스 + `sililand-core` / `sililand-scene` (Commit 2)

1. 루트 `Cargo.toml`에 `[workspace]`(`resolver = "3"`, `members = ["crates/*"]`), `[workspace.package]`, `[workspace.lints.rust]`, `[workspace.dependencies]`를 추가한다. **이 커밋에서는 `sililand-core`와 `sililand-scene` 2개만 `[workspace.dependencies]`와 루트 `[dependencies]`에 추가한다**(`FE05`). `flate2`·`sv-parser`·`toml`은 1A에서 앱이 계속 직접 사용하므로 루트 `[dependencies]`에 유지한다.
2. **`crates/sililand-core`** 생성:
   - `git mv src/io.rs crates/sililand-core/src/io.rs`
   - `git mv src/ir.rs crates/sililand-core/src/ir.rs`
   - `git mv src/name.rs crates/sililand-core/src/name.rs`
   - `crates/sililand-core/src/lib.rs`: `pub mod io; pub mod ir; pub mod name;`
   - `crates/sililand-core/Cargo.toml`: `smol_str.workspace = true`, `flate2.workspace = true`.
3. **`crates/sililand-scene`** 생성:
   - `git mv src/scene.rs crates/sililand-scene/src/scene.rs`
   - `git mv src/scene_die_map.rs crates/sililand-scene/src/die_map.rs`
   - `crates/sililand-scene/src/lib.rs`: `pub mod die_map; mod scene; pub use scene::*;`
   - `crates/sililand-scene/Cargo.toml`: `sililand-core.workspace = true`, `smol_str.workspace = true`.
   - `scene.rs`에서 `crate::ir` → `sililand_core::ir`, `crate::scene_die_map::DieMap` → `crate::die_map::DieMap`. `die_map.rs`에서 `crate::scene::{Aabb, Rgba}` → `crate::{Aabb, Rgba}`.
4. 루트 `src/lib.rs`에서 `mod name;` → `use sililand_core::name;`, `pub mod io; pub mod ir; pub mod scene;` → `pub use sililand_core::{io, ir}; pub use sililand_scene as scene;`, `pub(crate) mod scene_die_map;` 제거. `src/phys/die_map.rs`의 `scene_die_map` 참조를 `sililand_scene::die_map`으로 변경.
5. **CI · Release · `scripts/sync-version.mjs` 갱신 (`RE03`)**:
   - `.github/workflows/ci.yml`: `clippy`/`test`/`bench`에 `--workspace` 추가.
   - `.github/workflows/release.yml`: `ci` job의 `clippy`/`test`/`bench`에 `--workspace` 추가. `build` job의 `cargo build` / `cargo zigbuild`에 `-p sililand` 명시(기본 루트 선택을 명시적으로 고정; 출력 경로 `target/<triple>/release/sililand[.exe]` 동일).
   - `scripts/sync-version.mjs`: 새 TOML 파서나 전역 치환 없이 섹션 정규식으로 처리한다(LF/CRLF 모두 대응):
     - `readCargoVersion()`이 `[workspace.package]` 섹션에서 `version = "..."`을 읽음.
     - 루트 `[package]`와 실재하는 모든 `crates/*/Cargo.toml`의 `[package]`에 `version.workspace = true`가 있는지 확인(누락/고정 버전이면 파일명 출력 후 exit 1).
     - `[workspace.dependencies]` 섹션에서 `path = "crates/..."`를 포함하는 인라인 항목의 `version = "..."`만 기준 버전과 비교(`--check`)하거나 갱신(비-`--check`).
     - 기존 `package.json`·`npm/*/package.json` 동기화와 `scripts/npm.test.mjs` 3개 테스트는 그대로 유지.
6. **Stage 1A 커밋 전 게이트**
   - `cargo update --workspace --offline` (외부 패키지 `(name, version, source, checksum)` 차이 0건 확인).
   - `cargo fmt --check`, `cargo check -p sililand-core --locked`, `cargo check -p sililand-scene --locked`, `cargo clippy --workspace --locked --all-targets -- -D warnings`, `cargo test --workspace --locked --quiet`, `node scripts/sync-version.mjs --check`, `node --test scripts/npm.test.mjs`.
   - 커밋 예: `refactor(workspace): convert to root workspace and extract sililand-core and sililand-scene (Phase E Stage 1A)`.

### 3.3 Stage 1B — L1 6개 크레이트 추출 & feature 게이트 (Commit 3)

1. 루트 `Cargo.toml`의 `[workspace.dependencies]`와 루트 `[dependencies]`에 나머지 6개 멤버를 추가한다(`sililand-netlist`는 `features = ["sv-parser", "yosys"]`, `sililand-timing`은 `features = ["vcd"]`, `FE05`).
2. **`crates/sililand-liberty`**:
   - `git mv src/liberty.rs crates/sililand-liberty/src/lib.rs`, `crate::{io, ir}` → `sililand_core::{io, ir}`.
   - 루트 `src/lib.rs`: `pub use sililand_liberty as liberty;`.
3. **`crates/sililand-netlist` (`FE05`, `FE06`, `FE07`, `RE01`)**:
   - `git mv src/verilog.rs crates/sililand-netlist/src/verilog.rs`
   - `git mv src/verilog/fast.rs crates/sililand-netlist/src/verilog/fast.rs`
   - `git mv src/yosys.rs crates/sililand-netlist/src/yosys.rs`
   - `crates/sililand-netlist/src/lib.rs`: `pub mod verilog;` + `#[cfg(feature = "yosys")] pub mod yosys;`.
   - `Cargo.toml`: `sililand-core.workspace = true`, `anyhow.workspace = true`, `smol_str.workspace = true`, optional 3개(`sv-parser`, `serde`, `serde_json` 각각 `{ workspace = true, optional = true }`), `[dev-dependencies]` `sililand-liberty.workspace = true`, `flate2.workspace = true`, features `default = []`, `sv-parser = ["dep:sv-parser"]`, `yosys = ["dep:serde", "dep:serde_json"]`.
   - 내부 경로(`FE06`): `verilog.rs:15–21`, `verilog/fast.rs:17,35,1064`, `yosys.rs:23–28,188`의 `io`/`ir`를 `sililand_core`로 변경(`fast.rs:16,26–46,1062`의 `super`와 `yosys.rs:712`의 `crate::verilog` 유지).
   - `verilog.rs` `#[cfg(feature = "sv-parser")]` 게이트(`FE07`):
     - `use sv_parser::{...}`(`8–13`행), `read_to_string_maybe_gz`·`AssignEdge`·`Instance`·`Parameter` import(`15–19`행), `clear_packrat_cache`(`253–263`행), `index_text`/`Sources`/`diagnostic`/`text`/`ident`/`net_kind`/`packed_range`/`extract_modules`/`module_scope`(`325–642`행, 단 `describe`/`unescape`/`eval`/`eval_sum`/`eval_term`/`bit_range`는 공통 유지), `impl ModuleBuilder<&SyntaxTree>`(`651–941`행), `line_col_is_one_based_in_bytes` 테스트를 `#[cfg(feature = "sv-parser")]`로 감싼다.
     - `SV_PARSER_RUNS`·`note_sv_parser_run`(`265–272`행)은 `#[cfg(all(test, feature = "sv-parser"))]`로 감싼다(활성 경로에서만 호출).
     - `SmolStrBuilder`(425–445 `unescape`), `PortConn`(1159–1166 `link_instances`), `ModuleBuilder<T>`, `sort_ports`/`nets_named`/`net_named`, `unnamed_gate`, `collect_sources`, `link_instances`, `select_tops`는 공통 유지.
     - `parse_files_meta`(`74–86, 101–135`행)와 `parse_strs_meta`(`205–237`행)에서 SV 전용 초기화·파싱·캐시 정리를 분기한다. `not(feature = "sv-parser")` 경로에서는 빈 wildcard 슬라이스 `&[]`를 넘기고 미사용 `mut`/인자 경고를 남기지 않는다.
     - `not(feature = "sv-parser")` 실패 메시지(`RE01`, `fast.rs`가 I/O·UTF-8 오류도 `Fallback`으로 보내므로 원인 단정 금지):
       - `parse_files_meta`에서 `!opts.defines.is_empty()`이면: ``bail!("`define macros require the `sv-parser` feature")``
       - `parse_files_meta`·`parse_strs_meta`에서 `FastOutcome::Fallback`이면: ``bail!("{}: could not parse structural Verilog. Check the input or enable `sv-parser` for RTL.", path.display())`` (즉시 반환; 불완전한 넷리스트 반환 안 함).
   - 단위 테스트 경로: `verilog/fast.rs`의 기존 `mod tests`는 `#[cfg(all(test, feature = "sv-parser"))]`로 두고 `1071`행 `CARGO_MANIFEST_DIR` → `.join("../..")`, `1157`행 `crate::liberty::load_liberty` → `sililand_liberty::load_liberty`. 추가로 `#[cfg(all(test, not(feature = "sv-parser")))]` 테스트를 넣어 `fixtures/synopsys/alu_syn.vg` 파싱 성공, 비구조적 Verilog(`always @(posedge clk)`) 실패, `!opts.defines.is_empty()` 실패를 검증한다. `yosys.rs:759` `CARGO_MANIFEST_DIR` → `.join("../..")`.
   - 루트 `src/lib.rs`: `pub use sililand_netlist::verilog; pub use sililand_netlist::yosys;`.
4. **`crates/sililand-spef` (`FE03`)**:
   - `git mv src/phys/spef.rs crates/sililand-spef/src/lib.rs`, `crate::{io, name}` → `sililand_core::{io, name}`, Stage 0의 오버레이/색 `pub use` 제거.
   - 루트 `src/phys/spef.rs`: `pub use sililand_scene::rc_heat_color; pub use sililand_spef::*;` + `src/phys/spef_overlay.rs` 본문 통합(기존 `src/phys/spef_overlay.rs` 삭제).
5. **`crates/sililand-vcd`**:
   - `git mv src/vcd/mod.rs crates/sililand-vcd/src/lib.rs`, `git mv src/vcd/{parser,writer,link}.rs crates/sililand-vcd/src/`.
   - `overlay` 관련 `pub mod`·`pub use` 제거, `crate::{io, ir}` → `sililand_core::{io, ir}`.
   - 루트 `src/vcd/mod.rs`: `pub mod overlay; pub use overlay::{...}; pub use sililand_vcd::*;` (기존 `src/vcd/mod.rs:4–22` 경로 유지).
6. **`crates/sililand-timing` (`FE05`, `FE06`)**:
   - `git mv src/sta/{sdc,sdf,timing,cts}.rs crates/sililand-timing/src/`
   - `git mv src/power/{mod,saif,report_power,activity}.rs crates/sililand-timing/src/power/`
   - `crates/sililand-timing/src/lib.rs`: `pub mod cts; pub mod power; pub mod sdc; pub mod sdf; pub mod timing;` + `StaBundle` + 기존 `src/sta/mod.rs:15–55`의 순수 타입/함수 `pub use`(오버레이 항목 제외).
   - `crates/sililand-timing/Cargo.toml`: `sililand-core.workspace = true`, `sililand-vcd = { workspace = true, optional = true }`, `anyhow.workspace = true`, `smol_str.workspace = true`, features `default = []`, `vcd = ["dep:sililand-vcd"]`.
   - 내부 경로(`FE06`): `sdc.rs:8,428`, `sdf.rs:220`, `timing.rs:463`, `power/report_power.rs:15,57`, `power/saif.rs:9,23`의 `io`/`ir`/`name` → `sililand_core::*`. **`power/activity.rs:5–15`의 `crate::vcd` → `sililand_vcd`**. `cts.rs`에서 Stage 0의 `cts_overlay` `pub use` 제거. `power/mod.rs`에서 `#[cfg(feature = "vcd")] pub mod activity;` 지정 및 `overlay` `pub mod`/`pub use` 제거.
   - 루트 `src/sta/mod.rs`: `mod cts_overlay; pub mod overlay; pub mod cts { pub use sililand_timing::cts::*; pub use super::cts_overlay::{apply_cts_to_layout, apply_cts_to_schematic}; }`, `pub use sililand_timing::{StaBundle, sdc, sdf, timing};` 및 기존 `src/sta/mod.rs:15–55`의 모든 최상위 `pub use` 재노출.
   - 루트 `src/power/mod.rs`: `pub mod overlay; pub use overlay::{apply_layout_activity_overlay, apply_schematic_activity_overlay, strip_activity_overlay}; pub use sililand_timing::power::*;`.
7. **`crates/sililand-phys` (`FE02`, `FE06`, `RE02`)**:
   - `git mv src/phys/mod.rs crates/sililand-phys/src/lib.rs`, `git mv src/phys/{hier,gds,oasis,def_lef,drc,techmap,pdk,cross_probe,cross_section,congestion,die_map}.rs crates/sililand-phys/src/`, `git mv src/phys/presets crates/sililand-phys/src/presets`.
   - `crates/sililand-phys/src/lib.rs`에서 `flow`·`spef`·`spef_overlay`·`die_blend`·`budgeted_lesson_tests` 제거, `crate::{io, ir, name}` → `sililand_core::*`, `crate::scene` → `sililand_scene::*`.
   - 내부 경로(`FE06`): `congestion.rs:18–20`, `cross_probe.rs:5`, `cross_section.rs:8–9`, `def_lef.rs:13–14`, `die_map.rs:14–15`, `drc.rs:9`, `gds.rs:12–13`, `hier.rs:15`, `oasis.rs:14–15`의 `crate::phys::…` → `crate::…`. `hier.rs:758`의 `Anchor` → `sililand_scene::Anchor`. `pdk.rs:177–178`·`techmap.rs:15`의 `super` 유지.
   - `crates/sililand-phys/src/die_map.rs`: `sililand_scene::die_map::{DIE_MAP_MAX_DIM, DieMap, DieTile}` 재노출 + `pub fn build_die_map`.
   - `crates/sililand-phys/src/def_lef.rs:1410–1412`: `include_str!("../../fixtures/...")` → `include_str!("../../../fixtures/...")`.
   - **루트 `src/phys/mod.rs` 명시적 재노출** (glob+명시 혼합 금지, `FE06`, `RE02`):
     - 하위 모듈 10개: `pub use sililand_phys::{congestion, cross_probe, cross_section, def_lef, drc, gds, hier, oasis, pdk, techmap};`
     - 최상위 직접 정의 타입 12개 + 좌표 변환 4개: `pub use sililand_phys::{Affine2d, ArrayGrid, CellRef, PhysCellDef, PhysComponentMeta, PhysGeom, PhysLabel, PhysNetMeta, PhysRef, PhysShape, PhysicalLayout, ShapeIndex, chip_aabb_to_world, chip_to_world, world_aabb_to_chip, world_to_chip};`
     - 기존 최상위 re-export(`CONGESTION_MAX_DIM`, `CongestionMap`, `GCell`, `apply_congestion_overlay`, `CrossProbeMap`, `CrossSection`, `CrossSpan`, `StackLayer`, `StackRole`, `VIA_HALF_UM`, `classify_stack`, `LefLibrary`, `load_def*`, `load_lef`, `parse_def_with_stack`, `parse_lef_str`, `Drc*`, `load_drc`, `parse_drc`, `load_gds*`, `load_oasis*`, `parse_oasis_with_stack`, `PdkPreset`, `PdkStack`) 명시.
     - `pub mod die_map`에 `pub use sililand_phys::die_map::{DIE_MAP_MAX_DIM, DieMap, DieTile, build_die_map};`, `pub use sililand_scene::die_map::ROW_CHUNK;` (`DieColumns`는 추가 재노출 안 함, `RE02`), `pub fn die_blend(...)`. 최상위에도 `pub use die_map::{DIE_MAP_MAX_DIM, DieMap, DieTile, build_die_map, die_blend};` 각각 1회.
     - `pub mod flow;` + 기존 `Flow*`/`SharedLog` `pub use`, `pub mod spef;` + `NetParasitics`/`SpefSummary`/`load_spef`/`parse_spef` `pub use`, 그리고 Stage 0의 `#[cfg(test)] mod budgeted_lesson_tests;`.
   - 외부 `src/phys/presets/*.toml` 경로 4곳 갱신:
     - `src/main.rs:1281` → `crates/sililand-phys/src/presets/sg13g2.toml`
     - `tests/cli_validation.rs:188` → `crates/sililand-phys/src/presets/sg13g2.toml`
     - `tests/gzip_io.rs:197` → `crates/sililand-phys/src/presets/sky130.toml`
     - `tests/techmap_integration.rs:93` → `crates/sililand-phys/src/presets/sky130.toml`
8. **루트 `Cargo.toml` 외부 의존성 정리 & `README.md` 갱신 (`FE08`, `RE04`)**:
   - 루트 `[dependencies]`에서 `flate2`, `sv-parser`, `toml` 제거.
   - 루트 `[dev-dependencies]`에 **`flate2.workspace = true` 필수 추가**(`tests/{d2_export_tui_cli,gzip_io,phys_oasis,tui_bc_analysis}.rs`와 `src/phys/flow.rs:1379`가 직접 사용; `flow.rs` 수정 안 함, `FE08`).
   - `README.md:359,365,367`: VCD 파서/라이터 실제 위치(`crates/sililand-vcd/` 등 워크스페이스 표기), `--workspace` 검증 명령, `sililand::phys::build_die_map` 전체 경로를 간결히 반영(`docs/assets/` 링크와 `src/tui/modals.rs` 표기는 유지).
9. **lockfile 갱신 (`FE09`) → §4 커밋 전 게이트 → 커밋 → 커밋 후 게이트 (`FE10`)**:
   - `RUSTC_WRAPPER="" cargo update --workspace --offline` 실행 후 `176c144:Cargo.lock`과 작업 트리 `Cargo.lock`을 비교해 외부 패키지 불변 확인.
   - §4 Step 1–4 통과 후 커밋: `refactor(workspace): extract six L1 EDA crates behind sililand facade (Phase E Stage 1B)`.
   - 커밋 직후 clean 트리에서 §4 Step 5(`cargo package --locked --list -p sililand`, `git status --short`) 실행.

---

## 4. 검증 게이트 (Stage 1B 완료 기준)

모든 Cargo 명령은 `RUSTC_WRAPPER=""`로 실행한다. `Select-String` 전에 반드시 앞선 명령의 `$LASTEXITCODE -eq 0`을 확인한다(`FE10`).

```powershell
$ErrorActionPreference = 'Stop'
$env:RUSTC_WRAPPER = ''

# 0. lockfile 외부 패키지 불변 검증 (커밋 전: 176c144 vs 작업 트리 Cargo.lock, FE09)
cargo update --workspace --offline
python -c @"
import subprocess, tomllib
def ext(text):
    d = tomllib.loads(text)
    return sorted((p['name'], p['version'], p['source'], p.get('checksum'))
                  for p in d['package'] if 'source' in p)
old = ext(subprocess.check_output(['git', 'show', '176c144:Cargo.lock'], text=True))
new = ext(open('Cargo.lock', encoding='utf-8').read())
assert old == new, f'external lock mismatch: old={len(old)} new={len(new)}'
print(f'Cargo.lock external packages unchanged: {len(new)}')
"@

# 1. 포맷 · 린트 · 전체 테스트 · 벤치 · 릴리스
cargo fmt --check
cargo clippy --workspace --locked --all-targets -- -D warnings
cargo test --workspace --locked --quiet
cargo bench --workspace --locked --no-run
cargo build --release --locked -p sililand

# 2. 크레이트별 단독 & 모든 feature 조합 check + test (FE10)
foreach ($p in @('sililand-core','sililand-scene','sililand-liberty','sililand-spef','sililand-vcd','sililand-phys')) {
  cargo check -p $p --locked
  cargo test  -p $p --locked --quiet
}
foreach ($args in @(
  @('--no-default-features'),
  @('--features', 'sv-parser'),
  @('--features', 'yosys'),
  @('--all-features')
)) {
  cargo check -p sililand-netlist --locked @args
  cargo test  -p sililand-netlist --locked @args --quiet
}
foreach ($args in @(
  @('--no-default-features'),
  @('--features', 'vcd')
)) {
  cargo check -p sililand-timing --locked @args
  cargo test  -p sililand-timing --locked @args --quiet
}

# 3. 의존성 누수 검증 (exit 0 확인 후 매치 0건, FE10)
$staTree = cargo tree -p sililand-core -p sililand-liberty -p sililand-netlist -p sililand-spef -p sililand-timing --no-default-features --locked
if ($LASTEXITCODE -ne 0) { throw 'cargo tree (STA) failed' }
$badSta = @($staTree | Select-String -Pattern '\b(sv-parser|serde|serde_json|toml|ratatui|ratatui-image|crossterm|tiny-skia|image|clap|notify)\b')
if ($badSta.Count -ne 0) { throw "STA tree leak: $($badSta -join '; ')" }

$physTree = cargo tree -p sililand-phys --locked
if ($LASTEXITCODE -ne 0) { throw 'cargo tree (phys) failed' }
$badPhys = @($physTree | Select-String -Pattern '\b(ratatui|ratatui-image|notify|sv-parser|clap|sililand-netlist)\b')
if ($badPhys.Count -ne 0) { throw "phys tree leak: $($badPhys -join '; ')" }

# 4. 버전 동기화 · npm 테스트 · 성능 · 외부 fixtureless smoke
node scripts/sync-version.mjs --check
node --test scripts/npm.test.mjs
cargo test --release --locked -p sililand --test die_map_perf -- --ignored --nocapture

Push-Location C:\Users\user\source
C:\Users\user\source\sililand\target\release\sililand.exe --version
C:\Users\user\source\sililand\target\release\sililand.exe lab --list
Pop-Location
```

*(위 Step 0–4 통과 후 Stage 1B를 커밋하고, **clean 트리에서** Step 5 실행, `FE10`)*:

```powershell
$pkgList = cargo package --locked --list -p sililand
if ($LASTEXITCODE -ne 0) { throw 'cargo package --list failed' }
$badDocs = @($pkgList | Select-String -Pattern '^docs/(SPEC|PLAN|PHASE|REVIEW_)')
if ($badDocs.Count -ne 0) { throw "excluded docs leaked: $($badDocs -join '; ')" }
git status --short
```

- **보존해야 할 `size_of` 불변식** (기존 테스트로 자동 검증): `LogicVal == 24 B`, `(u64, LogicVal) == 32 B`, `BvhNode == 28 B`, `PhysShape <= 56 B`, `CellRef <= 96 B`, `SceneItem <= 64 B`, `Primitive <= 48 B`, `DieMap::tiles <= 262,144 B`.

---

## 5. Added guards / Left out, and the result / For the owner (`anti-defensive-build`)

### Added guards

| Guard | What the user does, in ordinary use, that reaches it | User sees |
|---|---|---|
| `sililand-netlist` (`not(feature = "sv-parser")`): `!opts.defines.is_empty()` 또는 `FastOutcome::Fallback` 시 즉시 `bail!` (`RE01`) | STA 소비자가 최소 빌드로 `` `define `` 매크로 또는 구조적 파서가 읽지 못하는 파일(RTL·읽기 오류 등)을 넘길 때 | 매크로면 `` `define macros require the `sv-parser` feature ``, 그 외에는 ``<path>: could not parse structural Verilog. Check the input or enable `sv-parser` for RTL.`` 에러로 즉시 중단 |
| `scripts/sync-version.mjs --check`: `crates/*/Cargo.toml`의 `version.workspace = true` 및 `[workspace.dependencies]` 경로 버전 일치 검사 (`RE03`) | 릴리스 범프 시 한 크레이트 버전이 어긋난 상태로 CI를 돌릴 때 | 어긋난 파일명을 출력하고 exit 1 |
| `release.yml` build job에 `-p sililand` 명시 | 태그 릴리스 워크플로 실행 시 | 루트 바이너리 `sililand[.exe]`를 명시적으로 선택해 빌드(기본 선택과 동일) |

### Left out, and the result

- **`render`, `export`, `sim`, `pnr`, `flow`, `schematic`, `lab`, `tui` 분리 (Stage 2)**: 두 번째 소비자가 없어 루트 `sililand`에 남긴다. 지금 당장 다른 저장소가 `sililand`의 렌더러나 시뮬레이터만 단독 `cargo add`할 수는 없다.
- **`bitefoundry-media`와의 Sixel/Kitty 수렴**: Stage 1에서는 `render/`를 건드리지 않는다. `bitefoundry-media`와 일부 터미널 프로빙 코드가 당분간 중복된다.
- **독립 `bitefoundry-eda` 저장소로 물리 분리**: 신규 STA 저장소가 커지고 릴리스 주기가 갈라질 때 진행한다. 지금은 `sililand` 저장소의 `git` 태그·경로로 소비한다.
- **`anyhow` → `thiserror` 구조화 에러 전환**: 각 파서는 당분간 `anyhow::Result`를 반환한다. 호출자가 에러 종류를 `match`로 분기하려면 후속 작업이 필요하다.
- **`[profile.ci]` 추가 (`RE02`)**: `ci.yml`과 `release.yml`이 `--profile ci`를 호출하지 않으므로 추가하지 않는다. 필요해질 때 워크플로와 함께 넣는다.
- **`cargo package --locked`(검증 빌드) & crates.io 퍼블리시**: 이번 배포는 바이너리와 npm이므로 루트 패키지 파일 목록(`--list`)까지만 확인한다. 미퍼블리시 path 의존성이 있는 상태에서 crates.io에 올리려면 하위 크레이트부터 순서대로 퍼블리시해야 한다.
- **`sililand-phys`의 `toml`/`serde` feature 분리**: 내장 PDK 프리셋(`sky130.toml` 등)이 TOML이므로 기본 의존성으로 유지한다. `sililand-phys` 소비자는 `toml`/`serde`를 항상 포함한다(STA 최소 조합은 `sililand-phys`를 쓰지 않음).
- **`tests/` 27개 파일의 `%TEMP%` 자동 정리**: 이번 분해 범위에 포함하지 않는다. 별도 위생 커밋으로 처리한다.
- **`DieMap::build` 호환 래퍼**: 고아 규칙상 `sililand-phys`에서 `DieMap` 고유 메서드를 정의할 수 없으므로 `sililand::phys::build_die_map` 자유 함수로 바꾼다. 외부에서 `DieMap::build`를 직접 호출하던 코드는 `build_die_map`으로 바꿔야 한다.

### For the owner

- **Edition 2024 vs BiteFoundry 기존 저장소(`2021`)**: Cargo는 한 워크스페이스 안에서 Edition 2024와 2021 크레이트의 상호 의존을 지원한다(`rustc >= 1.85` 필요). `silista`도 2024로 시작하면 일관된다.
- **`sililand-scene`을 8번째 크레이트로 둔 점**: `sililand-core`를 순수 STA/IR 크레이트로 유지하면서 `PhysicalLayout`·`DrcReport` 고유 메서드 120곳을 깨지 않기 위한 최소 분할이다. 크레이트 수를 7개로 줄이고 싶다면 `sililand-scene`을 `sililand-core::scene`으로 합치는 선택도 가능하다.

---

## 6. Codex 독립 검수 반영 추적표 (`docs/REVIEW_E_WORKSPACE.md`)

- **검수 대상**: v1.0 (blob `fb681f0e`, 기준 커밋 `176c144`) · **판정**: 수정 후 착수 권고 (필수 수정 10건, 보완 권고 4건) · **반영**: **14/14 전건 반영**.

| ID | 구분 | 요약 | v2.0 반영 위치 |
|---|---|---|---|
| `FE01` | 필수 | `sim/mod.rs:26–59` 범위(`MAX_SANDBOX_STEPS`/`TRIM_STEPS` 잔류), `ir.rs` `HashSet`, 누락된 `cross_probe` 호출부 4파일, `src/name.rs` 확정, `io.rs:85` `TrackedInner::Plain` | §3.1 #1, #2, #7 |
| `FE02` | 필수 | `src/scene_die_map.rs` 확정, 데이터/빌더 정확 분할, `PhysicalLayout::build_die_map` 기존 메서드명 정정(`ensure_die_map` 아님), 1A/1B 재노출 정리 | §1, §3.1 #3, §3.2 #3–#4, §3.3 #7 |
| `FE03` | 필수 | `spef.rs` 파서 435행 경계·`RC_LAYER_NAME`/`RC_FILL_ALPHA`/`push_rc_layer` 이관, `cts.rs` `EARLY/MID/LATE/TREE`·import 이관 및 Stage 0 `mod` 선언·재노출 | §2.1, §3.1 #4–#5, §3.3 #4, #6 |
| `FE04` | 필수 | `vcd/mod.rs:550–554` `LayerId` 단언 5개 전부 이동, `hier.rs` Lesson 4 테스트의 비공개 헬퍼 대체 및 `mod budgeted_lesson_tests` 이름 분리 | §3.1 #6, §3.3 #7 |
| `FE05` | 필수 | Stage 1A에는 `core`·`scene`만 `[workspace.dependencies]`·루트 `[dependencies]`에 추가, Stage 1B에서 6개 추가 및 optional 4항목 명시 | §2.1, §2.2, §3.2 #1, §3.3 #1, #3, #6 |
| `FE06` | 필수 | Stage 1B `netlist`/`timing`(`activity.rs` `sililand_vcd`)/`phys` 내부 경로 교체 목록 및 루트 `src/phys/mod.rs` 직접 정의 타입 12개 + 좌표 변환 4개 명시 | §3.3 #3, #6, #7 |
| `FE07` | 필수 | `verilog.rs:8–13` `use sv_parser` 행 정정, `parse_files_meta`/`parse_strs_meta` 분기, `15–19` import·`SV_PARSER_RUNS` cfg, 공통 심볼 보존 | §3.3 #3 |
| `FE08` | 필수 | 루트 `[dev-dependencies]` `flate2.workspace = true` 필수 확정(`tests/` 4파일 직접 사용) | §2.1, §3.3 #8 |
| `FE09` | 필수 | Stage 1B `--locked` 전 `cargo update --workspace --offline` 실행, `176c144:Cargo.lock` vs 작업 트리 `(name, version, source, checksum)` 비교 | 첫머리, §3.3 #9, §4 #0 |
| `FE10` | 필수 | `cargo package --list` 커밋 후 실행, `$LASTEXITCODE` 선확인 후 `Select-String`, 누락된 단독 feature `check`/`test` 4건 추가 | 첫머리, §3.3 #9, §4 #2–#5 |
| `RE01` | 권고 | `not(feature = "sv-parser")` 실패 메시지 분리(매크로 vs `Fallback` — I/O·UTF-8 오류를 feature 탓으로 단정 금지) | §3.3 #3, §5 |
| `RE02` | 권고 | `CtsReport::record` `pub(crate)` 유지, 루트 `DieColumns` 중복 재노출 제거, 미사용 `[profile.ci]`·검증 삭제, `strip_one_bus_bit` → `strip_bus_bit` 통합 | §2.2, §3.1 #2, #5, #7, §3.3 #7, §4, §5 |
| `RE03` | 권고 | `scripts/sync-version.mjs` 섹션 정규식 기반 구현 명세(LF/CRLF, 상속 검사, `path = "crates/..."` 인라인 치환) | §3.2 #5 |
| `RE04` | 권고 | `DieMap::build` 16곳 정정, `congestion.rs:11` 문서 링크, `sililand-scene` 외부 의존성 `smol_str` 1개, `exclude` 9개, `README.md:359,365,367` 갱신, Stage 1B 규모 `~300줄`, clean 판정 시 미추적 문서 보호 | 첫머리, §1, §2.2, §3.1 #3, §3.3 #8, §5 |
