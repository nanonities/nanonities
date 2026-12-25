#!/usr/bin/env bash
# Builds n8s: target/debug/n8s for this project (restart.sh starts it) and an
# optimised copy in ~/.local/bin, which other projects run as `n8s`.
# N8S_ROOT installs somewhere else than ~/.local. Restarts nothing.
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")"

cargo build
cargo install --path . --locked --force --root "${N8S_ROOT:-$HOME/.local}"
