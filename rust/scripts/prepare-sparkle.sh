#!/bin/bash
# Run before loading any signing credentials. Only packaged macOS builds need Sparkle.
set -euo pipefail
cd "$(dirname "$0")/.."
version=2.11.1
sha=a2117a9371eae8058cee212525e16c0613b553ab068e66e70642e3b0a3ef9628
url="https://github.com/sparkle-project/Sparkle/releases/download/$version/Sparkle-for-Swift-Package-Manager.zip"
cache="$HOME/Library/Caches/org.swift.swiftpm/artifacts/https___github_com_sparkle_project_Sparkle_releases_download_${version//./_}_Sparkle_for_Swift_Package_Manager_zip"
out=target/nicegit-sparkle
mkdir -p target
stage="$(mktemp -d target/sparkle.XXXXXXXX)"
trap 'rm -rf "$stage"' EXIT
if [[ -f "$cache" ]]; then
    cp "$cache" "$stage/sparkle.zip"
else
    curl --disable --fail --silent --show-error --location --proto '=https' --proto-redir '=https' --retry 3 "$url" -o "$stage/sparkle.zip"
fi
echo "$sha  $stage/sparkle.zip" | shasum -a 256 -c -
ditto -x -k "$stage/sparkle.zip" "$stage/sdk"
sdk="$stage/sdk"
frameworks="$sdk/Sparkle.xcframework/macos-arm64_x86_64"
xcrun clang -arch arm64 -arch x86_64 -mmacosx-version-min=12.0 -dynamiclib -fobjc-arc -fblocks -Wall -Wextra -Werror \
    -F"$frameworks" -framework Foundation -framework AppKit -framework Sparkle \
    -Wl,-rpath,@loader_path -Wl,-install_name,@rpath/NiceGitUpdater.dylib \
    packaging/macos/NiceGitUpdater.m -o "$sdk/NiceGitUpdater.dylib"
xcrun swiftc -O packaging/macos/VerifyUpdate.swift -o "$sdk/verify-update"
mkdir -p "$out"
ditto "$frameworks/Sparkle.framework" "$out/Sparkle.framework"
cp "$sdk"/{NiceGitUpdater.dylib,verify-update,LICENSE} "$sdk/bin"/{generate_keys,sign_update} "$out/"
