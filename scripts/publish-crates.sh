#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

CRATES=(nsh-skia)
# rust-skia 0.157.0 with this repository's change (docs/architecture.md "Engine"), published under its own
# names before nsh-skia, at their own fixed version. Each line: crate, then its directory.
VENDORED=("nsh-skia-bindings vendor/skia-bindings" "nsh-skia-safe vendor/skia-safe")
TRIES=${TRIES:-30}
WAIT=${WAIT:-10}
LIMIT_TRIES=${LIMIT_TRIES:-24}
LIMIT_WAIT=${LIMIT_WAIT:-620}

LOCKED=()
git ls-files --error-unmatch Cargo.lock > /dev/null 2>&1 && LOCKED=(--locked)

index() {
  local body status
  body=$(mktemp)
  status=$(curl -sSL --max-time 30 --retry 3 -o "$body" -w '%{http_code}' "https://index.crates.io/${1:0:2}/${1:2:2}/$1")
  case $status in
    200) cat "$body" ;;
    404) ;;
    *) echo "crates.io index answered $status for $1" >&2; rm -f "$body"; return 1 ;;
  esac
  rm -f "$body"
}

has() {
  local lines
  lines=$(index "$1") || exit 1
  grep -qF "\"vers\":\"$2\"" <<< "$lines"
}

crate_version() {
  cargo metadata --no-deps --format-version 1 ${LOCKED[@]+"${LOCKED[@]}"} | jq -er --arg c "$1" '.packages[] | select(.name == $c) | .version'
}

vendored_version() {
  cargo metadata --no-deps --format-version 1 --manifest-path "$1/Cargo.toml" | jq -er --arg c "$2" '.packages[] | select(.name == $c) | .version'
}

# nsh-skia-safe and nsh-skia can only be packaged once the crates they depend on are on crates.io. The vendored crates
# are packaged without the build from the package: skia-bindings' build script writes Skia's source next to itself,
# which cargo refuses in a verify build, so rust-skia publishes them the same way. CI's builds compile them from vendor/.
verify() {
  local entry name dir ready=true
  for entry in "${VENDORED[@]}"; do
    read -r name dir <<< "$entry"
    if $ready; then
      cargo package --no-verify --allow-dirty --manifest-path "$dir/Cargo.toml"
    else
      echo "$name: its dependencies are not on crates.io yet; publish builds it from its package"
    fi
    has "$name" "$(vendored_version "$dir" "$name")" || ready=false
  done
  if $ready; then
    cargo package ${LOCKED[@]+"${LOCKED[@]}"} -p nsh-skia
  else
    echo "nsh-skia: its dependencies are not on crates.io yet; publish builds it from its package"
  fi
}

# upload CRATE [CARGO ARGS...]: publishes, building from the package first (nothing can be packaged ahead of its
# dependencies here), and waits out crates.io's limit on new crates.
upload() {
  local i log crate=$1
  shift
  log=$(mktemp)
  for ((i = 0; ; i++)); do
    if cargo publish "$@" 2>&1 | tee "$log"; then
      rm -f "$log"
      return 0
    fi
    if ! grep -q "429" "$log" || [ "$i" -ge "$LIMIT_TRIES" ]; then
      rm -f "$log"
      return 1
    fi
    echo "crates.io limits new crates; trying $crate again in $LIMIT_WAIT seconds"
    sleep "$LIMIT_WAIT"
  done
}

wait_for() {
  local i
  for ((i = 0; ; i++)); do
    has "$1" "$2" && break
    [ "$i" -lt "$TRIES" ] || { echo "$1 $2 did not appear on crates.io" >&2; exit 1; }
    sleep "$WAIT"
  done
}

publish() {
  local version=$1 crate v i entry name dir
  for entry in "${VENDORED[@]}"; do
    read -r name dir <<< "$entry"
    v=$(vendored_version "$dir" "$name")
    if has "$name" "$v"; then
      echo "$name $v is on crates.io already"
      continue
    fi
    upload "$name" --no-verify --manifest-path "$dir/Cargo.toml"
    wait_for "$name" "$v"
    echo "published $name $v"
  done
  for crate in "${CRATES[@]}"; do
    v=$(crate_version "$crate")
    [ "$v" = "$version" ] || { echo "$crate is $v, not $version" >&2; exit 1; }
  done
  for crate in "${CRATES[@]}"; do
    if has "$crate" "$version"; then
      echo "$crate $version is on crates.io already"
      continue
    fi
    upload "$crate" ${LOCKED[@]+"${LOCKED[@]}"} -p "$crate"
    wait_for "$crate" "$version"
    echo "published $crate $version"
  done
}

case ${1:-} in
  verify) verify ;;
  publish) publish "${2:?usage: publish-crates.sh publish VERSION}" ;;
  *) echo "usage: publish-crates.sh verify | publish VERSION" >&2; exit 2 ;;
esac
