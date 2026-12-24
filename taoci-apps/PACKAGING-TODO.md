# Packaging TODO for the Taoci apps

The packages are in `packages/apps`. Still open:

- [ ] Installed systems: a package they already have must depend on `taoci-apps`, directly or through `glaze-desktop`. A Recommends does nothing, Taoci turns recommended packages off.
- [ ] Image recipe: install `taoci-apps` instead of staging `/usr/local`, and drop the Debian apps it replaces.
- [ ] Debian's `thunar` stays installed as long as `thunar-archive-plugin` and `thunar-volman` do, both depend on it. Package the archive plugin for Taoci Files to get rid of it.
- [ ] Patch series against the upstream tarballs (`3.0 (quilt)`, `debian/watch`) instead of full trees, so upstream fixes can be merged.
- [ ] Translations: regenerate the .pot and .po files for the new product names, changed strings fall back to English.
- [ ] Man pages for the terminal, text editor, monitor, viewer, store and tools.
