#!/usr/bin/env python3
"""Check or refresh the Taoci snapshot from the Glaze source checkout."""

import argparse
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile


DESKTOP_PATHS = (
    "BUGS.md",
    "Cargo.toml",
    "Cargo.lock",
    "LICENSE-MIT",
    "apps",
    "assets",
    "crates",
    "data/login",
    "docs/x11.md",
    "packaging/sway",
    "scripts/build.sh",
    "scripts/vm",
    "tests",
    "themes",
    "vendor/smithay",
)


def git_paths(directory, *args):
    output = subprocess.check_output(["git", "-C", str(directory), *args, "-z"])
    return {Path(path) for path in os.fsdecode(output).split("\0") if path}


def main():
    release = Path(__file__).resolve().parents[1]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, default=release.parent / "glazede",
                        help="Glaze source checkout (default: sibling glazede directory)")
    parser.add_argument("--apply", action="store_true", help="Copy changed tracked sources from the source worktree")
    parser.add_argument("--replace", type=Path, action="append", default=[], metavar="PATH",
                        help="Allow replacement of a reviewed local edit, relative to glaze/")
    args = parser.parse_args()
    source = args.source.resolve()
    snapshot = release / "glaze"
    if source == snapshot:
        parser.error("Use a separate Glaze source checkout")

    source_root = subprocess.run(
        ["git", "-C", str(source), "rev-parse", "--show-toplevel"],
        capture_output=True, text=True,
    )
    if source_root.returncode or Path(source_root.stdout.rstrip()).resolve() != source:
        parser.error("--source must be the root of a Glaze Git checkout")

    tracked = git_paths(source, "ls-files")
    roots = tuple(Path(item) for item in DESKTOP_PATHS)
    selected = {path for path in tracked if any(root == path or root in path.parents for root in roots)}
    if not {Path("Cargo.toml"), Path("apps/glaze-shell/Cargo.toml")} <= selected:
        parser.error("The source checkout must contain the tracked Glaze workspace and shell")
    reviewed = set(args.replace)
    if reviewed - selected:
        parser.error("--replace paths must be tracked desktop sources relative to glaze/")
    release_tracked = git_paths(release, "ls-files")
    release_edits = git_paths(release, "diff", "--name-only") | git_paths(
        release, "diff", "--cached", "--name-only"
    )
    changed = []
    blockers = []
    for path in sorted(selected):
        src, dest = source / path, snapshot / path
        relative_dest = dest.relative_to(release)
        if not src.is_file() or src.resolve() != src:
            blockers.append(f"Source is missing or is not a regular file: {path}")
            continue
        if dest.resolve() != dest or dest.is_symlink() or (dest.exists() and not dest.is_file()):
            blockers.append(f"Destination is not a regular snapshot path: {relative_dest}")
            continue
        if (dest.is_file() and src.read_bytes() == dest.read_bytes()
                and not (src.stat().st_mode ^ dest.stat().st_mode) & stat.S_IXUSR):
            continue
        changed.append(path)
        if path not in reviewed and (relative_dest in release_edits or
                (dest.exists() and relative_dest not in release_tracked)):
            blockers.append(f"Review the independent release edit first: {relative_dest}")

    if blockers:
        print("\n".join(blockers), file=sys.stderr)
        return 1
    if changed and not args.apply:
        print("Release desktop snapshot differs:")
        print("\n".join(f"  glaze/{path}" for path in changed))
        return 1
    for path in changed:
        dest = snapshot / path
        dest.parent.mkdir(parents=True, exist_ok=True)
        # Replace the directory entry so hardlinks and interrupted copies are safe.
        with tempfile.TemporaryDirectory(dir=dest.parent) as temporary:
            staged = Path(temporary) / dest.name
            shutil.copy2(source / path, staged)
            staged.replace(dest)
        print(f"Updated glaze/{path}")
    print("Release desktop sources match the Glaze checkout.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
