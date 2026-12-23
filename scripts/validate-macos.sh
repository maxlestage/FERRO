#!/bin/bash
# Tries FERRO on a real Mac that has a real Homebrew: FERRO works, then Homebrew itself
# (`brew linkage`, `brew list`, `brew missing`) and Apple's own tools (`codesign`,
# `spctl`, `launchctl`) say whether what it did is right.
#
#   FERRO=target/release/ferro scripts/validate-macos.sh [part...]
#
# Parts: survey packages upgrade casks installers services retire (default: all).
# It installs and removes packages and applications, one with an administrator's
# installer: for a machine made for tests, not for yours. It refuses to run elsewhere
# than in CI unless VALIDATE_ANYWAY=1.
set -u

[ "$(uname -s)" = Darwin ] || { echo "this is for macOS" >&2; exit 2; }
if [ -z "${CI:-}" ] && [ -z "${VALIDATE_ANYWAY:-}" ]; then
    echo "this installs and removes software: set VALIDATE_ANYWAY=1 to run it here" >&2
    exit 2
fi
ferro=$(cd "$(dirname "${FERRO:-target/release/ferro}")" && pwd)/ferro
prefix=$(brew --prefix)
export HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_ENV_HINTS=1 HOMEBREW_NO_INSTALL_CLEANUP=1
work=$(mktemp -d)
export FERRO_HOME="$work/ferro"
passed=0
failed=()

# check <what> <command...>: says ok, or shows what the command said.
check() {
    local what=$1 start=$SECONDS
    shift
    if "$@" > "$work/out" 2>&1; then
        passed=$((passed + 1))
        echo "ok    $what ($((SECONDS - start)) s)"
    else
        failed+=("$what")
        echo "FAIL  $what: $*"
        tail -n 25 "$work/out" | sed 's/^/        /'
    fi
}
not() { ! "$@"; }
part() { echo; echo "== $1"; }
# Every program and library of a package has a signature macOS accepts.
signed() {
    local bad=0 file
    while IFS= read -r file; do
        case "$(file -b "$file")" in
            *Mach-O*) codesign --verify "$file" 2>> "$work/signed" || { echo "$file"; bad=1; } ;;
        esac
    done < <(find "$1/" -type f \( -perm -u+x -o -name '*.dylib' -o -name '*.so' \))
    return $bad
}
versions() { brew list --formula --versions | sort; }

survey() {
    part "What FERRO finds of this Homebrew"
    sw_vers -productVersion
    brew --version | head -n 1
    check "status" "$ferro" brew status
    "$ferro" brew list --formula --versions 2> /dev/null | sort > "$work/ours"
    versions > "$work/theirs"
    check "the same packages as brew list" diff "$work/theirs" "$work/ours"
    brew list --cask --versions | sort > "$work/theirs"
    "$ferro" brew list --cask --versions 2> /dev/null | sort > "$work/ours"
    check "the same applications as brew list" diff "$work/theirs" "$work/ours"
    brew leaves | sort > "$work/theirs"
    "$ferro" brew leaves 2> /dev/null | sort > "$work/ours"
    check "the same leaves" diff "$work/theirs" "$work/ours"
}

packages() {
    part "Packages: compiled by Homebrew, put in place by FERRO"
    # Programs, libraries, one in several languages, one with steps after it.
    local list="tree ripgrep imagemagick ffmpeg postgresql@17 glib" name
    versions | cut -d ' ' -f 1 > "$work/before"
    check "install $list" "$ferro" brew install $list
    for name in $list; do
        check "$name: Homebrew sees it" brew list --versions "$name"
        check "$name: no library is missing (brew linkage)" brew linkage --test "$name"
        check "$name: signatures" signed "$prefix/opt/$name"
    done
    check "tree runs" "$prefix/bin/tree" --version
    check "ripgrep runs" "$prefix/bin/rg" --version
    check "imagemagick draws" "$prefix/bin/magick" -size 8x8 xc:red "$work/red.png"
    check "ffmpeg reads it" "$prefix/bin/ffmpeg" -v error -y -i "$work/red.png" "$work/red.jpg"
    check "postgresql has its first database" test -f "$prefix/var/postgresql@17/PG_VERSION"
    check "nothing is missing, says Homebrew" brew missing
    check "verify" "$ferro" verify
    check "Homebrew reinstalls over it" brew reinstall tree
    check "FERRO reinstalls over that" "$ferro" brew reinstall tree
    check "Homebrew removes what FERRO installed" brew uninstall ripgrep
    check "FERRO no longer lists it" not "$ferro" brew list --versions ripgrep
    check "uninstall" "$ferro" brew uninstall tree imagemagick ffmpeg
    check "its commands are gone" not test -e "$prefix/bin/magick"
    check "nothing is missing afterwards" brew missing
}

upgrade() {
    part "Upgrades"
    brew outdated --formula --json=v2 | jq -r '.formulae[].name' | sort > "$work/theirs"
    "$ferro" brew outdated --formula --json 2> /dev/null |
        jq -r '.formulae[].name' | sort > "$work/ours"
    echo "outdated: Homebrew $(wc -l < "$work/theirs"), FERRO $(wc -l < "$work/ours")"
    diff "$work/theirs" "$work/ours" | sed 's/^/        /'
    # A few: the image has large ones.
    local name some
    some=$(comm -12 "$work/theirs" "$work/ours" | grep -Ev 'gcc|llvm|python|openssl' | head -n 4)
    [ -n "$some" ] || { echo "nothing to upgrade here"; return; }
    check "upgrade $(echo $some)" "$ferro" brew upgrade $some
    for name in $some; do
        check "$name: linkage" brew linkage --test "$name"
        check "$name: signatures" signed "$prefix/opt/$name"
        check "$name: up to date for Homebrew" not grep -qx "$name" <(brew outdated --formula --quiet)
    done
    check "nothing is missing" brew missing
}

# What an application must be once in place: sealed, notarised, and marked as coming from
# the Internet, so that macOS checks it.
application() {
    check "$1: Homebrew sees it" brew list --cask --versions "$1"
    check "$1: signature" codesign --verify --deep --strict "$2"
    check "$1: accepted by Gatekeeper" spctl --assess --type execute "$2"
    check "$1: marked as downloaded" xattr -p com.apple.quarantine "$2"
}

casks() {
    part "Applications"
    check "a disk image (rectangle)" "$ferro" brew install --cask rectangle
    application rectangle /Applications/Rectangle.app
    check "a zip (hiddenbar)" "$ferro" brew install --cask hiddenbar
    application hiddenbar "/Applications/Hidden Bar.app"
    check "a font (font-hack)" "$ferro" brew install --cask font-hack
    check "the font is there" test -f "$HOME/Library/Fonts/Hack-Regular.ttf"
    check "no disk image stays mounted" not grep -qi rectangle <(hdiutil info)
    # Its user agreed to open it.
    local mark
    mark=$(xattr -p com.apple.quarantine /Applications/Rectangle.app)
    xattr -w com.apple.quarantine "01c1;${mark#*;}" /Applications/Rectangle.app
    check "reinstall" "$ferro" brew reinstall --cask rectangle
    application rectangle /Applications/Rectangle.app
    check "what its user allowed stays" grep -q '^01c1;' \
        <(xattr -p com.apple.quarantine /Applications/Rectangle.app)
    check "it opens" open -g -a /Applications/Rectangle.app
    sleep 5
    check "it runs" pgrep -x Rectangle
    check "uninstall closes and removes it" "$ferro" brew uninstall --cask rectangle
    check "it is gone" not test -e /Applications/Rectangle.app
    check "it runs no longer" not pgrep -x Rectangle
    check "Homebrew removes what FERRO installed" brew uninstall --cask hiddenbar
    check "Homebrew installs one" brew install --cask hiddenbar
    check "FERRO removes what Homebrew installed" "$ferro" brew uninstall --cask hiddenbar
    check "it is gone too" not test -e "/Applications/Hidden Bar.app"
    check "the font goes" "$ferro" brew uninstall --cask font-hack
    check "it is gone as well" not test -e "$HOME/Library/Fonts/Hack-Regular.ttf"
}

installers() {
    part "An installer of a vendor, as the administrator"
    check "without a yes, refused" not "$ferro" brew install --cask blackhole-2ch < /dev/null
    check "nothing was done" not test -e /Library/Audio/Plug-Ins/HAL/BlackHole2ch.driver
    check "install --yes" "$ferro" brew install --cask --yes blackhole-2ch
    check "it is there" test -e /Library/Audio/Plug-Ins/HAL/BlackHole2ch.driver
    check "macOS knows it" pkgutil --pkg-info audio.existential.BlackHole2ch
    check "Homebrew sees it" brew list --cask --versions blackhole-2ch
    check "uninstall --yes" "$ferro" brew uninstall --cask --yes blackhole-2ch
    check "it is gone" not test -e /Library/Audio/Plug-Ins/HAL/BlackHole2ch.driver
    check "macOS no longer knows it" not pkgutil --pkg-info audio.existential.BlackHole2ch
}

services() {
    part "Services"
    check "install redis" "$ferro" brew install redis
    check "start" "$ferro" brew services start redis
    sleep 3
    check "it answers" "$prefix/bin/redis-cli" ping
    check "Homebrew sees it running" grep -Eq '^redis +started' <(brew services list)
    check "stop" "$ferro" brew services stop redis
    sleep 1
    check "it answers no longer" not "$prefix/bin/redis-cli" ping
    check "uninstall" "$ferro" brew uninstall redis
}

retire() {
    part "Homebrew put aside, then back"
    versions > "$work/theirs"
    check "retire" "$ferro" brew retire --yes
    check "brew is FERRO" grep -qi ferro <("$prefix/bin/brew" --version)
    check "the packages are still there" "$prefix/bin/brew" list --versions
    check "brew install still works" "$prefix/bin/brew" install tree
    check "and uninstall" "$prefix/bin/brew" uninstall tree
    check "restore" "$ferro" brew restore
    check "brew is Homebrew" grep -q '^Homebrew [0-9]' <(brew --version)
    check "with the same packages" diff "$work/theirs" <(versions)
    check "in order for itself" git -C "$(brew --repository)" status --porcelain
}

[ $# -gt 0 ] || set -- survey packages upgrade casks installers services retire
for name in "$@"; do
    case $name in
        survey | packages | upgrade | casks | installers | services | retire) $name ;;
        *) echo "unknown part: $name" >&2; exit 2 ;;
    esac
done
echo
echo "$passed checks passed, ${#failed[@]} failed"
[ ${#failed[@]} -eq 0 ] || { printf '  %s\n' "${failed[@]}"; exit 1; }
