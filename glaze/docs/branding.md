# Branding

Glaze is distro-neutral. Taoci artwork shows only on Taoci.

## Detection

`glaze_common::brand` parses `/etc/os-release` (fallback `/usr/lib/os-release`): `ID`, `ID_LIKE`, `NAME`, `PRETTY_NAME`, `VERSION_ID`, `LOGO`.
`ID=taoci` or `taoci` in `ID_LIKE` means Taoci. Anything else (Void, Debian, Fedora, Arch, missing file) gets the neutral Glaze mark and the distro name as text (`PRETTY_NAME`, else `NAME`, else "Linux").

## Config

```toml
[branding]
logo = "auto"   # auto | taoci | glaze | /path/to/image.svg
name = "auto"   # auto | literal text
```

- `auto` logo: Taoci symbol on Taoci, the distro's own artwork elsewhere, and the Glaze mark when the system ships none.
- On the Start button, when `logo = auto` on a non-Taoci distro, the os-release `LOGO=` icon is used if the icon theme has it, then an installed `<ID>-menu-icon` or `<ID>-logo`, and otherwise the Glaze mark.
- A file path is used on the Start button, start menu header and About page; an unreadable file falls back to the Glaze mark.
- Settings > About > Branding edits both keys.

## Artwork

Glaze mark: 釉 (glaze), redrawn from Ma Shan Zheng (SIL OFL 1.1), in celadon. `glaze-symbol.svg` and `glaze-symbol-on-dark.svg` are in the shell resources and `apps/glaze-settings/resources/brand/`.

## Default theme

Taoci starts with Glaze Clay in light. Any other distro, or an os-release that cannot be read, starts with Glaze Celadon, which is dark only. A theme set in Settings always wins.

## Taoci-only by design (not distro-aware)

- `packaging/taocilinux/**` (image build, Plymouth, fastfetch, profile scripts): Taoci images only.
- `assets/wallpapers` set `taoci` and `scripts/gen-wallpapers.py`: an optional selectable set; the default is `paper-hills` on Taoci and `celadon` elsewhere.
- `apps/glaze-shell/src/start_pane.rs`: `taoci-*` app ids are only first-match candidates beside generic ones (`foot`, `thunar`, ...).
- `apps/glaze-settings/src/colourscheme.rs`: `/etc/profile.d/taoci-theme.sh` probe, shown as "not installed" elsewhere.
- Wallpaper keyword and "Taoci strip" wording in `catalog.rs` / `startmenu.rs` / Appearance accent preset "Taoci red": preset names, not branding.
- Test fixtures and `crates/glaze-shell-core/src/view.rs` demo hostname.
- Docs and ADRs describing the Taoci target.

## Made distro-aware

Start button, start menu header, classic menu strip and About box title, Settings header subtitle, About page hero, Licences base-system row, `glaze-settings` usage text.
