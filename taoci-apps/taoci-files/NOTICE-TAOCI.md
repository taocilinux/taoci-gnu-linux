# Taoci Files

Taoci Files is the file manager of Taoci GNU/Linux. It is a **derivative (fork) of Thunar**
from the Xfce project (https://gitlab.xfce.org/xfce/thunar), taken from tag `thunar-4.20.2`
(commit `11a519f8b40c2bd965fdc0b8e32d76d36b96ee7e`), the version packaged by Debian 13 (trixie), with the changes up
to `thunar-4.20.11` merged in.

Licence: GPL-2.0-or-later (see `COPYING`, `COPYING.LIB`). All upstream copyright headers are kept.
"Thunar" and "Xfce" are credited as the base project only; they are not part of this product name.

## Changes against upstream

- Product renamed Taoci Files: binary `taoci-files`, application id `org.taoci.Files`
  (D-Bus names `org.taoci.Files`, `org.taoci.FileManager`), desktop file `org.taoci.Files.desktop`
  (with `StartupWMClass=org.taoci.Files`), icon `org.taoci.Files`, config dir `~/.config/taoci-files`,
  window titles and About dialog ("Taoci Files", "Based on Thunar 4.20.11 by the Xfce project").
  Translations for strings that contain the old name fall back to English.
- `thunar/taoci-theme.c`: loads `taoci-light.css` / `taoci-dark.css` (installed to `$datadir/taoci-files`),
  follows `org.gnome.desktop.interface color-scheme` live (what `glaze-colour-scheme` sets),
  sets icon theme `Taoci` and font Inter. `TAOCI_SCHEME=light|dark` and `TAOCI_THEME_DIR` override for testing.
- Files that Debian's thunar also installs have their own names or places: `taoci-files-settings`,
  `org.taoci.Files.Settings.desktop`, `org.taoci.Files.BulkRename.desktop`, gettext domain `taoci-files`, custom
  actions in `taoci-files/uca.xml` (moved there from the older `Taoci Files/uca.xml`), the mail target and the two
  `stock_folder-*` icons under `$datadir/taoci-files`. Send-to targets of other packages are still read from `Thunar/sendto`.
- `taoci-theme/*.css`: generated from `../theme/gtk3.css.in` by `../tools/gen-css.py` (do not edit by hand).
- Build: the Debian package in `../../packages/apps/taoci-files` has the configure line
  (`--program-transform-name` renames the binary, `--libdir` keeps `libthunarx-3` private).
