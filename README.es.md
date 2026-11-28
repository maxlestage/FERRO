<div align="center">

# FERRO

**El gestor de paquetes nativo de Rust.**

Rápido. Fiable. Seguro. Nativo.

[English](README.md) · [Français](README.fr.md) · **Español**

[Sitio (Heroku)](https://ferro-c71e6a3f34d3.herokuapp.com/es/) · [Sitio (GitHub Pages)](https://maxlestage.github.io/FERRO/es/)

</div>

---

FERRO es un gestor de paquetes moderno para macOS y Linux, escrito íntegramente en Rust:
instala, actualiza y gestiona tus herramientas, aplicaciones, bibliotecas y servicios
directamente desde la terminal.

```sh
ferro install git ripgrep fd
```

> FERRO está en desarrollo. Este repositorio contiene, por ahora, su sitio de presentación.

## El sitio

El sitio en [`site/`](site) presenta el proyecto. Está escrito **solo en Rust**, con el
framework [Paquets](https://github.com/maxlestage/Paquets):

| Parte | Dónde |
|---|---|
| Servidor, rutas, exportación estática, imágenes dibujadas a partir del logo | `site/src/server/` |
| Páginas (inicio, aviso legal, página no encontrada) | `site/src/views/` |
| Hoja de estilos, mobile first | `site/src/style/` |
| Islas (terminales animadas, explorador de comandos, menú) | `site/src/islands.rs` |
| Animaciones en WebAssembly (canvas 2D, movimiento al desplazar) | `site/src/client/` |
| Textos en inglés, francés y español | `site/src/i18n.rs` |

- **Mobile first**, y nunca más ancho que la pantalla.
- **Tres idiomas**: `/en/`, `/fr/`, `/es/` (`/` sigue al navegador).
- **Instalable (PWA)** y legible sin conexión; los iconos los dibuja el propio sitio.
- **Sin cookies, sin rastreadores, nada se carga desde otro sitio.**

## Ejecutarlo

```sh
cd site
# 1. El bundle del navegador (islas y animaciones) → pkg/
cargo build --lib --target wasm32-unknown-unknown --profile wasm-release
wasm-bindgen --target web --no-typescript --out-dir pkg \
  target/wasm32-unknown-unknown/wasm-release/ferro_site.wasm
# 2. El servidor, en http://localhost:3000
cargo run --release
# Todo el sitio como archivos estáticos
BASE_PATH=/FERRO cargo run --release -- export dist
```

`wasm-bindgen-cli` debe ser la versión de `wasm-bindgen` de `site/Cargo.toml`.
Comprobaciones: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`.

## Despliegues (todo se hace desde un teléfono)

Cada push lo prueba [`ci.yml`](.github/workflows/ci.yml); una rama en verde se **fusiona
automáticamente en `master`** (salvo las ramas llamadas `wip/...`) y después se despliega.

| Dónde | Cómo | Ajuste, una sola vez |
|---|---|---|
| **GitHub Pages** | [`pages.yml`](.github/workflows/pages.yml) exporta el sitio a archivos estáticos y los publica | *Settings → Pages → Source: GitHub Actions* |
| **Heroku** | [`heroku.yml`](.github/workflows/heroku.yml) envía `master` a Heroku, que lo construye con el buildpack [emk/rust](https://elements.heroku.com/buildpacks/emk/heroku-buildpack-rust) ([`RustConfig`](RustConfig), [`heroku-build.sh`](heroku-build.sh), [`Procfile`](Procfile)) | *Settings → Secrets and variables → Actions*: secreto `HEROKU_API_KEY` (Heroku → *Account settings* → *API Key*) |

Ambos pueden lanzarse también a mano: *Actions → el workflow → Run workflow*.

## Autor

Diseñado y desarrollado por Maxime Nathan Lestage. FERRO es un proyecto independiente, sin
relación con Homebrew.
