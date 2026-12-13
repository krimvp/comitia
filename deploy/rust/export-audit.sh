#!/usr/bin/env bash
# Export one consistent snapshot to a new file. The consumer deduplicates
# on deployment and event ID, including late commits and restored databases.
set -euo pipefail
umask 077
if [[ $# != 1 || $1 != /* || ! -d $1 ]]; then
    echo "Usage: bash deploy/rust/export-audit.sh /absolute/private/directory" >&2
    exit 2
fi
work=$(mktemp -d "$1/.audit.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
psql -XqAt --no-password --dbname='service=comitia_audit sslmode=verify-full' \
    -v ON_ERROR_STOP=1 >"$work/events" <<'SQL'
BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY;
SET LOCAL TIME ZONE 'UTC';
SET LOCAL search_path = pg_catalog;
SELECT json_build_object('id',id,'occurred_at',occurred_at,'session_id',session_id,
    'operation',operation,'context_id',context_id,'subject_id',subject_id,
    'authentication',authentication)
FROM comitia.audit_events ORDER BY occurred_at,id;
COMMIT;
SQL
file="$1/audit-$(date -u +%Y%m%dT%H%M%SZ)-${work##*.}.ndjson"
ln "$work/events" "$file"
printf '%s\n' "$file"
