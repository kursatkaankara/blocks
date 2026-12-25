#!/bin/bash
# Builds the editor's tests and runs them. They open windows and take about a minute.
#   [PICTURES=<folder>] editor/test.sh <blocks program>
set -euo pipefail
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
"$(dirname "$0")/build.sh" --tests "$1" "$work"
app="$work/Blocks Editor Tests.app"
# Without this, macOS does not know yet what a .blk file is.
register=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
$register -f "$app"
status=0
"$app/Contents/MacOS/Blocks Editor" || status=$?
$register -u "$app"
exit $status
