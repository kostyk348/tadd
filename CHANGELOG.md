# CHANGELOG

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
