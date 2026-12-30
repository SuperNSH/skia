#!/usr/bin/env bash
set -euo pipefail
out=$(mkdir -p "${1:?usage: check-web.sh OUTPUT_DIR}" && cd "$1" && pwd)
cd "$(dirname "$0")/.."

CANVASKIT_WASM=11e13773783fec05d04a2f8c73b9ad46f98c33359ab680d835b7638bb3b87cde
CANVASKIT_JS_TEXT="both async and sync fetching of the wasm failed"
DRAWN_SCENES=46
MAX_DIFFERENCE=2

root=$PWD
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

chrome() {
  printf '#!/bin/sh\nexec google-chrome %s "$@"\n' "$2" > "$work/$1"
  chmod +x "$work/$1"
}

package() {
  local target=$1 dir=$2
  shift 2
  "$@" nsh package --target "$target" $([ "$target" = android ] && echo "--abi arm64-v8a") --app-version 0.1.0 --build 1 --out "$dir"
}

has_canvaskit_wasm() {
  find "$1" -name '*.wasm' -exec sha256sum {} + | grep -q "^$CANVASKIT_WASM "
}

cargo package -p nsh-skia --no-verify --allow-dirty
tar -xzf "$(find target/package -maxdepth 1 -name 'nsh-skia-[0-9]*.crate')" -C "$work"
crate=$(find "$work" -maxdepth 1 -type d -name 'nsh-skia-*')

mkdir "$work/app"
cd "$work/app"
nsh init .
nsh add --path "$crate"
cp "$root"/tests/web/* "$root/examples/parity/scenes.ts" .
nsh check

package web "$work/site"
has_canvaskit_wasm "$work/site" || { echo "the site has no CanvasKit with the pinned checksum" >&2; exit 1; }

chrome webgl --enable-unsafe-swiftshader
nsh test --target web --browser "$work/webgl" web.test.tsx 2>&1 | tee "$out/webgl.log"
grep -q 'ok the canvas uses WebGL' "$out/webgl.log"
grep -q 'ok a canvas comes back after its WebGL context is lost' "$out/webgl.log"
mv page.png "$out/webgl.png"

chrome software --disable-3d-apis
nsh test --target web --browser "$work/software" web.test.tsx 2>&1 | tee "$out/software.log"
grep -q 'ok the canvas uses software' "$out/software.log"
mv page.png "$out/software.png"

git clone --quiet --depth 1 --branch v3.14.0 https://github.com/wcandillon/react-native-skia "$work/reference"
[[ $(git -C "$work/reference" rev-parse HEAD) = f2d621a1* ]]
npm install --prefix "$root/tools/parity" --no-audit --no-fund
node "$root/tools/parity/compare.mjs" "$work/reference/packages/skia/src" "$out/webgl.log" "$out"
jq -e --argjson drawn "$DRAWN_SCENES" --argjson most "$MAX_DIFFERENCE" \
  '[.[] | select(.error == null)] | length == $drawn and all(.max <= $most)' "$out/results.json"

rm -rf .nsh "$work/site"
package web "$work/site" sudo unshare --net sudo --user "$USER" env HOME="$HOME" PATH="$PATH" CARGO_NET_OFFLINE=true
has_canvaskit_wasm "$work/site" || { echo "the site built without a network has no CanvasKit" >&2; exit 1; }

for target in linux android; do
  mkdir "$work/$target"
  package "$target" "$work/$target"
  find "$work/$target" -name '*.tar.gz' -execdir tar -xzf {} \;
  find "$work/$target" -name '*.apk' -execdir unzip -qo {} -d apk \;
  if has_canvaskit_wasm "$work/$target" || grep -rqaF "$CANVASKIT_JS_TEXT" "$work/$target"; then
    echo "the $target package holds CanvasKit" >&2
    exit 1
  fi
done
