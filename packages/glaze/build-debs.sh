#!/usr/bin/env bash
# Build the Glaze desktop as a Taoci package, glaze-desktop, from the committed state of this checkout.
#
#   packages/glaze/build-debs.sh [OUTDIR]       (default ./out-glaze)
#
# Leaves glaze-desktop_<version>_<arch>.deb and SHA256SUMS in OUTDIR. The version is the release (VERSION_ID) and the
# UTC time of the newest commit that touches packages/glaze/sources, so the same source always has the same version.
#
# Runs in Docker, in an image bootstrapped from the Taoci release itself (repo.taocilinux.org/taoci): debian:forky
# moves on, and a package linked against newer libraries would not install on the frozen release.
# Environment: TAOCI_ARCH (amd64 or arm64, default amd64), TAOCI_DOCKER, TAOCI_CARGO_VOLUME (crate cache),
#   TAOCI_BUILD_NAME (prefix of the throwaway image and containers).
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
OS_RELEASE=glaze/packaging/taocilinux/deb/taoci-base/usr/lib/os-release
KEYRING=/usr/share/keyrings/taoci-archive-keyring.gpg

if [ "${1:-}" != --in-container ]; then
  D="${TAOCI_DOCKER:-docker}"; ARCH="${TAOCI_ARCH:-amd64}"; NAME="${TAOCI_BUILD_NAME:-taoci-glaze-deb}-$$"
  OUT="$(mkdir -p "${1:-out-glaze}" && cd "${1:-out-glaze}" && pwd)"
  mapfile -t SOURCES < "$HERE/sources"
  [ "$(git -C "$ROOT" rev-parse --is-shallow-repository)" = false ] || { echo "the version needs the full git history: git fetch --unshallow" >&2; exit 1; }
  [ -z "$(git -C "$ROOT" status --porcelain -- "${SOURCES[@]}")" ] || echo "note: uncommitted changes are not built" >&2
  REL="$(git -C "$ROOT" show "HEAD:$OS_RELEASE" | sed -n 's/^VERSION_ID=//p' | tr -d '"')"
  STAMP="$(TZ=UTC git -C "$ROOT" log --format=%cd --date=format-local:%Y%m%d%H%M -- "${SOURCES[@]}" | sort | tail -1)"
  [ -n "$REL" ] && [ -n "$STAMP" ] || { echo "could not work out the version" >&2; exit 1; }
  TMP="$(mktemp -d)"
  trap 'rm -rf "$TMP"; "$D" rmi -f "$NAME" >/dev/null 2>&1 || true' EXIT
  git -C "$ROOT" archive -o "$TMP/src.tar" HEAD -- "${SOURCES[@]}"
  tar -xOf "$TMP/src.tar" "glaze/packaging/taocilinux/deb/taoci-base$KEYRING" > "$TMP/keyring.gpg"
  echo "== glaze-desktop $REL.$STAMP $ARCH: bootstrapping Taoci $REL"
  "$D" run --rm --platform "linux/$ARCH" --name "$NAME-base" -v "$TMP/keyring.gpg:$KEYRING:ro" -e REL="$REL" -e KEYRING="$KEYRING" \
    debian:forky sh -euc '
      { apt-get update -qq && apt-get install -y -qq --no-install-recommends mmdebstrap ca-certificates; } >&2
      for s in "$REL" "$REL-updates" "$REL-security"; do
        echo "deb [signed-by=$KEYRING] https://repo.taocilinux.org/taoci $s main contrib non-free non-free-firmware"
      done | mmdebstrap --mode=root --skip=check/empty --variant=buildd --include=ca-certificates,dpkg-dev --format=tar "$REL" - -
    ' > "$TMP/root.tar" 2> "$TMP/base.log" || { cat "$TMP/base.log" >&2; exit 1; }
  "$D" import --platform "linux/$ARCH" "$TMP/root.tar" "$NAME" >/dev/null
  rm "$TMP/root.tar"
  rm -f "$OUT"/*.deb "$OUT/SHA256SUMS"
  "$D" run --rm --platform "linux/$ARCH" --name "$NAME" -v "$TMP/src.tar:/src.tar:ro" -v "$TMP/keyring.gpg:$KEYRING:ro" -v "$OUT:/out" \
    -v "${TAOCI_CARGO_VOLUME:-taoci-cargo-registry}:/cargo/registry" \
    -e VERSION="$REL.$STAMP" -e COMMIT="$(git -C "$ROOT" log -1 --format=%h -- "${SOURCES[@]}")" -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
    "$NAME" bash -c 'mkdir /build && tar -xf /src.tar -C /build && exec bash /build/packages/glaze/build-debs.sh --in-container'
  exit 0
fi

export DEBIAN_FRONTEND=noninteractive LC_ALL=C.UTF-8 CARGO_HOME=/cargo DEB_BUILD_OPTIONS=noautodbgsym
mv "$ROOT/packages/glaze/debian" "$ROOT/glaze/debian"
cd "$ROOT/glaze"
stamp="${VERSION##*.}"
SOURCE_DATE_EPOCH="$(date -u -d "${stamp:0:8} ${stamp:8:4}" +%s)"; export SOURCE_DATE_EPOCH
cat > debian/changelog <<CHANGELOG
glaze-desktop ($VERSION) unstable; urgency=medium

  * Glaze as of commit $COMMIT.

 -- Taoci GNU/Linux <packages@taocilinux.org>  $(date -u -R -d "@$SOURCE_DATE_EPOCH")
CHANGELOG
apt-get update -qq
apt-get build-dep -y -qq --no-install-recommends ./ >/dev/null
foreign="$(apt list '?installed?not(?origin(Taoci))' 2>/dev/null | grep / || true)"
[ -z "$foreign" ] || { echo "packages that are not from the Taoci release: $foreign" >&2; exit 1; }
dpkg-buildpackage -b -us -uc
cp ../glaze-desktop_*.deb /out/
cd /out && sha256sum -- *.deb > SHA256SUMS
chown "$HOST_UID:$HOST_GID" /out/*.deb /out/SHA256SUMS
cat SHA256SUMS
