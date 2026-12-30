#!/bin/sh
# Installs FERRO without Cargo: downloads the `ferro` binary built for this machine,
# checks its SHA-256, and puts it in ~/.ferro/bin (or $FERRO_HOME/bin).
#
#   curl -fsSL https://maxlestage.github.io/FERRO/install.sh | sh
#
# Run it again to update. Nothing is installed outside ~/.ferro, and nothing needs
# root. Settings (environment variables):
#   FERRO_HOME          where FERRO lives (default: ~/.ferro)
#   FERRO_OLDER=1       put an older version than the one that is there
#   FERRO_DOWNLOAD_URL  where the binaries are (default: the address below, then
#                       its mirror)
set -eu

base="${FERRO_DOWNLOAD_URL:-https://maxlestage.github.io/FERRO/dl}"
# The same files, served as static files: used when the first address (GitHub Pages)
# does not answer (Cloudflare R2).
mirrors="https://pub-0c43905aeb2a4cc093abb9c25e9df233.r2.dev/dl"
home="${FERRO_HOME:-$HOME/.ferro}"

say() { printf '%s\n' "$*"; }
fail() { printf 'error: %s\n' "$*" >&2; exit 1; }

case "$(uname -s)" in
    Darwin) os=macos ;;
    Linux) os=linux ;;
    *) fail "FERRO runs on macOS and Linux, not on $(uname -s)" ;;
esac
case "$(uname -m)" in
    x86_64 | amd64) arch=x86_64 ;;
    arm64 | aarch64) arch=aarch64 ;;
    *) fail "FERRO runs on x86_64 and ARM64, not on $(uname -m)" ;;
esac
# A terminal that Rosetta translates says that this Mac has an Intel processor.
if [ "$os" = macos ] && [ "$(sysctl -n hw.optional.arm64 2>/dev/null)" = 1 ]; then
    arch=aarch64
fi
archive="ferro-$os-$arch.tar.gz"

if command -v curl >/dev/null 2>&1; then
    # HTTPS only (file:// for a copy of the binaries on this machine).
    fetch() { curl -fsSL --proto '=https,file' --tlsv1.2 -o "$2" "$1"; }
elif command -v wget >/dev/null 2>&1; then
    # Nothing there leads elsewhere, and a redirection could leave HTTPS. BusyBox has no
    # option for it.
    stay=""
    if wget --help 2>&1 | grep -q max-redirect; then stay="--max-redirect=0"; fi
    fetch() { wget -q $stay -O "$2" "$1"; }
else
    fail "curl or wget is needed to download FERRO"
fi
if command -v sha256sum >/dev/null 2>&1; then
    digest() { sha256sum "$1" | cut -d ' ' -f 1; }
elif command -v shasum >/dev/null 2>&1; then
    digest() { shasum -a 256 "$1" | cut -d ' ' -f 1; }
else
    fail "sha256sum or shasum is needed to check the download"
fi

work=$(mktemp -d)
trap 'rm -rf "$work"; rm -f "$home/bin/ferro.new" "$home/bin/ferro.kept"' EXIT

say "Downloading FERRO for $os $arch..."
# The archive and its SHA-256 from the same place: the first one that answers.
download() {
    fetch "$1/$archive" "$work/$archive" 2>/dev/null &&
        fetch "$1/$archive.sha256" "$work/$archive.sha256" 2>/dev/null
}
if ! download "$base"; then
    if [ -n "${FERRO_DOWNLOAD_URL:-}" ]; then
        fail "cannot download $base/$archive"
    fi
    found=""
    for mirror in $mirrors; do
        say "$base does not answer: trying $mirror..."
        if download "$mirror"; then found=$mirror; break; fi
        base=$mirror
    done
    [ -n "$found" ] || fail "cannot download $archive from GitHub Pages or its mirror"
fi

expected=$(cut -d ' ' -f 1 "$work/$archive.sha256")
actual=$(digest "$work/$archive")
[ -n "$expected" ] && [ "$expected" = "$actual" ] ||
    fail "the download does not have the expected SHA-256 (expected $expected, got $actual): nothing was installed"

# -o: it belongs to who installs it, also to root, not to who made the archive.
tar -xzof "$work/$archive" -C "$work"
[ -f "$work/ferro" ] || fail "the archive does not hold the ferro binary"
chmod 755 "$work/ferro"
mkdir -p "$home/bin"
# Tried where it goes: programs may be forbidden in the temporary directory.
mv -f "$work/ferro" "$home/bin/ferro.new"
said=$("$home/bin/ferro.new" version 2>/dev/null) || fail "the downloaded binary does not run on this machine"

# A mirror can be late: an older FERRO may not read what a newer one recorded.
here=""
if [ -x "$home/bin/ferro" ] && here=$("$home/bin/ferro" version 2>/dev/null); then
    if [ "${FERRO_OLDER:-}" != 1 ] && printf '%s\n%s\n' "$here" "$said" | awk '
        { split($2, part, "."); for (i = 1; i <= 3; i++) of[NR, i] = part[i] + 0 }
        END { for (i = 1; i <= 3; i++) if (of[1, i] != of[2, i]) exit !(of[1, i] > of[2, i]); exit 1 }'
    then
        say "$here is there, and newer than what was downloaded ($said): nothing was changed."
        say "FERRO_OLDER=1 puts the older one in its place."
        exit 0
    fi
fi

if [ -f "$home/bin/ferro" ] && [ "$here" != "$said" ]; then
    # As `ferro self update` does: the one before is one name away. The same one again does
    # not take its place.
    cp -p "$home/bin/ferro" "$home/bin/ferro.kept"
    mv -f "$home/bin/ferro.kept" "$home/bin/ferro.previous"
fi
# Moved into place in one step: a running ferro is never half replaced.
mv -f "$home/bin/ferro.new" "$home/bin/ferro"
if [ -f "$work/LICENSE" ]; then
    cp "$work/LICENSE" "$home/LICENSE"
fi

say "$("$home/bin/ferro" version) installed in $home/bin"
case ":$PATH:" in
    *":$home/bin:"*) say "Try: ferro install ripgrep" ;;
    *)
        say "Add it to your PATH (in ~/.profile, ~/.bashrc or ~/.zshrc):"
        say "  export PATH=\"$home/bin:\$PATH\""
        say "Then: ferro doctor"
        ;;
esac
