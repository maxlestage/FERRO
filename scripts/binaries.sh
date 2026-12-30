#!/bin/sh
# What the site publishes of FERRO: the binaries and the catalog of a CI run of dev, put in a
# folder (pages.yml, before the site is exported).
#
#   scripts/binaries.sh FOLDER [RUN]
#
# Without RUN: the last successful one that a push to dev, or a workflow of this repository,
# started. A pull request of someone else whose branch is also named `dev` is not one.
#
# Nothing is taken that ci.yml, on dev, did not sign, nor anything older than what is published:
# a run that was slower than the next one would bring everybody back. When it fails, what is
# published stays as it is. To go back to an older version: its commit, reverted on dev.
set -eu

to=${1:?usage: binaries.sh FOLDER [RUN]}
run=${2:-}
repository=${GITHUB_REPOSITORY:?}
site="https://${GITHUB_REPOSITORY_OWNER:?}.github.io/${repository#*/}/dl"
catalog=ferro-catalog.tar.gz
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

fail() {
    echo "::error::$1: what is published stays as it is."
    exit 1
}

# The file $1 of the site, as $2; fails when the site does not have it.
published() {
    code=$(curl -sSL --retry 5 -o "$2" -w '%{http_code}' "$site/$1") || code=none
    case "$code" in
        200) ;;
        404)
            rm -f "$2"
            return 1
            ;;
        *) fail "$1 could not be read from the site ($code)" ;;
    esac
}

# Whether the archive $1 is the one that ci.yml built and signed on dev.
check() {
    folder=$(dirname "$1")
    name=$(basename "$1")
    (cd "$folder" && shasum -a 256 -c "$name.sha256") || fail "$name is not the one that was built"
    [ -f "$1.sigstore.json" ] || fail "$name is not signed"
    gh attestation verify "$1" --repo "$repository" --bundle "$1.sigstore.json" \
        --signer-workflow "$repository/.github/workflows/ci.yml" --source-ref refs/heads/dev \
        --deny-self-hosted-runners > /dev/null || fail "$name was not signed by the CI of dev"
    echo "$name: signed by the CI of dev"
}

if [ -z "$run" ]; then
    run=$(gh api "repos/$repository/actions/workflows/ci.yml/runs?branch=dev&status=success&per_page=50" \
        --jq "[.workflow_runs[] | select((.event == \"push\" or .event == \"workflow_dispatch\") and .head_repository.full_name == \"$repository\")][0].id // empty")
fi
mkdir -p "$to"
first=ferro-linux-x86_64.tar.gz.json
if [ -z "$run" ] || ! gh run download "$run" --repo "$repository" --pattern 'ferro-*' --dir "$work/run"; then
    # Published without them, the site would take FERRO away from everyone.
    if published "$first" "$work/$first"; then
        fail "The binaries of the CI run ${run:-none} could not be read"
    fi
    echo "::warning::No binaries found (CI run ${run:-none}): the site is deployed without them, install.sh will not work until the next deployment."
    exit 0
fi
find "$work/run" -type f -exec cp {} "$to/" \;
for platform in linux-x86_64 linux-aarch64 macos-aarch64 macos-x86_64; do
    [ -f "$to/ferro-$platform.tar.gz" ] || fail "The CI run $run has no binary for $platform"
done
for archive in "$to"/*.tar.gz; do check "$archive"; done

# Whether $1 comes before $2, as versions do.
before() {
    [ "$1" != "$2" ] && [ "$(printf '%s\n%s\n' "$1" "$2" | sort -V | head -n 1)" = "$1" ]
}
if published "$first" "$work/$first"; then
    new=$(jq -r .version "$to/$first")
    old=$(jq -r .version "$work/$first")
    if before "$new" "$old"; then fail "FERRO $old is published, and the CI run $run has $new"; fi
fi
if published "$catalog.json" "$work/$catalog.json"; then
    old=$(jq -r .version "$work/$catalog.json")
    if [ -f "$to/$catalog" ]; then
        new=$(jq -r .version "$to/$catalog.json")
        if before "$new" "$old"; then
            fail "Catalog $old is published, and the CI run $run has $new, made before"
        fi
    else
        # The one that is there stays there: FERRO asks for it.
        echo "::warning::The CI run $run has no catalog: the one that is published stays"
        for file in "$catalog" "$catalog.sha256" "$catalog.json" "$catalog.sigstore.json"; do
            published "$file" "$to/$file" || fail "$file is not there any more"
        done
        check "$to/$catalog"
    fi
fi
ls -l "$to"
