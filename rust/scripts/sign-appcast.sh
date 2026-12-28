#!/bin/bash
# Sign only the final DMG, after notarization and stapling. Local signing
# asks Sparkle to use Keychain directly, without creating a private key file.
set -euo pipefail
# Keep the signing credential out of child environments.
key="${SPARKLE_PRIVATE_KEY:-}"
unset SPARKLE_PRIVATE_KEY
cd "$(dirname "$0")/.."
app="${1:-$PWD/dist/NiceGit.app}"
out="${2:-$PWD/dist}"
plist="$app/Contents/Info.plist"
sdk=target/nicegit-sparkle
version="$(plutil -extract CFBundleVersion raw "$plist")"
identifier="$(plutil -extract CFBundleIdentifier raw "$plist")"
public="$(plutil -extract SUPublicEDKey raw "$plist")"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo 'Expected a stable release version.' >&2; exit 1; }
[[ "$identifier" == app.nicegit.desktop ]] || { echo 'Wrong application identifier.' >&2; exit 1; }
[[ "$version" == "${VERSION:-$version}" ]] || exit 1
name="NiceGit-$version-macos-universal.dmg"
url="https://github.com/daniaalnadir/NiceGit/releases/download/v$version/$name"
archive="$out/$name"
[[ -s "$archive" ]] || exit 1
sign() {
    if [[ -n "$key" ]]; then
        printf '%s\n' "$key" | "$sdk/sign_update" --ed-key-file - "$@"
    elif [[ -z "${CI:-}" ]]; then
        "$sdk/sign_update" --account org.macmanager.MacManager "$@"
    else
        echo 'Set SPARKLE_PRIVATE_KEY in the NiceGit release environment.' >&2
        exit 1
    fi
}
signature="$(sign -p "$archive")"
"$sdk/verify-update" "$public" "$signature" "$archive"
stage="$(mktemp -d "$out/feed.XXXXXXXX")"
trap 'rm -rf "$stage"' EXIT
feed="$stage/appcast.xml"
cat > "$feed" <<XML
<?xml version="1.0" encoding="utf-8"?>
<rss version="2.0" xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
  <channel>
    <title>NiceGit</title>
    <sparkle:bundleIdentifier>$identifier</sparkle:bundleIdentifier>
    <item>
      <title>NiceGit $version</title>
      <sparkle:version>$version</sparkle:version>
      <sparkle:shortVersionString>$version</sparkle:shortVersionString>
      <sparkle:minimumSystemVersion>12.0</sparkle:minimumSystemVersion>
      <link>https://github.com/daniaalnadir/NiceGit/releases/tag/v$version</link>
      <enclosure url="$url" length="$(stat -f %z "$archive")"
        type="application/octet-stream" sparkle:edSignature="$signature"/>
    </item>
  </channel>
</rss>
XML
sign "$feed"
sign --verify "$feed"
mv "$feed" "$out/appcast.xml"
