#!/bin/sh
# Create a fresh copy of the demo project as its own git repository.
# Usage: make-demo-repo.sh <target-dir>
set -e
target="$1"
[ -n "$target" ] || { echo "usage: $0 <target-dir>" >&2; exit 2; }
mkdir -p "$(dirname "$target")"
cp -R "$(dirname "$0")/demo-repo" "$target"
cd "$target"
git init -q -b main
git add -A
git -c user.name=demo -c user.email=demo@example.invalid commit -qm "demo: calculator with an intentional division bug"
echo "created $target at $(git rev-parse --short HEAD)"
