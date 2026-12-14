# Slickchook roadmap

Updated: 2026-12-14

This roadmap covers Slickchook server, runner, plugin, persistence, security,
and deployment capabilities only. It does not contain findings or work items
for any assessed target environment.

## Attack-surface orchestration

- [ ] Add a workflow/DAG runner for staged reconnaissance.
- [ ] Parallelize independent passive discovery plugins.
- [ ] Deduplicate domains, IPs, ports, URLs, and findings between stages.
- [ ] Feed discovered assets automatically into DNS, port, HTTP, and service probes.
- [ ] Crawl only confirmed HTTP(S) services.
- [ ] Prioritize API, OpenAPI/Swagger, GraphQL, login, admin, and JavaScript surfaces.
- [ ] Add authenticated testing using short-lived, redacted credentials or API keys.
- [ ] Add per-host concurrency and rate-limit budgets.
- [ ] Stop or back off after repeated timeouts, 429s, or 503s.
- [ ] Cache DNS, HTTP, certificate, and technology results with timestamps.
- [ ] Track plugin/image versions, digests, options, target, and provenance.
- [ ] Emit a normalized attack-surface inventory alongside raw artifacts.
- [x] Add server-side artifact listing and bounded read APIs scoped by
  target/run (`list_runs_by_target`, `list_run_artifacts`, `read_artifact`),
  with canonical-root checks, size limits, audit logging, and explicit
  untrusted-content labeling. Not yet gated by authentication — see the
  authorization item below; these tools currently share the same trust
  boundary as `run_plugin`.
- [ ] Support incremental rescans based on changed assets.
- [ ] Add scheduled monitoring and change detection.

## Plugin quality and safety

- [ ] Verify image availability and CLI compatibility during plugin installation.
- [ ] Add plugin smoke tests for image entrypoints and required files.
- [ ] Redact secrets from inputs, logs, database records, and artifacts.
- [ ] Preserve least privilege for the MCP service and runner.

## Static web-content analysis

- [x] Add an authorized URL fetcher that stores immutable per-run assets —
  the `webfetch` plugin (see `PLUGINS.md`), a thin, purpose-built
  restriction around plain `wget` that fetches exactly one authorized URL
  into the run's input staging directory.
- [x] Add a read-only `/input` staging mount for analyzer plugins —
  `docker.input_read_only = true` is the default for every plugin (see
  "Static-analysis input mounts" in `RUNNER.md`); only a purpose-built
  fetcher may opt out with `input_read_only = false`.
- [x] Keep analyzers network-disabled and non-root — enforced fleet-wide
  by the runner regardless of plugin (see "Existing controls" in
  `SECURITY_CONSIDERATIONS.md`), not just for analyzer plugins
  specifically.
- [x] Never execute downloaded JavaScript or HTML — no plugin in the
  fleet does this; analyzers (`osvscanner`, `screensanitize`, and
  similar) only ever inspect fetched/staged content, never run it.
- [x] Add offline OSV-Scanner dependency analysis.
- [x] Add bounded Kiterunner API route discovery and GraphQL checks.
- [x] Add a screenshot sanitization/inspection stage: strip metadata, re-encode,
  detect hidden or encoded text, and emit attacker-controlled structured output.
- [ ] Add JSluice/LinkFinder endpoint extraction.
- [ ] Add SecretFinder secret-pattern analysis with redaction.
- [ ] Add source-map discovery and static inspection.
- [ ] Enforce asset count, response-size, and total-download limits.
- [ ] Add cleanup and cancellation tests for staged assets.
- [ ] Refactor run persistence to support safe fetch-to-analyzer handoff by `input_run_id`.
- [ ] Reject unknown, incomplete, expired, cross-root, and symlinked input runs.
- [ ] Add end-to-end fetcher-to-read-only-analyzer integration tests.

## Prompt-injection resilience and testing

- [ ] Extend hidden/encoded-instruction detection beyond screenshots
  (SC-017's `screensanitize`) to arbitrary text/HTML/JSON asset content
  any fetcher or crawler plugin returns (`httprequest`, `webfetch`,
  `katana`, and similar) — a text-based analog of `screensanitize`'s
  OCR/hidden-text/encoded-forms detection for content that was never an
  image to begin with.
- [ ] Cover other content-based injection surfaces a target can serve
  back at the reading AI client, not just visible page text: HTTP
  response headers, DNS TXT/other records, file contents pulled by
  trufflehog/osvscanner-style plugins, zero-width Unicode, homoglyphs,
  and right-to-left override tricks.
- [ ] Add a dedicated capability for testing whether a target's own
  AI/LLM-integrated feature (a chatbot, support agent, AI-powered
  search, etc.) is itself vulnerable to prompt injection — an
  authorized red-team technique distinct from the defensive items
  above, and from everything else this fleet currently runs.
- [ ] Add regression tests asserting untrusted asset content never
  gains tool-calling authority regardless of which plugin or code path
  it arrived through.

## Multi-client MCP deployment

- [x] Add a PostgreSQL-backed run store implementing
  `migrations/postgres/001_initial.sql`; SQLite has been removed and
  PostgreSQL is now the sole, required backend.
- [ ] Persist MCP sessions, authenticated subject/client ownership, expiry, and
  resumable event history.
- [x] Migrate the HTTP transport to Streamable HTTP with `Mcp-Session-Id` and
  `Last-Event-ID` replay support (`rmcp 3.13` `StreamableHttpService` at
  `/mcp`, 2026-12-14). Shipped as a hard cutover rather than retaining SSE
  compatibility: the patched `rmcp` releases no longer contain an SSE server
  at all (see SC-016). Sessions and replay state are in memory only; durable
  sessions remain the separate item above.
- [ ] Implement MCP OAuth 2.1 authorization discovery, PKCE, bearer validation,
  audience checks, and scoped permissions (`read`, `run`, `cancel`, `admin`);
  gate the artifact-read tools (`list_runs_by_target`, `list_run_artifacts`,
  `read_artifact`) behind this once it lands.
- [ ] Enforce per-subject job/artifact isolation, concurrency quotas, and
  reconnect-safe cancellation semantics. (Since the 2026-12-14 transport
  migration, jobs are deliberately shared across all MCP sessions, which
  makes polling and cancelling reconnect-safe but not per-subject; that
  matches today's single-trust-level model, SC-012, until authorization
  lands.)
- [ ] Add restart, reconnect, concurrent-client, token-expiry, and authorization
  regression tests before enabling remote multi-client deployment.
