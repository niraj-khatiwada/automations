#!/bin/sh
# Package target/Automations.app into a compressed disk image with the usual
# /Applications shortcut, so the installed app can be dragged in one step.
set -eu
cd "$(dirname "$0")/.."

app="$PWD/target/Automations.app"
if [ ! -d "$app" ]; then
    ./scripts/bundle-macos.sh
fi

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
dmg="$PWD/target/Automations-$version.dmg"
staging=$(mktemp -d "${TMPDIR:-/tmp}/automations-dmg.XXXXXX")
trap 'rm -rf "$staging"' EXIT HUP INT TERM

cp -R "$app" "$staging/Automations.app"
ln -s /Applications "$staging/Applications"

rm -f "$dmg"
diskutil image create from \
    --format UDZO \
    --volumeName "Automations" \
    "$staging" \
    "$dmg" >/dev/null

echo "$dmg"
