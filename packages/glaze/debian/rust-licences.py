#!/usr/bin/python3
"""Write the licence notices of the Rust crates linked into the Glaze programs.

Usage: rust-licences.py OUTPUT CARGO_ARGS...   (CARGO_ARGS select the workspace packages, as for cargo build)

One line per crate with its licence and copyright holders, then every licence text once. Texts are compared without
their copyright lines, so the many copies of the MIT licence become one.
"""
import glob
import os
import re
import subprocess
import sys

out, core = sys.argv[1], sys.argv[2:]
crates = {}
for args in (core, ["--manifest-path", "apps/glaze-shell/Cargo.toml"], ["--manifest-path", "apps/glaze-settings/Cargo.toml"]):
    tree = subprocess.run(
        ["cargo", "tree", "--locked", "--edges", "normal", "--prefix", "none", "--format", "{p}\t{l}", *args],
        check=True, capture_output=True, text=True).stdout
    for line in filter(None, tree.splitlines()):
        package, licence = line.removesuffix(" (*)").split("\t")  # (*) marks a crate that was listed before
        name, version, *rest = package.split(" ", 2)
        path = re.search(r"\((/.*)\)", rest[0]) if rest else None
        if path and "/vendor/" not in path[1]:
            continue  # Glaze's own crates
        crates[name, version.lstrip("v")] = (licence, path[1] if path else None)

texts, listing, missing = {}, [], []
for (name, version), (licence, path) in sorted(crates.items()):
    if not licence:
        sys.exit(f"{name} {version} names no licence")
    if not path:
        path = glob.glob(f"{os.environ['CARGO_HOME']}/registry/src/*/{glob.escape(name)}-{glob.escape(version)}")[0]
    holders = []
    files = [f for f in sorted(os.listdir(path)) if re.match(r"(?i)(licen[cs]e|copying|copyright|notice|unlicense)", f)]
    for file in files:
        file = os.path.join(path, file)
        for f in sorted(glob.glob(f"{glob.escape(file)}/*")) if os.path.isdir(file) else [file]:
            if not os.path.isfile(f):
                continue
            body = []
            for line in open(f, encoding="utf-8", errors="replace"):
                if re.match(r"\W*(copyright\b.*(\d{4}|\(c\)|©)|(\(c\)|©) )", line, re.I) and "[yyyy]" not in line:
                    holders.append(" ".join(line.strip(" \t\r\n#*/;").split()))
                else:
                    body.append(line.rstrip())
            key = re.sub(r"\W+", " ", " ".join(body)).strip().lower()
            if key and "apache license version 2 0 january 2004" not in key[:120]:
                texts.setdefault(key, ("\n".join(body).strip("\n"), []))[1].append(f"{name} {version}")
    if not files:
        missing.append(f"{name} {version}")
    listing.append(f"{name} {version}: {licence}" + "".join(f"\n    {h}" for h in dict.fromkeys(holders)))

with open(out, "w", encoding="utf-8") as f:
    f.write("\n\nRust crates linked into the programs, from https://crates.io\n" + "-" * 61 + "\n\n")
    f.write("\n".join(listing))
    f.write("\n\nThe Apache License 2.0 is in /usr/share/common-licenses/Apache-2.0. The other licence texts the crates ship follow.\n")
    for text, users in texts.values():
        f.write("\n" + "-" * 61 + "\n" + ", ".join(dict.fromkeys(users)) + "\n\n" + text + "\n")
print(f"{len(crates)} crates, {len(texts)} licence texts, no licence file in: {', '.join(missing) or 'none'}")
