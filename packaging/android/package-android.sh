#!/usr/bin/env bash
set -euo pipefail

# Build & package twg-app for Android Tablet (Release .apk)
# Requires: Rust target (aarch64-linux-android and/or x86_64-linux-android), cargo-ndk,
# Android SDK + NDK, JDK 17/21, Gradle.
#
# Usage:
#   bash packaging/android/package-android.sh \
#     [--brand polda-bali] [--public-server-url https://twg.domain-anda.com] \
#     [--version 0.1.0] [--version-code 1] [--app-id id.twg.app] \
#     [--abi arm64-v8a|x86_64|universal] [--skip-rust]

BRAND=""
PUBLIC_SERVER_URL=""
VERSION="0.1.0"
VERSION_CODE="1"
APP_ID="id.twg.app"
APP_TITLE=""
ABIS="arm64-v8a"
SKIP_RUST=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --brand) BRAND="$2"; shift 2 ;;
    --public-server-url|--server-url) PUBLIC_SERVER_URL="$2"; shift 2 ;;
    --version) VERSION="$2"; shift 2 ;;
    --version-code) VERSION_CODE="$2"; shift 2 ;;
    --app-id) APP_ID="$2"; shift 2 ;;
    --app-title) APP_TITLE="$2"; shift 2 ;;
    --abi|--abis) ABIS="$2"; shift 2 ;;
    --skip-rust) SKIP_RUST=1; shift ;;
    *) echo "Unknown arg: $1" >&2; exit 1 ;;
  esac
done

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
cd "$REPO_ROOT"

# Helper to read a Java .properties value (handles CRLF and escaped \: / \\)
read_prop() {
  local file="$1"
  local key="$2"
  [[ -f "$file" ]] || return 0
  local raw
  raw="$(grep -E "^[[:space:]]*${key}[[:space:]]*=" "$file" | tail -n1 | sed -E "s/^[[:space:]]*${key}[[:space:]]*=[[:space:]]*//" | tr -d '\r' || true)"
  raw="${raw//\\:/:}"
  raw="${raw//\\\\/\\}"
  printf '%s' "$raw"
}

# Load local.properties (sdk.dir, ndk.version, or legacy ndk.dir) when env vars are not already set
LOCAL_PROPS="$SCRIPT_DIR/local.properties"
PROP_NDK_VERSION=""
if [[ -f "$LOCAL_PROPS" ]]; then
  PROP_SDK="$(read_prop "$LOCAL_PROPS" "sdk.dir")"
  PROP_NDK_VERSION="$(read_prop "$LOCAL_PROPS" "ndk.version")"
  PROP_NDK="$(read_prop "$LOCAL_PROPS" "ndk.dir")"
  if [[ -z "${ANDROID_HOME:-}" && -n "$PROP_SDK" ]]; then
    export ANDROID_HOME="$PROP_SDK"
  fi
  if [[ -z "${ANDROID_NDK_HOME:-}" && -z "${ANDROID_NDK_ROOT:-}" ]]; then
    if [[ -n "$PROP_NDK_VERSION" && -n "${ANDROID_HOME:-}" && -d "$ANDROID_HOME/ndk/$PROP_NDK_VERSION" ]]; then
      export ANDROID_NDK_HOME="$ANDROID_HOME/ndk/$PROP_NDK_VERSION"
    elif [[ -n "$PROP_NDK" ]]; then
      export ANDROID_NDK_HOME="$PROP_NDK"
    fi
  fi
fi

# Load keystore.properties for release APK signing (env vars take precedence if set)
KEYSTORE_PROPS="$SCRIPT_DIR/keystore.properties"
if [[ -f "$KEYSTORE_PROPS" ]]; then
  PROP_STORE_FILE="$(read_prop "$KEYSTORE_PROPS" "storeFile")"
  PROP_STORE_PASS="$(read_prop "$KEYSTORE_PROPS" "storePassword")"
  PROP_KEY_ALIAS="$(read_prop "$KEYSTORE_PROPS" "keyAlias")"
  PROP_KEY_PASS="$(read_prop "$KEYSTORE_PROPS" "keyPassword")"
  if [[ -z "${TWG_ANDROID_KEYSTORE_PATH:-}" && -n "$PROP_STORE_FILE" ]]; then
    if [[ "$PROP_STORE_FILE" = /* || "$PROP_STORE_FILE" =~ ^[A-Za-z]:[\\/] ]]; then
      export TWG_ANDROID_KEYSTORE_PATH="$PROP_STORE_FILE"
    else
      export TWG_ANDROID_KEYSTORE_PATH="$SCRIPT_DIR/$PROP_STORE_FILE"
    fi
  fi
  if [[ -z "${TWG_ANDROID_KEYSTORE_PASSWORD:-}" && -n "$PROP_STORE_PASS" ]]; then
    export TWG_ANDROID_KEYSTORE_PASSWORD="$PROP_STORE_PASS"
  fi
  if [[ -z "${TWG_ANDROID_KEY_ALIAS:-}" && -n "$PROP_KEY_ALIAS" ]]; then
    export TWG_ANDROID_KEY_ALIAS="$PROP_KEY_ALIAS"
  fi
  if [[ -z "${TWG_ANDROID_KEY_PASSWORD:-}" && -n "$PROP_KEY_PASS" ]]; then
    export TWG_ANDROID_KEY_PASSWORD="$PROP_KEY_PASS"
  fi
fi

if [[ -n "${TWG_ANDROID_KEYSTORE_PATH:-}" && -f "${TWG_ANDROID_KEYSTORE_PATH:-}" ]]; then
  echo "==> Release signing keystore loaded: $TWG_ANDROID_KEYSTORE_PATH (alias: ${TWG_ANDROID_KEY_ALIAS:-})"
else
  echo "==> WARNING: keystore.properties / TWG_ANDROID_KEYSTORE_PATH not found; APK will use debug signing."
fi

if [[ -n "$BRAND" ]]; then export TWG_BRAND="$BRAND"; fi
if [[ -n "$PUBLIC_SERVER_URL" ]]; then export TWG_PUBLIC_SERVER_URL="$PUBLIC_SERVER_URL"; fi
if [[ -n "$APP_TITLE" ]]; then export TWG_APP_TITLE="$APP_TITLE"; fi
export TWG_APP_VERSION="$VERSION"

BRAND_SLUG="${TWG_BRAND:-polda-bali}"
BRAND_ENV="$REPO_ROOT/packaging/brands/$BRAND_SLUG/brand.env"
if [[ -z "$APP_TITLE" && -f "$BRAND_ENV" ]]; then
  APP_TITLE="$(grep -E '^APP_TITLE=' "$BRAND_ENV" | head -n1 | cut -d= -f2- | tr -d '"' | tr -d "'" | tr -d '\r')"
fi
APP_TITLE="${APP_TITLE:-Tactical Wall Game 3D}"

JNI_DIR="$SCRIPT_DIR/app/src/main/jniLibs"

# Normalize --abi value (universal/all -> arm64-v8a,x86_64; allow '+' or ',' separator)
case "${ABIS,,}" in
  universal|all) ABIS="arm64-v8a,x86_64" ;;
  arm64) ABIS="arm64-v8a" ;;
esac
ABIS="${ABIS//+/,}"
IFS=',' read -r -a ABI_ARR <<< "$ABIS"

if [[ "$ABIS" == "arm64-v8a" ]]; then
  ABI_LABEL="arm64"
elif [[ "$ABIS" == *,* ]]; then
  ABI_LABEL="universal"
else
  ABI_LABEL="$ABIS"
fi

echo "==> Target ABI(s): $ABIS"
for abi in "${ABI_ARR[@]}"; do
  mkdir -p "$JNI_DIR/$abi"
done

# Resolve NDK root (from ANDROID_NDK_HOME / local.properties / ANDROID_HOME/ndk)
NDK_ROOT="${ANDROID_NDK_HOME:-${ANDROID_NDK_ROOT:-}}"
if [[ -z "$NDK_ROOT" && -n "${ANDROID_HOME:-}" && -d "$ANDROID_HOME/ndk" ]]; then
  NDK_ROOT="$(ls -d "$ANDROID_HOME"/ndk/* | sort -V | tail -n1)"
fi
if [[ -n "$NDK_ROOT" ]]; then
  export ANDROID_NDK_HOME="$NDK_ROOT"
  echo "==> Using Android NDK: $NDK_ROOT"
fi

# 1. Build libtwg_app.so for target Android ABI(s)
if [[ "$SKIP_RUST" -eq 0 ]]; then
  if ! command -v cargo-ndk >/dev/null 2>&1; then
    echo "ERROR: cargo-ndk not found. Install with: cargo install cargo-ndk" >&2
    exit 1
  fi
  for abi in "${ABI_ARR[@]}"; do
    echo "==> Building Rust cdylib (libtwg_app.so) for $abi..."
    cargo ndk -t "$abi" --platform 26 -o "$JNI_DIR" build --release -p twg-app --lib
  done
fi

# 2. Bundle libc++_shared.so required by Android GameActivity for each ABI
if [[ -n "$NDK_ROOT" ]]; then
  for abi in "${ABI_ARR[@]}"; do
    case "$abi" in
      arm64-v8a) NDK_TRIPLE="aarch64-linux-android" ;;
      x86_64) NDK_TRIPLE="x86_64-linux-android" ;;
      armeabi-v7a) NDK_TRIPLE="arm-linux-androideabi" ;;
      x86) NDK_TRIPLE="i686-linux-android" ;;
      *) NDK_TRIPLE="" ;;
    esac
    if [[ -n "$NDK_TRIPLE" ]]; then
      LIBCXX="$(find "$NDK_ROOT/toolchains/llvm/prebuilt" -path "*/${NDK_TRIPLE}/libc++_shared.so" | head -n1 || true)"
      if [[ -n "$LIBCXX" && -f "$LIBCXX" ]]; then
        echo "==> Bundling libc++_shared.so for $abi..."
        cp -f "$LIBCXX" "$JNI_DIR/$abi/libc++_shared.so"
      fi
    fi
  done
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
  -PtwgApplicationId="$APP_ID" \
  -PtwgAbis="$ABIS"
popd >/dev/null

APK_SRC="$(find "$SCRIPT_DIR/app/build/outputs/apk/release" -name '*.apk' | head -n1)"
if [[ -z "$APK_SRC" || ! -f "$APK_SRC" ]]; then
  echo "ERROR: Release APK not found after Gradle build!" >&2
  exit 1
fi

mkdir -p "$REPO_ROOT/dist"
OUT_APK="$REPO_ROOT/dist/TWG-3D-${BRAND_SLUG}-android-tablet-${ABI_LABEL}-v${VERSION}.apk"
cp -f "$APK_SRC" "$OUT_APK"
echo "==> Android Tablet APK ready: $OUT_APK"
