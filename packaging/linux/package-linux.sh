#!/usr/bin/env bash
set -euo pipefail

# Build & package twg-app for Linux (.tar.gz + optional .deb & .AppImage + auto-update manifest)
# Direct native binary — no .sh launcher wrapper required.
# Usage:
#   bash packaging/linux/package-linux.sh \
#     [--brand polda-bali] [--public-server-url https://twg.domain-anda.com] \
#     [--brand-dir packaging/brands/polda-bali] [--logos-dir ...] \
#     [--org-name "POLDA BALI"] [--org-subtitle "Biro Ops • Bid TIK"] \
#     [--app-title "Tactical Wall Game 3D"] [--version 0.1.0] [--release-notes "..."] [--skip-build]

BRAND=""
PUBLIC_SERVER_URL=""
BRAND_DIR=""
LOGOS_DIR=""
ORG_NAME=""
ORG_SUBTITLE=""
APP_TITLE=""
VERSION=""
RELEASE_NOTES=""
SKIP_BUILD=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --brand) BRAND="$2"; shift 2 ;;
    --public-server-url|--server-url) PUBLIC_SERVER_URL="$2"; shift 2 ;;
    --brand-dir) BRAND_DIR="$2"; shift 2 ;;
    --logos-dir) LOGOS_DIR="$2"; shift 2 ;;
    --org-name) ORG_NAME="$2"; shift 2 ;;
    --org-subtitle) ORG_SUBTITLE="$2"; shift 2 ;;
    --app-title) APP_TITLE="$2"; shift 2 ;;
    --version) VERSION="$2"; shift 2 ;;
    --release-notes) RELEASE_NOTES="$2"; shift 2 ;;
    --skip-build) SKIP_BUILD=1; shift ;;
    *) echo "Unknown arg: $1" >&2; exit 1 ;;
  esac
done

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
cd "$REPO_ROOT"

if [[ -n "$BRAND" ]]; then export TWG_BRAND="$BRAND"; fi
if [[ -n "$BRAND_DIR" ]]; then export TWG_BRAND_DIR="$BRAND_DIR"; fi
if [[ -n "$LOGOS_DIR" ]]; then export TWG_BRAND_LOGOS_DIR="$LOGOS_DIR"; fi
if [[ -n "$PUBLIC_SERVER_URL" ]]; then export TWG_PUBLIC_SERVER_URL="$PUBLIC_SERVER_URL"; fi
if [[ -n "$ORG_NAME" ]]; then export TWG_ORG_NAME="$ORG_NAME"; fi
if [[ -n "$ORG_SUBTITLE" ]]; then export TWG_ORG_SUBTITLE="$ORG_SUBTITLE"; fi
if [[ -n "$APP_TITLE" ]]; then export TWG_APP_TITLE="$APP_TITLE"; fi

if [[ -n "${TWG_BRAND_DIR:-}" ]]; then
  RESOLVED_BRAND_DIR="$TWG_BRAND_DIR"
elif [[ -n "${TWG_BRAND:-}" ]]; then
  RESOLVED_BRAND_DIR="$REPO_ROOT/packaging/brands/$TWG_BRAND"
else
  RESOLVED_BRAND_DIR="$REPO_ROOT/packaging/brands/polda-bali"
fi
if [[ ! -d "$RESOLVED_BRAND_DIR" ]]; then
  echo "Brand profile folder not found: $RESOLVED_BRAND_DIR" >&2
  exit 1
fi
BRAND_SLUG="$(basename "$RESOLVED_BRAND_DIR")"

# Read APP_VERSION & RELEASE_NOTES from brand.env unless explicitly overridden via CLI arg
read_brand_env_key() {
  local key="$1"
  local file="$RESOLVED_BRAND_DIR/brand.env"
  [[ -f "$file" ]] || return 0
  local line
  line="$(grep -E "^[[:space:]]*${key}[[:space:]]*=" "$file" | tail -n 1 || true)"
  [[ -n "$line" ]] || return 0
  local val="${line#*=}"
  val="$(printf '%s' "$val" | tr -d '\r' | sed -e 's/^[[:space:]]*//' -e 's/[[:space:]]*$//' -e 's/^"//' -e 's/"$//' -e "s/^'//" -e "s/'$//")"
  printf '%s' "$val"
}

if [[ -z "$VERSION" ]]; then
  VERSION="$(read_brand_env_key APP_VERSION)"
  VERSION="${VERSION:-0.1.0}"
fi
if [[ -z "$RELEASE_NOTES" ]]; then
  RELEASE_NOTES="$(read_brand_env_key RELEASE_NOTES)"
fi
export TWG_APP_VERSION="$VERSION"

if [[ $SKIP_BUILD -eq 0 ]]; then
  echo "==> Building twg-app (release) for Linux [brand: $BRAND_SLUG, v$VERSION]..."
  cargo build --release -p twg-app
fi

BIN_PATH="$REPO_ROOT/target/release/twg-app"
if [[ ! -f "$BIN_PATH" ]]; then
  echo "Binary not found at $BIN_PATH" >&2
  exit 1
fi

ARCH="$(uname -m)"
DIST_DIR="$REPO_ROOT/dist"
STAGE_DIR="$DIST_DIR/twg-app-linux-${ARCH}"
rm -rf "$STAGE_DIR"
mkdir -p "$STAGE_DIR"

# Install native binary directly (no wrapper script)
install -m 0755 "$BIN_PATH" "$STAGE_DIR/twg-app"
cp "$SCRIPT_DIR/twg-app.desktop" "$STAGE_DIR/twg-app.desktop"
ICONS_DIR="$REPO_ROOT/packaging/icons"
if [[ -f "$ICONS_DIR/twg-app-256.png" ]]; then
  cp "$ICONS_DIR/twg-app-256.png" "$STAGE_DIR/twg-app.png"
fi

# Bundle sidecar ffmpeg & ffprobe into portable tarball when available (FFMPEG_BIN_DIR or PATH)
FFMPEG_SRC="${FFMPEG_BIN_DIR:+${FFMPEG_BIN_DIR}/ffmpeg}"
FFPROBE_SRC="${FFMPEG_BIN_DIR:+${FFMPEG_BIN_DIR}/ffprobe}"
if [[ -z "$FFMPEG_SRC" ]] && command -v ffmpeg >/dev/null 2>&1; then
  FFMPEG_SRC="$(command -v ffmpeg)"
fi
if [[ -z "$FFPROBE_SRC" ]] && command -v ffprobe >/dev/null 2>&1; then
  FFPROBE_SRC="$(command -v ffprobe)"
fi
if [[ -n "$FFMPEG_SRC" && -f "$FFMPEG_SRC" && -n "$FFPROBE_SRC" && -f "$FFPROBE_SRC" ]]; then
  echo "==> Bundling FFmpeg sidecar into $STAGE_DIR/bin..."
  mkdir -p "$STAGE_DIR/bin"
  install -m 0755 "$FFMPEG_SRC" "$STAGE_DIR/bin/ffmpeg"
  install -m 0755 "$FFPROBE_SRC" "$STAGE_DIR/bin/ffprobe"
fi

TAR_PATH="$DIST_DIR/twg-app-${BRAND_SLUG}-linux-${ARCH}-v${VERSION}.tar.gz"
echo "==> Creating portable tarball: $TAR_PATH"
tar -C "$DIST_DIR" -czf "$TAR_PATH" "twg-app-linux-${ARCH}"

# Optional .deb via cargo-deb
if command -v cargo-deb >/dev/null 2>&1; then
  echo "==> Building Debian package (.deb) via cargo-deb..."
  cargo deb -p twg-app --no-build --no-strip --deb-version "$VERSION" -o "$DIST_DIR/twg-app-${BRAND_SLUG}_${VERSION}_${ARCH}.deb"
else
  echo "==> cargo-deb not installed — skipped .deb (install with: cargo install cargo-deb)"
fi

# Optional .AppImage via appimagetool (direct native binary AppRun symlink)
if command -v appimagetool >/dev/null 2>&1; then
  echo "==> Building AppImage..."
  APPDIR="$DIST_DIR/TWG-3D.AppDir"
  rm -rf "$APPDIR"
  mkdir -p "$APPDIR/usr/bin"
  install -m 0755 "$BIN_PATH" "$APPDIR/usr/bin/twg-app"
  ln -sf "usr/bin/twg-app" "$APPDIR/AppRun"
  cp "$SCRIPT_DIR/twg-app.desktop" "$APPDIR/twg-app.desktop"
  if [[ -f "$ICONS_DIR/twg-app-256.png" ]]; then
    cp "$ICONS_DIR/twg-app-256.png" "$APPDIR/twg-app.png"
    cp "$ICONS_DIR/twg-app-256.png" "$APPDIR/.DirIcon"
  fi
  for sz in 48 64 128 256 512; do
    if [[ -f "$ICONS_DIR/twg-app-${sz}.png" ]]; then
      mkdir -p "$APPDIR/usr/share/icons/hicolor/${sz}x${sz}/apps"
      cp "$ICONS_DIR/twg-app-${sz}.png" "$APPDIR/usr/share/icons/hicolor/${sz}x${sz}/apps/twg-app.png"
    fi
  done
  ARCH="$ARCH" appimagetool "$APPDIR" "$DIST_DIR/TWG-3D-${BRAND_SLUG}-${ARCH}-v${VERSION}.AppImage"
fi

# Generate auto-update server bundle under dist/releases/<brand>/ (ready to upload to twg-server releases/)
RELEASE_DIR="$DIST_DIR/releases/${BRAND_SLUG}"
mkdir -p "$RELEASE_DIR"
PLATFORM_KEY="linux-${ARCH}"
UPDATE_FILE="twg-app-${BRAND_SLUG}-${PLATFORM_KEY}-v${VERSION}"
install -m 0755 "$BIN_PATH" "$RELEASE_DIR/$UPDATE_FILE"
UPDATE_SHA256="$(sha256sum "$RELEASE_DIR/$UPDATE_FILE" | awk '{print tolower($1)}')"
UPDATE_SIZE="$(stat -c%s "$RELEASE_DIR/$UPDATE_FILE")"
PUBLISHED_AT="$(date -u +"%Y-%m-%dT%H:%M:%SZ")"
MANIFEST_PATH="$RELEASE_DIR/manifest.json"

if command -v python3 >/dev/null 2>&1; then
  python3 - "$MANIFEST_PATH" "$VERSION" "$RELEASE_NOTES" "$PUBLISHED_AT" "$PLATFORM_KEY" "$UPDATE_FILE" "$UPDATE_SHA256" "$UPDATE_SIZE" "raw_binary" <<'PYEOF'
import json, os, sys
manifest_path, version, notes, published_at, platform_key, filename, sha256, size_bytes, fmt = sys.argv[1:]
platforms = {}
if os.path.isfile(manifest_path):
    try:
        with open(manifest_path, "r", encoding="utf-8") as f:
            existing = json.load(f)
        if existing.get("version") == version and isinstance(existing.get("platforms"), dict):
            platforms = existing["platforms"]
    except Exception:
        pass
platforms[platform_key] = {
    "file": filename,
    "sha256": sha256,
    "size_bytes": int(size_bytes),
    "format": fmt,
}
with open(manifest_path, "w", encoding="utf-8") as f:
    json.dump({
        "version": version,
        "notes": notes,
        "published_at": published_at,
        "platforms": platforms,
    }, f, indent=2)
PYEOF
else
  cat <<EOF > "$MANIFEST_PATH"
{
  "version": "${VERSION}",
  "notes": "${RELEASE_NOTES}",
  "published_at": "${PUBLISHED_AT}",
  "platforms": {
    "${PLATFORM_KEY}": {
      "file": "${UPDATE_FILE}",
      "sha256": "${UPDATE_SHA256}",
      "size_bytes": ${UPDATE_SIZE},
      "format": "raw_binary"
    }
  }
}
EOF
fi

echo "==> Auto-Update bundle ready in $RELEASE_DIR"
echo "    Artifact : $UPDATE_FILE ($UPDATE_SIZE bytes)"
echo "    SHA-256  : $UPDATE_SHA256"
echo "    Manifest : $MANIFEST_PATH"
echo "==> Done! Linux artifacts in $DIST_DIR"
