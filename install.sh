#!/bin/sh
set -eu

REPO="chandrilan/lumen"
ASSET="lumen-x86_64-unknown-linux-gnu.tar.gz"
CHECKSUMS="checksums.txt"
PREFIX="${PREFIX:-${HOME:?HOME must be set}/.local}"
BIN_DIR="$PREFIX/bin"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT
trap 'exit 1' HUP INT TERM

if [ "$(uname -s)" != "Linux" ]; then
  echo "Lumen unterstützt ausschließlich Linux." >&2
  exit 1
fi
if [ "$(uname -m)" != "x86_64" ]; then
  echo "Dieses Release-Installationsskript unterstützt derzeit Linux x86_64." >&2
  echo "Andere Architekturen können aus dem Quellcode gebaut werden." >&2
  exit 1
fi
for tool in curl tar sha256sum awk install; do
  command -v "$tool" >/dev/null 2>&1 || {
    echo "Benötigtes Programm fehlt: $tool" >&2
    exit 1
  }
done

BASE_URL="https://github.com/$REPO/releases/latest/download"
curl --fail --location --silent --show-error "$BASE_URL/$ASSET" -o "$TMP_DIR/$ASSET"
curl --fail --location --silent --show-error "$BASE_URL/$CHECKSUMS" -o "$TMP_DIR/$CHECKSUMS"
awk -v asset="$ASSET" '$2 == asset { print; found=1 } END { exit !found }' "$TMP_DIR/$CHECKSUMS" > "$TMP_DIR/asset.checksum" || {
  echo "Keine passende Prüfsumme im Release gefunden." >&2
  exit 1
}
(
  cd "$TMP_DIR"
  sha256sum --check --status asset.checksum
) || {
  echo "SHA-256-Prüfung fehlgeschlagen; Installation abgebrochen." >&2
  exit 1
}

mkdir "$TMP_DIR/unpacked"
tar -xzf "$TMP_DIR/$ASSET" -C "$TMP_DIR/unpacked"
[ -f "$TMP_DIR/unpacked/lumen" ] || {
  echo "Release-Archiv enthält kein lumen-Binary." >&2
  exit 1
}
mkdir -p "$BIN_DIR"
install -m 0755 "$TMP_DIR/unpacked/lumen" "$BIN_DIR/lumen"
printf 'Lumen wurde nach %s installiert.\n' "$BIN_DIR/lumen"
case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *) printf 'Hinweis: Ergänze %s zu PATH.\n' "$BIN_DIR" ;;
esac
