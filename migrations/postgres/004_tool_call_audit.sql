-- Durable audit log of every MCP tool call. A row is inserted with outcome
-- 'running' when the call starts and updated when it ends, so a call cut
-- short by a crash or restart still leaves a record. Rows are never pruned
-- automatically, and purge_runs_by_target deliberately leaves them alone:
-- a purge must itself stay on record. Only identifiers are stored (tool,
-- plugin, target, run/job id, artifact path), never full plugin input
-- values, which can contain credentials (SECURITY_CONSIDERATIONS.md SC-005);
-- the full input of a plugin run stays in plugin_runs.input_json.
CREATE TABLE IF NOT EXISTS mcp_tool_calls (
    call_id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    started_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    finished_at TIMESTAMPTZ,
    duration_ms BIGINT,
    tool TEXT NOT NULL,
    outcome TEXT NOT NULL CHECK (outcome IN ('running', 'ok', 'error')),
    error TEXT,
    -- First 16 hex digits of SHA-256(Mcp-Session-Id): groups a session's
    -- calls without storing the id, which works as a session credential.
    session_ref TEXT,
    client_name TEXT,
    client_version TEXT,
    plugin TEXT,
    target TEXT,
    run_id TEXT,
    job_id TEXT,
    artifact_path TEXT
);

CREATE INDEX IF NOT EXISTS mcp_tool_calls_started_idx ON mcp_tool_calls (started_at);
CREATE INDEX IF NOT EXISTS mcp_tool_calls_target_idx ON mcp_tool_calls (target);
CREATE INDEX IF NOT EXISTS mcp_tool_calls_run_idx ON mcp_tool_calls (run_id);
