-- Adds target-scoped run lookup and widens the status CHECK constraint to
-- include 'error', which record_run has always been able to write but which
-- the original constraint rejected (silently dropping those runs).
--
-- 'cancelled' is also allowed here although 003 introduced it. Before
-- schema_migrations existed, every migration re-ran on every start, so this
-- statement re-validated existing rows against a list without 'cancelled'
-- and failed once any run had been cancelled, stopping the service from
-- starting. A database created before schema_migrations still runs every
-- migration once more on its first upgraded start, so this list must accept
-- every status a row can already hold.
ALTER TABLE plugin_runs DROP CONSTRAINT IF EXISTS plugin_runs_status_check;
ALTER TABLE plugin_runs ADD CONSTRAINT plugin_runs_status_check
  CHECK (status IN ('running', 'success', 'failed', 'error', 'cancelled'));

ALTER TABLE plugin_runs ADD COLUMN IF NOT EXISTS target TEXT;
CREATE INDEX IF NOT EXISTS plugin_runs_target_idx ON plugin_runs (target);
