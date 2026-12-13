use super::*;
use auth::{Actor, require};
use serde::Deserialize;

pub async fn audit(
    db: &mut Db,
    sid: &str,
    operation: &str,
    cid: &str,
    subject: &str,
    federated: bool,
) -> Result<()> {
    db.exec(
        "INSERT INTO audit_events(id,occurred_at,session_id,operation,context_id,subject_id,authentication)
             VALUES ($1,ts($2),$3,$4,NULLIF($5,''),NULLIF($6,''),$7)",
        &[&id(), &timestamp(db.now), sid, operation, cid, subject, if federated {"oidc"} else {"session"}],
    )
    .await?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    #[serde(default)]
    context_id: String,
    #[serde(default)]
    after_id: String,
    limit: Option<usize>,
}
impl Page {
    fn limit(&self) -> Result<usize> {
        let n = self.limit.unwrap_or(100);
        if !(1..=500).contains(&n) {
            return Err(Error::Invalid);
        }
        Ok(n)
    }
}

pub async fn list(db: &mut Db, a: &Actor, body: Value) -> Result<Value> {
    if !a.admin {
        return Err(Error::Forbidden);
    }
    let p: Page = decode(body)?;
    if !p.context_id.is_empty() {
        require(db, a, &p.context_id, 1).await?;
    }
    let limit = p.limit()?;
    if !p.after_id.is_empty()
        && (p.after_id.len() != 32
            || !p.after_id.bytes().all(|b| b.is_ascii_hexdigit())
            || db
                .one(
                    "SELECT 1 FROM audit_events WHERE id=$1 AND COALESCE(context_id,'')=$2",
                    &[&p.after_id, &p.context_id],
                )
                .await?
                .is_none())
    {
        return Err(Error::Invalid);
    }
    let rows = db
        .rows(
            "SELECT id,occurred_at,session_id,operation,subject_id,authentication FROM audit_events
        WHERE COALESCE(context_id,'')=$1 AND ($2='' OR (occurred_at,id) >
          (SELECT occurred_at,id FROM audit_events WHERE id=$2 AND COALESCE(context_id,'')=$1))
        ORDER BY occurred_at,id LIMIT CAST($3 AS BIGINT)",
            &[&p.context_id, &p.after_id, &(limit + 1).to_string()],
        )
        .await?;
    let more = rows.len() > limit;
    let mut entries = vec![];
    for r in rows.into_iter().take(limit) {
        entries.push(
            json!({"id":r.text(0)?,"occurred_at":r.text(1)?,"session_id":r.text(2)?,
            "operation":r.text(3)?,"subject_id":r.optional(4)?,"authentication":r.text(5)?}),
        );
    }
    Ok(json!({"events":entries,"has_more":more,"next_after":entries.last().map(|r|&r["id"])}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Add {
    reference: Reference,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reference {
    context_id: String,
    kind: String,
    uri: String,
}

pub async fn references(db: &mut Db, a: &Actor, route: &str, body: Value) -> Result<Value> {
    if route == "references/add" {
        let r = decode::<Add>(body)?.reference;
        require(db, a, &r.context_id, 2).await?;
        if r.kind.is_empty()
            || r.kind.len() > 256
            || !r
                .kind
                .bytes()
                .enumerate()
                .all(|(i, b)| b.is_ascii_alphanumeric() || (i > 0 && b"._-+/".contains(&b)))
            || r.uri.len() > 8192
            || r.uri.chars().any(char::is_control)
            || url::Url::parse(&r.uri).is_err()
        {
            return Err(Error::Invalid);
        }
        let rid = id();
        let at = timestamp(db.now);
        db.exec(
            "INSERT INTO refs(id,context_id,kind,uri,created_at) VALUES($1,$2,$3,$4,ts($5))",
            &[&rid, &r.context_id, &r.kind, &r.uri, &at],
        )
        .await?;
        return Ok(
            json!({"reference":{"id":rid,"context_id":r.context_id,"kind":r.kind,"uri":r.uri,"created_at":at}}),
        );
    }
    let p: Page = decode(body)?;
    require(db, a, &p.context_id, 1).await?;
    let limit = p.limit()?;
    let rows = db
        .rows(
            "SELECT id,kind,uri,created_at FROM refs WHERE context_id=$1 AND ($2='' OR
        (created_at,id) > (SELECT created_at,id FROM refs WHERE id=$2 AND context_id=$1))
        ORDER BY created_at,id LIMIT CAST($3 AS BIGINT)",
            &[&p.context_id, &p.after_id, &(limit + 1).to_string()],
        )
        .await?;
    let more = rows.len() > limit;
    let mut entries = vec![];
    for r in rows.into_iter().take(limit) {
        entries.push(json!({"id":r.text(0)?,"kind":r.text(1)?,"uri":r.text(2)?,"created_at":r.text(3)?,"context_id":p.context_id}));
    }
    Ok(
        json!({"reference_page":{"references":entries,"has_more":more,"next_after":entries.last().and_then(|r|r["id"].as_str()).unwrap_or(&p.after_id)}}),
    )
}
