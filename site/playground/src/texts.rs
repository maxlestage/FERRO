//! The texts of the demo, in the three languages of the site.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    En,
    Fr,
    Es,
}

impl Lang {
    pub const ALL: [Lang; 3] = [Lang::En, Lang::Fr, Lang::Es];

    /// The language of a tag such as `fr` or `es-MX`, English otherwise.
    pub fn from_tag(tag: &str) -> Lang {
        match tag.get(..2).map(str::to_ascii_lowercase).as_deref() {
            Some("fr") => Lang::Fr,
            Some("es") => Lang::Es,
            _ => Lang::En,
        }
    }

    pub fn texts(self) -> &'static Texts {
        match self {
            Lang::En => &EN,
            Lang::Fr => &FR,
            Lang::Es => &ES,
        }
    }
}

pub struct Texts {
    /// Catalog, Installed, Services, Doctor.
    pub tabs: [&'static str; 4],
    pub simulation: &'static str,
    pub search: &'static str,
    pub nothing_found: &'static str,
    pub install: &'static str,
    pub remove: &'static str,
    pub installed: &'static str,
    pub queued: &'static str,
    pub needs: &'static str,
    pub upgrade: &'static str,
    pub upgrade_all: &'static str,
    pub up_to_date: &'static str,
    pub outdated: &'static str,
    pub pin: &'static str,
    pub pinned: &'static str,
    pub autoremove: &'static str,
    pub cleanup: &'static str,
    pub nothing_installed: &'static str,
    pub dependency: &'static str,
    pub start: &'static str,
    pub stop: &'static str,
    pub restart: &'static str,
    pub running: &'static str,
    pub stopped: &'static str,
    pub services_hint: &'static str,
    pub doctor_run: &'static str,
    pub doctor_hint: &'static str,
    pub doctor_ready: &'static str,
    pub terminal: &'static str,
    pub terminal_hint: &'static str,
    pub clear: &'static str,
    /// The steps of an installation: resolve, download, verify, install.
    pub steps: [&'static str; 4],
    pub removing: &'static str,
    /// One line per package of the catalog, in its order.
    pub packages: [&'static str; 12],
}

pub const EN: Texts = Texts {
    tabs: ["Catalog", "Installed", "Services", "Doctor"],
    simulation: "Simulation: nothing is installed on your device.",
    search: "Search a package…",
    nothing_found: "No package matches.",
    install: "Install",
    remove: "Remove",
    installed: "Installed",
    queued: "Queued",
    needs: "needs",
    upgrade: "Upgrade",
    upgrade_all: "Upgrade all",
    up_to_date: "Up to date",
    outdated: "Update available",
    pin: "Pin",
    pinned: "Pinned",
    autoremove: "Remove unused",
    cleanup: "Clean up",
    nothing_installed: "Nothing installed yet. Pick a package in the catalog.",
    dependency: "dependency",
    start: "Start",
    stop: "Stop",
    restart: "Restart",
    running: "running",
    stopped: "stopped",
    services_hint: "Install a service from the catalog to manage it here.",
    doctor_run: "Run the diagnosis",
    doctor_hint: "Checks the paths, the cache and the links of your environment.",
    doctor_ready: "Your system is ready to forge.",
    terminal: "What FERRO runs",
    terminal_hint: "Every action here is one command in the terminal.",
    clear: "Clear",
    steps: ["Resolving", "Downloading", "Verifying", "Installing"],
    removing: "Removing",
    packages: [
        "Distributed version control",
        "Search directories for a regex pattern",
        "A simple, fast alternative to find",
        "Transfer data with URLs",
        "JavaScript runtime",
        "The Python language",
        "Command-line JSON processor",
        "Relational database server",
        "In-memory data store",
        "Web server and reverse proxy",
        "Regular expressions library",
        "Cryptography and TLS toolkit",
    ],
};

pub const FR: Texts = Texts {
    tabs: ["Catalogue", "Installés", "Services", "Diagnostic"],
    simulation: "Simulation : rien n'est installé sur votre appareil.",
    search: "Rechercher un paquet…",
    nothing_found: "Aucun paquet ne correspond.",
    install: "Installer",
    remove: "Supprimer",
    installed: "Installé",
    queued: "En attente",
    needs: "requiert",
    upgrade: "Mettre à niveau",
    upgrade_all: "Tout mettre à niveau",
    up_to_date: "À jour",
    outdated: "Mise à jour disponible",
    pin: "Bloquer",
    pinned: "Bloqué",
    autoremove: "Supprimer l'inutile",
    cleanup: "Nettoyer",
    nothing_installed: "Rien d'installé pour l'instant. Choisissez un paquet dans le catalogue.",
    dependency: "dépendance",
    start: "Démarrer",
    stop: "Arrêter",
    restart: "Redémarrer",
    running: "en marche",
    stopped: "arrêté",
    services_hint: "Installez un service depuis le catalogue pour le gérer ici.",
    doctor_run: "Lancer le diagnostic",
    doctor_hint: "Vérifie les chemins, le cache et les liens de votre environnement.",
    doctor_ready: "Votre système est prêt à forger.",
    terminal: "Ce que FERRO exécute",
    terminal_hint: "Chaque action ici est une commande dans le terminal.",
    clear: "Effacer",
    steps: [
        "Résolution",
        "Téléchargement",
        "Vérification",
        "Installation",
    ],
    removing: "Suppression",
    packages: [
        "Gestion de versions distribuée",
        "Recherche d'un motif dans des dossiers",
        "Une alternative simple et rapide à find",
        "Transfert de données par URL",
        "Environnement d'exécution JavaScript",
        "Le langage Python",
        "Traitement de JSON en ligne de commande",
        "Serveur de base de données relationnelle",
        "Stockage de données en mémoire",
        "Serveur web et proxy inverse",
        "Bibliothèque d'expressions régulières",
        "Boîte à outils de cryptographie et TLS",
    ],
};

pub const ES: Texts = Texts {
    tabs: ["Catálogo", "Instalados", "Servicios", "Diagnóstico"],
    simulation: "Simulación: no se instala nada en tu dispositivo.",
    search: "Buscar un paquete…",
    nothing_found: "Ningún paquete coincide.",
    install: "Instalar",
    remove: "Eliminar",
    installed: "Instalado",
    queued: "En cola",
    needs: "requiere",
    upgrade: "Actualizar",
    upgrade_all: "Actualizar todo",
    up_to_date: "Al día",
    outdated: "Actualización disponible",
    pin: "Fijar",
    pinned: "Fijado",
    autoremove: "Eliminar lo que sobra",
    cleanup: "Limpiar",
    nothing_installed: "Nada instalado por ahora. Elige un paquete en el catálogo.",
    dependency: "dependencia",
    start: "Iniciar",
    stop: "Detener",
    restart: "Reiniciar",
    running: "en marcha",
    stopped: "detenido",
    services_hint: "Instala un servicio desde el catálogo para gestionarlo aquí.",
    doctor_run: "Lanzar el diagnóstico",
    doctor_hint: "Comprueba las rutas, la caché y los enlaces de tu entorno.",
    doctor_ready: "Tu sistema está listo para forjar.",
    terminal: "Lo que ejecuta FERRO",
    terminal_hint: "Cada acción aquí es un comando en la terminal.",
    clear: "Borrar",
    steps: ["Resolviendo", "Descargando", "Verificando", "Instalando"],
    removing: "Eliminando",
    packages: [
        "Control de versiones distribuido",
        "Busca un patrón en directorios",
        "Una alternativa simple y rápida a find",
        "Transferencia de datos por URL",
        "Entorno de ejecución de JavaScript",
        "El lenguaje Python",
        "Procesador de JSON en línea de comandos",
        "Servidor de base de datos relacional",
        "Almacén de datos en memoria",
        "Servidor web y proxy inverso",
        "Biblioteca de expresiones regulares",
        "Herramientas de criptografía y TLS",
    ],
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_follow_the_page() {
        assert_eq!(Lang::from_tag("fr"), Lang::Fr);
        assert_eq!(Lang::from_tag("es-MX"), Lang::Es);
        assert_eq!(Lang::from_tag("EN"), Lang::En);
        assert_eq!(Lang::from_tag("de"), Lang::En);
        assert_eq!(Lang::from_tag(""), Lang::En);
    }

    #[test]
    fn every_language_is_translated() {
        assert_ne!(EN.simulation, FR.simulation);
        assert_ne!(EN.simulation, ES.simulation);
        for lang in Lang::ALL {
            let t = lang.texts();
            assert!(t.tabs.iter().chain(&t.packages).all(|s| !s.is_empty()));
        }
    }
}
