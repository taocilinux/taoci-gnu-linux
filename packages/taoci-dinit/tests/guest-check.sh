#!/bin/bash
# Runs inside the machine that boot.sh starts and prints its findings on the second serial port.
export PATH=/usr/sbin:/usr/bin LC_ALL=C
stty -F /dev/ttyS1 raw -echo 2>/dev/null
exec >/dev/ttyS1 2>&1
init=$(cat /proc/1/comm)
want=dinit; grep -q taoci.init=systemd /proc/cmdline && want=systemd
ok() { if [ "$2" = "$3" ]; then echo "CHECK ok   $1"; else echo "CHECK FAIL $1: wanted '$3', got '$2'"; fi; }
note() { echo "CHECK note $1: $2"; }
wait_for() { for _ in $(seq "$1"); do eval "$2" && return 0; sleep 0.5; done; return 1; }
yes() { eval "$1" >/dev/null 2>&1 && echo yes || echo no; }

ok "PID 1" "$init" "$want"
if grep -qw single /proc/cmdline; then
    wait_for 40 '[ "$(systemctl is-active rescue.service)" = active ] && pgrep sulogin'
    ok "rescue shell" "$(yes 'pgrep sulogin')" yes
    ok "nothing else has started" "$(systemctl is-active getty@tty1 NetworkManager | tr '\n' ' ')" "inactive inactive "
    pkill sulogin
    wait_for 100 '[ "$(systemctl is-active graphical.target)" = active ]'
    ok "leaving the shell continues the start" "$(systemctl is-active graphical.target getty@tty1 NetworkManager | tr '\n' ' ')" "active active active "
    journalctl -q -b --no-pager -t dinit | grep -v skipped | tail -20
    echo SCREENSHOT
    systemctl reboot
    exit
fi
wait_for 120 '[ "$(systemctl is-system-running)" != starting ]'
note "boot finished after" "$(cut -d' ' -f1 /proc/uptime) s"
ok "system state" "$(systemctl is-system-running)" running
systemctl list-units --failed --no-legend --plain | while read -r u _; do echo "CHECK note failed unit: $u"; journalctl -q -b --no-pager -n 8 -u "$u" | sed 's/^/CHECK note   /'; done
login=getty@tty1; grep -q lightdm /proc/cmdline && login=lightdm
for u in dbus systemd-logind systemd-journald systemd-udevd NetworkManager polkit cups.socket cron rsyslog systemd-timesyncd $login; do
    case $u in polkit) systemctl start polkit ;; esac
    ok "$u" "$(systemctl is-active $u)" active
done
ok "unit from an SMBIOS credential" "$(systemctl is-active from-smbios)" active
ok "hostname" "$(hostname)" boot-test
ok "root is writable" "$(yes 'touch /root/x')" yes
ok "kernel modules and udev" "$(yes 'ls /sys/class/drm/card* && [ -e /dev/disk/by-label/root ] && udevadm settle -t 20')" yes
ok "tmpfiles" "$(stat -c %a /tmp)" 1777
ok "journal knows units" "$(yes 'journalctl -q -b -u NetworkManager -n 1 | grep .')" yes
wait_for 40 'nmcli -t -f STATE general | grep -q ^connected'
ok "network" "$(nmcli -t -f STATE general | head -1)" connected
wait_for 60 'loginctl list-sessions --no-legend | grep -q tester'
sid=$(loginctl list-sessions --no-legend | awk '$3 == "tester" && !/manager/ { print $1; exit }')
wait_for 20 '[ "$(loginctl show-session "$sid" -p State --value)" = active ]'
ok "autologin session on seat0" "$(loginctl show-session "$sid" -p Seat --value)" seat0
ok "session is active" "$(loginctl show-session "$sid" -p State --value)" active
uid=$(id -u tester)
ok "session scope" "$(yes "[ -d /sys/fs/cgroup/user.slice/user-$uid.slice/session-$sid.scope ]")" yes
ok "runtime directory" "$(stat -c %U /run/user/$uid)" tester
wait_for 20 '[ "$(systemctl is-active user@$uid)" = active ]'
ok "user manager" "$(systemctl is-active user@$uid)" active
as() { runuser -u tester -- env XDG_RUNTIME_DIR=/run/user/$uid DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/$uid/bus "$@"; }
wait_for 40 '[ "$(as systemctl --user is-active pipewire.socket)" = active ]'
ok "user units" "$(as systemctl --user is-active dbus.socket pipewire.socket | tr '\n' ' ')" "active active "
wait_for 80 'pgrep -u tester -f "glaze-(shell|session|compositor)|sway|labwc" >/dev/null'
note "desktop processes" "$(ps -u tester -o comm= | sort -u | tr '\n' ' ')"
ok "graphical session" "$(yes 'pgrep -u tester -f "glaze|sway|labwc"')" yes
sleep 12; echo SCREENSHOT; sleep 3
ok "D-Bus activation" "$(yes 'busctl call org.freedesktop.hostname1 /org/freedesktop/hostname1 org.freedesktop.DBus.Peer Ping')" yes
ok "timedatectl" "$(yes 'timedatectl show')" yes
ok "polkit knows the active session" "$(yes 'pkcheck --action-id org.freedesktop.NetworkManager.network-control --process $(pgrep -u tester -o glaze-session)')" yes
ok "user may not stop units" "$(as systemctl --no-ask-password stop cron 2>/dev/null; systemctl is-active cron)" active
ok "zram swap" "$(yes 'grep -q zram0 /proc/swaps')" yes
ok "timers are planned" "$(yes 'systemctl list-timers --no-legend | grep -q fstrim')" yes
ok "restart a service" "$(systemctl restart cron && systemctl is-active cron)" active
sleep 1; restarted=$(date +%s.%N)
ok "journald survives a restart" "$(systemctl restart systemd-journald && logger -t guest hello && sleep 1 && yes 'journalctl -q -b -t guest | grep hello')" yes
sleep 1.5
ok "a service from before the restart still logs" "$(yes '[ "$(journalctl -q -b -u chatty -S "@$restarted" | wc -l)" -ge 2 ]')" yes
ok "restarted service still logs" "$(yes 'systemctl restart cron; sleep 1; journalctl -q -b -u cron -n 3 | grep .')" yes
systemctl stop cups.path cups.service 2>/dev/null; systemctl start cups.socket
python3 -c 'import socket; socket.socket(socket.AF_UNIX).connect("/run/cups/cups.sock")'
wait_for 20 '[ "$(systemctl is-active cups.service)" = active ]'
ok "socket activation (cups)" "$(systemctl is-active cups.service)" active
note "processes of root" "$(ps -u root -o comm= | wc -l)"
note "memory used" "$(free -m | awk '/Mem/ { print $3 }') MB"
[ "$init" = dinit ] && note "translation" "$(python3 -c 'import json, collections; print(dict(collections.Counter(r["level"] for r in json.load(open("/run/taoci-dinit/report.json")))))')"
before=$(cat /sys/power/suspend_stats/success)
rtcwake -m no -s 6 >/dev/null 2>&1
systemctl suspend; wait_for 40 '[ "$(cat /sys/power/suspend_stats/success)" -gt "$before" ]'
ok "suspend and wake up" "$(cat /sys/power/suspend_stats/success)" "$((before + 1))"
sleep 2
ok "slept once" "$(($(cat /sys/power/suspend_stats/success) - before))" 1
ok "sleep service" "$(systemctl is-failed systemd-suspend.service)" inactive
ok "session after waking up" "$(loginctl show-session "$sid" -p State --value)" active
ok "the manager never restarted" "$(systemctl show -p NRestarts --value taoci-managerd 2>/dev/null)" 0
echo "== log"; dmesg | grep -i 'taoci-dinit\|unit-exec'; [ "$init" = dinit ] && journalctl -q -b --no-pager -o short-monotonic -t dinit
journalctl -q -b --no-pager -o cat -u taoci-managerd | tail -30
journalctl -q -b --no-pager -p err | tail -30
echo "CHECK note shutting down at: $(cut -d' ' -f1 /proc/uptime) s"
systemctl poweroff
