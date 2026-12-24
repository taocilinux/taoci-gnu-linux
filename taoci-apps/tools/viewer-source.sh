#!/usr/bin/env bash
# Write the Taoci Viewer source tree to DIR: Loupe 48.1 at its pinned commit, renamed, patched and themed.
# The repository carries only the changes, the upstream tree is fetched. Needs git, python3 and network.
#   viewer-source.sh DIR [--vendor]
# --vendor also unpacks the Rust crates of Cargo.lock into DIR/vendor, so the build needs no network, and writes
# DIR/crate-licences.txt with the licences of the crates that end up in the program.
set -euo pipefail
APPS="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIR="${1:?usage: viewer-source.sh DIR [--vendor]}"
COMMIT=49f380844da7f381d47a12a290de804c5cda0b05   # tag 48.1

rm -rf "$DIR"; git init -q "$DIR"; cd "$DIR"
git fetch -q --depth 1 https://gitlab.gnome.org/GNOME/loupe.git "$COMMIT"
git -c advice.detachedHead=false checkout -q FETCH_HEAD
rm -rf .git
python3 "$APPS/tools/rebrand-gnome.py" . org.gnome.Loupe org.taoci.Viewer ZZnoZZ ZZ "Image Viewer" "Taoci Viewer" >/dev/null
python3 "$APPS/tools/patch-viewer.py" .
python3 "$APPS/tools/gen-css.py" "$APPS/theme/adw.css.in" data/taoci-light.css data/taoci-dark.css
cp "$APPS/icons/org.taoci.Viewer.svg" data/icons/hicolor/scalable/apps/org.taoci.Viewer.svg

[ "${2:-}" = --vendor ] || exit 0
mkdir -p .cargo
cargo vendor --locked vendor > .cargo/config.toml   # with -q it would not print the config
cargo tree -q --offline --locked -e normal --prefix none --format '{p}|{l}|{r}' | sed 's/ (.*)|/|/' | sort -u |
while IFS='|' read -r crate licence url; do
  name="${crate% v*}"; ver="${crate##* v}"
  dir="vendor/$name"; [ -d "vendor/$name-$ver" ] && dir="vendor/$name-$ver"
  [ "$name" != loupe ] || continue
  printf '%s\n%s %s\nLicence: %s\n%s\n\n' "$(printf '=%.0s' {1..80})" "$name" "$ver" "$licence" "$url"
  find "$dir" -maxdepth 1 -type f \( -iname 'licen[cs]e*' -o -iname 'copying*' -o -iname 'copyright*' -o -iname 'notice*' \) | sort |
    while read -r f; do cat "$f"; echo; done
done > crate-licences.txt
