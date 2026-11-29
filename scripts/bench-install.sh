#!/bin/sh
# Times `ferro install` of the official packages that have a binary for this machine,
# for each value of `download.parallel`: from an empty FERRO home (cold cache), then,
# everything removed, from the cache (warm cache). Every round starts from scratch;
# nothing outside the temporary directory is touched.
#
#   scripts/bench-install.sh [rounds] [parallel values...]
#   scripts/bench-install.sh 3 1 4 8
set -eu
rounds=${1:-3}
[ $# -gt 0 ] && shift
values=${*:-1 4 8}
ferro=${FERRO:-./target/release/ferro}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# The packages built from source here are left out: a build measures the compiler.
packages=""
for formula in registry/official/formulas/*/*.toml; do
    name=$(basename "$(dirname "$formula")")
    FERRO_HOME="$work/probe" "$ferro" install --dry-run "$name" 2>&1 | grep -q "from source" ||
        packages="$packages $name"
done
echo "packages:$packages"
echo "machine: $(uname -sm), $(getconf _NPROCESSORS_ONLN 2>/dev/null || echo '?') processors"

now() { date +%s.%N 2>/dev/null || date +%s; }
for round in $(seq "$rounds"); do
    for parallel in $values; do
        export FERRO_HOME="$work/home-$parallel"
        rm -rf "$FERRO_HOME"
        "$ferro" config set download.parallel "$parallel" >/dev/null
        start=$(now)
        # shellcheck disable=SC2086
        "$ferro" install --yes $packages >"$work/log" 2>&1 || { cat "$work/log"; exit 1; }
        echo "round $round, parallel $parallel, cold cache: $(echo "$(now) - $start" | bc) s"
        # shellcheck disable=SC2086
        "$ferro" uninstall $packages >/dev/null
        start=$(now)
        # shellcheck disable=SC2086
        "$ferro" install --yes $packages >"$work/log" 2>&1 || { cat "$work/log"; exit 1; }
        echo "round $round, parallel $parallel, warm cache: $(echo "$(now) - $start" | bc) s"
    done
done
echo "artifacts: $(du -sh "$FERRO_HOME/cache" | cut -f1)"
