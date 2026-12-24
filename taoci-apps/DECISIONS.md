# Taoci apps: decisions (agent E, defaults chosen autonomously)

| Topic | Decision |
|---|---|
| Repo layout | One local git repo (`taoci-apps`, no remote). Each fork is a plain source tree (upstream `.git` dropped) with `NOTICE-TAOCI.md` stating upstream, tag and commit. Shared pieces: `theme/` (CSS templates + loaders), `tools/` (generators, patch scripts), `icons/` (app icons), `icon-theme/Taoci` (folder/place icon theme, inherits Adwaita), `etc/`. |
| Pinned upstream | The tag matching Debian trixie's packaged version, with later fixes merged in for Files: Thunar 4.20.11, foot 1.21.0, GNOME Text Editor 48.3. |
| Install | Built in the VM with the upstream build system into `/usr/local` (never touches Debian packages). Binaries `taoci-files`, `taoci-terminal`, `taoci-text`, ...; ids `org.taoci.<Name>`. |
| Names | Product names "Taoci Files/Terminal/Text/Viewer/Calculator/Monitor/Store"; no GNOME/Xfce in names; About dialogs say "Based on X <version>". Translations of changed strings fall back to English. |
| Theme tokens | Light: bg #FAF9F5, raised #FCFBF7, panel #F5F2EA, hairline #CFC6B4, ink #2B2926, muted #6B665C, accent #D97757 (dark text #2B1A12), selection #F2D5C6. Dark: bg #2B2926, raised #33302C, sunken #24221F, hairline #4A4640, ink #F3EFE6, muted #B3AC9F, selection #584035. Single source: `tools/gen-css.py`. |
| Light/dark | GTK3 (Files): loader follows gsettings `color-scheme`. libadwaita apps: loader follows `AdwStyleManager` dark. Terminal: reads `~/.config/glaze/colour-scheme`, live switch by SIGUSR1/SIGUSR2 (`taoci-terminal-scheme`, called by glaze-colour-scheme). `TAOCI_SCHEME=light|dark` forces a scheme for testing. |
| libadwaita theming | Override libadwaita's named colours plus a small rule set (hairlines, 5-6px radii, no shadows, terracotta focus ring); no widget rewrites. CSS loaded at USER priority from `/usr/local/share/taoci-<app>/`. |
| Fonts | UI: Inter (installed). Terminal: Noto Sans Mono (JetBrains Mono not installed; no extra downloads). |
| Icons | Own flat paper app icons (generated, `tools/gen-icons.py`); icon theme `Taoci` set by each app for folders/places; other icons fall back to Adwaita. |
| Not done by design | No push, no GitHub, no edits to the Glaze repo; integration changes are proposals in `INTEGRATION.md`. |

## Status notes (end of session)
- Taoci Viewer is built on Loupe 49.2 (commit 8cdd9988) while the other GNOME forks stay on 48: Loupe 48 only talks to glycin 1 image loaders, and 26.12 has glycin 2, so it could not open a single image. `tools/viewer-source.sh` fetches and patches the tree.
- Taoci Monitor: built and installed; light and dark screenshots verified (screens/monitor-1.png, monitor-light.png).
- Taoci Store: runs, lists suggestions; apt search and install/remove of `cowsay` verified with the same apt-get command line but via `sudo -n` (pkexec needs a password prompt that could not be answered here). Flatpak listing came back empty: the Flathub appstream data was not available (`flatpak update --appstream` produced nothing within 100 s), so Flatpak search/install is unverified.
- Taoci Files: home icon fixed and verified (screens/files-about.png shows it); About dialog strings confirmed in the binary but the dialog was not opened.
