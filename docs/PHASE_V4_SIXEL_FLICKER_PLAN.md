# `sililand` Windows Terminal + Sixel 화면 깜빡임 원인 분석 및 수정 작업 계획서 (v2.0)

본 문서는 **Windows Terminal (`Microsoft.WindowsTerminal 1.25.3131.0`) + `Surface: Sixel`** 환경에서 부드러운 카메라 전환(팬/줌 글라이드, 레슨 전환, VCD 스텝 등) 시 발생하는 화면 깜빡임(flicker/tearing)의 근본 원인을 코드·프로토콜 단위로 규명하고, **신규 의존성 0건 · 최소 침습(~135줄 코어)**으로 이를 제거하기 위한 구현 계획서다.

- **대상 기준**: `main` (`7f88661`, `v0.4.0`, Rust Edition 2024, `unsafe_code = "forbid"`)
- **확인된 실행 환경**: `Microsoft.WindowsTerminal 1.25.3131.0` (네이티브 Sixel + `DECSET 2026` Synchronized Output 정식 지원: `microsoft/terminal#18826`, WT 1.23.20211.0+ / 1.24+, 동기화 대기 상한 100 ms: `renderer.cpp:561-595`)
- **신규 런타임 의존성**: **0건** (`Cargo.toml`·`Cargo.lock` 무변경, `FrameContext` 5필드 공개 API 무변경, AlmaLinux 8 / 정적 `musl` 호환 유지)
- **v2.0 개정 요약** ([docs/REVIEW_V4_SIXEL_FLICKER.md](file:///C:/Users/user/source/sililand/docs/REVIEW_V4_SIXEL_FLICKER.md) 필수 7건 · 보완 3건 전수 반영):
  1. **R1 컴파일·대여 해소**: 비공개 `writer_mut()` 대신 호출자 소유 `FrameSink<W>(Rc<RefCell<FrameBuffer<W>>>)` 핸들 사용(`Cargo.toml` 무변경), `view.rs`에서 `self.pane_mut(right)` 대신 각 render 분기에서 `self.left.surface` / `self.right.surface` 직접 접근.
  2. **R2 실제 백엔드 기준 빈 프레임 판정**: `CrosstermBackend::draw(empty) + hide_cursor`의 실제 출력(25 B 본문, 2026 포함 41 B)을 동일 백엔드로 1회 계산해 `cursor_hidden` 이후 본문 일치 시에만 생략(`Viewport::Fixed` + 기록용 writer로 2회차 외부 write/flush 0회 검증).
  3. **R3 룰러·모달 복구 신호 단일화**: `src/tui/ruler.rs`를 수정 범위에 포함해 중복 `buf[origin].fg = Rgb(...)` 해시 덮어쓰기 제거. `RenderSurface::set_text_overlay(Option<[u64; 4]>)`로 룰러 양 끝점의 정확한 비트 좌표를 전달해 `GfxSurface::render` 한 곳에서 `uncovered || overlay_changed`일 때 `origin_mark`를 1회 토글.
  4. **R4 모달 오픈 중 Sixel 배경 고정**: `ctx.obscured == true`인 동안 동일 `area`의 캐시된 Sixel 배경을 고정해(글라이드·VCD·P&R 중 모달 위로 ECH/DCS가 덮어씌워지는 버그 원천 차단), 모달 닫힘(`uncovered == true`) 시 최신 키 + `clear_area`로 1회 복구(시작 시 피커 오픈 및 모달 중 리사이즈 포함).
  5. **R5 이동 입력 재조회와 화면 변경 판정 분리**: `handle_events`에서 `requery()`가 `changed = true`로 무조건 승격하지 않도록 분리해, 실제 비이동 변경·상태 삭제(`!status.is_empty()`)·양쪽 `display_camera` 변경(드래그 등)만 즉시 `redraw`하고 목표 카메라만 바뀐 글라이드 입력(`Repeat → Release` 포함)은 다음 카메라 스텝에 위임.
  6. **R6 카메라 스텝 전용 페이서 (`CameraPacer`)**: P&R/VCD 등 타 draw가 카메라 기한을 밀지 않도록 카메라 스텝을 실제로 수행한 프레임만 `next_anim_at`을 갱신(Sixel은 draw 완료 후 `+33 ms`로 30 fps 상한, 비-Sixel은 스텝 시작 기준 `+16 ms` 유지, 물리 `dt`는 직전 스텝 시작 `last_anim` 기준).
  7. **R7 초기화·패닉·오류 시 커서 복원**: `ratatui::init()` 중첩 훅 없이 raw 진입 전 단일 패닉 훅 설치(`EndSynchronizedUpdate` + `DisableMouseCapture` + `Show` + `ratatui::restore()`), 실패한 배치 폐기 및 `batching` 해제 후 `Terminal::drop`의 `Show` 통과 보장.
  8. **보완 1·2·3 반영**: Sixel DCS 직후 `(area.x + 1, area.y)` 1-based `CUP` 보정으로 첫 행 인접 룰러 표식 위치 어긋남 방지, 미측정 가정 문구 제거 및 실측 계측 체크포인트 명시, `FrameSink` 순수 writer 테스트와 실터미널 `Terminal::clear` 검증 분리.

---

## 1. 근본 원인 분석 (Root Cause Diagnosis)

`sililand`에서 Windows Terminal(`--surface auto` → `SurfaceKind::Sixel`)로 부드러운 카메라 이동을 수행할 때의 렌더링 경로를 코드·외부 크레이트·WT v1.25.3131.0 소스 기준으로 확인한 원인은 다음과 같다.

### 원인 1 [주범 — 코드·WT 소스 확정] — `ratatui-image` Sixel의 매 프레임 전체 캔버스 강제 소거 (`clear_area` / `ECH`)
- **근거**: [src/render/gfx.rs:178](file:///C:/Users/user/source/sililand/src/render/gfx.rs#L178), `ratatui-image-12.0.0/src/protocol/sixel.rs:69`, `ratatui-image-12.0.0/src/protocol.rs:290-300`, WT `adaptDispatch.cpp:652-674` & `textBuffer.cpp:605-612`.
- **메커니즘**:
  1. `Sixel::new(image, size, self.in_tmux)`는 매 프레임 Sixel DCS(`\x1bP9;1;0q...`) **바로 앞에** `clear_area` (`height == 1`이면 `\x1b[{w}X`, 그 외 `\x1b[{w}X\x1b[1B` × `h`행 + `\x1b[{h}A`)를 무조건 삽입한다.
  2. Windows Terminal에서 `ECH`(`\x1b[wX`)는 지정 열 범위의 텍스트 셀뿐 아니라 **`ImageSlice`(Sixel 이미지 픽셀)까지 즉시 삭제**한다.
  3. 반면 `sililand` 래스터 이미지는 [src/render/raster.rs:104](file:///C:/Users/user/source/sililand/src/render/raster.rs#L104)에서 `pixmap.fill(color(BACKGROUND))`로 **100% 불투명(`alpha = 255`)** 이고, `icy_sixel` (`encoder.rs:136-140, 249-271, 357`)은 `P9;1;0q"1;1;w;h`로 유효 행(`0..width × 0..height`)의 모든 픽셀 비트를 기록하면서 마지막 6px 밴드의 초과 패딩(1~5px)은 투명(`P2=1`)으로 남긴다.
  4. 따라서 동일 `area` 위에 불투명 Sixel을 연속 덮어쓰는 팬/줌 글라이드 중에는 `clear_area`가 불필요하며, 오히려 매 프레임 *"캔버스 이미지 전체 소거(검정) → 새 Sixel 재전송"*을 반복해 깜빡임을 직접 유발한다.

### 원인 2 [주범 — 코드·WT 소스 확정] — `DECSET 2026` 동기화 출력 부재 + 미배치 `io::Stdout` 출력
- **근거**: [src/tui/mod.rs:266, 293, 370-377](file:///C:/Users/user/source/sililand/src/tui/mod.rs#L264-L377), `ratatui-core-0.1.2/src/terminal/render.rs:194-205`, `ratatui-core-0.1.2/src/terminal/resize.rs:41-48,64-71`, WT `renderer.cpp:561-595`.
- **메커니즘**:
  1. 현재 `ratatui::init()`은 `CrosstermBackend<io::Stdout>`을 그대로 쓰며 `BeginSynchronizedUpdate`(`CSI ? 2026 h`) / `EndSynchronizedUpdate`(`CSI ? 2026 l`)로 프레임을 감싸지 않는다.
  2. `terminal.clear()`(레슨 전환)와 `autoresize()`(가로 축소 시 전체 소거 포함), `backend.draw()`, `hide_cursor()`가 각각 별도로 출력·플러시되어 Windows Terminal VSync가 소거 직후나 Sixel 파싱 도중의 중간 상태를 그대로 화면에 표시한다.
  3. 전체 프레임을 하나의 메모리 버퍼에 모은 뒤 `CSI ? 2026 h` ... `CSI ? 2026 l` 브래킷으로 단일 `write_all` + `flush`하면 WT 1.25의 동기화 렌더러가 완성된 프레임만 원자적으로 표시한다(WT 렌더러 동기화 대기 타임아웃 100 ms 이내에 프레임 전달).

### 원인 3 [기여 요인 — 코드 확정] — Sixel 글라이드 과속 페이싱 & 목표 카메라만 바뀐 중복 draw
- **근거**: [src/tui/mod.rs:286, 305-386, 452-490](file:///C:/Users/user/source/sililand/src/tui/mod.rs#L285-L490).
- **메커니즘**:
  1. `last_anim = Some(now)`가 `terminal.draw()` **이전**에 찍히므로, Sixel 인코딩 + 전송이 16 ms에 근접하거나 넘으면 다음 루프에서 즉시 `anim_wait = 0`으로 연속 Sixel을 송출해 터미널 처리가 밀린다.
  2. `handle_events`가 이동 입력 뒤 `Release`·`Moved`가 붙을 때 `requery()` 후 무조건 `changed = true`를 설정해, `display_camera`가 아직 움직이지 않은 중간 시각에도 `terminal.draw()`가 불필요하게 1회 더 실행된다.

### 원인 4 [부수 결함 — 리뷰 보완 #1 확정] — Sixel DCS 직후 인접 셀 `(area.x + 1, area.y)` 커서 위치 어긋남
- **근거**: `ratatui-crossterm-0.1.2/src/lib.rs:241-247, 274`, `icy_sixel-0.5.1/src/encoder.rs:311-321`, WT `SixelParser.cpp:454-470`.
- **메커니즘**: `ratatui-crossterm`은 원점 `(area.x, area.y)` 출력 후 `last_pos = (area.x, area.y)`로 간주해 바로 오른쪽 인접 셀 `(area.x + 1, area.y)`에 `MoveTo`를 생략한다. 반면 WT 스크롤 모드에서 Sixel DCS 종료 후 실제 커서는 원래 열(`area.x`)·마지막 밴드 행에 놓이므로, 첫 행에 룰러 표식이 걸리면 하단에 잘못 찍힐 수 있다. DCS 종료 직후 1-based `CUP`(`\x1b[{row};{col}H`)로 `(area.x + 1, area.y)`에 커서를 맞춰 원천 방지한다.

### 실측 검증 대상 (구현 시 측정 — 선단정 금지)
- 실제 Windows release 빌드에서 `120×35` 및 `160×45` 캔버스(`10×20` px/cell 기준)의 `rasterize_scene_into` + `Sixel::new` 인코딩 시간(ms), 출력 크기(KiB), `write_all` + `flush` 소요 시간(ms)을 측정한다.
- WT 1.25.3131.0 실화면에서 (a) ECH 제거, (b) `DECSET 2026` 단일 버퍼링, (c) 33 ms Sixel 페이싱 적용 후 잔상·깜빡임·디더링 쉬머 유무를 확인한다.

---

## 2. 목표 / 규모 예산 / 완료 조건 (Done when)

### 2.1 규모 예산 (`anti-defensive-build`)
- **Core: ~135줄** (3× 중단선: 405줄, 테스트 제외 제품 코드 기준)
  - `src/tui/mod.rs`: ~80줄 (`FrameSink`/`FrameBuffer` + 기준 빈 프레임 비교 + `draw_frame` + 단일 패닉 훅/커서 복원 + `CameraPacer` + `handle_events_detail`)
  - `src/render/gfx.rs`: ~40줄 (`sixel_area`/`last_sixel_stripped`/`text_overlay`, 모달 오픈 중 Sixel 배경 고정, `strip_sixel_clear`, DCS 후 `CUP` 커서 보정, 통합 `origin_mark` 토글)
  - `src/render/mod.rs`: ~4줄 (`RenderSurface::set_text_overlay(&mut self, _key: Option<[u64; 4]>) {}`)
  - `src/tui/view.rs`: ~8줄 (좌/우 `surface` 직접 접근으로 룰러 끝점 전달 — `waiting` 대여 충돌 없음)
  - `src/tui/ruler.rs`: ~3줄 (중복 `buf[origin].fg = Rgb(...)` 삭제 및 `ruler_overlay_key` 계산 헬퍼)

### 2.2 완료 조건 (Done when)
1. **컴파일 & 무의존성**: `Cargo.toml`·`Cargo.lock`·`FrameContext`(5필드) 무변경 상태로 `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, `cargo bench --locked --no-run`이 0오류·0경고로 통과한다.
2. **동기화 프레임 & 빈 프레임 생략**: `FrameSink`가 `BeginSynchronizedUpdate` ~ `EndSynchronizedUpdate` 사이 모든 `draw`/`clear`/`autoresize`/`hide_cursor` 출력을 단일 `write_all` + `flush`로 내보내고, 커서가 이미 숨겨진 상태의 동일 화면 재드로우에서 외부 `write`/`flush`가 모두 **0회**다(`Viewport::Fixed` 기록용 writer 테스트로 검증).
3. **안전한 복원**: 초기화 중간 실패·`draw_frame` 오류·배치 도중 패닉 모두 `batching`을 해제하고 실제 stdout에 `EndSynchronizedUpdate` + `DisableMouseCapture` + `Show` + `ratatui::restore()`를 1회 실행한다(중첩 패닉 훅 없음).
4. **Sixel 무소거 제자리 덮어쓰기 & 잔상 0건**:
   - `scene_gen == 0`, 첫 프레임, `area` 변경, `clear_graphics()` 이후, 모달 닫힘(`uncovered`), 룰러 등장/이동/종료 프레임에서는 `clear_area`(`ECH`)를 유지한다.
   - `scene_gen != 0` · 동일 `area` · 비모달 · 비룰러 연속 갱신(non-tmux / tmux 모두)에서는 `clear_area`를 생략하고, 갱신 직후 정지 프레임에서 Ratatui diff가 **0셀**이다.
   - 모달이 열린 동안(`ctx.obscured == true`) 글라이드·VCD·P&R로 키가 바뀌어도 동일 `area` Sixel은 배경을 고정해 모달을 덮어쓰지 않고, 닫힘 시 최신 키 + `clear_area`로 1회 복구한다(시작 시 `LabPicker` 오픈 및 모달 중 리사이즈 포함).
   - 룰러 고정 중 모달 열기→닫기(`d → Enter → M → Esc`)에서 닫힘 프레임에 DCS+`clear_area`가 정확히 **1회** 나가고 다음 정지 프레임은 **0회**다.
   - Sixel DCS 직후 `(area.x + 1, area.y)`에 1-based `CUP`가 출력되어 첫 행 인접 룰러 표식이 올바른 위치에 놓인다.
5. **입력 판정 & 페이싱**:
   - `Repeat → Release`(상태 비어 있음)는 중복 draw를 생략하고, 상태가 있던 팬·드래그(Split 반대쪽 글라이드 포함)·`Resize`는 즉시 draw한다.
   - `CameraPacer`가 Sixel은 카메라 스텝 완료 후 `+33 ms`(30 fps 상한), 비-Sixel은 스텝 시작 기준 `+16 ms`로 페이싱하며, 15 ms P&R 동시 재생이 카메라 기한을 밀지 않는다.
6. **실측 & 체감 확인**: release 빌드에서 Sixel 인코딩 ms / KiB 계측 및 Windows Terminal 1.25.3131.0 실화면 확인.

---

## 3. 상세 구현 설계 (파일별 계약)

### 3.1 `src/tui/mod.rs` — `FrameSink` · `DECSET 2026` · 단일 복원 · `CameraPacer` · `handle_events_detail`

#### A. `FrameSink<W: Write>` (R1 · R2 · R7)
```rust
struct FrameBuffer<W> {
    inner: W,
    buf: Vec<u8>,
    batching: bool,
    cursor_hidden: bool,
    empty_draw: Vec<u8>,
}

struct FrameSink<W>(Rc<RefCell<FrameBuffer<W>>>);
```
- `FrameSink<W>`는 `Clone`을 구현하며(`Rc::clone`), `io::Write`를 구현한다(`write`/`flush` 호출 시에만 짧게 `self.0.borrow_mut()`).
  - `write(data)`: `batching`이면 `buf.extend_from_slice(data); Ok(data.len())`, 아니면 `inner.write(data)`.
  - `flush()`: `batching`이면 `Ok(())`, 아니면 `inner.flush()`.
- `empty_draw` 생성(1회): `CrosstermBackend::new(Vec::new())`에 `backend.draw(std::iter::empty())?; backend.hide_cursor()?;`를 실행해 현재 컴파일된 `ratatui-crossterm` / `crossterm` 피처(`underline-color` 포함)의 정확한 빈 draw 바이트열(예: 25 B)을 얻는다.
- `begin_frame(&self)`: `b.buf.clear(); b.batching = true; let _ = queue!(&mut b.buf, BeginSynchronizedUpdate);` (시작 브래킷 길이 `begin_len` 기록).
- `finish_frame(&self, ok: bool) -> io::Result<()>`:
  - 항상 먼저 `b.batching = false;` 복원.
  - `!ok`이면 미전송 배치를 폐기(`b.buf.clear()`)하고 `Ok(())` 반환(오류는 호출자의 `draw_res`를 그대로 전파; 아직 stdout에 `2026h`를 쓰지 않았으므로 터미널은 동기화 상태에 들어가지 않음).
  - `ok`이면:
    - `let body = &b.buf[begin_len..];`
    - `if b.cursor_hidden && (body.is_empty() || body == b.empty_draw.as_slice()) { b.buf.clear(); return Ok(()); }`
    - 그렇지 않으면 `queue!(&mut b.buf, EndSynchronizedUpdate)?;`, `b.inner.write_all(&b.buf)?; b.inner.flush()?;`, `b.cursor_hidden = true; b.buf.clear(); Ok(())`.
  - *(참고: `write_all`이 부분 쓰기 중 오류를 반환해도 호출자 종료 정리가 raw stdout에 `EndSynchronizedUpdate`를 전송한다.)*
- `draw_frame`:
  ```rust
  fn draw_frame<W: Write>(
      terminal: &mut Terminal<CrosstermBackend<FrameSink<W>>>,
      sink: &FrameSink<W>,
      app: &mut App,
  ) -> io::Result<()> {
      let begin_len = sink.begin_frame();
      let draw_res = (|| {
          if app.take_terminal_clear() {
              terminal.clear()?;
          }
          terminal.draw(|frame| app.render(frame))?;
          Ok(())
      })();
      let end_res = sink.finish_frame(begin_len, draw_res.is_ok());
      draw_res.and(end_res)
  }
  ```
  - 첫 프레임(`event_loop` 진입 직후)도 `draw_frame`으로 그려 `autoresize`·초기 `Hide`까지 동일한 동기화 경로를 탄다.

#### B. `run_app` 초기화·패닉 훅·정상/오류 복원 (R7)
1. **단일 패닉 훅을 `enable_raw_mode()` 전에 설치**(`ratatui::init()`을 호출하지 않으므로 중첩 훅 0건):
   ```rust
   fn restore_terminal() {
       let _ = execute!(
           io::stdout(),
           EndSynchronizedUpdate,
           DisableMouseCapture,
           crossterm::cursor::Show,
       );
       ratatui::restore();
   }
   ```
   - `let prev_hook = std::panic::take_hook();`
   - `std::panic::set_hook(Box::new(move |info| { restore_terminal(); prev_hook(info); }));`
2. 초기화 순서: `enable_raw_mode()?` → `execute!(io::stdout(), EnterAlternateScreen, EnableMouseCapture)?` → `let sink = FrameSink::new(io::stdout()); let mut terminal = Terminal::new(CrosstermBackend::new(sink.clone()))?;`. 중간 단계 실패 시 즉시 `restore_terminal()` 호출 후 `Err` 반환.
3. 정상·오류 종료 순서: `event_loop` 종료 → `drop(terminal);` (`batching == false`이므로 `Terminal::drop`의 `Show`가 stdout으로 정상 통과) → `app.left.surface.clear_graphics(); app.right.surface.clear_graphics();` → `restore_terminal();`.

#### C. `handle_events_detail` — 재조회와 즉시 draw 판정 분리 (R5)
- `struct EventOutcome { redraw_now: bool, any_change: bool }`
- `handle_events_detail` 내부:
  - `let before_display = (app.render_camera(false), app.render_camera(true));`
  - `let had_status = !app.status.is_empty();`
  - `non_camera`와 `moved`를 엄격히 분리:
    - 비카메라 이벤트 직전 `if std::mem::take(&mut moved) { app.requery(); }` — 여기서 **`non_camera = true`로 승격하지 않는다!** (`moved_any = true`만 별도 기록).
    - 비카메라 이벤트가 실제로 `true`를 돌려줄 때만 `non_camera |= true`.
  - 루프 종료 후 `if moved { app.requery(); }`
  - `let status_cleared = had_status && app.status.is_empty();`
  - `let display_changed = (app.render_camera(false), app.render_camera(true)) != before_display;`
  - `EventOutcome { redraw_now: non_camera || status_cleared || display_changed, any_change: non_camera || moved_any }`
- 기존 `handle_events(...) -> io::Result<bool>`는 `handle_events_detail(...).map(|o| o.any_change)`로 유지해 기존 테스트(`src/tui/mod.rs:590-677`) 호환성을 100% 지킨다.

#### D. `CameraPacer` — 카메라 스텝 전용 페이싱 (R6)
```rust
const CAMERA_FRAME: Duration = Duration::from_millis(16);
const SIXEL_CAMERA_FRAME: Duration = Duration::from_millis(33);

#[derive(Default)]
struct CameraPacer {
    /// When `advance_camera` last stepped (for physical `dt`).
    last_step: Option<Instant>,
    /// Earliest instant the next camera step is due.
    next_due: Option<Instant>,
}
```
- `fn camera_frame_interval(app: &App) -> Duration`: `app.left.surface.kind() == SurfaceKind::Sixel || (app.view_mode() == ViewMode::Split && app.right.surface.kind() == SurfaceKind::Sixel)`이면 `SIXEL_CAMERA_FRAME`, 아니면 `CAMERA_FRAME` *(숨은 오른쪽 팬 제외)*.
- 메서드 4개(가상 `Instant`로 순수 단위 테스트 가능):
  - `wait(&self, now: Instant) -> Duration`: `self.next_due.map_or(Duration::ZERO, |due| due.saturating_duration_since(now))`
  - `due_dt(&mut self, now: Instant, interval: Duration) -> Option<Duration>`:
    - `last_step == None`: 첫 스텝 즉시 실행 → `self.last_step = Some(now); Some(interval)`
    - `Some(prev)`이고 `self.next_due.is_none_or(|due| now >= due)`: `self.last_step = Some(now); Some(now.saturating_duration_since(prev))`
    - 그 외: `None`
  - `on_step_drawn(&mut self, step_start: Instant, drawn_at: Instant, interval: Duration, pace_from_done: bool)`:
    - **카메라가 실제로 스텝한 프레임(`stepped_camera == true`)에서만 호출!** (P&R/VCD/비카메라 draw는 호출하지 않음.)
    - `pace_from_done == true` (Sixel): `self.next_due = Some(drawn_at + interval)` *(30 fps 상한; 20 ms draw + 33 ms 대기 = 53 ms 실주기, ConPTY 큐 포화 방지)*
    - `pace_from_done == false` (비-Sixel): `self.next_due = Some(step_start + interval)` *(기존 시작 기준 16 ms 60 fps 유지)*
  - `reset(&mut self)`: `self.last_step = None; self.next_due = None;` (`!app.camera_animating()`일 때 호출).

---

### 3.2 `src/render/mod.rs`, `src/tui/ruler.rs`, `src/tui/view.rs`, `src/render/gfx.rs` — Sixel 조건부 `clear_area` · 룰러/모달 단일화 · `CUP` 보정

#### A. `src/render/mod.rs`
- `RenderSurface` 트레이트에 기본 no-op 메서드 1개 추가(`FrameContext` 5필드 불변):
  ```rust
  /// Reports the active screen-space text overlay (e.g. distance ruler) drawn
  /// over this pane on the current frame, so Sixel keeps its cell-clear prefix
  /// and refreshes its origin cell once whenever the overlay appears, moves, or ends.
  fn set_text_overlay(&mut self, _key: Option<[u64; 4]>) {}
  ```

#### B. `src/tui/ruler.rs` (R3)
- `pub(super) fn overlay_key(camera: &Camera, a: Point, b: Point) -> [u64; 4]`:
  - `let (ax, ay) = camera.world_to_screen(a); let (bx, by) = camera.world_to_screen(b);`
  - `[ax, ay, bx, by].map(f64::to_bits)` *(정확한 비트 비교 — 반정수 좌표 해시 하위 24비트 0 충돌 제거)*.
- `draw_ruler`에서 `if kind == SurfaceKind::Sixel { ... buf[(area.x, area.y)].set_fg(Color::Rgb(...)); }` 블록(115~121행)을 **삭제**한다. 표식 셀의 `CellDiffOption::AlwaysUpdate`와 원점 `(area.x, area.y)` 보호는 그대로 유지한다.

#### C. `src/tui/view.rs` (R1 · R3)
- `render()`에서 `waiting`의 불변 대여(`self.flow`)와 충돌하지 않도록 각 팬의 실제 render 분기 안에서 직접 호출한다:
  - `let ruler_key = |right: bool, cam: &Camera| self.ruler.filter(|r| r.right == right).and_then(|r| Some(ruler::overlay_key(cam, r.a?, r.b.unwrap_or(r.a?))));`
  - `if waiting.is_none() || split`: `self.left.surface.set_text_overlay(ruler_key(false, &left_camera));` 후 `self.left.surface.render(...)`
  - `if split && waiting.is_none()`: `self.right.surface.set_text_overlay(ruler_key(true, &right_camera));` 후 `self.right.surface.render(...)`
  - *(실제로 그리지 않는 팬이나 빈 `area`에서 알림이 남지 않도록 `GfxSurface::render`가 `area.is_empty()` 조기 반환 전 `text_overlay`를 소비한다.)*

#### D. `src/render/gfx.rs` (R3 · R4 · 보완 #1)
- `GfxSurface` 추가 필드(초기값 `None` / `false` / `None` / `None`):
  - `sixel_area: Option<Rect>` (`clear_graphics()`에서 `None`, `last_sixel_stripped = false`, `prev_overlay = None` 초기화)
  - `last_sixel_stripped: bool`
  - `pending_overlay: Option<[u64; 4]>` (`set_text_overlay`가 Sixel일 때만 저장; Kitty는 무시)
  - `prev_overlay: Option<[u64; 4]>` (직전 프레임 룰러 키)
- **헬퍼 2개**:
  1. `strip_sixel_clear(data: &str, in_tmux: bool) -> Cow<'_, str>`:
     - `!in_tmux`: `data.find("\x1bP").map_or(Cow::Borrowed(data), |i| Cow::Borrowed(&data[i..]))`
     - `in_tmux`: `const PFX: &str = "\x1bPtmux;";` — `PFX` 뒤의 `"\x1b\x1bP"`를 찾아 `Cow::Owned(format!("{PFX}{}", &data[i..]))` 반환.
  2. `append_sixel_cup(sixel_sym: &str, area: Rect) -> String`:
     - Sixel DCS 끝(`\x1b\\`, tmux면 외부 `\x1b\\` 뒤)에 `format!("\x1b[{};{}H", u32::from(area.y) + 1, u32::from(area.x) + 2)`를 붙여 실제 터미널 커서를 `ratatui-crossterm`이 가정하는 `(area.x + 1, area.y)`에 정확히 복귀시킨다(보완 #1 — 첫 행 룰러 표식이 하단 밴드에 찍히는 현상 차단!).
     - *(주의: `set_symbol`을 2회 호출하지 않고, 최종 출력 문자열을 1회 결정해 `buf[origin].set_symbol(...)`을 1회만 호출하도록 구성해 불필요한 String 복사를 피한다.)*
- **`GfxSurface::render` 정확한 Sixel 상태 전이 (Kitty 경로는 100% 무변경)**:
  1. **조기 소비**: `let overlay_now = self.pending_overlay.take();` (빈 `area` 조기 반환 전에 수행해 미사용 알림 누적 차단).
  2. `let prev_overlay = std::mem::replace(&mut self.prev_overlay, overlay_now);`
  3. `let overlay_changed = prev_overlay != overlay_now;`
  4. `let overlay_clear = overlay_now.is_some() || prev_overlay.is_some();`
  5. `let uncovered = std::mem::replace(&mut self.was_obscured, ctx.obscured) && !ctx.obscured;`
  6. **통합 `origin_mark` 토글 (R3)**: `if self.kind == SurfaceKind::Sixel && (uncovered || overlay_changed) { self.origin_mark = !self.origin_mark; }`
  7. **모달 오픈 중 Sixel 배경 고정 (R4)**:
     - `let frozen_sixel = self.kind == SurfaceKind::Sixel && ctx.obscured && ctx.scene_gen != 0 && self.last.as_ref().is_some_and(|(k, _)| k.area == area);`
     - `frozen_sixel`이 `true`면 캐시된 `protocol`을 **그대로 재사용**(`last_sixel_stripped` 형식 유지 → `buf[origin]` 불변 → 모달 위로 ECH/DCS 송출 0건!).
     - 모달이 처음 열릴 때 `self.last`가 `None`이거나 리사이즈(`k.area != area`)된 경우에는 정상 인코딩해 `self.last = Some((key, protocol))`에 보관(`self.sixel_area = Some(area)` — **Sixel 한정**; Kitty는 기존 `if !ctx.obscured { self.last = ... }` 무변경!). 이후 모달이 열린 동안은 `frozen_sixel == true`로 고정되고, 모달이 닫힐 때 `uncovered == true`가 최신 키(미스 시 재인코딩, 적중 시 `origin_mark` 토글) + `clear_area`로 1회 깨끗이 복구한다!
  8. **캐시 적중 (`!frozen_sixel` && `ctx.scene_gen != 0 && *last == key`)**:
     - `Sixel`: `let force_clear = uncovered || overlay_clear;`
       - `let strip = !force_clear && self.last_sixel_stripped;`
       - `self.last_sixel_stripped = strip;`
       - `render_sixel_cell(sixel, area, buf, strip, self.in_tmux)` (`strip`이면 `clear_area` 생략 + `CUP`, 아니면 원본 + `CUP`).
  9. **캐시 미스**:
     - `Sixel`: `let needs_clear = ctx.scene_gen == 0 || ctx.obscured || uncovered || overlay_clear || self.sixel_area != Some(area);`
     - `let strip = !needs_clear;`
     - `self.last_sixel_stripped = strip;`
     - `self.sixel_area = Some(area);`
     - `self.last`에는 항상 `clear_area` 포함 원본 `Protocol::Sixel` 저장(`ctx.scene_gen != 0`).
     - `render_sixel_cell(sixel, area, buf, strip, self.in_tmux)`로 1회 `set_symbol` + 나머지 `Skip` 셀 마킹.
  10. 원점 `fg` 설정: `Sixel`은 `if self.origin_mark { Color::Black } else { Color::Reset }` (`ForcedWidth(1)` 보존, `draw_ruler`가 더 이상 덮어쓰지 않음!).

---

## 4. 테스트 및 실측 검증 계획

### 4.1 자동화 테스트 (기존 100% 보존 + 신규 회귀 테스트)
1. **`src/tui/mod.rs` 단위 테스트 (신규 5건)**:
   - `frame_sink_batches_begin_clear_draw_end_into_one_write_and_skips_idle_frame`: `Viewport::Fixed` + 기록용 `Write` 스파이로 첫 draw(단일 `write_all`, `CSI ? 2026 h` 시작 · `CSI ? 2026 l` 종료 · 중간 flush 0회)와 동일 화면 2회차 draw(외부 `write` **0회**, `flush` **0회**) 검증(R2 · 보완 #3).
   - `frame_sink_discards_failed_batch_and_restores_passthrough`: 배치 중 오류 시 `batching == false` 복원·부분 배치 폐기·이후 `Show` 통과 검증(R7).
   - `handle_events_detail_distinguishes_camera_glide_from_status_drag_and_resize`: `Repeat('l') → Release('l')`(빈 상태 → `redraw_now == false`), 상태 메시지가 있던 팬(`redraw_now == true`), Split 반대쪽 글라이드 중 드래그(`redraw_now == true`), `Resize`(`redraw_now == true`) 검증(R5).
   - `camera_pacer_bounds_sixel_after_draw_and_ignores_other_draws`: 가상 `Instant`로 20 ms 느린 Sixel draw 후 `+33 ms`(실주기 53 ms) 페이싱, 15 ms P&R 동시 draw가 카메라 기한을 밀지 않음, 비-Sixel 16 ms 시작 기준 페이싱, 정착 후 초기화 검증(R6).
   - `camera_frame_interval_checks_only_visible_panes`: Sixel `33 ms` vs Box/HalfBlock/Kitty `16 ms`, 숨은 오른쪽 Sixel 제외 검증.
2. **`src/render/gfx.rs` · `tests/render_surfaces.rs` · `tests/phase4_integration.rs` (신규 6건)**:
   - `sixel_skips_clear_area_only_on_in_place_updates_and_keeps_idle_zero_diff` (`in_tmux = false` / `true` 모두): 첫 프레임 `ECH` 포함 → 동일 `area` 연속 팬 미스 `ECH` 생략(`"\x1bP"` / `"\x1bPtmux;\x1b\x1bP"` 직접 시작) → 직후 정지 캐시 적중 **0셀 diff** → `area` 변경 / `clear_graphics()` 시 `ECH` 복원 검증.
   - `sixel_freezes_background_during_open_modal_and_restores_latest_on_close`: 모달 오픈 중 카메라/세대 변경 시 Sixel 0전송(모달 텍스트 보존) → 닫힘 시 최신 키 + `ECH` 1회 전송 → 다음 정지 0셀 diff 검증(R4, 시작 시 `LabPicker` 오픈 및 모달 중 리사이즈 케이스 포함).
   - `sixel_ruler_and_modal_close_restores_once_without_fg_clobber`: 120×40에서 룰러 고정 중 모달 열기→닫기(`d → Enter → M → Esc` 시나리오) 시 닫힘 프레임 DCS+`ECH` **1회**, 다음 정지 **0회**, 반정수 좌표 이동에서도 룰러 갱신 누락 없음 검증(R3).
   - `sixel_appends_cup_after_dcs_so_adjacent_first_row_ruler_lands_on_row_zero`: `(area.x + 1, area.y)`에 룰러 표식이 놓일 때 실제 출력 바이트열에 DCS 직후 `CUP(y+1, x+2)`가 들어가 첫 행 표식이 하단으로 밀리지 않음을 검증(보완 #1).
3. **기존 회귀 게이트 전수 통과**:
   - `cargo fmt --check`
   - `cargo clippy --locked --all-targets -- -D warnings`
   - `cargo test --locked` (기존 `render_surfaces`, `phase4_integration`, `tui_smooth_camera`, `tui_lab`, `l3_lab_e2e` 포함 전수)
   - `cargo bench --locked --no-run`

### 4.2 실측 & Windows Terminal 1.25.3131.0 실화면 확인 (보완 #2 · #3)
- 구현 직후 `release` 빌드에서 `120×35` 및 `160×45` Sixel 1프레임의 인코딩 시간(ms)·바이트 크기(KiB)를 계측해 보고한다.
- 사용자가 Windows Terminal 1.25.3131.0에서 `sililand lab` 실행 → 줌/팬 글라이드, `M` 레슨 전환(1↔4↔5↔6), `d` 룰러 + `M` 모달, 창 축소 리사이즈의 깜빡임·잔상 여부를 직접 확인한다.

---

## 5. 가드·과설계 감사 (Added Guards & Left Out)

### Added Guards
| Guard | 일상적 사용에서 도달하는 조건 | 사용자가 보는 결과 |
|---|---|---|
| `sixel_area != Some(area)` / `clear_graphics()` 시 `ECH` 유지 (`src/render/gfx.rs`) | 첫 실행, 창 리사이즈, Split/Waveform 토글, 레슨 전환 | 캔버스 크기·위치가 바뀔 때 이전 텍스트가 Sixel 뒤에 남지 않음 |
| `uncovered` / `set_text_overlay` 변경 시 `origin_mark` 단일 토글 + `ECH` 유지 (`src/render/gfx.rs`, `src/tui/view.rs`, `src/tui/ruler.rs`) | `?`/`/`/`M` 모달 닫기, `d` 룰러 등장·이동·종료, 룰러 위 모달 열기→닫기 | 모달·룰러 잔상 0건, 고정 시 재전송 0건 |
| 모달 오픈 중 동일 `area` Sixel 배경 고정 (`src/render/gfx.rs`) | 글라이드·VCD·P&R 재생 중 `?`/`/`/`M` 모달 열기 | 모달이 Sixel로 덮여 깨지지 않고 닫는 즉시 최신 화면 표시 |
| Sixel DCS 직후 1-based `CUP` 보정 (`src/render/gfx.rs`) | 첫 행 `(area.x + 1, area.y)`에 룰러 표식이 걸릴 때 | 표식이 캔버스 하단 밴드로 튀지 않고 정확한 1행에 표시 |
| `FrameSink` 기준 빈 draw 비교 + 단일 패닉 훅 복원 (`src/tui/mod.rs`) | 유휴 재확인, 초기화 실패, 렌더링 중 오류·패닉 | 유휴 시 0바이트 출력, 오류 시에도 터미널이 2026 대기나 숨긴 커서 상태에 갇히지 않음 |

### Left Out, and the Result
- **커스텀 Sixel 인코더 / `icy_sixel` 직접 의존성 추가 (`Cargo.toml` 변경)**: 1차 수정은 `ECH` 제거 + `DECSET 2026` 단일 버퍼링 + 33 ms 페이싱에 집중한다. 실측 후 Floyd-Steinberg 디더링 쉬머나 인코딩 병목이 실제로 남을 때만 2차 과제로 검토한다.
- **`DECRQM (\x1b[?2026$p)` 지원 탐지 왕복**: 미지원 터미널은 ECMA-48 규칙상 `CSI ? 2026 h/l`을 조용히 무시하고 단일 `write_all` 이점만 얻는다. 추가 stdio 왕복 지연·타임아웃 분기를 두지 않는다.
- **Kitty 압축 조건 변경**: 이번 이슈는 Windows Terminal + Sixel이며 기존 V2 계약(`gfx::tests::kitty_sends_uncompressed_only_while_interactive`)을 보존한다.
