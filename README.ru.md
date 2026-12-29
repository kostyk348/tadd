<div align="center">

<img src="docs/banner.svg" alt="tadd — терминал как бесконечный холст сессий" width="100%">

# tadd

**Демон-терминал и клиент-холст: панели живут на 2D-мире, сессии — как tmux на максималках, а AI-агенты управляют всем через MCP.**

[![tests](https://img.shields.io/badge/%D1%82%D0%B5%D1%81%D1%82%D1%8B-317%20passing-brightgreen)](#%D0%BF%D1%80%D0%BE%D0%B2%D0%B5%D1%80%D0%B5%D0%BD%D0%BE-%D0%B7%D0%B0%D0%BF%D1%83%D1%81%D0%BA%D0%BE%D0%BC)
[![version](https://img.shields.io/badge/%D0%B2%D0%B5%D1%80%D1%81%D0%B8%D1%8F-0.9.0-orange)](CHANGELOG.md)
[![License: MITPA-1.3](https://img.shields.io/badge/license-MITPA--1.3-red.svg)](LICENSE)
[![rust](https://img.shields.io/badge/rust-stable-orange)](Cargo.toml)
[![platform](https://img.shields.io/badge/%D0%BF%D0%BB%D0%B0%D1%82%D1%84%D0%BE%D1%80%D0%BC%D0%B0-Linux%20%C2%B7%20X11-lightgrey)](#%D1%81%D0%B1%D0%BE%D1%80%D0%BA%D0%B0-%D0%B8-%D0%B7%D0%B0%D0%BF%D1%83%D1%81%D0%BA)
[![mcp](https://img.shields.io/badge/MCP-stdio%20%C2%B7%2015%20%D0%B8%D0%BD%D1%81%D1%82%D1%80%D1%83%D0%BC%D0%B5%D0%BD%D1%82%D0%BE%D0%B2-ffb000)](#-mcp-%D0%B4%D0%BB%D1%8F-ai-%D0%B0%D0%B3%D0%B5%D0%BD%D1%82%D0%BE%D0%B2)

<br>

[English](README.md) · **Русский**

</div>

---

## Зачем tadd

Обычный терминал даёт вкладки и прокрутку. `tadd` даёт **мир**:

* **Бесконечный холст, а не вкладки.** Панели сохраняют натуральный размер сетки на бесконечном
  2D-мире; экран — это камера. Пан, зум (непрерывный, чёткий текст на любом масштабе), кластеры,
  закладки, fit-all. Ниже 60 % зума панели превращаются в **живые overview-миниатюры**; сверху —
  **миникарта** и RIG-подобный **HUD** (CPU/RAM, время кадра, часы).
* **tmux на максималках.** Демон держит мир, даже когда окно закрыто. Split, направленный фокус,
  present/zoom, **broadcast (synchronize) ввода** на кластер, **scroll view** по всему скроллбэку,
  **поиск по выводам всех панелей** с прыжком к строке, **undo close** (экран и скроллбэк
  возвращаются, шелл — новый), **рецепты** (`taddctl up dev.toml`), перестраивающие мир целиком,
  закладки и холодный рестарт, который восстанавливает мир *и* его скроллбэк.
* **Журнал команд + AI-действия.** Shell-интеграция (OSC 133, скрипты для fish/bash/zsh в
  `shell/`) превращает каждую команду в блок: строка команды, cwd, код возврата, длительность,
  вывод. `Ctrl+B g` — список блоков, `Enter` — карточка блока, `r` — перезапустить, `e` — спросить
  AI-провайдера (`TADD_AI_CMD` — любой CLI: prompt в stdin, ответ в stdout), `f` — получить
  исправление и выполнить его по `Enter`.
* **Паритет терминала и скорость.** Стили подчёркивания (`SGR 4:1..4:5`), strike, формы курсора
  DECSCUSR, протокол клавиатуры kitty (push/pop/set/query), гиперссылки OSC 8 (парсятся,
  `Screen::hyperlink_at`), ANSI insert mode; выделение мышью в scroll view и `y` — копирование в
  буфер обмена (`xclip` / `xsel` / `wl-copy`); row-damage рендер и троттлинг overview 150 мс —
  медиана задержки ввод→вывод ≈ 40 мс, кадр 200×60 — 5.0 мс целиком против **0.12 мс** на
  изменение одной клетки.
* **Кликабельные ссылки, синхронный кадр, выделение живьём (S5).** OSC 8 ссылки кликабельны — клик
  открывает URI через `TADD_OPEN_CMD` (по умолчанию `xdg-open`, никогда не через shell); mode 2026
  (synchronized output) соблюдается демоном (событий `frame` нет, пока программа не закончит
  обновление, `snapshot` при этом актуален); drag мышью выделяет клетки и на **живом** экране (`y` /
  `Ctrl+Shift+C` копирует); `taddctl links` и MCP `tadd_snapshot(links=true)` отдают гиперссылки.
  Исправления паритета, найденные дифференциальным харнессом на Blood: маппинг `SGR 4:x`, `SGR 21`
  double underline, DEC 1048 save/restore курсора, DECOM `?6`, OSC 1 icon title, кламп цветов
  `38/48`, таб-стопы HTS/TBC, BCE (стирание цветом фона).
* **Reflow, IME, fuzz и догфуд (S6).** `Screen::resize` переразбивает primary-экран — строки
  переноса склеиваются и заново разворачиваются под новую ширину (широкие символы не рвутся),
  атрибуты/цвета/ссылки едут с клетками, курсор сохраняет логическую позицию (alt-экран — клип/pad).
  Детерминированный fuzz-корпус (200 000 случайных байт чанками 1–17 + случайные resize; инварианты
  держатся), бюджетный гейт `scripts/budget_s6.sh` (кадр 200×60 — 0.85 мс, damage строки — 0.38 мс,
  канвас — 0.92 мс, reflow 641 строки — 4.0 мс), базовый IME (commit → панель, preedit → HUD;
  юнит-тесты — живого input method на этой машине нет) и сценарный догфуд-прогон «рабочий день»
  (`scripts/dogfood_s6.sh`, [`docs/DOGFOOD.md`](docs/DOGFOOD.md)).
* **Mouse reporting для приложений, полный key-parity, VT-паритет раунд 3 (S7).** Если приложение
  запросило мышь (`?1000/?1002/?1003`, `?1006` SGR), клики/отпускания/колесо/драги в его панели уходят
  в PTY (`CSI < Cb;Cx;Cy M/m` или legacy X10), а не в навигацию холста — удерживай **Shift** (или
  **Alt**) при драге, чтобы выделить текст локально, `y` копирует как обычно. Kitty keyboard **bit2**
  (report alternate keys: `CSI base:shifted;mods u`). VT-паритет: RIS чистит `title/cwd/icon_title`,
  хвостовой пустой SGR-параметр игнорируется, DECAWM сохраняет pending-wrap через `?7l/?7h`, REP clamp
  и DA1 `?62;22c` / DA2 `>1;10;0c` теперь как xterm/`pkg/vt` (ещё 7 кейсов Blood-дифференциала стали
  байт-в-байт).
* **Clipboard opt-in и правки догфуда (S8).** `OSC 52` set'ы ловятся в `tadd-vt` и едут в каждом кадре
  (`osc52`, `osc52_seq`); клиент применяет их **только при `TADD_OSC52=1`** (по умолчанию выключено —
  безопасный дефолт прежний): свой base64-декодер, дедуп по seq на панель, пустые данные чистят
  буфер, на `?`-запросы не отвечаем. Правки догфуда: scroll view перечитывает снапшот после
  `pane-resize` (offset клампится, view не закрывается), журнал блоков (`Ctrl+B g`) получил `/`
  фильтр по подстроке `cmd`/`id`, а split (`Ctrl+B n/d`) панорамирует камеру так, чтобы новый пейн
  остался в кадре.
* **AI-ready по умолчанию.** Всё состояние машиночитаемо через Unix-сокет (JSON-RPC): панели,
  геометрия, фокус, камера, broadcast-набор, снимки экранов, поиск, ожидания, **блоки команд**.
  Встроенный stdio **MCP-сервер** (`tadd-mcp`, 15 инструментов) позволяет любому агенту смотреть,
  печатать, запускать, ждать, делить панели, искать, рассылать ввод и читать историю команд в
  настоящем терминале — без скрейпинга экрана.
* **Ноль GPU, ноль облака, ноль аккаунтов.** CPU-рендер (`winit` + `softbuffer` + `ab_glyph`),
  собственный VT500-парсер, собственная модель экрана, собственный протокол. Никто никуда не звонит.

## Скриншоты

| | |
|---|---|
| ![холст](shots/s1-demo-calm.png) | ![scroll view](shots/s2-scroll-top.png) |
| **Холст** — 4 панели, живой текст, фокусная рамка, кластер, миникарта, HUD (`--theme calm`) | **Scroll view** — `Ctrl+B [` снимает скроллбэк, `[SCROLL 1/41]`, курсор скрыт |
| ![поиск](shots/s2-search.png) | ![overview](shots/s1-fit-overview.png) |
| **Поиск** — `Ctrl+B /`, `SB-37` → `matches 1 / total 1`, Enter прыгает и подсвечивает | **Overview** — `F1` / zoom < 60 %: живые миниатюры, статусы, CPU-бары |
| ![список блоков](shots/s3-blocks.png) | ![карточка блока](shots/s3-card.png) |
| **Блоки команд** — `Ctrl+B g`: панель, код возврата, длительность (`HELLO-S3`) | **Карточка блока** — `Enter`: cmd, exit, длительность, cwd, вывод, `r`/`e`/`f` |
| ![объяснение](shots/s3-ai-explain.png) | ![после фикса](shots/s3-after-fix.png) |
| **Explain** — `e`: ответ от `TADD_AI_CMD` в прокручиваемом оверлее | **Fix** — `f`, затем `Enter`: команда выполняется в панели (`AIFIX-42`) |
| ![подчёркивание](shots/s4-underline.png) | ![выделение](shots/s4-scroll-select.png) |
| **Паритет S4** — `SGR 4:3` curly / `4:2` double, strike (`9`), формы курсора | **Выделение** — drag в scroll view, `y` копирует в буфер (`xclip -o`) |
| ![наведение на ссылку](shots/s5-link-hover.png) | ![выделение живьём](shots/s5-live-select.png) |
| **Ссылки S5** — подсветка OSC 8, клик открывает `TADD_OPEN_CMD` | **Выделение живьём** — drag на живом экране, `y` копирует (`LIVE-COPY`) |
| ![reflow 80](shots/s6-reflow-80.png) | ![reflow 40](shots/s6-reflow-40.png) |
| **Reflow (S6)** — длинная перенесённая строка, 80 колонок | **Reflow** — `pane-resize` до 40 колонок: текст переразбит, ничего не потеряно (потом назад к 100) |
| ![mouse press](shots/s7-mouse-press.png) | ![shift select](shots/s7-shift-select.png) |
| **Mouse reporting (S7)** — `cat -v` показывает `^[[<0;3;3M` / `m` и `^[[<64;3;3M` из панели приложения | **Shift+drag** — локальное выделение, пока мышью владеет приложение (`y` → `MOUSE-TXT`) |
| ![osc52](shots/s8-osc52-on.png) | ![blocks filter](shots/s8-blocks-filter.png) |
| **OSC 52 opt-in (S8)** — `TADD_OSC52=1`: буфер от приложения доезжает до `xclip`; по умолчанию выкл. | **Фильтр журнала блоков** — `Ctrl+B g`, `/` сужает блоки по `cmd`/`id` |
| ![rig](shots/s1-demo-rig.png) | ![rig live](shots/s1-canvas-rig.png) |
| **`--theme rig`** — янтарный монохром + сканлайны | **Живой демон, rig** — fish, htop, ls, лог |

## Сборка и запуск

Требования: Linux, стабильный Rust, X11 или Wayland (проверено на X11). GPU не нужен, runtime-зависимостей
кроме libc нет.

```bash
git clone https://github.com/kostyk348/tadd && cd tadd
cargo build --release
# бинарники: target/release/{tadd,taddctl,tadterm,tadd-mcp}
```

```bash
export TADD_SOCK=/tmp/tadd.sock
target/release/tadd --shell /bin/fish --cols 90 --rows 24 --state /tmp/tadd-world.json &
target/release/taddctl world                  # панели, камера, фокус, broadcast
target/release/taddctl split --dir right      # новая панель справа
target/release/taddctl send-line --pane 1 'htop'
target/release/taddctl search HELLO           # поиск по скроллбэку + экранам
target/release/taddctl up recipes/dev.toml    # перестроить мир по рецепту
target/release/tadterm                        # окно-холст
```

Сокет демона по умолчанию: `$TADD_SOCK` → `$XDG_RUNTIME_DIR/tadd/tadd.sock` → `/tmp/tadd-$UID/tadd.sock`;
мир персистится рядом (`--state`, дефолт `<каталог сокета>/world.json` + `<state>.screens.json`).

## Клавиши и мышь

Префикс — **`Ctrl+B`** (как в tmux; сам префикс в шелл не уходит).

| Клавиша | Действие | Клавиша | Действие |
|---|---|---|---|
| `n` / `\|` | split вправо | `/` | оверлей поиска → прыжок к совпадению |
| `d` / `-` | split вниз | `b` / `B` | закладка `bN` / к следующей закладке |
| `x` | закрыть панель | `s` | broadcast ввода на кластер фокусной панели |
| `g` | журнал блоков (`Enter` карточка, `r`/`e`/`f`) | `[` | scroll view (снимок скроллбэка) |
| `h/j/k/l`, стрелки | направленный фокус | `u` | undelete последней закрытой панели |
| `Tab`, `o` | следующая панель | `c` | центрировать камеру на фокусной |
| `z`, `F2` | present (вписать фокусную / вернуть) | `0` | zoom 100 % |
| `m`, `F1` | fit all | `Space` | следующий шаг зума |
| `?` | help-оверлей | `Esc` | отмена префикса |

В scroll view: `j/k`, `PageUp/PageDown`, `g/G`, `q`/`Esc`/`Enter`; drag мышью выделяет клетки,
`y` (или `Ctrl+Shift+C`) копирует выделение в буфер обмена, `Esc` снимает; тот же drag работает на
живом экране (вне scroll view). Если фокусное приложение владеет мышью (`mouse_mode` != 0),
обычные клики/drag/колесо идут приложению, а локальное выделение — **Shift/Alt+drag**. В поиске: ввод,
`Backspace`, `Enter` (искать), `j/k` (выбор), `Enter` (прыжок), `Esc` (закрыть). В журнале блоков
(`Ctrl+B g`): `/` — фильтр по подстроке `cmd`/`id` (`Esc` в фильтре чистит его, `Esc` снаружи закрывает).

**Мышь:** клик по панели — фокус; drag заголовка — перенос; drag правого/нижнего края или угла —
ресайз; drag пустого — пан; колесо — пан (3 клетки), `Shift`+колесо — по горизонтали,
`Ctrl`+колесо — зум вокруг курсора; клик по миникарте — прыжок; double-click по пустому — fit all.
Темы: `--theme calm` (дефолт) и `--theme rig` (янтарный монохром + сканлайны).

## Shell-интеграция и AI-действия

Чтобы работал журнал блоков, шелл должен слать маркеры OSC 133 (prompt / команда / вывод / выход):

```bash
echo 'source /path/to/tadd/shell/tadd.fish' >> ~/.config/fish/config.fish   # или . shell/tadd.bash / tadd.zsh
```

fish 4.9+ сам шлёт часть маркеров OSC 133 (native `mark-prompt`); `shell/tadd.fish` это
распознаёт и не дублирует маркеры. Для шелла без маркеров (`/bin/sh`) блоков просто нет.

Клавиши `e` (explain) и `f` (fix) зовут **внешнего провайдера** — любую команду, которая читает
prompt из stdin и печатает ответ в stdout:

```bash
export TADD_AI_CMD='my-llm-cli'          # любой CLI; prompt в stdin, ответ в stdout (таймаут 60 с)
export TADD_AI_CMD="$PWD/scripts/fake_ai.sh"  # детерминированный демо/тестовый провайдер
```

`f` показывает ответ; `Enter` выполняет первую непустую строку в панели блока. Без `TADD_AI_CMD`
оверлей объясняет, как его задать (ничего не падает). Сам журнал доступен агентам как MCP-тулзы
`tadd_blocks` / `tadd_block` и через `taddctl blocks` / `taddctl block <id>`.

## Рецепты

`taddctl up FILE.toml` перестраивает мир сессии по рецепту — панели на заданных (или авто)
координатах, с shell/cwd/argv и опциональной командой, набираемой после спавна:

```toml
name = "dev"
[camera]
x = -0.5
y = 0.0
zoom = 1.0
[[panes]]
x = 0
y = 0
cols = 90
rows = 24
command = "ls"
[[panes]]
x = 91
y = 0
cols = 70
rows = 24
command = "htop"
```

Готовые примеры: [`recipes/dev.toml`](recipes/dev.toml), [`recipes/debug.toml`](recipes/debug.toml).

## MCP для AI-агентов

`tadd-mcp` — stdio MCP-сервер (JSON-RPC 2.0, один JSON-объект на строку), соединяющий любой
MCP-клиент с демоном:

```json
{ "mcpServers": { "tadd": { "command": "/path/to/tadd-mcp", "env": { "TADD_SOCK": "/tmp/tadd.sock" } } } }
```

| Инструмент | Что делает |
|---|---|
| `tadd_list_sessions` | таблица сессий (размер, alive, pid, панели, shell) |
| `tadd_world` | JSON мира + сводка: панели, геометрия, камера, фокус, broadcast |
| `tadd_snapshot` | текст экрана (опционально со скроллбэком) |
| `tadd_run` | напечатать команду, дождаться паттерна (или idle), вернуть `{matched, reason, text}` |
| `tadd_send_keys` | сырые байты в панель |
| `tadd_pane_new`, `tadd_split`, `tadd_pane_close`, `tadd_pane_resize`, `tadd_focus` | правка мира |
| `tadd_search` | поиск по выводам (панель/строка/признак scrollback) |
| `tadd_broadcast` | задать/снять broadcast-набор |
| `tadd_undelete` | вернуть последнюю закрытую панель |
| `tadd_blocks` | последние блоки команд сессии (`pane?`, `limit?`) |
| `tadd_block` | карточка блока: cmd, exit, длительность, cwd, вывод (`id`) |

Подробнее — [`crates/tadd-mcp/README.md`](crates/tadd-mcp/README.md).

## Архитектура

```
                 +-------------------------- tadd (демон) ----------------------------+
                 |  Мир на сессию: панели (x,y,cols,rows), камера, фокус, закладки,  |
   tadterm  <--->|  broadcast-набор, attention                                      |
   (холст)  UDS  |  VT-движок (свой VT500 -> Screen)      поиск по scrollback+экрану|
   taddctl  <--->|  PTY на панель (forkpty, TERM=xterm-256color)  world.json        |
   tadd-mcp  <-> |  layout + статистика CPU/RAM (~2 Гц)   + <state>.screens.json    |
   агенты        |  события: frame / layout / stats / exit / bell                    |
                 +------------------------------------------------------------------+
```

| Крейт | Роль | Тесты |
|---|---|---|
| [`crates/tadd-vt`](crates/tadd-vt) | VT500-парсер + клетки экрана (SGR/256/truecolor, alt-screen, scroll regions, UTF-8, wide chars, OSC title/cwd/133, DA/DSR, `restore_lines`, OSC 133, SGR 4:x/strike, DECSCUSR, kitty flags, OSC 8, BCE, HTS/TBC, DECOM, **reflow**, fuzz, RIS/trailing-SGR/REP/DA, **OSC 52 capture**) | 116 |
| [`crates/tadd-proto`](crates/tadd-proto) | типы провода JSON-RPC v4 (Frame с links/cursor_shape/kitty_flags/mouse_mode/osc52, Snapshot, World, Blocks, Search …) + perf-тест | 5 |
| [`crates/tadd`](crates/tadd) | демон: мир панелей, PTY-сессии, broadcast-фанаут, поиск, рецепты, undelete, статистика, персист, журнал блоков (OSC 133), mode-2026 заморозка кадра | 14 |
| [`crates/taddctl`](crates/taddctl) | CLI для каждого RPC-метода | — |
| [`crates/tadterm`](crates/tadterm) | CPU-рендер холста (winit + softbuffer + ab_glyph), префикс, мышь, журнал блоков/действия (+ фильтр), выделение+копия (scroll+живой), кликабельные ссылки, формы курсора, kitty keys (bit0-3), **mouse reporting**, **OSC 52 apply**, refresh scroll view, split-камера, row damage, IME | 139 |
| [`crates/tadd-mcp`](crates/tadd-mcp) | stdio MCP-сервер, 15 инструментов, links в snapshot | 43 |

Дизайн-доки: [`docs/CONCEPT.md`](docs/CONCEPT.md) (бесконечный холст + tmux-max + AI-ready),
[`docs/S0.md`](docs/S0.md) (ядро + окно), [`docs/S1.md`](docs/S1.md) (холст),
[`docs/S2.md`](docs/S2.md) (сессии max + MCP), [`docs/S3.md`](docs/S3.md) (журнал блоков + AI),
[`docs/S4.md`](docs/S4.md) (паритет + скорость), [`docs/S5.md`](docs/S5.md) (ссылки, синхронный кадр,
выделение живьём), [`docs/S6.md`](docs/S6.md) (reflow, IME, fuzz, бюджеты, догфуд), [`docs/DOGFOOD.md`](docs/DOGFOOD.md)
(рабочий день с таймингами и шероховатостями), [`docs/S7.md`](docs/S7.md) (mouse reporting, kitty bit2,
VT-паритет раунд 3), [`docs/S8.md`](docs/S8.md) (OSC 52 opt-in, правки догфуда), [`docs/PARITY.md`](docs/PARITY.md) (матрица против
kitty/wezterm/ghostty/tmux),
[`docs/PERF-TADD.md`](docs/PERF-TADD.md) (замеры).

## Проверено запуском

```bash
cargo test --workspace        # 317 тестов, 0 failed; ноль предупреждений
bash scripts/smoke_s0.sh      # SMOKE OK   — bash, echo, скроллбэк, resize, signal, kill
bash scripts/smoke_apps.sh    # APPS OK    — fish 4.9.3, vim -u NONE, htop
bash scripts/smoke_s1.sh      # SMOKE_S1 OK — split, stty size, attention, exit code, stats, персист
bash scripts/smoke_s2.sh      # SMOKE_S2 OK — broadcast, search, рецепты, холодный рестарт, undelete
bash scripts/smoke_s3.sh      # SMOKE_S3 OK — блоки OSC 133, коды выхода, длительности, fish/bash/zsh, fallback
bash scripts/smoke_s4.sh      # SMOKE_S4 OK — SGR 4:x/9, DECSCUSR, kitty push/query/pop, OSC 8, vttest-реплей
bash scripts/vttest_corpus.sh # VTTEST_CORPUS OK — меню настоящего vttest 20251205 + replay-корпус
bash scripts/smoke_s5.sh      # SMOKE_S5 OK — ссылки OSC 8 в frame/ctl/MCP, mode 2026 заморозка кадров
bash scripts/test_mcp.sh      # MCP TEST OK — реальный демон + tadd-mcp по stdio (15 инструментов)
bash scripts/e2e_s1.sh        # E2E_S1 OK  — живое окно на DISPLAY=:0: префикс, split, fit, колесо
bash scripts/e2e_s2.sh        # E2E_S2 OK  — scroll view, поиск-прыжок, sync-фанаут, закладки, undelete
bash scripts/e2e_s3.sh        # E2E_S3 OK  — блоки, карточка, explain, fix+Enter, rerun
bash scripts/e2e_s4.sh        # E2E_S4 OK  — живой: underline/strike, формы курсора, kitty keys, drag-выделение + копия в буфер
bash scripts/e2e_s5.sh        # E2E_S5 OK  — живой: клик по OSC 8 (fake opener log), выделение живьём + копия
bash scripts/smoke_s6.sh      # SMOKE_S6 OK — reflow через pane-resize (80→20→80), fuzz_s6, бюджеты, smoke_s5
bash scripts/smoke_s7.sh      # SMOKE_S7 OK — ?1000h?1006h -> frame.mouse_mode=9, off -> 0, smoke_s6
bash scripts/smoke_s8.sh      # SMOKE_S8 OK — OSC 52 set в frame.osc52/osc52_seq (3 set'а: данные меняются, clear), smoke_s7
bash scripts/budget_s6.sh     # BUDGETS OK — кадр 0.85 мс, damage строки 0.38 мс, канвас 0.92 мс, reflow 4.0 мс
bash scripts/e2e_s6.sh        # E2E_S6 OK  — живой reflow 80→40→100 + IME юниты + регресс s2..s5
bash scripts/e2e_s7.sh        # E2E_S7 OK  — живой: SGR mouse press/release/wheel в cat -v, Shift+drag локальное выделение+копия, возврат режима, регресс s2..s6
bash scripts/e2e_s8.sh        # E2E_S8 OK  — живой: OSC 52 on/off буфер, refresh scroll view на resize, фильтр блоков, split-камера, регресс s2..s7 (~22 мин, гонять в фоне)
bash scripts/dogfood_s8.sh    # DOGFOOD_S8 OK — короткий повтор сценария + OSC 52, 16 скриншотов
bash scripts/dogfood_s6.sh    # DOGFOOD OK — 13-шаговый сценарий «рабочий день», 20 скриншотов, тайминги
bash scripts/perf_latency.sh  # числа: frame/damage рендер (release), живая задержка send-line→wait
```

`e2e_*.sh` гоняют настоящее окно через `xdotool`/XTEST на `DISPLAY=:0` и складывают скриншоты в
`shots/`; drag-перенос и drag-ресайз мышью тоже проверены вживую (`(0,0)→(5,3)` и `40×10→43×12`).

## Статус и дорожная карта

| Срез | Что | Статус |
|---|---|---|
| **S0** | VT-парсер, демон, JSON-RPC, CPU-окно | ✅ готово |
| **S1** | Бесконечный холст: мир, камера/зум, overview, кластеры, миникарта, HUD, префикс, мышь, персист | ✅ готово |
| **S2** | Broadcast, поиск, scroll view, закладки, undelete, рецепты, холодный рестарт, **MCP-сервер** | ✅ готово (v0.3.0) |
| **S3** | Журнал блоков команд через OSC 133 (cmd/cwd/exit/длительность/вывод), Explain / Fix / Rerun через `TADD_AI_CMD`, MCP-тулзы блоков | ✅ готово (v0.4.0) |
| **S4** | Паритет: SGR 4:x/strike, DECSCUSR, kitty keyboard, OSC 8, ANSI IRM, vttest-корпус, выделение+копия, row-damage | ✅ готово (v0.5.0) |
| **S5** | Кликабельные OSC 8 (`TADD_OPEN_CMD`), mode 2026 в демоне, выделение мышью живьём + копия, `taddctl links`, links в MCP | ✅ готово (v0.6.0) |
| **S6** | Reflow при ресайзе (primary-экран), базовый IME, детерминированный fuzz-корпус, бюджетный гейт, догфуд, сброс выделений | ✅ готово (v0.7.0) |
| **S7** | Mouse reporting в приложения (1000/1002/1003/1006 SGR+legacy), Alt/Shift-drag локальное выделение, kitty bit2, VT-паритет раунд 3 (RIS/trailing SGR/DECAWM/REP/DA) | ✅ готово (v0.8.0) |
| **S8** | OSC 52 opt-in clipboard (`TADD_OSC52=1`), refresh scroll view при resize, `/`-фильтр журнала блоков, split-камера держит новый пейн в кадре | ✅ готово (v0.9.0) |
| **S9** | Sixel/kitty graphics, лигатуры, живой IME с настоящим input method, миграция key-энкодера на `pkg/vt` (sanguis-5 GO: закрыть 5 семантических случаев), Screen-API shim `tadd-vt → pkg/vt` | ⏳ дальше |

## Честные границы

Прочитай [`LIMITATIONS.md`](LIMITATIONS.md), прежде чем чему-то верить. Главное: нет reflow при
ресайзе; нет IME / буфера обмена / выделения мышью; scroll view только для чтения (без yank);
скроллбэк капнут (5000 строк живьём, последние 2000 восстанавливаются); `clear` (`ESC[3J]`) чистит
скроллбэк как xterm; broadcast влияет только на ввод и не персистится; **блокам нужна shell-интеграция
OSC 133** (нет маркеров — нет журнала), журнал живёт в памяти (не персистится), захват вывода —
простая дельта экрана/скроллбэка (кап 500 строк / 200 КБ); explain/fix требуют `TADD_AI_CMD`, а `f`
выполняет первую строку ответа как есть; kitty keyboard покрывает основные флаги (bit0/1/3; bit2
alternate keys не реализован, shift-only печатные клавиши идут legacy UTF-8); клик по ссылке
запускает `TADD_OPEN_CMD URI` без валидации URI (баннер — только при ошибке spawn); программа,
выставившая mode 2026 и не снявшая его, замораживает `frame`-события панели до выхода; выделение —
прямоугольник клеток (без double-click/автоскролла) и не работает в overview (< 60 % зума);
reflow — только primary-экран (alt-экран при ресайзе сбрасывается/обрезается), копии в скроллбэке
теряют OSC 8 ссылки и хвостовые пробелы; IME проверен только юнит-тестами (ibus/fcitx нет);
mouse reporting — только 1000/1002/1003/1006 (нет urxvt 1015/UTF-8 1005, wheel left/right, X10 >223
кламп; kitty bit2 — только shifted ASCII); OSC 52 — opt-in (`TADD_OSC52=1`), цели `c`/`p` сводятся к
системному буферу, `?` без ответа, размер/UTF-8 не валидируются; фильтр блоков — подстрока `cmd`/`id`
(без regex); refresh scroll view — только по смене геометрии; лигатур/sixel/kitty graphics нет; нет reflow/IME/sixel/kitty
graphics/лигатур; автотест vttest покрывает меню из `docs/PARITY.md`; MCP-вызовы блокирующие, без
таймаута на чтение; Wayland не проверялся (проверен X11). Полная матрица: [`docs/PARITY.md`](docs/PARITY.md).

## Провенанс

Вырос из дайджеста «Музея потерянных идей» (`lost-tech-museum`, `data/lost-ideas-1980s-2000s.json` —
записи `beos`, `winfs`, `xanadu`) и из `zui-tad-shell` (BTRON-модель RO/VO, `tad-core`, `phosphor`).
Терминал как объект, который можно разместить на холсте сколько угодно раз, — это TAD/RO-VO
(xanadu) + живые запросы BeOS + локальный граф WinFS в фосфорной шкуре Dead Space RIG × Signalis.

## Лицензия

MITPA-1.3 — см. [LICENSE](LICENSE).
