#!/usr/bin/env bash
# Builds an app made with waykit into an APK, signed for testing. Run it in the app's folder:
#
#   path/to/waykit/android/apk.sh NAME PACKAGE [install]
#
# NAME is the crate's name, a `cdylib`, and PACKAGE the one in its android/AndroidManifest.xml. It
# also takes what's in android/java and android/res. With "install" it goes on the phone that's
# plugged in, and starts.
#
# It needs Rust's aarch64-linux-android target, a JDK (17 or newer), zip, and from Android's SDK: a
# platform (35), the build tools and the NDK. The SDK is in ANDROID_HOME, or in ~/Android/Sdk.
set -euo pipefail
name=$1 package=$2 root=$PWD waykit=$(cd "$(dirname "$0")" && pwd)
sdk=${ANDROID_HOME:-$HOME/Android/Sdk}
newest() { find "$sdk/$1" -maxdepth "$2" -name "$3" 2>/dev/null | sort -V | tail -1; }
aapt=$(newest build-tools 3 aapt2) jar=$(newest platforms 3 android.jar) clang=$(newest ndk 7 aarch64-linux-android30-clang)
for found in "build tools:$aapt" "platform:$jar" "NDK:$clang"; do
    [ -n "${found#*:}" ] || { echo "Android's ${found%%:*} can't be found in $sdk" >&2; exit 1; }
done
target=${CARGO_TARGET_DIR:-$root/target}
tools=$(dirname "$aapt") ndk=$(dirname "$clang") out=$target/apk library=lib${name//-/_}.so
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=$clang CC_aarch64_linux_android=$clang CXX_aarch64_linux_android=$clang++ AR_aarch64_linux_android=$ndk/llvm-ar
export CARGO_TARGET_DIR=$target
cargo build --release --target aarch64-linux-android ${JOBS:+-j "$JOBS"}

rm -rf "$out/lib" "$out/classes"
mkdir -p "$out/lib/arm64-v8a" "$out/classes"
cp "$target/aarch64-linux-android/release/$library" "$out/lib/arm64-v8a/"
[ -f "$out/debug.keystore" ] || keytool -genkeypair -keystore "$out/debug.keystore" -storepass android -keypass android -alias debug -keyalg RSA -keysize 2048 -validity 10000 -dname "CN=$name test" 2>/dev/null
"$tools/aapt2" compile --dir android/res -o "$out/res.zip"
"$tools/aapt2" link -o "$out/base.apk" --manifest android/AndroidManifest.xml -I "$jar" "$out/res.zip"
find android/java "$waykit/java" -name '*.java' -print0 | xargs -0 javac --release 17 -Xlint:-options -classpath "$jar" -d "$out/classes"
find "$out/classes" -name '*.class' -print0 | xargs -0 "$tools/d8" --min-api 30 --lib "$jar" --output "$out"
(cd "$out" && zip -q -0 base.apk "lib/arm64-v8a/$library" && zip -q base.apk classes.dex)
"$tools/zipalign" -f -P 16 4 "$out/base.apk" "$out/$name.apk"
"$tools/apksigner" sign --ks "$out/debug.keystore" --ks-pass pass:android "$out/$name.apk"
echo "$out/$name.apk"
if [ "${3:-}" = install ]; then
    adb install -r "$out/$name.apk"
    adb shell am start -n "$package/.Main"
fi
