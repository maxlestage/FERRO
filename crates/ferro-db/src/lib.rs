//! The local state, in SQLite: which packages are installed, which commands they
//! own, what they depend on, and the history of operations.
//!
//! The schema is versioned (`PRAGMA user_version`) and upgraded step by step when a
//! newer FERRO opens an older database. An older FERRO refuses a database whose schema is
//! above the one it knows: a new step is for what it must not ignore. A column that may be
//! empty is added without one, by the first write that has something to put in it
//! ([`MADE_WITH`]), so that going back to an older FERRO is not prevented.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ferro_model::{
    InstalledFile, InstalledPackage, PackageState, Snapshot, Tap, TapKind, TransactionRecord,
    TransactionStatus,
};
use rusqlite::backup::Backup;
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("cannot open the database {path}: {source}")]
    Open {
        path: String,
        #[source]
        source: rusqlite::Error,
    },
    #[error(
        "the database was written by a newer FERRO (schema {found}, this one knows {known}): \
         `ferro self update` installs the published one; if this one was put back in its \
         place, the newer one is the `ferro.previous` beside it"
    )]
    Newer { found: u32, known: u32 },
    #[error("the database is of an older FERRO and could not be brought up to date: {0}")]
    Behind(String),
    #[error("database error: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("the database holds something it cannot read: {0}")]
    Corrupt(String),
}

/// One step per version of the schema: step `n` brings a database to version `n + 1`.
const MIGRATIONS: [&str; 13] = [
    "
    CREATE TABLE installed (
        name         TEXT PRIMARY KEY,
        version      TEXT NOT NULL,
        description  TEXT NOT NULL,
        license      TEXT,
        homepage     TEXT,
        registry     TEXT NOT NULL,
        source_url   TEXT NOT NULL,
        sha256       TEXT NOT NULL,
        explicit     INTEGER NOT NULL,
        installed_at INTEGER NOT NULL
    );
    -- A command belongs to one package: two packages cannot provide the same one.
    CREATE TABLE commands (
        name    TEXT PRIMARY KEY,
        package TEXT NOT NULL REFERENCES installed(name) ON DELETE CASCADE
    );
    CREATE TABLE dependencies (
        package    TEXT NOT NULL REFERENCES installed(name) ON DELETE CASCADE,
        dependency TEXT NOT NULL,
        PRIMARY KEY (package, dependency)
    );
    CREATE TABLE transactions (
        id          INTEGER PRIMARY KEY AUTOINCREMENT,
        action      TEXT NOT NULL,
        package     TEXT NOT NULL,
        version     TEXT NOT NULL,
        status      TEXT NOT NULL,
        started_at  INTEGER NOT NULL,
        finished_at INTEGER,
        detail      TEXT
    );
",
    "
    -- Versions held back from upgrades. Not tied to `installed`: reinstalling a
    -- package (which replaces its row) keeps its pin.
    CREATE TABLE pins (
        name      TEXT PRIMARY KEY,
        version   TEXT NOT NULL,
        pinned_at INTEGER NOT NULL
    );
",
    "
    -- Registries added with `ferro tap add`.
    CREATE TABLE taps (
        name       TEXT PRIMARY KEY,
        kind       TEXT NOT NULL,
        source     TEXT NOT NULL,
        added_at   INTEGER NOT NULL,
        updated_at INTEGER NOT NULL
    );
",
    "
    -- What each operation changed, to undo it (`ferro rollback`).
    ALTER TABLE installed ADD COLUMN formula TEXT;
    ALTER TABLE transactions ADD COLUMN registry TEXT;
    ALTER TABLE transactions ADD COLUMN explicit INTEGER;
    ALTER TABLE transactions ADD COLUMN formula TEXT;
    ALTER TABLE transactions ADD COLUMN previous_version TEXT;
    ALTER TABLE transactions ADD COLUMN previous_registry TEXT;
    ALTER TABLE transactions ADD COLUMN previous_explicit INTEGER;
    ALTER TABLE transactions ADD COLUMN previous_formula TEXT;
    ALTER TABLE transactions ADD COLUMN reverts INTEGER;
    ALTER TABLE transactions ADD COLUMN reverted_by INTEGER;
",
    "
    -- Signed registries: the key they must be signed with, and the highest version
    -- of their manifest seen so far (an older one is a rollback).
    ALTER TABLE taps ADD COLUMN key TEXT;
    ALTER TABLE taps ADD COLUMN signed_version INTEGER NOT NULL DEFAULT 0;
",
    "
    -- Provenance and audit: how a package was installed, and what each of its files
    -- held then (`ferro audit`).
    ALTER TABLE installed ADD COLUMN built INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE installed ADD COLUMN signed_by TEXT;
    CREATE TABLE files (
        package TEXT NOT NULL REFERENCES installed(name) ON DELETE CASCADE,
        path    TEXT NOT NULL,
        digest  TEXT NOT NULL,
        PRIMARY KEY (package, path)
    );
",
    "
    -- Trust policies of registries: builds from source allowed or not, and the
    -- hosts their artifacts may come from (comma-separated; NULL: any).
    ALTER TABLE taps ADD COLUMN allow_builds INTEGER NOT NULL DEFAULT 1;
    ALTER TABLE taps ADD COLUMN hosts TEXT;
",
    "
    -- Trust policy: artifacts must come from the repository their formula declares
    -- (or the package registry it publishes to).
    ALTER TABLE taps ADD COLUMN declared_origin INTEGER NOT NULL DEFAULT 0;
",
    "
    -- The highest version seen of each delegated manifest of a signed registry: an
    -- older one is refused (a rollback).
    CREATE TABLE tap_delegations (
        tap     TEXT NOT NULL,
        name    TEXT NOT NULL,
        version INTEGER NOT NULL,
        PRIMARY KEY (tap, name)
    );
",
    "
    -- Other versions of installed packages, kept side by side with the active one:
    -- the record of each (JSON), its formula and the digests of its files.
    CREATE TABLE kept_versions (
        name    TEXT NOT NULL,
        version TEXT NOT NULL,
        record  TEXT NOT NULL,
        formula TEXT,
        files   TEXT NOT NULL,
        PRIMARY KEY (name, version)
    );
",
    "
    -- The build attestation of a package's artifact, verified at installation (JSON).
    ALTER TABLE installed ADD COLUMN attestation TEXT;
",
    "
    -- The operations of one command share a batch: `ferro rollback --all` undoes
    -- them together.
    ALTER TABLE transactions ADD COLUMN batch INTEGER;
",
    "
    -- Packages put in quarantine (`ferro quarantine`): what was changed to stop them
    -- from running, to put it back, and the report of the incident.
    CREATE TABLE quarantine (
        name    TEXT PRIMARY KEY,
        version TEXT NOT NULL,
        at      INTEGER NOT NULL,
        reason  TEXT NOT NULL,
        modes   TEXT NOT NULL,
        links   TEXT NOT NULL,
        report  TEXT NOT NULL
    );
",
];

/// The schema this FERRO knows: it opens this one and those before.
pub const SCHEMA: u32 = MIGRATIONS.len() as u32;

/// What a package built from source was built with (JSON: the system, the tools and their
/// versions, the variables that count), to compare it with another build. An older FERRO
/// does not see this column: a package it records again has none.
const MADE_WITH: &str = "ALTER TABLE installed ADD COLUMN made_with TEXT";

/// What an installation cloned from files that were on the disk already, instead of writing
/// them. Not a step of the schema: an older FERRO does not know this table, and goes on
/// without it. `operation` is the line of the history it is about: an older FERRO that
/// installs the same again writes nothing here, but has a later line there.
const CLONED: &str = "
    CREATE TABLE IF NOT EXISTS cloned (
        name      TEXT NOT NULL,
        version   TEXT NOT NULL,
        operation INTEGER NOT NULL,
        files     INTEGER NOT NULL,
        bytes     INTEGER NOT NULL,
        PRIMARY KEY (name, version)
    )";

/// What the signed registries were last seen to have withdrawn, for when one is not used or
/// was removed. Not a step of the schema either: an older FERRO goes on without it.
const SEEN_WITHDRAWALS: &str = "
    CREATE TABLE IF NOT EXISTS seen_withdrawals (
        registry   TEXT NOT NULL,
        withdrawal TEXT NOT NULL,
        PRIMARY KEY (registry, withdrawal)
    )";

/// The rotations of keys that were followed in each signed registry (their SHA-256, one after
/// the other), and the keys they led to: they say nothing once the registry is trusted with others. Not a step of the schema either:
/// an older FERRO goes on without it.
const ROTATIONS: &str = "
    CREATE TABLE IF NOT EXISTS tap_rotations (
        tap    TEXT PRIMARY KEY,
        keys   TEXT NOT NULL,
        followed TEXT NOT NULL
    )";

/// What an operation on a package of Homebrew found before it, to undo it: these packages
/// have no line of their own here, the prefix says what is installed. Not a step of the schema
/// either: the operations of an older FERRO only have no line in it.
const BEFORE: &str = "
    CREATE TABLE IF NOT EXISTS homebrew_before (
        operation INTEGER PRIMARY KEY,
        state     TEXT NOT NULL
    )";

fn schema_of(connection: &Connection) -> rusqlite::Result<u32> {
    connection.pragma_query_value(None, "user_version", |row| row.get(0))
}

fn has_made_with(connection: &Connection) -> rusqlite::Result<bool> {
    connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM pragma_table_info('installed') WHERE name = 'made_with')",
        [],
        |row| row.get(0),
    )
}

/// Applies the steps a database has not had.
fn upgrade(connection: &mut Connection) -> rusqlite::Result<()> {
    if schema_of(connection)? == SCHEMA {
        return Ok(());
    }
    // Several FERRO can start at once after an update: one at a time, and each reads
    // again what the one before it did.
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for (index, migration) in MIGRATIONS.iter().enumerate() {
        if schema_of(&transaction)? as usize == index {
            transaction.execute_batch(migration)?;
            transaction.pragma_update(None, "user_version", index as u32 + 1)?;
        }
    }
    transaction.commit()
}

/// A full disk, or a place where nothing can be written.
fn no_room(error: &rusqlite::Error) -> bool {
    use rusqlite::ErrorCode::{CannotOpen, DiskFull, PermissionDenied, ReadOnly, SystemIoFailure};
    let codes = [
        CannotOpen,
        DiskFull,
        PermissionDenied,
        ReadOnly,
        SystemIoFailure,
    ];
    error
        .sqlite_error_code()
        .is_some_and(|code| codes.contains(&code))
}

/// The version of a manifest, as it is kept: never a negative number.
fn stored(version: u64) -> i64 {
    i64::try_from(version).unwrap_or(i64::MAX)
}

/// Seconds since the Unix epoch.
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// A package in quarantine, as recorded.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct QuarantineRecord {
    pub name: String,
    pub version: String,
    /// Seconds since the Unix epoch.
    pub at: i64,
    pub reason: String,
    /// The modes its files had (JSON: path → mode), to put them back.
    pub modes: String,
    /// Its commands taken off the PATH (JSON: command → target of the link).
    pub links: String,
    /// The report of the incident (JSON).
    pub report: String,
}

/// Files cloned when packages were installed, not written.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Cloned {
    pub files: u64,
    pub bytes: u64,
}

#[derive(Debug)]
pub struct Database {
    connection: Connection,
    /// The batch the operations begun now belong to: those of one command
    /// (`ferro rollback --all` undoes them together).
    batch: Cell<Batch>,
    /// Why it could not be brought up to date: this is a copy in memory that was, to be
    /// read only.
    behind: Option<(PathBuf, String)>,
}

#[derive(Clone, Copy, Debug)]
enum Batch {
    None,
    /// Its number is taken by the first operation, in the same step: another command may
    /// have taken the next one since this one started.
    Asked,
    Number(i64),
}

/// The keys that signed a formula are kept with it in the history, in a comment at its end:
/// every FERRO that reads this database reads the formula.
const SIGNED_BY: &str = "\n# signed by ";
/// And before them, that the package was built from source.
const BUILT: &str = "\n# built from source";

fn signed_text(state: &PackageState) -> Option<String> {
    let mut text = state.formula.clone()?;
    if state.built {
        text.push_str(BUILT);
    }
    if let Some(signer) = &state.signed_by {
        text.push_str(SIGNED_BY);
        text.push_str(signer);
    }
    Some(text)
}

/// The formula in a text of the history, who signed it, and whether it was built from source.
fn state_in(text: Option<String>) -> (Option<String>, Option<String>, bool) {
    let (formula, signer) = signer_in(text);
    let built = formula.as_deref().and_then(|text| text.strip_suffix(BUILT));
    match built.map(str::to_owned) {
        Some(formula) => (Some(formula), signer, true),
        None => (formula, signer, false),
    }
}

fn signer_in(text: Option<String>) -> (Option<String>, Option<String>) {
    let Some(text) = text else {
        return (None, None);
    };
    match text.rsplit_once(SIGNED_BY) {
        // Not the end of a text in the formula itself.
        Some((formula, signer)) if !signer.contains(['\n', '"', '\'']) => {
            (Some(formula.to_owned()), Some(signer.to_owned()))
        }
        _ => (Some(text), None),
    }
}

impl Database {
    /// Opens the database, creating or upgrading it as needed.
    pub fn open(path: &Path) -> Result<Self, DbError> {
        let connection = Connection::open(path).map_err(|source| DbError::Open {
            path: path.display().to_string(),
            source,
        })?;
        Database::prepare(connection, Some(path))
    }

    /// The schema of the database at `path`, if there is one, whatever it is.
    pub fn schema_at(path: &Path) -> Option<u32> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY;
        schema_of(&Connection::open_with_flags(path, flags).ok()?).ok()
    }

    /// Why it could not be brought up to date: it can be read, and nothing be recorded.
    pub fn behind(&self) -> Option<&str> {
        self.behind.as_ref().map(|(_, why)| why.as_str())
    }

    /// Tries again to bring it up to date, once there is room.
    pub fn catch_up(&mut self) {
        if let Some((path, _)) = &self.behind
            && let Ok(mut again) = Database::open(path)
        {
            again.batch = self.batch.clone();
            *self = again;
        }
    }

    /// A database that lives in memory (tests).
    pub fn in_memory() -> Result<Self, DbError> {
        Database::prepare(Connection::open_in_memory()?, None)
    }

    fn prepare(mut connection: Connection, path: Option<&Path>) -> Result<Self, DbError> {
        // First: nothing is changed in one that is too recent.
        let found = schema_of(&connection)?;
        if found > SCHEMA {
            return Err(DbError::Newer {
                found,
                known: SCHEMA,
            });
        }
        connection.pragma_update(None, "foreign_keys", true)?;
        // Its journal emptied and not removed: a removal that a power cut takes back
        // would undo what was just recorded.
        connection.pragma_update_and_check(None, "journal_mode", "TRUNCATE", |_| Ok(()))?;
        let mut behind = None;
        if let Err(error) = upgrade(&mut connection) {
            let Some(path) = path.filter(|_| no_room(&error)) else {
                return Err(error.into());
            };
            let mut copy = Connection::open_in_memory()?;
            Backup::new(&connection, &mut copy)?.run_to_completion(1000, Duration::ZERO, None)?;
            upgrade(&mut copy)?;
            // What would be written there would be lost.
            copy.pragma_update(None, "query_only", true)?;
            connection = copy;
            behind = Some((path.to_owned(), error.to_string()));
        }
        Ok(Database {
            connection,
            batch: Cell::new(Batch::None),
            behind,
        })
    }

    pub fn schema_version(&self) -> Result<u32, DbError> {
        Ok(schema_of(&self.connection)?)
    }

    /// SQLite's own check of the file: `Ok(())` when it finds nothing wrong.
    pub fn check_integrity(&self) -> Result<Result<(), String>, DbError> {
        let report: String = self
            .connection
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        Ok(if report == "ok" { Ok(()) } else { Err(report) })
    }

    /// Makes several changes in one step: all are recorded, or none, whatever happens to
    /// the machine, and they are on the disk when this returns.
    pub fn together<T, E: From<DbError>>(
        &mut self,
        work: impl FnOnce(&mut Database) -> Result<T, E>,
    ) -> Result<T, E> {
        let run = |db: &Database, sql| db.connection.execute_batch(sql).map_err(DbError::from);
        // macOS: the disk itself is asked, not only the system. Here only, it is slow: the
        // rest is history and settings.
        run(self, "PRAGMA fullfsync = 1")?;
        let result = self.within(work);
        run(self, "PRAGMA fullfsync = 0")?;
        result
    }

    fn within<T, E: From<DbError>>(
        &mut self,
        work: impl FnOnce(&mut Database) -> Result<T, E>,
    ) -> Result<T, E> {
        let run = |db: &Database, sql| db.connection.execute_batch(sql).map_err(DbError::from);
        // Another ferro may be writing: one that reads first and writes next would be refused
        // at once, instead of waiting.
        let alone = self.connection.is_autocommit();
        run(
            self,
            match alone {
                true => "BEGIN IMMEDIATE",
                false => "SAVEPOINT together",
            },
        )?;
        let result = work(self);
        let end = match (&result, alone) {
            (Ok(_), true) => "COMMIT",
            (Err(_), true) => "ROLLBACK",
            (Ok(_), false) => "RELEASE together",
            (Err(_), false) => "ROLLBACK TO together; RELEASE together",
        };
        if let Err(error) = run(self, end) {
            let _ = run(self, "ROLLBACK");
            result?;
            return Err(error.into());
        }
        result
    }

    // ----- Installed packages ----------------------------------------------------------

    /// Records what an operation, which installs this version, cloned.
    pub fn record_cloned(
        &self,
        operation: i64,
        (name, version): (&str, &str),
        cloned: Cloned,
    ) -> Result<(), DbError> {
        // Of an installation that cloned nothing, there is nothing to say: what is there is
        // of another one.
        if cloned.files > 0 {
            self.connection.execute(CLONED, [])?;
            self.connection.execute(
                "INSERT OR REPLACE INTO cloned (name, version, operation, files, bytes)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    name,
                    version,
                    operation,
                    cloned.files.cast_signed(),
                    cloned.bytes.cast_signed()
                ],
            )?;
        } else if self.has_table("cloned")? {
            self.connection.execute(
                "DELETE FROM cloned WHERE name = ?1 AND version = ?2",
                [name, version],
            )?;
        }
        Ok(())
    }

    /// Whether one of the tables made when they are needed is there.
    fn has_table(&self, name: &str) -> rusqlite::Result<bool> {
        self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1)",
            [name],
            |row| row.get(0),
        )
    }

    /// What was cloned when the packages that are here, in use or kept, were installed.
    pub fn cloned(&self) -> Result<Cloned, DbError> {
        if !self.has_table("cloned")? {
            return Ok(Cloned::default());
        }
        Ok(self.connection.query_row(
            "SELECT COALESCE(SUM(files), 0), COALESCE(SUM(bytes), 0) FROM cloned
             WHERE (name, version) IN (SELECT name, version FROM installed
                                       UNION SELECT name, version FROM kept_versions)
             AND NOT EXISTS (
                 SELECT 1 FROM transactions
                 WHERE id > operation AND action IN ('install', 'keep') AND status != 'failed'
                 AND package = cloned.name AND version = cloned.version)",
            [],
            |row| {
                let count = |index| row.get(index).map(i64::cast_unsigned);
                Ok(Cloned {
                    files: count(0)?,
                    bytes: count(1)?,
                })
            },
        )?)
    }

    /// Records that the user asked for an installed package. Returns whether that is new.
    pub fn ask_for(&self, name: &str) -> Result<bool, DbError> {
        let sql = "UPDATE installed SET explicit = 1 WHERE name = ?1 AND explicit = 0";
        Ok(self.connection.execute(sql, [name])? > 0)
    }

    /// Records a package, replacing what was recorded under the same name.
    pub fn record_installed(&mut self, package: &InstalledPackage) -> Result<(), DbError> {
        let transaction = self.connection.savepoint()?;
        transaction.execute("DELETE FROM installed WHERE name = ?1", [&package.name])?;
        transaction.execute(
            "INSERT INTO installed (name, version, description, license, homepage, registry,
                                    source_url, sha256, explicit, installed_at, formula,
                                    built, signed_by, attestation)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                package.name,
                package.version,
                package.description,
                package.license,
                package.homepage,
                package.registry,
                package.source_url,
                package.sha256,
                package.explicit,
                package.installed_at,
                package.formula,
                package.built,
                package.signed_by,
                package.attestation,
            ],
        )?;
        if package.made_with.is_some() {
            if !has_made_with(&transaction)? {
                transaction.execute(MADE_WITH, [])?;
            }
            transaction.execute(
                "UPDATE installed SET made_with = ?1 WHERE name = ?2",
                params![package.made_with, package.name],
            )?;
        }
        for file in &package.files {
            transaction.execute(
                "INSERT INTO files (package, path, digest) VALUES (?1, ?2, ?3)",
                params![package.name, file.path, file.digest],
            )?;
        }
        for command in &package.bins {
            transaction.execute(
                "INSERT INTO commands (name, package) VALUES (?1, ?2)",
                params![command, package.name],
            )?;
        }
        for dependency in &package.dependencies {
            transaction.execute(
                "INSERT INTO dependencies (package, dependency) VALUES (?1, ?2)",
                params![package.name, dependency],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// What each file of an installed package held when it was installed, by path;
    /// empty when it was installed by FERRO 0.7 or older.
    pub fn files(&self, package: &str) -> Result<Vec<InstalledFile>, DbError> {
        let mut statement = self
            .connection
            .prepare("SELECT path, digest FROM files WHERE package = ?1 ORDER BY path")?;
        let files = statement
            .query_map([package], |row| {
                Ok(InstalledFile {
                    path: row.get(0)?,
                    digest: row.get(1)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(files)
    }

    /// Records a version kept side by side with the active one (replacing a record
    /// of the same version).
    pub fn record_kept(&self, package: &InstalledPackage) -> Result<(), DbError> {
        let record = serde_json::to_string(package).map_err(|e| DbError::Corrupt(e.to_string()))?;
        let files =
            serde_json::to_string(&package.files).map_err(|e| DbError::Corrupt(e.to_string()))?;
        self.connection.execute(
            "INSERT OR REPLACE INTO kept_versions (name, version, record, formula, files)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                package.name,
                package.version,
                record,
                package.formula,
                files
            ],
        )?;
        Ok(())
    }

    /// The versions of `name` kept side by side, oldest version first (as text).
    pub fn kept_versions(&self, name: &str) -> Result<Vec<InstalledPackage>, DbError> {
        self.select_kept("WHERE name = ?1 ORDER BY version", [name])
    }

    /// Every version kept side by side.
    pub fn all_kept(&self) -> Result<Vec<InstalledPackage>, DbError> {
        self.select_kept("ORDER BY name, version", [])
    }

    /// A version of `name` kept side by side.
    pub fn kept(&self, name: &str, version: &str) -> Result<Option<InstalledPackage>, DbError> {
        Ok(self
            .select_kept("WHERE name = ?1 AND version = ?2", [name, version])?
            .pop())
    }

    /// Forgets a kept version; `false` when it was not recorded.
    pub fn forget_kept(&self, name: &str, version: &str) -> Result<bool, DbError> {
        Ok(self.connection.execute(
            "DELETE FROM kept_versions WHERE name = ?1 AND version = ?2",
            [name, version],
        )? > 0)
    }

    fn select_kept<P: rusqlite::Params>(
        &self,
        clause: &str,
        params: P,
    ) -> Result<Vec<InstalledPackage>, DbError> {
        let mut statement = self.connection.prepare(&format!(
            "SELECT record, formula, files FROM kept_versions {clause}"
        ))?;
        let rows = statement
            .query_map(params, |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|(record, formula, files)| {
                let mut package: InstalledPackage = serde_json::from_str(&record)
                    .map_err(|e| DbError::Corrupt(format!("a kept version: {e}")))?;
                package.formula = formula;
                package.files = serde_json::from_str(&files)
                    .map_err(|e| DbError::Corrupt(format!("a kept version: {e}")))?;
                Ok(package)
            })
            .collect()
    }

    /// Forgets a package; `false` when it was not recorded.
    pub fn forget_installed(&mut self, name: &str) -> Result<bool, DbError> {
        Ok(self
            .connection
            .execute("DELETE FROM installed WHERE name = ?1", [name])?
            > 0)
    }

    pub fn installed(&self, name: &str) -> Result<Option<InstalledPackage>, DbError> {
        Ok(self.select_installed("WHERE name = ?1", [name])?.pop())
    }

    /// Every installed package, by name.
    pub fn all_installed(&self) -> Result<Vec<InstalledPackage>, DbError> {
        self.select_installed("ORDER BY name", [])
    }

    /// The name, the version and the registry of all that is here, in use or kept beside.
    pub fn versions_here(&self) -> Result<Vec<(String, String, String)>, DbError> {
        let mut statement = self.connection.prepare(
            "SELECT name, version, registry FROM installed
             UNION SELECT name, version, record ->> 'registry' FROM kept_versions",
        )?;
        let all = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        Ok(all.collect::<Result<_, _>>()?)
    }

    fn select_installed<P: rusqlite::Params>(
        &self,
        clause: &str,
        params: P,
    ) -> Result<Vec<InstalledPackage>, DbError> {
        let made_with = match has_made_with(&self.connection)? {
            true => "made_with",
            false => "NULL",
        };
        let mut statement = self.connection.prepare(&format!(
            "SELECT name, version, description, license, homepage, registry, source_url,
                    sha256, explicit, installed_at, formula, built, signed_by,
                    attestation, {made_with}
             FROM installed {clause}"
        ))?;
        let mut packages = statement
            .query_map(params, |row| {
                Ok(InstalledPackage {
                    name: row.get(0)?,
                    version: row.get(1)?,
                    // One line, even kept from a formula that had several.
                    description: one_line(&row.get::<_, String>(2)?),
                    license: row.get(3)?,
                    homepage: row.get(4)?,
                    registry: row.get(5)?,
                    source_url: row.get(6)?,
                    sha256: row.get(7)?,
                    explicit: row.get(8)?,
                    installed_at: row.get(9)?,
                    bins: Vec::new(),
                    dependencies: Vec::new(),
                    formula: row.get(10)?,
                    built: row.get(11)?,
                    signed_by: row.get(12)?,
                    attestation: row.get(13)?,
                    made_with: row.get(14)?,
                    files: Vec::new(),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for package in &mut packages {
            package.bins = self.column(
                "SELECT name FROM commands WHERE package = ?1 ORDER BY name",
                &package.name,
            )?;
            package.dependencies = self.column(
                "SELECT dependency FROM dependencies WHERE package = ?1 ORDER BY dependency",
                &package.name,
            )?;
        }
        Ok(packages)
    }

    fn column(&self, sql: &str, parameter: &str) -> Result<Vec<String>, DbError> {
        let mut statement = self.connection.prepare(sql)?;
        let values = statement
            .query_map([parameter], |row| row.get(0))?
            .collect::<Result<Vec<String>, _>>()?;
        Ok(values)
    }

    /// The package that owns a command, if any.
    pub fn command_owner(&self, command: &str) -> Result<Option<String>, DbError> {
        Ok(self
            .connection
            .query_row(
                "SELECT package FROM commands WHERE name = ?1",
                [command],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The installed packages that need `name`, then the versions kept beside them that do
    /// (`tool@1.0.0`).
    pub fn dependents(&self, name: &str) -> Result<Vec<String>, DbError> {
        let mut all = self.column(
            "SELECT package FROM dependencies WHERE dependency = ?1 ORDER BY package",
            name,
        )?;
        let kept = self.all_kept()?.into_iter();
        let kept = kept.filter(|p| p.dependencies.iter().any(|needed| needed == name));
        all.extend(kept.map(|p| format!("{}@{}", p.name, p.version)));
        Ok(all)
    }

    // ----- Pins --------------------------------------------------------------------------

    /// Holds `name` at `version`: upgrades leave it alone.
    pub fn pin(&self, name: &str, version: &str) -> Result<(), DbError> {
        self.connection.execute(
            "INSERT INTO pins (name, version, pinned_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(name) DO UPDATE SET version = excluded.version, pinned_at = excluded.pinned_at",
            params![name, version, now()],
        )?;
        Ok(())
    }

    /// Releases a pin; `false` when there was none.
    pub fn unpin(&self, name: &str) -> Result<bool, DbError> {
        Ok(self
            .connection
            .execute("DELETE FROM pins WHERE name = ?1", [name])?
            > 0)
    }

    /// The version `name` is pinned at, if it is.
    pub fn pinned(&self, name: &str) -> Result<Option<String>, DbError> {
        Ok(self
            .connection
            .query_row("SELECT version FROM pins WHERE name = ?1", [name], |row| {
                row.get(0)
            })
            .optional()?)
    }

    /// Every pin: name, version, when (seconds since the Unix epoch), by name.
    pub fn pins(&self) -> Result<Vec<(String, String, i64)>, DbError> {
        let mut statement = self
            .connection
            .prepare("SELECT name, version, pinned_at FROM pins ORDER BY name")?;
        let pins = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(pins)
    }

    // ----- Taps --------------------------------------------------------------------------

    /// Records a registry added with `ferro tap add`; `key` and `version` for a signed
    /// one.
    pub fn add_tap(
        &self,
        name: &str,
        kind: TapKind,
        source: &str,
        key: Option<&str>,
        version: u64,
    ) -> Result<(), DbError> {
        let at = now();
        self.connection.execute(
            "INSERT INTO taps (name, kind, source, added_at, updated_at, key, signed_version)
             VALUES (?1, ?2, ?3, ?4, ?4, ?5, ?6)",
            params![name, kind.as_str(), source, at, key, stored(version)],
        )?;
        Ok(())
    }

    /// Changes the trust policy of a registry.
    pub fn set_tap_policy(
        &self,
        name: &str,
        allow_builds: bool,
        hosts: Option<&[String]>,
        declared_origin: bool,
    ) -> Result<(), DbError> {
        self.connection.execute(
            "UPDATE taps SET allow_builds = ?1, hosts = ?2, declared_origin = ?3 WHERE name = ?4",
            params![
                allow_builds,
                hosts.map(|hosts| hosts.join(",")),
                declared_origin,
                name
            ],
        )?;
        Ok(())
    }

    /// Changes the key a registry must be signed with (`None`: unsigned).
    pub fn set_tap_key(&self, name: &str, key: Option<&str>) -> Result<(), DbError> {
        self.connection.execute(
            "UPDATE taps SET key = ?1 WHERE name = ?2",
            params![key, name],
        )?;
        Ok(())
    }

    /// Notes the version of a signed manifest that was verified. It only goes up.
    pub fn saw_tap_version(&self, name: &str, version: u64) -> Result<(), DbError> {
        self.connection.execute(
            "UPDATE taps SET signed_version = MAX(signed_version, ?1) WHERE name = ?2",
            params![stored(version), name],
        )?;
        Ok(())
    }

    /// The rotations that led registry `tap` to `keys`, those that are known.
    pub fn tap_rotations(&self, tap: &str, keys: &str) -> Result<BTreeSet<String>, DbError> {
        if !self.has_table("tap_rotations")? {
            return Ok(BTreeSet::new());
        }
        let mut statement = self
            .connection
            .prepare("SELECT followed FROM tap_rotations WHERE tap = ?1 AND keys = ?2")?;
        let mut rows = statement.query_map([tap, keys], |row| row.get::<_, String>(0))?;
        let followed = rows.next().transpose()?.unwrap_or_default();
        Ok(followed.split_whitespace().map(str::to_owned).collect())
    }

    /// Records the rotations that led registry `tap` to `keys`, with those that are known to.
    pub fn saw_tap_rotations(
        &self,
        tap: &str,
        keys: &str,
        rotations: &BTreeSet<String>,
    ) -> Result<(), DbError> {
        let mut followed = self.tap_rotations(tap, keys)?;
        followed.extend(rotations.iter().cloned());
        let followed: Vec<String> = followed.into_iter().collect();
        self.connection.execute(ROTATIONS, [])?;
        self.connection.execute(
            "INSERT INTO tap_rotations (tap, keys, followed) VALUES (?1, ?2, ?3)
             ON CONFLICT (tap) DO UPDATE SET keys = excluded.keys, followed = excluded.followed",
            params![tap, keys, followed.join(" ")],
        )?;
        Ok(())
    }

    /// The highest version seen of each delegated manifest of registry `tap`.
    pub fn delegation_versions(
        &self,
        tap: &str,
    ) -> Result<std::collections::BTreeMap<String, u64>, DbError> {
        let mut statement = self
            .connection
            .prepare("SELECT name, version FROM tap_delegations WHERE tap = ?1")?;
        let rows = statement
            .query_map([tap], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?.max(0) as u64,
                ))
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// Records the version of a delegated manifest seen; it only goes up.
    pub fn saw_delegation_version(
        &self,
        tap: &str,
        name: &str,
        version: u64,
    ) -> Result<(), DbError> {
        self.connection.execute(
            "INSERT INTO tap_delegations (tap, name, version) VALUES (?1, ?2, ?3)
             ON CONFLICT (tap, name) DO UPDATE SET version = MAX(version, excluded.version)",
            params![tap, name, stored(version)],
        )?;
        Ok(())
    }

    /// Forgets a registry; `false` when it was not recorded.
    pub fn remove_tap(&self, name: &str) -> Result<bool, DbError> {
        self.connection
            .execute("DELETE FROM tap_delegations WHERE tap = ?1", [name])?;
        if self.has_table("tap_rotations")? {
            self.connection
                .execute("DELETE FROM tap_rotations WHERE tap = ?1", [name])?;
        }
        Ok(self
            .connection
            .execute("DELETE FROM taps WHERE name = ?1", [name])?
            > 0)
    }

    /// What each signed registry was last seen to have withdrawn: the text of each file.
    pub fn seen_withdrawals(&self) -> Result<BTreeMap<String, BTreeSet<String>>, DbError> {
        let mut seen: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        if !self.has_table("seen_withdrawals")? {
            return Ok(seen);
        }
        let mut statement = self
            .connection
            .prepare("SELECT registry, withdrawal FROM seen_withdrawals")?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        for row in rows {
            let (registry, withdrawal) = row?;
            seen.entry(registry).or_default().insert(withdrawal);
        }
        Ok(seen)
    }

    /// Records what `registry` withdrew, in place of what was seen before.
    pub fn saw_withdrawals(
        &self,
        registry: &str,
        withdrawals: &BTreeSet<String>,
    ) -> Result<(), DbError> {
        if withdrawals.is_empty() && !self.has_table("seen_withdrawals")? {
            return Ok(());
        }
        // Another ferro may be writing the same: one that reads first and writes next would
        // be refused at once, instead of waiting.
        let transaction =
            Transaction::new_unchecked(&self.connection, TransactionBehavior::Immediate)?;
        transaction.execute(SEEN_WITHDRAWALS, [])?;
        transaction.execute(
            "DELETE FROM seen_withdrawals WHERE registry = ?1",
            [registry],
        )?;
        for withdrawal in withdrawals {
            transaction.execute(
                "INSERT INTO seen_withdrawals (registry, withdrawal) VALUES (?1, ?2)",
                [registry, withdrawal],
            )?;
        }
        Ok(transaction.commit()?)
    }

    /// Notes that a registry was just refreshed.
    pub fn touch_tap(&self, name: &str) -> Result<(), DbError> {
        self.connection.execute(
            "UPDATE taps SET updated_at = ?1 WHERE name = ?2",
            params![now(), name],
        )?;
        Ok(())
    }

    pub fn tap(&self, name: &str) -> Result<Option<Tap>, DbError> {
        Ok(self.select_taps("WHERE name = ?1", [name])?.pop())
    }

    /// Every registry added with `ferro tap add`, by name.
    pub fn taps(&self) -> Result<Vec<Tap>, DbError> {
        self.select_taps("ORDER BY name", [])
    }

    fn select_taps<P: rusqlite::Params>(
        &self,
        clause: &str,
        params: P,
    ) -> Result<Vec<Tap>, DbError> {
        let mut statement = self.connection.prepare(&format!(
            "SELECT name, kind, source, added_at, updated_at, key, signed_version, allow_builds, hosts,
                    declared_origin
             FROM taps {clause}"
        ))?;
        let taps = statement
            .query_map(params, |row| {
                let kind: String = row.get(1)?;
                Ok(Tap {
                    name: row.get(0)?,
                    kind: TapKind::parse(&kind).unwrap_or(TapKind::Local),
                    source: row.get(2)?,
                    added_at: row.get(3)?,
                    updated_at: row.get(4)?,
                    key: row.get(5)?,
                    signed_version: row.get::<_, i64>(6)?.max(0) as u64,
                    allow_builds: row.get(7)?,
                    hosts: row
                        .get::<_, Option<String>>(8)?
                        .map(|hosts| hosts.split(',').map(str::to_owned).collect()),
                    declared_origin: row.get(9)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(taps)
    }

    /// The installed packages that came from a registry.
    pub fn installed_from(&self, registry: &str) -> Result<Vec<String>, DbError> {
        self.column(
            "SELECT name FROM installed WHERE registry = ?1 ORDER BY name",
            registry,
        )
    }

    // ----- History -----------------------------------------------------------------------

    /// Opens a line of the history; returns its number.
    pub fn begin(&self, action: &str, package: &str, version: &str) -> Result<i64, DbError> {
        let (asked, number) = match self.batch.get() {
            Batch::None => (false, None),
            Batch::Asked => (true, None),
            Batch::Number(number) => (true, Some(number)),
        };
        self.connection.execute(
            "INSERT INTO transactions (action, package, version, status, started_at, batch)
             VALUES (?1, ?2, ?3, ?4, ?5, CASE WHEN ?6 THEN COALESCE(?7,
                     (SELECT COALESCE(MAX(batch), 0) + 1 FROM transactions)) END)",
            params![
                action,
                package,
                version,
                TransactionStatus::Started.as_str(),
                now(),
                asked,
                number
            ],
        )?;
        let id = self.connection.last_insert_rowid();
        if asked && number.is_none() {
            let sql = "SELECT batch FROM transactions WHERE id = ?1";
            let number = self.connection.query_row(sql, [id], |row| row.get(0))?;
            self.batch.set(Batch::Number(number));
        }
        Ok(id)
    }

    /// Opens a line of the history with what was there before it, both or none.
    pub fn begin_from(
        &mut self,
        action: &str,
        package: &str,
        version: &str,
        before: &str,
    ) -> Result<i64, DbError> {
        let run = |db: &Database, sql| db.connection.execute_batch(sql).map_err(DbError::from);
        self.within(|db| {
            run(db, BEFORE)?;
            let id = db.begin(action, package, version)?;
            let sql = "INSERT OR REPLACE INTO homebrew_before (operation, state) VALUES (?1, ?2)";
            db.connection.execute(sql, params![id, before])?;
            Ok(id)
        })
    }

    /// What was there before an operation, when it was kept.
    pub fn before(&self, id: i64) -> Result<Option<String>, DbError> {
        if !self.has_table("homebrew_before")? {
            return Ok(None);
        }
        let sql = "SELECT state FROM homebrew_before WHERE operation = ?1";
        let state = self.connection.query_row(sql, [id], |row| row.get(0));
        Ok(state.optional()?)
    }

    /// Closes a line of the history.
    pub fn finish(
        &self,
        id: i64,
        status: TransactionStatus,
        detail: Option<&str>,
    ) -> Result<(), DbError> {
        self.connection.execute(
            "UPDATE transactions SET status = ?1, finished_at = ?2, detail = ?3 WHERE id = ?4",
            params![status.as_str(), now(), detail, id],
        )?;
        Ok(())
    }

    /// Closes the operations that never finished (FERRO was interrupted) as failed;
    /// returns how many there were. Not those in `open`, which are still to be put right.
    pub fn close_interrupted(&self, open: &[i64]) -> Result<usize, DbError> {
        let mut closed = 0;
        for record in self.interrupted()? {
            if !open.contains(&record.id) {
                let detail = "interrupted: FERRO stopped before the end";
                self.finish(record.id, TransactionStatus::Failed, Some(detail))?;
                closed += 1;
            }
        }
        Ok(closed)
    }

    /// The operations that never finished.
    pub fn interrupted(&self) -> Result<Vec<TransactionRecord>, DbError> {
        Ok(self
            .history(u32::MAX)?
            .into_iter()
            .filter(|record| record.status == TransactionStatus::Started)
            .collect())
    }

    /// Keeps what an operation changed, to undo it later.
    pub fn set_snapshot(&self, id: i64, snapshot: &Snapshot) -> Result<(), DbError> {
        let previous = snapshot.previous.as_ref();
        self.connection.execute(
            "UPDATE transactions SET registry = ?1, explicit = ?2, formula = ?3,
                    previous_version = ?4, previous_registry = ?5, previous_explicit = ?6,
                    previous_formula = ?7
             WHERE id = ?8",
            params![
                snapshot.package.registry,
                snapshot.package.explicit,
                signed_text(&snapshot.package),
                previous.map(|p| &p.version),
                previous.map(|p| &p.registry),
                previous.map(|p| p.explicit),
                previous.and_then(signed_text),
                id
            ],
        )?;
        Ok(())
    }

    /// What an operation changed; `None` when it was not kept (FERRO 0.3 or older).
    pub fn snapshot(&self, id: i64) -> Result<Option<Snapshot>, DbError> {
        Ok(self
            .connection
            .query_row(
                "SELECT version, registry, explicit, formula, previous_version, previous_registry,
                        previous_explicit, previous_formula
                 FROM transactions WHERE id = ?1 AND registry IS NOT NULL",
                [id],
                |row| {
                    let previous_version: Option<String> = row.get(4)?;
                    let (formula, signed_by, built) = state_in(row.get(3)?);
                    let (previous_formula, previous_signer, was) = state_in(row.get(7)?);
                    Ok(Snapshot {
                        package: PackageState {
                            version: row.get(0)?,
                            registry: row.get(1)?,
                            explicit: row.get(2)?,
                            formula,
                            signed_by,
                            built,
                        },
                        previous: match previous_version {
                            Some(version) => Some(PackageState {
                                version,
                                registry: row.get(5)?,
                                explicit: row.get(6)?,
                                formula: previous_formula,
                                signed_by: previous_signer,
                                built: was,
                            }),
                            None => None,
                        },
                    })
                },
            )
            .optional()?)
    }

    /// The versions of `name` that the finished operations installed or removed, the most
    /// recent first, as each was then.
    pub fn states_of(&self, name: &str) -> Result<Vec<PackageState>, DbError> {
        let done = TransactionStatus::Committed.as_str();
        let clause = "WHERE package = ?1 AND status = ?2 ORDER BY id DESC";
        let mut states = Vec::new();
        for record in self.select_transactions(clause, [name, done])? {
            states.extend(self.snapshot(record.id)?.map(|snapshot| snapshot.package));
        }
        Ok(states)
    }

    /// Records that `by` (a rollback) undid `id`, and what it undid.
    pub fn mark_reverted(&self, id: i64, by: i64) -> Result<(), DbError> {
        self.connection.execute(
            "UPDATE transactions SET reverted_by = ?1 WHERE id = ?2",
            params![by, id],
        )?;
        self.connection.execute(
            "UPDATE transactions SET reverts = ?1 WHERE id = ?2",
            params![id, by],
        )?;
        Ok(())
    }

    /// Records that nothing is left to undo of `id` since `by`, which did not undo it itself.
    pub fn mark_settled(&self, id: i64, by: i64) -> Result<(), DbError> {
        let sql = "UPDATE transactions SET reverted_by = ?1 WHERE id = ?2";
        self.connection.execute(sql, params![by, id])?;
        Ok(())
    }

    /// Says that operation `by` is a part of undoing `id`, and does not undo it itself.
    pub fn mark_part(&self, id: i64, by: i64) -> Result<(), DbError> {
        let sql = "UPDATE transactions SET reverts = ?1 WHERE id = ?2";
        self.connection.execute(sql, params![id, by])?;
        Ok(())
    }

    /// Forgets the snapshot of an operation that changed nothing in the end, and that it
    /// undid another.
    pub fn clear_snapshot(&self, id: i64) -> Result<(), DbError> {
        self.connection.execute(
            "UPDATE transactions SET reverted_by = NULL WHERE reverted_by = ?1",
            [id],
        )?;
        self.connection.execute(
            "UPDATE transactions SET registry = NULL, explicit = NULL, formula = NULL,
                    previous_version = NULL, previous_registry = NULL,
                    previous_explicit = NULL, previous_formula = NULL, reverts = NULL
             WHERE id = ?1",
            [id],
        )?;
        Ok(())
    }

    /// One operation of the history.
    pub fn transaction(&self, id: i64) -> Result<Option<TransactionRecord>, DbError> {
        Ok(self.select_transactions("WHERE id = ?1", [id])?.pop())
    }

    /// Puts a package in quarantine (replacing an earlier record of it).
    pub fn quarantine_add(&self, record: &QuarantineRecord) -> Result<(), DbError> {
        self.connection.execute(
            "INSERT OR REPLACE INTO quarantine (name, version, at, reason, modes, links, report)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                record.name,
                record.version,
                record.at,
                record.reason,
                record.modes,
                record.links,
                record.report
            ],
        )?;
        Ok(())
    }

    /// The quarantine of a package, if it is in quarantine.
    pub fn quarantine(&self, name: &str) -> Result<Option<QuarantineRecord>, DbError> {
        Ok(self.select_quarantine("WHERE name = ?1", [name])?.pop())
    }

    /// Every package in quarantine.
    pub fn quarantined(&self) -> Result<Vec<QuarantineRecord>, DbError> {
        self.select_quarantine("ORDER BY name", [])
    }

    /// Takes a package out of quarantine. Returns whether it was in.
    pub fn quarantine_remove(&self, name: &str) -> Result<bool, DbError> {
        Ok(self
            .connection
            .execute("DELETE FROM quarantine WHERE name = ?1", [name])?
            > 0)
    }

    fn select_quarantine<P: rusqlite::Params>(
        &self,
        clause: &str,
        params: P,
    ) -> Result<Vec<QuarantineRecord>, DbError> {
        let mut statement = self.connection.prepare(&format!(
            "SELECT name, version, at, reason, modes, links, report FROM quarantine {clause}"
        ))?;
        let records = statement
            .query_map(params, |row| {
                Ok(QuarantineRecord {
                    name: row.get(0)?,
                    version: row.get(1)?,
                    at: row.get(2)?,
                    reason: row.get(3)?,
                    modes: row.get(4)?,
                    links: row.get(5)?,
                    report: row.get(6)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(records)
    }

    /// Starts a batch: the operations begun until [`end_batch`](Self::end_batch) belong
    /// together. Goes on with the one already started.
    pub fn start_batch(&self) {
        if let Batch::None = self.batch.get() {
            self.batch.set(Batch::Asked);
        }
    }

    pub fn end_batch(&self) {
        self.batch.set(Batch::None);
    }

    /// The operations of a batch, most recent first.
    pub fn batch(&self, batch: i64) -> Result<Vec<TransactionRecord>, DbError> {
        self.select_transactions("WHERE batch = ?1 ORDER BY id DESC", [batch])
    }

    /// The batches of operations on Homebrew's packages of which some are undone, and not all.
    pub fn partly_reverted(&self) -> Result<Vec<i64>, DbError> {
        let mut statement = self.connection.prepare(
            "SELECT batch FROM transactions
             WHERE batch IS NOT NULL AND action LIKE 'brew-%' GROUP BY batch
             HAVING COUNT(reverted_by) BETWEEN 1 AND COUNT(*) - 1",
        )?;
        let batches = statement.query_map([], |row| row.get(0))?;
        Ok(batches.collect::<Result<_, _>>()?)
    }

    /// The last operations, most recent first.
    pub fn history(&self, limit: u32) -> Result<Vec<TransactionRecord>, DbError> {
        self.select_transactions("ORDER BY id DESC LIMIT ?1", [limit])
    }

    fn select_transactions<P: rusqlite::Params>(
        &self,
        clause: &str,
        params: P,
    ) -> Result<Vec<TransactionRecord>, DbError> {
        let mut statement = self.connection.prepare(&format!(
            "SELECT id, action, package, version, status, started_at, finished_at, detail,
                    previous_version, reverts, reverted_by, batch
             FROM transactions {clause}"
        ))?;
        let records = statement
            .query_map(params, |row| {
                let status: String = row.get(4)?;
                Ok(TransactionRecord {
                    id: row.get(0)?,
                    action: row.get(1)?,
                    package: row.get(2)?,
                    version: row.get(3)?,
                    status: TransactionStatus::parse(&status).unwrap_or(TransactionStatus::Failed),
                    started_at: row.get(5)?,
                    finished_at: row.get(6)?,
                    detail: row.get(7)?,
                    previous_version: row.get(8)?,
                    reverts: row.get(9)?,
                    reverted_by: row.get(10)?,
                    batch: row.get(11)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(records)
    }
}

#[cfg(test)]
mod turns;
/// `text` without what would start another line, or move the cursor of a terminal.
fn one_line(text: &str) -> String {
    if !text.contains(char::is_control) {
        return text.to_owned();
    }
    let words = text.split(|c: char| c.is_control() || c == ' ');
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    words.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(name: &str, bins: &[&str], dependencies: &[&str]) -> InstalledPackage {
        InstalledPackage {
            name: name.to_owned(),
            version: "1.0.0".to_owned(),
            description: format!("The {name} package"),
            license: Some("MIT".to_owned()),
            homepage: None,
            registry: "official".to_owned(),
            source_url: format!("https://example.org/{name}.tar.gz"),
            sha256: "0".repeat(64),
            explicit: true,
            installed_at: 1_795_896_300,
            bins: bins.iter().map(|b| (*b).to_owned()).collect(),
            dependencies: dependencies.iter().map(|d| (*d).to_owned()).collect(),
            formula: Some(format!("# formula of {name}")),
            built: false,
            signed_by: None,
            attestation: None,
            made_with: Some("{}".to_owned()),
            files: Vec::new(),
        }
    }

    #[test]
    fn packages_are_recorded_listed_and_forgotten() {
        let mut db = Database::in_memory().unwrap();
        assert_eq!(db.schema_version().unwrap(), MIGRATIONS.len() as u32);
        assert_eq!(db.check_integrity().unwrap(), Ok(()));
        assert!(db.all_installed().unwrap().is_empty());

        let mut ripgrep = package("ripgrep", &["rg"], &["pcre2"]);
        ripgrep.built = true;
        ripgrep.signed_by = Some("ed25519:abc".to_owned());
        ripgrep.files = vec![
            InstalledFile {
                path: "rg".to_owned(),
                digest: "1".repeat(64),
            },
            InstalledFile {
                path: "doc/rg.1".to_owned(),
                digest: "2".repeat(64),
            },
        ];
        db.record_installed(&ripgrep).unwrap();
        db.record_installed(&package("pcre2", &["pcre2grep", "pcre2test"], &[]))
            .unwrap();
        let files = db.files("ripgrep").unwrap();
        assert_eq!(
            files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
            ["doc/rg.1", "rg"]
        );
        // Files are read on their own: listing packages stays light.
        ripgrep.files = Vec::new();
        assert_eq!(db.installed("ripgrep").unwrap(), Some(ripgrep));
        assert_eq!(db.installed("nope").unwrap(), None);
        let names: Vec<String> = db
            .all_installed()
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert_eq!(names, ["pcre2", "ripgrep"]);
        assert_eq!(db.command_owner("rg").unwrap().as_deref(), Some("ripgrep"));
        assert_eq!(db.command_owner("grep").unwrap(), None);
        assert_eq!(db.dependents("pcre2").unwrap(), ["ripgrep"]);
        assert!(db.dependents("ripgrep").unwrap().is_empty());

        assert!(db.forget_installed("ripgrep").unwrap());
        assert!(!db.forget_installed("ripgrep").unwrap());
        // Its commands, dependencies and files went with it.
        assert_eq!(db.command_owner("rg").unwrap(), None);
        assert!(db.files("ripgrep").unwrap().is_empty());
        assert!(db.dependents("pcre2").unwrap().is_empty());
    }

    #[test]
    fn recording_again_replaces_and_commands_have_one_owner() {
        let mut db = Database::in_memory().unwrap();
        db.record_installed(&package("tool", &["tool", "old"], &[]))
            .unwrap();
        let mut newer = package("tool", &["tool"], &[]);
        newer.version = "2.0.0".to_owned();
        db.record_installed(&newer).unwrap();
        assert_eq!(db.installed("tool").unwrap(), Some(newer));
        assert_eq!(db.command_owner("old").unwrap(), None);

        // Another package cannot take a command that is owned: nothing is recorded.
        let error = db
            .record_installed(&package("other", &["tool"], &[]))
            .unwrap_err();
        assert!(matches!(error, DbError::Sql(_)));
        assert_eq!(db.installed("other").unwrap(), None);
    }

    #[test]
    fn the_history_keeps_every_operation() {
        let db = Database::in_memory().unwrap();
        let first = db.begin("install", "ripgrep", "16.0.0").unwrap();
        db.finish(first, TransactionStatus::Committed, None)
            .unwrap();
        let second = db.begin("install", "fd", "10.5.2").unwrap();
        db.finish(
            second,
            TransactionStatus::Failed,
            Some("integrity check failed"),
        )
        .unwrap();
        let third = db.begin("uninstall", "ripgrep", "16.0.0").unwrap();

        let history = db.history(10).unwrap();
        assert_eq!(
            history.iter().map(|r| r.id).collect::<Vec<_>>(),
            [third, second, first]
        );
        assert_eq!(history[0].status, TransactionStatus::Started);
        assert_eq!(history[0].finished_at, None);
        assert_eq!(history[1].status, TransactionStatus::Failed);
        assert_eq!(history[1].detail.as_deref(), Some("integrity check failed"));
        assert_eq!(history[2].status, TransactionStatus::Committed);
        assert!(history[2].finished_at.is_some());
        assert_eq!(db.history(1).unwrap().len(), 1);
    }

    #[test]
    fn pins_survive_a_reinstallation_and_go_when_released() {
        let mut db = Database::in_memory().unwrap();
        db.record_installed(&package("node", &["node"], &[]))
            .unwrap();
        assert_eq!(db.pinned("node").unwrap(), None);
        db.pin("node", "1.0.0").unwrap();
        db.pin("node", "1.0.0").unwrap();
        db.record_installed(&package("node", &["node"], &[]))
            .unwrap();
        assert_eq!(db.pinned("node").unwrap().as_deref(), Some("1.0.0"));
        db.pin("jq", "1.8.2").unwrap();
        let pins: Vec<String> = db.pins().unwrap().into_iter().map(|p| p.0).collect();
        assert_eq!(pins, ["jq", "node"]);
        assert!(db.unpin("node").unwrap());
        assert!(!db.unpin("node").unwrap());
        assert_eq!(db.pinned("node").unwrap(), None);
    }

    #[test]
    fn taps_are_recorded_refreshed_and_forgotten() {
        let mut db = Database::in_memory().unwrap();
        assert!(db.taps().unwrap().is_empty());
        db.add_tap(
            "community",
            TapKind::Git,
            "https://example.org/registry.git",
            Some("ed25519:abc"),
            3,
        )
        .unwrap();
        db.add_tap("mine", TapKind::Local, "/home/me/formulas", None, 0)
            .unwrap();
        assert!(
            db.add_tap("mine", TapKind::Local, "/elsewhere", None, 0)
                .is_err(),
            "names are unique"
        );
        let tap = db.tap("community").unwrap().unwrap();
        assert_eq!((tap.kind, tap.added_at), (TapKind::Git, tap.updated_at));
        assert_eq!(
            (tap.key.as_deref(), tap.signed_version),
            (Some("ed25519:abc"), 3)
        );
        // Versions kept side by side, with their files and formula.
        let mut kept = package("ripgrep", &["rg"], &[]);
        kept.version = "14.1.0".to_owned();
        kept.bins = vec!["rg@14.1.0".to_owned()];
        kept.formula = Some("schema = 1".to_owned());
        kept.files = vec![InstalledFile {
            path: "rg".to_owned(),
            digest: "abc".to_owned(),
        }];
        db.record_kept(&kept).unwrap();
        db.record_kept(&kept).unwrap();
        assert_eq!(db.kept("ripgrep", "14.1.0").unwrap(), Some(kept.clone()));
        assert_eq!(db.kept_versions("ripgrep").unwrap(), [kept.clone()]);
        assert_eq!(db.all_kept().unwrap().len(), 1);
        assert!(db.forget_kept("ripgrep", "14.1.0").unwrap());
        assert!(!db.forget_kept("ripgrep", "14.1.0").unwrap());
        assert!(db.kept_versions("ripgrep").unwrap().is_empty());
        // The versions of delegated manifests only go up, per registry.
        db.saw_delegation_version("community", "team", 3).unwrap();
        db.saw_delegation_version("community", "team", 1).unwrap();
        db.saw_delegation_version("community", "other", 2).unwrap();
        let seen = db.delegation_versions("community").unwrap();
        assert_eq!((seen["team"], seen["other"], seen.len()), (3, 2, 2));
        assert!(db.delegation_versions("mine").unwrap().is_empty());
        // The version seen only goes up.
        // The rotations that led to some keys say nothing of others.
        let some = |names: &[&str]| -> BTreeSet<String> {
            names.iter().map(|name| (*name).to_owned()).collect()
        };
        let known = |db: &Database, keys| db.tap_rotations("community", keys).unwrap();
        assert!(known(&db, "a").is_empty());
        db.saw_tap_rotations("community", "a", &some(&["1", "2"]))
            .unwrap();
        db.saw_tap_rotations("community", "a", &some(&["3"]))
            .unwrap();
        assert_eq!(known(&db, "a"), some(&["1", "2", "3"]));
        assert!(known(&db, "b").is_empty());
        db.saw_tap_rotations("community", "b", &some(&["4"]))
            .unwrap();
        assert_eq!(known(&db, "b"), some(&["4"]));
        db.saw_tap_version("community", 2).unwrap();
        assert_eq!(db.tap("community").unwrap().unwrap().signed_version, 3);
        db.saw_tap_version("community", 5).unwrap();
        assert_eq!(db.tap("community").unwrap().unwrap().signed_version, 5);
        assert_eq!(db.tap("mine").unwrap().unwrap().key, None);
        // Policies and keys change.
        let mine = db.tap("mine").unwrap().unwrap();
        assert!(mine.allow_builds && mine.hosts.is_none());
        let hosts = ["github.com".to_owned(), "example.org".to_owned()];
        db.set_tap_policy("mine", false, Some(&hosts), true)
            .unwrap();
        db.set_tap_key("mine", Some("ed25519:def")).unwrap();
        let mine = db.tap("mine").unwrap().unwrap();
        assert!(!mine.allow_builds && mine.declared_origin);
        assert_eq!(mine.hosts.as_deref(), Some(&hosts[..]));
        assert_eq!(mine.key.as_deref(), Some("ed25519:def"));
        db.set_tap_policy("mine", true, None, false).unwrap();
        assert_eq!(db.tap("mine").unwrap().unwrap().hosts, None);
        db.touch_tap("community").unwrap();
        let names: Vec<String> = db.taps().unwrap().into_iter().map(|t| t.name).collect();
        assert_eq!(names, ["community", "mine"]);

        let mut tool = package("tool", &["tool"], &[]);
        tool.registry = "community".to_owned();
        db.record_installed(&tool).unwrap();
        assert_eq!(db.installed_from("community").unwrap(), ["tool"]);
        assert!(db.installed_from("mine").unwrap().is_empty());

        assert!(db.remove_tap("mine").unwrap());
        assert!(!db.remove_tap("mine").unwrap());
        assert_eq!(db.tap("mine").unwrap(), None);
    }

    /// A version too high to be kept as it is does not become a negative one, which would
    /// be nothing seen; a negative one already there still is nothing seen.
    #[test]
    fn the_versions_seen_are_never_negative() {
        let db = Database::in_memory().unwrap();
        let last = i64::MAX as u64;
        db.add_tap("high", TapKind::Local, "/high", None, u64::MAX)
            .unwrap();
        db.add_tap("low", TapKind::Local, "/low", None, 1).unwrap();
        let seen = |name: &str| db.tap(name).unwrap().unwrap().signed_version;
        assert_eq!(seen("high"), last);
        db.connection
            .execute("UPDATE taps SET signed_version = -5 WHERE name = 'low'", [])
            .unwrap();
        assert_eq!(seen("low"), 0);
        db.saw_tap_version("low", 3).unwrap();
        assert_eq!(seen("low"), 3);
        db.saw_tap_version("low", last + 1).unwrap();
        assert_eq!(seen("low"), last);
        db.saw_delegation_version("low", "team", u64::MAX).unwrap();
        assert_eq!(db.delegation_versions("low").unwrap()["team"], last);
    }

    #[test]
    fn operations_keep_what_they_changed() {
        let mut db = Database::in_memory().unwrap();
        let installed = package("tool", &["tool"], &[]);
        db.record_installed(&installed).unwrap();
        assert_eq!(
            db.installed("tool").unwrap().unwrap().formula,
            installed.formula
        );

        let first = db.begin("install", "tool", "1.0.0").unwrap();
        assert_eq!(db.snapshot(first).unwrap(), None, "nothing kept yet");
        let snapshot = Snapshot {
            package: PackageState {
                version: "1.0.0".to_owned(),
                formula: Some("schema = 1\n".to_owned()),
                registry: "community".to_owned(),
                explicit: true,
                signed_by: Some("ed25519:ab (delegation `team` of ed25519:cd)".to_owned()),
                built: true,
            },
            previous: Some(PackageState {
                version: "0.9.0".to_owned(),
                formula: None,
                registry: "community".to_owned(),
                explicit: false,
                signed_by: None,
                built: false,
            }),
        };
        db.set_snapshot(first, &snapshot).unwrap();
        assert_eq!(db.snapshot(first).unwrap(), Some(snapshot.clone()));
        // A formula cannot say itself who signed it.
        let mut forged = snapshot;
        forged.package.signed_by = None;
        forged.package.formula =
            Some("description = '''\n# signed by ed25519:ab\n'''\n".to_owned());
        db.set_snapshot(first, &forged).unwrap();
        assert_eq!(db.snapshot(first).unwrap(), Some(forged));
        assert_eq!(
            db.transaction(first)
                .unwrap()
                .unwrap()
                .previous_version
                .as_deref(),
            Some("0.9.0")
        );

        let rollback = db.begin("uninstall", "tool", "1.0.0").unwrap();
        db.mark_reverted(first, rollback).unwrap();
        assert_eq!(
            db.transaction(first).unwrap().unwrap().reverted_by,
            Some(rollback)
        );
        assert_eq!(
            db.transaction(rollback).unwrap().unwrap().reverts,
            Some(first)
        );
        assert_eq!(db.transaction(99).unwrap(), None);
    }

    #[test]
    fn interrupted_operations_are_found_and_closed() {
        let db = Database::in_memory().unwrap();
        let done = db.begin("install", "a", "1.0.0").unwrap();
        db.finish(done, TransactionStatus::Committed, None).unwrap();
        db.begin("install", "b", "1.0.0").unwrap();
        assert_eq!(db.interrupted().unwrap().len(), 1);
        assert_eq!(db.close_interrupted(&[1, 2, 3, 4]).unwrap(), 0);
        assert_eq!(db.close_interrupted(&[]).unwrap(), 1);
        assert!(db.interrupted().unwrap().is_empty());
        let record = db.history(1).unwrap().remove(0);
        assert_eq!(record.status, TransactionStatus::Failed);
        assert!(record.detail.unwrap().contains("interrupted"));
        assert_eq!(db.close_interrupted(&[]).unwrap(), 0);
    }

    /// A database of an older schema is brought up to date, its data kept.
    /// Those of the versions that are here, whichever is in use.
    #[test]
    fn what_was_cloned_counts_while_it_is_installed() {
        let mut db = Database::in_memory().unwrap();
        let of = |files, bytes| Cloned { files, bytes };
        let jq = package("jq", &["jq"], &[]);
        db.record_installed(&jq).unwrap();
        // Read before anything was cloned, and nothing made for nothing.
        let (one, two) = (("jq", "1.0.0"), ("jq", "2.0.0"));
        db.record_cloned(1, one, Cloned::default()).unwrap();
        assert_eq!(db.cloned().unwrap(), Cloned::default());
        assert!(!db.has_table("cloned").unwrap());

        db.record_cloned(1, one, of(2, 5_000_000_000)).unwrap();
        db.record_cloned(2, ("gone", "1.0.0"), of(7, 7)).unwrap();
        db.record_cloned(3, two, of(1, 1)).unwrap();
        assert_eq!(db.cloned().unwrap(), of(2, 5_000_000_000));
        let mut other = jq.clone();
        other.version = "2.0.0".to_owned();
        db.record_kept(&other).unwrap();
        assert_eq!(db.cloned().unwrap(), of(3, 5_000_000_001));
        // Installed again, all of it written.
        db.record_cloned(4, one, Cloned::default()).unwrap();
        assert_eq!(db.cloned().unwrap(), of(1, 1));
        db.forget_kept("jq", "2.0.0").unwrap();
        assert_eq!(db.cloned().unwrap(), Cloned::default());
    }

    /// FERRO 0.34 to 0.40 opens a database that has it. What it installs again, in the same
    /// second too, or removes, does not count, though it says nothing of it.
    /// A table made when there is something to put in it: the schema stays that of before.
    #[test]
    fn what_was_withdrawn_is_remembered_by_registry() {
        let db = Database::in_memory().unwrap();
        let of = |all: &[&str]| all.iter().map(|&w| w.to_owned()).collect::<BTreeSet<_>>();
        db.saw_withdrawals("acme", &of(&[])).unwrap();
        assert!(db.seen_withdrawals().unwrap().is_empty());
        assert!(!db.has_table("seen_withdrawals").unwrap());
        db.saw_withdrawals("acme", &of(&["a", "b"])).unwrap();
        db.saw_withdrawals("other", &of(&["a"])).unwrap();
        db.saw_withdrawals("acme", &of(&["b", "c"])).unwrap();
        let seen = db.seen_withdrawals().unwrap();
        assert_eq!(
            (&seen["acme"], &seen["other"]),
            (&of(&["b", "c"]), &of(&["a"]))
        );
        db.saw_withdrawals("acme", &of(&[])).unwrap();
        assert_eq!(db.seen_withdrawals().unwrap().len(), 1);
        assert_eq!(db.schema_version().unwrap(), 13);
    }

    /// Several ferro started together note the same: each waits for the others.
    #[test]
    fn those_who_note_withdrawals_at_once_wait_for_each_other() {
        let path =
            std::env::temp_dir().join(format!("ferro-db-once-{}.sqlite", std::process::id()));
        let _ = std::fs::remove_file(&path);
        Database::open(&path).unwrap();
        let together = std::sync::Barrier::new(6);
        std::thread::scope(|scope| {
            for one in 0..6 {
                let (path, together) = (&path, &together);
                scope.spawn(move || {
                    let db = Database::open(path).unwrap();
                    // As long as a slow disk needs: whoever is refused at once does not wait.
                    let longest = std::time::Duration::from_secs(120);
                    db.connection.busy_timeout(longest).unwrap();
                    together.wait();
                    for round in 0..40 {
                        let what = BTreeSet::from([format!("{one} {round}")]);
                        db.saw_withdrawals("acme", &what).unwrap();
                    }
                });
            }
        });
        let seen = Database::open(&path).unwrap().seen_withdrawals().unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(seen["acme"].len(), 1);
    }

    #[test]
    fn what_was_cloned_does_not_outlive_what_an_older_one_does() {
        let mut db = Database::in_memory().unwrap();
        let begin = |db: &Database, action, name| db.begin(action, name, "1.0.0").unwrap();
        let end = |db: &Database, id, status| db.finish(id, status, None).unwrap();
        for name in ["again", "beside", "removed", "failed", "other"] {
            let id = begin(&db, "install", name);
            db.record_installed(&package(name, &[], &[])).unwrap();
            let cloned = Cloned { files: 1, bytes: 1 };
            db.record_cloned(id, (name, "1.0.0"), cloned).unwrap();
            end(&db, id, TransactionStatus::Committed);
        }
        assert_eq!(db.schema_version().unwrap(), 13);
        assert_eq!(db.cloned().unwrap().files, 5);

        let id = begin(&db, "install", "again");
        end(&db, id, TransactionStatus::Committed);
        assert_eq!(db.cloned().unwrap().files, 4);
        let id = begin(&db, "keep", "beside");
        end(&db, id, TransactionStatus::Committed);
        assert_eq!(db.cloned().unwrap().files, 3);
        db.forget_installed("removed").unwrap();
        assert_eq!(db.cloned().unwrap().files, 2);
        // The files are still those of before.
        let id = begin(&db, "install", "failed");
        end(&db, id, TransactionStatus::Failed);
        let id = db.begin("install", "other", "2.0.0").unwrap();
        end(&db, id, TransactionStatus::Committed);
        begin(&db, "switch", "other");
        assert_eq!(db.cloned().unwrap().files, 2);
    }

    #[test]
    fn what_was_there_before_an_operation_is_kept_with_it() {
        let mut db = Database::in_memory().unwrap();
        let old = db.begin("brew-upgrade", "jq", "1.8").unwrap();
        assert_eq!(db.before(old).unwrap(), None);
        db.start_batch();
        let id = db.begin_from("brew-upgrade", "jq", "1.9", "1.8").unwrap();
        let other = db.begin_from("brew-install", "tree", "2", "none").unwrap();
        assert_eq!(db.before(id).unwrap().as_deref(), Some("1.8"));
        assert_eq!(db.before(other).unwrap().as_deref(), Some("none"));
        assert_eq!(db.before(old).unwrap(), None);
        let batch = db.transaction(id).unwrap().unwrap().batch.unwrap();
        assert_eq!(db.batch(batch).unwrap().len(), 2);
        // An older FERRO opens it all the same.
        assert_eq!(db.schema_version().unwrap(), 13);
    }

    #[test]
    fn an_older_database_is_upgraded() {
        let path = std::env::temp_dir().join(format!("ferro-db-old-{}.sqlite", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let connection = Connection::open(&path).unwrap();
            connection.execute_batch(MIGRATIONS[0]).unwrap();
            connection.pragma_update(None, "user_version", 1).unwrap();
            connection
                .execute(
                    "INSERT INTO installed VALUES ('jq', '1.8.2', 'JSON', NULL, NULL, 'official', 'https://x', 'abc', 1, 0)",
                    [],
                )
                .unwrap();
        }
        let db = Database::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), MIGRATIONS.len() as u32);
        assert!(db.installed("jq").unwrap().is_some());
        db.pin("jq", "1.8.2").unwrap();
        std::fs::remove_file(&path).unwrap();
    }

    /// With its journal, which stays there, empty.
    fn remove(path: &Path) {
        let _ = std::fs::remove_file(path.with_extension("sqlite-journal"));
        let _ = std::fs::remove_file(path);
    }

    /// A database as the first FERRO made them, with a package.
    fn first(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("ferro-db-{name}-{}.sqlite", std::process::id()));
        remove(&path);
        let connection = Connection::open(&path).unwrap();
        connection.execute_batch(MIGRATIONS[0]).unwrap();
        connection.pragma_update(None, "user_version", 1).unwrap();
        let sql = "INSERT INTO installed VALUES ('jq', '1.8.2', 'JSON', NULL, NULL, 'official',
                                                 'https://x', 'abc', 1, 0)";
        connection.execute(sql, []).unwrap();
        path
    }

    #[test]
    fn several_can_upgrade_a_database_at_once() {
        for new in [false, true] {
            let path = first(&format!("once-{new}"));
            if new {
                std::fs::remove_file(&path).unwrap();
            }
            let start = std::sync::Barrier::new(16);
            std::thread::scope(|scope| {
                let open = || {
                    start.wait();
                    let db = Database::open(&path).unwrap();
                    assert_eq!(db.schema_version().unwrap(), SCHEMA);
                    assert_eq!(db.installed("jq").unwrap().is_some(), !new);
                };
                let all: Vec<_> = (0..16).map(|_| scope.spawn(open)).collect();
                all.into_iter().for_each(|one| one.join().unwrap());
            });
            remove(&path);
        }
    }

    /// On a full disk, or where nothing can be written.
    #[test]
    fn a_database_that_cannot_be_upgraded_is_read() {
        let path = first("read-only");
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY;
        let connection = Connection::open_with_flags(&path, flags).unwrap();
        let mut db = Database::prepare(connection, Some(&path)).unwrap();
        db.start_batch();
        assert!(db.behind().is_some());
        assert_eq!(db.installed("jq").unwrap().unwrap().version, "1.8.2");
        assert!(db.quarantined().unwrap().is_empty());
        // Nothing is recorded in the copy, where it would be lost.
        assert!(db.pin("jq", "1.8.2").is_err() && db.begin("install", "a", "1").is_err());
        assert_eq!(Database::schema_at(&path), Some(1));
        db.catch_up();
        assert!(db.behind().is_none());
        db.pin("jq", "1.8.2").unwrap();
        let id = db.begin("install", "a", "1").unwrap();
        assert!(db.transaction(id).unwrap().unwrap().batch.is_some());
        assert_eq!(Database::schema_at(&path), Some(SCHEMA));
        remove(&path);
    }

    /// A FERRO of 0.34 to 0.40 opens what this one wrote, and this one what they wrote.
    #[test]
    fn what_a_package_was_built_with_does_not_keep_older_ones_out() {
        let mut db = Database::in_memory().unwrap();
        // Read before anything has it.
        assert!(!has_made_with(&db.connection).unwrap());
        let mut plain = package("plain", &[], &[]);
        plain.made_with = None;
        db.record_installed(&plain).unwrap();
        assert_eq!(db.installed("plain").unwrap(), Some(plain));
        assert!(!has_made_with(&db.connection).unwrap());
        let built = package("built", &[], &[]);
        db.record_installed(&built).unwrap();
        assert_eq!(db.installed("built").unwrap(), Some(built));
        assert_eq!(db.schema_version().unwrap(), 13);
        // What 0.40 does to install a package again: what it was built with is not that
        // of the former one.
        let older = "DELETE FROM installed WHERE name = 'built';
            INSERT INTO installed (name, version, description, license, homepage, registry,
                                   source_url, sha256, explicit, installed_at, formula, built,
                                   signed_by, attestation)
            VALUES ('built', '2.0.0', '', NULL, NULL, 'x', '', '', 1, 0, NULL, 1, NULL, NULL)";
        db.connection.execute_batch(older).unwrap();
        assert_eq!(db.installed("built").unwrap().unwrap().made_with, None);
    }

    /// Two commands started together, that change something one after the other.
    #[test]
    fn a_batch_is_the_operations_of_one_command() {
        let path = first("batch");
        let (one, other) = (
            Database::open(&path).unwrap(),
            Database::open(&path).unwrap(),
        );
        one.start_batch();
        other.start_batch();
        let begun = |db: &Database| {
            let id = db.begin("install", "a", "1").unwrap();
            db.transaction(id).unwrap().unwrap().batch
        };
        let (first, second) = (begun(&one), begun(&other));
        assert!(first.is_some() && second.is_some() && first != second);
        assert_eq!((begun(&one), begun(&other)), (first, second));
        one.end_batch();
        assert_eq!(begun(&one), None);
        remove(&path);
    }

    #[test]
    fn a_database_survives_being_reopened_and_refuses_the_future() {
        let path = std::env::temp_dir().join(format!("ferro-db-{}.sqlite", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let mut db = Database::open(&path).unwrap();
            db.record_installed(&package("jq", &["jq"], &[])).unwrap();
        }
        {
            let db = Database::open(&path).unwrap();
            assert!(db.installed("jq").unwrap().is_some());
            db.connection
                .pragma_update(None, "user_version", 99)
                .unwrap();
        }
        assert!(matches!(
            Database::open(&path),
            Err(DbError::Newer { found: 99, .. })
        ));
        std::fs::remove_file(&path).unwrap();
        assert!(matches!(
            Database::open(Path::new("/nonexistent/dir/ferro.sqlite")),
            Err(DbError::Open { .. })
        ));
    }

    #[test]
    fn several_changes_are_recorded_together_or_not_at_all() {
        let mut db = Database::in_memory().unwrap();
        let asked = |db: &Database| -> bool {
            let ask = |row: &rusqlite::Row<'_>| row.get(0);
            db.connection
                .pragma_query_value(None, "fullfsync", ask)
                .unwrap()
        };
        let work = |db: &mut Database, good: bool| {
            db.together(|db| {
                // What macOS needs for the disk itself to be asked.
                assert!(asked(db));
                db.pin("tool", "1.0.0")?;
                db.begin("install", "tool", "1.0.0")?;
                match good {
                    true => Ok(()),
                    false => Err(DbError::Corrupt("no".into())),
                }
            })
        };
        assert!(work(&mut db, false).is_err());
        assert!(!asked(&db));
        assert_eq!(db.pinned("tool").unwrap(), None);
        assert!(db.interrupted().unwrap().is_empty());
        work(&mut db, true).unwrap();
        assert_eq!(db.pinned("tool").unwrap().as_deref(), Some("1.0.0"));
        assert_eq!(db.interrupted().unwrap().len(), 1);
    }
}
