#!/usr/bin/env bash
set -euo pipefail

binary="$1"
shift
dir="/data/local/tmp/nsh-skia-$(basename "$binary")"
trap 'adb shell rm -rf "$dir" < /dev/null' EXIT
adb shell mkdir -p "$dir" < /dev/null
adb push "$binary" "$dir/test" > /dev/null
adb shell "cd $dir && chmod +x test && NSH_SKIA_REQUIRE_GPU=${NSH_SKIA_REQUIRE_GPU:-} TMPDIR=$dir timeout -s KILL ${NSH_SKIA_TEST_LIMIT:-600} ./test $*" < /dev/null
