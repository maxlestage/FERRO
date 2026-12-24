#!/usr/bin/env bash
# What the projects of the official packages say of themselves: archived, moved, not found,
# and their latest release. It only prints, for whoever looks after the registry.
#
#   GITHUB_TOKEN=… scripts/projects-probe.sh
#
# Without a token GitHub answers 60 requests an hour, which is not enough for all of them.
set -euo pipefail
cd "$(dirname "$0")/.."
answer=$(mktemp)
trap 'rm -f "$answer"' EXIT

# get <address>: the last status of the answer, which is left in $answer. The token goes to
# api.github.com alone, and does not follow a redirection to another host.
get() {
  local auth=()
  case "$1" in https://api.github.com/*)
    [ -z "${GITHUB_TOKEN:-}" ] || auth=(-H "Authorization: Bearer $GITHUB_TOKEN") ;;
  esac
  curl -sS -L --proto '=https' --max-time 20 -A ferro-registry ${auth[@]+"${auth[@]}"} \
    -o "$answer" -w '%{http_code}' "$1" || true
}
field() { jq -r "$1 // \"-\"" "$answer" 2> /dev/null || echo "?"; }

printf '%-18s %-5s %-9s %-38s %-20s %s\n' package http archived "answers as" release on
for formula in registry/official/formulas/*/*.toml; do
  name=$(basename "$(dirname "$formula")")
  repository=$(sed -n 's/^repository = "\(.*\)"$/\1/p' "$formula" | head -n 1)
  path=${repository#https://*/}
  path=${path%/}
  case "$repository" in
    https://github.com/*)
      project="https://api.github.com/repos/$path"
      release="$project/releases/latest" name_field=.full_name day=.published_at ;;
    https://gitlab.com/*)
      project="https://gitlab.com/api/v4/projects/${path//\//%2F}"
      release="$project/releases/permalink/latest" name_field=.path_with_namespace day=.released_at ;;
    *)
      printf '%-18s %-5s %s\n' "$name" - "${repository:-no repository}"
      continue ;;
  esac
  status=$(get "$project")
  archived=$(field '.archived | tostring') now=$(field "$name_field")
  [ "$status" = 200 ] || archived="?" now="-"
  tag="-" on="-"
  if [ "$(get "$release")" = 200 ]; then tag=$(field .tag_name) on=$(field "$day"); fi
  mark=
  [ "$archived" != true ] || mark+=" ARCHIVED"
  [ "$status" != 404 ] && [ "$status" != 410 ] || mark+=" NOT-FOUND"
  if [ "$status" = 200 ] && [ "${now,,}" != "${path,,}" ]; then mark+=" MOVED"; fi
  printf '%-18s %-5s %-9s %-38s %-20s %s%s\n' "$name" "$status" "$archived" "$now" "$tag" "${on%%T*}" "$mark"
done
# What a name that nobody has answers.
printf '%-18s %s\n' "(nobody)" "$(get https://api.github.com/repos/maxlestage/no-such-repository-for-ferro)"
