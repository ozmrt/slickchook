#!/usr/bin/env bash
# Runs on: the client container, to check its connection through Caddy (see
# CLIENT_SETUP.md); also usable on the server VM via --resolve to 127.0.0.1.
# Runs initialize, tools/list, list_plugins, then one run_plugin call per
# argument against a live Slickchook MCP endpoint, printing every response.
#   scripts/test-mcp-live.sh [--human] '{"plugin":"...","input":{...}}' ...
# See scripts/mcp-client.sh for MCP_URL / MCP_CURL_OPTS.
set -euo pipefail
# shellcheck source=scripts/mcp-client.sh
source "$(dirname "${BASH_SOURCE[0]}")/mcp-client.sh"

HUMAN=false
if [[ ${1:-} == "--human" ]]; then
  HUMAN=true
  shift
  command -v jq >/dev/null || {
    echo "--human requires jq (install it with: sudo apt-get install jq)" >&2
    exit 1
  }
fi

print_response() {
  if [[ ${HUMAN} == true ]]; then
    printf '\n--- MCP response ---\n'
    jq . <<<"$1"
  else
    printf '%s\n' "$1"
  fi
}

mcp_initialize slickchook-live-test
print_response "${MCP_RESPONSE}"
mcp_post '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}'
print_response "${MCP_RESPONSE}"
mcp_call 3 list_plugins '{}'
print_response "${MCP_RESPONSE}"

id=10
for call in "$@"; do
  mcp_call "${id}" run_plugin "${call}"
  print_response "${MCP_RESPONSE}"
  id=$((id + 1))
done
