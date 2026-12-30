# Security

What FERRO guarantees today, and what it does not yet. To report a vulnerability, see
[SECURITY.md](../../SECURITY.md).

## What is verified today

- **HTTPS only.** Downloads over plain HTTP are refused (except from `localhost`,
  for a registry being developed). A redirection from HTTPS to HTTP is refused.
  Addresses carrying credentials are refused.
- **Integrity.** Every artifact has a SHA-256 in its formula. A downloaded file whose
  digest differs is deleted and never installed; a cached file is verified again each
  time it is used, and discarded if it changed.
- **Safe extraction.** An archive cannot write outside its package: absolute paths
  and `..` are refused, symbolic links may only point inside the package, nothing is
  written through a link, hard links, devices and named pipes are refused.
  Permissions are reduced to "executable or not" (no setuid, no world-writable
  files). The number of entries and the unpacked size are limited.
- **No code from a formula is executed without your consent.** Installing a binary
  copies and links files. A build from source runs commands of the formula and of
  the sources: FERRO shows each of them first, and builds only what you accepted (an
  answer on the terminal, or `--yes`); `build.enabled = false` turns builds off.
  Sources are verified against their SHA-256 and extracted safely like any artifact,
  the build runs with a cleared environment, and its output is logged. Installing runs
  no test command.
- **Test commands, only when you ask.** `ferro verify --run`, `ferro formula check --run` and
  `ferro formula bump --run` run the programs of others, isolated like builds and with less in
  view: no network, no other process, only the system and the packages of FERRO to read (on
  macOS, what the limits below say), an empty home to write in, thrown away, an environment with
  nothing of yours, 60 seconds. `build.sandbox = "off"` does not change it. Where FERRO cannot
  isolate, nothing runs, unless you add `--allow-no-isolation`; a program that detaches
  itself can then outlive its time. What Python compiled beside the modules of a package is not
  used there: they are compiled again from their verified sources. `verify --run` runs nothing of
  a package whose files changed, nor of one that was [withdrawn](#withdrawn-versions) as
  dangerous or that needs such a one.
- **FERRO itself, signed.** Every binary of FERRO is signed by its CI: a build
  attestation (SLSA provenance) made with Sigstore, published next to it as
  `<archive>.sigstore.json` with its SHA-256 and its manifest. `ferro self update`
  replaces nothing unless the archive has its published SHA-256, the attestation is
  genuine and about this very archive, was made by `.github/workflows/ci.yml` of
  FERRO's repository on `dev` or `master` (verified offline against the roots of
  trust shipped in FERRO), and the new binary runs and says it is the version
  announced. The replacement is one rename; the previous binary is kept as
  `ferro.previous`. The CI tries all of it on each platform, a binary without its
  signature included (refused). The site asks as much before it publishes: an archive that
  `ci.yml` did not sign on `dev`, or one that is older than what is online, stops the deployment, and
  what is published stays ([`scripts/binaries.sh`](../../scripts/binaries.sh)). [FERRO Desktop](../commands/README.md#ferro-desktop) is held to the
  same: the archive is signed under its own name, so that neither is taken for the other. It is
  put in one step in the place of the one before, and never in that of another application.
- **Isolated builds.** A build from source is isolated: with bubblewrap on Linux
  (namespaces: no network, no other processes, a private `/tmp`), with `sandbox-exec`
  on macOS (a Seatbelt profile). It can write only in directories of its own, thrown
  away with it: its sources, its temporary files, its Cargo cache and its home (on
  macOS, also the private temporary directories of the user under `/var/folders`, where
  the developer tools keep their caches). Only `cargo fetch` gets the network, and the
  proxy variables. It runs outside of the source, with nothing the source chooses: no
  program, toolchain or credential provider of its `.cargo/config.toml` or
  `rust-toolchain.toml` runs then ([what is taken from
  them](../formulas/README.md#cargo)). No code of the package has the network, on
  condition that builds are isolated. FERRO 0.40.1 and older ran `cargo fetch` in the
  source: a package could have a program of its own run at that moment. Until FERRO 0.118, the
  tools were asked for their versions in the source before that step: on Linux, a toolchain that
  the package brings could then choose a program for `cargo fetch` to run. They are asked after it
  now. Where builds cannot be isolated
  (Linux without bubblewrap), nothing is built: `build.sandbox` is `required` unless
  you choose `auto` or `off`.
- **A build cannot change what another one compiles.** The only thing builds share is
  the crates they downloaded, which FERRO copies itself and checks against the SHA-256
  of `Cargo.lock` before each use; never the sources Cargo unpacked, nor an index, nor
  anything a build wrote. Older versions had one Cargo cache that every build
  could write: it is removed at the first build.
- **Builds read only what they need.** An isolated build sees neither your home
  directory (SSH and signing keys, FERRO's included, cloud and registry credentials,
  browser profiles, documents) nor the rest of the machine (other users, `/var`,
  `/run` and its sockets, `/mnt`, other disks, the settings of `/etc`). It reads:
  the programs and libraries of the system (`/usr`, `/bin`, `/lib`, `/opt`, `/nix`;
  on macOS `/System`, `/usr`, `/bin`, `/opt`, the developer tools and Xcode); of
  `/etc`, a fixed list (certificates, name resolution, `passwd`, the dynamic linker);
  its toolchains (`~/.cargo` and `~/.rustup`, the directories of your `PATH`, the
  certificate files named by `SSL_CERT_FILE`, `SSL_CERT_DIR` or `CARGO_HTTP_CAINFO`);
  FERRO's packages and commands; and what you add with `build.readable`. Even there,
  the `credentials` and `config.toml` files of every Cargo home are hidden (the build
  gets [a copy without any credential](../formulas/README.md#cargo)), and so is your home
  directory when it is inside one of the system (`/opt/ci`, `/usr/local/ci`), but for its
  toolchains; when it is `/opt` or `/usr/local` itself, what a dot hides in it
  (`.ssh`, `.netrc`). When FERRO cannot read the settings of Cargo, everything of its
  home but the programs and the downloads is hidden. On Linux the build starts
  from an empty root into which these are mounted read-only; on macOS the profile
  denies every read but these (and the metadata, not the content, of the directories
  on the way to them, which resolving a path needs, of the build log the tools write
  to, and `~/.CFUserTextEncoding`). The build log lists what was readable, and what was
  hidden in it.
- **Registries over HTTPS only.** Git registries are cloned and archive registries
  downloaded over HTTPS, into a staging directory, then checked before they replace
  the previous version; an archive goes through the same safe extraction as packages.
  Git never asks for a password (`GIT_TERMINAL_PROMPT=0`). A local registry is linked:
  FERRO never deletes your directory.
- **The official catalog.** `ferro update` takes a newer catalog than the one embedded in
  `ferro` only if all of this holds; otherwise the one in use stays:
  - the archive has the SHA-256 published with it, and a genuine Sigstore attestation that
    FERRO's CI (`.github/workflows/ci.yml` of its repository, on `dev` or `master`) made
    this very file under the name `ferro-catalog.tar.gz`: a binary of FERRO, signed by the
    same CI, is not taken for a catalog, nor a catalog for a binary by `ferro self update`;
  - it says itself that it is a catalog, with the number it was published under, higher
    than that of the embedded one and than any already taken; it has not expired;
  - this FERRO can read formulas in it.

  It is never extracted. Its SHA-256 is compared each time FERRO starts: changed or gone,
  the embedded one is used, and FERRO says so. Its formulas give their artifacts the same
  SHA-256 checks as any other.

  To know whether there is one, `ferro update`, and no other command, reads a file of a few
  lines at the two addresses of `ferro self update` (GitHub Pages and the copy on Cloudflare
  R2, or `FERRO_DOWNLOAD_URL` alone), then the archive and its signature if it is newer.
  These are plain downloads of public files, as those of any package: the servers see your
  address and the version of FERRO (`User-Agent`), and nothing of your packages, your
  machine or you is sent. For an application of Homebrew's catalog, the server of its vendor
  reads `Homebrew/7 (compatible; ferro/…)`: a few answer only to that name. `ferro config set registry.official embedded` turns it off.
- **What the projects say of themselves.** Only `ferro formula bump --health` asks GitHub, GitLab
  and the vendors about the projects of a registry you look after, and the CI, every Monday,
  about those of the official one. Users ask nobody: `ferro info` reads the
  [answers](../formulas/README.md#what-the-projects-say) that came with the registry, under its
  signature, as whoever signs for the registry wrote them. They change nothing of what is
  installed. The token of `GITHUB_TOKEN` goes to addresses that begin with
  `https://api.github.com/` and to no other, one that GitHub redirects to included, and is not
  in what FERRO prints, logs or writes. In the CI, the step that asks runs before any program of
  others, and the steps that run them do not have it.
- **Signed registries.** A registry added with `ferro tap add --key ed25519:…` is used
  only while its Ed25519 signature holds: its manifest lists every formula with its
  SHA-256, so the signature covers the formulas and, through their digests, the
  artifacts. It is checked when the registry is added, before a refresh replaces it,
  and every time it is read. A file changed, added or removed, an older manifest than
  one already seen (rollback) and an expired one (frozen metadata) are refused, and
  the whole registry is left out. `security.require_signatures` leaves out every
  unsigned registry. Signing keys are created readable by their owner only.
- **Several keys and a threshold.** A registry can be trusted with several keys, of
  which a number must have signed its manifest (`ferro tap add --key … --key …
  --threshold 2`; maintainers co-sign with `ferro tap sign --add`): one key lost or
  stolen is not enough to change it. Each key counts once.
- **Delegated keys.** The keys of a registry can delegate some packages (names or
  prefixes) to another key (`ferro tap delegate`), which then signs them alone in a
  manifest of its own (`ferro tap sign --delegation`), with its own version and
  expiry: a delegated key that lists another package, an older delegated manifest
  and an expired one are refused. A delegation can have several keys and a
  threshold, and delegate part of its packages further (four levels at most). See
  [what a delegated key can do](#what-a-delegated-key-can-do).
- **Rotations announced by the registry.** A registry announces new keys in
  `rotations/<n>.toml`, signed by the keys it replaces and by the new ones (`ferro tap
  rotate`); FERRO follows the chain from the keys it trusts and records the new ones,
  as TUF's root metadata works. A rotation the trusted keys did not sign is ignored, and so are
  those already followed: a key that was taken away does not come back when the last ones are
  hidden. FERRO records them since 0.121, when it first reads the registry: whoever adds a
  registry for the first time gets the rotations that are shown.
- **Trust policies.** Each registry can be denied builds from source and limited to
  the hosts its artifacts may come from (`ferro tap policy`); refused packages are
  refused before anything is downloaded. The key of a signed registry is rotated
  with `ferro tap key`, only to a key the registry verifies with.
- **Policies.** `ferro policy` writes the rules of an environment in a file: allowed
  and denied registries, packages and versions, pre-releases, signed registries and
  build attestations required, processors and systems, builds from source, services
  and their hardening. Those of a company can come from a signed registry that is
  [followed](../commands/README.md#ferro-policy-follow-registry---yes--unfollow---yes): only what the
  registry's own keys signed is taken, never an older version, by `ferro update` alone.
  `/etc/ferro/policy.toml` has those of the whole machine, for every account:
  [a package must pass both](../policies/README.md). Every installation, upgrade, restoration, rollback and change of
  the active version is checked against it first, as its file is once nothing else changes the
  installation, and so is adding a registry or starting
  a service; `ferro policy test` and `ferro doctor` report all that is installed and breaks it,
  the packages and the applications of Homebrew and the versions kept beside included, and say
  what they could not judge. A rule on versions [means the same](../commands/README.md#ferro-policy-show--test---file-f--apply-file---force--clear)
  for every package, whatever its version looks like.
  What is installed already keeps working, and a service that runs already goes on: it is
  reported after an upgrade. A policy cannot weaken FERRO: the SHA-256 of its own artifacts is always
  checked. An application of Homebrew whose vendor gives no digest is refused under
  `require_vendor_checksum`.
  One that cannot be read allows nothing: what installs or starts something is refused, and
  the rest works. It is written in one go, so that a power cut leaves the one before. For that of
  the machine, the last one that could be read holds meanwhile, and each command says so.
- **Isolated profiles.** `ferro profile create` gives an environment its own
  packages, settings, registries, policy and services, in its own directory; only
  the cache of verified artifacts is shared.
- **Provenance and audit.** Every installed package records where it comes from (its
  registry, the key that registry was signed with, its artifact and digest, built or
  not) and the SHA-256 of each of its files. `ferro audit` finds a file changed,
  removed or added since, packages whose registry is no longer trusted, and those that
  a signed registry no longer offers.
- **Interfaces that are other programs.** `ferro session`, a hidden command, answers a program
  of the same user through two pipes: no port is opened, and whoever can start it could start
  `ferro install` as well. What it is asked is data (a package, a text, the number of a plan
  that was shown), never a command, nor the file of a formula; it is under the same policies, verifies the same, and never
  runs `sudo` nor the program of a maker. See [how it
  works](../architecture/README.md#an-installation).
- **Known vulnerabilities.** `ferro audit --vulnerabilities` lists those known of the
  installed packages, FERRO's and Homebrew's, with the version that corrects them. It
  asks [OSV](https://osv.dev), and only when it is run: the service is told the names of
  the public projects of the packages, not the versions installed, and nothing of what
  comes from your own registries, taps or files. A version is said not to have a
  vulnerability only when the project itself gives the correction on the branch of that
  version, and no source is against it; what cannot be told is counted and said, with the
  reason, as is what cannot be looked up; and a failure of the network is an error, never
  a good answer. See [the
  command](../commands/README.md#ferro-audit---vulnerabilities-package).
- **Versions of other taps.** For what Homebrew installed from another tap than its own,
  `outdated`, `upgrade` and `ferro ui` ask GitHub (`raw.githubusercontent.com`) for one file of
  the tap for each, its formula or its cask, at most once a day or after `ferro update`: GitHub
  can tell that it is probably installed. Only the address recorded for the tap is asked, with no
  password, key or cookie; the file is read as text and never run. `ferro config set
  homebrew.taps off` turns it off.
- **What FERRO compiles.** An official package whose project publishes no program for your machine
  is [compiled by the CI of FERRO](../formulas/README.md#what-ferro-compiles) from its verified
  source, isolated, twice, and signed by `.github/workflows/made.yml`: FERRO refuses one that another
  workflow signed. `ferro info` says that it comes from there.
- **Packages of other taps.** One is installed when it is named in full, or when its tap was
  added. FERRO follows what its file says without running it, and refuses what it does not
  follow; its archive must have the SHA-256 of that file, and nothing of it leaves the directory
  of the package. No signature covers the file itself: whoever can write in the tap chooses what
  is installed, as with Homebrew. See [what is
  read](../homebrew/README.md#newer-versions-in-another-tap).
- **Provenance of sources.** A formula declares the repository of its sources
  (`package.repository`); FERRO tells whether each artifact comes from it, from the
  package registry the project publishes to, or from elsewhere (`formula check`,
  `info`, `audit`), and a registry can be made to refuse the last kind (`ferro tap
  policy --provenance declared`). An address that climbs out of the repository (`..`) is from
  elsewhere. This compares addresses: it says where an artifact
  is downloaded from; build attestations, below, say how it was built. A text that a formula
  [adds itself](../formulas/README.md#installfile) comes from no repository: it is shown, with its
  path, wherever the package is, and `declared` refuses the formulas that have one.
- **Mirrors.** [A mirror](../commands/README.md#ferro-mirror) is only another place to read files from:
  nothing in it is trusted because it is there, not even its own `mirror.json`, from which nothing is
  installed. Its packages must have the SHA-256 that a catalog gives, its catalogs the signature of
  Homebrew or of FERRO's CI, and `ferro self update` asks as much of the `ferro` it has. An attestation
  that it has is used, and kept, only when it proves that this file was built in the project of this
  package, or by Homebrew; anything else is not an answer, and the project is asked. The policies, and the records of what is installed, see the
  address where a file is published. A file of the mirror that is not the right one is not used: the
  one of its address is, or, with `download.mirror_only`, the installation stops. A catalog of the
  mirror only serves when no address has the published one, is said to, with its date, and never takes the
  place of a newer one. Making a mirror verifies all of this too, and a file whose attestation is false
  stays out of it. An address with a password is refused, and none is written in it. Others may write on
  the disk of a mirror: a link in the place of one of its directories is refused, and nothing is
  written or removed through it.
- **Build attestations.** Projects that build their releases in a CI publish
  attestations signed through [Sigstore](https://www.sigstore.dev): GitHub
  (`actions/attest`), npm (`--provenance`), PyPI (PEP 740). FERRO finds them on its
  own for artifacts downloaded from GitHub releases, npm and PyPI, or where a formula
  names them (`attestation = "…"`, such as a `.sigstore.json` file), and verifies them
  entirely offline, with Sigstore's roots of trust shipped in the binary: the
  certificate of the signer was issued by Sigstore's authority (Fulcio) for signing
  code, and is in the public log of certificates, whose signed timestamp it holds; the signature is that certificate's; the transparency log (Rekor) signed the
  promise of the entry, which dates it while the certificate was valid, and its proof
  of inclusion up to a checkpoint signed by the log holds; the entry is about this
  very signature; the statement names the artifact's digest. The repository the
  certificate names must be the one its formula declares. A false attestation stops
  the installation whatever the setting; `security.attestations` is `check` (where
  published, the default), `required` (no artifact without one) or `off`. What was
  verified (repository, workflow, commit, runner) is recorded with the package and
  shown by `ferro audit`. The packages of Homebrew are verified in the same way, by [the rules
  Homebrew has](../homebrew/README.md#what-is-checked): only its own workflows can sign for it.
- **A bill of materials that claims no more than FERRO knows.** `ferro sbom` writes what
  is installed as SPDX or CycloneDX: the SHA-256 are those FERRO checked, or are said to
  be Homebrew's own word; licences are declared ones, never guessed; what is not known, or
  known not to be complete, is marked so. It does not say who you are, and leaves out the
  addresses it can recognise as not public, which is not all of them (see
  [`ferro sbom`](../commands/README.md#ferro-sbom-package---format-spdxcyclonedx---output-file)).
- **Dependencies audited.** The CI checks the Rust dependencies of FERRO and of its
  website with [cargo-deny](https://github.com/EmbarkStudios/cargo-deny) on every
  push: known vulnerabilities (RustSec), unmaintained and yanked crates, licences
  (permissive only, see [`deny.toml`](../../deny.toml) and
  [`site/deny.toml`](../../site/deny.toml), where the site's framework, from the
  owner's own repositories and proprietary like FERRO, is stated with the hash of its
  licence) and sources (crates.io only, and those repositories for the site). A
  finding stops the merge into `master`.
- **No root.** Everything lives under `~/.ferro`, with the permissions of the user.
- **Transactions.** A failed installation leaves nothing behind and puts the previous
  version back. An interrupted one, by a power cut included, is reported by `ferro
  doctor`, and undone or finished by the next command that changes something: what is
  said installed is whole on the disk. Putting it back in order never deletes the last
  copy of anything: what FERRO cannot decide about stays or goes to `~/.ferro/recovered`,
  it says where, and the other packages go on
  ([how it is tried, and where it is not](../development/README.md#power-cuts)).
- **Rollbacks verify too.** Undoing an operation installs the previous version from
  the formula that was kept, with its digest: from the cache after a fresh check, or
  downloaded again over HTTPS.
- **Commands have one owner.** A package cannot take the command of another, and a
  file you placed in `bin/` is not replaced without `--force`.
- **A project's file installs nothing and runs nothing.** A `ferro.toml` only chooses,
  for its directory, among the versions you installed: the shell hook reads it and
  the links of `bin/`, never downloads, and executes nothing from it. Entering a
  directory you do not trust can make an older version you installed the one that
  runs there, and nothing else; `ferro current` shows it. A version in quarantine
  is not put back on the `PATH` by a `ferro.toml`.

- **The packages of Homebrew.** Their catalog is used only if Homebrew's signature on it
  is genuine (its public key is in FERRO), and each package only if it has the SHA-256
  this catalog gives. No formula is executed: the steps that follow an installation
  come from the signed catalog, and FERRO carries out the ones it knows, without a
  sandbox, with your rights and an environment without your variables. See
  [the packages of Homebrew](../homebrew/README.md#what-is-checked).

## What a delegated key can do

A key delegated `tool` and `lib*` can:

- publish, change and withdraw any version of `tool` and of the packages whose name begins
  with `lib`, those that do not exist yet included;
- choose, for these packages, everything a formula says: the artifacts and where they come
  from (within the [policy](../commands/README.md#trust-policies) of the registry), the
  build commands, which you accept before they run, the service, the dependencies, among
  the packages that your registries have, and the names of the commands. A package `tool`
  can have a command `git`: it does not replace the one of another package of FERRO, but
  can come before the one of the system on your `PATH`;
- delegate part of these packages to other keys;
- make the whole registry unusable, by a delegated manifest that is wrong or has expired:
  FERRO then keeps the previous copy, or uses none.

It cannot publish a package of another name. The manifests say by directory who signs for
what, and in a registry that has a delegation, a formula is used only if its `package.name`
is its directory, letter for letter: in `formulas/tool/`, a formula named `other` is left
out with a warning, whoever signed it, and the rest of the registry is used. This is checked
in one place, for everything that reads the formulas of a registry: installing, upgrading,
dependencies, versions side by side, bundles, search. Whether there is a delegation is read
in the signed manifest: nobody can hide one by removing files.

Without a delegation, or without a key, there is nothing to get round: the same keys sign
for every name, or nobody does. A formula out of its place is used there, as before; `tap
sign` warns the maintainer, who has to move it before delegating anything.

**FERRO 0.40.0 and earlier did not check this.** With them, a key that has any delegation
can publish a package of any name, a newer version of one that the registry's keys sign
included, and `ferro info` and `ferro audit` say that the registry's keys signed it. The
correction is in FERRO itself: the registry has nothing to sign again, and whoever keeps an
earlier FERRO stays exposed until `ferro self update`. Registries without a delegation are
not concerned, nor is the official registry: nothing changes for them.

If you added a signed registry that delegates packages, update FERRO, then run `ferro
update` and `ferro audit`. In such a registry, the audit points out every package, versions
kept beside included, whose exact version the registry does not offer today with the same
artifact, and gives the command that remedies: `ferro upgrade`, `ferro install --force
<registry>/<package>` or `ferro uninstall`. It cannot tell a package installed this way from
an old version that was deleted since: in both cases nothing shows any more who may sign it.
One that was [withdrawn](#withdrawn-versions) is told with its reason. The registry is asked before the key recorded at the installation: after a rotation,
what it still offers is not a warning.

## Withdrawn versions

A registry can [withdraw](../commands/README.md#withdrawn-versions) a version it published:
FERRO then refuses it whoever insists, and tells those who have it. This is what it does and
does not:

- **It gives no other right.** A withdrawal is signed as the formulas are, by the keys that
  sign for its package today: those of the registry or those of the delegation. It says
  nothing of another package, nor of another registry, FERRO's own included. Whoever holds
  these keys can withdraw good versions: they could already delete them.
- **It cannot be used to push a version.** `instead` is only shown if it is a version of the
  same package that the same registry offers, and FERRO never installs, replaces, goes back
  or removes anything because of a withdrawal: it gives the command. That command stays
  within the registry the package came from. A package of the same name of another registry is
  not put in its place: when nothing says which one you want, FERRO refuses and gives the
  command that names it. Otherwise, making a registry withdraw a package would be a way to
  have yours installed.
- **It cannot be used to block the others.** A registry can withdraw `git` without ever
  having had it. This does not stop the official `git`, nor what the packages of another
  registry need of it: they are installed, with a warning. Between two registries that you
  added, it makes FERRO ask which one is meant, and no more: a registry can do the same
  by publishing a package of that name, and `ferro install other/tool` always answers.
- **Its text is the text of others.** Characters that a terminal obeys, that are not seen or
  that turn the text around are removed, the reason is cut at 300 characters, shown between
  quotes that nothing in it seems to close, without the backquotes that FERRO writes its
  commands between (nor what looks like either), and its addresses are left out (`https://…`, `www.…`, `host.org/path`,
  `host.org:8080/…`, `192.0.2.7/…`, `name@host.org`, in letters of full width too). A bare name such as `example.org` is not told from a file name and stays:
  do not follow what a reason would have you do beyond the command that FERRO gives.
- **A mirror can hide it, for a time.** Whoever serves the registry cannot remove the
  withdrawal alone, which would break the signature, nor give back an older copy to a FERRO
  that saw a later one. They can keep serving the last copy from before the withdrawal, or
  fail: nothing shows it but the age of the signature, which `ferro update` says, until it
  expires and the registry is left out. Sign for a short time (`--days`) if this matters.
  A registry without a key has none of this protection.
- **It is known once the registry was refreshed.** Nothing is asked for in the background.
- **It is not forgotten with its registry.** FERRO records what a signed registry withdrew
  each time its signature is checked. When its files no longer verify (changed, expired, put
  back as they were before), are missing, or once it is removed (`tap remove`), the versions
  that came from it stay withdrawn, for `switch`, `rollback` and the formulas FERRO kept too,
  until the registry says something else under a valid signature. A registry that was removed
  has no effect on the packages of the others. The withdrawals of a registry without a
  signature are not recorded: they count while it is there and has them. If you add a
  registry without a key under the name of a signed one, what that one withdrew is forgotten.
- **It is about registries.** A formula file, a portable bundle opened where the registry is
  not there, and a copy under another registry name are not concerned.

`ferro update` also warns when a version comes back with other files after it was withdrawn,
or changes files without a word, when it has a copy of before to compare with. A withdrawal
keeps the SHA-256 of what it takes away, version by version; where one does not, those of the
installed version are used, and FERRO says which versions it could not compare. The change of
keys it tells is not recorded in `ferro history`.

## What is not there yet

- **The official catalog, held back.** Whoever controls the network or the server can keep
  a newer catalog from being seen: `ferro update` then says that it could not refresh, or
  takes one that is already old, for 45 days after it was made at most. A catalog already
  here never stops being used because of its age (`ferro doctor` says when it expired).
  What is checked at each start is that the file is the one `state.json` names; the
  signature is checked when it is downloaded, and by `ferro tap verify official`: a program
  that runs as you can write both, as it can replace `ferro` itself. What the server sends
  is refused beyond 16 MB for the catalog, 1 MB for its signature and 64 kB for the file that
  announces it.
- **The official catalog, a single maintainer.** Whoever can write in the repository of FERRO,
  or in its CI, can publish a catalog and a `ferro` that everyone accepts: nobody else has to
  agree. A number of maintainers who must, a published history of what each one changed and
  copies of the catalog on other servers wait for a second maintainer. Any other registry can
  already ask for several keys (`--threshold`).
- **What Python compiles in its packages.** Python writes, in the `__pycache__` beside its
  modules, a compiled copy that it then runs in place of the module. `ferro verify`, `audit` and
  `watch` accept such a file when it is as Python writes it by itself, for the module that is
  beside it: the same size and the same time in its first bytes. What it holds is **not
  verified**: a program that runs as you can write one that says otherwise than the module. The
  first two say how many there are, and `ferro install --force <package>` removes them.
- **Authenticity, beyond signed registries.** The official formulas are embedded in
  the `ferro` binary, or in a catalog signed as the binary is, so they are as trustworthy
  as the binary. Registries added
  without `--key` and formula files are trusted as you trust their author and the
  HTTPS server they come from. If enough keys of a registry are stolen together
  (as many as its threshold), the thief can sign a rotation to keys of their own:
  keys that sign rotations must be kept apart. Artifacts are authenticated through
  the signed manifest that carries the digest of their formula (as TUF's targets
  metadata does), not by a signature of their own.
- **Isolation is a choice you can undo.** With `build.sandbox` set to `auto` (where
  the system cannot isolate) or `off`, a build runs with your rights and can read and
  write what you can: FERRO states it before each build, in the build log and in
  `ferro doctor`. An isolated build runs with your user and reads what the list above
  shows: a directory of your `PATH`, or one you add with `build.readable`, is readable
  with everything in it. `sandbox-exec` is deprecated by Apple, although still
  shipped: there is no other way for a command-line tool to sandbox a process on
  macOS.
- **Services.** A service runs with your user, started by its service manager (never
  as root) with the hardening it offers (see [services](../commands/README.md#ferro-services)):
  it can read what your user can, but for keys and credentials, and write only its
  own directory, its log and temporary files. With `services.hardening basic`, or
  where systemd has no namespace to give (it then says so, or refuses when a policy
  requires the full hardening), it can write what your user can. Start only services of packages you trust.
- **Attestations, where they cannot be checked.** An attestation says which workflow,
  in which repository and from which commit, built an artifact: not that the workflow
  or the commit can be trusted. Only Sigstore's public instance is known: attestations
  issued by another authority (GitHub's own instance, which signs private
  repositories and the attestations GitHub makes of releases), signed with a publisher's key (npm's
  publication attestations), or dated by a timestamp authority instead of the log's
  promise (Rekor v2) are not verified; they count as no attestation, and
  `security.attestations required` refuses them. The roots of trust are those shipped
  with FERRO: a new root of Sigstore needs a new FERRO. GitHub answers 60 requests an
  hour without an account: beyond that, an attestation cannot be fetched and counts
  as none (`required` refuses).
- **Quarantine.** `ferro quarantine` keeps a package from running with the means a
  user has: its commands off the `PATH`, its files no longer executable, its service
  stopped. It cannot stop a copy run by its full path or a user who gives the
  permission back: FERRO has no root and does not pretend to block more.
- **Audit scope.** `ferro audit` compares files with what FERRO recorded in its own
  database; `ferro audit --deep` also with the artifact of the registry, verified
  again, so a change hidden in the database is found too. Someone who controls your
  user account can still change the `ferro` binary itself, or what it is shown: no
  audit run from a compromised account can be trusted. A package built from source
  is compared with the database only; `ferro reproduce` builds it again and compares it
  with what its source gives, which says something only for a source that gives the
  same files twice, with the tools it was built with.
- **Vulnerabilities.** `ferro audit --vulnerabilities` knows what OSV does: two in three
  of the most installed packages cannot be checked, and about 9 in 10 of the
  vulnerabilities known of their projects are neither proved nor ruled out, because
  nothing the project wrote is enough to tell.
  It compares versions: it does not know whether you use what is vulnerable, does not see
  libraries copied into a package, and may list an old branch that was corrected too. An
  entry that is wrong gives a wrong answer. The answers are not signed: they are
  trusted as the HTTPS server they come from, are limited in size (32 MB each, 1 GB
  received and 256 MB kept in memory for a run), and their control and invisible
  characters are removed before they are shown. A redirection of the service is refused:
  the question is never sent to another address.
- **What programs are made of.** `ferro sbom` lists the packages, not the libraries
  compiled into them: a vulnerable library inside a static program does not show there.
  The file is not signed, and tells the state of the moment, not that files are still
  intact: that is `ferro verify`.

- **A mirror that is old.** Whoever keeps a mirror decides how old it is. A machine that has only the mirror
  cannot know that Homebrew has corrected a package since: FERRO gives the date of the catalog it uses,
  nothing more. That an attestation is missing from a mirror (the project had none, or could not be
  asked that day) is not proof either: with a network the project is asked, and
  `security.attestations required` refuses the package without one.
- **The `ferro` of a mirror, on a machine that has none.** It is what checks the rest, and nobody checks it
  there: [verify it before](../commands/README.md#ferro-mirror), on a machine you trust.
- **The first installation.** `install.sh` checks the SHA-256 of the binary it
  downloads, from the same server: it cannot verify a Sigstore signature in a shell.
  Once FERRO is installed, `ferro self update` verifies the signature of every next
  binary. The script itself is trusted as the HTTPS server it comes from.
  Run again where FERRO is already, it keeps the one it replaces as `ferro.previous` (the same
  version again leaves it as it is), and puts no
  older one in its place unless `FERRO_OLDER=1` says so.

- **Watching.** `ferro watch` tells a change once it happened, it does not prevent
  it; between two looks a file can be changed and put back unseen, and a program
  running with your rights can stop the watch. `--quarantine` takes what a user can
  take (see Quarantine).
- **Policies.** They prevent mistakes and show what breaks them: they lock nobody up. Whoever owns
  `~/.ferro` can change its policy, and anybody can run an older or a modified `ferro`, `brew`, or
  a program downloaded by hand. That of `/etc/ferro/policy.toml` resists a user without root as long
  as they run a FERRO that reads it (0.53 and later), in the `/etc` of the machine: where Linux lets
  users make namespaces, they can start it in one that has another `/etc`. No variable, setting,
  profile or `FERRO_HOME` leads it elsewhere. The copy that is kept of it belongs to the user, who
  can change it: it is only read while the file of `/etc` cannot be, so give this one rights that
  let everybody read it. What was downloaded and checked, such as the list of Homebrew's packages,
  is in the home of the user too, and is not checked again at each command.
- **The policy of a registry that is followed.** It is for people who want to follow it. The owner of
  `~/.ferro` can stop, delete or change `~/.ferro/policy`, or choose another `FERRO_HOME`, and FERRO
  0.53 or older does not read it: nothing says that it was there. Three more limits:
  - *the first look*. Whoever gives you the address and the key decides the rules. Compare the key
    that `ferro policy follow` shows with the one its owner gives by another way;
  - *a stolen key*. Whoever has enough keys can publish other rules, or none, and each `ferro update`
    takes them. It says which rules changed, and removes nothing. A policy only refuses, so rules
    from a thief install nothing by themselves. [Several keys](../commands/README.md#several-keys)
    make it harder. To leave a stolen key, follow the registry again with the new one;
  - *silence*. Whoever stands between you and the registry cannot change the rules, but can keep the
    new ones from you. If nothing answers, `ferro update` fails, and after a week FERRO says that
    nobody could look. But if the last version you have is served again and again, that is a success,
    as when there is nothing new, and the week starts over: only the day it expires tells. So sign a
    registry that carries a policy for a short time, and again before it ends: with
    `ferro tap sign --days 14`, new rules are not kept from anybody for more than two weeks unsaid.
- **Portable bundles.** A portable bundle is checked file by file (each artifact by
  the SHA-256 it is named by, then by the formula it travels with): it is as
  trustworthy as whoever gave it to you, as a formula file is. It names a registry for each
  formula, which [proves nothing](../commands/README.md#where-a-formula-of-a-bundle-comes-from):
  one that this registry does not have here, and that was not installed here from it, is
  refused if the registry withdrew it, and is otherwise a formula file, for the policy too.
  Attestations travel with it and are verified again. FERRO 0.49.0 and earlier believed the
  bundle: what they installed from one that lied is still recorded, and is in the history,
  under the registry it named. `ferro install --force <registry>/<package>` puts the one of
  the registry in its place.

## The programs you install

FERRO verifies that you get the file its formula names. It does not vouch for what
the program does: install what you trust.
