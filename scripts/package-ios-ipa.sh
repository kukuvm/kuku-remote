#!/usr/bin/env bash
set -euo pipefail

# Packages KuKu Remote iOS ARM64 (`aarch64-apple-ios`) static library + main.mm + compiled
# LaunchScreen.storyboardc + Assets.car + Info.plist + web assets into a valid unsigned Apple ARM64
# `.ipa` bundle (for Sideloadly, AltStore, SideStore, Feather, ESign, 爱思助手, TrollStore, or Xcode).
ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
if [ -d "$ROOT_DIR/src-tauri" ]; then
  REMOTE_DIR="$ROOT_DIR"
else
  REMOTE_DIR="$ROOT_DIR/kuku-remote"
fi
TARGET_ROOT="${CARGO_TARGET_DIR:-$ROOT_DIR/target}"
OUT_IPA="${1:-$TARGET_ROOT/aarch64-apple-ios/release/KuKu-Remote-ios-arm64-unsigned.ipa}"
if [[ "$OUT_IPA" != /* ]]; then
  OUT_IPA="$PWD/$OUT_IPA"
fi
STATIC_LIB="$TARGET_ROOT/aarch64-apple-ios/release/libkuku_remote_app_lib.a"
APPLE_GEN="$REMOTE_DIR/src-tauri/gen/apple"

if [ ! -f "$STATIC_LIB" ]; then
  echo "ERROR: Missing $STATIC_LIB — run: cargo build --release --target aarch64-apple-ios --lib -p kuku-remote-app --features tauri/custom-protocol" >&2
  exit 1
fi

if [ ! -f "$REMOTE_DIR/dist/index.html" ]; then
  echo "==> Building kuku-remote frontend dist/..."
  pnpm --dir "$REMOTE_DIR" build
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

MIN_IOS_VERSION="${IPHONEOS_DEPLOYMENT_TARGET:-14.0}"

echo "==> Linking iOS ARM64 executable against $SDK_PATH (minos=$MIN_IOS_VERSION)..."
xcrun --sdk iphoneos clang++ \
  -arch arm64 \
  -isysroot "$SDK_PATH" \
  "-mios-version-min=$MIN_IOS_VERSION" \
  -O2 \
  -Wl,-no_fixup_chains \
  -Wl,-dead_strip \
  -Wl,-ObjC \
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
  -framework AudioToolbox \
  -framework VideoToolbox \
  -framework CoreMedia \
  -framework CoreVideo \
  -framework LocalAuthentication \
  -framework ReplayKit \
  -weak_framework AVKit \
  -framework UserNotifications \
  -liconv \
  -lz \
  -lc++ \
  -o "$APP_DIR/KuKu Remote"

# Hard gate: never ship an iOS binary linked without `tauri/custom-protocol` (which proxies to localhost:1422 devUrl)
if strings "$APP_DIR/KuKu Remote" | grep -Fq "tauri ios dev --host"; then
  echo "ERROR: iOS binary contains dev-server proxy ('tauri ios dev --host')!" >&2
  echo "       Recompile kuku-remote-app with '--features tauri/custom-protocol' so frontendDist is embedded." >&2
  exit 1
fi

echo "==> Compiling LaunchScreen.storyboardc & Assets.car..."
APP_VER="$(cat "$ROOT_DIR/VERSION" 2>/dev/null | tr -d '[:space:]' || echo "0.1.0.0001")"
SHORT_VER="$(echo "$APP_VER" | awk -F. '{print $1"."$2"."$3}')"
BUILD_NUM_RAW="$(echo "$APP_VER" | awk -F. '{print $4}')"
if [[ "$BUILD_NUM_RAW" =~ ^[0-9]+$ ]]; then
  BUILD_CODE="$((1000 + 10#$BUILD_NUM_RAW))"
else
  BUILD_CODE="1001"
fi

plist_set() {
  local key="$1"
  local type="$2"
  local val="$3"
  /usr/libexec/PlistBuddy -c "Set :$key $val" "$APP_DIR/Info.plist" 2>/dev/null || \
    /usr/libexec/PlistBuddy -c "Add :$key $type $val" "$APP_DIR/Info.plist"
}

IOS_BUNDLE_ID="com.kukuvm.remote"
IOS_DISPLAY_NAME="KuKu Remote"
if [[ "${KUKU_COMMUNITY_BUILD:-0}" == "1" ]] || { [[ "${KUKU_OFFICIAL_RELEASE:-0}" != "1" ]] && [[ ! -d "$REMOTE_DIR/oss-overlay" ]]; }; then
  IOS_BUNDLE_ID="com.kukuvm.remote.oss"
  IOS_DISPLAY_NAME="KuKu Remote OSS"
fi

cp "$APPLE_GEN/kuku-remote-app_iOS/Info.plist" "$APP_DIR/Info.plist"
plist_set CFBundleDevelopmentRegion string "zh-CN"
plist_set CFBundleAllowMixedLocalizations bool true
plist_set CFBundleExecutable string "KuKu Remote"
plist_set CFBundleIdentifier string "$IOS_BUNDLE_ID"
plist_set CFBundleName string "$IOS_DISPLAY_NAME"
plist_set CFBundleDisplayName string "$IOS_DISPLAY_NAME"
plist_set CFBundleShortVersionString string "$SHORT_VER"
plist_set CFBundleVersion string "$BUILD_CODE"
plist_set KukuDisplayVersion string "$APP_VER"
plist_set MinimumOSVersion string "$MIN_IOS_VERSION"
plist_set DTPlatformName string "iphoneos"
plist_set UIFileSharingEnabled bool true
plist_set LSSupportsOpeningDocumentsInPlace bool true
plist_set UIViewControllerBasedStatusBarAppearance bool false
plist_set UIStatusBarStyle string "UIStatusBarStyleLightContent"
plist_set UIUserInterfaceStyle string "Dark"
plist_set NSCameraUsageDescription string "KuKu Remote uses the camera to scan QR login and device pairing codes."
plist_set NSFaceIDUsageDescription string "KuKu Remote uses Face ID to unlock your security lock."
plist_set NSPhotoLibraryUsageDescription string "KuKu Remote reads QR images when you choose a QR screenshot from Photos to sign in or pair devices."
plist_set KukuAppGroupIdentifier string "group.com.kukuvm.remote"
/usr/libexec/PlistBuddy -c "Delete :UIBackgroundModes" "$APP_DIR/Info.plist" 2>/dev/null || true
/usr/libexec/PlistBuddy -c "Add :UIBackgroundModes array" "$APP_DIR/Info.plist"
/usr/libexec/PlistBuddy -c "Add :UIBackgroundModes:0 string audio" "$APP_DIR/Info.plist"

# Build & embed ReplayKit Broadcast Upload Extension (`PlugIns/KukuReplayKitBroadcast.appex`) so iOS
# captures the ENTIRE system screen (Home Screen + all third-party apps) instead of in-app only.
IOS_PLUGIN_DIR="$REMOTE_DIR/plugins/tauri-plugin-kuku-ios"
EXT_SRC="$IOS_PLUGIN_DIR/Sources/KukuReplayKitBroadcastExtension.swift"
RING_HDR="$IOS_PLUGIN_DIR/CSources/include/kuku_ios_ring.h"
if [ -f "$EXT_SRC" ] && [ -f "$RING_HDR" ]; then
  echo "==> Building KukuReplayKitBroadcast.appex (minos=$MIN_IOS_VERSION)..."
  EXT_NAME="KukuReplayKitBroadcast"
  EXT_DIR="$APP_DIR/PlugIns/${EXT_NAME}.appex"
  EXT_MOD_DIR="$STAGE_DIR/ext-module"
  mkdir -p "$EXT_DIR" "$EXT_MOD_DIR"
  cat > "$EXT_MOD_DIR/module.modulemap" <<EOF
module CKukuIosRing {
  header "$RING_HDR"
  export *
}
EOF
  xcrun --sdk iphoneos swiftc \
    -target "arm64-apple-ios${MIN_IOS_VERSION}" \
    -sdk "$SDK_PATH" \
    -O \
    -application-extension \
    -emit-executable \
    -Xcc "-fmodule-map-file=$EXT_MOD_DIR/module.modulemap" \
    -I "$IOS_PLUGIN_DIR/CSources/include" \
    -Xlinker -e -Xlinker _NSExtensionMain \
    -Xlinker -no_fixup_chains \
    -Xlinker -dead_strip \
    -framework Foundation \
    -framework ReplayKit \
    -framework VideoToolbox \
    -framework CoreMedia \
    -framework CoreVideo \
    -framework ImageIO \
    "$EXT_SRC" \
    -o "$EXT_DIR/$EXT_NAME"

  EXT_PLIST="$EXT_DIR/Info.plist"
  cat > "$EXT_PLIST" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>zh-CN</string>
  <key>CFBundleDisplayName</key>
  <string>KuKu 远程屏幕共享</string>
  <key>CFBundleExecutable</key>
  <string>${EXT_NAME}</string>
  <key>CFBundleIdentifier</key>
  <string>${IOS_BUNDLE_ID}.broadcast</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>${EXT_NAME}</string>
  <key>CFBundlePackageType</key>
  <string>XPC!</string>
  <key>CFBundleShortVersionString</key>
  <string>${SHORT_VER}</string>
  <key>CFBundleVersion</key>
  <string>${BUILD_CODE}</string>
  <key>DTPlatformName</key>
  <string>iphoneos</string>
  <key>KukuAppGroupIdentifier</key>
  <string>group.com.kukuvm.remote</string>
  <key>MinimumOSVersion</key>
  <string>${MIN_IOS_VERSION}</string>
  <key>NSExtension</key>
  <dict>
    <key>NSExtensionPointIdentifier</key>
    <string>com.apple.broadcast-services-upload</string>
    <key>NSExtensionPrincipalClass</key>
    <string>KukuReplayKitBroadcastHandler</string>
    <key>RPBroadcastProcessMode</key>
    <string>RPBroadcastProcessModeSampleBuffer</string>
  </dict>
</dict>
</plist>
EOF
  plutil -lint "$EXT_PLIST"
  plutil -convert binary1 "$EXT_PLIST"
fi

# Generate shared App Group entitlements plist (`group.com.kukuvm.remote`) and embed into Mach-O
# `LC_CODE_SIGNATURE` so TrollStore (iOS 14-17) grants App Group shared memory directly and
# sideload signers (AltStore, SideStore, Feather, ESign, Sideloadly) detect & remap the App Group.
IOS_ENTITLEMENTS="$STAGE_DIR/kuku-ios.entitlements"
cat > "$IOS_ENTITLEMENTS" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>com.apple.security.application-groups</key>
  <array>
    <string>group.com.kukuvm.remote</string>
  </array>
</dict>
</plist>
EOF
plutil -lint "$IOS_ENTITLEMENTS"
if [ -d "$APP_DIR/PlugIns/KukuReplayKitBroadcast.appex" ]; then
  /usr/bin/codesign --force --sign - --entitlements "$IOS_ENTITLEMENTS" --timestamp=none "$APP_DIR/PlugIns/KukuReplayKitBroadcast.appex"
fi

# Compile LaunchScreen.storyboard -> LaunchScreen.storyboardc when ibtool is initialized;
# otherwise switch to Apple's official iOS 14+ UILaunchScreen dict (eliminates UIKit missing-NIB crash!).
LAUNCH_COMPILED=0
if [ -f "$APPLE_GEN/LaunchScreen.storyboard" ]; then
  if xcrun ibtool \
    --errors --warnings --notices \
    --output-format human-readable-text \
    --compile "$APP_DIR/LaunchScreen.storyboardc" \
    "$APPLE_GEN/LaunchScreen.storyboard" >/dev/null 2>&1 && [ -d "$APP_DIR/LaunchScreen.storyboardc" ]; then
    LAUNCH_COMPILED=1
  fi
fi
if [ "$LAUNCH_COMPILED" -eq 0 ]; then
  echo "    (ibtool unavailable — using native iOS 14+ UILaunchScreen + Dark appearance in Info.plist)"
  rm -rf "$APP_DIR/LaunchScreen.storyboardc"
  /usr/libexec/PlistBuddy -c "Delete :UILaunchStoryboardName" "$APP_DIR/Info.plist" 2>/dev/null || true
  /usr/libexec/PlistBuddy -c "Delete :UILaunchScreen" "$APP_DIR/Info.plist" 2>/dev/null || true
  /usr/libexec/PlistBuddy -c "Add :UILaunchScreen dict" "$APP_DIR/Info.plist"
fi

# Always copy standard loose AppIcon PNGs into the .app bundle so iOS SpringBoard & sideload tools
# (Sideloadly, AltStore, SideStore, Feather, ESign, TrollStore) always resolve the app icon.
if [ -d "$APPLE_GEN/Assets.xcassets/AppIcon.appiconset" ]; then
  cp "$APPLE_GEN/Assets.xcassets/AppIcon.appiconset/AppIcon-60x60@2x.png" "$APP_DIR/AppIcon60x60@2x.png" 2>/dev/null || true
  cp "$APPLE_GEN/Assets.xcassets/AppIcon.appiconset/AppIcon-60x60@3x.png" "$APP_DIR/AppIcon60x60@3x.png" 2>/dev/null || true
  cp "$APPLE_GEN/Assets.xcassets/AppIcon.appiconset/AppIcon-76x76@1x.png" "$APP_DIR/AppIcon76x76~ipad.png" 2>/dev/null || true
  cp "$APPLE_GEN/Assets.xcassets/AppIcon.appiconset/AppIcon-76x76@2x.png" "$APP_DIR/AppIcon76x76@2x~ipad.png" 2>/dev/null || true
  cp "$APPLE_GEN/Assets.xcassets/AppIcon.appiconset/AppIcon-83.5x83.5@2x.png" "$APP_DIR/AppIcon83.5x83.5@2x~ipad.png" 2>/dev/null || true
  cp "$APPLE_GEN/Assets.xcassets/AppIcon.appiconset/AppIcon-512@2x.png" "$APP_DIR/AppIcon1024x1024.png" 2>/dev/null || true
fi

# Compile Assets.xcassets -> Assets.car when actool is initialized; otherwise write standard CFBundleIcons dicts.
ASSETS_COMPILED=0
if [ -d "$APPLE_GEN/Assets.xcassets" ]; then
  if xcrun actool \
    --output-format human-readable-text \
    --notices --warnings \
    --platform iphoneos \
    --minimum-deployment-target "$MIN_IOS_VERSION" \
    --target-device iphone \
    --target-device ipad \
    --app-icon AppIcon \
    --output-partial-info-plist "$STAGE_DIR/assetcatalog_info.plist" \
    --compile "$APP_DIR" \
    "$APPLE_GEN/Assets.xcassets" >/dev/null 2>&1 && [ -f "$APP_DIR/Assets.car" ]; then
    ASSETS_COMPILED=1
    if [ -f "$STAGE_DIR/assetcatalog_info.plist" ]; then
      /usr/libexec/PlistBuddy -c "Delete :CFBundleIcons" "$APP_DIR/Info.plist" 2>/dev/null || true
      /usr/libexec/PlistBuddy -c "Delete :CFBundleIcons~ipad" "$APP_DIR/Info.plist" 2>/dev/null || true
      /usr/libexec/PlistBuddy -c "Merge $STAGE_DIR/assetcatalog_info.plist" "$APP_DIR/Info.plist"
    fi
  fi
fi
if [ "$ASSETS_COMPILED" -eq 0 ]; then
  echo "    (actool unavailable — writing standard CFBundleIcons / CFBundleIcons~ipad PNG entries)"
  /usr/libexec/PlistBuddy -c "Delete :CFBundleIcons" "$APP_DIR/Info.plist" 2>/dev/null || true
  /usr/libexec/PlistBuddy -c "Add :CFBundleIcons dict" "$APP_DIR/Info.plist"
  /usr/libexec/PlistBuddy -c "Add :CFBundleIcons:CFBundlePrimaryIcon dict" "$APP_DIR/Info.plist"
  /usr/libexec/PlistBuddy -c "Add :CFBundleIcons:CFBundlePrimaryIcon:CFBundleIconFiles array" "$APP_DIR/Info.plist"
  /usr/libexec/PlistBuddy -c "Add :CFBundleIcons:CFBundlePrimaryIcon:CFBundleIconFiles:0 string AppIcon60x60" "$APP_DIR/Info.plist"
  /usr/libexec/PlistBuddy -c "Delete :CFBundleIcons~ipad" "$APP_DIR/Info.plist" 2>/dev/null || true
  /usr/libexec/PlistBuddy -c "Add :CFBundleIcons~ipad dict" "$APP_DIR/Info.plist"
  /usr/libexec/PlistBuddy -c "Add :CFBundleIcons~ipad:CFBundlePrimaryIcon dict" "$APP_DIR/Info.plist"
  /usr/libexec/PlistBuddy -c "Add :CFBundleIcons~ipad:CFBundlePrimaryIcon:CFBundleIconFiles array" "$APP_DIR/Info.plist"
  /usr/libexec/PlistBuddy -c "Add :CFBundleIcons~ipad:CFBundlePrimaryIcon:CFBundleIconFiles:0 string AppIcon60x60" "$APP_DIR/Info.plist"
  /usr/libexec/PlistBuddy -c "Add :CFBundleIcons~ipad:CFBundlePrimaryIcon:CFBundleIconFiles:1 string AppIcon76x76" "$APP_DIR/Info.plist"
  /usr/libexec/PlistBuddy -c "Add :CFBundleIcons~ipad:CFBundlePrimaryIcon:CFBundleIconFiles:2 string AppIcon83.5x83.5" "$APP_DIR/Info.plist"
fi

# Verify no unexpanded $(...) Xcode placeholders remain in Info.plist
if grep -q '\$(' "$APP_DIR/Info.plist"; then
  echo "ERROR: Unexpanded Xcode placeholder found in $APP_DIR/Info.plist:" >&2
  grep '\$(' "$APP_DIR/Info.plist" >&2
  exit 1
fi
plutil -lint "$APP_DIR/Info.plist"
plutil -convert binary1 "$APP_DIR/Info.plist"

if [ -d "$REMOTE_DIR/dist" ]; then
  rm -rf "$APPLE_GEN/assets"
  mkdir -p "$APPLE_GEN/assets"
  cp -R "$REMOTE_DIR/dist/"* "$APPLE_GEN/assets/"
fi
if [ -d "$APPLE_GEN/assets" ]; then
  cp -R "$APPLE_GEN/assets" "$APP_DIR/assets"
fi
printf 'APPL????' > "$APP_DIR/PkgInfo"

echo "==> Embedding App Group entitlements into KuKu Remote.app..."
/usr/bin/codesign --force --sign - --entitlements "$IOS_ENTITLEMENTS" --timestamp=none "$APP_DIR"

echo "==> Verifying ARM64 Mach-O binary & bundle contents..."
file "$APP_DIR/KuKu Remote"
lipo -info "$APP_DIR/KuKu Remote"
/usr/bin/codesign -d --entitlements - "$APP_DIR" >/dev/null

mkdir -p "$(dirname "$OUT_IPA")"
rm -f "$OUT_IPA"
(cd "$STAGE_DIR" && zip -qry "$OUT_IPA" Payload)
ls -lh "$OUT_IPA"
shasum -a 256 "$OUT_IPA"
