#!/usr/bin/env bash
# Linux-only smoke test: start a private IBus daemon under Xvfb, make it
# discover CIME, and activate the engine.
#
# Usage:
#   CIME_IBUS_BIN=target/release/cime-ibus bash tools/ibus-smoke-test.sh
set -euo pipefail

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
"$BIN" --print-component-xml > "$COMPONENT_DIR/cime.xml"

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
ibus engine cime

echo "=== creating an input context ==="
ADDRESS="$(ibus address)"
gdbus call --address "$ADDRESS" \
  --dest org.freedesktop.IBus \
  --object-path /org/freedesktop/IBus \
  --method org.freedesktop.IBus.CreateInputContext smoke-test || true

sleep 2
echo "=== processes ==="
pgrep -a cime-ibus || echo "(cime-ibus not running)"
pgrep -a ibus-daemon || true

echo "=== daemon log ==="
tail -30 /tmp/ibus-daemon.log || true

ibus exit >/dev/null 2>&1 || true
INNER
