#!/bin/bash
# Tries FERRO on a real Mac that has a real Homebrew: FERRO works, then Homebrew itself
# (`brew linkage`, `brew list`, `brew missing`) and Apple's own tools (`codesign`,
# `spctl`, `launchctl`) say whether what it did is right.
#
#   FERRO=target/release/ferro scripts/validate-macos.sh [part...]
#
# Parts: survey packages upgrade own last mirror casks installers services retire (default:
# all). `last` is for Intel Macs, and does nothing on the others.
# It installs and removes packages and applications, some as the administrator, who must
# not be asked for a password: for a machine made for tests, not for yours. It refuses to
# run elsewhere than in CI unless VALIDATE_ANYWAY=1.
set -u

[ "$(uname -s)" = Darwin ] || { echo "this is for macOS" >&2; exit 2; }
if [ -z "${CI:-}" ] && [ -z "${VALIDATE_ANYWAY:-}" ]; then
    echo "this installs and removes software: set VALIDATE_ANYWAY=1 to run it here" >&2
    exit 2
fi
ferro=$(cd "$(dirname "${FERRO:-target/release/ferro}")" && pwd)/ferro
prefix=$(brew --prefix)
export HOMEBREW_NO_COLOR=1 HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_ENV_HINTS=1 HOMEBREW_NO_INSTALL_CLEANUP=1
work=$(mktemp -d)
export FERRO_HOME="$work/ferro"
# Homebrew no longer compiles new versions for Intel Macs: few packages are left there.
intel=false
[ "$(uname -m)" = x86_64 ] && intel=true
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
# refused <text> <command...>: it fails, and says that text: not for another reason.
refused() {
    local why=$1
    shift
    if "$@" < /dev/null > "$work/refused" 2>&1; then
        cat "$work/refused"
        echo "it was not refused"
        return 1
    fi
    cat "$work/refused"
    grep -qF -e "$why" "$work/refused"
}
part() { echo; echo "== $1"; }
# Builds a package twice: the same files, or differences FERRO explains in full. A build on
# macOS holds its directory and an identifier of the linker, which sandbox-exec cannot hide.
twice() {
    "$ferro" reproduce --yes "$1" --json > "$work/twice.json"
    jq . "$work/twice.json"
    jq -e --arg name "$1" '.[0].name == $name and all(.[].differences[]; .complete == true)' "$work/twice.json"
}
# Every program and library of a package has a signature macOS accepts. On Intel a program
# may have none, as those Homebrew compiled there: a wrong one is refused there too.
signed() {
    local bad=0 file
    [ -d "$1" ] || { echo "$1 is not there"; return 1; }
    while IFS= read -r file; do
        case "$(file -b "$file")" in
            *Mach-O*)
                codesign --verify "$file" 2> "$work/signed" && continue
                $intel && grep -q "not signed at all" "$work/signed" && continue
                cat "$work/signed"
                bad=1
                ;;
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
    $intel && list="tree jq htop automake vorbis-tools timidity"
    versions | cut -d ' ' -f 1 > "$work/before"
    check "install $list" "$ferro" brew install $list
    for name in $list; do
        check "$name: Homebrew sees it" brew list --versions "$name"
        check "$name: no library is missing (brew linkage)" brew linkage --test "$name"
        # Up to what only a formula says: which packages are needed for their files alone.
        check "$name: the same libraries" diff <(brew linkage "$name" | sed '/ no linkage:$/,$d; / not requiring linkage:$/,$d') \
            <(FERRO_AS_BREW=1 "$ferro" brew linkage "$name" | sed '/ no linkage:$/,$d')
        check "$name: loaded by the same programs" diff <(brew linkage --reverse "$name" | sort) \
            <(FERRO_AS_BREW=1 "$ferro" brew linkage --reverse "$name" | sort)
        check "$name: no library is missing (ferro)" env FERRO_AS_BREW=1 "$ferro" brew linkage --test "$name"
        check "$name: signatures" signed "$prefix/opt/$name"
    done
    check "tree runs" "$prefix/bin/tree" --version
    if $intel; then
        check "automake runs" "$prefix/bin/automake" --version
        check "vorbis-tools runs" "$prefix/bin/oggenc" --version
        # Homebrew no longer compiles for these Macs: said, and nothing half done.
        "$ferro" brew install ripgrep > "$work/refused" 2>&1
        check "ripgrep is refused, and why" grep "for Intel Macs" "$work/refused"
        check "FERRO's own is named" grep "ferro install official/ripgrep" "$work/refused"
        check "nothing of it is here" not test -e "$prefix/opt/ripgrep"
    else
        check "ripgrep runs" "$prefix/bin/rg" --version
        check "imagemagick draws" "$prefix/bin/magick" -size 8x8 xc:red "$work/red.png"
        check "ffmpeg reads it" "$prefix/bin/ffmpeg" -v error -y -i "$work/red.png" "$work/red.jpg"
        check "postgresql has its first database" test -f "$prefix/var/postgresql@17/PG_VERSION"
    fi
    check "nothing is missing, says Homebrew" brew missing
    # The same answers as Homebrew's, whatever the order.
    local asked
    while read -r asked; do
        # shellcheck disable=SC2086
        check "brew $asked" diff <(brew $asked | sort) <(FERRO_AS_BREW=1 "$ferro" brew $asked | sort)
    done << 'END'
leaves
list --installed-on-request
list --no-installed-on-request
list --formula --full-name
deps --union tree automake
deps --direct glib
deps --for-each glib automake
uses --installed gettext
uses --installed --recursive gettext
search --formula /^automake/
unlink --dry-run tree
unlink -n imagemagick
END
    # Under the name of brew, the words that applications look for: who needs a package.
    # In a workflow of GitHub, Homebrew writes its errors as annotations (`::error::…`).
    local theirs ours
    theirs=$(env -u GITHUB_ACTIONS brew uninstall gettext 2>&1 | grep "required by")
    ours=$(FERRO_AS_BREW=1 "$ferro" brew uninstall gettext 2>&1 | grep "required by")
    echo "$theirs"
    check "brew uninstall gettext: refused in the same words" test "$theirs" = "$ours"
    check "brew nothere: unknown to both" diff <(brew nothere 2>&1 | grep -o "Unknown command: brew nothere") \
        <(FERRO_AS_BREW=1 "$ferro" brew nothere 2>&1 | grep -o "Unknown command: brew nothere")
    # 1 when there are some, as with the real one.
    ours=$(FERRO_AS_BREW=1 "$ferro" brew vulns --severity critical --fix-type=released --json | grep -c '"skipped_formulae"')
    check "brew vulns --severity critical: in the form of Homebrew" test "$ours" = 1
    brew unlink tree > /dev/null
    check "brew link --dry-run tree" diff <(brew link --dry-run tree | grep "^$prefix" | sort) \
        <("$ferro" brew link --dry-run tree | grep "^$prefix" | sort)
    check "FERRO links it" "$ferro" brew link tree
    check "it runs again" "$prefix/bin/tree" --version
    check "verify" "$ferro" verify
    check "Homebrew reinstalls over it" brew reinstall tree
    check "FERRO reinstalls over that" "$ferro" brew reinstall tree
    local theirs=ripgrep ours="tree imagemagick ffmpeg" command=magick
    $intel && theirs=htop ours="tree vorbis-tools timidity" command=oggenc
    check "Homebrew removes what FERRO installed" brew uninstall $theirs
    check "FERRO no longer lists it" not "$ferro" brew list --versions $theirs
    check "uninstall" "$ferro" brew uninstall $ours
    check "its commands are gone" not test -e "$prefix/bin/$command"
    check "nothing is missing afterwards" brew missing
}

# older <name>: installs the version before the current one, as Homebrew compiled it then.
# It comes from a formula of the past, in a tap of this machine that goes at once; the
# receipt then says what it said on the day this version was the current one.
older() {
    local name=$1 now commit tap="$prefix/Library/Taps/ferro/homebrew-past"
    [ "$prefix" = /usr/local ] && tap=/usr/local/Homebrew/Library/Taps/ferro/homebrew-past
    now=$(brew info --json=v2 "$name" | jq -r '.formulae[0].versions.stable')
    commit=$(curl -fsS ${GH_TOKEN:+-H "Authorization: Bearer $GH_TOKEN"} \
        "https://api.github.com/repos/Homebrew/homebrew-core/commits?per_page=60&path=Formula/${name:0:1}/$name.rb" |
        jq -r --arg name "$name" --arg now "$now" '[.[]
            | (.commit.message | split("\n")[0]) as $said
            | select($said | startswith($name + ": update ") and endswith(" bottle."))
            | select($said != ($name + ": update " + $now + " bottle.")) | .sha][0] // empty')
    [ -n "$commit" ] || { echo "no older version of $name"; return 1; }
    mkdir -p "$tap/Formula"
    curl -fsS -o "$tap/Formula/$name.rb" \
        "https://raw.githubusercontent.com/Homebrew/homebrew-core/$commit/Formula/${name:0:1}/$name.rb" || return
    brew uninstall --ignore-dependencies "$name" 2> /dev/null
    brew trust ferro/past 2> /dev/null
    brew install "ferro/past/$name" || return
    local receipt
    receipt=$(echo "$prefix/opt/$name/INSTALL_RECEIPT.json")
    jq '.source.tap = "homebrew/core"' "$receipt" > "$work/receipt" && cat "$work/receipt" > "$receipt"
    rm -r "$tap"
}

# What Homebrew knows of these packages: the version in use, asked for or not, pinned.
state() {
    local name
    for name in "$@"; do
        echo "$name $(readlink "$prefix/opt/$name") $(readlink "$prefix/bin/$name")"
    done
    brew leaves --installed-on-request | sort
    brew list --pinned
}

upgrade() {
    part "Upgrades"
    local name some past="tree jq ripgrep"
    $intel && past="tree jq"
    for name in $past; do check "$name as it was before" older "$name"; done
    # The same catalog for both: the one of the machine can be of last week.
    brew update --quiet
    brew list --versions $past
    # Those of other sources have their source in their name.
    brew outdated --formula --json=v2 | jq -r '.formulae[].name' | sort > "$work/theirs"
    "$ferro" brew outdated --formula --json=v2 2> /dev/null |
        jq -r '.formulae[].name' | sort > "$work/ours"
    for name in $(grep / "$work/theirs"); do
        check "$name: its newer version is seen too" grep -qx "$name" "$work/ours"
    done
    echo "outdated: Homebrew $(wc -l < "$work/theirs"), FERRO $(wc -l < "$work/ours")"
    comm -12 "$work/theirs" "$work/ours" > "$work/both"
    # `tree`, which is removed and brought back further on, and a few: the image has large ones.
    some=$(grep -Ev '/|gcc|llvm|python|openssl' "$work/both" | grep -vx tree | head -n 3)
    some="tree $some"
    # Those made old above can come; most others can no longer, on Intel.
    $intel && some=$past
    # On Intel, Homebrew also counts what it no longer compiles.
    if $intel; then
        check "FERRO sees nothing to upgrade that Homebrew does not" \
            test -z "$(comm -13 "$work/theirs" "$work/ours")"
        echo "        only for Homebrew: $(comm -23 "$work/theirs" "$work/ours" | tr '\n' ' ')"
    else
        check "Homebrew and FERRO see the same to upgrade" diff "$work/theirs" "$work/ours"
    fi
    check "there is something to upgrade" grep -qx tree "$work/both"
    grep -qx tree "$work/both" || return
    check "a snapshot before" "$ferro" snapshot create before
    state $some > "$work/state"
    check "upgrade $(echo $some)" "$ferro" brew upgrade $some
    for name in $some; do
        check "$name: linkage" brew linkage --test "$name"
        check "$name: signatures" signed "$prefix/opt/$name"
        check "$name: up to date for Homebrew" not grep -qx "$name" <(brew outdated --formula --quiet)
    done
    check "nothing is missing" brew missing
    state $some > "$work/upgraded"
    check "coming back" "$ferro" rollback --yes
    state $some > "$work/back"
    check "all is as before for Homebrew" diff "$work/state" "$work/back"
    for name in $some; do check "$name: linkage again" brew linkage --test "$name"; done
    check "nothing is missing once back" brew missing
    check "Homebrew's cleanup leaves what is in use" brew cleanup --dry-run $some
    sed 's/^/        /' "$work/out" | head -n 6
    check "coming back again: upgraded" "$ferro" brew upgrade $some
    state $some > "$work/back"
    check "all is as upgraded for Homebrew" diff "$work/upgraded" "$work/back"
    check "and as in the snapshot" "$ferro" snapshot restore before --yes
    state $some > "$work/back"
    check "all is as in the snapshot for Homebrew" diff "$work/state" "$work/back"
    check "upgraded for good" "$ferro" brew upgrade $some
    # Nothing of it stays in the prefix: it comes from its kept entry and the cache.
    check "a snapshot after" "$ferro" snapshot create after
    check "Homebrew removes all of tree" brew uninstall --force --ignore-dependencies tree
    check "the snapshot has it back" "$ferro" snapshot restore after --yes
    check "Homebrew sees it" brew list --versions tree
    check "it runs" "$prefix/bin/tree" --version
    check "nothing is missing after all this" brew missing
    # All of it at once, prepared and not done: what cannot come does not stop the rest.
    check "a general upgrade is possible" "$ferro" brew upgrade --dry-run
    tail -n 6 "$work/out" | cut -c 1-160 | sed 's/^/        /'
}

own() {
    part "What FERRO knows of all this, and its own packages"
    local file="$work/installed" some answer name
    check "the catalog and the registries" "$ferro" update
    check "tree and node, of FERRO" "$ferro" install --yes tree node
    check "node runs" "$FERRO_HOME/bin/node" --version
    check "their signatures" signed "$FERRO_HOME/packages"
    # One of Homebrew that is there: the same everywhere below.
    some=$(brew list --formula | grep -Fvx -e tree -e node | head -n 1)
    check "the graph" "$ferro" graph
    "$ferro" graph --format json > "$file.json"
    for name in tree node "$some"; do
        check "$name is in it" grep -Fq "\"$name\"" "$file.json"
    done
    check "a bill of materials (SPDX)" "$ferro" sbom --output "$file.spdx.json"
    check "a bill of materials (CycloneDX)" "$ferro" sbom --format cyclonedx --output "$file.cdx.json"
    for name in tree node "$some"; do
        check "$name is in SPDX" jq -e --arg name "$name" 'any(.packages[]; .name == $name)' "$file.spdx.json"
        check "$name is in CycloneDX" jq -e --arg name "$name" 'any(.components[]; .name == $name)' "$file.cdx.json"
    done
    # Some may be known: 3 is an answer, 1 is not.
    "$ferro" audit --vulnerabilities > "$file.known" 2>&1
    answer=$?
    check "the known vulnerabilities (answer $answer)" grep -qx '[03]' <(echo $answer)
    tail -n 5 "$file.known" | cut -c 1-160 | sed 's/^/        /'
    # The same package again, in a profile: the disk keeps once what is the same.
    check "a profile" "$ferro" profile create second
    check "node in it" "$ferro" --profile second install --yes node
    check "it runs" "$FERRO_HOME/envs/second/bin/node" --version
    "$ferro" --profile second cache info --json > "$file.cache"
    check "its files are clones ($(jq -c .cloned "$file.cache"))" jq -e '.cloned.files > 0' "$file.cache"
    check "their signatures" signed "$FERRO_HOME/envs/second/packages"
    check "the profile verifies" "$ferro" --profile second verify
    check "the profile goes" "$ferro" profile delete --yes second
    check "the first node still runs" "$FERRO_HOME/bin/node" --version
    check "tree, built twice from its source, is the same but for what macOS puts in it" twice tree
    check "verify" "$ferro" verify
    check "uninstall" "$ferro" uninstall tree node
}

# What an application must be once in place: sealed, notarised, and marked as coming from
# the Internet, so that macOS checks it.
application() {
    check "$1: Homebrew sees it" brew list --cask --versions "$1"
    check "$1: signature" codesign --verify --deep --strict "$2"
    check "$1: accepted by Gatekeeper" spctl --assess --type execute "$2"
    check "$1: marked as downloaded" xattr -p com.apple.quarantine "$2"
}

# shows <application> <version>: what it says of itself.
shows() { plutil -replace CFBundleShortVersionString -string "$2" "$1/Contents/Info.plist"; }

# older <cask> <application>: as if its version 0.0.1 had been installed.
older() {
    local room="$prefix/Caskroom/$1" version
    version=$(brew list --cask --versions "$1" | awk '{ print $2 }')
    mv "$room/$version" "$room/0.0.1"
    mv "$room/.metadata/$version" "$room/.metadata/0.0.1"
    jq '.source.version = "0.0.1" | .source.bundle_short_version = "0.0.1"' \
        "$room/.metadata/INSTALL_RECEIPT.json" > "$work/receipt.json"
    cp "$work/receipt.json" "$room/.metadata/INSTALL_RECEIPT.json"
    shows "$2" 0.0.1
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
    # One that updates itself, and here did not.
    check "it comes back" "$ferro" brew install --cask rectangle
    check "it is made older" older rectangle /Applications/Rectangle.app
    check "FERRO finds it late" grep -qw rectangle <("$ferro" brew outdated --cask)
    check "unless told to leave it" not grep -qw rectangle \
        <(HOMEBREW_NO_UPGRADE_AUTO_UPDATES_CASKS=1 "$ferro" brew outdated --cask)
    echo "      Homebrew finds late: $(brew outdated --cask --quiet | tr '\n' ' ')"
    check "it goes with the others" grep -qw rectangle <("$ferro" brew upgrade --cask --dry-run)
    check "it is upgraded" "$ferro" brew upgrade --cask rectangle
    application rectangle /Applications/Rectangle.app
    check "it is late no more" not grep -qw rectangle <("$ferro" brew outdated --cask)
    # Then it goes further than Homebrew knows.
    check "it is made newer" shows /Applications/Rectangle.app 999.0.0
    check "it is not taken back" not grep -qw rectangle <("$ferro" brew outdated --cask --greedy)
    check "info tells it" grep -q "it updated itself to 999.0.0" <("$ferro" brew info --cask rectangle)
    check "it goes for good" "$ferro" brew uninstall --cask rectangle
    check "Homebrew removes what FERRO installed" brew uninstall --cask hiddenbar
    check "Homebrew installs one" brew install --cask hiddenbar
    check "FERRO removes what Homebrew installed" "$ferro" brew uninstall --cask hiddenbar
    check "it is gone too" not test -e "/Applications/Hidden Bar.app"
    check "FERRO holds an application" "$ferro" brew pin --cask font-hack
    check "Homebrew sees it" grep -qw font-hack <(brew list --pinned)
    check "Homebrew releases it" brew unpin --cask font-hack
    check "and holds it" brew pin --cask font-hack
    check "FERRO sees it" grep -qw font-hack <("$ferro" pins)
    check "FERRO releases it" "$ferro" brew unpin --cask font-hack
    check "none is held" not grep -qw font-hack <(brew list --pinned)
    check "the font goes" "$ferro" brew uninstall --cask font-hack
    check "it is gone as well" not test -e "$HOME/Library/Fonts/Hack-Regular.ttf"
}

installers() {
    part "An installer of a vendor, as the administrator"
    check "without a yes, refused" refused "nobody can be asked" "$ferro" brew install --cask blackhole-2ch
    check "nothing was done" not test -e /Library/Audio/Plug-Ins/HAL/BlackHole2ch.driver
    check "install --yes" "$ferro" brew install --cask --yes blackhole-2ch
    check "it is there" test -e /Library/Audio/Plug-Ins/HAL/BlackHole2ch.driver
    check "macOS knows it" pkgutil --pkg-info audio.existential.BlackHole2ch
    check "Homebrew sees it" brew list --cask --versions blackhole-2ch
    check "uninstall --yes" "$ferro" brew uninstall --cask --yes blackhole-2ch
    check "it is gone" not test -e /Library/Audio/Plug-Ins/HAL/BlackHole2ch.driver
    check "macOS no longer knows it" not pkgutil --pkg-info audio.existential.BlackHole2ch
    $intel || finishers
}

# gone <name> <path...>: nothing of an application is left.
gone() {
    local name=$1 path
    shift
    for path in "$@" "$prefix/Caskroom/$name"; do
        check "$name: ${path#"$prefix/"} is gone" not test -e "$path" -o -L "$path"
    done
    check "$name: Homebrew no longer lists it" not brew list --cask --versions "$name"
}
owner() { [ "$(stat -f %Su:%Sg "$2")" = "$1" ]; }

# What a program of the vendor finishes, what changes the owner of files, and what goes in
# /Library: the three that Homebrew does with nothing said.
finishers() {
    part "What a vendor finishes, and what is for all the users"
    local app=/Applications/OrbStack.app jdk=/Library/Java/JavaVirtualMachines/graalvm-25.jdk
    local driver=/Library/Audio/Plug-Ins/HAL/ProxyAudioDevice.driver sdk="$prefix/share/google-cloud-sdk"

    check "orbstack: without a yes, refused" refused "nobody can be asked" "$ferro" brew install --cask orbstack
    check "what would be run is told" grep -q "OrbStack.app/Contents/MacOS/bin/orbctl _internal" "$work/refused"
    gone orbstack "$app"
    check "orbstack: install --yes" "$ferro" brew install --cask --yes orbstack
    application orbstack "$app"
    check "orbstack: it starts" "$prefix/bin/orbctl" version
    check "orbstack: its removal too, without a yes" \
        refused "orbctl _internal brew-uninstall" "$ferro" brew uninstall --cask orbstack
    check "orbstack: it is still there" test -d "$app"
    check "orbstack: Homebrew removes it" brew uninstall --cask orbstack
    gone orbstack "$app" "$prefix/bin/orbctl" "$prefix/bin/orb"

    check "gcloud-cli: nothing is done before" not test -e "$HOME/.config/gcloud/virtenv"
    check "gcloud-cli: install --yes" "$ferro" brew install --cask --yes gcloud-cli
    check "gcloud-cli: Homebrew sees it" brew list --cask --versions gcloud-cli
    check "gcloud-cli: it starts" "$prefix/bin/gcloud" version
    check "gcloud-cli: its steps after that are done" test -d "$HOME/.config/gcloud/virtenv"
    check "gcloud-cli: again over it" "$ferro" brew reinstall --cask --yes gcloud-cli
    check "gcloud-cli: it still starts" "$prefix/bin/gcloud" version
    check "gcloud-cli: uninstall --zap" "$ferro" brew uninstall --cask --zap --yes gcloud-cli
    gone gcloud-cli "$prefix/bin/gcloud" "$prefix/bin/bq" "$sdk"

    check "parsec: install --yes" "$ferro" brew install --cask --yes parsec
    check "parsec: Homebrew sees it" brew list --cask --versions parsec
    check "parsec: signature" codesign --verify --deep --strict /Applications/Parsec.app
    check "parsec: accepted by Gatekeeper" spctl --assess --type execute /Applications/Parsec.app
    check "parsec: uninstall --zap" "$ferro" brew uninstall --cask --zap --yes parsec
    gone parsec /Applications/Parsec.app "$HOME/.parsec"
    check "macOS no longer knows it" not pkgutil --pkg-info tv.parsec.www

    # All that an installer put there is the user's. FERRO changes nothing when it is already,
    # whatever its group: MAMP leaves it to `admin`, where Homebrew then writes `staff`.
    check "mamp: install --yes" "$ferro" brew install --cask --yes mamp
    check "mamp: Homebrew sees it" brew list --cask --versions mamp
    check "mamp: it is there" test -d /Applications/MAMP
    check "mamp: all of it is the user's" not grep -q . <(find /Applications/MAMP ! -user "$(id -un)")
    check "mamp: uninstall --yes" "$ferro" brew uninstall --cask --yes mamp
    gone mamp /Applications/MAMP "/Applications/MAMP PRO"

    local remover
    for remover in "brew uninstall --cask" "$ferro brew uninstall --cask --yes"; do
        check "proxy-audio-device: install --yes" "$ferro" brew install --cask --yes proxy-audio-device
        check "its driver is there, of the system" owner root:wheel "$driver"
        check "its signature" codesign --verify --deep --strict "$driver"
        check "proxy-audio-device: Homebrew sees it" brew list --cask --versions proxy-audio-device
        check "it is removed by $(basename "${remover%% *}")" $remover proxy-audio-device
        gone proxy-audio-device "$driver" "/Applications/Proxy Audio Device Settings.app"
    done

    # What is there already is not FERRO's to replace.
    sudo mkdir -p "$jdk"
    check "graalvm-jdk: what is there is not replaced" refused "$jdk is in the way" \
        "$ferro" brew install --cask --yes graalvm-jdk
    check "it is still there, of the system" owner root:wheel "$jdk"
    check "and as empty as before" sudo rmdir "$jdk"
    check "graalvm-jdk: install --yes" "$ferro" brew install --cask --yes graalvm-jdk
    check "graalvm-jdk: it starts" "$jdk/Contents/Home/bin/java" -version
    check "graalvm-jdk: macOS finds it" grep -q "$jdk" <(/usr/libexec/java_home -V 2>&1)
    check "graalvm-jdk: Homebrew sees it" brew list --cask --versions graalvm-jdk
    check "graalvm-jdk: uninstall --yes" "$ferro" brew uninstall --cask --yes graalvm-jdk
    gone graalvm-jdk "$jdk"
    check "the directory of all of them stays" test -d /Library/Java/JavaVirtualMachines
}

# A Brewfile: what Homebrew writes, FERRO reads, and the contrary.
bundle() {
    part "A Brewfile"
    local file="$work/Brewfile" kind
    versions > "$work/before-bundle"
    check "Homebrew writes one" brew bundle dump --file="$file"
    # What other package managers installed (`npm "corepack"`) is not of Homebrew.
    sed -i '' -E '/^(tap|brew|cask|#) ?/!d' "$file"
    check "FERRO writes the same" diff <(sort "$file") <("$ferro" brew bundle dump --file=- | sort)
    for kind in --formula --cask --tap --all; do
        check "list $kind" diff <(brew bundle list --file="$file" $kind | sort) \
            <(FERRO_AS_BREW=1 "$ferro" brew bundle list --file="$file" $kind | sort)
    done
    check "FERRO finds all of it" "$ferro" brew bundle check --no-upgrade --file="$file"
    cp "$file" "$file.before"
    check "add" "$ferro" brew bundle add tree --file="$file"
    check "Homebrew reads it" grep -qx tree <(brew bundle list --file="$file")
    check "install" "$ferro" brew bundle --no-upgrade --file="$file"
    check "exec" "$ferro" brew bundle exec --check --file="$file" -- tree --version
    check "Homebrew adds one" brew bundle add sl --file="$file"
    check "remove both" "$ferro" brew bundle remove tree sl --file="$file"
    check "the file is as it was" diff "$file.before" "$file"
    # The names alone: a line of Homebrew has one, its titles have spaces.
    brew bundle cleanup --file="$file" < /dev/null 2> /dev/null |
        sed -n '/^Would uninstall/,/^Would untap\|^Run /p' | grep -v ' ' | sort > "$work/theirs"
    "$ferro" brew bundle cleanup --file="$file" | sed -n 's/^  //p' | sort > "$work/ours"
    check "the same would go" diff "$work/theirs" "$work/ours"
    check "tree is one of them" grep -qx tree "$work/ours"
    check "cleanup" "$ferro" brew bundle cleanup --force --file="$file"
    versions | cut -d ' ' -f 1 > "$work/after"
    check "nothing else went" diff <(cut -d ' ' -f 1 "$work/before-bundle" | grep -vxFf "$work/ours") "$work/after"
}

# The settings of Homebrew hold for FERRO: what they forbid, and where to download.
told() {
    part "What Homebrew was told"
    local file
    file="$(brew --prefix)/etc/homebrew/brew.env"
    mkdir -p "${file%/*}"
    [ ! -f "$file" ] || cp "$file" "$work/brew.env"
    brew uninstall sl hello > /dev/null 2>&1
    printf '%s\n' HOMEBREW_FORBIDDEN_FORMULAE=sl HOMEBREW_FORBIDDEN_LICENSES=GPL-3.0-or-later \
        HOMEBREW_FORBIDDEN_CASKS=font-hack HOMEBREW_FORBIDDEN_OWNER=validation > "$file"
    for name in sl hello font-hack; do
        check "Homebrew refuses $name" refused validation brew install "$name"
        check "FERRO refuses $name" refused "forbidden by validation" "$ferro" brew install --yes "$name"
    done
    check "it says why" grep "HOMEBREW_FORBIDDEN_FORMULAE=sl" <("$ferro" brew config)
    # Nobody answers there: the usual address does.
    echo HOMEBREW_BOTTLE_DOMAIN=https://127.0.0.1:9 > "$file"
    check "a mirror that does not answer" "$ferro" brew install sl
    check "Homebrew removes it" brew uninstall sl
    rm "$file"
    [ ! -f "$work/brew.env" ] || cp "$work/brew.env" "$file"
    # The aliases of the one are those of the other.
    check "Homebrew adds an alias" brew alias "theirs=!echo said"
    check "FERRO runs it" grep -x "said twice" <("$ferro" brew theirs twice)
    check "FERRO adds one" "$ferro" brew alias "ours=!echo said"
    check "Homebrew runs it" grep -x "said twice" <(brew ours twice)
    check "both tell the same" diff <(brew alias | sort) <("$ferro" brew alias | sort)
    check "FERRO removes theirs" "$ferro" brew unalias theirs
    check "Homebrew removes ours" brew unalias ours
    check "none is left" diff /dev/null <("$ferro" brew alias)
    words
}

# What else the two answer in the same way.
words() {
    local tool
    check "FERRO runs a command of a package" "$ferro" brew exec hello
    check "Homebrew runs it" brew exec hello
    check "FERRO says it is not wanted for itself" "$ferro" brew tab --no-installed-on-request hello
    check "Homebrew reads that" jq -e '.formulae[0].installed[0].installed_on_request == false' \
        <(brew info --json=v2 hello)
    check "Homebrew says that it is" brew tab --installed-on-request hello
    check "FERRO reads that" grep -x hello <("$ferro" brew leaves --installed-on-request)
    "$ferro" brew install python@3.13 > /dev/null 2>&1
    for tool in pyenv nodenv; do
        mkdir -p "$work/$tool-theirs" "$work/$tool-ours"
        check "Homebrew tells $tool" env "$(name_of "$tool")=$work/$tool-theirs" brew "$tool-sync"
        check "FERRO tells $tool" env "$(name_of "$tool")=$work/$tool-ours" "$ferro" brew "$tool-sync"
        check "$tool finds the same" diff <(links "$work/$tool-theirs") <(links "$work/$tool-ours")
    done
    check "pyenv has some" test -e "$work/pyenv-ours/versions/3.13.0/bin/python3"
    check "Homebrew removes hello" brew uninstall hello
}

name_of() { printf '%s_ROOT\n' "$(printf %s "$1" | tr '[:lower:]' '[:upper:]')"; }
links() { (cd "$1/versions" && for link in *; do echo "$link $(readlink "$link")"; done); }

services() {
    part "Services"
    # Redis, or on Intel one that Homebrew still compiles for it.
    local name=redis port=6379 ask='PING' answer=PONG
    $intel && name=beanstalkd port=11300 ask=stats answer=OK
    says() { printf '%s\r\n' "$ask" | nc -w 2 127.0.0.1 "$port" | grep -q "$answer"; }
    check "install $name" "$ferro" brew install $name
    check "start" "$ferro" brew services start $name
    sleep 3
    check "it answers" says
    running() { brew services info "$name"; brew services list | tee "$work/list"; grep -Eq "^$name +started" "$work/list"; }
    check "Homebrew sees it running" running
    check "restart" "$ferro" brew services restart $name
    sleep 3
    check "it answers again" says
    # It ends by accident: macOS starts it again, as its formula asks.
    check "it is killed" pkill -9 -f "$name"
    sleep 12
    check "it came back" says
    check "stop" "$ferro" brew services stop $name
    sleep 1
    check "it answers no longer" not says
    check "Homebrew starts what FERRO installed" brew services start $name
    sleep 3
    check "it answers Homebrew too" says
    check "FERRO stops what Homebrew started" "$ferro" brew services stop $name
    # For now alone: nothing is left that would start it at login.
    local agents="$HOME/Library/LaunchAgents"
    check "run" "$ferro" brew services run $name
    sleep 3
    check "it answers, run for now" says
    check "nothing starts it at login" not ls "$agents/sh.brew.$name.plist"
    check "info" grep -q "not started" <("$ferro" brew services info $name)
    check "stop it" "$ferro" brew services stop $name
    check "start it again" "$ferro" brew services start $name
    sleep 3
    check "kill" "$ferro" brew services kill $name
    sleep 1
    check "it answers no longer, for now" not says
    check "it is still started at login" test -f "$agents/sh.brew.$name.plist"
    check "run what is started at login" "$ferro" brew services run $name
    sleep 3
    check "it answers once more" says
    check "stop all" "$ferro" brew services stop --all
    check "nothing is left" not ls "$agents/sh.brew.$name.plist"
    check "uninstall" "$ferro" brew uninstall $name
}

retire() {
    part "Homebrew put aside, then back"
    versions > "$work/theirs"
    check "retire" "$ferro" brew retire --yes
    check "brew is FERRO" grep -qi ferro <("$prefix/bin/brew" --version)
    check "the packages are still there" "$prefix/bin/brew" list --versions
    check "brew install still works" "$prefix/bin/brew" install tree
    check "and uninstall" "$prefix/bin/brew" uninstall tree
    # The bash of macOS, which is 3.2, and its zsh.
    # What Ansible, Salt and topgrade look for, once nothing is left to do.
    "$prefix/bin/brew" update > /dev/null
    check "nothing new is said as Homebrew does" grep -qx "Already up-to-date." <("$prefix/bin/brew" update)
    check "and a package that stays" diff /dev/null <("$prefix/bin/brew" upgrade jq)
    check "a source that is not here" test ! -e "$("$prefix/bin/brew" --repository buo/cask-upgrade)"
    check "the others are told" jq -e 'type == "array"' <("$prefix/bin/brew" tap-info --json=v1 --installed)
    typed() {
        PATH="$prefix/bin:/usr/bin:/bin" /bin/bash -c '. "$1/etc/bash_completion.d/brew"
            COMP_LINE="$2" COMP_POINT=${#2}; _brew; echo "${COMPREPLY[*]}"' - "$prefix" "$1"
    }
    check "Tab completes a command" grep -qx uninstall <(typed "brew uninst")
    check "and a package" grep -qw ripgrep <(typed "brew install ripgr")
    check "and one with a version" grep -qw 3.13 <(typed "brew install python@3.1")
    check "zsh has it" grep -qx _brew <(FPATH="$prefix/share/zsh/site-functions:$(/bin/zsh -fc 'echo $FPATH')" \
        /bin/zsh -fc 'autoload -Uz compinit; compinit -u -D; echo $_comps[brew]')
    check "restore" "$ferro" brew restore
    check "Homebrew's own completion is back" grep -q __brewcomp \
        "$prefix/etc/bash_completion.d/brew"
    check "brew is Homebrew" grep -q '^Homebrew [0-9]' <(brew --version)
    check "with the same packages" diff "$work/theirs" <(versions)
    check "in order for itself" git -C "$(brew --repository)" status --porcelain
}

# A mirror on a disk everybody can read, then a FERRO that knows nothing and has no network.
mirror() {
    part "A mirror, on an exFAT disk"
    local disk=/Volumes/FERROMIRROR all="helm homebrew/tree homebrew/hiddenbar homebrew/font-hack"
    check "an exFAT disk" hdiutil create -size 400m -fs ExFAT -volname FERROMIRROR "$work/mirror.dmg"
    check "it is mounted" hdiutil attach -nobrowse "$work/mirror.dmg"
    # macOS writes files of its own there (.fseventsd, ._name).
    check "it is exFAT" grep -q "$disk (exfat" <(mount)
    check "create" "$ferro" mirror create "$disk/mirror" $all --yes
    check "show" "$ferro" mirror show "$disk/mirror"
    check "every file of it is good" "$ferro" mirror verify "$disk/mirror"
    check "update has nothing to do" "$ferro" mirror update "$disk/mirror" --yes
    check "the disk goes and comes back" hdiutil detach "$disk"
    check "read only" hdiutil attach -nobrowse -readonly "$work/mirror.dmg"
    alone() {
        FERRO_HOME="$work/second" sandbox-exec -p \
            '(version 1)(allow default)(deny network-outbound (remote ip))' "$@"
    }
    check "the network answers" curl -sS -m 20 -o /dev/null https://formulae.brew.sh/api/
    check "nothing answers without the mirror" not alone curl -sS -m 20 https://formulae.brew.sh/api/
    "$ferro" brew uninstall tree > /dev/null 2>&1
    check "it is asked" alone "$ferro" config set download.mirror "$disk/mirror"
    check "it alone" alone "$ferro" config set download.mirror_only true
    check "update" alone "$ferro" update
    check "install a package of FERRO" alone "$ferro" install helm
    check "it runs" "$work/second/bin/helm" version
    check "install a package of Homebrew" alone "$ferro" brew install tree
    check "it runs too" "$prefix/bin/tree" --version
    check "Homebrew sees it" brew list --versions tree
    check "install an application" alone "$ferro" brew install --cask hiddenbar font-hack
    application hiddenbar "/Applications/Hidden Bar.app"
    check "the font is there" test -f "$HOME/Library/Fonts/Hack-Regular.ttf"
    check "what is not in it is refused" refused "download.mirror_only" alone "$ferro" brew install cowsay
    check "uninstall" alone "$ferro" brew uninstall --cask hiddenbar font-hack
    check "and the package" alone "$ferro" brew uninstall tree
    check "the disk goes" hdiutil detach "$disk"
}

# Starts what a package is for: with its libraries, not only the file.
starts() {
    local opt="$prefix/opt/$1"
    case $1 in
        git) "$opt/bin/git" init -q "$work/repository" ;;
        ffmpeg) "$opt/bin/ffmpeg" -v error -y -f lavfi -i testsrc=duration=1 "$work/video.mp4" ;;
        imagemagick) "$opt/bin/magick" -size 8x8 xc:red "$work/last.png" ;;
        gnupg) "$opt/bin/gpg" --homedir "$work" --version ;;
        vim) "$opt/bin/vim" -es -u NONE -c 'quitall' ;;
        wget) "$opt/bin/wget" -qO "$work/page" https://formulae.brew.sh/ ;;
        python@3.14) "$opt/bin/python3.14" -c 'import ssl, sqlite3, lzma, ctypes' ;;
        node@24) "$opt/bin/node" -e 'require("crypto").randomBytes(8)' ;;
        graphviz) echo 'digraph { a -> b }' | "$opt/bin/dot" -Tsvg ;;
        tesseract) "$opt/bin/tesseract" --list-langs ;;
        awscli) "$opt/bin/aws" --version ;;
        postgresql@18) "$opt/bin/postgres" --version ;;
        *) echo "nobody said how to start $1"; return 1 ;;
    esac
}

# What Homebrew last compiled for Intel Macs: refused, then taken by who asks.
# Every library is there, says Homebrew. It also compares with the formula of today, which
# has gone on without these Macs (openssl@4 when these need openssl@3): that is not a fault.
whole() {
    brew linkage --test "$1" > "$work/linkage" 2>&1 && return
    cat "$work/linkage"
    grep -q . "$work/linkage" || return 1
    ! grep -v '^ ' "$work/linkage" | grep -Evq '^(Undeclared|Indirect) dependencies with linkage:$'
}

last() {
    $intel || return 0
    part "What Homebrew last compiled for Intel Macs"
    local name one=git list=()
    # Those that Homebrew has here already are not ours to try.
    for name in git ffmpeg imagemagick gnupg vim wget python@3.14 node@24 graphviz tesseract \
        awscli postgresql@18; do
        brew list --versions "$name" > /dev/null 2>&1 || list+=("$name")
    done
    echo "${#list[@]} packages: ${list[*]}"
    versions > "$work/before"
    check "refused without the option" refused "for Intel Macs" "$ferro" brew install "${list[@]}" --yes
    # FERRO has Python and Node.js itself, and says that instead.
    for name in "${list[@]}"; do
        case $name in python@* | node@*) ;; *) one=$name ;; esac
    done
    check "one alone too, and how to ask" refused "--last-intel $one" "$ferro" brew install "$one" --yes
    check "refused when nobody accepts" refused "is to be accepted" "$ferro" brew install --last-intel "${list[@]}"
    check "it says of what day they are" grep "2026-08-27" "$work/refused"
    check "nothing was installed" diff "$work/before" <(versions)
    check "installed once accepted" "$ferro" brew install --last-intel "${list[@]}" --yes
    # What came with them too.
    versions | cut -d ' ' -f 1 > "$work/names"
    cut -d ' ' -f 1 "$work/before" | comm -13 - "$work/names" > "$work/came"
    # What reads its input would take the names that are left, and nothing would say so.
    while IFS= read -r name; do
        check "$name: no library is missing (brew linkage)" whole "$name" < /dev/null
        check "$name: signatures" signed "$prefix/opt/$name" < /dev/null
    done < "$work/came"
    for name in "${list[@]}"; do
        check "$name: Homebrew sees it" brew list --versions "$name"
        check "$name starts" starts "$name"
    done
    check "nothing is missing, says Homebrew" brew missing
    check "verify" "$ferro" verify
    check "outdated" "$ferro" brew outdated
    cp "$work/out" "$work/said"
    check "it says what they are" grep "last ones Homebrew compiled for Intel Macs" "$work/said"
    versions > "$work/with"
    "$ferro" brew upgrade "${list[@]}" > /dev/null 2>&1
    for name in "${list[@]}"; do
        check "$name stays" diff <(grep "^$name " "$work/with") <(versions | grep "^$name ")
    done
    # It fails when there are some, which is not for this script to say.
    "$ferro" audit --vulnerabilities 2>&1 | tail -n 12 | sed 's/^/        /'
    check "Homebrew removes one" brew uninstall "${list[0]}"
    check "FERRO the others" "$ferro" brew uninstall "${list[@]:1}"
}

[ $# -gt 0 ] || set -- survey packages upgrade own last mirror casks installers bundle told services retire
for name in "$@"; do
    case $name in
        survey | packages | upgrade | own | last | mirror | casks | installers | bundle | told | services | retire) $name ;;
        *) echo "unknown part: $name" >&2; exit 2 ;;
    esac
done
echo
echo "$passed checks passed, ${#failed[@]} failed"
[ ${#failed[@]} -eq 0 ] || { printf '  %s\n' "${failed[@]}"; exit 1; }
