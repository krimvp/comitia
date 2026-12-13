# Signed access tokens for the Rust daemon

The optional verifier accepts signed JWT **access tokens** from one pinned issuer. The issuer handles login, MFA and token issuance. This crate performs no discovery, key downloads, token introspection or browser login. The [RFC 9068 access token type](https://www.rfc-editor.org/rfc/rfc9068.html#section-2.1) distinguishes access tokens from OIDC ID tokens. This is a restricted verifier, with no claim of full OAuth profile support.

## Policy

Create a non-administrative session per subject with only the required conversation grants. Use the existing session ID, never its secret token. Dedicate each session to a single subject to preserve audit attribution. Get the issuer, API-specific audience and RSA signing keys from your trusted provider configuration. Use the stable subject identifier from that issuer. Avoid email addresses or display names that can be reassigned.

Save a separate TOML file in an operator-controlled directory. The file must be regular, at most 1 MiB and, on Unix, protected against group and world writes. Mode 0600 is recommended. Replace the illustrative key modulus and subject binding before use.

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

- Each `keys` entry maps a provider key ID to the public RSA modulus and exponent as unpadded base64url JWK values. Use 2048–8192 bit keys with exponent 65537. Keep private signing keys with the issuer.
- Each `bindings` entry maps one exact `sub` claim to a unique 32-character lowercase hexadecimal Comitia session ID. Unbound subjects are rejected. The service must still check the bound session's status, expiry, grants and conversation permissions in its database transaction.
- `required_group` is optional. When configured, the token must carry the exact group in a `groups` array of strings. Group membership alone grants no session or conversation access.
- `max_token_age_seconds` defaults to 300 and accepts 1–900. The effective deadline is the earlier of `exp` and `iat + max_token_age_seconds`. There is no clock skew allowance. Synchronize issuer and daemon clocks.

## Verification and rotation

Supply the policy to the daemon through `--identity-policy PATH`. Validate it before deploying. Only the exact HTTPS issuer and configured audience are accepted. The audience may be a string or a singleton array. Tokens are capped at 4096 bytes. The protected header accepts only `alg` equal to `RS256`, a pinned `kid` and `typ` equal to `at+jwt` or `application/at+jwt`. Required claims are `iss`, `sub`, `aud`, `iat` and `exp`. Optional `nbf` is enforced. Times must be integer Unix seconds.

For a planned rotation, pin the new public key under its own ID alongside the existing key and restart the daemon. Switch issuer signing keys, wait for the old acceptance window to close, then remove the old pin and restart. For immediate removal, revoke the local session before deleting a binding. IdP revocations and group changes are invisible to an offline verifier until tokens expire or local access is revoked. Send bearer tokens only over trusted encrypted connections and keep them out of logs.
