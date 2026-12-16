# `sililand` Wave 2 (Phase G) 성능 최적화 구현 계획서 (v2.0): 스트리밍 · 1-워커 비동기 · 제한 병렬

```text
Goal: `v0.8.1` (`main @ f4ee857`, Phase F 완료) 위에서 잔존하는 전체 파일 버퍼링·DOM/토큰 적재(SDF/SAIF/`report_power`/SDC/Timing/DRC/Yosys), Liberty 바이트 단위 스킵, VCD·Compare·CrossProbe 메모리, OASIS `Rep::Grid` 즉시 전개, SPEF 단일 스레드 inflate, 기동 사이드카 블로킹, 단일 스레드 BVH/`DieMap`/Sixel/다중 입력을 스트리밍·압축 표현·1-워커 비동기·제한 병렬로 전환한다.
Size (테스트·문서·lockfile 제외, 구현 코드 추정; 3x 도달 시 중단 후 보고):
  - G0  (워크스페이스 `memchr` 간선 · `Cargo.lock` 1회 갱신): core ~10줄 (3x: 30줄)
  - G1  (`sililand-timing` 5파서+`lib.rs` 스트리밍 + `drc.rs` + `SdfIndex`/`DrcIndex`): core ~660줄 (3x: 1,980줄)
  - G2B (`sililand-liberty` `memchr` 스킵·`want_seq` + `yosys.rs` 스트리밍·UTF-8 검증): core ~360줄 (3x: 1,080줄)
  - G3A (`cone.rs` 마무리 + `compare.rs` CSR + `sililand-spef` 2스레드): core ~340줄 (3x: 1,020줄)
  - G2A (`sililand-vcd` 패킹·스코프 트리·필터 로드 + 소비자 + `LoadConfig`/`main.rs` 연결): core ~560줄 (3x: 1,680줄)
  - G3B (`cross_probe.rs` 지연 역매핑 + `hier.rs` 정비 + OASIS `PhysGeom::Repeated`): core ~540줄 (3x: 1,620줄)
  - G4A (1-워커 점진 백그라운드 사이드카 로딩 + F5A 단일 슬롯 병합): core ~280줄 (3x: 840줄)
  - G4B (제한 `std::thread::scope` 병렬화: `FlatBvh`/`DieMap`/Sixel/다중 Verilog/다중 Liberty): core ~220줄 (3x: 660줄)
  - G4C (`Search` 디바운스 협력적 타임슬라이싱 `SearchCursor`): core ~150줄 (3x: 450줄)
  - 합계 (확정안 `D3=보류, D4=A, D5=A, D6=A, D7=A`): core ~3,120줄 (9커밋; `G3B` 이후 `D3` 실측 게이트는 별도)
Don't:
  - `sililand*` 9개 패키지 내 `unsafe` 코드 금지 (`unsafe_code = "forbid"`, `memmap2` 금지)
  - `D3` 미승인 상태에서 `f4ee857:Cargo.lock` 대비 외부 패키지 `(name, version, source, checksum)` 양방향 차집합 발생 금지 (`G0`의 로컬 간선 3건 갱신만 허용; `rayon`·`tikv-jemallocator`·`zstd`·`parking_lot`·`crossbeam-channel`·`mimalloc` 신규 도입 금지)
  - `G1`–`G4C`에서 `Cargo.toml`·`Cargo.lock` 수정 금지 (버전 인상은 Phase G 완료·릴리스 시점에 별도 수행)
  - `[profile.release]`를 `panic = "abort"`로 변경 금지 (`src/tui/loading.rs` 워커 패닉 복원 유지)
  - 전체 내보내기(`export`/`e`)를 뷰포트나 요약 카드로 조용히 대체 금지; 표현·할당 불가 시 `File::create` 전에 오류 반환
  - 임의 줄 수/파일 크기/중첩 깊이/위반 수 상한, `--jobs` 플래그, 영수증·파일 락·저널, SDF timing-path 단독 필터링, 테스트 전용 새 공개 API(`FG01`) 추가 금지
  - 기존 테스트 삭제·완화 금지 — 단, 아래 명시적 계약 변경 2건만 동일 기하·동작 검증으로 이전: (1) `D4=A` 공개 필드 비공개화(`VcdData`·`CompareMap`·`CrossProbeMap`) 및 `PhysGeom::Repeated` 도입에 따른 접근자/전개 헬퍼 이전, (2) `G3B-03`의 `GRID_EXPANSION_MAX` 삭제에 따른 `tests/perf_f3_phys.rs:347-380` 3건 이전(`1,000,001` 로드 성공, 최대 격자 `export_scene` 사전 거절, 3×2 좌표·순서 동등성, `FG12`)
  - `G1`–`G3A`에서 `src/main.rs` 수정 금지 (G1–G3 단계의 `src/main.rs` 통합 소유자는 `G2A` 단독; `G4A`가 비동기 사이드카로 후속 수정)
  - `git push`, `rm -rf`, `crates.io`/`npm` 퍼블리시 금지
Done when:
  - `G0`–`G4C` 각 커밋이 개별 빌드되고, `G0`에서 로컬 3개 패키지에 `memchr`가 각각 1회 추가되며 `G0`–`G4C` 전 구간에서 `f4ee857:Cargo.lock` 대비 외부 4튜플 양방향 차집합 0건(`G1`–`G4C`는 `G0` 대비 `Cargo.lock` 동결)
  - `§4.1`의 모든 명령이 직후 `$LASTEXITCODE` 검사와 함께 exit 0으로 통과 (개별 8개 패키지 `check`/`test`, `netlist` 4조합·`timing` 2조합 `check`/`test`, `bench --no-run`, `release` 빌드, 릴리스 `--ignored` 필터별 1건 이상 실제 실행 확인, `size_of`/`size_of_val` 8종·10개 단언 유지, `cargo package --locked --offline --list` 금지 문서 0건, `sync-version --check`, `npm.test.mjs`, `cargo tree --locked --offline --target all -e normal,build -i cc -i psm -i stacker` exit 0 + 빈 stdout)
  - `§4.2`의 신규 루트 통합 테스트 8개 파일 + 각 소유 모듈 내부 단위 테스트(`FG01`) 전부 통과
  - `G3B` 이후 `D3` (`mimalloc` `musl`) 실측 게이트 판정 기록 (채택 시에만 별도 커밋)
Objections: §5 (Added guards / Left out, and the result / For the owner) 및 §6 (Codex 검수 `FG01`–`FG22` / `RG01`–`RG08` 반영 추적표) 참조
```

---

## 1. 기준선 · 실코드 보정 · 확정 정책 · 실행 DAG

### 1.1 기준선
- **기준 커밋**: `main @ f4ee857` (`v0.8.1`, Phase F `F0`–`F5B` + 마무리 패치 `9cf8e65` + 릴리스 `f4ee857` 반영 완료).
- **툴체인 / 린트**: `rustc 1.99.1 (58cf8f9c3 2026-10-13)`, Rust Edition `2024`, `[workspace.lints.rust] unsafe_code = "forbid"` ([Cargo.toml](file:///C:/Users/user/source/sililand/Cargo.toml#L11-L12)), MIT.
- **테스트 기준선 (`v0.8.1`)**: `cargo test --workspace --locked --offline` — **98 suites, 971 passed / 0 failed / 17 ignored**; `die_map_perf` **7.44 ms** (fresh raster), `reused_scratch` **6.47 ms**, `perf_f1_schematic_netlist` 30,000비트 버스 **1.46s**.
- **`Cargo.lock`**: 총 **359**개 (워크스페이스 9개 + 외부 **350**개). `cargo tree --locked --offline --target all -e normal,build -i cc -i psm -i stacker` exit 0 · 빈 stdout (`nothing to print` 경고).
- **v2.0 개정 근거**: v1.0(465행, blob `7a4cc42cd2c3e5626e03bbdde5ffa7270d437514`)에 대한 Codex(`gpt-6.3-astra`, `xhigh`, `anti-defensive-build`) 독립 정적 검수([REVIEW_G_PERF.md](file:///C:/Users/user/source/sililand/docs/REVIEW_G_PERF.md))의 필수 수정 `FG01`–`FG22`(22건), 보완 권고 `RG01`–`RG08`(8건), §3 가드·문구 감사를 전부 반영했다. Phase G 성능 변화는 동일 입력·압축률·기기·`--release` 빌드에서 전·후 실측한다.

### 1.2 Phase F 이후 실코드(`f4ee857`) 대조로 보정된 사항 (`RG08`)
| 항목 | 이전 문서 표기 | 현재 실코드 (`f4ee857`) |
|---|---|---|
| `src/schematic/cone.rs` | `Vec<Vec<_>>` 7배열 → CSR 전환 필요 | **이미 CSR 완료** (`F1` `324d762`: `[Csr; 11]`, 소유형 `Graph`, `BitGroups`/`BitKey`, 에포크 마크, `App.cone_graphs` 2슬롯). 남은 항목은 넓은 오프셋·빈 CSR 절약·2패스 빌드·`push` 스크래치·미분할 `BitGroups` 빠른 경로 |
| `crates/sililand-phys/src/hier.rs` | `VIEWPORT_ITEM_BUDGET` 정비 | 이미 `VIEWPORT_ITEM_BUDGET = 65_536` 존재. 남은 결함 **6건**(`max == 0` 이중 순회, 0폭/0높이 캔버스 전체 순회, 미색인 셀 무출력, `ref_hits` 매 셀 할당, `u64`/`u128` `admit_run` 부재, `export_scene` 전개 비용 검사 부재)을 `G3B-02`에서 수정하고, 선택 가능 항목·`summary_box` 무제한은 `D6=A`로 유지 |
| 파일 경로 및 심벌명 | `src/phys/{cross_probe,drc}.rs`, `SaifData`/`PowerReport`, `sililand-scene/die_map.rs`, `FlatBvh::build`, `parse_verilog_files` | `crates/sililand-phys/src/{cross_probe,drc}.rs`, `saif`/`report_power` 둘 다 **`ActivityMap`** 반환, `build_die_map`은 **`crates/sililand-phys/src/die_map.rs:30`**, `ShapeIndex::build`/`:294`·`FlatBvh::add_tree`/`:411`, `parse_files_meta` (`verilog.rs:79`) |
| `G1` 파일 수 | `sililand-timing` 6파서 | `sililand-timing` 6파일 = **파서 5개**(`sdf`, `sdc`, `timing`, `saif`, `report_power`) + `lib.rs`, `drc.rs`가 6번째 파서 |
| `sililand-vcd` 의존성 | `foldhash` 미확인 | `F0`에서 이미 `foldhash.workspace = true` 추가됨(현재 4개 `.rs`에서 미사용) |
| `LoadConfig::load` / `load_design` | 별도 언급 없음 | [src/tui/mod.rs](file:///C:/Users/user/source/sililand/src/tui/mod.rs#L118-L120)와 [src/main.rs](file:///C:/Users/user/source/sililand/src/main.rs#L1285-L1287)가 `load_with_sim_meta()`에 위임해 `export`/`pnr`/`layout`/`flow`도 `SeqCells`·`yosys_cell_params`를 만든 뒤 버림 → `G2A-05`에서 분리 |
| `src/main.rs:336` `--timing` | `StaBundle::load`로 묶여 보임 | `load_timing_with_cts` 부재로 `read_to_string_maybe_gz` + `parse_timing_with_cts` 직접 호출 중. 또한 `load_timing → parse_timing → parse_timing_with_cts`가 `CtsBuilder::record`를 실행 후 버림(`FG03`) |
| `ActivityMap::from_vcd_filtered` | `F2` 추가, `F5A` 연결 예정 | [src/tui/analysis.rs](file:///C:/Users/user/source/sililand/src/tui/analysis.rs#L247)가 `from_vcd` 유지 중(히트맵 색상은 [src/power/overlay.rs](file:///C:/Users/user/source/sililand/src/power/overlay.rs#L249-L269)가 가시 `hits` 최댓값으로 계산) |
| 이동된 줄 번호 | `phys:112`, `design:143/193`, `event_loop:633-655`, `inspector:906-938`, `overlay:777-785,1002-1015`, `analysis:381-386` | `LayoutState.phys:115`, `CompareState.design:146`, `App.design:211`, `event_loop:705-735`, `inspector.rs:978-1011`, `overlay.rs:905-934,1187-1210` (+ `sdf_ns:546-556`), `analysis.rs:418-420` |

### 1.3 소유자 확정 정책 (`D3`–`D7` 및 `G4A` UX)
아래 정책은 소유자 확정 및 독립 검수(`REVIEW_G_PERF.md` §4.3)에서 유지 판정을 받았다.

| ID | 항목 | 확정안 |
|---|---|---|
| **`D3`** | `mimalloc` (`#[cfg(target_env = "musl")]`, `src/main.rs` 전용) | **보류 (`G3B` 이후 실측 게이트)** — `G0`–`G4C` 외부 패키지·feature 동결. 채택 시에만 별도 opt-in 커밋으로 `README.md:3`·`package.json:4`·`.github/workflows/release.yml:135` 갱신 |
| **`D4`** | Wave 2 공개 API 범위 & 릴리스 버전 | **안 A: `0.9.0`** — `VcdData` 패킹·스코프 트리, `CompareMap` CSR, `CrossProbeMap` 지연 역매핑, `PhysGeom::Repeated` 4개 경계만 변경. `SdfData` `f64`, `DrcReport` 구조체, 기존 공개 로더·실행 함수 유지 |
| **`D5`** | `Search` 비블로킹 UI 전략 (`G4C`) | **안 A: 디바운스 협력적 타임슬라이싱 `SearchCursor`** — 50 ms 디바운스 + 3–4 ms 양보 목표(256회 방문마다 시각 확인), 헤드리스 동기, `Enter` 확정. 설계·레이아웃 `Arc` 복제·추가 스레드 없음 |
| **`D6`** | `hier.rs` 선택 가능 항목 예산 (`G3B`) | **안 A: 최소 정비** — `G3B`에서 `input.rs` 미수정(`G4C`의 검색 열기 변경은 허용). 선택 가능 항목·`summary_box` 유지(선택 가능한 거대 반복의 비용은 남음) |
| **`D7`** | VCD 필터 로드 & `Max TC` 표시 범위 (`G2A`) | **안 A** — `export --vcd`만 2패스 필터 로드(`open`/`open_layout`은 전체 `load_vcd` 유지, 사유 `G2A-04`). `analysis.rs`에 `from_vcd_filtered` 연결(`Max TC`는 링크된 모듈 기준; 히트맵 색상은 가시 `hits` 기준 유지) |
| **`G4A`** | 대화형 사이드카 오류 UX | 첫 화면을 먼저 열고 작업별 성공분은 유지. 상단 오류 수 + 상태바 1회 오류 + 터미널 복원 후 `stderr` 출력(`export`는 동기·즉시 오류 종료·기존 파일 보존) |

### 1.4 `search-first` 의존성 및 재사용 결정
- **제약**: Edition 2024, 64비트 6플랫폼(Linux 2종 정적 `musl` + Zig `0.13.0` + `cargo-zigbuild`), `unsafe_code = "forbid"`, 오프라인 `--locked` 빌드, C 빌드 의존 미추가(`D3` 보류 동안).
- **탐색 채널**: 로컬 저장소(4트랙 병렬 감사 + Codex 독립 정적 대조), `.codegraph/`(미존재 → 스킵), `Cargo.toml`·`crates/*/Cargo.toml`·`Cargo.lock`(359개) 및 `cargo tree --locked --offline` 9조합. 외부 레지스트리/GitHub 탐색은 `Cargo.lock`·`std`·기존 내부 구현으로 요구가 충족되므로 생략했다(`D3`만 `G3B` 이후 별도 검증).

| 필요 기능 | 선택 | 근거 |
|---|---|---|
| 바이트 구분자 고속 스캔 (`timing`, `vcd`, `liberty`) | **재사용** (`memchr 2.8.4`) | `Cargo.toml:31`·`Cargo.lock:1264`에 이미 존재(하위 의존 0개, `memchr-2.8.4/Cargo.toml:54-69`). `G0`에서 로컬 3개 간선만 추가 |
| 내부 고속 해시 맵 (`vcd`, `timing`, `yosys`, `cone`, `compare`, `hier`) | **재사용** (`foldhash 0.2.0`) | 대상 크레이트 전부에 이미 연결됨(`SmolStr: Borrow<str>` at `smol_str-0.3.7/src/lib.rs:515,531`). 단, 공개 `std::collections::HashMap` 필드(`VcdDesignLink.by_ref` 등)는 변경 금지(`FG08`) |
| DRC 공간 색인 (`G1-06`) | **재사용** (`sililand_phys::FlatBvh`) | 이미 `pub(crate)` (`crates/sililand-phys/src/lib.rs:347-472`), `BvhNode <= 28 B` |
| OASIS 반복 격자 (`G3B-03`) | **재사용** (`sililand_phys::ArrayGrid` + `hier::array_range` 일반화) | `PLACEMENT`와 동일 구조체(`40 B`). 가짜 `PhysCellDef` 합성은 `cells.len()`·`refs.len()`·`max_depth`·클릭 메타를 깨뜨림 |
| 추적 가능 스트리밍 I/O (`G1`, `G2`, `G3A`) | **재사용** (`sililand_core::io::{open_tracked, open_buf_tracked, read_counter, install_read_counter}`) | `core/io.rs` 수정 없이 256 KiB 이중 버퍼·`READ_BYTES` 전파·`zlib-rs` 사용 |
| 제한 병렬화 & 파이프라인 채널 (`G3A`, `G4A`, `G4B`) | **재사용** (`std::thread::scope`, `std::sync::mpsc::sync_channel`, `std::sync::OnceLock`) | `rayon`은 dev-dep 전용(미승격) |
| SDF / SAIF / VCD pull-lexer & Yosys `Visitor` + `Utf8Reader` | **구축** (각 포맷 전용 소형 스캐너) | `sdf.rs`(단어 내부 주석·EOF 후행 `)`)와 `saif.rs`(토큰 시작 주석)의 규칙이 다르고, `serde_json` `IgnoredAny`는 스킵 문자열의 원본 UTF-8을 전부 검증하지 않으므로 입력단 `Utf8Reader`가 필요(`FG04`) |

### 1.5 공개 API 변경 목록 (`v0.8.1` 대비, `RG08`)
- **추가(Additive)** *(테스트 전용 공개 디버그 API는 추가하지 않음 — `FG01`)*:
  - `sililand-core`: `#[doc(hidden)] pub fn worker_budget() -> usize`
  - `sililand-timing` (+ `sililand::sta`): `pub fn load_timing_with_cts(&Path) -> Result<(TimingReport, CtsReport)>`, `pub struct SdfIndex` (`Debug + Clone`, 원본 비차용)
  - `sililand-phys::drc`: `pub struct DrcIndex` (생성·조회 메서드 `pub`, `FlatBvh`는 `phys` 내부 유지; 기존 `pub mod drc` 경유로 `phys/lib.rs`·`src/phys/mod.rs` 변경 없음)
  - `sililand-vcd` (+ `sililand::vcd`): `VcdHeader`(변경 이력 없는 `VcdData` 소유·차용 또는 공통 내부 매칭 함수 제공, `FG08`), `ScopeId(u32)`, `load_vcd_header`, `load_vcd_filtered`, `VcdData` 생성/추가(별칭 재사용 경로 포함)/조회 메서드(`new`, `add_signal`, `add_alias`/`reuse`, `push_timestamp`, `push_change`, `trim_oldest`, `series_len`, `series_width`, `signals`, `scope_segments`, `timestamps`, `change_iter`, `toggle_count`)
  - `sililand::tui`: `pub struct SidecarPlan`(소유 경로 전달용 `pub` 생성자/필드, `src/tui/mod.rs` 재수출 — CLI 전용 `StaArgs`·`ActivityArgs`는 `src/main.rs`에 잔류), `run_with_sidecars`, `run_layout_with_sidecars` *(기존 `run_with_analysis`·`run_layout_with_analysis`·`ViewerOptions`·`ViewerAnalysis` 유지)*
- **비호환(Breaking — `0.9.0`, `D4 = A`)**:
  - `sililand-vcd` (`G2A`): `VcdData::{signals, series, timestamps}`, `SignalSeries::changes`, `VcdSignal::scope`를 비공개/패킹 표현으로 전환(`LogicVal == 24 B`·`(u64, LogicVal) == 32 B`·`VcdData: Send + Sync + Clone + PartialEq + Eq` 유지). 직접 접근: 타 crate 프로덕션 **7파일** + 외부 테스트 **14파일**(`tests/` 13개 + `src/tui/app/tests.rs`) + `sililand-vcd/src/lib.rs`(총 15개 테스트 파일).
  - `sililand::schematic::CompareMap` (`G3A`): `rtl_to_gate`·`gate_to_rtl`을 비공개 종류별 CSR로 전환(`gate_matches -> &[DesignRef]`·`rtl_owner` 유지, `PartialEq`/`Eq` + `#[doc(hidden)] pub fn set_matches` 추가). 직접 접근: 프로덕션 **0** + 테스트 **3파일**.
  - `sililand-phys::CrossProbeMap` (`G3B`): `rtl_to_phys`를 비공개 `OnceLock<FastMap<DesignRef, PhysRefs>>`로 전환(`phys_matches(&self, DesignRef) -> &[PhysRef]` + `PartialEq` + `Clone` 순서 보존). 직접 접근: 프로덕션 **4곳** + 테스트 **7파일**(`def_icc2`, `flow_runner`, `lab_loader`, `perf_f3_phys`, `phys_def_xprobe`, `phys_hier_perf`, `pnr_def_bridge`).
  - `sililand-phys::PhysGeom` (`G3B`): `PhysGeom::Repeated(Box<RepeatedGeom>)` 추가(`pub struct RepeatedGeom { pub geom: PhysGeom, pub grid: ArrayGrid, pub bbox: Aabb }`; `src/phys/mod.rs:7-11` 재수출; `PhysShape <= 56 B` 유지). 포괄 `match` 없는 프로덕션 **6파일**(`phys/lib.rs`, `hier.rs`, `die_map.rs`, `congestion.rs`, `cross_section.rs`, `src/sta/overlay.rs`) + 포괄 분기 `phys/def_lef.rs:1241-1244` + `phys/lib.rs:269-272` `ShapeKind` + `phys/oasis.rs:1075-1078` `resolve()`; 테스트는 exhaustive `phys_def_xprobe.rs:84-89` + 단언 변경 `phys_oasis.rs`·`perf_f3_phys.rs` (포괄 분기 `congestion_power.rs:425-436`·`pnr_def_bridge.rs:86-91`, `benches/` 0건).

### 1.6 실행 DAG & 소유권 비충돌 검증
두 병렬 배치 내 트랙의 소유 파일(프로덕션 + 기존/신규 테스트) 교집합은 **각각 0건**이다(`REVIEW_G_PERF.md` §4.1 검증 완료).

```text
G0 (Cargo.toml x3, Cargo.lock)
 ├──► G1  (sililand-timing 6파일, drc.rs, sta/{mod,overlay}, tui/{sta_state,inspector,app/mod,app/overlays})  [배치 1 병렬]
 ├──► G2B (sililand-liberty/lib.rs, sililand-netlist/yosys.rs)                                                 [배치 1 병렬]
 └──► G3A (schematic/{cone,compare,mod}, sililand-spef/lib.rs + 테스트 3건)                                     [배치 1 병렬]
        └──► (배치 1 전부 병합·검증)
               └──► G2A (sililand-vcd, activity.rs, sim/{mod,circuit}, tui/{waveform,analysis,inspector,sandbox,mod}, main.rs + 외부 테스트 14건)
                      └──► G3B (sililand-phys/{lib,cross_probe,hier,oasis,die_map,congestion,cross_section,def_lef}, phys/{mod,spef}, power/overlay, sta/overlay, tui/{view,app/navigation} + 테스트 9건)
                             ├──► [측정 게이트] D3 (mimalloc on musl — 코드 커밋 아님, 채택 시에만 별도 커밋)
                             ├──► G4A (main.rs, tui/{mod,sidecar,app/mod,app/overlays,sta_state,analysis,waveform,view})           [배치 2 병렬]
                             └──► G4B (core/lib.rs, phys/{lib,die_map,gds,def_lef}, render/sixel.rs, netlist/verilog.rs, liberty)  [배치 2 병렬]
                                    └──► (배치 2 병합·검증)
                                           └──► G4C (tui/{search,modals,mod,app/mod,input})
```

| 단계 | 측정 항목 (동일 입력·규모·폭·압축률·기기·`--release` 표기) |
|---|---|
| `G1` | SDF/SAIF/`report_power`/SDC/Timing 피크 RSS·파싱 시간·트레일러/어휘 오류, DRC 뷰포트 쿼리 시간 vs violation 수 |
| `G2B` | 대형 `.lib` 파싱 시간(`skip()` 비율별), `load_liberty` vs `load_liberty_with_seq` 할당량, 대형 `.json`/`.json.gz` 피크 RSS·키 순서 동등성 |
| `G3A` | `cone::Graph` 빌드 피크·빈 CSR 바이트, `CompareMap` 상주 RAM, 대형 정규 `.spef.gz` 단일 vs 2스레드 시간·버퍼 상주량 |
| `G2A` | 좁은 스칼라 변화 레코드 바이트(`32→4 B`; 시간표·스코프·벡터·여유분 별도), `VcdSignal` 스코프 메모리, `export --vcd` 필터 로드 피크 RSS, `from_vcd_filtered` 줌·팬 지연 |
| `G3B` | `CrossProbeMap` 빌드 시간·미조회 시 역매핑 0 할당, `hier.rs` `max==0`/0폭·0높이/미색인, 대형 OASIS `Rep::Grid` 로드·`die_map`·`congestion`·`cross_section` 시간 |
| `G4A` | 넷리스트+대형 사이드카 첫 화면 표시 시간(TTFF), 마지막 작업 뒤 유휴 대기, 종료(Ctrl-C/`q`) 즉시 반환 시간 |
| `G4B` | 1코어 vs 다중 코어(`worker_budget = 1..=4`) 직렬 대비 비트/바이트 동등성 및 5개 대상 벽시계 시간 |
| `G4C` | 대형 미매칭 검색 중 UI 프레임 지연(3–4 ms 양보 목표) 및 200/201 경계·`Esc`/`Enter`/Flow 전환 정합성 |

---

## 2. 단계별 상세 작업 명세

### 2.1 `G0` — 워크스페이스 `memchr` 간선 · `Cargo.lock` 1회 갱신 (Commit 1)
- **규모**: core ~10줄 (3×: 30줄).
- **소유 파일**: `crates/sililand-timing/Cargo.toml`, `crates/sililand-vcd/Cargo.toml`, `crates/sililand-liberty/Cargo.toml`, `Cargo.lock`.
- **작업 명세**:
  1. 위 3개 크레이트 `[dependencies]`에 `memchr.workspace = true` 1줄씩 추가 (`sililand-vcd`는 `foldhash` 이미 보유).
  2. 오프라인 1회 `cargo check --workspace --offline`(`--locked` 없이 1회만; `cargo generate-lockfile` 금지)로 `Cargo.lock`의 로컬 3개 패키지 `dependencies`에 `memchr`가 각각 1회 추가되도록 갱신.
  3. `§4.1`의 잠금 파일 비교 스크립트로 `f4ee857:Cargo.lock` 대비 외부 4튜플 양방향 차집합 **0건** 및 로컬 3개 `memchr` 간선 정확히 1회씩 추가를 확인한 뒤 `cargo check --workspace --locked --offline` 통과.

---

### 2.2 `G1` — `sililand-timing` 스트리밍 & `drc.rs` (`FlatBvh`) (Commit 2, 배치 1 병렬)
- **규모**: core ~660줄 (3×: 1,980줄). **기존 공개 타입·필드·시그니처 무변경.**
- **소유 파일**:
  - `crates/sililand-timing/src/{lib,sdf,sdc,timing,power/saif,power/report_power}.rs` *(`cts.rs`, `power/mod.rs`, `power/activity.rs` 미수정)*
  - `crates/sililand-phys/src/drc.rs`
  - `src/sta/{mod,overlay}.rs`
  - `src/tui/{sta_state,inspector,app/mod,app/overlays}.rs`
  - `tests/perf_g1_timing_drc.rs` *(신규)*
- **작업 명세**:
  1. **`G1-01` `sdf.rs` 스트리밍 pull-lexer + `SdfIndex` (`RG01`)** (~220줄):
     - `load_sdf`(`:219`)의 `read_to_string_maybe_gz`와 전체 DOM `Vec<Sx<'a>>`(`:254-321`)를 `open_buf_tracked` + `fill_buf`/`memchr` pull-lexer로 교체(`u64` 줄번호, 청크 경계 분할 UTF-8 검증, `\` 뒤 **한 문자(char)를 온전히** 읽어 멀티바이트 UTF-8을 자르지 않음, 주석은 단어도 끊음). `parse_sdf`는 `BufRead` 내부 코어를 공유.
     - 공개 `DelayTriplet`·`SdfIoPath`·`SdfCell`·`SdfInterconnect`·`SdfData`의 `f64` 필드와 `DIVIDER`/`TIMESCALE` 등장 순서 적용, rise/fall 의미(`tests/sta_sdf.rs:35,140-181,400-449`) 유지. timing 경로 단독 필터링 금지.
     - 미사용 그룹(`TIMINGCHECK`/`INCREMENT`/`PATHPULSE`/`RETAIN` 등)도 문자열·주석·열린 행을 추적하며 할당 없이 건너뛴다. `len > 23` **바이트** `SmolStr`(`celltype`/`cond`/`pin`)만 파싱 지역 `HashSet<SmolStr, foldhash::fast::RandomState>`로 인터닝.
     - 첫 루트 이후 추가 폼의 현행 처리와 후행 `)` 오류(`tests/sta_sdf.rs:506-521`)를 구별해 EOF까지 공백·주석·UTF-8·`.sdf.gz` 트레일러를 검증. `open`/`read` 오류만 경로 컨텍스트로 감싸고 파싱 오류 형식 유지(`:230-237`).
     - `pub struct SdfIndex`(`Debug + Clone`, 원본 비차용 인덱스, `foldhash` 맵)를 추가하고 `sililand-timing/src/lib.rs`와 `src/sta/mod.rs` 양쪽에서 재수출: `cell_delays_for`(파일순), `interconnects_for_inst`(어느 한 끝점이 정확히 같거나 다음 문자가 `/`인 조상 경로), `interconnects_matching_pins`(**양 끝 모두** 집합에 포함, `PIN`은 맨 이름 대조, 중복 핀/공통 조상 중복은 원본 순번 병합). `src/sta/overlay.rs:546-555`의 정확한 `to_pin`·cell 우선·wire 대체 유지; 공개 `apply_timing_to_*`는 유지하고 `:120,171`의 내부 경로로 `SdfIndex` 전달(`src/tui/app/overlays.rs:291-321`). `StaState` 보유, `inspector.rs:978-1008`·`overlay.rs:905-921,1187-1202` 연결.
  2. **`G1-02` `power/saif.rs` 스트리밍 pull-lexer (`FG02`)** (~150줄):
     - `open_buf_tracked` + `fill_buf`/`memchr` pull-lexer로 교체(1-시작 `u64` 행, `/* */`·`"..."` 내 `\n` 카운트, `//`·`/*`는 토큰 시작 위치에서만 주석, 같은 깊이의 첫 원자, 원자 1개 읽은 뒤에도 그룹 끝까지 소비, 유한 비음수, `IG == 0` 삽입 `:276-278`). 재사용 `scope: String` 스택.
     - **`(SAIFILE ...)` 닫힘 뒤에도 남은 토큰을 저장 없이 EOF까지 스캔**해 평문/압축 모두 UTF-8·미닫힌 `/*`·문자열 오류와 gzip 꼬리를 함께 검증한다(`finish_gz`만 쓰지 않음; 별도의 후행 괄호 거절은 추가하지 않음).
  3. **`G1-03` `power/report_power.rs` 2줄 링버퍼 (`RG02`)** (~70줄):
     - `open_buf_tracked` + 재사용 `String` 줄 버퍼 + 규칙 줄 처리 **전** 직전 물리 2줄 링버퍼. `stack`·`wrapped` 소유화 및 `toks`/`vals` 스크래치 재사용.
     - `=` 요약 줄·빈 줄·규칙 줄 모두 링버퍼 경계로 기록(`tests/congestion_power.rs:820-823`). `table()` 종료 줄은 한 번만 재처리, 선행 들여쓰기·단위·감싼 이름·후행 개행 없는 EOF 마지막 줄·오류 문자열(`:895-899`) 유지.
  4. **`G1-04` `sdc.rs` 스트리밍 명령 누적기 (`RG02`)** (~65줄):
     - `open_buf_tracked` 기반 단일 패스 누적기. `\\\r\n`·`\\\n` → `' '` 접기를 `escaped` 갱신 **전**에 수행(`"..."`·`{...}`·주석 내부 및 `\\` + `\n` → `\` + `' '` 포함).
     - 지원하지 않는 명령도 `{}`·`[]` 깊이, 따옴표(`depth == 0`), 역슬래시, 명령 시작 `#` 주석(`;#`), `;`/`\n`을 끝까지 추적하며 본문 저장만 생략(중괄호 안 가짜 clock·`-filter` `:472-474` 보존).
  5. **`G1-05` `timing.rs` `BufRead` + 선택적 CTS + `load_timing_with_cts` (`FG03`, `RG02`)** (~65줄):
     - 소유형 `Header`/`Draft`로 전환(가장 가까운 열 매칭을 위해 관심 밖 열도 `Other`로 위치 유지; 두 줄 래핑과 헤더는 다음 `read` 전 소유화).
     - **공통 reader에서 CTS 수집을 선택(`Option<&mut CtsBuilder>` 또는 `bool`)하게 한다**: `load_timing`·`parse_timing`·`StaBundle::load`는 `CtsBuilder` 생성과 `record`를 생략하고, `parse_timing_with_cts`·`load_timing_with_cts`만 완성 경로의 원래 번호와 `capture`를 `cts.rs:123-128`에 전달.
     - 다음 `Startpoint:`와 EOF 플러시는 `slack.is_some()`(`:334`) 검사 **앞**에 둔다. `cell_type`(`len > 23` 바이트)만 `foldhash` `HashSet<SmolStr>`로 인터닝. `pub fn load_timing_with_cts`를 `sililand-timing/src/lib.rs`와 `src/sta/mod.rs` 양쪽에서 재수출(`src/main.rs` 연결은 `G2A-05`).
  6. **`G1-06` `drc.rs` 스트리밍 + `DrcIndex` (`RG02`)** (~90줄):
     - `open_buf_tracked` 스트리밍 `Src`(첫 줄·셀명·규칙명·항목을 다음 가변 읽기까지 빌리지 않음). `open`/`read_line`만 `failed to read DRC report {path}`로 감싸고 파싱 오류 `{path}:4: ...` 유지(`tests/phys_drc.rs:492-495`). `pts` 스크래치 재사용.
     - `DrcReport` 구조체는 변경하지 않고 `drc.rs`에 `pub struct DrcIndex` 추가(외부 생성·조회 메서드 `pub`, `FlatBvh`는 `phys` 내부). `len <= REF_TREE_MIN`(64) 또는 `u32::try_from(len).is_err()` 또는 빈 입력(`FlatBvh::add_tree` `items[0]` 패닉 회피)에서는 BVH 미구축·선형 경로.
     - `Some(view)`일 때 `world_aabb_to_chip(view)` + `&|_| true`(`tests/phys_drc.rs:573`) → `hits.sort_unstable()` → 원본 `f64` `v.world_bbox().intersects(view)` 재검사 → 원본 표시 번호 `#(idx+1)`. `None`은 BVH 우회.
     - `LayoutState`(`src/tui/app/mod.rs:113-138`)에 비공개 `drc_index: Option<crate::phys::drc::DrcIndex>` 보관, `apply_startup`(`:439-442`)·`set_drc`(`overlays.rs:94-102`)가 설치 경로를 공유하고 `layout_drc`(`:165-167`)에서 사용. *(공개 `layout.drc`를 부착 후 직접 변이하면 `set_drc`로 갱신해야 함을 문서화 — 매 프레임 원본 재검사 안 함.)*

---

### 2.3 `G2B` — `sililand-liberty` · `yosys.rs` (Commit 3, 배치 1 병렬)
- **규모**: core ~360줄 (3×: 1,080줄). **기존 공개 타입·필드·시그니처 무변경.**
- **소유 파일**:
  - `crates/sililand-liberty/src/lib.rs`
  - `crates/sililand-netlist/src/yosys.rs`
  - `tests/perf_g2_liberty_yosys.rs` *(신규)*
- **작업 명세**:
  1. **`G2B-01` `sililand-liberty/src/lib.rs` `memchr` 스킵 & `want_seq` (`RG03`)** (~140줄):
     - `skip()`(`:328-334`)을 `fill_buf()` + `memchr` 슬라이스 스캔(`{`, `}`, `"`, `/`, `\n`)으로 교체. 문자열 밖 `\`(공백), 문자열 안 `\` 이스케이프(`\"`·`\\`·`\r\n`, EOF 시 여는 `"` 줄 `"unterminated string"`), `//`·`/* */` 주석, 8–32 B 청크 경계(`tests/liberty_parser.rs:474-489`), `self.opens` push/pop(가장 안쪽 미닫힘 `{` 줄번호) 모두 일반 경로와 동일하게 유지.
     - `stmt()`(`:284-325`)에서 `self.buf`의 `&[u8]` 선검사로 무시할 속성/복합문/그룹의 `String`·`Vec` 할당 생략.
     - 내부 `want_seq: bool` 추가: `want_seq == false`일 때도 `ff`/`latch` 그룹을 `skip()`하지 않고 `cell.seq` 설정·문법 검증·`clocked_on`/`enable` `clocks` 수집(`is_clock`)·후행 `capacitive_load_unit` 적용(`tests/liberty_parser.rs:186-202,338-344,355-359`)을 유지하며 `SeqMeta`·`SeqCells` 생성/병합만 생략.
  2. **`G2B-02` `sililand-netlist/src/yosys.rs` 단일 패스 스트리밍 & UTF-8 검증 (`FG04`, `RG03`)** (~220줄):
     - `open_buf_tracked` 위에 소형 **`Utf8Reader<R>`**(청크 경계 0–3 B 미완성 시퀀스 유지, 잘못된 UTF-8·EOF 절단 시 `InvalidData` 반환)를 감싸 `serde_json::Deserializer::from_reader`에 전달한다(`IgnoredAny`가 스킵 문자열의 원본 UTF-8을 전부 검증하지 않는 문제 차단).
     - `DeserializeSeed`(`meta: Option<&mut SimMetadata>`) 완료 후 **반드시 `de.end()?` 호출**(후행 쓰레기·두 번째 JSON 값·마지막 gzip 멤버 손상 차단). 오류 컨텍스트: 열기/읽기/CRC/UTF-8 → `cannot read …`, JSON 문법/필수 필드/`de.end()` → `… is not a Yosys JSON netlist`, 빈 모듈·top·크기 오류는 현행 개별 진단 유지.
     - `"modules"` 외 최상위 키는 `IgnoredAny`. 모듈/셀 `attributes`·`parameters`는 `Visitor`로 `"top"`·`"src"`, `meta.is_some()`일 때만 8개 `SIM_PARAMS`와 `PORT_OFFSET`/`PORT_UPTO`(셀 다음 십진수 기록)만 추출.
     - **스테이징 & 최종 승자 기준 확정**: 호출자 `meta`에 실시간으로 덮어쓰지 않고 모듈별 스테이징 맵에 모아 `de.end()?` 성공 후 최종 살아남은 모듈만 반영(중간 문법 오류나 중복 모듈 키로 대체된 모듈의 `meta`·`top`·셀 수·leaf 잔류 차단). 각 `JsonModule`은 `build_module` 직후 즉시 `drop`.
     - leaf 동등성은 정렬 핀·누락 방향 `InOut`·`bus_range(bits.len())`로 결정. `"modules"` 종료 후 사용자 모듈을 이름순 정렬해 `ModuleId(0..U)` 부여, 살아남은 인스턴스의 정렬 순(`0..U`) 최초 만남 순서로 leaf ID(`U..`) 부여(`tests/yosys_netlist.rs:267-302,665-668,818`, `tests/gzip_io.rs:171-174`). 증분 `checked_add` 및 내부 `foldhash` 전환.

---

### 2.4 `G3A` — `cone.rs` · `compare.rs` · `sililand-spef` 2스레드 (Commit 4, 배치 1 병렬)
- **규모**: core ~340줄 (3×: 1,020줄).
- **소유 파일**:
  - `src/schematic/{cone,compare,mod}.rs` *(`mod.rs`: `BitGroups` `:1180-1259` 미분할 빠른 경로만)*
  - `crates/sililand-spef/src/lib.rs`
  - `src/tui/app/tests.rs` *(`:965-968`)*, `tests/tui_cone_compare.rs` *(`:172-176`)*, `tests/lab_loader.rs` *(`:356-367`)*
  - `tests/perf_g3_csr_spef.rs` *(신규)*
- **작업 명세**:
  1. **`G3A-01` `cone.rs` 마무리 & 미분할 `BitGroups` (`FG05`)** (~115줄):
     - 1차 카운트·누계를 넓게(`usize`/`u64`) 계산한 뒤 **총 링크 `>= 2^32`**일 때 `Offsets::Usize`, 미만일 때 `Offsets::U32` 선택. `items.is_empty()`인 CSR은 `start`를 빈 `Vec`으로 두고 **`Csr::get`이 `&[]` 반환**.
     - `pairs: [Vec<(u32, u32)>; 11]`과 `fill = start.clone()` 제거, `ends` 원순서 2패스(카운트 → 제자리 채움 → offset 1칸 복원). 링크 수·그룹 ID(`:345-349`)·깊이(`:431`)를 서로 다른 범위로 각각 checked 검사(`len + 1`, `g`, `d + 1`). `push` 1-넷 스칼라 빠른 경로 + 스크래치, `children` `foldhash`, `starts`·`queue` 재사용.
     - `src/schematic/mod.rs:1180-1259` `BitGroups`: 미분할(`cuts.is_empty()`)일 때 `num_nets`를 별도 보유하고 **4개 접근자 모두** 처리: `len() = num_nets`, `of_net(i) = i..i+1`, `each` → `f(i)`, `net(g) = NetId(g)`.
  2. **`G3A-02` `compare.rs` 종류별 CSR (`D4 = A`, `RG04`)** (~125줄):
     - `rtl_to_gate`·`gate_to_rtl`을 `[KindMap; 3]`(`Instance`/`Port`/`Net`)으로 분리(종류별 모듈·범위·`UNMATCHED = u32::MAX` 센티널 검사, 빈 표는 `&[]`/`None`). `gate_to_rtl: Vec<u32>`, `rtl_to_gate`: `start: Vec<usize>` + `items: Vec<DesignRef>`(`gate_matches -> &[DesignRef]` 유지).
     - 임시 맵(`rtl_insts`, `rtl_ports`, `rtl_nets`, `by_suffix`)과 **`by_bus`(`:208`)**를 `foldhash::HashMap`으로 통일. 마지막 정규화 이름 우선, 직접·상위 경로 우선, 접미사 1건만 허용, `unmatched_rtl`/`unmatched_gate`는 `instance`만 계수. `PartialEq`/`Eq` + `#[doc(hidden)] pub fn set_matches`(기존 연결 제거·역소유자 교체·순서·요약 일관성 유지) 추가, 테스트 3파일 갱신.
  3. **`G3A-03` `sililand-spef/src/lib.rs` 2스레드 inflate/parse 파이프라인 (`FG06`, `RG04`)** (~100줄):
     - **`fs::metadata`가 일반 파일(`is_file()`)이고 평문 `>= 1 MiB` 또는 `.gz >= 64 KiB`일 때만** 파이프라인 사용. 소형 파일·**FIFO/비정규·불명 파일은 현행 단일 스레드 `open_buf_tracked` 유지**(블로킹 `read()`에서 수신자 해제로 워커를 깨울 수 없는 문제 차단).
     - 호출 스레드에서 `open_tracked(path)`를 1회 호출(`CountingFile`이 `Arc<AtomicU64>`를 1회 캡처, 워커에서 TLS 재설치 없음) 후 `std::thread::scope`로 `TrackedFile` 이동.
     - `CHUNK_SIZE = 256 KiB` 버퍼 **총 6개**를 `data`(용량 4)·생산자·파서·`recycle`(용량 6, `try_send`) 사이에 순환시켜 평문 고정 작업 버퍼 `1.5 MiB` 유지(회수 큐를 별도로 채운 뒤 재할당 금지; gzip은 내부 256 KiB `BufReader` + ~32–40 KiB `zlib-rs` 창 포함 추정 `~1.79 MiB`).
     - 워커는 **`Ok(n > 0)`을 받으면 256 KiB를 채우려 반복하지 않고 즉시 전송**하며 `Interrupted`만 재시도. `PipeReader`는 `Read + BufRead`를 구현해 `consume` 전까지 잔여 바이트를 반환하고, 앞선 `Ok(buf)` 소비 뒤 후속 `Err(e)`(손상 gzip CRC 등)를 다음 요청에 전달.
     - 파서 조기 종료 시 `scope` 안에서 `handle.join()` 전에 명시적으로 `drop(reader)` 후 패닉 `resume_unwind`. 기존 오류 컨텍스트 유지, `NameMap.other` `foldhash`. `parse_spef_pipelined`는 비공개/모듈 단위 테스트 전용(`FG01`).

---

### 2.5 `G2A` — `sililand-vcd` 패킹·필터 & `main.rs`/`LoadConfig` 통합 (Commit 5, 배치 1 이후)
- **규모**: core ~560줄 (3×: 1,680줄). **G1–G3 단계의 유일한 `src/main.rs` 소유자.**
- **소유 파일**:
  - `crates/sililand-vcd/src/{lib,parser,link,writer}.rs`
  - `crates/sililand-timing/src/power/activity.rs`
  - `src/sim/{mod,circuit}.rs`
  - `src/tui/{waveform,analysis,inspector,sandbox}.rs`
  - `src/tui/mod.rs` *(`LoadConfig::load_inner` `:114-159`만)*
  - `src/main.rs` *(`StaArgs::load` `:333-346`, `Export` `:616,651,653`, `load_design`·`load_design_with_sim_meta` `:1285-1293`)*
  - 외부 테스트 14개: `src/tui/app/tests.rs`, `tests/{congestion_power,cross_section,tui_waveform,vcd_overlay,vcd_writer,a3_palette_lab,d2_export_tui_cli,doc_assets,perf_f2_spef_overlays,sim_sandbox,tui_bc_analysis,tui_sandbox,vcd_parser}.rs`
  - `tests/perf_g2_vcd.rs` *(신규)*
- **작업 명세**:
  1. **`G2A-01` `fill_buf` 스캐너 & 조밀 base-94 ID 테이블 (`FG08`, `FG10`)** (~145줄):
     - `read_line`을 `fill_buf` + `memchr` 바이트 스캐너로 교체. 건너뛴 주석을 포함한 전 구간 UTF-8 검증(`"line {n}: reading VCD"`), 0-시작 줄번호(실제 줄의 첫 바이트에서만 증가 — 후행 개행 EOF `line 2`, `tests/vcd_parser.rs:201-220`).
     - ID 테이블: `u32` + `u32::MAX` 센티널(`series.len() < u32::MAX` 검사). 1자(`[u32; 94]`) + 지연 2자(`94²`, 35 KiB) + 3자 이상/`#`/`$end`/비-base-94용 `HashMap<SmolStr, u32, foldhash::fast::RandomState>`(`&str` 무할당 프로브; 3자 3.17 MiB 평면 표는 전환 근거 전 미도입).
     - 벡터 2-토큰 차용: ID가 다음 토큰에 있으므로 한 버퍼 안에서는 두 토큰을 함께 확인하고 경계를 넘으면 재사용 바이트 스크래치로 복사. 밑줄 제외, 오른쪽 폭 절단, 첫 X/Z 확장, 빈 값·0폭·64비트 마스크(`vcd/lib.rs:97-169,561-586`) 유지; ASCII 빠른 경로 외 문자 단위 정규화 유지; `Arc<str>` 직접 변환은 정규화된 연속 슬라이스에서 수행.
  2. **`G2A-02` 패킹 변화 저장소 & 스코프 트리 (`FG08`, `FG09`)** (~195줄):
     - `LogicVal == 24 B`, `(u64, LogicVal) == 32 B` 유지. `VcdData::{signals, series, timestamps}`, `SignalSeries::changes`, `VcdSignal::scope` 비공개(`Send + Sync + Clone + PartialEq + Eq`).
     - **스코프 트리**: `ScopeId(u32)` 부모 포인터 + `SmolStr` 세그먼트 테이블. `add_signal`에 동일 ID 별칭 재사용 경로 포함.
     - **인덱스·승격·정렬**: 인접한 동일 시각은 같은 `t_idx`를 재사용(`#0 0! #5 1! #5 0!`). `t_idx == 2^30` 도달 시 시프트 **전**에 좁은 `u32` `(t_idx << 2) | state2`(4 B)에서 넓은 `u64` `(t_idx << 2) | state2`(인덱스 62비트) 티어로 승격. 역행이 있으면 정렬·유일화한 시간표로 **모든 티어**를 재매핑하고 **시간 키만** 안정 정렬(패킹 정수 전체 정렬 금지) → 동시각 마지막 값 → 연속 동일값 제거(빈 시각 유지, 첫 `#` 이전 변화 `0` 주입). 선언 폭과 값 폭 구분(128비트 내 1비트 스칼라·0폭 `b0 `, `tests/vcd_writer.rs:78-122`).
     - **`trim_oldest` (`src/sim/mod.rs:254-288`)**: 첫 유지 시각 이하 마지막 값을 새 인덱스 0에 고정하고 나머지 인덱스에서 절단 개수를 차감(이전에 값이 없던 신호에 기준값 생성 금지).
     - **`PartialEq`**: 티어·빈 스코프·내부 할당 순서가 달라도 시간 단위·시간표·선언 경로·별칭·폭·값 열이 같으면 동등.
  3. **`G2A-03` 소비자 이전 & `from_vcd_filtered` (`FG08`, `FG17`, `D7 = A`)** (~110줄):
     - `link.rs:101-107`의 공개 `VcdDesignLink.by_ref`는 `std::collections::HashMap` 유지(임시 맵/집합만 `foldhash`). 부모 포인터 임시 `Vec` 슬라이스를 장수 키로 저장하지 않음. `src/sim/circuit.rs:303-310` → `src/sim/mod.rs:107-132`의 루트 제외 경로 생성 **후** 버스 이스케이프 순서와 기존 series 순서 유지.
     - `writer.rs`, `activity.rs`, `src/sim/{mod,circuit}.rs`, `src/tui/{waveform,analysis,inspector,sandbox}.rs` 및 외부 테스트 14파일 이전. `VcdState.scope_index` `foldhash`.
     - `activity.rs:25-46` `from_vcd_filtered`: `vcd.toggle_count(id, lo, hi)` 사용, 잘못된 ID 무시·직전 기준값·양끝 포함·0↔1 계수·원본 인덱스 유지, **`max_toggles`를 선택분으로 직접 누적**(전체 벡터 재스캔 회피), `done`만 희소 시 `foldhash::HashSet<usize>`.
     - `src/tui/analysis.rs:58,219-247` `VcdActivityKey`에 `Copy` 세대(경로·양쪽 링크 변경 시 갱신, 단순 커서 이동 제외) 추가, 현재 RTL+gate 매칭 series 합집합을 중복 없이 집계.
  4. **`G2A-04` `load_vcd_header` / `load_vcd_filtered` (`FG08`, `FG10`, `D7 = A`)** (~65줄):
     - `VcdHeader`는 변경 이력 없는 `VcdData`를 소유·차용해 기존 `match_module`과 직접 연결(`vcd/lib.rs:16` 재수출).
     - `load_vcd_filtered`는 **모든 선언과 별칭의 ID·폭을 유지하고 시간 처리(선언된 미링크 신호의 첫 `#` 이전 변화에 의한 `t=0` 주입 포함; 미등록 ID·real 제외) 뒤 변화 저장만 필터링**하며 선택이 비어도 EOF까지 본문 오류·후행 CRC를 검사한다.
     - `src/main.rs:653` `export --vcd`에서 1패스 `primary_top` + 빈 경로로 wrapper·alias 포함 매칭 후 재오픈 시 2패스 헤더로 선택 ID를 확정/대조(재오픈 불가 스트림은 전체 `load_vcd`). `open`/`open_layout`은 `TrackedFile` 미-`Seek`·`.vcd.gz` 재해제·`inspector.rs:366-382` 자식 핀·`sandbox.rs:272` `write_vcd` 때문에 전체 `load_vcd` 유지.
  5. **`G2A-05` `LoadConfig` & `src/main.rs` 통합 (`FG03`, `FG07`)** (~45줄):
     - `src/tui/mod.rs:114-159` `LoadConfig::load_inner(&self, with_sim: bool)` 분리(빈 lib·JSON 자동 감지·`!yosys`·`apply_cell_library` 유지).
     - `src/main.rs:1285-1293` 전체 정리: `load_design`은 `config.load()?` 후 `warn_diagnostics(&design)` 유지, 미사용 `load_design_with_sim_meta` 및 dead import 제거.
     - `src/main.rs:333-346` `StaArgs::load`: 뷰어용은 `G1`의 `load_timing_with_cts` 호출, `Command::Export`(`:616,651`)는 기존 `StaBundle::load`(CTS 미생성) 호출.

---

### 2.6 `G3B` — `CrossProbeMap` · `hier.rs` · OASIS 지연 `Rep::Grid` (Commit 6, `G2A` 이후)
- **규모**: core ~540줄 (3×: 1,620줄).
- **소유 파일**:
  - `crates/sililand-phys/src/{lib,cross_probe,hier,oasis,die_map,congestion,cross_section,def_lef}.rs`
  - `src/phys/{mod,spef}.rs` *(`mod.rs:7-11` `RepeatedGeom` 재수출; `spef.rs:117`)*
  - `src/power/overlay.rs` *(`:145`)*, `src/sta/overlay.rs` *(`:1090-1101` `PhysGeom` match arm)*
  - `src/tui/view.rs` *(`:193`)*, `src/tui/app/navigation.rs` *(`:218-244`)*
  - 기존 테스트 9개(필수 8: `tests/{def_icc2,flow_runner,lab_loader,perf_f3_phys,phys_def_xprobe,pnr_def_bridge,phys_hier_perf,phys_oasis}.rs` + 동등성 검증용 `tests/congestion_power.rs`)
  - `tests/perf_g3_phys_oasis.rs` *(신규)*
- **작업 명세**:
  1. **`G3B-01` `cross_probe.rs` `One|Many` + 지연 역매핑 (`FG11`, `RG08`)** (~115줄):
     - `by_suffix`를 `enum Slot { One(u32), Many }`로 교체, `uses[idx]` `saturating_add(1)`.
     - `rtl_to_phys`를 비공개 `reverse: OnceLock<FastMap<DesignRef, PhysRefs>>`(`One(PhysRef) | Many(Vec<PhysRef>)`, 항목별 `Vec` 생략, `std::slice::from_ref`)로 전환. `pub fn phys_matches(&self, DesignRef) -> &[PhysRef]`; `reverse_initialized()`는 `#[cfg(test)]` 전용(`FG01`).
     - `build()`의 `link`는 `insert_phys`를 호출하지 않고 **순방향 전용 내부 쓰기**로 분리(첫 성공 시에만 reserve, 빈 슬롯에서만 `phys_count` 증가, net의 `port_of` 기록, 정확 일치 ID를 후보에서 제거).
     - 최초 역조회는 기존 레이아웃 순서대로 net과 별칭 port 모두 삽입. 공개 `insert_phys`는 **변경 전** `reverse` 초기화 후 기존 두 키에서 제거·새 두 키 끝에 추가(동일 대상 재삽입은 순서 불변). `Clone`은 형성된 순서 보존, `PartialEq`는 캐시 유무를 무시하되 관측 순서까지 비교(미초기화 쪽은 임시 재구성). 프로덕션 4곳·테스트 7파일 갱신(`tests/phys_hier_perf.rs:910-914` → `insert_phys` 2회).
  2. **`G3B-02` `hier.rs` 정비 & `export_scene` 사전 검사 (`FG12`, `FG13`, `D6 = A`)** (~95줄):
     - `max == 0`은 예산 대상만 생략해 1회 순회(overview `all` 분기 별개). `src/tui/app/navigation.rs:218-244`에서 **0폭 또는 0높이** 분기를 두 `ensure_*` **전**에 두고 `module_id`·`title`·`layers`·`bounds`·`isotropic_svg`·`die_map`(깊이 제한 시 `None`)과 빈 `items`를 `put_scene`으로 교체.
     - 미색인 셀(`:375-382`)은 `:405-435`와 같은 교차·LOD 검사를 선형 수행. `ref_hits`는 `Walk`에 호이스팅하고 새 꼬리만 정렬·재귀 전 인덱스를 값으로 복사·부모 길이 복원. `named_ports` `foldhash`.
     - `Budget` 카운터를 `u128`로 넓히고 `admit_run(slot, count: u64)`에서 오버플로 없는 몫·나머지 연산으로 기존 정수 할당 비율을 보존(0 quota 통째 스킵, 남길 순번만 점프, 1패스도 남은 예산까지만 방출).
     - `export_scene`(`:145-160`): `filter_layers` 적용 후 셀별 가시 항목 수를 메모하고 0개인 가지는 **실제 순회에서도 건너뜀**. 단일·반복·중첩 참조에 checked 곱·합을 쓰고 각 벡터의 `isize::MAX / size_of::<T>()` 한계·`try_reserve_exact` 실패·다각형 복제 비용을 검사해 `File::create` 전 `Err` 반환(`(2^32 - 1)^2`가 64비트 `usize`에 들어가므로 단순 `usize` 검사는 불충분).
  3. **`G3B-03` OASIS 지연 `Rep::Grid` (`PhysGeom::Repeated`, `FG12`–`FG16`, `RG05`, `RG08`)** (~330줄):
     - `phys/lib.rs`: `pub struct RepeatedGeom { pub geom: PhysGeom, pub grid: ArrayGrid, pub bbox: Aabb }`, `PhysGeom::Repeated(Box<RepeatedGeom>)`(`PhysShape <= 56 B`, `CellRef <= 96 B`, `BvhNode <= 28 B`). `src/phys/mod.rs:7-11` 재수출.
     - `oasis.rs`: `GRID_EXPANSION_MAX` 삭제. `TEXT`·`geometry`의 모든 `Rep::Grid`를 `Repeated`로 저장(`ribbon_polygon == None` 미삽입, `cell.raw.elems += 1` 유지). `resolve()`(`:1075-1078`)에서 `Repeated` 언래핑해 반복 `TEXT` 1회 해소. `cellnames`/`textstrings` `foldhash`.
     - **전파 6곳**:
       1. `lib.rs` BVH: 분할·교차는 전체 `grid.bbox`, `ceil_f32(max_extent)`는 단일 요소 크기(해당 노드가 탈락할 때 하위 순회 생략). `ShapeKind::of`(`:269-272`)는 `Repeated` 언래핑(크기 가지치기는 `Sized`만, `Via`는 마커, `Label`은 별도).
       2. `hier.rs`: `grid_range` 추출(후보 범위; 기울어진 격자 빈 모서리·평행/0벡터·경계는 실제 교차 구간으로 좁히고 0벡터의 겹침 복제 수 보존). `Walk::shape()`에 `local_view: Option<Aabb>` 전달. 선택 가능 항목·`summary_box`는 유지; 반복 `TEXT` 축약은 **예산 쿼리의 비선택 대량 반복**에 한해 활성 축·실제 가시 수·호출자 예산으로만 판정(**피치 단독 축약 금지**). 전체 조회·저장은 무손실.
       3. `die_map.rs` (`FG14`): `(elem_bbox, whole_bbox, grid, transform, optical_summary)` 공통부 추출. 희소 격자는 타일과 실제 교차하는 복제에 기존 box/polygon 경로 적용; 조밀 격자는 타일별 교차·점유율 계산(1D·겹침·기울기·0면적 분리). 요약 면적·방향 가중치는 개수 1회 반영, 레이블 제외.
       4. `congestion.rs` (`FG15`): **`shapes` 증가 지점 전부**(`:491`·`:503` 등)와 요약 병합에 동일한 포화 규칙 적용(방향별 부하·타일 `u32`·전체 `u64` 구분). 반복 도형에도 작은 전체 영역 일괄 처리 적용, 동위치 배수는 곱으로 접고, 큰 중첩은 타일별 교차 범위·면적 집계(다중 타일 도형을 전체 개수에 중복 가산 금지).
       5. `cross_section.rs` (`FG16`): 연속·동위치 사각형은 구간으로 직접 계산하거나 같은 소유자 연속 run을 저장 전 병합. 일반 경로는 선분이 닿는 행과 **요소 폭만큼 확장한** 열 범위를 자르고 `JOIN_EPS`·변환·소유자 경계 유지(역행렬 없는 격자는 축 투영). `slice_cross_section -> CrossSection`에 임의 결과 상한 미추가(기존 `AREF` `:323-353`은 별도 범위).
       6. `src/sta/overlay.rs:1090-1101`·`phys/def_lef.rs:1241-1244`·`tests/phys_def_xprobe.rs:84-89`·`tests/phys_oasis.rs`(전개 헬퍼로 동일 기하 검증)·`tests/perf_f3_phys.rs:347-380`(1,000,001 로드 성공·최대 격자 `export_scene` 사전 거절·6개 좌표 동등성).

---

### 2.7 `G4A` — 1-워커 점진 백그라운드 사이드카 로딩 (Commit 7, 배치 2 병렬)
- **규모**: core ~280줄 (3×: 840줄).
- **소유 파일**:
  - `src/main.rs` *(`:32, 326-346, 369-380, 760-802, 820-868, 897-909, 976-1070`)*
  - `src/tui/mod.rs`, `src/tui/sidecar.rs` *(신규)*
  - `src/tui/app/{mod,overlays}.rs`, `src/tui/{sta_state,analysis,waveform,view}.rs` *(`sandbox.rs:54` `stashed_vcd`는 이미 `pub`)*
  - `tests/perf_g4_async.rs` *(신규)*
- **작업 명세**:
  1. **`G4A-01` 전경/사이드카 분리 (`FG07`, `RG06`)**:
     - 뷰어 3경로(`:760-801` 물리만, `:820-866` early Yosys 제외 RTL·compare·공유 lib, `:976-1069` layout·layer map·미리 읽지 않은 RTL/lib·DEF의 LEF 예상치)의 `input_bytes`와 `load_for_viewer`를 전경 파일만으로 한정. 유효성·옵션 조합·compare 파싱 오류는 전경 유지. `StaArgs::paths`·`ActivityArgs::paths`·미사용 `load`/import(`:32`)는 작업 목록에 재사용하거나 제거.
     - `SidecarPlan`을 `src/tui/mod.rs`에서 공개 재수출(`run_with_sidecars`·`run_layout_with_sidecars` 공개, 기존 `run_*_with_analysis`는 빈 계획으로 내부 함수 호출). 지정된 작업만 0–8건 계수(`timing+cts → sdc → sdf → spef → drc → vcd → saif → power`). **0건이면 워커와 50 ms poll을 만들지 않는다.**
     - 단일 워커가 순차 로드(각 반복 안에서 새 `ReadCounterGuard` 설치). `sync_channel(total + 1)` 또는 `mpsc::channel()` + 항목 간 `cancel`/`send.is_err()` 확인. 종료·Ctrl-C 시 `.join()`하지 않고 분리(detach).
  2. **`G4A-02` 이벤트 루프·`--watch`·단일 슬롯 병합 (`FG17`, `RG06`)**:
     - `sidecar_wait = sidecars_pending.then_some(Duration::from_millis(50))`. 마지막 작업 뒤 사이드카 타이머 해제(`None`).
     - **`--watch` 상호작용**: 워커는 경로·`ModuleId`를 캡처하지 않고 파싱 결과만 반환하며 UI가 적용 시점 설계에 연결. 같은 tick에서는 reload 처리 후 도착분 적용; 실패 reload는 원래 설계와 보관분 유지; 먼저 도착한 뒤 성공 reload가 오면 기존 파형의 root·compare·xprobe·캐시 재구축. 유효한 미도착 파일을 통째 폐기·재독하지 않음.
     - `set_spef` → `refresh_slot(PARASITIC_RC)`. `merge_timing_with_cts`·`merge_sdc`·`merge_sdf`(병합 **전** `has_timing`·기존 SDC로 첫 표시 결정; `timing+cts`는 한 세대에서 `TIMING_PATH`+`CLOCK_SKEW` 두 슬롯 그려 1회 질의; `sdc`/`sdf`는 `SdcIndex`/`SdfIndex` 갱신; `set_sta`는 CTS를 비우므로 미사용). `set_drc`는 단면 무효화+`DrcIndex`+`requery`.
     - `set_vcd`: Sandbox 중이면 `VcdState`로 감싸 `stashed_vcd`만 변경; 보통 도착은 `waveform.rs:409-416` 캐시 초기화·side 동기화·`layout_canvases` 유지(사용자가 먼저 연 `BottomDock::CrossSection` 유지), `redraw_slot(WAVEFORM)`. **활성 VCD의 `VcdActivityKey`가 낡았으면 `ACTIVITY_POWER` `refresh_slot` 전에 먼저 재계산**해 layout 키·Inspector도 무효화.
     - `set_activity`: `activity_mode`가 도착 소스와 일치할 때만 `refresh_slot(ACTIVITY_POWER)`. `set_cts_report`: `show_cts_skew`이면 `refresh_slot(CLOCK_SKEW)`, 아니면 `redraw_slot(CLOCK_SKEW)`(숨은 레이어만). `inspector.rs:92-128` 동일 시각 새 데이터 갱신 확인.
  3. **`G4A-03` 배지·상태바·종료 출력·조기 단절 (`FG18`)**:
     - **세 경로(`main.rs:801, 865, 1067`)가 공유하는 `run_app_on`의 터미널 복원 직후** 지점에서(`Err` 반환 포함) 수신한 실패별로 `stderr`에 1회씩 출력(기존 `deferred` 설계 경고 유지).
     - `top_line()`(`view.rs:433-456`)에서 가변 길이 **제목 앞**에 오류 수와 진행 상태를 배치해 잘림 방지. 동시 실패도 1회씩 그릴 때까지 큐에 보관하고 입력/reload 뒤 첫 줄 표시.
     - `redraw`는 덮어쓰지 않고 `|=` 합산; 퍼센트가 같아도 내용 도착·실패·마지막 배지 제거 시 반드시 redraw.
     - **완료 수 미달의 채널 단절**은 성공으로 처리하지 않고 UI 루프를 종료하며 이미 끝난 워커의 패닉/실패를 전파(사용자 종료 시 분리와 파일 오류 부분 성공 계약은 유지).

---

### 2.8 `G4B` — 제한 `std::thread::scope` 병렬화 (Commit 8, 배치 2 병렬)
- **규모**: core ~220줄 (3×: 660줄). **기존 공개 시그니처 무변경.**
- **소유 파일**:
  - `crates/sililand-core/src/lib.rs`
  - `crates/sililand-phys/src/{lib,die_map,gds,def_lef}.rs`
  - `src/render/sixel.rs`
  - `crates/sililand-netlist/src/verilog.rs`
  - `crates/sililand-liberty/src/lib.rs`
  - `tests/perf_g4_parallel.rs` *(신규)*
- **작업 명세**:
  1. `crates/sililand-core/src/lib.rs`: `#[doc(hidden)] pub fn worker_budget() -> usize` — `available_parallelism().map(usize::from).unwrap_or(1).saturating_sub(1).clamp(1, 4)` (호출당 최대 4명 = `w - 1`개 스코프 스레드 + 호출 스레드; 중첩 방지를 위해 명시적 `budget: usize` 전달).
  2. **`FlatBvh` / `ShapeIndex::build` (`RG05`)**: 임계치 `items.len() >= 4_096`(또는 셀 총 `>= 8_192`). `leaf start`는 전역 `indices` 오프셋, 내부 `start`는 둘째 자식 node 번호(왼쪽 자식 암묵적). `G3B`의 반복 도형 분할(전체 bbox)·`ceil_f32(max_extent)`(단일 요소)와 정합 유지. 루트별 선행 node 수와 좌·우 길이를 1회만 적용 → 직렬 전위 순회와 비트 동일.
  3. **`build_die_map` (`FG19`)**: 임계치 `top.shapes.len() + top.refs.len() >= 16_384`. 직렬 요약 이후 `Builder`에서 불변 상태(레이아웃·memo·원점·전체 치수)와 출력 행 슬라이스(`(row_slice, r0)`)를 분리. `splat_polygon`(`:420-459`)의 `covered`와 `lattice_reach`는 **전역 좌표/전체 행**으로 계산하고 **쓰기만 `[r0, r1)`에 한정**(`(row - r0) * width + c`) → 오목 다각형·회전 격자 포함 직렬과 비트 동일, 전체 출력 배열 복제 없음(밴드별 임시 벡터·스택은 별도).
  4. **`SixelScratch::encode` (`RG05`)**: 임계치 `bands >= 64 && px.len() >= 250_000`. `Palette::build` 직렬 유지. 밴드 루프 밖 `last_key` 캐시를 워커별 `EMPTY`로 초기화, 재사용 `BandScratch`를 `SixelScratch`에 보관하고 `release()`에서 해제(직렬과 바이트 동일; 스레드 생성 자체는 할당 0으로 주장하지 않음).
  5. **다중 Verilog `parse_files_meta` (`FG20`)**: `fast && files.len() >= 2 && w > 1`일 때 **기존 `fast::try_parse_file`의 판정만 사용**(`timescale`/`default_nettype`/`celldefine`/`resetall` 허용 유지 — 일괄 폴백 금지). `scope` 진입 **전** 부모 스레드에서 `read_counter()`를 얻어 각 워커에 복제하고 작업 수명 동안 guard 보유. 폴백 파일의 **부분 모듈은 버린다**. 호출 스레드에서 `0..files.len()` 순으로 전역 `ModuleId` 재부여 및 폴백 파일의 `sv-parser` 순차 실행(CLI defines·압축 쌍 진단·순차 define·wildcards·behavioral·진단·TLS `SV_PARSER_RUNS`·최종 링크 순서 유지).
  6. **다중 Liberty (`FG20`, `RG03`)**: `paths.len() >= 2 && w > 1`일 때 `scope` 진입 전 `read_counter()` 복제·guard 보유, `want_seq` 전달, `first_err`는 `fetch_min`으로 낮추고 선행 슬롯을 끝까지 처리. `0..paths.len()` 엄격 순서로 `slot?`·병합(뒤 파일의 조합 셀이 앞 파일 `seq`도 제거).

---

### 2.9 `G4C` — `Search` 디바운스 협력적 타임슬라이싱 (Commit 9, 배치 2 이후)
- **규모**: core ~150줄 (3×: 450줄).
- **소유 파일**: `src/tui/{search,modals,mod,app/mod,input}.rs`, `tests/perf_g4_search.rs` *(신규)*.
- **작업 명세 (`FG21`)**:
  1. 헤드리스 `App`은 `set_smooth_camera(true)`와 동일하게 기본 동기 순회 유지(같은 순회 코어 공유). `run_app_on`에서만 디바운스 타임슬라이싱 활성. **`apply_loaded_lesson`(`src/tui/app/mod.rs:637-660`)의 `*self = next` 전에 대화형 설정을 옮긴다.**
  2. `Modal: Clone` 유지. `App` 측에 소유형 `Option<SearchCursor>` + `search_gen: u64` 보관(`&App` 차용 금지): DFS 프레임·경로·port/net 위치·물리 cell/net 위치·**다음 일치 1건 보류(pending)**를 ID와 소유 값으로 저장. 순환 처리·순서 유지, **불일치와 이미 매핑된 항목도** 256회 방문 카운트에 포함(거대 단일 모듈의 ports/nets 내부에서도 양보).
  3. **200 vs 201 `truncated`**: 현재 페이지(200건)가 차면 멈추지 않고 **다음 일치(201번째) 또는 EOF까지** 점진 탐색한다. 대기 중 `Down`의 목표 위치를 기억하고 확장 시 보류한 첫 일치를 한 번만 방출.
  4. 50 ms 디바운스(남은 시간) → 진행 중 `Duration::ZERO` → 완료/닫힘 `None`을 다른 타이머와 `min` 결합. 입력 변경 시 이전 결과 즉시 폐기. `Enter`는 현재 질의·요청 위치를 확정할 만큼 동기 진행(무결과 동작 유지).
  5. `input.rs:356-360` 열기와 `view.rs:59 → search.rs:230-242` 그리기 중 갱신도 예약 경로 사용. Flow `overview_gen` 변경, 성공 reload, `Esc`, lesson 교체에서 진행·타이머 해제(실패해 기존 설계를 쓰는 reload는 유지).

---

### 2.10 `D3` 측정 게이트 — `mimalloc` on `musl` (`G3B` 이후, 별도 조건부 커밋)
- `G3B` 병합 후 `x86_64-unknown-linux-musl`과 `aarch64-unknown-linux-musl`에서 **Zig `0.13.0` + `cargo-zigbuild`** 기준 동일 입력의 벽시계 시간·피크 RSS·정적 링크·스모크를 각각 측정·기록한다.
- 두 타깃 모두 `>= 15%` 개선되고 스모크가 확인된 경우에만 소유자 승인 후 별도 opt-in feature 커밋(`Cargo.toml`, `Cargo.lock`, `src/main.rs`, `.github/workflows/release.yml:135`, `README.md:3`, `package.json:4`)으로 반영한다.
- **실측 판정 (`cbc1fa0`, `rustc 1.99.1`, Zig `0.13.0`, `cargo-zigbuild 0.25.0`, `mimalloc 0.1.52` / `libmimalloc-sys 0.1.49` / 내장 `v3.3.2`) — PASS (소유자 승인으로 기본 `v3` opt-in 채택)**:
  - **정적 링크·크기**: 6개 바이너리 모두 `statically linked, stripped`, `INTERP=0`, `NEEDED=0`. `x86_64` `17,533,544 B → 17,679,832 B` (`+142.9 KiB`), `aarch64` `14,740,872 B → 14,891,496 B` (`+147.1 KiB`). `Cargo.lock` 신규 추가 2개(`mimalloc`, `libmimalloc-sys`, 모두 MIT). 기본 빌드(`--features mimalloc` 미지정)는 `cc`/`psm`/`stacker` 0건 유지.
  - **스모크·실행 범위**: `x86_64`는 WSL2 Ubuntu 네이티브(32 vCPU / 30 GiB RAM, `worker_budget=4`) + `AlmaLinux 8.10` Podman(`--network=none`), `aarch64`는 Apple Silicon 호스트의 가상화 ARM64 Linux VM(`libkrun`, `Linux 7.2.11-300.fc45.aarch64`, 4 vCPU / 13 GiB RAM, 4096 B 페이지, `worker_budget=3`, `AlmaLinux 8.10` Podman `--network=none`, 베어메탈 아님). 양쪽 모두 `--version`/`--help`/`lab --list`, `MIMALLOC_VERBOSE=1` 초기화, 출력 SVG SHA-256 100% 일치 확인.
  - **대형(`large`, 총 415.5 MiB, 워밍업 1 + 교차 3회 중앙값) 요약 (`baseline` → `v3` 기본)**:
    - `L1` Verilog 1M (8×125k): `x86_64` `5.789s → 0.614s` (`-89.4%`, RSS `-4.8%`), `aarch64` `3.018s → 0.905s` (`-70.0%`, RSS `-5.6%`)
    - `L2` Liberty 64k (8×8k): `x86_64` `0.670s → 0.086s` (`-87.2%`, RSS `+84.3%`), `aarch64` `0.338s → 0.141s` (`-58.2%`, RSS `+72.1%`)
    - `L3` SPEF.gz 500k (2T): `x86_64` `0.594s → 0.526s` (`-11.5%`), `aarch64` `0.762s → 0.643s` (`-15.7%`)
    - `L4` VCD filter 10.4M (1T): `x86_64` `0.180s → 0.177s` (`-1.5%`), `aarch64` `0.134s → 0.133s` (`-0.9%`)
    - `L5` SDF+SAIF 500k (1T): `x86_64` `2.604s → 1.761s` (`-32.4%`, RSS `+2.1%`), `aarch64` `3.182s → 1.911s` (`-39.9%`, RSS `+2.1%`)
    - `L6` DEF+DRC 200k SVG (1T): `x86_64` `1.678s → 1.647s` (`-1.8%`, RSS `+20.9%`), `aarch64` `1.532s → 1.315s` (`-14.2%`, RSS `+21.0%`)
    - `L7` DEF xsec 200k (1T): `x86_64` `0.307s → 0.181s` (`-41.0%`, RSS `+0.8%`), `aarch64` `0.266s → 0.205s` (`-22.8%`, RSS `+0.8%`)
  - **중형(`med`, 각 5회)·`no_thp` 비교**: `v3` 기본은 `x86_64` 14/14, `aarch64` 14/14 전 케이스 회귀 없이 단축(`W1` `-89.8%`/`-80.0%`, `W2` `-88.6%`/`-85.5%`). `no_thp`(`MI_NO_THP=1`)는 소·중형 RSS를 낮추나 `aarch64` `L3`(`+5.0%`)·`L6`(`+1.8%`)·`W6`(`+4.8%`)에서 역전되고 `L2`/`L5`/`L7`이 11–22%p 느려져 기본 `v3`를 채택(저메모리 컨테이너에서는 런타임 `MIMALLOC_ALLOW_THP=0` 사용 가능).
  - **유의사항**: `aarch64` `os.wait4` `ru_maxrss`는 부모 Python `fork()` 바닥값(`~16 MiB`)이 포함되어 `W4`/`L4`(`16.0 MiB`)에만 영향을 줌. `aarch64` 실행 중 동일 VM에 사전 활성 컨테이너 1건이 있었으며 교차 실행으로 상쇄. 비-TTY `sililand layout` 색인 기동 경로는 미포함.

---

## 3. 동시성 총량 및 버퍼 메모리 회계 (`RG04`, `RG07`)

`worker_budget`은 **호출당** 최대 4(`w - 1 = 3`명 추가 + 호출 스레드)다. `w = 1`이어도 기존 상주 워커와 SPEF 리더는 별개이며, 외부 도구·런타임 내부 스레드는 제외한 겹침 추산이다.

| 시나리오 (`w = 4`, 5+코어 기준) | 동시 스레드 수 | 비고 |
|---|---:|---|
| 기동 스피너 + 전경 로드 (`loading.rs`) | 최대 5 | UI 1 + 로더 1 + 스코프 3 (`run_app_on` 전 종료) |
| TUI + `G4A` 사이드카 + `G3A` SPEF 파이프라인 | 3 | UI 1 + 사이드카 1 + SPEF 리더 1 (`256 KiB × 6 = 1.5 MiB` 평문 / gzip 추정 `~1.79 MiB`, 토큰 스크래치·스택·결과 RAM 별도) |
| TUI + `FlowRun` (두 stage 빌드 + Sixel 동시 병렬) | 최대 15 | UI 1 + Flow 4(배출 2·스캔 1·감독 1) + `FlowSession::start_read` 1 + 스코프 `3 × 3 = 9` |
| TUI + `--watch` + `--spef` + Sixel 팬 + 저장 리로드 | 최대 11 | UI 1 + Sixel 3 + 사이드카 1 + SPEF 1 + watch 1 + watch-scope 3 + notify 1 |
| 완전 유휴 TUI (사이드카·검색·재생·애니메이션·`--watch` 없음) | 대기 | 다른 wake 사유가 모두 `None`일 때 `event::read()` 블로킹(`--watch` 활성 시 200 ms poll 유지) |

---

## 4. 검증 게이트 · 신규 테스트 · 워커 브리프 규칙

### 4.1 필수 게이트 (Wave 2 완료 후, `$env:RUSTC_WRAPPER = ''`, `FG22`)
```powershell
$ErrorActionPreference = 'Stop'
Set-Location 'C:\Users\user\source\sililand'
$env:RUSTC_WRAPPER = ''

function Run([string]$name, [scriptblock]$cmd) {
  Write-Output "=== $name ==="
  & $cmd
  if ($LASTEXITCODE -ne 0) { Write-Error "FAILED: $name (exit $LASTEXITCODE)"; exit $LASTEXITCODE }
}

Run 'fmt'    { cargo fmt --all --check }
Run 'clippy' { cargo clippy --workspace --locked --offline --all-targets -- -D warnings }
Run 'test'   { cargo test --workspace --locked --offline }
Run 'bench'  { cargo bench --workspace --locked --offline --no-run }

foreach ($p in 'sililand-core','sililand-scene','sililand-liberty','sililand-netlist','sililand-spef','sililand-vcd','sililand-timing','sililand-phys') {
  Run "check $p" { cargo check -p $p --locked --offline }
  Run "test $p"  { cargo test  -p $p --locked --offline }
}
foreach ($combo in @(
  @('-p','sililand-netlist','--no-default-features'),
  @('-p','sililand-netlist','--no-default-features','--features','sv-parser'),
  @('-p','sililand-netlist','--no-default-features','--features','yosys'),
  @('-p','sililand-netlist','--all-features'),
  @('-p','sililand-timing','--no-default-features'),
  @('-p','sililand-timing','--all-features')
)) {
  $label = $combo -join ' '
  Run "check $label" { cargo check @combo --locked --offline }
  Run "test $label"  { cargo test  @combo --locked --offline }
}

Run 'release build' { cargo build --release -p sililand --locked --offline }

foreach ($spec in @(
  @('--test','die_map_perf'),
  @('--lib','reused_scratch'),
  @('--test','perf_f1_schematic_netlist')
)) {
  $label = "release ignored " + ($spec -join ' ')
  Run $label {
    $out = cargo test --release @spec --locked --offline -- --ignored --nocapture 2>&1
    $code = $LASTEXITCODE
    $out | Write-Output
    if ($code -ne 0) { exit $code }
    $ran = 0
    foreach ($l in $out) { if ($l -match 'test result: ok\. (\d+) passed;') { $ran += [int]$Matches[1] } }
    if ($ran -lt 1) { Write-Error "$label ran 0 tests"; exit 1 }
    $global:LASTEXITCODE = 0
  }
}

Run 'sync-version' { node scripts/sync-version.mjs --check }
Run 'npm.test'     { node --test scripts/npm.test.mjs }

Run 'package list' {
  $pkgList = cargo package --locked --offline --list -p sililand
  if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
  if ($pkgList | Select-String -Pattern '^docs/(SPEC|PLAN|PHASE|REVIEW).*\.md$') {
    Write-Error 'Forbidden docs packaged'; exit 1
  }
  $global:LASTEXITCODE = 0
}

# D3 미채택 동안 C 빌드 의존 3종 역의존성 0건 확인 (정상 exit 0 선검사 후 stdout 판정)
Run 'no cc/psm/stacker' {
  $errFile = [System.IO.Path]::GetTempFileName()
  try {
    $stdout = & cargo tree --locked --offline --target all -e normal,build -i cc -i psm -i stacker 2>$errFile
    if ($LASTEXITCODE -ne 0) { Get-Content $errFile | Write-Error; exit $LASTEXITCODE }
    if ($stdout) { Write-Error ("Unexpected dep tree:`n" + ($stdout -join "`n")); exit 1 }
  } finally { Remove-Item -LiteralPath $errFile -ErrorAction SilentlyContinue }
  $global:LASTEXITCODE = 0
}

# Cargo.lock 외부 4튜플 정렬 양방향 비교 (동수만 비교 금지)
Run 'Cargo.lock external tuples vs f4ee857' {
  function Tuples($rev) {
    $raw = (git show "${rev}:Cargo.lock") -join "`n"
    $list = foreach ($b in ($raw -split '\[\[package\]\]' | Select-Object -Skip 1)) {
      if ($b -match '(?m)^source\s*=\s*"([^"]+)"') {
        $src = $Matches[1]
        $n = if ($b -match '(?m)^name\s*=\s*"([^"]+)"') { $Matches[1] } else { '' }
        $v = if ($b -match '(?m)^version\s*=\s*"([^"]+)"') { $Matches[1] } else { '' }
        $c = if ($b -match '(?m)^checksum\s*=\s*"([^"]+)"') { $Matches[1] } else { '' }
        "$n|$v|$src|$c"
      }
    }
    @($list | Sort-Object)
  }
  $diff = Compare-Object (Tuples 'f4ee857') (Tuples 'HEAD')
  if ($diff) { $diff | Out-String | Write-Error; exit 1 }
  $global:LASTEXITCODE = 0
}
```
- **커밋별 독립 게이트**: 각 커밋은 `fmt`·`clippy`·`test` 개별 통과. `G0`는 로컬 3개 패키지(`sililand-timing`, `sililand-vcd`, `sililand-liberty`)에 `memchr` 간선이 각각 정확히 1회 추가됐는지 확인하고, `G1`–`G4C`는 `git diff <G0>..HEAD -- Cargo.lock`이 비어 있는지 확인(버전 인상 커밋은 별도 식별).
- **`size_of` / `size_of_val` 8종·10개 단언 유지**: `BvhNode <= 28` (1), `LogicVal == 24` (1), `(u64, LogicVal) == 32` (1), `PhysShape <= 56` (2), `CellRef <= 96` (1), `SceneItem <= 64` (1), `Primitive <= 48` (1), `DieMap.tiles <= 262_144` (2).

### 4.2 테스트 배치 (`FG01` — 통합 vs 모듈 단위 분리)
비공개 구현(`cone` CSR/`Graph`·`BitGroups`·`parse_spef_pipelined`·VCD 티어 임계치·`VcdActivityKey`·`LoadConfig` 내부·`main.rs::input_bytes`·`FlatBvh`·`Budget`·`SixelScratch`·`worker_budget`·`reverse_initialized`·`event_loop` 대기/가상 시각)은 **각 소유 파일의 `#[cfg(test)]` 모듈 단위 테스트**로 검증하고, 루트 `tests/perf_g*.rs` 8파일은 공개 API·CLI 파일 보존·헤드리스 키 동작만 검증한다.

1. **`tests/perf_g1_timing_drc.rs`** (+ 모듈 단위): SDF 청크 경계 UTF-8·`\` 문자·`DIVIDER`/`TIMESCALE` 순서·후행 `)` EOF·`.sdf.gz` 트레일러·`SdfIndex` 3조회 규칙; SAIF `IG == 0`·닫힘 뒤 미닫힌 `/*`/문자열/UTF-8·손상 `.saif.gz`; `report_power` `=`·규칙 재검사·개행 없는 EOF; SDC `\\\r\n`·`\\`+`\n`·중괄호 안 가짜 clock·`;#`·`-filter`; `load_timing_with_cts` 동등성·일반 `load_timing` CTS 생략; DRC I/O-only 오류 래핑·`DrcIndex` 65+ 원순번·`None` 우회.
2. **`tests/perf_g2_liberty_yosys.rs`**: Liberty `BufReader` 8–32 B 청크 경계 `//`·`/*`·`*/`·`\\`·`\"`·`\r\n`·스킵 그룹 미닫힘 `{`·`want_seq=false` `is_clock`/후행 단위; Yosys 역순/셔플 키 `Design` 동등성·중복 모듈 키·후행 쓰레기 `de.end()`·`IgnoredAny` 내부 잘못된 UTF-8·중간 오류 시 호출자 `meta` 무오염·`None` 시 파라미터 미생성.
3. **`tests/perf_g3_csr_spef.rs`** (+ 모듈 단위: `cone` `Offsets::Usize`/빈 CSR/`BitGroups` 4접근자, `parse_spef_pipelined` 짧은 read·`Ok(buf)` 뒤 `Err(e)`·조기 종료 데드락): `compute_cone` 대조; `CompareMap` 3종류 ID 겹침·중복 이름·`PartialEq`·`set_matches`; `load_spef` `READ_BYTES` 1회 계측·오류 컨텍스트.
4. **`tests/perf_g2_vcd.rs`** (+ 모듈 단위: `2^30` 승격 임계치, `VcdActivityKey`, `LoadConfig` 내부, `main.rs` `load_design`): 청크 경계 UTF-8(주석 포함)·후행 개행 EOF `line 2`; `#10 0! #30 0! #20 1!`·`#0 0! #5 1! #5 0!`·빈 `#5 #5`; 128비트 내 1비트 스칼라·0폭 `b0 `; 1–4자/`#`/`$end`; `trim_oldest` 인덱스 시프트; `PartialEq` 티어/스코프 독립성; `export --vcd` 필터 로드(선언 미링크 신호 `t=0` 보존·손상 `.vcd.gz`·별칭); 미링크 고빈도 신호에서 `Max TC` 변화.
5. **`tests/perf_g3_phys_oasis.rs`** (+ 모듈 단위: `CrossProbeMap::reverse_initialized`, `Budget::admit_run` 몫/나머지): `CrossProbeMap` `insert_phys` 이동·`Clone`·`PartialEq`; `hier.rs` `max == 0`·0폭/0높이 캔버스·미색인 셀; OASIS `u32::MAX × u32::MAX` `Rep::Grid` 로드·`export_scene` `File::create` 전 오류(신규 미생성·기존 바이트 보존)·`die_map` 희소/조밀·`congestion` 전 지점 포화/큰 중첩·`cross_section` 연속 run 병합/대각선·반복 `TEXT` `resolve()` 및 2복제/1D 비축약.
6. **`tests/perf_g4_async.rs`** (+ 모듈 단위: `main.rs::input_bytes`, `sidecar_wait`, 조기 단절 패닉): 8작업 부분 실패·`timing+cts`→`sdc`→`sdf` 도착 시 `t` 토글 유지·Sandbox 중 `--vcd` `stashed_vcd`·`BottomDock::CrossSection` 유지·`activity_mode == Off`/`!show_cts_skew` 무재질의·`--watch` 도착 전후 성공/실패 reload·세 뷰어 종료 후 `stderr` 출력·`READ_BYTES` 작업별 계측.
7. **`tests/perf_g4_parallel.rs`** (+ 모듈 단위: `worker_budget`, `FlatBvh` 다중 루트, `SixelScratch` 병렬 크기 2프레임 포인터 재사용 및 `release()`): `FlatBvh`·`build_die_map`(경계 횡단 오목 다각형·회전 격자)·`SixelScratch::encode`·다중 Verilog(앞 파일 `` `define ``→뒤 파일 폴백·허용 지시어 전용·`READ_BYTES` 직렬 대조)·다중 Liberty(`first_err` `fetch_min`·조합 셀의 앞 `seq` 제거) 직렬 vs 병렬 비트/바이트 동등성.
8. **`tests/perf_g4_search.rs`** (+ 모듈 단위: 가상 시각 50 ms 디바운스·256회 방문 양보·`SearchCursor` 200/201 보류·`Down` 목표·`apply_loaded_lesson` 플래그 이관): 헤드리스 동기 유지·미완료 `Enter` 플러시·`reload_with_sim_meta`(성공/실패)·`refresh_search`·`Esc` 세대 폐기.

### 4.3 워커 실행 규칙
- 저장소 `C:\Users\user\source\sililand`, Windows 환경(`rg` 미설치 → `git grep`), Cargo 실행 시 `RUSTC_WRAPPER=""`.
- Git Bash heredoc은 `<<'EOF'`(단일 따옴표). 임시 디렉터리는 `Remove-Item -LiteralPath` 또는 `node -e "fs.rmSync(...)"`(**`rm -rf` 금지**). 신규 테스트는 임시 파일을 스스로 정리.
- 보고 형식은 `anti-defensive-build` §5(완료 여부·커밋 해시·clean / `Core: estimated N, actual M. Added: code X, tests Y.` / Added guards / Left out / For the owner + 게이트 결과).

---

## 5. `anti-defensive-build` 보고 섹션

### 5.1 Added guards
| Guard | 평소 사용에서 닿는 경우 | 사용자에게 보이는 것 |
|---|---|---|
| `GRID_EXPANSION_MAX = 1_000_000` **(삭제 → 아래로 대체)** | OASIS 누적 반복 100만 개 초과 열기 | 로드 거절 제거(지연 저장으로 열림) |
| `export_scene` 표현·할당 가능성 검사 (`G3B-02`, `FG12`) | 최대 격자나 중첩 배열을 전체 SVG로 저장 | `isize::MAX / size_of::<T>()`·`try_reserve_exact` 실패 시 `File::create` 전 오류 반환(파일 미생성·기존 파일 보존) |
| 비선택 대량 반복 `TEXT` 표본 표시 (`G3B-03`, `FG13`, 예산 쿼리 전용) | 예산 뷰에서 비선택 반복 글자가 활성 축·실제 가시 수·예산을 초과 | 대표 표본만 표시(피치 단독 축약 없음; 선택 가능·일반 조회·저장은 무손실) |
| `VcdData` `t_idx >= 2^30` 넓은 티어 (`G2A-02`, `FG09`) | 0부터 센 고유 시각 인덱스가 `2^30`에 도달 | 표시·저장값 동일, 내부 저장만 `u32` → `u64`(62비트 인덱스) 전환 |
| `cone::Offsets::Usize` (`G3A-01`, `FG05`) | 한 CSR 링크 수가 `2^32` **이상** | 결과 동일, 내부 오프셋만 `usize` 전환 |
| `Sixel`/`FlatBvh`/`die_map`/SPEF 직렬 임계치 (`G3A-03`, `G4B`) | 소형 입력 또는 비정규 SPEF(`FG06`) | 결과 동일, 스레드 생성 없이 직렬 실행 |
| `DrcIndex` 0–64건 / `u32` 우회 (`G1-06`) | 소형 DRC 보고서 | 결과 동일, BVH 미구축 |
| `Sandbox` 활성 중 `--vcd` 도착 시 `stashed_vcd` 보관 (`G4A-02`) | `--vcd` 로딩 중 `S`로 Sandbox 실행 | Sandbox 파형 유지, 종료 시 도착분 복원 |
| 사이드카 부분 실패 배지 + 상태바 1회 + 종료 `stderr` (`G4A-03`, `FG18`) | 대화형 TUI에서 오타/손상 사이드카 전달 | TUI·성공분 유지, 제목 앞 오류 수·상태바 1회·종료 `stderr` 출력(`export`는 즉시 실패) |
| `worker_budget = (N-1).clamp(1, 4)` (`G4B`) | 다중 코어 대형 로드/Sixel | 1–2코어 직렬, 호출당 최대 4명 |
| `Search` 50 ms 디바운스 + 3–4 ms 양보 목표 (`G4C`, `FG21`) | 대형 설계 `/` 검색 타이핑 | 256회 방문마다 시각 확인하며 점진 표시, `Enter` 시 확정 후 이동 |

### 5.2 Left out, and the result
- **`SdfData` `f32`/CSR 전환**: `tests/sta_sdf.rs:35` `1e-9` 정밀도·공개 `f64` 필드 유지를 위해 `H3`로 이관(전체 문자열·DOM 중복만 `G1-01`에서 제거).
- **`ActivityMap` 희소 `series_toggles` 및 스코프 트리**: 공개 `Vec<u64>` 인덱스 계약 유지를 위해 `H3`로 이관.
- **TUI 드릴다운 2패스 VCD 지연 재로드**: `TrackedFile` 미-`Seek`·`.vcd.gz` 재해제·자식 핀 조회·`SaveVcd` 때문에 `open`/`open_layout`은 전체 `load_vcd` 유지(`export --vcd`만 필터 로드).
- **VCD 3자 base-94 평면 표(`~3.17 MiB`)**: 실측 전환 근거 전 `foldhash` 맵 유지.
- **선택 가능 항목·`summary_box` 예산 (`D6=B`) / `SearchWorker` 3-`Arc` (`D5=B`) / `cross_section` 기존 `AREF` 루프(`:323-353`)**: 이번 범위 제외.
- **`SdcConstraints` `*`/`?` glob · 범용 `SexprLexer` · `CountingFile` 읽기 중 원자 취소 · `Flow`+`Sixel` 전역 세마포어 · `--jobs` CLI · `--watch` `.lib` 감시 · 전경 사이드카 존재 사전 검사**: 미추가.
- **실무 기능 피드백 `#1/#3/#4/#5/#8/#9/#11` · `tests/` `%TEMP%` 정리 · Wave 3 `H1–H3`**: 별도 트랙 유지.

### 5.3 For the owner
- **`D3`–`D7` 및 `G4A` UX**: §1.3에 확정 반영 완료(`D3` 보류, `D4`–`D7` 안 A, `G4A` 제목 앞 오류 수 + 상태바 1회 + 종료 `stderr`).
- **착수 승인**: v2.0([PHASE_G_PERF_PLAN.md](file:///C:/Users/user/source/sililand/docs/PHASE_G_PERF_PLAN.md)) + 검수 보고서([REVIEW_G_PERF.md](file:///C:/Users/user/source/sililand/docs/REVIEW_G_PERF.md))를 로컬 `main`에 커밋한 뒤 `G0` → 배치 1(`G1 ‖ G2B ‖ G3A`) → `G2A` → `G3B` → 배치 2(`G4A ‖ G4B`) → `G4C` 순으로 구현할지(워커: Claude Code `claude-opus-5-5`, `xhigh`) 확인해 주세요.

---

## 6. Codex 검수 반영 추적표 ([REVIEW_G_PERF.md](file:///C:/Users/user/source/sililand/docs/REVIEW_G_PERF.md))

| ID | 반영 위치 | 요약 |
|---|---|---|
| `FG01` | `§1.5`, `§2.4`, `§2.6`, `§4.2` | 비공개 내부 검증을 소유 모듈 `#[cfg(test)]` 단위 테스트로 분리, 새 공개 디버그 API 금지 |
| `FG02` | `§2.2 G1-02`, `§4.2` | SAIF 닫힘 뒤 남은 토큰을 저장 없이 EOF까지 스캔해 UTF-8·어휘 오류·gzip 꼬리 동시 검증 |
| `FG03` | `§1.2`, `§2.2 G1-05`, `§2.5 G2A-05` | 공통 timing reader의 CTS 수집 선택화(`load_timing`/`StaBundle::load` CTS 생략), `Startpoint:`/EOF 플러시 `slack.is_some()` 앞 배치 |
| `FG04` | `§1.4`, `§2.3 G2B-02` | Yosys 입력단 `Utf8Reader` + `de.end()?` + 오류 문맥 분리 + 모듈별 `meta` 스테이징 |
| `FG05` | `§2.4 G3A-01`, `§5.1` | 미분할 `BitGroups` 4접근자 전부 구현, 빈 `Csr::get` `&[]`, `>= 2^32` `Usize`, 링크/그룹/깊이 범위 분리 |
| `FG06` | `§2.4 G3A-03`, `§5.1` | 비정규/FIFO SPEF 단일 스레드 유지, 양수 `read` 즉시 전달(`Interrupted`만 재시도) |
| `FG07` | `§2.5 G2A-05`, `§2.7 G4A-01` | `main.rs:1285-1293` `warn_diagnostics` 보존·`load_design_with_sim_meta` 정리, `paths`/`load`/import 정리 |
| `FG08` | `§1.5`, `§2.5 G2A-02/03/04` | `VcdHeader`↔`match_module` 연결, 공개 `VcdDesignLink.by_ref` 표준 맵 유지, `sim` 이스케이프 순서, `add_signal` 별칭 재사용 |
| `FG09` | `§2.5 G2A-02`, `§5.1` | 인접 중복 시각 재사용, 역행 시 전 티어 재매핑·시간 키만 안정 정렬, `t_idx=2^30` 시프트 전 승격, `trim_oldest`, `PartialEq` |
| `FG10` | `§2.5 G2A-01/04` | 필터 로드 전 선언 ID의 시간 처리(`t=0` 주입) 유지, 2패스 헤더 대조·비재오픈 폴백, 벡터 2-토큰 스크래치, 주석 UTF-8 |
| `FG11` | `§2.6 G3B-01` | `build()` 순방향 전용 쓰기 분리, `insert_phys` 변이 전 초기화, `Clone` 순서 보존, `PartialEq` 관측 순서 비교 |
| `FG12` | `Don't`, `§2.6 G3B-02/03`, `§5.1` | `export_scene` `filter_layers` 후 가시 수 메모·0가지 스킵·`isize::MAX/size_of`·`try_reserve_exact`, `perf_f3_phys.rs` 계약 예외 명시 |
| `FG13` | `§2.6 G3B-02/03`, `§5.1` | 피치 단독 축약 삭제, 비선택 대량 반복 `TEXT`만 표본, `max==0` 1회 순회, 0폭/0높이 `ensure_*` 전 분기, `admit_run` 몫/나머지 |
| `FG14` | `§2.6 G3B-03` | `die_map` 공통부 추출, 희소 격자 정확 box/polygon, 조밀 격자 타일 점유율, 레이블 제외 |
| `FG15` | `§2.6 G3B-03` | `congestion` 전 `shapes` 증가 지점(`:491`, `:503`) 포화 통일, 동위치 배수·큰 중첩 타일 집계 |
| `FG16` | `§2.6 G3B-03`, `§5.2` | `cross_section` 연속/동위치 run 병합, 요소 폭 확장 열 범위, 특이 행렬 축 투영, 임의 상한 미추가, `AREF` 분리 명시 |
| `FG17` | `§2.5 G2A-03`, `§2.7 G4A-02` | `Copy` `VcdActivityKey` 세대, `ACTIVITY_POWER` 전 재계산, `max_toggles` 선택분 누적, `--watch` reload 우선 적용, `CrossSection` dock 유지 |
| `FG18` | `§2.7 G4A-03` | 3뷰어 공유 터미널 복원 후 `stderr` 출력(`Err` 포함), 제목 앞 배지, 동시 실패 큐, `redraw \|=`, 조기 단절 패닉 전파 |
| `FG19` | `§2.8 G4B-03` | `die_map` 불변 상태/행 슬라이스 분리, `covered`·`lattice_reach` 전역 계산, 쓰기만 `[r0, r1)` 한정 |
| `FG20` | `§2.8 G4B-05/06` | `fast::try_parse_file` 기존 지시어 허용 유지, 폴백 부분 모듈 폐기, `scope` 진입 전 `read_counter()` 캡처·전파 |
| `FG21` | `§2.9 G4C` | `SearchCursor` 201번째 일치까지 점진 탐색, 256회 방문(불일치 포함), `Down` 목표, `input`/`view` 예약 경로, `apply_loaded_lesson` 이관 |
| `FG22` | `§4.1` | 매 명령 `$LASTEXITCODE` 검사, 릴리스 `--ignored` 1건+ 실행 확인, `package --offline`, `cargo tree -e normal,build` exit 선검사, `Cargo.lock` 정렬 양방향 스크립트 |
| `RG01`–`RG08` | `§1.2`, `§1.5`, `§2.2`–`§2.8`, `§3`, `§4.2` | SDF 3조회 규칙, `report_power`/`sdc`/`timing`/`drc` 경계, Liberty `fetch_min`·Yosys leaf 동등성, `by_bus` 해셔·SPEF 6버퍼 순환, BVH 다중 루트·Sixel 2프레임, 3경로 전경 입력, Flow 15스레드 추산, 파일 수·`<=` 표기·Zig `0.13.0`·문구/규모 보정 |
