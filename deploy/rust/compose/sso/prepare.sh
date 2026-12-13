#!/bin/sh
set -eu
umask 077

# Never change credentials behind a realm already imported by Keycloak.
if [ ! -e /realm/comitia-realm.json ]; then
    alice=$(openssl rand -hex 12)
    bob=$(openssl rand -hex 12)
    casey=$(openssl rand -hex 12)
    printf 'alice %s\nbob %s\ncasey %s\n' "$alice" "$bob" "$casey" >/realm/accounts
    sed -e "s/@ALICE@/$alice/" -e "s/@BOB@/$bob/" -e "s/@CASEY@/$casey/" \
        /demo/realm.json >/realm/realm.tmp
    mv /realm/realm.tmp /realm/comitia-realm.json
fi

# The signing key lives only on tmpfs. The daemon gets the public CA alone.
if [ ! -f /tls/server.crt ] || ! openssl x509 -in /tls/server.crt -noout -checkend 86400; then
    openssl req -x509 -newkey rsa:2048 -nodes -days 31 -subj '/CN=Comitia local trial CA' \
        -addext basicConstraints=critical,CA:TRUE -keyout /tmp/ca.key -out /issuer/ca.crt
    openssl req -new -newkey rsa:2048 -nodes -subj '/CN=127.0.0.1' \
        -keyout /tls/server.key -out /tmp/server.csr
    printf 'subjectAltName=IP:127.0.0.1\nbasicConstraints=critical,CA:FALSE\nextendedKeyUsage=serverAuth\n' >/tmp/extensions
    openssl x509 -req -in /tmp/server.csr -days 30 -CA /issuer/ca.crt -CAkey /tmp/ca.key \
        -CAcreateserial -CAserial /tmp/serial -extfile /tmp/extensions -out /tls/server.crt
fi
openssl x509 -in /tls/server.crt -noout -fingerprint -sha256 >/realm/fingerprint
chmod 0644 /issuer/ca.crt
