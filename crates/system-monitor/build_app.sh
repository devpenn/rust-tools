#!/bin/bash
set -e

BINARY="system-info-demo"
APP_NAME="Rust 系统监控"
APP_DIR="target/release/${BINARY}.app"

echo "📦 构建 release 版本..."
cargo build --release

echo "📐 创建 .app 包..."
rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/Contents/MacOS"
mkdir -p "$APP_DIR/Contents/Resources"

cp "target/release/$BINARY" "$APP_DIR/Contents/MacOS/$BINARY"
chmod +x "$APP_DIR/Contents/MacOS/$BINARY"

cat > "$APP_DIR/Contents/Info.plist" << EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>${APP_NAME}</string>
    <key>CFBundleDisplayName</key>
    <string>${APP_NAME}</string>
    <key>CFBundleExecutable</key>
    <string>${BINARY}</string>
    <key>CFBundleIdentifier</key>
    <string>com.rust.system-info-demo</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleVersion</key>
    <string>1.0.0</string>
    <key>CFBundleShortVersionString</key>
    <string>1.0.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>LSMinimumSystemVersion</key>
    <string>10.15</string>
</dict>
</plist>
EOF

echo ""
echo "✅ 已生成: $APP_DIR"
echo "   双击即可运行, 不会弹出终端窗口"
