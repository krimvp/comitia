//! OAuth client credentials for a single operator-selected HTTPS endpoint.
//! The client secret stays at the issuer. Only short-lived access tokens
//! travel to Comitia and they are never persisted.
use super::{Client, Error, Remote, Url, Value, valid_token, wire};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    server_url: String,
    issuer: String,
    audience: String,
    client_id: String,
    client_secret: String,
    scope: Option<String>,
    ca_file: Option<PathBuf>,
    max_token_age_seconds: Option<u64>,
}

pub struct Machine {
    config: Config,
    client: Client,
    url: Url,
    endpoint: Url,
    cache: Mutex<Option<(Instant, String)>>,
}

fn https(value: &str) -> Result<Url, Error> {
    let url = Url::parse(value).map_err(|_| Error::Invalid)?;
    if url.scheme() != "https"
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || value.contains(['\\', '@'])
        || value.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(Error::Invalid);
    }
    Ok(url)
}

async fn fetch(request: reqwest::RequestBuilder) -> Result<Value, Error> {
    let mut res = request
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(|_| Error::Internal)?;
    if res.status() != 200 {
        return Err(Error::Unauthenticated);
    }
    let mut data = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|_| Error::Internal)? {
        if data.len() + chunk.len() > 262144 {
            return Err(Error::Invalid);
        }
        data.extend_from_slice(&chunk);
    }
    wire::decode(&data)
}

// RFC 6749 section 2.3.1 applies form encoding before Basic authentication.
fn form(value: &str) -> String {
    let mut url = Url::parse("https://localhost").unwrap();
    url.query_pairs_mut().append_pair("", value);
    url.query().unwrap()[1..].to_owned()
}

fn endpoint(issuer: &str, discovery: &Value) -> Result<Url, Error> {
    let token = https(discovery["token_endpoint"].as_str().ok_or(Error::Invalid)?)?;
    if discovery["issuer"] != issuer || token.origin() != https(issuer)?.origin() {
        return Err(Error::Invalid);
    }
    Ok(token)
}

fn renewal_delay(claims: &Value, lifetime: u64, max_age: u64, now: u64) -> Result<Duration, Error> {
    let iat = claims["iat"].as_u64().ok_or(Error::Unauthenticated)?;
    let exp = claims["exp"].as_u64().ok_or(Error::Unauthenticated)?;
    let ttl = exp
        .min(iat.saturating_add(max_age))
        .saturating_sub(now)
        .min(lifetime);
    if ttl == 0 || iat > now {
        return Err(Error::Unauthenticated);
    }
    // Leave room for a long poll and the whole-second precision of exp.
    Ok(Duration::from_secs(ttl - 65.min(ttl.div_ceil(2))))
}

impl Machine {
    pub async fn connect(input: &str) -> Result<Self, Error> {
        let config: Config =
            serde_json::from_value(wire::decode(input.as_bytes())?).map_err(|_| Error::Invalid)?;
        let url = https(&config.server_url)?;
        https(&config.issuer)?;
        if url.path() != "/"
            || config.audience.is_empty()
            || config.client_id.is_empty()
            || config.client_secret.is_empty()
            || !(1..=900).contains(&config.max_token_age_seconds.unwrap_or(300))
        {
            return Err(Error::Invalid);
        }
        let mut builder = super::client_builder().https_only(true);
        if let Some(path) = &config.ca_file {
            if !path.is_absolute()
                || !path.is_file()
                || path.metadata().map_err(|_| Error::Invalid)?.len() > 262144
            {
                return Err(Error::Invalid);
            }
            let pem = std::fs::read(path).map_err(|_| Error::Invalid)?;
            builder = builder.add_root_certificate(
                reqwest::Certificate::from_pem(&pem).map_err(|_| Error::Invalid)?,
            );
        }
        let client = builder.build().map_err(|_| Error::Internal)?;
        let discovery = fetch(client.get(format!(
            "{}/.well-known/openid-configuration",
            config.issuer.trim_end_matches('/')
        )))
        .await?;
        let endpoint = endpoint(&config.issuer, &discovery)?;
        Ok(Self {
            config,
            client,
            url,
            endpoint,
            cache: Mutex::new(None),
        })
    }

    pub(super) fn handle_key(&self) -> &str {
        &self.config.client_secret
    }

    pub(super) async fn bearer(&self) -> Result<String, Error> {
        let mut cache = self.cache.lock().await;
        let now = Instant::now();
        if let Some((renew, token)) = cache.as_ref()
            && now < *renew
        {
            return Ok(token.clone());
        }
        let cfg = &self.config;
        let mut fields = vec![("grant_type", "client_credentials")];
        if let Some(scope) = &cfg.scope {
            fields.push(("scope", scope));
        }
        let data = fetch(
            self.client
                .post(self.endpoint.clone())
                .basic_auth(form(&cfg.client_id), Some(form(&cfg.client_secret)))
                .form(&fields),
        )
        .await?;
        let token = data["access_token"]
            .as_str()
            .filter(|s| valid_token(s))
            .ok_or(Error::Unauthenticated)?;
        if !data["token_type"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("bearer"))
        {
            return Err(Error::Unauthenticated);
        }
        // Check the destination before forwarding. Comitia independently
        // verifies the JWT signature, time limits and registry binding.
        let payload = token.split('.').nth(1).ok_or(Error::Unauthenticated)?;
        let claims = wire::decode(
            &URL_SAFE_NO_PAD
                .decode(payload)
                .map_err(|_| Error::Unauthenticated)?,
        )?;
        let aud = &claims["aud"];
        if claims["iss"] != cfg.issuer
            || claims["client_id"] != cfg.client_id
            || !(aud == &cfg.audience
                || aud
                    .as_array()
                    .is_some_and(|v| v.len() == 1 && v[0] == cfg.audience))
        {
            return Err(Error::Unauthenticated);
        }
        let renew = now
            + renewal_delay(
                &claims,
                data["expires_in"].as_u64().ok_or(Error::Unauthenticated)?,
                cfg.max_token_age_seconds.unwrap_or(300),
                chrono::Utc::now().timestamp() as u64,
            )?;
        *cache = Some((renew, token.to_owned()));
        Ok(token.to_owned())
    }

    pub(super) async fn invalidate(&self, token: &str) {
        let mut cache = self.cache.lock().await;
        if cache.as_ref().is_some_and(|(_, old)| old == token) {
            *cache = None;
        }
    }

    fn remote(&self) -> Remote<'_> {
        Remote {
            client: self.client.clone(),
            url: self.url.clone(),
            credential: super::Credential::Machine(self),
            sessions: None,
        }
    }

    pub async fn call(&self, route: &str, body: Value) -> Result<Value, Error> {
        self.remote().call(route, body).await
    }

    pub async fn mcp(&self) -> Result<(), &'static str> {
        super::mcp::serve_remote(&self.remote()).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn refresh_uses_the_shortest_deadline() {
        let claims = json!({"iat":100, "exp":300});
        assert_eq!(
            renewal_delay(&claims, 300, 300, 120).unwrap().as_secs(),
            115
        );
        assert_eq!(renewal_delay(&claims, 300, 60, 120).unwrap().as_secs(), 20);
        assert_eq!(renewal_delay(&claims, 16, 300, 120).unwrap().as_secs(), 8);
        assert!(renewal_delay(&claims, 300, 300, 300).is_err());
        assert!(renewal_delay(&claims, 300, 60, 160).is_err());
    }

    #[test]
    fn client_secret_cannot_follow_discovery_to_another_origin() {
        let issuer = "https://id.test/tenant";
        for url in [
            "http://id.test/token",
            "https://id.test:444/token",
            "https://x@id.test/token",
            "https://id.test@other.test/token",
            "https://other.test/token",
            "https://id.test/token?param",
        ] {
            assert!(endpoint(issuer, &json!({"issuer":issuer,"token_endpoint":url})).is_err());
        }
        let discovery = json!({"issuer":issuer,"token_endpoint":"https://id.test/tenant/token"});
        assert!(endpoint(issuer, &discovery).is_ok());
        assert!(endpoint("https://id.test/another", &discovery).is_err());
        assert_eq!(form("my:secret +"), "my%3Asecret+%2B");
    }
}
