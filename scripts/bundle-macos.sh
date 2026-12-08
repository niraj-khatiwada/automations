#!/bin/sh
# Build the Automations app bundle. Release is the production channel; pass
# --debug for the unoptimized development channel. The two use different bundle
# identifiers and data folders so they never share permissions or settings.
set -eu
cd "$(dirname "$0")/.."

profile=release
app_name="Automations"
bundle_id="com.nirajkhatiwada.ai-automations"
if [ "${1:-}" = "--debug" ]; then
    profile=debug
    app_name="Automations Dev"
    bundle_id="com.nirajkhatiwada.ai-automations.dev"
fi

target_args=""
out="target"
if [ -n "${AUTOMATIONS_TARGET:-}" ]; then
    rustup target add "$AUTOMATIONS_TARGET" >/dev/null 2>&1 || true
    target_args="--target $AUTOMATIONS_TARGET"
    out="target/$AUTOMATIONS_TARGET"
fi

if [ "$profile" = release ]; then
    cargo build --locked --release $target_args
else
    cargo build --locked $target_args
fi

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
bundle="$PWD/target/$app_name.app"
rm -rf "$bundle"
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources"
cp "$out/$profile/ai-automations" "$bundle/Contents/MacOS/ai-automations"

driver_bundle=$(./scripts/build-clean-mic-driver.sh "$PWD/target")
cp -R "$driver_bundle" "$bundle/Contents/Resources/AutomationsCleanMic.driver"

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
<key>CFBundleName</key><string>$app_name</string>
<key>CFBundleDisplayName</key><string>$app_name</string>
<key>CFBundleIdentifier</key><string>$bundle_id</string>
<key>CFBundleExecutable</key><string>ai-automations</string>
$icon_entry
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>$version</string>
<key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
<key>CFBundleDevelopmentRegion</key><string>en</string>
<key>LSApplicationCategoryType</key><string>public.app-category.productivity</string>
<key>LSMinimumSystemVersion</key><string>11.0</string>
<key>LSMultipleInstancesProhibited</key><true/>
<key>NSSupportsAutomaticTermination</key><false/>
<key>NSSupportsSuddenTermination</key><false/>
<key>NSHumanReadableCopyright</key><string>MIT licensed. Built for personal automations.</string>
<key>NSHighResolutionCapable</key><true/>
<key>NSSupportsAutomaticGraphicsSwitching</key><true/>
<key>NSMicrophoneUsageDescription</key><string>Automations captures your microphone to denoise speech with fast-dpdfnet and expose a clean virtual microphone globally.</string>
<key>NSScreenCaptureUsageDescription</key><string>Automations mirrors a window you pin so it stays on top.</string>
</dict></plist>
PLIST

# Prefer a local Apple Development identity: unlike an ad-hoc signature it gives
# macOS a stable identity, so an Accessibility grant survives rebuilds. Fall
# back to ad-hoc when no identity exists (Apple Silicon still requires a
# signature to run).
identity="${AUTOMATIONS_SIGN_IDENTITY:-}"
if [ -z "$identity" ]; then
    identity=$(security find-identity -v -p codesigning 2>/dev/null \
        | sed -n 's/.*"\(Apple Development:.*\)"/\1/p' | head -n 1)
fi
if [ -n "$identity" ]; then
    codesign --force --sign "$identity" "$bundle/Contents/Resources/AutomationsCleanMic.driver"
    codesign --force --sign "$identity" --options runtime --entitlements assets/entitlements.plist "$bundle"
else
    codesign --force --sign - "$bundle/Contents/Resources/AutomationsCleanMic.driver"
    codesign --force --sign - --entitlements assets/entitlements.plist "$bundle"
fi

printf '%s\n' "$bundle"
