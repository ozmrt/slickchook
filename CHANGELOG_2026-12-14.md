# Changelog - 2026-12-14

- Updated the container images for the `testssl` and `httpx` plugins.
  - `testssl`: `drwetter/testssl.sh:latest` -> `ghcr.io/testssl/testssl.sh:latest`.
    The old image is no longer usable: Docker Hub now answers
    `MANIFEST_UNKNOWN: unknown tag=latest` for `drwetter/testssl.sh:latest`,
    so a fresh `docker pull` (and therefore a fresh
    `slickchook-plugin install plugins/testssl`) of the previous manifest
    fails. The replacement is the testssl.sh project's own official
    registry. Confirmed against the new image's real config (registry
    API, amd64) that its `Entrypoint` is still `testssl.sh`, so the
    manifest's `fixed_args`/options render exactly as before; its image
    `User` is `testssl`, which the runner overrides to `65534:65534`
    regardless, same as before.
  - `httpx`: `projectdiscovery/httpx:v1.9.0` -> `v1.13.1` (confirmed the
    tag exists on Docker Hub). Checked every flag the manifest uses
    (`-silent`, `-disable-update-check`, `-target`, `-status-code`,
    `-title`, `-tech-detect`, `-rate-limit`, `-threads`, `-timeout`,
    `-delay`, `-follow-redirects`) against the real `runner/options.go`
    at the `v1.13.1` tag - all still exist with the same meaning.
    Also checked the PDCP `-auth` flag specifically, since that exact
    flag shape caused the `dnsx` interactive-prompt bug
    (`CHANGELOG_2026-08-06.md`): in httpx it is a goflags `DynamicVar`
    with default `"true"`, but reading goflags `v0.2.3`'s
    `dynamic_var.go` (the version httpx `v1.13.1` pins) confirms that
    default is only applied when `-auth` is passed with no value -
    `Set()` never runs when the flag is absent, so `PdcpAuth` stays
    empty and no PDCP prompt or upload is triggered. No `-auth=false`
    needed in `fixed_args`.
  - Updated the two manifest-scanning tests that assert the exact image
    names (`scans_testssl_plugin_manifest`,
    `scans_network_plugin_manifests`) and the stale `testssl` image
    reference in `PLUGINS.md`.
  - Version bumped to 0.3.8: `build-deb.sh` ships the `plugins/` tree
    inside the `.deb`, so without a bump `apt` would treat the rebuilt
    package as already installed and skip it (see `RUNNER.md`).
  - Verified: `cargo build --locked --release --bins`, `cargo test --lib`,
    `cargo test --bin slickchook`, and `cargo test --bin slickchook-runner`
    clean. Not yet exercised with a real container (no Docker socket
    access in this environment) - needs
    `sudo slickchook-plugin install plugins/testssl` and
    `plugins/httpx` on the real deployment, then a live `run_plugin` call
    for each (for `httpx`, with `tech_detect` set, since its follow-up
    guidance in `SKILL.md` depends on that output) to confirm the new
    images behave the same under this fleet's read-only/unprivileged
    runtime policy.

- Live-verified the `testssl` and `httpx` image updates above after
  merge (follow-up to that entry's own "not yet exercised" note, not an
  edit to it). Redeployed on the real host via the plugin-only path
  (`docker pull` of `ghcr.io/testssl/testssl.sh:latest` and
  `projectdiscovery/httpx:v1.13.1`, then
  `sudo slickchook-plugin install plugins/testssl` and `plugins/httpx`);
  the service restarted cleanly and stayed up. The operator then ran
  both plugins live from an MCP client and reported both working
  correctly under the fleet's real runtime policy. The installed
  `.deb` remains 0.3.7 - the 0.3.8 bump only matters for the packaged
  copy of `plugins/`, which takes effect on the next full package
  reinstall.

- Cleared the remaining `cargo clippy --all-targets` and `cargo fmt --check`
  findings outside `src/main.rs` (whose own clippy and fmt findings are fixed
  by the Streamable HTTP migration PR, which already rewrites that file).
  - `src/plugin_manager.rs`: new `RunIdHook` type alias for the run-id
    callback (`type_complexity`); collapsed the asset `source` validation
    into one `if let ... &&` (`collapsible_if`); built the test
    `DockerPolicy` with struct-update syntax (`field_reassign_with_default`).
  - `rustfmt` drift in `src/plugin_manager.rs`, `src/storage.rs`, and
    `src/bin/slickchook-runner.rs`.
  - No behavior change, so no version bump and no reinstall needed. Verified:
    `cargo build --locked --release --bins`, `cargo test --lib` (17/17),
    `--bin slickchook` (2/2), `--bin slickchook-runner` (6/6).
- Migrated the MCP server from the deprecated SSE transport to MCP's
  Streamable HTTP transport, resolving SC-016 (the `rmcp` DNS-rebinding
  advisory GHSA-89vp-x53w-74fx, whose fix only exists in `rmcp` releases
  that no longer contain an SSE server at all).
  - `rmcp` `0.5.0` -> `3.13.0` (latest; at or above the patched version of
    every published `rmcp` advisory - re-checked one by one in SC-019's
    new addendum, including three published after the last review:
    GHSA-4432-vg92-fqh6, GHSA-5p52-q7pq-9fq2, GHSA-c9f9-cp8h-jcj5).
    Features: `server` + `transport-streamable-http-server`; the server is
    mounted with `axum` (`StreamableHttpService` + `LocalSessionManager`,
    matching rmcp's own official example). Endpoint is now `/mcp`; `/sse`
    returns 404.
  - **Breaking for clients:** an MCP client registered against
    `https://<host>:8443/sse` must be re-added as an HTTP (Streamable
    HTTP) server at `https://<host>:8443/mcp` - see `CLIENT_SETUP.md` §3.
    Shipped as a hard cutover, not a dual-transport rollout, since no
    patched `rmcp` can serve SSE. Version bumped to 0.4.0.
  - DNS-rebinding/cross-origin defense now lives in Slickchook's own
    listener: rmcp's default loopback-only `Host` allowlist is kept, and
    every request carrying an `Origin` header is rejected
    (`enforce_origin_validation`). Caddy now rewrites `Host` to its loopback
    upstream (`header_up Host {upstream_hostport}`) in both
    `scripts/install-ubuntu.sh` and `scripts/build-deb.sh`; both already
    regenerate the Caddyfile on every install/upgrade, so an existing
    deployment picks this up automatically with no config migration.
  - Fixed a bug the new transport would otherwise have made far worse: the
    async job map (`start_plugin`/`plugin_status`/`plugin_cancel`) and its
    eviction sweeper were created per `ReconServer` instance, i.e. per SSE
    connection - the already-documented "unknown job from another
    connection" limitation (`CHANGELOG_2026-08-10.md`). Streamable HTTP
    builds an instance per session, and per *request* for clients on the
    sessionless `2026-07-28` protocol, which would have made
    `plugin_status` never find any job and leaked one sweeper task per
    request. The map and sweeper are now created once in `main` and shared,
    so a job is visible from any later session. (No trust-boundary change:
    all callers are already equally trusted, SC-012; job IDs are random
    UUIDs.)
  - The service now also shuts down gracefully on SIGTERM (what systemd
    sends), not only Ctrl+C.
  - Rewrote `scripts/test-mcp-live.sh` and `scripts/test-mcp-async.sh` for
    Streamable HTTP on a new shared helper, `scripts/mcp-client.sh`
    (`MCP_URL`, `MCP_CURL_OPTS` for testing through Caddy/TLS). Also fixed
    a pre-existing bug in `test-mcp-async.sh`: it waited for a job
    `status` of `success`/`failed`, but `plugin_status` reports the job's
    own state (`running`/`completed`/`cancelled`) with the run result as a
    JSON string in `result`, so it could never detect completion and
    always ran to its 15-minute timeout. New `MCP_POLL_NEW_SESSION=1` polls
    from a second session.
  - Docs: `README.md`, `RUNNER.md`, `CLIENT_SETUP.md` (including the
    Claude Code `claude mcp add --transport http` command),
    `ARCHITECTURE.md` (client-connection diagram, which also wrongly said
    `start_plugin` results were pushed down the stream), `PLUGIN_WORKFLOW.md`,
    `SECURITY_CONSIDERATIONS.md` (SC-016 resolved, SC-019 addendum),
    `ROADMAP.md`.
  - Verified: `cargo build --locked --release --bins`, `cargo test --lib`
    (17/17), `cargo test --bin slickchook` (6/6 - four new tests pinning
    the `Host`/`Origin`/`/sse` behavior), `cargo test --bin
    slickchook-runner` (6/6). End to end, as close to production as
    possible without touching the live service: the new binary against a
    throwaway PostgreSQL, behind a user-level Caddy using the installer's
    exact Caddyfile shape and a self-signed `CA:TRUE` certificate, over
    TLS - `initialize`, `tools/list` (all 10 tools), `list_plugins`,
    `run_plugin`, and `start_plugin` polled to completion from a *second*
    session all worked; Claude Code's real HTTP client reported
    `✔ Connected` (Node's strict TLS verification, and confirming it sends
    no `Origin` header); `Origin`-bearing requests got 403, a direct
    loopback request with a foreign `Host` got 403, a rebound-hostname TLS
    connection to Caddy was refused, `/sse` got 404; SIGTERM shut down
    cleanly in ~110 ms. Plugin runs themselves failed in that harness only
    because the unprivileged test binary has no Docker socket access (the
    runner's own `permission denied ... docker.sock`), as expected. Not
    yet exercised: the real deployment after a `.deb` reinstall, and a
    real plugin running long enough to rely on the transport's 15-second
    keep-alive pings through Caddy.

- Documented how async jobs behave after the Streamable HTTP migration,
  where the job map became shared across sessions and still lives only in
  memory:
  - `SKILL.md` §3: a `job_id` survives a dropped connection (reconnect and
    keep polling), but not a service restart or retention eviction. On
    `unknown job`, check `list_runs_by_target` before rerunning: finished
    runs are recorded there, and a run left `running` past its timeout was
    interrupted by a restart (nothing ever updates such a row).
  - `PLUGIN_WORKFLOW.md` and `RUNNER.md` (`SLICKCHOOK_JOB_RETENTION_SECONDS`
    row): a restart forgets every job; jobs are shared by all sessions.
  - `ROADMAP.md`: noted on the per-subject isolation item that jobs are now
    deliberately shared across sessions (reconnect-safe, not per-subject,
    in line with SC-012).
  - Version bumped to 0.4.1 because the `.deb` ships `RUNNER.md`.

- Fixed MCP clients being unable to enumerate plugins: `list_plugins`
  returned every installed plugin's full manifest, about 197 KB (~50,000
  tokens) for the 36 plugins deployed here and growing with each new one.
  That is past what MCP clients accept as one tool result (Claude Code's
  default limit is 25,000 tokens; others truncate), so a client either
  rejected the result or saw only part of the list. Not caused by the
  Streamable HTTP migration: the handshake and `tools/list` worked, and
  the payload was the same size before it.
  - `list_plugins` now returns a compact catalog: `name`, `summary` (the
    description's first sentence, capped at 300 characters), and
    `timeout_seconds`, `required_inputs`, and `secrets` (env var, required,
    configured). About 22 KB (~5,300 tokens) for all 58 plugins in the repo.
  - New `describe_plugin` tool returns one plugin's full manifest (the old
    per-plugin `list_plugins` entry). The largest, `nmap` with 87 options,
    is ~27 KB (~7,000 tokens). An unknown name returns an `invalid_params`
    error pointing back to `list_plugins`.
  - `SKILL.md` updated to match: shortlist with `list_plugins`, then call
    `describe_plugin` for every plugin before its first run, since the
    full description is where plugins document confirmation requirements
    (§0), per-query costs, chaining, and tunables. `timeout_seconds` is now
    a top-level catalog field. Also `PLUGINS.md` (a description's first
    sentence is now what clients choose by), `PLUGIN_WORKFLOW.md`,
    `RUNNER.md`, `README.md`, `ARCHITECTURE.md`.
  - Four new tests: sentence splitting (abbreviations such as `e.g.`,
    lowercase continuations, whitespace), the length cap at a word and
    character boundary, and a per-plugin size budget for the catalog built
    from the repo's real manifests. Verified end to end with the new binary
    on a scratch port against a throwaway PostgreSQL: `tools/list` shows
    11 tools, and the `list_plugins` catalog, `describe_plugin nmap`, the
    unknown-plugin error and the secret `configured` flag all behave as
    described.
  - Version bumped to 0.4.2. Reload `SKILL.md` into MCP clients after
    upgrading.
