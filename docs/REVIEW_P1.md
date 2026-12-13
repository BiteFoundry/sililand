# Phase P1 성능 최적화 계획 검수

## 핵심 판정

**v1.0은 수정 후 착수한다.** 네 트랙의 파일 분리는 유지한다. 분기 전에는 P0 직후의 회로도 기준값과 공통 생성자 변경을 정리한다. 최우선 수정 대상은 A의 혼잡 배선 수 하락, B의 DEF 인덱스 누락, C의 단색 경계 테스트 파손, D의 희소 비트 ID에 따른 과도한 할당이다. 시간 목표는 유지하고 같은 입력에서 배선 수와 출력도 함께 비교한다. (`docs/PHASE_P1_PLAN.md:42-46`, `docs/PHASE_P1_PLAN.md:119-125`)

검수 기준은 `C:\Users\user\source\sililand`의 `main`, `99cd741`과 미병합 P0~P3 계획서다. 아래 코드 줄 번호는 이 커밋을 가리킨다. Windows x86-64에서 기존 debug 테스트 실행 파일 19개를 직접 실행해 **174건 통과, 기존 ignore 2건**을 확인했다. `flow_runner`는 현재 Unix 전용으로 0건이다. 별도 release `phys_hier_perf` 12건도 통과했다. 기존 Criterion 추정값, 컴파일러로 확인한 타입 크기, 별도 배선 모의실험을 구분해 기록했다. (`tests/flow_runner.rs:4`, `tests/phys_gds.rs:213`, `tests/yosys_netlist.rs:554`, `docs/PHASE_P0_PLAN.md:71`)

## 착수 전에 고칠 16건

### P1.0 공통 준비와 핀 기준

1. **회로도 다이제스트가 선행 변경만으로 달라진다.** 10개 설계의 모든 모듈에서 `format!("{:?}", scene)`을 FNV-1a에 넣는다. P0.0의 `Instance(ModuleId, InstanceId)`는 인스턴스가 있는 장면의 문자열을 바꾼다. P0-A의 추출 결과도 달라질 수 있다. P1-C가 `Scene`에 비공개 필드를 추가하면 파생 `Debug`가 캐시까지 출력한다. `PartialEq`만 수동 구현해도 이 동작은 남는다. P0.0에서 소속 모듈을 검증하고 해당 차이만 반영한다. P0 병합 직후 10건을 고정하고 P1.0과 D 1단계에서 그대로 비교한다. C는 캐시를 생략하거나 기존 여섯 필드와 순서 그대로 `Debug`를 유지한다. D 2단계에서만 병합 전후 선분·마커를 대조해 실제로 변한 값만 갱신한다. (`docs/PHASE_P0_PLAN.md:28-31`, `docs/PHASE_P0_PLAN.md:57`, `docs/PHASE_P1_PLAN.md:119`, `docs/PHASE_P1_PLAN.md:221`, `src/scene.rs:460-470`, `tests/schematic_layout.rs:576-630`)

2. **공통 커밋이 A·B·D의 Clippy를 막는다.** 현재 세 Surface는 단위 구조체다. 기존 rlib에 대해 `clippy-driver -D warnings`로 `HalfBlockSurface::default()`의 `default_constructed_unit_structs`와 `SmolStr` → `SmolStr`의 `.into()`에서 `useless_conversion`을 재현했다. P1.0에서 세 정의를 빈 중괄호 구조체로 함께 바꾸고 호출처를 전환한다. 박스는 `Box::<BoxSurface>::default()`처럼 타입을 명시할 수 있다. 누락된 `src/schematic/route.rs:251`의 `range.label().into()`도 이때 고친다. `:156`의 문자 수 계산은 그대로 된다. P1.0 단독 게이트에 각 트랙이 쓰는 `cargo clippy --all-targets -- -D warnings`를 포함한다. (`docs/PHASE_P1_PLAN.md:54-69`, `docs/PHASE_P1_PLAN.md:161`, `src/render/mod.rs:79-80`, `src/render/mod.rs:178-180`, `src/render/braille.rs:72-73`, `src/render/halfblock.rs:43-44`)

3. **`net_id`는 포트가 속한 모듈에서 만든 넷을 가리킨다.** 현재 `Port` 리터럴 6곳은 계획에 있다. Verilog는 `add_net` 반환값을 저장하고 비ANSI 헤더 재정렬 때 `PortId`만 바꾼다. Yosys는 `nets.add`를 포트 생성 앞으로 옮겨 출력 별칭도 자기 넷을 갖게 한다. 비트 최초 소유자는 입력일 수 있다. 넷 없는 BlackBox·primitive 리프와 P0 신규 게이트는 `None`이다. 수동 테스트는 `add_net`의 결과를 쓴다. 벤치의 4번째 포트 `w199`는 `PortId(3)`, **`NetId(202)`**다. `w1999`도 같은 규칙이다. A와 D가 이름으로 찾는 예외도 동일하게 정한다. `None`인 리프만 있는 경우 전 모듈 이름 맵을 미리 만들 필요가 없다. (`src/verilog.rs:358-378`, `src/verilog.rs:389-403`, `src/verilog.rs:516-545`, `src/yosys.rs:166-195`, `src/yosys.rs:415-423`, `tests/schematic_layout.rs:43-52`, `benches/sililand_bench.rs:46-65`, `benches/sililand_bench.rs:110-116`, `benches/sililand_bench.rs:161-168`, `docs/PHASE_P0_PLAN.md:70`)

   `SourceSpan.file`은 `Arc<Path>`로 바꾸고 `view.rs:817`에서는 `s.file.as_ref()`를 쓴다. `Diagnostic.file`은 `PathBuf`로 둔다. `Arc::from(file.as_path())`를 매 스팬에서 실행하면 같은 경로도 매번 할당한다. D에서 기존 `Sources` 파일별 색인과 경로를 함께 보관해 `Arc`를 복제한다. `label`은 기존 `format_smolstr!`를 재사용한다. 긴 식의 힙 할당과 Inspector의 `String` 변환은 남는다. 기존 `ends_with`·문자열 비교는 유지한다. (`src/ir.rs:23-35`, `src/ir.rs:76-84`, `src/verilog.rs:123-149`, `src/verilog.rs:228`, `src/tui/view.rs:813-825`, `tests/verilog_fixtures.rs:101`, `tests/verilog_fixtures.rs:125`)

### P1-A 배치와 배선

4. **Prim과 동률 조기 종료를 분리한다. 혼잡 6건을 새 결과로 덮으면 두 회귀가 가려진다.** 기존 입력 생성기·비용·힙 순서·history·rip-up을 JavaScript로 독립 모의 실행했다. 경로 부재를 판정할 때는 보조 BFS를 생략하고 A* 큐가 빌 때까지 탐색했다. 현재 4개 `RoutingResult` 해시와 6개 혼잡 수가 모두 일치했다. Prim은 0번 핀에서 시작해 `(맨해튼 거리, 미연결 v, 연결 u)` 순으로 선택하고 `v`에서 `u`를 향해 검색하다 같은 넷을 만나면 종료했다. 표의 변경 행은 이 조건의 모의 결과다. (`docs/PHASE_P1_PLAN.md:122`, `docs/PHASE_P1_PLAN.md:174-178`, `src/pnr/route.rs:124-194`, `src/pnr/route.rs:285-334`, `tests/pnr_route.rs:331-407`)

   | 조건 | 완전 배선 핀 4건 순서 | 혼잡 30넷, seed 0~5의 최선 배선 수 |
   |---|---|---|
   | 현행 | 40, 40, 80, 80 | 19, 17, 18, 16, 20, 20 |
   | `>`만 `>=`로 변경 | 40, **39**, 80, 80 | 19, 17, 18, 16, 20, 20 |
   | Prim + 점 휴리스틱 + 계획의 조기 종료 | 40, 40, 80, 80 | **18, 16**, 18, 17, 20, 20 |

   `random_pins(7959, 40, 24, 40)`은 0부터 센 pass 0에서 37, 1~22에서 39, 23에서 40에 도달했다. 동률도 실패로 세면 pass 4에서 끝난다. 현행 핀은 `f386f9a2fd99b55c`다. 동률 동안 history가 변한다. 기존 `>`와 실제로 뜯은 경로가 없을 때의 종료를 우선 적용한다. Prim은 고팬아웃부터 평가한다. 2~4핀의 기존 순서를 보존하면 이 테스트의 기대값도 보존할 수 있다. **각 seed의 기존 수를 하한으로 유지**하고 완전 배선·노드 배타·비아·최대 직선·결정론을 확인한 뒤 경로 표현 차이만 재고정한다. (`src/pnr/route.rs:22-26`, `src/pnr/route.rs:168-190`, `tests/pnr_route.rs:182-213`, `tests/pnr_route.rs:298-326`, `tests/pnr_route.rs:411-456`)

5. **목표가 기존 트리 전체일 때 `distance(j,u)`는 실제 남은 비용보다 클 수 있다.** 예를 들어 M1에 `(0,0)~(10,0)`이 연결됐고 `u=(0,0)`, `j=(11,0)`이면 실제 비용은 한 칸인데 추정값은 11이다. 같은 넷을 처음 만나면 끝내는 방법은 긴 우회와 불필요한 rip-up을 만들 수 있다. 기존 트리 bbox 하한을 유지하고 `u` 방향은 동점 정렬에 쓰거나, 점 목표의 근사 경로로 명시하고 길이·비아·연결 수를 비교한다. Prim 간선 순서는 부모가 이미 연결된 순서여야 BFS 시작점도 유효하다. 고팬아웃 넷에서 `pts.contains`와 단순 Prim은 각각 핀 수의 제곱 비용이다. (`src/pnr/route.rs:15-17`, `src/pnr/route.rs:104-121`, `src/pnr/route.rs:209-243`, `src/pnr/route.rs:263-266`, `src/pnr/route.rs:312-343`, `docs/PHASE_P1_PLAN.md:174`)

6. **증분 비용과 합법 배치의 경계를 정한다.** 현재 `legalize`는 행 넘침과 폭순 재배치로 이동 대상 외 셀도 바꾼다. 승인 전에는 두 셀의 인접 넷 합집합을 한 번씩 평가하고 거절 시 좌표·행 부하·비용을 모두 복원한다. 에폭 끝에는 합법화한 복사본의 `total_hpwl`로 `best`와 표시값을 계산한다. 합법 좌표로 다음 에폭을 시작하면 행과 넷 캐시를 그 좌표로 다시 맞춘다. 페널티는 HUD에 섞지 않는다. 좌표 차를 구하기 전에 `i64`로 올리고, 핀 오프셋과 동일 셀의 복수 단자 제외 규칙을 유지한다. CSR은 영향 넷을 찾는 비용만 낮춘다. 각 넷의 극값을 다시 구하면 비용은 그 넷들의 총 단자 수에 비례한다. (`src/pnr/mod.rs:198-236`, `src/pnr/place.rs:75-121`, `src/pnr/place.rs:178-193`, `src/pnr/place.rs:213-285`, `tests/pnr_place.rs:95-125`, `tests/pnr_place.rs:228-250`, `docs/PHASE_P0_PLAN.md:72`)

7. **압축 이후에는 두 검색과 취소 경로를 함께 바꾼다.** `pin`은 layer 0의 `w*h`칸만 둔다. 현재 BFS와 A* 모두 3층 인덱스 `j`로 `pin[j]`를 읽어 위층에서 범위를 벗어난다. 두 경로에서 `j < plane`일 때만 핀을 검사하고 가장자리에서 `i-1`·`i-w`·`i-plane`을 미리 계산하지 않는다. `search(None)`은 현재 장애물을 통과하는 두 번째 탐색을 시작한다. 취소 시에는 그 전에 반환해 `Done`까지 차단한다. 경로 커밋 때에만 혼잡도와 길이를 더하고 rip-up 때 한 번만 뺀다. 최선 패스는 당시의 독립 결과로 남긴다. 기존 순서인 전체 수평 → 전체 수직 → 정렬·중복 제거한 비아도 유지하면 캐시 때문에 핀을 바꿀 일이 줄어든다. (`src/pnr/route.rs:178-195`, `src/pnr/route.rs:227-239`, `src/pnr/route.rs:298-324`, `src/pnr/route.rs:369-435`, `src/pnr/mod.rs:262-282`, `tests/pnr_integration.rs:121-141`)

### P1-B 물리 레이아웃

8. **DEF 로더의 `cells[0]` 가정부터 없앤다.** 현재 `read_def`는 0번 셀만 인덱싱한다. 매크로 3개 뒤에 top을 추가하면 첫 매크로만 인덱싱되고 top의 DIEAREA·배선·나머지 핀이 화면에서 사라진다. `load_def`는 GDS처럼 전 셀의 형상과 참조를 한 번 인덱싱하고 `load_def_unindexed`는 둘 다 건너뛴다. 내보내기는 개수 64를 넘는 참조도 인덱스 없이 원본 순서로 순회한다. 공용 매크로를 만들 때도 `UsedLayers`에 핀·OBS를 넣어야 `Walk.colors`가 해당 색을 찾는다. 현재 indexed/unindexed 동치 검사는 DEF에 `None`을 넘기므로 LEF가 있는 입력도 비교한다. (`docs/PHASE_P1_PLAN.md:194-201`, `src/phys/def_lef.rs:179-187`, `src/phys/def_lef.rs:240-249`, `src/phys/def_lef.rs:283-297`, `src/phys/gds.rs:139-143`, `src/phys/hier.rs:169-196`, `tests/phys_gds.rs:310-334`)

9. **공유할 형상과 배치별 이름·참조·경계를 나눈다.** 자식 외곽·핀·OBS의 `ref_id`는 비우고 부모의 `comp_id`를 상속한다. `s.ref_id.or(comp...)`는 형상 쪽이 우선이므로 첫 배치 ID를 넣으면 같은 매크로가 전부 첫 인스턴스로 선택된다. 이름은 top에 `Component(id)`가 붙은 중앙 라벨로 한 번씩 둔다. LEF 없는 컴포넌트는 원점 마커와 왼쪽 라벨을 유지한다. (`src/phys/hier.rs:247-250`, `src/phys/hier.rs:272`, `src/phys/def_lef.rs:349-400`, `tests/phys_def_xprobe.rs:146-170`, `tests/phys_def_xprobe.rs:268-294`, `tests/phase4_integration.rs:300-328`)

   기존 행렬 기준으로 `N/W/S/E`는 반사 없이 `0/90/180/270°`, `FN/FS/FW/FE`는 X축 반사 후 `180/0/90/270°`다. LEF `ORIGIN` 보정은 이미 핀과 OBS에 들어 있다. `ref_origin`은 배치점에서 회전한 **SIZE 외곽**의 최솟값을 빼고 `origin_um`은 입력 배치점으로 둔다. `parent_bbox`는 외곽 밖 핀까지 포함한 자식 전체, `PhysComponentMeta.bbox`는 화면 좌표의 외곽이다. `tagged`의 `&PhysGeom`으로 임시 변환값을 반환할 수 없으니 소유한 결과를 수집하고 `rects/vias/labels` 및 `die: Vec<&PhysGeom>`도 맞춘다. 8방향 고정 좌표·박싱된 DIEAREA 점 순서·`1e-9` 정밀도는 유지한다. 같은 `blk`를 8회 쓰는 기존 fixture가 공유를 검증하기 좋다. (`src/phys/def_lef.rs:109-124`, `src/phys/def_lef.rs:363-371`, `src/phys/def_lef.rs:494-516`, `src/phys/mod.rs:267-280`, `tests/phys_def_xprobe.rs:58-98`, `tests/phys_def_xprobe.rs:312-378`)

10. **BVH의 가지치기 조건과 방문 순서가 결과에 영향을 준다.** `f64` 폭 0.7, 줌 0.5는 정확히 0.35라 유지된다. `max_extent: f32`로 반올림한 뒤 `f64`로 곱하면 0.349999994라 서브트리 전체가 탈락한다. 상한은 `f64`로 두거나 위로 반올림한다. 아핀 행합 상계는 변환하는 사각형에 타당하다. `Via` 마커는 현재 배율과 무관한 0.72를 쓰므로 축소 배율까지 곱하면 잎 조건과 달라진다. `Label`에 무한대를 주면 한 개만 있어도 해당 루트 전체의 크기 가지치기가 막힌다. 리프에서는 개별 bbox·가시성·기존 LOD 판정을 계속한다. (`docs/PHASE_P1_PLAN.md:104-106`, `src/phys/hier.rs:20-30`, `src/phys/hier.rs:193-207`)

   `select_nth_unstable_by`가 `shapes` 원본을 보존해도 순회 결과는 달라진다. 같은 z에서는 장면 삽입 순서가 그리기와 클릭의 우선순위다. 동일 중심은 원본 인덱스로 정렬하고 겹치는 같은 층 셀 핀과 상위 배선의 우선순위를 정한다. DEF 매크로 도입 후에는 부모 배선 다음에 자식이 방문된다. 기존 `tests/phys_gds.rs:331`은 두 export의 일치만 검사한다. Split에서 같은 좌표를 누를 때 같은 대상을 얻는지 함께 확인한다. (`src/phys/hier.rs:175-190`, `src/scene.rs:532-558`, `tests/phase4_integration.rs:405-437`)

### P1-C 장면과 렌더러

11. **길이만 검사하는 `item_bounds`는 잘못된 위치로 컬링한다.** 공개 `scene.items[i]`의 좌표 변경·같은 길이 교체·순서 변경은 길이가 그대로다. `set_items`도 단순 대입만 하면 일반 장면의 `bounds`는 이전 값이다. 현재 내부의 직접 대입은 물리 장면 한 곳이고 회로도는 용량만 줄인다. 우선 `visible_items_into`로 레이어 조회와 정렬을 한 번으로 줄인다. 캐시가 실제로 필요하면 변경을 한 경로에서 관리할 수 있는 장면에 한정한다. 물리 쿼리에서는 항상 전체 칩 `bounds`와 `isotropic_svg`를 복원한다. 빈 도형을 제외할 경우 첫 **유효** 도형을 기준으로 합집합을 시작한다. (`docs/PHASE_P1_PLAN.md:69`, `docs/PHASE_P1_PLAN.md:221-224`, `src/scene.rs:359-377`, `src/scene.rs:461-491`, `src/phys/hier.rs:151-157`, `src/schematic/mod.rs:108-112`)

12. **HalfBlock `:355`와 `:358`도 바뀐다.** `(40,2)`와 `(2,2)`는 세로 외곽선이다. 배율 `(1,2)`에서 각 셀의 도트 y=4와 5가 모두 선 위에 있다. 단색 공백 방식이라면 각각 `" " + bg(YELLOW)`, `" " + bg(dim(BLOCK))`이다. 기존 `fg` 단언을 유지한다는 표와 맞지 않는다. `:331-339,355,358,370`을 포함해 두 픽셀을 복원해 색을 확인하고 가로선처럼 위아래가 다른 위치는 `▀`와 양쪽 색을 직접 검사한다. 라벨·숨김·하이라이트·`:357,369,392`도 유지한다. 재사용 Buffer에서 이전 기호와 스타일이 남지 않게 하고 `phase2_integration`의 실제 반블록 출력도 검사한다. (`docs/PHASE_P1_PLAN.md:124`, `tests/render_surfaces.rs:110-116`, `tests/render_surfaces.rs:322-396`, `src/render/pixel.rs:122-138`, `src/render/halfblock.rs:59-76`, `tests/phase2_integration.rs:119-121`, `tests/pnr_integration.rs:169-177`)

13. **직접 픽셀 쓰기는 가는 금속선의 밝기와 화면 경계를 보존해야 한다.** 104k 입력의 400개 타일은 각각 가로·세로 금속선 각 20개, via 200개, L자 poly 20개를 담고 있다. 전체 보기 두 크기에서 남는 16,000개는 두께 0.4 μm의 사각형이다. HD에서 짧은 변은 약 0.08~0.17px다. 정수 반올림으로 채우면 선이 빠지고 양쪽 변을 같은 픽셀에 쓰면 과하게 진해진다. 기존 AA hairline과 부분 픽셀 면적, `fill_rgba`·`rgba` 및 레이어 알파를 기준으로 비교한다. 원래 네 변을 따로 클립해 화면 바깥 사각형이 뷰포트 테두리로 변하지 않게 한다. P0의 역전 좌표 정규화와 이중 테두리 최소 간격도 유지한다. (`tests/common/gds_gen.rs:26-65`, `src/scene.rs:621-635`, `src/render/raster.rs:45-81`, `src/render/raster.rs:153-189`, `src/render/raster.rs:249-254`, `src/render/box_tui.rs:85-104`, `docs/PHASE_P0_PLAN.md:72`)

   텍스트는 화면 셀 기준 앵커와 글리프 오프셋을 적용하고 음수·우측 잘림을 처리한 뒤 슬라이스를 만든다. `fw=4`이면 5픽셀 글리프의 `ox=-0.5`다. `?` 대체와 비강조색도 유지한다. 반투명 선이 교차하면 한 경로로 합친 결과와 두 번 합성한 결과가 다르다. 특히 다음 Polygon의 fill보다 앞선 stroke가 늦게 그려지면 순서가 뒤집힌다. 이 벤치에 텍스트와 선 배칭은 기여하지 않으므로 배칭을 먼저 뺀다. (`src/render/raster.rs:83-103`, `src/render/raster.rs:205-241`, `tests/render_surfaces.rs:405-474`)

### P1-D 회로도·입력·내보내기

14. **`len <= 1`에서는 정렬만 생략한다.** 핀 초기 y는 0이고 `order_pins`의 마지막 루프가 한 개짜리 핀에도 `node.y + first_row`를 준다. `pack`의 단일 구간 정답은 `([0], 1)`이며 빈 구간은 `([], 0)`이다. 빈 모듈에도 `columns.len()-1`이 유효해야 한다. 정렬·중복 제거한 유향 간선을 역순 DFS로 소비하는 변경은 타당하다. `:309`의 무향 이웃은 양쪽 열의 무게중심 계산에 계속 필요하다. (`docs/PHASE_P1_PLAN.md:258`, `src/schematic/mod.rs:96-98`, `src/schematic/mod.rs:216-244`, `src/schematic/mod.rs:292-315`, `src/schematic/mod.rs:402-430`, `src/schematic/route.rs:131-145`, `src/schematic/route.rs:340-367`)

   `emit_net`은 핀 스텁들, 수직 트랙들, 마지막 수평선 순서다. 바로 이웃한 두 항목은 보통 이어지지 않는다. 같은 넷·층·버스·색의 실제 공유 끝점만 잇고 분기와 핀을 정점으로 남긴다. T자에서 선분 내부는 차수 2로 계산하고 접점 마커를 기존 좌표 순으로 한 번씩 낸다. `junction_sweep_matches_scan`과 `pack_matches_first_fit`은 `--test schematic_layout`으로 실행되지 않으므로 `cargo test --lib schematic::route`를 D에 넣는다. `assert_gate_pins`는 `tests/yosys_netlist.rs:185`에 있다. 두 통합 테스트의 `windows(2)`로 병합 전후 넷별 선분을 비교할 수 있다. (`src/schematic/route.rs:204-251`, `src/schematic/route.rs:269-290`, `src/schematic/route.rs:407-444`, `tests/schematic_layout.rs:245-261`, `tests/yosys_netlist.rs:108-131`)

15. **Yosys의 최대 비트 ID를 그대로 할당 길이로 쓰지 않는다.** 현재 희소 ID 검사는 홀수에 `1 << 40`을 더한다. 이 환경에서 소유권 슬롯은 12B라 최대값까지 채우면 약 12 TiB를 요구한다. 기존 `bit_count + 2`를 유지하거나 그 범위 안에서만 최댓값으로 줄이고 그 밖은 기존 `sparse`에 둔다. `Const(u8)`은 `0/1/x/z`를 경계에서 처리하고 LSB 우선 상수 묶음과 묶음 순서를 각각 뒤집어 `4'b1000`과 혼합식 순서를 보존한다. `Nets::ids`의 `contains`는 서로 다른 넷이 많은 경우에 남는 별도 비용이다. (`docs/PHASE_P1_PLAN.md:261`, `src/yosys.rs:68-90`, `src/yosys.rs:151-164`, `src/yosys.rs:246-285`, `src/yosys.rs:299-364`, `tests/yosys_netlist.rs:628-650`)

   Verilog는 P0의 스코프 진입·이탈과 암시적/빈 포트·와일드카드·선언 할당·내장 게이트 수집을 유지한다. `SourceText`의 최상위 노드를 고른 뒤 모듈 내부 수집에 이 규칙을 적용한다. 선언 뒤 처리할 인스턴스와 assign은 원래 순서로 재생해야 처음 본 암시적 넷의 ID가 유지된다. BlackBox별 `HashSet`은 중복 판정에만 쓰고 최초 포트 순서는 `Vec`에 남긴다. `eval`의 단순 정수 경로가 실패하면 P0의 괄호·단항 부호 평가로 넘긴다. (`docs/PHASE_P0_PLAN.md:70`, `src/verilog.rs:233-265`, `src/verilog.rs:405-412`, `src/verilog.rs:475-498`, `src/verilog.rs:533-546`, `tests/verilog_fixtures.rs:247-268`)

16. **SVG 성공 메시지는 마지막 쓰기가 끝난 뒤에 낸다.** 기존 String용 `let _ = writeln!`을 I/O로 옮기면 쓰기 오류가 사라질 수 있다. CLI가 `BufWriter<File>`을 소유하고 `write_svg(..., &mut out)?` 다음 `out.flush()?`까지 경로 문맥을 붙여 전파한 뒤 `Exported`를 출력한다. 일반·등방성 경로 모두 `export_svg`와 같은 writer를 쓴다. 보이는 빈 그룹, z 동률 순서, 소수 1/2/3자리, 이스케이프, 레이아웃 금속 마스크 제외, Plotter 텍스트 구멍을 유지한다. `L999/7`을 `L999-7`로 바꾸면 두 이름이 충돌하고 기존 바이트 유지 조건도 깨진다. 이번 변경에서는 기존 ID 정책을 유지한다. (`docs/PHASE_P1_PLAN.md:252-256`, `src/main.rs:237-270`, `src/export/svg.rs:39-118`, `src/export/svg.rs:694-748`, `tests/render_export.rs:346-367`, `tests/svg_plotter.rs:323-343`, `tests/pnr_route.rs:630-679`)

   `e` 키는 현재도 전체 `String`을 만든다. CLI만 범위로 잡으면 이 경로는 그대로 두고, 양쪽 내보내기의 메모리 개선이 목표면 `src/tui/app.rs`의 저장 부분을 통합 담당에게 배정한다. 물리 장면 확장, 레이어 버킷과 마스크 때문에 출력 버퍼를 없앤 후에도 개수에 비례한 메모리가 든다. 해칭은 선 하나의 교차 구간만 상수 시간에 구할 수 있다. 기존 0.5px 격자를 보존해야 같은 끝점이 나온다. (`src/tui/app.rs:1149-1167`, `src/phys/hier.rs:79-81`, `src/export/svg.rs:585-617`, `src/export/svg.rs:625-652`)

## 가드·상태·과설계 감사 (anti-defensive-build §7)

표에서 `P1`은 `docs/PHASE_P1_PLAN.md`를 가리킨다. 새 플래그나 사용자의 추가 조작은 필요 없다.

| 항목과 위치 | 일반 사용에서 발동하는 때 | 판정과 사용자가 보는 결과 |
|---|---|---|
| `Port.net_id`, 밀집 단자 표, 이름 폴백, 자식 포트 맵, `ends` 재사용 (P1:57,165) | 같은 셀을 반복 인스턴스화하거나 비ANSI·위치 연결을 연다 | **유지** · 원래 넷 순번과 포트 순서를 보존한다. 미연결 리프에서 가짜 0번 넷이 생기지 않는다. |
| `Arc<Path>`, `SmolStr`, 파일별 경로 캐시 (P1:58-62,260) | 한 파일의 수천 인스턴스를 탐색한다 | **유지** · 경로를 공유해도 Inspector의 파일·줄·버스 폭 표기가 같다. |
| 빈 넷·빈 셀·빈 행, 등간격 행 산술 선택, FD 정규화 (P1:168-169) | 연결 없는 블랙박스나 I/O만 있는 모듈을 연다 | **수정** · 빈 넷이면 합법 Floorplan 한 장 뒤 상위 실행기가 완료한다. 셀이 없어도 I/O 간 배선은 진행한다. P0의 빈 행 처리, 등거리일 때 앞 행 선택과 유효 이웃 0개일 때의 위치를 지킨다. (`tests/pnr_place.rs:151-168`, `src/pnr/place.rs:202-209`) |
| CSR, stamp, 행 부하·겹침, 온도별 이동 범위, 에폭 합법화 (P1:170) | 재생 중 프레임을 멈춰 셀과 HPWL을 읽는다 | **수정** · 6번의 확정 시점을 지킨다. 자유 이동 중의 겹침과 벌점은 화면에 나오지 않는다. 폭이 다른 셀의 교환도 오른쪽 끝을 넘기지 않는다. |
| `UNOWNED`, 0층 핀, 이웃 6개, BFS, 4,096 pop 취소 (P1:172-174) | 다층 배선 중 막힌 핀을 만나거나 탐색을 취소한다 | **유지** · 7번의 범위와 취소 전파를 포함한다. 사용자가 나간 모듈의 새 프레임을 보내지 않는다. |
| 전 3핀 이상 Prim, `>= best_failed`, `ripped == 0` (P1:174-175) | 클록을 배선하거나 혼잡한 설계에서 같은 성공 수가 반복된다 | **축소** · 고팬아웃에만 후보를 평가한다. 동률 중단은 제거하고 바뀐 경로가 전혀 없을 때만 재시도를 생략한다. 4번의 40번째 넷을 살린다. |
| `NetRoute` 캐시, 누적 혼잡·길이, 장면 사전 할당·flyline (P1:176-177) | 배선 애니메이션을 보거나 되감는다 | **수정** · 고유 노드와 병합 결과만 보관하고 중복 단위 간선은 해제한다. 이전 프레임에 철거된 선이 남거나 혼잡이 이중 집계되지 않는다. |
| 레이어별 `ShapeIndex`·`FlatBvh`, `LEAF_MAX=16`, `refs > 64` (P1:102-106,194-201) | 전체 칩을 축소하거나 밀집 영역을 확대한다 | **축소** · 레이어 루트와 보수적 상한을 먼저 비교한다. 작은 셀은 선형 순회하고 큰 참조 집합의 인덱스 비용을 따로 잰다. 16·64는 내부 실험값이다. 어떤 개수에서도 보이는 도형은 같다. |
| `bbox()`, Polygon·Label 박싱, `ArrayGrid`, `inst_name` 제거 (P1:195-197) | 직사각형 위주 GDS, 텍스트 위주 GDS, 1행 배열을 각각 연다 | **수정** · 도형 크기와 별도 할당을 함께 센다. SREF 이름은 `PhysComponentMeta`에 남긴다. 3×1 AREF도 행 벡터를 유지해 배치 정보가 사라지지 않는다. (`tests/phys_gds.rs:485-493`) |
| DEF 매크로 공유와 LEF 미등록 시 원점 표시 (P1:198) | 동일 셀을 수천 번 사용하거나 LEF 없이 DEF를 연다 | **유지** · 이름·선택과 핀 좌표를 배치별로 복원한다. 크기를 모르는 셀은 기존 원점과 이름으로 찾는다. |
| `IDENTITY`·단일 참조 분기, `summary_box` 추가 컷 (P1:200-201) | 계층 깊이를 낮추거나 AREF를 전체 보기로 연다 | **수정** · 변환·배열 계산만 생략한다. 단일 참조도 화면 교차·깊이·상속 ID 판정을 거친다. 작은 개별 셀의 크기로 합친 배열 상자까지 지우지 않는다. (`tests/phys_hier_perf.rs:361-382`, `tests/phys_hier_perf.rs:444-478`) |
| 컴포넌트 라벨 LOD·프레임 512개 상한 (P1:137,202) | 칩 전체에서 특정 인스턴스를 확대하거나 이동한다 | **축소** · 크기가 알려진 컴포넌트의 투영 크기만 사용한다. 전역 상한은 **제거**한다. 방문 순서 뒤쪽 이름, 크기 없는 DEF 이름, GDS TEXT·넷 라벨이 임의로 사라지지 않는다. export에는 화면 LOD를 적용하지 않는다. |
| 공선·1D `array_range`, 상대 epsilon (P1:136,203) | 한 줄 또는 같은 방향으로 반복되는 배열을 확대한다 | **수정** · 두 축이 모두 유효한 공선 배열은 독립 투영으로 풀 수 없다. 두 step이 (1,0), 3×3이면 이동량 3에 (1,2)와 (2,1)이 있다. 한 축을 고정하고 잔여 범위를 구하거나 후보 범위를 넓힌 뒤 교차 판정한다. (`src/phys/hier.rs:353-399`) |
| `overview_scene` 0분모, `invert`의 새 `1e-12` (P1:135-136,203) | 빈 셀·점·작은 배율의 GDS를 연다 | **제거** · P0가 이미 넣는 0분모·비유한 검사와 `1e-18` 기준은 유지한다. 배율 `1e-7`의 정상 역변환을 포기해 셀 전체가 조회되는 추가 비용을 피한다. (`docs/PHASE_P0_PLAN.md:71`, `src/phys/hier.rs:172-175`) |
| `OnceLock`, 직전 GDS/DEF 레이어 캐시 (P1:204) | 여러 Flow 단계에서 같은 프리셋으로 파일을 연다 | **축소** · 내장 프리셋 원본만 공유하고 미등록 레이어는 파일별로 분리한다. DEF는 이미 `def_exact`가 있다. 직전 항목 캐시는 반복 조회 이득이 있을 때만 둔다. (`src/phys/pdk.rs:44-58`, `src/phys/pdk.rs:79-106`) |
| `(DesignRef, Option<PortId>)`, 양방향 표 용량 예약 (P1:205) | 포트와 동명인 넷 또는 띄엄띄엄 배정된 물리 ID를 선택한다 | **유지** · Net 우선과 Port 역방향을 함께 저장한다. 물리 ID를 위치로 가정해 누락시키지 않는다. (`src/phys/cross_probe.rs:60-94`, `tests/phys_def_xprobe.rs:463-497`) |
| `set_items`·길이 폴백·수동 비교, `visible_items_into` (P1:221-222) | 물리 화면을 이동하거나 같은 장면을 다시 그린다 | **축소** · 가시 목록 재사용과 z·원순번 정렬은 유지한다. 무조건 붙이는 파생 캐시와 길이 폴백은 제거한다. 잘못된 위치의 도형이 숨지 않고 export 장면에도 항목당 32B가 추가되지 않는다. |
| 사각형·심벌 클릭 허용 범위, 빈 경로 예외 (P1:223-224) | 상자 옆 배선을 클릭하거나 빈 경로를 포함한 장면을 맞춘다 | **제거** · 클릭 확대는 별도 UX 변경이다. 현재 마우스 반경 `0.75/zoom`이 넓어지는 축소 화면에서 인접 상자가 선택을 가로채지 않게 한다. **축소** · 빈 경로는 실제 생성처에서 제외한다. (`src/tui/app.rs:725`, `src/scene.rs:393-411`) |
| 픽셀 클립·불투명 분기·텍스트 블릿, 동일색 배칭 (P1:227-229) | 투명 레이어 위에 금속선과 글자가 겹친다 | **수정** · 13번처럼 경계와 합성 순서를 지킨다. 배칭을 보류해 투명 교차부와 Polygon 채움이 그대로 보인다. |
| Surface·Pen 버퍼, `fill_span`, `wires_dirty`, 닫기·`box_` 생성 (P1:231-235) | 크기를 바꾸거나 와이어가 있는 화면에서 빈 화면으로 이동한다 | **유지** · 재사용한 영역의 픽셀·dots·선 상태는 프레임 시작 때 초기화한다. `wires_dirty`는 실제로 그린 후의 초기화만 제어한다. 닫는 변은 한 번만 그린다. (`src/render/box_tui.rs:140-148`, `src/render/pixel.rs:415`) |
| HalfBlock 단색 공백, Minimap 2슬롯·Dots 사본 (P1:234-236) | 단색 배경을 그리거나 Split의 활성 패인을 교대한다 | **수정** · 단색은 배경색, 경계는 두 색을 표시한다. **축소** · 미니맵은 프레임당 활성 패인 한 개다. scratch 재사용부터 하고 전환 비용이 클 때만 2슬롯을 둔다. 세대 0은 미스, 키는 세대와 영역으로 유지한다. (`src/tui/view.rs:153-176`, `src/render/minimap.rs:26-55`) |
| SVG writer·버킷·포매터, 마스크 사전 필터, 해칭 (P1:252-255) | 큰 물리 SVG를 저장하거나 Plotter를 출력한다 | **유지** · 최종 파일 쓰기 오류가 표시되고 잘린 핀과 텍스트가 읽힌다. 내보내기 순서는 기존과 같다. |
| XML ID 치환, `hh <= 0`·내곽선 폭 (P1:138,256) | 미등록 레이어를 내보내거나 작은 도형을 그린다 | **제거** · 일괄 치환을 빼고 원래 그룹 이름을 유지한다. **축소** · 실제로 0 높이 또는 역전되는 입력에서만 해당 계산을 건너뛴다. 정상 도형은 그대로 출력한다. |
| 유향 인접 표, 핀 정렬 생략, 직접 접점·병합 (P1:258-259) | 피드백이나 다수 부하를 가진 회로도를 연다 | **수정** · 14번의 순서와 좌표를 지킨다. 기존 선형 스캔 대조 테스트를 유지하고 합칠 수 없는 스텁은 그대로 둔다. |
| AST 수집·블랙박스 집합, 조밀/희소 표·상수 역순 (P1:260-261) | 계층 RTL, 부분 별칭 또는 큰 ID의 JSON을 연다 | **수정** · P0 입력 경계·이름 순서와 15번의 희소 처리를 유지한다. 정상 파일에서 과도한 할당 없이 같은 비트와 연결을 표시한다. |

## 병렬 소유권·규모·Brief 점검

파일 목록의 교집합은 비어 있다. 다만 A·B·C가 성능을 판정하는 벤치와 D가 수정하는 벤치가 같다. 신규 측정 세 개는 기존 공개 API로 만들 수 있으므로 **D의 벤치 준비분만 P1.0으로 앞당겨** P0 기준을 기록한다. 이후 D가 벤치 파일을 단독 소유한다. `P1.2`에서 전체를 합쳐 같은 조건으로 다시 잰다. (`docs/PHASE_P1_PLAN.md:54`, `docs/PHASE_P1_PLAN.md:75-90`, `docs/PHASE_P1_PLAN.md:262`)

| 담당 | 코어 추정 / 3배 중단선 | Brief에서 명시할 완료 조건과 생략 범위 |
|---|---:|---|
| P1.0 통합 | 35 / 105줄 | 현재 여섯 `Port` 생성처와 P0 추가분, `route.rs`의 타입 변환, Surface 정의·호출을 한 커밋으로 맞춘다. `set_items`를 도입한다면 `hier.rs:154`도 이때 전환한다. 공통본만으로 fmt·Clippy·test·bench --no-run을 통과시킨다. |
| A `feat/p1-pnr` | 380 / 1,140줄 | “모든 fixture 100%”는 혼잡 테스트와 충돌한다. ALU 두 설계와 완전 배선 4건은 전부 연결하고 혼잡 6건은 각 기준 이상, 같은 시드의 프레임과 HPWL은 일치해야 한다. 130줄로 잡은 배선부는 그리드·취소, 경로 품질, 결과 캐시 순으로 나눠 비교한다. (`docs/PHASE_P1_PLAN.md:158-161`, `tests/pnr_integration.rs:60-119`) |
| B `feat/p1-phys-scale` | 460 / 1,380줄 | “100k–1M 규모에 원활히 대응”을 104k 쿼리·overview의 시간, 기존 확대 장면·참조·내보내기 동치, 반복 DEF의 실제 메모리로 구체화한다. 1M은 측정한 경우에만 결과를 싣는다. 210줄 인덱스·형상 예산이 밀리면 직전 레이어 캐시와 박싱을 먼저 줄인다. (`docs/PHASE_P1_PLAN.md:35`, `docs/PHASE_P1_PLAN.md:185-188`) |
| C `feat/p1-render-scene` | 320 / 960줄 | “프레임당 할당 0”을 “동일 크기 재렌더에서 가시 목록·도트·교점 버퍼 재사용”으로 바꾼다. `LayerLookup`은 벡터를 만들고 반환 이미지가 pixmap을 소유한다. `Vec<Text<'s>>`는 장면에서 빌리므로 장기 보관하지 않는다. 두 raster 시간과 Goal에만 있는 HalfBlock 시간을 같은 완료 목록으로 맞춘다. (`docs/PHASE_P1_PLAN.md:212-215`, `src/scene.rs:513-530`, `src/render/raster.rs:153-158`, `src/render/pixel.rs:251-278`) |
| D `feat/p1-svg-frontend` | 410 / 1,230줄 | “아이템당 할당 0·제곱 비용 전부 제거”를 “CLI 출력 String과 포매팅 임시값 제거, 기존 스냅샷 및 실패 전파 확인”으로 좁힌다. writer 변환 170줄은 두 SVG 경로에 Plotter까지 포함하기에 빠듯하다. 해칭 변경·ID 변경·직접 접점 계산은 독립적으로 제외할 수 있다. `fanout_2k` 시간은 실행 성공과 따로 기록한다. (`docs/PHASE_P1_PLAN.md:37`, `docs/PHASE_P1_PLAN.md:243-246`) |
| P1.2 통합 | 5 / 15줄 | manifest 직접 의존성과 생성 lockfile을 한 번에 정리한다. P0의 `gds21` dev 이동을 유지한다. A·B·C·D 통합본의 핀과 신규 벤치를 다시 확인한다. (`Cargo.toml:20-40`, `docs/PHASE_P1_PLAN.md:86-90`) |

계획의 코어 합계는 **1,610줄**이다. P1.2의 15줄은 5줄 추정에 같은 3배 원칙을 적용한 값이다. 테스트·벤치·생성 lockfile을 제외한 실제 구현과 연결 변경량을 트랙별로 본다. 3배는 중단선이다. 넘으면 추가 최적화부터 덜어내고 근거를 한 곳에 남긴다. `anti-defensive-build` 3절에 따라 기존 검사와 사용자 지정 검증은 남긴다. `:46`의 “나머지 테스트 무변경”에는 P1.0 생성자·필드의 기계적 정합을 별도로 명시한다. (`docs/PHASE_P1_PLAN.md:32-46`, `docs/PHASE_P1_PLAN.md:60-67`)

### 후속 단계에 넘길 계약

| 단계 | 충돌과 인계 내용 |
|---|---|
| P0 → P1 | `gds.rs`의 스트림에서 형상을 만드는 시점과 `RawRef` 해소 후 참조를 만드는 시점을 구분한다. 빈 자식의 `has_bounds`, 도달 가능한 셀 선택, AREF step과 `LefMacro.pins/obs` 공개 타입을 보존한다. DEF의 공유 캐시는 P0 렉서가 첫 매크로를 만날 때 채운다. `Instance`는 P&R·회로도·물리 매핑 세 곳 모두 **부모 모듈 ID**를 포함한다. (`docs/PHASE_P0_PLAN.md:40-45`, `docs/PHASE_P0_PLAN.md:71`, `docs/PHASE_P0_PLAN.md:155`) |
| P1-B → P2-C | `PhysicalLayout`의 `divider_char`·`bus_bit_chars` 초기화는 P2-C가 최종 생성부와 테스트에서 맡는다. P1의 인덱스 유무 두 경로 모두 사용자 PDK를 받게 한다. `OnceLock`에 사용자 파일의 동적 레이어를 공유하지 않는다. P2 예시의 `Instance(u_alu)`를 실제 코드에서는 `Instance(module_id, id)`로 유지한다. `insert_phys`로 역방향 갱신을 옮기면 기존 `link`의 추가 push를 제거하고 포트 별칭도 함께 동기화한다. (`docs/PHASE_P2_PLAN.md:48`, `docs/PHASE_P2_PLAN.md:169-172`, `src/phys/cross_probe.rs:82-92`, `src/phys/cross_probe.rs:105-128`) |
| P1-B/C → P2-A/B | 25% 여유 범위의 쿼리에서 먼저 나온 라벨이 화면 안 이름을 밀어내지 않게 한다. 줌·깊이·레이어·레이아웃 교체에 따라 LOD 결과를 다시 구한다. DEF 매크로 도입으로 `ref_levels`가 0에서 1이 되므로 `<`로 깊이를 0으로 제한할 때도 배치별 상자와 선택을 유지한다. P2의 화면 캐시와 미니맵은 기존 패인별 세대, 0이면 재계산 규칙을 공유한다. (`docs/PHASE_P2_PLAN.md:139`, `docs/PHASE_P2_PLAN.md:154-157`, `src/tui/app.rs:684-692`, `src/tui/app.rs:1208-1223`) |
| P1-A/D → P2-D | `petgraph` 제거와 P2 반복 Tarjan은 양립한다. 유향 간선과 무향 이웃을 구별한다. 서브핀·tie-off·DFF 절단은 P2에서 회로도 핀을, `unrouted_nets` 필드 추가는 `RoutingResult` 전체 Debug 해시를 다시 바꾼다. P1과 같은 비교 절차를 P2 소유자에게 넘긴다. 미배선 ID·혼잡·step은 반환하는 최선 패스와 실제 emit 수에서 구한다. Yosys 리프는 `net_id: None`과 폭을 같이 갖고 `src`는 `Arc<Path>`를 쓴다. (`docs/PHASE_P2_PLAN.md:184-186`, `tests/pnr_route.rs:390`, `src/pnr/mod.rs:274-282`) |
| P1-C/D → P3.0/B | P1은 `render(&mut self, ...)`를 유지한다. P3.0에서 변경된 벤치·재사용 Surface·Spy·P2의 오버레이 검사까지 `FrameContext`로 옮긴다. 픽셀·SVG 기하 통합은 P3-B에 남기고 P1에서는 게이트 리드 비율과 곡선의 폐합을 유지한다. (`docs/PHASE_P3_PLAN.md:47-49`, `docs/PHASE_P3_PLAN.md:88-90`, `src/render/mod.rs:58-77`) |
| P1-B → P3-D | P3의 “R-tree 인덱스를 갖춘” 조건은 `rstar` 제거와 충돌한다. P3-D는 `src/phys/*` 수정 권한이 없다. `PhysCellDef::new`로 P1의 실제 인덱스를 만들고 `query_viewport`·`export_scene`·`bounds_of` 결과로 판정한다. 형상 생성과 박싱에 필요한 타입·생성자는 P1-B에서 같은 crate 안에 노출한다. P2 구분자 기본값, chip의 +Y와 world의 −Y, 실제 셀 크기와 `comp_id`를 보존한다. `pnr::export_def`는 SVG writer에 들어가기 전에 확장자로 분기한다. (`docs/PHASE_P3_PLAN.md:35`, `docs/PHASE_P3_PLAN.md:77`, `docs/PHASE_P3_PLAN.md:183-184`, `src/phys/mod.rs:117-125`, `src/phys/mod.rs:219-237`) |

## 이견과 누락 리스크

### 성능 목표를 판정할 방법

`target/criterion/*/*/new/estimates.json`의 기존 `slope.point_estimate`는 계획의 숫자와 반올림 범위에서 일치한다. P0 병합본에서도 같은 release 설정·기본 seed 42로 다시 잰다. `--quick`의 정상 종료만으로 시간 기준을 통과시킬 수는 없다. 완료 조건 2의 세 값을 먼저 판정하고, 트랙별 추가 목표는 동일한 표에 실측과 함께 둔다. (`docs/PHASE_P1_PLAN.md:14-28`, `docs/PHASE_P1_PLAN.md:42-45`, `src/pnr/mod.rs:25-31`, `Cargo.toml:42-47`)

| 측정 | 관찰과 판단 |
|---|---|
| `synth_200_cells` 1,011.96 → 30ms 미만 | 약 33.7배가 필요하다. 60×20×200 = 24만 번의 복제·정렬·전체 HPWL을 줄이는 것이 가장 큰 후보이고, 이동당 예산은 다른 작업이 0이어도 125ns다. 벤치는 `prepare + run_steps`를 재며 `frame_to_scene`은 호출하지 않는다. `prepare`는 분리 벤치 밖에서, route용 placement도 미리 한 번 만든다. P0의 고정 배치에서 배선 비용을 비교하고 새 배치의 전체 실행에서 배선 수·길이·비아·HPWL을 함께 본다. (`src/pnr/place.rs:12-15`, `src/pnr/place.rs:85-105`, `src/pnr/mod.rs:285-294`, `benches/sililand_bench.rs:243-254`) |
| HD 48.29 → 16ms, 소형 26.57 → 8ms 미만 | 각각 3.02배와 3.32배가 필요하다. 두 장면은 시간 측정 전에 만들어진다. 16k Rect에서 반복되는 경로 생성·stroke 제거부터 비교하고 같은 카메라에서 출력이 빈 화면으로 빨라지지 않았는지 확인한다. HD 16ms는 이미지 생성 시간이다. 장면 쿼리·터미널 인코딩과 전송은 별도다. (`benches/sililand_bench.rs:283-305`, `benches/sililand_bench.rs:320-327`) |
| HalfBlock 1.392 → 0.8ms 미만 | `b.iter` 안에서 `HalfBlockSurface::default()`를 만들면 매번 버퍼가 사라진다. `Buffer`와 Surface를 모두 바깥에 둔다. release 탐색도 `browse`에서 만든 Surface를 `frame`에 전달해야 연속 렌더 비용이 드러난다. (`benches/sililand_bench.rs:316-319`, `tests/phys_hier_perf.rs:745-751`, `tests/phys_hier_perf.rs:781-795`) |
| flat query 2.644 → 0.7ms, overview 2.257 → 0.6ms 미만 | 전체 보기·overview는 16k를 방출한다. 80k via는 이 fixture에서 `BOUNDARY → Rect`이고 GDS TEXT는 0개다. 레이어 최대 크기만으로 88k를 생략할 수 있어 이 입력만으로 내부 노드 상한의 추가 이득을 분리하기 어렵다. 확대 쿼리·가려진 층·동일 층의 크기 혼합도 비교한다. `load_flat_gds` 67.25ms는 파일 읽기부터 포함한다. 인덱스 2배 개선은 `load_gds_unindexed`로 준비한 셀의 `build_index`만 별도 측정한다. (`tests/common/gds_gen.rs:26-65`, `src/phys/gds.rs:327-341`, `benches/sililand_bench.rs:307-315`) |
| `fanout_2k` 5.765 → 3ms 미만, `flat_2k_netlist` 276.49ms | 전자는 전 셀이 클록을 공유하는 합성 회로도, 후자는 파일 읽기와 `sv-parser`를 포함한 전체 시간이다. 후자의 총시간으로 AST·링크만의 개선폭을 쓰지 않는다. 신규 `svg_export_100k`는 `export_scene(None)`의 104k 출력과 바이트 수를 확인하고 `write_svg`를 측정한다. `def_lef_load`는 같은 매크로를 반복 배치해 셀 정의 수와 참조 수를 함께 센다. (`benches/sililand_bench.rs:200-219`, `benches/sililand_bench.rs:224-239`, `docs/PHASE_P1_PLAN.md:25-28`) |

### 메모리와 의존성 수치 정정

- **그리드 6배는 두 배열에 한정된다.** 이 타깃에서 `Option<usize>`는 16B다. 평면 한 칸당 3층 owner와 pin은 96 → 16B지만 `history/dist/prev/stamp/seen` 60B를 더하면 고정 배열은 **156 → 76B, 약 2.05배**다. 힙·큐·경로 캐시는 별도다. (`src/pnr/route.rs:40-59`, `src/pnr/route.rs:87-102`, `docs/PHASE_P1_PLAN.md:18`)
- **`PhysShape` 56B는 가능하고 `CellRef` 88B는 수정한다.** `rustc 1.99.1`의 `x86_64-pc-windows-msvc`에서 기존 rlib와 제안 필드로 구성한 동형 타입의 `size_of`를 컴파일 시 대조했다. `PhysShape` 96 → 56B, `CellRef` 152 → **96B**, `IndexedShape` 40B, 기재된 네 필드의 `BvhNode` **48B**다. 중앙값 이분·리프 최대 16개로 80,000개 한 층과 8,000개 세 층을 나누면 노드 19,452개다. 노드와 인덱스 원소만 `19,452×48 + 104,000×4 = 1,349,696 B`다. 원소 용량 여유, 루트, Polygon의 별도 bbox·점 배열, 라벨과 AREF 박스를 더해 비교한다. “2회 할당·1.14MB·2.5배”는 실측 항목으로 돌린다. (`docs/PHASE_P1_PLAN.md:78`, `docs/PHASE_P1_PLAN.md:104`, `docs/PHASE_P1_PLAN.md:194-196`, `src/phys/mod.rs:33-75`, `src/phys/mod.rs:89-115`)
- **현재 release 테스트의 최악 프레임은 array 3.24ms, flat 10.73ms, 피크는 `n/a`였다.** 이 테스트는 `GdsLibrary::load → layout_from_gds`를 사용한다. `/proc/self/status`의 `VmHWM`은 Linux 프로세스 누적 최고치다. 기존 33ms·250MB 검사를 유지하고, P0 대비 로더 메모리는 동일 OS에서 제품 `load_gds`로 입력별 새 프로세스의 피크를 비교한다. Windows에서는 `PeakWorkingSet64`로 따로 표기한다. (`tests/phys_hier_perf.rs:660-686`, `tests/phys_hier_perf.rs:736-743`, `tests/phys_hier_perf.rs:755-765`, `tests/phys_hier_perf.rs:811-830`)
- **직접 의존성 두 개 제거는 확인 가능하다.** `rstar`는 `src/phys/mod.rs:11`과 `src/phys/hier.rs:11`, `petgraph`는 `src/schematic/mod.rs:14`에 있다. `image`가 `num-traits`를, `ratatui-core`가 `hashbrown`을, 현재 lock의 `termwiz`가 별도 버전의 `fixedbitset`을 참조한다. P1.2의 판정은 직접 의존성과 실제 빌드 그래프로 한다. README의 기존 공간 인덱스 설명은 P3 문서 갱신에 함께 넘긴다. (`Cargo.toml:21-26`, `Cargo.lock:1041-1049`, `Cargo.lock:1746-1752`, `Cargo.lock:2018-2026`, `Cargo.lock:2681-2692`, `README.md:12`, `docs/PHASE_P3_PLAN.md:191`)

**생략과 결과.** 기존 `rstar`도 레이어별로 묶으면 숨긴 층과 루트 단위 최대 크기를 건너뛸 수 있다. 이 비교는 P1의 직접 의존성 제거 조건을 유지하면서 자체 BVH의 효과를 분리한다. Rayon·GPU·동적 삽입·구현 전환 플래그·새 파서는 생략해도 된다. 사용자는 기존 단일 CPU 경로로 보고 내보내며, 프레임과 로드 시간은 위 측정으로 판정한다. 검수에서 병합을 막는 기준은 기존 동작의 회귀와 명시된 완료 조건의 실패다. 추가 비교 실험과 예산 조언은 선택 사항이다. (`docs/PHASE_P1_PLAN.md:102-106`, `docs/PHASE_P1_PLAN.md:145-149`)
