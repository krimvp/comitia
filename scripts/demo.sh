#!/usr/bin/env bash
# Run in a child shell. Tests also call these steps in a disposable HOME.
set +x
set -euo pipefail
umask 077

demo_stop_server() {
  if [[ -n ${server_pid:-} ]]; then
    kill "$server_pid" 2>/dev/null || true
    wait "$server_pid" 2>/dev/null || true
    server_pid=
  fi
}

demo_stop() {
  demo_stop_server
  rm -r -- "$demo"
}

demo_server() {
  server_pid=
  demo=$(mktemp -d)
  demo=$(cd "$demo" && pwd -P)
  trap demo_stop EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM
  binary=$(cargo build --locked --bin comitia --message-format=json-render-diagnostics |
    jq -r 'select(.target.name=="comitia" and .executable != null) | .executable')
  cp "$binary" "$demo/comitia"
  # Keep the demo independent of a running installation or remote collector.
  for setting in "${!COMITIA_@}" "${!OTEL_@}"; do unset "$setting"; done
  export COMITIA_RS_SQLITE_PATH="$demo/comitia.db"
  owner_json=$(COMITIA_BOOTSTRAP_CREDENTIAL="$(python3 -c 'import secrets; print(secrets.token_hex(32))')" \
    "$demo/comitia" bootstrap --name owner --ttl-seconds 14400)
  printf '%s' "$owner_json" | jq -er .credential.Token >"$demo/owner.token"
  owner_call() { "$demo/comitia" --credential-file "$demo/owner.token" call "$1"; }
  workspace_id=$(printf '%s' '{"name":"Demo"}' | owner_call workspaces/create | jq -er .workspace.id)
  context_id=$(jq -nc --arg w "$workspace_id" --arg name "${1:-Review}" '{create_context:{workspace_id:$w,name:$name}}' \
    | owner_call contexts/create | jq -er .context.id)
  agent_json=$(jq -nc --arg c "$context_id" --arg name "${2:-Reviewer}" '{delegate:{principal_name:$name,ttl_seconds:7200,
    grants:[{context_id:$c,permissions:7,expires_at:(now+3600 | todate)}]}}' \
    | owner_call sessions/delegate)
  printf '%s' "$agent_json" | jq -er .credential.token >"$demo/agent.token"
  agent_call() { "$demo/comitia" --credential-file "$demo/agent.token" call "$1"; }
  demo_listen
}

demo_listen() {
  unset COMITIA_SERVER_URL
  : >"$demo/server.log"
  "$demo/comitia" serve --listen 127.0.0.1:0 >"$demo/server.log" 2>&1 &
  server_pid=$!
  attempts=0
  until grep -q '^listen=' "$demo/server.log"; do
    kill -0 "$server_pid"
    attempts=$((attempts+1))
    test "$attempts" -lt 100
    sleep 0.1
  done
  COMITIA_SERVER_URL="http://$(sed -n 's/^listen="\([^"]*\)"$/\1/p' "$demo/server.log")"
  export COMITIA_SERVER_URL
}

demo_start() {
  demo_server
  local request first retry
  request=$(jq -nc --arg c "$context_id" '{context_id:$c,message:{dedupe_key:"intro",body:"Ready for review"}}')
  first=$(agent_call messages/append <<<"$request" | jq -er '.message.id')
  demo_stop_server
  demo_listen
  retry=$(agent_call messages/append <<<"$request" | jq -er '.message.id')
  test "$first" = "$retry"
  jq -nc --arg c "$context_id" '{context_id:$c}' | agent_call messages/replay |
    jq -e --arg id "$first" '[.messages[].id] == [$id] and .messages[0].sequence == 1' >/dev/null
  echo 'Retry after restart returned the same ID. One message stored.'
}

demo_launcher() {
  printf '%s\n' "$COMITIA_SERVER_URL" >"$demo/server.url"
  cat >"$demo/demo-mcp" <<'SH'
#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
exec "$root/comitia" --server-url "$(cat "$root/server.url")" \
  --credential-file "$root/agent.token" "$@"
SH
  chmod 700 "$demo/demo-mcp"
  "$demo/demo-mcp" server-info >/dev/null
}

demo_lease() {
  task_id=$(jq -nc --arg c "$context_id" '{context_id:$c,task:{title:"Review"}}' \
    | agent_call tasks/create | jq -er .task.id)
  jq -nc --arg t "$task_id" '{task_id:$t,lease_seconds:300}' \
    | agent_call tasks/claim >"$demo/claim.json"
  jq -ec '.claim | {task_id:.task.id,claim_token:.token,lease_version:.task.lease_version,lease_seconds:300}' \
    "$demo/claim.json" | agent_call tasks/renew >"$demo/renewed.json"
  jq -ec '.claim | {task_id:.task.id,claim_token:.token,lease_version:.task.lease_version}' \
    "$demo/renewed.json" | agent_call tasks/complete >"$demo/completed.json"
  jq -e '.task.status == "completed"' "$demo/completed.json" >/dev/null
}

if [[ ${BASH_SOURCE[0]} == "$0" ]]; then
  case "${1:-}" in
    ""|--serve) ;;
    *) echo "Usage: bash scripts/demo.sh [--serve]" >&2; exit 2 ;;
  esac
  cd "$(dirname "$0")/.."
  demo_start
  demo_launcher
  demo_lease
  echo 'Message stored. Task claimed, renewed and completed.'
  if [[ ${1:-} == --serve ]]; then
    jq -nc --arg c "$context_id" '{context_id:$c,name:"Observer",role:"observer",ttl_seconds:3600}' |
      owner_call contexts/assign | jq -er .token >"$demo/observer.token"
    printf 'Inspector %s/ui/\nContext %s\n' "$COMITIA_SERVER_URL" "$context_id"
    printf 'Observer token file %s/observer.token\nOwner token file %s/owner.token\n' "$demo" "$demo"
    printf 'MCP command %s/demo-mcp mcp\nPress Ctrl+C to stop and remove the demo.\n' "$demo"
    wait "$server_pid"
  fi
fi
