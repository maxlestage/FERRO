# Commands

FERRO 0.1 is the *Core Installer*: it installs, verifies, records and removes
precompiled binaries.

```sh
ferro install ripgrep fd      # install packages
ferro uninstall fd            # remove one
ferro list                    # what is installed
ferro info jq                 # what is known about a package
ferro history                 # what was done
ferro doctor                  # is the installation healthy?
ferro config list             # the settings
ferro version
```

Options accepted by every command:

| Option | Effect |
|---|---|
| `--json` | Print the result as JSON (errors too, on standard error) |
| `-q`, `--quiet` | Only the result and the errors |
| `-v`, `--verbose` | What FERRO does, step by step |

Exit codes: `0` success, `1` failure, `2` wrong usage.

## `ferro install <package>...`

A package is a name (`ripgrep`), a name and a version (`node@22` is any 22.x.y,
`python@3.13` any 3.13.x), a name in a registry (`community/git`), or the path of a
formula file (`./tool.toml`).

| Option | Effect |
|---|---|
| `--dry-run` | Show what would be installed, change nothing |
| `--force` | Install again what is installed; replace files FERRO does not know in `bin/` |
| `--no-dependencies` | Install without the dependencies; the missing ones are reported, never silent |

The dependencies of a package are installed first, each once. Everything is decided
before anything is downloaded: an unknown package, a platform without a binary or a
circle of dependencies stops the command before any change.

Each package is then installed as one transaction: downloaded (or taken from the
cache), verified against the SHA-256 of its formula, extracted into a staging
directory, checked, moved into place and linked into `~/.ferro/bin`. If a step
fails, what was done is undone and the previous version, if any, is put back.

## `ferro uninstall <package>...`

Removes the links, the files and the record of a package. A package that others need
is kept, unless `--force`. A file you put in `bin/` under the name of a command is
yours: FERRO leaves it.

## `ferro list`

One name per line. `--versions` adds the versions, `--dependencies` what each package
needs and which ones were installed as dependencies.

## `ferro info <package>`

The description, license, registry, platforms, dependencies, commands, the artifact
for this machine with its SHA-256, and whether it is installed.

## `ferro history`

The last operations, most recent first (`--limit <n>`, 20 by default): installation
or removal, package, version, date, and how it ended (`done`, `failed` with the
reason, `interrupted`).

## `ferro doctor`

Checks the system, the directories, the configuration, the database, the `PATH`, the
registries, the installed packages (files present, commands leading to them), the
interrupted operations and the cache. Exits with `1` when something is broken;
warnings (such as `bin/` missing from the `PATH`) do not fail it.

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
| `download.timeout_secs` | `60` | Seconds without data before a download is given up |
| `download.retries` | `3` | How many times a failed download is tried again |
| `cache.enabled` | `true` | Keep verified artifacts to install them again without downloading |
| `ui.color` | `auto` | Colors in the terminal: `auto`, `always` or `never` (`NO_COLOR` is honored) |

## Environment

| Variable | Effect |
|---|---|
| `FERRO_HOME` | The directory FERRO uses, instead of `~/.ferro` |
| `NO_COLOR` | No colors |
| `HTTPS_PROXY` | The proxy for downloads |

## Not in 0.1 yet

`update`, `upgrade`, `search`, `outdated`, `cleanup`, `autoremove`, `cache`, `pin`,
`tap`, `formula`, `build`, `services`, `bundle`, `rollback`, `ui` and `completions`
belong to the next phases: see the [roadmap](../development/README.md#roadmap).
