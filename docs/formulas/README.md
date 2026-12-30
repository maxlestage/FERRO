# Formulas (FFM)

A package is described by a formula: a TOML file in the *Ferro Formula Manifest*
format. This is schema 1, as FERRO 0.13 reads it.

```toml
schema = 1

[package]
name = "ripgrep"
version = "16.0.0"
description = "Recursively search directories for a regex pattern"
homepage = "https://github.com/BurntSushi/ripgrep"
repository = "https://github.com/BurntSushi/ripgrep"
license = "Unlicense OR MIT"
categories = ["search", "cli"]

[platform]
os = ["macos", "linux"]
arch = ["x86_64", "aarch64"]

[dependencies]
packages = []

# One precompiled artifact per platform.
[[binary]]
os = "linux"
arch = "x86_64"
url = "https://github.com/BurntSushi/ripgrep/releases/download/16.0.0/ripgrep-16.0.0-x86_64-unknown-linux-musl.tar.gz"
sha256 = "54268ab4643c00a290a29b0086066d64b3f56236dd805ec64629a86f9bd29fd0"
strip_components = 1

[install]
bin = ["rg"]

[test]
commands = ["rg --version"]
```

## Fields

| Field | Required | Meaning |
|---|---|---|
| `schema` | yes | Version of the format: `1` |
| `package.name` | yes | Lowercase letters, digits, `+ - _ .`; at most 64 characters |
| `package.version` | yes | `1.2.3`; also `1.2`, `1`, `2026.07.04` or `3.8a` (see [Versions](#versions)) |
| `package.description` | yes | One line |
| `package.homepage` | no | An HTTPS address |
| `package.repository` | no | The repository of its sources, an HTTPS address: where its artifacts are expected to come from (see below) |
| `package.license` | no | An SPDX expression |
| `package.maintainer` | no | |
| `package.categories` | no | |
| `platform.os` | yes | `macos`, `linux` |
| `platform.arch` | yes | `x86_64`, `aarch64` |
| `dependencies.packages` | no | The packages needed to run this one, each with an optional version requirement (see below) |
| `[[binary]]` | see below | A precompiled artifact for one platform |
| `[source]`, `[build]` | see below | Where the sources are and how to build them |
| `install.bin` | yes | The executables to put on the `PATH` |
| `[[install.file]]` | no | A small text to add to the package (see below) |
| `test.commands` | no | Commands that check the installation |

A text that a terminal would obey instead of showing it (a control character, or one that
turns the direction of the text around) makes the formula refused: what is shown before you
agree to a build is what runs. Only commands can have several lines.
| `[service]` | no | How the package runs in the background (see below) |

A formula needs at least one `[[binary]]` or a `[source]` with a `[build]`. FERRO
installs the binary of your platform when there is one, and builds from source
otherwise (or with `ferro install --build-from-source`), after showing you the
commands and asking you to accept them: see [Builds from source](#builds-from-source).
Installing runs none of `test.commands`: only `ferro verify --run`, `ferro formula check --run`
and `ferro formula bump --run` do, isolated.

### Versions

A version is one to four numbers: `1.2` and `1` count as `1.2.0` and `1.0.0`. Zeros
may come first, as in a date (`2026.07.04` is after `2026.7.3` and before `2026.12.12`),
and one lowercase letter may come last: `3.8a` is after `3.8` and before `3.8b`, `3.8.1`
and `3.9`. A pre-release (`1.0.0-rc1`) comes before its release. What follows a `+` tells two
builds of one version apart: `3.15.3+20261215` is after `3.15.3+20261124` and before `3.15.4`,
and `25.0.5.1+2` after `25.0.5+8`. Asked for as `tool@3.15.3`, it is the newest build of that
version; as `tool@3.15.3+20261124`, that one or none. The text of the formula
is kept as it is written, in the addresses and in what FERRO shows. (FERRO 0.56 and earlier read
no version of four numbers: they leave out the formulas that have one, and those alone.)

### Dependencies

Each entry of `dependencies.packages` is a package name, followed by a version
requirement when not every version works. Requirements are written as in Cargo:

```toml
[dependencies]
packages = [
  "zlib",               # any version
  "openssl >= 3",       # 3.0.0 or newer (the space is optional: "openssl>=3")
  "pcre2 >=10, <11",    # several conditions, all of them
  "jq 1.7",             # a bare version is a caret requirement: >=1.7.0, <2.0.0
  "libyaml ~0.2.5",     # tilde: >=0.2.5, <0.3.0
  "ncurses =6.5.0",     # exactly that version
]
```

FERRO chooses, for every package, the newest version that satisfies every
requirement on it: those of the packages being installed, those of the packages
already installed, and the version asked for on the command line (`node@22`). An
installed version that is good enough stays; one that is too old is replaced. When no
choice works, nothing is installed and FERRO says who needs what.

### `[[binary]]`

| Field | Required | Meaning |
|---|---|---|
| `os`, `arch` | yes | The platform; it must be listed in `[platform]`, once |
| `url` | yes | HTTPS only |
| `sha256` | yes | The digest of the file, 64 hexadecimal characters |
| `strip_components` | no | Leading directories of the archive to leave out (like `tar`) |
| `format` | no | `tar.gz`, `tar.xz`, `zip` or `binary`; told from the address when it ends with it |

`format = "binary"` is a bare executable, as `jq` publishes: the file is installed
under the name of `install.bin`. When there are several, in the same directory, the first is the
file and the others are links to it, for a program that acts by the name it is called by
(`rustup`, `cargo`). FERRO 0.56 and earlier leave out a formula with several.

An archive may hold hard links (pnpm's does): each becomes a copy of the file it names,
which must come before it in the same archive. A link that leads anywhere else, or
through a symbolic link, is refused.

### `install.bin`

Paths inside the package, after `strip_components`. The command is the file name:
`bin/rg` provides `rg`. A command belongs to one package: two packages cannot both
provide `rg`.

### `[[install.file]]`

```toml
[[install.file]]
path = "lib/python3.15/EXTERNALLY-MANAGED"
text = """
[externally-managed]
Error=This Python is a package of FERRO, which replaces its files at each upgrade.
"""
```

A text added beside what the artifact holds, for a program that must know it is in a package:
this one makes pip refuse to write there. `path` is inside the package, in a directory that the
artifact has, and never the place of one of its files: nothing is installed otherwise. It is
written plainly (no `.`, no `..`, no `//`), and is not a command of the package, nor what one
leads to: a text is never run by its name. The text has at most 16 KiB. As the vendor did not
write it, it is shown with its path by `info`, `install`, `--explain`, `audit`, `formula check`
and `tap add`, and the policy [`--provenance declared`](../commands/README.md#trust-policies)
refuses the formula. A text that changes is for a new version: those who have this one keep the
old text, and `ferro audit` tells them. It is recorded, and verified, as the other files are. Not for a package
that is built from source. FERRO 0.56 and earlier leave out a formula that has one.

### Builds from source

```toml
[source]
type = "archive"
url = "https://example.org/tool-1.4.0.tar.gz"
sha256 = "<the SHA-256 of the archive>"

[build]
system = "cargo"          # cargo, make, cmake, meson or custom
# command = "./build.sh"  # for `custom` only: run with `sh -c`

[install]
artifacts = ["target/release/tool"]   # what the build produces, inside the sources
bin = ["tool"]                        # each command is one of the artifacts
```

The archive is downloaded over HTTPS, verified against its SHA-256 and extracted
safely, like a binary; when it holds a single directory, the build runs inside it.
Then, with `N` parallel jobs (`build.jobs`, or the number of processors):

| `system` | Commands |
|---|---|
| `cargo` | `cargo fetch` (with network), then `cargo build --release --offline --jobs N` |
| `make` | `make -j N` |
| `cmake` | `cmake -S . -B build -DCMAKE_BUILD_TYPE=Release`, then `cmake --build build --parallel N` |
| `meson` | `meson setup build --buildtype=release`, then `meson compile -C build -j N` |
| `custom` | `sh -c "<build.command>"` |

The tool must be installed (`ferro doctor` lists the ones it finds). The build runs
with an environment cleared down to `PATH`, the compilers and toolchains (`CC`,
`CXX`, `RUSTUP_HOME`, …), plus `MAKEFLAGS=-jN`, `FERRO_BUILD=1`, a `TMPDIR`, a `HOME`
and a `CARGO_HOME` of its own, empty at the start and thrown away at the end, in [the same conditions everywhere](#the-same-conditions-for-every-build). Its whole output goes to
`~/.ferro/logs/build-<name>-<version>.log`, and the end of it is shown when it fails.
The files of `install.artifacts` are then copied into the package by file name: a
built package holds `tool`, not `target/release/tool`. Only `archive` sources can be
built for now.

**A build runs code from the formula and from the sources.** FERRO shows it before
every build and builds nothing you did not accept. The build is isolated (bubblewrap
on Linux, `sandbox-exec` on macOS): no network but the step that fetches Cargo
dependencies, writes only in its build directory, and reads only the programs and
libraries of the system and the toolchains (`~/.cargo`, `~/.rustup`, the directories
of the `PATH`): a build must not rely on any other file of the machine, such as
settings in `/etc` or in the home directory. Where builds cannot be isolated, nothing
is built unless the user accepts builds with their own rights (see
[`build.sandbox`](../commands/README.md#builds-from-source)). A build that needs the
network for anything else than Cargo dependencies fails when isolated: vendor them in
the source archive.

#### Cargo

**Fetching.** `cargo fetch` is the only step with the network, and nothing the source
chooses runs then: it is run from a directory of FERRO, where Cargo and `rustup` do not
see the `.cargo/config.toml` and the `rust-toolchain.toml` of the source. FERRO takes
from them only what says where the dependencies are, and which versions:

| | |
|---|---|
| Taken from the source to fetch | `[source]` (vendored or mirrored dependencies), `index` and `protocol` of `[registries]`, `[patch]`, `paths`, `net.offline`, `net.retry`, `resolver.incompatible-rust-versions`, of `[unstable]` what a manifest or `build-std` needs; the toolchain of `rust-toolchain.toml`, by the name of one that is installed |
| Not used to fetch | all the rest: `build.rustc` and its wrappers, flags, `[target]`, `[env]`, `[alias]`, `[http]`, `include`, credential providers, `net.git-fetch-with-cli`, a toolchain given by its `path` or that would have to be downloaded |

The build itself, without the network, runs in the source and follows all of its
settings. The log lists what was used and what was not; when `cargo fetch` fails, the
error names what the source set and did not get.

**What builds share.** Nothing a build wrote. FERRO keeps the crates that were downloaded
(`~/.ferro/build-cache/crates/`), and copies those of the `Cargo.lock` of the source into
the new Cargo cache of each build. It copies new ones back itself, once they are fetched
and before any code of the package is compiled, and only those whose SHA-256 is the one
`Cargo.lock` gives; it checks them again before each use, which Cargo does not do for
what it finds in its cache. The unpacked sources, the index of the registries and the
Git dependencies are never shared: each build gets the last two again, so it needs the
network even when all its crates are there. A source without a `Cargo.lock` downloads
its crates each time.

**Your settings of Cargo** (`~/.cargo/config.toml`, and `$CARGO_HOME/config.toml` when it
is set) reach the build as a copy it can only read:

| | |
|---|---|
| Given | mirrors (`[source]`), private registries (`[registries]`: `index`, `protocol`), `[target]` (linker, flags, runner), `[http]`, `[net]`, `[env]`, `[profile]`, `[patch]`, `paths`, `build.rustc`, `build.rustflags`, `build.incremental` |
| Never given | credentials: `credentials.toml`, tokens and credential providers, an address with a name or a password in it, with `https://` in front or not, the variables of `[env]` whose name says they are a secret (`…TOKEN…`, `…PASSWORD…`, `…SECRET…`, or a word such as `KEY`, `AUTH`, `PASS`, `PAT`, `PIN`). A proxy with a password is given only to `cargo fetch` |
| Left out | where Cargo puts its files (`build.target-dir`, `build.target`), which the formula says; `build.rustc-wrapper`, a cache that would give a build what another one made; aliases and the rest |

The log of the build lists the three, by name. The files these settings name (a vendored
source, a linker) must be readable by the build: `build.readable` if they are in your
home directory. Settings FERRO cannot read are not given at all: a Cargo package is not
built then, and another one is without them. A private registry that asks for a
credential, or a mirror whose address holds a password, cannot be used, and the error
says so: the source archive can hold the dependencies (`cargo vendor`). Without
isolation (`build.sandbox off`), Cargo also reads by itself the `.cargo/config.toml` of
the directories above the build, your home directory among them, as it is written.

#### Tools of your home directory

A build does not have your home directory, and some tools look for their own files there.
FERRO tells them where these are when the build can read them:

| Tool | What to add to `build.readable` |
|---|---|
| `rustup`, a compiler or a single program in a directory of the `PATH` | nothing |
| `pip install --user` (`meson`) | `~/.local/lib`; for the Python of macOS `~/Library/Python/3.x/lib` |
| `pipx` | the environment of the tool, `~/.local/share/pipx/venvs/<tool>` |
| `mise` | `~/.local/share/mise` and `~/.config/mise` |
| `asdf` | `~/.asdf`; the versions of `~/.tool-versions` are given |
| `pyenv`, `nvm` | `~/.pyenv`, `~/.nvm` |

When the tool of the build system (`meson`, `cmake`, `make`, `cargo`) does not run for that
reason, nothing is built and the error gives the command that shows its files. Everything
in these directories is then readable by every build: not for a directory that holds
secrets. The modules Go keeps in `~/go` are not found: vendor them in the source archive.

#### The same conditions for every build

A build should give the same files on another day, in another directory, for another
user. FERRO removes what would differ and is not the business of the package:

| | Every build has |
|---|---|
| Date | `SOURCE_DATE_EPOCH`, the date of the newest file of the source archive, from 1980 to 2107 as in a `.zip` (1 January 1980 when it has none): what GCC, Clang, CMake and many others write instead of the time |
| Dates of the files | those of the source archive: `make` does not generate again a file the archive has already. One before 1980 becomes 1 January 1980, one in the future the moment of the extraction |
| Paths | isolated with bubblewrap: `/ferro/build`, `/ferro/tmp`, `/ferro/cargo` and `/ferro/home`, wherever they are on the disk; the real ones elsewhere. Everywhere, `rustc` is told to write them as `/source`, `/build-tmp`, `/cargo` and `/build-home` (`--remap-path-prefix`, through `CARGO_BUILD_RUSTFLAGS`: added to `build.rustflags`; when the package or your settings have flags for the target, Cargo takes those alone). `env!("CARGO_MANIFEST_DIR")` keeps the path as the build sees it |
| Language, time zone | `C.UTF-8` (`en_US.UTF-8` on macOS), `TZ=UTC` |
| User, machine | `USER=ferro`, an empty `HOME` of its own; with bubblewrap the machine is called `ferro` too |
| Permissions | new files with `umask 022`; in the package, `0755` for what is executable, `0644` for the rest |
| Archives, on macOS | `ZERO_AR_DATE=1`: no dates in static libraries |

A program in C that writes its own path (`__FILE__`, debugging information) holds
`/ferro/build` when it is isolated by bubblewrap, and its real path on macOS or without
isolation: FERRO does not change the flags of a C compiler, which belong to the package.

[`ferro reproduce`](../commands/README.md#ferro-reproduce-package) tells whether a
formula gives the same package twice: worth running before publishing one.

### Services

```toml
[service]
command = ["web", "--port", "8080"]   # a command of install.bin, then its arguments
restart = "on-failure"                # on-failure (default), always or never
environment = { WEB_MODE = "production" }
```

`ferro services start <package>` hands it to systemd (Linux) or launchd (macOS) for
the user: see [`ferro services`](../commands/README.md#ferro-services).

## Checks

A formula is refused, with every problem listed, when:

- a field is unknown (a typo) or the TOML is broken: the line is given;
- the schema is not `1`, the name or the version is not valid, the description is empty;
- an address is not HTTPS (plain HTTP is accepted for `localhost` only), or carries credentials;
- a digest is not a SHA-256 (placeholders such as `REPLACE_WITH_VERIFIED_HASH` are refused);
- a binary is for a platform missing from `[platform]`, or two are for the same one;
- the format of an artifact cannot be told;
- `install.bin` is empty, names a command twice, or has a path that is absolute or contains `..`;
- a dependency is not a valid name or requirement, is listed twice, or is the package itself;
- `service.command` is empty or does not start with a command of `install.bin`,
  `service.restart` is not `on-failure`, `always` or `never`, an environment variable
  has an invalid name, or a value holds a line break;
- `[build]` has an unknown `system`, a `custom` build has no `command`, the `[source]` is missing or is not an `archive`, `install.artifacts` is empty or has a path outside the sources, or a command of `install.bin` is not one of the artifacts.

## Writing a formula

```sh
ferro formula new tool --version 1.4.0      # tool.toml, every section to fill in
ferro formula new tool --output my-registry/formulas/tool/tool.toml   # in a registry, made if needed
ferro formula digest https://example.org/tool-1.4.0-x86_64-linux.tar.gz
ferro formula check tool.toml                # problems, and what each platform gets
ferro formula check tool.toml --run          # also downloaded, installed aside and tried
```

`--run` needs test commands: `[test]` with `commands = ["tool --version"]`. A command starts
with a command of the package, and is given to `/bin/sh` as it is written. It has no network, an
empty home and 60 seconds ([in detail](../commands/README.md#is-a-registry-ready-to-be-published)).

## Using your own formulas

Install straight from a file:

```sh
ferro install ./tool.toml
ferro info ./tool.toml
```

Or make them a registry: a directory, a Git repository or an archive laid out as
`formulas/<package>/<file>.toml`, added with `ferro tap add`:

```sh
ferro tap add mine ~/my-formulas
ferro tap add community https://github.com/example/ferro-registry.git
```

(A directory placed directly in `~/.ferro/registries/<name>/` is read too, unless its name is
`official`, `homebrew` or `file`: these say where a package comes from.)
`ferro install tool` finds them; several files of a package are several versions, and
the newest that matches is used. When two registries have a package of the same name,
FERRO asks you to choose: `ferro install community/tool`.

`<package>` is the `package.name` of the formula, letter for letter. A signed registry that
[delegates](#delegations) packages is used without the formulas that are in the directory of
another package, and `ferro formula check` refuses them; in the other registries they are
used, and `check` points them out. Files in other places than
`formulas/<package>/<file>.toml`, `formulas/<package>/<version>.withdrawn`,
`formulas/PROJECTS.health` and `formulas/RULES.policy` are not read.

Before you publish it, one command says whether it can be:

```sh
ferro formula check ~/my-formulas --run
```

From nothing to a published registry, and what comes after:

```sh
ferro formula new tool --output my-registry/formulas/tool/tool.toml   # then fill it in
ferro formula check my-registry --run            # can it be published?
ferro tap sign my-registry --key signing.key     # once `ferro key generate signing.key` made the key
ferro formula bump my-registry --run             # new releases: then check, and sign again
ferro formula bump my-registry --health          # what the projects say of themselves: then sign again
ferro tap withdraw my-registry tool@1.1.0 --severity dangerous --instead 1.1.1 --reason "…"   # then sign again
```

`bump` needs `package.repository`. In a file named after its version (`tool-1.1.0.toml`), the
new release is written beside, and the older one can still be installed; `tool.toml` is written
again, and has only the latest.

Its packages may need others of the same registry, or official ones. Needing those of a third
registry works only for people who added it too
([how to check it](../commands/README.md#is-a-registry-ready-to-be-published)).

### Rules of a registry

A file `registry.toml` at the root of a registry says how it is maintained. `ferro formula
check` reads it; those who install from the registry do not need it.

```toml
rules = "strict"    # every formula follows the rules of the official registry

[hosts]             # the packages whose vendor publishes on a host of its own, and that host
node = "nodejs.org"
```

The strict rules are those of `ferro formula check --strict`: the four platforms, a licence, a
homepage, a `package.repository` that the artifacts come from (or the host given in
`[hosts]`), and a test command. A file that cannot be read, or that asks for rules FERRO does
not know, is a problem.

## Withdrawn versions

`ferro tap withdraw` writes `formulas/<package>/<version>.withdrawn` in place of the formula
([what it does](../commands/README.md#withdrawn-versions)):

```toml
# formulas/tool/1.1.0.withdrawn
schema = 1
name = "tool"
version = "1.1.0"          # "*", in all.withdrawn: the whole package
date = "2026-12-23"
severity = "dangerous"     # or "broken"
reason = "sends the environment to its author"
instead = "1.1.1"          # optional: a version of this package that the registry has
artifacts = ["<SHA-256>"]  # what the formula gave, to know it from something else later
```

`all.withdrawn` has them by version, in a table:

```toml
[versions]
"1.1.0" = ["<SHA-256>"]
"1.1.1" = ["<SHA-256>"]
```

There is one file per version, named as the formula wrote it: `ferro tap withdraw` puts it in
place of any other about the same version (`1.1` and `1.1.0`), and keeps the digests that an
earlier one had. When it withdraws the version that another withdrawal advised, that advice
becomes the new one, or goes.

It is signed as formulas are, by whoever signs those of its package, and in a registry that
[delegates](#delegations) packages it is used only in the directory of its package. When a
formula of that version is there as well, the withdrawal wins; `tap sign` and `formula check`
refuse the two together, a reason that is too long, has an address, quotes or characters that are not seen, and an
`instead` that the registry does not have. When it is read, whoever signed it, the reason is
cleaned the same way and such an `instead` is left out. Fields that are not known are
ignored, a severity that is not known counts as `dangerous`, and a file that cannot be read
is pointed out without keeping the registry from being used.

FERRO 0.44 and earlier do not read these files, and say nothing of them: for them the version
is gone, without a reason. In the official catalog, FERRO 0.40.1 to 0.43 can even install it
still: when all that the catalog has left of the package needs a newer FERRO, they use the
formula they embed, which may be the withdrawn one.

## What the projects say

`ferro formula bump --health` writes `formulas/PROJECTS.health`
([what it does](../commands/README.md#what-the-projects-say-of-themselves)), one line for each
package:

```toml
schema = 1
checked = "2026-12-28"     # the day the projects were asked

[packages]
"go" = { repository = "https://go.googlesource.com/go", latest = "1.27.5", released = "2026-12-08", by = "file" }
"mkcert" = { repository = "https://github.com/FiloSottile/mkcert", latest = "1.4.4", released = "2022-04-26" }
"tool" = { repository = "https://github.com/acme/tool", archived = ["2026-12-07", "2026-12-14", "2026-12-28"], instead = "other" }
```

| Key | |
|---|---|
| `repository` | The `package.repository` of the formula when it was asked. Once the formula has another one, the line says nothing any more |
| `latest`, `released` | The latest release, and its day. `by = "file"`: the day of its file, where the vendor gives no other |
| `newest` | In place of `latest` for a version of four numbers (`25.0.5.1+2`): FERRO 0.56 and earlier, which cannot read it, would leave aside the whole file |
| `archived`, `missing` | The days it was seen archived, or was not found: the first ones, at most three |
| `checked` | When this project did not answer the last time, the day it did |
| `instead` | Written by hand, and kept: another package to use, of this registry or of Homebrew (`homebrew/other`) |

It is optional, and signed with the rest of the registry. When it cannot be read, nothing is said
of any project, `ferro tap info` gives the reason, `ferro formula check` refuses it, and every
formula is there all the same. Fields that are not known are ignored. A registry speaks of its own
packages only. FERRO 0.46 and earlier do not read it, and use the registry as before.

In a registry that [delegates](#delegations) packages, the keys of the registry sign it, as it
speaks of all of them: its name is in capitals, which no pattern such as `p*` can match. Only a
delegation of every package (`*`) signs it in their place.

## The policy that a registry carries

`formulas/RULES.policy` is a [policy](../policies/README.md), written as `policy.toml` is, for those
who [follow it](../commands/README.md#ferro-policy-follow-registry---yes--unfollow---yes), since FERRO 0.54. For
all the others it does nothing: adding a registry brings no rule. It is optional, and can be all that a
registry holds. `ferro tap sign` and `ferro formula check` refuse one that cannot be read.

As for `PROJECTS.health`, the capitals of its name keep it out of every pattern but `*`. It is followed
only when the keys of the registry signed it, and not those of a delegation. FERRO 0.53 and earlier do
not read it, and use the registry as before.

## Signed registries

A registry is signed with `ferro tap sign <directory> --key <file>`, which writes two
files at its root:

```toml
# ferro-registry.toml
# Written by `ferro tap sign`, and signed in ferro-registry.sig: sign again after any change.
schema = 1
version = 4               # one higher at every signing
signed_at = "2026-11-29"
expires = "2027-02-27"    # not used from this day on (UTC)

[[file]]
path = "formulas/tool/tool-1.4.0.toml"
sha256 = "<the SHA-256 of the file>"
```

and `ferro-registry.sig`, the Ed25519 signature of `ferro-registry.toml` exactly as
it is written (128 hexadecimal characters). Every file under `formulas/` is listed;
links are refused. Files outside `formulas/` (a README, the CI) are not covered. The
version goes from 1 to 9223372036854775807; another one is refused.

`tap sign` and `tap delegate`, `--add` included, first read the formulas about to be
signed, and the withdrawals. They list all that is wrong and write nothing when a formula is
not valid, has the version of another one of the same package or, in a registry that delegates packages, is
not in the directory of its name. Without a delegation, the last case is a warning.

Since each formula carries the SHA-256 of its artifacts, the signature covers the
artifacts too: a signed registry says who published the formulas and, through them,
which files may be installed. In the terms of
[TUF](https://theupdateframework.io/), the manifest is the signed metadata, its
version protects from rollbacks and its expiry from frozen metadata. A registry can
be signed by several keys (`ferro-registry.sig` holds one signature per line), and
its users choose how many must have signed (`ferro tap add --threshold`); `ferro tap
key` changes the keys they trust.

### Delegations

The keys of a registry can delegate some packages to another key, as TUF's
delegated targets do: a team signs its own packages, without the registry's keys,
and can sign nothing else.

The packages of a delegation are the directories under `formulas/`: with `tool`, the team
signs what is in `formulas/tool/`. Since FERRO 0.40.1 a formula there named otherwise is
not used, whoever signed it. **FERRO 0.40.0 and earlier did not compare the two**: they
install a formula of any name from there, and credit it to the registry's keys. See
[what a delegated key can do](../security/README.md#what-a-delegated-key-can-do).

```toml
# in ferro-registry.toml, signed by the registry's keys
[[delegation]]
name = "team"
key = "ed25519:…"
packages = ["lib*", "tool"]   # names, or prefixes ending with *
```

`key` is one key or several and a threshold (`"2 of ed25519:…, ed25519:…"`). The root
manifest then lists no file of those packages: they are listed by
`delegations/team.toml`, a manifest of the same form (with its own version and
expiry), signed by enough of the delegated keys in `delegations/team.sig` (one
signature per line). It may declare `[[delegation]]` of its own, within its packages,
listed in `delegations/<name>.toml` too, four levels deep at most. A delegated
manifest that lists a file of a package it is not delegated (or that it delegates
further), too few signatures, an older version than one already seen and an expired
one are refused, and the whole registry with them. Without a delegated manifest, its
packages can have no file in the registry.

### Rotations

```toml
# rotations/1.toml, signed in rotations/1.sig by the keys it replaces and by those it announces
schema = 1
number = 1
keys = "ed25519:…"           # or "2 of ed25519:…, ed25519:…"
signed_at = "2026-11-29"
```

Rotations are numbered from 1 without a gap and applied in order; see
[`ferro tap rotate`](../commands/README.md#rotations).

## The official registry

[`registry/official/`](../../registry/official) is embedded in the `ferro` binary:
a fresh FERRO knows these packages without a network. Every formula there is checked
by the tests, has a binary or a source for the four platforms, and the CI installs and runs each
of them on each platform. The same catalog is then published on its own: `ferro update`
takes [the newest one](../commands/README.md#the-official-catalog), without a new `ferro`.

A FERRO already installed reads the catalogs to come. A formula with a field or a `schema`
it does not know is left out, that one alone, and another version of the package takes its
place if there is one: the change must be understood by a released FERRO before the formulas
of packages people already have use it.

### What FERRO compiles

Some projects publish no program for some machines, or none at all: `tree` and `tokei` anywhere,
`eza` for macOS. For Apple Silicon and Linux, the CI of FERRO compiles them, so that nobody needs
a compiler: [`made.yml`](../../.github/workflows/made.yml), each week.

- It compiles the source that the formula names, isolated, twice, and publishes nothing when both
  builds differ.
- What compiles has no right on anything; another job signs.
- Each archive is signed, as the binaries of FERRO are, and its signature is beside it
  (`….tar.gz.sigstore.json`). FERRO refuses one signed by anything else than this workflow.
- The `[source]` stays in the formula: `ferro install --build-from-source` compiles it on your
  machine, and `ferro reproduce` tells whether your build is the same twice.
- They need macOS 11, or glibc 2.35 on Linux. On an Intel Mac, these packages are compiled
  when they are installed.

## Provenance

`package.repository` says where the project lives. FERRO compares each artifact with
it:

| The artifact comes from | Origin |
|---|---|
| The repository itself: the same host and the same `owner/project` path (`https://github.com/BurntSushi/ripgrep/releases/download/…`) | its repository |
| A package registry the project publishes its sources to: `static.crates.io/crates/…`, `files.pythonhosted.org`, `registry.npmjs.org` | crates.io, PyPI, npm |
| `https://maxlestage.github.io/FERRO/dl/made/…` | the CI of FERRO, [which compiled it](#what-ferro-compiles) |
| Anywhere else, or no repository is declared | that host, not its repository |

`ferro formula check` notes the artifacts that do not come from the repository, and a
formula without one; `ferro info` and `ferro audit` show the origin of each installed
package. A registry whose policy is `--provenance declared` refuses those packages
(see [trust policies](../commands/README.md#trust-policies)). Every official formula
declares its repository, and the CI checks that its artifacts come from it or from
crates.io. The exceptions are what FERRO compiles itself, and the vendors that publish on a host of their own: Docker
(`download.docker.com`), .NET (`builds.dotnet.microsoft.com`), Go (`go.dev`), Helm
(`get.helm.sh`), kubectl (`dl.k8s.io`), Node.js (`nodejs.org`) and rustup
(`static.rust-lang.org`); a test holds each of them to that host.

## Build attestations

FERRO looks for the build attestation of each artifact where its project publishes
it, and verifies it (see [security](../security/README.md)):

| The artifact comes from | Its attestations are looked for at |
|---|---|
| A release on GitHub (`https://github.com/<owner>/<repo>/releases/download/…`) | `https://api.github.com/repos/<owner>/<repo>/attestations/sha256:<digest>` |
| npm (`https://registry.npmjs.org/<name>/-/<name>-<version>.tgz`) | `https://registry.npmjs.org/-/npm/v1/attestations/<name>@<version>` |
| PyPI (`https://files.pythonhosted.org/…/<file>`) | `https://pypi.org/integrity/<project>/<version>/<file>/provenance` |
| What [FERRO compiled](#what-ferro-compiles) | The address of the archive, and `.sigstore.json` |

Elsewhere, a formula says where they are, next to the artifact:

```toml
[[binary]]
os = "linux"
arch = "x86_64"
url = "https://example.org/tool-1.0.0-linux.tar.gz"
sha256 = "…"
attestation = "https://example.org/tool-1.0.0-linux.tar.gz.sigstore.json"
```

`attestation` is accepted in `[source]` too. The document is a Sigstore bundle, a
list of them (`{"attestations": [...]}`) or the attestations of a PyPI file. The
repository its certificate names must be `package.repository`: an attestation made
in another repository refuses the artifact. For what FERRO compiled, it must be that of
FERRO.
