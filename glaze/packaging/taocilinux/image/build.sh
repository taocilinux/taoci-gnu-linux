#!/usr/bin/env bash
# Build the Taoci GNU/Linux live ISO (amd64 or arm64) in a throwaway work dir, copy the ISO out, delete the work dir.
# Usage:  ./build.sh [--light] [--keep]      (normal user with sudo, or root, e.g. inside the Docker builder)
#   --light leave out the heavy apps (config/package-lists/taoci-extra.list.chroot): LibreOffice, GIMP, Inkscape, VLC, ...
#           and the kernel headers with the compiler (the driver manager installs them when a driver needs them)
#   --keep  keep the work dir (default: delete it, success or failure)
# Environment:
#   TAOCI_ARCH       amd64 | arm64            (default: host dpkg architecture)
#   TAOCI_ISO_WORK   work dir                 (default: $HOME/taoci-iso-work)
#   TAOCI_ISO_OUT    output dir               (default: $HOME/taoci-iso-out)
#   TAOCI_MIN_FREE_GB  free space check       (default: 8 light / 16 full)
#   TAOCI_NO_LOCK=1  do not take /tmp/heavy-build.lock (the shared lock of the arm64 dev VM)
# Needs live-build (+ debootstrap, squashfs-tools, xorriso, mtools, dosfstools; amd64 also syslinux, isolinux, grub-pc-bin,
# grub-efi-amd64-bin). Run ./stage.sh first so the Glaze session and Taoci apps are baked in.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ARCH="${TAOCI_ARCH:-$(dpkg --print-architecture)}"
WORK="${TAOCI_ISO_WORK:-$HOME/taoci-iso-work}"
OUT="${TAOCI_ISO_OUT:-$HOME/taoci-iso-out}"
LIGHT=0; KEEP=0
for a in "$@"; do case "$a" in --light) LIGHT=1;; --keep) KEEP=1;; *) echo "unknown arg $a" >&2; exit 2;; esac; done
SUDO=""; [ "$(id -u)" = 0 ] || SUDO=sudo

mkdir -p "$(dirname "$WORK")" "$OUT"
min_free_gb="${TAOCI_MIN_FREE_GB:-$([ "$LIGHT" = 1 ] && echo 8 || echo 16)}"
free_gb=$(df -BG --output=avail "$(dirname "$WORK")" | tail -1 | tr -dc 0-9)
if [ "$free_gb" -lt "$min_free_gb" ]; then
  echo "only ${free_gb} GB free, need ${min_free_gb} GB for this variant (try --light, or free space)" >&2; exit 1
fi
command -v lb >/dev/null || { echo "live-build missing: apt install live-build" >&2; exit 1; }
[ -f "$HERE/config/includes.chroot/usr/share/taoci/taoci-base.deb" ] || {
  echo "taoci-base.deb has not been staged. Run $HERE/stage.sh first." >&2
  exit 1
}

cleanup() { [ "$KEEP" = 1 ] || { (cd "$WORK" 2>/dev/null && $SUDO lb clean --purge >/dev/null 2>&1) || true; cd "$HOME"; $SUDO rm -rf "$WORK"; }; }
trap cleanup EXIT

$SUDO rm -rf "$WORK"; mkdir -p "$WORK"
rsync -a --exclude build.sh --exclude README.md "$HERE/" "$WORK/"
cd "$WORK"
[ "$LIGHT" = 1 ] && rm -f config/package-lists/taoci-extra.list.chroot
TAOCI_ARCH="$ARCH" TAOCI_LIGHT="$LIGHT" sh auto/config
LOCK=(); [ -n "${TAOCI_NO_LOCK:-}" ] || LOCK=(flock /tmp/heavy-build.lock)
"${LOCK[@]}" $SUDO env MKSQUASHFS_OPTIONS="-b 1M" nice -n 10 lb build 2>&1 | tee "$OUT/lb-build.log" | tail -n 40
iso="$(ls -1 ./*.iso | head -1)"
suffix=""; [ "$LIGHT" = 0 ] || suffix=-light   # not in $(...): its exit status would end the script on a full build
name="taoci-gnulinux-${ARCH}${suffix}.iso"
mv "$iso" "$OUT/$name"
( cd "$OUT" && sha256sum "$name" > "$name.sha256" )
echo "ISO: $OUT/$name ($(du -h "$OUT/$name" | cut -f1))"
