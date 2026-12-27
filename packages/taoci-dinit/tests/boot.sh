#!/bin/bash
# Boot tests: the root file system of a Taoci ISO with the packages installed, in QEMU, with dinit, with systemd
# from the same disk, in rescue mode, and with dinit and LightDM as on an installed system. Needs Docker and KVM.
#   tests/boot.sh ISO|LIVE_DIR DEB_DIR [WORK_DIR]        (LIVE_DIR: the ISO's /live)
# WORK_DIR keeps the serial logs, the results and a screenshot of each boot (default ./out-boot).
set -euo pipefail
if [ "${1:-}" != --in-container ]; then
    src=$(realpath "${1:?usage: boot.sh ISO|LIVE_DIR DEB_DIR [WORK_DIR]}") debs=$(realpath "${2:?missing DEB_DIR}")
    work=${3:-out-boot}; mkdir -p "$work"; work=$(realpath "$work")
    here=$(cd "$(dirname "$0")" && pwd)
    docker=${TAOCI_DOCKER:-docker}
    printf 'FROM debian:forky\nRUN apt-get update -qq && apt-get install -y -qq --no-install-recommends qemu-system-x86 qemu-utils squashfs-tools e2fsprogs xorriso socat netpbm >/dev/null\n' |
        "$docker" build -q -t taoci-boot-test - >/dev/null
    exec "$docker" run --rm --privileged --device /dev/kvm -v "$src":/src:ro -v "$debs":/debs:ro -v "$work":/work -v "$here":/tests:ro \
        -e ONLY="${ONLY:-}" -e HOST_UID="$(id -u)" taoci-boot-test bash /tests/boot.sh --in-container
fi
cd /work
trap 'umount -q /mnt/proc /mnt/dev /mnt 2>/dev/null || true; chown -R "$HOST_UID" /work' EXIT
attach() { for _ in 1 2 3 4 5 6; do mount -o loop,noatime "$1" /mnt && return; sleep 1; done; return 1; }     # others may take the loop device first
echo "== disk"
live=/src
if [ ! -d /src ]; then live=/iso; [ -e base.img ] || { xorriso -osirrox on -indev /src -extract /live /iso 2>/dev/null; }; fi
if [ ! -e base.img ]; then      # kept in WORK_DIR for the next run, remove it to test another ISO
    kernel=$(cd "$live" && ls vmlinuz-* | sort -V | tail -1)
    cp "$live/$kernel" vmlinuz; cp "$live/initrd.img-${kernel#vmlinuz-}" initrd; chmod u+w vmlinuz initrd
    truncate -s 9G new.img; mkfs.ext4 -q -F -L root new.img; attach new.img
    unsquashfs -q -n -f -d /mnt "$live/filesystem.squashfs"
    umount /mnt; mv new.img base.img
fi
cp --sparse=always base.img disk.img; attach disk.img
chown root:root /mnt
mount -t proc proc /mnt/proc; mount --bind /dev /mnt/dev
mkdir -p /mnt/debs; cp /debs/*.deb /mnt/debs/
mv /mnt/etc/resolv.conf /mnt/etc/resolv.conf.test 2>/dev/null || true; cp /etc/resolv.conf /mnt/etc/resolv.conf
chroot /mnt sh -c 'export DEBIAN_FRONTEND=noninteractive; apt-get update -qq; apt-get install -y --no-install-recommends /debs/*.deb && test -x /usr/bin/systemctl.systemd' >install.log 2>&1 ||
    { tail -20 install.log; exit 1; }
rm -f /mnt/etc/resolv.conf; mv /mnt/etc/resolv.conf.test /mnt/etc/resolv.conf 2>/dev/null || true
rm -rf /mnt/debs
echo '/dev/vda / ext4 rw,noatime 0 1' >/mnt/etc/fstab
echo boot-test >/mnt/etc/hostname
chroot /mnt sh -c 'id tester >/dev/null 2>&1 || useradd -m -s /bin/bash -G audio,video,sudo,netdev tester' 2>/dev/null
mkdir -p /mnt/etc/systemd/system/getty@tty1.service.d
rm -f /mnt/etc/systemd/system/getty@tty1.service.d/*
printf '[Service]\nExecStart=\nExecStart=-/sbin/agetty --autologin tester --noclear %%I $TERM\n' >/mnt/etc/systemd/system/getty@tty1.service.d/autologin.conf
# as the installer leaves it, but switched on from the kernel command line
mkdir -p /mnt/etc/lightdm/lightdm.conf.d
chroot /mnt sh -c '/usr/lib/taoci/login-screen lightdm; rm -f /etc/systemd/system/display-manager.service' >/dev/null 2>&1
printf '[Seat:*]\nautologin-user=tester\nautologin-user-timeout=0\nautologin-session=glaze\n' >/mnt/etc/lightdm/lightdm.conf.d/60-taoci-autologin.conf
# live-config sets up a live session, which this disk is not
for u in live-config systemd-networkd-wait-online; do ln -sf /dev/null "/mnt/etc/systemd/system/$u.service"; done
install -m755 /tests/guest-check.sh /mnt/usr/local/sbin/guest-check
printf '[Unit]\nDescription=Boot test\n[Service]\nExecStart=/usr/local/sbin/guest-check\nStandardOutput=null\n[Install]\nWantedBy=multi-user.target\n' >/mnt/etc/systemd/system/guest-check.service
mkdir -p /mnt/etc/systemd/system/multi-user.target.wants
printf '[Service]\nExecStart=/bin/sh -c "while sleep 0.4; do echo tick; done"\n' >/mnt/etc/systemd/system/chatty.service
ln -sf ../chatty.service /mnt/etc/systemd/system/multi-user.target.wants/
mkdir -p /mnt/etc/systemd/system/rescue.target.wants
ln -sf ../guest-check.service /mnt/etc/systemd/system/multi-user.target.wants/
ln -sf ../guest-check.service /mnt/etc/systemd/system/rescue.target.wants/
umount /mnt/dev /mnt/proc /mnt

boot() {    # boot NAME EXTRA_CMDLINE: a boot on a copy of the disk, in the background
    local n=$1
    qemu-img create -q -f qcow2 -b disk.img -F raw "$n.qcow2"
    timeout 170 qemu-system-x86_64 -enable-kvm -cpu host -m 3072 -smp 3 -kernel vmlinuz -initrd initrd \
        -append "root=/dev/vda rw console=tty0 console=ttyS0 taoci.test=1 $2" -drive file="$n.qcow2",if=virtio -nic user,model=virtio \
        -vga none -device virtio-vga -display none -serial file:"$n.log" -serial file:"$n.check" -monitor unix:"$n.mon",server,nowait \
        -smbios type=11,value=io.systemd.credential.binary:systemd.extra-unit.from-smbios.service="$(printf '[Service]\nType=oneshot\nRemainAfterExit=yes\nExecStart=true\n' | base64 -w0)" \
        -smbios type=11,value=io.systemd.credential.binary:systemd.unit-dropin.multi-user.target="$(printf '[Unit]\nWants=from-smbios.service\n' | base64 -w0)" \
        -device virtio-rng-pci -no-reboot || echo "TIMEOUT" >>"$n.log"
    rm -f "$n.mon"
}
shoot() {
    for i in $(seq 160); do { grep -qs SCREENSHOT "$1.check" || [ ! -S "$1.mon" ] && [ "$i" -gt 10 ]; } && break; sleep 1; done
    echo "screendump /work/$1.ppm" | socat - "unix-connect:$1.mon" >/dev/null 2>&1 || true
    sleep 1; [ -s "$1.ppm" ] && pnmtopng "$1.ppm" >"$1.png" 2>/dev/null; rm -f "$1.ppm"
}
echo "== boot"; rm -f ./*.log.old ./*.qcow2
for n in ${ONLY:-dinit systemd rescue lightdm}; do
    rm -f "$n.log" "$n.check" "$n.mon"; case $n in systemd) extra=taoci.init=systemd ;; rescue) extra=single ;; lightdm) extra="systemd.mask=getty@tty1.service systemd.wants=lightdm.service" ;; *) extra= ;; esac
    boot "$n" "$extra" & shoot "$n" &
done
wait
bad=0
for n in ${ONLY:-dinit systemd rescue lightdm}; do
    echo "== $n"; tr -d '\r' <"$n.check" | sed -n 's/^CHECK //p' | tee "$n.txt"
    tr -d '\r' <"$n.log" | grep -q 'reboot: \(Power down\|Restarting system\)' && echo "ok   machine powered off" || { echo "FAIL machine powered off"; bad=1; }
    ! grep -q '^FAIL' "$n.txt" || bad=1
done
rm -f ./*.qcow2 disk.img
exit $bad
