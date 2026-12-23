#!/bin/bash
# Cuts the power under FERRO, in a disk made in a file: an installation, an upgrade, a
# removal, a change of version, of FERRO's own packages and of Homebrew's. FERRO is
# stopped at one of its changes, then the file is copied as it is, without unmounting
# nor flushing anything: the copy is what a real disk would hold. It is mounted in the
# same place, and FERRO must find there the package of before or the one of after,
# whole, say which, and be able to go on.
#
# Each time twice: as the disk is at that moment, and once another program has asked
# for a file of its own to be written, which on ext4 writes what was done to names and
# links, but not what the new files hold. And a third time: the FERRO that puts that back
# in order is cut too, at one of its changes, a later one each time.
#
# Other scenarios: a package whose files changed since it was installed (`touched`), a
# disk that is full from one of the changes on (`full`), and what an older FERRO leaves
# when it is stopped, for this one to put in order (`older`: OLDER is its binary).
#
# Linux only, as root, with strace; nothing outside a temporary directory is touched.
# The packages of Homebrew are downloaded once, for real: `ONLY=own` does without.
#
#   scripts/power-cut.sh [step]        1: at every change; 5: at one in five
#   ONLY="own-upgrade brew-remove" VERBOSE=9 scripts/power-cut.sh 3
#   OLDER=/usr/local/bin/ferro-0.39 scripts/power-cut.sh
set -euo pipefail
step=${1:-1}
only=${ONLY:-own brew}
verbose=${VERBOSE:-}
fs=${FS:-ext4}
ferro=$(realpath "${FERRO:-./target/release/ferro}")
older=${OLDER:+$(realpath "$OLDER")}
[ "$(id -u)" = 0 ] || { echo "it mounts disks: run it as root" >&2; exit 2; }
command -v strace >/dev/null || { echo "strace is needed" >&2; exit 2; }

work=$(mktemp -d)
disk=$work/disk
mkdir "$disk"
loop=
unplug() {
    local tries=0
    # A command stopped with this script may hold it for a moment.
    while mountpoint -q "$disk" && ! umount "$disk" 2>/dev/null; do
        tries=$((tries + 1))
        [ $tries -lt 50 ] || { echo "$disk is still mounted, from $loop" >&2; exit 1; }
        sleep 0.1
    done
    if [ -n "$loop" ]; then
        losetup -d "$loop"
        # Still there while another program (a sandbox being started) holds the mounts it
        # found: the file may not be written over before.
        while [ -e "/sys/block/${loop#/dev/}/loop/backing_file" ]; do sleep 0.05; done
    fi
    loop=
}
trap 'unplug; rm -rf "$work"' EXIT
trap 'exit 1' INT TERM
plug() {
    loop=$(losetup --find --show "$1")
    mount "$loop" "$disk"
}

export FERRO_HOME=$disk/home HOME=$work FERRO_LOG=${FERRO_LOG:-error} NO_COLOR=1
unset FERRO_PROFILE XDG_CONFIG_HOME HOMEBREW_PREFIX
brew=$disk/brew

# ----- What is on the disk ---------------------------------------------------------------

# Every file with its digest, every link with where it leads. Empty directories do not
# count. The receipt of a package of Homebrew holds the time: that it can be read is enough.
picture() {
    local at
    for at in "$@"; do
        [ -d "$at" ] || continue
        find "$at" -name .ferro -prune -o -type l -printf '%p -> %l\n'
        find "$at" -name .ferro -prune -o -type f ! -name INSTALL_RECEIPT.json -print0 |
            xargs -0r sha256sum
        find "$at" -name .ferro -prune -o -type f -name INSTALL_RECEIPT.json -print |
            while read -r receipt; do
                python3 -I -c 'import json,sys; json.load(open(sys.argv[1]))' "$receipt" 2>/dev/null &&
                    echo "$receipt is whole" || echo "$receipt is DAMAGED"
            done
    done | sort
}
own_picture() { picture "$disk/home/packages" "$disk/home/bin"; }
brew_picture() {
    picture "$brew/Cellar" "$brew/opt" "$brew/bin" "$brew/lib" "$brew/include" \
        "$brew/share" "$brew/etc" "$brew/var/homebrew/linked"
}

# What the files hold, wherever they are: those of the packages, and those set aside.
contents() {
    find "$disk/home/packages" "$disk/home/tmp" "$disk/home/recovered" "$brew/Cellar" \
        "$brew/var/homebrew" -type f -size +0 -print0 2>/dev/null |
        xargs -0r sha256sum | cut -c1-64 | sort -u
}

# What FERRO says is installed: `name version`, one a line.
said() {
    "$ferro" list --json 2>/dev/null |
        python3 -I -c '
import json, sys
found = json.load(sys.stdin)
for package in found if isinstance(found, list) else found["packages"]:
    print(package["name"], package["version"])' | sort
}

# ----- The packages ----------------------------------------------------------------------

# `tool`, with a command and sixty files; the second version has one command more.
make_tool() {
    local version=$1 bins=$2 dir=$work/make/tool-$1 digest i
    mkdir -p "$dir/bin" "$dir/share"
    for bin in $bins; do
        printf '#!/bin/sh\necho %s %s\n' "$bin" "$version" >"$dir/bin/$bin"
        chmod +x "$dir/bin/$bin"
    done
    for i in $(seq 60); do
        head -c $((i * 200)) /dev/urandom >"$dir/share/file-$i"
    done
    tar -C "$work/make" -czf "$work/tool-$version.tar.gz" "tool-$version"
    digest=$(sha256sum "$work/tool-$version.tar.gz" | cut -d' ' -f1)
    # In the cache: nothing is downloaded.
    mkdir -p "$disk/home/cache/${digest:0:2}"
    cp "$work/tool-$version.tar.gz" "$disk/home/cache/${digest:0:2}/$digest"
    cat >"$work/tool-$version.toml" <<TOML
schema = 1
[package]
name = "tool"
version = "$version"
description = "What is cut"
license = "MIT"
[platform]
os = ["linux"]
arch = ["$(uname -m)"]
[[binary]]
os = "linux"
arch = "$(uname -m)"
url = "https://example.invalid/tool-$version.tar.gz"
sha256 = "$digest"
strip_components = 1
[install]
bin = [$(printf '"bin/%s", ' $bins | sed 's/, $//')]
TOML
}
offer() { cp "$work/tool-$1.toml" "$disk/home/offer/formulas/tool/tool.toml"; }

# ----- One scenario ----------------------------------------------------------------------

failures=0
total=0
declare -A counts
broken() {
    failures=$((failures + 1))
    counts[$name]=$((${counts[$name]:-0} + 1))
    [ -z "$verbose" ] || { echo "    $name, $1: $2"; }
    grep -qxF "$2" "$work/reasons-$name" 2>/dev/null || echo "$2" >>"$work/reasons-$name"
}

show() { [ -z "$verbose" ] || diff "$work/$1" "$work/found" | sed "s|$disk/||g" | head -n "$verbose" || true; }

# Copies the disk as it is. Nothing may reach it meanwhile: else, again.
copy_disk() {
    local before after
    while :; do
        before=$(cat "/sys/block/${loop#/dev/}/stat")
        cp --sparse=always "$work/now.img" "$1"
        after=$(cat "/sys/block/${loop#/dev/}/stat")
        [ "$before" != "$after" ] || break
    done
}

# Whether what FERRO says ($list) is the state $1, with every file its packages have in it.
is_there() {
    [ "$list" = "$(cat "$work/$1.said")" ] &&
        ! grep -E '^[0-9a-f]{64} .*/(packages|Cellar)/|is whole$' "$work/$1" |
        grep -qvxFf "$work/found"
}

# What FERRO says of files that are not there any more, or not known any more.
lost="not all as they were installed|its files are missing|is not recorded: it stays there"

# What the copy $1 holds after the restart. $2: when it was cut; $3: whether the
# command had said that it was done.
judge() {
    local when=$2 done=$3 kind=${name%%-*} list state way=${name#*-}
    way=${way%%-*}
    total=$((total + 1))
    plug "$1"
    # Before anything is put back in order: what is said installed is whole.
    list=$(said || echo "ferro list fails")
    "${kind}_picture" >"$work/found"
    if [ "$way" = older ]; then
        : # It put nothing in order by itself.
    elif [ "$list" != "$(cat "$work/old.said")" ] && [ "$list" != "$(cat "$work/new.said")" ]; then
        broken "$when" "after the restart, neither the old nor the new is said installed: $(echo "$list" | tr '\n' ' ')"
    elif ! is_there old && ! is_there new; then
        broken "$when" "after the restart, a package that is not whole is said installed"
    fi
    if [ "$done" = yes ] && ! cmp -s "$work/found" "$work/new"; then
        show new
        broken "$when" "it was said done, and it is not as it should be"
    fi
    # A command that changes nothing by itself puts it back in order.
    if ! FERRO_LOG=warn "${kind}_settle" >"$work/settled" 2>&1; then
        broken "$when" "the next command fails: $(tail -1 "$work/settled")"
    fi
    "${kind}_picture" >"$work/found"
    list=$(said || echo "ferro list fails")
    if [ "$name" = own-older-upgrade ] && [ "$list" = "$(cat "$work/old.said")" ]; then
        # It did not mark the files it was installing: whose they are is not known, and
        # they stay where they are.
        grep -v "/packages/tool/2.0.0/" "$work/found" >"$work/without" || true
        mv "$work/without" "$work/found"
    fi
    if cmp -s "$work/found" "$work/old" && [ "$list" = "$(cat "$work/old.said")" ]; then
        state=old
    elif cmp -s "$work/found" "$work/new" && [ "$list" = "$(cat "$work/new.said")" ]; then
        state=new
    elif [ "$way" = older ] && grep -qE "$lost" "$work/settled"; then
        # What it had deleted cannot come back: it is enough that it is said. What it
        # had left must all be there.
        state=said
        contents >"$work/found-contents"
        local gone
        gone=$(comm -23 "$work/left-contents" "$work/found-contents" | wc -l)
        [ "$gone" = 0 ] || broken "$when" "$gone file(s) that the older one had left are lost"
    else
        show old
        broken "$when" "once put back in order, it is neither the old nor the new"
        state=neither
    fi
    if [ $state = said ] || { [ "$way" = touched ] && [ $state = old ]; }; then
        : # As it was: changed.
    elif ! "$ferro" verify >"$work/log" 2>&1; then
        broken "$when" "\`ferro verify\` finds something wrong"
    fi
    # And the work can be done again.
    if [ $state != new ] && [ $state != said ]; then
        "${kind}_ready"
        if ! "$scenario" >"$work/log" 2>&1; then
            broken "$when" "it cannot be done again: $(grep -m1 error "$work/log")"
        fi
        "${kind}_picture" >"$work/found"
        if ! cmp -s "$work/found" "$work/new"; then
            show new
            broken "$when" "done again, it is not as it should be"
        fi
    fi
    counts[$name-$state]=$((${counts[$name-$state]:-0} + 1))
    unplug
}

calls=rename,renameat,renameat2,link,linkat,symlink,symlinkat,unlink,unlinkat,mkdir,mkdirat,rmdir,write,pwrite64,fsync,fdatasync,syncfs
# Another cut, of the FERRO that puts the copy $1 back in order, at one of its changes.
second=1
cut_again() {
    local kind=${name%%-*} at
    while :; do
        at=$second
        cp --sparse=always "$1" "$work/now.img"
        plug "$work/now.img"
        if "${kind}_settle_cut" "$at" >"$work/log" 2>&1; then
            # It ended before that many changes.
            unplug
            second=1
            [ "$at" != 1 ] || return 0
            continue
        fi
        second=$((second + 1))
        copy_disk "$work/cut-3.img"
        unplug
        judge "$work/cut-3.img" "$2, then at the change $at of what puts it in order" no
        return 0
    done
}
# Stops what it runs at its change $1.
stopped() { strace -qq -o /dev/null -e trace=$calls -e "inject=$calls:signal=KILL:when=$1" "${@:2}"; }

cut_at() {
    local at=$1 when done=no
    cp --sparse=always "$work/start.img" "$work/now.img"
    plug "$work/now.img"
    if [ "$at" = end ]; then
        "$scenario" >"$work/log" 2>&1 || { cat "$work/log"; exit 1; }
        when="once it was done"
        done=yes
    else
        when="at its change $at"
        run="stopped $at"
        if "$scenario" >"$work/log" 2>&1; then
            # It ended before that many changes.
            run=
            unplug
            return 1
        fi
        run=
    fi
    copy_disk "$work/cut-1.img"
    dd if=/dev/zero of="$disk/other" bs=1 count=1 conv=fsync status=none
    copy_disk "$work/cut-2.img"
    unplug
    # Judging it puts it in order.
    cp --sparse=always "$work/cut-1.img" "$work/cut-0.img"
    judge "$work/cut-1.img" "$when" $done
    judge "$work/cut-2.img" "$when, then a flush by another" $done
    [ "$at" = end ] || cut_again "$work/cut-0.img" "$when"
}

# From its change $1 on, nothing can be written any more; then the power is cut.
filled() {
    strace -f -qq -o "$work/trace" -e trace=$fills -e "inject=$fills:error=ENOSPC:when=$1+" "${@:2}"
}
fills=write,pwrite64,mkdir,mkdirat,symlink,symlinkat,fsync,fdatasync,syncfs
full_at() {
    local at=$1 done=no
    [ "$at" != end ] || return 0
    cp --sparse=always "$work/start.img" "$work/now.img"
    plug "$work/now.img"
    run="filled $at"
    ! "$scenario" >"$work/log" 2>&1 || done=yes
    run=
    if ! grep -q INJECTED "$work/trace"; then
        unplug
        return 1
    fi
    copy_disk "$work/cut-1.img"
    unplug
    judge "$work/cut-1.img" "full at its change $at" $done
}

# An older FERRO stopped at its change $1; what it wrote is on the disk, which it did not
# see to.
older_at() {
    local at=$1 ferro=$older
    [ "$at" != end ] || return 0
    cp --sparse=always "$work/start.img" "$work/now.img"
    plug "$work/now.img"
    run="stopped $at"
    if "$scenario" >"$work/log" 2>&1; then
        run=
        unplug
        return 1
    fi
    run=
    sync -f "$disk"
    contents >"$work/left-contents"
    copy_disk "$work/cut-1.img"
    unplug
    ferro=$new_ferro
    cp --sparse=always "$work/cut-1.img" "$work/cut-0.img"
    judge "$work/cut-1.img" "the older one stopped at its change $at" no
    cut_again "$work/cut-0.img" "the older one stopped at its change $at"
}
new_ferro=$ferro
run=
f() { $run "$ferro" "$@"; }

# $1: its name; $2: what prepares the disk; $3: what is cut.
try() {
    name=$1 scenario=$3
    local wanted at=1
    for wanted in $only; do
        case "$name" in "$wanted"*) wanted=yes; break ;; esac
    done
    [ "$wanted" = yes ] || return 0
    local kind=${name%%-*} how=cut_at
    case "$name" in *-full-*) how=full_at ;; *-older-*) how=older_at ;; esac
    cp --sparse=always "$work/$kind.img" "$work/start.img"
    plug "$work/start.img"
    $2 >"$work/log" 2>&1 || { cat "$work/log"; exit 1; }
    "${kind}_picture" >"$work/old"
    said >"$work/old.said"
    unplug
    cp --sparse=always "$work/start.img" "$work/now.img"
    plug "$work/now.img"
    "$scenario" >"$work/log" 2>&1 || { cat "$work/log"; exit 1; }
    "${kind}_picture" >"$work/new"
    said >"$work/new.said"
    unplug
    $how end
    while $how $at; do
        at=$((at + step))
        # The thousands of writes of an extraction are all alike.
        [ $how != full_at ] || at=$((at + at / 20))
    done
    printf '%-19s %4s changes, %4s old, %4s new, %4s neither, %4s said lost, %4s problems\n' "$name" "$at" \
        "${counts[$name-old]:-0}" "${counts[$name-new]:-0}" "${counts[$name-neither]:-0}" \
        "${counts[$name-said]:-0}" \
        "${counts[$name]:-0}"
    [ ! -f "$work/reasons-$name" ] || sed 's/^/    /' "$work/reasons-$name"
}

# ----- FERRO's own packages --------------------------------------------------------------

truncate -s 256M "$work/own.img"
"mkfs.$fs" -q "$work/own.img"
plug "$work/own.img"
make_tool 1.0.0 "tool"
make_tool 2.0.0 "tool helper"
mkdir -p "$disk/home/offer/formulas/tool"
printf 'schema = 1\nname = "offer"\ndescription = "What is cut"\n' >"$disk/home/offer/registry.toml"
offer 1.0.0
"$ferro" config set homebrew.enabled false >/dev/null
"$ferro" tap add offer "$disk/home/offer" >/dev/null
cp -r "$disk/home/cache" "$work/cache"
unplug

own_settle() { "$ferro" cleanup; }
own_settle_cut() { stopped "$1" "$ferro" cleanup; }
# What cleaning up removed, instead of downloading it.
own_ready() { cp -r "$work/cache" "$disk/home/"; }
nothing() { :; }
own_first() { "$ferro" install offer/tool; }
own_install() { f install offer/tool; }
own_second() { own_first && offer 2.0.0 && "$ferro" update; }
own_upgrade() { f upgrade tool; }
own_again() { f install --force offer/tool; }
own_remove() { f uninstall tool; }
own_both() { own_second && "$ferro" install --side-by-side offer/tool@2.0.0; }
# Its use changed it: it is still the only copy.
own_touched() {
    own_first
    mkdir "$disk/home/packages/tool/1.0.0/share/__pycache__"
    echo made >"$disk/home/packages/tool/1.0.0/share/__pycache__/tool.pyc"
    echo changed >"$disk/home/packages/tool/1.0.0/share/file-3"
}
own_touched_second() { own_touched && offer 2.0.0 && "$ferro" update; }
own_beside() { f install --side-by-side offer/tool@2.0.0; }
own_switch() { f switch tool 2.0.0; }
try own-install nothing own_install
try own-upgrade own_second own_upgrade
try own-again own_first own_again
try own-remove own_first own_remove
try own-beside own_second own_beside
try own-switch own_both own_switch
try own-touched-upgrade own_touched_second own_upgrade
try own-touched-again own_touched own_again
try own-touched-remove own_touched own_remove
try own-touched-full-remove own_touched own_remove
try own-full-install nothing own_install
try own-full-upgrade own_second own_upgrade
try own-full-again own_first own_again
try own-full-remove own_first own_remove
try own-full-switch own_both own_switch
if [ -n "$older" ]; then
    try own-older-install nothing own_install
    try own-older-upgrade own_second own_upgrade
    try own-older-again own_first own_again
    try own-older-remove own_first own_remove
    try own-older-switch own_both own_switch
fi

# ----- Homebrew's packages ---------------------------------------------------------------

case " $only" in *" brew"*)
    truncate -s 512M "$work/brew.img"
    "mkfs.$fs" -q "$work/brew.img"
    plug "$work/brew.img"
    "$ferro" config set homebrew.prefix "$brew" >/dev/null
    "$ferro" brew install tree jq >"$work/log" 2>&1 || { cat "$work/log"; exit 1; }
    jq=$(basename "$brew"/Cellar/jq/*)
    # What it needs stays: several packages are not one change, each is.
    "$ferro" uninstall jq >/dev/null 2>&1
    unplug
    ;;
esac
# `tree` is not touched: this only puts back in order what was interrupted.
brew_ready() { :; }
brew_settle() { "$ferro" brew install tree; }
brew_settle_cut() { stopped "$1" "$ferro" brew install tree; }
brew_install() { f brew install jq; }
brew_first() { "$ferro" brew install jq; }
# There is only one version to download: an older one is made of it.
brew_older() {
    brew_first
    cp -a "$brew/Cellar/jq/$jq" "$brew/Cellar/jq/1.0"
    "$ferro" switch jq 1.0
}
brew_second() { brew_older && rm -r "$brew/Cellar/jq/$jq"; }
brew_upgrade() { f upgrade jq; }
brew_again() { f brew reinstall jq; }
brew_remove() { f uninstall jq; }
brew_switch() { f switch jq "$jq"; }
try brew-install nothing brew_install
try brew-upgrade brew_second brew_upgrade
try brew-again brew_first brew_again
try brew-remove brew_first brew_remove
try brew-switch brew_older brew_switch
try brew-full-install nothing brew_install
try brew-full-upgrade brew_second brew_upgrade
try brew-full-again brew_first brew_again
try brew-full-remove brew_first brew_remove
if [ -n "$older" ]; then
    try brew-older-install nothing brew_install
    try brew-older-upgrade brew_second brew_upgrade
    try brew-older-again brew_first brew_again
    try brew-older-remove brew_first brew_remove
fi

echo "$total cuts, $failures problems"
[ $failures = 0 ]
