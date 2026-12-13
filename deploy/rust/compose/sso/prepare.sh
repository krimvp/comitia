#!/bin/sh
set -eu
umask 077

# Never change credentials behind a realm already imported by Keycloak.
if [ ! -e /realm/comitia-realm.json ]; then
    openssl rand -hex 32 >/private/keycloak.secret
    openssl rand -hex 32 >/private/installation
    printf 'cp_%s\n' "$(openssl rand -hex 32)" >/private/provisioner.token
    alice=$(openssl rand -hex 12)
    bob=$(openssl rand -hex 12)
    casey=$(openssl rand -hex 12)
    printf 'alice %s\nbob %s\ncasey %s\n' "$alice" "$bob" "$casey" >/realm/accounts
    # Keep generated secrets off the process command line.
    sed -f - /demo/realm.json >/realm/realm.tmp <<REPLACEMENTS
s/@PROVISIONER@/$(cat /private/keycloak.secret)/
s/@ALICE@/$alice/
s/@BOB@/$bob/
s/@CASEY@/$casey/
REPLACEMENTS
    mv /realm/realm.tmp /realm/comitia-realm.json
fi

if [ ! -s /private/provisioner.token ] || [ ! -s /private/keycloak.secret ] || [ ! -s /private/installation ]; then
    echo 'Missing provisioning keys or old demo realm. Use a fresh SSO project.' >&2
    exit 1
fi
printf '%s' "$(cat /private/provisioner.token)" | sha256sum | cut -d' ' -f1 >/issuer/provisioner.sha256
chmod 0644 /issuer/provisioner.sha256

# The CA signing key lives only on tmpfs.
if [ ! -f /tls/server.crt ] || ! openssl x509 -in /tls/server.crt -noout -checkend 86400; then
    openssl req -x509 -newkey rsa:2048 -nodes -days 31 -subj '/CN=Comitia local trial CA' \
        -addext basicConstraints=critical,CA:TRUE -addext keyUsage=critical,keyCertSign,cRLSign \
        -keyout /tmp/ca.key -out /issuer/ca.crt
    openssl req -new -newkey rsa:2048 -nodes -subj '/CN=127.0.0.1' \
        -keyout /tls/server.key -out /tmp/server.csr
    cat >/tmp/extensions <<'CERT'
subjectAltName=IP:127.0.0.1
basicConstraints=critical,CA:FALSE
keyUsage=critical,digitalSignature,keyEncipherment
extendedKeyUsage=serverAuth
subjectKeyIdentifier=hash
authorityKeyIdentifier=keyid
CERT
    openssl x509 -req -in /tmp/server.csr -days 30 -CA /issuer/ca.crt -CAkey /tmp/ca.key \
        -CAcreateserial -CAserial /tmp/serial -extfile /tmp/extensions -out /tls/server.crt
fi
openssl x509 -in /tls/server.crt -noout -fingerprint -sha256 >/realm/fingerprint
chmod 0644 /issuer/ca.crt
