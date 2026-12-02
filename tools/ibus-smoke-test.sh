#!/usr/bin/env bash
# Linux-only integration test: start a private IBus daemon under Xvfb in an
# isolated HOME, make it discover CIME, focus an input context, and require a
# new cime-ibus process.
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
command -v xvfb-run >/dev/null || { echo "install xvfb" >&2; exit 1; }
command -v ibus-daemon >/dev/null || { echo "install ibus" >&2; exit 1; }
command -v dbus-run-session >/dev/null || { echo "install dbus" >&2; exit 1; }
command -v gdbus >/dev/null || { echo "install libglib2.0-bin" >&2; exit 1; }

COMPONENT_DIR="$TEST_HOME/components"
mkdir -p "$COMPONENT_DIR"
if [[ -n "${CIME_COMPONENT_XML:-}" ]]; then
  cp "$CIME_COMPONENT_XML" "$COMPONENT_DIR/cime.xml"
else
  "$BIN" --print-component-xml >"$COMPONENT_DIR/cime.xml"
fi

export CIME_IBUS_BIN="$BIN"
export CIME_DICT="$DICT"
export IBUS_COMPONENT_PATH="$COMPONENT_DIR:/usr/share/ibus/component"

# The daemon reads the cache; refresh it inside the isolated HOME.
if command -v ibus >/dev/null 2>&1; then
  IBUS_COMPONENT_PATH="$IBUS_COMPONENT_PATH" ibus write-cache >/dev/null 2>&1 || true
fi

xvfb-run -a dbus-run-session -- bash -s <<'INNER'
set -euo pipefail

ibus-daemon --panel=disable --config=disable --desktop=GNOME --cache=refresh -drx \
  >"$TEST_HOME/ibus-daemon.log" 2>&1

for _ in $(seq 1 50); do
  if ibus list-engine 2>/dev/null | grep -qi cime; then
    break
  fi
  sleep 0.1
done

echo "=== engines matching cime ==="
if ! ibus list-engine 2>&1 | grep -i cime; then
  echo "FAIL: CIME not found in the IBus registry" >&2
  ibus list-engine 2>&1 | head -30 >&2
  exit 1
fi

echo "=== activating cime (best effort in a headless session) ==="
BEFORE_PIDS="$(pgrep -f 'cime-ibus.*--ibus' 2>/dev/null || true)"
ibus engine cime 2>&1 || echo "(global engine activation unavailable)"

echo "=== creating and focusing an input context ==="
ADDRESS="$(ibus address)"
CONTEXT_RAW="$(gdbus call --address "$ADDRESS" \
  --dest org.freedesktop.IBus \
  --object-path /org/freedesktop/IBus \
  --method org.freedesktop.IBus.CreateInputContext smoke-test)"
echo "$CONTEXT_RAW"
CONTEXT_PATH="$(printf '%s\n' "$CONTEXT_RAW" | sed -E "s/.*objectpath '([^']+)'.*/\1/")"
if [[ -z "$CONTEXT_PATH" || "$CONTEXT_PATH" == "$CONTEXT_RAW" ]]; then
  echo "FAIL: could not parse input-context object path" >&2
  exit 1
fi
if ! gdbus call --address "$ADDRESS" \
  --dest org.freedesktop.IBus \
  --object-path "$CONTEXT_PATH" \
  --method org.freedesktop.IBus.InputContext.FocusIn >/dev/null 2>&1; then
  echo "(FocusIn is unavailable in this headless session; checking process spawn anyway)"
fi

for _ in $(seq 1 50); do
  AFTER_PIDS="$(pgrep -f 'cime-ibus.*--ibus' 2>/dev/null || true)"
  if [[ -n "$AFTER_PIDS" && "$AFTER_PIDS" != "$BEFORE_PIDS" ]]; then
    break
  fi
  sleep 0.1
done

echo "=== processes ==="
printf '%s\n' "$AFTER_PIDS" | sed '/^$/d'
echo "=== daemon log ==="
tail -30 "$TEST_HOME/ibus-daemon.log" || true

if [[ -z "$AFTER_PIDS" || "$AFTER_PIDS" == "$BEFORE_PIDS" ]]; then
  echo "FAIL: IBus did not spawn a new cime-ibus process" >&2
  exit 1
fi

NEW_PIDS="$(comm -13 \
  <(printf '%s\n' "$BEFORE_PIDS" | sed '/^$/d' | sort) \
  <(printf '%s\n' "$AFTER_PIDS" | sed '/^$/d' | sort) | tr '\n' ' ')"
for pid in $NEW_PIDS; do
  kill "$pid" 2>/dev/null || true
done
ibus exit >/dev/null 2>&1 || true

echo "PASS: IBus discovered CIME and spawned cime-ibus"
INNER
