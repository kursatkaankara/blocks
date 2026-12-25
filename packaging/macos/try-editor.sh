#!/bin/bash
# Installs dist/Blocks-Editor-macOS.pkg on a throwaway Mac (CI) and opens a .blk file the way a
# double click does.
set -euo pipefail
cd "$(dirname "$0")/../.."
[ "${CI:-}" = true ] || { echo "only for CI" >&2; exit 2; }

sudo installer -pkg dist/Blocks-Editor-macOS.pkg -target /
app="/Applications/Blocks Editor.app"
codesign --verify --deep --strict "$app"
lipo -archs "$app/Contents/MacOS/Blocks Editor"
lipo -archs "$app/Contents/Helpers/blocks"
"$app/Contents/Helpers/blocks" --version

file=$(mktemp -d)/deneme.blk
cp examples/01_hello_blocks.blk "$file"
cat > "$file.swift" <<S
import AppKit
print(NSWorkspace.shared.urlForApplication(toOpen: URL(fileURLWithPath: CommandLine.arguments[1]))?.path ?? "none")
S
swiftc -o "$file.opener" "$file.swift"
for _ in $(seq 20); do
    opener=$("$file.opener" "$file")
    [ "$opener" = none ] || break
    sleep 0.5
done
echo "double click opens: $opener"
[ "$opener" = "$app" ]
arch -x86_64 /usr/bin/true && archs="arm64 x86_64" || archs=arm64
for arch in $archs; do
    open --arch "$arch" "$file"
    for _ in $(seq 40); do
        pgrep -f "$app/Contents/MacOS" >/dev/null && break
        sleep 0.5
    done
    sleep 5
    echo "$arch: $(pgrep -lf "$app/Contents/MacOS")" # still there: it did not crash
    pkill -f "$app/Contents/MacOS"
    sleep 2
done
