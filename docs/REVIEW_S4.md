# Phase S4 계획 독립 검수

## 핵심 판정

**검수를 마쳤다. v1.0은 15건을 수정한 뒤 착수한다.** S4.0 → A·B·C·D 병렬 → S4.2 순서는 유지한다. 분기 전에 GDS 공용 타입의 필드 접근, OASIS의 실제 바이트 규칙과 범위, S1~S3를 한 번에 적용할 TUI 진입점, 학습 랩 파일 담당을 확정한다. 현 계획대로면 정상 KLayout 파일을 거부하거나 위반을 다른 좌표에 그리고도 SVG 그룹 검사에 통과할 수 있다.

기준은 `main`의 `28e1c5d`와 `docs/PHASE_S4_PLAN.md:1-320`이다. 이하 **S4**와 **S1~S3**의 행 번호는 각각 `docs/PHASE_Sn_PLAN.md`를 가리킨다. 현재 네 계획은 작업 트리에 있으며 `src/phys/oasis.rs`, `src/phys/drc.rs`, `fixtures/synopsys/`는 아직 없다. 외부 형식은 [SEMI P39의 공개 범위](https://store-us.semi.org/products/p03900-semi-p39-specification-for-oasis%C2%AE-open-artwork-system-interchange-standard)와 KLayout·GDSTK 등 공개 구현을 대조했다. 유료 규격 전문 대조와 상용 도구 실행은 이번 검수에서 제외했다.

**현행 검증**은 Windows에서 `cargo test --locked --offline --lib --bins`와 같은 옵션의 `cli_validation`·`flow_runner`·`phys_gds`·`render_export`·`tui_integration` 5개 타깃을 실행했다. 각각 45+4, 10+7+23+15+11로 **115개 통과**, 기존 실도구·픽스처 재생성 테스트 2개는 `#[ignore]`다. 아래 수치는 현행 코드 기준이다.

**검수 규모**는 보고서 약 120줄 예상, 실제 123줄이다. 제품 코드 0줄, 테스트 0줄, 새 가드 0건이다. S4-A 구현량은 2번에서 따로 추정했다.

### 의존성 판정 · 채택 가능

- S4:6-11,49의 `flate2 = { version = "1", default-features = false, features = ["rust_backend"] }`를 채택한다. Edition 2024와 패키지의 `unsafe_code = "forbid"`를 유지할 수 있다. `Cargo.toml:1-4,23-37,51-52`, `Cargo.lock:800-808,1291-1308,2342-2354` 기준 이미 `png` 등을 통해 `flate2 1.1.11`이 들어온다. 직접 의존성 1개를 선언하고 lock의 `sililand` 의존 목록을 갱신한다.
- `cargo tree --locked --offline -e features,no-dev -i flate2`에서 `png`·`ratatui-image` 경로의 `default`도 살아 있다. [Cargo의 기능 합산](https://doc.rust-lang.org/cargo/reference/features.html#feature-unification) 때문에 직접 지정한 `default-features = false`만으로 다른 경로의 C 기능까지 막을 수는 없다. 현재 Windows와 Linux musl 두 대상은 `rust_backend → miniz_oxide 0.9.1`을 선택하며 `libz-sys`와 `zlib-rs`가 활성화되지 않는다. lock의 `zlib-rs` 항목과 실제 빌드 그래프를 구분한다. 로컬 레지스트리 `flate2-1.1.11/Cargo.toml:58-82,255-264` 참조.
- [Cargo lints](https://doc.rust-lang.org/cargo/reference/manifest.html#the-lints-section)는 현재 패키지에 적용된다. 로컬 `miniz_oxide-0.9.1/src/lib.rs:25`와 `0.8.9`의 같은 행 모두 `#![forbid(unsafe_code)]`다. `flate2-1.1.11/src/mem.rs:522-537`에는 내부 `unsafe`가 있다. 사용자에게는 Rust 압축 백엔드와 sililand 자체 코드의 금지 정책을 명시한다.
- `cargo build --locked --offline --lib -p flate2`에 `--target x86_64-unknown-linux-musl --target aarch64-unknown-linux-musl`을 주어 두 빌드가 통과했다. 각 rlib를 사용한 `#![forbid(unsafe_code)]` + `DeflateDecoder` 최소 프로그램도 `rust-lld`로 정적 링크했다. 두 ELF 모두 `PT_INTERP` 없음, `DT_NEEDED` 0개다. S4:11의 ‘100% 호환’은 이 결과로 교체하고 통합 바이너리는 기존 `.github/workflows/release.yml:81-88,125-128`의 `cargo zigbuild --release --locked`로 검증한다.

## 착수 전에 고칠 항목

### S4.0 · 공용 계약

1. **공용 구조체의 필드와 오류 출처까지 동결한다.** `RawCell`과 `RawRef` 선언에만 `pub(crate)`를 붙이면 형제 모듈이 값을 채울 수 없다. `name/shapes/refs/elems`와 `name/origin/strans/array`도 같은 가시성으로 열고, `strans`는 `(angle_deg, reflect_x, mag)`, `array`는 `Option<Box<ArrayGrid>>`로 유지한다. `elems`는 반복 전 원소 레코드당 1회 센다. `select_top`은 명시한 top을 우선하고 미참조 셀 중 원소가 가장 많은 첫 셀을 고른다. `select_top`의 빈 파일과 `post_order`의 순환 오류에 박힌 `GDSII`에도 형식명을 전달한다. 도달한 셀만 조립하는 순서와 오류 속 순환 경로는 유지한다. (S4:51,194,246,259, `src/phys/gds.rs:88-102,134-185,268-270,415-446,451-485,494-501`, `tests/phys_gds.rs:558-588,974-1012`)

   `read_gds`의 134~220행을 추출하고 `path_geom`의 GDS 전용 기본 폭·끝단 해석 뒤부터 μm 중심선, 반폭, 양끝 연장을 받는 `ribbon_polygon`을 공유한다. 중복점 제거와 두 점 미만 처리도 공유한다. `PhysCellDef::assemble` 후 indexed 경로에서만 `build_index`를 한 번 호출한다. `ShapeIndex`는 레이어와 종류별 루트를 갖고 참조 트리는 임계치 초과 시에만 만든다. (S4:18,87,104, `src/phys/gds.rs:54-84,565-624`, `src/phys/mod.rs:175-206,229-258`)

### S4-A · OASIS

2. **360줄에 맞출 범위와 전체 목표를 분리한다.** S4:28,35,86-112,254-261의 130+170+60 산술은 맞다. 현행 GDS에서도 파싱~참조 변환만 187줄이다(`src/phys/gds.rs:225-411`). OASIS는 원시 타입·점·반복 약 200~270줄, 레코드·모달·이름·압축 약 270~360줄, 기하·계층 변환 약 160~220줄로 **전체 코어 630~850줄**로 추정한다. 배선을 포함하면 1,080줄을 넘을 위험이 있다. [KLayout의 점·반복 처리](https://github.com/KLayout/klayout/blob/master/src/plugins/streamers/oasis/db_plugin/dbOASISReader.cc#L1537-L1750)와 [압축 사다리꼴 변환](https://github.com/KLayout/klayout/blob/master/src/plugins/streamers/oasis/db_plugin/dbOASISReader.cc#L2705-L2963)이 각각 별개 작업이다. 1,080줄은 중단선으로 남긴다.

   | 범위 | 완료 기준과 사용자 결과 |
   |---|---|
   | 학습 랩에 필수 | 네 로더, 매직·START·END, 정수와 real 8종, 인라인·번호·전방 이름, 양쪽 offset 위치와 strict 값 소비, CELL·XY·PLACEMENT 17/18·TEXT·RECTANGLE·POLYGON·PATH, 실제 모달 재사용, 점 목록 0~5, 반복 0/1/2/3/8/9, raw DEFLATE, 흔한 PROPERTY·이름 레코드 소비, PDK·계층·SVG를 유지한다. 압축된 랩과 외부 생성 파일의 좌표가 같아야 한다. |
   | 현재 완료 조건에 포함 | 비정규 반복 4~7/10/11, TRAPEZOID 23~25, CTRAPEZOID 26의 전 타입도 현 범위의 합격 조건이다. 예산을 고정하려면 이들을 후속으로 분리하는 안을 먼저 S4:35와 Brief 양쪽에 반영한다. 그때만 해당 레코드에서 종류와 위치를 알리고 한 번 실패한다. 누락된 칩을 성공으로 표시하지 않는다. |
   | 지금 덜어낼 부분 | CIRCLE의 임의 박스 대체, strict 오프셋 검증기·seek 인덱스, 벤더 속성 의미 해석, 체크섬 계산, 범용 writer는 제외한다. S4:112,228,260의 테스트용 바이트 생성기와 재생성 테스트는 유지한다. 16각형 근사를 채택할 경우 지원 범위에 따로 밝힌다. |

3. **점 목록의 델타 명칭과 도형 모달을 바로잡는다.** S4:92-96,102-104의 방향 비트는 한 단계씩 잘못 명명됐다. `1-delta`는 부호 있는 단일 축 이동, `2-delta`는 하위 2비트 E/N/W/S, `3-delta`는 하위 3비트 E/N/W/S/NE/NW/SW/SE다. 목록 0/1은 H/V부터 교대하고 POLYGON만 마지막 직교 꼭짓점을 보충한다. 목록 2/3은 각각 2/3-delta, 4는 g-delta, 5는 g-delta를 변위에 누적한 뒤 위치에 누적한다. 시작점은 `(0,0)` 상대값이다. S4의 부호-크기 정수와 g-delta 두 형식은 맞다. [GDSTK 델타·점 목록](https://github.com/heitzmann/gdstk/blob/main/src/oasis.cpp#L137-L410), [KLayout 점 목록](https://github.com/KLayout/klayout/blob/master/src/plugins/streamers/oasis/db_plugin/dbOASISReader.cc#L1537-L1619)

   정사각형 `S=1`은 폭으로 **높이 모달도 갱신**한다. 높이 7인 직사각형 → 폭 3 정사각형 → 높이 생략 직사각형의 마지막 높이는 3이다. CELL 진입 시 절대 모드와 placement·text·geometry별 원점, 미정의 모달을 재설정한다. PATH와 POLYGON의 점 목록은 독립이다. PATH 시작/끝은 각각 상위/하위 2비트의 0 재사용, 1 연장 없음, 2 반폭, 3 명시적 s-int다. [KLayout 모달](https://github.com/KLayout/klayout/blob/master/src/plugins/streamers/oasis/db_plugin/dbOASISReader.cc#L3201-L3241), [GDSTK 사각형](https://github.com/heitzmann/gdstk/blob/main/src/library.cpp#L1786-L1793), [GDSTK 경로](https://github.com/heitzmann/gdstk/blob/main/src/library.cpp#L1882-L1909)

4. **헤더와 256바이트 END를 분리한다.** 매직 13바이트와 버전 `1.0`, 양의 유한한 `unit`, `dbu_um = 1 / unit`이 맞다. `unit=1000`이면 1000 DBU가 1 μm다. GDS의 `meters_per_dbu`에는 `1e6`을 곱한다. S4:90,256의 ‘역수’와 ‘invert 금지’ 표현을 이 예제로 통일한다. real 0~7의 부호·역수·분수·LE 부동소수점 순서도 맞다. (`src/phys/gds.rs:247-251`, [KLayout START](https://github.com/KLayout/klayout/blob/master/src/plugins/streamers/oasis/db_plugin/dbOASISReader.cc#L544-L600), [real](https://github.com/KLayout/klayout/blob/master/src/plugins/streamers/oasis/db_plugin/dbOASISReader.cc#L205-L272))

   `offset_flag`는 여섯 `(strict, offset)` 쌍의 위치만 정한다. 0이면 START, 1이면 END에서 CELLNAME·TEXTSTRING·PROPNAME·PROPSTRING·LAYERNAME·XNAME 순으로 읽는다. 실제 이름 레코드는 END 앞에 있고 두 경우 모두 전방 참조가 가능하다. 암묵 번호는 표별 0부터, 명시 번호는 별도 값으로 관리한다. 해소 전까지 `RefNum`과 인라인 이름을 구별하고 마지막에 `RawCell`의 `SmolStr`과 라벨을 채운다. END에는 ID 포함 256바이트를 소비한다. KLayout은 패딩 길이 0을 `0x80` 여러 개 뒤 `0x00`으로 쓴다. 일반 10바이트 u-int 제한을 패딩에도 적용하면 정상 파일을 거절한다. 체크섬 검증을 생략해도 표 뒤 패딩·검증 방식·선택적 4바이트 서명 영역까지 읽고 절단을 검출한다. (S4:90-92,98,109,229, [KLayout END 작성](https://github.com/KLayout/klayout/blob/master/src/plugins/streamers/oasis/db_plugin/dbOASISWriter.cc#L1651-L1694), [GDSTK END 작성](https://github.com/heitzmann/gdstk/blob/main/src/library.cpp#L816-L845))

5. **C-BLOCK의 입력과 출력 경계를 함께 지킨다.** S4:108,220,258의 `34, 0, uncomp_len, comp_len, comp_bytes`와 RFC 1951 raw DEFLATE는 맞다. `DeflateDecoder`가 다음 레코드까지 미리 읽을 수 있으므로 `reader.by_ref().take(comp_len)` 등으로 입력을 한정한다. 선언한 압축·해제 길이와 실제 소비량을 대조하고 블록 안의 EOF는 바깥 스트림으로 복귀시킨다. 같은 CELL·모달·이름 표를 이어 쓰며 중첩 블록과 블록 안 END를 허용하는 재귀는 필요 없다. 압축 전 정의한 폭을 안에서 재사용하고 압축 직후의 평문 도형도 읽히는 예제로 검증한다. (`flate2-1.1.11/src/deflate/read.rs:132-134,230-236`, [GDSTK의 raw inflate](https://github.com/heitzmann/gdstk/blob/main/src/library.cpp#L2400-L2438), [Fatamorgana의 블록 경계](https://mpxd.net/code/jan/fatamorgana/src/branch/master/fatamorgana/main.py))

6. **반복 개수와 압축 기하의 생략 치수를 명시한다.** S4:99-111의 배치 비트, 18의 mag·angle 선행, TEXT의 문자열 → 층 → 타입 순서, 23/24/25의 두 델타·A만·B만은 맞다. X축 반사는 `y → -y`다. `R=0`은 단일 배치이고 `R=1`에 반복 타입 0이 오면 직전 반복을 재사용한다. 1/8은 각 차원 `n+2`, 2/3/9는 한 차원 `n+2`와 다른 차원 1이다. `u32` 변환 전에 더한 값의 표현 가능성을 확인한다. 8/9의 g-delta와 1~3의 간격은 부모 좌표의 한 칸 벡터이므로 μm 변환만 한다. GDS AREF의 전체 길이 나눗셈이나 자식 회전을 또 적용하면 안 된다. 4~7/10/11은 원점에 `n+1`개 차이를 누적하며 5/7/11만 grid를 곱한다. 형상 반복은 기준 도형을 한 번 포함한다. (`src/phys/mod.rs:98-116,470-481`, `src/phys/gds.rs:390-409,501-519`, `src/phys/hier.rs:367-381,444-477`, [반복 디코딩](https://github.com/KLayout/klayout/blob/master/src/plugins/streamers/oasis/db_plugin/dbOASISReader.cc#L1622-L1745))

   **CTRAPEZOID는 레코드 26, 타입 0~25의 총 26종**으로 S4:106의 개수가 맞다. 0~15는 사다리꼴, 16~19는 `h=w`, 20~21은 `w=2h`, 22~23은 `h=2w`인 삼각형이다. 24는 직사각형, 25는 정사각형이다. 생략 치수를 도출해 폭·높이 모달에 되돌린다. PROPERTY는 값 종류별 길이를 소비하고 XGEOMETRY도 layer·datatype·좌표·반복 모달을 갱신해야 후속 도형이 맞는다. 자체 인코더와 같은 오류를 공유하지 않도록 외부 생성 샘플이나 독립 바이트 벡터로 꼭짓점과 다음 도형을 대조한다. [KLayout 변환표](https://github.com/KLayout/klayout/blob/master/src/plugins/streamers/oasis/db_plugin/dbOASISReader.cc#L2752-L2963), [XGEOMETRY](https://github.com/KLayout/klayout/blob/master/src/plugins/streamers/oasis/db_plugin/dbOASISReader.cc#L3316-L3356)

### S4-B · DRC와 공용 장면

7. **Calibre의 좌표계가 바뀌는 CN을 속성처럼 버리지 않는다.** `<cell> <precision>`의 좌표 나눗셈, 규칙 헤더 첫 수만큼의 결과와 셋째 수만큼의 설명 물리 행, `p` 꼭짓점·`e` 선분 개수는 맞다. `e 1 2`는 선분 두 개를 가진 위반 한 건이다. 설명 안의 빈 행과 주석도 센다. `CN child c 1 0 0 1 1000 0`에서 셀 좌표 `(0,0)`은 precision 1000일 때 top의 `(1,0)` μm다. `c`와 행렬·이동을 해석해 top 기준으로 한 번 변환하거나, 평면 입력만 받기로 하면 처리할 수 없는 좌표 변환 행을 정확히 지목한다. 단순 PV 속성은 건너뛴다. (S4:115-119,271-272, [RVE 헤더·항목](https://github.com/KLayout/klayout/blob/master/src/rdb/rdb/rdbRVEReader.cc#L99-L215), [CN·도형 처리](https://github.com/KLayout/klayout/blob/master/src/rdb/rdb/rdbRVEReader.cc#L240-L400))

8. **실제 입력 형식과 0건 판별을 분명히 한다.** S4:120-123,221,230,269-274의 탐지는 `alu_top 1000` 한 줄로 끝난 정상 보고서를 단순 형식으로 보낸다. `UNITS`·`PRECISION`·`RULE` 등은 단순 형식으로 먼저 구분하고, 셀 헤더 뒤 EOF와 count 0 규칙은 정상으로 받는다. 잘린 `p/e`는 다른 파서로 재시도하지 않는다. 완전 빈 입력을 허용한다면 두 형식에 공통인 빈 `DrcReport`로 정한다.

   명칭은 **Calibre RVE 호환 ASCII 부분집합**과 **학습용 rule-box 텍스트**로 쓴다. [KLayout의 값 직렬화](https://github.com/KLayout/klayout/blob/master/src/rdb/rdb/rdb.cc#L90-L109)에 `box:`·`edge:`가 있고 [기본 리포트 파일](https://github.com/KLayout/klayout/blob/master/src/rdb/rdb/rdbFile.cc#L65-L101)은 XML이다. 임의 `<rule>:`와 `RULE/BOX`는 프로젝트 문법으로 명시한다. [IC Validator 사용자 가이드](https://studylib.net/doc/25979954/icvug1)는 PYDB와 ASCII 로그를 구분한다. ICV 전체 및 `.db` 호환 표기는 실제 동일 문법의 출력 샘플을 확보했을 때만 쓴다.

9. **네 건의 의미와 LOD 예외를 관찰 가능한 결과로 고정한다.** S4:124의 첫 규칙 `p+e`를 각각 한 건으로 세면 4규칙 5건이다. `M1.S.1`은 두 선분짜리 `e` 한 건, 나머지는 `p,p,e`로 정해 4규칙 4건을 맞추고 같은 규칙에 `p`와 `e`가 섞인 예제는 별도로 둔다. `selected=Some(0)`에서 `)`는 2/4, `(`는 4/4다. (S4:146-152,273,299-303)

   `query_viewport` 뒤 `put_scene` 전에 `Some(area)`로 마커를 직접 붙이면 `SHAPE_LOD_CELLS=0.35`와 계층 깊이에서 자연히 제외된다. `design_ref: None`, `scene.bounds` 유지, 칩 Y 반전 1회, 선분마다 독립 Polyline으로 한다. `--layers`는 물리 레이어만 거르고 CLI와 TUI의 물리 SVG는 전체 범위 `None`을 사용한다. `Groups`는 항목이 없어도 `layer-drc`를 출력한다. 작은 위반의 축소 화면 표시, 화면 밖 위반의 SVG 좌표·선분 수, OFF 시 제거까지 본다. 물리 SVG는 `double_border/is_bus`를 사용하지 않으므로 선택 표시는 색·라벨로 확인한다. (S4:78-82,147,162,168, `src/phys/hier.rs:21,35-47,60-83,153-159,223-263`, `src/phys/mod.rs:422-435`, `src/scene.rs:569-579`, `src/tui/input.rs:442-448`, `src/export/svg.rs:117-158,816-843,883-892,912-926`)

### S4-C · Tcl Flow

10. **고정 실행파일 3종을 유지하고 도구별 인자 경로를 나눈다.** `FlowTool: Copy`와 `exe(self) -> &'static str`에 `FcShell/Icc2Shell/DcShell`을 추가한다. `auto`는 Tcl → OpenROAD, 나머지 → LibreLane을 유지한다. `is_tcl()`은 입력 조합·감시 구분에만 쓰고 OpenROAD는 `-exit SCRIPT`와 기존 추가 인자 거부, Synopsys는 `[extra_args…, "-f", SCRIPT]`로 나눈다. `check_extra_args`의 폴더 옵션 검사와 `docker` 감지는 LibreLane에서만 적용한다. 현재는 도구에 관계없이 검사하므로 그대로 확장하면 Synopsys 인자에 LibreLane 진단이 나온다. `Command::new`·절대 plain 경로·`SILILAND_RUN_DIR`·실행 전 입력 검사·누락 도구 안내를 재사용한다. (S4:127-133,164,231,285, `src/phys/flow.rs:43-61,181-231,246-259,306-334,392-406,1063-1076`, `src/main.rs:107-135,214-219,453-458`, `src/tui/mod.rs:139-146`)

    `ToolArg`에는 밑줄 이름을 명시하고 하이픈과 `synopsys` 별칭은 S4:164대로 둔다. `-f`는 [Fusion Compiler](https://iccircle.com/static/upload/img20240411102946.pdf#page=45), [ICC2](https://studylib.net/doc/27316546/629489857-ic-compiler-ii-design-planning-user-guide), [Design Compiler](https://studylib.net/doc/27785685/dc-commands-userguide)의 스크립트 시작 방식이다. Tcl에서는 `$::env(SILILAND_RUN_DIR)`를 사용한다. `dc_shell`도 인식 가능한 레이아웃을 발행해야 현행 Flow가 성공한다. 합성 결과 `.vg`만 쓰면 ‘단계 출력 없음’이다. (`src/phys/flow.rs:812-845`)

11. **감시·수집·로드·재로드의 대상과 테스트 위치를 일치시킨다.** 모든 Tcl 도구의 비재귀 감시와 수집 양쪽에 `oas/oasis`를 대소문자 무관하게 추가한다. 네 DEF 이름은 고정하고 GDS 계열과 OASIS 중 최신 일반 파일 한 개를 `FlowStage::Gds`에 둔다. 같은 단계가 오면 기존 항목이 교체된다. `load_stage`에 OASIS 기본/사용자 스택 분기를 추가하면 최초와 퇴거 후 재로드에 모두 적용된다. `.tmp`는 발행자가 완성 후 rename한다. 빈 결과 안내에도 새 확장자를 넣는다. (S4:134-139,286-288, `src/phys/flow.rs:534-555,693-708,751-779,829-841,941-962,1079-1082`, `src/tui/flow_session.rs:229-247,301-306`)

    `tcl_outputs`는 비공개다. 직접 호출 테스트는 `flow.rs`에 두고 기존 `openroad_outputs` 호출 두 곳도 함께 개명한다. `tests/flow_synopsys.rs`는 공개 `FlowRun`과 mock으로 인자·실시간 수신을 본다. S4:137은 `StepState.oas`를 선택 사항, 286은 필수로 둔다. [LibreLane의 기본 등록 형식](https://github.com/librelane/librelane/blob/main/librelane/state/design_format.py#L235-L245)에서 확인한 키는 `gds`다. 자체 `oas` 키를 내는 실행 예가 없으면 필드 추가는 보류하고 기존 키의 경로 확장자로 로드한다. 필수로 남기면 두 키가 동시에 있거나 다음 단계가 이전 값을 되풀이하는 경우를 실제 JSON으로 고정한다. (`src/phys/flow.rs:867-905,1212-1228,1256-1314`, `tests/flow_runner.rs:88-109,184-192`)

### S4-D · DRC 탐색

12. **Split의 점프와 되돌리기가 같은 팬을 가리키게 한다.** 왼쪽에서 `)`를 누르면 계획은 오른쪽 카메라를 이동시키지만 `z`와 `e`는 `right_active()`를 따른다. 점프 시 `set_focus(Focus::RightCanvas)`로 옮기고 Layout은 기본 팬을 쓴다. 기존 `center_pane`처럼 `record(false)` 후 `place((world_bbox.center(), camera.zoom))`로 **현재 배율을 유지**한다. `place`는 비공개이므로 이동 코드는 `app.rs`에 둔다. 첫 렌더 뒤 왼쪽 포커스에서 시작해 오른쪽만 이동하고 `z`가 오른쪽 중심·줌을 복원하며 `e`가 물리 SVG를 쓰는지 확인한다. (S4:149-150,301-303, `src/tui/app.rs:331-346,549-566,747-763,813-829,850-880`, `src/tui/input.rs:97-105,141-142,196`)

13. **병합 후 캐시 키를 이어 쓰고 무효화는 한 곳에서 처리한다.** S4:151의 튜플로 교체하면 S2:59-60의 `sta_gen`이 빠진다. `QueryKey`와 `InspectorKey` 모두 선행 필드를 유지한다. `LayoutState.last_query`와 `PaneState::place`는 `input.rs`에서 직접 접근할 수 없다. `input.rs`는 키를 전달하고 `app.rs`에서 상태를 변경한다. `InspectorKey` 뒤에 `(visible, cursor)`를 더하고, `QueryKey`는 기존 키를 살려 `last_query = None` 후 `requery()`한다. 보고서 교체 시 같은 0번이라도 Inspector를 비운다. 키가 변한 매 이동마다 Inspector를 중복 초기화할 필요는 없다. (S4:142-151,299-302, `src/tui/app.rs:59,90-109,318-323,471-516`, `src/tui/inspector.rs:25,44-73`)

    `item_lines`는 물리 셀·넷·단독 칩에서 조기 반환한다. `inspector_lines`에서 결과와 DRC 요약을 합치면 어떤 선택에서도 규칙과 μm 좌표가 보인다. 같은 뷰 안에서 `V`와 `)`, 이어서 `}`와 `w`를 눌러 STA·RC·DRC가 서로 지워지지 않는지 확인한다. (`src/tui/inspector.rs:44-73`, S2:35, S3:108-112)

### S4.2 · CLI와 통합 랩

14. **SVG가 원본 OASIS를 덮을 수 있는 경로를 닫는다.** S4:228은 OASIS 출력을 제외한다. 현행 `export`는 `.def` 이외의 출력을 SVG로 취급한다. 입력 확장자만 추가하면 `export chip.oas -o chip.oas`가 원본을 잘라 SVG를 쓴다. `.oas/.oasis` 출력은 입력 검사 단계에서 SVG 출력 경로를 안내하고 기존 파일을 보존하도록 권고한다. 일반 출력 허용 목록까지 만들 필요는 없다. RTL·Yosys JSON에 `--drc`를 주거나 물리 입력의 리포트가 잘려도 `File::create` 전에 실패시킨다. (S4:159-163,222,312-315, `src/main.rs:289-320,338-341,361-365`, `tests/cli_validation.rs:71-85,179-199,423-449`)

15. **학습 랩의 파일 담당과 형식별 비교 대상을 고정한다.** S4:21의 열거는 13개다. S1 두 개, S2 세 개, S3 네 개, S4 세 개로 소유자가 있는 파일은 **12개**다. S3:11,146-148,157-161에는 `alu_icc2.lef`가 없다. 우선 S3의 `fixtures/layout/alu_sky130.lef`가 제공하는 `decoder/regfile/alu_core`와 DEF의 실제 매크로·크기를 대조한다. 학습 랩 13개를 유지하려면 S4.2 소유 표에 `fixtures/synopsys/alu_icc2.lef`를 명시하고 필요한 매크로와 SITE를 넣는다. 기존 LEF로 충분하면 문서와 테스트가 그 경로를 공유한다. (`fixtures/layout/alu_sky130.lef:8-11,53-56,91-94`, S1:104, S2:33, S4:179-184)

    GDS 공용 조립기는 `inst_name = "{macro_name}_{id}"`를 만들고 `nets: Vec::new()`를 반환한다. 따라서 OASIS에서 합성 인스턴스·넷 이름 일치를 요구하면 정상 파일이 탈락한다. `alu_syn.vg` ↔ DEF에서 인스턴스 하나와 `alu_result[0]`, SDC·STA·SDF·SPEF 수치를 확인한다. OASIS는 `alu_top`, 다이 경계 도형, 대표 배선과 `met1 68:20`, 배열·변환 좌표, DRC 위치를 확인한다. `PhysicalLayout.bounds`는 도형 합집합이므로 실제 다이 기준값을 따로 쓴다. (S4:112,166-169,316, S1:32, S2:51-55, S3:159-161, `src/phys/gds.rs:188-219`, `src/phys/cross_probe.rs:36-55`, `src/phys/mod.rs:178-195`)

## 가드·과설계 감사

아래는 S4:216-232의 5개 가드와 본문에서 추가한 상태·표·분기를 실제 사용 순서로 점검한 결과다.

| 항목 | 일반 사용에서 닿는 조건 | 판정과 사용자 결과 |
|---|---|---|
| ① 매직·버전·단위·정수·분모·블록 길이 | 파일 종류가 다르거나 전송이 끊긴 OASIS를 연다 | **유지**. 입력 경계에서 파일·위치·원인을 한 번 알린다. 10바이트는 일반 `u64` 범위 검사에만 쓴다. 정상 END 패딩은 읽힌다. |
| ① 이름 표·모달·미정의 참조·순환 | 이름이 뒤에 나오거나 선택한 top의 자식이 비어 있다 | **구분**. 전방 이름과 빈 셀은 표시한다. 실제 미정의 참조·필수 모달·순환은 해당 이름이나 경로를 알린다. 모든 미사용 루트를 재검사하지 않는다. |
| 반복·기하 표·인덱스·레이어 대체 | 필러 배열, 큰 layer 번호, 전체 SVG를 연다 | **유지**. 정규 배치는 지연하고 그 외는 필요한 만큼 전개한다. `i16` 범위 밖은 `L층/타입`으로 표시한다. 별도 상한과 중복 인덱스는 두지 않는다. (`src/phys/pdk.rs:151-178`) |
| ② DRC 판별·precision·좌표·개수 | 위반 0건, 숫자 오류, 잘린 좌표가 있는 리포트를 읽는다 | **수정**. 0건은 clean, 비양수·비유한 단위와 잘못된 좌표는 `path:line` 한 번으로 끝낸다. 다른 문법으로 재해석하지 않는다. |
| ③ `--drc` 및 출력 경로 | RTL·JSON 또는 잘못된 리포트로 기존 결과를 덮으려 한다 | **유지**. `layout/export`에만 등록한다. 입력을 검증한 뒤 출력 파일을 연다. 14번의 원본 보호를 반영한다. |
| ④ 도구 선택·추가 인자·작업 폴더 | 잘못된 입력 조합, PATH 누락, 사용 중인 폴더로 실행한다 | **유지**. 시작 전에 문제의 도구와 입력을 안내하고 기존 작업물을 보존한다. Synopsys에 LibreLane 전용 옵션 검사를 적용하지 않는다. (`tests/flow_runner.rs:398-452`) |
| 감시와 단계 상태 | Tcl이 파일을 작성 중이거나 동일 단계를 재발행한다 | **재사용**. 임시 이름은 무시하고 완성 파일만 연다. 기존 scanner와 퇴거 후 재로드를 쓴다. 별도 실행 영수증·잠금·승인 단계는 생략한다. |
| ⑤ 보고서·표시 여부·커서·점프 | 미로드, 0건, 숨긴 상태에서 탐색한다 | **유지**. 미로드는 무동작, 0건은 건수 표시, 숨긴 목록은 점프 시 켠다. 빈 목록에서 나머지 연산을 하지 않는다. `z`는 카메라만 되돌린다. |
| 레이어·시야·배지·Inspector 캐시 | 확대나 선택 변경 없이 다른 위반을 본다 | **축소**. 한 번의 재쿼리와 캐시 갱신으로 충분하다. 마커를 `phys.layers`에 넣지 않아 숫자키·클릭 대상이 보존된다. 고정 `z=1000`은 사용자 맵에서 최상단을 보장하지 않으므로 필요하면 현 최댓값 바로 위에 둔다. (`src/phys/pdk.rs:194-205`, `src/tui/input.rs:261-282`) |

### 제외할 작업과 사용자 결과

- 제품용 OASIS writer와 두 번째 레이아웃 모델은 만들지 않는다. OASIS를 열어 SVG로 저장하고 테스트 생성기로만 랩을 재생성한다.
- END 체크섬 재계산·벤더 속성 의미 해석을 생략한다. 검증 서명과 벤더 전용 정보는 화면에 표시하지 않는다.
- XML·PYDB 직접 로드, waiver 편집, 규칙별 필터를 제외한다. 지원 텍스트에서 전체 토글과 순차 이동을 사용한다.
- 임의 실행파일 경로·새 Flow 단계·자동 줌 플래그를 제외한다. 도구는 PATH에서 찾고 `GDS` 최종 슬롯의 실제 확장자는 Inspector에서 본다. 배율은 기존 `+/-`로 조절한다. (`src/tui/inspector.rs:170-190`)

## 크로스-페이즈 정합성

| 접점 | 확인 결과와 인수 기준 |
|---|---|
| 레이어·키 | 현행 0~4, 10~18, 100+와 S2의 5·6, S3의 7을 대조했다. 8은 비어 있다. `is_layout()`은 8에서 false다. 선행 `is_overlay`를 쓰는 곳은 7·8을 포함시킨다. `P`, `t`, `{/}`, `x`, `w`, 기존 소문자 `v`와 `V`·`(`·`)`는 무충돌이다. `HELP` 배열 길이는 병합본에서 2행 늘리고 기존 스크롤 단언을 유지한다. (`src/scene.rs:118-155`, `src/tui/input.rs:154-166,473-482`, `src/tui/modals.rs:19-52,99-108`, `tests/tui_integration.rs:677-686`, S1:17, S2:46-48,62-68, S3:31-33) |
| CLI와 `tui::run*` | S1:67-72는 `LoadConfig.lib`·`RtlArgs.lib/show_pg`와 `run*`의 `show_pg`를 추가한다. S2:68-72와 S3:108-117의 ‘5필드 유지’는 S1 반영 뒤의 실제 구조로 고친다. `run_layout_with_sta`와 `run_layout_with_spef` 중 하나만 고르면 다른 옵션이 사라진다. S4.2가 한 경로에서 앱을 한 번 만들어 `set_show_pg → with_sta → set_spef → set_drc`를 값이 있을 때 적용하고 `run_app`으로 넘긴다. 기존 번들이 있으면 확장하고 조합마다 진입점을 만들지 않는다. (`src/main.rs:390-428`, `src/tui/mod.rs:129-146,163-177`, S4:163,314) |
| 저장과 열기 | `is_layout`·`layout_file`에서 단일 경로의 `oas/oasis`를 대소문자 무관하게 받고 `load_layout`에서 top, 사용자 스택 유무, 화면용 indexed와 export용 unindexed의 네 조합을 전달한다. `--drc`는 `LayoutArgs`와 `Command::Export`에만 추가한다. 기본 물리 열기는 STA·SPEF를 유지한다. (`src/main.rs:285-320,390-417,546-603`, `tests/cli_validation.rs:94-135,242-257`, S4:157-163) |
| 행 번호·문구 | **기존 단언을 보존할 수 있다.** S4:159의 `GDSII/DEF/OASIS`는 `tests/cli_validation.rs:160`을 충족한다. `.gdsii`의 정확한 행은 **222**다. 221의 `01_counter.v is not a layout`과 223의 `RecordLen` 부재, 195~197의 RTL 거부 접두사도 유지한다. S4:131-136의 `tests/flow_runner.rs:435,784,893,1314`는 모두 정확하다. 1318~1319는 OpenROAD `-exit`와 plain 경로도 확인한다. |
| E2E와 README | `layout alu_icc2.def`에 `--rtl alu_syn.vg --lib mini_stdcell.lib`, `--timing/--sdc/--sdf`, `--spef`, `--lef`, `--layer-map`, `--drc`를 함께 준다. 맵은 한 번에 하나이므로 DEF에는 `.tf`, OASIS SVG에는 `.map`을 쓴다. `--surface kitty`는 지정한 오류로 뷰어 직전 도달을 알 뿐이다. 별도 TestBackend에서 동일 입력의 매칭·오버레이·점프를 보고 mock에서 Tcl 경로와 DEF → OASIS 발행을 확인한다. README에는 두 실행 예, 키, 최종 슬롯, 상용 셸 필요 조건과 예제 Tcl의 역할을 적는다. (`tests/cli_validation.rs:38-69`, S3:115-117,183, S4:165-171,316-317, `README.md:12,87-107,122-136,144-179,225`) |

**병렬 소유권과 종료 조건**을 점검했다. S4:23-32,175-209의 75/225, 360/1,080, 150/450, 65/195, 120/360, 55/165는 모두 3배 계산이 맞다. 각 트랙별로 적용하며 삭제분은 상계하지 않는다. S4.0이 타입·실제 장면 헬퍼와 로더 시그니처를 제공하면 네 트랙의 편집 파일은 겹치지 않는다. C는 A의 미완성 로더에 의존하는 실제 OASIS 스트리밍을 S4.2에서, D는 B의 파서 없이 직접 만든 보고서로 먼저 검증한다. S4.2의 인수 조건에는 S4:209의 release 로드 확인도 명시한다. 최종 병합 후 S4:40,318의 fmt·Clippy·locked 테스트·벤치 빌드와 release OASIS → SVG 검증을 실행한다.
