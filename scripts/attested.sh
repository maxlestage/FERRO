#!/bin/sh
# Whether FERRO still verifies who made the packages of Homebrew: a rule of Homebrew that
# changed would have it refuse what it signs. First what Homebrew says of who signs, beside what
# FERRO holds (signers.ry); then the attestations of the packages people ask most, for this
# machine. Nothing is downloaded but them, and nothing is installed.
#
#   FERRO=target/release/ferro scripts/attested.sh [how many packages]
#
# Exit code 1 when they differ, or when a package that can be installed here is refused.
set -eu
top=${1:-200}
cd "$(dirname "$0")/.."
ferro=$(cd "$(dirname "${FERRO:-target/release/ferro}")" && pwd)/ferro
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export FERRO_HOME="$work/store" HOME="$work" NO_COLOR=1
failed=0
rythme scripts/signers.ry || failed=1
rythme scripts/most-requested.ry packages --top="$top" >"$work/names"
good=0 other=0
while read -r name; do
    if "$ferro" brew verify "homebrew/$name" >"$work/said" 2>&1 </dev/null; then
        good=$((good + 1))
    elif grep -q 'attestation' "$work/said"; then
        failed=1
        cat "$work/said" >&2
    else
        other=$((other + 1))
        echo "not for this machine: $(head -n 1 "$work/said")"
    fi
done <"$work/names"
echo "$good verified, $other that cannot be installed here"
# None at all is not a success.
[ "$good" -gt 0 ] || failed=1
exit "$failed"
