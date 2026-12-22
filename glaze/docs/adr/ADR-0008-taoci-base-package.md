# ADR-0008 — Taoci base package

> **Superseded base (2026-12-03):** Taoci is now based on Debian testing (forky) with its own kernel and APT repository. See [ADR-0009](ADR-0009-debian-testing-base.md). Mentions of Debian 13, trixie and trixie-backports below are historical.

## Decision

Taoci GNU/Linux 26.11 is a Debian 13 derivative. The image keeps Debian's kernel,
APT packages and security sources. Taoci owns its release identity and Glaze
desktop defaults through the architecture-independent `taoci-base` package.
The live-image builder installs the same package for arm64 and amd64. The
installer copies it as part of the image's installed package set.

The package supplies `ID=taoci`, `VERSION_ID=26.11` and `ID_LIKE=debian` in
`/etc/os-release`. Taoci sets its own release number.
`dpkg-divert` keeps Debian's file available for upgrades and restores it when
`taoci-base` is removed. Debian's `/usr/lib/os-release` stays available during
package transitions. APT's Debian suite remains `trixie`.

Glaze publishes the display to systemd and D-Bus before requesting the desktop
portal. Taoci skips early systemd portal requests until a graphical display has
been exported. Both Glaze sessions use the GTK settings and file chooser
portals. The Sway profile also supplies screen capture through the wlroots
portal.

## Scope

The package ships on the image and can be installed on the Debian 13
development VM. APT continues to use Debian's signed upstream repositories
for base and security updates. Taoci packages are also published in the signed
APT repository `https://repo.taocilinux.org/apt` (source: `taocilinux/taoci-apt`, suite `trixie`, component `main`).
From 26.11-7, `taoci-base` ships that source (`/etc/apt/sources.list.d/taoci.sources`) and the archive key
(`/usr/share/keyrings/taoci-archive-keyring.gpg`), so installed systems receive `taoci-base` updates through APT.

## Base defaults (26.11-2)

`taoci-base` also carries the system defaults that make Taoci more than relabelled Debian. Each is a plain
config file, so removing the package or overriding the file in `/etc` restores Debian's behaviour.

- Compressed swap in RAM: `zram-generator.conf.d/50-taoci.conf` (half of memory, at most 8 GiB, zstd) and
  zram-tuned sysctls in `sysctl.d/60-taoci-zram.conf`. Requires `systemd-zram-generator`.
- Automatic Debian security updates: `apt.conf.d/20taoci-auto-upgrades` enables `unattended-upgrades`,
  which by default installs from the security origin only.
- Flathub as a system Flatpak remote: `/etc/flatpak/remotes.d/flathub.flatpakrepo` (the official file),
  added offline at first use with no network needed during the image build.
- Desktop responsiveness: `earlyoom` kills the biggest process before the system thrashes; the journal is capped at
  300 MB / 1 month (`journald.conf.d/50-taoci.conf`); stuck services get 15 s at shutdown and logout instead of 90 s
  (`system.conf.d` and `user.conf.d`).
- Plain-text logs only (26.12-3): journald keeps the current boot in RAM (`Storage=volatile`, 48 MB) and forwards
  everything to `rsyslog`, which writes `/var/log/syslog`, `auth.log`, `kern.log` and others, rotated by `logrotate`.
  No binary journal on disk, upgrading from an older release deletes the old one. `taoci logs [n]` shows them.
- Wi-Fi privacy: NetworkManager uses a stable random MAC per network (`NetworkManager/conf.d/50-taoci-privacy.conf`).
  Scan-time randomisation stays off as in Debian, because some drivers break with it.
- Daily Flatpak app updates: `taoci-flatpak-update.timer` (15 min after boot, then daily, randomised, idle I/O),
  enabled on first install only so an admin's `systemctl disable` survives upgrades.
- Faster boot: `NetworkManager-wait-online` is disabled (systemd preset and first-install postinst) so boot does
  not wait for the network; missed `apt-daily` and `apt-daily-upgrade` runs wait 20 minutes after boot instead of
  firing at login. `fstrim.timer` is enabled for weekly SSD trim.
- Smaller system: `dpkg.cfg.d/50-taoci-nodoc` stops info pages and package docs from being installed (copyright
  files stay). Man pages are back from 26.12-3. The image hook `0210-taoci-nodoc` removes the docs installed before
  `taoci-base`. Translations are kept.
- Firmware updates (`fwupd`, `taoci firmware`), package hints for unknown commands (`command-not-found`) and fast `locate` (`plocate`).
- `taoci` command: `taoci info` (fastfetch with the Taoci logo), `taoci version`, `taoci update` (APT and Flatpak),
  `taoci swap`, `taoci logs`, `taoci firmware`, `taoci clean` (unused packages, caches, old logs) and `taoci doctor` (disk, failed services, earlyoom,
  zram, pending updates, Flathub; exits non-zero when something needs attention). Bash completion included.

The image also installs CUPS with `cups-browsed` for driverless (IPP Everywhere) printing. The added packages are `Recommends`, so a minimal install can leave them out. The image lists them explicitly.
Verified in a Debian 13 arm64 container: install, `taoci` subcommands, the Flathub remote, the APT periodic
settings, zram unit generation, the merged journald and stop-timeout config, `taoci doctor` and clean removal. Not yet verified: zram active at boot, and an unattended
upgrade run, on a booted image.

## Base system pass (26.12-3)

The image builds with `--apt-recommends false`, which quietly dropped things Debian only recommends. The ISO now
lists them itself: `systemd-timesyncd` (there was no clock sync at all), `alsa-ucm-conf` and `alsa-topology-conf`
(no speakers or mics on SOF laptops without them), `avahi-daemon` and `libnss-mdns` (CUPS found no printers),
`logrotate` (`/var/log/syslog` was never rotated), plus `man-db`, `xdg-utils`, `fonts-noto-cjk`, `bolt`,
`switcheroo-control` and `iio-sensor-proxy`. `openssh-server` is gone from the desktop image.

`taoci-security-defaults` was in the tree but never on the ISO, so the nftables firewall and AppArmor never shipped.
It is now a plain `DEBIAN/` package installed by the image like the others, it enables `nftables` and `apparmor` in
the image chroot, and mDNS from the local network is open on both firewall profiles so printer discovery works on
an untagged home network.

Debian branding is replaced where users see it. `taoci-base` diverts base-files' `/etc/issue` and `/etc/issue.net`
and ships Taoci ones, replaces Debian's `/etc/motd` text, adds `/etc/dpkg/origins/taoci` (parent Debian), and the
os-release `VERSION` is just `26.12`. `taoci version` still says it is based on Debian, that stays factual.

systemd stays Debian's build, it is already split into small packages and `resolved`, `homed`, `oomd`,
`networkd` units are not installed or not enabled. Rebuilding it would make Taoci own every systemd security fix.
Instead the units Taoci has no use for are off: `e2scrub_all.timer` and `e2scrub_reap.service` (ext4 on LVM only)
and `man-db.timer` (dpkg triggers already rebuild the index).

`taoci-tuning` 26.12-3 adds `zswap.enabled=0` (zram is the swap), `vm.max_map_count=1048576` for games,
`kernel.split_lock_mitigate=0`, and blacklists the `iTCO_wdt` and `sp5100_tco` watchdog drivers. Btrfs mounts use
`compress=zstd:1`, faster than the default level for about the same ratio on desktop data. `taoci-snapshot` keeps
`/.snapshots` out of the plocate database.

Tested in a Debian testing arm64 container: the four packages install, the diversions and banners are right and
go away on purge, a `base-files` reinstall keeps the Taoci banners, journald reads the volatile config, both
firewall profiles pass `nft -c`, the timers are disabled and `man` works. Not yet tested on a booted ISO.
