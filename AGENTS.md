# AGENTS.md

Hard rules for humans and coding agents in this repo.

Goal: react-native-skia's API for Native Shell (NSH) apps, on `skia-safe`. Reference: [wcandillon/react-native-skia at `6ef585b`](https://github.com/wcandillon/react-native-skia/tree/6ef585b/packages/skia). Read [docs/architecture.md](docs/architecture.md) first; [docs/parity.md](docs/parity.md) says what is left out.

- Never build, test, or run Docker, emulators or simulators on a developer's machine. GitHub Actions compiles and tests everything. Commit, push to `master`, and read the results with `gh run`.
- The main branch is `master`.
- Commit small changes, each with a short conventional message and no attribution lines.
- Comments are 1-2 lines and state a non-obvious constraint. Never narrate the next line.
- Docs read like a competent human wrote them: direct, concrete, no marketing filler.
- Dead code is deleted. No speculative abstractions.
- A behaviour change needs a test. A test is seen to fail once before it counts.
- Status claims in README and docs must match what CI runs. A claim with no passing run is unverified.

## Toolchain

- NSH is release **0.8.1**. CI installs it with `curl -fsSL https://nsh.dev/install.sh | sh` and puts `$HOME/.nsh/bin` on `PATH`; the `justfile` uses the `nsh` on `PATH`. Do not use `nsh update`.
- Every `nsh-*` crate is from crates.io: `nsh-core = "0.8.1"`, `nsh-platform-* = "0.8.1"`. Read NSH's source at the tag `v0.8.1` on GitHub, or in Cargo's registry (`cargo metadata --format-version 1` gives the path).
- `vendor/` is rust-skia 0.157.0 with one addition (docs/architecture.md "Engine"). It is tracked and is part of the crate. Keep it when moving to another version, and run the demo in a Linux window: headless tests do not link GTK.
- The vendored build needs Rust 1.97. CI pins 1.99.1; do not lower `rust-version` in `Cargo.toml`.
- `skia-safe`'s features in `Cargo.toml` are sets rust-skia publishes binaries for. Check its release's assets before changing one.

## Rules

- Gates: `just gates`. A change to `src/scene.rs` also runs `just compare` against a react-native-skia checkout.
- Names, props and defaults are the reference's. Leave one out only with a line in `docs/parity.md`.
- A Rust panic ends a frame: check lengths before calling a `skia-safe` function that asserts them (`Vertices::new_copy`, `TextBlob::from_rsxform`).
- A claim of "works" carries evidence under `docs/evidence/`. Look at every PNG you save.
- Code copied or adapted from elsewhere is listed in [NOTICE.md](NOTICE.md).
- There are no crates.io releases or version tags: `publish = false`, and the `publish` CI job only replaces the `latest` GitHub release with the demo builds.
