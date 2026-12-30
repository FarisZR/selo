#!/usr/bin/env bash
# A dSYM is useful only when its UUID matches the exact slice we ship.
set -euo pipefail
binary=$1
shift
ids() {
    xcrun dwarfdump --uuid "$@" | awk '/^UUID:/{print $2, $3}' | sort
}
expected=$(ids "$binary")
if [[ -z $expected || $expected != "$(ids "$@")" ]]; then
    echo "Missing or mismatched dSYM for $binary" >&2
    exit 1
fi
for symbols in "$@"; do
    otool -l "$symbols"/Contents/Resources/DWARF/* | grep -F 'sectname __debug_line' >/dev/null
done
if otool -l "$binary" | grep -F 'segname __DWARF' >/dev/null; then
    echo "Unexpected embedded debug information in $binary" >&2
    exit 1
fi
if [[ $binary != *.dylib ]]; then
    otool -L "$binary" | grep -F '/MetricKit.framework/'
fi
