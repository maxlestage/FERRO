<div align="center">

# FERRO

**El gestor de paquetes nativo de Rust.**

Forja tu entorno. Rápido. Fiable. Seguro. Nativo.

[English](README.md) · [Français](README.fr.md) · **Español**

[Sitio](https://maxlestage.github.io/FERRO/es/) · [Demo interactiva](https://maxlestage.github.io/FERRO/es/demo/) · [Documentación](docs/README.md) (en inglés)

</div>

---

FERRO es un gestor de paquetes para macOS y Linux, escrito íntegramente en Rust. Su
propio motor, su propio formato de fórmulas, un instalador transaccional: no es una
capa sobre otra herramienta.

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

> **Estado: 0.106.** FERRO instala, verifica, registra, actualiza, elimina y deshace
> paquetes, precompilados o compilados desde el código fuente (Cargo, Make, CMake,
> Meson) de forma aislada, desde su registro oficial y desde los registros que
> añadas, firmados con Ed25519 o no, verifica las atestaciones de compilación donde
> los proyectos las publican, y audita lo que instaló. También instala los paquetes de
> Homebrew y puede [tomar el relevo](docs/homebrew/README.md) de un Homebrew ya presente. Toda la especificación
> está realizada; su catálogo oficial tiene 132 paquetes, mantenidos al día por la CI, y prepara varios paquetes a la vez
> ([medido](docs/development/README.md#measurements); ver la
> [hoja de ruta](docs/development/README.md#roadmap-from-015)).

## Lo que hace FERRO

| | |
|---|---|
| **Instala y elimina** | `install`, `uninstall`, `list`, `info`, con las dependencias instaladas primero y los paquetes descargados y extraídos varios a la vez (`download.parallel`) |
| **Compila desde el código fuente** | Cargo, Make, CMake, Meson o un comando, en paralelo, siempre aislado (bubblewrap, sandbox-exec: sin red, sin escrituras fuera, solo lee el sistema y las cadenas de herramientas: nada de la carpeta personal ni del resto de la máquina); comandos mostrados y aceptados antes (`--yes`); `reproduce` compila un paquete dos veces, compara los resultados archivo por archivo, y luego con el instalado |
| **Toma el relevo de Homebrew** | `ferro install wget` instala cualquier paquete compilado de Homebrew con todo lo que necesita, sin Homebrew ni Ruby: catálogo firmado y verificado, huellas comprobadas; `ferro brew install --cask zed`, sus aplicaciones y fuentes. En una máquina que ya tiene Homebrew, FERRO toma sus paquetes donde están, sin reinstalar nada; `ferro brew retire` aparta Homebrew (`brew` llama entonces a FERRO) y `ferro brew restore` lo devuelve; se leen los `Brewfile` ([en detalle](docs/homebrew/README.md)) |
| **Resuelve** | Requisitos de versión (`openssl >= 3`), paquetes instalados y fijados respetados, conflictos explicados |
| **Reproduce** | `bundle export` escribe el entorno en `Ferrofile.toml`; `bundle import`, `diff` y `sync` lo reproducen idéntico en otra parte |
| **Sigue el directorio** | `ferro use go@1.26` elige la versión de un paquete para un directorio (escrita en su `ferro.toml`) y la instala si hace falta; con el hook del shell (`ferro activate`, una línea), los comandos siguen al cambiar de directorio, sin nada entre el shell y el comando; `ferro exec` ejecuta un comando con esas versiones, en cualquier parte |
| **Cambia** | `profile save` y `profile use`: entornos guardados con un nombre, o el `Ferrofile.toml` de un proyecto, activados en un comando; varias versiones de un paquete a la vez (`install --side-by-side`, `switch`) |
| **Mantiene al día** | `search`, `outdated`, `upgrade`, y `pin` para fijar una versión; `outdated` nombra también lo que va a desaparecer en Homebrew (declarado obsoleto, desactivado o ya no publicado), por qué, hasta cuándo y qué lo reemplaza, y `search`, `info` e `install` lo dicen antes de instalarlo ([en detalle](docs/commands/README.md#when-a-package-is-on-its-way-out)); [`list --released`](docs/commands/README.md#ferro-list) ordena lo instalado por su día de publicación |
| **Se abre** | `tap` añade registros (Git, archivo o carpeta), `update` los actualiza, y también el catálogo oficial, firmado por la CI |
| **Pone orden** | `autoremove` para las dependencias sin usar, `cleanup` y `cache` para los archivos; una caché de tamaño limitado (`cache.max_size_mb`) que guarda lo que reinstalar y deshacer necesitan |
| **Verifica** | Solo HTTPS, SHA-256 de cada artefacto, comprobado de nuevo al salir de la caché |
| **Audita** | `audit` compara cada archivo instalado con su SHA-256 registrado e indica de dónde viene cada paquete; `audit --vulnerabilities` lista las vulnerabilidades conocidas de lo instalado, incluidos los paquetes de Homebrew; `sbom` escribe lo instalado en SPDX o CycloneDX, para un cliente, un auditor o un escáner |
| **Vigila** | `watch` avisa en el momento de un archivo instalado modificado, desaparecido o añadido, de un comando que lleva a otro sitio (`--quarantine` actúa en el acto); `conflict` encuentra y explica los conflictos entre comandos, dependencias, versiones fijadas y registros, también antes de una instalación |
| **Explica su entorno** | `env` muestra las variables que FERRO da a una shell y por qué, las escribe para sh, fish, un archivo `.env` o en JSON, y las compara con la shell u otro directorio |
| **Funciona sin conexión** | `bundle pack` escribe un bundle portable (fórmulas, artefactos, atestaciones); `bundle import` lo instala sin red |
| **Autentica** | Registros firmados con Ed25519 (`tap sign`, `tap add --key`): modificaciones, retrocesos y firmas caducadas rechazados; varias claves y un umbral, claves delegadas (también con varias claves, delegando más allá), rotación de claves anunciada por el registro; procedencia del código fuente comparada con el repositorio declarado; políticas de confianza por registro (`tap policy`: compilaciones, hosts) |
| **Extrae con seguridad** | Ninguna ruta sale del paquete: `..`, rutas absolutas, enlaces hostiles y archivos especiales se rechazan |
| **Es transaccional** | Staging, validación y después activación; un fallo lo deshace todo y repone la versión anterior |
| **Recuerda y deshace** | Estado local en SQLite, historial de operaciones (`history`), y `rollback` para deshacer cualquiera |
| **Diagnostica** | `doctor` comprueba FERRO y su entorno: conflictos y duplicados del `PATH`, archivos desconocidos, dependencias que faltan, binarios de otra máquina, permisos, restos, disco; `doctor --fix` aplica las correcciones que propone, tras confirmar |
| **Aísla y gobierna** | `profile create` y `profile switch` dan entornos separados, cada uno con sus paquetes, ajustes, registros y servicios; `policy apply` escribe las reglas de un entorno o de un equipo (registros, paquetes, versiones, atestaciones, plataformas, compilaciones, servicios), comprobadas antes de cada operación; las de `/etc/ferro/policy.toml` valen para toda la máquina, y `policy follow` toma las que lleva un registro firmado |
| **Demuestra** | `verify` dice, para cada paquete, lo que se esperaba y lo que se encontró: cada archivo frente a su SHA-256, comandos, dependencias, confianza, y con `--deep` el registro y la atestación verificados de nuevo; `quarantine` impide que un paquete modificado se ejecute hasta que se examine |
| **Recupera** | `snapshot` anota todo el entorno (paquetes, también los de Homebrew y sus aplicaciones, registros, fijaciones, servicios activos, máquina) y `snapshot restore` lo restablece, aquí o en otra máquina; `rollback <paquete>` y `rollback --all` deshacen un paquete o un comando entero; `clean` cuenta lo que puede irse antes de que nada se vaya |
| **Explica** | `why` dice por qué está instalado un paquete, qué lo necesita y qué rompería quitarlo (`--tree`, `--reverse`); `graph` dibuja todo lo instalado, lo exporta (Graphviz, Mermaid, JSON) y dice qué cambia una actualización para los demás; `--explain` describe una instalación, una actualización o una eliminación paso a paso, con la razón de cada paso, antes de hacer nada |
| **Sin root** | Todo vive en `~/.ferro` |
| **Habla JSON** | `--json` en cada comando; `completions` para bash, zsh, fish, elvish y PowerShell |
| **Tiene una interfaz** | `ui`: actualizaciones, paquetes instalados, búsqueda y servicios, los de FERRO y los de Homebrew, en la terminal; `desktop`: lo mismo en una ventana, FERRO Desktop, firmada por la CI, para Apple Silicon y Linux; lo que va a cambiar se muestra antes |
| **Ejecuta servicios** | `services start`, `stop`, `list`: paquetes en segundo plano, mediante systemd (Linux) o launchd (macOS), para el usuario |
| **Ayuda a escribir fórmulas** | `formula new`, `formula digest`; `formula check --run` dice si un registro se puede publicar: archivos, SHA-256, comandos y procesador comprobados para las cuatro plataformas, comandos de prueba ejecutados aislados; `formula bump` actualiza una carpeta entera y, con `--health`, pregunta a cada proyecto su última versión, y si está archivado o ya no se encuentra; `tap withdraw` retira una versión defectuosa o peligrosa, y dice a quienes la tienen qué comando ejecutar |

Plataformas: macOS (Apple Silicon e Intel) y Linux (x86_64 y ARM64).

## Instalar FERRO

Sin Rust, sin Cargo, sin root (después la [guía de uso](https://maxlestage.github.io/FERRO/es/guide/); paso a paso, con los binarios a mano: la
[página Instalar](https://maxlestage.github.io/FERRO/es/install/)):

```sh
curl -fsSL https://maxlestage.github.io/FERRO/install.sh | sh
echo 'export PATH="$HOME/.ferro/bin:$PATH"' >> ~/.profile   # ferro, y los comandos que instala
ferro doctor
```

El [script](scripts/install.sh) descarga el binario construido para tu máquina
(estático en Linux: cualquier distribución), comprueba su SHA-256 y lo pone en
`~/.ferro/bin`. Después,
`ferro self update` actualiza FERRO, tras comprobar que la CI de FERRO firmó el nuevo
binario (Sigstore). Los binarios son los que la CI
construyó y probó en las cuatro plataformas. Si GitHub Pages no responde,
el script recurre a un espejo en Cloudflare R2, donde también está:
`curl -fsSL https://pub-0c43905aeb2a4cc093abb9c25e9df233.r2.dev/install.sh | sh`. Desde el código fuente, con Rust:
`cargo install --git https://github.com/maxlestage/FERRO ferro-cli --locked`.

## Usarlo

```sh
ferro install ripgrep            # un paquete del registro oficial
ferro install ./herramienta.toml # o tu propia fórmula
ferro install jq --dry-run       # lo que ocurriría
ferro search grep
ferro outdated && ferro upgrade
ferro pin ripgrep
ferro use go@1.26                # este directorio usa go 1.26 (ferro.toml)
eval "$(ferro activate zsh)"     # una vez, en ~/.zshrc: los comandos siguen al directorio
ferro tap add comunidad https://example.org/ferro-registry.git && ferro update
ferro list --versions
ferro info ripgrep
ferro uninstall ripgrep
ferro install wget               # un paquete de Homebrew
ferro brew status                # el Homebrew de esta máquina, y cómo tomar el relevo
ferro history
ferro rollback                   # deshacer la última operación
ferro doctor
ferro config set download.retries 5
```

Todos los comandos y opciones: [docs/commands](docs/commands/README.md). Escribir una
fórmula: [docs/formulas](docs/formulas/README.md).

## El repositorio

| Carpeta | Contenido |
|---|---|
| [`crates/`](crates) | El gestor de paquetes: 24 crates, una por responsabilidad ([arquitectura](docs/architecture/README.md)) |
| [`registry/official/`](registry/official) | Las fórmulas oficiales, incluidas en el binario y publicadas entre dos versiones |
| [`docs/`](docs/README.md) | Comandos, fórmulas, arquitectura, seguridad, desarrollo |
| [`site/`](site) | El sitio, escrito solo en Rust con [Paquets](https://github.com/maxlestage/Paquets), y su demo interactiva ([egui](https://github.com/emilk/egui)) |

```sh
cargo test --workspace           # el gestor de paquetes
cd site && ./bundle.sh && cargo run --release    # el sitio, en http://localhost:3000
```

## Automatización (todo se hace desde un teléfono)

Cada push lo prueba [`ci.yml`](.github/workflows/ci.yml): el gestor de paquetes en las
cuatro plataformas, donde los paquetes oficiales se instalan y se ejecutan de verdad,
y el sitio. Cuando todo está en verde, `dev` (y solo `dev`) se **fusiona
automáticamente en `master`** y después se despliega el sitio.

| Dónde | Cómo | Ajuste, una sola vez |
|---|---|---|
| **GitHub Pages** (primero) | [`pages.yml`](.github/workflows/pages.yml) exporta el sitio a archivos estáticos y los publica con el script de instalación y los binarios (`/install.sh`, `/dl`), tras cada fusión en `master` | ninguno |
| **Cloudflare R2** (espejo) | [`pages.yml`](.github/workflows/pages.yml) copia el script de instalación y los binarios en un bucket R2 servido en `https://pub-0c43905aeb2a4cc093abb9c25e9df233.r2.dev` con [`scripts/mirror-r2.sh`](scripts/mirror-r2.sh) | secretos `CLOUDFLARE_API_TOKEN`, `CLOUDFLARE_ACCOUNT_ID` |
| **Nuage DB** (descargas) | no en GitHub Pages, cuyos archivos son estáticos: ejecutado como servidor, el sitio cuenta cada archivo de FERRO que sirve (archivo, script de instalación o `self update`, hora; ninguna dirección) en la aplicación `ferro` de un servidor Nuage DB; `/api/downloads` da los totales | variables de entorno del servidor `NUAGE_URL`, `NUAGE_TOKEN` |
| **Binarios** | [`ci.yml`](.github/workflows/ci.yml) construye `ferro` en las cuatro plataformas (estático en Linux), lo prueba instalando los paquetes oficiales y lo empaqueta con su SHA-256; los despliegues publican esos mismos archivos. Ninguna etiqueta, ninguna release numerada | ninguno |

## Licencia

FERRO es **software propietario**: © 2026 Maxime Nathan Lestage, todos los derechos
reservados. No se concede ningún derecho de uso, copia, modificación o distribución
sin autorización escrita; ver [LICENSE](LICENSE).

## Seguridad

Lo que FERRO verifica hoy y lo que aún no: [docs/security](docs/security/README.md).
Para informar de una vulnerabilidad: [SECURITY.md](SECURITY.md).

## Autor

Diseñado y desarrollado por Maxime Nathan Lestage. FERRO es un proyecto independiente,
sin relación con Homebrew.
