# `sililand` Phase B 상세 구현 계획서 (v2.0): 물리·전력·클럭 직관 분석 + 투명 `.gz`

```text
Goal: Phase C와 병렬로 B1(투명 .gz 스트리밍 로더) · B2(배선 혼잡도 & 토글/전력 히트맵) · B3(CTS 클럭 스큐 시각화)를 구현해, "왜 칩이 막히고 뜨겁고 늦는가"를 시각화하고 실무 압축 파일을 바로 열 수 있게 한다.
Size (Core + 배선 기준 — 테스트·픽스처·순수 이동 별도 집계, RB06):
  - B1 (.gz): 목표 Core 120 + 배선 110 (3x 중단선 360줄; 1.5x 초과 시 중복 경로 축소)
  - B2 (Congestion + Activity/SAIF/Power): 목표 Core 780 + 배선 180 (3x 중단선 2,340줄; 기존 링크·계층 연산 재사용)
  - B3 (CTS Skew): 목표 Core 340 + 배선 110 (3x 중단선 1,020줄; timing.rs·overlay.rs 공유)
  - Wave 2 (BC-TUI 통합 배선): ~320줄 (신규 제품 줄을 원인 트랙에 1회씩만 귀속, 별도 3x 미적용)
Don't:
  - 신규 Cargo 의존성 추가 금지 (이미 포함된 flate2 1.1.11 rust_backend/miniz_oxide 재사용)
  - unsafe 코드 금지 ([lints.rust] unsafe_code = "forbid")
  - 기존 공개 구조체(TimingPath, TimingReport, StaBundle, CellMeta, CellLibrary, Instance, Module, Design, ViewerOptions, LabGuide, DieMap)의 외부 공개 필드·생성 계약 파괴 금지 (App의 기존 비공개 필드 추가만 허용)
  - 기존 키바인딩 변경 금지 (신규 3키: C, A, Y)
  - Wave 1에서 타 트랙 독점 파일 편집 금지
Done when:
  - Wave 0 + Wave 1 각 브랜치 독립 게이트 통과 + Wave 1→2 병합 + Wave 2 통합 후 fmt / clippy(-D warnings) / cargo test --locked / cargo bench --locked --no-run / cargo build --release --locked 전수 통과
  - .gz 전 포맷 스트리밍·EOF 트레일러·오류 회귀 테스트 + 500k .def.gz/.gds.gz 실측
  - Congestion(500k 평탄 + 대배열) / VCD·Sandbox·SAIF·report_power / CTS Skew 단위·통합 테스트 및 release 실측
  - 기준 커밋 dfaf22e 대비 Cargo.toml / Cargo.lock 무변경, 정적 Linux musl 호환 유지
Objections: 본 문서 §6(Added Guards / Left Out) 및 §8(Codex 검수 반영 추적표 FB01–FB24, RB01–RB06) 참조
```

- **문서 버전**: **v2.0** (Codex `gpt-6.3-astra` `xhigh` 독립 검수 필수 24건 + 보완 6건 전건 반영 완료)
- **독립 검수 보고서**: [docs/REVIEW_B_ANALYSIS.md](file:///C:/Users/user/source/sililand/docs/REVIEW_B_ANALYSIS.md)
- **짝 계획서 (병렬 진행)**: [docs/PHASE_C_HYGIENE_PLAN.md](file:///C:/Users/user/source/sililand/docs/PHASE_C_HYGIENE_PLAN.md)
- **기준 커밋**: `main` `dfaf22e` (`v0.5.0`, Rust Edition 2024, `flate2 = { version = "1", default-features = false, features = ["rust_backend"] }`)

---

## 1. 고정 교차 계약 (Frozen Cross-Phase Contracts)

Wave 0 → Wave 1 → Merge → Wave 2 파일 소유권은 [docs/PHASE_C_HYGIENE_PLAN.md §1](file:///C:/Users/user/source/sililand/docs/PHASE_C_HYGIENE_PLAN.md)을 따른다.

### 1.1 공개 API 호환 범위 & 진입점 (FB02)
- **외부 공개 필드·리터럴·시그니처 100% 보존**: `TimingPath`, `TimingReport`, `StaBundle`, `CellMeta`, `CellLibrary`, `Instance`, `Module`, `Design`, `ViewerOptions`, `LabGuide`, `DieMap` 및 `App::new`·`with_surface`·`new_layout`·`layout_with_surface`·`apply_options`·`set_sta`, 공개 `run*` 5개 시그니처를 변경하지 않는다.
- **전력/활동 단일 타입**: 별도 `PowerReport`는 두지 않고 `--saif`와 `--power` 모두 **`ActivityMap`** 으로 파싱해 각각 별도 슬롯에 저장한다(`App::set_activity`는 해당 `ActivitySource` 슬롯만 교체).
- **실제 전달 진입점 (`src/tui/mod.rs`)**: `main`은 `App`을 소유하지 않으므로, schematic·layout 두 생성 경로에 `ActivityMap`(SAIF/Power)·`CtsReport`·선행 감지된 `TerminalCaps`를 받는 확장 진입점을 추가한다(기존 공개 `run*`는 빈 분석값으로 내부 본문에 위임).
  - 초기화 순서: `App::blank` → `apply_options` → 양쪽 `SimMetadata` → `set_cts_report` / `set_activity` → `run_app`.
  - `set_sta` 교체 시 이전 `cts`를 해제하고 같은 입력에서 파싱한 `CtsReport`만 다시 연결한다.

### 1.2 `LayerId` 및 비충돌 `z_order` 계약 (FB01 · FB04 · RB03)
- **Wave 0 (`src/scene.rs`)**:
  - `pub const PHYS_CONGESTION: LayerId = LayerId(21);`
  - `pub const ACTIVITY_POWER: LayerId = LayerId(22);`
  - `pub const CLOCK_SKEW: LayerId = LayerId(23);`
  - `LayerId::is_overlay()` → `matches!(self.0, 5..=9 | 20..=23)`.
- **`z_order` 충돌 방지 (`cone = 910`, 고`z` 기본층 `5000` 대응)**:
  - **물리 레이아웃**: `base = scene.max_base_z()` 기준 `saturating_add` — `PHYS_CONGESTION (+5)`, `PARASITIC_RC (+10)`, `ACTIVITY_POWER (+12)`, `CLOCK_TREE (+20)`, `CLOCK_SKEW (+25)`, `TIMING_PATH (+30)`, `DRC_MARKERS (+40)` (기존 `tests/sta_overlay.rs`, `tests/scene_v1_order.rs`, `tests/spef_integration.rs` 단언 보존).
  - **스키매틱**: `LOGIC_CONE (910)`, `CLOCK_SKEW (915)`, `WAVEFORM (920)`처럼 겹치지 않게 간격을 둔다(`tests/logic_cone.rs` 보존).
- **시각적 계층 분리 (`RB03`)**: `C`는 약한 반투명 채움, `A`는 윤곽·상위 배지, `Y`는 선과 `MIN`/`MAX` 극값 라벨로 구분해 `D`/`w`/`T`/`V`와 겹쳐도 가독성을 유지한다. 라벨은 `Overlay` 등급 사용, 미니맵은 기존 윤곽·기본 개요 유지, SVG는 보이는 그룹만 출력(Plotter 해칭/절단 제외 확인).

### 1.3 CLI 옵션 · 검증 매트릭스 (FB05)
- `--saif <FILE>` 및 `--power <FILE>` 2건만 추가. **어떤 입력 파일도 열기 전에** `given()` + 기존 `reject` 체인으로 검사해, 거부 시 새 파일 미생성 및 기존 출력 파일 바이트 보존을 보장한다.

| 호출 | `--saif` / `--power` | 함께 유지할 규칙 |
|---|---|---|
| 기본·`schematic` RTL/단일 JSON, Compare | 둘 다 허용 | `--vcd` 공존, `--watch`는 RTL·include만 감시 |
| 기본·`schematic` 단일 물리 파일 | 둘 다 허용 | 현행 `--watch`·`--compare`·`--vcd` 거부 |
| `layout` 단독 / `--rtl` Split | 둘 다 허용 | `--vcd`만 RTL 필요(두 옵션을 `rtl.given()`에 넣지 않음) |
| `export` 스키매틱 / 자동 판별 물리 SVG | 둘 다 허용 | 물리 `--vcd` 거부, `--vcd-time`의 `--vcd` 의존, `--layers` 유지 |
| `export --mode pnr` SVG / DEF | 둘 다 거부 | SVG는 mode, DEF는 출력 형식 사유 표시; OASIS·원본 보호 유지 |
| `pnr`·`flow`·`lab` | 미등록 | 전역 플래그 금지 |

- CLI `export`에서 `--saif`·`--power`가 주어지면 `write_svg` 전 실제 투영(둘 다 주면 `Power` 우선). **`C`·`Y`는 CLI `export`에서 기본 OFF**(TUI `e`로 켠 상태만 내보냄).

### 1.4 단축키 · Command Palette · `Modal::Help` (FB03 · RB01 · RC02)
- **신규 전역 단축키 (모두 비어 있음 확인)**: `C`(보이는 Layout 혼잡도), `A`(활동/전력 순환 토글), `Y`(CTS 클럭 스큐).
- **Command Palette (38 → 41개)**: `src/tui/palette.rs`의 **Analysis 그룹 `PG` 앞**에 삽입해 (1) `power`·`activity`·`saif`·`cts`·`skew`·`congestion` 검색이 최상위로 잡히고 (2) `tests/a3_palette_lab.rs`의 Lab 5 빈 검색 마지막 항목(`Step Sandbox Clock`)이 그대로 유지되게 한다! `c/C` 동시 가용 시 대소문자 정확 일치 우선.
- **`Modal::Help` (`g` 바로 앞에 3행 삽입)**:
  - 일반/Lab 본문: `48/49` → **`51/52`행** (`S` = 26, 팔레트 = 27, `C/A/Y` = 28–30, `g` = 31 = `S+5`, `B/F` = 33, `Search` = 51/52).
  - `last_y - first_y`: **`50 / 51`**, 테두리 포함 높이: **`53 / 54`**. `24`행 `End` 시 본문 `30–51` / `31–52`로 `B/F`·`P`·`Search` 가시성 보존!
  - Wave 2에서 50행 높이를 쓰는 기존 테스트 **6개 파일 전수** 갱신: `tests/tui_lab.rs:604,612,614,635,639`, `tests/tui_labels.rs:130,143`, `tests/tui_sta.rs:583–596`, `tests/tui_drc.rs:476–492` (`0..50` 추출 포함), `tests/tui_spef_rc.rs:506–517`, `tests/synopsys_tui.rs:265,469–491` (공용 Harness는 해당 테스트에서만 리사이즈).

---

## 2. Track B1 — 투명 `.gz` 스트리밍 로더 (Wave 1, 신규 의존성 0건)

### 2.1 공용 헬퍼 (`src/io.rs`, FB06 · FB07)
- `flate2::read::MultiGzDecoder` 사용(`rust_backend`/`miniz_oxide` 0.9.1, 추가 feature 불필요 확인).
```rust
pub enum MaybeGzFile {
    Plain(File),
    Gz(Box<MultiGzDecoder<File>>),
}
impl Read for MaybeGzFile { ... }

pub fn is_gz(path: &Path) -> bool; // 마지막 확장자만 ASCII 대소문자 무시 "gz"
pub fn strip_gz(path: &Path) -> Cow<'_, Path>; // 단일 말미 .gz만 제거 (with_extension(""))
pub fn effective_extension(path: &Path) -> Option<&str>; // is_gz면 원본에서 빌린 path.file_stem().map(Path::new)의 확장자 반환 (E0515 방지!)
pub fn open_maybe_gz(path: &Path) -> io::Result<MaybeGzFile>;
pub fn open_buf_maybe_gz(path: &Path) -> io::Result<BufReader<MaybeGzFile>>;
pub fn read_to_string_maybe_gz(path: &Path) -> io::Result<String>;
/// 성공한 압축 입력만 남은 트레일러(CRC/ISIZE/후속 깨진 멤버)를 EOF까지 소비·검증한다.
pub fn finish_gz<R: Read>(mut reader: R, compressed: bool) -> io::Result<()>;
```
- **경로 한 겹 규칙 (`FB07`)**:
  - `dir.gz/a.b.DEF.GZ` → 유효 확장자 `DEF` (오류는 실제 `.GZ` 경로 표기).
  - `d.v/foo.gz` → 유효 확장자 없음(압축 입력), `.gz` → 숨김 파일(비압축).
  - `foo.def.gz.gz`, `foo.def.gz.tmp` → 자동 DEF 판별 제외(이중 압축 미지원).
  - DEF에서 `DESIGN` 생략 시 제목은 `strip_gz(path)`의 stem 사용.
  - **신규 출력 보호**: `export -o`에서 `*.oas.gz`, `*.oasis.gz`, `*.def.gz`(기존 `.def` P&R 규칙 적용), 그리고 입력과 같은 경로(`export chip.gds.gz -o chip.gds.gz`)는 **입력 I/O 전에 거부**한다. `out.svg.gz`는 평문 SVG로 쓰임을 README에 명시.

### 2.2 로더별 적용 & EOF 트레일러 검증 (FB06 · FB08 · FB09)
- **조기 반환 바이너리 로더 (EOF 검증 필수, `FB06`)**:
  - `src/phys/gds.rs:129` (`ENDLIB` 반환), `src/phys/oasis.rs:71` (`END` 반환): 파일 로더가 `BufReader`를 소유하고 파서에 `&mut reader`를 넘긴 뒤, **성공한 압축 입력**에 `finish_gz(&mut reader, is_gz(path))`로 `io::copy(&mut reader, &mut io::sink())?`를 실행해 마지막 CRC/ISIZE·절단·후속 쓰레기 멤버를 잡아낸다(모든 오류에 원래 경로 첨부; 평문 재시도·재개방 금지).
- **기존 EOF 도달 스트리밍 로더 (중복 루프 없음)**:
  - `src/phys/def_lef.rs:270`, `src/phys/spef.rs:204`, `src/liberty.rs:31`, `src/vcd/parser.rs:16` → `open_buf_maybe_gz`.
  - `src/verilog/fast.rs:34` → **Wave 1→2 통합 단계에서 1회만** `File::open` → `crate::io::open_maybe_gz` (64 KiB `BufReader` 유지).
- **전체 문자열 로더 (해제 문자열 1벌 메모리 명시)**:
  - `src/phys/{def_lef.rs:50,drc.rs:171,pdk.rs:167,techmap.rs:170}`, `src/sta/{sdc.rs:428,sdf.rs:220,timing.rs:442}`, `src/yosys.rs:189`, `src/verilog.rs:97,276` → `read_to_string_maybe_gz`.
- **압축 Verilog 진단 & 매크로 (`FB08`)**:
  - `src/verilog.rs:97` `sv-parser` 폴백에서 `is_gz(path)`이면 본문을 읽어 **`sources.insert_str(&path, &src)`를 먼저 호출**한 뒤 `sv_parser::parse_sv_str(&src, &path, &defines, &opts.include_dirs, false, false)`에 **실제 `.gz` 경로**를 넘긴다(`strip_gz` 금지 — `Sources::file`의 디스크 재열기 오류 방지!).
  - 반환된 `file_defines`를 다음 파일로 전파, fast 실패 시 `truncate(start)`, 문자열 재시도의 압축 해제 오류는 전파.
  - 디렉터리 스캔(`src/verilog.rs:248`)에 `.v.gz`/`.sv.gz`/`.vg.gz` 포함하되 **같은 디렉터리에 평문·압축 동명 쌍(`a.sv` + `a.sv.gz`)** 이 있으면 진단에 두 경로를 남기고 평문 우선으로 1개만 선택.
- **Flow & 감시 (`FB09`)**:
  - `src/phys/flow.rs`: 산출물 감시, `DEFS` 4개 슬롯 이름 비교 및 앞 슬롯 재탐색(`dir.join`), 최신 GDS/OAS 선택, `load_stage`에 동일한 한 겹 판별 적용(경로·mtime·크기·오류 캐시는 실제 파일 기준, `.tmp` 제외, 평문·압축 동시 게시 시 최신 mtime 우선).
  - 외부 도구(`--yosys`, LibreLane `run.tcl`/`config.json`)에 넘기는 입력 파일은 자동 `.gz` 허용으로 바꾸지 않는다.
  - `src/tui/mod.rs:135` (`.json.gz` Yosys 판별) 및 `src/tui/mod.rs:795–832` (`.svg.gz` 제외)는 Wave 2에서 연결.
- **테스트 (`tests/gzip_io.rs`, `RB02`)**: 내용과 출처 경로를 분리해 `.def`, `.lef`, `.gds`, `.gds2`, `.gdsii`, `.oas`, `.oasis`, `.spef`, `.vcd`, `.lib`, `.sdf`, `.sdc`, `.rpt`, `.rve`, `.v`, `.sv`, `.vg`, `.json`, `.tf`, `.map`, `.toml` 전수 동등성 + multi-member(레코드/토큰 경계 절단 포함) + 0바이트/짧은 헤더/평문 개명/CRC 변조/ENDLIB 뒤 1바이트 절단/후속 쓰레기 + 동명 쌍 진단 + 양방향 매크로 전파 + 출력 보호(`-o *.oas.gz`, `*.def.gz`, 동일 파일).

---

## 3. Track B2-core — 배선 혼잡도 & 토글/전력 엔진 (Wave 1)

### 3.1 GCell 금속 상대 밀도(혼잡도) (`src/phys/congestion.rs`, FB10 · FB11 · FB12)
```rust
pub const CONGESTION_MAX_DIM: u16 = 128; // 최대 128×128×8 B = 128 KiB (4×u16)

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GCell {
    pub h_pct: u16,         // 수평 밀도 (중앙값=100, 표시 포화 999)
    pub v_pct: u16,         // 수직 밀도 (중앙값=100, 표시 포화 999)
    pub peak_util_pct: u16, // max(h, v) / median * 100 (표시 포화 999)
    pub shape_count: u16,   // 포화 카운트 (saturating_add)
}

#[derive(Debug, Clone)]
pub struct CongestionMap {
    pub bounds: Aabb, // 월드 좌표 (+Y down)
    pub width: u16,
    pub height: u16,
    pub cells: Vec<GCell>,
    pub max_util_pct: u32,           // 포화 전 실제 최대치
    pub above_median_cells: usize,   // > 100% 칸 수 (반올림·999 제한 전 결정)
    pub hotspots: Vec<(u16, u16, u32)>, // 상위 5개 (gx, gy, util_pct), 동률 시 (gy, gx) 순
    pub contributed_shapes: u64,
}
```
- **정직한 집계 대상 (`FB10`)**: 현재 **보이는** `StackRole::Metal` 층의 양의 면적 `Rect`·`Polygon`만 집계(`guide`/`blockage`/`Well`/`Feol`/`Mask`/`Cut`/`Label`/점 `Via` 제외). DEF는 이스케이프 해제 후 **정확 일치** `VDD`/`VSS`/`VPWR`/`VGND`만 제외(`VDD_OK` 및 `SPECIALNETS` 전체를 버리지 않음!). GDS/OAS는 이름 없는 금속, DEF는 핀·덮개가 포함되므로 Inspector에 고정 문구로 **“relative metal density”** 와 집계 범위를 명시한다(실제 트랙 용량을 뜻하는 `overflow` 문구 및 `50%` 대안 제거).
- **좌표·회전·`AREF` (`FB11`)**: `cells[top_cell]`의 실제 도형과 참조를 모두 처리. `world_aabb_to_chip` → `invert(parent)` → `array_range` + 부모 축 격자 스텝 평행 이동 + `inst.then(parent)` (후보와 실제 겹침 재확인). H/V 방향은 칸별 잘린 폭이 아니라 **배치된 전체 선분** 기준. 비직교 `Rect`는 네 꼭짓점을 변환해 `Polygon`과 같은 근사 적용(한 축 경계 접촉=0). 대배열은 모든 도형×모든 칸을 순회하지 않고 `DieMap`의 요약 스플랫 전략을 재사용하거나 겹치는 칸 범위만 방문(`RB05`).
- **누적·정규화 (`FB12`)**: 긴 변 `128`, 짧은 변 `1` 비례 격자. H/V 교차 길이는 **`f64`**, 개수는 넓은 `u32`로 누적한다. `d = max(Σlen_h / cell_w, Σlen_v / cell_h)`를 양수 `d`의 **중앙값 하나**(짝수는 가운데 두 값 평균)로 나눈다. 무효 bounds·기여 0건은 `None`/빈 결과, 동일 부하 한 칸은 `100%`·초과 `0`건, `[1, 1, 2]`는 `100/100/200%`·초과 `1`건.
- **오버레이**: `LayerId::PHYS_CONGESTION (21)`에 약한 반투명 채움 방출(`15%` 아래도 옅게 그림; `z = base.saturating_add(5)`).

### 3.2 스위칭 활동 & 전력 (`src/power/`, FB13 · FB14 · FB15 · FB16 · FB17)
```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivitySource {
    ReportPower,
    Saif,
    Vcd,
}

#[derive(Debug, Clone, Default)]
pub struct PowerSummary {
    pub internal_w: Option<f64>,
    pub switching_w: Option<f64>,
    pub leakage_w: Option<f64>,
    pub total_w: Option<f64>,
}

#[derive(Debug, Clone, Default)]
pub struct ActivityMap {
    pub source: Option<ActivitySource>,
    /// VCD 전용: `VcdData.series` 인덱스 1:1 (별칭 중복 집계 방지! FB13)
    pub series_toggles: Vec<u64>,
    /// SAIF 전용: 정규화 계층 넷명 -> 명시적 TC (누락 시 미삽입!)
    pub net_toggles: HashMap<SmolStr, u64>,
    /// SAIF 전용: T0+T1+TX > 0일 때 T1 / (T0+T1+TX) (TZ 제외 명시)
    pub net_duty: HashMap<SmolStr, f32>,
    /// SAIF 독립 글리치/IG
    pub net_ig: HashMap<SmolStr, u64>,
    /// report_power 전용: 계층 인스턴스/모듈명 -> 전력 (W 통일)
    pub cell_power_w: HashMap<SmolStr, f64>,
    pub summary: PowerSummary,
    pub duration_label: Option<SmolStr>,
    pub max_toggles: u64,
    pub max_cell_power_w: f64,
}
```
1. **VCD / 라이브 샌드박스 (`src/power/activity.rs`, `FB13 · FB14 · RB04`)**:
   - `from_vcd(vcd: &VcdData, range: Option<(u64, u64)>) -> ActivityMap`: **`VcdData.series`별로 정확히 1회** 계산해 `series_toggles[series_id]`에 저장(`alu_sim.vcd`의 `!` 별칭 3개가 `48`이 아닌 **`16`** 회!).
   - **시작 tick & trim 앵커 (`FB14`)**: `changes.partition_point(|c| c.time < lo)` 직전 값을 초기 기준으로 삼아 `t <= hi`까지 센다. 직전 값이 없으면(초기 `#0` 또는 `2_049` trim 첫 앵커) 첫 기록을 기준값으로만 사용한다!
   - `Bits64`: 유효 비트 마스크 적용 후 `((v0 ^ v1) & !(xz0 | xz1)).count_ones()`. `Wide`: 같은 위치 ASCII `0↔1` 쌍만 카운트(`X`/`Z` 제외). `max_toggles == 0`이면 중립색.
   - 투영 시 기존 `rtl_link`·`gate_link`의 `MatchedSignal.series`와 `design_ref`/`net_ref`를 사용해 설계를 구분하고(Compare 양쪽 분리, Gate 샌드박스 중 빈 RTL 링크에 이름으로 재칠 금지!), 포트와 그 넷은 같은 값으로 칠한다.
2. **SAIF (`src/power/saif.rs`, `FB15`)**:
   - `//`, `/* */`, 인용 문자열, 이스케이프를 **먼저 토큰화**한 뒤 알 수 없는 하위 트리만 괄호 깊이 균형으로 건너뛴다(문자열 안 `)`·주석 안 `(` 오카운트 방지). 닫히지 않은 입력은 경로·줄번호 포함 `Err`.
   - `SAIFILE`, `SAIFVERSION`과 `VERSION`/`PROGRAM_VERSION` 구분. 기본 구분자 `.` 및 `(DIVIDER /)` 지원, 구분자 분할 후 1회만 `unescape_def`.
   - 실수 `DURATION`·단위 보존. 명시적 `(TC 0)` 저장, 누락 `TC` 생략, `IG` 분리. `duty = T1 / (T0 + T1 + TX)`(합 > 0일 때만, `TZ`는 분모 미포함).
3. **`report_power` (`src/power/report_power.rs`, `FB16`)**:
   - 요약은 행 이름으로 읽고, 단위 우선순위는 **수치 접미사 → 열 단위 → 해당 헤더(`Dynamic` vs `Leakage`!) → 확인된 무단위 PX의 `W`** (`p`/`n`/`u`/`m`/`W`, 과학적 표기 `1.23e-04`, 별도 `%` 구분). `Total Power`가 있으면 우선하고 `Total Dynamic Power`를 중복 합산하지 않는다.
   - 두 줄 헤더로 열 순서를 매핑하고 줄바꿈된 이름, 괄호 안 참조 셀, 들여쓰기, `N/A` 결측을 처리한다. Power Group·Totals·계층 부모/자식을 중복 합산하지 않는다. 유효 수치가 하나도 없으면 경로 포함 `Err`.
4. **`A` 순환 순서 & 투영 (`src/power/overlay.rs`, `FB17`)**:
   - 기본 `OFF`. `A` 키: **`Power → SAIF → VCD → OFF`** (존재하는 소스만 순환; 1개면 단순 토글). `--power`와 `--saif`는 별도 보관하며 단위가 다른 값을 합치지 않는다.
   - 요약만 있는 `--power`는 총량·매칭 수만 표시하고 임의로 셀에 분배하지 않는다.
   - `spef.rs`의 순회·제거 패턴만 빌리고 `PhysRef::Component` / `PhysRef::Net`으로 `xprobe.resolve` 또는 직접 물리 ID 투영. 스키매틱은 현재 경로·버스 비트를 먼저 대조하고 서로 다른 비트를 한 버스에 모을 때만 `TC` 합산(버스 총량 중복 합산·RC worst-bit 복사 금지).
- **픽스처**: `fixtures/synopsys/alu.saif`, `fixtures/synopsys/alu_power.rpt` (교육용 가상 수치).

---

## 4. Track B3-core — CTS 클럭 스큐 시각화 (Wave 1)

### 4.1 공유 파서 & 정확한 지연/스큐 계산 (`src/sta/timing.rs`, `src/sta/cts.rs`, FB18 · FB19 · FB20)
- **수락 경로 1:1 대응 (`FB18`)**:
  - `src/sta/timing.rs`의 행 해석과 `finish`를 공유하는 `pub fn parse_timing_with_cts(src: &str, name: &str) -> Result<(TimingReport, CtsReport)>`를 추가한다(기존 `parse_timing`은 이를 호출해 `TimingReport`만 반환; **442행 `load_timing`은 B1 소유이므로 B3에서 건드리지 않음**).
  - `finish`가 `TimingPath`를 수락할 때마다 `CtsReport.path_skews`도 정확히 1칸 추가(측정 불가 유효 경로는 `None`). 조회는 `paths.get(active_path)`와 동일 인덱스 사용(`TimingPath.index` 의존 금지).
  - **시작 FF `CK` 위치**: `split_off`로 인해 **`data_points[0]`** 에 있으므로 `launch_clock_points.last()`가 아니라 `data_points[0]`까지 포함해 launch 클럭 핀을 찾는다!
  - `--timing`(`.rpt.gz` 포함)은 Wave 2에서 원문을 1회만 읽어 `TimingReport`와 `CtsReport`를 함께 생성하고 SDC·SDF만 `StaBundle::load(None, …)`로 합친다.
- **양쪽 에지 시각 & 보정 분리 (`FB19`)**:
  - 첫 `data arrival time` 전 시작 클럭 핀과 그 뒤 첫 `data required time` 전 끝 클럭 핀을 각각 자신의 `clock <name> (rise/fall edge)` 행과 짝짓는다.
  - `latency = Path/Time - edge_time` (source latency 1회 포함; 순수 network delay 표시 시에만 source 별도 차감). `Incr`는 개별 엣지 구간용(propagated 요약과 `CK`를 이중 합산 금지).
  - `CK` **앞**에 누적된 CRPR·uncertainty의 부호 있는 증가분만 1회 제거하고, `CK` 뒤 보정·외부 지연·`Q`/`D`·setup/hold는 제외.
  - fall/다중 주기/generated clock은 해당 클럭 기준 에지 사용(마스터 에지 추측 금지; 서로 다른 도메인·불명확한 기준은 단일 도메인 스큐 제외).
  - `signed_skew_ns = capture_latency - launch_latency` (동일 조건에서 양수 = setup 여유 증가 / hold 여유 감소; `recovery`/`removal`에는 이 설명 미부착).
- **혼합 ideal & 집단 분리 (`FB20`)**:
  - 각 쪽을 `ExplicitIdeal` / `ValidSink` / `Insufficient`로 구분. 도메인 전체가 명시적 ideal일 때만 `is_ideal = true`로 안내(혼합 시 유효한 쪽만 집계).
  - 비교 집단은 `(clock, path_type: Min|Max, edge: Rise|Fall)`별로 분리하고, 실제 핀별 반복 관측의 `min`/`max` 갱신, 공유 `from → to` 엣지 중복 제거.
  - 관측 범위 `observed_skew_ns: Option<f64>`는 **서로 다른 싱크가 2개 이상**일 때만 `Some(max - min)` 반환(두 핀 모두 `0.06`이면 `Some(0.00)` 유효; 1핀만 관측 시 `None`).

### 4.2 이중 도메인 투영 (`src/sta/cts.rs`, FB21)
- `src/sta/overlay.rs`의 기존 이름 해석 헬퍼를 `pub(crate)`로 공유. `u_alu/u_add\/0`처럼 **이스케이프되지 않은 `/`** 만 자른 뒤 `unescape_def` 적용.
- `ExactLeaf` / `ProjectedOwner` / 미해결을 구분. 단독 물리는 컴포넌트(`PhysRef::Component`), Split은 `CrossProbeMap`도 사용.
- `fixtures/synopsys/alu_icc2.def`처럼 두 FF가 같은 블록(`u_rf`)에 투영되면 **범위 라벨 하나로 합침**(길이 0 선·겹친 `MIN`/`MAX` 방지!). 중간 버퍼 미해결 시 건너뛰어 잇지 않는다.
- `Y`는 SDC 유무와 독립(`src/tui/sta_state.rs`).
- **픽스처**: `fixtures/synopsys/alu_cts_timing.rpt` + `tests/cts_skew.rs` 내 **실제 두 리프 싱크와 클럭 버퍼가 별도 배치된 짧은 DEF** 로 선·색·극값·같은 블록 병합·LEF 없는 점 중심을 모두 검증.

---

## 5. Wave 2 — TUI 통합 배선 (`feat/bc-tui-wiring`, FB02 · FB03 · FB05 · FB22 · FB23 · FB24 · RB04)

Wave 1 6개 브랜치 병합 및 `fast.rs` `open_maybe_gz` 1회 교체 후, 다음을 연결한다:
1. **B1 마무리**: `src/tui/mod.rs:135` `.json.gz` `effective_extension` + `src/tui/mod.rs:795–832` `.svg.gz` 제외.
2. **C2 마무리 (`FB24`, `FC08–10`)**: `src/main.rs` 대화형 RTL·자동 물리·명시적 layout/Split 세 경로에서 옵션 거부 후 입력+부속 디스크 크기 합산(`>= 4 MiB`, `--yosys` 제외) → 주 스레드 선행 `TerminalCaps::for_surface` 1회 → `run_with_spinner` → 복구 후 `diagnostics` 출력 및 `run_*` 내부 본문 진입. `Cancelled`는 exit 0, `export`/`lab`/`flow`/`pnr`/`--watch` 무간섭.
3. **B2/B3 CLI & App 상태 (`FB02`, `FB05`)**: `--saif`/`--power` CLI 옵션 + `reject` 매트릭스 + 단일 읽기 `--timing`(`parse_timing_with_cts`) + `src/lab.rs` Lab 3·6 내장 timing CTS 연결.
4. **오버레이 적용·제거 일관성 (`FB22`)**:
   - 각 적용 함수(`congestion`, `activity`, `cts`)는 OFF·미매칭 반환 전에도 자기 `LayerId`의 `items`와 `layers`를 먼저 제거.
   - STA 조기 반환 뒤에 두지 않고 독립 호출. `design_ref = None`, 기존 `bounds` 유지.
   - `put_schematic`, 물리 `requery`, 전체 `export_scene(None)` 모두 동일 조합 적용. 스키매틱 숫자키로 닿는 `A`·`Y`는 동일 상태 변경 함수 호출.
5. **캐시 무효화 & 성능 (`FB23`, `FC02`, `RB04`)**:
   - `src/tui/waveform.rs`·`sandbox.rs`에서 VCD 선택 시 실제 `view_start..=view_end` 변경·데이터 교체·append·trim에서만 토글 재집계(`W` 패널만 닫거나 같은 창 내 커서 이동만 할 때 재집계 0회!). `OFF`·파일 기반 `Power`/`SAIF` 시 VCD 집계 생략.
   - Sandbox `.`의 2반주기 모두 반영하되 마지막에 1회 갱신(5k 설계에서 `A` 전후 스텝 시간 실측; 느리면 전체 창 확장 시 증분 반영, trim/구간 교체 시 재계산).
   - Lab 전환 시 분석 상태 초기화, Compare 설계별 재투영, `--watch` 성공 시 Sandbox 종료 + 재매칭(실패 시 유지), Flow/가시성(`overview_gen`) 변경 시 혼잡도만 다음 활성 질의 전에 재빌드(깊이·카메라·불투명도만으로 재계산 금지).
6. **UI & 문서 & 테스트**: `C`/`A`/`Y` 키, Command Palette 41개(`PG` 앞, `RB01`), `Help` `51/52`행(`FB03`, 6개 테스트 파일 갱신), Inspector 요약(혼잡도 상대 밀도·핫스팟, 활동/전력, CTS `min/max/observed skew` + 활성 경로 `launch/capture` 스큐), `README.md`, `tests/tui_bc_analysis.rs`.

---

## 6. 가드·과설계 감사 (Anti-Defensive Build)

### Added Guards
| Guard | 도달 조건 | 사용자 결과 |
|---|---|---|
| `.gz` 한 겹 판별 + `finish_gz` EOF 검증 + 출력 보호(`*.oas.gz`/`*.def.gz`/동일 파일) | 깨진/절단 압축 파일, 실수 덮어쓰기 | 경로 포함 오류, 원본 보존(평문 재시도·magic 추정·임의 크기 제한 없음) |
| `CongestionMap` 고정 "relative metal density" 문구 + 지연 계산 + `f64` 누적 | 트랙 피치 없는 레이아웃, 일반 탐색, 소형 도형 대량 겹침 | 오해 방지, 첫 `C` 전 비용 0, 누적 손실/u16 오버플로우 없음(`50%` 대안 제거) |
| `VCD` 시계열별 집계 + `partition_point` 앵커 기준 + `max=0` 중립색 | 별칭 신호, trim, 초기 `#0` | 별칭 3배 중복 및 앵커 거짓 토글 없음 |
| `SAIF` 선행 토큰화 + `report_power` 4단계 단위 우선순위 + 0수치 오류 | 도구별 확장, 동적/누설 단위 혼재, 오지정 `.rpt` | 확장 안전 스킵, 1,000배 단위 오류 방지, 위치/경로 오류 |
| `CTS` 3상태(`ExplicitIdeal`/`ValidSink`/`Insufficient`) + `>=2` 싱크 조건 | ideal/혼합 리포트, 단일 싱크 | 거짓 `0.00 ns` 방지, 실제 관측 범위만 표시 |

### Left Out
- **`` `include "foo.vh.gz" `` 압축 인클루드**: `sv-parser-pp` 내부 파일시스템 경로가 평문만 읽으므로 최상위 입력만 지원.
- **`.gz` 출력 압축 (`export -o out.svg.gz`)**: 입력 스트리밍 해제 전용이며 `out.svg.gz`는 평문 SVG로 쓰임을 README에 명시.
- **FSDB / SHM / EVCD 파형 및 동적 IR-drop FEM 솔버**: VCD + SAIF + `report_power` + `.gz` 기반 교육용 시각화에 집중.

---

## 7. 단계별 완료 게이트 & 실측 (RB05 · RB06)
- **Wave 1 각 브랜치**: `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, 기준 커밋 대비 `Cargo.toml`/`Cargo.lock` 무변경.
- **통합 및 Wave 2 완료 후**:
  - `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, `cargo bench --locked --no-run`, `cargo build --release --locked`.
  - **`--release` 실측 (`RB05`)**:
    - B1: 500k DEF 및 500k GDS 원본 vs `.gz` 로드 시간·메모리.
    - B2: 500k 평탄 GDS/DEF(기여 도형 수, `C` 최초 계산·재사용·가시성 변경) + 별도 대배열(작은 평탄본 동등성) + 5k Sandbox `A` 전후 스텝 시간.
    - B3: CTS 경로 수·파싱·투영 시간.
  - Core / 배선 / 테스트 / 픽스처 / 순수 이동 줄 수 분리 집계(`RB06`). 로컬 `main` 커밋(`push`는 사용자 승인 후).

---

## 8. Codex 독립 검수 반영 추적표 (`docs/REVIEW_B_ANALYSIS.md`)

| ID | 반영 위치 | 핵심 해결 요약 |
|---|---|---|
| **FB01** | §1, Phase C §1 | Wave 0 `scene.rs` 선행 커밋, 브랜치별 `pub mod`, `fast.rs` 통합 시 1회 교체(`BufRead` 준수) |
| **FB02** | §1.1 | `PowerReport` 제거(`ActivityMap` 단일화), `run_*` 확장 진입점, `set_sta` 시 CTS 해제, 공개 필드 범위 명시 |
| **FB03** | §1.4 | `Help` `51/52`행(`diff 50/51`, `g=S+5`, 높이 `53/54`) 및 영향 테스트 6개 파일 전수 갱신 |
| **FB04** | §1.2 | 물리 `max_base_z()+saturating_add` 상대 `z`, 스키매틱 `cone 910 / CTS 915 / VCD 920` 분리 |
| **FB05** | §1.3 | `--saif`/`--power` 6행 CLI 매트릭스, `reject` I/O 전 검사, CLI SVG 투영, `C`/`Y` CLI 기본 OFF |
| **FB06** | §2.1–2.2 | `gds`/`oasis` 성공 후 압축 입력 `finish_gz` EOF 트레일러 소비(CRC/ISIZE/절단 감지) |
| **FB07** | §2.1 | `file_stem().map(Path::new)` 빌림(`E0515` 방지), 한 겹 표, `*.oas.gz`/`*.def.gz`/동일 파일 출력 보호 |
| **FB08** | §2.2 | `sources.insert_str(&path, &src)` + 실제 경로 `parse_sv_str`, 매크로 전파, 동명 쌍 진단·평문 우선 |
| **FB09** | §2.2 | `flow.rs` 감시·4슬롯·재탐색·선택·`load_stage` 한 겹 판별, 외부 도구 입력 분리, `.svg.gz` 감시 제외 |
| **FB10** | §3.1 | 보이는 `Metal` 양의 면적 도형, 정확 일치 PG 제외, 고정 `"relative metal density"` 문구 |
| **FB11** | §3.1 | 칩 좌표 `invert`+`array_range`+`then(parent)`, 전체 선분 H/V, 비직교 4꼭짓점, 0-면적 접촉 제외 |
| **FB12** | §3.1 | `128²×8 B = 128 KiB`, `f64` 길이·`u32` 개수 누적, 단일 중앙값 정규화, 포화 전 순위, `50%`·`overflow` 제거 |
| **FB13** | §3.2 | `series`별 1회 집계(`series_toggles`), `rtl_link`/`gate_link` `MatchedSignal.series` 투영(별칭 중복·RTL 오칠 방지) |
| **FB14** | §3.2 | `partition_point(t < lo)` 직전 기준, trim 앵커 0토글, `Bits64`/`Wide` `0↔1` 비트 마스크 |
| **FB15** | §3.2 | SAIF 선행 토큰화, `SAIFVERSION`/`VERSION` 구분, `DIVIDER`, `TC` 결측/0·`IG` 분리, `TZ` 제외 명시 |
| **FB16** | §3.2 | `report_power` 4단계 단위 우선순위, 2줄 헤더 매핑, 4개 `Option<f64>` 요약, 중복 합산·0수치 오류 |
| **FB17** | §3.2 | `A` 순환 `Power→SAIF→VCD→OFF`, 별도 슬롯, 요약만 분배 금지, `PhysRef::Component`/`Net`, 버스 합산 |
| **FB18** | §4.1 | `timing.rs` `finish` 공유 `parse_timing_with_cts` 1:1 슬롯, launch `CK = data_points[0]`, 단일 파일 읽기 |
| **FB19** | §4.1 | `Path/Time - edge_time`, `CK` 앞 CRPR/uncertainty 1회 제거, fall/다중주기/generated, `recovery/removal` 예외 |
| **FB20** | §4.1 | 3상태(`ExplicitIdeal`/`ValidSink`/`Insufficient`), `(clock, path_type, edge)` 집단 분리, `>=2` 싱크 `Option` |
| **FB21** | §4.2 | `overlay.rs` 이름 해석기 `pub(crate)` 공유, `ExactLeaf`/`ProjectedOwner`, 같은 블록 라벨 병합, 전용 2싱크 DEF 테스트 |
| **FB22** | §5 | 자기 `LayerId` 선제 제거, STA 독립 호출, `design_ref=None`, `put_schematic`/`requery`/`export_scene` 일괄 적용 |
| **FB23** | §5 | `waveform.rs`·`sandbox.rs` 실제 창/데이터 변경 시만 재집계, Lab/Compare/`--watch`/Flow 생명주기 |
| **FB24** | §5 | 3개 대화형 경로 4 MiB 합산, 선행 `for_surface`, `Send` 데이터만 반환, `Cancelled` exit 0, `export` 비간섭 |
| **RB01–06** | §1.4, §2–§7 | 팔레트 `PG` 앞 삽입, 출처 분리·전체 확장자 `.gz` 시험, 시각 계층 분리, Sandbox 반주기 최적화, 500k/대배열 실측, `Core+배선` 1회 귀속 |
