//! Offline verification of explicitly typed RS256 access tokens. A verified
//! subject identifies a local session only. Authorization remains transactional.
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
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
    keys: HashMap<String, Key>,
    bindings: HashMap<String, String>,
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
            || policy.keys.is_empty()
            || policy.bindings.is_empty()
        {
            return Err(INVALID);
        }
        let mut moduli = HashMap::new();
        for (kid, key) in policy.keys {
            let modulus = BASE64.decode(key.n).map_err(|_| INVALID)?;
            // Unsigned big-endian JWK integers. The supported exponent is 65537.
            if !valid_name(&kid)
                || key.e != "AQAB"
                || !(256..=1024).contains(&modulus.len())
                || modulus[0] == 0
                || (modulus.len() == 256 && modulus[0] < 128)
                || modulus.last().is_none_or(|b| b & 1 == 0)
            {
                return Err("invalid pinned RSA key");
            }
            moduli.insert(kid, modulus);
        }
        let mut sessions = HashSet::new();
        for (sub, sid) in &policy.bindings {
            if !valid_name(sub)
                || sid.len() != 32
                || !sid
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                || !sessions.insert(sid.clone())
            {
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
        })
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
        if token.len() > TOKEN_LIMIT {
            return None;
        }
        let (signed, signature) = token.rsplit_once('.')?;
        let (header, payload) = signed.split_once('.')?;
        let header: Header = serde_json::from_slice(&BASE64.decode(header).ok()?).ok()?;
        if header.alg != "RS256" || !matches!(header.typ.as_str(), "at+jwt" | "application/at+jwt")
        {
            return None;
        }
        // No key may be supplied by a token. Authenticate the original compact
        // encoding before interpreting any user, group or expiry claim.
        let key = RsaPublicKeyComponents {
            n: self.moduli.get(&header.kid)?.as_slice(),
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
        Some((self.bindings.get(&claims.sub)?.clone(), deadline))
    }
}

#[cfg(test)]
mod tests;
