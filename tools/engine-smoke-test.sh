#!/usr/bin/env bash
# Linux-only protocol test for the IBus engine.
#
# Starts a private D-Bus session, runs cime-ibus against it, creates an engine
# through the Factory interface, types "nihao", presses space, and requires a
# real CommitText signal containing 你好. A lookup-table signal alone is not
# accepted as proof.
set -euo pipefail

TEST_HOME="$(mktemp -d)"
export TEST_HOME
export HOME="$TEST_HOME"
export XDG_CONFIG_HOME="$TEST_HOME/.config"
export XDG_CACHE_HOME="$TEST_HOME/.cache"
export XDG_DATA_HOME="$TEST_HOME/.local/share"
export XDG_RUNTIME_DIR="$TEST_HOME/run"
mkdir -p "$XDG_RUNTIME_DIR"
chmod 700 "$XDG_RUNTIME_DIR"
unset WAYLAND_DISPLAY 2>/dev/null || true
trap 'rm -rf "$TEST_HOME"' EXIT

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
SIGNALS="$TEST_HOME/signals.log"
ENGINE_LOG="$TEST_HOME/engine.log"
MONITOR_PID=""
ENGINE_PID=""

cleanup() {
  [[ -n "$MONITOR_PID" ]] && kill "$MONITOR_PID" 2>/dev/null || true
  [[ -n "$ENGINE_PID" ]] && kill "$ENGINE_PID" 2>/dev/null || true
}
trap cleanup EXIT

"$CIME_IBUS_BIN" --ibus >"$ENGINE_LOG" 2>&1 &
ENGINE_PID=$!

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
  cat "$ENGINE_LOG" >&2 || true
  exit 1
fi

gdbus monitor --address "$IBUS_ADDRESS" --dest io.github.vesper.CIME \
  >"$SIGNALS" 2>&1 &
MONITOR_PID=$!
sleep 0.2

RAW_ENGINE="$(gdbus call --address "$IBUS_ADDRESS" \
  --dest io.github.vesper.CIME \
  --object-path /org/freedesktop/IBus/Factory \
  --method org.freedesktop.IBus.Factory.CreateEngine cime)"
ENGINE_PATH="$(printf '%s\n' "$RAW_ENGINE" | sed -E "s/.*objectpath '([^']+)'.*/\1/")"
if [[ "$ENGINE_PATH" == "$RAW_ENGINE" ]]; then
  ENGINE_PATH="$(printf '%s\n' "$RAW_ENGINE" | sed -E "s/^\('([^']+)',\)$/\1/")"
fi
echo "engine object: $ENGINE_PATH"
[[ -n "$ENGINE_PATH" && "$ENGINE_PATH" != "$RAW_ENGINE" ]]

send_key() {
  local result
  result="$(gdbus call --address "$IBUS_ADDRESS" \
    --dest io.github.vesper.CIME \
    --object-path "$ENGINE_PATH" \
    --method org.freedesktop.IBus.Engine.ProcessKeyEvent "$1" 0 0)"
  if [[ "$result" != "(true,)" ]]; then
    echo "key $1 was not handled: $result" >&2
    exit 1
  fi
}

# n i h a o; no commit may happen before space.
for keyval in 0x6e 0x69 0x68 0x61 0x6f; do
  send_key "$keyval"
done
sleep 0.3
if grep -q 'CommitText' "$SIGNALS"; then
  echo "FAIL: a CommitText arrived before space" >&2
  cat "$SIGNALS" >&2
  exit 1
fi

send_key 0x20
sleep 0.5

echo "=== engine signals ==="
cat "$SIGNALS"

if ! grep -A8 'CommitText' "$SIGNALS" | grep -q "你好"; then
  echo "FAIL: no CommitText containing 你好" >&2
  cat "$ENGINE_LOG" >&2 || true
  exit 1
fi

echo "PASS: nihao + space produced a CommitText containing 你好"
INNER
