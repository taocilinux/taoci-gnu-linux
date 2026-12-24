<p align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="brand/taoci/taoci-brush-lockup-full-on-dark.svg">
  <img src="brand/taoci/taoci-brush-lockup-full.svg" alt="Taoci GNU/Linux" width="400">
</picture>
</p>

# Taoci GNU/Linux

Taoci GNU/Linux is a desktop distribution with its own releases, currently 26.12. A release is a frozen set of
packages from Debian testing (forky), served from our own repository at `repo.taocilinux.org`, so an installed
system never asks Debian's servers for anything. Security fixes and new versions of our packages are added to it
every day, and the next release arrives with a normal `apt upgrade`.

On top of that sit our own kernel (`linux-image-taoci`, tuned for responsiveness and low memory), our own desktop,
[Glaze](https://github.com/taocilinux/GlazeDE), our own apps, and a Btrfs install that takes a snapshot around every
APT run, so a bad update can be undone from the boot menu.

| Directory | What it is |
|---|---|
| [`glaze/`](glaze/) | Bundled GlazeDE desktop source (Rust): compositor, shell, settings, session. Upstream: [GlazeDE](https://github.com/taocilinux/GlazeDE). MIT or Apache-2.0. |
| `taoci-apps/` | Themed forks of essential apps (Files, Terminal, Text, Calculator, Monitor, Viewer) and the Taoci Store. Each keeps its upstream licence (GPL). |
| `brand/` | Logo kit, wallpapers and generators. |
| `glaze/packaging/taocilinux/deb/taoci-base/` | Taoci release identity and Glaze desktop defaults, built as `taoci-base`. |
| `glaze/packaging/taocilinux/image/` | live-build recipe for the live ISO. |
| `build/` | Build scripts for the x86_64 live ISO (see below). |

Status: early beta. The x86_64 image is built every night the code changed, and only published after it boots to the desktop in a virtual machine. It has not been tested on real hardware yet.

Download: [iso.taocilinux.org](https://iso.taocilinux.org)

## Desktop source

GlazeDE is developed in its own [repository](https://github.com/taocilinux/GlazeDE), with the full docs and CI. This repo keeps a checked-in copy under `glaze/` so the ISO builds on its own, and the two don't sync automatically. Make desktop changes in GlazeDE, then run `python3 build/sync-desktop.py` to check for drift (it reads a GlazeDE checkout at `../glazede`, or pass `--source`), or add `--apply` to refresh the copy. It flags conflicting edits in the copy. After reviewing a conflict, use `--replace PATH` with the path relative to `glaze/`. The ISO recipe and the app sources live here.

## Build the live ISO (x86_64)

See [`build/README.md`](build/README.md).
