#!/bin/sh
set -eu

: "${MONITOR_KVM_SIGN_IDENTITY:?Set MONITOR_KVM_SIGN_IDENTITY to your Developer ID Application signing identity}"
cd "$(dirname "$0")/.."
cargo build --locked --features gui --bin monitor-kvm-gui
target_dir=${CARGO_TARGET_DIR:-target}
bundle="$target_dir/MonitorKVM.app"
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources"
icons=$(mktemp -d)
trap 'rm -rf "$icons"' EXIT
mkdir "$icons/MonitorKVM.iconset"
for size in 16 32 128 256 512; do
    sips -z "$size" "$size" assets/MonitorKVM.png --out "$icons/MonitorKVM.iconset/icon_${size}x${size}.png" >/dev/null
    twice=$((size * 2))
    sips -z "$twice" "$twice" assets/MonitorKVM.png --out "$icons/MonitorKVM.iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$icons/MonitorKVM.iconset" -o "$bundle/Contents/Resources/MonitorKVM.icns"
cp "$target_dir/debug/monitor-kvm-gui" "$bundle/Contents/MacOS/monitor-kvm-gui.new"
mv "$bundle/Contents/MacOS/monitor-kvm-gui.new" "$bundle/Contents/MacOS/monitor-kvm-gui"
cat >"$bundle/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>dev.monitor-kvm.phase1</string>
<key>CFBundleIconFile</key><string>MonitorKVM.icns</string>
<key>CFBundleName</key><string>MonitorKVM</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleExecutable</key><string>monitor-kvm-gui</string>
<key>NSLocalNetworkUsageDescription</key><string>Discover and pair the two computers sharing your LG KVM.</string>
<key>NSBonjourServices</key><array><string>_monitor-kvm._tcp</string></array>
</dict></plist>
PLIST
codesign --force --options runtime --timestamp=none --sign "$MONITOR_KVM_SIGN_IDENTITY" "$bundle"
codesign --verify --strict "$bundle"
