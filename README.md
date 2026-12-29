<div align="center">

# FERRO

**The Rust-native package manager.**

Forge your environment. Fast. Reliable. Secure. Native.

**English** · [Français](README.fr.md) · [Español](README.es.md)

[Website](https://maxlestage.github.io/FERRO/) · [Interactive demo](https://maxlestage.github.io/FERRO/en/demo/) · [Documentation](docs/README.md)

</div>

---

FERRO is a package manager for macOS and Linux, written entirely in Rust. Its own
engine, its own formula format, a transactional installer: not a wrapper around
another tool.

```console
$ ferro install ripgrep fd bat jq
FERRO
Resolving packages...
  ripgrep 16.0.0 (official)
  fd 10.5.2 (official)
  bat 0.27.0 (official)
  jq 1.8.2 (official)
Downloading 4 artifacts, 4 at a time...
Downloaded and verified ripgrep
Downloaded and verified jq
Downloaded and verified fd
Downloaded and verified bat
Installing ripgrep...
…
✓ ripgrep      16.0.0 installed
✓ fd           10.5.2 installed
✓ bat          0.27.0 installed
✓ jq           1.8.2 installed
4 packages installed successfully.
```

> **Status: 0.102.** FERRO installs, verifies, records, upgrades, removes and rolls back
> packages, precompiled or built from source (Cargo, Make, CMake, Meson) in isolation,
> from its official registry and from the registries you add, signed with Ed25519 or
> not, verifies build attestations where projects publish them, and audits what it
> installed. It also installs the packages of Homebrew and can
> [take over](docs/homebrew/README.md) from a Homebrew already there. The whole specification is implemented; its
> official catalog has 132 packages, kept up to date by the CI, and it prepares several packages at a time
> ([measured](docs/development/README.md#measurements); see the
> [roadmap](docs/development/README.md#roadmap-from-015)).

## What FERRO does

| | |
|---|---|
| **Installs and removes** | `install`, `uninstall`, `list`, `info`, with dependencies installed first and packages downloaded and extracted several at a time (`download.parallel`) |
| **Builds from source** | Cargo, Make, CMake, Meson or a command, in parallel, always isolated (bubblewrap, sandbox-exec: no network, no writes outside, reads only the system and its toolchains: nothing of your home directory or of the rest of the machine); commands shown and accepted first (`--yes`); `reproduce` builds a package twice, compares the results file by file, then with the installed one |
| **Takes over from Homebrew** | `ferro install wget` installs any compiled package of Homebrew with all it needs, without Homebrew nor Ruby: signed catalog, verified, digests checked; `ferro brew install --cask zed`, its applications and fonts. On a machine that has Homebrew, FERRO takes its packages where they are, nothing installed again; `ferro brew retire` puts Homebrew aside (`brew` then calls FERRO) and `ferro brew restore` puts it back; a `Brewfile` is read ([in detail](docs/homebrew/README.md)) |
| **Resolves** | Version requirements (`openssl >= 3`), installed and pinned packages respected, conflicts explained |
| **Reproduces** | `bundle export` writes the environment to `Ferrofile.toml`; `bundle import`, `diff` and `sync` reproduce it exactly elsewhere |
| **Follows the directory** | `ferro use go@1.26` chooses the version of a package for a directory (written to its `ferro.toml`) and installs it if needed; with the shell hook (`ferro activate`, one line), the commands follow as you change directory, with nothing between the shell and the command; `ferro exec` runs a command with them anywhere |
| **Switches** | `profile save` and `profile use`: environments saved under a name, or the `Ferrofile.toml` of a project, made current in one command; several versions of a package side by side (`install --side-by-side`, `switch`) |
| **Keeps you up to date** | `search`, `outdated`, `upgrade`, and `pin` to hold a version; `outdated` also names what is on its way out of Homebrew (deprecated, disabled or no longer published), why, until when and what replaces it, and `search`, `info` and `install` say so before you install it ([in detail](docs/commands/README.md#when-a-package-is-on-its-way-out)); [`list --released`](docs/commands/README.md#ferro-list) puts what is installed in the order of its day of release; `self update` for FERRO itself, signed by its CI |
| **Opens up** | `tap` adds registries (Git, archive or a directory), `update` refreshes them, and the official catalog too, signed by the CI |
| **Tidies up** | `autoremove` for unused dependencies, `cleanup` and `cache` for files; a cache bounded in size (`cache.max_size_mb`) that keeps what reinstalling and rolling back need |
| **Verifies** | HTTPS only, SHA-256 of every artifact, re-checked from the cache |
| **Audits** | `audit` compares every installed file with its recorded SHA-256 and tells where each package comes from; `audit --vulnerabilities` lists the known vulnerabilities of what is installed, Homebrew's packages included; `sbom` writes what is installed as SPDX or CycloneDX, for a customer, an auditor or a scanner |
| **Watches** | `watch` reports, as it happens, an installed file changed, gone or added, a command that leads elsewhere (`--quarantine` acts at once); `conflict` finds and explains conflicts between commands, dependencies, pins and registries, before an installation too |
| **Explains its environment** | `env` shows the variables FERRO gives a shell and why, writes them for sh, fish, a `.env` file or JSON, and compares them with the shell or another directory |
| **Works offline** | `bundle pack` writes a portable bundle (formulas, artifacts, attestations); `bundle import` installs it without a network |
| **Authenticates** | Registries signed with Ed25519 (`tap sign`, `tap add --key`): tampering, rollbacks and expired signatures refused; several keys and a threshold, delegated keys (themselves with several keys, delegating further), key rotations announced by the registry; provenance of sources checked against the declared repository; trust policies per registry (`tap policy`: builds, hosts) |
| **Extracts safely** | No path leaves the package: `..`, absolute paths, hostile links and special files are refused |
| **Is transactional** | Staging, validation, then activation; a failure undoes everything and puts the previous version back |
| **Remembers and undoes** | Local state in SQLite, a history of operations (`history`), and `rollback` to undo any of them |
| **Diagnoses** | `doctor` checks FERRO and what is around it: `PATH` conflicts and duplicates, unknown files, missing dependencies, binaries for another machine, permissions, leftovers, disk; `doctor --fix` applies the corrections it proposes, after asking |
| **Isolates and governs** | `profile create` and `profile switch` give separate environments, each with its own packages, settings, registries and services; `policy apply` writes the rules of an environment or a team (registries, packages, versions, attestations, platforms, builds, services), checked before every operation; those of `/etc/ferro/policy.toml` hold for the whole machine, and `policy follow` takes those that a signed registry carries |
| **Proves** | `verify` says, for every package, what was expected and what was found: each file against its SHA-256, commands, dependencies, trust, and with `--deep` the registry and the attestation verified again; `quarantine` keeps a package that changed from running until it is looked at |
| **Recovers** | `snapshot` writes the whole environment down (packages, those of Homebrew and its applications too, registries, pins, running services, machine) and `snapshot restore` brings it back, here or on another machine; `rollback <package>` and `rollback --all` undo a package or a whole command; `clean` counts what can go before anything goes |
| **Explains** | `why` tells why a package is installed, what needs it and what its removal breaks (`--tree`, `--reverse`); `graph` draws all that is installed, exports it (Graphviz, Mermaid, JSON) and tells what an upgrade changes for the others; `--explain` describes an installation, an upgrade or a removal step by step, with the reason of each step, before anything is done |
| **Needs no root** | Everything lives in `~/.ferro` |
| **Speaks JSON** | `--json` on every command; `completions` for bash, zsh, fish, elvish and PowerShell |
| **Has an interface** | `ui`: updates, installed packages, search and services, FERRO's and Homebrew's, in the terminal; `desktop`: the same in a window, FERRO Desktop, signed by the CI, for Apple Silicon and Linux; the plan is shown before any change |
| **Runs services** | `services start`, `stop`, `list`: packages in the background, through systemd (Linux) or launchd (macOS), for the user |
| **Helps write formulas** | `formula new`, `formula digest`; `formula check --run` says whether a registry can be published: files, SHA-256, commands and processor checked for the four platforms, test commands run isolated; `formula bump` brings a whole directory up to date, and with `--health` asks each project for its latest release, and whether it is archived or gone; `tap withdraw` withdraws a broken or dangerous version, and tells those who have it what to run |

Platforms: macOS (Apple Silicon and Intel) and Linux (x86_64 and ARM64).

## Install FERRO

No Rust, no Cargo, no root (then the [usage guide](https://maxlestage.github.io/FERRO/en/guide/); step by step, with the binaries by hand: the
[Install page](https://maxlestage.github.io/FERRO/en/install/)):

```sh
curl -fsSL https://maxlestage.github.io/FERRO/install.sh | sh
echo 'export PATH="$HOME/.ferro/bin:$PATH"' >> ~/.profile   # ferro, and the commands it installs
ferro doctor
```

The [script](scripts/install.sh) downloads the binary built for your machine (static
on Linux: any distribution), checks its SHA-256 and puts it in `~/.ferro/bin`. Then
`ferro self update` updates FERRO, once it has checked that FERRO's CI signed the new
binary (Sigstore). The binaries are those the CI built and tested on the four platforms.
If GitHub Pages does not answer, the script falls back on a mirror on Cloudflare R2, which
has the script too: `curl -fsSL https://pub-0c43905aeb2a4cc093abb9c25e9df233.r2.dev/install.sh | sh`.
From source instead, with Rust:
`cargo install --git https://github.com/maxlestage/FERRO ferro-cli --locked`.

## Use it

```sh
ferro install ripgrep            # a package of the official registry
ferro install ./tool.toml        # or your own formula
ferro install jq --dry-run       # what would happen
ferro search grep
ferro outdated && ferro upgrade
ferro pin ripgrep
ferro use go@1.26                # this directory uses go 1.26 (ferro.toml)
eval "$(ferro activate zsh)"     # once, in ~/.zshrc: the commands follow the directory
ferro tap add community https://example.org/ferro-registry.git && ferro update
ferro list --versions
ferro info ripgrep
ferro uninstall ripgrep
ferro install wget               # a package of Homebrew
ferro brew status                # the Homebrew of this machine, and how to take over from it
ferro history
ferro rollback                   # undo the last operation
ferro doctor
ferro config set download.retries 5
```

Every command and option: [docs/commands](docs/commands/README.md). Writing a formula:
[docs/formulas](docs/formulas/README.md).

## The repository

| Folder | Content |
|---|---|
| [`crates/`](crates) | The package manager: 24 crates, one per responsibility ([architecture](docs/architecture/README.md)) |
| [`registry/official/`](registry/official) | The official formulas, embedded in the binary and published between two versions |
| [`docs/`](docs/README.md) | Commands, formulas, architecture, security, development |
| [`site/`](site) | The website, written in Rust only with [Paquets](https://github.com/maxlestage/Paquets), and its interactive demo ([egui](https://github.com/emilk/egui)) |

```sh
cargo test --workspace           # the package manager
cd site && ./bundle.sh && cargo run --release    # the website, on http://localhost:3000
```

## Automation (everything works from a phone)

Every push is tested by [`ci.yml`](.github/workflows/ci.yml): the package manager on
the four platforms, where the official packages are installed and run for real, and
the website. When it is green, `dev` (and only `dev`) is **merged into `master`
automatically**, then the website is deployed.

| Where | How | Setup, once |
|---|---|---|
| **GitHub Pages** (first) | [`pages.yml`](.github/workflows/pages.yml) exports the site to static files and publishes them with the installation script and the binaries (`/install.sh`, `/dl`), after every merge into `master` | none |
| **Cloudflare R2** (mirror) | [`pages.yml`](.github/workflows/pages.yml) copies the installation script and the binaries to an R2 bucket served at `https://pub-0c43905aeb2a4cc093abb9c25e9df233.r2.dev` with [`scripts/mirror-r2.sh`](scripts/mirror-r2.sh) | secrets `CLOUDFLARE_API_TOKEN`, `CLOUDFLARE_ACCOUNT_ID` |
| **Nuage DB** (downloads) | not on GitHub Pages, whose files are static: run as a server, the site counts each archive of FERRO it serves (archive, installation script or `self update`, time; no address) in the application `ferro` of a Nuage DB server; `/api/downloads` gives the totals | environment variables of the server `NUAGE_URL`, `NUAGE_TOKEN` |
| **Binaries** | [`ci.yml`](.github/workflows/ci.yml) builds `ferro` on the four platforms (static on Linux), tests it by installing the official packages, and packages it with its SHA-256; the deployments publish those very files. No tag, no numbered release | none |

## License

FERRO is **proprietary software**: © 2026 Maxime Nathan Lestage, all rights reserved.
No right to use, copy, modify or distribute it is granted without written
permission; see [LICENSE](LICENSE).

## Security

What FERRO verifies today and what it does not yet: [docs/security](docs/security/README.md).
To report a vulnerability: [SECURITY.md](SECURITY.md).

## Author

Designed and developed by Maxime Nathan Lestage. FERRO is an independent project, not
affiliated with Homebrew.
