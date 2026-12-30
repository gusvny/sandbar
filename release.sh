#!/usr/bin/env bash
set -euo pipefail

repo=${SANDBAR_RELEASE_REPO:-$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)}
version=
gate=0
gateway=
do_use=0
do_shortcut=0
dry_run=0

usage() {
  cat <<'EOF'
usage: release.sh <version> [--gate] [--gateway-repo <dir>]
                             [--use] [--shortcut] [--dry-run]

  <version>            X.Y.Z; names the tag v<version> and the release directory
  --gate               run ./verify.sh once when this tree has no green landing record
  --gateway-repo <dir> the gateway checkout, clean and on its branch
                       (default: ../sandbar-gateway)
  --use                select the release afterwards; it takes effect at the next start
  --shortcut           write the Dock bundle for the selected release
  --dry-run            run every check, tag and build nothing
  -h, --help           this text

The cut is `sandbar release cut`: it trusts the landing gate's green record for this tree,
tags v<version>, builds the control plane, the front-end and the gateway from that tag into
the persistent cache, writes NOTES.md and MANIFEST.json, and
smokes the result. Nothing is selected by it: `--use` writes releases/current, which the
next start reads.
EOF
}

die() {
  printf 'release: %s\n' "$*" >&2
  exit 1
}

while [ $# -gt 0 ]; do
  case $1 in
    -h|--help) usage; exit 0 ;;
    --gate) gate=1 ;;
    --use) do_use=1 ;;
    --shortcut) do_shortcut=1 ;;
    --dry-run) dry_run=1 ;;
    --gateway-repo)
      [ $# -ge 2 ] || die "--gateway-repo needs a directory"
      gateway=$2
      shift
      ;;
    -*)
      usage >&2
      die "unknown option $1"
      ;;
    *)
      [ -z "$version" ] || die "one version, not two: $version and $1"
      version=$1
      ;;
  esac
  shift
done

[ -n "$version" ] || { usage >&2; exit 2; }
printf '%s' "$version" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || die "version $version is not X.Y.Z"

command -v sandbar >/dev/null 2>&1 || die "the sandbar CLI is not on PATH (cargo build --release in this repository makes one)"
[ -d "$repo" ] || die "$repo is not a directory"
top=$(git -C "$repo" rev-parse --show-toplevel 2>/dev/null || true)
[ -n "$top" ] || die "$repo is not a git checkout"
[ "$top" = "$(cd "$repo" && pwd -P)" ] || die "$repo is not the top level of its checkout ($top)"

branch=$(git -C "$repo" symbolic-ref -q --short HEAD || true)
[ "$branch" = main ] || die "the checkout is on ${branch:-no branch}, not main"
[ -z "$(git -C "$repo" status --porcelain)" ] || die "the checkout has uncommitted changes; commit or stash them first"
if git -C "$repo" rev-parse --verify --quiet "refs/tags/v$version" >/dev/null; then
  die "tag v$version already exists"
fi

[ -n "$gateway" ] || gateway=$(cd "$repo/.." && pwd)/sandbar-gateway
[ -f "$gateway/Cargo.toml" ] || die "no Cargo.toml in the gateway repository $gateway (--gateway-repo)"
[ -z "$(git -C "$gateway" status --porcelain 2>/dev/null || true)" ] || die "the gateway checkout $gateway has uncommitted changes; the cut would build its HEAD, not what you tested"

head=$(git -C "$repo" rev-parse HEAD)
gw_head=$(git -C "$gateway" rev-parse HEAD)
printf 'release: v%s from sandbar %s and gateway %s\n' "$version" "${head:0:12}" "${gw_head:0:12}"

cut=(sandbar release cut --version "$version" --gateway-repo "$gateway")
if [ $gate = 1 ]; then cut+=(--gate); fi

if [ $dry_run = 1 ]; then
  printf 'release: checks passed; nothing was tagged or built. Would run:\n  %s\n' "${cut[*]}"
  if [ $do_use = 1 ]; then printf '  %s\n' "sandbar release use $version"; fi
  if [ $do_shortcut = 1 ]; then printf '  %s\n' "sandbar release shortcut"; fi
  exit 0
fi

"${cut[@]}"
printf 'release: v%s is cut\n' "$version"

if [ $do_use = 1 ]; then
  sandbar release use "$version"
else
  printf 'release: not selected; run `sandbar release use %s` when it should start\n' "$version"
fi

if [ $do_shortcut = 1 ]; then
  sandbar release shortcut
fi

printf 'release: next start reads releases/current; `sandbar up` starts it\n'
