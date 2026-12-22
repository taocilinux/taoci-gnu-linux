# ~/.bash_profile for the Taoci GNU/Linux live image (user glaze, tty1 autologin).
# getty autologs glaze in on tty1 (systemd drop-in in /etc/systemd/system/getty@tty1.service.d).
# pam_systemd has started `systemd --user` and, with dbus-user-session, its session bus.
[ -f ~/.bashrc ] && . ~/.bashrc
export PATH="/usr/local/bin:$HOME/.local/bin:$PATH"

# With a display manager (another desktop picked in the installer) the login screen starts the session, and it
# may read this file on tty1 itself.
if [ ! -e /etc/systemd/system/display-manager.service ] && [ -z "$WAYLAND_DISPLAY" ] && [ -z "$DISPLAY" ] && [ "$(tty)" = /dev/tty1 ]; then
    export DBUS_SESSION_BUS_ADDRESS="unix:path=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/bus"
    # virtio-gpu without virgl: software cursors are more reliable.
    export WLR_NO_HARDWARE_CURSORS=1
    # The safe graphics entry takes priority over the opt-in Xorg session.
    backend=""
    case " $(cat /proc/cmdline 2>/dev/null) " in
        *" taoci.session=sway "*) backend=sway ;;
        *" taoci.session=x11 "*) backend=x11 ;;
    esac
    [ -n "$backend" ] || backend="${GLAZE_BACKEND:-$(cat "$HOME/.config/glaze/session-backend" 2>/dev/null)}"
    case "$backend" in
        x11) exec startx /usr/local/bin/glaze-session run --x11 -- vt1 -keeptty >"$HOME/session.log" 2>&1 ;;
        glaze|sway) ;;
        *) backend=sway ;;
    esac
    exec glaze-session run --backend "$backend" >"$HOME/session.log" 2>&1
fi
