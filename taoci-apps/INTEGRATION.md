# Integration proposals for the lead (Glaze repo not touched)

## Default pinned apps (`panel.default_pins` / `launcher.pinned`)
Use desktop ids: `org.taoci.Files.desktop`, `org.taoci.Terminal.desktop`, (browser), `org.taoci.Text.desktop`.
Windows group with their launcher because the Wayland app id equals the desktop file id without `.desktop`
(`org.taoci.Files`, `org.taoci.Terminal`, `org.taoci.Text`) and `StartupWMClass` is set to the same value.
Taoci Terminal client windows use app id `org.taoci.Terminal.client`.

## Default apps
Merge `taoci-apps/etc/xdg/mimeapps.list` into `/etc/xdg/mimeapps.list` (replaces thunar.desktop and org.gnome.TextEditor.desktop).
Glaze Settings > Default apps should list the `org.taoci.*` desktop files.

## Colour scheme hooks
- Terminal: `glaze-colour-scheme` calls `taoci-terminal-scheme dark|light` (done by the lead).
- GTK3/libadwaita Taoci apps follow gsettings `color-scheme` live, no hook needed.

## Packaging
- `packages/apps/build-debs.sh OUTDIR` builds one package per app plus `taoci-icon-theme` and the metapackage `taoci-apps`.
  They install to /usr and next to Debian's thunar, foot, gnome-text-editor, gnome-calculator, gnome-system-monitor and loupe.
- Desktop file ids are the ones from the first images, so pins and default apps keep working.
- The first install of a package removes the copy older images left in /usr/local (`packages/apps/*/debian/usr-local.list`).
- `taoci-apps/build-all.sh` still installs everything to /usr/local for development. Those copies hide the packages.
