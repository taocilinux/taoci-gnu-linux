#!/bin/bash
# Cron job on the build host: rebuild the Glaze and Taoci app packages when their sources change on this checkout's
# branch (beta), then stage them together as package set desktop (served at https://iso.taocilinux.org/extras/desktop/).
# taocilinux/taoci-apt's publish workflow imports the staged packages.
#   crontab:  20 6 * * * $HOME/taoci-desktop/packages/desktop/nightly.sh >> $HOME/taoci-desktop.log 2>&1
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
S="${TAOCI_DESKTOP_STATE:-$HOME/taoci-desktop-packages}"
mkdir -p "$S"; exec 9>"$S/.lock"; flock -n 9 || exit 0
git -C "$ROOT" pull -q --ff-only 2>/dev/null || true
staged="${EXTRAS_ROOT:-/srv/iso/extras}/desktop"

# Each half keeps its last good build in $S/<half>, so a failed build changes nothing for its packages. It is tried
# again on the next run.
failed=0
build() { # half, source paths
  local half="$1" want; shift
  [ -x "$ROOT/packages/$half/build-debs.sh" ] || { echo "$(date -Is) packages/$half/build-debs.sh does not exist: skipped"; return 0; }
  want="$(git -C "$ROOT" log -1 --format=%H -- "$@")"
  [ "$want" = "$(cat "$S/$half.state" 2>/dev/null)" ] && return 0
  echo "$(date -Is) $half: building $want"
  rm -rf "$S/$half.new"
  if "$ROOT/packages/$half/build-debs.sh" "$S/$half.new" && [ -s "$S/$half.new/SHA256SUMS" ] \
      && (cd "$S/$half.new" && sha256sum -c --quiet SHA256SUMS); then
    rm -rf "${S:?}/$half"; mv "$S/$half.new" "$S/$half"
    echo "$want" > "$S/$half.state"
  else
    echo "$(date -Is) $half: build failed, its staged packages stay" >&2; failed=1
  fi
}
mapfile -t glaze_sources < "$ROOT/packages/glaze/sources"
build glaze "${glaze_sources[@]}"
build apps taoci-apps packages/apps

# The arm64 packages come from .github/workflows/desktop-arm64.yml. Without new ones, the last ones stay.
arm_url="${TAOCI_ARM64_URL:-https://github.com/taocilinux/taoci-gnu-linux/releases/download}"
fetch() { curl -fsSL --retry 3 --connect-timeout 20 -o "$2" "$1/$2"; }
arm64() ( # half; runs in the new directory
  cd "$S/arm64-$1.new" && fetch "$arm_url/$1-arm64" SHA256SUMS || exit 1
  # only checksum lines of arm64 packages, nothing that could name another path
  [ -s SHA256SUMS ] && ! grep -qvE '^[0-9a-f]{64}  [a-z0-9][a-z0-9.+-]*_[0-9.]+_arm64\.deb$' SHA256SUMS || exit 1
  while read -r _ f; do fetch "$arm_url/$1-arm64" "$f" || exit 1; done < SHA256SUMS
  sha256sum -c --quiet SHA256SUMS
)
for half in glaze apps; do
  rm -rf "$S/arm64-$half.new"; mkdir "$S/arm64-$half.new"
  if arm64 "$half"; then
    rm -rf "$S/arm64-$half"; mv "$S/arm64-$half.new" "$S/arm64-$half"
  else
    echo "$(date -Is) no arm64 packages for $half from $arm_url: the last ones stay" >&2
  fi
done

rm -rf "$S/out"; mkdir "$S/out"
for d in "$S"/glaze/*.deb "$S"/apps/*.deb "$S"/arm64-*/*.deb; do
  [ -f "$d" ] || continue
  # A package whose version did not change keeps the bytes already staged: the APT repo must never carry two different
  # files under one name.
  if [ -f "$staged/${d##*/}" ]; then cp -p "$staged/${d##*/}" "$S/out/"; else cp -p "$d" "$S/out/"; fi
done
# A half without any good build here (a new state directory): its packages are the staged ones the other half lacks.
if [ ! -d "$S/glaze" ] || [ ! -d "$S/apps" ]; then
  for d in "$staged"/*.deb; do
    [ -f "$d" ] || continue
    name="${d##*/}"; name="${name%%_*}"
    compgen -G "$S/out/${name}_*.deb" >/dev/null || cp -p "$d" "$S/out/"
  done
fi
compgen -G "$S/out/*.deb" >/dev/null || exit "$failed"
(cd "$S/out" && sha256sum -- *.deb > SHA256SUMS)
cmp -s "$S/out/SHA256SUMS" "$staged/SHA256SUMS" || "$HERE/../stage-set.sh" desktop "$S/out"
exit "$failed"
