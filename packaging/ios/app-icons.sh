#!/bin/sh
# Compiles the primary and alternate app icons into Gnobbi.app and merges their keys into its Info.plist.
# Usage: app-icons.sh <Gnobbi.app> <work-dir> <iphoneos|iphonesimulator>
# One 1024 opaque image per set: Xcode 15+ derives every size from it (single-size icon).
set -eu
app=$1; w=$2; platform=$3; store=$(cd "$(dirname "$0")/../store" && pwd); cat=$w/Assets.xcassets
rm -rf "$cat"; mkdir -p "$cat"; echo '{"info":{"author":"xcode","version":1}}' > "$cat/Contents.json"
# Set names other than AppIcon are the ones passed to setAlternateIconName (IconChoice::ios_alternate).
for pair in AppIcon:apple-1024 gnomo:apple-gnomo-1024 mostriciattolo:apple-mostriciattolo-1024; do
  d=$cat/${pair%:*}.appiconset; mkdir -p "$d"; cp "$store/${pair#*:}.png" "$d/icon.png"
  echo '{"images":[{"filename":"icon.png","idiom":"universal","platform":"ios","size":"1024x1024"}],"info":{"author":"xcode","version":1}}' > "$d/Contents.json"
done
xcrun actool "$cat" --compile "$app" --platform "$platform" --minimum-deployment-target 17.0 --app-icon AppIcon \
  --alternate-app-icon gnomo --alternate-app-icon mostriciattolo \
  --target-device iphone --target-device ipad --output-partial-info-plist "$w/icon.plist" >/dev/null
/usr/libexec/PlistBuddy -c "Merge $w/icon.plist" "$app/Info.plist"
