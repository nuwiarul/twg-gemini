#!/usr/bin/env bash
set -euo pipefail

# Build & package twg-app for iPad (iPadOS arm64 .xcarchive / signed .ipa)
# Must be run on macOS with Xcode & XcodeGen installed.
#
# Usage:
#   bash packaging/ios/package-ios.sh \
#     [--brand polda-bali] [--public-server-url https://twg.domain-anda.com] \
#     [--version 0.1.0] [--build-number 1] [--bundle-id id.twg.app] \
#     [--team-id YOUR_APPLE_TEAM_ID] [--export-method app-store-connect|ad-hoc|development] [--skip-rust]

BRAND=""
PUBLIC_SERVER_URL=""
VERSION="0.1.0"
BUILD_NUMBER="1"
BUNDLE_ID="id.twg.app"
APP_TITLE=""
TEAM_ID="${APPLE_TEAM_ID:-}"
EXPORT_METHOD="${APPLE_EXPORT_METHOD:-ad-hoc}"
SKIP_RUST=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --brand) BRAND="$2"; shift 2 ;;
    --public-server-url|--server-url) PUBLIC_SERVER_URL="$2"; shift 2 ;;
    --version) VERSION="$2"; shift 2 ;;
    --build-number) BUILD_NUMBER="$2"; shift 2 ;;
    --bundle-id) BUNDLE_ID="$2"; shift 2 ;;
    --app-title) APP_TITLE="$2"; shift 2 ;;
    --team-id) TEAM_ID="$2"; shift 2 ;;
    --export-method) EXPORT_METHOD="$2"; shift 2 ;;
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

# 1. Build libtwg_app.a for iPadOS arm64
LIBS_DIR="$SCRIPT_DIR/libs"
mkdir -p "$LIBS_DIR"
if [[ "$SKIP_RUST" -eq 0 ]]; then
  echo "==> Building Rust staticlib (libtwg_app.a) for aarch64-apple-ios..."
  IPHONEOS_DEPLOYMENT_TARGET=16.0 cargo build --release --target aarch64-apple-ios -p twg-app --lib
fi
cp -f "$REPO_ROOT/target/aarch64-apple-ios/release/libtwg_app.a" "$LIBS_DIR/libtwg_app.a"

# 2. Generate AppIcon asset catalog from packaging/icons/twg-app.png
ICONSET_DIR="$SCRIPT_DIR/Assets.xcassets/AppIcon.appiconset"
mkdir -p "$ICONSET_DIR"
cat > "$SCRIPT_DIR/Assets.xcassets/Contents.json" <<'EOF'
{
  "info" : { "author" : "xcode", "version" : 1 }
}
EOF
sips -z 1024 1024 "$REPO_ROOT/packaging/icons/twg-app.png" --out "$ICONSET_DIR/AppIcon-1024.png" >/dev/null
cat > "$ICONSET_DIR/Contents.json" <<'EOF'
{
  "images" : [
    {
      "filename" : "AppIcon-1024.png",
      "idiom" : "universal",
      "platform" : "ios",
      "size" : "1024x1024"
    }
  ],
  "info" : { "author" : "xcode", "version" : 1 }
}
EOF

# 3. Generate Xcode project with XcodeGen
pushd "$SCRIPT_DIR" >/dev/null
xcodegen generate

ARCHIVE_PATH="$REPO_ROOT/dist/TWG-3D-${BRAND_SLUG}-ipad-arm64-v${VERSION}.xcarchive"
mkdir -p "$REPO_ROOT/dist"
rm -rf "$ARCHIVE_PATH"

if [[ -n "$TEAM_ID" ]]; then
  echo "==> Archiving & signing iPad app with Apple Team ID: $TEAM_ID..."
  xcodebuild archive \
    -project TWG-3D-iPad.xcodeproj \
    -scheme TWG-3D \
    -configuration Release \
    -destination "generic/platform=iOS" \
    -archivePath "$ARCHIVE_PATH" \
    PRODUCT_BUNDLE_IDENTIFIER="$BUNDLE_ID" \
    MARKETING_VERSION="$VERSION" \
    CURRENT_PROJECT_VERSION="$BUILD_NUMBER" \
    TWG_APP_TITLE="$APP_TITLE" \
    DEVELOPMENT_TEAM="$TEAM_ID" \
    CODE_SIGN_STYLE=Automatic \
    -allowProvisioningUpdates

  EXPORT_PLIST="$SCRIPT_DIR/build/ExportOptions.plist"
  EXPORT_DIR="$SCRIPT_DIR/build/ipa-export"
  mkdir -p "$SCRIPT_DIR/build" "$EXPORT_DIR"
  sed -e "s|__EXPORT_METHOD__|${EXPORT_METHOD}|g" \
      -e "s|__APPLE_TEAM_ID__|${TEAM_ID}|g" \
      "$SCRIPT_DIR/ExportOptions.plist.template" > "$EXPORT_PLIST"

  xcodebuild -exportArchive \
    -archivePath "$ARCHIVE_PATH" \
    -exportOptionsPlist "$EXPORT_PLIST" \
    -exportPath "$EXPORT_DIR" \
    -allowProvisioningUpdates

  IPA_SRC="$(find "$EXPORT_DIR" -name '*.ipa' | head -n1)"
  OUT_IPA="$REPO_ROOT/dist/TWG-3D-${BRAND_SLUG}-ipad-arm64-v${VERSION}.ipa"
  cp -f "$IPA_SRC" "$OUT_IPA"
  echo "==> Signed iPad IPA ready: $OUT_IPA"
else
  echo "==> No APPLE_TEAM_ID set: building unsigned iPad .xcarchive (ready for Xcode Organizer signing / TestFlight)..."
  xcodebuild archive \
    -project TWG-3D-iPad.xcodeproj \
    -scheme TWG-3D \
    -configuration Release \
    -destination "generic/platform=iOS" \
    -archivePath "$ARCHIVE_PATH" \
    PRODUCT_BUNDLE_IDENTIFIER="$BUNDLE_ID" \
    MARKETING_VERSION="$VERSION" \
    CURRENT_PROJECT_VERSION="$BUILD_NUMBER" \
    TWG_APP_TITLE="$APP_TITLE" \
    CODE_SIGN_IDENTITY="" \
    CODE_SIGNING_REQUIRED=NO \
    CODE_SIGNING_ALLOWED=NO

  OUT_ZIP="$REPO_ROOT/dist/TWG-3D-${BRAND_SLUG}-ipad-arm64-unsigned-v${VERSION}.xcarchive.zip"
  (cd "$REPO_ROOT/dist" && zip -qry "$(basename "$OUT_ZIP")" "$(basename "$ARCHIVE_PATH")")
  echo "==> Unsigned iPad xcarchive ready: $OUT_ZIP"
fi
popd >/dev/null
