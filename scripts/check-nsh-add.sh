#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

root=$PWD
app=$(mktemp -d)
trap 'rm -rf "$app"' EXIT
cd "$app"
echo '{ "name": "consumer", "id": "dev.supernsh.consumer", "entry": "App.tsx" }' > nsh.json
cat > App.tsx <<'TSX'
import { mount, Text } from "nsh";
import { Canvas, Skia } from "nsh-skia";
import { SkiaHost } from "nsh-skia/native";

const label = `${typeof Canvas}:${typeof Skia.Paint}:${SkiaHost.hasGpuView()}`;

mount(() => <Text>{label}</Text>);
TSX
nsh init .
nsh add --path "$root"
nsh check
grep -rq 'hasGpuView' .nsh/types
sed -i.bak 's/Skia/Skiaa/g' App.tsx
if nsh check > check.log 2>&1; then echo "nsh check accepted a misspelled import" >&2; exit 1; fi
grep -q "Skiaa" check.log
