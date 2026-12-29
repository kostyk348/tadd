# PARITY — паритет ввода/вывода: kitty / wezterm / ghostty / tmux vs tadd

Статус на S8 (v0.9.0). Легенда: ✅ — поддерживается (есть код и тест/живой
прогон), ⚠️ — частично (указано что именно), ❌ — нет.

Ориентиры сравнения — актуальные версии на момент S4: kitty 0.4x, wezterm
(2024+), ghostty 1.1+, tmux 3.5. Поведение соседей сверялось с их
документацией/исходниками; если у соседа поведение зависит от конфигурации или
версии — стоит ⚠️. Ссылки для tadd — на код и тесты в этом репозитории.

| Узел | tadd | kitty | wezterm | ghostty | tmux |
|---|---|---|---|---|---|
| VT-атрибуты (SGR: bold/dim/italic/underline/strike/blink/reverse/hidden, 4:x стили, 24/29) | ✅ `crates/tadd-vt/src/lib.rs` (`apply_sgr`, `attrs::UNDERLINE_STYLE_MASK`), тесты `sgr_underline_styles`, `sgr_strike_*`, `sgr_attributes_and_off`, корпус `01-sgr-underline-strike.vt` | ✅ | ✅ | ✅ | ✅ |
| BCE, HTS/TBC, DECOM `?6`, DEC 1048, `SGR 21` | ✅ S5: `erased_cell()` (erase с текущим bg), `tab_stops` + `ESC H`/`CSI 0/3 g`, `origin_mode` в CUP/VPA, 1048 save/restore курсора, 21 = double underline; `sanguis` 21 кейс → PASS | ✅ | ✅ | ✅ | ✅ |
| DECSCUSR (форма курсора, `CSI Ps SP q`) | ✅ VT: `cursor_shape()` + `Frame.cursor_shape`, `decscusr_cursor_shapes_and_resets`; живой `scripts/smoke_s4.sh` §2; отрисовка — tadterm (S4 B) | ✅ | ✅ | ✅ | ✅ (на панель, `cursor-style`) |
| Kitty keyboard protocol (`> u` push, `< u` pop, `= flags ; mode u`, `? u` query) | ✅ VT: `kitty_flags()`/`kitty_stack`, `kitty_keyboard_push_pop_set_query`; живой `smoke_s4.sh` §3 (ответ `CSI ?9u` доходит до шелла); клиентская кодировка клавиш — tadterm (`keys.rs`, bits 0/1/2/3: S4 + bit2 alternate keys S7, `kitty_alternate_keys_bit2`) | ✅ (эталон) | ✅ | ✅ | ⚠️ `extended-keys` (CSI-u формат), без полноценного push/pop/query passthrough |
| Mode 2026 (synchronized output) | ✅ VT + демон держит кадр: `frame` не публикуется, пока `sync_output()` активен, после снятия — один кадр; `snapshot`/`attach` актуальны (`crates/tadd/tests/s5_sync.rs`, `scripts/smoke_s5.sh`) | ✅ | ✅ | ✅ | ⚠️ частично (passthrough/буферизация зависит от версии) |
| OSC 8 hyperlinks | ✅ парсинг (`hyperlink_at`/`hyperlink_spans`), `Frame.links`; клиент: подчёркивание, hover, клик → `TADD_OPEN_CMD`/`xdg-open` (`crates/tadterm/src/links.rs`, `scripts/e2e_s5.sh`); `taddctl links`, MCP `tadd_snapshot(links=true)`, корпус `04-osc8-links.vt` | ✅ | ✅ | ✅ | ⚠️ (ссылки в copy mode/подсветка, зависит от версии) |
| OSC 52 clipboard | ⚠️ opt-in (S8): VT ловит `OSC 52;Pc;Pd` (`osc52()`/`osc52_seq()`), `Frame.osc52`; клиент применяет только при `TADD_OSC52=1` (base64-декодер, дедуп seq, пустые данные = очистка, `?` без ответа; по умолчанию выключено; цели `c`/`p` → системный буфер). `scripts/smoke_s8.sh`, `e2e_s8.sh` | ✅ (настраиваемо) | ✅ | ✅ | ✅ (`set-clipboard` / Ms) |
| VT-паритет раунд 3 (RIS-метаданные, хвостовой пустой SGR, DECAWM pending-wrap, REP clamp, DA1/DA2) | ✅ S7-A: `reset()` чистит title/cwd/icon_title; `csi_empty`; `?7` сохраняет `wrap_pending`; REP clamp = pkg/vt; DA1 `?62;22c` / DA2 `>1;10;0c`; 7 кейсов sanguis стали байт-в-байт (`167 PASS / 10 DIFF*`) | ✅ | ✅ | ✅ | ✅ |
| Reflow при resize | ✅ primary-экран (S6): флаги переноса, склейка логических строк, повторная развёртка без разрыва широких символов, курсор по логической позиции (`tests/reflow_tests.rs`, `scripts/e2e_s6.sh`); alt-экран — clip/pad/сброс | ✅ | ✅ | ✅ | ❌ |
| IME (ввод композиции) | ⚠️ базово (S6): `set_ime_allowed(true)`, `Ime::Commit` → PTY, `Ime::Preedit` → HUD-бейдж/строка; 6 юнит-тестов, живого ibus/fcitx на машине нет, `set_ime_cursor_area`/surrounding text не сделаны | ✅ | ✅ | ✅ | ⚠️ (IME обрабатывает внешний терминал, панели получают уже готовый ввод) |
| Mouse reporting (1000/1002/1003/1006) | ✅ S7: `crates/tadterm/src/mouse.rs` — SGR `CSI < Cb;Cx;Cy M/m` + legacy X10 (кламп 223), wheel 64/65, drag 1002/1003, модификаторы 4/8/16; Shift/Alt+drag = локальное выделение; `scripts/e2e_s7.sh` (в `cat -v`: `^[[<0;3;3M`/`m`, `^[[<64;3;3M`); при `mouse_mode==0` — S5 как было | ✅ (1000/1002/1003/1006; +1015/1005/66-67) | ✅ | ✅ | ⚠️ (зависит от приложения) |
| Selection / clipboard в клиенте | ✅ scroll view (S4) и живой экран (S5): drag-выделение, `y`/`Ctrl+Shift+C`, `xclip`/`xsel`/`wl-copy` (`scripts/e2e_s4.sh`, `e2e_s5.sh`); прямоугольник клеток, без double-click/автоскролла | ✅ | ✅ | ✅ | ✅ (copy mode) |
| Sixel / kitty graphics | ❌ DCS/APC payload игнорируется (`DcsIgnore` в `tadd-vt`) | ✅ kitty graphics (+Sixel) | ✅ Sixel + kitty + iTerm2 | ✅ Sixel + kitty graphics | ⚠️ passthrough (зависит от версии/`allow-passthrough`) |
| Лигатуры шрифта | ❌ нет (клеточный рендер без шейпинга/лигатур) | ✅ (опционально) | ✅ (harfbuzz) | ✅ | ❌ |
| Search по scrollback/экрану | ✅ демон: `search` RPC, `taddctl search`; `scripts/smoke_s2.sh` (§2), MCP `tadd_search` (`scripts/test_mcp.sh`) | ✅ | ✅ | ✅ | ✅ (copy mode search) |
| Scrollback | ✅ `SCROLLBACK_CAP = 5000` строк, персист в `.screens.json`, `text_with_scrollback`; `smoke_s2.sh` | ✅ (неограничен по умолчанию, настраиваемо) | ✅ (настраиваемо) | ✅ (настраиваемо) | ✅ (настраиваемо) |
| Мультиплексирование (сессии/панели/split/раскладка) | ✅ демон: сессии, панели, `split`/`pane.new`, broadcast, рецепты `up` (`smoke_s2.sh`, `scripts/test_mcp.sh`) | ✅ окна/вкладки/сплиты (без удалённого mux) | ✅ вкладки/панели/домены (mux через unix-домены) | ✅ окна/вкладки/сплиты (без удалённого mux) | ✅ (эталон, socket-клиенты) |

## Что это значит для tadd

- **Обновлено S8**: OSC 52 — opt-in ⚠️ (VT+Frame+клиент за `TADD_OSC52=1`, `smoke_s8`/`e2e_s8`); refresh scroll view при resize, `/`-фильтр журнала блоков, split-камера держит новый пейн в кадре (`e2e_s8`, `dogfood_s8`).
- **Обновлено S7**: mouse reporting в приложения ✅ (1000/1002/1003/1006, SGR+legacy, `mouse.rs`, `e2e_s7.sh`), Shift/Alt+drag локальное выделение, kitty bit2 ✅ (shifted ASCII), VT-паритет раунд 3 ✅ (RIS/trailing SGR/DECAWM/REP/DA — 7 кейсов sanguis → PASS, итог 167/10/0).
- **Обновлено S6**: reflow на primary-экране ✅ (`reflow_tests.rs` 15 тестов, живьём `e2e_s6.sh` 80→40→100), IME базово ⚠️ (юнит-тесты + HUD); fuzz-корпус 200k байт и бюджеты (`budget_s6.sh`), догфуд (`DOGFOOD.md`).
- **Обновлено S5**: mode 2026 и OSC 8 закрыты (демон держит кадр, клик открывает `TADD_OPEN_CMD`), выделение работает и на живом экране, паритет догнан по итогам sanguis-2 (BCE, HTS/TBC, DECOM, 1048, `SGR 4:x`/21, кламп цветов).
- **Сильные стороны (S4 A)**: VT-атрибуты с полным набором стилей подчёркивания
  (`SGR 4:0..5`) и strike, DECSCUSR, kitty keyboard protocol (push/pop/set/query
  с ответом в PTY), OSC 8 (парсинг + `hyperlink_at`), плюс честный vttest-корпус
  (`scripts/vttest_corpus.sh`) и replay-корпус (`crates/tadd-vt/tests/corpus/`).
- **Осознанные ограничения**: OSC 52 — opt-in (по умолчанию выкл., `?` без ответа, `c`/`p` → системный буфер); нет sixel/kitty graphics,
  лигатур; IME — базовый (без живого input method); reflow — только primary-экран; mouse reporting —
  1000/1002/1003/1006 без urxvt/UTF-8/колеса влево-вправо; ссылки не валидируются; выделение —
  прямоугольник без double-click/автоскролла.
- **Регресс-страж**: `crates/tadd-vt/tests/vt_tests.rs` (`replay_corpus_*`),
  `scripts/vttest_corpus.sh` (vttest 20251205: меню, рамка cursor movements,
  SGR-страница по атрибутам клеток, VT102 insert/delete), `scripts/smoke_s4.sh`.
