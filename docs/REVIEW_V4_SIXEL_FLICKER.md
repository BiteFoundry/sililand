# V4 Windows Terminal · Sixel 깜빡임 계획 독립 리뷰

## 판정

**수정 후 착수 권고 — 필수 7건, 보완 3건.** 같은 영역에 불투명 이미지를 덮어쓰고 화면 소거와 갱신을 한 프레임에 묶는 방향은 타당하다. 현재 설계에는 컴파일 오류 두 곳이 있고, 빈 프레임과 모달 복구의 완료 조건도 충족되지 않는다.

`main@7f88661`과 `docs/PHASE_V4_SIXEL_FLICKER_PLAN.md:1-200`을 대조했다. 이하 ‘계획’은 이 문서의 행 번호다. 외부 소스는 `Cargo.lock:508-509,985-986,1063-1064,1950-2001,2049-2050`의 crate 버전, 로컬 Rust 1.99.1의 `library/`, Windows Terminal(WT) v1.25.3131.0 기준이다.

## 필수 수정 (Required)

### R1. 현재 Cargo 설정과 대여 규칙에서 컴파일되는 호출로 바꾼다

- 계획 7, 98, 106의 `writer_mut()`는 `unstable-backend-writer`가 꺼져 있어 비공개다. `Cargo.toml:29-30`, `ratatui-0.30.2/Cargo.toml:74-80,127-135`, `ratatui-crossterm-0.1.2/src/lib.rs:202-208`, `instability-0.3.14/src/unstable.rs:73-104,140-144`. 설정을 유지하려면 호출자가 소유한 `FrameWriter`의 참조에 `Write`를 구현하고, 내부 상태를 `RefCell`로 짧게 빌려 외부에서 배치를 시작·종료한다.
- 계획 130의 `self.pane_mut(right)`는 이후까지 살아 있는 `waiting`의 `self.flow` 대여와 충돌한다. 각 render 분기에서 `self.left.surface`와 `self.right.surface`를 직접 빌린다. `src/tui/view.rs:73-76,91-114`, `src/tui/app.rs:1145-1151`. 기존 rlib를 사용한 최소 예제로 각각 E0624, E0502를 재현했고 두 대안의 타입 검사를 통과했다.

### R2. 빈 프레임은 실제 백엔드 출력으로 판정한다

계획 62, 88, 177의 ‘시작부 8바이트만 남음’은 정상적인 빈 draw에서 성립하지 않는다. 빈 diff도 `backend.draw`를 호출한다. 기본 `underline-color`와 ANSI 색상 사용 시 SGR 39·49·59·0과 `Hide`까지 본문 25바이트, 양쪽 2026을 합쳐 **41바이트**다. `ratatui-core-0.1.2/src/terminal/buffers.rs:97-107`, `ratatui-core-0.1.2/src/terminal/render.rs:294-308`, `ratatui-crossterm-0.1.2/src/lib.rs:277-296`, `crossterm-0.29.0/src/style/types/colored.rs:96-125`, `crossterm-0.29.0/src/cursor.rs:299-302`, `crossterm-0.29.0/src/terminal.rs:435-449,488-502`.

동일 백엔드의 빈 draw와 Hide로 기준 바이트열을 한 번 만들고, 커서가 이미 숨겨진 뒤 본문 전체가 일치할 때만 생략한다. 첫 Hide, clear, 실제 셀 변경은 보낸다. `Viewport::Fixed`와 기록용 writer로 동일 화면을 두 번 그려 두 번째 외부 write·flush가 모두 0회인지 확인한다. `ratatui-core-0.1.2/src/terminal/init.rs:122-141`, `tests/render_surfaces.rs:176-192,1429-1442`.

### R3. 룰러가 모달 복구 신호를 덮지 않게 한다

120×40의 lab 5에서 `d → Enter → M → Esc`를 누르면 선택창이 캔버스 원점을 가리지 않는다. 룰러 때문에 이미 ECH가 포함된 상태에서 닫힘 시 `origin_mark`가 바뀌어도, 뒤에 실행되는 `draw_ruler`가 같은 RGB로 fg를 덮는다. 원점이 같으면 나머지 `Skip` 셀의 모달 글자가 남는다. 좌표 해시도 정확한 반정수 좌표끼리는 하위 24비트가 모두 0이라 이동을 놓칠 수 있다. 계획 143-152, `src/tui/view.rs:115-127,146-154`, `src/tui/modals.rs:155-163,199-204`, `src/render/gfx.rs:144-146,207-212`, `src/tui/ruler.rs:89-96,110-121`, `ratatui-core-0.1.2/src/buffer/diff.rs:129-141`.

수정 범위에 `src/tui/ruler.rs`를 포함한다. 원점의 `ForcedWidth(1)`을 보존하고, 룰러의 화면상 양 끝점이 바뀌거나 사라질 때와 모달이 닫힐 때 한 곳에서 표시를 한 번 토글한다. 룰러 고정 중 모달을 닫으면 DCS 1회, 다음 정지 프레임은 DCS 0회여야 한다. 표식의 `AlwaysUpdate`는 유지한다. `src/tui/input.rs:101-103,169,220-229,261`, `ratatui-image-12.0.0/src/protocol.rs:31`, `tests/phase4_integration.rs:992-1030`.

### R4. 모달이 열린 동안의 캐시 미스를 처리한다

계획 152, 159, 182의 열림 시 무전송은 같은 키가 적중할 때만 성립한다. 글라이드·VCD·P&R은 모달 중에도 진행한다. 원점이 밖에 있는 선택창 아래에서 키가 바뀌면 ECH와 새 DCS가 창을 덮고, Ratatui는 이전과 같은 창 글자를 다시 보내지 않는다. `Clear` 위젯은 메모리 셀만 초기화한다. `src/tui/mod.rs:339-369`, `src/tui/waveform.rs:453-469,480-487`, `src/render/gfx.rs:148-155,190-194`, `src/tui/modals.rs:156-163`, `ratatui-widgets-0.3.2/src/clear.rs:38-48`, `ratatui-core-0.1.2/src/buffer/diff.rs:142-154`.

모달 중 같은 영역의 Sixel 배경은 고정하고 닫힐 때 최신 키로 복구하거나, 배경을 보낼 때 겹친 모달 셀도 모두 재출력한다. 시작부터 선택창이 열린 경우와 리사이즈도 포함한다. 기존 검사는 고정 카메라·고정 세대다. `src/tui/mod.rs:255-261`, `tests/render_surfaces.rs:1409-1439`.

### R5. 이동 입력의 재조회와 화면 변경 판정을 분리한다

계획 115-116에서 호출자는 현재 `changed || moved`만 받는다. 이동 뒤 Release나 단순 마우스 이동이 오면 중간 `requery()`가 무조건 `changed = true`로 승격한다. 반대로 이동 키는 상태 메시지도 지우고 드래그는 즉시 `snap_display()`한다. `src/tui/mod.rs:452-490`, `src/tui/input.rs:44-57,73-74,124-134,428-447,465-489`, `src/tui/view.rs:609-618`.

재조회 시점과 드래그 병합은 유지한다. 입력 묶음 전체에서 실제 비이동 변경, 상태 삭제, 양쪽 표시 카메라 변경을 보존하고 목표만 바뀐 글라이드만 다음 스텝에 맡긴다. 이동 키의 상태 삭제는 `!status.is_empty()`로 충분하다. Repeat→Release, 상태가 있는 팬, 반대쪽이 움직이는 Split 드래그, Resize를 구분해 검증한다. `src/tui/mod.rs:590-677`, `tests/tui_smooth_camera.rs:211-236`.

### R6. 카메라 스텝을 보낸 프레임만 다음 기한을 정한다

계획 52, 114-117은 `last_frame_done`을 어느 draw에서 갱신할지 정하지 않았다. 모든 draw 완료 시각에서 33ms를 다시 세면 15·30ms P&R 재생 중 글라이드가 계속 밀릴 수 있다. 출력에 20ms가 걸린 뒤 33ms를 더 기다리면 실제 주기는 53ms다. `src/tui/pnr_session.rs:19,158-172,179-205`, `src/tui/mod.rs:305-325,339-348,354-386`.

첫 스텝은 즉시 진행한다. 이후 `anim_wait`와 입력 후 실행 판단에 같은 기한을 쓰고, `dt`는 직전 스텝 시작(`last_anim`)부터 잰다. 완료 후 33ms를 기다리면 30fps는 상한이다. 다른 draw로 기한을 미루지 말고 정착 시 초기화한다. 비Sixel은 기존 시작 기준 16ms를 유지한다. 가상 시각으로 느린 출력과 P&R 동시 재생을 검증한다. `src/tui/app.rs:492-524,1252-1294,1779-1801,2102-2165`, `tests/tui_smooth_camera.rs:21,132-146`.

### R7. 초기화 실패와 패닉에서도 커서를 복원한다

계획 85-91, 98-110에서 배치 도중 패닉이 나면 `end_frame`을 건너뛴다. 이때 Drop의 Show가 버퍼에 갇힐 수 있고 `ratatui::restore()`는 raw 해제와 대체 화면 종료만 한다. `ratatui-core-0.1.2/src/terminal.rs:477-486`, `ratatui-0.30.2/src/init.rs:397-403,554-571`, `src/tui/mod.rs:264-280`.

raw 진입 전에 훅을 설치한다. 패닉 시 실제 stdout에 End·마우스 해제·Show를 보내고 화면을 한 번 복원한 뒤 이전 훅을 호출한다. `ratatui::init` 훅을 중첩하지 않는다. 정상 경로와 초기화·draw 오류 경로 모두 배치를 풀고 Drop이 Show를 보낼 수 있게 한다. 전송 전 실패한 배치는 폐기하고, 부분 쓰기 오류 시에도 종료 정리를 시도한다. `ratatui-crossterm-0.1.2/src/lib.rs:294-300,337-340`, `core/src/io/write.rs:214-225`.

## 보완 권고 (Recommended)

1. **DCS 직후 인접 셀을 검증한다.** 백엔드는 원점 바로 오른쪽 셀에 `MoveTo`를 생략한다. WT의 스크롤 모드에서는 DCS 종료 후 커서가 원래 열과 마지막 밴드 행에 있다. 첫 행 룰러가 하단에 찍힐 수 있다. 인접 표식 앞의 절대 위치 지정 여부를 출력 바이트로 확인하고 해당 경로를 보정한다. 일반 Split의 두 원점은 떨어져 있다. `ratatui-crossterm-0.1.2/src/lib.rs:241-247,274`, `icy_sixel-0.5.1/src/encoder.rs:311-321`, [SixelParser.cpp:454-470](https://github.com/microsoft/terminal/blob/v1.25.3131.0/src/terminal/adapter/SixelParser.cpp#L454-L470), `tests/phase4_integration.rs:959-974,992-1009`.
2. **측정 전에 원인을 확정하지 않는다.** 계획 13, 31-33, 38, 43의 1KiB당 WriteFile 횟수와 ConPTY 포화는 실측 대상이다. 큰 쓰기는 버퍼를 우회하며 Windows 출력은 콘솔 인코딩에 따라 경로가 다르다. WT 렌더러는 동기화 대기에 100ms 제한을 둔다. 두 캔버스 크기에서 ECH 제거와 2026을 따로 켜고, 인코딩 시간·바이트 수·write/flush 시간·실제 프레임 간격과 잔상을 비교한다. `alloc/src/io/buffered/bufwriter.rs:430-446`, `std/src/sys/stdio/windows.rs:101-116,168,250`, [renderer.cpp:561-595](https://github.com/microsoft/terminal/blob/v1.25.3131.0/src/renderer/base/renderer.cpp#L561-L595).
3. **배치 경계를 테스트에 명시한다.** 계획 50, 176의 단일 `write_all`은 프레임 writer 기준이다. `Terminal::clear`는 커서를 조회·복구하며 Unix에서는 전역 stdout으로 `CSI 6n`을 보내고 응답을 기다린다. Windows는 콘솔을 조회한다. 순수 writer 검사와 실제 터미널에서의 레슨 전환·축소 검사를 분리한다. `ratatui-core-0.1.2/src/terminal/buffers.rs:147-172`, `ratatui-crossterm-0.1.2/src/lib.rs:302-324`, `crossterm-0.29.0/src/cursor/sys/unix.rs:32-51`, `crossterm-0.29.0/src/cursor/sys/windows.rs:38-44`.

## 가드·과설계 감사

| 계획의 장치 | 일상 경로와 사용자 영향 | 판단과 근거 |
|---|---|---|
| `batching`, flush 억제, 빈 프레임 생략, End | 레슨 전환·창 축소 때 빈 화면 노출을 줄이고 정지 시 전송을 멈춘다. | 유지하되 R2·R7 적용. 첫 draw도 포함한다. 계획 77-110, `src/tui/mod.rs:293,370-376` |
| `scene_gen == 0`, `sixel_area`, 캐시 무효화 | 첫 표시·Split 복귀·파형 토글에서 이전 문자를 지운다. 세대 0은 공개 API의 기본값이다. | 앱은 세대 1·2로 시작한다. 미스에서 `self.last`를 비우기 전 직전 키의 area를 쓰면 별도 Rect를 줄일 수 있다. 이 경우 0→유효 세대에서 ECH가 한 번 더 붙는다. 계획 133-145, `src/render/gfx.rs:29-36,148-154,190-194,222-224`, `src/tui/app.rs:367-368`, `src/render/mod.rs:60-68` |
| 원본 프로토콜, `last_sixel_stripped`, tmux 분기·원본 폴백 | 팬 직후 멈추면 같은 심볼을 유지한다. tmux 명시 선택 시 감싼 DCS가 온전히 전달된다. | 출력 형식 기억은 유지한다. 고정 버전에서 패턴 불일치는 정상 경로에 없다. 별도 상태 없이 원본을 보존하고 형식은 테스트로 고정한다. `Cow`를 빌려도 두 번의 `set_symbol`은 복사한다. 계획 137-159, `ratatui-image-12.0.0/src/protocol/sixel.rs:50-70,91-106`, `ratatui-core-0.1.2/src/buffer/cell.rs:156-158` |
| `was_obscured`, `uncovered`, 룰러 알림과 현재·이전 플래그 | 선택창·룰러가 사라질 때 글자를 지운다. | R3의 끝점 상태로 이전 활성 여부도 알 수 있다. 실제 그리는 pane만 표시하고 빈 영역 반환 전에 일회성 알림을 소비한다. 계획 130-145, `src/render/gfx.rs:132-145`, `src/tui/view.rs:91-127` |
| 33/16ms, 좌우 검사, 상태 비교 | 글라이드 중 입력 지연과 불필요한 draw를 줄인다. | 실제 생성과 `g` 전환은 양쪽이 같은 종류다. 혼합은 테스트 대역으로 확인하고 별도 시계는 두지 않는다. 숨은 오른쪽은 제외한다. 계획 112-117, `src/tui/app.rs:350-352,492-500,1613-1621,2253-2262` |

계획 197-200처럼 별도 인코더·지원 탐지 왕복·Kitty 압축 변경은 보류한다. 현재 인코딩 비용은 측정 대상으로 남고 Kitty의 기존 압축 동작은 유지된다. `src/render/gfx.rs:170-178,264-318`.

## 누락 원인 점검

- **소거와 픽셀** — ECH는 지정 열 범위의 이미지도 지운다. 높이 1에서는 이동 없이 ECH만 붙는다. 불투명 배경과 `P9;1;0q"1;1;폭;높이`, 마지막 밴드의 유효 행만 기록하는 조합은 같은 크기의 덮어쓰기에 맞는다. `src/render/raster.rs:100-104,282-287`, `tests/render_surfaces.rs:754-760`, `icy_sixel-0.5.1/src/encoder.rs:136-140,249-271,357`, `ratatui-image-12.0.0/src/protocol.rs:290-300`, [adaptDispatch.cpp:652-674](https://github.com/microsoft/terminal/blob/v1.25.3131.0/src/terminal/adapter/adaptDispatch.cpp#L652-L674), [textBuffer.cpp:605-612](https://github.com/microsoft/terminal/blob/v1.25.3131.0/src/buffer/out/textBuffer.cpp#L605-L612).
- **프레임 경계** — `autoresize`는 렌더 콜백 전에 실행되고 가로 축소 시 전체 소거가 두 번 가능하다. 둘 다 Begin 안에 둔다. EnterAlternateScreen은 시작 1회, Hide는 매 draw라 반복적인 Show/Hide 깜빡임의 근거는 없다. `clear_graphics`의 직접 stdout 삭제는 Kitty ID가 있을 때만 발생한다. `ratatui-core-0.1.2/src/terminal/render.rs:194-204,297-308`, `ratatui-core-0.1.2/src/terminal/resize.rs:41-48,64-71`, `src/render/gfx.rs:183-189,222-235`, `src/tui/app.rs:461-480,1530-1535`.
- **다른 화면 요소** — 상단 줌·미니맵은 표시 카메라를 읽고, 파형은 독립 영역을 차지한다. 고정된 Layout 옆 VCD 스텝은 회로도 세대만 갱신한다. Split 한쪽 팬·양쪽 동시 이동에서 변경된 원점만 전송되는지 확인한다. `src/tui/view.rs:130-145,194-216,269-285,332-334,426`, `src/tui/waveform.rs:453-469`, `src/tui/app.rs:2904-2917`, `tests/render_surfaces.rs:1023-1042`.
- **회귀 범위** — 기본 세대 재사용, Kitty 전송·삭제, 레슨 전환의 clear 1회 소비는 유지한다. tmux는 외부 `ESC Ptmux;`와 내부 이중 ESC, 양쪽 종료부까지 비교한다. 선택창과 상태줄의 기존 검사는 텍스트 TestBackend 기반이다. `tests/render_surfaces.rs:195-211,1167-1183,1198-1327,1345-1405`, `ratatui-image-12.0.0/src/picker/cap_parser.rs:166-170`, `src/tui/app.rs:3156-3188`, `tests/tui_lab.rs:141-166,304-333,471-501`.

**검증 범위** — 기존 빌드에서 파일 생성이 없는 테스트 100개가 통과했다. render_surfaces 40개, phase4_integration 9개, tui_smooth_camera 4개, tui_lab 13개, 관련 단위 테스트 34개다. 파일을 만드는 `tests/phase4_integration.rs:523,670,858`, `src/tui/mod.rs:708-719` 경로는 소스로 검토했다. 계획 구현 후의 전체 빌드와 WT 실화면 검증은 계획 68-69의 완료 조건으로 남는다.
