#!/usr/bin/env bash
set -euo pipefail

# Build & package twg-app for Android Tablet (arm64-v8a .apk)
# Requires: Rust target aarch64-linux-android, cargo-ndk, Android SDK + NDK, JDK 17, Gradle.
#
# Usage:
#   bash packaging/android/package-android.sh \
#     [--brand polda-bali] [--public-server-url https://twg.domain-anda.com] \
#     [--version 0.1.0] [--version-code 1] [--app-id id.twg.app] [--skip-rust]

BRAND=""
PUBLIC_SERVER_URL=""
VERSION="0.1.0"
VERSION_CODE="1"
APP_ID="id.twg.app"
APP_TITLE=""
SKIP_RUST=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --brand) BRAND="$2"; shift 2 ;;
    --public-server-url|--server-url) PUBLIC_SERVER_URL="$2"; shift 2 ;;
    --version) VERSION="$2"; shift 2 ;;
    --version-code) VERSION_CODE="$2"; shift 2 ;;
    --app-id) APP_ID="$2"; shift 2 ;;
    --app-title) APP_TITLE="$2"; shift 2 ;;
    --skip-rust) SKIP_RUST=1; shift ;;
    *) echo "Unknown arg: $1" >&2; exit 1 ;;
  esac
done

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
cd "$REPO_ROOT"

if [[ -n "$BRAND" ]]; then export TWG_BRAND="$BRAND"; fi
if [[ -n "$PUBLIC_SERVER_URL" ]]; then export TWG_PUBLIC_SERVER_URL="$PUBLIC_SERVER_URL"; fi
if [[ -n "$APP_TITLE" ]]; then export TWG_APP_TITLE="$APP_TITLE"; fi
export TWG_APP_VERSION="$VERSION"

BRAND_SLUG="${TWG_BRAND:-polda-bali}"
BRAND_ENV="$REPO_ROOT/packaging/brands/$BRAND_SLUG/brand.env"
if [[ -z "$APP_TITLE" && -f "$BRAND_ENV" ]]; then
  APP_TITLE="$(grep -E '^APP_TITLE=' "$BRAND_ENV" | head -n1 | cut -d= -f2- | tr -d '"' | tr -d "'")"
fi
APP_TITLE="${APP_TITLE:-Tactical Wall Game 3D}"

JNI_DIR="$SCRIPT_DIR/app/src/main/jniLibs"
mkdir -p "$JNI_DIR/arm64-v8a"

# 1. Build libtwg_app.so for Android arm64-v8a
if [[ "$SKIP_RUST" -eq 0 ]]; then
  echo "==> Building Rust cdylib (libtwg_app.so) for arm64-v8a..."
  cargo ndk -t arm64-v8a -p 26 -o "$JNI_DIR" build --release -p twg-app --lib
fi

# 2. Bundle libc++_shared.so required by Android GameActivity
NDK_ROOT="${ANDROID_NDK_HOME:-${ANDROID_NDK_ROOT:-}}"
if [[ -z "$NDK_ROOT" && -n "${ANDROID_HOME:-}" && -d "$ANDROID_HOME/ndk" ]]; then
  NDK_ROOT="$(ls -d "$ANDROID_HOME"/ndk/* | sort -V | tail -n1)"
fi
if [[ -n "$NDK_ROOT" ]]; then
  LIBCXX="$(find "$NDK_ROOT/toolchains/llvm/prebuilt" -path '*/aarch64-linux-android/libc++_shared.so' | head -n1 || true)"
  if [[ -n "$LIBCXX" && -f "$LIBCXX" ]]; then
    cp -f "$LIBCXX" "$JNI_DIR/arm64-v8a/libc++_shared.so"
  fi
fi

# 3. Copy launcher icons into Android mipmap resources
RES_DIR="$SCRIPT_DIR/app/src/main/res"
mkdir -p "$RES_DIR/mipmap-mdpi" "$RES_DIR/mipmap-hdpi" "$RES_DIR/mipmap-xhdpi" "$RES_DIR/mipmap-xxhdpi" "$RES_DIR/mipmap-xxxhdpi"
cp -f "$REPO_ROOT/packaging/icons/twg-app-48.png"  "$RES_DIR/mipmap-mdpi/ic_launcher.png"
cp -f "$REPO_ROOT/packaging/icons/twg-app-64.png"  "$RES_DIR/mipmap-hdpi/ic_launcher.png"
cp -f "$REPO_ROOT/packaging/icons/twg-app-128.png" "$RES_DIR/mipmap-xhdpi/ic_launcher.png"
cp -f "$REPO_ROOT/packaging/icons/twg-app-256.png" "$RES_DIR/mipmap-xxhdpi/ic_launcher.png"
cp -f "$REPO_ROOT/packaging/icons/twg-app-512.png" "$RES_DIR/mipmap-xxxhdpi/ic_launcher.png"

# 4. Assemble release APK with Gradle
echo "==> Building Android APK via Gradle..."
pushd "$SCRIPT_DIR" >/dev/null
GRADLE_CMD="gradle"
if [[ -x "./gradlew" ]]; then
  GRADLE_CMD="./gradlew"
fi
"$GRADLE_CMD" assembleRelease \
  -PtwgVersion="$VERSION" \
  -PtwgVersionCode="$VERSION_CODE" \
  -PtwgAppTitle="$APP_TITLE" \
  -PtwgApplicationId="$APP_ID"
popd >/dev/null

APK_SRC="$(find "$SCRIPT_DIR/app/build/outputs/apk/release" -name '*.apk' | head -n1)"
if [[ -z "$APK_SRC" || ! -f "$APK_SRC" ]]; then
  echo "ERROR: Release APK not found after Gradle build!" >&2
  exit 1
fi

mkdir -p "$REPO_ROOT/dist"
OUT_APK="$REPO_ROOT/dist/TWG-3D-${BRAND_SLUG}-android-tablet-arm64-v${VERSION}.apk"
cp -f "$APK_SRC" "$OUT_APK"
echo "==> Android Tablet APK ready: $OUT_APK"
