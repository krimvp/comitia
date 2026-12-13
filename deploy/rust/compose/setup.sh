#!/bin/sh
set -eu
umask 077
sql() {
    psql -XqAt -v ON_ERROR_STOP=1 -h /var/run/postgresql -U postgres -d comitia "$@"
}
password() {
    head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n'
}
install_role() {
    secret=$(password)
    test "${#secret}" = 64
    printf '%s\n%s\n' "$secret" "$secret" | sql -c "\\password comitia_$1"
    printf 'postgresql://comitia_%s:%s@127.0.0.1:5432/comitia?sslmode=disable\n' "$1" "$secret" >"$2"
}

# Refuse to pair retained credentials with a replacement or unrelated store.
identity=$(sql -c 'SELECT system_identifier FROM pg_control_system()')
test -n "$identity"
if [ ! -f /runtime/identity ]; then
    test ! -e /runtime/url
    test -z "$(sql -c "SELECT 1 FROM pg_namespace WHERE nspname='comitia'")"
    printf '%s\n' "$identity" >/runtime/identity
fi
if [ "$identity" != "$(cat /runtime/identity)" ]; then
    echo 'Database identity changed. Check the local trial volumes.' >&2
    exit 1
fi
if [ -e /runtime/initialized ] && [ ! -s /runtime/url ]; then
    echo 'Missing runtime credential. Check the local trial volumes.' >&2
    exit 1
fi
if [ ! -e /runtime/url ]; then
    if [ -z "$(sql -c "SELECT 1 FROM pg_namespace WHERE nspname='comitia'")" ]; then
        sql -f /setup/roles.sql
    fi
    install_role runtime /runtime/url.new
    mv /runtime/url.new /runtime/url
fi
if [ ! -e /runtime/initialized ]; then
    install_role migrator /tmp/migrator
    comitia-rs --postgres-url-file /tmp/migrator db migrate
    sql -c 'SET ROLE comitia_migrator' -f /setup/grants.sql
    sql -c 'ALTER ROLE comitia_migrator PASSWORD NULL'
    touch /runtime/initialized
fi
comitia-rs --postgres-url-file /runtime/url db verify
if [ "$(sql -c 'SET ROLE comitia_runtime' -f /setup/runtime_privileges.sql)" != t ]; then
    echo 'Unexpected PostgreSQL runtime grants.' >&2
    exit 1
fi
