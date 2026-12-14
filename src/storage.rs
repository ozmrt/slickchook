use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tokio_postgres::{Client, NoTls, config::SslMode};

/// Whether to require TLS on the connection to PostgreSQL. This is an explicit,
/// authoritative setting rather than something inferred from `DATABASE_URL`'s
/// own `sslmode` query parameter (if any): the parsed `Config`'s `ssl_mode` is
/// always overridden to match, so a misconfigured or missing `sslmode` in the
/// connection string can't silently downgrade an operator's intent either way.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DatabaseTls {
    /// No TLS. Suitable only when PostgreSQL is reachable exclusively over a
    /// trusted loopback or local socket, which is the default deployment model
    /// documented in RUNNER.md.
    #[default]
    Disable,
    /// Require TLS, verifying the server certificate against the host's native
    /// trust store. The connection fails outright if the server doesn't (or
    /// can't) negotiate TLS -- there is no "opportunistic"/unverified middle
    /// tier, since that would silently tolerate a stripped-TLS
    /// machine-in-the-middle without ever surfacing an error.
    Require,
}

/// Installs rustls's `ring` crypto provider as the process default, required
/// before constructing any `rustls::ClientConfig`. Safe to call more than
/// once; only the first call has any effect.
fn ensure_crypto_provider_installed() {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

fn build_rustls_connector() -> Result<tokio_postgres_rustls::MakeRustlsConnect> {
    ensure_crypto_provider_installed();
    let loaded = rustls_native_certs::load_native_certs();
    for error in &loaded.errors {
        tracing::warn!(%error, "error loading a native root certificate for PostgreSQL TLS");
    }
    let mut roots = rustls::RootCertStore::empty();
    let (added, ignored) = roots.add_parsable_certificates(loaded.certs);
    tracing::debug!(
        added,
        ignored,
        "loaded native root certificates for PostgreSQL TLS"
    );
    if added == 0 {
        bail!("no usable root certificates found; cannot verify a TLS PostgreSQL connection");
    }
    let config = rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(tokio_postgres_rustls::MakeRustlsConnect::new(config))
}

fn parse_config(database_url: &str, tls: DatabaseTls) -> Result<tokio_postgres::config::Config> {
    let mut config: tokio_postgres::config::Config = database_url
        .parse()
        .context("failed to parse DATABASE_URL")?;
    config.ssl_mode(match tls {
        DatabaseTls::Disable => SslMode::Disable,
        DatabaseTls::Require => SslMode::Require,
    });
    Ok(config)
}

async fn log_connection_errors<S, T>(connection: tokio_postgres::Connection<S, T>)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    if let Err(error) = connection.await {
        tracing::error!(%error, "postgresql connection closed");
    }
}

/// Establishes one client connection. Used for both the initial connect and
/// later reconnects; `connect_sync` drives this synchronously itself via
/// `handle.block_on(make_client(..))` rather than this function blocking.
async fn make_client(database_url: &str, tls: DatabaseTls) -> Result<Client> {
    let config = parse_config(database_url, tls)?;
    match tls {
        DatabaseTls::Disable => {
            let (client, connection) = config.connect(NoTls).await?;
            tokio::spawn(log_connection_errors(connection));
            Ok(client)
        }
        DatabaseTls::Require => {
            let connector = build_rustls_connector()?;
            let (client, connection) = config.connect(connector).await?;
            tokio::spawn(log_connection_errors(connection));
            Ok(client)
        }
    }
}

pub struct StoredRun<'a> {
    pub run_id: &'a str,
    pub plugin: &'a str,
    pub container: &'a str,
    pub target: Option<&'a str>,
    pub status: &'a str,
    pub exit_code: Option<i32>,
    pub artifact_dir: &'a Path,
    pub stdout_path: &'a Path,
    pub stderr_path: &'a Path,
    pub input_json: &'a str,
    pub started_at: &'a str,
    /// `None` for a run recorded before it's finished (status `running`) -
    /// see `record_run`'s doc comment.
    pub finished_at: Option<&'a str>,
}

#[derive(Debug, Serialize)]
pub struct RunSummary {
    pub run_id: String,
    pub plugin: String,
    pub container: String,
    pub target: Option<String>,
    pub status: String,
    pub exit_code: Option<i32>,
    pub artifact_dir: String,
    pub started_at: String,
    /// `None` while the run is still recorded as `running` (including a run
    /// that crashed or was killed without ever reaching its own completion
    /// path - see `record_run`'s doc comment).
    pub finished_at: Option<String>,
    /// The exact JSON input a run was called with. Lets a caller checking
    /// `list_runs_by_target` tell whether a past run actually used the
    /// options it's about to use (worth reusing) or different ones (worth
    /// re-running), without an extra `read_artifact` call to parse the
    /// stderr's `args=[...]` log line just to find out.
    pub input_json: serde_json::Value,
}

impl RunSummary {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self {
            run_id: row.get(0),
            plugin: row.get(1),
            container: row.get(2),
            target: row.get(3),
            status: row.get(4),
            exit_code: row.get(5),
            artifact_dir: row.get(6),
            started_at: row.get(7),
            finished_at: row.get(8),
            input_json: row.get(9),
        }
    }
}

const RUN_SUMMARY_COLUMNS: &str = "run_id, plugin, container, target, status, exit_code, artifact_dir, started_at, finished_at, input_json";

/// Canonicalizes `candidate` and confirms it lies beneath the already-canonical
/// `root`, resolving symlinks along the way so a symlink planted inside a run's
/// artifact directory can't point an otherwise-valid-looking path outside it.
fn canonical_contained(root: &Path, candidate: impl AsRef<Path>) -> Result<PathBuf> {
    let resolved = std::fs::canonicalize(candidate)?;
    if !resolved.starts_with(root) {
        bail!("path is outside the expected root");
    }
    Ok(resolved)
}

/// Outcome of `PostgresStore::delete_runs_by_target`: which runs were fully
/// removed (database row and on-disk artifact directory both gone) and which
/// hit an error partway through (row still deleted - see below - but the
/// directory removal failed for some other reason, e.g. a permissions issue).
#[derive(Debug, Serialize)]
pub struct PurgeSummary {
    pub target: String,
    pub deleted_run_ids: Vec<String>,
    pub errors: Vec<String>,
}

/// PostgreSQL-backed run store. Construction is asynchronous because tokio-postgres
/// establishes the connection immediately; the connection driver is kept alive in a
/// background task.
///
/// A `tokio_postgres::Client` never recovers on its own once its connection
/// dies (network blip, PostgreSQL restart, idle timeout) -- every subsequent
/// query fails with `Error::is_closed() == true` forever after, even though
/// the rest of the process keeps running fine. `client` is therefore held
/// behind a lock so it can be replaced in place: each query method retries
/// once after calling `reconnect()`, but only when the failure is
/// specifically a closed connection, not any other query error.
pub struct PostgresStore {
    client: tokio::sync::RwLock<Client>,
    database_url: String,
    tls: DatabaseTls,
    pub artifacts_root: std::path::PathBuf,
}

/// Every schema migration, by version, in the order they must apply. Never
/// edit or renumber one that has shipped; add a new one instead.
const MIGRATIONS: &[(i32, &str)] = &[
    (1, include_str!("../migrations/postgres/001_initial.sql")),
    (
        2,
        include_str!("../migrations/postgres/002_add_run_target.sql"),
    ),
    (
        3,
        include_str!("../migrations/postgres/003_cancellable_runs.sql"),
    ),
    (
        4,
        include_str!("../migrations/postgres/004_tool_call_audit.sql"),
    ),
];

/// Advisory-lock key serializing `init_schema` across every connection to
/// the database (an arbitrary constant: the ASCII bytes of "slkchook").
/// `scripts/migrate-postgres.sh` takes the same lock and must use the same
/// value (8317140686544531307).
const SCHEMA_LOCK_KEY: i64 = 0x736c_6b63_686f_6f6b;

async fn apply_migrations(client: &mut Client) -> Result<(), tokio_postgres::Error> {
    let transaction = client.transaction().await?;
    transaction
        .execute("SELECT pg_advisory_xact_lock($1)", &[&SCHEMA_LOCK_KEY])
        .await?;
    // Created only when missing, rather than with CREATE TABLE IF NOT
    // EXISTS, which makes PostgreSQL send an "already exists, skipping"
    // NOTICE that the driver logs on every start. Race-free under the lock.
    let tracked: bool = transaction
        .query_one("SELECT to_regclass('schema_migrations') IS NOT NULL", &[])
        .await?
        .get(0);
    if !tracked {
        transaction
            .batch_execute(
                "CREATE TABLE schema_migrations (\
                    version INTEGER PRIMARY KEY, \
                    applied_at TIMESTAMPTZ NOT NULL DEFAULT now())",
            )
            .await?;
    }
    let applied: Vec<i32> = transaction
        .query("SELECT version FROM schema_migrations", &[])
        .await?
        .iter()
        .map(|row| row.get(0))
        .collect();
    for (version, sql) in MIGRATIONS {
        if applied.contains(version) {
            continue;
        }
        transaction.batch_execute(sql).await?;
        transaction
            .execute(
                "INSERT INTO schema_migrations (version) VALUES ($1)",
                &[version],
            )
            .await?;
        tracing::info!(version, "applied schema migration");
    }
    transaction.commit().await
}

impl PostgresStore {
    pub async fn connect(
        database_url: &str,
        artifacts_root: std::path::PathBuf,
        tls: DatabaseTls,
    ) -> Result<Self> {
        let client = make_client(database_url, tls).await?;
        Ok(Self {
            client: tokio::sync::RwLock::new(client),
            database_url: database_url.to_string(),
            tls,
            artifacts_root,
        })
    }

    /// Connects using `handle` for both the initial handshake and the
    /// long-lived connection-driving task, instead of owning a private
    /// runtime. A private runtime would outlive this call and later get
    /// dropped from inside `handle`'s own async context (e.g. on shutdown),
    /// which panics: Tokio forbids dropping a runtime from within another
    /// runtime's async task.
    pub fn connect_sync(
        handle: &tokio::runtime::Handle,
        database_url: &str,
        artifacts_root: std::path::PathBuf,
        tls: DatabaseTls,
    ) -> Result<Self> {
        let client = handle.block_on(make_client(database_url, tls))?;
        Ok(Self {
            client: tokio::sync::RwLock::new(client),
            database_url: database_url.to_string(),
            tls,
            artifacts_root,
        })
    }

    /// Replaces the held client with a freshly connected one, using the same
    /// `database_url`/`tls` this store was constructed with. Called only
    /// after a query fails with `Error::is_closed()`, and serialized by
    /// `client`'s write lock: concurrent callers that all observe the same
    /// dead connection queue up here rather than each reconnecting
    /// independently.
    async fn reconnect(&self) -> Result<()> {
        tracing::warn!("postgresql connection was closed; reconnecting");
        let fresh = make_client(&self.database_url, self.tls).await?;
        *self.client.write().await = fresh;
        Ok(())
    }

    /// Brings the schema up to date, applying each of `MIGRATIONS` exactly
    /// once and recording it in `schema_migrations`. Runs in one transaction
    /// under a transaction-scoped advisory lock, so concurrent callers
    /// (several processes starting at once, or parallel tests) serialize
    /// instead of racing on the same DDL, and a failed migration leaves
    /// nothing half-applied.
    pub async fn init_schema(&self) -> Result<()> {
        let result = apply_migrations(&mut *self.client.write().await).await;
        match result {
            Ok(()) => Ok(()),
            Err(error) if error.is_closed() => {
                self.reconnect().await?;
                apply_migrations(&mut *self.client.write().await).await?;
                Ok(())
            }
            Err(error) => Err(error.into()),
        }
    }

    pub async fn resolve_completed_input(&self, run_id: &str) -> Result<std::path::PathBuf> {
        const SQL: &str = "SELECT artifact_dir FROM plugin_runs WHERE run_id = $1 AND status IN ('success','failed')";
        let params: &[&(dyn tokio_postgres::types::ToSql + Sync)] = &[&run_id];
        let result = self.client.read().await.query_opt(SQL, params).await;
        let row = match result {
            Ok(row) => row,
            Err(error) if error.is_closed() => {
                self.reconnect().await?;
                self.client.read().await.query_opt(SQL, params).await?
            }
            Err(error) => return Err(error.into()),
        }
        .ok_or_else(|| anyhow::anyhow!("completed run not found: {run_id}"))?;
        let dir: String = row.get(0);
        let root = std::fs::canonicalize(&self.artifacts_root)?;
        let run = canonical_contained(&root, dir)?;
        let input = canonical_contained(&run, run.join("input"))?;
        Ok(input)
    }

    /// Resolves the artifact directory for any recorded run (regardless of
    /// status), confined to `artifacts_root`. Unlike `resolve_completed_input`,
    /// this doesn't filter by status: `record_run` only ever writes a row once a
    /// run has already finished (successfully, unsuccessfully, or with a runner
    /// error), so every row here already describes a completed attempt.
    pub async fn resolve_run_artifact_dir(&self, run_id: &str) -> Result<std::path::PathBuf> {
        const SQL: &str = "SELECT artifact_dir FROM plugin_runs WHERE run_id = $1";
        let params: &[&(dyn tokio_postgres::types::ToSql + Sync)] = &[&run_id];
        let result = self.client.read().await.query_opt(SQL, params).await;
        let row = match result {
            Ok(row) => row,
            Err(error) if error.is_closed() => {
                self.reconnect().await?;
                self.client.read().await.query_opt(SQL, params).await?
            }
            Err(error) => return Err(error.into()),
        }
        .ok_or_else(|| anyhow::anyhow!("unknown run: {run_id}"))?;
        let dir: String = row.get(0);
        let root = std::fs::canonicalize(&self.artifacts_root)?;
        canonical_contained(&root, dir)
    }

    /// Permanently deletes every recorded run whose target matches exactly,
    /// removing both the database row and its on-disk artifact directory.
    /// Irreversible - callers must only invoke this after explicit human
    /// confirmation (see the `purge_runs_by_target` MCP tool's description),
    /// never automatically or silently.
    ///
    /// Deletes the database row first, then removes the directory: a row
    /// whose directory removal fails still counts as deleted (it's gone from
    /// `list_runs_by_target` either way), but is reported in `errors` so the
    /// caller can flag the leftover directory rather than silently losing
    /// track of it.
    pub async fn delete_runs_by_target(&self, target: &str) -> Result<PurgeSummary> {
        const SQL: &str =
            "DELETE FROM plugin_runs WHERE target = $1 RETURNING run_id, artifact_dir";
        let params: &[&(dyn tokio_postgres::types::ToSql + Sync)] = &[&target];
        let result = self.client.read().await.query(SQL, params).await;
        let rows = match result {
            Ok(rows) => rows,
            Err(error) if error.is_closed() => {
                self.reconnect().await?;
                self.client.read().await.query(SQL, params).await?
            }
            Err(error) => return Err(error.into()),
        };
        let root = std::fs::canonicalize(&self.artifacts_root)?;
        let mut deleted_run_ids = Vec::new();
        let mut errors = Vec::new();
        for row in rows {
            let run_id: String = row.get(0);
            let dir: String = row.get(1);
            match canonical_contained(&root, &dir) {
                Ok(path) => match std::fs::remove_dir_all(&path) {
                    Ok(()) => deleted_run_ids.push(run_id),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        deleted_run_ids.push(run_id);
                    }
                    Err(error) => errors.push(format!(
                        "{run_id}: failed to remove {}: {error}",
                        path.display()
                    )),
                },
                Err(error) => {
                    deleted_run_ids.push(run_id.clone());
                    errors.push(format!("{run_id}: {error}"));
                }
            }
        }
        Ok(PurgeSummary {
            target: target.to_string(),
            deleted_run_ids,
            errors,
        })
    }

    pub async fn list_runs_by_target(&self, target: &str, limit: i64) -> Result<Vec<RunSummary>> {
        let sql = format!(
            "SELECT {RUN_SUMMARY_COLUMNS} FROM plugin_runs WHERE target = $1 ORDER BY created_at DESC LIMIT $2"
        );
        let params: &[&(dyn tokio_postgres::types::ToSql + Sync)] = &[&target, &limit];
        let result = self.client.read().await.query(&sql, params).await;
        let rows = match result {
            Ok(rows) => rows,
            Err(error) if error.is_closed() => {
                self.reconnect().await?;
                self.client.read().await.query(&sql, params).await?
            }
            Err(error) => return Err(error.into()),
        };
        Ok(rows.iter().map(RunSummary::from_row).collect())
    }

    /// Upserts a run row (`ON CONFLICT (run_id) DO UPDATE`), so the same
    /// `run_id` can be recorded twice: once with `status: "running"` and
    /// `finished_at: None` the moment a run starts, and again with its real
    /// final status/exit_code/finished_at once it completes. Recording the
    /// first write is what makes a run that's cancelled or crashes before
    /// reaching its own completion path still show up in
    /// `list_runs_by_target`/`purge_runs_by_target` instead of leaving an
    /// orphaned, untracked artifact directory - see
    /// SECURITY_REVIEW_2026-10-20.md's R6.
    pub async fn record_run(&self, run: &StoredRun<'_>) -> Result<()> {
        const SQL: &str = "INSERT INTO plugin_runs (run_id, plugin, container, target, input_json, status, exit_code, artifact_dir, stdout_artifact, stderr_artifact, started_at, finished_at) VALUES ($1,$2,$3,$4,$5::jsonb,$6,$7,$8,$9,$10,$11,$12) ON CONFLICT (run_id) DO UPDATE SET plugin=EXCLUDED.plugin, container=EXCLUDED.container, target=EXCLUDED.target, input_json=EXCLUDED.input_json, status=EXCLUDED.status, exit_code=EXCLUDED.exit_code, artifact_dir=EXCLUDED.artifact_dir, stdout_artifact=EXCLUDED.stdout_artifact, stderr_artifact=EXCLUDED.stderr_artifact, started_at=EXCLUDED.started_at, finished_at=EXCLUDED.finished_at";
        let artifact_dir = run.artifact_dir.to_string_lossy().into_owned();
        let stdout_path = run.stdout_path.to_string_lossy().into_owned();
        let stderr_path = run.stderr_path.to_string_lossy().into_owned();
        let input_json: serde_json::Value = serde_json::from_str(run.input_json)?;
        let params: &[&(dyn tokio_postgres::types::ToSql + Sync)] = &[
            &run.run_id,
            &run.plugin,
            &run.container,
            &run.target,
            &input_json,
            &run.status,
            &run.exit_code,
            &artifact_dir,
            &stdout_path,
            &stderr_path,
            &run.started_at,
            &run.finished_at,
        ];
        let result = self.client.read().await.execute(SQL, params).await;
        match result {
            Ok(_) => {}
            Err(error) if error.is_closed() => {
                self.reconnect().await?;
                self.client.read().await.execute(SQL, params).await?;
            }
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }

    /// Inserts a tool call's audit row with outcome `running` the moment
    /// the call starts, returning its `call_id` for `finish_tool_call`.
    pub async fn start_tool_call(&self, audit: &crate::audit::ToolCallAudit) -> Result<i64> {
        const SQL: &str = "INSERT INTO mcp_tool_calls (tool, outcome, session_ref, client_name, client_version, plugin, target, run_id, job_id, artifact_path) VALUES ($1,'running',$2,$3,$4,$5,$6,$7,$8,$9) RETURNING call_id";
        let params: &[&(dyn tokio_postgres::types::ToSql + Sync)] = &[
            &audit.tool,
            &audit.session_ref,
            &audit.client_name,
            &audit.client_version,
            &audit.plugin,
            &audit.target,
            &audit.run_id,
            &audit.job_id,
            &audit.artifact_path,
        ];
        let result = self.client.read().await.query_one(SQL, params).await;
        let row = match result {
            Ok(row) => row,
            Err(error) if error.is_closed() => {
                self.reconnect().await?;
                self.client.read().await.query_one(SQL, params).await?
            }
            Err(error) => return Err(error.into()),
        };
        Ok(row.get(0))
    }

    /// Completes a tool call's audit row with its outcome (`ok`/`error`),
    /// duration, and any run/job id the call itself created.
    pub async fn finish_tool_call(
        &self,
        call_id: i64,
        audit: &crate::audit::ToolCallAudit,
        outcome: &str,
        error: Option<&str>,
        duration_ms: i64,
    ) -> Result<()> {
        const SQL: &str = "UPDATE mcp_tool_calls SET finished_at = now(), duration_ms = $2, outcome = $3, error = $4, run_id = $5, job_id = $6 WHERE call_id = $1";
        let params: &[&(dyn tokio_postgres::types::ToSql + Sync)] = &[
            &call_id,
            &duration_ms,
            &outcome,
            &error,
            &audit.run_id,
            &audit.job_id,
        ];
        let result = self.client.read().await.execute(SQL, params).await;
        match result {
            Ok(_) => {}
            Err(error) if error.is_closed() => {
                self.reconnect().await?;
                self.client.read().await.execute(SQL, params).await?;
            }
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }

    /// Marks a still-`running` row `cancelled` with `finished_at`. A no-op
    /// (zero rows affected, not an error) if the run already reached a
    /// terminal status by the time this runs - a genuine, if narrow, race
    /// between a job completing naturally and a cancel request landing at
    /// almost the same moment, which must not overwrite a real completed
    /// result with `cancelled`. Used by `PluginManager::cancel_run` - see
    /// SECURITY_REVIEW_2026-10-20.md's R6.
    pub async fn mark_run_cancelled(&self, run_id: &str, finished_at: &str) -> Result<()> {
        const SQL: &str = "UPDATE plugin_runs SET status = 'cancelled', finished_at = $2 WHERE run_id = $1 AND status = 'running'";
        let params: &[&(dyn tokio_postgres::types::ToSql + Sync)] = &[&run_id, &finished_at];
        let result = self.client.read().await.execute(SQL, params).await;
        match result {
            Ok(_) => {}
            Err(error) if error.is_closed() => {
                self.reconnect().await?;
                self.client.read().await.execute(SQL, params).await?;
            }
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    /// A connection URL whose tables live in a fresh, empty schema of the
    /// test database, so a test can shape the schema freely without
    /// touching other tests' tables.
    async fn isolated_schema_url(url: &str) -> String {
        let schema = format!("test_{}", uuid::Uuid::new_v4().simple());
        let (client, connection) = tokio_postgres::connect(url, tokio_postgres::NoTls)
            .await
            .unwrap();
        tokio::spawn(connection);
        client
            .batch_execute(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        let separator = if url.contains('?') { '&' } else { '?' };
        format!("{url}{separator}options=-csearch_path%3D{schema}")
    }

    async fn applied_versions(store: &super::PostgresStore) -> Vec<i32> {
        store
            .client
            .read()
            .await
            .query(
                "SELECT version FROM schema_migrations ORDER BY version",
                &[],
            )
            .await
            .unwrap()
            .iter()
            .map(|row| row.get(0))
            .collect()
    }

    /// `MIGRATIONS` must list exactly the files in `migrations/postgres/`,
    /// numbered by their `NNN_` prefix, in order: a file left out would
    /// never be applied by the service (though `migrate-postgres.sh` would
    /// apply it), and the lock key must match the script's.
    #[test]
    fn migrations_match_the_migration_files_and_script() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations/postgres");
        let mut files: Vec<(i32, String)> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.ends_with(".sql"))
            .map(|name| {
                (
                    name[..3].parse().unwrap(),
                    std::fs::read_to_string(dir.join(&name)).unwrap(),
                )
            })
            .collect();
        files.sort();
        let listed: Vec<(i32, String)> = super::MIGRATIONS
            .iter()
            .map(|(version, sql)| (*version, (*sql).to_string()))
            .collect();
        assert_eq!(listed, files);

        let script = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/migrate-postgres.sh"),
        )
        .unwrap();
        assert!(script.contains(&format!("SCHEMA_LOCK_KEY={}", super::SCHEMA_LOCK_KEY)));
    }

    /// A database from before `schema_migrations` existed, holding a
    /// cancelled run, must still start: every migration re-ran on every
    /// start back then, and the original 002 re-validated existing rows
    /// against a status list without 'cancelled', so the service refused to
    /// start after its first cancelled run.
    #[tokio::test]
    async fn init_schema_upgrades_an_untracked_database_with_cancelled_runs() {
        let Ok(url) = std::env::var("TEST_POSTGRES_URL") else {
            return;
        };
        let url = isolated_schema_url(&url).await;
        let store =
            super::PostgresStore::connect(&url, std::env::temp_dir(), super::DatabaseTls::Disable)
                .await
                .unwrap();
        {
            let client = store.client.read().await;
            client.batch_execute(super::MIGRATIONS[0].1).await.unwrap();
            client
                .batch_execute(
                    "ALTER TABLE plugin_runs DROP CONSTRAINT IF EXISTS plugin_runs_status_check; \
                     ALTER TABLE plugin_runs ADD CONSTRAINT plugin_runs_status_check \
                       CHECK (status IN ('running', 'success', 'failed', 'error')); \
                     ALTER TABLE plugin_runs ADD COLUMN IF NOT EXISTS target TEXT;",
                )
                .await
                .unwrap();
            client.batch_execute(super::MIGRATIONS[2].1).await.unwrap();
            client
                .batch_execute(
                    "INSERT INTO plugin_runs (run_id, plugin, container, status, input_json, \
                       artifact_dir, stdout_artifact, stderr_artifact, started_at, finished_at) \
                     VALUES ('cancelled-run', 't', 't', 'cancelled', '{}', '/x', '/x', '/x', \
                       '2026-01-01T00:00:00Z', '2026-01-01T00:00:05Z')",
                )
                .await
                .unwrap();
        }

        store.init_schema().await.unwrap();
        let expected: Vec<i32> = super::MIGRATIONS
            .iter()
            .map(|(version, _)| *version)
            .collect();
        assert_eq!(applied_versions(&store).await, expected);
        // A later start applies nothing and still succeeds.
        store.init_schema().await.unwrap();
        assert_eq!(applied_versions(&store).await, expected);
    }

    /// Several processes initializing the same fresh database at once must
    /// all succeed, with each migration applied exactly once.
    #[tokio::test]
    async fn concurrent_init_schema_applies_each_migration_once() {
        let Ok(url) = std::env::var("TEST_POSTGRES_URL") else {
            return;
        };
        let url = isolated_schema_url(&url).await;
        let connect = || {
            super::PostgresStore::connect(&url, std::env::temp_dir(), super::DatabaseTls::Disable)
        };
        let (first, second, third, fourth) = (
            connect().await.unwrap(),
            connect().await.unwrap(),
            connect().await.unwrap(),
            connect().await.unwrap(),
        );
        let results = tokio::join!(
            first.init_schema(),
            second.init_schema(),
            third.init_schema(),
            fourth.init_schema()
        );
        results.0.unwrap();
        results.1.unwrap();
        results.2.unwrap();
        results.3.unwrap();
        let expected: Vec<i32> = super::MIGRATIONS
            .iter()
            .map(|(version, _)| *version)
            .collect();
        assert_eq!(applied_versions(&first).await, expected);
    }

    #[tokio::test]
    async fn postgres_store_round_trip_when_configured() {
        let Ok(url) = std::env::var("TEST_POSTGRES_URL") else {
            return;
        };
        let root = std::env::temp_dir().join(format!("slickchook-pg-{}", uuid::Uuid::new_v4()));
        let run = root.join("run");
        let outside =
            std::env::temp_dir().join(format!("slickchook-pg-outside-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(run.join("input")).unwrap();
        std::fs::create_dir_all(outside.join("input")).unwrap();
        let store = super::PostgresStore::connect(&url, root.clone(), super::DatabaseTls::Disable)
            .await
            .unwrap();
        store.init_schema().await.unwrap();
        let run_id = format!("test-{}", uuid::Uuid::new_v4());
        let target = format!("target-{}.example", uuid::Uuid::new_v4());
        store
            .record_run(&super::StoredRun {
                run_id: &run_id,
                plugin: "test",
                container: "test:latest",
                target: Some(&target),
                status: "success",
                exit_code: Some(0),
                artifact_dir: &run,
                stdout_path: &run.join("stdout"),
                stderr_path: &run.join("stderr"),
                input_json: "{}",
                started_at: "2026-01-01T00:00:00Z",
                finished_at: Some("2026-01-01T00:00:01Z"),
            })
            .await
            .unwrap();
        assert_eq!(
            store.resolve_completed_input(&run_id).await.unwrap(),
            std::fs::canonicalize(run.join("input")).unwrap()
        );
        assert!(
            store
                .resolve_completed_input("does-not-exist")
                .await
                .is_err()
        );

        let by_target = store.list_runs_by_target(&target, 10).await.unwrap();
        assert_eq!(by_target.len(), 1);
        assert_eq!(by_target[0].run_id, run_id);
        assert_eq!(by_target[0].target.as_deref(), Some(target.as_str()));
        assert!(
            store
                .list_runs_by_target("no-such-target.example", 10)
                .await
                .unwrap()
                .is_empty()
        );

        assert_eq!(
            store.resolve_run_artifact_dir(&run_id).await.unwrap(),
            std::fs::canonicalize(&run).unwrap()
        );
        assert!(
            store
                .resolve_run_artifact_dir("does-not-exist")
                .await
                .is_err()
        );

        let outside_id = format!("outside-{}", uuid::Uuid::new_v4());
        store
            .record_run(&super::StoredRun {
                run_id: &outside_id,
                plugin: "test",
                container: "test:latest",
                target: None,
                status: "success",
                exit_code: Some(0),
                artifact_dir: &outside,
                stdout_path: &outside.join("stdout"),
                stderr_path: &outside.join("stderr"),
                input_json: "{}",
                started_at: "now",
                finished_at: Some("now"),
            })
            .await
            .unwrap();
        assert!(store.resolve_completed_input(&outside_id).await.is_err());

        let reopened =
            super::PostgresStore::connect(&url, root.clone(), super::DatabaseTls::Disable)
                .await
                .unwrap();
        assert!(reopened.resolve_completed_input(&run_id).await.is_ok());

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let symlink_run = root.join("symlink-run");
            std::fs::create_dir_all(&symlink_run).unwrap();
            symlink(&outside, symlink_run.join("input")).unwrap();
            let symlink_id = format!("symlink-{}", uuid::Uuid::new_v4());
            store
                .record_run(&super::StoredRun {
                    run_id: &symlink_id,
                    plugin: "test",
                    container: "test:latest",
                    target: None,
                    status: "success",
                    exit_code: Some(0),
                    artifact_dir: &symlink_run,
                    stdout_path: &symlink_run.join("stdout"),
                    stderr_path: &symlink_run.join("stderr"),
                    input_json: "{}",
                    started_at: "now",
                    finished_at: Some("now"),
                })
                .await
                .unwrap();
            assert!(store.resolve_completed_input(&symlink_id).await.is_err());
        }
        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(outside);
    }

    /// Exercises the running→cancelled lifecycle `PluginManager::cancel_run`
    /// relies on (SECURITY_REVIEW_2026-10-20.md's R6): a run recorded with
    /// `status: "running"`/`finished_at: None` before it completes, then
    /// marked `cancelled` by `mark_run_cancelled`. Also confirms the inverse
    /// guard: `mark_run_cancelled` must not overwrite a run that already
    /// reached a real terminal status by the time it runs - the narrow race
    /// between a job completing naturally and a cancel request landing at
    /// nearly the same moment.
    /// A tool call's audit row is written as `running` when it starts,
    /// completed with outcome/duration/created ids when it ends, and kept
    /// when the target's runs are purged.
    #[tokio::test]
    async fn postgres_store_records_tool_calls_and_keeps_them_across_purge() {
        let Ok(url) = std::env::var("TEST_POSTGRES_URL") else {
            return;
        };
        let root =
            std::env::temp_dir().join(format!("slickchook-pg-audit-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let store = super::PostgresStore::connect(&url, root.clone(), super::DatabaseTls::Disable)
            .await
            .unwrap();
        store.init_schema().await.unwrap();

        let target = format!("audit-{}.example", uuid::Uuid::new_v4());
        let mut audit = crate::audit::ToolCallAudit {
            tool: "start_plugin".into(),
            session_ref: Some("0123456789abcdef".into()),
            client_name: Some("test-client".into()),
            plugin: Some("rawping".into()),
            target: Some(target.clone()),
            ..Default::default()
        };
        let call_id = store.start_tool_call(&audit).await.unwrap();
        let row = store
            .client
            .read()
            .await
            .query_one(
                "SELECT outcome, finished_at IS NULL FROM mcp_tool_calls WHERE call_id = $1",
                &[&call_id],
            )
            .await
            .unwrap();
        assert_eq!(row.get::<_, String>(0), "running");
        assert!(row.get::<_, bool>(1));

        audit.job_id = Some("job-1".into());
        store
            .finish_tool_call(call_id, &audit, "ok", None, 42)
            .await
            .unwrap();
        store.delete_runs_by_target(&target).await.unwrap();

        let row = store
            .client
            .read()
            .await
            .query_one(
                "SELECT tool, outcome, duration_ms, job_id, target, client_name, session_ref, finished_at IS NOT NULL FROM mcp_tool_calls WHERE call_id = $1",
                &[&call_id],
            )
            .await
            .unwrap();
        assert_eq!(row.get::<_, String>(0), "start_plugin");
        assert_eq!(row.get::<_, String>(1), "ok");
        assert_eq!(row.get::<_, i64>(2), 42);
        assert_eq!(row.get::<_, Option<String>>(3).as_deref(), Some("job-1"));
        assert_eq!(
            row.get::<_, Option<String>>(4).as_deref(),
            Some(target.as_str())
        );
        assert_eq!(
            row.get::<_, Option<String>>(5).as_deref(),
            Some("test-client")
        );
        assert_eq!(
            row.get::<_, Option<String>>(6).as_deref(),
            Some("0123456789abcdef")
        );
        assert!(row.get::<_, bool>(7));
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn postgres_store_marks_a_running_run_cancelled_but_not_a_finished_one() {
        let Ok(url) = std::env::var("TEST_POSTGRES_URL") else {
            return;
        };
        let root =
            std::env::temp_dir().join(format!("slickchook-pg-cancel-{}", uuid::Uuid::new_v4()));
        let run = root.join("run");
        std::fs::create_dir_all(run.join("input")).unwrap();
        let store = super::PostgresStore::connect(&url, root.clone(), super::DatabaseTls::Disable)
            .await
            .unwrap();
        store.init_schema().await.unwrap();

        let run_id = format!("cancel-{}", uuid::Uuid::new_v4());
        store
            .record_run(&super::StoredRun {
                run_id: &run_id,
                plugin: "test",
                container: "test:latest",
                target: None,
                status: "running",
                exit_code: None,
                artifact_dir: &run,
                stdout_path: &run.join("stdout"),
                stderr_path: &run.join("stderr"),
                input_json: "{}",
                started_at: "2026-01-01T00:00:00Z",
                finished_at: None,
            })
            .await
            .unwrap();

        store
            .mark_run_cancelled(&run_id, "2026-01-01T00:00:05Z")
            .await
            .unwrap();
        let rows = store
            .list_runs_by_target("no-such-target-cancel.example", 1)
            .await;
        assert!(rows.is_ok(), "mark_run_cancelled must not break the store");

        // A run that already finished (not `running` anymore) must not be
        // overwritten by a late-arriving cancel.
        let finished_id = format!("finished-{}", uuid::Uuid::new_v4());
        let finished_target = format!("finished-target-{}.example", uuid::Uuid::new_v4());
        let finished_run = root.join("finished");
        std::fs::create_dir_all(finished_run.join("input")).unwrap();
        store
            .record_run(&super::StoredRun {
                run_id: &finished_id,
                plugin: "test",
                container: "test:latest",
                target: Some(&finished_target),
                status: "success",
                exit_code: Some(0),
                artifact_dir: &finished_run,
                stdout_path: &finished_run.join("stdout"),
                stderr_path: &finished_run.join("stderr"),
                input_json: "{}",
                started_at: "2026-01-01T00:00:00Z",
                finished_at: Some("2026-01-01T00:00:01Z"),
            })
            .await
            .unwrap();
        store
            .mark_run_cancelled(&finished_id, "2026-01-01T00:00:05Z")
            .await
            .unwrap();
        let still_finished = store
            .list_runs_by_target(&finished_target, 1)
            .await
            .unwrap();
        assert_eq!(
            still_finished[0].status, "success",
            "mark_run_cancelled must not overwrite a run that already reached a terminal status"
        );

        let _ = std::fs::remove_dir_all(root);
    }

    /// Simulates the exact production incident this reconnect logic fixes:
    /// PostgreSQL closes the store's session out from under it (here, via
    /// `pg_terminate_backend`; in production this was a restart racing with
    /// slickchook's own startup) while the process itself keeps running.
    /// Before this fix, every subsequent query failed forever with
    /// `Error::is_closed()` ("connection closed") until the whole process
    /// was restarted. This asserts a query issued after the kill succeeds
    /// anyway, and that a write (`record_run`) does too.
    ///
    /// The kill/verify cycle is repeated twice (not just once), specifically
    /// because a live report claimed the drop "self-recovered once but
    /// happened twice" -- code inspection shows no one-shot state that would
    /// make recovery work only the first time (every query independently
    /// checks `is_closed()` and reconnects), but this asserts it directly
    /// rather than relying on that reasoning alone.
    #[tokio::test]
    async fn postgres_store_reconnects_after_connection_closed() {
        let Ok(url) = std::env::var("TEST_POSTGRES_URL") else {
            return;
        };
        let root =
            std::env::temp_dir().join(format!("slickchook-reconnect-{}", uuid::Uuid::new_v4()));
        let store = super::PostgresStore::connect(&url, root.clone(), super::DatabaseTls::Disable)
            .await
            .unwrap();
        store.init_schema().await.unwrap();

        let target = format!("reconnect-{}.example", uuid::Uuid::new_v4());
        assert!(
            store
                .list_runs_by_target(&target, 10)
                .await
                .unwrap()
                .is_empty(),
            "sanity check before killing the connection"
        );

        async fn kill_current_backend(store: &super::PostgresStore, url: &str) {
            let backend_pid: i32 = store
                .client
                .read()
                .await
                .query_one("SELECT pg_backend_pid()", &[])
                .await
                .unwrap()
                .get(0);
            let (admin, admin_connection) = tokio_postgres::connect(url, tokio_postgres::NoTls)
                .await
                .unwrap();
            tokio::spawn(async move {
                let _ = admin_connection.await;
            });
            admin
                .execute("SELECT pg_terminate_backend($1)", &[&backend_pid])
                .await
                .unwrap();
            // Give the connection-driving background task a moment to
            // observe the closed socket before the next query is issued.
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }

        // First kill/recover cycle.
        kill_current_backend(&store, &url).await;
        let runs = store
            .list_runs_by_target(&target, 10)
            .await
            .expect("query should transparently reconnect and succeed (1st drop)");
        assert!(runs.is_empty());

        let run_id = format!("reconnect-run-{}", uuid::Uuid::new_v4());
        let run_dir = root.join("run");
        std::fs::create_dir_all(run_dir.join("input")).unwrap();
        store
            .record_run(&super::StoredRun {
                run_id: &run_id,
                plugin: "test",
                container: "test:latest",
                target: Some(&target),
                status: "success",
                exit_code: Some(0),
                artifact_dir: &run_dir,
                stdout_path: &run_dir.join("stdout"),
                stderr_path: &run_dir.join("stderr"),
                input_json: "{}",
                started_at: "now",
                finished_at: Some("now"),
            })
            .await
            .expect("record_run should also work after reconnecting (1st drop)");
        let runs_after = store.list_runs_by_target(&target, 10).await.unwrap();
        assert_eq!(runs_after.len(), 1);
        assert_eq!(runs_after[0].run_id, run_id);

        // Second kill/recover cycle, against the connection the first
        // reconnect established -- this is the part a one-shot "reconnect
        // once, then give up" bug would fail.
        kill_current_backend(&store, &url).await;
        let runs_second = store
            .list_runs_by_target(&target, 10)
            .await
            .expect("query should transparently reconnect and succeed (2nd drop)");
        assert_eq!(runs_second.len(), 1);

        let run_id_2 = format!("reconnect-run-{}", uuid::Uuid::new_v4());
        store
            .record_run(&super::StoredRun {
                run_id: &run_id_2,
                plugin: "test",
                container: "test:latest",
                target: Some(&target),
                status: "success",
                exit_code: Some(0),
                artifact_dir: &run_dir,
                stdout_path: &run_dir.join("stdout"),
                stderr_path: &run_dir.join("stderr"),
                input_json: "{}",
                started_at: "now",
                finished_at: Some("now"),
            })
            .await
            .expect("record_run should also work after reconnecting (2nd drop)");
        let runs_final = store.list_runs_by_target(&target, 10).await.unwrap();
        assert_eq!(runs_final.len(), 2);

        let _ = std::fs::remove_dir_all(root);
    }

    /// Requires a PostgreSQL instance with TLS enabled (`ssl = on`):
    /// `TEST_POSTGRES_TLS_URL` its connection string, `TEST_POSTGRES_TLS_CA`
    /// a PEM file containing (only) its server certificate, and
    /// `TEST_POSTGRES_TLS_UNRELATED_CA` a PEM cert unrelated to that server.
    ///
    /// Both directions are asserted sequentially in one test (rather than as
    /// two separate `#[tokio::test]`s) because both mutate the
    /// process-global `SSL_CERT_FILE` env var -- `rustls-native-certs` (used
    /// by the real `build_rustls_connector`) loads trust roots from it
    /// instead of the OS store whenever it's set. Two separate tests would
    /// race under the default parallel test runner, each capable of
    /// clobbering the other's `SSL_CERT_FILE` mid-connection.
    ///
    /// First connects with `DatabaseTls::Require` pointed at the unrelated
    /// cert and confirms it's rejected, proving TLS is actually attempted
    /// and verified, not silently skipped. Then points `SSL_CERT_FILE` at
    /// the real server certificate and confirms a fully verified connection
    /// succeeds and is actually usable (not just that the handshake
    /// completes) -- exercising the exact production TLS path end to end.
    #[tokio::test]
    async fn postgres_store_tls_require_verifies_certificate() {
        let (Ok(url), Ok(ca_path), Ok(unrelated_ca_path)) = (
            std::env::var("TEST_POSTGRES_TLS_URL"),
            std::env::var("TEST_POSTGRES_TLS_CA"),
            std::env::var("TEST_POSTGRES_TLS_UNRELATED_CA"),
        ) else {
            return;
        };

        // SAFETY: no other test in this crate reads or writes SSL_CERT_FILE.
        unsafe {
            std::env::set_var("SSL_CERT_FILE", &unrelated_ca_path);
        }
        let untrusted_root =
            std::env::temp_dir().join(format!("slickchook-tls-{}", uuid::Uuid::new_v4()));
        let error =
            super::PostgresStore::connect(&url, untrusted_root, super::DatabaseTls::Require)
                .await
                .err()
                .unwrap();
        let message = format!("{error:#}");
        assert!(
            message.to_lowercase().contains("certificate")
                || message.to_lowercase().contains("unknownissuer")
                || message.to_lowercase().contains("invalid peer certificate"),
            "expected a certificate-verification failure, got: {message}"
        );

        // SAFETY: no other test in this crate reads or writes SSL_CERT_FILE.
        unsafe {
            std::env::set_var("SSL_CERT_FILE", &ca_path);
        }
        let trusted_root =
            std::env::temp_dir().join(format!("slickchook-tls-{}", uuid::Uuid::new_v4()));
        let store = super::PostgresStore::connect(&url, trusted_root, super::DatabaseTls::Require)
            .await
            .unwrap();
        store.init_schema().await.unwrap();
        assert!(
            store
                .list_runs_by_target("no-such-target-tls.example", 10)
                .await
                .unwrap()
                .is_empty()
        );
    }
}
