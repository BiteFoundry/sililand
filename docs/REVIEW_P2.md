# Phase P2 계획 독립 검수

## 핵심 판정

**v1.0은 수정 후 착수한다.** 네 트랙은 유지할 수 있다. 최우선은 추가 인자로 기존 run을 삭제할 수 있는 경로를 막는 일이다. 분기 전에 **LibreLane의 실행 경로와 인자 소유권**, **Flow의 마지막 단계 전달·취소·재로드 규약**, **물리 검색 결과와 그래픽 이미지의 수명**을 확정한다. PDK 표의 잘못된 페어는 테스트에 고정하기 전에 바로잡는다. (`docs/PHASE_P2_PLAN.md:26-29`, `docs/PHASE_P2_PLAN.md:50-61`, `docs/PHASE_P2_PLAN.md:69-72`)

검수 기준은 `main`의 `99cd741`과 작업 트리의 P0~P3 v1.0이다. 현재 소스에 P0·P1은 아직 반영되지 않았다. 아래 **P2:행**은 `docs/PHASE_P2_PLAN.md`이며 P0·P1·P3도 같은 표기다. 착수 전 수정은 그대로 구현하면 요청한 동작이 빠지거나 기존 기능이 깨지는 항목으로 한정했다.

- Windows에서 `cargo fmt --check`, `cargo clippy --locked --offline --all-targets -- -D warnings`, `cargo test --locked --offline --no-fail-fast --quiet` 통과. **174개 성공, 기존 ignore 2개**. Unix 전용 `flow_runner`는 WSL Ubuntu에서 `cargo test --locked --test flow_runner --quiet`로 별도 실행해 **4개 성공, 기존 ignore 1개**. (`tests/phys_gds.rs:214`, `tests/yosys_netlist.rs:554`, `tests/flow_runner.rs:4`, `tests/flow_runner.rs:719`)
- 현재 빌드의 라이브러리로 Ratatui 버퍼 차이, 독립 Layout의 경로 조회, Cross-Probe 역참조와 프리셋 별칭을 재현했다. 외부 도구는 LibreLane 3.0.17 소스·OpenROAD 기술 LEF·공식 레이어 표로 대조했다. 실제 컨테이너와 그래픽 터미널의 화면 검증은 P2 구현 후 남는다.

## 착수 전에 고칠 항목

### 실행 인자와 Flow

1. **도구의 출력 경로를 바꾸는 인자는 그대로 전달하면 안 된다.** 현재 config는 고유 태그 또는 사용자가 지정한 빈 디렉터리에 쓰고, RTL은 새 config 옆 `runs/<tag>`를 본다. 기본 config 실행에 `-- --force-run-dir <기존 경로> --overwrite`가 들어가면 LibreLane은 생성된 태그보다 강제 경로를 우선해 그 안의 기존 파일을 재귀 삭제할 수 있다. `--run-tag`, `--last-run`, `--force-run-dir`, `--overwrite` 등 run 선택·삭제 옵션과 `--옵션=값` 형태를 전달 경계에서 한 번 걸러낸다. 추가 인자는 LibreLane에만 적용하고 Tcl에 주면 스폰 전에 알린다. 가짜 도구에서 호출 인자와 기존 파일 보존을 확인한다. (P2:54-60, 156, `src/phys/flow.rs:195-245`, `src/phys/flow.rs:645-656`, `tests/flow_runner.rs:52-65`) [LibreLane의 경로 선택·삭제](https://github.com/librelane/librelane/blob/3.0.17/librelane/flows/flow.py#L521-L555) · [run 옵션](https://github.com/librelane/librelane/blob/3.0.17/librelane/flows/cli.py#L301-L339)

2. **계획의 Docker 예시는 기본 TTY와 임시 경로에서 막힌다.** 자식 stdin은 `Stdio::null()`이다. LibreLane은 기본 `-it`로 Docker를 실행하며 `--dockerized` 뒤만 컨테이너에 전달한다. `--docker-no-tty`와 필요한 `--docker-mount`가 경계 앞에 오고 PDK·태그·config가 뒤에 와야 한다. 특히 RTL 기본 출력은 시스템 임시 디렉터리라 홈·cwd 자동 마운트 밖에 생긴다. 생성 config·입력·결과가 같은 절대경로로 보이도록 이번 실행에 필요한 디렉터리만 연결한다. `--containerized`도 같은 실행 경로다. 기존 mock은 첫 인자와 위치를 고정해 내부/외부 인자 순서나 파일 접근을 검사하지 못한다. (P2:60, 70, 156, `src/phys/flow.rs:200-201`, `src/phys/flow.rs:232-249`, `tests/flow_runner.rs:59-64`, `tests/flow_runner.rs:462`) [컨테이너 인자 경계](https://github.com/librelane/librelane/blob/3.0.17/librelane/__main__.py#L300-L324) · [TTY 옵션](https://github.com/librelane/librelane/blob/3.0.17/librelane/__main__.py#L360-L385) · [마운트와 실행](https://github.com/librelane/librelane/blob/3.0.17/librelane/container.py#L201-L268) · [Docker의 stdin 검사](https://github.com/docker/cli/blob/master/cli/streams/in.go#L40-L60)

3. **표시용 PDK와 실제 합성 PDK의 우선순위를 고정한다.** 기존 README 예제의 `flow … --pdk sky130`은 표시 팔레트만 선택한다. P2에선 이 명령이 도구의 `PDK`까지 덮으므로 도움말과 README를 같은 변경에 포함한다. 제안 순서는 전달 인자의 명시적 `--pdk`·`-p` → 명시한 프리셋의 `sky130A`·`ihp-sg13g2` → 생략이다. 중복 전달은 없애고 `generic`과 OpenROAD에는 변환값을 넣지 않는다. 표시에는 `--layer-map` → 명시 프리셋 → 기존 Sky130 순서를 쓴다. 생략 시 도구가 정한 PDK를 화면이 자동 감지한다고 쓰지 않는다. 최소 clap 재현에서 가변 입력과 `last = true`는 P2:60의 예제와 다중 RTL에서 정상 분리됐다. (P2:58-60, `README.md:101-111`, `src/main.rs:127-166`, `src/main.rs:323-365`) [LibreLane PDK 인자](https://github.com/librelane/librelane/blob/3.0.17/librelane/flows/cli.py#L430-L438) · [지원 PDK](https://librelane.readthedocs.io/en/stable/getting_started/index.html)

4. **최종 이벤트는 로더가 마지막 스캔 뒤 한 번 보낸다.** 현재는 같은 스레드에서 최종 스캔→결과 판정→종료를 수행한다. 분리 후 감독자가 먼저 Done을 보내면 `needs_tick`이 꺼져 뒤에 온 GDS가 사라진다. 감독자는 파이프 배출을 유지하고 자식 종료 결과로 로더를 깨운다. 로더 하나가 Scanner를 소유해 초기·변경·최종 스캔, 마지막 Stage, Done/Failed 순서를 지킨다. 정상 종료 직후 채널도 닫히므로 **종료 이벤트 없이 running인 경우에만** Disconnected를 오류로 바꾼다. 상태 변경 자체도 redraw 대상이다. (P2:70, 156-157, `src/phys/flow.rs:311-355`, `src/phys/flow.rs:449-497`, `src/tui/live.rs:157-164`, `src/tui/live.rs:354-375`, `tests/flow_runner.rs:581-607`, `tests/flow_runner.rs:647-715`)

5. **파싱 중 종료와 자식 회수를 독립시킨다.** `FlowHandle::drop`은 cancel을 세우고 감독자만 기다린다. 감독자가 로더 join·가득 찬 전송 큐·2초 감시 타임아웃을 기다리면 같은 정지가 재발한다. 로더를 깨우는 종료 통지는 막히지 않게 하고 로드 전·게시 전 취소를 본다. 로그 잠금을 잡고 wait하지 않는다. Unix에서는 이번에 만든 그룹의 살아 있는 리더에만 신호를 보내고 회수한다. Windows는 P0의 트리 종료를 유지한다. Docker 유예는 **첫 신호를 즉시 보내는 시간**과 **반환까지 걸리는 시간**을 구분하고 INT 직후 TERM을 겹쳐 보내지 않는다. 그룹 리더 회수 뒤 재사용될 수 있는 PID에 신호를 보내지 않는다. (P2:27, 70, 116, 122, P0:160, `src/phys/flow.rs:135-147`, `src/phys/flow.rs:253-286`, `src/phys/flow.rs:357-399`, `tests/flow_runner.rs:311-334`, `tests/flow_runner.rs:432-446`)

6. **감시 대상의 부모도 아직 없을 수 있다.** config의 첫 실행과 생성 RTL에는 `runs/`가 없을 수 있다. 존재하는 가까운 상위 폴더에서 시작해 대상 생성 후 그 run으로 좁히고, 등록 직후 이미 게시된 파일을 읽는다. 알림은 스캔 계기로만 쓴다. 자체 읽기·임시 파일·로그마다 전체 스캔을 반복하지 않는다. LibreLane은 완성된 `state_out.json`, Tcl은 최종 이름으로 바뀐 파일을 읽으며 P0의 경로 정규화·길이·상속 단계 처리를 보존한다. 알림이 누락되거나 등록에 실패해도 같은 스캐너의 2초 폴백과 종료 스캔이 동작해야 한다. (P2:70, P0:159-160, `src/phys/flow.rs:215-244`, `src/phys/flow.rs:501-563`, `src/phys/flow.rs:578-600`, `tests/flow_runner.rs:326-333`)

7. **LRU-2가 세는 대상을 정하고 UI 스레드에서 재파싱하지 않는다.** 현재 무제한 채널은 레이아웃 전체를 보내며 수신부는 한꺼번에 Vec으로 모은다. 5단계가 첫 tick보다 먼저 오면 이력 슬롯만 비워도 이미 5벌이다. 상주 예산은 활성 1벌 + 직전 사용 1벌로 정의한다. 대기열은 단계·경로 위주로 두고, 완성본을 넘길 땐 기존 오프스크린 슬롯을 비우고 인계해 대기 중인 레이아웃이 쌓이지 않게 한다. 파서 작업 메모리·Scene·LEF를 포함한 RSS와 구분한다. 로더가 소비되지 않은 결과 전송에 묶인 채 감독자도 기다리는 구조를 피한다. (P2:27, 70, 125, `src/phys/flow.rs:98-111`, `src/phys/flow.rs:283-296`, `src/tui/live.rs:275-298`, `src/tui/live.rs:360-415`)

8. **퇴거된 단계 이동은 로드 성공 때만 확정한다.** 현재 `show_stage`는 오프스크린 레이아웃이 항상 있다고 가정하고 `step_stage`가 먼저 follow를 바꾼다. 캐시 적중은 즉시 처리하고 미스는 별도 로드 작업으로 보낸다. Done 뒤에도 결과가 올 때까지 tick을 깨운다. 같은 Place 재게시·앞 단계 삽입·연속 `]`이 있으면 인덱스 대신 요청한 단계와 당시 출력 경로·변경 정보로 현재 대상인지 비교한다. 최근 요청만 `put_layout`으로 교체하고 실패 시 기존 화면·커서·follow를 유지하며 경로와 원인을 표시한다. `flow_runner`가 검사하는 직전 Place, 과거 단계 고정, VDD 해제, 레이어·카메라·RTL 선택을 유지한다. 비동기 미스 검사만 기존 `tick_until`로 완료를 기다린다. (P2:157, `src/tui/live.rs:387-449`, `src/tui/live.rs:455-520`, `tests/flow_runner.rs:139-147`, `tests/flow_runner.rs:395-432`, `tests/flow_runner.rs:556-643`)

### 레이어 맵과 Cross-Probe

9. **초기 로드·재로드·export에 같은 맵을 전달해야 한다.** P2.0은 `FlowConfig`에 인자 두 개만 추가하고 B는 `FlowRun`에 프리셋만 남긴다. 이대로면 Wave 2의 커스텀 색상이 과거 단계에서 사라진다. P2.0에서 `FlowConfig.pdk` 옆에 표시용 `Option<PdkStack>`을 두고 시작 시 원본 스택 하나를 정한다. B는 원본과 `Option<Arc<LefLibrary>>`를 초기·재로드 양쪽에 공유한다. B 브랜치는 기존 프리셋 호출로 컴파일하고 통합자가 Wave 2에서 두 호출을 C API로 함께 바꾼다. C의 로더가 원본을 파일별로 복제한 뒤 미등록 층만 추가한다. P1의 전역 프리셋 캐시를 사용자 파일로 바꾸지 않는다. `from_toml_file`의 preset 의미를 정하고, `load_{def,gds}[_unindexed]_with_stack` 네 경로에서 각각 기존 LEF·top 인자와 인덱싱 여부를 보존한다. Wave 2가 `Scanner` 테스트 리터럴과 Flow 설정 두 곳까지 맡는다. 한 TOML로 첫 DEF → GDS → 퇴거된 DEF와 SVG의 레이어명·색을 대조한다. (P2:54-61, 156-157, 169, P1:204, `src/main.rs:237-241`, `src/main.rs:285-295`, `src/main.rs:386-408`, `src/phys/flow.rs:81-95`, `src/phys/flow.rs:285-293`, `src/phys/flow.rs:724-732`, `src/phys/pdk.rs:44-54`, `tests/flow_runner.rs:80`, `tests/flow_runner.rs:721`)

10. **고칠 페어를 용도별로 분리한다.** 현재 Sky130 16층 + 4층, SG13G2 14층 + 6층의 산술은 맞다. 같은 표시층의 추가 페어는 같은 ID에 매핑하고 신규 ID를 늘리지 않는다. 기존 `prBoundary` 첫 ID와 사용층 정렬, 고유 z·색 검사를 살린다. (P2:28, 71, 170, `src/phys/presets/sky130.toml:4-110`, `src/phys/presets/sg13g2.toml:4-99`, `src/phys/pdk.rs:68-75`, `tests/phys_hier_perf.rs:25-112`, `tests/phys_hier_perf.rs:155-167`)

| 대상 | 대조 결과와 수정 |
|---|---|
| Sky130 | `poly`, `li1`, `met1…5`의 66…72번에 drawing 20·pin 16·label 5는 맞다. **65/16은 diff 핀**이다. diff에 65/20·65/16·65/6, tap에 65/44·65/5를 둔다. nsdm 93/44, psdm 94/20, npc 95/20, 경계 235/4는 맞다. TEXT는 TEXTTYPE으로 검증한다. (`src/phys/gds.rs:76-93`, `src/phys/gds.rs:126`) [SkyWater 레이어 표](https://skywater-pdk.readthedocs.io/en/main/rules/layers.html) |
| SG13G2 | NWell 31/0·31/2, nSD 7/0, pSD 14/0, Via4 66/0, TopVia1 125/0, TopVia2 133/0을 쓴다. **7/21은 주입을 막는 nSD.block**이라 7/0과 합치지 않는다. 14/2·66/2·125/2·133/2는 공개 표에서 해당 pin 용도가 없어 강제 매핑을 뺀다. 미등록 페어는 기존 별도 표시를 쓴다. prBoundary는 규칙표의 189/0과 KLayout의 189/4(boundary)를 함께 인식한다. [IHP 레이어 표](https://ihp-open-pdk-docs.readthedocs.io/en/latest/layout_rules/02_layer_table.html) · [IHP KLayout 경계](https://github.com/IHP-GmbH/IHP-Open-PDK/blob/main/ihp-sg13g2/libs.tech/klayout/tech/sg13g2.lyp#L5693-L5726) |
| OpenROAD 비아 | Sky130 HD의 `L1M1_PR`, `M1M2_PR`, `M2M3_PR`, `M3M4_PR`, `M4M5_PR`은 순서대로 `mcon`, `via`, `via2`, `via3`, `via4`다. 각 기본형과 `_R`·`_M`·`_MR`에 **`_C`**도 있다. SG13G2에서는 `Via1_XX`, `Via4_XX`, `TopVia1EWNS`, `TopVia2EWNS`처럼 이름이 달라 Sky130 규칙을 복제하지 않는다. DEF 라우트의 via 이름이 실제로 `resolve_def`에 들어간다. (`src/phys/def_lef.rs:283-290`, `src/phys/def_lef.rs:482-484`) [Sky130 HD TLEF](https://github.com/The-OpenROAD-Project/OpenROAD-flow-scripts/blob/master/flow/platforms/sky130hd/lef/sky130_fd_sc_hd.tlef#L270-L733) · [SG13G2 LEF](https://github.com/The-OpenROAD-Project/OpenROAD-flow-scripts/blob/master/flow/platforms/ihp-sg13g2/lef/sg13g2_tech.lef#L321-L1053) |

11. **레이어 이름 충돌을 TOML 입구에서 한 번 처리한다.** 현행 `insert`는 같은 페어나 대소문자만 다른 별칭을 다른 레이어가 재사용하면 마지막 값으로 덮는다. 그러면 사용자가 꺼도 다른 층이 사라진다. 한 페어나 정규화한 이름에 서로 다른 목적지가 있을 때만 두 층과 파일을 알려준다. 동일 층의 동의어는 허용한다. `layers=[]`와 `gds=[]`의 의미도 구별한다. 현재 스키마를 유지하면 각 층에 최소 한 페어가 필요하다. CLI `--layers`는 현재 표시 이름만 받는다. (P2:71, 117, `src/phys/pdk.rs:29-42`, `src/phys/pdk.rs:68-75`, `src/phys/pdk.rs:122-126`, `src/phys/hier.rs:60-77`)

12. **계층 구분자를 지우기 전에 정확 이름과 경계를 판정한다.** 현재 `plain`은 역슬래시를 전부 지우고 `/`를 찾는다. ALU 픽스처의 셀 이름을 `u_dec/u_alu`로 바꾸자 현재 코드는 실제로 `u_alu`(ID 2)를 반환했다. 합격값은 첫 세그먼트 소유자인 **`Instance(top, u_dec)`**다. 테스트에 “u_alu가 아님”만 적으면 미매핑도 합격한다. 전체 이름 일치 → 이스케이프되지 않은 구분자의 첫 인스턴스 → 아무도 소유하지 않은 유일 suffix 순으로 처리하고, 정확·prefix 수집 뒤 suffix를 판정한다. `core/u_dec`, `\u_rf`, 복수 `blk_*/u_alu`, exact와 suffix 동시 등장 검사를 유지한다. P0 Lexer가 따옴표와 escape를 어떻게 넘기는지 C가 먼저 확인한다. (P2:71, 171-172, P0:31, 159, `src/phys/cross_probe.rs:32-58`, `src/phys/cross_probe.rs:131-138`, `tests/phys_def_xprobe.rs:497-538`, `fixtures/layout/alu_sky130.def:2-3`) [LEF/DEF 이름 이스케이프 규칙](https://coriolis.lip6.fr/doc/lefdef/lefdefref/lefdefref.pdf#page=13)

13. **버스는 마지막 이름에서 정확 일치를 먼저 보고, 계층 넷은 부모 경로를 따라간다.** `mem[3][0]` → `mem[3]` → `mem` 순으로 가장 구체적인 기존 이름을 찾는다. 숫자가 아닌 `[i]`, 빈 괄호, 경로 중간의 `gen[3]`을 자르지 않는다. `alu_result\[1\]`의 기존 버스 대응과 `DIVIDERCHAR "."`·`BUSBITCHARS "<>"`를 함께 검증한다. ALU의 `alu_core`에는 **carry가 없다**. 실물 양성은 `u_alu/y[0]`, `u_core/u_ex/alu_y[3]`로, carry는 해당 넷을 선언한 소형 RTL로 검사한다. 없는 경로를 최상위 동명 넷에 연결하지 않는다. 같은 모듈을 두 번 인스턴스화하면 `Net(ModuleId, NetId)`만으로 경로가 구분되지 않는다. 두 경로의 넷을 하나로 강조하지 않도록 경로가 모호하면 물리 선택을 유지한다. 현재 경로별 구분을 지원하려면 A·C의 추가 연결이 필요하다. (P2:71, P1:205, `src/ir.rs:249-258`, `src/phys/cross_probe.rs:60-93`, `src/phys/hier.rs:86-104`, `tests/phys_def_xprobe.rs:539-552`, `fixtures/verilog/02_alu_hier.v:36-45`, `fixtures/verilog/02_alu_hier.v:84-90`, `fixtures/verilog/04_rv32i_mini/rv32i_top.v:59-65`, `fixtures/verilog/04_rv32i_mini/rv32i_top.v:95`, `fixtures/verilog/04_rv32i_mini/ex_stage.v:30`)

14. **역참조는 Net과 Port를 한 번에 고친다.** `zero_flag`를 `alu_result`로 재지정하자 기존 Net과 Port 양쪽에 `Net(3)`이 남았다. `link`와 `insert_phys`에서 중복 push하지 말고, 교체 때 이전 주 대상·포트 별칭에서 모두 제거하고 빈 키도 지운다. 같은 쌍 재삽입은 그대로, 신규 슬롯만 `phys_len`을 증가시킨다. 공개 `insert_phys(phys, rtl)`에는 Design이 없으므로 별칭이 필요한 build에서 유래 정보를 보관하거나 내부 갱신 함수에 전달한다. prefix 아래 셀 수만큼 매번 전체 역맵을 훑지 않는다. (P2:71, 172, P1:205, `src/phys/cross_probe.rs:80-93`, `src/phys/cross_probe.rs:105-128`, `tests/phys_def_xprobe.rs:428-475`, `tests/phys_hier_perf.rs:607-611`)

### 그래픽과 TUI

15. **Kitty의 전송 생략과 Sixel의 닫기 복원을 따로 검사한다.** 잠금 버전에서 Kitty는 처음 버퍼를 채울 때 전송 비트를 바꾸고 그 뒤에는 placeholder만 쓴다. Sixel은 원점 한 셀에 인코딩 문자열을 쓰고 나머지 셀은 Skip이다. 동일 키의 캐시 경로로 30×10 화면을 세 번 그리고 중간에만 원점을 피한 14×4 영역을 Clear와 텍스트로 덮었다. 닫는 프레임의 `Buffer::diff`는 **Kitty 56셀, Sixel 0셀**이었다. Sixel은 닫을 때 같은 문자열을 버퍼에 넣어도 모달 자리가 복원되지 않는다. 인코딩 결과를 재사용하되 닫는 프레임에 원점 출력 한 번을 유도한다. Kitty는 캐시 적중 시 재전송 0회, 가린 상태의 미스는 SHM 없이 이전 캐시를 무효화하고 첫 노출에 다시 전송한다. 기존 테스트의 카메라·선택·세대 0·복원 검사를 적중/미스로 분리한다. (P2:70, 154, `Cargo.lock:2018-2019`, `Cargo.lock:2052-2053`, `src/render/gfx.rs:96-132`, `src/tui/view.rs:524-534`, `tests/render_surfaces.rs:660-690`. 로컬 `ratatui-image-12.0.0/src/protocol/kitty.rs:62-70,193-210`, `ratatui-image-12.0.0/src/protocol/sixel.rs:91-106`, `ratatui-core-0.1.2/src/buffer/diff.rs:126-141`)

16. **삭제 명령을 모달이 덮는 셀이나 터미널 복원 뒤에만 두지 않는다.** `ESC_Ga=d,d=i,i=<이전 ID>,q=2 ESC\`는 유효하다. 소문자 i는 가상 배치를 삭제하며 저장 데이터까지 해제하려면 대문자 I를 쓴다. 보이는 placeholder는 텍스트 갱신으로 지운다. tmux에서는 내부 ESC를 두 번 적고 DCS로 감싼다. 현 ID는 원점 좌표의 함수다. 접힌 사이드바·Split 해제 때 원점이 바뀌거나 한쪽 render 자체가 사라진다. `run_app`은 App이 drop되기 전에 화면을 복원한다. 따라서 **한 소유자**가 실제 출력한 ID를 관리하고 교체·팬 숨김·`g`·복원 전 종료에서 정리한다. Clone이 같은 ID의 삭제권을 복제하거나 Clear가 삭제를 덮어쓴 뒤 추적값을 버리지 않게 한다. P2.0에서 A의 화면 전환·종료 호출과 B의 정리 동작을 합의한다. 테스트는 `_G` 존재만 보지 말고 `a=T`와 `a=d`, 이전 ID와 순서를 판별한다. (P2:114, 154, P0:186, `src/render/gfx.rs:18-44`, `src/render/gfx.rs:118-132`, `src/tui/app.rs:943-958`, `src/tui/mod.rs:150-164`, `src/tui/view.rs:116-132`, `tests/render_surfaces.rs:660-665`. 로컬 `ratatui-image-12.0.0/src/picker/cap_parser.rs:166-171`) [Kitty 가상 배치](https://sw.kovidgoyal.net/kitty/graphics-protocol/#unicode-placeholders) · [삭제와 응답 제어](https://sw.kovidgoyal.net/kitty/graphics-protocol/#deleting-images)

17. **독립 Layout은 검색 목록 생성·렌더·Enter 세 군데 모두 RTL 경로를 건너뛰어야 한다.** `search_entries` 첫 줄은 RTL을 요구하고 `render_search`는 빈 path에도 `path_label`을 붙인다. 현행 DEF 단독 App에서 같은 빈 경로의 `breadcrumb()` 패닉을 재현했다. 물리 행은 셀·넷 이름을 표시하고 Enter 시 Hierarchy 이동 없이 해당 Layout 팬을 `bounds_of`로 센터링한다. bbox 없는 미배선 넷은 선택·Inspector만 바꾼다. Split은 RTL 우선, 미매핑 물리 항목은 오른쪽이다. Flow에서 검색 중 단계가 바뀌면 물리 행을 다시 만들거나 해당 검색을 닫아 이전 ID가 새 레이아웃의 `expect`로 들어가지 않게 한다. (P2:69, 140, `src/tui/app.rs:339-340`, `src/tui/app.rs:409-415`, `src/tui/app.rs:787-796`, `src/tui/app.rs:1078-1085`, `src/tui/app.rs:1125-1131`, `src/tui/view.rs:548`, `src/tui/view.rs:735-763`, `src/tui/live.rs:477-490`)

18. **fit 시점과 이력은 화면의 내용에 맞춘다.** `blank`의 두 캔버스는 0×0이고 `set_view`는 새 분할 폭을 알기 전에 fit·선택 센터링을 호출한다. 첫 유효 draw, `v`로 바뀐 뷰, 모듈 변경, 첫 Flow 도착, 경로가 사라진 reload를 구분한다. 같은 화면의 크기 변경은 기존 중앙 월드 좌표와 줌을 새 크기로 복원한다. 이력도 중앙·줌 기준으로 저장하거나 resize 때 보정한다. 숨겨져 0폭이 된 동안 마지막 유효 기준을 잃지 않는다. 이후 Flow 단계·동일 경로 reload는 기존 카메라를 유지한다. (P2:138, `src/tui/app.rs:255-260`, `src/tui/app.rs:284-299`, `src/tui/app.rs:758-783`, `src/tui/app.rs:866-889`, `src/tui/view.rs:94-99`, `src/tui/live.rs:486-490`, `tests/phase2_integration.rs:343-367`, `tests/flow_runner.rs:380-399`)

19. **오버스캔과 실제 화면을 구분한다.** 같은 팬·줌·깊이·개요 세대이고 새 viewport 전체가 저장 영역에 들어올 때만 재사용한다. 매번 새 25% 여백으로 판정을 옮기면 작은 이동을 누적할 때 빈 띠가 생긴다. `n/N`은 실제 화면과 교차하는 활성 팬의 보이는 항목을 순회한다. 레이어 숨김·단계·xprobe 교체·다른 Scene 덮어쓰기에서 무효화하고 불투명도만 바꾸면 Scene 세대만 갱신한다. P1 라벨 상한을 확장 영역부터 소진하면 화면 안의 라벨이 빠진다. 가시 영역을 우선 처리하거나 라벨이 잘린 캐시는 재사용하지 않는다. `hier.rs`에서 처리할 경우 현재 소유자가 없으므로 C에 명시한다. (P2:69, 135-140, P1:199-203, `src/tui/app.rs:330-335`, `src/tui/app.rs:628-643`, `src/tui/app.rs:671-692`, `src/tui/app.rs:1047-1075`, `src/phys/hier.rs:35-47`, `src/tui/app.rs:1271-1324`)

20. **키 버스트와 클릭 이연은 입력 순서를 보존한다.** 공개 `handle_key` 한 번은 지금처럼 결과까지 반영하고 이벤트 루프에서만 연속 카메라 이동을 묶는다. 선택·hit-test·탐색 전에 확정한다. `Repeat`는 이동·줌·목록·문자 입력에 적용하고 길게 누른 `v`·Space·`e`가 반복 전환·중복 쓰기를 일으키지 않게 한다. Ctrl+C를 모달보다 먼저 처리하고 Ctrl/Alt 필터가 Shift 대문자를 막지 않게 한다. Down에 시작 팬·좌표와 포커스, 같은 팬의 왼쪽 Up에 선택·룰러와 redraw를 둔다. 드래그를 압축해도 출발점으로 되돌아온 이동 사실은 남긴다. 모달 뒤 캔버스와 다른 팬의 release에는 클릭을 보내지 않는다. (P2:139-141, `src/tui/mod.rs:218-248`, `src/tui/mod.rs:331-357`, `src/tui/app.rs:459-494`, `src/tui/app.rs:704-754`, `tests/tui_integration.rs:125-136`, `tests/tui_integration.rs:365-389`, `tests/phase4_integration.rs:119-131`)

21. **비동기 watch는 저장 순서와 실제 입력을 지킨다.** 현재 디렉터리 탐색은 v/sv만 고르지만 개별 경로는 그대로 읽고 `-I` 헤더에도 고정 확장자 규칙이 없다. 허용 목록만 쓰면 명시한 파일이나 `.inc`를 바꿔도 이전 설계가 남는다. 명시 입력·인클루드 변경 및 rename 양쪽 경로를 고려하고 Access·SVG·편집기 임시 파일은 제외한다. 로더 하나가 연속 저장을 합치고 로드 도중 새 저장이 있으면 낡은 결과를 적용하지 않고 최신본을 다시 읽는다. UI의 `App::reload`가 기존 오류/경로 복구 처리를 맡는다. 200ms 폴링으로 알림 수집과 결과 수신을 모두 하면 두 차례 대기와 파싱 시간이 생기므로 P2:123의 최대 300ms 문구를 뺀다. `--yosys` 실행 중 종료도 자식 프로세스 소유자가 회수하도록 A·D 경계를 정한다. (P2:69, 123, 142, `src/verilog.rs:81-112`, `src/tui/mod.rs:60-79`, `src/tui/mod.rs:189-195`, `src/tui/mod.rs:253-283`, `src/tui/app.rs:812-873`, `src/yosys.rs:500-507`, `src/yosys.rs:543-546`)

22. **P&R 재시작을 처리한 루프에서는 0프레임을 먼저 그린다.** 지금은 입력 다음에 tick부터 검사한다. playing 변경만 보면 재생 중 `r`을 놓치고, cursor=0마다 시간을 리셋하면 스트리밍 중 다음 프레임을 못 받는다. 실제로 처리한 재생 시작·되감기를 기준으로 그 회차의 커서 전진을 미루고 첫 draw 뒤 시계를 맞춘다. 중간 Space는 현재 위치에서 재개한다. `last == 0 && streaming()`의 `r` 수정은 P2.0에 둔다. 직접 `tick()`을 한 번 부르면 한 프레임 전진하는 계약은 그대로다. (P2:53, 142, `src/tui/mod.rs:173-203`, `src/tui/live.rs:178-205`, `src/tui/live.rs:221-251`, `tests/pnr_integration.rs:296-351`, `tests/phase4_integration.rs:529-538`)

### 회로도·Yosys·미니 P&R

23. **P0의 Verilog 내장 게이트와 P2-D가 추가하는 종류 사이에 연결이 없다.** P0-A는 nand/nor/xnor까지 PrimitiveGate로 만들지만 P0에서는 `ir.rs` 수정이 금지되고 현재 열거형에 세 종류가 없다. D는 `verilog.rs`를 소유하지 않는다. P0의 임시 분류를 P2-D에서 실제 세 종류로 바꾸도록 `src/verilog.rs`와 해당 `tests/verilog_fixtures.rs` 사례를 D에 배정한다. Yosys는 기존 `JsonModule.attributes`를 쓰고 `JsonCell`에만 속성을 추가한다. 셀 위치는 공유 리프 정의가 아닌 각 Instance에 둔다. 첫 유효 `src` 구간의 행·열은 오른쪽 위치 패턴으로 분리하고 P1의 `Arc<Path>`와 `Port.net_id` 초기화를 보존한다. 같은 타입·방향에 폭이 다른 리프 두 개로 재사용을 검사한다. (P0:70, 141-146, P1:57-62, P2:46, 181-185, `src/ir.rs:155-166`, `src/yosys.rs:34-59`, `src/yosys.rs:221-241`, `src/yosys.rs:394-445`, `tests/yosys_netlist.rs:271-291`, `tests/yosys_netlist.rs:375-381`)

24. **서브핀 수와 기존 고정값을 함께 검증한다.** 474행은 주석이다. 실제 입력은 외부 셀 I의 두 넷과 상수가 섞인 연결이다. 기존 심볼·박스 개수를 보존하고 `assert_clean`을 추가한다. 연결된 핀은 고유 넷 수만큼 행을, 상수 전용 핀은 배선 없는 한 행을 갖는다. `assert_gate_pins`의 현재 기대치는 연결당 한 행이므로 다중 넷 게이트도 구분해 검사한다. 좌우 별도 행·포트 마커·채널 폭을 함께 계산한다. **폭 합산식은 비대칭 핀에서 겹친다.** 왼쪽 12자·오른쪽 1자·기호 4자면 제안 폭은 23이다. 제목이 짧고 같은 행일 때 왼쪽 문자는 x=2…13, 가운데 기호는 x=10…13을 쓴다. 가운데 정렬을 유지하려면 긴 쪽 기준으로 양쪽 여백을 확보한다. 상수는 혼합 연결·빈 연결과 구분하고 긴 제목의 `…`는 래스터에서 `?`가 되므로 32자 안에 ASCII `...`를 포함한다. P1이 재고정한 장면 중 폭·상수·배치가 실제로 달라진 항목만 구조 확인 후 갱신한다. (P2:72, 184, P1:119, 258-259, `src/schematic/mod.rs:62-72`, `src/schematic/mod.rs:456-490`, `src/schematic/mod.rs:523-530`, `src/render/box_tui.rs:220-233`, `src/render/raster.rs:147-148`, `src/schematic/route.rs:59-67`, `src/schematic/route.rs:148-171`, `src/render/raster.rs:272-278`, `tests/yosys_netlist.rs:185-228`, `tests/yosys_netlist.rs:442-478`, `tests/schematic_layout.rs:590-632`)

25. **DFF 피드백을 잘라도 전방 경로와 실제 배선은 남긴다.** 순환 내부의 DFF 출력만 배치 순서에서 제외하고 남은 순환은 P1의 반복 DFS로 처리한다. 제외 후의 위상 순서로 열을 배정하며 물리적 연결은 그린다. InOut은 알려진 구동원에서 전파하되 진행이 없으면 끝내고 포트의 열과 마커도 같은 방향을 쓴다. P&R은 BlackBox의 같은 넷을 중복 핀으로 만들지 않게 중복 제거 후 상하로 분배한다. (P2:72, 184-186, P1:111, `src/schematic/mod.rs:115-179`, `src/schematic/mod.rs:245-303`, `src/pnr/netlist.rs:36-49`, `src/pnr/netlist.rs:108-135`, `tests/schematic_layout.rs:634-683`)

26. **Routing과 Done은 같은 스냅샷에서 수치와 선을 가져온다.** 중간에는 미시도 넷도 있고 최종에는 이전 best pass가 선택될 수 있다. 각 결과의 `routes[n].is_none()`에서 미배선 인덱스를 얻고 `routed_nets + unrouted_nets.len() == total_nets`를 확인한다. 타일 용량은 양 끝 노드를 포함하는 `die_w + 1`, `die_h + 1`에 잘라 계산한다. `run_routing_cancelable`은 **`Option<(RoutingResult, u32)>`**로 유지해 취소 시 None을 전달한다. 다음 번호는 `start_step + 실제 emit 수`이며 Routing이 0개여도 Done이 이어진다. 공개 `run_routing`은 결과만 반환한다. (P2:72, 182, 186, P1:173-178, `src/pnr/route.rs:64-88`, `src/pnr/route.rs:133-195`, `src/pnr/route.rs:369-383`, `src/pnr/mod.rs:259-280`, `src/pnr/scene.rs:95-146`, `tests/pnr_route.rs:411-468`, `tests/pnr_route.rs:584-626`, `tests/pnr_integration.rs:121-143`)

### 기존 테스트와 충돌하는 지점

| 기준 | 유지할 결과와 변경할 입력 |
|---|---|
| `tests/tui_integration.rs:294-338`, `tests/tui_integration.rs:388-447`, `tests/tui_integration.rs:502-525` | 명시적 fit과 상위 복귀, Hierarchy의 j/Enter, Search 안의 Ctrl+C, 120×14의 선택 행을 유지한다. 24행 Help에 스크롤을 넣어도 첫 페이지의 기존 설명과 검색 리스트 좌표를 바꿀 이유가 없다. |
| `tests/phase2_integration.rs:98-135`, `tests/phase2_integration.rs:319-382`, `tests/phase2_integration.rs:403-438` | 텍스트 순환·미니맵, 실패 시 카메라와 선택 보존, 성공 시 검색 닫기·이름 재탐색, 임시 파일 rename을 유지한다. 기존 테스트는 직접 동기 reload를 호출하므로 두 번 저장 중 느린 첫 로드가 끝나는 경우는 실제 워커 경로로 검사한다. |
| `tests/phase4_integration.rs:193-226`, `tests/phase4_integration.rs:228-296`, `tests/phase4_integration.rs:330-360` | `['v','/','u']`는 이제 u가 검색어다. v·u 단독 무효와 c 중심 이동은 따로 남기고, / 뒤 셀·넷 선택과 Esc를 분리한다. 기존 클릭 헬퍼는 Down/Up을 모두 보낸다. Up에서 redraw만 빠뜨리지 않는다. |
| `tests/phase4_integration.rs:405-425`, `tests/phase4_integration.rs:459-479`, `tests/phase4_integration.rs:540-564` | 25회 빠른 팬 뒤 대상이 Scene에서 사라지는 단언을 유지한다. 작은 이동의 여백 캐시와 별개다. 룰러의 두 점·선택 유지, 양쪽 c 이동, 오른쪽 P&R을 검증한다. Split에서 Canvas→Tab→RightCanvas→Tab→Hierarchy이므로 왼쪽 이력을 확인하려면 왼쪽에서 역방향으로 패널에 진입한다. |
| `tests/pnr_integration.rs:322-350`, `tests/pnr_integration.rs:441-464`, `tests/flow_runner.rs:526-548` | 33ms는 정지 P&R의 수신 간격이다. watch 단독 유휴 200ms와 섞지 않는다. 기존 Help의 열지도·뷰 변경 문구, RTL 검색 뒤 Tab으로 오른쪽에 진입하는 순서를 보존한다. |

## 가드·상태·플래그 감사 (anti-defensive-build §3·§4·§7)

기존 테스트, 실행 소유권, 파일 보존, 관측된 실패의 방지는 유지한다. 숫자는 계획에서 제시한 동작과 조정 가능한 구현값을 구별한다. 판정은 일반 사용에서 그 동작이 필요한지와 실제 화면·파일에 생기는 변화로 정했다.

### P2.0과 A (P2:42-44, 51-53, 69, 93-100, 110-111, 123, 125, 138-142)

| 추가 항목 | 일반 사용에서 발동할 때 | 판정과 사용자 결과 |
|---|---|---|
| `for_surface`의 명시적 텍스트 분기 | SSH에서 Box·Braille·HalfBlock 지정 | **수정** · 초기 질의는 생략한다. `from_env`는 picker가 없어 이후 g도 텍스트만 순환한다. 기존 그래픽 순환을 유지하려면 첫 그래픽 진입 요청 때만 입력과 질의를 분리한다. 자동·명시적 그래픽은 시작할 때 질의한다. (`src/render/mod.rs:111-154`, `README.md:158`) |
| 팬별 최초 fit 상태·0폭 처리·리사이즈 | 첫 화면, Split 전환, 사이드바 접기, 첫 DEF | **수정** · 유효 화면에서 한 번 맞춘 뒤 크기만 변하면 사용자가 보던 지점이 중앙에 남는다. 빈 대기 화면에 fit 완료를 기록하지 않는다. |
| z/Z·팬별 Undo/Redo·64개 | 확대 지점에서 돌아가거나 다른 방향으로 다시 이동 | **축소** · 팬별 중앙·줌과 현재 위치만 둔다. 새 조작은 redo 가지를 비우고 연속 팬은 한 건이다. 64는 계획의 내부 이력값으로만 둔다. 오래된 항목부터 빠지고 이동 자체는 계속된다. |
| 25% 여백·query key·가시 필터 | 같은 배율에서 작은 팬을 반복 | **수정** · 각 변에 폭·높이의 25%면 면적은 2.25배다. 범위 안은 BVH 조회를 건너뛰고 넘어가면 갱신한다. 화면 밖 셀이 n/N에 끼지 않는다. |
| Press/Repeat·Ctrl/Alt·Shift·Ctrl+C | 키를 누르고 이동, 터미널 단축키, 모달 종료 | **수정** · 연속 이동은 되고 Ctrl+Q·Alt+E로 종료·저장이 일어나지 않는다. 대문자 Z·N·O와 검색 중 Ctrl+C는 유지한다. |
| `apply_key`·드래그 압축·지연 requery | 이동 직후 n·c·클릭 | **유지** · 연속 이동은 마지막 위치만 조회하고 다음 조작이 최신 장면을 본다. 프레임 밖에 별도 이벤트 큐를 두지 않는다. |
| `last_canvas_right`·`right_active`·n/N·`>` | Split에서 패널 이동, 숨겨진 Layout이 있을 때 깊이 키 | **유지** · Hierarchy·Inspector는 직전 팬, Layers는 물리 팬을 쓴다. 활성 팬에서 순회하고 Layout이 없으면 깊이가 변하지 않는다. |
| drag 시작 팬·moved·Up | 선택이나 룰러를 켜고 드래그 | **수정** · 왼쪽 클릭 한 번에만 선택·측정된다. Up이 다른 팬에 오거나 이동이 있었으면 기존 선택을 보존한다. |
| 물리 SearchHit·RTL 우선·미매핑 필터 | 단독 DEF에서 이름 검색, Split에서 VDD 검색 | **수정** · 같은 RTL 항목이 두 번 나오지 않고 실제 물리 팬을 이동한다. 첫 산출물 전에는 기존 RTL 검색만 가능하다. |
| Inspector·Help의 위치와 스크롤 키 | 24행 화면에서 긴 연결 목록·도움말 열기 | **유지** · 모달이 우선이고 포커스된 패널만 움직인다. 줄바꿈 뒤 실제 높이 기준으로 끝에서 멈추며 다른 선택과 재개방은 처음부터 보인다. |
| Inspector 캐시·선택/모듈 변경 리셋 | 넷 선택 후 연속 팬, 단계 교체, RTL 저장 | **축소** · 비용이 큰 정적 항목만 캐시한다. 같은 ID를 재사용하는 새 설계·단계에서는 비우고 Flow 로그와 오류는 매번 최신 내용을 붙인다. (`src/tui/view.rs:394-398`, `src/tui/view.rs:441-461`) |
| Layers 높이 1/2·110/80열·포커스 예외 | 많은 층과 계층을 동시에 보거나 폭을 좁힘 | **수정** · 110 미만 축소, 80 미만 접기는 내부 배치 기준이다. Tab으로 숨은 패널에 진입할 수 있게 한다. Inspector 포커스에서는 HUD 12행·미니맵 10행이 본문을 밀어내지 않게 줄인다. (`src/tui/view.rs:25-30`, `src/tui/view.rs:146-183`) |
| waiting 팬 render 생략 | Flow 첫 결과를 기다림 | **유지** · 단독은 대기·로그만, Split은 왼쪽 RTL과 오른쪽 대기를 그린다. 첫 단계에서 오른쪽만 맞춘다. |
| 감시 폴더 중복 제거·Recursive 승격 | 같은 폴더의 여러 소스와 -I를 함께 지정 | **유지** · 경로당 한 번 등록하고 재귀 감시가 필요한 하위 디렉터리의 저장도 반영한다. |
| 확장자만으로 결정하는 화이트리스트 | 명시한 비표준 파일 또는 include 변경 | **제거** · 확장자 단독 차단을 뺀다. 알려진 입력과 헤더를 읽고 무관한 md·SVG·임시 파일과 자체 읽기는 계속 무시한다. |
| 100ms 디바운스·백그라운드 load·200ms poll | 편집기 연속 저장, watch만 켜고 대기 | **수정** · 마지막 저장 기준으로 합치고 실행 중에는 최신 변경만 남긴다. 유휴 확인은 초당 약 5회, 입력이나 P&R 작동 시 해당 기한을 따른다. watch·tick이 없으면 블로킹 read를 유지한다. |
| `streaming()` 분기·재생 시계 | 초기 배치만 받은 상태의 r, 유휴 뒤 재생 | **유지** · 0번부터 보이고 뒤늦게 도착한 프레임도 이어 재생한다. 별도 재생 대기 상태는 두지 않는다. |

### B와 Wave 2 (P2:54-61, 70, 112-116, 122, 125, 154-157)

| 추가 항목 | 일반 사용에서 발동할 때 | 판정과 사용자 결과 |
|---|---|---|
| `scene_gen != 0`·키 일치·obscured·SHM 분기 | 검색어 입력 중 화면이 같거나 배경 단계가 바뀜 | **수정** · 적중은 인코딩 재사용, 가린 미스는 SHM 생략, 노출 때 복원한다. 세대 0은 매번 새 장면이다. |
| Kitty 활성 ID·tmux·TTY·Drop | 패널 이동, 그래픽 전환·종료, 파이프 출력 | **수정** · 기존 ID만 정리하고 다른 팬 이미지와 비TTY 출력은 건드리지 않는다. 16번의 수명 규약을 따른다. |
| `font_size` 0·8×16 대체 | 터미널이 폭 또는 높이 0을 응답 | **수정** · 한 축만 0이어도 대응한다. 기존 Picker 기본값 재사용도 가능하다. 한 축이 1픽셀로 눌리는 현상을 막는다. (`src/render/raster.rs:26-29`) |
| `caps.picker.is_some()` | 질의 실패 뒤 g 순환 | **축소** · 현재 probe 실패는 두 capability도 false라 제품 경로에선 중복이다. 공개 caps 조합에 대한 기존 생성 조건 하나만 공유한다. 명시적 미지원 그래픽은 기존 오류가 나온다. (`src/render/mod.rs:121-137`, `src/render/mod.rs:181-194`) |
| 감독·로더 분리, cancel 두 지점·종료 결과 | 큰 DEF를 여는 도중 q/Ctrl+C | **유지** · 파싱 종료를 기다리지 않고 소유한 도구만 중단한다. 취소 뒤 새 단계가 게시되지 않는다. |
| Recursive/NonRecursive·상위 감시·2초 폴백 | 첫 실행, rename 게시, 알림 없는 파일시스템 | **수정** · 변경 즉시 보이고 알림을 놓쳐도 다음 스캔에 나타난다. 별도 재처리 저널은 두지 않는다. |
| Disconnected·오류 상태 | 정상 종료 직후 채널 닫힘, 결과 없이 송신자 종료 | **수정** · Done과 실제 도구 오류가 보존된다. 종료 결과가 없는 단절만 한 번 실패로 표시한다. |
| 활성+오프스크린 1벌·퇴거·재로드 실패 | 다섯 단계 탐색, 과거 파일을 옮긴 뒤 재방문 | **수정** · 직전 단계는 즉시 보이고 이전 단계는 디스크에서 연다. 실패해도 보던 화면에서 다른 단계로 이동할 수 있다. |
| 공유 LEF·표시 스택·파일별 매핑 | 서로 다른 사용층을 가진 단계 왕복 | **유지** · 최초 입력과 같은 셀 크기·색상을 본다. 미등록 레이어 이름·ID가 다른 파일의 정규층을 오염시키지 않는다. |
| `--pdk` 명시 여부·`librelane_pdk`·`extra_args`·run 옵션 제한 | 실제 공정 선택, `--`로 인자 전달 | **수정** · 선택한 공정은 한 번 전달되고 기존 run과 생성 config는 보존된다. 인자별 허용 목록 전체를 복제하지 않는다. |
| Docker INT→TERM·3초·KILL | 컨테이너에서 실행하다 종료 | **수정** · 3초는 전체 유예 예산으로 쓰고 먼저 끝나면 즉시 반환한다. 일반 실행에 대기를 더하지 않는다. 남은 컨테이너를 이름만 보고 중지하지 않는다. |

### C·D (P2:71-72, 117, 124, 169-172, 184-186)

| 추가 항목 | 일반 사용에서 발동할 때 | 판정과 사용자 결과 |
|---|---|---|
| `--layer-map`·단일/다중 GDS·구문/빈 층 검사 | 기존 TOML 또는 편집한 맵을 열 때 | **유지** · 같은 이름의 drawing·pin·label이 함께 켜진다. 파일이 잘못되면 스폰·TUI 진입 전에 경로와 원인 한 번만 나온다. |
| 새 프리셋 행·별칭·고유 ID/z/RGB | 실제 칩과 라우트 표시 | **수정** · 10번 표를 쓴다. 고유 색 검사는 내장 프리셋에만 둔다. 사용자 색을 강제로 바꾸지 않는다. |
| DEF 구분자 두 필드·기본값 | 다른 EDA 명명법, 헤더 생략, GDS | **유지** · 기본 `/`·`[]`와 명시한 문자를 구별해 계층과 버스를 찾는다. |
| exact·prefix·유일 suffix·숫자 인덱스·계층 순회 | 합성 셀 다수·동명 자식·여러 비트 | **수정** · 소유자가 명확한 셀만 묶고 애매하면 물리 셀로 남긴다. 부분 문자열·임의 접미사 추측은 추가하지 않는다. |
| 양방향 맵·포트 별칭·중복 검사 | 같은 넷 재등록·매핑 교체 후 c | **수정** · 이전 포트로 이동하지 않고 새 대상의 경계를 한 번씩 합친다. |
| 서브핀 행·상수 라벨·채널 폭·게이트 폭 | 연결식에 여러 넷이 있거나 상수만 연결됨 | **유지** · 배선과 핀 문자를 구별할 수 있고 상수에 가짜 넷이 생기지 않는다. |
| 32자 제목 상한 | 긴 assign 식의 회로도·Inspector | **축소** · 표시 제목만 줄이고 연결 넷의 Inspector에서 전문을 본다. 원문과 검색 데이터는 보존한다. |
| InOut 고정점·반복 SCC·DFF 우선 | 직렬 BlackBox, 순환 경로 | **수정** · 방향을 알 수 있는 체인은 왼쪽에서 오른쪽으로 읽힌다. 근거가 없는 양방향 핀은 기존 결정적 배치에 둔다. 재귀·임의 반복 상한을 추가하지 않는다. |
| GateKind 4종·셀 분류·소스 위치·폭별 리프 | Yosys·Verilog 게이트 또는 서로 폭이 다른 셀 | **유지** · 지원한 종류와 폭·위치가 구분된다. 소스 속성이 없으면 기존 위치 미표시를 쓴다. |
| 미배선 인덱스·플라이라인·증분 혼잡·다음 step·핀 교대 | 라우팅 도중, 혼잡해 일부가 남은 Done | **수정** · 실제 미배선을 선으로 보고 낮은 점유율은 낮은 색으로 본다. 26번의 스냅샷을 사용한다. |
| fit 5%·0크기 대체·공통 줌 상한 | 0.5µm 셀과 한 축이 빈 선형 도형 | **수정** · 유효 축은 비례 패딩을 쓰고 빈 축만 대체한다. 100×40에서 정사각형의 예상 줌은 `40/0.55 ≈ 72.73`이다. `1e5`는 별도 내부값이다. 양쪽 상한은 한 곳에서 맞추고 현재 `1e-3` 폭 하한과의 상호작용을 확인한다. (`src/scene.rs:621-635`, `src/scene.rs:663-667`) |

## 병렬 소유권·규모·Brief 점검

**Brief 소유 파일 6 + 6 + 10 + 14 = 36개를 대조해 중복 0개를 확인했다.** 이 결과는 명시된 경로에 한정된다. `PhysicalLayout` 리터럴 네 곳과 현행 GateKind 완전 매치 세 곳은 각각 C와 D 안에 있다. A·B·C의 변경을 동시에 요구하는 호출부는 아래 순서로 정리한다. (P2:36-48, 135, 151, 166, 181, `src/phys/def_lef.rs:241`, `src/phys/gds.rs:167`, `tests/phys_hier_perf.rs:279`, `tests/phys_hier_perf.rs:715`, `src/ir.rs:172`, `src/render/geom.rs:30`, `src/pnr/cell_lib.rs:27`)

| 순서 | 소유와 인계 | 계획 Core / 3× 중단선 |
|---|---|---|
| P2.0 | 네 진입점에 `for_surface`, r 수정, FlowConfig 필드와 리터럴을 같이 반영한다. A·B가 공유할 종료 호출, 물리 검색 무효화, C 로더의 인자·반환 타입을 확정한다. C의 미구현 함수를 미리 호출하지 않는다. | 30 / 90. 원안은 가능하다. 원본 스택과 종료 호출이 들어가면 타입·호출부까지 30~50줄 예상. |
| A | app·view·mod 및 세 통합 테스트. 동기 공개 메서드와 내부 버스트 처리를 분리한다. B의 `put_layout`에서 쓸 물리 검색/캐시 무효화는 기존 세대 변경을 활용하거나 통합자가 연결한다. | 420 / 1,260. 카메라·입력 150~190, 검색·패널 160~210, watch·시계 90~130으로 약 400~530줄. |
| B | gfx·render/mod·live·flow 및 그래픽·Flow 테스트. 먼저 최종 Stage와 종료 순서, 다음에 퇴거·재로드를 완성한다. watch의 Yosys 자식 정리는 A·D에 남긴다. | 300 / 900. 그래픽 60~90, 감독·감시·인자 140~200, 재로드·수신 100~150으로 약 300~440줄. |
| C | 물리 로더·프리셋·Cross-Probe. `generic.toml`은 현행 별칭으로 충분하다. 화면 라벨 LOD 분리가 필요할 때만 `hier.rs`를 배정한다. | 340 / 1,020. Rust 230 + TOML 110의 계산은 맞다. 10층의 6~7행과 다중 페어·별칭 변경을 포함한다. |
| D | 기존 파일에 23번의 Verilog 매핑을 포함한다. 변경 전 P1 지문을 확인하고 변경 후 연결·배치 검증을 거친다. | 340 / 1,020. 배치·그래프 160~220, 프론트엔드 80~110, P&R·카메라 90~130으로 약 330~460줄. 반복 Tarjan 35줄을 완료 조건으로 삼지 않는다. |
| Wave 2 | `main.rs`, `flow.rs`, `live.rs` 외에 필요한 리터럴·도움말·`README.md`와 `tests/flow_runner.rs`, `tests/phase4_integration.rs`의 통합 사례를 맡는다. A·B·C를 합친 뒤 실제 CLI 경로에서 함께 검증한다. | 55 / 165. 설정 전달이 앞에서 끝났을 때의 하한이다. CLI·변환 40~55, 로더 연결 15~30으로 약 55~85줄. |

**산술은 맞다.** 계획 Core 합계 1,485줄, 통상 배선 포함 약 2,228줄, 개별 중단선 합계 4,455줄이다. 합계를 다른 트랙의 초과분에 쓰지 않는다. 테스트를 제외한 실제 구현·배선·검사·프리셋 변경량을 트랙별로 센다. P2:24의 “도달”과 Brief의 “passes”를 “3×에 닿으면 멈춰 중복을 줄이고 남는 필수 항목만 보고한다”로 통일한다. §3의 소유권·데이터 보호·기존 검증은 남긴다. 이번 산출물은 검수 문서 한 개이며 제품 코드·테스트 추가는 각각 0줄이다.

### 선후속 Phase 인계

- **P0 → P2** · `Instance(module_id, id)`로 예시를 바꾸고 P0의 모듈별 Inspector·drill 제한, Lexer·스트리밍 GDS, 그룹 종료·Windows 경로 처리, 룰러 원점 보호를 이어받는다. 현행 줄 번호로 이전 구현을 덮어쓰지 않는다. (P0:31, 157-161, 185-187)
- **P1 → P2** · 검색은 `PhysicalLayout.components/nets`에서 읽는다. `CellRef.inst_name`은 없어지고 LEF는 공유 참조다. `PhysShape::bbox()`, 박싱된 배열 접근자, `FlatBvh`, 실제 `top_cell`을 사용한다. Scene은 `push/set_items`로 bounds 캐시를 맞추고 텍스트 surface는 `Default`로 연다. D는 `Port.net_id`, `Arc<Path>`, P1의 밀집 인접 목록과 역순 DFS, 증분 라우팅 결과를 사용한다. `petgraph`·`rstar`를 다시 추가하지 않는다. (P1:57-69, 89, 111, 176, 194-205, 221, 258-260)
- **P2 → P3** · P2는 기존 setter로 세대·가림을 건네고 P3.0이 `FrameContext`로 한 번 옮긴다. P2가 늘린 호출·Spy·테스트를 다시 센다. P3-A는 fit·이력을 PaneState, 쿼리 범위·물리 세대를 LayoutState로 옮긴다. 기존 `view.rs`의 테두리 함수 `pane(focus, title)`과 P3의 `pane(right)`는 같은 `impl App` 이름이므로 테두리 쪽 이름을 분리한다. 42필드·117곳 수치는 P2 병합 뒤 갱신한다. (P3:49-57, 88-89, `src/tui/view.rs:192`, `src/tui/app.rs:365`)
- **CLI와 브리지** · P2가 맵 로드와 인자 우선순위를 완성하고 P3-C는 이를 `PdkArgs`로 묶는다. `RtlArgs`는 Layout·Flow에서 공유하고 Export의 기존 `LoadConfig`와 중복 flatten하지 않는다. P3-D가 만드는 PhysicalLayout에도 구분자 기본값과 P1 인덱스를 넣는다. 기존 세 프리셋에서 `metal1…3`, `via1…2`를 조회한 결과 층 수는 각각 16→16, 14→14, 14→14였다. P2-D의 미배선 플라이라인은 실제 DEF 라우트에 기록하지 않는다. (P3:57, 67, 91-93, `src/main.rs:58-79`, `src/phys/presets/generic.toml:37-75`)

### 워커 Brief 문구 교정

| 위치 | 바꿀 지시 |
|---|---|
| P2:36, 133-144 | “완전 서로소”, “without breaking off-screen tests” 대신 담당 경로와 확인할 결과를 적는다. “작은 팬은 재조회 0회, 경계를 넘으면 1회다. 25회 L 뒤 대상이 사라지고 c로 돌아온다. 공개 handle_key는 즉시 반영한다.” |
| P2:149-159 | “즉시 종료”, “RAM 상한”의 측정 지점을 적는다. “파서를 멈춰 둔 동안에도 자식에 종료 신호가 간다. 최종 Stage 후 Done이 한 번 오고 수신 대기열까지 레이아웃 보유 수를 센다. 종료 영수증과 Docker 목록 조회는 생략한다.” |
| P2:164-174 | “합성 DEF용 계층 매칭”의 끝을 정한다. “12~14번 예제의 정방향·역방향·중복을 확인한다. 소유자가 없는 모호한 이름은 물리 선택으로 둔다. 새 이름 추측 규칙은 추가하지 않는다.” |
| P2:179-188 | “겹침 완전 제거”, “Tarjan 약 35줄”을 관찰 가능한 결과로 바꾼다. “기존 개수 단언과 assert_clean, 50k 체인, DFF 순환과 비순환의 순서, 라우팅 없음·취소·best pass의 프레임을 통과한다. 새 도형 엔진은 생략한다.” |

## 이견과 남은 리스크

- **사용자 맵의 수치 경계** · `z_order + 10`은 i32 최댓값 근처에서 넘친다. 사용자 TOML을 열 때 다음 z 계산만 포화시키는 방안을 권한다. (`src/phys/pdk.rs:122-126`)
- **§3 우선** · 이전 run 보호, 정확한 프로세스 소유권, 기존 테스트는 그대로 둔다. `--watch --yosys`가 비동기가 되면 종료 중 임시 JSON 정리와 자식 회수 시점도 달라진다. 이 경로는 일반 파일 파싱과 따로 검증한다.
- **수치와 범위** · 64·25%·110/80·100ms·2초·3초는 P2의 초기 설정값이다. 조정 플래그, 재시작 저널, 새 런타임은 생략한다. 사용자는 설정 없이 탐색하고 오래된 단계 파일이 사라지면 그 단계만 다시 열 수 없다. `.lyp`는 TOML로 옮겨 사용한다. (P2:89, 119-125)
- **실기 확인** · 병합 뒤 실제 Kitty/tmux와 Sixel에서 모달 닫기·리사이즈·g·종료를 한 번씩 관찰하고, Docker RTL 기본 임시 경로에서 첫 DEF와 q 이후 자식 종료를 확인한다. 25% 여백은 P1의 대형 물리 입력에서 화면 안 라벨과 조회·렌더 시간을 함께 대조한다. 이 결과를 본 뒤에 비율과 유예 시간을 조정한다.
