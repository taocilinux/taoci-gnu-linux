"""Turn systemd units into dinit services.

Every unit becomes two files: a dinit service description, which carries the dependencies and the ordering, and a plan
for unit-exec, which carries everything dinit has no setting for (see src/unit-exec.c for the format). Whatever cannot
be carried over ends up in the report."""
import json
import os
import re
import shutil

from . import directives as d
from .unitfile import (SUFFIXES, Specifiers, Unit, UnitError, UnitStore, escape_path, is_template, parse_bool, parse_span,
                       split_instance, split_words, suffix, unescape)

RUNNER = "/usr/lib/taoci-dinit/unit-exec"
NOTIFY = "taoci-notify"
OVERLAY = "usr/lib/taoci-dinit/units"       # replacements and drop-ins for units that only make sense under systemd

# dinit runs the shutdown itself and the initramfs is done when it starts. Nothing is ordered against these.
OUTSIDE = {f"{n}.target" for n in (
    "shutdown umount final reboot poweroff halt kexec soft-reboot exit initrd initrd-fs initrd-root-fs initrd-root-device "
    "initrd-switch-root initrd-usr-fs system-install factory-reset").split()} | {
    f"systemd-{n}.service" for n in "reboot poweroff halt kexec soft-reboot exit".split()} | {
    "initrd-switch-root.service", "initrd-cleanup.service", "initrd-parse-etc.service", "initrd-udevadm-cleanup-db.service"}

HARD, REQ, WANT, ORDER, WEAK = 4, 3, 2, 1, 0     # strength of an edge; the weakest goes first when a cycle is cut
LEVELS = ("refused", "degraded", "hardening", "note")


def dinit_name(unit):
    """foo.service is 'foo'. dinit keeps '@' for its own service arguments, so an instance reads getty.at.tty1."""
    stem = unit.removesuffix(".service")
    return stem.replace("@", ".at.").replace("\\x", "_x").replace("\\", "_").replace(":", "_c_")


def slice_path(name):
    """user-1000.slice is user.slice/user-1000.slice."""
    if name == "-.slice":
        return ""
    parts = name.removesuffix(".slice").split("-")
    return "/".join("-".join(parts[:i]) + ".slice" for i in range(1, len(parts) + 1))


def quote(text):
    return text.replace("\\", "\\\\").replace("\n", "\\n")


class Node:
    """The translation of one unit."""

    def __init__(self, unit, kind):
        self.unit, self.name, self.kind = unit, unit.name, kind
        self.edges = {}         # unit name: strength, this unit starts after those
        self.unordered = set()  # edges whose order the unit did not ask for
        self.pulls = set()      # started together with this unit, without waiting
        self.conflicts, self.requisite, self.part_of = set(), set(), set()
        self.on_failure, self.on_success = [], []
        self.plan = []
        self.persistent = False     # a dinit 'scripted' service: started once it has run
        self.refused = None
        self.meta = {}

    def edge(self, other, strength):
        if other != self.name:
            self.edges[other] = max(strength, self.edges.get(other, -1))

    def add(self, key, *values):
        self.plan.append(" ".join([key, *(quote(str(v)) for v in values)]))


class Translator:
    def __init__(self, root="/", out=None, extra_path=(), store=None):
        self.root = root.rstrip("/")
        self.out = out
        from .unitfile import SYSTEM_PATH
        self.dropped = set()    # lost a conflict in the boot transaction
        self.store = store or UnitStore(root, (*extra_path, OVERLAY, *SYSTEM_PATH))
        self.nodes = {}
        self.report = []        # dicts: unit, level, what, why, where
        self.defaults = self._manager_config()
        self.sockets_for = {}
        self.mounts = []

    # ---- report

    def note(self, unit, level, what, why, where=""):
        entry = {"unit": unit, "level": level, "what": what, "why": why, "where": where}
        if entry not in self.report:
            self.report.append(entry)

    def _manager_config(self):
        conf = {}
        files = [f"{self.root}/etc/systemd/system.conf"]
        found = {}
        for base in ("usr/lib", "usr/local/lib", "run", "etc"):
            dirname = f"{self.root}/{base}/systemd/system.conf.d"
            if os.path.isdir(dirname):
                found.update({f: f"{dirname}/{f}" for f in os.listdir(dirname) if f.endswith(".conf")})
        for path in files + [found[f] for f in sorted(found)]:
            try:
                from .unitfile import parse_file
                conf.update({k: v for s, k, v, _ in parse_file(path) if s == "Manager"})
            except (OSError, UnitError):
                pass
        return conf

    def default_span(self, key, fallback):
        try:
            return parse_span(self.defaults[key]) if key in self.defaults else fallback
        except UnitError:
            return fallback

    # ---- building the graph

    def collect(self, names):
        """Translate the named units and everything they refer to."""
        queue = list(names)
        while queue:
            name = queue.pop()
            node = self.node(name)
            if node is None:
                continue
            for other in (*node.edges, *node.pulls, *node.conflicts, *node.on_failure, *node.on_success):
                if other not in self.nodes:
                    queue.append(other)

    def node(self, name):
        """The node of a unit under its main name, or None when there is nothing to run."""
        if name in self.nodes:
            return self.nodes[name]
        if name in OUTSIDE or suffix(name) in ("slice", "scope") or suffix(name) not in SUFFIXES:
            return None
        try:
            unit = self.store.load(name)
        except (UnitError, OSError) as e:
            unit = Unit(name)
            node = self.nodes[name] = Node(unit, "refused")
            self.refuse(node, "unit file", str(e))
            return node
        if unit is None or unit.masked:
            unit = self._synthetic(name) if unit is None else unit
            if unit is None or unit.masked:
                self.nodes[name] = None
                return None
        if unit.name != name:
            self.nodes[name] = self.node(unit.name)
            return self.nodes[name]
        node = self.nodes[name] = Node(unit, unit.type)
        try:
            self._translate(node)
        except (UnitError, ValueError) as e:
            self.refuse(node, "unit file", str(e))
        return node

    def _synthetic(self, name):
        if suffix(name) == "device":
            unit = Unit(name)
            unit.synthetic = True
            return unit
        return None

    def refuse(self, node, what, why, where=""):
        node.refused = node.refused or f"{what}: {why}"
        self.note(node.name, "refused", what, why, where)

    def _translate(self, node):
        unit = node.unit
        node.sp = Specifiers(unit, self.root)
        self._classify(node)
        node.add("unit", unit.name)
        node.add("desc", self._text(node, unit.last("Unit", "Description", unit.name)))
        getattr(self, "_" + unit.type)(node)
        self._unit_section(node)
        if node.refused:
            node.edges = {o: s for o, s in node.edges.items() if s < REQ}

    def _text(self, node, text):
        try:
            return node.sp(text)
        except UnitError:
            return text

    def _classify(self, node):
        why = {
            "refused": "not supported, and leaving it out would change what the service does",
            "hardening": "this protection is not applied", "degraded": "left out", "unknown": "unknown directive, left out",
            "note": "systemctl does not refuse it",
        }
        off = {"no", "false", "0", "off", ""}
        for s, k, v, where in node.unit.items:
            kind = d.classify(s, k)
            if kind in ("handled", "ignored"):
                continue
            if v.lower() in off:
                continue        # switched off, so nothing is lost
            if kind == "refused":
                self.refuse(node, f"{k}={v}", why[kind], where)
            else:
                self.note(node.name, "degraded" if kind == "unknown" else kind, f"{k}={v}", why[kind], where)

    def expand_list(self, node, section, key):
        out = []
        for v in node.unit.raw(section, key):
            out += [node.sp(w) for w in split_words(v)]
        return out

    def _names(self, node, key):
        out = []
        for n in self.expand_list(node, "Unit", key):
            if suffix(n) not in SUFFIXES:
                self.note(node.name, "degraded", f"{key}={n}", "not a unit name, left out", node.unit.where("Unit", key))
                continue
            out.append(self.main_name(n))
        return out

    def main_name(self, name):
        try:
            return self.store.resolve(name)[0]
        except UnitError:
            return name

    def _need(self, node, name, strength, ordered, key):
        """One Requires/Wants/BindsTo edge."""
        if name in OUTSIDE or suffix(name) in ("slice", "scope"):
            return
        other = self.node(name)
        if other is None:
            if strength >= REQ:
                self.refuse(node, f"{key}={name}", "the required unit is missing or masked", node.unit.where("Unit", key))
            return
        name = other.name
        if ordered or strength == HARD:
            node.edge(name, strength)
            if not ordered:
                node.unordered.add(name)        # dinit can only bind with an order, so this one may go if it is in the way
        else:
            node.pulls.add(name)

    def _unit_section(self, node):
        u = node.unit
        after = {n for n in self._names(node, "After") if n not in OUTSIDE}
        before = {n for n in self._names(node, "Before") if n not in OUTSIDE}
        after |= getattr(node, "after", set())
        before |= getattr(node, "before", set())
        requires = set(self._names(node, "Requires")) | set(u.links["requires"]) | getattr(node, "requires", set())
        wants = set(self._names(node, "Wants")) | set(u.links["wants"]) | getattr(node, "wants", set())
        binds = set(self._names(node, "BindsTo")) | getattr(node, "binds", set())
        node.weak_after = getattr(node, "weak_after", set())
        default = u.flag("Unit", "DefaultDependencies", True) and u.type != "device"
        node.default = default
        if default and u.type in ("service", "socket", "timer", "path"):
            requires.add("sysinit.target")
            after |= {"sysinit.target"} | ({"basic.target"} if u.type == "service" else set())
        if default and u.type in ("socket", "timer", "path"):
            before.add(u.type + "s.target")
        for key, strength in (("RequiresMountsFor", REQ), ("WantsMountsFor", WANT)):
            for path in self.expand_list(node, "Unit", key) + (getattr(node, "mounts_for", []) if strength == REQ else []):
                for m in self.mounts_below(path):
                    if m != u.name:
                        after.add(m)
                        (requires if strength == REQ else wants).add(m)
        after = {self.main_name(n) for n in after}
        node.before = {self.main_name(n) for n in before} - {u.name}
        for names, strength, key in ((binds, HARD, "BindsTo"), (requires, REQ, "Requires"), (wants, WANT, "Wants")):
            for n in sorted(names):
                n = self.main_name(n)
                ordered = n in after or (u.type == "target" and default and self._target_orders(node, n))
                self._need(node, n, strength, ordered, key)
        for n in after:
            other = self.node(n)
            if other is not None and other.name not in node.edges:
                node.edge(other.name, ORDER)
        for n in node.weak_after:
            other = self.node(self.main_name(n))
            if other is not None and other.name not in node.edges:
                node.edge(other.name, WEAK)
        for n in self._names(node, "Requisite"):
            node.requisite.add(n)
            if self.node(n) is None:
                self.refuse(node, f"Requisite={n}", "the unit is missing or masked", u.where("Unit", "Requisite"))
        node.conflicts = {n for n in self._names(node, "Conflicts") if n not in OUTSIDE and self.store.resolve(n)[1]}
        node.part_of = set(self._names(node, "PartOf"))
        node.on_failure = self._names(node, "OnFailure")
        node.on_success = self._names(node, "OnSuccess")
        node.meta["stop_unneeded"] = u.flag("Unit", "StopWhenUnneeded")
        for s, k, v, where in u.items:
            if s == "Unit" and k.startswith(("Condition", "Assert")):
                self._condition(node, k, v)

    def _target_orders(self, node, other):
        """Targets start after what they pull in, unless the other side says otherwise."""
        o = self.node(other)
        if o is None:
            return False
        ob = getattr(o, "before", set())
        if node.name in o.edges or node.name in o.pulls and node.name in ob:
            return False
        after_us = {self.main_name(n) for n in split_words(" ".join(o.unit.raw("Unit", "After")))}
        return o.unit.flag("Unit", "DefaultDependencies", True) and node.name not in after_us

    def _condition(self, node, key, value):
        if value == "":
            node.plan = [p for p in node.plan if not p.startswith("cond ")] if key.startswith("Condition") else node.plan
            return
        kind = "assert" if key.startswith("Assert") else "cond"
        name = key.removeprefix("Condition").removeprefix("Assert")
        trigger = value.startswith("|")
        value = value[1:].strip() if trigger else value
        negate = value.startswith("!")
        value = value[1:].strip() if negate else value
        node.add(kind, int(trigger), int(negate), name, node.sp(value))

    def mounts_below(self, path):
        """Mount units needed to reach a path."""
        path = "/" + path.strip("/")
        if not self.mounts:
            for n in self.store.names():
                if suffix(n) == "mount" and not is_template(n):
                    where = "/" + unescape(n.removesuffix(".mount")).strip("/")
                    self.mounts.append((where, n))
            self.mounts.append((None, None))
        return [n for w, n in self.mounts if w and w != "/" and (path == w or path.startswith(w + "/"))]

    # ---- unit types

    def _target(self, node):
        node.persistent = True

    def _device(self, node):
        node.persistent = True
        node.add("kind", "device")
        node.add("what", "/" + unescape(node.name.removesuffix(".device")))
        node.add("tstart", self._usec(self.default_span("DefaultDeviceTimeoutSec", 90 * 10**6)))
        node.after = {"systemd-udevd.service", "systemd-udev-trigger.service"}

    def _slice(self, node):
        pass

    _scope = _slice

    def _automount(self, node):
        """No autofs: mount right away instead of on first access, which needs the .mount unit to exist."""
        node.persistent = True
        mount = node.name.removesuffix(".automount") + ".mount"
        self.note(node.name, "degraded", "automount", f"mounted at boot through {mount}, not on first access", node.unit.path)
        node.wants = {mount}

    def _notify_unit(self, node, section):
        """Timers and paths are watched by taoci-managerd; the dinit service only switches them on and off."""
        u = node.unit
        node.persistent = True
        node.add("kind", "watch")
        target = u.last(section, "Unit")
        target = node.sp(target) if target else node.name.rsplit(".", 1)[0] + ".service"
        node.meta["triggers"] = self.main_name(target)
        other = self.node(node.meta["triggers"])
        if other is None:
            self.refuse(node, f"Unit={target}", "the unit to start is missing or masked", u.path)
        node.before = {node.meta["triggers"]}

    def _timer(self, node):
        u = node.unit
        self._notify_unit(node, "Timer")
        timer = {"persistent": u.flag("Timer", "Persistent"), "random": u.span("Timer", "RandomizedDelaySec", 0) or 0, "calendar": []}
        reset = False
        spans = []
        for s, k, v, _ in u.items:
            if s != "Timer" or not k.startswith("On"):
                continue
            if v == "":         # an empty assignment resets every timer setting
                spans, timer["calendar"], reset = [], [], True
            elif k == "OnCalendar":
                timer["calendar"].append(node.sp(v))
            elif k in d.TIMER:
                spans.append((k, parse_span(node.sp(v))))
        timer["spans"] = spans
        if not spans and not timer["calendar"] and not reset:
            self.refuse(node, "[Timer]", "no trigger", u.path)
        node.meta["timer"] = timer
        if timer["calendar"]:
            node.after = {"time-set.target", "time-sync.target"}

    def _path(self, node):
        u = node.unit
        self._notify_unit(node, "Path")
        watch = []
        for s, k, v, _ in u.items:
            if s == "Path" and k in ("PathExists", "PathExistsGlob", "PathChanged", "PathModified", "DirectoryNotEmpty"):
                watch = watch + [(k, node.sp(v))] if v else []
        if not watch:
            self.refuse(node, "[Path]", "nothing to watch", u.path)
        node.meta["watch"] = {"paths": watch, "mkdir": u.flag("Path", "MakeDirectory"), "mode": u.last("Path", "DirectoryMode", "0755")}

    def _socket(self, node):
        u = node.unit
        node.add("kind", "socket")
        accept = u.flag("Socket", "Accept")
        stem = node.name.removesuffix(".socket")
        service = u.last("Socket", "Service")
        if accept:
            service = f"{stem}@.service"
            if self.store.resolve(service)[1] in (None, ""):
                self.refuse(node, "Accept=yes", f"{service} is missing", u.path)
            else:
                self._template_plan(service)
        else:
            service = self.main_name(node.sp(service) if service else stem + ".service")
            if self.node(service) is None:
                self.refuse(node, f"Service={service}", "the unit to start is missing or masked", u.path)
            node.before = {service}
        node.meta["triggers"] = service
        node.add("service", service)
        node.add("dservice", dinit_name(service))
        node.add("accept", int(accept))
        kinds = {"ListenStream": "stream", "ListenDatagram": "dgram", "ListenSequentialPacket": "seqpacket", "ListenFIFO": "fifo",
                 "ListenSpecial": "special", "ListenNetlink": "netlink"}
        listen = []
        for s, k, v, where in u.items:
            if s == "Socket" and k in kinds:
                if v == "":
                    listen = []
                    continue
                v = node.sp(v)
                if v.startswith("vsock:"):
                    self.refuse(node, f"{k}={v}", "vsock sockets are not supported", where)
                listen.append((kinds[k], v))
                if v.startswith("/"):
                    node.mounts_for = getattr(node, "mounts_for", []) + [v]
        if not listen:
            self.refuse(node, "[Socket]", "nothing to listen on", u.path)
        for kind, addr in listen:
            node.add("listen", kind, addr)
        node.add("fdname", u.last("Socket", "FileDescriptorName", "connection" if accept else node.name))
        for key, name, default in (("SocketMode", "mode", "0666"), ("DirectoryMode", "dirmode", "0755"), ("SocketUser", "user", ""),
                                   ("SocketGroup", "group", ""), ("Backlog", "backlog", "4096"), ("BindIPv6Only", "v6only", "default")):
            v = u.last("Socket", key, default)
            if v:
                node.add(name, node.sp(v))
        for key in ("PassCredentials", "ReusePort", "FreeBind", "NoDelay", "KeepAlive", "RemoveOnStop"):
            if u.flag("Socket", key):
                node.add("sockopt", key)
        for key in ("ReceiveBuffer", "SendBuffer"):
            if u.last("Socket", key):
                node.add("sockbuf", key, self._bytes(u.last("Socket", key)))
        for link in self.expand_list(node, "Socket", "Symlinks"):
            node.add("symlink", link)

    def _template_plan(self, template):
        """Plan for a unit whose instance name is only known when a connection arrives."""
        base = self.store.load(template)
        if base is None or template in self.nodes:
            return
        unit = Unit(template)
        unit.__dict__.update(base.__dict__)
        unit.instance = "\x01"
        node = Node(unit, "service")
        self.nodes[template] = node
        node.template = True
        node.sp = Specifiers(unit, self.root)
        node.sp.map.update({"n": template.replace("@.", "@\x01."), "N": template.replace("@.service", "@\x01"), "I": "\x01"})
        self._classify(node)
        node.add("unit", template.replace("@.", "@\x01."))
        node.add("desc", self._text(node, unit.last("Unit", "Description", template)))
        self._service(node)
        for s, k, v, _ in unit.items:
            if s == "Unit" and k.startswith(("Condition", "Assert")):
                self._condition(node, k, v)
        if any("\\x01" in p for p in node.plan):
            self.refuse(node, template, "the instance name is used in a way that cannot be filled in later", unit.path)

    def _mount(self, node):
        u = node.unit
        node.persistent = True
        node.add("kind", "mount")
        what, where = u.last("Mount", "What"), u.last("Mount", "Where")
        if not what or not where:
            self.refuse(node, "[Mount]", "What= or Where= is missing", u.path)
            return
        what, where = node.sp(what), node.sp(where)
        if escape_path(where) != node.name.removesuffix(".mount"):
            self.refuse(node, f"Where={where}", "does not match the name of the unit", u.path)
        options = node.sp(u.last("Mount", "Options", ""))
        fstype = node.sp(u.last("Mount", "Type", ""))
        for key, value in (("what", what), ("where", where), ("fstype", fstype), ("options", options)):
            node.add(key, value)
        node.add("dirmode", u.last("Mount", "DirectoryMode", "0755"))
        node.add("tstart", self._usec(u.span("Mount", "TimeoutSec", self.default_span("DefaultTimeoutStartSec", 90 * 10**6))))
        opts = options.split(",")
        net = "_netdev" in opts or fstype in ("nfs", "nfs4", "cifs", "smb3", "ceph", "glusterfs", "sshfs", "fuse.sshfs", "9p", "afs", "ncp")
        node.after, node.before, node.wants, node.requires = set(), set(), set(), set()
        if u.flag("Unit", "DefaultDependencies", True):
            if net:
                node.after |= {"remote-fs-pre.target", "network.target", "network-online.target"}
                node.wants.add("network-online.target")
                node.before.add("remote-fs.target")
            else:
                node.after.add("local-fs-pre.target")
                node.before.add("local-fs.target")
        if what.startswith("/dev/") and "bind" not in opts:
            dev = escape_path(what) + ".device"
            node.after.add(dev)
            node.requires.add(dev)
        node.mounts_for = [os.path.dirname(where.rstrip("/")) or "/"] + ([what] if "bind" in opts or "rbind" in opts or "loop" in opts else [])

    def _swap(self, node):
        u = node.unit
        node.persistent = True
        node.add("kind", "swap")
        what = u.last("Swap", "What")
        if not what:
            self.refuse(node, "[Swap]", "What= is missing", u.path)
            return
        what = node.sp(what)
        node.add("what", what)
        opts = node.sp(u.last("Swap", "Options", ""))
        if u.last("Swap", "Priority"):
            opts = ",".join(filter(None, [opts, "pri=" + u.last("Swap", "Priority")]))
        node.add("options", opts)
        node.add("tstart", self._usec(u.span("Swap", "TimeoutSec", self.default_span("DefaultTimeoutStartSec", 90 * 10**6))))
        node.after, node.requires = set(), set()
        if u.flag("Unit", "DefaultDependencies", True):
            node.before = {"swap.target"}
        if what.startswith("/dev/"):
            node.after = {escape_path(what) + ".device"}
            node.requires = {escape_path(what) + ".device"}
        else:
            node.mounts_for = [what]

    # ---- services

    def _usec(self, value):
        return "infinity" if value is None else value

    def _bytes(self, text):
        m = re.fullmatch(r"([0-9.]+)\s*([KMGTPE]?)i?B?", text.strip())
        if not m:
            raise UnitError(f"bad size '{text}'")
        return int(float(m.group(1)) * 1024 ** " KMGTPE".index(m.group(2) or " "))

    def _service(self, node):
        u = node.unit
        kind = "service"
        node.add("kind", kind)
        has_start = bool(u.raw("Service", "ExecStart"))
        remain = u.flag("Service", "RemainAfterExit")
        default_type = "dbus" if u.last("Service", "BusName") else "simple"
        typ = u.last("Service", "Type", default_type if has_start else "oneshot")
        if typ not in ("simple", "exec", "forking", "oneshot", "dbus", "notify", "notify-reload", "idle"):
            self.refuse(node, f"Type={typ}", "unknown service type", u.where("Service", "Type"))
        if not has_start and not (u.raw("Service", "ExecStop") or u.raw("Unit", "SuccessAction")):
            self.refuse(node, "ExecStart=", "nothing to run", u.path)
        if not has_start:
            remain = True
        starts = 0
        node.add("type", typ)
        node.add("remain", int(remain))
        node.persistent = typ == "oneshot" and remain
        for key, phase in (("ExecCondition", "condition"), ("ExecStartPre", "pre"), ("ExecStart", "start"), ("ExecStartPost", "post"),
                           ("ExecReload", "reload"), ("ExecReloadPost", "reload"), ("ExecStop", "stop"), ("ExecStopPost", "stoppost")):
            for value in u.raw("Service", key):
                n = self._exec(node, key, phase, value)
                starts += n if phase == "start" else 0
        if starts > 1 and typ != "oneshot":
            self.refuse(node, "ExecStart=", f"more than one command needs Type=oneshot, not {typ}", u.path)
        if typ == "dbus":
            if not u.last("Service", "BusName"):
                self.refuse(node, "Type=dbus", "BusName= is missing", u.path)
            node.requires, node.after = {"dbus.socket"}, {"dbus.socket"}
        if u.last("Service", "BusName"):
            node.meta["bus_name"] = node.sp(u.last("Service", "BusName"))
            node.add("busname", node.meta["bus_name"])
        if u.last("Service", "PIDFile"):
            pid = node.sp(u.last("Service", "PIDFile"))
            node.add("pidfile", pid if pid.startswith("/") else "/run/" + pid)
        # timeouts
        both = u.last("Service", "TimeoutSec")
        base = parse_span(both) if both else None
        start = base if both else (None if typ == "oneshot" else self.default_span("DefaultTimeoutStartSec", 90 * 10**6))
        stop = base if both else self.default_span("DefaultTimeoutStopSec", 90 * 10**6)
        start, stop = u.span("Service", "TimeoutStartSec", start), u.span("Service", "TimeoutStopSec", stop)
        node.add("tstart", self._usec(start or None))     # 0 also means no limit
        node.add("tstop", self._usec(stop or None))
        abort = u.span("Service", "TimeoutAbortSec", stop)
        node.add("tabort", self._usec(abort or None))
        node.add("runtimemax", self._usec(u.span("Service", "RuntimeMaxSec", None) or None))
        for key in ("TimeoutStartFailureMode", "TimeoutStopFailureMode"):
            v = u.last("Service", key, "terminate")
            if v != "terminate":
                node.add("startfailure" if "Start" in key else "stopfailure", v)
        # restart
        restart = u.last("Service", "Restart", "no")
        if restart not in ("no", "always", "on-success", "on-failure", "on-abnormal", "on-abort", "on-watchdog"):
            raise UnitError(f"unknown Restart={restart}")
        if typ == "oneshot" and restart in ("always", "on-success"):
            self.refuse(node, f"Restart={restart}", "not allowed for Type=oneshot", u.where("Service", "Restart"))
        node.add("restart", restart)
        node.add("restartsec", self._usec(u.span("Service", "RestartSec", self.default_span("DefaultRestartSec", 100 * 10**3))))
        interval = u.last("Unit", "StartLimitIntervalSec", u.last("Unit", "StartLimitInterval", u.last("Service", "StartLimitInterval")))
        burst = u.last("Unit", "StartLimitBurst", u.last("Service", "StartLimitBurst", self.defaults.get("DefaultStartLimitBurst", "5")))
        interval = parse_span(interval) if interval else self.default_span("DefaultStartLimitIntervalSec", 10 * 10**6)
        node.add("startlimit", burst, self._usec(interval))
        for key, name in (("SuccessExitStatus", "okstatus"), ("RestartPreventExitStatus", "norestart"),
                          ("RestartForceExitStatus", "forcerestart")):
            for word in self.expand_list(node, "Service", key):
                node.add(name, *self._status(word))
        # notification
        access = u.last("Service", "NotifyAccess", "main" if typ.startswith("notify") or u.last("Service", "WatchdogSec") else "none")
        node.add("notify", access)
        watchdog = u.span("Service", "WatchdogSec", 0)
        if watchdog:
            node.add("watchdog", watchdog)
        store = int(u.last("Service", "FileDescriptorStoreMax", "0") or 0)
        if store:
            node.add("fdstore", store)
            if u.last("Service", "FileDescriptorStorePreserve", "restart") not in ("restart", "no", "false", "0", "off"):
                node.add("fdkeep", 1)
        if typ == "notify-reload":
            node.add("reloadsig", d.signal_number(u.last("Service", "ReloadSignal", "HUP")))
        if u.flag("Service", "NonBlocking"):
            node.add("nonblock", 1)
        # sockets
        sockets = [self.main_name(s) for s in self.expand_list(node, "Service", "Sockets")]
        own = node.name.removesuffix(".service") + ".socket"
        sockets += [s for s in self.sockets_of(node.name) if s not in sockets]
        if own not in sockets and self.store.resolve(own)[1] and not (self.store.load(own) or u).last("Socket", "Service"):
            sockets.append(own)
        for s in sockets:
            sock = self.store.load(s)
            if sock is None or sock.masked or sock.flag("Socket", "Accept"):
                continue
            node.add("socket", s)
            node.after = getattr(node, "after", set()) | {s}
            node.meta.setdefault("sockets", []).append(s)
        for s in self.expand_list(node, "Service", "Sockets"):
            node.wants = getattr(node, "wants", set()) | {self.main_name(s)}
        self._environment(node, "Service")

    def sockets_of(self, service):
        """Socket units that name this service in Service=."""
        if not self.sockets_for:
            self.sockets_for[""] = []
            for n in self.store.names():
                if suffix(n) == "socket" and not is_template(n):
                    try:
                        s = self.store.load(n)
                    except (UnitError, OSError):
                        continue
                    if s and not s.masked and s.last("Socket", "Service"):
                        self.sockets_for.setdefault(self.main_name(s.last("Socket", "Service")), []).append(s.name)
        return sorted(set(self.sockets_for.get(service, [])))

    def _status(self, word):
        if word.isdigit():
            return ("exit", int(word))
        if word in d.EXIT_CODES:
            return ("exit", d.EXIT_CODES[word])
        try:
            return ("signal", d.signal_number(word))
        except ValueError:
            raise UnitError(f"unknown exit status '{word}'") from None

    def _exec(self, node, key, phase, value):
        """One Exec line, which can hold several commands. Returns how many."""
        words, count = split_words(value, keep_semicolon=True), 0
        commands = [[]]
        for w in words:
            if w is None:
                commands.append([])
            else:
                commands[-1].append(w)
        for argv in commands:
            if not argv:
                continue
            m = re.match(r"^[-@:+!|]*", argv[0])
            flags = m.group(0)
            path = argv[0][m.end():]
            if not path and len(argv) > 1 and flags:     # "- /bin/foo"
                raise UnitError(f"{key}={value}: no command after the prefix")
            argv = [node.sp(path)] + [node.sp(a) for a in argv[1:]]
            if "\n" in argv[0] or not argv[0]:
                raise UnitError(f"{key}={value}: bad command")
            if "@" in flags and len(argv) < 2:
                raise UnitError(f"{key}={value}: '@' needs a second word")
            node.add("exec", phase, flags or ".", len(argv))
            for a in argv:
                node.add("arg", a)
            count += 1
        return count

    def _environment(self, node, sec):
        """Everything in the unit's execution environment, for the runner."""
        u = node.unit
        add = node.add
        last = lambda k, default=None: (lambda v: v if v is None else node.sp(v))(u.last(sec, k, default))
        words = lambda k: self.expand_list(node, sec, k)
        for v in split_words(self.defaults.get("DefaultEnvironment", "")) + words("Environment"):
            name, eq, _ = v.partition("=")
            if eq and re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", name):
                add("env", v)
            else:
                self.note(node.name, "degraded", f"Environment={v}", "not an assignment, left out", u.where(sec, "Environment"))
        for v in u.raw(sec, "EnvironmentFile"):
            add("envfile", node.sp(v))
        for v in words("PassEnvironment"):
            add("passenv", v)
        for v in words("UnsetEnvironment"):
            add("unsetenv", v)
        dynamic = u.flag(sec, "DynamicUser")
        if dynamic:
            add("dynamicuser", last("User") or node.name.rsplit(".", 1)[0].replace("@", "-"))
            self.note(node.name, "degraded", "DynamicUser=yes", "runs under a private numeric user ID without a name", u.where(sec, "DynamicUser"))
        elif last("User"):
            add("user", last("User"))
        if last("Group"):
            add("group", last("Group"))
        for g in words("SupplementaryGroups"):
            add("supgroup", g)
        if last("WorkingDirectory"):
            add("workdir", last("WorkingDirectory"))
        if last("RootDirectory", "/") != "/":
            add("rootdir", last("RootDirectory"))
        for key, name in (("UMask", "umask"), ("Nice", "nice"), ("OOMScoreAdjust", "oom"), ("TTYPath", "ttypath"),
                          ("SyslogIdentifier", "syslogid"), ("PAMName", "pam"), ("AppArmorProfile", "apparmor")):
            if last(key):
                add(name, last(key))
        classes = {"none": 0, "realtime": 1, "best-effort": 2, "idle": 3}
        ioc = last("IOSchedulingClass")
        if ioc or last("IOSchedulingPriority"):
            add("ioprio", classes[ioc] if ioc in classes else int(ioc or 2), last("IOSchedulingPriority", "4"))
        if last("CPUSchedulingPolicy"):
            policies = {"other": 0, "fifo": 1, "rr": 2, "batch": 3, "idle": 5}
            if last("CPUSchedulingPolicy") not in policies:
                raise UnitError(f"unknown CPUSchedulingPolicy={last('CPUSchedulingPolicy')}")
            add("sched", policies[last("CPUSchedulingPolicy")], last("CPUSchedulingPriority", "0"), int(u.flag(sec, "CPUSchedulingResetOnFork")))
        for key, name in d.LIMITS.items():
            v = last(key, self.defaults.get("Default" + key))
            if v:
                add("limit", name, *self._limit(key, v))
        # input and output
        stdin = last("StandardInput", "null")
        out = last("StandardOutput", self.defaults.get("DefaultStandardOutput", "inherit" if stdin == "socket" else "journal"))
        err = last("StandardError", self.defaults.get("DefaultStandardError", "inherit"))
        for name, v in (("stdin", stdin), ("stdout", out), ("stderr", err)):
            v = {"syslog": "journal", "syslog+console": "journal+console"}.get(v, v)
            if v.startswith("fd:") or v == "data":
                self.refuse(node, f"{name}={v}", "not supported", u.path)
            add(name, v)
        if "journal" in (out, err):
            node.weak_after = {"systemd-journald.socket", "systemd-journald-dev-log.socket"}
        for key, name in (("TTYReset", "ttyreset"), ("TTYVHangup", "ttyvhangup"), ("TTYVTDisallocate", "ttyvtdisallocate")):
            if u.flag(sec, key):
                add(name, 1)
        if not u.flag(sec, "IgnoreSIGPIPE", True):
            add("sigpipe", 1)
        # directories below /run, /var/lib ...
        for key, name in (("RuntimeDirectory", "run"), ("StateDirectory", "state"), ("CacheDirectory", "cache"), ("LogsDirectory", "logs"),
                          ("ConfigurationDirectory", "conf")):
            for v in words(key):
                src, *rest = v.split(":")
                link = rest[0] if rest else ""
                add("dir", name, last(key + "Mode", "0755"), src, *([link] if link else []))
                if name in ("state", "cache", "logs"):
                    base = {"state": "/var/lib", "cache": "/var/cache", "logs": "/var/log"}[name]
                    node.mounts_for = getattr(node, "mounts_for", []) + [f"{base}/{src}"]
        preserve = last("RuntimeDirectoryPreserve", "no")
        add("preserve", preserve if preserve == "restart" else int(parse_bool(preserve)))
        for v in u.raw(sec, "LoadCredential") + u.raw(sec, "ImportCredential"):
            add("cred", node.sp(v))
        for v in u.raw(sec, "SetCredential"):
            add("setcred", node.sp(v))
        self._privileges(node, sec, dynamic)
        self._control_group(node, sec)
        for path in [last("WorkingDirectory", "").lstrip("-"), last("RootDirectory", "")]:
            if path.startswith("/"):
                node.mounts_for = getattr(node, "mounts_for", []) + [path]

    def _limit(self, key, v):
        def one(x):
            x = x.strip()
            if x == "infinity":
                return "infinity"
            if key == "LimitCPU" and not x.isdigit():
                return (parse_span(x) or 0) // 10**6
            if key == "LimitRTTIME" and not x.isdigit():
                return parse_span(x)
            if key == "LimitNICE" and x[:1] in "+-":
                return 20 - int(x)
            return self._bytes(x)
        soft, colon, hard = v.partition(":")
        return one(soft), one(hard if colon else soft)

    def _capabilities(self, node, sec, key):
        """A capability list as a mask, or None when the directive is not used."""
        full, mask, used = (1 << len(d.CAPABILITIES)) - 1, None, False
        for s, k, v, _ in node.unit.items:
            if s != sec or k != key:
                continue
            used = True
            negate = v.startswith("~")
            names = v.lstrip("~").split()
            bits = 0
            for n in names:
                n = n.upper().removeprefix("CAP_")
                if n not in d.CAPABILITIES:
                    raise UnitError(f"{key}: unknown capability {n}")
                bits |= 1 << d.CAPABILITIES.index(n)
            if not names:       # '' clears the set, '~' alone fills it
                mask = full if negate else 0
            elif negate:
                mask = (full if mask is None else mask) & ~bits
            else:
                mask = (mask or 0) | bits
        return mask if used else None

    def _privileges(self, node, sec, dynamic):
        u, add = node.unit, node.add
        flag = lambda k: u.flag(sec, k)
        drop = 0
        for key, caps in (("ProtectKernelModules", "SYS_MODULE"), ("ProtectKernelLogs", "SYSLOG"), ("ProtectClock", "SYS_TIME WAKE_ALARM"),
                          ("PrivateDevices", "MKNOD SYS_RAWIO")):
            if flag(key):
                for c in caps.split():
                    drop |= 1 << d.CAPABILITIES.index(c)
        bound = self._capabilities(node, sec, "CapabilityBoundingSet")
        if bound is not None or drop:
            full = (1 << len(d.CAPABILITIES)) - 1
            add("capbound", "%x" % ((full if bound is None else bound) & ~drop))
        ambient = self._capabilities(node, sec, "AmbientCapabilities")
        if ambient:
            add("capambient", "%x" % ambient)
        bits = {"keep-caps": 16, "keep-caps-locked": 32, "no-setuid-fixup": 4, "no-setuid-fixup-locked": 8, "noroot": 1, "noroot-locked": 2}
        secure = 0
        for w in self.expand_list(node, sec, "SecureBits"):
            if w not in bits:
                raise UnitError(f"unknown SecureBits={w}")
            secure |= bits[w]
        if secure:
            add("securebits", secure)
        if dynamic or flag("NoNewPrivileges"):
            add("nnp", 1)
        elif u.last(sec, "User") or ambient is not None:
            pass
        system = u.last(sec, "ProtectSystem", "strict" if dynamic else "no")
        home = u.last(sec, "ProtectHome", "read-only" if dynamic else "no")
        for name, v, words in (("protectsystem", system, ("full", "strict")), ("protecthome", home, ("read-only", "tmpfs"))):
            v = v if v in words else ("yes" if parse_bool(v) else "no")
            if v != "no":
                add(name, v)
        tmp = u.last(sec, "PrivateTmp", "yes" if dynamic else "no")
        if tmp == "disconnected" or parse_bool(tmp):
            add("privatetmp", 1)
            node.after = getattr(node, "after", set()) | {"tmp.mount"}
        for key, name in (("PrivateDevices", "privatedevices"), ("PrivateNetwork", "privatenetwork"), ("PrivateMounts", "privatemounts"),
                          ("ProtectKernelTunables", "protecttunables"), ("MemoryDenyWriteExecute", "mdwe")):
            if flag(key):
                add(name, 1)
        control = u.last(sec, "ProtectControlGroups", "no")
        if control in ("private", "strict") or parse_bool(control):
            add("protectcgroups", 1)
        for keys, name in ((("ReadWritePaths", "ReadWriteDirectories"), "rw"), (("ReadOnlyPaths", "ReadOnlyDirectories"), "ro"),
                           (("InaccessiblePaths", "InaccessibleDirectories"), "hide"), (("BindPaths",), "bind"),
                           (("BindReadOnlyPaths",), "bindro"), (("TemporaryFileSystem",), "tmpfs")):
            for key in keys:
                for v in self.expand_list(node, sec, key):
                    add(name, v)

    def _control_group(self, node, sec):
        u, add = node.unit, node.add
        slice_ = u.last(sec, "Slice")
        if slice_:
            slice_ = node.sp(slice_)
        elif u.instance:
            slice_ = "system-" + escape_path(u.name.partition("@")[0]).replace("-", "\\x2d") + ".slice"
        else:
            slice_ = "system.slice"
        node.meta["slice"] = slice_
        parts = slice_path(slice_)
        add("cgroup", "/".join(filter(None, [parts, node.unit.name if u.instance != "\x01" else u.name.replace("@.", "@\x01.")])))
        for name in [p.rpartition("/")[2] for p in parts.split("/") if p]:
            s = self.store.load(name) or self._slice_dropins(name)
            for key, value in self._limits(s, "Slice"):
                add("sliceset", slice_path(name), key, value)
        limits = dict(self._limits(u, sec))
        limits.setdefault("pids.max", self.defaults.get("DefaultTasksMax", "15%"))
        for key, value in limits.items():
            add("cgset", key, "max" if value == "infinity" else value)
        delegate = u.last(sec, "Delegate")
        if delegate is not None or u.raw(sec, "DelegateSubgroup"):
            try:
                on = parse_bool(delegate) if delegate else False
                names = "" if on else None
            except UnitError:
                names = delegate
            if names is not None:
                add("delegate", names or "all")
        if u.last(sec, "DelegateSubgroup"):
            add("subgroup", u.last(sec, "DelegateSubgroup"))
        mode = u.last(sec, "KillMode", "control-group")
        if mode not in ("control-group", "mixed", "process", "none"):
            raise UnitError(f"unknown KillMode={mode}")
        add("killmode", mode)
        for key, name, default in (("KillSignal", "killsig", "TERM"), ("FinalKillSignal", "finalsig", "KILL"), ("WatchdogSignal", "watchdogsig", "ABRT")):
            add(name, d.signal_number(u.last(sec, key, default)))
        if u.last(sec, "RestartKillSignal"):
            add("restartsig", d.signal_number(u.last(sec, "RestartKillSignal")))
        add("sendhup", int(u.flag(sec, "SendSIGHUP")))
        add("sendkill", int(u.flag(sec, "SendSIGKILL", True)))

    def _slice_dropins(self, name):
        """Slices without a unit file still take drop-ins (user-.slice.d)."""
        unit = Unit(name)
        for sub in self.store._dropin_dirs(unit):
            for base in self.store.dirs:
                if sub in self.store.listing[base]:
                    for f in sorted(os.listdir(f"{base}/{sub}")):
                        if f.endswith(".conf"):
                            self.store._read(unit, f"{base}/{sub}/{f}")
        return unit

    def _limits(self, unit, sec):
        for key, name in d.CGROUP.items():
            v = unit.last(sec, key)
            if v is None:
                continue
            if name == "cpu.max":
                v = f"{int(float(v.rstrip('%')) * 1000)} 100000"
            elif name == "io.weight":
                v = f"default {v}"
            elif name == "cpu.weight" and v == "idle":
                v = "1"
            elif name.startswith("memory") and v != "infinity" and not v.endswith("%"):
                v = self._bytes(v)
            yield name, "max" if v == "infinity" else v

    # ---- ordering

    def settle(self):
        """Move Before= to the other side and cut ordering cycles."""
        live = {n.name: n for n in self.nodes.values() if n is not None and not getattr(n, "template", False)}
        for node in live.values():
            for other in node.before:
                o = self.nodes.get(other)
                if o is not None and o.name in live:
                    o.edge(node.name, max(ORDER, WANT if node.name in o.pulls else 0))
        for node in live.values():
            # an ordering that came from the other side turns a plain pull into a wait
            for p in list(node.pulls):
                if p in node.edges:
                    node.pulls.discard(p)
            node.edges = {o: s for o, s in node.edges.items() if o in live}
        self._cut_cycles(live)

    def _cut_cycles(self, live):
        while True:
            cycle = self._cycle(live)
            if not cycle:
                return
            pairs = list(zip(cycle, cycle[1:] + cycle[:1]))      # a starts after b
            a, b = min(pairs, key=lambda p: (p[1] not in live[p[0]].unordered, live[p[0]].edges[p[1]]))
            strength = live[a].edges.pop(b)
            if strength >= WANT:
                live[a].pulls.add(b)
            if b in live[a].unordered:
                live[a].part_of.add(b)
                self.note(a, "note", f"BindsTo={b}", "stops with it on 'systemctl stop', not when it fails on its own")
            elif strength > WEAK:
                text = " after ".join(cycle + cycle[:1])
                self.note(a, "degraded" if strength >= REQ else "note", f"After={b}", f"ordering cycle, dropped: {text}")

    @staticmethod
    def _cycle(live):
        state = {}
        for start in sorted(live):
            if start in state:
                continue
            stack = [(start, iter(sorted(live[start].edges)))]
            state[start] = 1
            while stack:
                name, it = stack[-1]
                for other in it:
                    if state.get(other) == 1:
                        path = [n for n, _ in stack]
                        return path[path.index(other):]
                    if other not in state:
                        state[other] = 1
                        stack.append((other, iter(sorted(live[other].edges))))
                        break
                else:
                    state[name] = 2
                    stack.pop()
        return None

    def boot_set(self, target):
        """Units that start at boot, after the conflicts systemd would resolve in the boot transaction."""
        start, queue, required = set(), [(self.main_name(target), True)], set()
        while queue:
            name, hard = queue.pop()
            node = self.nodes.get(name)
            if node is None or (node.name in start and (not hard or node.name in required)):
                continue
            start.add(node.name)
            if hard:
                required.add(node.name)
            for o, s in node.edges.items():
                if s >= WANT:
                    queue.append((o, hard and s >= REQ))
            queue += [(o, False) for o in node.pulls]
        for name in sorted(start):
            for other in sorted(self.nodes[name].conflicts):
                o = self.nodes.get(other)
                if o is None or o.name not in start or name not in start:
                    continue
                loser = name if o.name in required and name not in required else o.name
                gone = {loser}
                while gone:         # and with it goes what requires it
                    start -= gone
                    self.dropped |= gone
                    gone = {n for n in start - required if any(s >= REQ and d in self.dropped for d, s in self.nodes[n].edges.items())}
                self.note(loser, "note", f"Conflicts= with {name if loser != name else o.name}", "not started at boot, as under systemd")
        return start

    # ---- output

    def write(self, target="default.target"):
        """Write services, plans, graph and report below self.out, replacing what was there."""
        boot = self.boot_set(target)
        new = self.out.rstrip("/") + ".new"
        shutil.rmtree(new, ignore_errors=True)
        os.makedirs(f"{new}/services")
        os.makedirs(f"{new}/plans")
        followers = {}      # units that start after this one, and so stop before it
        for node in self._live():
            for o, s in node.edges.items():
                if s > WEAK:
                    followers.setdefault(o, set()).add(node.name)
        names = {}
        for node in self._live():
            dn = dinit_name(node.name)
            if dn in names:
                self.refuse(node, node.name, f"has the same dinit name as {names[dn]}")
                continue
            names[dn] = node.name
            self._finish(node, followers.get(node.name, ()), boot)
            with open(f"{new}/services/{dn}", "w", errors="surrogateescape") as f:
                f.write(self.service_text(node, boot))
        for node in self.nodes.values():
            if node is not None:
                with open(f"{new}/plans/{node.name}", "w", errors="surrogateescape") as f:
                    f.write("\n".join(node.plan) + "\n")
        with open(f"{new}/services/boot", "w") as f:
            f.write("# Written by unit2dinit. Everything that starts at boot.\ntype = scripted\n"
                    f"command = {RUNNER} booted\n" + "".join(f"waits-for: {dinit_name(n)}\n" for n in sorted(boot)))
        with open(f"{new}/services/{NOTIFY}", "w") as f:
            f.write("# Written by unit2dinit. Receives sd_notify() messages at /run/systemd/notify.\ntype = process\n"
                    f"command = {RUNNER} notify\nready-notification = pipevar:TAOCI_READY_FD\nrestart = yes\n")
        with open(f"{new}/bootset", "w") as f:
            f.write("".join(n + "\n" for n in sorted(boot)))
        with open(f"{new}/graph.json", "w") as f:
            json.dump(self.graph(boot), f, indent=0, sort_keys=True)
        with open(f"{new}/report.json", "w") as f:
            json.dump(self.sorted_report(), f, indent=1)
        old = self.out.rstrip("/") + ".old"
        shutil.rmtree(old, ignore_errors=True)
        for part in ("services", "plans", "bootset", "graph.json", "report.json"):
            # dinit keeps no handle on the directory, so each part is swapped with one rename
            dst = f"{self.out}/{part}"
            os.makedirs(old, exist_ok=True)
            os.makedirs(self.out, exist_ok=True)
            if os.path.lexists(dst):
                os.rename(dst, f"{old}/{part}")
            os.rename(f"{new}/{part}", dst)
        shutil.rmtree(old, ignore_errors=True)
        shutil.rmtree(new, ignore_errors=True)

    def _live(self):
        seen = set()
        for node in sorted((n for n in self.nodes.values() if n is not None), key=lambda n: n.name):
            if node.name not in seen and not getattr(node, "template", False):
                seen.add(node.name)
                yield node

    def _finish(self, node, followers, boot):
        """The parts of a plan that need the whole graph."""
        if node.refused:
            node.add("refuse", node.refused)
        for o in sorted(node.pulls):
            if self.nodes.get(o) is not None and not self._leaves_out(node, o, WANT, boot):
                node.add("pull", self.nodes[o].name, dinit_name(self.nodes[o].name))
        for o in sorted(node.conflicts):
            if self.nodes.get(o) is not None:
                node.add("conflict", self.nodes[o].name, dinit_name(self.nodes[o].name))
        # a conflict works in both directions
        for other in self._live():
            if node.name in other.conflicts and other.name not in node.conflicts:
                node.add("conflict", other.name, dinit_name(other.name))
        for o in sorted(node.requisite):
            node.add("requisite", o)
        failure = list(node.on_failure)
        for other in self._live():      # a target has no process of its own that could fail
            if other.kind == "target" and node.edges is not other.edges and other.edges.get(node.name, 0) >= REQ:
                failure += [o for o in other.on_failure if o not in failure]
        for key, names in (("onfailure", failure), ("onsuccess", node.on_success)):
            for o in names:
                if self.nodes.get(o) is not None:
                    node.add(key, dinit_name(self.nodes[o].name))
        for o in sorted(followers):
            node.add("stopafter", o)
        for o, s in sorted(node.edges.items()):
            other = self.nodes.get(o)
            if s >= WANT and other is not None and other.name not in boot and not other.meta.get("stop_unneeded") and not self._leaves_out(node, o, s, boot):
                node.add("hold", other.name, dinit_name(other.name))

    def _leaves_out(self, node, other, strength, boot):
        """A unit that lost a conflict in the boot transaction must not come back through whoever wants it."""
        return strength < REQ and node.name in boot and other in self.dropped

    def service_text(self, node, boot=()):
        lines = [f"# Written by unit2dinit from {node.unit.path or node.name}. Changes here are lost; edit the unit."]
        if node.persistent and not node.refused or node.kind == "target":
            lines += ["type = scripted", f"command = {RUNNER} start {self._word(node.name)}",
                      f"stop-command = {RUNNER} stop {self._word(node.name)}", "start-timeout = 0", "stop-timeout = 0"]
        else:
            lines += ["type = process", f"command = {RUNNER} run {self._word(node.name)}", "ready-notification = pipevar:TAOCI_READY_FD",
                      "start-timeout = 0", "stop-timeout = 0"]
        lines += ["restart = no", "working-dir = /"]
        words = {HARD: "depends-on", REQ: "depends-ms", WANT: "waits-for", ORDER: "after", WEAK: "after"}
        for o, s in sorted(node.edges.items()):
            lines.append(f"{words[ORDER if self._leaves_out(node, o, s, boot) else s]}: {dinit_name(o)}")
        if any(p.startswith(("type notify", "watchdog ")) or (p.startswith("notify ") and p != "notify none") for p in node.plan):
            lines.append(f"depends-ms: {NOTIFY}")
        return "\n".join(lines) + "\n"

    @staticmethod
    def _word(name):
        return name.replace("\\", "\\\\")

    def graph(self, boot=()):
        units = {}
        for node in self._live():
            u = node.unit
            units[node.name] = {
                "dinit": dinit_name(node.name), "kind": node.kind, "names": sorted(u.names), "path": u.path, "dropins": u.dropins,
                "description": self._text(node, u.last("Unit", "Description", node.name)) if hasattr(node, "sp") else node.name,
                "edges": node.edges, "pulls": sorted(node.pulls), "conflicts": sorted(node.conflicts), "part_of": sorted(node.part_of),
                "persistent": node.persistent, "boot": node.name in boot, "refused": node.refused, **node.meta,
            }
        return units

    def sorted_report(self):
        return sorted(self.report, key=lambda r: (LEVELS.index(r["level"]), r["unit"], r["what"]))


def translate_all(root, out, target=None, extra=(), extra_path=()):
    """Translate every unit on the system. extra: more instances to include."""
    t = Translator(root, out, extra_path)
    target = target or "default.target"
    extra = [n for n in extra if t.store.load(n) is not None]
    names = {n for n in t.store.names() if not is_template(n)} | {n for n in t.store.linked() if not is_template(n)} | set(extra)
    t.collect(sorted(names | {target}))
    t.settle()
    t.write(target)
    return t


def split_unit(name):
    return split_instance(name)
