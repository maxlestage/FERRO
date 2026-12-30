#!/bin/sh
# The packages that no project publishes for a machine, compiled by the CI of FERRO
# (.github/workflows/made.yml) from the source that their formula names, so that nobody
# needs a compiler to have them. What is published here is what `ferro reproduce` gives
# twice: anyone can compile it again and compare.
#
#   scripts/made.sh plan  <registry> <list>        what is to be compiled, once each formula
#                                                   is at the latest release of its project
#   scripts/made.sh make  <registry> <list> <out>  compiles, twice, what is for this machine
#   scripts/made.sh take  <registry> <plan>        the planned formulas that nobody changed
#                                                   meanwhile, and their lines of the list
#   scripts/made.sh write <registry> <list> <out>  writes in the formulas where it will be
#   scripts/made.sh keep  <registry> <dl> [<new>]  what the site publishes: what it had, and
#                                                   what is new
#
# <list> has one line for each archive: package version os arch. FERRO says which `ferro`
# to use. macOS on Intel is left out: there, these packages are compiled when installed.
set -eu

ferro="${FERRO:-ferro}"
at="${MADE_AT:-https://maxlestage.github.io/FERRO/dl/made}"
export FERRO_HOMEBREW=0

fail() {
    echo "made.sh: $1" >&2
    exit 1
}

# The machines that have nothing ready, in the formula $1: `os arch` for each.
without() {
    "$ferro" formula check --json "$1" |
        jq -r '.[0].platforms[] | select(.how == "build") | .platform' |
        grep -v '^macos x86_64$' || true
}

version() {
    sed -n 's/^version = "\(.*\)"$/\1/p' "$1" | head -n 1
}

plan() {
    : > "$2"
    for formula in "$1"/formulas/*/*.toml; do
        grep -q '^\[source\]' "$formula" || continue
        kept=$(mktemp)
        cp "$formula" "$kept"
        before=$(version "$formula")
        missing=$(without "$formula")
        # A formula with an archive of here is not brought forward: another one is needed first.
        "$ferro" formula binaries "$formula" --at "$at"
        "$ferro" formula bump --run --build "$formula" || true
        after=$(version "$formula")
        if [ "$before" = "$after" ] && [ -z "$missing" ]; then
            cp "$kept" "$formula"
        else
            name=$(basename "$(dirname "$formula")")
            without "$formula" | while read -r machine; do
                echo "$name $after $machine"
            done >> "$2"
        fi
        rm -f "$kept"
    done
    cat "$2"
}

# Which machine this is, as a formula says it.
here() {
    case "$(uname -s) $(uname -m)" in
        "Darwin arm64") echo "macos aarch64" ;;
        "Linux x86_64") echo "linux x86_64" ;;
        "Linux aarch64") echo "linux aarch64" ;;
        *) fail "nothing is compiled for $(uname -s) $(uname -m)" ;;
    esac
}

# The newest glibc that the programs of an archive ask for: those who have an older one
# could not start them.
glibc() {
    tar xzf "$1" -O | strings | sed -n 's/^GLIBC_\([0-9][0-9.]*\)$/\1/p' | sort -V | tail -n 1
}

# The newest macOS that the programs of an archive ask for.
macos() {
    there=$(mktemp -d)
    tar xzf "$1" -C "$there"
    find "$there" -type f -exec otool -l {} + 2> /dev/null |
        awk '$1 == "minos" { print $2 }' | sort -V | tail -n 1
    rm -rf "$there"
}

make_() {
    machine=$(here)
    mkdir -p "$3"
    failed=0
    while read -r name version os arch; do
        [ "$os $arch" = "$machine" ] || continue
        formula="$1/formulas/$name/$name.toml"
        archive="$3/$name-$version-$os-$arch.tar.gz"
        # One that fails keeps the old version of its package, and none of the others back.
        if ! "$ferro" reproduce --yes --pack "$3" "$formula" < /dev/null || [ ! -f "$archive" ]; then
            echo "::warning::$name $version is not compiled the same twice for $machine"
            failed=1
            continue
        fi
        case "$os" in
            linux) what=glibc most=2.35 needs=$(glibc "$archive") ;;
            *) what=macOS most=11.0 needs=$(macos "$archive") ;;
        esac
        echo "$name $version asks for $what ${needs:-none}"
        if [ "$(printf '%s\n%s\n' "${needs:-0}" "$most" | sort -V | tail -n 1)" != "$most" ]; then
            echo "::warning::$name $version asks for $what $needs, newer than $most"
            rm -f "$archive"
            failed=1
        fi
    done < "$2"
    return $failed
}

# The formulas that were planned, in the registry they are to be written in, and the lines of the
# list they are of. One that was changed there meanwhile is left: what was compiled is not of it.
take() {
    cut -d ' ' -f 1 "$2/list" | sort -u | while read -r name; do
        formula="formulas/$name/$name.toml"
        if cmp -s "$2/before/$formula" "$1/$formula"; then
            cp "$2/registry/$formula" "$1/$formula"
            awk -v name="$name" '$1 == name' "$2/list"
        else
            echo "::warning::$name was changed on dev while it was compiled: it is left to the next time" >&2
        fi
    done
}

write() {
    registry=$1
    cut -d ' ' -f 1,2 "$2" | sort -u | while read -r name version; do
        formula="$registry/formulas/$name/$name.toml"
        set --
        complete=true
        while read -r other its os arch; do
            [ "$other" = "$name" ] || continue
            archive="$out/$name-$its-$os-$arch.tar.gz"
            if [ -f "$archive" ]; then set -- "$@" "$archive"; else complete=false; fi
        done < "$list"
        if $complete; then
            "$ferro" formula binaries "$formula" --at "$at" "$@"
        else
            echo "::warning::$name $version is not there for every machine: its formula stays as it was"
            git checkout -- "$formula"
        fi
    done
}

# Every archive that a formula ever named stays: a FERRO that was not updated asks for it.
keep() {
    registry=$1
    to="$2/made"
    mkdir -p "$to"
    code=$(curl -sSL --retry 5 -w '%{http_code}' "$at/SHA256SUMS" -o "$to/SHA256SUMS.old") || code=none
    case "$code" in
        200)
            while read -r _ name; do
                case "$name" in */* | .* | "") fail "\`$name\` is not the name of an archive" ;; esac
                for file in "$name" "$name.sigstore.json"; do
                    curl -fsSL --retry 5 "$at/$file" -o "$to/$file" || fail "$file is not there any more"
                done
            done < "$to/SHA256SUMS.old"
            (cd "$to" && sha256sum -c --quiet SHA256SUMS.old) || fail "an archive is not what it was"
            ;;
        404) ;; # nothing was published yet
        # Published without them, the site would take away what formulas ask for.
        *) fail "the archives that are published could not be read ($code)" ;;
    esac
    rm -f "$to/SHA256SUMS.old"
    named=$(sed -n "s|^url = \"$at/\(.*\)\"\$|\1|p" "$registry"/formulas/*/*.toml)
    if [ -n "${3:-}" ]; then
        for file in "$3"/*; do
            # What a formula names is never replaced: its SHA-256 is there. What was published
            # without being written in one (a run that stopped halfway) is.
            name=$(basename "$file")
            echo "$named" | grep -qxF "${name%.sigstore.json}" || cp "$file" "$to/"
        done
    fi
    (cd "$to" && if ls ./*.tar.gz > /dev/null 2>&1; then sha256sum -- *.tar.gz > SHA256SUMS; fi)
    du -sh "$to"
    # What is new and not named by the formulas yet is not missed; what they name is.
    missing=$(echo "$named" | while read -r name; do [ -f "$to/$name" ] || echo "$name"; done)
    [ -z "$missing" ] || fail "a formula names $missing, which is not there"
}

usage="usage: made.sh plan|make|take|write|keep …"
command="${1:?$usage}"
shift
case "$command" in
    plan) plan "${1:?$usage}" "${2:?$usage}" ;;
    make) make_ "${1:?$usage}" "${2:?$usage}" "${3:?$usage}" ;;
    take) take "${1:?$usage}" "${2:?$usage}" ;;
    write)
        list=${2:?$usage}
        out=${3:?$usage}
        write "$1" "$2"
        ;;
    keep) keep "${1:?$usage}" "${2:?$usage}" "${3:-}" ;;
    *) fail "$usage" ;;
esac
