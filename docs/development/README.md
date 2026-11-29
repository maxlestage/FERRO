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

The tests need no network: packages are made up, built in memory and served by a
local HTTP server (`ferro-testkit`), malicious archives included.

The CI runs the tests on the four supported platforms (macOS Apple Silicon and
Intel, Linux x86_64 and ARM64), then installs and runs the official packages with
the freshly built binary, and audits the dependencies with cargo-deny
(`deny.toml`, `site/deny.toml`). The website (`site/`) is a separate Cargo workspace.

## Rules

- One crate per responsibility; no circular dependencies; the engine does not know
  the command line.
- `unsafe` is forbidden. Clippy warnings fail the build.
- A dependency is added with its reason, next to it in `Cargo.toml`.
- Nothing is installed in place: every change goes through a transaction that can be
  undone.
- An error says what happened and, when FERRO knows, what to do.

## Adding a package to the official registry

Write `registry/official/formulas/<name>/<name>.toml` (see
[Formulas](../formulas/README.md)), with a binary for each of the four platforms and
digests you computed from the published files, compared with the digests the
publisher gives when there are some. The tests check the formula; the CI installs it
on every platform.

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
