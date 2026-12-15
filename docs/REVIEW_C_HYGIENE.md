**판정은 수정 후 착수 권고입니다. 필수 수정 12건(FC01–FC12), 보완 권고 6건(RC01–RC06)입니다.**

# Phase C 정비 계획 독립 검수

먼저 **Wave 1에서 각 브랜치가 실제로 컴파일되는 기준점**을 정해야 한다. C1은 이름이 겹치지 않아도 넷 번호가 바뀐다. C2는 색상 근사 방법과 터미널 소유권, C3는 한 단계 깊어진 모듈의 가시성을 확정하면 현재 트랙 구성을 유지할 수 있다.

| 범위 | 필수 수정 | 보완 권고 |
|---|---|---|
| 병렬 작업과 통합 | FC01–02 | RC02 |
| C1 릴리스·단면·Verilog | FC03–06 | RC01 |
| C2 DieMap·로딩 | FC07–10 | RC03–05 |
| C3 모듈 분리 | FC11–12 | — |
| 공통 실측 | — | RC06 |

## 검수 기준과 확인 범위

- `main dfaf22e`, `v0.5.0` 기준이다. [C](PHASE_C_HYGIENE_PLAN.md)와 [B](PHASE_B_ANALYSIS_PLAN.md)는 작업 트리에 있는 v1.0 계획서다. 숫자는 1부터 시작하는 줄 번호다. 검수 시 두 파일의 Git blob 앞 8자는 각각 `0720e1a9`, `555f06e5`다. `Cargo.toml:1-4,22-37,47-52`에서 Edition 2024, flate2의 rust_backend, unsafe 금지를 확인했다.
- Windows의 기존 debug 테스트 실행 파일 66개를 `--list`로 집계하면 실행 대상 792개, 무시 6개다. 이 중 **76개 통과**를 직접 확인했다. app 29, fast 9, gfx·pixel 5, A3 4, 단면 10, render_v2_visuals 15, 물리 셰이딩 1, Help 3개다. 임시 파일을 만드는 테스트와 재빌드는 생략했다. [같은 커밋의 Ubuntu Release CI](https://github.com/BiteFoundry/sililand/actions/runs/49503715534/job/152409876577)는 794개 통과, 실패 0개, 무시 6개다. OS별 테스트가 다르다(`tests/flow_runner.rs:453,596,803,1038,1291,1377`).
- 기존 바이너리로 80×24 단면과 release 5k를 재현했다. C2 수치는 `shade_uv`의 연산마다 `Math.fround`로 반올림한 메모리 내 비교다. 아래 신규 경로의 재현 절차와 목표 시간은 구현 후 검증할 항목이다. 이번 변경은 검수 문서 1개이며 제품·테스트 추가는 각각 0줄이다.

## 병렬 소유권과 병합 순서

### FC01 · 모듈 등록과 공용 상수를 병합 때까지 미루면 독립 게이트가 막힌다

**근거** C:12-18,29-40, B:15-20,31-40,58-72,164,217-219,257-259. `src/lib.rs:1-15`, `src/phys/mod.rs:4-15,45-50`, `src/sta/mod.rs:5-8,23-26`, `src/scene.rs:130-169`.

**재현** 기준 커밋에서 소유 파일만 수정하면 B1의 `crate::io`, B2의 `phys::congestion`과 `power`, B3의 `sta::{clock_parse,cts}`를 가져올 수 없다. 등록을 생략한 새 파일은 단위 테스트 대상에서도 빠진다. B3가 `LayerId::CLOCK_SKEW`를 쓰면 B2가 끝나기 전에는 빌드되지 않는다. B:166의 `PhysRef::Cell`도 실제 열거형에 없다.

**수정** 공통 기반으로 B1의 실제 `io.rs`와 `lib.rs` 등록, B2의 `scene.rs` 상수·레이어·`is_overlay`를 먼저 반영한다. 빈 모듈이나 임시 상수를 둘 필요가 없다. 이 기준점에서 아래처럼 나누고 C:39의 순서로 병합한다. 공통 기반을 먼저 만들지 않는다면 B2는 B1 등록 후, B3는 B2 상수 반영 후에 독립 게이트를 돌린다고 명시한다.

| 시점 | 편집 소유자와 경계 | 병합 확인 |
|---|---|---|
| Wave 1 C3 → C1 | C3만 `src/tui/app.rs` → `app/*.rs` 이동. C1만 `.github/workflows/release.yml`, `src/tui/cross_section.rs`, `src/verilog/fast.rs`, `tests/a3_palette_lab.rs` 수정 | `src/tui/app.rs:469`에서 부르는 `open_cross_section_at` 서명 유지. C3는 `tui/mod.rs` 무변경 |
| Wave 1 C2 | `phys/die_map.rs`, `render/{pixel,raster}.rs`, `tui/{loading,mod}.rs`, `tests/die_map_perf.rs` | `src/phys/mod.rs:31`은 이미 DieMap을 내보낸다. `halfblock.rs`·`braille.rs`·`gfx.rs` 변경 없이 가능한 범위는 RC03–04 참조 |
| Wave 1 B1 | C:36의 로더와 `main.rs`의 형식 판별. `verilog.rs` 담당, `fast.rs`는 C1 소유 | `sta/{sdc,sdf,timing}.rs`의 읽기만 변경. `.json.gz` CLI 분기와 압축 fast 진입은 통합 게이트로 분리 |
| Wave 1 B2 → B3 | B2가 `lib.rs`에 power, `phys/mod.rs`에 congestion 등록. B3가 `sta/mod.rs`에 두 모듈 등록 | B2·B3는 `PhysRef::Component`와 `Net` 사용. `src/phys/hier.rs:646`의 `array_range`와 `src/phys/cross_probe.rs:242`의 `unescape_def`는 이미 `pub(crate)` |
| 통합 → Wave 2 | 통합자가 `fast.rs`를 한 번 연결. BC-TUI가 분리된 app, `tui/mod.rs`, `main.rs`, C:40의 UI·문서·테스트와 FC02 경로 담당 | `Cargo.toml`·`Cargo.lock` 변경 없음. 버전 갱신은 별도 릴리스 작업. C만 먼저 태그하면 CLI 스피너는 아직 미연결(C:42,95) |

### FC02 · Wave 2에 파형 범위와 샌드박스 변경 지점이 빠졌다

**근거** C:40, B:34,131,160,227-235. `src/tui/waveform.rs:99-132,400-408,457-496,575-615,631-643`, `src/tui/sandbox.rs:76,102,129-150`, `src/tui/app.rs:3104-3147`.

**재현** Lab 6에서 A를 켜고 파형에 포커스를 준 뒤 `+`나 `f`를 누르면 범위는 바뀌어도 `moved=false`여서 `apply_vcd_step`을 건너뛴다. Lab 7의 시뮬레이션은 데이터를 직접 바꾼다. 키 처리만 감시하면 자동 재생·마우스 이동도 새 집계에서 빠질 수 있다.

**수정** `src/tui/{waveform,sandbox}.rs`를 BC-TUI 소유로 추가하거나 두 경로가 공통으로 지나는 갱신 지점을 지정한다. VCD 모드에서 데이터 교체·스텝과 실제 범위 변경에만 집계를 갱신한다. A가 꺼진 상태에서 파형 한 칸 이동으로 레이아웃을 다시 질의하지 않는 기존 테스트를 유지한다. 혼잡도는 `src/tui/flow_session.rs:364-378`에서 이미 바뀌는 `overview_gen`을 활용한다.

## C1 · 릴리스와 첫 화면, 구조 넷리스트

### FC03 · Lab 8은 도크 축에서 세 행을 함께 확인해야 한다

**근거** C:16,53-58,128. `src/lab.rs:431-440,497-500`, `src/tui/app.rs:465-470`, `src/tui/view.rs:54-58,148-157,202-244,264-269,326-332,692-702`, `src/tui/cross_section.rs:48-76,101-105,175-199,307-308,329-346,478-516`.

**재현** `sililand lab xsec --surface halfblock`의 80×24 첫 화면에는 Inspector의 `M1-Via-M2-Via2-M3`가 이미 보인다. 도크 축은 `VIA/M1/LI1/POLY/Si`다. PgUp 한 번이면 M2만 보여 C:58의 OR 조건을 통과한다. 실제로 네 번 올린 뒤 한 번 내렸을 때 다음과 같았다.

| 상태 | `scroll_row` | `first` | 위에서 아래로 보이는 축 |
|---|---:|---:|---|
| 기존 첫 화면 | 0 | 5 | VIA, M1, LI1, POLY, Si |
| 목표 첫 화면과 같은 위치 | 4 | 1 | V3, M3, V2, M2, VIA |
| 여기서 PgDn | 3 | 2 | M3, V2, M2, VIA, M1 |

- 위·아래 각 1행을 빼면 본문 22행, 폭은 `80−22−28=30`이다. 도크 높이 8, 테두리 안 28×6, 라벨 6열과 축 1행을 빼면 plot 22×5, `rows=shown=5`다.
- `fixtures/synopsys/mini_pdk.tf:113-210` 순서에서 사용한 층만 남긴다(`fixtures/layout/alu_sky130.lef:48,86`, `fixtures/synopsys/alu_icc2.def:25-35,67-83,111-116`, `src/phys/def_lef.rs:395,610-624`, `src/phys/cross_section.rs:77-95,112-126,132-147,168-180`). 재료 9층에 Si를 더해 `total=10`이다. met2/via2/met3의 0 기반 stack 인덱스는 4/5/6, 아래에서 센 행은 5/6/7이다. 아래쪽을 숨긴 수가 `scroll_row`이고 위쪽을 숨긴 수가 `first=total−shown−scroll_row`다.

**수정** 전용 생성 경로에서만 플래그를 켠다. `cached` 확인과 크기 검사 뒤 `plot_area`를 설정하고 `cursor_range()`의 닫힌 구간과 겹친 행의 최솟값·최댓값을 구한다. `((lo+hi)/2).saturating_sub(shown/2).min(total-shown)`를 한 번 적용한다. 교차가 없으면 0으로 마친다. `inner.height>=2`이므로 그 위치에서 `plot.height==0` 재검사는 불필요하다. 빈 도크·좁은 첫 프레임에서는 소비하지 않는다.

`tests/a3_palette_lab.rs:25-55,368-406,425-437`의 `H::lesson`은 이미 한 번 그린다. 직접 실행은 그 버퍼에서, `M 8`은 전환 직후 한 번 그린 버퍼에서 `plot.x−6`부터 5열만 읽는다. PgDn 뒤 두 번 그려도 3인지 확인한다. `0×0 → 80×24`에서는 숨은 도크가 Canvas로 포커스를 돌리므로 스크롤 위치 검증과 재포커스 후 키 검증을 나눈다(`src/tui/input.rs:166,490-510`). 일반 `X`의 PgUp 결과 1과 축소 시 포커스 반환은 `tests/cross_section.rs:818-845` 그대로 둔다. `CrossSectionState`는 이미 비공개 캐시가 있고 생성은 `new`에 모여 있어 비공개 플래그가 외부 리터럴을 깨지 않는다.

### FC04 · 암시적 넷과 이름이 달라도 선언 순서가 뒤집힌다

**근거** C:62-70,127. `src/verilog.rs:530-535,586-598,645-660,909-942,971-980`, `src/verilog/fast.rs:577-614,784-786,824-839,1004-1009`, `src/ir.rs:118-122,236-240,299-321`.

**반례** `module m; X u(.A(b)); wire a; endmodule`에서 느린 경로는 선언을 모두 처리한 뒤 연결한다. `nets=[a,b]`, A에 연결된 b의 `NetId`는 1이다. 계획대로라면 `implicit_refs={b}`라서 `a`를 허용하고 `nets=[b,a]`, b의 `NetId`는 0이 된다. `assign y=1'b0; wire a;`나 `buf (y,1'b0); wire a;`도 같다. 기존 `src/verilog/fast.rs:1231`은 뒤에 b까지 선언해 이 차이를 가린다.

**수정** 암시적 넷을 하나라도 생성했으면 이후 새 선언에서 파일 단위로 폴백한다. 가장 작은 구현은 모듈별로 미선언 참조를 한 번이라도 보았는지만 보존하고 다음 선언에서 폴백하는 것이다. 그 경우 관련 없는 미해결 RHS 뒤 선언도 느린 경로를 탄다. 이를 계속 가속하려면 생성 여부와 미해결 RHS 이름만 구분한다. 선언 완료 후의 일반 암시적 넷까지 거절하지 않는다. 위 반례는 `falls_back`, 선언 후 연결만 반복한 5k 축소본은 `parsed_alike`로 전체 Design과 느린 경로 호출 횟수를 비교한다(`src/verilog/fast.rs:1035-1053`).

### FC05 · 초기화 RHS와 축약 포트는 암시적 넷을 생성하지 않는다

**근거** C:63-70. `src/verilog/fast.rs:380,409-415,478-483,690-751,813-839,924-930,965-984,994-1009,1135-1155,1159-1188,1229-1242`, `src/verilog.rs:350-377,575-580,739-748,766-784,916-930,971-980`.

**반례** `module m; wire w=b; wire b; endmodule`의 첫 선언은 **현재 지원한다**. 이름을 `assign`·게이트·인스턴스에서만 추적하면 첫 RHS가 빈 채로 남는다. `module m; X u(.clk); wire clk; endmodule`도 같다. `wire a; X u(a); wire a;`는 미해결 참조가 없어 C:66대로면 허용되지만 C:70은 중복 폴백을 요구한다.

**수정** 참조는 해석 직전, 선언은 `add_net` 직전에 검사한다. 모듈을 바꿀 때 추적을 초기화하고 `seen_connection |= self.declaration(...)?`처럼 연결 사실을 유지한다. `||`로 단락시키면 새 선언을 읽지 않는다.

| 실제 입력 | 추적·회귀 기준 |
|---|---|
| `assign` LHS, 게이트 모든 단자, 명명·위치 포트의 식 | `implicit=true`. 생성이 일어난 뒤의 다른 이름 선언도 FC04 적용. `.A()`, 빈 슬롯, 타입명·인스턴스명·포트 라벨 자체는 제외 |
| `assign` RHS, 선언 초기화 RHS, `.clk` | `implicit=false`. 미해결 이름도 기억한다. 식은 `Expr.names`를 쓰고 `.clk`를 별도로 포함한다. 숫자 선택·연결식은 기존 처리, 식별자 선택은 기존 폴백 유지 |
| `wire a,b;`, `tri`, `supply0/1`, `reg`, `logic` | 각 이름을 검사한다. 변수는 Wire, 나머지는 기존 `net_type` 분류 유지. `wand/wor/uwire/tri*`도 같은 분기에 들어오므로 허용 목록을 명시한다. `A`와 `a`는 구별하고 `\a `와 `a`는 같은 이름으로 비교한다. 상수는 `m.consts`로 제외 |
| 포트·중복·초기화 | 기존 ANSI 검사와 연결 뒤 포트·parameter·localparam 폴백 유지. 중복 제한은 연결 뒤에만 적용한다. 기존 `inout p; tri p;`, `output y; reg [3:0] y;`의 병합, `wire x,w=a&b;`의 마지막 초기화는 유지한다. 새로 여는 구간의 초기화만 폴백한다 |

### FC06 · 압축 fast 진입 시점과 진단 파일명이 서로 다르다

**근거** C:33,36,39-40,68, B:60-72,83,88-94,228. `src/verilog/fast.rs:8-9,21-54,121-144,469-475,1319-1351`, `src/verilog.rs:86-108,164-180,257-297,311-320`, `src/tui/mod.rs:132-145`, `src/main.rs:673-679`.

**재현** `MaybeGzFile`은 `Read`만 구현하므로 `try_parse_reader(open_maybe_gz(...)?, ...)`는 `BufRead`를 충족하지 않는다. `try_parse_file`도 `FastOutcome`을 반환한다. C:39와 B:228은 같은 파일 편집을 두 시점에 배정했다. 또 `bad.v.gz`만 놓고 3행에 문법 오류를 내면 B:88의 `strip_gz` 경로를 `Sources::file`이 디스크에서 다시 찾는다. 파일이 없으면 1행 1열, 동명 평문이 있으면 그 파일 기준이 된다. fast의 span은 원래 `.gz` 경로다.

**수정** C1은 기존 `parse(impl BufRead, &Path, &mut Vec<Module>)`를 `pub(super) fn try_parse_reader(src: impl BufRead, path: &Path, modules: &mut Vec<Module>) -> FastOutcome`으로 바꾸고 파일·문자열 양쪽에서 쓴다. 통합 때 한 번만 `File::open`을 `crate::io::open_maybe_gz`로 교체해 기존 64 KiB `BufReader`를 보존하고 미사용 import를 지운다. 읽기 실패 후 폴백은 전체 해제 오류를 경로와 함께 반환한다. 파일별 `truncate(start)`, 누적 defines, include 설정을 유지한다. 느린 경로는 실제 입력 경로로 `sources.insert_str(path, &src)`와 `parse_sv_str`를 맞춘다. 동명 평문이 있어도 파일·행·열이 같아야 한다. B1 단독에서는 로더의 JSON 동등성을, 통합 후에는 `.v.gz` fast/폴백과 단일·비교 `.json.gz` CLI 분기를 확인한다.

## C2 · 래스터와 대형 파일 로딩

### FC07 · 256칸 단순 조회와 f32 좌표 누적은 각각 1 LSB를 넘는다

**근거** C:17,78-88. `src/phys/die_map.rs:25-38,117-160`, `src/render/pixel.rs:54-71`, `tests/render_v2_visuals.rs:176-212,583-614`. `shade_uv`는 가로 보간 후 세로 보간을 한다. 정규화 나눗셈은 133,137-139행의 네 번이며 팔레트 구간 비율이 별도로 있다.

**재현** 아래는 마지막 알파 255를 생략한 RGB다. 타일 값 순서는 density, stack_height, anisotropy, grating이다. 최근접 표는 `i/255`에서 샘플하고 `round(phase*255)`로 읽었다.

| 입력과 변경 | 원래 값 | 변경값 |
|---|---|---|
| 1×1 타일 `(255,0,0,255)`, `u=0.174, v=0.5`. 위상 0.85656을 218/255로 대체 | (133,97,150) | (135,98,151) |
| 폭 256, 짝수 열 높이 0·홀수 255, 나머지는 위와 동일. 1500열에서 `u=0.5/1500`부터 `1/1500`씩 누적, x=1344, v=0.5. f64 누적 후 변환한 0.89633334와 f32 누적 0.89634323 비교 | (127,97,147) | (125,97,147) |
| 기존 HalfBlock 시험의 (48,48), `u=v=0.9625`, `(248,0,0,0)`. 최근접 표 사용 | (77,93,90) | (78,93,90) |

마지막 사례는 1 LSB 이내여도 기존 `assert_eq!`가 실패한다. `d==0`이면 실리콘 (13,17,26)으로 즉시 돌아가야 한다. 축 인덱스만 clamp하고 angle에는 원래 u/v를 쓴다. 첫 타일에서 `u=−0.1,v=0.5`의 (162,133,138)은 u까지 0으로 바꾸면 (153,119,143)이다.

**수정** 프레임당 한 번 기존 f64 시작점·증분을 그대로 사용해 열마다 f32로 변환한다. 원래 색 계산을 공유하고 네 구간을 직접 선택하는 방식을 먼저 잰다. LUT를 쓰면 인접 값을 보간하고 마지막 구간을 닫는다. 음수 위상과 [반올림으로 1이 되는 나머지](https://doc.rust-lang.org/std/primitive.f32.html#method.rem_euclid)에서 인덱스 256을 읽지 않는다. 0/0.30/0.62/0.85/1 양쪽과 급격한 2×2 경계에서 세로 우선 보간·최종 반올림까지 비교한다. 공개 `shade_uv`의 연산 순서는 유지한다. 범위 밖과 NaN은 공개 함수의 명시된 [0,1] 밖이다. 현재 NaN은 축의 `max(0)` 뒤 밀도가 0이면 실리콘, 양수이면 색 계산의 NaN이 u8로 변환되어 검정이다. 내부 행에 별도 오류 상태를 추가할 이유가 없다.

### FC08 · main에서 호출할 진입점과 터미널 프로브 순서를 하나로 고정한다

**근거** C:34,40,91-105, B:34,228-232. `src/main.rs:9-29,303-309,603-619,636-705,739-791`, `src/tui/mod.rs:4-17,40-48,93-106,167-210,224-244,271-280,447`, `src/render/mod.rs:79,148-182,209-225`.

**재현** `main.rs`는 `sililand::tui`를 가져오는 별도 크레이트다. 비공개 `mod loading`에 선언한 `pub` 함수·상수는 그대로 호출할 수 없다. 기존 `run_with_sim_meta`나 `run_layout_with_options`를 스피너 뒤에 그대로 부르면 Auto/Kitty/Sixel 프로브가 이미 이벤트를 읽은 뒤 실행된다. 앞에서도 호출하면 두 번 질의한다. `run_app` 안에 넣으면 파일 읽기는 이미 끝났다. `Box<dyn RenderSurface>`는 Send 조건도 없다.

**수정** Wave 1은 `tui/mod.rs`에서 선택한 한 진입점과 필요한 타입·상수만 재노출한다. 예를 들어 `pub use loading::{run_with_spinner, LoadOutcome, ASYNC_LOAD_MIN_BYTES};`로 B:229와 맞춘다. `main`에서 쓰는 B1의 `io` 함수도 라이브러리 밖에서 보이는 경로를 제공한다. Wave 2에서는 다음 순서를 공통 본문에 둔다.

1. `open`의 단일 레이아웃·일반 schematic과 `open_layout`의 RTL Split 세 경로에서 옵션 거부를 먼저 끝낸다. 큰 대화형 입력에서만 주 스레드가 `for_surface`를 스피너의 첫 이벤트·화면 진입 전에 한 번 호출한다. 텍스트 표면은 기존처럼 프로브를 생략한다.
2. 작업 스레드는 소유한 입력으로 STA·SPEF·DRC·VCD·compare·RTL·물리 파일과 인덱스·교차 맵 등 해당 데이터만 만든다. `'static` 작업에 `&view.load`를 빌려줄 수 없으므로 입력을 이동하고 `--watch`에 쓸 원래 `LoadConfig`는 보존한다. 렌더 표면, App, watcher 생성은 주 스레드에 둔다.
3. 복구 후 로드 결과를 먼저 확인하고 보관한 caps로 schematic은 `resolve_surface`, layout은 `resolve_pnr_surface`를 쓴다. 기존 공개 함수는 같은 내부 본문으로 위임한다. `run` 등 다섯 서명과 `ViewerOptions`를 유지한다. `App` 생성 후 `run_app` 전에 B2·B3 세터를 호출할 통로도 이때 둔다. `src/main.rs:655,695,783,804`와 `src/lab.rs:436`의 리터럴은 기본값을 채우지만 외부 호출자가 모든 필드를 나열할 수도 있다. `--timing`은 한 번 읽은 원문을 `parse_timing`과 CTS가 공유해야 한다(`src/sta/mod.rs:31-45`, `src/sta/timing.rs:133,441-445`, `tests/tui_sta.rs:125,208`).

### FC09 · 150 ms 전후의 단절, 부분 진입, panic을 취소와 구분한다

**근거** C:96-105,129,133. `src/tui/mod.rs:437-475,667-694`, `src/tui/input.rs:59-64,90-96`, `tests/cli_validation.rs:48-69`, `crossterm-0.29.0/src/event/sys/windows/parse.rs:224-226,287-289`, `ratatui-0.30.2/src/init.rs:554-558`. [Rust의 수신 오류](https://doc.rust-lang.org/std/sync/mpsc/enum.RecvTimeoutError.html), [JoinHandle](https://doc.rust-lang.org/std/thread/struct.JoinHandle.html), [panic hook](https://doc.rust-lang.org/std/panic/fn.set_hook.html).

**재현** 즉시 panic한 작업은 150 ms 전에 `Disconnected`를 돌려준다. 모든 수신 실패를 Timeout으로 처리하면 실패 후 화면을 열고, 루프에서 `try_recv`의 두 오류를 무시하면 계속 돈다. raw 활성화 후 대체 화면 진입이나 `Terminal::new`가 실패하면 뒤늦게 만든 가드는 복구하지 못한다. 작업 스레드의 panic은 대기 중인 주 스레드의 Drop을 실행하지 않는다. 기존 hook은 `run_app`에 들어가야 설치된다.

**수정** 유예 중 `Ok(result)`는 오류도 화면 없이 반환한다. `Timeout`만 화면으로 보낸다. stdin·stdout 한쪽이라도 비대화형이면 이벤트와 화면을 생략한다. 화면 진입 뒤에는 100 ms마다 입력과 결과를 확인한다. `recv`는 `RecvError`, `recv_timeout`과 `try_recv`는 각각 `RecvTimeoutError::Disconnected`, `TryRecvError::Disconnected`가 단절이다. `sync_channel(1)`의 송신자는 작업자만 갖고, 단절 시 화면을 닫고 보관한 핸들을 join해 panic을 재전파하거나 원인이 남는 오류로 돌린다.

- raw 성공 직후 복구 책임을 잡는다. 정상·오류·취소·unwind에서 커서 표시, 대체 화면 이탈, raw 해제를 수행한다. 첫 복구 실패가 나머지 복구를 막지 않게 한다. 기존 `restore_terminal`과 단일 hook을 공유하되 비활성·non-TTY에 제어 문자를 보내거나 hook을 중첩하지 않는다. hook은 unwind보다 먼저 실행되므로 기본 panic 출력 전에 활성 터미널을 복구한다.
- `Press`의 Esc, q, Ctrl+C만 취소한다. Windows의 `Release`와 반복은 무시한다. 유예 중 raw 진입 전 Ctrl+C는 OS 신호 경로다. 취소 시 join으로 기다리지 않는다. 수신자가 사라진 뒤의 `send` 실패를 unwrap하지 않는다. B:229의 단일 `Cancelled`를 유지하면 세 키 모두 정상 반환 0으로 통일하는 편이 간단하다. 130을 구분하려면 키 정보가 필요하다.
- 즉시 성공·실패, Timeout 뒤 성공·실패, 양 시점의 송신자 단절, 대체 화면 진입 실패, Press/Release, 빈 카드 영역을 나눠 시험한다. 유예는 준비된 채널과 짧은 시험용 시간으로 검증하고 실제 터미널에서는 복구 뒤 stderr와 다음 프롬프트까지 본다.

### FC10 · 외부 합성은 스레드 종료만으로 정리되지 않는다

**근거** C:91,98-103,133, B:229. `src/main.rs:265-274,487-493,603-619,680-690,764-779,796-808,992-1001`, `src/tui/mod.rs:117-153`, `src/yosys.rs:659-686,724-734`.

**재현** `sililand big.v --yosys` 또는 `sililand layout chip.def --rtl big.v --yosys`에서 임시 JSON 생성 후 외부 합성 대기 중 q를 누른다. 핸들을 버려도 자식 프로세스 종료와 685행 파일 삭제가 수행되지 않을 수 있다. 일반 Verilog도 정상 파일과 오류 파일을 함께 주면 일부 모듈을 담은 성공 결과가 나와 `eprintln!` 경고가 대체 화면 위에 찍힌다(`src/verilog.rs:104-127`).

**수정** 이번 취소 범위를 프로세스 안에서 읽는 로더로 한정하고 외부 `--yosys`는 기존 동기 실행을 유지하도록 명시한다. 외부 합성까지 즉시 취소해야 한다면 소유한 자식의 종료·회수와 생성 파일 정리까지 별도 산정한다. 결과의 `design.diagnostics`는 복구 후 주 스레드에서 한 번 출력한다. `Err`는 기존 `main() -> Result<()>`로 반환한다. 공유 `load_layout`·`load_design` 내부에 스피너를 넣으면 export·flow·pnr까지 영향을 받는다. lab·export·flow·pnr와 watch 재로드는 기존 진입을 유지한다.

## C3 · app 모듈 분리

### FC11 · 한 단계 내려간 pub(super)는 tui의 형제 모듈에서 보이지 않는다

**근거** C:35,111-118. `src/tui/mod.rs:4,40,472-473`, `src/tui/app.rs:11-21,104-118,182-187,440,611-629,797,1047,1463,1552,1871-1886,1933-1947,2002`. [Rust 가시성 규칙](https://doc.rust-lang.org/reference/visibility-and-privacy.html#pubin-path-pubcrate-pubsuper-and-pubself).

**재현** `app/pane.rs`의 `pub(super) surface`는 app까지만 보인다. `src/tui/mod.rs:472`, `src/tui/palette.rs:235`와 `src/tui/input.rs:180,211,219-220,581`의 접근이 막힌다. `src/tui/view.rs:94,312`의 `pane_optical_active`·`set_canvases`와 `src/tui/cross_section.rs:199,232`의 `set_focus`·`canvas_size`도 같다. `pub use app::PaneState`는 app이 그 타입을 공개 재노출해야 유지된다.

**수정** `src/tui/app/mod.rs`에 `mod pane; pub use pane::PaneState;`를 둔다. 옮긴 항목 중 원래 tui 범위인 `surface/canvas/scene_gen`, `record/step_history/snap_display`와 다른 TUI에서 부르는 App 메서드는 `pub(in crate::tui)`로 유지한다. app 내부 공유만 `pub(super)`로 제한한다. 부모에 남는 App 필드·`Scroll`·`ref_levels`는 기존 범위를 유지한다(`src/tui/input.rs:10`, `src/tui/modals.rs:10`, `src/tui/flow_session.rs:13,373`). `src/tui/sta_state.rs:71-107`에서 호출하는 `refresh_overlays`도 tui 범위다. 기존 `pub(crate)`는 그대로 둔다. 이 조건이면 `tui/mod.rs`를 C3가 편집할 이유가 없다.

### FC12 · private 호출과 테스트의 부모 경로를 함께 옮긴다

**근거** C:113-118. `src/tui/app.rs:47-60,104-130,388-389,559-608,781,789-905,1033-1055,1411-1413,1432-1492,1625-1632,1696-1708,1769,1833-1849,1857-1969,2029-2051,2329,2912,3153-3173`.

**재현** `PaneState`의 공개 재노출만 고쳐도 `blank → PaneState::new`, `requery → layout_rc`, `reload → relayout`에서 private 접근 오류가 남는다. `tests.rs`에 기존 `mod tests {…}`까지 복사하면 `app::tests::tests`가 된다. `use crate::tui::*`로 일괄 교체하면 부모의 비공개 import와 `file_stem` 테스트가 깨진다.

**수정** 같은 파일에 둘 수 있는 항목을 먼저 묶고 경계를 넘는 것만 app 내부에 연다.

| 이동 지점 | 보존할 접근 |
|---|---|
| pane ↔ 생성·탐색·오버레이 | `new`, `place`, `fitted`(테스트 포함), `history`와 `CameraHistory` 자체 및 `size/undo/redo/panning`. `advance_camera/render_camera`와 `camera_differs/step_display/display_camera`는 함께 두면 후자들은 비공개 유지 |
| overlays ↔ navigation | `layout_rc/layout_overlays/layout_drc`는 재질의와 SVG 내보내기가 함께 쓴다. `put_schematic`은 재배치, `cone_seed/pane_cone`는 선택·PG 토글에서도 쓴다 |
| mod ↔ 자식 | `snap_displays`는 fit·reload, `relayout/reset_history`는 reload도 부른다. `file_stem`은 부모에 남기거나 테스트에서 보이게 한다. `last_query`는 부모의 LayoutState에 남으면 자식에서 읽을 수 있다 |

`app/mod.rs`의 `super::resolve_lab_surface`와 `super::describe`는 그대로다. `#[cfg(test)] mod tests;`에는 기존 2031–3422행 본문만 옮긴다. 2043행과 중첩 lab의 3160행 `use super::*`는 각각 app과 tests를 가리킨다. `include!`나 `file!`·`line!` 의존은 없고 픽스처는 `CARGO_MANIFEST_DIR` 기준이다(2075,2084,2590,2674,2848,2956,3061,3170행). 소스 위치는 파서의 `SourceSpan`에서 온다(`src/ir.rs:26-31`, `src/verilog/fast.rs:469-475`). 이전 `app.rs`와 새 `app/mod.rs`를 동시에 남기지 않는다.

## 보완 권고

### RC01 · 다운로드 한 줄만 바꾸고 실제 확인한 범위를 기록한다

**근거** C:49-50,132. `.github/workflows/release.yml:65-88,165-197,199-222,258-297,299-338`, `.github/workflows/ci.yml:26-40`. [기존 v4](https://github.com/actions/download-artifact/blob/d3f86a106a0bac45b974a628896c90dbdf5c8093/action.yml#L42)는 Node 20, [교체할 v8.0.2](https://github.com/actions/download-artifact/blob/9000827ccba6bdab643e8b6fd33ac0654aef8333/action.yml#L11-L52)는 Node 24다. 태그와 고정 SHA의 `action.yml` blob도 일치했다.

**재현·수정** 218행은 `npm-* → dist`, 313행은 `binary-* → release-assets`다. 후자의 SHA와 버전 주석만 바꾼다. [업로드의 archive 기본값](https://github.com/actions/upload-artifact/blob/cf430e030ddbb5b0abf93d22962f4752f3646cd9/action.yml#L48-L53)과 [패턴·병합 구현](https://github.com/actions/download-artifact/blob/9000827ccba6bdab643e8b6fd33ac0654aef8333/src/download-artifact.ts#L157-L198)에 따라 외부 ZIP이 풀리고 타깃별로 이름이 다른 tar.gz 4개와 zip 2개가 한 디렉터리에 남는다. digest 불일치 시 기본 오류를 유지한다. 다음 태그에서 이 6개와 SHA256SUMS·증명을 확인한다.

두 워크플로의 나머지 고정 `action.yml`은 checkout:116, rust-cache:71, setup-node:40, upload-artifact:74, action-gh-release:78 모두 Node 24다. install-action:22와 attest-build-provenance:89는 composite이고 후자의 [내부 attest:103](https://github.com/actions/attest/blob/508db95dd578ae2727ebd6217d5ba78e4fbda05d/action.yml#L103)도 Node 24다. `node-version: 22`는 작업용 Node다. [실제 게시 로그](https://github.com/BiteFoundry/sililand/actions/runs/49503715534/job/152413842700)에서 npm 11.19.1, 안내문 뒤 6개 플랫폼과 루트 0.5.0 게시 성공을 확인했다. 게시 job은 Node 24와 `id-token: write`를 쓰고 npm 토큰 주입이 없다. [npm의 OIDC 조건](https://docs.npmjs.com/trusted-publishers/)과 맞는다. 306행 권한은 별도 증명용이다. 안내문의 전역 배포 여부까지 단정할 근거는 없으며 인증 변경은 불필요하다.

### RC02 · Help의 상대 위치 단언도 갱신한다

**근거** C:40, B:45-52,233-235. `src/tui/palette.rs:162-200`, `src/tui/modals.rs:31-83,180-190`, `tests/tui_lab.rs:602-640`, `tests/tui_labels.rs:128-152`.

**재현·수정** g 앞에 C/A/Y를 넣으면 `Cycle surface == S행+2`가 `+5`로 바뀐다. 기존 palette는 `+1`에 두고 새 세 행도 검사한다. 명령 38→41개, 일반/Lab 본문 51/52행, 첫 행과 마지막 행의 인덱스 차이 50/51, 테두리 포함 높이 53/54로 맞춘다. B/F부터 Search까지의 행 차이는 일반 18, Lab 19다. 두 경우 모두 24행 화면에서 End 후 보인다. `tests/a3_palette_lab.rs:192-193,246-269,290-306`은 Lab 5의 빈 검색에서 마지막 명령을 `Step Sandbox Clock`으로 고정한다. `src/tui/palette.rs:286-296`은 비활성 명령을 표 순서로 뒤에 둔다. Lab 5에서 비활성인 A/Y를 표 끝에 추가하면 C1이 맡은 테스트가 깨지므로 새 명령은 기존 Analysis 그룹 안에 넣는다.

### RC03 · 베젤은 원래 투영 경계에서 한 번만 그린다

**근거** C:78,82-87. `src/render/pixel.rs:32-72,447-476`, `src/render/halfblock.rs:50,86,105`, `src/render/braille.rs:72,92,110`, `src/render/raster.rs:106-139,331-334,351-361,483-490`, `src/render/gfx.rs:217,368`, `tests/render_v2_visuals.rs:583-683`.

**재현·수정** 직접 호출은 `draw_scene`과 `Raster::die` 두 곳이다. HalfBlock은 `FILLS=true`로 점을 찍고 Braille은 같은 함수를 거치되 false라 생략한다. Sixel·Kitty와 공개 래스터 API는 Raster에서 블렌드한다. `c0=−2,c1=6,w=4`의 중간 행은 네 픽셀 모두 내부다. `c0=2,c1=3`인 한 열과 한 행짜리 다이는 양끝을 따로 칠하면 중복된다. 반투명 혼합에서 색이 달라진다.

중심 기준 `ceil(a−0.5)`와 원래 반열린 범위를 유지한다. 빈 교집합은 건너뛰고 위·아래 행은 전체를 한 번만 처리한다. 다른 행은 보이는 원래 양끝과 그 사이를 분리한다. 한쪽만 남은 내부 열도 원래 좌표로 칠한다. `mix=1`과 중간값에서 클리핑·1×N·N×1·1×1·화면 밖·모서리를 기존 단일 루프와 비교한다. `die_view=false`, 숨김·투명 레이어, 확대 시 CAD 전환은 그대로 둔다.

### RC04 · 행 버퍼의 크기와 수명은 실제 호출자 기준으로 정한다

**근거** C:10-12,34,81-87, B:13. `src/phys/die_map.rs:21-22,55-63,90-93,117-129`, `src/render/pixel.rs:174-179,689-715`, `src/render/raster.rs:29-35,65-82,117-139`, `src/render/gfx.rs:103,217,368,442-450,582`, `docs/PHASE_M_MEMORY_PLAN.md:35-40,104-111`.

**재현** 세로 보간용 256×4×4=4,096 B만으로는 픽셀 열 표를 담지 못한다. 64비트에서 튜플을 24 B로 잡으면 1500열의 튜플·u·RGBA가 약 48,000 B다. LUT 3,072 B는 정적 공유가 가능하다. `PixelScratch`만 늘리면 Raster에는 전달되지 않고 Braille에도 필드가 생긴다. `RasterScratch`의 새 Vec는 기존 `clear_graphics`가 해제하지 않는다. 공개 래스터 함수는 호출마다 scratch를 새로 만든다.

**수정** 행마다 할당하지 않는다. 무할당이 조건이면 고정 폭 열 묶음마다 표를 한 번 준비해 모든 행에 재사용하고 f64 진행값을 이어 간다. 프레임 전체 열 표가 조건이면 두 scratch의 최초 할당·폭 증가·재사용을 구분하고 상주량을 잰다. 큰 버퍼 해제가 필요하면 `gfx.rs`도 C2에 배정한다. 1500×900 전체 RGBA 복사본 5.4 MB는 만들지 않는다.

`DieMap` 리터럴은 `tests/phys_die_map.rs:480`, `tests/render_v2_visuals.rs:187`, `tests/tui_smooth_camera.rs:156`, `src/tui/app.rs:2187`, `src/render/labels.rs:1159`에 있다. 필드는 유지한다. 공개 맵은 build의 256 제한이 타입에 없다. 예컨대 257×1 유효 타일은 현재 읽힌다. 고정 배열 밖은 기존 스칼라 경로로 보내고 0차원·타일 부족 시 기존 실리콘 값을 유지한다. 가능하면 `shade_row`와 열 표를 `pub(crate)`로 묶어 서로 다른 길이·외부 인덱스를 받는 공개 API를 피한다. 직접 비교는 모듈 단위 테스트, 통합 테스트는 공개 렌더 결과로 나눈다.

### RC05 · 4 MiB를 판정할 입력 집합을 명시한다

**근거** C:95-105, B:229. `src/main.rs:636-690,739-779,948-970`, `src/verilog.rs:218-255`, `src/tui/mod.rs:65-89,199-208,781-813`.

**재현·수정** 2 MiB RTL과 3 MiB VCD를 함께 열 때 첫 경로만 보면 대상에서 빠진다. 디렉터리의 metadata 길이도 소스 합계와 다르다. 직접 지정한 주 파일과 compare·RTL·lib·LEF·layer-map·분석 입력을 포함하고 `>=4*1024*1024` 경계를 검사한다. 압축은 디스크 크기를 쓸 경우 작은 대형 압축 입력이 동기로 남는다고 명시한다. 크기를 모르는 디렉터리나 gzip은 150 ms 유예를 활용하는 방안도 있다. 크기 산정만을 위한 이중 순회·사전 해제는 피하고 실제 파일 오류는 로더가 보고하게 한다. watch는 원래 디렉터리를 감시해야 새 파일도 잡는다.

### RC06 · release 목표를 같은 작업량에서 비교한다

**근거** C:15-17,61,69-71,86-88, B:257-259. `tests/sim_sandbox.rs:642-687,698,713-720`, `tests/phys_die_map.rs:642-678,712-746`, `src/render/raster.rs:40-82,117-139`, `src/phys/die_map.rs:65-78`, `src/scene.rs:785-792,814-819`.

**재현·수정** 기존 `target/release/deps/sim_sandbox-90bae0f279949561.exe sandbox_release_timing --ignored --nocapture` 세 번의 parse는 756.2/760.8/764.4 ms였다. 771 ms와 같은 규모다. 문자열 생성과 Liberty 로드는 타이머 밖이다. 5천 개 셀이며 5천 줄이 아니다. `cargo test --release --locked --test sim_sandbox sandbox_release_timing -- --ignored --nocapture`에서 같은 기계의 반복 중앙값과 폴백 0회를 함께 확인한다. 출력만으로는 30 ms 초과 시 테스트가 실패하지 않는다.

기존 104k 시험은 HalfBlock 프레임과 독립 `shade_uv` 표본을 잰다. 새 목표 8 ms는 픽셀당 약 5.93 ns다. `Rect::new(0,0,150,45)`, 글꼴 (10,20), 기본 카메라, bounds (0,0)–(150,45), 빈 scene에 밀도 있는 256×256 맵, `die_view=true`, `mix=1`로 1500×900 전체 출력과 내부색을 확인한다. `FrameContext::default()`는 die를 끄므로 빈 배경만 재도 통과할 수 있다. 공개 래스터의 생성·채움·블렌드 포함 시간과 scratch 재사용 시간을 구분하고 부분 클립·중간 mix는 별도 비교한다. 준비·정답 비교·인코딩을 타이머에서 빼고 예열 후 반복 중앙값을 기록한다. 변경 전 동조건 기준값이 없어 8 ms 달성 여부는 실측으로 결정한다.

## 가드·과설계 감사표

### Added Guards

| 검사·상태·폴백 | 정상 도달 조건 | 판단과 사용자 결과 |
|---|---|---|
| v8 digest 검사·기존 OIDC | 릴리스 아카이브 다운로드·게시 | 유지. 손상 시 게시용 증명 생성을 멈춘다. 별도 토큰·재시도 추가 없음 |
| `center_cursor_layer` | Lab 8 직접 실행·피커, 첫 도크가 좁을 때 | 유지. 그릴 수 있는 첫 도크에서 한 번만 소비한다. 일반 X와 수동 스크롤은 유지 |
| 캐시·크기·범위 clamp·교차 없음 | 축소·확대, 빈 열 | 기존 검사 재사용. 보이는 범위로 제한하고 빈 열은 0 유지. 중복 높이 검사 삭제 |
| `seen_connection`·미해결 이름·암시적 생성 | 연결 뒤 선언, 전방 참조 | 모듈 단위 최소 상태만 유지. 애매한 파일은 같은 IR을 만드는 sv-parser로 처리 |
| 포트·상수·중복·초기화·미지원 문법 | ANSI 오류, 늦은 포트, 복합 선언 | 기존 허용 입력 보존. 신규 구간만 제한해 기존 합성 파일의 불필요한 폴백 방지 |
| reader 오류·파일별 롤백 | 여러 입력 중 하나가 깨짐 | 이전 모듈 유지. 손상 gzip에는 경로 있는 오류. 이중 버퍼·재파싱용 별도 캐시 제외 |
| LUT·행 표·`d==0`·축 경계 | 고해상도 다이, 빈 실리콘, 가장자리 | 셰이딩에 필요한 표만 사용. 색 오차가 큰 최근접 표 제외. NaN 전용 UI·입력 거부 없음 |
| 맵 크기·클립·베젤·mix | 축소로 한 점만 남음, 부분 이동, CAD·숨김 | 기존 색과 한 번의 블렌드 유지. 고정 버퍼 때문에 정상 맵을 거부하지 않음 |
| 4 MiB·150 ms·100 ms·TTY | 작은 입력, 빠른 대용량 입력, 파이프 | 크기는 시작 기준, 유예는 표시 기준, 틱은 갱신 간격이다. 파싱 제한시간 없음 |
| `Ready(Result<T>)/Cancelled`·키 종류·송신 단절 | 성공·오류·사용자 취소, Windows 키 뗌 | 명시적 키만 취소. 단절은 실패로 전달. 상태 조회·진행률 추정·대기 재시도 제외 |
| raw·대체 화면 가드와 panic hook | 취소, 터미널 설정 실패, 작업자 panic | 활성 세션만 복구. 평문 오류와 정상 프롬프트 유지. 취소 시 무기한 join 금지 |
| 외부 Yosys 경계 | `--yosys` 합성 | 동기 유지안에서는 기존 정리가 끝날 때까지 기다린다. 외부 작업을 취소했다고 표시하지 않음 |
| C3 가시성·재노출 | 기존 TUI 호출·외부 Rust import | 모듈 범위만 조정. 새 상태·중복 래퍼·공개 필드 추가 없음 |

### Left Out과 결과

- npm 인증과 `ci.yml`은 유지한다. 313행의 Node 20 런타임만 교체한다.
- 파서 취소 토큰과 작업 관리자는 두지 않는다. CLI 취소는 프로세스 종료로 끝나며 라이브러리에서 취소 결과만 받으면 작업 스레드는 계속 돌 수 있다.
- 범용 스레드 풀, 로드 완료 영수증, 추가 Cargo 의존성은 없다. 기존 watch 로더의 디바운스와 최초 로드는 분리한다.
- C3의 로직 변경과 새 분석 상태는 제외한다. Wave 2에서만 분석 세터와 CLI를 연결한다.

## Core 산정 점검표

C:5-18,34-40,81-105,113-118과 B:5-9,257-259 기준이다. 아래는 구현 전 검수 추정이다. **중단선은 Core와 배선·가드를 합한 제품 변경량**에 적용하고 테스트와 순수 이동은 별도로 센다. 3배까지 채우지 않는다.

| 트랙 | 계획 Core / 3배 중단선 | 검수 추정과 판단 |
|---|---|---|
| C1 | 60 / 180줄 | SHA 1 + 단면 14–20 + 파서 30–45 = 45–66줄. reader와 호출 배선 5–12줄을 더해도 타당하다. 넷 재번호화나 별도 2차 파서는 불필요 |
| C2 | 240 / 720줄 | 행 계산 60–85 + 클립·블렌드 40–60 + 채널·이벤트·복구 75–105 + 카드 20–30 = 195–280줄. 주 스레드 진입·배선 45–80줄 별도 집계. 240줄은 가능한 추정이다. 자식 프로세스 취소는 포함하지 않았다 |
| C3 | 신규 로직 0 / 이동 별도 | 원본 3,423줄, C:113-117 합계 3,100줄로 323줄 차이다. 1–2028행과 테스트 2029–3423행(1,395줄)을 기준으로 누락을 확인한다. 0×3 대신 모듈 선언·import·재노출·가시성·들여쓰기 외 동작 변경 0건을 확인한다 |
| Wave 2 | B:9 전체 배선 약 320줄 | C2의 CLI 배선을 한 번만 센다. B1 확장자·B2/B3 옵션·세터·파형·Help까지 섞이는 만큼 작업별 증감을 기록한다. 공통 기반은 원래 B1/B2에 귀속한다 |

브랜치별로 `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`를 실행한다. C3는 `tui::app::tests` 29개와 공개 import를 비교한다. 새 파일이 누락되지 않도록 추적 파일 목록도 확인한다. 통합 후 `cargo bench --locked --no-run`, `cargo build --release --locked`와 RC06의 실측을 분리한다. 의존성 무변경은 브랜치 기준점과 `Cargo.toml`·`Cargo.lock`을 직접 비교한다. 작업 트리의 `git diff`만 보면 이미 커밋된 차이를 놓칠 수 있다.
