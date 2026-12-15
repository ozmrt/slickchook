#!/usr/bin/env bash
# Applies pending schema migrations from migrations/postgres/ to DATABASE_URL,
# the same way the service does at startup (src/storage.rs, init_schema):
# each NNN_*.sql file is applied once, recorded by version NNN in
# schema_migrations, all in one transaction under the same advisory lock, so
# this can safely run while the service is starting. Use it to migrate with a
# different (more privileged) role than the service's own.
set -euo pipefail

: "${DATABASE_URL:?set DATABASE_URL to the target PostgreSQL database}"
ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
command -v psql >/dev/null || { echo "error: psql is required" >&2; exit 1; }
case "${DATABASE_URL}" in
  postgresql://*|postgres://*) ;;
  *) echo "error: DATABASE_URL must use postgresql:// or postgres://" >&2; exit 1 ;;
esac

# Must equal SCHEMA_LOCK_KEY in src/storage.rs.
readonly SCHEMA_LOCK_KEY=8317140686544531307

shopt -s nullglob
migrations=("${ROOT}"/migrations/postgres/[0-9][0-9][0-9]_*.sql)
shopt -u nullglob
[[ ${#migrations[@]} -gt 0 ]] || { echo "error: no migration files found under migrations/postgres" >&2; exit 1; }

{
  printf '%s\n' '\set ON_ERROR_STOP on'
  printf '%s\n' 'SET client_min_messages = warning;'
  printf '%s\n' 'BEGIN;'
  printf '%s\n' "SELECT pg_advisory_xact_lock(${SCHEMA_LOCK_KEY}) AS locked \\gset"
  printf '%s\n' 'CREATE TABLE IF NOT EXISTS schema_migrations (version INTEGER PRIMARY KEY, applied_at TIMESTAMPTZ NOT NULL DEFAULT now());'
  for migration in "${migrations[@]}"; do
    name=$(basename "${migration}")
    version=$((10#${name%%_*}))
    printf '%s\n' "SELECT NOT EXISTS (SELECT 1 FROM schema_migrations WHERE version = ${version}) AS pending \\gset"
    printf '%s\n' '\if :pending'
    printf '%s\n' "\\echo Applying ${name}"
    printf '%s\n' "\\i '${migration}'"
    printf '%s\n' "INSERT INTO schema_migrations (version) VALUES (${version});"
    printf '%s\n' '\else'
    printf '%s\n' "\\echo Already applied: ${name}"
    printf '%s\n' '\endif'
  done
  printf '%s\n' 'COMMIT;'
} | psql "${DATABASE_URL}" --quiet --no-psqlrc --file -
echo "PostgreSQL schema is up to date."
