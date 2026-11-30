use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, TransactionBehavior};
use std::env;
use std::fs::{self, DirBuilder};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::transcript::ThreadSummary;

const APPLICATION_ID: i32 = i32::from_be_bytes(*b"CNSG");
const SCHEMA_VERSION: i32 = 1;
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

#[allow(dead_code, reason = "entry point for loading user configuration")]
pub(crate) fn config_dir() -> Result<PathBuf> {
    app_dir("XDG_CONFIG_HOME", ".config")
}

fn database_path() -> Result<PathBuf> {
    Ok(app_dir("XDG_STATE_HOME", ".local/state")?.join("state.sqlite3"))
}

fn app_dir(variable: &str, home_relative: &str) -> Result<PathBuf> {
    if let Some(base) = absolute_env_path(variable) {
        return Ok(base.join("consign"));
    }
    let home = absolute_env_path("HOME")
        .with_context(|| format!("set {variable} or HOME to an absolute path"))?;
    Ok(home.join(home_relative).join("consign"))
}

fn absolute_env_path(variable: &str) -> Option<PathBuf> {
    env::var_os(variable)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

pub(crate) fn open_local() -> Result<Connection> {
    let database = database_path()?;
    open(&database).with_context(|| format!("open Consign state at {}", database.display()))
}

pub(crate) fn record_native_threads(
    connection: &mut Connection,
    harness: &str,
    threads: &[ThreadSummary],
    observed_at_ms: i64,
) -> Result<()> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    {
        let mut upsert = transaction.prepare(
            "INSERT INTO native_threads (harness, session_id, cwd, modified_at_ms, last_seen_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (harness, session_id) DO UPDATE SET
                 cwd = excluded.cwd,
                 modified_at_ms = excluded.modified_at_ms,
                 last_seen_at_ms = excluded.last_seen_at_ms
             WHERE excluded.last_seen_at_ms >= native_threads.last_seen_at_ms",
        )?;
        for thread in threads {
            upsert.execute(rusqlite::params![
                harness,
                thread.session_id,
                thread.cwd,
                i64::try_from(thread.modified_at_ms)?,
                observed_at_ms,
            ])?;
        }
    }
    transaction.commit()?;
    Ok(())
}

fn open(database: &Path) -> Result<Connection> {
    let directory = database
        .parent()
        .context("state database needs a parent directory")?;
    create_state_directory(directory)?;

    let mut connection = Connection::open_with_flags(
        database,
        OpenFlags::default() | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    connection.busy_timeout(BUSY_TIMEOUT)?;
    connection.pragma_update(None, "foreign_keys", true)?;
    migrate(&mut connection)?;
    let mode: String = connection.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
    ensure!(
        mode.eq_ignore_ascii_case("wal"),
        "could not enable WAL mode"
    );
    Ok(connection)
}

fn create_state_directory(path: &Path) -> Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    let metadata = fs::symlink_metadata(path)?;
    ensure!(metadata.is_dir(), "{} must be a directory", path.display());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            metadata.permissions().mode() & 0o777 == 0o700,
            "{} must have permissions 0700",
            path.display()
        );
    }
    Ok(())
}

fn migrate(connection: &mut Connection) -> Result<()> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let application_id: i32 =
        transaction.pragma_query_value(None, "application_id", |row| row.get(0))?;
    let version: i32 = transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;

    match (application_id, version) {
        (0, 0) => {
            let has_schema: bool = transaction.query_row(
                "SELECT EXISTS (SELECT 1 FROM sqlite_schema)",
                [],
                |row| row.get(0),
            )?;
            ensure!(!has_schema, "database is not a Consign state database");
            transaction.execute_batch(
                "CREATE TABLE native_threads (
                     harness TEXT NOT NULL,
                     session_id TEXT NOT NULL,
                     cwd TEXT,
                     modified_at_ms INTEGER NOT NULL,
                     last_seen_at_ms INTEGER NOT NULL,
                     PRIMARY KEY (harness, session_id)
                 ) WITHOUT ROWID",
            )?;
            transaction.execute_batch(
                "CREATE TABLE indexed_threads (
                     harness TEXT NOT NULL,
                     session_id TEXT NOT NULL,
                     revision INTEGER NOT NULL,
                     checkpoint TEXT,
                     PRIMARY KEY (harness, session_id)
                 ) WITHOUT ROWID;
                 CREATE TABLE thread_mentions (
                     target_url TEXT NOT NULL,
                     source_input_url TEXT NOT NULL,
                     source_harness TEXT NOT NULL,
                     source_session_id TEXT NOT NULL,
                     PRIMARY KEY (target_url, source_input_url),
                     FOREIGN KEY (source_harness, source_session_id)
                         REFERENCES indexed_threads (harness, session_id)
                 ) WITHOUT ROWID;
                 CREATE INDEX thread_mentions_by_source
                     ON thread_mentions (source_harness, source_session_id, source_input_url);",
            )?;
            transaction.pragma_update(None, "application_id", APPLICATION_ID)?;
            transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
        (APPLICATION_ID, SCHEMA_VERSION) => {}
        (APPLICATION_ID, _) => anyhow::bail!("unsupported Consign state schema version {version}"),
        _ => anyhow::bail!("database is not a Consign state database"),
    }
    transaction.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_creates_and_reopens_the_state_database() -> Result<()> {
        let root = tempfile::tempdir()?;
        let database = root.path().join("consign/state.sqlite3");

        drop(open(&database)?);
        let connection = open(&database)?;
        let version: i32 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        assert_eq!(version, SCHEMA_VERSION);
        let thread_count: i64 =
            connection.query_row("SELECT count(*) FROM native_threads", [], |row| row.get(0))?;
        assert_eq!(thread_count, 0);
        Ok(())
    }
}
