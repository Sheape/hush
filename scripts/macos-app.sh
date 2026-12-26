#!/bin/sh
# Builds dist/hush.app, with the `hush` command inside so that the app can start the
# daemon. macOS shows notifications and an icon only for an app like this.
#
#     scripts/macos-app.sh && open dist/hush.app
#
# It is signed for this machine only. macOS sees each build as a new program, so it
# asks again about the keychain. Set SIGN to a certificate's name to avoid that.
set -eu
cd "$(dirname "$0")/.."

version=$(scripts/release-version)
built=${CARGO_TARGET_DIR:-target}/release
app=dist/hush.app
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

cargo build --locked --release -p hush-app -p hush
cargo run --locked --quiet --release -p hush-avatar --example icon -- "$work/icon.png"

mkdir "$work/icon.iconset"
for size in 16 32 128 256 512; do
    double=$((size * 2))
    sips -z $size $size "$work/icon.png" --out "$work/icon.iconset/icon_${size}x$size.png" >/dev/null
    sips -z $double $double "$work/icon.png" --out "$work/icon.iconset/icon_${size}x$size@2x.png" >/dev/null
done

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
iconutil --convert icns "$work/icon.iconset" --output "$app/Contents/Resources/hush.icns"
cp crates/hush-app/assets/fonts/*-OFL.txt "$app/Contents/Resources/"
cp LICENSE "$app/Contents/Resources/"
cp "$built/hush-app" "$built/hush" "$app/Contents/MacOS/"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>hush</string>
    <key>CFBundleDisplayName</key><string>hush</string>
    <key>CFBundleIdentifier</key><string>dev.hush.app</string>
    <key>CFBundleExecutable</key><string>hush-app</string>
    <key>CFBundleIconFile</key><string>hush</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
    <key>LSMinimumSystemVersion</key><string>13.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSLocalNetworkUsageDescription</key><string>hush connects to the machines you add.</string>
</dict>
</plist>
PLIST
plutil -lint -s "$app/Contents/Info.plist"
codesign --force --sign "${SIGN:--}" "$app/Contents/MacOS/hush"
codesign --force --sign "${SIGN:--}" "$app"
codesign --verify --strict "$app"
echo "Built $app"
