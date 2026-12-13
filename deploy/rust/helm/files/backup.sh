#!/bin/sh
# The Job mounts a private PVC at /archive and a read-only Secret at /auth.
set -eu
umask 077
trap 'rc=$?; if [ "$rc" -ne 0 ]; then echo "Comitia backup failed" >&2; fi' EXIT
cp /auth/pgpass "$PGPASSFILE"
chmod 0600 "$PGPASSFILE"
work=$(mktemp -d /archive/.partial.XXXXXXXX)
cd "$work"
pg_dump --no-password --format=custom --schema=comitia --no-privileges --file=comitia.dump
pg_restore --list comitia.dump >contents.txt
grep -q 'TABLE DATA comitia _sqlx_migrations ' contents.txt
# Read and decompress every record, without connecting to a restore target.
pg_restore --exit-on-error --file=/dev/null comitia.dump
sha256sum comitia.dump >comitia.sha256
sha256sum -c comitia.sha256
cd /archive
archive="comitia-$(date -u +%Y%m%dT%H%M%SZ)-${work##*.}"
mv "$work" "$archive"
echo "Verified Comitia archive $archive"
