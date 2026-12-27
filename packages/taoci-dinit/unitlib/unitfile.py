"""Find and parse systemd unit files: search path, drop-ins, templates, aliases, specifiers, quoting and time spans."""
import glob
import os
import re
import socket

SUFFIXES = ("service", "socket", "target", "mount", "automount", "swap", "timer", "path", "slice", "scope", "device")
SYSTEM_PATH = (
    "etc/systemd/system.control", "run/systemd/system.control", "run/systemd/transient", "run/systemd/generator.early",
    "etc/systemd/system", "run/systemd/system", "run/systemd/generator", "usr/local/lib/systemd/system",
    "usr/lib/systemd/system", "run/systemd/generator.late",
)


class UnitError(Exception):
    pass


def suffix(name):
    return name.rsplit(".", 1)[-1] if "." in name else ""


def is_template(name):
    return re.search(r"@\.[a-z]+$", name) is not None


def split_instance(name):
    """'getty@tty1.service' gives ('getty@.service', 'tty1'); a plain unit gives (name, None)."""
    stem, dot, suf = name.rpartition(".")
    if "@" not in stem:
        return name, None
    prefix, _, inst = stem.partition("@")
    return prefix + "@." + suf, inst


def unescape(s):
    """systemd-escape --unescape: '-' is '/', \\xNN is a byte."""
    out = bytearray()
    i = 0
    raw = s.encode()
    while i < len(raw):
        if raw[i:i + 2] == b"\\x" and re.fullmatch(rb"[0-9a-fA-F]{2}", raw[i + 2:i + 4]):
            out.append(int(raw[i + 2:i + 4], 16))
            i += 4
        else:
            out.append(ord("/") if raw[i:i + 1] == b"-" else raw[i])
            i += 1
    return out.decode(errors="surrogateescape")


def escape_path(path):
    path = re.sub(r"/+", "/", path).strip("/")
    if not path:
        return "-"
    out = []
    for i, b in enumerate(path.encode(errors="surrogateescape")):
        c = chr(b)
        if c == "/":
            out.append("-")
        elif (c.isascii() and (c.isalnum() or c in ":_")) or (c == "." and i > 0):
            out.append(c)
        else:
            out.append("\\x%02x" % b)
    return "".join(out)


_SPAN = {
    "us": 1, "usec": 1, "µs": 1, "ms": 10**3, "msec": 10**3, "": 10**6, "s": 10**6, "sec": 10**6, "second": 10**6,
    "seconds": 10**6, "m": 60 * 10**6, "min": 60 * 10**6, "minute": 60 * 10**6, "minutes": 60 * 10**6,
    "h": 3600 * 10**6, "hr": 3600 * 10**6, "hour": 3600 * 10**6, "hours": 3600 * 10**6, "d": 86400 * 10**6,
    "day": 86400 * 10**6, "days": 86400 * 10**6, "w": 604800 * 10**6, "week": 604800 * 10**6, "weeks": 604800 * 10**6,
    "M": 2629800 * 10**6, "month": 2629800 * 10**6, "months": 2629800 * 10**6, "y": 31557600 * 10**6,
    "year": 31557600 * 10**6, "years": 31557600 * 10**6,
}


def parse_span(text):
    """A systemd time span in microseconds. None means infinity."""
    text = text.strip()
    if text == "infinity":
        return None
    total, pos = 0, 0
    for m in re.finditer(r"\s*([0-9]+(?:\.[0-9]*)?|\.[0-9]+)\s*([A-Za-zµ]*)", text):
        if m.start() != pos or m.group(2) not in _SPAN:
            raise UnitError(f"bad time span '{text}'")
        total += float(m.group(1)) * _SPAN[m.group(2)]
        pos = m.end()
    if not text or text[pos:].strip():
        raise UnitError(f"bad time span '{text}'")
    return int(total)


def parse_bool(text):
    t = text.strip().lower()
    if t in ("1", "yes", "y", "true", "t", "on"):
        return True
    if t in ("0", "no", "n", "false", "f", "off"):
        return False
    raise UnitError(f"bad boolean '{text}'")


_ESC = {"a": "\a", "b": "\b", "f": "\f", "n": "\n", "r": "\r", "t": "\t", "v": "\v", "\\": "\\", '"': '"', "'": "'", "s": " "}


def split_words(text, keep_semicolon=False):
    """Split like systemd's extract_first_word with quotes and C escapes. With keep_semicolon, a lone unquoted ';'
    comes back as None (it separates commands) and '\\;' as ';'."""
    words, cur, quote, started, quoted, i = [], [], None, False, False, 0

    def flush():
        nonlocal started, quoted
        if started:
            word = "".join(cur)
            if keep_semicolon and not quoted and word == ";":
                words.append(None)
            else:
                words.append(word)
        cur.clear()
        started = quoted = False

    while i < len(text):
        c = text[i]
        if c == "\\":
            i += 1
            if i >= len(text):
                raise UnitError("trailing backslash")
            e = text[i]
            started = True
            if e == ";" and keep_semicolon:
                cur.append(";")
                quoted = True
            elif e == "x" and re.match(r"[0-9a-fA-F]{2}", text[i + 1:i + 3]):
                cur.append(bytes([int(text[i + 1:i + 3], 16)]).decode("latin-1"))
                i += 2
            elif e in "uU" and re.match(r"[0-9a-fA-F]{%d}" % (4 if e == "u" else 8), text[i + 1:]):
                n = 4 if e == "u" else 8
                cur.append(chr(int(text[i + 1:i + 1 + n], 16)))
                i += n
            elif re.match(r"[0-7]{3}", text[i:i + 3]):
                cur.append(chr(int(text[i:i + 3], 8)))
                i += 2
            elif e in _ESC:
                cur.append(_ESC[e])
            else:   # systemd keeps unknown escapes as they are, with a warning
                cur.append("\\" + e)
        elif quote:
            if c == quote:
                quote = None
            else:
                cur.append(c)
        elif c in "\"'":
            quote, started, quoted = c, True, True
        elif c.isspace():
            flush()
        else:
            started = True
            cur.append(c)
        i += 1
    if quote:
        raise UnitError("unbalanced quotes")
    flush()
    return words


def parse_file(path):
    """[(section, key, value, line number)] in file order."""
    with open(path, encoding="utf-8", errors="surrogateescape") as f:
        lines = f.read().split("\n")
    out, section, pending, start = [], None, None, 0
    for no, line in enumerate(lines, 1):
        if pending is not None:
            if line.lstrip()[:1] in ("#", ";"):
                continue   # comments between continuation lines are skipped
            line = pending + " " + line.lstrip()
            pending = None
        else:
            line, start = line.strip(), no
            if not line or line[0] in "#;":
                continue
        if line.endswith("\\") and no < len(lines):
            pending = line[:-1]
            continue
        line = line.strip()
        if line.startswith("[") and line.endswith("]"):
            section = line[1:-1]
        elif "=" in line and section:
            key, _, value = line.partition("=")
            out.append((section, key.strip(), value.strip(), start))
        else:
            raise UnitError(f"{path}:{start}: cannot parse '{line}'")
    return out


class Unit:
    """One loaded unit: its settings after drop-ins, with specifiers still in place."""

    def __init__(self, name):
        self.name = name
        self.template, self.instance = split_instance(name)
        self.type = suffix(name)
        self.path = None
        self.dropins = []
        self.items = []     # (section, key, value, "file:line")
        self.names = {name}
        self.masked = False
        self.synthetic = False
        self.links = {"wants": [], "requires": []}   # from .wants/.requires directories

    def raw(self, section, key):
        """Every assignment in order. An empty one clears what came before, as systemd does for lists."""
        out = []
        for s, k, v, _ in self.items:
            if s == section and k == key:
                out = [] if v == "" else out + [v]
        return out

    def last(self, section, key, default=None):
        vals = [v for s, k, v, _ in self.items if s == section and k == key]
        return vals[-1] if vals and vals[-1] != "" else default

    def flag(self, section, key, default=False):
        v = self.last(section, key)
        return default if v is None else parse_bool(v)

    def span(self, section, key, default):
        v = self.last(section, key)
        return default if v is None else parse_span(v)

    def where(self, section, key):
        found = [w for s, k, _, w in self.items if s == section and k == key]
        return found[-1] if found else (self.path or self.name)


class UnitStore:
    """Looks units up below a root directory, like systemd's unit load path."""

    def __init__(self, root="/", path=SYSTEM_PATH):
        self.root = root.rstrip("/") or ""
        self.dirs = [f"{self.root}/{d}" for d in path]
        self.dirs = [d for d in self.dirs if os.path.isdir(d)]
        self.listing = {d: set(os.listdir(d)) for d in self.dirs}
        self.cache = {}
        self._aliases = None

    def _real(self, path):
        """Follow symlinks inside the root."""
        for _ in range(40):
            if not os.path.islink(path):
                return path
            target = os.readlink(path)
            path = self.root + target if target.startswith("/") else os.path.join(os.path.dirname(path), target)
        raise UnitError(f"too many symlinks: {path}")

    def _find(self, name):
        for d in self.dirs:
            if name in self.listing[d]:
                p = f"{d}/{name}"
                if not os.path.isdir(p):
                    return p
        return None

    def names(self):
        """Every unit file name on disk, templates included."""
        out = set()
        for d in self.dirs:
            out |= {n for n in self.listing[d] if suffix(n) in SUFFIXES and not os.path.isdir(f"{d}/{n}")}
        return out

    def linked(self):
        """Names that only appear in .wants/.requires directories (instances such as getty@tty1.service)."""
        out = set()
        for d in self.dirs:
            for sub in self.listing[d]:
                if sub.endswith((".wants", ".requires", ".upholds")) and os.path.isdir(f"{d}/{sub}"):
                    out |= {n for n in os.listdir(f"{d}/{sub}") if suffix(n) in SUFFIXES}
        return out

    def resolve(self, name):
        """The main name of a unit after aliases, and the file that defines it ('' when masked, None when missing)."""
        for _ in range(10):
            tmpl, inst = split_instance(name)
            path = self._find(name)
            if path is None and inst:
                path = self._find(tmpl)
            if path is None:
                return name, None
            if not os.path.islink(path):
                return name, path if os.path.getsize(path) else ""
            real = self._real(path)
            if real.endswith("/dev/null"):
                return name, ""
            if not os.path.exists(real):
                return name, None
            base = os.path.basename(real)
            if suffix(base) != suffix(name) or os.path.dirname(real) not in self.dirs:
                return name, real   # linked from elsewhere (systemctl link)
            if base == os.path.basename(path):
                return name, real
            if is_template(base) and (inst or not is_template(name)):
                stem = base[:base.rindex("@") + 1]
                if not inst:    # plain alias to a template needs DefaultInstance, which is in the symlink name only
                    return name, real
                name = f"{stem}{inst}.{suffix(base)}"
            else:
                name = base
        raise UnitError(f"alias loop at {name}")

    def aliases(self):
        """{main name: other names} for every symlinked unit file."""
        if self._aliases is None:
            self._aliases = {}
            for n in self.names():
                path = self._find(n)
                if path and os.path.islink(path) and not is_template(n):
                    try:
                        main = self.resolve(n)[0]
                    except UnitError:
                        continue
                    if main != n:
                        self._aliases.setdefault(main, set()).add(n)
        return self._aliases

    def _dropin_dirs(self, unit):
        names = []
        for n in sorted(unit.names, key=lambda n: n != unit.name):
            tmpl, inst = split_instance(n)
            names.append(n)
            if inst is not None:
                names.append(tmpl)
            stem, suf = tmpl.rsplit(".", 1)
            stem = stem.rstrip("@")
            while "-" in stem.rstrip("-"):    # foo-bar.service also reads foo-.service.d
                stem = stem.rstrip("-").rpartition("-")[0]
                names.append(f"{stem}-.{suf}")
        names.append(unit.type)     # service.d applies to every service
        return [f"{n}.d" for n in dict.fromkeys(names)]

    def load(self, name):
        if name in self.cache:
            return self.cache[name]
        main, path = self.resolve(name)
        if main != name:
            unit = self.load(main)
            if unit:
                unit.names.add(name)
            self.cache[name] = unit
            return unit
        if path is None:
            self.cache[name] = None
            return None
        unit = Unit(name)
        self.cache[name] = unit
        unit.path = (path or self._find(name) or "")[len(self.root):]
        if path == "":
            unit.masked = True
            return unit
        unit.names |= self.aliases().get(name, set())      # for drop-ins and D-Bus names
        self._read(unit, path)
        found = {}
        for sub in reversed(self._dropin_dirs(unit)):       # more specific directories win over the same file name
            for d in reversed(self.dirs):
                if sub in self.listing[d]:
                    for f in glob.glob(f"{d}/{sub}/*.conf"):
                        found[os.path.basename(f)] = f
        for base in sorted(found):
            real = self._real(found[base])
            if real.endswith("/dev/null"):
                continue
            unit.dropins.append(found[base][len(self.root):])
            self._read(unit, real)
        for kind in ("wants", "requires"):
            seen = {}
            for n in unit.names | ({unit.template} if unit.instance else set()):
                for d in self.dirs:
                    sub = f"{n}.{kind}"
                    if sub in self.listing[d]:
                        for e in os.listdir(f"{d}/{sub}"):
                            if suffix(e) in SUFFIXES:
                                e = e if not is_template(e) or not unit.instance else e.replace("@.", f"@{unit.instance}.")
                                seen[e] = True
            unit.links[kind] = sorted(seen)
        return unit

    def _read(self, unit, path):
        rel = path[len(self.root):] if self.root and path.startswith(self.root) else path
        unit.items += [(s, k, v, f"{rel}:{n}") for s, k, v, n in parse_file(path)]


class Specifiers:
    """%-expansion for one unit (systemd.unit(5), SPECIFIERS)."""

    def __init__(self, unit, root="/"):
        root = root.rstrip("/")
        self.unit = unit
        stem = unit.name.rsplit(".", 1)[0]
        prefix = stem.partition("@")[0]
        inst = unit.instance or ""
        self.map = {
            "%": "%", "n": unit.name, "N": stem, "p": prefix, "P": unescape(prefix), "i": inst, "I": unescape(inst),
            "f": "/" + unescape(unit.instance if unit.instance else prefix).lstrip("/"), "j": prefix.rpartition("-")[2],
            "J": unescape(prefix.rpartition("-")[2]), "t": "/run", "S": "/var/lib", "C": "/var/cache", "L": "/var/log",
            "E": "/etc", "T": "/tmp", "V": "/var/tmp", "u": "root", "U": "0", "g": "root", "G": "0", "h": "/root",
            "s": "/bin/sh", "d": f"/run/credentials/{unit.name}", "D": "/usr/share", "y": unit.path or "",
            "Y": os.path.dirname(unit.path or ""),
        }
        self.root = root

    def _lazy(self, c):
        def read(path):
            try:
                with open(self.root + path) as f:
                    return f.read().strip()
            except OSError:
                return ""
        if c == "m":
            return read("/etc/machine-id")
        if c == "b":
            return read("/proc/sys/kernel/random/boot_id").replace("-", "")
        if c == "H":
            return read("/etc/hostname") or socket.gethostname()
        if c in "lq":
            return (read("/etc/hostname") or socket.gethostname()).partition(".")[0]
        if c == "v":
            return os.uname().release
        if c == "a":
            return {"x86_64": "x86-64", "aarch64": "arm64"}.get(os.uname().machine, os.uname().machine)
        if c in "oBMwWA":
            key = {"o": "ID", "w": "VERSION_ID", "B": "BUILD_ID", "W": "VARIANT_ID", "M": "IMAGE_ID", "A": "IMAGE_VERSION"}[c]
            m = re.search(rf'^{key}="?([^"\n]*)', read("/etc/os-release"), re.M)
            return m.group(1) if m else ""
        return None

    def __call__(self, text):
        def sub(m):
            c = m.group(1)
            v = self.map.get(c)
            if v is None:
                v = self._lazy(c)
            if v is None:
                raise UnitError(f"unknown specifier %{c}")
            return v
        return re.sub(r"%(.)", sub, text)
