#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

URL=https://registry.npmjs.org/react-native-skia/-/react-native-skia-3.14.0.tgz
SHA512=xO+41DQ+3vlZsqJ1IsCkeVt0yH0uNSKB3IPVnZliE2IgHn9pLwOPbf1MsXGx/1eNob2lCp0Hp1J+wEZo/meFWw==
VENDORED=tsx/web/vendor/react-native-skia

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
curl -fsSL --retry 3 -o "$work/package.tgz" "$URL"
[ "$(openssl dgst -sha512 -binary "$work/package.tgz" | base64 | tr -d '\n')" = "$SHA512" ] || { echo "$URL has another checksum" >&2; exit 1; }
tar -xzf "$work/package.tgz" -C "$work"

cmp "$VENDORED/LICENSE.md" "$work/package/LICENSE.md"
(cd "$VENDORED" && find . -type f ! -path ./LICENSE.md) > "$work/files"
while read -r file; do
  cmp "$VENDORED/$file" "$work/package/lib/module/$file"
done < "$work/files"
echo "$(wc -l < "$work/files") files are react-native-skia 3.14.0's"
