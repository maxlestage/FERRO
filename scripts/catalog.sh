#!/bin/sh
# Packages the official catalog as `ferro update` downloads it between two versions of
# FERRO: an archive of registry/official/formulas with a header (catalog.toml), its
# SHA-256, and the file read first to know whether it is newer. ci.yml signs it, tries it
# and keeps it with the binaries; pages.yml publishes them together.
#
#   scripts/catalog.sh <version> <commit> <directory>
#
# The version only grows: ci.yml makes it from the number of its run. GNU tar.

set -eu

version=$1
commit=$2
to=$3
# From then on, a FERRO that does not have it no longer takes it: whoever holds back what
# is published cannot serve an old catalog for longer.
days=45

case "$version" in
  "" | *[!0-9]* | 0*) echo "catalog.sh: \`$version\` is not a version" >&2; exit 1 ;;
esac

name=ferro-catalog.tar.gz
created=$(date -u +%Y-%m-%d)
expires=$(date -u -d "$created + $days days" +%Y-%m-%d)
formulas=$(cd "$(dirname "$0")/../registry/official" && pwd)

mkdir -p "$to"
to=$(cd "$to" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

cat > "$work/catalog.toml" << EOF
# The official catalog of FERRO. A later one may say more: what is not known is ignored,
# and \`schema\` changes when this must not be read as before.
kind = "ferro-catalog"
schema = 1
version = $version
commit = "$commit"
created = "$created"
expires = "$expires"
EOF

# The same content gives the same archive.
tar --sort=name --owner=0 --group=0 --numeric-owner --mode=u=rwX,go=rX --mtime="$created 00:00Z" \
  -cf "$work/catalog.tar" -C "$work" catalog.toml -C "$formulas" formulas
gzip -9 -n < "$work/catalog.tar" > "$to/$name"

(cd "$to" && sha256sum "$name" > "$name.sha256")
printf '{\n  "version": %s,\n  "commit": "%s",\n  "sha256": "%s",\n  "created": "%s",\n  "expires": "%s"\n}\n' \
  "$version" "$commit" "$(cut -d ' ' -f 1 "$to/$name.sha256")" "$created" "$expires" > "$to/$name.json"
cat "$to/$name.json"
