# Sign in with an access token

Your identity provider handles sign-in and multi-factor authentication.
Comitia checks the signed JWT access token offline and maps its subject to
a local session. The service checks that session's expiry, revocation and
conversation grants on each request.

Use [access tokens](https://www.rfc-editor.org/rfc/rfc9068.html#section-2.1).
Comitia rejects ID tokens. The daemon accepts one configured issuer and has
no browser login, key discovery, downloads or token introspection.

## Policy

Create a separate [federated session](../../docs/shared-server.md#federated-sign-in)
for each person. Keep it non-administrative. Grant only the conversations they need. Use the provider's stable subject ID. Emails and
display names may change hands.

Store the policy in a regular TOML file of at most 1 MiB. Keep the directory
under operator control. Use mode `0600` on Unix. Comitia refuses files that
allow group or public writes.

Replace the sample issuer, audience, public key and binding.

```toml
issuer = "https://login.example.org/team"
audience = "urn:comitia:api"
required_group = "comitia-users"
max_token_age_seconds = 300

[keys]
"access-key-1" = { n = "REPLACE_WITH_PUBLIC_JWK_N", e = "AQAB" }

[bindings]
"user:alice" = "0123456789abcdef0123456789abcdef"
```

| Setting | Rule |
| --- | --- |
| `keys` | Map each trusted key ID to its public RSA modulus and exponent as unpadded base64url JWK values. Use 2048–8192 bits and exponent 65537. Keep private keys with the issuer. |
| `bindings` | Map each exact `sub` claim to a unique 32-character lowercase hexadecimal session ID. Never put session credentials here. |
| `required_group` | Optional. The token must contain this exact name in a string array called `groups`. A group alone grants no access. |
| `max_token_age_seconds` | 1–900 seconds. Defaults to 300. Access ends at the earlier of `exp` and `iat + max_token_age_seconds`. |

## Verification and rotation

Check the policy, then start the daemon with the same `--identity-policy`
file and [database settings](../comitia-config/README.md).

```sh
comitia-rs --config runtime.toml --identity-policy identity.toml config validate
```

- Accept tokens up to 4096 bytes over trusted encrypted connections only. Keep bearer tokens out of logs.
- The protected header allows only `alg` of `RS256`, a pinned `kid` and `typ` of `at+jwt` or `application/at+jwt`.
- Require `iss`, `sub`, `aud`, `iat` and `exp`. The HTTPS issuer and audience must match exactly. The audience may be a string or a one-element array.
- Use integer Unix seconds. Comitia checks optional `nbf` and allows no clock skew. Synchronize both clocks.

**Rotate a key.** Add the new public key under a new ID and restart. Switch
the issuer to the new key. After old tokens expire, remove the old key and
restart again.

**Remove access now.** Revoke the local session before removing the binding.
Changes at the provider, including group removal, may take until token expiry
to reach an offline verifier.
