# Slickchook roadmap

Updated: 2026-12-15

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
- [ ] Split the database role, so the service can no longer change its
  schema or erase its own records. Today the service connects as
  `slickchook`, which owns `slickchook_db`, only so that it can run
  migrations at startup. A compromised service can therefore delete or
  rewrite past rows in `mcp_tool_calls` and `plugin_runs`, drop or alter
  tables, or add triggers that change future rows.
  - A new `slickchook_owner` role, which cannot log in, owns the schema
    and every table.
  - The service role keeps only `SELECT` and `INSERT`, plus `UPDATE` on
    the specific columns it needs to finish a row (such as a run's or
    audit row's status and completion time). It gets no `DELETE`,
    `TRUNCATE` or DDL. Default privileges give tables created by future
    migrations the same grants.
  - Migrations move to install time: a `slickchook migrate` subcommand,
    reusing `apply_migrations` in `src/storage.rs`, which `postinst` runs
    as the owner over the local socket on every install and upgrade. At
    startup the service only checks that the schema is at the version it
    expects, and refuses to start with a clear error if not.
    `scripts/migrate-postgres.sh` is then removed, leaving the Rust code
    as the only migration path.
  - Existing installations convert once on upgrade: create the owner
    role, transfer the database and its tables to it, and apply the
    grants.
  - Deleting old audit rows, for retention (SC-025), becomes an
    owner-only administrative task.
  - Tests connect as the service role and confirm that `DELETE` from
    `mcp_tool_calls`, `DROP TABLE`, `ALTER TABLE` and `UPDATE` of a
    column it wasn't granted all fail, and that the service refuses to
    start against an older schema. A new SC entry records the change.
  - Limits: a compromised service can still read everything, insert
    false rows and stop recording from then on; this protects records
    already written. The journal, which the service user can't delete,
    stays a second copy of every tool call until it rotates.
- [x] Add a bulk plugin install script: `slickchook-plugin install-many`
  (PLUGINS.md, "Installing many plugins at once"), since each plugin was
  installed one at a time and the bundled set (58 plugins) is larger than
  a typical live set. It:
  - Install all bundled plugins, a named list, or a list file.
  - Pull or build each image and run the existing presence check before
    enabling it.
  - Continue past a failing plugin and end with a per-plugin summary
    (installed, skipped, failed, with the reason).
  - Restart the service once at the end, not once per plugin.
  - Support `--dry-run` to show what would change.
- [ ] Rewrite the plugin installer (`scripts/slickchook-plugin`, about 740
  lines of bash run as root) as a Rust binary of the same name, installed
  at the same `/usr/local/sbin` path with the same commands and flags.
  Bash has been error-prone here (failures ignored inside subshells,
  masked in pipelines, quoting), and manifest validation is split across
  two languages, joined by the `--check-plugins`, `--print-secrets` and
  `--print-assets` helper flags on the server binary.
  - Use `load_manifest`, `check_plugins_dir` and
    `missing_required_secrets` from the library directly, and remove the
    three helper flags from the server binary.
  - Run the pre-activation check in memory (the live manifests plus the
    candidates), instead of on a hard-linked copy of the plugin tree.
  - Make staging, swap-in and rollback a transaction that undoes every
    completed step on failure, in place of shell EXIT traps.
  - Run Docker and systemd commands with explicit arguments, never a
    shell. Start with a cleared environment and a fixed `PATH`, and
    refuse symlinks, device files and outside hard links when copying a
    package.
  - Switch the unit to `Type=notify`, with the server signalling systemd
    once it is listening. `systemctl restart` then returns only when the
    service is really up, replacing the installer's journal polling and
    making `is-active` and the `.deb` `postinst` restart reliable too.
  - Port the 34 scenarios of `scripts/test-slickchook-plugin.sh` to Rust
    integration tests, with Docker and systemd behind small interfaces
    with fake implementations, and keep the mutation checks. Delete the
    bash installer and its test script once the Rust version passes the
    same scenarios.
  - Verify on the server VM: `install-many --dry-run --all` reports the
    live plugins unchanged, a test plugin installs and removes cleanly,
    and a deliberately broken one rolls back.
  - Ship it as 0.5.0, because the unit and the server's flags change.
    Plugin directories and image tags keep their layout, so upgrading
    needs no conversion.
  - Do this before adding the SC-003 and SC-004 install controls (opt-in
    builds and pulls, a recorded image digest per install), so they land
    once, in the Rust version. The upstream release check below builds
    on the same binary.
- [ ] Add a script that checks each plugin's official upstream repository
  or image registry for new tool releases and reports them. It needs:
  - Each manifest to record its upstream source and the tool version it
    currently pins.
  - Upstream images pinned by digest rather than a moving tag such as
    `:latest` (11 plugins use upstream images today, none by digest).
  - Report-only output: it never edits manifests or images. Updates still
    go through `PLUGIN_WORKFLOW.md` (PR, local verification, live test).
- [ ] Give each available update a safety rating from a practical set of
  criteria. "Safe" means a routine update; "review" means a person reads
  the release notes and diff first; "blocked" means don't update yet,
  whatever the version number says. Criteria:
  - Release maturity: a final release, not a pre-release, RC, beta or
    nightly, published at least 7 days ago and not since withdrawn or
    replaced by an urgent follow-up patch.
  - Version change: a patch or minor version is a candidate for "safe"; a
    major version, or a project without semantic versioning, is "review".
  - Provenance: published from the official repository or registry
    namespace the manifest records. Signed tags, signed images or
    published checksums verify where the project offers them. A change of
    owner, maintainers, repository or image publisher is "review"; a
    failed signature or checksum is "blocked".
  - Interface compatibility: every flag and argument the manifest passes
    still exists in the new version's `--help`, the plugin smoke test (item above)
    passes, and the output format the plugin documents is unchanged.
    Anything removed or renamed is "review".
  - Behaviour changes: release notes that change scan defaults (speed,
    concurrency, intrusiveness), add telemetry, auto-update or new network
    destinations, or change licensing are "review".
  - Security: an update that fixes a vulnerability in the pinned version
    raises its priority. A new version or image with known critical
    vulnerabilities (from an image scan) is "blocked" until patched.
  - Image hygiene: the image is available for the host's architecture, and
    an unexplained jump in image size or base image is "review".
- [ ] Treat everything the upstream check reads as untrusted data, never
  as instructions: repository files, READMEs, release notes, changelogs,
  tags, issue text, image labels and image contents. These are written by
  third parties, and the people and AI agents reviewing an update act on
  them, so they are a prompt-injection and supply-chain surface (see
  "Prompt-injection resilience and testing" below). Controls:
  - Read upstream through release and registry APIs where possible. When
    a checkout is unavoidable, make it in a new, empty directory outside
    any agent's working directory, with Git hooks disabled
    (`core.hooksPath=/dev/null`) and no submodules or LFS fetches, and
    never run build or install commands from upstream docs (such as
    `curl | sh`) as part of the check.
  - Show upstream text to people and agents only as quoted, labelled
    untrusted content, with hidden characters (zero-width, bidirectional
    overrides, Unicode tag characters) and HTML comments flagged.
  - Detect known AI-agent instruction and configuration files and
    directories in the candidate version's repository and image, and
    compare them with the pinned version: `AGENTS.md`, `CLAUDE.md`,
    `GEMINI.md`, `SKILL.md`, `.claude/`, `.codex/`, `.gemini/`,
    `.cursor/`, `.cursorrules`, `.windsurfrules`, `.clinerules`, `.roo/`,
    `.kiro/`, `.continue/`, `.aider*`, `.github/copilot-instructions.md`,
    `.github/instructions/`, `.mcp.json`, and editor or container
    configuration that can run commands (`.vscode/tasks.json`,
    `.vscode/settings.json`, `.devcontainer/`). Keep this list in one
    data file so it can grow as new agents appear.
  - Ratings: any of these present is a warning in the report. One that is
    new or changed since the pinned version is "review". One that can run
    commands or start servers (agent hooks or permission settings, MCP
    server definitions, auto-run tasks, devcontainer lifecycle commands),
    or text that contains hidden characters or instructions addressed to
    an AI agent, is "blocked" until a person has reviewed it.
  - The upstream-check and bulk-install scripts never load or follow
    these files, and the warnings say which file was found and why it
    matters, so a reviewer doesn't have to open it in an agent to find
    out.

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
