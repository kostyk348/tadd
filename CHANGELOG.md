# CHANGELOG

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
