#!/bin/sh
# Build ai-automations.app. Release by default; pass --debug for a quick
# unoptimized bundle.
set -eu
cd "$(dirname "$0")/.."

profile=release
if [ "${1:-}" = "--debug" ]; then
    profile=debug
fi

target_args=""
out="target"
if [ -n "${AI_AUTOMATIONS_TARGET:-}" ]; then
    rustup target add "$AI_AUTOMATIONS_TARGET" >/dev/null 2>&1 || true
    target_args="--target $AI_AUTOMATIONS_TARGET"
    out="target/$AI_AUTOMATIONS_TARGET"
fi

if [ "$profile" = release ]; then
    cargo build --locked --release $target_args
else
    cargo build --locked $target_args
fi

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
bundle="$PWD/target/ai-automations.app"
rm -rf "$bundle"
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources"
cp "$out/$profile/ai-automations" "$bundle/Contents/MacOS/ai-automations"

if [ -f assets/app-icon.icns ]; then
    cp assets/app-icon.icns "$bundle/Contents/Resources/app-icon.icns"
    icon_entry='<key>CFBundleIconFile</key><string>app-icon.icns</string>'
else
    icon_entry=''
fi

cat > "$bundle/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>AI Automations</string>
<key>CFBundleDisplayName</key><string>AI Automations</string>
<key>CFBundleIdentifier</key><string>com.nirajkhatiwada.ai-automations</string>
<key>CFBundleExecutable</key><string>ai-automations</string>
$icon_entry
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>$version</string>
<key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
<key>LSApplicationCategoryType</key><string>public.app-category.productivity</string>
<key>LSMinimumSystemVersion</key><string>11.0</string>
<key>NSHighResolutionCapable</key><true/>
<key>NSSupportsAutomaticGraphicsSwitching</key><true/>
</dict></plist>
PLIST

# Ad-hoc signature: Apple Silicon refuses to run unsigned binaries. This is not
# a Developer ID signature, so Gatekeeper still warns on other Macs.
codesign --force --sign - "$bundle"

printf '%s\n' "$bundle"
