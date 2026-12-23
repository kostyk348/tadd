# tadd — терминал как бесконечный холст сессий

**Рабочее имя.** Терминал-демон сессий (PTY + VT-экран + мир панелей), вьюпорт-холст с
бесконечным 2D-полотном, tmux-мышцы через префикс `Ctrl+B`, машиночитаемое состояние для
AI-агентов. Концепт — [`docs/CONCEPT.md`](docs/CONCEPT.md), срезы
[`docs/S0.md`](docs/S0.md) и [`docs/S1.md`](docs/S1.md).

Статус: **S0 + S1 работают** — проверено запуском: fish/bash, vim, htop; живое окно X11 с
холстом из 5 панелей, камерой/зумом, overview-миниатюрами, кластерами, миникартой и HUD;
мышь (drag панели/ресайз/пан/зум), префикс `Ctrl+B`, ввод в фокусную панель; персист мира.

## Из чего состоит

| Крейт | Что | Состояние |
|---|---|---|
| `crates/tadd-vt` | VT-парсер (state machine VT500) + экран `Screen`: SGR/256/truecolor, alt-screen, scroll regions, UTF-8, wide chars, OSC (title/cwd/133), DA/DSR | 68 тестов |
| `crates/tadd-proto` | JSON-RPC v2 по Unix-сокету: Frame/Snapshot/World/Camera/Stats, запросы/события `frame`/`layout`/`stats`/`exit`/`bell` | контракт |
| `crates/tadd` | Демон: мир панелей (несколько PTY с геометрией в клетках), камера/фокус/закладки/attention, статистика CPU/RAM (~2 Гц), персист мира `--state world.json` | 3 интеграционных теста + скрипты |
| `crates/taddctl` | CLI: `list`, `snapshot`, `send`, `send-line`, `wait`, `resize`, `signal`, `kill` (с `--pane`) + `world`, `panes`, `pane-new`, `split`, `pane-move`, `pane-resize`, `pane-close`, `focus`, `camera`, `bookmark`, `stats` | — |
| `crates/tadterm` | Окно-холст: `winit` 0.30 + `softbuffer` + `ab_glyph`, CPU-рендер (zoom-масштаб шрифта), заголовки/рамки/фокус, overview при zoom < 0.6, кластеры, миникарта, HUD-виталы, префикс `Ctrl+B`, мышь, темы `calm`/`rig` | 44 + 5 тестов |

## Проверено запуском

* `cargo test --workspace` — **120 тестов, 0 failed**, сборка без предупреждений;
* `bash scripts/smoke_s0.sh` — `SMOKE OK` (bash, echo, scrollback, resize, signal, kill);
* `bash scripts/smoke_apps.sh` — `APPS OK` (fish 4.9.3, `vim -u NONE`, `htop`);
* `bash scripts/smoke_s1.sh` — `SMOKE_S1 OK`: split-геометрия с зазором 1, `pane-resize` →
  `stty size` в панели, BEL → attention, `--argv '/bin/sh -c exit 7'` → exit_code=7,
  camera/bookmarks, stats (per-pane cpu_pct 100% под `yes`), персист через SIGTERM+рестарт
  (`before == after`), ошибки → `ok:false`;
* `bash scripts/e2e_s1.sh` — `E2E_S1 OK`: живое окно на `DISPLAY=:0`, префикс `Ctrl+B j`
  (фокус на панель ниже), ввод с клавиатуры через xdotool/XTEST в фокусную панель
  (`P2-42`), `Ctrl+B n` (split → новая панель `81 20 80 14`), `F1` (fit all → camera
  zoom 41% = overview), колесо (пан камеры), скриншоты `shots/s1-*.png`, headless
  `tadterm --shot` (1200×800 PPM).
* Вживую дополнительно: drag заголовка панели (move `(0,0)→(5,3)`), drag угла (resize
  `40×10→43×12`) — оба через реальные события X11.

## Быстрый старт

```bash
cargo build --workspace
export TADD_SOCK=/tmp/tadd.sock
target/debug/tadd --shell /bin/fish --cols 90 --rows 24 --state /tmp/tadd-world.json &
target/debug/taddctl world                    # панели, камера, фокус
target/debug/taddctl split --dir right        # новая панель справа
target/debug/taddctl split --near 0 --dir down
target/debug/taddctl send-line --pane 1 'clear; htop'
target/debug/taddctl snapshot --pane 0        # текст экрана панели
target/debug/tadterm --session main           # окно-холст (X11/Wayland)
```

Клавиши в `tadterm`: `Ctrl+B` — префикс (`n`/`|` split right, `d`/`-` split down, `x`
закрыть, `h/j/k/l`/стрелки — фокус, `Tab`/`o` — следующая, `z` — present, `c` — центрировать,
`m` — fit all, `0` — zoom 100%, `Space` — шаг зума, `?` — помощь). `F1` fit all, `F2`
present. Мышь: клик — фокус, drag заголовка — перенос, drag правого/нижнего края/угла —
ресайз, drag пустого — пан, колесо — пан (Shift — по X), Ctrl+колесо — зум к курсору,
клик по миникарте — прыжок камеры, double-click по пустому — fit all. Темы: `--theme calm`
(дефолт) и `--theme rig`.

## Проверка

```bash
cargo test --workspace
bash scripts/smoke_s0.sh && bash scripts/smoke_apps.sh && bash scripts/smoke_s1.sh
bash scripts/e2e_s1.sh        # нужно DISPLAY=:0 + xdotool + import (X11)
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
