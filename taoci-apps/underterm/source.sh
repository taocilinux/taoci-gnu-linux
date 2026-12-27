#!/usr/bin/env bash
# Write the underterm source tree to DIR: upstream at its pinned commit, with Taoci's patch, settings and colours.
# The repository carries only the changes, the upstream tree is fetched. Needs git, patch and network.
#   source.sh DIR
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DIR="${1:?usage: source.sh DIR}"
COMMIT=b14f9502bef8632b1b1b732f955046ce724781be   # 1.5.0 and the selection colours that came after it

rm -rf "$DIR"; git init -q "$DIR"; cd "$DIR"
git fetch -q --depth 1 https://github.com/tarilka0gg/underterm.git "$COMMIT"
git -c advice.detachedHead=false checkout -q FETCH_HEAD
rm -rf .git
patch -s -p1 --fuzz=0 < "$HERE/taoci.patch"
mkdir taoci; cp -r "$HERE/config" "$HERE/themes" taoci/
