# tadd — терминал как бесконечный холст сессий

**Рабочее имя.** Терминал, который помнит, что произошло: демон сессий (PTY + VT-экран +
журнал), клиент-вьюпорт, бесконечный холст панелей и машиночитаемое состояние для AI-агентов.
Концепт — [`docs/CONCEPT.md`](docs/CONCEPT.md), срез S0 — [`docs/S0.md`](docs/S0.md).

Статус: **S0 (ядро + окно) работает** — проверено запуском: fish/bash, vim, htop, ввод с
клавиатуры через реальное окно X11, скриншоты (`shots/`).

## Из чего состоит

| Крейт | Что | Состояние |
|---|---|---|
| `crates/tadd-vt` | VT-парсер (state machine VT500) + экран `Screen` (клетки, SGR/256/truecolor, alt-screen, scroll regions, UTF-8, wide chars, OSC, DA/DSR) | готово, 68 тестов |
| `crates/tadd-proto` | Типы провода JSON-RPC (Frame, Snapshot, запросы/ответы/события) | готово |
| `crates/tadd` | Демон `tadd`: PTY-сессии, VT-экран, Unix-сокет, события `frame`/`exit`/`bell` | готово, интеграционный тест |
| `crates/taddctl` | CLI-клиент: `list/new/snapshot/send/send-line/wait/resize/signal/kill/ping` | готово |
| `crates/tadterm` | Окно терминала: `winit` + `softbuffer` + `ab_glyph`, CPU-рендер, ввод с клавиатуры | готово, 30 тестов |

## Проверено запуском

* `cargo test --workspace` — **99 тестов, 0 failed** (68 VT + 26 tadterm lib + 4 tadterm
  integration + 1 демон), сборка без предупреждений;
* `bash scripts/smoke_s0.sh` — `SMOKE OK`: даемон, echo, scrollback, resize, signal, kill
  (bash);
* `bash scripts/smoke_apps.sh` — `APPS OK`: fish 4.9.3, `vim -u NONE` (alt-screen, title,
  выход `:q!`), `htop` (CPU-бары, задачи, load average, выход `q`);
* `bash scripts/e2e_shot.sh` — `E2E OK`: живое окно `tadterm` на `DISPLAY=:0` (темы calm и
  rig), ввод с клавиатуры через xdotool/XTEST (`echo WIN-(math 40+2)` → `WIN-42`),
  resize окна → сессия `120x37`, скриншоты `shots/s0-live-calm.png`, `shots/s0-live-rig.png`,
  headless-рендер экрана `tadterm --shot` → `shots/e2e-shot.png`.

## Быстрый старт (после сборки)

```bash
cargo build --workspace
export TADD_SOCK=/tmp/tadd.sock
target/debug/tadd &                     # демон, сессия main = $SHELL
target/debug/taddctl snapshot           # текст экрана
target/debug/taddctl send-line 'echo MARKER-$((6*7))'
target/debug/taddctl wait --contains MARKER-42 --timeout 5000
target/debug/tadterm --session main     # окно (X11/Wayland)
```

## Проверка

```bash
cargo test --workspace
bash scripts/smoke_s0.sh
```

## Провенанс

Вырос из дайджеста «Музея потерянных идей» (`lost-tech-museum`, `data/lost-ideas-1980s-2000s.json`,
записи `beos`, `winfs`, `xanadu`) и из `zui-tad-shell` (BTRON-модель RO/VO, `tad-core`, `phosphor`).
Терминал как объект, который можно разместить на холсте сколько угодно раз, — это TAD/RO-VO
BTRON (запись `xanadu`) плюс живой запрос BeOS (`beos`) и локальный граф WinFS (`winfs`).

## Лицензия

MIT.
