#!/bin/sh
# Tries `ferro update` with the catalog of the first directory (scripts/catalog.sh, and its
# signature) and the binary published in the second one, as they are about to be published:
# the catalog is taken, checked again, and whatever is not it is refused.
#
#   scripts/catalog-check.sh <catalog> <binary>

set -eu

catalog=$(cd "$1" && pwd)
binary=$(cd "$2" && pwd)
name="ferro-catalog.tar.gz"
work=$(mktemp -d)
server=
trap 'if [ -n "$server" ]; then kill "$server"; fi; rm -rf "$work"' EXIT

fail() { echo "::error::$*"; exit 1; }

tar -xzf "$binary"/ferro-linux-x86_64.tar.gz -C "$work" ferro
ferro=$work/ferro
mkdir "$work/dl"
port=${PORT:-8766}
python3 -m http.server "$port" --bind 127.0.0.1 --directory "$work/dl" > /dev/null 2>&1 &
server=$!
for _ in 1 2 3 4 5 6 7 8 9 10; do
  curl -fs "http://127.0.0.1:$port/" > /dev/null && break
  sleep 1
done

export FERRO_DOWNLOAD_URL="http://127.0.0.1:$port" FERRO_HOMEBREW=0
# What the official registry is, for the FERRO of the home $1: `true 41201`.
official() { FERRO_HOME=$work/$1 "$ferro" tap info official --json | jq -r "$2"; }
serve() { rm -f "$work"/dl/*; cp "$catalog/$name"* "$work/dl/"; }

# Taken, whole, by the FERRO of the same commit.
serve
version=$(jq .version "$catalog/$name.json")
FERRO_HOME=$work/home "$ferro" update
test "$(official home '"\(.official.published) \(.official.version)"')" = "true $version" ||
  fail "the catalog was not taken"
test "$(official home '.official.unreadable | length')" = 0 || fail "some formulas cannot be read"
there=$(find registry/official/formulas -name '*.toml' | wc -l)
test "$(official home .formulas)" = "$((there))" || fail "it does not have $there formulas"
# What the projects say of themselves, once the registry has it: of the day of its file.
projects=registry/official/formulas/PROJECTS.health
looked=null
if [ -f "$projects" ]; then looked=$(sed -n 's/^checked = "\(.*\)"$/\1/p' "$projects"); fi
test "$(official home .projects.checked)" = "$looked" || fail "it does not have what the projects say"
FERRO_HOME=$work/home "$ferro" tap verify official
FERRO_HOME=$work/home "$ferro" info "$(scripts/one-package.sh name)"

# The installed catalog, changed: not used.
changed=$(ls "$work"/home/catalog/*.tar.gz)
printf x >> "$changed"
test "$(official home .official.published 2> /dev/null)" = false || fail "a changed catalog is used"

# Refused, and the embedded one stays: without a signature; the binary, with its own
# signature, in place of the catalog.
refused() {
  FERRO_HOME=$work/$1 "$ferro" update | tee "$work/said"
  grep -q "not refreshed" "$work/said" || fail "$1: nothing was said"
  test "$(official "$1" .official.published)" = false || fail "$1: it was taken"
}
serve
rm "$work/dl/$name.sigstore.json"
refused unsigned
serve
other=$binary/ferro-linux-x86_64.tar.gz
cp "$other" "$work/dl/$name"
cp "$other.sigstore.json" "$work/dl/$name.sigstore.json"
jq --arg sha256 "$(sha256sum "$other" | cut -d ' ' -f 1)" '.sha256 = $sha256' \
  "$catalog/$name.json" > "$work/dl/$name.json"
refused binary
grep -q "it was signed as ferro-linux-x86_64.tar.gz" "$work/said" || fail "refused for another reason"
echo "Catalog $version: taken as published, and only as published."
