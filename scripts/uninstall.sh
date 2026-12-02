#!/usr/bin/env bash
# Remove a user-local CIME installation. User learning data is kept unless
# --purge is passed.
set -euo pipefail

PREFIX="${CIME_PREFIX:-$HOME/.local}"
DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
COMPONENT_XML="$DATA_HOME/ibus/component/cime.xml"

rm -f "$PREFIX/bin/cime-ibus"
rm -f "$COMPONENT_XML"

rm -f "$HOME/.config/systemd/user/org.freedesktop.IBus.session.GNOME.service.d/cime.conf"
rm -f "$HOME/.config/systemd/user/org.freedesktop.IBus.session.service.d/cime.conf"
rm -f "$HOME/.config/systemd/user/ibus.service.d/cime.conf"
rm -f "$HOME/.config/environment.d/90-cime.conf"

if [[ "${1:-}" == "--purge" ]]; then
  rm -rf "$DATA_HOME/cime"
  echo "Removed dictionaries and user learning data."
fi

if command -v systemctl >/dev/null 2>&1; then
  systemctl --user daemon-reload 2>/dev/null || true
fi
if command -v ibus >/dev/null 2>&1; then
  timeout 15 ibus write-cache >/dev/null 2>&1 || true
  if command -v pgrep >/dev/null 2>&1 && pgrep -x ibus-daemon >/dev/null 2>&1; then
    timeout 10 ibus restart >/dev/null 2>&1 || true
  fi
fi

echo "CIME was removed. You may also remove 'CIME 拼音' from GNOME's input sources."
