#!/bin/bash
# Builds "Blocks Editor.app" for Apple silicon and Intel. Runs on macOS and needs Apple's command
# line tools.
#   editor/build.sh <blocks program> <output folder>
#   editor/build.sh --tests <blocks program> <output folder>     the same windows, driven by Tests/
set -euo pipefail
main=Sources/main.swift
name="Blocks Editor"
archs=(arm64 x86_64)
if [ "${1:-}" = --tests ]; then
    main=Tests/main.swift
    name="Blocks Editor Tests"
    archs=("$(uname -m)")
    shift
fi
blocks=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
mkdir -p "$2"
app=$(cd "$2" && pwd)/$name.app
cd "$(dirname "$0")"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Helpers" "$app/Contents/Resources"

sources=("$main")
for file in Sources/*.swift; do
    [ "$file" = Sources/main.swift ] || sources+=("$file")
done
for arch in "${archs[@]}"; do
    swiftc -O -swift-version 5 -target "$arch-apple-macos11.0" -module-name BlocksEditor \
        -o "$work/$arch" "${sources[@]}" &
done
for job in $(jobs -p); do wait "$job"; done
lipo -create -output "$app/Contents/MacOS/Blocks Editor" "${archs[@]/#/$work/}"

cp "$blocks" "$app/Contents/Helpers/blocks"
cp -R ../examples "$app/Contents/Resources/examples"

mkdir "$work/AppIcon.iconset"
for size in 16 32 128 256 512; do
    sips -z $size $size icon.png --out "$work/AppIcon.iconset/icon_${size}x$size.png" >/dev/null
    sips -z $((size * 2)) $((size * 2)) icon.png --out "$work/AppIcon.iconset/icon_${size}x$size@2x.png" >/dev/null
done
iconutil -c icns "$work/AppIcon.iconset" -o "$app/Contents/Resources/AppIcon.icns"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' ../Cargo.toml | head -1)
cp Info.plist "$app/Contents/Info.plist"
plutil -replace CFBundleShortVersionString -string "$version" "$app/Contents/Info.plist"
plutil -replace CFBundleVersion -string "$version" "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist" >/dev/null

codesign --force --sign - "$app/Contents/Helpers/blocks"
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"
echo "$app"
