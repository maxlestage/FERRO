# Formulas (FFM)

A package is described by a formula: a TOML file in the *Ferro Formula Manifest*
format. This is schema 1, as FERRO 0.5 reads it.

```toml
schema = 1

[package]
name = "ripgrep"
version = "16.0.0"
description = "Recursively search directories for a regex pattern"
homepage = "https://github.com/BurntSushi/ripgrep"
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
| `package.version` | yes | `1.2.3`; `1.2` and `1` are read as `1.2.0` and `1.0.0` |
| `package.description` | yes | One line |
| `package.homepage` | no | An HTTPS address |
| `package.license` | no | An SPDX expression |
| `package.maintainer` | no | |
| `package.categories` | no | |
| `platform.os` | yes | `macos`, `linux` |
| `platform.arch` | yes | `x86_64`, `aarch64` |
| `dependencies.packages` | no | The packages needed to run this one, each with an optional version requirement (see below) |
| `[[binary]]` | see below | A precompiled artifact for one platform |
| `[source]`, `[build]` | see below | Where the sources are and how to build them |
| `install.bin` | yes | The executables to put on the `PATH` |
| `test.commands` | no | Commands that check the installation |

A formula needs at least one `[[binary]]` or a `[source]`. FERRO 0.5 installs from
`[[binary]]` only: `[source]` and `[build]` are read and checked, and used by the
build engine of a later phase. `test.commands` is read too; nothing of a formula is
executed in 0.5.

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
under the single name of `install.bin`.

### `install.bin`

Paths inside the package, after `strip_components`. The command is the file name:
`bin/rg` provides `rg`. A command belongs to one package: two packages cannot both
provide `rg`.

## Checks

A formula is refused, with every problem listed, when:

- a field is unknown (a typo) or the TOML is broken: the line is given;
- the schema is not `1`, the name or the version is not valid, the description is empty;
- an address is not HTTPS (plain HTTP is accepted for `localhost` only), or carries credentials;
- a digest is not a SHA-256 (placeholders such as `REPLACE_WITH_VERIFIED_HASH` are refused);
- a binary is for a platform missing from `[platform]`, or two are for the same one;
- the format of an artifact cannot be told;
- `install.bin` is empty, names a command twice, or has a path that is absolute or contains `..`;
- a dependency is not a valid name or requirement, is listed twice, or is the package itself.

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

(A directory placed directly in `~/.ferro/registries/<name>/` is read too.)
`ferro install tool` finds them; several files of a package are several versions, and
the newest that matches is used. When two registries have a package of the same name,
FERRO asks you to choose: `ferro install community/tool`.

## The official registry

[`registry/official/`](../../registry/official) is embedded in the `ferro` binary:
a fresh FERRO knows these packages without a network. Every formula there is checked
by the tests, has a binary for the four platforms, and the CI installs and runs each
of them on each platform. The other registries are refreshed with `ferro update`.
