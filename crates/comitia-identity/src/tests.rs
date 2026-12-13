use super::*;
use ring::{
    rand::SystemRandom,
    signature::{RSA_PKCS1_SHA256, RsaKeyPair},
};
use serde_json::{Value, json};
use std::{
    io::Write,
    process::{Command, Stdio},
    sync::LazyLock,
};
use tempfile::NamedTempFile;

const SID: &str = "0123456789abcdef0123456789abcdef";
const ISS: &str = "https://login.example.org/team";
const AUD: &str = "urn:comitia:api";

struct SigningKey {
    pair: RsaKeyPair,
    n: String,
}

impl SigningKey {
    fn new() -> Self {
        // Generate fresh test key material. The private key flows exclusively
        // through process memory and anonymous pipes.
        let generated = Command::new("openssl")
            .args([
                "genpkey",
                "-algorithm",
                "RSA",
                "-pkeyopt",
                "rsa_keygen_bits:2048",
                "-outform",
                "DER",
            ])
            .output()
            .expect("tests require OpenSSL");
        assert!(generated.status.success());
        let pair = RsaKeyPair::from_der(&generated.stdout)
            .or_else(|_| RsaKeyPair::from_pkcs8(&generated.stdout))
            .unwrap();
        let mut rsa = Command::new("openssl")
            .args(["rsa", "-inform", "DER", "-modulus", "-noout"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        rsa.stdin
            .take()
            .unwrap()
            .write_all(&generated.stdout)
            .unwrap();
        let result = rsa.wait_with_output().unwrap();
        assert!(result.status.success());
        let line = std::str::from_utf8(&result.stdout)
            .unwrap()
            .trim()
            .strip_prefix("Modulus=")
            .unwrap();
        let modulus: Vec<_> = (0..line.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&line[i..i + 2], 16).unwrap())
            .collect();
        Self {
            pair,
            n: BASE64.encode(modulus),
        }
    }

    fn sign(&self, header: &str, claims: &str) -> String {
        let body = format!("{}.{}", BASE64.encode(header), BASE64.encode(claims));
        let mut signature = vec![0; self.pair.public().modulus_len()];
        self.pair
            .sign(
                &RSA_PKCS1_SHA256,
                &SystemRandom::new(),
                body.as_bytes(),
                &mut signature,
            )
            .unwrap();
        format!("{}.{}", body, BASE64.encode(signature))
    }
}

static KEY: LazyLock<SigningKey> = LazyLock::new(SigningKey::new);

fn policy() -> String {
    format!(
        r#"issuer = "{ISS}"
audience = "{AUD}"
required_group = "operators"
max_token_age_seconds = 300

[keys]
"rotating-key" = {{ n = "{}", e = "AQAB" }}

[bindings]
"user:alice" = "{SID}"
"#,
        KEY.n
    )
}

fn file(contents: &str) -> NamedTempFile {
    let mut file = NamedTempFile::new().unwrap();
    file.write_all(contents.as_bytes()).unwrap();
    file
}
fn verifier() -> Verifier {
    Verifier::load(file(&policy()).path()).unwrap()
}
fn header() -> Value {
    json!({"alg":"RS256","kid":"rotating-key","typ":"at+jwt"})
}
fn claims(now: u64) -> Value {
    json!({"iss":ISS,"sub":"user:alice","aud":AUD,"iat":now,"exp":now+600,
           "groups":["operations","operators"],"client_id":"web","jti":"sample"})
}
fn sign(header: Value, claims: Value) -> String {
    KEY.sign(&header.to_string(), &claims.to_string())
}

#[test]
fn bound_access_is_time_limited_and_subject_is_explicit() {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<Verifier>();
    let v = verifier();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let token = sign(header(), claims(now));
    assert_eq!(v.verify(&token).as_deref(), Some(SID));
    assert_eq!(v.verify_with_expiry(&token), Some((SID.into(), now + 300)));
    assert!(v.is_bound(SID));
    assert!(!v.is_bound("other"));
    assert!(v.verify_at(&token, now - 1).is_none());
    assert!(v.verify_at(&token, now + 299).is_some());
    assert!(v.verify_at(&token, now + 300).is_none());
    let mut h = header();
    h["typ"] = json!("application/at+jwt");
    let mut c = claims(now);
    c["aud"] = json!([AUD]);
    c["nbf"] = json!(now + 1);
    c["exp"] = json!(now + 4);
    let token = sign(h, c);
    assert!(v.verify_at(&token, now).is_none());
    assert_eq!(v.verify_at(&token, now + 1), Some((SID.into(), now + 4)));
    assert!(v.verify_at(&token, now + 4).is_none());
}

#[test]
fn reject_tampering_invalid_signatures_and_unsafe_headers() {
    let v = verifier();
    let token = sign(header(), claims(100));
    let (signed, sig) = token.rsplit_once('.').unwrap();
    let mut bytes = BASE64.decode(sig).unwrap();
    bytes[0] ^= 1;
    let alternate = SigningKey::new();
    for invalid in [
        "".to_owned(),
        "x".repeat(TOKEN_LIMIT + 1),
        "a.b.c".to_owned(),
        format!("{token}."),
        format!("{signed}."),
        format!("{signed}.{}", BASE64.encode(bytes)),
        format!("{token}="),
        alternate.sign(&header().to_string(), &claims(100).to_string()),
        format!(
            "{}.{}.{sig}",
            BASE64.encode(header().to_string()),
            BASE64.encode(claims(99).to_string())
        ),
        KEY.sign(
            r#"{"alg":"none","alg":"RS256","kid":"rotating-key","typ":"at+jwt"}"#,
            &claims(100).to_string(),
        ),
    ] {
        assert!(v.verify_at(&invalid, 100).is_none());
    }
    for (field, value) in [
        ("alg", json!("none")),
        ("alg", json!("HS256")),
        ("typ", json!("JWT")),
        ("kid", json!("other")),
        ("jku", json!("https://example.net")),
        ("x5u", json!("https://example.net")),
        ("jwk", json!({})),
        ("crit", json!([])),
        ("b64", json!(false)),
        ("x5c", json!([])),
    ] {
        let mut h = header();
        h[field] = value;
        assert!(v.verify_at(&sign(h, claims(100)), 100).is_none(), "{field}");
    }
}

#[test]
fn reject_invalid_signed_claims() {
    let v = verifier();
    for (field, value) in [
        ("iss", json!("https://login.example.org/team/")),
        ("sub", json!("alice")),
        ("aud", json!("web")),
        ("aud", json!([AUD, "web"])),
        ("aud", json!([])),
        ("groups", json!("operators")),
        ("groups", json!(["operator"])),
        ("exp", json!(100)),
        ("exp", json!(-1)),
        ("iat", json!(101)),
        ("iat", json!(99.8)),
        ("iat", json!(u64::MAX)),
        ("nbf", json!(101)),
        ("nbf", Value::Null),
    ] {
        let mut c = claims(100);
        c[field] = value;
        assert!(v.verify_at(&sign(header(), c), 100).is_none(), "{field}");
    }
    for key in ["iss", "aud", "iat", "exp", "sub", "groups"] {
        let mut c = claims(100);
        c.as_object_mut().unwrap().remove(key);
        assert!(v.verify_at(&sign(header(), c), 100).is_none(), "{key}");
    }
    let duplicate = claims(100)
        .to_string()
        .replacen('{', r#"{"sub":"other","#, 1);
    assert!(
        v.verify_at(&KEY.sign(&header().to_string(), &duplicate), 100)
            .is_none()
    );
}

#[test]
fn policy_is_strict_and_does_not_echo_diagnostics() {
    for bad in [
        format!("password='private_marker'\n{}", policy()),
        policy().replace("https://", "http://"),
        policy().replace(ISS, "https://user:pass@example.org"),
        policy().replace(ISS, "https://example.org?issuer=bad"),
        policy().replace(ISS, "https://example.org/#fragment"),
        policy().replace(ISS, "https:///example.org"),
        policy().replace("300", "901"),
        policy().replace("300", "0"),
        policy().replace("AQAB", "AA"),
        policy().replace(&KEY.n, "AA"),
        policy().replace(SID, "not-a-session"),
        policy().replace(AUD, ""),
        format!("{}'another' = '{SID}'", policy()),
        "x".repeat(POLICY_LIMIT as usize + 1),
    ] {
        let err = Verifier::load(file(&bad).path()).err().unwrap();
        assert!(!err.contains("private_marker"));
    }

    let optional = policy()
        .replace("required_group = \"operators\"", "")
        .replace("max_token_age_seconds = 300", "");
    let v = Verifier::load(file(&optional).path()).unwrap();
    let mut c = claims(100);
    c.as_object_mut().unwrap().remove("groups");
    assert_eq!(
        v.verify_at(&sign(header(), c), 100),
        Some((SID.into(), 400))
    );
}

#[cfg(unix)]
#[test]
fn refuse_untrusted_policy_files() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let f = file(&policy());
    let d = tempfile::tempdir().unwrap();
    let alias = d.path().join("link");
    symlink(f.path(), &alias).unwrap();
    assert!(Verifier::load(&alias).is_err());
    std::fs::set_permissions(f.path(), std::fs::Permissions::from_mode(0o660)).unwrap();
    assert!(Verifier::load(f.path()).is_err());
}

#[tokio::test]
async fn roles_follow_signed_groups_and_explicit_bindings_take_priority() {
    let rules = format!(
        r#"
[[group_roles]]
group = "operators"
context_id = "{SID}"
role = "observer"
[[group_roles]]
group = "operations"
context_id = "{SID}"
role = "facilitator"
"#
    );
    let source = policy() + &rules;
    let v = Verifier::load(file(&source).path()).unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let mut body = claims(now);
    let bound = v
        .verify_identity(&sign(header(), body.clone()))
        .await
        .unwrap();
    assert_eq!(bound.session_id.as_deref(), Some(SID));
    assert!(bound.roles.is_empty());
    body["sub"] = json!("new-user");
    let token = sign(header(), body.clone());
    let login = v.verify_identity(&token).await.unwrap();
    assert!(login.session_id.is_none());
    assert_eq!(login.subject, "new-user");
    assert_eq!(login.roles, vec![(SID.into(), "facilitator".into())]);
    assert!(v.verify_with_expiry(&token).is_none());
    body["groups"] = json!(["operators"]);
    let reduced = v
        .verify_identity(&sign(header(), body.clone()))
        .await
        .unwrap();
    assert_eq!(reduced.roles, vec![(SID.into(), "observer".into())]);
    body["groups"] = json!(["operations"]);
    assert!(v.verify_identity(&sign(header(), body)).await.is_none());
    let group_only = policy().split("[bindings]").next().unwrap().to_string() + &rules;
    assert!(Verifier::load(file(&group_only).path()).is_ok());
    for invalid in [
        rules.replace("observer", "admin"),
        rules.replace(SID, "not-an-id"),
        rules.replace("operations", "operators"),
        rules.replace("operators", ""),
    ] {
        assert!(Verifier::load(file(&(policy() + &invalid)).path()).is_err());
    }
}

#[tokio::test]
async fn browser_policy_requires_https_and_exactly_one_key_source() {
    let mut browser = format!(
        r#"issuer = "{ISS}"
audience = "{AUD}"
[bindings]
"user:alice" = "{SID}"
[browser]
client_id = "inspector"
redirect_uri = "https://app.example.org/ui/"
scope = "read write"
"#
    );
    assert!(Verifier::load(file(&browser).path()).is_ok());
    for invalid in [
        browser.replace("https://app", "http://app"),
        browser.replace("/ui/", "/ui/?foo"),
        browser.replace("/ui/", "/ui/login"),
        browser.replace("read write", "offline_access"),
        browser.replace("inspector", ""),
        browser.clone() + "client_secret = 'secret'\n",
    ] {
        assert!(Verifier::load(file(&invalid).path()).is_err());
    }
    browser.push_str(&format!(
        "[keys]\nkey = {{ n = \"{}\", e = \"AQAB\" }}\n",
        KEY.n
    ));
    assert!(Verifier::load(file(&browser).path()).is_err());
}
