#!/bin/bash
# Installs the same packages in three environments (the default one and two isolated
# profiles), in a new disk made in a file, and says for each how long it took and how much
# room the disk lost. Nothing outside a temporary directory is touched, except the first
# time: the packages are downloaded once.
#
# Linux only, as root (it mounts a disk), with the tools of the file system.
#
#   scripts/bench-clones.sh btrfs|xfs|ext4 [rounds] [packages...]
#   BEFORE=/usr/local/bin/ferro-0.42 scripts/bench-clones.sh xfs 5 ripgrep node go
#   COLD=1 scripts/bench-clones.sh btrfs    nothing of the disk in memory before each one
#
# With BEFORE, another FERRO takes turns with this one: only times measured side by side
# are to be compared.
set -euo pipefail
fs=${1:-btrfs} rounds=${2:-3}
shift $(($# < 2 ? $# : 2))
packages=${*:-ripgrep node go}
ferro=$(realpath "${FERRO:-./target/release/ferro}")
before=${BEFORE:+$(realpath "$BEFORE")}
[ "$(id -u)" = 0 ] || { echo "it mounts a disk: run it as root" >&2; exit 2; }

work=$(mktemp -d) disk=$(mktemp -d) loop=
unplug() {
    ! mountpoint -q "$disk" || umount "$disk"
    [ -z "$loop" ] || losetup -d "$loop"
    loop=
}
trap 'unplug; rmdir "$disk"; rm -rf "$work"' EXIT
export HOME=$work NO_COLOR=1 FERRO_LOG=error FERRO_HOMEBREW=0
unset FERRO_PROFILE
# shellcheck disable=SC2086
FERRO_HOME=$work/first "$ferro" install --yes $packages >/dev/null

used() {
    sync -f "$disk"
    [ "$fs" != btrfs ] || btrfs filesystem sync "$disk" >/dev/null
    sleep 0.3
    df -k --output=used "$disk" | tail -1
}
export FERRO_HOME=$disk/home
printf '%-7s %-6s %5s  %-12s %-8s %8s %10s\n' disk ferro round package profile ms KiB
for round in $(seq "$rounds"); do
    turns="now"
    [ -z "$before" ] || turns=$( ((round % 2)) && echo "before now" || echo "now before")
    for turn in $turns; do
        command=$ferro
        [ "$turn" = now ] || command=$before
        rm -f "$work/disk.img"
        truncate -s "${SIZE:-5G}" "$work/disk.img"
        "mkfs.$fs" -q "$work/disk.img"
        loop=$(losetup --find --show --direct-io=on "$work/disk.img")
        mount "$loop" "$disk"
        mkdir "$FERRO_HOME"
        cp -r "$work/first/cache" "$FERRO_HOME/"
        for profile in one two; do "$command" profile create $profile >/dev/null; done
        # The network would be measured with the rest.
        for profile in default one two; do
            "$command" --profile $profile config set security.attestations off >/dev/null
        done
        for package in $packages; do
            for profile in default one two; do
                room=$(used)
                [ -z "${COLD:-}" ] || { umount "$disk"; mount "$loop" "$disk"; }
                start=$(date +%s%N)
                "$command" --profile $profile install "$package" >/dev/null
                end=$(date +%s%N)
                printf '%-7s %-6s %5s  %-12s %-8s %8s %10s\n' "$fs" "$turn" "$round" \
                    "$package" $profile $(((end - start) / 1000000)) $(($(used) - room))
            done
        done
        for profile in default one two; do "$command" --profile $profile verify >/dev/null; done
        unplug
    done
done
