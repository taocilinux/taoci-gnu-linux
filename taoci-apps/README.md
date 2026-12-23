# Taoci apps

Forked, rebranded and themed essential apps for Taoci GNU/Linux.

| App | Directory | Upstream | Licence |
|---|---|---|---|
| Taoci Files | `taoci-files` | Thunar 4.20.2 (Xfce) | GPL-2.0-or-later |
| Taoci Terminal | `taoci-terminal` | foot 1.21.0 | MIT |
| Taoci Text | `taoci-text` | GNOME Text Editor 48.3 | GPL-3.0-or-later |
| Taoci Calculator | `taoci-calculator` | GNOME Calculator 48.1 | GPL-3.0-or-later |
| Taoci Monitor | `taoci-monitor` | GNOME System Monitor 48.1 | GPL-2.0-or-later |
| Taoci Store | `taoci-store` | new (Python, GTK4 + libadwaita) | GPL-3.0-or-later |

Each fork has a `NOTICE-TAOCI.md` (upstream, tag, commit, changes). Shared: `theme/` (CSS templates and loaders),
`tools/` (generators and patch scripts), `icons/`, `icon-theme/Taoci`, `etc/xdg/mimeapps.list`.
Debian packages: `../packages/apps/build-debs.sh OUTDIR`. For development, `./build-all.sh` installs everything to
`/usr/local`. See `DECISIONS.md`, `INTEGRATION.md`, `PACKAGING-TODO.md`.
