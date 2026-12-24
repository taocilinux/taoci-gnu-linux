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


def packages():
    """(name, version, file that sets it, directory with its content)"""
    for f in git("ls-files", "*DEBIAN/control", "packages/*/build-deb.sh").splitlines():
        text = open(f, encoding="utf-8").read()
        name = re.search(r"^Package: (\S+)", text, re.M)[1]
        version = re.search(r"^Version: (\S+)", text, re.M)[1]
        if tag := re.search(r":-v?([0-9.]+)\}", text):  # ${TAG#v}-1taoci2, with TAG's default
            version = version.replace("${TAG#v}", tag[1])
        yield name, version, f, os.path.dirname(f).removesuffix("/DEBIAN")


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


for name, version, f, tree in sorted(packages()):
    # The merge that brought the version to this branch, the date that counts for publishing it.
    since, at = git("log", "--first-parent", "-1", "--format=%H %ct", "-G^Version:", "--", f).split()
    age = time.time() - int(at)
    where = {"/apt": (apt.get(name), DAY), "current": (release.get(name), 2 * DAY)}
    if where["current"][0] is None or newer(version, where["current"][0]):
        frozen = frozen if frozen is not None else index("taoci/dists/current")  # large, so only when needed
        if name in frozen and (where["current"][0] is None or newer(frozen[name], where["current"][0])):
            where["current"] = (frozen[name], 2 * DAY)
    print(f"{name} {version}: " + ", ".join(f"{k} {v or 'nothing'}" for k, (v, _) in where.items()))
    for k, (v, grace) in where.items():
        if (v is None or newer(version, v)) and age > grace:
            bad(f"{name} {version} is in git for {age / DAY:.1f} days, {k} still has {v or 'no such package'}")
    if git("diff", "--name-only", since, "HEAD", "--", tree):
        bad(f"{name} changed after {version} was set in {since[:7]}, it needs a new version")
sys.exit(failed)
