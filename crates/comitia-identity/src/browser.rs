//! OAuth authorization code exchange for a public client. The operator fixes
//! the issuer and callback. No token, redirect or browser request selects a host.
use super::{Deserialize, HashMap, INVALID, Url, Verifier, modulus, valid_issuer, valid_name};
use reqwest::{Certificate, Client, RequestBuilder, redirect::Policy};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, Semaphore};

const REFRESH: Duration = Duration::from_secs(300);
const BACKOFF: Duration = Duration::from_secs(15);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Browser {
    client_id: String,
    redirect_uri: String,
    scope: String,
    issuer_ca_pem: Option<String>,
}

#[derive(Deserialize)]
struct Discovery {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    jwks_uri: String,
    code_challenge_methods_supported: Vec<String>,
}

#[derive(Deserialize)]
struct KeySet {
    keys: Vec<Jwk>,
}

#[derive(Deserialize)]
struct Jwk {
    kty: String,
    kid: Option<String>,
    alg: Option<String>,
    r#use: Option<String>,
    key_ops: Option<Vec<String>>,
    n: Option<String>,
    e: Option<String>,
}

#[derive(Deserialize)]
struct Exchange {
    token_type: String,
    access_token: String,
}

pub(super) struct Metadata {
    pub keys: HashMap<String, Vec<u8>>,
    authorize: String,
    token: String,
    fetched: Instant,
}

#[derive(Default)]
struct Cache {
    attempted: Option<Instant>,
    metadata: Option<Arc<Metadata>>,
}

pub(super) struct Provider {
    client: Client,
    config: Browser,
    origin: String,
    cache: Mutex<Cache>,
    exchanges: Semaphore,
}

async fn read<T: DeserializeOwned>(request: RequestBuilder) -> Option<T> {
    let mut response = request.send().await.ok()?;
    if response.status() != 200 {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if bytes.len() + chunk.len() > 256 * 1024 {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).ok()
}

fn keys(set: KeySet) -> Option<HashMap<String, Vec<u8>>> {
    if set.keys.len() > 128 {
        return None;
    }
    let mut result = HashMap::new();
    for key in set.keys {
        if key.kty != "RSA"
            || key.alg.is_some_and(|alg| alg != "RS256")
            || key.r#use.is_some_and(|usage| usage != "sig")
            || key
                .key_ops
                .is_some_and(|ops| !ops.iter().any(|op| op == "verify"))
        {
            continue;
        }
        let Some(kid) = key.kid else { continue };
        let n = modulus(&kid, &key.n?, &key.e?)?;
        if result.insert(kid, n).is_some() {
            return None;
        }
    }
    (!result.is_empty()).then_some(result)
}

impl Provider {
    pub(super) fn client_id(&self) -> &str {
        &self.config.client_id
    }

    pub fn new(config: Browser) -> Result<Self, &'static str> {
        let callback = Url::parse(&config.redirect_uri).map_err(|_| INVALID)?;
        if !valid_issuer(&config.redirect_uri)
            || callback.path() != "/ui/"
            || !valid_name(&config.client_id)
            || !valid_name(&config.scope)
            || !config.scope.split(' ').all(|scope| {
                !scope.is_empty()
                    && scope != "offline_access"
                    && scope
                        .bytes()
                        .all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\')
            })
        {
            return Err(INVALID);
        }
        let mut builder = Client::builder()
            .no_proxy()
            .https_only(true)
            .redirect(Policy::none())
            .timeout(Duration::from_secs(5))
            .connect_timeout(Duration::from_secs(3));
        if let Some(pem) = &config.issuer_ca_pem {
            let cert = Certificate::from_pem(pem.as_bytes()).map_err(|_| INVALID)?;
            builder = builder
                .tls_built_in_root_certs(false)
                .add_root_certificate(cert);
        }
        Ok(Self {
            client: builder.build().map_err(|_| INVALID)?,
            config,
            origin: callback.origin().ascii_serialization(),
            cache: Mutex::default(),
            exchanges: Semaphore::new(8),
        })
    }

    async fn discover(&self, issuer: &str) -> Option<Metadata> {
        let url = format!(
            "{}/.well-known/openid-configuration",
            issuer.trim_end_matches('/')
        );
        let info: Discovery = read(self.client.get(url)).await?;
        let origin = Url::parse(issuer).ok()?.origin();
        if info.issuer != issuer
            || !info
                .code_challenge_methods_supported
                .iter()
                .any(|m| m == "S256")
        {
            return None;
        }
        for endpoint in [
            &info.authorization_endpoint,
            &info.token_endpoint,
            &info.jwks_uri,
        ] {
            if !valid_issuer(endpoint) || Url::parse(endpoint).ok()?.origin() != origin {
                return None;
            }
        }
        let set = read(self.client.get(&info.jwks_uri)).await?;
        Some(Metadata {
            keys: keys(set)?,
            authorize: info.authorization_endpoint,
            token: info.token_endpoint,
            fetched: Instant::now(),
        })
    }

    // One refresh in flight. Unknown key IDs may trigger refresh, bounded per
    // issuer. Keep current keys on transient errors only until their deadline.
    pub async fn metadata(&self, issuer: &str, kid: Option<&str>) -> Option<Arc<Metadata>> {
        let mut cache = self.cache.lock().await;
        let fresh = cache
            .metadata
            .as_ref()
            .filter(|m| m.fetched.elapsed() < REFRESH)
            .cloned();
        if fresh
            .as_ref()
            .is_some_and(|m| kid.is_none_or(|k| m.keys.contains_key(k)))
            || cache.attempted.is_some_and(|when| when.elapsed() < BACKOFF)
        {
            return fresh;
        }
        cache.attempted = Some(Instant::now());
        let next = Arc::new(self.discover(issuer).await?);
        cache.metadata = Some(next.clone());
        Some(next)
    }
}

impl Verifier {
    pub fn browser_origin(&self) -> Option<&str> {
        Some(&self.provider.as_ref()?.origin)
    }

    pub async fn browser_options(&self) -> Option<Value> {
        let provider = self.provider.as_ref()?;
        let metadata = provider.metadata(&self.issuer, None).await?;
        Some(json!({
            "issuer": self.issuer,
            "authorization_endpoint": metadata.authorize,
            "client_id": provider.config.client_id,
            "redirect_uri": provider.config.redirect_uri,
            "scope": provider.config.scope,
        }))
    }

    pub async fn exchange_code(&self, code: &str, verifier: &str) -> Option<String> {
        let provider = self.provider.as_ref()?;
        if !(1..=4096).contains(&code.len())
            || !code.bytes().all(|b| b.is_ascii_graphic())
            || verifier.len() != 43
            || !verifier
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return None;
        }
        let _slot = provider.exchanges.try_acquire().ok()?;
        let metadata = provider.metadata(&self.issuer, None).await?;
        let token: Exchange = read(provider.client.post(&metadata.token).form(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("client_id", &provider.config.client_id),
            ("redirect_uri", &provider.config.redirect_uri),
            ("code_verifier", verifier),
        ]))
        .await?;
        if !token.token_type.eq_ignore_ascii_case("bearer") {
            return None;
        }
        let identity = self.verify_identity(&token.access_token).await?;
        (identity.client_id.as_ref()? == &provider.config.client_id).then_some(token.access_token)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BASE64;
    use base64::Engine as _;

    #[test]
    fn only_distinct_rs256_signing_keys_are_trusted() {
        let n = BASE64.encode([0xff; 256]);
        let key = json!({"kid":"one", "alg":"RS256", "use":"sig", "kty":"RSA","n":n,"e":"AQAB"});
        let parse = |values: Value| keys(serde_json::from_value(json!({"keys":values})).unwrap());
        assert_eq!(parse(json!([key,{"kty":"EC"}])).unwrap().len(), 1);
        assert!(parse(json!([key, key])).is_none());
        for (field, invalid) in [
            ("e", json!("AQ")),
            ("n", json!("AA")),
            ("alg", json!("RS512")),
            ("use", json!("enc")),
            ("key_ops", json!(["sign"])),
        ] {
            let mut other = key.clone();
            other[field] = invalid;
            assert!(parse(json!([other])).is_none());
        }
    }
}
