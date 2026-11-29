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

The license of the project is not chosen yet (MIT or Apache-2.0 are considered):
until it is, contributions are discussed in an issue first.
