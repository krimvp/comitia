//! Self-reported instance metadata is scoped to the authenticated session.
//! Presence never contributes to authorization or lease ownership.
use super::*;
use auth::{Actor, require};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Resume {
    context_id: String,
    #[serde(alias = "instance")]
    agent_instance: Instance,
    resume: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Instance {
    id: String,
    #[serde(default)]
    label: String,
}

fn valid_instance(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

pub async fn resume(db: &mut Db, a: &Actor, body: Value) -> Result<Value> {
    let q: Resume = decode(body)?;
    require(db, a, &q.context_id, 1).await?;
    auth::active(db, &q.context_id).await?;
    let instance = q.agent_instance;
    if !valid_instance(&instance.id)
        || instance.label.len() > 128
        || instance.label.chars().any(char::is_control)
        || !q.resume.is_object()
        || q.resume.to_string().len() > 4096
    {
        return Err(Error::Invalid);
    }
    update(
        db,
        &a.sid,
        &q.context_id,
        &instance.id,
        &instance.label,
        &q.resume.to_string(),
    )
    .await?;
    Ok(json!({}))
}

pub async fn update(
    db: &mut Db,
    sid: &str,
    cid: &str,
    iid: &str,
    label: &str,
    resume: &str,
) -> Result<()> {
    db.exec(
        "INSERT INTO instance_presence(session_id,context_id,instance_id,label,last_seen,resume)
        VALUES($1,$2,$3,$4,ts($5),NULLIF($6,''))
        ON CONFLICT(session_id,context_id,instance_id) DO UPDATE SET
        label=COALESCE(NULLIF(excluded.label,''),instance_presence.label),
        last_seen=excluded.last_seen,resume=COALESCE(excluded.resume,instance_presence.resume)",
        &[sid, cid, iid, label, &timestamp(db.now), resume],
    )
    .await?;
    db.exec("DELETE FROM instance_presence WHERE session_id=$1 AND context_id=$2 AND instance_id<>$3
        AND instance_id NOT IN (SELECT instance_id FROM instance_presence WHERE session_id=$1 AND context_id=$2 AND instance_id<>$3
        ORDER BY last_seen DESC,instance_id DESC LIMIT 63)",&[sid,cid,iid]).await?;
    db.exec(
        "DELETE FROM instance_presence WHERE context_id=$1 AND session_id IN
        (SELECT id FROM sessions WHERE expires_at<=ts($2) OR revoked_at<=ts($2))",
        &[cid, &timestamp(db.now - chrono::Duration::days(1))],
    )
    .await?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    context_id: String,
    #[serde(default)]
    after_id: String,
    #[serde(default)]
    page: bool,
    limit: Option<usize>,
}

pub async fn list(db: &mut Db, a: &Actor, body: Value) -> Result<Value> {
    let q: Page = decode(body)?;
    require(db, a, &q.context_id, 1).await?;
    let limit = q.limit.unwrap_or(100);
    if !(1..=1000).contains(&limit) {
        return Err(Error::Invalid);
    }
    let (sid, iid) = if q.after_id.is_empty() {
        ("", "")
    } else {
        q.after_id
            .split_once('/')
            .filter(|(s, i)| !s.is_empty() && valid_instance(i))
            .ok_or(Error::Invalid)?
    };
    let rows=db.rows("SELECT p.session_id,p.instance_id,p.label,p.last_seen,p.resume,s.expires_at,s.revoked_at
        FROM instance_presence p JOIN sessions s ON p.session_id=s.id
        WHERE p.context_id=$1 AND (p.session_id,p.instance_id)>($2,$3)
        AND s.expires_at>ts($4) AND (s.revoked_at IS NULL OR s.revoked_at>ts($4))
        ORDER BY p.session_id,p.instance_id LIMIT CAST($5 AS BIGINT)",
        &[&q.context_id,sid,iid,&timestamp(db.now-chrono::Duration::days(1)),&(limit+1).to_string()]).await?;
    let more = rows.len() > limit;
    let paged = q.page || !q.after_id.is_empty();
    let mut next = q.after_id;
    let mut instances = Vec::new();
    for row in rows.into_iter().take(limit) {
        let session = row.text(0)?;
        let instance = row.text(1)?;
        next = format!("{session}/{instance}");
        let seen = row.text(3)?;
        let age = (db.now - parse_time(&seen)?).num_seconds().max(0);
        let active = row.optional(6)?.is_none() && parse_time(&row.text(5)?)? > db.now;
        let mut item = json!({"session_id":session,"context_id":q.context_id,"id":instance,"last_seen":seen,
            "active":active,"seen_seconds_ago":age,"recent":age<90});
        let label = row.text(2)?;
        if !label.is_empty() {
            item["label"] = json!(label)
        }
        if let Some(resume) = row.optional(4)? {
            item["resume"] = serde_json::from_str(&resume).map_err(|_| Error::Internal)?
        }
        instances.push(item);
    }
    Ok(if paged {
        json!({"instance_page":{"instances":instances,"next_after":next,"has_more":more}})
    } else {
        json!({"instances":instances})
    })
}
