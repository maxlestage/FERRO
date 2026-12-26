#!/bin/sh
# The two readers of the version of what other taps than Homebrew's own have, on the same
# files: those that people install most. The one in Rythme (taps-watch.ry) downloads them, says
# what is readable, then compares; the one of FERRO is started from here, as Rythme starts no
# program. Fails when they do not say the same of a file. Nothing of a tap is run or installed.
#
#   scripts/taps-watch.sh DIRECTORY [how many of each kind]
#
# The files stay in DIRECTORY: a second run reads them again, and asks nobody.
set -eu
[ $# -ge 1 ] || { echo "usage: $0 DIRECTORY [how many of each kind]" >&2; exit 2; }
mkdir -p "$1"
folder=$(cd "$1" && pwd)
cd "$(dirname "$0")/.."
root=$PWD
[ -e "$folder/list.json" ] ||
    rythme scripts/taps-watch.ry fetch "$folder" --top="${2:-100}"
rythme scripts/taps-watch.ry report "$folder"
# From the directory, for the same names of files. They hold no space nor quote.
(cd "$folder" && xargs cargo run --quiet --locked --manifest-path "$root/Cargo.toml" \
    --package ferro-brew --example tap-version -- <files.txt >ferro.jsonl)
rythme scripts/taps-watch.ry compare "$folder"
