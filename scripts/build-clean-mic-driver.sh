#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

out_dir="${1:-target}"
driver_bundle="$out_dir/AutomationsCleanMic.driver"
rm -rf "$driver_bundle"
mkdir -p "$driver_bundle/Contents/MacOS"

cp drivers/AutomationsCleanMic/Info.plist "$driver_bundle/Contents/Info.plist"

clang -O2 -Wall -Wextra -Werror \
    -bundle \
    -framework CoreFoundation \
    -framework CoreAudio \
    -o "$driver_bundle/Contents/MacOS/AutomationsCleanMic" \
    drivers/AutomationsCleanMic/CleanMicPlugIn.c

identity="${AUTOMATIONS_SIGN_IDENTITY:-}"
if [ -z "$identity" ]; then
    identity=$(security find-identity -v -p codesigning 2>/dev/null \
        | sed -n 's/.*"\(Apple Development:.*\)"/\1/p' | head -n 1)
fi
if [ -n "$identity" ]; then
    codesign --force --sign "$identity" "$driver_bundle"
else
    codesign --force --sign - "$driver_bundle"
fi

printf '%s\n' "$driver_bundle"
