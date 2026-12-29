<div align="center">

<img src="docs/banner.svg" alt="tadd — terminal as an infinite canvas of sessions" width="100%">

# tadd

**A terminal daemon and infinite-canvas client: panes live on a 2D world, sessions behave like tmux on max, and AI agents drive it over MCP.**

[![tests](https://img.shields.io/badge/tests-317%20passing-brightgreen)](#verified-by-running-it)
[![version](https://img.shields.io/badge/version-0.9.0-orange)](CHANGELOG.md)
[![License: MITPA-1.3](https://img.shields.io/badge/license-MITPA--1.3-red.svg)](LICENSE)
[![rust](https://img.shields.io/badge/rust-stable-orange)](Cargo.toml)
[![platform](https://img.shields.io/badge/platform-Linux%20%C2%B7%20X11%20%C2%B7%20Wayland-lightgrey)](#build--run)
[![mcp](https://img.shields.io/badge/MCP-stdio%20%C2%B7%2015%20tools-ffb000)](#-mcp-for-ai-agents)

<br>

**English** · [Русский](README.ru.md)

</div>

---

## Why tadd

Most terminals give you tabs and a scrollback. `tadd` gives you a **world**:

* **Infinite canvas, not tabs.** Panes keep their native grid size on an endless 2D world; the
  screen is a camera. Pan, zoom (continuous, crisp text at any scale), cluster, bookmark, fit-all.
  Below 60 % zoom panes turn into **live overview thumbnails**; a **minimap** and a RIG-style
  **HUD** (CPU/RAM bars, frame time, clock) sit on top.
* **tmux on max.** A daemon keeps the world alive when windows close. Split, directional focus,
  present/zoom, **broadcast (synchronize) input** across a cluster, **scroll view** over the full
  scrollback, **search across every pane's output** with jump-to-line, **undo close** (screen and
  scrollback come back, a fresh shell attaches), **recipes** (`taddctl up dev.toml`) that rebuild a
  whole world, bookmarks, and a cold restart that restores the world *and* its scrollback.
* **Command journal + AI actions.** Shell integration (OSC 133, shipped for fish/bash/zsh in
  `shell/`) turns every command into a block: command line, cwd, exit code, duration, output.
  `Ctrl+B g` lists blocks, `Enter` opens the block card, `r` reruns it, `e` asks an AI provider
  (`TADD_AI_CMD` — any CLI: prompt on stdin, answer on stdout) to explain it, `f` fetches a fix
  and runs it on `Enter`.
* **Terminal parity & speed.** Underline styles (`SGR 4:1..4:5`), strike, DECSCUSR cursor shapes,
  kitty keyboard protocol (push/pop/set/query flags), OSC 8 hyperlinks (parsed, `Screen::hyperlink_at`),
  ANSI insert mode; mouse-drag selection in scroll view with `y` copy to the system clipboard
  (`xclip` / `xsel` / `wl-copy`); row-damage rendering and a 150 ms overview throttle — live
  input→output latency median ≈ 40 ms, a 200×60 frame 5.0 ms full vs **0.12 ms** for a 1-cell
  change.
* **Clickable links, sync frames, live selection (S5).** OSC 8 links are clickable — a click opens
  the URI via `TADD_OPEN_CMD` (default `xdg-open`, never through a shell); mode 2026 (synchronized
  output) is honoured by the daemon (no `frame` events until the program ends its update, while
  `snapshot` stays current); mouse drag also selects cells on the **live** screen (`y` /
  `Ctrl+Shift+C` copies); `taddctl links` and MCP `tadd_snapshot(links=true)` expose hyperlinks.
  Parity fixes found by the Blood differential harness: `SGR 4:x` mapping, `SGR 21` double
  underline, DEC 1048 save/restore cursor, DECOM `?6`, OSC 1 icon title, clamped `38/48` colours,
  HTS/TBC tab stops, BCE (erase with background).
* **Reflow, IME, fuzz & dogfood (S6).** `Screen::resize` reflows the primary screen — wrapped lines
  are joined, re-wrapped to the new width (wide chars never split), attrs/colors/links travel with
  their cells and the cursor keeps its logical position (alt screen keeps clip/pad). Deterministic
  fuzz corpus (200 000 random bytes in 1–17-byte chunks + random resizes; invariants hold), budget
  gate `scripts/budget_s6.sh` (200×60 frame build 0.85 ms, 1-row damage 0.38 ms, canvas 0.92 ms,
  reflow of 641 lines 4.0 ms), basic IME (commit → pane, preedit → HUD; unit-tested — no live input
  method on this box), and a scripted work-day dogfood run (`scripts/dogfood_s6.sh`,
  [`docs/DOGFOOD.md`](docs/DOGFOOD.md)).
* **Mouse reporting for apps, full key parity, VT round 3 (S7).** When an application asks for the
  mouse (`?1000/?1002/?1003`, `?1006` SGR) its pane's clicks, releases, wheel and drags are sent to
  the PTY (`CSI < Cb;Cx;Cy M/m` or legacy X10) instead of navigating the canvas — hold **Shift**
  (or **Alt**) while dragging to select text locally, `y` copies as usual. Kitty keyboard **bit2**
  (report alternate keys: `CSI base:shifted;mods u`). VT parity: RIS clears `title/cwd/icon_title`,
  trailing empty SGR parameter is ignored, DECAWM keeps a pending wrap across `?7l/?7h`, REP clamp and
  DA1 `?62;22c` / DA2 `>1;10;0c` now match xterm/`pkg/vt` (7 more cases of the Blood differential
  turned byte-identical).
* **Clipboard opt-in & dogfood fixes (S8).** `OSC 52` clipboard sets are captured in `tadd-vt` and
  carried in every frame (`osc52`, `osc52_seq`); the client applies them **only when
  `TADD_OSC52=1`** (default off — the safe default is unchanged): own base64 decoder, per-pane seq
  dedupe, empty data clears the clipboard, `?` queries get no reply. Dogfood fixes: the scroll view
  re-fetches its snapshot after a pane resize (offset clamped, view stays open), the block journal
  (`Ctrl+B g`) has a `/` substring filter over `cmd`/`id`, and split (`Ctrl+B n/d`) pans the camera
  so the new pane stays on screen.
* **AI-ready by design.** All state is machine-readable over a Unix socket (JSON-RPC): panes,
  geometry, focus, camera, broadcast set, screen snapshots, search, waits, **command blocks**. A
  bundled stdio **MCP server** (`tadd-mcp`, 15 tools) lets any agent inspect, type, run, wait,
  split, search, broadcast and read command history in a real terminal — no screen scraping.
* **Zero GPU, zero cloud, zero accounts.** CPU renderer (`winit` + `softbuffer` + `ab_glyph`),
  own VT500 parser, own screen model, own protocol. Nothing phones home.

## Screenshots

| | |
|---|---|
| ![demo canvas](shots/s1-demo-calm.png) | ![scroll view](shots/s2-scroll-top.png) |
| **Canvas** — 4 panes, live text, focus ring, cluster, minimap, HUD (`--theme calm`) | **Scroll view** — `Ctrl+B [` snapshots the scrollback, `[SCROLL 1/41]`, cursor hidden |
| ![search overlay](shots/s2-search.png) | ![overview](shots/s1-fit-overview.png) |
| **Search** — `Ctrl+B /`, `SB-37` → `matches 1 / total 1`, Enter jumps and highlights | **Overview** — `F1` / zoom < 60 %: live thumbnails, statuses, CPU bars |
| ![blocks list](shots/s3-blocks.png) | ![block card](shots/s3-card.png) |
| **Command blocks** — `Ctrl+B g`: every command with pane, exit code, duration (`HELLO-S3`) | **Block card** — `Enter`: cmd, exit, duration, cwd, captured output, `r`/`e`/`f` |
| ![explain](shots/s3-ai-explain.png) | ![after fix](shots/s3-after-fix.png) |
| **Explain** — `e`: answer from `TADD_AI_CMD` in a scrollable overlay | **Fix** — `f` then `Enter`: the suggested command runs in the pane (`AIFIX-42`) |
| ![underline](shots/s4-underline.png) | ![selection](shots/s4-scroll-select.png) |
| **S4 parity** — `SGR 4:3` curly / `4:2` double underline, strike (`9`), cursor shapes | **Selection** — mouse drag in scroll view, `y` copies to the clipboard (`xclip -o`) |
| ![link hover](shots/s5-link-hover.png) | ![live select](shots/s5-live-select.png) |
| **S5 links** — OSC 8 hover highlight, click opens `TADD_OPEN_CMD` | **Live selection** — drag on the live screen, `y` copies (`LIVE-COPY`) |
| ![reflow 80](shots/s6-reflow-80.png) | ![reflow 40](shots/s6-reflow-40.png) |
| **Reflow (S6)** — long wrapped line at 80 cols | **Reflow** — `pane-resize` to 40 cols: text rewrapped, nothing lost (then back to 100) |
| ![mouse press](shots/s7-mouse-press.png) | ![shift select](shots/s7-shift-select.png) |
| **Mouse reporting (S7)** — `cat -v` shows `^[[<0;3;3M` / `m` and `^[[<64;3;3M` from the app's pane | **Shift+drag** — local selection while the app owns the mouse (`y` → `MOUSE-TXT`) |
| ![osc52](shots/s8-osc52-on.png) | ![blocks filter](shots/s8-blocks-filter.png) |
| **OSC 52 opt-in (S8)** — `TADD_OSC52=1`: app-set clipboard lands in `xclip`; default off | **Block journal filter** — `Ctrl+B g`, `/` narrows blocks by `cmd`/`id` |
| ![rig theme](shots/s1-demo-rig.png) | ![rig canvas](shots/s1-canvas-rig.png) |
| **`--theme rig`** — amber monochrome + scanlines | **Live daemon, rig** — fish, htop, ls, log |

## Build & run

Requirements: Linux, stable Rust toolchain, X11 or Wayland session (tested on X11). No GPU and no
runtime dependencies beyond libc.

```bash
git clone https://github.com/kostyk348/tadd && cd tadd
cargo build --release
# binaries: target/release/{tadd,taddctl,tadterm,tadd-mcp}
```

```bash
export TADD_SOCK=/tmp/tadd.sock
target/release/tadd --shell /bin/fish --cols 90 --rows 24 --state /tmp/tadd-world.json &
target/release/taddctl world                  # panes, camera, focus, broadcast
target/release/taddctl split --dir right      # new pane right of focused
target/release/taddctl send-line --pane 1 'htop'
target/release/taddctl search HELLO           # search scrollback + screens
target/release/taddctl up recipes/dev.toml    # rebuild the world from a recipe
target/release/tadterm                        # the canvas window
```

The daemon socket defaults to `$TADD_SOCK` → `$XDG_RUNTIME_DIR/tadd/tadd.sock` → `/tmp/tadd-$UID/tadd.sock`;
the world is persisted next to it (`--state`, default `<socket dir>/world.json` + `<state>.screens.json`).

## Keys & mouse

Prefix is **`Ctrl+B`** (tmux-style; the prefix itself is never sent to the shell).

| Key | Action | Key | Action |
|---|---|---|---|
| `n` / `\|` | split right | `/` | search overlay → jump to match |
| `d` / `-` | split down | `b` / `B` | save bookmark `bN` / jump to next bookmark |
| `x` | close pane | `s` | broadcast input to the focused pane's cluster |
| `g` | block journal (`Enter` card, `r`/`e`/`f`) | `[` | scroll view (snapshots scrollback) |
| `h/j/k/l`, arrows | directional focus | `u` | undelete last closed pane |
| `Tab`, `o` | next pane | `c` | center camera on focused pane |
| `z`, `F2` | present (fit focused pane / restore) | `0` | zoom 100 % |
| `m`, `F1` | fit all panes | `Space` | next zoom step |
| `?` | help overlay | `Esc` | cancel prefix |

In scroll view: `j/k`, `PageUp/PageDown`, `g/G`, `q`/`Esc`/`Enter`; drag with the mouse to select
cells, `y` (or `Ctrl+Shift+C`) copies the selection to the clipboard, `Esc` clears it. The same
drag-selection works on the live screen (outside scroll view). When the focused app owns the
mouse (`mouse_mode` != 0), plain drags/clicks/wheel go to the app and **Shift/Alt+drag** is the local
selection. In search
overlay: type, `Backspace`, `Enter` (search), `j/k` (select), `Enter` (jump), `Esc` (close).
In the block journal (`Ctrl+B g`): `/` filters blocks by a substring of `cmd`/`id` (`Esc` in the
filter clears it, `Esc` outside closes).

**Mouse:** click a pane to focus; drag its title bar to move; drag the right/bottom edge or corner
to resize; drag empty canvas to pan; wheel pans (3 cells), `Shift`+wheel pans horizontally,
`Ctrl`+wheel zooms around the cursor; click the minimap to jump; double-click empty canvas to fit
all. Themes: `--theme calm` (default) and `--theme rig` (amber monochrome + scanlines).

## Shell integration & AI actions

For the command journal your shell must emit OSC 133 markers (prompt / command / output / exit):

```bash
echo 'source /path/to/tadd/shell/tadd.fish' >> ~/.config/fish/config.fish   # or . shell/tadd.bash / tadd.zsh
```

fish 4.9+ already emits some OSC 133 markers natively (`mark-prompt`); `shell/tadd.fish` detects
that and never doubles markers. For a shell without markers (`/bin/sh`) there are simply no blocks.

The `e` (explain) and `f` (fix) keys call an **external provider** — any command that reads the
prompt from stdin and prints the answer to stdout:

```bash
export TADD_AI_CMD='my-llm-cli'          # any CLI; prompt on stdin, answer on stdout (60 s timeout)
export TADD_AI_CMD="$PWD/scripts/fake_ai.sh"  # deterministic demo/test provider
```

`f` shows the answer; `Enter` executes the first non-empty line of it in the block's pane. Without
`TADD_AI_CMD` the overlay explains how to set it (nothing crashes). The journal itself is available
to agents as MCP tools `tadd_blocks` / `tadd_block` and `taddctl blocks` / `taddctl block <id>`.

## Recipes

`taddctl up FILE.toml` rebuilds the session world from a recipe — panes at explicit (or auto)
positions, with shell/cwd/argv and an optional command typed after spawn:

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

Shipped examples: [`recipes/dev.toml`](recipes/dev.toml), [`recipes/debug.toml`](recipes/debug.toml).

## MCP for AI agents

`tadd-mcp` is a stdio MCP server (JSON-RPC 2.0, one JSON object per line) bridging any MCP client
to the daemon:

```json
{ "mcpServers": { "tadd": { "command": "/path/to/tadd-mcp", "env": { "TADD_SOCK": "/tmp/tadd.sock" } } } }
```

| Tool | What it does |
|---|---|
| `tadd_list_sessions` | sessions table (size, alive, pid, panes, shell) |
| `tadd_world` | world JSON + summary: panes, geometry, camera, focus, broadcast |
| `tadd_snapshot` | screen text (optionally with scrollback) |
| `tadd_run` | type a command, wait for a pattern (or idle), return `{matched, reason, text}` |
| `tadd_send_keys` | raw bytes to a pane |
| `tadd_pane_new`, `tadd_split`, `tadd_pane_close`, `tadd_pane_resize`, `tadd_focus` | world editing |
| `tadd_search` | search outputs (matches with pane/line/scrollback flag) |
| `tadd_broadcast` | set/clear the broadcast input set |
| `tadd_undelete` | restore the last closed pane |
| `tadd_blocks` | recent command blocks of a session (`pane?`, `limit?`) |
| `tadd_block` | one block card: cmd, exit, duration, cwd, output (`id`) |

More in [`crates/tadd-mcp/README.md`](crates/tadd-mcp/README.md).

## Architecture

```
                 +-------------------------- tadd (daemon) ---------------------------+
                 |  World per session: panes at (x,y,cols,rows), camera, focus,      |
   tadterm  <--->|  bookmarks, broadcast set, attention                              |
  (canvas)  UDS  |  VT engine (own VT500 parser -> Screen cells)   search over      |
   taddctl  <--->|  PTY per pane (forkpty, TERM=xterm-256color)    scrollback+screen|
   tadd-mcp  <-> |  journal of layout + stats (CPU/RAM ~2 Hz)      world.json       |
   agents        |  events: frame / layout / stats / exit / bell   + *.screens.json  |
                 +------------------------------------------------------------------+
```

| Crate | Role | Tests |
|---|---|---|
| [`crates/tadd-vt`](crates/tadd-vt) | VT500 parser + screen cells (SGR/256/truecolor, alt-screen, scroll regions, UTF-8, wide chars, OSC title/cwd/133, DA/DSR, `restore_lines`, OSC 133, SGR 4:x/strike, DECSCUSR, kitty flags, OSC 8, BCE, HTS/TBC, DECOM, **reflow**, fuzz, RIS/trailing-SGR/REP/DA, **OSC 52 capture**) | 116 |
| [`crates/tadd-proto`](crates/tadd-proto) | JSON-RPC v4 wire types (Frame with links/cursor_shape/kitty_flags/mouse_mode/osc52, Snapshot, World, Blocks, Search …) + perf test | 5 |
| [`crates/tadd`](crates/tadd) | daemon: multi-pane world, PTY sessions, broadcast fan-out, search, recipes, undelete, stats, persistence, block journal (OSC 133), mode-2026 deferral | 14 |
| [`crates/taddctl`](crates/taddctl) | CLI client for every RPC method | — |
| [`crates/tadterm`](crates/tadterm) | winit + softbuffer + ab_glyph CPU canvas renderer, prefix keys, mouse, scroll view, block journal/actions (+ filter), selection+copy (scroll+live), clickable links, cursor shapes, kitty keys (bit0-3), **mouse reporting**, **OSC 52 apply**, scroll refresh, split camera, row damage, IME state | 139 |
| [`crates/tadd-mcp`](crates/tadd-mcp) | stdio MCP server, 15 tools, snapshot links | 43 |

Design docs: [`docs/CONCEPT.md`](docs/CONCEPT.md) (infinite canvas + tmux-max + AI-ready),
[`docs/S0.md`](docs/S0.md) (core + window), [`docs/S1.md`](docs/S1.md) (canvas),
[`docs/S2.md`](docs/S2.md) (sessions max + MCP), [`docs/S3.md`](docs/S3.md) (blocks journal + AI
actions), [`docs/S4.md`](docs/S4.md) (parity + speed), [`docs/S5.md`](docs/S5.md) (links, sync frames, live
selection), [`docs/S6.md`](docs/S6.md) (reflow, IME, fuzz, budgets, dogfood), [`docs/DOGFOOD.md`](docs/DOGFOOD.md)
(work-day run with timings and rough edges), [`docs/S7.md`](docs/S7.md) (mouse reporting, kitty bit2,
VT parity round 3), [`docs/S8.md`](docs/S8.md) (OSC 52 opt-in, dogfood fixes), [`docs/PARITY.md`](docs/PARITY.md) (feature matrix vs
kitty/wezterm/ghostty/tmux),
[`docs/PERF-TADD.md`](docs/PERF-TADD.md) (measured numbers).

## Verified by running it

```bash
cargo test --workspace        # 317 tests, 0 failed; zero warnings
bash scripts/smoke_s0.sh      # SMOKE OK   — bash session, echo, scrollback, resize, signal, kill
bash scripts/smoke_apps.sh    # APPS OK    — fish 4.9.3, vim -u NONE, htop
bash scripts/smoke_s1.sh      # SMOKE_S1 OK — splits, stty size, attention, exit code, stats, persistence
bash scripts/smoke_s2.sh      # SMOKE_S2 OK — broadcast, search, recipes, cold restore, undelete
bash scripts/smoke_s3.sh      # SMOKE_S3 OK — OSC 133 blocks, exit codes, durations, fish/bash/zsh, fallback
bash scripts/smoke_s4.sh      # SMOKE_S4 OK — SGR 4:x/9, DECSCUSR, kitty push/query/pop, OSC 8, vttest replay
bash scripts/vttest_corpus.sh # VTTEST_CORPUS OK — real vttest 20251205 menus + replay corpus
bash scripts/smoke_s5.sh      # SMOKE_S5 OK — OSC 8 links in frame/ctl/MCP, mode 2026 frame deferral
bash scripts/test_mcp.sh      # MCP TEST OK — real daemon + tadd-mcp over stdio (15 tools)
bash scripts/e2e_s1.sh        # E2E_S1 OK  — live window on DISPLAY=:0: prefix, split, fit, wheel
bash scripts/e2e_s2.sh        # E2E_S2 OK  — live: scroll view, search jump, sync fan-out, bookmarks, undelete
bash scripts/e2e_s3.sh        # E2E_S3 OK  — live: blocks list, card, explain, fix+Enter, rerun
bash scripts/e2e_s4.sh        # E2E_S4 OK  — live: underline/strike, cursor shapes, kitty keys, drag-select + copy to clipboard
bash scripts/e2e_s5.sh        # E2E_S5 OK  — live: clickable OSC 8 (fake opener log), live-screen drag-select + copy
bash scripts/smoke_s6.sh      # SMOKE_S6 OK — reflow via pane-resize (80→20→80), fuzz_s6, budgets, smoke_s5
bash scripts/smoke_s7.sh      # SMOKE_S7 OK — ?1000h?1006h -> frame.mouse_mode=9, off -> 0, smoke_s6
bash scripts/smoke_s8.sh      # SMOKE_S8 OK — OSC 52 set captured in frame.osc52/osc52_seq (3 sets: data changes, clear), smoke_s7
bash scripts/budget_s6.sh     # BUDGETS OK — frame 0.85 ms, row damage 0.38 ms, canvas 0.92 ms, reflow 4.0 ms
bash scripts/e2e_s6.sh        # E2E_S6 OK  — live reflow 80→40→100 + IME units + regress s2..s5
bash scripts/e2e_s7.sh        # E2E_S7 OK  — live: SGR mouse press/release/wheel in cat -v, Shift+drag local select+copy, off-mode restore, regress s2..s6
bash scripts/e2e_s8.sh        # E2E_S8 OK  — live: OSC 52 on/off clipboard, scroll refresh on resize, block filter, split camera fit, regress s2..s7 (~22 min, run in background)
bash scripts/dogfood_s8.sh    # DOGFOOD_S8 OK — shorter work-day rerun + OSC 52, 16 screenshots
bash scripts/dogfood_s6.sh    # DOGFOOD OK — 13-step work-day scenario, 20 screenshots, timings
bash scripts/perf_latency.sh  # perf numbers: frame/damage render (release), live send-line→wait latency
```

`e2e_*.sh` drive a real window with `xdotool`/XTEST on `DISPLAY=:0` and save screenshots into
`shots/`; mouse drag-move and drag-resize were verified live as well (`(0,0)→(5,3)` and
`40×10→43×12`).

## Status & roadmap

| Slice | Scope | State |
|---|---|---|
| **S0** | VT parser, daemon, JSON-RPC, CPU-rendered window | ✅ done |
| **S1** | Infinite canvas: world, camera/zoom, overview, clusters, minimap, HUD, prefix, mouse, persistence | ✅ done |
| **S2** | Broadcast, search, scroll view, bookmarks, undelete, recipes, cold restore, **MCP server** | ✅ done (v0.3.0) |
| **S3** | Command-block journal via OSC 133 (cmd/cwd/exit/duration/output), Explain / Fix / Rerun via `TADD_AI_CMD`, MCP blocks tools | ✅ done (v0.4.0) |
| **S4** | Parity: SGR 4:x/strike, DECSCUSR, kitty keyboard, OSC 8, ANSI IRM, vttest corpus, selection+copy, row-damage speed | ✅ done (v0.5.0) |
| **S5** | Clickable OSC 8 links (`TADD_OPEN_CMD`), mode 2026 frame deferral in the daemon, live-screen drag selection + copy, `taddctl links`, MCP snapshot links | ✅ done (v0.6.0) |
| **S6** | Reflow on resize (primary screen), basic IME, deterministic fuzz corpus, budget gate, work-day dogfood, selection reset | ✅ done (v0.7.0) |
| **S7** | Mouse reporting to apps (1000/1002/1003/1006 SGR+legacy), Alt/Shift-drag local select, kitty bit2, VT parity round 3 (RIS/trailing SGR/DECAWM/REP/DA) | ✅ done (v0.8.0) |
| **S8** | OSC 52 opt-in clipboard (`TADD_OSC52=1`), scroll-view refresh on resize, block journal `/` filter, split camera keeps new pane visible | ✅ done (v0.9.0) |
| **S9** | Sixel/kitty graphics, ligatures, live IME with a real input method, key-encoder migration to `pkg/vt` (sanguis-5 GO: close 5 semantic cases), Screen-API adapter shim `tadd-vt → pkg/vt` | ⏳ next |

## Honest limits

Read [`LIMITATIONS.md`](LIMITATIONS.md) before trusting anything. Highlights: no reflow on resize;
no IME / clipboard / mouse text selection; scroll view is read-only (no yank); scrollback is capped
(5000 lines live, last 2000 restored); `clear` (`ESC[3J]`) wipes scrollback like xterm; broadcast
affects input only and is not persisted; **blocks need OSC 133 shell integration** (no markers — no
journal), the journal is in-memory only (not persisted), output capture is a simple screen/scrollback
delta (capped 500 lines / 200 KB); explain/fix need `TADD_AI_CMD` and `f` runs the first line of the
answer as-is; kitty keyboard maps the common flags (bit0/1/3; bit2 alternate keys is not
implemented, shift-only printable keys stay legacy UTF-8); clicking a link spawns `TADD_OPEN_CMD URI`
with no URI validation (banner only on spawn failure); a program that sets mode 2026 and never
clears it freezes its pane's frame events until it exits; selection is a rectangular cell range
(no double-click/auto-scroll) and does not work in the overview (< 60 % zoom); reflow applies to the
primary screen only (alt screen resets/clips on resize), scrollback copies lose OSC 8 links and
trailing blanks; IME is unit-tested only (no ibus/fcitx here); mouse reporting covers 1000/1002/1003/1006 only
(no urxvt 1015/UTF-8 1005, wheel left/right and X10 >223px cells clamp); kitty bit2 reports shifted
ASCII letters only; OSC 52 is opt-in (`TADD_OSC52=1`), targets `c`/`p` collapse to the system
clipboard, `?` gets no reply, size/UTF-8 not validated; block filter is a substring over `cmd`/`id`
(no regex); scroll-view refresh triggers on pane geometry change only; no ligatures/sixel/kitty
graphics; no reflow/IME/sixel/kitty
graphics/ligatures; `vttest` automation covers the menus listed in `docs/PARITY.md`; MCP calls block
without a read timeout; Wayland path is untested (X11 verified). Full matrix: [`docs/PARITY.md`](docs/PARITY.md).

## Provenance

Grown from the *Museum of Lost Ideas* digest (`lost-tech-museum`, `data/lost-ideas-1980s-2000s.json`
— entries `beos`, `winfs`, `xanadu`) and from `zui-tad-shell` (BTRON RO/VO model, `tad-core`,
`phosphor` visual language). A terminal as an object that can be placed on a canvas many times is
TAD/RO-VO (xanadu) + BeOS live queries + WinFS local graph, wearing a Dead Space RIG × Signalis
phosphor skin.

## License

MITPA-1.3 — see [LICENSE](LICENSE).
