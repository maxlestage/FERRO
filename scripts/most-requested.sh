#!/bin/bash
# Installs with FERRO, on a real Mac with a real Homebrew, what people ask most of Homebrew,
# and says what does not come as Homebrew would have put it. What FERRO misses is then tried
# with Homebrew itself on the same machine: it is a fault of FERRO only when Homebrew does it.
#
#   FERRO=target/release/ferro scripts/most-requested.sh packages|applications [option...]
#
# The options are those of most-requested.ry, which makes the list (`rythme` runs it).
# For each package: Homebrew sees it, no library is missing (`brew linkage`), macOS accepts
# its signatures, and a command of it starts when it is clear which one. For each
# application: Homebrew sees it, its signature, Gatekeeper, a command if it has one. All of it
# is removed, and leaves nothing.
#
# It installs and removes software, some as the administrator, who must not be asked for a
# password: for a machine made for tests, not for yours. It refuses to run elsewhere than in
# CI unless VALIDATE_ANYWAY=1. Also:
#   EMPTY=1     first removes all that Homebrew has here, so that everything is tried
#   MINUTES=50  what is not tried by then is said, and not tried
#   UNTIL=      the same, as a date in seconds
#   ROOM=8      the gigabytes that must be free before each installation
#   GROUP=10    how many packages are asked for at once
#
# Exit code: 0, 1 for a fault of FERRO alone, 2 when nothing could be tried.
set -u

[ "$(uname -s)" = Darwin ] || { echo "this is for macOS" >&2; exit 2; }
if [ -z "${CI:-}" ] && [ -z "${VALIDATE_ANYWAY:-}" ]; then
    echo "this installs and removes software: set VALIDATE_ANYWAY=1 to run it here" >&2
    exit 2
fi
case ${1:-} in
    packages) flag=--formula ;;
    applications) flag=--cask ;;
    *) echo "usage: $0 packages|applications [--top=N] [--after=N] [--share=1/2]" >&2; exit 2 ;;
esac
kind=$1
ferro=$(cd "$(dirname "${FERRO:-target/release/ferro}")" && pwd)/ferro
prefix=$(brew --prefix)
until=${UNTIL:-$(($(date +%s) + ${MINUTES:-50} * 60))}
room=${ROOM:-8}
export HOMEBREW_NO_COLOR=1 HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_ENV_HINTS=1 \
    HOMEBREW_NO_INSTALL_CLEANUP=1 HOMEBREW_NO_ASK=1 NO_COLOR=1
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export FERRO_HOME="$work/store"
mkdir "$work/home"
# What is known of each: how it ended, its name, why. And what is to be tried again.
: > "$work/rows"
: > "$work/doubts"
: > "$work/judged"
: > "$work/started-names"
others=0
together="with those of its group: "

# ---- Helpers -------------------------------------------------------------------------------

late() { [ "$(date +%s)" -ge "$until" ]; }

# within <seconds> <command...>: ended when it takes longer, with all it started, or when the
# time of this script is up. macOS has no `timeout`.
within() {
    local end=$(($(date +%s) + $1)) pid answer
    [ "$end" -gt $((until + 30)) ] && end=$((until + 30))
    shift
    # In a group of its own.
    set -m
    "$@" < /dev/null &
    pid=$!
    set +m
    while kill -0 "$pid" 2> /dev/null; do
        if [ "$(date +%s)" -ge "$end" ]; then
            kill -TERM -- "-$pid" 2> /dev/null
            sleep 3
            kill -KILL -- "-$pid" 2> /dev/null
            wait "$pid" 2> /dev/null
            echo "error: it was not over in time"
            return 124
        fi
        sleep 0.1
    done
    wait "$pid" 2> /dev/null
    answer=$?
    return $answer
}

# Without what the summary would take for its own marks: it comes from programs of others.
plain() { tr '\t\n' '  ' | tr -d '|`<>\000-\037' | sed 's/  */ /g; s/ *$//' | cut -c 1-240; }
listed() { cut -f 1 "$work/list" | grep -qxF -e "$1"; }
# row <how it ended> <name> [why]
row() {
    local name=$2
    listed "$name" || name="$name, which others need"
    printf '%s\t%s\t%s\n' "$1" "$name" "$(printf '%s' "${3:-}" | plain)" >> "$work/rows"
}
doubt() {
    printf '%s\t%s\n' "$1" "$(printf '%s' "$2" | plain)" >> "$work/doubts"
    echo "?     $1: $(printf '%s' "$2" | plain)"
}
# The end of what a command said. The bar: GitHub obeys to lines that begin with `::`.
shown() { tail -n 15 "${1:-$work/out}" | LC_ALL=C cut -c 1-300 | LC_ALL=C sed 's/^/        | /'; }
# Why a command failed, in a line.
reason() {
    { grep -i '^ *error' "$work/out" || grep -v '^ *$' "$work/out" | tail -n 1; } | head -n 1 |
        sed 's/^ *[Ee]rror: *//'
}
free() { df -kP "$prefix" | tail -n 1 | tr -s ' ' | cut -d ' ' -f 4 | sed 's/$/ \/ 1048576/' | xargs expr; }

# Whether there is room for more, once the downloads are gone if that is needed.
fits() {
    [ "$(free)" -ge "$room" ] && return
    "$ferro" cache clear > /dev/null 2>&1
    brew cleanup --prune=all --scrub > /dev/null 2>&1
    [ "$(free)" -ge "$room" ]
}

# What came since the beginning: packages, or applications.
came() { brew list "$1" -1 2> /dev/null | sort | comm -13 "$work/before$1" -; }

# Where packages and applications are put, and what macOS knows of installers.
places() {
    local place
    if [ $flag = --formula ]; then
        set -- "$prefix"/{bin,sbin,opt,Cellar}
    else
        set -- /Applications /Applications/Utilities "$prefix"/{bin,sbin,opt,Cellar,Caskroom} \
            "$prefix"/share/{man/man1,zsh/site-functions,fish/vendor_completions.d} \
            "$prefix"/etc/bash_completion.d /usr/local /usr/local/{bin,lib,include,share} \
            "$HOME"/Applications "$HOME"/Library/{Fonts,LaunchAgents,QuickLook,Services} \
            "$HOME"/Library/{PreferencePanes,"Input Methods","Screen Savers"} \
            /Library/{LaunchAgents,LaunchDaemons,PrivilegedHelperTools,Extensions,Fonts} \
            /Library/{Frameworks,PreferencePanes,QuickLook,"Input Methods","Screen Savers"} \
            /Library/Java/JavaVirtualMachines /Library/Audio/Plug-Ins/{HAL,Components,VST,VST3}
        pkgutil --pkgs | sed 's/^/the receipt of /'
    fi
    for place in "$@"; do
        find "$place" -mindepth 1 -maxdepth 1 ! -name '.*' 2> /dev/null
    done
}
# What is there that was not when `places` was kept.
new() { places | sort -u | comm -13 "$work/places" -; }
remember() { places | sort -u > "$work/places"; }
# What is left would be in the way of the next one, or of Homebrew when it is its turn. Only on
# a machine of the CI: elsewhere, somebody else may have put it there meanwhile.
sweep() {
    local path
    take brew > /dev/null 2>&1
    [ -n "${CI:-}" ] || return 0
    new > "$work/swept"
    while IFS= read -r path; do
        case $path in
            /*) sudo rm -rf "$path" ;;
            *) sudo pkgutil --forget "${path#the receipt of }" ;;
        esac
    done < "$work/swept" > /dev/null 2>&1
}
# The lines of a file, in one.
joined() { sed 's/$/; /' "$1" | tr -d '\n' | sed 's/; $//'; }
# What was wrong with FERRO, and why.
told() { joined "$work/ferro"; [ ! -s "$work/ferro.why" ] || { printf ': '; cat "$work/ferro.why"; }; }

# ---- What is wrong with one that is there, a line for each thing ---------------------------

# The first program or library of a package whose signature macOS refuses.
unsigned() {
    local file
    find "$1/" -type f \( -perm -u+x -o -name '*.dylib' -o -name '*.so' \) | while IFS= read -r file; do
        case "$(file -b "$file")" in
            *Mach-O*) codesign --verify "$file" 2> /dev/null || { echo "$file"; break; } ;;
        esac
    done
}

# The command to start, when it is not the one that has the name of its package.
command_of() {
    case $1 in
        awscli) echo aws ;;
        cocoapods) echo pod ;;
        coreutils) echo gls ;;
        gnu-tar) echo gtar ;;
        gnupg) echo gpg ;;
        graphviz) echo dot ;;
        imagemagick) echo magick ;;
        kubernetes-cli) echo kubectl ;;
        libpq) echo psql ;;
        llama.cpp) echo llama-cli ;;
        llvm | llvm@*) echo clang ;;
        maven) echo mvn ;;
        mysql-client) echo mysql ;;
        neovim) echo nvim ;;
        openjdk | openjdk@*) echo java ;;
        poppler) echo pdftotext ;;
        postgresql@*) echo postgres ;;
        protobuf) echo protoc ;;
        python@*) echo "python${1#python@}" ;;
        redis) echo redis-server ;;
        ripgrep) echo rg ;;
        rust) echo rustc ;;
        sevenzip) echo 7zz ;;
        subversion) echo svn ;;
        whisper.cpp) echo whisper-cli ;;
        *) echo "${1%%@*}" ;;
    esac
}

# starts <name> <file...>: among these commands, the one of the package, or the only one, says
# something of itself. Nothing is asked when it is not clear which one it is. Of what only came
# with others (not in the list), it is enough that macOS starts it: some answer nothing.
starts() {
    local name=$1 one="" wanted file how answer crashed=0
    wanted=$(command_of "$name")
    shift
    for file in "$@"; do [ "${file##*/}" = "$wanted" ] && one=$file; done
    [ $# -eq 1 ] && one=$1
    [ -n "$one" ] || return 0
    for how in --version -V version -version --help; do
        HOME="$work/home" TERM=dumb within 20 "$one" "$how" > "$work/started" 2>&1
        answer=$?
        if [ $answer -eq 0 ]; then
            echo "$name" >> "$work/started-names"
            return 0
        fi
        [ $answer -eq 124 ] && break
        # Not found, not to be run, or killed: by macOS, for a library or a signature.
        [ $answer -ge 126 ] && crashed=1
    done
    [ $crashed -eq 1 ] || listed "$name" || return 0
    shown "$work/started" >&2
    echo "${one##*/} does not start"
}

# wrong_package <name> [whole]: with `whole`, its libraries were looked at already.
wrong_package() {
    local name=$1 opt="$prefix/opt/$1" file
    if [ ! -d "$opt/" ]; then
        echo "it is not there"
        return
    fi
    if [ "${2:-}" != whole ] && ! brew linkage --test "$name" > "$work/linkage" 2>&1; then
        shown "$work/linkage" >&2
        echo "a library is missing (brew linkage)"
    fi
    file=$(unsigned "$opt")
    [ -z "$file" ] || echo "a signature is refused: ${file##*/}"
    # A package of thousands of commands has none to choose.
    set -- "$opt"/bin/*
    [ -e "$1" ] && starts "$name" "$@"
}

wrong_application() {
    local name=$1 path bundle what
    new > "$work/new"
    grep -Ev "^$prefix/(Caskroom|Cellar|opt)/" "$work/new" > "$work/put" || echo "nothing of it is there"
    set --
    while IFS= read -r path; do
        case $path in
            */bin/*)
                if [ -e "$path" ]; then set -- "$@" "$path"; else echo "$path leads nowhere"; fi
                continue
                ;;
            "the receipt of "*) continue ;;
            */Applications/*) ;;
            *) continue ;;
        esac
        find "$path" -maxdepth 2 -name '*.app' -prune > "$work/bundles"
        while IFS= read -r bundle; do
            what=${bundle##*/}
            within 180 codesign --verify --deep --strict "$bundle" > "$work/said" 2>&1 ||
                { shown "$work/said" >&2; echo "the signature of $what is refused"; }
            within 180 spctl --assess --type execute "$bundle" > "$work/said" 2>&1 ||
                { shown "$work/said" >&2; echo "Gatekeeper refuses $what"; }
        done < "$work/bundles"
    done < "$work/put"
    [ $# -eq 0 ] || starts "$name" "$@"
}

# wrong <name> [whole]
wrong() {
    brew list $flag --versions "$1" > /dev/null 2>&1 || echo "Homebrew does not see it"
    if [ $flag = --formula ]; then wrong_package "$@"; else wrong_application "$1"; fi
}

# ---- Installing, removing ------------------------------------------------------------------

# put <ferro|brew> <name...>
put() {
    local who=$1
    shift
    case $who$flag in
        ferro--formula) within 900 "$ferro" brew install --formula "$@" ;;
        ferro--cask) within 480 "$ferro" brew install --cask --yes "$@" ;;
        *) within 480 brew install $flag "$@" ;;
    esac
}

# Removes all that came: what was asked for, and what came with it.
take() {
    local who=$1 answer=0 names
    names=$(came --cask)
    if [ -n "$names" ]; then
        if [ "$who" = ferro ]; then
            within 300 "$ferro" brew uninstall --cask --yes $names || answer=1
        else
            within 300 brew uninstall --cask --force $names || answer=1
        fi
    fi
    names=$(came --formula)
    if [ -n "$names" ]; then
        if [ "$who" = ferro ]; then
            within 300 "$ferro" brew uninstall --formula $names || answer=1
        else
            within 300 brew uninstall --formula --force --ignore-dependencies $names || answer=1
        fi
    fi
    return $answer
}

# alone <ferro|brew> <name>: puts it there, looks, removes it. What is wrong goes in
# $work/<who>, a line for each thing, and why it is not there in $work/<who>.why.
alone() {
    local who=$1 name=$2
    local wrongs="$work/$who"
    remember
    : > "$wrongs"
    : > "$wrongs.why"
    if put "$who" "$name" > "$work/out" 2>&1; then
        wrong "$name" >> "$wrongs"
        take "$who" > "$work/out" 2>&1 || { shown; echo "it is not removed" >> "$wrongs"; }
    else
        shown
        reason | plain > "$wrongs.why"
        echo "not installed" >> "$wrongs"
        # What it needs may have come before the failure, and stays, as it should.
        take "$who" > /dev/null 2>&1
    fi
    new | sed 's/^/it leaves /' >> "$wrongs"
    sweep
    sort -u -o "$wrongs" "$wrongs"
}
absent() { grep -qx "not installed" "$work/$1"; }
unreachable() {
    grep -Eqi 'cannot download|error sending request|timed out|could not resolve|failed to download|curl: \(' "$work/$1.why"
}

# ---- The trial -----------------------------------------------------------------------------

# Several packages at once, as people do, then each one looked at.
group() {
    local name names start=$SECONDS whole=
    if late; then
        for name in "$@"; do row untried "$name" "no time left"; done
        return
    fi
    if ! fits; then
        for name in "$@"; do row untried "$name" "$(free) GB free"; done
        return
    fi
    remember
    if ! put ferro "$@" > "$work/out" 2>&1; then
        shown
        for name in "$@"; do doubt "$name" "$together$(reason)"; done
        sweep
        return
    fi
    names=$(came --formula)
    [ -n "$names" ] && brew linkage --test $names > /dev/null 2>&1 && whole=whole
    : > "$work/good"
    for name in "$@"; do
        wrong "$name" $whole > "$work/wrongs"
        if [ -s "$work/wrongs" ]; then
            doubt "$name" "$(joined "$work/wrongs")"
        else
            echo "$name" >> "$work/good"
        fi
        echo "$name" >> "$work/judged"
    done
    # What came with them is of Homebrew too, and FERRO put it there.
    for name in $names; do
        grep -qxF -e "$name" "$work/judged" && continue
        echo "$name" >> "$work/judged"
        wrong_package "$name" $whole > "$work/wrongs"
        if [ -s "$work/wrongs" ]; then
            doubt "$name" "$(joined "$work/wrongs")"
        else
            others=$((others + 1))
        fi
    done
    take ferro > "$work/out" 2>&1 || { shown; echo "it is not removed" > "$work/left"; }
    new | sed 's/^/it leaves /' >> "$work/left"
    while IFS= read -r name; do
        # Which one of them it is, only one at a time tells.
        if [ -s "$work/left" ]; then
            doubt "$name" "$together$(joined "$work/left")"
        else
            row installed "$name"
        fi
    done < "$work/good"
    rm "$work/left"
    sweep
    echo "      $# packages, $(echo $names | wc -w | tr -d ' ') with what they need: $((SECONDS - start)) s, $(free) GB free"
}

application() {
    local name=$1 start=$SECONDS
    if late; then row untried "$name" "no time left"; return; fi
    if ! fits; then row untried "$name" "$(free) GB free"; return; fi
    alone ferro "$name"
    if [ -s "$work/ferro" ]; then
        doubt "$name" "$(told)"
    else
        row installed "$name"
        echo "ok    $name ($((SECONDS - start)) s, $(free) GB free)"
    fi
}

# judge <name> <what was wrong>: again, alone, then with Homebrew: whose fault is it?
judge() {
    local name=$1 first=$2 own again
    if late || ! fits; then
        row doubt "$name" "$first"
        return
    fi
    if [ "${first#refused: }" != "$first" ]; then
        echo "not installed" > "$work/ferro"
        echo "${first#refused: }" > "$work/ferro.why"
    else
        alone ferro "$name"
        if [ ! -s "$work/ferro" ]; then
            if [ "${first#"$together"}" != "$first" ]; then
                row apart "$name" "${first#"$together"}"
            else
                row again "$name" "$first"
            fi
            return
        fi
    fi
    alone brew "$name"
    # What was cut short says nothing of anyone.
    if late; then
        row doubt "$name" "$first"
        return
    fi
    if absent ferro && ! absent brew && unreachable ferro; then
        alone ferro "$name"
        if [ ! -s "$work/ferro" ]; then
            row again "$name" "$first"
            return
        fi
    fi
    own=$(comm -23 "$work/ferro" "$work/brew")
    again="$(told)"
    if absent ferro && absent brew; then
        if [ -n "$own" ]; then
            row fault "$name" "it fails, as with Homebrew, but $own"
        elif [ "${first#refused: }" != "$first" ]; then
            row refused "$name" "$(cat "$work/ferro.why")"
        elif unreachable ferro; then
            row network "$name" "$(cat "$work/ferro.why")"
        else
            row both "$name" "$(cat "$work/ferro.why") (Homebrew: $(cat "$work/brew.why"))"
        fi
    elif absent brew; then
        row doubt "$name" "$again (Homebrew does not install it here: $(cat "$work/brew.why"))"
    elif [ -z "$own" ]; then
        row same "$name" "$again"
    else
        row fault "$name" "$again"
    fi
}

# ---- What a person reads -------------------------------------------------------------------

count() { grep -c "^$1	" "$work/rows"; }
# table <how it ended> <title>
table() {
    local name why
    [ "$(count "$1")" -gt 0 ] || return 0
    printf '\n**%s: %s**\n\n| | |\n|---|---|\n' "$2" "$(count "$1")"
    grep "^$1	" "$work/rows" | while IFS=$'\t' read -r _ name why; do echo "| $name | $why |"; done
}
names() { grep "^$1	" "$work/rows" | cut -f 2 | paste -sd ' ' -; }

summary() {
    local asked good group how name why
    grep -v ', which others need	' "$work/rows" > "$work/asked"
    asked=$(grep -Evc '^(untried|there|out)	' "$work/asked")
    good=$(grep -Ec '^(installed|apart|again|same)	' "$work/asked")
    echo "### The $kind most asked of Homebrew, installed by FERRO"
    echo
    echo "macOS $(sw_vers -productVersion), $(brew --version | head -n 1), $("$ferro" --version | head -n 1)."
    echo "$good of the $asked that were tried are as Homebrew puts them; a command of $(cut -f 1 "$work/list" | grep -cxFf "$work/started-names") of them was started."
    [ "$others" -eq 0 ] || echo "Other packages that came with them, and are right too: $others."
    table fault "Faults of FERRO: Homebrew does these here"
    table doubt "In doubt: not compared with Homebrew"
    table refused "Refused, by Homebrew too"
    table both "Failed for both"
    table network "Downloaded by neither"
    table same "Installed, with what Homebrew has too"
    if [ "$(count apart)" -gt 0 ]; then
        printf '\n**Installed one at a time, when their group was not: %s**\n\n| | |\n|---|---|\n' "$(count apart)"
        grep '^apart	' "$work/rows" | cut -f 3 | sort -u | while IFS= read -r group; do
            printf '|'
            while IFS=$'\t' read -r how name why; do
                [ "$how" = apart ] && [ "$why" = "$group" ] && printf ' %s' "$name"
            done < "$work/rows"
            printf ' | %s |\n' "$group"
        done
    fi
    table again "Installed, the second time"
    table untried "Not tried"
    table out "Left out on purpose"
    [ "$(count there)" -eq 0 ] || printf '\n**There already: %s**\n\n%s\n' "$(count there)" "$(names there)"
    printf '\n**Installed, and removed: %s**\n\n%s\n' "$(count installed)" "$(names installed)"
}

# ---- In order ------------------------------------------------------------------------------

rythme "$(dirname "$0")/most-requested.ry" "$@" > "$work/list" || exit 2
echo "$(wc -l < "$work/list" | tr -d ' ') $kind to try, $(free) GB free, $(((until - $(date +%s)) / 60)) minutes"

if [ -n "${EMPTY:-}" ]; then
    # What a machine of the CI has of the most asked would be left out, otherwise.
    names=$(brew list --cask -1 2> /dev/null)
    [ -z "$names" ] || brew uninstall --cask --force $names > /dev/null 2>&1
    names=$(brew list --formula -1)
    [ -z "$names" ] || brew uninstall --formula --force --ignore-dependencies $names > /dev/null 2>&1
    # And the commands that others put among its own (npm, pip).
    find "$prefix/bin" "$prefix/sbin" -mindepth 1 -maxdepth 1 ! -name brew -delete 2> /dev/null
    echo "Homebrew is emptied: $(brew list --formula -1 | wc -l | tr -d ' ') packages, $(brew list --cask -1 2> /dev/null | wc -l | tr -d ' ') applications, $(free) GB free"
fi
# The same catalog for both.
brew update --quiet > "$work/out" 2>&1 && "$ferro" brew update > "$work/out" 2>&1 || { shown; exit 2; }
for one in --formula --cask; do brew list $one -1 2> /dev/null | sort > "$work/before$one"; done

waiting=
while IFS=$'\t' read -r name why <&3; do
    if [ -n "$why" ]; then
        row out "$name" "$why"
    elif grep -qxF -e "$name" "$work/before$flag"; then
        row there "$name"
    # What FERRO refuses would have its whole group refused.
    elif ! "$ferro" brew install $flag --dry-run "$name" > "$work/out" 2>&1 < /dev/null; then
        doubt "$name" "refused: $(reason)"
    elif [ "$kind" = applications ]; then
        application "$name"
    else
        waiting="$waiting $name"
        if [ "$(echo $waiting | wc -w)" -ge "${GROUP:-10}" ]; then group $waiting; waiting=; fi
    fi
done 3< "$work/list"
[ -z "$waiting" ] || group $waiting

cp "$work/doubts" "$work/again"
while IFS=$'\t' read -r name why <&3; do
    judge "$name" "$why"
    tail -n 1 "$work/rows" | sed 's/^/      /'
done 3< "$work/again"

echo
summary | tee "$work/summary"
[ -z "${GITHUB_STEP_SUMMARY:-}" ] || cat "$work/summary" >> "$GITHUB_STEP_SUMMARY"
[ "$(count fault)" -eq 0 ] || exit 1
# Nothing but what was not tried says nothing of FERRO.
grep -Eqv '^(untried|out)	' "$work/rows" || exit 2
