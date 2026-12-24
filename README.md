<div align="center">

<img src="docs/banner.svg" alt="tadd — terminal as an infinite canvas of sessions" width="100%">

# tadd

**A terminal daemon and infinite-canvas client: panes live on a 2D world, sessions behave like tmux on max, and AI agents drive it over MCP.**

[![tests](https://img.shields.io/badge/tests-189%20passing-brightgreen)](#verified-by-running-it)
[![version](https://img.shields.io/badge/version-0.3.0-orange)](CHANGELOG.md)
[![License: MITPA-1.3](https://img.shields.io/badge/license-MITPA--1.3-red.svg)](LICENSE)
[![rust](https://img.shields.io/badge/rust-stable-orange)](Cargo.toml)
[![platform](https://img.shields.io/badge/platform-Linux%20%C2%B7%20X11%20%C2%B7%20Wayland-lightgrey)](#build--run)
[![mcp](https://img.shields.io/badge/MCP-stdio%20%C2%B7%2013%20tools-ffb000)](#-mcp-for-ai-agents)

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
* **AI-ready by design.** All state is machine-readable over a Unix socket (JSON-RPC): panes,
  geometry, focus, camera, broadcast set, screen snapshots, search, waits. A bundled stdio
  **MCP server** (`tadd-mcp`, 13 tools) lets any agent inspect, type, run, wait, split, search and
  broadcast in a real terminal — no screen scraping.
* **Zero GPU, zero cloud, zero accounts.** CPU renderer (`winit` + `softbuffer` + `ab_glyph`),
  own VT500 parser, own screen model, own protocol. Nothing phones home.

## Screenshots

| | |
|---|---|
| ![demo canvas](shots/s1-demo-calm.png) | ![scroll view](shots/s2-scroll-top.png) |
| **Canvas** — 4 panes, live text, focus ring, cluster, minimap, HUD (`--theme calm`) | **Scroll view** — `Ctrl+B [` snapshots the scrollback, `[SCROLL 1/41]`, cursor hidden |
| ![search overlay](shots/s2-search.png) | ![overview](shots/s1-fit-overview.png) |
| **Search** — `Ctrl+B /`, `SB-37` → `matches 1 / total 1`, Enter jumps and highlights | **Overview** — `F1` / zoom < 60 %: live thumbnails, statuses, CPU bars |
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
| `n` / `\|` | split right | `[` | scroll view (snapshots scrollback) |
| `d` / `-` | split down | `/` | search overlay → jump to match |
| `x` | close pane | `s` | broadcast input to the focused pane's cluster |
| `h/j/k/l`, arrows | directional focus | `b` / `B` | save bookmark `bN` / jump to next bookmark |
| `Tab`, `o` | next pane | `u` | undelete last closed pane |
| `z`, `F2` | present (fit focused pane / restore) | `c` | center camera on focused pane |
| `m`, `F1` | fit all panes | `0` | zoom 100 % |
| `Space` | next zoom step | `?` | help overlay |
| `Esc` | cancel prefix | | |

In scroll view: `j/k`, `PageUp/PageDown`, `g/G`, `q`/`Esc`/`Enter`. In search overlay: type,
`Backspace`, `Enter` (search), `j/k` (select), `Enter` (jump), `Esc` (close).

**Mouse:** click a pane to focus; drag its title bar to move; drag the right/bottom edge or corner
to resize; drag empty canvas to pan; wheel pans (3 cells), `Shift`+wheel pans horizontally,
`Ctrl`+wheel zooms around the cursor; click the minimap to jump; double-click empty canvas to fit
all. Themes: `--theme calm` (default) and `--theme rig` (amber monochrome + scanlines).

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
| [`crates/tadd-vt`](crates/tadd-vt) | VT500 parser + screen cells (SGR/256/truecolor, alt-screen, scroll regions, UTF-8, wide chars, OSC title/cwd/133, DA/DSR, `restore_lines`) | 70 |
| [`crates/tadd-proto`](crates/tadd-proto) | JSON-RPC v3 wire types (Frame, Snapshot, World, Camera, Stats, Recipe, Search …) | — |
| [`crates/tadd`](crates/tadd) | daemon: multi-pane world, PTY sessions, broadcast fan-out, search, recipes, undelete, stats, persistence | 8 |
| [`crates/taddctl`](crates/taddctl) | CLI client for every RPC method | — |
| [`crates/tadterm`](crates/tadterm) | winit + softbuffer + ab_glyph CPU canvas renderer, prefix keys, mouse, scroll view, search overlay, themes | 71 |
| [`crates/tadd-mcp`](crates/tadd-mcp) | stdio MCP server, 13 tools | 40 |

Design docs: [`docs/CONCEPT.md`](docs/CONCEPT.md) (infinite canvas + tmux-max + AI-ready),
[`docs/S0.md`](docs/S0.md) (core + window), [`docs/S1.md`](docs/S1.md) (canvas),
[`docs/S2.md`](docs/S2.md) (sessions max + MCP).

## Verified by running it

```bash
cargo test --workspace        # 189 tests, 0 failed; zero warnings
bash scripts/smoke_s0.sh      # SMOKE OK   — bash session, echo, scrollback, resize, signal, kill
bash scripts/smoke_apps.sh    # APPS OK    — fish 4.9.3, vim -u NONE, htop
bash scripts/smoke_s1.sh      # SMOKE_S1 OK — splits, stty size, attention, exit code, stats, persistence
bash scripts/smoke_s2.sh      # SMOKE_S2 OK — broadcast, search, recipes, cold restore, undelete
bash scripts/test_mcp.sh      # MCP TEST OK — real daemon + tadd-mcp over stdio
bash scripts/e2e_s1.sh        # E2E_S1 OK  — live window on DISPLAY=:0: prefix, split, fit, wheel
bash scripts/e2e_s2.sh        # E2E_S2 OK  — live: scroll view, search jump, sync fan-out, bookmarks, undelete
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
| **S3** | Command-block journal via OSC 133 (cmd/cwd/exit/duration/output), Ask / Explain / Fix / Rerun, agent loop | ⏳ next |
| **S4** | `vttest` corpus, IME, kitty keyboard/graphics, latency gates, week of dogfooding | ⏳ |

## Honest limits

Read [`LIMITATIONS.md`](LIMITATIONS.md) before trusting anything. Highlights: no reflow on resize;
no IME / clipboard / mouse text selection; scroll view is read-only (no yank); scrollback is capped
(5000 lines live, last 2000 restored); `clear` (`ESC[3J`) wipes scrollback like xterm; broadcast
affects input only and is not persisted; MCP calls block without a read timeout; Wayland path is
untested (X11 verified); no `vttest` corpus yet.

## Provenance

Grown from the *Museum of Lost Ideas* digest (`lost-tech-museum`, `data/lost-ideas-1980s-2000s.json`
— entries `beos`, `winfs`, `xanadu`) and from `zui-tad-shell` (BTRON RO/VO model, `tad-core`,
`phosphor` visual language). A terminal as an object that can be placed on a canvas many times is
TAD/RO-VO (xanadu) + BeOS live queries + WinFS local graph, wearing a Dead Space RIG × Signalis
phosphor skin.

## License

MITPA-1.3 — see [LICENSE](LICENSE).
