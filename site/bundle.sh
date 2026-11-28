#!/usr/bin/env bash
# Builds the two browser bundles of the site (WebAssembly):
#   pkg/   the islands and the animations of the pages (ferro-site);
#   play/  the interactive demo, drawn with egui (ferro-playground).
# Used by the CI, by the GitHub Pages workflow and by Heroku (../heroku-build.sh);
# works by hand too: ./bundle.sh
set -euo pipefail

cd "$(dirname "$0")"
# On Heroku, Cargo builds into the buildpack's cache (CARGO_TARGET_DIR).
target="${CARGO_TARGET_DIR:-target}"

rustup target add wasm32-unknown-unknown
cargo build --locked --workspace --lib --target wasm32-unknown-unknown --profile wasm-release

# wasm-bindgen must be the version of Cargo.lock: the one already installed if it
# matches, else a prebuilt binary, else compiled.
version=$(grep -A1 '^name = "wasm-bindgen"$' Cargo.lock | sed -n 's/^version = "\(.*\)"$/\1/p')
if command -v wasm-bindgen > /dev/null && [ "$(wasm-bindgen --version)" = "wasm-bindgen $version" ]; then
  bindgen=wasm-bindgen
else
  bin="$target/wasm-bindgen-$version"
  if [ ! -x "$bin/wasm-bindgen" ]; then
    mkdir -p "$bin"
    curl -sSfL "https://github.com/wasm-bindgen/wasm-bindgen/releases/download/${version}/wasm-bindgen-${version}-x86_64-unknown-linux-musl.tar.gz" \
      | tar -xz --strip-components=1 -C "$bin" \
      || cargo install wasm-bindgen-cli --version "$version" --locked --root "$bin" --bin wasm-bindgen
    [ -x "$bin/wasm-bindgen" ] || mv "$bin/bin/wasm-bindgen" "$bin/"
  fi
  bindgen="$bin/wasm-bindgen"
fi

bundle() {
  "$bindgen" --target web --no-typescript --remove-name-section --remove-producers-section \
    --out-dir "$2" "$target/wasm32-unknown-unknown/wasm-release/$1.wasm"
  echo "       $2/ ready ($(du -h "$2/$1_bg.wasm" | cut -f1))"
}
bundle ferro_site pkg
bundle ferro_playground play
