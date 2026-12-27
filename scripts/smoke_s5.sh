#!/usr/bin/env bash
# smoke_s5.sh — S5 part A: OSC 8 links in the API + DECSET 2026 frame deferral.
#   [1] OSC 8 link printed in a pane -> `snapshot --json` frame.links carries
#       the uri/len; `taddctl links [--pane N] [--json]` lists it
#   [2] mode 2026: pane prints ESC[?2026h + SLOW-1 + sleep 0.5 + SLOW-2 +
#       ESC[?2026l. A tiny python UDS subscriber must see NO `frame` event
#       while the mode is active and one current frame after the release;
#       `snapshot` shows the frozen mid-sync screen meanwhile.
#   [3] regression: smoke_s3 (and smoke_s4 quick)
# Prints `SMOKE_S5 OK`.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TADD="$ROOT/target/debug/tadd"
CTL="$ROOT/target/debug/taddctl"

if [[ ! -x "$TADD" || ! -x "$CTL" ]]; then
  echo "smoke_s5: build first: cargo build -p tadd -p taddctl" >&2
  exit 1
fi

cd "$ROOT"
TMP="$(mktemp -d /tmp/tadd-s5.XXXXXX)"
SOCK="$TMP/tadd.sock"
STATE="$TMP/world.json"
DAEMON_PID=""

cleanup() {
  if [[ -n "$DAEMON_PID" ]] && kill -0 "$DAEMON_PID" 2>/dev/null; then
    kill "$DAEMON_PID" 2>/dev/null || true
    wait "$DAEMON_PID" 2>/dev/null || true
  fi
  rm -rf "$TMP"
}
trap cleanup EXIT

ctl() { "$CTL" --sock "$SOCK" "$@"; }
json_snap() { "$CTL" --sock "$SOCK" --json snapshot; }

fail() {
  echo "SMOKE_S5 FAIL: $*" >&2
  echo "--- daemon stderr ---" >&2
  cat "$TMP/daemon.err" >&2 2>/dev/null || true
  echo "--- snapshot ---" >&2
  ctl snapshot >&2 2>/dev/null || true
  exit 1
}

wait_contains() {
  local needle="$1" tries="${2:-80}"
  for _ in $(seq 1 "$tries"); do
    if ctl snapshot 2>/dev/null | grep -qF -- "$needle"; then
      return 0
    fi
    sleep 0.1
  done
  return 1
}

echo "[0] start daemon (--shell /bin/bash)"
"$TADD" --socket "$SOCK" --state "$STATE" --shell /bin/bash --cols 80 --rows 24 \
  >"$TMP/daemon.out" 2>"$TMP/daemon.err" &
DAEMON_PID=$!
for _ in $(seq 1 100); do [[ -S "$SOCK" ]] && break; sleep 0.05; done
[[ -S "$SOCK" ]] || fail "socket $SOCK did not appear"
ctl wait --contains '$' --timeout 5000 >/dev/null || fail "no shell prompt"

echo "[1] OSC 8 link: snapshot --json frame.links + taddctl links [--pane N] [--json]"
ctl send-line 'printf "\033]8;id=s5;https://example.org/s5\aLINKTEXT\033]8;;\a\n"' >/dev/null
wait_contains "LINKTEXT" || fail "LINKTEXT did not appear in the pane"

# frame.links from `snapshot --json` must carry the URI (merged run, 8 cells).
json_snap | python3 -c '
import json, sys
d = json.load(sys.stdin)
links = d["frame"]["links"]
m = [l for l in links if l["uri"] == "https://example.org/s5"]
assert m, f"uri missing from frame.links: {links}"
l = m[0]
assert l["len"] == 8, f"expected len 8 for LINKTEXT, got {l}"
assert l["row"] >= 0 and l["col"] >= 0, l
print("snapshot --json frame.links: row=%d col=%d len=%d %s: OK"
      % (l["row"], l["col"], l["len"], l["uri"]))
' || fail "snapshot --json lacks the OSC 8 link"

# taddctl links: tab separated `row col len uri`.
LINKS_OUT="$(ctl links)"
echo "$LINKS_OUT" | awk -F'\t' '$3==8 && $4=="https://example.org/s5" {found=1} END{exit !found}' \
  || fail "taddctl links did not print the link: $LINKS_OUT"
echo "$LINKS_OUT" | awk -F'\t' '$4=="https://example.org/s5" {print "taddctl links: row=" $1 " col=" $2 " len=" $3 " " $4 ": OK"}'
# --pane 0 works too.
ctl links --pane 0 | grep -qF "https://example.org/s5" \
  || fail "taddctl links --pane 0 did not list the link"
# --json prints {pane, links:[...]}.
ctl links --json | jq -e '.links | map(select(.uri=="https://example.org/s5" and .len==8)) | length >= 1' >/dev/null \
  || fail "taddctl links --json lacks the link"
echo "taddctl links --pane 0 / --json: OK"

echo "[2] mode 2026: no frame while synchronized, one frame after ESC[?2026l"
python3 - "$SOCK" <<'PY' || fail "mode 2026 frame deferral check failed"
import json, select, socket, sys, time

SOCK = sys.argv[1]


class Conn:
    def __init__(self):
        self.s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.s.connect(SOCK)
        self.buf = b""

    def send(self, obj):
        self.s.sendall((json.dumps(obj) + "\n").encode())

    def read_line(self, timeout):
        deadline = time.time() + timeout
        while b"\n" not in self.buf:
            rem = deadline - time.time()
            if rem <= 0:
                return None
            r, _, _ = select.select([self.s], [], [], rem)
            if not r:
                return None
            chunk = self.s.recv(262144)
            if not chunk:
                return None
            self.buf += chunk
        line, _, self.buf = self.buf.partition(b"\n")
        return line.decode("utf-8", "replace")


def frame_text(d):
    cols = d.get("cols", 0)
    rows = d.get("rows", 0)
    cells = d.get("cells", [])
    out = []
    for r in range(rows):
        line = []
        for c in range(cols):
            i = r * cols + c
            if i < len(cells):
                line.append(cells[i].get("ch", " "))
        out.append("".join(line))
    return "\n".join(out)


def rpc(conn, rid, method, params):
    conn.send({"id": rid, "method": method, "params": params})
    while True:
        line = conn.read_line(5.0)
        assert line is not None, f"no response to {method}"
        m = json.loads(line)
        if m.get("event") is not None:
            continue
        if m.get("id") == rid:
            assert m.get("ok") is True, f"{method} failed: {m}"
            return m["data"]


# Subscriber: attach (response first, then frame events).
sub = Conn()
att = rpc(sub, 1, "attach", {"session": "main", "cols": 80, "rows": 24})
assert isinstance(att.get("frame"), dict), "attach without frame"

# `stty -echo` first; markers are split as 'SLOW-''1' so the echoed command
# line text can never match SLOW-1/SLOW-2.
ctl = Conn()
cmd = ("stty -echo; printf '\\033[?2026h'; printf %s 'SLOW-''1'; sleep 0.5; "
       "printf %s 'SLOW-''2'; printf '\\033[?2026l'\r")
ctl.send({"id": 1, "method": "input",
          "params": {"session": "main", "pane": 0, "data": list(cmd.encode())}})
t0 = time.time()
while True:
    line = ctl.read_line(5.0)
    assert line is not None, "no input reply"
    m = json.loads(line)
    if m.get("id") == 1:
        assert m.get("ok") is True, f"input failed: {m}"
        break

frames = []  # (t, seq, text)
mid_snapshot = None
nid = 10
snap_deadline = t0 + 0.45
while time.time() < t0 + 4.0:
    now = time.time()
    # snapshot must expose the live mid-sync screen while events are frozen
    if mid_snapshot is None and now < snap_deadline:
        nid += 1
        ctl.send({"id": nid, "method": "snapshot",
                  "params": {"session": "main", "pane": 0, "scrollback": False}})
        while True:
            line = ctl.read_line(1.0)
            if line is None:
                break
            m = json.loads(line)
            if m.get("id") == nid:
                if m.get("ok"):
                    text = frame_text(m["data"]["frame"])
                    if "SLOW-1" in text:
                        mid_snapshot = (time.time() - t0, text)
                break
    line = sub.read_line(0.03)
    if not line:
        continue
    m = json.loads(line)
    if m.get("event") != "frame":
        continue
    d = m.get("data", {})
    if d.get("pane") != 0:
        continue
    text = frame_text(d)
    frames.append((time.time() - t0, d.get("seq"), text))
    if "SLOW-1" in text and "SLOW-2" in text:
        # collect a short straggler window, then stop early
        end = time.time() + 0.2
        while time.time() < end:
            l2 = sub.read_line(0.02)
            if not l2:
                continue
            m2 = json.loads(l2)
            if m2.get("event") == "frame" and m2.get("data", {}).get("pane") == 0:
                frames.append((time.time() - t0, m2["data"].get("seq"),
                               frame_text(m2["data"])))
        break

print("mode 2026: %d frame event(s): %s" % (
    len(frames), ", ".join("t=%.2fs seq=%s" % (t, s) for t, s, _ in frames)))

assert mid_snapshot is not None, "snapshot never showed the mid-sync screen (SLOW-1)"
assert "SLOW-2" not in mid_snapshot[1], "snapshot already had SLOW-2: mid-sync window missed"
print("snapshot during freeze (t=%.2fs) shows SLOW-1, not SLOW-2: OK" % mid_snapshot[0])

early = [(t, s) for t, s, x in frames if "SLOW-1" in x and "SLOW-2" not in x]
assert not early, "frame event(s) published while 2026 was active: %r" % [
    (round(t, 2), s) for t, s in early]

both = [(t, s) for t, s, x in frames if "SLOW-1" in x and "SLOW-2" in x]
assert both, "no frame event with SLOW-1+SLOW-2 after ESC[?2026l"
assert both[0][0] >= 0.30, (
    "frame with SLOW-1+SLOW-2 arrived at t=%.2fs, before the 0.5s sync sleep ended"
    % both[0][0])
print("no frame during sync; released frame seq=%s at t=%.2fs carries SLOW-1+SLOW-2: OK"
      % (both[0][1], both[0][0]))
print("MODE2026 OK")
PY

echo "[3] regressions: smoke_s3, smoke_s4"
bash "$ROOT/scripts/smoke_s3.sh" >"$TMP/s3.out" 2>&1 || { tail -30 "$TMP/s3.out" >&2; fail "smoke_s3 failed"; }
grep -q "^SMOKE_S3 OK$" "$TMP/s3.out" || fail "smoke_s3 marker missing"
echo "smoke_s3: OK"
bash "$ROOT/scripts/smoke_s4.sh" >"$TMP/s4.out" 2>&1 || { tail -40 "$TMP/s4.out" >&2; fail "smoke_s4 failed"; }
grep -q "^SMOKE_S4 OK$" "$TMP/s4.out" || fail "smoke_s4 marker missing"
echo "smoke_s4: OK"

echo "SMOKE_S5 OK"
