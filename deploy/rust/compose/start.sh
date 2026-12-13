#!/bin/sh
set -eu
umask 077

# Publish the complete trial in one rename. A failed initialization never
# overwrites a database or leaves a half-created workspace at the live path.
if [ ! -e /data/local ]; then
    trial=$(mktemp -d /data/init.XXXXXXXX)
    seed() {
        comitia-rs --db "$trial/comitia.db" --credential-file "$trial/owner.token" "$@"
    }
    # Only parse fixed, locally generated responses from the matching CLI.
    get_id() {
        sed -nE 's/.*"id":"([0-9a-f]{32})".*/\1/p'
    }
    owner=$(COMITIA_BOOTSTRAP_CREDENTIAL="$(head -c 32 /dev/urandom | base64)" \
        comitia-rs --db "$trial/comitia.db" bootstrap --name Owner --ttl 720h)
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
fi

echo 'Open /ui/ and sign in with the output of docker compose exec comitia cat /data/local/owner.token'
exec comitia-rs serve
