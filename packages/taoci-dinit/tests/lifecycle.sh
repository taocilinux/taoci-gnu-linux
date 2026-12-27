#!/bin/bash
# Service lifecycle tests with a real dinit, in a throwaway container. Needs Docker and the packages from build-deb.sh.
#   tests/lifecycle.sh DEB_DIR
# Inside, dinit is an ordinary process that manages the container, and every check goes through systemctl.
set -u
if [ "${1:-}" != --in-container ]; then
    debs=$(cd "${1:?usage: lifecycle.sh DEB_DIR}" && pwd)
    here=$(cd "$(dirname "$0")" && pwd)
    exec "${TAOCI_DOCKER:-docker}" run --rm --privileged --cgroupns=private --tmpfs /run -v "$debs":/debs:ro -v "$here":/tests:ro \
        "${TAOCI_BUILD_IMAGE:-debian:forky}" bash /tests/lifecycle.sh --in-container
fi
export DEBIAN_FRONTEND=noninteractive PATH=/usr/sbin:/usr/bin
R=/run/taoci-dinit U=/etc/systemd/system T=/var/lifecycle
apt-get install -y -qq --no-install-recommends /debs/*.deb systemd-sysv dbus >/tmp/apt.log 2>&1 ||
    { apt-get update -qq; apt-get install -y -qq --no-install-recommends /debs/*.deb systemd-sysv dbus >/tmp/apt.log 2>&1; } || { tail -20 /tmp/apt.log; exit 1; }
mkdir -p $T $U $R/state /run/systemd/system
fails=0 count=0
ok() { count=$((count + 1)); if [ "$2" = "$3" ]; then echo "ok   $1"; else fails=$((fails + 1)); echo "FAIL $1: wanted '$3', got '$2'"; fi; }
unit() { cat >"$U/$1"; }
is() { systemctl is-active "$1"; }
get() { systemctl show --value -p "$2" "$1"; }
until_is() { for _ in $(seq 100); do [ "$(is "$1")" = "$2" ] && break; sleep 0.05; done; is "$1"; }

unit simple.service <<X
[Service]
Environment=A=one "B=two words"
EnvironmentFile=-/nowhere
ExecStart=/bin/sh -c 'echo "\$0|\$1|\$2" >$T/simple; exec sleep 1000' \$A \${B} \$B
X
unit store.service <<X
[Service]
Type=notify
FileDescriptorStoreMax=4
ExecStart=/usr/bin/python3 $T/store.py
X
cat >$T/store.py <<'P'
import os, socket, time
names = os.environ.get("LISTEN_FDNAMES", "")
n = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
n.connect(os.environ["NOTIFY_SOCKET"])
if names:
    text = f"got {names} {os.read(3, 9).decode()} {'nonblocking' if not os.get_blocking(3) else 'blocking'}"
else:
    r, w = os.pipe()
    os.set_blocking(r, False)
    os.write(w, b"content")
    a, b = socket.socketpair()
    b.close()
    socket.send_fds(n, [b"FDSTORE=1\nFDNAME=closed"], [a.fileno()])
    for _ in range(2):      # journald sends its streams again and again, only one may be kept
        socket.send_fds(n, [b"FDSTORE=1\nFDNAME=mine"], [r])
    text = "stored"
n.send(f"READY=1\nSTATUS={text}".encode())
time.sleep(1000)
P
unit once.service <<X
[Service]
Type=oneshot
ExecStart=/bin/sh -c 'echo run >>$T/once'
X
unit needsonce.service <<X
[Unit]
Requires=once.service
After=once.service
[Service]
ExecStart=/bin/sleep 1000
X
unit fail.service <<X
[Unit]
OnFailure=rescueme.service
[Service]
Type=oneshot
ExecStart=/bin/false
X
unit rescueme.service <<X
[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/bin/touch $T/onfailure
X
unit order1.service <<X
[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/bin/sh -c 'sleep 0.3; echo 1 >>$T/order'
ExecStop=/bin/sh -c 'echo stop1 >>$T/order'
X
unit order2.service <<X
[Unit]
Requires=order1.service
After=order1.service
[Service]
ExecStart=/bin/sh -c 'echo 2 >>$T/order; exec sleep 1000'
ExecStopPost=/bin/sh -c 'echo stop2 >>$T/order'
X
unit needsbad.service <<X
[Unit]
Requires=fail.service
After=fail.service
[Service]
ExecStart=/bin/touch $T/needsbad
X
unit notify.service <<X
[Service]
Type=notify
NotifyAccess=all
ExecStart=/bin/bash -c 'sleep 0.3; touch $T/notified; systemd-notify --ready --status=hello; exec sleep 1000'
X
unit neverready.service <<X
[Service]
Type=notify
TimeoutStartSec=1
ExecStart=/bin/sleep 1000
X
unit forking.service <<X
[Service]
Type=forking
PIDFile=/run/forking.pid
ExecStart=/bin/sh -c 'sleep 1000 & echo \$! >/run/forking.pid'
X
unit user.service <<X
[Service]
Type=oneshot
User=nobody
SupplementaryGroups=audio
UMask=0027
NoNewPrivileges=yes
LimitNOFILE=4242
CapabilityBoundingSet=CAP_NET_BIND_SERVICE
AmbientCapabilities=CAP_NET_BIND_SERVICE
RuntimeDirectory=userd
RemainAfterExit=yes
ExecStart=/bin/sh -c 'id -un; id -Gn; umask; ulimit -n; grep CapEff /proc/self/status; grep NoNew /proc/self/status; echo \$RUNTIME_DIRECTORY; touch \$RUNTIME_DIRECTORY/x'
StandardOutput=file:$T/user
X
unit restart.service <<X
[Unit]
StartLimitBurst=3
StartLimitIntervalSec=60
[Service]
Restart=on-failure
RestartSec=50ms
ExecStart=/bin/sh -c 'echo x >>$T/restart; exit 7'
X
unit always.service <<X
[Service]
Restart=always
RestartSec=50ms
ExecStart=/bin/sleep 1000
X
unit prevent.service <<X
[Service]
Restart=always
RestartSec=50ms
RestartPreventExitStatus=9
ExecStart=/bin/sh -c 'echo x >>$T/prevent; exit 9'
X
unit stubborn.service <<X
[Service]
TimeoutStopSec=1
ExecStart=/bin/bash -c 'trap "" TERM; while :; do sleep 0.1; done'
X
unit cond.service <<X
[Unit]
ConditionPathExists=/nowhere
[Service]
ExecStart=/bin/touch $T/cond
X
unit phases.service <<X
[Service]
Type=oneshot
RemainAfterExit=yes
ExecStartPre=-/bin/false
ExecStartPre=/bin/sh -c 'echo pre >>$T/phases'
ExecStart=/bin/sh -c 'echo a >>$T/phases'
ExecStart=/bin/sh -c 'echo b >>$T/phases'
ExecStartPost=/bin/sh -c 'echo post >>$T/phases'
ExecStop=/bin/sh -c 'echo stop >>$T/phases'
ExecStopPost=/bin/sh -c 'echo \$SERVICE_RESULT >>$T/phases'
X
unit reload.service <<X
[Service]
ExecStart=/bin/sleep 1000
ExecReload=/bin/sh -c 'echo "\$MAINPID" >$T/reload'
X
unit echo.socket <<X
[Socket]
ListenStream=/run/echo.sock
SocketMode=0600
X
unit echo.service <<X
[Service]
ExecStart=/usr/bin/python3 -c 'import os,socket; s=socket.socket(fileno=3); s.setblocking(True); c,_=s.accept(); c.sendall((os.environ["LISTEN_FDS"]+" "+str(int(os.environ["LISTEN_PID"])==os.getpid())).encode()); c.close()'
X
unit each.socket <<X
[Socket]
ListenStream=/run/each.sock
Accept=yes
X
unit each@.service <<X
[Service]
StandardInput=socket
ExecStart=/bin/echo hi
StandardOutput=socket
X
unit sand.service <<X
[Service]
Type=oneshot
ProtectSystem=strict
PrivateTmp=yes
PrivateNetwork=yes
ReadWritePaths=$T/rw
RemainAfterExit=yes
ExecStart=/bin/sh -c 'touch /etc/no 2>/dev/null && echo etc; touch $T/rw/yes && echo rw; ls /tmp | wc -l; ls /sys/class/net >/dev/null; grep -c : /proc/net/dev'
StandardOutput=truncate:$T/rw/sand
X
unit refused.service <<X
[Service]
RootImage=/x.img
ExecStart=/bin/touch $T/refused
X
unit t@.service <<X
[Service]
ExecStart=/bin/sh -c 'echo %i >$T/inst; exec sleep 1000'
X
unit bind.service <<X
[Unit]
BindsTo=simple.service
After=simple.service
[Service]
ExecStart=/bin/sleep 1000
X
unit limited.service <<X
[Service]
MemoryMax=64M
TasksMax=20
ExecStart=/bin/sleep 1000
X
unit dog.service <<X
[Service]
Type=notify
NotifyAccess=all
WatchdogSec=1
ExecStart=/bin/bash -c 'systemd-notify --ready; exec sleep 1000'
X
unit tick.timer <<X
[Timer]
OnActiveSec=1
AccuracySec=1ms
X
unit tick.service <<X
[Service]
Type=oneshot
ExecStart=/bin/touch $T/tick
X
unit watch.path <<X
[Path]
PathExists=$T/trigger
X
unit watch.service <<X
[Service]
Type=oneshot
ExecStart=/bin/sh -c 'rm $T/trigger; touch $T/watched'
X
unit test.target <<X
[Unit]
Wants=dbus.service taoci-managerd.service
X
mkdir -p $T/rw
# a privileged container shares the host's kernel: nothing that loads modules, sets sysctls or talks to devices
for f in /usr/lib/systemd/system/{sysinit,local-fs,sockets,swap,timers,multi-user}.target.wants/*; do
    case ${f##*/} in systemd-journald*|systemd-tmpfiles-setup.service|dbus*) ;; *) ln -sf /dev/null "$U/${f##*/}" ;; esac
done
for f in systemd-udevd.service systemd-udev-trigger.service systemd-udevd-kernel.socket systemd-udevd-varlink.socket tmp.mount; do ln -sf /dev/null "$U/$f"; done
mkdir -p /sys/fs/cgroup/init.scope; for p in $(cat /sys/fs/cgroup/cgroup.procs); do echo "$p" >/sys/fs/cgroup/init.scope/cgroup.procs; done 2>/dev/null
for c in cpu memory pids io; do echo +$c >/sys/fs/cgroup/cgroup.subtree_control; done 2>/dev/null
: >$R/active; systemd-machine-id-setup >/dev/null 2>&1

/usr/lib/taoci-dinit/generate boot test.target || { echo "translation failed"; exit 1; }
sed -i '/multi-user/d' $R/bootset
dinit-check -d $R/services boot >/tmp/check.log 2>&1; ok "dinitcheck accepts every service" $? 0
[ $fails = 0 ] || tail -20 /tmp/check.log
dinit --container --quiet --log-file /tmp/dinit.log -p /run/dinitctl -d $R/services boot & init=$!
for _ in $(seq 100); do [ -e $R/booted ] && break; sleep 0.1; done
ok "boot finishes" "$([ -e $R/booted ] && echo yes)" yes

systemctl start simple; ok "simple is active" "$(is simple)" active
sleep 0.2; ok "environment and splitting" "$(cat $T/simple)" "one|two words|two"
pid=$(get simple MainPID); ok "main PID runs" "$(cat /proc/$pid/comm)" sleep
ok "in its own control group" "$(cut -d: -f3 /proc/$pid/cgroup)" /system.slice/simple.service
systemctl start bind; ok "BindsTo starts" "$(is bind)" active
systemctl stop simple; ok "stop" "$(is simple)" inactive; ok "process is gone" "$([ -d /proc/$pid ] && echo there)" ""
ok "BindsTo stops with it" "$(until_is bind inactive)" inactive

systemctl start store; ok "fd store" "$(get store StatusText)" stored
systemctl restart store; ok "fd store survives a restart" "$(get store StatusText)" "got mine content nonblocking"; systemctl stop store
systemctl start needsonce; sleep 0.5; ok "a required oneshot runs once" "$(grep -c run $T/once)" 1; systemctl stop needsonce
systemctl start fail 2>/dev/null; ok "failure is reported" $? 1; ok "failed state" "$(is fail)" failed
until_is rescueme active >/dev/null; ok "OnFailure" "$([ -e $T/onfailure ] && echo yes)" yes
[ -e $T/onfailure ] || { dinitctl --socket-path /run/dinitctl status rescueme; cat /run/taoci-dinit/state/{fail,rescueme}.service; ls -la --time-sync $T 2>/dev/null || ls -la --full-time $T; date; }
systemctl reset-failed fail; ok "reset-failed" "$(is fail)" inactive
systemctl start needsbad 2>/dev/null; ok "Requires of a failing unit fails" $? 1; ok "and it never ran" "$([ -e $T/needsbad ] && echo ran)" ""

systemctl start order2; sleep 0.2; ok "After waits for a oneshot" "$(tr '\n' ' ' <$T/order)" "1 2 "
systemctl stop order1; ok "stopping a requirement stops both in order" "$(tr '\n' ' ' <$T/order)" "1 2 stop2 stop1 "

systemctl start notify; ok "notify waits for READY" "$([ -e $T/notified ] && echo yes)" yes; ok "status text" "$(get notify StatusText)" hello
s=$SECONDS; systemctl start neverready 2>/dev/null; ok "start timeout fails" $? 1; ok "start timeout result" "$(get neverready Result)" timeout; ok "in time" "$((SECONDS - s < 5))" 1
systemctl start forking; ok "forking finds the PID" "$(get forking MainPID)" "$(cat /run/forking.pid)"; systemctl stop forking; ok "forking stops" "$(is forking)" inactive

systemctl start user
ok "user, groups, umask, limit, caps" "$(tr '\n' '|' <$T/user)" "nobody|nogroup audio|0027|4242|CapEff:	0000000000000400|NoNewPrivs:	1|/run/userd|"
ok "RuntimeDirectory belongs to the user" "$(stat -c %U /run/userd)" nobody
systemctl stop user; ok "RuntimeDirectory is removed" "$([ -e /run/userd ] && echo there)" ""

systemctl start restart 2>/dev/null; ok "restart limit" "$(until_is restart failed)" failed; ok "three attempts" "$(wc -l <$T/restart)" 3; ok "limit result" "$(get restart Result)" start-limit-hit
systemctl start always; a=$(get always MainPID); kill -9 "$a"; for _ in $(seq 40); do b=$(get always MainPID); [ "$b" != "$a" ] && [ "$b" != 0 ] && break; sleep 0.05; done
ok "Restart=always comes back" "$([ "$b" != "$a" ] && is always)" active; systemctl stop always; sleep 0.3; ok "but not after stop" "$(is always)" inactive
systemctl start prevent 2>/dev/null; until_is prevent failed >/dev/null; sleep 0.3; ok "RestartPreventExitStatus" "$(wc -l <$T/prevent)" 1
systemctl start stubborn; sleep 0.2; systemctl stop stubborn; ok "SIGKILL after TimeoutStopSec" "$(is stubborn)" inactive

systemctl start cond; ok "a failed condition is no error" $? 0; ok "condition skips" "$([ -e $T/cond ] && echo ran)$(get cond ConditionResult)" no
systemctl start phases; systemctl stop phases; ok "phases in order" "$(tr '\n' ' ' <$T/phases)" "pre a b post stop success "
systemctl start reload; systemctl reload reload; ok "ExecReload with MAINPID" "$(cat $T/reload)" "$(get reload MainPID)"
systemctl reload simple 2>/dev/null; ok "reload of an inactive unit fails" $? 1

systemctl start echo.socket; ok "service waits for a client" "$(is echo.service)" inactive; ok "SocketMode" "$(stat -c %a /run/echo.sock)" 600
ok "socket activation" "$(python3 -c 'import socket; s=socket.socket(socket.AF_UNIX); s.settimeout(5); s.connect("/run/echo.sock"); print(s.recv(99).decode())')" "1 True"
sleep 2.2; ok "and once more" "$(python3 -c 'import socket; s=socket.socket(socket.AF_UNIX); s.settimeout(5); s.connect("/run/echo.sock"); print(s.recv(99).decode())')" "1 True"
systemctl start each.socket; for i in 1 2; do ok "Accept=yes connection $i" "$(python3 -c 'import socket; s=socket.socket(socket.AF_UNIX); s.settimeout(5); s.connect("/run/each.sock"); print(s.recv(99).decode().strip())')" hi; done

systemctl start sand || journalctl -q --no-pager -n 5 -u sand; ok "sandbox" "$(tr '\n' ' ' <$T/rw/sand)" "rw 0 1 "
systemctl start refused 2>/tmp/err; ok "a refused unit fails" $? 1; ok "says why" "$(grep -c RootImage /tmp/err)" 1; ok "and never runs" "$([ -e $T/refused ] && echo ran)" ""
systemctl start t@abc; sleep 0.2; ok "new template instance" "$(cat $T/inst)" abc
systemctl start limited; ok "MemoryMax and TasksMax" "$(cat /sys/fs/cgroup/system.slice/limited.service/{memory,pids}.max | tr '\n' ' ')" "67108864 20 "
systemctl start dog; until_is dog failed >/dev/null; ok "watchdog" "$(get dog Result)" watchdog

ok "manager is on the bus" "$(is taoci-managerd)" active
systemctl start tick.timer; for _ in $(seq 60); do [ -e $T/tick ] && break; sleep 0.1; done; ok "timer" "$([ -e $T/tick ] && echo yes)" yes
systemctl start watch.path; sleep 1.2; touch $T/trigger; for _ in $(seq 60); do [ -e $T/watched ] && break; sleep 0.1; done; ok "path unit" "$([ -e $T/watched ] && echo yes)" yes
ok "StartUnit over D-Bus" "$(busctl call org.freedesktop.systemd1 /org/freedesktop/systemd1 org.freedesktop.systemd1.Manager StartUnit ss simple.service replace | cut -c1-2)" "o "
ok "and it runs" "$(until_is simple active)" active
ok "ActiveState over D-Bus" "$(busctl get-property org.freedesktop.systemd1 /org/freedesktop/systemd1/unit/simple_2eservice org.freedesktop.systemd1.Unit ActiveState)" 's "active"'
ok "systemd-run --scope" "$(timeout 10 systemd-run --scope -q --unit=sc cat /proc/self/cgroup | cut -d: -f3)" /system.slice/sc.scope
timeout 10 systemd-run -q --unit=tr /bin/touch $T/transient; sleep 0.5; ok "systemd-run service" "$([ -e $T/transient ] && echo yes)" yes

unit late.service <<X
[Service]
ExecStart=/bin/sleep 1000
[Install]
WantedBy=test.target
X
systemctl enable --now late 2>/dev/null; ok "enable --now of a new unit" "$(is late) $(systemctl is-enabled late)" "active enabled"
printf '[Service]\nEnvironment=X=1\n' | { mkdir -p $U/late.service.d; cat >$U/late.service.d/x.conf; }; systemctl daemon-reload; systemctl restart late
ok "daemon-reload picks up a drop-in" "$(tr '\0' '\n' </proc/$(get late MainPID)/environ | grep -c '^X=1')" 1
systemctl disable --now late 2>/dev/null; ok "disable --now" "$(is late)" inactive
systemctl isolate rescue.target 2>/dev/null; ok "isolate says no" $? 1

echo reboot >$R/shutting-down; dinitctl -p /run/dinitctl shutdown >/dev/null 2>&1 || kill -TERM $init
for _ in $(seq 200); do kill -0 $init 2>/dev/null || break; sleep 0.1; done
ok "dinit stops everything and exits" "$(kill -0 $init 2>/dev/null && echo alive)" ""
ok "nothing is left in system.slice" "$(find /sys/fs/cgroup/system.slice -name cgroup.procs -exec cat {} + 2>/dev/null | wc -l)" 0
for p in $(find /sys/fs/cgroup/system.slice -name cgroup.procs -exec cat {} + 2>/dev/null); do echo "left: $(cat /proc/$p/cgroup) $(tr '\0' ' ' </proc/$p/cmdline)"; done
echo; echo "$count checks, $fails failed"
[ $fails = 0 ] || tail -30 /tmp/dinit.log
exit $((fails > 0))
