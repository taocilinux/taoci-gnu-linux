"""Start, stop and look at translated units through dinitctl. Shared by systemctl and taoci-managerd."""
import fcntl
import json
import os
import re
import signal
import subprocess
import time

from .unitfile import SUFFIXES, is_template

RUN = "/run/taoci-dinit"
LIB = "/usr/lib/taoci-dinit"
REAL_SYSTEMCTL = "/usr/bin/systemctl.systemd"
CGROUP = "/sys/fs/cgroup"
REQ = 3


class ControlError(Exception):
    def __init__(self, text, code=1):
        super().__init__(text)
        self.code = code


def full_name(name):
    if name.startswith("/dev/") or (name.startswith("/") and "." not in os.path.basename(name)):
        from .unitfile import escape_path
        return escape_path(name) + (".device" if name.startswith("/dev/") else ".mount")
    name = os.path.basename(name) if name.startswith("/") else name
    return name if name.rpartition(".")[2] in (*SUFFIXES, "slice", "scope") else name + ".service"


def dinitctl(*args, timeout=None):
    r = subprocess.run(["/usr/bin/dinitctl", "--socket-path", "/run/dinitctl", *args], capture_output=True, text=True, timeout=timeout)
    return r.returncode, (r.stdout + r.stderr).strip()


def read(path, default=""):
    try:
        with open(path, errors="surrogateescape") as f:
            return f.read()
    except OSError:
        return default


class Units:
    """The translated graph, read again whenever it changed."""

    def __init__(self):
        self.stamp = None
        self.units, self.alias = {}, {}
        self.load()

    def load(self):
        path = f"{RUN}/graph.json"
        try:
            st = os.stat(path)
        except OSError:
            raise ControlError("The unit translation is missing, run 'systemctl daemon-reload'") from None
        if (st.st_ino, st.st_mtime_ns) == self.stamp:
            return
        with open(path) as f:
            self.units = json.load(f)
        self.stamp = (st.st_ino, st.st_mtime_ns)
        self.alias = {n: k for k, u in self.units.items() for n in u["names"]}

    def resolve(self, name, create=False):
        """Main name of a unit, or None. create: translate a template instance that was never asked for before."""
        self.load()
        name = full_name(name)
        if name in self.units:
            return name
        if name in self.alias:
            return self.alias[name]
        if create and "@" in name and not is_template(name) and os.geteuid() == 0:
            template = re.sub(r"@.*(\.\w+)$", r"@\1", name)
            if self.find_file(name) or self.find_file(template):
                with open(f"{RUN}/instances", "a") as f:
                    f.write(name + "\n")
                self.generate("units")
                self.load()
                return self.alias.get(name, name if name in self.units else None)
        return None

    @staticmethod
    def find_file(name):
        for d in ("etc/systemd/system", "run/systemd/system", "run/systemd/generator", "usr/local/lib/systemd/system", "usr/lib/systemd/system"):
            if os.path.lexists(f"/{d}/{name}"):
                return f"/{d}/{name}"
        return None

    def need(self, name):
        found = self.resolve(name, create=True)
        if found is None:
            name = full_name(name)
            path = self.find_file(name)
            if path and os.path.realpath(path) == "/dev/null":
                raise ControlError(f"Unit {name} is masked.", 1)
            raise ControlError(f"Unit {name} not found.", 5)
        return found

    # ---- state

    def state(self, name):
        s = {"ActiveState": "inactive", "SubState": "dead", "Result": "success", "MainPID": "0", "ExecMainStatus": "0", "ConditionResult": "yes",
             "NRestarts": "0", "ControlGroup": "", "InvocationID": "", "StatusText": "", "ExecMainCode": "0"}
        if name.endswith((".scope", ".slice")):
            path = self.cgroup_of(name)
            if path is not None and os.path.isdir(CGROUP + path):
                s.update(ActiveState="active", SubState="running" if name.endswith("scope") else "active", ControlGroup=path)
            return s
        for line in read(f"{RUN}/state/{name}").splitlines():
            k, _, v = line.partition("=")
            s[k] = v
        # a supervisor that is gone cannot have told us
        pid = s.get("SupervisorPID", "0")
        if pid != "0" and s["ActiveState"] not in ("inactive", "failed") and not os.path.isdir(f"/proc/{pid}"):
            s.update(ActiveState="failed", SubState="failed", Result="signal", MainPID="0")
        return s

    @staticmethod
    def cgroup_of(name):
        from .translate import slice_path
        if name.endswith(".slice"):
            return "/" + slice_path(name)
        rec = read(f"{RUN}/scopes/{name}").strip()
        return rec or None

    def active(self, name):
        return self.state(name)["ActiveState"] in ("active", "reloading")

    # ---- relations

    def dependents(self, name):
        """Active units that systemd stops together with this one: Requires=, BindsTo= and PartOf=, all the way up."""
        out, queue = [], [name]
        while queue:
            n = queue.pop()
            for other, u in self.units.items():
                if other != name and other not in out and (u["edges"].get(n, 0) >= REQ or n in u["part_of"]) and self.active(other):
                    out.append(other)
                    queue.append(other)
        return out

    def missing_dependency(self, name):
        """The first unit in the way of a failed start, for the message."""
        for o, s in self.units[name]["edges"].items():
            if s >= REQ and o in self.units and not self.active(o) and self.units[o]["persistent"]:
                return o
        return None

    # ---- jobs

    def start(self, name, wait=True):
        u = self.units[name]
        code, text = dinitctl(*([] if wait else ["--no-wait"]), "start", u["dinit"])
        st = self.state(name)
        if wait and code and st["ActiveState"] != "active":
            if u["refused"]:
                raise ControlError(f"{name} cannot run under dinit: {u['refused']}\nSee 'unit2dinit --check {name}'.")
            dep = self.missing_dependency(name) if st["ActiveState"] != "failed" else None
            if dep:
                raise ControlError(f"A dependency job for {name} failed: {dep}. See 'journalctl -u {dep}' for details.")
            raise ControlError(f"Job for {name} failed, result '{st['Result']}'. See 'systemctl status {name}' and 'journalctl -xeu {name}'."
                               + (f"\n{text}" if st["ActiveState"] != "failed" else ""))
        # a oneshot without RemainAfterExit= has run and is inactive again, which is a success
        if wait and st["ActiveState"] == "failed":
            raise ControlError(f"Job for {name} failed, result '{st['Result']}'. See 'systemctl status {name}' and 'journalctl -xeu {name}'.")

    def stop(self, name, wait=True):
        flags = [] if wait else ["--no-wait"]
        for other in reversed(self.dependents(name)):
            dinitctl(*flags, "stop", "--force", "--ignore-unstarted", self.units[other]["dinit"])
        code, text = dinitctl(*flags, "stop", "--force", "--ignore-unstarted", self.units[name]["dinit"])
        if code and self.active(name):
            raise ControlError(f"Job for {name} failed: {text}")

    def restart(self, name, wait=True):
        again = [o for o in self.dependents(name)]
        self.stop(name)
        self.start(name, wait)
        for o in reversed(again):
            self.start(o, wait)

    def reload(self, name):
        u, st = self.units[name], self.state(name)
        if st["ActiveState"] != "active":
            raise ControlError(f"{name} is not active, cannot reload.")
        plan = read(f"{RUN}/plans/{name}")
        if not re.search(r"^exec reload |^type notify-reload$", plan, re.M):
            raise ControlError(f"Failed to reload {name}: Job type reload is not applicable for unit {name}.")
        before = st.get("StateChangeTimestamp")
        pid = int(st.get("SupervisorPID") or 0)
        if not pid:
            raise ControlError(f"{name} has no supervisor to reload it.")
        os.kill(pid, 1)
        # the supervisor goes through 'reloading' and back; both leave a new time stamp
        end = time.monotonic() + 90
        while time.monotonic() < end:
            st = self.state(name)
            if st.get("StateChangeTimestamp") != before and st["ActiveState"] != "reloading":
                break
            time.sleep(0.02)
        if u and st["ActiveState"] != "active":
            raise ControlError(f"Job for {name} failed.")

    def can_reload(self, name):
        return bool(re.search(r"^exec reload |^type notify-reload$", read(f"{RUN}/plans/{name}"), re.M))

    def pids(self, name):
        path = self.state(name)["ControlGroup"]
        out = []
        for base, _, files in os.walk(CGROUP + path) if path else ():
            out += [int(p) for p in read(f"{base}/cgroup.procs").split()]
        return out

    # ---- daemon-reload

    def generate(self, mode):
        r = subprocess.run([f"{LIB}/generate", mode], stderr=subprocess.PIPE, text=True)
        if r.returncode:
            raise ControlError(f"Translating the units failed: {r.stderr.strip()}")

    def daemon_reload(self):
        """Translate everything again and tell dinit about the services it has loaded. Running services keep running."""
        before = {f: read(f"{RUN}/services/{f}") for f in os.listdir(f"{RUN}/services")}
        self.generate("reload")
        self.load()
        _, listing = dinitctl("list")
        loaded = {line.split("] ", 1)[1].split(" (")[0].strip() for line in listing.splitlines() if "] " in line}
        waiting = []
        for f in sorted(loaded):
            text = read(f"{RUN}/services/{f}")
            if text and text != before.get(f, text) and f != "boot" and not os.path.exists(f"/etc/dinit.d/{f}"):
                if dinitctl("reload", f)[0]:
                    waiting.append(f)
        with open(f"{RUN}/pending", "w") as f:     # dinit takes some changes only once the service has stopped
            f.write("".join(w + "\n" for w in waiting))
        with lock("reload-marker"):
            open(f"{RUN}/reloaded", "w").close()    # taoci-managerd watches this one for timers and paths
        return waiting


class lock:
    def __init__(self, name):
        self.path = f"{RUN}/{name}.lock"

    def __enter__(self):
        self.f = open(self.path, "w")
        fcntl.flock(self.f, fcntl.LOCK_EX)

    def __exit__(self, *_):
        self.f.close()


def shutdown(how, force=0):
    """how: poweroff, reboot, halt, kexec. Stops the sessions first and then hands over to dinit."""
    units = Units()
    with open(f"{RUN}/shutting-down", "w") as f:
        f.write(how + "\n")
    if force > 1:
        import ctypes
        os.sync()
        ctypes.CDLL(None).reboot({"poweroff": 0x4321FEDC, "reboot": 0x01234567, "halt": 0xCDEF0123, "kexec": 0x45584543}[how] - (1 << 32 if how == "halt" else 0))
        raise ControlError("reboot(2) returned")
    # what the target would have pulled in, plymouth's splash above all
    for unit in (f"plymouth-{how}.service",):
        if unit in units.units:
            dinitctl("--no-wait", "start", units.units[unit]["dinit"])
    # sessions are scopes, which dinit does not know: end them before the services they use
    scopes = []
    for base, dirs, _ in os.walk(f"{CGROUP}/user.slice"):
        for d in [d for d in dirs if d.endswith(".scope")]:
            scopes.append(f"{base}/{d}")
    # leave the session or the service this was called from before it is ended
    try:
        with open(f"{CGROUP}/init.scope/cgroup.procs", "w") as f:
            f.write(str(os.getpid()))
    except OSError:
        pass
    signal.signal(signal.SIGHUP, signal.SIG_IGN)
    signal.signal(signal.SIGTERM, signal.SIG_IGN)
    for sig in ("15", "1"):
        for s in scopes:
            for pid in read(f"{s}/cgroup.procs").split():
                try:
                    os.kill(int(pid), int(sig))
                except OSError:
                    pass
    end = time.monotonic() + 10
    while time.monotonic() < end and any(read(f"{s}/cgroup.procs").strip() for s in scopes):
        time.sleep(0.05)
    for s in scopes:
        try:
            with open(f"{s}/cgroup.kill", "w") as f:
                f.write("1")
        except OSError:
            pass
    os.execv("/usr/sbin/dinit-shutdown", ["dinit-shutdown", {"poweroff": "-p", "reboot": "-r", "halt": "-h", "kexec": "-k"}[how]])
