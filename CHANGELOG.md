# CHANGELOG

## 0.9.0 — S8: OSC 52 opt-in, refresh scroll view, фильтр журнала блоков, split-камера

* `tadd-vt`: `Osc52Clip { target, data }` + `Screen::osc52()` / `osc52_seq()`; парсинг `OSC 52 ; Pc ; Pd`
  (цели `c`/`p`, пустой `data` = очистка, `?` — запрос без ответа; чужие цели/malformed не трогают
  предыдущий `osc52`; seq растёт на каждый валидный set; сброс по RIS); 8 юнит-тестов.
* `tadd-proto`: `Osc52ClipDto`, `Frame.osc52`/`frame.osc52_seq` (`#[serde(default)]`) + populate; 2 теста.
* `tadterm`: `osc52.rs` — свой base64-декодер, дедуп по `osc52_seq` на панель, применение ТОЛЬКО при
  `TADD_OSC52=1` (пустые байты = очистка, ошибки → баннер, выключено — тишина). Догфуд-фиксы:
  scroll view перечитывает `snapshot(scrollback=true)` при смене геометрии панели (offset клампится,
  выделение сбрасывается, view остаётся открыт); фильтр `/` в журнале блоков (`Ctrl+B g`) по подстроке
  `cmd`/`id` (Esc в фильтре чистит, Enter как раньше); `layout::ensure_pane_visible` — после split/cплита
  камера центрируется на новом пейне (при zoom ≥ 0.6; overview не трогается; local `Ctrl+B n/d`).
  7 новых unit-тестов (`tadterm` 131).
* Скрипты: `scripts/smoke_s8.sh` (`SMOKE_S8 OK` — 3 OSC 52 set'а через `frame.osc52/osc52_seq`:
  `SGVsbG8=` → `V29ybGQ=` → очистка, регресс smoke_s7), `scripts/e2e_s8.sh` (`E2E_S8 OK`: OSC 52
  on `1|T1NDNTI=` → буфер `OSC52`, off → буфер остался `OSC52`; refresh scroll view при `pane-resize`;
  фильтр блоков; pane 1 в кадре после `Ctrl+B n`; регресс s2..s7), `scripts/dogfood_s8.sh`
  (`DOGFOOD_S8 OK`, 35 с, 16 скриншотов), `shots/s8-*.png` (32 шт.).
* Доки: `docs/S8.md`, `docs/DOGFOOD.md` (раздел S8), `docs/PARITY.md` (OSC 52 — opt-in ⚠️).
* Всего 317 тестов (vt 116, tadd 14, proto 5, tadterm 139, mcp 43); `SMOKE_S8 OK`, `E2E_S8 OK`,
  `DOGFOOD_S8 OK`, `SMOKE_S7 OK`, `MCP TEST OK`.

## 0.8.0 — S7: mouse reporting в приложения, kitty bit2, VT-паритет раунд 3

* `tadd-vt`: RIS (`reset()`) чистит `title`, `icon_title`, `cwd`; хвостовой пустой SGR-параметр
  игнорируется (`csi_empty` в CSI-парсере); DECAWM `?7l/?7h` не сбрасывает `wrap_pending`;
  REP clamp выровнен по `pkg/vt` (`cap=2*rows*cols`, уменьшение шагами cols); DA1 `?62;22c`,
  DA2 `>1;10;0c`; тесты на всё + `mouse_mode` в `Frame` (bits 1000/1002/1003/1006). 5 новых тестов
  `vt_tests`, 2 proto-теста.
* `tadterm`: **mouse reporting** (`mouse.rs`) — при `Frame.mouse_mode != 0` фокусной панели клики,
  отпускания, колесо и (1002/1003) drag уходят в PTY: SGR (1006) `CSI < Cb;Cx;Cy M/m`, legacy X10
  `CSI M Cb+32 Cx+32 Cy+32` (кламп 223), координаты 1-based в клетках панели, модификаторы
  4/8/16, motion +32, wheel 64/65; `Shift`/`Alt`+drag — локальное выделение и `y`-копия;
  при `mouse_mode==0` поведение S5 без изменений. **Kitty bit2** (report alternate keys):
  Shift на ASCII-букве → `CSI base:shifted;mods u`. 10 новых unit-тестов (`tadterm` 123).
* Скрипты: `scripts/smoke_s7.sh` (`SMOKE_S7 OK`), `scripts/e2e_s7.sh` (`E2E_S7 OK`: SGR-клик
  `^[[<0;3;3M`/`m` и колесо `^[[<64;3;3M` в `cat -v`, Shift+drag→`y`=`MOUSE-TXT` без утечки
  mouse-репорта, выключение режима, регресс s2..s6), `shots/s7-*.png`.
* Доки: `docs/S7.md`, `docs/PARITY.md` (mouse reporting ✅, kitty bit2 ✅), README EN/RU.
* Всего 299 тестов (vt 108, tadd 14, proto 3, tadterm 131, mcp 43); `SMOKE_S7 OK`, `E2E_S7 OK`,
  `SMOKE_S6 OK`, `MCP TEST OK`.

## 0.7.0 — S6: reflow при ресайзе, базовый IME, fuzz, бюджеты, догфуд

* `tadd-vt`: **reflow в `Screen::resize`** — флаги продолжения строк (`line_cont` / `scrollback_cont`),
  склейка логических строк (включая цепочку из скроллбэка), повторная развёртка под новую ширину
  без разрыва широких символов, перенос `Cell` (fg/bg/attrs) и id OSC 8 вместе с клетками, пересчёт
  курсора по логической позиции, уход/подъём строк в скроллбэк при смене rows; alt-экран — как
  раньше (clip/pad, сброс); аксессоры `line_continuation()`/`scrollback_continuation()`;
  исправлен pre-existing underflow в `delete_lines`. 15 тестов `reflow_tests.rs`.
* `tadd-vt`: детерминированный fuzz-корпус `tests/fuzz_s6.rs` (xorshift-сиды; 200 000 случайных
  байт чанками 1–17 + 4000 валидных последовательностей + tiny-экраны; инварианты; ~0.45 с в debug);
  `tests/perf_reflow.rs`.
* `tadterm`: **базовый IME** — `window.set_ime_allowed(true)`, `Ime::Commit(text)` → байты в
  фокусную панель (`input` RPC; в открытом поиске — в запрос), `Ime::Preedit` → строка/HUD-бейдж
  `IME` без вставки в PTY; чистая машина `ime.rs` (6 юнит-тестов). Сброс live-selection и
  scroll-view selection при изменении геометрии панели/окна/камеры (`geometry_changes`).
* Скрипты: `scripts/budget_s6.sh` (`BUDGETS OK`: frame 200×60 = 0.85 мс, damage строки = 0.38 мс,
  canvas 1200×800 = 0.92 мс, reflow 641 строки = 4.0 мс, память экрана+скроллбэка ≈ 2.2 MiB),
  `scripts/smoke_s6.sh` (`SMOKE_S6 OK`), `scripts/e2e_s6.sh` (`E2E_S6 OK`), `scripts/dogfood_s6.sh`
  (`DOGFOOD OK`, 13-шаговый «рабочий день», 20 скриншотов), `shots/s6-*.png`.
* Доки: `docs/S6.md`, `docs/DOGFOOD.md` (тайминги и 10 честных шероховатостей), `docs/PERF-TADD.md`
  (раздел S6), `docs/PARITY.md` (reflow ✅ primary, IME ⚠️ базово).
* Всего 283 теста (vt 104, tadd 14, proto 1, tadterm 121, mcp 43); `SMOKE_S6 OK`, `E2E_S6 OK`,
  `DOGFOOD OK`, `BUDGETS OK`, `SMOKE_S5 OK`, `MCP TEST OK`.

## 0.6.0 — S5: ссылки, синхронный кадр, выделение живьём

* `tadd` (демон): mode 2026 (synchronized output) — пока `sync_output()` активен, событие `frame`
  панели не публикуется (seq не растёт); после снятия — ровно один актуальный кадр; `snapshot`/
  `attach` всегда актуальны; poll-таймаут 20 мс без busy-spin; тест `crates/tadd/tests/s5_sync.rs`.
* `taddctl links [--pane N] [--json]` — список `row col len uri` из кадра.
* `tadd-mcp`: `tadd_snapshot` получил параметр `links` (bool, default false) — секция `--- links ---`;
  инструментов по-прежнему 15, `test_mcp.sh` проверяет 14 ответов.
* `tadd-vt` / `tadd-proto`: `HyperlinkSpan` + `Screen::hyperlink_spans()`, `Frame.links` (`LinkSpan
  {row,col,len,uri}`); **паритет по итогам sanguis-2**: `SGR 4:x` маппится 1..5 → стили 0..4
  (single..dashed), `SGR 21` — double underline (а не сброс bold), DEC 1048 save/restore курсора,
  DECOM (`?6`) — CUP/VPA от scroll-региона, OSC 1 — только icon title (`icon_title()`), `38/48`
  клампятся к 255 и невалидный introducer не съедает следующий SGR, HTS (`ESC H`) и TBC (`CSI 0/3 g`)
  с таб-стопами, BCE — стирание заливает текущий фон (`erased_cell()`). 21 кейс sanguis перешёл в PASS.
* `tadterm`: кликабельные OSC 8 (подчёркивание + hover-подсветка; клик без drag запускает
  `TADD_OPEN_CMD` или `xdg-open` с URI одним аргументом, без shell, не блокируя UI; ошибка spawn —
  баннер); drag-выделение на живом экране (прямоугольник клеток, tint-подсветка, `y`/`Ctrl+Shift+C`
  копируют из текущего кадра, `Esc`/клик вне/смена фокуса/закрытие панели сбрасывают); новые
  `links.rs`, `LiveSelection`; 104 unit-теста.
* Скрипты: `scripts/smoke_s5.sh` (`SMOKE_S5 OK`), `scripts/fake_open.sh`, `scripts/e2e_s5.sh`
  (`E2E_S5 OK` — клик по ссылке → лог fake opener, drag+LIVE-COPY → xclip, регресс s2/s3/s4),
  скриншоты `shots/s5-*.png`; `docs/S5.md`; обновлены `docs/PARITY.md`, `scripts/test_mcp.sh`.
* Всего 255 тестов (vt 85, tadd 14, proto 1, tadterm 112, mcp 43); `SMOKE_S5 OK`, `E2E_S5 OK`,
  `SMOKE_S4 OK`, `MCP TEST OK`.

## 0.5.0 — S4: паритет ввода/вывода и скорость

* `tadd-vt`: SGR `4:x` (single/double/curly/dotted/dashed, биты 10–12 `attrs`), `24` чистит стиль,
  `9/29` strike; DECSCUSR `CSI Ps SP q` → `cursor_shape` (0..6, сброс по RIS/DECSTR);
  kitty keyboard protocol (`CSI > flags u` push, `CSI < N u` pop, `CSI = flags ; mode u`,
  `CSI ? u` query → `CSI ? flags u` в ответ); OSC 8 hyperlinks (id-таблица, `hyperlink_at(row,col)`,
  перенос при скролле/вставке/удалении/alt-screen; OSC 52 по-прежнему игнорируется); ANSI insert
  mode (IRM, режим 4); **исправлены три отклонения от xterm**: `ED 3` (`CSI 3J`) чистит только
  scrollback (не экран), режимы 47/1047 не сохраняют/восстанавливают курсор (только 1049),
  `ICH` сдвигает широкую пару целиком; replay-корпус `tests/corpus/*.vt` (5 файлов) + `TADD_BLESS`.
* `tadd-proto` v4 (аддитивно): `Frame.cursor_shape: u8`, `Frame.kitty_flags: u16` (`#[serde(default)]`).
* `tadterm`: отрисовка стилей подчёркивания 0–4 и strike; формы курсора block/underline/bar с
  миганием (530 мс) для кодов 0/1/3/5; kitty keyboard в `keys.rs` (`encode_key_ex`: bit0
  disambiguate, bit1 press/repeat/release, bit3 all-keys; flags=0 — прежние байты); выделение мышью
  в scroll view (абсолютные координаты снапшота) + `y`/`Ctrl+Shift+C` → `xclip`/`xsel`/`wl-copy`
  (баннер с подсказкой, если буферного инструмента нет); **скорость**: row-damage `RenderTarget`
  (FNV-хэш строк, перерисовка только изменившихся строк и старой/новой строки курсора),
  переиспользование буфера пикселей (без malloc 3.84 МБ/кадр), троттлинг overview 150 мс.
* Замеры (`docs/PERF-TADD.md`, release): кадр 200×60 — 5.57 → 4.87–5.27 мс; damage одной клетки —
  0.11–0.13 мс (~40×); debug: Frame 200×60 = 800 µs, JSON 11.3 мс (375 КБ), `send-line→snapshot`
  медиана 40.2 мс; живая задержка `send-line→wait` медиана 39.9 мс.
* Скрипты: `scripts/smoke_s4.sh` (`SMOKE_S4 OK`), `scripts/vttest_corpus.sh`
  (`VTTEST_CORPUS OK` — сборка vttest 20251205 в кэше + 4 сценария через живой демон + replay),
  `scripts/e2e_s4.sh` (`E2E_S4 OK`), `scripts/perf_latency.sh`, `scripts/perf_daemon.sh`;
  `docs/PARITY.md` (матрица kitty/wezterm/ghostty/tmux vs tadd), `docs/S4.md`,
  `crates/tadd/tests/perf_daemon.rs` (`#[ignore]`), `crates/tadd-proto/tests/perf_frame.rs`,
  `crates/tadterm/tests/perf_render.rs`.
* Всего 243 теста (vt 82, tadd 13, proto 1, tadterm 105, mcp 42); `SMOKE_S4 OK`, `E2E_S4 OK`,
  `SMOKE_S3 OK`, `MCP TEST OK`, `SMOKE_S2 OK`.

## 0.4.0 — S3: журнал блоков команд (OSC 133) + Explain / Fix / Rerun

* `tadd-vt`: события OSC 133 (`Osc133 { kind, payload }`, `Screen::take_osc133()`): A/B/C/D;exit/P,
  `B;cmd=...`, payload с `;`; `last_osc133()` сохранён; 5 тестов.
* `tadd`: журнал блоков команд в памяти (ring 200/панель, id `p<pane>-b<n>`): обработка маркеров
  побайтово (снимок C, дельта на D), буфер ввода (`input`: печать/DEL/Enter/ESC-фильтр/Ctrl+C/U),
  закрытие running-блока на A/exit/close, вывод блока (кап 500 строк / 200 КБ), cwd из OSC 7;
  методы `blocks.list` (новые первыми, limit 50/500, `total`) и `block.get` (`no such block`);
  персист S2 не затронут; 5 unit-тестов.
* `taddctl`: `blocks [--pane N] [--limit N] [--json]`, `block <id> [--json]`.
* `tadd-mcp`: инструменты `tadd_blocks` и `tadd_block` (15 инструментов), README и `test_mcp.sh`
  обновлены, 42 теста.
* `tadterm`: оверлей журнала блоков (`Ctrl+B g`), карточка блока (`Enter`, cmd/exit/длительность/
  cwd/вывод), действия `r` (rerun), `e` (explain) и `f` (fix) через внешний провайдер `TADD_AI_CMD`
  (`sh -c`, prompt в stdin, ответ в stdout, таймаут 60 с, фоновый поток, «thinking…», ошибки
  баннером); `f` + `Enter` выполняет первую непустую строку ответа в панели; без `TADD_AI_CMD` —
  оверлей-подсказка; темы calm/rig; 89 тестов (+18).
* `tadd-proto` v4: `BlockInfo`, `BlockDetail`, `BlocksParams`, `BlocksResult`, `BlockGetParams`.
* `shell/`: интеграция OSC 133 для fish (`tadd.fish`, не дублирует native `mark-prompt` fish 4.9+),
  bash (`tadd.bash`) и zsh (`tadd.zsh`).
* Скрипты: `scripts/fake_ai.sh` (детерминированный AI-провайдер), `scripts/smoke_s3.sh`,
  `scripts/e2e_s3.sh`; скриншоты `shots/s3-*.png`.
* Всего 219 тестов; `SMOKE_S3 OK`, `E2E_S3 OK`, `MCP TEST OK`, `SMOKE OK`, `SMOKE_S2 OK`, `E2E_S2 OK`.

## 0.3.0 — S2: сессии tmux на максималках + MCP

* `tadd`: broadcast-ввод (`broadcast.set`, fanout `input` на панели списка), `search` по
  `scrollback ++ screen` всех панелей (limit/total/флаг scrollback), рецепты
  `recipe.apply`, undo close `pane.undelete` (последние 8 снимков, переживают рестарт),
  холодный рестарт со скроллбэком через `<state>.screens.json` + `Screen::restore_lines`,
  `attach` досылает начальные `frame` всех панелей, фикс гонки reader-потоков при
  переиспользовании id панели.
* `taddctl`: `broadcast set/clear`, `search`, `up FILE.toml`, `undelete`.
* `tadterm`: scroll view (`Ctrl+B [`, снапшот скроллбэка, `j/k`/PageUp/PageDown/`g/G`/`q`,
  `[SCROLL top/total]`, highlight), поиск (`Ctrl+B /`: ввод, список, прыжок с подсветкой),
  broadcast кластера (`Ctrl+B s`) с бейджами `SYNC` и HUD `sync N`, закладки (`b`/`B`),
  undelete (`u`), обновлённый help; `copyview.rs` + 22 новых теста.
* `tadd-mcp` (новый крейт): stdio MCP-сервер (JSON-RPC 2.0) с 13 инструментами для
  AI-агентов (world/snapshot/run/send_keys/pane_new/split/focus/close/resize/search/
  broadcast/undelete/list_sessions), README, 40 тестов, `scripts/test_mcp.sh`.
* `tadd-vt`: `Screen::restore_lines` (холодный рестарт экрана), 2 теста.
* `tadd-proto` v3: `World.broadcast`, `BroadcastSetParams`, `SearchParams/SearchMatch/
  SearchResult`, `Recipe/RecipePane/RecipeApplyParams`, `PaneUndeleteParams`.
* Скрипты: `scripts/smoke_s2.sh`, `scripts/e2e_s2.sh`, `recipes/{dev,debug}.toml`;
  всего 189 тестов; скриншоты `shots/s2-*.png`.

## 0.2.0 — S1: бесконечный холст

* `tadd-proto` v2: `World`/`PaneInfo`/`Camera`/`Bookmark`/`Stats`, события `layout`, `stats`,
  `frame` (с `pane`), `exit`, `bell`; `pane.*`, `world.get`, `camera.set`, `bookmark.*`, `split`.
* `tadd`: мир панелей (несколько PTY на сессию, геометрия в клетках, зазор 1 при split),
  `pane.new/set_geometry/move/close/focus`, attention (BEL/exit), статистика CPU/RAM (~2 Гц,
  per-pane по дереву процессов), персист мира `--state world.json` (восстановление геометрии,
  камеры, фокуса, закладок; процессы перезапускаются), `attach` больше не ресайзит панель.
* `taddctl`: `--pane`, `world`, `panes`, `pane-new`, `split`, `pane-move`, `pane-resize`,
  `pane-close`, `focus`, `camera`, `bookmark add/remove`, `stats`.
* `tadterm`: клиент холста (события frame/layout/stats/exit/bell), CPU-рендер бесконечного
  полотна с камерой/зумом (непрерывный, кэш глифов по px-размеру), заголовки панелей, рамки
  статусов, overview-миниатюры (zoom < 0.6), кластеры, миникарта, HUD-виталы, help-оверлей,
  префикс `Ctrl+B` (split/close/focus/present/fit/zoom/help), `F1`/`F2`, мышь (клик-фокус,
  drag move/resize/pan, колесо, Ctrl+колесо, миникарта, double-click fit), debounce
  `camera.set`, темы `calm`/`rig`; headless `--demo-shot`/`--shot` 1200×800 PPM.
* Интеграция: канвас сдвинут под HUD с резервом строки заголовка (панели `y=0` больше не
  теряют заголовок); `scripts/smoke_s1.sh`, `scripts/e2e_s1.sh`; 120 тестов.

## 0.1.0 — S0: ядро + окно

* создан workspace: `tadd-vt`, `tadd-proto`, `tadd`, `taddctl`, `tadterm`;
* `tadd-proto`: JSON-RPC по Unix-сокету, Frame/Snapshot, события `frame`/`exit`/`bell`;
* `tadd-vt`: VT-парсер и экран (S0);
* `tadd`: демон PTY-сессий (S0);
* `taddctl`: CLI (S0);
* `tadterm`: окно и CPU-рендер (S0).
