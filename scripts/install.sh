#!/usr/bin/env bash
# Install CIME.
#
#   bash scripts/install.sh              # per-user (no sudo)
#   sudo bash scripts/install.sh --system # system-wide (recommended on Fedora)
#
# User-local installs can be ignored when a valid system IBus registry cache
# exists. The installer detects that case and tells you to use --system.
set -euo pipefail

MODE="user"
BUILD=1
for arg in "$@"; do
  case "$arg" in
    --system) MODE="system" ;;
    --user) MODE="user" ;;
    --no-build) BUILD=0 ;;
    -h|--help)
      sed -n '2,9p' "$0" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *)
      echo "unknown option: $arg" >&2
      exit 2
      ;;
  esac
done

if [[ "$(uname -s)" != "Linux" ]]; then
  echo "CIME's IBus engine requires Linux." >&2
  exit 1
fi

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

if [[ "$MODE" == "system" ]]; then
  if [[ "$(id -u)" != "0" ]]; then
    echo "--system must run as root: sudo bash scripts/install.sh --system" >&2
    exit 1
  fi
  PREFIX="/usr/local"
  BIN_DIR="$PREFIX/bin"
  DATA_DIR="$PREFIX/share/cime"
  # /usr/share/ibus/component is scanned by default, so discovery still works
  # on systems without a system registry cache.
  COMPONENT_DIR="/usr/share/ibus/component"
  DOC_DIR="$PREFIX/share/doc/cime"
  CONFIG_HOME="/root/.config"
else
  PREFIX="${CIME_PREFIX:-$HOME/.local}"
  if [[ "$PREFIX" != "$HOME"/* ]]; then
    echo "warning: CIME_PREFIX is outside HOME; use --system for a system install." >&2
  fi
  BIN_DIR="$PREFIX/bin"
  DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
  DATA_DIR="$DATA_HOME/cime"
  COMPONENT_DIR="$DATA_HOME/ibus/component"
  DOC_DIR="$PREFIX/share/doc/cime"
  CONFIG_HOME="${XDG_CONFIG_HOME:-$HOME/.config}"
fi

if [[ "$BUILD" == "1" ]]; then
  if ! command -v cargo >/dev/null 2>&1; then
    echo "cargo was not found. Install Rust 1.89+: https://rustup.rs" >&2
    exit 1
  fi
  TARGET_DIR="${CARGO_TARGET_DIR:-$REPO_DIR/target}"
  case "$TARGET_DIR" in
    /*) ;;
    *) TARGET_DIR="$REPO_DIR/$TARGET_DIR" ;;
  esac
  echo "Building cime-ibus..."
  (cd "$REPO_DIR" && cargo build --release --locked -p cime-ibus)
  BINARY="$TARGET_DIR/release/cime-ibus"
else
  BINARY="${CIME_IBUS_BIN:-${CARGO_TARGET_DIR:-$REPO_DIR/target}/release/cime-ibus}"
  case "$BINARY" in
    /*) ;;
    *) BINARY="$REPO_DIR/$BINARY" ;;
  esac
fi

if [[ ! -x "$BINARY" ]]; then
  echo "Missing $BINARY; run without --no-build." >&2
  exit 1
fi
if [[ ! -f "$REPO_DIR/data/dict.tsv" ]]; then
  echo "Missing data/dict.tsv. Generate it first:" >&2
  echo "  python3 tools/build_dict.py" >&2
  exit 1
fi

echo "Installing CIME ($MODE mode) into $PREFIX..."
mkdir -p "$BIN_DIR" "$DATA_DIR" "$COMPONENT_DIR" "$DOC_DIR"

# Replace atomically: the old engine may still be running while we upgrade.
cp "$BINARY" "$BIN_DIR/cime-ibus.new"
chmod 0755 "$BIN_DIR/cime-ibus.new"
mv -f "$BIN_DIR/cime-ibus.new" "$BIN_DIR/cime-ibus"

cp "$REPO_DIR/data/dict.tsv" "$DATA_DIR/dict.tsv.new"
chmod 0644 "$DATA_DIR/dict.tsv.new"
mv -f "$DATA_DIR/dict.tsv.new" "$DATA_DIR/dict.tsv"

# A prebuilt index removes the 500k-line TSV parse from every engine start.
# If it cannot be built, the TSV remains a fully supported fallback.
DICT_FILE="$DATA_DIR/dict.tsv"
if timeout 120 "$BIN_DIR/cime-ibus" --build-index "$DATA_DIR/dict.tsv" "$DATA_DIR/dict.idx.new" >/dev/null 2>&1 \
  && [[ -s "$DATA_DIR/dict.idx.new" ]]; then
  chmod 0644 "$DATA_DIR/dict.idx.new"
  mv -f "$DATA_DIR/dict.idx.new" "$DATA_DIR/dict.idx"
  DICT_FILE="$DATA_DIR/dict.idx"
else
  rm -f "$DATA_DIR/dict.idx.new"
  echo "warning: could not build the dictionary index; using the TSV instead." >&2
fi

# Installed copies must carry the license and data attribution.
for file in LICENSE data/NOTICE.md data/SOURCES.md data/LICENSE-CC-BY-SA-4.0; do
  if [[ -f "$REPO_DIR/$file" ]]; then
    cp "$REPO_DIR/$file" "$DOC_DIR/$(basename "$file")"
    chmod 0644 "$DOC_DIR/$(basename "$file")"
  fi
done

# Generate the component XML with the final, absolute executable path.
"$BIN_DIR/cime-ibus" --print-component-xml > "$COMPONENT_DIR/cime.xml.new"
mv -f "$COMPONENT_DIR/cime.xml.new" "$COMPONENT_DIR/cime.xml"

if [[ "$MODE" == "system" ]]; then
  COMPONENT_PATH="$COMPONENT_DIR"
else
  COMPONENT_PATH="$COMPONENT_DIR:/usr/share/ibus/component"
fi
if [[ -n "${IBUS_COMPONENT_PATH:-}" ]]; then
  COMPONENT_PATH="$COMPONENT_PATH:$IBUS_COMPONENT_PATH"
fi

if [[ "$MODE" == "system" ]]; then
  # The system cache is what the daemon reads on a typical Fedora/Ubuntu
  # install. Refresh it instead of relying on the user cache.
  if command -v ibus >/dev/null 2>&1; then
    echo "Refreshing the system IBus registry cache..."
    if ! IBUS_COMPONENT_PATH="$COMPONENT_PATH" timeout 30 ibus write-cache --system; then
      echo "warning: 'ibus write-cache --system' failed; component discovery may not work." >&2
    fi
  else
    echo "warning: ibus was not found. Install IBus before adding CIME as an input source." >&2
  fi
else
  # User mode: persist the component path and an absolute dictionary path.
  PERSISTED=0
  if command -v systemctl >/dev/null 2>&1 && systemctl --user show-environment >/dev/null 2>&1; then
    UNITS=(
      "org.freedesktop.IBus.session.GNOME.service"
      "org.freedesktop.IBus.session.generic.service"
      "ibus.service"
    )
    ACTIVE_UNIT=""
    for unit in "${UNITS[@]}"; do
      if systemctl --user is-active --quiet "$unit" 2>/dev/null; then
        ACTIVE_UNIT="$unit"
        break
      fi
    done
    if [[ -z "$ACTIVE_UNIT" ]]; then
      for unit in "${UNITS[@]}"; do
        if systemctl --user cat "$unit" >/dev/null 2>&1; then
          ACTIVE_UNIT="$unit"
          break
        fi
      done
    fi
    if [[ -n "$ACTIVE_UNIT" ]]; then
      dropin="$CONFIG_HOME/systemd/user/$ACTIVE_UNIT.d/cime.conf"
      mkdir -p "$(dirname "$dropin")"
      cat > "$dropin" <<EOF
[Service]
Environment="IBUS_COMPONENT_PATH=$COMPONENT_PATH"
Environment="CIME_DICT=$DICT_FILE"
EOF
      systemctl --user daemon-reload >/dev/null 2>&1 || true
      systemctl --user try-restart "$ACTIVE_UNIT" >/dev/null 2>&1 || true
      PERSISTED=1
      echo "IBus daemon environment updated: $dropin"
    fi
  fi

  if [[ "$PERSISTED" == "0" ]]; then
    mkdir -p "$CONFIG_HOME/environment.d"
    cat > "$CONFIG_HOME/environment.d/90-cime.conf" <<EOF
IBUS_COMPONENT_PATH="$COMPONENT_PATH"
CIME_DICT="$DICT_FILE"
EOF
    echo "IBus environment written to $CONFIG_HOME/environment.d/90-cime.conf"
    echo "You may need to log out and back in so the daemon reads it."
  fi

  if command -v ibus >/dev/null 2>&1; then
    echo "Refreshing the user IBus registry cache..."
    IBUS_COMPONENT_PATH="$COMPONENT_PATH" timeout 20 ibus write-cache >/dev/null 2>&1 || true
  fi

  if [[ -f /var/cache/ibus/bus/registry ]]; then
    echo
    echo "WARNING: a system IBus registry cache exists at /var/cache/ibus/bus/registry." >&2
    echo "User-local components can be ignored in that situation. If CIME does not" >&2
    echo "appear in GNOME/KDE, rerun with: sudo bash scripts/install.sh --system" >&2
  fi
fi

CACHE_FILE="${XDG_CACHE_HOME:-$HOME/.cache}/ibus/bus/registry"
if [[ "$MODE" == "system" ]]; then
  CACHE_FILE="/var/cache/ibus/bus/registry"
fi
if [[ -f "$CACHE_FILE" ]] && ! grep -aqi cime "$CACHE_FILE"; then
  echo "warning: the IBus registry cache does not list CIME yet; check 'ibus list-engine' after a restart." >&2
fi

# Best-effort restart only when a daemon is already running.
if command -v ibus >/dev/null 2>&1 && command -v pgrep >/dev/null 2>&1 \
   && pgrep -x ibus-daemon >/dev/null 2>&1; then
  timeout 10 ibus restart >/dev/null 2>&1 || true
fi

cat <<EOF

CIME is installed ($MODE mode).

  engine     $BIN_DIR/cime-ibus
  dictionary $DATA_DIR/dict.tsv
  component  $COMPONENT_DIR/cime.xml
  notices    $DOC_DIR

Next step:
  Settings -> Keyboard -> Input Sources -> + -> Chinese -> CIME 拼音
  (or add ('ibus','cime') to your existing gsettings input-source list)

Switch input sources with Super+Space. If CIME does not appear:
  - user mode: log out and back in once; if a system IBus cache exists, use
    sudo bash scripts/install.sh --system
  - system mode: restart the session or run ibus restart

EOF

if [[ "$MODE" == "system" ]]; then
  echo "Uninstall: sudo bash scripts/uninstall.sh --system"
else
  echo "Uninstall: bash scripts/uninstall.sh --purge"
fi
