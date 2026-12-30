# slickchook

Slickchook is an MCP (Model Context Protocol) server that lets an AI agent
drive real security and reconnaissance tools — nmap, testssl, Nuclei,
Subfinder, Feroxbuster, OSV-Scanner, gowitness, Kiterunner, websocat, a
GraphQL introspection checker, and more — against authorized targets, with
every invocation sandboxed, validated, and logged. It is a controlled
execution layer between an MCP client and a fleet of Dockerized pentest
tools, not a general-purpose shell.

## Architecture

**Two-binary privilege split.** `slickchook` is the long-running,
unprivileged MCP server (Rust, [`rmcp`](https://crates.io/crates/rmcp) over
MCP's Streamable HTTP transport, served at `/mcp`) and never touches Docker
directly. `slickchook-runner` is a separate
binary installed `root:docker` with the setgid bit set — the only process
with Docker socket access. The server invokes it as a subprocess per run
with structured argv, never a shell, so there is no command-injection
surface between the two. `slickchook` itself speaks plaintext HTTP with no
built-in transport encryption; the Ubuntu installer and `.deb` package front
it with [Caddy](https://caddyserver.com/) as a TLS-terminating reverse
proxy. See [`RUNNER.md`](RUNNER.md) for the deployment model, enforcement
details, and how connecting clients should trust that certificate.

**Plugins are data, not code.** Each plugin is a TOML manifest declaring a
container image, fixed/default arguments, explicitly declared `options` and
`arguments` (anything undeclared is rejected), and a Docker policy: network
(`none`/`bridge` only), memory/CPU/pids/timeout limits, tmpfs mounts, and an
allow-listed capability (`[]` or `NET_RAW`). The runner re-validates this
manifest independently before touching Docker and enforces a read-only root
filesystem, non-root user, `--cap-drop ALL`, and `no-new-privileges` on
every container. Plugin packages are installed and versioned independently
of the core server — see [`PLUGINS.md`](PLUGINS.md). Most bundled plugins
wrap an existing, independently published tool; a few instead run bespoke
code written for this repository (screenshot OCR/sanitization, a GraphQL
introspection check, and others) — see
[Custom (first-party) plugins](PLUGINS.md#custom-first-party-plugins) for
which is which before relying on one for engagement coverage.

**Per-run isolation and artifacts.** Every `run_plugin` call gets a UUID,
its own `artifacts/<run_id>/` directory (the only writable mount inside the
container), and captured `stdout.txt`/`stderr.txt` plus any files the tool
wrote. A read-only `/input` staging mount lets one run's output feed a
later run via `input_run_id`, confined and canonicalized to the artifact
root — the basis of fetch-then-analyze pipelines (e.g. `screensanitize`,
`osvscanner`).

**MCP surface:** `run_plugin` (synchronous), `start_plugin` /
`plugin_status` / `plugin_cancel` (asynchronous jobs), `list_plugins`
(compact catalog), `describe_plugin` (one plugin's full manifest),
`health`, `list_runs_by_target` / `list_run_artifacts` / `read_artifact`
(scoped artifact retrieval), `purge_runs_by_target` (deletes a target's
recorded runs and artifacts).

**Persistence.** `PostgresStore` records run metadata (plugin, container,
target, status, exit code, timestamps, input JSON) to PostgreSQL, required
via `DATABASE_URL`, aimed at a future durable, multi-client MCP deployment.
Every MCP tool call is also audited: one `tool call` line in the service
journal and a row in the `mcp_tool_calls` table (tool, outcome, duration,
session, client, plugin, target, run/job id), kept indefinitely and never
removed by `purge_runs_by_target` - see [`RUNNER.md`](RUNNER.md)'s
"Auditing tool calls". Each plugin's declared `target` input is indexed,
so runs and their artifacts can be looked back up by target later - not
just returned inline by the `run_plugin` call that produced them. The connection itself is
plaintext by default (`database_tls = "disable"` in `slickchook.toml`),
appropriate only when PostgreSQL is reachable exclusively over a trusted
loopback or local socket; set `database_tls = "require"` for any non-local
`DATABASE_URL` to require a verified TLS connection (rejecting the server
outright if its certificate doesn't check out against the host's native
trust store).

## Security model

Trust boundaries and open concerns are tracked as a living document in
[`SECURITY_CONSIDERATIONS.md`](SECURITY_CONSIDERATIONS.md). In short: the
MCP client and all plugin parameters are untrusted; a plugin package is
untrusted until the privileged installer has validated and copied it;
plugin containers remain untrusted even once installed; the setgid runner
and Docker socket access are the hard privilege boundary. Artifacts
(screenshots, fetched pages, tool output) are treated as sensitive report
data by design, not a bug to fix.

**Intended network environment.** Slickchook, its paired MCP client, and
its PostgreSQL backend are intended to run together on a private network
segment — behind NAT, on a private LAN/VPN, or an equivalent isolated
network — reachable only by each other, never directly on the public
internet and never on a network where an on-path/adversarial party could
observe or inject traffic between them. This is not an incidental detail:
specific controls rely on it. The Caddy front-end's certificate is
self-signed and pinned per instance rather than issued by a public CA
(SC-014); the DNS-rebinding mitigation for the pinned `rmcp` transport
assumes nothing malicious shares the host (SC-016); and the PostgreSQL
TLS connection's handshake hardening (SC-020) only matters against an
attacker who isn't already positioned on that path. Running any part of
this deployment across a network where that assumption doesn't hold is
outside Slickchook's threat model.

## Compared to similar projects

A review of publicly documented MCP servers for security/pentesting tools
(October 2026) found two common patterns: wrapping many tools inside one
shared container or execution environment, or exposing each tool as its
own independent MCP server. Slickchook's design differs on several axes:

- **Plugins are declarative data, not code bundled into the server** — a
  TOML manifest per tool (see "Plugins are data, not code" above), not a
  tool-specific wrapper compiled or scripted into the MCP server itself.
- **A hard privilege split enforced by a separate binary**, not just a
  container boundary: the long-running MCP server never touches Docker
  at all; a separate setgid `slickchook-runner` binary is the only
  process with `docker.sock` access, and it re-validates each plugin's
  manifest and policy independently of the server before spawning
  anything.
- **Per-plugin, per-run Docker policy** (network mode, capabilities,
  resource limits, tmpfs, declared secrets) rather than one container-wide
  policy shared across every tool.
- **Structured, scoped artifact retrieval and reporting** built on
  recorded run history (`list_runs_by_target` / `list_run_artifacts` /
  `read_artifact`, and the on-request attack-surface-map workflow in
  `SKILL.md` §6), rather than ad hoc tool output handed back inline.

This isn't a claim that these differences are permanent or unique — it's
a record of what distinguished Slickchook from the comparable projects
found at the time of this review, kept here so the comparison doesn't
silently go stale as either side evolves. Re-review and update this
section if revisited.

## Status and roadmap

Slickchook is under active development. See
[`ROADMAP.md`](ROADMAP.md) for planned work — multi-stage recon
orchestration, a safer static-analysis pipeline, and a multi-client MCP
deployment (PostgreSQL-backed sessions, Streamable HTTP, OAuth 2.1) — and
the dated files in [`changelog/`](changelog/README.md) for a record of what
has shipped.

`slickchook --version` / `slickchook-runner --version` report the running
binary's version (from `Cargo.toml`); an MCP client sees the same value in
`initialize`'s `serverInfo.version`. There's no other release/tagging
process - the dated changelogs are the authoritative record of what shipped
when, and [`changelog/README.md`](changelog/README.md) maps each version to
the day it was introduced.

## Getting started

For a production deployment on Ubuntu Server, build and install the
`.deb` package — the recommended method, since `apt` resolves Slickchook's
own system dependencies (Docker, PostgreSQL, `acl`) for you:

```bash
cargo build --locked --release --bins
./scripts/build-deb.sh
sudo apt install ./dist/slickchook_*_$(dpkg --print-architecture).deb
```

See [`RUNNER.md`](RUNNER.md) for the full deployment model, the
installer-script alternative, enforcement details, and how connecting
clients should trust the Caddy front-end's certificate. For plugin
installation and authoring, see [`PLUGINS.md`](PLUGINS.md).

For the paired AI-agent side of that deployment model — driving a
connected Slickchook instance efficiently, with authorized-scope
discipline, breadth *and* depth, and a final packaged artifact
collection — see [`SKILL.md`](SKILL.md).

For getting that AI client's own MCP connection working (hostname
resolution, TLS trust, loading `SKILL.md`, refreshing the plugin list
after a redeploy, and common export tasks like timelines and Burp-
importable URL lists), see [`CLIENT_SETUP.md`](CLIENT_SETUP.md).

For local development:

```bash
cargo build
cargo test
```

Storage-layer tests require a reachable PostgreSQL instance: set
`TEST_POSTGRES_URL` to a database the test suite can create and drop tables
in, or those tests are skipped *and still reported as passing*. Run them
before any change touching storage or migrations; a throwaway local
instance is enough (`initdb` into a temporary directory, `pg_ctl start`
on a spare port, `createdb`). Schema changes go in a new numbered file
under `migrations/postgres/`, added to `MIGRATIONS` in `src/storage.rs`;
each applies once and is recorded in `schema_migrations`, so never edit
one that has shipped. The `database_tls = "require"` path has its own
test, gated on `TEST_POSTGRES_TLS_URL` (a TLS-enabled PostgreSQL instance),
`TEST_POSTGRES_TLS_CA` (PEM file with that server's certificate), and
`TEST_POSTGRES_TLS_UNRELATED_CA` (any other PEM cert, used to prove
untrusted certificates are rejected); all three must be set together for
that test to run.

`scripts/test-slickchook-plugin.sh` tests the `slickchook-plugin` installer
without root, Docker or systemd. It runs a copy of the script against a
temporary directory with stubbed `docker` and `systemctl`, and the stub
service loads plugins with the real binary's loader. Run it for any change
to the installer.

## Scripts and where they run

A deployment has two separate hosts: the **server VM** (Ubuntu Server,
running Slickchook, Caddy, PostgreSQL and Docker) and the **client
container** (the AI agent, which reaches the server only over TLS on
Caddy's port). The scripts are built on a **build machine**, which can be
the server VM itself. See [`ARCHITECTURE.md`](ARCHITECTURE.md) for the
full picture.

| Script | Runs on | As | Purpose |
| --- | --- | --- | --- |
| `scripts/slickchook-plugin` | Server VM | root | Installs, updates, lists and removes plugins. Shipped in the `.deb` as `/usr/local/sbin/slickchook-plugin`; the only script installed on any host. |
| `scripts/build-deb.sh` | Build machine | user | Packages release binaries, plugins, migrations, docs and the unit into `dist/slickchook_<version>_<arch>.deb`, which is then installed on the server VM. |
| `scripts/install-ubuntu.sh` | Server VM | root | Development alternative to the `.deb`: installs the core from a checkout (see [`RUNNER.md`](RUNNER.md)). |
| `scripts/migrate-postgres.sh` | Server VM | user with a `DATABASE_URL` | Applies pending schema migrations with a different role than the service's. The service also migrates itself at startup. |
| `scripts/mcp-client.sh` | Client container | user | Bash MCP client helpers (`curl`, `jq`), sourced by the two scripts below; not run directly. |
| `scripts/test-mcp-live.sh` | Client container | user | Checks the connection end to end through Caddy: `initialize`, `tools/list`, `list_plugins`, and optional `run_plugin` calls (see [`CLIENT_SETUP.md`](CLIENT_SETUP.md)). Also usable on the server VM, through Caddy on loopback. |
| `scripts/test-mcp-async.sh` | Client container | user | Starts one plugin with `start_plugin` and polls `plugin_status` until it ends. Also usable on the server VM. |
| `scripts/test-slickchook-plugin.sh` | Build machine | user | Tests `slickchook-plugin` without root, Docker or systemd. |

Only `slickchook-plugin` ships in the `.deb`. The client container doesn't
need a checkout: copy `mcp-client.sh` and the `test-mcp-*.sh` scripts into
one directory there.

## Acknowledgments

* Thanks to Aura Information Security for supporting with time to build the initial prototype.
* Special thanks to everyone who contributed to the early testing.

## License

Slickchook itself is licensed under the
[GNU General Public License v3.0 or later](LICENSE). This covers this
repository's own code and plugin manifests; it does not relicense the
third-party tools each plugin wraps or references (nmap, testssl.sh,
Nuclei, and the rest), which each keep their own separate licenses.
