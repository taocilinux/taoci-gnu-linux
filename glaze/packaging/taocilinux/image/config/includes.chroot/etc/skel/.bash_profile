# ~/.bash_profile for the Taoci GNU/Linux live image (user glaze, tty1 autologin).
# getty autologs glaze in on tty1 (systemd drop-in in /etc/systemd/system/getty@tty1.service.d).
# pam_systemd has started `systemd --user` and, with dbus-user-session, its session bus.
[ -f ~/.bashrc ] && . ~/.bashrc
export PATH="/usr/local/bin:$HOME/.local/bin:$PATH"

# Installed systems have a login screen, which starts the session itself and may read this file on tty1.
if [ ! -e /etc/systemd/system/display-manager.service ] && [ -z "$WAYLAND_DISPLAY" ] && [ -z "$DISPLAY" ] && [ "$(tty)" = /dev/tty1 ]; then
    exec /usr/lib/taoci/glaze-login-session
fi
