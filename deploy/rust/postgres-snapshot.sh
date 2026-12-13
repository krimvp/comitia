#!/usr/bin/env bash
# Read from the operator's comitia_backup service. Never write to the source.
set -euo pipefail
umask 077

if [[ $# != 1 || $1 != /* || ! -d $1 ]]; then
    echo "Usage: bash deploy/rust/postgres-snapshot.sh /absolute/private/backup-directory" >&2
    exit 2
fi

work=$(mktemp -d "$1/comitia.XXXXXXXX")
trap 'echo "Incomplete backup at $work. Discard it." >&2' ERR
cd "$work"
pg_dump --dbname='service=comitia_backup sslmode=verify-full' --no-password \
    --format=custom --schema=comitia --no-privileges --file=comitia.dump
pg_restore --list comitia.dump >contents.txt
sha256sum comitia.dump >comitia.sha256
printf '%s\n' "$work"
