# Phase H 확장성 구현 계획 v1.0 독립 정적 검수
**수정 후 착수 권고 · 필수 수정(FH) 24건 · 보완 권고(RH) 6건**

- 기준은 `main @ 758a8598526a9518db7ab0a2dbb643dd49ca0f20` (`v0.9.0`), 계획은 `docs/PHASE_H_SCALE_PLAN.md` 293행, 작업 트리 blob `0dc17e96df9ec2ca05f5f116679ba01b95a1d61b`이다. ‘계획’ 뒤 숫자는 이 파일의 행이다. `phys/`, `core/`, `scene/`, `timing/`은 각각 `crates/sililand-<이름>/src/` 기준이다.
- 성능 메모·도그푸드 이슈, `anti-defensive-build` §3·§7과 `references/shapes.md`, 현행 소스·테스트·잠금 파일·벤치 스크립트를 대조했다. `orfs-*/`는 제공된 실제 입력, `bench*.py`는 메모의 측정 도구다. 파일 레코드·배치 수는 재집계했다. 빌드·테스트·성능 재측정은 하지 않았다. 크기는 x64 필드 배치와 계획의 기초값으로 검산했다.
- **H1-A 명시 파일 교집합은 0개다.** H1의 첫 병목은 변환 중 동시에 보유하는 참조 배열이다. H1 통과가 H2 착수 조건이라서 이 문제부터 풀어야 한다. H2-2의 DEF 절감량도 다시 산정해야 한다.

## 필수 수정 (FH)

### FH-01 · H1 참조 변환만으로 #2 상한을 초과한다

계획 §2 62, §3 H1-3 135–137, §4.2 258–259. `phys/gds.rs:90–103,181–205`에서 `refs`의 소비 반복자는 끝까지 원래 할당을 유지하고 `placed`는 처음부터 전체 길이를 예약한다. 이름을 줄이면 `RawRef`는 56 B가 맞다. **정확히 예약해도 (56 + 96) × 10M = 1,449.58 MiB > 1,150 MiB**다. 용량이 2²⁴이면 1,811.53 MiB다. `children`은 181행에서 먼저 해제되고, `components` 생략은 그 뒤의 별도 피크만 없앤다. jpeg도 참조 400,298개와 도형 292,121개(BOUNDARY·PATH·TEXT)만 73.63 MiB다. 75 MiB까지 프로세스·문자열·폴리곤 여유가 거의 없다.

H1에 원시 참조를 16 B로 직접 읽는 H2-1의 비공개 부분을 앞당기거나, 원시 청크를 순서대로 해제하며 최종 저장소도 점진적으로 채우는 방식으로 두 피크를 함께 계산한다. 최종 96 B를 유지하면 원시측 예산은 기타 비용 전 약 24.6 B/건이다. H1을 그대로 둘 경우 #2를 H2에서 판정하도록 단계 계약을 명시적으로 고쳐야 한다.

### FH-02 · H1-1의 BVH 호출식이 현행 타입과 맞지 않는다

계획 108–113. `phys/lib.rs:448–492,671–706,835–901`의 `Aabb32`에는 `width/height`와 `Into<Aabb>`가 없고 `Affine2d::max_scale`도 없다. `query_by` 691–696행처럼 네 좌표를 f64로 넓히고 `root`는 기존 `u32`와 맞춘다. 내부 노드는 `count == 0`, 자식은 `root + 1`과 `n.start`다. `phys/hier.rs:514–524,542–577,906`처럼 로컬 뷰와 두 행 절댓값 합의 최댓값을 사용하고, 요약 bbox는 칩 좌표로 한 번 변환한 뒤 넘긴다. 이대로는 단독 컴파일이 안 된다.

### FH-03 · 작은 배치도 선택 가능하며 빈 셀도 트리에 들어간다

계획 109–116, 271–272. `phys/gds.rs:214–218`은 최상위 참조에 ID를 준다. `phys/hier.rs:67–83,816–837,897–918`은 빈 자식을 건너뛰고 작은 배치에도 소유자를 물린다. `summary_box(_, None)`으로 합치면 `src/tui/input.rs:620–629` → `scene/scene.rs:787–800`에서 선택할 수 없다. `phys/lib.rs:279–283,306–310`은 빈 배치도 인덱싱하므로 가짜 윤곽도 생긴다.

빈 하위 트리를 제외하고 단일 소유자는 유지한다. 여러 ID를 묶는 경우 클릭 지점에서 원래 순서로 정확히 조회하는 경로까지 배정한다. 이때 `src/tui/input.rs` 등 호출부도 소유 목록에 추가한다. 기존 무예산 결과와 선택·라벨 계약을 보존한다. `budget.admit`은 새 무소유 요약 후보에 적용한다. 흩어진 잎의 개별 hit, 선택 항목, 임시 `collapsed` 벡터까지 65,536개로 제한한다는 보장은 없다. 기존 시험은 `phys/hier.rs:1366,1455–1484` 및 `tests/phys_v1_compact.rs:197–214`다.

### FH-04 · H1-2의 통합 함수와 H1-5의 호출 경계를 고쳐야 한다

계획 103, 123, 185–188. `src/main.rs:11–37,604–623`은 `src/lib.rs:3–9`를 사용하는 별도 바이너리다. `pub(crate)` 통합 함수와 `src/phys/spef.rs:107`, `src/power/overlay.rs:112–118`의 기존 clean 함수는 호출할 수 없다. `src/sta/overlay.rs:168–183`은 원본 SDF를 받아 인덱스를 만들거나 이미 짝지은 튜플을 받는다. main 618행은 원본만 준다.

`src/sta/mod.rs:6,22–25`의 공개 모듈을 통해 호출 가능한 통합 진입점을 H1-2 안에 만들고 SDF 인덱스 책임을 지정한다. RC·activity는 공개 래퍼를 유지하거나 필요한 함수만 공개한다. activity 인수는 `Option<&ActivityMap>`이다. 혼잡도 함수는 H1-1에서 `phys/lib.rs:22`에 내보내고 독립 시험은 `sililand_phys`에서 가져온다. H1-5가 `src/phys/mod.rs:12–19`에 재노출하고 `src/tui/analysis.rs:321`에서 `if let Some(map) = self.congestion()`으로 풀어 호출한다.

### FH-05 · 이름 질의 목록만으로 클록·SDF 배선을 복원할 수 없다

계획 121–125, 188. `src/sta/overlay.rs:321–329,1118–1193`의 Net 클록도 RTL Liberty가 있으면 해당 망의 핀에서 clocked cell을 찾는다. Pin·Port 질의 유무만 보고 핀과 컴포넌트를 모두 건너뛰면 이 강조가 사라진다. `Port/Bare` 세 후보는 `timing/sdc.rs:39–70`과 맞지만 RTL 포트나 DEF `PIN`에 실제 존재해야 한다. 동명 내부 망만으로는 부족하다. 단독 SDF도 셀과 핀 쌍을 읽는다(`src/sta/overlay.rs:1198–1218`).

망을 먼저 풀고 선택된 클록 망의 핀, 활성 CTS·SDF 인스턴스를 컴포넌트 질의에 합친다. 대상별 첫 일치·순서 규칙을 유지한다. `src/tui/app/overlays.rs:305–324`는 STA가 없으면 반환하고 `src/tui/analysis.rs:320–336`이 CTS를 별도 그린다. 두 함수를 연달아 부르는 `src/tui/app/navigation.rs:313–316,676–680`에서 CTS 단독·숨김을 보존하고 한 번만 그린다(`tests/tui_bc_analysis.rs:298–314`).

계획 124–128의 `clock_ink` 재생성은 `src/sta/overlay.rs:602–605`에 있다. `src/phys/spef.rs:125–156`의 memo 삽입은 도형 종류만 앞당겨 검사해도 PhysicalCell 사각형이 남는다. 참조를 Net·Port·PhysicalNet으로 먼저 좁힌다. `src/power/overlay.rs:73–90,122–147,155–166`에서 빈 net_toggles는 망 목록과 wrapper만 건너뛰고 셀 전력·VCD 값은 유지한다.

### FH-06 · 비인덱스 로더도 컴포넌트와 ID를 사용한다

계획 137, 146. `src/main.rs:519–528,561–566,574–581,597–623,1238–1249`에서 일반 SVG와 단면 모두 비인덱스 로더를 쓴다. 분석 옵션을 거부하는 쪽은 단면이다. 일반 SVG의 STA·전력은 `src/sta/overlay.rs:999–1008`, `src/power/overlay.rs:130–135`에서 메타데이터를 찾는다. `phys/gds.rs:214–231` 전체를 생략하면 ID까지 없어져 `tests/phys_gds.rs:309–333`의 장면 동등성도 깨진다.

H1 공개 로더는 기존 의미를 유지한다. 단면에 한해 합성 메타데이터 생성을 생략하되 ID는 보존하고, 해당 진입점은 H1-3의 공개 `gds/oasis` 모듈과 H1-5 호출부로 나눈다. 146행의 빈 배열 검사는 이 경로로 한정한다. H2의 지연 조회는 FH-18과 함께 적용한다.

### FH-07 · H1-3의 DEF 테이블 교체와 내부 시험 범위가 불완전하다

계획 139–146. `phys/def_lef.rs:321,582,622–627,660–666`의 `FastMap` 초기화·조회·삽입 및 `try_reserve(n)`을 모두 바꿔야 한다. `hashbrown-0.17.2/src/table.rs:881–885`의 `HashTable::try_reserve`에는 재해시 함수가 필요하고 표준 Vec과 오류 타입도 달라 현행 `.and(...)`로 연결할 수 없다. 같은 이름 해시를 조회·삽입·재배치에 쓰고 예약 결과를 따로 처리한다. `phys/gds.rs:90–103,170–181`의 내부 필드와 해제된 `children`은 외부 `tests/perf_h1_phys_io.rs`에서 직접 볼 수 없다. 내부 확인은 모듈 시험에, 공개 결과는 통합 시험에 둔다.

`phys/def_lef.rs:599–618,1193–1205`에서 사용 레이어 표시는 실제 배치 시점에만 한다(`tests/def_icc2.rs:339–346`). `net_id`를 공유하는 NETS·SPECIALNETS 핀은 누적하고 MUSTJOIN은 별도로 둔다(873–881, 959–965행). `Scan::plain` 1333–1339행에는 따옴표·역슬래시·#·세미콜론 네 구분자가 있다. `memchr3` 하나로 줄이면 문장 경계를 놓친다. 기존 루프 또는 나머지 한 문자의 선행 구간 검색을 쓴다(`tests/phys_def_stream.rs:186–239`).

### FH-08 · PATH의 방향과 선택 동작을 bbox 비교만으로 대체할 수 없다

계획 134, 146. `phys/gds.rs:648–652,708–713`은 중복점을 거른 선분도 처리한다. `tests/phys_gds.rs:511–528,880–903`은 시작점이 끝을 넘는 음수 연장에서 **원래 방향 기준 꼭짓점**까지 검사한다. min/max만 남기면 이 검사가 사라진다. 이 역전 사례는 기존 폴리곤 경로를 유지하고, 정상 수평·수직은 정확한 Rect와 경계를, 대각선·다점은 기존 꼭짓점을 확인한다. `tests/perf_f3_phys.rs:264–291`, `tests/phys_oasis.rs:124–129,249–275,1410–1417`, `tests/asic_learning_lab.rs:219–224`의 개수·폭·확장 검사도 유지한다.

`phys/hier.rs:740–762,778–781` → `scene/scene.rs:504–522`에서 선택 가능한 축 정렬 배치의 Polygon은 가장자리 허용 거리를 쓰지만 Rect는 내부만 맞는다. 소유자가 있는 리본의 기존 hit 동작을 보존할 표현을 정하거나 변환을 비선택 배선에 한정한다.

### FH-09 · SKY130의 64/44 매핑으로는 실제 PWELL을 찾지 못한다

계획 149, 154, 263. [SkyWater PDK GDS 레이어 표](https://skywater-pdk.readthedocs.io/en/main/rules/layers.html#gds-layers-information)는 nwell drawing 64/20, pin 64/16, label 64/5, pwell pin 122/16, label 64/59를 구분한다. `orfs-gcd/6_final.gds`에도 BOUNDARY 순서로 64/20 73개·64/16 75개·122/16 75개, TEXT 64/5 75개·64/59 76개가 있고 **64/44는 0개**다. tap은 `phys/presets/sky130.toml:116–119`의 65/44다. DEF/LEF는 `orfs-gcd/sky130_fd_sc_hd_merged.lef:52`의 이름을 쓴다.

`phys/pdk.rs:138–150,193–217`은 TOML에 GDS 쌍을 요구한다. pwell에 확인한 pin·label 목적을 명시하고 nwell도 해당 쌍을 분리해 연결한다. 핀 면적과 실제 well 도형을 구분해 검증한다. z=10은 nwell과 중복된다. z=5와 고유 색을 쓰고 기존 ID 보존을 위해 끝에 추가한다(`phys/presets/sky130.toml:12–22,121–137`, `tests/phys_hier_perf.rs:143–189,452–464`).

### FH-10 · GDS 이름이 이미 잘려 분기가 작동하지 않는다

계획 151–154. `phys/cross_section.rs:77–100,107–148`은 먼저 slash로 자르고 소문자화해 `role_of`에 `l64`를 전달한다. `StackRole`은 Well·Feol·Metal·**Cut·Mask**다. 원명에서 숫자 쌍을 먼저 판별하고 역할·표시를 별도로 정한다. 미매핑 전체를 지우면 `phys/pdk.rs:193–201`의 사용자 스택에서 실제 미등록 금속까지 단면·혼잡도에서 사라진다. SKY130 보조층은 확인된 용도로 제외하고 일반 입력에서 원명·기존 도체 처리를 유지한다. gcd에는 well 관련 쌍 외에도 미매핑 BOUNDARY 78/44·81/4·236/0·66/15와 TEXT 83/44가 있다. 이들까지 `phys/congestion.rs:95–98`과 cut 연결에서 확인해야 263행의 M5 위 오표시를 검증할 수 있다.

`tests/cross_section.rs:514–546`은 z 단조성과 단축명·연결을 검사한다. `tests/phys_gds.rs`와 이 시험에서 미매핑 금속의 단면 노출을 강제한 단언은 찾지 못했다. `tests/phys_hier_perf.rs:358–369`는 로더의 `L77/0` 보존 검사다. 제외된 항목으로는 datatype 표시를 검사할 수 없으므로 남는 쌍을 따로 확인한다. SVG는 `src/export/cross_section.rs:13,96`에서 폭을 보고, TUI는 `src/tui/cross_section.rs:25,527,555,573–576`의 6칸 중 화살표 1칸을 뺀 5칸을 쓰거나 열 전체를 넓힌다.

### FH-11 · STA 정렬과 CTS 부착의 책임이 분산돼 있다

계획 159–161, 281. `set_cts_report`는 `src/tui/analysis.rs:82–99`에 있다. `src/tui/app/mod.rs:457,476`은 직접 대입, 578–583·698–706행은 옵션 적용 후 별도 부착, `src/tui/sidecar.rs:198` → `src/tui/sta_state.rs:90–100`은 한 쌍을 직접 교체한다. `src/tui/app/overlays.rs:85–89`의 `set_sta`는 기존 CTS를 비운다. 각 지점에서 재정렬하면 순열을 두 번 적용하고, 순열을 지우면 다음 CTS가 원순서로 붙는다.

새 timing을 받는 두 경로에서만 안정 정렬·선택 0 초기화를 하고 **새 원본 CTS마다 한 곳에서 한 번** 같은 순열을 적용한다. 숨김 상태·동점 파일 순서·빈 skew를 유지한다. `timing/timing.rs:45,144–165`의 원래 index를 활용할 수 있다. `fixtures/synopsys/alu_timing.rpt:66,104,138`의 순열은 [0,2,1]이다. `tests/cts_skew.rs:127–141`의 [Some,None,Some]이 UI에서 [Some,Some,None]이 되어야 한다. `tests/tui_sta.rs:128–130,425–446,565–569`는 2번 hold −0.050, 3번 MET 0.850에 맞추되 439행 순환과 녹색 검사를 유지한다. `tests/l3_lab_e2e.rs:200–205`, `tests/sta_e2e.rs:239–246`도 MET까지 이동한다.

### FH-12 · OpenSTA Group을 버리면 Total의 단위와 문맥이 함께 사라진다

계획 166–168. `timing/power/report_power.rs:20–26,194–214`의 UNITS는 길이 5 고정 배열이며 원문 대소문자를 비교한다. `watts`는 `Watts`에 맞지 않는다. 198행에서 None을 반환하면 93–104행에 닫을 테이블이 없다. 일반 행 처리도 293행에서 Total을 버린다.

`orfs-gcd/gcd_power.rpt:1–11`의 두 줄 헤더에서 Group·네 열·단위를 식별하고 닫는 선 직후 Total의 네 수치만 `sum[..4]`에 반영한다. 백분율은 제외하고 정상 파싱 때 `found`를 올린다(139행). 기대값은 5.9277e−3, 3.3645e−3, 2.2758e−9, **9.2922e−3 W**, 셀 0개다. 기존 Synopsys 결과와 종료 코드를 유지한다(`tests/congestion_power.rs:772,828,1025–1030`). `src/power/overlay.rs:257–265`는 보이는 항목만 센다. painted=0 경고는 ‘표시한 항목 없음’으로 쓰고 그룹 요약만 있는 경우를 구분한다.

### FH-13 · 고유 이름 저장 함수의 반환형과 세 시험을 함께 바꿔야 한다

계획 183. `src/tui/app/navigation.rs:653–663,687–701`은 `Result<PathBuf>`, `src/tui/app/mod.rs:992–1010`의 `save_unique`는 완성한 상태 문자열을 돌려준다. 현 반환형을 유지하려면 971–988행의 `create_unique`를 장면 생성 성공 후 사용하고 flush·오류 경로를 유지한다. 또는 상태를 받는 호출부까지 바꾼다.

`tests/tui_sta.rs:727–750`은 고정 폴더를 재사용하므로 실행별 격리도 필요하다. `tests/vcd_e2e.rs:480–494`는 양쪽 pane 파일을 읽고 둘 다 정리한다. `tests/d2_export_tui_cli.rs:373–387`도 Canvas와 Waveform에서 각 한 번 같은 이름을 저장한다. 두 번째 경로와 전체 목록, 첫 사본 보존을 검사한다. 생성 전 실패 검사 `tests/perf_f5a_tui.rs:247–255`는 그대로 둔다.

### FH-14 · 이름 ID와 셀 배열 인덱스는 서로 다르다

계획 135, 210. `phys/gds.rs:164–205,261–262`의 `cell_of`는 선언 순서의 raw 셀 번호를 받는다. 최초 참조 순으로 발급한 `name_id`를 넣으면 다른 자식을 가리키거나 범위를 벗어난다. **이름 ID → by_name → raw 번호 → cell_of** 순서로 해소한 뒤 제자리 치환한다. 자식 중복 제거는 최초 순서를 지키고 미정의 이름은 기존처럼 도달 시 오류로 처리한다(`tests/phys_gds.rs:974`).

`phys/oasis.rs:13,769–789,1055–1082`도 같은 RawRef를 만든다. 반복 배치별 임시 이름, 뒤늦게 오는 CELLNAME, TEXTSTRING의 도형 위치 보정을 H1부터 함께 옮긴다. H2에서는 배치 전체 길이의 임시 RawRef와 중복 이름 배열을 계속 두면 제자리 변환의 절감량을 얻을 수 없다.

### FH-15 · DBU 방향과 bbox 복원에 필요한 문맥이 빠졌다

계획 204, 207, 209. GDS는 `phys/gds.rs:283`에서 미터를 µm로 바꾸고 OASIS는 `phys/oasis.rs:560`에서 단위의 역수를 쓴다. DEF의 `dbu`는 **DBU/µm**다(`phys/def_lef.rs:350–356,569–570,696–705`). 그대로 `um_per_dbu`에 넣으면 1000 DBU가 1 µm에서 1,000,000 µm로 바뀐다. DEF는 역수를 쓰고 기존 나눗셈과의 정밀도를 검증한다. 원시 정수·연장·반폭은 넓은 타입에서 계산하고 무손실 표현이 안 되면 원본을 유지한다.

`phys/lib.rs:246–311`의 `new/build_index`에는 자식 셀과 단위가 없다. 기존 `parent_bbox`는 `phys/gds.rs:542–563`의 변환 및 배열 네 모서리까지 담는다. 로더에서 자식·단위가 보일 때 경계와 인덱스를 만들고, 단독 생성자는 전달된 경계와 기술자를 보존하거나 필요한 인수를 추가해 호출처까지 바꾼다. H1의 bbox 재사용 경로도 함께 갱신한다.

### FH-16 · 소유자 비트와 None 값이 충돌한다

계획 200–207, 223, 279–280. 두 `repr(C)` 구조의 16/20 B·정렬 4는 맞다. 그러나 `RectRefs/RefIds`에서 `Net(0x7fff_ffff)`는 상위 비트를 세우면 `u32::MAX`가 돼 None과 충돌한다. `CompIds::Dense`도 MAX를 예약한다. 이 값은 별도 원본 표현으로 보내거나 구분 가능한 태그를 사용한다. 중간부터 소유자가 생기면 앞의 None 위치도 맞춘다. `PackedRect.layer`는 독립 u32 필드이므로 31비트로 줄일 이유가 없다.

28비트 extra 인덱스의 마지막 값은 2²⁸−1, 셀당 **2²⁸개**까지다. 할당 직전 실제 인덱스를 검사한다. cell·name ID, 최상위 배치 ID, 전체 shape 인덱스·offset 범위는 별개다. `phys/gds.rs:216–218`의 캐스트까지 점검하고, 근거 없는 셀 수 상한과 1개 이른 거부를 제거한다. `phys/lib.rs:296–307,394–397`의 긴 배열 비인덱스 순회는 유지한다.

### FH-17 · 혼합 도형의 순서와 BVH 분할 정밀도를 보존해야 한다

계획 208, 212. Rect를 앞으로 모으면 같은 레이어에서 Polygon·Label과 겹치는 순서가 뒤집힌다. `phys/lib.rs:376–411`은 최초 등장 순서를, `scene/scene.rs:787–800`은 같은 z에서 뒤 항목을 택한다. 원래 위치를 예외 도형에 기록하는 등 순서가 보존되는 접근자를 제공한다. `phys/hier.rs:461–496,525–539,584–588`의 내보내기 크기·인덱스 유무·조회와 `phys/cross_section.rs:287–303` 양쪽이 같은 전체 길이와 순서를 사용해야 한다.

`phys/lib.rs:309,398–409`의 boxes는 두 곳이고 409행은 group이다. `Sub::split`은 `&[Aabb]`의 f64 중심·크기·동률을 쓴다(534–563행). f32 선변환은 이를 바꾸고 `phys/drc.rs:186–187` 호출과 비트 단위 기준 시험(996–1003, 1052–1080, 1089–1119행)도 남아 있다. 단면에 쓰이지 않는 BVH 축소는 분리하고 현재 정밀도와 `tests/phys_v1_compact.rs:209–214`의 0.35 경계를 지킨다.

### FH-18 · H2-1의 17개 시험·4개 호출부 목록 밖에 실제 사용자가 있다

계획 197, 211. `tests/lab_loader.rs:173–196,411–422`는 OAS 컴포넌트 6개·배열 30×6·인덱스 크기를 직접 읽는다. `tests/gzip_io.rs:568`의 수동 대형 검사도 GDS 도형 50만 개를 센다. H1 신설 `tests/perf_h1_phys_io.rs`의 indexed 컴포넌트 검증도 바꾼다. 모두 논리 개수·디코딩 결과로 동일한 값을 검증한다. 빈 배열끼리 비교만 하는 `tests/phys_oasis.rs:1350–1354`가 되지 않게 한다.

`phys/cross_probe.rs:80,102`도 직접 길이와 배열을 읽는다. `src/tui/search.rs:334–362`는 새 Cow가 살아 있는 동안 이름을 쓰고 망 시작 위치도 논리 개수로 바꾼다. `src/tui/flow_session.rs:440–442`, `src/tui/inspector.rs:1106`, `src/sta/overlay.rs:999–1008`을 포함해 임시 이름 참조를 저장하지 않는다. `phys/lib.rs:780–786`의 희소 ID 조회는 유지한다. `src/power/overlay.rs:131`, `src/tui/cross_section.rs:142`는 즉시 소비하는 호출이라 일괄 수정할 근거는 없다.

### FH-19 · 공유 VIAS를 일반 자식으로 내리면 망과 깊이 의미가 바뀐다

계획 221–223. `phys/def_lef.rs:1020–1036,1193–1205`는 실제 배치의 변환·망 bbox·사용 레이어를 즉시 반영한다. `phys/hier.rs:778–781,823–836`은 컴포넌트만 상속하고 `phys/cross_section.rs:304–329`는 깊이 한계에서 자식을 생략한다. 일반 자식이면 얕은 단면에서 사라지거나 요약 상자로 그려지고, `phys/congestion.rs:359–361`의 전원망 제외와 `src/sta/overlay.rs:1095–1113`의 배선 강조도 빠진다.

공유 정의를 원래 깊이의 망 도형으로 순회해 회전·배열·소유자와 bbox를 전달한다. `src/tui/app/mod.rs:1029–1035`의 계층 깊이·칩 셀 수에서는 합성 via를 구별한다. H2-2 배정에 `tests/def_icc2.rs:58–78,297–304,339–391,426–435`와 `tests/lab_loader.rs:185–196`을 포함하고, 기존 배치 좌표·개수·미사용 레이어 검사를 보존한다.

### FH-20 · DEF 20M 추정은 절감 대상과 모수가 다르다

계획 223, 226, 289. `orfs-jpeg/6_final.def:342–347,107525`의 네 정의 호출은 10,304×3 + 2,048 = **32,960건**이다. ROWCOL과 양쪽 금속을 합쳐 201,920개 도형이다. **260,660건은 정의가 없어 Via 표식으로 남는 경로**다(`phys/def_lef.rs:1036`). H2-1 대비 절감은 201,920×24 − 32,960×20 = **4.19 MB**, 20M 환산 **1.68 GiB**다. aes도 `orfs-aes/6_final.def:193–198` 기준 9,401건·57,613개로 1.19 MB, 환산 1.21 GiB다.

| 실제 입력 | 전체 배치 / 표준셀 | 망 / 핀 쌍 | 미정의 via / 정의 배치 | 선분+패치 | 20M 환산 일부 필드 |
|---|---:|---:|---:|---:|---:|
| jpeg | 106,678 / 46,445 | 43,637 / 129,225 | 260,660 / 32,960 | 277,179 | 19.41 GiB |
| aes | 38,387 / 18,339 | 15,535 / 53,648 | 127,360 / 9,401 | 139,963 | 20.74 GiB |

메모 60–66행과 `orfs-jpeg/6_final.def:358,107298,161320`, `orfs-aes/6_final.def:209,40192,55720`의 설계 비율로 `(180×전체 배치 + 72×망 + 32×핀 + 56×표식 + 20×정의 배치 + 24×선분·패치) × 20M/표준셀`을 계산했다. 180 B는 낙관적인 104 B 메타·56 B Label 도형·20 B 참조다(`phys/def_lef.rs:772–802,924–955`, `phys/lib.rs:85–91,733–754`). Label 본체·문자열·예외 도형·인덱스·일시 할당 전부터 18 GiB를 넘는다. 12–18 GiB를 달성 전망에서 빼고 실제 입력별 피크와 표준셀 환산을 분리한다.

### FH-21 · 방향 압축안은 실수 각도를 잃고 크기 계산도 달라진다

계획 224. `phys/gds.rs:227,449–453`, `phys/oasis.rs:754–758`은 반사와 임의 실수 각도를 보존한다. `R45` 문자열 단언 유무로 반올림을 결정할 수 없다. `phys/lib.rs:734–744`에서 orient 제외 필드 합은 101 B다. 1 B 열거형은 정렬 후 104 B가 가능하지만 4 B 열거형은 최소 **112 B**다. `Other(u16)`도 1 B에 안 들어간다. H2-1의 합성 조회에서 기존 표기 그대로 생성하고 공용 메타의 SmolStr를 유지한다. DEF 저장 전용 형식을 분리할 때만 별도 크기를 검증한다.

### FH-22 · 핀 CSR은 실제 이름을 복원하지 못하고 절감량도 과대하다

계획 225. `orfs-jpeg/6_final.def:107299`에는 PIN과 *가 섞여 있다. `tests/phys_def_xprobe.rs:1113–1123,1157–1162`는 미등록 u1·u2와 별도 MUSTJOIN을, `tests/phys_def_stream.rs:195–213`은 원문 이스케이프를 보존한다. PIN 센티널 하나로 이들을 표현할 수 없다. `timing/sdf.rs:240–254`, `src/sta/overlay.rs:1212–1215`, `src/tui/inspector.rs:581,999`는 원래 핀 쌍을 쓴다.

x64에서 `(u32, SmolStr)`는 정렬 후 32 B로 48 B 대비 16 B 절감이다. jpeg 환산 핀 0.83 GiB에 망당 20 B까지 더해도 약 **1.18 GiB**다. 이번에는 H1의 정확한 길이 Vec을 유지하거나 완성 뒤 Box로 동결한다. Box도 `src/pnr/def_export.rs:225`, `tests/congestion_power.rs:234`, `tests/perf_f3_phys.rs:518`, `tests/perf_g3_phys_oasis.rs:213`, `tests/phase4_integration.rs:315`, `tests/phys_hier_perf.rs:894,900,931`, H1의 capacity 검사와 Inspector의 Vec 인수를 함께 고쳐야 한다. CSR은 원문 복원·offset·반복 망 병합 비용을 포함해 별도 판단한다.

### FH-23 · 자동 게이트는 정상 소스를 실패시키고 금지 의존성은 통과시킨다

계획 234–249. 지정 `git grep`은 현재 **종료 1, 출력 0줄**이다. 검색 경로에 `Cargo.toml:12`가 없다. 1은 무일치 성공, 0은 검토할 일치, 1 초과는 실행 오류로 구별하고 실제 금지는 workspace lint로 확인한다. 반대로 `cargo tree` 성공 뒤 `Select-String`에 일치가 있어도 외부 명령 종료 코드는 0이다. Cargo 성공과 결과 0건을 각각 검사한다. H1-3에 `Cargo.lock:2427–2438` 소유를 추가하고 352개 전체 튜플 집합의 차집합도 양방향으로 확인한다.

### FH-24 · #1은 빈 화면과 측정 실패도 통과할 수 있다

계획 60, 243–245, 253–263. `bench.py:391–398,431–443`은 SREF 1M까지, 첫 PTY 데이터까지 잰다. `bench_real.py:103–116`은 첫 출력과 마지막 출력을 나누며 미수신 값 −1도 33 이하이다. `src/tui/mod.rs:665,708`은 부드러운 카메라를 쓴다. 10M을 직접 생성해 입력부터 **첫 변경 프레임 완성**까지를 명시하고 첫 바이트·애니메이션 종료는 별도로 남긴다. 시간 초과·출력 누락은 실패로 센다.

`src/render/halfblock.rs:23–31,119–129`은 빈 칸도 `src/render/pixel.rs:22`의 RGB(14,16,22)를 칠한다. 기본색과 다르다는 검사만으로는 공백도 통과한다. 화면 장식·커서를 뺀 캔버스에서 빈 배경과 다른 실제 상·하 픽셀을 세고 Box·Braille도 같은 범위를 확인한다. `cargo bench --no-run`에 실행 파일 갱신을 맡기지 말고 각 통합 워크트리에서 `cargo build --release --locked --bin sililand`로 벤치 대상을 명시한다.

## 보완 권고 (RH)

- **RH-01 · H1 예약식의 수명을 줄인다.** 계획 136의 4,096개 표본은 `bench.py:103–151`의 28 B/SREF 앞 헤더·마스터까지 분모에 넣으면 과소 추정한다. `try_reserve_exact` 인수는 추가 개수다. 조금만 부족해도 다시 배증하며 압축 파일 길이와 해제 후 읽은 바이트도 비교할 수 없다. H2를 선택하면 이 추정기와 즉시 버릴 shrink 단계를 생략한다. H1 단독이면 동일 스트림의 레코드 구간만 표본으로 쓰고 빗나간 피크를 측정한다.
- **RH-02 · 크기와 할당 비용을 구별한다.** 계획 51–52의 Shape/CellRef/RawRef 56/96/72 B, Component/Net 128/96 B, BvhNode 28 B, SceneItem/Primitive 64/48 B는 현 필드와 부합한다(`phys/lib.rs:148–175,454–465,733–754`, `phys/gds.rs:98–103`, `scene/scene.rs:420–457`). 1–3핀의 192 B는 기존 총 슬롯 비용으로 여분은 144/96/48 B다. 33→5 B는 버킷·제어 바이트 합이며 부하율과 별개다. Label 본체는 약 56 B이고 64 B는 할당 단위 가정이다. 120 B × 20M은 2.4 GB, 2.24 GiB이며 filler까지 같은 비율이면 더 커진다.
- **RH-03 · H2-1 예상치를 저장량과 피크로 나눈다.** 계획 199–218의 청크 용량 검산은 아래 표와 같다. 청크 0의 첫 4개는 64/80 B와 외부 Vec을 쓰고, 65,537개일 때 두 번째 청크에 65,535자리가 남는다. 첫 청크와 외부 Vec은 재할당된다. 대형 스트림 전용 비공개 저장소로 제한한다. GDS 합성 메타 1.19 GiB(10M × 128 B), 20.50–22.77 GiB(172–191M)는 모두 최상위 배치일 때의 제거 가능량이다.
- **RH-04 · #4의 비교 조건을 고정한다.** `bench_real.py:48–64,155–158`에서 같은 빌드·DEF·LEF·met5로 워밍업 후 각 3회 중앙값 차이를 내고 매회 종료 코드와 실제 강조 결과를 확인한다. 마지막 실행만 성공해도 앞선 실패가 묻힐 수 있다. 106,678개 배치·43,637개 망·129,225개 핀 및 top 도형 순회까지 남아 +10 ms/+2 MiB 달성은 미확정이다. 시간 차와 PeakPagefileUsage 차를 함께 기록한다.
- **RH-05 · Die의 후보를 좁힌다.** 계획 163–164. `tests/phys_drc.rs:51–68`은 사각형만 찾는다. `phys/def_lef.rs:22–24,742–746,782–791,1248–1255`에 따라 top의 무소유 prBoundary Rect·Polygon만 world bbox로 변환하고 없으면 bounds를 쓴다. `tests/phys_def_xprobe.rs:395–403`은 다각형이다. `orfs-jpeg/6_final.def:6,580007`과 `phys/def_lef.rs:944–955`에서 877030 + 100 = 877130 nm가 맞다. `src/tui/inspector.rs:1104`, `src/tui/view.rs:613,913–915`만 바꾼다.
- **RH-06 · 초안과 근거 행을 정리한다.** 계획 103·109·152의 확인 메모, 224–225의 자문자답·감탄과 288행의 할당 0 보장을 지우고 선택한 형식·비용만 남긴다. `overview_scene`은 `phys/hier.rs:132` 메서드이고 1455행은 1366행 시험 일부다. `tests/phys_v1_compact.rs:144`는 비교 도우미다. 계획 289의 `tests/phys_def_xprobe.rs:187,317`은 60–78행의 배치 합산 도우미를 거치며 1079·1103행은 포트 라벨이다. top 배열 직접 접근을 유지해야 한다는 근거로 쓰기 어렵다. 기존 동작 검사는 모두 남긴다.

| 항목 | 검산과 해석 |
|---|---|
| GDS 현행 | 계획 47–49의 직교 짝수 폭 PATH 비율과 SREF 수는 실제 입력과 일치한다. 10M의 변환 216.8 B/건, 메타 224 B/건은 서로 다른 시점이다. `bench.py:303`은 프로세스 바닥을 뺀다. 1,150/300 MiB는 총량 기준 120.59/31.46 B다. 건당 120/30 B도 요구하면 바닥 외 1,144.41/286.10 MiB를 별도로 검사한다. |
| H2 SREF 10M | 153청크 × 1 MiB. 바닥 1.3 MiB와 `core/io.rs:247–248`의 버퍼 0.25 MiB 규모다. `phys/gds.rs:143–151`에서 읽기와 조립 시점이 다르다. 원시 배열·자식 중복을 제거하면 300 MiB는 가능해 보인다. |
| H2 jpeg | 7청크 참조 + 5청크 직교 PATH = 13.25 MiB. 나머지 PATH 3개·BOUNDARY 13,670개·TEXT 1,968개·마스터별 여유가 더 든다. 직접 저장 시 30 MiB는 가능성이 있다. 변환 전 전체 Vec을 남기면 근거가 없다. |
| Flat BOUNDARY 5M | 현행 재할당 중 `(2²² + 2²³) × 56` = 672 MiB로 676.6 MiB와 부합한다. H1 정확 용량 267.03 MiB, H2 77청크 96.25 MiB는 저장량이다. |
| H2 GDS 20M | `(172–191M) × 16 + (119–151M) × 20` = 4.78–5.66 GiB. 단면의 두 배열만 계산했다. 6 GiB 피크와 인덱스·die map이 있는 TUI 비용은 따로 측정한다. |

## Anti-Defensive-Build 가드 감사

§3의 사용자 파일·오류·기존 시험·요청 검증은 유지한다. 아래는 계획 §3과 §5를 합친 판정이다. CUT 행은 제거했을 때의 결과를 적었다.

| Guard / Mechanism | Ordinary-use trigger | User sees | Verdict (KEEP/CUT/SIMPLIFY) |
|---|---|---|---|
| H1-1 직각 네 값·기타 sin/cos, identity 단일 bbox 재사용 | 반복 SREF·반사·배열 | 일반 배치가 빨라지고 임의 각도와 배열 경계 유지 | KEEP |
| budget·zoom·ref_tree가 있을 때만 0.35/2.0 기준 병합, 나머지 hit 정렬 | 전체 칩 축소·확대 | 축소 시 밀도, 확대 시 원래 순서와 선택을 복원(FH-03) | SIMPLIFY |
| count=1 전용 분기 | 현 참조 트리는 64개 초과에서 중앙 분할, 잎 최대 16(`phys/lib.rs:221–223,306,549–565`)이라 해당 없음 | 별도 예외 없이 같은 순회 | CUT |
| 임시 collapsed 목록·무소유 summary 예산·기존 overview all | 밀집 배치와 미니맵 | 후보만 제한하고 선택·라벨·미니맵 예산 유지, 요약은 순회 중 처리 | SIMPLIFY |
| 혼잡도·RC·STA·activity clean, map 없음 건너뛰기 | 새 장면 갱신·내보내기 | 중복 칠과 불필요한 청소 감소, 기존 장면 교체 시 제거 유지 | KEEP |
| H1-2 plain/hier scratch·무이스케이프 차용 | 긴 계층명·이스케이프 이름 | trim·전체 역슬래시 제거와 구간별 1회 해제를 각각 보존(`core/name.rs:27–63`) | KEEP |
| 목표별 comp·net·exact·port·pin 표, bus 접두사·cuts·첫 일치·연속 중복 제거 | STA·SDC·CTS 이름이 일부만 맞음 | 정확한 셀·최장 망·상위 소유자 순으로 강조 | KEEP |
| RTL 방향표·AllInputs/Outputs 생략·PIN 및 xprobe 대체 | 단독 DEF 또는 Split | 방향 없는 추측을 피하고 실제 포트만 칠함 | KEEP |
| 질의 없는 pass·핀 생략, 단일 해소·공유 wires·clock 목록 | 망 클록·SDF·CTS 동시 사용 | 선택된 망의 핀은 읽고 경로·클록을 한 번씩 표시 | SIMPLIFY |
| wires 빈 집합 재검사 | `src/sta/overlay.rs:1091–1094`에 이미 있음 | 기존 즉시 반환 유지, 복제는 1078–1080행에서 줄임 | CUT |
| 빈 net_toggles·빈 wrap, foldhash·가변 이름 버퍼 | 전력 보고서만 또는 접두사 없는 VCD | 불필요한 망 이름 생성 없이 셀 전력·RTL 값 유지 | KEEP |
| SPEF 도형 필터와 memo | 셀 Rect·Polygon이 많은 배치 | 셀 윤곽을 캐시하지 않고 망만 강조 | SIMPLIFY |
| H1-3 축 정렬·유한 좌표·중복점·음수 연장·일반 polygon | GDS/OASIS 리본 | 직교 배선 저장량 감소, 방향·폭·클릭 유지 | SIMPLIFY |
| 이름 ID 표·자식별 중복 제거·OASIS 후처리 | 동일 마스터 반복 및 뒤늦은 이름표 | 배치 수·순서와 오류 위치 유지 | KEEP |
| 파일 길이 추정·4,096 표본·26/52 상한·예약 실패 대체·즉시 shrink | 혼합 셀·압축 파일 | H2 직행 시 잘못된 선예약과 재복사 제거, 입력 제한 없음 | CUT |
| index=false 일괄 생략·정적 방향 문자열·이름 버퍼 | 일반 SVG와 단면 | 단면만 메타 생략, 일반 SVG의 분석 이름과 각도 보존 | SIMPLIFY |
| DEF 헤더 예약·LEF refs·마지막 shrink | 대형 COMPONENTS 및 부정확한 선언 | 선언과 달라도 실제 항목을 읽고 이득 있는 배열만 축소 | SIMPLIFY |
| 핀 scratch·정확 길이 복사 | 1–3핀 망·같은 망 재등장 | 여분 축소와 연결 순서 보존 | KEEP |
| 23 B 초과 이름표·라벨 공유, bare 매크로 집합 | 긴 인스턴스명·LEF 없는 반복 매크로 | 표기 보존, 짧거나 이미 공유된 이름의 추가 표 생략 | SIMPLIFY |
| net_ids·boundary_layer·ViaDef의 LayerId·PDK foldhash | 반복 배선과 via | 같은 ID 재사용, 미사용 정의는 패널에서 제외 | KEEP |
| Scan 상태와 네 구분자 검색 | 주석·따옴표·이스케이프가 든 DEF | 문장 단위 유지, 단일 memchr3 누락 방지 | SIMPLIFY |
| H1-4 pwell 매핑·Well 우선대·next_z | SKY130 LEF/GDS 단면 | 정확한 z로 well 표시, 사용자 스택 재정렬 최소화 | SIMPLIFY |
| 미등록 L쌍 일괄 차단 | 사용자 PDK·미매핑 도형 | 실제 배선을 유지하고 확인한 보조층만 제외 | CUT |
| datatype 유지·SVG 폭·TUI 말줄임 | 긴 이름·스크롤 | 같은 레이어의 다른 목적 구별, 화살표 보존 | KEEP |
| H1-5 순열·active=0·CLI 최솟값과 동점 | 정렬 안 된 timing·재로드 | 첫 경로가 최악이며 CTS도 같은 경로 | KEEP |
| cts_reordered 또는 사용 후 순열 삭제 | 새 CTS를 다시 붙임 | 새 원본마다 정확히 한 번 연결 | CUT |
| prBoundary 선택·bounds 대체 | DIEAREA가 있거나 생략됨 | Die 수치와 화면 맞춤 범위 모두 정확 | KEEP |
| Group 헤더·단위·닫는 선·Total·found | OpenSTA 요약 또는 잘못된 보고서 | 총 W 표시, 가짜 셀 없음, 실제 빈 입력은 오류 | KEEP |
| power 지정 및 painted=0 경고 | 요약만 있거나 보이는 항목 없음 | stderr 한 번, 가능한 총량과 표시 결과, 정상 종료 | KEEP |
| SDC 특정 실패에만 힌트 | Tcl 변수 기반 SDC | CLI는 종료 1, TUI는 계속 열리고 상태줄에 확장 SDC 안내 | KEEP |
| field 끝 공백 및 두 도구의 CTS 옵션 | 긴 레이블·ideal clock | 값이 분리되고 도구에 맞는 플래그 표시 | KEEP |
| e 저장 전 크기 검사·원자적 고유 이름·pane 확장자 | 같은 디렉터리에 반복 저장·과대 장면 | 원본 보존, 새 경로 표시, 실패 전 빈 파일 없음 | KEEP |
| H2-1 SegVec 청크·첫 청크 성장 | 길이 미상 대형 GDS·gz | 전체 배열 재할당 감소, 소형 셀 낭비 제한 | SIMPLIFY |
| 회전·반사·extra 비트, AREF·실수·비단위 배율 예외 | 일반 배열·임의 회전 | 반올림 없이 원래 위치 복원 | KEEP |
| CompIds/RectRefs의 None·Identity·Dense·Packed, 예외 도형 | 소유자 없는 도형·DEF 망·홀수 폭 | 셀·망 선택과 정밀도 유지, 충돌 값은 별도 표현 | KEEP |
| 별도 layer 31비트 컷·셀 수 선제 상한 | 실제 필드 한계와 불일치 | 표현 가능한 입력을 그대로 읽음 | CUT |
| 실제 u32·28비트 변환 검사·기존 비인덱스 순회 | 표현 한계에 이른 파일 | 손실 없는 순회 또는 정확한 로드 오류, ID 순환 방지 | KEEP |
| DBU 기본값·이름 제자리 해소·혼합 인덱스 | 수동 생성·전방 참조·혼합 도형 | 추정 단위로 원본을 바꾸지 않고 원순서 유지 | SIMPLIFY |
| synthetic_components·Cow·합성 개수 | 검색·Inspector·교차 탐색 | 필요한 메타만 생성하고 기존 이름·개수 유지 | KEEP |
| BVH 임시 f32 전환 | 단면은 이 인덱스를 만들지 않음 | 기존 정밀도와 결정적 분할 유지 | CUT |
| H2-2 RefIds·공유 via·미정의 marker | DEF 정의 재사용 또는 기술 LEF via | 실제 정의만 공유하고 망·깊이·표식 구별 | SIMPLIFY |
| 방향 열거형·Custom·정수 근사 | 정수가 아닌 회전 | 기존 각도와 반사 문자열 유지 | CUT |
| Box 핀 동결·CSR offset·PIN 전용 태그 | 작은 망과 미등록 연결 | Vec 또는 Box로 원문 보존, CSR은 분리 | SIMPLIFY |
| 작업량 중단선·별도 반론란 | 추정 LOC 초과·근거 있는 이견 | 범위 재검토에 쓰고 필수 수정·검증을 중간에 끊지 않음 | SIMPLIFY |
| 루트 동결·잠금/의존성·실행 파일·결과 검증·생성물 한정 정리 | 동시 개발과 재측정 | 사용자 파일과 재현성 유지, 실제 실패만 차단 | KEEP |

## 병렬 격리·파일 겹침·게이트 점검

| 항목 | 판정과 조치 |
|---|---|
| H1-A 파일 | 계획 97–100의 중괄호를 풀면 각 4·6·10·6개로 총 26개, 여섯 쌍 모두 교집합 0개다. `phys/lib.rs`는 H1-1, phys Cargo.toml과 누락된 루트 Cargo.lock은 H1-3 전담이다. `PhysGeom::label`은 이미 `impl Into<SmolStr>`다(`phys/lib.rs:98`). H1-3은 `tests/phys_hier_perf.rs`를 건드릴 필요가 없다. |
| H1-1 단독 | FH-02 수정 필요. `phys/congestion.rs:189–196`의 기존 제거 동작을 유지하고 phys 재노출까지 끝내면 H1-5에 의존하지 않는다. |
| H1-2 단독 | FH-04의 미사용 `pub(crate)` 진입점은 후속 호출 전 `-D warnings` 위험도 있다. 공개 모듈 경로로 해소한다. `src/power/overlay.rs:251–264`의 paint는 Fn이므로 외부 가변 scratch를 캡처하면 FnMut로 조정하거나 빌림을 호출 내부로 제한한다. |
| H1-3 단독 | FH-06–08·14와 lock 갱신이 필요하다. 공개 로더 사용처를 H1-A에서 함께 수정하지 않는다. `Cargo.toml:28,31`, `Cargo.lock:932,1273`에 hashbrown 0.17.2와 memchr 2.8.4가 이미 있다. |
| H1-4 단독 | 유효한 Cut·Mask 이름, 고유 z와 색으로 FH-09–10을 처리할 수 있다. H1-3의 pdk.rs 변경과 독립이다. 네 작업 모두 아직 계획 단계여서 단독 빌드 통과를 인증하지 않았다. |
| 순차 통합 | H1-5가 181행에서 수정할 `src/sta/cts_overlay.rs:287`이 101행 목록에 빠졌다. H1-2 종료 후 인계하거나 안내문만 그쪽에서 고친다. H2는 H1 신설 시험까지 인계한다. 미추적 계획·검수 문서는 758a859 기반 새 워크트리에 자동 복사되지 않는다. |
| silista v0.1 | `silista-v0.1-worker-brief.md:18–33`은 루트의 core·liberty·netlist·spef·timing만 참조한다. `crates/sililand-{netlist,timing}/Cargo.toml`의 기본 기능은 비어 있다(각 16–27, 10–19행). core 이름 함수 추가와 timing 내부 전력 파싱은 소비 API를 바꾸지 않는다. power 모듈도 컴파일되므로 `timing/lib.rs:5–9,15–25`의 공개 경계와 기본 기능을 끈 빌드 검사를 유지한다. |
| 격리 조건 | main을 758a859에 동결하고 작업·통합 트리와 target을 분리하면 동시 개발이 가능하다. 별도 트리의 phys·lock은 루트 경로 의존성에 닿지 않는다. 양쪽 검증 뒤에만 동기화·재시험한다. 점검 시 `../silista`는 없어서 실제 연동 빌드는 미확인이다. |
| package·lock | `cargo package --locked --offline --list`는 현재 종료 0이다. `Cargo.toml:53–63`이 계획·검수 문서를 제외한다. 실제 포함 소스나 Cargo.lock의 미커밋 변경은 별개다. 갱신한 lock을 포함한 깨끗한 통합 커밋에서 정식 검사한다. 작업 중 목록 조회에만 `--allow-dirty`를 쓸 수 있고 낡은 lock은 해결하지 못한다. |
| 기타 게이트 | 현행 lock 361개 중 외부 고유 튜플 352개, `cargo tree --locked --offline -e normal --prefix none` 금지 패키지 0줄이다. FH-23의 종료 처리 뒤 fmt·clippy·workspace·두 no-default-features·bench와 §4.2를 순서대로 검증한다. 벤치 스크립트는 보존하고 실행 파일과 작업 경로를 통합 트리 전용으로 지정한다. |

## 정책 결정 (H-D1~H-D5) 검토

| 결정 | 검토 |
|---|---|
| H-D1 | **B 우선**. A는 FH-01과 96 B 참조 하한상 최종 목표를 충족하지 못한다. B의 다섯 목표 달성은 실측 전이다. C는 FH-19–22를 반영해 DEF 효과와 작업 범위를 다시 결정한다. H2의 공개 필드 변경은 0.10.0에 한정한다. |
| H-D2 | **B2**. `orfs-jpeg/sta_max.rpt:33,712`에서 첫 값은 3.1146, 최저는 60개 중 21번째 −0.4843 ns다. `orfs-gcd/6_finish.rpt:226`의 최저는 8개 중 3번째 −1.40 ns다. B1은 jpeg에서 21/60으로 열려 #5와 다르다. A는 파일 순서 계약을 바꾼다(`tests/sta_parsers.rs:51–56,362–376`, `tests/lab_loader.rs:384–387`). ‘7건’은 실행 확인 수치로 쓰지 않는다. B2의 CLI는 `src/main.rs:617,665` 모두 첫 최솟값을 쓴다. |
| H-D3 | **B**. A는 명시된 다섯 이슈가 남는다. #8은 `timing/sdc.rs:320,682`·`tests/sta_parsers.rs:796` 원문을 유지한다. `src/main.rs:339`와 달리 `src/tui/sidecar.rs:77,183–215`는 안내를 한 줄로 합쳐 계속 실행한다. #13의 `src/tui/view.rs:924–929` 공백 방식은 짧은 필드를 보존한다. `README.md:14`, `src/sta/cts_overlay.rs:287`, `src/tui/analysis.rs:474`에 도구별 옵션을 구별해 적는다. |
| H-D4 | **A**. `Cargo.toml:11–12`의 unsafe 금지를 지킨다. mmap 캐시·병렬 DEF 파서는 현재 범위 밖이다. 병렬 처리 자체에는 unsafe 예외가 필요하지 않다. |
| H-D5 | **B**. A는 `tests/phys_def_xprobe.rs:160,334`의 돌출 핀 범위를 잃는다. `tests/pnr_def_bridge.rs:355`는 두 경로의 동등성을 비교하므로 단독 실패를 단정하지 않는다. B는 RH-05 기준으로 877.100 × 877.100 μm를 표시하고 기하 범위를 보존한다. |
