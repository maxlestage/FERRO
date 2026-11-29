#!/usr/bin/env bash
# Builds the server and the browser bundles (WebAssembly): run on Heroku by RustConfig
# once the emk/rust buildpack has installed Rust. Works by hand too, from the
# repository: ./heroku-build.sh
# The Procfile starts site/target/release/ferro-site.
set -euo pipefail

cd "$(dirname "$0")/site"
# On Heroku, Cargo builds into the buildpack's cache (CARGO_TARGET_DIR).
target="${CARGO_TARGET_DIR:-target}"

echo "-----> Building the server"
cargo build --release --locked --bin ferro-site
mkdir -p target/release
if [ "$target" != target ]; then
  cp "$target/release/ferro-site" target/release/
fi
echo "       target/release/ferro-site ready"

echo "-----> Building the browser bundles (WebAssembly)"
./bundle.sh
