use super::*;
use chrono::TimeDelta;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Access {
    context_id: String,
    #[serde(default)]
    session_id: String,
}

pub(super) async fn access(db: &mut Db, a: &Actor, req: Access) -> Result<Value> {
    let cid = &req.context_id;
    require(db, a, cid, READ).await?;
    let sid = if req.session_id.is_empty() {
        &a.sid
    } else {
        &req.session_id
    };
    if sid != &a.sid {
        a.require_admin()?;
    }
    if let Some(roles) = &a.groups {
        let role = match roles.get(cid) {
            Some(&FACILITATOR) => "facilitator",
            Some(_) => "observer",
            None => "inherited",
        };
        let can_post = role == "facilitator" && archived_at(db, cid).await?.is_none();
        return Ok(
            json!({"session_id":sid,"admin":false,"can_post":can_post,"grants":[],
                         "group_role":role,"expires_at":timestamp(a.expires)}),
        );
    }
    let grants = direct(db, sid, cid).await?;
    let can_post = archived_at(db, cid).await?.is_none()
        && grants
            .iter()
            .any(|g| g.permissions & (WRITE | GUIDANCE) != 0);
    let roles: Vec<_> = grants.iter().map(Grant::role).collect();
    Ok(json!({"session_id":sid,"admin":a.admin,"can_post":can_post,"grants":roles}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Assign {
    context_id: String,
    #[serde(default)]
    session_id: String,
    #[serde(default)]
    name: String,
    role: String,
    #[serde(default)]
    federated_only: bool,
    ttl_seconds: i64,
}

pub(super) async fn assign(db: &mut Db, a: &Actor, req: Assign) -> Result<Value> {
    let name = req.name.trim();
    let cid = &req.context_id;
    if cid.is_empty()
        || name.is_empty() == req.session_id.is_empty()
        || (req.federated_only && !req.session_id.is_empty())
        || name.len() > 128
        || !(1..=86400).contains(&req.ttl_seconds)
    {
        return Err(Error::Invalid);
    }
    let permissions = match req.role.as_str() {
        "observer" => READ,
        "facilitator" => FACILITATOR,
        _ => return Err(Error::Invalid),
    };
    a.require_admin()?;
    require(db, a, cid, READ).await?;
    active(db, cid).await?;
    let mut expires = db.now + TimeDelta::seconds(req.ttl_seconds);
    if expires > a.expires {
        return Err(Error::Invalid);
    }
    let mut out = json!({});
    let sid = if req.session_id.is_empty() {
        a.check_delegation_depth()?;
        let p = principal(db, name).await?;
        let (sid, raw) = session(db, &p, &a.sid, expires).await?;
        if !req.federated_only {
            out["token"] = Value::String(raw);
        }
        sid
    } else {
        let sid = req.session_id;
        let target = session_actor(db, Lookup::GrantTarget { admin: a.admin }, &sid).await?;
        if target.admin {
            return Err(Error::Forbidden);
        }
        if !direct(db, &sid, cid).await?.is_empty() {
            return Err(Error::Conflict);
        }
        expires = expires.min(target.expires);
        sid
    };
    out["grant"] = issue(db, a, &sid, cid, permissions, expires, "")
        .await?
        .role();
    Ok(out)
}

async fn principal(db: &mut Db, name: &str) -> Result<String> {
    valid_name(name)?;
    let pid = id();
    db.exec(
        "INSERT INTO principals(id,name,admin,created_at) VALUES($1,$2,FALSE,ts($3))",
        &[&pid, name, &timestamp(db.now)],
    )
    .await?;
    Ok(pid)
}

fn principal_json(db: &Db, pid: &str, name: &str) -> Value {
    json!({"id":pid,"name":name,"admin":false,"created_at":timestamp(db.now)})
}

pub(super) async fn create(db: &mut Db, actor: &Actor, req: Name) -> Result<Value> {
    actor.require_admin()?;
    let pid = principal(db, &req.name).await?;
    Ok(json!({"principal":principal_json(db,&pid,&req.name)}))
}

async fn session(
    db: &mut Db,
    pid: &str,
    parent: &str,
    expires: DateTime<Utc>,
) -> Result<(String, String)> {
    let sid = id();
    let raw = token();
    db.exec(
        "INSERT INTO sessions(id,principal_id,parent_id,token_hash,expires_at,created_at)
         VALUES($1,$2,NULLIF($3,''),$4,ts($5),ts($6))",
        &[
            &sid,
            pid,
            parent,
            &hash(&raw),
            &timestamp(expires),
            &timestamp(db.now),
        ],
    )
    .await?;
    Ok((sid, raw))
}

fn credential(
    db: &Db,
    sid: &str,
    pid: &str,
    parent: &str,
    expires: DateTime<Utc>,
    raw: String,
) -> Value {
    json!({"token":raw,"session":{"id":sid,"principal_id":pid,"parent_id":parent,
        "expires_at":timestamp(expires),"created_at":timestamp(db.now),"revoked_at":null}})
}

fn deadline(db: &Db, seconds: f64) -> Result<DateTime<Utc>> {
    if !seconds.is_finite() || !(1.0..=9_223_372_036.0).contains(&seconds) {
        return Err(Error::Invalid);
    }
    Ok(db.now + TimeDelta::microseconds((seconds * 1_000_000.0) as i64))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Mint {
    principal_id: String,
    ttl_seconds: f64,
}

pub(super) async fn mint(db: &mut Db, a: &Actor, req: Mint) -> Result<Value> {
    a.require_admin()?;
    if req.ttl_seconds > 31_536_000.0 {
        return Err(Error::Invalid);
    }
    let expires = deadline(db, req.ttl_seconds)?;
    let pid = req.principal_id;
    if db
        .one("SELECT id FROM principals WHERE id=$1", &[&pid])
        .await?
        .is_none()
    {
        return Err(Error::NotFound);
    }
    if db
        .one(
            "SELECT 1 FROM federated_users u JOIN sessions s ON u.session_id=s.id
               WHERE s.principal_id=$1
             UNION SELECT 1 FROM agents a JOIN sessions s ON a.session_id=s.id
               WHERE s.principal_id=$1",
            &[&pid],
        )
        .await?
        .is_some()
    {
        return Err(Error::Forbidden);
    }
    let (sid, raw) = session(db, &pid, "", expires).await?;
    Ok(json!({"credential":credential(db,&sid,&pid,"",expires,raw)}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RevokeGrant {
    grant_id: String,
}

pub(super) async fn revoke_grant(db: &mut Db, a: &Actor, req: RevokeGrant) -> Result<Value> {
    let target = &req.grant_id;
    let row = db
        .one(
            "SELECT issuer_session_id FROM grants WHERE id=$1",
            &[target],
        )
        .await?
        .ok_or(if a.admin {
            Error::NotFound
        } else {
            Error::Forbidden
        })?;
    if !a.admin && row.text(0)? != a.sid {
        return Err(Error::Forbidden);
    }
    db.exec(
        "WITH RECURSIVE tree(id) AS (
           SELECT id FROM grants WHERE id=$1
           UNION SELECT g.id FROM grants g JOIN tree t ON t.id=g.parent_grant_id
         )
         UPDATE grants SET revoked_at=ts($2) WHERE revoked_at IS NULL AND id IN (SELECT id FROM tree)",
        &[target,&timestamp(db.now)]).await?;
    Ok(json!({}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RevokeSession {
    session_id: String,
}

pub(super) async fn revoke_session(db: &mut Db, a: &Actor, req: RevokeSession) -> Result<Value> {
    let target = &req.session_id;
    if agents::registered(db, target).await? {
        a.require_admin()?;
        return agents::retire(db, a, target).await;
    }
    let row = db
        .one("SELECT parent_id FROM sessions WHERE id=$1", &[target])
        .await?
        .ok_or(if a.admin {
            Error::NotFound
        } else {
            Error::Forbidden
        })?;
    if !a.admin && target != &a.sid && row.optional(0)?.as_ref() != Some(&a.sid) {
        return Err(Error::Forbidden);
    }
    db.exec(
        "WITH RECURSIVE tree(id) AS (
           SELECT id FROM sessions WHERE id=$1
           UNION SELECT s.id FROM sessions s JOIN tree t ON t.id=s.parent_id
         )
         UPDATE sessions SET revoked_at=ts($2) WHERE revoked_at IS NULL AND id IN (SELECT id FROM tree)",
        &[target,&timestamp(db.now)]).await?;
    Ok(json!({}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DelegateRequest {
    delegate: Delegate,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Delegate {
    principal_name: String,
    ttl_seconds: f64,
    grants: Vec<DelegatedGrant>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DelegatedGrant {
    context_id: String,
    permissions: i64,
    expires_at: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct GrantRequest {
    grant: GrantInput,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GrantInput {
    session_id: String,
    context_id: String,
    permissions: i64,
    expires_at: String,
}

fn expiry(db: &Db, permissions: i64, at: &str, until: DateTime<Utc>) -> Result<DateTime<Utc>> {
    // Guidance is reserved for the explicit administrator assignment path.
    if !(1..=ALL).contains(&permissions) {
        return Err(Error::Invalid);
    }
    let parsed = parse_time(at).map_err(|_| Error::Invalid)?;
    let instant =
        DateTime::from_timestamp_micros(parsed.timestamp_micros()).ok_or(Error::Invalid)?;
    if instant <= db.now || parsed > until {
        return Err(Error::Invalid);
    }
    Ok(instant)
}

fn source(grants: &[Grant], permissions: i64, expires: DateTime<Utc>) -> Result<&str> {
    let required = permissions | GRANT;
    let mut error = Error::Forbidden;
    for g in grants {
        if g.permissions & required == required && g.end >= expires {
            if g.depth < MAX_DELEGATION {
                return Ok(&g.id);
            }
            error = Error::Invalid;
        }
    }
    Err(error)
}

fn grant_json(db: &Db, g: Grant, cid: &str, parent: &str) -> Value {
    json!({"id":g.id,"session_id":g.sid,"context_id":cid,"parent_grant_id":parent,
           "issuer_session_id":g.issuer,"permissions":g.permissions,"expires_at":timestamp(g.expires),
           "revoked_at":null,"created_at":timestamp(db.now)})
}

pub(super) async fn delegate(db: &mut Db, a: &Actor, req: DelegateRequest) -> Result<Value> {
    let Delegate {
        principal_name: name,
        ttl_seconds,
        grants,
    } = req.delegate;
    if grants.is_empty() || grants.len() > 1000 {
        return Err(Error::Invalid);
    }
    let expires = deadline(db, ttl_seconds)?;
    if expires > a.expires {
        return Err(Error::Forbidden);
    }
    a.check_delegation_depth()?;
    // The delegate must derive authority from pre-existing grants, including
    // when the issuer is an administrator. Any failure rolls back issuance.
    let pid = principal(db, &name).await?;
    let (sid, raw) = session(db, &pid, &a.sid, expires).await?;
    let mut issued = Vec::new();
    for grant in grants {
        let cid = grant.context_id;
        let permissions = grant.permissions;
        let end = expiry(db, permissions, &grant.expires_at, expires)?;
        let candidates = direct(db, &a.sid, &cid).await?;
        let parent = source(&candidates, permissions, end)?;
        active(db, &cid).await?;
        let g = issue(db, a, &sid, &cid, permissions, end, parent).await?;
        issued.push(grant_json(db, g, &cid, parent));
    }
    Ok(
        json!({"principal":principal_json(db,&pid,&name),"credential":credential(db,&sid,&pid,&a.sid,expires,raw),
              "grants":issued}),
    )
}

async fn workspace_member(db: &mut Db, sid: &str, wid: &str) -> Result<bool> {
    let contexts = db
        .rows(
            "SELECT DISTINCT g.context_id FROM grants g JOIN contexts c ON g.context_id=c.id
         WHERE g.session_id=$1 AND c.workspace_id=$2",
            &[sid, wid],
        )
        .await?;
    for row in contexts {
        if !direct(db, sid, &row.text(0)?).await?.is_empty() {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) async fn grant(db: &mut Db, a: &Actor, req: GrantRequest) -> Result<Value> {
    let GrantInput {
        session_id: sid,
        context_id: cid,
        permissions,
        expires_at,
    } = req.grant;
    let parents = if a.admin {
        Vec::new()
    } else {
        direct(db, &a.sid, &cid).await?
    };
    if !a.admin && !parents.iter().any(|g| g.permissions & GRANT != 0) {
        return Err(Error::Forbidden);
    }
    let absent = if a.admin {
        Error::NotFound
    } else {
        Error::Forbidden
    };
    let wid = db
        .one("SELECT workspace_id FROM contexts WHERE id=$1", &[&cid])
        .await?
        .ok_or(absent)?
        .text(0)?;
    let target = session_actor(db, Lookup::GrantTarget { admin: a.admin }, &sid).await?;
    if !a.admin
        && target.parent_id.as_ref() != Some(&a.sid)
        && !workspace_member(db, &sid, &wid).await?
    {
        return Err(Error::Forbidden);
    }
    let expires = expiry(db, permissions, &expires_at, a.expires.min(target.expires))?;
    let parent = if a.admin {
        ""
    } else {
        source(&parents, permissions, expires)?
    };
    active(db, &cid).await?;
    let g = issue(db, a, &sid, &cid, permissions, expires, parent).await?;
    Ok(json!({"grant":grant_json(db,g,&cid,parent)}))
}

pub(crate) async fn recover(db: &mut Db, pid: &str) -> Result<Value> {
    if db
        .one(
            "SELECT 1 FROM principals WHERE id=$1 AND admin=TRUE",
            &[pid],
        )
        .await?
        .is_none()
    {
        return Err(Error::Forbidden);
    }
    if db
        .one(
            "SELECT 1 FROM sessions s JOIN principals p ON p.id=s.principal_id
         WHERE p.admin=TRUE AND s.revoked_at IS NULL AND s.expires_at>ts($1) LIMIT 1",
            &[&timestamp(db.now)],
        )
        .await?
        .is_some()
    {
        return Err(Error::Conflict);
    }
    let expires = db.now + TimeDelta::minutes(15);
    let (sid, raw) = session(db, pid, "", expires).await?;
    Ok(json!({"credential":credential(db,&sid,pid,"",expires,raw)}))
}
