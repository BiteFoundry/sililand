# Phase E 워크스페이스 계획 v1.0 독립 검수

**수정 후 착수 권고 · 필수 수정 10건 · 보완 권고 4건**

- 기준은 `C:\Users\user\source\sililand`의 `main @ 176c144`, 계획서는 `docs/PHASE_E_WORKSPACE_PLAN.md` v1.0, 작업 트리 blob 앞 8자는 `fb681f0e`다. 아래 계획서 행은 이 blob 기준이다.
- `anti-defensive-build` §7에 따라 세 커밋의 컴파일 경계, 8개 라이브러리와 루트의 공개 경로, Cargo·npm·CI·릴리스, 검증 절차와 추가 가드를 대조했다. `src/` 91개, `tests/` 74개(공용 헬퍼 포함), 벤치 1개의 Rust 소스가 대상이다.
- Rust/Cargo 1.99.1에서 현행 `cargo metadata --no-deps --format-version 1 --locked --offline`, 스크립트 4개의 `node --check`, 현행 `node scripts/sync-version.mjs --check`가 통과했다. 코드 이동 전 정적 검수로, 빌드·테스트·패키징·성능 측정·lockfile 갱신은 실행하지 않았다.

8개 크레이트의 의존 방향과 루트 파사드는 유지할 수 있다. 먼저 Stage 0에서 분리한 함수의 호출부와 테스트를 함께 고치고, 1A에서 생성한 두 패키지만 연결한다. 1B에서는 나머지 경로와 feature를 연결한 뒤 lockfile을 갱신해야 첫 `--locked` 검증을 진행할 수 있다.

## 1. 필수 수정

### FE01 · Stage 0에서 core로 옮길 코드의 기존 참조가 남는다 — 높음

계획 §3.1 116–122, 140행과 §3.2 157–168행. 선언을 옮긴 뒤 아래 참조를 그대로 두면 첫 커밋의 이름 해석과 `-D warnings`에서 막힌다.

| 근거 | 최소 수정 |
|---|---|
| `src/sim/mod.rs:12–17,26–64,292,311–322`, `src/ir.rs:1`, `tests/sim_sandbox.rs:9` | 세 타입은 26–59행이다. 65행까지 잘라내면 `MAX_SANDBOX_STEPS`와 `TRIM_STEPS`까지 사라진다. 두 상수는 sim에 두고, ir에 `HashSet`을 추가한다. sim의 `HashSet`은 남기고 `SeqKind` import만 뺀다. 세 타입은 sim에서 재노출한다. |
| `src/phys/cross_probe.rs:1,53–105,216,222–262`, `src/phys/congestion.rs:17,100`, `src/phys/def_lef.rs:12,837,1211`, `src/phys/spef.rs:13,85`, `src/sta/overlay.rs:15,633–670` | §3.1 목록에서 빠진 뒤 네 파일도 바꾼다. `src/name.rs`와 루트 `mod name;`으로 통일하고 `Cow` import도 옮긴다. 기존 `cross_probe` 내 호출은 새 모듈에서 가져온다. SPEF의 `lookup`은 파서에 남아 `unescape_def`를 계속 쓴다. |
| `src/power/mod.rs:17,64–76`, `src/power/overlay.rs:10,16`, `src/power/report_power.rs:15`, `src/power/saif.rs:9`, `src/schematic/compare.rs:9` | `hier_name`을 옮기면서 `super::hier_name`과 옛 `cross_probe` import를 새 경로로 바꾼다. 1A에서는 루트 `use sililand_core::name;`으로 연결한다. |
| `src/io.rs:85–93,184–229` | 불투명 구조체로 바꾸면 지정 범위 밖의 `TrackedFile::Plain(f)` 패턴도 깨진다. `TrackedInner::Plain(f) = &file.0`으로 바꾸고 `Read`는 `&mut self.0`에 매치한다. `open_tracked`에서 두 variant를 감싼다. 기존 파일 크기 예약과 읽기 카운터를 보존한다. |

### FE02 · Stage 0에서 DieMap 데이터와 빌더를 분리하고 1A의 경로를 연결한다 — 높음

계획 §1 43–45행, §3.1 123–126행, §3.2 163–168행, §3.3 218–220행. `src/scene.rs:6,589–603`이 `phys::DieMap`을 참조한 채 이동하면 scene이 phys를 요구한다. `src/phys/die_map.rs:99,123`의 자유 함수에는 `Self`도 없다. [Rust E0116](https://doc.rust-lang.org/error_codes/E0116.html)에 따라 고유 메서드는 타입이 정의된 크레이트에 둔다.

- Stage 0에서 `src/scene_die_map.rs` 하나로 확정한다. `DieMap`·`DieTile`, `DIE_MAP_MAX_DIM`, `SILICON_BASE`, 팔레트·행 상수, `shade_uv`부터 `lerp`까지 및 731–869행 테스트를 함께 둔다. 1A에서 `scene.rs`는 `crate::die_map::DieMap`을, 새 `die_map.rs`는 같은 크레이트의 `Aabb`·`Rgba`를 쓴다.
- phys에는 `GUIDE_LAYERS`·`VIA_SIDE`·`SPLAT_TILES`(27–31행), `area/lean/span`(343–355행), 359–729행 빌더를 남긴다. `build_die_map`은 `Option<DieMap>`, `Some(DieMap { … })`을 쓴다. `src/phys/mod.rs:541–542`의 기존 **`PhysicalLayout::build_die_map(&mut self)`** 안에서 `die_map::build_die_map(self).map(Arc::new)`을 호출한다. `ensure_die_map`은 없다.
- Stage 0부터 `src/phys/mod.rs:33`에서 `build_die_map`을 재노출하고 `tests/phys_die_map.rs:11–15`에서 가져온다. `src/render/pixel.rs:15,82–84`가 쓰는 `phys::die_map`의 데이터와 `ROW_CHUNK`는 1A에서 원본을 `sililand_scene::die_map`으로 바꾼다. `die_blend`와 `Rect`는 계속 앱에 둔다. 1B에서도 `phys::die_map::die_blend`와 `phys::die_blend`, 새 `phys::build_die_map`을 각각 한 번만 공개한다.

### FE03 · SPEF·CTS 오버레이에 필요한 상수와 재노출이 분리 범위 밖이다 — 높음

계획 §3.1 127–134행, §3.3 200–203,209–215행. 함수 본문만 옮기면 새 모듈이 이전 모듈의 비공개 상수를 찾지 못하고 기존 `pub use`도 깨진다.

- `src/phys/spef.rs:11–15,122–134,437–443,523,552–558`에서 `RC_LAYER_NAME`과 `RC_FILL_ALPHA`, `push_rc_layer`까지 오버레이로 옮긴다. 파서는 435행에서 끝난다. Stage 0에 `phys/mod.rs`에서 `mod spef_overlay;`를 선언하고 `spef.rs`가 세 함수와 scene의 색 함수를 재노출한다. 1B에 파서를 옮길 때 이 재노출은 루트에 남긴다. `tests/spef_integration.rs:9–13`이 두 경로를 모두 쓴다.
- `src/sta/cts.rs:13–30,278–325,472–506`의 `EARLY/MID/LATE/TREE`, `HashMap`, `fmt::Write`, 화면용 import를 `cts_overlay.rs`로 옮긴다. `ClockSink/ClockDomainSkew/CtsReport`와 `PathType/EdgeDir`는 각각 `super::cts`와 `super::timing`에서 가져온다. `src/sta/mod.rs:5–22`에 Stage 0부터 `mod cts_overlay;`를 두고 기존 `cts`에서 두 함수를 재노출한다. 1B에 이 연결을 루트 `sta::cts`로 옮겨 `sta::*` 호출도 보존한다.

### FE04 · VCD와 Lesson 4 테스트를 그대로 옮기면 각각 의존성이 남는다 — 높음

계획 §3.1 135–138행, §3.3 204–207,220행. 두 테스트 모두 Stage 0에서 먼저 분리해야 한다.

- `src/vcd/mod.rs:544,548–554`에서 `LayerId`를 쓰는 단언은 **5개**다. 551행만 옮기면 550, 552–554행이 컴파일되지 않는다. 번호 20과 overlay·PNR·physical·layout 판정을 모두 루트 `vcd/overlay.rs` 테스트로 옮기고 크기 단언 두 개만 VCD에 둔다. 오버레이는 이미 `LayerId`를 가져온다(`src/vcd/overlay.rs:8`).
- `src/phys/hier.rs:778–784,834–870,991–1054`에서 Lesson 4도 `rect/full/budgeted/kept_by/dropped/label/ordered_subset`을 부른다. 모두 `hier::tests`의 비공개 함수다. 루트에서는 공개 `PhysShape` 리터럴과 두 viewport 호출을 직접 쓰고 필터·순서 비교만 테스트 안에 둔다. `src/phys/mod.rs:120–124,252,659–667`의 기존 테스트 모듈과 이름이 겹치지 않게 한다. 선택·라벨·순서·클릭·RC 비교는 루트에, 70,000개 매크로 단언과 기존 헬퍼는 hier에 남긴다. 테스트 전용 API는 필요 없다.

### FE05 · 공통 의존성 표를 실제 패키지 의존성에 연결해야 한다 — 높음

계획 §2.1–2.2 55–103행, §3.2 155–168행, §3.3 192–199,211–215행. `Cargo.toml:23–42`의 루트 `[dependencies]`를 공통 표로 옮기는 것만으로는 `src/lib.rs:2–17`에서 멤버를 사용할 수 없다. `dep:`로 지정한 의존성도 해당 멤버에서 optional로 선언해야 한다. [Cargo 워크스페이스 상속 규칙](https://doc.rust-lang.org/cargo/reference/workspaces.html#the-dependencies-table)과 [feature 규칙](https://doc.rust-lang.org/cargo/reference/features.html#optional-dependencies)을 적용한다.

- **1A**에서 공통 표와 루트 `[dependencies]`에 core·scene 두 개를 연결한다. 앱에 남은 코드는 `flate2`·`sv-parser`·`toml`을 계속 직접 쓴다. 미생성 경로가 공통 표에만 있는 경우 [Cargo의 멤버 탐색](https://doc.rust-lang.org/stable/nightly-rustc/src/cargo/workspace/workspace.rs.html#958-978)은 실제 패키지의 path 의존성을 따라간다. 나머지 여섯 경로를 루트가 미리 상속하면 미생성 manifest를 읽다 실패한다. 1B에 경로와 상속을 같이 추가하면 된다.
- **1B**에서 루트는 8개를 직접 상속하고 netlist에 `features = ["sv-parser", "yosys"]`, timing에 `features = ["vcd"]`를 붙인다. `default-features = false`와 명시한 feature는 양립한다. netlist의 `sv-parser`·`serde`·`serde_json`, timing의 `sililand-vcd` 네 항목에만 `{ workspace = true, optional = true }`를 쓴다. 루트의 serde와 VCD는 필수다.

### FE06 · Stage 1B에서 끊기는 내부 경로와 phys 최상위 정의를 보존한다 — 높음

계획 §3.3 188–220행. `mod.rs`가 멤버의 `lib.rs`로 바뀌면 예전 루트의 형제 모듈은 보이지 않는다. 아래 경로는 §3.3의 이동 지시만으로는 해결되지 않는다.

| 이동 대상 | 남는 참조와 최소 수정 |
|---|---|
| netlist | `src/verilog.rs:15–21`, `src/verilog/fast.rs:17,35,1064`, `src/yosys.rs:23–28,188`의 IO·IR·시뮬레이션 메타데이터는 `sililand_core`로 바꾼다. `fast.rs:16,26–46,1062`의 `super`·`pub(super)`, `yosys.rs:712`의 `crate::verilog`는 유효하다. |
| timing | `src/sta/sdc.rs:8,428`, `sdf.rs:220`, `timing.rs:463`과 `src/power/report_power.rs:15,57`, `saif.rs:9,23`의 `ir/io/name`은 core에서 가져온다. `src/power/activity.rs:5–15`의 `crate::vcd`는 **`sililand_vcd`**로 교체한다. `super::{ActivityMap, ActivitySource}`와 `cts↔timing`, `sdf→timing`의 형제 경로는 유지한다. |
| phys 내부 | `src/phys/` 아래 `congestion.rs:18–20`, `cross_probe.rs:5`, `cross_section.rs:8–9`, `def_lef.rs:13–14`, `die_map.rs:14–15`, `drc.rs:9`, `gds.rs:12–13`, `hier.rs:15`, `oasis.rs:14–15`의 내부 `crate::phys::…`는 `crate::…`로 바꾼다. `pdk.rs:177–178`·`techmap.rs:15`의 `super`는 유지한다. `hier.rs:758`의 테스트용 `Anchor`도 scene에서 가져온다. |
| 루트 phys | `src/phys/mod.rs:4–45`의 모듈·재노출만 복사하면 49–585행에서 **직접 정의한** 타입 12개와 좌표 변환 4개가 빠진다. `src/main.rs:12–19`, `src/pnr/def_export.rs:18–21`, `tests/phys_hier_perf.rs:16–21`, `benches/sililand_bench.rs:19`가 이 경로를 쓴다. |

루트에는 `PhysRef, PhysGeom, PhysLabel, PhysShape, CellRef, ArrayGrid, PhysCellDef, ShapeIndex, PhysComponentMeta, PhysNetMeta, PhysicalLayout, Affine2d`와 `chip_to_world, world_to_chip, chip_aabb_to_world, world_aabb_to_chip`을 명시한다. 그대로 내보낼 모듈은 `congestion, cross_probe, cross_section, def_lef, drc, gds, hier, oasis, pdk, techmap`이다. `die_map`은 FE02처럼 조합하고 `flow`·`spef`와 각각의 기존 최상위 재노출은 루트에 둔다. `src/phys/flow.rs:23–27`도 이 파사드를 통해 로더를 찾는다.

### FE07 · sv-parser를 끈 경로에 전용 타입과 실행 코드가 남는다 — 높음

계획 §3.3 194–198행. 실제 `use sv_parser`는 `src/verilog.rs:8–13`이다. 계획의 163–168행은 공개 문자열 파서의 인자와 본문이다. 나열된 함수만 감싸면 `Defines`·`Sources`·`parse_sv`가 남아 기본 빌드와 yosys 단독 빌드가 실패한다.

- `parse_files_meta`의 74–86,101–135행과 `parse_strs_meta`의 205–237행에서 SV 전용 초기화·파싱·캐시 정리를 함께 분기한다. `opts.defines`는 파일 함수에만 있다. 문자열 함수에는 `opts`가 없다. 두 경로 모두 fast 성공 시 기존 링크·top 선택을 유지한다. 비활성 경로는 실패한 파일까지 포함한 일부 모듈을 반환하지 않는다. 활성 경로의 매크로 전달·진단·파일별 rollback은 `tests/gzip_io.rs:350–382`와 `tests/verilog_fixtures.rs:390–419`가 사용한다.
- `read_to_string_maybe_gz`·`AssignEdge`·`Instance`·`Parameter` import(15–19행), `SV_PARSER_RUNS`와 `note_sv_parser_run`(265–272행)도 사용처와 같은 조건으로 둔다. 카운터는 `test`와 feature가 모두 필요하다. 비활성 쪽은 빈 wildcard 슬라이스를 넘기고, SV 전용 `mut`와 쓰지 않는 인자를 남기지 않는다.
- `SmolStrBuilder`는 `unescape`(425–445행), `PortConn`은 `link_instances`(1159–1166행)에도 쓰인다. `ModuleBuilder<T>`, `sort_ports`·`nets_named`·`net_named`, `unnamed_gate`, 범위 계산과 `collect_sources`는 공통이다. `src/verilog/fast.rs:16,621–643,729–755,1029–1033`이 이 경계를 확인해 준다.

### FE08 · 루트의 flate2 개발 의존성은 필수다 — 높음

계획 §3.3 226–228행의 두 번째 선택지로 `src/phys/flow.rs:1379`만 고치면 `tests/d2_export_tui_cli.rs:11`, `tests/gzip_io.rs:13–15`, `tests/phys_oasis.rs:10–11`, `tests/tui_bc_analysis.rs:11–12`에서 import가 실패한다. `DeflateEncoder`도 직접 사용한다. 루트 일반 의존성에서만 빼고 `[dev-dependencies]`에 `flate2.workspace = true`를 둔다. flow 테스트는 그대로 둔다. netlist의 개발 의존성은 별개다.

### FE09 · Stage 1B에서 lockfile을 갱신하기 전에 잠금 검증을 시작한다 — 높음

계획 첫머리 10행, §3.1 148행, §3.2 178행, §3.3 226–231행, §4 243–247,283행. 1A의 lockfile에는 새 멤버 6개와 해당 의존 간선이 없다. 패키지 구성이 바뀐 뒤 첫 `--locked` 명령은 갱신을 거부한다. `Cargo.lock:2342–2362`의 기존 루트 항목은 1B에서 `sv-parser`·`toml` 간선도 잃는다. `flate2`는 개발용으로 남아 루트 목록에 유지된다.

1B에서도 manifest 수정 직후 [`cargo update --workspace --offline`](https://doc.rust-lang.org/cargo/commands/cargo-update.html#update-options)을 실행한다. `--workspace`는 기존 외부 잠금을 우선 유지하며 `--offline`은 로컬 캐시로 해석을 제한한다. 허용 diff는 기존 루트 항목의 의존 목록 변경과 멤버 8개 추가다. 커밋 전에는 `176c144:Cargo.lock`과 **작업 트리**의 `Cargo.lock`을 비교한다. `HEAD`는 아직 1A다. 외부 350개는 `source`가 있는 패키지의 `(name, version, source, checksum)`으로 비교하거나 `git diff 176c144 -- Cargo.lock`에서 외부 항목 차이가 없는지 확인한다. 이름·버전만으로는 요구한 해시 비교가 빠진다.

### FE10 · 최종 게이트를 실행 시점과 완료 조건에 맞춘다 — 높음

계획 첫머리 20–25행, §3.3 230행, §4 249–274행.

- `cargo package --locked --list -p sililand`는 [목록을 출력하기 전](https://doc.rust-lang.org/stable/nightly-rustc/src/cargo/ops/cargo_package/mod.rs.html#304-306) [Git 변경을 검사](https://doc.rust-lang.org/stable/nightly-rustc/src/cargo/ops/cargo_package/vcs.rs.html#255-269)한다. 1B 커밋 전에는 `Cargo.toml`과 `src/lib.rs` 등이 수정돼 있다. 이 한 명령과 clean 검사를 커밋 뒤에 두거나, 커밋 전 목록에만 `--allow-dirty`를 붙인다.
- `cargo tree`·`cargo package`의 `Select-String`은 일치 행을 표시한다. 명령 자체가 실패해도 표준 출력이 빌 수 있다. 먼저 명령 성공(`$LASTEXITCODE -eq 0`)을 확인하고 그 출력의 매치가 0건인지 본다. 이 순서면 별도 검사 스크립트가 필요 없다.
- 첫머리에서 각 조합의 단독 `check`와 `test`를 요구했다. §4에는 netlist의 `test --features sv-parser`, `test --features yosys`, `check --all-features`, timing의 `check --features vcd`가 빠졌다. 기존 형식의 `cargo <check 또는 test> -p <패키지> --locked`에 각 옵션을 붙인다. 워크스페이스 전체 실행에서는 루트가 세 feature를 켜므로 단독 실행과 결과가 다를 수 있다.

## 2. 보완 권고

### RE01 · fast 파서의 실패 원인을 단정하지 않는다

계획 §3.3 196행과 §5 294행. `src/verilog/fast.rs:34–38,56–60,131–147`은 파일 열기·읽기 실패와 잘못된 UTF-8도 `Fallback`으로 보낸다. 없는 파일에 feature를 켜라고만 안내하면 원인을 찾기 어렵다. `defines`가 있을 때는 feature가 필요하다고 명시하고, 일반 fallback에는 경로와 함께 `could not parse structural Verilog. Check the input or enable sv-parser for RTL.` 정도로 쓴다. 재시도·사전 파일 검사·새 상태는 필요 없다.

### RE02 · 호출자가 없는 공개 경로와 중복 헬퍼를 줄인다

계획 §3.1 133,139–146행. `CtsReport::record`(`src/sta/cts.rs:118`)는 `src/sta/timing.rs:146`만 호출한다. 둘 다 timing에 들어가므로 `pub(crate)`로 둔다. `DieColumns`는 공개 반환형으로 scene에 두되 앱의 `phys::die_map`에서는 `ROW_CHUNK`만 추가로 재노출해도 된다. `src/render/pixel.rs:82–84`는 타입을 추론한다. `src/phys/spef.rs:66,99,114–120`의 `strip_one_bus_bit`는 `src/phys/cross_probe.rs:222–228`과 본문이 같아 core의 `strip_bus_bit`으로 합칠 수 있다. §2.2의 `[profile.ci]`와 §4의 별도 프로필 확인도 두 워크플로의 사용처가 없어 생략할 수 있다.

### RE03 · sync-version은 현재 TOML 서식에 맞춰 섹션별로 처리한다

계획 §3.2 172–176행. `scripts/sync-version.mjs:15–25`의 기존 정규식은 상속 후 버전을 찾지 못한다. `[workspace.package]`에서만 기준 버전을 읽고, 루트·실재하는 멤버의 `[package]`에서 `version.workspace = true`를 확인한다. `[workspace.dependencies]` 안에서 `path = "crates/…"`가 있는 인라인 항목의 `version` 값만 바꾼다. 상속 누락은 파일명을 출력하고, 경로 버전 차이는 기존 `--check`와 쓰기 분기에 합친다. 새 파서나 전역 치환은 필요 없다.

계획 §2.2 표본과 루트 manifest를 합친 메모리 문자열에서 LF·CRLF 각각을 시험했다. 기존 식은 상속 버전을 읽지 못했고, 섹션을 나눈 식은 `0.7.0`을 읽었다. 경로 8개의 버전만 시험 치환한 후 값을 되돌리자 원문과 일치했다. `scripts/npm.test.mjs:13–40`은 실제 `--check`와 npm 6종을 검사하므로 기존 세 테스트를 유지한다.

### RE04 · 호출 수와 README의 워크스페이스 설명을 맞춘다

계획 §1 41–45행, §2.2 103행, §3.3 229행. `DieMap::build(` 실제 호출은 **16곳**이다. `src/phys/mod.rs:542` 한 곳과 `tests/phys_die_map.rs:215,235,237,244,268,284,341,433,454,544,565,577,594,629,690`의 15곳이다. `src/phys/die_map.rs:3`의 문서 링크와 테스트 546,719,744행의 출력 문자열은 따로 고친다. 기존 캐시 메서드 네 호출(`src/phys/def_lef.rs:259,282`, `src/phys/gds.rs:235`, `tests/phys_die_map.rs:293`)은 유지한다.

`README.md:359,365,367`에서 VCD의 실제 위치, workspace 검증 명령, 새 자유 함수의 전체 경로를 함께 적는다. `src/phys/congestion.rs:11`의 문서 링크는 `crate::DieMap`으로 바꾼다. scene의 외부 직접 의존성은 §2.1대로 `smol_str` 하나다(`src/scene.rs:3`). `Cargo.toml:11–21`의 제외 항목은 9개다.

## 3. Added guards 및 과설계 감사

§5의 세 행과 본문에 흩어진 분기·가시성·검증을 함께 봤다. 삭제 대상은 계획의 추가분이다. 기존 테스트는 모두 보존한다.

| 추가할 항목 | 일상적인 발동 조건 | 사용자가 보는 결과 | 유지·삭제 |
|---|---|---|---|
| Stage 0 → 1A → 1B와 커밋별 검증 | 변경 도중 회귀 원인을 찾는다 | 경계 정리, 공통 계층, 나머지 분리 중 처음 깨진 지점을 찾을 수 있다 | 유지. FE01–10 적용 |
| core와 이름·메타데이터 이동 | 여러 파서가 같은 설계와 압축 파일을 읽는다 | 타입을 변환하거나 앱을 가져오지 않고 조합한다 | 유지. 별도 gzip 플래그 생략 |
| scene 별도 크레이트 | STA만 쓰거나 레이아웃 장면을 만든다 | 전자는 Camera·Primitive를 제외하고 후자는 기존 고유 메서드를 쓴다 | 유지. core 통합도 고유 메서드를 보존하나 STA에 장면 코드가 들어간다 |
| liberty·netlist 분리와 dev 의존성 | 구조 넷리스트만 읽거나 Liberty를 붙여 비교한다 | 일반 빌드는 Liberty를 강제하지 않고 차등 테스트는 기존 셀 해석을 확인한다 | 유지 |
| spef 별도 크레이트 | STA에서 RC 요약만 읽는다 | timing·화면 없이 SPEF를 쓴다 | 사용자 확정으로 유지. 약 420행의 별도 패키지 비용은 있으나 미래 RC 트리 추상화는 생략 |
| vcd·timing·phys와 루트 오버레이 | 파형, 타이밍, 물리 레이아웃을 독립 소비한다 | 필요한 파서만 가져오고 앱에서는 같은 오버레이를 본다 | 유지. phys의 TOML·serde는 프리셋에 필요 |
| 루트 별칭과 명시적 재노출 | 기존 CLI·테스트·외부 코드가 `sililand::…`를 쓴다 | 기존 경로를 유지한다 | 유지. 중복 glob과 명시 import 혼합은 삭제 |
| `build_die_map`과 루트 `die_blend` | 맵을 직접 계산하거나 화면 줌을 바꾼다 | 직접 생성만 자유 함수로 바꾸고 캐시·렌더 호출은 그대로 쓴다 | 유지. 호환 trait·래퍼 생략 |
| `TrackedFile`과 숨긴 `ReadCounterGuard/install_read_counter/read_counter/open_tracked/open_buf_tracked` | 로더가 파일을 읽고 TUI가 진행량을 표시한다 | 압축 파일의 디스크 바이트 집계와 기존 읽기 동작을 유지한다 | 유지. 내부 enum·CountingFile은 비공개 |
| 숨긴 `Scene::empty`, `VIEWPORT_ITEM_BUDGET/query_viewport_budgeted_into` | 큰 레이아웃을 이동·확대한다 | 버퍼 재사용과 선택 가능 항목 보존이 유지된다 | 유지. 기존 65,536 기준 외 상한 생략 |
| 숨긴 `ROW_CHUNK/DieColumns/columns/shade` | 픽셀 렌더러가 die를 행 단위로 그린다 | 기존 색상과 행 처리 경로를 쓴다 | scene 공개 유지. 앱의 추가 타입 별칭 삭제 |
| 숨긴 `LibExpr/parse_lib_expr`, 공개 `collect_files` | 셀 시뮬레이션, flow·Yosys 디렉터리 입력 | 분류기와 같은 식을 평가하고 기존 소스 목록을 쓴다 | 유지. `src/sim/liberty_eval.rs:7,165–176`, `src/phys/flow.rs:205` |
| `record`의 `pub` 또는 `#[doc(hidden)] pub` | 외부 호출 없음 | 공개하지 않아도 CTS 결과가 같다 | 삭제. RE02 |
| `sv-parser`, 매크로·fallback 거절 | 최소 빌드에서 매크로 또는 지원 범위 밖 입력을 준다 | 일부 모듈을 성공으로 돌려주지 않고 경로와 조치가 나온다 | 유지. RE01 |
| `yosys`와 `vcd` feature | JSON 입력이나 VCD 토글 분석이 필요하다 | 선택한 기능만 추가된다. 앱은 셋 모두 활성화한다 | 유지. `ActivitySource::Vcd`와 공통 타입은 항상 제공 |
| 차등·위치 테스트 cfg, 최소 빌드 테스트 | 파서 단독 또는 전체 테스트를 실행한다 | SV 경로의 기존 비교와 최소 경로의 성공·실패를 각각 확인한다 | 유지. `fast.rs:1598`의 키워드 정렬은 SV 없이도 실행 가능 |
| 상속·path 버전 검사와 쓰기 | 릴리스 버전이 일부 파일과 다르다 | `--check`는 해당 파일로 실패하고 일반 실행은 경로·npm 버전을 맞춘다 | 유지. RE03 |
| resolver·공통 lint·lockfile·offline | 멤버 추가 후 빌드한다 | 동일한 edition·안전 규칙을 쓰고 외부 변경을 발견한다 | 유지. `--offline`은 lockfile 갱신 시 사용 |
| `--workspace`, 단독 조합, tree·목록 검사 | 전체 CI나 최소 조합을 검증한다 | 앱이 켜 준 feature에 가려진 실패와 의존성 유입을 찾는다 | 유지. FE10 |
| 릴리스 `-p sililand` | 6개 타깃 빌드가 실행된다 | 같은 위치에 루트 바이너리가 생긴다 | 유지 가능. 기본 선택도 루트이므로 별도 차단 효과 설명은 삭제 |
| `[profile.ci]`와 추가 `cargo check --profile ci` | §4에서만 별도 프로필을 호출한다 | 로컬에 다른 프로필 빌드가 하나 더 생긴다. 두 워크플로는 쓰지 않는다 | 둘 다 삭제 권고. 기존 CI·벤치·릴리스 검증 유지 |
| `RUSTC_WRAPPER=""`와 외부 폴더 smoke | 로컬 최종 검증을 실행한다 | 래퍼 없이 버전과 내장 레슨 목록을 확인한다 | 해당 세션에서 유지. 전역 설정 변경 생략 |
| 기존 크기·8 ms·npm·clean 검사 | 분리 후 최종 검증한다 | 메모리·속도·배포 회귀와 남은 변경을 확인한다 | 요청된 검증으로 유지. 새 영수증·락·상태·캡 생략 |

## 4. 규모 및 작업 지시 문구

**핵심 작업은 기존 구현의 소유 위치, 호출 경로와 패키지 구성을 바꾸는 일이다.** 아래는 변경할 줄의 추정치다. 순수 이동과 자동 생성된 lockfile, 테스트는 별도로 센다. 예컨대 `src/verilog.rs` 1,308행, `fast.rs` 1,602행, `yosys.rs` 808행의 합은 3,718행이지만 대부분 이동이다.

| 단계 | 계획 / 중단선 | 대조한 변경량 | 판단 |
|---|---:|---|---|
| 0 | 180 / 540 | 이름·메타데이터·가시성 40–55, IO·die 45–65, 오버레이·모듈 연결 40–60, 의존성 1행. 약 125–180행 | 적정. 별도로 호출 15개, VCD 분리와 Lesson 4 지역 헬퍼를 포함한 테스트 수정 약 45–75행 |
| 1A | 160 / 480 | 루트와 멤버 2개 manifest 75–95, 모듈·파사드 15–25, 버전 검사·워크플로 40–60. 약 130–180행 | 적정. 버전 검사에 별도 파서 도입 불필요 |
| 1B | 280 / 840 | 멤버 6개와 루트 manifest 115–145, import·경로 55–75, cfg·분기 45–70, 루트 파사드 55–90. 약 270–380행 | 280은 하단. 기존 재노출 재사용 시 가능하다. 최소 경로 테스트와 fixture 수정 약 25–45행 별도 |

- §1의 `src/` 91개·50,531행은 일치한다. `tests/*.rs` 73개에 벤치 1개를 더하면 74개 대상이다. `tests/common/gds_gen.rs`는 공유 파일이다. Windows debug 기준 `#[test]` 923개에서 Unix 전용 5개를 빼면 918개다. 일반 ignore 15개와 `tests/cross_section.rs:1336–1341`의 debug ignore 1개를 빼면 실행 대상 902개로 기준선과 맞는다.
- §6의 작업 지시 형식과 §7의 사용자 영향 기준에 맞춰 첫머리의 Goal·Size·Don't·Done when·Objections는 유지한다. 계획 §3.1의 파일명 대안은 `src/name.rs`와 `src/scene_die_map.rs`로 확정하고, “기존 pub use 전부 유지”는 “루트에서 기존 경로를 보존하고 멤버에서는 앱 참조를 제거한다”로 좁힌다. 중복 호환 계층을 만들 이유가 없다.
- §5의 Stage 2·별도 저장소·미디어 통합·에러 타입 변환·임시 파일 정리 유보는 사용자 영향을 구체적으로 적었다. 면책 문구를 덧붙일 필요가 없다. 304행은 “이번 배포는 바이너리와 npm이므로 루트 패키지 파일 목록까지만 확인한다”로 충분하다. [`--no-verify`](https://doc.rust-lang.org/cargo/commands/cargo-package.html#package-options)는 검증 빌드를 건너뛰는 옵션이다.
- 기준 트리의 계획서는 미추적 파일이었다. 최종 clean 판정 때 계획서·검수서의 처리 범위를 구현 diff와 구분한다. clean 조건 때문에 다른 작업 파일을 삭제하거나 일괄 스테이징하지 않는다.

## 5. 확인 완료(이상 없음)

### 크레이트와 공개 API

- **core·liberty** — `src/ir.rs:7–24,145–206,299–364`의 ID·설계 타입과 동등성 구현은 함께 이동한다. `src/liberty.rs:13–18,662–672`의 `SeqCells`와 `LibExpr`는 공개 타입만 사용한다. `src/sim/circuit.rs:18–21`은 sim 재노출을 그대로 쓸 수 있다.
- **IO** — `src/io.rs:154–198`의 스레드 카운터와 `Drop`을 한 core에 두면 `src/tui/loading.rs:60,547–550`과 파서들이 같은 카운터를 쓴다. 외부에서 `CountingFile`이나 `TrackedFile` variant를 직접 매치하는 곳은 없다.
- **scene·phys** — `src/phys/hier.rs:37–153`, `cross_section.rs:150`, `drc.rs:50–61`의 구현은 타입과 함께 phys에 남는다. `query_viewport` 43, `query_viewport_into` 11, `overview_scene` 8, `export_scene` 45, `append_to_scene` 13으로 호출식 합계 120곳이다.
- **die_blend** — 호출식은 8파일 16곳이다. `src/render/labels.rs:586,1180`, `pixel.rs:40`, `src/tui/view.rs:559` 및 `tests/{die_map_perf,doc_assets,phys_die_map,v2_visual_e2e,v3_label_e2e}.rs`에서 기존 시그니처로 충분하다.
- **phys 내부** — `src/phys/mod.rs:70–88,183–197,228,265–287,323`의 비공개 필드와 BVH, `hier.rs:654,730`의 변환 헬퍼, `gds.rs:89–101,142,605`의 OASIS 공용 구현, `pdk.rs:68,100,222,275–296`의 내부 타입은 승격할 필요가 없다.
- **SPEF·CTS** — `src/phys/spef.rs:31–39,84–104`의 비공개 인덱스는 `lookup`이 감춘다. `src/sta/cts.rs:34–96,205`의 공개 값과 메서드로 그릴 수 있고, `src/sta/overlay.rs:274,600,617,809–869`의 `Mark/Sch/Phys`는 루트 내부에 남는다.
- **power·VCD** — `src/power/activity.rs:9–42`의 고유 구현은 `ActivityMap`과 함께 timing에 남는다. `src/vcd/mod.rs:379–393,480–535`와 `link.rs:19`가 공개하는 데이터와 메서드로 `overlay.rs:64–90`와 `tests/congestion_power.rs:603–667`을 지원한다.
- **파사드** — `src/main.rs:7–35`, `benches/sililand_bench.rs:14–28`, `tests/`의 import를 대조했다. `io/ir/scene/liberty/verilog/yosys` 별칭과 `sim::SimMetadata` 재노출은 맞는다. `sta`의 `StaBundle`·파서와 `power/vcd`의 기존 overlay 모듈·함수·색 상수는 각각 `src/sta/mod.rs:15–55`, `src/power/mod.rs:8–23`, `src/vcd/mod.rs:4–22`가 기준이다.
- **Rust 2024** — 현행 `rustc -W help`에서 `unused_imports/unused_mut/unused_variables/dead_code/private_interfaces/ambiguous_glob_reexports/hidden_glob_reexports`는 warn, `missing_docs/unnameable_types`는 allow다. `Cargo.toml:52–53`은 unsafe만 금지한다. `-D warnings`가 allow 항목이나 `rust-2024-compatibility` 전체를 일괄 활성화하지 않는다. `#[doc(hidden)]`은 가시성을 바꾸지 않는다.

### Cargo와 검증 명령

- **resolver와 잠금** — 기존 `Cargo.toml:4`의 [Edition 2024 기본 resolver](https://doc.rust-lang.org/cargo/reference/resolver.html#resolver-versions)는 이미 3이다. `Cargo.lock:991,1135,1981,2482,2661`에서 다른 네 간선이 `thiserror 2.0.21`을 유지하므로 Stage 0은 루트 2359행만 제거하면 된다.
- **앱 의존성** — `src/phys/flow.rs:18–21,947`의 anyhow·notify·serde·serde_json과 `src/pnr/def_export.rs:15`의 smol_str은 유지한다. `sv_parser`는 `src/verilog.rs:8`, `toml`은 `src/phys/pdk.rs:142`, 일반 `flate2`는 `src/io.rs:13–15`와 `src/phys/oasis.rs:10`로 이동한다. `thiserror` 직접 사용은 없다.
- **최소 트리** — [여러 `-p`와 기본 feature 비활성화](https://doc.rust-lang.org/cargo/reference/features.html#command-line-feature-options)는 유효하다. [`cargo tree` 기본 출력](https://doc.rust-lang.org/cargo/commands/cargo-tree.html#feature-unification)은 dev도 포함한다. 선택된 netlist의 dev는 liberty·flate2이고 루트 criterion·gds21은 선택 밖이다. 런타임·빌드 의존성만 따로 볼 때는 `-e normal,build`를 쓴다.
- **실제 버전** — `Cargo.lock:800,2389–2396`와 캐시 manifest를 대조했다. `smol_str 0.3.7`의 `std`는 `serde_core?/std`만 지정하며 serde를 활성화하지 않는다. `flate2 1.1.11`의 `rust_backend`는 miniz_oxide 경로다. phys의 serde·toml은 두 번째 금지 목록 밖이다.
- **명령 범위** — §4의 루트 fmt, workspace clippy·test·bench, `-p` 단독 check·test, release build와 사용자 지정 ci 프로필 문법은 유효하다. [루트 패키지가 기본 대상](https://doc.rust-lang.org/cargo/reference/workspaces.html#the-default-members-field)이므로 빌드의 `-p sililand`는 선택을 명시한다. `src/main.rs:39–40,738–742`가 `--version`과 `lab --list`를 받는다.
- **패키지 목록** — [Cargo의 하위 패키지 제외 규칙](https://doc.rust-lang.org/cargo/reference/manifest.html#the-exclude-and-include-fields)에 따라 각 `crates/*/Cargo.toml`이 있는 디렉터리는 루트 목록에서 제외된다. `Cargo.toml:17–20`은 계획서·검수서도 제외한다. 별도 `"crates/"` 패턴은 불필요하다.

### CI·릴리스·fixture와 불변식

- **워크플로** — `.github/workflows/ci.yml:36,43–58` 및 `.github/workflows/release.yml:36,43–50,127–140`의 루트와 target 디렉터리가 같다. [고정 버전 rust-cache](https://github.com/Swatinem/rust-cache/blob/d1527c8f67ef9af357290475d4af4b0fab8f12e0/README.md#cache-details)는 하위 manifest와 lockfile도 키에 반영한다. 멤버별 cache 단계는 필요 없다.
- **바이너리** — [zigbuild의 Build 인자](https://github.com/rust-cross/cargo-zigbuild/blob/main/src/build.rs#L10-L20)와 [패키지 선택 전달](https://docs.rs/cargo-options/latest/src/cargo_options/build.rs.html#56-61)에 `cargo zigbuild --release --locked -p sililand --target "$MATRIX_TARGET"`이 맞는다. `release.yml:142–176`과 `scripts/build-npm.mjs:11–41,112–128`의 6개 대상·파일명이 일치한다.
- **npm** — `package.json:14–21,39–52`와 플랫폼 6종은 모두 `0.7.0`이다. `scripts/postinstall.mjs:171–195`의 개발 저장소 판별과 배포 패키지 탐색은 유지된다. `scripts/npm.test.mjs:42–95`의 두 설치 테스트와 `release.yml:224–256`의 태그·바이너리 검사도 같은 경로를 쓴다.
- **fixture** — `src/phys/pdk.rs:26–28`의 프리셋 3개는 폴더째 이동한다. `src/main.rs:1281`과 `tests/cli_validation.rs:188`, `tests/gzip_io.rs:197`, `tests/techmap_integration.rs:93`이 외부 경로 4곳 전부다. `src/phys/def_lef.rs:1410–1412`의 `../../../fixtures/`와 `src/verilog/fast.rs:1071`·`src/yosys.rs:759`의 `.join("../..")` 계산도 맞다.
- **루트 자산** — `src/lab.rs:31–63`의 `include_str!`·`include_bytes!`, `src/phys/flow.rs:1540`과 TUI 테스트는 루트에 남는다. `README.md:256`의 유일한 `src/` 경로는 `src/tui/modals.rs:31`이다. `tests/doc_assets.rs:55–85` 기준으로 README의 SVG 9개와 PNG 1개의 실제 경로와 파일 시작·종료 형식을 대조했다.
- **크기 7종** — `src/vcd/mod.rs:548–549`의 `LogicVal` 24 B와 튜플 32 B, `tests/phys_hier_perf.rs:34–45`의 `PhysShape/CellRef/SceneItem/Primitive` 상한 56/96/64/48 B, `tests/phys_die_map.rs:176–215,548`의 타일 슬라이스 상한 262,144 B가 맞다. 별도 `BvhNode` 28 B 테스트(`src/phys/mod.rs:663–666`)도 유지한다.
- **성능** — `tests/die_map_perf.rs:285–300,311–338`은 예열 3회 뒤 15회 중앙값을 구하고 release에서 `fresh < 8.0`을 검사한다. §4의 `--test die_map_perf -- --ignored --nocapture`는 이 테스트만 선택해 자산을 다시 쓰지 않는다.
