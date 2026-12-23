#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export PATH="$HOME/.blood/bin:$PATH"

OUT_DIR="${OUT_DIR:-$ROOT/dist}"
mkdir -p "$OUT_DIR"

if [[ -z "${ANDROID_NDK_HOME:-}" && -z "${ANDROID_HOME:-}" ]]; then
  echo "error: set ANDROID_NDK_HOME or ANDROID_HOME (Android NDK API 28+ required)." >&2
  exit 1
fi

SDK_ROOT="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}"
if [[ -z "$SDK_ROOT" ]]; then
  echo "error: ANDROID_HOME (Android SDK with build-tools 35+) is required." >&2
  exit 1
fi

if ! command -v rune >/dev/null 2>&1; then
  echo "error: 'rune' CLI not found. Install with:" >&2
  echo "  cargo install --git https://github.com/anomalyco/rune --rev 080b6271e3f0d3e15b2d7c0a718265217a6a8084 rune-cli" >&2
  exit 1
fi

# Locate newest Android build-tools (prefer 35+)
BUILD_TOOLS="$(ls -1d "$SDK_ROOT"/build-tools/* 2>/dev/null | sort -V | tail -n 1)"
if [[ -z "$BUILD_TOOLS" || ! -x "$BUILD_TOOLS/zipalign" || ! -x "$BUILD_TOOLS/apksigner" ]]; then
  echo "error: Android SDK build-tools (zipalign + apksigner) not found under $SDK_ROOT/build-tools" >&2
  exit 1
fi

# Locate NDK llvm-strip (optional, shrinks libblood_notes_core.so)
LLVM_STRIP=""
if [[ -n "${ANDROID_NDK_HOME:-}" ]]; then
  LLVM_STRIP="$(find "$ANDROID_NDK_HOME/toolchains/llvm/prebuilt" -name llvm-strip -type f 2>/dev/null | head -n 1 || true)"
fi

mkdir -p "$ROOT/app/android/jniLibs/arm64-v8a"
CORE_SO="$ROOT/app/android/jniLibs/arm64-v8a/libblood_notes_core.so"

echo "==> Fetching Blood packages & building Blood Core for aarch64-linux-android..."
(cd "$ROOT" && blood pkg fetch && blood build bn_ffi --release --emit cdylib --target aarch64-linux-android -o "$CORE_SO")

if [[ -n "$LLVM_STRIP" ]]; then
  echo "==> Stripping debug symbols from libblood_notes_core.so..."
  "$LLVM_STRIP" --strip-debug "$CORE_SO"
fi

echo "==> Building Rune Android APK (arm64-v8a, uncompressed 16 KiB-aligned)..."
APK_WORK="$ROOT/app/target/android-release-out"
rm -rf "$APK_WORK"
(cd "$ROOT/app" && rune android build --release --abi arm64-v8a --out-dir "$APK_WORK")

BASE_APK="$(find "$APK_WORK" -maxdepth 2 -name '*.apk' | head -n 1)"
if [[ -z "$BASE_APK" || ! -f "$BASE_APK" ]]; then
  echo "error: rune android build did not produce an APK under $APK_WORK" >&2
  exit 1
fi

echo "==> Injecting lib/arm64-v8a/libblood_notes_core.so into APK..."
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
cp "$BASE_APK" "$STAGE/merged.apk"
mkdir -p "$STAGE/lib/arm64-v8a"
cp "$CORE_SO" "$STAGE/lib/arm64-v8a/libblood_notes_core.so"

# Remove stale signature block before adding native library uncompressed (STORED for 16 KiB mmap)
zip -q -d "$STAGE/merged.apk" 'META-INF/*' 2>/dev/null || true
(cd "$STAGE" && zip -q -0 merged.apk lib/arm64-v8a/libblood_notes_core.so)

echo "==> Aligning APK on 16 KiB page boundaries..."
"$BUILD_TOOLS/zipalign" -f -P 16 4 "$STAGE/merged.apk" "$STAGE/aligned.apk"

FINAL_APK="$OUT_DIR/Blood-Notes-android-arm64.apk"
if [[ -n "${RUNE_ANDROID_KEYSTORE:-}" ]]; then
  echo "==> Signing APK with configured release keystore..."
  KEY_PASS_VAR="RUNE_ANDROID_STORE_PASS"
  if [[ -n "${RUNE_ANDROID_KEY_PASS:-}" ]]; then
    KEY_PASS_VAR="RUNE_ANDROID_KEY_PASS"
  fi
  "$BUILD_TOOLS/apksigner" sign \
    --ks "$RUNE_ANDROID_KEYSTORE" \
    --ks-key-alias "${RUNE_ANDROID_KEY_ALIAS:?RUNE_ANDROID_KEY_ALIAS required}" \
    --ks-pass "env:RUNE_ANDROID_STORE_PASS" \
    --key-pass "env:${KEY_PASS_VAR}" \
    --out "$FINAL_APK" \
    "$STAGE/aligned.apk"
else
  # Reuse Rune's debug keystore (or create one) so APK is properly signed and installable on Android
  DEBUG_KS="${HOME}/.android/debug.keystore"
  if [[ ! -f "$DEBUG_KS" ]]; then
    mkdir -p "$(dirname "$DEBUG_KS")"
    keytool -genkeypair -noprompt \
      -keystore "$DEBUG_KS" \
      -storepass android \
      -keypass android \
      -alias androiddebugkey \
      -keyalg RSA \
      -keysize 2048 \
      -validity 10000 \
      -dname "CN=Blood Notes,O=Blood Notes,C=US"
  fi
  echo "==> Signing APK with signing keystore ($DEBUG_KS)..."
  "$BUILD_TOOLS/apksigner" sign \
    --ks "$DEBUG_KS" \
    --ks-key-alias androiddebugkey \
    --ks-pass pass:android \
    --key-pass pass:android \
    --out "$FINAL_APK" \
    "$STAGE/aligned.apk"
fi

echo "==> Verifying APK signature and native libraries..."
"$BUILD_TOOLS/apksigner" verify --verbose "$FINAL_APK"
unzip -l "$FINAL_APK" | grep -E "lib/arm64-v8a/libblood_notes(_core)?\.so"
if ! unzip -l "$FINAL_APK" | grep -q "lib/arm64-v8a/libblood_notes_core.so"; then
  echo "error: libblood_notes_core.so missing from final APK!" >&2
  exit 1
fi

echo ""
echo "Android APK ready: $FINAL_APK"
ls -lh "$FINAL_APK"
