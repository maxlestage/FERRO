# Architecture

FERRO is a Cargo workspace: one crate per responsibility, so that each part can be
understood, tested and replaced on its own.

## Crates (0.14)

| Crate | Responsibility |
|---|---|
| `ferro-cli` | The `ferro` binary: arguments, output (text, colors, JSON), exit codes, Ctrl+C, the commands of the administrator shown. No decision of its own |
| `ferro-core` | The engine: plans installations and upgrades, runs operations, search, pins, cleanup, registries (`tap`, `update`), `rollback`, `doctor`, `audit`, bundles, the lock; which installed packages are on their way out (`health`); what the projects of a registry say of themselves (`bumphealth`), and the day of what is installed (`released`) |
| `ferro-brew` | The packages of Homebrew: its signed catalog, its prefix (receipts, links, versions kept), paths rewritten in programs (ELF, Mach-O), the steps after an installation, services, Brewfiles, a Homebrew found, put aside and put back; its applications, and what installing or removing one runs that the user accepts first (`cask::consent`), for the command line, `--json` and the sessions: `caskroom::foresight` has these commands made by the code that runs them, and `run::word` alone writes them; what its catalog deprecates or disables, and the state of what replaces it (`leaving`); the version in a formula or a cask of another tap, read as text (`tapversion`); what such a file has installed, followed without running it (`elsewhere`); the last catalog for Intel Macs, beside the one of today (`lastintel`) |
| `ferro-model` | Shared types: platforms, package names and versions, formulas, records, why a package is on its way out (`retired`) |
| `ferro-config` | The directories under `~/.ferro` and `config.toml` |
| `ferro-project` | The versions a directory asks for: `ferro.toml` found from a directory upward, read and written; which installed version answers; the commands to put on the `PATH`; what the shell hook says. Files and links only: no database, no registry |
| `ferro-db` | The local state in SQLite, with schema migrations |
| `ferro-formula` | Reading and validating formulas (FFM) |
| `ferro-registry` | Finding formulas: the official registry, embedded or published since (`catalog.toml` and formulas in an archive), local registries; signed manifests (`ferro tap sign`), checked when registries are read; the versions they withdrew; what the projects of their packages say (`PROJECTS.health`); where the policy that one carries is (`RULES.policy`), and whose keys signed it |
| `ferro-resolver` | Choosing versions: requirements, installed and pinned packages, backtracking, conflicts, cycles, installation order |
| `ferro-installer` | Transactional installation and removal, from a binary or from source |
| `ferro-tui` | `ferro ui`: the interactive interface (ratatui) on a session, its state apart from the terminal |
| `ferro-session` | What an interface needs of the engine, without waiting for it: one thread reads, another changes, a third downloads the catalog of Homebrew; a plan shown, agreed to, made again and compared before it is done; waiting for another FERRO, stopping, what was done read from the installation; the same over two pipes |
| `ferro-messages` | What a session is asked and tells: the lists, the plan, the progress, the end; the number of the protocol. Data only: it depends on `serde`, and a test keeps it so |
| `ferro-services` | Services: systemd units and launchd agents of the user, start, stop, state |
| `ferro-build` | Builds from source: Cargo, Make, CMake, Meson or a command; parallel jobs, cleared environment, isolation (bubblewrap, sandbox-exec), the same conditions for every build, the record of its toolchain, logs, collecting the artifacts; two builds compared and their differences explained |
| `ferro-downloader` | HTTPS downloads: time limits, retries, resume, stop on request; a [mirror](#mirrors) asked before or instead |
| `ferro-cache` | Verified artifacts, kept by SHA-256 |
| `ferro-archive` | Safe extraction of `tar.gz`, `tar.xz` and `zip`; files already on the disk cloned |
| `ferro-security` | SHA-256 digests, Ed25519 keys and signatures, the policy for addresses |
| `ferro-attest` | Build attestations (Sigstore bundles of GitHub, npm and PyPI), verified offline: certificates, signatures, the transparency log, where they are published |
| `ferro-platform` | What depends on the operating system |
| `ferro-logging` | Logs, to the terminal and to `logs/ferro.log` |
| `ferro-testkit` | Test helpers: a local HTTP server, archives built in memory, signatures made up as those of Homebrew and of a CI |

Bundles, audits and trust policies live in `ferro-core`.

```mermaid
flowchart TD
    CLI["ferro-cli"] --> CORE["ferro-core"]
    CLI --> TUI["ferro-tui"]
    CLI --> SESSION["ferro-session"]
    TUI --> SESSION
    SESSION --> CORE
    SESSION --> MESSAGES["ferro-messages"]
    CORE --> REG["ferro-registry"]
    CORE --> RES["ferro-resolver"]
    CORE --> INST["ferro-installer"]
    CORE --> DB["ferro-db"]
    CORE --> CONFIG["ferro-config"]
    CORE --> PROJECT["ferro-project"]
    PROJECT --> CONFIG
    REG --> FORMULA["ferro-formula"]
    INST --> DOWN["ferro-downloader"]
    INST --> CACHE["ferro-cache"]
    INST --> ARC["ferro-archive"]
    INST --> BUILD["ferro-build"]
    CORE --> BREW["ferro-brew"]
    BREW --> DOWN
    BREW --> ARC
    ARC --> PLATFORM
    CORE --> SERV["ferro-services"]
    CORE --> ATTEST["ferro-attest"]
    INST --> DB
    DOWN --> SEC["ferro-security"]
    CACHE --> SEC
    REG --> SEC
    FORMULA --> SEC
    CONFIG --> PLATFORM["ferro-platform"]
    INST --> PLATFORM
    BREW --> PLATFORM
    FORMULA --> MODEL["ferro-model"]
```

The engine is synchronous; downloads run on a small Tokio runtime inside
`ferro-downloader`, which is what gives them a time limit while reading.

## An installation

```mermaid
flowchart TD
    A["ferro install ripgrep"] --> B["Plan: the resolver chooses versions, dependencies first, each once"]
    B --> C["Artifact: from the cache, or downloaded"]
    C --> D["Verify the SHA-256, then the build attestation where published"]
    D --> E["Extract into tmp/txn-N (staging); clone the files another copy has already"]
    E --> F["Validate: every declared command is there; write it all to the disk"]
    F --> G["Commit: move to packages/name/version, link into bin/"]
    G --> H["Record in the database, in one step"]
    H --> I["History: committed"]
    D -->|mismatch| X["Undo everything; history: failed"]
    E -->|unsafe archive| X
    F -->|missing command| X
    G -->|error| X
```

From the commit point on, each change registers how to undo it: the previous version
stays until the new one is recorded, links remember their old target. A failure
puts everything back, in reverse order.

**Stopping on request.** Whoever calls the engine can give it a `Stop` (`Ferro::set_stop`),
which another thread, or a signal, asks. It is looked at during the downloads, twenty
times a second even when a server says nothing, and before each package; never while one
is being put in place. The packages before are finished as they always are, and
`Error::Stopped` says how many: they are the first ones of the plan. A `.part` file stays.
`Ferro` holds the lock from its first change to its end: a session opens one for each
change.

**A session** (`ferro-session`) is the engine for an interface that must not freeze. It is
asked (`Ask`) and tells (`Tell`), over a channel. It holds to a few rules:

- it opens the installation for each request, then leaves it: the lists are those of now,
  and another command can work meanwhile;
- nothing is done that was not shown. An agreement names a plan; the plan is made again just
  before, with what is there then, and if it is not the same one, the new one is shown
  instead. Once something of it is in place, what is left may only be less than what was
  agreed to;
- what is read never waits for the network: the lists and the searches are told at once with
  what is here, and again once the catalog of Homebrew is downloaded. One of the threads
  downloads it, for all, and asks the other taps for their versions; when it cannot be had, that is told, also when an old one still
  serves, and it is not asked for again for five minutes, unless someone asks for it;
- the last search is the only one that counts, and lists are not read twice for two
  requests;
- an engine that is busy is waited for, and that is told once; nothing is said to have begun
  while it still waits;
- what was done is read from the installation, whatever the engine answered: a failure can
  come after some packages;
- it never asks for the administrator nor runs a program of a maker: the engine refuses to
  plan it, before anything is downloaded or removed, and the command to type is told. Should
  something ask for `sudo` all the same, it is not run;
- a Homebrew that FERRO does not follow is not followed because one of its packages was
  asked for: the session says so, and waits to be told to;
- asked to stop, it stops all that was asked for, what is going on and what waits; a
  removal and a service are not stopped in the middle;
- dropped, it stops at the next moment where nothing is left half done.

**The same session over two pipes** (`ferro session`, 0.55) is for an interface that is
another program: it does not contain the engine, only `ferro-messages`. It writes what it
asks on the standard input of `ferro session` and reads what it is told on its standard
output, one JSON message a line, in UTF-8. The command is hidden, as `ferro hook-env` is: in a
terminal it says what it is and leaves. No port is opened, and nothing that is asked is a
command to run: a package, what is wanted of it, a text to search, the number of a plan. A
package is one that a registry or Homebrew has: the file of a formula, which can have anything
downloaded, is refused.

```json
{"plan": {"install": {"name": "jq", "source": "homebrew", "kind": "package"}}}
{"go": {"plan": 1}}
```

- *The protocol has a number*, which `hello` tells with the version of FERRO, the directory of
  the installation and the languages of the user. A field that is not known is ignored; a
  message that is not is answered `not_understood`, or passed over by the interface. The number
  rises for what the other end would misread; `crates/ferro-messages/tests/protocol-1.jsonl`
  has a message of each kind, which every later version of protocol 1 has to read.
- *A line that is no message* (not JSON, not UTF-8, longer than 64 KB) is answered
  `not_understood`, with the reason, and the next one is read. No more than 64 KB of a line are
  ever kept. One that is cut by the end asks nothing.
- *The pipes belong to the messages.* The first thing done is to take both and to put
  `/dev/null` in the place of the standard input and output: whatever the engine writes, or a
  program it runs, a build, `git` or the manager of the services, cannot be taken for a message,
  and none of them can read what is asked. Warnings are messages, the logs go to
  `logs/ferro.log`, and the standard error has only what FERRO dies of. Pipes that do not wait
  (`O_NONBLOCK`), as some programs make them, are made to; one that fails, which is not its end,
  is left as one that is closed, with the reason on the standard error and exit code 1.
- *It leaves the terminal* the interface was started from (`setsid`): nothing can ask a question
  there, and Ctrl+C there is for the interface. The system refuses that to the leader of a group
  of processes, which then stays, terminal included: **an interface does not start it as
  one** (`process_group(0)`, or a shell with job control).
- *Text of others is only text.* What a terminal would obey, or that turns a text around, is
  taken out of every message.
- *Closing the standard input ends it*, as dropping a session does: the package in hand is
  finished, the lock is given back, the last messages are told, and it leaves. The lists, the
  searches and the plans that were not answered yet are not any more, or only as stopped: an
  interface that wants an answer waits for it before it closes.
- *It never waits for whoever reads.* An interface that hangs, or sleeps, does not hold an
  installation in the middle nor the lock: the work goes on to its end, and what was not read
  is kept. There, a list, a result or a number of bytes takes the place of the one before, so
  that this stays small. When the interface closes that pipe, or leaves 10,000 messages unread, nobody
  is there any more: FERRO finishes the package in hand and leaves. The last messages wait
  five seconds for whoever reads. A closed pipe is only seen by writing in it: with nothing to
  tell, it stays until its next message, or until its standard input is closed. An interface
  closes that one to end it.
- *Killed*, it leaves what any `ferro` that is killed does, and the next change puts it right.
- *An installation that cannot be opened* (settings that cannot be read, a newer database) is
  told in the answer to what needed it, and looked at again the next time.

Not promised: this protocol is that of FERRO and its window. It can change with any version, its
number included, and nothing else should be built on it: `--json` is there for scripts. What `ferro ui` does not do is not done here either: builds from source, registries,
profiles, `sudo`.

<a id="the-window"></a>
**FERRO Desktop** (`desktop/`, 0.101) is that interface: a window drawn with
[egui](https://github.com/emilk/egui). It is a Cargo workspace of its own, which shares
`ferro-messages` with FERRO and nothing else: what draws a window is nowhere in `ferro`, which
stays one static file on Linux, and the window has no way to change a package but to ask.

| | |
|---|---|
| `engine.rs` | Finds the `ferro` to talk to, starts `ferro session`, reads it on a thread; closes its input to end it |
| `state.rs` | What the window knows: what is told and clicked comes in, what to ask comes out. It draws nothing |
| `window.rs`, `look.rs` | The lists, the plan, the progress; the colors of the site, dark and light |
| `texts.rs` | Every sentence, in the three languages: the session tells facts |

A session of another protocol is asked for nothing: the window says which of the two to update.
The tests draw everything the window can show, in each language, in the dark and in the light, on
a small window and on a large one, without a screen, and check that no text is cut and no letter
is missing from the fonts; one talks to a real session. `ferro desktop`
(`crates/ferro-core/src/desktop.rs`) installs what the job `desktop` of the CI packaged
(`scripts/desktop-package.sh`) and signed, as `ferro self update` does with FERRO, and that job
tries it whole on each platform before it is published (`scripts/desktop-check.sh`).

The command line asks at the first Ctrl+C, and gives the signal back what the system does
with it for the second one. A terminal sends Ctrl+C to the programs FERRO runs as well: a
build that dies of it is undone with its package, and a program that a package needs to be
put in place is run again, once.

A process killed or a power cut runs nothing of that. The history opens its line before
anything changes, and closes it last: a line still open names what was interrupted. The
database says which version is installed, and the next command that changes something
makes the files and the links be what it says, the state of before or the one of after.
For that to be true after a power cut, the order in which things reach the disk counts,
because the system writes names before contents: the files of a package are written
before anything leads to them, and the names before the database changes. On Linux that
is one request for the whole disk (`syncfs`), where it is known to write and to say what
went wrong: ext4, XFS, Btrfs, from Linux 5.8 on. Everywhere else (FUSE, network disks,
older systems, the layered disk of most containers), and once a disk said that something was not written, each file is asked:
the one request does not say which file, nor whether it was one of FERRO. On macOS each
file is asked, then the disk itself (`F_FULLFSYNC`, which SQLite is told to use for the
steps that count). A disk that has no such request is taken as it is. An artifact of the
cache is not written this way: its SHA-256 is checked each time it is
used, and a damaged one is downloaded again.

**Files already on the disk are cloned.** The installed packages are the source: there is
no store of files beside them, to fill, to clean or to repair. Before a file of 32 KB or
more is written, FERRO looks for one of that name and that size in the other copies of the
package: the same version in another environment first, then the latest other versions.
Whoever owns it may have changed it since, or be changing it, so the order is:

1. open it (an ordinary file, of this user, not a link) and clone it into the
   staging directory: from then on, nobody else changes the clone;
2. as the content comes out of the verified artifact, compare it with the clone, byte by
   byte, and write from the first difference on.

The file holds what the artifact does, whatever the other copy held; its SHA-256 is then
computed from the disk and recorded, as for any file. The artifact is decompressed all the
same: what is saved is the room and the writing, not that. Only the content comes from the
other copy. On Linux a clone (`FICLONE`) is that; on macOS it (`clonefile`) brings
everything, and a file that has flags or attributes (a quarantine, a signature) is written
instead. A clone is never a hard link, which would have one copy change with the other. It
is flushed as the others are, before anything leads to it, and it is in the staging
directory like them: putting things back in order knows nothing of clones. A disk that
refuses is asked once for each package, and everything is written. The part for macOS
has the tests of the CI, on both kinds of Mac; whether a clone brings the access control list
of the other copy there is not known.

Putting things back in order never deletes the last copy of anything. If the files of a
recorded version are not in their place, they are looked for wherever the operation, or
an older FERRO, may have put them, and go back even if they changed since they were
installed (`ferro verify` tells). If they are nowhere to be recognised, all that was
found goes to `recovered/` and FERRO says so; a new version that is in its place then
stays, since there is nothing better to go back to. What FERRO did not make (your links, a
package Homebrew installed meanwhile, a stray file) stays. An operation that cannot be put
right waits, whole, for the next command, and keeps none of the other packages from
being changed.

The official catalog that `ferro update` downloads is one archive, never extracted: its
files are written to the disk, under the name of their SHA-256, beside those in use;
then `state.json`, which names them, is replaced in one step; then the older ones go.
Whatever is missing or changed when FERRO starts, the embedded catalog is used.

Every committed operation keeps a snapshot of what it changed. `ferro rollback`
turns it into the opposite operation, run as an ordinary transaction.

For the packages of Homebrew, what the operation found is what is kept (version, asked for,
linked, pinned), not what it left: the prefix, which `brew` changes too, is asked. A
rollback and the restoration of a snapshot are the same thing there: how each package is to be is
compared with how it is; what cannot be so is left out, with its reason; then come the links that go
from one version to the other, the archives put in place, and the removals, in that order, each
in one step (an application that goes, before those that come: it may have their place). The plan is made again under the lock, and nothing is done if it is another one.
Interrupted between two packages, the same command goes on: those that are as they were are no
longer to be changed.

Only one FERRO changes an installation at a time (`state/lock`); reading is always
possible. What is not a file in the place of a lock (a pipe, a device) is refused, and named: it is not
waited for. A link is followed when it leads to a file that is there and has the same owner (a home on
a network, a lock on a disk of the machine), and refused otherwise.

## Storage

```
~/.ferro/                 (FERRO_HOME changes it; no root access needed)
├── bin/                  links to the commands: put this on your PATH
├── tools/<key>/           links to the commands of versions a directory asks for, when they
│                         are not the active ones (made when needed; the shell hook puts
│                         one ahead of bin/)
├── catalog/              the official catalog as last downloaded, signed (made when needed):
│                         <sha256>.tar.gz, <sha256>.sigstore.json, and state.json, which
│                         says which one is used
├── packages/<name>/<version>/
├── cache/                verified artifacts, by SHA-256
├── downloads/            downloads in progress (a *.part resumes when its SHA-256 is known)
├── db/ferro.sqlite       the local state
├── snapshots/<name>.toml what `ferro snapshot create` wrote down (Homebrew's packages at the end, in
│                         lines that begin with `#|`: comments for a FERRO that does not know them)
├── registries/<name>/    formulas/<package>/*.toml (a link for a local registry)
├── logs/ferro.log
├── tmp/                  staging directories of running transactions
├── homebrew/             about the packages of Homebrew, which are in its prefix: its signed
│   │                     catalog as last verified, by system (*.db); on an Intel Mac, the
│   │                     last one for these Macs too (*.last-*.db), which comes from the program
│   ├── entries/{formula,cask}/<name>/<version>
│   │                     what that catalog said of each installed version
│   ├── files/<name>/     the files put in place, with their digests, for `ferro verify`
│   └── casks/<token>.json where an application was downloaded from, and its digest
├── recovered/            what an interruption left and could not be put back, and your
│                         files that `install --force` took the place of (made when
│                         needed; never removed by FERRO)
├── state/lock
├── state/projects        the ferro.toml files seen in use (an upgrade keeps their versions)
├── policy.toml           the rules of this environment (made by `ferro policy apply`)
├── policy/machine.toml   the last policy of the machine that could be read: it holds while the
│                         one of /etc cannot be (made when there is one, gone with it)
├── policy/followed.json  the policy of a registry that is followed, with its name, address, keys,
│                         version and dates (made by `ferro policy follow`); for all to read
├── policy/lock           held for a moment by the FERRO that replaces it
└── config.toml

/etc/ferro/policy.toml    the rules of the whole machine, for every account: read, never written
```

An entry of `homebrew/entries` is one line, `ferro-homebrew-entry 1 <SHA-256 of the rest>`, then
JSON: the entry of the signed catalog as FERRO read it, the day of that catalog and its system, when
it was kept and the prefixes that have this version (`homebrew.prefix` can change, and change back:
the entry goes with the last of them, unless the history or a saved snapshot may ask for it again). One of a package that another program has put in place again
since is replaced by what the catalog says of this version, if it still has it. It
is not in the prefix, which Homebrew shares: `brew` rewrites its receipts, the directory of a
package is only what its archive holds, and a command that only reads may have an entry to keep.
Nor is it in the database, as it describes what is on the disk, whoever put it there. It is on the
disk before the package is, and goes after it; what is left over by a power cut goes with the
next installation or `ferro brew cleanup`. An environment that has none for a version reads that
of another one: they may share a prefix, and an entry is the same for both. The digest tells an entry that is
damaged or was edited, not one that was forged: whoever can write there can also change the
catalog beside it, once verified, and `ferro` itself. Its format is read for as long as a package
may stay: a change of meaning takes a new number.

An isolated profile has its own of all these in `envs/<name>/`, but for `cache/` and
`policy/`, which are those of `~/.ferro` for all.

The path of the policy of the machine is a constant of the program (`ferro_config::MACHINE_POLICY`),
which `ferro` gives to the engine in `Paths`. The tests give it another one through the same field:
no variable nor setting does, as it would be a way round. The policies in force are asked one after
the other (`ferro-core`, `policy/machine.rs`): nothing merges them.

The policy that is followed (`policy/follow.rs`) is one file, replaced in one step: its rules are
never beside the version of another. Each profile has its lock, and this file is for all of them, so
it has its own. `ferro update` holds it once the registry is there, never while it waits for the
network, and reads the file again under it: the registry is checked against the keys and the version
that are kept at that moment. So of two updates at once the newer policy stays, and one that was left
meanwhile does not come back. An empty directory in its place trades places with the whole
new file, so that at no moment is there no policy; where the disk cannot do it, the directory stays,
and all is refused. Its signature is checked then, and not each time the file is read:
whoever could change the file could remove it as well.

## The last catalog for Intel Macs

The file (`crates/ferro-brew/data/last-intel.json.xz`, 0.8 MB) is embedded only in the program for these
Macs. The first time that it serves, it becomes an index like that of the signed catalog, beside it,
and its name has the first digits of its digest: another FERRO, with another file, makes its own.

`Index` always answers with the catalog of today, and knows the other one: `last_of` gives the last entry
of a package that today's catalog cannot install, under the name it had then if it was renamed since,
and `taking_last` gives another view of the same
index, where such a package is wholly the one of 27 August. Only `--last-intel` plans on that view; so
nothing else can take a last version by mistake, and there is no other rule to keep in mind. An entry
of it carries its day (`BrewFormula::last`), through the plan, the policy and what is [kept of each
installed version](#storage): that is how it is known later, without the option, for what it is. What an
earlier FERRO kept without the day is compared with the file: the same version with the same SHA-256.
What today's catalog says of a version that did not change since is what describes it, always: of
the last entry it only takes the file that Homebrew no longer publishes. Without the option, the file
changes nothing else than what is said.

What is planned is a last entry only with libraries it can work with: none older than the one that is
there, nor of another `compatibility_version`. An entry without any counts as before the first: it
does not go with a library that has 2 or more.

When Homebrew answers that it has no catalog for these Macs any more (404 or 410), the one that is there
stays; if none is, an empty one of the day of the last takes its place, so that any that would be
published later is newer. The answer is written down beside it, and believed for five minutes: a server
can be wrong for a moment, and the next command after that asks again. Until a catalog comes, FERRO says
that there is none, or that it was not given, and calls nothing up to date. Every other failure is one, as
before.

## Mirrors

```
mirror/
├── sha256/<ab>/<digest>        the files of the packages, as they were published
├── attestations/<digest>.json  their build attestations; an empty list when the project has none
├── homebrew/internal/packages.<system>.jws.json
│                               the catalog of Homebrew, as it is signed
├── ferro/                      FERRO and its catalog, under the names they are published with
├── mirror.json                 what was asked for, and what is there
├── mirror.lock                 held by the FERRO that writes
└── partial/                    downloads in progress (gone once it is finished)
```

Whoever downloads always gives the address where a file is published; only `ferro-downloader` knows
the mirror (`mirror.rs`). There are two ways to ask it. A file whose SHA-256 is known (`known`) is
looked for there first, by that digest. What is published under an address that a mirror copies
(`homebrew.api`, those of FERRO) is asked for there, and the copy only serves when that fails: `Answer`
says so (`mirrored`), for whoever must not take an old one for the last. Everything else (`head`, `post`, git) does
not know mirrors, and is refused with `download.mirror_only`. A mirror that does not answer is told
once, and left alone for five minutes, by all the downloaders of a command (`MirrorState`). What FERRO
publishes has several addresses: they are all asked before the mirror is (`Asker`).

`ferro-core` makes it (`mirror/plan.rs`, `mirror/fill.rs`). The plan of each system is the one of a
machine that has nothing: with no database for FERRO's packages, and in the default prefix of that system
for Homebrew's. What is written goes in an order that holds at any moment:

1. `mirror.json`, with what is asked for, so that `update` can go on without being told again;
2. the files, one by one: written in `partial/`, read again from the disk, flushed, then renamed;
3. once all of them are on the disk, the catalogs that name them, each replaced in one step. What
   announces FERRO (`*.tar.gz.json`) goes away before what it announces is replaced, and comes back last;
4. `mirror.json` again, with what is there;
5. last, for a system that was taken away (`--without-system`), what was only its own is removed: what
   announces FERRO, FERRO, the catalog, then the files. `leaving` names the system in `mirror.json` until
   that is done, for the next `update` to go on.

Which files are only its own is not guessed: `known`, in `mirror.json`, has the systems each file was ever
there for, also those of before that no catalog names any more. It is written before a file is brought. A
file goes when none of its systems is asked for and the plan of this day does not need it. One that is
there and not in `known`, from a FERRO of before, stays: it is only noted once every system the
mirror had was looked at with it, on a day when nothing was missing: each needs it, or has another file for
the same version of the same package.

So a catalog never names, among the packages of the mirror, one whose file is not there. When a file
cannot be had, what needs it is not said to be there, and nothing is removed. A plan says why it cannot be
sure of what is of no use (`uncertain`): nothing is removed then either. A file that is there is
read whole again at each `update`: disks that are kept in a drawer lose some.

## The versions of a directory

```mermaid
flowchart TD
    A["cd ~/code/api (the hook runs before the prompt)"] --> B["ferro.toml here and above: the nearest decides, per package"]
    B --> C["The links of bin/: which versions are installed, which is active"]
    C --> D{"Is the version asked for the active one?"}
    D -->|yes| E["Nothing to do: bin/ has it"]
    D -->|no| F["tools/<key>/: links to its commands, ahead of bin/ on the PATH"]
    C -->|not installed| G["Said once: ferro install"]
```

The hook (`ferro hook-env`) is answered before the command line is even parsed, and
opens neither the database nor a registry. The shell remembers a digest of what was
resolved (`__FERRO_ENV`): while it is the same, the hook prints nothing. `ferro use`
and `ferro install` go through the engine, like any installation.

## Database

SQLite, schema version in `PRAGMA user_version`, upgraded step by step, in one
transaction, by the first FERRO that opens it: several can start at once.

A FERRO refuses a database whose schema is above the one it knows. So the schema goes up
only for what an older FERRO must not ignore. A column that may be empty is added without
it, by the first write that has something to put in it, and read as empty while it is not
there: FERRO always names the columns it reads and writes, so an older one goes on
working and leaves it empty. `made_with` is the first. It is the same for a table that may
be missing: `cloned` is made by the first installation that has cloned something. Each of
its rows says which line of the history it is about: once the same version was installed
again by an older FERRO, which writes nothing there, or removed, it counts for nothing.

Where the database cannot be brought up to date (full disk, nothing can be written), a
copy in memory is, and is only read: the commands that only read work, `ferro cleanup`,
`clean` and `cache clear` make room, and the others are refused before they do anything.

| Table | Content |
|---|---|
| `installed` | One row per installed package: version, registry, artifact, digest, date, asked for or dependency, the formula it came from (schema 4), built from source or not and the key of its signed registry (schema 6), its build attestation (schema 11), what it was built with (`made_with`, no schema of its own: system, tools, packages, names of settings) |
| `commands` | Which package owns each command of `bin/` |
| `dependencies` | What each installed package needs |
| `transactions` | The history: action, package, version, status, dates, reason of a failure; since schema 4, a snapshot (the formula installed or removed, and the version replaced) and the links between an operation and its rollback |
| `homebrew_before` | What each operation on a package of Homebrew found (JSON), for its rollback (no schema of its own) |
| `pins` | Packages held at a version (schema 2) |
| `files` | What each file of an installed package held at installation: SHA-256, or the target of a link (`ferro audit`, schema 6) |
| `cloned` | How many files, and bytes, the installation of each version cloned (no schema of its own) |
| `tap_rotations` | The rotations of keys followed in each signed registry, by their SHA-256, and the keys they led to: they are never applied again (no schema of its own) |
| `taps` | Registries added with `ferro tap add`: kind, source, dates (schema 3); the public key of a signed one and the highest manifest version seen (schema 5); its trust policy, builds allowed and hosts (schema 7) |
