//! Agent names and owners are labels. Only a native credential or the exact
//! signed (issuer, subject, client) tuple can assume the durable session.
use super::*;
use comitia_identity::{VerifiedIdentity, Verifier};
use subtle::ConstantTimeEq;

pub(super) async fn registered(db: &mut Db, sid: &str) -> Result<bool> {
    Ok(db
        .one("SELECT 1 FROM agents WHERE session_id=$1", &[sid])
        .await?
        .is_some())
}

pub(super) async fn login(db: &mut Db, identity: &VerifiedIdentity) -> Result<Option<Actor>> {
    // Match either half first. A disabled or mismatched machine must never
    // fall through to human directory enrollment or a group grant.
    let client = identity.client_id.as_deref().unwrap_or_default();
    let Some(row) = db
        .one(
            "SELECT session_id,subject,client_id,status,generation,synced,valid_after
        FROM agents WHERE issuer=$1 AND (subject=$2 OR client_id=$3)",
            &[&identity.issuer, &identity.subject, client],
        )
        .await?
    else {
        return if identity.agent_eligible {
            Err(Error::Unauthenticated)
        } else {
            Ok(None)
        };
    };
    if !identity.agent_eligible
        || row.optional(1)?.as_ref() != Some(&identity.subject)
        || row.text(2)? != client
        || row.text(3)? != "active"
        || row.num(4)? != row.num(5)?
        || identity.issued_at < row.num(6)? as u64
    {
        return Err(Error::Unauthenticated);
    }
    federated(db, row.text(0)?, identity.expires)
        .await
        .map(Some)
}

fn label(value: &str, limit: usize) -> Result<()> {
    if value.is_empty()
        || value.len() > limit
        || value.trim() != value
        || value.chars().any(char::is_control)
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    name: String,
    owner: String,
    mode: String,
    client_id: Option<String>,
    subject: Option<String>,
    context_id: String,
    role: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    context_id: String,
    session_id: String,
    action: String,
    owner: Option<String>,
    role: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    context_id: String,
    #[serde(default)]
    after_id: String,
    limit: Option<usize>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sync {
    session_id: String,
    generation: i64,
    subject: String,
}

fn credential() -> String {
    format!("ct_agent_{}{}", id(), id())
}

async fn access(db: &mut Db, a: &Actor, sid: &str, cid: &str, role: &str) -> Result<()> {
    let mask = match role {
        "none" => 0,
        "reader" => READ,
        "writer" => READ | WRITE,
        "worker" => READ | WRITE | CLAIM,
        _ => return Err(Error::Invalid),
    };
    if mask != 0 {
        active(db, cid).await?;
    }
    // Agent grants never include delegation. Replace only this conversation.
    db.exec("UPDATE grants SET revoked_at=ts($3) WHERE session_id=$1 AND context_id=$2 AND revoked_at IS NULL",
        &[sid,cid,&timestamp(db.now)]).await?;
    if mask != 0 {
        issue(db, a, sid, cid, mask, a.expires, "").await?;
    }
    Ok(())
}

async fn check_subject(db: &mut Db, policy: &Verifier, subject: &str, client: &str) -> Result<()> {
    label(subject, 512)?;
    label(client, 512)?;
    if !policy.permits_agent(subject, client)
        || db
            .one(
                "SELECT 1 FROM federated_users WHERE issuer=$1 AND subject=$2",
                &[policy.agent_issuer().ok_or(Error::Forbidden)?, subject],
            )
            .await?
            .is_some()
    {
        return Err(Error::Conflict);
    }
    Ok(())
}

async fn create(db: &mut Db, a: &Actor, req: Create, policy: Option<&Verifier>) -> Result<Value> {
    label(&req.name, 128)?;
    label(&req.owner, 128)?;
    let sid = id();
    let mut out = json!({"session_id":sid});
    let mut digest = String::new();
    let mut issuer = "";
    let mut client = String::new();
    let mut subject = String::new();
    if req.mode != "external" && (req.client_id.is_some() || req.subject.is_some()) {
        return Err(Error::Invalid);
    }
    match req.mode.as_str() {
        "native" => {
            let raw = credential();
            digest = hash(&raw);
            out["token"] = json!(raw);
        }
        "managed" | "external" => {
            let policy = policy.ok_or(Error::Forbidden)?;
            issuer = policy.agent_issuer().ok_or(Error::Forbidden)?;
            if req.mode == "managed" {
                policy.provisioner_digest().ok_or(Error::Forbidden)?;
                client = format!("comitia-{sid}");
            } else {
                client = req.client_id.ok_or(Error::Invalid)?;
                subject = req.subject.ok_or(Error::Invalid)?;
                if client.strip_prefix("comitia-").is_some_and(|suffix| {
                    suffix.len() == 32
                        && suffix
                            .bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                }) {
                    return Err(Error::Invalid);
                }
                check_subject(db, policy, &subject, &client).await?;
            }
            out["client_id"] = json!(client);
        }
        _ => return Err(Error::Invalid),
    }
    let at = timestamp(db.now);
    let pid = id();
    db.exec(
        "INSERT INTO principals(id,name,admin,created_at) VALUES($1,$2,FALSE,ts($3))",
        &[&pid, &req.name, &at],
    )
    .await?;
    db.exec(
        "INSERT INTO sessions(id,principal_id,token_hash,expires_at,created_at)
        VALUES($1,$2,$3,ts($4),ts($5))",
        &[
            &sid,
            &pid,
            &format!("agent:{sid}"),
            "9999-12-31T23:59:59.000000Z",
            &at,
        ],
    )
    .await?;
    db.exec(
        "INSERT INTO agents(session_id,name,owner,mode,issuer,subject,client_id,token_hash,status,
        generation,synced,action,valid_after,requested_by,updated_at)
        VALUES($1,$2,$3,$4,NULLIF($5,''),NULLIF($6,''),NULLIF($7,''),NULLIF($8,''),'active',
        1,CASE WHEN $4='managed' THEN 0 ELSE 1 END,'create',0,$9,ts($10))",
        &[
            &sid, &req.name, &req.owner, &req.mode, issuer, &subject, &client, &digest, &a.sid, &at,
        ],
    )
    .await?;
    access(db, a, &sid, &req.context_id, &req.role).await?;
    Ok(out)
}

async fn lifecycle(db: &mut Db, a: &Actor, sid: &str, action: &str) -> Result<Value> {
    let row = db
        .one(
            "SELECT mode,status,generation,synced FROM agents WHERE session_id=$1",
            &[sid],
        )
        .await?
        .ok_or(Error::NotFound)?;
    let mode = row.text(0)?;
    let old = row.text(1)?;
    if old == "retired" || (row.num(2)? != row.num(3)? && !matches!(action, "disable" | "retire")) {
        return Err(Error::Conflict);
    }
    let status = match (action, old.as_str()) {
        ("disable", "active") => "disabled",
        ("enable", "disabled") => "active",
        ("rotate", "active") if mode != "external" => "active",
        ("retire", _) => "retired",
        _ => return Err(Error::Conflict),
    };
    let mut out = json!({"session_id":sid});
    let mut digest = String::new();
    if mode == "native" && action == "rotate" {
        let raw = credential();
        digest = hash(&raw);
        out["token"] = json!(raw);
    }
    db.exec(
        "UPDATE agents SET status=$2,action=$3,generation=generation+1,
        synced=CASE WHEN mode='managed' THEN synced ELSE generation+1 END,
        token_hash=CASE WHEN $2='retired' THEN NULL ELSE COALESCE(NULLIF($4,''),token_hash) END,
        valid_after=CAST($5 AS BIGINT), requested_by=$6,updated_at=ts($7) WHERE session_id=$1",
        &[
            sid,
            status,
            action,
            &digest,
            &(db.now.timestamp() + 1).to_string(),
            &a.sid,
            &timestamp(db.now),
        ],
    )
    .await?;
    if status == "retired" {
        db.exec(
            "UPDATE sessions SET revoked_at=ts($2) WHERE id=$1",
            &[sid, &timestamp(db.now)],
        )
        .await?;
    }
    Ok(out)
}

pub(super) async fn retire(db: &mut Db, a: &Actor, sid: &str) -> Result<Value> {
    lifecycle(db, a, sid, "retire").await?;
    Ok(json!({}))
}

async fn update(db: &mut Db, a: &Actor, req: Update) -> Result<Value> {
    let sid = &req.session_id;
    if (req.action == "owner") != req.owner.is_some()
        || (req.action == "access") != req.role.is_some()
    {
        return Err(Error::Invalid);
    }
    if !matches!(req.action.as_str(), "owner" | "access") {
        return lifecycle(db, a, sid, &req.action).await;
    }
    if db
        .one(
            "SELECT 1 FROM agents WHERE session_id=$1 AND status<>'retired'",
            &[sid],
        )
        .await?
        .is_none()
    {
        return Err(Error::NotFound);
    }
    if let Some(owner) = req.owner {
        label(&owner, 128)?;
        db.exec(
            "UPDATE agents SET owner=$2,updated_at=ts($3) WHERE session_id=$1",
            &[sid, &owner, &timestamp(db.now)],
        )
        .await?;
    } else if let Some(role) = req.role {
        access(db, a, sid, &req.context_id, &role).await?;
    }
    Ok(json!({"session_id":sid}))
}

async fn list(db: &mut Db, req: Page, policy: Option<&Verifier>) -> Result<Value> {
    let n = req.limit.unwrap_or(50);
    if !(1..=100).contains(&n) || req.after_id.len() > 128 {
        return Err(Error::Invalid);
    }
    let rows=db.rows("SELECT session_id,name,owner,mode,issuer,subject,client_id,status,generation,synced,action,updated_at
        FROM agents WHERE session_id>$1 ORDER BY session_id LIMIT CAST($2 AS BIGINT)",
        &[&req.after_id,&(n+1).to_string()]).await?;
    let more = rows.len() > n;
    // Read the page in a fixed number of queries. Keep the same grant and
    // session ancestry checks as a single access decision.
    let mut items = Vec::new();
    let mut rights = BTreeMap::new();
    let mut instances_by_agent: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut activity_by_agent: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    if let Some(last) = rows.iter().take(n).next_back() {
        let end = last.text(0)?;
        let range = [req.context_id.as_str(), req.after_id.as_str(), end.as_str()];
        for grant in evaluate(
            db,
            "context_id=$1 AND revoked_at IS NULL AND session_id IN
            (SELECT session_id FROM agents WHERE session_id>$2 AND session_id<=$3)",
            &range,
        )
        .await?
        {
            if !grant.revoked && grant.end > db.now {
                rights.insert(grant.sid, (grant.permissions, timestamp(grant.end)));
            }
        }
        let cutoff = timestamp(db.now - chrono::Duration::seconds(90));
        for r in db.rows("SELECT session_id,instance_id,label,last_seen FROM (
            SELECT p.*,row_number() OVER (PARTITION BY p.session_id ORDER BY last_seen DESC,instance_id) AS pos
            FROM instance_presence p JOIN agents a ON a.session_id=p.session_id
            WHERE context_id=$1 AND p.session_id>$2 AND p.session_id<=$3 AND last_seen>ts($4)
        ) recent WHERE pos<=10 ORDER BY session_id,pos",
            &[range[0],range[1],range[2],&cutoff]).await? {
            instances_by_agent.entry(r.text(0)?).or_default().push(
                json!({"id":r.text(1)?,"label":r.text(2)?,"last_seen":r.text(3)?}));
        }
        for r in db.rows("SELECT agent,operation,occurred_at FROM (
            SELECT a.session_id AS agent,e.operation,e.occurred_at,
                row_number() OVER (PARTITION BY a.session_id ORDER BY e.occurred_at DESC,e.id) AS pos
            FROM audit_events e JOIN agents a ON (e.session_id=a.session_id OR e.subject_id=a.session_id)
            WHERE e.context_id=$1 AND a.session_id>$2 AND a.session_id<=$3
        ) recent WHERE pos<=10 ORDER BY agent,pos",&range).await? {
            activity_by_agent.entry(r.text(0)?).or_default().push(
                json!({"operation":r.text(1)?,"created_at":r.text(2)?}));
        }
    }
    for row in rows.into_iter().take(n) {
        let sid = row.text(0)?;
        let right = rights.get(&sid);
        let role = match right.map(|(mask, _)| *mask) {
            Some(7) => "worker",
            Some(3) => "writer",
            Some(1) => "reader",
            _ => "none",
        };
        let instances = instances_by_agent.remove(&sid).unwrap_or_default();
        let activity = activity_by_agent.remove(&sid).unwrap_or_default();
        items.push(json!({"session_id":sid,"name":row.text(1)?,"owner":row.text(2)?,"mode":row.text(3)?,
            "issuer":row.optional(4)?,"subject":row.optional(5)?,"client_id":row.optional(6)?,
            "status":row.text(7)?,"generation":row.num(8)?,"synced":row.num(9)?,"action":row.text(10)?,
            "updated_at":row.text(11)?,"role":role,"instances":instances,"activity":activity,
            "access_expires_at":right.map(|(_,end)|end)}));
    }
    let issuer = policy.and_then(Verifier::agent_issuer);
    Ok(
        json!({"agents":items,"next_after":items.last().map(|v|&v["session_id"]),"has_more":more,
        "issuer":issuer,"external_enabled":issuer.is_some(),"managed_enabled":policy.and_then(Verifier::provisioner_digest).is_some()}),
    )
}

pub(crate) async fn manage(
    db: &mut Db,
    a: &Actor,
    route: &str,
    body: Value,
    policy: Option<&Verifier>,
) -> Result<Value> {
    a.require_admin()?;
    let cid = body["context_id"].as_str().ok_or(Error::Invalid)?;
    require(db, a, cid, READ).await?;
    match route {
        "agents/create" => create(db, a, decode(body)?, policy).await,
        "agents/update" => update(db, a, decode(body)?).await,
        "agents/list" => list(db, decode(body)?, policy).await,
        _ => Err(Error::Forbidden),
    }
}

// A provisioning credential only reads desired machine state and confirms
// provider subjects. It cannot change grants, read messages or assume a session.
pub(crate) async fn provision(
    db: &mut Db,
    raw: &str,
    route: &str,
    body: Value,
    policy: &Verifier,
) -> Result<Value> {
    let expected = policy.provisioner_digest().ok_or(Error::Unauthenticated)?;
    if !raw.starts_with("cp_")
        || raw.len() != 67
        || !bool::from(hash(raw).as_bytes().ct_eq(expected.as_bytes()))
    {
        return Err(Error::Unauthenticated);
    }
    let issuer = policy.agent_issuer().ok_or(Error::Forbidden)?;
    if route == "agents/pending" {
        if body != json!({}) {
            return Err(Error::Invalid);
        }
        let mut agents = vec![];
        for r in db.rows("SELECT session_id,name,issuer,client_id,subject,status,action,generation
            FROM agents WHERE mode='managed' AND issuer=$1 AND synced<>generation ORDER BY updated_at,session_id LIMIT 100",&[issuer]).await? {
            agents.push(json!({"session_id":r.text(0)?,"name":r.text(1)?,"issuer":r.text(2)?,
                "client_id":r.text(3)?,"subject":r.optional(4)?,"status":r.text(5)?,
                "action":r.text(6)?,"generation":r.num(7)?}));
        }
        return Ok(json!({"agents":agents}));
    }
    if route != "agents/sync" {
        return Err(Error::Forbidden);
    }
    let req: Sync = decode(body)?;
    let sid = &req.session_id;
    let r = db
        .one(
            "SELECT client_id,subject,generation,synced,requested_by,action FROM agents
        WHERE session_id=$1 AND issuer=$2 AND mode='managed'",
            &[sid, issuer],
        )
        .await?
        .ok_or(Error::NotFound)?;
    if r.num(2)? != req.generation || r.optional(1)?.is_some_and(|s| s != req.subject) {
        return Err(Error::Conflict);
    }
    check_subject(db, policy, &req.subject, &r.text(0)?).await?;
    if r.num(3)? != req.generation {
        // Old tokens must not revive after a provider change. JWT iat is
        // second-granular so a replacement may need to wait for the next tick.
        let cutoff = if r.text(5)? == "create" {
            0
        } else {
            db.now.timestamp() + 1
        };
        db.exec("UPDATE agents SET synced=generation,subject=$2,updated_at=ts($3),valid_after=CAST($4 AS BIGINT)
            WHERE session_id=$1",&[sid,&req.subject,&timestamp(db.now),&cutoff.to_string()]).await?;
        crate::records::audit(db, &r.text(4)?, "agents/sync", "", sid, false).await?;
    }
    Ok(json!({"session_id":sid}))
}
