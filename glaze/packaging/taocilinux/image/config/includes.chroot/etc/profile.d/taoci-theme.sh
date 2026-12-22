# Taoci GNU/Linux: make Qt apps follow the GTK theme and the Glaze light/dark scheme (see glaze-colour-scheme).
# KDE and LXQt theme Qt themselves. KWin also exits at start with the gtk3 theme, it has no display to open yet.
case "${XDG_CURRENT_DESKTOP:-}:${DESKTOP_SESSION:-}" in
  *KDE*|*plasma*|*LXQt*|*lxqt*) return 0 ;;
esac
export QT_QPA_PLATFORMTHEME=gtk3
if [ "$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/glaze/colour-scheme" 2>/dev/null)" = dark ]; then
  export QT_STYLE_OVERRIDE=Adwaita-Dark
fi
