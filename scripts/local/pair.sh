#!/usr/bin/env bash
# Create two limited sessions on the managed macOS service.
set +x
set -euo pipefail
umask 077

pair_sessions() {
  unset COMITIA_SERVER_URL COMITIA_CREDENTIAL COMITIA_SESSION_FILE
  local_wrapper="$HOME/Library/Application Support/Comitia/bin/comitia-local"
  session_a=$("$local_wrapper" new-session --name codex --permissions read,write,claim --ttl 2h --grant-ttl 1h --context-name first-handoff)
  context_id=$(printf '%s' "$session_a" | jq -r '.context_id')
  session_b=$("$local_wrapper" new-session --name claude --permissions read,write,claim --ttl 2h --grant-ttl 1h --context-id "$context_id")
  file_a=$(printf '%s' "$session_a" | jq -r '.session_file')
  file_b=$(printf '%s' "$session_b" | jq -r '.session_file')
  "$local_wrapper" --session-file "$file_a" send --context-id "$context_id" \
    --dedupe-key first-handoff --body 'Codex ready for Claude'
  "$local_wrapper" --session-file "$file_b" replay --context-id "$context_id" --after 0
  "$local_wrapper" --session-file "$file_b" participants --context-id "$context_id"
  task_id=$("$local_wrapper" --session-file "$file_a" task-create \
    --context-id "$context_id" --title 'Shared first task' | jq -r '.ID')
  claim_file="$pair_dir/claim.json"
  "$local_wrapper" --session-file "$file_b" task-claim --task-id "$task_id" --lease 5m >"$claim_file"
  jq -e --arg task "$task_id" '.Task.ID == $task and (.Token | length > 0)' "$claim_file" >/dev/null
  jq -er .Token "$claim_file" >"$pair_dir/token"
  "$local_wrapper" --session-file "$file_b" task-complete --task-id "$task_id" \
    --lease-version "$(jq -er .Task.LeaseVersion "$claim_file")" --claim-token-file "$pair_dir/token" |
    jq -e '.Status == "completed"' >/dev/null
  printf 'Context: %s\nCodex session file: %s\nClaude session file: %s\n' "$context_id" "$file_a" "$file_b"
  echo 'Claude claimed and completed the example task.'
}

if [[ ${BASH_SOURCE[0]} == "$0" ]]; then
  pair_dir=$(mktemp -d)
  trap 'rm -r -- "$pair_dir"' EXIT
  pair_sessions
fi
