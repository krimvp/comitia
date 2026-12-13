use super::*;

pub(super) async fn workspace(db: &mut Db, actor: &Actor, req: Name) -> Result<Value> {
    actor.require_admin()?;
    valid_name(&req.name)?;
    let wid = id();
    let at = timestamp(db.now);
    db.exec(
        "INSERT INTO workspaces(id,name,created_at) VALUES($1,$2,ts($3))",
        &[&wid, &req.name, &at],
    )
    .await?;
    Ok(json!({"workspace":{"id":wid,"name":req.name,"created_at":at}}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Create {
    create_context: Root,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Root {
    workspace_id: String,
    name: String,
}

async fn insert(db: &mut Db, wid: &str, name: &str) -> Result<String> {
    valid_name(name)?;
    let cid = id();
    db.exec(
        "INSERT INTO contexts(id,workspace_id,name,created_at) VALUES($1,$2,$3,ts($4))",
        &[&cid, wid, name, &timestamp(db.now)],
    )
    .await?;
    Ok(cid)
}

pub(super) async fn create(db: &mut Db, a: &Actor, req: Create) -> Result<Value> {
    a.require_admin()?;
    let Root { workspace_id, name } = req.create_context;
    if db
        .one("SELECT id FROM workspaces WHERE id=$1", &[&workspace_id])
        .await?
        .is_none()
    {
        return Err(Error::NotFound);
    }
    let cid = insert(db, &workspace_id, &name).await?;
    issue(db, a, &a.sid, &cid, ALL, a.expires, "").await?;
    Ok(json!({"context":metadata(db,&cid).await?}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ChildRequest {
    child_context: Child,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Child {
    parent_context_id: String,
    name: String,
    #[serde(default)]
    task_id: String,
    #[serde(default)]
    parent_readable: bool,
}

pub(super) async fn child(db: &mut Db, a: &Actor, req: ChildRequest) -> Result<Value> {
    let Child {
        parent_context_id: parent,
        name,
        task_id,
        parent_readable,
    } = req.child_context;
    if parent.is_empty() {
        return Err(Error::Invalid);
    }
    require(db, a, &parent, CREATE).await?;
    let wid = db
        .one("SELECT workspace_id FROM contexts WHERE id=$1", &[&parent])
        .await?
        .ok_or(Error::NotFound)?
        .text(0)?;
    let mut next = parent.clone();
    for depth in 1..=3 {
        let Some(row) = db
            .one(
                "SELECT parent_context_id FROM context_parents WHERE context_id=$1",
                &[&next],
            )
            .await?
        else {
            break;
        };
        if depth == 3 {
            return Err(Error::Invalid);
        }
        next = row.text(0)?;
    }
    if !task_id.is_empty()
        && db
            .one(
                "SELECT id FROM tasks WHERE id=$1 AND context_id=$2",
                &[&task_id, &parent],
            )
            .await?
            .is_none()
    {
        return Err(Error::Invalid);
    }
    let mut sources = direct(db, &a.sid, &parent).await?;
    sources.sort_by_key(|g| std::cmp::Reverse(g.expires));
    let mut source = None;
    for g in sources.into_iter().filter(|g| g.permissions & CREATE != 0) {
        let count = db
            .one(
                "SELECT COUNT(*) FROM context_creators WHERE creating_grant_id=$1",
                &[&g.id],
            )
            .await?
            .ok_or(Error::Internal)?
            .num(0)?;
        if count < 20 {
            source = Some(g);
            break;
        }
    }
    let source = source.ok_or(Error::Invalid)?;
    let cid = insert(db, &wid, &name).await?;
    db.exec("INSERT INTO context_parents(context_id,parent_context_id,task_id,creator_session_id,parent_readable)
             VALUES($1,$2,NULLIF($3,''),$4,(CAST($5 AS INTEGER)=1))",
            &[&cid,&parent,&task_id,&a.sid,if parent_readable {"1"} else {"0"}]).await?;
    let creator = issue(
        db,
        a,
        &a.sid,
        &cid,
        READ | WRITE | CLAIM | GRANT | CREATE,
        source.expires.min(a.expires),
        &source.id,
    )
    .await?;
    db.exec("INSERT INTO context_creators(context_id,creator_grant_id,creating_grant_id) VALUES($1,$2,$3)",
        &[&cid,&creator.id,&source.id]).await?;
    Ok(json!({"context":metadata(db,&cid).await?}))
}

async fn metadata(db: &mut Db, cid: &str) -> Result<Value> {
    let row = db.one(
        "SELECT c.workspace_id,c.name,c.created_at,p.parent_context_id,p.task_id,p.creator_session_id,p.parent_readable
         FROM contexts c LEFT JOIN context_parents p ON c.id=p.context_id WHERE c.id=$1",&[cid]
    ).await?.ok_or(Error::NotFound)?;
    let archived = archived_at(db, cid).await?;
    Ok(
        json!({"id":cid,"workspace_id":row.text(0)?,"name":row.text(1)?,
        "created_at":row.text(2)?, "parent_context_id":row.optional(3)?.unwrap_or_default(),
        "task_id":row.optional(4)?.unwrap_or_default(),"creator_session_id":row.optional(5)?.unwrap_or_default(),
        "parent_readable":row.optional(6)?.as_deref()==Some("1"),"archived":archived.is_some(),
        "archived_at":archived.map(timestamp)}),
    )
}

pub(super) async fn get(db: &mut Db, a: &Actor, req: ContextId) -> Result<Value> {
    require(db, a, &req.context_id, READ).await?;
    Ok(json!({"context":metadata(db,&req.context_id).await?}))
}

pub(super) async fn archive(db: &mut Db, a: &Actor, req: ContextId) -> Result<Value> {
    if !a.admin {
        require(db, a, &req.context_id, GRANT).await?;
    }
    if db
        .one("SELECT id FROM contexts WHERE id=$1", &[&req.context_id])
        .await?
        .is_none()
    {
        return Err(Error::NotFound);
    }
    db.exec(
        "INSERT INTO context_archives(context_id,archived_at) VALUES($1,ts($2))
         ON CONFLICT(context_id) DO NOTHING",
        &[&req.context_id, &timestamp(db.now)],
    )
    .await?;
    Ok(json!({}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct List {
    #[serde(default)]
    after_id: String,
    limit: Option<usize>,
}

fn limit(after: &str, limit: Option<usize>) -> Result<usize> {
    let n = limit.unwrap_or(100);
    if after.len() > 128 || !(1..=1000).contains(&n) {
        return Err(Error::Invalid);
    }
    Ok(n)
}

pub(super) async fn list(db: &mut Db, a: &Actor, req: List) -> Result<Value> {
    let n = limit(&req.after_id, req.limit)?;
    let mut cursor = req.after_id;
    let mut contexts = Vec::new();
    if let Some(roles) = &a.groups {
        for cid in roles.keys().filter(|cid| *cid > &cursor).take(n) {
            contexts.push(metadata(db, cid).await?);
        }
        return Ok(json!({"contexts":contexts}));
    }
    while contexts.len() < n {
        let rows=db.rows(
            "SELECT DISTINCT context_id FROM grants WHERE session_id=$1 AND context_id>$2 ORDER BY context_id LIMIT 100",
            &[&a.sid,&cursor]).await?;
        let last = rows.len() < 100;
        for row in rows {
            cursor = row.text(0)?;
            // Inherited reads belong in contexts/children. A revoked direct
            // grant must not keep an inherited child in this listing.
            if !has_direct(db, &a.sid, &cursor, READ).await? {
                continue;
            }
            contexts.push(metadata(db, &cursor).await?);
            if contexts.len() == n {
                break;
            }
        }
        if last {
            break;
        }
    }
    Ok(json!({"contexts":contexts}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Children {
    context_id: String,
    #[serde(default)]
    after_id: String,
    limit: Option<usize>,
}

pub(super) async fn children(db: &mut Db, a: &Actor, req: Children) -> Result<Value> {
    let n = limit(&req.after_id, req.limit)?;
    require(db, a, &req.context_id, READ).await?;
    // Parent readers see metadata, never implicit grants to private children.
    let rows = db
        .rows(
            "SELECT context_id FROM context_parents WHERE parent_context_id=$1 AND context_id>$2
         ORDER BY context_id LIMIT CAST($3 AS BIGINT)",
            &[&req.context_id, &req.after_id, &n.to_string()],
        )
        .await?;
    let mut contexts = Vec::new();
    for row in rows {
        contexts.push(metadata(db, &row.text(0)?).await?);
    }
    Ok(json!({"contexts":contexts}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Participants {
    context_id: String,
    #[serde(default)]
    after_id: String,
    limit: Option<usize>,
    #[serde(default)]
    page: bool,
}

pub(super) async fn participants(db: &mut Db, a: &Actor, req: Participants) -> Result<Value> {
    let n = limit(&req.after_id, req.limit)?;
    let page = req.page || !req.after_id.is_empty();
    let mut next = req.after_id;
    let mut cursor = next.clone();
    let mut participants = Vec::new();
    let cid = &req.context_id;
    require(db, a, cid, READ).await?;
    let mut more = false;
    'scan: loop {
        let rows = db
            .rows(
                "SELECT DISTINCT s.id,p.id,p.name,s.expires_at FROM grants g
             JOIN sessions s ON s.id=g.session_id JOIN principals p ON p.id=s.principal_id
             WHERE g.context_id=$1 AND g.session_id>$2 AND s.revoked_at IS NULL
             UNION SELECT s.id,p.id,p.name,f.expires_at FROM federated_presence f
             JOIN sessions s ON s.id=f.session_id JOIN principals p ON p.id=s.principal_id
             WHERE f.context_id=$1 AND f.session_id>$2 AND s.revoked_at IS NULL
             AND f.expires_at>ts($3) AND s.expires_at>ts($3)
             ORDER BY 1 LIMIT 100",
                &[cid, &cursor, &timestamp(db.now)],
            )
            .await?;
        let last = rows.len() < 100;
        for row in rows {
            cursor = row.text(0)?;
            if !addressable(db, &cursor, cid, READ).await? {
                continue;
            }
            if participants.len() == n {
                more = true;
                break 'scan;
            }
            participants.push(json!({"session_id":cursor,"principal_id":row.text(1)?,
                                     "name":row.text(2)?,"expires_at":row.text(3)?}));
            next = cursor.clone();
            if !page && participants.len() == n {
                break 'scan;
            }
        }
        if last {
            break;
        }
    }
    if page {
        Ok(
            json!({"participant_page":{"participants":participants,"next_after":next,"has_more":more}}),
        )
    } else {
        Ok(json!({"participants":participants}))
    }
}
