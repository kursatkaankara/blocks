#!/bin/bash
# Builds dist/Blocks-macOS.pkg for Apple silicon and Intel. Runs on macOS and needs both Rust
# targets: rustup target add aarch64-apple-darwin x86_64-apple-darwin
set -euo pipefail
cd "$(dirname "$0")/../.."

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
export MACOSX_DEPLOYMENT_TARGET=11.0
BLOCKS_BUILD=$(git rev-parse --short HEAD)
export BLOCKS_BUILD

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
root=$work/root
mkdir -p "$root/bin" dist

for target in aarch64-apple-darwin x86_64-apple-darwin; do
    cargo build --release --locked --target "$target"
done
lipo -create -output "$root/bin/blocks" target/{aarch64,x86_64}-apple-darwin/release/blocks
codesign --force --sign - "$root/bin/blocks"
cp -R examples AGENTS.md "$root/"

pkgbuild --root "$root" --install-location /usr/local/blocks --scripts packaging/macos/scripts \
    --identifier com.github.kursatkaankara.blocks --version "$version" "$work/component.pkg"
productbuild --distribution packaging/macos/distribution.xml --resources packaging/macos/resources \
    --package-path "$work" --version "$version" dist/Blocks-macOS.pkg
