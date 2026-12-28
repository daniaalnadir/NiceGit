#!/bin/bash
# Embed the verified framework and sign nested code from the inside out.
set -euo pipefail
cd "$(dirname "$0")/.."
app="${1:?pass the absolute path to the staged .app}"
sdk=target/nicegit-sparkle
framework="$app/Contents/Frameworks/Sparkle.framework"
bridge="$app/Contents/Frameworks/NiceGitUpdater.dylib"
mkdir -p "$app/Contents/Frameworks"
ditto "$sdk/Sparkle.framework" "$framework"
cp "$sdk/NiceGitUpdater.dylib" "$bridge"
cp "$sdk/LICENSE" "$app/Contents/Resources/Sparkle-LICENSE"
helpers="$framework/Versions/B"
for part in "$helpers"/XPCServices/*.xpc "$helpers/Autoupdate" "$helpers/Updater.app" "$framework" "$bridge"; do
    if [[ -n "${MACOS_SIGN_IDENTITY:-}" ]]; then
        codesign --force --options runtime --timestamp --sign "$MACOS_SIGN_IDENTITY" "$part"
    else
        codesign --force --sign - "$part"
    fi
done
