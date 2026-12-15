# Setting up an MCP AI client against Slickchook

This covers the client side of a Slickchook deployment: getting an AI
client's MCP connection working against a deployed instance, loading the
recon methodology into it, and the handful of tasks that come up
repeatedly once it's connected. For the server side (installation, the
Caddy TLS front-end, plugin secrets), see `RUNNER.md`. For the intended
architecture this setup implements, see `ARCHITECTURE.md`.

## 1. Resolve the hostname

Caddy's TLS site block is keyed to a specific hostname (`CADDY_HOSTNAME`
at install time, default `slickchook`), not a bare IP. TLS clients only
send an SNI extension for a hostname, never a literal IP address, so
connecting straight to the VM's IP fails the handshake outright — there's
no SNI for Caddy to match a certificate against.

Give the client machine an `/etc/hosts` entry (or a real DNS record)
mapping that hostname to the server's actual address:

```
203.0.113.10   slickchook
```

## 2. Establish TLS trust

The certificate at `/etc/caddy/tls/server.crt` is self-signed — there's no
public CA to fall back on, so this step decides the whole security of the
connection.

**Recommended: pin it at provisioning time**, matching `RUNNER.md`'s own
stance on this. Whatever already has an authoritative channel to both
sides (you, provisioning the client and having deployed the server) can
just hand the client the real thing directly:

```bash
# From a channel you already trust (direct SSH/console to the slickchook
# host, not the network path the MCP client will actually use):
scp slickchook-host:/etc/caddy/tls/server.crt ./slickchook.crt
# or, if you only need to confirm/compare rather than transfer the file:
ssh slickchook-host 'sha256sum /etc/caddy/tls/server.crt'
```

Configure the client to trust *only* this specific certificate for this
specific connection — not by adding it to the system-wide trust store
(that would make the client trust every instance signed the same way,
which is more than this one pairing needs). Exactly how depends on the
client: some accept a path to a CA/cert bundle in their MCP server
config, others expose a certificate-pinning or fingerprint-pinning option
specifically. Whichever mechanism it offers, feed it the file or the
fingerprint fetched above — never a value read off the same network path
the real connection will use.

**Weaker fallback: trust-on-first-connection.** If there's genuinely no
side-channel available, accept the certificate presented on the first
real connection and pin its fingerprint for every connection after that
(the same model SSH host keys use). This is weaker than provisioning-time
pinning for exactly the reason `RUNNER.md` already states: whatever
intercepts that first connection is trusted forever after, with no way to
tell the difference from a legitimate first connection. Only fall back to
this if provisioning-time pinning genuinely isn't available, and treat
that first connection as the actual point of trust decision — don't do it
somewhere routine or low-attention.

The certificate is generated once and left in place across reinstalls, so
a pin made now keeps working. It only changes if `/etc/caddy/tls/server.*`
is deleted to force reissuance — re-pin if that ever happens.

## 3. Point the client at the MCP endpoint

```
https://slickchook:8443/mcp
```

This is MCP's **Streamable HTTP** transport (the client may call it
"HTTP" or "streamable-http"; it is not the older, deprecated SSE
transport, which Slickchook no longer serves - an old `/sse` URL now
returns 404). Every JSON-RPC message (`initialize`, then `tools/call` for
each tool) is a POST to that one URL, and its response comes back on that
same POST - as a JSON body, or as a short event stream when the server has
more than one message to send. The session is carried by the
`Mcp-Session-Id` header the server returns from `initialize`; see
`ARCHITECTURE.md`'s client-connection diagram.

For Claude Code specifically:

```bash
NODE_EXTRA_CA_CERTS=/path/to/slickchook.crt \
  claude mcp add --transport http slickchook https://slickchook:8443/mcp
```

`NODE_EXTRA_CA_CERTS` must also be set in the environment `claude` itself
runs in, not only for the `add` command. It extends Node's trust only for
processes started with it, not the system trust store - in line with
section 2, but still broader than a single connection, so run it only for
the client that pairs with this instance. A client registered before this
transport change (`--transport sse` and a `/sse` URL) must be removed and
re-added this way.

A long-running synchronous `run_plugin` call keeps its POST open until the
plugin finishes; the server sends periodic keep-alive pings on it, so it
doesn't time out at the proxy. For anything longer than about a minute,
`start_plugin` / `plugin_status` is still the better choice (see
`SKILL.md` §1). A job started with `start_plugin` can be polled from any
later session, including after a reconnect - though not across a
restart of the `slickchook` service, which clears in-memory job state.

To sanity-check the endpoint independent of any particular client, run
the repository's test client **in the client container**, using the
pinned certificate from section 2. The container needs `bash`, `curl` and
`jq`, plus three files copied from the repository's `scripts/` directory
into one directory: `mcp-client.sh`, `test-mcp-live.sh` and
`test-mcp-async.sh` (the test scripts source `mcp-client.sh` from their
own directory). No other script is needed on the client; the rest run on
the server VM or the build machine (see the README's "Scripts and where
they run").

```bash
# In the client container:
MCP_URL=https://slickchook:8443/mcp \
MCP_CURL_OPTS="--cacert ./slickchook.crt --resolve slickchook:8443:<server-ip>" \
  scripts/test-mcp-live.sh --human
```

It runs `initialize`, `tools/list`, and `list_plugins` and prints each
response (`scripts/mcp-client.sh` documents the variables). A
`403 Forbidden` mentioning `Origin` means the client sent a browser
`Origin` header, which the server rejects by design.

## 4. Load `SKILL.md` into the client's context

Slickchook doesn't serve `SKILL.md` over the MCP protocol itself — there's
no resource or prompt endpoint for it, only the plain repo file. Loading
it is a step you do once per client, using whatever mechanism that
client offers for standing instructions/system context: a system prompt,
a project's custom instructions, an auto-loaded instructions file, or
similar. Copy `SKILL.md`'s current content in verbatim; don't paraphrase
it, since its phrasing (the scope-discipline gates in particular) is
deliberately precise.

`SKILL.md` is written to stay plugin-agnostic — it describes methodology
by capability role, not by naming specific plugins — so it doesn't need
reloading just because a plugin was added or changed. It only needs
reloading if `SKILL.md` itself changes (a new phase, a new scope-discipline
category, etc.) or if you're setting up a new client for the first time.

## 5. Refresh the plugin list after a redeploy

A running MCP client session caches its tool list from the `initialize` /
`tools/list` exchange it did when the session opened. Slickchook doesn't
send a `tools/list_changed` notification when the plugin roster changes
on the server side (confirmed from source — there's no such notification
anywhere in the MCP server implementation), so an existing session
genuinely will not see a newly-installed or newly-updated plugin on its
own.

After any `slickchook-plugin install` on the server (a new plugin, or a
changed manifest/Dockerfile for an existing one), the client needs a
**fresh MCP session** to pick it up: disconnect and reconnect (a fresh
`initialize` and `tools/list`), rather than continuing to use the one
already open. Restarting the `slickchook` service (which any plugin install
does) also ends every existing session, since sessions are held in memory;
a client must re-initialize afterward either way. There's no partial-
refresh option — it's a full reconnect or nothing.

## 6. Common tasks once connected

These all build on the same small set of tools — `run_plugin` /
`start_plugin` / `plugin_status`, `list_runs_by_target`, `list_run_artifacts`,
`read_artifact` — already covered in `SKILL.md`. This section is about how
to point them at five things people actually ask for at the end of an
engagement.

### Reviewing (and optionally clearing) prior history for a target

Before starting fresh work against a target, check what's already there:

```json
{"target": "example.com", "limit": 50}
```
called against `list_runs_by_target` — returns every recorded run for an
exact target match, most recent first, each with its plugin, status,
exit code, timestamps, and the exact input it was called with. If prior
runs exist, that's a real decision point: keep them (new runs just add
alongside), or call `purge_runs_by_target` to delete them first — only
ever the latter with the human's explicit confirmation, since it's
irreversible; never call it automatically.

### Timeline

`list_runs_by_target`'s own output *is* the timeline — it's already
sorted most-recent-first and each record carries `started_at`/
`finished_at`, `plugin`, `status`, `exit_code`, and `input_json` (what was
actually run, so a later reviewer isn't left guessing). There's no
separate "generate a timeline" tool; the client assembles the readable
narrative from this data (chronological order, which phase each run
belongs to, what it found) — the raw material is complete, the write-up
is a synthesis step.

### Recon details / attack surface report

Same starting point as the timeline — `list_runs_by_target` for the
target(s) in scope, then `read_artifact` against the runs that matter —
but this is entirely a client-side synthesis task, not a built-in export.
Slickchook has no "attack surface report" tool; it hands back raw run
records and raw artifact content, and `SKILL.md`'s own §4 ("Summarize
findings and recommended actions") is the guidance for turning that into
the actual write-up: what was found, across which phases, what's worth a
human's attention first and why.

### An importable Burp Suite URL list

Run a URL-export-capable plugin (see `PLUGINS.md`) against the URLs
discovered so far, then retrieve its output via `list_run_artifacts` /
`read_artifact`. The result is a plain-text list, one URL per line —
`RUNNER.md`'s own "Importing exported URLs into Burp Suite" section
covers exactly how that file goes into Burp (native bulk scope import,
the **Add to SiteMap+** BApp, or a universal proxy-replay fallback) — see
that section rather than duplicate it here.

### The full artifact archive

Walk every run recorded for the in-scope target(s) — `list_runs_by_target`
to enumerate them, `list_run_artifacts` for each `run_id` to see what it
wrote, `read_artifact` to pull each file back. Nothing is filtered or
summarized in this path; it's the complete, unmodified set of whatever
each plugin actually wrote under `/artifacts` for every run, kept for
reference and hand-off. This is `SKILL.md`'s §5 in practice — the
companion, raw-data step to the summary/report above, not a replacement
for it.
