#!/bin/sh
# Makes the last catalog Homebrew had for Intel Macs again, from its formulas of that evening
# (last-intel.ry says how), and says whether it is the one of this repository, byte for byte.
#
#   scripts/last-intel.sh DIRECTORY         make it in DIRECTORY, and compare
#   scripts/last-intel.sh DIRECTORY write   put it in this repository
#   scripts/last-intel.sh DIRECTORY ask     also ask ghcr.io about each file: ten minutes or so
#   scripts/last-intel.sh DIRECTORY compare read the formulas of today as well, against the
#                                           catalogs Homebrew signs for them
#
# Nothing of homebrew-core is run. What is downloaded stays in DIRECTORY: a second run asks nobody.
set -eu
[ $# -ge 1 ] || { echo "usage: $0 DIRECTORY [write|ask|compare]" >&2; exit 2; }
mkdir -p "$1"
folder=$(cd "$1" && pwd)
cd "$(dirname "$0")/.."
kept=crates/ferro-brew/data/last-intel.json.xz
last=$(sed -n 's/^commit = "\(.*\)"$/\1/p' scripts/last-intel.ry)

# homebrew-core at a commit: its formulas, their other names and its licence, in $folder/$1.
core() {
    [ ! -e "$folder/$1/aliases.txt" ] || return 0
    [ -d "$folder/core.git" ] || git init --quiet --bare "$folder/core.git"
    git -C "$folder/core.git" fetch --quiet --depth 1 https://github.com/Homebrew/homebrew-core "$1"
    rm -rf "${folder:?}/$1"
    mkdir "$folder/$1"
    git -C "$folder/core.git" archive "$1" \
        Aliases Formula LICENSE.txt formula_renames.json tap_migrations.json |
        tar -xf - -C "$folder/$1"
    for alias in "$folder/$1/Aliases"/*; do
        echo "${alias##*/} $(basename "$(readlink "$alias")" .rb)"
    done >"$folder/names"
    mv "$folder/names" "$folder/$1/aliases.txt"
}

core "$last"
rythme scripts/last-intel.ry make "$folder/$last" "$folder/last-intel.json"
# One thread: with several, the file would depend on the machine.
xz -9e --threads=1 --keep --force "$folder/last-intel.json"
cp "$folder/$last/LICENSE.txt" "$folder/last-intel.LICENSE.txt"

case ${2:-} in
write)
    mkdir -p "${kept%/*}"
    cp "$folder/last-intel.json.xz" "$kept"
    cp "$folder/last-intel.LICENSE.txt" "${kept%/*}/last-intel.LICENSE.txt"
    ;;
ask) rythme scripts/last-intel.ry ask "$folder/last-intel.json" ;;
compare)
    for system in sonoma sequoia tahoe; do
        signed=$folder/packages.$system.jws.json
        [ -e "$signed" ] || curl -fsSL --retry 3 --compressed -o "$signed" \
            "https://formulae.brew.sh/api/internal/packages.$system.jws.json"
        # The commit it was made from is in it: they are not always of the same one.
        now=$(grep -o 'formula_tap_git_head[^0-9a-f]*[0-9a-f]\{40\}' "$signed" | grep -o '[0-9a-f]\{40\}$')
        core "$now"
        rythme scripts/last-intel.ry compare "$folder/$now" "$signed"
    done
    ;;
esac

# Another version of xz may write another file: what is in it is what counts.
xz -dc "$kept" | cmp - "$folder/last-intel.json"
if cmp -s "$kept" "$folder/last-intel.json.xz"; then
    echo "the same file as $kept, byte for byte"
else
    echo "the same catalog as $kept, compressed otherwise ($(xz --version | head -1))"
fi
