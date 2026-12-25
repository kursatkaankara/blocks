#!/bin/bash
# Installs dist/Blocks-macOS.pkg on a throwaway Mac (CI) as if Rust had never been there, and uses
# it the way a program with a short PATH would. It moves the Rust toolchain away: do not run this
# on your own computer.
set -euo pipefail
cd "$(dirname "$0")/../.."
[ "${CI:-}" = true ] || { echo "only for CI" >&2; exit 2; }

mv ~/.cargo ~/.cargo.away
mv ~/.rustup ~/.rustup.away
ls -l /opt/homebrew/bin/rustc /usr/local/bin/rustc 2>/dev/null || true

sudo installer -pkg dist/Blocks-macOS.pkg -target /
grep "blocks: " /var/log/install.log || true

clean() { env -i HOME="$HOME" PATH=/usr/local/bin:/usr/bin:/bin TMPDIR="$TMPDIR" "$@"; }
work=$(mktemp -d)
cd "$work"
clean blocks --version
lipo -archs /usr/local/blocks/bin/blocks
arch -x86_64 /usr/local/bin/blocks --version || echo "no Rosetta here; the Intel half was not run"
test -x ~/.cargo/bin/rustc
for f in /usr/local/blocks/examples/*.blk; do
    clean blocks verify "$f" --strict | tail -1
done
clean blocks run /usr/local/blocks/examples/01_hello_blocks.blk > vm.txt
clean blocks build /usr/local/blocks/examples/01_hello_blocks.blk -o hello
./hello > native.txt
diff vm.txt native.txt
cat native.txt
