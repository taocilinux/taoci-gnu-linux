#!/usr/bin/env bash
# Boot a finished kernel build in QEMU before anyone gets it: the kernel has to start under its own release name,
# load the drivers below from its own package and power off again. Needs /dev/kvm, qemu-system-x86_64 and Docker.
#   kernel/boot-test.sh <build dir>
# Real graphics, Wi-Fi and sleep are not covered: a virtual machine has none of them.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
src="$(cd "${1:?usage: boot-test.sh <build dir>}" && pwd)"
MODULES="btrfs ext4 vfat overlay nvme ahci xhci_pci virtio_blk virtio_net virtio_gpu zram dm_crypt snd_hda_intel iwlwifi ath11k_pci i915 amdgpu nouveau"
DOCKER="${TAOCI_DOCKER:-docker}"
"$DOCKER" build --platform linux/amd64 -q -t taoci-kernel-builder "$HERE" >/dev/null
W="$(mktemp -d)"; trap 'rm -rf "$W"' EXIT

"$DOCKER" run --rm -i --platform linux/amd64 -v "$src":/in:ro -v "$W":/out -e MODULES="$MODULES" -e OWNER="$(id -u):$(id -g)" \
  taoci-kernel-builder bash -s <<'IN'
set -euo pipefail
deb="$(ls /in/linux-image-[0-9]*.deb)"
dpkg-deb -x "$deb" /k
krel="$(basename /k/boot/vmlinuz-*)"; krel="${krel#vmlinuz-}"
moddir="$(dirname "$(find /k -path "*modules/$krel/kernel" -type d)")"
mkdir -p "/k/lib/modules"; [ "$moddir" = "/k/lib/modules/$krel" ] || ln -s "$moddir" "/k/lib/modules/$krel"
depmod -b /k "$krel"
mkdir -p "/i/lib/modules/$krel" /i/bin /i/proc /i/sys /i/dev
cp /bin/busybox /i/bin/
for m in $MODULES; do
  modprobe -d /k -S "$krel" --show-depends "$m" | awk '$1 == "insmod" {print $2}'
done | sort -u | while read -r f; do
  rel="${f#*/modules/$krel/}"; mkdir -p "/i/lib/modules/$krel/$(dirname "$rel")"; cp "$moddir/$rel" "/i/lib/modules/$krel/$rel"
done
cp "$moddir"/modules.{order,builtin,builtin.modinfo} "/i/lib/modules/$krel/"
depmod -b /i "$krel"
cat > /i/init <<INIT
#!/bin/busybox sh
/bin/busybox mount -t proc proc /proc; /bin/busybox mount -t sysfs sys /sys; /bin/busybox mount -t devtmpfs dev /dev
bad=0
[ "\$(/bin/busybox uname -r)" = "$krel" ] || { echo "boot-test: running \$(/bin/busybox uname -r), not $krel"; bad=1; }
for m in $MODULES; do
  /bin/modprobe "\$m" || { echo "boot-test: \$m does not load"; bad=1; }
done
/bin/busybox dmesg | /bin/busybox grep -E 'BUG:|Oops|Call Trace|module verification failed' && bad=1
[ "\$bad" = 0 ] && echo "boot-test: PASS $krel"
/bin/busybox poweroff -f
INIT
chmod +x /i/init
# kmod reads compressed modules, busybox's own modprobe does not
cp "$(command -v kmod)" /i/bin/modprobe
ldd /i/bin/modprobe | grep -o '/[^ ]*' | while read -r l; do mkdir -p "/i$(dirname "$l")"; cp -L "$l" "/i$l"; done
(cd /i && find . | cpio -o -H newc --quiet | gzip -1) > /out/initrd
cp "/k/boot/vmlinuz-$krel" /out/vmlinuz
chown "$OWNER" /out/*
IN

timeout 120 qemu-system-x86_64 -enable-kvm -cpu host -m 2G -smp 2 -display none -no-reboot -serial stdio -monitor none -nic none \
  -kernel "$W/vmlinuz" -initrd "$W/initrd" -append "console=ttyS0 panic=-1" < /dev/null > "$W/console.log" 2>&1 || true
if ! grep "boot-test: PASS" "$W/console.log"; then
  tail -n 60 "$W/console.log" >&2; echo "boot-test: FAILED" >&2; exit 1
fi
