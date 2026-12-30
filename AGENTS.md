# AGENTS.md

Hard rules for humans and coding agents in this repo.

Goal: react-native-skia's API for Native Shell (NSH) apps, on `skia-safe`. Reference: [wcandillon/react-native-skia v3.14.0, `f2d621a1`](https://github.com/wcandillon/react-native-skia/tree/f2d621a1/packages/skia). Read [docs/architecture.md](docs/architecture.md) first; [docs/parity.md](docs/parity.md) says what is left out.

- Never build, test, or run Docker, emulators or simulators on a developer's machine. GitHub Actions compiles and tests everything. Commit, push to `master`, and read the results with `gh run`.
- The main branch is `master`.
- Commit small changes, each with a short conventional message and no attribution lines.
- Comments are 1-2 lines and state a non-obvious constraint. Never narrate the next line.
- Docs read like a competent human wrote them: direct, concrete, no marketing filler.
- Dead code is deleted. No speculative abstractions.
- A behaviour change needs a test. A test is seen to fail once before it counts.
- Status claims in README and docs must match what CI runs. A claim with no passing run is unverified.

## Toolchain

- NSH is release **0.12.0**. CI installs it with `curl -fsSL https://nsh.dev/install.sh | sh` and puts `$HOME/.nsh/bin` on `PATH`; the `justfile` uses the `nsh` on `PATH`. Do not use `nsh update`.
- Every `nsh-*` crate is from crates.io: `nsh-core = "0.12.0"`, `nsh-platform-* = "0.12.0"`. Read NSH's source at the tag `v0.12.0` on GitHub, or in Cargo's registry (`cargo metadata --format-version 1` gives the path).
- `vendor/` is rust-skia 0.158.0 with one addition (docs/architecture.md "Engine"), published as `nsh-skia-bindings` and `nsh-skia-safe` (library names `skia_bindings` and `skia_safe`; `nsh-skia` keeps calling the dependency `skia-safe`). It is tracked. Keep it when moving to another version, and run the demo in a Linux window: headless tests do not link GTK.
- The vendored build needs Rust 1.97. CI pins 1.101.0; do not lower `rust-version` in `Cargo.toml`.
- `skia-safe`'s features in `Cargo.toml` are sets rust-skia publishes binaries for. Check its release's assets before changing one.

## Rules

- Gates: `just gates`. A change to `src/scene.rs` also runs `just compare` against a react-native-skia checkout.
- Names, props and defaults are the reference's. Leave one out only with a line in `docs/parity.md`.
- A Rust panic ends a frame: check lengths before calling a `skia-safe` function that asserts them (`Vertices::new_copy`, `TextBlob::from_rsxform`).
- A claim of "works" carries evidence under `docs/evidence/`. Look at every PNG you save.
- Code copied or adapted from elsewhere is listed in [NOTICE.md](NOTICE.md).
- Releases: add a `## [X.Y.Z] - YYYY-MM-DD` entry at the top of `CHANGELOG.md` and push to `master` once CI is green. The Changelog Release workflow bumps `nsh-skia`, tags `vX.Y.Z`, creates the GitHub release and runs `publish.yml`, which publishes `nsh-skia-bindings` and `nsh-skia-safe` (the two `vendor/` crates, 0.158.0, which downloads rust-skia 0.158.0's binaries) when crates.io lacks them, then `nsh-skia`. Do not bump versions or push tags by hand. The `publish` CI job still replaces the `latest` GitHub release with the demo builds.
