#!/bin/sh
# The official package that the CI tries alone (installed, packed, brought back), and the
# command that tests it: jq, or another small one the day jq is withdrawn. Nothing is to be
# changed here for that day.
#
#   scripts/one-package.sh name      # jq
#   scripts/one-package.sh run <dir> # <dir>/jq --version

set -eu

formulas=$(dirname "$0")/../registry/official/formulas
for formula in "$formulas"/jq/*.toml "$formulas"/*/*.toml; do
  [ -f "$formula" ] || continue
  # One that needs no other, and that has a binary for the four platforms.
  ! grep -q '^packages = \["' "$formula" || continue
  test "$(grep -c '^\[\[binary\]\]' "$formula")" = 4 || continue
  command=$(sed -n 's/^commands = \["\([^"]*\)".*/\1/p' "$formula")
  [ -n "$command" ] || continue
  case $1 in
    name) basename "$(dirname "$formula")" ;;
    run) sh -c "\"\$1\"/$command" sh "$2" ;;
  esac
  exit 0
done
echo "No official package can be tried alone" >&2
exit 1
