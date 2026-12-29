#!/bin/sh
# Copies the installation script and the binaries of FERRO to its mirror,
# a Cloudflare R2 bucket served at https://pub-0c43905aeb2a4cc093abb9c25e9df233.r2.dev
# (`/install.sh`, `/dl/...`): used by install.sh and `ferro self update` when
# GitHub Pages does not answer.
#
#   scripts/mirror-r2.sh <directory of the binaries (dl/)>
#
# The script uploaded is scripts/install.sh as it is: GitHub Pages first, then this mirror.
#
# Settings: CLOUDFLARE_API_TOKEN (a token allowed to edit R2 objects),
# CLOUDFLARE_ACCOUNT_ID, and R2_BUCKET (default: ferro). The files are checked by
# their SHA-256 (and, for `ferro self update`, by the signature of FERRO's CI)
# wherever they are downloaded from: the mirror only has to serve them.
set -eu
dl="${1:?usage: mirror-r2.sh <directory of the binaries>}"
script="$(dirname "$0")/install.sh"
account="${CLOUDFLARE_ACCOUNT_ID:?CLOUDFLARE_ACCOUNT_ID is not set}"
bucket="${R2_BUCKET:-ferro}"
api="https://api.cloudflare.com/client/v4/accounts/$account/r2/buckets/$bucket/objects"

put() {
    # $1: the file, $2: its key in the bucket, $3: its media type.
    curl -fsS --retry 3 -X PUT "$api/$2" \
        -H "Authorization: Bearer ${CLOUDFLARE_API_TOKEN:?CLOUDFLARE_API_TOKEN is not set}" \
        -H "Content-Type: $3" --data-binary "@$1" > /dev/null
    echo "mirrored $2"
}

# The binaries first, the script that points to them last.
# made/ holds the packages that FERRO compiles (scripts/made.sh).
for file in "$dl"/* "$dl"/made/*; do
    [ -f "$file" ] || continue
    name=${file#"$dl"/}
    case "$name" in
        *.tar.gz) type=application/gzip ;;
        *.json) type=application/json ;;
        *) type=text/plain ;;
    esac
    put "$file" "dl/$name" "$type"
done
put "$script" install.sh text/plain
