#!/usr/bin/env bash
# Linux-only lifecycle test: the engine must start, stay alive while the IBus
# bus exists, and exit when that bus disappears.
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
if [[ ! -x "$BIN" ]]; then echo "missing engine binary: $BIN" >&2; exit 1; fi
if [[ ! -f "$DICT" ]]; then echo "missing dictionary: $DICT" >&2; exit 1; fi
command -v dbus-run-session >/dev/null || { echo "install dbus" >&2; exit 1; }
command -v gdbus >/dev/null || { echo "install libglib2.0-bin" >&2; exit 1; }

export CIME_IBUS_BIN="$BIN"
export CIME_DICT="$DICT"
PID_FILE="$TEST_HOME/engine.pid"
LOG_FILE="$TEST_HOME/engine.log"
export PID_FILE LOG_FILE

dbus-run-session -- bash -s <<'INNER'
set -euo pipefail
export IBUS_ADDRESS="$DBUS_SESSION_BUS_ADDRESS"
nohup "$CIME_IBUS_BIN" --ibus >"$LOG_FILE" 2>&1 &
echo $! >"$PID_FILE"

# Prove the engine connected before the bus is allowed to close.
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
  echo "FAIL: engine did not connect" >&2
  cat "$LOG_FILE" >&2 || true
  exit 1
fi
ENGINE_PID="$(cat "$PID_FILE")"
kill -0 "$ENGINE_PID" 2>/dev/null || { echo "FAIL: engine exited early" >&2; cat "$LOG_FILE" >&2; exit 1; }
INNER

ENGINE_PID="$(cat "$PID_FILE")"
for _ in $(seq 1 50); do
  if ! kill -0 "$ENGINE_PID" 2>/dev/null; then
    echo "PASS: engine started, then exited when the IBus bus closed"
    exit 0
  fi
  sleep 0.1
done

echo "FAIL: engine survived bus shutdown (pid $ENGINE_PID)" >&2
cat "$LOG_FILE" >&2 || true
kill "$ENGINE_PID" 2>/dev/null || true
exit 1
