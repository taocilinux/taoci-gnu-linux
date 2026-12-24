# Taoci GNU/Linux x86_64 ISO builder: Debian testing (forky) amd64 with live-build and its host tools. It compiles
# nothing, Glaze and the Taoci apps come from the Taoci archive as packages.
# Build:  docker build --platform linux/amd64 -t taoci-builder build/x86
# Use via build/x86/build-iso.sh (see build/README.md). Needs `docker run --privileged` (debootstrap/live-build mount filesystems).
FROM --platform=linux/amd64 debian:forky

ENV DEBIAN_FRONTEND=noninteractive LANG=C.UTF-8

RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      git curl wget ca-certificates gnupg rsync sudo file xz-utils zstd python3 desktop-file-utils libglib2.0-bin \
      live-build debootstrap squashfs-tools xorriso mtools dosfstools fakeroot cpio \
      syslinux syslinux-common isolinux grub-pc-bin grub-efi-amd64-bin grub-common util-linux \
 && rm -rf /var/lib/apt/lists/*

WORKDIR /work
