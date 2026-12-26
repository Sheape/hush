#!/bin/sh
# Builds dist/hush.apk, to be put on a phone by hand:
#
#     scripts/android-apk.sh && adb install -r dist/hush.apk
#
# Needs a JDK, the Android SDK with an NDK and build tools, and
# `rustup target add aarch64-linux-android`. No Gradle: see docs/research/android.md.
#
# Android installs an update only if the same key has signed it. The key is made on the
# first run and kept in ~/.config/hush/android.keystore, or where KEYSTORE says. Losing it
# means to remove the app and pair again.
set -eu
cd "$(dirname "$0")/.."

sdk=${ANDROID_HOME:-$HOME/Library/Android/sdk}
newest() { ls -d "$1"/* 2>/dev/null | sort -V | tail -1; }
ndk=${ANDROID_NDK_HOME:-$(newest "$sdk/ndk")}
tools=$(newest "$sdk/build-tools")
android=$(newest "$sdk/platforms")/android.jar
clang=$(newest "$ndk/toolchains/llvm/prebuilt")/bin
[ -x "$clang/aarch64-linux-android26-clang" ] && [ -f "$android" ] && [ -x "$tools/aapt2" ] || {
    echo "The Android SDK in $sdk lacks an NDK, build tools or a platform." >&2
    echo "Install them in Android Studio, or set ANDROID_HOME." >&2
    exit 1
}
[ -d "$(rustc --print target-libdir --target aarch64-linux-android)" ] || {
    echo "Rust cannot build for Android yet. Run: rustup target add aarch64-linux-android" >&2
    exit 1
}
key=${KEYSTORE:-$HOME/.config/hush/android.keystore}

export CC_aarch64_linux_android="$clang/aarch64-linux-android26-clang"
export CXX_aarch64_linux_android="$clang/aarch64-linux-android26-clang++"
export AR_aarch64_linux_android="$clang/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CC_aarch64_linux_android"
cargo rustc --release -p hush-android --lib --crate-type cdylib --target aarch64-linux-android
target=${CARGO_TARGET_DIR:-target}

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p dist "$work/apk/lib/arm64-v8a" "$work/res/drawable-nodpi" "$work/assets/fonts" \
    "$work/gen" "$work/classes"
"$clang/llvm-strip" -o "$work/apk/lib/arm64-v8a/libhush_android.so" \
    "$target/aarch64-linux-android/release/libhush_android.so"

# The port's Java half and its font are in its repository, which cargo has fetched.
port=$(cargo metadata --format-version 1 --filter-platform aarch64-linux-android |
    sed 's/.*"manifest_path":"\([^"]*gpui-mobile[^"]*\)\/Cargo.toml".*/\1/')
# Android's own emoji are in a format that GPUI cannot draw.
cp "$port/example/android/gradle/app/src/main/assets/fonts/NotoColorEmoji.ttf" "$work/assets/fonts/"

# The crab of the Mac's icon, without the room that macOS wants around it.
cargo run --quiet -p hush-avatar --example icon -- "$work/icon.png"
sips -c 824 824 "$work/icon.png" --out "$work/crop.png" >/dev/null
sips -z 432 432 "$work/crop.png" --out "$work/res/drawable-nodpi/crab.png" >/dev/null

cp -R crates/hush-android/android/res/. "$work/res/"
"$tools/aapt2" compile --dir "$work/res" -o "$work/res.zip"
"$tools/aapt2" link -o "$work/hush.apk" -I "$android" -A "$work/assets" --java "$work/gen" \
    --manifest crates/hush-android/android/AndroidManifest.xml "$work/res.zip"

javac -nowarn -source 17 -target 17 -Xlint:-options -cp "$android" -d "$work/classes" \
    "$work"/gen/dev/hush/R.java crates/hush-android/android/java/dev/hush/*.java \
    "$port"/src/android/java/dev/gpui/mobile/GpuiInputActivity.java \
    "$port"/src/android/java/dev/gpui/mobile/GpuiPathPicker.java \
    "$port"/src/packages/clipboard/java/dev/gpui/mobile/GpuiClipboard.java
find "$work/classes" -name '*.class' -print0 |
    xargs -0 "$tools/d8" --release --min-api 26 --lib "$android" --output "$work/apk"

(cd "$work/apk" && zip -q -r ../hush.apk classes.dex lib)
"$tools/zipalign" -P 16 4 "$work/hush.apk" "$work/aligned.apk"
if [ ! -f "$key" ]; then
    mkdir -p "$(dirname "$key")"
    keytool -genkeypair -keystore "$key" -storepass hush-apk -alias hush -keyalg RSA \
        -keysize 3072 -validity 10000 -dname CN=hush >/dev/null 2>&1
    chmod 600 "$key"
fi
"$tools/apksigner" sign --ks "$key" --ks-pass pass:hush-apk --out dist/hush.apk "$work/aligned.apk"
rm -f dist/hush.apk.idsig
ls -l dist/hush.apk
