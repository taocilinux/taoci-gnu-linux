#!/usr/bin/env python3
"""Fail when a package version in git has not reached the APT repository.

    scripts/check-published.py [--url https://repo.taocilinux.org]

Checks the packages whose version is written down here (DEBIAN/control trees and packages/*/build-deb.sh):
  1. /apt suite forky must have the version a day after it reached this branch (published by taoci-apt);
  2. the release installed systems read (/taoci, current*) must have it a day later (copied by a daily job);
  3. a package must not change without a new version, nobody would get the change.
Needs the full git history and dpkg.
"""
import argparse, gzip, os, re, subprocess, sys, time, urllib.request

DAY = 86400
ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
ap.add_argument("--url", default="https://repo.taocilinux.org")
url = ap.parse_args().url.rstrip("/")
os.chdir(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))


def git(*args):
    return subprocess.run(["git", *args], check=True, capture_output=True, text=True).stdout.strip()


def newer(a, b):
    return subprocess.run(["dpkg", "--compare-versions", a, "gt", b]).returncode == 0


def index(suite):
    """{package: newest version} of a suite, amd64 (which lists the arch:all packages too)."""
    found, name = {}, None
    # Cloudflare answers 403 to urllib's own user agent.
    req = urllib.request.Request(f"{url}/{suite}/main/binary-amd64/Packages.gz", headers={"User-Agent": "check-published"})
    with urllib.request.urlopen(req, timeout=60) as r:
        for line in gzip.open(r, "rt", encoding="utf-8"):
            if line.startswith("Package: "):
                name = line[9:].strip()
            elif line.startswith("Version: "):
                v = line[9:].strip()
                if name not in found or newer(v, found[name]):
                    found[name] = v
    return found


def field(text, name):
    value = re.search(rf"^{name}: (\S+)", text, re.M)[1]
    tag = re.search(r":-v?([0-9.]+)\}", text)  # ${TAG#v}-1taoci2, with TAG's default
    return value.replace("${TAG#v}", tag[1]) if tag else value


def history(f):
    """[(commit, time, version)] of the merges that set the version in f, newest first."""
    for line in git("log", "--first-parent", "--format=%H %ct", "-G^Version:", "--", f).splitlines():
        commit, at = line.split()
        yield commit, int(at), field(git("show", f"{commit}:{f}"), "Version")


def ahead(changes, published):
    """Days since git first had a version newer than the published one, 0 when it has none."""
    start = time.time()
    for _, at, version in changes:
        if published and not newer(version, published):
            break
        start = at
    return (time.time() - start) / DAY


if git("rev-parse", "--is-shallow-repository") == "true":
    sys.exit("needs the full history (fetch-depth: 0)")
apt = index("apt/dists/forky")
release = {}
for s in ("current-security", "current-updates"):
    for p, v in index(f"taoci/dists/{s}").items():
        if p not in release or newer(v, release[p]):
            release[p] = v
frozen = None
failed = False


def bad(text):
    global failed
    failed = True
    print(("::error::" if os.environ.get("GITHUB_ACTIONS") else "") + text)


for f in git("ls-files", "*DEBIAN/control", "packages/*/build-deb.sh").splitlines():
    name = field(open(f, encoding="utf-8").read(), "Package")
    changes = list(history(f))
    commit, _, version = changes[0]
    current = release.get(name)
    if current is None or newer(version, current):
        frozen = frozen if frozen is not None else index("taoci/dists/current")  # large, so only when needed
        if name in frozen and (current is None or newer(frozen[name], current)):
            current = frozen[name]
    print(f"{name} {version}: /apt {apt.get(name, 'nothing')}, current {current or 'nothing'}")
    for where, published, grace in (("/apt", apt.get(name), 1), ("current", current, 2)):
        if (days := ahead(changes, published)) > grace:
            bad(f"{name} {version}: {where} has {published or 'no such package'}, behind git for {days:.0f} days")
    if git("diff", "--name-only", commit, "HEAD", "--", os.path.dirname(f).removesuffix("/DEBIAN")):
        bad(f"{name} changed after {version} was set in {commit[:7]}, it needs a new version")
sys.exit(failed)
