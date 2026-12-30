# Development

```sh
cargo build                   # the workspace
cargo test --workspace        # unit tests and the `ferro` binary end to end
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo deny check                                   # dependencies (cargo install cargo-deny)
cargo run -p ferro-cli -- install ripgrep     # the binary is named `ferro`
FERRO_HOME=/tmp/ferro cargo run -p ferro-cli -- doctor
```

FERRO itself is written in Rust. Around it there are two languages, and no other: Shell for what
starts programs (`scripts/*.sh`), and [Rythme](https://maxlestage.github.io/Rythme/) for what
reads, compares and asks the web (`scripts/*.ry`), always in its latest version:

```sh
ferro install rythme
rythme fmt --check scripts && rythme check scripts/*.ry && rythme test scripts
```

The tests of a `.ry` file are in it. The CI checks them with the Rythme published that day, from
its own installer. Nothing that FERRO does on a user's machine needs Rythme.

The tests need no network: packages are made up, built in memory and served by a
local HTTP server (`ferro-testkit`), malicious archives included.

What FERRO reads in a formula or a cask of another tap is shown, as JSON, by
`cargo run -p ferro-brew --example tap-version -- FILE…`.

Another reader, in Rythme, does the same work on its own, so that each finds the mistakes of the
other. [`scripts/taps-watch.sh`](../../scripts/taps-watch.sh) downloads the 100 formulas and the
100 casks that people install most from other taps than Homebrew's own, says how many can be read,
weighted by their installs, and which forms cannot, then has both readers read them:

```sh
scripts/taps-watch.sh /tmp/taps
```

It fails when they do not say the same of a file, and names it. Find which one is wrong, add the
form, made up, to `crates/ferro-brew/tests/fixtures/tap-versions.txt`, which the tests of both
read, and correct that one. [`taps.yml`](../../.github/workflows/taps.yml) runs it each week. On 26
December 2026, 96 of the formulas (98.8 % of their installs) and 99 of the casks (99.5 %) were read.

That is their version. What FERRO would install of them on a system, or why it refuses, is shown by:

```sh
cargo run -p ferro-brew --example tap-install -- arm64_tahoe FILE…
```

On 29 December 2026, 82 of the formulas (94.6 %) and 97 of the casks (99.6 %) were followed to the
end for a Mac with Apple Silicon, 78 (90.6 %) and 96 (99.1 %) for Linux x86_64: this reads their
files, and installs nothing. The reader is `crates/ferro-brew/src/elsewhere`: `syntax` reads the
text, `eval` follows it, and `formula` and `cask` hold the words of each; `needs` follows the
conditions that a tap writes itself. A word that is not there is refused; it is never passed over,
but for those of `ASIDE`, which change nothing of what is installed.

## The packages FERRO compiles

[`scripts/made.sh`](../../scripts/made.sh) does all of it, and [`made.yml`](../../.github/workflows/made.yml)
runs it on the three machines, every Tuesday and by hand:

1. `plan`: each official formula that has a `[source]` is brought to the latest release of its
   project. Those that lack an archive for a machine are to be compiled, on each one.
2. `make`, on each machine: `ferro reproduce --pack`. An archive that asks for a glibc newer than
   2.35, or for a macOS newer than 11, is thrown away.
3. The archives are signed, and [`pages.yml`](../../.github/workflows/pages.yml) publishes them under
   `dl/made/`. A deployment replaces the whole site: `keep` first takes back all those that are there,
   and nothing is deployed when one is missing or changed. They stay for good: a FERRO
   that was not updated may ask for an old one.
4. Once they answer, `write` puts them in the formulas, and the commit goes to `dev`: its CI
   installs them on each machine before anyone has the new catalog. A formula that somebody changed on
   `dev` while its source was compiled is left as it is (`take`): the next Tuesday sees it.

A formula is written only when all its machines have their archive; the others keep the version they
had. To add a package: a formula with a `[source]` and a `[build]` that needs nothing else than a
compiler, and no `[[binary]]` for the machines its project leaves out.

## The CI

The CI runs the tests on the four supported platforms (macOS Apple Silicon and
Intel, Linux x86_64 and ARM64), then installs and runs the official packages with
the freshly built binary, and audits the dependencies with cargo-deny
(`deny.toml`, `site/deny.toml`). The website (`site/`) is a separate Cargo workspace.

## The last catalog for Intel Macs

`crates/ferro-brew/data/last-intel.json.xz` is [what Homebrew last compiled for Intel
Macs](../homebrew/README.md#intel-macs), as its formulas said on the evening of 27 August 2026 (commit
`a5783fb0df65b1eeeaee4dbdf7e0c41b133c72ac` of homebrew-core), in the form of its own catalogs.
[`scripts/last-intel.sh`](../../scripts/last-intel.sh) downloads that commit and makes the file again:

```sh
scripts/last-intel.sh /tmp/last-intel            # is it the file of this repository, byte for byte?
scripts/last-intel.sh /tmp/last-intel ask        # does ghcr.io say the same of each file?
scripts/last-intel.sh /tmp/last-intel compare    # this reader, against the catalogs signed today
```

[`last-intel.ry`](../../scripts/last-intel.ry) reads the formulas as text, and runs none. What it is not
sure of leaves the formula out. The same reader, on the formulas of 27 December 2026, says the same as
the three catalogs Homebrew signed for these Macs that day for 8,769 of 8,806 entries: 9 are not read
(glibc and what Homebrew's own Ruby is made of, which no Mac installs); 24 have a message that depends
on the machine, replaced by where to read it; the 4 others differ in a licence (2), in a variable of a
service that is for other processors (etcd), or in how a version is written (freeling). The list has the
8,383 packages that had a file for these Macs; 181 had none. Asked on that day, ghcr.io said the same of
8,382 of these files; it had no manifest any more for the last one (promtail, which Homebrew had
disabled). The file does not change any more. It holds texts of homebrew-core, under the BSD 2-Clause licence that is
[beside it](../../crates/ferro-brew/data/last-intel.LICENSE.txt).

## The most requested, on a real Mac

What FERRO plans is one thing, what a Mac then has is another.
[`scripts/most-requested.sh`](../../scripts/most-requested.sh) installs with FERRO the 200 packages and
the 100 applications that people ask most of Homebrew
([`most-requested.ry`](../../scripts/most-requested.ry) reads its public figures), on a Mac that has a
real Homebrew, and removes them, a few at a time. Homebrew says whether it sees each one and whether a
library is missing, macOS whether it accepts the signatures, and a command is started when it is clear
which one. What does not pass is tried again alone, then with Homebrew on the same machine: it is a
fault of FERRO, and exit code 1, only when Homebrew does better.

```sh
FERRO=target/release/ferro scripts/most-requested.sh packages --top=20    # for a machine made for tests
FERRO=target/release/ferro scripts/most-requested.sh applications --top=20 --after=100
```

[`most-requested.yml`](../../.github/workflows/most-requested.yml) does it each week on three Macs of the
CI, and by hand, for more of them or for those that follow. Homebrew is emptied there first, since the
image has `gh`, `node` or `git` already. The table is in the summary of the run; what there was no time
or no room for is in it too, as not tried. Left out, with the reason: what has a kernel extension, a
driver, a VPN or a firewall, as it could cut the machine off.

## What is refused of the whole catalog

A test left out by default reads the whole catalogs that Homebrew publishes for macOS 26 and for Linux, and
counts, by reason, what a new machine would be refused, and the installed applications that could not be
removed. It installs nothing:

```sh
for system in arm64_tahoe x86_64_linux; do
  curl -fsSO "https://formulae.brew.sh/api/internal/packages.$system.jws.json"
done
FERRO_BREW_CATALOGS=$PWD cargo test -p ferro-brew --test whole -- --ignored --nocapture
```

A reason that is neither the choice of Homebrew nor the system it is for is a gap to close.

## Who signs the packages of Homebrew

FERRO refuses a package of Homebrew that the right workflow did not sign, so it has to know which one that
is: the list is in [`brewattest.rs`](../../crates/ferro-core/src/brewattest.rs), as Homebrew has it in its own
`attestation/verifier.rb`. [`scripts/attested.sh`](../../scripts/attested.sh) compares the two, and the roots
of trust of Sigstore ([`signers.ry`](../../scripts/signers.ry)), then verifies the packages people ask most;
[`attested.yml`](../../.github/workflows/attested.yml) runs it twice a week, on Linux and on macOS 26. When it
fails, the list or the roots are corrected, and a version of FERRO is published. Until it is there, an installation
that is refused says how to go on without. On 29 December 2026, the 8,115 packages that can be installed on macOS 26
with Apple Silicon all had an attestation that holds, as had 300 taken at random for macOS 15 and 400 for Linux.

## Power cuts

[`scripts/power-cut.sh`](../../scripts/power-cut.sh) cuts the power under FERRO, on Linux,
as root, in a disk made in a file (ext4). It stops `ferro` at one of its changes, copies
the disk as it is at that moment, without unmounting nor flushing it, mounts the copy in
the same place, and checks that `ferro list` and `ferro verify` tell the truth, that the
next command leaves the package of before or the one of after, whole, and that the
operation can be done again; and that [what Homebrew's catalog
said](../homebrew/README.md#when-the-catalog-has-moved-on) of each package that is installed is
kept, whole. Each cut is tried twice: at once, and after another program
had a file of its own written, which on ext4 writes the names of new files before what
they hold.

And a third time: the FERRO that puts it back in order is stopped too, at a later one of
its changes each time. Other scenarios:

- a package whose files changed since it was installed;
- something that happens between the cut and the next command: a configuration that the
  user edits, the version before removed as `brew cleanup` does, a disk copied to another
  with `cp -a`;
- a file of the user in `bin/` that `install --force` takes the place of;
- a disk that is full from one of the changes on;
- what 0.39 leaves when it is stopped, for this FERRO to put in order (`OLDER` is its
  binary).

The changes are numbered in the order FERRO makes them, and the script fails if it did not
stop at each one when all are asked for. The numbers published here before were wrong: the
script counted each kind of request to the system apart, and had cut at fewer than half of
the changes it said it had. All were measured again with the script as it is now.

23 December 2026:

| | Changes tried | Cuts | Neither the state of before nor the one of after | Problems found |
|---|---|---|---|---|
| Eleven operations | 1,536, all | 4,614 | 0 | 0 |
| A configuration edited before the next command: install, upgrade | 173, all | 523 | 0 | 0 |
| The version before removed meanwhile: upgrade | 100, all | 302 | 0 | 0 |
| The disk copied meanwhile, four operations on Homebrew's package | 411, all | 1,241 | 0 | 0 |
| The same four on FERRO's own package | 160 of 791 | 487 | 0 | 0 |
| A file of the user that `--force` takes the place of | 177, all | 533 | 0 | 0 |
| A package changed since its installation: upgrade, install again, remove | 127 of 632 | 387 | 0 | 0 |
| What 0.39 leaves, nine operations | 279 of 1,379 | 555 | 58 | 0 |
| Btrfs, files cloned from another profile: install, install again, remove | 567, all | 1,707 | 0 | 0 |
| XFS, the same | 567, all | 1,707 | 0 | 0 |
| Btrfs, all that is tried on FERRO's own packages | one in six | 1,774 | 0 | 0 |
| Btrfs, all that is tried on Homebrew's package | one in eight | 705 | 0 | 0 |
| XFS, the same | one in eight | 705 | 0 | 0 |
| A full disk, ten operations | see below | 333 | 0 | 0 |

The eleven operations are install, upgrade, install again, remove, and switch, for
FERRO's own packages and for Homebrew's, and keep a version beside another. The disk is
full from the nth request of each kind on, one n in five, and fewer among the thousands of
writes of an extraction.

27 December 2026, once what the catalog said of each package was kept: install, upgrade,
install again, remove and switch, for Homebrew's package, 512 changes, all, 1,546 cuts on
ext4, no problem found. What is kept of applications was not tried.

The same day, `ferro rollback` of an upgrade (by links), of a removal (from the cache) and of an
installation, the restoration of a snapshot, and `ferro rollback` of an upgrade of two of
Homebrew's packages at once: 567 changes, all, 1,711 cuts on ext4, no problem found. With two
packages, one may be back and the other not: each is the old or the new one, whole, and the same
command goes on. Applications were not tried.

In 42 of the 58 cuts, 0.39 was stopped while it deleted the files of a package it still
said was installed: what is gone cannot come back. FERRO puts back what is left and says
that it is not all there; the script checks that nothing else is lost. In the 16 others it
left a version that nothing recorded: it stays, and FERRO says where, on the screen or, if
it is cut at that moment, in `ferro history`. So do the files of an upgrade that 0.39 had
not finished: the script leaves them out when it compares with the state of before.

These runs found two more defects, corrected since. A package with a service was in its
place before the files of that service were. And on Btrfs, cut right after an installation
was done, the empty file that marks the files being installed (`.ferro-txn-N`) came back
in the directory of the package, and stayed: Btrfs writes what it is asked to, not all
that was done before. It is now taken off for good before the history says that the
operation is done, which costs nothing that could be measured (60 installations of `jq`
and of `ripgrep` on each of ext4, XFS and Btrfs: 1 ms more or less). One that an older
FERRO left goes with the next upgrade of the package; `verify` and `audit` never took it
for a file of the package.

What it costs, 23 December 2026, from a warm cache, nothing downloaded and the attestations
not asked for, the median of 60 installations (15
for go), one version of FERRO after the other in turn, Linux x86_64, 4 processors, a cloud
container on which other programs were compiling:

| Installed | 0.39 | Now |
|---|---|---|
| `tree`, from Homebrew | 64 ms | 76 ms |
| `jq`, from Homebrew | 42 ms | 46 ms |
| `go`, from Homebrew | 1,409 ms | 1,588 ms |
| `jq`, from the official registry | 41 ms | 36 ms |
| `go`, from the official registry | 1,211 ms | 1,377 ms |

What is left is the time the disk takes to write the files. That container's disk is
fast, and mounted so that it does not wait for its own cache to be emptied (`nobarrier`):
a slower disk costs more. The request is for the whole disk, so that FERRO also waits for
what other programs were writing to it.

The request for the whole disk is trusted only where it is known to answer: ext4, XFS,
Btrfs and tmpfs, on Linux 5.8 and later. Elsewhere each file is asked for by itself, and
never the whole machine. On a FUSE disk (bindfs), tried by hand by copying it right after
`ferro brew install jq`, 28 of its 35 files were empty with 0.39; now they are all there
(one is empty in the package too). That costs little for a small package and much for one
of thousands of files: 81 ms then 83 ms for `jq` (10 installations), 4.3 s then 14.9 s for
`go` (3 installations).

On an overlayfs, the layered disk of most containers, 23 December 2026, on the same machine,
busier, the median and between brackets the extremes. *Before* is the FERRO that asked the
whole machine to write, twice for each installation; 400 MB are what another program had
just written on the same machine:

| Installed, from Homebrew | 0.39 | Before | Now |
|---|---|---|---|
| `jq` (60 installations) | 93 ms (65-141) | 111 ms (67-182) | 121 ms (55-180) |
| `go` (9) | 1.5 s (1.4-1.7) | 5.0 s (2.5-5.9) | 4.9 s (2.2-5.6) |
| `jq`, 400 MB waiting (15) | 148 ms (40-194) | 182 ms (68-525) | 172 ms (70-262) |
| `go`, 400 MB waiting (7) | 3.8 s (2.1-4.8) | 10.0 s (5.4-14.5) | 7.2 s (4.5-12.6) |

Not covered:

- What the steps after an installation write elsewhere than in the directories packages
  share (`bin`, `etc`, `lib`, `share`, `var` and the like) and in the packages being
  installed: the home of the user, another package. It is in the memory of the system for
  up to half a minute, as with any program. On a disk that is asked file by file, a file
  that could not be written is not always known.
- A link, that a power cut left without the line of the journal that announced it. It is
  known by where it leads and by its time: a link into the same version made by someone
  else within a minute of the last line, and before the machine started again, is taken for
  one of FERRO. If FERRO was only killed, no line is missing and nothing is guessed.
- On a full disk, `ferro cleanup` makes room, but `ferro uninstall` has to write in the
  database first.
- Not tried: macOS, where the requests are others; disks other than ext4 and that FUSE;
  applications (*casks*), `ferro self update`, the update of a registry and that of the
  official catalog, which are written to the disk first too but are not in the script; the services and the steps
  after an installation.
- A disk that says something is written when it is not cannot be helped.

## Rules

- One crate per responsibility; no circular dependencies; the engine does not know
  the command line.
- `unsafe` is forbidden. Clippy warnings fail the build.
- A dependency is added with its reason, next to it in `Cargo.toml`.
- Nothing is installed in place: every change goes through a transaction that can be
  undone.
- What is said to be done is on the disk, not only in memory (`ferro_platform::flush`).
- An error says what happened and, when FERRO knows, what to do.

## Adding a package to the official registry

Write `registry/official/formulas/<name>/<name>.toml` (see
[Formulas](../formulas/README.md); `ferro formula new` writes one to fill in), with:

- a binary for each of the four platforms where the project publishes one (static
  `musl` builds preferred on Linux), and a `[source]` with a `[build]` for the
  platforms without one (for a Rust tool, its crates.io package: `.crate`);
- digests you computed from the published files (`ferro formula digest`), compared
  with the checksums the project publishes when there are some;
- its licence (an SPDX expression, as the project states it), homepage and a test
  command.

One command says whether the registry can be published, all of it or what you changed:

```sh
ferro formula check registry/official                                    # the texts, at once
ferro formula check registry/official/formulas/tool --run                # one package, tried
ferro formula check registry/official --run --against <another copy>     # what changed
```

`registry/official/registry.toml` asks for the [strict
rules](../formulas/README.md#rules-of-a-registry), and says which packages come from another
site than their repository. The tests of the repository check the same. The CI installs **every**
official package on the four platforms, builds from source included, runs its test
commands and audits the installation.

### What the projects say of themselves

Every Monday, [`catalog.yml`](../../.github/workflows/catalog.yml) runs
[`ferro formula bump --health`](../commands/README.md#what-the-projects-say-of-themselves) on the
official registry, before anything runs a program of others, with the token of the workflow. What
the projects answer goes to `dev` in `registry/official/formulas/PROJECTS.health`, which the
published catalog and the binaries take with the formulas. The run has a warning for each project
that is archived, moved or not found:

- moved: check that it is the same project, then correct `repository` in its formula. `ferro
  formula bump` follows the redirection without a word, whoever has the address now;
- archived or gone: once it is sure, those who have the package [are
  told](../commands/README.md#when-a-project-is-archived-or-gone). There are 14 days to look for
  another source, or for a package to advise (`instead`, in the file).

Everything works without the file: nothing is said of the projects then.

Rythme has no release on GitHub: the same workflow installs the latest one from its own host, in a
job that has no right, asks it for its version, and gives it to `ferro formula bump --version`.

[`scripts/projects-probe.ry`](../../scripts/projects-probe.ry) asks GitHub and GitLab the same and
only prints. [`projects.yml`](../../.github/workflows/projects.yml) runs it when it is started by
hand, with a token that can only read.

### Withdrawing an official version

A version that proves broken or dangerous is withdrawn, so that those who have it are told
([what it does](../commands/README.md#withdrawn-versions)):

```sh
ferro tap withdraw registry/official jq@1.8.1 --severity broken --instead 1.8.2 --reason "…"
```

The file goes with the commit. The next published catalog has it, as the binaries built from
there. Nothing is signed by hand, and the tests check what `ferro tap sign` would. The
version is not published again under the same number: `ferro formula bump` leaves it out.

A package can be withdrawn whole, or in its only version: nothing else has to change for the
CI to pass and publish it, unless another official package needs it. `ferro tap withdraw` then
says which one: it is withdrawn too, or changed, in the same commit, since the CI installs
every package (today: `colima`, which needs `lima`). The number of packages in the three `README` files, the table
below and the translated descriptions of the site can be put right later: until then the
tests count the packages that were withdrawn with the others. They name no official package
as if it was always there, nor does the CI ([`scripts/one-package.sh`](../../scripts/one-package.sh)
chooses the one it tries alone): a new test takes one from the registry too.

A replacement published next to a withdrawal must be readable by the versions already out
(`schema = 1`, no new field): otherwise FERRO 0.40.1 to 0.43 go back to the formula they
embed, which may be the withdrawn one.

### Publishing the catalog

On `dev` and `master`, once the four platforms passed, the CI packages the formulas of the
commit ([`scripts/catalog.sh`](../../scripts/catalog.sh)), signs the archive as it signs
the binaries, and tries it with the `ferro` of the same run
([`scripts/catalog-check.sh`](../../scripts/catalog-check.sh)): taken as it is, refused
without its signature or with the binary in its place. It is published with the binaries. If
this job fails, the rest is published with the catalog that was online: every FERRO keeps the one
it has.

Its number is that of the run, times 100, plus the attempt; the binaries of a run embed the
number of the run times 100. Runs are counted for all branches together, and a run started
again has a higher attempt, so that it only grows. **If `ci.yml` is renamed**, GitHub counts
from 1 again: `CATALOG_RUNS_BEFORE`, in that file, must then be at least the last number
reached (and `ferro self update` and `ferro update` of the versions already out would no
longer accept anything it signs: they know the name of the file). A `ferro` built anywhere
else has the number 0, not known.

A catalog is not taken any more 45 days after it was made; [`catalog.yml`](../../.github/workflows/catalog.yml)
starts the CI on Mondays when three weeks of them are left, or when none is published, if nothing
else did.

What goes online is chosen by [`scripts/binaries.sh`](../../scripts/binaries.sh), in
[`pages.yml`](../../.github/workflows/pages.yml): the run that led there, or the last successful one
of `dev` that this repository started (the branch of a pull request can have the same name). Each
archive must have its SHA-256 and the signature of `ci.yml` on `dev`; a FERRO or a catalog with a
lower number than those online is refused, so that a slow run does not undo a newer one. To go back,
revert the commit on `dev`. The steps are tried with a `gh` and a `curl` that ask nobody anything
(`crates/ferro-cli/tests/publishing.rs`).

### The official catalog

| Package | Version | Licence | Linux x86_64 / arm64 | macOS Intel / Apple Silicon |
|---|---|---|---|---|
| actionlint | 1.7.12 | MIT | binary / binary | binary / binary |
| age (`age`, `age-keygen`) | 1.4.0 | BSD-3-Clause | binary / binary | binary / binary |
| asdf | 0.20.2 | MIT | binary / binary | binary / binary |
| ast-grep | 0.51.4 | MIT | binary / binary | binary / binary |
| atuin | 18.29.0 | MIT | binary / binary | binary / binary |
| azcopy | 10.34.4 | MIT | binary / binary | binary / binary |
| bat | 0.27.0 | MIT OR Apache-2.0 | binary / binary | binary / binary |
| biome | 2.6.12 | MIT OR Apache-2.0 | binary / binary | binary / binary |
| bottom (`btm`) | 0.15.0 | MIT | binary / binary | binary / binary |
| buf | 1.76.0 | Apache-2.0 | binary / binary | binary / binary |
| bun | 1.5.0 | MIT | binary / binary | binary / binary |
| caddy | 2.11.9 | Apache-2.0 | binary / binary | binary / binary |
| ccache | 4.14.4 | GPL-3.0-or-later | binary / binary | binary / binary |
| chezmoi | 2.75.0 | MIT | binary / binary | binary / binary |
| cloudflared | 2026.12.2 | Apache-2.0 | binary / binary | binary / binary |
| cmake (`cmake`, `ctest`, `cpack`) | 4.5.2 | BSD-3-Clause | binary / binary | binary / binary |
| colima | 0.10.3 | MIT | binary / binary | binary / binary |
| cosign | 3.1.7 | Apache-2.0 | binary / binary | binary / binary |
| croc | 11.7.5 | MIT | binary / binary | binary / binary |
| delta | 0.25.0 | MIT | binary / binary | **built** / binary |
| deno | 2.9.10 | MIT | binary / binary | binary / binary |
| difftastic (`difft`) | 0.72.0 | MIT | binary / binary | binary / binary |
| direnv | 2.38.2 | MIT | binary / binary | binary / binary |
| dive | 0.13.1 | MIT | binary / binary | binary / binary |
| docker | 29.10.2 | Apache-2.0 | binary / binary | binary / binary |
| docker-buildx | 0.39.1 | Apache-2.0 | binary / binary | binary / binary |
| docker-compose | 5.8.1 | Apache-2.0 | binary / binary | binary / binary |
| doctl | 2.20.0 | Apache-2.0 | binary / binary | binary / binary |
| dotnet (`dotnet`, `dnx`) | 10.0.405 | MIT | binary / binary | binary / binary |
| dprint | 0.67.2 | MIT | binary / binary | binary / binary |
| dua-cli (`dua`) | 3.2.0 | MIT | binary / binary | binary / binary |
| duf | 0.9.1 | MIT | binary / binary | binary / binary |
| dust | 1.2.8 | Apache-2.0 | binary / binary | binary / binary |
| eza | 0.23.5 | EUPL-1.2 | binary / binary | **built** / **built** |
| fd | 10.5.2 | MIT OR Apache-2.0 | binary / binary | binary / binary |
| flyctl | 0.5.40 | Apache-2.0 | binary / binary | binary / binary |
| fnm | 1.39.0 | GPL-3.0-only | binary / binary | binary / binary |
| fzf | 0.76.0 | MIT | binary / binary | binary / binary |
| gh | 2.108.0 | MIT | binary / binary | binary / binary |
| git-cliff | 2.14.2 | MIT OR Apache-2.0 | binary / binary | binary / binary |
| git-lfs | 3.8.1 | MIT | binary / binary | binary / binary |
| gitleaks | 8.30.1 | MIT | binary / binary | binary / binary |
| gitui | 0.28.1 | MIT | binary / binary | binary / binary |
| glab | 1.141.0 | MIT | binary / binary | binary / binary |
| glow | 3.1.0 | MIT | binary / binary | binary / binary |
| go (`go`, `gofmt`) | 1.27.5 | BSD-3-Clause | binary / binary | binary / binary |
| golangci-lint | 2.16.0 | GPL-3.0-only | binary / binary | binary / binary |
| goreleaser | 2.20.7 | MIT | binary / binary | binary / binary |
| grype | 0.124.0 | Apache-2.0 | binary / binary | binary / binary |
| gum | 2.0.2 | MIT | binary / binary | binary / binary |
| helm | 4.3.3 | Apache-2.0 | binary / binary | binary / binary |
| herdr | 0.9.5 | Apache-2.0 | binary / binary | binary / binary |
| hexyl | 0.17.0 | MIT OR Apache-2.0 | binary / binary | binary / binary |
| hyperfine | 2.0.0 | MIT OR Apache-2.0 | binary / binary | binary / binary |
| jaq | 3.2.0 | MIT | binary / binary | binary / binary |
| jj | 0.48.0 | Apache-2.0 | binary / binary | binary / binary |
| jq | 1.8.2 | MIT | binary / binary | binary / binary |
| just | 1.60.0 | CC0-1.0 | binary / binary | binary / binary |
| k6 | 2.4.0 | AGPL-3.0-only | binary / binary | binary / binary |
| k9s | 0.60.0 | Apache-2.0 | binary / binary | binary / binary |
| kubeconform | 0.8.0 | Apache-2.0 | binary / binary | binary / binary |
| kubectl | 1.38.0 | Apache-2.0 | binary / binary | binary / binary |
| kustomize | 5.8.3 | Apache-2.0 | binary / binary | binary / binary |
| lazydocker | 0.25.2 | MIT | binary / binary | binary / binary |
| lazygit | 0.68.0 | MIT | binary / binary | binary / binary |
| lf | 42 | MIT | binary / binary | binary / binary |
| lima (`limactl`, `lima`) | 2.3.1 | Apache-2.0 | binary / binary | binary / binary |
| lsd | 1.2.0 | Apache-2.0 | binary / binary | binary / binary |
| mdbook | 0.5.4 | MPL-2.0 | binary / binary | binary / binary |
| micro | 2.0.15 | MIT | binary / binary | binary / binary |
| miller (`mlr`) | 6.25.0 | BSD-2-Clause | binary / binary | binary / binary |
| mise | 2026.12.15 | MIT | binary / binary | binary / binary |
| mkcert | 1.4.4 | BSD-3-Clause | binary / binary | binary / binary |
| moor | 2.20.0 | BSD-2-Clause | binary / binary | binary / binary |
| neovim (`nvim`) | 0.13.0 | Apache-2.0 AND Vim | binary / binary | binary / binary |
| ninja | 1.13.2 | Apache-2.0 | binary / binary | binary / binary |
| node (`node`, `npm`, `npx`) | 26.15.1 | MIT | binary / binary | binary / binary |
| nushell (`nu`) | 0.118.0 | MIT | binary / binary | binary / binary |
| oha | 1.17.0 | MIT | binary / binary | binary / binary |
| openjdk (`java`, `javac`, `jar`, `jshell` and 26 others) | 25.0.5.1+2 | GPL-2.0-only WITH Classpath-exception-2.0 | binary / binary | binary / binary |
| opentofu (`tofu`) | 1.13.13 | MPL-2.0 | binary / binary | binary / binary |
| oras | 1.5.0 | Apache-2.0 | binary / binary | binary / binary |
| ouch | 0.8.3 | MIT | binary / binary | binary / binary |
| ov | 0.55.0 | MIT | binary / binary | binary / binary |
| pandoc | 3.15 | GPL-2.0-or-later | binary / binary | binary / binary |
| pastel | 0.12.0 | MIT OR Apache-2.0 | binary / binary | binary / binary |
| pnpm | 12.30.1 | MIT | binary / binary | binary / binary |
| powershell (`pwsh`) | 7.7.1 | MIT | binary / binary | binary / binary |
| procs | 0.14.12 | MIT | binary / binary | binary / binary |
| protoc | 37.1 | BSD-3-Clause | binary / binary | binary / binary |
| python (`python3`, `pip3`, `pydoc3`, `idle3`) | 3.15.3+20261215 | Python-2.0 | binary / binary | binary / binary |
| python3.12 (`python3.12`, `pip3.12`, `pydoc3.12`, `idle3.12`) | 3.12.16+20261215 | Python-2.0 | binary / binary | binary / binary |
| python3.13 (`python3.13`, `pip3.13`, `pydoc3.13`, `idle3.13`) | 3.13.18+20261215 | Python-2.0 | binary / binary | binary / binary |
| python3.14 (`python3.14`, `pip3.14`, `pydoc3.14`, `idle3.14`) | 3.14.11+20261215 | Python-2.0 | binary / binary | binary / binary |
| python3.15 (`python3.15`, `pip3.15`, `pydoc3.15`, `idle3.15`) | 3.15.3+20261215 | Python-2.0 | binary / binary | binary / binary |
| rclone | 1.76.1 | MIT | binary / binary | binary / binary |
| ripgrep (`rg`) | 16.0.0 | Unlicense OR MIT | binary / binary | binary / binary |
| rtk | 1.4.0 | Apache-2.0 | binary / binary | binary / binary |
| ruff | 0.17.8 | MIT | binary / binary | binary / binary |
| rustup (`rustup`, `cargo`, `rustc` and 11 others) | 1.29.4 | MIT OR Apache-2.0 | binary / binary | binary / binary |
| rythme | 4.0.2 | LicenseRef-Rythme | binary / binary | binary / binary |
| sccache | 0.22.0 | Apache-2.0 | binary / binary | binary / binary |
| sd | 1.1.0 | MIT | binary / binary | binary / binary |
| shellcheck | 0.12.0 | GPL-3.0-or-later | binary / binary | binary / binary |
| shfmt | 3.15.0 | BSD-3-Clause | binary / binary | binary / binary |
| sops | 3.13.3 | MPL-2.0 | binary / binary | binary / binary |
| starship | 1.28.1 | ISC | binary / binary | binary / binary |
| step | 0.31.1 | Apache-2.0 | binary / binary | binary / binary |
| stylua | 2.7.0 | MPL-2.0 | binary / binary | binary / binary |
| syft | 1.58.0 | Apache-2.0 | binary / binary | binary / binary |
| tailspin (`tspin`) | 7.0.0 | MIT | binary / binary | binary / binary |
| task | 3.55.0 | MIT | binary / binary | binary / binary |
| tealdeer (`tldr`) | 1.9.1 | MIT OR Apache-2.0 | binary / binary | binary / binary |
| television (`tv`) | 0.15.9 | MIT | binary / binary | binary / binary |
| tmux | 3.8a | ISC | binary / binary | binary / binary |
| tokei | 15.0.0 | MIT OR Apache-2.0 | **built** / **built** | **built** / **built** |
| tree | 2.3.2 | GPL-2.0-or-later | **built** / **built** | **built** / **built** |
| tree-sitter | 0.27.3 | MIT | binary / binary | binary / binary |
| trivy | 0.77.0 | Apache-2.0 | binary / binary | binary / binary |
| typos | 1.53.0 | MIT OR Apache-2.0 | binary / binary | binary / binary |
| typst | 0.15.1 | Apache-2.0 | binary / binary | binary / binary |
| uv (`uv`, `uvx`) | 0.14.0 | MIT OR Apache-2.0 | binary / binary | binary / binary |
| vale | 3.33.1 | MIT | binary / binary | binary / binary |
| wasmtime | 52.0.1 | Apache-2.0 WITH LLVM-exception | binary / binary | binary / binary |
| watchexec | 2.9.1 | Apache-2.0 | binary / binary | binary / binary |
| xh | 0.26.3 | MIT | binary / binary | binary / binary |
| yazi (`yazi`, `ya`) | 26.9.1 | MIT | binary / binary | binary / binary |
| yq | 4.55.1 | MIT | binary / binary | binary / binary |
| yt-dlp | 2026.12.12 | GPL-3.0-or-later | binary / binary | binary / binary |
| zellij | 0.46.2 | MIT | binary / binary | binary / binary |
| zola | 0.23.6 | MIT | binary / binary | binary / binary |
| zoxide | 0.11.0 | MIT | binary / binary | binary / binary |

"Built": the project publishes no binary for that platform; FERRO builds it from
source (the crates.io package of a Rust tool, the source archive of tree), isolated,
after showing the build and having it accepted. Every digest was computed from the
published file and compared with what the project publishes: a checksums file
(fzf, just, lazygit, watchexec), a `.sha256` per file (starship, tealdeer, ruff, uv,
deno), the digest of the executable inside (zellij), the digests GitHub shows for
each file (dust, procs, bottom, yazi) or the table of go.dev (Go). On Linux, the
binaries are static, except deno (both architectures) and delta and eza on arm64,
which are linked against the GNU C library: the projects publish no static build
of them. The packages added in 0.37 publish binaries for the four platforms (static
on Linux where the project builds them so); their digests were computed from the
published files, and `ferro formula bump` recomputes them at each new release.

Thirty-one packages come from their vendors so that FERRO needs Homebrew less: gh, node,
cmake, yt-dlp, docker, tmux, glab, pnpm, kubectl, helm, docker-compose, docker-buildx,
ccache, ninja, git-lfs, azcopy, powershell, lima, colima, ast-grep, rtk, tree-sitter,
kustomize, actionlint, oras, doctl, asdf, kubeconform, flyctl, mkcert and herdr. Their
digests were computed from the published files and compared with those of the vendor,
except where none was found: docker, tmux, pnpm, ccache, ninja, azcopy, ast-grep,
tree-sitter and mkcert; docker-buildx lists only its files for Linux, and asdf gives an
MD5. On Linux, ast-grep, cmake, colima (x86_64), lima, ninja, node, powershell and
tree-sitter are linked against the GNU C library (tree-sitter needs 2.39 or newer).
trufflehog is left out: when it runs, it replaces its own file with a newer one, which
no digest covers any more.

The languages come from those who build them for the four platforms, each file compared with
the digest its vendor gives, by `ferro formula bump` too:

- **Python**, from [python-build-standalone](https://github.com/astral-sh/python-build-standalone),
  the builds that uv installs: python.org has none that can be unpacked anywhere. `python` is the
  newest version, and goes from a line to the next; `python3.12` to `python3.15` stay on theirs,
  and all can be there together. The same version is built again with newer libraries, OpenSSL
  among them: the day of the build is in the version (`3.15.3+20261215`), so that `ferro upgrade`
  brings it. The virtual environment of a project is better made with the package of a line: one
  made with `python3` has to be made again when `python` goes to the next. No package has the
  command `python`. `python@3.13`, with an `@`, is `python3.13` too; a line that has no package
  here is Homebrew's.
- **openjdk**, from [Eclipse Temurin](https://adoptium.net): the newest JDK with long-term
  support. JDK 27 is not there: Temurin has no build of it for Intel Macs, and two JDKs would
  have the same commands. Homebrew's `openjdk` is the newest JDK of all: `homebrew/openjdk`, and
  `openjdk@21` for an older one, still come from it. So do the names `java` and `python3`, which
  are Homebrew's own.
- **rustup**, which installs the toolchains, as Homebrew's does. `cargo` and `rustc` are there
  once `rustup default stable` has been run. FERRO upgrades rustup, which would look for a newer
  one of its own after each update and end with an error, as it is not in `~/.cargo`: run
  `rustup set auto-self-update disable` once. A version kept beside another
  (`rustup@1.29.3`) does not run: rustup only knows its own names. `rustup self uninstall` is not
  the way to remove it: it deletes `~/.cargo` and `~/.rustup`, with the toolchains and the
  programs that `cargo install` put there. `ferro uninstall rustup` leaves them.
- **dotnet**, from Microsoft: the newest SDK with long-term support. It needs ICU on Linux, and
  sends how it is used to Microsoft unless `DOTNET_CLI_TELEMETRY_OPTOUT=1` is set.
  `dotnet workload install` writes inside the package: `ferro verify` then reports it as
  modified, and an upgrade, which replaces the package, loses the workloads. Install them again
  after it.

What looks for these finds them from their command, whatever their version:

```sh
export JAVA_HOME="$(dirname "$(dirname "$(realpath ~/.ferro/bin/java)")")"
export DOTNET_ROOT="$(dirname "$(realpath ~/.ferro/bin/dotnet)")"
```

pip does not write in the packages of Python, which an upgrade replaces: they have the
[mark](https://peps.python.org/pep-0668/) that makes it refuse, and say how to make a virtual
environment. Python itself writes there what it compiles, in `__pycache__`: `ferro verify`,
`audit` and `watch` do not take that for a change, and the first two say how many of these
files were [not verified](../security/README.md#what-is-not-there-yet).

When Python ends a line, `ferro formula bump --health` says it, and the CI makes a warning of
it: its formula is then withdrawn or removed. On Linux they need the GNU C library: 2.17, or
2.27 for dotnet.

`npm install -g` writes inside the package of Node.js, and `ferro verify` then reports it
as modified. Give npm a directory of its own: `npm config set prefix ~/.local`.

## Roadmap

| Phase | Content | State |
|---|---|---|
| 1. Foundation | Workspace, CLI, configuration, types, SQLite, directories, logs, `doctor`, `config` | **Done (0.1)** |
| 2. Installation | Downloads, SHA-256, safe extraction, binaries, links, `install`, `uninstall`, `list`, `info` | **Done (0.1)** |
| 3. Formulas | FFM, TOML parser, validation, installing from a formula | **Done (0.1)** for binaries |
| 4. Registry | Official registry, index, `search`, synchronization, third-party registries (`tap`) | **Done (0.3)**: embedded official registry, `search` (0.2), `tap` with Git, archive and local registries, `update` (0.3). Signed registries come with phase 8 |
| 5. Resolver | Version constraints, conflicts, installation plans | **Done (0.5)**: `ferro-resolver`, version requirements in formulas, backtracking, conflicts explained, installed packages and pins respected, cycles |
| 6. Transactions | Staging, atomic activation, history, `rollback`, cleanup | **Done (0.4)**: staging, undo on failure, history, `cleanup` (0.2), snapshots of every operation and `rollback` (0.4) |
| 7. Build engine | Cargo, Make, CMake, Meson, parallel builds, build cache | **Done (0.6)**: `ferro-build`, Cargo, Make, CMake, Meson and custom builds, parallel jobs, verified sources kept in the cache, logs, confirmation before every build, `--build-from-source`. Isolated since 0.9 (phase 8) |
| 8. Advanced security | Signed registries and artifacts, keys, audits, isolation, provenance | **Done (0.10)**: Ed25519 keys (`ferro key`), signed registries (`tap sign`, `tap add --key`, `tap verify`) with protection against tampering, rollbacks and expired metadata, `security.require_signatures` (0.7); provenance of every package, digests of its files and `ferro audit`, dependencies audited in the CI with cargo-deny (0.8); isolated builds: bubblewrap on Linux, sandbox-exec on macOS, Cargo dependencies fetched first and built offline, `build.sandbox` (0.9); trust policies per registry (builds, hosts) and key rotation (0.10). Artifacts are authenticated through the signed manifests that carry their digests |
| 9. Environments | Bundles: export, import, diff, sync; pinning | **Done (0.11)**: `pin`, `unpin`, `pins` (0.2); `ferro bundle export`, `import`, `diff`, `sync --prune`, exact versions with the SHA-256 of each formula for reproducibility, registries and pins included (0.11) |
| 10. Ecosystem | TUI, services, community registry, formula tools, stable release | **Done (0.14)**: `ferro completions` (bash, zsh, fish, elvish, PowerShell), `ferro formula new`, `check`, `digest` (0.12); `ferro services` with systemd and launchd for the user, `[service]` in formulas (0.13); `ferro ui`, the interactive interface (0.14). Community registries are registries anyone can publish, sign and have added with `ferro tap`. A stable release is not planned: FERRO is proprietary, without tags or published releases |

Also in 0.2: `outdated`, `upgrade`, `autoremove` and `cache` (`info`, `list`,
`clean`, `clear`).

## Roadmap from 0.15

The specification is done. The phases that followed it, all done in 0.25:

| Phase | Content | State |
|---|---|---|
| 11. Catalog | 15 to 20 essential tools first, then a second wave; each one checked (licence, binaries, platforms, dependencies, reproducibility) and installed by the CI on the four platforms | **Done (0.16)**: first wave fzf, eza, zoxide, delta, hyperfine, just, starship (0.15); second wave tree, dust, procs, bottom, tokei, tealdeer, watchexec, zellij, lazygit, xh, yazi, ruff, deno, uv, go (0.16): 26 packages |
| 12. Site v2 | The website shows FERRO as it is: installation, features, the catalog with a search, a terminal demonstration, architecture, security (guarantees and limits), measured benchmarks, documentation, roadmap, FAQ, and what each version brought (without releases) | **Done (0.16)**: every text true to FERRO in the three languages, demonstration sessions as `ferro` prints them, the real formula of ripgrep, a searchable catalog generated from `registry/official`, how to get FERRO, what it does not guarantee, the roadmap, the history of every version and a FAQ. Benchmarks come with phase 13, once measured |
| 13. Performance | Parallel downloads, a smarter cache, faster resolution and installation, measured | **Done (0.19)**: artifacts downloaded several at a time into the cache before the installations, `download.parallel` (0.17); packages extracted and digested ahead on several threads, faster extraction, file digests on several threads (0.18); a cache bounded by `cache.max_size_mb`, least recently used artifacts out first, never those of installed packages or of a rollback of the last 20 operations (0.19). Resolution, measured, needed nothing |
| 14. Security, further | Builds that cannot read sensitive files where the system allows it, delegated keys and several signatures, provenance of sources | **Done (0.23)**: isolated builds no longer see the home directory, but for the toolchains they may need, Cargo credentials hidden even there (0.20); registries trusted with several keys and a threshold, co-signatures (`tap sign --add`) (0.21); provenance of sources: `package.repository`, the origin of each artifact, `tap policy --provenance declared`, every official formula checked by the CI (0.22); delegated keys: packages handed over to another key that signs them alone, with rollback protection (`tap delegate`, `tap sign --delegation`) (0.23) |
| 15. Profiles | Environments per project, machine or use, on top of bundles; several versions of a package side by side | **Done (0.25)**: `ferro profile save`, `use`, `list`, `diff`, `show`, `remove`, and the `Ferrofile.toml` of a project (0.24); several versions of a package side by side: `install --side-by-side`, `versions`, `switch`, `uninstall <name>@<version>` (0.25) |

## Roadmap from 0.26

Decided by the owner of the project after 0.25: an installation without Cargo, Heroku
first, and the limits FERRO still states lifted wherever the system allows it.

| Phase | Content | State |
|---|---|---|
| 16. Installation without Cargo | `curl … /install.sh \| sh`: the binaries of the four platforms (static on Linux) built and tested by the CI, packaged with their SHA-256, served by Heroku first (`/install.sh`, `/dl`) and mirrored on GitHub Pages; no tag, no numbered release | **Done (0.26)** |
| 17. Limits lifted | One limit of [Security](../security/README.md) at a time: (a) isolated builds read only what they need (system directories, toolchains; nothing else of the machine), on Linux and macOS, and isolation is required unless turned off; (b) versions side by side can be built from source; (c) delegations with several keys and a threshold, and delegations of delegations; key rotation announced by the registry itself; (d) build attestations of artifacts verified where projects publish them; (e) a deep audit that compares installed files with the registry, not only with the local database; services started with the hardening the service manager offers; (f) the licences of the site's dependencies audited like FERRO's. What cannot be lifted is said plainly | **Done (0.31)**: (a) builds start from an empty root (Linux) or a profile denying every read (macOS) and see only the system and their toolchains; `build.sandbox` is `required` by default; `build.readable` (0.27); (b) versions side by side built from source when they have no binary (0.28); (c) delegations with several keys and a threshold, delegations of delegations, key rotations announced by the registry (0.29); (d) build attestations (Sigstore) found on GitHub, npm and PyPI or named by the formula, verified offline and bound to the declared repository, `security.attestations` (0.30); (e) `ferro audit --deep` against the artifact of the registry, services confined by their manager (`services.hardening`) (0.31); (f) the site's dependencies audited for licences too (0.31). What remains is in [Security](../security/README.md#what-is-not-there-yet) |
| 18. Install, in plain sight | Installing FERRO seen at once on the site, through its own channel | **Done (site)**: an Install button in the navigation of every page (small screens included) and as the main button of the first screen; the command of the very site the page is on (`curl -fsSL <this site>/install.sh \| sh`: Heroku, or its mirror on GitHub Pages) ready to copy; a page of its own (`/<lang>/install/`): three steps, what the script does, the binaries of the four platforms with their SHA-256, update, uninstall, the other address of the script |
| 19. Usage guide | Using FERRO explained on the site, task by task | **Done (site)**: a page of its own (`/<lang>/guide/`, in the navigation of every page): first steps, finding, installing, removing, staying up to date, building from source, several versions, history and undo, reproducing an environment, other registries, services, checking, settings, the terminal (`ferro ui`, completions, `--json`), writing a formula, cleaning up; each with its commands to copy. The site no longer links to the repository, which is private |
| 20. FERRO, signed | Signed binaries of FERRO and `ferro self update` | **Done (0.37)**: the CI signs every binary (a build attestation with Sigstore, `<archive>.sigstore.json`) and publishes its manifest (version, commit, SHA-256); `ferro self update` (`--check`, `--force`) downloads it from Heroku, then its mirrors, checks its SHA-256, its signature by FERRO's CI (offline) and its version, replaces the binary in one step and keeps the previous one; the CI tries it for real on the four platforms |
| 21. A catalog kept up to date | 80 to 100 packages, kept up to date by the CI | **Done (0.37)**: 92 official packages (66 added, each installed and run by the CI on the four platforms); `ferro formula bump` (`--check`, `--version`) brings a formula to the latest release of its project, recomputing every SHA-256; [`catalog.yml`](../../.github/workflows/catalog.yml) runs it every Monday, installs and runs what changed, and commits to `dev`, whose CI tests every platform before `master` |
| 22. Hosting that does not stop | A second mirror | **Done (0.37)**: a Cloudflare R2 bucket served at `https://pub-0c43905aeb2a4cc093abb9c25e9df233.r2.dev` holds `/install.sh` and the signed binaries (`/dl`), copied by [`scripts/mirror-r2.sh`](../../scripts/mirror-r2.sh) at each deployment to GitHub Pages; `install.sh` and `ferro self update` try GitHub Pages, the main address since 0.39, then R2. Every file is checked by its SHA-256 (and by the signature of FERRO's CI for `self update`) wherever it comes from |
| 23. FERRO Intelligence | FERRO understands its state and explains its decisions | **Done (0.32)**: `ferro doctor` looks beyond FERRO (commands hidden or installed twice on the `PATH`, files it does not know, missing dependencies, binaries built for another machine, loose permissions, leftovers, disk space) and proposes corrections, applied by `doctor --fix` after asking; `ferro why` (chains, impact of a removal, `--tree`, `--reverse`); `--explain` on `install`, `upgrade` and `uninstall` |
| 24. FERRO Recovery | Snapshots of the whole environment, rollback by package, cleaning that never breaks | **Done (0.33)**: `ferro snapshot` (packages at their versions, registries and keys, pins, built from source or not, running services, machine; restored exactly or not at all, services started again; TOML or JSON); `ferro rollback <package>` and `--all` (the operations of one command share a batch); `ferro clean`, counted before anything goes, `--deep`, `snapshots.keep` |
| 25. FERRO Isolation | Profiles as separate environments: their own packages, settings, registries, services | **Done (0.35)**: `ferro profile create`, `switch`, `current`, `delete` and `--profile`: each profile a whole environment in `~/.ferro/envs/<name>/` (packages, versions, settings, registries, policy, history, services named per profile), the cache shared; `~/.ferro/active/bin` follows the profile in use |
| 26. FERRO Integrity | `ferro verify` and quarantine of a package changed after installation | **Done (0.34)**: `ferro verify` (files against their SHA-256, missing and unexpected files, commands, dependencies, trust; `--deep`: against the registry and the attestation verified again; expected and actual digests in the report); `ferro quarantine` (commands off the PATH, execute permission taken away, service stopped, incident report; `inspect`, `restore`, `list`; ended by installing again) |
| 27. FERRO Governance | Policies in a file: allowed registries and packages, versions, attestations, architectures | **Done (0.35)**: `ferro policy show`, `test`, `apply`, `clear`: `policy.toml` per environment (registries, packages, versions and pre-releases, signed registries, attestations, processors and systems, builds, services and their hardening), checked before every operation and by `audit`, `doctor`; a policy cannot weaken FERRO |
| 28. FERRO per directory | The version of a package chosen per directory, and commands that follow as the directory changes | **Done (0.36)**: `ferro use <package>@<version>` writes the `ferro.toml` of the directory and installs the version if needed (`--global`: the active version); `ferro install` without packages installs what the directory asks for; `ferro current`, `ferro which`, `ferro unuse`; `ferro exec` (`ferro x`) runs a command with the versions of the directory, or with those given; `ferro activate` prints the shell hook (bash, zsh, fish), which puts the commands of the versions asked for ahead of `bin/` on the `PATH` and reads files and links only; an upgrade keeps the versions directories still ask for (`ferro-project`) |

## Roadmap from 0.37

The four ideas the owner of the project kept in reserve, done in 0.38:

| Phase | Content | State |
|---|---|---|
| 29. Watch | `ferro watch`: the files of installed packages and their state, watched | **Done (0.38)**: a first look as `verify`, then only the files whose size, time or permissions changed digested again; `modified`, `missing`, `unexpected`, `restored`, `command`, packages installed, upgraded and removed, each told once; `--once` (exit code), `--quarantine`, `--json` one event per line |
| 30. Environment | `ferro env`: the variables FERRO gives a shell, shown, written out and compared | **Done (0.38)**: `show` (PATH entries with their reason, `FERRO_HOME`, `FERRO_PROFILE`, the versions of the directory, the variables of services), `export` (sh, bash, zsh, fish, dotenv, JSON), `diff` against the shell (missing, hidden by a directory ahead, different) or another directory |
| 31. Portable bundles | An installation bundle that installs without a network | **Done (0.38)**: `ferro bundle pack` (`--all-platforms`): the bundle with every formula, every artifact named by its SHA-256 and the attestations, in one `.tar.gz`; `import`, `sync` and `diff` read it, check every artifact before it joins the cache and download nothing; attestations kept in the cache and verified again offline |
| 32. Conflicts | `ferro conflict`: conflicts between packages, files, commands and dependencies, found and explained | **Done (0.38)**: commands claimed twice, hidden on the `PATH` or leading elsewhere, dependencies missing or refused, pins in the way, names in several registries; with packages, what installing them would meet; each with what would settle it |

## Roadmap from 0.39

| Phase | Content | State |
|---|---|---|
| 33. Homebrew | Every package of Homebrew installed with all it needs, and a Homebrew already there taken over without a problem | **Done (0.39)** for the compiled packages, and for the applications and fonts (*casks*): the signed catalog verified, a prefix laid out as Homebrew's, paths rewritten in ELF and Mach-O programs, the steps after an installation carried out without Ruby, services, `Brewfile`, `ferro brew` with the words of `brew`; the general commands about both kinds; `ferro brew retire` and `restore`; casks put in place through the journal, vendors' own installers shown and accepted first; Homebrew's JSON for the scripts that read it. The parts for macOS were checked by tests with stand-ins for its tools, then on real Macs (phase 34). 484 packages (the 200 most installed, with all they need) installed on Linux x86_64: no missing library in their 5,768 programs and libraries. In [detail](../homebrew/README.md), with what it does not do |

## Roadmap from 0.40

Decided by the owner of the project after 0.39: before more commands, FERRO tried on
real Macs; then what makes it the package manager that installs, secures, understands,
checks and restores best. More packages come after that, and Windows later. In this
order, and what is there already is built upon, not made again:

| Phase | Content | There already | State |
|---|---|---|---|
| 34. macOS validation (0.40) | FERRO tried on real Macs, Intel and Apple silicon, beside a real Homebrew, which judges the result with Apple's own tools ([`scripts/validate-macos.sh`](../../scripts/validate-macos.sh)), and on one that has neither Homebrew nor Apple's tools, as a new Mac ([`scripts/new-mac.sh`](../../scripts/new-mac.sh)); an operation that survives a power cut | The tests of the CI on both kinds of Mac; interrupted operations undone | Done: 233 checks on the Macs of the CI, macOS 15 (Intel) and macOS 26 (Apple silicon), then, since 0.60, on Apple silicon and macOS 26 alone: packages, applications, services, upgrades, Homebrew put aside and back; [power cuts](#power-cuts) tried on Linux only |
| Autonomy | Homebrew needed less: programs taken from their vendors themselves, for the four platforms | The official registry, `ferro formula bump` | First parts done: 31 packages more (Node.js, CMake, the Docker client, kubectl, tmux…), each run by the CI without Homebrew; their versions followed where each vendor gives them, a file for another processor refused; then the languages: Python and its lines, a JDK, rustup and .NET; the files of installed Homebrew packages kept by `ferro cleanup`, and [what the catalog said of them](../homebrew/README.md#when-the-catalog-has-moved-on), so that they are put back, and their services and steps known, once the catalog has moved on; [`ferro mirror`](../commands/README.md#ferro-mirror), a copy of one's own of packages, applications, catalogs and FERRO itself, from which a new machine is installed without the servers they come from; on an Intel Mac, [the last version Homebrew compiled for them](../homebrew/README.md#intel-macs) of what it compiles no more, for who asks. Since 0.104, what no vendor publishes for a machine is [compiled by the CI](#the-packages-ferro-compiles), twice, and signed |
| 35. Security Intelligence (0.41) | Known vulnerabilities (OSV) of what is installed, dependencies included; the version that corrects each; asked for, as it tells a service what is installed | `ferro audit`, `verify`, `quarantine`, `watch`, `policy` | **Done**: [`ferro audit --vulnerabilities`](../commands/README.md#ferro-audit---vulnerabilities-package) asks OSV about FERRO's packages and Homebrew's, gives the version that corrects each, and says what it could not check, and why |
| 36. Dependency graph (0.42) | The whole graph, drawn and exported; dependencies shared, deprecated or abandoned; what an upgrade changes for the others | `ferro why`, `conflict` (before an installation too), `autoremove`, `--explain` | **Done**: `ferro graph` draws FERRO's packages, those of Homebrew and its applications, or sums them up when there are many, and writes them for Graphviz, Mermaid or as JSON; what is shared, no longer needed, missing, refused, in a circle, or on its way out according to Homebrew's catalog and the registries; `ferro graph --upgrade` and `upgrade --explain` tell what an upgrade changes for the packages that use it. One model, which the trees of `ferro why` are drawn from |
| 37. Cache Engine 2.0 (0.43) | Files stored once and shared between profiles; differential downloads where a server allows them | Artifacts named by their SHA-256 and checked at each use, a size limit, interrupted downloads resumed, a mirror | **Done** for the files: those another profile or another version has already are [cloned](../architecture/README.md#an-installation), once compared with the artifact, on APFS, Btrfs and XFS; `ferro cache info` counts them; [measured](#files-cloned-between-profiles) on Btrfs and XFS, not on a Mac yet. A store by content was measured on 24 packages of Homebrew and left out: inside one environment, 1 % of what is installed is there twice. Differential downloads are left out for now: patches would save 17 % of the downloads on the same packages, but no server offers any, and making and hosting them is for the owner of the project to decide |
| 38. Reproducible builds (0.44) | The same formula built twice and compared, file by file; the toolchain written down; differences explained | Isolated builds, verified sources, attestations | Done: [`ferro reproduce`](../commands/README.md#ferro-reproduce-package), [the same conditions for every build](../formulas/README.md#the-same-conditions-for-every-build), [measured](#reproducible-builds) on Linux; not on a Mac yet |
| 39. SBOM (0.44) | What is installed, as SPDX and CycloneDX | The licence, version, source and SHA-256 of each package | **Done**: `ferro sbom` writes FERRO's packages, those of Homebrew and its applications, or those named with all they need, as SPDX 2.3 or CycloneDX 1.6: address downloaded and SHA-256 checked, licence declared, purl, the dependencies of `ferro graph`, and the sources and patches Homebrew compiled each from. What is not known, or not complete, is said to be; neither the login nor the name of the machine; the same state gives the same file (`SOURCE_DATE_EPOCH`). Accepted by the official schemas, the tools of both projects, syft and osv-scanner |
| 40. Registry platform (0.45) | Several maintainers, publication and validation of formulas made automatic, history, replication | Signed registries, private or not, delegated keys, `ferro formula check` and `bump` | **Done** for one maintainer: `ferro update` also refreshes [the official catalog](../commands/README.md#the-official-catalog), signed by the CI, so that a formula no longer waits for a version of FERRO, and says what changed in every registry; a registry can [withdraw a version](../commands/README.md#withdrawn-versions), which is then refused and told to those who have it, with the command to run; an installed package [stays with its registry](../commands/README.md#a-package-stays-with-its-registry); [`ferro formula check`](../commands/README.md#is-a-registry-ready-to-be-published) says whether a whole registry can be published, artifacts and test commands included, `formula bump --run` writes only what passes them, and `verify --run` runs those of what is installed. To do: several maintainers for the official registry, with a number of them who must agree before anything is published; a published history of what each one changed; its replication on other servers. They wait for a second maintainer: with one, they would protect from nothing. The keys and their number (`--threshold`, `tap delegate`, `tap sign --add`) are there for any registry |
| 41. Package health (0.46 to 0.48, 0.102) | Packages without a release for long, deprecated, or whose source is gone | Homebrew's deprecations | **Done**: what Homebrew deprecates, disables or no longer publishes is [told](../commands/README.md#when-a-package-is-on-its-way-out) before an installation (`info`, `search`, `install`) and after it (`outdated`, `upgrade`, `update`, `doctor`, `graph`), with its last day, what replaces it and the state of that one, from the signed catalog already there. Nothing is removed because of it, and no age makes a package suspect. The CI asks the project of each official package every Monday ([`formula bump --health`](../commands/README.md#what-the-projects-say-of-themselves)): `ferro info` gives its latest release and the day of it, and [`ferro list --released`](../commands/README.md#ferro-list) the day of what is installed, without calling anything old. Homebrew publishes no day of release, and that of the files of its packages proved wrong too often (readline, or what Python packs) to be shown. Since 0.102, those who have a package whose project is [archived or gone](../commands/README.md#when-a-project-is-archived-or-gone) are told, once it was seen on three days over two weeks, with what replaces it |
| 42. FERRO Desktop (0.101) | A graphical application, in Rust like the rest | [`ferro desktop`](../commands/README.md#ferro-desktop) | **Done**: a window that talks to `ferro session` and does not contain the engine, signed by the CI, installed and updated by FERRO, for Apple Silicon and Linux. Before it, what it needs from the engine served the command line and [`ferro ui`](../commands/README.md#ferro-ui) first (0.49, 0.50): an installation [stopped](../commands/README.md#ctrlc-during-an-installation) between two packages, the bytes of each download, the commands of the administrator shown by the caller, then [a session](../architecture/README.md#an-installation) that answers messages, with `ferro ui` on it: updates first, the packages and applications of Homebrew beside FERRO's, the plan shown before any change, the progress and the end. Since 0.55, the same session [over two pipes](../architecture/README.md#an-installation), for a window that does not contain the engine |
| 43. Central policies (0.51 to 0.54) | The same policy for many machines, from one place | `ferro policy`, signed registries | **Done**: first the policy of one machine, so that it keeps what it promises: a bundle, a snapshot file or a profile no longer [says by itself](../commands/README.md#where-a-formula-of-a-bundle-comes-from) which registry a package comes from, a policy that cannot be read [stops only what it would be asked about](../commands/README.md#ferro-policy-show--test---file-f--apply-file---force--clear), and every command that installs, switches, adds or starts something asks it: a test goes through all the commands of `ferro --help`, and the hidden `ferro session`. The rules mean the same for every package, those of Homebrew included, `allow_needed` lets in what the allowed ones need, and `ferro policy test` sees all that is here and says what it could not judge. [`/etc/ferro/policy.toml`](../policies/README.md) holds for every account, profile and `FERRO_HOME` of a machine, beside that of each environment: neither loosens the other, a refusal says which of them refuses and whom to ask, and the last one that could be read holds while the new one cannot be. Since 0.54, for those who have no tool that puts files on their machines, a signed registry can [carry a policy](../commands/README.md#ferro-policy-follow-registry---yes--unfollow---yes): followed once, it holds for every profile, `ferro update` alone takes the newer ones, and nothing that goes wrong with the registry lifts the rules |

## Measurements

Measured with [`scripts/bench-install.sh`](../../scripts/bench-install.sh), which anyone
can run again: `ferro install --yes` of the 24 official packages that have a binary for
the machine (tokei and tree, built from source, are left out: a build measures the
compiler), 237 MB of artifacts (about 700 MB once extracted), from an empty FERRO home
(cold cache), then, everything removed, from the cache (warm cache).

### Reproducible builds

The four official formulas that have a `[source]`, each installed with
`--build-from-source` by two "users" of one machine: another FERRO home (its path of
another length), another time, `umask` 022 and 002, time zones UTC and Asia/Tokyo, two
locales, 2 jobs and 1. 23 December 2026, Linux x86_64, bubblewrap 0.9.0, rustc 1.100.1,
GCC 13.3.0. The same program, to the byte?

| | FERRO 0.39 | With `/ferro/build` and the rest |
|---|---|---|
| tree 2.3.2 (make) | No: 210,832 and 210,856 bytes | Yes: 210,784 bytes |
| tokei 15.0.0 (Cargo) | No: 5,523,528 and 5,527,768 bytes | Yes: 5,520,152 bytes |
| eza 0.23.5 (Cargo) | No: 2,577,496 and 2,579,192 bytes | Yes: 2,573,976 bytes |
| delta 0.25.0 (Cargo) | No: 24,513,032 and 24,521,040 bytes | Yes: 24,496,624 bytes |

The programs of FERRO 0.39 hold the path of the FERRO home of who built them. `ferro
reproduce` says the same of the four: two more builds agree, and the installed package is
what they give. Both builds
were made on the same day, on the same machine, with the same tools: another day, another
compiler or another system was not measured, nor was a Mac.

What a Cargo cache of its own costs each build, for tokei (`cargo fetch` brings 205
crates, those of other systems included), its crates downloaded before, three builds each,
on a machine that was busy with other work:

| | One cache for all | One for each build |
|---|---|---|
| `cargo fetch` | 0.2 to 0.3 s | 1.7 to 1.9 s: the index is asked again, the crates are unpacked again |
| The whole installation | 56 to 79 s | 67 to 86 s: the noise of the machine is larger than the difference |
| Disk, during the build | 438 MB | 438 MB |
| Disk, kept after it | 438 MB | 40 MB: the crates alone |

### Files cloned between profiles

Measured with [`scripts/bench-clones.sh`](../../scripts/bench-clones.sh), which anyone can
run again as root: ripgrep (14 files, one of 5 MB), node (4,744 files, one of 154 MB) and
go (15,674 files), installed from the cache in the default environment, then in two
isolated profiles, without looking for attestations, which would measure the network. 23
December 2026, Linux 6.18 x86_64, 4 processors, a cloud container that other programs were
using too; new disks made in a file, 5 rounds, FERRO as it was before and as it is now
taking turns. Medians of the 10 installations in the second and the third environment,
with the shortest and the longest:

| | Room, before | Room, now | Time, before | Time, now |
|---|---|---|---|---|
| Btrfs, ripgrep | 5.7 MB | 0.2 MB | 0.09 s (0.06–0.15) | 0.11 s (0.05–0.17) |
| Btrfs, node | 245 MB | 48 MB | 3.27 s (2.33–3.89) | 2.92 s (2.42–3.17) |
| Btrfs, go | 287 MB | 93 MB | 2.17 s (1.99–2.56) | 2.31 s (1.75–2.46) |
| XFS, ripgrep | 5.7 MB | 0.2 MB | 0.04 s (0.03–0.05) | 0.04 s (0.03–0.06) |
| XFS, node | 245 MB | 49 MB | 2.27 s (2.09–2.74) | 2.41 s (2.21–3.28) |
| XFS, go | 301 MB | 108 MB | 1.45 s (1.18–1.78) | 1.64 s (1.52–2.99) |
| ext4, ripgrep | 5.7 MB | 5.7 MB | 0.08 s (0.06–0.16) | 0.08 s (0.04–0.12) |
| ext4, node | 245 MB | 245 MB | 2.91 s (2.66–3.23) | 2.70 s (2.31–3.20) |
| ext4, go | 299 MB | 299 MB | 1.48 s (1.26–1.63) | 1.49 s (1.37–1.75) |

The first environment, which has nothing to clone, takes the same room as before, and a
time within the same limits. The three packages take, in two environments, 680 MB instead
of 1,077 on Btrfs and 708 MB instead of 1,104 on XFS; in three, 822 MB instead of 1,615
and 865 MB instead of 1,656.

**The gain is room, not time.** The artifact is decompressed all the same, and a clone has
to be read back from the disk to be compared, while what was just written is still in
memory: 0.1 to 0.2 s more for node and go on XFS. On Btrfs the times vary too much from
one round to the next to tell, and on ext4, which has no clones, no difference was found.
A disk that writes much more slowly than it reads was not tried.

What follows was measured the same day on the same machine, with other scripts, which are
not kept.

Files under 32 KB are written. In a trial build (5 rounds on XFS, go in a second
environment), cloning all those of 4 KB and more took 2.05 s instead of 1.33 s, for 60 MB
instead of 303; of 16 KB, 1.76 s and 89 MB; of 32 KB, 1.60 s and 109 MB; of 64 KB, 1.53 s
and 127 MB.

From one version to the next (go 1.27.4 to 1.27.5, node 26.15.0 to 26.15.1; 3 rounds, too
few for the times, which overlap): kept beside the other, go takes 192 MB instead of 286
on Btrfs and 210 MB instead of 303 on XFS; node, whose program changed, 202 MB instead of
244, and 200 instead of 242. An upgrade that replaces the version leaves as much as before
once the old one is gone.

Homebrew's packages, in two environments with a prefix each (one round): the second time,
go with what it needs takes 107 MB instead of 301 on XFS and 92 instead of 286 on Btrfs;
node with what it needs, 302 instead of 442, and 319 instead of 457; `jq`, 21 instead of
23 on both. Files that hold the path of the prefix differ, and are written.

Measured on Linux only. On macOS (APFS), the CI runs the tests of these clones on both
kinds of Mac; the room and the time were not measured there.

### 0.36: the shell hook

Measured with [`scripts/bench-hook.sh`](../../scripts/bench-hook.sh), which anyone can
run again and which needs no network: an installation made by hand in a temporary
directory, 60 commands in `bin/`, `tool` 2.0.0 active and 1.0.0 kept beside it, and a
project whose `ferro.toml` asks for `tool = "1"`. 30 November 2026, FERRO 0.36 (release
build), Linux x86_64, 4 processors (Intel Xeon 2.1 GHz), a cloud container; 500 runs
each, three times:

| | Run 1 | Run 2 | Run 3 |
|---|---|---|---|
| A process that does nothing (`/bin/true`) | 1.27 ms | 1.20 ms | 1.32 ms |
| The hook, outside any project | 1.86 ms | 2.07 ms | 1.99 ms |
| The hook, in the project, nothing changed | 2.14 ms | 2.06 ms | 2.29 ms |
| `tool` 1.0.0, found through the `PATH` the hook gives | 1.35 ms | 1.38 ms | 1.38 ms |
| `tool` 1.0.0, through `ferro exec -- tool` | 3.85 ms | 4.19 ms | 4.59 ms |

Most of the hook's time is starting a process at all, which on this container takes
1.2 to 1.3 ms: the hook adds 0.6 to 0.9 ms to it outside a project and 0.9 to 1 ms
inside one, where it reads the `ferro.toml` and the 60 links of `bin/`. It is answered
before the command line is parsed, and opens neither the database nor a registry:
`ferro list`, which does, takes 4.4 ms here. A command of a version the directory
chose costs what any command costs (`tool` is a shell script, hence a little more
than `/bin/true`): the shell finds it on its `PATH`, and FERRO is not involved.
`ferro exec`, for where there is no hook, adds one start of `ferro` to the command it
runs. As with the other measurements, run the script on your machine rather than
taking these numbers for yours.

### 0.19: resolution and the cache

Resolution was measured before changing anything: `ferro install --dry-run` of the 26
official packages takes 15 to 16 ms (159 ms the first time, while the disk cache is
cold); `search`, `info` and `outdated` take 6 to 7 ms. There is nothing worth gaining
there, so 0.19 changed nothing in it. Its cache work is about space, not speed: the
cache no longer grows without a bound (`cache.max_size_mb`, 1024 MB by default).

### 0.18: packages prepared ahead

29 November 2026, Linux x86_64, 4 processors (Intel Xeon 2.1 GHz), a cloud container
whose downloads go through an HTTPS proxy. FERRO 0.17 and 0.18 one after the other, four
times (`scripts/bench-install.sh 1 4`, with `FERRO=` pointing at the 0.17 binary for it):

| `download.parallel` 4 | Pass 1 | Pass 2 | Pass 3 | Pass 4 |
|---|---|---|---|---|
| 0.17, cold cache | 12.7 s | 14.5 s | 15.6 s | 15.9 s |
| 0.18, cold cache | 10.7 s | 11.5 s | 13.5 s | 12.3 s |
| 0.17, warm cache | 9.2 s | 9.6 s | 9.4 s | 9.8 s |
| 0.18, warm cache | 7.2 s | 7.7 s | 7.5 s | 7.4 s |

From the cache, what is left is mostly writing about 700 MB of files: on this container
the disk was slower that hour than for the 0.17 measurements below (the warm cache took
5.8 s then, 7.4 to 9.8 s here), which is why only times measured side by side are
compared. Inside one installation (`ferro -v` shows the time of each step), Go and its
15,659 files: extracted in 0.9 to 1.1 s instead of 1.1 to 1.4 s (GNU tar takes 1.9 s on
the same archive), digested in 0.11 s instead of 0.30 s.

### 0.17: downloads in parallel

29 November 2026, FERRO 0.17, Linux x86_64, 4 processors (Intel Xeon 2.1 GHz), a cloud
container whose downloads go through an HTTPS proxy, `scripts/bench-install.sh 3 1 4 8`:

| `download.parallel` | Round 1 | Round 2 | Round 3 |
|---|---|---|---|
| 1 (one after the other, as before 0.17) | 27.3 s | 22.7 s | 28.8 s |
| 4 (the default) | 14.5 s | 17.1 s | 16.2 s |
| 8 | 11.6 s | 15.0 s | 14.2 s |

The same 24 packages installed again from the cache: 5.8 s (what is left is extracting,
checking and linking). The times depend mostly on the network: they vary from one round
to the next, and they will differ elsewhere. Run the script on your machine rather than
taking these numbers for yours.
