#!/usr/bin/env bash
# Build Film Borders (getnegs.com/film-borders) in place: the border engine
# (crates/negs-borders-wasm) into film-borders/pkg, the border material into
# film-borders/data and the film list into film-borders/films.json. With
# `--out DIR`, also copy the finished site there, e.g.
#   film-borders/build.sh --out ../negs-site/film-borders
# Try it locally with `python3 -m http.server -d film-borders`.
set -euo pipefail
cd "$(dirname "$0")/.."
source linux/core-env.sh
# What gets deployed keeps Cargo.toml's release profile, even where
# .claude/settings.json relaxes it for iteration.
unset CARGO_PROFILE_RELEASE_LTO CARGO_PROFILE_RELEASE_CODEGEN_UNITS CARGO_PROFILE_RELEASE_INCREMENTAL
export PATH="$HOME/.cargo/bin:$PATH"

out=
if [[ ${1-} == --out ]]; then out=${2:?--out needs a directory}; fi

want=$(grep -A1 '^name = "wasm-bindgen"$' Cargo.lock | sed -n 's/^version = "\(.*\)"/\1/p')
if [[ "$(wasm-bindgen --version 2>/dev/null)" != "wasm-bindgen $want" ]]; then
  echo "Needs wasm-bindgen $want: cargo install wasm-bindgen-cli --version $want --locked" >&2
  exit 1
fi
cargo build --release --target wasm32-unknown-unknown -p negs-borders-wasm
wasm-bindgen --target web --no-typescript --out-dir film-borders/pkg target/wasm32-unknown-unknown/release/negs_borders_wasm.wasm

mkdir -p film-borders/data/borders/35mm
cp data/borders/film.png data/borders/LICENSE-film-borders film-borders/data/borders/
cp data/borders/35mm/material.png film-borders/data/borders/35mm/
node film-borders/make-films.mjs

if [[ -n $out ]]; then
  mkdir -p "$out"
  rsync -a --delete --exclude .DS_Store --exclude .gitignore --exclude build.sh --exclude make-films.mjs --exclude README.md \
    film-borders/ "$out/"
  echo "Copied to $out"
fi
