set shell := ["bash", "-euo", "pipefail", "-c"]

nsh := "nsh"

default:
    @just --list

check:
    cargo fmt -p nsh-skia -- --check
    cargo clippy --all-targets --all-features -- -D warnings

test-tsx app="tsx-app":
    cd examples/{{ app }} && {{ nsh }} check
    cd examples/{{ app }} && {{ nsh }} build 2>&1 | tee build.log
    ! grep -iE '^ *warn' build.log | grep -v 'without a doc comment'
    cd examples/{{ app }} && {{ nsh }} test

gates: check (test-tsx "tsx-app") (test-tsx "parity")

demo:
    cd examples/demo && {{ nsh }} run --release --window-size 980x620 App.tsx

compare reference out="target/parity":
    mkdir -p {{ out }}
    cd examples/parity && {{ nsh }} test > {{ justfile_directory() }}/{{ out }}/nsh.log
    cd tools/parity && node compare.mjs {{ reference }}/packages/skia/src {{ justfile_directory() }}/{{ out }}/nsh.log {{ justfile_directory() }}/{{ out }}
