# PARITY — паритет ввода/вывода: kitty / wezterm / ghostty / tmux vs tadd

Статус на S4 (v0.5.0). Легенда: ✅ — поддерживается (есть код и тест/живой
прогон), ⚠️ — частично (указано что именно), ❌ — нет.

Ориентиры сравнения — актуальные версии на момент S4: kitty 0.4x, wezterm
(2024+), ghostty 1.1+, tmux 3.5. Поведение соседей сверялось с их
документацией/исходниками; если у соседа поведение зависит от конфигурации или
версии — стоит ⚠️. Ссылки для tadd — на код и тесты в этом репозитории.

| Узел | tadd | kitty | wezterm | ghostty | tmux |
|---|---|---|---|---|---|
| VT-атрибуты (SGR: bold/dim/italic/underline/strike/blink/reverse/hidden, 4:x стили, 24/29) | ✅ `crates/tadd-vt/src/lib.rs` (`apply_sgr`, `attrs::UNDERLINE_STYLE_MASK`), тесты `sgr_underline_styles`, `sgr_strike_*`, `sgr_attributes_and_off`, корпус `01-sgr-underline-strike.vt` | ✅ | ✅ | ✅ | ✅ |
| DECSCUSR (форма курсора, `CSI Ps SP q`) | ✅ VT: `cursor_shape()` + `Frame.cursor_shape`, `decscusr_cursor_shapes_and_resets`; живой `scripts/smoke_s4.sh` §2; отрисовка — tadterm (S4 B) | ✅ | ✅ | ✅ | ✅ (на панель, `cursor-style`) |
| Kitty keyboard protocol (`> u` push, `< u` pop, `= flags ; mode u`, `? u` query) | ✅ VT: `kitty_flags()`/`kitty_stack`, `kitty_keyboard_push_pop_set_query`; живой `smoke_s4.sh` §3 (ответ `CSI ?9u` доходит до шелла); клиентская кодировка клавиш — tadterm (S4 B, `crates/tadterm/**`) | ✅ (эталон) | ✅ | ✅ | ⚠️ `extended-keys` (CSI-u формат), без полноценного push/pop/query passthrough |
| Mode 2026 (synchronized output) | ⚠️ парсится и хранится (`Screen::synchronized_output`, `apply_dec_mode(2026)`), но демон не буферизует кадры и клиент не держит кадр до снятия режима | ✅ | ✅ | ✅ | ⚠️ частично (passthrough/буферизация зависит от версии) |
| OSC 8 hyperlinks | ⚠️ парсинг + `Screen::hyperlink_at(row,col)` + id-таблица (`apply_osc8`), тесты `osc8_*`, корпус `04-osc8-links.vt`; клик/подсветка и поле в proto пока не выводятся | ✅ | ✅ | ✅ | ⚠️ (ссылки в copy mode/подсветка, зависит от версии) |
| OSC 52 clipboard | ❌ сознательно игнорируется (безопасность), тест `osc8_hyperlinks_*` проверяет отсутствие ответа; clipboard только через явное копирование в клиенте | ✅ (настраиваемо) | ✅ | ✅ | ✅ (`set-clipboard` / Ms) |
| Reflow при resize | ❌ нет: `Screen::resize` обрезает/дополняет строки без переноса (см. комментарий в `resize`) | ✅ | ✅ | ✅ | ❌ |
| IME (ввод композиции) | ❌ нет (winit-окно tadterm не включает IME) | ✅ | ✅ | ✅ | ⚠️ (IME обрабатывает внешний терминал, панели получают уже готовый ввод) |
| Selection / clipboard в клиенте | ⚠️ в S4 B: copy view + drag-выделение/копирование (`crates/tadterm/src/copyview.rs`, `scripts/e2e_s4.sh`); обычный экран — по возможности | ✅ | ✅ | ✅ | ✅ (copy mode) |
| Sixel / kitty graphics | ❌ DCS/APC payload игнорируется (`DcsIgnore` в `tadd-vt`) | ✅ kitty graphics (+Sixel) | ✅ Sixel + kitty + iTerm2 | ✅ Sixel + kitty graphics | ⚠️ passthrough (зависит от версии/`allow-passthrough`) |
| Лигатуры шрифта | ❌ нет (клеточный рендер без шейпинга/лигатур) | ✅ (опционально) | ✅ (harfbuzz) | ✅ | ❌ |
| Search по scrollback/экрану | ✅ демон: `search` RPC, `taddctl search`; `scripts/smoke_s2.sh` (§2), MCP `tadd_search` (`scripts/test_mcp.sh`) | ✅ | ✅ | ✅ | ✅ (copy mode search) |
| Scrollback | ✅ `SCROLLBACK_CAP = 5000` строк, персист в `.screens.json`, `text_with_scrollback`; `smoke_s2.sh` | ✅ (неограничен по умолчанию, настраиваемо) | ✅ (настраиваемо) | ✅ (настраиваемо) | ✅ (настраиваемо) |
| Мультиплексирование (сессии/панели/split/раскладка) | ✅ демон: сессии, панели, `split`/`pane.new`, broadcast, рецепты `up` (`smoke_s2.sh`, `scripts/test_mcp.sh`) | ✅ окна/вкладки/сплиты (без удалённого mux) | ✅ вкладки/панели/домены (mux через unix-домены) | ✅ окна/вкладки/сплиты (без удалённого mux) | ✅ (эталон, socket-клиенты) |

## Что это значит для tadd

- **Сильные стороны (S4 A)**: VT-атрибуты с полным набором стилей подчёркивания
  (`SGR 4:0..5`) и strike, DECSCUSR, kitty keyboard protocol (push/pop/set/query
  с ответом в PTY), OSC 8 (парсинг + `hyperlink_at`), плюс честный vttest-корпус
  (`scripts/vttest_corpus.sh`) и replay-корпус (`crates/tadd-vt/tests/corpus/`).
- **Осознанные ограничения**: OSC 52 отключён ради безопасности; нет reflow,
  IME, sixel/kitty graphics, лигатур; mode 2026 только отслеживается; UI для
  гиперссылок/выделения — задача клиентской части S4 B.
- **Регресс-страж**: `crates/tadd-vt/tests/vt_tests.rs` (`replay_corpus_*`),
  `scripts/vttest_corpus.sh` (vttest 20251205: меню, рамка cursor movements,
  SGR-страница по атрибутам клеток, VT102 insert/delete), `scripts/smoke_s4.sh`.
