#!/usr/bin/env bash
# Stage the NON-apt parts of Taoci GNU/Linux (built Glaze session, Taoci apps, Plymouth theme) into
# config/includes.chroot, so `lb build` bakes in exactly what runs on the dev VM.
# Run ON THE VM, after `scripts/vm/sync-build.sh --install` (Glaze in ~/.local) and `taoci-apps/build-all.sh` (apps in /usr/local).
# Everything staged here is gitignored (binary build output). Safe to re-run.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
INC="$HERE/config/includes.chroot"
LOCAL_SRC="${TAOCI_LOCAL:-/usr/local}"          # Taoci apps (build-all.sh installs here)
mkdir -p "$INC/usr/local" "$INC/usr/share/plymouth/themes"

# A checkout made with umask 002 has group-writable files, and the image and the packages below keep the modes.
# NetworkManager, sudo and others refuse such files.
chmod -R go-w "$HERE/config/includes.chroot" "$HERE/../deb" "$HERE/../plymouth"

echo "== Taoci base defaults"
mkdir -p "$INC/usr/share/taoci"
dpkg-deb --root-owner-group --build "$HERE/../deb/taoci-base" "$INC/usr/share/taoci/taoci-base.deb"
dpkg-deb --root-owner-group --build "$HERE/../deb/taoci-snapshot" "$INC/usr/share/taoci/taoci-snapshot.deb"
dpkg-deb --root-owner-group --build "$HERE/../deb/taoci-tools-helper" "$INC/usr/share/taoci/taoci-tools-helper.deb"
dpkg-deb --root-owner-group --build "$HERE/../deb/taoci-tuning" "$INC/usr/share/taoci/taoci-tuning.deb"
dpkg-deb --root-owner-group --build "$HERE/../deb/taoci-security-defaults" "$INC/usr/share/taoci/taoci-security-defaults.deb"
dpkg-deb --root-owner-group --build "$HERE/../deb/taoci-privacy" "$INC/usr/share/taoci/taoci-privacy.deb"
dpkg-deb --root-owner-group --build "$HERE/../deb/taoci-grub-theme" "$INC/usr/share/taoci/taoci-grub-theme.deb"
# Taoci kernel: local builds (kernel/build-kernel.sh output) when TAOCI_KERNEL_DEBS is set, else the Taoci archive
rm -rf "$HERE/config/packages.chroot"
if [ -n "${TAOCI_KERNEL_DEBS:-}" ]; then
  mkdir -p "$HERE/config/packages.chroot"
  ls "$TAOCI_KERNEL_DEBS"/linux-image-*.deb >/dev/null || { echo "no linux-image debs in $TAOCI_KERNEL_DEBS" >&2; exit 1; }
  cp "$TAOCI_KERNEL_DEBS"/linux-image-*.deb "$TAOCI_KERNEL_DEBS"/linux-headers-*.deb "$HERE/config/packages.chroot/"
  echo "== Taoci kernel from $TAOCI_KERNEL_DEBS: $(cd "$HERE/config/packages.chroot" && ls | tr '\n' ' ')"
  echo "WARNING: a local kernel build is not signed with the Taoci MOK (taoci-apt CI signs published builds)." >&2
  echo "WARNING: with Secure Boot on, this image boots only its stock kernel entry. Test builds only." >&2
fi
# Secure Boot: the Taoci MOK certificate, for the installer (mokutil --import) and on the ISO (/EFI/taoci)
MOK="$HERE/../../../../kernel/mok/taoci-mok.der"
# (taoci-base ships the same certificate as /usr/share/taoci/taoci-mok.der; check-branding.sh compares them)
rm -rf "$HERE/config/includes.binary/EFI/taoci"
[ -f "$MOK" ] && install -Dm644 "$MOK" "$HERE/config/includes.binary/EFI/taoci/taoci-mok.der"
# The image is built from the Taoci release it ships (repo.taocilinux.org/taoci, suites from os-release's
# VERSION_ID): debootstrap checks that repository's Release with the binary keyring, live-build's chroot apt
# trusts the ASCII-armoured copy (config/archives/taoci.key.chroot).
KEYRING="$HERE/../deb/taoci-base/usr/share/keyrings/taoci-archive-keyring.gpg"
mkdir -p "$HERE/config/archives"  # nothing else in it is tracked, so git does not create it
install -m644 "$KEYRING" "$HERE/config/taoci-archive-keyring.gpg"
gpg --batch --no-default-keyring --keyring "$KEYRING" --export --armor > "$HERE/config/archives/taoci.key.chroot"
grep -q "BEGIN PGP PUBLIC KEY BLOCK" "$HERE/config/archives/taoci.key.chroot" || { echo "could not export the Taoci archive key" >&2; exit 1; }
sed -n 's/^VERSION_ID=//p' "$HERE/../deb/taoci-base/usr/lib/os-release" > "$HERE/config/taoci-release"
echo "== Taoci release $(cat "$HERE/config/taoci-release")"

echo "== Taoci apps: all of $LOCAL_SRC (build-all.sh installs only Taoci apps there; ~26 MB)"
rsync -a --exclude 'bin/fede-*' --exclude 'include' --exclude '*.la' --exclude 'share/man' "$LOCAL_SRC/" "$INC/usr/local/"

echo "== Boot menu theme for the live image"
rsync -a --delete "$HERE/../deb/taoci-grub-theme/usr/share/grub/themes/taoci/" "$HERE/config/bootloaders/grub-pc/live-theme/"

echo "== Plymouth theme"
cp -a "$HERE/../plymouth/taoci" "$INC/usr/share/plymouth/themes/"

chmod -R go-w "$INC"
echo "== staged size"; du -sh "$INC/usr/local" "$INC/usr/share/plymouth" "$INC/etc/skel"
