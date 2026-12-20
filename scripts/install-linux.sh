#!/usr/bin/env bash
# KUMO Studio installer for Linux (installs the static musl binary to ~/.local/bin)
# Usage: curl -fsSL https://raw.githubusercontent.com/khiyarusa/kumo/main/scripts/install-linux.sh | bash
set -euo pipefail
repo="${KUMO_REPO:-khiyarusa/kumo}"
dest="${KUMO_INSTALL_DIR:-$HOME/.local/bin}"
mkdir -p "$dest"
command -v curl >/dev/null || { echo "curl is required"; exit 1; }
url=$(curl -fsSL "https://api.github.com/repos/$repo/releases/latest" \
  | grep -o 'https://[^"]*kumo-linux-x86_64' | head -1 || true)
if [ -z "$url" ]; then
  echo "Could not find kumo-linux-x86_64 in the latest GitHub release." >&2
  exit 1
fi
tmp="$(mktemp)"
echo "Downloading $url ..."
curl -fL "$url" -o "$tmp"
chmod +x "$tmp"
mv -f "$tmp" "$dest/kumo"
echo "Installed: $dest/kumo ($("$dest/kumo" --version))"
case ":$PATH:" in
  *":$dest:"*) ;;
  *) echo "Add this to your shell profile: export PATH=\"$dest:\$PATH\"" ;;
esac
echo "Try: kumo demo   •   kumo studio   •   kumo novel book.epub"
