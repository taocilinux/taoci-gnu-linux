# Taoci GNU/Linux ISO (live-build recipe)

Status: the recipe is written but has not been built or booted yet. Run it on the arm64 dev VM only.

## What it produces
`taoci-gnulinux-arm64.iso`: a bootable UEFI arm64 live image of Taoci GNU/Linux (Debian testing base) with the preinstalled apps from
`config/package-lists/taoci.list.chroot` (same list as `../provision/packages.list` plus live/boot basics), regular Firefox from
Mozilla's repo (hook 0100, key fingerprint verified), Flathub configured, the
Taoci fastfetch logo, and the `taoci-base` package. The package owns the Taoci
release identity, the Taoci APT repository and the pins that keep the system on
Debian testing (forky). See [ADR-0008](../../../docs/adr/ADR-0008-taoci-base-package.md).

## Build (on the VM)
```bash
sudo apt install live-build                 # one-off, ~60 MB
scripts/vm/sync-build.sh --install          # Glaze session into ~/.local (existing workflow)
~/taoci-apps/build-all.sh                    # Taoci apps into /usr/local (only if not already installed)
packaging/taocilinux/image/stage.sh          # copy those into config/includes.chroot (gitignored)
packaging/taocilinux/image/build.sh --slim   # or without --slim for the full app set
# result: ~/taoci-iso-out/taoci-gnulinux-arm64[-slim].iso (+ .sha256); work dir is deleted afterwards
```
`build.sh` takes `flock /tmp/heavy-build.lock`, checks free disk first (8 GB slim, 16 GB full), runs `lb build` under `nice`,
and removes `~/taoci-iso-work` on exit (success or failure; `--keep` to inspect).

## Resource estimate (not measured yet)
| | slim | full |
|---|---|---|
| download | ~0.9 GB | ~2.5 GB |
| peak disk (chroot + apt cache + squashfs + iso) | ~7 GB | ~14 GB (does NOT fit in the VM's 12 GB free) |
| ISO size | ~1.3 GB | ~2.8 GB |
| time (4 vCPU, shared VM) | ~30-50 min | ~60-100 min |
The slim variant fits the VM now; the full ISO needs more disk (grow the qcow2 or build elsewhere).

## Layout
- `auto/config`: live-build options (forky, arm64, grub-efi, iso-hybrid, username `glaze`).
- `config/package-lists/`: `taoci.list.chroot` (base apps, live bits, Glaze runtime), `taoci-extra.list.chroot` (heavy apps, dropped by `--slim`).
- `config/hooks/normal/`: 0100 Firefox from Mozilla's repo, 0200 installs `taoci-base` and configures Flathub, 0300 finishes Taoci apps/Glaze + Plymouth theme,
  0400 Calamares checks (modules present, YAML parses, `calamares -d` dry parse) and enables the live install hint.
- `arch/<arch>.list`: per-architecture packages (kernel, GRUB: `grub-efi-arm64`, or `grub-efi-amd64` + `grub-pc-bin`); `auto/config`
  copies the one for `TAOCI_ARCH` to `config/package-lists/arch.list.chroot`. `config/bootloaders/`: the three amd64/arm64 boot entries.
- `config/includes.chroot/`: fastfetch, mimeapps, Qt theme env, tty1 autologin drop-in, `/etc/skel/.bash_profile` (starts the Glaze session on tty1). `stage.sh` builds the base package from `../base/` and stages the Taoci apps, Glaze, Plymouth theme and sway.conf.

## Known gaps
- No `.deb` for Glaze or the Taoci apps: they travel as staged files under `/usr/local` (see `../../taoci-apps/PACKAGING-TODO.md`).
- Installer (Calamares) written but not yet run from a booted ISO (see "Installer").
- Boot test in QEMU (UEFI `edk2-aarch64-code.fd`) not done; Plymouth in the initramfs not verified.

## Installer
"Install Taoci GNU/Linux" (Calamares 3.3, Debian's `calamares` package with Taoci's own settings; `calamares-settings-debian` is not used).

- Packages: `config/package-lists/calamares.list.chroot` (calamares, QML modules for the slideshow, parted/kpartx/gdisk, ext4/btrfs/xfs/vfat
  tools, cryptsetup, squashfs-tools, rsync, efibootmgr, os-prober, user-setup, sudo, pkexec). GRUB for the target is in `arch/<arch>.list`,
  so it is already inside the squashfs that gets copied.
- Settings: `config/includes.chroot/etc/calamares/` - `settings.conf` (sequence), `branding/taoci/` (Glaze Clay look: ink sidebar, paper pages,
  terracotta current step and primary button; `show.qml` slideshow; logo/welcome images from `brand/taoci`), `modules/*.conf`.
- What the install does: partition (erase disk or manual; GPT + 512 MiB ESP; ext4 default, btrfs/xfs; optional LUKS1 full-disk encryption;
  swap file), `unpackfs` copies `/run/live/medium/live/filesystem.squashfs`, `users` creates the chosen user (in `sudo`; root stays locked;
  hostname `taoci`), `packages` removes live-boot/live-config/live-tools and calamares from the copy, `shellprocess@taoci`
  (`/usr/lib/taoci/calamares-finalize`) removes the live tty1 autologin drop-in, the live user `glaze` and the installer files, keeps Taoci in
  `os-release`/`issue` and gives the new user the Glaze session. `/usr/lib/taoci/login-screen` then turns on LightDM with the Glaze look, it is in the image but switched off
  because the live session logs in on tty1. The "log in automatically" box writes LightDM's automatic login (`contextualprocess` +
  `calamares-autologin`). If LightDM is missing, a text login on tty1 still starts Glaze. Then initramfs, `grubcfg`, `bootloader` (GRUB EFI, id `taoci`,
  plus the removable-media fallback `BOOTAA64.EFI`/`BOOTX64.EFI`; amd64 BIOS installs use grub-pc).
- Other desktops: with internet, the Desktop page (`packagechooser@desktop`) also offers KDE Plasma, GNOME, Xfce, Cinnamon, MATE and LXQt.
  `shellprocess@taoci-desktop` runs `/usr/lib/taoci/desktop-install`, which downloads everything before it installs anything and switches to SDDM
  or GDM if that desktop uses one, including the automatic login. Glaze stays as a session on the login screen. If the download fails the install still
  finishes with Glaze, and a notification at login gives the command to try again. Offline, `taoci-install` hides the page.
- Launch: `taoci-install.desktop` (Start menu, System; and a desktop icon in the live session) runs `/usr/bin/taoci-install`, which starts
  Calamares as root on the current Wayland display (`sudo -n` for the live user, else `pkexec`) and hides the live `/etc/fstab` meanwhile.
- `taoci-install` checks memory, disk, network and Secure Boot first and shows them when run in a terminal, in plain ASCII when the
  locale isn't UTF-8 (`--plain` forces that, `--check` stops after the checks). If Calamares crashes it says so and names the log.
- First boot in live: `taoci-live-hint.service` (systemd user unit, only when `/run/live/medium` exists) adds the desktop shortcut to
  `~/.config/glaze/desktop.toml` and shows one notification pointing at the installer.
- Checks done (2026-11-19): YAML of every config parses (PyYAML); shellcheck 0.11 clean on hook 0400, `taoci-install`,
  `calamares-finalize`, `calamares-autologin`, `taoci-live-hint`, `auto/config`. In the arm64 dev VM (Debian 13, `calamares` 3.3.14, Qt6)
  `calamares -d -c <copy of etc/calamares>` loaded the branding, all 8 view steps and every job module of the sequence with no config errors,
  ran the requirement checks and loaded `show.qml`; on a headless Sway it showed the Taoci-branded welcome page
  (`docs/screens/installer/cal-welcome.png`; it reports "no partitions" because the VM's only disk holds `/`).
- Not testable without booting the ISO: partitioning, unpackfs from the real live medium, the GRUB install on real/virtual firmware,
  LUKS unlock at boot, the first boot of the installed system into Glaze, and the desktop icon/notification in a live session.

## Installed system: Btrfs and snapshots

Calamares formats the root as Btrfs by default (`modules/partition.conf`) with the subvolumes
`@` (/), `@home`, `@snapshots` (/.snapshots), `@var_log`, `@cache` and `@swap` (`modules/mount.conf`),
`noatime,compress=zstd`. The `taoci-snapshot` package (`../deb/taoci-snapshot`) then provides:

- Snapper config `root` (numbered snapshots, 2-12 kept, no timeline), set up by `taoci-snapshot-setup`
  from `calamares-finalize`; Snapper's own APT hook takes a pre and a post snapshot around every APT run.
- `grub-btrfs` (Taoci build, set `taoci` in the APT repo): a "Taoci snapshots" GRUB submenu, kept
  current by `grub-btrfsd`. A booted snapshot is read-only, so an initramfs script adds a RAM overlay.
- `taoci-rollback N`: the current `@` becomes `@rollback-<date>` and snapshot N becomes `@`; reboot.
- A "Fresh install" snapshot, taken after the bootloader step (`shellprocess@taoci-snapshot`).

The image build pulls Taoci packages from `config/archives/taoci.list.chroot`; `stage.sh` exports
the archive key next to it.
