#!/bin/bash
# アプリ（file-classifier.app）を作り、必要なら /Applications に入れる（PLAN.md §9.20）。
#
#   scripts/bundle.sh            # dist/file-classifier.app を作る
#   scripts/bundle.sh --install  # 作ってから /Applications に入れる（動いていれば終了させてから置き換える）
#
# 版は Cargo.toml の [workspace.package] version から取る。署名はアドホック（この Mac で使うため）。
set -euo pipefail

cd "$(dirname "$0")/.."
NAME=file-classifier
BUNDLE_ID=com.ikotera.file-classifier
VERSION=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
APP=dist/$NAME.app

echo "==> $NAME $VERSION をビルド"
cargo build --release -p fc-app -p fc-cli

echo "==> $APP を作る"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/$NAME "$APP/Contents/MacOS/$NAME"
# CLI（fc）も同梱する。端末から使うときは Contents/MacOS/fc を PATH の通った所にリンクする
cp target/release/fc "$APP/Contents/MacOS/fc"

# アイコン: scripts/make_icon.swift で描いた PNG から icns を作る
ICONSET=$(mktemp -d)/AppIcon.iconset
mkdir -p "$ICONSET"
swift scripts/make_icon.swift "$ICONSET/src.png"
for s in 16 32 128 256 512; do
  sips -z $s $s "$ICONSET/src.png" --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) "$ICONSET/src.png" --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
rm "$ICONSET/src.png"
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>$NAME</string>
  <key>CFBundleDisplayName</key><string>$NAME</string>
  <key>CFBundleExecutable</key><string>$NAME</string>
  <key>CFBundleIdentifier</key><string>$BUNDLE_ID</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>CFBundleDevelopmentRegion</key><string>ja</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.productivity</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
</dict>
</plist>
PLIST

codesign --force --deep --sign - "$APP"
codesign --verify --deep --strict "$APP"
echo "==> 作成: ${APP}（$(du -sh "$APP" | cut -f1)）"

if [[ "${1:-}" == "--install" ]]; then
  DEST=/Applications/$NAME.app
  # 動いていれば終了させる（置き換え中に古い実行ファイルが使われないように）
  osascript -e "tell application id \"$BUNDLE_ID\" to quit" >/dev/null 2>&1 || true
  pkill -x "$NAME" 2>/dev/null || true
  rm -rf "$DEST"
  ditto "$APP" "$DEST"
  # Launchpad・Spotlight にすぐ出るよう、Launch Services に登録し直す
  /System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$DEST"
  echo "==> インストール: ${DEST}"
fi
