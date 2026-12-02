#!/usr/bin/env bash
# Install CIME for the current user (no sudo required).
set -euo pipefail

if [[ "$(uname -s)" != "Linux" ]]; then
  echo "CIME's IBus engine requires Linux." >&2
  exit 1
fi

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PREFIX="${CIME_PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"
DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
DATA_DIR="$DATA_HOME/cime"
COMPONENT_DIR="$DATA_HOME/ibus/component"

BUILD=1
if [[ "${1:-}" == "--no-build" ]]; then
  BUILD=0
fi

if [[ "$BUILD" == "1" ]]; then
  if ! command -v cargo >/dev/null 2>&1; then
    echo "cargo was not found. Install Rust first: https://rustup.rs" >&2
    exit 1
  fi
  echo "Building cime-ibus..."
  (cd "$REPO_DIR" && cargo build --release -p cime-ibus)
fi

BINARY="$REPO_DIR/target/release/cime-ibus"
if [[ ! -x "$BINARY" ]]; then
  echo "Missing $BINARY; run without --no-build." >&2
  exit 1
fi

if [[ ! -f "$REPO_DIR/data/dict.tsv" ]]; then
  if command -v python3 >/dev/null 2>&1; then
    echo "data/dict.tsv is missing; generating it..."
    (cd "$REPO_DIR" && python3 tools/build_dict.py)
  fi
fi
if [[ ! -f "$REPO_DIR/data/dict.tsv" ]]; then
  echo "Missing data/dict.tsv; run: python3 tools/build_dict.py" >&2
  exit 1
fi

echo "Installing CIME into $PREFIX..."
mkdir -p "$BIN_DIR" "$DATA_DIR" "$COMPONENT_DIR"

# Replace atomically: the old engine may still be running while we upgrade.
cp "$BINARY" "$BIN_DIR/cime-ibus.new"
chmod 0755 "$BIN_DIR/cime-ibus.new"
mv -f "$BIN_DIR/cime-ibus.new" "$BIN_DIR/cime-ibus"

cp "$REPO_DIR/data/dict.tsv" "$DATA_DIR/dict.tsv.new"
chmod 0644 "$DATA_DIR/dict.tsv.new"
mv -f "$DATA_DIR/dict.tsv.new" "$DATA_DIR/dict.tsv"

# Generate the component XML with the final, absolute executable path.
"$BIN_DIR/cime-ibus" --print-component-xml > "$COMPONENT_DIR/cime.xml.new"
mv -f "$COMPONENT_DIR/cime.xml.new" "$COMPONENT_DIR/cime.xml"

# IBus only scans /usr/share/ibus/component by default. Keep the system
# directory in the path and prepend the user directory.
SYSTEM_COMPONENT_DIR="/usr/share/ibus/component"
if command -v pkg-config >/dev/null 2>&1; then
  IBUS_DATA_DIR="$(pkg-config --variable=datadir ibus-1.0 2>/dev/null || true)"
  if [[ -n "$IBUS_DATA_DIR" ]]; then
    SYSTEM_COMPONENT_DIR="$IBUS_DATA_DIR/ibus/component"
  fi
fi

COMPONENT_PATH="$COMPONENT_DIR"
append_path() {
  local dir="$1"
  [[ -z "$dir" ]] && return 0
  case ":$COMPONENT_PATH:" in
    *":$dir:"*) ;;
    *) COMPONENT_PATH="$COMPONENT_PATH:$dir" ;;
  esac
}
append_path "$SYSTEM_COMPONENT_DIR"
if [[ -n "${IBUS_COMPONENT_PATH:-}" ]]; then
  IFS=':' read -r -a inherited <<< "$IBUS_COMPONENT_PATH"
  for dir in "${inherited[@]}"; do
    append_path "$dir"
  done
fi

if command -v ibus >/dev/null 2>&1; then
  echo "Refreshing the IBus registry cache..."
  IBUS_COMPONENT_PATH="$COMPONENT_PATH" timeout 15 ibus write-cache >/dev/null 2>&1 || true
fi

# Persist IBUS_COMPONENT_PATH for the daemon. A systemd user drop-in takes
# effect immediately; environment.d is the fallback for non-systemd sessions.
PERSISTED=0
UNITS=(
  "org.freedesktop.IBus.session.GNOME.service"
  "org.freedesktop.IBus.session.service"
  "ibus.service"
)
if command -v systemctl >/dev/null 2>&1 && systemctl --user show-environment >/dev/null 2>&1; then
  for unit in "${UNITS[@]}"; do
    if systemctl --user cat "$unit" >/dev/null 2>&1; then
      dropin="$HOME/.config/systemd/user/$unit.d/cime.conf"
      mkdir -p "$(dirname "$dropin")"
      cat > "$dropin" <<EOF
[Service]
Environment="IBUS_COMPONENT_PATH=$COMPONENT_PATH"
EOF
      systemctl --user daemon-reload
      systemctl --user try-restart "$unit" >/dev/null 2>&1 || true
      PERSISTED=1
      echo "IBus daemon environment updated: $dropin"
      break
    fi
  done
fi

if [[ "$PERSISTED" == "0" ]]; then
  mkdir -p "$HOME/.config/environment.d"
  cat > "$HOME/.config/environment.d/90-cime.conf" <<EOF
IBUS_COMPONENT_PATH="$COMPONENT_PATH"
EOF
  echo "IBus daemon environment written to ~/.config/environment.d/90-cime.conf"
fi

# Restart IBus so it picks up the component. Some sessions restart it on
# their own; this is best effort. Always bound it: `ibus restart` waits for a
# daemon that may not exist (SSH, first login, container, ...).
if command -v ibus >/dev/null 2>&1 && command -v pgrep >/dev/null 2>&1 \
   && pgrep -x ibus-daemon >/dev/null 2>&1; then
  timeout 10 ibus restart >/dev/null 2>&1 || true
fi

cat <<EOF

CIME is installed.

  engine     $BIN_DIR/cime-ibus
  dictionary $DATA_DIR/dict.tsv
  component  $COMPONENT_DIR/cime.xml

Next step:
  Settings -> Keyboard -> Input Sources -> + -> Chinese -> CIME 拼音
  (or run: gsettings set org.gnome.desktop.input-sources sources "[('xkb','us'),('ibus','cime')]")

Switch input sources with Super+Space. If CIME does not appear, log out and
back in once so the IBus daemon starts with the new component path.
EOF
