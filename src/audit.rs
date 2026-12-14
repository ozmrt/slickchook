//! What gets recorded about each MCP tool call, for the journal and the
//! `mcp_tool_calls` table. Only identifiers are taken from a call's
//! arguments (tool, plugin, target, run/job id, artifact path), never other
//! input values: plugin inputs can carry credentials
//! (SECURITY_CONSIDERATIONS.md SC-005), and this log is never purged.

use serde_json::{Map, Value};

/// Longest error message stored for a failed call, in characters.
pub const ERROR_MAX_CHARS: usize = 1000;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolCallAudit {
    pub tool: String,
    /// `session_fingerprint` of the `Mcp-Session-Id`, never the raw id.
    pub session_ref: Option<String>,
    pub client_name: Option<String>,
    pub client_version: Option<String>,
    pub plugin: Option<String>,
    pub target: Option<String>,
    pub run_id: Option<String>,
    pub job_id: Option<String>,
    pub artifact_path: Option<String>,
}

impl ToolCallAudit {
    /// Takes the identifying fields from a call's arguments. A plugin run's
    /// target is `input.target`, the same value `plugin_runs.target` records;
    /// the target-scoped tools take a top-level `target`.
    pub fn new(tool: &str, arguments: Option<&Map<String, Value>>) -> Self {
        let field = |key: &str| {
            arguments
                .and_then(|args| args.get(key))
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        let input_target = arguments
            .and_then(|args| args.get("input"))
            .and_then(|input| input.get("target"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        Self {
            tool: tool.to_owned(),
            plugin: field("plugin"),
            target: input_target.or_else(|| field("target")),
            run_id: field("run_id"),
            job_id: field("job_id"),
            artifact_path: field("path"),
            ..Self::default()
        }
    }

    /// Fills in a `run_id`/`job_id` the call itself created, from its JSON
    /// text result (`run_plugin` returns a run, `start_plugin` a job).
    pub fn absorb_result_text(&mut self, text: &str) {
        let Ok(Value::Object(result)) = serde_json::from_str::<Value>(text) else {
            return;
        };
        let field = |key: &str| result.get(key).and_then(Value::as_str).map(str::to_owned);
        if self.run_id.is_none() {
            self.run_id = field("run_id");
        }
        if self.job_id.is_none() {
            self.job_id = field("job_id");
        }
    }
}

/// A stable, non-reversible reference to an MCP session for the audit log:
/// the first 16 hex digits of the SHA-256 of its `Mcp-Session-Id`. Enough to
/// group one session's calls, without recording the id itself, which
/// whoever holds it can use to send requests in that session.
pub fn session_fingerprint(session_id: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(session_id.as_bytes())
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// An error message cut to `ERROR_MAX_CHARS`, for storage.
pub fn bounded_error(message: &str) -> String {
    if message.chars().count() <= ERROR_MAX_CHARS {
        return message.to_owned();
    }
    let mut cut: String = message.chars().take(ERROR_MAX_CHARS).collect();
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn args(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn plugin_run_records_plugin_and_input_target_but_no_other_input() {
        let arguments = args(json!({
            "plugin": "naabu",
            "input": {"target": "example.com", "proxy_auth": "user:secret"}
        }));
        let audit = ToolCallAudit::new("run_plugin", Some(&arguments));
        assert_eq!(audit.plugin.as_deref(), Some("naabu"));
        assert_eq!(audit.target.as_deref(), Some("example.com"));
        assert!(!format!("{audit:?}").contains("secret"));
    }

    #[test]
    fn target_scoped_and_id_tools_record_their_identifiers() {
        let purge = ToolCallAudit::new("purge_runs_by_target", Some(&args(json!({"target": "t"}))));
        assert_eq!(purge.target.as_deref(), Some("t"));
        let read = ToolCallAudit::new(
            "read_artifact",
            Some(&args(json!({"run_id": "r", "path": "/a/b.txt"}))),
        );
        assert_eq!(read.run_id.as_deref(), Some("r"));
        assert_eq!(read.artifact_path.as_deref(), Some("/a/b.txt"));
        let status = ToolCallAudit::new("plugin_status", Some(&args(json!({"job_id": "j"}))));
        assert_eq!(status.job_id.as_deref(), Some("j"));
        let bare = ToolCallAudit::new("health", None);
        assert_eq!(
            bare,
            ToolCallAudit {
                tool: "health".into(),
                ..Default::default()
            }
        );
    }

    #[test]
    fn result_fills_created_ids_without_overriding_arguments() {
        let mut started = ToolCallAudit::new("start_plugin", None);
        started.absorb_result_text(r#"{"job_id":"j1","status":"running"}"#);
        assert_eq!(started.job_id.as_deref(), Some("j1"));

        let mut ran = ToolCallAudit::new("run_plugin", None);
        ran.absorb_result_text("{\n  \"run_id\": \"r1\",\n  \"status\": \"success\"\n}");
        assert_eq!(ran.run_id.as_deref(), Some("r1"));

        let mut read = ToolCallAudit::new("read_artifact", Some(&args(json!({"run_id": "r2"}))));
        read.absorb_result_text(r#"{"run_id":"other"}"#);
        assert_eq!(read.run_id.as_deref(), Some("r2"));

        let mut listed = ToolCallAudit::new("list_plugins", None);
        listed.absorb_result_text("[1,2]");
        listed.absorb_result_text("not json");
        assert_eq!(listed.run_id, None);
    }

    #[test]
    fn session_fingerprint_is_stable_short_and_not_the_id() {
        let id = "37ea34e4-0e84-43a0-a664-66b0bdff8475";
        let fingerprint = session_fingerprint(id);
        assert_eq!(fingerprint, session_fingerprint(id));
        assert_eq!(fingerprint.len(), 16);
        assert!(fingerprint.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(!id.contains(&fingerprint));
        assert_ne!(fingerprint, session_fingerprint("another-session"));
    }

    #[test]
    fn long_errors_are_bounded() {
        assert_eq!(bounded_error("short"), "short");
        let long = "é".repeat(ERROR_MAX_CHARS + 50);
        assert_eq!(bounded_error(&long).chars().count(), ERROR_MAX_CHARS + 1);
    }
}
