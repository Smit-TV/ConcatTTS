#!/usr/bin/env bash
# Build the Android app (a system text-to-speech engine) with the standard voices (voices/en and
# voices/ru). Extra voices for testing can be added by naming their folders in TEST_VOICES, e.g.
#   TEST_VOICES="voices/my-en voices/my-ru" scripts/build_android.sh
# They are packed as test-<lang> in a family of their own, which the app offers as "Test voices".
# Output: dist/ConcatTTS-<version>.apk, signed with the debug key.
set -euo pipefail
cd "$(dirname "$0")/.."
SDK="${ANDROID_HOME:-$HOME/Android/Sdk}"
APP=android/app/src/main

# The engine is built against Android's own C library: apps may only make the system calls it
# makes, and Android kills a program that makes others.
NDK="${ANDROID_NDK_HOME:-$(ls -d "$SDK"/ndk/* 2>/dev/null | sort -V | tail -1)}"
[ -d "$NDK" ] || { echo "Android NDK not found under $SDK/ndk" >&2; exit 1; }
BIN="$NDK/toolchains/llvm/prebuilt/linux-x86_64/bin"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$BIN/aarch64-linux-android26-clang"
export CARGO_TARGET_X86_64_LINUX_ANDROID_LINKER="$BIN/x86_64-linux-android26-clang"
mkdir -p "$APP/jniLibs/arm64-v8a" "$APP/jniLibs/x86_64"
for pair in aarch64-linux-android:arm64-v8a x86_64-linux-android:x86_64; do
	target=${pair%%:*}
	abi=${pair#*:}
	cargo build --release --target "$target"
	# Android only runs programs it unpacked from the APK as lib*.so.
	"$BIN/llvm-strip" -o "$APP/jniLibs/$abi/libctts.so" "target/$target/release/concat_tts"
done

rm -rf "$APP/assets/voices"
mkdir -p "$APP/assets/voices"
for v in en ru; do
	[ -f "voices/$v/voice.bin" ] || { echo "missing voices/$v (build it first)" >&2; exit 1; }
	cp -r "voices/$v" "$APP/assets/voices/$v"
done
for dir in ${TEST_VOICES:-}; do
	[ -f "$dir/voice.bin" ] || { echo "missing $dir (build it first)" >&2; exit 1; }
	lang=$(cat "$dir/lang")
	out="$APP/assets/voices/test-$lang"
	[ ! -e "$out" ] || { echo "two test voices for $lang" >&2; exit 1; }
	cp -r "$dir" "$out"
	echo test > "$out/family"
	case $lang in en) echo "Test voice, English" ;; ru) echo "Test voice, Russian" ;; *) echo "Test voice ($lang)" ;; esac > "$out/name"
done

echo "sdk.dir=$SDK" > android/local.properties
(cd android && gradle --quiet assembleRelease)
VERSION=$(sed -n 's/.*versionName "\(.*\)"/\1/p' android/app/build.gradle)
mkdir -p dist
cp android/app/build/outputs/apk/release/app-release.apk "dist/ConcatTTS-$VERSION.apk"
ls -lh "dist/ConcatTTS-$VERSION.apk"
