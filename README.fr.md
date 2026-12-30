<div align="center">

# FERRO

**Le gestionnaire de paquets natif Rust.**

Forgez votre environnement. Rapide. Fiable. Sécurisé. Natif.

[English](README.md) · **Français** · [Español](README.es.md)

[Site](https://maxlestage.github.io/FERRO/fr/) · [Démo interactive](https://maxlestage.github.io/FERRO/fr/demo/) · [Documentation](docs/README.md) (en anglais)

</div>

---

FERRO est un gestionnaire de paquets pour macOS et Linux, entièrement écrit en Rust.
Son propre moteur, son propre format de formules, un installateur transactionnel :
pas une surcouche à un autre outil.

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

> **État : 0.121.** FERRO installe, vérifie, enregistre, met à niveau, supprime et
> annule des paquets, précompilés ou compilés depuis les sources (Cargo, Make,
> CMake, Meson) de façon isolée, depuis son registre officiel et depuis les registres
> que vous ajoutez, signés en Ed25519 ou non, vérifie les attestations de
> compilation là où les projets les publient, et audite ce qu'il a installé. Il installe
> aussi les paquets de Homebrew et peut
> [prendre la suite](docs/homebrew/README.md) d'un Homebrew déjà là. Tout le
> cahier des charges est réalisé ; son catalogue officiel compte 132 paquets, tenus à jour par la CI, et il
> prépare plusieurs paquets à la fois ([mesuré](docs/development/README.md#measurements) ;
> voir la [feuille de route](docs/development/README.md#roadmap-from-015)).

## Ce que fait FERRO

| | |
|---|---|
| **Installe et supprime** | `install`, `uninstall`, `list`, `info`, les dépendances étant installées d'abord et les paquets téléchargés et extraits plusieurs à la fois (`download.parallel`) |
| **Compile depuis les sources** | Cargo, Make, CMake, Meson ou une commande, en parallèle, toujours isolé (bubblewrap, sandbox-exec : ni réseau, ni écriture ailleurs, lecture du système et des chaînes d'outils seulement : rien du dossier personnel ni du reste de la machine) ; commandes affichées et acceptées d'abord (`--yes`) ; `reproduce` compile un paquet deux fois, compare les résultats fichier par fichier, puis avec celui qui est installé |
| **Prend la suite de Homebrew** | `ferro install wget` installe n'importe quel paquet compilé de Homebrew avec tout ce qu'il lui faut, sans Homebrew ni Ruby : catalogue signé et vérifié, empreintes contrôlées ; `ferro brew install --cask zed`, ses applications et ses polices. Sur une machine qui a déjà Homebrew, FERRO reprend ses paquets là où ils sont, sans rien réinstaller ; `ferro brew retire` met Homebrew de côté (`brew` appelle alors FERRO) et `ferro brew restore` le remet ; les `Brewfile` sont lus ([en détail](docs/homebrew/README.md)) |
| **Résout** | Contraintes de version (`openssl >= 3`), paquets installés et épinglés respectés, conflits expliqués |
| **Reproduit** | `bundle export` écrit l'environnement dans `Ferrofile.toml` ; `bundle import`, `diff` et `sync` le reproduisent à l'identique ailleurs |
| **Suit le dossier** | `ferro use go@1.26` choisit la version d'un paquet pour un dossier (écrite dans son `ferro.toml`) et l'installe au besoin ; avec le hook du shell (`ferro activate`, une ligne), les commandes suivent quand on change de dossier, sans rien entre le shell et la commande ; `ferro exec` lance une commande avec ces versions, partout |
| **Bascule** | `profile save` et `profile use` : des environnements enregistrés sous un nom, ou le `Ferrofile.toml` d'un projet, rendus courants en une commande ; plusieurs versions d'un paquet côte à côte (`install --side-by-side`, `switch`) |
| **Tient à jour** | `search`, `outdated`, `upgrade`, et `pin` pour bloquer une version ; `outdated` nomme aussi ce qui est sur le départ dans Homebrew (déprécié, désactivé ou plus publié), pourquoi, jusqu'à quand et ce qui le remplace, et `search`, `info` et `install` le disent avant de l'installer ([en détail](docs/commands/README.md#when-a-package-is-on-its-way-out)) ; [`list --released`](docs/commands/README.md#ferro-list) range ce qui est installé selon son jour de publication |
| **S'ouvre** | `tap` ajoute des registres (Git, archive ou dossier), `update` les actualise, et le catalogue officiel aussi, signé par la CI |
| **Fait le ménage** | `autoremove` pour les dépendances inutiles, `cleanup` et `cache` pour les fichiers ; un cache de taille bornée (`cache.max_size_mb`) qui garde ce que réinstaller et annuler demandent |
| **Vérifie** | HTTPS uniquement, SHA-256 de chaque artefact, recontrôlé à la sortie du cache |
| **Audite** | `audit` compare chaque fichier installé à son SHA-256 enregistré et dit d'où vient chaque paquet ; `audit --vulnerabilities` liste les vulnérabilités connues de ce qui est installé, paquets de Homebrew compris ; `sbom` écrit ce qui est installé en SPDX ou CycloneDX, pour un client, un auditeur ou un scanner |
| **Surveille** | `watch` signale sur le moment un fichier installé modifié, disparu ou ajouté, une commande qui mène ailleurs (`--quarantine` agit aussitôt) ; `conflict` trouve et explique les conflits entre commandes, dépendances, épinglages et registres, aussi avant une installation |
| **Explique son environnement** | `env` montre les variables que FERRO donne à un shell et pourquoi, les écrit pour sh, fish, un fichier `.env` ou en JSON, et les compare avec le shell ou un autre dossier |
| **Marche hors ligne** | `bundle pack` écrit un bundle portable (formules, artefacts, attestations) ; `bundle import` l'installe sans réseau |
| **Authentifie** | Registres signés en Ed25519 (`tap sign`, `tap add --key`) : modifications, retours en arrière et signatures expirées refusés ; plusieurs clés et un seuil, clés déléguées (elles-mêmes à plusieurs clés, déléguant plus loin), rotation des clés annoncée par le registre ; provenance des sources comparée au dépôt déclaré ; politiques de confiance par registre (`tap policy` : compilations, hôtes) |
| **Extrait en sécurité** | Aucun chemin ne sort du paquet : `..`, chemins absolus, liens hostiles et fichiers spéciaux sont refusés |
| **Est transactionnel** | Staging, validation, puis activation ; un échec annule tout et remet la version précédente |
| **Se souvient et annule** | État local dans SQLite, historique des opérations (`history`), et `rollback` pour annuler n'importe laquelle |
| **Diagnostique** | `doctor` contrôle FERRO et son environnement : conflits et doublons du `PATH`, fichiers inconnus, dépendances manquantes, binaires d'une autre machine, permissions, restes, disque ; `doctor --fix` applique les corrections qu'il propose, après confirmation |
| **Isole et encadre** | `profile create` et `profile switch` donnent des environnements séparés, chacun avec ses paquets, réglages, registres et services ; `policy apply` écrit les règles d'un environnement ou d'une équipe (registres, paquets, versions, attestations, plateformes, compilations, services), vérifiées avant chaque opération ; celles de `/etc/ferro/policy.toml` valent pour toute la machine, et `policy follow` prend celles que porte un registre signé |
| **Prouve** | `verify` dit, pour chaque paquet, ce qui était attendu et ce qui a été trouvé : chaque fichier face à son SHA-256, commandes, dépendances, confiance, et avec `--deep` le registre et l'attestation revérifiés ; `quarantine` empêche un paquet modifié de s'exécuter jusqu'à ce qu'on l'examine |
| **Récupère** | `snapshot` note tout l'environnement (paquets, aussi ceux de Homebrew et ses applications, registres, épinglages, services actifs, machine) et `snapshot restore` le rétablit, ici ou sur une autre machine ; `rollback <paquet>` et `rollback --all` annulent un paquet ou une commande entière ; `clean` compte ce qui peut partir avant que rien ne parte |
| **Explique** | `why` dit pourquoi un paquet est installé, ce qui en a besoin et ce que sa suppression casserait (`--tree`, `--reverse`) ; `graph` dessine tout ce qui est installé, l'exporte (Graphviz, Mermaid, JSON) et dit ce qu'une mise à niveau change pour les autres ; `--explain` décrit une installation, une mise à niveau ou une suppression étape par étape, avec la raison de chacune, avant que rien ne soit fait |
| **Sans root** | Tout vit dans `~/.ferro` |
| **Parle JSON** | `--json` sur chaque commande ; `completions` pour bash, zsh, fish, elvish et PowerShell |
| **A une interface** | `ui` : mises à jour, paquets installés, recherche et services, ceux de FERRO et de Homebrew, dans le terminal ; `desktop` : la même chose dans une fenêtre, FERRO Desktop, signée par la CI, pour Apple Silicon et Linux ; ce qui va changer est montré avant |
| **Lance des services** | `services start`, `stop`, `list` : des paquets en arrière-plan, via systemd (Linux) ou launchd (macOS), pour l'utilisateur |
| **Aide à écrire des formules** | `formula new`, `formula digest` ; `formula check --run` dit si un registre peut être publié : fichiers, SHA-256, commandes et processeur vérifiés pour les quatre plateformes, commandes de test lancées isolées ; `formula bump` met à jour tout un dossier et, avec `--health`, demande à chaque projet sa dernière version, et s'il est archivé ou introuvable ; `tap withdraw` retire une version cassée ou dangereuse, et dit à ceux qui l'ont quelle commande lancer |

Plateformes : macOS (Apple Silicon et Intel) et Linux (x86_64 et ARM64).

## Installer FERRO

Ni Rust, ni Cargo, ni root (ensuite le [guide d'utilisation](https://maxlestage.github.io/FERRO/fr/guide/) ; pas à pas, avec les binaires à la main : la
[page Installer](https://maxlestage.github.io/FERRO/fr/install/)) :

```sh
curl -fsSL https://maxlestage.github.io/FERRO/install.sh | sh
echo 'export PATH="$HOME/.ferro/bin:$PATH"' >> ~/.profile   # ferro, et les commandes qu'il installe
ferro doctor
```

Le [script](scripts/install.sh) télécharge le binaire construit pour votre machine
(statique sous Linux : toute distribution), vérifie son SHA-256 et le place dans
`~/.ferro/bin`. Ensuite,
`ferro self update` met FERRO à jour, après avoir vérifié que la CI de FERRO a signé le
nouveau binaire (Sigstore). Les binaires sont ceux que la CI a
construits et testés sur les quatre plateformes. Si GitHub Pages ne répond
pas, le script se replie sur un miroir sur Cloudflare R2, où il se trouve aussi :
`curl -fsSL https://pub-0c43905aeb2a4cc093abb9c25e9df233.r2.dev/install.sh | sh`. Depuis les sources, avec Rust :
`cargo install --git https://github.com/maxlestage/FERRO ferro-cli --locked`.

## L'utiliser

```sh
ferro install ripgrep            # un paquet du registre officiel
ferro install ./outil.toml       # ou votre propre formule
ferro install jq --dry-run       # ce qui se passerait
ferro search grep
ferro outdated && ferro upgrade
ferro pin ripgrep
ferro use go@1.26                # ce dossier utilise go 1.26 (ferro.toml)
eval "$(ferro activate zsh)"     # une fois, dans ~/.zshrc : les commandes suivent le dossier
ferro tap add communaute https://example.org/ferro-registry.git && ferro update
ferro list --versions
ferro info ripgrep
ferro uninstall ripgrep
ferro install wget               # un paquet de Homebrew
ferro brew status                # le Homebrew de cette machine, et comment en prendre la suite
ferro history
ferro rollback                   # annuler la dernière opération
ferro doctor
ferro config set download.retries 5
```

Toutes les commandes et options : [docs/commands](docs/commands/README.md). Écrire une
formule : [docs/formulas](docs/formulas/README.md).

## Le dépôt

| Dossier | Contenu |
|---|---|
| [`crates/`](crates) | Le gestionnaire de paquets : 24 crates, une par responsabilité ([architecture](docs/architecture/README.md)) |
| [`registry/official/`](registry/official) | Les formules officielles, embarquées dans le binaire et publiées entre deux versions |
| [`docs/`](docs/README.md) | Commandes, formules, architecture, sécurité, développement |
| [`site/`](site) | Le site, écrit uniquement en Rust avec [Paquets](https://github.com/maxlestage/Paquets), et sa démo interactive ([egui](https://github.com/emilk/egui)) |

```sh
cargo test --workspace           # le gestionnaire de paquets
cd site && ./bundle.sh && cargo run --release    # le site, sur http://localhost:3000
```

## Automatisation (tout se fait depuis un téléphone)

Chaque push est testé par [`ci.yml`](.github/workflows/ci.yml) : le gestionnaire de
paquets sur les quatre plateformes, où les paquets officiels sont réellement installés
et exécutés, et le site. Quand tout est vert, `dev` (et seulement `dev`) est
**fusionnée automatiquement dans `master`**, puis le site est déployé.

| Où | Comment | Réglage, une seule fois |
|---|---|---|
| **GitHub Pages** (en premier) | [`pages.yml`](.github/workflows/pages.yml) exporte le site en fichiers statiques et les publie avec le script d'installation et les binaires (`/install.sh`, `/dl`), après chaque fusion dans `master` | aucun |
| **Cloudflare R2** (miroir) | [`pages.yml`](.github/workflows/pages.yml) copie le script d'installation et les binaires dans un bucket R2 servi à `https://pub-0c43905aeb2a4cc093abb9c25e9df233.r2.dev` avec [`scripts/mirror-r2.sh`](scripts/mirror-r2.sh) | secrets `CLOUDFLARE_API_TOKEN`, `CLOUDFLARE_ACCOUNT_ID` |
| **Nuage DB** (téléchargements) | pas sur GitHub Pages, dont les fichiers sont statiques : lancé comme serveur, le site compte chaque archive de FERRO qu'il sert (archive, script d'installation ou `self update`, heure ; aucune adresse) dans l'application `ferro` d'un serveur Nuage DB ; `/api/downloads` donne les totaux | variables d'environnement du serveur `NUAGE_URL`, `NUAGE_TOKEN` |
| **Binaires** | [`ci.yml`](.github/workflows/ci.yml) construit `ferro` sur les quatre plateformes (statique sous Linux), le teste en installant les paquets officiels et l'empaquette avec son SHA-256 ; les déploiements publient ces fichiers-là. Aucun tag, aucune release numérotée | aucun |

## Licence

FERRO est un **logiciel propriétaire** : © 2026 Maxime Nathan Lestage, tous droits
réservés. Aucun droit d'utilisation, de copie, de modification ou de distribution
n'est accordé sans autorisation écrite ; voir [LICENSE](LICENSE).

## Sécurité

Ce que FERRO vérifie aujourd'hui et ce qu'il ne vérifie pas encore :
[docs/security](docs/security/README.md). Pour signaler une vulnérabilité :
[SECURITY.md](SECURITY.md).

## Auteur

Conçu et développé par Maxime Nathan Lestage. FERRO est un projet indépendant, sans
lien avec Homebrew.
