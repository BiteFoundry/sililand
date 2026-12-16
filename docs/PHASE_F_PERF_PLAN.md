# `sililand` Phase F/G/H 통합 성능 최적화 계획서 (v2.0): 메모리 · 지연 · CPU (10M–50M 셀 대응)

```text
Goal: 1차(`v0.7.0` 실규모 평가 + CPU)와 2차(10M–50M 셀) 조사에서 확인된 메모리·지연·CPU 병목과 33초 빈 화면 결함을 3-Wave(Phase F: 기존 공개 타입·시그니처 유지, Phase G: 스트리밍·1-워커 비동기·제한 병렬, Phase H: 50M 풀셋 CSR/SoA·사이드카 캐시)로 분해해, `unsafe_code = "forbid"`와 기존 `v0.8.0` 동작 계약을 유지하면서 단계적으로 구현한다.
Size (테스트·문서·lockfile·기존 테스트 제외, 구현 코드 추정; 3x 도달 시 중단 후 보고):
  - Wave 1 (Phase F, 7커밋):
    - F0 (프로파일·의존성·`Cargo.lock`·`sililand-core` I/O): core ~60줄 (3x: 180줄)
    - F1 (Wide Bus·Schematic·Cone·Compare·Netlist): core ~520줄 (3x: 1,560줄)
    - F2 (SPEF·Timing·VCD Link·Overlays): core ~600줄 (3x: 1,800줄)
    - F3 (Physical Layout·`FlatBvh`·`DieMap`): core ~340줄 (3x: 1,020줄)
    - F4 (`sililand-scene`·Render·Export·Minimap·`tmux` probe): core ~440줄 (3x: 1,320줄)
    - F5A (TUI App·Overlays·View·Search·Inspector·Navigation·기동 호출부): core ~560줄 (3x: 1,680줄)
    - F5B (`main.rs`·Loading·Event Loop·Flow·PnR·Sandbox): core ~340줄 (3x: 1,020줄)
  - Wave 2 (Phase G, 4커밋, 소~중 API 변경): G1 ~650줄 / G2 ~850줄 / G3 ~600줄 / G4 ~480줄
  - Wave 3 (Phase H, 3커밋, `0.9`/`1.0` 주요 API 변경): H1 ~1,100줄 / H2 ~850줄 / H3 ~750줄
Don't:
  - `sililand*` 9개 패키지 내 `unsafe` 코드 금지 (`unsafe_code = "forbid"`, `memmap2` 금지)
  - `rayon`, `tikv-jemallocator`, `zstd` 신규 도입 금지 (병렬화는 `std::thread::scope` + 상한)
  - Wave 1에서 기존 공개 타입·필드·시그니처 변경, 버전 인상(`0.8.0` 유지), `d2e0540:Cargo.lock` 대비 외부 패키지 `(name, version, source, checksum)` 양방향 차집합 발생 금지 (F0의 로컬 패키지 의존 간선 갱신 1회만 허용)
  - Wave 1에서 `F1`–`F4`가 `Cargo.toml`·`Cargo.lock`을 다시 수정 금지
  - `[profile.release]`를 `panic = "abort"`로 변경 금지 (`src/tui/loading.rs:90,126-131`이 워커 패닉을 `join()`으로 복원)
  - 기존 테스트 삭제·완화 금지 (특히 `fast.rs:1092-1099`, `tests/schematic_layout.rs:673-680,710-737`, `tests/cts_skew.rs:558-572`, `tests/phys_def_xprobe.rs`, `tests/def_icc2.rs`, `tests/phys_oasis.rs`, `tests/render_surfaces.rs:1300-1326`, `tests/svg_plotter.rs`, `tests/tui_spef_rc.rs:267-281`, `tests/tui_bc_analysis.rs:278-294,586-610`, `tests/flow_runner.rs:1185-1238`, `size_of` 불변식 7종)
  - 전체 내보내기(`export`/`e`)를 뷰포트나 요약 카드로 조용히 대체 금지; 생성 불가 시 파일을 열기 전에 오류 반환
  - 무제한 스레드 스폰·영수증·파일 락·저널·임시파일-rename 추가 금지
  - 구현 커밋에 `docs/PHASE_F_*`, `docs/REVIEW_F_*` 일괄 스테이징 금지; `git push`, `rm -rf`, `crates.io`/`npm` 퍼블리시 금지
Done when:
  - `F0`–`F5B` 각 커밋이 개별 빌드되고, `F0` 포함 모든 커밋에서 `d2e0540:Cargo.lock` 대비 외부 패키지 튜플 양방향 차집합 0건
  - Wave 1 완료 후 §6.1의 모든 명령이 exit 0으로 통과 (개별 8개 패키지 `check`/`test`, `netlist` 4조합·`timing` 2조합 `check`/`test`, 벤치 컴파일, `die_map_perf`·`reused_scratch` 중앙값 `< 8.0 ms`, `size_of` 7종 유지, `cargo package` 금지 문서 매치 0건)
  - §6.2의 트랙별 신규 회귀·성능 테스트 전부 통과
  - Wave 2·3은 각 진입 게이트 통과 및 줄 번호 재확인 후 순차 실행
Objections: §7(Added guards / Left out, and the result / For the owner) 및 §8(Codex 검수 FF01–FF31 / RF01–RF08 반영 추적표) 참조
```

---

## 1. 기준선 · 정책 결정 게이트 · 3-Wave 개요

### 1.1 기준선
- **기준 커밋**: `main @ d2e0540` (`v0.8.0`), `rustc 1.99.1 (58cf8f9c3 2026-10-13)`, Rust Edition `2024`, `unsafe_code = "forbid"`, MIT.
- **기존 테스트 기준선** (v0.8.0 릴리스 기재값): `cargo test --workspace --locked` — `92` suites, `904 passed / 0 failed / 16 ignored`.
- **`Cargo.lock`**: v4, 총 `359`개 (워크스페이스 9개 + 외부 `350`개). `zlib-rs 0.6.9`, `foldhash 0.2.0`, `hashbrown 0.17.2`(0.12.3과 공존), `memchr 2.8.4`, `unicode-width 0.2.3`, `itoa 1.0.19` 모두 로컬 레지스트리에 존재.
- **v2.0 개정 근거**: v1.0(blob `2b25193f`)에 대한 Codex(`gpt-6.3-astra`, `xhigh`) 독립 정적 검수([REVIEW_F_PERF.md](file:///C:/Users/user/source/sililand/docs/REVIEW_F_PERF.md))의 필수 수정 `FF01`–`FF31`(31건), 보완 권고 `RF01`–`RF08`(8건), `anti-defensive-build` §3 가드 감사, §4 Wave 2·3 계약 지적을 전부 반영했다.

### 1.2 Wave 1 신규 공개 심벌 허용 범위 (`FF02`)
Wave 1은 **기존 공개 타입·필드·함수 시그니처를 변경하지 않는다.** 아래의 **추가(additive)** 심벌만 허용한다(그 외는 `pub(crate)` / `pub(in crate::tui)` / 비공개):
- `sililand_scene`: `SceneSortScratch` + `Scene::visible_items_into_with_scratch` (또는 `src/render/` 내부 전용이면 추가 없음).
- `sililand_timing::power`: `ActivityMap::from_vcd_filtered` (`#[cfg(feature = "vcd")]`).
- `sililand_vcd`: `match_module_with_root` (필요 시).
- `sililand::schematic`: `MAX_SCHEMATIC_NODES`, `summary_scene` (`pub(crate)`로 충분하면 비공개 유지 — `src/main.rs`에서 쓰지 않으므로 `pub(crate)`로 한정).
- `src/main.rs`에서 호출할 `--compare` 공유 `.lib` 로드는 기존 공개 파서(`sililand::verilog::parse_verilog_with_sim_meta`, `sililand::yosys::parse_yosys_json_with_sim_meta`, `sililand::liberty::load_liberty_with_seq`)를 `src/main.rs`에서 직접 조합하거나 `LoadConfig::load_with_shared_lib`을 `pub`으로 1개 추가한다. **본 계획은 `src/main.rs`에서 기존 공개 파서를 조합하는 안을 택해 새 공개 API를 늘리지 않는다.**

### 1.3 정책 결정 게이트 (`D1`–`D3`)

| ID | 항목 | 적용 | 권고 | 성립 조건 / 폴백 |
|---|---|---|---|---|
| **`D1`** | `flate2` `["zlib-rs", "runtime_detection"]` | `F0` | **ON** | 로컬 `flate2 1.1.11` + `zlib-rs 0.6.9`(`build.rs` 없음, Rust allocator) 조합 확인 완료. `png`가 `rust_backend`를 켜도 C 백엔드가 없어 `zlib-rs`가 선택됨. [README.md](file:///C:/Users/user/source/sililand/README.md#L3)의 백엔드 문구 갱신. 단독 `core`·통합 그래프의 연결 멤버·손상·OASIS·정적 `musl` 동작 확인. **OFF 폴백**: 현행 `features = ["rust_backend"]` 유지(`runtime_detection` 추가 시 `crc32fast/std` 활성). |
| **`D2`** | 기존 `Cargo.lock` 크레이트 사용처 한정 승격 | `F0` | **사용처 한정 ON** | 외부 350개 튜플 변화 **0건**(로컬 패키지 `dependencies` 간선만 `F0`에서 1회 갱신). 단독 `sililand-timing --no-default-features`는 내부 `core`+`timing`만 포함하며, STA 5크레이트 합집합의 외부 직접 의존성·전이 패키지·루트 통합 feature를 `cargo tree`로 구분 기록한다. 해시 충돌 비용과 반복 순서가 출력에 미치는 영향을 테스트로 고정한다. **OFF 폴백**: `std::collections::HashMap` 유지. |
| **`D3`** | `mimalloc` v0.1 (`#[cfg(target_env = "musl")]`) | `G4` | **G3 이후 보류** | `G1`–`G3` 완료 후 `x86_64`/`aarch64-unknown-linux-musl`에서 실제 할당 시간·피크·총 시간을 측정해 결정(15%는 후보 조사 기준). 채택 시 `Cargo.toml`·`Cargo.lock`·`README.md:3`·`package.json:4` 소유권을 `G4`에 추가하고 Zig `0.13.0` 두 타깃 빌드·정적 링크·실행을 확인한다. |

### 1.4 3-Wave 실행 DAG & 측정 지표 (`RF08`)

| Wave | 커밋 순서 | 주요 측정 항목 (입력 수·폭·중복·압축률·기기·릴리즈·`D1`/`D2` 명시) |
|---|---|---|
| **Wave 1 (Phase F)** | `F0` → `F1 ‖ F2 ‖ F3 ‖ F4` → `F5A` → `F5B` | 8k/30k 버스 방출 간선 수·피크 RSS, 스칼라 회귀율, `t`/`x`/`{`/`}` 토글 시간, SPEF 읽기/파싱 시간·피크 RSS, 50k+ 요약 구성 시간, `die_map_perf`·`reused_scratch` 중앙값, 프레임당 할당량·드레인 상한 |
| **Wave 2 (Phase G)** | `G1` → `G2` *(파서 내부만 병렬, `main.rs` 연결은 `G2` 통합)* → `G3` → `G4` | SDF/SAIF/VCD/Yosys 스트리밍 피크 RSS, Liberty 스킵 시간, `cone`/`Compare`/`CrossProbe` 상주 RSS, 첫 화면 표시(TTFF) 단계별 분리, 1-워커/상한 병렬 동시 작업 수 |
| **Wave 3 (Phase H)** | `H1` → `H2` → `H3` | 1M/10M/50M 합성 Netlist B/cell, DEF 상주 RSS, SPEF/사이드카 상주 RSS·검증 포함 재오픈 시간 |

```text
F0 (Cargo.toml, crates/*/Cargo.toml, Cargo.lock, io.rs, README.md)
 ├──► F1 (src/schematic/*, crates/sililand-netlist/*)                      [병렬 worktree]
 ├──► F2 (crates/sililand-{spef,timing,vcd}/*, src/{phys/spef,sta/*,power/overlay,vcd/overlay}.rs) [병렬]
 ├──► F3 (crates/sililand-phys/*)                                          [병렬 worktree]
 └──► F4 (crates/sililand-scene/*, src/render/*, src/export/svg.rs)        [병렬 worktree]
        └──► (F1, F2, F3, F4 전부 병합)
               └──► F5A (src/tui/app/*, sta_state, analysis, waveform, view, input, modals, search, inspector, mod.rs 기동 호출 2곳)
                      └──► F5B (src/main.rs, src/phys/flow.rs, src/tui/{mod,loading,flow_session,pnr_session,sandbox}.rs)
```

---

## 2. Wave 1 — Phase F: 상세 작업 명세 (기존 공개 타입·시그니처 유지)

### 2.1 `F0` — 프로파일 · 의존성 · `Cargo.lock` · `sililand-core` I/O (Commit 1)
- **소유 파일**: `Cargo.toml`, `crates/sililand-{netlist,spef,timing,vcd,phys}/Cargo.toml`, `Cargo.lock`, `crates/sililand-core/src/io.rs`, `README.md` (`sililand-liberty`/`core`/`scene` 매니페스트는 Wave 1 미수정).
- **작업 명세**:
  1. **`F0-01` `[profile.release]`** ([Cargo.toml](file:///C:/Users/user/source/sililand/Cargo.toml#L90-L92)): `codegen-units = 1` 추가(`lto = "thin"`, `strip = true`, `panic = "unwind"` 유지).
  2. **`F0-02` `flate2` (`D1`)** ([Cargo.toml](file:///C:/Users/user/source/sililand/Cargo.toml#L26)): `features = ["zlib-rs", "runtime_detection"]` 설정, [README.md](file:///C:/Users/user/source/sililand/README.md#L3)의 `miniz_oxide` 문구를 `zlib-rs`로 갱신.
  3. **`F0-03` 기존 크레이트 사용처 한정 연결 (`D2`, `FF01`)**:
     - 루트 `[workspace.dependencies]` 추가: `foldhash = "0.2"`, `hashbrown = { version = "0.17", default-features = false, features = ["inline-more"] }`, `memchr = "2.8"`, `unicode-width = "0.2"`, `itoa = "1.0"`.
     - 실제 Wave 1 사용처만 `[dependencies]`에 상속:
       - 루트 `sililand`: `foldhash`, `itoa`, `unicode-width`
       - `sililand-netlist`: `foldhash`, `hashbrown`, `memchr`
       - `sililand-spef`: `foldhash`, `hashbrown`, `memchr`
       - `sililand-timing`: `foldhash`
       - `sililand-vcd`: `foldhash` *(내부 맵 사용 시)*
       - `sililand-phys`: `foldhash`
     - `F0`에서 **오프라인 1회** `cargo check --workspace --offline`(`--locked` 없이 1회만 — `cargo generate-lockfile` 금지)로 `Cargo.lock:2342-2447`의 로컬 패키지 의존 간선만 갱신한 뒤, `d2e0540:Cargo.lock` 대비 외부 패키지 튜플 양방향 차집합 0건을 확인하고 이후 모든 명령을 `--locked --offline`으로 실행한다.
  4. **`F0-04` 256 KiB `bufread::MultiGzDecoder` (`FF01`, `RF01`)** ([io.rs](file:///C:/Users/user/source/sililand/crates/sililand-core/src/io.rs#L13-L21), `:206-238`):
     - 공개 `pub enum MaybeGzFile`의 `flate2::read::MultiGzDecoder<File>`는 유지하고, 비공개 `TrackedInner::Gz`만 `Box<flate2::bufread::MultiGzDecoder<BufReader<CountingFile>>>`로 변경(별칭 `BufMultiGzDecoder`로 구분, `CountingFile`은 디코더 아래 유지, 내부 `BufReader::with_capacity(256 << 10, file)`).
     - `open_buf_tracked`(`:236`)의 외곽 용량을 `64 << 10` → `256 << 10`으로 상향.
  5. **`F0-05` `read_to_string_maybe_gz` `.gz` 초기 예약 (`FF01`, `RF01`)** (`io.rs:76-94`):
     - 카운터 유무 두 경로 모두 `.gz`일 때 `metadata().len().saturating_mul(4).min(256 << 20)`을 `usize::try_from` + `try_reserve`로 초기 예약(초기 예약 최대 256 MiB, 실제 읽기는 계속 진행). 일반 `.gz` 전체 읽기도 카운터 없는 `open_tracked` 경로를 재사용할 수 있으면 단일화.

---

### 2.2 `F1` — Wide Bus · Schematic · Cone · Compare · Netlist (Commit 2, `F2‖F3‖F4` 병렬)
- **소유 파일**: `src/schematic/{mod,route,cone,compare}.rs`, `crates/sililand-netlist/src/{verilog.rs,verilog/fast.rs,yosys.rs}`, 신규 테스트 `tests/perf_f1_schematic_netlist.rs`
- **작업 명세**:
  1. **`F1-01` `BitKey` 조기 분리 & `cone` 역매핑 (`FF05`, `RF02`)** (`src/schematic/mod.rs`, `src/schematic/cone.rs`):
     - `build_nodes`(`mod.rs:138-140,211-229,235-279,305-319`)에서 표현식과 반복 참조가 사라지기 **전에** 라우팅용 `NetId`와 연결/방향 추론용 `BitKey`를 분리한다.
     - `!module.net(id).is_bus()`이면 `BitKey::Whole(id)` 단일 분기(단일 폭 선언은 스칼라, 식 범위는 폭 미확정 버스). 버스 넷이라도 `verilog.rs:479-490`에서 이스케이프가 풀리므로 해당 `Net::name` 전체 일치를 먼저 비교한다.
     - `src/sim/expr.rs:288-318` 규약을 따르되 선언 LSB/오름·내림차순을 보존한다: `[i:i]` → `Bit(id, i)`, `{b[3], b[0]}` → 두 구간, `assign y[0:1] = b[3:2]`는 겹침 검사만 정규화하고 비트 대응 순서는 유지. 복합식은 `Whole(id)`로 보수 처리(명시).
     - `Whole↔Whole`, `Whole↔선택`, 부분 겹침을 **방향별**로 연결하되 서로 다른 비트끼리 양방향 허브로 전이되지 않게 한다.
     - `cone.rs`(`:164-208,213-246,261-278`): 내부 인덱스·시드·`assign` 방문·배열 길이를 모두 가상 ID 공간으로 맞추고, **반환 결과(`Cone`)만 원래 `NetId`로 역매핑**한다.
  2. **`F1-02` `signal_edges` 중복 제거 & SCC-안전 하이퍼에지 스타 허브 (`FF06`, `RF02`)** ([mod.rs](file:///C:/Users/user/source/sililand/src/schematic/mod.rs#L393-L412)):
     - `pins.sort_unstable(); pins.dedup();` (셀·역할 `(bit_key, load, node)` 기준 중복 제거).
     - `D >= 2 && L >= 2 && D.checked_mul(L).is_none_or(|p| p > 64)`인 경우 가상 스타 허브를 생성하되, **자기 간선(`d == l`)과 SCC-내부 DFF 피드백을 오염시키지 않는다**:
       - `signal_edges`에서 허브 수 `H`를 확정(`N + H`).
       - 자기 간선 방지: `D ∩ L`에 속한 셀이 있어도 허브 경유 `d → h → d`는 허용하지 않거나(방향별 분리/직접 필터), `order_columns` 최장 경로에서 `real → hub` 가중치 `0`, `hub → load` 가중치 `1`(합계 `1`).
       - SCC 절단 보존: `components` 후 SCC 안 DFF에서 허브로 가는 간선을 무조건 자르면 같은 넷의 **SCC 밖 부하**까지 끊긴다. 따라서 `hub`가 SCC를 가로지를 때는 DFF 출력 간선을 in-SCC/out-of-SCC 목적지별로 분리(DFF에서 out-of-SCC 부하로의 경로 보존, in-SCC 피드백만 `cut`).
     - 일반 넷은 간선 수 사전 합산 → `Vec::with_capacity` → `sort_unstable(); dedup(); shrink_to_fit();`.
  3. **`F1-03` `order_columns` `cut[e]` 재사용 · `u32` 범위 · 조기 `drop` (`FF06`, `FF07`)** (`src/schematic/mod.rs:151-167,415-620`):
     - `N + H` 기준으로 정렬된 `out_start`, `components`, DFS 상태, 별도 `col: Vec<usize>`를 할당하고 `is_dff(u)`는 `u < N` 실노드에만 호출.
     - `let mut cut: Vec<bool>`에서 기존 DFF 컷을 먼저 건너뛰고, 역순 DFS에서 `(u32, usize)`(노드, 배타 끝에서 감소하는 간선 인덱스 `e`) 스택(`16 B/프레임`)으로 순회하며 `state[v] == 1`일 때 `cut[e] = true` 기록(`ordered` 불변 캡처 제거) → **`back: BTreeSet` 완전 삭제**.
     - 최장 경로(`:488`) 뒤 `drop(cut);`. `:489-565`의 `inner`/`columns`는 실노드(`u < N`)만 담고, `adj` 순회는 허브별 이웃 위치 집계로 `nodes[h]`·`pos[h]` 범위 초과 방지.
     - `N + H + 1`, `2 * E`, 양방향 offset·누계는 `usize` + `checked_*` 사용. `u32`는 미방문 센티널(`u32::MAX`) 미만 범위에서만 사용(노드 번호와 센티널 비겹침).
     - `layout_module_with_pg`: `order_columns` 직후 `drop(edges);`, **`columns`는 `route`(`:163`)가 빌리므로 `route` 직후 `drop(columns);`**.
  4. **`F1-04` `side_unknown_pins` (`FF06`)** (`src/schematic/mod.rs:330-379`):
     - `if !loads.iter().any(Option::is_none) { return; }` 조기 반환.
     - `newly`는 첫 `drive` 전 비어 있으므로, 확정 로드가 있는 인스턴스를 큐에 넣어 순서대로 전파. **v1.0의 `fanout > 64` 강제 로드 규칙은 삭제**(비용은 `F1-02` 스타 허브로 제어).
  5. **`F1-05` `build_nodes` · `route` · `order_pins` (`FF07`)**:
     - `child_ports`(`:176`)에 `(dir, is_pg)` 캐싱(위치 인자·캐시 미스 시 Liberty PG 유지). `nodes` `with_capacity`, `Node::left`/`right`는 방향 확정 후 정확한 개수대로 예약.
     - `mod.rs:160-162`: `boxes`에 이미 핀 라벨 수가 포함됨을 반영해 전체 예약식을 `checked_mul`/`checked_add`로 계산하고 표현 가능할 때만 `reserve`.
     - `route.rs:78`: `ends.sort_unstable_by_key`에 **원래 순번을 튜플 키로 포함**(`tests/schematic_layout.rs:673-680,710-737` 결정적 순서 유지).
     - `NetPlan::spans` 평면 `Vec<Span>` + `(u32, u32)` 범위(변경·읽기 양쪽 갱신, 합계 `u32::MAX` 전 검사). `emit_net` 스크래치 호이스팅(매 넷 `corners.clear()`, `line.extend(&tail)` 또는 `drain`으로 용량 보존). `users`(`:109-116`) `p.spans.len() > 1` 선검사·`mean` 1회 계산.
     - `order_pins`(`:652-698`): 중심·더하기·빼기·재가산·fold를 모두 `i128`로 계산하고 나눌 때만 `f64` 변환.
  6. **`F1-06` `summary_scene` (`FF02`, `FF23`)**:
     - `src/schematic/mod.rs`에 `pub(crate) const MAX_SCHEMATIC_NODES: usize = 50_000;`과 `pub(crate) fn summary_scene(design: &Design, module_id: ModuleId) -> Scene` 추가.
     - 전개 비용에 `instances + assigns + ports`(및 총 핀 수)를 `u64`로 누계. 단일 패스 `Vec<u64>` 집계로 요약 카드(`~30` 아이템) 방출, **카드에서 실제 동작하는 명령(`Tab`/`/`/`Enter`)만 안내**. `layout_module[_with_pg]`는 무제한 유지.
  7. **`F1-07` `compare.rs` & 소유형 `cone::Graph` (`FF08`, `RF02`)**:
     - `compare.rs`: `append_compare_highlights`(`:260`) `targets.len() > 16`이면 `HashSet`(`foldhash`); `by_suffix`(`:102,:125`) `enum Slot { One(InstanceId), Many }` (직접 매칭 완료 후 유일 suffix만 연결); `unmatched_gate`는 실제 새로 연결한 인스턴스만 차감; `summarize`(`:218`) `cell_meta` 캐시; **공개 `gate_to_rtl: HashMap` 타입 유지(`FF03`)**.
     - `cone.rs`: `Graph<'a>`에서 `&'a Module` 제거 → **인덱스와 `u32` 에포크 스크래치만 소유하는 `pub(crate) struct Graph`**로 변경하고 탐색 시 `&Module` 전달(양방향 탐색마다 세대 갱신, 래핑 시 초기화). 기존 `pub compute_cone` 유지. `child.find_port`·`meta` 캐시, `apply_cone_overlay`(`:405`) `scene.layer_lookup()` 사용.
  8. **`F1-08` `sililand-netlist` 0-break (`FF04`, `FF09`, `RF03`)**:
     - `fast.rs:1047-1052` `port_conn`: **상수 제거 후 실제 결과가 단일 `NetId`이고 `unescape == nets[id].name`일 때만** `nets[id].name.clone()` 공유. `module_name` 인터닝(`foldhash`), `Module` 완성 시 `shrink_to_fit()`, `Expr` 스크래치 재사용(`drain`/반환으로 `names` 용량 회수).
     - `verilog.rs:704,1043,1060,1103` & `fast.rs:743,1025-1033`: `net_ids`를 `hashbrown::HashTable<NetId>` + `foldhash`로 전부 교체(`module.nets`에 먼저 삽입 후 `insert_unique`, `&str` 프로브).
     - `fast.rs` 렉서: `fill_buf` 대여 종료 후에만 `consume`, 최장 연산자 미리 읽기·긴 이스케이프 이름 보존. **`KEYWORD_LIST`는 기존 정렬 테스트 호환을 위해 유지**하고 새 길이/첫바이트 분류기와 전수 비교 테스트 추가. `fast.rs:612` 클론 제거, `select_tops` `foldhash`.
     - **폴백 계약 유지 (`FF04`)**: `fast.rs:1092-1099`에 고정된 기존 `FastOutcome::Fallback` 사례(늦은 선언, `#(.W(8))`, `u[1:0]`, 지연, `endmodule : name`, 공백 `timescale`, 빈 입력)는 **Wave 1에서 그대로 폴백 유지**. `fast.rs` 지시문 추가 시(고정 테스트에 없는 `` `default_nettype ``·`` `celldefine ``·`` `endcelldefine ``·`` `resetall ``만) 인자까지만 소비(같은 행에 모듈 허용, `:1242`).
     - `verilog.rs:114-153,236-265`: 파일별 `fast` 시도 여부만 분리하고, 매크로 사용/변경 파일은 **누적 `defines`(`undef` 포함)**를 그대로 받아 갱신(`tests/gzip_io.rs:350-372` 유지). `--no-default-features` 오류·`-D` 거절 유지.
     - `sv-parser` 폴백 크기 가드: **압축 `25 MiB` 판정 삭제.** 평문 `> 100 MiB`(메타데이터) 거절; `.gz`는 폴백 진입 시 실제 해제 바이트를 **1회만** `Read::take((100 << 20) + 1)`로 읽어 초과 시 거절하고, 이하이면 같은 버퍼를 인덱싱·파싱에 재사용.
     - `O(N²)` 가드 & ID 경계 (`FF09`): `nets_named`/`Nets::ids`(`len > 32` 시 `HashSet`, 최초 순서 유지), `add_net`/`sort_ports`(`ports.len() > 32`), `link_instances`에는 Builder가 없으므로 **`.*`가 있는 부모에서만** 넷 색인·명시 핀 집합 재구축. `yosys.rs:343-362` 미스 시 소유 키 삽입. 무오류 함수(`verilog.rs`/`fast.rs`/`yosys.rs`)는 일괄 `?` 대신 생성 전 모듈 ID 한계 검사 또는 내부 `Result` 전파(한계 초과를 `FastOutcome::Fallback`으로 넘기지 않음), `yosys.rs` `lo + len - 1` 및 정렬 후 ID까지 checked 산술.

---

### 2.3 `F2` — SPEF · Timing · VCD Link · Overlays (Commit 3, `F1‖F3‖F4` 병렬)
- **소유 파일**: `crates/sililand-spef/src/lib.rs`, `crates/sililand-timing/src/{cts.rs,timing.rs,sdc.rs,power/mod.rs,power/saif.rs,power/activity.rs}`, `crates/sililand-vcd/src/{lib.rs,link.rs}`, `src/phys/spef.rs`, `src/sta/{overlay.rs,cts_overlay.rs}`, `src/power/overlay.rs`, `src/vcd/overlay.rs`, 신규 테스트 `tests/perf_f2_spef_overlays.rs`
- **작업 명세**:
  1. **`F2-01` `sililand-spef` (`FF10`)** ([lib.rs](file:///C:/Users/user/source/sililand/crates/sililand-spef/src/lib.rs#L1-L105), `:120-406`):
     - `BufRead::fill_buf`/`consume` 스캐너 + 경계 스필 `Vec<u8>`. **기존 UTF-8 검증 계약 유지**(청크 단위 `str::from_utf8` 검사, `read_line` 복사만 제거).
     - 키워드는 인용·이스케이프 밖 **토큰 시작**에서만 인식. `*`, `/`, `"`, `\`, `\n` **5개 제어 문자 전체**를 탐색(`memchr3` 단독 1회 불가 — `memchr3` + 잔여 2바이트 또는 루프). 1-based 줄번호·`in_comment`·인용·역슬래시 청크 경계 보존.
     - fast `*RES`는 **레코드 경계에서 완전한 4토큰 라인**일 때만 실행; 잔여 토큰·다중 레코드·`*SC`·주석 접합은 소비 전 원래 상태로 정식 렉서에 전달. `min:typ:max` / `1:2` 거절, 구분자·단위 검증 유지.
     - ASCII decimal 빠른 경로: `POW10` 22까지 정확한 `f64` 상수, 긴 토큰은 누적 전 `str::parse::<f64>()` 폴백.
     - `*NAME_MAP`: 64 MiB 청크 아레나 + `spans: Vec<u64>` `(chunk << 44) | (off << 18) | len` (피연산자 `u64` 캐스트 선행, `chunk < 2^20`, `off < 2^26`, `len < 2^18`, `off + len <= 2^26`, 센티널 `u64::MAX`). 재정의가 희소/길이 경계를 넘으면 **이전 저장소 무효화**(마지막 정의 승, `*01`/`*1`/`*1:2` 구분, `2 * count`·`ID + 1` 넓게 계산). `from_nets` 직전 `drop(names);`(이름이 아레나를 빌리지 않음 확인).
     - `SpefSummary`: `from_nets`는 무오류 공개 함수이므로 인덱스·접두 길이는 `usize` 유지(또는 `u32` 초과 시 폴백, `?` 금지). `hashbrown::HashTable` + `foldhash::fast::RandomState`를 함께 보관·복제. `by_bus`는 `OnceLock`으로 지연 구축(모든 중첩 접두사별 첫 최악 비트 보존; exact → bus → 부모 exact → DEF 이스케이프 해제; `PartialEq`·`Debug`에서 `OnceLock` 초기화 여부 제외; 공개 `nets` 변경 대비 인덱스 경계 검사). `sort_unstable_by`에 원래 순번 포함(동률·동명 안정성), `nets.shrink_to_fit()`, `n <= 1 → 100.0`, `rank_pct` `f64` 경유.
  2. **`F2-02` `sililand-timing` (`FF03`, `FF11`, `RF04`)**:
     - `power/saif.rs:92-95,146,149`: tokenizer 반환 튜플, 개행 개수 캐스트, `Parser.toks`, 열린 그룹 스택 **5곳 모두 `u64`**.
     - `cts.rs:75-81,145-184`: 임시 `HashMap`/`HashSet`·극값을 **`(clock, path_type, edge)` 도메인별**로 유지(최초 순서, 첫 source, 중복 sink 양 끝 갱신, `>= 2` sink skew, 이상적 클럭 보존; 공개 `CtsReport`에 필드 미추가).
     - `timing.rs:384`: `self.rows.split_off(at)` 직후 `self.rows.shrink_to_fit()`.
     - `sdc.rs:359-364`: `-filter`는 그룹화된 다음 인자 하나만 소비하고 이후 타깃 보존. **공개 `SdcConstraints`에 비공개 필드 미추가(`FF03`)** — 별도 `SdcIndex` 헬퍼(고정 데이터 수명 소비자, `F5A` `StaState` 소유)로 포트 방향·전체 입출력·버스·인스턴스 별칭·원순서 중복 제거 유지.
     - `power/activity.rs` (`#[cfg(feature = "vcd")]`): `SignalSeriesId` import, `pub fn from_vcd_filtered(...)` 추가(별칭 중복 계산 방지, 원본 series 번호·창 시작 직전 값·전체 최댓값/척도 보존).
  3. **`F2-03` `sililand-vcd` (`FF03`, `RF04`)**:
     - **공개 `VcdData`에 비공개 필드 미추가(`FF03`)** — 스코프 인덱스·`root_scope`는 소비자(`F5A` `VcdState`)가 소유. `VcdDesignLink::by_ref` 공개 `HashMap` 타입 유지.
     - `link.rs:32-54,94-108`: 설계·top별 `root_scope` 재사용 진입점 추가, 모듈 상대 이름에 `'/'`가 없으면 `relative` 맵 스킵(직접 이름 우선 유지). `lib.rs:522-530` `by_ref.reserve`는 중복 키·`net_ref.is_some()` 정밀 계산.
  4. **`F2-04` `src/phys/spef.rs` (`FF12`, `RF04`)**:
     - `apply_schematic_rc_overlay`(`:21-55`): `layer_visible` 호이스팅, `NetId -> Option<Rgba>` 호출별 캐시(계층 우선·로컬 차선·미스 포함), 접두사 `String` 재사용.
     - **공개 `strip_rc_overlay`는 고아 아이템(`scene.rs:795-825`) 방지를 위해 `retain` 유지(`FF12`)**. TUI 일괄 정리 직후용 `pub(crate) fn apply_schematic_rc_overlay_clean(...)`에서만 중복 `retain` 생략.
  5. **`F2-05` `src/sta/overlay.rs` · `cts_overlay.rs` · `src/vcd/overlay.rs` (`FF12`, `RF04`)**:
     - `Sch`/`Phys` 인덱스에 `Cow<'a, str>` 키 사용(`plain()` 소유 문자열 수명 보장), 최초 일치·포트 우선·버스 접미사 규칙 보존. Liberty 클럭 핀·포트별 연결 역색인 추가.
     - `sch_mark` 대체 `HashMap<DesignRef, Mark>`(`foldhash`): **요청한 대상만** 색인하고 전체 선/영역 합·우선순위·순서 보존(`FF13`).
     - `Badges`(`:565-582`): `Vec<Badge> + HashMap<DesignRef, usize>`, 최초 색·텍스트 중복 제거·`Mark` 병합 보존, `mark` move.
     - `clock_ink`(`:204-215,527-529`): `d.clock`별로 안쪽 반복 전까지만 호이스팅.
     - `Phys::wires`(`:887-895`): **`if out.is_empty() { return out; }`** (관련 빈 맵·인자 타입 해셔 통일).
     - **공개 `apply_cts_to_{schematic,layout}`은 `visible = false`에서도 기존 아이템·`z=5025`·보고서 부재 시 레이어 삭제 유지(`tests/cts_skew.rs:558-572`)**. 숨김 시 지연 계산은 TUI 호출부(`F5A`)에서만 수행. `groups`/`placed`/`drawn` 해시화.
     - 공개 `strip_*`는 `retain` 유지; 일괄 정리 후 중복 `retain` 생략용 `pub(crate)` 내부 경로를 `sta/overlay.rs`·`cts_overlay.rs`·`vcd/overlay.rs:33-35,71`에 추가.
  6. **`F2-06` `src/power/overlay.rs` (`FF13`)**:
     - `:258-268`: **`if entries.len() > BADGES { entries.select_nth_unstable_by(BADGES, ...); entries.truncate(BADGES); }`** 후 상위 최대 5개를 기존 `(val, y, x)` 순으로 정렬(1–5개 패닉 방지).
     - `:183-201`: **v1.0의 `> 10_000` 집계 중단 삭제.** 부모 전력이 없을 때 키를 1회 정렬해 계층 경계별 가장 바깥쪽 보고 자손 합산을 캐시·재사용(동일 결과).
     - `:96-126`: 보이는 `scene.items` 참조에서 RTL 역매핑까지 펼쳐 복수 물리 값 최댓값 보존; `wrapper` 결정은 전체 이름 집합 기준 유지. 일괄 정리 직후용 내부 `*_clean` 경로 추가.

---

### 2.4 `F3` — Physical Layout (`sililand-phys`) & `DieMap` (Commit 4, `F1‖F2‖F4` 병렬)
- **소유 파일**: `crates/sililand-phys/src/{lib.rs,def_lef.rs,gds.rs,oasis.rs,die_map.rs,congestion.rs,cross_probe.rs,drc.rs}`, 신규 테스트 `tests/perf_f3_phys.rs` (`hier.rs`는 `FF14`에 따라 Wave 1 미수정).
- **작업 명세**:
  1. **`F3-01` `def_lef.rs` (`FF16`, `RF05`)**:
     - `section()`(`:407-421`)을 헤더(선언 개수 파싱)와 본문 루프로 분리해 **본문 전에 `try_reserve`** (`SPECIALNETS`·`VIAS` 포함, `ROW` 별도). 압축 파일 바이트 수로 선언 개수 거절 금지.
     - `net_id()`(`:642`)에서 `self.nets[id as usize].net_name.clone()` 공유; `component()`(`:773-774`)의 `m`은 `Some` 분기에서만 `m.name.clone()`(LEF 미스는 원래 이름). `net_ids`/`macro_cells` `foldhash`.
     - `DefStream::rest`(`:476-522`): 빌린 문장 소비 후 **미처리 접미부를 남기고 앞부분을 비운 뒤** `self.text.capacity() > 4 << 20`이면 `shrink_to(64 << 10)`(구간 종료 시 축소와 비교).
     - `wire()`(`:588-605,867,884`): `layer`/`resolve_def` 경로의 사용 레이어·넷 bbox 갱신을 보존하면서 레이어별 `LayerId` 캐시.
     - `via()`(`:988-1006`): `vias`를 `HashMap<SmolStr, usize>` + `Vec<ViaDef>`로 분리하고 출력 필드만 따로 빌려 `self.push(&mut self)` 충돌·`remove_entry`+`insert` 제거.
     - `DO/BY`(`:1376-1381`, `:1045-1046`은 VIA 행렬): 개수 토큰을 정수로 직접 검증(`u32`). 공통 `num()`(`:1214-1217`)에는 **DBU 나눗셈을 넣지 않고** 부호 있는 ASCII `i64` 파싱만 가속(소수/지수는 `parse::<f64>` 폴백).
  2. **`F3-02` DEF 라벨 유지 (`FF14`)**: `tests/phys_def_xprobe.rs`·`tests/def_icc2.rs`·`tests/pnr_def_bridge.rs` 계약을 지키기 위해 **Wave 1에서는 컴포넌트 `PhysGeom::Label`을 유지**하고 제거는 Wave 3 `H2`로 이관. (`phys/lib.rs:538` 함수명은 `component(id)`.)
  3. **`F3-03` `gds.rs` & `oasis.rs` (`FF14`, `FF16`, `RF05`)**:
     - `gds.rs`: `Elem` 재사용(`:285-314`) 시 `kind`·`width`·확장·변환·이름 모두 초기화하고 `xy` 용량만 회수. `SNAME` 인터닝. `children`은 `post_order` 직후 해제. `ribbon_polygon`(`:588-630`)에서 2점 축정렬 `PATH`는 `Rect`가 아니라 **네 꼭짓점 `PhysGeom::Polygon`을 임시 벡터 없이 직접 생성**(`tests/phys_oasis.rs`·`tests/phys_gds.rs` 보존).
     - `oasis.rs`: `Src`와 `Reader`(`:6,53-78,172-188,526`) 양쪽을 `R: BufRead`로 변경해 `Src::byte()` 버퍼 슬라이스 읽기. `C-BLOCK`(`:456-484`) 버퍼 재사용 + `uncomp` 검증 후 **해제 출력도 `take(uncomp + 1)`로 제한**(**임의 2 GiB 일괄 거절 삭제**, 기존 길이·소비 검사 유지). 비반복 `RECTANGLE` 직접 푸시(모달 상태 유지). `outline()`(`:1051-1072`) 닫힌 5점은 마지막 점이 첫 점과 같을 때만 제거. `Rep::Grid` 전개 전 `u64::from(cols) * u64::from(rows)` 및 누적 전개량 검사(100만 회 초과 거절 — `G3`에서 lazy 전환 시 제거).
  4. **`F3-04` `die_map.rs` & `congestion.rs` (`FF03`, `FF15`)**:
     - `die_map.rs:51-59`: `top`을 `Visiting`으로 두고 **직접 자식마다 `summarize(r.cell_idx)?` 호출 후** `b.place(layout.top_cell, Affine2d::IDENTITY)` 실행(자식 요약 후 top 배치). **v1.0의 전 타일 0 `None` 검사 삭제**(양의 면적 guide 전용은 기존대로 `Some`, top 부재·퇴화 bounds·순환만 `None`).
     - `CellOpticalSummary` 4개 필드를 `f64`로 변경(`die_map.rs:78-252` 계수·방향·필드·양자화 일괄 맞춤).
     - `congestion.rs`: **공개 `GCell.shape_count: u16` 유지(`FF03`, 이미 내부 `u32`에서 포화)**. `die_map.rs:343` `splat_lattice`에서 **좌표·교차 계산 헬퍼만** `pub(crate)`로 추출해 `AREF`에 재사용. `PG_NETS`는 `PhysNetMeta`에 특수넷 플래그가 없으므로 일반 `NETS` 포함 ASCII fast-path로 검사. 폴리곤 스크래치 `Vec` 재사용.
  5. **`F3-05` `FlatBvh` (`FF16`, `RF05`)** (`phys/lib.rs:244-423`):
     - `ShapeKind`에 `Hash` 파생(또는 정수 키) → `rposition` 대신 `HashMap`(`foldhash`) + 2-패스 카운팅 정렬.
     - 저장 박스는 `Aabb32`로 줄이되 분할·LOD의 원본 `f64` 중심·최대 길이·동률 ID 순서 유지(`ref_tree`·테스트 포함). `tree.nodes` 사전 예약.
     - `build_index()`는 무오류 공개 메서드이므로 입력 단계에서 누계·노드 수를 검사하고 `u32` 표현 불가 시 기존 비색인 경로 유지.
  6. **`F3-06` `cross_probe.rs` & `drc.rs` (`FF03`, `FF16`, `RF05`)**:
     - `cross_probe.rs`: **공개 `rtl_to_phys: HashMap` 타입 유지(`FF03`)**. 역방향 맵은 **첫 매칭부터 키우기**(매칭 0건 시 0 할당). 내부 맵 `foldhash`, `unescape_def` `Cow` 유지.
     - `drc.rs:297-322`: 파일 제공 `count`를 무조건 `reserve`하지 말고 `try_reserve(count.min(65_536))` 상한. `rule_index` `HashMap`(`foldhash`), `rve()` 스크래치 `Vec` 재사용.

---

### 2.5 `F4` — `sililand-scene` · Render · Export · Minimap · `tmux` Probe (Commit 5, `F1‖F2‖F3` 병렬)
- **소유 파일**: `crates/sililand-scene/src/{lib.rs,scene.rs,die_map.rs}`, `src/render/{mod.rs,pixel.rs,box_tui.rs,braille.rs,halfblock.rs,gfx.rs,sixel.rs,labels.rs,minimap.rs,raster.rs,geom.rs}`, `src/export/svg.rs`, 신규 테스트 `tests/perf_f4_render_svg.rs`
- **작업 명세**:
  1. **`F4-01` `scene.rs` & `pixel.rs` (`FF02`, `FF17`)**:
     - `pub struct SceneSortScratch` + `Scene::visible_items_into_with_scratch`(기존 `visible_items_into` 유지). 비정렬용 임시 벡터만 보관하고 **출력 버퍼를 `swap`으로 교체 금지**(`tests/scene_v1_order.rs:279`). `pixel.rs:461-496` `PixelScratch`/`draw_scene`에 연결.
     - `hit_test`: `layers.visible(item.layer)`를 `item.bounds()` 전 검사.
  2. **`F4-02` `labels.rs` (`FF17`)**:
     - `OwnerIndex`(`OwnerBox`)를 `owner_gen: u64`로 캐시(`scene_gen == 0`·장면 변경·부분 구축 시 무효화). 버스 끝점·위치 조회·물리 소유자도 색인을 쓰므로 **`prev_box` 실패 전용으로 미루지 않고** 첫 `OwnerIndex` 요청 시 구축.
     - 행 컬링: 투영 후 `sy.floor()`로 폭 계산 직전에 수행(선행 박스–라벨 대응 유지). `owner_labels: Vec<usize>`(절삭 금지).
     - 긴 구간 분리: 높이 기준 축 전환 시 해당 축의 **월드 좌표** 기준 긴 구간을 `large: Vec<OwnerBox>`로 분리하고, 양쪽 후보에서 동일한 우선순위·원래 아이템 순번으로 승자 결정.
  3. **`F4-03` 텍스트 서피스 프레임 캐시 (`FF18`)** (`box_tui.rs`, `braille.rs`, `halfblock.rs`):
     - 서피스별 캐시 키(`offset_x/y`·`zoom` 비트, 원점 포함 `Rect`, 강조, `scene_gen`, `die_view`, `label_mode`; `GfxFrameKey` 공유 시 `font_size` 포함; `scene_gen == 0`은 재사용·저장 모두 스킵).
     - 서피스가 **실제 쓴 셀·스타일만** 재현(또는 동일 초기 바탕이 보장된 영역에서만 사용)하고 행별 stride 복사(`tests/render_surfaces.rs:1023,1229`).
  4. **`F4-04` `gfx.rs` & `sixel.rs` (`FF19`)**:
     - **Kitty `obscured` 프리즈 삭제** (`tests/render_surfaces.rs:1300-1326,1384-1404` 준수 — 완전 일치 캐시 히트만 유지).
     - Sixel `emit_buf`(`sixel.rs:214,270-295`): 키의 마지막 `u64`는 **`self.encoded`(실제 인코딩 세대, `scene_gen` 아님)** + `(area, clear, in_tmux)`. 재인코딩·해제 시 무효화, `itoa` 전환 뒤에도 `ECH`/`CUP`/래핑 바이트 보존.
  5. **`F4-05` `raster.rs` & `die_map.rs` (`FF20`)**:
     - `raster.rs:116-139`: `u64::from(w) * u64::from(h) <= budget / 4`로 **먼저 4로 나눈 뒤** 비교(`* 4` `u64` 오버플로 방지). 한 축만 축소 금지(표현 불가 시 오류/비례 조정). `die()` 인덱스 `usize` 사용.
     - `pixmap.fill` 생략은 `k >= 255`이고 `pixel.rs:50-87`과 동일한 중심·경계·클립 조건에서 **알파 `255`까지 모든 픽셀을 `[r, g, b, 255]`로 쓰는 경우**로 한정.
     - `die_map.rs:202-246` `tint()` 상수 폴딩은 기존 `shade_uv` 기준식과 주기 경계 양쪽을 비교(`worst <= 1 LSB`).
     - **v1.0의 1.5 px 서브픽셀 치환은 F에서 삭제.**
  6. **`F4-06` `minimap.rs` (`FF21`)**:
     - 영구 `self.visible` 제거. **서로 다른 `z`마다** 원본 아이템 순번대로 스캔(동률 `z` 레이어 간 `A1,B1,A2` 순서 보존). 첫 중복 ID 우선, 미등록 레이어 가시 `z=0`, bounds 교차, `Marker`/`Label` 제외 유지(`tests/scene_v1_order.rs:186-219`).
  7. **`F4-07` `src/export/svg.rs` (`FF21`)**:
     - `Groups::new` 제거 → 가시 레이어 단위 안정 정렬 + 그룹 내 원본 순서로 `defs`/본문 다중 패스 스트리밍(빈 그룹·ID 유지).
     - **v1.0의 `> 20_000` Plotter `near()` 스킵 삭제** → 근접 후보만 공간 인덱스로 줄이고 중복 제거 후 원래 순서로 마스크 작성(`tests/svg_plotter.rs:189,234,323`).
     - `8_388_607.0` px 초과 시 외부 `width`/`height` 표시 치수만 등비 축소(`viewBox`·배경·클립은 원좌표 유지).
  8. **`F4-08` `TerminalCaps::for_surface` (`RF06`)** ([src/render/mod.rs](file:///C:/Users/user/source/sililand/src/render/mod.rs#L178-L183)):
     - 텍스트는 항상 무탐지, `Auto` + (`in_tmux` 또는 비-TTY)는 `Self::from_env()`, 명시적 그래픽 + 양쪽 TTY는 기존 `probe()`, 명시적 그래픽 + 비-TTY는 지원 불가 오류. 테스트는 조건 주입 또는 자식 프로세스 환경 설정(Rust 2024 `unsafe` 금지 준수).

---

### 2.6 `F5A` — TUI App · Overlays · View · Search · Inspector · Navigation (Commit 6, `F1–F4` 전부 병합 후)
- **소유 파일**: `src/tui/app/{mod,navigation,overlays}.rs`, `src/tui/{sta_state,analysis,waveform,view,input,modals,search,inspector}.rs`, `src/tui/mod.rs` *(기동 호출 2곳만: `:227-241,290-292`)*, 신규 테스트 `tests/perf_f5a_tui.rs`
- **작업 명세**:
  1. **`F5A-01` 기동 일괄 적용 & `reload` 드롭 순서 (`FF02`, `FF03`, `FF24`, `FF25`)**:
     - `App::with_surface_unbuilt`·`App::apply_startup`을 **`pub(in crate::tui)`**로 분리하고 `src/tui/mod.rs:227-241,290-292`와 `layout_with_surface`에서 사용(`set_sta`가 CTS를 비우므로 옵션→compare→STA→CTS→VCD 순 설치 후 보이는 pane 1회만 빌드). 공개 생성자·setter의 즉시 갱신 유지.
     - `reload_with_sim_meta`(`:736-751`): 새 설계 검증·`names` 보존·`exit_sandbox()` 후 구 `self.design`·파생 캐시 드롭을 `CompareMap::build` **전**으로 이동(워커 완료 시점에는 두 `Design`이 일시 공존함 명시).
     - `Scroll::{at, max, page}`(`app/mod.rs:157-188`)를 **함께 `usize`로 확대**(`modals.rs:195-213`, `inspector.rs:55-59` 포함, `Paragraph`에는 가시 슬라이스만 전달).
     - `StaState`에 `SdcIndex` 슬롯, `VcdState`에 `scope_index`+`root_scope` 캐시 슬롯(`FF03`), `App`에 RTL·gate 분리 `cone::Graph` 2슬롯(`FF08`, `reload_with_sim_meta`·`set_compare`·`set_show_pg` 시 무효화) 추가.
  2. **`F5A-02` 오버레이 부분 갱신 & 숨김 CTS 지연 (`FF12`, `FF24`, `FF25`)**:
     - `t`/`x`: Split·Compare 양쪽 적용. 이미 내용이 유효할 때만 `layer.visible` 반전 + `touch(right)`(지연된 슬롯은 최초 표시 때 산출). 스키매틱 숫자키(배열 순번)·물리·P&R `3`/`t` 일치 유지.
     - `{`/`}`: 상태·미션 유지. 숨김→표시는 1경로라도 갱신. **경로 변경 시 보이는 `CLOCK_SKEW`(CTS)도 함께 갱신하고 숨은 결과 무효화.**
     - `w`/`C`/`A`/`Y`: 단일 슬롯 교체(`w` 해제 시 `PARASITIC_RC` 제거 → `tests/tui_spef_rc.rs:267-281` 보존; 전선·버스 변경 시 재생성; STA 없는 독립 분석 유지).
     - 공통: 왼쪽 `sta.schematic_summary`·물리 요약 갱신, Inspector만 변경 시 `bump_inspector_overlay`로 유지 질의 키 동기화, `analysis.rs:453-462`와 통합해 base 순서·실제 z·동률 아이템 순서·cone 다중 강조·마지막 DRC 보존.
     - `reapply_schematic_overlays`: 선두 1회 `retain(|it| !it.layer.is_overlay())` + `layers.retain(|l| !l.id.is_overlay())` 후 `F2`의 내부 `*_clean` 경로 호출(빈 레이어를 계산 완료 표식으로 쓰지 않음).
     - `waveform.rs`: `relink_vcd` 키에 데이터 교체·Sandbox 진입/복귀 포함. `input.rs:709-716` 기반 레이어·표시 변경 시 값 동일해도 재복사 + `touch`(`tests/tui_waveform.rs:632`). `analysis.rs:216-245` `from_vcd_filtered` 키에 `(모듈, 양쪽 링크, 대상 series)` 포함, 원본 series 번호·창 직전 값·척도 보존(`tests/tui_bc_analysis.rs:322-351`).
  3. **`F5A-03` `navigation.rs` (`FF22`, `FF23`, `FF24`)**:
     - `rebuild_schematic`: 양쪽 설계 모두 전개 비용 `> MAX_SCHEMATIC_NODES`이면 `summary_scene` 호출(요약 상태에서는 전체 cone·오버레이 색인 생략; 트리/검색으로 작은 자식 모듈 진입 시 정상 장면 복귀).
     - `requery()`: 캔버스 **한 축이라도 0**(`w == 0 || h == 0`)이면 지연, 첫 유효 크기에 재조회.
     - `center_pane_on`(`:470`): `targets.len() > 16`이면 `HashSet`(`foldhash`).
     - `App::export`(`:534-565`): 내부 `Result` 헬퍼로 `File::create` → `BufWriter` → `crate::export::svg::write_svg` → **명시적 `flush()`**, 실패 시 상태바 표시. **v1.0의 `> 500_000` 뷰포트 대체·`Some(view)` 삭제**(`export_scene` 인자는 `Option<&[String]>`): 실제 전개 방출량(반복 배수 포함)이 수용 불가하거나 요약 상태이면 **파일을 열기 전에 오류**로 종료(`tests/tui_bc_analysis.rs:278-294` 보존).
     - `tree_row_count() = 1 + (self.path의 모든 접두 모듈별 직계 자식 수의 합)` + DFS 건너뛰기 `tree_rows_slice(offset, len)` + 신설 `TreeRow`/`tree_scroll`/`is_dragging()`. **기존 `pub tree_rows() -> Vec<Vec<InstanceId>>` 유지**(`tests/phase2_integration.rs:170`).
  4. **`F5A-04` `view.rs` · `input.rs` · `modals.rs` (`FF23`, `FF26`)**:
     - `render_tree`·`tree_key`·`relayout` 가상화(`tree_scroll`은 입력·리사이즈에서 갱신). `view.rs:588` `u16::try_from(layer_list.len()).unwrap_or(u16::MAX).saturating_add(2)`.
     - `view.rs:93`: `ctx.interactive = pane_animating || self.is_dragging();`.
     - `input.rs` `cycle_selection`: 탐색당 1회 `scene.layer_lookup()`.
     - `modals.rs:102-125`: `Search`의 `pub(in crate::tui)` 가시 슬라이스 빌림 메서드 호출(`hits`는 비공개).
  5. **`F5A-05` `search.rs` 제로-인덱스 스트리밍 (`FF26`)**:
     - **기존 `pub matches() -> Vec<&SearchHit>` 유지**(`src/tui/mod.rs:52`). `refresh_search`는 기존 모달 드롭 전 쿼리·커서 보존.
     - 현재 경로 순환만 차단(`u0/m`과 `u1/m` 모두 유지; **전역 방문 상한·모듈 1회 모드 삭제**). RTL 우선 + 미매칭 물리 셀·넷 + Unicode 소문자(ASCII는 빠른 경로).
     - **201번째 일치 여부를 확인한 뒤** `truncated` 설정, 이후 결과 이어 찾기(페이지 확장) 지원.
  6. **`F5A-06` `inspector.rs` & `analysis.rs` (`FF13`, `FF25`)**:
     - 캐시 키에서 `vcd.cursor_time()` 분리(정적 vs 라이브 조각 + 흐름·단면 변화·폭·조각 높이 포함), 래핑 완료 `Vec<Line<'static>>` 저장 후 가시 슬라이스만 참조.
     - `wrap()`(`:1137`): 스택 UTF-8 버퍼 + `UnicodeWidthStr`(ASCII 제어문자를 폭 1로 오판하지 않음).
     - 목록(`:214-230,275-282,624-660`): **문자열 생성·정렬 전부터** 가시 구간/상한 200건 제한 + 전체 수·나머지 접근 유지.
     - `net_pins`: `sdf.is_some()`일 때만, 연결 확인 뒤 `hier_name` 호출. `pin_value`: 정확한 스코프·이름 우선 조회 + 기존 폴백(`tests/tui_waveform.rs:748`).
     - `analysis.rs:464-473`: 이름별 **사전순 첫 suffix** 의미 보존(단일 `wrapper`와 별도, 정렬 인덱스/캐시 활용).

---

### 2.7 `F5B` — `main.rs` · Loading · Event Loop · Flow · PnR · Sandbox (Commit 7, Wave 1 완결)
- **소유 파일**: `src/main.rs`, `src/phys/flow.rs`, `src/tui/{mod,loading,flow_session,pnr_session,sandbox}.rs`, 신규 테스트 `tests/perf_f5b_runtime.rs`
- **작업 명세**:
  1. **`F5B-01` `src/main.rs` (`FF02`, `FF22`, `FF27`, `RF07`)**:
     - 3곳(`:778,829,976`)에서 `phys`/`design`(+compare·top 검증)을 분석 사이드카보다 먼저 로드(`:331-343`은 이미 timing→SDC/SDF).
     - `--compare` `.lib` 공유: `main.rs`에서 기존 공개 파서로 `rtl.cell_lib`(`Arc::clone`) 공유(`SeqCells`는 필요 시 복제/이동). 실제 공유 성립 시에만 `expected`에서 2번째 `.lib` 제외(LEF는 DEF에만 포함).
     - 디렉터리 입력: **깊이 2 / 1,000개 임의 상한 삭제** — 발견된 파일 목록 재사용 + checked 합산(미확정 시 `None`).
     - `yosys` 외부 프로세스와 추적 가능한 분석 파일 로드를 분리해 분석 단계만 스피너·계측 범위 일치.
     - `export`(`:649`): **요약 카드 대체 삭제** — 전체 생성 불가 시 파일 오픈 전 오류 반환.
     - `ActivityArgs::preferred()`(`:380-384`): **두 파일 모두 검증** 후 `power`가 `Some`이면 `saif`를 즉시 드롭(잘못된 `saif` 무시 금지).
     - `warn_diagnostics`(`:1236-1240`): **50개 절삭 삭제**(스크립트용 파일·행 보존).
  2. **`F5B-02` `src/tui/loading.rs` (`FF28`)**:
     - 기존 `pub run_with_spinner`·`LoadOutcome`·복구 테스트(`loading.rs:263,347-409,437`) 유지.
     - 뷰어 전용 `pub(crate)` 진입점에서 성공한 TTY 가드만 반환 → 메인 스레드에서 `"Building view"`를 그린 뒤 `App` 구성 → `run_app` 인계(raw/alt 중복 진입 방지, 첫 화면 전 잔상 지움, 취소·실패·패닉·빠른 완료 시 진입한 상태만 1회 복구).
     - `stdout` 단독 모드: `raw_mode`·입력 poll·취소 안내 **전부 생략**(Windows/Unix `crossterm` 입력 핸들 요구 반영), `rx.recv_timeout(TICK)`의 Ok/Err/Disconnected 즉시 처리.
     - 한 축이 0(`w == 0 || h == 0`)이거나 화면 실패 시 먼저 복구 후 `stderr`에 제한 빈도로 진행률 출력. 취소 키 즉시, 일반 키 남은 절대 기한 유지. 단계 `Mutex`를 I/O·`draw`에 걸쳐 잡지 않음.
  3. **`F5B-03` `src/tui/mod.rs` (`FF29`)**:
     - `CameraPacer`: 빠른 비-Sixel 프레임은 기존 **시작 기준** 유지(5 ms 프레임이 21 ms로 느려지지 않게); **초과한 프레임에만** 완료 기준 대기. **v1.0의 EMA `50 ms` 영구 자동 비활성 및 `--no-smooth-camera` CLI 플래그 삭제.**
     - 드레인 상한 `256`(첫 이벤트 + 1 미리 읽기 포함, 초과분 미폐기, 키·클릭 경계 넘어 병합 금지). `MouseEventKind::Moved`는 `:832` 밀린 `requery` **전**에 분리.
     - `work_cap` 제거 시 `pnr_session` 33 ms 수신·재생 15–250 ms(`tests/pnr_integration.rs:329-337`) 및 비동기 깨우기 유지; 숨긴 P&R 속도가 Flow를 지배하지 않게 분리.
     - `spawn_loader`(`:742-774`): 블로킹 `sync_channel(1)` 대신 **교체 가능한 단일 슬롯(`Arc<Mutex<Option<Result<T>>>>`) + 깨우기 신호**로 최신 저장 누락·워커 블로킹 방지. `--watch`에서는 `.lib`를 감시하지 않으므로 재사용하지 않음(또는 `.lib`도 함께 감시·무효화).
  4. **`F5B-04` `flow_session.rs` · `flow.rs` · `pnr_session.rs` · `sandbox.rs` (`FF30`, `RF07`)**:
     - `flow_session.rs`: **로드 전 `evict()` 금지**(`tests/flow_runner.rs:1185-1238` 보존) — **성공한 최신 결과로 교체할 때만** 퇴출. 실행 중 1개 + 교체 가능한 최신 요청 1개, 캐시 이동도 세대 갱신, `(stage, path, version, gen)` 대조. *(참고: `flow.rs:806` 생산자가 전송 전 로드하므로 표시분 + 로딩분 = 최대 2× 상주.)*
     - `flow.rs:489,499`: 자식 대기·파이프 정리 각각의 sleep을 취소 응답과 함께 조정 평가(10 ms → 50 ms).
     - `pnr_session.rs`: 전개 셀 수 기반 거절은 `prepare`·화면 전환 전 처리; 수신자 보유 `join` 데드락·숨김 시 생산자 블로킹 방지.
     - `sandbox.rs`: 비교 시 gate top, 그 외 RTL top의 **실제 전개 크기**(`circuit.rs:166-181,389`)를 기존 세션 종료 **전**에 확인해 한도 초과 시 거절.

---

## 3. Wave 2 — Phase G: 스트리밍 · 1-워커 비동기 · 제한 병렬 (진입 게이트: Wave 1 완료·실측)

- **공통 규칙**: 공개 필드·형식 변경 전 호환 조회 메서드와 소비자 이전을 먼저 배정. `G1`과 `G2`는 파서 내부만 병렬 진행하고 **`src/main.rs` CLI 연결은 `G2`가 단독 소유**.
- **`G1` (`sililand-timing`, `drc.rs`)**:
  - **SDF**: `BufRead` 바이트 pull-lexer. 공개 `triplet`/조건/양쪽 핀/단위·`tests/sta_sdf.rs:142-176` rise/fall 및 `inspector.rs:906-938` 임의 선택 계약을 보존하기 위해 전체 조회용 `f32` CSR 또는 지연 색인을 먼저 구축(timing 경로 단독 필터로 미선택 셀을 지연 없음으로 오인 금지). `f32`/NaN 동등성(유효숫자·동률·slack 부호) 선확정.
  - **SAIF / `report_power` / SDC / `timing` / DRC**: `saif.rs` `fill_buf`+`memchr` (`IG == 0` 존재 여부와 미기록 구분, `u64` 줄번호 기준); `report_power.rs` 2줄 링버퍼; `sdc.rs` 인용·주석·줄 연결 보존 스트리밍; `timing.rs` `BufRead` 스트리밍 + `cell_type` 인터닝 + launch/capture·CTS 보존; `drc.rs` 스트리밍 + `FlatBvh` 색인(원본 순번·전량 export·선택 이동 보존).
- **`G2` (`sililand-vcd`, `sililand-liberty`, `yosys.rs`, `main.rs`)**:
  - **VCD**: `fill_buf` 스캐너, 긴/희소 ID용 조밀 base-94 매핑, **`#10 0! #30 0! #20 1!` 비단조 타임스탬프(`tests/vcd_parser.rs:250-266`) 대응**(순서 검증된 자료만 조기 종료, 그 외 안정 정렬·동시각 마지막 값·연속 동일값 제거 순서 유지), `t_idx << 2` 30비트 초과 경로, 스코프 트리 `VcdSignal`, 2-패스 모듈 지연 로드. 소비자(`vcd/writer.rs`, `src/sim/mod.rs`, `activity.rs`, F5A 링크/검색/파형) 일괄 이전.
  - **Liberty**: `skip()` `memchr` 슬라이스 스캔(인용·escape·주석·개행·열린 그룹 오류 보존), `stmt()` `&[u8]` 선검사, `load_liberty` `SeqCells` 미구축.
  - **Yosys**: `from_reader` + `serde::de::Visitor` + `IgnoredAny` + JSON 키 순서 독립적 이름/비트 ID + `Option<&mut SimMetadata>` + 모듈별 즉시 해제.
- **`G3` (`cone`, `compare`, `cross_probe`, `hier.rs`, `oasis.rs`, `spef`)**:
  - `cone::Graph` CSR(7배열, `F1` 가상 비트 키·역매핑 포함, 넓은 누계/블록 기준점).
  - `CompareMap` CSR(인스턴스·포트·넷 ID 겹침 방지용 종류·모듈별 구간).
  - `CrossProbeMap` `One|Many` + 지연 역매핑(다대일·접미사 모호성·정방향 첫 조회 보존).
  - `hier.rs` `VIEWPORT_ITEM_BUDGET` 정비(`tests/phys_hier_perf.rs:783-846` 긴 선·라벨·작은 via export 보존; 점 라벨 extent 단독 가지치기 금지; 클릭뿐 아니라 `input.rs:736-751` 순환 선택·강조·Inspector가 동일 조회 공유).
  - OASIS `Rep::Grid` 지연 저장(bbox·색인·die·혼잡도·선택·반복 TEXT·전량 export 전파; `F3-03` 100만 회 거절 제거).
  - SPEF 2스레드 파이프라인(`core/io.rs` 계측기 읽는 워커에 1회 설치, 마지막 청크 뒤 gzip 오류 전파, 파서 조기 종료 시 수신자 먼저 드롭).
- **`G4` (1-워커 점진 백그라운드 로딩 · 제한 병렬 · `Search` 워커 · `D3`)**:
  - `design`/`phys` 선로드 → TUI 오픈 → 단일(1) 백그라운드 워커가 사이드카 순차 로드(취소·idle read 깨우기·부분 실패 표시·도착 시 `F5A` 단일 슬롯 병합; `App` `Arc` 전환 시 `src/tui/app/tests.rs:570` 등 대입 이전).
  - 제한 `std::thread::scope`: 내부 상한 `(available_parallelism - 1).clamp(1, 4)` (1코어 직렬; `--jobs` 옵션은 수동 제어 수요 시 추가). 대상: `FlatBvh`, `build_die_map`, `Sixel` 밴드(이전 색·커서 결정성), 독립 fast 다중 Verilog(앞 파일 매크로 영향 파일은 순차, `tests/gzip_io.rs:350-372`), 다중 `.lib`(중복·진단 순서 결정성). G3 2번째 스레드·검색·watch·Flow·P&R까지 총 동시 작업 수 산입, `READ_BYTES` 작업별 수명 전파.
  - `Search` 단일 디바운스 워커(세대 취소). **`D3` `mimalloc` 측정 게이트** 실행.

---

## 4. Wave 3 — Phase H: 50M 풀셋 아키텍처 (`0.9` / `1.0`, 진입 게이트: Wave 2 실측)

1. **`H1` — Netlist IR CSR/SoA + 청크 아레나 + `SymId`**: 공개 `core/ir.rs`를 인덱스 조회로 먼저 감쌈. `conn_net` 태그(31비트 ID/복합 인덱스, 무연결·상수·다중 넷·위치 인자·이스케이프·미해결 이름 보존). `u16` 포트/파일/열·`u32` 행 초과 표현 마련. 64K 블록 `u64` 절대 오프셋(청크 간 빈 공간·초장문·UTF-8 경계 반영, 블록 내 거리 초과 전 새 기준점). 프리픽스 트라이 + `top` 가지치기(전체 보유 API와 구분).
2. **`H2` — DEF 계층형 스트리밍 & SoA 기하**: 요약과 전체 보기를 명시 구분(배선 생략 시 교차 탐색·혼잡도·RC·단면·전체 SVG는 원본 재읽기/색인 조회로 전환). DBU·음수·회전·배열·`u16` 핀 심벌 초과·PIN 포트·미해결 컴포넌트·레이어 병합 원순서 보존. `F3-02`에서 이관한 DEF `PhysGeom::Label`·`PATH` 저장 형식 변경 포함.
3. **`H3` — SPEF / SDF / VCD / Activity 스코프 트리 & 바이너리 사이드카 캐시**:
   - SPEF 50M: `28 B × 50M = 1.40 GB` + `by_name` `~0.20 GB` = `~1.60 GB`. Top-1000·분위수 3개만으로 임의 넷 정확 순위·버스 최악 비트·동률을 복원할 수 없으므로 **전역 순번·전체 건수·이름별 원본 레코드 위치**를 유지하고 반올림 전 순위 결정.
   - `ActivityMap`: `f32`/`q16` 오차, `duty == 0` vs 누락, 큰 TC/IG 구분. SDF/VCD 스키마·범위·효력 별도 배정.
   - **캐시 무결성**: `(len, mtime, 첫 64 KiB)` 충돌 방지를 위해 입력 식별·내용 해시·파싱 옵션·스키마 버전·헤더 길이·섹션 범위·완전성을 검증(손상·구버전은 원본 재생성; 압축 오프셋과 캐시 seek 혼동 금지; 검증 읽기 시간도 재오픈 시간에 산입). `File::seek` + `BufReader`로 `unsafe_code = "forbid"` 유지.

---

## 5. 1차·2차 조사 항목 배정표

| 출처 | 조사 항목 | 배정 ID |
|---|---|---|
| 1차 #2 | 넓은 버스 `D×L` 클리크 / `pins.dedup` / `cut[e]`·`BTreeSet` / 동시 수명 / `side_unknown_pins` / `order_columns` `u32` / `reserve` | `F1-01`–`F1-05` |
| 1차 #2 | `compare.rs:260` / `verilog.rs` `O(K²)`·`O(P²)` / `PortConn::net_ids` (CSR 흡수) | `F1-07`, `F1-08`, `H1` |
| 1차 #6 | `flate2` `zlib-rs` / 256 KiB 버퍼 / SPEF 바이트 스캐너·`*NAME_MAP`·`OnceLock` `by_bus` / 2스레드 | `F0-02`, `F0-04`, `F2-01`, `G3` |
| 1차 #7 | `t`/`x` 인플레이스 / `{`/`}`·`w`/`C`/`A`/`Y` 단일 슬롯 / `retain` 통합 / `Sch`·`Phys`·`Badges` / `apply_schematic_rc_overlay` / 기동 배칭 | `F2-04`, `F2-05`, `F5A-01`, `F5A-02` |
| 1차 #10 | `tmux` `Auto` `probe` 스킵 / `loading.rs` `stdout` 단독·`stderr` 폴백·alt-screen 인계 / `design` 선로드 / `--compare` `.lib` 공유 | `F4-08`, `F5B-01`, `F5B-02` |
| 1차 `die_map` | `pixmap.fill` 스킵(알파 255) + 4B 픽셀 + `tint()` 폴딩 | `F4-05` |
| 1차 CPU | `render_tree`·`render_search` 가상화 / `OwnerIndex` 캐시 / 텍스트 서피스 캐시 / Sixel `emit_buf` / `>=16 ms` 드레인 / `work_cap` / `Moved` / `hier.rs` 예산 | `F4-01`–`F4-04`, `F5A-03`–`F5A-05`, `F5B-03`, `G3` |
| 2차 IR | `fast.rs` `Arc` 공유·인터닝·렉서·`HashTable<NetId>`·`sv-parser` 가드 / CSR·SoA / `yosys` / `liberty` | `F1-08`, `G2`, `H1` |
| 2차 Scene | `summary_scene`(`>50k`) / `sandbox`·`pnr` 가드 / `cone`·`Compare` CSR / `MinimapCache` / TUI `e` SVG / `route.rs`·`order_pins` | `F1-03`, `F1-05`–`F1-07`, `F4-06`, `F4-07`, `F5A-03`, `F5B-04`, `G3` |
| 2차 Phys | DEF `try_reserve`·공유·`rest` 축소·`wire`·`via`·`i64` / GDS `Elem`·`PATH` 4점 `Polygon` / OASIS / `FlatBvh` / `die_map.rs:51` / `congestion` / `CrossProbe` / `drc` / DEF 라벨·SoA | `F3-01`–`F3-06`, `G1`, `G3`, `H2` |
| 2차 Timing | SPEF 50M / SDF·SAIF·`report_power`·SDC·`timing`·`cts` / VCD·`VcdDesignLink`·`from_vcd_filtered` / `power/overlay` / `Inspector` `cursor_time` | `F2-01`–`F2-03`, `F2-06`, `F5A-02`, `F5A-06`, `F5B-01`, `G1`, `G2`, `H3` |
| 2차 Sys | `codegen-units = 1` / `foldhash`·`hashbrown`·`memchr` / `mimalloc` / 1-워커 비동기 / 제한 병렬 / `--watch`·`FlowSession` / 제로-인덱스 `Search` / 오버플로 | `F0-01`, `F0-03`, `F5A-01`, `F5A-05`, `F5B-03`, `F5B-04`, `G4` |

---

## 6. 검증 게이트 · 신규 테스트 · 워커 브리프 규칙 (`FF31`)

### 6.1 필수 게이트 (Wave 1 완료 후, `RUSTC_WRAPPER=""`)
```powershell
Set-Location 'C:\Users\user\source\sililand'
$env:RUSTC_WRAPPER = ''
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo test --workspace --no-run --benches --locked

foreach ($p in 'sililand-core','sililand-scene','sililand-liberty','sililand-netlist','sililand-spef','sililand-vcd','sililand-timing','sililand-phys') {
  cargo check -p $p --locked; if ($LASTEXITCODE -ne 0) { exit 1 }
  cargo test  -p $p --locked; if ($LASTEXITCODE -ne 0) { exit 1 }
}
foreach ($args in @(
  @('-p','sililand-netlist','--no-default-features'),
  @('-p','sililand-netlist','--no-default-features','--features','sv-parser'),
  @('-p','sililand-netlist','--no-default-features','--features','yosys'),
  @('-p','sililand-netlist','--all-features'),
  @('-p','sililand-timing','--no-default-features'),
  @('-p','sililand-timing','--all-features')
)) {
  cargo check @args --locked; if ($LASTEXITCODE -ne 0) { exit 1 }
  cargo test  @args --locked; if ($LASTEXITCODE -ne 0) { exit 1 }
}

cargo build --release -p sililand --locked
cargo test --release --test die_map_perf --locked -- --ignored --nocapture
cargo test --release --lib reused_scratch --locked -- --ignored --nocapture

$pkgList = cargo package --locked --list -p sililand
if ($LASTEXITCODE -ne 0) { exit 1 }
if ($pkgList | Select-String -Pattern '^docs/(SPEC|PLAN|PHASE|REVIEW).*\.md$') { Write-Error 'Forbidden docs packaged'; exit 1 }
```
- **외부 `Cargo.lock` 튜플 검사**: `F0` 포함 각 커밋에서 `d2e0540:Cargo.lock`과 현재 `Cargo.lock`의 `source` 있는 `(name, version, source, checksum)` 집합의 **양방향 차집합**이 0건이어야 한다.
- **`size_of` 7종 유지**: `PhysShape <= 56`, `CellRef <= 96`, `SceneItem <= 64`, `Primitive <= 48`, `BvhNode <= 28`, `LogicVal == 24`, `(u64, LogicVal) == 32`.

### 6.2 트랙별 신규 회귀·성능 테스트 (Wave 1)
1. **`F1` (`tests/perf_f1_schematic_netlist.rs`)**: 64·65쌍·자기 피드백·DFF+외부 부하·8k 버스(30k는 `#[ignore]` 릴리스) 대조군; `Bit(0)`→`Bit(1)` 비전이; `KEYWORD_LIST` vs 새 분류기 전수 일치; `fast.rs` 기존 폴백 계약 유지 + `>100 MiB` `.gz` 해제 `limit+1` 거절(임계치 주입 헬퍼); `MAX_SCHEMATIC_NODES + 1` 경계 요약.
2. **`F2` (`tests/perf_f2_spef_overlays.rs`)**: SPEF `\*END`/`"/*"`/`esc\//x`/`0.44/* glued */`/희소 `*NAME_MAP`/재정의 경계 이동/미정의 ID/동률 정렬/청크 경계 토큰/UTF-8 오류; `cts` 다중 도메인 중복; `sdc` `-filter`; `power/overlay` 1–5개(패닉 없음) 및 계층 합산 동등성.
3. **`F3` (`tests/perf_f3_phys.rs`)**: `section` 헤더 예약 + `rest` 접미부 보존; `die_map` 빈/퇴화/순환/**양의 면적 guide 전용(`Some`)**; GDS 2점 축정렬 `PATH` `Polygon` 유지; OASIS `Rep::Grid` 누적 거절 및 `C-BLOCK` `take(uncomp+1)` 거절.
4. **`F4` (`tests/perf_f4_render_svg.rs`)**: `TMUX` `Auto` 무탐지(환경 주입/자식 프로세스); 텍스트 서피스 캐시 vs 미스(배경/분할 창); Sixel `self.encoded` 키; `MinimapCache` 동률 `z` `A1,B1,A2` 순서; `svg.rs` 스트리밍 및 `Plotter` 공간 인덱스 동등성.
5. **`F5A` (`tests/perf_f5a_tui.rs`)**: `t`/`x` 인플레이스 토글(숨은 CTS 첫 표시 산출, `{`/`}` 경로 변경 시 CTS 갱신); `tests/tui_spef_rc.rs` 유지; `tree_row_count` 조상 형제 포함 DFS; `Search` `u0/m` vs `u1/m` + 200/201 `truncated` + 이어 찾기; `App::export` 실패 시 파일 미생성; `Inspector` 제어문자 폭·`Scroll` `usize`.
6. **`F5B` (`tests/perf_f5b_runtime.rs`)**: `ActivityArgs::preferred()` 잘못된 `saif` 거절 + 유효 시 드롭; `loading.rs` `stdout` 단독(raw·취소 안내 생략)·한 축 0 `stderr` 폴백; `event_loop` 빠른 프레임 시작 기준 유지·초과 프레임 대기·드레인 256; `spawn_loader` 3회 연속 저장 최신 전달·수신자 종료; `FlowSession` 실패 시 이전 `Route` 보존.

### 6.3 워커 실행 규칙
- Git Bash heredoc은 `<<'EOF'`(단일 따옴표). 임시 정리는 `Remove-Item -LiteralPath` 또는 `node -e "fs.rmSync(...)"`(**`rm -rf` 금지**). 신규 테스트는 임시 디렉터리를 스스로 정리한다.

---

## 7. `anti-defensive-build` 보고 섹션

### 7.1 Added guards (검수 반영 후 최종 15건; v1.0에서 4건 삭제)

| Guard | 일반 트리거 | 사용자 결과 |
|---|---|---|
| `MAX_SCHEMATIC_NODES = 50_000` (TUI 전용) | 단일 모듈 `instances + assigns + ports` > 50,000 | `<4 KB` 요약 카드 표시; 트리/검색으로 작은 자식 진입 가능. CLI/`e` 저장은 전체 출력 또는 생성 전 오류 |
| `D >= 2 && L >= 2 && D * L > 64` 스타 허브 | 다중 드라이버·다중 부하 대형 넷 | `D+L` 간선으로 배치(자기 간선·SCC 외부 부하 보존) |
| `sv-parser` 폴백 `> 100 MiB` 해제량 | 대형 파일이 `fast.rs` 폴백 필요 | 파일명·사유와 함께 오류 종료(압축 25 MiB 추정 삭제) |
| OASIS `Rep::Grid` 누적 `> 1_000_000` | 대규모 반복 지오메트리/TEXT 전개 | 명시 오류 (`G3` lazy 전환 후 제거) |
| `C-BLOCK` `take(uncomp + 1)` | 선언보다 크게 풀리는 손상 블록 | 기존 길이 불일치 오류 (2 GiB 일괄 거절 삭제) |
| `read_to_string_maybe_gz` 초기 예약 `256 MiB` | 대형 `.gz` 통째 읽기 | 초기 예약만 256 MiB 제한, 실제 읽기는 계속 진행 |
| `DefStream` `> 4 MiB` 뒤 축소 | 대형 단일 `- ... ;` 문장 이후 | 미처리 접미부 보존 후 64 KiB로 복귀 |
| SVG 외부 `width`/`height` `8_388_607` px | 렌더러 24.8 한계 초과 대형 SVG | 외부 표시 치수만 등비 축소(`viewBox`·원좌표 유지) |
| `SEARCH_LIMIT = 200` (페이지 크기) | 201건 이상 일치 | 200건 표시 + `truncated` + 이어 찾기 지원 |
| `INSPECTOR_LIST_CAP = 200` (초기 구간) | 201건 이상 엔드포인트/`seq_stops`/진단 | 생성 전 200건만 포맷 + 전체 수·나머지 접근 유지 |
| `Sandbox` / `P&R` 전개 셀 한도 (`10k` / `50k`) | 실제 대상 top의 전개량이 한도 초과 | 기존 세션 유지 + 화면 전환 전 거절 사유 표시 |
| 이벤트 드레인 `256` (첫 이벤트+미리읽기 포함) | 느린 프레임 중 입력 폭주 | 최대 256개 처리 후 1프레임 갱신(초과분 미폐기) |
| `std::thread::scope` 상한 `(N-1).clamp(1, 4)` (`G4`) | 멀티코어 병렬 빌드/파싱 | 1코어 직렬, 최대 4스레드 (새 CLI 플래그 보류) |
| `TMUX` + `Auto` / 비-TTY `probe()` 생략 | `tmux`에서 `--surface auto` 실행 | 대기 없이 `Box`/`HalfBlock` 시작(`g`에서 그래픽 제외; 명시 플래그는 TTY에서 탐지) |
| `u32` 경계·`Pixmap` 면적 `budget / 4` 검사 | 표현 한계 초과 입력/창 | 조용한 래핑·패닉 대신 명시 오류/비색인 경로 |

### 7.2 Left out, and the result
- **v1.0에서 삭제된 4개 가드**: `power()` 1만 셀 집계 중단(정렬·캐시로 대체), `Plotter` 2만 항목 마스킹 생략(공간 인덱스로 대체), `App::export` 50만 초과 뷰포트 대체(전체 저장 또는 생성 전 오류), EMA `50 ms` 영구 스무스 카메라 비활성 & `--no-smooth-camera`(초과 프레임만 대기).
- **기존 테스트 보존을 위해 이관**: `fast.rs` 고정 폴백 확장(별도 계약 결정), DEF `PhysGeom::Label` 삭제·2점 `PATH` `Rect` 변환(`H2`), Kitty `obscured` 프리즈(삭제, `tests/render_surfaces.rs:1300-1326`), `raster.rs` 1.5 px 서브픽셀 치환(삭제), `GCell.shape_count: u32`(`G` 이후).
- **미채택 기술**: `memmap2`(`unsafe` 금지), `rayon`(dev-dep 유지), `tikv-jemallocator`(Windows/zigbuild/arm64 페이지 크기 충돌), 모듈 필터 SPEF, `SceneItem` 32 B(`f32` 정밀도), `panic = "abort"`, `.zst`/BGZF, 기능 요청 `#1/#3/#4/#5/#8/#9/#11`, `tests/` `%TEMP%` 정리, 기존 정상 경로(1차 §C3).

### 7.3 For the owner (사용자 동작·배포 정책만)
1. **`D1` (`flate2` `zlib-rs` + `runtime_detection`)**: ON 시 `README.md:3` 갱신.
2. **`D2` (기존 `Cargo.lock` 크레이트 사용처 한정 ON)**: 외부 튜플 0 변화, 로컬 `Cargo.lock` 간선만 1회 갱신.
3. **`D3` (`mimalloc` `musl`)**: `G3` 이후 실측 판단.
4. **착수 범위**: 문서 커밋 후 Wave 1(`F0` → `F1‖F2‖F3‖F4` → `F5A` → `F5B`)을 Claude Code(`claude-opus-5-5`, `xhigh`) 워커로 진행할지 확인.

---

## 8. Codex 검수 반영 추적표 (`REVIEW_F_PERF.md`)

| ID | 반영 위치 | 요약 |
|---|---|---|
| `FF01` | `§1.3`, `§2.1 F0-03/04/05`, `§6.1` | `F0`에 `Cargo.lock` 소유권·1회 오프라인 갱신·양방향 외부 튜플 검사, 사용처 한정 의존, `read`/`bufread` 구분 |
| `FF02` | `§1.2`, `§1.4`, `§2.6 F5A-01`, `§2.7 F5B-01` | `main.rs` 별도 크레이트 공개 파서 조합, `pub(in crate::tui)` 통합 생성자, 신규 공개 심벌 열거, `F3` 병합·테스트 파일 배정 |
| `FF03` | `§2.2 F1-07`, `§2.3 F2-02/03`, `§2.4 F3-04/06` | `SdcConstraints`/`VcdData` 비공개 필드 미추가(소비자 슬롯), `GCell.shape_count: u16`·공개 `HashMap` 유지 |
| `FF04` | `§2.2 F1-08`, `§6.2` | `fast.rs` 고정 폴백 유지, 누적 `defines` 보존, 압축 `25 MiB` 삭제·`take(limit+1)` 1회 해제 |
| `FF05` | `§2.2 F1-01` | `build_nodes` 조기 `BitKey` 분리, 선언 범위·방향별 연결, `cone` 결과 `NetId` 역매핑 |
| `FF06` | `§2.2 F1-02/03/04` | `N+H` 배열·자기 간선/SCC 외부 부하 보존·`cut[e]`·`2E` `usize`·센티널·`fanout > 64` 삭제 |
| `FF07` | `§2.2 F1-03/05` | `columns` `route` 뒤 드롭, `ends` 불안정 정렬에 원순번 포함, `i128` 전 구간, checked 예약 |
| `FF08` | `§2.2 F1-07`, `§2.6 F5A-01` | 소유형 `cone::Graph` + `&Module` 전달 + RTL/gate 2슬롯 |
| `FF09` | `§2.2 F1-08` | `HashTable` 전 연산자, 상수 제거 후 단일 `Arc` 공유, `.*` 부모 색인, 무오류 함수 ID 한계 전파 |
| `FF10` | `§2.3 F2-01` | 20/26/18비트 `u64` 패킹·재정의 무효화, `from_nets` `usize`·`OnceLock`·경계 검사·동률 순번, 5제어문자·UTF-8 유지 |
| `FF11` | `§2.3 F2-02` | `saif.rs` 5곳 `u64`, `cts.rs` 도메인별 색인·극값, `sdc.rs` `-filter` 1인자 소비 |
| `FF12` | `§2.3 F2-04/05`, `§2.6 F5A-02` | 공개 `apply_cts_to_*`·`strip_*` 유지, `out.is_empty()`, `Cow` 키, `src/vcd/overlay.rs` F2 포함 |
| `FF13` | `§2.3 F2-06` | `len > 5` `select_nth_unstable_by`, `>10k` 중단 삭제(정렬·캐시), RTL 역매핑 최댓값, `Mark` 합집합 |
| `FF14` | `§2.4 F3-02/03` | DEF 라벨 Wave 1 유지(`H2` 이관), 2점 `PATH` 4점 `Polygon` 직접 생성, `Elem` 전 필드 초기화 |
| `FF15` | `§2.4 F3-04` | `top` `Visiting` + 자식 `summarize` 후 `place`, 전 타일 0 `None` 삭제, `f64` 일괄, `splat_lattice` 좌표만 추출 |
| `FF16` | `§2.4 F3-01/03/05/06` | `section` 헤더/본문 분리, `num` DBU 미나눗셈, `DO/BY` `:1376`, `ShapeKind` `Hash`, `oasis` `BufRead`·`take(uncomp+1)`, `drc` `try_reserve` |
| `FF17` | `§2.5 F4-01/02` | `pixel.rs` F4 포함, 출력 `swap` 금지, `OwnerBox` 전 호출자·`usize`·월드 축 분리 |
| `FF18` | `§2.5 F4-03` | 텍스트 캐시 서피스별 키·`font_size`·실제 쓴 셀 stride 복사 |
| `FF19` | `§2.5 F4-04` | Kitty `obscured` 프리즈 삭제, Sixel 키 `self.encoded` |
| `FF20` | `§2.5 F4-05` | `budget / 4` 먼저 나누기, 알파 255 조건, 1.5 px 치환 삭제, `tint()` 경계 검증 |
| `FF21` | `§2.5 F4-06/07` | `MinimapCache` 동률 `z` 원순번, `Plotter` `near()` 공간 인덱스(스킵 삭제), 외부 치수만 축소 |
| `FF22` | `§2.6 F5A-03`, `§2.7 F5B-01` | `App::export` `Result`+`flush`, `export_scene` 시그니처, 뷰포트/요약 대체 삭제(파일 오픈 전 오류) |
| `FF23` | `§2.2 F1-06`, `§2.6 F5A-03/04` | `summary_scene` 포트/핀 포함, `tree_row_count` 조상 형제 포함, `pub tree_rows()` 유지, `u16::try_from` |
| `FF24` | `§2.6 F5A-01/02/03` | STA→CTS 순서, 한 축 0 지연 `requery`, `{`/`}` CTS 갱신, 숫자키·요약·`analysis.rs:453` 통합 |
| `FF25` | `§2.6 F5A-01/02/06` | `from_vcd_filtered` 키·원본 인덱스, `relink_vcd` Sandbox, `Scroll` 3필드 `usize`, `UnicodeWidthStr` |
| `FF26` | `§2.6 F5A-04/05` | `pub matches()` 유지, `u0/m` vs `u1/m` 보존, 201번째 `truncated`·이어 찾기 |
| `FF27` | `§2.7 F5B-01` | `expected`·`yosys` 분리, 디렉터리 임의 상한 삭제, `preferred()` 검증 후 `saif` 드롭 |
| `FF28` | `§2.7 F5B-02` | `pub run_with_spinner` 유지, 뷰어 전용 가드 인계, `stdout` 단독 `raw_mode`/취소 생략 |
| `FF29` | `§2.7 F5B-03` | 초과 프레임만 완료 대기, EMA 50 ms·새 플래그 삭제, 교체 가능 단일 슬롯 `spawn_loader` |
| `FF30` | `§2.7 F5B-04` | `FlowSession` 성공 교체 시만 `evict`, `pnr` 데드락 방지, `sandbox` 실제 top 전개 크기 확인 |
| `FF31` | `§6.1`, `§6.2` | 벤치 컴파일, 개별 8패키지·4+2 조합 `check`/`test`, `SPEC.md`/`PLAN.md`·종료코드 검사 |
| `RF01`–`RF08` | `§1.4`, `§2`, `§4`, `§6` | I/O 디코더 측정, 그래프 대조군, `KEYWORD_LIST` 유지, `F2`/`F3` 빌림·예약, `TMUX` 분기, `flow` sleep·경고 50개 삭제, 측정 표기 |
