# DOGFOOD S6 — «как человек за рабочим днём»

Скриптованный прогон `scripts/dogfood_s6.sh`: реальный демон `tadd` (fish +
`shell/tadd.fish`, сессия 80×20, `--cwd` = корень репозитория, `--state` во
временном каталоге) и живое окно `tadterm` (winit 0.30 + softbuffer,
`DISPLAY=:0`, тема `calm`, 1200×800). Окружение изолировано во временном
каталоге (`TADD_SOCK`, `TADD_STATE`, `XDG_CONFIG_HOME`,
`TADD_OPEN_CMD=scripts/fake_open.sh`, `FAKE_OPEN_LOG`), после прогона всё
убивается и удаляется.

Запуск:

```
cargo build --workspace
bash scripts/dogfood_s6.sh      # -> DOGFOOD OK
```

Скриншоты прогона: `shots/s6-dogfood-*.png` (20 файлов: git/ls, scroll top,
search, search jump, compile-like вывод, blocks, card, split, reflow
wide/narrow/restored, broadcast, link clicked, live-copied, closed, undelete,
cold plain/scroll).

## Сценарий и что проверяется

| # | Шаг «рабочего дня» | Проверка (наблюдаемое) |
|---|---|---|
| 1 | демон fish + `tadd.fish`, окно `tadterm --theme calm` | сокет, `world.get` (pane 0 80×20), окно найдено и в фокусе X11 |
| 2 | `git status --short \| head -5; ls` | в снапшоте панели есть `Cargo.toml` |
| 3 | `clear; seq 1 200` → скроллбэк; `Ctrl+B [` → `g` (верх); `Ctrl+B /` → `137` → Enter → Enter (jump) → `q` | `ctl search 137` находит; скриншот scroll-view отличается от обычного экрана; скриншот поиска отличается; md5 `snapshot` до/после всех клавиш UI не изменился (в PTY ничего не утекло) |
| 4 | compile-подобный длинный вывод (14× ~230 символов, перенос по 80 колонкам) | в `snapshot --scrollback` есть `COMPILE-WARN`, `TAIL-WRAP-14`, `END-WRAP`; скриншот |
| 5 | `echo DOGFOOD-BLOCK-6` → `Ctrl+B g` → `j`×N до блока `p0-b3` → Enter → карточка блока | block id найден в `blocks.list`; скриншоты журнала и карточки различаются; md5 снапшота панели не изменился |
| 6 | `taddctl split --near 0 --dir right` → `pane-resize --pane 0` 80→100→60→80 колонок | после сплита 2 панели; после каждого ресайза `COMPILE-WARN` находится в `snapshot --scrollback` (а не точное расположение переносов); скриншоты `s6-dogfood-reflow-wide/narrow/restored.png`; фактические семантики печатаются (`new`/`old`) |
| 7 | broadcast-кластер: `Ctrl+B s`, ввод `echo DD-FANOUT-6` с клавиатуры, `Ctrl+B s` выкл | `broadcast=[0,1]`, `DD-FANOUT-6` есть в pane 0 и pane 1, после выключения `broadcast=[]` |
| 8 | закладка: `Ctrl+B b`, `taddctl camera 12,7,1.25`, `Ctrl+B B` | камера вернулась к сохранённой (`0,0,1`) с точностью 0.01 |
| 9 | OSC 8 ссылка `https://example.org/dogfood` (`DOGFOOD-LINK`), клик мышью по ячейке (0,2) | `FAKE_OPEN_LOG` содержит `https://example.org/dogfood`; клик без драга не выделяет, а открывает |
| 10 | живой экран: `DOGFOOD-COPY`, драг (0,0)→(0,11), `y` | `xclip -o` == `DOGFOOD-COPY`; md5 снапшота панели до/после не изменился |
| 11 | undelete: `Ctrl+B x` (закрыть фокусную pane 0), `Ctrl+B u` | панелей 1 → 2, pane 0 снова `alive=true` |
| 12 | холодный рестарт: `echo COLD-PERSIST-6`, kill окна и демона, новый демон с тем же `--state`, новое окно | `snapshot --scrollback` и `ctl search COLD-PERSIST-6` находят маркер после рестарта; в новом окне `Ctrl+B [` + `g` рисует скроллбэк (скриншот отличается от обычного) |
| 13 | логи и сводка | `win.log`/`win2.log` пустые, в `tadd.log` только строки `listening on ...`; тайминги по шагам и общее время; `DOGFOOD OK` |

## Тайминги одного прогона

Машина: этот же хост (Linux 7.0, X11 `DISPLAY=:0`, Cinnamon; сборка debug).
Времена включают намеренные паузы на фокус/перерисовку/ретраи и опросы
`taddctl`, то есть это верхняя оценка «как ощущается человеком», а не
латентность одного RPC.

```
[1] daemon + window:              2901 ms
[2] git status / ls:              1452 ms
[3] seq 1 200 + scroll + search: 11216 ms
[4] compile-like wrapped output:  1309 ms
[5] block journal + card:         6953 ms
[6] split + pane-resize (reflow): 4750 ms
[7] broadcast cluster:            6749 ms
[8] bookmark:                     5408 ms
[9] link click (fake opener):     2913 ms
[10] live drag select + y copy:   4290 ms
[11] undelete:                    5283 ms
[12] cold restart + scrollback:   8804 ms
total script:                    62099 ms
```

Ресайз в шаге 6 в этом прогоне: `resize semantics observed: new (deep token
END-WRAP survived narrowing to 60 cols: reflow)` — то есть reflow из S6-A уже
работает: после 80→100→60→80 текст `REFLOW-START ... END-WRAP` целиком на
месте. Скрипт при этом не требует новых семантик: если глубокий токен теряется
на сужении — печатается `old (truncate/pad semantics)` и проверка остаётся
успешной, потому что проверяется только сохранность `COMPILE-WARN`/`REFLOW-START`.

## Найденные шероховатости (честно)

1. **Живого IME-демона (ibus/fcitx) на машине нет.** Базовый IME в `tadterm`
   (`window.set_ime_allowed(true)`, `WindowEvent::Ime`: Commit → байты в
   фокусную панель через обычный `input` RPC, Preedit → баннер `IME: …`
   внизу слева, Enabled/Disabled → бейдж `IME` в HUD) проверен только
   юнит-тестами (`cargo test -p tadterm ime`, 9 тестов: Commit/Preedit/пустой
   Commit/UTF-8-кириллица/последовательность композиции) и отрисовкой HUD
   (`canvas::tests::ime_preedit_and_enabled_indicator_change_pixels`).
   Вживую не проверялись: реальная композиция с кандидатами, позиция
   окна кандидатов у курсора (`set_ime_cursor_area` не вызывается — предикт
   рисуется в HUD, а не у курсора), surrounding text, переключение раскладок.
2. **Cinnamon перехватывает X-фокус.** Каждое нажатие/клик в окне требует
   `xdotool windowactivate --sync` + проверки `getwindowfocus` + ретраев;
   `xdotool --window … XSendEvent` winit игнорирует, `xdotool type` шлёт
   обычные key events (Space приходит как `Key::Named(Space)`).
3. **Слепой `Esc` после закрытия оверлея утекает в fish.** В первом прогоне
   dogfood шаг 3 падал с «search keys leaked to the pty»: после `q` в scroll
   view скрипт слал ещё `Esc`, оверлея уже не было, и `Esc` ушёл в PTY
   (снапшот панели менялся). Исправлено в скрипте (после `q` Esc не шлётся);
   для человека означает: `Esc` в обычном режиме — это `Esc` для шелла, как
   и должно быть, но скриптовым сценариям нельзя «досылать» клавиши вслепую.
   `e2e_s6.sh`/`dogfood_s6.sh` сравнивают md5 `snapshot` до/после UI-шагов.
4. **После сплита новая панель может оказаться за пределами окна 1200×800.**
   `split --near 0 --dir right` поставил pane 1 в x=81 (80 колонок = 640 px):
   правая часть pane 1 (~88 px) не влезает в окно; авто-fit/прокрутки к новой
   панели нет — человеку нужно нажать F1 (`fit all`) или подвинуть камеру.
   Шаг 7 проверяет fanout по снапшотам панелей, а не глазами по окну.
5. **Панели «плавают», соседний layout не пересчитывается.** `pane-resize`
   панели 0 до 100 колонок расширяет её поверх области pane 1 (канвас, не
   тайловый WM); в скрипте геометрия затем возвращается к 80×20.
6. **Журнал блоков без поиска/перехода по id.** В оверлее `Ctrl+B g` выбор
   идёт только `j/k`/стрелками/PageUp/Down/g/G от самого свежего блока;
   чтобы дойти до нужной команды, скрипт считает смещение по `blocks.list` и
   жмёт `j` N раз. При длинном дне это неудобно.
7. **Скролл-вид после ресайза панели не переподтягивает снапшот.** По S6
   при смене геометрии панели выделения (live и scroll-view) сбрасываются,
   чтобы не подсвечивать/не копировать устаревшие координаты; сам открытый
   scroll view остаётся со старым снапшотом. Актуальный (после reflow)
   снапшот человек видит, если выйти (`q`) и заново войти в `[` — проверено
   тестом `reset_selections_on_resize_clears_only_affected_panes` и в e2e
   (повторный вход в scroll view в шаге 12/поиске).
8. **Логи демона при холодном рестарте** дописываются в тот же файл: в
   `tadd.log` две строки `listening on …` — ожидаемо, но при ручном
   разборе логов легко принять за двойной старт.
9. **Шум в хвостах регрессий.** `e2e_s4.sh`/`e2e_s5.sh` печатают хвосты
   вложенных `e2e_s2/s3`, поэтому в выводе `e2e_s6.sh` строки `E2E_S3 OK`/
   `E2E_S4 OK` мелькают по два раза — это эхо вложенных регрессий, не
   повторный запуск.
10. **Нет ligatures / sixel / kitty graphics** — в S6 не делались (см.
    LIMITATIONS, заполняет интегратор).

## Что НЕ покрыто этим прогоном

- Живой IME (см. п. 1), вставка из буфера (`bracketed paste`), alt-экран.
- Ресайз окна мышью (шаг 6 меняет геометрию панели через `taddctl`, а не
  тянет край панели мышью; ресайз окна проверяет `e2e_s1/s4`).
- Сеть/несколько клиентов, MCP, AI-провайдер (это `e2e_s3`/`test_mcp.sh`).
- Визуальная оценка скриншотов человеком: скрипт сравнивает файлы и
  md5/наличие токенов; сами PNG лежат в `shots/s6-dogfood-*.png`.
