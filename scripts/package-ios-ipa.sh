#!/usr/bin/env bash
set -euo pipefail

# Packages KuKu Remote iOS ARM64 (`aarch64-apple-ios`) static library + main.mm + Info.plist + icons
# into a valid Apple ARM64 `.ipa` bundle (for AltStore, SideStore, TrollStore, Sideloadly, or Xcode signing).
ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
TARGET_ROOT="${CARGO_TARGET_DIR:-$ROOT_DIR/target}"
OUT_IPA="${1:-$TARGET_ROOT/aarch64-apple-ios/release/KuKu-Remote-ios-arm64-unsigned.ipa}"
STATIC_LIB="$TARGET_ROOT/aarch64-apple-ios/release/libkuku_remote_app_lib.a"
APPLE_GEN="$ROOT_DIR/kuku-remote/src-tauri/gen/apple"

if [ ! -f "$STATIC_LIB" ]; then
  echo "ERROR: Missing $STATIC_LIB — run: cargo build --release --target aarch64-apple-ios --lib -p kuku-remote-app" >&2
  exit 1
fi

SDK_PATH="$(xcrun --sdk iphoneos --show-sdk-path)"
DEV_DIR="$(xcode-select -p)"
SWIFT_TOOLCHAIN_LIB="$DEV_DIR/Toolchains/XcodeDefault.xctoolchain/usr/lib/swift/iphoneos"
TMP_BASE="${TMPDIR:-/tmp}"
mkdir -p "$TMP_BASE"
STAGE_DIR="$(mktemp -d "${TMP_BASE%/}/kuku-ios-ipa.XXXXXX")"
trap 'rm -rf "$STAGE_DIR"' EXIT

APP_DIR="$STAGE_DIR/Payload/KuKu Remote.app"
mkdir -p "$APP_DIR"

echo "==> Linking iOS ARM64 executable against $SDK_PATH..."
xcrun --sdk iphoneos clang++ \
  -arch arm64 \
  -isysroot "$SDK_PATH" \
  -mios-version-min=15.0 \
  -O2 \
  -ObjC \
  -I "$APPLE_GEN/Sources/kuku-remote-app" \
  -L "$SWIFT_TOOLCHAIN_LIB" \
  -L "$SDK_PATH/usr/lib/swift" \
  -Wl,-rpath,/usr/lib/swift \
  -x objective-c++ "$APPLE_GEN/Sources/kuku-remote-app/main.mm" \
  -x none "$STATIC_LIB" \
  -framework UIKit \
  -framework WebKit \
  -framework Foundation \
  -framework CoreFoundation \
  -framework CoreGraphics \
  -framework QuartzCore \
  -framework Metal \
  -framework MetalKit \
  -framework Security \
  -framework SystemConfiguration \
  -framework CoreText \
  -framework CoreImage \
  -framework AVFoundation \
  -framework CoreMedia \
  -framework CoreVideo \
  -framework LocalAuthentication \
  -framework ReplayKit \
  -framework UserNotifications \
  -liconv \
  -lz \
  -lc++ \
  -o "$APP_DIR/KuKu Remote"

echo "==> Installing Info.plist, icons, and assets..."
APP_VER="$(cat "$ROOT_DIR/VERSION" 2>/dev/null | tr -d '[:space:]' || echo "0.1.0")"
SHORT_VER="$(echo "$APP_VER" | awk -F. '{print $1"."$2"."$3}')"

cp "$APPLE_GEN/kuku-remote-app_iOS/Info.plist" "$APP_DIR/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleExecutable KuKu Remote" "$APP_DIR/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleIdentifier com.kukuvm.remote" "$APP_DIR/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleName KuKu Remote" "$APP_DIR/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleDisplayName KuKu Remote" "$APP_DIR/Info.plist" 2>/dev/null || \
  /usr/libexec/PlistBuddy -c "Add :CFBundleDisplayName string KuKu Remote" "$APP_DIR/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $SHORT_VER" "$APP_DIR/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion $APP_VER" "$APP_DIR/Info.plist"
/usr/libexec/PlistBuddy -c "Set :MinimumOSVersion 15.0" "$APP_DIR/Info.plist" 2>/dev/null || \
  /usr/libexec/PlistBuddy -c "Add :MinimumOSVersion string 15.0" "$APP_DIR/Info.plist"
/usr/libexec/PlistBuddy -c "Set :DTPlatformName iphoneos" "$APP_DIR/Info.plist" 2>/dev/null || \
  /usr/libexec/PlistBuddy -c "Add :DTPlatformName string iphoneos" "$APP_DIR/Info.plist"
/usr/libexec/PlistBuddy -c "Set :NSCameraUsageDescription KuKu Remote uses the camera to scan QR login and device pairing codes." "$APP_DIR/Info.plist" 2>/dev/null || \
  /usr/libexec/PlistBuddy -c "Add :NSCameraUsageDescription string KuKu Remote uses the camera to scan QR login and device pairing codes." "$APP_DIR/Info.plist"
/usr/libexec/PlistBuddy -c "Set :NSFaceIDUsageDescription KuKu Remote uses Face ID to unlock your security lock." "$APP_DIR/Info.plist" 2>/dev/null || \
  /usr/libexec/PlistBuddy -c "Add :NSFaceIDUsageDescription string KuKu Remote uses Face ID to unlock your security lock." "$APP_DIR/Info.plist"

if [ -d "$APPLE_GEN/Assets.xcassets/AppIcon.appiconset" ]; then
  cp "$APPLE_GEN/Assets.xcassets/AppIcon.appiconset/AppIcon-60x60@2x.png" "$APP_DIR/AppIcon60x60@2x.png" 2>/dev/null || true
  cp "$APPLE_GEN/Assets.xcassets/AppIcon.appiconset/AppIcon-60x60@3x.png" "$APP_DIR/AppIcon60x60@3x.png" 2>/dev/null || true
  cp "$APPLE_GEN/Assets.xcassets/AppIcon.appiconset/AppIcon-76x76@2x.png" "$APP_DIR/AppIcon76x76@2x~ipad.png" 2>/dev/null || true
  cp "$APPLE_GEN/Assets.xcassets/AppIcon.appiconset/AppIcon-512@2x.png" "$APP_DIR/AppIcon1024x1024.png" 2>/dev/null || true
  /usr/libexec/PlistBuddy -c "Add :CFBundleIcons dict" "$APP_DIR/Info.plist" 2>/dev/null || true
  /usr/libexec/PlistBuddy -c "Add :CFBundleIcons:CFBundlePrimaryIcon dict" "$APP_DIR/Info.plist" 2>/dev/null || true
  /usr/libexec/PlistBuddy -c "Add :CFBundleIcons:CFBundlePrimaryIcon:CFBundleIconFiles array" "$APP_DIR/Info.plist" 2>/dev/null || true
  /usr/libexec/PlistBuddy -c "Add :CFBundleIcons:CFBundlePrimaryIcon:CFBundleIconFiles:0 string AppIcon60x60" "$APP_DIR/Info.plist" 2>/dev/null || true
fi

if [ -d "$ROOT_DIR/kuku-remote/dist" ]; then
  rm -rf "$APPLE_GEN/assets"
  mkdir -p "$APPLE_GEN/assets"
  cp -R "$ROOT_DIR/kuku-remote/dist/"* "$APPLE_GEN/assets/"
fi
if [ -d "$APPLE_GEN/assets" ]; then
  cp -R "$APPLE_GEN/assets" "$APP_DIR/assets"
fi
printf 'APPL????' > "$APP_DIR/PkgInfo"

echo "==> Verifying ARM64 Mach-O binary..."
file "$APP_DIR/KuKu Remote"
lipo -info "$APP_DIR/KuKu Remote"

mkdir -p "$(dirname "$OUT_IPA")"
rm -f "$OUT_IPA"
(cd "$STAGE_DIR" && zip -qry "$OUT_IPA" Payload)
ls -lh "$OUT_IPA"
shasum -a 256 "$OUT_IPA"
