#!/usr/bin/env bash
# Linux-only smoke test: start a private IBus daemon under Xvfb, make it
# discover CIME, and activate the engine.
#
# Usage:
#   CIME_IBUS_BIN=target/release/cime-ibus bash tools/ibus-smoke-test.sh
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
command -v xvfb-run >/dev/null || { echo "install xvfb" >&2; exit 1; }
command -v ibus-daemon >/dev/null || { echo "install ibus" >&2; exit 1; }

COMPONENT_DIR="$(mktemp -d)"
trap 'rm -rf "$COMPONENT_DIR"' EXIT
if [[ -n "${CIME_COMPONENT_XML:-}" ]]; then
  cp "$CIME_COMPONENT_XML" "$COMPONENT_DIR/cime.xml"
else
  "$BIN" --print-component-xml > "$COMPONENT_DIR/cime.xml"
fi

export CIME_DICT="$DICT"
export IBUS_COMPONENT_PATH="$COMPONENT_DIR:/usr/share/ibus/component"

# Refresh the registry cache before the daemon starts so a stale user cache
# cannot hide the component.
if command -v ibus >/dev/null 2>&1; then
  IBUS_COMPONENT_PATH="$IBUS_COMPONENT_PATH" ibus write-cache >/dev/null 2>&1 || true
fi

xvfb-run -a dbus-run-session -- bash -s <<'INNER'
set -euo pipefail

ibus-daemon --panel=disable --config=disable --desktop=GNOME -drx >/tmp/ibus-daemon.log 2>&1
sleep 2

echo "=== engines matching cime ==="
if ! ibus list-engine 2>&1 | grep -i cime; then
  echo "CIME NOT FOUND"
  ibus list-engine 2>&1 | head -30
  exit 1
fi

echo "=== activating cime ==="
BEFORE_PIDS="$(pgrep -f 'cime-ibus.*--ibus' 2>/dev/null || true)"
ibus engine cime

echo "=== creating an input context ==="
ADDRESS="$(ibus address)"
CONTEXT_RAW="$(gdbus call --address "$ADDRESS" \
  --dest org.freedesktop.IBus \
  --object-path /org/freedesktop/IBus \
  --method org.freedesktop.IBus.CreateInputContext smoke-test || true)"
echo "$CONTEXT_RAW"
CONTEXT_PATH="$(printf '%s\n' "$CONTEXT_RAW" | sed -E "s/.*objectpath '([^']+)'.*/\1/")"
if [[ -n "$CONTEXT_PATH" && "$CONTEXT_PATH" != "$CONTEXT_RAW" ]]; then
  gdbus call --address "$ADDRESS" \
    --dest org.freedesktop.IBus \
    --object-path "$CONTEXT_PATH" \
    --method org.freedesktop.IBus.InputContext.FocusIn >/dev/null 2>&1 || true
fi

sleep 2
echo "=== processes ==="
AFTER_PIDS="$(pgrep -f 'cime-ibus.*--ibus' 2>/dev/null || true)"
printf '%s\n' "$AFTER_PIDS" | sed '/^$/d'
if [[ -z "$AFTER_PIDS" || "$AFTER_PIDS" == "$BEFORE_PIDS" ]]; then
  echo "FAIL: IBus did not spawn a new cime-ibus process" >&2
  exit 1
fi
NEW_PIDS="$(comm -13 \
  <(printf '%s\n' "$BEFORE_PIDS" | sed '/^$/d' | sort) \
  <(printf '%s\n' "$AFTER_PIDS" | sed '/^$/d' | sort) | tr '\n' ' ')"
pgrep -a ibus-daemon || true

echo "=== daemon log ==="
tail -30 /tmp/ibus-daemon.log || true

for pid in $NEW_PIDS; do
  kill "$pid" 2>/dev/null || true
done
ibus exit >/dev/null 2>&1 || true
INNER
