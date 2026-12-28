#!/bin/bash
# Tries FERRO on a Mac as it comes out of its box: no Homebrew, no tool of Apple's to be
# installed (`git`, `otool`…), nothing on the PATH but macOS. The machines that test FERRO have
# all of that, which hides what FERRO would take from it.
#
#   FERRO=target/release/ferro scripts/new-mac.sh
#
# It puts Homebrew and Apple's tools aside as the administrator, who must not be asked for a
# password, then back: for a machine made for tests, not for yours. It refuses to run elsewhere
# than in CI unless VALIDATE_ANYWAY=1.
set -u

[ "$(uname -s)" = Darwin ] || { echo "this is for macOS" >&2; exit 2; }
if [ -z "${CI:-}" ] && [ -z "${VALIDATE_ANYWAY:-}" ]; then
    echo "this puts Homebrew aside and installs software: set VALIDATE_ANYWAY=1 to run it here" >&2
    exit 2
fi
[ -e "$HOME/.ferro" ] && { echo "FERRO is here already: $HOME/.ferro" >&2; exit 2; }
root=$(cd "$(dirname "$0")/.." && pwd)
built=${FERRO:-target/release/ferro}
work=$(mktemp -d)
case "$(uname -m)" in
    arm64) archive=ferro-macos-aarch64.tar.gz default=/opt/homebrew ;;
    *) archive=ferro-macos-x86_64.tar.gz default=/usr/local ;;
esac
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
# What a person has in a new terminal, and nothing of this machine.
new() {
    env -i HOME="$HOME" USER="$(id -un)" LOGNAME="$(id -un)" TMPDIR="${TMPDIR:-/tmp}" \
        TERM=dumb LANG=en_US.UTF-8 SHELL=/bin/zsh PATH=/usr/bin:/bin:/usr/sbin:/sbin "$@"
}
ferro() { new "$HOME/.ferro/bin/ferro" "$@"; }
part() { echo; echo "== $1"; }

tools=/Library/Developer/CommandLineTools
aside=()
put_aside() {
    [ -e "$1" ] || [ -L "$1" ] || return 0
    sudo mv "$1" "$1.aside" && aside+=("$1")
}
put_back() {
    local path
    for path in ${aside[@]+"${aside[@]}"}; do
        # What FERRO made there meanwhile.
        [ -e "$path" ] && sudo mv "$path" "$path.tried"
        sudo mv "$path.aside" "$path"
    done
    aside=()
}
trap put_back EXIT

# The archive that the site gives, made while the tools are here.
mkdir "$work/dl" "$work/package"
cp "$built" "$work/package/ferro"
cp "$root/LICENSE" "$work/package/"
tar -czf "$work/dl/$archive" -C "$work/package" ferro LICENSE
(cd "$work/dl" && shasum -a 256 "$archive" > "$archive.sha256")

part "A Mac that has nothing"
[ "$default" = /opt/homebrew ] || { echo "only for Apple silicon: /usr/local is of others too" >&2; exit 2; }
put_aside "$default"
put_aside "$tools"
# What says where Xcode is, and Xcode itself.
put_aside /var/db/xcode_select_link
# The machines of GitHub have several.
for xcode in /Applications/Xcode*.app; do put_aside "$xcode"; done
check "no Homebrew" not test -e "$default"
check "none of Apple's tools" not new xcode-select -p
check "and no git" not new git --version

part "FERRO comes"
check "the installation script" new FERRO_DOWNLOAD_URL="file://$work/dl" sh "$root/scripts/install.sh"
check "it starts" ferro version
ferro doctor 2>&1 | sed 's/^/        /'
check "one of its own packages" ferro install ripgrep
check "it runs" new "$HOME/.ferro/bin/rg" --version

part "Packages of Homebrew, without Homebrew"
check "install" ferro brew install tree
check "tree runs" new "$HOME/.ferro/bin/tree" --version
# Half of what people ask for works only in the default place of Homebrew.
says_how() { ! ferro install wget > "$work/said" 2>&1 && cat "$work/said" && grep -q 'ferro brew setup' "$work/said"; }
check "what cannot be there says what to do" says_how
check "nothing was made elsewhere" not test -e "$default"

part "The place where Homebrew puts them"
# On a terminal, as a person: the question is answered, and the installation goes on.
# `script` may pass on the end of its input before the answer when both come at once.
accepted() { (sleep 10; echo y; sleep 3) | new script -q /dev/null "$HOME/.ferro/bin/ferro" install wget; }
check "asked for, and accepted" accepted
check "it is the user's" test -O "$default"
check "tree came there" new "$default/bin/tree" --version
check "wget reads a page" new "$default/bin/wget" -qO "$work/page" https://formulae.brew.sh/
check "git, which macOS has only with Apple's tools" ferro brew install git
check "it makes a repository" new "$default/bin/git" init -q "$work/repository"
check "it reads one from the network" new "$default/bin/git" ls-remote -q https://github.com/Homebrew/brew HEAD
check "python" ferro brew install python@3.14
check "it has its libraries" new "$default/bin/python3.14" -c 'import ssl, sqlite3, lzma, ctypes'
check "an application" ferro brew install --cask hiddenbar
check "its signature" new codesign --verify --deep "/Applications/Hidden Bar.app"
check "the file of a shell" new /bin/zsh -c \
    'eval "$("$HOME/.ferro/bin/ferro" brew shellenv)" && test "$(command -v wget)" = "'"$default"'/bin/wget"'
check "verify" ferro verify
check "nothing is missing" ferro brew missing
check "a newer FERRO is looked for" ferro self update --check

part "And goes"
check "the application" ferro brew uninstall --cask hiddenbar
check "it is gone" not test -e "/Applications/Hidden Bar.app"
check "the packages" ferro brew uninstall tree wget git python@3.14
check "their commands are gone" not test -e "$default/bin/git"
check "FERRO's own" ferro uninstall ripgrep

echo
echo "$passed checks passed, ${#failed[@]} failed"
[ ${#failed[@]} -eq 0 ] || { printf '  %s\n' "${failed[@]}"; exit 1; }
