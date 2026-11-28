<div align="center">

# FERRO

**The Rust-native package manager.**

Fast. Reliable. Secure. Native.

**English** · [Français](README.fr.md) · [Español](README.es.md)

[Website (Heroku)](https://ferro-c71e6a3f34d3.herokuapp.com/) · [Website (GitHub Pages)](https://maxlestage.github.io/FERRO/)

</div>

---

FERRO is a modern package manager for macOS and Linux, written entirely in Rust: install,
update and manage tools, applications, libraries and services straight from the terminal.

```sh
ferro install git ripgrep fd
```

> FERRO is in development. This repository holds, for now, its presentation website.

## The website

The site in [`site/`](site) presents the project. It is written **in Rust only**, with the
[Paquets](https://github.com/maxlestage/Paquets) framework:

| Part | Where |
|---|---|
| Server, routes, static export, images drawn from the logo | `site/src/server/` |
| Pages (home, legal notice, not found) | `site/src/views/` |
| Stylesheet, mobile first | `site/src/style/` |
| Islands (typed terminals, commands explorer, menu) | `site/src/islands.rs` |
| Animations in WebAssembly (2D canvas, scroll motion) | `site/src/client/` |
| Interactive demo, drawn with [egui](https://github.com/emilk/egui) | `site/playground/` |
| Texts in English, French and Spanish | `site/src/i18n.rs` |

- **Mobile first**, and never wider than the screen.
- **Three languages**: `/en/`, `/fr/`, `/es/` (`/` follows the browser).
- **Interactive demo** (`/en/demo/`): a simulated FERRO with a graphical interface, drawn with egui in WebAssembly; every action shows its `ferro` command.
- **Installable (PWA)** and readable offline; the icons are drawn by the site itself.
- **No cookies, no tracker, nothing loaded from another site.**

## Run it

```sh
cd site
# 1. The browser bundles: pkg/ (islands and animations) and play/ (the demo)
./bundle.sh
# 2. The server, on http://localhost:3000
cargo run --release
# The whole site as static files
BASE_PATH=/FERRO cargo run --release -- export dist
```

`bundle.sh` uses the `wasm-bindgen` of `site/Cargo.lock` (it downloads it if needed).
Checks: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
`cargo test --workspace`.

## Deployments (everything works from a phone)

Every push is tested by [`ci.yml`](.github/workflows/ci.yml); a green branch is **merged
into `master` automatically** (except branches named `wip/...`), then deployed.

| Where | How | Setup, once |
|---|---|---|
| **GitHub Pages** | [`pages.yml`](.github/workflows/pages.yml) exports the site to static files and publishes them | *Settings → Pages → Source: GitHub Actions* |
| **Heroku** | [`heroku.yml`](.github/workflows/heroku.yml) sends `master` to Heroku, which builds it with the [emk/rust](https://elements.heroku.com/buildpacks/emk/heroku-buildpack-rust) buildpack ([`RustConfig`](RustConfig), [`heroku-build.sh`](heroku-build.sh), [`Procfile`](Procfile)) | *Settings → Secrets and variables → Actions*: secret `HEROKU_API_KEY` (Heroku → *Account settings* → *API Key*) |

Both can also be started by hand: *Actions → the workflow → Run workflow*.

## Author

Designed and developed by Maxime Nathan Lestage. FERRO is an independent project, not
affiliated with Homebrew.
