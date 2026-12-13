#!/usr/bin/env bash
# Exercise the CronJob script over verified TLS in a disposable network namespace.
set +x
set -euo pipefail
cd "$(dirname "$0")"
umask 077
image=$(awk '/^  image: /{print $2}' values.yaml)
work=$(mktemp -d)
container=
cleanup() {
  if [[ -n $container ]]; then docker rm -f "$container" >/dev/null; fi
  rm -rf -- "$work"
}
trap cleanup EXIT
mkdir -m 0750 "$work/server" "$work/auth"
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj '/CN=localhost' \
  -addext "subjectAltName=IP:127.0.0.1" \
  -keyout "$work/server/tls.key" -out "$work/server/tls.crt" 2>/dev/null
cp "$work/server/tls.crt" "$work/auth/ca.crt"
openssl rand -hex 32 >"$work/server/password"
password=$(openssl rand -hex 32)
printf '127.0.0.1:5432:postgres:comitia_backup:%s\n' "$password" >"$work/auth/pgpass"
chmod 0440 "$work/server/"* "$work/auth/"*
common=(--rm --user 70:70 --group-add "$(id -g)" --read-only --cap-drop=ALL
        --security-opt=no-new-privileges --tmpfs /tmp:uid=70,gid=70,mode=700)
container=$(docker run "${common[@]}" --network none -d -v "$work/server:/server:ro" \
  --tmpfs /var/lib/postgresql/data:uid=70,gid=70,mode=700 \
  --tmpfs /var/run/postgresql:uid=70,gid=70,mode=700 \
  -e POSTGRES_PASSWORD_FILE=/server/password --entrypoint /bin/sh "$image" -ec '
    cp /server/tls.key /tmp/key
    chmod 0600 /tmp/key
    exec docker-entrypoint.sh postgres -c ssl=on -c ssl_cert_file=/server/tls.crt -c ssl_key_file=/tmp/key
  ')
for _ in {1..120}; do
  if docker exec "$container" pg_isready -h 127.0.0.1 -U postgres >/dev/null; then break; fi
  sleep 0.25
done
sql=(docker exec -i "$container" psql -X -U postgres -v ON_ERROR_STOP=1)
"${sql[@]}" >/dev/null <<SQL
CREATE ROLE comitia_backup LOGIN;
CREATE SCHEMA comitia;
CREATE TABLE comitia._sqlx_migrations (version int);
INSERT INTO comitia._sqlx_migrations VALUES (42);
GRANT USAGE ON SCHEMA comitia TO comitia_backup;
GRANT SELECT ON ALL TABLES IN SCHEMA comitia TO comitia_backup;
CREATE DATABASE rehearsal;
SQL
printf '%s\n%s\n' "$password" "$password" | "${sql[@]}" -c '\password comitia_backup' >/dev/null 2>&1
unset password
run_backup() {
  docker run "${common[@]}" --network "container:$container" \
    --tmpfs /archive:uid=70,gid=70,mode=700 -v "$work/auth:/auth:ro" -v "$PWD/files:/files:ro" \
    -e PGHOST=127.0.0.1 -e PGDATABASE=postgres -e PGUSER=comitia_backup -e PGSSLMODE=verify-full \
    -e PGSSLROOTCERT=/auth/ca.crt -e PGPASSFILE=/tmp/pgpass --entrypoint /bin/sh "$image" -ec '
      sh /files/backup.sh >&2
      cd /archive/comitia-*
      pg_restore --no-owner --no-privileges --file=- comitia.dump
    '
}
run_backup | "${sql[@]}" -d rehearsal >/dev/null
test "$("${sql[@]}" -d rehearsal -Atc "SELECT version FROM comitia._sqlx_migrations")" = 42
"${sql[@]}" -c "REVOKE SELECT ON comitia._sqlx_migrations FROM comitia_backup" >/dev/null
if run_backup >"$work/output" 2>"$work/error"; then exit 1; fi
grep -q 'Comitia backup failed' "$work/error"
echo 'Verified backup, isolated SQL restore and failure on lost access'
