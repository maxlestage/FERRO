#!/bin/sh
# Tries `ferro desktop` with FERRO Desktop as it is about to be published: installed because
# the CI signed it, opened, taken away; refused without its signature.
#
#   scripts/desktop-check.sh <directory of the archive> <archive> <ferro>
#
# It needs a screen: on Linux, run it under `xvfb-run`.
set -eu

files=$(cd "$1" && pwd)
archive=$2
ferro=$(cd "$(dirname "$3")" && pwd)/$(basename "$3")
work=$(mktemp -d)
server=
trap 'if [ -n "$server" ]; then kill "$server"; fi; rm -rf "$work"' EXIT

fail() { echo "::error::$*"; exit 1; }

mkdir "$work/dl" "$work/user"
cp "$files/$archive"* "$work/dl/"
port=${PORT:-8767}
python3 -m http.server "$port" --bind 127.0.0.1 --directory "$work/dl" > /dev/null 2>&1 &
server=$!
for _ in 1 2 3 4 5 6 7 8 9 10; do
  curl -fs "http://127.0.0.1:$port/" > /dev/null && break
  sleep 1
done
# A home of its own, but for the window of macOS, which must be where the system looks.
export FERRO_DOWNLOAD_URL="http://127.0.0.1:$port" FERRO_HOME="$work/ferro" HOME="$work/user"
unset XDG_DATA_HOME || true

# Without its signature, it is not installed.
mv "$work/dl/$archive.sigstore.json" "$work/kept"
if "$ferro" desktop --yes --no-open; then fail "a window without its signature was installed"; fi
echo '{}' > "$work/dl/$archive.sigstore.json"
if "$ferro" desktop --yes --no-open; then fail "a window with a false signature was installed"; fi
mv "$work/kept" "$work/dl/$archive.sigstore.json"

"$ferro" desktop --check
"$ferro" desktop --yes
sleep 5
pid=$(pgrep -f "$work.*ferro-desktop.*--engine" | head -n 1 || true)
[ -n "$pid" ] || fail "the window did not stay open"
# It has a session of its own to talk to.
pgrep -P "$pid" > /dev/null || fail "the window started no session"
kill "$pid"
"$ferro" desktop --no-open --json
"$ferro" desktop --remove --yes
if [ "$(uname -s)" = Darwin ]; then left=$HOME/Applications/FERRO.app; else left=$FERRO_HOME/desktop; fi
[ ! -e "$left" ] || fail "$left is still there"
echo "FERRO Desktop: signed, installed, opened and taken away"
