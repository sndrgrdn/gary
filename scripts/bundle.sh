#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

# macOS ties permission grants to the signing certificate, so a Developer ID keeps a
# local build's grants the same as a release's. Fall back to the local certificate.
developer_id() {
    security find-identity -v -p codesigning 2>/dev/null |
        awk -F'"' '/"Developer ID Application: / && !found { print $2; found = 1 }' || true
}

workspace_version() {
    awk -F'"' '/^\[workspace\.package\]/{in_pkg=1; next} /^\[/{in_pkg=0} in_pkg && /^version *=/{print $2; exit}' Cargo.toml
}

VERSION="${VERSION:-$(workspace_version)}"
BUILD="${BUILD:-1}"
IDENTITY="${IDENTITY:-$(developer_id)}"
IDENTITY="${IDENTITY:-Sander Local Signing}"
TIMESTAMP="${TIMESTAMP:---timestamp=none}"
PROFILE=soak
CARGO_FLAGS=(--profile soak)
case "${1:-}" in
    ""|--soak) ;;
    --release)
        PROFILE=release
        CARGO_FLAGS=(--release)
        ;;
    --debug)
        PROFILE=debug
        CARGO_FLAGS=()
        ;;
    *)
        echo "usage: scripts/bundle.sh [--soak|--release|--debug]" >&2
        exit 2
        ;;
esac

cargo build "${CARGO_FLAGS[@]}" -p gary -p garyd

APP=build/Gary.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "target/$PROFILE/gary" "$APP/Contents/MacOS/gary"
cp "target/$PROFILE/garyd" "$APP/Contents/MacOS/garyd"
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

codesign --force --options runtime "$TIMESTAMP" --sign "$IDENTITY" \
    --identifier com.sndrgrdn.gary \
    --entitlements Resources/Garyd.entitlements "$APP/Contents/MacOS/garyd"
codesign --force --options runtime "$TIMESTAMP" --sign "$IDENTITY" \
    --entitlements Resources/Gary.entitlements "$APP"
echo "built $APP ($PROFILE, $VERSION build $BUILD)"