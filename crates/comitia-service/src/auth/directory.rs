//! An issuer and subject identify one directory entry. No reusable local
//! credential or grant is issued. Group rights live only in this request.
use super::*;
use comitia_identity::VerifiedIdentity;

pub(super) async fn managed(db: &mut Db, sid: &str) -> Result<bool> {
    Ok(db
        .one("SELECT 1 FROM federated_users WHERE session_id=$1", &[sid])
        .await?
        .is_some())
}

async fn enroll(db: &mut Db, login: &VerifiedIdentity) -> Result<String> {
    let sid = id();
    let pid = id();
    let name = format!("Member {}", &sid[..8]);
    let at = timestamp(db.now);
    db.exec(
        "INSERT INTO principals(id,name,admin,created_at) VALUES($1,$2,FALSE,ts($3))",
        &[&pid, &name, &at],
    )
    .await?;
    // The durable directory record has no bearer credential. A native token
    // hash is always hexadecimal. Login expiry comes from the signed JWT.
    db.exec(
        "INSERT INTO sessions(id,principal_id,token_hash,expires_at,created_at)
             VALUES($1,$2,$3,ts($4),ts($5))",
        &[
            &sid,
            &pid,
            &format!("federated:{sid}"),
            "9999-12-31T23:59:59.000000Z",
            &at,
        ],
    )
    .await?;
    db.exec(
        "INSERT INTO federated_users(session_id,issuer,subject) VALUES($1,$2,$3)",
        &[&sid, &login.issuer, &login.subject],
    )
    .await?;
    crate::records::audit(db, &sid, "users/enroll", "", &pid, true).await?;
    Ok(sid)
}

// If a read needs to create a user or refresh routing, retry the whole
// lookup under the writer lock. Do not retain the old authorization result.
pub(crate) async fn login(
    db: &mut Db,
    login: &VerifiedIdentity,
    writable: bool,
) -> Result<Option<Actor>> {
    if let Some(actor) = agents::login(db, login).await? {
        return Ok(Some(actor));
    }
    if let Some(sid) = &login.session_id {
        if managed(db, sid).await? || agents::registered(db, sid).await? {
            return Err(Error::Unauthenticated);
        }
        return federated(db, sid.clone(), login.expires).await.map(Some);
    }
    if login.roles.is_empty() || login.roles.len() > 256 {
        return Err(Error::Unauthenticated);
    }
    let sid = match db
        .one(
            "SELECT session_id FROM federated_users WHERE issuer=$1 AND subject=$2",
            &[&login.issuer, &login.subject],
        )
        .await?
    {
        Some(row) => row.text(0)?,
        None if writable => enroll(db, login).await?,
        None => return Ok(None),
    };
    let mut actor = federated(db, sid, login.expires).await?;
    let end = timestamp(actor.expires);
    let known = db
        .rows(
            "SELECT context_id FROM federated_presence WHERE session_id=$1 AND expires_at>=ts($2)",
            &[&actor.sid, &end],
        )
        .await?
        .into_iter()
        .map(|r| r.text(0))
        .collect::<Result<HashSet<_>>>()?;
    let mut roles = BTreeMap::new();
    for (cid, role) in &login.roles {
        let mask = match role.as_str() {
            "observer" => READ,
            "facilitator" => FACILITATOR,
            _ => return Err(Error::Unauthenticated),
        };
        if !known.contains(cid) {
            if !writable {
                return Ok(None);
            }
            db.exec(
                "INSERT INTO federated_presence(session_id,context_id,expires_at)
                VALUES($1,$2,ts($3)) ON CONFLICT(session_id,context_id)
                DO UPDATE SET expires_at=excluded.expires_at",
                &[&actor.sid, cid, &end],
            )
            .await?;
        }
        roles.insert(cid.clone(), mask);
    }
    actor.groups = Some(roles);
    Ok(Some(actor))
}

// Presence is only used for message addressing, never authorizing the sender.
pub(super) async fn addressable(db: &mut Db, sid: &str, cid: &str) -> Result<bool> {
    Ok(db
        .one(
            "SELECT 1 FROM federated_presence f JOIN sessions s ON s.id=f.session_id
               WHERE f.session_id=$1 AND f.context_id=$2 AND f.expires_at>ts($3)
               AND s.expires_at>ts($3) AND s.revoked_at IS NULL",
            &[sid, cid, &timestamp(db.now)],
        )
        .await?
        .is_some())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct List {
    #[serde(default)]
    after_id: String,
    limit: Option<usize>,
}
pub(super) async fn list(db: &mut Db, a: &Actor, req: List) -> Result<Value> {
    a.require_admin()?;
    let n = req.limit.unwrap_or(100);
    if !(1..=500).contains(&n) || req.after_id.len() > 128 {
        return Err(Error::Invalid);
    }
    let rows = db
        .rows(
            "SELECT s.id,s.principal_id,u.issuer,u.subject,s.created_at,s.revoked_at
        FROM federated_users u JOIN sessions s ON u.session_id=s.id
        WHERE u.session_id>$1 ORDER BY u.session_id LIMIT CAST($2 AS BIGINT)",
            &[&req.after_id, &(n + 1).to_string()],
        )
        .await?;
    let more = rows.len() > n;
    let mut users = vec![];
    for row in rows.into_iter().take(n) {
        users.push(
            json!({"session_id":row.text(0)?, "principal_id":row.text(1)?,
            "issuer":row.text(2)?, "subject":row.text(3)?, "created_at":row.text(4)?,
            "revoked_at":row.optional(5)?}),
        );
    }
    Ok(json!({"users":users,"has_more":more,"next_after":users.last().map(|u|&u["session_id"])}))
}
