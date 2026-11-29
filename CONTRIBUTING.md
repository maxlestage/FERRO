# Contributing

FERRO is in development; ideas, bug reports and packages are welcome through
[issues](https://github.com/maxlestage/FERRO/issues).

Before proposing a change:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check      # the dependencies, if cargo-deny is installed
```

How the code is organized, the rules it follows and how to add a package to the
official registry: [docs/development](docs/development/README.md). Every push is
tested on macOS and Linux; a green branch is merged into `master` automatically.

FERRO is proprietary software, all rights reserved (see [LICENSE](LICENSE)): a
contribution is discussed in an issue first, and accepted only with the written
agreement of the owner, to whom its rights are transferred.
