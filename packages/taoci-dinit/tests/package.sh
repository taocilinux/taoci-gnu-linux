#!/bin/bash
# Installs, upgrades, removes and purges the packages in the root file system that boot.sh left in WORK_DIR, and checks
# that the system is systemd's again afterwards. Needs Docker.   tests/package.sh DEB_DIR WORK_DIR
set -euo pipefail
if [ "${1:-}" != --in-container ]; then
    debs=$(realpath "${1:?usage: package.sh DEB_DIR WORK_DIR}") work=$(realpath "${2:?missing WORK_DIR, see boot.sh}")
    exec "${TAOCI_DOCKER:-docker}" run --rm --privileged -v "$debs":/debs:ro -v "$work":/work -v "$(cd "$(dirname "$0")" && pwd)":/tests:ro \
        debian:forky bash /tests/package.sh --in-container
fi
set +e
loop= failed=0
trap 'umount -R /mnt 2>/dev/null; [ -n "$loop" ] && losetup -d "$loop"; rm -f /work/package.img' EXIT
cp --sparse=always /work/base.img /work/package.img
for _ in 1 2 3 4 5 6; do loop=$(losetup -f --show /work/package.img) && break; sleep 1; done; mount "$loop" /mnt || exit 1
for d in proc sys dev; do mount --bind /$d /mnt/$d; done
mount -t tmpfs run /mnt/run; mkdir -p /mnt/debs /mnt/boot/grub; mount --bind /debs /mnt/debs; mount --bind /etc/resolv.conf /mnt/etc/resolv.conf
: >/mnt/etc/apt/sources.list            # as the installer does, taoci.sources has everything
in_() { chroot /mnt env DEBIAN_FRONTEND=noninteractive LC_ALL=C sh -c "$1" >/tmp/log 2>&1; }
check() { if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; tail -15 /tmp/log | sed 's/^/     /'; failed=1; fi; }
ours() { [ "$(readlink -f /mnt/usr/sbin/init)" != "" ] && [ "$(chroot /mnt readlink -f /sbin/init)" = /usr/lib/taoci-dinit/init ] && [ -x /mnt/usr/bin/systemctl.systemd ]; }
theirs() { [ "$(chroot /mnt readlink -f /sbin/init)" = /usr/lib/systemd/systemd ] && ! ls /mnt/usr/bin/systemctl.systemd /mnt/usr/sbin/init.systemd >/dev/null 2>&1; }
sums() { md5sum /mnt/usr/bin/systemctl /mnt/usr/lib/systemd/systemd; readlink /mnt/usr/sbin/init; ls /mnt/etc/systemd/system; }
# an image that ships the packages has to be systemd's again without them
[ -e /mnt/usr/lib/taoci-dinit ] && check "removal from the image" 'in_ "dpkg -P taoci-dinit dinit" && theirs'
before=$(sums)
check "install" 'in_ "apt-get update -qq; apt-get install -y --no-install-recommends /debs/dinit_*.deb /debs/taoci-dinit_*.deb" && ours'
check "a chroot still gets the real systemctl" 'in_ "systemctl disable cron && systemctl enable cron && ls -l /etc/systemd/system/multi-user.target.wants/cron.service"'
check "installing it again" 'in_ "dpkg -i /debs/taoci-dinit_*.deb" && ours'
check "systemd's own upgrade does not take init back" 'in_ "apt-get install -y --reinstall systemd systemd-sysv" && ours'
check "GRUB menu" 'in_ "grub-mkconfig -o /boot/grub/grub.cfg && grub-script-check /boot/grub/grub.cfg"'
check "GRUB has one systemd entry" '[ "$(grep -c "linux.* taoci.init=systemd" /mnt/boot/grub/grub.cfg)" = 1 ] && grep -q "^menuentry .Taoci with systemd" /mnt/boot/grub/grub.cfg'
check "the first entry starts dinit" '! grep -m1 "^[[:space:]]*linux" /mnt/boot/grub/grub.cfg | grep -q taoci.init'
grep -n -A12 "^menuentry .Taoci with" /mnt/boot/grub/grub.cfg | sed 's/^/     /' | cut -c1-200
mkdir -p /mnt/run/taoci-dinit; : >/mnt/run/taoci-dinit/active
check "no removal while dinit runs" '! in_ "dpkg -r taoci-dinit" && ours && in_ "dpkg -s taoci-dinit | grep -q \"ok installed\""'
rm -r /mnt/run/taoci-dinit
check "removal" 'in_ "dpkg -r taoci-dinit" && theirs'
check "GRUB entry is gone" '! grep -q taoci.init /mnt/boot/grub/grub.cfg'
check "purge" 'in_ "dpkg -P taoci-dinit dinit" && ! ls -d /mnt/etc/grub.d/11_taoci_systemd /mnt/usr/lib/taoci-dinit >/tmp/log 2>&1'
check "systemd's files are as before" '[ "$before" = "$(sums)" ]'
exit $failed
