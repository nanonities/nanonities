#!/usr/bin/env bash
# Publishes a release on crates.io: `nanonities`, then `n8s`, which needs it.
# First raise the version in Cargo.toml and in crates/n8s/Cargo.toml (there also
# the `=` pin), run `cargo build` and commit. A version is published only once:
# when this stops halfway, run the lines that are left by hand.
# The token is CARGO_PUBLISH_UPDATE in .env, which git ignores.
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")"

token=$(sed -nE 's/^(export )?CARGO_PUBLISH_UPDATE=//p' .env | tail -n 1 | tr -d "\"' \r")
[ -n "$token" ] || { echo "no CARGO_PUBLISH_UPDATE in .env" >&2; exit 1; }

# Not into target/debug: there the test build of `n8s`, whose package has no
# optimised libraries, would replace the n8s of this project with a slow one.
built=target/publish

git push
# Cargo reads the token from here: no `cargo login`, nothing saved elsewhere.
CARGO_REGISTRY_TOKEN=$token cargo publish --locked --target-dir "$built" -p nanonities
CARGO_REGISTRY_TOKEN=$token cargo publish --locked --target-dir "$built" -p n8s
cargo install n8s --locked --force
