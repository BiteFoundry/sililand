# `sililand` Phase C+ 상세 구현 계획서 (v2.0): Gzip 출력 · 로딩 진행률 · 패키징 정비

```text
Goal: Phase D(Learning Studio 3.0)와 병렬로 C4(export *.gz 실제 압축 출력) · C5(대형 파일 로딩 실시간 바이트 예상 진행률 + 500k .gz 처리량 테스트) · C6(Cargo.toml 패키징 exclude 정비)를 파일 충돌 없이 구현한다.
Size (Core + 배선·가드 기준 — 테스트 제외):
  - C4 (create_maybe_gz / MaybeGzWriter + main.rs export 2곳 + import 정리): core ~30줄 (3x 중단선 90줄)
  - C5 (io.rs 스레드-로컬 읽기 바이트 카운터 + 내부 호출부 7곳 + main.rs 예상 읽기 합계 + loading.rs 진행률 카드): core ~95줄 (3x 중단선 285줄)
  - C6 (Cargo.toml exclude 1줄): 1줄
Don't:
  - 신규 Cargo 의존성 추가 금지 (기준 커밋 7e91d03 대비 git diff -- Cargo.lock 비어 있음; flate2는 이미 Cargo.toml에 존재; 0.7.0 버전 인상은 별도 릴리스 커밋으로 분리)
  - unsafe 코드 금지 ([lints.rust] unsafe_code = "forbid")
  - 기존 공개 enum MaybeGzFile(Plain/Gz) 및 공개 함수 open_maybe_gz / open_buf_maybe_gz / read_to_string_maybe_gz / run_with_spinner 서명 파괴 금지
  - src/phys/die_map.rs 및 src/render/{pixel,raster}.rs 수정 금지(이미 벡터화 완료; 실측 확인만 수행)
  - 출력 쓰기에 임시 파일·원자적 rename·파일 락·영수증 추가 금지(재실행 가능한 로컬 CLI 출력)
  - 중복 제거용 전역 경로표·사전 압축 해제·별도 디렉터리 순회 추가 금지
  - 외부 계정/토큰이 필요한 crates.io 퍼블리시·Homebrew tap·Scoop bucket·winget 워크플로 추가 금지(§5 Left Out)
  - Wave 1에서 Phase D 독점 파일 편집 금지(짝 계획서 §1 소유표 준수)
Done when:
  - feat/c-plus-io 단독 게이트(cargo fmt --check / cargo clippy --locked --all-targets -- -D warnings / cargo test --locked) 통과
  - export -o out.svg.gz / --mode pnr -o out.def.gz가 실제 gzip(0x1f 0x8b)을 쓰고 해제 시 평문과 바이트 단위 일치 + 평문/압축 DEF를 load_def로 재로드해 title·components·nets 일치(FCP01)
  - loading.rs 진행률 카드(0/0%/50%/99%/100%/초과 클램프/좁은 폭 29·4·0/높이 4·5) 및 io.rs 스레드-로컬 카운터 복원(None→A→B→A→None, 정상·오류·panic unwind) 테스트 통과
  - --release에서 ignored 테스트 2종(gzip_io 500k .def.gz/.gds.gz 처리량, die_map_perf) 실행·수치 기록
  - 통합 후 cargo package --locked --list(docs/SPEC*.md 0개, docs/assets 10개) 및 cargo package --locked 성공
Objections: 본 문서 §5(Added Guards / Left Out / For the Owner) 및 §6(Codex 검수 반영 추적표 FCP01–FCP06, RCP01–RCP05) 참조
```

- **문서 버전**: **v2.0** (Codex `gpt-6.3-astra` `xhigh` 독립 검수 필수 6건 + 보완 5건 전건 반영 완료)
- **독립 검수 보고서**: [REVIEW_C_PLUS_IO.md](file:///C:/Users/user/source/sililand/docs/REVIEW_C_PLUS_IO.md) (검수 대상 v1.0 blob `d3f3c1a5`)
- **짝 계획서 (병렬 진행)**: [PHASE_D_LEARNING_V3_PLAN.md](file:///C:/Users/user/source/sililand/docs/PHASE_D_LEARNING_V3_PLAN.md)
- **기준 커밋**: `main` `7e91d03` (`v0.6.0`, Rust Edition 2024, `rustc 1.99.1`, `unsafe_code = "forbid"`)
- **목표 릴리스**: Phase D와 함께 **`v0.7.0`** (`README.md:151` 문구 갱신은 Wave 2 `D3` 완료 조건에 포함, 통합 릴리스는 반드시 그 뒤에 수행)

---

## 0. Search-First 요약

- **탐색 채널**: `.codegraph/` 미존재 → 생략. `Cargo.toml`, `Cargo.lock`, `src/io.rs`, `src/tui/loading.rs`, `src/main.rs`, `tests/gzip_io.rs`, `tests/die_map_perf.rs`, `src/phys/die_map.rs` 및 `git grep`으로 전 호출부 확인.
- **결정(Reuse)**:
  - **Gzip 출력 (`C4`)**: [Cargo.toml:26](file:///C:/Users/user/source/sililand/Cargo.toml#L26)의 `flate2 = { version = "1", default-features = false, features = ["rust_backend"] }`에 `flate2::write::GzEncoder`와 `Compression::default()`가 이미 포함([tests/gzip_io.rs:11-12](file:///C:/Users/user/source/sililand/tests/gzip_io.rs#L11-L12)에서 사용 중).
  - **읽기 바이트 추적 (`C5`)**: 표준 라이브러리 `thread_local!` + `RefCell<Option<Arc<AtomicU64>>>`와 `Drop` 가드만 사용. `src/`의 스트림 호출식 **7곳**과 문자열 호출식 **13곳**(`RCP03`)이 [src/io.rs](file:///C:/Users/user/source/sililand/src/io.rs)를 통과하므로 파서 공개 시그니처를 하나도 바꾸지 않는다.

---

## 1. Track C4 — `export -o *.gz` 실제 Gzip 출력 (FCP01 · RCP01)

### C4.1 `src/io.rs` — `MaybeGzWriter` & `create_maybe_gz`
- **불투명 구조체**(내부 표현 변경 시 SemVer 안전):
  ```rust
  pub struct MaybeGzWriter(WriterInner);

  enum WriterInner {
      Plain(BufWriter<File>),
      Gz(Box<GzEncoder<BufWriter<File>>>),
  }
  ```
- `pub fn create_maybe_gz(path: &Path) -> io::Result<MaybeGzWriter>`: `BufWriter::new(File::create(path)?)`를 열고, `is_gz(path)`이면 `GzEncoder::new(buf, Compression::default())`로 감싼다(마지막 `.gz` 1계층, `open_maybe_gz`와 대칭).
- `impl Write for MaybeGzWriter`: `write`와 `flush`를 내부 라이터에 위임.
- `pub fn finish(self) -> io::Result<()>`: `Plain(mut w) => w.flush()`, `Gz(enc) => { let mut w = enc.finish()?; w.flush() }` — gzip CRC/ISIZE 8바이트 트레일러 기록 및 버퍼 플러시 오류를 반환(별도 `Drop` 생략).

### C4.2 `src/main.rs` — `export` 2곳 교체, import 정리 & 도움말
- **import 정리 (`FCP01`)**: `src/main.rs:2-3`의 미사용 `std::fs::File`·`std::io::BufWriter`를 제거해 `-D warnings`를 통과한다. `write_all` 사용 시 `std::io::Write`를 유지한다. (`sililand::io::{create_maybe_gz, effective_extension}`.) *(선택: DEF 출력에 이미 공개된 `pnr::def_export::write_def(&netlist, &floorplan, &done, &mut out)`를 쓰면 전체 문자열 할당과 `Write` import까지 함께 제거할 수 있다, `RCP01`.)*
- `Command::Export` doc 주석([src/main.rs:104](file:///C:/Users/user/source/sililand/src/main.rs#L104)): 출력 경로가 `.gz`로 끝나면 gzip으로 1계층 압축됨을 명시.
- 기존 사전 거부 규칙([src/main.rs:500-564](file:///C:/Users/user/source/sililand/src/main.rs#L500-L564))은 순서·문구 그대로 유지(`*.oas.gz`/`*.OASIS.GZ`, 레이아웃/비P&R `*.def.gz`, `load.paths` 동일 파일 보호).
- **DEF 출력**([src/main.rs:652-656](file:///C:/Users/user/source/sililand/src/main.rs#L652-L656)): `create_maybe_gz(&output)` → 쓰기 → `out.finish()`, 모두 `.with_context(writing)?`.
- **SVG 출력**([src/main.rs:675-677](file:///C:/Users/user/source/sililand/src/main.rs#L675-L677)): `create_maybe_gz(&output)` → `write_svg(&scene, theme, &mut out)` → `out.finish()`, 모두 `.with_context(writing)?`. 성공 뒤에만 stdout 출력.
- *(Wave 2에서 `export --cross-section`도 같은 `create_maybe_gz`를 사용한다.)*
- **테스트 (`tests/gzip_io.rs`, FCP01)**:
  - `418-435`행의 거부·기존 파일 보존 단언은 모두 유지.
  - `437-439`행 갱신: 기존 `export_svg` 헬퍼는 UTF-8 `read_to_string`을 호출하므로 **평문에만** 쓰고, 압축본(`out.svg.gz`, 대문자 `out.SVG.GZ` 포함)은 `sililand(...)`로 실행해 종료 상태 → `fs::read` → `starts_with(&[0x1f, 0x8b])` → `MultiGzDecoder::new(bytes.as_slice())` `read_to_end` → 평문 `out.svg`와 바이트 단위 일치 확인(`std::io::Read` import 추가).
  - `--mode pnr` 동일 `--seed 42`로 평문 `out.def`와 압축 `out.def.gz` 생성: 매직 바이트, 해제 바이트 일치, 둘 다 `load_def(path, None, PdkPreset::Sky130)`로 읽어 **`title`, `components`, `nets` 완전 일치** 확인(`PhysicalLayout`은 `PartialEq` 미구현).

---

## 2. Track C5 — 대형 파일 로딩 실시간 바이트 예상 진행률 & `500k .gz` 실측 (FCP02–FCP04 · RCP03–RCP04)

### C5.1 `src/io.rs` — 스레드-로컬 읽기 바이트 카운터 (공개 API 무변경)
- 기존 `pub enum MaybeGzFile`, `open_maybe_gz`, `open_buf_maybe_gz`, `read_to_string_maybe_gz`의 타입·서명을 **변경하지 않는다**.
- 추가 (`pub(crate)`):
  ```rust
  thread_local! {
      static READ_BYTES: RefCell<Option<Arc<AtomicU64>>> = const { RefCell::new(None) };
  }

  pub(crate) struct ReadCounterGuard {
      prev: Option<Arc<AtomicU64>>,
  }

  impl Drop for ReadCounterGuard {
      fn drop(&mut self) {
          READ_BYTES.with(|cell| *cell.borrow_mut() = self.prev.take());
      }
  }

  pub(crate) fn install_read_counter(counter: Arc<AtomicU64>) -> ReadCounterGuard {
      let prev = READ_BYTES.with(|cell| cell.replace(Some(counter)));
      ReadCounterGuard { prev }
  }
  ```
  *(TLS `with` 안에서는 `Option<Arc<_>>` 복제 또는 `cell.replace`만 수행해 차용을 즉시 끝낸다. 워커 스택 가드이므로 `with`로 충분하며 `try_with`는 불필요, `RCP03`.)*
- **`pub(crate) struct CountingFile`** (필드는 비공개 — `pub(crate) enum TrackedFile`에서 `private_interfaces` 경고 방지, `FD01`, `RCP03`):
  - `Read::read`에서 성공한 `n`만 `counter.fetch_add(n as u64, Ordering::Relaxed)`.
- `pub(crate) enum TrackedFile { Plain(CountingFile), Gz(Box<MultiGzDecoder<CountingFile>>) }` (`impl Read`).
  - `CountingFile`을 `MultiGzDecoder` **안쪽**에 두어 압축 해제 후가 아닌 **디스크 상의 압축 바이트**를 센다.
- `pub(crate) fn open_tracked(path: &Path) -> io::Result<TrackedFile>` 및 `pub(crate) fn open_buf_tracked(path: &Path) -> io::Result<BufReader<TrackedFile>>` (64 KiB 버퍼).
- **`read_to_string_maybe_gz` (`FCP03`)**:
  - 현재 스레드에 카운터가 **없으면** 기존 `fs::read_to_string` / `open_maybe_gz` 경로 유지(미설치 시 원자적 덧셈 없음).
  - 카운터가 **있으면** `open_tracked(path)?`를 열고, `TrackedFile::Plain(mut f)`이면서 `f.file.metadata()`가 성공하고 **`m.is_file()`**일 때만 `String::new()` 뒤 **`text.try_reserve_exact(usize::try_from(m.len()).unwrap_or(usize::MAX))?`**로 사전 예약해 OOM 시 기존 `io::Error` 반환 경로를 유지한다(`String::with_capacity` 프로세스 중단 방지). `Gz` 및 비정규 파일은 사전 예약을 생략한다.
- **내부 스트림 호출부 7곳 교체**:
  - `src/verilog/fast.rs:35`: `open_maybe_gz` → `open_tracked` (기존 64 KiB `CHUNK` 유지).
  - `src/liberty.rs:13,31`, `src/phys/def_lef.rs:11,271`, `src/phys/gds.rs:11,129`, `src/phys/oasis.rs:13,71`, `src/phys/spef.rs:11,203`, `src/vcd/parser.rs:15`: `open_buf_maybe_gz` → `open_buf_tracked`.
  - *(문자열 호출식 13곳은 이미 `read_to_string_maybe_gz`를 쓰므로 수정 불필요, `RCP03`.)*

### C5.2 `src/main.rs` — 4 MiB 진입 기준과 표시용 읽기 예상량 분리 (FCP02)
- **근거**: 기존 `input_bytes`는 명령행 경로별 길이를 1회씩 더하지만, `--compare`는 `--lib`를 RTL·Compare에서 **2회** 읽고(`src/tui/mod.rs:123-131`), `layout chip.gds --lef macros.lef`는 DEF 분기가 아니므로 `--lef`를 **열지 않는다**.
- **수정**:
  - `load_for_viewer`가 `threshold_bytes: u64`(기존 4 MiB 진입 판정)와 `expected_bytes: u64`(스피너 표시 분모)를 구분해 받는다.
  - `open` 자동 레이아웃(`732–746`행): `expected = threshold`.
  - `open` 스키매틱(`778–791`행): `!view.compare.is_empty()`이면 `expected = threshold + input_bytes(view.load.lib.iter().map(PathBuf::as_path))`, 아니면 `threshold`.
  - `open_layout`(`914–931`행): `effective_extension(&file).is_some_and(|e| e.eq_ignore_ascii_case("def"))`이면 `expected = threshold`, 아니면 `threshold - input_bytes(pdk.lef.iter().map(PathBuf::as_path))`.
  - 전역 경로표·사전 해제·디렉터리 순회는 추가하지 않으며, 표시 비율은 재개방(`fast.rs` 폴백·`parse_sv` 직접 오픈)·디렉터리·include를 감안한 **읽기 예상치**로 문서화한다(`README.md` D3 반영).

### C5.3 `src/tui/loading.rs` — 진행률 표시 (RCP04)
- `pub fn run_with_spinner<T, F>(label: &str, size_bytes: Option<u64>, load: F) -> LoadOutcome<T>` **서명 및 `Screen`·`drive` 유지**.
- 내부에서 `let read = Arc::new(AtomicU64::new(0));`을 생성해 워커 시작 시 **`let _guard = crate::io::install_read_counter(read_worker);`** (`let _ =` 금지! 즉시 소멸)를 묶는다. `TtyScreen`이 `read`를 보관하고 `draw`에서 1회 `Ordering::Relaxed` 로드해 상태와 막대에 동일 값을 쓴다.
- **`render_loading_card` 표시 규칙**:
  - `size_bytes == Some(total)`이고 `total > 0`이고 `read_bytes > 0`일 때:
    - `let clamped = read_bytes.min(total);`
    - `let pct = ((u128::from(clamped) * 100) / u128::from(total)) as u64;` (정수 절사).
    - `width = (status.chars().count() + 3).clamp(30, 72) as u16;` 후 **반드시 `w = width.min(area.width)`**로 클램프하고 중앙 좌표를 계산(`area.width - w` 언더플로 방지, `RCP04`).
    - `h = 5.min(area.height)`.
    - 1행: `format!(" {spin} {label} · {:.1} / {:.1} MiB ({pct}%) · {:.1} s", ...)`
    - 2행(**`h >= 5`일 때만 포함** — `area.height == 4`에서도 취소 안내 행 유지): `bar_w = usize::from(w.saturating_sub(4))`, `filled = ((u128::from(clamped) * bar_w as u128) / u128::from(total)) as usize`, `format!(" {}{}", "█".repeat(filled), "░".repeat(bar_w - filled))` (`ACCENT` 스타일).
    - 마지막 행: `" Esc / q: cancel"` (`MUTED`).
  - `read_bytes == 0` 또는 `size_bytes`가 `None`/`Some(0)`일 때: 기존 4행 카드(`" {spin} {label} · 6.0 MiB · 1.2 s"` + `" Esc / q: cancel"`) 유지.
- **테스트**:
  - `src/io.rs` `#[cfg(test)]`: `None → A → B → A → None` 중첩·복원(정상·오류·`catch_unwind`, 각 구간에서 새로 연 평문/gzip 파일로 증가량 = 디스크 길이 검증), `try_reserve_exact` 평문/gzip 분기 정상 읽기.
  - `src/tui/loading.rs` `#[cfg(test)]`: 기존 8개 테스트 유지(`the_card_fits_any_area` 425행 `read_bytes = 0` 전달), `1 B / 6 MiB`(0% 5행), `3 / 6 MiB`(50% 23/46칸), `6 MiB - 1`(99%), `6 / 6 MiB`(100%), `7 / 6 MiB`(100% 클램프), `80×4`(취소 안내 유지), `29×5`, `4×5`(`bar_w == 0`), `0×0` 검증 + 공개 `run_with_spinner` 클로저 내부에서 카운터 설치 여부 1회 확인(`RCP03`).

### C5.4 `500k` `.def.gz` / `.gds.gz` 처리량 테스트 (`tests/gzip_io.rs`) & `die_map_perf` (FCP04)
- `tests/gzip_io.rs`에 `#[ignore = "release timing: cargo test --release --test gzip_io -- --ignored --nocapture"]` 테스트 1건 추가(`tests/common/gds_gen.rs` 미임포트 — 미사용 lint 방지):
  - **`.def.gz`**: 벤치의 `COMPONENTS` 형식으로 1,000열×500행(간격 1,000 DBU) 고유 `u{i}` `PLACED` **500,000개**, 격자를 포함하는 `DIEAREA`, `END COMPONENTS`·`END DESIGN`을 `create_maybe_gz`로 작성 → `load_def(path, None, PdkPreset::Sky130)` → **`components.len() == 500_000`** 단언(LEF 없는 DEF는 원점+라벨로 도형 1,000,001개를 생성하므로 컴포넌트 수를 센다).
  - **`.gds.gz`**: `gds21`으로 `GdsStruct::new("TOP")`에 68/20 레이어 닫힌 5점 `GdsBoundary` **500,000개**를 `GdsLibrary`에 넣고 `create_maybe_gz` + `lib.write(&mut out)` + `out.finish()`(`lib.save("a.gds.gz")`는 평문을 쓰므로 사용 금지!) → `load_gds(path, None, PdkPreset::Sky130)` → **`cells[top_cell].shapes.len() == 500_000`** 단언.
  - 생성·압축·`finish`·큰 생성 객체 해제·정리·단언은 모두 타이머 밖에 두고, 형식별 소요 시간과 `압축 파일 길이 / 1_048_576.0 / 초` MiB/s를 출력한다(벽시계 하드 `assert!` 없음).
- `src/phys/die_map.rs`는 수정하지 않고, 통합 게이트에서 `cargo test --release --locked --test die_map_perf -- --ignored --nocapture`를 실행해 중앙값을 기록한다.

---

## 3. Track C6 — `Cargo.toml` 패키징 정비 (RCP05)

- [Cargo.toml:11-20](file:///C:/Users/user/source/sililand/Cargo.toml#L11-L20)의 `exclude`에 `"docs/SPEC*.md"` 1줄을 추가한다(의존성·버전·`Cargo.lock` 불변; `docs/PLAN.md`·`docs/PHASE*.md`·`docs/REVIEW_*.md` 제외 유지, `docs/assets/` 유지).
- 통합 후 `git diff 7e91d03 -- Cargo.toml Cargo.lock`으로 `exclude` 1줄·`Cargo.lock` 0차이를 확인하고, `cargo package --locked --list`에서 `docs/SPEC*`·계획·검수 0개 및 `docs/assets/` 10개, `cargo package --locked`의 `.crate` 크기를 기록한다.

---

## 4. 독점 소유 파일 & 통합 순서

- **독점 소유 파일 (`feat/c-plus-io`, Wave 1 — 총 12개)**:
  - `src/io.rs`
  - `src/verilog/fast.rs`
  - `src/liberty.rs`
  - `src/phys/{def_lef,gds,oasis,spef}.rs`
  - `src/vcd/parser.rs`
  - `src/tui/loading.rs`
  - `src/main.rs` (`File`/`BufWriter` import 정리 + `export` 출력 2곳 + `104`행 주석 + `load_for_viewer` 표시 예상 바이트)
  - `Cargo.toml` (`exclude` 1줄만)
  - `tests/gzip_io.rs`
- **통합 순서**: `C4+C5+C6 → D2-core → D1` 병합 → Wave 2(`D2-wire + D3`, `README.md:151` 갱신 포함) → 통합 게이트 → ignored 2종 실측 → `cargo package --locked --list` 및 `cargo package --locked`.

---

## 5. 가드·과설계 감사 (Anti-Defensive Build)

### Added Guards
| Guard | 정상 도달 조건 | 사용자 결과 |
|---|---|---|
| `MaybeGzWriter::finish` 명시적 호출 | `export -o *.svg.gz` / `*.def.gz` 정상 종료 | gzip CRC/ISIZE 트레일러 기록·플러시 실패 시 경로 포함 오류 반환(별도 `Drop` 생략) |
| 기존 `*.oas.gz`·`*.def.gz`·동일 파일 사전 거부 유지 | 미지원 확장자 또는 주 입력과 같은 경로 지정 | 입력 읽기·파일 덮어쓰기 전에 종료 |
| `ReadCounterGuard` `Drop` 복원 | 워커 정상 종료, 오류, panic unwind, 중첩 범위 | 같은 스레드에서 이후 I/O로 카운터 누수 방지(`try_with` 생략) |
| `m.is_file()` + `try_reserve_exact` | 큰 평문 텍스트를 `read_to_string_maybe_gz`로 로드 | OOM 시 프로세스 중단 대신 기존 `io::Error` 반환(`FCP03`) |
| `threshold_bytes` / `expected_bytes` 분리 | Compare 중복 `--lib`, GDS/OASIS에 `--lef` 전달 | 4 MiB 진입 기준 유지하면서 표시 진행률 왜곡 해소(`FCP02`) |
| `read_bytes.min(total)` · `u128` · `w = width.min(area.width)` · `h >= 5` | 재독, 큰 입력, 좁은 창(4/29/80×4) | `100%` 초과·오버플로·언더플로 없이 4행에서도 취소 안내 유지 |
| `read_bytes == 0`일 때 기존 4행 카드 유지 | 첫 `read` 전 또는 추적 밖 테스트 로드 | 0% 막대 없이 기존 카드 유지(`1 B` 양수 입력의 0%와 구분) |
| `pub(crate)` `TrackedFile` / `CountingFile` 분리 | 외부 크레이트의 `MaybeGzFile` 패턴 매칭 | 공개 입력 API 호환성 100% 유지, `private_interfaces` 경고 0 |

### Left Out, and the result
- **파서 내부 취소 토큰·인덱싱(BVH/DieMap) 단계별 진행률**: 읽기 완료 후 인덱싱 중에는 `100%`와 경과 시간·스피너가 계속 움직이며, `Esc`/`q`/`Ctrl+C`로 화면을 복구하고 대기를 끝낸다.
- **`pnr`·`export`·`lab`·`flow`·`--watch` 스피너**: 기존처럼 기본/`schematic`/`layout` 최초 로드(`>= 4 MiB`, `--yosys` 꺼짐)에만 적용한다.
- **`src/phys/die_map.rs` 추가 수정**: 이미 벡터화되어 있어 `die_map_perf` 재확인만 수행한다.
- **이중 `.gz`(`out.svg.gz.gz`) 특수 처리**: `is_gz`는 마지막 `.gz` 1계층만 처리한다(`out.def.gz.gz`는 P&R에서도 SVG를 1회 압축).
- **자동화된 실제 TTY PTY 스피너 테스트**: `Screen` 트레잇과 `render_loading_card` 단위 테스트로 검증하고, 릴리스 전 로컬 터미널에서 1회 수동 확인한다.
- **`crates.io` 퍼블리시 · Homebrew tap · Scoop bucket · `winget` 매니페스트**: 별도 저장소/토큰 설정이 필요해 `cargo package --locked` 준비까지만 완료한다.

### For the Owner
- `crates.io` Trusted Publishing 또는 Homebrew tap(`BiteFoundry/homebrew-tap`) / Scoop bucket 저장소를 준비해 주시면 다음 릴리스에서 `.github/workflows/release.yml`에 바로 연결할 수 있습니다.

---

## 6. Codex 독립 검수 반영 추적표 (`docs/REVIEW_C_PLUS_IO.md`)

| ID | 반영 위치 | 핵심 해결 요약 |
|---|---|---|
| **FCP01** | §1 (C4.2), §4 | `src/main.rs` 미사용 `File`/`BufWriter` import 정리, `gzip_io` 압축본은 `sililand` + `fs::read` + `MultiGzDecoder` 비교, DEF `load_def` `title`·`components`·`nets` 일치 |
| **FCP02** | §2 (C5.2), §4 | 4 MiB 진입 `threshold_bytes`와 표시용 `expected_bytes` 분리(Compare `--lib` 2회, GDS/OASIS `--lef` 제외), "읽기 예상치" 표기 |
| **FCP03** | §2 (C5.1), §5 | 추적 평문 사전 할당을 `m.is_file()` + `try_reserve_exact`로 교체(OOM 시 `io::Error` 반환, `Gz`/비정규 파일 생략) |
| **FCP04** | §2 (C5.4) | `tests/gzip_io.rs` 내부 직접 생성(`gds_gen.rs` 미임포트), DEF `components.len()==500_000`, GDS `gds21` `lib.write` + `create_maybe_gz` `shapes.len()==500_000` |
| **FCP05** | 짝 계획서 §1–§3 | `tests/tui_lab.rs` 누락 행·Box `9` 분류 및 `svg.rs` 4개 튜플 구조체 필드 `pub(super)` 승격을 Phase D v2.0에 반영 |
| **FCP06** | Header, 짝 계획서 §4 | `alu_power_sta.svg` 필수 `-o` 추가 및 `README.md:151` 갱신을 D3 완료 조건·릴리스 선행 조건으로 고정 |
| **RCP01** | §1 | `*.SVG.GZ`/`*.DEF.GZ` 대소문자·`out.def.gz.gz`·`with_context(writing)`·`pnr::def_export::write_def` 선택적 스트리밍 명시 |
| **RCP02** | 짝 계획서 §3 (D2.3) | `main.rs` 공통 사전 검사·테마 변환·`create_maybe_gz` 단면 SVG 연동 확인 |
| **RCP03** | §0, §2 (C5.1, C5.3) | 스트림 7곳·문자열 13곳 정확 집계, `CountingFile` `pub(crate)`, `with` 내부 최소 차용, `let _guard`, `io.rs` 중첩/unwind 단위 테스트 + `run_with_spinner` 클로저 확인 |
| **RCP04** | §2 (C5.3) | `w = width.min(area.width)` 선행 클램프, 기존 `loading.rs` 테스트 8개 표기, `1 B`(0%)·`6 MiB - 1`(99%)·`29×5`·`4×5` 경계 테스트 추가 |
| **RCP05** | §3, Header | `Cargo.lock` 0차이, `cargo package --locked --list`(SPEC/계획/검수 0, 자산 10) 및 `.crate` 크기 확인, `0.7.0` 버전 인상 분리 |
