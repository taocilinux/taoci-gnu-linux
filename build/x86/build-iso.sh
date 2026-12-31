#!/usr/bin/env bash
# Build the Taoci GNU/Linux x86_64 live ISO.
#
#   build/x86/build-iso.sh [--light] [--keep-work] [--no-cache]
#
# On the HOST (any Linux, WSL2, Git Bash with Docker Desktop): builds the Docker image `taoci-builder` from
# build/x86/Dockerfile, then runs this same script inside it with `docker run --privileged`.
# Inside the container (--in-container, done for you): runs live-build. Glaze and the Taoci apps are installed from the Taoci archive.
#
# Output: ./out/taoci-gnulinux-amd64[-light].iso and ./out/<iso>.sha256   (./out is relative to the repo root).
# Environment: TAOCI_KERNEL_DEBS (dir with kernel/build-kernel.sh output, baked in instead of the Taoci archive's kernel),
#   TAOCI_DINIT_DEBS (dir with packages/taoci-dinit/build-deb.sh output, instead of the archive's dinit packages),
#   TAOCI_KERNEL=stock (Debian's kernel instead of the Taoci kernel), TAOCI_OUT (output dir), TAOCI_ISO_VARIANT=light (same as --light), TAOCI_DOCKER (docker command, default: docker)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
LIGHT=0; KEEP=0; NOCACHE=0; INSIDE=0
[ "${TAOCI_ISO_VARIANT:-}" = light ] && LIGHT=1
for a in "$@"; do
  case "$a" in
    --light) LIGHT=1 ;;
    --keep-work) KEEP=1 ;;
    --no-cache) NOCACHE=1 ;;
    --in-container) INSIDE=1 ;;
    -h|--help) sed -n '2,13p' "$0"; exit 0 ;;
    *) echo "unknown argument: $a" >&2; exit 2 ;;
  esac
done
log() { printf '\n\033[1;34m[taoci-iso]\033[0m %s\n' "$*"; }

# --------------------------------------------------------------------------------------------- host side
if [ "$INSIDE" = 0 ]; then
  DOCKER="${TAOCI_DOCKER:-docker}"
  OUT="${TAOCI_OUT:-$ROOT/out}"
  command -v "$DOCKER" >/dev/null || { echo "docker not found (install Docker Desktop with the WSL2 backend, or docker.io on Linux)" >&2; exit 1; }
  mkdir -p "$OUT"
  log "building the builder image (linux/amd64); first run takes a few minutes"
  bargs=(); [ "$NOCACHE" = 1 ] && bargs+=(--no-cache)
  "$DOCKER" build --platform linux/amd64 ${bargs[@]+"${bargs[@]}"} -t taoci-builder "$ROOT/build/x86"
  log "running the build (privileged: live-build needs to mount filesystems). Expect 20-60 minutes."
  # Source is mounted read-only and copied inside, so Windows/NTFS bind-mount quirks never touch the build.
  # A named volume keeps the work tree between runs. The work volume is per checkout: two
  # checkouts sharing one wiped each other's tree and ISO mid-build (TAOCI_WORK_VOLUME picks a name; list them with
  # docker volume ls -f name=taoci-work, remove one to reset).
  VOL="${TAOCI_WORK_VOLUME:-taoci-work-$(printf %s "$ROOT" | cksum | cut -d' ' -f1)}"
  if [ -n "$("$DOCKER" ps -q -f "name=^$VOL$")" ]; then
    echo "a build of this checkout is already running (container $VOL); wait for it or: $DOCKER rm -f $VOL" >&2; exit 1
  fi
  log "work volume: $VOL"
  "$DOCKER" run --rm --privileged --platform linux/amd64 --name "$VOL" \
    -v "$ROOT":/src:ro \
    -v "$OUT":/out \
    -v "$VOL":/work \
    ${TAOCI_KERNEL_DEBS:+-v "$TAOCI_KERNEL_DEBS":/kernel-debs:ro -e TAOCI_KERNEL_DEBS=/kernel-debs} \
    ${TAOCI_DINIT_DEBS:+-v "$TAOCI_DINIT_DEBS":/dinit-debs:ro -e TAOCI_DINIT_DEBS=/dinit-debs} \
    -e TAOCI_KERNEL="${TAOCI_KERNEL:-taoci}" \
    -e TAOCI_ISO_VARIANT="$([ "$LIGHT" = 1 ] && echo light)" -e TAOCI_KEEP="$KEEP" -e TAOCI_SQUASHFS_COMP -e TAOCI_SQUASHFS_LEVEL \
    taoci-builder bash /src/build/x86/build-iso.sh --in-container
  log "done: $OUT"
  ls -l "$OUT" | sed 's/^/    /'
  exit 0
fi

# ---------------------------------------------------------------------------------------- container side
[ "$(id -u)" = 0 ] || { echo "--in-container must run as root" >&2; exit 1; }
[ "$(dpkg --print-architecture)" = amd64 ] || { echo "builder must be amd64 (got $(dpkg --print-architecture)); use --platform linux/amd64" >&2; exit 1; }
SRC=/src; WORK=/work/tree; OUT=/out
[ -d "$SRC/glaze" ] || { echo "$SRC/glaze missing: mount the repo at /src" >&2; exit 1; }
[ "${TAOCI_KEEP:-0}" = 1 ] && KEEP=1
mkdir -p "$OUT" /work

log "copying sources to $WORK"
mkdir -p "$WORK"
rsync -a --delete --exclude .git --exclude 'target' --exclude 'out' --exclude '__pycache__' --exclude '*.pyc' \
  "$SRC/" "$WORK/"
# ---- stage the tree into the live-build config and build the ISO
log "live-build (amd64)"
IMG="$WORK/glaze/packaging/taocilinux/image"
bash "$IMG/stage.sh"
# dpkg forces every package to the disk, and on a busy disk that was most of the build time. A volatile overlay skips
# it: after a crash the work tree is worthless, and it is rebuilt from nothing anyway.
rm -rf /work/iso /work/upper /work/overlay-work; mkdir -p /work/empty /work/upper /work/overlay-work /work/build
mount -t overlay -o volatile,lowerdir=/work/empty,upperdir=/work/upper,workdir=/work/overlay-work taoci-build /work/build ||
  echo "no volatile overlay here, building without it (slower)" >&2
export TAOCI_ARCH=amd64 TAOCI_ISO_WORK=/work/build/iso TAOCI_ISO_OUT="$OUT" TAOCI_NO_LOCK=1 TAOCI_MIN_FREE_GB=14
bargs=(); [ "$LIGHT" = 1 ] && bargs+=(--light); [ "$KEEP" = 1 ] && bargs+=(--keep)
bash "$IMG/build.sh" ${bargs[@]+"${bargs[@]}"}
log "ISO written to $OUT"
