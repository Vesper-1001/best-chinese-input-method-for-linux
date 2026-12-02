#!/usr/bin/env bash
# Linux-only protocol test for the IBus engine.
#
# Starts a private D-Bus session, runs cime-ibus against it, creates an engine
# through the Factory interface, types "nihao", presses space, and checks that
# CommitText contains 你好.
set -euo pipefail

XDG_RUNTIME_DIR="$(mktemp -d)"
export XDG_RUNTIME_DIR
chmod 700 "$XDG_RUNTIME_DIR"
trap 'rm -rf "$XDG_RUNTIME_DIR"' EXIT

BIN="${CIME_IBUS_BIN:-$PWD/target/release/cime-ibus}"
DICT="${CIME_DICT:-$PWD/data/seed.tsv}"

if [[ ! -x "$BIN" ]]; then
  echo "missing engine binary: $BIN" >&2
  exit 1
fi
if [[ ! -f "$DICT" ]]; then
  echo "missing dictionary: $DICT" >&2
  exit 1
fi
command -v dbus-run-session >/dev/null || { echo "install dbus" >&2; exit 1; }
command -v gdbus >/dev/null || { echo "install libglib2.0-bin" >&2; exit 1; }

export CIME_IBUS_BIN="$BIN"
export CIME_DICT="$DICT"

dbus-run-session -- bash -s <<'INNER'
set -euo pipefail

export IBUS_ADDRESS="$DBUS_SESSION_BUS_ADDRESS"
"$CIME_IBUS_BIN" --ibus >/tmp/cime-ibus.log 2>&1 &
ENGINE_PID=$!
MONITOR_PID=""
cleanup() {
  [[ -n "$MONITOR_PID" ]] && kill "$MONITOR_PID" 2>/dev/null || true
  kill "$ENGINE_PID" 2>/dev/null || true
}
trap cleanup EXIT

for _ in $(seq 1 100); do
  if gdbus introspect --address "$IBUS_ADDRESS" \
       --dest io.github.vesper.CIME \
       --object-path /org/freedesktop/IBus/Factory >/dev/null 2>&1; then
    break
  fi
  sleep 0.1
done

if ! gdbus introspect --address "$IBUS_ADDRESS" \
      --dest io.github.vesper.CIME \
      --object-path /org/freedesktop/IBus/Factory >/dev/null 2>&1; then
  echo "engine did not register its factory" >&2
  cat /tmp/cime-ibus.log >&2 || true
  exit 1
fi

gdbus monitor --address "$IBUS_ADDRESS" --dest io.github.vesper.CIME \
  >/tmp/cime-signals.log 2>&1 &
MONITOR_PID=$!
sleep 0.2

RAW_ENGINE="$(gdbus call --address "$IBUS_ADDRESS" \
  --dest io.github.vesper.CIME \
  --object-path /org/freedesktop/IBus/Factory \
  --method org.freedesktop.IBus.Factory.CreateEngine cime)"
# gdbus prints object paths as `(objectpath '/...',)` on recent GLib and as
# `('/...',)` on older versions. Accept both.
ENGINE_PATH="$(printf '%s\n' "$RAW_ENGINE" | sed -E "s/.*objectpath '([^']+)'.*/\1/")"
if [[ "$ENGINE_PATH" == "$RAW_ENGINE" ]]; then
  ENGINE_PATH="$(printf '%s\n' "$RAW_ENGINE" | sed -E "s/^\('([^']+)',\)$/\1/")"
fi
echo "engine object: $ENGINE_PATH"
[[ -n "$ENGINE_PATH" && "$ENGINE_PATH" != "$RAW_ENGINE" ]]

# n i h a o <space>
for keyval in 0x6e 0x69 0x68 0x61 0x6f 0x20; do
  gdbus call --address "$IBUS_ADDRESS" \
    --dest io.github.vesper.CIME \
    --object-path "$ENGINE_PATH" \
    --method org.freedesktop.IBus.Engine.ProcessKeyEvent "$keyval" 0 0 >/dev/null
done
sleep 0.5

echo "=== engine signals ==="
cat /tmp/cime-signals.log

if ! grep -q "你好" /tmp/cime-signals.log; then
  echo "FAIL: CommitText did not contain 你好" >&2
  cat /tmp/cime-ibus.log >&2 || true
  exit 1
fi

echo "PASS: nihao + space committed 你好"
INNER
