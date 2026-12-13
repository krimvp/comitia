#!/bin/sh
set -eu
umask 077

# COMITIA_DB is the SQLite fallback. A configured PostgreSQL URL takes
# precedence. Keep the owner token and any SQLite store together on disk.
if [ ! -e /data/local ]; then
    trial=$(mktemp -d /data/init.XXXXXXXX)
    export COMITIA_DB="$trial/comitia.db"
    if [ -n "${COMITIA_RS_POSTGRES_URL_FILE:-}" ]; then
        cp /runtime/identity "$trial/identity"
    fi
    seed() {
        comitia-rs --credential-file "$trial/owner.token" "$@"
    }
    # Only parse fixed, locally generated responses from the matching CLI.
    get_id() {
        sed -nE 's/.*"id":"([0-9a-f]{32})".*/\1/p'
    }
    owner=$(COMITIA_BOOTSTRAP_CREDENTIAL="$(head -c 32 /dev/urandom | base64)" \
        comitia-rs bootstrap --name Owner --ttl 720h)
    printf '%s\n' "$owner" | sed -nE 's/.*"Token":"(ct_[0-9a-f]{64})".*/\1/p' >"$trial/owner.token"
    unset owner
    test -s "$trial/owner.token"
    workspace=$(seed workspace-create --name Local | get_id)
    test -n "$workspace"
    context=$(seed context-create --workspace-id "$workspace" --name Review | get_id)
    test -n "$context"
    seed send --context-id "$context" --dedupe-key welcome \
        --body "Welcome to Comitia. Use Manage access to invite a reviewer." >/dev/null
    mv "$trial" /data/local
    export COMITIA_DB=/data/local/comitia.db
fi

if [ -n "${COMITIA_RS_POSTGRES_URL_FILE:-}" ] && ! cmp -s /runtime/identity /data/local/identity; then
    echo 'Owner volume belongs to a different database. Check the local trial volumes.' >&2
    exit 1
fi

echo 'Open /ui/ and sign in with the owner token stored in /data/local/owner.token.'
exec comitia-rs serve
