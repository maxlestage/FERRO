//! The words of the window, in three languages, for the facts a session tells. What the engine
//! says of a package in particular comes as it is, in English.

use ferro_messages::{
    Card, Change, End, How, Kind, Reason, Row, Source, Step, Trouble, Want, What,
};

use crate::state::{Notice, Progress, View};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    En,
    Fr,
    Es,
}

/// A sentence with what is in it, in the language of `$lang`.
macro_rules! say {
    ($lang:expr, $en:literal, $fr:literal, $es:literal) => {
        match $lang {
            Lang::En => format!($en),
            Lang::Fr => french(&format!($fr)),
            Lang::Es => format!($es),
        }
    };
}

/// The spaces of French that a line is not cut at.
fn french(text: &str) -> String {
    let mut text = text.replace("« ", "«\u{a0}").replace(" »", "\u{a0}»");
    for mark in [':', ';', '?', '!'] {
        text = text.replace(&format!(" {mark}"), &format!("\u{a0}{mark}"));
    }
    text
}

/// A line of a dialog, and what it is.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Said {
    Plain(String),
    Strong(String),
    Warning(String),
    /// To type in a terminal: never cut nor changed.
    Command(String),
    Change(String),
}

pub fn megabytes(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / 1_048_576.0)
}

impl Lang {
    /// The first of these (`fr-FR`) that the window has.
    pub fn of(tags: &[String]) -> Option<Lang> {
        let known = |tag: &String| match tag.to_lowercase().get(..2)? {
            "en" => Some(Lang::En),
            "fr" => Some(Lang::Fr),
            "es" => Some(Lang::Es),
            _ => None,
        };
        tags.iter().find_map(known)
    }

    /// That of the variables of the session of the user, before FERRO tells better.
    pub fn of_the_user() -> Lang {
        let said = ["LC_ALL", "LC_MESSAGES", "LANG"].map(|name| std::env::var(name).ok());
        let said: Vec<String> = said.into_iter().flatten().collect();
        Lang::of(&said).unwrap_or(Lang::En)
    }

    fn one_of(self, texts: [&'static str; 3]) -> &'static str {
        texts[self as usize]
    }

    pub fn view(self, view: View) -> &'static str {
        self.one_of(match view {
            View::Updates => ["Updates", "Mises à jour", "Actualizaciones"],
            View::Installed => ["Installed", "Installés", "Instalados"],
            View::Find => ["Find", "Rechercher", "Buscar"],
            View::Services => ["Services", "Services", "Servicios"],
        })
    }

    pub fn hint(self, view: View) -> &'static str {
        self.one_of(match view {
            View::Find => [
                "ffmpeg, a browser, a font…",
                "ffmpeg, un navigateur, une police…",
                "ffmpeg, un navegador, una fuente…",
            ],
            _ => ["Filter", "Filtrer", "Filtrar"],
        })
    }

    pub fn word(self, word: Word) -> &'static str {
        self.one_of(match word {
            Word::UpdateAll => ["Update all", "Tout mettre à jour", "Actualizar todo"],
            Word::Update => ["Update", "Mettre à jour", "Actualizar"],
            Word::Install => ["Install", "Installer", "Instalar"],
            Word::Uninstall => ["Uninstall", "Désinstaller", "Desinstalar"],
            Word::Start => ["Start", "Démarrer", "Iniciar"],
            Word::Stop => ["Stop", "Arrêter", "Detener"],
            Word::Cancel => ["Cancel", "Annuler", "Cancelar"],
            Word::Close => ["Close", "Fermer", "Cerrar"],
            Word::Copy => ["Copy", "Copier", "Copiar"],
            Word::Refresh => ["Refresh", "Actualiser", "Recargar"],
            Word::Installed => ["Installed", "Installé", "Instalado"],
            Word::Running => ["Running", "En marche", "En marcha"],
            Word::Stopped => ["Stopped", "Arrêté", "Detenido"],
            Word::NotNow => ["Not now", "Pas maintenant", "Ahora no"],
            Word::Follow => [
                "Let FERRO take care of it",
                "Laisser FERRO s'en occuper",
                "Dejar que FERRO se ocupe",
            ],
            Word::Messages => ["Messages", "Messages", "Mensajes"],
            Word::Terminal => ["In a terminal", "Dans un terminal", "En una terminal"],
        })
    }

    /// What a view says when it has nothing to show.
    pub fn nothing(self, view: View, filtered: bool, searched: bool) -> &'static str {
        self.one_of(match view {
            _ if filtered => ["Nothing matches.", "Rien ne correspond.", "Nada coincide."],
            View::Updates => [
                "Everything is up to date.",
                "Tout est à jour.",
                "Todo está al día.",
            ],
            View::Installed => [
                "Nothing is installed yet.",
                "Rien n'est encore installé.",
                "Todavía no hay nada instalado.",
            ],
            View::Find if searched => {
                ["Nothing was found.", "Rien trouvé.", "No se encontró nada."]
            }
            View::Find => [
                "Type a name, or what you need.",
                "Tapez un nom, ou ce qu'il vous faut.",
                "Escriba un nombre, o lo que necesita.",
            ],
            View::Services => [
                "No installed package runs in the background.",
                "Aucun paquet installé ne tourne en arrière-plan.",
                "Ningún paquete instalado funciona en segundo plano.",
            ],
        })
    }

    pub fn looking(self) -> &'static str {
        self.one_of([
            "Looking for newer versions…",
            "Recherche des nouvelles versions…",
            "Buscando versiones nuevas…",
        ])
    }

    pub fn searching(self) -> &'static str {
        self.one_of(["Searching…", "Recherche…", "Buscando…"])
    }

    pub fn more_found(self) -> &'static str {
        self.one_of([
            "There are others: a longer text finds them.",
            "Il y en a d'autres\u{a0}: un texte plus long les trouve.",
            "Hay más: un texto más largo los encuentra.",
        ])
    }

    /// Why the newer versions of Homebrew's packages are not known.
    pub fn unknown(self, why: &str) -> String {
        say!(
            self,
            "The newer versions of Homebrew's packages are not known. {why}",
            "Les nouvelles versions des paquets de Homebrew ne sont pas connues. {why}",
            "No se conocen las versiones nuevas de los paquetes de Homebrew. {why}"
        )
    }

    /// Where a package comes from.
    pub fn source(self, row: &Row) -> String {
        match (row.id.source, row.id.kind) {
            (Source::Ferro, _) => row.registry.clone().unwrap_or_else(|| "FERRO".to_owned()),
            (Source::Homebrew, Kind::Package) => "Homebrew".to_owned(),
            (Source::Homebrew, Kind::Application) => self
                .one_of(["Application", "Application", "Aplicación"])
                .to_owned(),
        }
    }

    pub fn needed_by(self, count: usize) -> String {
        match count {
            1 => self
                .one_of(["needed by 1", "nécessaire à 1 autre", "lo necesita 1"])
                .to_owned(),
            _ => say!(
                self,
                "needed by {count}",
                "nécessaire à {count} autres",
                "lo necesitan {count}"
            ),
        }
    }

    pub fn what(self, what: What) -> &'static str {
        self.one_of(match what {
            What::Withdrawn => ["withdrawn", "retiré", "retirado"],
            What::Pinned => ["pinned", "épinglé", "fijado"],
            What::Leaving => ["on its way out", "bientôt retiré", "se va a retirar"],
            What::Held => ["held", "retenu", "retenido"],
            What::Unfollowed => ["not followed", "non suivi", "sin seguimiento"],
            What::InItsTap => [
                "newer in its tap",
                "plus récent à sa source",
                "más nuevo en su fuente",
            ],
            What::Elsewhere => ["in a terminal", "dans un terminal", "en una terminal"],
        })
    }

    /// Homebrew is there, and FERRO leaves it alone.
    pub fn left_alone(self) -> &'static str {
        self.one_of([
            "Homebrew is here too. FERRO can keep its packages up to date.",
            "Homebrew est là aussi. FERRO peut tenir ses paquets à jour.",
            "Homebrew también está aquí. FERRO puede mantener al día sus paquetes.",
        ])
    }

    pub fn homebrew(self, prefix: &str) -> (String, Vec<Said>) {
        let title = self.one_of([
            "You already have Homebrew",
            "Vous avez déjà Homebrew",
            "Ya tiene Homebrew",
        ]);
        let is = say!(
            self,
            "It is in {prefix}.",
            "Il est dans {prefix}.",
            "Está en {prefix}."
        );
        let can = self.one_of([
            "FERRO can keep up to date what it installed. Nothing is moved, removed or installed \
             again. Homebrew stays, and works as before.",
            "FERRO peut tenir à jour ce qu'il a installé. Rien n'est déplacé, supprimé ni \
             réinstallé. Homebrew reste, et marche comme avant.",
            "FERRO puede mantener al día lo que instaló. Nada se mueve, se elimina ni se vuelve a \
             instalar. Homebrew se queda, y funciona como antes.",
        ]);
        (
            title.to_owned(),
            vec![Said::Plain(is), Said::Plain(can.to_owned())],
        )
    }

    // ----- A plan ------------------------------------------------------------------------

    pub fn planning(self, want: &Want) -> String {
        match want {
            Want::Install(id) | Want::Upgrade(id) | Want::Remove(id) => {
                let name = &id.name;
                say!(
                    self,
                    "Looking at what this means for {name}…",
                    "Examen de ce que cela change pour {name}…",
                    "Viendo qué cambia para {name}…"
                )
            }
            Want::UpgradeAll => self
                .one_of([
                    "Looking at what is to be updated…",
                    "Examen de ce qui est à mettre à jour…",
                    "Viendo qué hay que actualizar…",
                ])
                .to_owned(),
            Want::Start(id) | Want::Stop(id) => {
                let name = &id.name;
                say!(
                    self,
                    "Looking at the service of {name}…",
                    "Examen du service de {name}…",
                    "Viendo el servicio de {name}…"
                )
            }
        }
    }

    pub fn question(self, want: &Want) -> String {
        match want {
            Want::Install(id) => {
                let name = &id.name;
                say!(
                    self,
                    "Install {name}?",
                    "Installer {name} ?",
                    "¿Instalar {name}?"
                )
            }
            Want::Upgrade(id) => {
                let name = &id.name;
                say!(
                    self,
                    "Update {name}?",
                    "Mettre à jour {name} ?",
                    "¿Actualizar {name}?"
                )
            }
            Want::UpgradeAll => say!(
                self,
                "Update everything?",
                "Tout mettre à jour ?",
                "¿Actualizar todo?"
            ),
            Want::Remove(id) => {
                let name = &id.name;
                say!(
                    self,
                    "Uninstall {name}?",
                    "Désinstaller {name} ?",
                    "¿Desinstalar {name}?"
                )
            }
            Want::Start(id) => {
                let name = &id.name;
                say!(
                    self,
                    "Start the service of {name}?",
                    "Démarrer le service de {name} ?",
                    "¿Iniciar el servicio de {name}?"
                )
            }
            Want::Stop(id) => {
                let name = &id.name;
                say!(
                    self,
                    "Stop the service of {name}?",
                    "Arrêter le service de {name} ?",
                    "¿Detener el servicio de {name}?"
                )
            }
        }
    }

    /// The button that agrees to a plan.
    pub fn yes(self, card: &Card) -> String {
        let verb = self.word(match card.want {
            Want::Install(_) => Word::Install,
            Want::Upgrade(_) | Want::UpgradeAll => Word::Update,
            Want::Remove(_) => Word::Uninstall,
            Want::Start(_) => Word::Start,
            Want::Stop(_) => Word::Stop,
        });
        match card.changes.len() {
            0 | 1 => verb.to_owned(),
            number => format!("{verb} ({number})"),
        }
    }

    /// `44 packages`, `2 applications`, or `5 packages and applications`.
    fn things(self, changes: &[Change]) -> String {
        let number = changes.len();
        let applications = changes.iter().filter(|c| c.id.kind == Kind::Application);
        let applications = applications.count();
        match (number, applications) {
            (1, 0) => self
                .one_of(["1 package", "1 paquet", "1 paquete"])
                .to_owned(),
            (1, _) => self
                .one_of(["1 application", "1 application", "1 aplicación"])
                .to_owned(),
            (_, 0) => say!(
                self,
                "{number} packages",
                "{number} paquets",
                "{number} paquetes"
            ),
            (_, all) if all == number => say!(
                self,
                "{number} applications",
                "{number} applications",
                "{number} aplicaciones"
            ),
            _ => say!(
                self,
                "{number} packages and applications",
                "{number} paquets et applications",
                "{number} paquetes y aplicaciones"
            ),
        }
    }

    fn change(self, change: &Change) -> String {
        let name = &change.id.name;
        match &change.how {
            How::Install { version } => format!("+  {name} {version}"),
            How::Replace { from, to } => format!("↑  {name} {from} → {to}"),
            How::Remove { version } => format!("−  {name} {version}"),
            How::Keep => say!(
                self,
                "=  {name} is there already, for another one: it will count as asked for",
                "=  {name} est déjà là, pour un autre : il comptera comme demandé",
                "=  {name} ya está, por otro: contará como pedido"
            ),
            How::Start => say!(
                self,
                "{name} starts now, and at each login",
                "{name} démarre maintenant, et à chaque ouverture de session",
                "{name} se inicia ahora, y en cada inicio de sesión"
            ),
            How::Stop => say!(
                self,
                "{name} stops, and starts no more at login",
                "{name} s'arrête, et ne démarre plus à l'ouverture de session",
                "{name} se detiene, y no se inicia más al abrir sesión"
            ),
        }
    }

    pub fn card(self, card: &Card) -> Vec<Said> {
        let mut said = Vec::new();
        let changes = &card.changes;
        if card.changed {
            said.push(Said::Strong(
                self.one_of([
                    "The plan changed meanwhile. Here is the new one.",
                    "Le plan a changé entre-temps. Voici le nouveau.",
                    "El plan cambió entretanto. Este es el nuevo.",
                ])
                .to_owned(),
            ));
        }
        if changes.is_empty() {
            let nothing = match card.elsewhere.is_empty() {
                true => [
                    "There is nothing to do.",
                    "Il n'y a rien à faire.",
                    "No hay nada que hacer.",
                ],
                false => [
                    "There is nothing that can be done from here.",
                    "Rien ne peut être fait d'ici.",
                    "Nada se puede hacer desde aquí.",
                ],
            };
            said.push(Said::Plain(self.one_of(nothing).to_owned()));
        } else if changes.len() > 1 {
            said.push(Said::Plain(self.things(changes)));
        }
        if let Some(prefix) = card.prefix.as_ref().filter(|_| !changes.is_empty()) {
            said.push(Said::Plain(say!(
                self,
                "Those of Homebrew are in {prefix}",
                "Ceux de Homebrew sont dans {prefix}",
                "Los de Homebrew están en {prefix}"
            )));
        }
        if matches!(&card.want, Want::Remove(id) if id.kind == Kind::Application) {
            said.push(Said::Plain(
                self.one_of([
                    "Your documents are not touched.",
                    "Vos documents ne sont pas touchés.",
                    "Sus documentos no se tocan.",
                ])
                .to_owned(),
            ));
        }
        said.extend(card.warnings.iter().cloned().map(Said::Warning));
        for trouble in &card.elsewhere {
            said.push(Said::Warning(self.left_out(trouble)));
            said.extend(trouble.commands.iter().cloned().map(Said::Command));
        }
        said.extend(changes.iter().map(|c| Said::Change(self.change(c))));
        said
    }

    fn left_out(self, trouble: &Trouble) -> String {
        let (name, text) = (trouble.name.as_deref().unwrap_or_default(), &trouble.text);
        match trouble.reason {
            Reason::Administrator => say!(
                self,
                "Left out: {name} needs the administrator.",
                "Laissé de côté : {name} demande l'administrateur.",
                "Omitido: {name} necesita al administrador."
            ),
            Reason::Maker => say!(
                self,
                "Left out: a program of its maker installs {name}.",
                "Laissé de côté : un programme de son éditeur installe {name}.",
                "Omitido: un programa de su fabricante instala {name}."
            ),
            Reason::Build => say!(
                self,
                "Left out: {name} is built from source.",
                "Laissé de côté : {name} se compile depuis ses sources.",
                "Omitido: {name} se compila desde su código."
            ),
            Reason::Failed => say!(
                self,
                "Left out: {name} {text}",
                "Laissé de côté : {name} {text}",
                "Omitido: {name} {text}"
            ),
        }
    }

    // ----- What went wrong, and how it ended ---------------------------------------------

    pub fn trouble(self, trouble: &Trouble, warned: &[String]) -> (String, Vec<Said>) {
        let title = self.one_of(match trouble.reason {
            Reason::Administrator => [
                "This needs the administrator",
                "Il faut l'administrateur",
                "Hace falta el administrador",
            ],
            Reason::Maker => [
                "This runs a program of its maker",
                "Un programme de l'éditeur est nécessaire",
                "Hace falta un programa del fabricante",
            ],
            Reason::Build => [
                "This is built from source",
                "Ce paquet se compile",
                "Este paquete se compila",
            ],
            Reason::Failed => ["Not done", "Pas fait", "No se hizo"],
        });
        let mut said = vec![Said::Plain(trouble.text.clone())];
        said.extend(warned.iter().cloned().map(Said::Warning));
        if !trouble.commands.is_empty() {
            let why = self.one_of(match trouble.reason {
                Reason::Administrator => [
                    "FERRO never asks for a password here. In a terminal:",
                    "FERRO ne demande jamais de mot de passe ici. Dans un terminal\u{a0}:",
                    "FERRO nunca pide una contraseña aquí. En una terminal:",
                ],
                Reason::Maker => [
                    "FERRO does not see what it changes, and does not run it here. In a terminal:",
                    "FERRO ne voit pas ce qu'il change, et ne le lance pas ici. Dans un \
                     terminal\u{a0}:",
                    "FERRO no ve lo que cambia, y no lo ejecuta aquí. En una terminal:",
                ],
                Reason::Build => [
                    "What the build runs is to be read first. In a terminal:",
                    "Ce que la compilation lance est à lire d'abord. Dans un terminal\u{a0}:",
                    "Primero hay que leer lo que ejecuta la compilación. En una terminal:",
                ],
                Reason::Failed => [
                    "In a terminal:",
                    "Dans un terminal\u{a0}:",
                    "En una terminal:",
                ],
            });
            said.push(Said::Plain(why.to_owned()));
            said.extend(trouble.commands.iter().cloned().map(Said::Command));
        }
        (title.to_owned(), said)
    }

    /// How it ended, in one sentence.
    pub fn ended(self, end: &End) -> String {
        let (number, of) = (end.done.len(), end.done.len() + end.left.len());
        match (end.stopped, number) {
            (true, 0) => say!(
                self,
                "Stopped. Nothing was changed.",
                "Arrêté. Rien n'a changé.",
                "Detenido. No cambió nada."
            ),
            (false, 0) => say!(
                self,
                "Not done. Nothing was changed.",
                "Pas fait. Rien n'a changé.",
                "No se hizo. No cambió nada."
            ),
            (true, _) => say!(
                self,
                "Stopped: {number} of {of} done.",
                "Arrêté : {number} sur {of} faits.",
                "Detenido: {number} de {of} hechos."
            ),
            (false, _) if number < of => say!(
                self,
                "Done in part: {number} of {of}.",
                "Fait en partie : {number} sur {of}.",
                "Hecho en parte: {number} de {of}."
            ),
            (false, 1) => {
                let change = &end.done[0];
                let name = &change.id.name;
                match &change.how {
                    How::Install { version } => say!(
                        self,
                        "{name} {version} is installed.",
                        "{name} {version} est installé.",
                        "{name} {version} está instalado."
                    ),
                    How::Replace { to, .. } => say!(
                        self,
                        "{name} is up to date: {to}.",
                        "{name} est à jour : {to}.",
                        "{name} está al día: {to}."
                    ),
                    How::Remove { .. } => say!(
                        self,
                        "{name} is uninstalled.",
                        "{name} est désinstallé.",
                        "{name} está desinstalado."
                    ),
                    How::Keep => say!(
                        self,
                        "{name} counts as asked for.",
                        "{name} compte comme demandé.",
                        "{name} cuenta como pedido."
                    ),
                    How::Start => say!(
                        self,
                        "The service of {name} started.",
                        "Le service de {name} a démarré.",
                        "El servicio de {name} se inició."
                    ),
                    How::Stop => say!(
                        self,
                        "The service of {name} stopped.",
                        "Le service de {name} est arrêté.",
                        "El servicio de {name} se detuvo."
                    ),
                }
            }
            (false, _) => {
                let things = self.things(&end.done);
                say!(
                    self,
                    "Done: {things}.",
                    "Fait : {things}.",
                    "Hecho: {things}."
                )
            }
        }
    }

    /// What was done and what was not, and what there is to know.
    pub fn report(self, end: &End, warned: &[String]) -> Vec<Said> {
        let mut said = Vec::new();
        for trouble in &end.troubles {
            said.push(Said::Warning(trouble.text.clone()));
            said.extend(trouble.commands.iter().cloned().map(Said::Command));
        }
        said.extend(warned.iter().cloned().map(Said::Warning));
        said.extend(end.notes.iter().cloned().map(Said::Plain));
        let mut listed = |title: [&'static str; 3], changes: &[Change]| {
            if !changes.is_empty() {
                said.push(Said::Strong(self.one_of(title).to_owned()));
                said.extend(changes.iter().map(|c| Said::Change(self.change(c))));
            }
        };
        listed(["Done", "Fait", "Hecho"], &end.done);
        listed(
            [
                "Not done, as it was before",
                "Pas fait, comme avant",
                "Sin hacer, como estaba",
            ],
            &end.left,
        );
        said
    }

    pub fn notice(self, notice: &Notice) -> String {
        match notice {
            Notice::Ended(end) => self.ended(end),
            Notice::Cancelled => say!(
                self,
                "Cancelled. Nothing was changed.",
                "Annulé. Rien n'a changé.",
                "Cancelado. No cambió nada."
            ),
            Notice::Followed => say!(
                self,
                "FERRO takes care of Homebrew's packages.",
                "FERRO s'occupe des paquets de Homebrew.",
                "FERRO se ocupa de los paquetes de Homebrew."
            ),
            Notice::NotStopped => say!(
                self,
                "This is not stopped in the middle.",
                "Ceci ne s'arrête pas au milieu.",
                "Esto no se detiene a la mitad."
            ),
            Notice::Leaving => say!(
                self,
                "Closing once this package is finished…",
                "Fermeture dès que ce paquet est fini…",
                "Se cierra en cuanto termine este paquete…"
            ),
        }
    }

    pub fn waiting(self) -> &'static str {
        self.one_of([
            "Another program is changing this installation. This starts when it is done.",
            "Un autre programme modifie cette installation. Ceci commencera après lui.",
            "Otro programa está cambiando esta instalación. Esto empezará cuando termine.",
        ])
    }

    pub fn progress(self, progress: &Progress<'_>, stopping: bool) -> String {
        let verb = match progress.step {
            None => ["Working…", "En cours…", "En curso…"],
            Some(Step::Download) => ["Downloading", "Téléchargement de", "Descargando"],
            Some(Step::Verify) => ["Verifying", "Vérification de", "Verificando"],
            Some(Step::Ready) => ["Ready:", "Prêt\u{a0}:", "Listo:"],
            Some(Step::Install) => ["Installing", "Installation de", "Instalando"],
            Some(Step::Remove) => ["Uninstalling", "Désinstallation de", "Desinstalando"],
        };
        let mut text = format!("{} {}", self.one_of(verb), progress.name);
        if let Some((at, of)) = progress.place {
            text += &format!("  ·  {at}/{of}");
        }
        if let Some((received, total)) = progress.bytes {
            let unit = self.one_of(["MB", "Mo", "MB"]);
            let total = total.map(|total| format!(" / {}", megabytes(total)));
            let total = total.unwrap_or_default();
            text += &format!("  ·  {}{total} {unit}", megabytes(received));
        }
        match stopping {
            true => {
                let after = self.one_of([
                    "Stopping after this package.",
                    "Arrêt après ce paquet.",
                    "Se detiene tras este paquete.",
                ]);
                format!("{after}  {text}")
            }
            false => text,
        }
    }

    /// There is no session to talk to, or none this window understands.
    /// There is nobody to ask: what it is, what to do, and what to type for it.
    pub fn absent(self, absence: Absence) -> [&'static str; 3] {
        let terminal = [
            "In a terminal:",
            "Dans un terminal\u{a0}:",
            "En una terminal:",
        ];
        let (title, what, command) = match absence {
            Absence::Stranger => (
                [
                    "FERRO and this window are not of the same version",
                    "FERRO et cette fenêtre ne sont pas de la même version",
                    "FERRO y esta ventana no son de la misma versión",
                ],
                terminal,
                "ferro self update && ferro desktop",
            ),
            Absence::NotFound => (
                [
                    "FERRO was not found",
                    "FERRO est introuvable",
                    "No se encuentra FERRO",
                ],
                [
                    "If it is installed in a directory of your own, open the window from a terminal:",
                    "S'il est installé dans un dossier à vous, ouvrez la fenêtre depuis un \
                     terminal\u{a0}:",
                    "Si está instalado en una carpeta suya, abra la ventana desde una terminal:",
                ],
                "ferro desktop",
            ),
            Absence::Gone => (
                [
                    "FERRO does not answer",
                    "FERRO ne répond pas",
                    "FERRO no responde",
                ],
                terminal,
                "ferro doctor",
            ),
        };
        [self.one_of(title), self.one_of(what), command]
    }
}

/// Why there is nobody to ask.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Absence {
    /// One of the two is too old.
    Stranger,
    NotFound,
    Gone,
}

/// A word of a button or of a label.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Word {
    UpdateAll,
    Update,
    Install,
    Uninstall,
    Start,
    Stop,
    Cancel,
    Close,
    Copy,
    Refresh,
    Installed,
    Running,
    Stopped,
    NotNow,
    Follow,
    Messages,
    Terminal,
}
