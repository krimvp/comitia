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
    printf '%s\n' "$context" >"$trial/context"
    seed send --context-id "$context" --dedupe-key welcome \
        --body "Welcome to Comitia. Use Manage access to invite a reviewer." >/dev/null
    mv "$trial" /data/local
    export COMITIA_DB=/data/local/comitia.db
fi

if [ -n "${COMITIA_RS_POSTGRES_URL_FILE:-}" ] && ! cmp -s /runtime/identity /data/local/identity; then
    echo 'Owner volume belongs to a different database. Check the local trial volumes.' >&2
    exit 1
fi

if [ "${1:-}" = sso ]; then
    context=$(cat /data/local/context)
    echo "$context" | grep -Eq '^[0-9a-f]{32}$'
    ca=$(cat /issuer/ca.crt)
    provisioner=$(cat /issuer/provisioner.sha256)
    echo "$provisioner" | grep -Eq '^[0-9a-f]{64}$'
    cat >/data/local/identity.toml <<POLICY
issuer = "https://127.0.0.1:8443/realms/comitia"
audience = "urn:comitia:api"
max_token_age_seconds = 300

[agents]
enabled = true
provisioner_sha256 = "$provisioner"

[browser]
client_id = "inspector"
redirect_uri = "https://127.0.0.1:8443/ui/"
scope = "openid"
issuer_ca_pem = """
$ca
"""

[[group_roles]]
group = "reviewers"
context_id = "$context"
role = "observer"

[[group_roles]]
group = "facilitators"
context_id = "$context"
role = "facilitator"
POLICY
    # Create each identity once using the local administrator before serving.
    # The separate worker gets no administrator credential from Comitia.
    agent() {
        test ! -f "/data/local/$1.id" || return 0
        sid=$(printf '{"name":"%s","owner":"Demo team","mode":"managed","role":"%s","context_id":"%s"}' "$1" "$2" "$context" |
            comitia-rs --identity-policy /data/local/identity.toml --credential-file /data/local/owner.token call agents/create |
            sed -nE 's/.*"session_id":"([0-9a-f]{32})".*/\1/p')
        test -n "$sid"
        printf '%s\n' "$sid" >"/data/local/$1.id"
    }
    agent review-worker worker
    agent audit-reader reader
    exec comitia-rs --identity-policy /data/local/identity.toml serve
fi

echo 'Open /ui/ and sign in with the owner token stored in /data/local/owner.token.'
exec comitia-rs serve
