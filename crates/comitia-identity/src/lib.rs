//! Verify explicitly typed RS256 access tokens. The service authorizes each
//! request inside its database transaction, after signature and policy checks.
mod browser;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use browser::{Browser, Provider};
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::Read,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use url::Url;

const UNREADABLE: &str = "identity policy requires a regular trusted file, at most 1 MiB";
const INVALID: &str = "invalid identity policy";
const POLICY_LIMIT: u64 = 1024 * 1024;
const TOKEN_LIMIT: usize = 4096;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    issuer: String,
    audience: String,
    required_group: Option<String>,
    max_token_age_seconds: Option<u64>,
    #[serde(default)]
    keys: HashMap<String, Key>,
    #[serde(default)]
    bindings: HashMap<String, String>,
    #[serde(default)]
    group_roles: Vec<GroupRole>,
    browser: Option<Browser>,
    #[serde(default)]
    agents: Agents,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Agents {
    enabled: bool,
    provisioner_sha256: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GroupRole {
    group: String,
    context_id: String,
    role: String,
}

pub struct VerifiedIdentity {
    pub session_id: Option<String>,
    pub expires: u64,
    pub issuer: String,
    pub subject: String,
    pub groups: Vec<String>,
    pub roles: Vec<(String, String)>,
    pub client_id: Option<String>,
    pub issued_at: u64,
    pub agent_eligible: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Key {
    n: String,
    e: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    alg: String,
    typ: String,
    kid: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize)]
struct Claims {
    iss: String,
    sub: String,
    client_id: Option<String>,
    aud: Audience,
    iat: u64,
    exp: u64,
    #[serde(default, deserialize_with = "present_not_before")]
    nbf: Option<u64>,
    #[serde(default)]
    groups: Vec<String>,
}

// Optional claims may be absent, but null is not a NumericDate.
fn present_not_before<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
    u64::deserialize(d).map(Some)
}

pub struct Verifier {
    issuer: String,
    audience: String,
    required_group: Option<String>,
    max_age: u64,
    moduli: HashMap<String, Vec<u8>>,
    bindings: HashMap<String, String>,
    sessions: HashSet<String>,
    group_roles: Vec<GroupRole>,
    provider: Option<Provider>,
    agents: Agents,
}

fn valid_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 512 && s.trim() == s && !s.chars().any(char::is_control)
}

fn valid_issuer(s: &str) -> bool {
    if !s.starts_with("https://")
        || !valid_name(s)
        || s.contains(char::is_whitespace)
        || s.contains('\\')
    {
        return false;
    }
    let Ok(url) = Url::parse(s) else {
        return false;
    };
    url.scheme() == "https"
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && (url.as_str() == s || url.as_str().strip_suffix('/') == Some(s))
}

fn valid_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn modulus(kid: &str, n: &str, e: &str) -> Option<Vec<u8>> {
    let n = BASE64.decode(n).ok()?;
    // Unsigned big-endian JWK integers. The supported exponent is 65537.
    (valid_name(kid)
        && e == "AQAB"
        && (256..=1024).contains(&n.len())
        && n[0] != 0
        && (n.len() > 256 || n[0] >= 128)
        && n.last().is_some_and(|b| b & 1 == 1))
    .then_some(n)
}

fn token_header(token: &str) -> Option<Header> {
    if token.len() > TOKEN_LIMIT {
        return None;
    }
    let (signed, _) = token.rsplit_once('.')?;
    let (header, _) = signed.split_once('.')?;
    let header: Header = serde_json::from_slice(&BASE64.decode(header).ok()?).ok()?;
    (header.alg == "RS256"
        && matches!(header.typ.as_str(), "at+jwt" | "application/at+jwt")
        && valid_name(&header.kid))
    .then_some(header)
}

impl Verifier {
    pub fn load(path: &Path) -> Result<Self, &'static str> {
        if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Err(UNREADABLE);
        }
        let file = File::open(path).map_err(|_| UNREADABLE)?;
        let metadata = file.metadata().map_err(|_| UNREADABLE)?;
        if !metadata.is_file() || metadata.len() > POLICY_LIMIT {
            return Err(UNREADABLE);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.mode() & 0o022 != 0 {
                return Err(UNREADABLE);
            }
        }
        let mut data = String::new();
        file.take(POLICY_LIMIT + 1)
            .read_to_string(&mut data)
            .map_err(|_| UNREADABLE)?;
        if data.len() as u64 > POLICY_LIMIT {
            return Err(UNREADABLE);
        }
        let policy: Policy = toml::from_str(&data).map_err(|_| INVALID)?;
        Self::from_policy(policy)
    }

    fn from_policy(policy: Policy) -> Result<Self, &'static str> {
        let max_age = policy.max_token_age_seconds.unwrap_or(300);
        if !valid_issuer(&policy.issuer)
            || !valid_name(&policy.audience)
            || policy.audience.contains(char::is_whitespace)
            || policy
                .required_group
                .as_ref()
                .is_some_and(|group| !valid_name(group))
            || !(1..=900).contains(&max_age)
            || policy.keys.is_empty() != policy.browser.is_some()
            || (policy.bindings.is_empty()
                && policy.group_roles.is_empty()
                && !policy.agents.enabled)
            || policy
                .agents
                .provisioner_sha256
                .as_ref()
                .is_some_and(|digest| {
                    !policy.agents.enabled
                        || digest.len() != 64
                        || !digest
                            .bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                })
            || policy.group_roles.len() > 256
        {
            return Err(INVALID);
        }
        let provider = policy.browser.map(Provider::new).transpose()?;
        let mut moduli = HashMap::new();
        for (kid, key) in policy.keys {
            let n = modulus(&kid, &key.n, &key.e).ok_or("invalid pinned RSA key")?;
            moduli.insert(kid, n);
        }
        let mut rules = HashSet::new();
        for r in &policy.group_roles {
            if !valid_name(&r.group)
                || !valid_id(&r.context_id)
                || !matches!(r.role.as_str(), "observer" | "facilitator")
                || !rules.insert((&r.group, &r.context_id))
            {
                return Err("invalid or duplicate group role");
            }
        }
        let mut sessions = HashSet::new();
        for (sub, sid) in &policy.bindings {
            if !valid_name(sub) || !valid_id(sid) || !sessions.insert(sid.clone()) {
                return Err("invalid or shared identity session binding");
            }
        }
        Ok(Self {
            issuer: policy.issuer,
            audience: policy.audience,
            required_group: policy.required_group,
            max_age,
            moduli,
            bindings: policy.bindings,
            sessions,
            provider,
            agents: policy.agents,
            group_roles: policy.group_roles,
        })
    }

    pub fn agent_issuer(&self) -> Option<&str> {
        self.agents.enabled.then_some(self.issuer.as_str())
    }

    pub fn provisioner_digest(&self) -> Option<&str> {
        self.agents.provisioner_sha256.as_deref()
    }

    pub fn permits_agent(&self, subject: &str, client_id: &str) -> bool {
        self.agents.enabled
            && !self.bindings.contains_key(subject)
            && valid_name(client_id)
            && self
                .provider
                .as_ref()
                .is_none_or(|p| p.client_id() != client_id)
    }

    pub fn is_bound(&self, sid: &str) -> bool {
        self.sessions.contains(sid)
    }

    pub fn verify(&self, token: &str) -> Option<String> {
        self.verify_with_expiry(token).map(|(sid, _)| sid)
    }

    /// The deadline is exclusive. Waits or other long-lived operations must
    /// stop authorizing at this instant even when the local session still lives.
    pub fn verify_with_expiry(&self, token: &str) -> Option<(String, u64)> {
        self.verify_at(
            token,
            SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs(),
        )
    }

    fn verify_at(&self, token: &str, now: u64) -> Option<(String, u64)> {
        let kid = token_header(token)?.kid;
        let identity = self.signed(token, self.moduli.get(&kid)?, now)?;
        Some((identity.session_id?, identity.expires))
    }

    /// Online keys are refreshed before taking a database connection. Static
    /// policies perform no network access, even if a token has an unknown kid.
    pub async fn verify_identity(&self, token: &str) -> Option<VerifiedIdentity> {
        let identity = self.verify_request(token).await?;
        // Never allow an unbound machine candidate through browser exchange.
        (!identity.agent_eligible && (identity.session_id.is_some() || !identity.roles.is_empty()))
            .then_some(identity)
    }

    /// The caller must match machine candidates to a live registry record
    /// inside the same transaction used to access application data.
    pub async fn verify_request(&self, token: &str) -> Option<VerifiedIdentity> {
        let kid = token_header(token)?.kid;
        let metadata;
        let key = if let Some(provider) = &self.provider {
            metadata = provider.metadata(&self.issuer, Some(&kid)).await?;
            metadata.keys.get(&kid)?
        } else {
            self.moduli.get(&kid)?
        };
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
        self.signed(token, key, now)
    }

    fn signed(&self, token: &str, modulus: &[u8], now: u64) -> Option<VerifiedIdentity> {
        let (signed, signature) = token.rsplit_once('.')?;
        let (_, payload) = signed.split_once('.')?;
        // No key may be supplied by a token. Authenticate the original compact
        // encoding before interpreting any user, group or expiry claim.
        let key = RsaPublicKeyComponents {
            n: modulus,
            e: &[1, 0, 1][..],
        };
        key.verify(
            &RSA_PKCS1_2048_8192_SHA256,
            signed.as_bytes(),
            &BASE64.decode(signature).ok()?,
        )
        .ok()?;
        let claims: Claims = serde_json::from_slice(&BASE64.decode(payload).ok()?).ok()?;
        let audience = match claims.aud {
            Audience::One(a) => a == self.audience,
            Audience::Many(a) => a.len() == 1 && a[0] == self.audience,
        };
        let deadline = claims.exp.min(claims.iat.checked_add(self.max_age)?);
        if claims.iss != self.issuer
            || !audience
            || claims.iat > now
            || now >= deadline
            || claims.nbf.is_some_and(|start| start > now)
            || self
                .required_group
                .as_ref()
                .is_some_and(|group| !claims.groups.contains(group))
        {
            return None;
        }
        if !valid_name(&claims.sub) {
            return None;
        }
        // Enabling workload identities reserves non-browser clients for
        // the registry, even if a token also carries human group claims.
        let agent_eligible = self.agents.enabled
            && claims
                .client_id
                .as_deref()
                .is_some_and(|id| self.provider.as_ref().is_none_or(|p| p.client_id() != id));
        if agent_eligible && !self.permits_agent(&claims.sub, claims.client_id.as_deref()?) {
            return None;
        }
        let session_id = self.bindings.get(&claims.sub).cloned();
        let mut roles = std::collections::BTreeMap::new();
        if session_id.is_none() {
            for rule in &self.group_roles {
                if claims.groups.contains(&rule.group) {
                    let role = roles
                        .entry(rule.context_id.clone())
                        .or_insert_with(|| rule.role.clone());
                    if rule.role == "facilitator" {
                        role.clone_from(&rule.role);
                    }
                }
            }
            if roles.is_empty() && !agent_eligible {
                return None;
            }
        }
        Some(VerifiedIdentity {
            session_id,
            expires: deadline,
            subject: claims.sub,
            groups: claims.groups,
            issuer: claims.iss,
            roles: roles.into_iter().collect(),
            client_id: claims.client_id,
            issued_at: claims.iat,
            agent_eligible,
        })
    }
}

#[cfg(test)]
mod tests;
