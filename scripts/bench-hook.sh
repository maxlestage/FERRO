#!/bin/sh
# Times the shell hook (`ferro hook-env`), which runs before each prompt: outside any
# project, and in a project whose ferro.toml asks for a version that is not the
# active one, next to a process that does nothing (`true`) and to a command of that
# version found through the PATH the hook gives. The hook reads files and links
# only, so the installation is made by hand, in a temporary directory: no network,
# nothing outside that directory is touched.
#
#   scripts/bench-hook.sh [runs] [commands in bin/]
#   scripts/bench-hook.sh 500 60
set -eu
runs=${1:-500}
commands=${2:-60}
ferro=${FERRO:-./target/release/ferro}
ferro=$(cd "$(dirname "$ferro")" && pwd)/$(basename "$ferro")
work=$(cd "$(mktemp -d)" && pwd -P)
trap 'rm -rf "$work"' EXIT
export FERRO_HOME="$work/home"
mkdir -p "$FERRO_HOME/bin" "$work/project/src"

# `tool` 2.0.0 active and 1.0.0 kept beside it, among other commands.
install_version() {
    mkdir -p "$FERRO_HOME/packages/$1/$2/bin"
    printf '#!/bin/sh\necho %s %s\n' "$1" "$2" >"$FERRO_HOME/packages/$1/$2/bin/$1"
    chmod +x "$FERRO_HOME/packages/$1/$2/bin/$1"
    ln -s "$FERRO_HOME/packages/$1/$2/bin/$1" "$FERRO_HOME/bin/$3"
}
install_version tool 2.0.0 tool
install_version tool 1.0.0 tool@1.0.0
i=2
while [ "$i" -lt "$commands" ]; do
    install_version "other$i" 1.0.0 "other$i"
    i=$((i + 1))
done
printf '[tools]\ntool = "1"\n' >"$work/project/ferro.toml"

now() { date +%s%N 2>/dev/null | grep -v N || perl -MTime::HiRes=time -e 'printf "%d\n", time * 1e9'; }
# The time of one run, in microseconds.
measure() {
    label=$1
    shift
    start=$(now)
    i=0
    while [ "$i" -lt "$runs" ]; do
        "$@" >/dev/null 2>&1
        i=$((i + 1))
    done
    echo "$label: $((($(now) - start) / runs / 1000)) µs"
}

echo "machine: $(uname -sm), $(getconf _NPROCESSORS_ONLN 2>/dev/null || echo '?') processors; $runs runs, $commands commands in bin/"
PATH="$FERRO_HOME/bin:$PATH"
unset __FERRO_ENV
cd "$work"
nothing=/bin/true
[ -x "$nothing" ] || nothing=/usr/bin/true
measure "a process that does nothing ($nothing)" "$nothing"
measure "the hook, outside any project" "$ferro" hook-env bash
cd "$work/project/src"
eval "$("$ferro" hook-env bash)"
[ "$(tool)" = "tool 1.0.0" ] || { echo "the hook did not give tool 1.0.0" >&2; exit 1; }
[ -z "$("$ferro" hook-env bash)" ] || { echo "the hook speaks though nothing changed" >&2; exit 1; }
measure "the hook, in a project (nothing changed)" "$ferro" hook-env bash
measure "tool 1.0.0, through the PATH of the hook" tool
measure "tool 1.0.0, through ferro exec" "$ferro" exec -- tool
