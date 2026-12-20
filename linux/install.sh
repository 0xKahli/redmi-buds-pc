#!/bin/bash
# Build and install for the current user (no root needed).
# ./install.sh --uninstall removes it again.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"

bin="$HOME/.local/bin/redmibuds"
share="${XDG_DATA_HOME:-$HOME/.local/share}"
desktop="$share/applications/redmibuds.desktop"
icon="$share/icons/hicolor/scalable/apps/redmibuds.svg"

if [ "${1:-}" = --uninstall ]; then
    rm -f "$bin" "$desktop" "$icon"
    echo "Removed."
    exit 0
fi

command -v cargo >/dev/null || { echo "Rust is missing: sudo pacman -S --needed rust base-devel" >&2; exit 1; }
cargo build --release --locked
install -Dm755 target/release/redmibuds "$bin"
install -Dm644 data/redmibuds.svg "$icon"
mkdir -p "$(dirname "$desktop")"
# Launchers may not have ~/.local/bin in PATH, so use the full path.
sed "s|^Exec=.*|Exec=\"$bin\"|" data/redmibuds.desktop > "$desktop"
echo "Installed. Open 'Redmi Buds' from your launcher, or run: redmibuds"
