# tadd — терминал как бесконечный холст сессий

**Рабочее имя.** Терминал-демон сессий (PTY + VT-экран + мир панелей), вьюпорт-холст с
бесконечным 2D-полотном, tmux-мышцы через префикс `Ctrl+B`, MCP-сервер для AI-агентов.
Концепт — [`docs/CONCEPT.md`](docs/CONCEPT.md), срезы [`docs/S0.md`](docs/S0.md),
[`docs/S1.md`](docs/S1.md), [`docs/S2.md`](docs/S2.md).

Статус: **S0 + S1 + S2 работают** — проверено запуском: fish/bash, vim, htop; живое окно X11
с холстом панелей, камерой/зумом, overview, кластерами, миникартой, HUD; мышь, префикс
`Ctrl+B`; scroll view, поиск с прыжком, broadcast-ввод, закладки, undelete, рецепты,
холодный рестарт со скроллбэком; MCP-сервер `tadd-mcp` (13 инструментов).

## Из чего состоит

| Крейт | Что | Состояние |
|---|---|---|
| `crates/tadd-vt` | VT-парсер (VT500 state machine) + экран `Screen`: SGR/256/truecolor, alt-screen, scroll regions, UTF-8, wide chars, OSC, DA/DSR, `restore_lines` (холодный рестарт) | 70 тестов |
| `crates/tadd-proto` | JSON-RPC v3 по Unix-сокету: Frame/Snapshot/World/Camera/Stats/Recipe, события `frame`/`layout`/`stats`/`exit`/`bell` | контракт |
| `crates/tadd` | Демон: мир панелей (PTY + геометрия), broadcast-фанаут, `search` по scrollback+экрану, рецепты `recipe.apply`, `pane.undelete`, attention, статистика CPU/RAM, персист мира (`world.json` + `<state>.screens.json`) | 8 интеграционных тестов |
| `crates/taddctl` | CLI: `list`, `snapshot`, `send`, `send-line`, `wait`, `resize`, `signal`, `kill`, `world`, `panes`, `pane-new`, `split`, `pane-move`, `pane-resize`, `pane-close`, `focus`, `camera`, `bookmark`, `stats`, `broadcast`, `search`, `up FILE.toml`, `undelete` | — |
| `crates/tadterm` | Окно-холст: winit 30 + softbuffer + ab_glyph, CPU-рендер (zoom-масштаб шрифта), заголовки/рамки/фокус, overview < 0.6, кластеры, миникарта, HUD, `Ctrl+B`-префикс, мышь, scroll view (`[`), поиск (`/`), sync (`s`), закладки (`b`/`B`), undelete (`u`), темы `calm`/`rig` | 71 тест |
| `crates/tadd-mcp` | MCP-сервер (stdio, JSON-RPC 2.0): 13 инструментов — world/snapshot/run/send_keys/pane_new/split/focus/close/resize/search/broadcast/undelete/list_sessions | 40 тестов |

## Проверено запуском

* `cargo test --workspace` — **189 тестов, 0 failed**, сборка без предупреждений;
* `bash scripts/smoke_s0.sh` — `SMOKE OK`; `smoke_apps.sh` — `APPS OK` (fish/vim/htop);
* `bash scripts/smoke_s1.sh` — `SMOKE_S1 OK` (split/геометрия/stty size/attention/exit/
  stats/персист);
* `bash scripts/smoke_s2.sh` — `SMOKE_S2 OK`: broadcast-фанаут, search (scrollback/screen/
  limit/total), `up recipes/dev.toml`, холодный рестарт с восстановленным скроллбэком
  (`<state>.screens.json`), undelete, ошибки → `ok:false`;
* `bash scripts/e2e_s1.sh` — `E2E_S1 OK` (холст, префикс, сплит, fit/overview, колесо);
  вживую мышью: drag заголовка (move `(0,0)→(5,3)`), drag угла (resize `40×10→43×12`);
* `bash scripts/e2e_s2.sh` — `E2E_S2 OK`: scroll view (`Ctrl+B [` → `[SCROLL 1/41]`, клавиши
  не утекают в PTY), поиск (`Ctrl+B /` → `SEARCH: SB-37` → `matches 1 / total 1` → прыжок),
  broadcast (`Ctrl+B s` кластера → `BR-42` в обеих панелях → off), закладки (`b`/`B`
  возвращает камеру), undelete (`x`/`u` возвращает pane 0 с тем же id); скриншоты
  `shots/s2-*.png`;
* `bash scripts/test_mcp.sh` — `MCP TEST OK`: реальный демон + `tadd-mcp` через stdin
  (initialize, tools/list, tadd_world, tadd_run `HELLO-42`, snapshot, search, split).

## Быстрый старт

```bash
cargo build --workspace
export TADD_SOCK=/tmp/tadd.sock
target/debug/tadd --shell /bin/fish --cols 90 --rows 24 --state /tmp/tadd-world.json &
target/debug/taddctl world                    # панели, камера, фокус
target/debug/taddctl split --dir right        # новая панель справа
target/debug/taddctl send-line --pane 1 'clear; htop'
target/debug/taddctl search HELLO             # поиск по выводам всех панелей
target/debug/taddctl up recipes/dev.toml      # рецепт мира
target/debug/tadterm --session main           # окно-холст (X11)
```

Клавиши в `tadterm`: `Ctrl+B` — префикс: `n`/`|` split right, `d`/`-` split down, `x`
закрыть, `h/j/k/l`/стрелки — фокус, `Tab`/`o` — следующая, `z` — present, `c` — центрировать,
`m` — fit all, `0` — zoom 100%, `Space` — шаг зума, `[` — scroll view, `/` — поиск,
`s` — broadcast кластера, `b` — закладка `bN`, `B` — к следующей закладке, `u` — undelete,
`?` — помощь. `F1` fit all, `F2` present. Мышь: клик — фокус, drag заголовка — перенос,
drag правого/нижнего края/угла — ресайз, drag пустого — пан, колесо — пан (Shift — по X),
Ctrl+колесо — зум к курсору, клик по миникарте — прыжок камеры, double-click по пустому —
fit all. В scroll view: `j/k`, PageUp/PageDown, `g/G`, `q`/Esc/Enter. Темы: `--theme calm`
(дефолт) и `--theme rig`.

## MCP для агентов

`target/debug/tadd-mcp` — stdio MCP-сервер; подключается к демону через `--socket`/`$TADD_SOCK`:

```json
{ "mcpServers": { "tadd": { "command": "/path/to/tadd-mcp", "env": { "TADD_SOCK": "/tmp/tadd.sock" } } } }
```

Инструменты: `tadd_world`, `tadd_snapshot`, `tadd_run`, `tadd_send_keys`, `tadd_pane_new`,
`tadd_split`, `tadd_focus`, `tadd_pane_close`, `tadd_pane_resize`, `tadd_search`,
`tadd_broadcast`, `tadd_undelete`, `tadd_list_sessions` — см.
[`crates/tadd-mcp/README.md`](crates/tadd-mcp/README.md).

## Проверка

```bash
cargo test --workspace
bash scripts/smoke_s0.sh && bash scripts/smoke_apps.sh && bash scripts/smoke_s1.sh && bash scripts/smoke_s2.sh
bash scripts/e2e_s1.sh && bash scripts/e2e_s2.sh   # DISPLAY=:0 + xdotool + import
bash scripts/test_mcp.sh
```

## Честные границы

См. [`LIMITATIONS.md`](LIMITATIONS.md).

## Провенанс

Вырос из дайджеста «Музея потерянных идей» (`lost-tech-museum`, `data/lost-ideas-1980s-2000s.json`,
записи `beos`, `winfs`, `xanadu`) и из `zui-tad-shell` (BTRON-модель RO/VO, `tad-core`, `phosphor`).
Терминал как объект, который можно разместить на холсте сколько угодно раз, — это TAD/RO-VO
BTRON (запись `xanadu`) плюс живой запрос BeOS (`beos`) и локальный граф WinFS (`winfs`).

## Лицензия

MIT.
