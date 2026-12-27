#!/usr/bin/env bash
# Build the Taoci apps as Debian packages, against the Taoci release they are for.
#
#   packages/apps/build-debs.sh [OUTDIR] [PACKAGE...]   (default ./out-apps, all packages)
#   packages/apps/build-debs.sh --versions              (print "package version", build nothing)
#
# OUTDIR gets the .deb files and SHA256SUMS. Runs in Docker, in a root filesystem bootstrapped from the suites
# <VERSION_ID>, -updates and -security of repo.taocilinux.org/taoci (Dockerfile), so the packages install there.
# The image is cached and rebuilt when one of those suites changes. Builds what is committed (HEAD), never
# uncommitted changes.
#
# Version: <VERSION_ID>.<UTC time of the newest commit that touched the package's sources>. A merge counts with
# its own time, so a branch that sat for a while still gets a higher version. underterm is not ours and starts with
# its own version instead of the release's.
# Environment: TAOCI_DOCKER, TAOCI_ARCH (amd64 or arm64, default amd64), TAOCI_APPS_IMAGE (image name, default
# taoci-apps-builder).
set -euo pipefail

ALL=(taoci-icon-theme taoci-files taoci-terminal taoci-text taoci-calculator taoci-monitor taoci-viewer
     taoci-store taoci-tools taoci-apps underterm)

if [ "${1:-}" != --in-container ]; then
  HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"; ROOT="$(git -C "$HERE" rev-parse --show-toplevel)"
  DOCKER="${TAOCI_DOCKER:-docker}"; ARCH="${TAOCI_ARCH:-amd64}"; IMAGE="${TAOCI_APPS_IMAGE:-taoci-apps-builder}"
  BASE=glaze/packaging/taocilinux/deb/taoci-base
  git() { command git -C "$ROOT" "$@"; }
  [ "$(git rev-parse --is-shallow-repository)" = false ] || { echo "build-debs: shallow clone, commit times are needed for the versions" >&2; exit 1; }
  release="$(git show "HEAD:$BASE/usr/lib/os-release" | sed -n 's/^VERSION_ID=//p' | tr -d '"')"

  # What goes into a package. The shared files count for all of them: they change what the build produces.
  sources() {
    echo "packages/apps/$1" packages/apps/build-debs.sh packages/apps/postinst.in
    case "$1" in
      taoci-apps) ;;
      taoci-icon-theme) echo taoci-apps/icon-theme ;;
      taoci-viewer) echo taoci-apps/tools/{viewer-source.sh,rebrand-gnome.py,patch-viewer.py,gen-css.py} \
                         taoci-apps/theme/adw.css.in taoci-apps/icons/org.taoci.Viewer.svg ;;
      *) echo "taoci-apps/$1" ;;
    esac
  }
  # shellcheck disable=SC2046  # the paths have no spaces
  newest() { git log -1 --first-parent "$@" -- $(sources "$p"); }
  base() { case "$1" in underterm) echo 1.5.0 ;; *) echo "$release" ;; esac; }
  version() { echo "$(base "$p").$(TZ=UTC0 newest --date=format-local:%Y%m%d%H%M --format=%cd)"; }

  if [ "${1:-}" = --versions ]; then for p in "${ALL[@]}"; do echo "$p $(version)"; done; exit 0; fi

  OUT="$(mkdir -p "${1:-out-apps}" && cd "${1:-out-apps}" && pwd)"; shift || true
  want=("$@"); [ ${#want[@]} -gt 0 ] || want=("${ALL[@]}")
  W="$(mktemp -d)"; trap 'rm -rf "$W"' EXIT

  mkdir -p "$W/tree" "$W/image/control"
  git archive HEAD taoci-apps packages/apps | tar -x -C "$W/tree"
  for p in "${want[@]}"; do
    [ -d "$W/tree/packages/apps/$p/debian" ] || { echo "build-debs: no such package: $p" >&2; exit 1; }
    { echo "$p ($(version)) $release; urgency=medium"; echo
      # shellcheck disable=SC2046
      git log -15 --first-parent --format='%w(78,2,4)* %s' -- $(sources "$p"); echo
      newest --format=' -- Taoci GNU/Linux <packages@taocilinux.org>  %cD'
    } > "$W/tree/packages/apps/$p/debian/changelog"
  done

  cp "$W/tree/packages/apps/Dockerfile" "$W/image/"
  git show "HEAD:$BASE/usr/share/keyrings/taoci-archive-keyring.gpg" > "$W/image/taoci-archive-keyring.gpg"
  for p in "${ALL[@]}"; do install -Dm644 "$W/tree/packages/apps/$p/debian/control" "$W/image/control/$p/debian/control"; done
  stamp="$(for s in "$release" "$release-updates" "$release-security"; do
             curl -fsS --retry 3 "https://repo.taocilinux.org/taoci/dists/$s/InRelease"; done | sha256sum | cut -c1-16)"
  "$DOCKER" build --platform "linux/$ARCH" --build-arg REL="$release" --build-arg STAMP="$stamp" -t "$IMAGE:$release-$ARCH" "$W/image"

  "$DOCKER" run --rm --platform "linux/$ARCH" -v "$W/tree":/tree:ro -v "$OUT":/out \
    -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
    "$IMAGE:$release-$ARCH" bash /tree/packages/apps/build-debs.sh --in-container "${want[@]}"
  exit 0
fi

# ---------------------------------------------------------------------------------------- container side
shift
jobs="$(nproc)"
export LC_ALL=C.UTF-8 DEB_BUILD_OPTIONS="parallel=$jobs noautodbgsym" HOME=/tmp/home
W=/tmp/w; mkdir -p "$W" "$HOME"
rm -f /out/*.deb /out/SHA256SUMS

for p in "$@"; do
  S="$W/$p"; pkg="/tree/packages/apps/$p"
  case "$p" in
    taoci-apps) mkdir "$S" ;;
    taoci-icon-theme) cp -r /tree/taoci-apps/icon-theme "$S" ;;
    taoci-viewer) bash /tree/taoci-apps/tools/viewer-source.sh "$S" --vendor ;;
    underterm) bash /tree/taoci-apps/underterm/source.sh "$S" ;;
    *) cp -r "/tree/taoci-apps/$p" "$S" ;;
  esac
  cp -r "$pkg/debian" "$S/debian"
  if [ -f "$S/debian/usr-local.list" ]; then
    sed -e "/^@LIST@\$/{r $S/debian/usr-local.list" -e 'd}' /tree/packages/apps/postinst.in > "$S/debian/postinst"
  fi
  echo "== $p $(dpkg-parsechangelog -l "$S/debian/changelog" -S Version)"
  ( cd "$S" && dpkg-buildpackage -b -uc -us ) > "$W/$p.log" 2>&1 || { tail -n 80 "$W/$p.log" >&2; echo "build-debs: $p failed" >&2; exit 1; }
  rm -rf "$S"
done

mv "$W"/*.deb /out/
( cd /out && sha256sum -- *.deb > SHA256SUMS && cat SHA256SUMS )
chown "$HOST_UID:$HOST_GID" /out/*
