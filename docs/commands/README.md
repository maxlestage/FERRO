# Commands

FERRO 0.14 installs, verifies, records, upgrades, removes and rolls back packages,
precompiled or built from source, from the official registry and from the registries
you add, signed or not.

```sh
ferro install ripgrep fd      # install packages
ferro uninstall fd            # remove one
ferro install wget            # one of Homebrew, with all it needs (see Homebrew)
ferro brew status             # the Homebrew of this machine, and how to take over from it
ferro list                    # what is installed
ferro list --released         # the day of release of what you asked for, the oldest first
ferro info jq                 # what is known about a package
ferro search grep             # find packages
ferro outdated                # what has a newer version
ferro upgrade                 # upgrade everything (pinned packages excepted)
ferro pin ripgrep             # hold a package at its version
ferro autoremove              # remove dependencies nothing needs
ferro cleanup                 # remove leftovers and unused cached files
ferro cache info              # the cache of downloaded artifacts
ferro tap add community https://example.org/registry.git   # add a registry
ferro tap add community https://example.org/registry.git --key ed25519:…   # a signed one
ferro update                  # refresh the official catalog and the registries
ferro bundle export           # write the environment to Ferrofile.toml
ferro bundle import           # reproduce it, elsewhere
ferro mirror create /media/disk/mirror  # a copy of what is installed, to install it without the servers it comes from
ferro profile create research  # an isolated environment: its own packages, settings, registries, services
ferro profile switch research  # use it from now on (`ferro --profile research …` for one command)
ferro profile save work       # save the environment under a name, then `profile use work`
ferro policy apply team.toml  # the rules of this environment: registries, packages, versions…
ferro policy show             # … and those of the whole machine (/etc/ferro/policy.toml)
ferro policy follow company   # … and those that a signed registry carries
ferro use go@1.26             # this directory uses go 1.26 (written to its ferro.toml)
ferro use --global go@1.27    # … and every other directory 1.27
ferro current                 # the versions this directory uses
ferro exec -- go build        # run a command with them (`ferro x`)
eval "$(ferro activate zsh)"  # once, in ~/.zshrc: the commands follow the directory
ferro history                 # what was done
ferro rollback                # undo the last operation
ferro rollback git            # … the last operation of git
ferro rollback --all          # … every operation of the last command
ferro snapshot create         # the whole environment, written down; `snapshot restore` brings it back
ferro clean --dry-run         # what can go, and the space it holds
ferro doctor                  # is the installation, and what is around it, healthy?
ferro doctor --fix            # … and apply the corrections FERRO proposes
ferro doctor --report         # … or write what someone who helps needs to know
ferro why openssl             # why it is installed, what needs it, what its removal breaks
ferro graph                   # all that is installed, what needs what, what stands out
ferro graph --upgrade         # what the upgrades change for the packages that use them
ferro install git --explain   # what would happen, step by step and why; nothing is done
ferro audit                   # are the installed files those FERRO installed?
ferro audit --deep            # … and those of the artifact of their registry?
ferro audit --vulnerabilities # the known vulnerabilities of what is installed (asks osv.dev)
ferro verify                  # the report: what was expected, what was found
ferro sbom -o x.spdx.json     # what is installed, for a customer, an auditor, a scanner
ferro reproduce tree          # built twice from source: the same files? and those installed?
ferro quarantine tool         # keep a package that changed from running
ferro config list             # the settings
ferro services start web      # run a package in the background
ferro ui                      # the interactive interface
ferro desktop                 # the same in a window: installs FERRO Desktop, and opens it
ferro formula new tool        # write a formula to fill in
ferro completions zsh         # completion of the shell
ferro version                 # also `ferro --version`, `ferro -V`
```

Options accepted by every command:

| Option | Effect |
|---|---|
| `--json` | Print the result as JSON (errors too, on standard error) |
| `-q`, `--quiet` | Only the result and the errors |
| `-v`, `--verbose` | What FERRO does, step by step |
| `--profile <name>` | Run in that isolated profile (`default`: the default environment), without switching to it |
| `--explain` | `install`, `upgrade` and `uninstall` only: what would happen, step by step and why, and nothing is done (see [`--explain`](#--explain)) |

Exit codes: `0` success, `1` failure, `2` wrong usage. It is also `1` when a package of
Homebrew is there and a step that comes after its installation failed. An installation that
[Ctrl+C stopped](#ctrlc-during-an-installation) ends by the signal, which shells show as
`130`.

## `ferro install [package]...`

Without any package, `ferro install` installs the versions the directory asks for:
those of its `ferro.toml` and of the ones above it (see
[versions per directory](#versions-per-directory)).

A package is a name (`ripgrep`), a name and a version (`node@22` is any 22.x.y,
`jq@1.7` any 1.7.x; `tool@1.2.3+4`, with its build, is that one and no other), a name in a registry (`community/git`), or the path of a
formula file (`./tool.toml`). A name FERRO's own registries do not have is looked for in
the catalog of Homebrew; `homebrew/<name>` always means that one (see
[the packages of Homebrew](../homebrew/README.md)). `python@3.14` is the package of that line,
`python3.14`, when FERRO has it; the commands about what is installed (`upgrade`, `uninstall`,
`verify`, `why`, `pin`, `rollback`…) understand it too. The package of Homebrew of this very name is
meant first when it is installed. Four commands do not choose: `uninstall`, `rollback`, `why` and
`quarantine` refuse `python@3.14`, and give both names, when Homebrew's is installed or is in the
history, or when `python` is itself at this version. So the same command, given twice, never removes
a second package. `official/python@3.14` is always `python3.14`. A directory (`ferro use`, `ferro exec`) asks for `python3.14` by
its name: its commands are not those of `python`.

| Option | Effect |
|---|---|
| `--dry-run` | Show what would be installed, change nothing |
| `--force` | Install again what is installed; replace files FERRO does not know in `bin/` (they are kept in `~/.ferro/recovered`, and it says where) |
| `--no-dependencies` | Install without the dependencies; the missing ones are reported, never silent |
| `--build-from-source` | Build the packages named from source, even when there is a binary for this platform |
| `-y`, `--yes` | Accept the builds from source without being asked |
| `--last-intel` | On an Intel Mac, also take from Homebrew what it no longer compiles for these Macs, at the last version it compiled, which [nothing corrects any more](../homebrew/README.md#intel-macs). Asked again before anything changes, unless `--yes` |
| `--side-by-side` | Install the versions named (`tool@1.2.0`) beside the active ones (see [versions side by side](#versions-side-by-side)) |

Everything is decided before anything is downloaded. The resolver chooses a version
of each package so that every requirement holds: the version asked for, the
[requirements of the formulas](../formulas/README.md#dependencies) being installed,
and those of the packages already installed. It keeps an installed version that is
good enough, replaces one that is too old, and takes older versions when the newest
do not fit. Dependencies are installed first, each once.

A package that is there as a dependency counts as asked for once you name it (`ferro
install lib`, `ferro use --global lib@2`), also when it is already installed: FERRO says so
(`now_asked` in the JSON), and `ferro autoremove` leaves it from then on. An upgrade, `ferro
doctor --fix` and the `ferro.toml` of a project do not change that.

An unknown package, a platform without a binary, a circle of dependencies, or
requirements that cannot all hold stop the command before any change. A conflict
says who needs what:

```console
$ ferro install old new
error: no version of shared satisfies every requirement:
  - old 1.0.0 needs <2
  - new 1.0.0 needs >=2
  available: 2.0.0, 1.0.0
```

With `--force`, a pinned package is installed again at its pinned version; asking for
another version of it is a conflict. A package of Homebrew is put back at the version it has,
[also when Homebrew's catalog has moved on](../homebrew/README.md#when-the-catalog-has-moved-on).

Each package is then installed as one transaction: downloaded (or taken from the
cache), verified against the SHA-256 of its formula, extracted into a staging
directory, checked, moved into place and linked into `~/.ferro/bin`. If a step
fails, what was done is undone and the previous version, if any, is put back.

When several packages are installed, they are first prepared `download.parallel` at a
time (4 by default): the missing artifacts downloaded and verified into the cache, and
the precompiled packages extracted and digested, each in a directory of its own. The
transactions then only move, link and record them, one after the other, in the order of
the plan. What fails while preparing is done again by the transaction of its package,
which reports the error; what was prepared for a transaction that does not take place
is removed. `ferro -v` shows the time of each step.

On a terminal, one line says where the downloads that run together are (`openssl@3 27%,
sqlite 90%`). Written to a file, the output has no such line.

### Ctrl+C during an installation

The first Ctrl+C asks `ferro install` and `ferro upgrade` to stop, for the packages of
Homebrew and its applications too, as with `ferro brew install`, `upgrade`, `reinstall`
and `bundle`:

```console
$ ferro install one two slow four
Installing one...
Installing two...
Building slow from source...
^C
Stopping after this package. Press Ctrl+C again to stop at once.
Stopped, as asked.
  done:     one 1.0.0, two 1.0.0
  not done: slow 1.0.0, four 1.0.0
```

- A download stops at once. What was received is kept, and the same command goes on from
  there.
- A package that is being put in place is finished; the next one is not begun. What is
  in place stays. `ferro rollback --all` undoes it for the packages of FERRO's registries;
  those of Homebrew are not in its history: `ferro switch <package> <version>` goes back to
  the version before, and `ferro uninstall` removes them.
- A build ends, since the terminal sends Ctrl+C to it too: its package is not installed.
- FERRO then ends by the signal, as what Ctrl+C ends does: shells show `130`, and a
  script does not go on with its next command. So it does when the package in hand was the
  last one and everything is done. The first program of a container, which no signal ends,
  exits with 130.
- What a `Brewfile` wants done afterwards (its services, its `postinstall:` commands) is not
  done either, and is told under `not done`. The next `ferro brew bundle` sees to the
  services, but not to the commands of the packages that are there: they are left to you.
- With `--json`, standard error has one object: `error`, `causes`, `done` and `not_done`.

The second Ctrl+C ends FERRO at once, as any Ctrl+C does during its other commands, or
while it asks a question. What was not finished is [put right](../architecture/README.md#an-installation)
by the next command.

### Builds from source

A package without a binary for your platform, but with a
[`[source]` and a `[build]`](../formulas/README.md#builds-from-source), is built from
source. The plan marks it `built from source`, and before anything runs FERRO shows
the commands of each build and asks:

```console
$ ferro install tool
  tool 1.4.0 (community), built from source
note: these packages are built from source. Their build runs these commands, isolated with bubblewrap 0.9.0: no network (but to fetch Cargo dependencies), writes only in its build directory, reads only the system and its toolchains (nothing of your home directory):
  tool 1.4.0:
    $ cargo fetch
    $ cargo build --release --offline --jobs 8
Build from source? [y/N]
```

Builds are isolated: with [bubblewrap](https://github.com/containers/bubblewrap) on
Linux (install the `bubblewrap` package), with `sandbox-exec` on macOS. An isolated
build has no network and writes only in directories of its own, thrown away with it
(sources, temporary files, Cargo cache, home); Cargo dependencies are fetched first (`cargo fetch`, the
only step with network, still unable to write elsewhere), then the build runs
offline. It reads only the programs and libraries of the system, its toolchains
(`~/.cargo`, `~/.rustup`, the directories of your `PATH`, certificate files) and
FERRO's packages: nothing else of your home directory or of the machine, Cargo
credentials hidden even there, your settings of Cargo given as
[a copy without them](../formulas/README.md#cargo) (see [Security](../security/README.md)); the build log
lists what it could read. A build that needs something else, an SDK in an unusual
place, gets it with `ferro config set build.readable /path/one:/path/two`.
`build.sandbox` chooses:

| `build.sandbox` | Builds |
|---|---|
| `required` (default) | Isolated, or nothing is built: where the system cannot isolate (Linux without bubblewrap), the error says how to install it or to accept builds without it |
| `auto` | Isolated when the system can; otherwise run with your rights, and said so (`warning: … with your rights, without a sandbox`) |
| `off` | Never isolated |

`ferro doctor` tells which applies on this machine.

Without an answer (no terminal, `--json`), nothing is built and the command fails:
add `--yes` once you have read the commands. `--dry-run` shows them and changes
nothing. Builds can be turned off entirely with `ferro config set build.enabled
false`. The sources are verified like any artifact; the output of the build is kept in
`~/.ferro/logs/build-<name>-<version>.log`.

## `ferro uninstall <package>...`

`ferro remove` and `ferro rm` are the same command.

Removes the links, the files and the record of a package. A package that others need
is kept, unless `--force`. A file you put in `bin/` under the name of a command is
yours: FERRO leaves it. `ferro uninstall tool@1.2.0` removes a version kept side by
side; a package with kept versions is uninstalled once they are gone (or after
`ferro switch`).

`--dry-run` (`-n`) shows what would go, with the versions, and what removing an application
runs; it is refused where the removal would be, and changes nothing. `ferro brew uninstall`
has it too. `--json` gives it in `plan` (those of Homebrew under `homebrew`).

What removing an application of Homebrew runs (a program of its vendor, commands of the
administrator) is shown before anything is removed, and accepted once: `--yes` accepts it
without asking. With nobody to ask, see [what is refused, and what is left to
type](../homebrew/README.md#applications-and-fonts).

## `ferro list`

`ferro ls` is the same command.

One name per line. `--versions` adds the versions, `--dependencies` what each package
needs and which ones were installed as dependencies. What was
[withdrawn](#withdrawn-versions) is told on standard error.

`--released` gives the day each installed version was published, of the packages you asked for by
name, the oldest first; `--dependencies` adds the others.

```
2022-04-26    mkcert 1.4.4
2026-12-08    go 1.27.5 (the day of its file)
not known     tool 1.8.1
```

The day is the one that the registry of the package knows of [its
project](#what-the-projects-say-of-themselves), as in the row `Last release` of `info`; nobody is
asked. It is `not known`:

- for another version than the latest of the project, or one that the registry no longer has, or now
  gives as another file;
- when the registry does not say what the projects of its packages answered;
- for a package installed from a formula file.

The packages and applications of Homebrew are left out, and counted: it publishes no day of
release. The day that the files of its packages carry is not a safe one: it is that of the source,
before the corrections added to it, and some tools write the same one in everything they pack. A
day says when, not whether a project is looked after: a finished tool has no reason to change. FERRO
calls nothing old, and no other command uses that day.

With `--json`, each package has `name`, `version`, `source` (its registry, or `file`),
`released` and `by` (`release`, or `file` when the day is that of its file); both are `null` when the
day is not known. A [withdrawn](#withdrawn-versions) version has `withdrawn` and `remedy` too, as with
`ferro list --json`.

## `ferro info <package>`

The description, license, registry, platforms, dependencies, commands, the artifact
for this machine with its SHA-256, and whether it is installed. For an installed
package, its provenance: the registry, whether it was signed (and with which key),
precompiled or built from source. The versions of it that its registry
[withdrew](#withdrawn-versions) are listed, with the reason. For Homebrew's, the row
`State` says that it is [on its way out](#when-a-package-is-on-its-way-out).

When the registry of a package [asked its project](#what-the-projects-say-of-themselves), the row
`Last release` gives the latest one, and when it was published:

```
Last release:  1.4.4 on 2022-04-26, the latest of github.com/FiloSottile/mkcert on 2026-12-28
Last release:  1.27.5 on 2026-12-08 (the day of its file), the latest of go.dev on 2026-12-28
```

The last day is the one the project was asked: it may have published another version since. When
the newest version of the registry is another one, the row ends with it (`; the registry has
1.4.3`). Of Node.js, only the versions with long-term support are followed, as `ferro formula bump`
does, and the row says it: `the latest with long-term support of nodejs.org`. An old release is no
fault: a finished tool has no reason to change. `info` asks nobody,
and there is no such row when the registry does not know. In JSON, `release` holds `version`,
`on`, `by` (`release`, or `file` when the day is that of its file), `from` and `checked`; it is
left out when it is not known.

Of a package that Homebrew installed from another tap, `info` says what its receipt does, and
where it comes from (`tap` in JSON); `ferro info homebrew/<name>` describes the one that has
the same name in Homebrew's own catalog
([what comes from another source](../homebrew/README.md#what-comes-from-another-source)).

## `ferro search [query]`

Searches every registry: the name first (exact, then starting with the query, then
containing it), then the categories, then the descriptions. Without a query, every
package is listed. `--category <name>` keeps the packages of a category. Installed
packages are marked, and those Homebrew deprecates too. One that it disabled is not among
the results; when it has exactly the name looked for,
[the reason is given](#when-a-package-is-on-its-way-out).

## `ferro outdated`

The installed packages that have a newer version in their registry: installed and
available versions, `(major)` when the major version changes, and the pin when there
is one. Packages installed from a formula file are not compared.

An installed version that its registry [withdrew](#withdrawn-versions) is listed too, with
the reason and the command to run, even when there is no newer one it can go to: `available` is then
`null` with `--json`, and `withdrawn` and `remedy` tell the rest.

What is [on its way out](#when-a-package-is-on-its-way-out) of Homebrew comes last, with the
reason and what needs it.

The packages and the applications that Homebrew installed from another tap than its own are
listed with that tap when [it has a newer version](../homebrew/README.md#newer-versions-in-another-tap),
which `ferro upgrade` installs. Those whose version cannot be known, and what was
installed from a file or from a development version, are named as not compared, with the reason.
In JSON, their rows have `compared`, `because` and, when there is one, `tap`: `compared` is
`true` for a newer version; it is `false`, and
`available` is `null`, for what is not compared. When a tap does not answer and what was read of
it before is used, `read_on` is the day it was read. In `ferro brew outdated --json=v2`, a newer
version is with the others, under the full name of the package (`acme/tools/app`), and what is
not compared is apart, in `not_compared`, which is there only when there is some.

## `ferro upgrade [package]...`

Upgrades the packages named, or every installed package (also `--all`), to the
newest versions every requirement allows: a package that another one needs in an
older version stays there. New dependencies of the new versions are installed first,
and dependencies they need newer are upgraded with them. A pinned package is left
alone, and said so. Each upgrade is a transaction like an installation: if it fails,
the previous version is put back. [Ctrl+C](#ctrlc-during-an-installation) stops it between
two packages. Unlike `install --force`, an upgrade never
replaces a file in `bin/` that FERRO does not know. `--dry-run` shows the plan.
New versions built from source are shown and accepted as with `install` (`--yes`).
When an installed version was [withdrawn](#withdrawn-versions) and there is none after it,
or something installed keeps it out, `upgrade` says so and what to run, and does not go down
by itself. A new version that needs a withdrawn package, or a version of one that was
withdrawn, is left out, and said: the rest is
upgraded.
Without a name, `upgrade` does the same with a new version that the
[policy](#ferro-policy-show--test---file-f--apply-file---force--clear) refuses, and with the
packages that would need it: each stays as it is, with the reason (`notes` in the JSON), and
the rest is upgraded, with the exit code `0`. `ferro upgrade <package>` is refused.
An upgrade does not take away a version a directory still asks for in its
`ferro.toml`: the new version becomes the active one, and the one it would have
replaced stays beside it (see [versions per directory](#versions-per-directory)).
If a version of the same number is beside already, it becomes the active one only when it is
the one announced: the same registry, the same digest, built from source or not in the same
way, and allowed by the [policy](#ferro-policy-show--test---file-f--apply-file---force--clear)
today. Otherwise the upgrade, or the installation that needs it, is refused before anything
changes, with the reason and the command that removes it (`ferro uninstall go@1.26.3`).
Like every change of versions kept side by side, such an upgrade is left out by
`ferro rollback`: `ferro switch <package> <version>` goes back.
An upgrade changes versions only: a package installed as a dependency remains one. A
package whose registry gives nothing of it any more is named, with what can be done
([why](#a-package-stays-with-its-registry)); `ferro outdated`, `ferro doctor` and
`ferro info` name it too. In their JSON, a package is `withdrawn` or `unfollowed`, never
both; in that of `outdated`, such a package is a row whose `available` is `null`. Those that
get nothing newer from Homebrew any more are [named too](#when-a-package-is-on-its-way-out).

## `ferro pin <package>`, `ferro unpin <package>`, `ferro pins`

`pin` holds an installed package at its version: `upgrade` leaves it alone, and
`install --force` refuses another version. `ferro pin node@22` holds
`node22`, the package of that line, when it is installed; otherwise it holds `node`, and checks that
the installed version is a 22.x.y. `unpin` releases it; `pins` lists them. Uninstalling a
package releases its pin.

An application is held in the same way (`ferro pin visual-studio-code`, or `ferro brew pin
--cask`), for Homebrew too, and what Homebrew holds, FERRO does. It has to be released before it
is uninstalled. One that updates itself may still do so: FERRO says it.

## `ferro autoremove`

Removes the packages that were installed as dependencies and that no installed
package needs any more, including dependencies of dependencies. Packages you asked
for stay. So do pinned ones, those with versions kept side by side and what these
versions need: a dependency nothing needs any more that stays is said, with the reason
(`left` with `--json`). One that cannot be removed does not stop the others: it is said
too, and the exit code is `1`. `--dry-run` shows the list.

## `ferro clean [--dry-run] [--deep] [--yes]`

Everything that can go, counted first, then removed after one confirmation (`--yes`
does not ask; `--dry-run` only counts):

| What | Without `--deep` | With `--deep` |
|---|---|---|
| Leftovers of interrupted operations, unfinished downloads | ✓ | ✓ |
| Cached artifacts | those nothing needs (neither an installed package nor a recent rollback) | all of them (downloaded again when needed) |
| Dependencies nothing needs any more (`autoremove`) | ✓ | ✓ |
| Snapshots beyond the `snapshots.keep` most recent | ✓ | ✓ |
| Crates kept for the next builds, logs of builds and of `ferro reproduce` | | ✓ |

Packages you asked for, versions kept side by side and files FERRO did not create are
never touched. A dependency that stays is said with the reason, as `autoremove` does.
`--json` gives the plan and the space freed.

## `ferro policy show | test [--file f] | apply <file> [--force] | clear`

The rules of the environment in use (`~/.ferro`, an isolated profile, or a team that
hands the same file around), in its `policy.toml`, and those of the whole machine, in
`/etc/ferro/policy.toml`. Those of a company can also come from [a signed registry](#ferro-policy-follow-registry---yes--unfollow---yes).
For a school or a company, begin with [policies](../policies/README.md).
They are checked before anything is installed, upgraded, restored, rolled back, built or [made the active
version](#versions-side-by-side), before a registry is added, and before a service is
started; and again by `ferro audit`, `ferro doctor` and `ferro policy test`. They hold for
the packages of Homebrew too, whose registry is `homebrew`:

```toml
contact = "it@acme.example"      # whom to ask: said with each refusal

[security]
require_signed_registry = true   # nothing from an unsigned registry or a formula file
require_attestation = false      # true: a verified build attestation for every artifact, Homebrew's too
require_checksum = true          # FERRO's own artifacts, always checked: false is refused
require_vendor_checksum = false  # true: no application of Homebrew without a digest

[registries]
allow = ["official", "company"]  # empty: any; deny = […] works too

[packages]
allow = ["git", "ripgrep", "lib*", "homebrew/ffmpeg", "company/*"]
allow_needed = true              # what these need comes with them
deny = ["example-malicious-package"]

[versions]
allow_prerelease = false
allow_last_intel = false         # not what Homebrew last compiled for Intel Macs, with --last-intel
deny = ["openssl <3", "node@21"] # what each means: see below

[platforms]
arch = ["aarch64"]               # this machine must be one of them
os = ["macos"]

[builds]
allow = false

[services]
allow = true
hardening = "full"               # services cannot start with less
```

`allow_last_intel` is `true` when it is not written. [What Homebrew last compiled for Intel
Macs](../homebrew/README.md#intel-macs) is not in a catalog that Homebrew signed: `require_signed_registry`
refuses it as well. A FERRO that does not know this rule refuses the whole policy, as for any rule it does
not know.

**The policy of the machine**, `/etc/ferro/policy.toml`, holds for every account, every profile and
every `FERRO_HOME`, in addition to that of the environment. The same rules can be in both. Each is
asked, that of the machine first, and the first refusal wins: neither can loosen the other. In the
same way, the attestations, the signed registries, the hardening of services and the builds are as
the strictest of them says. `allow_needed` is that of each policy by itself: what one lets in
because something needs it is refused by the other, unless this one allows it too. Two lists
`allow` that have nothing in common allow nothing, and `show` and `apply` say so.

Who has root puts the file there. `apply` and `clear` change the policy of the environment alone,
and say that the other one stays. FERRO always reads this file, and no other: neither the
environment nor a setting changes that. `--file` is judged alone.

`show` prints the policies in force: that of the machine first, then the one that is followed.
`show --json` gives that of the
environment (`file`, `exists`, `policy`) and that of the machine in `machine` (`file`, `policy`, and
`problem` when its file cannot be used), `null` when there is none. Since 0.54, `followed` has the one
that is followed (`name`, `source`, `keys`, `version`, `signed_at`, `expires`, `expired`, `looked_at` in
seconds since 1970, `policy`), or `null`; `apply --json` and `clear --json` have its name there.

`test` checks the policies in force (or `--file` alone) and lists all that is here and breaks it (exit
code `1`): the packages of FERRO's registries, even those that FERRO 0.3 or older installed;
the packages of Homebrew, whoever installed them, and its applications; the versions kept
beside the one in use; and the services that were started. What nobody can judge is listed apart,
with the reason, and does not change the exit code: an application whose version is no longer in
the catalog of Homebrew when `require_vendor_checksum` is asked, or a version of a package of
Homebrew whose receipt cannot be read when a rule is about where it comes from or how it was
made (`ferro switch` does not make that one the version in use). `test --json` is the report to
keep: `violations` (of each, `policy` is the file of the policy that it breaks; what breaks both is
there twice), `not_judged`, the `policies` in
force (the file each comes `from`, or the name of the registry for the one that is followed; that of
the machine first, with its `problem` when a kept copy
holds in its place; none without a policy) and the version of `ferro`. `apply`
checks the file in the same way and refuses it while something breaks it, unless `--force`
(what is there stays, and is reported). `ferro doctor` says it too; `ferro audit` is about
FERRO's packages, and its text ends with the packages of Homebrew that break the policy (its
`--json` does not have them: `policy test --json` does).
`clear` removes the rules of the environment. A refusal always says which rule refused, the
file it is in, and the `contact` of that policy if it has one, without anything that a terminal
obeys. The file is kept as it was written, comments included: they are the place for
the reason of a rule. When `policy.toml` is a link, `apply` writes the file it leads to, and
`clear` removes the link alone. Both commands leave a line in `ferro history`.

**How a package is named**: by its name, or by its registry and its name (`homebrew/ffmpeg`,
`company/tool`). A `*` at the end is for all that starts so: `lib*`, `company/*`. Denied, a
name is also that of its versions in Homebrew: `node` denies `node@22`, but not `node-build`.
Allowed, it is only itself. `deny` wins over `allow`, and an empty `allow` allows any package.
Homebrew has packages and applications, sometimes of the same name: `homebrew/core/docker` is
the package alone, `homebrew/cask/docker` the application alone, and `homebrew/docker` both.
In the same way, `deny = ["homebrew/cask/*"]` refuses all the applications, and nothing else. A
package that Homebrew renamed is known by its former names too, in `[packages]` and in
`[versions]`: a rule written before still covers it, unless another package has that name now.
An alias (`kubectl` for `kubernetes-cli`) is not a name for a rule.

A name that nothing can have (`openssl <3`, `*ssl`, `Git`, `homebrew/casks/docker`) would
protect nothing: the policy is refused, with the line and what to write. A registry can have
capitals (`Company`), because one put there by hand has the name of its directory; packages, the
taps of Homebrew and the registries `homebrew`, `official` and `file` cannot.

**What an allowed package needs** must be in `allow` too, unless `allow_needed = true`: the
list is then asked only of the packages that somebody asks for, and what these need comes with
them. It is still refused by itself (`ferro install`, `ferro use --global`), so that nobody
gets round the list, and `deny` and all the other rules still hold for it. A refusal names the
package that needs it: *app cannot be installed: it needs lib9, and lib9 is not in
`packages.allow` of the policy …*.

**What a rule on versions means** is the same for FERRO's packages and for Homebrew's:

| Rule | Covers |
| --- | --- |
| `node`, `node *` | every version |
| `node@21`, `node =21` | 21 and all of 21.x, as in `ferro install node@21` |
| `tool@1.0.0` | 1.0.0 and its revisions in Homebrew (`1.0.0_1`), not 1.0.1 |
| `openssl <3` | all that comes before 3, 3.0.0-rc.1 included |
| `openssl <=3.4` | all that comes before 3.4, and all of 3.4.x |
| `openssl >3.4`, `openssl >=3.5` | what comes after 3.4.x; 3.5 and what follows |
| `xz >=5.6.0, <5.6.2` | both at once; what follows a comma has its sign |
| `tool ^1.2`, `tool ~1.2`, `tool 1.2` | from 1.2 on, before 2; before 1.3; as `^1.2` |
| `openssl@3 <3.5` | the package `openssl@3` of Homebrew alone, before 3.5 |

Versions are compared in their order, pre-releases and the revisions of Homebrew included, and
those that are not made of three numbers (`2026-12-03`, `1.2-3`, `10.6p1`) in the order of
Homebrew. So `dated <2026-12` covers 2026-11-01, `dated@2026-12` covers 2026-12-03, `tool >=1.2`
covers 1.2-3, and `tool@2.0.0-rc` covers 2.0.0-rc.1, whoever publishes the package. A
package whose version tells nothing (`latest`) is refused when a rule names it with a version:
nobody can tell. The `v` that a project writes before its versions changes nothing: `node@v21`
is `node@21`. Some applications of Homebrew have a comma in their version (`3.0.1,d916271`):
write what comes before it, `font-3270@3.0.1`. The whole is refused when the file is read, for
it would be two versions at once.

A pre-release is a version that says so (`alpha`, `beta`, `rc`, `pre`, `dev`, `nightly`,
`canary`, `snapshot`), and, for the packages of FERRO's registries, any version with something
after a `-` (`2.0.0-next.1`), but for a date. For Homebrew, a `-` alone does not make one.

**The digests**: `require_checksum` is about FERRO's own artifacts, which are always checked,
and changes nothing. Some vendors give no digest for the application that Homebrew describes;
FERRO says so, and installs it. `require_vendor_checksum = true` refuses them.

**Policies written before these rules** become stricter by themselves, and need no change but
for the last two points here:

- `versions.deny` now covers the versions of Homebrew that are not made of three numbers,
  pre-releases, and `node@22` where the rule says `node`; `packages.deny` covers `node@22` too;
- `allow_prerelease = false` now refuses the packages of Homebrew that say they are
  pre-releases without a `-` (`1.4rc5`), and no longer those with a mere `-` (`1.6.0-641`);
  of FERRO's, a date (`2026-12-03`) is no longer one;
- `test`, `apply` and `doctor` now report what they did not see: run `ferro policy test`
  before an automatic job depends on its exit code;
- one rule covers less: `tool@1.0.0` was read as "1.0.0 and all that follows, before 2", and is
  now 1.0.0; in the same way, `tool@1.2` is now 1.2.x. Write `tool ^1.0.0` for what it did;
- one rule is refused: `tool >=1.2, 1.5`, where what follows the comma has no sign. Write
  `tool >=1.2, ^1.5`;
- a name of `[packages]` or `[registries]` that nothing can have is refused too: it did nothing.

`allow_needed` and `require_vendor_checksum` are off until they are written. An older FERRO
refuses a file that has them, and one that has a `contact`: with such a line in the policy of an
environment, FERRO 0.52 and earlier installs nothing there (*unknown field `contact`*). They do
not read `/etc/ferro/policy.toml` at all, and say nothing of it.

**What a policy leaves alone** is what is there. A package installed before the rule keeps
working: `ferro exec` runs it, and the shell hook gives its commands, without asking the
policy; `ferro audit` reports it. In the same way, a policy refuses that you start a service,
and reports one that runs already: an upgrade or a `ferro switch` restarts it with its new
version, then says which rule it breaks, and `ferro services stop <package>` stops it.

Nor is it asked when a formula is tried and not kept: `ferro formula check --run` and `ferro
formula bump --run`, with `--build` or not, install in a home of their own, which goes
afterwards, and run the test commands [isolated](#is-a-registry-ready-to-be-published). They
do so under any policy, and when it cannot be read.

**What it asks of a service**: `allow = false` refuses to start any, those of Homebrew
included. With `hardening = "full"`, a service starts with nothing less: it is refused, and not
left running, where the [system cannot give it](#ferro-services). FERRO does not harden the
services of Homebrew: a policy that has a `hardening`, `full` or `basic`, refuses to start
them.

**What it asks of a registry**: `ferro tap add` and `ferro bundle import` do not add one that
`[registries]` refuses, nor one without a key under `require_signed_registry`. A bundle adds
none of its registries when one of them is refused, or one of its packages for its name or its
version (what is known only with the formulas of a registry, the build attestations included, is
looked at once it is added, and it is removed again if the bundle is refused), and none where
the policy says [which registries are trusted](#where-a-formula-of-a-bundle-comes-from).

**When it is read**: when the command begins, and once more when it becomes the only one
changing the installation. If one of the files has changed in between, what was planned is asked about
again, and refused before anything changes if the new rules do not let it in. Applying a
policy never writes over the file that was there: a whole new file is written beside it, and takes
its place in one step. The new one keeps its mode, its owner, its group, its access list and its
extended attributes; FERRO warns, and names it, when one of them cannot be kept: only `root` can
give a file to somebody else of your team, and on macOS a disk that is not APFS loses the access
list. It refuses, and changes nothing, when:

- more users could write the new file than the old one, without its group or its access list;
- the file is that of somebody else, and you may not write it;
- it cannot be replaced: you may not write in its directory, or the file is mounted there on its own,
  as containers do. Mount its directory instead, or change the file where it comes from.

**A policy that cannot be read** (cut short, empty, with a mistake, or with a rule of a newer
FERRO) stops what it would have been asked about: installing, upgrading, restoring, rolling
back, building, switching to another version, adding a registry, starting a service. The
refusal gives the file, the line and the reason. All the rest works: `list`, `exec`, `update`,
`uninstall`, `ferro doctor`, which reports it, and first of all `policy apply` and `policy
clear`, which put it right. They leave a directory of that name alone: move it away yourself. A
file with nothing but comments is a policy without rules; an empty one is a mistake. That of the
machine is only put right by its administrator: meanwhile the last one that could be read holds in
its place, and each command warns of it (with `--json`, `policy show`, `policy test` and `doctor`
have it). It is kept in `~/.ferro/policy/machine.toml`, and goes with the file. Where none was ever
read, installing and starting are refused. `test
--file` fails on a file that is missing or cannot be read: run it before you give the file to
others.

A bundle, a snapshot file or a profile does not decide which registry a package comes from:
see [where a formula of a bundle comes from](#where-a-formula-of-a-bundle-comes-from).

## `ferro policy follow <registry> [--yes] | unfollow [--yes]`

Since 0.54. Puts in force the policy that a signed registry carries in `formulas/RULES.policy`, for
every profile of `~/.ferro`. It is for a company whose machines have no tool that places
`/etc/ferro/policy.toml`: [how to publish one](../policies/README.md#without-a-tool-a-registry-carries-the-policy).

```
$ ferro policy follow company
The policy of company
  From:     https://git.acme.example/registry.git
  Keys:     ed25519:bc673ce2ba3e9f75dca715622e81ab4097b42710371368b7fa67d6d72b07054d
  Signed:   version 12, signed on 2026-12-24, valid until 2027-03-24

contact = "it@acme.example"
…
[versions]
deny = ["node@21"]
…

It holds for every profile of /home/mia/.ferro, beside the policies that are there: what one of them
refuses is refused. `ferro update` takes the newer ones that these keys sign. Whoever owns these files
can leave it: `ferro policy unfollow`.
Follow it? [y/N] y
✓ policy       that of company is followed, version 12
```

The registry must have been added here with its key (`ferro tap add --key`), and is taken as it is
here: `follow` opens no connection. Without a terminal, and with `--json`, `--yes` is needed. A
package that is installed and breaks the rules stays, and is reported. Only one policy is followed at
a time: another `follow` takes its place, once it has shown the keys, the versions and the rules of
both. No other registry brings rules, the official catalog included.

It is one more policy [beside the others](#ferro-policy-show--test---file-f--apply-file---force--clear),
asked after that of the machine and before that of the environment. A refusal names the registry:
*node 21.7.3 is denied by the policy of company (`node@21`). Ask it@acme.example*. `apply` and `clear`
leave it alone.

`unfollow` asks, then removes it. Both leave a line in `ferro history`.

**When it changes**: `ferro update`, from any profile, looks at the registry again, and nothing else
does. It asks the address that was followed, even when the registry is not one of this profile, and
takes what is signed by the keys that were accepted, or by those they announced since. It says what
changed:

```
$ ferro update
Refreshing the registries...
✓ official     123 formula(s), published on 2026-12-23
✓ company      0 formula(s), signed today
✓ policy       of company: version 13, signed on 2026-12-26, valid until 2027-03-26
  + versions.deny: xz >=5.6.0, <5.6.2
```

With `--json`, the registry has a `policy` (`name`, `version`, `signed_at`, `expires`, `error`, and
`changes`: `added` and `removed`). When the registry is not one of this profile, there is nothing else: its
`formulas` are `null`, without an `error`. When `followed.json` cannot be read, nobody knows which
registry it is of: an entry `policy/followed.json` has a `policy` with its `error`, and the rest
`null`.

**What goes wrong never lifts the rules.** The policy is kept whole in `~/.ferro/policy/followed.json`:

| What happened | What FERRO does |
| --- | --- |
| No network, the registry is gone or was changed, it lacks signatures, or its version is older | The policy that is here stays. `ferro update` says why, and fails |
| The registry has expired | The same. Each installation and `ferro doctor` say it, with whom to ask. Installing goes on |
| Nobody ran `ferro update` for a week | The same: each installation and `ferro doctor` say it |
| The newer policy has a rule that this FERRO does not know | It is not taken, and the one here stays: `ferro self update` |
| The newer version carries no policy | The one here stays, and it is said. To lift the rules, publish a file with nothing but a comment |
| The registry [changed its keys](#rotations), several times even | The announcements are followed, one after the other |
| Its key was stolen, and nothing can be announced | Get the new key from its owner, then `ferro tap remove company` (`--force` when packages came from it), `ferro tap add company … --key …` and `ferro policy follow company`. It shows the old keys and the new ones, and starts from the version of the new registry, however high the one the thief signed |
| The registry is removed here (`ferro tap remove`) | The policy stays, and is still refreshed |
| `followed.json` cannot be read | What installs or starts something is refused, and `ferro update` fails. `ferro policy follow` puts it right in a profile that has the registry. In another one, where no registry can be added meanwhile: `ferro policy unfollow`, then `ferro tap add` and `ferro policy follow`. A directory in its place goes with either command when it is empty; what somebody put in it is to be moved away first |
| This profile has another key for this registry, or an old one | The registry is not refreshed here, and its policy is, with the keys that were accepted for it |
| `~/.ferro/policy` was deleted | No policy of a registry holds any more, and FERRO cannot know that one did |

A policy that refuses the very registry it comes from is told of before it is followed. It does not
stop `ferro update`, which can take the one that corrects it; to add that registry again, `ferro
policy unfollow` first.

An older version signed by the same keys, or by those that a rotation replaced since the policy is
followed, is not followed: `unfollow` first, if that is what you want. The same goes for another
registry signed by the same keys, when its version is lower: nothing tells it from an old copy.

When several accounts use the same `~/.ferro`, all of them can read the policy, and it holds for all.
Only its owner can follow, renew or leave one.

**Who signs it**: the keys of the registry. When [`*` is delegated](#delegations), a delegation signs
that file: `ferro tap sign`, `tap delegate` and `follow` refuse it. Publish the policy in a registry of
its own.

FERRO 0.53 and earlier do not know `follow`: with one of them, on the same `~/.ferro`, the policy does
not hold and nothing says so. They leave the file as it is.

## `ferro snapshot`

```sh
ferro snapshot create [name]            # by default snapshot-<date>-<time>
ferro snapshot list                     # the most recent first
ferro snapshot show <name>
ferro snapshot restore [name] [--dry-run] [--yes]   # the most recent without a name
ferro snapshot restore --file workstation.toml      # one taken on another machine
ferro snapshot restore [name] --without <package>   # but for this package of Homebrew (repeatable)
ferro snapshot export <name> --format toml|json [-o file]
ferro snapshot remove <name>
```

A snapshot is the whole software environment of the machine, written down in
`~/.ferro/snapshots/<name>.toml`: every package at its exact version, whether it was
asked for or is a dependency, pinned, built from source; the registries they come
from with their source and keys; the SHA-256 of each formula; the services that were
running; the machine (`linux x86_64`) and the FERRO that took it. `restore` makes the
environment what it says (what was built from source is built again; a registry whose key was
[rotated](#rotations) since is still the same one), exactly like `ferro bundle sync --prune` (registries added,
packages installed at their versions or removed, pins set, the same formula or
nothing), then starts its services again, and says so when it was taken on another
machine. A snapshot is a bundle with these extras: `ferro bundle import` reads it
too, but for what it says of Homebrew's packages. `create` never replaces a snapshot;
`ferro clean` removes those beyond
`snapshots.keep` (10 by default), after asking.

The packages and applications of Homebrew that FERRO takes care of are in it too: their
version, whether they were asked for, linked, pinned, and their services that were running.
`restore` shows what changes for them, the services to start included, and asks (`--yes`
accepts); those that cannot be put back at their version are said first, stay as they are, and
the command ends as a failure. Those installed since are removed, as FERRO's own are, unless they
are pinned. The directories that were chosen for applications (`--appdir`) are shown and used again
for a snapshot saved here; those of a file (`--file`) are not, and it is said.
When the file of one cannot be downloaded, nothing is changed, FERRO's own packages included: at a
terminal, FERRO names it and asks whether to go on without it. With `--yes`, it goes on only when
the file is no longer published; when it is refused, or the network is down, the command fails and
says so. `--without <package>` leaves that one out, [as for `ferro
rollback`](#ferro-rollback-package---all----transaction-id), and the rest is restored.
With `--json`, `homebrew` holds the plan, or `stays`: why nothing of them changes.
[How long, and what cannot come back](../homebrew/README.md#coming-back).

A snapshot of FERRO 0.58 or before says nothing of them: they stay. Those versions read a
snapshot saved by this one, and restore their own packages from it without a word of Homebrew's;
what `export` writes, they refuse. Used on the same FERRO home, they also remove what is kept to
put a version back, as soon as it is not installed.

## `ferro cleanup`

Puts back in order what was interrupted, as any command that changes something does,
removes what is left of it (staging directories, unfinished downloads), and removes the
cached artifacts nothing needs: neither an installed package, those of Homebrew included,
nor `ferro rollback` of one of the last 20 operations (the version an installation replaced, a
removed package). For Homebrew's packages, the whole of a command is kept as long as one of its
operations is among these, as long as it is the last one not undone yet, or as its undoing was begun
and is not finished. The cache is the
same for the default environment and every
isolated profile: what any of them needs stays, and all of it does while the database of
one cannot be read. `--all` also removes the cached artifacts of installed
packages (they are downloaded again if needed, as long as they are still published).
`--dry-run` shows what would go and the space it would free. What an operation that could
not be put right yet left stays, and so does what is in `~/.ferro/recovered`. On a full
disk, it makes room even if the history cannot be written: the operation it put back in
order is then closed by a later command, and it says so.

A dry run, of this command or of another, changes nothing, not even what an interruption
left. Only FERRO's log, its lock and its copies of Homebrew's catalog and of the policy of the
machine may be written. The
database of a FERRO older than 0.34 is brought up to date by the first command, whatever
it is.

## `ferro cache info|list|clean|clear`

`info`: how many artifacts and how much space; then how many files of the packages of
FERRO installed in this environment were cloned from another copy instead of written
([below](#files-already-on-the-disk)), and their size (`cloned` in `--json`). `list`:
each artifact, its size and the installed package it belongs to, the version a rollback
would install again (`(rollback)`), or `unused`. `clean`: the same as `ferro cleanup`.
`clear`: removes every cached artifact.

### Files already on the disk

The same package in two [profiles](#ferro-profile-isolated-profiles), or two versions of
it [side by side](#versions-side-by-side), have files in common. On a disk that can
(APFS on macOS; Btrfs and XFS on Linux), FERRO clones those of 32 KB and more instead of
writing them again: each copy is a file of its own, which can be changed or removed
without anything happening to the other, and the disk keeps once what is the same in
both. There is nothing to set. The other copy is not trusted: what it holds is compared,
to the last byte, with what the verified artifact holds, and a file that was changed is
written. It is the same for the packages of Homebrew, from one version to the next and
between profiles whose prefixes are apart; those of its files that hold the path of the
prefix differ, and are written.

Elsewhere (ext4, another disk, a file of another user), files are written as before. It
saves room, not time: [figures](../development/README.md#files-cloned-between-profiles),
measured on Linux.

What `ferro cache info` counts is what was cloned when the packages were installed. How
much of it the disk still has only once, FERRO does not know: if one of the copies was
changed or removed since, the other keeps all of its own. For the same reason, removing
one of two copies frees less than the size of its files. An executable published alone,
not in an archive, is copied from the cache, and not counted: the system clones it by
itself where it can.

## `ferro tap`

```sh
ferro tap list
ferro tap add <name> <source> [--key <public key>]... [--threshold N]
ferro tap info <name>
ferro tap verify <name>
ferro tap policy <name> [--builds allow|deny] [--hosts github.com,…|any]
ferro tap key <name> <public key>... [--threshold N] | --remove
ferro tap update [name]
ferro tap remove <name> [--force]
ferro tap sign <directory> --key <file> [--days 90 | --add | --delegation <name>]
ferro tap withdraw <directory> <package>[@<version>] --reason <text> [--severity broken|dangerous] [--instead <version>] | --undo
ferro tap delegate <directory> <name> --to <public key>... [--threshold N] [--under <delegation>] --packages a,lib* --key <file> | --remove
ferro tap rotate <directory> --to <public key>... [--threshold N] --key <file> | --add --key <file>
```

A registry is a directory laid out as `formulas/<package>/<file>.toml` (see
[Formulas](../formulas/README.md)). Its source can be:

| Source | Example | How it is fetched |
|---|---|---|
| A Git repository | `https://github.com/example/ferro-registry.git` | `git clone` over HTTPS (Git must be installed); only the files are kept |
| An archive | `https://example.org/registry.tar.gz` (`.tar.xz`, `.zip`) | Downloaded over HTTPS and extracted safely; a single top directory is lifted |
| A directory | `~/my-formulas` | Read where it is: linked, never copied, never deleted |

Plain HTTP is refused. A registry is fetched into a staging directory and checked
(it must have `formulas/`) before it takes its place. `official` and `file` are
reserved names.

Packages are found in every registry. When two have a package of the same name,
choose one: `ferro install community/tool`. `ferro tap info` shows the source, the
dates, the formulas that cannot be used and why, and the installed packages that
came from it.

`ferro tap remove` refuses while packages installed from the registry remain;
`--force` removes it anyway: they stay installed, but are no longer upgraded.

### A package stays with its registry

Another registry's package of the same name is never taken for a newer version of an
installed one: not by `upgrade`, nor by `ferro use` or `--side-by-side`, unless it is named
(`other/tool@2`). A `ferro.toml` cannot name a registry: when only another one has the
version it asks for, `ferro install` and `ferro exec` say which, and `ferro use other/tool@2`
installs it. When nothing comes any more from the registry of a package, FERRO says which of
these it is:

| Its registry | What FERRO says |
|---|---|
| [withdrew](#withdrawn-versions) it | that, with the date, the reason and what to do; not that it is no longer offered as well |
| was removed, or no longer offers the package | that it is no longer upgraded, and which other registry has a package of this name for this machine |
| is there but is not used: changed since it was signed, expired, not signed when it must be, files missing | why. No other registry is suggested: put that right first |
| is used, but its formula of the package, or the catalog that has it, cannot be | why, and no other registry either |

`ferro install --force other/tool` puts the package of another registry in its place:
wherever FERRO gives this command, it says that it is another package. What
it needs stays with its registry as well: name those that must move with it (`ferro
install --force team/app team/lib`). A pinned package is unpinned first (`ferro unpin tool`).

When no registry offers the installed version any more, `ferro install --force tool@1.0.0`
(and `ferro doctor --fix`) installs it again from the formula FERRO kept, as `ferro
rollback` does: the artifact is verified and the policies apply as for any installation.
This is refused while its registry is one that is not used, for a version that its registry
withdrew, and when signatures are required and none was recorded for it. A package installed
from a formula file is always put back from the formula kept: no registry has a say about it.

### Signed registries

A registry added with `--key` must be signed with that key. Its signature is checked
before it is added, before a refresh replaces it, and each time FERRO reads it:

| What happens | What FERRO does |
|---|---|
| Signed with another key, a manifest edited by hand | Refused when added; when refreshed, the previous copy stays |
| A file under `formulas/` changed, added or removed since the signing | The whole registry is left out (`tap info` says why, `doctor` fails) |
| An older manifest than one already seen (a rollback, a replayed copy) | Refused; the newer copy stays |
| The signature expired (frozen metadata) | The registry is left out until it is signed again |
| A formula in the directory of another package (`other` in `formulas/tool/`) | When the registry [delegates](#delegations) packages, that formula alone is left out, with a warning (also in `tap info`); FERRO 0.40.0 and earlier used it. Without a delegation it is used |

`ferro tap verify <name>` checks it now and shows the keys that signed it, the
version, the date of signing and the expiry. With `ferro config set security.require_signatures true`,
registries without a key are not used at all, and `tap add` asks for `--key`. The
official registry needs no key: the catalog embedded in `ferro` is as trustworthy as the
binary, and the one [`ferro update`](#the-official-catalog) downloads is signed as the
binary is. `ferro tap verify official` checks the file and its signature now.

To publish a signed registry:

```sh
ferro key generate ~/.ferro-signing.key     # once: prints the public key to publish
ferro tap sign ./my-registry --key ~/.ferro-signing.key --days 90
```

`ferro tap sign` writes `ferro-registry.toml` (every file under `formulas/` with its
SHA-256, a version one higher than the previous one, and an expiry date) and
`ferro-registry.sig` (its Ed25519 signature). Commit both with the formulas, and sign
again after any change and before the expiry. Keep the key file secret, out of the
repository: whoever has it can sign in your name.

The formulas are read first, by `tap delegate` and `--add` too. When some would not be
used, all are listed and nothing is written:

```
error: cannot sign ./my-registry: 2 files are not valid, nothing was written
  formulas/just/just-1.toml is not a valid formula: line 12: unknown field `sha265`, …
  formulas/tool/tool-9.9.9.toml is the formula of `other`: it belongs in formulas/other/
```

Two formulas of a package with the same version are refused too: only one would be used.

So is a [policy](#ferro-policy-follow-registry---yes--unfollow---yes) in `formulas/RULES.policy` that cannot be read,
whose name is not exactly this one (`rules.policy`), or that a delegation of every package would sign.

A formula in the directory of another package is refused only if the registry
[delegates](#delegations) packages, or did until now. Otherwise it is signed and used, with
a warning. `tap delegate` lists all of them before the first delegation: move them first.

### Withdrawn versions

A version that should not have been published is withdrawn, not only deleted: those who have
it are then told, and why.

```sh
ferro tap withdraw ./my-registry tool@1.1.0 --severity dangerous --instead 1.1.1 \
  --reason "sends the environment to its author"
ferro formula check ./my-registry
ferro tap sign ./my-registry --key ~/.ferro-signing.key
```

The first command puts `formulas/tool/1.1.0.withdrawn` in place of the formula (see
[the file](../formulas/README.md#withdrawn-versions)). The second one says what the signature
would refuse, and, with `--run`, which packages of the registry needed the version that goes and
can no longer be installed. The last one makes the withdrawal count. Without
a version, the whole package is withdrawn. `--severity` is `broken` (by default: it does not
work as it should) or `dangerous` (it harms who has it). The reason is one line of plain
text, 300 characters at most, without any address, double quote or backquote. `--instead` names a version of the same
package that the registry still has. When the package is
[delegated](#delegations), its delegate signs: the command says so. A version already deleted
can still be withdrawn. If an earlier withdrawal of the package advised the version that goes
now, its advice becomes the new one, or goes, and the command says it. It also names the
packages of the registry that needed the version, when no version left answers them.

For those who use the registry, once `ferro update` has refreshed it:

| Command | A withdrawn version |
|---|---|
| `install`, with `--force` too, `install --side-by-side`, `rollback`, `reproduce`, `switch`, or as a dependency | Refused, with the registry, the date, the reason and the version to use instead |
| `bundle import`, `snapshot restore`, a profile | Refused if it has to be installed; when it is there already, as the bundle has it, it stays, and is told |
| `install`, `upgrade`, when what they install needs one that is installed | It stays, and is told, whatever depends on it in between |
| `outdated`, `list`, `versions` | Told, with the command to run |
| `use`, `exec`, `install` in a [project](#versions-per-directory), `which`, `current`, the shell hook | Chosen only when no other installed version answers, and told. `use` writes no request in a `ferro.toml` that only a withdrawn version answers |
| `upgrade` | Goes to a later version if there is one; otherwise gives the command that goes back to an earlier one or removes the package, and changes nothing |
| `audit`, `doctor` | Failure when it is dangerous, warning when it is broken |
| `verify --run` | Not run when it is dangerous, nor is what needs it; run and told when it is broken |
| `formula check --run`, `formula bump --run` | Never installed for a package that needs it, in the registries of `--with` too: that is a problem, with the reason |
| `info`, `tap info`, `graph`, `update` | Told |

**What is installed keeps working**, versions kept beside included: FERRO never removes it,
replaces it or stops it by itself. The command that is told was tried first, as `--dry-run`
does: it goes up if something newer can be had, to a version below the newest if this one
cannot be, and says which installed package keeps the newest out. Otherwise it goes to a good
version kept beside, back to an earlier one, or removes the
package with what needs it, versions kept beside included. When its registry has nothing left
of it and another one has the name, the command that installs that one is given too.
`doctor --fix` installs again the other broken packages, not a withdrawn one, not even from
the formula FERRO kept.

**Another registry is not used in its place in silence.** When `acme` withdrew `tool` and
only `other` has one:

```
$ ferro install tool
error: tool cannot be installed: registry `acme` withdrew it on 2026-12-23 as dangerous: "sends the environment to its author". `ferro install other/tool` installs the one of `other`, which is another package
```

The same goes for a dependency, a version put beside another, and one that a `ferro.toml`
asks for. A package that is installed [stays with its
registry](#a-package-stays-with-its-registry): only that one can withdraw it. But a registry
has no say about the packages of the others: what it withdraws does not keep you from

- FERRO's own packages (`official`);
- those that the packages of a registry need of this same registry;
- Homebrew's, when FERRO takes a name there (what `official` withdrew is refused, with
  `ferro install homebrew/tool` as the command).

They are then installed, and a warning says that another registry withdrew its own. The one
exception is what only the packages of the registry that withdrew it need: it was its own.

A package installed from a formula file has no registry of its own, and follows the only one
that has its name. When that one is alone because another withdrew its own, the package stays
as it is, and the command that names the one that is left is given. `ferro install --force
tool` puts it back from the formula it came from, and says when a registry withdrew this
version of its own.

`ferro tap withdraw <directory> tool@1.1.0 --undo` takes a withdrawal back. The formula is to
be put back from the history of the registry, then the registry signed. When the whole package
is withdrawn too, the command says so: the version is still refused. If a version comes back
with other files, `ferro update` warns, and says so when it cannot compare them: a new number
is better.

What Homebrew disables or deprecates is told by Homebrew's own catalog, with its date, its
reason and what replaces it ([when a package is on its way
out](#when-a-package-is-on-its-way-out)): `ferro tap withdraw` is for the registries of
FERRO.

### Several keys

A registry can be trusted with several keys, of which a number must have signed it:
no single key, lost or stolen, can then change what it says.

```sh
ferro tap add team https://example.org/team-registry.git \
  --key ed25519:aaaa… --key ed25519:bbbb… --key ed25519:cccc… --threshold 2
```

Without `--threshold`, every key must have signed. Each key counts once, whatever the
number of its signatures, and a key the registry is not trusted with does not count.
To publish it, one maintainer signs it, the others add their signature to the same
manifest:

```sh
ferro tap sign ./team-registry --key ~/.alice.key --days 90   # a new manifest
ferro tap sign ./team-registry --key ~/.bob.key --add         # the same, co-signed
```

`--add` changes nothing in the manifest: it checks that the files are still those it
lists and that it has not expired, then appends the signature to
`ferro-registry.sig` (one signature per line); a key cannot sign twice. Signing anew
(without `--add`) starts again with one signature. A failure says how many of the
keys signed and how many must. The provenance of a package installed from it records
the keys that signed it. See
[the format](../formulas/README.md#signed-registries).

### Delegations

The keys of a registry can hand some of its packages over to another key: that key
then signs those packages, alone, and nothing else (since FERRO 0.40.1: before, it could
publish a package of any name, see
[what a delegated key can do](../security/README.md#what-a-delegated-key-can-do)).

```sh
ferro tap delegate ./team-registry team --to ed25519:dddd… --packages 'lib*,tool' \
  --key ~/.alice.key                                   # signs the registry
ferro tap sign ./team-registry --key ~/.team.key --delegation team
```

`tap delegate` records the delegation in the registry's manifest and signs it with
the registry's key (version one higher); `--remove` gives the packages back to the
registry's keys. `tap sign --delegation` writes `delegations/<name>.toml` (the
formulas of the delegated packages, with their SHA-256) and its signature: the team
signs again after each change, without the registry's keys. Those who added the
registry need nothing more: the delegation is checked through the registry's keys.
`ferro tap verify` and `ferro tap info` show each delegation and the version of its
manifest; an older delegated manifest than one already seen is refused. Two delegations of a
registry do not share a package: `tap delegate` refuses one whose names meet those of another. A package
from a delegation records, as its provenance, the delegated key and the registry's
keys that delegated it.

A delegation can have several keys and a threshold, like a registry: `--to` several
times, `--threshold N` (all of them by default); one key signs the delegated manifest
(`tap sign --delegation team`), the others add their signature
(`tap sign --delegation team --add`). A delegation can delegate some of its own
packages further: `tap delegate … png --to … --packages 'libpng*' --under team
--key ~/.alice.key` records `png` in the manifest of `team`, signed again with one of
its keys (the others sign it again with `--add`). It must stay within what `team` is
delegated, its name is unique in the registry, and delegations go four levels deep
at most. A package belongs to the innermost delegation that covers it.

### Rotations

A registry announces that it changes keys; those who added it follow without doing
anything:

```sh
ferro tap rotate ./team-registry --to ed25519:eeee… --key ~/.old.key   # signed by the old key
ferro tap rotate ./team-registry --add --key ~/.new.key                # and by the new one
ferro tap sign ./team-registry --key ~/.new.key                        # signed with it from now on
```

`tap rotate` writes `rotations/<n>.toml` (the new keys, with `--threshold` for
several) signed in `rotations/<n>.sig`. When FERRO reads the registry, it applies
the rotations in order: one is followed when enough of the keys it trusts at that
point and enough of the keys it announces signed it, as TUF's root metadata is; then
the manifest must be signed by the new keys, and FERRO records them in place of the
old ones. A rotation that the trusted keys did not sign is not followed, and a gap in
the numbers is refused. It also records the rotations it followed, by their SHA-256, and
never applies them nor those before them again: whoever holds a key that was taken away
could otherwise serve the registry without the rotation that took it away, and be trusted
again by one that comes before. A registry may put its old rotations away and start again at 1. `ferro tap key` still lets you choose the keys yourself.

### Trust policies

Each registry added with `ferro tap add` has a policy, shown by `ferro tap policy
<name>` and `ferro tap info`:

| Policy | Default | Effect |
|---|---|---|
| `--builds allow\|deny` | `allow` | `deny`: its formulas are never built from source, only precompiled binaries are installed from it |
| `--hosts a.org,b.org` | any HTTPS host | Its artifacts (binaries, and source archives when built) must come from these hosts or their subdomains: `github.com` allows `objects.github.com`, not `evilgithub.com`. `--hosts any` lifts it |
| `--provenance any\|declared` | `any` | `declared`: its artifacts must come from the repository their formula declares (`package.repository`), or from the package registry the project publishes to (crates.io, PyPI, npm); a formula without a repository is refused, and so is one that [adds a text](../formulas/README.md#installfile) of its own. See [provenance](../formulas/README.md#provenance) |

A package the policy refuses is refused when the plan is made, before anything is
downloaded, with the reason; this holds for `install`, `upgrade` and `rollback`.
`ferro audit` points out installed packages that the policy no longer allows. The
host is the one of the address in the formula: a redirection it leads to (GitHub
releases redirect to their storage) is followed as usual, over HTTPS only.

`ferro tap key <name> <public key>...` changes the keys of a registry (with
`--threshold`, as for `tap add`): the registry as it is on disk must verify with the
new keys (sign it again with the new key first), and
its manifest version keeps going up. `--remove` makes it unsigned again, which is
refused while `security.require_signatures` is on.

## `ferro key generate|public <file>`

`generate` creates a signing key in a new file, readable only by you (it never
overwrites one), and prints its public key, `ed25519:` and 64 hexadecimal characters.
`public` prints the public key of an existing key file.

## `ferro update [registry]`

Refreshes [the official catalog](#the-official-catalog) and the registries added with
`ferro tap add` (all of them, or one; `ferro update official` for the first alone): Git and
archive registries are fetched again, local ones are read again. A registry that
cannot be refreshed keeps its previous formulas, and the command fails after
refreshing the others. It is also what looks for a newer [policy](#ferro-policy-follow-registry---yes--unfollow---yes)
of the registry that is followed, and the only command that does.

It says what changed in each of them, signed or not, ten items of a kind at most (`--json`
has them all, in `changes`):

```
$ ferro update
Refreshing the registries...
✓ official     123 formula(s), published on 2026-12-23
  updated: jq 1.8.1 → 1.8.2
✓ acme         14 formula(s), signed 41 days ago
  new: just 1.61.0
warning: tool 1.1.0: registry `acme` withdrew it on 2026-12-23 as dangerous: "sends the environment to its author"; use 1.1.1 instead. `ferro upgrade tool` puts 1.1.1 in its place
warning: registry `acme` changed its keys: 2 of …1f6c4f2c, …8d2291aa, …b35507be now
2 package(s) can be upgraded: run `ferro upgrade`.
1 installed version(s) were withdrawn: `ferro outdated` says why and what to do.
```

When Homebrew's catalog is refreshed with them, or alone (`ferro update homebrew`), the
last line counts what is installed and [on its way out](#when-a-package-is-on-its-way-out).

New packages and versions, versions that are gone, [withdrawn](#withdrawn-versions) or no
longer withdrawn, versions whose files are no longer the same under the same number, and new
keys or delegations. An installed version that was withdrawn is always told in full. The date
of the last signature shows a registry that is no longer refreshed. The copy of before is
compared with the new one: a local directory, which is read where it is, has none, so
nothing is said of its changes, nor of those that come with a new `ferro`.

### The official catalog

Each `ferro` has the catalog of the day it was built. Between two versions, FERRO's CI
publishes the catalog alone, next to the binaries (at the addresses of
[`ferro self update`](#ferro-self-update---check---force---yes), `FERRO_DOWNLOAD_URL`
included), and `ferro update` takes it if it is newer:

```
$ ferro update
Refreshing the registries...
✓ official     123 formula(s), published on 2026-12-23
```

It takes the place of the whole embedded catalog, once
[everything that is checked](../security/README.md#what-is-verified-today) holds. If anything
fails (no network, a signature that is not the one of FERRO's CI, an older catalog), the
one in use stays, `ferro update` says why and goes on: this alone never makes it fail.
`ferro self update` brings a `ferro` with its own catalog, which is used if it is newer.

A published catalog can also [withdraw](#withdrawn-versions) a version, the one embedded in
`ferro` included.

A formula written for a newer FERRO is not guessed at: another version of the package that
this one can read is used, or the embedded one, and `ferro update`, `ferro tap info
official` and `ferro doctor` name it.

`ferro tap info official` tells which catalog is in use, its number, its date and where it
comes from. It is kept in `~/.ferro/catalog/`: without that directory, the embedded one is
used again. The setting `registry.official` chooses:

| `registry.official` | |
|---|---|
| `auto` (default) | The newer of the two. A `ferro` that FERRO's CI did not build (`cargo install`, for instance) does not know how old its own is: it uses it, and asks for nothing |
| `published` | The one published, for these too: it is taken as newer than the one embedded |
| `embedded` | The one embedded: `ferro update` asks for nothing |

## `ferro bundle`

```sh
ferro bundle export [file]            # Ferrofile.toml by default; `-` prints it
ferro bundle diff [file]              # exit code 1 when the environment differs
ferro bundle import [file] [--dry-run] [--yes]
ferro bundle sync [file] [--prune] [--dry-run] [--yes]
```

A bundle writes an environment down, to reproduce it on another machine, in a CI or
after a reinstallation. `export` writes every installed package with its exact
version, its registry, whether it was asked for or is a dependency, and whether it
is pinned; the registries they come from, with their source and key; and for each
package the SHA-256 of its formula:

```toml
# A FERRO bundle: `ferro bundle import` installs exactly these packages, `ferro bundle diff` compares.
schema = 1
created = "2026-11-29"

[[tap]]
name = "community"
source = "https://github.com/example/ferro-registry.git"
key = "ed25519:…"

[[package]]
name = "ripgrep"
version = "16.0.0"
registry = "official"
explicit = true
pinned = true
formula_sha256 = "…"
```

`import` adds the registries that are missing (one of the same name must have the
same source and key; [some rules](#where-a-formula-of-a-bundle-comes-from) leave that to
you), then installs every package at its exact version, from its
registry, dependencies keeping their role, pins applied. The formula found must be
the one exported: another SHA-256 (the registry changed that version), or a version
the registry no longer has, refuses the import before anything is installed, so a
bundle reproduces the same environment or nothing. Formulas installed from a file
are embedded in the bundle. As every install, builds from source are shown and must
be accepted (`--yes`), and the policies apply, that of the environment before any registry
is added. A bundle that names a package twice is refused.
A bundle that is stopped (refused, an attestation that is false, a download that fails, builds
that are not accepted) takes back the registries it added, but for those that something was
installed from.

`diff` lists what is missing (`+`), at another version (`~`), not in the bundle
(`-`), and pinned differently. `sync` is `import` that also changes versions to those
of the bundle (a newer installed version goes back to the exported one) and, with
`--prune`, removes the packages the bundle does not have, with the versions kept beside them.

### Where a formula of a bundle comes from

A bundle is a file that anyone can write. When it holds a formula and says it is one of a
registry, as portable bundles do, FERRO believes it only if this very formula (the same
SHA-256) is in that registry here, or was installed here from it, as the history shows; for
a registry that is signed, with its keys. Otherwise:

1. the registry named is asked first: a version it [withdrew](#withdrawn-versions), or a
   registry the [policy](#ferro-policy-show--test---file-f--apply-file---force--clear)
   refuses, is refused;
2. then it counts as a formula file. A policy that has `require_signed_registry`, or a list of
   registries without `file`, refuses it, and so does `security.require_signatures`;
3. if neither refuses, it is installed, recorded as `file`, and FERRO says why (`notes` with
   `--json`).

A bundle does not bring its own registry past such a rule either. With a policy that has
`require_signed_registry`, a list of allowed registries or packages allowed by the name of
theirs (`company/*`), or with `security.require_signatures`, a registry the bundle needs and
that is not here is refused instead of added, in a dry run too: the file would choose its name
and its key. Add it yourself, with the key its owner gave you:
`ferro tap add <name> <source> --key <key>`.

The same goes for `ferro snapshot restore` and `ferro profile use`. FERRO 0.49.0 and earlier
believed what the bundle said. A package that is there already stays as it is.

### Portable bundles, without a network

```sh
ferro bundle pack [-o ferro-bundle.tar.gz] [--all-platforms]
ferro bundle import ferro-bundle.tar.gz   # on a machine without a network
```

`pack` writes one `.tar.gz`: the bundle with the exact formula of every package,
the artifact of each package (those of this machine, or of the four platforms with
`--all-platforms`) named by its SHA-256, and the build attestations FERRO verified.
`import`, `sync` and `diff` read it like a bundle file. Each artifact is checked
against the SHA-256 it is named by before it joins the cache (a damaged one stops
everything before anything is installed), attestations are verified again offline,
and the installation downloads nothing. Its registries are not added: the formulas
travel with it. Builds from source, policies and checks apply as to any
installation; a package built from source needs its build tools on the machine.

A machine that has the same catalog knows the packages for those of their registries. With
another one, which is common as the official catalog keeps one version of each package, or
without the registry, they are [recorded as `file`](#where-a-formula-of-a-bundle-comes-from):
`ferro upgrade` still brings them the versions of the only registry that has a package of
their name, but `ferro outdated` does not compare them. Under a policy that asks for signed
registries, such a bundle is refused: run `ferro update` or `ferro tap add` first, or pack it
on a machine that has the same catalog.

The packages and applications of Homebrew are not in it: `pack` names those it leaves
out (`left_out` with `--json`), and says so when nothing is left to install.

## `ferro mirror`

```sh
ferro mirror create /media/disk/mirror              # what is installed here, for this system
ferro mirror create /media/disk/mirror ripgrep cmake firefox --system arm64_tahoe
ferro mirror update /media/disk/mirror              # the versions of today; finishes what was interrupted
ferro mirror update /media/disk/mirror --without-system arm64_sonoma   # no longer for that system
ferro mirror show /media/disk/mirror                # or https://mirror.example.org
ferro mirror verify /media/disk/mirror              # reads every file and every signature again
```

A mirror is a copy of your own of what packages are installed from: a directory of plain files, on
a disk, a shared directory, or behind any static web server. FERRO installs from it when the servers
of Homebrew, or those of a vendor, no longer answer, on a machine that has nothing yet too.
FERRO publishes none, and tells nobody of yours.

It has the packages you name, or, without any, those you asked for that are installed here (also
those of later, at each `update`); all they need; their build attestations; the signed catalogs of
Homebrew and of FERRO; and FERRO itself. The name of a package is looked for as by
[`ferro install`](../homebrew/README.md#which-package-a-name-is).

| Option | |
|---|---|
| `--system <system>` | For this system, and not this one: `arm64_tahoe`, `sonoma`, `x86_64_linux`, `arm64_linux`…, as Homebrew calls them. Can be repeated; `update` adds it to those of the mirror |
| `--without-system <system>` | `update` only: the mirror is no longer for this system. Its catalog, its FERRO and the files that only it needed, those of before too, are removed once you agreed; what another system needs, or needed, stays. Can be repeated, and given with `--system`. The last system is not taken away: remove the directory |
| `--prune` | `update` only: removes the files that nothing needs any more, once you agreed. Without it, it says how much they weigh. [Nothing is removed](#when-something-is-no-longer-published) when they may be the last there are |
| `--dry-run` | Says what would be downloaded, and its size, and writes nothing there |
| `--yes` | Without asking. Without a terminal, nothing is downloaded nor removed unless it is given |

```
$ ferro mirror create /media/disk/mirror ripgrep homebrew/jq
Looking at what is published...
x86_64_linux (FERRO 0.56.0, Homebrew's catalog of 2026-12-27)
  official/ripgrep 16.0.0
  homebrew/jq 1.8.2
To download: 4 files, 13.6 MB
Download 4 files, 13.6 MB to /media/disk/mirror? [y/N]
```

The catalogs (17 MB for Homebrew's, by system) are read before that, and are not in this size. What
the cache of FERRO already has is copied from it. A file whose server does not tell its size is
counted apart.

What cannot be in it is named, with the reason, and the rest is done: a package that does not exist
for that system, an application whose vendor gives no digest (nothing would tell a copy from another
file), or a file that no server gives any more. In that last case the exit code is 1, and
`ferro mirror update` tries again. `show` names them too. The same goes for a build attestation that
could not be had: its package is there, and a machine with `security.attestations required` refuses it.

An application that its vendor publishes by language is there in one, that of the machine that makes
the mirror, which FERRO names. A machine of another language does not find its own in it.

**To use it**, on each machine:

```sh
ferro config set download.mirror /media/disk/mirror     # or https://mirror.example.org
ferro config set download.mirror_only true              # nothing else is asked, ever
```

- A file whose SHA-256 is known (a package, an application, the source of a build) comes from the
  mirror first: it is the same one, or it is not used.
- A catalog is asked for where it is published. The one of the mirror, which may be older, only serves
  when that fails, and FERRO says so, with its date. It never takes the place of a newer one.
- With `download.mirror_only`, FERRO asks the mirror alone. What it does not have is an error that
  gives the command to add it; what has to ask someone else (`ferro audit --vulnerabilities`, a
  registry of git) is refused, and says why. `ferro update`, `ferro outdated` and `ferro doctor` give
  the date of the catalog of Homebrew then: nobody else says whether there is a newer one.
- A mirror that does not answer is waited for 15 seconds, once, when something else may be asked.

Without these settings, nothing changes. A FERRO that does not know them (0.56 and before) refuses
`config.toml` once one of them is changed.

**On a machine that has nothing**, FERRO is in the mirror too:

```sh
mkdir -p ~/.local/bin && tar xzf /media/disk/mirror/ferro/ferro-linux-x86_64.tar.gz -C ~/.local/bin ferro
~/.local/bin/ferro config set download.mirror /media/disk/mirror
~/.local/bin/ferro update           # the catalogs of the mirror
~/.local/bin/ferro install ripgrep homebrew/jq
```

That `ferro` is what will check everything else, and nothing checks it: whoever can write on the disk,
or on the server, can put another one there. So make sure of it first, right before, where you have the
means to:

- on a machine that has a FERRO you trust, `ferro mirror verify /media/disk/mirror` reads it with its
  signature, and all the rest;
- without one, with a network and a tool that knows Sigstore, such as `gh`, that of GitHub:

  ```sh
  cd /media/disk/mirror/ferro
  gh attestation verify ferro-linux-x86_64.tar.gz --repo maxlestage/FERRO \
    --bundle ferro-linux-x86_64.tar.gz.sigstore.json
  ```

Both say that FERRO's CI built this file, and not that it is the last one. The `.sha256` beside it proves
nothing: whoever changes one changes the other. With neither, you trust the disk, and those who had it
in their hands. A FERRO that is there from before 0.57 does not know mirrors: `create` and `update` say
so when the one published is older than yours.

Do run `ferro update`: the `ferro` of the mirror has the catalog of the day it was built, which can
name other versions than those of the mirror. A published official catalog can be taken for 45 days
([why](../security/README.md#what-is-not-there-yet)). After that, a new machine keeps the one of its
`ferro`, and FERRO's own packages may be missing from the mirror. `show`, `verify` and that `ferro update`
say so, and what to do: `ferro mirror update`, on a machine that has a network. The catalog of
Homebrew has no such limit.

What is not in a mirror: the registries you added (their packages are; add the registry on the other
machine), the dependencies that Cargo downloads during a build, and the applications without a
digest.

An `update` keeps the files of before: a machine whose catalog is of last week still finds what it
names, until `--prune`. It can be stopped at any time, by a power cut too: a mirror names nothing
that it does not have whole, and until an `update` is finished it still gives what it gave before. Only one
FERRO writes a mirror at a time, where its disk has locks. Its names have no `:` nor capital letters,
and no link nor permission is needed: exFAT and FAT disks will do, but for files of 4 GB and more on
FAT, which are named as missing. `mirror.json` says what was asked for and what is there: no
address, no path, no name of a user or a machine.

The files of a system that is taken away go last, once `mirror.json` no longer names it. Stopped before
that, the mirror still serves all its systems; stopped in the middle, those that stay, and the next
`update` removes the rest. Which systems a file is for is noted before it is brought. FERRO does not know
it of a file brought by a FERRO of before that did not note it, until an `update` finds that each system of
the mirror needs it, or has another file for the same version. `--without-system` leaves the files it does
not know, and says how many: only `--prune` removes them.

### When something is no longer published

That is what a mirror is for: `ferro mirror update` goes on with what can still be had.

- **Homebrew's catalog**, for one of its systems or for all of them: the signed one that is in the
  mirror stays, and says what the packages are, with its date. A system whose catalog the mirror never
  had is left without Homebrew's packages, and the others are brought up to date.
- **FERRO and its catalog**: those of the mirror stay, once verified again.
- **A package**: its files stay, though nothing names them any more.

The exit code is 1 when a server did not answer, as it may the next time, and 0 when it answered that
there is no longer any.

`--prune` removes nothing at all as long as one of these cannot be had, or a package that the mirror
had, of a registry that is not here any more for instance: FERRO says which. `--without-system` still removes
what was only for that system. A mirror of what is
installed no longer asks for what is not installed on the machine that updates it: this is named
before you agree. To keep a package whatever is installed, name it.

## Versions side by side

```sh
ferro install go@1.26.3 --side-by-side   # beside the active go: go@1.26.3, gofmt@1.26.3
ferro versions go                        # * the active version, and those kept
ferro switch go 1.26.3                   # 1.26.3 becomes `go`; the other one go@<version>
ferro uninstall go@1.26.3                # remove a kept version
```

A package has one active version, whose commands have their names, and can keep
other versions beside it, each in its own directory, with its commands named
`<command>@<version>`: both can be used at the same time. `--side-by-side` installs
from a verified registry, under the same policies as any installation: the
precompiled binary of the version, or a build from source when it has none for this
machine (shown and accepted like any build, `-y` to accept it without being asked).
It touches neither the active version nor its commands. What the version needs and is not
installed comes first, as dependencies; when that would replace an installed package, or
cannot be planned, it is left out and named, with `ferro install <package>`. What was
[withdrawn](#withdrawn-versions), or needs it, is never installed for this: the reason is said
instead, with the package of another registry if there is one, and the rest comes. `ferro
switch` exchanges them: the kept version becomes active (its commands take the plain names, its record replaces the active
one) and the version active until then is kept under versioned names; a pinned
package is not switched, nor is one to a version whose files are gone, or that the
[policies](#ferro-policy-show--test---file-f--apply-file---force--clear) refuse today, although
they let it in: one without a build attestation, for example, now that they are required. This
holds for `ferro use --global` and for the packages of Homebrew, where the receipt of each
version says where that one comes from and whether it was built from source. Each of these steps is
in `ferro history`; `ferro rollback` leaves them out (they are undone by `switch` and `uninstall <name>@<version>`). Kept
versions keep their artifacts in the cache and are checked by `ferro doctor`; bundles
and profiles hold the active versions only. What a kept version needs counts as what the
active one needs: `ferro why`, `graph`, `verify` and `doctor` name it `tool@1.0.0`, and
`uninstall` refuses to remove it. When it is missing, the active version is not at fault:
`verify` says it in a note (`attention`) and `doctor` in a warning. A kept version that a
rollback, a snapshot or a profile makes active again is no longer kept beside.

## Versions per directory

```sh
cd ~/code/api
ferro use go@1.26        # this directory, and those under it, use go 1.26
cd ~/code/site
ferro use go@1.27        # this one uses 1.27
ferro use --global go    # everywhere else: the newest installed
```

`ferro use <package>[@<version>]...` chooses the version of a package for the
directory it runs in, and installs it if it is not installed. It writes it to the
`ferro.toml` of the directory, which is meant to be committed with the project:

```toml
[tools]
go = "1.26"          # the newest 1.26.x installed
ripgrep = "latest"   # the newest installed
```

A version is `latest`, or a version written as far as it matters: `1` is any 1.x.y,
`1.26` any 1.26.x, `1.26.3` that one, in its newest build when it has several
(`3.15.3+20261215` is one of them). FERRO 0.56 and earlier read neither a build nor a fourth
number (`25.0.5.1`): they refuse the whole `ferro.toml` that has one, with the other tools it
names. Write `3.15` or `25` in a file they read too. The newest installed version that answers is
used, a [withdrawn](#withdrawn-versions) one only when no other answers: FERRO then says it.
`ferro use go` (without a version) writes `latest`. A registry that is named
(`ferro use company/go@1.26`) is the one it comes from: the same version installed from another
is refused, with what to do. A `ferro.toml` holds for its
directory and every directory under it; where several apply, the nearest one decides,
package by package. The rest of the file is yours: `ferro use` changes one line, and the
version only on it; where `ferro.toml` is a link, the file it leads to.

| Command | Effect |
|---|---|
| `ferro use go@1.26` | Choose the version for this directory (`ferro.toml`), installing it if needed |
| `ferro use --global go@1.27` | Make it the active version: the one every directory uses unless its `ferro.toml` says otherwise. Nothing is written |
| `ferro unuse go` | Stop choosing here: the line goes from the nearest `ferro.toml` that has it |
| `ferro install` | Install the versions the directory asks for (a project just cloned). `--dry-run` shows them |
| `ferro current` | The versions this directory uses, and the file that asks for each; exit code `1` when one is not installed |
| `ferro which go` | The file `go` runs here |
| `ferro exec -- go build` (`ferro x`) | Run a command with the versions of the directory |
| `ferro exec go@1.25 -- go test ./...` | … or with the versions given, for this run only (installed if they are not, which is told on standard error). They come before the commands of the system |
| `ferro activate [bash\|zsh\|fish]` | Print the shell hook |

The versions are installed like any other, verified the same way: the first version
of a package is its active one, whose commands are in `bin/`; another one is
installed [beside it](#versions-side-by-side). `ferro versions go` lists them, and
`ferro uninstall go@1.26.3` removes one.

**The shell hook.** One line, once, makes the commands follow the directory:

```sh
eval "$(ferro activate bash)"     # in ~/.bashrc
eval "$(ferro activate zsh)"      # in ~/.zshrc
ferro activate fish | source      # in ~/.config/fish/config.fish
```

It also puts the commands of FERRO on the `PATH` (`~/.ferro/bin`, or
`~/.ferro/active/bin` once [isolated profiles](#ferro-profile-isolated-profiles) are
in use, which follows the profile in use), so it replaces the line that did. From
then on, `cd` into a directory whose `ferro.toml` asks for go 1.26 and `go` is go 1.26;
leave it and `go` is the active version again. Nothing stands between the shell and
the command: where a directory asks for versions that are not the active ones, FERRO
links their commands into a directory of their own (`~/.ferro/tools/<key>/`) and the
hook puts it on the `PATH` ahead of `bin/`. A command starts exactly as fast as
without FERRO. The hook itself runs before each prompt (in zsh and fish, as soon as
the directory changes too); it reads the `ferro.toml` files, the links of `bin/` and the list
of the installed versions that were withdrawn (`~/.ferro/state/withdrawn`, which the other
commands keep up to date; no file when there is none), never the database or a registry, and prints nothing when nothing changed: it costs
what starting a process costs, and under a millisecond more
([measured](../development/README.md#036-the-shell-hook)). A version that
is not installed is said once, with the command that installs it.

Without the hook (a script, a CI job, an editor), `ferro exec -- <command>` runs a
command with the versions of the directory.

A `ferro.toml` only chooses among versions you installed: reading one installs
nothing and runs nothing, so a directory you do not trust cannot make FERRO do
anything by its file. `ferro install` and `ferro use` are what install, when you run
them. FERRO remembers the `ferro.toml` files it has seen in use
(`~/.ferro/state/projects`), which is what lets `ferro upgrade` keep the versions
they ask for.

Each [isolated profile](#ferro-profile-isolated-profiles) has its own versions: a
`ferro.toml` chooses among those of the profile in use, and the
[policy](#ferro-policy-show--test---file-f--apply-file---force--clear) of that
profile applies to what `ferro use` and `ferro install` install, as to any
installation.

A `ferro.toml` is not a [`Ferrofile.toml`](#ferro-bundle): the first chooses versions
for a directory, among those installed; the second writes down a whole environment,
exactly, to reproduce it elsewhere.

## `ferro profile` (isolated profiles)

```sh
ferro profile create research --description "Experiments"
ferro profile switch research    # from now on (`default`: the default environment)
ferro profile current
ferro profile list               # * the one in use, then the saved environments
ferro profile delete research    # with everything it installed, its services stopped
ferro --profile production list  # one command in another profile, without switching
```

An isolated profile is a whole environment of its own, in `~/.ferro/envs/<name>/`:
its packages and their versions, its settings (`config.toml`, security included),
its registries, its policy (beside that of the machine), its history and snapshots, its services (named
`<profile>-<package>` for the service manager, so two profiles can run the same
package). Only the cache of verified artifacts is shared: an artifact is known by its
SHA-256. On [a disk that can clone files](#files-already-on-the-disk), the large files of
a package that two profiles have take their room once. The default environment is
`~/.ferro` itself. The profile in use is remembered; `~/.ferro/active` points at it, so that `~/.ferro/active/bin` on the
`PATH` (instead of `~/.ferro/bin`) gives the commands of whichever profile is in use,
and `ferro doctor` accepts either. The profile in use and the default environment
cannot be deleted. The name of a profile is made as that of a package is: small letters, digits, `-`…,
and no path. `FERRO_PROFILE` does what `--profile` does: a profile that is not there is refused.

## `ferro profile` (saved environments)

```sh
ferro profile save work          # the environment as it is, under a name
ferro profile use work           # make it the environment again
ferro profile use                # the Ferrofile.toml of the project you are in
ferro profile list               # the saved profiles; * the one in use
ferro profile diff [name]        # exit code 1 when the environment differs
ferro profile show [name]        # print it
ferro profile remove work        # forget it (the installed packages stay)
```

A profile is a bundle (see `ferro bundle`): packages at their exact versions,
registries and pins. `save` writes it to `~/.ferro/profiles/<name>.toml`, replacing a
profile of that name. `use` makes the environment what the profile says: its
registries added, its packages installed at their versions (each one a transaction,
undone by `ferro rollback`), pins set as it says, and the installed packages it does
not have removed; `--keep` keeps them, `--dry-run` shows the difference, `-y` accepts
builds from source. Without a name, `use`, `diff` and `show` take the `Ferrofile.toml`
of the current directory or of the nearest directory above: one environment per
project, versioned with it. The profile used last is marked in `ferro profile list`.

## `ferro history`

The last operations, most recent first (`--limit <n>`, 20 by default): number,
date, installation or removal (`brew-…` for the packages of Homebrew), package, version (and
the version it replaced), and
how it ended: `done`, `failed` with the reason, or `interrupted`. Rollbacks say which
operation they undid, and undone operations which rollback undid them.

## `ferro rollback [package] [--all | --transaction <id>]`

Undoes the last operation that is not undone yet; with a package, the last operation
of that package (whatever came after it); with `--all`, every operation of the last
command (an installation of several packages, an upgrade, a sync: the operations of
one command share a batch in the history), most recent first, each one planned again
just before it is undone; with `--transaction <id>`, that operation (its number in
`ferro history`), and with `--all` too, every operation of the command that did it. `--dry-run` shows what would happen. A version that was built from source is built again, after the same
confirmation as `install` (`--yes`), and also when the registry has published a binary of it since.

| Undone operation | What the rollback does |
|---|---|
| Installation of a new package | Uninstalls it |
| Installation over another version (`upgrade`, `install --force`) | Installs that version again |
| Removal | Installs the package again, at the same version |

Rolling back again goes further back in time: a rollback is never picked by
`ferro rollback` itself. To redo what a rollback undid, roll back that rollback by its
number.

A rollback is an ordinary transaction: the artifact comes from the cache, or is
downloaded again from its address, and is verified as always. When a policy or
`security.attestations` requires build attestations, those of everything `--all` would
install again are verified before anything is undone; otherwise, only those that were fetched
before are, so that a rollback works without a network. It is refused, with the reason, when
the package changed since the operation (undo the later operations
first), when what the package needs is not installed any more (it says what to install first), when the package is pinned at another version, when another package needs
the one it would remove, and for operations recorded by FERRO 0.3 or older, which
did not keep what they changed. Only what FERRO manages is restored.

`ferro switch`, and what is installed beside another version, are not undone by a rollback. When one
of them is what was done last, `ferro rollback` does not undo what came before in its place: it says
how to go back from it (`ferro switch tool 2.0.0`), and the number of the operation before
(`ferro rollback 1`).

What was shown is what is done. If another command changed the packages while the question was being
asked, a rollback, an installation and an upgrade stop before they change anything: ask again to see
the new plan.

For the packages and applications of [Homebrew](../homebrew/README.md#coming-back), the whole last
command is undone, dependencies included, with or without `--all`: one of its packages alone would
often not go with the others. What changes is shown and asked for (`--yes` accepts). What changed since,
or cannot come back, is left as it is and said, and the exit code is then `1`. When it is so of the
whole command, nothing older is undone in its place, however often it is asked: FERRO names the command
before it, to be undone with `--transaction <id>` (`further` in `--json`). The same goes for a
command that was interrupted before it changed anything. When it was undone already, and only that was
interrupted before the history said so, the history says it now and the command ends well (`finished`).
`--without <package>` (repeatable) leaves a package or an application as it is, and what
cannot come back without it, which is said: for one whose file the server refuses, for instance. What is
named there does not make the exit code `1`, what needs it does. Without an
argument, the last operation decides whose packages it is about; `--all` undoes both when the
last command changed both. What they did under FERRO 0.58 or before can be undone when it replaced
a version; for the rest, those did not write what was there before.

## `ferro audit [--deep] [package]...`

Checks the installed packages named, or all of them (for those of Homebrew, it is
[`ferro verify --deep`](../homebrew/README.md#what-is-checked)). At installation FERRO records
the SHA-256 of every file of a package (and the target of every link); the audit
compares the files on disk with it, and reports what follows. With `--deep`, it also
takes the formula of the package's registry for that version (signed, when the
registry is), verifies its artifact again (from the cache, or downloaded), extracts it
aside and compares its files with those on disk and with those FERRO recorded: a
change hidden in FERRO's own database too is a failure (`FERRO's database does not
match the artifact of its registry`). A package built from source is compared with
the database only ([`ferro reproduce`](#ferro-reproduce-package) builds it again and
compares); one whose registry no longer has its version is compared with the formula FERRO kept, and says so.

| Finding | Status |
|---|---|
| A file changed, missing, or not installed by FERRO | failure (exit code `1`); `ferro install --force <package>` puts the files back, or why it cannot |
| A package installed by FERRO 0.7 or older (no digests recorded) | warning: reinstall it with `--force` to make it auditable |
| Its version, or one kept beside it, [withdrawn](#withdrawn-versions) by its registry | failure if it is dangerous, warning if it is broken, with the command that remedies |
| Its registry removed, or no longer verifying | warning |
| Its signed registry has this version, with the same artifact | nothing to say, even if the keys of the registry were replaced since |
| Its signed registry no longer has this package, has neither this version nor a later one, or gives another artifact for it | warning, with the command that remedies |
| Its signed registry has only a later version | warning if the registry delegates packages, since [another key could have published it](../security/README.md#what-a-delegated-key-can-do) (also for the versions kept beside), or if its keys were replaced since; otherwise nothing: it is out of date |
| Installed from an unsigned registry while `security.require_signatures` is on | warning |
| Installed from a formula file | warning: nobody vouches for it but you |
| Built from source | noted |
| What Python compiled of a module of the package, in `__pycache__` | noted, with how many are not verified, and how to be rid of them. Only a file as Python writes it by itself, that names the size and the time of the module beside it; any other is not installed by FERRO |
| A text that the formula [adds](../formulas/README.md#installfile) is another one in the registry now | warning: `ferro install --force <package>` puts it in place |

Each line shows the provenance of the package: `community (signed by ed25519:…),
precompiled, from its repository` (or `from crates.io`, or `from go.dev, not its
repository`: see [provenance](../formulas/README.md#provenance)), then, when the build
attestation of its artifact was verified at installation, `attested: built by
<workflow> at <commit>` (see [build attestations](../formulas/README.md#build-attestations)). `--json` gives the files and the provenance in full. A package
restored by `ferro rollback` is recorded without a signing key: it comes from the
formula FERRO kept, not from a registry.

## `ferro audit --vulnerabilities [package]...`

The vulnerabilities known of what is installed, by FERRO and by Homebrew, dependencies
and old versions kept beside included. Packages given by name come with what they need.
What needs what, and why a package is there, are the links of [`ferro
graph`](#ferro-graph-package---reverse---tree---format-dotmermaidjson); an old version kept
beside has the needs of its own receipt, and is written `openssl 3.0.1`. An application is
written `zed (application)`: a package can have its name.
It does not look at the files: that is `ferro audit` without the option, which asks
nothing of anybody.

```
less 710 (Homebrew), asked for
    CVE-2026-145754     medium    less before 713 mishandles escape sequences. less -R is intended to…
        said to be corrected in 713, which nothing proves; there is no newer version here
    not known: 3 of 5, mostly the project does not confirm that they are corrected
openssl@4 4.1.1 (Homebrew), there because git → openssl@4
    CVE-2026-120664     high      Quadratic RFC 3779 Path Validation Cost on Non-Canonical IPAddrBlocks…
        corrected in 4.1.2; there is no newer version here
    not known: 191 of 210, mostly they are corrected in other branches
Checked in part: how many of the vulnerabilities of their project, at any version, they may have or not (`--json` tells which, and why)
    curl 8.24.0 (Homebrew): 253 of 272, mostly they are corrected in other branches
    xz 5.8.5 (Homebrew): 4 of 6, mostly the version that corrects them is not given
Not checked: nothing can be said about these
    no public project is known that has its versions: bzip2, readline
    the service knows no vulnerability of its project, at any version: libxcrypt
    none of the entries about its project tells whether its version has it: brotli, git, zstd
9 package(s) checked: 18 vulnerabilities known, in 6 of them. 9 checked in part: 637 vulnerabilities they may have or not. 20 not checked.
From https://api.osv.dev, asked on 2026-12-23 19:41:58 UTC.
```

What is affected comes first; of the other packages, one line each at most. The
vulnerabilities on which the sources disagree are named when they are three or fewer, and
else counted ("their sources disagree on CVE-2026-22816, CVE-2026-22865"), also for a
package that is not checked: a page of the project often settles one. Each
vulnerability has its identifier (the CVE when there is one; the others, GHSA or OSV, are
in `--json`), its severity, a line of summary, and the version that corrects it when that
version is itself proved not to have it (`fixed`). When none is, those that are given are
told as such: "said to be corrected in 713, which nothing proves" (`said_fixed`). Then
comes what is known of the newer version there is. It may have it or not: "whether the
upgrade to 5.8.5 has it is not known" (`corrected_by_upgrade` is `null`, and
`upgrade_is_said_to` is `true` when that version is not older than a correction that is
said). The severity is the word the entry gives, or else the one the CVSS specification
gives to the vector of the entry; without either, it is `not rated`.

The command advised at the end names the packages an upgrade corrects, and apart those it
is only said to. A package of Homebrew is written `homebrew/jq` there (`called`) when
FERRO has a `jq` of its own, since `jq` alone is FERRO's. A package that `ferro upgrade`
would not move, because it is pinned, disabled or refused by a policy, is said to stay at
its version (`held`), and is not in that command. Neither is an old version kept beside
the one in use, which no upgrade replaces: what removes it is said (`ferro brew cleanup`,
or `ferro uninstall jq@1.7.1` for one of FERRO).

RustSec also has entries that are no vulnerabilities: a crate is `unmaintained`, a part of
it is `unsound`. They are told apart (`notices`), and do not change the exit code.

| Exit code | Meaning |
|---|---|
| `0` | No vulnerability is known of what was checked; there may be notices. Packages may not have been, or only in part: see `not_checked` and `checked_in_part` in `--json` |
| `1` | It could not be done (no network, an answer that cannot be read, a package that is not installed): nothing is said |
| `3` | Vulnerabilities are known |

**What is sent.** [OSV](https://osv.dev), a public service of Google, is asked about the
projects of the packages (`https://github.com/curl/curl`), only when this command is run.
A project is asked for under the names it is known by: its repository and the copies of
it, its package in the registry of a language, and for a program written in Go its
module, with the names of its later lines (`github.com/goreleaser/goreleaser/v2` to
`/v12`), whichever is installed.
It is told their names, and so what is probably installed; not the versions, which are
compared on your machine. The names of the packages of your own registries, of taps and of
formula files are not told to it. `ferro config set security.advisories <address>` asks another
service that answers as OSV does.

**The answers are kept 24 hours** in the cache, and used again without a network. Later,
without a network, the command fails and says when the last answers were given. An
answer in which something could not be read is not kept. They do not count in the size of
the cache of artifacts (`cache.max_size_mb`); `ferro cache clear` removes them.

**A package that is not checked is said not to be**, with the reason (`reason` in
`--json`): no public project is known that has its versions; the service knows no
vulnerability of its project, at any version, which may mean that nobody follows it; none of its
entries tells whether this version has it; its receipt is damaged, and nothing else says
where it comes from. When Homebrew is turned off, the command says that its packages
were not looked at (`homebrew` in `--json`). Every other Homebrew of the machine is read
too: one of another user or for another processor, and one FERRO could use but does not,
such as `/usr/local` on a Mac that has `/opt/homebrew`. When one cannot be read, the
command says that its packages were not looked at (`other_homebrews`).

**A version is said to have a vulnerability, or not to have it, only with a proof**, which
`--json` gives in `because`. Without one, it is unknown, and said to be.

- It **has it** (`vulnerabilities`) when an entry lists that very version (`listed`), or
  gives a range that holds it (`within`, with who gives the range: the project, another
  advisory, the NIST, or the text of the entry), and no other source ends its own range on
  the branch of this version. Against the project, only the project does that.
- It **does not have it** (`clear`) when all of this holds:
  1. the project itself, or the advisory it published, gives a correction on the branch
     of this version, and the version is that one or a later one (`corrected_in`); or it
     says that the vulnerability came later in that branch (`before_start`);
  2. no source, whichever it is, has the version in a list or in a range, nor the
     correction that is the proof;
  3. everything the entries say of the vulnerability was understood.
- Else it is **unknown** (`undecided`), for one of these reasons:

| Reason in `--json` | What it means |
|---|---|
| `no_correction` | The entry says "up to 1.2", and not which version corrects it |
| `not_confirmed` | It is said to be corrected, by others than the project |
| `other_branches` | The project corrects its branches apart, and nothing is said of this one |
| `commits_only` | The corrections are commits: which versions have them is not said |
| `robots` | Only OSS-Fuzz reports it, for the versions it tried |
| `not_read` | A part of the entry is not understood, or one source says both that this version has it and that it was corrected before it |
| `start_not_confirmed` | It is said to have started later, by others than the project; or by the project, which gives there the first version of a branch, or says that older ones were not looked at |
| `disagreement` | One source says that this version has it, or that its correction does; another one ends its range before it, on its branch. `sides` tells who says what |
| `other_numbers` | The numbers may be those of another product |
| `list_only`, `nothing_stated` | Versions are listed, and may not be all; or none is given |

The NIST, Bitnami, the distributions, other advisories and robots can accuse a version;
they never clear it. At most, one that ends its range on the branch of the version makes
the wider range of another one doubtful, and the version is unknown. The word
of the project is an advisory in its own repository on GitHub, or an entry of the
authority that numbers its vulnerabilities (`openssl` for OpenSSL, not for Node.js). That
a version is in no list proves nothing: no entry of OSV says that its list is whole.

Two cases show why. Django gave corrections from 5.2 on, and wrote that older series "were
not evaluated and may also be affected": 5.1 is unknown. It corrected CVE-2026-15830 in
5.2.18, 6.0.9 and 6.1.2, and its entry leaves the last one out: 6.1.1 is unknown, though
it comes after 6.0.9.

**When the sources disagree**, `sides` in `--json` gives the version they disagree on
(`about`: this one, or the correction that would have cleared it) and what each says of
it, in `affected` and `not_affected`: the entry, who says it (`by`: `project`, `advisory`,
`nist`, `bitnami`, the `text` of the entry or its `list` of versions) and its range.
Neither side is always the right one:

- CVE-2026-7210, for Python 3.12.16. The NIST has every version before 3.13.14; Bitnami
  ends the range of 3.12 at 3.12.14, and so does the changelog of Python.
- CVE-2025-12781, for Python 3.13.18. The NIST ends the range at 3.13.10; Bitnami has every
  version before 3.15.0. What the project published deprecates the behavior and does not
  change it: 3.13.18 still has it.
- CVE-2026-27876, for Grafana 10.0.0. The NIST has every version before 11.6.0, which are
  those that do not have it: Grafana says "11.6.0 to 11.6.14", and that "11.5 and below are
  not affected".
- CVE-2026-9256, for nginx 1.24.0. Bitnami ends the range there; the NIST goes on to
  1.30.2, and nginx.org says that 1.24.0 is vulnerable.

**Unknown is the most frequent answer**, and says nothing against a package: most of these
entries are old, and what clears them is often the word of the NIST alone. Of the
vulnerabilities known of the 200 packages of Homebrew installed the most, at their newest
version, about 9 in 10 are unknown. 64 of these packages are checked, 54 of them in part,
and 35 of the 123 of FERRO's own registry.

**The totals of `--json`** count each package once: `checked` is the sum of `vulnerable`,
`checked_in_part`, `nothing_known` and `left_out.packages`, and `not_checked` has the others.
`with_entries_not_compared` counts the packages checked of which something is unknown,
those that are vulnerable included, and `with_notices` those that have a notice. For a
package, `known` is the number of
vulnerabilities of its project, `not_compared` how many are unknown, and `unreadable` how
many answers were no entries.

**Only some of them**: `--severity high` leaves out those rated lower, and never one that nobody
rated; `--fix-available` leaves only those that a published version corrects, or is said to, and
`--no-fix-available` the others. What was left out is counted (`left_out` in `--json`, where
`packages` has those that have no other one), and does not change the exit code:

```sh
ferro audit --vulnerabilities --severity high --fix-available
```

`--brewfile`, or `--brewfile=<file>`, looks at the packages a Brewfile lists, among those that are
installed: the others are named, and left out.

`--json --as-homebrew` gives the packages of Homebrew alone, in the form of `brew vulns --json`,
for the programs that read it. It exits with 1, and not 3, when there are some.

What the answer is worth depends on the entries, which are not all precise:

- A vulnerability nobody described yet, or not in OSV, is not found; nor is one of a
  library copied into a package, or of the packages a language installs (npm, pip).
- When a project keeps old branches and all the entries name only the correction of the
  newest, the old branch is listed even if it was corrected too. So is a version from
  before the vulnerability, when no entry says since when.
- Which branches a project has is seen in its entries: a project that never gave the
  corrections of two branches is taken to have one.
- OSV files an entry about several repositories under one of them only. FERRO asks about
  the others it knows of, for the projects where it was seen to matter; an entry about a
  project may still be out of its reach.
- What only the text of an entry says is read by the service, not by FERRO: when its
  bounds forget a branch, so does the answer.
- A program written in Rust or for Node.js may have entries under its name in the
  registry of its language. When FERRO does not know that name, it says that nothing was
  asked there (`not_asked`). It does not say it of programs written in Python.
- `gdb` is not compared: the entries of the repository it shares with binutils have the
  numbers of binutils.
- The applications (casks) of a Homebrew that FERRO does not use are not listed.
- What a patch of the Homebrew formula corrects is left out, when the formula says so
  (`patched` in `--json`).
- Reports of robots (OSS-Fuzz) that nobody confirmed are listed apart, and do not change
  the exit code.

## `ferro verify [package]... [--package <name>] [--deep] [--run]`

The proof of what is installed and of its state, for every package or those named:

| Checked | Without `--deep` | With `--deep` |
|---|---|---|
| Every file | against the SHA-256 recorded at installation | also against the artifact of its registry, verified again (from the cache, or downloaded), so a change hidden in FERRO's database is found |
| Files missing, files not installed by FERRO (but what Python compiles for itself in `__pycache__`, which is noted as not verified) | ✓ | ✓ |
| Its commands on the `PATH` lead into it | ✓ | ✓ |
| Its dependencies are installed | ✓ | ✓ |
| Its registry still trusted with the keys it was signed with, its policy | ✓ | ✓ |
| Its build attestation | as recorded | verified again, and compared with the one recorded (repository, commit) |

```
FERRO VERIFY
26 packages checked
24 verified
1 modified
1 missing file

✗ example 1.2.0 (14 files)
  modified: bin/example
    expected: 9f2c41d0…
    actual:   47e7b913…
  missing: share/example/config
Action: review recommended
```

Each package is `verified`, `modified` (exit code `1`) or `attention` (intact, but its
trust, a quarantine or a version kept beside it deserves a look). `--json` gives every expected and actual
digest.

`--run` also runs the test commands of the formulas (`jq --version`), once the files are
verified, and looks at the processor each program is made for. Installing a package runs
none of them. The programs are those of others, so they run as
[`formula check --run`](#is-a-registry-ready-to-be-published) does: isolated, with only the
packages of FERRO and the directories of the system in the `PATH`. A command that fails, that
is not one of the package, or a program for another processor gives the exit code `1`. A
package whose files were changed, or that is in quarantine, is not run, and counts as one to
look at. So is one that its registry [withdrew](#withdrawn-versions) as dangerous, or that needs
such a one, however deep: the reason is given (`withdrawn` and `not_run` in the JSON). One that
was withdrawn as broken is run, and told (`notes`).

## `ferro sbom [package]... [--format spdx|cyclonedx] [--output <file>]`

What is installed, as a bill of materials (SBOM): the file a customer, an auditor or a
scanner asks for. Everything, FERRO's packages with those of Homebrew and its
applications when FERRO takes care of them; or the packages named (`node`, `homebrew/jq`,
`node@22.11.0`), with all they need.

```sh
ferro sbom --output machine.spdx.json                       # SPDX 2.3
ferro sbom --format cyclonedx --output machine.cdx.json     # CycloneDX 1.6
ferro sbom jq                                               # shown, for jq and what it needs
```

Both are JSON. SPDX 2.3 rather than 3.0, which is another format: tools that read 2.3
still refuse it (osv-scanner 2.8 does). CycloneDX 1.6 rather than 1.7, whose additions
would be of no use here. Some tools choose the format by the name of the file:
`*.spdx.json`, `*.cdx.json`.

| For each package | Where it comes from |
|---|---|
| Name, version, asked for or not | FERRO's database; the receipts of Homebrew. All the versions that are there |
| Dependencies | The links of [`ferro graph`](#ferro-graph-package---reverse---tree---format-dotmermaidjson). Those of a receipt of Homebrew that does not say them come from its catalog, and those of an old one may not all be direct: both files say it, package by package |
| Address downloaded, SHA-256 | Recorded by FERRO when it installed it, after checking it. For a package `brew` installed, what `brew` noted, if it did. For a package built here, those of its sources |
| Licence | As its formula declares it, if it is an expression of SPDX; otherwise `NOASSERTION`, with the text as a comment (a name, in CycloneDX). FERRO reads no licence and concludes nothing |
| Package address (purl) | `pkg:brew/…` for Homebrew; `pkg:cargo/…` or `pkg:npm/…` for a file of these registries; else `pkg:generic/…` with the address and the SHA-256: the specification has no type for FERRO's registries |
| Supplier | Homebrew, for what it compiled itself; not for a package of another source (`acme/tools`). Not known otherwise |
| Sources | For a package of Homebrew, the bill of materials it carries (`sbom.spdx.json`; the oldest have none): the address of the sources it was compiled from, with their SHA-256, or the tag and the commit of a repository; and the patches. Homebrew lists only the patches that have an address: the others, in its repository or in the formula, are named from the formula the package carries, with what each corrects (`CVE-…`), and so are the other sources it takes. For one of FERRO, its repository, and the commit its verified attestation names |

Only what FERRO knows is there. What it does not know is said to be unknown in the way of
each standard: `NOASSERTION` in SPDX, where `NONE` means that there is nothing;
left out in CycloneDX, or listed in `compositions`. So a package that needs nothing, one
that needs something that is not installed, and one whose needs are not recorded are told
apart; and so are a package compiled here, one that was downloaded, and one whose receipt
is damaged. An application installed by an older FERRO has no address: it was not recorded.
A repository has the address SPDX gives it, `git+https://…@<commit>#<path>`; the fonts
taken from a branch have its name, as the commit is not recorded.

A Homebrew of this machine that is not in the file is said to be there, by the file itself,
on the error output, and in the JSON of `--json --output` with its path and the reason
(`homebrew_left_out`): FERRO does not take care of it, it belongs to another user, or FERRO
has packages of its own.

What a package was itself made of (the libraries compiled into a program) is not
listed, and both files say so. And few databases of vulnerabilities know packages by their
address at Homebrew or by a file (grype and osv-scanner find nothing in a curl of 2020
written so): a scanner that finds nothing in this file has not proved that there is
nothing.

FERRO does not write your home directory, your login, the name of the machine, nor the
names you gave to your registries. Addresses are left out when they are visibly not
public: this machine, a server without a domain or known by a number, a mirror of
Homebrew, one with a password. For what does not come from the registries of FERRO or
Homebrew, also: a server with `internal`, `corp`, `lan`, `local`, `home`, `private` or the
like in its name, in `home.arpa` or `ts.net`, or with a port; a query (`?token=…`); and an
address or a text with your login, whatever its case. FERRO says which packages lost
something. **It cannot recognise an internal server with an ordinary name**
(`git.acme.com`), nor a private repository on a public one. The names of all your packages
stay, those of a private registry too, and the sources of Homebrew they come from
(`acme/tools`): read the file before you give it.

The same state gives the same file, but for the date and the identifier, which is made
from the content and the date. With `SOURCE_DATE_EPOCH` set (seconds since 1970), the
file is identical. `--output` replaces a former bill of materials of FERRO in one step
(the one a link leads to, and not the link), and no other file; it writes straight into a
pipe (`>(gzip > x.gz)`), and `-` or `/dev/stdout` shows it. A file that cannot be written
whole is an error. Nothing is changed, and nothing asked of the network.

## `ferro reproduce <package>...`

Does a source always give the same package, and is the installed one what its source
gives? FERRO builds the package twice from the same source, verified as always, in a
directory apart, and compares the two results file by file: names, contents,
permissions, links. Nothing is installed. When the package is installed and was built
from that same source, it is then compared with the new build.

```console
$ ferro reproduce tree --yes
  tree 2.3.2 (official), built twice from source and compared; nothing is installed
…
✓ tree 2.3.2 is reproducible: two builds gave the same file
  source: https://gitlab.com/OldManProgrammer/unix-tree/-/archive/2.3.2/unix-tree-2.3.2.tar.gz
          SHA-256 513a53cb…, verified
  made to differ on purpose, to see that it changes nothing:
    directory: …/tmp/reproduce-30086/build-a/sources / …/tmp/reproduce-30086/build-b/sources
    time: 2026-12-23 16:34:35 UTC / 2026-12-23 16:34:38 UTC
    parallel jobs: 2 / 1
  note: tree holds the path of its build (/ferro/build): the same for every build isolated by bubblewrap, another one elsewhere
✓ the installed tree 2.3.2 is what this source gives, file by file
```

It takes the packages and the formula files `ferro install` takes, if they have a
`[source]` and a `[build]`, even when the formula has a precompiled binary for this
machine. An installed package that was built from source is taken in its installed
version, with the formula it was built from; so is a version kept side by side, when it
is the one asked for (`ferro reproduce tool@2.0.0`). The commands are shown and accepted first,
the builds isolated, exactly as [for an installation](#builds-from-source); `--yes`
accepts them.

What is made different for the two builds, because it should change nothing: the
directory on the disk, the time (by two seconds at least, and never by days: the dates
in a `.zip` are of two seconds, so FERRO waits for that long), the number of parallel jobs
(half of `build.jobs`, or 2 instead of 1), and the order in which the disk lists the
files of the sources where the file system lets it (not ext4, which sorts them its own
way: the report names the order only when it did change). What FERRO makes the same for
every build is in [builds from source](../formulas/README.md#the-same-conditions-for-every-build).
Neither build finds what the other one wrote: only downloaded crates, checked against
their SHA-256, are common to them. That is less sure on macOS (both can write in the
private directories of the user under `/var/folders`) and without isolation (anywhere):
the report says so.

A difference is explained when that can be shown: what a cause accounts for is put aside
in both files, and it is given as the only one if nothing else is left. When it is not
certain, no cause is given.

| Cause | Shown when |
|---|---|
| The path of its build directory | each file holds the path of its own build, the same directory at the same place |
| The time of its build | each file holds a moment of its own build: a date, a time of the day, seconds since 1970, as text (written the same way in both), as a number or in a `.zip`, `.jar` or `.whl`. Digits after a time are its fraction only when there are as many as programs write (3, 6, 9, or 7 after a point) |
| A temporary file of the compiler | `cc7Qx2Lp.o`, `rustc4dF9kQ/`: names taken at random, right after the temporary directory of the build, or the name of a file among the symbols of a Linux program |
| The build identifier | the build ID of a Linux program, the UUID and the signature of a macOS one, which the linker makes from the rest |
| An order | a text with the same lines, in another order; never for a program |

Otherwise FERRO says it cannot tell, and shows where the first difference left is (the
line, or the byte and the section of the program) with what each file has there.

What the build was made with is shown when something differs (always with `--json`): the
system, the compiler, the linker, the build tools and their versions, the variables that
count, the FERRO packages its formula depends on (with a digest of their files), the
names of your settings of Cargo, the number of parallel jobs. It is written down with every package built from
source, so an installed package that is not what its source gives now says what changed
since. Another tool the build may use (Python, Perl, `pkg-config`…) is not written down:
FERRO says what it compared, and no more.

| The installed package is | Meaning |
|---|---|
| what this source gives | the same files, to the byte |
| changed since it was installed, or in quarantine | some of its files, or their permissions, are no longer those FERRO installed (`ferro verify`), or a directory was added; said before anything else |
| not proved: only what two new builds differ by | its files are those of the second new build, or differ by the same causes, or by bytes that are not the same for the new builds either |
| not what this source gives here now: what FERRO wrote down is not the same | what changed is named, the number of jobs included; whether it is the reason is not proved |
| not proved: and not only by that | it differs in files that the new builds do not agree on either, and elsewhere in them |
| not what this source gives here now | what FERRO wrote down is the same, two new builds agree, and its files are others |

**To publish what you compiled**, `--pack <directory>` writes the package there as an archive,
`<name>-<version>-<os>-<arch>.tar.gz`, once both builds gave the same files; nothing is written
when they did not. The archive holds the files of the package, the texts of its licence and
`SOURCE.txt`, which names the source and its SHA-256. The same files give the same archive,
to the byte. [`ferro formula binaries`](#archives-you-compiled) then writes in the formula where
it is.

The installed package is compared only with builds of the formula it came from: not when
you give a formula file or a formula of another registry, nor when its commands, files or
dependencies changed since. The report says why.

A package built by a version of FERRO older than this command has no such record, and was built in other
conditions: it may well differ, and FERRO says so. Building it again once
(`ferro install --force --build-from-source <package>`) settles it.

Notes tell what the comparison cannot see: a file that holds the path of its build (the
same for every build isolated by bubblewrap, another one elsewhere), the date of the day
(when the source is of today too, FERRO says that it cannot tell whose date it is) or the hour and minute of its build, or a directory of your home (that of a toolchain). The logs of the builds are kept in
`~/.ferro/logs/reproduce-1-<name>-<version>.log` and `reproduce-2-…`, until
`ferro clean --deep`. Exit code `1` when the two builds, or the installed package, are not
the same. When a build fails, the packages that follow are not built, and `--json` gives
the reports of those before it.

## `ferro quarantine <package> [--reason …]`, `inspect`, `restore`, `list`

For the packages of FERRO's own registries; `ferro brew unlink` takes the commands of one of
Homebrew off the `PATH`.

```sh
ferro quarantine inspect tool     # a deep verification and the provenance, changing nothing
ferro quarantine tool             # keep it from running
ferro quarantine list
ferro quarantine restore tool     # its commands and permissions back
ferro install --force tool        # or: installed again from its registry, which ends it
```

A package that is no longer what was installed is kept from running until it is
looked at, with what FERRO can do with the rights of the user: its commands are taken
off the `PATH`, the execute permission is taken away from its files, its service is
stopped. An incident report (the verification, what was changed, why) is written in
`~/.ferro/quarantine/` and kept in the database before anything is touched: one that is stopped
in the middle can still be restored. `ferro doctor` and `ferro verify`
show the packages in quarantine. It is a guard, not a prison: a copy of the program
run by its full path, or given its permission back by the user, still runs.
`restore` puts the commands and permissions back and says if the files still differ;
installing the package again replaces its files and ends the quarantine.
`ferro doctor` and `ferro verify` say when one can still be run all the same, stopped halfway or given
back by hand: `ferro quarantine tool` again ends what was begun.

## `ferro watch [package]... [--interval 5] [--once] [--quarantine]`

The installed packages of FERRO's own registries kept under watch, as long as it runs (Ctrl-C
stops it):

```
Watching 26 packages, every 5 s (Ctrl-C stops).
12:57:50  jq             modified   jq (SHA-256 39ade82833ee…, installed b1c22172dd30…)
12:57:50  ripgrep        unexpected extra.txt
12:57:54  jq             restored   jq
```

The first look digests every file, as `ferro verify` does; the next ones digest
again only the files whose size, time of change or permissions changed. Reported,
once each: a file whose SHA-256 is not the one recorded at installation
(`modified`), a file gone (`missing`), a file FERRO did not install (`unexpected`),
a file put back as it was (`restored`), a command that no longer leads into its
package (`command`), and packages installed, upgraded or removed meanwhile.
`--once` looks once and stops, with exit code 1 when a file is not what was
installed. `--quarantine` puts a package whose files change in quarantine at once
(see below). `--json` writes one event per line.

## `ferro env [show | export | diff]`

The environment variables FERRO gives a shell in a directory, each with its reason:

```sh
ferro env                              # show: PATH entries, variables, versions
ferro env export --format fish         # sh, bash, zsh, fish, dotenv or json
ferro env diff                         # against this shell: exit code 1 when it differs
ferro env diff --dir app --with api    # between two directories
```

FERRO sets few variables: `PATH` (the directory of the versions a directory asks
for in its `ferro.toml`, then its own commands, `bin/` or `active/bin`), and
`FERRO_HOME` and `FERRO_PROFILE` when they are in use. `show` also lists the
versions the directory asks for and the variables the services of installed
packages run with. `diff` against the shell tells a directory missing from its
`PATH`, one that comes after directories holding commands of the same name (those
run instead), and a variable missing or different; between two directories, the
versions they ask for and what FERRO puts on their `PATH`.

## `ferro conflict [package]...`

What stands in the way, found and explained, each with what would settle it:

| Kind | Meaning |
|---|---|
| `command` | a command claimed by two packages, or one a package to install would take from another |
| `shadowed` | another program of the same name earlier on the `PATH` runs instead |
| `link` | a command that leads outside its package, or is gone |
| `dependency` | a dependency missing, or at a version its dependent does not accept |
| `pin` | a pin that holds a package below what another needs |
| `registry` | an installed package whose name now exists in several registries |
| `plan`, `policy` | what would stop the installation of the packages given |

Without packages, the installed ones of FERRO's own registries are checked; with packages, also what
installing them would meet, before anything is downloaded. Exit code 1 when there
is a conflict.

## `ferro doctor [<check>]... [--fix [--yes] | --report [<file>] | --list-checks]`

Checks FERRO and its environment, and says what to do about each problem. Exits with
`1` when something is broken; warnings do not fail it. With the names of some checks
(`ferro doctor PATH links`), only these are told; `--list-checks` gives the names.

| Check | What it looks at | Correction |
|---|---|---|
| system, directories, configuration, database | FERRO itself | missing directories created |
| `PATH` | `~/.ferro/bin` on the `PATH` | advice (your shell profile is yours) |
| registries, taps, signatures | readable, signatures holding, none expiring within 14 days | advice |
| withdrawn | installed versions that their registry [withdrew](#withdrawn-versions): failure if one is dangerous | advice: FERRO takes none of them away |
| packages | files present, every command leading to them | installed again (`install --force`), or why it cannot be |
| followed | installed packages [whose registry](#a-package-stays-with-its-registry) gives nothing of them any more, without having withdrawn them (only when there are some) | advice |
| projects | installed packages of the registries whose project is [archived or gone](#when-a-project-is-archived-or-gone) (only when there are some); always a warning | advice: they work, and FERRO takes none of them away |
| leaving | installed packages and applications of Homebrew [on their way out](#when-a-package-is-on-its-way-out), or that this is not known, for want of its catalog (only when there are some); always a warning | advice: they work, and FERRO takes none of them away |
| missing | what installed packages and applications of Homebrew need, and is not here (only when there are some) | advice: `ferro brew install` |
| links | links in the prefix of Homebrew that lead nowhere (only when there are some) | advice: `ferro brew cleanup` |
| shell | the commands of Homebrew's packages are not on the `PATH`, or come after those of the system that have the same names, or `brew` is another one (only when it is so) | advice: `ferro brew shellenv` |
| unlinked | packages of Homebrew whose commands are not in the prefix, though nothing keeps them out of it (only when there are some) | advice: `ferro brew link` |
| libraries | programs of Homebrew's packages that may not start, a library they load not being here: see [`ferro brew linkage`](../homebrew/README.md#the-libraries-that-programs-load) (only when there are some) | advice: `ferro brew upgrade`, or `ferro brew reinstall` |
| conflicts | a command of FERRO hidden by an earlier directory of the `PATH`, or installed twice (by another tool) | advice |
| unmanaged | files in `bin/` no package of FERRO put there | none: they are yours, FERRO leaves them |
| dependencies | installed packages, and versions kept beside them, whose dependencies are not installed (a warning when only the kept ones miss them) | the missing ones installed |
| architecture | commands built for another system or processor (ELF and Mach-O headers, universal binaries) | installed again |
| permissions | files of FERRO writable by group or others, or set-user/set-group | write access and those bits taken away |
| leftovers | directories of packages FERRO no longer has, service files of packages that are gone | removed |
| disk | space left where FERRO lives (under 1 GB: warning, under 200 MB: failure) | advice (`ferro cleanup --all`) |
| transactions | operations that never finished, leftovers in `tmp/` | `ferro cleanup` |
| recovered | files an interruption left that could not be put back, or that `install --force` took the place of, kept in `~/.ferro/recovered` | advice (they are yours to look at) |
| build tools, build isolation, services, cache | what builds and services need | advice |

`--fix` shows every correction FERRO can apply, asks once (`--yes` does not ask),
applies them and checks again. Each package is installed again on its own: one that
cannot be is named with the reason and what can be done, and the others are repaired. It never removes a file FERRO did not install, and
packages that would be built from source are not built without `--yes`. `--json`
gives the checks (with `fix`), and with `--fix` what was applied before and after.

`--report` writes a text for someone who helps you (`ferro-report.md`, or the file you
name; `-` shows it): the version of FERRO and of the system, the settings you changed,
the checks, the packages of FERRO and of Homebrew with why some stay as they are, the
last 20 operations and the last 40 warnings and errors of the log. FERRO sends it to
nobody. Left out: your home directory, your login, the addresses (only the name of
well-known public servers is kept), your own registries and sources, and the names of
what comes from them. What is left can still say something of you, such as the name of
a file FERRO does not know: read it before you give it. A file that is no report of
FERRO is never replaced.

## `ferro why <package> [--tree | --reverse]`

Why a package is installed: asked for or as a dependency, when and by which
operation, its pin, what needs it directly, whether anything you asked for needs it
(if not, `ferro autoremove` removes it, or the reason why it stays), each chain from a
package you asked for, or that nothing needs any more,
down to it (`git → curl → openssl`; for a package of Homebrew, the shortest from each,
applications included), what it needs, every installed package its
removal would break, where it comes from (registry, signature, origin, attestation)
and its commands. `--tree` draws what it needs, `--reverse` what needs it; a package
already drawn is marked instead of repeated. `--json` gives everything.

## `ferro graph [package]... [--reverse] [--tree] [--format dot|mermaid|json]`

All that is installed and what needs what: FERRO's own packages, those of Homebrew
(`(homebrew)`) and its applications (`(homebrew cask)`). With packages, only these and
what they need; `--reverse` shows what needs them. It only reads: nothing is changed
and nothing is asked of the network.

```
$ ferro graph
6 packages (2 of FERRO, 3 of Homebrew, 1 application of Homebrew): 5 asked for, 1 link

bat 0.27.0
ripgrep 16.0.0
fsw 1.3.9  (homebrew)
jq 1.8.2  (homebrew)
└── oniguruma 6.9.10
font-hack 3.003  (homebrew cask)

On their way out
  fsw  deprecated since 2026-01-04: it is no longer maintained; it will no longer install from 2027-01-04; fswatch replaces it
```

A graph of more than 40 lines is not drawn: each package nothing needs has one line,
with what it needs itself and how many packages that makes in all. `--tree` draws it
whatever its length. What stands out follows, if there is something:

| Part | What it holds |
|---|---|
| Shared | The packages that several others need directly, the most needed first |
| Nothing needs them any more | What `ferro autoremove` removes, the same list, then what it leaves and why (nothing of a Homebrew that FERRO [does not take care of](../homebrew/README.md)) |
| Not installed | What an installed package needs and that is not there |
| At a version that is not accepted | A requirement (`library <2`) the installed version does not meet |
| In a circle | Packages that need each other |
| On their way out | Deprecated or disabled by Homebrew, with the day, the reason and what replaces it; or gone from Homebrew's catalog, or [withdrawn](#withdrawn-versions) or no longer offered by the registry it came from |

A Homebrew whose packages are not in it is named, with the reason (`homebrew_left_out` in
the JSON), as `ferro sbom` does.

A [version kept beside](#versions-side-by-side) the active one is drawn when it needs
something or was withdrawn, as `tool@1.0.0` (`beside` in the JSON).

It is worked out on all that is installed, then shown for the packages named: a
missing one is "needed by" all that need it, drawn or not.

A package is on its way out only when that is published: its age says nothing. For
Homebrew, that is the last catalog downloaded (`ferro update homebrew` downloads it
again), and what comes from another tap or from a formula file is not compared with it.
The [other commands](#when-a-package-is-on-its-way-out) tell it too.

For Homebrew, a link is what its receipt says of a package or an application, or the
catalog when the receipt says nothing; an alias or a former name leads to the package
installed. Homebrew does not write that a formula names a package by an alias: when
nothing else brings it, the link is drawn from the package itself. So it is for a receipt
of before 2022, which has all that a package needs without telling what its formula names:
what another of these packages already brings is not linked to it.

`--format dot` writes the graph for Graphviz, `--format mermaid` for Mermaid, `--format
json` (or `--json`) gives the packages, the links and the summary. The order is always
the same, so two exports can be compared:

```sh
ferro graph --format dot | dot -Tsvg -o graph.svg
ferro graph wget --format mermaid > wget.mmd
```

Mermaid draws no more than 500 links unless its `maxEdges` is raised: FERRO warns when
there are more. Graphviz has no such limit.

### `ferro graph [package]... --upgrade`

What upgrading these packages (all that is outdated, without any) changes for the
others: which installed packages use each one, directly or through others, and what
becomes of them. The packages, the applications and what is installed with them are
those `ferro upgrade` would take, worked out the same way from the last catalogs
downloaded; what it would refuse or leave alone is said, and why. Without Homebrew's
catalog, nothing is said of its packages.

| What is said | Where it comes from |
|---|---|
| Upgraded with it | They are in the same upgrade |
| Accept the new version | The requirement in their formula, for FERRO's packages; an application of Homebrew names a package, never a version of it |
| Go on with it | Homebrew gives the library the same `compatibility_version` as the one they were built with |
| Stay as they are | They are already what Homebrew publishes beside the new version |
| To check | Homebrew changed that number between the two versions, or since the one they were built with; or nothing says it |
| Only use it through others | Nothing: they ask nothing of it themselves |
| Upgraded because of another | It was not asked for: another one needs it, or it was built with what is replaced |
| Needs from now on, no longer needs | The new formula beside what the installed one needed; nothing when its receipt does not say it |
| Installed with them | What the new versions need and that is not there |
| Left aside | A newer version that is not taken. The reason is given when it is known: a pin, the requirement of another package, or nothing published for this machine |

A first number that changes (`1.8 → 2.0`) is pointed out, except for years. `ferro
upgrade --explain` says the same of each step.

## When a package is on its way out

Homebrew says in its signed catalog which packages and applications it **deprecates** (they
still install, often until a day it gives) and which ones it has **disabled** (they no
longer install), why, and what replaces them. FERRO repeats it before an installation and
after it, from the catalog it already has: no command asks the network for more than it did.

```
$ ferro outdated
Nothing to upgrade.

On their way out
  ansible@12  disabled since 2026-12-09: it is no longer maintained
  cfn-flip    deprecated since 2026-07-17: it is deprecated by its authors; it will no longer install from 2027-01-17; rain replaces it, but is deprecated too
  lockrun     deprecated since 2026-01-05: it is not available via HTTPS; it will no longer install from 2027-01-05
```

What is **no longer published** is what came from Homebrew's catalog and is not in it any
more, or is there as an application instead of a package (or the opposite). What replaces a
package is looked at too: `but is deprecated too`, `but is disabled` or `but is not in Homebrew's
catalog` is added when it is so. One of the other kind is named as the commands take it
(`homebrew/cask/<name>` for an application).

| Command | What it says |
|---|---|
| `info` | The row `State`; for a disabled one, the reason why it does not install |
| `search` | `deprecated` beside the package. A disabled one that has exactly the name looked for: that it is not offered, why, and what to use instead |
| `install`, `--dry-run`, `--explain` | A warning, with the last day and what replaces it. A disabled one is refused, as before |
| `outdated` | The list, each with its reason, its days, what replaces it and what needs it |
| `upgrade` | In one line, those that get nothing newer any more: disabled, or no longer published. Nothing about those only deprecated. A disabled one that is named stays as it is, and the reason is given |
| `update` | How many there are |
| `doctor` | Their names (`leaving`), always as a warning; `--fix` has nothing to do |
| `graph` | The same list as `outdated`, with [what comes from the registries](#ferro-graph-package---reverse---tree---format-dotmermaidjson) |

### When a project is archived or gone

Since 0.102, the same is said of the packages of FERRO's own registries, from what each registry
[knows of their projects](#what-the-projects-say-of-themselves):

- `archived`: those who made it closed its repository to any change. Nothing new will come from it;
- `without its project`: its repository is not found any more.

```
$ ferro outdated
Nothing to upgrade.

On their way out
  tool  archived since 2026-12-07: it comes from github.com/acme/tool, which its authors closed to any change; other replaces it
```

It is said once it is sure: seen on three days, the last at least 14 days after the first. What was
not found is no longer said when the registry has not looked for 45 days. What replaces a package
is written by hand by those who look after the registry; without any, FERRO proposes none.

| Command | What it says |
|---|---|
| `info` | The row `Project`; with `--json`, `retired` |
| `search` | `(its project is archived)` or `(its project is not found any more)` beside the package; with `--json`, `retired` |
| `install`, `--dry-run`, `--explain` | A warning for each one that was not there, what the others need included; an upgrade does not repeat it |
| `outdated`, `graph` | The same list as for Homebrew; `outdated --json` has a row for each, with `retired` |
| `update` | How many there are |
| `doctor` | Their names (`projects`), always as a warning; `--fix` has nothing to do |
| `ferro ui`, `ferro desktop` | `on its way out` beside the package |

A version that a registry takes back is [withdrawn](#withdrawn-versions): that is said instead.

### What is done of it, and what is not said

**Nothing is ever removed, replaced or pinned because of it**, and no exit code changes: what
is installed keeps working. FERRO gives no command either: what replaces a package is
another program, which is for you to choose.

What is not said, and why:

- that a package is old, or its project abandoned: a finished tool has no reason to change, and
  only what is published counts. [`ferro list --released`](#ferro-list) gives days, without
  judging them;
- anything, among what is installed, of what comes from another tap or from a file, which
  this catalog does not have, nor of a Homebrew that FERRO [does not take care
  of](../homebrew/README.md). `search` and `info homebrew/<name>` describe the package of
  Homebrew's catalog, whatever is installed under its name: when that one comes from elsewhere,
  the row `State` of `info` says `Homebrew's own <name>: …`;
- that a package is no longer published when it was installed, or given another name, after
  the catalog was made, by Homebrew itself for instance: it may only be too new for it.
  `ferro graph` compares it all the same;
- that a package is no longer published when the catalog has it, but holds something of it
  that this version of FERRO cannot read.

In JSON, `retired` holds `state` (`deprecated`, `disabled` or `gone`), `since`, `disabled_on`
(the day it will no longer install), `because`, `replacement` and, when it is not a good one,
`replacement_state` (`deprecated`, `disabled` or `missing`); what is not known is left out.
It is there in `info` (with `catalog`, the day of the catalog), `search`, `outdated` and
`graph`, only for the packages concerned; in `graph`, `state` can also be `withdrawn`, for a
version that a registry of FERRO [took back](#withdrawn-versions). In `outdated`, those that
are disabled or no longer published have a row whose `available` is `null`; those only
deprecated have none, as there is nothing to upgrade. `ferro brew outdated` and `ferro brew
info --json=v2` answer as Homebrew does, and do not have it.

## `--explain`

`ferro install … --explain`, `ferro upgrade … --explain` and `ferro uninstall …
--explain` (or `ferro --explain install …`) describe the operation before it runs and
do nothing: for each package, why it is there (asked for, needed by which packages),
which version and why (the newest every requirement allows, the one it is pinned
at, the version it replaces), who vouches for its formula (official, signed and by
which keys, delegated, unsigned, a file), where its files come from and how they are
checked (the precompiled binary and its SHA-256, or a build from source, why, and how
it is isolated), where its build attestation is looked for, the commands it links and
whether it has a service (never started). For an upgrade: what it changes for the
packages that use what it replaces (see [`ferro graph
--upgrade`](#ferro-graph-package---upgrade)). For a removal: what needs it (refused
without `--force`), its service stopped, its files and commands removed, its pin
released, and the dependencies nothing would need any more. `--json` gives the plan.

## `ferro brew`

The packages of Homebrew alone, with the words of its own command, the `Brewfile`, and
taking over from a Homebrew that is there: see
[the packages of Homebrew](../homebrew/README.md). `--cask` and `--formula` keep to the
applications and fonts, or to the packages.

```sh
ferro brew install --cask zed      # an application or a font
ferro brew deps --tree wget        # what needs what
ferro brew missing                 # installed packages that lack something (exit code 1)
ferro brew desc wget jq            # one line each
ferro brew home wget               # the web page
ferro brew source wget             # where its sources are
ferro brew migrate <old name>      # the new name of a package that Homebrew renamed
ferro brew fetch --deps wget       # downloaded and checked, to install it without a network
ferro brew verify --deps wget      # who made it: the attestation of Homebrew's CI, verified before downloading (exit code 1: refused)
ferro brew which-formula rg        # the packages that bring a command (exit code 1: none)
ferro brew reinstall wget          # the version that is there, put back
ferro brew install --last-intel wget   # on an Intel Mac, the last one Homebrew compiled for them
ferro brew postinstall wget        # its steps after an installation, done again
ferro brew info --json=v2 wget     # the document Homebrew's command prints
```

What scripts ask of `brew` is answered with its options:

```sh
ferro brew leaves --installed-on-request     # what was asked for, and nothing needs
ferro brew list --multiple                   # those with several versions, and which
ferro brew deps --union --topological a b    # what either needs, in the order of installation
ferro brew deps --missing wget               # what would come with it
ferro brew uses --recursive openssl@3        # what stops working without it
ferro brew uses --all jq                     # the same in the whole catalog
ferro brew deps --include-build --annotate jq   # also what Homebrew compiles it with
ferro brew desc --search 'web server'        # in the names and the descriptions
ferro brew search '/^python@/'               # a regular expression
ferro brew install --only-dependencies wget  # what it needs, and not it
ferro brew outdated --greedy-latest          # also the applications without a version
ferro brew services run redis                # for now: not at the next login
```

| Command | Options |
|---|---|
| `install` | `--only-dependencies`; `--as-dependency`: `autoremove` takes them away when nothing needs them; `--skip-link`: their commands stay out of the prefix until `ferro brew link`; `--require-sha`: no application without a digest; `--force`: an application whose place is taken, `--overwrite`: a package whose links are, and what was there is kept; `--dry-run`, `--adopt`, `--language`, `--appdir` and [the other places](../homebrew/README.md#applications-and-fonts) |
| `link`, `unlink` | `--dry-run`: the links that would be made or removed, and what is in the way; `link --overwrite`: what is in the way is kept elsewhere; `link --force`: also what is not linked by default |
| `info` | Without a name: how many packages there are, and their room; `--sizes`: the place that packages and applications take, those named or all of them |
| `alias` | `--edit` |
| `commands` | `--include-aliases` |
| `outdated`, `upgrade` | `--vulnerable`: only the packages with a known vulnerability, `--severity high` from that rating on (one that nobody rated counts); those of which nothing can be told are named and left out. `--minimum-version 3.2 openssl@3`: only if the one installed is older |
| `upgrade` | `--no-quit`: applications that are open are not closed |
| `list` | `--versions`, `--pinned`, `--multiple`, `--full-name`, `--installed-on-request`, `--no-installed-on-request`, `--poured-from-bottle`, `--built-from-source`, `-t` (the last installed first), `-r` (in the opposite order) |
| `leaves` | `--installed-on-request`, `--installed-as-dependency` |
| `deps` | Of several packages, what they share; `--union`, `--for-each`, `--direct`, `--topological`, `--tree`, `--graph` (what [Graphviz](https://graphviz.org) draws: `ferro brew deps --graph git \| dot -Tsvg > git.svg`), `--installed`, `--missing`, `--full-name`; `--include-build` and `--include-test`: with what it takes to compile them, which FERRO never installs, or to test them; `--annotate` says which are only for that |
| `uses` | Of several packages, what needs them all; `--recursive`, `--missing`, `--all`. Among what is installed, unless `--all` or `--missing` says otherwise; under the name `brew`, as Homebrew: among the whole catalog unless `--installed` does, and then through other packages even without `--recursive`; `--include-build`, `--include-test` |
| `desc` | `--search`, `--name`, `--description`: words, or `/a regular expression/` |
| `search` | Words, or `/a regular expression/` for the names; `--desc` |
| `outdated`, `upgrade` | `--greedy`, `--greedy-latest`, `--greedy-auto-updates` |
| `missing` | `--hide a,b`: as if they were not there |
| `cleanup` | The packages to clean, or all; `-s` and `--prune` for [what Homebrew downloaded](../homebrew/README.md#if-it-is-interrupted) |
| `bundle` | `install`, `upgrade`, `check`, `dump`, `list`, `cleanup`, `add`, `remove`, `edit`, `exec`, `sh`, `env`: see [a Brewfile](../homebrew/README.md#a-brewfile) |
| `services` | `list`, `info`, `start`, `run` (not at the next login), `stop`, `stop --keep` and `kill` (again at the next login), `restart`, `cleanup` (those of packages that are gone); `--all`, or several names |

Options that ask for what FERRO always does (`--force-bottle`, `--no-ask`) are
accepted. Those that ask for what it does not do are refused, and the reason is told:
`--build-from-source` and `--HEAD`, for instance, as FERRO compiles no formula of Homebrew.

| JSON | What it is |
|---|---|
| `--json` | FERRO's own answer, as for every command |
| `services --json` | With the words of `brew services` too: `name`, `status`, `user`, `file`, `running`, `pid`, `exit_code` |
| `info --json=v1`, `info --json=v2` | The document of `brew info`, for scripts and applications written for it, with every field it has (`--installed` for all) |
| `outdated --json=v1`, `outdated --json=v2` | The document of `brew outdated` |

Some applications run a program of their vendor, or need the administrator, when they are
installed, upgraded or removed: [FERRO shows the commands and asks
first](../homebrew/README.md#applications-and-fonts). With `--json`, `runs` has these commands, as
they would be typed, in the order they are run: in each step of the plan of applications, those
that take the installed version away first; and in each application of `installed` and
`uninstalled`, once it is done. It is empty for the others. Those that nobody could allow were not
run: they are in `remaining` too.

Where Homebrew's catalog no longer describes the version that is installed, [what it said of
it is used](../homebrew/README.md#when-the-catalog-has-moved-on): `described_on`, in `info
--json` and in each step of a plan, is the day of that catalog. It is left out of `info`, and
`null` in a plan, when it is the one of today.

About [what Homebrew last compiled for Intel Macs](../homebrew/README.md#intel-macs), `last_intel` is the
day of that catalog in `search --json` and in each step of a plan (`null` for the others), its `version`
and its `day` in `info --json`, and `true` in the rows of `outdated --json` of what is installed.

Once Homebrew is retired, its `brew` command calls `ferro brew`, and a bare `--json` there
answers as Homebrew does.

## `ferro config`

```sh
ferro config list
ferro config get download.retries
ferro config set download.retries 5
ferro config reset
ferro config path
```

| Setting | Default | Meaning |
|---|---|---|
| `download.timeout_secs` | `60` | Seconds without data before a download is given up. A server that accepts no connection within a quarter of it (15) is tried once more, not `download.retries` times. The catalog of Homebrew has less: 5 when there is one here already, which serves then with a warning, and is asked for again after 5 minutes, or by `ferro update`; else 20, and two more attempts, unless you set these two |
| `download.retries` | `3` | How many times a failed download is tried again. An attempt that was cut but brought 64 KB more does not count: the next one goes on from there |
| `download.parallel` | `4` | Packages prepared at the same time (downloaded into the cache, extracted) before installing several (1 to 16; `1`: one after the other) |
| `download.mirror` | (empty) | [A mirror](#ferro-mirror): a directory, or an HTTPS address, without a password in it. Once it is changed, a FERRO that does not know it (0.56 and before) refuses `config.toml` |
| `download.mirror_only` | `false` | Ask nothing but the mirror. The same goes for an older FERRO |
| `cache.enabled` | `true` | Keep verified artifacts to install them again without downloading |
| `cache.max_size_mb` | `1024` | Above this size, after an installation, the artifacts nothing needs go, least recently used first; those of installed packages and of recent rollbacks stay. `0`: no limit |
| `build.enabled` | `true` | Allow builds from source (each one is still shown and accepted) |
| `build.jobs` | `0` | Parallel jobs of a build; `0` is the number of processors |
| `build.sandbox` | `required` | Isolate builds: `required` (or do not build), `auto` (when the system can), `off` |
| `build.readable` | (empty) | Directories an isolated build may read besides the system and its toolchains: absolute paths separated by `:` |
| `security.require_signatures` | `false` | Use only registries signed with a key you gave (`tap add --key`), and refuse what a bundle holds that [no registry here vouches for](#where-a-formula-of-a-bundle-comes-from) |
| `security.attestations` | `check` | Build attestations of artifacts: `check` verifies those published (GitHub, npm, PyPI, or named by the formula; those of the packages of Homebrew) and refuses a false one; `required` also refuses an artifact without one; `off` does not look. See [build attestations](../formulas/README.md#build-attestations) |
| `security.advisories` | `https://api.osv.dev` | The service `ferro audit --vulnerabilities` asks, HTTPS only. Once it is changed, a FERRO that does not know it (before 0.44) refuses `config.toml` |
| `homebrew.enabled` | `true` | Install the packages of [Homebrew](../homebrew/README.md) too |
| `homebrew.prefix` | (empty) | The prefix they are in; empty: chosen by FERRO |
| `homebrew.api` | Homebrew's | Where its signed catalog is downloaded from |
| `homebrew.bottles` | Homebrew's | Where its compiled packages are downloaded from |
| `homebrew.taps` | `https://raw.githubusercontent.com` | Where [what comes from other taps](../homebrew/README.md#newer-versions-in-another-tap) is read, HTTPS only; `off`: nowhere. Once it is changed, a FERRO that does not know it (0.50 and before) refuses `config.toml` |
| `registry.official` | `auto` | The official catalog: `auto` (the newer of the one embedded and the one `ferro update` downloads), `published` or `embedded`. See [the official catalog](#the-official-catalog). Once it is changed, a FERRO that does not know it refuses `config.toml` |
| `services.hardening` | `full` | How services are confined by their manager: `full` (all it offers) or `basic`. See [services](#ferro-services) |
| `snapshots.keep` | `10` | How many snapshots `ferro clean` keeps, the most recent (`0`: all) |
| `ui.color` | `auto` | Colors in the terminal: `auto`, `always` or `never` (`NO_COLOR` and `HOMEBREW_NO_COLOR` are honored) |

## `ferro services`

```sh
ferro services list                  # packages with a service, and their state
ferro services info <package>        # what it runs, and the file of the manager
ferro services start <package>       # now, and at every login
ferro services stop <package>        # no longer started
ferro services restart <package>
```

A package whose formula has a [`[service]`](../formulas/README.md#services) can run
in the background. FERRO does not supervise it itself: it hands it to the service
manager of the system, for your user, never as root:

| System | Manager | File written |
|---|---|---|
| Linux | systemd (`systemctl --user`) | `~/.config/systemd/user/ferro-<package>.service` |
| macOS | launchd (`launchctl`, agent of the user) | `~/Library/LaunchAgents/ferro.<package>.plist` |

The service runs its command through `~/.ferro/bin` (an upgrade keeps it working),
in `~/.ferro/var/<package>`, with its output in `~/.ferro/logs/<package>.log`; it is
restarted as the formula says (`on-failure` by default). A started service starts
again with the new version after an upgrade, and is stopped before its package is
uninstalled. The state is `running`, `failed` (started, not running now) or
`stopped`. Where the manager cannot be reached (no systemd session for the user, in
a container for example), `start` says so and writes nothing; `ferro doctor` checks
the services.

A service is confined by its manager (`services.hardening`, `full` by default):

| | `full` | `basic` |
|---|---|---|
| Linux (systemd) | the system read-only (`ProtectSystem=strict`), the home directory read-only (`ProtectHome=read-only`) but for its directory and its log, keys and credentials hidden (`~/.ssh`, `~/.gnupg`, `~/.aws`, `~/.config/gh`, `~/.kube`, `~/.netrc`, Cargo's credentials…), its own `/tmp` and devices, the kernel's settings, modules and control groups protected; and all of `basic` | no new privileges, no SUID files, no real-time scheduling, native system calls only, files private to the user (`UMask=0077`) |
| macOS (launchd) | run through `sandbox-exec`: writing in the home directory refused but for its directory and its log, keys and credentials neither read nor written; files private to the user | files private to the user |

Where systemd cannot give a user's service a namespace (no unprivileged user
namespaces), `start` falls back to `basic` and says so, unless a
[policy](#ferro-policy-show--test---file-f--apply-file---force--clear) requires `full`: the
service is then refused. `ferro services list` and
`info` show the hardening of each started service. A service that must write
elsewhere in your home directory runs with `ferro config set services.hardening basic`.

## `ferro ui`

The interactive interface, in the terminal, from 60 columns and 15 lines on. Four tabs,
with the packages and the applications of Homebrew beside FERRO's, and where each comes
from:

- **Updates**: what has a newer version (`↑`), and what its registry withdrew;
- **Installed**: everything. A word on the line says what is pinned, withdrawn, held, not
  followed (FERRO does not know its newer versions) or on its way out, or can only be updated in
  a terminal; the whole of it is under the list, for the line that is selected;
- **Find**: the packages of the registries, then those of Homebrew as soon as something is
  typed; `✓` when installed. The first hundred of each kind are shown, the one of that very
  name first;
- **Services**: `●` when running.

| Key | Effect |
|---|---|
| `←` `→`, `Tab`, `h` `l` | Change tab |
| `↑` `↓`, `j` `k`, `Page Up`, `Page Down`, `Home`, `End` | Move |
| `/` | Filter by name or description; in Find, search (`Enter` or `Esc` to stop typing) |
| `Enter` | What the tab is for: update, install, start or stop |
| `u`, `U` | Update the package, update everything (Updates, Installed) |
| `d` | Uninstall it (Updates, Installed) |
| `i` | Install it (Find) |
| `s` | Start or stop the service (Services) |
| `f` | Let FERRO take care of the packages of the Homebrew that is there |
| `r` | Look again, and ask again for what could not be downloaded |
| `w` | How the last change ended, and every warning; the last one is no longer at the bottom once it was read |
| `q`, `Esc`, `Ctrl-C` | Quit |
| `Esc` while it works | Stop after this package |
| `Ctrl-C` while it works | The same, then quit |

**Before any change, the plan is shown**: what is installed, replaced or removed, every
warning, and the same command for the terminal. `Enter` refuses until the other answer is
chosen (`→`), `y` agrees, `Esc` or `n` refuses. What was shown is what is done: if
something changed meanwhile, the new plan is shown, and nothing is done before it is agreed
to. It then runs exactly as the command would: same verifications, transactions and
policies.

**While it works**, the package it is at and the bytes received are at the bottom, and the
lists can still be read. A download that fails and is tried again says so there, while it is.
When another FERRO changes the installation, it waits for it, or until `Esc`. A removal is
not stopped once it began. It ends by what was done and what was not, and why. The
installation is opened to be read and for each change only: other commands can install while
the interface is there, and what they changed is seen after the next change, or with `r`.

**Without a network**, or with a slow one, what is installed and what FERRO's registries have
is there at once. The catalog of Homebrew, when it is missing or more than a day old, is
downloaded meanwhile, and its packages come once it is there. When it cannot be had, the
interface says that their newer versions are not known, and why, rather than that they are up
to date. The newer versions that an old catalog has are shown all the same.

**A Homebrew that is there already** is left alone until you say otherwise: the first time
one of its packages is asked for, the interface asks whether FERRO may take care of all it
installed ([what that means](../homebrew/README.md)). "Not now" changes nothing.

**What is not done here** is what needs the administrator, what a program of its maker
installs or removes, and what is built from source: it is said, with the command to type in a
terminal. What the engine warns of is shown in the interface, never written over it. No
color says anything that is not written too (`NO_COLOR`, `ui.color = never`). `ferro ui`
needs a terminal; the other commands do not.

## `ferro desktop`

```sh
ferro desktop                 # installs FERRO Desktop when it is not there, and opens it
ferro desktop --check         # is a newer one published?
ferro desktop --no-open       # installs or updates it, without opening it
ferro desktop --remove        # takes it away; the packages stay
```

FERRO Desktop is `ferro ui` in a window: the same four lists, the same plan shown before any
change, the same refusals. It does not contain FERRO: it starts the `ferro` that is there and
asks it ([how](../architecture/README.md#the-window)). It is in the language of the
user (English, French or Spanish), in the dark or in the light as the system is, and can be used
with the keyboard and a screen reader. `Cmd` (`Ctrl` on Linux) with `1` to `4` changes list,
with `F` goes to the search, with `R` looks again.

It is a program of its own, built and signed by the CI as FERRO is, and downloaded from the same
places as by [`ferro self update`](#ferro-self-update---check---force---yes). Nothing is
installed unless its SHA-256 is the one published, FERRO's CI signed that very archive, and it
runs here and says it is the version announced. It is put where the applications of the user are,
without the administrator:

| | Where |
|---|---|
| macOS, Apple Silicon | `~/Applications/FERRO.app`, found by Spotlight and Launchpad |
| Linux, x86_64 and ARM64 | `~/.ferro/desktop`, and an entry in the menu of applications (`~/.local/share/applications/ferro.desktop`) |
| macOS, Intel | It is not published; `ferro ui` is there |

- The one that goes with this FERRO is opened at once, without the network. When another version
  is there, a newer one is looked for; without an answer, the one here is opened as it is.
- `ferro self update` updates it too, when it is installed. If that fails, FERRO is updated all
  the same, and says so.
- A `FERRO.app` that is not FERRO Desktop is never replaced.
- Opened from the Finder or a menu, it looks for `ferro` in `~/.ferro/bin`, on the `PATH`, then
  in `/usr/local/bin` and `/opt/homebrew/bin`. For an installation elsewhere (`FERRO_HOME`),
  `ferro desktop` says which one it is; on Linux the entry in the menu remembers it.
- Closed while something is being installed, it finishes the package in hand, does not begin the
  next one, then closes.
- On Linux it needs a graphical session, OpenGL and the C library of Ubuntu 22.04 (glibc 2.35)
  or a newer one; under X11, `libxkbcommon-x11` too. When something is missing, it is said.
- An application that a browser downloaded would be refused by macOS: this one is not signed
  with a paid certificate of Apple. `ferro desktop` checks it by itself, better than that.

## `ferro formula`

```sh
ferro formula new <name> [--version 1.0.0] [-o file]   # <name>.toml by default
ferro formula digest <file or https://…>               # the SHA-256 to write in it
ferro formula check <file or directory>...             # exit code 1 if one is invalid
ferro formula binaries <file> <archive>... --at <https://…>   # where what you compiled is
ferro formula bump <file or directory>...              # the latest release of each
ferro formula bump --health <registry>                 # what their projects say of themselves
```

`new` writes a formula with every section, marked `REPLACE` where it must be filled
in; it never overwrites a file, and makes the directories of `--output`
(`my-registry/formulas/tool/tool.toml`) when they are not there. `digest` gives the SHA-256 of an artifact, from a
file or downloaded over HTTPS (and thrown away). `check` applies every check of the
[format](../formulas/README.md#checks) and tells, for each platform the formula
supports, whether it installs a precompiled binary, builds from source, or has
nothing to install. A file in a directory `formulas/<package>/` should be a formula of
`<package>`: another one is refused if the registry delegates packages, else pointed out. A formula still holding the placeholders of the template is
refused.

### Is a registry ready to be published?

One command says it, for a registry on your disk:

```sh
ferro formula check my-registry --run
```

```
Test commands run isolated with bubblewrap 0.9.0: no network, nothing of yours, writes only in a temporary home.
✓ jq 1.8.2
    `jq --version`: jq-1.8.2
✗ my-registry/formulas/tool/tool.toml   tool 1.4.0
    https://example.org/tool-1.4.0-macos.tar.gz: for macos aarch64: `bin/tool` is made for macOS Intel
2 formulas, 1 not run: 1 problem in 1 file, to correct before this is published.
```

It goes through every file and lists every problem at the end; the exit code is `1` when there
is one. Each level does what the one before does:

| | What is checked |
|---|---|
| `ferro formula check <directory>` | The text: every formula and every [withdrawal](#withdrawn-versions), its place, two files for one version, [what the projects say](#what-the-projects-say-of-themselves), the [policy](#ferro-policy-follow-registry---yes--unfollow---yes) that the registry carries, which can be all that is in it, what `ferro tap sign` would refuse. Nothing is downloaded |
| `--deep` | What the formulas give, for the four platforms, whatever yours is: each artifact downloaded, its SHA-256, the commands it must hold and the processor they are made for, the build attestation |
| `--run` | Each formula installed for your platform in a home of its own, thrown away at the end, then its `[test]` commands. What has no binary for your platform is "not run", unless `--build` builds it from source; that is no problem, and the reason is given |

| Option | |
|---|---|
| `--strict` | Also what the official registry asks: the four platforms, a licence, a homepage, a repository that the artifacts come from, a test command. A registry that has `rules = "strict"` in [`registry.toml`](../formulas/README.md#rules-of-a-registry) is always checked so |
| `--against <directory or address>` | `--deep` and `--run` only for the formulas that are not the same in this registry: the one already published, for a quick check of what changed. Every text is still checked |
| `--with <name>` | With `--run`: a registry added here that its packages need (see below); as many times as needed |
| `--json` | Everything, for a script: the problems of each file, and in `notes` what keeps nobody from using it yet |

A file checked alone is checked as a part of its registry: a withdrawal may name a version that
is beside it, and two files of the same version are both told of the other.

**A signed registry that changed since** its signature is refused by those who trust it. The
check then says that it can be published "once it is signed again", what changed, and whose
delegation it is to sign, when there is one. A `ferro-registry.toml` that cannot be read, or a
file that no signed registry can have (a link, a name with a `\`), is a problem.

**What nobody would read** is a problem too. Those who use the registry read no link in it, and
no formula, withdrawal or `registry.toml` beyond a megabyte: neither do the check, `ferro formula
bump` and `ferro tap sign`, which say so. A link outside any registry, that you name yourself,
stands for the file it leads to.

**A package that needs another registry.** `--run` has what everyone who adds your registry has:
it and the official one. A package that needs one of another registry is "not run", and the
check says which registry added here has it. `--with` tries it with that one. Those who install
it need to have added both: say it where you publish. When the only version that would do was
[withdrawn](#withdrawn-versions), the package cannot be installed by anyone: that is a problem, and
the check gives the reason. A formula checked alone, outside any registry, whose version a registry
withdrew from its own package of the same name, is tried, and this is told.

**The test commands are programs of others.** They run without network, see nothing of your
files nor of your environment, write only in the temporary home, and are ended after 60
seconds with all they started. This takes bubblewrap on Linux, and nothing to install on
macOS. Where FERRO cannot isolate them it runs nothing and says so; `--allow-no-isolation`
accepts that they run with your rights, there only. The first word of a command must be a
command of the package: `ls` in the formula of `tool` would only try the system.

### Archives you compiled

A formula with a `[source]` is compiled on each machine that has no `[[binary]]`. To spare it to
those who install it, compile it once on each kind of machine, and publish the archives:

```sh
ferro reproduce my-registry/formulas/tool/tool.toml --pack out    # on each machine
ferro formula binaries my-registry/formulas/tool/tool.toml out/*.tar.gz --at https://example.org/tools
```

`binaries` writes one `[[binary]]` for each archive, with its SHA-256, once it has looked that it
is of this version and holds the commands for the machine its name says. They replace all those
that the formula had at this address, and the others stay; without an archive, those of this
address are taken out. The `[source]` stays too: anyone can compile it again, and compare.

### The latest release of each

`bump` brings formulas to the latest release of their project, or to `--version` for
one formula. The latest release is the one GitHub's `releases/latest` leads to (never a
pre-release), or GitLab's; for artifacts on `nodejs.org` (the newest version with
long-term support), `go.dev`, `dl.k8s.io`, `get.helm.sh` and `download.docker.com`, the
one these sites give. So it is for the languages:

| Artifacts of | The latest release |
|---|---|
| python-build-standalone (on GitHub) | The newest stable Python that has a file for the four platforms, with the day of its build |
| Eclipse Temurin (on GitHub) | The newest JDK with long-term support that has a build for Intel Macs, by `api.adoptium.net` |
| `static.rust-lang.org/rustup` | The one of its `release-stable.toml` |
| `builds.dotnet.microsoft.com` | The newest SDK with long-term support that Microsoft still follows |

Of Python, a JDK or .NET, a package whose name ends with a number stays on that line:
`python3.12`, `openjdk21`.

The new version replaces the old one in the formula and in the addresses of its
artifacts, every artifact is downloaded and its SHA-256 recomputed, and the new
formula is checked before it is written. When an artifact is not where the new
version should put it (the project renamed its files), is not the one whose digest its vendor
publishes (for the four of the table above), does not hold the commands of
the formula, or holds them for another system or processor than the formula says, the
formula is left as it was and the reason is shown. A formula published anywhere else is left as
it is.

```sh
ferro formula bump my-registry                 # every formula of a directory
ferro formula bump my-registry --check         # only say which have a newer release
ferro formula bump my-registry --run           # write only those whose test commands pass
ferro formula bump tool.toml --version 1.4.0   # one formula, one version
```

- Of the versions of a package, only the newest is brought forward. In a file named after its
  version (`tool-1.4.0.toml`) the new one is written beside, and the older ones stay; a file
  with another name (`tool.toml`) is written again. A formula named alone is left as it is when a
  newer version of its package is beside it, or already the one asked for. A link is never
  written through.
- A version that a formula has already is never written again, even if its artifact is no longer
  the same: that is what the SHA-256 is there to see, and `formula check --deep` says it.
- When a file written again was the only one with its version, the withdrawals of the package
  that [advised it](#withdrawn-versions) advise the new one, which is said.
- With `--run` (and `--build`), the new formula is installed and tried as `formula check --run`
  does, before it is written, `--with` included. One that fails leaves its file as it was.
- A file that cannot be read is said, and does not stop the others; the exit code is then `1`.
- A formula with an archive that [FERRO compiled](../formulas/README.md#what-ferro-compiles) is left as
  it is: the new version is compiled first.

### What the projects say of themselves

```sh
ferro formula bump --health my-registry
```

No formula changes. The project of each package of the registry is asked when its latest release
was published, whether it is archived, whether it answers under another name, and whether it is
still there. The answers are written in `my-registry/formulas/PROJECTS.health`
([what it holds](../formulas/README.md#what-the-projects-say)), for `ferro info` and `ferro list
--released`; it is signed with the registry.

```
✓ go           1.27.5 on 2026-12-08 (the day of its file)
! gone         its repository is not found (404, seen on 1 day: sure from the 3rd, 14 days after the first)
· helm         not known this time: https://get.helm.sh/helm-latest-version answered 429
✓ mkcert       1.4.4 on 2022-04-26
✓ tool         1.1.0 on 2024-03-02
! tool         its repository is archived (since 2026-12-07)
✓ vale         3.20.0 on 2026-12-01
! vale         its repository answers as github.com/vale-cli/vale: correct `repository` in its formula
! python3.10   its vendor follows this line no longer (since 2026-10-01): withdraw its formula, or remove it
5 projects answered of 6. formulas/PROJECTS.health written: sign the registry again (`ferro tap sign`)
```

- GitHub and GitLab are asked, and the vendors that `bump` knows for the releases of theirs. A
  package whose repository is elsewhere is `not asked`. The day is that of the release, or,
  for `go.dev`, `dl.k8s.io`, `get.helm.sh` and `download.docker.com`, that of its file there.
- `archived` and `not found` are sure once seen on three days, the last at least 14 days after the
  first: run it every week. One good answer clears them. What did not answer, refused, or asked to
  wait says nothing: what was known stays, with its day.
- A repository may publish several things, each with its own tags. When the addresses of the
  formula hold a tag (`kustomize/v5.8.3`), a release tagged otherwise (`kyaml/v0.22.0`) is not taken
  for one of the package. Nor is one whose tag names no version. The line says it, and the release
  that was known stays.
- What the file could not hold, such as a tag of a hundred letters or an address with a quote, is
  `not written down`: that package keeps the line it had, and the others get theirs.
- More than three repositories not found for the first time together: the service is the likelier
  cause, and none is written down.
- A package that is withdrawn, with no other version yet, keeps its line.
- For the packages of Python, python.org is asked which lines have ended
  (`peps.python.org/api/release-cycle.json`). It is said each time, and not written in the file.
- When a delegation covers every package (`*`), it is the one that signs the file, and the last
  line names it: `ferro tap sign --delegation <name>`.
- Nothing is written when nothing changed, except once in three weeks, for the day.
- Users see its latest release, and, once that is sure, that it is [archived or
  gone](#when-a-project-is-archived-or-gone), with the package written in `instead`. A private repository answers as one that is not there.
- The exit code is `1` only when the file, or the registry, cannot be read or written.

GitHub answers about 60 requests an hour to who gives no name: enough for 30 packages. With a
token in `GITHUB_TOKEN`, many more. FERRO sends it to `https://api.github.com/` alone, never after
a redirection to another host, and writes it nowhere; it needs no right at all for public
repositories.

The CI runs both on the official registry every Monday ([`catalog.yml`](../../.github/workflows/catalog.yml)):
the projects are asked, then
the packages that changed are installed and run, and all is committed to `dev`, whose CI
tests the four platforms before the new catalog reaches `master` and is published for
[`ferro update`](#the-official-catalog).

## `ferro self update [--check] [--force] [--yes]`

FERRO replaces itself with the newest binary its CI built and signed, downloaded
from where `install.sh` downloads it (GitHub Pages first, then its mirror, Cloudflare
R2; or
`FERRO_DOWNLOAD_URL` alone when it is set).

```sh
ferro self update --check     # ferro 0.36.0 here; 0.37.0 published at …
ferro self update             # shows what it replaces, then asks
```

Without a terminal to ask on, nothing is changed and the command fails, saying so: `--yes`
accepts beforehand. It is the same for `clean`, `doctor --fix` and `profile delete`.

Nothing is replaced unless the archive has the SHA-256 published next to it, its
signature (a build attestation made with Sigstore, `<archive>.sigstore.json`) is
genuine, is about this very archive and was made by FERRO's CI
(`.github/workflows/ci.yml` of its repository, on `dev` or `master`), verified
offline against the roots of trust shipped in FERRO, and the binary runs here and
says it is the version announced. The binary in use is then replaced in one step (a
rename); the one it replaces is kept next to it as `ferro.previous`, whose own
`self update` puts `ferro` right again if the new one does not work. A published
version older than this one, or the same, is not installed unless `--force`. [FERRO
Desktop](#ferro-desktop), when it is installed, is updated with it.

It works whatever the state of the installation, which it does not open: a FERRO older
than the database, which refuses it everywhere else, can always go forward again. (0.40.1
and those before cannot: put `ferro.previous`, the newer one, back in its place.) When
the published FERRO would refuse the database here or of a profile, or changes it so
that this one would refuse it, it is said before anything is replaced, with `--check`
too, and `--json` has `refuses_database` and `no_way_back`. The databases of 0.34 and
later are the same for all of them: going back as far as 0.34 loses nothing but what
packages built from source were built with, for those installed again meanwhile (`ferro
reproduce` then has no record to compare with). Before going back to a FERRO older than
0.44, put `security.advisories` and `registry.official` back to their defaults if you
changed them, and `homebrew.taps` before going back to 0.50 or older: it refuses settings
it does not know. Before going back to 0.56 or older, uninstall the packages whose version has
four numbers (`openjdk`): with one of them, `ferro upgrade` stops for all packages, and `ferro
bundle export` and `ferro snapshot create` fail.

## `ferro completions <shell>`

Prints the completion script of `bash`, `zsh`, `fish`, `elvish` or `powershell`:
commands, options and their values, and in bash, zsh and fish the names of packages too: those of
the catalogs for `ferro install`, those installed for `ferro uninstall`. Nothing is asked of the
network. `--brew`: the script for the words of `brew`, which `ferro brew retire` puts by itself in
the place of the one of Homebrew.

```sh
ferro completions bash > ~/.local/share/bash-completion/completions/ferro
ferro completions zsh > ~/.zfunc/_ferro        # with fpath+=(~/.zfunc) before compinit
ferro completions fish > ~/.config/fish/completions/ferro.fish
```

## Environment

| Variable | Effect |
|---|---|
| `FERRO_HOME` | The directory FERRO uses, instead of `~/.ferro` |
| `FERRO_DOWNLOAD_URL` | Where `ferro self update` and `install.sh` download FERRO, and `ferro update` the official catalog, instead of GitHub Pages and its mirror |
| `FERRO_HOMEBREW` | `0`: without the packages of Homebrew, as `homebrew.enabled = false` |
| `HOMEBREW_BUNDLE_FILE`, `HOMEBREW_BUNDLE_FILE_GLOBAL` | The `Brewfile` of `ferro brew bundle`, and the one of `--global`; [the others it follows](../homebrew/README.md#a-brewfile) |
| `SOURCE_DATE_EPOCH` | The date `ferro sbom` writes instead of now (seconds since 1970) |
| `NO_COLOR` | No colors |
| `HTTPS_PROXY` | The proxy for downloads (`http://name:password@host:port` for one that asks who you are). What it refuses, or a certificate this machine does not trust, is said at once and not tried again |

## Every command of the specification

`install`, `uninstall`, `update`, `upgrade`, `search`, `info`, `list`, `outdated`,
`cleanup`, `autoremove`, `cache`, `pin`, `unpin`, `pins`, `tap`, `formula`, `build`
(as `install --build-from-source`), `services`, `bundle`, `history`, `rollback`,
`doctor`, `config`, `ui`, `completions`, `version` and `help` exist, with `audit`,
`key`, `self update`, `mirror`, `watch`, `env`, `conflict`, `graph`, `sbom` and `reproduce` besides, and `use`, `unuse`, `current`, `which`, `exec` and `activate` for the
versions of a directory. The [roadmap](../development/README.md#roadmap) says what comes next.
