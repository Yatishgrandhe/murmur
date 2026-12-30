#!/bin/sh
# Makes "Murmur Blood.app" and, with --dmg, murmur-blood-<version>-arm64.dmg in blood/target.
# Needs blood on PATH, whisper built (whisper/build-whisper.sh) and the speech model in
# src-tauri/resources. Signs ad hoc unless MURMUR_SIGN names an identity.
set -eu
blood=$(cd "$(dirname "$0")/.." && pwd)
repo=$(cd "$blood/.." && pwd)
version=$(sed -n 's/^pub const VERSION: str = "\(.*\)"/\1/p' "$blood/app/commands.blood")
[ -n "$version" ] || { echo "no version" >&2; exit 1; }
grep -q "version: \"$version\"" "$blood/app/package.blood" || { echo "package.blood has another version" >&2; exit 1; }
model="$repo/src-tauri/resources/ggml-small.en-q5_1.bin"
[ -f "$model" ] || { echo "missing $model" >&2; exit 1; }
sign=${MURMUR_SIGN:--}
out="$blood/target"
app="$out/Murmur Blood.app"
mkdir -p "$out"
(cd "$blood" && blood build app --release -o "$out/murmur-blood")
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources/models"
cp "$out/murmur-blood" "$app/Contents/MacOS/murmur-blood"
strip -x "$app/Contents/MacOS/murmur-blood"
res="$app/Contents/Resources"
cp -R "$repo/ui" "$res/ui"
cp "$repo/src-tauri/icons/tray.png" "$res/tray.png"
cp "$repo/src-tauri/icons/icon.icns" "$res/icon.icns"
cp -c "$model" "$res/models/" 2>/dev/null || cp "$model" "$res/models/"
plist="$app/Contents/Info.plist"
cp "$repo/src-tauri/Info.plist" "$plist"
set_key() { /usr/libexec/PlistBuddy -c "Add :$1 string $2" "$plist"; }
set_key CFBundleIdentifier app.murmur.blood
set_key CFBundleName "Murmur Blood"
set_key CFBundleDisplayName "Murmur Blood"
set_key CFBundleExecutable murmur-blood
set_key CFBundlePackageType APPL
set_key CFBundleIconFile icon.icns
set_key CFBundleShortVersionString "$version"
set_key CFBundleVersion "$version"
set_key LSMinimumSystemVersion 15.0
/usr/libexec/PlistBuddy -c "Add :NSHighResolutionCapable bool true" "$plist"
xattr -cr "$app"
codesign --force --options runtime --entitlements "$repo/src-tauri/Entitlements.plist" --sign "$sign" "$app"
codesign --verify --strict "$app"
echo "$app"
if [ "${1:-}" = --dmg ]; then
  dmg="$out/murmur-blood-$version-arm64.dmg"
  stage=$(mktemp -d)
  trap 'rm -rf "$stage"' EXIT
  cp -cR "$app" "$stage/"
  ln -s /Applications "$stage/Applications"
  rm -f "$dmg"
  hdiutil create -quiet -volname "Murmur Blood" -srcfolder "$stage" -format ULFO "$dmg"
  echo "$dmg"
fi
