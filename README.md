<p align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="brand/taoci/taoci-brush-lockup-full-on-dark.svg">
  <img src="brand/taoci/taoci-brush-lockup-full.svg" alt="Taoci GNU/Linux" width="400">
</picture>
</p>

# Taoci GNU/Linux

Taoci GNU/Linux is a rolling distribution based on Debian testing (forky). It
ships its own kernel (`linux-image-taoci`, tuned for responsiveness and low
memory), its own desktop environment, [Glaze](https://github.com/taocilinux/GlazeDE),
a Btrfs + Snapper installer default, its own system tools, and the Taoci APT
repository (`https://repo.taocilinux.org/apt`) layered over Debian testing.
`taoci-base` carries the release identity, APT sources and pins.

| Directory | What it is |
|---|---|
| [`glaze/`](glaze/) | Bundled GlazeDE desktop source (Rust): compositor, shell, settings, session. Upstream: [GlazeDE](https://github.com/taocilinux/GlazeDE). MIT or Apache-2.0. |
| `taoci-apps/` | Themed forks of essential apps (Files, Terminal, Text, Calculator, Monitor, Viewer) and the Taoci Store. Each keeps its upstream licence (GPL). |
| `brand/` | Logo kit, wallpapers and generators. |
| `glaze/packaging/taocilinux/deb/taoci-base/` | Taoci release identity and Glaze desktop defaults, built as `taoci-base`. |
| `glaze/packaging/taocilinux/image/` | live-build recipe for the live ISO. |
| `build/` | Build scripts for the x86_64 live ISO (see below). |

Status: early beta. Developed and tested on aarch64 in QEMU. The x86_64 build has not been tested on real hardware yet.

## Desktop source

GlazeDE is developed in its own [repository](https://github.com/taocilinux/GlazeDE), with the full docs and CI. This repo keeps a checked-in copy under `glaze/` so the ISO builds on its own, and the two don't sync automatically. Make desktop changes in GlazeDE, then run `python3 build/sync-desktop.py` to check for drift (it reads a GlazeDE checkout at `../glazede`, or pass `--source`), or add `--apply` to refresh the copy. It flags conflicting edits in the copy. After reviewing a conflict, use `--replace PATH` with the path relative to `glaze/`. The ISO recipe and the app sources live here.

## Build the live ISO (x86_64)

See [`build/README.md`](build/README.md).
