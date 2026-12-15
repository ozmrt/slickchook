# Minimal MCP Streamable HTTP client helpers for the test-mcp-*.sh scripts.
# Source this file; it is not meant to be executed directly.
# Runs on: the client container (and the server VM for loopback checks).
# Needs bash, curl, jq and coreutils; copy it alongside the test-mcp-*.sh
# scripts, which source it from their own directory.
#
#   MCP_URL        endpoint (default http://127.0.0.1:8080/mcp)
#   MCP_CURL_OPTS  extra curl options, whitespace-separated, e.g. to go
#                  through the Caddy TLS front-end:
#                  MCP_URL=https://slickchook:8443/mcp \
#                  MCP_CURL_OPTS="--cacert /etc/caddy/tls/server.crt"
#
# Each request is one POST to MCP_URL; the response (a JSON body, or an SSE
# body whose `data:` lines carry JSON-RPC messages) comes back on that same
# POST. The session is carried by the Mcp-Session-Id header the server
# returns from `initialize`.

MCP_URL="${MCP_URL:-http://127.0.0.1:8080/mcp}"
MCP_PROTOCOL_VERSION="${MCP_PROTOCOL_VERSION:-2025-06-18}"
read -r -a MCP_EXTRA_CURL_OPTS <<<"${MCP_CURL_OPTS:-}"
MCP_SESSION_ID=""

# Results are returned in MCP_RESPONSE rather than on stdout: these
# functions must run in the calling shell (never inside "$(...)"), or the
# session id captured by initialize would be lost with the subshell.
MCP_RESPONSE=""

# mcp_post BODY - POSTs one JSON-RPC message and sets MCP_RESPONSE to every
# JSON-RPC message in the response, one per line. Fails on a non-2xx status.
mcp_post() {
  local headers body status=0
  headers=$(mktemp)
  body=$(mktemp)
  local -a session_header=()
  [[ -n ${MCP_SESSION_ID} ]] && session_header=(-H "mcp-session-id: ${MCP_SESSION_ID}")
  curl --silent --show-error --fail-with-body \
    "${MCP_EXTRA_CURL_OPTS[@]}" \
    -D "${headers}" -o "${body}" \
    -H 'content-type: application/json' \
    -H 'accept: application/json, text/event-stream' \
    -H "mcp-protocol-version: ${MCP_PROTOCOL_VERSION}" \
    "${session_header[@]}" \
    --data "$1" "${MCP_URL}" || status=$?
  if ((status != 0)); then
    echo "MCP request failed (curl exit ${status}): $(head -c 500 "${body}")" >&2
    rm -f -- "${headers}" "${body}"
    return 1
  fi
  if [[ -z ${MCP_SESSION_ID} ]]; then
    MCP_SESSION_ID=$(tr -d '\r' <"${headers}" | sed -n 's/^[Mm][Cc][Pp]-[Ss]ession-[Ii][Dd]: *//p' | tail -n 1)
  fi
  MCP_RESPONSE=$(sed -n 's/^data: //; /^{/p' "${body}")
  rm -f -- "${headers}" "${body}"
}

# mcp_initialize CLIENT_NAME - starts a new session (forgetting any previous
# one) and sets MCP_RESPONSE to the initialize result message.
mcp_initialize() {
  local result
  MCP_SESSION_ID=""
  mcp_post "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"${MCP_PROTOCOL_VERSION}\",\"capabilities\":{},\"clientInfo\":{\"name\":\"$1\",\"version\":\"1\"}}}"
  result=${MCP_RESPONSE}
  [[ -n ${MCP_SESSION_ID} ]] || { echo "server returned no Mcp-Session-Id" >&2; return 1; }
  mcp_post '{"jsonrpc":"2.0","method":"notifications/initialized"}'
  MCP_RESPONSE=${result}
}

# mcp_call ID TOOL ARGUMENTS_JSON - calls one tool and sets MCP_RESPONSE to
# the response message for that request id.
mcp_call() {
  mcp_post "{\"jsonrpc\":\"2.0\",\"id\":$1,\"method\":\"tools/call\",\"params\":{\"name\":\"$2\",\"arguments\":$3}}"
  MCP_RESPONSE=$(grep "\"id\":$1[,}]" <<<"${MCP_RESPONSE}" | tail -n 1 || true)
}

# mcp_tool_text RESPONSE - prints the first text content block of a
# tools/call response message.
mcp_tool_text() {
  jq -r '.result.content[0].text // empty' <<<"$1"
}
