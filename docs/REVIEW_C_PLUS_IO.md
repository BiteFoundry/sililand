**판정은 수정 후 착수 권고입니다. 필수 수정 6건(FCP01–FCP06), 보완 권고 5건(RCP01–RCP05)입니다.**

# Phase C+ 입출력·로딩·패키징 계획 독립 검수

gzip 출력의 중첩 순서와 종료 처리는 타당하다. **진행률의 분자와 분모가 같은 입력을 세도록** 먼저 바로잡아야 한다. 정상적인 Compare에서도 게이트 파일을 열기 전에 100%가 될 수 있다. Wave 1의 파일 소유권은 그대로 유지할 수 있다. 각 브랜치가 단독으로 통과하려면 몇몇 편집 범위와 테스트를 명시해야 한다.

| 범위 | 필수 수정 | 보완 권고 |
|---|---|---|
| C4 출력과 기존 CLI 계약 | FCP01 | RCP01 |
| C5 읽기 바이트·텍스트 할당 | FCP02–03 | RCP03 |
| C5 로딩 카드·500k 실측 | FCP04 | RCP04 |
| Wave 1 독립 게이트·Wave 2 단면 연결 | FCP05 | RCP02 |
| C6 패키징·D3 README와 자산 | FCP06 | RCP05 |

## 검수 기준과 확인 범위

- `main 7e91d03`, `sililand 0.6.0` 기준이다. 작업 트리의 v1.0 [C+](PHASE_C_PLUS_IO_PLAN.md)와 [D](PHASE_D_LEARNING_V3_PLAN.md)를 각각 C, D로 표기한다. `git hash-object`로 얻은 Git blob 앞 8자는 각각 **`d3f3c1a5`, `b724df43`**다. 행 번호는 1부터 센다.
- `Cargo.toml:1–4,11–26,39–52`에서 Edition 2024, `unsafe_code = "forbid"`, 기존 backend와 개발 의존성을 확인했다. `Cargo.lock:800–808,853–868,2342–2362,2463–2474`와 로컬 레지스트리의 `flate2 1.1.11`, `gds21 0.2.0`, `sv-parser 0.13.5` 소스를 대조했다.
- `src/`의 추적 Rust 파일 89개에서 읽기·호출 경로를 검색하고 관련 소스, 테스트, `benches/sililand_bench.rs`, 패키징 스크립트를 읽었다. 소유 경로 전개, 카드·도형 수 계산, Git 목록 및 `node scripts/sync-version.mjs --check`를 확인했다. **정적 검수**로 진행했다. Cargo 빌드·테스트·패키징, TTY 조작과 처리량 측정은 실행하지 않았다. 아래 재현은 코드 경로와 계산에 근거하며 실행 게이트는 구현 후 항목이다.

## 필수 수정

### FCP01 · C4의 두 출력 교체에 import 정리와 DEF 재로드 비교를 포함한다

**근거** C:18–19,54–69,146, D:53. `src/main.rs:2–3,10,650–664,674–684`에서 `File`과 `BufWriter`를 쓰는 곳은 교체할 두 줄뿐이다. `tests/gzip_io.rs:79–94,407–441`의 `export_svg`는 CLI 성공 직후 파일을 UTF-8로 읽는다. C:19의 완료 조건은 DEF 재로드 **일치**이고 C:69는 성공만 검사한다.

**반례·재현** 소유표의 “출력 2곳 + 104행 주석만”을 지키면 `File`·`BufWriter`가 미사용이 되어 `-D warnings`에 걸린다. 기존 `export_svg`로 `out.svg.gz`를 계속 열면 두 번째 바이트 `0x8b`에서 UTF-8 해석이 실패해 매직과 해제 결과를 볼 수 없다. `load_def(...).unwrap()`만으로는 재로드된 설계명이나 배치·넷 차이를 발견할 수 없다. `PhysicalLayout` 전체에는 `PartialEq`도 없다(`src/phys/mod.rs:498–530`).

**수정** C와 D의 동일 소유표에 관련 import 정리를 포함한다. `write_all`을 쓰면 `std::io::Write`는 남긴다. `tests/gzip_io.rs:418–435`의 거부·기존 파일 보존 단언은 모두 유지한다. 평문 SVG에만 기존 헬퍼를 쓰고 압축 파일은 `sililand`로 생성 후 종료 상태, `fs::read`, `starts_with(&[0x1f, 0x8b])`, `MultiGzDecoder::new(bytes.as_slice())`의 `read_to_end` 순으로 검사한다. `std::io::Read`도 가져온다. 같은 입력·동일 seed로 P&R 평문과 압축 DEF도 바이트를 비교한다. 둘 다 `load_def(path, None, PdkPreset::Sky130)`로 읽어 `title`, `components`, `nets`를 대조하고 기존 `alu_top`과 비어 있지 않은 배치·넷 단언을 활용한다(`tests/cli_validation.rs:454–480`).

### FCP02 · 한 번 읽은 파일 크기와 여러 경로의 누적 읽기량을 구분한다

**근거** C:38,95–103,110–121,146,161,166. `src/main.rs:732–750,778–801,831–869,914–941,1128–1145`의 `input_bytes`는 명령행 경로별 metadata 길이를 더한다. 카운터는 현재 스레드에서 추적한 각 파일 핸들이 돌려준 바이트를 더한다. `BufReader<MultiGzDecoder<CountingFile>>` 순서는 맞다. 일반 파일 하나를 처음부터 EOF까지 한 번 읽으면 평문과 gzip 모두 파일 길이와 일치한다. 진행 중에는 파서가 소비하기 전의 선읽기도 포함된다.

**반례·재현**

| 정상 경로 | 현재 분모와 C5의 분자 | 보이는 결과 |
|---|---|---|
| 1 MiB RTL, 1 MiB `--compare`, 4 MiB `--lib`, 각각 단일 패스로 읽는 입력 | 분모 6 MiB. RTL과 Compare가 같은 lib를 각각 먼저 읽는다(`src/tui/mod.rs:123–131`, `src/liberty.rs:28–34`). 4+1+4+1 = 10 MiB | 두 번째 lib를 1 MiB 읽으면 이미 100%다. 게이트 본문은 전부 남았다 |
| `layout chip.gds --lef macros.lef`, 각각 4 MiB | 8 MiB를 더하지만 LEF는 DEF 분기에서만 연다. OASIS도 같다 | GDS를 다 읽고 인덱스를 만들어도 50%다 |
| `always`가 있는 `.v.gz`, 정의 없이 fast 진입 | `src/verilog/fast.rs:34–38`가 읽은 압축 접두부 + `src/verilog.rs:101–119`의 114행 전체 재독. 116행에서 원문 위치를 등록한다 | 모듈 롤백은 바이트를 되돌리지 않는다. 접두부만큼 일찍 100%가 될 수 있다 |
| 평문 `.v` 폴백 또는 `-D` | `parse_sv`가 직접 파일을 열며 `-D`는 fast도 건너뛴다. 이후 위치를 구할 때 `Sources::file`이 캐시 미스 시 다시 읽는다(`src/verilog.rs:309–329,348,554`) | 파싱 도중 값이 멈추거나 늦게 뛰며, fast와 위치용 읽기가 모두 잡히면 초과한다 |

`sv-parser/src/lib.rs:184–198`, `sv-parser-pp/src/preprocess.rs:137–165`에서 별도 `File::open`을 확인했다. include 파일도 CLI 합계에 없다. `read.min(total)`은 표시 상한만 지킨다. 읽기 후 인덱싱 중 100%가 유지되는 경우와 구분해야 한다.

**수정** 기존 4 MiB 진입 기준과 표시용 읽기 예상량을 구분한다. 스피너를 켤지는 지금처럼 명령행의 크기 합계로 정한다. 표시용 합계는 Compare 때 공유 lib를 두 번, LEF는 DEF일 때만 반영한다. 위 예시에서 게이트 본문을 열기 직전에는 9/10 MiB, GDS 읽기를 마쳤을 때는 4/4 MiB가 된다. C:146과 D:53의 `main.rs` 허용 범위에 해당 계산을 포함한다. 입력 재개방·디렉터리·include를 포함한 전체 비율은 **읽기 예상치**로 안내한다. 단일 파일 EOF 시험과 혼합 경로 시험을 나누고 중복 제거용 전역 경로표, 사전 압축 해제, 별도 디렉터리 순회는 두지 않는다. D1 소유인 `src/verilog.rs` 수정도 필요 없다.

### FCP03 · 큰 평문에서 예약 실패가 기존 I/O 오류로 돌아오게 한다

**근거** C:99. `src/io.rs:69–75`의 평문 경로인 [표준 라이브러리의 `fs::read_to_string`](https://doc.rust-lang.org/src/std/fs.rs.html#389-395)은 열린 핸들의 길이를 힌트로 삼고 `try_reserve_exact` 실패를 반환한다. `src/yosys.rs:188–191`과 `src/main.rs:330–333`은 여기에 입력 경로를 붙인다.

**반례·재현** 큰 평문 JSON이나 timing 보고서에서 첫 예약을 감당할 메모리가 부족하면 `String::with_capacity`는 기존 오류 반환 경로를 건너뛴다. [기본 할당 오류 처리](https://doc.rust-lang.org/std/alloc/fn.handle_alloc_error.html)는 프로세스를 중단할 수 있어 워커의 unwind와 터미널 복구도 기대할 수 없다. 또 `metadata().len()`은 `u64`이고 용량은 `usize`다. 디렉터리 엔트리 길이, FIFO의 보통 0인 길이, gzip 압축 길이는 읽을 문자열의 길이로 쓸 수 없다.

**수정** 추적 중인 평문은 같은 `File`의 metadata를 얻을 수 있고 `is_file()`인 경우에만 길이를 용량 힌트로 쓴다. `String::new()` 뒤 `try_reserve_exact(usize::try_from(m.len()).unwrap_or(usize::MAX))?`면 [기존 `io::Error` 변환](https://doc.rust-lang.org/std/io/struct.Error.html#impl-From%3CTryReserveError%3E-for-Error)을 유지할 수 있다. 길이를 모르면 예약을 생략하고 실제 읽기 결과를 따른다. `.gz`도 사전 할당을 생략한다. `TrackedFile::Plain` 안쪽의 파일을 참조하면 경로를 재개방할 필요가 없다. 디렉터리 거부 규칙이나 FIFO 크기 제한을 추가할 이유는 없다.

### FCP04 · 500k DEF에서는 컴포넌트, GDS에서는 사각형을 센다

**근거** C:21,123–126. `tests/common/gds_gen.rs:6–9,26–66,69–103`의 타일은 사각형 240개와 L자 20개다. `benches/sililand_bench.rs:357–379,452–475`는 이 GDS와 3,000개 배치 DEF를 로드한다. `tests/cross_section.rs:1242–1284`의 두 500k 생성 함수는 해당 테스트 바이너리의 비공개 함수다.

**반례·재현** `write_flat_gds`는 20×20×260 = 104,000개다. 단면 시험은 44×44×260 = 503,360개이고 그중 38,720개는 L자다. 해당 DEF는 `SPECIALNETS` 2,500개의 선·비아로 500,000개를 만든다. 반대로 `DIEAREA` 1개와 `PLACED` 500,000개만 있는 DEF를 LEF 없이 읽으면 컴포넌트마다 원점과 이름을 추가해 최상위 도형은 **1,000,001개**다(`src/phys/def_lef.rs:718–733,765–779`). 두 형식에 동일한 도형 수 단언을 적용하면 목표 입력이 실패한다.

**수정** `tests/gzip_io.rs` 안에서만 다음 두 입력을 만든다. 좌표는 예컨대 1,000열×500행, 간격 1,000 DBU, 한 변 500 DBU면 최대 좌표 999,500으로 `i32`에 들어간다.

| 시험 | 생성과 식별 | 측정 뒤 단언 |
|---|---|---|
| `.def.gz` | 벤치의 `COMPONENTS` 형식, 고유한 `u{i}`와 `PLACED` 500,000개, 격자를 포함하는 die, `END COMPONENTS`·`END DESIGN` | `load_def(path, None, PdkPreset::Sky130)` 결과의 `components.len() == 500_000` |
| `.gds.gz` | `GdsStruct::new("TOP")` 하나에 68/20 레이어의 닫힌 5점 `GdsBoundary`를 `GdsElement::GdsBoundary`로 500,000개 넣어 `GdsLibrary::new`의 `structs`에 등록 | `load_gds(path, None, PdkPreset::Sky130)` 결과의 `cells[top_cell].shapes.len() == 500_000`. 각 경계당 한 도형이다(`src/phys/gds.rs:360–388`) |

`gds21 0.2.0/src/lib.rs:432–445,568,780,846–856,942,975–984`와 `src/write.rs:13–29`를 확인했다. `save("a.gds.gz")`는 평문 GDS를 쓴다. C4의 `create_maybe_gz`로 연 후 `lib.write(&mut out)`과 `out.finish()`를 호출한다. 생성기·압축·종료·정리와 단언은 타이머 밖에 둔다. 큰 생성 객체는 로드 전에 해제한다. `load_def`·`load_gds`는 인덱스와 DieMap까지 포함한다(`src/phys/def_lef.rs:213–215,278–283`, `src/phys/gds.rs:54–56,194–198,234–236`). 형식별로 시간과 `압축 파일 길이 / 1,048,576 / 초`를 기록하면 MiB/s의 기준이 분명하다. 이 시험은 직접 로드하므로 스피너 카운터 검증은 별도다. `tests/common/gds_gen.rs`를 통째로 가져와 `tile_elems`만 쓰면 `write_array_gds`·`write_flat_gds`가 해당 테스트 크레이트에서 미사용으로 남는다. `gds21`을 직접 쓰면 공용 파일 편집이나 lint 예외가 필요 없다.

### FCP05 · Wave 1의 소유 파일은 분리되어도 짝 브랜치 두 곳에 독립 게이트 문제가 남는다

**근거** C:139–149, D:49–59,79–80,110–123,151–162. 양쪽 소유표의 중괄호를 전개해 비교했다. C4+C5 명칭에 C6도 포함된다.

| 브랜치 | 경로 수 | 기준점과 경계 |
|---|---:|---|
| `feat/c-plus-io` | 12 | 두 문서의 목록 일치. `src/lib.rs:2`에 `pub mod io`가 있다. `src/verilog/fast.rs`와 `src/vcd/parser.rs`를 소유한다 |
| `feat/d2-export-core` | 8 | 신규 4개와 등록·공용 코드 4개. `src/vcd/mod.rs`와 `src/export/mod.rs`에서 새 모듈을 등록한다. 테스트는 메모리 라이터만으로 가능하다 |
| `feat/d1-lab-10` | 13 | `src/verilog.rs`와 Lab·TUI·관련 테스트. `fast::try_parse_str`는 이미 존재한다(`src/verilog/fast.rs:41–43`) |

**반례·재현** 세 쌍의 교집합은 모두 공집합이고 합집합은 33개다. 그래도 D:121의 변경만 적용하면 `tests/tui_lab.rs:78–149,399–403,570–581`의 `lesson(9)`가 `panic!("no lesson {id}")`에 닿는다. 232행은 CLI `9`가 실패하길 기대한다. 피커가 7번 인덱스로 이동해도 291행은 5번 요약을, 317행은 `Some(5)`를 찾는다. 576행은 Lab 9에 HalfBlock을 기대하지만 D:79와 `src/tui/app/mod.rs:437–438`에 따르면 `TerminalCaps::default()`에서 Box다(`src/tui/mod.rs:334–343`, `src/render/mod.rs:209–214`).

D2-core에서 `pub(super) struct Num1(f64)`로 타입만 열면 형제 모듈이 `Num1(x)`를 구성할 수 없다. `Hex`, `TextPaint`, `Escaped`도 같다(`src/export/svg.rs:962,991,1050,1063`, [Rust 가시성 규칙](https://doc.rust-lang.org/reference/visibility-and-privacy.html)).

**수정** D1이 자체 헬퍼에 9·10을 추가하거나 새 레슨 두 개만 `load_lesson`에 위임한다. 미지원 CLI 숫자를 11로, 선택 행·요약을 인덱스 7로, Box 대상에 9를 추가한다. D2-core는 네 튜플 구조체와 생성에 쓰는 각 필드를 `pub(super)`로 맞춘다. 두 함수 `background`·`ink`는 함수 가시성만 조정한다. C+에서 D 소유 파일을 앞당겨 편집할 필요가 없다. 각 브랜치의 fmt·Clippy·테스트를 마친 뒤 C4+C5 → D2-core → D1 순서로 병합한다.

### FCP06 · D3 생성 명령에 필수 출력 경로를 넣어야 패키지에 자산 10개가 남는다

**근거** C:29,132–133,149, D:20–23,199–214. `src/main.rs:105–109`의 `output: PathBuf`는 기본값이 없는 필수 인자다. D:203의 `alu_power_sta.svg` 생성 명령에는 `-o`가 없다.

**반례·재현** 해당 명령을 그대로 실행하면 clap이 출력을 요구하며 종료한다. stdout에는 성공 시에도 `Exported ...` 요약만 나온다(`src/main.rs:674–684`). stdout을 SVG로 저장해도 D:200의 헤더 검사가 실패한다. C6의 제외 패턴만 확인해서는 누락을 잡지 못한다.

**수정** D3 생성기에서 저장소 루트를 기준으로 기존 명령에 `-o docs/assets/alu_power_sta.svg`를 붙이고 종료 상태를 확인한다. Wave 2에서 생성기 실행 → 기존 4개와 신규 6개의 헤더·링크 검사 → 통합 테스트와 패키지 목록 확인 순으로 둔다. C+ 병합 직후 `README.md:151`의 `Output is never compressed`는 실제 CLI와 반대다. README는 D3 소유로 유지하되 해당 문구 제거, 일반 SVG·`--mode pnr` DEF·단면 SVG의 gzip 예시, C5의 표시 기준 반영까지 D3 완료 조건에 넣는다. 통합 릴리스는 이 변경 뒤에 한다.

## 보완 권고

### RCP01 · C4에서 형식 판정과 마지막 압축 계층을 따로 검사한다

**근거** C:37,44–69,158–159,168. `Cargo.toml:26`과 `flate2 1.1.11/Cargo.toml:57–79`의 `rust_backend` 조합에서 `GzEncoder::new`와 `Compression::default()`를 사용할 수 있다. `tests/gzip_io.rs:11–12,48–52`도 같은 조합이다. `src/io.rs:26–50`과 `src/main.rs:500–564,642–685`를 대조한 결과는 다음과 같다.

| 출력·입력 | 판정과 확인할 결과 |
|---|---|
| `*.svg.gz`, `*.SVG.GZ` | 일반 회로·P&R·레이아웃 공통 SVG 경로. `is_gz`가 한 번 압축한다 |
| `*.def.gz`, `*.DEF.GZ` | Verilog·단일 Yosys JSON에 `--mode pnr`를 준 경우만 DEF 조기 반환 경로. 모드 누락은 `exporting to .def requires --mode pnr`, 레이아웃은 `DEF output (-o *.def)` 유지 |
| `*.oas.gz`, `*.OASIS.GZ` | `exporting to OASIS`로 사전 거부. 같은 이름 검사보다 먼저다 |
| `out.def.gz.gz` | 유효 확장자는 `gz`다. 다른 옵션이 유효하면 P&R에서도 SVG를 한 번 압축한다. `tests/gzip_io.rs:395–405`는 이중 압축 **입력** 시험이다 |
| `load.paths`와 같은 출력 | 경로 직접 일치 또는 양쪽 canonicalize 성공 후 일치하면 `names an input file`. `sub/../chip.gds.gz`도 보존한다. 이 검사의 대상은 명시한 주 입력이며 보조 인자나 별도 하드 링크 이름까지 비교하지 않는다 |

`GzEncoder<BufWriter<File>>`는 압축된 쓰기를 모은다. `flate2/src/gz/write.rs:112–150,171–189`에서 `flush`는 스트림을 끝내지 않는다. `finish`가 CRC·ISIZE 8바이트를 기록하고 버퍼를 돌려준다. `Drop`은 남은 인코더의 `try_finish` 오류를 버리며 [`BufWriter`](https://doc.rust-lang.org/std/io/struct.BufWriter.html)도 소멸 시 오류를 돌려줄 수 없다. C:56의 평문 `flush`와 gzip `enc.finish()?.flush()`를 유지한다. 생성·쓰기·종료마다 `with_context(writing)`을 붙이고 마지막 성공 뒤에만 stdout을 출력한다. 문제가 생기면 이미 생성한 파일 일부가 남을 수 있다.

`tests/cli_validation.rs:422–480,487–514,722–746,772–805`, `tests/tui_bc_analysis.rs:532–551,604–634`, `tests/s3_e2e.rs:323`, `tests/tui_waveform.rs:921–952`는 기존 플래그·거부 문구·평문 출력 또는 압축 입력을 검사한다. `tests/render_export.rs:346–438`은 메모리 SVG를 비교한다. 직접 충돌은 `tests/gzip_io.rs:437–439` 한 곳이다. `src/export/svg.rs:39–48`은 그대로 쓸 수 있다. DEF도 전체 문자열 생성을 줄이려면 이미 공개된 `pnr::def_export::write_def`에 `&mut out`을 넘길 수 있다(`src/pnr/mod.rs:3–4,18`, `src/pnr/def_export.rs:38–53`). 이 경우 `main.rs`의 `Write` import도 정리한다.

### RCP02 · D2-wire가 공통 사전 검사를 통과한 뒤 단면 SVG를 쓴다

**근거와 권고** C:66,149, D:57–59,173–181,193,236. 통합된 `main.rs`에서 `--vcd-time` 의존성, OASIS·동일 경로, 레이아웃·DEF·P&R별 기존 `reject`를 먼저 유지한다. 새 옵션 조합도 읽기 전에 검사한다. 669–673행의 theme 변환을 단면과 일반 SVG가 함께 쓰도록 앞당긴다. 단면은 레이아웃 1회 로드 → 지정한 레이어 검사·DRC 로드 → `chip_to_world`·슬라이스 → `create_maybe_gz` → `write_cross_section_svg(..., &mut out)` → `out.finish()` → 성공 출력 후 반환한다. `src/phys/cross_section.rs:151–173,288–313`에서 인덱스가 비어 있으면 전체를 정확히 순회한다. `src/phys/hier.rs:143–163`의 미지정 레이어와 빈 필터 차이도 보존한다.

같은 컷·테마·레이어·DRC의 `out.xsec.svg`와 `out.xsec.svg.gz`를 해제 후 비교하고 거부 시 기존 출력 보존을 확인한다. `src/tui/mod.rs:895–906`은 소문자화 후 `.svg.gz`를 감시에서 이미 제외한다. TUI `e`가 쓰는 `.xsec.svg`와 `.vcd`는 평문으로 유지한다.

### RCP03 · TLS는 파일을 열 때만 조회하고 이전 카운터는 워커 안에서 복원한다

**근거** C:12,38,75–108,121. `src/io.rs:11–24,52–85`의 공개 `MaybeGzFile::Plain(File)`·`Gz(Box<MultiGzDecoder<File>>)`, `open_maybe_gz`, `open_buf_maybe_gz`, `read_to_string_maybe_gz` 시그니처를 유지할 수 있다. 정의와 import를 제외한 호출식은 스트림 **7곳**, 문자열 **13곳**이다. C:38의 7+11을 파서 수로 환산하지 않는다.

| 읽기 경로 | `src/` 기준 호출 위치와 처리 |
|---|---|
| 직접 스트림 1곳 | `verilog/fast.rs:35–36` → `open_tracked`. 기존 `CHUNK` 64 KiB 버퍼 하나만 유지 |
| 버퍼 스트림 6곳 | `liberty.rs:31`, `phys/def_lef.rs:271`, `phys/gds.rs:129`, `phys/oasis.rs:71`, `phys/spef.rs:203`, `vcd/parser.rs:15` → `open_buf_tracked`. GDS:133과 OASIS:75의 `finish_gz`는 기존 리더를 EOF까지 비운다. OASIS:456–475의 C-BLOCK은 같은 스트림 내부의 해제다 |
| 문자열 13곳 | `main.rs:330`, `phys/def_lef.rs:50`, `phys/drc.rs:171`, `phys/pdk.rs:166`, `phys/techmap.rs:169`, `power/report_power.rs:57`, `power/saif.rs:23`, `sta/sdc.rs:428`, `sta/sdf.rs:220`, `sta/timing.rs:463`, `verilog.rs:114,311`, `yosys.rs:188`. CLI timing과 CTS는 한 번만 읽고 `StaBundle::load(None, ...)`로 넘긴다(`main.rs:326–339`). TOML과 TF/MAP도 택일한다(`phys/pdk.rs:165–181`) |
| 나머지 파일 접근 | `io.rs:55,71,74`가 기존 공용 진입점이다. `phys/flow.rs:883,947,994,1097`은 단계 디렉터리와 상태 JSON, `verilog.rs:270`은 소스 목록이다. `verilog/fast.rs:1056,1163,1170,1434`의 직접 읽기는 테스트 전용이다. 별도 `parse_sv` 읽기는 FCP02 참조 |

**권고** `READ_BYTES.with` 안에서는 `Option<Arc<_>>` 복제나 `cell.replace(Some(counter))`만 하고 차용을 끝낸다. 그 밖에서 파일 열기·디코더 초기화·`load()`를 실행한다. `Read::read`는 성공한 `n`만 `Relaxed`로 더하고 오류를 그대로 반환한다. 미설치 시 문자열 읽기는 기존 경로를 유지한다. 스트림에는 TLS 조회와 `Option` 분기가 남으므로 C:99의 “오버헤드 0”은 “미설치 시 원자적 덧셈 없음”으로 좁힌다. `TrackedFile`을 `pub(crate)`로 두면 변형에 들어가는 `CountingFile`도 같은 범위로 맞춘다([`private_interfaces`](https://doc.rust-lang.org/rustc/lints/listing/warn-by-default.html#private-interfaces)). 필드는 비공개로 충분하다.

`let _guard = ...`를 워커 안에 묶고 이전 값을 역순 복원한다. `let _ = ...`는 즉시 소멸한다. [`LocalKey::with`와 `try_with`](https://doc.rust-lang.org/std/thread/struct.LocalKey.html#method.try_with)는 TLS 소멸 중에 차이가 있다. 현재 워커의 스택 가드는 정상 반환·오류·unwind 모두 TLS 소멸에 앞서 해제되므로 `with`로 충분하다. `try_with`도 [`RefCell` 차용 충돌](https://doc.rust-lang.org/std/cell/struct.RefCell.html#method.borrow_mut)은 해결하지 않는다. 가드를 다른 스레드로 넘기거나 TLS 안에 저장하지 않는다.

`src/io.rs` 안에서 `None → A → B → A → None`을 정상·오류·내부 panic 경로로 검사하면 비공개 상태를 직접 확인할 수 있다. 각 구간에서 **새로 연** 파일로 A와 B의 증가량을 구분한다. 한 번에 하나씩 평문·gzip을 EOF까지 읽어 증가분을 파일 길이와 비교한다. `src/tui/loading.rs:286–305`의 가짜 워커는 `run_with_spinner`를 우회하므로 공개 진입점의 로드 클로저 안에서도 설치 여부를 한 번 확인한다.

### RCP04 · 카드의 목표 폭과 실제 폭을 구분하고 0바이트와 0%를 나눠 시험한다

**근거** C:20,105–121. `src/tui/loading.rs:46–75,155–186`의 공개 서명과 `Screen`·`drive`는 유지한다. 워커에 카운터 복제본을 넘기고 `TtyScreen::open`이 나머지를 받는다. `draw`에서 한 번 읽은 값으로 상태와 막대를 함께 계산한다. `loading.rs`의 기존 `#[test]`는 **8개**다(309,318,328,336,362,371,399,414행). 앞 7개는 빠른·느린 결과, 단절, panic, 취소, 키, 복구 시험이다. 직접 호출을 바꿀 곳은 `the_card_fits_any_area`의 425행이다. `tests/gzip_io.rs` 쪽이 기존 9개다.

**계산과 권고** `src/tui/loading.rs:210–228`처럼 `width` 계산 뒤 반드시 `w = width.min(area.width)`를 거쳐 중앙 좌표를 구한다. `⠋`와 `·`는 각각 UTF-8 3·2바이트이고 여기서는 한 칸씩이다. `Loading design`, 1.2초, 3/6 MiB의 상태는 47문자, 51바이트다. 일반적인 CLI 레이블에는 `chars().count()`가 맞고 전각 레이블까지 다룰 때는 이미 쓰는 `Line::width()`로 셀 폭을 구할 수 있다.

| 영역과 입력 | 폭·높이 및 기대 결과 |
|---|---|
| `80×24`, `top.json`, 읽기 0 | 기존 32×4. 6.0 MiB와 취소 안내 유지. `None`은 크기 생략, `Some(0)`은 0.0 MiB로 나눗셈 생략 |
| `80×4` / `80×5`, CLI 3/6 MiB | 폭 50. 높이 4는 상태·취소, 5는 가운데 막대 46칸 중 23칸 채움 |
| `80×5`, CLI 1 B / 6 MiB | 양수 입력이지만 정수 절사로 0%, 45칸 중 0칸. 첫 읽기 전의 4행 카드와 구분 |
| `80×5`, CLI 6 MiB 직전 / 정확히 6 / 7 MiB | 1바이트 전이면 99%, 45/46칸. MiB는 소수 한 자리 반올림으로 이미 6.0이다. 이후 둘은 6.0 / 6.0 MiB, 100%, 47/47칸 |
| `29×5` / `4×5` / `0×0`, CLI 3/6 MiB | 폭 29에서는 상태 우측이 잘리고 12/25칸이다. 폭 4는 `bar_w == 0`이라 양쪽 반복이 비어도 안전하다. 빈 영역은 그릴 셀이 없다 |

`h = 5.min(area.height)`에서 `h >= 5`일 때만 막대를 넣는다. `w`에 목표 폭 50을 그대로 쓰면 폭 29에서 `area.width - w`가 음수가 된다. 이 뺄셈이 먼저 넘치면 `saturating_sub(4)`로 복구되지 않는다. `29×5`와 `4×5`도 양수 진행률로 확인한다. `u128` 승격은 곱셈 전에 한다. 최대 `u64`의 100배도 `u128`에 들어가고 나눗셈은 절사한다. 별도 `filled` 상한은 필요 없다.

### RCP05 · C6의 제외 규칙과 버전 변경을 다른 시점에 검증한다

**근거와 권고** C:10,22,29,130–133, D:11,20,209–214. `Cargo.toml:11–20`에는 `include`가 없다. [Cargo의 제외 규칙](https://doc.rust-lang.org/cargo/reference/manifest.html#the-exclude-and-include-fields)에 현재 Git 목록을 대입했다. `"docs/SPEC*.md"` 한 줄은 의존성과 패키지 버전을 그대로 두므로 저장소의 `Cargo.lock` 변경은 필요 없다.

| HEAD 기준 경로 | 기존 → C6·D3 후 예상 |
|---|---|
| `docs/SPEC.md`, `docs/SPEC_LEARNING_V2.md` | 포함 → 제외. Git blob은 22,849 + 22,379 = 45,228 B다. 아카이브 압축 후 차이는 별도 측정한다 |
| `docs/PLAN.md`, `docs/PHASE*.md`, `docs/REVIEW_*.md` | 기존 1·23·24개 모두 제외 유지. 이번 계획과 검수 파일명도 해당 패턴에 든다 |
| `docs/assets/` | 기존 SVG 4개 76,780 B 유지. `.gitignore:5–6`의 예외가 새 SVG 5개에도 적용되며 PNG 1개도 제외되지 않는다. D3 후 10개 예상 |

`scripts/sync-version.mjs:15–25,40–69,75–101`은 `[package]`의 버전과 루트·플랫폼 npm 매니페스트를 비교한다. 읽기 전용 `--check` 결과는 `[sync-version] all package versions are 0.6.0`이었다. 구현 통합 시 `git diff 7e91d03 -- Cargo.toml Cargo.lock`로 exclude 한 줄과 lock 차이 0을 확인한다. 별도의 0.7.0 버전 인상에는 `Cargo.lock:2342–2344`의 루트 버전과 npm 버전도 함께 바뀐다.

통합 후 `cargo package --locked --list`에서 SPEC·계획·검수 0개와 자산 10개를 확인하고 `cargo package --locked`로 생성한 `.crate` 크기를 D:209 목표와 대조한다. `README.md:26,30`의 기존 링크와 새 링크도 함께 확인한다. 패키징 성공만으로 목록을 대신할 수 없다.

## 가드·과설계 감사표

### Added Guards

| 검사·상태·폴백 | 정상 도달 조건 | 판단과 사용자 결과 |
|---|---|---|
| `is_gz` 1계층·불투명 `MaybeGzWriter`·`finish` | CLI의 평문 또는 압축 저장 | 유지. CRC·최종 버퍼 오류에 경로가 붙고 실패 시 성공 메시지가 나오지 않는다. 별도 Drop 구현은 생략 |
| OASIS·DEF·플래그 조합·동일 경로 거부 | 미지원 출력, 입력에 덮어쓰기 | 기존 검사와 순서를 유지한다. 거부하면 파일 내용이 보존된다 |
| `TrackedFile`·`CountingFile`과 카운터 유무 | 기존 외부 패턴 매칭, 뷰어·직접 로더 호출 | 내부형만 분리한다. 공개 입력 API와 64 KiB 버퍼를 유지하며 미설치 시 원자 연산을 생략한다 |
| TLS 가드·이전 값 복원 | 워커 반환, 오류, unwind, 중첩 범위 | 유지. 앞 카운터가 이어진다. TLS 파괴 중 실행을 가정한 별도 상태·재시도는 제외 |
| 평문 사전 예약 | 대형 텍스트를 한 문자열로 읽음 | FCP03 적용. 예약 실패가 입력 경로가 있는 오류로 돌아온다. 고정 크기 제한 없음 |
| 4 MiB·양쪽 TTY·150 ms·100 ms | 작은 파일, 리다이렉트, 빠른 완료, 긴 로딩 | 기존 진입·유예·갱신 유지. 새 시간 제한 없음 |
| `None`·0 합계·첫 읽기 전 4행 | 공개 호출의 크기 미지정, 시작 직후, 추적 밖 읽기 | 유지. 기존 스피너와 취소 안내가 뜬다. 분모 0에서 나누지 않는다 |
| `min(total)`·`u128`·실제 폭·높이 | 재독, 큰 입력, 창 크기 조절 | 유지. 표시가 100%를 넘지 않고 4행에서는 취소 안내가 남는다. 별도 0칸 거부, 이중 클램프는 제외 |
| 500k `#[ignore]`·건수 단언 | 릴리스 처리량 확인 | 형식별 수량과 소요 시간을 기록한다. 새 CPU 시간 상한은 두지 않는다 |
| SPEC 패턴·자산 목록 확인 | 통합 아카이브 생성 | 한 줄만 추가한다. README용 자산은 남긴다 |

### Left Out과 결과

- 스피너는 기본·`schematic`의 회로/자동 레이아웃과 `layout`의 최초 로드에서 `--yosys`가 꺼지고 직접 지정한 경로의 합이 **4,194,304 B 이상**일 때 워커를 쓴다. 4,194,303 B는 동기다. 압축 입력은 압축 크기 기준이다. 워커 시작 뒤 stdin과 stdout이 모두 TTY이고 150 ms 안에 끝나지 않아야 화면이 열리며 갱신 간격은 100 ms다(`src/main.rs:719–750,778–805,831–855,914–942`, `src/tui/loading.rs:24–57,76–104`).
- `input_bytes`는 metadata 실패를 0으로 세고 [심볼릭 링크의 대상](https://doc.rust-lang.org/std/fs/fn.metadata.html)을 따른다. 명시한 디렉터리의 길이에는 내부 소스 합이 빠진다. `collect_sources`는 별도로 디렉터리를 펼치고 평문 쌍을 우선한다. 하위 디렉터리 링크로 재귀하지 않으며 확장자가 맞는 파일 링크는 파일로 열 수 있다(`src/verilog.rs:249–289`). 디렉터리만으로 문턱을 넘지 못하면 기존 동기 경로에 남는다.
- `pnr`·`export`·`lab`·`flow`와 watch 재로드에는 새 스피너를 넣지 않는다(`src/main.rs:484–703,969–982`, `src/tui/mod.rs:236–247`). 읽기 후 인덱싱 중에는 스피너와 시간이 계속 움직인다. 취소 키는 화면을 복구하고 대기를 끝낸다. `LoadOutcome::Cancelled`는 워커를 분리하므로 라이브러리 호출에서는 워커가 계속 실행될 수 있다. 파서 취소 토큰과 PTY 의존성은 생략하고 릴리스 전에 실제 터미널에서 취소·복구를 한 번 확인한다.
- 임시 파일·원자적 교체·락·재시도는 추가하지 않는다. 실패한 로컬 출력은 재실행한다. 확장자는 마지막 `.gz` 한 겹만 처리한다. 배포 계정·외부 패키지 관리자는 C6 범위 밖이다.
- `src/phys/die_map.rs:244–254,277–288`의 `tint_all`과 두 렌더러를 그대로 둔다. `tests/die_map_perf.rs:285–312,334–338`의 기존 release 시험은 1500×900, 예열 3회, 15회 중앙값, `fresh < 8.0` 단언을 유지한다. C:167의 수치는 계획서의 과거 값이다.

### 구현 후 확인 순서

C:5–8의 제품 코드 추정은 C4 30줄, C5 85줄, C6 1줄이다. C4·C5의 배선 포함 중단선은 각각 90·255줄이다. 이번 검수에서 제품과 테스트 변경은 각각 0줄이다.

1. 각 Wave 1 브랜치에서 `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`를 독립 확인한다.
2. 병합 후 D2-wire·D3를 연결하고 단면 gzip과 자산을 확인한다. 위 세 검사와 `cargo bench --locked --no-run`, `cargo build --release --locked`를 통합 기준에서 확인한다.
3. `cargo test --release --locked --test gzip_io -- --ignored --nocapture`와 `cargo test --release --locked --test die_map_perf -- --ignored --nocapture`를 따로 실행해 형식별 수치와 프레임 중앙값을 기록한다. 마지막으로 RCP05의 목록과 아카이브를 확인한다.
