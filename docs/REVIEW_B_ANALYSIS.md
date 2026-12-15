**판정은 수정 후 착수 권고입니다. 필수 수정 24건(FB01–FB24), 보완 권고 6건(RB01–RB06)입니다.**

# Phase B 분석 계획 독립 검수

가장 먼저 **FB01의 독립 빌드 경계, FB06의 gzip 끝 검증, FB18의 타이밍 경로 대응**을 확정한다. 현재 계획대로면 독립 브랜치에서 신규 모듈을 시험할 수 없고, 정상 레코드 뒤의 압축 오류를 놓치며, 잘린 타이밍 경로 하나가 이후 모든 스큐 표시를 밀어낼 수 있다.

| 범위 | 필수 수정 | 먼저 확인할 결과 |
|---|---|---|
| 교차 계약 | FB01–05 | 독립 컴파일, 공개 호출부 유지, Help와 CLI 회귀 방지 |
| B1 | FB06–09 | 끝까지 검사한 입력, 원본 경로·진단 보존, Flow 산출물 감지 |
| B2 | FB10–17 | 보이는 금속의 상대 밀도, 시계열별 전이 수, 단위와 대상이 맞는 전력 |
| B3 | FB18–21 | 수락된 경로별 지연, 실제 관측한 싱크·엣지의 범위 |
| Wave 2 | FB22–24 | 토글 해제, 재로딩·캐시 갱신, 터미널 소유권 |

## 검수 기준과 확인 범위

- `main dfaf22e`, `v0.5.0` 기준이다. **B**는 [Phase B v1.0](PHASE_B_ANALYSIS_PLAN.md), **C**는 [Phase C v1.0](PHASE_C_HYGIENE_PLAN.md)다. 숫자는 1부터 세는 줄 번호다. `src/tui/app.rs`는 C3 분리 전 위치로 적었다. 외부 크레이트 경로는 로컬 Cargo 레지스트리의 해당 버전 기준이다.
- `src/`·`tests/`·`benches/`에서 로더, 구조체 리터럴, 레이어 참조와 호출부를 대조했다. 기존 `target/debug/deps`의 대상별 최신 실행 파일 21개에서 **105건 통과, 실패 0건**을 확인했다. STA 파서·오버레이 26, VCD 파서·오버레이 25, 장면 정렬 14, DieMap 6, SPEF 7, Verilog·CLI·시뮬레이터 각 1, TUI 24건이다.
- `rustc 1.99.1 --edition 2024 --crate-type lib --emit=llvm-ir=-`로 기존 rlib에 대해 표준입력 예제를 컴파일했다. 정상 호출과 두 컴파일 오류를 구분했다. Help 행과 VCD 클럭 기록도 메모리에서 세었다. 신규 기능의 반례는 구현 후 돌릴 수용 조건이다. 신규 로더 실행, 전체 Cargo 재빌드, musl과 500k 성능 실측은 이번 문서 검수에서 수행하지 않았다.

## 고정 교차 계약

### FB01 · 독립 게이트와 모듈 등록 시점이 충돌한다

**근거** B:13–20,31,35–40,58–83,225–229,257–259, C:29–40,68,111–118. `src/lib.rs:1–15`, `src/phys/mod.rs:4–15`, `src/sta/mod.rs:5–8`, `src/main.rs:9–29`, `src/verilog/fast.rs:21–55`.

**재현** C:39의 병합 시점에만 모듈을 등록하면 B1의 `crate::io`, B2의 `power`·`phys::congestion`, B3의 `sta::cts`를 각 브랜치의 테스트에서 가져올 수 없다. B3도 23번 상수가 필요하다. B1 단독에서는 C1의 `try_parse_reader`가 없다. 병합 후에도 `Read`만 구현한 `MaybeGzFile`을 `impl BufRead`에 바로 넘긴 예제는 **E0277**로 실패했다.

**수정** 공통 선행 변경에서 B2 소유 레이어 3종을 확정하거나 B3의 기준에 그 변경만 포함한다. 각 브랜치에서 자기 모듈 등록 줄만 허용하고 병합 때 합친다. 바이너리와 통합 테스트가 쓰는 경로는 `pub`으로 노출한다. B1 단독의 압축 Verilog는 바로 문자열 경로로 검증한다. C1은 기존 `parse(impl BufRead, …)`를 활용하고 병합 담당 한 곳에서만 `try_parse_file`의 open을 교체해 기존 64 KiB 버퍼를 유지한다. C:39의 병합 단계에서만 처리하고 B:228의 중복 작업을 지운다. `.json.gz` CLI 자동 판별, 압축 fast 경로 검증은 두 연결이 끝난 후로 옮긴다.

### FB02 · 세터를 호출할 수 있는 실제 진입점이 필요하다

**근거** B:13,34,134–157,225–233, C:40,93,111–115. `src/main.rs:648–660,680–705,764–792`, `src/tui/mod.rs:92–106,167–210,224–244,447`, `src/tui/app.rs:216–249,308–321,338–374,390–421,667–685,711–713`.

**재현** `main`은 `App`을 소유하지 않는다. `run_with_sim_meta`와 `run_layout_with_options` 안에서 만들고 비공개 `run_app`이 소비한다. 세터만 추가하면 `--power`와 `--timing`을 읽어도 첫 프레임에 전달할 곳이 없다. B:34의 `PowerReport`도 B:143–157에는 정의가 없다.

**수정** `App::new`·`with_surface`·`new_layout`·`layout_with_surface`·`apply_options`·`set_sta`와 공개 `run_*` 시그니처는 유지한다. 두 생성 경로에 신규 분석값을 함께 받는 진입점을 둔다. 기존 호출은 빈 분석값으로 위임한다. `blank`에서 비공개 상태를 초기화하고 `apply_options`와 양쪽 시뮬레이션 메타데이터를 설정한 뒤 분석값을 연결한다. `set_sta` 교체 시 이전 CTS를 해제하고 같은 입력의 CTS만 다시 연결한다. 전력 리포트 하나는 `ActivityMap` 하나로 전달한다. `set_activity`는 소스에 해당하는 슬롯만 교체한다. C3 분리 뒤 형제 모듈이 부르는 메서드의 가시성도 유지한다.

| 보존 대상과 정의 | 실제 구성부와 호환 판단 |
|---|---|
| `TimingPath`·`TimingReport`·`StaBundle`, `src/sta/timing.rs:38–51,122–126`, `src/sta/mod.rs:31–45` | `tests/tui_sta.rs:94–133,208–213`, `tests/vcd_overlay.rs:463–465`에 리터럴이 있다. 필드 추가로 깨진다. |
| `CellMeta`·`CellLibrary`·`Instance`·`Module`·`Design`, `src/ir.rs:126,174,202,299,357` | `tests/synopsys_tui.rs:53,101,128,181,203,221`, `benches/sililand_bench.rs:72,87,169,179,201`을 유지한다. |
| `ViewerOptions`·`LabGuide`·`DieMap`, `src/tui/mod.rs:93`, `src/lab.rs:44–50`, `src/phys/die_map.rs:56–62` | `src/lab.rs:359–439`, `tests/tui_lab.rs:81–148`은 옵션에 기본값을 보충한다. 외부 완전 리터럴까지 보존하는 B:34를 적용한다. `tests/phys_die_map.rs:480`도 그대로 둔다. 기존 `App`에 이미 비공개 필드가 있으므로 ‘필드 100% 무변경’의 범위를 외부 공개 필드·생성 계약으로 명시한다. |

### FB03 · Help에서 50행 화면을 쓰는 회귀 테스트 네 파일이 빠졌다

**근거** B:45–52,233–235, C:33,40. `src/tui/modals.rs:31–83,180–209`, `tests/tui_lab.rs:602–640`, `tests/tui_labels.rs:128–161`.

**재현** `g` 앞에 세 행을 넣어 직접 센 결과다. 24행 마지막 페이지에서 `B/F`는 보인다. 테두리 포함 50행의 첫 화면은 본문 48행뿐이라 `Search its cells and nets`를 찾는 기존 단언이 실패한다.

| 1부터 센 본문 | 일반 | Lab |
|---|---:|---:|
| `S`, 팔레트, `C/A/Y`, `g` | 26, 27, 28–30, 31 | 동일 |
| `B/F`, `P`, `z/Z`, `M` | 33, 34, 46, 없음 | 33, 34, 46, 47 |
| Search 행 / Pan과의 차 / B/F와의 차 | 51 / 50 / **18** | 52 / 51 / **19** |
| 테두리 포함 전체 높이 / 24행 End의 본문 | 53 / 30–51 | 54 / 31–52 |

**수정** `tui_lab.rs:604,612,614,635,639`의 전체 높이, `g = S+5`, 차이 51/50과 `tui_labels.rs:130,143`의 높이·차이를 수정한다. Wave 2 소유표에 `tests/tui_sta.rs:583–596`, `tests/tui_drc.rs:476–492`, `tests/tui_spef_rc.rs:506–517`, `tests/synopsys_tui.rs:265,469–491`도 넣는다. DRC의 `0..50` 행 추출도 함께 늘리고 공용 Harness는 해당 테스트에서만 리사이즈한다. `m → B/F → P`, `D → T → e`, `z → M → Scroll`과 24행 End 검증은 유지한다. `tests/tui_cone_compare.rs:367–393`, `tests/tui_smooth_camera.rs:378–389`, `tests/phase2_integration.rs:57,134–135`의 대상은 여전히 보인다.

### FB04 · 레이어 번호는 비어 있으나 고정 z값은 기존 레이어와 겹친다

**근거** B:35–40,130,164–166,218–220. `src/scene.rs:121–170,616–624,633–649,678–701`, `src/phys/pdk.rs:111,142–156,261–268,277–293`, `src/schematic/cone.rs:464`, `src/schematic/compare.rs:297`, `src/phys/spef.rs:477,542`, `src/sta/overlay.rs:123,164,218,268`, `src/vcd/overlay.rs:151`, `src/export/svg.rs:125–139`, `src/phys/drc.rs:67`.

**재현** 21–23은 기존 회로도 0–4, STA 등 5–9, P&R 10–18, 파형 20, 물리 100 이상과 겹치지 않는다. `layer_lookup`은 최대 ID에 맞춰 늘고 64칸 정렬 버퍼는 서로 다른 z값이 많으면 힙으로 전환한다. 실제 충돌은 `CLOCK_SKEW`의 z=910과 cone·Compare의 910이다. 기본층 z=5000인 `tests/sta_overlay.rs:682–702`에서는 세 고정값이 모두 금속 밑에 깔린다. 동률 때 장면은 아이템 순서, SVG는 레이어 순서를 따른다.

**수정** `is_overlay`를 `5..=9 | 20..=23`으로 넓히고 기존 순서를 보존한다. 예컨대 물리는 `base = scene.max_base_z()` 기준으로 밀도 +5, RC +10, 전력 +12, SDC +20 이상, CTS +25 이상, 타이밍 +30 이상, DRC +40 이상을 `saturating_add`로 계산한다. 스키매틱은 cone 910, CTS 915, VCD 920처럼 간격을 둔다. 높은 기본층에서도 시계·파형 위아래 순서를 한 번 정하고 포화 동률은 같은 삽입 순서로 그린다. `tests/scene_v1_order.rs:186–234`, `tests/spef_integration.rs:671–689`, `tests/logic_cone.rs:709–720`의 극값과 기존 z 단언을 보존한다.

### FB05 · CLI 검증과 SVG 적용을 한 계약으로 고정한다

**근거** B:41–44,90,163–167,230–235, C:40. `src/main.rs:36–87,97–132,151–184,278–310,429–486,487–557,567–594,636–705,739–792,900–944`, `tests/cli_validation.rs:94–132,423–449,714–751,797–805`.

**재현** `export missing.v --mode pnr --power bad.rpt -o kept.DEF`에서 로더를 먼저 부르면 입력 오류가 옵션 오류를 덮는다. `sililand chip.def.gz --saif a.saif.gz`는 명시적 `layout`과 다른 경로다. 코드의 검증 함수명은 `reject`다. `--saif`와 `--power`를 `ViewArgs`에만 추가하면 `layout`과 `export`에서는 인식하지 못한다.

**수정** 아래처럼 두 옵션을 함께 허용하고, 경로를 열기 전에 `given()`과 기존 `reject` 체인으로 검사한다. 거부될 때 새 파일은 생성되지 않고 기존 출력은 바이트까지 보존돼야 한다.

| 호출 | `--saif` / `--power` | 함께 유지할 규칙 |
|---|---|---|
| 기본·`schematic` RTL/단일 JSON, Compare | 둘 다 허용 | `--vcd`와 공존, `--watch` 범위는 FB23 |
| 기본·`schematic` 단일 물리 파일 | 둘 다 허용 | 현행 `--watch`·`--compare`·`--vcd` 거부 |
| `layout` 단독 / `--rtl` Split | 둘 다 허용 | `--vcd`만 RTL 필요. 두 옵션을 `rtl.given()`에 넣지 않는다. |
| `export` 스키매틱 / 자동 판별 물리 SVG | 둘 다 허용 | 물리의 `--vcd` 거부, `--vcd-time`의 `--vcd` 의존, `--layers` 필터 유지 |
| `export --mode pnr` SVG / DEF | 둘 다 거부 | SVG는 mode, DEF는 출력 형식 사유를 표시한다. 물리 입력의 `--mode pnr`, 일반 `.def`와 OASIS 보호도 유지한다. |
| `pnr`·`flow`·`lab` | 옵션 미등록 | 전역 플래그로 퍼뜨리지 않는다. |

`export`의 두 장면 생성 분기에서 명시적 활동 입력을 실제 투영하고 `write_svg` 전 그룹과 색을 검증한다. 기존 `--vcd-time`의 순간값과 `--timing`의 기본 경로를 유지한다. 새 스위치가 없는 C·Y는 TUI `e`에서 켠 상태를 내보내고, CLI `--timing`만으로 Y를 자동 추가할지는 기존 출력 보존을 기준으로 정한다. 이 검토에서는 기본 OFF를 권한다.

## B1 · 투명 gzip 입력

### FB06 · GDS와 OASIS가 성공한 뒤에도 압축 스트림을 끝까지 읽어야 한다

**근거** B:18,58–76,93–94,244. `Cargo.toml:22–37,51–52`, `Cargo.lock:800–808,1301–1303`, `flate2-1.1.11/Cargo.toml:62–79`, `flate2-1.1.11/src/lib.rs:170–175`, `flate2-1.1.11/src/gz/read.rs:264–275,307–311`, `flate2-1.1.11/src/gz/bufread.rs:233–251,304–359`, `flate2-1.1.11/src/gz/mod.rs:135–148,252–255`.

**확인** `rust_backend`가 `miniz_oxide`를 켜며 잠금 버전은 0.9.1이다. `read::MultiGzDecoder`는 별도 gzip 기능 없이 공개된다. 기존 `libflate2-08fd390fc523f679.rlib`로 `BufReader<Box<MultiGzDecoder<File>>>`의 `fill_buf`·`read_to_end`를 컴파일했다. 이 빌드의 fingerprint에는 통합된 `default`·`runtime_detection`도 있다. 최소 기능 조합은 크레이트 소스에서 확인했다.

**재현** `src/phys/gds.rs:129–133,246–270`은 ENDLIB에서, `src/phys/oasis.rs:71–75,574–588,669–687`은 256바이트 END에서 반환한다. 정상 칩을 gzip으로 압축한 뒤 마지막 8바이트 중 CRC를 바꾸거나 마지막 한 바이트를 자른다. 최종 데이터까지 읽어도 다음 `read`에서 검사할 트레일러가 남을 수 있다. `BufReader`를 버리면 그 검사는 실행되지 않는다.

**수정** 파일 로더가 버퍼를 소유하고 파서에는 `&mut reader`를 준다. 성공한 압축 입력만 같은 리더에서 `io::copy(&mut reader, &mut io::sink())?`로 EOF까지 소비한다. open부터 마지막 읽기까지 원래 경로를 붙인다. 평문 재시도, 재개방 검사, 별도 CRC 계산은 빼고 다음을 구분한다.

| 입력 | 기대 결과 |
|---|---|
| 0바이트 파일, 짧은 헤더, 평문을 `.gz`로 개명 | 생성자가 저장한 오류가 첫 읽기에서 나온다. 헤더 단절은 `UnexpectedEof`, 잘못된 매직은 헤더 오류다. |
| 정상 gzip 안의 빈 본문 | 압축 해제 성공, 내용 유효성은 형식 파서가 판정한다. 빈 VCD는 헤더 누락 오류, 빈 DRC는 위반 0건이다(`src/vcd/parser.rs:36–39`, `src/phys/drc.rs:163–166`). |
| 데이터 절단, CRC·ISIZE 오류, 정상 멤버 뒤 깨진 멤버·쓰레기 | 형식 파싱 또는 마지막 읽기에서 경로 포함 오류. 멤버 경계에서 뒷 멤버 전체가 사라져도 앞 멤버만으로 완전한 파일이면 gzip만으로 감지할 수 없다. |
| 한 설계를 둘로 잘라 각각 압축한 뒤 연결 | 한 스트림으로 파싱한다. 바이너리 레코드·텍스트 토큰 한가운데서도 동일하다. |

### FB07 · 경로에서 한 겹만 벗기고 출력 보호를 별도로 적용한다

**근거** B:67–72,88–94,244,251. `src/main.rs:429–446,567–594,668–679,930–975`, `src/phys/def_lef.rs:269–272,328–336`, `src/tui/mod.rs:132–151`, `tests/cli_validation.rs:423–449,772–805`.

**재현** `strip_gz(p).extension()?.to_str()`를 `Option<&str>`로 반환하면 임시 `Cow`를 빌려 **E0515**가 난다. `foo.def.gz.gz`를 두 번 벗기면 파일은 한 번만 해제하면서 DEF로 분류한다. 현재 `-o kept.oas.gz`의 확장자는 `gz`라서 거부 분기를 통과하고 SVG 쓰기가 기존 파일을 잘라낸다. B:90의 ‘거부 유지’는 신규 보호다.

**수정** `is_gz`는 마지막 확장자만 ASCII 대소문자 무시로 비교한다. `effective_extension`은 압축이면 원본에서 빌린 `path.file_stem().map(Path::new)`의 확장자를 구한다. 전체 경로가 필요할 때만 `with_extension("")`으로 마지막 접미사를 뗀다. DEF의 `DESIGN` 생략 시 제목도 이 경로의 stem을 쓴다. 경로 전체를 문자열로 잘라 부모의 점까지 탐색하지 않는다.

| 입력 | 한 겹 제거 / 유효 확장자 | 기대 동작 |
|---|---|---|
| `dir.gz/a.b.DEF.GZ` | `dir.gz/a.b.DEF` / `DEF` | DEF로 열고 실제 압축 경로로 오류를 표시한다. |
| `d.v/foo.gz`, `.gz` | `d.v/foo` / 없음, `.gz` / 없음 | 전자는 압축 입력, 후자는 확장자가 없는 숨김 파일이다. 형식을 지정한 로더와 자동 판별을 구분한다. |
| `foo.def.gz.gz`, `foo.def.gz.tmp` | `foo.def.gz` / `gz`, 원형 / `tmp` | 자동 DEF 판별에서 제외한다. 이중 압축 지원을 만들지 않는다. |
| `-o kept.OAS.GZ`·`.oasis.gz`, `-o out.svg.gz` | 출력은 별도 판정 | 앞의 두 형식은 입력 I/O 전에 거부한다. SVG는 B:251대로 평문임을 명시한다. |

`.def.gz` 출력의 자동 SVG 쓰기도 막아야 한다. B:251의 평문 규칙을 유지한다면 `.def`와 같은 P&R 검증 후 평문 DEF로 처리한다고 명시한다. 예를 들어 `export chip.gds.gz -o chip.gds.gz`는 쓰기 전에 거부해 원본을 지킨다.

### FB08 · 압축 Verilog의 진단과 매크로는 실제 파일 경로에 연결한다

**근거** B:83,88,93–94,228,250, C:68. `Cargo.lock:2463–2465`, `sv-parser-0.13.5/src/lib.rs:184–198,240–258`, `sv-parser-pp-0.13.5/src/preprocess.rs:264–271,677–691`, `src/verilog.rs:73–127,217–254,257–296,301–327,999–1005`.

**재현** `parse_sv_str(&src, &strip_gz(path), &defines, &opts.include_dirs, false, false)` 자체는 컴파일된다. 실제 인자는 `&str`, `T: AsRef<Path>`, `&Defines<V>`, `&[U]`(`U: AsRef<Path>`), `ignore_include`, `allow_incomplete` 순서다. 문제는 `Sources::file`이 `a.sv`를 다시 읽는다는 점이다. `a.sv.gz`만 있으면 빈 문자열에서 1행으로 계산하고, 옆에 다른 `a.sv`가 있으면 그 파일의 줄을 쓴다. 압축·평문이 같은 디렉터리에 있으면 두 파일을 모두 수집하며 모듈명 인덱스가 중복될 수 있다. 실패한 fast 시도의 모듈까지 남으면 추가 중복이 생긴다.

**수정** 압축 본문을 읽고 `sources.insert_str(&path, &src)`를 먼저 호출한 뒤 `parse_sv_str(&src, &path, &defines, &opts.include_dirs, false, false)`로 실제 경로를 전달한다. 반환된 `(SyntaxTree, Defines)`의 `file_defines`를 다음 파일로 넘기고 `-I` 평문 include, `-D`, wildcard, behavioral 메타데이터를 유지한다. fast 실패 시 해당 파일만 `truncate(start)`한다. `src/verilog/fast.rs:121–140,486–500`의 읽기 오류도 Fallback이므로 문자열 재시도의 압축 오류는 다른 모듈의 성공에 묻히지 않게 전파한다. 문법 진단 정책은 유지한다.

`tests/verilog_fixtures.rs:221–239`의 UART top 3행과 폭 7:0, `src/verilog/fast.rs:1319–1347`의 파일별 롤백을 압축·평문 혼합으로 반복한다. `a.sv.gz`의 define을 `b.sv`에서 참조하고 반대 방향도 확인한다. 디렉터리에서 동명 쌍을 발견하면 두 파일의 경로를 진단에 남기고 평문 우선 등 한 가지 규칙으로 선택한다. 명시한 경로 순서는 유지한다.

### FB09 · Flow는 확장자 외에 파일명, 재탐색, 감시 조건까지 연결한다

**근거** B:75–92,228. `src/phys/flow.rs:198–214,295–324,553–570,714–735,795–815,882–923,937–948,974–1017,1036–1056,1151–1156`, `src/main.rs:814–837`, `src/yosys.rs:689–728`.

**재현** OpenROAD·Synopsys가 `place.def.gz`를 rename으로 게시한다. `extension`만 고치면 이벤트는 깨워도 `DEFS`의 `place.def`와 불일치한다. 뒤 단계가 먼저 보인 경우 앞 단계를 다시 찾는 `dir.join(DEFS[slot].1)`도 평문만 확인한다. 반대로 공용 함수를 무조건 바꾸면 `flow run.tcl.gz`와 `config.json.gz`를 외부 도구가 직접 받는다.

**수정** 산출물 감시, 네 개의 DEF 슬롯 이름 비교와 앞 슬롯 재확인, 최신 GDS/OAS 선택, `load_stage`에 같은 한 겹 판별을 적용한다. 경로·mtime·크기·오류 캐시는 실제 파일 기준으로 둔다. 평문과 압축본 동시 게시 시 최신 파일 등 결정 규칙을 명시하고 `.tmp`는 제외한다. LibreLane의 `state_out.json`은 현재 고정된 제어 파일이다. 그 안의 상대 `.def.gz`·`.gds.gz` 경로를 우선 검증한다. 제어 파일 자체를 지원한다면 감시·발견·파싱 세 곳을 함께 바꿔야 한다.

`--yosys`와 LibreLane RTL 설정은 `collect_files`의 파일명을 프로세스에 보낸다. 내부 `.json.gz` 파싱과 구분하고 외부 도구가 처리하는 입력은 그 도구의 계약으로 한정한다. 압축본을 포함한 디렉터리에서 의도치 않게 빌드 입력까지 바뀌지 않도록 확인한다. `src/phys/flow.rs:1304–1329,1354–1416,1454–1466`, `tests/flow_synopsys.rs:122–167`의 게시 순서를 재사용한다.

### B1 입출력 대조표

| 경로 | 실제 위치와 처리 |
|---|---|
| 바이너리·스트리밍 | `src/phys/gds.rs:129–132`, `oasis.rs:71–74`는 FB06을 적용한다. OASIS 내부 C-BLOCK은 `oasis.rs:455–472`의 기존 블록 단위 메모리를 쓴다. `def_lef.rs:270–275,382–383`은 END DESIGN 뒤까지 읽는다. `spef.rs:142–150,190–206,403–409`, `src/liberty.rs:31–34,85,138–142`, `src/vcd/parser.rs:15–17,103–118,224–227`도 성공 경로가 EOF에 도달한다. 여기에 중복 검사 루프를 추가하지 않는다. |
| 전체 문자열 | `src/phys/def_lef.rs:50`, `drc.rs:171`, `pdk.rs:167,174–186`, `techmap.rs:109,166–172`, `src/sta/sdc.rs:428`, `sdf.rs:220`, `timing.rs:442`, `src/yosys.rs:189`, `src/verilog.rs:97,276`. 텍스트 파서가 요구하는 해제 문자열 한 벌의 메모리를 B:18에 반영한다. `src/`에 별도 `fs::read(…)` 호출은 없다. |
| 형식·이름 판별 | `src/main.rs:434,444,674,931,958,973` 전부와 `src/tui/mod.rs:132–151`을 점검한다. `--compare gate.json.gz other.v`는 혼합 거부, 단독 JSON은 `!yosys`일 때만 자동 선택이다. `src/verilog.rs:248`의 기존 소문자 필터와 숨김·빌드 디렉터리 제외는 보존한다. `src/verilog.rs:242`와 `src/phys/flow.rs:887`은 디렉터리명, `src/phys/flow.rs:989`는 DEF 산출물명, `src/tui/inspector.rs:1169`는 표시명이다. `src/verilog/fast.rs:1120,1314`는 테스트 픽스처 읽기다. |
| 감시·출력 | `src/tui/mod.rs:795–832`는 디렉터리를 감시하고 임시 접미사를 거른다. `.svg.gz`는 기존 `.svg` 제외에 걸리지 않아 같은 폴더에 저장하면 불필요한 리로드를 유발한다. `top.sv.gz.tmp → top.sv.gz`는 최종 이름으로 감지된다. `src/main.rs:570,592`와 `src/tui/app.rs:1847–1850`은 쓰기다. 외부 Flow 상태 파일은 FB09로 분리한다. |

## B2 · 혼잡도와 활동·전력

### FB10 · 현재 물리 IR에서 ‘실제 신호 배선만’ 골라낼 수 없다

**근거** B:115–130,245. `src/phys/cross_section.rs:77–95,107–126,168–171`, `src/phys/mod.rs:47–59,118–121,510–534`, `src/phys/def_lef.rs:823–835,846–880,985–1002`, `src/phys/gds.rs:196–228,381`, `src/phys/oasis.rs:812,948`.

**재현** `classify_stack`은 숨긴 층도 반환하며 미지의 이름도 기본 Metal이다. DEF의 `+ USE POWER`는 `PhysNetMeta`에 저장되지 않는다. `fixtures/synopsys/alu_icc2.def:23–36,49–52,67–87`에서 포트 금속과 비아 덮개도 넷 도형이고 VDD/VSS는 이름으로만 걸러낼 수 있다. GDS/OAS의 개별 도형은 `ref_id=None`이고 합성된 컴포넌트명만 있다. `PhysRef::Net`을 강제하면 이 형식에서 지도가 빈다.

**수정** 보이는 Metal 중 양의 면적을 가진 Rect·Polygon을 대상으로 삼는다. 기존 분류에서 guide·blockage·Well·Feol·Mask·Cut을 빼고 Label·점 Via도 제외한다. DEF는 식별 가능한 신호 넷을 우선하며 이스케이프를 해제한 이름의 VDD/VSS/VPWR/VGND 등을 정확히 비교한다. `VDD_OK`까지 빼거나 SPECIALNETS 전체를 버리지 않는다. GDS/OAS는 이름 없는 금속, DEF는 핀·덮개가 섞일 수 있으므로 Inspector에서 **금속 상대 밀도**와 집계 대상을 밝힌다. PG 완전 분리가 필요하면 별도 입력 정보 보존이 선행돼야 한다.

### FB11 · 회전·반사와 AREF를 칩 좌표에서 합성한 뒤 월드로 한 번 변환한다

**근거** B:115,126–130. `src/phys/mod.rs:52–59,133–152,501–506,523–524,561–577,610–648`, `src/phys/hier.rs:428–485,644–736`, `src/phys/cross_section.rs:324–354`, `src/phys/die_map.rs:358–475`.

**재현** 칩 y=10..12인 수평 Rect는 월드 y=−12..−10에 온다. 90° 회전한 자식에서는 세로 부하로 바뀐다. 45°로 돌린 가는 Rect를 변환 후 bbox만으로 채우면 빈 모서리도 뜨거워진다. GDS PATH는 이미 리본 Polygon이고, DEF는 일부 대각선을 Rect로 저장해 원래 중심선을 잃는다(`src/phys/gds.rs:584–601`, `src/phys/def_lef.rs:909–926`).

**수정** `cells[top_cell]`에서 실제 도형과 참조를 모두 처리한다. 월드 GCell 질의는 `world_aabb_to_chip` 후 `invert(parent)`로 부모 로컬에 놓는다. 역변환이 없으면 후보 가지치기만 생략한다. `array_range(r, base.apply_aabb(child.local_bbox), view)`의 후보마다 부모 축 열·행 스텝을 평행 이동에 더해 `inst.then(parent)`로 합성한다. 후보와 실제 겹침을 다시 확인한다. 방향은 칸마다 잘린 폭이 아닌 배치된 전체 선분 기준으로 정한다. 비직교 Rect는 네 꼭짓점을 변환하고 Polygon과 같은 근사 규칙을 적용한다. bbox 근사 오차를 설명하고 한 축에만 걸친 경계 접촉은 0으로 둔다. `tests/phys_die_map.rs:332–445,540–591`의 평탄화 동등성·회전·비틀린 격자를 기준으로 삼는다.

### FB12 · GCell의 저장 크기와 정규화가 서로 맞지 않는다

**근거** B:103–131,245,247. `src/phys/die_map.rs:84–108,173–175,233–244`, `tests/phys_die_map.rs:233–287,540–548`, `tests/cross_section.rs:1256–1280`.

**재현** `u16` 4개는 8 B이므로 128²칸은 **128 KiB**다. 별도 누산기와 중앙값 벡터는 추가다. 한 칸에 65,536개가 겹치면 `shape_count`가 넘친다. 길이를 µm 정수로 먼저 바꾸면 0.2 µm씩 누적한 부하가 사라진다. 길이의 중앙값과 ‘층수 × 폭 × 50%’는 같은 입력에서 서로 다른 결과를 준다.

**수정** 긴 변 128, 짧은 변 최소 1의 비례 격자로 고정한다. H/V 교차 길이를 실수로, 개수는 넓은 정수로 누적한다. 예를 들어 `d=max(Σ가로길이/칸폭, Σ세로길이/칸높이)`를 사용하고 각 칸의 d를 양수 d의 중앙값 하나로 나눈다. 짝수는 가운데 두 값의 평균으로 정한다. 100% 초과 칸과 상위 5개는 반올림·999 제한 전에 결정한다. 동률 순서는 행·열로 정한다. H/V를 유지하면 단위와 포화 표시를 정하고 `shape_count`는 넓히거나 포화시킨다. 무효 bounds·기여 0건은 빈 결과, 같은 부하 한 칸은 100%·초과 0건이다. `[1,1,2]`는 100/100/200%·초과 1건이다. 실제 트랙 용량을 뜻하는 overflow 문구를 제거한다.

### FB13 · VCD 집계는 시계열별로, 이름 대응은 각 설계별로 한다

**근거** B:143–160,165–167,232–234. `src/vcd/mod.rs:366–392,476–525`, `src/vcd/parser.rs:72–101`, `src/vcd/link.rs:19–91,94–162`, `src/tui/waveform.rs:32–51,419–453`, `tests/vcd_parser.rs:457–524`.

**재현** `VcdData`에 `signal_to_series` 필드는 없다. `signals[i].series`가 `series[id.index()].changes`를 가리킨다. `fixtures/synopsys/alu_sim.vcd:26–38,49–61,80–194`의 `tb_alu.clk`, `tb_alu.dut.clk`, `tb_alu.dut.u_rf.clk`는 모두 `!`이다. 실제 기록은 #0부터 #160까지 17개, 전이는 **16회**다. 이름마다 합하면 48회가 된다.

**수정** `from_vcd`는 시계열별로 한 번 계산한다. B:147의 문자열 키만으로 이 대응을 잃으니 VCD 결과는 series ID 순서의 벡터로 두고 SAIF만 계층명 키를 쓴다. 투영 시 기존 `rtl_link`·`gate_link`에서 `MatchedSignal.series`와 `design_ref/net_ref`를 같이 사용한다. 루트는 `best_root_scope`의 일치 점수로 고르고 `target_scope`에는 현재 인스턴스 경로를 더한다. 포트와 그 넷은 같은 값으로 칠하고 한 대상에 같은 시계열을 두 번 더하지 않는다. 직접 이름, 상대 계층, 이스케이프된 평탄 이름, 단일 비트 인덱스 우선순위를 유지한다. `DesignRef` 번호가 같아도 Compare 양쪽의 설계를 구분한다. `tests/tui_sandbox.rs:154–169`처럼 Gate 샌드박스에서 RTL 링크가 비면 이름으로 RTL에 다시 칠하지 않는다.

### FB14 · 시작 tick의 전이와 trim 앵커를 구분한다

**근거** B:146–155,160,234. `src/vcd/mod.rs:44–54,197–214,415–425`, `src/vcd/parser.rs:174–196`, `src/sim/mod.rs:61–64,170–180,227–243,275–309`, `tests/vcd_parser.rs:296–309`, `tests/sim_sandbox.rs:586–623`.

**재현** `(0,0),(10,1),(20,0)`에서 [10,20]은 2회, [10,10]은 1회다. `value_at(10)`을 초기값으로 쓰면 10의 전이를 잃는다. 2,049번째 timestamp에서 앞 1,024개가 잘리면 첫 보존값은 앵커다. 이전 값을 모르는 그 지점에서 VDD가 전환된 것으로 세면 안 된다.

**수정** `partition_point(t < lo)` 직전의 값에서 시작해 `t <= hi`까지 센다. 직전 값이 없으면 첫 기록은 기준값으로만 쓴다. 동일 tick 최종값·연속 중복 제거는 기존 파서에 맡긴다. `Bits64`는 `((v0 ^ v1) & !(xz0 | xz1))`의 유효 비트 수, `Wide`는 같은 위치의 ASCII 0↔1 쌍만 센다. X/Z가 낀 비트는 제외한다. 64/65비트 경계, `0x1z → 1100`의 2회, 빈 구간·0회 최대값에서 색상 분모를 검증한다. Lab 7은 초기 #0만 있어 0회가 맞고 첫 `.` 뒤 clock은 두 번 바뀐다(`src/tui/app.rs:453–463`, `tests/tui_sandbox.rs:171–204`).

### FB15 · SAIF 헤더·계층과 결측값의 뜻을 확정한다

**근거** B:42,146–149,153,161,168. `src/sta/sdf.rs:254–321`의 토크나이저는 비공개이며 DELAYFILE을 강제한다. `src/phys/cross_probe.rs:222–251`, `fixtures/synopsys/alu_icc2.def:43–46,111`. [IEEE 1801-2018 부속서 I.3의 backward SAIF 문법](https://iccircle.com/static/upload/img20240918121956.pdf#page=518)은 버전·구분자와 시간·전이 속성을 구분한다.

**재현** `(SAIFVERSION "2.0") (VERSION "1.0") (DIVIDER /) (TIMESCALE 1 ps) (DURATION 1000.0)` 아래 `tb/dut/alu_result\[0\]`에 `(TC 0) (IG 2)`만 주면 TC는 0이고 duty는 없다. `TC` 부재도 0으로 넣거나 IG까지 합치면 잘못된 순위가 나온다. 알 수 없는 그룹 안 문자열의 `)`와 주석의 `(`를 세면 다음 NET까지 사라진다.

**수정** `SAIFILE` 루트와 `SAIFVERSION`, 생산 도구의 `VERSION`·`PROGRAM_VERSION`을 구분한다. 기본 구분자 `.`와 명시한 `/`를 처리한다. `//`·`/* */`·인용 문자열·이스케이프를 먼저 토큰화하고 모르는 하위 트리만 균형 있게 건너뛴다. 닫히지 않은 입력은 경로와 위치를 표시한다. 중첩 INSTANCE를 유지하고 디자인과 일치하는 wrapper 접두사만 투영 시 제거한다. 구분자를 찾은 뒤 한 번만 unescape한다.

실수 시간과 시간 단위를 보존한다. 명시한 TC=0은 기록하고 누락된 TC는 생략한다. IG는 독립 값이다. T0/T1/TX가 있고 합이 양수일 때만 B의 duty를 계산한다. TZ가 있으면 분모에 포함할지 명시한다. 예컨대 2/3/5에서 duty=0.3, 전부 0이면 duty 없음이다. `TC`가 없는 duty와 `TC`만 있는 신호도 각각 보존한다.

### FB16 · 전력 리포트는 표마다 열 순서와 단위가 다르다

**근거** B:43,150–156,162,168. `src/phys/spef.rs:175–176,315–337`은 단위 변환 선례다. 저장소에는 계획한 전력 픽스처가 아직 없다. [Synopsys Power Compiler 안내서의 DC 요약과 표](https://iccircle.com/static/upload/img20240918122431.pdf#page=99), [PrimeTime PX 셀·계층 출력 예](https://www.scribd.com/document/807828204/PrimeTime-PX-User-Guide-2008), [Cornell의 PrimeTime 출력](https://cornell-ece5745.github.io/ece5745-tut4-asic-tools/)을 대조했다.

**재현** PX의 W 요약은 Switching이 Internal보다 먼저 올 수 있다. DC는 `Total Dynamic Power`와 누설로 끝나기도 한다. 동적 1 mW·누설 1 nW 헤더에서 `Cell Leakage Power = 2.5 uW`의 실제 값은 2.5×10⁻⁶ W다. 헤더만 적용하면 1,000배 작아진다. `-hierarchy`의 Switch/Int 순서는 뒤집힐 수 있고 `-cell`·`-cell_power` 표는 동적 합계 뒤에 누설을 두거나 마지막에 %·속성을 붙인다.

**수정** 요약은 행 이름으로 읽고 수치 접미사 → 열 단위 → 해당 헤더 → 확인된 무단위 PX의 W 순으로 정규화한다. p/n/u/m/W, 공백, `1.23e-04`, 별도 % 열을 구별한다. 동적 합계 2 mW와 누설 3 nW이면 총합은 0.002000003 W다. 실제 총합이 있으면 우선하고 동적 합계를 다시 더하지 않는다.

두 줄 헤더로 열을 매핑하고 줄바꿈된 이름과 다음 수치 행, 괄호 안 참조 셀, 계층 들여쓰기를 보존한다. `N/A`는 결측으로 두고 유효한 Total이 있으면 쓴다. Power Group·Totals·계층 부모와 자식을 중복 합산하지 않는다. 요약 일부가 없을 때도 읽힌 필드를 보존하도록 4개 필드별 선택값을 쓴다. 헤더만 있거나 다른 종류의 `.rpt`라서 유효 수치가 하나도 없으면 경로가 있는 오류를 낸다.

### FB17 · `A`의 소스 순서와 실제 칠할 대상을 하나로 정한다

**근거** B:47,137–157,163–168,232–234. `src/phys/mod.rs:47–50`, `src/phys/cross_probe.rs:37–65,84–123,222–251`, `src/phys/hier.rs:143–173,345–350`, `src/phys/spef.rs:444–477,487–544`, `src/lab.rs:355–362,410–430`.

**재현** 요약만 있는 `--power`와 넷이 있는 `--saif`를 함께 주면 단순 최우선 토글은 SAIF를 영원히 숨긴다. `PhysRef::Cell`은 존재하지 않는다. RC 함수는 `SpefSummary`의 넷 순위로만 칠한다. Split의 RTL 참조를 그대로 찾으면 `export_scene`의 `PhysicalCell/PhysicalNet`은 빠진다. `alu_result[0]` 한 비트와 32비트 전체의 TC도 다르다.

**수정** 기본은 OFF다. 첫 `A`는 Power → SAIF → VCD 중 처음 있는 소스, 이후에는 남은 소스를 같은 순서로 보여 준 뒤 OFF로 정한다. 없는 소스는 건너뛰고 한 개면 단순 토글이다. Inspector·팔레트·TUI SVG는 같은 선택을 쓴다. CLI SVG는 두 파일을 주면 Power를 먼저 쓴다. 요약만 있으면 총량과 매칭 수를 보여 주고 임의로 셀에 분배하지 않는다. `--power`와 `--saif` 파일은 각각 별도로 읽어 저장하고 단위가 다른 값은 합치지 않는다.

`apply_schematic_rc_overlay`와 `apply_layout_rc_overlay`의 순회·제거 패턴만 빌린다. `PhysRef::Component/Net`에서 `xprobe.resolve` 또는 직접 물리 ID로 투영한다. 스키매틱은 현재 경로와 버스 비트를 먼저 대조하고, 서로 다른 비트를 한 버스에 모을 때만 TC를 합한다. 버스 총량도 있으면 중복 합산하지 않는다. 개별 비트를 알 수 없는 경우 버스 집계임을 표시한다. 전력은 컴포넌트, 활동은 연결된 넷·포트에 칠한다. 가시 기본 도형을 한 번 훑고 식별자별 색을 재사용한다. RC의 worst-bit 규칙을 TC에 복사하지 않는다.

## B3 · 클럭 지연과 스큐

### FB18 · 수락한 타이밍 경로에만 같은 위치의 CTS 슬롯을 만든다

**근거** B:175–176,209–214,231, C:36,38–40. `src/main.rs:278–310`, `src/sta/mod.rs:37–45`, `src/sta/timing.rs:129–178,189–253,288–382,441–445`, `src/tui/sta_state.rs:52–65,91–107`, `tests/sta_parsers.rs:49–84,394–426,497–526`, `tests/tui_sta.rs:93–133`.

**재현** 두 완전한 경로 사이에 slack이 잘린 블록을 끼운다. `finish`는 slack·arrival·required 중 하나라도 없으면 버린다. Startpoint 개수로 만든 벡터는 다음 경로부터 어긋난다. 또 `split_off` 때문에 시작 FF의 CK는 `data_points[0]`에 있다. `launch_clock_points.last()`만 보면 첫 경로에서 0.06을 잃는다.

**수정** B1의 `load_timing` 변경을 마친 뒤 `timing.rs`의 행 해석과 `finish`를 공유하는 변경을 한 담당자에게 배정한다. B3 독립 검증에 필요하면 공통 부분만 사전 분리한다. 기존 `parse_timing`은 유지하고 확장 진입점에서 경로를 수락할 때마다 CTS도 한 칸 추가한다. 측정 불가인 **유효** 경로에는 `None`을 넣는다. 조회는 `paths.get(active_path)`와 같은 위치를 쓴다. 외부 리터럴의 `TimingPath.index`에 의존하지 않는다.

`StaArgs::load`가 지금처럼 `StaBundle::load(Some(path), …)`를 부른 뒤 파일을 다시 열면 두 번 읽는다. `.rpt.gz`도 한 번 읽어 두 결과를 만들고 SDC·SDF만 `StaBundle::load(None, …)`로 합친다. CTS를 얻지 못해도 기존 유효 타이밍은 보존한다. 두 열 배치, 줄바꿈, `*`·`&`, CRLF와 부호가 바뀐 하단 요약의 회귀를 함께 돌린다.

### FB19 · 양쪽 에지 시각과 검사 보정을 분리한다

**근거** B:176,183,193,212–216,233. `fixtures/synopsys/alu_timing.rpt:17,23–66,69–104,107–138`, `src/sta/timing.rs:316–345,420–434`, `tests/sta_parsers.rs:236–265,316–362`, `fixtures/synopsys/alu.sdc:8–14,28`, `src/tui/inspector.rs:742–760`.

**재현** 원본의 예상 결과다. 단위는 ns다. 첫 행에서 두 CK 누적값의 차를 그대로 쓰면 +2.00, required를 쓰면 setup 보정까지 섞인다.

| 위치·종류 | launch CK − 에지 | capture CK − 에지 | signed skew | 기존 slack |
|---|---:|---:|---:|---:|
| 0 · max setup | 0.06 − 0 | 2.06 − 2.00 | 0.00 | −0.42 |
| 1 · max 입출력 | ideal, 외부 +0.20 | ideal, 외부 −0.18 | 없음 | +1.15 |
| 2 · min hold | 0.06 − 0 | 0.06 − 0 | 0.00 | −0.08 |

**수정** 첫 arrival 전의 시작 클럭 핀과 그 뒤 첫 required 전의 끝 클럭 핀을 각각 해당 클럭의 `rise/fall edge` 행과 짝짓는다. `Path/Time` 누적값에서 그쪽 에지 시각을 뺀 지연으로 통일한다. 이 정의에는 source latency가 한 번 포함된다. 순수 네트워크 지연을 표시할 때만 source를 별도로 뺀다. `Incr/Delay`는 개별 구간용이다. OpenSTA의 propagated 0.02와 CK 0.02를 더하면 두 배가 된다. CK 앞의 CRPR·uncertainty가 이미 누적됐으면 해당 보정의 부호 있는 증가분을 한 번 제거한다. CK 뒤 보정, 외부 지연, Q·D, setup·hold는 제외한다.

fall 기준 1.00→1.12와 다중 주기 5.00→5.19의 지연은 0.12/0.19, 스큐는 **+0.07**이다. generated clock은 그 클럭에 대응하는 기준 에지를 쓰고 주기·마스터 에지를 추측하지 않는다. 다른 도메인이거나 기준이 불명확하면 단일 도메인 스큐에서 제외한다. 같은 조건에서 양의 스큐는 setup 여유를 늘리고 hold 여유를 줄인다. 기존 slack은 그대로 두고 recovery/removal에는 이 설명을 붙이지 않는다.

### FB20 · 혼합 ideal과 반복 관측을 도메인 한 비트로 처리할 수 없다

**근거** B:179–216,246. `src/sta/timing.rs:9–25,428–434`, `tests/sta_parsers.rs:143–154,236–259`, `fixtures/synopsys/alu_timing.rpt:32–35,78–81,96–99,116–119`.

**재현** 동일 `clk`에 확장 경로와 ideal I/O가 섞여 있다. 하나라도 ideal이면 전부 숨기거나 ideal=0을 최소값에 넣으면 모두 틀린다. 같은 핀의 지연이 0.06/0.19로 두 번 관측돼도 그 차 0.13은 한 싱크의 관측 폭이다. 핀이 둘이라고 볼 수 없다.

**수정** 각 쪽에서 명시적 ideal, 유효 싱크, 정보 부족을 구분한다. 전체 도메인이 명시적 ideal일 때만 `ClockDomainSkew.is_ideal` 안내를 낸다. 혼합이면 유효한 쪽만 집계하고 양쪽이 갖춰진 경로만 차를 계산한다. propagated 요약만으로 버퍼와 싱크를 생성하지 않는다.

클럭·시나리오·min/max·에지별로 비교 집단을 나누고 실제 핀별로 반복 표본의 최소·최대를 갱신한다. 에지 방향은 `r/f/^/v`와 클럭 행의 방향을 구분한다. 공유 구간은 같은 조건의 `from→to`별로 중복을 제거한다. 서로 다른 싱크가 둘 이상일 때만 집단의 관측 범위 `max−min`을 표시한다. 두 핀 모두 0.06이면 범위 0.00은 유효하다. 관측 없는 수치는 선택값으로 두고 전체 칩 보장값으로 해석하지 않는다.

### FB21 · 실제 DEF에서는 두 싱크가 같은 셀에 투영된다

**근거** B:217–221, C:38. `src/sta/overlay.rs:42–78,92–117,140–158,616–677,809–858`, `src/phys/cross_probe.rs:37–65,118–124,222–251`, `src/phys/mod.rs:497–506`, `src/phys/def_lef.rs:724–777`.

**재현** `fixtures/synopsys/alu_syn.vg:54–56`의 두 FF는 직접 `.CK(clk)`에 연결된다. `fixtures/synopsys/alu_icc2.def:39–47`의 다섯 셀에는 `u_rf`만 있고 두 리프와 가상 클럭 버퍼는 없다. 두 점을 잇는 선은 길이 0이고 MIN/MAX 글자가 겹친다. `ResolvedPoint`는 기존 데이터 경로를 해석한 결과라서 캡처 버퍼를 찾아주지 않는다. `Sch`·`Phys`는 비공개다.

**수정** `src/sta/overlay.rs`의 이름 해석 함수만 `pub(crate)`로 공유하도록 C:38을 조정한다. `ResolvedPoint`에는 원문·해결 대상·`ExactLeaf/ProjectedOwner` 구분을 담는다. DEF `u_alu/u_add\/0`처럼 이스케이프되지 않은 구분자만 자른 뒤 `unescape_def`를 적용한다. 현재 계층의 정확한 리프, 소유 블록 투영, 미해결을 구별한다. 단독 물리는 컴포넌트로, Split은 `CrossProbeMap`도 사용한다. 중심은 월드 bbox 기준으로 정하고 LEF가 없어 점만 남는 경우를 시험한다. 같은 블록은 범위 라벨 하나로 합친다. 중간 버퍼 미해결 시 건너뛰어 잇지 않는다. `tests/cts_skew.rs`에 실제 두 싱크와 버퍼를 배치한 짧은 DEF를 추가해 선·색·극값의 성공도 검증한다. `Y`는 SDC 유무와 독립이다(`src/tui/sta_state.rs:39–49`).

## Wave 2 · 장면과 로딩

### FB22 · 장면 재사용과 전체 SVG 양쪽에 적용·제거 경로가 필요하다

**근거** B:39–48,130,163–167,217–220,232. `src/tui/app.rs:797–901,1402–1422,1827–1850`, `src/sta/overlay.rs:65–88`, `src/phys/spef.rs:547–569`, `src/vcd/overlay.rs:33–35`, `src/tui/input.rs:645–699`, `src/tui/view.rs:640–646`, `src/tui/waveform.rs:460–477`.

**재현** STA 없는 레이아웃에서 `C`, Lab 1에서 `A`를 누른다. 기존 `layout_overlays`와 `schematic_overlays`의 STA 조기 반환 뒤에 붙이면 둘 다 건너뛴다. `strip_sta_overlays`는 5·6만 지운다. 기존 장면에서 `Y x t } Y`를 반복하면 23번이 남거나 중복될 수 있다. `e`는 물리 뷰포트 장면을 버리고 전체 장면을 다시 만든다.

**수정** 각 적용 함수는 자기 ID의 items와 layers를 OFF·미매칭 반환 전에도 제거한다. STA와 독립적으로 호출하고 장식은 `design_ref=None`, 기존 bounds 유지로 통일한다. 기존 RC→SDC→파형→타이밍→cone의 번호 슬롯을 보존해 새 층을 덧붙인다. 화면 z는 FB04를 따른다. 스키매틱 숫자키로 닿는 A·Y는 같은 상태 변경 함수를 부르고 기본층을 숨길 때 복사한 표시도 동기화한다. 물리 숫자키는 `phys.layers`에만 적용한다.

`put_schematic`, 물리 `requery`와 전체 `export_scene(None)` 모두에 같은 조합을 적용한다. 해당 뷰에서 가능한 `C A Y x t { } w D V B/F P`, 기본층 숨김, 두 번 재구성, OFF 후 양쪽 `e`에서 중복·잔상·선택 변화가 없어야 한다. `tests/tui_sta.rs:481–496,726–740`, `tests/tui_spef_rc.rs:258–297`, `tests/tui_waveform.rs:632–679`을 기준으로 삼는다.

### FB23 · 커서가 같아도 데이터·창·설계가 바뀐다

**근거** B:131,227–235, C:35,40,113–118. `src/tui/inspector.rs:39–47,66–99`, `src/tui/app.rs:652–664,1172–1177,1344–1374,1414–1420`, `src/tui/waveform.rs:99–132,400–405,419–436,460–509,575–644`, `src/tui/sandbox.rs:52–87,99–115,129–150`.

**재현** VCD에서 `A`를 켜고 파형에 포커스를 둔 뒤 `+ - f`를 누른다. 창은 바뀌지만 `moved=false`라 `apply_vcd_step`을 건너뛴다. `InspectorKey`에는 커서만 있고 창이 없다. `S` 진입·종료도 같은 tick에 다른 데이터를 붙일 수 있다. C:40에 `waveform.rs`와 `sandbox.rs`가 빠졌다.

**수정** 두 파일을 Wave 2에 넣고 실제 변경 지점에서 다음을 처리한다. 화면 변화는 기존 `bump_overlay`와 양쪽 재적용을 사용한다. Inspector만 바뀌는 경우 `bump_inspector_overlay`로 충분하다. 경로·투영 수가 바뀌었을 때도 요약을 갱신한다.

| 전환 | 검증할 상태 |
|---|---|
| `W`·줌·fit·재생·클릭·Sandbox | `W`는 패널 표시다. VCD 선택 시 실제 `view_start..=view_end`와 원본 교체·append·trim이 집계 기준이다. 패널만 닫거나 같은 창 안에서 커서만 바꾸면 재집계하지 않는다. |
| Lab·Compare·계층 이동 | `src/tui/app.rs:434–464,526–550,1126–1137`, `src/lab.rs:355–381,410–430`. 새 수업은 분석 상태를 초기화한다. 1·6은 내장 파형, 7은 라이브로 검증한다. 3·6에서 Y까지 제공하려면 내장 timing 원문 경로도 소유표에 넣는다. Compare는 설계마다 다시 투영한다. |
| `--watch` | `src/tui/mod.rs:199–209,604–606,795–832`, `src/tui/app.rs:1536–1567,1581–1628,1670–1697`, `README.md:139`. 기존 RTL·include 감시 범위를 보존한다. 실패하면 기존 장면 유지, 성공하면 Sandbox 종료와 Compare·xprobe·VCD 재연결 후 분석값도 다시 매칭한다. 외부 리포트 자동 재로드를 약속하지 않는다. |
| Flow·가시성 | `src/tui/flow_session.rs:339–388`, `src/tui/input.rs:381,468–486`. 칩 교체·표시층 변경으로 `overview_gen`이 달라지면 다음 활성 질의 전에 새로 만든다. 빈 결과도 그 세대의 결과다. 전체 계층 기준이면 깊이·카메라·불투명도만으로 재계산하지 않는다. 기존 `requery` 훅으로 충분하다. |

### FB24 · 스피너 전후의 터미널과 로딩 결과 소유자를 고정한다

**근거** B:228–232, C:40,93–105. `src/main.rs:411–487,636–705,739–792`, `src/render/mod.rs:79,138–181,209`, `src/tui/app.rs:347–374`, `src/tui/mod.rs:186–209,233–243,447–471,667–675`.

**재현** 압축 DEF를 기본 명령으로 열면 명시적 `layout` 분기를 지나지 않는다. 큰 `--power`만 추가한 경우도 주 파일 크기로는 빠진다. 워커가 `App`을 반환하려면 `Send`가 필요한데 `dyn RenderSurface`에 그 보장이 없다. 스피너가 stdin 이벤트를 읽기 시작한 뒤 화면 감지를 하면 터미널 응답과 키가 섞일 수 있다.

**수정** 옵션 검증 뒤 대화형 RTL·자동 물리·명시적 layout/Split 세 경로에서 수집한 입력과 부속 파일의 디스크 크기를 합산한다. 압축은 저장 크기 기준이다. C2의 공개 함수 이름을 하나로 정하고, 주 스레드에서 최초 대체 화면 진입 전에 필요한 `TerminalCaps::for_surface`와 surface 결정을 한 번만 수행한다. 워커에는 소유한 경로·설정을 넘기고 설계·레이아웃·분석 데이터만 돌려받는다. 기존 공개 래퍼와 신규 진입점이 감지 결과를 받는 내부 생성부를 공유한다.

4 MiB 직전·동일, 150 ms 이내·초과, 비TTY, 실패, 취소를 나눠 검증한다. 취소 코드는 하나로 정하고 터미널 복구 후 종료한다. 실패는 복구 뒤 평문 stderr, 성공은 복구 뒤 `run_app`이다. `export`는 감지·raw·워커 없이 처리한다. 기존 watch·Flow 로더에 스피너를 중첩하지 않는다.

## 보완 권고

### RB01 · 단축키는 비어 있고 팔레트 검색 순서가 민감하다

**근거** B:14,45–52,233, C:33,40. `src/tui/input.rs:58–98,102–208,231–286,292–334,759–770`, `src/tui/modals.rs:53–83`, `src/tui/sandbox.rs:179–214,243–248`, `src/tui/cross_section.rs:246–310`, `src/tui/waveform.rs:575–616`, `src/tui/pnr_session.rs:222–244`, `src/tui/palette.rs:79–102,162–201,214–230,247–296,310–326,358–395`.

**재현** 대문자 C·A·Y를 선점하는 일반 단축키는 없다. Help 48은 본문 행 수다. 팔레트의 `power` 접두사는 이미 PG가 쓰며 빈 질의는 실행 가능 여부와 배열 순서로 정렬된다. Lab 5에서 비활성 명령을 맨 뒤에 추가하면 `tests/a3_palette_lab.rs:246–334`의 마지막 `Step Sandbox Clock`이 바뀐다.

**수정** 41개 배열에서 PG 앞 Analysis에 넣고 `power`·`activity`·`saif`·`cts`·`skew`와 `congestion`의 첫 결과를 검사한다. `toggle`은 여러 명령이 공유한다. 사용 가능 조건·사유·배지와 실제 실행 함수는 키와 공유한다. `C`는 보이는 Layout, `A`는 해당 설계의 입력, `Y`는 CTS 정보가 있을 때 쓴다. `c/C` 둘 다 가능할 때 정확한 대소문자 우선, `d/D`와 첫 Fit·마지막 Clock도 유지한다. Ctrl+C·Alt·반복 입력, 검색·편집·모달의 선처리, P&R의 `t/3`과 Sandbox의 `x`를 그대로 둔다. 신규 단언은 C1 소유 테스트와 분리한다.

### RB02 · 압축 동등성은 출처와 내용을 나눠 검증한다

**근거** B:18,75–94,168,221,258. `src/sta/sdc.rs:181–184,428`, `src/sta/sdf.rs:187–190,220`, `src/sta/timing.rs:169–171,442–444`, `src/verilog.rs:289–295`, `tests/techmap_integration.rs:93–111`, `tests/vcd_e2e.rs:31`.

**재현** 원문과 `.gz`를 전체 구조체로 비교하면 source가 다른 정상 입력도 실패한다. 반대로 로더만 직접 부르면 자동 판별과 디렉터리 수집 오류를 못 찾는다.

**수정** 내용·좌표·순서·수치와 실제 입력 경로·행을 분리해 검사한다. B:94에 빠진 `.sv.gz`·`.toml.gz`·`.gds2.gz`·`.gdsii.gz`·`.oasis.gz`, 실제 `.rve.gz`를 같은 인코더로 만든다. B2/B3 결합 후 SAIF·전력·CTS의 압축 입력과 기존 timing `.rpt.gz`를 각 옵션으로 통과시킨다.

### RB03 · 반투명 격자가 모든 표면에서 같은 방식으로 섞이지 않는다

**근거** B:39–40,130,164–166,218–220. `src/render/box_tui.rs:199–232`, `src/render/braille.rs:100–124`, `src/render/halfblock.rs:94–136`, `src/render/pixel.rs:30–40,79–97,469–483`, `src/render/raster.rs:137–148,235`, `src/render/labels.rs:338,414,579–597`, `src/render/minimap.rs:90–106`, `src/export/svg.rs:74–99,125–139`.

**재현** Box는 반투명 색을 배경색과 합성한다. Braille·HalfBlock의 공통 그리기와 그래픽 래스터에서는 Optical Die가 물리층을 옅게 하고 오버레이는 그대로 둔다. C와 A가 채움으로 겹치면 RC 선과 금속이 가려질 수 있다. `src/tui/app.rs:611–625`의 광학 모드 조건과 `src/tui/view.rs:361–376`의 별도 물리 미니맵도 결과가 다르다.

**수정** C는 약한 채움, A는 윤곽·배지, Y는 선과 극값으로 구분한다. `D w T V`와 확대 전후를 함께 본다. 미니맵은 현행 윤곽·기본 개요, SVG는 보이는 그룹만 유지하고 Plotter의 오버레이 해칭·절단 제외를 확인한다. 라벨은 Overlay 등급을 쓰되 파형 전용 예외를 복사하지 않는다. 새 ID를 직접 인덱싱하는 고정 배열이나 테스트의 21–23 선점은 발견되지 않았다. 기존 오버레이 수·순서·색 단언(`tests/tui_sta.rs:254–262`, `tests/tui_spef_rc.rs:154–162`, `tests/v3_label_e2e.rs:386–418`)은 기본 OFF에서 그대로 통과해야 한다.

### RB04 · Sandbox의 두 반주기를 한 번에 갱신한다

**근거** B:19,160,234,258. `src/sim/mod.rs:61–64,225–243,275–309`, `src/tui/sandbox.rs:129–150`, `tests/sim_sandbox.rs:586–623,642–720`.

**재현** `.` 한 번은 클럭이 있을 때 두 번 기록한다. 마지막 값만 비교하면 두 전이를 모두 잃는다. 매번 이력을 처음부터 읽으면 trim 전까지 조밀한 S개 시계열·T개 시점의 누적 비용이 O(S×T²)다. 기존 release 측정은 시뮬레이터 비용만 보여 준다.

**수정** OFF와 파일 기반 Power·SAIF 선택 시 VCD 집계를 생략한다. 고정 구간은 이진 탐색으로 자르고 집계 결과를 재사용한다. 5k 설계에서 A 전후 스텝 시간과 trim 전후 값을 비교한다. 전수 재집계가 실제로 느리면 전체 창이 늘어날 때만 추가 기록을 반영하고 trim·구간 교체 때 단순 재계산한다. 프레임별 이력 색인은 보류한다.

### RB05 · 500k 평탄 입력과 대배열을 따로 측정한다

**근거** B:18–19,128,131,247,258–259, C:34,37–40. `tests/cross_section.rs:1242–1280,1341–1367`, `src/phys/hier.rs:646–722`, `src/phys/die_map.rs:275–305,380–472`, `tests/phys_die_map.rs:540–572`.

**재현** 기존 생성기는 GDS 503,360개 폴리곤과 DEF 2,500 SPECIALNETS의 배선 25만·점 비아 25만 개를 만든다. SPECIALNETS를 통째로 제외하면 DEF 벤치가 빈 지도를 빠르게 만든다. 전체 칩 범위의 `array_range`는 1000×1000 AREF를 그대로 반환할 수 있다. DieMap의 5 ms 기준은 전용 격자 집계에 붙은 값이다.

**수정** 기존 비공개 생성기를 공유할 테스트 소유권을 지정한다. release에서 B1은 DEF와 GDS 모두 원본·압축별 시간과 메모리, B2는 기여 도형 수·C 최초 계산·재사용·가시성 변경, 별도 대배열의 계산량과 작은 평탄본 동등성을 기록한다. 모든 도형×모든 칸을 순회하지 않는다. B3도 경로 수·파싱·투영 시간을 남긴다. B:258에 빠진 GDS·활동·CTS를 복구하고 기존 fmt·Clippy·전체 테스트·의존성 무변경·bench 빌드·release 및 musl 검증 결과를 구분한다.

### RB06 · 배선도 트랙별 중단선에 포함한다

**근거** B:5–9,15–20,227–235,258–259, C:35,39–40. `src/tui/app.rs:797–901`, `src/sta/timing.rs:129–382`, `src/phys/die_map.rs:84–108,358–475`.

**재현** B1은 Core 120에 배선 110을 더하면 230줄이다. 배선을 빼고 집계하면 실제 360줄을 넘겨도 경고가 없다. 반대로 C3 파일 이동과 동일한 Wave 2 연결을 두 차례 세면 불필요한 중단이 생긴다.

**수정** 신규 제품 줄은 원인 트랙에 한 번씩만 귀속한다. 순수 이동과 테스트·픽스처는 분리한다. 1.5배는 비교 지점, 3배를 넘으면 중단하고 중복 파서·검사·상태부터 줄인다. 데이터 보호와 기존 회귀는 유지한다. 아래 표의 추정 범위는 검토용이며 중단선을 자동 상향하지 않는다.

## 가드·과설계 감사표

검토 대상은 B:241–253과 본문에 흩어진 조건이다. 이번 검수에서 제품 코드·테스트 추가는 각각 0줄이다.

| 계획 조건 | 실제 도달 상황 | 판정과 사용자 결과 |
|---|---|---|
| B:11–15,31–40 의존성·unsafe·구조체·키·파일 소유권 | 기존 호출자, musl 빌드, 병렬 개발 | 유지. FB01–03의 최소 등록·소유권 변경으로 독립 빌드와 호환성을 지킨다. |
| B:35–40,45–52 레이어·명령·토글 | 분석을 켜거나 숫자키로 숨김 | 유지. 동일 상태에서 배지와 가시성을 결정하고 별도 동기화 플래그는 두지 않는다. |
| B:41–44,90,244 미지원 옵션·출력 보호 | P&R에 분석 파일 전달, 기존 OASIS 또는 원본 경로로 내보내기 | 유지·보완. 입력을 열기 전에 잘못된 조합을 거부하고 덮어쓸 원본을 지킨다. |
| B:59–72,93,244 접미사·손상 검사 | 압축본을 받아 열거나 전송 중 잘린 파일을 열 때 | 유지. 한 겹 판별과 마지막 읽기에서 경로를 알린다. magic 추정·평문 재시도·임의 해제 크기 제한은 제외한다. |
| B:83,88–92 fast 폴백·파일 선별 | 매크로 포함 RTL, 같은 이름의 Flow 산출물 | 유지. 기존 문법 폴백과 원본 경로를 살리고 파일별 중복 수집만 막는다. |
| B:103–128,131,247 128칸·가시성·PG·빈 지도·지연 계산 | 숨긴 금속층, 빈 칩, 대배열, C 재진입 | 유지. 첫 사용 전 빌드 0회, 기여 없으면 그 사실을 표시한다. 로더가 검증하는 참조 순환(`src/phys/gds.rs:463–504`)은 다시 검사하지 않는다. |
| B:107–129,245 u16·999·상위 5개·50% 대안·상대 플래그 | 작은 도형이 많이 겹치거나 배선이 드문 칩 | 누산 손실을 막고 999와 5개는 표시만 제한한다. 50% 대안은 삭제한다. 지원하는 계산이 하나라면 고정 문구로 상대 밀도를 표시한다. |
| B:130,165,220 저밀도 15%·상위 배지·극값 | 희박한 배선과 같은 위치의 여러 핀 | 15% 아래도 옅게 그린다. 순위·통계는 유지하고 같은 자리의 배지만 합친다. |
| B:137–160,167,232 소스·모드·최대값 | 여러 입력, 0회 전이, 요약만 있는 전력 | 소스별 결과와 선택 모드만 유지한다. 빈 지도를 OFF와 중복 표현하지 않는다. 최대가 0이면 중립색, 요약은 수치로 표시한다. |
| B:153–162 주석·스킵·결측·단위 | 도구별 SAIF 확장, TC 누락, 전력 N/A | 유지. 정상 확장은 건너뛰고 구조 오류는 위치를 알린다. `skipped_lines`는 실제 누락 데이터 행을 사용자에게 보여 줄 때만 둔다. |
| B:204–216,246 ideal·경로별 선택값 | 이상 클럭, I/O, 단일 관측, 혼합 경로 | 유지·수정. 명시적 ideal에만 확장 리포트 안내를 낸다. 빈 측정과 실제 0을 구별한다. |
| B:229,234, C:95–104 로딩 조건·취소·캐시 | 큰 입력, 빠른 로드, 비TTY, 파형 이동 | 유지. 작은 입력에는 스피너가 없고 취소·오류 시 터미널이 복구된다. 데이터가 바뀔 때만 집계한다. |

**제외 범위와 결과**

| 계획 | 검토 결과 |
|---|---|
| B:250 압축 include | 유지. 최상위 압축 RTL에서 평문 include를 사용한다. `sv-parser-pp-0.13.5/src/preprocess.rs:677–691`의 읽기 경로는 별개다. |
| B:251 압축 출력 | 유지. `out.svg.gz` 내용은 평문 SVG다. 사용자가 압축으로 오인하지 않게 README에 알리고 FB07의 출력 검증은 지킨다. |
| B:252 FSDB·SHM·EVCD | 유지. 파형 입력으로 VCD를 안내한다. 포맷 전체를 ‘비공개 바이너리’라고 묶는 근거는 빼도 된다. |
| B:253 동적 IR-drop FEM | 유지. 사용자는 입력된 전력과 전이량, 상대 밀도를 본다. 전압 강하는 계산하지 않는다. |

## Core 산정 점검표

B:5–9,258–259 기준이다. 비교 파일은 첫 독립 `#[cfg(test)]` 전까지 빈 줄과 `//` 전용 줄을 뺀 실제 코드 줄 수다. 아래 작업별 범위는 구현 전 추정이다.

| 트랙 | 계획 Core + 배선 | 1.5배 / 3배 중단선 | 근거와 점검 |
|---|---:|---:|---|
| B1 | 120 + 110 = 230 | 180 / 360 | 압축·확장자·EOF 80–120, 연결 110–160 추정. `src/verilog/fast.rs:21–55`와 기존 리더를 유지하면 Core는 타당하다. 계획 합계는 이미 1.92배다. |
| B2 | 780 + 180 = 960 | 1,170 / 2,340 | 격자 300–400, 활동 90–140, SAIF 130–180, 전력 160–230, 양쪽 투영 140–210으로 Core **820–1,160** 추정. `src/phys/die_map.rs:1–549` 455줄, `src/vcd/link.rs:1–162` 134줄, `src/vcd/overlay.rs:1–177` 147줄이다. 기존 링크와 계층 연산 재사용이 관건이다. |
| B3 | 340 + 110 = 450 | 510 / 1,020 | 행 추출 120–180, 집계 80–130, 투영 130–200으로 Core **330–510** 추정. `src/sta/timing.rs:1–445` 380줄, `src/sta/overlay.rs:1–1022` 889줄이다. 두 파서와 이름 해석을 복제하면 340줄이 어렵다. |
| Wave 2 | 배선 약 320 | 별도 Core 없음 | `src/tui/sta_state.rs:1–121`만 94줄이다. FB02·22–24와 명령·도움말·CLI를 나눠 세고 C2 전용 배선은 C2에 귀속한다. 320에 다시 3배를 적용하지 않는다. |

계획상 B1–3 Core 합은 **1,240줄**, 배선은 **400줄**이다. Wave 2와 중복이 전혀 없을 때 단순 합은 **1,960줄**이다. 각 중단선까지의 산술 차이는 130·1,380·570줄이다. 트랙 간 상계 없이 각각 검사하고 실측표에는 Core·배선·테스트·이동을 따로 기록한다.
