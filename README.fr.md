<div align="center">

# FERRO

**Le gestionnaire de paquets natif Rust.**

Rapide. Fiable. Sécurisé. Natif.

[English](README.md) · **Français** · [Español](README.es.md)

[Site (Heroku)](https://ferro-c71e6a3f34d3.herokuapp.com/fr/) · [Site (GitHub Pages)](https://maxlestage.github.io/FERRO/fr/)

</div>

---

FERRO est un gestionnaire de paquets moderne pour macOS et Linux, entièrement écrit en
Rust : installez, mettez à jour et gérez vos outils, applications, bibliothèques et
services directement depuis le terminal.

```sh
ferro install git ripgrep fd
```

> FERRO est en cours de développement. Ce dépôt contient, pour l'instant, son site de présentation.

## Le site

Le site dans [`site/`](site) présente le projet. Il est écrit **uniquement en Rust**, avec le
framework [Paquets](https://github.com/maxlestage/Paquets) :

| Partie | Où |
|---|---|
| Serveur, routes, export statique, images dessinées à partir du logo | `site/src/server/` |
| Pages (accueil, mentions légales, page introuvable) | `site/src/views/` |
| Feuille de styles, mobile first | `site/src/style/` |
| Îlots (terminaux animés, explorateur de commandes, menu) | `site/src/islands.rs` |
| Animations en WebAssembly (canvas 2D, mouvement au défilement) | `site/src/client/` |
| Textes en anglais, français et espagnol | `site/src/i18n.rs` |

- **Mobile first**, et jamais plus large que l'écran.
- **Trois langues** : `/en/`, `/fr/`, `/es/` (`/` suit le navigateur).
- **Installable (PWA)** et lisible hors ligne ; les icônes sont dessinées par le site lui-même.
- **Aucun cookie, aucun traceur, rien n'est chargé depuis un autre site.**

## Le lancer

```sh
cd site
# 1. Le bundle du navigateur (îlots et animations) → pkg/
cargo build --lib --target wasm32-unknown-unknown --profile wasm-release
wasm-bindgen --target web --no-typescript --out-dir pkg \
  target/wasm32-unknown-unknown/wasm-release/ferro_site.wasm
# 2. Le serveur, sur http://localhost:3000
cargo run --release
# Tout le site en fichiers statiques
BASE_PATH=/FERRO cargo run --release -- export dist
```

`wasm-bindgen-cli` doit être la version de `wasm-bindgen` de `site/Cargo.toml`.
Vérifications : `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`.

## Déploiements (tout se fait depuis un téléphone)

Chaque push est testé par [`ci.yml`](.github/workflows/ci.yml) ; une branche verte est
**fusionnée automatiquement dans `master`** (sauf les branches nommées `wip/...`), puis déployée.

| Où | Comment | Réglage, une seule fois |
|---|---|---|
| **GitHub Pages** | [`pages.yml`](.github/workflows/pages.yml) exporte le site en fichiers statiques et les publie | *Settings → Pages → Source : GitHub Actions* |
| **Heroku** | [`heroku.yml`](.github/workflows/heroku.yml) envoie `master` à Heroku, qui le construit avec le buildpack [emk/rust](https://elements.heroku.com/buildpacks/emk/heroku-buildpack-rust) ([`RustConfig`](RustConfig), [`heroku-build.sh`](heroku-build.sh), [`Procfile`](Procfile)) | *Settings → Secrets and variables → Actions* : secret `HEROKU_API_KEY` (Heroku → *Account settings* → *API Key*) |

Les deux se lancent aussi à la main : *Actions → le workflow → Run workflow*.

## Auteur

Conçu et développé par Maxime Nathan Lestage. FERRO est un projet indépendant, sans lien
avec Homebrew.
