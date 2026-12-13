# Sign in with an identity provider

Your provider handles sign-in and multi-factor authentication. Comitia checks
the signed [access token](https://www.rfc-editor.org/rfc/rfc9068.html#section-2.1)
and the user's local access on each request. Keep a separate local administrator.

[Try the local Keycloak demo](../../deploy/rust/compose/sso/README.md)
to see observer, facilitator and denied access before connecting a provider.

For workloads, [register an agent](agents.md). Each agent can use a
local credential or a dedicated OAuth client.

## Browser sign-in

Register a **public** OAuth client with the exact HTTPS callback for your
inspector, such as `https://comitia.example.org/ui/`. Allow authorization codes,
[PKCE with S256](https://www.rfc-editor.org/rfc/rfc9700.html#section-2.1.1)
and `response_mode=fragment`. Set the API scope and audience at the provider.
The client needs no secret.

Save this example as `identity.toml`. Replace the URLs, audience, client ID,
scope, group and conversation ID. Use a regular file under operator control,
at most 1 MiB, with mode `0600` on Unix.

```toml
issuer = "https://login.example.org/team"
audience = "urn:comitia:api"
max_token_age_seconds = 300

[browser]
client_id = "inspector"
redirect_uri = "https://comitia.example.org/ui/"
scope = "comitia.read"

[[group_roles]]
group = "release-reviewers"
context_id = "0123456789abcdef0123456789abcdef"
role = "observer"
```

1. Check the policy with the runtime [database settings](../comitia-config/README.md).
   Validation checks the file offline.

   ```sh
   comitia-rs --config runtime.toml --identity-policy identity.toml config validate
   ```

2. Use the same `--identity-policy` when you start the service. In
   [Helm](../../deploy/rust/helm/README.md), set `identityPolicy: true`, add
   `identity.toml` to the runtime Secret and allow egress to the issuer with
   `identityCIDRs` and `identityPort`. Preserve the browser's `Origin` header.
3. Open the callback URL. Choose **Sign in with your organization**. Check
   that a reviewer can read the conversation and cannot send a message.

The inspector reads `GET /auth/options` and sends the code and verifier to
`POST /auth/exchange` on the same origin. It stores pending sign-in data in
the tab, clears it on return and rejects replies after five minutes. The access token
stays in memory. Reload or disconnect to clear it. Sign in again after
expiry. Disconnecting leaves the provider session open.

## Access rules

- For each of up to 256 `[[group_roles]]` rules, use an exact value from the signed
  `groups` array. Comitia creates a local directory record at first use.
  `observer` can read. `facilitator` can also send guidance. If both apply
  to one conversation, the user can send guidance.
- To assign someone individually, create a non-administrator
  [federated session](../../docs/shared-server.md#federated-sign-in).
  Under `[bindings]`, map the stable `sub` claim to its unique session ID.
  Explicit bindings take priority and receive only their local grants.
- An optional top-level `required_group` applies to everyone. Require a
  binding, a matching role or a registered agent identity as well.
- Use session revocation for immediate offboarding. Changes at the provider
  can take until token expiry to take effect. Comitia does no introspection.

## Provider requirements

Test your provider before rollout. Comitia accepts one issuer and rejects
ID tokens, opaque tokens and JWTs with a generic `JWT` type. Browser sign-in
uses OAuth access tokens and [OpenID discovery](https://openid.net/specs/openid-connect-discovery-1_0.html).

- The issuer must advertise S256. Its authorization, token and key endpoints
  must share its HTTPS origin and have no query or fragment. Comitia follows
  no redirects during discovery or exchange. For a private CA, set
  `browser.issuer_ca_pem` to its PEM certificate.
- Comitia refreshes public keys on demand after five minutes. Unknown key IDs
  can trigger an earlier refresh. Attempts are at least 15 seconds apart.
  Expired keys cannot be used if the provider is unavailable.
- Use access tokens up to 4096 bytes. The protected header allows only
  `alg` of `RS256`, a known `kid` and `typ` of `at+jwt` or `application/at+jwt`.
  Browser exchange also requires a matching `client_id` claim.
- Require `iss`, `sub`, `aud`, `iat` and `exp`. The issuer and audience must
  match exactly. The audience may be a string or a one-element array.
- Use integer Unix seconds. Synchronize clocks. Comitia checks optional
  `nbf`. Access ends at the earlier of `exp` and `iat + max_token_age_seconds`.
  The age limit is 1–900 seconds and defaults to 300.

## Offline verification

For API clients with pinned keys, replace the entire `[browser]` section
with `[keys]`. Keep group rules or supply individual bindings. This mode
makes no network requests and disables the sign-in button.

```toml
[keys]
"access-key-1" = { n = "REPLACE_WITH_PUBLIC_JWK_N", e = "AQAB" }

[bindings]
"user:alice" = "0123456789abcdef0123456789abcdef"
```

Use unpadded base64url JWK values, a 2048–8192 bit RSA modulus and exponent
65537. Keep private keys with the issuer. Add a new public key under a new
ID and restart before switching the issuer. After old tokens expire, remove
the old key and restart again.
