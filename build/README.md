# Building the x86_64 live ISO

`build/x86/build-iso.sh` builds `taoci-gnulinux-amd64.iso`, a hybrid image for BIOS and UEFI PCs, about 2.7 GB. The
build host runs it at night when `beta` changed, boots the result in a virtual machine and publishes it at
[iso.taocilinux.org](https://iso.taocilinux.org) if it reaches the desktop. You only need this page to build your own.

It needs an x86_64 machine with Docker, 8 GB RAM, 40 GB of free disk and up to an hour.

```bash
git clone https://github.com/taocilinux/taoci-gnu-linux.git && cd taoci-gnu-linux
build/x86/build-iso.sh            # --light leaves out LibreOffice, GIMP, Inkscape, VLC and Thunderbird
sha256sum -c out/taoci-gnulinux-amd64.iso.sha256
```

- The log is `out/lb-build.log`.
- Each checkout gets its own work volume (`taoci-work-<number>`), so two checkouts can build at once.
- Glaze and the Taoci apps are installed from the Taoci archive. A change to them is in the image once its package is
  published there.
- `TAOCI_DINIT_DEBS=<dir>` takes the init packages from a local build (`packages/taoci-dinit/build-deb.sh`) instead of the archive.
- `TAOCI_KERNEL=stock` uses Debian's kernel instead of ours. The other variables are listed at the top of the script.
- On Windows, use WSL2 and clone inside its file system (`~/`), not under `/mnt/c`.
- Without a machine for it, run the workflow **Build live ISO (x86_64)** on GitHub and download the artifact.

## Writing it to a USB stick

Any tool that makes a raw copy works. In Rufus, choose **Write in DD Image mode** when it asks. balenaEtcher needs no
settings, and on Linux it is one command (check the device name twice, everything on it is erased):

```bash
sudo dd if=taoci-gnulinux-amd64.iso of=/dev/sdX bs=4M status=progress conv=fsync
```

## Booting it on a real PC

Real hardware is the least tested part of Taoci, so a report helps even when everything worked.

- Secure Boot can stay on. Pick the entry under **Other kernels** in the boot menu, our own kernel needs its key
  enrolled first. See [Secure Boot](../kernel/README.md#secure-boot-mok-enrollment).
- Black screen or no desktop: restart and pick **safe graphics**.
- Services missing or a hang before the desktop: pick **Live (systemd instead of dinit)** and say in the report whether that one works.
- **Live to RAM** copies the system into memory (about 4 GB), after that the stick can be removed.
- The live user is `glaze` and logs in by itself, the `sudo` password is `live`.
- NVIDIA cards run on the open `nouveau` driver in the live session.
- Broadcom chips that need `wl` and some MediaTek Wi-Fi chips may not work.
- Nothing is written to the disk until you run **Install Taoci GNU/Linux**. Erasing a disk wipes all of it, so keep a
  backup.

For a report, say the PC model, BIOS or UEFI, which boot entry you used and what happened, and attach these files. If
the desktop never starts, Ctrl+Alt+F2 opens a text console.

```bash
sudo dmesg > ~/dmesg.txt; lspci -nnk > ~/lspci.txt; sudo journalctl -b > ~/journal.txt
cp ~/.local/state/glaze/session.log ~/glaze-session.txt
```

The recipe behind the image, the installer and the disk layout are described in the
[image README](../glaze/packaging/taocilinux/image/README.md).
