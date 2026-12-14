# Phase S3 계획 독립 검수

## 핵심 판정

**검수를 마쳤다. S3 v1.0은 수정 후 착수한다.** 발견 13건 중 필수 수정은 8건(1·2·4·5·6·7·11·13), 구현 전 보완은 5건(3·8·9·10·12)이다. S3.0 → A·B·C·D 병렬 → S3.2 순서를 유지하고, 분기 전에 동시 로드 경로와 독립 테스트 범위를 확정한다. 현재 계획대로면 매핑이 빠져도 GDS가 열리고, 정상 SPEF에서 저항이 틀리며, 숫자키로 한쪽 화면만 꺼질 수 있다.

**검수 기준**은 Windows의 `main@28e1c5d`다. S1~S4는 작업 트리의 계획서이며 S1·S2 구현과 `fixtures/synopsys/`는 아직 없다. 아래 S1~S4 줄 번호는 각 `docs/PHASE_Sn_PLAN.md`를 가리킨다. Rust 2024와 `unsafe_code = "forbid"`는 맞고 기존 의존성으로 구현할 수 있다. (S3:3-14, `Cargo.toml:4`, `Cargo.toml:23-41`, `Cargo.toml:51-52`, `src/phys/mod.rs:4-25`)

**현재 기준선**에서 `cargo fmt --check`, `cargo clippy --locked --offline --all-targets -- -D warnings`, `cargo test --locked --offline`, `cargo bench --locked --offline --no-run` 모두 통과했다. 전체 315개 성공, 기존 외부 도구 실행·픽스처 재생성 3개 제외다. 이 중 `phys_def_xprobe` 19개, `pnr_def_bridge` 9개, `phase4_integration` 12개가 모두 성공했다. S3 병합 뒤에도 이 40개를 무변경으로 실행한다. (`tests/flow_runner.rs:1406`, `tests/phys_gds.rs:214`, `tests/yosys_netlist.rs:728`)

## 착수 전에 고칠 항목

### S3.0 · 선행 계약과 병렬 분기

1. **[필수] S1·S2·S3 옵션을 한 앱에 함께 넣는 호출 경로가 빠졌다.** 현행 `LoadConfig`는 5필드다. S1은 `lib`를 더해 6필드로 만들고 `run`·`run_layout`·`run_flow`에 `show_pg`를 붙인다. S2·S3의 ‘5필드 유지’는 S1 병합본과 충돌한다. S2의 `run*_with_sta`와 S3의 `run*_with_spef` 중 하나를 택하는 분기로는 S4가 요구하는 동시 입력을 전달할 수 없다. (S1:72,143, S2:68-72,196, S3:108-112,252-257, S4:163-168, `src/tui/mod.rs:42-65`, `src/tui/mod.rs:103-146`)

   **권고안**은 S2의 시작 경로에서 `ViewerOptions` 하나로 실제 병합된 PG·STA 옵션과 SPEF를 함께 받는 것이다. S1·S2에서 이미 공개한 함수는 같은 초기화 경로에 위임하고 S3 전용 진입점 두 개는 생략한다. `App::set_spef`는 헤드리스 테스트에도 쓴다. 기존 terminal probe·watcher·`run_app`을 한 번만 거치고 S4에서 DRC를 추가한다. 아직 없는 기능의 필드와 조합별 래퍼는 만들지 않는다.

2. **[필수] S3.0의 컴파일과 D의 독립 테스트를 구분한다.** `pub(crate) resolve_def_with_default`의 최초 소비자는 C다. 사용처 없이 먼저 선언한 최소 예제는 `rustc --edition=2024 --crate-type lib -D warnings`에서 `dead_code`로 실패했다. 현행 `resolve_def`의 미등록 경로가 이 메서드를 사용하도록 하고, `from_toml`에서 실제로 `from_specs`를 호출한다. 사용하지 않는 스텁을 위해 lint를 끄지 않는다. (S3:69-74,123-134,193-201,240-241, `src/phys/pdk.rs:92-132`, `src/phys/pdk.rs:164-179`)

   빈 오버레이 스텁으로 D가 양쪽 도형의 생성·제거를 검증할 수 없다. D는 `from_nets`를 이용해 상태·배지·Inspector·도움말을 검증하고, 실제 도형은 B에서 기존 `alu_sky130.def`로, 양쪽 토글은 S3.2에서 실제 네 파일로 검증한다. A도 C의 새 DEF를 기다릴 필요가 없다. S3.0에서 적용·제거 함수의 실제 인자와 반환형, 계층 접두어, 물리 레이아웃 및 선택적 xprobe 전달 방식을 적는다. (S3:145-150,200,214,227-228,254-257,269, S2:146, `fixtures/layout/alu_sky130.def:29-56`)

### S3-A · PDK와 학습 파일

3. **[보완] 단일 파일별로 얻을 수 있는 정보를 구분한다.** `--layer-map`은 파일 하나를 받는다. S3에서 두 파일을 함께 요구할 이유는 없다. 기술 파일의 층 번호와 stream 번호가 다를 수 있다. `.tf`의 고유 색과 별도 stream 대응을 동시에 복원하려면 양쪽 정보가 필요하므로 동시 병합을 뺀 범위를 유지한다. (S3:22,49,69-82,183,211-214, `src/main.rs:185-211`, [Milkyway 기술 파일의 Layer·Color](https://www.scribd.com/document/1024020657/Milkyway-Environment-Data-Preparation-User-Guide-a-2007-12), [IC Compiler의 Milkyway 매핑 문법](https://studylib.net/doc/28585734/user-guide-icc2))

| 입력 | 권장 계약과 사용자 결과 |
|---|---|
| `.toml` | `from_toml_file`의 Generic 표기, 경로를 포함한 오류, 빈 목록·층별 빈 GDS 거부를 보존한다. 이 제약은 TOML 입력에 있다. 스택 자체는 이름만 있는 층도 담는다. (`src/phys/pdk.rs:39-62`, `src/phys/pdk.rs:89-109`, `src/phys/pdk.rs:135-142`, `src/phys/pdk.rs:164-179`) |
| `.tf` | 이름·색·마스크 별칭만 있으면 DEF/LEF 이름으로 등록하고 GDS 인덱스에는 넣지 않는다. 가짜 0/0을 만들지 않는다. 학습 파일은 `layerNumber`와 stream 번호가 같은 예로 한정하고 `dataType` 생략 시 0이라는 규칙을 명시한다. 숫자와 이름으로 참조한 같은 `Color`는 같은 RGB를 쓴다. |
| `.map` | 이름형 MW 층별로 오른쪽 stream 쌍을 모은다. 색·z는 이름 기반 팔레트와 최초 등장 순서로 정한다. 숫자형 MW 층만 있으면 숫자명으로 표시하며 대응 DEF 이름은 추측하지 않는다. `D/T/A`는 지원 부분집합이다. 로더는 도형 종류를 키로 쓰지 않으므로 서로 다른 층이 같은 쌍을 요구하면 둘을 명시해 실패한다. (`src/phys/gds.rs:344-370`) |

   모든 형식에서 다른 층의 동일 쌍·대소문자 무시 본명 충돌은 오류, 같은 층의 반복은 허용한다. `.tf`는 본명을 먼저 확보하고 남은 `maskName`만 최초 층에 배정한다. 앞선 별칭이 뒤의 본명을 가로채지 않는다. 이 처리를 A에 두면 공용 빌더의 `strict_aliases` 분기는 필요 없다. (`src/phys/pdk.rs:112-130`, `tests/phys_hier_perf.rs:290-323`)

4. **[필수] 두 미니 PDK에 `diff`가 빠졌다.** `sample_chip.gds`의 실제 다섯 쌍은 `65/20 → diff`, `66/20 → poly`, `68/20 → met1`, `68/44 → via`, `69/20 → met2`다. S3 목록대로면 `65/20`이 자동층 `L65/20`으로 조용히 열린다. 두 파일에 다섯 쌍을 명시하고 각각 이름·색을 검사한다. `.map`의 `68/16`·`68/5`는 별도 조회로 같은 `met1` ID인지 본다. 로더별 복제와 미등록 쌍의 결정적 색은 유지한다. (S3:49,158-159,214, `tests/phys_gds.rs:94-126`, `tests/phys_gds.rs:284-293`, `src/phys/presets/sky130.toml:19-27`, `src/phys/presets/sky130.toml:53-71`, `src/phys/pdk.rs:151-159`, `tests/phys_hier_perf.rs:259-286`)

### S3-B · SPEF 수치와 메모리

5. **[필수] `*RES`의 마지막 토큰 규칙은 정상 입력에서 오집계한다.** `1 *7:1 *7:2 0.56 // metal 4`에서 마지막 토큰은 4다. 값이 다음 줄에 오거나 한 줄에 저항 두 개가 오면 행 단위 집계도 깨진다. `read_line`은 버퍼로 쓰고, 따옴표·이스케이프 밖의 `//`와 `/* … */`를 처리한 토큰을 줄 경계 너머까지 소비한다. `*D_NET` 다음 이름과 총 C, `*RES` 안에서는 번호·노드 두 개 다음 값만 읽는다. 선택적 `*SC` 계수는 제외한다. `*END`에서 넷을 확정하고 `*R_NET`과 상세 섹션은 다음 경계까지 건너뛴다. (S3:85-89,180-181,225, [IEEE P1481 초안 §9.3의 주석·단위·분포 넷 문법](https://studylib.net/doc/25792412/spef-syntax))

   `*NAME_MAP` 구간에서만 `*번호 이름`을 저장한다. `*7:1`은 노드다. 미정의 넷 인덱스, 잘린 저항 레코드·누락된 종료는 줄과 원인을 알려야 합계 0으로 오인하지 않는다. `*DIVIDER`, `*DELIMITER`, `*BUS_DELIMITER`는 각각 계층·노드·비트 구분에 쓴다. 이스케이프된 구분자는 분할하지 않는다. `delimiter`는 파싱에만 쓰면 공개 요약에 저장할 필요가 없다. (S3:23,87-90,200,225-226)

6. **[필수] 단일 패스의 메모리 조건을 고친다.** 넷 한 개에도 인스턴스·핀 이름이 많이 매핑될 수 있다. 최대 저장량은 넷 요약·검색 인덱스, 이름표와 보관 문자열, 가장 긴 입력 줄에 비례한다. `O(nets)`를 ‘상세 CAP·RES 행 수에 비례하는 배열 없음’으로 바꾼다. 큰 CAP 입력과 큰 이름표 입력의 비용은 다르다. 순위 정렬은 넷 수 N에 대해 O(N log N)이다. (S3:50,85-90,200,225-228)

   환산은 C와 R 모두 선언 배수와 삼중값의 가운데 값을 적용한다. `1 PF × 0.185 = 185 fF`, `1 KOHM × (0.56 + 0.56) = 1120 Ω`이면 `0.5 × 1120 × 185 × 10⁻³ = 103.6 ps`다. `1 FF`·`1 OHM`으로 같은 값도 확인한다. `*CAP`은 다시 더하지 않는다. 분기·병렬망에서 ΣR은 경로별 등가 저항과 다르므로 화면에는 ‘배선 0.5ΣR·C 근사’로 표시한다. PF/FF·OHM/KOHM 외 단위는 S3 확장으로 구분하고 `MOHM`은 대문자 M을 메가(10⁶)로 해석한다고 명시하는 안을 권한다. 제안 순위는 정렬 후 0부터 센 i에 대해 `100 × (N−1−i)/(N−1)`, 단일 넷은 100이다. (S3:86-90,160,180-181,225-226, [SPEF 단위 및 par_value 문법](https://studylib.net/doc/25792412/spef-syntax))

### S3-C · DEF/LEF 호환성

7. **[필수] 원본 이름, 넷의 동일성, 화면 표기를 분리한다.** S3가 짚은 `inst_name` 외에 `tests/phys_def_xprobe.rs:49-54`와 `tests/phys_def_xprobe.rs:986-1009`도 원문 `data\[0\]`으로 정확 조회한다. `add_net`에는 원본을 넘기고 `PhysNetMeta.net_name`·`PhysComponentMeta.inst_name`을 유지한다. `MUSTJOIN`은 계속 건별로 발급한다. (S3:98-105,237,243, `src/phys/def_lef.rs:393-410`, `src/phys/def_lef.rs:507-515`, `src/phys/def_lef.rs:577-585`, `tests/pnr_def_bridge.rs:465-472`)

   `unescape_def` 결과 전체를 `net_id` 키로 쓰면 `u_alu\/y`와 `u_alu/y`가 한 넷이 된다. `BUSBITCHARS "[]"`에서 리터럴 `a\[0\]`과 버스 비트 `a[0]`도 구별된다. PINS와 NETS에서 같은 원문을 쓰는 예로 바꾸고 원문 키를 유지한다. 학습용 혼용 표기가 필요하면 정확 일치 후 유일한 후보에만 연결하는 호환 규칙을 별도로 명시한다. `cuts`는 이미 홀짝 이스케이프를 구별한다. 원문에서 먼저 계층을 나누고 각 조각과 라벨을 한 번만 풀어 `\\`를 한 문자로 남긴다. RTL 이름에는 S1 정규화를 중복 적용하지 않는다. (`src/phys/cross_probe.rs:50-65`, `src/phys/cross_probe.rs:83-110`, `src/phys/cross_probe.rs:173-193`, `src/phys/cross_probe.rs:217-235`, [DEF 5.8 이름과 Verilog 대응](https://coriolis.lip6.fr/doc/lefdef/lefdefref/DEFSyntax.html))

   보존할 결과는 `u_dec\/x → PhysicalCell`, `u_alu/u_add\/0 → u_alu`(상위 소유자), `u_alu/y\[0\] → alu_core.y`(현행 버스 조회)다. `alu_core`에는 `u_add/0` 인스턴스가 없다. 서로 다른 물리 비트가 같은 RTL 버스에 매칭돼도 물리 ID는 따로 둔다. (`fixtures/verilog/02_alu_hier.v:36-45`, `tests/phys_def_xprobe.rs:629-650`, `tests/phys_def_xprobe.rs:699-745`, `tests/phys_def_xprobe.rs:777-804`, `tests/phys_def_xprobe.rs:865-900`)

8. **[보완] 끝단마다 생략·명시 0·양수를 구별한다.** 현재 `point`는 세 번째 값을 버리고 `net`은 사방을 반폭만큼 늘린다. DEF 5.8에서 일반 배선의 기본 연장은 반폭, 특수 배선은 0이다. 기존 `SPECIALNETS` 양끝 생략은 호환 규칙으로 반폭을 유지한다. 한 끝만 명시한 특수 배선은 생략한 끝을 0으로 정하는 안을 권한다. (S3:97,104,242, `src/phys/def_lef.rs:413-433`, `src/phys/def_lef.rs:632-665`, [DEF 5.8 Regular Wiring·Special Wiring](https://coriolis.lip6.fr/doc/lefdef/lefdefref/DEFSyntax.html))

   폭 480 DBU, 1000 DBU/μm, (0,1000)→(10000,1000)이면 양끝 생략은 `[-0.24,0.76,10.24,1.24]`, 양끝 0은 `[0,0.76,10,1.24]`다. 역방향과 수직도 시작·끝 값이 각 점을 따라야 한다. 배선에서만 이전 점과 ext를 보관하고 `*`는 좌표만 재사용한다. `NEW`·새 배선은 둘 다 초기화한다. 폭 0은 비아 위치만 남긴다. 현행 `+ SHAPE`·`+ MASK` 소비, 절대 `+ RECT`와 상대 패치 `RECT` 처리를 재사용한다. (`src/phys/def_lef.rs:591-635`, `tests/phys_def_xprobe.rs:212-218`, `tests/phys_def_xprobe.rs:1108-1151`)

9. **[보완] 새 구문은 실제로 그리는 도형과 사용층을 기준으로 검증한다.** 기존 세 타깃에 새 `ROW`·`BLOCKAGES`·`VIAS` 선언을 읽는 사례는 없다. 선언이 없는 파일에서는 층·도형을 추가하지 않으면 된다. 위험 지점은 공유 파서, 미정의 비아, 원문 이름, 사용층 목록이다. 현재 `parse_def`는 이 세 구문을 건너뛴다. `ROW`는 단수 최상위 문장이고 나머지 둘은 `section` 대상이다. (S3:101-104,239-244, `src/phys/def_lef.rs:275-322`, `fixtures/layout/alu_sky130.def:1-58`)

| 구문 | 필요한 처리와 종료 조건 |
|---|---|
| `ROW` | `Stmt::array`는 STEP을 필수로 읽는다. 선택적 DO·STEP을 분리하고 수평 길이는 `(nx−1)×sx + site 폭`, 수직은 Y 방향으로 계산한다. STEP이 없으면 SITE 크기로 이어 붙인다. 기존 LEF에는 SITE가 없다. 실제 명령은 인접 행 피치, 단일 행은 계획의 1 μm 가이드가 된다. 폭도 모르면 반복점 범위만 가이드로 표시한다. SITE 크기를 주는 작은 테스트로 μm/DBU와 N·FS를 확인한다. (`src/phys/def_lef.rs:34-63`, `src/phys/def_lef.rs:870-877`, `fixtures/layout/alu_sky130.lef:1-132`) |
| `BLOCKAGES` | 한 항목의 여러 RECT/POLYGON을 모두 소비한다. 표준 예는 PLACEMENT에 RECT, LAYER에 RECT/POLYGON을 쓴다. PLACEMENT POLYGON은 확장으로 구분한다. `rows`·두 blockage는 실제 도형 생성 시 사용자 정의 우선, 없으면 z=2·4·5로 등록하고 `push`로 사용층에 넣는다. `ref_id: None`으로 선택을 가로채지 않는다. (`src/phys/def_lef.rs:344-361`, `src/phys/pdk.rs:181-191`) |
| `VIAS` | 현재 방향은 소비만 하고 DO는 이미 전개한다. 정의된 비아는 로컬 RECT/POLYGON을 보존한다. 생성형은 ROWCOL의 열 수가 X, 행 수가 Y다. 컷 피치는 CUTSIZE+간격이고 배열 중심 기준 두 금속 외곽에 ENCLOSURE를 더한다. ORIGIN 이동 → 방향 변환 → 배치점 및 DO 오프셋을 적용한다. 2×2는 배치 한 번에 컷 4개와 금속 2개이며, 비대칭 예로 회전도 확인한다. 각 도형을 같은 `PhysRef::Net`으로 `push`해 bbox에 넣는다. 미사용 정의는 그리지 않고 미정의 참조만 기존 마커로 남긴다. (`src/phys/def_lef.rs:350-361`, `src/phys/def_lef.rs:670-722`, `src/phys/def_lef.rs:733-744`, [DEF 5.8 Rows·Blockages·Vias](https://coriolis.lip6.fr/doc/lefdef/lefdefref/DEFSyntax.html)) |

기존 회귀 기준은 미정의 비아 2×3의 6개 위치·`via1 FS` 마커 1개·MUSTJOIN 2개, 3개 PDK 왕복의 넷별 도형·층·경계와 무LEF 컴포넌트 마커, Split 선택과 DEF SVG의 80:50 비율이다. (`tests/phys_def_xprobe.rs:1132-1161`, `tests/pnr_def_bridge.rs:295-355`, `tests/phase4_integration.rs:420-478`, `tests/phase4_integration.rs:719-738`)

### S3-B·D · 오버레이와 Inspector

10. **[보완] Split 화면과 전체 SVG가 가진 넷 참조가 다르다.** 화면의 `query_viewport`는 xprobe를 받는다. 매칭된 넷은 대개 `Net`이고, 같은 이름의 포트는 역방향 목록도 공유한다. 대응 넷이 없는 포트는 `Port`, 미매칭은 `PhysicalNet`이다. 전체 `export_scene`은 항상 xprobe 없이 걷는다. (S3:92-93,111,227, `src/phys/hier.rs:35-47`, `src/phys/hier.rs:60-83`, `src/phys/hier.rs:162-168`, `src/phys/cross_probe.rs:104-120`, `src/phys/cross_probe.rs:151-156`, `src/phys/cross_probe.rs:180-193`)

    Split에서 서로 다른 두 비트가 한 RTL 버스로 접히면 화면은 최악 비트 색을 공유한다. Split의 `e`도 같은 결과를 원하면 `PhysicalNet → xprobe.resolve → rtl_to_phys`로 같은 대표를 고른다. 단독 DEF와 CLI 물리 SVG는 물리 비트별 값을 사용한다. `phys.net(id)`로 희소 ID도 읽는다. GDS에는 넷과 도형별 넷 참조가 없어 물리 RC를 칠할 수 없다. 적용 범위는 RTL과 넷이 있는 DEF로 적고 GDS와 RTL을 함께 열면 회로도·요약을 유지한다. (`src/tui/app.rs:813-826`, `src/phys/mod.rs:413-419`, `src/phys/gds.rs:208-220`, `src/phys/gds.rs:365-370`, `tests/phys_gds.rs:280`)

    이름은 정확 일치 → 버스명에서 최악 비트 → 요청 비트에서 실제 기본명 순으로 조회한다. 누락된 비트를 이웃 비트로 바꾸지 않는다. 하위 경로는 인스턴스명과 구분자로 만들며, 상위 넷을 클릭하면 선택 참조의 모듈을 쓴다. `PhysicalNet`·Chip은 Inspector가 일찍 반환하므로 그 경로에도 수치·상위 3개를 붙인다. (`src/tui/app.rs:403-426`, `src/tui/inspector.rs:62-80`, `src/tui/inspector.rs:102-138`, `tests/phase4_integration.rs:784-835`)

11. **[필수] `max_layer_z + 10`은 저장소의 사용자 맵에서 넘친다.** 기존 테스트는 z=2,147,483,640과 미등록 층의 `i32::MAX`를 허용한다. RC를 벗긴 뒤 물리층만 대상으로 `saturating_add(10)`을 쓰고 동률이면 뒤에 추가한다. STA·DRC까지 최대값에 포함하면 재적용 순서에 따라 RC가 다른 강조를 덮는다. 기본 스택에서는 물리층 → RC → ClockTree(900) → TimingPath(950) → DRC(1000) 순서를 고정한다. (S3:93, S2:46, S4:80, `src/phys/pdk.rs:194-197`, `tests/phys_hier_perf.rs:188-232`, `src/scene.rs:548-563`)

    `design_ref: None`은 hit-test와 순환 선택을 통과한다. 선택 시 렌더러는 그 복제본을 흐리게 그리고 원본 강조선 위에 덧칠할 수 있다. 선택 ID와 눈에 보이는 강조를 따로 확인한다. SVG는 빈 층도 그룹을 쓴다. 이름을 `ParasiticRC`로 고정하고 어두운 테마에서 해당 그룹 내부의 실제 선·면과 열색까지 본다. Plotter는 단색이다. (S3:65-66,269, `src/scene.rs:566-579`, `src/tui/input.rs:435-448`, `src/render/box_tui.rs:61-74`, `src/render/box_tui.rs:198-233`, `src/export/svg.rs:117-157`, `src/export/svg.rs:436-441`)

12. **[보완] 같은 카메라·같은 선택에서 SPEF만 바뀌는 경우를 명시한다.** 현행 `QueryKey`는 창·줌·깊이·overview 세대만 보며 같은 영역에서 즉시 반환한다. `InspectorKey`는 선택·경로·overview 세대만 본다. `set_spef`에서 `inspector_cache`를 비우고, 설정과 `w`에서 `last_query = None` 후 물리 창을 재조회한다. 회로도는 처음 만들어진 장면에도 적용하고 변경된 양쪽의 `put_scene` 또는 `touch`로 세대를 갱신한다. Inspector 수치가 항상 보이면 `w`로 스크롤을 초기화할 이유가 없다. (S3:109,254-256, `src/tui/app.rs:59-70`, `src/tui/app.rs:207-225`, `src/tui/app.rs:305-324`, `src/tui/app.rs:471-517`, `src/tui/inspector.rs:24-49`, `src/render/mod.rs:58-66`)

    S1의 PG 재구성·S2 경로 변경·드릴다운·RTL reload에서 활성 오버레이를 다시 붙인다. 현행 reload는 왼쪽 재배치 뒤 xprobe를 갱신하므로 왼쪽은 새 경로와 이름으로 해석한다. RTL ID를 저장하지 않는다. 기존 STA 세대를 보존하고 동일 변경을 위한 별도 세대와 캐시 초기화를 중복하지 않는다. (S1:74, S2:59-61, S4:151, `src/tui/app.rs:661-675`, `src/tui/app.rs:708-722`, `tests/phase4_integration.rs:845-883`)

13. **[필수] 숫자키가 `w`와 별도로 RC를 끈다.** STA가 없으면 기본 5개 뒤에 붙은 RC가 6번이다. `toggle_layer`는 저장 배열에 해당 칸이 없어도 장면의 그 층을 반전한다. 6을 누르면 왼쪽만 사라지고 배지는 ON, 다음 `w`는 OFF가 된다. 실제 층 ID를 보고 RC일 때 같은 토글에 위임한다. STA 유무에 따라 인덱스가 달라진다. 물리층 목록에는 RC를 넣지 않는다. (S3:67,110,255, S2:66, `src/tui/app.rs:291-292`, `src/tui/input.rs:154-156`, `src/tui/input.rs:404-415`, `src/tui/view.rs:339-373`)

    원래 Wires·Buses를 숨긴 후 복제본만 보이는 경우도 막는다. 보이는 원본 배선에서만 복제하고 2·3 토글 때 갱신한다. `w`는 일반 명령에서 비어 있다. 검색 입력과 키 반복 처리는 그대로 두고 `HELP`의 기존 표면·미니맵 항목 뒤, 마지막 검색 행 앞에 추가한다. 긴 범례 앞에 `w:RC`를 둔다. (`src/schematic/route.rs:195-197`, `src/schematic/route.rs:258-269`, `src/tui/input.rs:61-86`, `src/tui/input.rs:112-126`, `src/tui/modals.rs:19-52`, `src/tui/view.rs:418-434`, `tests/phase2_integration.rs:134-135`, `tests/tui_integration.rs:677-685`)

## 가드·과설계 감사

검수 문서는 약 110줄을 예상했고 실제 118줄이다. 추가한 제품 코드와 테스트는 각각 0줄이며 새 가드와 의존성은 없다. 아래는 S3:167-185의 7개 가드와 본문에 흩어진 분기·저장 상태에 대한 판정이다.

| 검사·상태 | 평상시 도달 조건 | 판정과 사용자 결과 |
|---|---|---|
| ① `--layer-map` 분기 | 사용자 파일을 layout·flow·export에 전달 | **유지**. 대소문자 무관 세 확장자를 한 곳에서 판별한다. 미지원 확장자에는 목록을 알린다. 현행 CLI는 확장자 없이도 TOML을 읽으므로 이 제한은 CLI의 변경점이다. 직접 `from_toml_file` 호출은 그대로 둔다. |
| ② 빈 파일·손상 행·층 충돌 | 비어 있거나 숫자가 틀린 기술 파일, 중복 이름·쌍 | **유지**. 입력에서 경로·줄 또는 충돌한 두 층을 안내한다. 스택을 만든 뒤 재검증하지 않는다. |
| ③ 공유 `maskName`·색상표·미등록 층 | drawing과 pin의 마스크가 같거나 색·쌍이 빠짐 | **축소**. 본명 우선, 미정의 색은 기존 `auto_color`로 안정적으로 표시한다. 이름 색·16진수와 학습용 색만 두고 16색 할당량은 생략한다. 미등록 GDS는 `L번호/타입`으로 보인다. |
| ④ SPEF 단위·비어 있는 요약·섹션 | 단위 오류, 잘린 넷, 축약 모델만 제공 | **유지**. 읽을 수 있는 분포 넷이 없으면 이유를 한 번 알린다. 혼합 파일은 `*D_NET`만 집계한다. 선택 섹션인 `*RES`가 없는 경우 합은 0이며 측정한 저항으로 소개하지 않는다. |
| ⑤ `--spef`와 P&R·DEF 출력 | 지원하지 않는 출력 조합 또는 잘못된 SPEF로 기존 파일에 저장 | **유지**. 형식 검증 및 읽기를 두 출력 경로보다 앞에 둔다. 기존 내용은 보존하고 새 파일은 만들지 않는다. |
| ⑥ 미정의 비아·SITE·행 가이드 | 일반 DEF 또는 LEF 없이 열기 | **유지**. 미정의 비아는 마커, SITE 없는 행은 피치 기반 가이드다. 새 층은 그릴 때만 생긴다. 수치·방향·파일 종료 검사는 기존 파서를 쓴다. |
| ⑦ `w`·`Option<SpefSummary>`·표시 bool | SPEF 없이 열거나 히트맵만 잠시 숨김 | **유지**. 미로드 때 토글·배지가 없고, 끄면 색만 사라지며 Inspector 수치는 남는다. 상위 3개와 4단 팔레트는 표시 규칙이다. |
| 이름표·버스 색인·순위·오버레이 제거 | 긴 배선 조회, P·t·x·w 반복 또는 뷰 전환 | **축소**. 이름과 대표 비트가 같은 정렬 결과를 참조한다. 재적용 전에 ID 7의 항목과 층만 제거한다. 원본 장면 사본, 상세 RC 트리, 별도 로딩 상태는 두지 않는다. |
| `--spef`·옵션 전달·형식별 파서 | 타이밍과 기생 RC를 같이 열기 | **통합**. 기존 CLI 위치와 단일 PDK 스택을 유지한다. 조합별 시작 함수, 별도 `--tf`·`--mw-map`, 자동 파일 탐색을 빼도 한 번에 두 분석을 볼 수 있다. |

## 크로스-페이즈 정합성

- **예약 ID와 렌더링**. S3:31,64-67의 줄 참조는 유효하다. 0–4는 회로도, 5·6은 S2, 7은 S3, 8은 S4, 10–18은 P&R, 100 이상은 물리층이다. 조회표 생성 후 ID 접근은 O(1)이다. S2의 `is_overlay`가 전체 오버레이를 뜻하면 7도 포함한다. 회로도 z=45는 Ports(40) 위, Labels(50) 아래다. Polyline은 Plotter 마스크를 만들지 않으며 기존 블록 마스크로 잘린다. 물리 SVG는 별도 경로다. (`src/scene.rs:120-155`, `src/scene.rs:169-212`, `src/scene.rs:523-539`, `src/export/svg.rs:46-48`, `src/export/svg.rs:69-95`, `src/phys/hier.rs:153-159`, S2:46-49, S4:50)
- **CLI 진입점**. `PdkArgs::layer_stack` 교체는 layout·flow·export에 전파된다. 기본 열기의 물리 분기는 기본 PDK를 쓴다. `--spef`는 `ViewArgs`·`LayoutArgs`·`Export`에 한 번씩만 두고, `open`의 물리 조기 반환과 RTL 경로, `open_layout`의 단독·Split 모두에 전달한다. `LoadConfig`에 넣으면 P&R도 플래그를 받는다. S3:53의 명령에는 필수 PATH와 SPEF 파일을 넣는다. (`src/main.rs:30-80`, `src/main.rs:85-103`, `src/main.rs:196-211`, `src/main.rs:246-250`, `src/main.rs:372-428`, `src/main.rs:503-516`, `src/main.rs:563-600`, `src/tui/mod.rs:45-48`, `src/tui/flow_session.rs:303`)
- **출력 보호**. `def_out` 판정 직후 거부 조합을 검사한다. 일반 SVG와 조기 반환하는 P&R DEF가 각각 `File::create`를 호출한다. 입력을 읽은 뒤 `phys`·`design`이 살아 있는 각 분기에서 필터링된 물리 장면·회로도에 RC를 붙인다. 두 출력 확장자에 대해 신규·기존 파일을 검사한다. (S3:115-117,267-269, `src/main.rs:289-328`, `src/main.rs:336-362`, `tests/cli_validation.rs:71-84`, `tests/cli_validation.rs:94-111`)
- **학습 자료**. `alu_top`과 세 인스턴스·네 포트가 맞다. 내부 넷 목록에는 `rd`·`reg_we`도 있다. 기존 DEF는 `alu_result[0]`과 기본명 `alu_op`을 사용한다. S4 목록의 `alu_icc2.lef`는 S3 네 파일과 S4 소유권 표에 없다. 기존 `fixtures/layout/alu_sky130.lef`를 공용으로 쓰고 S4의 OASIS·DRC는 S3에서 확정된 stream 쌍과 실제 다이 좌표를 쓴다. (S1:170, S2:74, S3:10-14,34,156-161, S4:21,112,124,166-168,175-184, `fixtures/verilog/02_alu_hier.v:47-92`, `fixtures/layout/alu_sky130.def:7-13`, `fixtures/layout/alu_sky130.def:35-53`)
- **규모와 소유권**. 여섯 Brief의 3배 산술은 맞다. 코어 합계 1,045줄이며 중단선은 단계별 390·630·735·735·510·135줄이다. D의 세부 합은 약 168줄이다. A~D의 파일 교집합은 비어 있다. S3.0의 헤더 인계 뒤 A·B·C·D를 분기하고 S3.2 테스트는 소유권 표대로 `tests/s3_e2e.rs`에 모은다. S2의 `StaState.gen` 표기는 Rust 2024 최소 컴파일에서 예약어 오류가 났으므로 병합본의 실제 필드명을 따른다. (S3:36-46,127-150,191-271, S2:196)

## 제외한 범위와 사용자 영향

- 상세 결합 행렬·경로별 지연 해석·코너 선택은 생략한다. 학습자는 가운데 값의 총 C·ΣR·배선 근사 순위를 비교한다.
- 두 PDK 파일의 자동 결합, DRC 규칙 해석, 기타 DEF 섹션의 시각화는 생략한다. 선택한 파일의 정보와 S3의 배치·배선 가이드만 보인다.
- SPEF 파일 감시와 Flow 자동 탐색은 생략한다. RTL 갱신 때 기존 요약을 다시 매칭하고 SPEF 자체가 바뀌면 다시 연다.
- 이번 산출물은 독립 검수 문서 한 건이다. 신규 S3 파서와 화면의 동작 검증은 각 트랙 구현 후 수행한다.
