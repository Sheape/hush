#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

if [ "$#" -gt 1 ] || { [ "$#" = 1 ] && [ "$1" != --unsigned ]; }; then
    echo 'Usage: scripts/android-apk.sh [--unsigned]' >&2
    exit 1
fi
if [ -n "${CI:-}" ] && [ "$#" = 0 ]; then
    echo 'Use --unsigned in CI. Sign locally with a key you keep.' >&2
    exit 1
fi
sdk=${ANDROID_HOME:-$HOME/Library/Android/sdk}
newest() { ls -d "$1"/* 2>/dev/null | sort -V | tail -1; }
ndk=${ANDROID_NDK_HOME:-$(newest "$sdk/ndk")}
tools=${ANDROID_BUILD_TOOLS:+$sdk/build-tools/$ANDROID_BUILD_TOOLS}
tools=${tools:-$(newest "$sdk/build-tools")}
platform=${ANDROID_PLATFORM:+$sdk/platforms/$ANDROID_PLATFORM}
android=${platform:-$(newest "$sdk/platforms")}/android.jar
clang=$(newest "$ndk/toolchains/llvm/prebuilt")/bin
[ -x "$clang/aarch64-linux-android26-clang" ] && [ -f "$android" ] && [ -x "$tools/aapt2" ] || {
    echo "The Android SDK in $sdk lacks an NDK, build tools or a platform." >&2
    echo 'Install them in Android Studio, or set ANDROID_HOME.' >&2
    exit 1
}
[ -d "$(rustc --print target-libdir --target aarch64-linux-android)" ] || {
    echo 'Rust cannot build for Android yet. Run: rustup target add aarch64-linux-android' >&2
    exit 1
}
version=$(scripts/release-version)
code=$(python3 -c '
import sys
major, minor, patch = map(int, sys.argv[1].split("."))
if major >= 2100 or minor >= 1000 or patch >= 1000:
    sys.exit("Workspace version exceeds Android versionCode limits.")
print(major * 1000000 + minor * 1000 + patch + 1)
' "$version")

export CC_aarch64_linux_android="$clang/aarch64-linux-android26-clang"
export CXX_aarch64_linux_android="$clang/aarch64-linux-android26-clang++"
export AR_aarch64_linux_android="$clang/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CC_aarch64_linux_android"
cargo rustc --locked --release -p hush-android --lib --crate-type cdylib --target aarch64-linux-android
target=${CARGO_TARGET_DIR:-target}

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p dist "$work/apk/lib/arm64-v8a" "$work/res/drawable-nodpi" "$work/assets/fonts" \
    "$work/gen" "$work/classes"
lib=lib/arm64-v8a/libhush_android.so
"$clang/llvm-strip" -o "$work/apk/$lib" "$target/aarch64-linux-android/release/libhush_android.so"
"$clang/llvm-readelf" -h "$work/apk/$lib" | grep -q 'Machine:.*AArch64'

port=$(cargo metadata --locked --format-version 1 --filter-platform aarch64-linux-android |
    python3 -c 'import json, pathlib, sys
pkg, = (p for p in json.load(sys.stdin)["packages"] if p["name"] == "gpui-mobile")
print(pathlib.Path(pkg["manifest_path"]).parent)')
cp "$port/example/android/gradle/app/src/main/assets/fonts/NotoColorEmoji.ttf" "$work/assets/fonts/"
cp crates/hush-app/assets/fonts/*-OFL.txt "$work/assets/fonts/"
cp crates/hush-android/android/NotoColorEmoji-OFL.txt "$work/assets/fonts/"
cp LICENSE "$work/assets/"

cargo run --locked --quiet --release -p hush-avatar --example icon -- "$work/icon.png"
icon=$work/res/drawable-nodpi/crab.png
if [ "$(uname -s)" = Darwin ]; then
    sips -c 824 824 "$work/icon.png" --out "$work/crop.png" >/dev/null
    sips -z 432 432 "$work/crop.png" --out "$icon" >/dev/null
else
    convert "$work/icon.png" -gravity center -crop 824x824+0+0 +repage -resize 432x432 -strip "$icon"
fi

cp -R crates/hush-android/android/res/. "$work/res/"
"$tools/aapt2" compile --dir "$work/res" -o "$work/res.zip"
"$tools/aapt2" link -o "$work/hush.apk" -I "$android" -A "$work/assets" --java "$work/gen" \
    --replace-version --version-code "$code" --version-name "$version" \
    --manifest crates/hush-android/android/AndroidManifest.xml "$work/res.zip"

python3 - "$port/src/android/java/dev/gpui/mobile/GpuiPathPicker.java" "$work/GpuiPathPicker.java" <<'PY'
from pathlib import Path
import sys

picker = Path(sys.argv[1]).read_text()
method = 'private File importFile(Uri uri) throws IOException {'
copy = 'while ((count = input.read(buffer)) != -1) output.write(buffer, 0, count);'
if picker.count(method) != 1 or picker.count(copy) != 1:
    sys.exit('Review Android document limits for the new GPUI picker.')
picker = picker.replace(method, 'private long importedBytes;\n    ' + method + '''
        if (!"content".equals(uri.getScheme())) throw new IOException("Not a document");''')
picker = picker.replace(copy, '''long bytes = 0;
            while ((count = input.read(buffer)) != -1) {
                bytes += count;
                importedBytes += count;
                if (bytes > (256L << 20) || importedBytes > (512L << 20)) {
                    throw new IOException("Selected files too large");
                }
                output.write(buffer, 0, count);
            }''')
Path(sys.argv[2]).write_text(picker)
PY

javac -nowarn -source 17 -target 17 -Xlint:-options -cp "$android" -d "$work/classes" \
    "$work"/gen/dev/hush/R.java crates/hush-android/android/java/dev/hush/*.java \
    "$port"/src/android/java/dev/gpui/mobile/GpuiInputActivity.java \
    "$work"/GpuiPathPicker.java \
    "$port"/src/packages/clipboard/java/dev/gpui/mobile/GpuiClipboard.java
"$tools/d8" --release --min-api 26 --lib "$android" --output "$work/apk" \
    "$work"/classes/dev/hush/*.class "$work"/classes/dev/gpui/mobile/*.class

(
    cd "$work/apk"
    test -s classes.dex
    export TZ=UTC
    touch -t 198001010000 classes.dex "$lib"
    zip -Xq ../hush.apk classes.dex "$lib"
)
"$tools/zipalign" -P 16 4 "$work/hush.apk" "$work/aligned.apk"
"$tools/zipalign" -c -P 16 4 "$work/aligned.apk"
unzip -tq "$work/aligned.apk" AndroidManifest.xml resources.arsc classes.dex "$lib" assets/LICENSE \
    assets/fonts/NotoColorEmoji.ttf assets/fonts/NotoColorEmoji-OFL.txt \
    assets/fonts/IBMPlexSans-OFL.txt assets/fonts/JetBrainsMono-OFL.txt
"$tools/aapt2" dump badging "$work/aligned.apk" | grep -F "package: name='dev.hush' versionCode='$code' versionName='$version'"
if [ "$#" = 1 ]; then
    cp "$work/aligned.apk" dist/hush-unsigned.apk
    echo 'Built dist/hush-unsigned.apk. Sign with apksigner before installing.'
    exit 0
fi

key=${KEYSTORE:-$HOME/.config/hush/android.keystore}
if [ ! -f "$key" ]; then
    umask 077
    mkdir -p "$(dirname "$key")"
    keytool -genkeypair -keystore "$key" -alias hush -keyalg RSA \
        -keysize 3072 -validity 10000 -dname CN=hush
fi
"$tools/apksigner" sign --ks "$key" --out dist/hush.apk "$work/aligned.apk"
"$tools/apksigner" verify dist/hush.apk
rm -f dist/hush.apk.idsig
ls -l dist/hush.apk
