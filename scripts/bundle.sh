#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

# macOS ties permission grants to the signing certificate, so a Developer ID keeps a
# local build's grants the same as a release's. Fall back to the local certificate.
developer_id() {
    security find-identity -v -p codesigning 2>/dev/null |
        awk -F'"' '/"Developer ID Application: / && !found { print $2; found = 1 }' || true
}

VERSION="${VERSION:-0.10.0-alpha.1}"
BUILD="${BUILD:-1}"
IDENTITY="${IDENTITY:-$(developer_id)}"
IDENTITY="${IDENTITY:-Sander Local Signing}"
TIMESTAMP="${TIMESTAMP:---timestamp=none}"
PROFILE=release
CARGO_FLAGS=(--release)
if [[ "${1:-}" == "--debug" ]]; then
    PROFILE=debug
    CARGO_FLAGS=()
elif [[ "${1:-}" == "--soak" ]]; then
    PROFILE=soak
    CARGO_FLAGS=(--profile soak)
fi

PKGS=(-p gary -p garyd -p gary-launcher -p gary-theme)
if command -v mbx >/dev/null 2>&1; then
    mbx build "${CARGO_FLAGS[@]}" "${PKGS[@]}"
elif command -v mise >/dev/null 2>&1; then
    mise exec -- cargo build "${CARGO_FLAGS[@]}" "${PKGS[@]}"
else
    cargo build "${CARGO_FLAGS[@]}" "${PKGS[@]}"
fi

APP=build/Gary.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "target/$PROFILE/gary" "$APP/Contents/MacOS/gary"
cp "target/$PROFILE/garyd" "$APP/Contents/MacOS/garyd"
cp "target/$PROFILE/gary-launcher" "$APP/Contents/MacOS/gary-launcher"
cp "target/$PROFILE/gary-theme" "$APP/Contents/MacOS/gary-theme"
cp Resources/Info.plist "$APP/Contents/Info.plist"
plutil -replace CFBundleShortVersionString -string "$VERSION" "$APP/Contents/Info.plist"
plutil -replace CFBundleVersion -string "$BUILD" "$APP/Contents/Info.plist"
cp Resources/theme.json Resources/Gary.icns scripts/install.sh "$APP/Contents/Resources/"

mkdir -p "$APP/Contents/Resources/mediaremote-adapter"
cp Vendor/mediaremote-adapter/bin/mediaremote-adapter.pl Vendor/mediaremote-adapter/LICENSE \
    "$APP/Contents/Resources/mediaremote-adapter/"
if [[ -d "$HOME/Applications/Gary.app/Contents/Frameworks/MediaRemoteAdapter.framework" ]]; then
    mkdir -p "$APP/Contents/Frameworks"
    cp -R "$HOME/Applications/Gary.app/Contents/Frameworks/MediaRemoteAdapter.framework" \
        "$APP/Contents/Frameworks/"
fi

for helper in garyd gary-launcher gary-theme; do
    codesign --force --options runtime "$TIMESTAMP" --sign "$IDENTITY" \
        --identifier com.sndrgrdn.gary \
        --entitlements Resources/Gary.entitlements "$APP/Contents/MacOS/$helper"
done
codesign --force --options runtime "$TIMESTAMP" --sign "$IDENTITY" \
    --entitlements Resources/Gary.entitlements "$APP"
echo "built $APP ($PROFILE, $VERSION build $BUILD)"