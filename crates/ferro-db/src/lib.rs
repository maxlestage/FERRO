//! The local state, in SQLite: which packages are installed, which commands they
//! own, what they depend on, and the history of operations.
//!
//! The schema is versioned (`PRAGMA user_version`) and upgraded step by step when a
//! newer FERRO opens an older database.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use ferro_model::{
    InstalledFile, InstalledPackage, PackageState, Snapshot, Tap, TapKind, TransactionRecord,
    TransactionStatus,
};
use rusqlite::{Connection, OptionalExtension, params};

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("cannot open the database {path}: {source}")]
    Open {
        path: String,
        #[source]
        source: rusqlite::Error,
    },
    #[error("the database was written by a newer FERRO (schema {found}, this one knows {known})")]
    Newer { found: u32, known: u32 },
    #[error("database error: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("the database holds something it cannot read: {0}")]
    Corrupt(String),
}

/// One step per version of the schema: step `n` brings a database to version `n + 1`.
const MIGRATIONS: [&str; 15] = [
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
    "
    -- What a package built from source was built with (JSON: the system, the tools and
    -- their versions, the variables that count), to compare it with another build.
    ALTER TABLE installed ADD COLUMN made_with TEXT;
",
    "
    -- What an installation cloned from files that were on the disk already, instead of
    -- writing it. The version may be in use or kept: the row is of its files, not of
    -- its record, and counts for nothing once it is neither.
    CREATE TABLE cloned (
        name    TEXT NOT NULL,
        version TEXT NOT NULL,
        files   INTEGER NOT NULL,
        bytes   INTEGER NOT NULL,
        PRIMARY KEY (name, version)
    );
",
];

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
    batch: std::cell::Cell<Option<i64>>,
}

impl Database {
    /// Opens the database, creating or upgrading it as needed.
    pub fn open(path: &Path) -> Result<Self, DbError> {
        let connection = Connection::open(path).map_err(|source| DbError::Open {
            path: path.display().to_string(),
            source,
        })?;
        Database::prepare(connection)
    }

    /// A database that lives in memory (tests).
    pub fn in_memory() -> Result<Self, DbError> {
        Database::prepare(Connection::open_in_memory()?)
    }

    fn prepare(mut connection: Connection) -> Result<Self, DbError> {
        connection.pragma_update(None, "foreign_keys", true)?;
        // Its journal emptied and not removed: a removal that a power cut takes back
        // would undo what was just recorded.
        connection.pragma_update_and_check(None, "journal_mode", "TRUNCATE", |_| Ok(()))?;
        let version: u32 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        let known = MIGRATIONS.len() as u32;
        if version > known {
            return Err(DbError::Newer {
                found: version,
                known,
            });
        }
        for (index, migration) in MIGRATIONS.iter().enumerate().skip(version as usize) {
            let transaction = connection.transaction()?;
            transaction.execute_batch(migration)?;
            transaction.pragma_update(None, "user_version", index as u32 + 1)?;
            transaction.commit()?;
        }
        Ok(Database {
            connection,
            batch: std::cell::Cell::new(None),
        })
    }

    pub fn schema_version(&self) -> Result<u32, DbError> {
        Ok(self
            .connection
            .pragma_query_value(None, "user_version", |row| row.get(0))?)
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
        run(self, "PRAGMA fullfsync = 1; SAVEPOINT together")?;
        let result = self.within(work);
        run(self, "PRAGMA fullfsync = 0")?;
        result
    }

    fn within<T, E: From<DbError>>(
        &mut self,
        work: impl FnOnce(&mut Database) -> Result<T, E>,
    ) -> Result<T, E> {
        let run = |db: &Database, sql| db.connection.execute_batch(sql).map_err(DbError::from);
        let result = work(self);
        let end = match &result {
            Ok(_) => "RELEASE together",
            Err(_) => "ROLLBACK TO together; RELEASE together",
        };
        if let Err(error) = run(self, end) {
            let _ = run(self, "ROLLBACK");
            result?;
            return Err(error.into());
        }
        result
    }

    // ----- Installed packages ----------------------------------------------------------

    /// Records what the installation of a version cloned.
    pub fn record_cloned(&self, name: &str, version: &str, cloned: Cloned) -> Result<(), DbError> {
        self.connection.execute(
            "INSERT OR REPLACE INTO cloned (name, version, files, bytes) VALUES (?1, ?2, ?3, ?4)",
            params![
                name,
                version,
                cloned.files.cast_signed(),
                cloned.bytes.cast_signed()
            ],
        )?;
        Ok(())
    }

    /// What was cloned when the versions that are here, in use or kept, were installed.
    pub fn cloned(&self) -> Result<Cloned, DbError> {
        Ok(self.connection.query_row(
            "SELECT COALESCE(SUM(files), 0), COALESCE(SUM(bytes), 0) FROM cloned
             WHERE (name, version) IN (SELECT name, version FROM installed
                                       UNION SELECT name, version FROM kept_versions)",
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

    /// Records a package, replacing what was recorded under the same name.
    pub fn record_installed(&mut self, package: &InstalledPackage) -> Result<(), DbError> {
        let transaction = self.connection.savepoint()?;
        transaction.execute("DELETE FROM installed WHERE name = ?1", [&package.name])?;
        transaction.execute(
            "INSERT INTO installed (name, version, description, license, homepage, registry,
                                    source_url, sha256, explicit, installed_at, formula,
                                    built, signed_by, attestation, made_with)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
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
                package.made_with,
            ],
        )?;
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

    fn select_installed<P: rusqlite::Params>(
        &self,
        clause: &str,
        params: P,
    ) -> Result<Vec<InstalledPackage>, DbError> {
        let mut statement = self.connection.prepare(&format!(
            "SELECT name, version, description, license, homepage, registry, source_url,
                    sha256, explicit, installed_at, formula, built, signed_by,
                    attestation, made_with
             FROM installed {clause}"
        ))?;
        let mut packages = statement
            .query_map(params, |row| {
                Ok(InstalledPackage {
                    name: row.get(0)?,
                    version: row.get(1)?,
                    description: row.get(2)?,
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

    /// The installed packages that need `name`.
    pub fn dependents(&self, name: &str) -> Result<Vec<String>, DbError> {
        self.column(
            "SELECT package FROM dependencies WHERE dependency = ?1 ORDER BY package",
            name,
        )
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
            params![name, kind.as_str(), source, at, key, version as i64],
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
            params![version as i64, name],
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
            params![tap, name, version as i64],
        )?;
        Ok(())
    }

    /// Forgets a registry; `false` when it was not recorded.
    pub fn remove_tap(&self, name: &str) -> Result<bool, DbError> {
        self.connection
            .execute("DELETE FROM tap_delegations WHERE tap = ?1", [name])?;
        Ok(self
            .connection
            .execute("DELETE FROM taps WHERE name = ?1", [name])?
            > 0)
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
        self.connection.execute(
            "INSERT INTO transactions (action, package, version, status, started_at, batch)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                action,
                package,
                version,
                TransactionStatus::Started.as_str(),
                now(),
                self.batch.get()
            ],
        )?;
        Ok(self.connection.last_insert_rowid())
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
                snapshot.package.formula,
                previous.map(|p| &p.version),
                previous.map(|p| &p.registry),
                previous.map(|p| p.explicit),
                previous.and_then(|p| p.formula.as_ref()),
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
                    Ok(Snapshot {
                        package: PackageState {
                            version: row.get(0)?,
                            registry: row.get(1)?,
                            explicit: row.get(2)?,
                            formula: row.get(3)?,
                        },
                        previous: match previous_version {
                            Some(version) => Some(PackageState {
                                version,
                                registry: row.get(5)?,
                                explicit: row.get(6)?,
                                formula: row.get(7)?,
                            }),
                            None => None,
                        },
                    })
                },
            )
            .optional()?)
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

    /// Starts a batch: the operations begun until [`end_batch`](Self::end_batch)
    /// belong to it. Returns its number. A batch already started goes on.
    pub fn start_batch(&self) -> Result<i64, DbError> {
        if let Some(batch) = self.batch.get() {
            return Ok(batch);
        }
        let next: i64 = self.connection.query_row(
            "SELECT COALESCE(MAX(batch), 0) + 1 FROM transactions",
            [],
            |row| row.get(0),
        )?;
        self.batch.set(Some(next));
        Ok(next)
    }

    pub fn end_batch(&self) {
        self.batch.set(None);
    }

    /// The operations of a batch, most recent first.
    pub fn batch(&self, batch: i64) -> Result<Vec<TransactionRecord>, DbError> {
        self.select_transactions("WHERE batch = ?1 ORDER BY id DESC", [batch])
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
                formula: Some("schema = 1".to_owned()),
                registry: "official".to_owned(),
                explicit: true,
            },
            previous: Some(PackageState {
                version: "0.9.0".to_owned(),
                formula: None,
                registry: "community".to_owned(),
                explicit: false,
            }),
        };
        db.set_snapshot(first, &snapshot).unwrap();
        assert_eq!(db.snapshot(first).unwrap(), Some(snapshot));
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
        assert_eq!(db.cloned().unwrap(), Cloned::default());
        let of = |files, bytes| Cloned { files, bytes };
        let jq = package("jq", &["jq"], &[]);
        db.record_installed(&jq).unwrap();
        db.record_cloned("jq", "1.0.0", of(2, 5_000_000_000))
            .unwrap();
        db.record_cloned("gone", "1.0.0", of(7, 7)).unwrap();
        let mut other = jq.clone();
        other.version = "2.0.0".to_owned();
        db.record_cloned("jq", "2.0.0", of(1, 1)).unwrap();
        assert_eq!(db.cloned().unwrap(), of(2, 5_000_000_000));
        db.record_kept(&other).unwrap();
        assert_eq!(db.cloned().unwrap(), of(3, 5_000_000_001));
        // Installed again, all of it written.
        db.record_cloned("jq", "1.0.0", Cloned::default()).unwrap();
        assert_eq!(db.cloned().unwrap(), of(1, 1));
        db.forget_kept("jq", "2.0.0").unwrap();
        assert_eq!(db.cloned().unwrap(), Cloned::default());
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
