#!/bin/bash
# Build the release binary, create .app bundle, and package into .dmg
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_DIR="$(dirname "$SCRIPT_DIR")"
APP_NAME="SSM Tunnel Manager"
BUNDLE_NAME="$APP_NAME.app"
DMG_NAME="SSM-Tunnel-Manager"
VERSION=$(grep '^version' "$PROJECT_DIR/Cargo.toml" | head -1 | sed 's/.*"\(.*\)".*/\1/')
BUILD_DIR="$PROJECT_DIR/build"
APP_DIR="$BUILD_DIR/$BUNDLE_NAME"
DMG_PATH="$BUILD_DIR/$DMG_NAME-$VERSION.dmg"

echo "=== SSM Tunnel Manager DMG Builder ==="
echo "Version: $VERSION"
echo ""

# Detect architecture
ARCH=$(uname -m)
if [ "$ARCH" = "arm64" ]; then
    RUST_TARGET="aarch64-apple-darwin"
else
    RUST_TARGET="x86_64-apple-darwin"
fi
echo "Target: $RUST_TARGET"

# Step 1: Build release binary
echo ""
echo "--- Step 1: Building release binary ---"
cd "$PROJECT_DIR"
cargo build --release --target "$RUST_TARGET"
BINARY="$PROJECT_DIR/target/$RUST_TARGET/release/ssm-tunnel-manager"

if [ ! -f "$BINARY" ]; then
    echo "Error: Binary not found at $BINARY"
    exit 1
fi
echo "Binary size: $(du -h "$BINARY" | cut -f1)"

# Step 2: Generate icon if needed
echo ""
echo "--- Step 2: Generating app icon ---"
if [ ! -f "$PROJECT_DIR/assets/AppIcon.icns" ]; then
    bash "$SCRIPT_DIR/generate-icon.sh"
fi

# Step 3: Create .app bundle
echo ""
echo "--- Step 3: Creating .app bundle ---"
rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/Contents/MacOS"
mkdir -p "$APP_DIR/Contents/Resources"

# Copy binary
cp "$BINARY" "$APP_DIR/Contents/MacOS/ssm-tunnel-manager"

# Copy Info.plist
cp "$PROJECT_DIR/assets/Info.plist" "$APP_DIR/Contents/"

# Copy icon
if [ -f "$PROJECT_DIR/assets/AppIcon.icns" ]; then
    cp "$PROJECT_DIR/assets/AppIcon.icns" "$APP_DIR/Contents/Resources/"
fi

# Create PkgInfo
echo -n "APPL????" > "$APP_DIR/Contents/PkgInfo"

echo "App bundle created: $APP_DIR"

# Step 4: Sign the app (ad-hoc if no identity provided)
echo ""
echo "--- Step 4: Code signing ---"
SIGNING_IDENTITY="${SIGNING_IDENTITY:--}"
if [ "$SIGNING_IDENTITY" = "-" ]; then
    echo "Using ad-hoc signing (set SIGNING_IDENTITY env var for distribution signing)"
fi
codesign --force --deep --sign "$SIGNING_IDENTITY" "$APP_DIR"
echo "Signed with identity: $SIGNING_IDENTITY"

# Step 5: Create DMG
echo ""
echo "--- Step 5: Creating DMG ---"
rm -f "$DMG_PATH"

# Create a temporary directory for DMG contents
DMG_STAGING="$BUILD_DIR/dmg-staging"
rm -rf "$DMG_STAGING"
mkdir -p "$DMG_STAGING"

# Copy app to staging
cp -R "$APP_DIR" "$DMG_STAGING/"

# Create Applications symlink
ln -s /Applications "$DMG_STAGING/Applications"

# Create DMG
hdiutil create \
    -volname "$APP_NAME" \
    -srcfolder "$DMG_STAGING" \
    -ov \
    -format UDZO \
    "$DMG_PATH"

# Clean up staging
rm -rf "$DMG_STAGING"

echo ""
echo "=== Build Complete ==="
echo "App bundle: $APP_DIR"
echo "DMG file:   $DMG_PATH"
echo "DMG size:   $(du -h "$DMG_PATH" | cut -f1)"
echo ""
echo "To install: Open the .dmg and drag '$APP_NAME' to Applications"
