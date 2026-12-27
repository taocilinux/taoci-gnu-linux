#!/usr/bin/env bash
# Build dinit (davmac314/dinit; not in Debian) and taoci-dinit, which runs systemd's units with it.
#   packages/taoci-dinit/build-deb.sh [OUTDIR]        (default ./out-dinit)
# Environment: TAOCI_ARCH (amd64 or arm64, default the host's), TAOCI_DOCKER, TAOCI_BUILD_IMAGE (default debian:forky).
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DINIT_TAG=v0.23.0
DINIT_COMMIT=1da9c8f19117f9d35faca5cf062adea6f150206f
DINIT_VERSION=0.23.0-1taoci1
VERSION=26.12-1
if [ "${1:-}" != --in-container ]; then
  OUT="$(mkdir -p "${1:-out-dinit}" && cd "${1:-out-dinit}" && pwd)"
  "${TAOCI_DOCKER:-docker}" run --rm ${TAOCI_ARCH:+--platform "linux/$TAOCI_ARCH"} -v "$HERE":/pkg:ro -v "$OUT":/out \
    -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" "${TAOCI_BUILD_IMAGE:-debian:forky}" bash /pkg/build-deb.sh --in-container
  exit 0
fi
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq --no-install-recommends git ca-certificates dpkg-dev g++ make m4 libcap-dev libpam0g-dev python3 >/dev/null
ARCH="$(dpkg --print-architecture)"
rm -f /out/*.deb /out/SHA256SUMS

git clone -q --depth 1 --branch "$DINIT_TAG" https://github.com/davmac314/dinit.git /src/dinit
[ "$(git -C /src/dinit rev-parse HEAD)" = "$DINIT_COMMIT" ] || { echo "$DINIT_TAG is not $DINIT_COMMIT any more" >&2; exit 1; }
cd /src/dinit
# libraries with the versions these binaries need: without them an older system would install an init that cannot start
libs() {   # ROOT FILE...
  local root=$1; shift
  mkdir -p /tmp/libs/debian; : > /tmp/libs/debian/control
  (cd /tmp/libs && dpkg-shlibdeps -O "${@/#/$root/}" 2>/dev/null) | sed -n 's/^shlibs:Depends=//p' | grep .
}
# systemd-sysv owns shutdown, reboot, poweroff and halt, so dinit's get a prefix
CXXFLAGS="-std=c++11 -Wall -O2 -g -fstack-protector-strong -D_FORTIFY_SOURCE=2 -fPIE" LDFLAGS="-pie -Wl,-z,relro,-z,now" \
  ./configure --quiet --platform=Linux --prefix=/usr --shutdown-prefix=dinit- --syscontrolsocket=/run/dinitctl
make -s -j"$(nproc)" >/dev/null
make -s -j"$(nproc)" check >/tmp/check.log 2>&1 || { tail -40 /tmp/check.log >&2; exit 1; }
D=/deb/dinit
make -s install DESTDIR="$D" >/dev/null
find "$D/usr/share/man" -type f -name '*.[0-9]' -exec gzip -9n {} +
install -Dm644 LICENSE "$D/usr/share/doc/dinit/copyright"
mkdir -p "$D/DEBIAN"
DEPS="$(libs "$D" usr/bin/dinit usr/bin/dinitctl)"
cat > "$D/DEBIAN/control" <<CTL
Package: dinit
Version: $DINIT_VERSION
Architecture: $ARCH
Section: admin
Priority: optional
Maintainer: Taoci GNU/Linux <packages@taocilinux.org>
Depends: $DEPS
Homepage: https://davmac.org/projects/dinit/
Description: service manager and init system with dependencies
 Starts, supervises and stops services in the order of their dependencies,
 as PID 1 or as an ordinary process. dinitctl controls it.
CTL
dpkg-deb --root-owner-group -Zxz --build "$D" "/out/dinit_${DINIT_VERSION}_$ARCH.deb" >/dev/null

cp -r /pkg /src/taoci-dinit; cd /src/taoci-dinit; rm -rf build
make -s check
D=/deb/taoci-dinit
CFLAGS="-O2 -g -fstack-protector-strong -D_FORTIFY_SOURCE=2 -fPIE" LDFLAGS="-pie -Wl,-z,relro,-z,now" make -s install DESTDIR="$D"
strip "$D/usr/lib/taoci-dinit/unit-exec" "$D/usr/bin/systemctl"
mkdir -p "$D/DEBIAN"
DEPS="$(libs "$D" usr/lib/taoci-dinit/unit-exec usr/bin/systemctl)"
sed "s/@VERSION@/$VERSION/; s/@ARCH@/$ARCH/; s/@LIBS@/$DEPS/" debian/control.in > "$D/DEBIAN/control"
install -m755 debian/preinst debian/postinst debian/prerm debian/postrm "$D/DEBIAN/"
install -m644 debian/triggers debian/conffiles "$D/DEBIAN/"
chmod -R go-w "$D"
dpkg-deb --root-owner-group -Zxz --build "$D" "/out/taoci-dinit_${VERSION}_$ARCH.deb" >/dev/null
( cd /out && sha256sum -- *.deb > SHA256SUMS )
chown -R "$HOST_UID:$HOST_GID" /out 2>/dev/null || true     # Apple's container maps the owner itself and refuses
ls /out
