set shell := ["bash", "-euo", "pipefail", "-c"]

nsh := justfile_directory() / ".nsh-cli/bin/nsh"
export NSH_HOME := justfile_directory() / ".nsh-home"

default:
    @just --list

check:
    cargo fmt -- --check
    cargo clippy --all-targets -- -D warnings

test-tsx app="headless":
    mkdir -p "$NSH_HOME"
    cd examples/{{ app }} && {{ nsh }} check
    cd examples/{{ app }} && {{ nsh }} build 2>&1 | tee "$NSH_HOME/build.log"
    ! grep -iE '^ *warn' "$NSH_HOME/build.log" | grep -v 'without a doc comment'
    cd examples/{{ app }} && {{ nsh }} test

gates: check (test-tsx "headless") (test-tsx "parity")

gallery:
    cd examples/gallery && {{ nsh }} run --release --window-size 980x620 App.tsx

compare reference out="target/parity":
    mkdir -p {{ out }}
    cd examples/parity && {{ nsh }} test > {{ justfile_directory() }}/{{ out }}/nsh.log
    cd tools/parity && node compare.mjs {{ reference }}/packages/skia/src {{ justfile_directory() }}/{{ out }}/nsh.log {{ justfile_directory() }}/{{ out }}
