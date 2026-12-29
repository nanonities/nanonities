#!/usr/bin/env bash
# Publishes a release on crates.io: `nanonities`, then `n8s`, which needs it.
#   ./publish.sh [patch|minor|major|<x.y.z>]    (patch when not given)
# Raises the version, commits that, pushes and publishes. A version is published
# only once: when this stops halfway, run it again without an argument. It then
# publishes what is missing of the current version, and raises nothing.
# The token is CARGO_PUBLISH_UPDATE in .env, which git ignores.
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")"

die() { echo "$*" >&2; exit 1; }

token=$(sed -nE 's/^(export )?CARGO_PUBLISH_UPDATE=//p' .env | tail -n 1 | tr -d "\"' \r")
[ -n "$token" ] || die "no CARGO_PUBLISH_UPDATE in .env"
[ "$(git branch --show-current)" = main ] || die "not on main"
# Checked before the version is raised: cargo would refuse only after it.
dirty=$(git status --porcelain -- Cargo.toml Cargo.lock crates src build.rs tests README.md LICENSE-APACHE LICENSE-MIT)
[ -z "$dirty" ] || die "not committed:"$'\n'"$dirty"

# Is version $2 of the crate at index path $1 on crates.io?
published() {
  local index
  index=$(curl -fsS "https://index.crates.io/$1") || die "cannot read the crates.io index"
  grep -qF "\"vers\":\"$2\"" <<<"$index"
}

version=$(sed -nE 's/^version = "(.*)"$/\1/p' Cargo.toml | head -n 1)
[[ $version =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)$ ]] || die "cannot read the version in Cargo.toml"
major=${BASH_REMATCH[1]} minor=${BASH_REMATCH[2]} patch=${BASH_REMATCH[3]}

lib=yes bin=yes
if published na/no/nanonities "$version"; then lib=; fi
if published 3/n/n8s "$version"; then bin=; fi

if [ -z "$lib$bin" ]; then
  case ${1:-patch} in
    patch) next=$major.$minor.$((patch + 1)) ;;
    minor) next=$major.$((minor + 1)).0 ;;
    major) next=$((major + 1)).0.0 ;;
    *) next=$1 ;;
  esac
  [[ $next =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "not a version: $next"
  [ "$next" != "$version" ] && [ "$(printf '%s\n' "$version" "$next" | sort -V | tail -n 1)" = "$next" ] ||
    die "$next is not above $version"

  # The version of each package, and the `=` pin of `n8s` on `nanonities`.
  files=(Cargo.toml crates/n8s/Cargo.toml Cargo.lock)
  sed -i "s/^version = \"$version\"\$/version = \"$next\"/" Cargo.toml crates/n8s/Cargo.toml
  sed -i "/^nanonities = /s/\"=$version\"/\"=$next\"/" crates/n8s/Cargo.toml
  cargo update --workspace --offline || { git checkout -- "${files[@]}"; exit 1; }
  git commit -m "Version $next" -- "${files[@]}"
  version=$next lib=yes bin=yes
elif [ $# -gt 0 ]; then
  die "$version is not published whole: run this without an argument first"
fi
echo "publishing $version"

# Not into target/debug: there the test build of `n8s`, whose package has no
# optimised libraries, would replace the n8s of this project with a slow one.
built=target/publish

git push
# Cargo reads the token from here: no `cargo login`, nothing saved elsewhere.
export CARGO_REGISTRY_TOKEN=$token
[ -z "$lib" ] || cargo publish --locked --target-dir "$built" -p nanonities
[ -z "$bin" ] || cargo publish --locked --target-dir "$built" -p n8s
unset CARGO_REGISTRY_TOKEN
cargo install n8s --version "$version" --locked --force
