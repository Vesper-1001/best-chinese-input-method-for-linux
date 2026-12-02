#!/usr/bin/env bash
# Remove CIME. User mode keeps the dictionary and learning data unless
# --purge is passed. System mode removes the system installation.
set -euo pipefail

MODE="user"
PURGE=0
for arg in "$@"; do
  case "$arg" in
    --system) MODE="system" ;;
    --user) MODE="user" ;;
    --purge) PURGE=1 ;;
    -h|--help)
      echo "usage: sudo bash scripts/uninstall.sh [--system] [--purge]"
      exit 0
      ;;
    *)
      echo "unknown option: $arg" >&2
      exit 2
      ;;
  esac
done

if [[ "$MODE" == "system" ]]; then
  if [[ "$(id -u)" != "0" ]]; then
    echo "--system must run as root: sudo bash scripts/uninstall.sh --system" >&2
    exit 1
  fi
  PREFIX="/usr/local"
  BIN_DIR="$PREFIX/bin"
  DATA_DIR="$PREFIX/share/cime"
  COMPONENT_DIR="$PREFIX/share/ibus/component"
  DOC_DIR="$PREFIX/share/doc/cime"
  CONFIG_HOME="/root/.config"
else
  PREFIX="${CIME_PREFIX:-$HOME/.local}"
  BIN_DIR="$PREFIX/bin"
  DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
  DATA_DIR="$DATA_HOME/cime"
  COMPONENT_DIR="$DATA_HOME/ibus/component"
  DOC_DIR="$PREFIX/share/doc/cime"
  CONFIG_HOME="${XDG_CONFIG_HOME:-$HOME/.config}"
fi

rm -f "$BIN_DIR/cime-ibus"
rm -f "$COMPONENT_DIR/cime.xml"
rm -rf "$DOC_DIR"

if [[ "$MODE" == "system" ]]; then
  if [[ "$PURGE" == "1" ]]; then
    rm -rf "$DATA_DIR"
  fi
else
  for dropin in "$CONFIG_HOME"/systemd/user/*.service.d/cime.conf; do
    [[ -e "$dropin" ]] && rm -f "$dropin"
  done
  rm -f "$CONFIG_HOME/environment.d/90-cime.conf"

  if [[ "$PURGE" == "1" ]]; then
    rm -rf "$DATA_DIR"
  fi
fi

if command -v systemctl >/dev/null 2>&1; then
  systemctl --user daemon-reload >/dev/null 2>&1 || true
fi

if command -v ibus >/dev/null 2>&1; then
  if [[ "$MODE" == "system" ]]; then
    timeout 20 ibus write-cache --system >/dev/null 2>&1 || true
  else
    timeout 20 ibus write-cache >/dev/null 2>&1 || true
  fi
  if command -v pgrep >/dev/null 2>&1 && pgrep -x ibus-daemon >/dev/null 2>&1; then
    timeout 10 ibus restart >/dev/null 2>&1 || true
  fi
fi

if [[ "$MODE" == "system" ]]; then
  echo "CIME was removed system-wide."
else
  echo "CIME was removed for this user."
  if [[ "$PURGE" != "1" ]]; then
    echo "Dictionary and learning data remain in $DATA_DIR; use --purge to remove them."
  fi
fi
echo "You may also remove 'CIME 拼音' from your input sources."
