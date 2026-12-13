//! Conversation policy is evaluated on the same transaction and clock as the
//! operation it protects. No positive authorization survives a request.
use crate::{Db, Error, Result, decode, hash, id, parse_time, timestamp, token};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

mod contexts;
mod identities;
pub(crate) use identities::recover;
#[cfg(test)]
mod tests;

const READ: i64 = 1;
const WRITE: i64 = 2;
const CLAIM: i64 = 4;
const GRANT: i64 = 8;
const CREATE: i64 = 32;
const ALL: i64 = 63;
const GUIDANCE: i64 = 1 << 30;
const FACILITATOR: i64 = READ | GUIDANCE;
const MAX_DELEGATION: usize = 16;

pub struct Actor {
    pub sid: String,
    pub admin: bool,
    pub expires: DateTime<Utc>,
}

impl Actor {
    fn require_admin(&self) -> Result<()> {
        if self.admin {
            Ok(())
        } else {
            Err(Error::Forbidden)
        }
    }
}

pub async fn authenticate(db: &mut Db, raw: &str) -> Result<Actor> {
    if raw.is_empty() {
        return Err(Error::Unauthenticated);
    }
    let row = db
        .one(
            "SELECT s.id,p.admin,s.expires_at FROM sessions s
         JOIN principals p ON p.id=s.principal_id
         WHERE s.token_hash=$1 AND s.revoked_at IS NULL",
            &[&hash(raw)],
        )
        .await?
        .ok_or(Error::Unauthenticated)?;
    let expires = parse_time(&row.text(2)?)?;
    if expires <= db.now {
        return Err(Error::Unauthenticated);
    }
    Ok(Actor {
        sid: row.text(0)?,
        admin: row.num(1)? == 1,
        expires,
    })
}

// A policy binds an already provisioned, non-administrator session.
// The token's issuer cannot confer any local permissions on its own.
pub async fn federated(db: &mut Db, sid: String, deadline: u64) -> Result<Actor> {
    let row = db
        .one(
            "SELECT s.expires_at FROM sessions s JOIN principals p ON s.principal_id=p.id
        WHERE s.id=$1 AND s.revoked_at IS NULL AND p.admin=FALSE",
            &[&sid],
        )
        .await?
        .ok_or(Error::Unauthenticated)?;
    let end = DateTime::from_timestamp(
        i64::try_from(deadline).map_err(|_| Error::Unauthenticated)?,
        0,
    )
    .ok_or(Error::Unauthenticated)?;
    let expires = parse_time(&row.text(0)?)?.min(end);
    if expires <= db.now {
        return Err(Error::Unauthenticated);
    }
    Ok(Actor {
        sid,
        expires,
        admin: false,
    })
}

// A grant can be valid only as long as every ancestor, owner and issuer is
// valid. Retain the first end time as child archival needs the same ancestry.
struct Grant {
    id: String,
    sid: String,
    issuer: String,
    permissions: i64,
    expires: DateTime<Utc>,
    end: DateTime<Utc>,
    depth: usize,
    terminal: bool,
    revoked: bool,
}

impl Grant {
    fn role(&self) -> Value {
        let role = match self.permissions {
            READ => "observer",
            FACILITATOR => "facilitator",
            _ => "custom",
        };
        json!({"id":self.id, "session_id":self.sid, "issuer_session_id":self.issuer,
               "role":role, "expires_at":timestamp(self.expires)})
    }
}

// UNION deduplicates a repeated (root,id) pair. A cyclic chain terminates
// without reaching a parentless grant and therefore never grants access.
async fn evaluate(db: &mut Db, selector: &'static str, args: &[&str]) -> Result<Vec<Grant>> {
    let query = format!(
        "WITH RECURSIVE chain(root,id) AS (
           SELECT id,id FROM grants WHERE {selector}
           UNION
           SELECT chain.root,g.parent_grant_id FROM chain JOIN grants g ON g.id=chain.id
           WHERE g.parent_grant_id IS NOT NULL
         )
         SELECT root.id,root.session_id,root.issuer_session_id,root.permissions,root.expires_at,
                g.parent_grant_id,g.expires_at,g.revoked_at,
                owner.expires_at,owner.revoked_at,issuer.expires_at,issuer.revoked_at
         FROM chain JOIN grants root ON root.id=chain.root
         JOIN grants g ON g.id=chain.id
         LEFT JOIN sessions owner ON owner.id=g.session_id
         LEFT JOIN sessions issuer ON issuer.id=g.issuer_session_id"
    );
    let mut grants = BTreeMap::new();
    for row in db.rows(&query, args).await? {
        let key = row.text(0)?;
        let current = match grants.entry(key.clone()) {
            std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::btree_map::Entry::Vacant(e) => {
                let expires = parse_time(&row.text(4)?)?;
                e.insert(Grant {
                    id: key,
                    sid: row.text(1)?,
                    issuer: row.text(2)?,
                    permissions: row.num(3)?,
                    expires,
                    end: expires,
                    depth: 0,
                    terminal: false,
                    revoked: false,
                })
            }
        };
        if row.optional(5)?.is_none() {
            current.terminal = true;
        } else {
            current.depth += 1;
        }
        for index in [6, 8, 10] {
            let Some(expiry) = row.optional(index)? else {
                // Missing owner or issuer. Deny even if other ancestors exist.
                current.revoked = true;
                current.end = current.end.min(db.now);
                continue;
            };
            current.end = current.end.min(parse_time(&expiry)?);
            if let Some(at) = row.optional(index + 1)? {
                current.revoked = true;
                current.end = current.end.min(parse_time(&at)?);
            }
        }
    }
    Ok(grants.into_values().filter(|g| g.terminal).collect())
}

async fn direct(db: &mut Db, sid: &str, cid: &str) -> Result<Vec<Grant>> {
    let grants = evaluate(db, "session_id=$1 AND context_id=$2", &[sid, cid]).await?;
    Ok(grants
        .into_iter()
        .filter(|g| !g.revoked && g.end > db.now)
        .collect())
}

pub async fn has_direct(db: &mut Db, sid: &str, cid: &str, permission: i64) -> Result<bool> {
    Ok(direct(db, sid, cid)
        .await?
        .iter()
        .any(|g| g.permissions & permission == permission))
}

async fn archived_at(db: &mut Db, cid: &str) -> Result<Option<DateTime<Utc>>> {
    let row = db
        .one(
            "SELECT a.archived_at,cr.creator_grant_id,p.parent_context_id
         FROM contexts c LEFT JOIN context_archives a ON a.context_id=c.id
         LEFT JOIN context_creators cr ON cr.context_id=c.id
         LEFT JOIN context_parents p ON p.context_id=c.id WHERE c.id=$1",
            &[cid],
        )
        .await?
        .ok_or(Error::NotFound)?;
    let mut archived = row.optional(0)?.map(|t| parse_time(&t)).transpose()?;
    if let Some(id) = row.optional(1)? {
        let creator = evaluate(db, "id=$1", &[&id])
            .await?
            .pop()
            .ok_or(Error::Invalid)?;
        if creator.end <= db.now {
            archived = Some(archived.map_or(creator.end, |at| at.min(creator.end)));
        }
    } else if row.optional(2)?.is_some() {
        return Err(Error::Invalid);
    }
    Ok(archived)
}

pub(super) async fn active(db: &mut Db, cid: &str) -> Result<()> {
    if archived_at(db, cid).await?.is_some() {
        return Err(Error::Invalid);
    }
    Ok(())
}

pub async fn require(db: &mut Db, a: &Actor, cid: &str, permission: i64) -> Result<()> {
    let mut context = cid.to_owned();
    let mut seen = HashSet::new();
    while seen.insert(context.clone()) {
        if has_direct(db, &a.sid, &context, permission).await? {
            if permission & !(READ | GRANT) != 0 {
                active(db, &context).await?;
            }
            return Ok(());
        }
        // Only a read may follow a parent-readable edge. Possessing the
        // administrative bit never supplies a shortcut to private contents.
        if permission != READ {
            break;
        }
        let Some(row) = db
            .one(
                "SELECT parent_context_id,parent_readable FROM context_parents WHERE context_id=$1",
                &[&context],
            )
            .await?
        else {
            break;
        };
        if row.num(1)? != 1 {
            break;
        }
        context = row.text(0)?;
    }
    Err(Error::Forbidden)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Name {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ContextId {
    context_id: String,
}

pub async fn dispatch(db: &mut Db, a: &Actor, route: &str, body: Value) -> Result<Value> {
    match route {
        "workspaces/create" => contexts::workspace(db, a, decode(body)?).await,
        "contexts/create" => contexts::create(db, a, decode(body)?).await,
        "contexts/create-child" => contexts::child(db, a, decode(body)?).await,
        "contexts/list" => contexts::list(db, a, decode(body)?).await,
        "contexts/children" => contexts::children(db, a, decode(body)?).await,
        "contexts/get" => contexts::get(db, a, decode(body)?).await,
        "contexts/archive" => contexts::archive(db, a, decode(body)?).await,
        "contexts/access" => identities::access(db, a, decode(body)?).await,
        "contexts/assign" => identities::assign(db, a, decode(body)?).await,
        "principals/create" => identities::create(db, a, decode(body)?).await,
        "sessions/mint" => identities::mint(db, a, decode(body)?).await,
        "sessions/delegate" => identities::delegate(db, a, decode(body)?).await,
        "sessions/revoke" => identities::revoke_session(db, a, decode(body)?).await,
        "grants/create" => identities::grant(db, a, decode(body)?).await,
        "grants/revoke" => identities::revoke_grant(db, a, decode(body)?).await,
        "participants/list" => contexts::participants(db, a, decode(body)?).await,
        _ => Err(Error::NotFound),
    }
}

fn valid_name(name: &str) -> Result<()> {
    if name.trim().is_empty() || name.len() > 4096 || name.contains('\0') {
        return Err(Error::Invalid);
    }
    Ok(())
}

async fn issue(
    db: &mut Db,
    actor: &Actor,
    target: &str,
    cid: &str,
    permissions: i64,
    expires: DateTime<Utc>,
    parent: &str,
) -> Result<Grant> {
    let grant_id = id();
    db.exec(
        "INSERT INTO grants(id,session_id,context_id,parent_grant_id,issuer_session_id,permissions,expires_at,created_at)
         VALUES($1,$2,$3,NULLIF($4,''),$5,CAST($6 AS INTEGER),ts($7),ts($8))",
        &[&grant_id,target,cid,parent,&actor.sid,&permissions.to_string(),&timestamp(expires),&timestamp(db.now)]
    ).await?;
    Ok(Grant {
        id: grant_id,
        sid: target.to_owned(),
        issuer: actor.sid.clone(),
        permissions,
        expires,
        end: expires,
        depth: 0,
        terminal: true,
        revoked: false,
    })
}
