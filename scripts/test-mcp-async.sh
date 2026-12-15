#!/usr/bin/env bash
# Runs on: the client container (or the server VM, like test-mcp-live.sh).
# Starts one plugin via start_plugin and polls plugin_status until it ends.
#   scripts/test-mcp-async.sh '{"plugin":"...","input":{...}}'
# See scripts/mcp-client.sh for MCP_URL / MCP_CURL_OPTS. Set
# MCP_POLL_NEW_SESSION=1 to poll from a fresh MCP session, confirming a job
# stays visible across sessions.
set -euo pipefail
# shellcheck source=scripts/mcp-client.sh
source "$(dirname "${BASH_SOURCE[0]}")/mcp-client.sh"

REQUEST="${1:?usage: $0 '{\"plugin\":...,\"input\":{...}}'}"

mcp_initialize slickchook-async-test
mcp_call 2 start_plugin "${REQUEST}"
TEXT=$(mcp_tool_text "${MCP_RESPONSE}")
JOB_ID=$(jq -r '.job_id // empty' <<<"${TEXT}")
[[ -n ${JOB_ID} ]] || { echo "failed to obtain job id: ${TEXT}" >&2; exit 1; }
echo "MCP async job started"
echo "  job_id: ${JOB_ID}"
echo "  status: running"

if [[ ${MCP_POLL_NEW_SESSION:-0} == 1 ]]; then
  mcp_initialize slickchook-async-test-poller
  echo "  polling from a new MCP session"
fi

for _ in $(seq 1 900); do
  mcp_call 3 plugin_status "{\"job_id\":\"${JOB_ID}\"}"
  TEXT=$(mcp_tool_text "${MCP_RESPONSE}")
  # plugin_status reports the job's own state (running/completed/cancelled);
  # the plugin run's result is a JSON document carried as a string in .result.
  JOB_STATUS=$(jq -r '.status // empty' <<<"${TEXT}" 2>/dev/null || true)
  if [[ ${JOB_STATUS} == completed || ${JOB_STATUS} == cancelled ]]; then
    RESULT=$(jq -r '.result // "{}"' <<<"${TEXT}")
    jq -e . >/dev/null 2>&1 <<<"${RESULT}" || RESULT=$(jq -n --arg raw "${RESULT}" '{raw: $raw}')
    echo
    echo "MCP async job ${JOB_STATUS}"
    echo "  plugin: $(jq -r '.plugin // "unknown"' <<<"${RESULT}")"
    echo "  status: $(jq -r '.status // "unknown"' <<<"${RESULT}")"
    echo "  exit code: $(jq -r '.exit_code // "none"' <<<"${RESULT}")"
    echo "  artifact directory: $(jq -r '.artifact_dir // "none"' <<<"${RESULT}")"
    echo
    echo "Detailed result:"
    jq . <<<"${RESULT}"
    for key in stdout_artifact stderr_artifact; do
      path=$(jq -r ".${key} // empty" <<<"${RESULT}")
      [[ -f ${path} ]] && { echo "--- ${key} snippet ---"; sed -n '1,80p' "${path}"; }
    done
    exit 0
  fi
  sleep 1
done
echo 'timed out waiting for async plugin' >&2
exit 1
