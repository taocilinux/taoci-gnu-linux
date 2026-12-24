# Packaging TODO for the Taoci apps

The packages are in `packages/apps`. Still open:

- [ ] Publish `taoci-tools-helper` with them, `taoci-tools` depends on it and it is not in the archive yet.
- [ ] Installed systems: a package they already have must depend on `taoci-apps`, directly or through `glaze-desktop`. A Recommends does nothing, Taoci turns recommended packages off.
- [ ] Image recipe: install `taoci-apps` instead of staging `/usr/local`, and drop the Debian apps it replaces.
- [ ] arm64 packages. `build-debs.sh` builds amd64 only.
- [ ] Taoci Files: Debian's fix for permanent deletion without a warning (thunar bug #1110905) is missing in the fork.
- [ ] Debian's `thunar` stays installed as long as `thunar-archive-plugin` and `thunar-volman` do, both depend on it. Package the archive plugin for Taoci Files to get rid of it.
- [ ] State the licence of `icon-theme/`, its package says GPL-3.0-or-later like the Store and the tools.
- [ ] Patch series against the upstream tarballs (`3.0 (quilt)`, `debian/watch`) instead of full trees, so upstream fixes can be merged.
- [ ] Translations: regenerate the .pot and .po files for the new product names, changed strings fall back to English.
- [ ] Man pages for the terminal, text editor, monitor, viewer, store and tools.
