#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ "$(uname -s)" != Darwin ]]; then
  echo "This script requires macOS." >&2
  exit 1
fi

mkdir -p target/swift-module-cache
export MACOSX_DEPLOYMENT_TARGET=12.0
build_swift() {
  swiftc -O -target "$1-apple-macosx$MACOSX_DEPLOYMENT_TARGET" \
    -module-cache-path target/swift-module-cache \
    macos/MouseMacro.swift macos/MacroModel.swift macos/KeyNames.swift macos/MacroViews.swift \
    -o "$2" -framework AppKit
}

case "${1:-}" in
  "")
    app=target/mouseHelper.app
    ;;
  --dmg)
    version=$(plutil -extract CFBundleShortVersionString raw macos/Info.plist)
    package=$(cargo pkgid --locked)
    if [[ "${package##*@}" != "$version" || "${2:-v$version}" != "v$version" ]]; then
      echo "Expected Cargo version $version and tag v$version to match Info.plist" >&2
      exit 1
    fi
    # Stage only the signed bundle and Applications link, never a previous local build.
    work=$(mktemp -d "$PWD/target/dmg.XXXXXXXX")
    trap 'rm -rf "$work"' EXIT
    app="$work/volume/mouseHelper.app"
    ;;
  *)
    echo "Usage: $0 [--dmg [vX.Y.Z]]" >&2
    exit 1
    ;;
esac

bin="$app/Contents/MacOS"
mkdir -p "$bin" "$app/Contents/Resources"
if [[ "${1:-}" == --dmg ]]; then
  cargo build --locked --release --target aarch64-apple-darwin --target x86_64-apple-darwin
  build_swift arm64 "$work/arm64"
  build_swift x86_64 "$work/x86_64"
  lipo -create "$work/arm64" "$work/x86_64" -output "$bin/mouseHelper"
  lipo -create target/{aarch64,x86_64}-apple-darwin/release/mousehelper-engine -output "$bin/mouseHelper-engine"
  for executable in "$bin/mouseHelper" "$bin/mouseHelper-engine"; do
    lipo "$executable" -verify_arch arm64
    lipo "$executable" -verify_arch x86_64
  done
else
  cargo build --locked --release
  build_swift "$(uname -m)" "$bin/mouseHelper"
  cp target/release/mousehelper-engine "$bin/mouseHelper-engine"
fi
cp macos/Info.plist "$app/Contents/Info.plist"
cp macos/Assets/AppIcon.icns "$app/Contents/Resources/AppIcon.icns"
codesign --force --sign - --identifier local.mousehelper.engine "$bin/mouseHelper-engine"
codesign --force --sign - --identifier local.mousehelper.app "$app"
codesign --verify --deep --strict "$app"

if [[ "${1:-}" == --dmg ]]; then
  ln -s /Applications "$work/volume/Applications"
  dmg="mouseHelper-$version-universal.dmg"
  hdiutil create -volname mouseHelper -srcfolder "$work/volume" -format UDZO "$work/$dmg"
  hdiutil verify "$work/$dmg"
  mv "$work/$dmg" target/
  (cd target && shasum -a 256 "$dmg" > "$dmg.sha256")
  echo "Built target/$dmg"
else
  echo "Built $app"
fi
