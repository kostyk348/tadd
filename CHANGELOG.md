# CHANGELOG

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
